//! (43단계) flock(2): 파일 하나를 통째로 잠가요(BSD 잠금).
//!
//! apk는 패키지 목록을 고치기 전에 /lib/apk/db/lock을 `flock(LOCK_EX | LOCK_NB)`로 잠가요. 42단계까지 flock은
//! 아무것도 안 하고 0을 돌려줘서, apk 두 개가 같은 목록을 동시에 고칠 수 있었어요.
//!
//! 리눅스처럼 잠금의 주인은 "열린 파일"(OpenFile)이에요. dup이나 fork로 나눈 번호는 같은 잠금을 같이 갖고,
//! 같은 파일을 open을 두 번 해서 얻은 번호끼리는 서로 막아요. 마지막 번호가 닫히면(OpenFile::drop) 풀려요.
//! fcntl의 F_SETLK(POSIX 줄 단위 잠금)는 아직 "잘 잠갔다"고만 해요.

use alloc::vec::Vec;

use crate::lock::SpinLock;
use crate::syscall::SysError;
use crate::task::{Handle, OpenFile};

const LOCK_SH: u64 = 1;
const LOCK_EX: u64 = 2;
const LOCK_NB: u64 = 4;
const LOCK_UN: u64 = 8;

struct Lock {
    /// 파일(아이노드) 번호
    key: u64,
    /// 주인: 열린 파일의 주소
    owner: usize,
    exclusive: bool,
}

static LOCKS: SpinLock<Vec<Lock>> = SpinLock::new(Vec::new());

fn key_of(open: &OpenFile) -> Option<u64> {
    match &open.handle {
        Handle::File { file, .. } | Handle::Dir { file, .. } => {
            let k = crate::linuxfs::fifo_key(*file);
            (k != u64::MAX).then_some(k)
        }
        _ => None,
    }
}

/// 잠그거나(된 것이면 true) 막혀 있으면 false.
fn try_lock(key: u64, owner: usize, exclusive: bool) -> bool {
    let mut t = LOCKS.lock();
    let blocked = t.iter().any(|l| l.key == key && l.owner != owner && (l.exclusive || exclusive));
    if blocked {
        return false;
    }
    match t.iter_mut().find(|l| l.key == key && l.owner == owner) {
        Some(l) => l.exclusive = exclusive, // 이미 가진 잠금은 공유 <-> 독점으로 바꿔요.
        None => t.push(Lock { key, owner, exclusive }),
    }
    true
}

pub fn sys_flock(fd: u64, op: u64) -> Result<u64, SysError> {
    let open = crate::syscall::file(fd)?;
    let Some(key) = key_of(&open) else {
        return Ok(0); // 파이프·소켓 같은 것은 잠글 게 없어요(예전처럼 0).
    };
    let owner = alloc::sync::Arc::as_ptr(&open) as usize;
    let nb = op & LOCK_NB != 0;
    match op & !LOCK_NB {
        LOCK_UN => {
            LOCKS.lock().retain(|l| l.owner != owner);
            Ok(0)
        }
        LOCK_SH | LOCK_EX => {
            let exclusive = op & !LOCK_NB == LOCK_EX;
            loop {
                if try_lock(key, owner, exclusive) {
                    return Ok(0);
                }
                if nb {
                    return Err(SysError::Again); // EWOULDBLOCK
                }
                if crate::scheduler::signal_pending() {
                    return Err(SysError::Interrupted);
                }
                // 풀릴 때 깨우는 줄은 없어요. 0.02초마다 다시 봐요(apk --wait 같은 드문 경우라 충분해요).
                crate::scheduler::sleep(2);
            }
        }
        _ => Err(SysError::Invalid),
    }
}

/// 열린 파일이 진짜로 닫힐 때(OpenFile::drop) 그 파일의 잠금을 풀어요.
pub fn release(open: &OpenFile) {
    if key_of(open).is_none() {
        return;
    }
    let owner = open as *const OpenFile as usize;
    let mut t = LOCKS.lock();
    if !t.is_empty() {
        t.retain(|l| l.owner != owner);
    }
}
