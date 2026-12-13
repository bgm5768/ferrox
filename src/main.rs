//! my_os: 직접 만드는 OS 6단계.
//!
//! 1단계: 부팅해서 화면에 글자 찍기.
//! 2단계: 인터럽트(예외, 타이머, 키보드)와 페이징, 그리고 힙 메모리.
//! 3단계: 멀티태스킹. 태스크, 문맥 전환, 타이머로 도는 선점형 스케줄러.
//! 4단계: 사용자 공간. 링 3에서 도는 프로그램, 프로세스마다 따로 있는 주소 공간,
//!        시스템 호출, 메모리 위의 파일 시스템, 사용자 공간 셸.
//! 5단계: 디스크. ATA 디스크 드라이버, 디스크 위의 파일 시스템(MyFS)을 /disk에 마운트,
//!        재부팅해도 남는 파일, df/sync/shutdown.
//! 6단계(지금): 네트워크. PCI 장치 찾기, e1000 네트워크 카드 드라이버(DMA 링 + 인터럽트),
//!              직접 만든 네트워크 스택(Ethernet, ARP, IPv4, ICMP, UDP, DHCP, 작은 TCP 클라이언트),
//!              소켓 시스템 호출과 ifconfig/ping/arp 같은 명령.
//!
//! 초기화 순서
//!   GDT/TSS -> IDT -> PIC + 인터럽트 켜기 -> 물리 메모리와 페이징 -> 힙 -> 커널 스택 영역
//!   -> 파일 시스템(initrd 풀기) -> 데이터 디스크 찾아서 /disk에 마운트 -> PCI 훑기와 네트워크 카드 켜기
//!   -> 스케줄러 -> 커널 스택 보호 페이지 시험 -> 네트워크 스택과 net 태스크, DHCP -> 사용자 셸 띄우기
//!
//! 4단계부터 이 파일에는 셸이 없어요. 셸은 user/src/bin/shell.rs에 있는 보통 프로그램이고,
//! 링 3에서 돌며 시스템 호출로만 커널에 부탁해요. 커널(태스크 0번)은 셸을 띄우고,
//! 셸이 끝나면 다시 띄우는 일만 해요.

#![no_std] // std는 파일, 스레드 같은 OS 기능에 기대므로 쓸 수 없어요. core만 써요.
#![no_main] // 보통의 main 진입 과정(런타임 초기화)이 없어서 직접 _start를 만들어요.
#![feature(abi_x86_interrupt)] // extern "x86-interrupt" 함수는 아직 nightly 기능이에요.

extern crate alloc; // 힙이 있으니 Box, Vec, String을 쓸 수 있어요.

mod allocator;
mod ata;
mod diskfs;
mod e1000;
mod fs;
mod gdt;
mod interrupts;
mod keyboard;
mod kstack;
mod lock;
mod memory;
mod net;
mod pci;
mod pic;
mod port;
mod process;
mod scheduler;
mod serial;
mod syscall;
mod task;
mod vfs;
mod vga;

use alloc::boxed::Box;
use alloc::vec::Vec;
use bootloader::{entry_point, BootInfo};
use core::arch::asm;
use core::panic::PanicInfo;
use vga::{Color, WRITER};

entry_point!(kernel_main);

/// build.rs가 만든 initrd 이미지(사용자 프로그램 + rootfs 폴더의 파일)를 커널 안에 통째로 넣어요.
/// 부팅하면 fs::init이 이걸 풀어서 메모리 위의 파일 시스템을 채워요.
static INITRD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/initrd.img"));

fn kernel_main(boot_info: &'static BootInfo) -> ! {
    serial::init();
    WRITER.lock().clear_screen();
    vga::draw_status(0);
    println!("Hello from my_os! Stage 6: a network card driver and our own TCP/IP stack.");

    // --- 1. 인터럽트 준비 ---------------------------------------------------
    gdt::init();
    ok("GDT with user segments (ring 3) + TSS loaded");
    interrupts::init();
    unsafe { asm!("int3", options(nomem, nostack)) };
    ok("IDT loaded, int 0x80 open for user programs");
    pic::init();
    interrupts::enable();
    ok("PIC remapped to 32-47, timer at 100 Hz, keyboard on");

    // --- 2. 물리 메모리와 페이징 ---------------------------------------------
    unsafe { memory::init(boot_info.physical_memory_offset, &boot_info.memory_map) };
    // 사용자 공간으로 쓸 L4 칸 1번이 정말 비어 있는지 확인해요. 부트로더가 뭔가 넣어 뒀다면
    // 사용자 프로그램이 그걸 덮어쓸 테니 일찍 멈추는 게 나아요.
    assert!(memory::user_slot_is_free(), "L4 slot 1 is already used, cannot place user space there");
    for slot in memory::used_kernel_slots() {
        serial_println!("[memory] 커널이 쓰는 L4 칸: {}", slot);
    }
    let (_, usable) = memory::frame_stats();
    ok_fmt(format_args!("paging ready, {} MiB usable RAM, user space = L4 slot 1", usable / 1024 / 1024));

    // --- 3. 힙과 커널 스택 영역 ----------------------------------------------
    allocator::init().expect("heap init failed");
    let boxed = Box::new(41);
    let numbers: Vec<u64> = (1..=10).collect();
    ok_fmt(format_args!("heap {} KiB, Box={} Vec sum={}",
        allocator::HEAP_SIZE / 1024, *boxed + 1, numbers.iter().sum::<u64>()));
    drop((boxed, numbers));
    kstack::init().expect("kernel stack area init failed");
    ok("kernel stacks: 16 KiB each with an unmapped guard page below");

    // --- 4. 파일 시스템 ------------------------------------------------------
    let (files, bytes) = fs::init(INITRD).expect("initrd is broken");
    ok_fmt(format_args!("RAM disk: {} files ({} KiB) unpacked from initrd", files, bytes / 1024));

    // --- 4-2. 디스크 --------------------------------------------------------
    // 두 번째 디스크(QEMU의 disk.img)를 찾아 /disk에 붙여요. 빈 디스크면 먼저 포맷해요.
    // 디스크가 없어도 커널은 계속 돌아요. /disk만 없을 뿐이에요.
    match vfs::mount_data_disk() {
        Ok((model, bytes, info)) => {
            ok_fmt(format_args!("ATA disk found: {}, {} KiB", model, bytes / 1024));
            if info.formatted {
                ok("disk was blank, formatted it as MyFS");
            }
            if info.was_unclean {
                WRITER.lock().set_color(Color::Yellow, Color::Black);
                println!("[!!] disk was not shut down cleanly last time (no 'shutdown').");
                println!("     files written before that are kept: every write goes straight to disk.");
                WRITER.lock().set_color(Color::LightGray, Color::Black);
            }
            let sb = vfs::DISK.lock().as_ref().map(|d| *d.superblock()).unwrap();
            ok_fmt(format_args!("MyFS mounted on {}: {} blocks of 1 KiB, {} inodes, mount #{}",
                vfs::MOUNT_POINT, sb.total_blocks, sb.inode_count, sb.mount_count));
        }
        Err(e) => {
            WRITER.lock().set_color(Color::Yellow, Color::Black);
            println!("[!!] no data disk ({:?}). files are kept in RAM only. see README.", e);
            WRITER.lock().set_color(Color::LightGray, Color::Black);
        }
    }

    // --- 4-3. PCI와 네트워크 카드 (6단계) -------------------------------------
    // PCI 버스를 훑어 장치 목록을 만들고, 그중 e1000 네트워크 카드를 켜요.
    // 카드가 없어도 커널은 계속 돌아요. 네트워크 명령만 "장치 없음"이라고 답해요.
    let devices = pci::scan();
    ok_fmt(format_args!("PCI: {} devices found", devices.len()));
    let nic_result = e1000::init(&devices);
    *pci::DEVICES.lock() = devices;
    match nic_result {
        Ok(()) => {
            let (mac, irq) = e1000::NIC.lock().as_ref().map(|n| (n.mac, n.irq)).unwrap();
            ok_fmt(format_args!("e1000 NIC: MAC {}, IRQ {}, 32 RX + 16 TX DMA descriptors", net::wire::MacFmt(mac), irq));
        }
        Err(e) => {
            WRITER.lock().set_color(Color::Yellow, Color::Black);
            println!("[!!] no network card ({:?}). networking is off. see README.", e);
            WRITER.lock().set_color(Color::LightGray, Color::Black);
        }
    }

    // --- 5. 멀티태스킹 -------------------------------------------------------
    scheduler::init();
    ok_fmt(format_args!("scheduler on: round robin, {} ms time slice",
        scheduler::TIME_SLICE_TICKS * 1000 / pic::TIMER_HZ as u64));

    // --- 6. 커널 스택 보호 페이지 시험 ----------------------------------------
    // 끝없이 재귀하는 커널 태스크를 띄워요. 스택이 넘쳐 보호 페이지에 닿으면 더블 폴트가
    // 나고, 처리 함수가 그 태스크만 끝내요. 커널(우리)은 계속 돌아야 성공이에요.
    let test = scheduler::spawn_kernel("kstack-test", stack_overflow_task, 0).expect("spawn failed");
    match scheduler::wait(test) {
        Some(scheduler::EXIT_FAULT) => ok("kernel stack overflow caught by guard page, kernel survived"),
        other => println!("[!!] kernel stack test ended strangely: {:?}", other),
    }

    // --- 6-2. 네트워크 스택 (6단계) ------------------------------------------
    // 스택을 만들고 net 태스크를 띄워 DHCP를 시작해요. 주소를 받을 때까지 5초쯤 기다려 보고,
    // 못 받아도 셸은 띄워요(나중에 dhcp나 ifconfig 명령으로 다시 할 수 있어요).
    if e1000::NIC.lock().is_some() {
        match net::init() {
            Ok(()) => {
                for _ in 0..50 {
                    if net::with_stack(|s| s.config.configured()).unwrap_or(false) {
                        break;
                    }
                    scheduler::sleep(10);
                }
                let config = net::with_stack(|s| s.config).unwrap();
                if config.configured() {
                    ok_fmt(format_args!("DHCP: {}/{} gateway {} dns {} ({})",
                        net::wire::IpFmt(config.ip), net::wire::IpFmt(config.mask), net::wire::IpFmt(config.gateway),
                        net::wire::IpFmt(config.dns), if net::uses_irq() { "interrupts" } else { "polling" }));
                } else {
                    WRITER.lock().set_color(Color::Yellow, Color::Black);
                    println!("[!!] no DHCP answer yet. if none comes, 10.0.2.15/24 is used. see 'ifconfig'.");
                    WRITER.lock().set_color(Color::LightGray, Color::Black);
                }
            }
            Err(e) => println!("[!!] network stack did not start: {}", e),
        }
    }

    serial_println!("[my_os] 6단계 초기화 완료. 사용자 셸을 띄워요.");
    println!();

    // --- 7. 사용자 셸 --------------------------------------------------------
    // 이제부터 커널 태스크 0번은 셸을 띄우고 기다리기만 해요.
    loop {
        match process::spawn("/", "/bin/shell", "") {
            Ok(pid) => {
                let code = scheduler::wait(pid).unwrap_or(0);
                WRITER.lock().set_color(Color::Yellow, Color::Black);
                println!("[kernel] shell exited (code {}), starting a new one", code);
                WRITER.lock().set_color(Color::LightGray, Color::Black);
            }
            Err(e) => panic!("cannot start /bin/shell: {:?}", e),
        }
    }
}

/// 보호 페이지 시험용 커널 태스크: 스택을 넉넉히 쓰며 끝없이 재귀해요.
fn stack_overflow_task(_: usize) {
    let depth = stack_overflow(0);
    println!("unreachable: {}", depth);
}

#[allow(unconditional_recursion)] // 일부러 끝없이 재귀해요.
fn stack_overflow(depth: u64) -> u64 {
    let local = [depth; 32]; // 한 번 부를 때마다 스택을 256바이트 넘게 써요.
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
    WRITER.lock().set_color(Color::LightGray, Color::Black);
    serial_println!("[ok] {}", args);
}

fn halt_forever() -> ! {
    loop {
        unsafe { asm!("hlt", options(nomem, nostack)) };
    }
}

/// 패닉이 나면 여기로 와요. 커널 모드에서 복구할 수 없는 예외가 나도 패닉을 불러요.
/// (사용자 프로그램의 잘못은 패닉이 아니라 그 프로세스만 끝내요. interrupts.rs를 보세요.)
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
