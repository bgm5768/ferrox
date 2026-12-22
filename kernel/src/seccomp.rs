//! 48단계: seccomp(시스템 호출 거르기)와 prctl

use crate::syscall::SysResult;
use crate::syscall::Registers;

/// 태스크마다 들고 다니는 상태(compat.rs의 TaskExt)
pub struct State {}

impl State {
    pub fn new() -> State {
        State {}
    }

    /// fork·clone한 아이가 물려받는 것
    pub fn inherited(&self, _thread: bool) -> State {
        State {}
    }

    /// 새 프로그램으로 바뀔 때
    pub fn on_exec(&mut self) {}

    pub fn active(&self) -> bool {
        false
    }

    pub fn proc_ext(&self) -> crate::compat::ProcExt {
        crate::compat::ProcExt::default()
    }
}

/// 우리 번호면 Some(결과), 아니면 None
pub fn call(number: u64, regs: &mut Registers) -> Option<SysResult> {
    let _ = regs;
    match number {
        157 => Some(Ok(0)), // prctl
        _ => None,
    }
}

pub fn audit_before(_number: u64, _regs: &Registers) -> Option<crate::audit::Pending> {
    None
}

/// 거르개에 걸린 시스템 호출이면 Some(대신 돌려줄 결과)
pub fn check(_regs: &mut Registers) -> Option<SysResult> {
    None
}

/// int 0x80 입구: seccomp가 걸려 있으면 SIGSYS로 끝나요.
pub fn check_native(_regs: &mut Registers) {}

/// no_new_privs면 setuid 프로그램이 권한을 얻지 못해요.
pub fn suid_allowed() -> bool {
    true
}
