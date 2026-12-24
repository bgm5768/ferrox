//! 48단계: 그 밖의 시스템 호출.
//!
//!   - robust futex(set/get_robust_list): 잠금을 쥔 채 끝난 스레드의 잠금에 "주인이 죽었다"고 적어 줘요.
//!   - sendmmsg·recvmmsg, epoll_pwait2, sched_setattr·getattr, kcmp, membarrier, ioprio_set·get, pkey_*
//!   - mremap, madvise, msync: realloc이 복사 없이 커지고, MADV_DONTNEED가 정말 비워요.
//!   - getrusage·times: 끝난 스레드와 기다려 준 자식이 쓴 CPU 시간까지
//!
//! 지킬 수 없는 부탁은 받는 척하지 않아요(예: MADV_WIPEONFORK는 EINVAL, 실시간 스케줄링은 EPERM).

use crate::lock::IrqLock;
use crate::memory::{self, PAGE_SIZE, USER_END, USER_START, WRITABLE};
use crate::scheduler;
use crate::syscall::{self, Registers, SysError, SysResult};
use crate::vm::{self, Kind, Region};
use alloc::vec::Vec;
use core::sync::atomic::{fence, AtomicU32, Ordering};

/// 태스크마다 들고 다니는 상태(compat.rs의 TaskExt)
pub struct State {
    /// set_robust_list가 알려 준 목록 머리(사용자 주소). 0이면 없음
    robust: u64,
    /// ioprio_set의 값(등급 << 13 | 단계). 디스크 줄이 하나라 적어 두기만 해요.
    ioprio: u16,
    /// sched_setscheduler로 고른 정책(0 OTHER, 3 BATCH, 5 IDLE). 스케줄러는 셋을 같게 다뤄요.
    policy: u8,
    /// membarrier 등록(프로세스의 스레드가 모두 같은 값)
    membarrier: u32,
    /// 이 프로세스에서 먼저 끝난 스레드들이 쓴 CPU 틱(살아 있는 스레드가 모두 같은 값)
    /// 기다려 준(wait) 자식들이 쓴 CPU 틱(살아 있는 스레드가 모두 같은 값)
    child_ticks: u64,
}

impl State {
    pub fn new() -> State {
        State { robust: 0, ioprio: 0, policy: 0, membarrier: 0, child_ticks: 0 }
    }

    /// fork·clone한 아이가 물려받는 것. robust 목록은 스레드마다 스스로 다시 알려요(리눅스와 같아요).
    pub fn inherited(&self, thread: bool) -> State {
        State {
            robust: 0,
            ioprio: self.ioprio,
            policy: self.policy,
            membarrier: self.membarrier,
            child_ticks: if thread { self.child_ticks } else { 0 },
        }
    }

    /// 새 프로그램으로 바뀔 때(robust 목록은 exit_robust가 옛 주소 공간에서 먼저 처리했어요)
    pub fn on_exec(&mut self) {
        self.robust = 0;
        self.membarrier = 0;
    }
}

/// 우리 번호면 Some(결과), 아니면 None
pub fn call(number: u64, regs: &mut Registers) -> Option<SysResult> {
    let (a, b, c, d, e) = (regs.rdi, regs.rsi, regs.rdx, regs.r10, regs.r8);
    Some(match number {
        25 => mremap(a, b, c, d, e),
        26 => msync(a, b, c),
        28 => madvise(a, b, c),
        251 => ioprio_set(a, b, c),
        252 => ioprio_get(a, b),
        273 => set_robust_list(a, b),
        274 => get_robust_list(a, b, c),
        299 => recvmmsg(a, b, c, d, e),
        307 => sendmmsg(a, b, c, d),
        312 => kcmp(a, b, c, d, e),
        314 => sched_setattr(a, b, c),
        315 => sched_getattr(a, b, c, d),
        324 => membarrier(a, b),
        // pkey_mprotect·pkey_alloc·pkey_free: 이 CPU 기능(PKU)을 켜지 않아요. 리눅스도 없는 CPU에서 이렇게 답해요.
        329 if d as i32 == -1 => crate::linux::sys_mprotect(a, b, c),
        329 => Err(SysError::Invalid),
        330 => if a != 0 || b & !3 != 0 { Err(SysError::Invalid) } else { Err(SysError::NoSpace) },
        331 => Err(SysError::Invalid),
        441 => epoll_pwait2(a, b, c, d, e),
        78 => crate::linuxfs::sys_getdents(a, b, c),
        _ => return crate::mqueue::call(number, regs),
    })
}

pub fn audit_before(_number: u64, _regs: &Registers) -> Option<crate::audit::Pending> {
    None
}

// ---- robust futex ---------------------------------------------------------------------------

const FUTEX_WAITERS: u32 = 0x8000_0000;
const FUTEX_OWNER_DIED: u32 = 0x4000_0000;
const FUTEX_TID_MASK: u32 = 0x3fff_ffff;
/// struct robust_list_head의 크기
const ROBUST_HEAD: u64 = 24;
/// 고리가 꼬여 있어도 끝나게(리눅스의 ROBUST_LIST_LIMIT)
const ROBUST_LIMIT: usize = 2048;

fn set_robust_list(head: u64, len: u64) -> SysResult {
    if len != ROBUST_HEAD {
        return Err(SysError::Invalid);
    }
    scheduler::with_current(|t| t.x.misc.robust = head);
    Ok(0)
}

fn get_robust_list(tid: u64, head_out: u64, len_out: u64) -> SysResult {
    let tid = if tid as u32 == 0 { scheduler::current_id() } else { tid as u32 as u64 };
    let head = with_visible(tid, |t| t.x.misc.robust)?;
    crate::linux::write_user(len_out, &ROBUST_HEAD.to_le_bytes())?;
    crate::linux::write_user(head_out, &head.to_le_bytes())?;
    Ok(0)
}

/// 이 번호의 스레드를 들여다볼 자격이 있으면(내 것이거나 ptrace로 붙을 수 있으면) 봐요.
fn with_visible<R>(tid: u64, f: impl FnOnce(&crate::task::Task) -> R) -> Result<R, SysError> {
    let me = crate::vfs::cred();
    let my_group = scheduler::current_tgid();
    let mut f = Some(f);
    let mut out = Err(SysError::NoProcess);
    scheduler::with_each(|t| {
        if t.id != tid || !t.is_user() || t.state == crate::task::State::Finished || f.is_none() {
            return;
        }
        let g = f.take().unwrap();
        out = if t.tgid == my_group || crate::ptrace::may_access(&me, t) { Ok(g(t)) } else { Err(SysError::Perm) };
    });
    out
}

/// 지금 스레드가 끝나거나 exec해요: 쥐고 있던 robust 잠금마다 FUTEX_OWNER_DIED를 적고 기다리는 하나를 깨워요.
/// 목록은 사용자 메모리라 무엇이 들어 있을지 몰라요. 붙어 있는 페이지만 읽고(끝나는 길에 메모리를 새로 받지 않게),
/// 잘못된 주소를 만나면 거기서 그만두고, 많아야 2048개만 봐요. 두 번 불러도 괜찮아요(목록은 한 번만 꺼내요).
pub fn exit_robust() {
    let head = scheduler::with_current(|t| core::mem::take(&mut t.x.misc.robust));
    if head != 0 {
        // 다른 스레드가 목록이 있는 메모리를 돌려주지 못하게(munmap도 이 잠금 아래예요).
        let _bkl = crate::smp::bkl_enter_at(crate::smp::SITE_OTHER);
        release_robust(&[(scheduler::current_id(), head)]);
    }
}

/// exec 직전: 이 프로세스의 모든 스레드가 알려 준 (스레드 번호, 목록 머리). 다른 스레드를 끝낸 뒤 release_robust에 줘요.
pub fn robust_lists() -> Vec<(u64, u64)> {
    let me = scheduler::current_tgid();
    let mut all = Vec::new();
    scheduler::with_each(|t| {
        if t.tgid == me && t.x.misc.robust != 0 {
            all.push((t.id, core::mem::take(&mut t.x.misc.robust)));
        }
    });
    all
}

/// 지금 주소 공간에 있는 이 목록들의 잠금을 "주인이 죽었다"로 바꿔요.
pub fn release_robust(lists: &[(u64, u64)]) {
    let l4 = scheduler::with_current(|t| t.user.as_ref().map_or(0, |u| u.l4));
    if l4 != 0 {
        for &(tid, head) in lists {
            release_one(l4, tid as u32, head);
        }
    }
}

fn release_one(l4: u64, tid: u32, head: u64) {
    let word = |at: u64| -> Option<u64> {
        memory::translate(l4, vm::page_down(at))?;
        memory::translate(l4, vm::page_down(at.checked_add(7)?))?;
        Some(u64::from_le_bytes(syscall::user_bytes(at, 8).ok()?.try_into().unwrap()))
    };
    let (Some(first), Some(offset), Some(pending)) = (word(head), word(head.wrapping_add(8)), word(head.wrapping_add(16))) else { return };
    // 칸의 맨 아래 비트는 "PI 잠금" 표시예요.
    let death = |entry: u64, is_pending: bool| -> Option<()> {
        let pi = entry & 1 != 0;
        let at = (entry & !1).wrapping_add(offset);
        if at % 4 != 0 {
            return None;
        }
        memory::translate(l4, vm::page_down(at))?;
        syscall::check_user(at, 4, true).ok()?;
        let futex = unsafe { AtomicU32::from_ptr(at as *mut u32) };
        let wake = || {
            let (k, a) = crate::linux::futex_key(l4, at);
            scheduler::futex_wake(k, a, 1);
        };
        loop {
            let v = futex.load(Ordering::SeqCst);
            if v & FUTEX_TID_MASK != tid {
                // 풀기를 막 마쳤는데(0) 깨우기 전에 끝났을 수 있어요: 대신 깨워요.
                if is_pending && !pi && v == 0 {
                    wake();
                }
                return Some(());
            }
            let new = (v & FUTEX_WAITERS) | FUTEX_OWNER_DIED;
            if futex.compare_exchange(v, new, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                if !pi && v & FUTEX_WAITERS != 0 {
                    wake();
                }
                return Some(());
            }
        }
    };
    let mut entry = first;
    for _ in 0..ROBUST_LIMIT {
        if entry & !1 == head {
            break;
        }
        // 다음 칸을 먼저 읽어요: 주인이 죽었다고 적는 순간 다른 스레드가 그 칸을 가져갈 수 있어요.
        let next = word(entry & !1);
        if entry & !1 != pending & !1 && death(entry, false).is_none() {
            break;
        }
        match next {
            Some(n) => entry = n,
            None => break,
        }
    }
    if pending & !1 != 0 {
        let _ = death(pending, true);
    }
}

// ---- CPU 시간 ---------------------------------------------------------------------------------

/// 아직 부모가 기다려 주지 않은(좀비) 프로세스들이 쓴 틱: (pid, 틱)
static SPENT: IrqLock<Vec<(u64, u64)>> = IrqLock::new(Vec::new());
const SPENT_MAX: usize = 1024;

/// 프로세스가 끝나 좀비가 됐어요(스케줄러 락 안).
pub fn process_gone(pid: u64, ticks: u64) {
    let mut s = SPENT.lock();
    if s.len() >= SPENT_MAX {
        s.remove(0);
    }
    s.push((pid, ticks));
}

/// 이 태스크와 그 프로세스에서 먼저 끝난 스레드, 기다려 준 자식까지 쓴 틱(끝나는 마지막 스레드에게만 물어요)
pub fn total_ticks(t: &crate::task::Task) -> u64 {
    t.cpu_ticks.load(Ordering::Relaxed) + t.x.timers.dead_ticks() + t.x.misc.child_ticks
}

/// 부모가 좀비를 가져갔어요(wait4, waitid): 자식 몫에 더하고 그 틱을 돌려줘요.
pub fn reaped(pid: u64) -> u64 {
    let ticks = {
        let mut s = SPENT.lock();
        match s.iter().position(|e| e.0 == pid) {
            Some(i) => s.remove(i).1,
            None => 0,
        }
    };
    if ticks != 0 {
        scheduler::with_group(|t| t.x.misc.child_ticks += ticks);
    }
    ticks
}

/// (내 프로세스가 쓴 틱, 기다려 준 자식들이 쓴 틱)
fn group_ticks() -> (u64, u64) {
    let me = scheduler::current_tgid();
    let (mut own, mut dead, mut child) = (0, 0, 0);
    scheduler::with_each(|t| {
        if t.tgid == me && t.state != crate::task::State::Finished {
            own += t.cpu_ticks.load(Ordering::Relaxed);
            dead = t.x.timers.dead_ticks();
            child = t.x.misc.child_ticks;
        }
    });
    (own + dead, child)
}

/// struct rusage(144바이트). 재는 것은 CPU 시간뿐이에요(커널에서 쓴 시간도 사용자 시간에 들어가요). 나머지는 0.
pub fn rusage_bytes(ticks: u64) -> [u8; 144] {
    let mut b = [0u8; 144];
    b[0..16].copy_from_slice(&crate::linux::timeval(ticks * (1_000_000_000 / crate::pic::TIMER_HZ as u64)));
    b
}

pub fn getrusage(who: u64, out: u64) -> SysResult {
    let ticks = match who as i32 {
        0 => group_ticks().0,
        -1 => group_ticks().1,
        1 => scheduler::with_current(|t| t.cpu_ticks.load(Ordering::Relaxed)),
        _ => return Err(SysError::Invalid),
    };
    crate::linux::write_user(out, &rusage_bytes(ticks))?;
    Ok(0)
}

pub fn times(out: u64) -> SysResult {
    if out != 0 {
        let (own, child) = group_ticks();
        let mut b = [0u8; 32];
        b[0..8].copy_from_slice(&own.to_le_bytes());
        b[16..24].copy_from_slice(&child.to_le_bytes());
        crate::linux::write_user(out, &b)?;
    }
    Ok(crate::interrupts::TICKS.load(Ordering::Relaxed))
}

// ---- 소켓 여러 통 -------------------------------------------------------------------------------

/// struct mmsghdr: msghdr(56) + msg_len(4) + 빈 4
const MMSGHDR: u64 = 64;
const VLEN_MAX: u64 = 1024;

fn sendmmsg(fd: u64, vec: u64, vlen: u64, flags: u64) -> SysResult {
    let vlen = (vlen & 0xffff_ffff).min(VLEN_MAX);
    let mut done = 0;
    while done < vlen {
        let at = vec.checked_add(done * MMSGHDR).ok_or(SysError::Fault)?;
        let r = crate::socket::sys_sendmsg(fd, at, flags & 0xffff_ffff)
            .and_then(|n| crate::linux::write_user(at + 56, &(n as u32).to_le_bytes()));
        match r {
            Ok(()) => done += 1,
            // 하나라도 보냈으면 보낸 수. 오류는 다음에 부를 때 다시 나와요.
            Err(_) if done > 0 => break,
            Err(e) => return Err(e),
        }
    }
    if vlen == 0 {
        syscall::file(fd)?;
    }
    Ok(done)
}

fn recvmmsg(fd: u64, vec: u64, vlen: u64, flags: u64, timeout: u64) -> SysResult {
    const MSG_DONTWAIT: u64 = 0x40;
    const MSG_WAITFORONE: u64 = 0x1_0000;
    let vlen = (vlen & 0xffff_ffff).min(VLEN_MAX);
    let mut flags = flags & 0xffff_ffff;
    let until = if timeout == 0 { None } else { Some(crate::clock::uptime_ns().saturating_add(crate::linuxext::read_timespec(timeout)?)) };
    let mut done = 0;
    while done < vlen {
        let at = vec.checked_add(done * MMSGHDR).ok_or(SysError::Fault)?;
        let r = crate::socket::sys_recvmsg(fd, at, flags & !MSG_WAITFORONE)
            .and_then(|n| crate::linux::write_user(at + 56, &(n as u32).to_le_bytes()));
        match r {
            Ok(()) => done += 1,
            Err(_) if done > 0 => break,
            Err(e) => return Err(e),
        }
        if flags & MSG_WAITFORONE != 0 {
            flags |= MSG_DONTWAIT;
        }
        // 리눅스처럼 시간은 한 통 받을 때마다만 봐요(아무것도 안 오면 이 시간이 지나도 기다려요).
        if until.is_some_and(|u| crate::clock::uptime_ns() >= u) {
            break;
        }
    }
    if let Some(u) = until {
        crate::linux::write_user(timeout, &crate::linux::timespec(u.saturating_sub(crate::clock::uptime_ns())))?;
    }
    Ok(done)
}

/// epoll_pwait와 같고 시간 제한만 timespec이에요(없으면 끝없이).
fn epoll_pwait2(epfd: u64, out: u64, max: u64, timeout: u64, mask: u64) -> SysResult {
    let ms = if timeout == 0 {
        -1
    } else {
        crate::linuxext::read_timespec(timeout)?.div_ceil(1_000_000).min(i32::MAX as u64) as i64
    };
    crate::epoll::wait(epfd, out, max, ms, mask)
}

// ---- 스케줄링 -----------------------------------------------------------------------------------

/// sched_setscheduler가 고른 정책을 적어 둬요(0, 3, 5만 와요). 스케줄러는 셋을 똑같이 다뤄요.
pub fn set_sched_policy(pid: u64, policy: u8) -> Result<(), SysError> {
    let me = crate::vfs::cred();
    let tid = if pid as i32 == 0 { scheduler::current_id() } else { pid };
    let mut out = Err(SysError::NoProcess);
    scheduler::with_each(|t| {
        if t.id == tid && t.is_user() {
            let ok = (me.euid == 0 || me.euid == t.cred.uid || me.euid == t.cred.euid) && crate::policy::in_scope(&me.policy, &t.cred.policy);
            out = if ok { Ok(t.x.misc.policy = policy) } else { Err(SysError::Perm) };
        }
    });
    out
}

/// (정책, nice)
pub fn sched_policy(pid: u64) -> Result<(u8, i32), SysError> {
    let tid = if pid as i32 == 0 { scheduler::current_id() } else { pid };
    let mut out = Err(SysError::NoProcess);
    scheduler::with_each(|t| {
        if t.id == tid && t.is_user() {
            out = Ok((t.x.misc.policy, t.nice));
        }
    });
    out
}

const ATTR_SIZE_0: u64 = 48;
const ATTR_SIZE: u64 = 56;

fn sched_setattr(pid: u64, attr: u64, flags: u64) -> SysResult {
    const KEEP_POLICY: u64 = 8;
    const KEEP_PARAMS: u64 = 0x10;
    if attr == 0 || flags != 0 || (pid as i32) < 0 {
        return Err(SysError::Invalid);
    }
    let size = u32::from_le_bytes(syscall::user_bytes(attr, 4)?.try_into().unwrap()) as u64;
    let size = if size == 0 { ATTR_SIZE_0 } else { size };
    if !(ATTR_SIZE_0..=PAGE_SIZE).contains(&size) || (size > ATTR_SIZE && syscall::user_bytes(attr + ATTR_SIZE, size - ATTR_SIZE)?.iter().any(|b| *b != 0)) {
        crate::linux::write_user(attr, &(ATTR_SIZE as u32).to_le_bytes())?;
        return Err(SysError::TooBig);
    }
    let b = syscall::user_bytes(attr, ATTR_SIZE_0)?;
    let word = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let (policy, sflags, nice, prio) = (word(4), word(8) as u64 | (word(12) as u64) << 32, word(16) as i32, word(20));
    if sflags & !(KEEP_POLICY | KEEP_PARAMS) != 0 {
        return Err(SysError::Invalid); // RESET_ON_FORK, UTIL_CLAMP 등은 지키지 못해요.
    }
    let (old, _) = sched_policy(pid)?;
    let policy = if sflags & KEEP_POLICY != 0 { old as u32 } else { policy };
    match policy {
        0 | 3 | 5 if prio == 0 => {}
        1 | 2 | 6 => return Err(SysError::Perm), // 실시간(FIFO, RR, DEADLINE)은 없어요(sched_setscheduler와 같아요).
        _ => return Err(SysError::Invalid),
    }
    if sflags & KEEP_PARAMS == 0 {
        // SCHED_IDLE은 nice를 쓰지 않지만 리눅스처럼 적어 둬요. 낮추기(더 자주 돌기)는 root만.
        let tgid = tgid_of(pid)?;
        crate::linux::sys_setpriority(0, tgid, nice.clamp(-20, 19) as u64).map_err(|e| if e == SysError::Access { SysError::Perm } else { e })?;
    }
    set_sched_policy(pid, policy as u8)?;
    Ok(0)
}

fn sched_getattr(pid: u64, attr: u64, size: u64, flags: u64) -> SysResult {
    if attr == 0 || flags != 0 || (pid as i32) < 0 || !(ATTR_SIZE_0..=PAGE_SIZE).contains(&(size & 0xffff_ffff)) {
        return Err(SysError::Invalid);
    }
    let (policy, nice) = sched_policy(pid)?;
    let n = (size & 0xffff_ffff).min(ATTR_SIZE);
    let mut b = [0u8; ATTR_SIZE as usize];
    b[0..4].copy_from_slice(&(n as u32).to_le_bytes());
    b[4..8].copy_from_slice(&(policy as u32).to_le_bytes());
    b[16..20].copy_from_slice(&nice.to_le_bytes());
    crate::linux::write_user(attr, &b[..n as usize])?;
    Ok(0)
}

fn tgid_of(tid: u64) -> Result<u64, SysError> {
    if tid as i32 == 0 {
        return Ok(scheduler::current_tgid());
    }
    let mut out = Err(SysError::NoProcess);
    scheduler::with_each(|t| {
        if t.id == tid && t.is_user() {
            out = Ok(t.tgid);
        }
    });
    out
}

// ---- ioprio -------------------------------------------------------------------------------------

/// 고른 태스크마다 f. which: 1 프로세스(스레드), 2 프로세스 그룹, 3 사용자. 0은 나.
fn ioprio_each(which: u64, who: u64, mut f: impl FnMut(&mut crate::task::Task)) -> Result<(), SysError> {
    let who = who as u32 as u64;
    let (tid, pgid, uid) = (scheduler::current_id(), scheduler::with_current(|t| t.pgid), crate::vfs::cred().uid);
    let mut any = false;
    if !(1..=3).contains(&which) {
        return Err(SysError::Invalid);
    }
    scheduler::with_each(|t| {
        let hit = match which {
            1 => t.id == if who == 0 { tid } else { who },
            2 => t.pgid == if who == 0 { pgid } else { who },
            _ => t.cred.uid as u64 == if who == 0 { uid as u64 } else { who },
        };
        if hit && t.is_user() && t.state != crate::task::State::Finished {
            any = true;
            f(t);
        }
    });
    if any { Ok(()) } else { Err(SysError::NoProcess) }
}

fn ioprio_set(which: u64, who: u64, value: u64) -> SysResult {
    let (class, data) = ((value >> 13) & 7, value & 0x1fff);
    let me = crate::vfs::cred();
    match class {
        0 if data == 0 => {}
        1 if me.euid != 0 => return Err(SysError::Perm),
        1..=3 => {} // 아래 3비트가 단계, 그 위는 귀띔(hint)이라 무엇이든 받아요(리눅스 6.5부터).
        _ => return Err(SysError::Invalid),
    }
    if value >> 16 != 0 {
        return Err(SysError::Invalid);
    }
    let mut denied = false;
    ioprio_each(which, who, |t| {
        let ok = (me.euid == 0 || me.euid == t.cred.uid || me.uid == t.cred.uid) && crate::policy::in_scope(&me.policy, &t.cred.policy);
        if ok {
            t.x.misc.ioprio = value as u16;
        } else {
            denied = true;
        }
    })?;
    if denied { Err(SysError::Perm) } else { Ok(0) }
}

fn ioprio_get(which: u64, who: u64) -> SysResult {
    // 여럿이면 가장 높은(번호가 작은) 것. 정하지 않았으면 nice에서 나온 BE 단계예요(리눅스와 같아요).
    let mut best = u16::MAX;
    ioprio_each(which, who, |t| {
        let v = if t.x.misc.ioprio >> 13 != 0 { t.x.misc.ioprio } else { (2 << 13) | ((t.nice + 20) / 5) as u16 };
        best = best.min(v);
    })?;
    // 하나만 물었고 정하지 않았으면 0(IOPRIO_CLASS_NONE)이 아니라 위의 값을 줘요(리눅스 5.17부터).
    Ok(best as u64)
}

// ---- kcmp ---------------------------------------------------------------------------------------

/// 두 프로세스가 같은 것을 함께 쓰나요? 0 같음, 1 작음, 2 큼. 순서는 커널 주소를 섞은 값으로 정해요(주소가 새지 않게).
fn kcmp(pid1: u64, pid2: u64, kind: u64, idx1: u64, idx2: u64) -> SysResult {
    const KCMP_FILE: u64 = 0;
    static SALT: IrqLock<(u64, u64)> = IrqLock::new((0, 0));
    if kind > 7 {
        return Err(SysError::Invalid);
    }
    if kind == 7 {
        return Err(SysError::OpNotSupp); // KCMP_EPOLL_TFD
    }
    let look = |pid: u64, idx: u64| -> Result<u64, SysError> {
        with_visible(pid as u32 as u64, |t| match kind {
            KCMP_FILE => {
                let files = t.files.lock();
                files.fds.get(idx as usize).and_then(|f| f.as_ref()).map(|f| alloc::sync::Arc::as_ptr(f) as *const u8 as u64).ok_or(SysError::BadFd)
            }
            1 => Ok(t.l4()),                                                 // VM
            2 => Ok(alloc::sync::Arc::as_ptr(&t.files) as *const u8 as u64), // FILES
            6 => Ok(0),                                                      // SYSVSEM: 되돌리기 목록이 없어요(둘 다 없음 = 같음)
            _ => Ok(t.tgid),                                                 // FS(cwd), SIGHAND, IO: 스레드끼리만 함께 써요
        })?
    };
    let (x, y) = (look(pid1, idx1)?, look(pid2, idx2)?);
    if x == y {
        return Ok(0);
    }
    let (xor, mul) = {
        let mut s = SALT.lock();
        if s.1 == 0 {
            *s = (crate::random::next(), crate::random::next() | 1);
        }
        *s
    };
    let mix = |v: u64| (v ^ xor).wrapping_mul(mul);
    Ok(if mix(x) < mix(y) { 1 } else { 2 })
}

// ---- membarrier ---------------------------------------------------------------------------------

/// 다른 CPU에서 돌고 있는 스레드들이 모두 메모리 장벽을 지나게 해요. TLB 비우기 IPI를 그대로 써요: 그 인터럽트에
/// 답하고 iretq로 돌아가는 일이 완전한 장벽이고(명령 줄도 다시 읽어요), 답이 다 올 때까지 기다리니까요.
/// 그때 안 돌고 있던 스레드는 다시 돌 때 문맥 전환(CR3 쓰기, iretq)이 장벽이 돼요.
fn membarrier(cmd: u64, flags: u64) -> SysResult {
    const GLOBAL: u32 = 1;
    const GLOBAL_EXPEDITED: u32 = 2;
    const REGISTER_GLOBAL_EXPEDITED: u32 = 4;
    const PRIVATE_EXPEDITED: u32 = 8;
    const REGISTER_PRIVATE_EXPEDITED: u32 = 16;
    const PRIVATE_EXPEDITED_SYNC_CORE: u32 = 32;
    const REGISTER_PRIVATE_EXPEDITED_SYNC_CORE: u32 = 64;
    const GET_REGISTRATIONS: u32 = 512;
    if flags != 0 {
        return Err(SysError::Invalid);
    }
    let reach = |l4: u64| {
        fence(Ordering::SeqCst);
        crate::smp::shootdown(l4, None);
        fence(Ordering::SeqCst);
        Ok(0)
    };
    match cmd as u32 {
        0 => Ok((GLOBAL | GLOBAL_EXPEDITED | REGISTER_GLOBAL_EXPEDITED | PRIVATE_EXPEDITED | REGISTER_PRIVATE_EXPEDITED
            | PRIVATE_EXPEDITED_SYNC_CORE | REGISTER_PRIVATE_EXPEDITED_SYNC_CORE | GET_REGISTRATIONS) as u64),
        GLOBAL | GLOBAL_EXPEDITED => reach(memory::kernel_l4()),
        c @ (REGISTER_GLOBAL_EXPEDITED | REGISTER_PRIVATE_EXPEDITED | REGISTER_PRIVATE_EXPEDITED_SYNC_CORE) => {
            scheduler::with_group(|t| t.x.misc.membarrier |= c);
            Ok(0)
        }
        c @ (PRIVATE_EXPEDITED | PRIVATE_EXPEDITED_SYNC_CORE) => {
            // 먼저 등록해야 해요(등록 비트는 명령의 두 배예요).
            if scheduler::with_current(|t| t.x.misc.membarrier) & (c << 1) == 0 {
                return Err(SysError::Perm);
            }
            reach(memory::current_l4())
        }
        GET_REGISTRATIONS => Ok(scheduler::with_current(|t| t.x.misc.membarrier) as u64),
        _ => Err(SysError::Invalid),
    }
}

// ---- 메모리 -------------------------------------------------------------------------------------

/// [start, start+len)을 살펴요: 구역마다 f(겹친 시작, 끝, 구역). 빈틈없이 덮였으면 true.
fn walk_regions(start: u64, end: u64, mut f: impl FnMut(u64, u64, &Region)) -> bool {
    let list: Vec<Region> = scheduler::with_current(|t| {
        t.user.as_ref().unwrap().mm().regions.iter().filter(|r| r.start < end && r.end > start).copied().collect()
    });
    let mut at = start;
    let mut whole = true;
    for r in &list {
        if r.start > at {
            whole = false;
        }
        f(r.start.max(start), r.end.min(end), r);
        at = r.end;
    }
    whole && at >= end
}

/// 프로그램 파일(ELF)에서 올린 곳은 구역 목록에 없어요. 그런 페이지까지 쳐서 다 붙어 있나요?
fn covered(start: u64, end: u64) -> bool {
    if walk_regions(start, end, |_, _, _| {}) {
        return true;
    }
    let l4 = memory::current_l4();
    let mut gaps = Vec::new();
    let mut at = start;
    walk_regions(start, end, |s, e, _| {
        if s > at {
            gaps.push((at, s));
        }
        at = e;
    });
    if at < end {
        gaps.push((at, end));
    }
    gaps.iter().all(|&(s, e)| (s..e).step_by(PAGE_SIZE as usize).all(|p| memory::translate(l4, p).is_some()))
}

fn range(addr: u64, len: u64) -> Result<(u64, u64), SysError> {
    if addr % PAGE_SIZE != 0 {
        return Err(SysError::Invalid);
    }
    let len = len.checked_add(PAGE_SIZE - 1).ok_or(SysError::Invalid)? & !(PAGE_SIZE - 1);
    let end = addr.checked_add(len).ok_or(SysError::Invalid)?;
    if len != 0 && (addr < USER_START || end > USER_END) {
        return Err(SysError::NoMemory);
    }
    Ok((addr, end))
}

/// msync: 공유 매핑은 램디스크 파일의 페이지 그 자체라 늘 맞아 있어요. 부탁이 옳은지만 봐요.
fn msync(addr: u64, len: u64, flags: u64) -> SysResult {
    const MS_ASYNC: u64 = 1;
    const MS_INVALIDATE: u64 = 2;
    const MS_SYNC: u64 = 4;
    if flags & !(MS_ASYNC | MS_INVALIDATE | MS_SYNC) != 0 || flags & (MS_ASYNC | MS_SYNC) == MS_ASYNC | MS_SYNC {
        return Err(SysError::Invalid);
    }
    let (start, end) = range(addr, len)?;
    if covered(start, end) { Ok(0) } else { Err(SysError::NoMemory) }
}

fn madvise(addr: u64, len: u64, advice: u64) -> SysResult {
    let (start, end) = range(addr, len)?;
    match advice as i32 {
        // NORMAL, RANDOM, SEQUENTIAL, WILLNEED, FREE, (NO)HUGEPAGE, (DO|DONT)DUMP, COLD, PAGEOUT: 귀띔일 뿐이라
        // 아무것도 안 해도 약속이 깨지지 않아요(FREE는 "언제든 비워도 돼요"라는 뜻이에요).
        0..=3 | 8 | 14..=17 | 20 | 21 => {
            if start == end || covered(start, end) { Ok(0) } else { Err(SysError::NoMemory) }
        }
        // DONTNEED: 다시 건드리면 0이어야 해요. jemalloc·Go·musl이 이 약속에 기대요.
        4 | 24 => {
            let mut drop_list = Vec::new();
            let mut bad = false;
            let whole = walk_regions(start, end, |s, e, r| match r.kind {
                // 익명 메모리: 페이지를 떼면 다음에 건드릴 때 0으로 채운 새 페이지가 와요.
                Kind::Mmap | Kind::Brk | Kind::Stack => drop_list.push((s, e)),
                // 공유 매핑: 파일(또는 공유 조각)의 내용이 그대로 다시 보이는 게 맞아요. 할 일이 없어요.
                Kind::Shared | Kind::SharedRo => {}
                // 파일의 개인 사본: 고칠 수 없는 곳이면 파일 내용 그대로예요. 고칠 수 있으면 파일을 다시 읽어야 하는데
                // 어느 파일인지 적어 두지 않아서 못 해요.
                Kind::File => bad |= r.flags & WRITABLE != 0,
            });
            if bad || (!whole && covered(start, end)) {
                return Err(SysError::Invalid); // 뒤의 것은 프로그램 파일에서 올린 곳이 섞인 경우예요.
            }
            let l4 = memory::current_l4();
            for (s, e) in drop_list {
                vm::unmap_range(l4, s, e);
            }
            if whole || start == end { Ok(0) } else { Err(SysError::NoMemory) }
        }
        // POPULATE_READ, POPULATE_WRITE: 지금 다 붙여요.
        adv @ (22 | 23) => {
            let mut page = start;
            while page < end {
                syscall::check_user(page, 1, adv == 23)?;
                page += PAGE_SIZE;
            }
            Ok(0)
        }
        // REMOVE, DONTFORK, WIPEONFORK, MERGEABLE, COLLAPSE ...: 지키지 못하니 받지 않아요.
        _ => Err(SysError::Invalid),
    }
}

/// mremap: 매핑의 크기를 바꾸거나 옮겨요. 페이지를 복사하지 않고 페이지 표의 칸만 옮겨요.
fn mremap(old: u64, old_len: u64, new_len: u64, flags: u64, target: u64) -> SysResult {
    const MAYMOVE: u64 = 1;
    const FIXED: u64 = 2;
    if flags & !(MAYMOVE | FIXED) != 0 || (flags & FIXED != 0 && flags & MAYMOVE == 0) || new_len == 0 || old_len == 0 {
        return Err(SysError::Invalid); // DONTUNMAP(4)과 "길이 0으로 공유 매핑 베끼기"는 없어요.
    }
    let (old, old_end) = range(old, old_len).map_err(|e| if e == SysError::NoMemory { SysError::Fault } else { e })?;
    if new_len > USER_END {
        return Err(SysError::NoMemory);
    }
    let (old_len, new_len) = (old_end - old, vm::page_up(new_len));
    // 한 종류, 한 권한의 구역이 옛 범위를 빈틈없이 덮어야 해요.
    let mut first: Option<Region> = None;
    let mut same = true;
    let whole = walk_regions(old, old_end, |_, _, r| match first {
        None => first = Some(*r),
        Some(f) => same &= f.flags == r.flags && f.kind == r.kind,
    });
    let Some(r) = first.filter(|_| whole && same) else { return Err(SysError::Fault) };
    if flags & FIXED != 0 {
        if target % PAGE_SIZE != 0 || target < USER_START || target.checked_add(new_len).is_none_or(|e| e > crate::process::USER_STACK_GUARD) {
            return Err(SysError::Invalid);
        }
        if target < old_end && old < target + new_len {
            return Err(SysError::Invalid);
        }
    }
    let l4 = memory::current_l4();
    if new_len > old_len {
        // 커지는 만큼은 0으로 채워진 새 메모리예요. 파일·공유 매핑은 뒤에 이어질 내용을 모르고,
        // brk 힙과 스택은 따로 자라는 규칙이 있어요. (musl·glibc의 realloc은 이러면 새로 받아 복사해요.)
        if r.kind != Kind::Mmap {
            return Err(SysError::NoMemory);
        }
        // (38단계) 정책 안에서는 실행할 수 있는 새 메모리를 만들 수 없어요.
        // (51단계) 서명된 프로그램만 도는 곳에서도요.
        if r.flags != 0 && r.flags & memory::NO_EXECUTE == 0 {
            if crate::policy::active() {
                return Err(crate::policy::deny_new_exec(old));
            }
            crate::signed::check_new_exec("mremap", old)?;
        }
        if !vm::within_limits(new_len - old_len, r.flags & WRITABLE != 0, None) {
            return Err(SysError::NoMemory);
        }
    }
    if new_len < old_len {
        crate::linux::sys_munmap(old + new_len, old_len - new_len)?;
    }
    if flags & FIXED == 0 {
        if new_len <= old_len {
            return Ok(old);
        }
        // 바로 뒤가 비어 있으면 제자리에서 늘려요(mmap이 고르는 곳에서만: 다른 곳엔 목록에 없는 프로그램 페이지가 있어요).
        let end = old + new_len;
        let grown = old >= vm::MMAP_BASE && end <= vm::MMAP_END && scheduler::with_current(|t| {
            let mut mm = t.user.as_ref().unwrap().mm();
            if mm.regions.iter().any(|x| x.start < end && x.end > old_end) || !vm::room(&mut mm.regions, 2) {
                return false;
            }
            vm::insert(&mut mm.regions, Region { start: old_end, end, ..r });
            true
        });
        if grown {
            return Ok(old);
        }
        if flags & MAYMOVE == 0 {
            return Err(SysError::NoMemory);
        }
    } else {
        crate::linux::sys_munmap(target, new_len)?;
    }
    let keep = old_len.min(new_len);
    // 새 자리를 차지하고 옛 자리를 목록에서 빼요(한 번에: 다른 스레드의 mmap이 끼어들지 않게).
    let to = scheduler::with_current(|t| {
        let mut mm = t.user.as_ref().unwrap().mm();
        let to = if flags & FIXED != 0 { target } else { vm::find_gap(&mm.regions, new_len, mm.mmap_base)? };
        if !vm::room(&mut mm.regions, 4) {
            return None; // 되돌릴 때 쓸 자리까지
        }
        vm::remove_range(&mut mm.regions, old, old + keep);
        vm::insert(&mut mm.regions, Region { start: to, end: to + new_len, ..r });
        Some(to)
    })
    .ok_or(SysError::NoMemory)?;
    let mut at = 0;
    while at < keep {
        let next = memory::skip_hole(l4, old + at); // 비어 있는 큰 범위는 건너뛰어요.
        if next != old + at {
            at = next - old;
            continue;
        }
        if memory::move_user_page(l4, old + at, to + at).is_err() {
            // 페이지 표에 쓸 프레임이 없어요: 옮긴 것을 되돌려요(옛 자리의 표는 그대로 있어서 실패하지 않아요).
            let mut back = 0;
            while back < at {
                let next = memory::skip_hole(l4, to + back);
                if next != to + back {
                    back = next - to;
                    continue;
                }
                let _ = memory::move_user_page(l4, to + back, old + back);
                back += PAGE_SIZE;
            }
            scheduler::with_current(|t| {
                let mut mm = t.user.as_ref().unwrap().mm();
                vm::remove_range(&mut mm.regions, to, to + new_len);
                vm::insert(&mut mm.regions, Region { start: old, end: old + keep, ..r });
            });
            return Err(SysError::NoMemory);
        }
        at += PAGE_SIZE;
    }
    Ok(to)
}
