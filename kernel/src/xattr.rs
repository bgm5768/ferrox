//! 48단계: 확장 속성(setxattr, getxattr ...)

use crate::syscall::SysResult;
use crate::syscall::Registers;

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
