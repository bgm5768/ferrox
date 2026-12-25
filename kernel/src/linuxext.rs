//! (34단계) 리눅스 시스템 호출 묶음: 그동안 ENOSYS를 돌려주던 것들.
//!
//! timerfd, signalfd, inotify, memfd_create, waitid, preadv/pwritev(2), copy_file_range, close_range,
//! mlock 무리, sched_* 무리, System V IPC(shm, sem, msg). Node.js(libuv), systemd 없는 데몬들, Python의
//! os/asyncio/multiprocessing이 기대하는 것들이에요.
//!
//! 여기는 인자를 풀고 사용자 메모리와 오가는 일만 해요. 진짜 일은 anonfd.rs, inotify.rs, sysvipc.rs가 해요.

use crate::anonfd::{self, AnonFile, SignalFd, TimerFd};
use crate::linux::{read_u64, set_cloexec, timespec, write_user};
use crate::scheduler;
use crate::syscall::{self, SysError, SysResult};
use crate::sysvipc;
use crate::task::{Handle, OpenFile};
use crate::vfs;
use alloc::string::String;
use alloc::sync::Arc;

const O_CLOEXEC: u64 = crate::linuxfs::O_CLOEXEC;
const O_NONBLOCK: u64 = crate::task::O_NONBLOCK as u64;

mod nr {
    pub const SHMGET: u64 = 29;
    pub const SHMAT: u64 = 30;
    pub const SHMCTL: u64 = 31;
    pub const SEMGET: u64 = 64;
    pub const SEMOP: u64 = 65;
    pub const SEMCTL: u64 = 66;
    pub const SHMDT: u64 = 67;
    pub const MSGGET: u64 = 68;
    pub const MSGSND: u64 = 69;
    pub const MSGRCV: u64 = 70;
    pub const MSGCTL: u64 = 71;
    pub const SCHED_SETPARAM: u64 = 142;
    pub const SCHED_GETPARAM: u64 = 143;
    pub const SCHED_SETSCHEDULER: u64 = 144;
    pub const SCHED_GETSCHEDULER: u64 = 145;
    pub const SCHED_GET_PRIORITY_MAX: u64 = 146;
    pub const SCHED_GET_PRIORITY_MIN: u64 = 147;
    pub const SCHED_RR_GET_INTERVAL: u64 = 148;
    pub const MLOCK: u64 = 149;
    pub const MUNLOCK: u64 = 150;
    pub const MLOCKALL: u64 = 151;
    pub const MUNLOCKALL: u64 = 152;
    pub const SCHED_SETAFFINITY: u64 = 203;
    pub const SEMTIMEDOP: u64 = 220;
    pub const WAITID: u64 = 247;
    pub const INOTIFY_INIT: u64 = 253;
    pub const INOTIFY_ADD_WATCH: u64 = 254;
    pub const INOTIFY_RM_WATCH: u64 = 255;
    pub const SIGNALFD: u64 = 282;
    pub const TIMERFD_CREATE: u64 = 283;
    pub const TIMERFD_SETTIME: u64 = 286;
    pub const TIMERFD_GETTIME: u64 = 287;
    pub const SIGNALFD4: u64 = 289;
    pub const INOTIFY_INIT1: u64 = 294;
    pub const PREADV: u64 = 295;
    pub const PWRITEV: u64 = 296;
    pub const MEMFD_CREATE: u64 = 319;
    pub const MLOCK2: u64 = 325;
    pub const COPY_FILE_RANGE: u64 = 326;
    pub const PREADV2: u64 = 327;
    pub const PWRITEV2: u64 = 328;
    pub const CLOSE_RANGE: u64 = 436;
}

pub fn handles(n: u64) -> bool {
    use nr::*;
    matches!(
        n,
        SHMGET | SHMAT | SHMCTL | SEMGET | SEMOP | SEMCTL | SHMDT | MSGGET | MSGSND | MSGRCV | MSGCTL
            | SCHED_SETPARAM | SCHED_GETPARAM | SCHED_SETSCHEDULER | SCHED_GETSCHEDULER | SCHED_GET_PRIORITY_MAX
            | SCHED_GET_PRIORITY_MIN | SCHED_RR_GET_INTERVAL | MLOCK | MUNLOCK | MLOCKALL | MUNLOCKALL
            | SCHED_SETAFFINITY | SEMTIMEDOP | WAITID | INOTIFY_INIT | INOTIFY_ADD_WATCH | INOTIFY_RM_WATCH
            | SIGNALFD | TIMERFD_CREATE | TIMERFD_SETTIME | TIMERFD_GETTIME | SIGNALFD4 | INOTIFY_INIT1
            | PREADV | PWRITEV | MEMFD_CREATE | MLOCK2 | COPY_FILE_RANGE | PREADV2 | PWRITEV2 | CLOSE_RANGE
    )
}

pub fn call(n: u64, a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> SysResult {
    use nr::*;
    let _ = f;
    match n {
        TIMERFD_CREATE => timerfd_create(a, b),
        TIMERFD_SETTIME => timerfd_settime(a, b, c, d),
        TIMERFD_GETTIME => timerfd_gettime(a, b),
        SIGNALFD => signalfd4(a, b, c, 0),
        SIGNALFD4 => signalfd4(a, b, c, d),
        INOTIFY_INIT => inotify_init(0),
        INOTIFY_INIT1 => inotify_init(a),
        INOTIFY_ADD_WATCH => inotify_add_watch(a, b, c),
        INOTIFY_RM_WATCH => inotify_rm_watch(a, b),
        MEMFD_CREATE => memfd_create(a, b),
        WAITID => waitid(a, b, c, d),
        PREADV => vec_io(a, b, c, d as i64, 0, false),
        PWRITEV => vec_io(a, b, c, d as i64, 0, true),
        PREADV2 => vec_io(a, b, c, d as i64, f, false),
        PWRITEV2 => vec_io(a, b, c, d as i64, f, true),
        COPY_FILE_RANGE => copy_file_range(a, b, c, d, e, f),
        CLOSE_RANGE => close_range(a, b, c),
        // 스왑이 없어서 모든 페이지가 늘 메모리에 있어요. 잠그는 것은 할 일이 없어요.
        MLOCK | MUNLOCK => Ok(0),
        MLOCK2 => if c & !1 != 0 { Err(SysError::Invalid) } else { Ok(0) },
        MLOCKALL => if a == 0 || a & !7 != 0 { Err(SysError::Invalid) } else { Ok(0) },
        MUNLOCKALL => Ok(0),
        // CPU를 정해 묶는 일은 하지 않아요(스케줄러가 알아서 나눠요). 받기만 해요.
        SCHED_SETAFFINITY => {
            check_pid(a)?;
            if b == 0 {
                return Err(SysError::Invalid);
            }
            syscall::user_bytes(c, b.min(128))?;
            Ok(0)
        }
        SCHED_GETPARAM => {
            check_pid(a)?;
            write_user(b, &0i32.to_le_bytes())?;
            Ok(0)
        }
        SCHED_SETPARAM => {
            check_pid(a)?;
            let p = syscall::user_bytes(b, 4)?;
            if i32::from_le_bytes([p[0], p[1], p[2], p[3]]) != 0 { Err(SysError::Invalid) } else { Ok(0) }
        }
        SCHED_GETSCHEDULER => check_pid(a).and_then(|_| crate::sysmisc::sched_policy(a)).map(|(p, _)| p as u64),
        SCHED_SETSCHEDULER => sched_setscheduler(a, b, c),
        SCHED_GET_PRIORITY_MAX => match a {
            1 | 2 => Ok(99),
            0 | 3 | 5 => Ok(0),
            _ => Err(SysError::Invalid),
        },
        SCHED_GET_PRIORITY_MIN => match a {
            1 | 2 => Ok(1),
            0 | 3 | 5 => Ok(0),
            _ => Err(SysError::Invalid),
        },
        SCHED_RR_GET_INTERVAL => {
            check_pid(a)?;
            write_user(b, &timespec(100_000_000))?; // 시간 조각 100ms
            Ok(0)
        }
        SHMGET => sysvipc::shmget(a, b, c),
        SHMAT => sysvipc::shmat(a, b, c),
        SHMDT => sysvipc::shmdt(a),
        SHMCTL => sysvipc::shmctl(a, b, c),
        SEMGET => sysvipc::semget(a, b, c),
        SEMOP => sysvipc::semop(a, b, c, None),
        SEMTIMEDOP => {
            let t = if d == 0 { None } else { Some(read_timespec(d)?) };
            sysvipc::semop(a, b, c, t)
        }
        SEMCTL => sysvipc::semctl(a, b, c, d),
        MSGGET => sysvipc::msgget(a, b),
        MSGSND => sysvipc::msgsnd(a, b, c, d),
        MSGRCV => sysvipc::msgrcv(a, b, c, d as i64, e),
        MSGCTL => sysvipc::msgctl(a, b, c),
        _ => Err(SysError::NoSys),
    }
}

/// pid 0은 나, 아니면 있는 프로세스(스레드)여야 해요.
fn check_pid(pid: u64) -> Result<(), SysError> {
    let pid = pid as i32;
    if pid < 0 {
        return Err(SysError::Invalid);
    }
    if pid == 0 {
        return Ok(());
    }
    let mut found = false;
    scheduler::with_each(|t| {
        if (t.id == pid as u64 || t.tgid == pid as u64) && t.is_user() {
            found = true;
        }
    });
    if found { Ok(()) } else { Err(SysError::NoProcess) }
}

/// SCHED_OTHER(0), SCHED_BATCH(3), SCHED_IDLE(5)은 우선순위 0이면 받아요. 실시간(FIFO 1, RR 2)은 없어요(EPERM).
fn sched_setscheduler(pid: u64, policy: u64, param: u64) -> SysResult {
    check_pid(pid)?;
    let p = syscall::user_bytes(param, 4)?;
    let prio = i32::from_le_bytes([p[0], p[1], p[2], p[3]]);
    match policy & !0x4000_0000 {
        p @ (0 | 3 | 5) if prio == 0 => crate::sysmisc::set_sched_policy(pid, p as u8).map(|_| 0),
        0 | 3 | 5 => Err(SysError::Invalid),
        1 | 2 => Err(SysError::Perm),
        _ => Err(SysError::Invalid),
    }
}

/// struct timespec 하나를 나노초로(음수나 1초 넘는 나노초는 EINVAL)
pub(crate) fn read_timespec(ptr: u64) -> Result<u64, SysError> {
    let sec = read_u64(ptr)? as i64;
    let nsec = read_u64(ptr + 8)? as i64;
    if sec < 0 || !(0..1_000_000_000).contains(&nsec) {
        return Err(SysError::Invalid);
    }
    Ok((sec as u64).saturating_mul(1_000_000_000).saturating_add(nsec as u64))
}

/// 새 fd를 만들고 CLOEXEC, NONBLOCK을 붙여요.
pub(crate) fn new_fd(handle: Handle, flags: u64, path: Option<String>) -> SysResult {
    let open = match path {
        Some(p) => OpenFile::with_path(handle, 0, p),
        None => OpenFile::new(handle),
    };
    let fd = syscall::alloc_fd(open)?;
    if flags & O_CLOEXEC != 0 {
        set_cloexec(fd, true);
    }
    if flags & O_NONBLOCK != 0 {
        if let Ok(open) = syscall::file(fd) {
            open.flags.fetch_or(O_NONBLOCK as u32, core::sync::atomic::Ordering::Relaxed);
        }
    }
    Ok(fd)
}

fn anon(fd: u64) -> Result<Arc<dyn AnonFile>, SysError> {
    match syscall::handle(fd)? {
        Handle::Anon(a) => Ok(a),
        _ => Err(SysError::Invalid),
    }
}

// ---- timerfd ------------------------------------------------------------------------------------

fn timerfd_create(clock: u64, flags: u64) -> SysResult {
    use anonfd::*;
    if flags & !(O_CLOEXEC | O_NONBLOCK) != 0 {
        return Err(SysError::Invalid);
    }
    if !matches!(clock, CLOCK_REALTIME | CLOCK_MONOTONIC | CLOCK_BOOTTIME | CLOCK_REALTIME_ALARM | CLOCK_BOOTTIME_ALARM) {
        return Err(SysError::Invalid);
    }
    new_fd(Handle::Anon(Arc::new(TimerFd::new(clock))), flags, None)
}

fn with_timer<R>(fd: u64, f: impl FnOnce(&TimerFd) -> R) -> Result<R, SysError> {
    let a = anon(fd)?;
    let t = a.as_any().downcast_ref::<TimerFd>().ok_or(SysError::Invalid)?;
    Ok(f(t))
}

fn write_itimerspec(ptr: u64, left: u64, interval: u64) -> Result<(), SysError> {
    let mut b = [0u8; 32];
    b[0..16].copy_from_slice(&timespec(interval));
    b[16..32].copy_from_slice(&timespec(left));
    write_user(ptr, &b)
}

fn timerfd_settime(fd: u64, flags: u64, new: u64, old: u64) -> SysResult {
    const TFD_TIMER_ABSTIME: u64 = 1;
    const TFD_TIMER_CANCEL_ON_SET: u64 = 2;
    if flags & !(TFD_TIMER_ABSTIME | TFD_TIMER_CANCEL_ON_SET) != 0 {
        return Err(SysError::Invalid);
    }
    let interval = read_timespec(new)?;
    let value = read_timespec(new + 16)?;
    let (left, ival) = with_timer(fd, |t| t.set(value, interval, flags & TFD_TIMER_ABSTIME != 0))?;
    if old != 0 {
        write_itimerspec(old, left, ival)?;
    }
    Ok(0)
}

fn timerfd_gettime(fd: u64, out: u64) -> SysResult {
    let (left, ival) = with_timer(fd, |t| t.get())?;
    write_itimerspec(out, left, ival)?;
    Ok(0)
}

// ---- signalfd -----------------------------------------------------------------------------------

fn signalfd4(fd: u64, mask_ptr: u64, size: u64, flags: u64) -> SysResult {
    if size != 8 || flags & !(O_CLOEXEC | O_NONBLOCK) != 0 {
        return Err(SysError::Invalid);
    }
    let mask = read_u64(mask_ptr)? & !scheduler::UNBLOCKABLE_BITS;
    if fd as i32 != -1 {
        let a = anon(fd)?;
        let s = a.as_any().downcast_ref::<SignalFd>().ok_or(SysError::Invalid)?;
        s.mask.store(mask, core::sync::atomic::Ordering::Relaxed);
        return Ok(fd);
    }
    new_fd(Handle::Anon(Arc::new(SignalFd::new(mask))), flags, None)
}

// ---- inotify ------------------------------------------------------------------------------------

fn inotify_init(flags: u64) -> SysResult {
    if flags & !(O_CLOEXEC | O_NONBLOCK) != 0 {
        return Err(SysError::Invalid);
    }
    let i: Arc<dyn AnonFile> = crate::inotify::new();
    new_fd(Handle::Anon(i), flags, None)
}

fn with_inotify<R>(fd: u64, f: impl FnOnce(&crate::inotify::Inotify) -> Result<R, SysError>) -> Result<R, SysError> {
    let a = anon(fd)?;
    let i = a.as_any().downcast_ref::<crate::inotify::Inotify>().ok_or(SysError::Invalid)?;
    f(i)
}

fn inotify_add_watch(fd: u64, path: u64, mask: u64) -> SysResult {
    use crate::inotify::*;
    let mask = mask as u32;
    // fd부터 확인(리눅스와 같은 순서: 잘못된 fd면 경로를 보기 전에 EBADF/EINVAL)
    anon(fd)?;
    let path = crate::linuxfs::path_at(-100, path)?;
    crate::policy::check_path(&path, mask & IN_DONT_FOLLOW == 0, crate::policy::Access::Read)?; // (46단계) 이름과 바뀜을 알려 주니 읽기예요.
    let id = if mask & IN_DONT_FOLLOW != 0 { vfs::lookup_nofollow(&path)? } else { vfs::lookup(&path)? };
    let m = vfs::meta(id)?;
    if mask & IN_ONLYDIR != 0 && !m.is_dir() {
        return Err(SysError::NotDir);
    }
    // (43단계 점검) 정책 안에서도요: 지켜보면 그 디렉터리의 이름들이 보이니까 읽기로 쳐요.
    crate::policy::check_path(&path, mask & IN_DONT_FOLLOW == 0, crate::policy::Access::Read)?;
    // 지켜보려면 읽을 수 있어야 해요.
    if !vfs::permitted(&m, &vfs::cred(), 4) {
        return Err(SysError::Access);
    }
    with_inotify(fd, |i| i.add_watch(id, mask)).map(|wd| wd as u64)
}

fn inotify_rm_watch(fd: u64, wd: u64) -> SysResult {
    with_inotify(fd, |i| i.rm_watch(wd as i32)).map(|_| 0)
}

// ---- memfd_create -------------------------------------------------------------------------------

fn memfd_create(name: u64, flags: u64) -> SysResult {
    const MFD_CLOEXEC: u64 = 1;
    const MFD_ALLOW_SEALING: u64 = 2;
    // MFD_HUGETLB(4)와 그 크기 비트, MFD_EXEC/NOEXEC_SEAL(0x10, 8)
    const MFD_NOEXEC_SEAL: u64 = 8;
    const MFD_EXEC: u64 = 0x10;
    if flags & !(MFD_CLOEXEC | MFD_ALLOW_SEALING | MFD_NOEXEC_SEAL | MFD_EXEC) != 0 {
        return Err(SysError::Invalid);
    }
    let raw = crate::linux::c_string(name, 250)?;
    if raw.len() > 249 {
        return Err(SysError::Invalid);
    }
    let label = String::from_utf8_lossy(&raw).into_owned();
    let perm = if flags & MFD_NOEXEC_SEAL != 0 { 0o666 } else { 0o777 };
    let id = vfs::anon_ram_file(perm)?;
    // anon_ram_file이 한 번 열어 둔 것을 fd가 넘겨받아요(with_path가 한 번 더 열어서 하나를 내려놔요).
    crate::fsmisc::memfd_created(id, flags & MFD_ALLOW_SEALING != 0 || flags & MFD_NOEXEC_SEAL != 0); // (48단계) 봉인
    let r = new_fd(Handle::File { file: id, writable: true }, if flags & MFD_CLOEXEC != 0 { O_CLOEXEC } else { 0 }, Some(alloc::format!("/memfd:{} (deleted)", label)));
    vfs::closed(id);
    r
}

// ---- waitid -------------------------------------------------------------------------------------

fn waitid(idtype: u64, id: u64, info: u64, options: u64) -> SysResult {
    const P_ALL: u64 = 0;
    const P_PID: u64 = 1;
    const P_PGID: u64 = 2;
    const WNOHANG: u64 = 1;
    const WSTOPPED: u64 = 2;
    const WEXITED: u64 = 4;
    const WCONTINUED: u64 = 8;
    const WNOWAIT: u64 = 0x0100_0000;
    // __WNOTHREAD(받기만 해요), __WALL, __WCLONE
    const EXTRA: u64 = 0x2000_0000 | 0x4000_0000 | 0x8000_0000;
    let options = options as u32 as u64; // int라서 __WCLONE이면 부호가 위 비트까지 번져 와요.
    if options & !(WNOHANG | WSTOPPED | WEXITED | WCONTINUED | WNOWAIT | EXTRA) != 0 {
        return Err(SysError::Invalid);
    }
    if options & (WEXITED | WSTOPPED | WCONTINUED) == 0 {
        return Err(SysError::Invalid);
    }
    let mut pidfd_nonblock = false;
    let pid: i64 = match idtype {
        P_ALL => -1,
        P_PID => {
            if id as i32 <= 0 {
                return Err(SysError::Invalid);
            }
            id as i32 as i64
        }
        P_PGID => {
            if (id as i32) < 0 {
                return Err(SysError::Invalid);
            }
            if id == 0 { 0 } else { -(id as i32 as i64) }
        }
        // (48단계) P_PIDFD: pidfd가 가리키는 자식
        3 => {
            let (pid, nonblock) = crate::pidfd::pid_of(id)?;
            pidfd_nonblock = nonblock;
            pid as i64
        }
        _ => return Err(SysError::Invalid),
    };
    if info != 0 {
        crate::linux::c_out(info, 128)?;
    }
    // NONBLOCK pidfd: 아직이면 WNOHANG의 0 대신 EAGAIN이에요.
    let wait = options | if pidfd_nonblock { WNOHANG } else { 0 };
    let got = scheduler::waitpid_ex(pid, wait & (WNOHANG | WSTOPPED | WCONTINUED | 0xc000_0000), options & WEXITED != 0, options & WNOWAIT != 0)?;
    if got.is_none() && pidfd_nonblock && options & WNOHANG == 0 {
        return Err(SysError::Again);
    }
    let mut b = [0u8; 128];
    if let Some((child, st)) = got {
        const SIGCHLD: i32 = 17;
        const CLD_EXITED: i32 = 1;
        const CLD_KILLED: i32 = 2;
        const CLD_STOPPED: i32 = 5;
        const CLD_CONTINUED: i32 = 6;
        let (code, status) = match st {
            scheduler::WaitStatus::Exited(c) if (-64..=-1).contains(&c) => (CLD_KILLED, (-c) as i32),
            scheduler::WaitStatus::Exited(c) => (CLD_EXITED, (c & 0xff) as i32),
            scheduler::WaitStatus::Stopped(sig) => (CLD_STOPPED, sig as i32),
            scheduler::WaitStatus::Continued => (CLD_CONTINUED, 18), // SIGCONT
            scheduler::WaitStatus::Trapped(code) => (4, code as i32), // (48단계) CLD_TRAPPED
        };
        b[0..4].copy_from_slice(&SIGCHLD.to_le_bytes());
        b[8..12].copy_from_slice(&code.to_le_bytes());
        b[16..20].copy_from_slice(&(child as u32).to_le_bytes());
        b[20..24].copy_from_slice(&vfs::cred().uid.to_le_bytes());
        b[24..28].copy_from_slice(&status.to_le_bytes());
        if matches!(st, scheduler::WaitStatus::Exited(_)) && options & WNOWAIT == 0 {
            crate::sysmisc::reaped(child); // (48단계) 자식이 쓴 CPU 시간
        }
    }
    // WNOHANG인데 아무도 없으면 si_pid = 0(위에서 0으로 채웠어요).
    if info != 0 {
        write_user(info, &b)?;
    }
    Ok(0)
}

// ---- preadv / pwritev (2) -----------------------------------------------------------------------

/// offset이 -1이면(preadv2/pwritev2만) 지금 위치를 써요(readv/writev와 같아요).
fn vec_io(fd: u64, iov: u64, count: u64, offset: i64, flags: u64, write: bool) -> SysResult {
    // RWF_HIPRI 1, RWF_DSYNC 2, RWF_SYNC 4, RWF_NOWAIT 8, RWF_APPEND 0x10: DSYNC와 SYNC는 다 쓴 뒤 fsync해요(54단계). 나머지는 받기만 해요.
    if flags & !0x1f != 0 {
        return Err(SysError::OpNotSupp);
    }
    if count > 1024 {
        return Err(SysError::Invalid);
    }
    if write && flags & 6 != 0 {
        let n = vec_io(fd, iov, count, offset, flags & !6, write)?;
        if matches!(syscall::handle(fd)?, Handle::File { .. }) {
            crate::linux::sys_fsync(fd)?;
        }
        return Ok(n);
    }
    if offset == -1 {
        return if write { crate::linux::sys_writev(fd, iov, count) } else { crate::linux::sys_readv(fd, iov, count) };
    }
    if offset < 0 {
        return Err(SysError::Invalid);
    }
    let mut total = 0u64;
    for i in 0..count {
        let base = read_u64(iov + i * 16)?;
        let len = read_u64(iov + i * 16 + 8)?;
        if len == 0 {
            continue;
        }
        let at = (offset as u64).saturating_add(total);
        let r = if write { crate::linux::sys_pwrite(fd, base, len, at) } else { crate::linux::sys_pread(fd, base, len, at) };
        let n = match r {
            Ok(n) => n,
            Err(e) if total == 0 => return Err(e),
            Err(_) => break,
        };
        total += n;
        if n < len {
            break;
        }
    }
    Ok(total)
}

// ---- copy_file_range ----------------------------------------------------------------------------

fn copy_file_range(fd_in: u64, off_in: u64, fd_out: u64, off_out: u64, len: u64, flags: u64) -> SysResult {
    use core::sync::atomic::Ordering;
    if flags != 0 {
        return Err(SysError::Invalid);
    }
    let fin = syscall::file(fd_in)?;
    let fout = syscall::file(fd_out)?;
    let src = match &fin.handle {
        Handle::File { file, .. } => *file,
        Handle::Dir { .. } => return Err(SysError::IsDir),
        _ => return Err(SysError::Invalid),
    };
    let dst = match &fout.handle {
        Handle::File { file, writable: true } => *file,
        Handle::File { .. } => return Err(SysError::BadFd),
        Handle::Dir { .. } => return Err(SysError::IsDir),
        _ => return Err(SysError::Invalid),
    };
    if !fin.readable() {
        return Err(SysError::BadFd); // (48단계) O_WRONLY, O_PATH
    }
    if fout.flags.load(Ordering::Relaxed) & 0x400 != 0 {
        return Err(SysError::BadFd); // O_APPEND
    }
    let flags = fout.flags.load(Ordering::Relaxed);
    let turn = crate::vfs::begin_write(dst)?; // (54단계) 자리를 정하기 전에 차례를 받아요.
    let mut pin = if off_in != 0 { read_u64(off_in)? } else { fin.offset.load(Ordering::Relaxed) as u64 };
    let mut pout = if off_out != 0 { read_u64(off_out)? } else { fout.offset.load(Ordering::Relaxed) as u64 };
    if (pin as i64) < 0 || (pout as i64) < 0 {
        return Err(SysError::Invalid);
    }
    // 같은 파일에서 겹치는 범위는 안 돼요(리눅스도 EINVAL).
    if src == dst && pin < pout.saturating_add(len) && pout < pin.saturating_add(len) {
        return Err(SysError::Invalid);
    }
    let mut buf = alloc::vec![0u8; 64 * 1024];
    let mut done = 0u64;
    let len = len.min(0x7fff_f000);
    while done < len {
        let want = ((len - done) as usize).min(buf.len());
        let n = match vfs::read(src, pin as usize, &mut buf[..want]) {
            Ok(n) => n,
            Err(e) if done == 0 => return Err(e),
            Err(_) => break,
        };
        if n == 0 {
            break;
        }
        let room = match crate::rlimit::file_room(pout, n as u64) {
            Ok(r) => r as usize,
            Err(e) if done == 0 => return Err(e),
            Err(_) => break,
        };
        let w = match vfs::write(dst, pout as usize, &buf[..room]) {
            Ok(w) => w,
            Err(e) if done == 0 => return Err(e),
            Err(_) => break,
        };
        pin += w as u64;
        pout += w as u64;
        done += w as u64;
        if w < n {
            break;
        }
    }
    if off_in != 0 {
        write_user(off_in, &pin.to_le_bytes())?;
    } else {
        fin.offset.store(pin as usize, Ordering::Relaxed);
    }
    if off_out != 0 {
        write_user(off_out, &pout.to_le_bytes())?;
    } else {
        fout.offset.store(pout as usize, Ordering::Relaxed);
    }
    drop(turn);
    syscall::sync_write(flags, dst)?;
    Ok(done)
}

// ---- close_range --------------------------------------------------------------------------------

fn close_range(first: u64, last: u64, flags: u64) -> SysResult {
    const CLOSE_RANGE_UNSHARE: u64 = 2;
    const CLOSE_RANGE_CLOEXEC: u64 = 4;
    let first = first as u32 as u64;
    let last = last as u32 as u64;
    if flags & !(CLOSE_RANGE_UNSHARE | CLOSE_RANGE_CLOEXEC) != 0 || first > last {
        return Err(SysError::Invalid);
    }
    // fd 표는 크지 않아요(RLIMIT_NOFILE 최대 64). 1024까지만 봐요.
    for fd in first..=last.min(1023) {
        if syscall::file(fd).is_err() {
            continue;
        }
        if flags & CLOSE_RANGE_CLOEXEC != 0 {
            set_cloexec(fd, true);
        } else {
            let _ = syscall::sys_close(fd);
        }
    }
    Ok(0)
}
