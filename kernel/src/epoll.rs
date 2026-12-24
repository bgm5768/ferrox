//! (14단계) epoll: 많은 연결을 한 스레드가 지켜보는 리눅스의 방법
//!
//! poll/select는 부를 때마다 "지켜볼 번호 목록" 전체를 넘겨야 해요. 서버가 연결 수천 개를
//! 지켜볼 때는 epoll을 써요. 목록을 커널에 한 번 등록해 두고(epoll_ctl), 준비된 것만 받아요(epoll_wait).
//!
//! 우리 구현:
//!   - 등록 목록은 epoll 파일(Handle::Epoll) 안에 있어요.
//!   - epoll_wait는 등록된 번호마다 poll과 같은 방법(fd_revents)으로 준비 상태를 확인하고,
//!     아무것도 없으면 poll처럼 잠들었다가 파이프·네트워크·키보드에 일이 생기면 깨어나 다시 봐요.
//!   - EPOLLET(가장자리 트리거): 지난번 알린 뒤로 새 일이 생긴 것만 알려 줘요.
//!   - EPOLLONESHOT: 한 번 알린 뒤에는 EPOLL_CTL_MOD로 다시 켤 때까지 조용해요.
//!   - 번호가 닫히면(같은 번호에 다른 파일이 들어와도) 목록에서 저절로 빠져요.
//! 리눅스와 다른 점: 준비 상태를 바로 알려 주는 대기열이 아니라 확인할 때마다 훑어요.
//! 등록이 수천 개면 느려져요(로드맵: 장치가 직접 알려 주는 방식).

use crate::lock::IrqLock;
use crate::syscall::{self, SysError};
use crate::task::{Fd, Handle, OpenFile};
use crate::scheduler;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;

type SysResult = Result<u64, SysError>;

pub const EPOLLIN: u32 = 0x001;
pub const EPOLLPRI: u32 = 0x002;
pub const EPOLLOUT: u32 = 0x004;
pub const EPOLLERR: u32 = 0x008;
pub const EPOLLHUP: u32 = 0x010;
pub const EPOLLRDHUP: u32 = 0x2000;
pub const EPOLLONESHOT: u32 = 1 << 30;
pub const EPOLLET: u32 = 1 << 31;

const CTL_ADD: u64 = 1;
const CTL_DEL: u64 = 2;
const CTL_MOD: u64 = 3;

struct Item {
    fd: u64,
    file: Weak<OpenFile>,
    events: u32,
    data: u64,
    /// EPOLLET: 지난번에 본 준비 비트와, 그때의 POLL_SEQ
    last: u32,
    seq: u64,
    /// EPOLLONESHOT으로 한 번 알려서 꺼진 상태
    disarmed: bool,
}

pub static EPOLL_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("epoll", crate::lock::rank::EPOLL);

pub struct Epoll {
    items: IrqLock<Vec<Item>>,
}

impl Epoll {
    /// 다른 epoll이 이 epoll을 지켜볼 때(중첩): 준비된 것이 하나라도 있으면 읽을 수 있음
    pub fn any_ready(&self) -> bool {
        self.ready_at(0) // poll로 맨 바깥 epoll을 볼 때도 ctl이 받아 준 만큼은 들어가요.
    }

    /// (46단계) level은 epoll_wait가 보는 epoll에서 몇 겹 안쪽인지. 커널 스택에는 끝이 있으니 정한 겹까지만 들어가요(ctl이 그보다 깊게는 안 받아요).
    fn ready_at(&self, level: usize) -> bool {
        if level > MAX_NESTS {
            return false;
        }
        let snapshot: Vec<(u64, Weak<OpenFile>, u32)> =
            self.items.lock().iter().filter(|i| !i.disarmed).map(|i| (i.fd, i.file.clone(), i.events)).collect();
        snapshot.iter().any(|(fd, file, events)| {
            still_same(*fd, file)
                && match file.upgrade() {
                    Some(f) => match &f.handle {
                        Handle::Epoll(inner) => *events & EPOLLIN != 0 && inner.ready_at(level + 1),
                        _ => poll_bits(*fd, *events) != 0,
                    },
                    None => false,
                }
        })
    }

    /// (46단계) 이 epoll에서 안쪽으로 따라가면 other에 닿거나, 너무 깊어지나요? (그러면 ELOOP)
    fn reaches(&self, other: &Arc<Epoll>, level: usize) -> bool {
        if core::ptr::eq(self, &**other) || level > MAX_NESTS {
            return true;
        }
        let inner: Vec<Fd> = self.items.lock().iter().filter_map(|i| i.file.upgrade()).collect();
        inner.iter().any(|f| matches!(&f.handle, Handle::Epoll(e) if e.reaches(other, level + 1)))
    }
}

/// epoll 안의 epoll은 이만큼까지(리눅스의 EP_MAX_NESTS)
const MAX_NESTS: usize = 4;

/// 그 번호에 아직 등록할 때의 그 파일이 있는지
fn still_same(fd: u64, file: &Weak<OpenFile>) -> bool {
    match (syscall::file(fd), file.upgrade()) {
        (Ok(now), Some(then)) => Arc::ptr_eq(&now, &then),
        _ => false,
    }
}

fn poll_bits(fd: u64, events: u32) -> u32 {
    let want = (events & (EPOLLIN | EPOLLPRI | EPOLLOUT | EPOLLRDHUP)) as u16;
    let r = crate::linux::fd_revents(fd, want) as u32;
    // POLLIN=1, POLLPRI=2, POLLOUT=4, POLLERR=8, POLLHUP=0x10: epoll과 비트가 같아요.
    let mut bits = r & (EPOLLIN | EPOLLPRI | EPOLLOUT | EPOLLERR | EPOLLHUP);
    if r & 0x2000 != 0 {
        bits |= EPOLLRDHUP;
    }
    bits
}

fn epoll_of(epfd: u64) -> Result<Arc<Epoll>, SysError> {
    match &syscall::file(epfd)?.handle {
        Handle::Epoll(e) => Ok(e.clone()),
        _ => Err(SysError::Invalid),
    }
}

pub fn create(flags: u64) -> SysResult {
    const EPOLL_CLOEXEC: u64 = 0x8_0000;
    if flags & !EPOLL_CLOEXEC != 0 {
        return Err(SysError::Invalid);
    }
    let ep = Arc::new(Epoll { items: IrqLock::named(&EPOLL_CLASS, Vec::new()) });
    let fd = syscall::alloc_fd(OpenFile::new(Handle::Epoll(ep)))?;
    if flags & EPOLL_CLOEXEC != 0 {
        crate::linux::set_cloexec(fd, true);
    }
    Ok(fd)
}

pub fn ctl(epfd: u64, op: u64, fd: u64, event: u64) -> SysResult {
    let ep = epoll_of(epfd)?;
    let target: Fd = syscall::file(fd)?;
    if fd == epfd {
        return Err(SysError::Invalid);
    }
    // (46단계) 서로를 지켜보는 고리나 너무 깊은 중첩은 받지 않아요. 같은 epoll의 다른 번호(dup)도 자기 자신이에요.
    if let Handle::Epoll(inner) = &target.handle {
        if Arc::ptr_eq(inner, &ep) {
            return Err(SysError::Invalid);
        }
        if op == CTL_ADD && inner.reaches(&ep, 1) {
            return Err(SysError::Loop);
        }
    }
    if matches!(target.handle, Handle::File { .. } | Handle::Dir { .. }) {
        // 리눅스도 보통 파일은 epoll에 못 넣어요(EPERM): 늘 준비돼 있으니까요.
        return Err(SysError::Perm);
    }
    let (events, data) = if op == CTL_DEL {
        (0, 0)
    } else {
        let b = syscall::user_bytes(event, 12)?;
        (u32::from_le_bytes(b[0..4].try_into().unwrap()), u64::from_le_bytes(b[4..12].try_into().unwrap()))
    };
    let mut items = ep.items.lock();
    items.retain(|i| i.file.strong_count() > 0);
    let pos = items.iter().position(|i| i.fd == fd && i.file.upgrade().is_some_and(|f| Arc::ptr_eq(&f, &target)));
    match (op, pos) {
        (CTL_ADD, Some(_)) => Err(SysError::Exists),
        (CTL_ADD, None) => {
            // 같은 번호에 옛 파일이 남아 있었으면 지워요.
            items.retain(|i| i.fd != fd);
            items.push(Item { fd, file: Arc::downgrade(&target), events, data, last: 0, seq: 0, disarmed: false });
            Ok(0)
        }
        (CTL_MOD, Some(p)) => {
            let it = &mut items[p];
            it.events = events;
            it.data = data;
            it.last = 0;
            it.disarmed = false;
            Ok(0)
        }
        (CTL_DEL, Some(p)) => {
            items.remove(p);
            Ok(0)
        }
        (CTL_MOD | CTL_DEL, None) => Err(SysError::NotFound),
        _ => Err(SysError::Invalid),
    }
}

/// epoll_wait(epfd, events, maxevents, timeout ms)
pub fn wait(epfd: u64, out: u64, max: u64, timeout_ms: i64, sigmask: u64) -> SysResult {
    // (46단계) 큰 max도 받아요(redis는 파일 한도 + 100을 줘요). 한 번에는 4096개까지 담아요.
    if max as i32 <= 0 {
        return Err(SysError::Invalid);
    }
    let ep = epoll_of(epfd)?;
    let max = (max as u32 as u64).min(4096);
    syscall::check_user(out, max * 12, true)?;
    if sigmask != 0 {
        crate::linux::swap_mask_for_wait_pub(sigmask)?;
    }
    let deadline = if timeout_ms < 0 {
        u64::MAX
    } else {
        crate::linux::now_tick_pub().saturating_add(crate::clock::ticks_for((timeout_ms as u64).saturating_mul(1_000_000)))
    };
    loop {
        let seq = scheduler::poll_seq();
        // 목록을 복사해 두고 락 밖에서 확인해요(fd_revents가 다른 락을 잡을 수 있어서요).
        let snapshot: Vec<(usize, u64, Weak<OpenFile>, u32)> = {
            let mut items = ep.items.lock();
            items.retain(|i| i.file.strong_count() > 0);
            items.iter().enumerate().filter(|(_, i)| !i.disarmed).map(|(n, i)| (n, i.fd, i.file.clone(), i.events)).collect()
        };
        let mut found: Vec<(usize, u64, u32)> = Vec::new();
        // (17단계) 잠들 때 어떤 소켓 일에 깨면 되는지 모아 둬요(다른 소켓 일에는 깨지 않게).
        let mut mask = 0u64;
        for (n, fd, file, events) in snapshot {
            if !still_same(fd, &file) {
                continue;
            }
            mask |= crate::linux::fd_net_mask(fd);
            found.push((n, fd, poll_bits(fd, events)));
        }
        let mut ready = 0u64;
        {
            let mut items = ep.items.lock();
            for (n, fd, bits) in found {
                if ready >= max {
                    break;
                }
                // 그 사이 다른 스레드가 목록을 바꿨을 수 있어요.
                let Some(it) = items.get_mut(n).filter(|it| it.fd == fd) else { continue };
                // EPOLLET: 새로 준비된 비트만. 다만 지난번 알린 뒤 파이프·네트워크에 새 일이 있었으면
                // (그 사이에 다 읽고 새 데이터가 왔을 수 있으니) 다시 알려요. 가끔 한 번 더 알릴 수는 있어도
                // 놓치지는 않아요. ET 프로그램은 EAGAIN까지 읽으니 한 번 더 알려도 괜찮아요.
                let report = if it.events & EPOLLET != 0 {
                    if seq != it.seq { bits } else { bits & !it.last }
                } else {
                    bits
                };
                it.last = bits;
                it.seq = seq;
                if report == 0 {
                    continue;
                }
                let mut rec = [0u8; 12];
                rec[0..4].copy_from_slice(&report.to_le_bytes());
                rec[4..12].copy_from_slice(&it.data.to_le_bytes());
                crate::linux::write_user(out + ready * 12, &rec)?;
                if it.events & EPOLLONESHOT != 0 {
                    it.disarmed = true;
                }
                ready += 1;
            }
        }
        if ready > 0 || crate::linux::now_tick_pub() >= deadline {
            return Ok(ready);
        }
        if scheduler::signal_pending() {
            return Err(SysError::Interrupted);
        }
        scheduler::wait_for_poll_mask(deadline, seq, mask);
    }
}
