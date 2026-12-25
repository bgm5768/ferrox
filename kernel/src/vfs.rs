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
    /// 목록에서의 자리표(1부터, 뒤로 갈수록 커요). 다른 이름을 지우거나 더해도 안 바뀌어요. 0이면 readdir이 채워요.
    pub at: u64,
}

/// 열린 파일이 가리키는 것
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileId {
    Ram(usize),
    /// (32단계) (디스크 칸, 아이노드)
    Disk(u8, u32),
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
    /// (38단계) 정책(프로세스별 권한). 붙이면 fork·스레드·exec가 그대로 물려받고 뗄 수 없어요.
    pub policy: Option<alloc::sync::Arc<crate::policy::Layers>>,
    /// (43단계) chroot로 바꾼 루트. None이면 진짜 루트예요. fork·스레드·exec가 그대로 물려받아요.
    pub root: Option<alloc::sync::Arc<Chroot>>,
    /// (50단계) 되돌리기 기록의 손잡이. 정책처럼 물려받고 뗄 수 없어요.
    pub undo: Option<alloc::sync::Arc<crate::undo::Handle>>,
    /// (53단계) 호스트가 vsock으로 시킨 명령의 번호(0이면 호스트가 시킨 게 아니에요). 커널(hostctl.rs)만 정하고,
    /// fork·exec·setuid가 그대로 물려받아요. 바꾸는 시스템 호출은 없어요. 시간이 다 되면 이 번호로 모두 끝내요.
    pub job: u64,
}

/// (43단계) chroot로 바꾼 루트: 그 디렉터리와 진짜 루트에서 본 경로(/proc/PID/root, 기록용)
///
/// (43단계 점검) 열린 디렉터리처럼 아이노드를 붙잡고 있어요(opened). 안 그러면 밖에서 그 디렉터리를 지운 뒤 같은
/// 번호로 만든 다른 디렉터리가 이 프로세스들의 루트가 돼요.
#[derive(Debug)]
pub struct Chroot {
    pub id: FileId,
    pub path: String,
}

impl Chroot {
    pub fn new(id: FileId, path: String) -> Chroot {
        opened(id);
        Chroot { id, path }
    }
}

/// 마지막 프로세스가 놓은 루트들. 자격(Cred)은 스케줄러 락 안에서 버려질 때가 많은데 거기서는 파일 시스템 락을
/// 잡을 수 없어요. 그래서 여기 적어만 두고, 다음에 파일을 닫거나 디스크를 내릴 때 진짜로 놓아요(release_roots).
static LEFT_ROOTS: IrqLock<Vec<FileId>> = IrqLock::new(Vec::new());
static LEFT_ANY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

impl Drop for Chroot {
    fn drop(&mut self) {
        LEFT_ROOTS.lock().push(self.id);
        LEFT_ANY.store(true, core::sync::atomic::Ordering::Release);
    }
}

/// 락을 하나도 쥐지 않은 곳에서만 불러요.
pub fn release_roots() {
    if LEFT_ANY.swap(false, core::sync::atomic::Ordering::Acquire) {
        let left = core::mem::take(&mut *LEFT_ROOTS.lock());
        for id in left {
            close_id(id);
        }
    }
}

impl Cred {
    pub const fn root() -> Cred {
        Cred { uid: 0, gid: 0, euid: 0, egid: 0, suid: 0, sgid: 0, groups: Vec::new(), umask: 0o022, policy: None, root: None, undo: None, job: 0 }
    }
    pub fn in_group(&self, gid: u32) -> bool {
        self.egid == gid || self.groups.contains(&gid)
    }
}

/// 지금 프로세스의 사용자 정보
pub fn cred() -> Cred {
    crate::scheduler::with_current(|t| t.cred.clone())
}

/// (43단계) 커널이 기억하는 경로(지금 디렉터리, 열린 디렉터리·파일의 경로, 실행 파일)는 모두 진짜 루트에서 본
/// "진짜 경로"예요. chroot한 프로세스가 준 경로(그 루트 안 기준)는 이것으로 진짜 경로로 바꿔요.
/// path는 "/"로 시작하는 경로예요(보통 canonical을 거친 것).
pub fn real_path_as(path: &str, c: &Cred) -> String {
    match &c.root {
        Some(r) if r.path != "/" => {
            if path == "/" || path.is_empty() {
                r.path.clone()
            } else {
                alloc::format!("{}{}", r.path, path)
            }
        }
        _ => String::from(path),
    }
}

pub fn real_path(path: &str) -> String {
    real_path_as(path, &cred())
}

/// (43단계) 진짜 경로를 c의 루트 안에서 본 경로로 바꿔요. 루트 밖이면 None이에요.
pub fn view_path_as(real: &str, c: &Cred) -> Option<String> {
    match &c.root {
        Some(r) if r.path != "/" => {
            if real == r.path {
                Some(String::from("/"))
            } else if real.starts_with(r.path.as_str()) && real.as_bytes().get(r.path.len()) == Some(&b'/') {
                Some(String::from(&real[r.path.len()..]))
            } else {
                None
            }
        }
        _ => Some(String::from(real)),
    }
}

pub fn view_path(real: &str) -> Option<String> {
    view_path_as(real, &cred())
}

/// (43단계) 지금 디렉터리를 이 프로세스의 루트 안에서 본 경로. 경로 풀기(path_at 등)는 이걸 바탕으로 해요.
/// chroot가 지금 디렉터리를 새 루트로 옮기고, 밖의 디렉터리로는 fchdir할 수 없어서 늘 루트 안이에요.
pub fn cwd() -> String {
    let (cwd, c) = crate::scheduler::with_current(|t| (t.cwd.clone(), t.cred.clone()));
    view_path_as(&cwd, &c).unwrap_or_else(|| String::from("/"))
}

/// (43단계) 진짜 경로를 진짜 루트에서 풀어요(권한은 지금 사용자 그대로). 닫을 때 inotify 알림,
/// 남이 연 디렉터리의 ".." 찾기처럼 기억해 둔 진짜 경로를 풀 때 써요.
pub fn walk_real(real: &str, follow_last: bool) -> Result<Walked, SysError> {
    let mut c = cred();
    c.root = None;
    walk_as(real, follow_last, &c)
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

/// (32단계) 블록 장치 하나. 부팅 때 찾은 순서대로 칸 번호(FileId::Disk의 첫 수)가 정해져요.
pub struct DiskSlot {
    /// /dev 아래 이름: virtio는 vda, vdb ..., ATA는 hdb, hdc
    pub name: String,
    pub model: String,
    pub size_bytes: u64,
    /// 리눅스 장치 번호(major << 8 | minor). stat의 st_dev, mountinfo에 나와요.
    pub devno: u64,
    /// 아직 마운트하지 않은 장치
    raw: Option<Disk>,
    /// 마운트한 MyFS
    pub fs: Option<DiskFs>,
    /// 읽기 전용으로 마운트했나요(mount -o ro, remount,ro)
    pub ro: bool,
    /// 이 칸을 가리키는 마운트 수
    mounts: u32,
    /// 장치 자체가 읽기 전용(virtio-blk RO)
    pub raw_ro: bool,
}

pub const MAX_DISKS: usize = 8;
pub static DISK: IrqLock<Vec<DiskSlot>> = IrqLock::named(&DISK_CLASS, Vec::new());

/// (32단계) 마운트 표 한 줄
#[derive(Clone)]
pub struct Mount {
    pub id: u32,
    pub parent: u32,
    /// 붙은 자리. None이면 루트(/)
    pub at: Option<FileId>,
    /// 붙은 자리에 닿으면 건너갈 곳
    pub root: FileId,
    pub path: String,
    pub fstype: &'static str,
    pub source: String,
    pub ro: bool,
    /// tmpfs면 내릴 때 안의 파일을 모두 지워요.
    pub tmpfs: bool,
    /// mountinfo의 넷째 칸: bind면 원래 파일 시스템 안의 경로
    pub bind_root: String,
    /// (48단계) 이 마운트가 보여 주는 tmpfs(그 뿌리 아이노드). bind나 다른 이름 공간의 사본도 같은 값이에요.
    /// 같은 값이 어느 표에도 남지 않을 때 그 tmpfs를 지워요.
    pub sb: Option<usize>,
    /// (46단계) 이 마운트로 닿은 파일은 setuid·setgid 비트를 보지 않아요.
    pub nosuid: bool,
}

/// 처음 마운트 이름 공간의 표
static INIT_MOUNTS: IrqLock<Vec<Mount>> = IrqLock::new(Vec::new());

/// (48단계) 지금 태스크의 마운트 표. 이름 공간(ns.rs)이 따로 없으면 처음 표예요.
struct Mounts;
static MOUNTS: Mounts = Mounts;

impl Mounts {
    fn lock(&self) -> crate::lock::IrqLockGuard<'static, Vec<Mount>> {
        match crate::ns::current_mounts() {
            Some(n) => n.table.lock(),
            None => INIT_MOUNTS.lock(),
        }
    }
}
static NEXT_MOUNT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(21);

pub(crate) fn ram<R>(f: impl FnOnce(&mut fs::FileSystem) -> Result<R, SysError>) -> Result<R, SysError> {
    f(FS.lock().as_mut().unwrap())
}

/// (45단계 점검) 램디스크 파일을 키우는 일. 메모리가 모자라면 노는 파일 페이지(shm.rs)를 돌려받고 한 번 더 해 봐요.
fn with_room<R>(mut f: impl FnMut(&mut fs::FileSystem) -> Result<R, SysError>) -> Result<R, SysError> {
    match ram(&mut f) {
        Err(SysError::NoSpace) if crate::shm::reclaim(usize::MAX) > 0 => ram(f),
        r => r,
    }
}

pub(crate) fn disk<R>(slot: u8, f: impl FnOnce(&mut DiskFs) -> Result<R, SysError>) -> Result<R, SysError> {
    let mut g = DISK.lock();
    let s = g.get_mut(slot as usize).ok_or(SysError::NotFound)?;
    f(s.fs.as_mut().ok_or(SysError::NotFound)?)
}

/// 쓰는 일 앞에서: 읽기 전용으로 마운트한 디스크면 EROFS
pub(crate) fn writable(id: FileId) -> Result<(), SysError> {
    if let FileId::Disk(s, _) = id {
        if DISK.lock().get(s as usize).is_some_and(|d| d.ro) {
            return Err(SysError::ReadOnly);
        }
    }
    Ok(())
}

/// (50단계) 읽기 전용으로 마운트한 디스크 칸인가요
pub fn disk_is_ro(slot: u8) -> bool {
    DISK.lock().get(slot as usize).is_some_and(|d| d.ro)
}

/// 디스크 칸의 장치 번호
pub fn disk_devno(slot: u8) -> u64 {
    DISK.lock().get(slot as usize).map(|d| d.devno).unwrap_or(DEV_DISK)
}

fn add_mount(at: Option<FileId>, root: FileId, path: &str, fstype: &'static str, source: &str, ro: bool, tmpfs: bool) {
    let mut t = MOUNTS.lock();
    // 부모: 이 경로를 품은 마운트 중 가장 나중 것
    let parent = t
        .iter()
        .rev()
        .find(|m| m.path == "/" || path.starts_with(&alloc::format!("{}/", m.path)))
        .map(|m| m.id)
        .unwrap_or(1);
    let id = if at.is_none() && t.is_empty() { 20 } else { NEXT_MOUNT.fetch_add(1, core::sync::atomic::Ordering::Relaxed) };
    t.push(Mount { id, parent: if at.is_none() { 1 } else { parent }, at, root, path: String::from(path), fstype, source: String::from(source), ro, tmpfs, bind_root: String::from("/"), sb: match root {
        FileId::Ram(d) if tmpfs => Some(d),
        _ => None,
    }, nosuid: false });
}

/// 램디스크를 푼 뒤 한 번: 루트(램디스크)와 /proc, /dev를 붙여요.
pub fn mount_virtual() {
    add_mount(None, FileId::Ram(fs::ROOT), "/", "rootfs", "rootfs", false, false);
    if let Ok(p) = ram(|r| r.lookup(fs::ROOT, "proc")) {
        add_mount(Some(FileId::Ram(p)), FileId::Proc(crate::procfs::ProcId::ROOT), "/proc", "proc", "proc", false, false);
    }
    if let Ok(d) = ram(|r| r.lookup(fs::ROOT, "dev")) {
        add_mount(Some(FileId::Ram(d)), FileId::Dev(DEV_ROOT), "/dev", "devtmpfs", "devtmpfs", false, false);
    }
    // (36단계) /sys
    if let Ok(d) = ram(|r| r.lookup(fs::ROOT, "sys")) {
        add_mount(Some(FileId::Ram(d)), FileId::Proc(crate::procfs::SYSFS_ROOT), "/sys", "sysfs", "sysfs", false, false);
    }
}

/// (32단계) 블록 장치를 모두 찾아 칸에 넣어요. virtio-blk(명령줄의 virtio-mmio, 그다음 PCI), 그다음 ATA.
/// ATA는 주 IDE 버스의 슬레이브(QEMU의 -drive index=1)와 보조 버스의 마스터(index=2)를 봐요(index=0은 부팅 디스크).
pub fn probe_disks(pci: &[crate::pci::Device]) -> usize {
    let mmio = crate::virtio::mmio_devices(crate::pvh::cmdline());
    let mut found: Vec<(String, u64, Disk)> = Vec::new();
    let mut vd = 0u64;
    for d in crate::virtio_blk::probe_all(&mmio, pci) {
        let name = alloc::format!("vd{}", (b'a' + vd as u8) as char);
        found.push((name, (254 << 8) | (vd * 16), Disk::virtio(d)));
        vd += 1;
    }
    for (bus, slave, place, name, devno) in
        [(Bus::Primary, false, "primary master", "hda", 0x300u64), (Bus::Primary, true, "primary slave", "hdb", 0x340), (Bus::Secondary, false, "secondary master", "hdc", 0x1600)]
    {
        match AtaDisk::probe(bus, slave) {
            Ok(disk) => {
                let disk = Disk::ata(disk, place);
                // 첫 자리는 보통 켜진 디스크 이미지예요. CD로 켰을 때처럼 사용자의 데이터 디스크(MyFS거나 빈 디스크)일 때만 써요.
                if name != "hda" || crate::diskfs::usable(&disk) {
                    found.push((String::from(name), devno, disk.with_dma(bus, pci))); // (54단계)
                } else {
                    crate::serial_println!("[disk] {} 자리: 켜진 디스크이거나 다른 것이 들어 있어서 쓰지 않아요", place);
                }
            }
            // (44단계) 없는 자리(CD 자리 포함)는 ferrox.verbose=1일 때만 알려요. 디스크가 있는데 못 읽은 것은 늘 알려요.
            Err(e) => if !matches!(e, crate::ata::AtaError::NoDevice | crate::ata::AtaError::NotAta) || crate::pvh::cmdline_flag("ferrox.verbose") { crate::serial_println!("[disk] {} 자리: {:?}", place, e) },
        }
    }
    let mut g = DISK.lock();
    for (name, devno, d) in found.into_iter().take(MAX_DISKS) {
        let raw_ro = d.read_only();
        g.push(DiskSlot { name, model: d.model.clone(), size_bytes: d.size_bytes(), devno, raw: Some(d), fs: None, ro: false, mounts: 0, raw_ro });
    }
    g.len()
}

/// 이름(vda, /dev/vda)으로 칸 찾기
fn slot_by_name(name: &str) -> Option<u8> {
    let n = name.strip_prefix("/dev/").unwrap_or(name);
    DISK.lock().iter().position(|d| d.name == n).map(|i| i as u8)
}

/// 칸의 MyFS를 마운트해요(이미 마운트했으면 그대로 써요). 칸의 루트 아이노드를 돌려줘요.
fn mount_slot(slot: u8, ro: bool, erase: bool) -> Result<(u32, Option<MountInfo>), SysError> {
    let r = mount_slot_in(slot, ro, erase)?;
    if r.1.is_some() && !disk_is_ro(slot) {
        crate::undo::adopt(slot, false); // (55단계) 디스크에 남은 되돌리기 기록을 되살려요.
    }
    Ok(r)
}

fn mount_slot_in(slot: u8, ro: bool, erase: bool) -> Result<(u32, Option<MountInfo>), SysError> {
    let mut g = DISK.lock();
    let s = g.get_mut(slot as usize).ok_or(SysError::NoDevice)?;
    if let Some(f) = s.fs.as_ref() {
        if erase {
            return Err(SysError::Busy);
        }
        s.mounts += 1;
        return Ok((f.root(), None));
    }
    let raw = s.raw.take().ok_or(SysError::NoDevice)?;
    let read_only_dev = raw.read_only();
    match DiskFs::mount(raw, ro || read_only_dev, erase) {
        Ok((f, info)) => {
            let root = f.root();
            s.fs = Some(f);
            s.ro = ro || read_only_dev;
            s.mounts = 1;
            Ok((root, Some(info)))
        }
        Err((e, raw)) => {
            s.raw = raw;
            if e == SysError::Invalid && !(ro || read_only_dev) {
                crate::serial_println!("[disk] {}: MyFS도 빈 디스크도 아니라서 건드리지 않았어요(지우고 쓰려면 mount -o format)", s.name);
            }
            Err(e)
        }
    }
}

/// 칸의 마운트 하나를 내려요. 마지막이면 깔끔하게 내리고(CLEAN) 장치로 돌려놔요.
fn unmount_slot(slot: u8, force: bool) -> Result<(), SysError> {
    let mut g = DISK.lock();
    let s = g.get_mut(slot as usize).ok_or(SysError::NoDevice)?;
    if s.mounts > 1 {
        s.mounts -= 1;
        return Ok(());
    }
    let busy = s.fs.as_ref().is_some_and(|f| f.has_open_files());
    if busy && !force {
        return Err(SysError::Busy);
    }
    let mut f = s.fs.take().ok_or(SysError::Invalid)?;
    if !s.ro {
        if let Err(e) = f.unmount() {
            s.fs = Some(f); // (54단계) 못 내보낸 내용이 있을 수 있으니 붙인 채로 둬요.
            return Err(e);
        }
    }
    s.raw = Some(f.into_disk());
    s.mounts = 0;
    s.ro = false;
    Ok(())
}

/// 부팅할 때 한 번: (32단계) 명령줄 root=/dev/vda면 그 디스크를 루트(/)로 붙여요.
/// 램디스크에 붙어 있던 /proc과 /dev는 디스크의 /proc, /dev로 옮기고, /run에는 tmpfs를 붙여요
/// (MAP_SHARED 공유 메모리와 /run/log 소켓은 램디스크에 있어야 해요).
pub fn mount_root(dev: &str, ro: bool) -> Result<(String, Option<MountInfo>), SysError> {
    let slot = slot_by_name(dev).ok_or(SysError::NoDevice)?;
    let (root, info) = mount_slot(slot, ro, false)?;
    let source = alloc::format!("/dev/{}", DISK.lock()[slot as usize].name);
    {
        let mut t = MOUNTS.lock();
        t.retain(|m| m.at.is_none());
        let m = &mut t[0];
        m.root = FileId::Disk(slot, root);
        m.fstype = "myfs";
        m.source = source.clone();
        m.ro = ro;
    }
    for (name, target, fstype) in [
        ("proc", FileId::Proc(crate::procfs::ProcId::ROOT), "proc"),
        ("dev", FileId::Dev(DEV_ROOT), "devtmpfs"),
        ("sys", FileId::Proc(crate::procfs::SYSFS_ROOT), "sysfs"),
    ] {
        if let Ok(i) = disk(slot, |d| d.lookup(root, name)) {
            add_mount(Some(FileId::Disk(slot, i)), target, &alloc::format!("/{}", name), fstype, fstype, false, false);
        } else {
            crate::serial_println!("[disk] root has no /{}", name);
        }
    }
    // /tmp도 tmpfs예요: 디스크를 덜 닳게 하고, MAP_SHARED(램디스크 파일만 돼요)를 쓰는 프로그램이 /tmp에 파일을 둬요.
    for (path, mode) in [("/run", 0o755), ("/tmp", 0o1777)] {
        if let Ok(at) = boot_lookup(path) {
            let t = ram(|r| Ok(r.new_detached_dir(mode, 0, 0)))?;
            add_mount(Some(at), FileId::Ram(t), path, "tmpfs", "tmpfs", false, true);
            if path == "/run" {
                let _ = ram(|r| r.mkdir(t, "shm", 0o1777, 0, 0));
            }
        }
    }
    Ok((source, info))
}

/// 부팅 때(스케줄러 전): root로 경로 풀기
fn boot_lookup(path: &str) -> Result<FileId, SysError> {
    walk_as(path, true, &Cred::root()).map(|w| w.id)
}

/// 부팅할 때 한 번: 루트로 쓰지 않은 첫 디스크를 /disk에 붙여요(없으면 Err). 다른 것이 든 디스크는 건너뛰고 이름을 foreign에 적어요.
pub fn mount_data_disk(foreign: &mut Vec<String>) -> Result<(String, u64, MountInfo), SysError> {
    let free: Vec<(u8, String)> = DISK.lock().iter().enumerate().filter(|(_, d)| d.fs.is_none() && d.raw.is_some()).map(|(i, d)| (i as u8, d.name.clone())).collect();
    let mut found = Err(SysError::NotFound);
    for (slot, name) in free {
        found = mount_slot(slot, false, false).map(|m| (slot, m));
        match found {
            Err(SysError::Invalid) => foreign.push(name),
            _ => break,
        }
    }
    let (slot, (root, info)) = found?;
    let info = info.ok_or(SysError::Busy)?;
    let at = match boot_lookup(MOUNT_POINT) {
        Ok(i) => i,
        Err(_) => {
            // 램디스크 루트면 /disk를 만들어요.
            match root_id() {
                FileId::Ram(r) => FileId::Ram(ram(|x| x.mkdir(r, "disk", 0o755, 0, 0))?),
                FileId::Disk(s, r) => FileId::Disk(s, disk(s, |x| x.mkdir(r, "disk", 0o755, 0, 0))?),
                _ => return Err(SysError::NotFound),
            }
        }
    };
    let (name, model, bytes) = {
        let g = DISK.lock();
        let d = &g[slot as usize];
        (d.name.clone(), d.model.clone(), d.size_bytes)
    };
    add_mount(Some(at), FileId::Disk(slot, root), MOUNT_POINT, "myfs", &alloc::format!("/dev/{}", name), false, false);
    Ok((model, bytes, info))
}

/// 마운트 자리에 닿으면 그 파일 시스템의 루트로 바꿔요(겹쳐 붙였으면 맨 위까지).
fn cross(id: FileId) -> FileId {
    let t = MOUNTS.lock();
    let mut id = id;
    for _ in 0..16 {
        match t.iter().rev().find(|m| m.at == Some(id)) {
            Some(m) => id = m.root,
            None => break,
        }
    }
    id
}

/// 지금 루트(/)
pub fn root_id() -> FileId {
    MOUNTS.lock().first().map(|m| m.root).unwrap_or(FileId::Ram(fs::ROOT))
}

// ---------------------------------------------------------------------------
// (32단계) mount(2), umount2(2)
// ---------------------------------------------------------------------------

pub const MS_RDONLY: u64 = 1;
pub const MS_NOSUID: u64 = 2;
pub const MS_REMOUNT: u64 = 32;
pub const MS_BIND: u64 = 4096;
pub const MS_MOVE: u64 = 8192;
/// 나눠 보기(propagation) 깃발들. (48단계) 이 커널의 마운트는 늘 private예요: private·slave는 이미 그러니 받고,
/// shared·unbindable은 지킬 수 없으니 EINVAL이에요.
const MS_PROPAGATION: u64 = (1 << 17) | (1 << 18) | (1 << 19) | (1 << 20);
const MS_UNBINDABLE: u64 = 1 << 17;
const MS_SHARED: u64 = 1 << 20;
pub const MNT_FORCE: u64 = 1;
pub const MNT_DETACH: u64 = 2;

/// 옵션 문자열(mode=1777,size=...)에서 값 하나
fn opt<'a>(data: &'a str, key: &str) -> Option<&'a str> {
    data.split(',').find_map(|o| o.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
}

/// 경로를 품은 마운트 가운데 가장 안쪽(나중) 것
fn mount_of_path(path: &str) -> Option<Mount> {
    let t = MOUNTS.lock();
    t.iter()
        .rev()
        .filter(|m| m.path == "/" || path == m.path || path.starts_with(&alloc::format!("{}/", m.path)))
        .max_by_key(|m| m.path.len())
        .cloned()
}

/// (46단계) 이 프로그램은 nosuid 마운트로 닿나요? 어디인지 모르겠으면 그런 마운트가 하나라도 있을 때 그렇다고 봐요.
pub fn on_nosuid(path: &str) -> bool {
    if !MOUNTS.lock().iter().any(|m| m.nosuid) {
        return false;
    }
    canonical(path).ok().and_then(|p| mount_of_path(&p)).is_none_or(|m| m.nosuid)
}

/// mount(2). root만 불러요(linux.rs가 확인). target은 절대 경로.
pub fn do_mount(source: Option<&str>, target: &str, fstype: Option<&str>, flags: u64, data: &str) -> Result<(), SysError> {
    let canon = canonical(target)?;
    mount_inner(source, target, fstype, flags, data)?;
    // 전파 방식만 바꾸는 부름은 그대로 두고, bind는 원래 마운트의 것을 물려받아요(remount로 바꿔요). 리눅스와 같아요.
    let keeps = flags & MS_REMOUNT == 0 && (flags & MS_BIND != 0 || flags & MS_PROPAGATION != 0 && fstype.is_none_or(|f| f.is_empty()));
    if let Some(m) = MOUNTS.lock().iter_mut().rev().find(|m| m.path == canon).filter(|_| !keeps) {
        m.nosuid = flags & MS_NOSUID != 0;
    }
    Ok(())
}

fn mount_inner(source: Option<&str>, target: &str, fstype: Option<&str>, flags: u64, data: &str) -> Result<(), SysError> {
    let at = lookup(target)?;
    let canon = canonical(target)?;
    let ro = flags & MS_RDONLY != 0 || data.split(',').any(|o| o == "ro");
    if flags & MS_REMOUNT != 0 {
        if ro {
            flush_pages(); // (54단계)
        }
        let mut t = MOUNTS.lock();
        let m = t.iter_mut().rev().find(|m| m.path == canon).ok_or(SysError::Invalid)?;
        let FileId::Disk(slot, _) = m.root else {
            // 램 파일 시스템(tmpfs, 램디스크 루트)은 읽기 전용으로 못 바꿔요. 바꿀 것이 없으면 그냥 받아요.
            return if ro { Err(SysError::Invalid) } else { Ok(()) };
        };
        drop(t);
        // (54단계) 쓰려고 열어 둔 파일이 있으면 거절해요(리눅스처럼 EBUSY). 안 그러면 쓰던 프로그램이 도중에 막혀요.
        let writer = |h: &crate::task::Fd| matches!(h.handle, crate::task::Handle::File { file: FileId::Disk(s, _), writable: true } if s == slot);
        if ro && !disk_is_ro(slot) && crate::scheduler::any_task(|t| t.files.lock().fds.iter().flatten().any(writer)) {
            return Err(SysError::Busy);
        }
        {
            let mut g = DISK.lock();
            let d = g.get_mut(slot as usize).ok_or(SysError::NoDevice)?;
            if !ro && d.raw_ro {
                return Err(SysError::ReadOnly);
            }
            d.fs.as_mut().ok_or(SysError::Invalid)?.remount(ro)?;
            d.ro = ro;
        }
        if !ro {
            crate::undo::adopt(slot, false); // (55단계) 읽기 전용으로 붙였던 디스크의 기록
        }
        // (48단계) 디스크의 ro·rw는 그 디스크 전체의 것이라 모든 이름 공간의 표에 적어요.
        each_table(|t| {
            for m in t.iter_mut().filter(|m| matches!(m.root, FileId::Disk(s, _) if s == slot)) {
                m.ro = ro;
            }
        });
        return Ok(());
    }
    if flags & MS_MOVE != 0 {
        return Err(SysError::Invalid);
    }
    if flags & MS_BIND != 0 {
        let src_path = source.ok_or(SysError::Invalid)?;
        let src = lookup(src_path)?;
        if !meta(src)?.is_dir() || !meta(at)?.is_dir() {
            return Err(SysError::NotDir);
        }
        let src_canon = canonical(src_path)?;
        let owner = mount_of_path(&src_canon).ok_or(SysError::Invalid)?;
        let inner = if owner.path == "/" { src_canon.clone() } else { String::from(&src_canon[owner.path.len()..]) };
        if let FileId::Disk(slot, _) = src {
            if let Some(d) = DISK.lock().get_mut(slot as usize) {
                d.mounts += 1;
            }
        }
        add_mount(Some(at), src, &canon, owner.fstype, &owner.source, owner.ro, false);
        if let Some(m) = MOUNTS.lock().last_mut() {
            m.bind_root = if inner.is_empty() { String::from("/") } else { inner };
            m.sb = owner.sb;
            m.nosuid = owner.nosuid;
        }
        return Ok(());
    }
    if flags & MS_PROPAGATION != 0 && fstype.is_none_or(|f| f.is_empty()) {
        return if flags & (MS_SHARED | MS_UNBINDABLE) != 0 { Err(SysError::Invalid) } else { Ok(()) };
    }
    if !meta(at)?.is_dir() {
        return Err(SysError::NotDir);
    }
    match fstype.unwrap_or("") {
        "tmpfs" | "ramfs" => {
            let mode = opt(data, "mode").and_then(|m| u32::from_str_radix(m, 8).ok()).unwrap_or(0o1777) & 0o7777;
            let uid = opt(data, "uid").and_then(|v| v.parse().ok()).unwrap_or(0);
            let gid = opt(data, "gid").and_then(|v| v.parse().ok()).unwrap_or(0);
            if ro {
                return Err(SysError::Invalid);
            }
            let dir = ram(|r| Ok(r.new_detached_dir(mode, uid, gid)))?;
            let kind = if fstype == Some("ramfs") { "ramfs" } else { "tmpfs" };
            add_mount(Some(at), FileId::Ram(dir), &canon, kind, source.unwrap_or(kind), false, true);
            Ok(())
        }
        "proc" => {
            add_mount(Some(at), FileId::Proc(crate::procfs::ProcId::ROOT), &canon, "proc", source.unwrap_or("proc"), false, false);
            Ok(())
        }
        "sysfs" => {
            add_mount(Some(at), FileId::Proc(crate::procfs::SYSFS_ROOT), &canon, "sysfs", source.unwrap_or("sysfs"), false, false);
            Ok(())
        }
        "devtmpfs" | "devfs" => {
            add_mount(Some(at), FileId::Dev(DEV_ROOT), &canon, "devtmpfs", source.unwrap_or("devtmpfs"), false, false);
            Ok(())
        }
        "myfs" | "auto" | "" => {
            let src = source.ok_or(SysError::Invalid)?;
            let slot = match lookup(src) {
                Ok(id) => block_slot(id).ok_or(SysError::NotBlock)?,
                Err(e) => return Err(e),
            };
            {
                let g = DISK.lock();
                let d = &g[slot as usize];
                if d.fs.is_some() && d.ro != ro {
                    // 같은 디스크를 한쪽은 rw, 한쪽은 ro로는 못 붙여요(이 커널은 디스크마다 하나만 들고 있어요).
                    return Err(SysError::Busy);
                }
            }
            let (root, _) = mount_slot(slot, ro, data.split(',').any(|o| o == "format"))?;
            let ro = DISK.lock()[slot as usize].ro;
            let name = alloc::format!("/dev/{}", DISK.lock()[slot as usize].name);
            add_mount(Some(at), FileId::Disk(slot, root), &canon, "myfs", &name, ro, false);
            Ok(())
        }
        _ => Err(SysError::NoDevice),
    }
}

/// umount2(2)
pub fn do_umount(target: &str, flags: u64) -> Result<(), SysError> {
    crate::undo::deny_sealed("umount")?; // (50단계)
    release_roots(); // (43단계 점검) 끝난 chroot 때문에 EBUSY가 나지 않게요.
    drop_dead_turns();
    flush_pages();
    umount_flushed(target, flags)
}

/// 여기서부터는 큰 커널 잠금을 놓지 않아요(표에서 본 마운트를 옆에서 먼저 내리면 두 번 내리게 돼요).
fn umount_flushed(target: &str, flags: u64) -> Result<(), SysError> {
    let canon = canonical(target)?;
    let m = MOUNTS.lock().iter().rev().find(|m| m.path == canon).cloned().ok_or(SysError::Invalid)?;
    if m.at.is_none() {
        return Err(SysError::Busy);
    }
    let detach = flags & (MNT_DETACH | MNT_FORCE) != 0;
    // 아래에 다른 마운트가 붙어 있으면(MNT_DETACH가 아니면) EBUSY
    let children: Vec<Mount> = MOUNTS.lock().iter().filter(|c| c.parent == m.id).cloned().collect();
    if !children.is_empty() && !detach {
        return Err(SysError::Busy);
    }
    for c in children {
        let _ = umount_flushed(&c.path, MNT_DETACH);
    }
    if let FileId::Disk(slot, _) = m.root {
        // 같은 디스크의 다른 마운트(bind)가 남아 있으면 칸은 그대로 두고 수만 줄여요(unmount_slot).
        // (54단계) 쓰는 프로그램이 있어서 어차피 못 내리면 되돌리기 기록을 버리지 않아요.
        let (opens, mounts) = DISK.lock().get(slot as usize).map_or((0, 0), |d| (d.fs.as_ref().map_or(0, |f| f.open_count()), d.mounts));
        if !detach && mounts <= 1 && opens > crate::undo::pins(slot) {
            return Err(SysError::Busy);
        }
        if mounts <= 1 {
            crate::undo::leave_disk(slot, "umount")?; // (50단계) 남겨 둔 옛 파일을 놓아야 내릴 수 있어요.
        }
        if let Err(e) = unmount_slot(slot, detach) {
            crate::undo::adopt(slot, true); // (55단계) 못 내렸어요. 놓은 기록을 도로 챙겨요.
            return Err(e);
        }
    }
    MOUNTS.lock().retain(|x| x.id != m.id);
    drop_tmpfs(m.sb);
    Ok(())
}

// ---- (48단계) 마운트 이름 공간(ns.rs) ----------------------------------------------------------

/// 살아 있는 모든 마운트 표(처음 것과 이름 공간들)
fn each_table(mut f: impl FnMut(&mut Vec<Mount>)) {
    f(&mut INIT_MOUNTS.lock());
    for n in crate::ns::mount_tables() {
        f(&mut n.table.lock());
    }
}

/// 어느 표에든 이런 마운트가 있나요?
fn any_mount(want: impl Fn(&Mount) -> bool) -> bool {
    let mut hit = false;
    each_table(|t| hit = hit || t.iter().any(&want));
    hit
}

/// 이 tmpfs를 보여 주는 마운트가 어느 표에도 없으면 안의 파일을 모두 지워요.
fn drop_tmpfs(sb: Option<usize>) {
    let Some(dir) = sb else { return };
    if any_mount(|m| m.sb == Some(dir)) {
        return;
    }
    let _ = ram(|r| {
        r.remove_tree(dir);
        Ok(())
    });
}

/// 새 마운트 이름 공간이 쓸, 지금 표의 사본. 번호는 새로 매기고, 디스크는 마운트 수를 하나씩 늘려요.
pub fn copy_mounts() -> Vec<Mount> {
    let mut t = MOUNTS.lock().clone();
    let old: Vec<u32> = t.iter().map(|m| m.id).collect();
    for m in t.iter_mut() {
        m.id = NEXT_MOUNT.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    }
    let new: Vec<u32> = t.iter().map(|m| m.id).collect();
    for m in t.iter_mut() {
        if let Some(i) = old.iter().position(|o| *o == m.parent) {
            m.parent = new[i];
        }
    }
    let mut g = DISK.lock();
    for m in &t {
        if let FileId::Disk(s, _) = m.root {
            if let Some(d) = g.get_mut(s as usize) {
                d.mounts += 1;
            }
        }
    }
    t
}

/// 마운트 이름 공간의 마지막 하나가 사라졌어요: 그 표의 마운트를 모두 놓아요.
/// 누가 아직 파일을 열어 둔 디스크는 내리지 않고 저장만 해 둬요(다시 마운트하면 그대로 쓰고, 끌 때 깔끔히 내려요).
pub fn release_mounts(table: Vec<Mount>) {
    for m in table.iter().rev() {
        if let FileId::Disk(slot, _) = m.root {
            if unmount_slot(slot, false).is_err() {
                if let Some(d) = DISK.lock().get_mut(slot as usize) {
                    d.mounts = 0;
                    let ro = d.ro;
                    let _ = d.fs.as_mut().filter(|_| !ro).map(|f| f.sync());
                }
            }
        }
    }
    let mut done: Vec<usize> = Vec::new();
    for sb in table.iter().filter_map(|m| m.sb) {
        if !done.contains(&sb) {
            done.push(sb);
            drop_tmpfs(Some(sb));
        }
    }
}

/// 어떤 프로세스가 보는 마운트 표 사본(/proc/<pid>/mounts, mountinfo)
pub fn mount_table_of(pid: u64) -> Result<Vec<Mount>, SysError> {
    Ok(match crate::ns::mounts_of(pid)? {
        Some(n) => n.table.lock().clone(),
        None => INIT_MOUNTS.lock().clone(),
    })
}

/// 칸이 들고 있는 MyFS의 슈퍼블록
fn slot_superblock(slot: u8) -> Option<diskfs::SuperBlock> {
    DISK.lock().get(slot as usize).and_then(|d| d.fs.as_ref()).map(|f| *f.superblock())
}

/// 루트 디스크의 슈퍼블록(루트가 램디스크면 None)
pub fn root_superblock() -> Option<diskfs::SuperBlock> {
    match root_id() {
        FileId::Disk(s, _) => slot_superblock(s),
        _ => None,
    }
}

/// /disk에 붙은 디스크의 슈퍼블록
pub fn data_superblock() -> Option<diskfs::SuperBlock> {
    let slot = MOUNTS.lock().iter().rev().find(|m| m.path == MOUNT_POINT).and_then(|m| match m.root {
        FileId::Disk(s, _) => Some(s),
        _ => None,
    })?;
    slot_superblock(slot)
}

/// (43단계 점검) 마운트 표에서 프로세스(c)에게 보이는 것(/proc/mounts, mountinfo, df): chroot했으면 그 루트 안의
/// 마운트만, 루트 안 경로로 보여 줘요(리눅스처럼).
pub fn seen_mounts(mut t: Vec<Mount>, c: &Cred) -> Vec<Mount> {
    t.retain_mut(|m| match view_path_as(&m.path, c) {
        Some(p) => {
            m.path = p;
            true
        }
        None => false,
    });
    t
}

// ---------------------------------------------------------------------------
// 디렉터리 한 칸 찾기 (파일 시스템마다)
// ---------------------------------------------------------------------------

pub fn lookup_in(dir: FileId, name: &str) -> Result<FileId, SysError> {
    if name.len() > 255 {
        return Err(SysError::NameTooLong);
    }
    let found = match dir {
        FileId::Ram(d) => FileId::Ram(ram(|r| r.lookup(d, name))?),
        FileId::Disk(s, d) => FileId::Disk(s, disk(s, |x| x.lookup(d, name))?),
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

pub(crate) fn split(path: &str) -> VecDeque<String> {
    path.split('/').filter(|p| !p.is_empty()).map(|p| p.to_string()).collect()
}

/// 절대 경로 path를 끝까지 풀어요. follow_last면 마지막 칸이 링크일 때도 따라가요(stat 대 lstat).
pub fn walk(path: &str, follow_last: bool) -> Result<Walked, SysError> {
    let c = cred();
    let r = walk_as(path, follow_last, &c);
    if let (Some(h), Ok(w)) = (&c.undo, &r) {
        crate::undo::walked(h, path, w.id); // (50단계)
    }
    r
}

/// 따라갈 링크가 가리키는 글. (43단계 점검) /proc/PID/fd/N·cwd·root·exe는 진짜 파일을 가리키는 링크라서, c의 루트
/// 밖이면 EACCES예요. 글자 그대로 따라가면 루트 안에 있는 같은 이름의 엉뚱한 파일에 닿아요.
fn link_target(id: FileId, c: &Cred) -> Result<String, SysError> {
    if let FileId::Proc(p) = id {
        if let Some(real) = crate::procfs::magic_path(p) {
            return view_path_as(&real, c).ok_or(SysError::Access);
        }
    }
    readlink_id(id)
}

pub fn walk_as(path: &str, follow_last: bool, c: &Cred) -> Result<Walked, SysError> {
    walk_inner(path, follow_last, c, false)
}

/// (42단계) path를 끝까지 따라가면 /proc/<pid>/fd/<n>인가요? (/dev/stdin, /dev/fd/62, /proc/self/fd/3 ...)
/// 이 링크는 글자(경로)가 아니라 열린 파일 자체를 가리켜요. 파이프나 이미 지운 파일은 경로가 없으니까요.
pub fn magic_fd(path: &str) -> Option<(u64, usize)> {
    match walk_inner(path, true, &cred(), true).ok()?.id {
        FileId::Proc(p) => crate::procfs::fd_target(p).map(|(pid, _, fd)| (pid, fd)),
        _ => None,
    }
}

fn walk_inner(path: &str, follow_last: bool, c: &Cred, stop_at_fd: bool) -> Result<Walked, SysError> {
    if path.is_empty() {
        return Err(SysError::NotFound);
    }
    if path.len() > 4095 {
        return Err(SysError::NameTooLong);
    }
    let must_be_dir = path.ends_with('/') && path.len() > 1;
    let mut comps = split(path);
    // (43단계) chroot한 프로세스는 그 디렉터리에서 시작해요. ".."도, 절대 경로 심볼릭 링크도 여기 밑으로는 못 나가요
    // (스택 맨 아래 칸이 그 루트라서요). 커널은 열린 디렉터리와 지금 디렉터리를 진짜 경로로 기억하고, 풀 때만
    // 루트 안 경로로 바꿔요(view_path). 루트 밖을 가리키는 번호로는 풀지 않아요(EACCES, linuxfs::base_dir).
    let top = match &c.root {
        Some(r) => r.id,
        None => root_id(),
    };
    let mut stack: Vec<FileId> = vec![top];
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
            // (48단계) /proc/<pid>/ns/*: 글자를 따라가지 않고 그 이름 공간 자체로 가요.
            if let Some(t) = crate::procfs::follow_ns(child) {
                stack.push(t);
                continue;
            }
            links += 1;
            if links > MAX_LINKS {
                return Err(SysError::Loop);
            }
            if let FileId::Proc(p) = child {
                if let Some((pid, _, fd)) = crate::procfs::fd_target(p) {
                    if stop_at_fd && last {
                        stack.push(child);
                        continue;
                    }
                    // (42단계) 보통 파일이면 그 파일로 바로 가요. 이름을 바꿨거나 지운 파일도 맞게 찾아요.
                    if let Some(id) = crate::linuxfs::fd_link_file(pid, fd, c)? {
                        stack.push(id);
                        continue;
                    }
                }
            }
            let target = link_target(child, c)?;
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
        if is_link(id) && crate::procfs::follow_ns(id).is_none() {
            links += 1;
            if links > MAX_LINKS {
                return Err(SysError::Loop);
            }
            let target = link_target(id, &cred())?;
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
pub(crate) fn may_create(dir: FileId, c: &Cred) -> Result<(), SysError> {
    match dir {
        FileId::Proc(_) | FileId::Dev(_) => return Err(SysError::Access),
        _ => {}
    }
    writable(dir)?;
    // (43단계 점검) 이미 지운 디렉터리(지워진 chroot 루트)에는 새로 만들 수 없어요(ENOENT).
    if check(dir, c, W_OK | X_OK)?.nlink == 0 {
        return Err(SysError::NotFound);
    }
    Ok(())
}

/// 새 이름을 만들 수 있나요? 못 만드는 자리라도 이미 있는 이름이면 EEXIST예요(리눅스와 같아요. busybox mkdir -p는 /home부터 차례로 만들어 봐요).
fn may_name(dir: FileId, name: &str, c: &Cred) -> Result<(), SysError> {
    may_create(dir, c).map_err(|e| if lookup_in(dir, name).is_ok() { SysError::Exists } else { e })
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
    // (38단계) 정책: 이 자리에 쓰기(만들기·지우기)가 되나요? (이미 있는 이름이면 먼저 EEXIST: mkdir -p가 조용하게요)
    if crate::policy::active() {
        if lookup_in(dir, &name).is_ok() {
            return Err(SysError::Exists);
        }
        crate::policy::check_path(path, false, crate::policy::Access::Write)?;
    }
    may_name(dir, &name, &c)?;
    let perm = perm & 0o7777 & !c.umask;
    let gid = new_gid(dir, &c);
    let u = crate::undo::naming(dir, &name, path)?; // (50단계)
    let r = match dir {
        FileId::Ram(d) => Ok(FileId::Ram(ram(|r| r.create(d, &name, perm, c.euid, gid))?)),
        FileId::Disk(s, d) => Ok(FileId::Disk(s, disk(s, |x| x.create(d, &name, perm, c.euid, gid))?)),
        _ => Err(SysError::Access),
    };
    u.done(r.is_ok(), true);
    if r.is_ok() {
        crate::inotify::child(dir, &name, crate::inotify::IN_CREATE, false);
    }
    r
}

pub fn mkdir(path: &str, perm: u32) -> Result<(), SysError> {
    let c = cred();
    let (dir, name) = walk_parent(path)?;
    // (38단계) 정책: 이 자리에 쓰기(만들기·지우기)가 되나요? (이미 있는 이름이면 먼저 EEXIST: mkdir -p가 조용하게요)
    if crate::policy::active() {
        if lookup_in(dir, &name).is_ok() {
            return Err(SysError::Exists);
        }
        crate::policy::check_path(path, false, crate::policy::Access::Write)?;
    }
    may_name(dir, &name, &c)?;
    let gid = new_gid(dir, &c);
    let mut perm = perm & 0o7777 & !c.umask;
    if meta(dir)?.mode & S_ISGID != 0 {
        perm |= S_ISGID; // setgid 디렉터리 안의 새 디렉터리도 setgid를 물려받아요.
    }
    let u = crate::undo::naming(dir, &name, path)?; // (50단계)
    let r = match dir {
        FileId::Ram(d) => ram(|r| r.mkdir(d, &name, perm, c.euid, gid)).map(|_| ()),
        FileId::Disk(s, d) => disk(s, |x| x.mkdir(d, &name, perm, c.euid, gid)).map(|_| ()),
        _ => Err(SysError::Access),
    };
    u.done(r.is_ok(), true);
    if r.is_ok() {
        crate::inotify::child(dir, &name, crate::inotify::IN_CREATE, true);
    }
    r
}

/// mknod/mkfifo: 이름 붙은 파이프만 만들 수 있어요(장치 파일은 /dev에 이미 있어요).
pub fn mkfifo(path: &str, perm: u32) -> Result<(), SysError> {
    let c = cred();
    let (dir, name) = walk_parent(path)?;
    // (38단계) 정책: 이 자리에 쓰기(만들기·지우기)가 되나요? (이미 있는 이름이면 먼저 EEXIST: mkdir -p가 조용하게요)
    if crate::policy::active() {
        if lookup_in(dir, &name).is_ok() {
            return Err(SysError::Exists);
        }
        crate::policy::check_path(path, false, crate::policy::Access::Write)?;
    }
    may_name(dir, &name, &c)?;
    let perm = perm & 0o7777 & !c.umask;
    let gid = new_gid(dir, &c);
    let u = crate::undo::naming(dir, &name, path)?; // (50단계)
    let r = match dir {
        FileId::Ram(d) => ram(|r| r.mkfifo(d, &name, perm, c.euid, gid)).map(|_| ()),
        FileId::Disk(s, d) => disk(s, |x| x.mknod(d, &name, S_IFIFO | perm, c.euid, gid)).map(|_| ()),
        _ => Err(SysError::Access),
    };
    u.done(r.is_ok(), true);
    if r.is_ok() {
        crate::inotify::child(dir, &name, crate::inotify::IN_CREATE, false);
    }
    r
}

/// (20단계) AF_UNIX bind: 소켓 이름을 만들어요. 이미 있으면 EADDRINUSE(리눅스와 같아요).
pub fn mksock(path: &str, perm: u32) -> Result<FileId, SysError> {
    let c = cred();
    let (dir, name) = walk_parent(path)?;
    // (38단계) 정책: 이 자리에 쓰기(만들기·지우기)가 되나요? (이미 있는 이름이면 먼저 EEXIST: mkdir -p가 조용하게요)
    if crate::policy::active() {
        if lookup_in(dir, &name).is_ok() {
            return Err(SysError::AddrInUse);
        }
        crate::policy::check_path(path, false, crate::policy::Access::Write)?;
    }
    may_name(dir, &name, &c).map_err(|e| if e == SysError::Exists { SysError::AddrInUse } else { e })?;
    let perm = perm & 0o7777 & !c.umask;
    let gid = new_gid(dir, &c);
    let u = crate::undo::naming(dir, &name, path)?; // (50단계)
    let r = match dir {
        FileId::Ram(d) => ram(|r| r.mksock(d, &name, perm, c.euid, gid)).map(FileId::Ram),
        FileId::Disk(s, d) => disk(s, |x| x.mknod(d, &name, S_IFSOCK | perm, c.euid, gid)).map(|i| FileId::Disk(s, i)),
        _ => Err(SysError::Access),
    };
    u.done(r.is_ok(), true);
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
    // (38단계) 정책: 이 자리에 쓰기(만들기·지우기)가 되나요? (이미 있는 이름이면 먼저 EEXIST: mkdir -p가 조용하게요)
    if crate::policy::active() {
        if lookup_in(dir, &name).is_ok() {
            return Err(SysError::Exists);
        }
        crate::policy::check_path(path, false, crate::policy::Access::Write)?;
    }
    may_name(dir, &name, &c)?;
    let gid = new_gid(dir, &c);
    let u = crate::undo::naming(dir, &name, path)?; // (50단계)
    let r = match dir {
        FileId::Ram(d) => ram(|r| r.symlink(d, &name, target, c.euid, gid)).map(|_| ()),
        FileId::Disk(s, d) => disk(s, |x| x.symlink(d, &name, target, c.euid, gid)).map(|_| ()),
        _ => Err(SysError::Access),
    };
    u.done(r.is_ok(), true);
    if r.is_ok() {
        crate::inotify::child(dir, &name, crate::inotify::IN_CREATE, false);
    }
    r
}

/// 하드 링크: old가 가리키는 아이노드에 새 이름 new를 하나 더 붙여요(같은 파일 시스템 안에서만).
pub fn link(old: &str, new: &str, follow: bool) -> Result<(), SysError> {
    // (54단계) 이름 바꾸기처럼, 새 이름이 디스크에 남기 전에 내용부터 내보내요. git은 임시 파일을 다 쓴 다음 링크로 진짜 이름을 붙여요.
    flush_file(walk(old, follow)?.id)?;
    let c = cred();
    let src = walk(old, follow)?.id;
    let m = meta(src)?;
    if m.is_dir() {
        return Err(SysError::Perm);
    }
    // 남의 파일에는 읽고 쓸 수 있는 보통 파일일 때만 이름을 더 달 수 있어요(리눅스 배포판의 fs.protected_hardlinks와 같아요).
    if c.euid != 0 && m.uid != c.euid {
        let special = m.mode & S_ISUID != 0 || m.mode & (S_ISGID | 0o010) == S_ISGID | 0o010;
        if m.mode & S_IFMT != S_IFREG || special || !permitted(&m, &c, R_OK | W_OK) {
            return Err(SysError::Perm);
        }
    }
    let (dir, name) = walk_parent(new)?;
    // (38단계) 정책: 새 이름 자리에 쓰기가 되고, 원본도 쓸 수 있는 파일이어야 해요.
    // (읽기만 되는 /etc/shadow를 쓰기가 되는 /tmp에 하드 링크로 붙여 고치는 길을 막아요.)
    crate::policy::check_path(new, false, crate::policy::Access::Write)?;
    crate::policy::check_path(old, follow, crate::policy::Access::Write)?;
    may_name(dir, &name, &c)?;
    let u = crate::undo::naming(dir, &name, new)?; // (50단계)
    let r = match (dir, src) {
        (FileId::Ram(d), FileId::Ram(s)) => ram(|r| r.link(d, &name, s)),
        (FileId::Disk(a, d), FileId::Disk(b, s)) if a == b => disk(a, |x| x.link(d, &name, s)),
        (FileId::Proc(_) | FileId::Dev(_), _) | (_, FileId::Proc(_) | FileId::Dev(_)) => Err(SysError::Perm),
        _ => Err(SysError::CrossDevice),
    };
    u.done(r.is_ok(), false);
    if r.is_ok() {
        crate::inotify::target(src, crate::inotify::IN_ATTRIB);
        crate::inotify::child(dir, &name, crate::inotify::IN_CREATE, false);
    }
    r
}

/// 스티키 비트(/tmp)가 있는 디렉터리에서는 주인(파일이나 디렉터리)과 root만 지우고 옮길 수 있어요.
pub(crate) fn sticky_ok(dir: FileId, victim: FileId, c: &Cred) -> Result<(), SysError> {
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
pub(crate) fn is_mountpoint(dir: FileId, name: &str) -> bool {
    let raw = match dir {
        FileId::Ram(d) => ram(|r| r.lookup(d, name)).map(FileId::Ram),
        FileId::Disk(s, d) => disk(s, |x| x.lookup(d, name)).map(|i| FileId::Disk(s, i)),
        _ => return false,
    };
    match raw {
        // (48단계) 다른 이름 공간의 마운트 자리도요: 지우면 그 표가 없는 아이노드를 가리키게 돼요.
        Ok(i) => any_mount(|m| m.at == Some(i)),
        Err(_) => false,
    }
}

/// (54단계) id의 옛 내용을 없애기(지우기, 비우기, 덮어 옮기기) 전에: 다른 프로그램이 다 쓰고 닫은 새 파일들의 내용을 먼저 디스크로 보내요.
/// 지우기는 디스크에 바로 가니까, 안 그러면 `gzip 파일`이나 `cp 가 나; rm 가` 바로 뒤에 꺼졌을 때 옛 파일도 새 파일도 없어요.
fn copies_first(id: FileId) {
    let FileId::Disk(s, i) = id else { return };
    for x in disk(s, |d| Ok(d.copies_before(i))).unwrap_or_default() {
        let _ = flush_file(FileId::Disk(s, x)); // 오류는 그 파일의 fsync가 알려요.
    }
}

/// copies_first를 경로로. 큰 커널 잠금을 놓을 수 있으니, 부르는 쪽은 일을 시작하기(경로를 풀기) 전에 불러요.
pub fn copies_first_at(path: &str, follow: bool) {
    // 아직 안 내보낸 내용이 있는 디스크가 없으면 경로를 풀어 볼 까닭도 없어요.
    if DISK.lock().iter().any(|d| d.fs.as_ref().is_some_and(|f| f.dirty_files() > 0)) {
        if let Ok(w) = walk(path, follow) {
            copies_first(w.id);
        }
    }
}

pub fn unlink(path: &str) -> Result<(), SysError> {
    copies_first_at(path, false);
    let c = cred();
    let (dir, name) = walk_parent(path)?;
    // (38단계) 정책: 이 자리에 쓰기(만들기·지우기)가 되나요? (이미 있는 이름이면 먼저 EEXIST: mkdir -p가 조용하게요)
    if crate::policy::active() {
        crate::policy::check_path(path, false, crate::policy::Access::Write)?;
    }
    may_create(dir, &c)?;
    if is_mountpoint(dir, &name) {
        return Err(SysError::IsDir);
    }
    let victim = lookup_in(dir, &name)?;
    sticky_ok(dir, victim, &c)?;
    let vm = meta(victim)?;
    if vm.is_dir() {
        return Err(SysError::IsDir);
    }
    let u = crate::undo::naming(dir, &name, path)?; // (50단계)
    let r = match dir {
        FileId::Ram(d) => ram(|r| r.unlink(d, &name)),
        FileId::Disk(s, d) => disk(s, |x| x.unlink(d, &name)),
        _ => Err(SysError::Access),
    };
    let more = u.done(r.is_ok(), false);
    if r.is_ok() && vm.nlink <= 1 && matches!(vm.mode & S_IFMT, S_IFIFO | S_IFSOCK) {
        crate::linuxfs::name_gone(victim);
    }
    if r.is_ok() && crate::inotify::active() {
        // (34단계) 링크 수가 바뀌었어요(ATTRIB). 마지막 이름이었으면 대상이 지워진 것(DELETE_SELF)도.
        crate::inotify::target(victim, crate::inotify::IN_ATTRIB);
        if vm.nlink <= 1 {
            crate::inotify::target(victim, crate::inotify::IN_DELETE_SELF);
        }
        crate::inotify::child(dir, &name, crate::inotify::IN_DELETE, false);
    }
    if more {
        crate::undo::clear_free();
    }
    r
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
    crate::policy::check_path(path, false, crate::policy::Access::Write)?;
    if is_mountpoint(dir, &name) {
        return Err(SysError::Busy);
    }
    may_create(dir, &c)?;
    let victim = lookup_in(dir, &name)?;
    sticky_ok(dir, victim, &c)?;
    let u = crate::undo::naming(dir, &name, path)?; // (50단계)
    let r = match dir {
        FileId::Ram(d) => ram(|r| r.rmdir(d, &name)),
        FileId::Disk(s, d) => disk(s, |x| x.rmdir(d, &name)),
        _ => Err(SysError::Access),
    };
    let more = u.done(r.is_ok(), false);
    if r.is_ok() && crate::inotify::active() {
        crate::inotify::target(victim, crate::inotify::IN_DELETE_SELF);
        crate::inotify::child(dir, &name, crate::inotify::IN_DELETE, true);
    }
    if more {
        crate::undo::clear_free();
    }
    r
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
    // (54단계) 새 이름보다 내용이 먼저 디스크에 가게, 모아 둔 쓰기를 조금씩 나눠 내보내 둬요(남은 것은 DiskFs::rename이 해요).
    if let Ok(id) = lookup_nofollow(old) {
        flush_file(id)?;
    }
    copies_first_at(new, false);
    let (odir, oname) = walk_parent(old).map_err(busy)?;
    let (ndir, nname) = walk_parent(new).map_err(busy)?;
    // (38단계) 정책: 옛 자리와 새 자리 모두 쓰기가 돼야 해요.
    crate::policy::check_path(old, false, crate::policy::Access::Write)?;
    crate::policy::check_path(new, false, crate::policy::Access::Write)?;
    if is_mountpoint(odir, &oname) || is_mountpoint(ndir, &nname) {
        return Err(SysError::Busy);
    }
    may_create(odir, &c)?;
    may_create(ndir, &c)?;
    let src = lookup_in(odir, &oname)?;
    sticky_ok(odir, src, &c)?;
    let mut last_name = None;
    if let Ok(dst) = lookup_in(ndir, &nname) {
        if dst == src {
            return Ok(());
        }
        sticky_ok(ndir, dst, &c)?;
        last_name = meta(dst).ok().filter(|m| m.nlink <= 1 && matches!(m.mode & S_IFMT, S_IFIFO | S_IFSOCK)).map(|_| dst);
    }
    // 디렉터리를 자기 아래로 옮기면 안 돼요(mv a a/b).
    let mut moved_dir = None;
    if meta(src)?.is_dir() {
        let o = canonical(old)?;
        let n = canonical(&parent_text(new))?;
        if n == o || n.starts_with(&alloc::format!("{}/", o)) {
            return Err(SysError::Invalid);
        }
        moved_dir = Some((o, alloc::format!("{}/{}", n.trim_end_matches('/'), nname)));
    }
    let replaced = if crate::inotify::active() { lookup_in(ndir, &nname).ok() } else { None };
    let (u, v) = (crate::undo::naming(odir, &oname, old)?, crate::undo::naming(ndir, &nname, new)?); // (50단계)
    let r = match (odir, ndir) {
        (FileId::Ram(a), FileId::Ram(b)) => ram(|r| r.rename(a, &oname, b, &nname)),
        (FileId::Disk(s, a), FileId::Disk(t, b)) if s == t => disk(s, |x| x.rename(a, &oname, b, &nname)),
        _ => Err(SysError::CrossDevice),
    };
    if r.is_ok() && odir != ndir && crate::undo::is_dir_node(src) {
        crate::undo::dir_moved(&u);
    }
    u.done(r.is_ok(), false);
    v.done(r.is_ok(), false);
    if let Some((o, n)) = moved_dir.filter(|_| r.is_ok()) {
        crate::scheduler::folder_moved(&real_path(&o), &real_path(&n));
    }
    if let Some(gone) = last_name.filter(|_| r.is_ok()) {
        crate::linuxfs::name_gone(gone);
    }
    if r.is_ok() && crate::inotify::active() {
        if let Some(old) = replaced {
            crate::inotify::target(old, crate::inotify::IN_DELETE_SELF);
        }
        crate::inotify::moved(odir, &oname, ndir, &nname, src);
    }
    r
}

pub(crate) fn parent_text(path: &str) -> String {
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

/// (51단계) 부팅 램디스크에서 온 뒤로 한 번도 안 바뀐 파일인가요?
pub fn is_image(id: FileId) -> bool {
    matches!(id, FileId::Ram(i) if ram(|r| Ok(r.is_image(i))).unwrap_or(false))
}

/// (51단계) 쓸 수 있는 MAP_SHARED로 붙였어요. 이제 커널을 거치지 않고 내용이 바뀔 수 있어요.
pub fn mapped_writable(ino: usize) {
    let _ = ram(|r| {
        r.not_image(ino);
        Ok(())
    });
    crate::signed::changed(FileId::Ram(ino));
}

/// (51단계) 루트(/)가 장치째 읽기 전용인 디스크면 그 칸 번호
pub fn read_only_root() -> Option<u8> {
    match root_id() {
        FileId::Disk(s, _) if DISK.lock().get(s as usize).is_some_and(|d| d.raw_ro) => Some(s),
        _ => None,
    }
}

/// 파일 전체를 읽어 와요(프로그램을 실행할 때 ELF를 읽으려고).
pub fn read_all(path: &str) -> Result<Vec<u8>, SysError> {
    let id = lookup(path)?;
    if is_dir(id)? {
        return Err(SysError::IsDir);
    }
    read_part(id, 0, usize::MAX)
}

/// 파일 전체. initrd를 그대로 가리키는 파일은 복사하지 않아요(그 바이트는 누가 파일을 고쳐도 안 바뀌어요: 고치면 따로 떠요).
pub fn read_whole(id: FileId) -> Result<alloc::borrow::Cow<'static, [u8]>, SysError> {
    if is_dir(id)? {
        return Err(SysError::IsDir);
    }
    if let FileId::Ram(i) = id {
        if let Some(bytes) = ram(|r| Ok(r.static_bytes(i)))? {
            return Ok(alloc::borrow::Cow::Borrowed(bytes));
        }
    }
    read_part(id, 0, usize::MAX).map(alloc::borrow::Cow::Owned)
}

/// (51단계) 파일의 [from, to)를 읽어요(파일 끝에서 잘려요). 큰 파일에 커널이 멈추지 않게, 자리가 없으면 ENOMEM이에요.
/// (45단계 점검) 그 전에 노는 파일 페이지를 돌려받고, 끝난 프로세스의 메모리가 돌아오는 중이면 잠깐(3초까지) 기다려요.
pub fn read_part(id: FileId, from: usize, to: usize) -> Result<Vec<u8>, SysError> {
    let to = to.min(size(id)?);
    let want = to.saturating_sub(from);
    let mut data = Vec::new();
    let mut tries = 0;
    while data.try_reserve_exact(want).is_err() {
        tries += 1;
        if crate::shm::reclaim(want / 4096 + 1) == 0 {
            if tries > 300 || !crate::scheduler::unreaped_user() {
                return Err(SysError::NoMemory);
            }
            crate::scheduler::sleep(1);
        }
    }
    // resize(want, 0)은 디버그 커널에서 한 바이트씩 채워서 1 MB에 10 ms가 들어요. memset으로 채워요.
    unsafe {
        core::ptr::write_bytes(data.as_mut_ptr(), 0, want);
        data.set_len(want);
    }
    let n = read(id, from, &mut data)?;
    data.truncate(n);
    Ok(data)
}

// ---------------------------------------------------------------------------
// 아이노드(FileId)로 하는 일
// ---------------------------------------------------------------------------

pub fn meta(id: FileId) -> Result<Meta, SysError> {
    match id {
        FileId::Ram(i) => ram(|r| r.meta(i)),
        FileId::Disk(s, i) => {
            let mut m = disk(s, |d| d.meta(i))?;
            m.dev = disk_devno(s);
            Ok(m)
        }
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
        FileId::Disk(s, i) => disk(s, |d| d.readlink(i)),
        FileId::Proc(p) => crate::procfs::readlink(p),
        FileId::Dev(d) => dev_readlink(d),
    }
}

/// 디렉터리 목록("."과 ".."은 빼고)
pub fn readdir(id: FileId) -> Result<Vec<DirEnt>, SysError> {
    let mut list = match id {
        FileId::Ram(i) => ram(|r| r.readdir(i))?,
        FileId::Disk(s, i) => disk(s, |d| d.readdir(i))?,
        FileId::Proc(p) => crate::procfs::readdir(p)?,
        FileId::Dev(d) => dev_readdir(d)?,
    };
    // /proc의 번호 이름(프로세스, 열린 파일)은 그 번호가 자리표예요: 읽는 사이에 앞의 것이 끝나도 뒤의 것을 안 빠뜨려요.
    for (i, e) in list.iter_mut().enumerate().filter(|(_, e)| e.at == 0) {
        e.at = e.name.parse::<u32>().map_or(i as u64 + 1, |n| (1 << 32) + n as u64);
    }
    // 마운트 자리는 건너간 쪽의 번호로 보여 줘요(ls -i, find).
    // (53단계) 폴더마다 이름을 다시 찾던 것(항목 수의 제곱만큼 걸려요)을 마운트 자리만 보게 바꿨어요. 보통 사용자가
    // /tmp에 폴더 16,000개를 만들고 rm이나 ls를 하면 커널이 몇 분 동안 인터럽트를 끈 채 돌아서, 호스트의 명령도
    // 시간 제한도 듣지 않았어요.
    let here = |at: &FileId| match (at, id) {
        (FileId::Ram(_), FileId::Ram(_)) => true,
        (FileId::Disk(a, _), FileId::Disk(b, _)) => *a == b,
        _ => false,
    };
    let mounted: Vec<FileId> = MOUNTS.lock().iter().filter_map(|m| m.at).filter(here).collect();
    for at in mounted {
        let (Ok(covered), Ok(shown)) = (meta(at), meta(cross(at))) else { continue };
        if let Some(e) = list.iter_mut().find(|e| e.mode == S_IFDIR && e.ino == covered.ino) {
            e.ino = shown.ino;
        }
    }
    Ok(list)
}

/// 마운트를 건너지 않은 디렉터리 칸
pub(crate) fn raw_child(dir: FileId, name: &str) -> FileId {
    match dir {
        FileId::Ram(d) => ram(|r| r.lookup(d, name)).map(FileId::Ram).unwrap_or(dir),
        FileId::Disk(s, d) => disk(s, |x| x.lookup(d, name)).map(|i| FileId::Disk(s, i)).unwrap_or(dir),
        _ => dir,
    }
}

pub fn setattr(id: FileId, attr: &SetAttr) -> Result<(), SysError> {
    match id {
        FileId::Ram(i) => {
            crate::undo::before_attr(id)?; // (50단계)
            ram(|r| r.setattr(i, attr))
        }
        FileId::Disk(s, i) => {
            writable(id)?;
            crate::undo::before_attr(id)?;
            disk(s, |d| d.setattr(i, attr))
        }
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
    let r = chmod_inner(id, mode);
    if r.is_ok() {
        crate::inotify::target(id, crate::inotify::IN_ATTRIB);
    }
    r
}

fn chmod_inner(id: FileId, mode: u32) -> Result<(), SysError> {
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
    let r = chown_inner(id, uid, gid);
    if r.is_ok() {
        crate::inotify::target(id, crate::inotify::IN_ATTRIB);
    }
    r
}

fn chown_inner(id: FileId, uid: Option<u32>, gid: Option<u32>) -> Result<(), SysError> {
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
    let r = set_times_inner(id, atime, mtime, to_now);
    if r.is_ok() {
        crate::inotify::target(id, crate::inotify::IN_ATTRIB);
    }
    r
}

fn set_times_inner(id: FileId, atime: Option<Time>, mtime: Option<Time>, to_now: bool) -> Result<(), SysError> {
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
    if offset.checked_add(buf.len()).is_none_or(|e| e > i64::MAX as usize) {
        return Err(SysError::Invalid); // (48단계) lseek로 끝까지 가 두면 아래의 더하기가 넘쳐요.
    }
    match id {
        FileId::Ram(i) => {
            // (27단계) MAP_SHARED로 붙인 페이지가 있으면 그 프레임이 진짜 내용이에요.
            ram(|r| {
                let n = r.read(i, offset, buf)?;
                crate::shm::overlay_read(i, offset, &mut buf[..n]);
                Ok(n)
            })
        }
        FileId::Disk(s, i) => {
            let mut done = 0;
            while done < buf.len() {
                let want = DISK_CHUNK.min(buf.len() - done);
                let n = disk(s, |d| d.read(i, (offset + done) as u64, &mut buf[done..done + want]))?;
                done += n;
                if n < want {
                    break;
                }
                let_interrupts_in();
            }
            Ok(done)
        }
        FileId::Proc(p) => {
            if let Some(space) = crate::procfs::mem_space(p) {
                return crate::ptrace::mem_read(space, offset as u64, buf); // (46단계)
            }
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

pub fn write(id: FileId, offset: usize, bytes: &[u8]) -> Result<usize, SysError> {
    if offset.checked_add(bytes.len()).is_none_or(|e| e > i64::MAX as usize) {
        return Err(SysError::FileTooBig); // (48단계)
    }
    let file = matches!(id, FileId::Ram(_) | FileId::Disk(..));
    // (54단계) 쓰기 전에 꺼요(리눅스처럼). 큰 쓰기의 조각 사이에 누가 반만 바뀐 setuid 프로그램을 실행하면 안 돼요.
    if file && !bytes.is_empty() {
        drop_set_id(id);
    }
    let r = write_inner(id, offset, bytes);
    if matches!(r, Ok(n) if n > 0) && file {
        crate::inotify::target(id, crate::inotify::IN_MODIFY);
    }
    r
}

fn write_inner(id: FileId, offset: usize, bytes: &[u8]) -> Result<usize, SysError> {
    match id {
        FileId::Ram(i) => {
            crate::fsmisc::seal_write(i, offset, bytes.len())?; // (48단계) memfd 봉인
            crate::undo::before_write(id, offset, bytes.len())?; // (50단계)
            // (51단계) 바꾸기 전에도, 바꾼 뒤에도 알려요. 사이에 누가 읽어도 옛 지문이 새 내용에 붙지 않아요.
            crate::signed::changed(id);
            // (45단계 점검) 파일과 페이지 표를 한 락 안에서 같이 고쳐요. 사이가 벌어지면 다른 CPU의 mmap이 옛 내용으로 페이지를 만들어요.
            let write = || {
                with_room(|r| {
                    let n = r.write(i, offset, bytes)?;
                    crate::shm::write_through(i, offset, &bytes[..n]);
                    Ok(n)
                })
            };
            let n = match write() {
                // (50단계) 자리가 없으면 되돌리기 기록을 오래된 것부터 버리며 다시 해 봐요.
                Err(SysError::NoSpace) => loop {
                    if !crate::undo::reclaim(Some(id)) {
                        return Err(SysError::NoSpace);
                    }
                    if let Ok(n) = write() {
                        break n;
                    }
                },
                r => r?,
            };
            crate::signed::changed(id);
            Ok(n)
        }
        FileId::Disk(s, i) => {
            writable(id)?;
            let mut done = 0;
            while done < bytes.len() {
                // (54단계) 큰 커널 잠금을 기다리는 CPU가 있으면 더 잘게 나눠요(조각마다 make_room에서 한 번 양보해요).
                let chunk = if crate::smp::bkl_wanted() { DISK_CHUNK / 4 } else { DISK_CHUNK };
                let end = (done + chunk).min(bytes.len());
                // (54단계) 조각 사이마다 자리를 만들어요(첫 조각은 begin_write가 했어요). 그동안 큰 커널 잠금을 놓으니 차례와
                // 사용자 버퍼를 다시 확인해요.
                if done > 0 && make_room(s, i).and_then(|_| my_turn(id)).and_then(|_| crate::syscall::still_user(&bytes[done..], false)).is_err() {
                    break;
                }
                if let Err(e) = crate::undo::before_write(id, offset + done, end - done) {
                    // (50단계) strict: 옛 내용을 남길 자리가 없으면 쓰지 않아요.
                    return if done == 0 { Err(e) } else { Ok(done) };
                }
                // (51단계) 조각마다 불러요. 조각 사이에 다른 프로세스가 이 파일을 읽어 지문을 기억해 뒀을 수 있어요.
                crate::signed::changed(id);
                let n = match disk(s, |d| d.write(i, (offset + done) as u64, &bytes[done..end])) {
                    Ok(n) => n,
                    Err(SysError::NoSpace) if crate::undo::reclaim(Some(id)) => continue, // (50단계)
                    Err(e) if done == 0 => return Err(e),
                    Err(_) => break,
                };
                done += n;
                if done < end {
                    if crate::undo::reclaim(Some(id)) {
                        continue; // (50단계) 옛 기록을 버려서 자리가 생겼어요.
                    }
                    break;
                }
                // 마지막 조각 뒤에는 안 열어요. 부른 쪽이 열린 파일의 자리를 옮기기 전에 다른 태스크로 바뀌면 안 돼요.
                if done < bytes.len() {
                    let_interrupts_in();
                }
            }
            Ok(done)
        }
        FileId::Proc(p) => match crate::procfs::mem_space(p) {
            Some(space) => crate::ptrace::mem_write(space, offset as u64, bytes), // (46단계)
            None => crate::procfs::write(p, bytes),
        },
        FileId::Dev(d) => dev_write(d, bytes),
    }
}

/// 시스템 호출은 인터럽트가 꺼진 채로 돌아요. 큰 디스크 일을 하는 동안 조각 사이에 잠깐 켜서
/// 키 입력과 타이머가 밀리지 않게 해요(`sti; nop; cli`의 nop 자리에서 밀린 인터럽트가 처리돼요).
pub(crate) fn let_interrupts_in() {
    if !crate::lock::interrupts_enabled() {
        unsafe { core::arch::asm!("sti", "nop", "cli", options(nomem, nostack)) };
    }
}

/// (46단계) root가 아닌 사용자가 내용을 바꾸면 setuid·setgid 비트가 꺼져요(리눅스의 file_remove_privs).
fn drop_set_id(id: FileId) {
    if crate::scheduler::with_current(|t| t.cred.euid) == 0 {
        return;
    }
    let Ok(m) = meta(id) else { return };
    // setgid는 그룹이 실행할 수 있을 때만 권한이에요(아니면 옛 "강제 잠금" 표시).
    let bits = m.mode & if m.mode & 0o010 != 0 { S_ISUID | S_ISGID } else { S_ISUID };
    if bits != 0 && m.mode & S_IFMT == S_IFREG {
        let _ = setattr(id, &SetAttr { mode: Some(m.mode & 0o7777 & !bits), ..Default::default() });
    }
}

pub fn set_size(id: FileId, len: u64) -> Result<(), SysError> {
    let r = set_size_inner(id, len);
    if r.is_ok() {
        drop_set_id(id);
        crate::inotify::target(id, crate::inotify::IN_MODIFY);
    }
    r
}

fn set_size_inner(id: FileId, len: u64) -> Result<(), SysError> {
    crate::signed::changed(id);
    match id {
        FileId::Ram(i) => {
            crate::fsmisc::seal_resize(i, len as usize)?; // (48단계) memfd 봉인
            crate::undo::before_resize(id, len)?; // (50단계)
            with_room(|r| {
                r.set_size(i, len as usize)?;
                crate::shm::truncate(i, len as usize);
                Ok(())
            })
        }
        FileId::Disk(s, i) => {
            writable(id)?;
            // (54단계) 디스크 락을 오래 쥐지 않게 미리 나눠 내보내요. 그동안 큰 커널 잠금을 놓으니 파일을 붙잡아 둬요. 아직 안 연 파일이면
            // (truncate, 드물게 open의 O_TRUNC) 옆에서 지울 때 번호가 새 파일에게 넘어가서 엉뚱한 파일을 비울 수 있거든요.
            opened(id);
            let flushed = if len > 0 { flush_file(id) } else { Ok(copies_first(id)) };
            let gone = disk(s, |d| Ok(d.only_held(i)));
            close_id(id);
            flushed?;
            if gone? {
                return Err(SysError::NotFound);
            }
            if len == 0 {
                disk(s, |d| d.rewriting(i))?;
            }
            crate::undo::before_resize(id, len)?; // (50단계)
            disk(s, |d| d.set_size(i, len))
        }
        FileId::Dev(_) => Ok(()),
        // (33단계) /proc 파일을 O_TRUNC로 열면(셸의 `echo 500 > /proc/self/oom_score_adj`) 리눅스처럼 그냥 넘어가요.
        FileId::Proc(_) if len == 0 => Ok(()),
        FileId::Proc(_) => Err(SysError::Perm),
    }
}

/// 옛 이름(O_TRUNC)
pub fn truncate(id: FileId) -> Result<(), SysError> {
    set_size(id, 0)
}

/// (34단계) 이름 없는 램디스크 파일(memfd_create, SysV 공유 메모리). 열린 채로(opened 한 번) 돌려줘요.
/// 램디스크 뿌리에 잠깐 만들고 바로 이름을 지워요. 마지막 closed에서 사라져요.
pub fn anon_ram_file(perm: u32) -> Result<FileId, SysError> {
    static N: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
    let c = cred();
    let name = alloc::format!(".anon-{}", N.fetch_add(1, core::sync::atomic::Ordering::Relaxed));
    let mut g = FS.lock();
    let r = g.as_mut().ok_or(SysError::NoDevice)?;
    let ino = r.create(fs::ROOT, &name, perm & 0o7777, c.euid, c.egid)?;
    r.opened(ino);
    let _ = r.unlink(fs::ROOT, &name);
    Ok(FileId::Ram(ino))
}

/// 열린 파일이 하나 생겼어요/없어졌어요(지운 파일을 닫을 때까지 남겨 두려고 세요).
pub fn opened(id: FileId) {
    match id {
        FileId::Ram(i) => {
            if let Some(r) = FS.lock().as_mut() {
                r.opened(i);
            }
        }
        FileId::Disk(s, i) => {
            if let Some(d) = DISK.lock().get_mut(s as usize).and_then(|d| d.fs.as_mut()) {
                d.opened(i);
            }
        }
        _ => {}
    }
}

pub fn closed(id: FileId) {
    release_roots(); // (43단계 점검) 아무도 안 쓰는 chroot 루트도 이때 놓아요.
    close_id(id);
}

/// (54단계) 쓰려고 연 파일을 닫기 바로 앞: 비우고 다시 쓴 파일이면 내용을 디스크로 보내요.
pub fn closing(id: FileId) {
    if let FileId::Disk(s, i) = id {
        let _ = disk(s, |d| {
            d.closing(i);
            Ok(())
        });
    }
}

/// opened로 잠깐 붙잡아 둔 것을 놓아요(되돌리기 기록, 쓰기 차례). 프로그램이 파일을 닫은 것은 아니에요.
pub fn close_id(id: FileId) {
    match id {
        FileId::Ram(i) => {
            if let Some(r) = FS.lock().as_mut() {
                r.closed(i);
            }
        }
        FileId::Disk(s, i) => {
            if let Some(d) = DISK.lock().get_mut(s as usize).and_then(|d| d.fs.as_mut()) {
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
        FileId::Disk(s, _) => disk(s, |d| {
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

/// 모든 디스크: 모은 내용을 내보내고 장치의 쓰기 캐시를 비워요.
pub fn sync() -> Result<(), SysError> {
    let slots = DISK.lock().len() as u8;
    let mut r = Ok(());
    for s in 0..slots {
        let one = without_bkl(|| {
            let cut = match disk(s, |d| Ok(d.next_epoch())) {
                Ok(cut) => cut,
                Err(_) => return Ok(()), // 마운트하지 않은 칸
            };
            let flushed = flush_until(s, cut);
            calm(s, |d| d.sync()).and(flushed)
        });
        r = r.and(one);
    }
    r
}

// ---------------------------------------------------------------------------
// (54단계) 모아 둔 쓰기 내보내기 (모으는 일은 diskfs/writeback.rs)
//
// 디스크를 기다리는 동안 큰 커널 잠금은 놓고, 디스크 락은 한 묶음(128 KiB)마다 놓아요. 그래서 크게 쓰는 프로그램이 있어도
// 다른 프로그램의 시스템 호출이 한 묶음보다 오래 기다리지 않아요.
// ---------------------------------------------------------------------------

/// 큰 커널 잠금을 놓고 f를 해요(잠들 때와 같은 방식). 끝나면 전과 같은 깊이로 다시 잡아요.
pub(crate) fn without_bkl<R>(f: impl FnOnce() -> R) -> R {
    let depth = crate::lock::irq_off(crate::smp::bkl_switch_out);
    let r = f();
    crate::lock::irq_off(|| crate::smp::bkl_switch_in(depth));
    r
}

/// 한 묶음과 다음 묶음 사이: 밀린 인터럽트를 받고, 디스크 락을 기다리는 CPU가 잡을 틈을 줘요. 락에 줄이 없어서, 놓자마자 다시
/// 잡으면 기다리는 쪽이 (큰 커널 잠금을 쥔 채) 몇십 ms씩 굶어요.
fn between_steps() {
    let_interrupts_in();
    for _ in 0..200 {
        core::hint::spin_loop();
    }
}

/// (55단계) 디스크 하나에 f를 하는데, 누가 여러 일을 묶는 중(diskfs의 hold)이면 끝날 때까지 기다려요. 안 그러면 반만 된 일이
/// 저널에 들어가거나, fsync가 아직 안 적은 것을 두고 돌아가요. 묶는 쪽은 큰 커널 잠금을 쥐고 멈추지 않으니 금방 끝나요. 우리는 큰
/// 커널 잠금을 놓은 채로 불러야 해요.
fn calm<R>(slot: u8, mut f: impl FnMut(&mut DiskFs) -> Result<R, SysError>) -> Result<R, SysError> {
    loop {
        if let Some(r) = disk(slot, |d| if d.is_held() { Ok(None) } else { f(d).map(Some) })? {
            return Ok(r);
        }
        between_steps();
    }
}

/// 너무 많이 쌓였으면 쓰는 쪽이 직접 내보내요. 하나도 못 내보내는데 그 가운데 이 파일(ino)의 것이 있으면 오류예요.
fn make_room(slot: u8, ino: u32) -> Result<(), SysError> {
    if !disk(slot, |d| Ok(d.over_limit()))? {
        crate::lock::irq_off(crate::smp::bkl_yield); // 큰 쓰기의 조각 사이에서 다른 CPU에게 한 번 양보해요.
        return Ok(());
    }
    without_bkl(|| {
        let mut tries = diskfs::Tries::default();
        loop {
            let (r, files) = calm(slot, |d| Ok((if d.over_limit() { d.flush_step(u64::MAX) } else { Ok(0) }, d.dirty_files())))?;
            if !tries.go_on(r, files) {
                break;
            }
            between_steps();
        }
        let _ = calm(slot, |d| d.commit()); // (55단계) 오류면 다음에 다시 적어 봐요.
        if disk(slot, |d| Ok(d.over_limit() && d.dirty_of(ino) > 0))? { tries.result() } else { Ok(()) }
    })
}

// ---- 쓰기 차례 ---------------------------------------------------------------------------------
//
// 큰 쓰기는 조각 사이에 큰 커널 잠금을 놓아요. 그동안 다른 프로세스가 같은 파일에 쓰면 "파일 끝"이나 열린 파일의 자리를 둘이 같이
// 보고 서로 덮어요(리눅스는 아이노드 락으로 막아요). 그래서 디스크 파일에 쓰는 쪽은 자리를 정하기 전에 파일마다 줄을 서요.
// 줄에 있는 동안은 파일이 열린 것으로 쳐서, 옆에서 지우고 닫아도 아이노드가 다른 파일에게 넘어가지 않아요.

struct Turn {
    file: FileId,
    task: u64,
    /// 줄을 섰나요(false면 아직 자리를 만드는 중)
    queued: bool,
}

pub static TURNS_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("write-turns", crate::lock::rank::TURNS);
static TURNS: crate::lock::IrqLock<Vec<Turn>> = crate::lock::IrqLock::named(&TURNS_CLASS, Vec::new());

/// 이 파일에 쓸 차례. 버리면 다음 차례로 넘어가요.
pub struct Writing {
    file: FileId,
    task: u64,
}

impl Drop for Writing {
    fn drop(&mut self) {
        leave_turn(self.file, self.task);
    }
}

fn leave_turn(file: FileId, task: u64) {
    let (found, others) = {
        let mut t = TURNS.lock();
        let at = t.iter().position(|x| x.file == file && x.task == task);
        if let Some(i) = at {
            t.remove(i);
        }
        (at.is_some(), t.iter().any(|x| x.file == file && x.queued))
    };
    if found {
        close_id(file);
    }
    if others {
        crate::scheduler::wake_turn_waiters();
    }
}

/// 끝난 태스크의 차례를 치워요(exec가 옆 스레드를 그 자리에서 끝내면 Drop이 안 불려요).
fn drop_dead_turns() {
    let all: Vec<(FileId, u64)> = TURNS.lock().iter().map(|t| (t.file, t.task)).collect();
    for (file, task) in all {
        if !crate::scheduler::any_task(|t| t.id == task) {
            leave_turn(file, task);
        }
    }
}

/// 아직 내 차례인가요? 기다리는 동안 이 태스크가 끝난 것으로 치워졌으면 아니에요.
fn my_turn(file: FileId) -> Result<(), SysError> {
    let me = crate::scheduler::current_id();
    if TURNS.lock().iter().any(|t| t.file == file && t.task == me) { Ok(()) } else { Err(SysError::Interrupted) }
}

/// 디스크 파일에 쓰기 전에: 자리를 만들고(그동안 큰 커널 잠금을 놓아요) 이 파일의 쓸 차례를 기다려요. 자리(파일 끝, 열린 파일의
/// 자리)와 사용자 버퍼는 이걸 부른 다음에 봐야 해요. 이미 내 차례면 None(바깥에서 쥔 차례 안이에요).
pub fn begin_write(file: FileId) -> Result<Option<Writing>, SysError> {
    let FileId::Disk(slot, ino) = file else { return Ok(None) };
    let task = crate::scheduler::current_id();
    if my_turn(file).is_ok() {
        if disk(slot, |d| Ok(d.over_limit()))? {
            make_room(slot, ino)?;
        }
        return Ok(None);
    }
    opened(file);
    TURNS.lock().push(Turn { file, task, queued: false });
    let turn = Writing { file, task };
    make_room(slot, ino)?;
    let mut queued = false;
    loop {
        let seq = crate::scheduler::poll_seq();
        {
            let mut t = TURNS.lock();
            if !queued {
                queued = true;
                if let Some(i) = t.iter().position(|x| x.file == file && x.task == task) {
                    let mut x = t.remove(i);
                    x.queued = true;
                    t.push(x);
                }
            }
            match t.iter().find(|x| x.file == file && x.queued) {
                Some(x) if x.task == task => return Ok(Some(turn)),
                Some(_) => {}
                None => return Err(SysError::Interrupted),
            }
        }
        let until = crate::interrupts::TICKS.load(core::sync::atomic::Ordering::Relaxed) + crate::pic::TIMER_HZ as u64 / 4;
        if !crate::scheduler::wait_for_turn(until, seq) {
            return Err(SysError::Interrupted); // 끝나는 중이에요.
        }
        drop_dead_turns();
    }
}

/// 내리기 전에: 모아 둔 것을 조금씩 나눠 내보내 둬요. 그래야 내릴 때(디스크 락을 쥔 채) 할 일이 적어요. 오류는 내리는 쪽이 알려요.
fn flush_pages() {
    let slots = DISK.lock().len() as u8;
    without_bkl(|| {
        for s in 0..slots {
            let _ = flush_until(s, u64::MAX);
        }
    });
}

/// cut보다 먼저 더러워진 파일들을 내보내요. 누가 옆에서 같은 파일에 계속 써도 끝나게, 지금 쌓인 양의 두 배까지만 해요.
fn flush_until(slot: u8, cut: u64) -> Result<(), SysError> {
    let mut left = disk(slot, |d| Ok(d.dirty_bytes()))? as usize / diskfs::BLOCK_SIZE * 2;
    let mut tries = diskfs::Tries::default(); // 못 내보내는 파일이 있어도 나머지는 내보내요.
    while left > 0 {
        let (r, files) = calm(slot, |d| Ok((d.flush_step(cut), d.dirty_files())))?;
        left = left.saturating_sub(r.unwrap_or(0));
        if !tries.go_on(r, files) {
            break;
        }
        between_steps();
    }
    let logged = calm(slot, |d| d.commit()); // (55단계) 새로 이은 블록들을 저널에
    tries.result().and(logged)
}

/// 파일 하나에 모아 둔 것을 내보내요(장치의 쓰기 캐시는 그대로).
pub fn flush_file(id: FileId) -> Result<(), SysError> {
    let FileId::Disk(s, i) = id else { return Ok(()) };
    let pages = disk(s, |d| Ok(d.dirty_of(i)))?;
    if pages == 0 {
        return Ok(());
    }
    without_bkl(|| {
        for _ in 0..pages / diskfs::BATCH * 2 + 2 {
            if !calm(s, |d| d.flush_some(i))? {
                return Ok(());
            }
            between_steps();
        }
        calm(s, |d| d.settle(i)) // 옆에서 계속 쓰면 여기서 한 번에 끝내요.
    })
}

/// fsync, fdatasync: 이 파일의 내용을 내보내고 장치의 쓰기 캐시를 비워요. 이름과 권한은 이미 장치에 가 있어요.
pub fn fsync(id: FileId) -> Result<(), SysError> {
    let FileId::Disk(s, i) = id else { return Ok(()) };
    if disk_is_ro(s) {
        return Ok(());
    }
    flush_file(id)?;
    without_bkl(|| calm(s, |d| d.fsync(i)))
}

/// 1초마다, 그때까지 쓴 것을 내보내는 커널 태스크. 갑자기 꺼지면 잃는 것은 마지막 1초쯤이에요.
pub fn writeback_task(_: usize) {
    crate::smp::bkl_release_all(); // 커널 태스크는 큰 커널 잠금을 쥔 채로 시작해요. 이 일은 디스크 락만 있으면 돼요.
    loop {
        crate::scheduler::sleep(crate::pic::TIMER_HZ as u64);
        drop_dead_turns();
        crate::undo::clear_rest();
        let slots = DISK.lock().len() as u8;
        for s in 0..slots {
            if let Ok(cut) = disk(s, |d| if d.dirty_bytes() > 0 { Ok(d.next_epoch()) } else { Err(SysError::NotFound) }) {
                // 오류면 페이지가 그대로 남아요. fsync와 다음 쓰기가 프로그램에 알리고, 여기서는 1초 뒤에 다시 해 봐요.
                let _ = flush_until(s, cut);
            }
            let _ = calm(s, |d| d.tidy()); // (55단계) 저널이 반 넘게 찼으면 한가할 때 비워 둬요.
        }
    }
}

/// /disk를 모두 지우고 새로 포맷해요. 디스크 파일을 열어 둔 프로세스가 있으면 거절해요.
pub fn format_disk() -> Result<(), SysError> {
    // (43단계 점검) 디스크 안으로 chroot한 프로세스가 있어도요(루트가 새 디스크의 엉뚱한 디렉터리가 돼요).
    release_roots();
    if crate::scheduler::any_task(|t| {
        t.files.lock().fds.iter().flatten().any(|h| h.is_disk_file()) || t.cred.root.as_ref().is_some_and(|r| matches!(r.id, FileId::Disk(..)))
    }) {
        return Err(SysError::Busy);
    }
    // /disk에 붙은 칸만 다시 포맷해요(루트 디스크는 안 돼요).
    let slot = MOUNTS
        .lock()
        .iter()
        .rev()
        .find(|m| m.path == MOUNT_POINT)
        .and_then(|m| if let FileId::Disk(s, _) = m.root { Some(s) } else { None })
        .ok_or(SysError::NotFound)?;
    if matches!(root_id(), FileId::Disk(r, _) if r == slot) {
        return Err(SysError::Busy);
    }
    crate::undo::leave_disk(slot, "format")?; // (50단계)
    let mut guard = DISK.lock();
    let d = &mut guard[slot as usize];
    if d.ro {
        return Err(SysError::ReadOnly);
    }
    let old = d.fs.take().ok_or(SysError::NotFound)?;
    match old.reformat() {
        Ok(fresh) => {
            d.fs = Some(fresh);
            Ok(())
        }
        Err(e) => Err(e),
    }
}

pub fn unmount_all() -> Result<(), SysError> {
    crate::undo::shutdown(); // (50단계)
    let mut r = Ok(());
    for d in DISK.lock().iter_mut() {
        if d.ro {
            continue;
        }
        if let Some(f) = d.fs.as_mut() {
            if let Err(e) = f.unmount() {
                r = Err(e);
            }
        }
    }
    r
}

/// /proc/mounts의 줄들
pub fn mounts_text(table: Vec<Mount>) -> String {
    let mut s = String::new();
    for m in table {
        s.push_str(&alloc::format!("{} {} {} {}{},relatime 0 0\n", m.source, m.path, m.fstype, if m.ro { "ro" } else { "rw" }, if m.nosuid { ",nosuid" } else { "" }));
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
// 10번은 예전 /dev/hdb 자리예요(32단계부터 블록 장치는 dev_blk로 만들어요).
pub const DEV_PTS: u16 = 11;
pub const DEV_SHM: u16 = 12;
pub const DEV_TTYS0: u16 = 13;
/// (20단계) /dev/ptmx(새 가상 터미널)와 /dev/pts/N(번호 = DEV_PTS_BASE + N)
pub const DEV_PTMX: u16 = 14;
pub const DEV_PTS_BASE: u16 = 0x4000;
/// (36단계) /dev/rtc0(배터리 시계)와 그리로 가는 링크 /dev/rtc. RTC가 있는 기계에서만 보여요.
pub const DEV_RTC: u16 = 15;
const DEV_RTC_LINK: u16 = 16;
/// (53단계) /dev/vsock: ioctl로 이 VM의 CID를 물어요. vsock 장치가 있을 때만 보여요.
pub const DEV_VSOCK: u16 = 17;
/// (36단계) RTC의 장치 번호(252:0)
pub const RTC_DEVNO: u64 = 252 << 8;
/// (36단계) /sys의 장치 번호(stat의 st_dev)
pub const DEV_SYSFS: u64 = 0x0007;
/// (32단계) /dev/vda, /dev/hdb ...(번호 = DEV_BLK_BASE + 디스크 칸)
pub const DEV_BLK_BASE: u16 = 0x3000;

/// 블록 장치 칸 번호(없으면 None)
fn dev_blk(d: u16) -> Option<u8> {
    if (DEV_BLK_BASE..DEV_BLK_BASE + MAX_DISKS as u16).contains(&d) {
        let slot = (d - DEV_BLK_BASE) as u8;
        (DISK.lock().len() > slot as usize).then_some(slot)
    } else {
        None
    }
}

/// /dev/vda 같은 블록 장치 파일이면 그 디스크 칸
pub fn block_slot(id: FileId) -> Option<u8> {
    match id {
        FileId::Dev(d) => dev_blk(d),
        _ => None,
    }
}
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
    (DEV_PTS, "pts", S_IFDIR | 0o755, 0),
    (DEV_PTMX, "ptmx", S_IFCHR | 0o666, 0x502),
    // (27단계) /dev/shm -> /run/shm: musl의 sem_open과 shm_open이 여기에 파일을 만들어요(램디스크라 MAP_SHARED가 돼요).
    (DEV_SHM, "shm", S_IFLNK | 0o777, 0),
    (DEV_STDIN, "stdin", S_IFLNK | 0o777, 0),
    (DEV_STDOUT, "stdout", S_IFLNK | 0o777, 0),
    (DEV_STDERR, "stderr", S_IFLNK | 0o777, 0),
    (DEV_FD, "fd", S_IFLNK | 0o777, 0),
    (DEV_LOG, "log", S_IFLNK | 0o777, 0),
    (DEV_RTC, "rtc0", S_IFCHR | 0o600, RTC_DEVNO),
    (DEV_RTC_LINK, "rtc", S_IFLNK | 0o777, 0),
    (DEV_VSOCK, "vsock", S_IFCHR | 0o666, 0xa79),
];

/// (36단계) 표에 있어도 지금 기계에 없는 장치(RTC가 없으면 rtc0, rtc)
fn dev_hidden(d: u16) -> bool {
    matches!(d, DEV_RTC | DEV_RTC_LINK) && !crate::clock::rtc_present() || d == DEV_VSOCK && !crate::vsock::present()
}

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
    if let Some(i) = DISK.lock().iter().position(|d| d.name == name) {
        return Ok(DEV_BLK_BASE + i as u16);
    }
    DEV_TABLE.iter().find(|e| e.1 == name && !dev_hidden(e.0)).map(|e| e.0).ok_or(SysError::NotFound)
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
    } else if let Some(slot) = dev_blk(d) {
        (S_IFBLK | 0o660, disk_devno(slot))
    } else {
        let e = DEV_TABLE.iter().find(|e| e.0 == d && !dev_hidden(d)).ok_or(SysError::NotFound)?;
        (e.2, e.3)
    };
    let gid = match d {
        DEV_TTY1 | DEV_TTY | DEV_TTYS0 => 5, // tty 그룹
        _ if dev_blk(d).is_some() => 6,       // disk 그룹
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
        DEV_ROOT => {
            let mut v: Vec<DirEnt> = DEV_TABLE
                .iter()
                .filter(|e| !dev_hidden(e.0))
                .map(|e| DirEnt { name: String::from(e.1), ino: 1000 + e.0 as u64, mode: e.2 & S_IFMT, at: 0 })
                .collect();
            for (i, d) in DISK.lock().iter().enumerate() {
                v.push(DirEnt { name: d.name.clone(), ino: 1000 + (DEV_BLK_BASE + i as u16) as u64, mode: S_IFBLK, at: 0 });
            }
            Ok(v)
        }
        DEV_PTS => {
            let mut v: Vec<DirEnt> = crate::pty::list()
                .into_iter()
                .map(|n| DirEnt { name: alloc::format!("{}", n), ino: 3 + n as u64, mode: S_IFCHR, at: 0 })
                .collect();
            v.insert(0, DirEnt { name: String::from("ptmx"), ino: 2, mode: S_IFCHR, at: 0 });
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
        DEV_RTC_LINK => Ok(String::from("rtc0")),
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
        // (36단계) 리눅스는 RTC 인터럽트를 기다려요. 인터럽트를 켜는 ioctl이 없으니 기다릴 것도 없어요.
        DEV_RTC => Err(SysError::Invalid),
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
