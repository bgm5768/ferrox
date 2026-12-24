//! (8단계) 파이프: 한 프로세스가 쓴 바이트를 다른 프로세스가 읽는 통로.
//!
//! `ls /bin | grep e`에서 셸은 파이프를 하나 만들고, ls의 표준 출력(1번)을 파이프의 쓰는 쪽에,
//! grep의 표준 입력(0번)을 읽는 쪽에 이어요. ls는 그냥 화면에 쓰듯 write(1)을 하고,
//! grep은 그냥 키보드에서 읽듯 read(0)을 해요. 두 프로그램은 서로의 존재를 몰라요.
//!
//!   ls ──write(1)──▶ [ 파이프 버퍼 64 KiB (원형 큐) ] ──read(0)──▶ grep
//!
//! 규칙 (유닉스와 같아요)
//!   - 읽기: 버퍼에 바이트가 있으면 있는 만큼(최대 요청한 만큼) 바로 돌려줘요.
//!           비어 있으면 잠들어요. 단, 쓰는 쪽이 모두 닫혔으면 0을 돌려줘요 = 파일 끝(EOF).
//!   - 쓰기: 자리가 있는 만큼 넣고, 다 못 넣었으면 자리가 날 때까지 잠들었다가 이어서 넣어요.
//!           4096바이트(PIPE_BUF)까지는 한꺼번에 들어가요(다른 프로세스의 글과 섞이지 않아요).
//!           읽는 쪽이 모두 닫혔으면 아무도 읽지 않을 데이터라 쓴 프로세스를 끝내요(SIGPIPE).
//!           그래서 `counter | head`처럼 끝없이 쓰는 프로그램도 head가 끝나면 같이 끝나요.
//!
//! "닫혔다"는 건 그 끝을 가리키는 파일 디스크립터가 어느 프로세스에도 남지 않았다는 뜻이에요.
//! fork로 번호가 복제되면 모두 닫혀야 해요. 그래서 셸은 자식에게 넘긴 파이프 끝을 꼭 닫아요.
//! (안 닫으면 grep이 영원히 EOF를 못 받아요. README의 "자주 하는 실수" 참고)
//! 실제로 닫는 일은 task.rs의 OpenFile::drop이 해요(마지막 Arc가 사라질 때).
//!
//! 잠들고 깨우기: 기다리는 태스크는 State::WaitingForPipe { id }로 자요. 버퍼 상태가 바뀌면
//! (읽음, 씀, 한쪽이 닫힘) 그 파이프를 기다리는 태스크를 모두 깨우고, 깨어난 쪽이 조건을 다시 봐요.
//! 시스템 호출은 인터럽트가 꺼진 채로 돌아서, "확인하고 잠들기" 사이에 깨우기를 놓치지 않아요.

use crate::lock::IrqLock;
use crate::scheduler;
use crate::syscall::SysError;
use alloc::collections::VecDeque;
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// 가장 작은 버퍼, 한 번에 섞이지 않게 넣는 크기(PIPE_BUF), 커널이 파이프에서 한 번에 옮기는 양
pub const PIPE_SIZE: usize = 4096;
/// 보통의 버퍼 크기. 리눅스와 같아요: bash는 긴 here-document를 읽을 프로그램을 켜기 전에 파이프에 다 넣어 봐서, 작으면 거기서 영영 멈춰요.
/// 자리는 글이 쌓이는 만큼만 잡고, 다 읽으면 놓아요.
pub const PIPE_MAX: usize = 65536;

/// 지금 있는 파이프 수. 많으면(메모리 1 MiB에 하나꼴 넘게) 새 파이프는 작은 버퍼로 만들어요(커널 메모리를 파이프로 다 채우지 못하게).
static PIPES: AtomicUsize = AtomicUsize::new(0);

fn many() -> bool {
    PIPES.load(Ordering::Relaxed) as u64 > (crate::memory::frame_stats().1 >> 20).max(16)
}

pub static PIPE_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("pipe", crate::lock::rank::PIPE);

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// (20단계) 파이프처럼 기다리고 깨우는 다른 것(pty, AF_UNIX 소켓)도 같은 번호 공간에서 번호를 받아요.
pub fn new_wait_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

pub struct Pipe {
    /// 기다리기/깨우기에 쓰는 번호
    pub id: u64,
    /// 버퍼 크기(fcntl F_GETPIPE_SZ/F_SETPIPE_SZ)
    size: AtomicU32,
    inner: IrqLock<Inner>,
}

impl Drop for Pipe {
    fn drop(&mut self) {
        PIPES.fetch_sub(1, Ordering::Relaxed);
    }
}

struct Inner {
    buffer: VecDeque<u8>,
    /// (19단계) 읽는 쪽/쓰는 쪽을 연 수. 이름 있는 파이프(FIFO)는 여러 번 열 수 있어요.
    readers: u32,
    writers: u32,
    /// 쓰는 쪽/읽는 쪽이 한 번이라도 열렸나요? (FIFO를 O_NONBLOCK으로 먼저 연 쪽의 poll은, 쓰는 쪽이 왔다 간 다음에야 POLLHUP이에요.)
    had_writer: bool,
    had_reader: bool,
    /// 지금까지 읽으려고/쓰려고 연 횟수. FIFO를 연 쪽이 상대가 왔다 갔는지 알아요(잠깐 열었다 닫아도 놓치지 않게).
    read_opens: u32,
    write_opens: u32,
}

/// 읽기나 쓰기를 한 번 해 본 결과
pub enum Progress {
    /// n바이트 옮겼어요 (읽기에서 0이면 파일 끝)
    Done(usize),
    /// 지금은 할 수 없어요. 잠들었다가 다시 해 보세요.
    WouldBlock,
    /// 읽는 쪽이 없어요(쓰기에서만)
    Broken,
}

impl Pipe {
    fn sized() -> AtomicU32 {
        let small = many();
        PIPES.fetch_add(1, Ordering::Relaxed);
        AtomicU32::new(if small { PIPE_SIZE } else { PIPE_MAX } as u32)
    }

    pub fn capacity(&self) -> usize {
        self.size.load(Ordering::Relaxed) as usize
    }

    /// F_SETPIPE_SZ: 4 KiB의 2의 거듭제곱 배로 올려 잡고, 정한 크기를 돌려줘요. 64 KiB보다 크게는 EPERM, 쌓인 글보다 작게는 EBUSY예요.
    pub fn set_capacity(&self, want: u64) -> Result<usize, SysError> {
        if want > PIPE_MAX as u64 || (want > self.capacity() as u64 && many()) {
            return Err(SysError::Perm);
        }
        let size = (want as usize).max(PIPE_SIZE).next_power_of_two();
        let p = self.inner.lock();
        if p.buffer.len() > size {
            return Err(SysError::Busy);
        }
        self.size.store(size as u32, Ordering::Relaxed);
        drop(p);
        scheduler::wake_pipe_waiters(self.id);
        Ok(size)
    }

    pub fn new() -> Pipe {
        Pipe {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            size: Self::sized(),
            inner: IrqLock::named(&PIPE_CLASS, Inner { buffer: VecDeque::with_capacity(PIPE_SIZE), readers: 1, writers: 1, had_writer: true, had_reader: true, read_opens: 1, write_opens: 1 }),
        }
    }

    /// (19단계) 이름 있는 파이프(mkfifo): 아직 아무도 열지 않았어요.
    pub fn new_fifo() -> Pipe {
        Pipe {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            size: Self::sized(),
            inner: IrqLock::named(&PIPE_CLASS, Inner { buffer: VecDeque::with_capacity(PIPE_SIZE), readers: 0, writers: 0, had_writer: false, had_reader: false, read_opens: 0, write_opens: 0 }),
        }
    }

    /// 돌려주는 값은 그때까지 상대가 연 횟수예요(met에 넘겨요).
    pub fn open_reader(&self) -> u32 {
        let mut p = self.inner.lock();
        p.readers += 1;
        p.had_reader = true;
        p.read_opens = p.read_opens.wrapping_add(1);
        let seen = p.write_opens;
        drop(p);
        scheduler::wake_pipe_waiters(self.id);
        seen
    }

    pub fn open_writer(&self) -> u32 {
        let mut p = self.inner.lock();
        p.writers += 1;
        p.had_writer = true;
        p.write_opens = p.write_opens.wrapping_add(1);
        let seen = p.read_opens;
        drop(p);
        scheduler::wake_pipe_waiters(self.id);
        seen
    }

    pub fn read_opens(&self) -> u32 {
        self.inner.lock().read_opens
    }

    /// 연 다음에 상대가 있나요, 또는 왔다 갔나요? (writer: 내가 쓰는 쪽인가요)
    pub fn met(&self, writer: bool, seen: u32) -> bool {
        let p = self.inner.lock();
        if writer { p.readers > 0 || p.read_opens != seen } else { p.writers > 0 || p.write_opens != seen }
    }

    /// 읽는 쪽도 쓰는 쪽도 열려 있지 않나요? (FIFO를 다시 처음 상태로 돌릴 때 봐요)
    pub fn unused(&self) -> bool {
        let p = self.inner.lock();
        p.readers == 0 && p.writers == 0
    }

    /// 버퍼에서 꺼내 buf에 담아요.
    pub fn try_read(&self, buf: &mut [u8]) -> Progress {
        let n = {
            let mut p = self.inner.lock();
            if p.buffer.is_empty() {
                return if p.writers > 0 { Progress::WouldBlock } else { Progress::Done(0) };
            }
            let n = buf.len().min(p.buffer.len());
            for (dst, src) in buf.iter_mut().zip(p.buffer.drain(..n)) {
                *dst = src;
            }
            if p.buffer.is_empty() && p.buffer.capacity() > 2 * PIPE_SIZE {
                p.buffer.shrink_to(PIPE_SIZE);
            }
            n
        };
        // 자리가 생겼으니 쓰려고 기다리던 쪽을 깨워요.
        scheduler::wake_pipe_waiters(self.id);
        Progress::Done(n)
    }

    /// bytes를 버퍼에 넣을 수 있는 만큼 넣어요.
    pub fn try_write(&self, bytes: &[u8]) -> Progress {
        let n = {
            let mut p = self.inner.lock();
            if p.readers == 0 {
                return Progress::Broken;
            }
            let room = self.capacity().saturating_sub(p.buffer.len()); // (48단계) unread로 잠깐 넘칠 수 있어요.
            if room == 0 || (room < bytes.len() && bytes.len() <= PIPE_SIZE) {
                return Progress::WouldBlock;
            }
            let mut n = room.min(bytes.len());
            if p.buffer.try_reserve(n).is_err() {
                // 커널 메모리가 모자라요. 잡아 둔 자리(적어도 4 KiB)에 들어가는 만큼만 넣고, 없으면 읽어 가기를 기다려요.
                n = n.min(p.buffer.capacity() - p.buffer.len());
                if n == 0 {
                    return Progress::WouldBlock;
                }
            }
            p.buffer.extend(&bytes[..n]);
            n
        };
        // 데이터가 생겼으니 읽으려고 기다리던 쪽을 깨워요.
        scheduler::wake_pipe_waiters(self.id);
        Progress::Done(n)
    }

    /// (48단계) splice가 꺼냈다가 다 못 보낸 바이트를 맨 앞에 되돌려요.
    pub fn unread(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        {
            let mut p = self.inner.lock();
            for b in bytes.iter().rev() {
                p.buffer.push_front(*b);
            }
        }
        scheduler::wake_pipe_waiters(self.id);
    }

    /// (48단계) 꺼내지 않고 앞에서부터 베껴요(tee).
    pub fn peek(&self, buf: &mut [u8]) -> Progress {
        let p = self.inner.lock();
        if p.buffer.is_empty() {
            return if p.writers > 0 { Progress::WouldBlock } else { Progress::Done(0) };
        }
        let n = buf.len().min(p.buffer.len());
        for (dst, src) in buf.iter_mut().zip(p.buffer.iter()) {
            *dst = *src;
        }
        Progress::Done(n)
    }

    /// (12단계) poll/select용: (읽을 게 있나/파일 끝, PIPE_BUF만큼 쓸 자리가 있나, 읽는 쪽이 닫혔나, 쓰는 쪽이 닫혔나)
    pub fn poll_state(&self) -> (bool, bool, bool, bool) {
        let p = self.inner.lock();
        (!p.buffer.is_empty(), p.buffer.len() + PIPE_SIZE <= self.capacity(), p.had_reader && p.readers == 0, p.had_writer && p.writers == 0)
    }

    /// (12단계) 지금 쌓여 있는 바이트 수(FIONREAD)
    pub fn len(&self) -> usize {
        self.inner.lock().buffer.len()
    }

    pub fn close_reader(&self) {
        let mut p = self.inner.lock();
        p.readers = p.readers.saturating_sub(1);
        drop(p);
        scheduler::wake_pipe_waiters(self.id);
    }

    pub fn close_writer(&self) {
        let mut p = self.inner.lock();
        p.writers = p.writers.saturating_sub(1);
        drop(p);
        scheduler::wake_pipe_waiters(self.id);
    }
}
