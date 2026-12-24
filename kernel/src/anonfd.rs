//! (34단계) 이름 없는 파일 번호(anon_inode)들: timerfd, signalfd, inotify.
//!
//! 이벤트 루프(libuv, glib, systemd, tokio...)는 "시간이 됐어요", "시그널이 왔어요", "파일이 바뀌었어요"를
//! 모두 파일 번호로 받아요. 그러면 epoll 하나로 한꺼번에 기다릴 수 있거든요.
//! 셋 다 eventfd와 같은 방법으로 기다리고 깨워요(파이프 번호 공간, wake_pipe_waiters).
//!
//! 셋의 공통 모양은 AnonFile 트레이트예요. Handle::Anon 하나로 read/write/poll/fstat/close가 다 돼요.
//!
//! 시간이 되면 깨우기(ktimer): timerfd를 기다리는 태스크는 "정해진 시각"이 있는 잠이 아니라 파이프 기다림으로
//! 자요(epoll·poll로 다른 번호와 함께 기다릴 수도 있어서요). 그래서 커널 타이머 표에 (틱, 기다림 번호)를 넣어 두고,
//! 타이머 인터럽트가 그 시각에 wake_pipe_waiters를 불러요.

use crate::lock::IrqLock;
use crate::scheduler;
use crate::syscall::SysError;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

/// 이름 없는 파일 하나
pub trait AnonFile: Send + Sync {
    /// /proc/<pid>/fd에 보일 이름: anon_inode:[이것]
    fn kind(&self) -> &'static str;
    /// 원래 종류로 바꿔 보기(timerfd_settime이 TimerFd를 찾을 때)
    fn as_any(&self) -> &dyn core::any::Any;
    /// 기다리기/깨우기 번호
    fn wait_id(&self) -> u64;
    /// 읽기. Ok(None)이면 지금 읽을 게 없어요(기다려야 해요).
    fn try_read(&self, buf: &mut [u8]) -> Result<Option<usize>, SysError>;
    /// 쓰기. 기본은 EINVAL(리눅스도 timerfd, signalfd, inotify에 쓰면 EINVAL이에요).
    fn try_write(&self, _bytes: &[u8]) -> Result<Option<usize>, SysError> {
        Err(SysError::Invalid)
    }
    /// poll용: (읽을 수 있나, 쓸 수 있나)
    fn poll_state(&self) -> (bool, bool);
    /// /proc/<pid>/fdinfo에 덧붙일 줄들
    fn fdinfo(&self) -> String {
        String::new()
    }
    /// (48단계) /proc/<pid>/fd에 anon_inode:[...] 대신 보일 글자(이름 공간)
    fn link_text(&self) -> Option<String> {
        None
    }
    /// (48단계) fstat의 (장치, 아이노드)가 정해져 있으면
    fn stat_id(&self) -> Option<(u64, u64)> {
        None
    }
    /// FIONREAD: 지금 읽을 수 있는 바이트 수
    fn readable_bytes(&self) -> usize {
        0
    }
}

// ---- 커널 타이머 표 ---------------------------------------------------------------------

/// (틱, 기다림 번호). 그 틱이 되면 그 번호를 기다리는 태스크를 깨워요.
static KTIMERS: IrqLock<Vec<(u64, u64)>> = IrqLock::new(Vec::new());
/// 표에서 가장 이른 틱(없으면 u64::MAX). 타이머 인터럽트가 락 없이 보고 지나가요.
static KNEXT: AtomicU64 = AtomicU64::new(u64::MAX);

pub fn now_tick() -> u64 {
    crate::interrupts::TICKS.load(Ordering::Relaxed)
}

/// 나노초 간격 -> 틱 수(올림)
pub fn ns_to_ticks(ns: u64) -> u64 {
    let tick_ns = 1_000_000_000 / crate::pic::TIMER_HZ as u64;
    ns.div_ceil(tick_ns)
}

/// tick이 되면 id를 기다리는 태스크를 깨워 달라고 적어 둬요. (46단계) 번호마다 한 줄뿐이고 가장 이른 틱을 적어요:
/// 깬 쪽은 아직 때가 아니면 다시 적고 자요. 그래서 오래 기다리려다 그만둔 부탁이 쌓이지 않아요.
pub fn wake_at(tick: u64, id: u64) {
    note(tick, id, false);
}

/// 줄을 새로 쓰거나(replace) 더 이른 쪽으로 당겨요.
fn note(tick: u64, id: u64, replace: bool) {
    let mut t = KTIMERS.lock();
    match t.iter_mut().find(|e| e.1 == id) {
        Some(e) => e.0 = if replace { tick } else { e.0.min(tick) },
        None => t.push((tick, id)),
    }
    KNEXT.fetch_min(tick, Ordering::SeqCst);
}

/// (46단계) 이 번호는 이제 없어요.
pub fn forget(id: u64) {
    KTIMERS.lock().retain(|e| e.1 != id);
}

/// 타이머 인터럽트(CPU 0)가 매 틱 불러요. 시각이 된 것들을 깨워요.
pub fn on_tick(now: u64) {
    if now < KNEXT.load(Ordering::SeqCst) {
        return;
    }
    let due: Vec<u64> = {
        let mut t = KTIMERS.lock();
        let mut due = Vec::new();
        let mut next = u64::MAX;
        t.retain(|&(k, id)| {
            if k <= now {
                due.push(id);
                false
            } else {
                next = next.min(k);
                true
            }
        });
        KNEXT.store(next, Ordering::SeqCst);
        due
    };
    for id in due {
        scheduler::wake_pipe_waiters(id);
    }
}

// ---- timerfd ------------------------------------------------------------------------------

pub const CLOCK_REALTIME: u64 = 0;
pub const CLOCK_MONOTONIC: u64 = 1;
pub const CLOCK_BOOTTIME: u64 = 7;
pub const CLOCK_REALTIME_ALARM: u64 = 8;
pub const CLOCK_BOOTTIME_ALARM: u64 = 9;

struct TimerState {
    /// 다음에 울릴 시각(이 시계의 나노초). 0이면 꺼져 있어요.
    next: u64,
    /// 반복 간격(나노초). 0이면 한 번만.
    interval: u64,
    /// 아직 안 읽어 간 울림 횟수
    expired: u64,
    /// 마지막으로 커널 타이머 표에 적은 틱(같은 걸 또 적지 않게)
    armed_tick: u64,
}

pub struct TimerFd {
    id: u64,
    pub clock: u64,
    state: IrqLock<TimerState>,
}

impl TimerFd {
    pub fn new(clock: u64) -> TimerFd {
        TimerFd {
            id: crate::pipe::new_wait_id(),
            clock,
            state: IrqLock::new(TimerState { next: 0, interval: 0, expired: 0, armed_tick: 0 }),
        }
    }

    /// 이 시계의 지금 시각(나노초)
    pub fn now(&self) -> u64 {
        clock_now(self.clock)
    }

    /// 지난 울림을 세어 expired에 더해요. 다음 울림이 있으면 커널 타이머 표에 적어요.
    fn update(&self, st: &mut TimerState) {
        let now = self.now();
        if st.next != 0 && now >= st.next {
            if st.interval != 0 {
                let n = ((now - st.next) / st.interval).saturating_add(1);
                st.expired = st.expired.saturating_add(n);
                st.next = st.next.saturating_add(n.saturating_mul(st.interval));
            } else {
                st.expired = st.expired.saturating_add(1);
                st.next = 0;
            }
        }
        if st.next != 0 {
            let tick = now_tick().saturating_add(ns_to_ticks(st.next.saturating_sub(now)).max(1));
            if st.armed_tick != tick {
                st.armed_tick = tick;
                note(tick, self.id, true); // 다음 울림은 하나뿐이에요.
            }
        }
    }

    /// timerfd_settime. value_ns가 0이면 꺼요. abs면 value_ns가 이 시계의 시각이에요.
    /// 돌려주는 값: 바꾸기 전의 (남은 시간, 간격)
    pub fn set(&self, value_ns: u64, interval_ns: u64, abs: bool) -> (u64, u64) {
        let old = self.get();
        {
            let mut st = self.state.lock();
            st.expired = 0;
            st.interval = interval_ns;
            st.armed_tick = 0;
            st.next = if value_ns == 0 {
                0
            } else if abs {
                value_ns.max(1)
            } else {
                self.now().saturating_add(value_ns)
            };
            if st.next == 0 {
                st.interval = 0;
            }
            self.update(&mut st);
        }
        scheduler::wake_pipe_waiters(self.id);
        old
    }

    /// timerfd_gettime: (다음 울림까지 남은 시간, 간격)
    pub fn get(&self) -> (u64, u64) {
        let mut st = self.state.lock();
        self.update(&mut st);
        let left = if st.next == 0 { 0 } else { st.next.saturating_sub(self.now()).max(1) };
        (left, st.interval)
    }
}

impl Drop for TimerFd {
    fn drop(&mut self) {
        forget(self.id);
    }
}

impl AnonFile for TimerFd {
    fn as_any(&self) -> &dyn core::any::Any {
        self
    }
    fn kind(&self) -> &'static str {
        "timerfd"
    }
    fn wait_id(&self) -> u64 {
        self.id
    }
    fn try_read(&self, buf: &mut [u8]) -> Result<Option<usize>, SysError> {
        if buf.len() < 8 {
            return Err(SysError::Invalid);
        }
        let mut st = self.state.lock();
        self.update(&mut st);
        if st.expired == 0 {
            return Ok(None);
        }
        buf[..8].copy_from_slice(&st.expired.to_le_bytes());
        st.expired = 0;
        Ok(Some(8))
    }
    fn poll_state(&self) -> (bool, bool) {
        let mut st = self.state.lock();
        self.update(&mut st);
        (st.expired > 0, false)
    }
    fn fdinfo(&self) -> String {
        let (left, interval) = self.get();
        let ticks = self.state.lock().expired;
        alloc::format!(
            "clockid: {}\nticks: {}\nsettime flags: 00\nit_value: ({}, {})\nit_interval: ({}, {})\n",
            self.clock,
            ticks,
            left / 1_000_000_000,
            left % 1_000_000_000,
            interval / 1_000_000_000,
            interval % 1_000_000_000
        )
    }
    fn readable_bytes(&self) -> usize {
        if self.poll_state().0 { 8 } else { 0 }
    }
}

/// 시계 번호 -> 지금 시각(나노초). REALTIME은 벽시계, 나머지는 부팅 뒤 시간(잠들기가 없어서 BOOTTIME도 같아요).
pub fn clock_now(clock: u64) -> u64 {
    match clock {
        CLOCK_REALTIME | CLOCK_REALTIME_ALARM => crate::clock::now_ns(),
        _ => crate::clock::uptime_ns(),
    }
}

// ---- signalfd -----------------------------------------------------------------------------

/// 모든 signalfd가 함께 쓰는 기다림 번호(시그널이 막힌 채 쌓이면 이 번호를 깨워요).
static SIGNALFD_WAIT: AtomicU64 = AtomicU64::new(0);

pub fn signalfd_wait_id() -> u64 {
    let v = SIGNALFD_WAIT.load(Ordering::Relaxed);
    if v != 0 {
        return v;
    }
    let id = crate::pipe::new_wait_id();
    match SIGNALFD_WAIT.compare_exchange(0, id, Ordering::SeqCst, Ordering::SeqCst) {
        Ok(_) => id,
        Err(other) => other,
    }
}

pub struct SignalFd {
    pub mask: AtomicU64,
}

impl SignalFd {
    pub fn new(mask: u64) -> SignalFd {
        signalfd_wait_id();
        SignalFd { mask: AtomicU64::new(mask & !scheduler::UNBLOCKABLE_BITS) }
    }
}

impl AnonFile for SignalFd {
    fn as_any(&self) -> &dyn core::any::Any {
        self
    }
    fn kind(&self) -> &'static str {
        "signalfd"
    }
    fn wait_id(&self) -> u64 {
        signalfd_wait_id()
    }
    fn try_read(&self, buf: &mut [u8]) -> Result<Option<usize>, SysError> {
        if buf.len() < 128 {
            return Err(SysError::Invalid);
        }
        let mask = self.mask.load(Ordering::Relaxed);
        let mut done = 0;
        while done + 128 <= buf.len() {
            let Some((sig, info)) = scheduler::take_signal(mask) else { break };
            // struct signalfd_siginfo (128바이트)
            let b = &mut buf[done..done + 128];
            b.fill(0);
            b[0..4].copy_from_slice(&(sig as u32).to_le_bytes()); // ssi_signo
            b[8..12].copy_from_slice(&info.code.to_le_bytes()); // ssi_code
            if info.code == crate::signal::SI_TIMER {
                b[24..28].copy_from_slice(&info.pid.to_le_bytes()); // (48단계) ssi_tid = 타이머 번호
                b[32..36].copy_from_slice(&info.uid.to_le_bytes()); // ssi_overrun
            } else {
                b[12..16].copy_from_slice(&info.pid.to_le_bytes()); // ssi_pid
                b[16..20].copy_from_slice(&info.uid.to_le_bytes()); // ssi_uid
            }
            b[40..44].copy_from_slice(&info.status.to_le_bytes()); // ssi_status
            b[44..48].copy_from_slice(&(info.value as u32).to_le_bytes()); // ssi_int
            b[48..56].copy_from_slice(&info.value.to_le_bytes()); // ssi_ptr
            done += 128;
        }
        Ok(if done == 0 { None } else { Some(done) })
    }
    fn poll_state(&self) -> (bool, bool) {
        (scheduler::signal_queued(self.mask.load(Ordering::Relaxed)), false)
    }
    fn fdinfo(&self) -> String {
        alloc::format!("sigmask:\t{:016x}\n", self.mask.load(Ordering::Relaxed))
    }
    fn readable_bytes(&self) -> usize {
        if self.poll_state().0 { 128 } else { 0 }
    }
}
