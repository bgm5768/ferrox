//! (20단계) 가상 터미널(pty, pseudo-terminal)
//!
//! 터미널 한 쌍이에요. 한쪽(주인, master)은 /dev/ptmx를 연 프로그램이 들고, 다른 쪽(하인, slave)은
//! /dev/pts/N이라는 진짜 터미널처럼 보여요. 하인 쪽에서 돌아가는 프로그램(셸, vi, nano)은 키보드와
//! 화면 앞에 있다고 믿지만, 사실 키는 주인 쪽이 write한 바이트이고 화면은 주인 쪽이 read하는 바이트예요.
//!
//!   script, sudo, ssh 서버, screen  ──write──▶ [ 줄 규칙(termios) ] ──read──▶  셸 (/dev/pts/0)
//!   (주인 쪽, /dev/ptmx)            ◀──read─── [ out 버퍼 ]      ◀──write──
//!
//! 줄 규칙은 콘솔과 똑같은 tty.rs의 Terminal이에요. 이 파일은 pty를 만들고(번호 고르기),
//! /dev/pts/N 이름으로 찾고, 닫힐 때 정리하는 일만 해요.
//!
//! 열고 닫기(리눅스와 같아요)
//!   - open("/dev/ptmx")가 새 쌍을 만들어요. 처음엔 잠겨 있어서(unlockpt 전) 하인 쪽을 열 수 없어요.
//!   - 하인 쪽을 모두 닫으면 주인 쪽 read는 EIO예요. 주인 쪽을 닫으면 하인 쪽 세션에 SIGHUP이 가요.
//!   - 두 쪽이 다 닫히면 번호를 다시 써요.

use crate::lock::IrqLock;
use crate::syscall::SysError;
use crate::tty::Terminal;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

/// 동시에 열 수 있는 pty 수
pub const MAX_PTYS: usize = 64;

static PTYS: IrqLock<Vec<Weak<Terminal>>> = IrqLock::new(Vec::new());

/// /dev/ptmx를 열었어요: 새 pty를 만들어요. 연 사람이 /dev/pts/N의 주인이 돼요.
pub fn open_master() -> Result<Arc<Terminal>, SysError> {
    let cred = crate::vfs::cred();
    let mut table = PTYS.lock();
    let slot = match table.iter().position(|w| w.strong_count() == 0) {
        Some(i) => i,
        None if table.len() < MAX_PTYS => {
            table.push(Weak::new());
            table.len() - 1
        }
        None => return Err(SysError::NoSpace),
    };
    let t = Arc::new(Terminal::new(slot as u32, crate::pipe::new_wait_id()));
    t.owner.store(cred.euid, Ordering::SeqCst);
    table[slot] = Arc::downgrade(&t);
    drop(table);
    crate::serial_println_limited!("[pty] #{} /dev/pts/{} 만듦", crate::scheduler::current_id(), slot);
    Ok(t)
}

/// /dev/pts/N
pub fn get(index: usize) -> Option<Arc<Terminal>> {
    let t = PTYS.lock().get(index)?.upgrade()?;
    // 주인 쪽이 닫힌 pty는 /dev/pts에서 사라져요(아직 하인 쪽을 쥔 프로그램만 남아요).
    if t.master_open.load(Ordering::SeqCst) { Some(t) } else { None }
}

/// /dev/pts의 목록
pub fn list() -> Vec<u32> {
    let table = PTYS.lock();
    let mut v = Vec::new();
    for (i, w) in table.iter().enumerate() {
        if let Some(t) = w.upgrade() {
            if t.master_open.load(Ordering::SeqCst) {
                v.push(i as u32);
            }
        }
    }
    v
}

/// 하인 쪽을 열어요(잠겨 있으면 EIO).
pub fn open_slave(t: &Arc<Terminal>) -> Result<(), SysError> {
    if t.locked.load(Ordering::SeqCst) || !t.master_open.load(Ordering::SeqCst) {
        return Err(SysError::Io);
    }
    slave_opened(t);
    Ok(())
}

/// 하인 쪽을 가리키는 열린 파일이 하나 생겼어요(/dev/tty로 다시 열 때도).
pub fn slave_opened(t: &Terminal) {
    t.slaves.fetch_add(1, Ordering::SeqCst);
    t.slave_seen.store(true, Ordering::SeqCst);
}

/// 하인 쪽 열린 파일이 닫혔어요.
pub fn slave_closed(t: &Terminal) {
    let left = t.slaves.fetch_sub(1, Ordering::SeqCst).saturating_sub(1);
    if left == 0 {
        crate::scheduler::wake_pipe_waiters(t.id);
    }
}

/// 주인 쪽이 닫혔어요.
pub fn master_closed(t: &Terminal) {
    crate::serial_println_limited!("[pty] /dev/pts/{} 주인 쪽 닫힘(행업)", t.index);
    t.hangup();
}
