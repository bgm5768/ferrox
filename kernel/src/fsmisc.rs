//! 48단계: 파일 쪽 나머지(sendfile, splice, 파일 잠금, fallocate ...)

use crate::syscall::SysResult;
use crate::syscall::Registers;

/// 우리 번호면 Some(결과), 아니면 None
pub fn call(number: u64, regs: &mut Registers) -> Option<SysResult> {
    match number {
        40 => Some(Err(crate::syscall::SysError::Invalid)), // sendfile. busybox는 이러면 read/write로 바꿔 복사해요.
        73 => Some(crate::syscall::file(regs.rdi).map(|_| 0)), // flock
        285 => Some(Err(crate::syscall::SysError::OpNotSupp)), // fallocate
        _ => None,
    }
}

pub fn audit_before(_number: u64, _regs: &Registers) -> Option<crate::audit::Pending> {
    None
}
