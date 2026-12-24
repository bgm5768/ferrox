//! 48단계: 이름 공간(UTS, 마운트, IPC)의 기초.
//!
//! 이름 공간은 "모두가 함께 보는 표"를 프로세스 묶음마다 하나씩 갖게 해요.
//!   - UTS: 호스트 이름과 도메인 이름(uname, sethostname, /proc/sys/kernel/hostname)
//!   - 마운트: 마운트 표. 새로 만들 때 지금 표를 베끼고, 그 뒤의 mount·umount는 서로 안 보여요(늘 private).
//!   - IPC: System V 공유 메모리·세마포어·메시지 큐의 표
//! PID, 네트워크, 사용자, cgroup, 시간 이름 공간은 없어요: EINVAL(리눅스가 그 기능 없이 빌드됐을 때와 같아요).
//!
//! 처음 이름 공간은 `None`으로 적어요. 그래서 이름 공간을 안 쓰면 드는 값이 없어요(Arc를 세지도 않아요).
//! 만들기와 들어가기는 root만, 그리고 38단계 정책 밖에서만 돼요. 정책은 진짜 경로로 지키는데, 정책 안의
//! 프로세스가 마운트 표를 바꾸면 같은 파일이 다른 이름으로 보일 수 있기 때문이에요(mount를 막는 까닭과 같아요).
//!
//! 살아 있는 동안: 그 안의 태스크, 또는 열어 둔 /proc/<pid>/ns/* 번호가 하나라도 있으면 살아 있어요.
//! 마지막 하나가 사라지면(Drop) 디스크 마운트 수를 돌려주고, 그 표에만 있던 tmpfs를 지워요.
//!
//! 이 커널에서는 한 프로세스의 스레드들이 지금 폴더(cwd)를 늘 함께 써요. 그래서 스레드가 여럿이면
//! CLONE_NEWNS·CLONE_FS는 EINVAL이에요(한 스레드만 떼어 낼 수 없으니 되는 척하지 않아요).

use crate::anonfd::AnonFile;
use crate::lock::IrqLock;
use crate::procfs::ProcId;
use crate::syscall::{Registers, SysError, SysResult};
use crate::vfs::Mount;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicUsize, AtomicU64, Ordering};

pub const CLONE_VM: u64 = 0x100;
pub const CLONE_FS: u64 = 0x200;
pub const CLONE_FILES: u64 = 0x400;
pub const CLONE_SIGHAND: u64 = 0x800;
pub const CLONE_THREAD: u64 = 0x1_0000;
pub const CLONE_NEWNS: u64 = 0x2_0000;
pub const CLONE_SYSVSEM: u64 = 0x4_0000;
pub const CLONE_NEWUTS: u64 = 0x400_0000;
pub const CLONE_NEWIPC: u64 = 0x800_0000;
/// 없는 이름 공간들: TIME, CGROUP, USER, PID, NET
const CLONE_NEW_MISSING: u64 = 0x80 | 0x200_0000 | 0x1000_0000 | 0x2000_0000 | 0x4000_0000;
/// 있는 이름 공간들
const CLONE_NEW: u64 = CLONE_NEWNS | CLONE_NEWUTS | CLONE_NEWIPC;

/// 한꺼번에 살아 있을 수 있는 이름 공간 수(종류를 합쳐서). 넘으면 ENOSPC(리눅스의 max_*_namespaces와 같은 오류).
const MAX_NS: usize = 1024;
/// 처음 이름 공간들의 번호(리눅스와 같은 값). 새것은 0xF0000100부터.
const INO_IPC: u64 = 0xEFFF_FFFF;
const INO_UTS: u64 = 0xEFFF_FFFE;
const INO_MNT: u64 = 0xF000_0000;
static NEXT_INO: AtomicU64 = AtomicU64::new(0xF000_0100);
/// stat의 장치 번호(리눅스의 nsfs)
const DEV_NSFS: u64 = 4;

static LIVE: AtomicUsize = AtomicUsize::new(0);
/// 처음 것이 아닌 이름 공간을 한 번이라도 만들었나요? 아니면 아무도 태스크를 들여다보지 않아요(부팅 때도 안전해요).
static ANY: AtomicBool = AtomicBool::new(false);

/// 번호 하나를 받고 수를 세요. 버려질 때 수를 돌려줘요.
struct Id(u64);

impl Id {
    fn new() -> Result<Id, SysError> {
        if LIVE.fetch_add(1, Ordering::Relaxed) >= MAX_NS {
            LIVE.fetch_sub(1, Ordering::Relaxed);
            return Err(SysError::NoSpace);
        }
        ANY.store(true, Ordering::SeqCst);
        Ok(Id(NEXT_INO.fetch_add(1, Ordering::Relaxed)))
    }
}

impl Drop for Id {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

pub struct Uts {
    id: Id,
    pub host: IrqLock<[u8; 65]>,
    pub dom: IrqLock<[u8; 65]>,
}

pub struct MountNs {
    id: Id,
    pub table: IrqLock<Vec<Mount>>,
}

impl Drop for MountNs {
    fn drop(&mut self) {
        // 락을 쥔 채로 버려지지 않아요: 태스크는 스케줄러 락 밖(cleanup)에서, 번호는 파일 표 락 밖에서 버려요.
        crate::vfs::release_mounts(core::mem::take(&mut *self.table.lock()));
    }
}

pub struct IpcNs {
    id: Id,
    pub tables: crate::sysvipc::Tables,
}

impl Drop for IpcNs {
    fn drop(&mut self) {
        self.tables.clear();
    }
}

/// 살아 있는 표들(마운트 자리인지 볼 때, 공유 메모리에서 끝난 프로세스를 뺄 때 모두 봐요)
static MOUNT_TABLES: IrqLock<Vec<Weak<MountNs>>> = IrqLock::new(Vec::new());
static IPC_TABLES: IrqLock<Vec<Weak<IpcNs>>> = IrqLock::new(Vec::new());

fn live<T>(list: &IrqLock<Vec<Weak<T>>>) -> Vec<Arc<T>> {
    if !ANY.load(Ordering::Acquire) {
        return Vec::new();
    }
    list.lock().iter().filter_map(|w| w.upgrade()).collect()
}

fn register<T>(list: &IrqLock<Vec<Weak<T>>>, ns: &Arc<T>) {
    let mut l = list.lock();
    l.retain(|w| w.strong_count() > 0);
    l.push(Arc::downgrade(ns));
}

/// 처음 것이 아닌, 살아 있는 마운트 표들
pub fn mount_tables() -> Vec<Arc<MountNs>> {
    live(&MOUNT_TABLES)
}

pub fn ipc_namespaces() -> Vec<Arc<IpcNs>> {
    live(&IPC_TABLES)
}

// ---- 태스크가 들고 다니는 것 -------------------------------------------------------------------

/// 새 아이에게 줄, 미리 만들어 둔 이름 공간. 표를 베끼는 일은 스케줄러 락 안에서 할 수 없어서(디스크 락이 더
/// 낮아요) fork 전에 만들어(clone_flags) 부모에 두고, 아이를 만들 때(스케줄러 락 안) Arc만 건네요.
struct Prepared {
    uts: Option<Arc<Uts>>,
    mnt: Option<Arc<MountNs>>,
    ipc: Option<Arc<IpcNs>>,
}

/// 태스크마다 들고 다니는 상태(compat.rs의 TaskExt). None = 처음 이름 공간. 자기 자신만 바꿔요.
pub struct State {
    uts: Option<Arc<Uts>>,
    mnt: Option<Arc<MountNs>>,
    ipc: Option<Arc<IpcNs>>,
    /// clone_flags가 만들어 두고, 아이를 만들 때 꺼내 가요.
    prepared: IrqLock<Option<Box<Prepared>>>,
    /// with_clone 안이에요: 다음 inherited가 prepared를 꺼내 아이에게 줘요.
    armed: AtomicBool,
}

impl State {
    /// (46단계) 같은 마운트 표인지 견줄 때 쓰는 값(처음 표면 0)
    pub fn mnt_key(&self) -> usize {
        self.mnt.as_ref().map_or(0, |m| Arc::as_ptr(m) as *const () as usize)
    }

    pub fn new() -> State {
        State { uts: None, mnt: None, ipc: None, prepared: IrqLock::new(None), armed: AtomicBool::new(false) }
    }

    /// fork·clone한 아이가 물려받는 것: 부모의 이름 공간, clone(CLONE_NEW*)이면 미리 만든 새것
    pub fn inherited(&self, _thread: bool) -> State {
        let mut s = State::new();
        s.uts = self.uts.clone();
        s.mnt = self.mnt.clone();
        s.ipc = self.ipc.clone();
        if self.armed.load(Ordering::Relaxed) {
            s.take(self.prepared.lock().take());
        }
        s
    }

    fn take(&mut self, p: Option<Box<Prepared>>) {
        let Some(p) = p else { return };
        // 여기서 버리는 옛 Arc는 부모도 쥐고 있어서 마지막이 아니에요(스케줄러 락 안이라 마지막이면 안 돼요).
        self.uts = p.uts.or_else(|| self.uts.take());
        self.mnt = p.mnt.or_else(|| self.mnt.take());
        self.ipc = p.ipc.or_else(|| self.ipc.take());
    }

    /// 새 프로그램으로 바뀔 때: 이름 공간은 그대로예요.
    pub fn on_exec(&mut self) {}
}

/// 지금 태스크의 표를 락 없이 봐요(자기만 바꾸니까요). 처음 것이면 None.
///
/// 돌려주는 참조가 'static인 까닭: 지금 태스크가 Arc를 쥐고 있고, 그 Arc는 지금 태스크가 unshare·setns를
/// 불러야만 바뀌어요. 한 시스템 호출이 이 참조를 쓰는 동안에는 그럴 수 없어요. 저장해 두고 쓰면 안 돼요.
fn current_ref<T>(pick: impl FnOnce(&State) -> &Option<Arc<T>>) -> Option<&'static T> {
    if !ANY.load(Ordering::Relaxed) {
        return None;
    }
    let p = crate::scheduler::with_ns(|s| pick(s).as_ref().map(Arc::as_ptr))?;
    Some(unsafe { &*p })
}

pub fn current_mounts() -> Option<&'static MountNs> {
    current_ref(|s| &s.mnt)
}

pub fn current_ipc() -> Option<&'static IpcNs> {
    current_ref(|s| &s.ipc)
}

pub fn current_uts() -> Option<&'static Uts> {
    current_ref(|s| &s.uts)
}

/// 이 프로세스(또는 스레드)의 마운트 표. Ok(None)은 처음 것.
pub fn mounts_of(pid: u64) -> Result<Option<Arc<MountNs>>, SysError> {
    let mut found = None;
    crate::scheduler::with_each(|t| {
        if found.is_none() && t.id == pid {
            found = Some(t.x.ns.mnt.clone());
        }
    });
    found.ok_or(SysError::NotFound)
}

// ---- 만들기 ---------------------------------------------------------------------------------

/// 이름 공간을 만들 자격: 없는 종류는 EINVAL, root가 아니면 EPERM, 정책 안이면 EPERM과 감사 기록
fn may_create(flags: u64, op: &str) -> Result<(), SysError> {
    if flags & CLONE_NEW_MISSING != 0 {
        return Err(SysError::Invalid);
    }
    if flags & CLONE_NEW == 0 {
        return Ok(());
    }
    if crate::vfs::cred().euid != 0 {
        return Err(SysError::Perm);
    }
    crate::policy::deny_admin(op)
}

fn make(flags: u64) -> Result<Prepared, SysError> {
    let mut p = Prepared { uts: None, mnt: None, ipc: None };
    if flags & CLONE_NEWUTS != 0 {
        let (h, d) = crate::procfs::uts_names();
        p.uts = Some(Arc::new(Uts { id: Id::new()?, host: IrqLock::new(h), dom: IrqLock::new(d) }));
    }
    if flags & CLONE_NEWIPC != 0 {
        let ns = Arc::new(IpcNs { id: Id::new()?, tables: crate::sysvipc::Tables::new() });
        register(&IPC_TABLES, &ns);
        p.ipc = Some(ns);
    }
    if flags & CLONE_NEWNS != 0 {
        let id = Id::new()?;
        let ns = Arc::new(MountNs { id, table: IrqLock::new(crate::vfs::copy_mounts()) });
        register(&MOUNT_TABLES, &ns);
        p.mnt = Some(ns);
    }
    Ok(p)
}

fn threads() -> usize {
    let me = crate::scheduler::current_tgid();
    let mut n = 0;
    crate::scheduler::with_each(|t| {
        if t.tgid == me && t.state != crate::task::State::Finished {
            n += 1;
        }
    });
    n
}

/// clone·clone3이 아이를 만들기 전에 불러요: 깃발을 살피고 새 이름 공간을 미리 만들어 둬요.
/// (clone은 아래 8비트가 끝 시그널이라 빼고 불러요.) 그다음 아이를 만들 때(inherited) 꺼내 가요.
/// 아이를 못 만들었으면 만들어 둔 것이 부모에 남아 있다가 clone_done이 치워요.
fn clone_flags(flags: u64) -> Result<(), SysError> {
    if flags & (CLONE_NEW | CLONE_NEW_MISSING) == 0 {
        return Ok(());
    }
    // 리눅스 규칙: 마운트 이름 공간은 fs(cwd)를, IPC 이름 공간은 SysV 세마포어 되돌리기를 함께 쓸 수 없어요.
    // 스레드는 cwd를 늘 함께 써서(위 설명) 마운트 이름 공간을 따로 가질 수 없어요.
    if flags & CLONE_NEWNS != 0 && flags & (CLONE_FS | CLONE_THREAD) != 0 {
        return Err(SysError::Invalid);
    }
    if flags & CLONE_NEWIPC != 0 && flags & CLONE_SYSVSEM != 0 {
        return Err(SysError::Invalid);
    }
    may_create(flags, "clone(namespace)")?;
    let p = Box::new(make(flags)?);
    let old = crate::scheduler::with_ns(|s| s.prepared.lock().replace(p));
    drop(old);
    Ok(())
}

/// 남은 것을 부모에게서 치워요. 아이가 안 만들어졌으면 이때 이름 공간도 사라져요.
fn clone_done() {
    if ANY.load(Ordering::Relaxed) {
        let old = crate::scheduler::with_ns(|s| s.prepared.lock().take());
        drop(old);
    }
}

/// clone·clone3 한 번: 깃발 검사, 새 이름 공간 만들기, f(아이 만들기), 뒷정리. f 안에서 따로 부를 것이 없어요.
pub fn with_clone(flags: u64, f: impl FnOnce() -> SysResult) -> SysResult {
    clone_flags(flags)?;
    if flags & CLONE_NEW == 0 {
        return f();
    }
    crate::scheduler::with_ns(|s| s.armed.store(true, Ordering::Relaxed));
    let r = f();
    crate::scheduler::with_ns(|s| s.armed.store(false, Ordering::Relaxed));
    clone_done();
    r
}

fn unshare(flags: u64) -> SysResult {
    const KNOWN: u64 = CLONE_THREAD | CLONE_FS | CLONE_SIGHAND | CLONE_VM | CLONE_FILES | CLONE_SYSVSEM | CLONE_NEW | CLONE_NEW_MISSING;
    if flags & !KNOWN != 0 {
        return Err(SysError::Invalid);
    }
    let many = threads() > 1;
    // 스레드 묶음, 시그널 처리, 주소 공간은 혼자일 때만(이미 따로예요). cwd는 스레드끼리 늘 함께 써요.
    if many && flags & (CLONE_THREAD | CLONE_SIGHAND | CLONE_VM | CLONE_FS | CLONE_NEWNS) != 0 {
        return Err(SysError::Invalid);
    }
    may_create(flags, "unshare")?;
    let p = make(flags)?;
    if flags & CLONE_FILES != 0 {
        crate::scheduler::unshare_files();
    }
    install(p);
    Ok(0)
}

/// 새 이름 공간으로 갈아타요. 옛것은 스케줄러 락 밖에서 놓아요(마지막이면 표를 치워요).
fn install(p: Prepared) {
    let old = crate::scheduler::with_current(|t| {
        let s = &mut t.x.ns;
        let mut old = Prepared { uts: None, mnt: None, ipc: None };
        if p.uts.is_some() {
            old.uts = core::mem::replace(&mut s.uts, p.uts);
        }
        if p.mnt.is_some() {
            old.mnt = core::mem::replace(&mut s.mnt, p.mnt);
        }
        if p.ipc.is_some() {
            old.ipc = core::mem::replace(&mut s.ipc, p.ipc);
        }
        old
    });
    drop(old);
}

// ---- /proc/<pid>/ns와 setns -------------------------------------------------------------------

/// 이름 공간 하나를 가리켜요. None이면 처음 것.
#[derive(Clone)]
enum Ref {
    Uts(Option<Arc<Uts>>),
    Mnt(Option<Arc<MountNs>>),
    Ipc(Option<Arc<IpcNs>>),
}

impl Ref {
    fn ino(&self) -> u64 {
        match self {
            Ref::Uts(n) => n.as_ref().map_or(INO_UTS, |n| n.id.0),
            Ref::Mnt(n) => n.as_ref().map_or(INO_MNT, |n| n.id.0),
            Ref::Ipc(n) => n.as_ref().map_or(INO_IPC, |n| n.id.0),
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Ref::Uts(_) => "uts",
            Ref::Mnt(_) => "mnt",
            Ref::Ipc(_) => "ipc",
        }
    }

    fn flag(&self) -> u64 {
        match self {
            Ref::Uts(_) => CLONE_NEWUTS,
            Ref::Mnt(_) => CLONE_NEWNS,
            Ref::Ipc(_) => CLONE_NEWIPC,
        }
    }

    fn text(&self) -> String {
        alloc::format!("{}:[{}]", self.name(), self.ino())
    }
}

/// /proc/<pid>/ns/ 아래의 이름과 종류 번호(procfs가 물어봐요)
pub const NAMES: &[&str] = &["ipc", "mnt", "uts"];

/// 이 태스크의 which번째(NAMES) 이름 공간. 리눅스처럼 그 프로세스를 들여다볼 수 있어야(ptrace) 보여요.
fn of_task(pid: u64, which: u32) -> Result<Ref, SysError> {
    let me = crate::vfs::cred();
    let mut found = Err(SysError::NotFound);
    crate::scheduler::with_each(|t| {
        if t.id != pid || !matches!(found, Err(SysError::NotFound)) {
            return;
        }
        let own = t.tgid == crate::scheduler::current_tgid();
        found = if !own && !crate::ptrace::may_access(&me, t) {
            Err(SysError::Access)
        } else {
            let s = &t.x.ns;
            Ok(match which {
                0 => Ref::Ipc(s.ipc.clone()),
                1 => Ref::Mnt(s.mnt.clone()),
                _ => Ref::Uts(s.uts.clone()),
            })
        };
    });
    found
}

/// 링크 글자: uts:[4026531838]
pub fn link_text(pid: u64, which: u32) -> Result<String, SysError> {
    Ok(of_task(pid, which)?.text())
}

/// stat -L이 보는 것: 이름 공간마다 다른 (장치, 아이노드)
pub fn identity(pid: u64, which: u32) -> Result<(u64, u64), SysError> {
    Ok((DEV_NSFS, of_task(pid, which)?.ino()))
}

/// 열어 둔 이름 공간. 이 번호가 열려 있는 동안 그 이름 공간은 살아 있어요.
pub struct NsFile {
    ns: Ref,
}

impl AnonFile for NsFile {
    fn kind(&self) -> &'static str {
        self.ns.name()
    }
    fn as_any(&self) -> &dyn core::any::Any {
        self
    }
    fn wait_id(&self) -> u64 {
        self.ns.ino()
    }
    fn try_read(&self, _buf: &mut [u8]) -> Result<Option<usize>, SysError> {
        Err(SysError::Invalid)
    }
    fn poll_state(&self) -> (bool, bool) {
        (true, true)
    }
    fn link_text(&self) -> Option<String> {
        Some(self.ns.text())
    }
    fn stat_id(&self) -> Option<(u64, u64)> {
        Some((DEV_NSFS, self.ns.ino()))
    }
}

/// /proc/<pid>/ns/<이름>을 열어요(sys_openat이 링크를 따라가지 않고 여기로 와요).
pub fn open_link(id: ProcId, flags: u64) -> Option<SysResult> {
    let (pid, which) = crate::procfs::ns_link(id)?;
    const O_NOFOLLOW: u64 = 0x2_0000;
    const O_ACCMODE: u64 = 3;
    Some((|| {
        if flags & O_NOFOLLOW != 0 {
            return Err(SysError::Loop);
        }
        crate::policy::check_canon(&alloc::format!("/proc/{}/ns", pid), crate::policy::Access::Read)?;
        if flags & O_ACCMODE != 0 {
            return Err(SysError::Perm);
        }
        let ns = of_task(pid, which)?;
        crate::linuxext::new_fd(crate::task::Handle::Anon(Arc::new(NsFile { ns })), flags & 0x8_0000, None)
    })())
}

fn setns(fd: u64, kind: u64) -> SysResult {
    let open = crate::syscall::file(fd)?;
    let crate::task::Handle::Anon(a) = &open.handle else { return Err(SysError::Invalid) };
    let ns = a.as_any().downcast_ref::<NsFile>().ok_or(SysError::Invalid)?.ns.clone();
    if kind != 0 && kind != ns.flag() {
        return Err(SysError::Invalid);
    }
    // (43단계) chroot 안에서는 다른 마운트 표로 못 가요. 새 표의 진짜 루트로 나가게 돼요.
    let cred = crate::vfs::cred();
    if cred.euid != 0 || (cred.root.is_some() && matches!(ns, Ref::Mnt(_))) {
        return Err(SysError::Perm);
    }
    crate::policy::deny_admin("setns")?;
    if matches!(ns, Ref::Mnt(_)) && threads() > 1 {
        return Err(SysError::Invalid);
    }
    let old = crate::scheduler::with_current(|t| {
        let s = &mut t.x.ns;
        match ns {
            Ref::Uts(n) => Ref::Uts(core::mem::replace(&mut s.uts, n)),
            Ref::Ipc(n) => Ref::Ipc(core::mem::replace(&mut s.ipc, n)),
            Ref::Mnt(n) => {
                // 리눅스처럼 새 표의 뿌리에서 시작해요(옛 표의 폴더 이름은 여기서 뜻이 없어요).
                t.cwd = String::from("/");
                Ref::Mnt(core::mem::replace(&mut s.mnt, n))
            }
        }
    });
    drop(old);
    Ok(0)
}

/// 우리 번호면 Some(결과), 아니면 None
pub fn call(number: u64, regs: &mut Registers) -> Option<SysResult> {
    match number {
        272 => Some(unshare(regs.rdi)),
        308 => Some(setns(regs.rdi, regs.rsi & 0xffff_ffff)),
        _ => None,
    }
}

fn flag_names(flags: u64) -> String {
    let mut s = String::new();
    for (bit, name) in [
        (CLONE_NEWNS, "mnt"), (CLONE_NEWUTS, "uts"), (CLONE_NEWIPC, "ipc"), (0x1000_0000, "user"), (0x2000_0000, "pid"),
        (0x4000_0000, "net"), (0x200_0000, "cgroup"), (0x80, "time"),
    ] {
        if flags & bit != 0 {
            if !s.is_empty() {
                s.push(',');
            }
            s.push_str(name);
        }
    }
    s
}

/// 이름 공간을 만들거나 들어가는 일은 커널 기록에 남겨요.
pub fn audit_before(number: u64, regs: &Registers) -> Option<crate::audit::Pending> {
    let mut f = String::new();
    let ev = match number {
        272 if regs.rdi & (CLONE_NEW | CLONE_NEW_MISSING) != 0 => {
            crate::audit::field(&mut f, "ns", &flag_names(regs.rdi));
            "unshare"
        }
        56 if regs.rdi & (CLONE_NEW | CLONE_NEW_MISSING & !0xff) != 0 => {
            crate::audit::field(&mut f, "ns", &flag_names(regs.rdi & !0xff));
            "clone-ns"
        }
        435 => {
            let flags = crate::linux::read_u64(regs.rdi).ok()?;
            if flags & (CLONE_NEW | CLONE_NEW_MISSING) == 0 {
                return None;
            }
            crate::audit::field(&mut f, "ns", &flag_names(flags));
            "clone-ns"
        }
        308 => {
            let open = crate::syscall::file(regs.rdi).ok()?;
            let crate::task::Handle::Anon(a) = &open.handle else { return None };
            crate::audit::field(&mut f, "ns", &a.link_text()?);
            "setns"
        }
        _ => return None,
    };
    Some(crate::audit::Pending { ev, fields: f, post: crate::audit::Post::Nothing })
}
