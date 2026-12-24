//! 48단계: POSIX 메시지 큐(mq_open, mq_send, mq_receive ...).
//!
//! System V 메시지 큐(sysvipc.rs)와 다른 점: 이름으로 열어 파일 번호로 쓰고(poll·epoll이 돼요), 메시지마다
//! 우선순위가 있어서 높은 것부터(같으면 먼저 온 것부터) 나와요. 빈 큐에 첫 메시지가 오면 시그널로 알려 달라고
//! 할 수도 있어요(mq_notify). 이름 표는 IPC 이름 공간(ns.rs)마다 하나예요. 이름을 지워도 연 번호가 있으면 살아 있어요.
//!
//! 한도(리눅스의 기본값): 이름 공간마다 큐 256개, root가 아니면 메시지 10개 × 8192바이트까지,
//! 사용자마다 큐들의 최대 크기 합이 RLIMIT_MSGQUEUE(819200바이트)까지.
//! (38단계) 정책 안에서는 같은 세션이나 그 안쪽에서 만든 큐만 열 수 있어요.
//! 없는 것: SIGEV_THREAD 알림(EINVAL), /dev/mqueue 파일 시스템.

use crate::anonfd::AnonFile;
use crate::lock::IrqLock;
use crate::scheduler;
use crate::syscall::{self, Registers, SysError, SysResult};
use crate::vfs::Cred;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

const O_ACCMODE: u64 = 3;
const O_CREAT: u64 = 0x40;
const O_EXCL: u64 = 0x80;
const O_NONBLOCK: u64 = 0x800;
const O_CLOEXEC: u64 = 0x8_0000;
const QUEUES_MAX: usize = 256;
const MSG_MAX: u64 = 10;
const MSGSIZE_MAX: u64 = 8192;
/// root가 고를 수 있는 끝
const HARD_MSG_MAX: u64 = 1024;
const HARD_MSGSIZE_MAX: u64 = 65536;
const PRIO_MAX: u64 = 32768;
const SI_MESGQ: i32 = -3;

struct Notify {
    tgid: u64,
    /// (46단계) 부탁할 때의 exec 번호. 그 뒤 다른 프로그램(setuid일 수도 있어요)이 됐으면 보내지 않아요.
    exec: Option<u64>,
    /// 0이면 알림 없음(SIGEV_NONE): 자리만 차지해요.
    sig: u64,
    value: u64,
}

struct Inner {
    /// (우선순위, 내용). 높은 것부터, 같으면 온 차례대로 줄 서 있어요.
    msgs: Vec<(u32, Vec<u8>)>,
    bytes: u64,
    notify: Option<Notify>,
}

pub struct Queue {
    wait_id: u64,
    uid: u32,
    gid: u32,
    mode: u32,
    maxmsg: u64,
    msgsize: u64,
    policy: Option<Arc<crate::policy::Layers>>,
    st: IrqLock<Inner>,
}

/// IPC 이름 공간 하나의 큐들
pub struct Names {
    named: Vec<(String, Arc<Queue>)>,
    /// 이름이 지워졌지만 아직 열려 있는 것까지(한도를 셀 때 봐요)
    all: Vec<Weak<Queue>>,
}

impl Names {
    pub const fn new() -> Names {
        Names { named: Vec::new(), all: Vec::new() }
    }

    pub fn take_named(&mut self) -> Vec<(String, Arc<Queue>)> {
        core::mem::take(&mut self.named)
    }
}

/// 이 프로세스가 번호 하나를 닫았어요(close, dup2, exec): 그 큐에 걸어 둔 mq_notify가 풀려요(리눅스와 같아요).
pub fn fd_closed(a: &dyn AnonFile) {
    if let Some(f) = a.as_any().downcast_ref::<MqFile>() {
        let me = scheduler::current_tgid();
        let mut st = f.q.st.lock();
        if st.notify.as_ref().is_some_and(|n| n.tgid == me) {
            st.notify = None;
        }
    }
}

/// 연 번호. 읽기·쓰기 자격은 열 때 정해져요.
struct MqFile {
    q: Arc<Queue>,
    read: bool,
    write: bool,
}

impl AnonFile for MqFile {
    fn kind(&self) -> &'static str {
        "mqueue"
    }
    fn as_any(&self) -> &dyn core::any::Any {
        self
    }
    fn wait_id(&self) -> u64 {
        self.q.wait_id
    }
    fn try_read(&self, _buf: &mut [u8]) -> Result<Option<usize>, SysError> {
        Err(SysError::Invalid) // 메시지는 mq_receive로만 받아요.
    }
    fn poll_state(&self) -> (bool, bool) {
        let st = self.q.st.lock();
        (!st.msgs.is_empty(), (st.msgs.len() as u64) < self.q.maxmsg)
    }
    fn fdinfo(&self) -> String {
        let st = self.q.st.lock();
        let (sig, pid) = st.notify.as_ref().map_or((0, 0), |n| (n.sig, n.tgid));
        alloc::format!("QSIZE:{}\tNOTIFY:0\tSIGNO:{}\tNOTIFY_PID:{}\n", st.bytes, sig, pid)
    }
}

pub fn call(number: u64, regs: &mut Registers) -> Option<SysResult> {
    let (a, b, c, d, e) = (regs.rdi, regs.rsi, regs.rdx, regs.r10, regs.r8);
    Some(match number {
        240 => open(a, b, c, d),
        241 => unlink(a),
        242 => send(a, b, c, d, e),
        243 => receive(a, b, c, d, e),
        244 => notify(a, b),
        245 => getsetattr(a, b, c),
        _ => return None,
    })
}

/// 이름: 라이브러리가 앞의 /를 떼고 줘요. 안에 /가 있으면 안 돼요.
fn name_at(ptr: u64) -> Result<String, SysError> {
    let raw = crate::linux::c_string(ptr, 4096)?;
    let name = String::from_utf8(raw).map_err(|_| SysError::Invalid)?;
    if name.is_empty() {
        return Err(SysError::NotFound);
    }
    if name.len() > 255 {
        return Err(SysError::NameTooLong);
    }
    if name.contains('/') || name == "." || name == ".." {
        return Err(SysError::Access);
    }
    Ok(name)
}

impl Drop for Queue {
    fn drop(&mut self) {
        crate::anonfd::forget(self.wait_id);
    }
}

fn allows(q: &Queue, c: &Cred, want: u32) -> bool {
    let bits = if c.euid == q.uid {
        q.mode >> 6
    } else if c.in_group(q.gid) {
        q.mode >> 3
    } else {
        q.mode
    } & 7;
    (c.euid == 0 || bits & want == want) && crate::policy::in_scope(&c.policy, &q.policy)
}

fn open(name: u64, flags: u64, mode: u64, attr: u64) -> SysResult {
    let name = name_at(name)?;
    let (read, write) = match flags & O_ACCMODE {
        0 => (true, false),
        1 => (false, true),
        2 => (true, true),
        _ => return Err(SysError::Invalid),
    };
    let me = crate::vfs::cred();
    let names = crate::sysvipc::mqueues();
    let found = names.lock().named.iter().find(|(n, _)| *n == name).map(|(_, q)| q.clone());
    let q = match found {
        Some(_) if flags & O_CREAT != 0 && flags & O_EXCL != 0 => return Err(SysError::Exists),
        Some(q) => {
            if !allows(&q, &me, if read { 4 } else { 0 } | if write { 2 } else { 0 }) {
                return Err(SysError::Access);
            }
            q
        }
        None if flags & O_CREAT == 0 => return Err(SysError::NotFound),
        None => {
            let (maxmsg, msgsize) = if attr == 0 {
                (MSG_MAX, MSGSIZE_MAX)
            } else {
                (crate::linux::read_u64(attr.wrapping_add(8))?, crate::linux::read_u64(attr.wrapping_add(16))?)
            };
            let (top, wide) = if me.euid == 0 { (HARD_MSG_MAX, HARD_MSGSIZE_MAX) } else { (MSG_MAX, MSGSIZE_MAX) };
            if maxmsg == 0 || msgsize == 0 || maxmsg > top || msgsize > wide {
                return Err(SysError::Invalid);
            }
            let limit = scheduler::with_current(|t| t.rlimits[12].cur); // RLIMIT_MSGQUEUE
            let q = Arc::new(Queue {
                wait_id: crate::pipe::new_wait_id(),
                uid: me.euid,
                gid: me.egid,
                mode: mode as u32 & 0o777 & !me.umask,
                maxmsg,
                msgsize,
                policy: me.policy.clone(),
                st: IrqLock::new(Inner { msgs: Vec::new(), bytes: 0, notify: None }),
            });
            let mut t = names.lock();
            if t.named.iter().any(|(n, _)| *n == name) {
                return Err(SysError::Again); // 그 사이에 다른 CPU가 만들었어요.
            }
            t.all.retain(|w| w.strong_count() > 0);
            if t.all.len() >= QUEUES_MAX {
                return Err(SysError::NoSpace);
            }
            let used: u64 = t.all.iter().filter_map(|w| w.upgrade()).filter(|q| q.uid == me.euid).map(|q| q.maxmsg * q.msgsize).sum();
            if me.euid != 0 && used + maxmsg * msgsize > limit {
                return Err(SysError::TooManyFiles);
            }
            t.all.push(Arc::downgrade(&q));
            t.named.push((name, q.clone()));
            q
        }
    };
    crate::linuxext::new_fd(crate::task::Handle::Anon(Arc::new(MqFile { q, read, write })), flags & (O_NONBLOCK | O_CLOEXEC), None)
}

fn unlink(name: u64) -> SysResult {
    let name = name_at(name)?;
    let me = crate::vfs::cred();
    let gone = {
        let mut t = crate::sysvipc::mqueues().lock();
        let i = t.named.iter().position(|(n, _)| *n == name).ok_or(SysError::NotFound)?;
        // /dev/mqueue는 sticky 디렉터리예요: 주인이나 root만 지워요.
        if (me.euid != 0 && me.euid != t.named[i].1.uid) || !crate::policy::in_scope(&me.policy, &t.named[i].1.policy) {
            return Err(SysError::Access);
        }
        t.named.remove(i)
    };
    drop(gone);
    Ok(0)
}

fn queue(fd: u64) -> Result<(Arc<dyn AnonFile>, bool), SysError> {
    let open = syscall::file(fd)?;
    let crate::task::Handle::Anon(a) = &open.handle else { return Err(SysError::BadFd) };
    a.as_any().downcast_ref::<MqFile>().ok_or(SysError::BadFd)?;
    Ok((a.clone(), open.flags.load(Ordering::Relaxed) as u64 & O_NONBLOCK != 0))
}

/// 절대 시각(CLOCK_REALTIME) 제한 -> 틱
fn deadline(ptr: u64) -> Result<Option<u64>, SysError> {
    if ptr == 0 {
        return Ok(None);
    }
    let left = crate::linuxext::read_timespec(ptr)?.saturating_sub(crate::clock::now_ns());
    Ok(Some(crate::anonfd::now_tick().saturating_add(crate::clock::ticks_for(left))))
}

/// 자리가 나거나 메시지가 올 때까지 자요. 시간이 다 됐으면 ETIMEDOUT, 시그널이면 EINTR.
/// 큐의 Arc를 쥔 채로 자지 않아요(자는 동안 프로세스가 끝나면 커널 스택이 그냥 버려져요).
fn wait(id: u64, seq: u64, until: Option<u64>) -> Result<(), SysError> {
    if let Some(t) = until {
        if crate::anonfd::now_tick() >= t {
            return Err(SysError::TimedOut);
        }
        crate::anonfd::wake_at(t, id);
    }
    if scheduler::signal_pending() {
        return Err(SysError::Interrupted);
    }
    scheduler::wait_for_pipe(id, seq);
    Ok(())
}

fn send(fd: u64, ptr: u64, len: u64, prio: u64, timeout: u64) -> SysResult {
    let prio = prio & 0xffff_ffff;
    if prio >= PRIO_MAX {
        return Err(SysError::Invalid);
    }
    let until = deadline(timeout)?;
    loop {
        let seq = scheduler::poll_seq();
        let id = {
            let (a, nonblock) = queue(fd)?;
            let f = a.as_any().downcast_ref::<MqFile>().unwrap();
            if !f.write {
                return Err(SysError::BadFd);
            }
            if len > f.q.msgsize {
                return Err(SysError::MsgSize);
            }
            let data = syscall::user_bytes(ptr, len)?.to_vec();
            let mut st = f.q.st.lock();
            if (st.msgs.len() as u64) < f.q.maxmsg {
                let at = st.msgs.iter().position(|m| m.0 < prio as u32).unwrap_or(st.msgs.len());
                let first = st.msgs.is_empty();
                st.bytes += len;
                st.msgs.insert(at, (prio as u32, data));
                // 빈 큐에 첫 메시지가 왔고 기다리는 이가 없으면 알려요. 알림은 한 번 쓰면 사라져요.
                // (큐가 비어 있었으니 이 번호로 자는 태스크는 모두 받는 쪽이에요.)
                let asleep = crate::task::State::WaitingForPipe { id: f.q.wait_id };
                let tell = if first && !scheduler::any_task(|t| t.state == asleep) { st.notify.take() } else { None };
                drop(st);
                scheduler::wake_pipe_waiters(f.q.wait_id);
                if let Some(n) = tell.filter(|n| n.sig != 0 && n.exec == exec_of(n.tgid)) {
                    let me = crate::vfs::cred();
                    let info = crate::task::SigInfo {
                        code: SI_MESGQ,
                        pid: scheduler::current_tgid() as u32,
                        uid: me.uid,
                        value: n.value,
                        ..Default::default()
                    };
                    scheduler::post_info(n.tgid, n.sig, info);
                }
                return Ok(0);
            }
            if nonblock {
                return Err(SysError::Again);
            }
            f.q.wait_id
        };
        wait(id, seq, until)?;
    }
}

fn receive(fd: u64, ptr: u64, len: u64, prio: u64, timeout: u64) -> SysResult {
    let until = deadline(timeout)?;
    loop {
        let seq = scheduler::poll_seq();
        let id = {
            let (a, nonblock) = queue(fd)?;
            let f = a.as_any().downcast_ref::<MqFile>().unwrap();
            if !f.read {
                return Err(SysError::BadFd);
            }
            if len < f.q.msgsize {
                return Err(SysError::MsgSize);
            }
            // 받은 뒤에 못 쓰면 메시지가 사라지니 쓸 자리를 먼저 봐요.
            syscall::check_user(ptr, f.q.msgsize, true)?;
            if prio != 0 {
                syscall::check_user(prio, 4, true)?;
            }
            let mut st = f.q.st.lock();
            if !st.msgs.is_empty() {
                let (p, data) = st.msgs.remove(0);
                st.bytes -= data.len() as u64;
                drop(st);
                scheduler::wake_pipe_waiters(f.q.wait_id);
                crate::linux::write_user(ptr, &data)?;
                if prio != 0 {
                    crate::linux::write_user(prio, &p.to_le_bytes())?;
                }
                return Ok(data.len() as u64);
            }
            if nonblock {
                return Err(SysError::Again);
            }
            f.q.wait_id
        };
        wait(id, seq, until)?;
    }
}

fn exec_of(tgid: u64) -> Option<u64> {
    let mut id = None;
    scheduler::with_each(|t| {
        if t.tgid == tgid {
            id = Some(t.x.proc.exec_id());
        }
    });
    id
}

fn notify(fd: u64, event: u64) -> SysResult {
    const SIGEV_SIGNAL: i32 = 0;
    const SIGEV_NONE: i32 = 1;
    let me = scheduler::current_tgid();
    let new = if event == 0 {
        None
    } else {
        // struct sigevent: value u64 | signo i32 | notify i32
        let b = syscall::user_bytes(event, 16)?;
        let value = u64::from_le_bytes(b[0..8].try_into().unwrap());
        let sig = i32::from_le_bytes(b[8..12].try_into().unwrap());
        match i32::from_le_bytes(b[12..16].try_into().unwrap()) {
            SIGEV_NONE => Some(Notify { tgid: me, exec: exec_of(me), sig: 0, value }),
            SIGEV_SIGNAL if (1..=64).contains(&sig) => Some(Notify { tgid: me, exec: exec_of(me), sig: sig as u64, value }),
            _ => return Err(SysError::Invalid),
        }
    };
    let (a, _) = queue(fd)?;
    let f = a.as_any().downcast_ref::<MqFile>().unwrap();
    let owner = f.q.st.lock().notify.as_ref().map(|n| n.tgid);
    let mine = owner == Some(me);
    let taken = owner.is_some_and(scheduler::tgid_alive);
    match new {
        Some(_) if taken => Err(SysError::Busy),
        Some(n) => {
            f.q.st.lock().notify = Some(n);
            Ok(0)
        }
        None => {
            if mine {
                f.q.st.lock().notify = None;
            }
            Ok(0)
        }
    }
}

/// struct mq_attr: flags, maxmsg, msgsize, curmsgs(모두 long), 빈 칸 4개
fn getsetattr(fd: u64, new: u64, old: u64) -> SysResult {
    let open = syscall::file(fd)?;
    let crate::task::Handle::Anon(a) = &open.handle else { return Err(SysError::BadFd) };
    let f = a.as_any().downcast_ref::<MqFile>().ok_or(SysError::BadFd)?;
    let set = if new != 0 {
        let v = crate::linux::read_u64(new)?;
        if v & !O_NONBLOCK != 0 {
            return Err(SysError::Invalid);
        }
        Some(v)
    } else {
        None
    };
    if old != 0 {
        let cur = f.q.st.lock().msgs.len() as u64;
        let mut b = [0u8; 64];
        for (i, v) in [open.flags.load(Ordering::Relaxed) as u64 & O_NONBLOCK, f.q.maxmsg, f.q.msgsize, cur].iter().enumerate() {
            b[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
        }
        crate::linux::write_user(old, &b)?;
    }
    if let Some(v) = set {
        if v != 0 {
            open.flags.fetch_or(O_NONBLOCK as u32, Ordering::Relaxed);
        } else {
            open.flags.fetch_and(!(O_NONBLOCK as u32), Ordering::Relaxed);
        }
    }
    Ok(0)
}
