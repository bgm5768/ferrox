pub const S_IFMT: u32 = 0o170000;
pub const S_IFSOCK: u32 = 0o140000;
pub const S_IFLNK: u32 = 0o120000;
pub const S_IFREG: u32 = 0o100000;
pub const S_IFDIR: u32 = 0o040000;
pub const S_IFIFO: u32 = 0o010000;
pub const DEV_RAM: u64 = 1;
pub const DEV_DISK: u64 = 0x340;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Time { pub sec: i64, pub nsec: u32 }
impl Time {
    pub fn now() -> Time {
        use std::sync::atomic::{AtomicU64, Ordering};
        static T: AtomicU64 = AtomicU64::new(1_000_000_000);
        let ns = T.fetch_add(1, Ordering::Relaxed);
        Time { sec: (ns / 1_000_000_000) as i64, nsec: (ns % 1_000_000_000) as u32 }
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Meta { pub mode: u32, pub uid: u32, pub gid: u32, pub nlink: u32, pub size: u64, pub atime: Time, pub mtime: Time,
    pub ctime: Time, pub rdev: u64, pub blocks: u64, pub blksize: u32, pub ino: u64, pub dev: u64 }
#[derive(Clone, Copy, Debug, Default)]
pub struct SetAttr { pub size: Option<u64>, pub mode: Option<u32>, pub uid: Option<u32>, pub gid: Option<u32>,
    pub atime: Option<Time>, pub mtime: Option<Time> }
#[derive(Clone, Debug)]
pub struct DirEnt { pub name: String, pub ino: u64, pub mode: u32, pub at: u64 }
pub fn read_ram_raw(ino: usize, offset: usize, buf: &mut [u8]) -> Result<usize, crate::syscall::SysError> {
    crate::fs::FS.lock().as_mut().unwrap().read(ino, offset, buf)
}
