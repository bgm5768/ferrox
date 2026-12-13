//! my_os: 직접 만드는 OS 2단계.
//!
//! 1단계: 부팅해서 화면에 글자 찍기.
//! 2단계(지금): 인터럽트(예외, 타이머, 키보드)와 페이징, 그리고 힙 메모리.
//!
//! 초기화 순서가 중요해요.
//!   GDT/TSS -> IDT -> (예외 시험) -> PIC + 인터럽트 켜기 -> 페이징 -> 힙
//! IDT보다 GDT가 먼저인 이유: IDT 칸이 GDT의 코드 세그먼트와 TSS의 비상 스택을 가리키거든요.
//! 인터럽트를 켜기 전에 IDT가 있어야 하는 이유: 처리 함수가 없는데 타이머가 오면 바로 더블 폴트예요.

#![no_std] // std는 파일, 스레드 같은 OS 기능에 기대므로 쓸 수 없어요. core만 써요.
#![no_main] // 보통의 main 진입 과정(런타임 초기화)이 없어서 직접 _start를 만들어요.
#![feature(abi_x86_interrupt)] // extern "x86-interrupt" 함수는 아직 nightly 기능이에요.

extern crate alloc; // 힙을 붙였으니 Box, Vec, String을 쓸 수 있어요.

mod allocator;
mod gdt;
mod interrupts;
mod keyboard;
mod lock;
mod memory;
mod pic;
mod port;
mod serial;
mod vga;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use bootloader::{entry_point, BootInfo};
use core::arch::asm;
use core::panic::PanicInfo;
use core::sync::atomic::Ordering;
use memory::{FrameAllocator, Paging, WRITABLE};
use vga::{Color, WRITER};

entry_point!(kernel_main);

/// 페이징 시험에 쓸, 아무도 안 쓰는 가상 페이지 주소.
const DEMO_PAGE: u64 = 0x0000_3000_0000_0000;
/// 일부러 매핑하지 않은 주소. 페이지 폴트 시험에 써요.
/// 주의: x86_64 주소는 48~63번 비트가 47번 비트와 같아야 해요("정규 주소").
/// 0xdead_beef_0000처럼 47번 비트가 1인데 위가 0이면 페이지 폴트 대신
/// 일반 보호 예외(GPF)가 나요. 직접 바꿔서 확인해 보세요.
const UNMAPPED: u64 = 0x0000_7777_dead_b000;

fn kernel_main(boot_info: &'static BootInfo) -> ! {
    serial::init();
    WRITER.lock().clear_screen();
    vga::draw_status(0);
    println!("Hello from my_os! Stage 2: interrupts, keyboard, paging.");

    // --- 1. 인터럽트 준비 ---------------------------------------------------
    gdt::init();
    ok("GDT + TSS loaded (double fault has its own stack)");
    interrupts::init();
    ok("IDT loaded (breakpoint, double fault, GPF, page fault, timer, keyboard)");

    // int3를 일부러 실행해서 예외 처리 함수가 불리고 다시 돌아오는지 시험해요.
    unsafe { asm!("int3", options(nomem, nostack)) };
    ok("kernel is still running after the breakpoint");

    pic::init();
    interrupts::enable();
    ok("PIC remapped to 32-47, timer at 100 Hz, keyboard on");

    // --- 2. 페이징 ----------------------------------------------------------
    let paging = unsafe { Paging::new(boot_info.physical_memory_offset) };
    let mut frames = unsafe { FrameAllocator::new(&boot_info.memory_map) };
    ok_fmt(format_args!(
        "paging: L4 table at phys {:#x}, {} MiB usable RAM",
        paging.level4_physical(),
        frames.usable_bytes() / 1024 / 1024
    ));
    show_translation(&paging, 0xb8000, "VGA buffer");
    show_translation(&paging, kernel_main as *const () as u64, "kernel_main");

    // 새 프레임을 하나 받아서 빈 가상 페이지에 매핑하고, 거기에 값을 써 봐요.
    // 그리고 같은 값을 물리 주소 쪽에서 읽어서 정말 그 프레임에 써졌는지 확인해요.
    let frame = frames.allocate().expect("no free frame");
    paging.map(DEMO_PAGE, frame, WRITABLE, &mut frames).expect("map failed");
    unsafe { (DEMO_PAGE as *mut u64).write_volatile(0x05_2026_c0de) };
    let seen = paging.read_physical_u64(frame);
    let verdict = if seen == 0x05_2026_c0de { "same" } else { "DIFFERENT!" };
    ok_fmt(format_args!("mapped {:#x} -> frame {:#x}, frame holds {:#x} ({})", DEMO_PAGE, frame, seen, verdict));

    // --- 3. 힙 -------------------------------------------------------------
    allocator::init(&paging, &mut frames).expect("heap init failed");
    let boxed = Box::new(41);
    let numbers: Vec<u64> = (1..=10).collect();
    let mut text = String::from("heap");
    text.push_str(" works");
    ok_fmt(format_args!(
        "heap: Box={} at {:p}, Vec sum={}, String=\"{}\"",
        *boxed + 1,
        boxed,
        numbers.iter().sum::<u64>(),
        text
    ));
    drop((boxed, numbers, text));

    serial_println!("[my_os] 2단계 초기화 완료. 키보드로 입력해 보세요.");

    // --- 4. 키보드로 한 줄씩 받아서 명령 실행 -------------------------------
    println!();
    WRITER.lock().set_color(Color::Yellow, Color::Black);
    println!("Type a line and press Enter. Try: help");
    WRITER.lock().set_color(Color::LightGreen, Color::Black);
    print!("> ");
    loop {
        match keyboard::take_line() {
            Some(line) => {
                run_command(line.as_str(), &paging, &frames);
                print!("> ");
            }
            // 할 일이 없으면 다음 인터럽트(타이머나 키보드)가 올 때까지 잠들어요.
            // 타이머가 1초에 100번 깨우니, 키 입력을 놓쳐도 최대 0.01초 안에 다시 확인해요.
            None => halt(),
        }
    }
}

/// 입력한 한 줄을 처리해요.
fn run_command(line: &str, paging: &Paging, frames: &FrameAllocator) {
    match line.trim() {
        "" => {}
        "help" => {
            println!("help   this list          uptime  timer ticks");
            println!("heap   test Box/Vec       mem     page table walk");
            println!("bp     breakpoint (int3)  clear   clear screen");
            println!("pf     cause a page fault (kernel stops)");
            println!("so     stack overflow -> double fault (kernel stops)");
        }
        "uptime" => {
            let ticks = interrupts::TICKS.load(Ordering::Relaxed);
            let hz = pic::TIMER_HZ as u64;
            println!("{} ticks = {}.{:02} seconds", ticks, ticks / hz, ticks % hz);
        }
        "heap" => {
            // Vec이 커질 때마다 더 큰 메모리를 새로 받아요. 할당 횟수가 늘어나는 걸 보세요.
            let squares: Vec<u64> = (1..=20).map(|n| n * n).collect();
            let words: Vec<String> = ["boot", "irq", "page", "heap"].iter().map(|w| String::from(*w)).collect();
            let (used, total, live, count) = allocator::stats();
            println!("squares[19]={}  words={:?}", squares[19], words);
            println!("heap used {} / {} bytes, {} live, {} allocations so far", used, total, live, count);
        }
        "mem" => {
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
        other => println!("You typed \"{}\" ({} chars). Unknown command, try help.", other, other.len()),
    }
}

/// 가상 주소가 어느 물리 주소로 가는지 페이지 테이블을 따라가서 보여 줘요.
fn show_translation(paging: &Paging, virt: u64, name: &str) {
    let l4 = memory::table_index(virt, 4);
    match paging.translate(virt) {
        Some(phys) => println!("  {:<11} virt {:#014x} (L4 #{:3}) -> phys {:#x}", name, virt, l4, phys),
        None => println!("  {:<11} virt {:#014x} (L4 #{:3}) -> not mapped", name, virt, l4),
    }
}

/// 자기 자신을 끝없이 불러서 스택을 다 써 버려요. 스택 끝의 가드 페이지(매핑 안 된 페이지)를
/// 건드리면 페이지 폴트가 나는데, CPU가 그 예외 정보를 스택에 쌓으려다 또 실패해서 더블 폴트가 돼요.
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

/// 다음 인터럽트가 올 때까지 CPU를 재워요.
fn halt() {
    unsafe { asm!("hlt", options(nomem, nostack)) };
}

fn halt_forever() -> ! {
    loop {
        halt();
    }
}

/// 패닉이 나면 여기로 와요. 예외 처리 함수에서 복구할 수 없을 때도 패닉을 불러요.
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    // 더 이상 인터럽트를 받지 않아요. 멈추기 직전이니까요.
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
