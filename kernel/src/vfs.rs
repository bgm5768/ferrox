//! VFS(가상 파일 시스템): 여러 파일 시스템을 경로 하나로 이어 붙이는 층.
//!
//! 19단계에서 리눅스 명령(busybox)을 그대로 돌리려고 다시 짰어요. 파일 시스템은 넷이에요.
//!   - 램디스크(fs.rs): 루트(/). /bin의 프로그램, /etc, /tmp. 부팅할 때마다 새로 만들어져요.
//!   - 디스크(diskfs.rs): /disk 아래. 두 번째 QEMU 디스크(disk.img)에 남아요.
//!   - /proc(procfs.rs): 커널 안의 정보(프로세스, 메모리, CPU, 네트워크)를 글자로 보여 줘요. ps, top, free가 읽어요.
//!   - /dev(이 파일 아래쪽): /dev/null, /dev/zero, /dev/random, /dev/tty 같은 장치 파일.
//!
//! 경로 풀기(walk): 경로를 "/" 단위로 한 칸씩 내려가요.
//!   - 디렉터리에 들어갈 때마다 실행(x) 권한을 봐요(root는 언제나 통과).
//!   - 마운트 자리(/disk, /proc, /dev)를 만나면 그 파일 시스템의 루트로 건너가요.
//!   - 심볼릭 링크를 만나면 가리키는 경로를 남은 경로 앞에 붙여서 계속 가요(40번 넘게 따라가면 ELOOP).
//!   - ".."은 지나온 디렉터리 줄(stack)에서 하나 빼요. 그래서 마운트 경계와 링크를 지나도 바르게 돌아가요.
//! 시스템 호출(linux.rs, syscall.rs)과 프로그램 실행(process.rs)은 이 파일의 함수만 불러요.

use crate::ata::{AtaDisk, Bus};
use crate::blockdev::Disk;
use crate::diskfs::{self, DiskFs, MountInfo};
use crate::fs::{self, ListEntry, FS};
use crate::lock::IrqLock;
use crate::syscall::SysError;
use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

// ---------------------------------------------------------------------------
// 리눅스와 같은 모양의 타입들
// ---------------------------------------------------------------------------

pub const S_IFMT: u32 = 0o170000;
pub const S_IFSOCK: u32 = 0o140000;
pub const S_IFLNK: u32 = 0o120000;
pub const S_IFREG: u32 = 0o100000;
pub const S_IFBLK: u32 = 0o060000;
pub const S_IFDIR: u32 = 0o040000;
pub const S_IFCHR: u32 = 0o020000;
pub const S_IFIFO: u32 = 0o010000;
pub const S_ISUID: u32 = 0o4000;
pub const S_ISGID: u32 = 0o2000;
pub const S_ISVTX: u32 = 0o1000;

/// st_dev 값(파일 시스템마다 하나). df와 find -xdev, cp가 "같은 파일 시스템인가"를 이걸로 봐요.
pub const DEV_RAM: u64 = 0x0001;
pub const DEV_DISK: u64 = 0x0340; // 3:64 = hdb (주 IDE 버스의 슬레이브)
pub const DEV_PROC: u64 = 0x0004;
pub const DEV_DEV: u64 = 0x0005;

/// 시각(유닉스 시간)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Time {
    pub sec: i64,
    pub nsec: u32,
}

impl Time {
    pub fn now() -> Time {
        let ns = crate::clock::now_ns();
        Time { sec: (ns / 1_000_000_000) as i64, nsec: (ns % 1_000_000_000) as u32 }
    }
}

/// stat이 돌려줄 정보
#[derive(Clone, Copy, Debug, Default)]
pub struct Meta {
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub nlink: u32,
    pub size: u64,
    pub atime: Time,
    pub mtime: Time,
    pub ctime: Time,
    pub rdev: u64,
    pub blocks: u64,
    pub blksize: u32,
    pub ino: u64,
    pub dev: u64,
}

impl Meta {
    pub fn is_dir(&self) -> bool {
        self.mode & S_IFMT == S_IFDIR
    }
    pub fn is_link(&self) -> bool {
        self.mode & S_IFMT == S_IFLNK
    }
}

/// chmod, chown, truncate, utimensat가 바꿀 것들(None은 그대로)
#[derive(Clone, Copy, Debug, Default)]
pub struct SetAttr {
    pub size: Option<u64>,
    pub mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub atime: Option<Time>,
    pub mtime: Option<Time>,
}

/// 디렉터리 목록 한 줄
#[derive(Clone, Debug)]
pub struct DirEnt {
    pub name: String,
    pub ino: u64,
    /// 종류 비트(S_IFDIR 등). 권한 비트는 없어요.
    pub mode: u32,
}

/// 열린 파일이 가리키는 것
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileId {
    Ram(usize),
    Disk(u32),
    Proc(crate::procfs::ProcId),
    Dev(u16),
}

/// 누가 하는 일인지(권한 확인용)
#[derive(Clone, Debug)]
pub struct Cred {
    pub uid: u32,
    pub gid: u32,
    pub euid: u32,
    pub egid: u32,
    pub suid: u32,
    pub sgid: u32,
    pub groups: Vec<u32>,
    pub umask: u32,
}

impl Cred {
    pub const fn root() -> Cred {
        Cred { uid: 0, gid: 0, euid: 0, egid: 0, suid: 0, sgid: 0, groups: Vec::new(), umask: 0o022 }
    }
    pub fn in_group(&self, gid: u32) -> bool {
        self.egid == gid || self.groups.contains(&gid)
    }
}

/// 지금 프로세스의 사용자 정보
pub fn cred() -> Cred {
    crate::scheduler::with_current(|t| t.cred.clone())
}

pub const R_OK: u32 = 4;
pub const W_OK: u32 = 2;
pub const X_OK: u32 = 1;

/// 권한 비트로 허락되나요? (리눅스 규칙: 주인 → 그룹 → 나머지 중 처음 맞는 한 칸만 봐요)
pub fn permitted(m: &Meta, c: &Cred, want: u32) -> bool {
    if c.euid == 0 {
        // root는 다 되지만, 실행은 누군가에게 x 비트가 있어야 해요(디렉터리는 언제나 들어가요).
        return want & X_OK == 0 || m.is_dir() || m.mode & 0o111 != 0;
    }
    let bits = if c.euid == m.uid {
        (m.mode >> 6) & 7
    } else if c.in_group(m.gid) {
        (m.mode >> 3) & 7
    } else {
        m.mode & 7
    };
    bits & want == want
}

fn check(id: FileId, c: &Cred, want: u32) -> Result<Meta, SysError> {
    let m = meta(id)?;
    if !permitted(&m, c, want) {
        return Err(SysError::Access);
    }
    Ok(m)
}

// ---------------------------------------------------------------------------
// 디스크 마운트
// ---------------------------------------------------------------------------

pub const MOUNT_POINT: &str = "/disk";

pub static DISK_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("disk", crate::lock::rank::DISK);
pub static DISK: IrqLock<Option<DiskFs>> = IrqLock::named(&DISK_CLASS, None);

/// 마운트 자리(램디스크의 디렉터리 번호)들. 부팅 때 정해져요.
#[derive(Clone, Copy)]
struct Mounts {
    disk: Option<usize>,
    proc_: Option<usize>,
    dev: Option<usize>,
}

static MOUNTS: IrqLock<Mounts> = IrqLock::new(Mounts { disk: None, proc_: None, dev: None });

fn mounts() -> Mounts {
    *MOUNTS.lock()
}

fn ram<R>(f: impl FnOnce(&mut fs::FileSystem) -> Result<R, SysError>) -> Result<R, SysError> {
    f(FS.lock().as_mut().unwrap())
}

fn disk<R>(f: impl FnOnce(&mut DiskFs) -> Result<R, SysError>) -> Result<R, SysError> {
    f(DISK.lock().as_mut().ok_or(SysError::NotFound)?)
}

/// 램디스크를 푼 뒤 한 번: /proc과 /dev를 붙여요.
pub fn mount_virtual() {
    let p = ram(|r| r.lookup(fs::ROOT, "proc")).ok();
    let d = ram(|r| r.lookup(fs::ROOT, "dev")).ok();
    let mut m = MOUNTS.lock();
    m.proc_ = p;
    m.dev = d;
}

/// 부팅할 때 한 번: 데이터 디스크를 찾아 /disk에 붙여요.
/// (24단계) virtio-blk(커널 명령줄의 virtio-mmio, 그다음 PCI)를 먼저 보고, 없으면 ATA를 봐요.
/// ATA는 주 IDE 버스의 슬레이브(QEMU의 -drive index=1)를 먼저 보고, 없으면 보조 버스의 마스터(index=2)를 봐요.
pub fn mount_data_disk(pci: &[crate::pci::Device]) -> Result<(String, u64, MountInfo), SysError> {
    let mmio = crate::virtio::mmio_devices(crate::pvh::cmdline());
    let mut found = match crate::virtio_blk::probe(&mmio, pci) {
        Ok(d) => Some(Disk::virtio(d)),
        Err(crate::virtio_blk::InitError::NotFound) => None,
        Err(e) => {
            crate::serial_println!("[disk] virtio-blk: {:?}", e);
            None
        }
    };
    if found.is_none() {
        for (bus, slave, place) in [(Bus::Primary, true, "primary slave"), (Bus::Secondary, false, "secondary master")] {
            match AtaDisk::probe(bus, slave) {
                Ok(disk) => {
                    found = Some(Disk::ata(disk, place));
                    break;
                }
                Err(e) => crate::serial_println!("[disk] {} 자리: {:?}", place, e),
            }
        }
    }
    let found = found.ok_or(SysError::NotFound)?;
    let (fs, info) = DiskFs::mount(found)?;
    let dir = ram(|r| match r.lookup(fs::ROOT, "disk") {
        Ok(i) => Ok(i),
        Err(_) => r.mkdir(fs::ROOT, "disk", 0o755, 0, 0),
    })?;
    let model = fs.disk().model.clone();
    let bytes = fs.disk().size_bytes();
    *DISK.lock() = Some(fs);
    MOUNTS.lock().disk = Some(dir);
    Ok((model, bytes, info))
}

/// 마운트 자리에 닿으면 그 파일 시스템의 루트로 바꿔요.
fn cross(id: FileId) -> FileId {
    if let FileId::Ram(i) = id {
        let m = mounts();
        if m.disk == Some(i) {
            if let Some(root) = DISK.lock().as_ref().map(|d| d.root()) {
                return FileId::Disk(root);
            }
        }
        if m.proc_ == Some(i) {
            return FileId::Proc(crate::procfs::ProcId::ROOT);
        }
        if m.dev == Some(i) {
            return FileId::Dev(DEV_ROOT);
        }
    }
    id
}

pub const ROOT_ID: FileId = FileId::Ram(fs::ROOT);

// ---------------------------------------------------------------------------
// 디렉터리 한 칸 찾기 (파일 시스템마다)
// ---------------------------------------------------------------------------

pub fn lookup_in(dir: FileId, name: &str) -> Result<FileId, SysError> {
    if name.len() > 255 {
        return Err(SysError::NameTooLong);
    }
    let found = match dir {
        FileId::Ram(d) => FileId::Ram(ram(|r| r.lookup(d, name))?),
        FileId::Disk(d) => FileId::Disk(disk(|x| x.lookup(d, name))?),
        FileId::Proc(p) => FileId::Proc(crate::procfs::lookup(p, name)?),
        FileId::Dev(d) => FileId::Dev(dev_lookup(d, name)?),
    };
    Ok(cross(found))
}

// ---------------------------------------------------------------------------
// 경로 풀기
// ---------------------------------------------------------------------------

const MAX_LINKS: usize = 40;

/// 경로 풀기 결과
pub struct Walked {
    pub id: FileId,
}

fn split(path: &str) -> VecDeque<String> {
    path.split('/').filter(|p| !p.is_empty()).map(|p| p.to_string()).collect()
}

/// 절대 경로 path를 끝까지 풀어요. follow_last면 마지막 칸이 링크일 때도 따라가요(stat 대 lstat).
pub fn walk(path: &str, follow_last: bool) -> Result<Walked, SysError> {
    let c = cred();
    walk_as(path, follow_last, &c)
}

pub fn walk_as(path: &str, follow_last: bool, c: &Cred) -> Result<Walked, SysError> {
    if path.is_empty() {
        return Err(SysError::NotFound);
    }
    if path.len() > 4095 {
        return Err(SysError::NameTooLong);
    }
    let must_be_dir = path.ends_with('/') && path.len() > 1;
    let mut comps = split(path);
    let mut stack: Vec<FileId> = vec![ROOT_ID];
    let mut links = 0;
    while let Some(name) = comps.pop_front() {
        let cur = *stack.last().unwrap();
        if name == "." {
            if !meta(cur)?.is_dir() {
                return Err(SysError::NotDir);
            }
            continue;
        }
        let m = meta(cur)?;
        if !m.is_dir() {
            return Err(SysError::NotDir);
        }
        if !permitted(&m, c, X_OK) {
            return Err(SysError::Access);
        }
        if name == ".." {
            if stack.len() > 1 {
                stack.pop();
            }
            continue;
        }
        let child = lookup_in(cur, &name)?;
        let last = comps.is_empty();
        if (!last || follow_last || must_be_dir) && is_link(child) {
            links += 1;
            if links > MAX_LINKS {
                return Err(SysError::Loop);
            }
            let target = readlink_id(child)?;
            if target.starts_with('/') {
                stack.truncate(1);
            }
            let mut ahead = split(&target);
            ahead.extend(comps.drain(..));
            comps = ahead;
            continue;
        }
        stack.push(child);
    }
    let id = *stack.last().unwrap();
    if must_be_dir && !meta(id)?.is_dir() {
        return Err(SysError::NotDir);
    }
    Ok(Walked { id })
}

/// 경로의 부모 디렉터리와 마지막 이름. 마지막 이름이 없거나 "."/".."이면 Exists.
pub fn walk_parent(path: &str) -> Result<(FileId, String), SysError> {
    let trimmed = path.trim_end_matches('/');
    let (dir, name) = match trimmed.rfind('/') {
        Some(i) => (&trimmed[..i + 1], &trimmed[i + 1..]),
        None => ("/", trimmed),
    };
    if name.is_empty() || name == "." || name == ".." {
        return Err(SysError::Exists);
    }
    if name.len() > 255 {
        return Err(SysError::NameTooLong);
    }
    let d = walk(dir, true)?.id;
    if !meta(d)?.is_dir() {
        return Err(SysError::NotDir);
    }
    Ok((d, String::from(name)))
}

/// 심볼릭 링크와 "."/".."을 모두 푼 진짜 경로(realpath, chdir).
pub fn canonical(path: &str) -> Result<String, SysError> {
    let mut comps = split(path);
    let mut out: Vec<String> = Vec::new();
    let mut links = 0;
    while let Some(name) = comps.pop_front() {
        match name.as_str() {
            "." => continue,
            ".." => {
                out.pop();
                continue;
            }
            _ => {}
        }
        let mut here = String::new();
        for p in &out {
            here.push('/');
            here.push_str(p);
        }
        here.push('/');
        here.push_str(&name);
        let id = walk(&here, false)?.id;
        if is_link(id) {
            links += 1;
            if links > MAX_LINKS {
                return Err(SysError::Loop);
            }
            let target = readlink_id(id)?;
            if target.starts_with('/') {
                out.clear();
            }
            let mut ahead = split(&target);
            ahead.extend(comps.drain(..));
            comps = ahead;
            continue;
        }
        out.push(name);
    }
    let mut s = String::new();
    for p in &out {
        s.push('/');
        s.push_str(p);
    }
    if s.is_empty() {
        s.push('/');
    }
    Ok(s)
}

// ---------------------------------------------------------------------------
// 경로로 하는 일
// ---------------------------------------------------------------------------

pub fn lookup(path: &str) -> Result<FileId, SysError> {
    Ok(walk(path, true)?.id)
}

pub fn lookup_nofollow(path: &str) -> Result<FileId, SysError> {
    Ok(walk(path, false)?.id)
}

/// 새 파일을 만들 때 부모 디렉터리에 쓸 권한(w+x)이 있나요?
fn may_create(dir: FileId, c: &Cred) -> Result<(), SysError> {
    match dir {
        FileId::Proc(_) | FileId::Dev(_) => return Err(SysError::Access),
        _ => {}
    }
    check(dir, c, W_OK | X_OK).map(|_| ())
}

/// 새 아이노드의 그룹: 부모 디렉터리에 setgid가 있으면 그 그룹(BSD 규칙), 아니면 내 그룹
fn new_gid(dir: FileId, c: &Cred) -> u32 {
    match meta(dir) {
        Ok(m) if m.mode & S_ISGID != 0 => m.gid,
        _ => c.egid,
    }
}

/// 파일을 만들어요(이미 있으면 Exists). perm은 umask를 빼기 전 값이에요.
pub fn create(path: &str, perm: u32) -> Result<FileId, SysError> {
    let c = cred();
    let (dir, name) = walk_parent(path)?;
    may_create(dir, &c)?;
    let perm = perm & 0o7777 & !c.umask;
    let gid = new_gid(dir, &c);
    match dir {
        FileId::Ram(d) => Ok(FileId::Ram(ram(|r| r.create(d, &name, perm, c.euid, gid))?)),
        FileId::Disk(d) => Ok(FileId::Disk(disk(|x| x.create(d, &name, perm, c.euid, gid))?)),
        _ => Err(SysError::Access),
    }
}

pub fn mkdir(path: &str, perm: u32) -> Result<(), SysError> {
    let c = cred();
    let (dir, name) = walk_parent(path)?;
    may_create(dir, &c)?;
    let gid = new_gid(dir, &c);
    let mut perm = perm & 0o7777 & !c.umask;
    if meta(dir)?.mode & S_ISGID != 0 {
        perm |= S_ISGID; // setgid 디렉터리 안의 새 디렉터리도 setgid를 물려받아요.
    }
    match dir {
        FileId::Ram(d) => ram(|r| r.mkdir(d, &name, perm, c.euid, gid)).map(|_| ()),
        FileId::Disk(d) => disk(|x| x.mkdir(d, &name, perm, c.euid, gid)).map(|_| ()),
        _ => Err(SysError::Access),
    }
}

/// mknod/mkfifo: 이름 붙은 파이프만 만들 수 있어요(장치 파일은 /dev에 이미 있어요).
pub fn mkfifo(path: &str, perm: u32) -> Result<(), SysError> {
    let c = cred();
    let (dir, name) = walk_parent(path)?;
    may_create(dir, &c)?;
    let perm = perm & 0o7777 & !c.umask;
    let gid = new_gid(dir, &c);
    match dir {
        FileId::Ram(d) => ram(|r| r.mkfifo(d, &name, perm, c.euid, gid)).map(|_| ()),
        FileId::Disk(d) => disk(|x| x.mknod(d, &name, S_IFIFO | perm, c.euid, gid)).map(|_| ()),
        _ => Err(SysError::Access),
    }
}

/// (20단계) AF_UNIX bind: 소켓 이름을 만들어요. 이미 있으면 EADDRINUSE(리눅스와 같아요).
pub fn mksock(path: &str, perm: u32) -> Result<FileId, SysError> {
    let c = cred();
    let (dir, name) = walk_parent(path)?;
    may_create(dir, &c)?;
    let perm = perm & 0o7777 & !c.umask;
    let gid = new_gid(dir, &c);
    let r = match dir {
        FileId::Ram(d) => ram(|r| r.mksock(d, &name, perm, c.euid, gid)).map(FileId::Ram),
        FileId::Disk(d) => disk(|x| x.mknod(d, &name, S_IFSOCK | perm, c.euid, gid)).map(FileId::Disk),
        _ => Err(SysError::Access),
    };
    match r {
        Err(SysError::Exists) => Err(SysError::AddrInUse),
        r => r,
    }
}

pub fn symlink(target: &str, path: &str) -> Result<(), SysError> {
    let c = cred();
    if target.is_empty() {
        return Err(SysError::NotFound);
    }
    if target.len() > 4095 {
        return Err(SysError::NameTooLong);
    }
    let (dir, name) = walk_parent(path)?;
    may_create(dir, &c)?;
    let gid = new_gid(dir, &c);
    match dir {
        FileId::Ram(d) => ram(|r| r.symlink(d, &name, target, c.euid, gid)).map(|_| ()),
        FileId::Disk(d) => disk(|x| x.symlink(d, &name, target, c.euid, gid)).map(|_| ()),
        _ => Err(SysError::Access),
    }
}

/// 하드 링크: old가 가리키는 아이노드에 새 이름 new를 하나 더 붙여요(같은 파일 시스템 안에서만).
pub fn link(old: &str, new: &str, follow: bool) -> Result<(), SysError> {
    let c = cred();
    let src = walk(old, follow)?.id;
    if meta(src)?.is_dir() {
        return Err(SysError::Perm);
    }
    let (dir, name) = walk_parent(new)?;
    may_create(dir, &c)?;
    match (dir, src) {
        (FileId::Ram(d), FileId::Ram(s)) => ram(|r| r.link(d, &name, s)),
        (FileId::Disk(d), FileId::Disk(s)) => disk(|x| x.link(d, &name, s)),
        (FileId::Proc(_) | FileId::Dev(_), _) | (_, FileId::Proc(_) | FileId::Dev(_)) => Err(SysError::Perm),
        _ => Err(SysError::CrossDevice),
    }
}

/// 스티키 비트(/tmp)가 있는 디렉터리에서는 주인(파일이나 디렉터리)과 root만 지우고 옮길 수 있어요.
fn sticky_ok(dir: FileId, victim: FileId, c: &Cred) -> Result<(), SysError> {
    let d = meta(dir)?;
    if d.mode & S_ISVTX == 0 || c.euid == 0 {
        return Ok(());
    }
    let v = meta(victim)?;
    if v.uid == c.euid || d.uid == c.euid {
        Ok(())
    } else {
        Err(SysError::Perm)
    }
}

/// 이 디렉터리 칸이 마운트 자리인가요? (지우거나 옮기지 못해요)
fn is_mountpoint(dir: FileId, name: &str) -> bool {
    match dir {
        FileId::Ram(d) => {
            let Ok(i) = ram(|r| r.lookup(d, name)) else { return false };
            let m = mounts();
            m.disk == Some(i) || m.proc_ == Some(i) || m.dev == Some(i)
        }
        _ => false,
    }
}

pub fn unlink(path: &str) -> Result<(), SysError> {
    let c = cred();
    let (dir, name) = walk_parent(path)?;
    may_create(dir, &c)?;
    if is_mountpoint(dir, &name) {
        return Err(SysError::IsDir);
    }
    let victim = lookup_in(dir, &name)?;
    sticky_ok(dir, victim, &c)?;
    if meta(victim)?.is_dir() {
        return Err(SysError::IsDir);
    }
    match dir {
        FileId::Ram(d) => ram(|r| r.unlink(d, &name)),
        FileId::Disk(d) => disk(|x| x.unlink(d, &name)),
        _ => Err(SysError::Access),
    }
}

pub fn rmdir(path: &str) -> Result<(), SysError> {
    let c = cred();
    if path.trim_end_matches('/').ends_with("/.") || path == "." {
        return Err(SysError::Invalid);
    }
    let (dir, name) = match walk_parent(path) {
        Err(SysError::Exists) => return Err(SysError::Busy), // "/"이나 ".."
        r => r?,
    };
    if is_mountpoint(dir, &name) {
        return Err(SysError::Busy);
    }
    may_create(dir, &c)?;
    let victim = lookup_in(dir, &name)?;
    sticky_ok(dir, victim, &c)?;
    match dir {
        FileId::Ram(d) => ram(|r| r.rmdir(d, &name)),
        FileId::Disk(d) => disk(|x| x.rmdir(d, &name)),
        _ => Err(SysError::Access),
    }
}

/// 옛 셸의 rm: 파일이면 unlink, 빈 디렉터리면 rmdir
pub fn remove(path: &str) -> Result<(), SysError> {
    match unlink(path) {
        Err(SysError::IsDir) => rmdir(path),
        r => r,
    }
}

pub fn rename(old: &str, new: &str) -> Result<(), SysError> {
    let c = cred();
    let busy = |e| if e == SysError::Exists { SysError::Busy } else { e };
    let (odir, oname) = walk_parent(old).map_err(busy)?;
    let (ndir, nname) = walk_parent(new).map_err(busy)?;
    if is_mountpoint(odir, &oname) || is_mountpoint(ndir, &nname) {
        return Err(SysError::Busy);
    }
    may_create(odir, &c)?;
    may_create(ndir, &c)?;
    let src = lookup_in(odir, &oname)?;
    sticky_ok(odir, src, &c)?;
    if let Ok(dst) = lookup_in(ndir, &nname) {
        if dst == src {
            return Ok(());
        }
        sticky_ok(ndir, dst, &c)?;
    }
    // 디렉터리를 자기 아래로 옮기면 안 돼요(mv a a/b).
    if meta(src)?.is_dir() {
        let o = canonical(old)?;
        let n = canonical(&parent_text(new))?;
        if n == o || n.starts_with(&alloc::format!("{}/", o)) {
            return Err(SysError::Invalid);
        }
    }
    match (odir, ndir) {
        (FileId::Ram(a), FileId::Ram(b)) => ram(|r| r.rename(a, &oname, b, &nname)),
        (FileId::Disk(a), FileId::Disk(b)) => disk(|x| x.rename(a, &oname, b, &nname)),
        _ => Err(SysError::CrossDevice),
    }
}

fn parent_text(path: &str) -> String {
    let t = path.trim_end_matches('/');
    match t.rfind('/') {
        Some(0) | None => String::from("/"),
        Some(i) => String::from(&t[..i]),
    }
}

pub fn readlink(path: &str) -> Result<String, SysError> {
    let id = walk(path, false)?.id;
    readlink_id(id)
}

/// 옛 list 시스템 호출(Rust 프로그램들)용
pub fn list(path: &str) -> Result<Vec<ListEntry>, SysError> {
    let dir = lookup(path)?;
    let mut out = Vec::new();
    for e in readdir(dir)? {
        let (is_dir, size) = match lookup_in(dir, &e.name).and_then(meta) {
            Ok(m) => (m.is_dir(), m.size as usize),
            Err(_) => (false, 0),
        };
        out.push(ListEntry { name: e.name, is_dir, size });
    }
    Ok(out)
}

/// 파일 전체를 읽어 와요(프로그램을 실행할 때 ELF를 읽으려고).
pub fn read_all(path: &str) -> Result<Vec<u8>, SysError> {
    let id = lookup(path)?;
    if is_dir(id)? {
        return Err(SysError::IsDir);
    }
    let mut data = vec![0u8; size(id)?];
    let n = read(id, 0, &mut data)?;
    data.truncate(n);
    Ok(data)
}

// ---------------------------------------------------------------------------
// 아이노드(FileId)로 하는 일
// ---------------------------------------------------------------------------

pub fn meta(id: FileId) -> Result<Meta, SysError> {
    match id {
        FileId::Ram(i) => ram(|r| r.meta(i)),
        FileId::Disk(i) => disk(|d| d.meta(i)),
        FileId::Proc(p) => crate::procfs::meta(p),
        FileId::Dev(d) => dev_meta(d),
    }
}

pub fn is_dir(id: FileId) -> Result<bool, SysError> {
    Ok(meta(id)?.is_dir())
}

pub fn is_link(id: FileId) -> bool {
    meta(id).map(|m| m.is_link()).unwrap_or(false)
}

pub fn size(id: FileId) -> Result<usize, SysError> {
    match id {
        FileId::Proc(p) => Ok(crate::procfs::content(p)?.len()),
        _ => Ok(meta(id)?.size as usize),
    }
}

pub fn readlink_id(id: FileId) -> Result<String, SysError> {
    match id {
        FileId::Ram(i) => ram(|r| r.readlink(i)),
        FileId::Disk(i) => disk(|d| d.readlink(i)),
        FileId::Proc(p) => crate::procfs::readlink(p),
        FileId::Dev(d) => dev_readlink(d),
    }
}

/// 디렉터리 목록("."과 ".."은 빼고)
pub fn readdir(id: FileId) -> Result<Vec<DirEnt>, SysError> {
    let mut list = match id {
        FileId::Ram(i) => ram(|r| r.readdir(i))?,
        FileId::Disk(i) => disk(|d| d.readdir(i))?,
        FileId::Proc(p) => crate::procfs::readdir(p)?,
        FileId::Dev(d) => dev_readdir(d)?,
    };
    // 마운트 자리는 건너간 쪽의 번호로 보여 줘요(ls -i, find).
    if let FileId::Ram(_) = id {
        for e in list.iter_mut() {
            if e.mode == S_IFDIR {
                if let Ok(child) = lookup_in(id, &e.name) {
                    if !matches!(child, FileId::Ram(_)) {
                        if let Ok(m) = meta(child) {
                            e.ino = m.ino;
                        }
                    }
                }
            }
        }
    }
    Ok(list)
}

pub fn setattr(id: FileId, attr: &SetAttr) -> Result<(), SysError> {
    match id {
        FileId::Ram(i) => ram(|r| r.setattr(i, attr)),
        FileId::Disk(i) => disk(|d| d.setattr(i, attr)),
        // (20단계) /dev/pts/N은 주인과 권한을 기억해요(login, grantpt). 다른 장치는 조용히 받아 줘요.
        FileId::Dev(d) => {
            if let Some(t) = dev_pty(d) {
                use core::sync::atomic::Ordering::SeqCst;
                if let Some(m) = attr.mode {
                    t.mode.store(m & 0o7777, SeqCst);
                }
                if let Some(u) = attr.uid {
                    t.owner.store(u, SeqCst);
                }
                if let Some(g) = attr.gid {
                    t.group.store(g, SeqCst);
                }
            }
            Ok(())
        }
        FileId::Proc(_) => Err(SysError::Perm),
    }
}

/// chmod: 주인과 root만. root가 아니고 그 그룹도 아니면 setgid 비트는 꺼져요.
pub fn chmod(id: FileId, mode: u32) -> Result<(), SysError> {
    let c = cred();
    let m = meta(id)?;
    if c.euid != 0 && c.euid != m.uid {
        return Err(SysError::Perm);
    }
    let mut mode = mode & 0o7777;
    if c.euid != 0 && !c.in_group(m.gid) {
        mode &= !S_ISGID;
    }
    setattr(id, &SetAttr { mode: Some(mode), ..Default::default() })
}

/// chown: 주인 바꾸기는 root만. 주인은 자기가 속한 그룹으로만 바꿀 수 있어요. 바꾸면 setuid/setgid가 꺼져요.
pub fn chown(id: FileId, uid: Option<u32>, gid: Option<u32>) -> Result<(), SysError> {
    let c = cred();
    let m = meta(id)?;
    if c.euid != 0 {
        if uid.is_some_and(|u| u != m.uid) || c.euid != m.uid {
            return Err(SysError::Perm);
        }
        if gid.is_some_and(|g| !c.in_group(g)) {
            return Err(SysError::Perm);
        }
    }
    let mut attr = SetAttr { uid, gid, ..Default::default() };
    if (uid.is_some() || gid.is_some()) && !m.is_dir() && !m.is_link() && m.mode & 0o6000 != 0 {
        attr.mode = Some(m.mode & 0o1777);
    }
    setattr(id, &attr)
}

/// utimensat: 지금 시각으로는 쓸 수 있는 사람 누구나, 다른 시각으로는 주인과 root만.
pub fn set_times(id: FileId, atime: Option<Time>, mtime: Option<Time>, to_now: bool) -> Result<(), SysError> {
    let c = cred();
    let m = meta(id)?;
    if c.euid != 0 && c.euid != m.uid && (!to_now || !permitted(&m, &c, W_OK)) {
        return Err(if to_now { SysError::Access } else { SysError::Perm });
    }
    setattr(id, &SetAttr { atime, mtime, ..Default::default() })
}

/// 디스크는 한 번에 64 KiB씩 나눠서 읽고 써요. 조각 사이마다 잠깐 인터럽트를 받아요(let_interrupts_in).
const DISK_CHUNK: usize = 64 * 1024;

pub fn read(id: FileId, offset: usize, buf: &mut [u8]) -> Result<usize, SysError> {
    match id {
        FileId::Ram(i) => {
            // (27단계) MAP_SHARED로 붙인 페이지가 있으면 그 프레임이 진짜 내용이에요.
            let n = ram(|r| r.read(i, offset, buf))?;
            crate::shm::overlay_read(i, offset, &mut buf[..n]);
            Ok(n)
        }
        FileId::Disk(i) => {
            let mut done = 0;
            while done < buf.len() {
                let want = DISK_CHUNK.min(buf.len() - done);
                let n = disk(|d| d.read(i, (offset + done) as u64, &mut buf[done..done + want]))?;
                done += n;
                if n < want {
                    break;
                }
                let_interrupts_in();
            }
            Ok(done)
        }
        FileId::Proc(p) => {
            let text = crate::procfs::content(p)?;
            if offset >= text.len() {
                return Ok(0);
            }
            let n = buf.len().min(text.len() - offset);
            buf[..n].copy_from_slice(&text[offset..offset + n]);
            Ok(n)
        }
        FileId::Dev(d) => dev_read(d, buf),
    }
}

/// (27단계) 램디스크 파일 내용 그대로(MAP_SHARED 페이지를 덮지 않고). shm.rs가 새 페이지를 채울 때 써요.
pub fn read_ram_raw(ino: usize, offset: usize, buf: &mut [u8]) -> Result<usize, SysError> {
    ram(|r| r.read(ino, offset, buf))
}

pub fn write(id: FileId, offset: usize, bytes: &[u8]) -> Result<usize, SysError> {
    match id {
        FileId::Ram(i) => {
            let n = ram(|r| r.write(i, offset, bytes))?;
            crate::shm::write_through(i, offset, &bytes[..n]);
            Ok(n)
        }
        FileId::Disk(i) => {
            let mut done = 0;
            while done < bytes.len() {
                let end = (done + DISK_CHUNK).min(bytes.len());
                let n = match disk(|d| d.write(i, (offset + done) as u64, &bytes[done..end])) {
                    Ok(n) => n,
                    Err(e) if done == 0 => return Err(e),
                    Err(_) => break,
                };
                done += n;
                if done < end {
                    break;
                }
                let_interrupts_in();
            }
            Ok(done)
        }
        FileId::Proc(p) => crate::procfs::write(p, bytes),
        FileId::Dev(d) => dev_write(d, bytes),
    }
}

/// 시스템 호출은 인터럽트가 꺼진 채로 돌아요. 큰 디스크 일을 하는 동안 조각 사이에 잠깐 켜서
/// 키 입력과 타이머가 밀리지 않게 해요(`sti; nop; cli`의 nop 자리에서 밀린 인터럽트가 처리돼요).
fn let_interrupts_in() {
    if !crate::lock::interrupts_enabled() {
        unsafe { core::arch::asm!("sti", "nop", "cli", options(nomem, nostack)) };
    }
}

pub fn set_size(id: FileId, len: u64) -> Result<(), SysError> {
    match id {
        FileId::Ram(i) => {
            ram(|r| r.set_size(i, len as usize))?;
            crate::shm::truncate(i, len as usize);
            Ok(())
        }
        FileId::Disk(i) => disk(|d| d.set_size(i, len)),
        FileId::Dev(_) => Ok(()),
        FileId::Proc(_) => Err(SysError::Perm),
    }
}

/// 옛 이름(O_TRUNC)
pub fn truncate(id: FileId) -> Result<(), SysError> {
    set_size(id, 0)
}

/// 열린 파일이 하나 생겼어요/없어졌어요(지운 파일을 닫을 때까지 남겨 두려고 세요).
pub fn opened(id: FileId) {
    match id {
        FileId::Ram(i) => {
            if let Some(r) = FS.lock().as_mut() {
                r.opened(i);
            }
        }
        FileId::Disk(i) => {
            if let Some(d) = DISK.lock().as_mut() {
                d.opened(i);
            }
        }
        _ => {}
    }
}

pub fn closed(id: FileId) {
    match id {
        FileId::Ram(i) => {
            if let Some(r) = FS.lock().as_mut() {
                r.closed(i);
            }
        }
        FileId::Disk(i) => {
            if let Some(d) = DISK.lock().as_mut() {
                d.closed(i);
            }
        }
        _ => {}
    }
}

pub fn touch_atime(id: FileId) {
    if let FileId::Ram(i) = id {
        if let Some(r) = FS.lock().as_mut() {
            r.touch_atime(i);
        }
    }
}

// ---------------------------------------------------------------------------
// df, sync, format, shutdown
// ---------------------------------------------------------------------------

/// df 한 줄 (사용자 라이브러리의 FsStat과 모양이 같아요)
#[repr(C)]
pub struct FsStat {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub total_files: u64,
    pub used_files: u64,
    pub block_size: u64,
    /// 1이면 디스크(재부팅해도 남음), 0이면 램디스크
    pub persistent: u64,
}

/// 리눅스 statfs의 f_type 값
pub const RAMFS_MAGIC: u64 = 0x858458f6;
pub const MYFS_MAGIC: u64 = 0x4d59_4f53; // "MYOS"
pub const PROC_MAGIC: u64 = 0x9fa0;
pub const DEVFS_MAGIC: u64 = 0x1373;

pub fn statfs_id(id: FileId) -> Result<(u64, FsStat), SysError> {
    let empty = |magic| Ok((magic, FsStat { total_bytes: 0, used_bytes: 0, total_files: 0, used_files: 0, block_size: 4096, persistent: 0 }));
    match id {
        FileId::Ram(_) => ram(|r| {
            let (used, files, limit) = r.usage();
            Ok((RAMFS_MAGIC, FsStat {
                total_bytes: limit as u64,
                used_bytes: used as u64,
                total_files: 65536,
                used_files: files as u64,
                block_size: 4096,
                persistent: 0,
            }))
        }),
        FileId::Disk(_) => disk(|d| {
            let s = d.stats()?;
            let bs = diskfs::BLOCK_SIZE as u64;
            Ok((MYFS_MAGIC, FsStat {
                total_bytes: s.total_blocks as u64 * bs,
                used_bytes: (s.total_blocks - s.free_blocks) as u64 * bs,
                total_files: s.inode_count as u64,
                used_files: (s.inode_count - s.free_inodes) as u64,
                block_size: bs,
                persistent: 1,
            }))
        }),
        FileId::Proc(_) => empty(PROC_MAGIC),
        FileId::Dev(_) => empty(DEVFS_MAGIC),
    }
}

/// path가 속한 파일 시스템의 사용량
pub fn stat(path: &str) -> Result<FsStat, SysError> {
    statfs_id(lookup(path)?).map(|(_, s)| s)
}

pub fn sync() -> Result<(), SysError> {
    match DISK.lock().as_ref() {
        Some(d) => d.sync(),
        None => Ok(()),
    }
}

/// /disk를 모두 지우고 새로 포맷해요. 디스크 파일을 열어 둔 프로세스가 있으면 거절해요.
pub fn format_disk() -> Result<(), SysError> {
    if crate::scheduler::any_task(|t| t.files.lock().fds.iter().flatten().any(|h| h.is_disk_file())) {
        return Err(SysError::Busy);
    }
    let mut guard = DISK.lock();
    let old = guard.take().ok_or(SysError::NotFound)?;
    match old.reformat() {
        Ok(fresh) => {
            *guard = Some(fresh);
            Ok(())
        }
        Err(e) => Err(e),
    }
}

pub fn unmount_all() -> Result<(), SysError> {
    match DISK.lock().as_mut() {
        Some(d) => d.unmount(),
        None => Ok(()),
    }
}

/// /proc/mounts의 줄들
pub fn mounts_text() -> String {
    let mut s = String::from(
        "rootfs / ramfs rw,relatime 0 0\nproc /proc proc rw,nosuid,nodev,noexec,relatime 0 0\ndevfs /dev devtmpfs rw,nosuid,relatime 0 0\n",
    );
    if DISK.lock().is_some() {
        s.push_str("/dev/hdb /disk myfs rw,relatime 0 0\n");
    }
    s
}

// ---------------------------------------------------------------------------
// /dev
// ---------------------------------------------------------------------------

pub const DEV_ROOT: u16 = 0;
pub const DEV_NULL: u16 = 1;
pub const DEV_ZERO: u16 = 2;
pub const DEV_FULL: u16 = 3;
pub const DEV_RANDOM: u16 = 4;
pub const DEV_URANDOM: u16 = 5;
pub const DEV_TTY: u16 = 6;
pub const DEV_CONSOLE: u16 = 7;
pub const DEV_TTY1: u16 = 8;
pub const DEV_KMSG: u16 = 9;
pub const DEV_HDB: u16 = 10;
pub const DEV_PTS: u16 = 11;
pub const DEV_SHM: u16 = 12;
pub const DEV_TTYS0: u16 = 13;
/// (20단계) /dev/ptmx(새 가상 터미널)와 /dev/pts/N(번호 = DEV_PTS_BASE + N)
pub const DEV_PTMX: u16 = 14;
pub const DEV_PTS_BASE: u16 = 0x4000;
const DEV_STDIN: u16 = 20;
const DEV_STDOUT: u16 = 21;
const DEV_STDERR: u16 = 22;
const DEV_FD: u16 = 23;
/// (20단계) /dev/log -> /run/log: syslog 소켓. /dev에는 새 파일을 못 만들어서, systemd처럼 /run을 가리켜요.
const DEV_LOG: u16 = 24;

/// (번호, 이름, 종류와 권한, 장치 번호)
const DEV_TABLE: &[(u16, &str, u32, u64)] = &[
    (DEV_NULL, "null", S_IFCHR | 0o666, 0x103),
    (DEV_ZERO, "zero", S_IFCHR | 0o666, 0x105),
    (DEV_FULL, "full", S_IFCHR | 0o666, 0x107),
    (DEV_RANDOM, "random", S_IFCHR | 0o666, 0x108),
    (DEV_URANDOM, "urandom", S_IFCHR | 0o666, 0x109),
    (DEV_KMSG, "kmsg", S_IFCHR | 0o644, 0x10b),
    (DEV_TTY, "tty", S_IFCHR | 0o666, 0x500),
    (DEV_CONSOLE, "console", S_IFCHR | 0o600, 0x501),
    (DEV_TTY1, "tty1", S_IFCHR | 0o620, 0x401),
    (DEV_TTYS0, "ttyS0", S_IFCHR | 0o660, 0x440),
    (DEV_HDB, "hdb", S_IFBLK | 0o660, 0x340),
    (DEV_PTS, "pts", S_IFDIR | 0o755, 0),
    (DEV_PTMX, "ptmx", S_IFCHR | 0o666, 0x502),
    // (27단계) /dev/shm -> /run/shm: musl의 sem_open과 shm_open이 여기에 파일을 만들어요(램디스크라 MAP_SHARED가 돼요).
    (DEV_SHM, "shm", S_IFLNK | 0o777, 0),
    (DEV_STDIN, "stdin", S_IFLNK | 0o777, 0),
    (DEV_STDOUT, "stdout", S_IFLNK | 0o777, 0),
    (DEV_STDERR, "stderr", S_IFLNK | 0o777, 0),
    (DEV_FD, "fd", S_IFLNK | 0o777, 0),
    (DEV_LOG, "log", S_IFLNK | 0o777, 0),
];

/// 터미널 장치인가요? (열면 키보드+화면 핸들이 돼요)
pub fn dev_is_tty(d: u16) -> bool {
    matches!(d, DEV_TTY | DEV_CONSOLE | DEV_TTY1 | DEV_TTYS0)
}

/// (20단계) /dev/pts/N이면 그 pty
pub fn dev_pty(d: u16) -> Option<alloc::sync::Arc<crate::tty::Terminal>> {
    if d >= DEV_PTS_BASE {
        crate::pty::get((d - DEV_PTS_BASE) as usize)
    } else {
        None
    }
}

fn dev_lookup(dir: u16, name: &str) -> Result<u16, SysError> {
    if dir == DEV_PTS {
        if name == "ptmx" {
            return Ok(DEV_PTMX);
        }
        let n: usize = name.parse().map_err(|_| SysError::NotFound)?;
        return match crate::pty::get(n) {
            Some(_) => Ok(DEV_PTS_BASE + n as u16),
            None => Err(SysError::NotFound),
        };
    }
    if dir != DEV_ROOT {
        return Err(if dir == DEV_PTS { SysError::NotFound } else { SysError::NotDir });
    }
    DEV_TABLE.iter().find(|e| e.1 == name).map(|e| e.0).ok_or(SysError::NotFound)
}

fn dev_meta(d: u16) -> Result<Meta, SysError> {
    let boot = crate::procfs::boot_time();
    if d >= DEV_PTS_BASE {
        let t = dev_pty(d).ok_or(SysError::NotFound)?;
        let n = (d - DEV_PTS_BASE) as u64;
        return Ok(Meta {
            mode: S_IFCHR | t.mode.load(core::sync::atomic::Ordering::SeqCst),
            uid: t.owner.load(core::sync::atomic::Ordering::SeqCst),
            gid: t.group.load(core::sync::atomic::Ordering::SeqCst),
            nlink: 1,
            size: 0,
            atime: boot,
            mtime: boot,
            ctime: boot,
            rdev: (136 << 8) | (n & 0xff) | ((n & !0xff) << 12),
            blocks: 0,
            blksize: 4096,
            ino: 3 + n,
            dev: DEV_DEV + 1,
        });
    }
    let (mode, rdev) = if d == DEV_ROOT {
        (S_IFDIR | 0o755, 0)
    } else {
        let e = DEV_TABLE.iter().find(|e| e.0 == d).ok_or(SysError::NotFound)?;
        (e.2, e.3)
    };
    let gid = match d {
        DEV_TTY1 | DEV_TTY | DEV_TTYS0 => 5, // tty 그룹
        DEV_HDB => 6,                         // disk 그룹
        _ => 0,
    };
    Ok(Meta {
        mode,
        uid: 0,
        gid,
        nlink: if mode & S_IFMT == S_IFDIR { 2 } else { 1 },
        size: 0,
        atime: boot,
        mtime: boot,
        ctime: boot,
        rdev,
        blocks: 0,
        blksize: 4096,
        ino: 1000 + d as u64,
        dev: DEV_DEV,
    })
}

fn dev_readdir(d: u16) -> Result<Vec<DirEnt>, SysError> {
    match d {
        DEV_ROOT => Ok(DEV_TABLE
            .iter()
            .map(|e| DirEnt { name: String::from(e.1), ino: 1000 + e.0 as u64, mode: e.2 & S_IFMT })
            .collect()),
        DEV_PTS => {
            let mut v: Vec<DirEnt> = crate::pty::list()
                .into_iter()
                .map(|n| DirEnt { name: alloc::format!("{}", n), ino: 3 + n as u64, mode: S_IFCHR })
                .collect();
            v.insert(0, DirEnt { name: String::from("ptmx"), ino: 2, mode: S_IFCHR });
            Ok(v)
        }
        _ => Err(SysError::NotDir),
    }
}

fn dev_readlink(d: u16) -> Result<String, SysError> {
    match d {
        DEV_STDIN => Ok(String::from("/proc/self/fd/0")),
        DEV_STDOUT => Ok(String::from("/proc/self/fd/1")),
        DEV_STDERR => Ok(String::from("/proc/self/fd/2")),
        DEV_FD => Ok(String::from("/proc/self/fd")),
        DEV_LOG => Ok(String::from("/run/log")),
        DEV_SHM => Ok(String::from("/run/shm")),
        _ => Err(SysError::Invalid),
    }
}

fn dev_read(d: u16, buf: &mut [u8]) -> Result<usize, SysError> {
    match d {
        DEV_NULL => Ok(0),
        DEV_ZERO | DEV_FULL => {
            buf.fill(0);
            Ok(buf.len())
        }
        DEV_RANDOM | DEV_URANDOM => {
            crate::random::fill(buf);
            Ok(buf.len())
        }
        DEV_KMSG => Ok(0),
        DEV_ROOT | DEV_PTS => Err(SysError::IsDir),
        _ => Err(SysError::NoDevice),
    }
}

fn dev_write(d: u16, bytes: &[u8]) -> Result<usize, SysError> {
    match d {
        DEV_NULL | DEV_ZERO | DEV_RANDOM | DEV_URANDOM => Ok(bytes.len()),
        DEV_FULL => Err(SysError::NoSpace),
        DEV_KMSG => {
            crate::klog::push(&String::from_utf8_lossy(bytes));
            Ok(bytes.len())
        }
        _ => Err(SysError::NoDevice),
    }
}
