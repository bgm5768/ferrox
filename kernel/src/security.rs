//! (14단계) CPU가 돕는 보안 기능
//!
//! - NX(실행 금지 비트): 데이터 페이지(스택, 힙, 파일 내용)에서는 코드를 실행할 수 없어요.
//!   4단계부터 페이지마다 NO_EXECUTE를 붙였고, 이제 W^X(쓰기와 실행을 동시에 허락하지 않음)도 지켜요.
//! - SMEP: 커널 모드에서 사용자 페이지의 코드를 실행하면 CPU가 막아요. 커널 버그로 사용자가 만든
//!   코드로 뛰어드는 공격(ret2usr)을 막아 줘요.
//! - UMIP: 사용자 프로그램이 sgdt/sidt 같은 명령으로 커널 주소를 엿보지 못하게 해요.
//! - W^X: mmap/mprotect가 쓰기와 실행을 한꺼번에 달라고 하면 EACCES로 거절해요. 프로그램 파일에
//!   쓰기와 실행이 함께 켜진 구역이 있으면 실행하지 않아요. (리눅스는 기본으로 허락하고,
//!   SELinux execmem이나 PaX MPROTECT를 켜야 이렇게 막아요.)
//! - ASLR: 프로그램마다 스택 꼭대기(0~1 MiB), brk 힙 시작(0~32 MiB), mmap 시작(0~64 GiB)을
//!   무작위로 정해요. 공격자가 주소를 미리 알기 어렵게요. 정적 링크 프로그램의 코드 자체는
//!   제자리(0x400000)예요. 리눅스도 PIE가 아닌 프로그램은 그래요.
//! - SMAP(커널이 실수로 사용자 메모리를 읽고 쓰는 것을 막음)은 아직이에요. 커널이 시스템 호출
//!   인자를 사용자 주소로 바로 읽기 때문에, 먼저 copy_from_user 같은 통로로 모아야 해요(로드맵).

use core::arch::asm;
use core::arch::x86_64::__cpuid_count;
use core::sync::atomic::{AtomicBool, Ordering};

pub static SMEP: AtomicBool = AtomicBool::new(false);
pub static UMIP: AtomicBool = AtomicBool::new(false);
pub static NX: AtomicBool = AtomicBool::new(false);

const CR4_UMIP: u64 = 1 << 11;
const CR4_SMEP: u64 = 1 << 20;

/// CPU마다 불러요(CR4는 CPU마다 따로 있어요). CPU가 지원하는 것만 켜요.
pub fn enable_cpu_features() {
    let leaf7 = unsafe { __cpuid_count(7, 0) };
    let has_smep = leaf7.ebx & (1 << 7) != 0;
    let has_umip = leaf7.ecx & (1 << 2) != 0;
    let mut cr4: u64;
    unsafe { asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags)) };
    if has_smep {
        cr4 |= CR4_SMEP;
    }
    if has_umip {
        cr4 |= CR4_UMIP;
    }
    unsafe { asm!("mov cr4, {}", in(reg) cr4, options(nostack, preserves_flags)) };
    SMEP.store(has_smep, Ordering::Relaxed);
    UMIP.store(has_umip, Ordering::Relaxed);
    let efer = {
        let (lo, hi): (u32, u32);
        unsafe { asm!("rdmsr", in("ecx") 0xc000_0080u32, out("eax") lo, out("edx") hi, options(nostack, preserves_flags)) };
        ((hi as u64) << 32) | lo as u64
    };
    NX.store(efer & (1 << 11) != 0, Ordering::Relaxed);
}

/// W^X 위반 횟수(통계)
pub static WX_DENIED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// mmap/mprotect의 prot에 쓰기(2)와 실행(4)이 같이 있으면 거절해요.
pub fn check_wx(prot: u64, what: &str) -> Result<(), crate::syscall::SysError> {
    if prot & 2 != 0 && prot & 4 != 0 {
        WX_DENIED.fetch_add(1, Ordering::Relaxed);
        crate::serial_println!("[security] W^X: {}가 쓰기+실행을 함께 달라고 해서 거절했어요", what);
        return Err(crate::syscall::SysError::Access);
    }
    Ok(())
}

/// 0..max 페이지 중 무작위 개수만큼의 바이트
pub fn random_pages(max: u64) -> u64 {
    (crate::random::next() % max) * crate::memory::PAGE_SIZE
}

/// mmap 시작 주소: MMAP_BASE + 0~64 GiB(페이지 단위). MMAP_END까지 여유가 충분해요(320 GiB).
pub fn random_mmap_base() -> u64 {
    crate::vm::MMAP_BASE + random_pages(16 * 1024 * 1024)
}

/// 스택 꼭대기를 내릴 바이트 수: 0~1 MiB, 16바이트 단위
pub fn random_stack_offset() -> u64 {
    (crate::random::next() % 65536) * 16
}

pub fn summary() -> alloc::string::String {
    let on = |b: &AtomicBool| if b.load(Ordering::Relaxed) { "on" } else { "off" };
    alloc::format!("NX {}, W^X on, SMEP {}, UMIP {}, ASLR on", on(&NX), on(&SMEP), on(&UMIP))
}
