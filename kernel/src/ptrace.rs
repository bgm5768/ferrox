//! 48단계: ptrace. 다른 프로세스를 멈추고 들여다보기(strace)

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

    /// 시스템 호출마다 멈춰야 하나요?
    pub fn wants_syscalls(&self) -> bool {
        false
    }

    pub fn tracer_pid(&self) -> u64 {
        0
    }
}

/// 우리 번호면 Some(결과), 아니면 None
pub fn call(number: u64, regs: &mut Registers) -> Option<SysResult> {
    let _ = regs;
    match number {
        _ => None,
    }
}

pub fn audit_before(_number: u64, _regs: &Registers) -> Option<crate::audit::Pending> {
    None
}

/// 시스템 호출에 들어가기 전. Some이면 시스템 호출을 하지 않아요.
pub fn syscall_enter(_regs: &mut Registers) -> Option<SysResult> {
    None
}

/// 시스템 호출이 끝난 뒤
pub fn syscall_exit(_regs: &mut Registers, _number: u64) {}

/// root가 아닌 프로세스가 지켜보는 동안에는 setuid 프로그램이 권한을 얻지 못해요.
pub fn suid_allowed() -> bool {
    true
}
