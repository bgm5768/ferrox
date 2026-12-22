//! 48단계: POSIX 타이머(timer_create)와 값을 싣는 시그널(sigqueue)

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
}

/// 우리 번호면 Some(결과), 아니면 None
pub fn call(number: u64, regs: &mut Registers) -> Option<SysResult> {
    match number {
        129 => Some(crate::linux::sys_kill(regs.rdi as i32 as i64, regs.rsi)), // rt_sigqueueinfo
        _ => None,
    }
}

pub fn audit_before(_number: u64, _regs: &Registers) -> Option<crate::audit::Pending> {
    None
}
