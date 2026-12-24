//! 램디스크 파일 시스템: 메모리(커널 힙) 안에만 있는 파일 시스템. 루트(/)를 맡아요.
//!
//! 5단계부터 /disk 아래는 디스크 파일 시스템(diskfs.rs)이 맡고, 둘을 잇는 건 vfs.rs예요.
//! 램디스크의 파일은 모두 메모리에 있어서 전원을 끄면 사라져요.
//!
//! (19단계) 리눅스 프로그램(busybox의 ls -l, cp -a, ln -s, chmod, touch, tar ...)이 기대하는 것을 거의 다 갖췄어요.
//!   - 아이노드마다 권한(rwxr-xr-x), 주인(uid, gid), 링크 수, 세 가지 시각(atime 읽은 때, mtime 내용 바꾼 때,
//!     ctime 정보 바꾼 때)이 있어요.
//!   - 종류: 보통 파일, 디렉터리, 심볼릭 링크(다른 경로를 적어 둔 작은 파일), 이름 있는 파이프(FIFO).
//!   - 하드 링크: 디렉터리 두 곳의 이름이 같은 아이노드를 가리킬 수 있어요(ln). 링크 수가 0이 되고
//!     열어 둔 사람도 없어야 진짜로 지워요. 열어 둔 채로 지운 파일은 닫을 때까지 읽고 쓸 수 있어요(유닉스와 같아요).
//!   - 이름은 255바이트까지, 경로는 이름 하나씩 따라가요. 심볼릭 링크와 "..", 마운트는 vfs.rs가 처리해요.
//!
//! 구조는 유닉스 파일 시스템의 축소판이에요.
//!   - 아이노드(inode): 파일이나 디렉터리 하나. `nodes` 목록의 위치(번호)로 불러요. 0번이 루트(/).
//!   - 파일 아이노드는 내용(Vec<u8>)을, 디렉터리 아이노드는 (이름, 아이노드 번호) 목록을 가져요.
//!
//! 부팅할 때 커널 안에 들어 있는 초기 램디스크 이미지(build.rs가 만든 initrd.img)를 풀어
//! 처음 파일들(/bin의 프로그램, /etc의 설정 파일)을 채워요.

use crate::lock::IrqLock;
use crate::syscall::SysError;
use crate::vfs::{DirEnt, Meta, SetAttr, Time, S_IFDIR, S_IFIFO, S_IFLNK, S_IFMT, S_IFREG};
use alloc::string::String;
use alloc::vec::Vec;

mod undo; // (50단계) 명령 단위 되돌리기
pub use undo::Saved as SavedRam;

/// 이름 한 개의 최대 길이(리눅스와 같아요)
pub const MAX_NAME: usize = 255;
/// 파일 하나의 최대 크기, 파일 시스템 전체의 최대 크기. 커널 힙을 다 써 버리지 않게 막아요.
pub const MAX_FILE_SIZE: usize = 48 * 1024 * 1024; // (19단계) 4 MiB → 48 MiB
/// (40단계) 고쳐 쓴 파일 내용(힙에 있는 것)은 RAM의 절반까지예요(리눅스 tmpfs의 기본값과 같아요).
/// 19단계부터 96 MiB로 고정했었는데, 힙이 필요할 때 늘면서 RAM 크기를 따라가요. initrd를 그대로 가리키는 파일은 안 세요.
fn ram_limit() -> usize {
    (crate::memory::frame_stats().1 / 2) as usize
}
/// (40단계) 램디스크 파일이 커질 때 커널 몫으로 남겨 두는 메모리. 이보다 적게 남으면 ENOSPC예요.
const RAM_MARGIN: u64 = 2 * 1024 * 1024;

/// (40단계) 파일 내용. 램디스크 이미지에서 온 파일은 부트로더가 올린 initrd를 그 자리에서 가리켜요
/// (Static, 힙으로 복사하지 않아요). 처음 고칠 때 힙으로 옮겨요(Owned).
pub enum FileData {
    Owned(Vec<u8>),
    Static(&'static [u8]),
}

impl core::ops::Deref for FileData {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            FileData::Owned(v) => v,
            FileData::Static(s) => s,
        }
    }
}

impl FileData {
    /// 힙에 있는 고칠 수 있는 내용. Static이면 여기서 복사해요(extra는 곧 늘릴 만큼, 미리 자리를 잡아요).
    fn make_mut(&mut self, extra: usize) -> Result<&mut Vec<u8>, SysError> {
        if let FileData::Static(s) = self {
            let mut v = Vec::new();
            v.try_reserve_exact(s.len() + extra).map_err(|_| SysError::NoSpace)?;
            v.extend_from_slice(s);
            *self = FileData::Owned(v);
        }
        match self {
            FileData::Owned(v) => Ok(v),
            FileData::Static(_) => unreachable!(),
        }
    }
}

pub enum Kind {
    File(FileData),
    /// (이름, 아이노드, 자리표). 자리표는 넣은 순서대로 커지기만 해요: 목록을 읽는 사이에 앞의 것을 지워도 읽던 자리가 안 밀려요.
    Dir(Vec<(String, usize, u64)>),
    Symlink(String),
    Fifo,
    /// (20단계) AF_UNIX 소켓 이름(bind가 만들어요)
    Sock,
}

pub struct Inode {
    pub kind: Kind,
    /// 권한 비트(0o7777). 종류 비트는 kind에서 나와요.
    pub perm: u32,
    pub uid: u32,
    pub gid: u32,
    /// 이 아이노드를 가리키는 이름 수. 디렉터리는 2 + 하위 디렉터리 수(".."들)예요.
    pub nlink: u32,
    /// 열린 파일(OpenFile)이 몇 개 가리키는지. 링크 수와 이것이 모두 0이 되면 지워요.
    pub opens: u32,
    pub atime: Time,
    pub mtime: Time,
    pub ctime: Time,
    /// (51단계) 부팅 램디스크에서 온 뒤로 내용이 한 번도 안 바뀌었나요? 바뀌면 꺼지고 다시 켜지지 않아요.
    image: bool,
}

pub struct FileSystem {
    /// 아이노드 목록. 지운 아이노드는 None으로 비워 두고 나중에 다시 써요.
    nodes: Vec<Option<Inode>>,
    /// 빈 칸 번호들(다시 쓸 자리)
    free: Vec<usize>,
    /// (27단계) 칸마다 몇 번 다시 쓰였나. stat의 아이노드 번호에 섞어서, 지운 파일의 번호가 곧바로
    /// 새 파일에 다시 나오지 않게 해요. musl의 sem_open은 (장치, 아이노드)가 같으면 이미 붙인 세마포어를
    /// 돌려줘서, 지웠지만 아직 붙어 있는 세마포어와 새 세마포어가 섞였어요(Python multiprocessing이 멈췄어요).
    gens: Vec<u32>,
    /// 파일 내용의 총 바이트 수
    total: usize,
    /// (40단계) total 가운데 initrd를 그대로 가리키는(FileData::Static) 바이트
    static_bytes: usize,
}

pub static FS_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("ramfs", crate::lock::rank::DISK);
pub static FS: IrqLock<Option<FileSystem>> = IrqLock::named(&FS_CLASS, None);

pub const ROOT: usize = 0;

/// 디렉터리 목록 한 줄 (옛 list 시스템 호출용)
pub struct ListEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: usize,
}

/// 부팅 때 한 번: 빈 파일 시스템을 만들고 초기 램디스크 이미지를 풀어요.
/// (파일 수, 총 바이트 수)를 돌려줘요.
///
/// 이미지 형식 (19단계, "MYOSINI2"): 파일 수 u32 | 파일마다: 경로 길이 u16 | 경로 | 모드 u32 | uid u32 | gid u32 | 내용 길이 u32 | 내용
///   모드는 리눅스의 st_mode(종류 + 권한). 심볼릭 링크면 내용이 가리키는 경로예요.
/// 옛 형식("MYOSINIT", 모드 칸 없음)도 읽어요(모두 보통 파일, 0755).
/// (32단계) 램디스크 없이(루트가 디스크) 켤 때: 빈 루트 하나만. tmpfs 마운트가 이 안에 생겨요.
pub fn init_empty() {
    let mut fs = FileSystem { nodes: Vec::new(), free: Vec::new(), gens: Vec::new(), total: 0, static_bytes: 0 };
    fs.nodes.push(Some(Inode::new(Kind::Dir(Vec::new()), 0o755, 0, 0, Time::now())));
    *FS.lock() = Some(fs);
}

pub fn init(image: &[u8]) -> Result<(usize, usize), &'static str> {
    let now = Time::now();
    let mut fs = FileSystem { nodes: Vec::new(), free: Vec::new(), gens: Vec::new(), total: 0, static_bytes: 0 };
    fs.nodes.push(Some(Inode::new(Kind::Dir(Vec::new()), 0o755, 0, 0, now)));
    let mut reader = Reader { bytes: image, pos: 0 };
    let magic = reader.take(8)?;
    let v2 = match magic {
        b"MYOSINI2" => true,
        b"MYOSINIT" => false,
        _ => return Err("initrd: wrong magic"),
    };
    let count = u32::from_le_bytes(reader.take(4)?.try_into().unwrap());
    for _ in 0..count {
        let path_len = u16::from_le_bytes(reader.take(2)?.try_into().unwrap()) as usize;
        let path = core::str::from_utf8(reader.take(path_len)?).map_err(|_| "initrd: bad path")?;
        let mode = if v2 { u32::from_le_bytes(reader.take(4)?.try_into().unwrap()) } else { S_IFREG | 0o755 };
        let (uid, gid) = if v2 {
            (u32::from_le_bytes(reader.take(4)?.try_into().unwrap()), u32::from_le_bytes(reader.take(4)?.try_into().unwrap()))
        } else {
            (0, 0)
        };
        let data_len = u32::from_le_bytes(reader.take(4)?.try_into().unwrap()) as usize;
        let data = reader.take(data_len)?;
        // 경로의 디렉터리들(/bin 등)을 먼저 만들고 파일을 넣어요.
        let (parent_path, name) = match path.rfind('/') {
            Some(slash) => (&path[..slash], &path[slash + 1..]),
            None => return Err("initrd: relative path"),
        };
        let parent = fs.mkdir_all(parent_path).map_err(|_| "initrd: cannot make directory")?;
        let perm = mode & 0o7777;
        match mode & S_IFMT {
            S_IFDIR => {
                let dir = fs.mkdir_all(path).map_err(|_| "initrd: cannot make directory")?;
                fs.inode_mut(dir).map(|n| {
                    n.perm = perm;
                    n.uid = uid;
                    n.gid = gid;
                }).map_err(|_| "initrd")?;
            }
            S_IFLNK => {
                let target = core::str::from_utf8(data).map_err(|_| "initrd: bad link")?;
                fs.symlink(parent, name, target, uid, gid).map_err(|_| "initrd: cannot make link")?;
            }
            _ => {
                let inode = fs.create(parent, name, perm, uid, gid).map_err(|_| "initrd: cannot create file")?;
                // (40단계) 복사하지 않고 initrd 안을 그대로 가리켜요. initrd는 부트로더가 올린 그 자리에 계속 있어요.
                let data: &'static [u8] = unsafe { core::slice::from_raw_parts(data.as_ptr(), data.len()) };
                fs.set_static(inode, data).map_err(|_| "initrd: file too big")?;
            }
        }
    }
    // 누구나 쓰는 임시 폴더(스티키 비트: 남의 파일은 못 지워요)와 root의 집
    for (dir, perm) in [("/tmp", 0o1777), ("/root", 0o700), ("/home", 0o755), ("/var", 0o755), ("/var/log", 0o755),
                        ("/var/tmp", 0o1777), ("/mnt", 0o755), ("/proc", 0o555), ("/dev", 0o755), ("/sys", 0o555)] {
        if let Ok(ino) = fs.mkdir_all(dir) {
            if let Ok(n) = fs.inode_mut(ino) {
                n.perm = perm;
            }
        }
    }
    let total = fs.total;
    *FS.lock() = Some(fs);
    Ok((count as usize, total))
}

/// 바이트 배열을 앞에서부터 잘라 읽는 도우미
struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], &'static str> {
        let end = self.pos.checked_add(n).filter(|&e| e <= self.bytes.len()).ok_or("initrd: truncated")?;
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }
}

/// 경로를 글자로만 정리해요: cwd 기준 상대 경로를 절대 경로로 바꾸고 ".", "..", 빈 칸("//")을 없애요.
/// 예: cwd "/docs", path "../bin/./ls" -> "/bin/ls"
/// (19단계) 심볼릭 링크를 따라가는 진짜 경로 풀기는 vfs::walk예요. 이건 이름 만들기에만 써요.
pub fn resolve(cwd: &str, path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let start = if path.starts_with('/') { "" } else { cwd };
    for part in start.split('/').chain(path.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            name => parts.push(name),
        }
    }
    let mut out = String::new();
    for part in &parts {
        out.push('/');
        out.push_str(part);
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

impl Inode {
    fn new(kind: Kind, perm: u32, uid: u32, gid: u32, now: Time) -> Inode {
        let nlink = if matches!(kind, Kind::Dir(_)) { 2 } else { 1 };
        Inode { kind, perm: perm & 0o7777, uid, gid, nlink, opens: 0, atime: now, mtime: now, ctime: now, image: false }
    }

    fn type_bits(&self) -> u32 {
        match self.kind {
            Kind::File(_) => S_IFREG,
            Kind::Dir(_) => S_IFDIR,
            Kind::Symlink(_) => S_IFLNK,
            Kind::Fifo => S_IFIFO,
            Kind::Sock => crate::vfs::S_IFSOCK,
        }
    }

    fn size(&self) -> usize {
        match &self.kind {
            Kind::File(d) => d.len(),
            Kind::Dir(e) => (e.len() + 2) * 32,
            Kind::Symlink(t) => t.len(),
            Kind::Fifo | Kind::Sock => 0,
        }
    }
}

impl FileSystem {
    fn inode(&self, ino: usize) -> Result<&Inode, SysError> {
        self.nodes.get(ino).and_then(|n| n.as_ref()).ok_or(SysError::NotFound)
    }

    fn inode_mut(&mut self, ino: usize) -> Result<&mut Inode, SysError> {
        self.nodes.get_mut(ino).and_then(|n| n.as_mut()).ok_or(SysError::NotFound)
    }

    fn entries(&self, dir: usize) -> Result<&Vec<(String, usize, u64)>, SysError> {
        match &self.inode(dir)?.kind {
            Kind::Dir(e) => Ok(e),
            _ => Err(SysError::NotDir),
        }
    }

    fn entries_mut(&mut self, dir: usize) -> Result<&mut Vec<(String, usize, u64)>, SysError> {
        match &mut self.inode_mut(dir)?.kind {
            Kind::Dir(e) => Ok(e),
            _ => Err(SysError::NotDir),
        }
    }

    /// initrd를 그대로 가리키는 파일이면 그 바이트
    pub fn static_bytes(&self, ino: usize) -> Option<&'static [u8]> {
        match &self.inode(ino).ok()?.kind {
            Kind::File(FileData::Static(s)) => Some(s),
            _ => None,
        }
    }

    /// 디렉터리 끝에 이름 하나를 더해요.
    fn link_in(&mut self, dir: usize, name: &str, ino: usize) -> Result<(), SysError> {
        let list = self.entries_mut(dir)?;
        let at = list.last().map_or(1, |e| e.2 + 1);
        list.push((String::from(name), ino, at));
        Ok(())
    }

    fn add_node(&mut self, node: Inode) -> usize {
        match self.free.pop() {
            Some(free) => {
                self.nodes[free] = Some(node);
                free
            }
            None => {
                self.nodes.push(Some(node));
                self.nodes.len() - 1
            }
        }
    }

    /// 아무도 가리키지 않고 열어 둔 사람도 없으면 진짜로 지워요.
    fn maybe_free(&mut self, ino: usize) {
        let gone = matches!(self.nodes.get(ino), Some(Some(n)) if n.nlink == 0 && n.opens == 0);
        if gone && ino != ROOT {
            if let Some(Inode { kind: Kind::File(d), .. }) = &self.nodes[ino] {
                self.total -= d.len();
                if matches!(d, FileData::Static(_)) {
                    self.static_bytes -= d.len();
                }
            }
            self.nodes[ino] = None;
            if self.gens.len() <= ino {
                self.gens.resize(ino + 1, 0);
            }
            self.gens[ino] = self.gens[ino].wrapping_add(1);
            crate::shm::forget(ino); // (27단계) MAP_SHARED 페이지 표의 몫도 내려놔요.
            crate::xattr::forget(ino); // (48단계) 확장 속성과 봉인
            self.free.push(ino);
        }
    }

    fn check_name(name: &str) -> Result<(), SysError> {
        if name.is_empty() || name == "." || name == ".." || name.contains('/') {
            return Err(SysError::Invalid);
        }
        if name.len() > MAX_NAME {
            return Err(SysError::NameTooLong);
        }
        Ok(())
    }

    /// (32단계) 어디에도 걸리지 않은 새 디렉터리(tmpfs 마운트의 루트)
    pub fn new_detached_dir(&mut self, perm: u32, uid: u32, gid: u32) -> usize {
        self.add_node(Inode::new(Kind::Dir(Vec::new()), perm, uid, gid, Time::now()))
    }

    /// (32단계) tmpfs를 내릴 때: 디렉터리 아래를 모두 지우고 디렉터리 자신도 비워요(열린 파일은 닫힐 때 지워져요).
    pub fn remove_tree(&mut self, dir: usize) {
        if dir == ROOT {
            return;
        }
        let list = match self.entries(dir) {
            Ok(e) => e.clone(),
            Err(_) => return,
        };
        for (name, child, _) in list {
            if matches!(self.inode(child).map(|n| matches!(n.kind, Kind::Dir(_))), Ok(true)) {
                self.remove_tree(child);
                let _ = self.entries_mut(dir).map(|e| e.retain(|x| x.0 != name));
            } else {
                let _ = self.detach(dir, &name, child);
            }
        }
        if let Ok(n) = self.inode_mut(dir) {
            n.nlink = 0;
        }
        self.maybe_free(dir);
    }

    /// 디렉터리 dir 안에서 이름 name을 찾아요.
    pub fn lookup(&self, dir: usize, name: &str) -> Result<usize, SysError> {
        self.entries(dir)?.iter().find(|e| e.0 == name).map(|e| e.1).ok_or(SysError::NotFound)
    }

    /// 새 아이노드를 dir 안에 name으로 걸어요. 이미 있으면 Exists.
    fn insert(&mut self, dir: usize, name: &str, node: Inode) -> Result<usize, SysError> {
        Self::check_name(name)?;
        if self.lookup(dir, name).is_ok() {
            return Err(SysError::Exists);
        }
        let is_dir = matches!(node.kind, Kind::Dir(_));
        let ino = self.add_node(node);
        let now = Time::now();
        self.link_in(dir, name, ino)?;
        let d = self.inode_mut(dir)?;
        d.mtime = now;
        d.ctime = now;
        if is_dir {
            d.nlink += 1;
        }
        Ok(ino)
    }

    pub fn create(&mut self, dir: usize, name: &str, perm: u32, uid: u32, gid: u32) -> Result<usize, SysError> {
        self.insert(dir, name, Inode::new(Kind::File(FileData::Owned(Vec::new())), perm, uid, gid, Time::now()))
    }

    pub fn mkdir(&mut self, dir: usize, name: &str, perm: u32, uid: u32, gid: u32) -> Result<usize, SysError> {
        self.insert(dir, name, Inode::new(Kind::Dir(Vec::new()), perm, uid, gid, Time::now()))
    }

    pub fn mkfifo(&mut self, dir: usize, name: &str, perm: u32, uid: u32, gid: u32) -> Result<usize, SysError> {
        self.insert(dir, name, Inode::new(Kind::Fifo, perm, uid, gid, Time::now()))
    }

    /// (20단계) AF_UNIX 소켓의 이름
    pub fn mksock(&mut self, dir: usize, name: &str, perm: u32, uid: u32, gid: u32) -> Result<usize, SysError> {
        self.insert(dir, name, Inode::new(Kind::Sock, perm, uid, gid, Time::now()))
    }

    pub fn symlink(&mut self, dir: usize, name: &str, target: &str, uid: u32, gid: u32) -> Result<usize, SysError> {
        if target.is_empty() {
            return Err(SysError::NotFound);
        }
        if target.len() > 4095 {
            return Err(SysError::NameTooLong);
        }
        self.insert(dir, name, Inode::new(Kind::Symlink(String::from(target)), 0o777, uid, gid, Time::now()))
    }

    /// 하드 링크: 이미 있는 아이노드 ino에 새 이름을 하나 더 붙여요. 디렉터리는 안 돼요.
    pub fn link(&mut self, dir: usize, name: &str, ino: usize) -> Result<(), SysError> {
        Self::check_name(name)?;
        if matches!(self.inode(ino)?.kind, Kind::Dir(_)) {
            return Err(SysError::Perm);
        }
        if self.lookup(dir, name).is_ok() {
            return Err(SysError::Exists);
        }
        let now = Time::now();
        self.link_in(dir, name, ino)?;
        let n = self.inode_mut(ino)?;
        n.nlink += 1;
        n.ctime = now;
        let d = self.inode_mut(dir)?;
        d.mtime = now;
        d.ctime = now;
        Ok(())
    }

    /// 파일(디렉터리가 아닌 것)의 이름 하나를 지워요.
    pub fn unlink(&mut self, dir: usize, name: &str) -> Result<(), SysError> {
        let ino = self.lookup(dir, name)?;
        if matches!(self.inode(ino)?.kind, Kind::Dir(_)) {
            return Err(SysError::IsDir);
        }
        self.detach(dir, name, ino)
    }

    /// 빈 디렉터리를 지워요.
    pub fn rmdir(&mut self, dir: usize, name: &str) -> Result<(), SysError> {
        let ino = self.lookup(dir, name)?;
        match &self.inode(ino)?.kind {
            Kind::Dir(e) if !e.is_empty() => return Err(SysError::NotEmpty),
            Kind::Dir(_) => {}
            _ => return Err(SysError::NotDir),
        }
        if ino == ROOT {
            return Err(SysError::Busy);
        }
        self.detach(dir, name, ino)
    }

    fn detach(&mut self, dir: usize, name: &str, ino: usize) -> Result<(), SysError> {
        let now = Time::now();
        let is_dir = matches!(self.inode(ino)?.kind, Kind::Dir(_));
        self.entries_mut(dir)?.retain(|e| e.0 != name);
        let d = self.inode_mut(dir)?;
        d.mtime = now;
        d.ctime = now;
        if is_dir {
            d.nlink -= 1;
        }
        let n = self.inode_mut(ino)?;
        n.ctime = now;
        n.nlink = if is_dir { 0 } else { n.nlink - 1 };
        self.maybe_free(ino);
        Ok(())
    }

    /// 이름 바꾸기/옮기기. new 자리에 무언가 있으면 바꿔치기해요(리눅스 rename 규칙).
    pub fn rename(&mut self, odir: usize, oname: &str, ndir: usize, nname: &str) -> Result<(), SysError> {
        Self::check_name(nname)?;
        let ino = self.lookup(odir, oname)?;
        let moving_dir = matches!(self.inode(ino)?.kind, Kind::Dir(_));
        if odir == ndir && oname == nname {
            return Ok(());
        }
        if let Ok(existing) = self.lookup(ndir, nname) {
            if existing == ino {
                // 같은 파일의 두 하드 링크: 리눅스는 아무것도 안 해요.
                return Ok(());
            }
            let target_dir = matches!(self.inode(existing)?.kind, Kind::Dir(_));
            match (moving_dir, target_dir) {
                (true, false) => return Err(SysError::NotDir),
                (false, true) => return Err(SysError::IsDir),
                (true, true) => self.rmdir(ndir, nname)?,
                (false, false) => self.unlink(ndir, nname)?,
            }
        }
        let now = Time::now();
        // 옛 자리에서 빼고 새 자리에 넣어요. 링크 수는 그대로(디렉터리면 부모 둘의 ".." 수만 바뀌어요).
        self.entries_mut(odir)?.retain(|e| e.0 != oname);
        self.link_in(ndir, nname, ino)?;
        if moving_dir && odir != ndir {
            self.inode_mut(odir)?.nlink -= 1;
            self.inode_mut(ndir)?.nlink += 1;
        }
        for d in [odir, ndir] {
            let d = self.inode_mut(d)?;
            d.mtime = now;
            d.ctime = now;
        }
        self.inode_mut(ino)?.ctime = now;
        Ok(())
    }

    /// (48단계) renameat2(RENAME_EXCHANGE): 두 이름이 가리키는 것을 맞바꿔요.
    pub fn exchange(&mut self, a: usize, an: &str, b: usize, bn: &str) -> Result<(), SysError> {
        let (x, y) = (self.lookup(a, an)?, self.lookup(b, bn)?);
        if x == y {
            return Ok(());
        }
        let is_dir = |s: &Self, i| s.inode(i).map(|n| matches!(n.kind, Kind::Dir(_)));
        let (xd, yd) = (is_dir(self, x)?, is_dir(self, y)?);
        for (dir, name, new) in [(a, an, y), (b, bn, x)] {
            if let Some(e) = self.entries_mut(dir)?.iter_mut().find(|e| e.0 == name) {
                e.1 = new;
            }
        }
        if a != b && xd != yd {
            let (up, down) = if xd { (b, a) } else { (a, b) };
            self.inode_mut(up)?.nlink += 1;
            self.inode_mut(down)?.nlink -= 1;
        }
        let now = Time::now();
        for i in [a, b] {
            let d = self.inode_mut(i)?;
            d.mtime = now;
            d.ctime = now;
        }
        for i in [x, y] {
            self.inode_mut(i)?.ctime = now;
        }
        Ok(())
    }

    /// 경로의 디렉터리를 모두 만들어요(이미 있으면 넘어가요). 초기 이미지를 풀 때 써요. 마지막 디렉터리 번호를 줘요.
    fn mkdir_all(&mut self, path: &str) -> Result<usize, SysError> {
        let mut dir = ROOT;
        for name in path.split('/').filter(|p| !p.is_empty()) {
            dir = match self.lookup(dir, name) {
                Ok(i) => i,
                Err(SysError::NotFound) => self.mkdir(dir, name, 0o755, 0, 0)?,
                Err(e) => return Err(e),
            };
        }
        Ok(dir)
    }

    pub fn meta(&self, ino: usize) -> Result<Meta, SysError> {
        let n = self.inode(ino)?;
        let size = n.size() as u64;
        Ok(Meta {
            mode: n.type_bits() | n.perm,
            uid: n.uid,
            gid: n.gid,
            nlink: n.nlink,
            size,
            atime: n.atime,
            mtime: n.mtime,
            ctime: n.ctime,
            rdev: 0,
            blocks: size.div_ceil(4096) * 8,
            blksize: 4096,
            ino: self.stat_ino(ino),
            dev: crate::vfs::DEV_RAM,
        })
    }

    /// stat과 getdents가 보여 줄 아이노드 번호: 칸 번호 + 1, 그 칸을 다시 쓴 횟수는 위 32비트에.
    fn stat_ino(&self, ino: usize) -> u64 {
        let gen = self.gens.get(ino).copied().unwrap_or(0) as u64;
        (ino as u64 + 1) | (gen << 32)
    }

    pub fn is_dir(&self, ino: usize) -> Result<bool, SysError> {
        Ok(matches!(self.inode(ino)?.kind, Kind::Dir(_)))
    }

    pub fn size(&self, ino: usize) -> Result<usize, SysError> {
        Ok(self.inode(ino)?.size())
    }

    pub fn readlink(&self, ino: usize) -> Result<String, SysError> {
        match &self.inode(ino)?.kind {
            Kind::Symlink(t) => Ok(t.clone()),
            _ => Err(SysError::Invalid),
        }
    }

    pub fn setattr(&mut self, ino: usize, attr: &SetAttr) -> Result<(), SysError> {
        let now = Time::now();
        if let Some(len) = attr.size {
            self.set_size(ino, len as usize)?;
        }
        let n = self.inode_mut(ino)?;
        if let Some(m) = attr.mode {
            n.perm = m & 0o7777;
        }
        if let Some(u) = attr.uid {
            n.uid = u;
        }
        if let Some(g) = attr.gid {
            n.gid = g;
        }
        if let Some(t) = attr.atime {
            n.atime = t;
        }
        if let Some(t) = attr.mtime {
            n.mtime = t;
        }
        n.ctime = now;
        Ok(())
    }

    /// 열린 파일이 하나 생겼어요/없어졌어요(지운 파일을 닫을 때까지 남겨 두려고 세요).
    pub fn opened(&mut self, ino: usize) {
        if let Ok(n) = self.inode_mut(ino) {
            n.opens += 1;
        }
    }

    pub fn closed(&mut self, ino: usize) {
        if let Ok(n) = self.inode_mut(ino) {
            n.opens = n.opens.saturating_sub(1);
        }
        self.maybe_free(ino);
    }

    /// offset부터 buf 크기만큼 읽어요. 읽은 바이트 수를 돌려줘요(파일 끝이면 0).
    pub fn read(&self, ino: usize, offset: usize, buf: &mut [u8]) -> Result<usize, SysError> {
        let data = self.data(ino)?;
        if offset >= data.len() {
            return Ok(0);
        }
        let len = buf.len().min(data.len() - offset);
        buf[..len].copy_from_slice(&data[offset..offset + len]);
        Ok(len)
    }

    /// 파일 내용 전체(프로그램을 실행할 때 ELF를 읽으려고 써요)
    pub fn data(&self, ino: usize) -> Result<&[u8], SysError> {
        match &self.inode(ino)?.kind {
            Kind::File(d) => Ok(d),
            Kind::Dir(_) => Err(SysError::IsDir),
            _ => Err(SysError::Invalid),
        }
    }

    /// (42단계) 램디스크 이미지 그대로인(고친 적 없는) 파일이면 그 내용을 'static으로 줘요. 아니면 None.
    pub fn static_data(&self, ino: usize) -> Option<&'static [u8]> {
        match &self.inode(ino).ok()?.kind {
            Kind::File(FileData::Static(s)) => Some(s),
            _ => None,
        }
    }

    /// (40단계) 램디스크 이미지의 파일: 내용을 복사하지 않고 그 자리를 가리켜요.
    fn set_static(&mut self, ino: usize, bytes: &'static [u8]) -> Result<(), SysError> {
        if bytes.len() > MAX_FILE_SIZE {
            return Err(SysError::FileTooBig);
        }
        let n = self.inode_mut(ino)?;
        let Kind::File(data) = &mut n.kind else {
            return Err(SysError::IsDir);
        };
        let old = data.len();
        *data = FileData::Static(bytes);
        n.image = true;
        self.total = self.total + bytes.len() - old;
        self.static_bytes += bytes.len();
        Ok(())
    }

    /// (51단계) 호스트가 준 그대로인 파일인가요?
    pub fn is_image(&self, ino: usize) -> bool {
        self.inode(ino).is_ok_and(|n| n.image)
    }

    /// (51단계) 이제부터 내용이 바뀔 수 있어요(쓰기, 크기 바꾸기, 쓸 수 있는 MAP_SHARED).
    pub fn not_image(&mut self, ino: usize) {
        if let Ok(n) = self.inode_mut(ino) {
            n.image = false;
        }
    }

    /// offset 위치에 써요. 파일보다 뒤에 쓰면 그 사이는 0으로 채워 늘려요.
    pub fn write(&mut self, ino: usize, offset: usize, bytes: &[u8]) -> Result<usize, SysError> {
        self.not_image(ino);
        let owned = self.total - self.static_bytes;
        let now = Time::now();
        let n = self.inode_mut(ino)?;
        let Kind::File(data) = &mut n.kind else {
            return Err(SysError::IsDir);
        };
        let end = offset.checked_add(bytes.len()).ok_or(SysError::FileTooBig)?;
        let grow = end.saturating_sub(data.len());
        if end > MAX_FILE_SIZE {
            return Err(SysError::FileTooBig);
        }
        // (40단계) 힙은 필요할 때 늘어요. RAM 절반을 넘거나 메모리가 모자라면 커널이 멈추지 않게 ENOSPC예요.
        let was_static = match data {
            FileData::Static(st) => Some(st.len()),
            FileData::Owned(_) => None,
        };
        let need = if was_static.is_some() { end.max(data.len()) } else { grow };
        if owned + need > ram_limit() || need as u64 + RAM_MARGIN > crate::allocator::available() {
            return Err(SysError::NoSpace);
        }
        let data = data.make_mut(grow)?;
        if end > data.len() {
            if end > data.capacity() {
                // 두 배씩 늘려서 여러 번 쓰기가 빠르게 해요. 새 자리를 잡는 동안 옛 내용도 메모리에 있어서,
                // 두 배를 잡을 메모리가 없으면 꼭 필요한 만큼만 잡아요.
                let avail = crate::allocator::available().saturating_sub(RAM_MARGIN) as usize;
                let double = end.max(data.capacity() * 2);
                let new_cap = if double <= avail { double } else { end };
                if new_cap > avail {
                    return Err(SysError::NoSpace);
                }
                data.try_reserve_exact(new_cap - data.len()).map_err(|_| SysError::NoSpace)?;
            }
            data.resize(end, 0);
        }
        data[offset..end].copy_from_slice(bytes);
        n.mtime = now;
        n.ctime = now;
        self.total += grow;
        if let Some(len) = was_static {
            self.static_bytes -= len;
        }
        Ok(bytes.len())
    }

    /// (45단계 점검) shm.rs가 표의 페이지를 버리기 전에: 그 내용이 파일과 다르면 옮겨 적어요. 파일 끝 뒤는 버려요.
    /// 시각은 안 바꿔요. 옮겨 적을 메모리가 없으면 false.
    pub fn settle(&mut self, ino: usize, offset: usize, page: &[u8]) -> bool {
        let Ok(n) = self.inode_mut(ino) else { return true };
        let Kind::File(data) = &mut n.kind else { return true };
        let len = data.len();
        let end = len.min(offset + page.len());
        if offset >= end || data[offset..end] == page[..end - offset] {
            return true;
        }
        let was_static = matches!(data, FileData::Static(_));
        if was_static && len as u64 + RAM_MARGIN > crate::allocator::available() {
            return false;
        }
        let Ok(d) = data.make_mut(0) else { return false };
        d[offset..end].copy_from_slice(&page[..end - offset]);
        if was_static {
            self.static_bytes -= len;
        }
        true
    }

    /// 파일 길이를 len으로(줄이거나 0으로 늘리기).
    pub fn set_size(&mut self, ino: usize, len: usize) -> Result<(), SysError> {
        self.not_image(ino);
        let total = self.total;
        let owned = self.total - self.static_bytes;
        let now = Time::now();
        let n = self.inode_mut(ino)?;
        let Kind::File(data) = &mut n.kind else {
            return Err(SysError::IsDir);
        };
        if len > MAX_FILE_SIZE {
            return Err(SysError::FileTooBig);
        }
        let old = data.len();
        if let FileData::Static(st) = data {
            if len <= old {
                // (40단계) 줄이기만 하면 복사하지 않아요(O_TRUNC는 빈 파일).
                *data = if len == 0 { FileData::Owned(Vec::new()) } else { FileData::Static(&st[..len]) };
                n.mtime = now;
                n.ctime = now;
                self.total = total + len - old;
                self.static_bytes = self.static_bytes + if len == 0 { 0 } else { len } - old;
                return Ok(());
            }
        }
        let was_static = matches!(data, FileData::Static(_));
        let need = if was_static { len } else { len.saturating_sub(old) };
        if len > old && (owned + need > ram_limit() || need as u64 + RAM_MARGIN > crate::allocator::available()) {
            return Err(SysError::NoSpace);
        }
        let data = data.make_mut(len.saturating_sub(old))?;
        if len > old {
            data.try_reserve_exact(len - old).map_err(|_| SysError::NoSpace)?;
        }
        data.resize(len, 0);
        if len < old / 2 {
            data.shrink_to_fit();
        }
        n.mtime = now;
        n.ctime = now;
        self.total = total + len - old;
        if was_static {
            self.static_bytes -= old;
        }
        Ok(())
    }

    pub fn touch_atime(&mut self, ino: usize) {
        if let Ok(n) = self.inode_mut(ino) {
            n.atime = Time::now();
        }
    }

    /// (40단계) 파일 내용 가운데 힙에 있는 바이트(initrd를 그대로 가리키는 파일은 빼요). /proc/meminfo의 Cached.
    pub fn heap_bytes(&self) -> usize {
        self.total - self.static_bytes
    }

    /// df용: (파일 내용 총 바이트, 쓰는 아이노드 수, 전체 크기 제한)
    /// (40단계) 한도는 initrd 몫 + RAM 절반이에요.
    pub fn usage(&self) -> (usize, usize, usize) {
        (self.total, self.nodes.len() - self.free.len(), self.static_bytes + ram_limit())
    }

    /// 디렉터리 안의 항목들(넣은 순서). "."과 ".."은 vfs가 붙여요.
    pub fn readdir(&self, dir: usize) -> Result<Vec<DirEnt>, SysError> {
        let mut out = Vec::new();
        for (name, child, at) in self.entries(dir)? {
            let mode = self.inode(*child).map(|n| n.type_bits()).unwrap_or(S_IFREG);
            out.push(DirEnt { name: name.clone(), ino: self.stat_ino(*child), mode, at: *at });
        }
        Ok(out)
    }
}
