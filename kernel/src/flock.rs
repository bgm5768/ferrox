//! (43단계) flock(2): 파일 하나를 통째로 잠가요(BSD 잠금).
//!
//! apk는 패키지 목록을 고치기 전에 /lib/apk/db/lock을 `flock(LOCK_EX | LOCK_NB)`로 잠가요. 42단계까지 flock은
//! 아무것도 안 하고 0을 돌려줘서, apk 두 개가 같은 목록을 동시에 고칠 수 있었어요.
//!
//! 리눅스처럼 잠금의 주인은 "열린 파일"(OpenFile)이에요. dup이나 fork로 나눈 번호는 같은 잠금을 같이 갖고,
//! 같은 파일을 open을 두 번 해서 얻은 번호끼리는 서로 막아요. 마지막 번호가 닫히면(OpenFile::drop) 풀려요.
//! fcntl의 F_SETLK(POSIX 줄 단위 잠금)는 아직 "잘 잠갔다"고만 해요.
//!
//! (43단계 점검) 공유를 독점으로 바꾸다 막히면 리눅스처럼 가진 잠금을 먼저 내려놓아요. 안 그러면 공유를 쥔 둘이
//! 함께 독점을 청할 때 서로를 영원히 기다려요. 그래서 LOCK_NB로 바꾸다 막혀도 원래 잠금은 없어져요(리눅스와 같아요).
//!
//! (43단계 점검) 기다리며 잘 때는 열린 파일(Arc)을 쥐지 않아요. 자는 스레드는 그 자리에서 없어질 수 있어서(다른
//! 스레드의 exec), 쥔 채로 없어지면 열린 파일이 영영 안 닫히고 나중에 잡은 잠금도 안 풀려요.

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

pub static FLOCK_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("flock", crate::lock::rank::FLOCK);

/// 이 락 안에서는 Vec를 늘리는 것(힙) 말고 다른 락을 잡지 않아요.
static LOCKS: SpinLock<Vec<Lock>> = SpinLock::named(&FLOCK_CLASS, Vec::new());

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
        // 바꾸려던 내 잠금은 내려놓아요(리눅스처럼). 둘이 서로를 기다리지 않게요.
        t.retain(|l| !(l.key == key && l.owner == owner && l.exclusive != exclusive));
        return false;
    }
    match t.iter_mut().find(|l| l.key == key && l.owner == owner) {
        Some(l) => l.exclusive = exclusive, // 이미 가진 잠금은 공유 <-> 독점으로 바꿔요.
        None => t.push(Lock { key, owner, exclusive }),
    }
    true
}

pub fn sys_flock(fd: u64, op: u64) -> Result<u64, SysError> {
    let op = op as u32 as u64; // 리눅스의 op는 32비트예요.
    // (43단계 점검) 잘못된 op는 파일 종류와 상관없이 EINVAL이에요(리눅스처럼).
    if !matches!(op & !LOCK_NB, LOCK_SH | LOCK_EX | LOCK_UN) {
        return Err(SysError::Invalid);
    }
    let mut waiting_for = None;
    loop {
        if attempt(fd, op, &mut waiting_for)? {
            return Ok(0);
        }
        if op & LOCK_NB != 0 {
            return Err(SysError::Again); // EWOULDBLOCK
        }
        // 풀릴 때 깨우는 줄은 없어요. 0.02초마다 다시 봐요(apk --wait 같은 드문 경우라 충분해요).
        if !crate::scheduler::signal_pending() {
            crate::scheduler::sleep(2);
        }
        // 자는 동안 온 시그널부터 봐요. 안 그러면 SIGSTOP을 받은 프로세스가 잠금을 잡은 채로 멈춰요.
        if crate::scheduler::signal_pending() {
            return Err(SysError::Interrupted);
        }
    }
}

/// 한 번 해 봐요. 막혀 있으면 false. 열린 파일은 이 함수 안에서만 쥐어요(위의 설명).
/// waiting_for: 처음 본 열린 파일. 기다리는 사이 다른 스레드가 번호를 닫거나 딴 파일로 바꿨으면 EBADF예요.
fn attempt(fd: u64, op: u64, waiting_for: &mut Option<usize>) -> Result<bool, SysError> {
    let open = crate::syscall::file(fd)?;
    // (43단계 점검) O_PATH 번호는 권한을 묻지 않고 얻은 거라 잠글 수 없어요(리눅스처럼 EBADF).
    if open.path_only() {
        return Err(SysError::BadFd);
    }
    let Some(key) = key_of(&open) else {
        return Ok(true); // 파이프·소켓 같은 것은 잠글 게 없어요(예전처럼 0).
    };
    let owner = alloc::sync::Arc::as_ptr(&open) as usize;
    if *waiting_for.get_or_insert(owner) != owner {
        return Err(SysError::BadFd);
    }
    if op & !LOCK_NB == LOCK_UN {
        LOCKS.lock().retain(|l| l.owner != owner);
        return Ok(true);
    }
    Ok(try_lock(key, owner, op & !LOCK_NB == LOCK_EX))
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
