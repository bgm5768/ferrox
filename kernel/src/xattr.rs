//! 48단계: 확장 속성(xattr). 파일에 붙이는 "이름 = 값" 쪽지예요(cp -a, tar, Python의 shutil.copy2가 옮겨요).
//!
//! 어디에 두나
//!   - 램디스크·tmpfs: 아이노드 번호로 찾는 옆 표(TABLE). 아이노드가 사라질 때 함께 지워요(fs.rs의 maybe_free).
//!   - 디스크(MyFS): 아이노드의 예비 칸 하나에 블록 번호를 적고, 그 4 KiB 블록에 모두 담아요(ext2의 i_file_acl과
//!     같은 방식). 예비 칸은 늘 0이었으니 옛 디스크는 "속성 없음"으로 읽혀요. 옛 커널이 이 디스크를 쓰면 속성만
//!     잃어요(그 블록은 빈 곳으로 돌아오지 않아요). 한 파일의 속성이 블록 하나를 넘으면 ENOSPC예요.
//!   - /proc, /sys, /dev, 파이프, 소켓: 없어요(EOPNOTSUPP).
//!
//! 이름 공간(리눅스 규칙)
//!   - user.*     보통 파일과 디렉터리에만. 읽기 권한으로 읽고 쓰기 권한으로 바꿔요. 스티키 디렉터리는 주인만.
//!   - trusted.*  root만. 남에게는 없는 것처럼 보여요.
//!   - security.* 아무나 읽고 root만 바꿔요. security.capability는 받지 않아요: 이 커널은 파일 capability를 보지
//!                않는데, 받아 두면 "권한을 줬다"고 믿게 되니까요.
//!   - system.posix_acl_* 등 나머지: EOPNOTSUPP.
//!
//! 크기 제한: 이름 255바이트, 값 64 KiB. 램에 두는 것은 파일 하나에 64 KiB, 모두 합쳐 RAM의 1/64(최대 8 MiB)까지고,
//! 보통 사용자는 그 3/4까지만 채울 수 있어요. 넘으면 ENOSPC예요(커널 메모리를 끝없이 쓰지 못하게).

use crate::fs::FS;
use crate::linux::write_user;
use crate::linuxfs as lfs;
use crate::lock::{IrqLock, LockClass};
use crate::syscall::{self, Registers, SysError, SysResult};
use crate::task::Handle;
use crate::vfs::{self, FileId};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

pub type Attrs = Vec<(Vec<u8>, Vec<u8>)>;

const NAME_MAX: usize = 255;
const VALUE_MAX: u64 = 65536;
/// 램에 두는 파일 하나의 속성 합계
const RAM_FILE_MAX: usize = 65536;
/// 속성 하나마다 더 세는 값(표와 Vec 머리)
const OVERHEAD: usize = 64;

const XATTR_CREATE: u64 = 1;
const XATTR_REPLACE: u64 = 2;

pub static CLASS: LockClass = LockClass::new("xattr", crate::lock::rank::XATTR);

struct Table {
    files: BTreeMap<usize, Attrs>,
    bytes: usize,
}

/// 램디스크 아이노드 번호 -> 속성들
static TABLE: IrqLock<Table> = IrqLock::named(&CLASS, Table { files: BTreeMap::new(), bytes: 0 });

pub fn cost(a: &Attrs) -> usize {
    a.iter().map(|(n, v)| n.len() + v.len() + OVERHEAD).sum()
}

/// 램디스크 아이노드가 사라져요(램디스크 락 안에서 불려요).
pub fn forget(ino: usize) {
    {
        let mut t = TABLE.lock();
        if let Some(a) = t.files.remove(&ino) {
            t.bytes -= cost(&a);
        }
    }
    crate::fsmisc::forget_seals(ino);
}

// ---- 디스크 블록 모양 ------------------------------------------------------------------------
//   "XATR" | 항목 수 u16 | 쓴 바이트 u16 | 항목마다: 이름 길이 u8, 0, 값 길이 u16, 이름, 값

const MAGIC: &[u8; 4] = b"XATR";

pub(crate) fn encode(a: &Attrs) -> Result<Vec<u8>, SysError> {
    let mut b = Vec::new();
    b.extend_from_slice(MAGIC);
    b.extend_from_slice(&(a.len() as u16).to_le_bytes());
    b.extend_from_slice(&[0, 0]);
    for (n, v) in a {
        if b.len() + 4 + n.len() + v.len() > crate::diskfs::BLOCK_SIZE {
            return Err(SysError::NoSpace);
        }
        b.push(n.len() as u8);
        b.push(0);
        b.extend_from_slice(&(v.len() as u16).to_le_bytes());
        b.extend_from_slice(n);
        b.extend_from_slice(v);
    }
    let len = b.len() as u16;
    b[6..8].copy_from_slice(&len.to_le_bytes());
    Ok(b)
}

/// 디스크에서 온 것은 믿지 않아요. 길이가 안 맞으면 EIO.
pub(crate) fn decode(b: &[u8]) -> Result<Attrs, SysError> {
    let u16_at = |i: usize| b.get(i..i + 2).map(|s| u16::from_le_bytes([s[0], s[1]]) as usize).ok_or(SysError::Io);
    if b.get(..4) != Some(&MAGIC[..]) {
        return Err(SysError::Io);
    }
    let (count, end) = (u16_at(4)?, u16_at(6)?);
    let body = b.get(..end).ok_or(SysError::Io)?;
    let mut out = Vec::new();
    let mut at = 8;
    for _ in 0..count {
        let nlen = *body.get(at).ok_or(SysError::Io)? as usize;
        let vlen = u16_at(at + 2)?;
        let name = body.get(at + 4..at + 4 + nlen).ok_or(SysError::Io)?;
        let value = body.get(at + 4 + nlen..at + 4 + nlen + vlen).ok_or(SysError::Io)?;
        if nlen == 0 || name.contains(&0) {
            return Err(SysError::Io);
        }
        out.push((name.to_vec(), value.to_vec()));
        at += 4 + nlen + vlen;
    }
    Ok(out)
}

// ---- 읽고 쓰기 -------------------------------------------------------------------------------

pub fn load(id: FileId) -> Result<Attrs, SysError> {
    match id {
        FileId::Ram(i) => Ok(TABLE.lock().files.get(&i).cloned().unwrap_or_default()),
        FileId::Disk(s, i) => match vfs::disk(s, |d| d.xattr_read(i))? {
            Some(b) => decode(&b),
            None => Ok(Vec::new()),
        },
        _ => Err(SysError::OpNotSupp),
    }
}

fn ram_total_max() -> usize {
    ((crate::memory::frame_stats().1 / 64) as usize).clamp(256 * 1024, 8 * 1024 * 1024)
}

pub fn store(id: FileId, a: Attrs, root: bool) -> Result<(), SysError> {
    match id {
        FileId::Ram(i) => {
            let new = cost(&a);
            // 아이노드가 살아 있는 동안에만 적어요(램디스크 락 안에서: 그래야 지워진 번호에 남지 않아요).
            let mut g = FS.lock();
            let fs = g.as_mut().ok_or(SysError::NoDevice)?;
            fs.meta(i)?;
            {
                let mut t = TABLE.lock();
                let old = t.files.get(&i).map_or(0, cost);
                let max = if root { ram_total_max() } else { ram_total_max() / 4 * 3 };
                if new > old && (new > RAM_FILE_MAX + 2 * OVERHEAD + NAME_MAX || t.bytes - old + new > max) {
                    return Err(SysError::NoSpace);
                }
                t.bytes = t.bytes - old + new;
                if a.is_empty() {
                    t.files.remove(&i);
                } else {
                    t.files.insert(i, a);
                }
            }
            fs.setattr(i, &vfs::SetAttr::default()) // ctime만 지금으로
        }
        FileId::Disk(s, i) => {
            let b = if a.is_empty() { None } else { Some(encode(&a)?) };
            vfs::disk(s, |d| d.xattr_write(i, b.as_deref()))
        }
        _ => Err(SysError::OpNotSupp),
    }
}

// ---- 이름과 권한 ------------------------------------------------------------------------------

/// 이름을 사용자 메모리에서 읽어요. 비었거나 255바이트를 넘으면 ERANGE(리눅스와 같아요).
fn read_name(ptr: u64) -> Result<Vec<u8>, SysError> {
    match crate::linux::c_string(ptr, NAME_MAX + 1) {
        Ok(n) if n.is_empty() || n.len() > NAME_MAX => Err(SysError::Range),
        Err(SysError::NameTooLong) => Err(SysError::Range),
        r => r,
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Space {
    User,
    Trusted,
    Security,
}

fn space(name: &[u8]) -> Result<Space, SysError> {
    for (prefix, s) in [(&b"user."[..], Space::User), (&b"trusted."[..], Space::Trusted), (&b"security."[..], Space::Security)] {
        if let Some(rest) = name.strip_prefix(prefix) {
            return if rest.is_empty() { Err(SysError::Invalid) } else { Ok(s) };
        }
    }
    Err(SysError::OpNotSupp) // system.posix_acl_access 등
}

/// 이 파일의 이 속성을 읽어도(write면 바꿔도) 되나요?
fn permit(id: FileId, name: &[u8], write: bool) -> Result<(), SysError> {
    let sp = space(name)?;
    if !matches!(id, FileId::Ram(_) | FileId::Disk(..)) {
        return Err(SysError::OpNotSupp);
    }
    let c = vfs::cred();
    let m = vfs::meta(id)?;
    if write {
        vfs::writable(id)?; // 읽기 전용 마운트: EROFS
    }
    match sp {
        Space::Trusted if c.euid != 0 => return Err(if write { SysError::Perm } else { SysError::NoData }),
        Space::Trusted => return Ok(()),
        Space::Security if write && name == b"security.capability" => return Err(SysError::OpNotSupp),
        Space::Security if write && c.euid != 0 => return Err(SysError::Perm),
        Space::Security => return Ok(()),
        Space::User => {}
    }
    let kind = m.mode & vfs::S_IFMT;
    if kind != vfs::S_IFREG && kind != vfs::S_IFDIR {
        return Err(if write { SysError::Perm } else { SysError::NoData });
    }
    if write && kind == vfs::S_IFDIR && m.mode & vfs::S_ISVTX != 0 && c.euid != 0 && c.euid != m.uid {
        return Err(SysError::Perm);
    }
    if vfs::permitted(&m, &c, if write { vfs::W_OK } else { vfs::R_OK }) { Ok(()) } else { Err(SysError::Access) }
}

// ---- 대상 파일 찾기 ----------------------------------------------------------------------------

/// 부르는 방법 셋: 경로, 경로(링크 자체), 열린 번호
#[derive(Clone, Copy)]
enum At {
    Path(u64, bool),
    Fd(u64),
}

/// 대상 파일. (38단계) 정책 안이면 진짜 경로로 읽기·쓰기를 물어요.
fn find(at: At, write: bool) -> Result<FileId, SysError> {
    match at {
        At::Path(ptr, follow) => {
            let p = lfs::path_at(lfs::AT_FDCWD, ptr)?;
            let id = vfs::walk(&p, follow)?.id;
            crate::policy::check_path(&p, follow, if write { crate::policy::Access::Write } else { crate::policy::Access::Read })?;
            Ok(id)
        }
        At::Fd(fd) => {
            let open = syscall::file(fd)?;
            if open.path_only() {
                return Err(SysError::BadFd);
            }
            match &open.handle {
                Handle::File { file, .. } | Handle::Dir { file, .. } => {
                    if write {
                        lfs::fd_write_ok(fd as i64)?;
                    }
                    Ok(*file)
                }
                _ => Err(SysError::OpNotSupp),
            }
        }
    }
}

// ---- 시스템 호출 넷(경로·링크·번호로 셋씩) --------------------------------------------------------

fn set(at: At, name: u64, value: u64, size: u64, flags: u64) -> SysResult {
    if flags & !(XATTR_CREATE | XATTR_REPLACE) != 0 {
        return Err(SysError::Invalid);
    }
    let name = read_name(name)?;
    if size > VALUE_MAX {
        return Err(SysError::TooBig);
    }
    let value = if size == 0 { Vec::new() } else { syscall::user_bytes(value, size)?.to_vec() };
    let id = find(at, true)?;
    permit(id, &name, true)?;
    let mut a = load(id)?;
    let old = a.clone();
    match a.iter_mut().find(|e| e.0 == name) {
        Some(_) if flags & XATTR_CREATE != 0 => return Err(SysError::Exists),
        Some(e) => e.1 = value,
        None if flags & XATTR_REPLACE != 0 => return Err(SysError::NoData),
        None => a.push((name, value)),
    }
    crate::undo::before_xattr(id, &old)?; // (50단계)
    store(id, a, vfs::cred().euid == 0)?;
    crate::inotify::target(id, crate::inotify::IN_ATTRIB);
    Ok(0)
}

fn get(at: At, name: u64, out: u64, size: u64) -> SysResult {
    let name = read_name(name)?;
    let id = find(at, false)?;
    permit(id, &name, false)?;
    let a = load(id)?;
    let v = &a.iter().find(|e| e.0 == name).ok_or(SysError::NoData)?.1;
    give(v, out, size)
}

fn list(at: At, out: u64, size: u64) -> SysResult {
    let id = find(at, false)?;
    let root = vfs::cred().euid == 0;
    let mut names = Vec::new();
    match load(id) {
        // 속성이 없는 파일 시스템의 목록은 비어 있어요(ls -l, cp가 조용하게).
        Err(SysError::OpNotSupp) => {}
        a => {
            for (n, _) in a? {
                if root || !n.starts_with(b"trusted.") {
                    names.extend_from_slice(&n);
                    names.push(0);
                }
            }
        }
    }
    give(&names, out, size)
}

fn remove(at: At, name: u64) -> SysResult {
    let name = read_name(name)?;
    let id = find(at, true)?;
    permit(id, &name, true)?;
    let mut a = load(id)?;
    let i = a.iter().position(|e| e.0 == name).ok_or(SysError::NoData)?;
    crate::undo::before_xattr(id, &a)?; // (50단계)
    a.remove(i);
    store(id, a, vfs::cred().euid == 0)?;
    crate::inotify::target(id, crate::inotify::IN_ATTRIB);
    Ok(0)
}

/// 크기 0이면 필요한 크기만 알려 주고, 버퍼가 작으면 ERANGE
fn give(bytes: &[u8], out: u64, size: u64) -> SysResult {
    if size != 0 {
        if (size as usize) < bytes.len() {
            return Err(SysError::Range);
        }
        if !bytes.is_empty() {
            write_user(out, bytes)?;
        }
    }
    Ok(bytes.len() as u64)
}

mod nr {
    pub const SETXATTR: u64 = 188;
    pub const LSETXATTR: u64 = 189;
    pub const FSETXATTR: u64 = 190;
    pub const GETXATTR: u64 = 191;
    pub const LGETXATTR: u64 = 192;
    pub const FGETXATTR: u64 = 193;
    pub const LISTXATTR: u64 = 194;
    pub const LLISTXATTR: u64 = 195;
    pub const FLISTXATTR: u64 = 196;
    pub const REMOVEXATTR: u64 = 197;
    pub const LREMOVEXATTR: u64 = 198;
    pub const FREMOVEXATTR: u64 = 199;
}

fn at_of(number: u64, a: u64) -> At {
    match (number - nr::SETXATTR) % 3 {
        0 => At::Path(a, true),
        1 => At::Path(a, false),
        _ => At::Fd(a),
    }
}

/// 우리 번호면 Some(결과), 아니면 None
pub fn call(number: u64, regs: &mut Registers) -> Option<SysResult> {
    if !(nr::SETXATTR..=nr::FREMOVEXATTR).contains(&number) {
        return None;
    }
    let (a, b, c, d, e) = (regs.rdi, regs.rsi, regs.rdx, regs.r10, regs.r8);
    let at = at_of(number, a);
    Some(match number {
        nr::SETXATTR | nr::LSETXATTR | nr::FSETXATTR => set(at, b, c, d, e as u32 as u64),
        nr::GETXATTR | nr::LGETXATTR | nr::FGETXATTR => get(at, b, c, d),
        nr::LISTXATTR | nr::LLISTXATTR | nr::FLISTXATTR => list(at, b, c),
        nr::REMOVEXATTR | nr::LREMOVEXATTR | nr::FREMOVEXATTR => remove(at, b),
        _ => return None,
    })
}

/// 바꾸고 지우는 것만 적어요.
pub fn audit_before(number: u64, regs: &Registers) -> Option<crate::audit::Pending> {
    use crate::audit::{field, Pending, Post};
    let op = match number {
        nr::SETXATTR | nr::LSETXATTR | nr::FSETXATTR => "set",
        nr::REMOVEXATTR | nr::LREMOVEXATTR | nr::FREMOVEXATTR => "remove",
        _ => return None,
    };
    let path = match at_of(number, regs.rdi) {
        At::Path(p, _) => lfs::path_at(lfs::AT_FDCWD, p).ok()?,
        At::Fd(fd) => crate::procfs::describe_fd(&*syscall::file(fd).ok()?),
    };
    if crate::linux::audit_skip(&path) {
        return None;
    }
    let mut f = String::new();
    field(&mut f, "path", &path);
    field(&mut f, "op", op);
    field(&mut f, "name", &String::from_utf8_lossy(&read_name(regs.rsi).ok()?));
    Some(Pending { ev: "xattr", fields: f, post: Post::Nothing })
}
