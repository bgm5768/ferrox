//! (19단계) 리눅스 시스템 호출 중 파일 시스템과 사용자(권한) 쪽.
//!
//! 18단계까지는 "모든 파일이 root 것, 권한 0755, 시각은 부팅 때"였어요. 이제 vfs가 진짜 주인, 권한, 시각,
//! 심볼릭 링크와 하드 링크, 이름 있는 파이프를 알아서, 여기서 리눅스 규칙대로 그대로 보여 줘요.
//! busybox의 ls -l, stat, chmod, chown, ln, find, cp -a, touch, du, df 같은 명령이 이것들로 돌아요.

use crate::linux::{c_string, write_user};
use crate::scheduler;
use crate::syscall::{self, SysError};
use crate::task::{Handle, OpenFile};
use crate::vfs::{self, Cred, FileId, Meta, Time, S_IFCHR, S_IFDIR, S_IFIFO, S_IFMT, S_IFREG, S_IFSOCK};
use crate::fs;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use alloc::collections::BTreeMap;
use core::sync::atomic::Ordering;

type SysResult = Result<u64, SysError>;

pub const AT_FDCWD: i64 = -100;
pub const AT_SYMLINK_NOFOLLOW: u64 = 0x100;
pub const AT_REMOVEDIR: u64 = 0x200;
pub const AT_SYMLINK_FOLLOW: u64 = 0x400;
pub const AT_EMPTY_PATH: u64 = 0x1000;
pub const AT_EACCESS: u64 = 0x200;

pub const O_WRONLY: u64 = 1;
pub const O_RDWR: u64 = 2;
pub const O_ACCMODE: u64 = 3;
pub const O_CREAT: u64 = 0x40;
pub const O_EXCL: u64 = 0x80;
pub const O_NOCTTY: u64 = 0x100;
pub const O_TRUNC: u64 = 0x200;
pub const O_APPEND: u64 = 0x400;
pub const O_NONBLOCK: u64 = 0x800;
pub const O_DIRECTORY: u64 = 0x1_0000;
pub const O_NOFOLLOW: u64 = 0x2_0000;
pub const O_CLOEXEC: u64 = 0x8_0000;
pub const O_PATH: u64 = 0x20_0000;

// ---------------------------------------------------------------------------
// 경로
// ---------------------------------------------------------------------------

/// 경로 인자를 절대 경로로 풀어요. dirfd가 AT_FDCWD면 지금 디렉터리 기준, 열린 디렉터리면 그 디렉터리 기준.
pub fn path_at(dirfd: i64, ptr: u64) -> Result<String, SysError> {
    let raw = c_string(ptr, 4096)?;
    if raw.is_empty() {
        return Err(SysError::NotFound);
    }
    path_from(dirfd, core::str::from_utf8(&raw).map_err(|_| SysError::NotFound)?)
}

/// path_at의 몸통(경로 글을 이미 가져왔을 때: AF_UNIX 주소처럼)
pub fn path_from(dirfd: i64, path: &str) -> Result<String, SysError> {
    let base = base_dir(dirfd, path)?;
    let mut full = physical(&base, path);
    // 끝의 /는 "디렉터리여야 해요"라는 뜻이라 남겨 둬요(vfs::walk가 봐요).
    // (21단계) 끝이 "."이나 ".."이어도 디렉터리예요. "~/.ssh/."처럼 링크 뒤의 "."은 링크가 아니라 그 폴더예요.
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    if path.len() > 1 && (path.ends_with('/') || last == "." || last == "..") && !full.ends_with('/') {
        full.push('/');
    }
    Ok(full)
}

/// (21단계) 경로를 합쳐요. ".."은 글자로만 지우지 않고, 그 앞부분의 심볼릭 링크를 먼저 풀어요(리눅스처럼).
/// 예: ~/.ssh가 /disk/ssh/user를 가리키면 ~/.ssh/..은 /disk/ssh예요(그냥 지우면 ~가 돼요).
pub(crate) fn physical(base: &str, path: &str) -> String {
    let joined = if path.starts_with('/') { String::from(path) } else { alloc::format!("{}/{}", base, path) };
    let comps: alloc::vec::Vec<&str> = joined.split('/').collect();
    let Some(i) = comps.iter().rposition(|c| *c == "..") else {
        return fs::resolve(base, path);
    };
    let head = comps[..i].join("/");
    let rest = comps[i + 1..].join("/");
    match vfs::canonical(if head.is_empty() { "/" } else { &head }) {
        Ok(real) => {
            let parent = match real.rfind('/') {
                Some(0) | None => String::from("/"),
                Some(k) => String::from(&real[..k]),
            };
            fs::resolve(&parent, &rest)
        }
        Err(_) => fs::resolve(base, path),
    }
}

/// (43단계) 열린 디렉터리는 진짜 경로를 기억해요. chroot한 프로세스에게는 그 루트 안 경로로 바꿔 주고,
/// 루트 밖의 디렉터리(chroot 전에 연 번호, 밖에서 받은 번호)로는 풀지 않아요(EACCES). 리눅스는 이런 번호로
/// 루트 밖에 닿을 수 있지만(고전적인 chroot 탈출) Ferrox는 막아요.
pub(crate) fn base_dir(dirfd: i64, path: &str) -> Result<String, SysError> {
    if path.starts_with('/') || dirfd == AT_FDCWD {
        return Ok(vfs::cwd());
    }
    let f = syscall::file(dirfd as u64)?;
    match &f.handle {
        Handle::Dir { path, .. } => vfs::view_path(path).ok_or(SysError::Access),
        _ => Err(SysError::NotDir),
    }
}

/// (43단계 점검) 감사 기록용: base_dir가 막은(루트 밖 디렉터리 번호) 경로를 "(unreachable)/진짜/경로"로 적어요.
pub fn outside_path(dirfd: i64, ptr: u64) -> Option<String> {
    let raw = c_string(ptr, 4096).ok()?;
    let f = syscall::file(dirfd as u64).ok()?;
    match &f.handle {
        Handle::Dir { path, .. } => Some(alloc::format!("(unreachable){}/{}", path.trim_end_matches('/'), String::from_utf8_lossy(&raw))),
        _ => None,
    }
}

/// 열린 파일이 기억할 진짜 경로. (43단계 점검) chroot 안에서 열었으면 심볼릭 링크를 먼저 풀어요. 루트 안의 절대 경로
/// 링크는 진짜 루트에서 풀면 다른 파일이라서, 나중에 밖에서 이 경로를 다시 쓰면(fexecve, inotify) 엉뚱한 파일이 돼요.
fn remembered(path: &str) -> String {
    let c = vfs::cred();
    if c.root.is_none() {
        return String::from(path);
    }
    vfs::real_path_as(&vfs::canonical(path).unwrap_or_else(|_| String::from(path)), &c)
}

/// 경로가 비어 있고 AT_EMPTY_PATH면 dirfd 자체를 가리켜요(fstatat(fd, "", ..)).
pub(crate) fn empty_path(ptr: u64, flags: u64) -> bool {
    flags & AT_EMPTY_PATH != 0 && (ptr == 0 || c_string(ptr, 1).map(|s| s.is_empty()).unwrap_or(false))
}

/// 열린 번호가 가리키는 파일(디렉터리 포함)
pub(crate) fn fd_id(fd: i64) -> Result<FileId, SysError> {
    if fd == AT_FDCWD {
        return Ok(vfs::walk(&vfs::cwd(), true)?.id);
    }
    match syscall::handle(fd as u64)? {
        Handle::File { file, .. } | Handle::Dir { file, .. } => Ok(file),
        Handle::Keyboard | Handle::Console => Ok(FileId::Dev(vfs::DEV_TTY1)),
        Handle::Null => Ok(FileId::Dev(vfs::DEV_NULL)),
        Handle::PtySlave(t) => Ok(FileId::Dev(vfs::DEV_PTS_BASE + t.index as u16)),
        Handle::PtyMaster(_) => Ok(FileId::Dev(vfs::DEV_PTMX)),
        _ => Err(SysError::BadFd),
    }
}

// ---------------------------------------------------------------------------
// stat
// ---------------------------------------------------------------------------

/// struct stat (x86_64, 144바이트)
fn stat_bytes(m: &Meta) -> [u8; 144] {
    let mut b = [0u8; 144];
    b[0..8].copy_from_slice(&m.dev.to_le_bytes());
    b[8..16].copy_from_slice(&m.ino.to_le_bytes());
    b[16..24].copy_from_slice(&(m.nlink as u64).to_le_bytes());
    b[24..28].copy_from_slice(&m.mode.to_le_bytes());
    b[28..32].copy_from_slice(&m.uid.to_le_bytes());
    b[32..36].copy_from_slice(&m.gid.to_le_bytes());
    b[40..48].copy_from_slice(&m.rdev.to_le_bytes());
    b[48..56].copy_from_slice(&m.size.to_le_bytes());
    b[56..64].copy_from_slice(&(m.blksize.max(512) as u64).to_le_bytes());
    b[64..72].copy_from_slice(&m.blocks.to_le_bytes());
    for (at, t) in [(72, m.atime), (88, m.mtime), (104, m.ctime)] {
        b[at..at + 8].copy_from_slice(&t.sec.to_le_bytes());
        b[at + 8..at + 16].copy_from_slice(&(t.nsec as u64).to_le_bytes());
    }
    b
}

fn simple_meta(mode: u32, ino: u64, dev: u64, rdev: u64, uid: u32, gid: u32) -> Meta {
    let t = crate::procfs::boot_time();
    Meta { mode, uid, gid, nlink: 1, size: 0, atime: t, mtime: t, ctime: t, rdev, blocks: 0, blksize: 4096, ino, dev }
}

/// 열린 번호의 stat
pub fn handle_meta(h: &Handle) -> Result<Meta, SysError> {
    match h {
        Handle::File { file, .. } | Handle::Dir { file, .. } => vfs::meta(*file),
        Handle::Keyboard | Handle::Console => vfs::meta(FileId::Dev(vfs::DEV_TTY1)),
        Handle::Null => vfs::meta(FileId::Dev(vfs::DEV_NULL)),
        // (20단계) 하인 쪽은 /dev/pts/N과 같은 stat(ttyname이 둘을 견줘요). 주인 쪽은 /dev/ptmx.
        Handle::PtySlave(t) => vfs::meta(FileId::Dev(vfs::DEV_PTS_BASE + t.index as u16)).or_else(|_| Ok(simple_meta(S_IFCHR | 0o620, 3 + t.index as u64, vfs::DEV_DEV + 1, 0x8800 + t.index as u64, 0, 5))),
        Handle::PtyMaster(_) => vfs::meta(FileId::Dev(vfs::DEV_PTMX)),
        Handle::PipeRead(p) | Handle::PipeWrite(p) | Handle::PipeBoth(p) => Ok(simple_meta(S_IFIFO | 0o600, p.id, 9, 0, 0, 0)),
        Handle::Udp { .. } | Handle::Tcp { .. } => Ok(simple_meta(S_IFSOCK | 0o777, 1, 8, 0, 0, 0)),
        Handle::Socket(s) => Ok(simple_meta(S_IFSOCK | 0o777, Arc::as_ptr(s) as u64 & 0xffff_ffff, 8, 0, 0, 0)),
        Handle::Epoll(_) => Ok(simple_meta(0o600, 1, 10, 0, 0, 0)),
        Handle::EventFd(e) => Ok(simple_meta(0o600, e.id, 10, 0, 0, 0)),
        Handle::Anon(a) => Ok(match a.stat_id() {
            Some((dev, ino)) => simple_meta(0o100444, ino, dev, 0, 0, 0), // (48단계) 이름 공간
            None => simple_meta(0o600, a.wait_id(), 10, 0, 0, 0),
        }),
    }
}

/// 경로의 stat. (42단계) /dev/stdin이나 /dev/fd/62가 파이프·소켓이면 그 열린 번호의 stat이에요.
fn meta_at(path: &str, follow: bool, c: &vfs::Cred) -> Result<Meta, SysError> {
    match vfs::walk_as(path, follow, c) {
        Ok(w) => vfs::meta(w.id),
        Err(SysError::NotFound) if follow => {
            let (pid, fd) = vfs::magic_fd(path).ok_or(SysError::NotFound)?;
            may_borrow(pid)?;
            handle_meta(&borrow_fd(pid, fd).ok_or(SysError::NotFound)?.handle)
        }
        Err(e) => Err(e),
    }
}

pub fn sys_stat(path: u64, out: u64, follow: bool) -> SysResult {
    let p = path_at(AT_FDCWD, path)?;
    write_user(out, &stat_bytes(&meta_at(&p, follow, &vfs::cred())?))?;
    Ok(0)
}

pub fn sys_fstat(fd: u64, out: u64) -> SysResult {
    let h = syscall::handle(fd)?;
    write_user(out, &stat_bytes(&handle_meta(&h)?))?;
    Ok(0)
}

pub fn sys_newfstatat(dirfd: i64, ptr: u64, out: u64, flags: u64) -> SysResult {
    if empty_path(ptr, flags) {
        if dirfd == AT_FDCWD {
            write_user(out, &stat_bytes(&vfs::meta(fd_id(dirfd)?)?))?;
            return Ok(0);
        }
        return sys_fstat(dirfd as u64, out);
    }
    let p = path_at(dirfd, ptr)?;
    write_user(out, &stat_bytes(&meta_at(&p, flags & AT_SYMLINK_NOFOLLOW == 0, &vfs::cred())?))?;
    Ok(0)
}

/// statx: 새 프로그램(coreutils 9 등)이 써요. busybox와 musl은 ENOSYS면 fstatat으로 바꿔 불러요.
pub fn sys_statx(dirfd: i64, ptr: u64, flags: u64, _mask: u64, out: u64) -> SysResult {
    let m = if empty_path(ptr, flags) {
        if dirfd == AT_FDCWD { vfs::meta(fd_id(dirfd)?)? } else { handle_meta(&syscall::handle(dirfd as u64)?)? }
    } else {
        let p = path_at(dirfd, ptr)?;
        meta_at(&p, flags & AT_SYMLINK_NOFOLLOW == 0, &vfs::cred())?
    };
    let mut b = [0u8; 256];
    b[0..4].copy_from_slice(&0x7ffu32.to_le_bytes()); // STATX_BASIC_STATS
    b[4..8].copy_from_slice(&m.blksize.max(512).to_le_bytes());
    b[16..20].copy_from_slice(&m.nlink.to_le_bytes());
    b[20..24].copy_from_slice(&m.uid.to_le_bytes());
    b[24..28].copy_from_slice(&m.gid.to_le_bytes());
    b[28..30].copy_from_slice(&(m.mode as u16).to_le_bytes());
    b[32..40].copy_from_slice(&m.ino.to_le_bytes());
    b[40..48].copy_from_slice(&m.size.to_le_bytes());
    b[48..56].copy_from_slice(&m.blocks.to_le_bytes());
    for (at, t) in [(64, m.atime), (80, m.ctime), (96, m.ctime), (112, m.mtime)] {
        b[at..at + 8].copy_from_slice(&t.sec.to_le_bytes());
        b[at + 8..at + 12].copy_from_slice(&t.nsec.to_le_bytes());
    }
    b[128..132].copy_from_slice(&((m.rdev >> 8) as u32).to_le_bytes());
    b[132..136].copy_from_slice(&((m.rdev & 0xff) as u32).to_le_bytes());
    b[136..140].copy_from_slice(&((m.dev >> 8) as u32).to_le_bytes());
    b[140..144].copy_from_slice(&((m.dev & 0xff) as u32).to_le_bytes());
    write_user(out, &b)?;
    Ok(0)
}

fn statfs_bytes(id: FileId) -> Result<[u8; 120], SysError> {
    let (magic, s) = vfs::statfs_id(id)?;
    let bs = s.block_size.max(1);
    let mut b = [0u8; 120];
    let free = s.total_bytes.saturating_sub(s.used_bytes) / bs;
    let fields: [u64; 7] = [
        magic,
        bs,
        s.total_bytes / bs,
        free,
        free,
        s.total_files,
        s.total_files.saturating_sub(s.used_files),
    ];
    for (i, v) in fields.iter().enumerate() {
        b[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
    }
    let fsid = match id { FileId::Disk(s, _) => vfs::disk_devno(s), FileId::Ram(_) => vfs::DEV_RAM, FileId::Proc(_) => vfs::DEV_PROC, FileId::Dev(_) => vfs::DEV_DEV };
    b[56..64].copy_from_slice(&fsid.to_le_bytes());
    b[64..72].copy_from_slice(&255u64.to_le_bytes()); // f_namelen
    b[72..80].copy_from_slice(&bs.to_le_bytes()); // f_frsize
    Ok(b)
}

pub fn sys_statfs(ptr: u64, out: u64) -> SysResult {
    let p = path_at(AT_FDCWD, ptr)?;
    let b = statfs_bytes(vfs::walk(&p, true)?.id)?;
    write_user(out, &b)?;
    Ok(0)
}

pub fn sys_fstatfs(fd: u64, out: u64) -> SysResult {
    let b = statfs_bytes(fd_id(fd as i64).unwrap_or_else(|_| vfs::root_id()))?;
    write_user(out, &b)?;
    Ok(0)
}

// ---------------------------------------------------------------------------
// 열기
// ---------------------------------------------------------------------------

/// 이름 있는 파이프(FIFO): 같은 아이노드를 연 프로세스들이 같은 파이프를 나눠 써요.
static FIFOS: crate::lock::IrqLock<BTreeMap<u64, Arc<crate::pipe::Pipe>>> = crate::lock::IrqLock::new(BTreeMap::new());

pub(crate) fn fifo_key(id: FileId) -> u64 {
    match id {
        FileId::Ram(i) => i as u64,
        FileId::Disk(s, i) => (1 << 40) | ((s as u64) << 32) | i as u64,
        _ => u64::MAX,
    }
}

/// 이름 있는 파이프 열기. 둘째 값은 상대가 이미 연 횟수예요: 한쪽으로만 열면 상대가 올 때까지 기다려야 해요(wait_fifo).
fn open_fifo(id: FileId, readable: bool, writable: bool, nonblock: bool) -> Result<(Handle, u32), SysError> {
    let pipe = {
        let mut t = FIFOS.lock();
        t.retain(|_, p| !(Arc::strong_count(p) == 1 && p.unused()));
        t.entry(fifo_key(id)).or_insert_with(|| Arc::new(crate::pipe::Pipe::new_fifo())).clone()
    };
    Ok(if readable && writable {
        pipe.open_reader();
        let seen = pipe.open_writer();
        (Handle::PipeBoth(pipe), seen)
    } else if writable {
        if nonblock && !pipe.met(true, pipe.read_opens()) {
            return Err(SysError::NxIo); // 읽을 쪽이 없어요.
        }
        let seen = pipe.open_writer();
        (Handle::PipeWrite(pipe), seen)
    } else {
        let seen = pipe.open_reader();
        (Handle::PipeRead(pipe), seen)
    })
}

/// 한쪽으로만 연 FIFO는 상대가 열 때까지 open에서 기다려요. 자는 동안 kill되어도 파이프가 닫히게 번호를 먼저 받아 두고 기다려요.
fn wait_fifo(fd: u64, seen: u32) -> SysResult {
    loop {
        let seq = scheduler::poll_seq();
        let (met, id) = match syscall::handle(fd)? {
            Handle::PipeRead(p) => (p.met(false, seen), p.id),
            Handle::PipeWrite(p) => (p.met(true, seen), p.id),
            _ => return Ok(fd),
        };
        if met {
            return Ok(fd);
        }
        if scheduler::signal_pending() {
            let _ = syscall::sys_close(fd);
            return Err(SysError::Interrupted);
        }
        scheduler::wait_for_pipe(id, seq);
    }
}

/// (46단계) 아이노드의 마지막 이름이 사라졌어요. 번호는 다시 쓰이니까, 그 번호로 찾던 파이프와 소켓을 장부에서 빼요.
/// 이미 열어 둔 쪽은 그대로 쓰고, 같은 번호로 새로 생긴 FIFO·소켓은 자기 것을 새로 받아요.
pub(crate) fn name_gone(id: FileId) {
    let key = fifo_key(id);
    let pipe = FIFOS.lock().remove(&key);
    drop(pipe);
    crate::unix::name_gone(key);
}

/// 다른(또는 이) 프로세스의 열린 파일 하나를 빌려 와요(/proc/<pid>/fd/<n>을 열 때).
fn borrow_fd(pid: u64, fd: usize) -> Option<crate::task::Fd> {
    let mut found = None;
    scheduler::with_each(|t| {
        if found.is_none() && t.id == pid {
            found = t.files.lock().fds.get(fd).cloned().flatten();
        }
    });
    found
}

/// (38단계) /proc/<pid>/fd/<n>을 열어 그 프로세스의 열린 파일을 가져가도 되나요?
/// 리눅스처럼 같은 사용자거나 root여야 해요(전에는 아무나 됐어요). 정책 안이면 같은 세션 안의 프로세스만.
fn may_borrow(pid: u64) -> Result<(), SysError> {
    let me = vfs::cred();
    let mine = scheduler::current_tgid();
    let mut owner = None;
    scheduler::with_each(|t| {
        if owner.is_none() && t.id == pid {
            owner = Some((t.tgid, t.cred.clone(), t.x.sec.dumpable()));
        }
    });
    let (tgid, owner, dumpable) = owner.ok_or(SysError::NotFound)?;
    if tgid == mine {
        return Ok(());
    }
    // (48단계) 리눅스의 PTRACE_MODE_READ_FSCREDS처럼: 대상의 uid·gid 셋이 모두 나와 같아야 해요(setuid 프로그램은 남이에요).
    // (46단계) 거기에 dumpable까지: 권한을 내려놓은 프로세스에는 그 전에 열어 둔 파일이 남아 있을 수 있어요.
    let same = dumpable && [owner.uid, owner.euid, owner.suid].iter().all(|u| *u == me.euid) && [owner.gid, owner.egid, owner.sgid].iter().all(|g| *g == me.egid);
    if me.euid != 0 && !same {
        return Err(SysError::Access);
    }
    if !crate::policy::in_scope(&me.policy, &owner.policy) {
        crate::policy::check_canon(&alloc::format!("/proc/{}/fd", pid), crate::policy::Access::Read)?;
        return Err(SysError::Access);
    }
    Ok(())
}

/// (42단계) /proc/<pid>/fd/<n> 링크가 보통 파일을 가리키면 그 파일. 다른 것(폴더, 파이프, 장치)이면 None이고,
/// 그때는 링크의 글자(경로)를 따라가요.
/// (43단계) 열린 파일은 진짜 경로를 기억해요. c의 루트 밖에 있는 파일이면 경로로는 닿을 수 없어요(EACCES).
pub(crate) fn fd_link_file(pid: u64, fd: usize, c: &vfs::Cred) -> Result<Option<FileId>, SysError> {
    may_borrow(pid)?;
    let open = borrow_fd(pid, fd).ok_or(SysError::NotFound)?;
    let Handle::File { file, .. } = &open.handle else { return Ok(None) };
    if !open.path.is_empty() && vfs::view_path_as(&open.path, c).is_none() {
        return Err(SysError::Access);
    }
    if open.path_only() || (crate::policy::active() && !still_at(&open.path, *file)) {
        return Ok(None); // 정책은 경로로 검사하니, 경로와 파일이 어긋나면 바로 가지 않아요.
    }
    Ok(Some(*file))
}

/// 그 (진짜) 경로에 아직 그 파일이 있나요?
fn still_at(real: &str, file: FileId) -> bool {
    vfs::view_path(real).is_some_and(|p| !p.starts_with("/proc/") && vfs::walk(&p, true).is_ok_and(|w| w.id == file))
}

pub fn sys_openat(dirfd: i64, ptr: u64, flags: u64, mode: u64) -> SysResult {
    open_abs(path_at(dirfd, ptr)?, flags, mode)
}

/// 절대 경로 path를 열어요. (48단계) openat2는 경로를 조건대로 먼저 다 풀고 이걸 불러요.
pub(crate) fn open_abs(path: String, flags: u64, mode: u64) -> SysResult {
    // /proc/<pid>/fd/<n>과 그리로 가는 링크(/dev/stdin, /dev/fd/62): 그 번호가 가리키는 것을 열어요.
    // (42단계) 보통 파일과 폴더는 리눅스처럼 처음부터 새로 열어요(읽는 자리도 권한도 따로). 파이프, 소켓, 터미널은 그대로 나눠 가져요.
    if let Some((pid, fd)) = (flags & O_NOFOLLOW == 0).then(|| vfs::magic_fd(&path)).flatten() {
        if flags & O_CREAT != 0 && flags & O_EXCL != 0 {
            return Err(SysError::Exists);
        }
        // (38단계) 남의 열린 파일을 가져가는 길이에요. 같은 사용자(또는 root)여야 하고, 정책 안이면 같은 세션이어야 해요.
        may_borrow(pid)?;
        let open = borrow_fd(pid, fd).ok_or(SysError::NotFound)?;
        // (48단계) O_PATH 번호는 내용을 볼 권한을 아직 안 물었어요. 그 경로를 처음부터 다시 열어요.
        if open.path_only() {
            // (43단계 점검) 기억한 것은 진짜 경로라 루트 안 경로로 바꿔서 풀어요. 루트 밖이면 열지 않아요.
            let p = vfs::view_path(&open.path).ok_or(SysError::Access)?;
            drop(open);
            let magic = vfs::walk(&p, false).is_ok_and(|w| matches!(w.id, FileId::Proc(q) if crate::procfs::fd_target(q).is_some()));
            return if magic || p.is_empty() { Err(SysError::Loop) } else { open_abs(p, flags, mode) };
        }
        if let Handle::File { file, .. } | Handle::Dir { file, .. } = &open.handle {
            let file = *file;
            let kind = vfs::meta(file)?.mode & S_IFMT;
            // 정책 안에서는 경로로 검사하니, 열 때의 경로에 아직 그 파일이 있을 때만 새로 열어요.
            // (43단계) 루트 밖에서 받아 온 번호(chroot 전에 연 표준 입력 등)는 새로 열 경로가 없으니 전처럼 나눠 가져요.
            if (kind == S_IFREG || kind == S_IFDIR) && (!crate::policy::active() || still_at(&open.path, file)) {
                if let Some(p) = vfs::view_path(&open.path) {
                    // open을 끝까지 쥐고 있어서, 지운 파일도 여는 동안 사라지지 않아요.
                    return open_file(p, Some(file), flags, mode);
                }
            }
        }
        let fd = syscall::alloc_fd(open)?;
        if flags & O_CLOEXEC != 0 {
            crate::linux::set_cloexec(fd, true);
        }
        return Ok(fd);
    }

    open_file(path, None, flags, mode)
}

/// 경로를 풀고(known이 있으면 이미 찾은 그 파일로) 권한을 보고 새 번호로 열어요.
fn open_file(path: String, known: Option<FileId>, flags: u64, mode: u64) -> SysResult {
    let acc = flags & O_ACCMODE;
    let writable = acc == O_WRONLY || acc == O_RDWR;
    let readable = acc != O_WRONLY;
    // (48단계) /proc/<pid>/ns/*: 링크를 따라가지 않고 그 이름 공간을 열어요.
    if known.is_none() {
        if let Ok(FileId::Proc(p)) = vfs::walk(&path, false).map(|w| w.id) {
            if let Some(r) = crate::ns::open_link(p, flags) {
                return r;
            }
        }
    }
    if flags & O_TRUNC != 0 && writable {
        vfs::copies_first_at(&path, true); // (54단계) `cp 가 나; echo 새것 > 가`: 나의 내용이 먼저 디스크로 가요.
    }
    let slash = path.len() > 1 && path.ends_with('/');
    let follow = flags & O_NOFOLLOW == 0 && !(flags & O_CREAT != 0 && flags & O_EXCL != 0);
    // (38단계) 정책: O_PATH가 아니면 읽기·쓰기를 진짜 경로로 검사해요. 그 경로를 열린 파일에 적어 둬요(mmap 실행 검사).
    let canon = if flags & O_PATH != 0 {
        None
    } else {
        let acc = if writable || flags & (O_TRUNC | O_CREAT) != 0 { crate::policy::Access::Write } else { crate::policy::Access::Read };
        // O_CREAT 없이 못 쓰는(없는) 파일이면 그냥 지나가서 원래 오류(ENOENT)를 받게 해요.
        match crate::policy::check_path_canon(&path, follow, acc) {
            Err(SysError::NotFound) => None,
            r => r?,
        }
    };
    let path = canon.unwrap_or(path);
    let mut created = false;
    let file = match known.map_or_else(|| vfs::walk(&path, follow), |id| Ok(vfs::Walked { id })) {
        Ok(_) if flags & O_CREAT != 0 && flags & O_EXCL != 0 => return Err(SysError::Exists),
        Ok(w) => w.id,
        Err(SysError::NotFound) if flags & O_CREAT != 0 && slash => return Err(SysError::IsDir), // (42단계) touch new/
        Err(SysError::NotFound) if flags & O_CREAT != 0 => {
            created = true;
            match vfs::create(path.trim_end_matches('/'), (mode as u32) & 0o7777) {
                Ok(id) => id,
                // 다른 프로세스가 막 만들었으면 그걸 열어요.
                Err(SysError::Exists) if flags & O_EXCL == 0 => vfs::walk(&path, true)?.id,
                Err(e) => return Err(e),
            }
        }
        Err(e) => return Err(e),
    };
    let m = vfs::meta(file)?;
    if m.is_link() {
        return Err(SysError::Loop); // O_NOFOLLOW인데 링크
    }
    // (42단계) O_PATH일 때도 봐요. coreutils의 cp·mv·ln이 "대상이 폴더인가요?"를 O_PATH|O_DIRECTORY로 물어요.
    if flags & O_DIRECTORY != 0 && !m.is_dir() {
        return Err(SysError::NotDir);
    }
    if flags & O_PATH != 0 {
        // (43단계) 진짜 경로로 기억해요.
        let h = if m.is_dir() { Handle::Dir { file, path: vfs::real_path(&vfs::canonical(&path)?), end: Default::default() } } else { Handle::File { file, writable: false } };
        let open = OpenFile::with_path(h, 0, remembered(&path));
        // (48단계) 권한도 정책도 안 물었으니, 이 번호로는 읽지 못하게 적어 둬요.
        open.flags.store(crate::task::O_PATH, Ordering::Relaxed);
        let fd = syscall::alloc_fd(open)?;
        if flags & O_CLOEXEC != 0 {
            crate::linux::set_cloexec(fd, true);
        }
        return Ok(fd);
    }
    if !created {
        let c = vfs::cred();
        let want = if readable { vfs::R_OK } else { 0 } | if writable || flags & O_TRUNC != 0 { vfs::W_OK } else { 0 };
        if !vfs::permitted(&m, &c, want) {
            return Err(SysError::Access);
        }
    }
    let mut fifo = None;
    let handle = match m.mode & S_IFMT {
        S_IFDIR => {
            if writable {
                return Err(SysError::IsDir);
            }
            // (43단계) 진짜 경로로 기억해요(chroot 안팎에서 같은 디렉터리를 가리키게).
            Handle::Dir { file, path: vfs::real_path(&vfs::canonical(&path).unwrap_or(path.clone())), end: Default::default() }
        }
        S_IFIFO => {
            let nonblock = flags & O_NONBLOCK != 0;
            let (h, seen) = open_fifo(file, readable, writable, nonblock)?;
            if !nonblock {
                fifo = Some(seen);
            }
            h
        }
        // (20단계) 소켓 이름은 open으로 열 수 없어요(connect로 이어요).
        S_IFSOCK => return Err(SysError::NxIo),
        S_IFCHR => match file {
            // (20단계) /dev/tty는 제어 터미널(pty일 수도 있어요). /dev/ptmx는 새 가상 터미널.
            FileId::Dev(vfs::DEV_TTY) => match scheduler::with_current(|t| t.ctty.clone()) {
                Some(t) if !t.hung_up() => {
                    crate::pty::slave_opened(&t);
                    Handle::PtySlave(t)
                }
                Some(_) => return Err(SysError::Io),
                // (53단계) 호스트가 시킨 명령은 제어 터미널이 없어요(리눅스처럼 ENXIO).
                // (46단계) 제어 터미널이 없으면 콘솔 세션만 콘솔이에요. 다른 세션에는 /dev/tty가 없어요(ENXIO, 리눅스와 같아요).
                None if crate::tty::owns_console() && !crate::tty::host_job() => Handle::Console,
                None => return Err(SysError::NxIo),
            },
            FileId::Dev(d) if vfs::dev_is_tty(d) => Handle::Console,
            FileId::Dev(vfs::DEV_PTMX) => Handle::PtyMaster(crate::pty::open_master()?),
            FileId::Dev(d) if d >= vfs::DEV_PTS_BASE => {
                let t = vfs::dev_pty(d).ok_or(SysError::Io)?;
                crate::pty::open_slave(&t)?;
                // 제어 터미널이 없는 세션 대장이 O_NOCTTY 없이 열면, 이게 그 세션의 제어 터미널이 돼요.
                if flags & O_NOCTTY == 0 {
                    crate::tty::maybe_acquire(&t);
                }
                Handle::PtySlave(t)
            }
            FileId::Dev(vfs::DEV_NULL) => Handle::Null,
            _ => Handle::File { file, writable },
        },
        _ => {
            if writable {
                crate::undo::opened(file, &path); // (50단계)
            }
            if writable && flags & O_TRUNC != 0 && m.mode & S_IFMT == S_IFREG {
                vfs::set_size(file, 0)?;
            }
            Handle::File { file: crate::procfs::on_open(file, writable)?, writable }
        }
    };
    let open = OpenFile::with_path(handle, 0, remembered(&path));
    let mut fl = 0u32;
    if !readable {
        fl |= crate::task::O_WRONLY; // (48단계) 쓰기만 물었으니 읽지 못해요.
    }
    if flags & O_APPEND != 0 {
        fl |= O_APPEND as u32;
    }
    if flags & O_NONBLOCK != 0 {
        fl |= O_NONBLOCK as u32;
    }
    fl |= flags as u32 & crate::task::O_SYNC; // (54단계)
    open.flags.store(fl, Ordering::Relaxed);
    let fd = syscall::alloc_fd(open)?;
    if flags & O_CLOEXEC != 0 {
        crate::linux::set_cloexec(fd, true);
    }
    if let Some(seen) = fifo {
        drop(path);
        return wait_fifo(fd, seen);
    }
    Ok(fd)
}

// ---------------------------------------------------------------------------
// 디렉터리
// ---------------------------------------------------------------------------

pub fn sys_getdents64(fd: u64, ptr: u64, len: u64) -> SysResult {
    dents(fd, ptr, len, false)
}

/// (48단계) 옛 getdents: 이름이 한 바이트 앞(18)에서 시작하고 종류는 항목의 마지막 바이트예요.
pub fn sys_getdents(fd: u64, ptr: u64, len: u64) -> SysResult {
    dents(fd, ptr, len & 0xffff_ffff, true)
}

fn dents(fd: u64, ptr: u64, len: u64, old: bool) -> SysResult {
    let open = syscall::file(fd)?;
    let (dir, path, end) = match &open.handle {
        Handle::Dir { file, path, end } => (*file, path.clone(), end),
        _ => return Err(SysError::NotDir),
    };
    if !open.readable() {
        return Err(SysError::BadFd); // (48단계) O_PATH
    }
    let me = vfs::meta(dir)?;
    // (43단계) path는 진짜 경로예요. 루트 안이면 루트 안에서(루트의 ".."은 자기 자신), 밖에서 받은 번호면 진짜 루트에서 찾아요.
    let up = match vfs::view_path(&path) {
        Some(v) => vfs::walk(&fs::resolve(&v, ".."), true),
        None => vfs::walk_real(&fs::resolve(&path, ".."), true),
    };
    let parent = up.ok().and_then(|w| vfs::meta(w.id).ok()).map(|m| m.ino).unwrap_or(me.ino);
    // 자리(d_off)는 "몇 번째"가 아니라 이름마다 안 바뀌는 자리표예요. 몇 번째로 세면 읽으면서 지울 때(find -delete, rm -r)
    // 뒤의 것이 앞으로 밀려서 건너뛰었어요.
    let mut entries: Vec<(u64, u8, String, u64)> = alloc::vec![(me.ino, 4, String::from("."), 1), (parent, 4, String::from(".."), 2)];
    for e in vfs::readdir(dir)? {
        entries.push((e.ino, (e.mode >> 12) as u8, e.name, e.at + 2));
    }
    let start = open.offset.load(Ordering::Relaxed);
    // 처음 읽을 때 있던 마지막 자리까지만 줘요. 안 그러면 읽으면서 이름을 바꾸거나 만드는 프로그램(find -exec mv)이
    // 방금 만든 것을 또 받아서 끝나지 않아요.
    if start == 0 || end.load(Ordering::Relaxed) == 0 {
        end.store(entries.iter().map(|e| e.3).max().unwrap_or(0), Ordering::Relaxed);
    }
    let last = end.load(Ordering::Relaxed);
    let mut out: Vec<u8> = Vec::new();
    let mut next = start;
    let mut more = false;
    for (id, kind, name, pos) in entries.iter().filter(|e| e.3 > start as u64 && e.3 <= last) {
        let reclen = (19 + name.len() + 1 + 7) & !7;
        if out.len() + reclen > len as usize {
            more = true;
            break;
        }
        let at = out.len();
        out.resize(at + reclen, 0);
        out[at..at + 8].copy_from_slice(&id.to_le_bytes());
        out[at + 8..at + 16].copy_from_slice(&pos.to_le_bytes());
        out[at + 16..at + 18].copy_from_slice(&(reclen as u16).to_le_bytes());
        let (kind_at, name_at) = if old { (at + reclen - 1, at + 18) } else { (at + 18, at + 19) };
        out[kind_at] = *kind;
        out[name_at..name_at + name.len()].copy_from_slice(name.as_bytes());
        next = *pos as usize;
    }
    if out.is_empty() && more {
        return Err(SysError::Invalid); // 버퍼가 항목 하나도 못 담아요.
    }
    write_user(ptr, &out)?;
    open.offset.store(next, Ordering::Relaxed);
    vfs::touch_atime(dir);
    Ok(out.len() as u64)
}

pub fn chdir(path: &str) -> SysResult {
    let id = vfs::walk(path, true)?.id;
    let m = vfs::meta(id)?;
    if !m.is_dir() {
        return Err(SysError::NotDir);
    }
    if !vfs::permitted(&m, &vfs::cred(), vfs::X_OK) {
        return Err(SysError::Access);
    }
    // (43단계) 지금 디렉터리도 진짜 경로로 기억해요.
    let canon = vfs::real_path(&vfs::canonical(path)?);
    scheduler::with_group(|t| t.cwd = canon.clone());
    Ok(0)
}

pub fn sys_chdir(ptr: u64) -> SysResult {
    let p = path_at(AT_FDCWD, ptr)?;
    chdir(&p)
}

pub fn sys_fchdir(fd: u64) -> SysResult {
    match syscall::handle(fd)? {
        // (43단계) 루트 밖 디렉터리로는 못 옮겨요(EACCES).
        Handle::Dir { path, .. } => chdir(&vfs::view_path(&path).ok_or(SysError::Access)?),
        _ => Err(SysError::NotDir),
    }
}

/// (43단계) chroot(2): 이 프로세스(스레드 모두)의 루트를 path로 바꿔요. root만, 정책 밖에서만 돼요.
/// - 경로 풀기(vfs::walk_as)가 새 루트에서 시작하고 ".."과 절대 경로 링크도 그 밑에서 멈춰요.
/// - 리눅스와 달리 지금 디렉터리를 새 루트("/")로 옮겨요. 리눅스는 그대로 두어서, 루트 밖에 남은 지금 디렉터리로
///   빠져나갈 수 있어요. 보통 프로그램(busybox chroot, apk)은 어차피 바로 chdir("/")해요.
/// - 열린 디렉터리·지금 디렉터리는 진짜 경로로 기억해요. 루트 밖을 가리키는 번호(chroot 전에 연 것, 밖에서 받은 것)로
///   openat·fchdir하면 EACCES예요(리눅스는 이걸로 빠져나갈 수 있어요).
/// - 정책(38단계) 안에서는 EPERM이에요. 정책의 경로 규칙은 진짜 경로라서, 루트를 바꾸면 규칙을 비켜 갈 수 있어요.
pub fn sys_chroot(ptr: u64) -> SysResult {
    let p = path_at(AT_FDCWD, ptr)?;
    let c = vfs::cred();
    if c.euid != 0 || crate::policy::active() {
        return Err(SysError::Perm);
    }
    let id = vfs::walk(&p, true)?.id;
    let m = vfs::meta(id)?;
    if !m.is_dir() {
        return Err(SysError::NotDir);
    }
    if !vfs::permitted(&m, &c, vfs::X_OK) {
        return Err(SysError::Access);
    }
    let real = vfs::real_path_as(&vfs::canonical(&p)?, &c);
    // (43단계 점검) 진짜 루트에서 chroot("/")는 바꾸는 게 없어요. 표시를 남기지 않아야 그 뒤에도 mount와 정책이 돼요.
    let root = if real == "/" { None } else { Some(alloc::sync::Arc::new(vfs::Chroot::new(id, real.clone()))) };
    scheduler::with_group(|t| {
        t.cred.root = root.clone();
        t.cwd = real.clone(); // 진짜 경로(새 루트의 "/")
    });
    Ok(0)
}

pub fn sys_getcwd(ptr: u64, size: u64) -> SysResult {
    let cwd = vfs::cwd();
    if matches!(vfs::walk(&cwd, false), Err(SysError::NotFound | SysError::NotDir)) {
        return Err(SysError::NotFound); // 지금 디렉터리가 지워졌어요.
    }
    if cwd.len() + 1 > size as usize {
        return Err(SysError::Range);
    }
    let mut bytes = Vec::from(cwd.as_bytes());
    bytes.push(0);
    write_user(ptr, &bytes)?;
    Ok(bytes.len() as u64)
}

pub fn sys_mkdirat(dirfd: i64, ptr: u64, mode: u64) -> SysResult {
    let p = path_at(dirfd, ptr)?;
    vfs::mkdir(p.trim_end_matches('/'), mode as u32 & 0o7777).map(|_| 0)
}

pub fn sys_mknodat(dirfd: i64, ptr: u64, mode: u64, _dev: u64) -> SysResult {
    let p = path_at(dirfd, ptr)?;
    let mode = mode as u32;
    match mode & S_IFMT {
        S_IFIFO => vfs::mkfifo(&p, mode & 0o7777).map(|_| 0),
        0 | S_IFREG => vfs::create(&p, mode & 0o7777).map(|_| 0),
        // 장치 파일은 /dev에만 있어요(커널이 정해 둔 것).
        _ => Err(SysError::Perm),
    }
}

pub fn sys_unlinkat(dirfd: i64, ptr: u64, flags: u64) -> SysResult {
    let p = path_at(dirfd, ptr)?;
    if flags & AT_REMOVEDIR != 0 {
        vfs::rmdir(p.trim_end_matches('/')).map(|_| 0)
    } else {
        if p.ends_with('/') {
            return Err(if vfs::lookup(&p).is_ok() { SysError::IsDir } else { SysError::NotFound });
        }
        vfs::unlink(&p).map(|_| 0)
    }
}

pub fn sys_renameat(olddir: i64, old: u64, newdir: i64, new: u64, flags: u64) -> SysResult {
    let from = path_at(olddir, old)?;
    let to = path_at(newdir, new)?;
    if flags & 1 != 0 && flags & 2 == 0 && vfs::lookup_nofollow(to.trim_end_matches('/')).is_ok() {
        return Err(SysError::Exists); // RENAME_NOREPLACE
    }
    if flags == 2 {
        return crate::fsmisc::exchange(from.trim_end_matches('/'), to.trim_end_matches('/')).map(|_| 0); // (48단계) RENAME_EXCHANGE
    }
    if flags & !1 != 0 {
        return Err(SysError::Invalid);
    }
    // (42단계) 이름 끝의 /는 "폴더예요"라는 뜻이라, 옮기는 것이 폴더가 아니면 안 돼요(mv file new/).
    if (from.ends_with('/') || to.ends_with('/')) && !vfs::meta(vfs::walk(from.trim_end_matches('/'), false)?.id)?.is_dir() {
        return Err(SysError::NotDir);
    }
    vfs::rename(from.trim_end_matches('/'), to.trim_end_matches('/')).map(|_| 0)
}

pub fn sys_linkat(olddir: i64, old: u64, newdir: i64, new: u64, flags: u64) -> SysResult {
    let from = path_at(olddir, old)?;
    let to = path_at(newdir, new)?;
    vfs::link(&from, &to, flags & AT_SYMLINK_FOLLOW != 0).map(|_| 0)
}

pub fn sys_symlinkat(target: u64, newdir: i64, new: u64) -> SysResult {
    let t = c_string(target, 4096)?;
    if t.is_empty() {
        return Err(SysError::NotFound);
    }
    let t = core::str::from_utf8(&t).map_err(|_| SysError::Invalid)?;
    let to = path_at(newdir, new)?;
    vfs::symlink(t, &to).map(|_| 0)
}

pub fn sys_readlinkat(dirfd: i64, ptr: u64, buf: u64, size: u64) -> SysResult {
    if (size as i64) <= 0 {
        return Err(SysError::Invalid);
    }
    let text = if empty_path(ptr, AT_EMPTY_PATH) {
        vfs::readlink_id(fd_id(dirfd)?)?
    } else {
        let p = path_at(dirfd, ptr)?;
        let id = vfs::walk(&p, false)?.id;
        vfs::readlink_id(id)?
    };
    let n = text.len().min(size as usize);
    write_user(buf, &text.as_bytes()[..n])?;
    Ok(n as u64)
}

// ---------------------------------------------------------------------------
// 권한, 주인, 시각
// ---------------------------------------------------------------------------

pub(crate) fn path_id(dirfd: i64, ptr: u64, flags: u64) -> Result<FileId, SysError> {
    if empty_path(ptr, flags) {
        return fd_id(dirfd);
    }
    let p = path_at(dirfd, ptr)?;
    Ok(vfs::walk(&p, flags & AT_SYMLINK_NOFOLLOW == 0)?.id)
}

/// (38단계) 권한·주인·시각을 바꿀 파일: path_id처럼 찾고, 정책이 있으면 그 경로에 쓰기가 되는지 봐요.
pub(crate) fn change_id(dirfd: i64, ptr: u64, flags: u64) -> Result<FileId, SysError> {
    if crate::policy::active() {
        if empty_path(ptr, flags) {
            fd_write_ok(dirfd)?;
        } else {
            let p = path_at(dirfd, ptr)?;
            let id = vfs::walk(&p, flags & AT_SYMLINK_NOFOLLOW == 0)?.id;
            crate::policy::check_path(&p, flags & AT_SYMLINK_NOFOLLOW == 0, crate::policy::Access::Write)?;
            return Ok(id);
        }
    }
    path_id(dirfd, ptr, flags)
}

/// (38단계) 열린 번호(fchmod, fchown, futimens)로 바꾸기: 그 파일을 연 경로에 쓰기가 되는지
pub(crate) fn fd_write_ok(fd: i64) -> Result<(), SysError> {
    if !crate::policy::active() {
        return Ok(());
    }
    let path = if fd == AT_FDCWD {
        scheduler::with_current(|t| t.cwd.clone())
    } else {
        crate::procfs::describe_fd(&*syscall::file(fd as u64)?)
    };
    if path.starts_with('/') {
        crate::policy::check_path(&path, true, crate::policy::Access::Write)
    } else {
        crate::policy::check_canon(&path, crate::policy::Access::Write)
    }
}

pub fn sys_fchmodat(dirfd: i64, ptr: u64, mode: u64, flags: u64) -> SysResult {
    let id = change_id(dirfd, ptr, flags)?;
    if vfs::is_link(id) {
        return Err(SysError::OpNotSupp);
    }
    vfs::chmod(id, mode as u32).map(|_| 0)
}

pub fn sys_fchmod(fd: u64, mode: u64) -> SysResult {
    fd_write_ok(fd as i64)?;
    vfs::chmod(fd_id(fd as i64)?, mode as u32).map(|_| 0)
}

fn opt_id(v: u64) -> Option<u32> {
    let v = v as u32;
    (v != u32::MAX).then_some(v)
}

pub fn sys_fchownat(dirfd: i64, ptr: u64, uid: u64, gid: u64, flags: u64) -> SysResult {
    let id = change_id(dirfd, ptr, flags)?;
    vfs::chown(id, opt_id(uid), opt_id(gid)).map(|_| 0)
}

pub fn sys_fchown(fd: u64, uid: u64, gid: u64) -> SysResult {
    fd_write_ok(fd as i64)?;
    vfs::chown(fd_id(fd as i64)?, opt_id(uid), opt_id(gid)).map(|_| 0)
}

const UTIME_NOW: u64 = (1 << 30) - 1;
const UTIME_OMIT: u64 = (1 << 30) - 2;

fn read_u64_at(ptr: u64, off: u64) -> Result<u64, SysError> {
    crate::linux::read_u64(ptr.checked_add(off).ok_or(SysError::Fault)?)
}

/// utimensat(dirfd, path, times[2], flags). path가 NULL이면 dirfd 자체.
pub fn sys_utimensat(dirfd: i64, ptr: u64, times: u64, flags: u64) -> SysResult {
    let id = if ptr == 0 {
        fd_write_ok(dirfd)?;
        fd_id(dirfd)?
    } else {
        change_id(dirfd, ptr, flags)?
    };
    let now = Time::now();
    if times == 0 {
        return vfs::set_times(id, Some(now), Some(now), true).map(|_| 0);
    }
    let mut ts = [None, None];
    let mut all_now = true;
    for i in 0..2u64 {
        let sec = read_u64_at(times, i * 16)?;
        let nsec = read_u64_at(times, i * 16 + 8)?;
        ts[i as usize] = match nsec {
            UTIME_OMIT => None,
            UTIME_NOW => Some(now),
            n if n < 1_000_000_000 => {
                all_now = false;
                Some(Time { sec: sec as i64, nsec: n as u32 })
            }
            _ => return Err(SysError::Invalid),
        };
    }
    if ts[0].is_none() && ts[1].is_none() {
        return Ok(0);
    }
    vfs::set_times(id, ts[0], ts[1], all_now).map(|_| 0)
}

/// utimes(path, timeval[2]) / futimesat
pub fn sys_utimes(dirfd: i64, ptr: u64, times: u64) -> SysResult {
    let id = change_id(dirfd, ptr, 0)?;
    if times == 0 {
        let now = Time::now();
        return vfs::set_times(id, Some(now), Some(now), true).map(|_| 0);
    }
    let (au, mu) = (read_u64_at(times, 8)?, read_u64_at(times, 24)?);
    if au >= 1_000_000 || mu >= 1_000_000 {
        return Err(SysError::Invalid); // (48단계)
    }
    let a = Time { sec: read_u64_at(times, 0)? as i64, nsec: (au * 1000) as u32 };
    let m = Time { sec: read_u64_at(times, 16)? as i64, nsec: (mu * 1000) as u32 };
    vfs::set_times(id, Some(a), Some(m), false).map(|_| 0)
}

/// utime(path, utimbuf{actime, modtime})
pub fn sys_utime(ptr: u64, times: u64) -> SysResult {
    let id = change_id(AT_FDCWD, ptr, 0)?;
    if times == 0 {
        let now = Time::now();
        return vfs::set_times(id, Some(now), Some(now), true).map(|_| 0);
    }
    let a = Time { sec: read_u64_at(times, 0)? as i64, nsec: 0 };
    let m = Time { sec: read_u64_at(times, 8)? as i64, nsec: 0 };
    vfs::set_times(id, Some(a), Some(m), false).map(|_| 0)
}

pub fn sys_umask(mask: u64) -> SysResult {
    let mut old = 0;
    scheduler::with_group(|t| {
        old = t.cred.umask;
        t.cred.umask = mask as u32 & 0o777;
    });
    Ok(old as u64)
}

/// access/faccessat: 진짜 사용자(uid)로 확인해요(AT_EACCESS면 유효 사용자).
pub fn sys_faccessat(dirfd: i64, ptr: u64, mode: u64, flags: u64) -> SysResult {
    // (46단계) 모르는 비트는 리눅스처럼 EINVAL
    if mode as u32 & !7 != 0 || flags & !(AT_EACCESS | AT_SYMLINK_NOFOLLOW | AT_EMPTY_PATH) != 0 {
        return Err(SysError::Invalid);
    }
    let p = path_at(dirfd, ptr)?;
    let mut c = vfs::cred();
    if flags & AT_EACCESS == 0 {
        c.euid = c.uid;
        c.egid = c.gid;
    }
    let follow = flags & AT_SYMLINK_NOFOLLOW == 0;
    let id = match vfs::walk_as(&p, follow, &c) {
        Ok(w) => w.id,
        Err(SysError::NotFound) if follow => {
            let m = meta_at(&p, true, &c)?;
            return if vfs::permitted(&m, &c, mode as u32 & 7) { Ok(0) } else { Err(SysError::Access) };
        }
        Err(e) => return Err(e),
    };
    if mode & 7 == 0 {
        return Ok(0);
    }
    let m = vfs::meta(id)?;
    // 읽기 전용 디스크의 파일과 폴더에는 못 써요(장치, FIFO, 소켓은 빼고).
    if mode & 2 != 0 && matches!(m.mode & S_IFMT, S_IFREG | vfs::S_IFDIR | vfs::S_IFLNK) {
        vfs::writable(id)?;
    }
    if vfs::permitted(&m, &c, mode as u32 & 7) { Ok(0) } else { Err(SysError::Access) }
}

pub fn sys_truncate(ptr: u64, len: u64) -> SysResult {
    let p = path_at(AT_FDCWD, ptr)?;
    let id = vfs::walk(&p, true)?.id;
    crate::policy::check_path(&p, true, crate::policy::Access::Write)?;
    let m = vfs::meta(id)?;
    if m.is_dir() {
        return Err(SysError::IsDir);
    }
    if !vfs::permitted(&m, &vfs::cred(), vfs::W_OK) {
        return Err(SysError::Access);
    }
    // 보통 파일만 돼요. FIFO도 되던 때에는 이름 붙은 파이프에 크기가 생겼어요(리눅스는 EINVAL).
    if (len as i64) < 0 || matches!(m.mode & S_IFMT, S_IFIFO | S_IFSOCK) {
        return Err(SysError::Invalid);
    }
    if len > vfs::size(id)? as u64 {
        crate::rlimit::check_size(len)?; // (33단계) RLIMIT_FSIZE
    }
    vfs::set_size(id, len).map(|_| 0)
}

pub fn sys_ftruncate(fd: u64, len: u64) -> SysResult {
    if (len as i64) < 0 {
        return Err(SysError::Invalid);
    }
    match syscall::handle(fd)? {
        Handle::File { file, writable: true } => {
            if len > vfs::size(file.clone())? as u64 {
                crate::rlimit::check_size(len)?; // (33단계) RLIMIT_FSIZE
            }
            vfs::set_size(file, len).map(|_| 0)
        }
        // (46단계) 읽기로만 연 번호는 EINVAL이에요(O_PATH면 EBADF).
        Handle::File { .. } if syscall::file(fd)?.path_only() => Err(SysError::BadFd),
        _ => Err(SysError::Invalid),
    }
}

// ---------------------------------------------------------------------------
// 사용자와 그룹
// ---------------------------------------------------------------------------

fn my_cred() -> Cred {
    vfs::cred()
}

fn set_cred(c: Cred) {
    scheduler::with_group(|t| {
        t.x.sec.creds_changed(&t.cred, &c); // (48단계) 유효 사용자가 바뀌면 dumpable = 0
        t.cred = c.clone();
    });
}

pub fn sys_setuid(uid: u64) -> SysResult {
    let uid = uid as u32;
    let mut c = my_cred();
    if c.euid == 0 {
        c.uid = uid;
        c.euid = uid;
        c.suid = uid;
    } else if uid == c.uid || uid == c.suid {
        c.euid = uid;
    } else {
        return Err(SysError::Perm);
    }
    set_cred(c);
    Ok(0)
}

pub fn sys_setgid(gid: u64) -> SysResult {
    let gid = gid as u32;
    let mut c = my_cred();
    if c.euid == 0 {
        c.gid = gid;
        c.egid = gid;
        c.sgid = gid;
    } else if gid == c.gid || gid == c.sgid {
        c.egid = gid;
    } else {
        return Err(SysError::Perm);
    }
    set_cred(c);
    Ok(0)
}

/// setresuid(r, e, s): -1은 그대로. root가 아니면 지금의 세 값 중 하나로만 바꿀 수 있어요.
pub fn sys_setresuid(r: u64, e: u64, s: u64) -> SysResult {
    let mut c = my_cred();
    let ok = |v: Option<u32>, c: &Cred| v.is_none_or(|v| c.euid == 0 || v == c.uid || v == c.euid || v == c.suid);
    let (r, e, s) = (opt_id(r), opt_id(e), opt_id(s));
    if !(ok(r, &c) && ok(e, &c) && ok(s, &c)) {
        return Err(SysError::Perm);
    }
    if let Some(v) = r { c.uid = v; }
    if let Some(v) = e { c.euid = v; }
    if let Some(v) = s { c.suid = v; }
    set_cred(c);
    Ok(0)
}

pub fn sys_setresgid(r: u64, e: u64, s: u64) -> SysResult {
    let mut c = my_cred();
    let ok = |v: Option<u32>, c: &Cred| v.is_none_or(|v| c.euid == 0 || v == c.gid || v == c.egid || v == c.sgid);
    let (r, e, s) = (opt_id(r), opt_id(e), opt_id(s));
    if !(ok(r, &c) && ok(e, &c) && ok(s, &c)) {
        return Err(SysError::Perm);
    }
    if let Some(v) = r { c.gid = v; }
    if let Some(v) = e { c.egid = v; }
    if let Some(v) = s { c.sgid = v; }
    set_cred(c);
    Ok(0)
}

/// setreuid(r, e): 리눅스처럼, 진짜 uid를 바꾸거나 유효 uid가 진짜 uid와 달라지면 저장된 uid도 새 유효 uid로.
pub fn sys_setreuid(r: u64, e: u64) -> SysResult {
    let c = my_cred();
    let (rr, ee) = (opt_id(r), opt_id(e));
    let s = if rr.is_some() || ee.is_some_and(|v| v != c.uid) { ee.or(Some(c.euid)).map(|v| v as u64).unwrap() } else { u64::MAX };
    sys_setresuid(r, e, s)
}

pub fn sys_setregid(r: u64, e: u64) -> SysResult {
    let c = my_cred();
    let (rr, ee) = (opt_id(r), opt_id(e));
    let s = if rr.is_some() || ee.is_some_and(|v| v != c.gid) { ee.or(Some(c.egid)).map(|v| v as u64).unwrap() } else { u64::MAX };
    sys_setresgid(r, e, s)
}

pub fn sys_getres(r: u64, e: u64, s: u64, group: bool) -> SysResult {
    let c = my_cred();
    let v = if group { [c.gid, c.egid, c.sgid] } else { [c.uid, c.euid, c.suid] };
    for (ptr, val) in [(r, v[0]), (e, v[1]), (s, v[2])] {
        write_user(ptr, &val.to_le_bytes())?;
    }
    Ok(0)
}

pub fn sys_getgroups(size: u64, list: u64) -> SysResult {
    let c = my_cred();
    let n = c.groups.len() as u64;
    if size == 0 {
        return Ok(n);
    }
    if size < n {
        return Err(SysError::Invalid);
    }
    let mut b = Vec::new();
    for g in &c.groups {
        b.extend_from_slice(&g.to_le_bytes());
    }
    write_user(list, &b)?;
    Ok(n)
}

pub fn sys_setgroups(size: u64, list: u64) -> SysResult {
    let mut c = my_cred();
    if c.euid != 0 {
        return Err(SysError::Perm);
    }
    if size > 65536 {
        return Err(SysError::Invalid);
    }
    let bytes = syscall::user_bytes(list, size * 4)?;
    c.groups = bytes.chunks(4).map(|x| u32::from_le_bytes(x.try_into().unwrap())).collect();
    set_cred(c);
    Ok(0)
}

pub fn sys_setfsid(v: u64, group: bool) -> SysResult {
    let c = my_cred();
    let old = if group { c.egid } else { c.euid };
    if v as u32 != u32::MAX {
        if group { sys_setresgid(u64::MAX, v, u64::MAX).ok(); } else { sys_setresuid(u64::MAX, v, u64::MAX).ok(); }
    }
    Ok(old as u64)
}

/// sethostname/setdomainname: root만
pub fn sys_sethostname(ptr: u64, len: u64, domain: bool) -> SysResult {
    if my_cred().euid != 0 {
        return Err(SysError::Perm);
    }
    crate::policy::deny_admin("sethostname")?;
    if len > 64 {
        return Err(SysError::Invalid);
    }
    let b = syscall::user_bytes(ptr, len)?;
    if domain { crate::procfs::set_domainname(b)?; } else { crate::procfs::set_hostname(b)?; }
    crate::undo::outside(if domain { "domain name set" } else { "host name set" }); // (50단계)
    Ok(0)
}

/// exec할 때: 실행 권한과 setuid/setgid 비트를 봐요. 새 자격을 돌려줘요(실패하면 오류).
pub fn exec_cred(path: &str) -> Result<Cred, SysError> {
    let id = vfs::walk(path, true)?.id;
    let m = vfs::meta(id)?;
    if m.is_dir() {
        return Err(SysError::Access);
    }
    let mut c = vfs::cred();
    if !vfs::permitted(&m, &c, vfs::X_OK) {
        return Err(SysError::Access);
    }
    // (38단계) 정책 안에서는 setuid/setgid 비트를 보지 않아요(nosuid). 정책은 사용자가 바뀌어도 남지만,
    // sudo·su 같은 프로그램이 정책 때문에 반쯤 실패하며 엉뚱한 일을 하지 않게 아예 사용자를 바꾸지 않아요.
    // (48단계) no_new_privs거나 root가 아닌 프로세스가 ptrace로 지켜보고 있어도 안 봐요.
    // (46단계) nosuid 마운트로 닿은 파일도 안 봐요.
    let suid = m.mode & (vfs::S_ISUID | vfs::S_ISGID) != 0 && crate::policy::suid_allowed() && crate::compat::suid_allowed() && !vfs::on_nosuid(path);
    if suid && m.mode & vfs::S_ISUID != 0 {
        c.euid = m.uid;
    }
    // setgid는 그룹이 실행할 수 있을 때만 권한이에요(아니면 옛 "강제 잠금" 표시).
    if suid && m.mode & vfs::S_ISGID != 0 && m.mode & 0o010 != 0 {
        c.egid = m.gid;
    }
    c.suid = c.euid;
    c.sgid = c.egid;
    Ok(c)
}

// ---------------------------------------------------------------------------
// (32단계) mount, umount2
// ---------------------------------------------------------------------------

/// 사용자 공간의 C 문자열(NULL이면 Err)
pub fn c_text(ptr: u64) -> Result<String, SysError> {
    if ptr == 0 {
        return Err(SysError::Fault);
    }
    let raw = c_string(ptr, 4096)?;
    String::from_utf8(raw).map_err(|_| SysError::Invalid)
}

/// mount(source, target, fstype, flags, data). root만 할 수 있어요.
pub fn sys_mount(source: u64, target: u64, fstype: u64, flags: u64, data: u64) -> SysResult {
    // (43단계) chroot 안에서는 마운트를 못 해요(마운트 표는 진짜 루트 기준 경로로 적어요).
    if vfs::cred().euid != 0 || vfs::cred().root.is_some() {
        return Err(SysError::Perm);
    }
    crate::policy::deny_admin("mount")?;
    let target = path_at(AT_FDCWD, target)?;
    let fstype = if fstype == 0 { None } else { Some(c_text(fstype)?) };
    // source가 장치나 bind 원본이면 경로로 풀어요(상대 경로도 돼요). tmpfs의 "none" 같은 이름은 그대로.
    let src = if source == 0 {
        None
    } else {
        let raw = c_text(source)?;
        if flags & vfs::MS_BIND != 0 || raw.starts_with('/') || raw.starts_with('.') {
            Some(path_at(AT_FDCWD, source)?)
        } else {
            Some(raw)
        }
    };
    // data는 파일 시스템마다 다른 옵션 문자열이에요(mode=1777 같은). 4 KiB까지만 봐요.
    let data = if data == 0 || matches!(fstype.as_deref(), Some("proc" | "devtmpfs")) && flags & vfs::MS_REMOUNT == 0 {
        String::new()
    } else {
        String::from_utf8_lossy(&c_string(data, 4096).unwrap_or_default()).into_owned()
    };
    vfs::do_mount(src.as_deref(), &target, fstype.as_deref(), flags, &data)?;
    Ok(0)
}

pub fn sys_umount2(target: u64, flags: u64) -> SysResult {
    if vfs::cred().euid != 0 || vfs::cred().root.is_some() {
        return Err(SysError::Perm);
    }
    crate::policy::deny_admin("umount")?;
    if flags & !(vfs::MNT_FORCE | vfs::MNT_DETACH | 4 | 8) != 0 {
        return Err(SysError::Invalid);
    }
    let target = path_at(AT_FDCWD, target)?;
    vfs::do_umount(&target, flags)?;
    Ok(0)
}
