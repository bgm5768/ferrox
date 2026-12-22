//! 48단계: 그 밖의 시스템 호출(robust futex, sendmmsg, kcmp ...)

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
    let _ = regs;
    match number {
        273 => Some(Ok(0)), // set_robust_list
        _ => None,
    }
}

pub fn audit_before(_number: u64, _regs: &Registers) -> Option<crate::audit::Pending> {
    None
}
