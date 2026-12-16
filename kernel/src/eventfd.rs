//! (28단계) eventfd: 바이트 대신 숫자(u64) 하나를 주고받는 가장 작은 알림 통로.
//!
//! 이벤트 루프(libuv, tokio, glib, curl 등)는 다른 스레드나 시그널 처리 함수가 "일어나요!" 하고
//! 깨우는 데 eventfd를 써요. 파이프로도 되지만, eventfd는 번호 하나에 8바이트 숫자 하나라 더 가벼워요.
//!
//!   write(fd, &n, 8)  카운터에 n을 더해요. 넘치면(0xffff_ffff_ffff_fffe 넘게) 자리가 날 때까지 기다려요.
//!   read(fd, &n, 8)   카운터를 읽고 0으로 돌려요. 0이면 0이 아닐 때까지 기다려요.
//!                     EFD_SEMAPHORE면 1을 읽고 카운터를 1 줄여요.
//!   poll/epoll        카운터가 0이 아니면 읽기 가능(POLLIN), 하나라도 더할 자리가 있으면 쓰기 가능(POLLOUT).
//!
//! 기다리고 깨우기는 파이프와 같은 번호 공간(pipe::new_wait_id)과 깨우기(wake_pipe_waiters)를 써요.
//! 그래서 poll, select, epoll로 기다리던 태스크도 함께 깨어나요.

use crate::lock::IrqLock;
use crate::scheduler;

pub static EVENTFD_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("eventfd", crate::lock::rank::PIPE);

/// 카운터가 가질 수 있는 가장 큰 값(리눅스와 같아요).
pub const MAX: u64 = 0xffff_ffff_ffff_fffe;

pub struct EventFd {
    /// 기다리기/깨우기에 쓰는 번호(파이프와 같은 번호 공간)
    pub id: u64,
    /// EFD_SEMAPHORE: 읽을 때마다 1씩
    pub semaphore: bool,
    count: IrqLock<u64>,
}

/// 한 번 해 본 결과
pub enum Try {
    Done(u64),
    WouldBlock,
}

impl EventFd {
    pub fn new(initial: u64, semaphore: bool) -> EventFd {
        EventFd { id: crate::pipe::new_wait_id(), semaphore, count: IrqLock::named(&EVENTFD_CLASS, initial) }
    }

    /// 읽기: 돌려줄 값(Done) 또는 0이라 기다려야 함(WouldBlock)
    pub fn try_read(&self) -> Try {
        let v = {
            let mut c = self.count.lock();
            if *c == 0 {
                return Try::WouldBlock;
            }
            let v = if self.semaphore { 1 } else { *c };
            *c -= v;
            v
        };
        scheduler::wake_pipe_waiters(self.id);
        Try::Done(v)
    }

    /// 쓰기: 더할 자리가 있으면 더해요. 0을 쓰면 아무것도 바뀌지 않아요.
    pub fn try_write(&self, n: u64) -> Try {
        {
            let mut c = self.count.lock();
            if n > MAX - *c {
                return Try::WouldBlock;
            }
            *c += n;
        }
        if n != 0 {
            scheduler::wake_pipe_waiters(self.id);
        }
        Try::Done(8)
    }

    /// poll용: (읽을 수 있나, 쓸 수 있나)
    pub fn poll_state(&self) -> (bool, bool) {
        let c = *self.count.lock();
        (c > 0, c < MAX)
    }

    /// /proc/<pid>/fdinfo가 보여 주는 지금 값
    pub fn count(&self) -> u64 {
        *self.count.lock()
    }
}
