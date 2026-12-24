//! 48단계: pidfd와 clone3
//!
//! pidfd는 "프로세스를 가리키는 파일 번호"예요. 번호(pid)는 끝난 뒤 다른 프로세스가 다시 쓸 수 있지만 pidfd는
//! 언제나 같은 프로세스예요(Ferrox의 번호는 다시 쓰지 않아서 번호만 들고 있어도 돼요). 끝나면 읽을 수 있다고
//! 표시되니 epoll로 다른 일과 함께 기다릴 수 있어요(파이썬 asyncio, systemd).
//!
//! clone과 clone3의 공통 몸통(`do_clone`)도 여기 있어요: 끝날 때 보낼 시그널, 자식 번호 적기, CLONE_PIDFD,
//! CLONE_VFORK(자식이 exec하거나 끝날 때까지 부모가 기다리기), CLONE_CLEAR_SIGHAND.
//! CLONE_VM은 스레드가 아니면 예전처럼 copy-on-write 복제예요: vfork한 자식이 쓴 값은 부모에게 보이지 않아요.

use crate::anonfd::AnonFile;
use crate::linux::{c_out, write_user};
use crate::scheduler;
use crate::syscall::{self, Registers, SysError, SysResult};
use crate::task::{Fd, Handle, SigInfo, Task};
use alloc::string::String;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

const SIGCHLD: u64 = scheduler::SIGCHLD;
const PIDFD_NONBLOCK: u64 = 0x800;

/// vfork한 부모가 기다리는 것
pub struct Vfork {
    pub id: u64,
    pub done: AtomicBool,
}

static NEXT: AtomicU64 = AtomicU64::new(1);

fn unique() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// 태스크마다 들고 다니는 상태(compat.rs의 TaskExt)
pub struct State {
    /// 끝날 때 부모에게 보낼 시그널(clone의 아래 8비트). 0이면 보내지 않아요.
    exit_signal: u64,
    /// exec할 때마다 바뀌는 번호. 부모가 그 뒤 다른 프로그램이 됐는지 알아봐요.
    exec_id: u64,
    /// 만들어질 때 부모의 exec_id
    made_by: u64,
    /// CLONE_CHILD_SETTID: 자식이 처음 돌 때 자기 메모리에 번호를 적을 곳
    set_tid: u64,
    vfork: Option<Arc<Vfork>>,
}

impl State {
    pub fn new() -> State {
        State { exit_signal: SIGCHLD, exec_id: unique(), made_by: 0, set_tid: 0, vfork: None }
    }

    /// fork·clone한 아이가 물려받는 것
    pub fn inherited(&self, thread: bool) -> State {
        State {
            exit_signal: if thread { self.exit_signal } else { SIGCHLD },
            exec_id: self.exec_id,
            made_by: if thread { self.made_by } else { self.exec_id },
            set_tid: 0,
            vfork: if thread { self.vfork.clone() } else { None },
        }
    }

    /// 새 프로그램으로 바뀔 때: 약속한 끝 시그널은 SIGCHLD로 돌아가요(리눅스와 같아요).
    pub fn on_exec(&mut self) {
        self.exit_signal = SIGCHLD;
        self.exec_id = unique();
    }

    pub fn exit_signal(&self) -> u64 {
        self.exit_signal
    }

    pub fn exec_id(&self) -> u64 {
        self.exec_id
    }

    pub fn made_by(&self) -> u64 {
        self.made_by
    }

    /// 만들어진 뒤 다른 프로그램으로 바뀌었나요(exec)?
    pub fn execed(&self) -> bool {
        self.exec_id != self.made_by
    }

    /// wait에 __WCLONE이나 __WALL을 줘야 보이는 자식인가요?
    pub fn cloned(&self) -> bool {
        self.exit_signal != SIGCHLD
    }

    pub fn take_vfork(&mut self) -> Option<Arc<Vfork>> {
        self.vfork.take()
    }
}

// ---- pidfd --------------------------------------------------------------------------------------

/// 열린 pidfd 수. 0이면 프로세스가 끝날 때 깨울 곳이 없어요.
static OPEN: AtomicUsize = AtomicUsize::new(0);

pub fn in_use() -> bool {
    OPEN.load(Ordering::SeqCst) != 0
}

pub struct PidFd {
    /// CLONE_PIDFD는 자식을 만들기 전에 번호부터 받아 두어서, 처음엔 0일 수 있어요.
    pid: AtomicU64,
    id: u64,
}

impl PidFd {
    fn new(pid: u64) -> PidFd {
        OPEN.fetch_add(1, Ordering::SeqCst);
        PidFd { pid: AtomicU64::new(pid), id: crate::pipe::new_wait_id() }
    }

    fn pid(&self) -> u64 {
        self.pid.load(Ordering::SeqCst)
    }

    fn exited(&self) -> bool {
        let pid = self.pid();
        pid != 0 && !is_init(pid) && !scheduler::tgid_alive(pid)
    }
}

impl Drop for PidFd {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 1번(init) 자리는 커널이 맡아요. 그 pidfd는 언제나 살아 있어요.
fn is_init(pid: u64) -> bool {
    pid == 1 && !crate::procfs::user_pid_exists(1)
}

impl AnonFile for PidFd {
    fn as_any(&self) -> &dyn core::any::Any {
        self
    }
    fn kind(&self) -> &'static str {
        "pidfd"
    }
    fn wait_id(&self) -> u64 {
        self.id
    }
    /// pidfd는 읽는 파일이 아니에요.
    fn try_read(&self, _buf: &mut [u8]) -> Result<Option<usize>, SysError> {
        Err(SysError::Invalid)
    }
    /// 프로세스(의 모든 스레드)가 끝나면 읽을 수 있다고 알려요.
    fn poll_state(&self) -> (bool, bool) {
        (self.exited(), false)
    }
    fn fdinfo(&self) -> String {
        let pid = self.pid();
        // 끝나서 부모가 거둬 간 뒤에는 -1
        let shown = if self.exited() && !scheduler::is_zombie(pid) { -1 } else { pid as i64 };
        alloc::format!("Pid:\t{}\nNSpid:\t{}\n", shown, shown)
    }
}

/// 파일 번호 fd가 가리키는 (pid, NONBLOCK인가). pidfd가 아니면 EBADF
pub fn pid_of(fd: u64) -> Result<(u64, bool), SysError> {
    let f = syscall::file(fd)?;
    match &f.handle {
        Handle::Anon(a) => {
            let p = a.as_any().downcast_ref::<PidFd>().ok_or(SysError::BadFd)?;
            if p.pid() == 0 {
                return Err(SysError::NoProcess); // 다른 스레드가 clone으로 만드는 중
            }
            Ok((p.pid(), f.flags.load(Ordering::Relaxed) & crate::task::O_NONBLOCK != 0))
        }
        _ => Err(SysError::BadFd),
    }
}

/// pidfd를 만들어요(언제나 close-on-exec).
fn install(p: Arc<PidFd>, flags: u64) -> SysResult {
    const O_CLOEXEC: u64 = 0o2000000;
    crate::linuxext::new_fd(Handle::Anon(p), O_CLOEXEC | flags, None)
}

fn pidfd_open(pid: u64, flags: u64) -> SysResult {
    let pid = pid as i32;
    // PIDFD_THREAD(스레드를 가리키는 pidfd)는 없어요.
    if pid <= 0 || flags & !PIDFD_NONBLOCK != 0 {
        return Err(SysError::Invalid);
    }
    let pid = pid as u64;
    if !is_init(pid) {
        scheduler::pidfd_target(pid)?;
    }
    install(Arc::new(PidFd::new(pid)), flags)
}

fn send_signal(fd: u64, sig: u64, info: u64, flags: u64) -> SysResult {
    if flags as u32 != 0 {
        return Err(SysError::Invalid);
    }
    let sig = sig as i32 as i64 as u64;
    let (pid, _) = pid_of(fd)?;
    if sig > 64 {
        return Err(SysError::Invalid);
    }
    let si = if info != 0 {
        let (signo, si) = crate::ptimer::read_siginfo(sig, info)?;
        if signo as i64 as u64 != sig {
            return Err(SysError::Invalid);
        }
        if crate::ptimer::forged(&si, pid) {
            return Err(SysError::Perm);
        }
        si
    } else {
        SigInfo { code: 0, pid: scheduler::current_tgid() as u32, uid: crate::vfs::cred().uid, ..Default::default() }
    };
    if is_init(pid) {
        return crate::linux::sys_kill(1, sig);
    }
    if let Some(n) = crate::undo::signal_note(pid as i64, sig) {
        crate::undo::outside(&n); // (50단계)
    }
    crate::ptimer::send(pid, None, sig, si)
}

/// 다른 프로세스의 열린 파일을 내 번호로 가져와요. ptrace로 붙을 수 있는 상대여야 하고,
/// 정책 안이면 그 파일을 내가 직접 열어도 되는 것이어야 해요(정책 전에 열어 둔 번호로 규칙을 넘지 못하게).
fn getfd(fd: u64, target: u64, flags: u64) -> SysResult {
    if flags as u32 != 0 {
        return Err(SysError::Invalid);
    }
    let (pid, _) = pid_of(fd)?;
    let table = scheduler::files_of(pid)?;
    let got = table.lock().fds.get(target as u32 as usize).cloned().flatten();
    drop(table);
    let file = got.ok_or(SysError::BadFd)?;
    policy_allows(&file)?;
    let new = syscall::alloc_fd(file)?;
    crate::linux::set_cloexec(new, true);
    Ok(new)
}

fn policy_allows(f: &Fd) -> Result<(), SysError> {
    use crate::policy::{self, Access};
    if !policy::active() {
        return Ok(());
    }
    let (path, acc) = match &f.handle {
        // 이름 없는 메모리 파일(memfd)은 경로가 없어요.
        Handle::File { .. } if f.path.starts_with("/memfd:") => return Ok(()),
        Handle::File { writable, .. } => (f.path.as_str(), if *writable { Access::Write } else { Access::Read }),
        Handle::Dir { path, .. } => (path.as_str(), Access::Read),
        _ => return Ok(()),
    };
    if path.is_empty() {
        return Err(SysError::Access); // 어느 파일인지 모르면 안 돼요.
    }
    match policy::check_path(path, true, acc) {
        Err(SysError::NotFound) => Err(SysError::Access),
        r => r,
    }
}

// ---- clone, clone3 --------------------------------------------------------------------------------

const CLONE_VM: u64 = 0x100;
const CLONE_FS: u64 = 0x200;
const CLONE_FILES: u64 = 0x400;
const CLONE_SIGHAND: u64 = 0x800;
const CLONE_PIDFD: u64 = 0x1000;
const CLONE_VFORK: u64 = 0x4000;
const CLONE_PARENT: u64 = 0x8000;
const CLONE_THREAD: u64 = 0x1_0000;
const CLONE_SETTLS: u64 = 0x8_0000;
const CLONE_PARENT_SETTID: u64 = crate::linux::CLONE_PARENT_SETTID;
const CLONE_CHILD_CLEARTID: u64 = crate::linux::CLONE_CHILD_CLEARTID;
const CLONE_CHILD_SETTID: u64 = crate::linux::CLONE_CHILD_SETTID;
const CLONE_DETACHED: u64 = 0x40_0000;
const CLONE_CLEAR_SIGHAND: u64 = 1 << 32;
const CLONE_INTO_CGROUP: u64 = 1 << 33;
/// 새 이름 공간 깃발들(TIME, NS, CGROUP, UTS, IPC, USER, PID, NET). ns.rs의 몫이에요.
const CLONE_NEW_ANY: u64 = 0x80 | 0x2_0000 | 0x200_0000 | 0x400_0000 | 0x800_0000 | 0x1000_0000 | 0x2000_0000 | 0x4000_0000;

/// clone과 clone3의 인자를 한 모양으로
pub struct CloneArgs {
    /// 아래 8비트(끝 시그널)는 뺀 깃발들
    pub flags: u64,
    pub exit_signal: u64,
    /// 새 스택의 맨 위(0이면 부모와 같은 자리)
    pub stack: u64,
    pub pidfd: u64,
    pub parent_tid: u64,
    pub child_tid: u64,
    pub tls: u64,
}

/// 예전 방식 clone(깃발, 스택, parent_tid, child_tid, tls). CLONE_PIDFD면 pidfd를 parent_tid 자리에 적어요.
pub fn legacy_clone(regs: &Registers, flags: u64, stack: u64, ptid: u64, ctid: u64, tls: u64) -> SysResult {
    let flags = flags & 0xffff_ffff;
    if flags & CLONE_PIDFD != 0 && flags & (CLONE_PARENT_SETTID | CLONE_DETACHED) != 0 {
        return Err(SysError::Invalid);
    }
    do_clone(regs, &CloneArgs { flags: flags & !0xff, exit_signal: flags & 0xff, stack, pidfd: ptid, parent_tid: ptid, child_tid: ctid, tls })
}

pub fn do_clone(regs: &Registers, a: &CloneArgs) -> SysResult {
    let f = a.flags;
    // 리눅스 규칙: 스레드는 시그널 처리 방법을, 시그널 처리 방법은 주소 공간을 함께 써야 해요.
    if f & CLONE_SIGHAND != 0 && f & CLONE_VM == 0 || f & CLONE_THREAD != 0 && f & CLONE_SIGHAND == 0 {
        return Err(SysError::Invalid);
    }
    let tls = (f & CLONE_SETTLS != 0).then_some(a.tls);
    if f & CLONE_THREAD != 0 {
        // 스레드를 가리키는 pidfd와 스레드만 새 이름 공간에 넣기는 없어요.
        if a.stack == 0 || f & (CLONE_PIDFD | CLONE_NEW_ANY) != 0 {
            return Err(SysError::Invalid);
        }
        return syscall::clone_thread(regs, f, a.stack, a.parent_tid, a.child_tid, tls);
    }

    // 프로세스끼리 파일 표·cwd·주소 공간을 함께 쓰는 일은 이 커널에 없어요. 되는 척하지 않아요.
    // (vfork 방식의 CLONE_VM은 자식이 곧 exec하거나 끝나서 베껴도 돼요.)
    if f & (CLONE_FILES | CLONE_FS) != 0 || f & CLONE_VM != 0 && f & CLONE_VFORK == 0 {
        return Err(SysError::Invalid);
    }

    // pidfd 번호는 자식을 만들기 전에 받아 둬요: 번호가 모자라면 자식 없이 실패해야 해요.
    let pidfd = if f & CLONE_PIDFD != 0 {
        c_out(a.pidfd, 4)?;
        let p = Arc::new(PidFd::new(0));
        let fd = install(p.clone(), 0)?;
        Some((p, fd))
    } else {
        None
    };
    let vfork = (f & CLONE_VFORK != 0).then(|| Arc::new(Vfork { id: unique(), done: AtomicBool::new(false) }));
    let mut dropped: Option<Fd> = None;
    // (53단계) 내 부모가 커널 태스크(hostctl)면 형제는 고아로 만들어요. hostctl은 자기가 띄운 것만 기다려서, 그 자식이
    // 되면 끝난 기록이 치워지지 않고 쌓여 다른 프로세스의 종료 코드까지 밀어냈어요.
    let kernel_child = f & CLONE_PARENT != 0 && scheduler::parent_is_kernel();
    // 자식이 돌기 전에(스케줄러 락 안에서) 채워요.
    let mut setup = |child: &mut Task, parent: &Task| {
        let p = &mut child.x.proc;
        p.exit_signal = if a.exit_signal <= 64 { a.exit_signal } else { 0 };
        p.vfork = vfork.clone();
        if f & CLONE_CHILD_SETTID != 0 {
            p.set_tid = a.child_tid;
        }
        if f & CLONE_PARENT != 0 {
            // 형제로 만들기: 부모도, 부모에게 보낼 시그널도 나와 같아요(내가 부모에게 다른 시그널을 보내게 할 수 없어요).
            child.parent = if kernel_child { scheduler::KERNEL } else { parent.parent };
            p.exit_signal = parent.x.proc.exit_signal;
            p.made_by = parent.x.proc.made_by;
        }
        if f & CLONE_CHILD_CLEARTID != 0 {
            child.clear_child_tid = a.child_tid;
        }
        if f & CLONE_CLEAR_SIGHAND != 0 {
            for s in child.sigactions.iter_mut().filter(|s| s.handler > 1) {
                *s = crate::task::SigAction::default();
            }
        }
        if let Some((p, fd)) = &pidfd {
            p.pid.store(child.id, Ordering::SeqCst);
            // 자식의 번호표에는 이 pidfd가 없어요(버리는 건 락 밖에서).
            let mut t = child.files.lock();
            dropped = t.fds.get_mut(*fd as usize).and_then(|s| s.take());
            t.set_cloexec(*fd as usize, false);
        }
    };
    let stack = (a.stack != 0).then_some(a.stack);
    let made = crate::ns::with_clone(f, || syscall::fork_setup(regs, stack, tls, &mut setup));
    drop(dropped);
    let pid = match made {
        Ok(pid) => pid,
        Err(e) => {
            if let Some((_, fd)) = pidfd {
                let _ = syscall::sys_close(fd);
            }
            return Err(e);
        }
    };
    if f & CLONE_PARENT_SETTID != 0 && a.parent_tid != 0 {
        let _ = write_user(a.parent_tid, &(pid as u32).to_le_bytes());
    }
    if let Some((_, fd)) = pidfd {
        let _ = write_user(a.pidfd, &(fd as u32).to_le_bytes());
    }
    if let Some(v) = vfork {
        crate::ptrace::child_made(pid); // 추적자가 아이를 움직이게, 잠들기 전에 알려요.
        scheduler::wait_vfork(&v);
    }
    Ok(pid)
}

/// fork한 자식이 처음 돌 때(자기 주소 공간에서): CLONE_CHILD_SETTID
pub fn child_start() {
    let at = scheduler::with_current(|t| core::mem::take(&mut t.x.proc.set_tid));
    if at != 0 {
        let _ = write_user(at, &(scheduler::current_id() as u32).to_le_bytes());
    }
}

/// clone3(clone_args 주소, 크기). 구조체가 커널이 아는 것보다 길면 나머지는 모두 0이어야 해요(E2BIG).
fn clone3(regs: &Registers, ptr: u64, size: u64) -> SysResult {
    const VER0: u64 = 64;
    const KNOWN: usize = 88;
    if size > 4096 {
        return Err(SysError::TooBig);
    }
    if size < VER0 {
        return Err(SysError::Invalid);
    }
    let mut w = [0u64; KNOWN / 8];
    {
        let b = syscall::user_bytes(ptr, size)?;
        if b.iter().skip(KNOWN).any(|&x| x != 0) {
            return Err(SysError::TooBig);
        }
        for (i, c) in b[..b.len().min(KNOWN)].chunks(8).enumerate() {
            let mut v = [0u8; 8];
            v[..c.len()].copy_from_slice(c);
            w[i] = u64::from_le_bytes(v);
        }
    }
    let [flags, pidfd, child_tid, parent_tid, exit_signal, stack, stack_size, tls, set_tid, set_tid_size, _cgroup] = w;
    let legal = 0xffff_ff00 | 0x80 | CLONE_CLEAR_SIGHAND | CLONE_INTO_CGROUP;
    if flags & !legal != 0 || flags & CLONE_DETACHED != 0 || exit_signal > 64 {
        return Err(SysError::Invalid);
    }
    if flags & CLONE_SIGHAND != 0 && flags & CLONE_CLEAR_SIGHAND != 0 || flags & (CLONE_THREAD | CLONE_PARENT) != 0 && exit_signal != 0 {
        return Err(SysError::Invalid);
    }
    // cgroup은 없어요.
    if flags & CLONE_INTO_CGROUP != 0 {
        return Err(SysError::Invalid);
    }
    if (set_tid == 0) != (set_tid_size == 0) || set_tid_size > 32 {
        return Err(SysError::Invalid);
    }
    // 번호를 골라 만들기(체크포인트 되살리기)는 아무에게도 허락하지 않아요. 번호를 다시 쓰지 않는다는 약속이 깨져요.
    if set_tid != 0 {
        return Err(SysError::Perm);
    }
    if (stack == 0) != (stack_size == 0) {
        return Err(SysError::Invalid);
    }
    let top = stack.checked_add(stack_size).ok_or(SysError::Fault)?;
    // (46단계) 사용자 주소인지만 봐요. glibc는 맨 아래의 보호 페이지(PROT_NONE)까지 넣어 부르고, 나머지도 아직 안 건드린 메모리예요.
    // 못 쓰는 스택이면 새 스레드가 처음 쓸 때 스스로 SIGSEGV를 받아요(리눅스와 같아요).
    if stack != 0 && (stack < crate::memory::USER_START || top > crate::memory::USER_END) {
        return Err(SysError::Fault);
    }
    do_clone(regs, &CloneArgs { flags, exit_signal, stack: top, pidfd, parent_tid, child_tid, tls })
}

/// 우리 번호면 Some(결과), 아니면 None
pub fn call(number: u64, regs: &mut Registers) -> Option<SysResult> {
    let (a, b, c, d) = (regs.rdi, regs.rsi, regs.rdx, regs.r10);
    Some(match number {
        424 => send_signal(a, b, c, d),
        434 => pidfd_open(a, b),
        435 => clone3(regs, a, b),
        438 => getfd(a, b, c),
        _ => return None,
    })
}

/// 남의 열린 파일을 가져가는 일은 기록해요.
pub fn audit_before(number: u64, regs: &Registers) -> Option<crate::audit::Pending> {
    use core::fmt::Write;
    if number != 438 {
        return None;
    }
    let (pid, _) = pid_of(regs.rdi).ok()?;
    let mut fields = String::new();
    let _ = write!(fields, ",\"target\":{},\"fd\":{}", pid, regs.rsi as i32);
    Some(crate::audit::Pending { ev: "pidfd_getfd", fields, post: crate::audit::Post::Nothing })
}
