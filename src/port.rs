//! x86 I/O 포트 읽기/쓰기.
//!
//! x86 CPU에는 메모리와 별도로 "I/O 포트"라는 주소 공간이 있어요.
//! 시리얼 칩, 화면 커서, (2단계의) 키보드 같은 장치와 이걸로 대화해요.
//! in/out 명령으로만 접근할 수 있어서 인라인 어셈블리를 써요.

use core::arch::asm;

/// 포트에 1바이트를 써요. 잘못된 포트에 쓰면 장치가 이상하게 동작할 수 있어서 unsafe예요.
pub unsafe fn outb(port: u16, value: u8) {
    unsafe { asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags)) };
}

/// 포트에서 1바이트를 읽어요.
pub unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    unsafe { asm!("in al, dx", out("al") value, in("dx") port, options(nomem, nostack, preserves_flags)) };
    value
}

/// 포트에 2바이트(워드)를 써요. 디스크(ATA)는 데이터를 16비트씩 주고받아요.
pub unsafe fn outw(port: u16, value: u16) {
    unsafe { asm!("out dx, ax", in("dx") port, in("ax") value, options(nomem, nostack, preserves_flags)) };
}

/// 포트에서 2바이트(워드)를 읽어요.
pub unsafe fn inw(port: u16) -> u16 {
    let value: u16;
    unsafe { asm!("in ax, dx", out("ax") value, in("dx") port, options(nomem, nostack, preserves_flags)) };
    value
}

/// 포트에 4바이트(더블워드)를 써요. PCI 설정 공간은 32비트씩 주고받아요.
pub unsafe fn outl(port: u16, value: u32) {
    unsafe { asm!("out dx, eax", in("dx") port, in("eax") value, options(nomem, nostack, preserves_flags)) };
}

/// 포트에서 4바이트(더블워드)를 읽어요.
pub unsafe fn inl(port: u16) -> u32 {
    let value: u32;
    unsafe { asm!("in eax, dx", out("eax") value, in("dx") port, options(nomem, nostack, preserves_flags)) };
    value
}
