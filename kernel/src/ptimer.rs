//! 48단계: POSIX 타이머(timer_create)와 값을 싣는 시그널(sigqueue)
//!
//! 타이머는 프로세스(스레드 묶음)의 것이라 `TimerSet` 하나를 스레드들이 Arc로 나눠 가져요. fork한 자식은 새 것을 받아요.
//!
//! 울리는 길: 시각이 되면 scheduler.rs의 `timed_events`가 `due`를 불러서 시그널을 보내요. 타이머 하나는 줄에 많아야
//! 하나예요. 그 시그널이 아직 안 처리됐는데 또 시각이 지나면 세기만 해요(overrun). 시그널이 꺼내질 때(`delivered`)
//! 그동안 놓친 횟수를 나눗셈으로 한 번에 셈하고 다음 시각을 정해요. 그래서 간격이 1 ns여도 커널이 헛돌지 않아요.
//!
//! 정확도: 커널 틱이 10 ms라서 울림은 늦으면 10 ms쯤 뒤예요. CPU 시간 시계도 틱으로 세니 10 ms 단위예요.

use crate::lock::{IrqLock, LockClass};
use crate::scheduler;
use crate::syscall::{self, Registers, SysError, SysResult};
use crate::task::{SigInfo, Task};
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const TICK_NS: u64 = 1_000_000_000 / crate::pic::TIMER_HZ as u64;

/// 프로세스 하나가 만들 수 있는 타이머 수(리눅스는 RLIMIT_SIGPENDING으로 막아요)
const MAX_TIMERS: usize = 1024;
/// 프로세스 하나가 한 틱에 보낼 수 있는 타이머 시그널 수. 타이머 인터럽트 안에서 하는 일이라 끝을 정해 둬요.
/// 못 보낸 것은 다음 틱에 이어서 보내고, 그사이 지난 횟수는 overrun으로 세요.
const FIRES_PER_TICK: usize = 32;

pub static PTIMER_CLASS: LockClass = LockClass::new("posix-timer", crate::lock::rank::PTIMER);

/// 타이머가 보는 시계
#[derive(Clone, Copy, PartialEq)]
enum Base {
    /// 벽시계 시각(CLOCK_REALTIME에 TIMER_ABSTIME). 시계를 옮기면 울릴 때도 옮겨져요.
    Wall,
    /// 부팅 뒤 지난 시간. CLOCK_REALTIME이어도 "지금부터 얼마 뒤"면 이걸로 재요(리눅스와 같아요).
    Uptime,
    /// 프로세스가 쓴 CPU 시간
    Process,
    /// 스레드 하나가 쓴 CPU 시간
    Thread(u64),
}

struct Timer {
    id: i32,
    /// 커널이 붙이는 겹치지 않는 번호. 줄에 선 시그널(SigInfo의 addr)이 어느 타이머 것인지 이걸로 알아봐요.
    gen: u64,
    base: Base,
    /// CLOCK_REALTIME인가요(TIMER_ABSTIME이면 벽시계로 재요)
    realtime: bool,
    /// (시그널, 콕 집은 스레드). None이면 SIGEV_NONE: 울려도 알리지 않아요.
    notify: Option<(u64, Option<u64>)>,
    value: u64,
    /// 다음에 울릴 시각(base 시계의 나노초). 0이면 꺼짐
    next: u64,
    interval: u64,
    /// 시그널이 줄에 서 있어요(아직 처리 전).
    queued: bool,
    /// 줄에 선 뒤 놓친 횟수
    overrun: u64,
    /// 마지막으로 처리한 시그널이 놓친 횟수(timer_getoverrun)
    last: i32,
}

/// ITIMER_VIRTUAL, ITIMER_PROF: CPU 틱으로 재요. next가 0이면 꺼짐
#[derive(Clone, Copy, Default)]
struct Itimer {
    next: u64,
    interval: u64,
}

#[derive(Default)]
struct Inner {
    timers: Vec<Timer>,
    next_id: i32,
    /// 지난 틱에 다 못 보냈으면 이번에 먼저 볼 자리
    from: usize,
    virt: Itimer,
    prof: Itimer,
}

pub struct TimerSet {
    inner: IrqLock<Inner>,
    /// 켜진 타이머가 있을지도 몰라요(없으면 timed_events가 락을 잡지 않아요).
    armed: AtomicBool,
    /// 사용자 모드에서 보낸 틱(ITIMER_VIRTUAL)
    user_ticks: AtomicU64,
    /// 이미 끝난 스레드들이 쓴 틱
    dead_ticks: AtomicU64,
}

impl TimerSet {
    fn new() -> Arc<TimerSet> {
        Arc::new(TimerSet {
            inner: IrqLock::named(&PTIMER_CLASS, Inner::default()),
            armed: AtomicBool::new(false),
            user_ticks: AtomicU64::new(0),
            dead_ticks: AtomicU64::new(0),
        })
    }
}

/// 태스크마다 들고 다니는 상태(compat.rs의 TaskExt)
pub struct State {
    set: Arc<TimerSet>,
}

impl State {
    pub fn new() -> State {
        State { set: TimerSet::new() }
    }

    /// 이 프로세스에서 먼저 끝난 스레드들이 쓴 CPU 틱
    pub fn dead_ticks(&self) -> u64 {
        self.set.dead_ticks.load(Ordering::Relaxed)
    }

    /// 스레드는 같이 쓰고, fork한 자식은 물려받지 않아요(ITIMER도요).
    pub fn inherited(&self, thread: bool) -> State {
        State { set: if thread { self.set.clone() } else { TimerSet::new() } }
    }

    /// 새 프로그램에는 POSIX 타이머가 없어요. ITIMER는 남아요(리눅스와 같아요).
    pub fn on_exec(&mut self) {
        let gone = core::mem::take(&mut self.set.inner.lock().timers);
        drop(gone);
    }
}

static NEXT_GEN: AtomicU64 = AtomicU64::new(1);
/// CPU 시간을 재는 타이머가 켜져 있을지도 몰라요. 그러면 틱마다 봐요(timed_events가 볼 때마다 다시 정해요).
static CPU_ARMED: AtomicBool = AtomicBool::new(false);

pub fn cpu_armed() -> bool {
    CPU_ARMED.load(Ordering::Relaxed)
}

/// 커널의 POSIX 타이머가 만든 시그널인가요? 사용자가 sigqueue로 흉내 낸 SI_TIMER는 addr이 늘 0이에요.
pub fn is_timer(info: &SigInfo) -> bool {
    info.code == crate::signal::SI_TIMER && info.addr != 0
}

fn now_of(base: Base) -> u64 {
    if base == Base::Wall { crate::clock::now_ns() } else { crate::clock::uptime_ns() }
}

fn is_cpu(base: Base) -> bool {
    matches!(base, Base::Process | Base::Thread(_))
}

/// 이 시각(나노초)이 되는 틱에 timed_events가 보게 해요.
fn schedule_at(next: u64, now: u64) {
    let tick = crate::anonfd::now_tick() + next.saturating_sub(now).div_ceil(TICK_NS).max(1);
    scheduler::note_deadline(tick);
}

/// 타이머 인터럽트가 사용자 모드를 끊었어요(CPU마다, 틱마다).
pub fn user_tick() {
    scheduler::with_timers(|s| {
        s.set.user_ticks.fetch_add(1, Ordering::Relaxed);
    });
}

/// 시계가 갑자기 옮겨졌어요(date -s, settimeofday, adjtimex): 벽시계로 재는 타이머를 바로 다시 봐요.
pub fn clock_was_set() {
    scheduler::note_deadline(crate::anonfd::now_tick() + 1);
}

// ---- 울리기 -----------------------------------------------------------------------------------

/// 보낼 시그널 하나
pub struct Fire {
    pub tgid: u64,
    /// SIGEV_THREAD_ID가 콕 집은 스레드
    pub tid: Option<u64>,
    pub sig: u64,
    pub info: SigInfo,
}

fn process_ticks(tasks: &[Box<Task>], tgid: u64, set: &TimerSet) -> u64 {
    let live: u64 = tasks
        .iter()
        .filter(|t| t.tgid == tgid && t.state != crate::task::State::Finished)
        .map(|t| t.cpu_ticks.load(Ordering::Relaxed))
        .sum();
    live + set.dead_ticks.load(Ordering::Relaxed)
}

/// 시각이 된 타이머들을 골라요. 스케줄러 락 안에서 불러요(timed_events). 다음 시각도 여기서 알려요.
pub fn due(tasks: &[Box<Task>]) -> Vec<Fire> {
    let mut fires = Vec::new();
    let mut seen: Vec<*const TimerSet> = Vec::new();
    let mut cpu = false;
    for t in tasks.iter().filter(|t| t.state != crate::task::State::Finished && t.is_user()) {
        let set = &t.x.timers.set;
        if !set.armed.load(Ordering::Relaxed) || seen.contains(&Arc::as_ptr(set)) {
            continue;
        }
        seen.push(Arc::as_ptr(set));
        let tgid = t.tgid;
        let ticks = process_ticks(tasks, tgid, set);
        let mut inner = set.inner.lock();
        let mut armed = false;
        let mut budget = FIRES_PER_TICK;
        let count = inner.timers.len();
        let from = core::mem::take(&mut inner.from);
        for i in (0..count).map(|k| (from + k) % count) {
            let tm = &mut inner.timers[i];
            if tm.next == 0 || tm.notify.is_none() {
                continue;
            }
            armed = true;
            let on_cpu = is_cpu(tm.base);
            cpu |= on_cpu;
            // 줄에 서 있는 동안 벽시계·부팅 시계 타이머는 볼 게 없어요(꺼낼 때 셈해요).
            if tm.queued && !on_cpu {
                continue;
            }
            let now = match tm.base {
                Base::Process => ticks * TICK_NS,
                Base::Thread(tid) => match tasks.iter().find(|o| o.id == tid && o.state != crate::task::State::Finished) {
                    Some(o) => o.cpu_ticks.load(Ordering::Relaxed) * TICK_NS,
                    None => continue, // 그 스레드는 끝났어요. 이제 시간이 흐르지 않아요.
                },
                b => now_of(b),
            };
            if now < tm.next {
                if !on_cpu {
                    schedule_at(tm.next, now);
                }
                continue;
            }
            if !tm.queued && budget == 0 {
                inner.from = i;
                scheduler::note_deadline(crate::anonfd::now_tick() + 1);
                break;
            }
            // 지난 횟수: 하나는 시그널, 나머지는 놓친 것
            let n = passed(tm, now);
            if tm.queued {
                tm.overrun = tm.overrun.saturating_add(n);
                continue;
            }
            budget -= 1;
            tm.overrun = n - 1;
            tm.queued = true;
            let (sig, tid) = tm.notify.unwrap();
            let info = SigInfo { code: crate::signal::SI_TIMER, pid: tm.id as u32, value: tm.value, addr: tm.gen, ..Default::default() };
            fires.push(Fire { tgid, tid, sig, info });
        }
        // ITIMER_VIRTUAL(SIGVTALRM 26), ITIMER_PROF(SIGPROF 27)
        let user = set.user_ticks.load(Ordering::Relaxed);
        for (which, now, sig) in [(0, user, 26), (1, ticks, 27)] {
            let it = if which == 0 { &mut inner.virt } else { &mut inner.prof };
            if it.next == 0 {
                continue;
            }
            if now >= it.next {
                it.next = if it.interval != 0 { it.next + ((now - it.next) / it.interval + 1) * it.interval } else { 0 };
                fires.push(Fire { tgid, tid: None, sig, info: SigInfo { code: crate::signal::SI_KERNEL, ..Default::default() } });
            }
            if it.next != 0 {
                armed = true;
                cpu = true;
            }
        }
        set.armed.store(armed, Ordering::Relaxed);
    }
    CPU_ARMED.store(cpu, Ordering::Relaxed);
    fires
}

/// now까지 몇 번 울렸는지 세고(1 이상) next를 now 다음으로 옮겨요. now >= next일 때만 불러요.
fn passed(tm: &mut Timer, now: u64) -> u64 {
    if tm.interval == 0 {
        tm.next = 0;
        return 1;
    }
    let n = (now - tm.next) / tm.interval + 1;
    tm.next = tm.next.saturating_add(n.saturating_mul(tm.interval));
    n
}

/// 보낸 시그널이 무시돼서(SIG_IGN, 멈추는 시그널, 사라진 스레드) 줄에 서지 않았어요: 다음 울림을 이어 가요.
pub fn not_queued(tasks: &[Box<Task>], f: &Fire) {
    if let Some(t) = tasks.iter().find(|t| t.tgid == f.tgid && t.state != crate::task::State::Finished) {
        settle(&t.x.timers.set, f.info.addr);
    }
}

/// 타이머 gen의 시그널이 줄에서 나왔어요. 그동안 놓친 횟수를 돌려주고 다음 시각을 잡아요.
fn settle(set: &TimerSet, gen: u64) -> i32 {
    let mut inner = set.inner.lock();
    let Some(tm) = inner.timers.iter_mut().find(|tm| tm.gen == gen) else { return 0 };
    if !tm.queued {
        return tm.last;
    }
    tm.queued = false;
    if tm.next != 0 && !is_cpu(tm.base) {
        let now = now_of(tm.base);
        if now >= tm.next {
            let n = passed(tm, now);
            tm.overrun = tm.overrun.saturating_add(n);
        }
        schedule_at(tm.next, now);
    }
    tm.last = tm.overrun.min(i32::MAX as u64) as i32;
    tm.overrun = 0;
    let last = tm.last;
    if tm.next != 0 {
        set.armed.store(true, Ordering::Relaxed);
    }
    last
}

/// 기다리던 타이머 시그널을 꺼냈어요(signal::pop_pending, 스케줄러 락 안). si_overrun을 채워요.
pub fn delivered(t: &Task, info: &mut SigInfo) {
    info.uid = settle(&t.x.timers.set, info.addr) as u32;
}

/// 스레드가 끝나요(스케줄러 락 안): 쓴 CPU 시간을 프로세스 몫에 남기고, 이 스레드에 서 있던 타이머 시그널을 돌려줘요.
/// 스레드를 콕 집은 것은 갈 곳이 없으니 버려요.
pub fn thread_gone(t: &mut Task) -> Vec<Fire> {
    let set = t.x.timers.set.clone();
    set.dead_ticks.fetch_add(t.cpu_ticks.load(Ordering::Relaxed), Ordering::Relaxed);
    let mut back = Vec::new();
    for (sig, info) in crate::signal::take_timers(t, 0) {
        let aimed = set.inner.lock().timers.iter().find(|tm| tm.gen == info.addr).is_none_or(|tm| matches!(tm.notify, Some((_, Some(_)))));
        if aimed {
            settle(&set, info.addr);
        } else {
            back.push(Fire { tgid: t.tgid, tid: None, sig, info });
        }
    }
    back
}

/// exec: 지금 태스크에 서 있는 타이머 시그널을 버려요(타이머도 곧 사라져요).
pub fn exec_drop(t: &mut Task) {
    let _ = crate::signal::take_timers(t, 0);
}

// ---- CPU 시간 ---------------------------------------------------------------------------------

/// 지금 프로세스의 모든 스레드(끝난 것도)가 쓴 CPU 시간(나노초)
pub fn process_cpu_ns() -> u64 {
    let mut ticks = 0;
    let mut dead = 0;
    scheduler::with_group(|t| {
        ticks += t.cpu_ticks.load(Ordering::Relaxed);
        dead = t.x.timers.set.dead_ticks.load(Ordering::Relaxed);
    });
    (ticks + dead) * TICK_NS
}

/// 이 프로세스의 스레드 tid가 쓴 CPU 시간
fn thread_cpu_ns(tid: u64) -> Option<u64> {
    let mut got = None;
    scheduler::with_group(|t| {
        if t.id == tid {
            got = Some(t.cpu_ticks.load(Ordering::Relaxed) * TICK_NS);
        }
    });
    got
}

/// CLOCK_PROCESS_CPUTIME_ID(2), CLOCK_THREAD_CPUTIME_ID(3), 그리고 pthread_getcpuclockid·clock_getcpuclockid가 만드는
/// 음수 번호((~pid << 3) | 6 또는 2). 음수 번호는 내 프로세스와 그 스레드만 돼요.
fn cpu_base(clock: u64) -> Option<Base> {
    let c = clock as i32;
    match c {
        2 => Some(Base::Process),
        3 => Some(Base::Thread(scheduler::current_id())),
        c if c < 0 => {
            let pid = !(c >> 3);
            match c & 7 {
                6 if pid == 0 => Some(Base::Thread(scheduler::current_id())),
                6 => thread_cpu_ns(pid as u64).map(|_| Base::Thread(pid as u64)),
                2 if pid == 0 || pid as u64 == scheduler::current_tgid() => Some(Base::Process),
                _ => None,
            }
        }
        _ => None,
    }
}

/// clock_gettime의 CPU 시간 시계들. 모르는 번호면 None
pub fn cpu_clock_ns(clock: u64) -> Option<u64> {
    cpu_base(clock).map(base_now)
}

fn base_now(base: Base) -> u64 {
    match base {
        Base::Process => process_cpu_ns(),
        Base::Thread(tid) => thread_cpu_ns(tid).unwrap_or(0),
        b => now_of(b),
    }
}

// ---- 시스템 호출 --------------------------------------------------------------------------------

fn my_set() -> Arc<TimerSet> {
    scheduler::with_current(|t| t.x.timers.set.clone())
}

/// timer_create(시계, sigevent, 번호를 적을 곳)
fn create(clock: u64, event: u64, out: u64) -> SysResult {
    let (base, realtime) = match clock as i32 {
        0 => (Base::Uptime, true),
        1 | 7 => (Base::Uptime, false),
        // MONOTONIC_RAW, _COARSE, 그리고 잠든 컴퓨터를 깨우는 _ALARM 시계로는 만들 수 없어요(리눅스도 같은 오류).
        4 | 5 | 6 | 8 | 9 => return Err(SysError::OpNotSupp),
        _ => (cpu_base(clock).ok_or(SysError::Invalid)?, false),
    };
    let mut value = None;
    let mut notify = Some((scheduler::SIGALRM, None));
    if event != 0 {
        // struct sigevent: sigev_value, sigev_signo, sigev_notify, sigev_notify_thread_id
        let mut b = [0u8; 20];
        b.copy_from_slice(syscall::user_bytes(event, 20)?);
        value = Some(u64::from_le_bytes(b[0..8].try_into().unwrap()));
        let sig = i32::from_le_bytes(b[8..12].try_into().unwrap());
        let how = i32::from_le_bytes(b[12..16].try_into().unwrap());
        let tid = i32::from_le_bytes(b[16..20].try_into().unwrap());
        const SIGEV_SIGNAL: i32 = 0;
        const SIGEV_NONE: i32 = 1;
        const SIGEV_THREAD: i32 = 2;
        const SIGEV_THREAD_ID: i32 = 4;
        notify = match how {
            SIGEV_NONE => None,
            SIGEV_SIGNAL | SIGEV_THREAD | SIGEV_THREAD_ID => {
                if !(1..=64).contains(&sig) {
                    return Err(SysError::Invalid);
                }
                let mut aim = None;
                if how == SIGEV_THREAD_ID {
                    // 같은 프로세스의 스레드여야 해요.
                    if tid <= 0 || thread_cpu_ns(tid as u64).is_none() {
                        return Err(SysError::Invalid);
                    }
                    aim = Some(tid as u64);
                }
                Some((sig as u64, aim))
            }
            _ => return Err(SysError::Invalid),
        };
    }
    crate::linux::c_out(out, 4)?;
    let set = my_set();
    let id = {
        let mut inner = set.inner.lock();
        if inner.timers.len() >= MAX_TIMERS {
            return Err(SysError::Again);
        }
        while inner.timers.iter().any(|t| t.id == inner.next_id) {
            inner.next_id = inner.next_id.checked_add(1).unwrap_or(0);
        }
        let id = inner.next_id;
        inner.next_id = id.checked_add(1).unwrap_or(0);
        inner.timers.push(Timer {
            id,
            gen: NEXT_GEN.fetch_add(1, Ordering::Relaxed),
            base,
            realtime,
            notify,
            value: value.unwrap_or(id as u64),
            next: 0,
            interval: 0,
            queued: false,
            overrun: 0,
            last: 0,
        });
        id
    };
    if let Err(e) = crate::linux::write_user(out, &id.to_le_bytes()) {
        set.inner.lock().timers.retain(|t| t.id != id);
        return Err(e);
    }
    Ok(0)
}

/// (지금부터 남은 시간, 간격)
fn left(tm: &Timer, now: u64) -> (u64, u64) {
    if tm.next == 0 {
        return (0, tm.interval);
    }
    if now < tm.next {
        return (tm.next - now, tm.interval);
    }
    if tm.interval == 0 {
        // 막 시각이 됐는데 아직 시그널을 안 보냈어요. SIGEV_NONE이면 끝난 거예요.
        return (if tm.notify.is_none() { 0 } else { 1 }, 0);
    }
    (tm.interval - (now - tm.next) % tm.interval, tm.interval)
}

fn itimerspec(left: u64, interval: u64) -> [u8; 32] {
    let mut b = [0u8; 32];
    b[0..16].copy_from_slice(&crate::linux::timespec(interval));
    b[16..32].copy_from_slice(&crate::linux::timespec(left));
    b
}

fn find<R>(set: &TimerSet, id: u64, f: impl FnOnce(&mut Timer) -> R) -> Result<R, SysError> {
    let mut inner = set.inner.lock();
    inner.timers.iter_mut().find(|t| t.id == id as i32).map(f).ok_or(SysError::Invalid)
}

fn gettime(id: u64, out: u64) -> SysResult {
    let set = my_set();
    let base = find(&set, id, |t| t.base)?;
    let now = base_now(base);
    let (l, i) = find(&set, id, |t| left(t, now))?;
    crate::linux::write_user(out, &itimerspec(l, i))?;
    Ok(0)
}

fn settime(id: u64, flags: u64, new: u64, old: u64) -> SysResult {
    const TIMER_ABSTIME: u64 = 1;
    if new == 0 {
        return Err(SysError::Invalid);
    }
    let interval = crate::linuxext::read_timespec(new)?;
    let value = crate::linuxext::read_timespec(new + 16)?;
    if old != 0 {
        crate::linux::c_out(old, 32)?;
    }
    let set = my_set();
    // 먼저 꺼요. 그 뒤에 줄에 서 있던 옛 시그널을 치워요(지난 설정의 시그널이 새 설정 뒤에 오지 않게).
    let base = find(&set, id, |t| t.base)?;
    let now = base_now(base);
    let (gen, was, realtime) = find(&set, id, |t| {
        let was = left(t, now);
        (t.next, t.queued, t.overrun, t.last) = (0, false, 0, 0);
        (t.gen, was, t.realtime)
    })?;
    scheduler::with_group(|t| {
        crate::signal::take_timers(t, gen);
    });
    let abs = flags & TIMER_ABSTIME != 0;
    let base = if is_cpu(base) {
        base
    } else if abs && realtime {
        Base::Wall
    } else {
        Base::Uptime
    };
    let now = base_now(base);
    let next = match value {
        0 => 0,
        v if abs => v,
        v => now.saturating_add(v),
    };
    find(&set, id, |t| {
        t.base = base;
        t.interval = interval;
        t.next = next;
    })?;
    if next != 0 {
        set.armed.store(true, Ordering::Relaxed);
        if is_cpu(base) {
            CPU_ARMED.store(true, Ordering::Relaxed);
        }
        // 틱마다 보는 CPU 타이머도 여기서 한 번 불러 줘요(CPU_ARMED를 막 지운 참이어도 놓치지 않게).
        schedule_at(if is_cpu(base) { now } else { next }, now);
    }
    if old != 0 {
        crate::linux::write_user(old, &itimerspec(was.0, was.1))?;
    }
    Ok(0)
}

fn delete(id: u64) -> SysResult {
    let set = my_set();
    let gone = {
        let mut inner = set.inner.lock();
        let i = inner.timers.iter().position(|t| t.id == id as i32).ok_or(SysError::Invalid)?;
        inner.timers.swap_remove(i)
    };
    // 줄에 서 있던 이 타이머의 시그널도 함께 사라져요.
    scheduler::with_group(|t| {
        crate::signal::take_timers(t, gone.gen);
    });
    Ok(0)
}

// ---- ITIMER_VIRTUAL, ITIMER_PROF (setitimer의 1번, 2번. 0번 REAL은 linux.rs에 있어요) ----------------

/// 지금까지의 틱: VIRTUAL은 사용자 모드만, PROF는 커널까지
fn itimer_now(set: &TimerSet, which: u64) -> u64 {
    if which == 1 { set.user_ticks.load(Ordering::Relaxed) } else { process_cpu_ns() / TICK_NS }
}

/// (간격, 남은 틱)
pub fn get_itimer(which: u64) -> (u64, u64) {
    let set = my_set();
    let now = itimer_now(&set, which);
    let inner = set.inner.lock();
    let it = if which == 1 { inner.virt } else { inner.prof };
    (it.interval, if it.next == 0 { 0 } else { it.next.saturating_sub(now).max(1) })
}

pub fn set_itimer(which: u64, value: u64, interval: u64) {
    let set = my_set();
    let now = itimer_now(&set, which);
    {
        let mut inner = set.inner.lock();
        let it = if which == 1 { &mut inner.virt } else { &mut inner.prof };
        *it = if value == 0 { Itimer::default() } else { Itimer { next: now.saturating_add(value), interval } };
    }
    if value != 0 {
        set.armed.store(true, Ordering::Relaxed);
        CPU_ARMED.store(true, Ordering::Relaxed);
        clock_was_set(); // 다음 틱에 한 번 봐요.
    }
}

// ---- 값을 싣는 시그널 ------------------------------------------------------------------------------

/// 사용자가 만든 siginfo를 읽어요(sig는 부른 번호로 덮어요).
pub fn read_siginfo(sig: u64, ptr: u64) -> Result<(i32, SigInfo), SysError> {
    let mut b = [0u8; 128];
    b.copy_from_slice(syscall::user_bytes(ptr, 128)?);
    let int = |at: usize| i32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let long = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
    let mut info = SigInfo { code: int(8), errno: int(4), ..Default::default() };
    // siginfo_bytes와 같은 나누기. addr은 커널 타이머 표시로도 쓰니, 진짜 주소 칸일 때(code > 0)만 채워요.
    if matches!(sig, 4 | 5 | 7 | 8 | 11) && info.code > 0 && info.code != crate::signal::SI_KERNEL {
        info.addr = long(16);
    } else if sig == 31 && info.code == 1 {
        info.addr = long(16);
        info.status = int(24);
        info.uid = int(28) as u32;
    } else {
        info.pid = int(16) as u32;
        info.uid = int(20) as u32;
        if sig == scheduler::SIGCHLD && info.code > 0 {
            info.status = int(24);
        } else {
            info.value = long(24);
        }
    }
    Ok((int(0), info))
}

/// 남에게 보내는 siginfo는 커널이 보낸 척(code >= 0)하거나 tgkill인 척(SI_TKILL)할 수 없어요.
pub fn forged(info: &SigInfo, tgid: u64) -> bool {
    const SI_TKILL: i32 = -6;
    (info.code >= 0 || info.code == SI_TKILL) && tgid != scheduler::current_tgid()
}

/// rt_sigqueueinfo(tid = None), rt_tgsigqueueinfo
fn queue(tgid: u64, tid: Option<u64>, sig: u64, ptr: u64) -> SysResult {
    let (tgid, sig) = (tgid as i32 as i64, sig as i32 as i64 as u64);
    let tid = tid.map(|t| t as i32 as i64);
    let (_, info) = read_siginfo(sig, ptr)?;
    if tgid <= 0 || tid.is_some_and(|t| t <= 0) {
        // 리눅스: tgsigqueueinfo는 EINVAL, sigqueueinfo는 그런 프로세스가 없으니 ESRCH
        return Err(if tid.is_some() { SysError::Invalid } else { SysError::NoProcess });
    }
    if forged(&info, tgid as u64) {
        return Err(SysError::Perm);
    }
    send(tgid as u64, tid.map(|t| t as u64), sig, info)
}

/// 권한을 보고 보내요. 그 때문에 내가 끝나야 하면 돌아오지 않아요.
pub fn send(tgid: u64, tid: Option<u64>, sig: u64, info: SigInfo) -> SysResult {
    if sig > 64 {
        return Err(SysError::Invalid);
    }
    if scheduler::queue_signal(tgid, tid, sig, info)? {
        scheduler::exit_current(-(sig as i64));
    }
    Ok(0)
}

/// 우리 번호면 Some(결과), 아니면 None
pub fn call(number: u64, regs: &mut Registers) -> Option<SysResult> {
    let (a, b, c, d) = (regs.rdi, regs.rsi, regs.rdx, regs.r10);
    Some(match number {
        222 => create(a, b, c),
        223 => settime(a, b, c, d),
        224 => gettime(a, b),
        225 => find(&my_set(), a, |t| t.last as u64), // timer_getoverrun
        226 => delete(a),
        129 => queue(a, None, b, c),    // rt_sigqueueinfo
        297 => queue(a, Some(b), c, d), // rt_tgsigqueueinfo
        _ => return None,
    })
}

pub fn audit_before(_number: u64, _regs: &Registers) -> Option<crate::audit::Pending> {
    None
}
