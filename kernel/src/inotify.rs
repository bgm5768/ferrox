//! (34단계) inotify: 파일과 디렉터리가 바뀌면 알려 주는 파일 번호.
//!
//!   fd = inotify_init1(0); wd = inotify_add_watch(fd, "/tmp", IN_CREATE | IN_DELETE | IN_MODIFY);
//!   read(fd, ...)  ->  struct inotify_event { int wd; u32 mask; u32 cookie; u32 len; char name[len]; } 여러 개
//!
//! 지켜보는 대상은 경로가 아니라 아이노드(FileId)예요. 이름을 바꿔도 같은 대상을 계속 봐요(리눅스와 같아요).
//! 사건은 vfs가 알려 줘요.
//!   - 디렉터리 안의 일(만들기, 지우기, 옮기기, 안의 파일 바꾸기): 디렉터리 아이노드 + 이름
//!   - 대상 자신의 일(바꾸기, 속성, 지워짐, 옮겨짐): 그 아이노드
//! 지켜보는 게 하나도 없으면 vfs의 알림은 원자 변수 하나만 보고 지나가요.
//!
//! 아직 없는 것: IN_ACCESS, IN_OPEN, IN_CLOSE_NOWRITE(읽기만 해도 사건이 너무 많아서요), 마운트 경계(IN_UNMOUNT),
//! 연 채로 지우거나 이름을 바꾼 파일에 쓰고 닫을 때 디렉터리 쪽 알림(열 때의 이름으로 찾아서요. 파일 자신을 지켜보면 와요).

use crate::anonfd::AnonFile;
use crate::lock::IrqLock;
use crate::syscall::SysError;
use crate::vfs::FileId;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

pub const IN_ACCESS: u32 = 0x1;
pub const IN_MODIFY: u32 = 0x2;
pub const IN_ATTRIB: u32 = 0x4;
pub const IN_CLOSE_WRITE: u32 = 0x8;
pub const IN_CLOSE_NOWRITE: u32 = 0x10;
pub const IN_OPEN: u32 = 0x20;
pub const IN_MOVED_FROM: u32 = 0x40;
pub const IN_MOVED_TO: u32 = 0x80;
pub const IN_CREATE: u32 = 0x100;
pub const IN_DELETE: u32 = 0x200;
pub const IN_DELETE_SELF: u32 = 0x400;
pub const IN_MOVE_SELF: u32 = 0x800;
pub const IN_Q_OVERFLOW: u32 = 0x4000;
pub const IN_IGNORED: u32 = 0x8000;
pub const IN_ONLYDIR: u32 = 0x0100_0000;
pub const IN_DONT_FOLLOW: u32 = 0x0200_0000;
pub const IN_EXCL_UNLINK: u32 = 0x0400_0000;
pub const IN_MASK_CREATE: u32 = 0x1000_0000;
pub const IN_MASK_ADD: u32 = 0x2000_0000;
pub const IN_ISDIR: u32 = 0x4000_0000;
pub const IN_ONESHOT: u32 = 0x8000_0000;
pub const IN_ALL_EVENTS: u32 = 0xfff;

/// 한 inotify 번호에 쌓아 둘 수 있는 사건 수(리눅스 max_queued_events 기본값과 같아요)
pub const MAX_QUEUED: usize = 16384;
/// 한 inotify 번호가 지켜볼 수 있는 대상 수
pub const MAX_WATCHES: usize = 8192;

struct Watch {
    wd: i32,
    target: FileId,
    mask: u32,
}

#[derive(Clone, PartialEq, Eq)]
struct Event {
    wd: i32,
    mask: u32,
    cookie: u32,
    name: String,
}

impl Event {
    /// read가 주는 크기: 16바이트 머리 + 이름(0으로 끝내고 16바이트에 맞춰요)
    fn size(&self) -> usize {
        16 + Self::name_len(&self.name)
    }
    fn name_len(name: &str) -> usize {
        if name.is_empty() { 0 } else { (name.len() + 1).div_ceil(16) * 16 }
    }
}

struct Inner {
    watches: Vec<Watch>,
    queue: VecDeque<Event>,
    next_wd: i32,
    overflowed: bool,
}

pub struct Inotify {
    id: u64,
    inner: IrqLock<Inner>,
}

/// 살아 있는 inotify들(약한 참조). 닫히면 다음에 돌 때 치워요.
static ALL: IrqLock<Vec<Weak<Inotify>>> = IrqLock::new(Vec::new());
/// 모든 inotify의 지켜보기 수 합. 0이면 vfs 알림이 바로 돌아가요.
static WATCHES: AtomicUsize = AtomicUsize::new(0);
/// rename의 MOVED_FROM과 MOVED_TO를 짝짓는 번호
static COOKIE: AtomicU32 = AtomicU32::new(1);

pub fn new() -> Arc<Inotify> {
    let ino = Arc::new(Inotify {
        id: crate::pipe::new_wait_id(),
        inner: IrqLock::new(Inner { watches: Vec::new(), queue: VecDeque::new(), next_wd: 1, overflowed: false }),
    });
    let mut all = ALL.lock();
    all.retain(|w| w.strong_count() > 0);
    all.push(Arc::downgrade(&ino));
    ino
}

impl Inotify {
    /// inotify_add_watch: 같은 대상이 이미 있으면 그 wd의 mask를 바꿔요(IN_MASK_ADD면 더해요).
    pub fn add_watch(&self, target: FileId, mask: u32) -> Result<i32, SysError> {
        let events = mask & (IN_ALL_EVENTS | IN_ONESHOT | IN_EXCL_UNLINK);
        if mask & IN_ALL_EVENTS == 0 {
            return Err(SysError::Invalid);
        }
        let mut g = self.inner.lock();
        if let Some(w) = g.watches.iter_mut().find(|w| w.target == target) {
            if mask & IN_MASK_CREATE != 0 {
                return Err(SysError::Exists);
            }
            w.mask = if mask & IN_MASK_ADD != 0 { w.mask | events } else { events };
            return Ok(w.wd);
        }
        if g.watches.len() >= MAX_WATCHES {
            return Err(SysError::NoSpace);
        }
        let wd = g.next_wd;
        g.next_wd += 1;
        g.watches.push(Watch { wd, target, mask: events });
        WATCHES.fetch_add(1, Ordering::SeqCst);
        Ok(wd)
    }

    /// inotify_rm_watch: 지우고 IN_IGNORED를 넣어요.
    pub fn rm_watch(&self, wd: i32) -> Result<(), SysError> {
        let mut g = self.inner.lock();
        let i = g.watches.iter().position(|w| w.wd == wd).ok_or(SysError::Invalid)?;
        g.watches.remove(i);
        WATCHES.fetch_sub(1, Ordering::SeqCst);
        push(&mut g, Event { wd, mask: IN_IGNORED, cookie: 0, name: String::new() });
        drop(g);
        crate::scheduler::wake_pipe_waiters(self.id);
        Ok(())
    }

    pub fn watch_count(&self) -> usize {
        self.inner.lock().watches.len()
    }

    /// 이 inotify에 사건 하나를 맞춰 봐요. 넣었으면 true.
    fn deliver(&self, target: FileId, mask: u32, cookie: u32, name: &str) -> bool {
        let mut g = self.inner.lock();
        let mut hits: Vec<(i32, u32)> = Vec::new();
        let mut gone: Vec<i32> = Vec::new();
        let base = mask & !IN_ISDIR;
        for w in g.watches.iter() {
            if w.target != target {
                continue;
            }
            // 대상이 지워지거나 사라지면(IN_DELETE_SELF) 지켜보기가 끝나요: IN_IGNORED.
            if base == IN_DELETE_SELF && name.is_empty() {
                gone.push(w.wd);
            }
            if w.mask & base != 0 {
                hits.push((w.wd, w.mask));
            }
        }
        if hits.is_empty() && gone.is_empty() {
            return false;
        }
        for &(wd, wmask) in &hits {
            push(&mut g, Event { wd, mask, cookie, name: String::from(name) });
            if wmask & IN_ONESHOT != 0 && !gone.contains(&wd) {
                gone.push(wd);
            }
        }
        for wd in gone {
            if let Some(i) = g.watches.iter().position(|w| w.wd == wd) {
                g.watches.remove(i);
                WATCHES.fetch_sub(1, Ordering::SeqCst);
                push(&mut g, Event { wd, mask: IN_IGNORED, cookie: 0, name: String::new() });
            }
        }
        true
    }
}

/// 사건을 줄에 넣어요. 바로 앞 사건과 똑같으면 하나로 합쳐요(리눅스와 같아요). 꽉 차면 IN_Q_OVERFLOW 하나.
fn push(g: &mut Inner, e: Event) {
    if g.queue.back() == Some(&e) {
        return;
    }
    if g.queue.len() >= MAX_QUEUED {
        if !g.overflowed {
            g.overflowed = true;
            g.queue.push_back(Event { wd: -1, mask: IN_Q_OVERFLOW, cookie: 0, name: String::new() });
        }
        return;
    }
    g.queue.push_back(e);
}

impl Drop for Inotify {
    fn drop(&mut self) {
        let n = self.inner.lock().watches.len();
        WATCHES.fetch_sub(n, Ordering::SeqCst);
    }
}

impl AnonFile for Inotify {
    fn as_any(&self) -> &dyn core::any::Any {
        self
    }
    fn kind(&self) -> &'static str {
        "inotify"
    }
    fn wait_id(&self) -> u64 {
        self.id
    }
    fn try_read(&self, buf: &mut [u8]) -> Result<Option<usize>, SysError> {
        let mut g = self.inner.lock();
        let Some(first) = g.queue.front() else { return Ok(None) };
        if first.size() > buf.len() {
            return Err(SysError::Invalid);
        }
        let mut done = 0;
        while let Some(e) = g.queue.front() {
            let size = e.size();
            if done + size > buf.len() {
                break;
            }
            let b = &mut buf[done..done + size];
            b.fill(0);
            b[0..4].copy_from_slice(&e.wd.to_le_bytes());
            b[4..8].copy_from_slice(&e.mask.to_le_bytes());
            b[8..12].copy_from_slice(&e.cookie.to_le_bytes());
            b[12..16].copy_from_slice(&((size - 16) as u32).to_le_bytes());
            b[16..16 + e.name.len()].copy_from_slice(e.name.as_bytes());
            done += size;
            g.queue.pop_front();
        }
        if g.queue.is_empty() {
            g.overflowed = false;
        }
        Ok(Some(done))
    }
    fn poll_state(&self) -> (bool, bool) {
        (!self.inner.lock().queue.is_empty(), false)
    }
    fn fdinfo(&self) -> String {
        let g = self.inner.lock();
        let mut s = String::new();
        for w in g.watches.iter() {
            let ino = match w.target {
                FileId::Ram(i) => i as u64,
                FileId::Disk(_, i) => i as u64,
                _ => 0,
            };
            s += &alloc::format!("inotify wd:{} ino:{:x} sdev:0 mask:{:x} ignored_mask:0\n", w.wd, ino, w.mask);
        }
        s
    }
    fn readable_bytes(&self) -> usize {
        self.inner.lock().queue.iter().map(|e| e.size()).sum()
    }
}

// ---- vfs가 부르는 알림 ------------------------------------------------------------------------

/// 지켜보는 게 하나라도 있나요?
#[inline]
pub fn active() -> bool {
    WATCHES.load(Ordering::Relaxed) != 0
}

fn broadcast(target: FileId, mask: u32, cookie: u32, name: &str) {
    let list: Vec<Arc<Inotify>> = ALL.lock().iter().filter_map(|w| w.upgrade()).collect();
    for ino in list {
        if ino.deliver(target, mask, cookie, name) {
            crate::scheduler::wake_pipe_waiters(ino.id);
        }
    }
}

/// 디렉터리 dir 안의 name에 일이 있었어요(만들기, 지우기, 옮기기, 안의 파일 바꾸기).
pub fn child(dir: FileId, name: &str, mask: u32, is_dir: bool) {
    if !active() {
        return;
    }
    let mask = if is_dir { mask | IN_ISDIR } else { mask };
    broadcast(dir, mask, 0, name);
}

/// 대상 자신에게 일이 있었어요(바꾸기, 속성, 지워짐, 옮겨짐).
pub fn target(id: FileId, mask: u32) {
    if !active() {
        return;
    }
    let is_dir = crate::vfs::is_dir(id).unwrap_or(false);
    broadcast(id, if is_dir && mask & (IN_DELETE_SELF | IN_MOVE_SELF) == 0 { mask | IN_ISDIR } else { mask }, 0, "");
}

/// (43단계) 열린 파일 file에 쓰거나 그 파일을 닫았어요: 그 파일이 든 디렉터리를 지켜보는 쪽에 알려요.
/// real은 열 때 적어 둔 진짜 경로예요. 대상 자신에게는 vfs가 따로 알려요.
pub fn in_parent_real(real: &str, file: FileId, mask: u32) {
    if !active() || !real.starts_with('/') {
        return;
    }
    if let Some((dir, name)) = place_of(real, file) {
        child(dir, &name, mask, false);
    }
}

/// real에 지금도 file이 있으면 그 디렉터리와 이름. 마지막 칸이 링크면 따라가요.
/// (43단계 점검) 연 뒤에 디렉터리 이름이 바뀌고 그 자리에 딴 디렉터리가 생겼을 수 있어요. 아이노드가 같을 때만 알려야
/// 엉뚱한 디렉터리를 지켜보는 쪽이 남의 파일 이름을 받지 않아요.
/// 길은 root로 찾아요. 알림은 파일의 일이지 닫는 사람의 권한과 상관없고, 끝난 프로세스의 파일은 스케줄러가 대신
/// 닫아서(그때 "지금 태스크"는 아무 태스크예요) 지금 사용자로 찾으면 될 때도 있고 안 될 때도 있어요.
fn place_of(real: &str, file: FileId) -> Option<(FileId, String)> {
    let mut c = crate::vfs::cred();
    c.euid = 0;
    // chroot 안이면 절대 경로 링크를 그 루트 안에서 풀어요.
    let mut path = match crate::vfs::view_path_as(real, &c) {
        Some(p) => p,
        None => {
            c.root = None;
            String::from(real)
        }
    };
    for _ in 0..40 {
        let trimmed = path.trim_end_matches('/');
        let i = trimmed.rfind('/')?;
        let (dir, name) = (&trimmed[..i + 1], &trimmed[i + 1..]);
        let d = crate::vfs::walk_as(dir, true, &c).ok()?.id;
        let id = crate::vfs::lookup_in(d, name).ok()?;
        if id == file {
            return Some((d, String::from(name)));
        }
        if !crate::vfs::is_link(id) {
            return None;
        }
        let target = crate::vfs::readlink_id(id).ok()?;
        path = if target.starts_with('/') { target } else { alloc::format!("{}{}", dir, target) };
    }
    None
}

/// rename: 옮기기 전 디렉터리에 MOVED_FROM, 옮긴 디렉터리에 MOVED_TO(같은 cookie), 대상에 MOVE_SELF.
pub fn moved(from_dir: FileId, from: &str, to_dir: FileId, to: &str, id: FileId) {
    if !active() {
        return;
    }
    let is_dir = crate::vfs::is_dir(id).unwrap_or(false);
    let cookie = COOKIE.fetch_add(1, Ordering::Relaxed);
    let d = if is_dir { IN_ISDIR } else { 0 };
    broadcast(from_dir, IN_MOVED_FROM | d, cookie, from);
    broadcast(to_dir, IN_MOVED_TO | d, cookie, to);
    broadcast(id, IN_MOVE_SELF, 0, "");
}
