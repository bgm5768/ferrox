//! my_os: 직접 만드는 OS 3단계.
//!
//! 1단계: 부팅해서 화면에 글자 찍기.
//! 2단계: 인터럽트(예외, 타이머, 키보드)와 페이징, 그리고 힙 메모리.
//! 3단계(지금): 멀티태스킹. 태스크, 문맥 전환, 타이머로 도는 선점형 스케줄러.
//!
//! 초기화 순서
//!   GDT/TSS -> IDT -> PIC + 인터럽트 켜기 -> 페이징 -> 힙 -> 스케줄러
//! 스케줄러는 힙이 있어야 해요(태스크 목록과 태스크 스택을 힙에서 받아요).
//! 스케줄러를 켜기 전까지 타이머는 와도 전환하지 않고 그냥 지나가요.

#![no_std] // std는 파일, 스레드 같은 OS 기능에 기대므로 쓸 수 없어요. core만 써요.
#![no_main] // 보통의 main 진입 과정(런타임 초기화)이 없어서 직접 _start를 만들어요.
#![feature(abi_x86_interrupt)] // extern "x86-interrupt" 함수는 아직 nightly 기능이에요.

extern crate alloc; // 힙을 붙였으니 Box, Vec, String을 쓸 수 있어요.

mod allocator;
mod demo;
mod gdt;
mod interrupts;
mod keyboard;
mod lock;
mod memory;
mod pic;
mod port;
mod scheduler;
mod serial;
mod task;
mod vga;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use bootloader::{entry_point, BootInfo};
use core::arch::asm;
use core::panic::PanicInfo;
use core::sync::atomic::Ordering;
use lock::IrqLock;
use memory::{FrameAllocator, Paging, WRITABLE};
use vga::{Color, WRITER};

entry_point!(kernel_main);

/// 페이징 시험에 쓸, 아무도 안 쓰는 가상 페이지 주소.
const DEMO_PAGE: u64 = 0x0000_3000_0000_0000;
/// 일부러 매핑하지 않은 주소. 페이지 폴트 시험에 써요.
/// 주의: x86_64 주소는 48~63번 비트가 47번 비트와 같아야 해요("정규 주소").
const UNMAPPED: u64 = 0x0000_7777_dead_b000;

/// 셸의 mem 명령이 쓸 수 있게 페이징 정보와 프레임 할당기를 보관해 둬요.
static MEMORY: IrqLock<Option<(Paging, FrameAllocator)>> = IrqLock::new(None);

fn kernel_main(boot_info: &'static BootInfo) -> ! {
    serial::init();
    WRITER.lock().clear_screen();
    vga::draw_status(0);
    println!("Hello from my_os! Stage 3: multitasking.");

    // --- 1. 인터럽트 준비 ---------------------------------------------------
    gdt::init();
    ok("GDT + TSS loaded (double fault has its own stack)");
    interrupts::init();
    unsafe { asm!("int3", options(nomem, nostack)) };
    ok("IDT loaded, breakpoint test passed");
    pic::init();
    interrupts::enable();
    ok("PIC remapped to 32-47, timer at 100 Hz, keyboard on");

    // --- 2. 페이징 ----------------------------------------------------------
    let paging = unsafe { Paging::new(boot_info.physical_memory_offset) };
    let mut frames = unsafe { FrameAllocator::new(&boot_info.memory_map) };
    let frame = frames.allocate().expect("no free frame");
    paging.map(DEMO_PAGE, frame, WRITABLE, &mut frames).expect("map failed");
    unsafe { (DEMO_PAGE as *mut u64).write_volatile(0x05_2026_c0de) };
    let verdict = if paging.read_physical_u64(frame) == 0x05_2026_c0de { "works" } else { "BROKEN" };
    ok_fmt(format_args!("paging {}, {} MiB usable RAM", verdict, frames.usable_bytes() / 1024 / 1024));

    // --- 3. 힙 -------------------------------------------------------------
    allocator::init(&paging, &mut frames).expect("heap init failed");
    let boxed = Box::new(41);
    let numbers: Vec<u64> = (1..=10).collect();
    ok_fmt(format_args!("heap {} KiB (free-list allocator), Box={} Vec sum={}",
        allocator::HEAP_SIZE / 1024, *boxed + 1, numbers.iter().sum::<u64>()));
    drop((boxed, numbers));
    *MEMORY.lock() = Some((paging, frames));

    // --- 4. 멀티태스킹 -------------------------------------------------------
    // 이 순간부터 지금 실행 흐름은 "셸 태스크(0번)"가 되고, 타이머가 태스크를 바꿔 끼워요.
    scheduler::init();
    ok_fmt(format_args!("scheduler on: round robin, {} ms time slice",
        scheduler::TIME_SLICE_TICKS * 1000 / pic::TIMER_HZ as u64));
    // 데모 태스크 두 개를 미리 띄워요. 화면 위쪽 칸에서 동시에 움직여요.
    spawn_demo("spinner");
    spawn_demo("counter");

    serial_println!("[my_os] 3단계 초기화 완료. 키보드로 입력해 보세요.");
    println!();
    WRITER.lock().set_color(Color::Yellow, Color::Black);
    println!("Tasks run in the boxes above. Try: help, ps, spawn bar, kill 3");
    WRITER.lock().set_color(Color::LightGreen, Color::Black);

    shell()
}

/// 셸 태스크: 한 줄을 받아 명령을 실행하는 걸 영원히 반복해요.
fn shell() -> ! {
    loop {
        print!("> ");
        let line = loop {
            if let Some(line) = keyboard::take_line() {
                break line;
            }
            // 입력이 없으면 키보드가 깨워 줄 때까지 잠들어요. 그동안 다른 태스크가 돌아요.
            // 2단계에서는 여기서 hlt로 CPU 전체를 재웠는데, 이제는 셸만 쉬어요.
            scheduler::wait_for_key(keyboard::has_line);
        };
        run_command(line.as_str());
    }
}

/// 입력한 한 줄을 처리해요.
fn run_command(line: &str) {
    let mut words = line.split_whitespace();
    let command = words.next().unwrap_or("");
    let argument = words.next();
    match command {
        "" => {}
        "help" => {
            println!("ps            list tasks        spawn NAME  start counter|spinner|bar");
            println!("kill ID       stop a task       sleep N     shell sleeps N seconds");
            println!("heap          heap usage        mem         page table walk");
            println!("uptime        timer ticks       clear       clear screen");
            println!("bp            breakpoint (int3) pf / so     page fault / double fault");
        }
        "ps" => ps(),
        "spawn" => {
            spawn_demo(argument.unwrap_or("spinner"));
        }
        "kill" => match argument.and_then(|a| a.parse::<u64>().ok()) {
            None => println!("usage: kill ID   (see ps)"),
            Some(id) => match scheduler::kill(id) {
                Ok(name) => println!("task #{} {} killed, it will be cleaned up at the next switch", id, name),
                Err(why) => println!("kill {}: {}", id, why),
            },
        },
        "sleep" => {
            let seconds = argument.and_then(|a| a.parse::<u64>().ok()).unwrap_or(1);
            println!("shell sleeps {} s, the other tasks keep running...", seconds);
            scheduler::sleep(seconds * pic::TIMER_HZ as u64);
            println!("shell woke up");
        }
        "uptime" => {
            let ticks = interrupts::TICKS.load(Ordering::Relaxed);
            let hz = pic::TIMER_HZ as u64;
            println!("{} ticks = {}.{:02} seconds, {} task switches", ticks, ticks / hz, ticks % hz,
                scheduler::SWITCHES.load(Ordering::Relaxed));
        }
        "heap" => {
            let h = allocator::stats();
            println!("heap used {} / {} bytes, {} live allocations ({} so far)", h.used, h.size, h.live, h.total_allocs);
            println!("free list: {} blocks, largest {} bytes", h.free_blocks, h.largest_free);
        }
        "mem" => {
            let memory = MEMORY.lock();
            let (paging, frames) = memory.as_ref().unwrap();
            println!("physical frames handed out: {}", frames.allocated);
            show_translation(paging, DEMO_PAGE, "demo page");
            show_translation(paging, allocator::HEAP_START, "heap start");
            show_translation(paging, UNMAPPED, "unmapped");
        }
        "bp" => {
            unsafe { asm!("int3", options(nomem, nostack)) };
            println!("back from the breakpoint handler");
        }
        "pf" => unsafe { (UNMAPPED as *mut u64).write_volatile(1) },
        "so" => {
            stack_overflow(0);
        }
        "clear" => WRITER.lock().clear_screen(),
        other => println!("Unknown command \"{}\", try help.", other),
    }
}

/// 데모 태스크를 이름으로 찾아 띄워요.
fn spawn_demo(name: &str) {
    match demo::DEMOS.iter().find(|(n, _)| *n == name) {
        None => println!("unknown demo \"{}\". Try: counter, spinner, bar", name),
        Some((name, entry)) => match scheduler::spawn(name, *entry, true) {
            Some(id) => println!("started task #{} {}", id, name),
            None => println!("no free box on screen, kill a task first"),
        },
    }
}

/// ps: 태스크 목록. 스케줄러가 복사해 준 목록을 찍어요.
fn ps() {
    let tasks = scheduler::snapshot();
    let hz = pic::TIMER_HZ as u64;
    println!(" ID  NAME      STATE     CPU TIME  STACK");
    for t in &tasks {
        let stack = if t.stack_bytes == 0 { String::from("boot") } else { alloc::format!("{} KiB", t.stack_bytes / 1024) };
        println!("{:3}  {:<8}  {:<8}  {:4}.{:02}s  {}", t.id, t.name, t.state.name(), t.cpu_ticks / hz, t.cpu_ticks % hz, stack);
    }
    println!("{} tasks, {} finished tasks cleaned up so far", tasks.len(), scheduler::REAPED.load(Ordering::Relaxed));
}

/// 가상 주소가 어느 물리 주소로 가는지 페이지 테이블을 따라가서 보여 줘요.
fn show_translation(paging: &Paging, virt: u64, name: &str) {
    let l4 = memory::table_index(virt, 4);
    match paging.translate(virt) {
        Some(phys) => println!("  {:<11} virt {:#014x} (L4 #{:3}) -> phys {:#x}", name, virt, l4, phys),
        None => println!("  {:<11} virt {:#014x} (L4 #{:3}) -> not mapped", name, virt, l4),
    }
}

/// 자기 자신을 끝없이 불러서 스택을 다 써 버려요. 셸은 부트로더 스택(아래에 가드 페이지가 있음)에서
/// 돌아서, 가드 페이지를 건드리면 페이지 폴트 -> 더블 폴트가 나요.
#[allow(unconditional_recursion)]
fn stack_overflow(depth: u64) -> u64 {
    let local = [depth; 32]; // 한 번 부를 때마다 스택을 넉넉히 쓰게 해요.
    core::hint::black_box(&local);
    stack_overflow(depth + 1) + local[0]
}

fn ok(message: &str) {
    ok_fmt(format_args!("{}", message));
}

/// "[ok] ..." 한 줄을 화면에, 같은 내용을 시리얼에도 찍어요.
fn ok_fmt(args: core::fmt::Arguments) {
    WRITER.lock().set_color(Color::White, Color::Black);
    print!("[ok] ");
    WRITER.lock().set_color(Color::LightGreen, Color::Black);
    println!("{}", args);
    serial_println!("[ok] {}", args);
}

fn halt_forever() -> ! {
    loop {
        unsafe { asm!("hlt", options(nomem, nostack)) };
    }
}

/// 패닉이 나면 여기로 와요. 예외 처리 함수에서 복구할 수 없을 때도 패닉을 불러요.
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    // 더 이상 인터럽트를 받지 않아요. 타이머가 다른 태스크로 바꾸지도 못해요.
    unsafe { asm!("cli", options(nomem, nostack)) };
    // 누가 화면/시리얼 락을 잡은 채로 여기 왔을 수 있으니 억지로 풀어요.
    unsafe {
        WRITER.force_unlock();
        serial::SERIAL.force_unlock();
    }
    WRITER.lock().set_color(Color::White, Color::Red);
    println!("KERNEL PANIC: {}", info);
    serial_println!("[my_os] 커널 패닉: {}", info);
    halt_forever()
}
