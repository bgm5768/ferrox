//! bad: 일부러 규칙을 어기는 프로그램. 커널이 이 프로세스만 끝내고 계속 도는지 봐요.
//!
//!   bad kernel   커널 메모리(힙, 0x5000_0000_0000)를 읽어요     -> 페이지 폴트로 강제 종료
//!   bad vga      옛 VGA 화면 메모리(0xb8000)에 직접 써요         -> 페이지 폴트로 강제 종료
//!                (7단계부터 화면은 프레임버퍼지만, 그 주소든 프레임버퍼든 커널 페이지라 못 써요)
//!   bad cli      인터럽트를 끄는 특권 명령 cli를 실행해요        -> 일반 보호 예외로 강제 종료
//!   bad hlt      CPU를 멈추는 특권 명령 hlt를 실행해요            -> 일반 보호 예외로 강제 종료
//!   bad stack    끝없이 재귀해서 스택을 넘쳐요                    -> 보호 페이지에 닿아 강제 종료
//!   bad null     널 포인터(0번지)를 읽어요                        -> 강제 종료
//!   bad code     자기 코드(실행 전용 페이지)에 써요               -> 강제 종료
//!   bad syscall  커널 주소를 write 시스템 호출에 넘겨요           -> 커널이 거절(-EFAULT), 프로그램은 계속

#![no_std]
#![no_main]

use core::arch::asm;
use ulib::println;

ulib::entry!(main);

fn main(args: &str) -> i64 {
    let what = args.trim();
    match what {
        "kernel" => {
            println!("bad: reading kernel memory at 0x500000000000 ...");
            let value = unsafe { (0x5000_0000_0000 as *const u64).read_volatile() };
            println!("bad: read {:#x}?! (this should never print)", value);
        }
        "vga" => {
            println!("bad: writing to the screen memory at 0xb8000 directly ...");
            unsafe { (0xb8000 as *mut u16).write_volatile(0x4f21) };
        }
        "cli" => {
            println!("bad: running cli (turn off interrupts) ...");
            unsafe { asm!("cli") };
        }
        "hlt" => {
            println!("bad: running hlt (stop the CPU) ...");
            unsafe { asm!("hlt") };
        }
        "stack" => {
            println!("bad: recursing forever ...");
            let depth = recurse(0);
            println!("depth {}", depth);
        }
        "null" => {
            println!("bad: reading address 0 ...");
            let value = unsafe { core::ptr::null::<u64>().read_volatile() };
            println!("{}", value);
        }
        "code" => {
            println!("bad: writing into my own code ...");
            let target = main as *const () as *mut u8;
            unsafe { target.write_volatile(0xcc) };
        }
        "syscall" => {
            println!("bad: asking the kernel to print kernel memory at 0x500000000000 ...");
            let fake = unsafe { core::slice::from_raw_parts(0x5000_0000_0000 as *const u8, 16) };
            match ulib::write(1, fake) {
                Ok(n) => println!("bad: kernel printed {} bytes?!", n),
                Err(e) => println!("bad: kernel said no ({}), still alive", e),
            }
            return 0;
        }
        _ => {
            println!("usage: bad kernel|vga|cli|hlt|stack|null|code|syscall");
            return 1;
        }
    }
    println!("bad: still running?! protection failed");
    2
}

fn recurse(depth: u64) -> u64 {
    let local = [depth; 64];
    core::hint::black_box(&local);
    recurse(depth + 1) + local[0]
}
