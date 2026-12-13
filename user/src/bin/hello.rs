//! hello: 두 번째 사용자 프로그램. 프로세스마다 주소 공간이 따로라는 걸 보여 줘요.
//!
//! 전역 변수 MARK에 자기 프로세스 번호를 적고, 3초 동안 자요. 그동안 다른 hello가
//! 같은 주소(같은 프로그램이라 MARK의 주소도 똑같아요)에 자기 번호를 적어요.
//! 깨어나서 다시 읽었을 때 여전히 자기 번호면, 두 프로세스의 "같은 주소"가
//! 서로 다른 물리 메모리를 가리킨다는 뜻이에요. 셸에서 `hello &` 다음에 `hello`를 쳐 보세요.

#![no_std]
#![no_main]

use core::ptr::{addr_of, addr_of_mut};
use ulib::{color, println};

ulib::entry!(main);

/// 프로그램의 .data 구역에 있는 변수. 모든 hello 프로세스에서 주소가 같아요.
static mut MARK: u64 = 0;

fn main(args: &str) -> i64 {
    let pid = ulib::getpid();
    let address = addr_of!(MARK) as u64;
    if args.is_empty() {
        println!("hello from user space! I am process {}", pid);
    } else {
        println!("hello from user space! I am process {}, args: \"{}\"", pid, args);
    }
    unsafe { addr_of_mut!(MARK).write_volatile(pid) };
    println!("  pid {}: wrote {} at {:#x}, sleeping 3 s ...", pid, pid, address);
    ulib::sleep_ms(3000);
    let seen = unsafe { addr_of!(MARK).read_volatile() };
    if seen == pid {
        println!("  pid {}: {:#x} still holds {}{} (my own copy){}", pid, address, seen, color::GREEN, color::RESET);
        0
    } else {
        println!("  pid {}: {}{:#x} changed to {}!{}", pid, color::RED, address, seen, color::RESET);
        1
    }
}
