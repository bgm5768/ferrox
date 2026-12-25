//! 스케줄러.
//!
//! 3단계의 스케줄러에 4단계에서 세 가지가 더해졌어요.
//!   1. 주소 공간 전환: 사용자 프로세스로 바꿀 때 CR3(L4 테이블)를 그 프로세스 것으로 바꿔요.
//!      커널 영역은 모든 주소 공간이 공유하니, 바꾸는 순간에도 커널 코드와 스택은 그대로 보여요.
//!   2. 커널 스택 알려 주기: TSS의 rsp0를 그 프로세스의 커널 스택 꼭대기로 바꿔요.
//!      사용자 모드에서 인터럽트나 시스템 호출이 오면 CPU가 그 스택으로 갈아타요.
//!   3. 종료 코드와 기다리기: 프로세스가 끝나면 종료 코드를 남기고, 그걸 기다리던
//!      태스크(보통 셸)를 깨워요. 끝난 프로세스의 주소 공간과 커널 스택은 다음 전환 때 회수해요.
//!
//! 8단계에서 더해진 것
//!   4. fork로 만든 자식, 좀비(끝났지만 부모가 아직 종료 코드를 안 가져간 프로세스), waitpid
//!   5. 프로세스 그룹과 시그널: Ctrl+C는 앞쪽(foreground) 그룹 전체에 SIGINT를 보내요.
//!   6. 끝난 프로세스의 파일 디스크립터 정리: 파이프 끝이 진짜로 닫혀야 상대가 EOF를 받아요.
//!
//! 16단계: CPU별 실행 대기열
//!   15단계까지는 태스크 목록 하나를 락 하나(스케줄러 락)로 지키고, 다음 태스크를 고를 때마다 그 락을 잡고
//!   목록 전체를 돌았어요. CPU 4개가 타이머마다, 태스크를 바꿀 때마다 같은 락을 두고 다퉜어요.
//!   이제 CPU마다 **실행 대기열**(바로 돌 수 있는 태스크의 줄)과 그 줄의 락이 따로 있어요.
//!     - 다음 태스크 고르기, 타이머 틱, 시간 조각 세기는 자기 CPU의 줄 락만 잡아요.
//!     - 깨우기는 깨울 태스크를 어느 CPU 줄에 세울지 골라요(전에 돌던 CPU가 놀고 있으면 거기, 아니면 놀고 있는
//!       다른 CPU, 모두 바쁘면 줄이 짧은 쪽). 놀던 CPU에 세웠으면 IPI로 깨워요.
//!     - 할 일이 없는 CPU는 다른 CPU의 줄 끝에서 태스크를 하나 훔쳐 와요(work stealing). 한 CPU에 줄이 길게
//!       쌓이면 바쁜 CPU도 시간 조각이 끝날 때 하나 데려와요(부하 나누기).
//!   태스크마다 `on_rq`(실행할 수 있음)와 `on_cpu`(어느 CPU의 스택 위에 있음), `cpu`(그 CPU)가 있어요.
//!   규칙은 docs/LOCKING.md의 "실행 대기열" 절에 있어요.
//!
//! 태스크 0번은 커널 자신(부팅 흐름)이에요. 사용자 셸을 띄우고, 셸이 끝나면 새로 띄워요.
//! 태스크 1번 idle은 CPU 0이 할 일이 없을 때만 실행돼요(다른 CPU는 각자 idle 태스크가 있어요).
//!
//! 규칙: 전환은 언제나 인터럽트가 꺼진 상태에서 해요.

use crate::interrupts::without_interrupts;
use crate::lock::IrqLock;
use crate::task::{switch_context, Entry, State, Task, UserInfo};
use crate::{gdt, memory, serial_println, console};
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering};
use crate::syscall::SysError;
use crate::smp::{cpu_id, MAX_CPUS};

/// 타이머가 몇 번 울릴 때마다 다음 태스크로 넘길지. 100 Hz라서 2면 20 ms예요.
pub const TIME_SLICE_TICKS: u64 = 2;

/// (13단계) 끝내 달라고 한 지 이만큼(틱) 지나도 잠들어 있는 스레드는 스케줄러가 대신 끝내요.
const STUCK_TICKS: u64 = 100;

const PANELS: usize = console::PANEL_COUNT;
/// 좀비를 최대 몇 개까지 기억할지. 넘치면 가장 오래된 것부터 잊어요(부모가 안 가져가는 경우 대비).
/// (46단계) 부모 하나가 안 거두고 둘 수 있는 좀비 수. 넘으면 그 부모의 가장 오래된 것부터 지워요. 한도가 부모마다라서,
/// VM 안의 프로그램이 좀비를 잔뜩 만들어도 호스트 명령(부모가 커널 태스크 hostctl)의 종료 코드는 남아요.
const KEEP_UNWAITED: usize = 4096;
/// (53단계) 가져갈 부모가 없는 것(고아가 끝난 기록)은 이만큼만
const KEEP_ORPHANS: usize = 16;
/// (53단계) 끝난 태스크를 한 번에 이만큼만 치워요. 큰 프로그램 수백 개가 한꺼번에 끝나면, 그 주소 공간을 모두 돌려받는
/// 몇 초 동안 다른 태스크(호스트의 명령까지)가 기다려야 했어요.
const REAP_BATCH: usize = 2;

/// 종료 코드 약속: 0은 정상, 음수는 커널이 끝낸 경우예요. (12단계) 시그널로 끝나면 -시그널 번호예요.
#[allow(dead_code)]
pub const EXIT_KILLED: i64 = -9; // kill 명령
pub const EXIT_FAULT: i64 = -11; // 잘못된 메모리 접근이나 금지된 명령
#[allow(dead_code)]
pub const EXIT_INTERRUPTED: i64 = -2; // Ctrl+C
#[allow(dead_code)]
pub const EXIT_TERMINATED: i64 = -15; // (8단계) kill -15 (SIGTERM)
#[allow(dead_code)]
pub const EXIT_BROKEN_PIPE: i64 = -13; // (8단계) 읽는 쪽이 없는 파이프에 썼어요 (SIGPIPE)

/// (8단계) 시그널 번호. 유닉스와 같은 번호를 써요.
pub const SIGINT: u64 = 2;
pub const SIGKILL: u64 = 9;
#[allow(dead_code)]
pub const SIGTERM: u64 = 15;
pub const SIGPIPE: u64 = 13;
pub const SIGALRM: u64 = 14;
pub const SIGCHLD: u64 = 17;
/// sigaction의 sa_flags 중 하나: 자식이 끝나도 좀비를 남기지 말아요
pub const SA_NOCLDWAIT: u64 = 2;

/// (8단계) 끝났지만 부모가 아직 종료 코드를 가져가지 않은 프로세스 = 좀비.
/// 메모리와 커널 스택은 이미 돌려받았고, 이 작은 기록만 남아요.
pub struct Zombie {
    pub pid: u64,
    pub parent: u64,
    pub code: i64,
    pub name: String,
    /// (48단계) clone이 SIGCHLD가 아닌 끝 시그널로 만든 자식(wait에 __WCLONE이나 __WALL을 줘야 보여요)
    pub cloned: bool,
    /// (46단계) 거두기 전까지는 그룹과 세션의 식구, 그리고 그 사용자의 프로세스 수(RLIMIT_NPROC)에 들어요.
    pub pgid: u64,
    pub sid: u64,
    pub uid: u32,
}

/// (8단계) 앞쪽(foreground) 프로세스 그룹. 키보드 입력과 Ctrl+C는 이 그룹 몫이에요.
/// 0이면 아직 아무도 정하지 않은 것: 누구나 키보드를 읽을 수 있어요(7단계까지와 같아요).
static FOREGROUND: AtomicU64 = AtomicU64::new(0);

pub fn foreground() -> u64 {
    FOREGROUND.load(Ordering::Relaxed)
}

pub fn set_foreground(pgid: u64) {
    FOREGROUND.store(pgid, Ordering::Relaxed);
}

/// 태스크 목록과 프로세스 장부(스케줄러 락이 지켜요).
/// (16단계) 태스크는 Box에 담아 둬요. 목록(Vec)이 늘어나 자리를 옮겨도 태스크 자체의 주소는 그대로라서,
/// 실행 대기열이 그 주소(TaskRef)를 들고 있을 수 있어요.
struct Scheduler {
    /// (48단계) 추적자(ptrace)가 아직 안 가져간 "끝났다"는 기록
    trace_exits: Vec<tracing::TraceExit>,
    tasks: Vec<Box<Task>>,
    next_id: u64,
    /// 좀비들. wait가 가져가면 지워요.
    exited: Vec<Zombie>,
}

/// (15단계) 스케줄러 락: 태스크 목록, 잠든 이유(state), 시그널, 좀비를 지켜요.
/// (16단계) 이제 태스크를 바꿀 때나 타이머 틱에는 잡지 않아요(그건 CPU별 실행 대기열 락이 해요).
/// 잠들기와 깨우기는 계속 이 락 안에서 해요: 그래야 "잠든 이유를 보고 깨우기"가 한 줄로 이어져요.
pub static SCHED_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("scheduler", crate::lock::rank::SCHED);
static SCHED: IrqLock<Option<Scheduler>> = IrqLock::named(&SCHED_CLASS, None);
/// (15단계) 치울(Finished) 태스크가 있을지도 몰라요. 없으면 schedule()이 락을 한 번 덜 잡아요.
static MAYBE_DEAD: AtomicBool = AtomicBool::new(false);
/// (48단계) 목록에서 뺀 태스크의 메모리를 돌려주는 중인 CPU 수(reap이 올리고 cleanup이 내려요)
static FREEING: AtomicUsize = AtomicUsize::new(0);
/// (15단계) 잠든 태스크를 깨울 때 놀고 있는 CPU를 IPI로 깨워 바로 데려가게 할지(`lockstat kick on|off`).
/// (16단계) 끄면 깨운 태스크를 언제나 전에 돌던 CPU 줄에 세우고 IPI는 보내지 않아요(실험용).
pub static WAKE_KICK: AtomicBool = AtomicBool::new(true);
pub static WAKE_KICKS: AtomicU64 = AtomicU64::new(0);

pub static SWITCHES: AtomicU64 = AtomicU64::new(0);
pub static TASK_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static REAPED: AtomicU64 = AtomicU64::new(0);

pub const KERNEL: u64 = 0;
pub const IDLE: u64 = 1;
const NONE: u64 = u64::MAX;

/// (48단계) ptrace: 멈추기, 다시 움직이기, 추적자에게 알리기
#[path = "sched_trace.rs"]
pub mod tracing;

impl Scheduler {
    /// 지금 이 CPU에서 도는 태스크
    fn cur(&self) -> u64 {
        CURRENT[cpu_id()].load(Ordering::Relaxed)
    }
}

// ---- (16단계) CPU별 실행 대기열 -------------------------------------------------------

/// 태스크를 가리키는 주소. 실행 대기열과 "지금 태스크" 칸에 들어가요.
/// 목록에서 빠지는(reap) 태스크는 on_rq와 on_cpu가 모두 꺼진 태스크뿐이라, 대기열에 있는 주소는 언제나 살아 있어요.
#[derive(Clone, Copy, PartialEq, Eq)]
struct TaskRef(*mut Task);
unsafe impl Send for TaskRef {}

impl TaskRef {
    const NULL: TaskRef = TaskRef(core::ptr::null_mut());

    fn of(t: &Task) -> TaskRef {
        TaskRef(t as *const Task as *mut Task)
    }

    fn is_null(self) -> bool {
        self.0.is_null()
    }

    /// 이 태스크의 "전환용 칸"(rsp, fpu, 파일 표 등)은 지금 이 태스크를 가진 실행 대기열이나 CPU 몫이에요.
    #[allow(clippy::mut_from_ref)]
    unsafe fn get<'a>(self) -> &'a mut Task {
        unsafe { &mut *self.0 }
    }
}

/// CPU 하나의 실행 대기열.
struct RunQueue {
    /// 바로 돌 수 있는데 차례를 기다리는 태스크들(지금 도는 태스크는 빼고). 앞에서 꺼내고 뒤에 세워요.
    queue: VecDeque<TaskRef>,
    /// 지금 이 CPU에서 도는 태스크
    curr: TaskRef,
    /// 이 CPU의 idle 태스크(줄에 서지 않아요)
    idle: TaskRef,
    /// 지금 태스크가 이번 차례에 쓴 틱 수
    slice_used: u64,
}

impl RunQueue {
    const fn new() -> RunQueue {
        RunQueue { queue: VecDeque::new(), curr: TaskRef::NULL, idle: TaskRef::NULL, slice_used: 0 }
    }
}

pub static RQ_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("runqueue", crate::lock::rank::RUNQUEUE);
static RQ: [IrqLock<RunQueue>; MAX_CPUS] = [const { IrqLock::named(&RQ_CLASS, RunQueue::new()) }; MAX_CPUS];

/// 락 없이 볼 수 있는 CPU별 값들(조금 늦게 보일 수 있어요. 결정을 돕는 데만 쓰고, 고칠 때는 락 안에서 다시 봐요).
static CURRENT: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(NONE) }; MAX_CPUS];
static CUR_PTR: [AtomicPtr<Task>; MAX_CPUS] = [const { AtomicPtr::new(core::ptr::null_mut()) }; MAX_CPUS];
/// 줄에 서 있는 태스크 수
static QLEN: [AtomicUsize; MAX_CPUS] = [const { AtomicUsize::new(0) }; MAX_CPUS];
/// 지금 idle 태스크가 돌고 있나요(놀고 있나요)?
static IDLE_NOW: [AtomicBool; MAX_CPUS] = [const { AtomicBool::new(false) }; MAX_CPUS];
/// (18단계) 이 CPU가 지금 받기 인터럽트 안에서 패킷을 처리하는 중인가요? 그때 깨운 태스크는 "깨운 쪽 CPU가
/// 곧 잠드니 여기 두자"(PLACE 1)가 맞지 않아요: 인터럽트에 끼어든 태스크는 잠들지 않거든요.
pub static IN_NET_IRQ: [AtomicBool; MAX_CPUS] = [const { AtomicBool::new(false) }; MAX_CPUS];
/// 태스크를 바꾸는 중: 방금 비켜 준 태스크. 건너간 쪽(finish_switch)이 그 태스크의 on_cpu를 꺼요.
static SWITCH_PREV: [AtomicPtr<Task>; MAX_CPUS] = [const { AtomicPtr::new(core::ptr::null_mut()) }; MAX_CPUS];
/// 켜진 CPU 칸 수(가장 큰 CPU 번호 + 1)
static CPU_SLOTS: AtomicUsize = AtomicUsize::new(1);

/// (16단계) 스케줄러 통계(lockstat이 보여 줘요)
pub struct SchedStats {
    /// 다른 CPU 줄에서 훔쳐 온 횟수(놀던 CPU가)
    pub steals: AtomicU64,
    /// 바쁜 CPU가 줄이 긴 CPU에서 하나 데려온 횟수
    pub pulls: AtomicU64,
    /// 깨울 때 전에 돌던 CPU 줄에 세운 횟수
    pub wake_same: AtomicU64,
    /// 깨울 때 다른 CPU 줄로 옮긴 횟수
    pub wake_moved: AtomicU64,
    /// 잠들러 가던 중에 깨워서, 그 CPU가 그대로 계속 돌린 횟수
    pub wake_running: AtomicU64,
    /// CPU마다 태스크를 바꾼 횟수
    pub switches: [AtomicU64; MAX_CPUS],
    /// CPU마다 놀던(idle) 틱 수
    pub idle_ticks: [AtomicU64; MAX_CPUS],
}

pub static STATS: SchedStats = SchedStats {
    steals: AtomicU64::new(0),
    pulls: AtomicU64::new(0),
    wake_same: AtomicU64::new(0),
    wake_moved: AtomicU64::new(0),
    wake_running: AtomicU64::new(0),
    switches: [const { AtomicU64::new(0) }; MAX_CPUS],
    idle_ticks: [const { AtomicU64::new(0) }; MAX_CPUS],
};

pub fn reset_stats() {
    for a in [&STATS.steals, &STATS.pulls, &STATS.wake_same, &STATS.wake_moved, &STATS.wake_running, &WAKE_KICKS] {
        a.store(0, Ordering::Relaxed);
    }
    for c in 0..MAX_CPUS {
        STATS.switches[c].store(0, Ordering::Relaxed);
        STATS.idle_ticks[c].store(0, Ordering::Relaxed);
    }
}

/// lockstat용 한 줄 요약
pub fn stats_text(out: &mut String) {
    use core::fmt::Write;

    let n = cpu_slots();
    let _ = write!(out, "sched: steals {}, pulls {}, wakes same-cpu {} moved {} still-running {}, kicks {}\n",
        STATS.steals.load(Ordering::Relaxed), STATS.pulls.load(Ordering::Relaxed),
        STATS.wake_same.load(Ordering::Relaxed), STATS.wake_moved.load(Ordering::Relaxed),
        STATS.wake_running.load(Ordering::Relaxed), WAKE_KICKS.load(Ordering::Relaxed));
    let _ = write!(out, "CPU   SWITCHES  IDLE-TICKS  QUEUED  RUNNING\n");
    for c in 0..n {
        if !crate::smp::is_online(c) {
            continue;
        }
        let cur = CURRENT[c].load(Ordering::Relaxed);
        let _ = write!(out, "{:<3} {:>10}  {:>10}  {:>6}  #{}{}\n", c,
            STATS.switches[c].load(Ordering::Relaxed), STATS.idle_ticks[c].load(Ordering::Relaxed),
            QLEN[c].load(Ordering::Relaxed), cur, if IDLE_NOW[c].load(Ordering::Relaxed) { " (idle)" } else { "" });
    }
}

fn cpu_slots() -> usize {
    CPU_SLOTS.load(Ordering::Relaxed)
}

/// 이 태스크가 지금 어느 CPU 위에서 돌고 있는지
fn running_on(id: u64) -> Option<usize> {
    (0..cpu_slots()).find(|&c| CURRENT[c].load(Ordering::Relaxed) == id)
}

/// (14단계) 태스크가 다른 CPU에서 돌고 있으면 그 CPU에게 스케줄러를 돌려 보라고 알려요.
/// (시그널을 받았거나 끝났을 때 다음 타이머까지 기다리지 않게요.)
fn nudge(id: u64) {
    if let Some(cpu) = running_on(id) {
        crate::smp::resched(cpu);
    }
}

/// 놀고 있고 줄도 비어 있는 CPU인가요?
fn cpu_free(c: usize) -> bool {
    IDLE_NOW[c].load(Ordering::Relaxed) && QLEN[c].load(Ordering::Relaxed) == 0 && crate::smp::is_online(c)
}

/// (16단계) 깨운(또는 새로 만든) 태스크를 어느 CPU 줄에 세울까요?
///   1. 지금 CPU가 놀고 있으면(인터럽트 처리 중) 여기: IPI가 필요 없어요.
///   2. 전에 돌던 CPU가 놀고 있으면 거기: 그 CPU 캐시에 이 태스크의 데이터가 남아 있어요.
///   3. 놀고 있는 다른 CPU가 있으면 거기.
///   4. 모두 바쁘면 전에 돌던 CPU와 지금 CPU 중 줄이 짧은 쪽.
fn select_cpu(prev: usize, me: usize) -> usize {
    let n = cpu_slots();
    if n <= 1 {
        return 0;
    }
    if !WAKE_KICK.load(Ordering::Relaxed) {
        return prev;
    }
    let mode = PLACE.load(Ordering::Relaxed);
    if mode == 1 && !IDLE_NOW[me].load(Ordering::Relaxed) && QLEN[me].load(Ordering::Relaxed) == 0 && !IN_NET_IRQ[me].load(Ordering::Relaxed) {
        return me;
    }
    if mode == 2 {
        if prev != 0 && cpu_free(prev) {
            return prev;
        }
        for c in 1..n {
            if cpu_free(c) {
                return c;
            }
        }
    }
    if cpu_free(me) {
        return me;
    }
    if cpu_free(prev) {
        return prev;
    }
    for off in 1..n {
        let c = (me + off) % n;
        if cpu_free(c) {
            return c;
        }
    }
    if QLEN[me].load(Ordering::Relaxed) < QLEN[prev].load(Ordering::Relaxed) { me } else { prev }
}

/// (16단계) 깨운 태스크를 둘 CPU를 고르는 방법(`lockstat place N`, 실험용). 0: 기본, 1: 깨운 CPU 줄이 비었으면
/// 거기(IPI 없이), 2: 놀고 있는 CPU 중 CPU 0(인터럽트 담당)은 마지막에.
pub static PLACE: AtomicUsize = AtomicUsize::new(1);

fn push(rq: &mut RunQueue, cpu: usize, t: TaskRef) {
    rq.queue.push_back(t);
    QLEN[cpu].store(rq.queue.len(), Ordering::Relaxed);
}

fn push_front(rq: &mut RunQueue, cpu: usize, t: TaskRef) {
    rq.queue.push_front(t);
    QLEN[cpu].store(rq.queue.len(), Ordering::Relaxed);
}

/// (16단계) 깨우기: 잠든 이유를 지운 태스크를 실행할 수 있게 해요(스케줄러 락을 쥔 채로 불러요).
fn wake(t: &mut Task) {
    t.state = State::Ready;
    activate(t);
}

/// 태스크를 어느 CPU의 실행 대기열에 세워요(스케줄러 락을 쥔 채로).
fn activate(t: &mut Task) {
    let me = cpu_id();
    loop {
        let c = t.cpu.load(Ordering::Relaxed);
        let mut rq = RQ[c].lock();
        if t.cpu.load(Ordering::Relaxed) != c {
            continue; // 그새 다른 CPU가 데려갔어요(줄에 서 있던 태스크라 이미 실행할 수 있는 상태예요).
        }
        if t.on_rq {
            return;
        }
        t.on_rq = true;
        // 잠들러 가던 중이라 아직 그 CPU 위에 있어요. 그 CPU가 schedule()에서 on_rq를 보고 그대로 계속 돌려요.
        // (그 CPU는 이 줄 락을 쥐고 태스크를 바꾸고, 다 바꾼 뒤에야 on_cpu를 끄고 락을 풀어요. 그래서 여기서
        // on_cpu가 켜져 있으면 그 CPU는 아직 결정을 내리기 전이에요.)
        if t.on_cpu.load(Ordering::Acquire) {
            STATS.wake_running.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let target = select_cpu(c, me);
        let me_ref = TaskRef::of(t);
        // (53단계) 호스트 명령을 돌보는 태스크는 줄 맨 앞에 서요.
        let push = if t.urgent { push_front } else { push };
        if target == c {
            push(&mut rq, c, me_ref);
            STATS.wake_same.fetch_add(1, Ordering::Relaxed);
        } else {
            // 줄에도 없고 어느 CPU 위에도 없는 태스크라 아무도 건드리지 않아요(다른 깨우기는 스케줄러 락이 막아요).
            drop(rq);
            t.cpu.store(target, Ordering::Relaxed);
            let mut rq2 = RQ[target].lock();
            push(&mut rq2, target, me_ref);
            STATS.wake_moved.fetch_add(1, Ordering::Relaxed);
        }
        if target != me && IDLE_NOW[target].load(Ordering::Relaxed) {
            WAKE_KICKS.fetch_add(1, Ordering::Relaxed);
            crate::smp::resched(target);
        }
        return;
    }
}

/// (16단계) 태스크를 실행할 수 없게 해요(끝났을 때). 줄에 서 있으면 빼고, 어느 CPU 위에서 돌고 있으면
/// 그 CPU가 곧 비키도록 IPI를 보내요(그 CPU의 schedule()이 on_rq가 꺼진 걸 보고 다른 태스크로 넘어가요).
fn deactivate(t: &mut Task) {
    loop {
        let c = t.cpu.load(Ordering::Relaxed);
        let mut rq = RQ[c].lock();
        if t.cpu.load(Ordering::Relaxed) != c {
            continue;
        }
        if !t.on_rq {
            return;
        }
        t.on_rq = false;
        if t.on_cpu.load(Ordering::Acquire) {
            if c != cpu_id() {
                crate::smp::resched(c);
            }
        } else {
            let me_ref = TaskRef::of(t);
            rq.queue.retain(|&x| x != me_ref);
            QLEN[c].store(rq.queue.len(), Ordering::Relaxed);
        }
        return;
    }
}

/// 지금 태스크가 잠들어요: 잠든 이유를 적고 실행할 수 없게 해요(스케줄러 락을 쥔 채로). 그다음 schedule()을 불러요.
fn sleep_current(t: &mut Task, state: State) {
    t.state = state;
    if let Some(until) = state_deadline(state) {
        note_deadline(until);
    }
    let _rq = RQ[cpu_id()].lock();
    t.on_rq = false;
}

/// 새 태스크(스케줄러 락을 쥔 채로): 놀고 있는 CPU가 있으면 그 줄에, 아니면 지금 CPU 줄에 세워요.
fn enqueue_new(t: &mut Task) {
    let me = cpu_id();
    t.cpu.store(me, Ordering::Relaxed);
    activate(t);
}

/// 다른 CPU의 줄에 min_len개 이상 서 있나요? (훔쳐 올 거리가 있나요?)
fn others_have(me: usize, min_len: usize) -> bool {
    let n = cpu_slots();
    (0..n).any(|c| c != me && QLEN[c].load(Ordering::Relaxed) >= min_len)
}

/// (16단계) 일 훔치기: 줄이 가장 긴 CPU(min_len개 이상)에서 줄 끝의 태스크를 하나 데려와요.
/// 이미 자기 줄 락을 쥐고 있으니, 상대 줄 락은 기다리지 않고 try_lock만 해요(서로 기다리다 멈추지 않게).
fn steal(me: usize, min_len: usize) -> Option<TaskRef> {
    let n = cpu_slots();
    if n <= 1 {
        return None;
    }
    let mut best = None;
    let mut best_len = min_len.saturating_sub(1);
    for off in 1..n {
        let c = (me + off) % n;
        let l = QLEN[c].load(Ordering::Relaxed);
        if l > best_len {
            best = Some(c);
            best_len = l;
        }
    }
    let c = best?;
    let mut v = RQ[c].try_lock()?;
    if v.queue.len() < min_len {
        return None;
    }
    for i in (0..v.queue.len()).rev() {
        let t = v.queue[i];
        // 줄에 선 태스크는 원래 어느 CPU 위에도 없어요. 혹시 모르니 한 번 더 봐요.
        if unsafe { t.get() }.on_cpu.load(Ordering::Acquire) {
            continue;
        }
        v.queue.remove(i);
        QLEN[c].store(v.queue.len(), Ordering::Relaxed);
        unsafe { t.get() }.cpu.store(me, Ordering::Relaxed);
        return Some(t);
    }
    None
}

/// 지금 흐름(kernel_main)을 태스크 0번으로 등록하고 idle 태스크(1번)를 만들어요.
pub fn init() {
    let mut tasks: Vec<Box<Task>> = Vec::new();
    let kernel = Box::new(Task::from_boot(KERNEL, "kernel"));
    let idle = Box::new(Task::new_kernel(IDLE, "idle", KERNEL, idle_task, 0).expect("no kernel stack for idle"));
    let (k, i) = (TaskRef::of(&kernel), TaskRef::of(&idle));
    kernel.on_cpu.store(true, Ordering::Relaxed);
    tasks.push(kernel);
    tasks.push(idle);
    unsafe { k.get() }.on_rq = true;
    {
        let mut rq = RQ[0].lock();
        rq.curr = k;
        rq.idle = i;
    }
    CURRENT[0].store(KERNEL, Ordering::Relaxed);
    CUR_PTR[0].store(k.0, Ordering::Relaxed);
    *SCHED.lock() = Some(Scheduler { tasks, next_id: 2, exited: Vec::new(), trace_exits: Vec::new() });
    TASK_COUNT.store(2, Ordering::Relaxed);
}

fn idle_task(_: usize) {
    idle_loop()
}

/// (14단계) 할 일이 없는 CPU가 도는 곳. 큰 커널 잠금을 내놓고 인터럽트가 올 때까지 쉬어요.
/// 인터럽트(타이머, 다른 CPU의 IPI)가 오면 처리 함수가 스케줄러를 돌려요.
pub fn idle_loop() -> ! {
    loop {
        crate::smp::bkl_release_all();
        unsafe { core::arch::asm!("sti", "hlt", options(nomem, nostack)) };
    }
}

/// (14단계) 새로 켜진 CPU(AP)를 스케줄러에 넣어요. 지금 돌고 있는 흐름이 그 CPU의 idle 태스크가 돼요.
pub fn add_idle_cpu(cpu: usize) {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let id = s.next_id;
    s.next_id += 1;
    let mut name = String::from("idle");
    let _ = core::fmt::Write::write_fmt(&mut name, format_args!("{}", cpu));
    let t = Box::new(Task::from_boot(id, &name));
    t.on_cpu.store(true, Ordering::Relaxed);
    t.cpu.store(cpu, Ordering::Relaxed);
    let r = TaskRef::of(&t);
    s.tasks.push(t);
    {
        let mut rq = RQ[cpu].lock();
        rq.curr = r;
        rq.idle = r;
    }
    CURRENT[cpu].store(id, Ordering::Relaxed);
    CUR_PTR[cpu].store(r.0, Ordering::Relaxed);
    IDLE_NOW[cpu].store(true, Ordering::Relaxed);
    CPU_SLOTS.fetch_max(cpu + 1, Ordering::Relaxed);
    TASK_COUNT.store(s.tasks.len(), Ordering::Relaxed);
}

/// (14단계) "놀고 있는 CPU가 데려가면 좋을 태스크가 생겼다"는 표시. 시간 조각이 끝나 줄 뒤로 밀려난 태스크가
/// 있을 때 켜요. 락을 모두 푼 뒤(kick_if_marked, 큰 커널 잠금을 풀 때) 놀고 있는 CPU를 IPI로 깨워 훔쳐 가게 해요.
static KICK: AtomicBool = AtomicBool::new(false);

#[inline]
pub fn mark_kick() {
    KICK.store(true, Ordering::Relaxed);
}

pub fn take_kick() -> bool {
    KICK.load(Ordering::Relaxed) && KICK.swap(false, Ordering::Relaxed)
}

/// 줄에 기다리는 태스크가 있는데 놀고 있는 CPU가 있으면, 기다리는 태스크 수만큼 놀던 CPU를 깨워요.
/// (16단계) 락 없이 CPU별 숫자만 보고 정해요. 깨어난 CPU가 schedule()에서 훔쳐 가요.
pub fn kick_idle_cpus() {
    let n = cpu_slots();
    let me = cpu_id();
    let mut waiting: usize = (0..n).map(|c| QLEN[c].load(Ordering::Relaxed)).sum();
    if waiting == 0 {
        return;
    }
    for c in 0..n {
        if waiting == 0 {
            break;
        }
        if c != me && cpu_free(c) {
            WAKE_KICKS.fetch_add(1, Ordering::Relaxed);
            crate::smp::resched(c);
            waiting -= 1;
        }
    }
}

/// (14단계) 다른 CPU가 보낸 "스케줄러를 돌려 봐" IPI.
/// (16단계) 놀고 있었거나(줄에 일이 생겼거나 훔칠 거리가 있어요), 지금 태스크가 끝났으면 바꿔요.
/// 지금 태스크가 시그널을 받았거나 끝내 달라는 부탁을 받은 경우는 바꿀 필요 없이, 인터럽트에서 돌아가는 길에
/// signal::deliver가 처리해요(IPI는 사용자 모드에서 커널로 들어오게 하는 게 목적이에요).
pub fn on_resched() {
    let cpu = cpu_id();
    let need = {
        let rq = RQ[cpu].lock();
        let c = rq.curr;
        !c.is_null() && (c == rq.idle || !unsafe { c.get() }.on_rq || (rq.slice_used >= TIME_SLICE_TICKS && !rq.queue.is_empty()))
    };
    if need {
        schedule();
    }
}

/// (16단계) 이 CPU의 지금 태스크 시간 세기: 자기 줄 락만 잡아요. 바꿔야 하면 schedule()을 불러요.
fn tick_current(cpu: usize) {
    let switch = {
        let mut rq = RQ[cpu].lock();
        let c = rq.curr;
        if c.is_null() {
            return;
        }
        let t = unsafe { c.get() };
        let ticks = t.cpu_ticks.fetch_add(1, Ordering::Relaxed) + 1;
        // (33단계) RLIMIT_CPU가 있는 태스크면 1초마다 timed_events가 한도를 보게 해요.
        if ticks % crate::pic::TIMER_HZ as u64 == 0 && t.rlimits[crate::rlimit::CPU].cur != crate::rlimit::INFINITY {
            CPU_CHECK.store(true, Ordering::Relaxed);
        }
        rq.slice_used += 1;
        if c == rq.idle {
            STATS.idle_ticks[cpu].fetch_add(1, Ordering::Relaxed);
            !rq.queue.is_empty() || others_have(cpu, 1) || MAYBE_DEAD.load(Ordering::Relaxed)
        } else if !t.on_rq {
            true
        } else if rq.slice_used >= TIME_SLICE_TICKS {
            // 시간 조각을 다 썼어요. 내 줄에 기다리는 태스크가 있거나, 다른 CPU 줄이 길면(2개 이상) 바꿔요.
            !rq.queue.is_empty() || others_have(cpu, 2)
        } else {
            false
        }
    };
    if switch {
        schedule();
    }
}

/// (14단계) AP의 타이머 틱: 이 CPU에서 도는 태스크의 시간 조각만 세요.
pub fn on_cpu_tick() {
    crate::nic::doorbell();
    tick_current(cpu_id());
}

/// 커널 태스크를 새로 띄워요.
pub fn spawn_kernel(name: &str, entry: Entry, arg: usize) -> Option<u64> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut()?;
    let id = s.next_id;
    let task = Box::new(Task::new_kernel(id, name, s.cur(), entry, arg)?);
    s.next_id += 1;
    s.tasks.push(task);
    enqueue_new(s.tasks.last_mut().unwrap());
    TASK_COUNT.store(s.tasks.len(), Ordering::Relaxed);
    Some(id)
}

/// 사용자 프로세스를 목록에 넣어요. 주소 공간은 process.rs가 이미 만들어 왔어요.
/// 커널 스택이 모자라 실패하면 None (주소 공간 정리는 부른 쪽이 해요).
/// (46단계) setup은 새 태스크가 돌기 전에 스케줄러 락 안에서 불려요: 자격, seccomp, 열린 파일, 세션 같은 것은 첫 명령보다
/// 먼저 정해져야 해요. setup이 바꿔 낀 옛것은 돌려주면 락을 놓은 뒤에 버려요(파일이나 이름 공간을 버릴 때 다른 락을 잡을 수 있어요).
pub fn add_user<R>(name: &str, user: UserInfo, setup: impl FnOnce(&mut Task) -> R) -> Option<u64> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let id = s.next_id;
    let me = s.cur();
    if me_mut(s).is_user() && !crate::kstack::has_room(true) {
        return None;
    }
    // (13단계) 부모는 "프로세스"(스레드 그룹) 번호예요. 스레드가 띄워도 부모는 그 프로세스예요.
    let parent = s.tasks.iter().find(|t| t.id == me).map_or(me, |t| t.tgid);
    // 새 프로세스는 부모의 지금 디렉터리를 물려받아요.
    let cwd = s.tasks.iter().find(|t| t.id == me).map_or_else(|| String::from("/"), |t| t.cwd.clone());
    let mut task = Box::new(Task::new_user(id, name, parent, cwd, user)?);
    // (8단계) 커널이 띄운 프로세스(셸)는 자기만의 그룹, 프로세스가 띄운 것은 부모의 그룹에 들어가요.
    (task.pgid, task.sid) = (id, id);
    let mut old_files = None;
    if let Some(p) = s.tasks.iter().find(|t| t.id == me && t.is_user()) {
        task.pgid = p.pgid;
        // (46단계) 세션과 자원 한도도 fork처럼 물려받아요.
        task.sid = p.sid;
        task.ctty = p.ctty.clone();
        // 표준 입출력도 만든 쪽의 것이에요: 콘솔을 쓰지 않던 사용자에게 콘솔을 열어 주지 않아요.
        let std = {
            let f = p.files.lock();
            f.fds.iter().take(3).enumerate().map(|(i, fd)| fd.clone().filter(|_| !f.cloexec(i))).collect()
        };
        old_files = Some(core::mem::replace(&mut task.files, crate::task::new_files(std)));
        task.rlimits = p.rlimits;
        task.nice = p.nice;
        task.oom_score_adj = p.oom_score_adj;
    }
    let old = setup(&mut task);
    s.next_id += 1;
    s.tasks.push(task);
    enqueue_new(s.tasks.last_mut().unwrap());
    TASK_COUNT.store(s.tasks.len(), Ordering::Relaxed);
    drop(guard);
    drop((old, old_files));
    Some(id)
}

/// (8단계) fork: 지금 태스크를 보고 자식 태스크를 만들어 목록에 넣어요. make는 (새 번호, 부모)를 받아
/// 자식 태스크를 만들어 와요. 커널 스택이 모자라면 None을 돌려주면 돼요.
pub fn add_child(make: impl FnOnce(u64, &Task) -> Option<Task>) -> Option<u64> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let id = s.next_id;
    let cur = s.cur();
    // (53단계) 몇 칸은 호스트 명령 몫으로 남겨요.
    if !crate::kstack::has_room(true) {
        return None;
    }
    let parent = s.tasks.iter().find(|t| t.id == cur)?;
    // (48단계) 큰 커널 잠금을 기다리는 사이에 SIGKILL(또는 exit_group, 다른 스레드의 exec)이 왔으면 새로 만들지 않아요.
    // 새 스레드는 exiting을 물려받지 않아서, 만들면 아무도 끝내지 않는 스레드가 남고 부모의 waitpid가 영영 안 돌아와요.
    if parent.exiting.is_some() || parent.state == State::Finished {
        return None;
    }
    let task = Box::new(make(id, parent)?);
    // 부모의 숫자를 물려받으면 안 되는 칸은 새로 정해요.
    task.on_cpu.store(false, Ordering::Relaxed);
    task.cpu_ticks.store(0, Ordering::Relaxed);
    s.next_id += 1;
    s.tasks.push(task);
    let t = s.tasks.last_mut().unwrap();
    t.on_rq = false;
    enqueue_new(t);
    TASK_COUNT.store(s.tasks.len(), Ordering::Relaxed);
    Some(id)
}

/// 지금 태스크 번호. (16단계) 스케줄러 락 없이 CPU별 칸에서 읽어요.
pub fn current_id() -> u64 {
    without_interrupts(|| CURRENT[cpu_id()].load(Ordering::Relaxed))
}

/// 지금 태스크를 락 없이 잠깐 봐요. 그 태스크 자신만 바꾸는 칸(tgid, 주소 공간 장부 Arc)만 읽어야 해요.
fn with_current_unlocked<R>(f: impl FnOnce(&Task) -> R) -> R {
    without_interrupts(|| {
        let p = CUR_PTR[cpu_id()].load(Ordering::Relaxed);
        f(unsafe { &*p })
    })
}

/// (38단계) 지금 프로세스의 정책(정책은 그 프로세스 자신만 붙여요. fork·spawn은 돌기 전에 적어요)
pub fn current_policy() -> Option<alloc::sync::Arc<crate::policy::Layers>> {
    with_current_unlocked(|t| t.cred.policy.clone())
}

/// (50단계) 지금 프로세스의 되돌리기 손잡이
pub fn current_undo() -> Option<alloc::sync::Arc<crate::undo::Handle>> {
    with_current_unlocked(|t| t.cred.undo.clone())
}

pub fn current_has_policy() -> bool {
    with_current_unlocked(|t| t.cred.policy.is_some())
}

/// (53단계) 지금 프로세스가 속한 호스트 명령의 번호(0이면 아니에요)
pub fn current_job() -> u64 {
    with_current_unlocked(|t| t.cred.job)
}

/// (53단계) 지금 프로세스의 부모가 커널 태스크인가요(고아이거나, 호스트가 시킨 명령의 첫 프로세스)?
pub fn parent_is_kernel() -> bool {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let parent = me_mut(s).parent;
    !s.tasks.iter().any(|t| t.tgid == parent && t.is_user())
}

/// (53단계) 커널 기록을 한 줄 적었어요: (호스트 명령 번호, 사용자 프로그램인가요). 사용자 프로그램이면 표시해 둬요
/// (시스템 호출에서 돌아갈 때 audit::throttle이 봐요).
pub fn mark_audit_write() -> (u64, bool) {
    with_current_unlocked(|t| {
        if t.is_user() {
            t.audit_wrote.store(true, Ordering::Relaxed);
        }
        (t.cred.job, t.is_user())
    })
}

/// (53단계) 지난번에 물은 뒤로 이 태스크가 커널 기록을 썼나요? 물으면 표시가 지워져요.
pub fn take_audit_write() -> bool {
    with_current_unlocked(|t| t.audit_wrote.swap(false, Ordering::Relaxed))
}

/// (13단계) 지금 태스크의 프로세스 번호(스레드 그룹 번호). getpid가 돌려주는 값이에요.
pub fn current_tgid() -> u64 {
    with_current_unlocked(|t| t.tgid)
}

/// (33단계) 이 번호의 프로세스가 아직 태스크 목록에 있나요? 끝났지만 아직 치우지 않은(메모리를 돌려주기 전) 것도 쳐요.
pub fn tgid_present(tgid: u64) -> bool {
    let guard = SCHED.lock();
    guard.as_ref().unwrap().tasks.iter().any(|t| t.tgid == tgid && t.is_user())
}

/// (34단계) 이 번호의 프로세스가 아직 살아 있나요(끝난 것은 빼요)? SysV 공유 메모리가 붙인 수를 셀 때 봐요.
pub fn tgid_alive(tgid: u64) -> bool {
    let guard = SCHED.lock();
    guard.as_ref().unwrap().tasks.iter().any(|t| t.tgid == tgid && t.is_user() && t.state != crate::task::State::Finished)
}

/// (33단계) 끝났지만 아직 정리(reap)되지 않아 메모리를 쥐고 있는 사용자 태스크가 있나요? OOM이 그 메모리가
/// 돌아오기를 기다릴지 정할 때 봐요.
pub fn unreaped_user() -> bool {
    let guard = SCHED.lock();
    // (48단계) 목록에서는 뺐지만 다른 CPU가 아직 메모리를 돌려주는 중이어도 기다려요.
    FREEING.load(Ordering::SeqCst) != 0 || guard.as_ref().unwrap().tasks.iter().any(|t| t.state == State::Finished && t.user.is_some())
}

/// (33단계) RLIMIT_NPROC: 이 사용자의 살아 있는 프로세스 수. (46단계) 스레드도 커널 스택을 하나씩 쓰니 함께 세고, 안 거둔 좀비도 세요(리눅스와 같아요).
pub fn processes_of(uid: u32) -> usize {
    let guard = SCHED.lock();
    let s = guard.as_ref().unwrap();
    let alive = s.tasks.iter().filter(|t| t.is_user() && t.state != State::Finished && t.cred.uid == uid).count();
    alive + s.exited.iter().filter(|z| z.uid == uid && z.parent != KERNEL).count()
}

/// (13단계) 지금 프로세스의 살아 있는 스레드 모두(자기 자신 포함)에 f를 해요.
/// 프로세스 전체가 함께 가져야 하는 값(시그널 처리 방법, 지금 디렉터리, 프로세스 그룹)을 고칠 때 써요.
pub fn with_group(mut f: impl FnMut(&mut Task)) {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let tgid = s.tasks.iter().find(|t| t.id == s.cur()).map_or(s.cur(), |t| t.tgid);
    for t in s.tasks.iter_mut().filter(|t| t.tgid == tgid && t.state != State::Finished) {
        f(t);
    }
}

/// (13단계) 이 프로세스(tgid)에 살아 있는 스레드가 몇 개인가요?
fn live_members(s: &Scheduler, tgid: u64) -> usize {
    s.tasks.iter().filter(|t| t.tgid == tgid && t.state != State::Finished).count()
}

/// (15단계) 지금 프로세스에 스레드가 여럿인가요? (주소 공간을 함께 쓰는 태스크가 있나요?)
/// (16단계) 리눅스 시스템 호출마다 불러서, 스케줄러 락 없이 봐요(장부 Arc의 개수는 원자적으로 읽혀요).
pub fn current_is_multithreaded() -> bool {
    with_current_unlocked(|t| t.user.as_ref().is_some_and(|u| alloc::sync::Arc::strong_count(&u.mm) > 1))
}

/// (13단계) 지금 프로세스의 스레드 수
pub fn thread_count() -> usize {
    let guard = SCHED.lock();
    let s = guard.as_ref().unwrap();
    let tgid = s.tasks.iter().find(|t| t.id == s.cur()).map_or(s.cur(), |t| t.tgid);
    live_members(s, tgid)
}

/// 지금 실행 중인 태스크를 잠깐 빌려 f를 실행해요(시스템 호출이 파일 표 등을 볼 때 써요).
/// f 안에서 스케줄러 함수를 부르면 같은 락을 또 잡아서 멈춰 버리니 조심해요.
/// (16단계) 목록을 뒤지지 않고 CPU별 "지금 태스크" 칸의 주소로 바로 가요(도는 태스크는 목록에서 빠지지 않아요).
pub fn with_current<R>(f: impl FnOnce(&mut Task) -> R) -> R {
    let guard = SCHED.lock();
    let p = CUR_PTR[cpu_id()].load(Ordering::Relaxed);
    let r = f(unsafe { &mut *p });
    drop(guard);
    r
}

/// (8단계) 모든 태스크에 f를 해요(setpgid가 자식의 그룹을 바꿀 때 써요). f 안에서 다른 스케줄러 함수를 부르면 안 돼요.
pub fn with_each(mut f: impl FnMut(&mut Task)) {
    let mut guard = SCHED.lock();
    let Some(s) = guard.as_mut() else { return }; // (55단계) 부팅 중에 디스크를 붙일 때는 아직 태스크가 없어요.
    for t in s.tasks.iter_mut().filter(|t| t.state != State::Finished) {
        f(t);
    }
}

/// 태스크 전체를 한 번의 락으로 여러 번 훑어야 할 때 써요(끝난 것도 들어 있어요).
pub fn with_tasks<R>(f: impl FnOnce(&[Box<Task>]) -> R) -> R {
    let guard = SCHED.lock();
    f(&guard.as_ref().unwrap().tasks)
}

/// 살아 있는 태스크 중 하나라도 f를 만족하나요? (열린 파일 확인 같은 데 써요)
pub fn any_task(f: impl Fn(&Task) -> bool) -> bool {
    let guard = SCHED.lock();
    guard.as_ref().unwrap().tasks.iter().filter(|t| t.state != State::Finished).any(|t| f(t))
}

/// ps용 태스크 정보(목록을 복사해서 락을 오래 잡지 않아요)
pub struct TaskInfo {
    pub id: u64,
    pub parent: u64,
    pub name: String,
    pub state: State,
    pub cpu_ticks: u64,
    pub is_user: bool,
    pub pages: usize,
    pub l4: u64,
    /// (8단계) 좀비(끝났고 부모가 종료 코드를 가져가길 기다리는 중)
    pub zombie: bool,
    /// (16단계) 돌고 있거나 줄 선 CPU, 잠들었으면 마지막으로 돈 CPU
    pub cpu: usize,
}

/// (19단계) 실행할 수 있는(돌고 있거나 줄 선) 태스크 수(쉬는 태스크 빼고) = /proc/loadavg
pub fn runnable_count() -> usize {
    let guard = SCHED.lock();
    let s = guard.as_ref().unwrap();
    s.tasks
        .iter()
        .filter(|t| matches!(t.state, State::Ready | State::Running) && !(t.name.starts_with("idle") && !t.is_user()))
        .count()
}

/// (19단계) 태스크 수
pub fn task_count() -> usize {
    SCHED.lock().as_ref().unwrap().tasks.len()
}

/// (46단계) 프로세스 그룹 pgid의 세션. 그런 그룹이 없으면 None. 아직 안 거둔 좀비도 그룹의 식구예요:
/// `true | cat`에서 true가 먼저 끝나도 cat은 그 그룹에 들어갈 수 있어야 해요(리눅스와 같아요).
pub fn group_session(pgid: u64) -> Option<u64> {
    let guard = SCHED.lock();
    let s = guard.as_ref().unwrap();
    let alive = s.tasks.iter().find(|t| t.pgid == pgid && t.is_user() && t.state != State::Finished).map(|t| t.sid);
    alive
        .or_else(|| s.exited.iter().find(|z| z.pgid == pgid).map(|z| z.sid))
        .or_else(|| tracing::held_exits(s).find(|d| d.pgid == pgid).map(|d| d.sid))
}

/// (19단계) 마지막으로 준 번호
pub fn last_id() -> u64 {
    SCHED.lock().as_ref().unwrap().next_id - 1
}

/// (19단계) 문맥 전환 수 = /proc/stat의 ctxt
pub fn switch_count() -> u64 {
    SWITCHES.load(Ordering::Relaxed)
}

pub fn snapshot() -> Vec<TaskInfo> {
    let guard = SCHED.lock();
    let s = guard.as_ref().unwrap();
    let mut list: Vec<TaskInfo> = s
        .tasks
        .iter()
        .filter(|t| t.state != State::Finished)
        .map(|t| TaskInfo {
            id: t.id,
            parent: t.parent,
            name: t.name.clone(),
            // (16단계) "돌고 있음"과 "차례를 기다림"은 이제 state가 아니라 on_cpu로 구별해요.
            state: match t.state {
                State::Ready | State::Running if t.on_cpu.load(Ordering::Relaxed) => State::Running,
                State::Running => State::Ready,
                other => other,
            },
            cpu_ticks: t.cpu_ticks.load(Ordering::Relaxed),
            is_user: t.is_user(),
            pages: t.user.as_ref().map_or(0, |u| u.mm().pages),
            l4: t.l4(),
            zombie: false,
            cpu: t.cpu.load(Ordering::Relaxed),
        })
        .collect();
    // 부모가 커널이 아닌 좀비도 보여 줘요(커널 몫은 커널이 정리하는 기록이라 빼요).
    for z in s.exited.iter().filter(|z| z.parent != KERNEL) {
        list.push(TaskInfo {
            id: z.pid,
            parent: z.parent,
            name: z.name.clone(),
            state: State::Finished,
            cpu_ticks: 0,
            is_user: true,
            pages: 0,
            l4: 0,
            zombie: true,
            cpu: 0,
        });
    }
    list
}

/// 태스크를 끝난 상태로 바꾸고, 종료 코드를 남기고(좀비), 기다리던 태스크를 깨워요.
/// (13단계) 스레드 하나가 끝났을 뿐 같은 프로세스에 살아 있는 스레드가 남아 있으면, 그 스레드만 끝나요.
/// 좀비, 고아 처리, SIGCHLD는 프로세스의 마지막 스레드가 끝날 때 한 번만 해요(번호는 프로세스 번호 tgid).
fn finish(s: &mut Scheduler, id: u64, code: i64) {
    let Some(task) = s.tasks.iter_mut().find(|t| t.id == id) else { return };
    if task.state == State::Finished {
        return;
    }
    task.state = State::Finished;
    // (16단계) 실행 대기열에 서 있으면 빼고, 다른 CPU에서 돌고 있으면 그 CPU가 곧 비키게 해요.
    deactivate(task);
    crate::scheduler::attention();
    MAYBE_DEAD.store(true, Ordering::Relaxed);
    // 프로세스 전체가 끝나는 중이었다면(exit_group, 끝내는 시그널) 그 코드가 프로세스의 종료 코드예요.
    let code = task.exiting.unwrap_or(code);
    let tgid = task.tgid;
    let total = crate::sysmisc::total_ticks(task); // (48단계) 아래 thread_gone보다 먼저
    let parent = task.parent;
    let uid = task.cred.uid;
    let (pgid, sid) = (task.pgid, task.sid);
    let name = task.name.clone();
    // (48단계) 끝날 때 부모에게 보낼 시그널(clone이 정해요), vfork로 기다리는 부모, 이 스레드에 서 있던 타이머 시그널
    let exit_signal = task.x.proc.exit_signal();
    let made_by = task.x.proc.made_by();
    let vfork = task.x.proc.take_vfork();
    let timers = crate::ptimer::thread_gone(task);
    // (53단계) 커널 태스크가 띄운 커널 태스크(hostctl의 연결 하나)는 아무도 기다리지 않으니 기록을 남기지 않아요.
    let unwaited = !task.is_user() && parent != KERNEL;
    tracing::on_exit(s, id, code); // (48단계)
    if live_members(s, tgid) > 0 {
        send_timers(s, timers);
        pass_alarm(s, id, tgid);
        crate::serial_println_limited!("[sched] #{} {} 스레드 끝남(프로세스 #{}은 계속), 코드 {}", id, name, tgid, code);
        return;
    }
    let id = tgid;
    crate::serial_println_limited!("[sched] #{} {} 끝남, 종료 코드 {}", id, name, code);
    if let Some(v) = vfork {
        wake_vfork(s, &v);
    }
    wake_pidfds(s);
    // (8단계) 고아 처리: 이 프로세스의 아직 살아 있는 자식은 커널(0번)이 맡아요.
    // 이 프로세스가 안 가져간 자식들의 좀비 기록은 이제 가져갈 부모가 없으니 지워요.
    // (48단계) 조상 중에 PR_SET_CHILD_SUBREAPER를 켠 프로세스가 있으면 커널 대신 그 프로세스가 맡아요(좀비도 넘겨요).
    // 고아가 PR_SET_PDEATHSIG로 부탁해 둔 시그널은 아래에서 보내요.
    let has_kids = s.tasks.iter().any(|t| t.parent == id && t.tgid != id) || s.exited.iter().any(|z| z.parent == id);
    let reaper = crate::seccomp::find_reaper(if has_kids { parent } else { KERNEL }, |tgid| {
        let mut members = s.tasks.iter().filter(|t| t.tgid == tgid && t.is_user() && t.state != State::Finished);
        members.next().map(|t| (t.parent, t.x.sec.subreaper))
    });
    let mut death_sigs: Vec<(u64, u64)> = Vec::new();
    // (46단계) 이 프로세스가 끝나서 고아가 될 수 있는 그룹: 같은 세션의 다른 그룹에 있는 자식들의 그룹과, 부모가 같은 세션의
    // 다른 그룹이면(셸이 시킨 일) 자기 그룹. 전부터 고아였던 그룹은 아니에요: 거기서 `sleep` 하나가 끝났다고 SIGHUP을 보내면,
    // 호스트가 시킨 명령(53단계)이 멈춰 둔 자식 때문에 통째로 끝났어요.
    let mut groups: Vec<(u64, u64)> = Vec::new();
    if s.tasks.iter().any(|p| p.tgid == parent && p.state != State::Finished && p.sid == sid && p.pgid != pgid) {
        groups.push((pgid, sid));
    }
    for t in s.tasks.iter().filter(|t| t.parent == id && t.tgid != id && t.sid == sid && t.pgid != pgid && t.is_user()) {
        if !groups.contains(&(t.pgid, sid)) {
            groups.push((t.pgid, sid));
        }
    }
    for t in s.tasks.iter_mut().filter(|t| t.parent == id && t.tgid != id) {
        t.parent = reaper.unwrap_or(KERNEL);
        if t.x.sec.pdeathsig != 0 && t.state != State::Finished {
            death_sigs.push((t.tgid, t.x.sec.pdeathsig as u64));
        }
    }
    // 맡은 쪽이 SIGCHLD를 무시하면(좀비를 남기지 않기로 했으면) 넘기지 않고 아래에서 지워요.
    let heir = reaper.filter(|r| {
        s.tasks.iter().find(|t| t.tgid == *r && t.state != State::Finished).is_some_and(|t| {
            let a = t.sigactions[SIGCHLD as usize];
            a.handler != 1 && a.flags & SA_NOCLDWAIT == 0
        })
    });
    if let Some(r) = heir {
        let mut given: Vec<(u64, i64)> = Vec::new();
        for z in s.exited.iter_mut().filter(|z| z.parent == id) {
            z.parent = r;
            given.push((z.pid, z.code));
        }
        for t in s.tasks.iter_mut().filter(|t| t.state == State::WaitingForChild && t.tgid == r && !given.is_empty()) {
            wake(t);
        }
        for (pid, code) in given {
            let killed = (-64..=-1).contains(&code);
            let status = if killed { (-code) as i32 } else { (code & 0xff) as i32 };
            post_process(s, r, SIGCHLD, crate::task::SigInfo { code: if killed { 2 } else { 1 }, pid: pid as u32, status, ..Default::default() });
        }
    }
    s.exited.retain(|z| z.parent != id);
    // (48단계) 부모가 아닌 추적자가 지켜보던 프로세스면, 부모에게 알리는 일은 추적자가 가져간 다음에 해요.
    let dead = Died { pid: id, parent, code, name, uid, ticks: total, exit_signal, made_by, pgid, sid, unwaited };
    if let Some(dead) = tracing::hold_exit(s, dead, heir.unwrap_or(KERNEL)) {
        report_exit(s, dead);
    }
    for (tgid, sig) in death_sigs {
        post_process(s, tgid, sig, crate::task::SigInfo { pid: id as u32, uid, ..Default::default() });
    }
    hang_up_orphans(s, &groups);
}

/// (48단계) 끝난 프로세스에 대해 부모에게 알릴 것
pub(crate) struct Died {
    pid: u64,
    parent: u64,
    code: i64,
    name: String,
    uid: u32,
    /// 이 프로세스가 쓴 CPU 틱(먼저 끝난 스레드, 기다려 준 자식까지)
    ticks: u64,
    /// 끝날 때 보낼 시그널(clone이 정해요. 보통 SIGCHLD)과 그것을 정한 때의 부모(exec하면 달라져요)
    exit_signal: u64,
    made_by: u64,
    /// (53단계) 기다릴 부모가 없는 커널 태스크: 좀비를 남기지 않아요
    unwaited: bool,
    pgid: u64,
    sid: u64,
}

/// 끝난 프로세스를 부모에게 알려요: 좀비 기록, 기다리던 부모 깨우기, SIGCHLD.
fn report_exit(s: &mut Scheduler, dead: Died) {
    let Died { pid: id, parent, code, name, uid, ticks, exit_signal, made_by, pgid, sid, unwaited } = dead;
    // (46단계) 한도는 부모마다예요: 한 부모가 거두지 않아도 다른 부모의 자식 기록은 남아요.
    let keep = if parent == KERNEL { KEEP_ORPHANS } else { KEEP_UNWAITED };
    if s.exited.iter().filter(|z| z.parent == parent).count() >= keep {
        let oldest = s.exited.iter().position(|z| z.parent == parent).unwrap();
        s.exited.remove(oldest);
    }
    // (12단계) 부모가 SIGCHLD를 무시(SIG_IGN)하거나 SA_NOCLDWAIT로 정해 두었으면 좀비를 남기지 않아요(리눅스와 같아요).
    let (no_zombie, parent_is_user, same_parent) = s
        .tasks
        .iter()
        .find(|t| t.tgid == parent && t.state != State::Finished)
        .map_or((false, false, false), |p| {
            let a = p.sigactions[SIGCHLD as usize];
            (p.is_user() && (a.handler == 1 || a.flags & SA_NOCLDWAIT != 0), p.is_user(), p.x.proc.exec_id() == made_by)
        });
    // (48단계) 부모가 그 뒤에 exec했으면(setuid 프로그램일 수도 있어요) 약속한 시그널 대신 SIGCHLD를 보내요(리눅스와 같아요).
    let exit_signal = if same_parent { exit_signal } else { SIGCHLD };
    let no_zombie = no_zombie && exit_signal == SIGCHLD;
    if !no_zombie && !unwaited {
        s.exited.push(Zombie { pid: id, parent, code, name, cloned: exit_signal != SIGCHLD, pgid, sid, uid });
        crate::sysmisc::process_gone(id, ticks);
    }
    // (53단계) 부모가 poll로 자는 커널 태스크(hostctl)면 그것도 깨워요. 확인과 잠들기 사이였으면 이 번호로 알아채요.
    POLL_SEQ.fetch_add(1, Ordering::SeqCst);
    for t in s.tasks.iter_mut() {
        // 이 번호를 콕 집어 기다리던 태스크, 그리고 "자식 아무나"를 기다리던 부모(의 스레드)를 깨워요.
        if t.state == (State::WaitingForExit { pid: id })
            || (t.state == State::WaitingForChild && t.tgid == parent)
            || (t.id == parent && !t.is_user() && matches!(t.state, State::WaitingForPoll { .. }))
        {
            wake(t);
        }
    }
    // (12단계) 부모에게 SIGCHLD를 보내요. si_code: 1 = 스스로 끝남(CLD_EXITED), 2 = 시그널로 끝남(CLD_KILLED)
    if parent_is_user {
        let killed = (-64..=-1).contains(&code);
        let info = crate::task::SigInfo {
            code: if killed { 2 } else { 1 },
            pid: id as u32,
            status: if killed { (-code) as i32 } else { (code & 0xff) as i32 },
            uid,
            ..Default::default()
        };
        // si_status와 si_value는 siginfo의 같은 자리예요(SIGCHLD가 아닌 끝 시그널은 si_value 쪽으로 적혀요).
        let info = crate::task::SigInfo { value: info.status as u32 as u64, ..info };
        if exit_signal != 0 {
            post_process(s, parent, exit_signal, info);
        }
    }
}

/// (13단계) 프로세스 tgid의 모든 스레드에게 "code로 끝내 주세요"라고 알려요(exit_group, 끝내는 시그널).
/// 지금 CPU에서 도는 스레드 말고는 커널 안 어딘가에서 자거나 차례를 기다리는 중이에요. 그 자리에서 바로
/// 없애 버리면 그 스레드가 쥐고 있던 것(열린 파일 Arc 등)이 영영 풀리지 않아요. 그래서 깨우기만 하고,
/// 각자 시스템 호출을 EINTR로 마치고 사용자 모드로 돌아가려는 순간(signal::deliver) 스스로 끝나게 해요.
fn kill_group(s: &mut Scheduler, tgid: u64, code: i64) {
    let now = crate::interrupts::TICKS.load(Ordering::Relaxed);
    for t in s.tasks.iter_mut().filter(|t| t.tgid == tgid && t.state != State::Finished && t.is_user()) {
        if t.exiting.is_none() {
            t.exiting = Some(code);
            crate::scheduler::attention();
            t.exiting_since = now;
            note_deadline(now + STUCK_TICKS + 1);
        }
        if matches!(t.state, State::WaitingForVfork { .. }) {
            wake(t); // (48단계) vfork로 기다리는 부모는 끝내기만 깨울 수 있어요.
        }
        if interruptible(t.state) || matches!(t.state, State::Stopped | State::Traced | State::WaitingForAudit { .. }) {
            wake(t);
        }
    }
    // (14단계) 다른 CPU에서 사용자 코드를 돌리고 있는 스레드에게 바로 알려요.
    if crate::smp::online() > 1 {
        let me = s.cur();
        for t in s.tasks.iter().filter(|t| t.tgid == tgid && t.id != me) {
            nudge(t.id);
        }
    }
}

// ---- (53단계) 호스트 명령(job) 하나의 프로세스 모두 -----------------------------------------

/// 번호가 job인 호스트 명령의 프로세스를 모두 SIGKILL로 끝내요. 아직 살아 있던 스레드 수를 돌려줘요.
/// fork는 이 락 안에서 자식을 목록에 넣고 번호를 물려줘요. 그래서 0이 나올 때까지 부르면 하나도 빠지지 않아요
/// (이미 끝내 달라고 한 프로세스는 사용자 모드로 돌아가지 못하니 새로 만드는 것도 곧 멈춰요).
pub fn kill_job(job: u64) -> usize {
    let mut guard = SCHED.lock();
    let Some(s) = guard.as_mut() else { return 0 };
    let (groups, alive) = job_groups(s, job);
    for g in groups {
        kill_group(s, g, EXIT_KILLED);
    }
    alive
}

/// 그 명령의 프로세스 모두에게 시그널을 보내요. 받은 프로세스 수를 돌려줘요.
pub fn signal_job(job: u64, sig: u64) -> usize {
    let mut guard = SCHED.lock();
    let Some(s) = guard.as_mut() else { return 0 };
    let (groups, _) = job_groups(s, job);
    for &g in &groups {
        post_process(s, g, sig, crate::task::SigInfo::default());
    }
    groups.len()
}

/// (프로세스 번호들, 살아 있는 스레드 수)
fn job_groups(s: &Scheduler, job: u64) -> (Vec<u64>, usize) {
    let mut groups = Vec::new();
    let mut alive = 0;
    if job != 0 {
        for t in s.tasks.iter().filter(|t| t.cred.job == job && t.is_user() && t.state != State::Finished) {
            alive += 1;
            if !groups.contains(&t.tgid) {
                groups.push(t.tgid);
            }
        }
    }
    (groups, alive)
}

/// (12단계) 시그널 하나를 받았을 때 할 일.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    /// 버려요(SIG_IGN, 또는 기본 동작이 무시인 SIGCHLD 같은 것)
    Ignore,
    /// 프로세스를 끝내요(기본 동작)
    Terminate,
    /// 프로그램의 시그널 처리 함수를 불러요
    Handler,
    /// (19단계) 프로세스를 멈춰요(SIGSTOP, SIGTSTP = Ctrl+Z, SIGTTIN, SIGTTOU). SIGCONT가 다시 움직여요.
    Stop,
}

pub const SIGCONT: u64 = 18;
pub const SIGSTOP: u64 = 19;
pub const SIGHUP: u64 = 1;
pub const SIGTSTP: u64 = 20;
pub const SIGTTIN: u64 = 21;
pub const SIGTTOU: u64 = 22;
/// 멈추게 하는 시그널 네 개의 비트
pub const STOP_BITS: u64 = sig_bit(SIGSTOP) | sig_bit(SIGTSTP) | sig_bit(SIGTTIN) | sig_bit(SIGTTOU);
/// SIGCHLD의 SA_NOCLDSTOP: 자식이 멈추거나 다시 움직일 때는 SIGCHLD를 받지 않아요.
const SA_NOCLDSTOP: u64 = 1;

/// 기본 동작(SIG_DFL)이 무엇인지.
pub fn default_action(sig: u64) -> Disposition {
    match sig {
        17 | 18 | 23 | 28 => Disposition::Ignore,          // SIGCHLD, SIGCONT, SIGURG, SIGWINCH
        19 | 20 | 21 | 22 => Disposition::Stop,            // (19단계) SIGSTOP, SIGTSTP, SIGTTIN, SIGTTOU
        _ => Disposition::Terminate,
    }
}

/// 이 태스크가 sig를 받으면 무엇을 하나요?
pub fn disposition(t: &Task, sig: u64) -> Disposition {
    if sig == SIGKILL {
        return Disposition::Terminate;
    }
    if sig == SIGSTOP {
        return Disposition::Stop;
    }
    if sig == SIGINT && t.ignore_sigint {
        return Disposition::Ignore;
    }
    match t.sigactions[sig as usize].handler {
        0 => default_action(sig),
        1 => Disposition::Ignore,
        _ => Disposition::Handler,
    }
}

/// 이 태스크가 잠들어 있다면 시그널 때문에 깨워도 되는 상태인가요?
/// 깨어난 시스템 호출은 "기다릴 시그널이 왔나"를 보고 EINTR로 돌아가요.
fn interruptible(state: State) -> bool {
    matches!(
        state,
        State::Sleeping { .. } | State::WaitingForKey | State::WaitingForExit { .. } | State::WaitingForNet { .. }
            | State::WaitingForChild | State::WaitingForPipe { .. } | State::WaitingForPoll { .. }
            | State::WaitingForFutex { .. }
    )
}

/// (12단계) 시그널 하나를 태스크 id에게 보내요(스케줄러 락을 잡은 채로).
/// 결과: None = 그런 태스크 없음, Some(true) = 그 태스크가 끝났음, Some(false) = 끝나지 않았음
fn post(s: &mut Scheduler, id: u64, sig: u64, info: crate::task::SigInfo) -> Option<bool> {
    let result = post_inner(s, id, sig, info);
    // (14단계) 받는 태스크(또는 그 프로세스의 스레드들)가 다른 CPU에서 돌고 있으면 바로 알려요.
    if result.is_some() && crate::smp::online() > 1 {
        let tgid = s.tasks.iter().find(|t| t.id == id).map_or(id, |t| t.tgid);
        for t in s.tasks.iter().filter(|t| t.tgid == tgid) {
            nudge(t.id);
        }
    }
    result
}

fn post_inner(s: &mut Scheduler, id: u64, sig: u64, info: crate::task::SigInfo) -> Option<bool> {
    let tgid = s.tasks.iter().find(|t| t.id == id && t.state != State::Finished && t.is_user())?.tgid;
    if sig == 0 {
        return Some(false);
    }
    // (19단계) SIGCONT는 막혀 있든 무시하든 멈춘 프로세스를 다시 움직여요. 멈추는 시그널은 기다리던 SIGCONT를 지워요.
    if sig == SIGCONT {
        continue_process(s, tgid);
    } else if sig_bit(sig) & STOP_BITS != 0 {
        for t in s.tasks.iter_mut().filter(|t| t.tgid == tgid) {
            crate::signal::drop_pending(t, sig_bit(SIGCONT));
        }
    }
    let t = s.tasks.iter_mut().find(|t| t.id == id && t.state != State::Finished && t.is_user())?;
    let bit = sig_bit(sig);
    let blocked = bit & t.sigmask & !UNBLOCKABLE_BITS != 0;
    // (48단계) 지켜보는 태스크: SIGKILL이 아니면 무시할 것도 끝낼 것도 먼저 추적자에게 보여 줘요(signal::deliver가 멈춰요).
    if t.x.trace.tracer != 0 && sig != SIGKILL && !blocked && t.sigwait & bit == 0 {
        crate::signal::push_pending(t, sig, info);
        attention();
        if interruptible(t.state) {
            wake(t);
        }
        return Some(false);
    }
    let disp = disposition(t, sig);
    if t.sigwait & bit != 0 {
        // rt_sigtimedwait가 이 시그널을 기다리는 중: 막혀 있어도 넣어 두고 깨워요.
        crate::signal::push_pending(t, sig, info);
        crate::scheduler::attention();
        if interruptible(t.state) {
            wake(t);
        }
        return Some(false);
    }
    if disp == Disposition::Ignore && (t.sigactions[sig as usize].handler == 1 || !blocked) {
        return Some(false);
    }
    if blocked {
        // 막아 둔 시그널은 기다리게 해요. 막기를 풀면(sigprocmask) 그때 처리해요.
        crate::signal::push_pending(t, sig, info);
        crate::scheduler::attention();
        // (34단계) signalfd로 기다리는(read, poll, epoll) 같은 프로세스의 스레드를 깨워요.
        let sfd = crate::anonfd::signalfd_wait_id();
        POLL_SEQ.fetch_add(1, Ordering::SeqCst);
        for o in s.tasks.iter_mut().filter(|o| o.tgid == tgid) {
            if o.state == (State::WaitingForPipe { id: sfd }) || matches!(o.state, State::WaitingForPoll { .. }) {
                wake(o);
            }
        }
        return Some(false);
    }
    match disp {
        Disposition::Ignore => Some(false),
        Disposition::Stop => {
            let (pgid, sid) = (t.pgid, t.sid);
            if sig == SIGSTOP || !group_orphaned(s, pgid, sid) {
                stop_process(s, tgid, sig);
            }
            Some(false)
        }
        Disposition::Handler => {
            crate::signal::push_pending(t, sig, info);
            crate::scheduler::attention();
            if interruptible(t.state) {
                wake(t);
            }
            Some(false)
        }
        Disposition::Terminate => {
            // (13단계) 스레드가 여럿이면 프로세스 전체를 끝내요(각 스레드가 스스로 끝나게 깨워요).
            // (19단계) 스레드가 하나여도, 지금 도는 태스크가 아니면 같은 방법으로 끝내요. 커널 안에서 자는
            // 태스크(accept, read 등)를 그 자리에서 없애면 그 시스템 호출이 쥐고 있던 Arc(소켓 등)가 영영
            // 안 풀려요. busybox httpd를 끈 뒤에도 포트가 LISTEN으로 남던 버그예요.
            let tgid = t.tgid;
            if live_members(s, tgid) > 1 || id != s.cur() {
                kill_group(s, tgid, -(sig as i64));
            } else {
                finish(s, id, -(sig as i64));
            }
            Some(true)
        }
    }
}

/// (46단계) 고아 그룹인가요? 같은 세션의 다른 그룹에 부모(셸)를 둔 식구가 하나도 없으면, 멈춰도 다시 움직여 줄 쪽이 없어요.
/// 그래서 POSIX는 이런 그룹에게 온 SIGTSTP, SIGTTIN, SIGTTOU로는 멈추지 않게 해요(로그인 화면에서 누른 Ctrl+Z 같은 것).
fn group_orphaned(s: &Scheduler, pgid: u64, sid: u64) -> bool {
    !s.tasks.iter().any(|t| {
        t.pgid == pgid && t.sid == sid && t.is_user() && t.state != State::Finished
            && s.tasks.iter().any(|p| p.tgid == t.parent && p.state != State::Finished && p.sid == sid && p.pgid != pgid)
    })
}

/// (46단계) 지금 프로세스의 그룹이 고아 그룹인가요? (tty.rs: 뒤쪽 고아 그룹이 터미널을 읽으면 멈추지 않고 EIO)
pub fn my_group_orphaned() -> bool {
    let guard = SCHED.lock();
    let s = guard.as_ref().unwrap();
    let id = s.cur();
    s.tasks.iter().find(|t| t.id == id).is_some_and(|t| group_orphaned(s, t.pgid, t.sid))
}

/// (46단계) 프로세스가 끝나서 막 고아가 된 그룹에 멈춘 식구가 있으면 SIGHUP과 SIGCONT를 보내요(POSIX).
fn hang_up_orphans(s: &mut Scheduler, groups: &[(u64, u64)]) {
    for &(pgid, sid) in groups {
        let members = |s: &Scheduler| -> Vec<u64> {
            s.tasks.iter().filter(|t| t.id == t.tgid && t.pgid == pgid && t.sid == sid && t.is_user() && t.state != State::Finished).map(|t| t.id).collect()
        };
        let stopped = s.tasks.iter().any(|t| t.pgid == pgid && t.sid == sid && t.state != State::Finished && (t.stop_sig != 0 || t.state == State::Stopped));
        if stopped && group_orphaned(s, pgid, sid) {
            for tgid in members(s) {
                post_process(s, tgid, SIGHUP, Default::default());
                post_process(s, tgid, SIGCONT, Default::default());
            }
        }
    }
}

/// (19단계) 프로세스 tgid를 멈춰요: 스레드마다 stop_sig를 적고 깨워요. 각 스레드는 사용자 모드로 돌아가는
/// 순간(signal::deliver) State::Stopped로 잠들어요. 부모에게는 바로 알려요(waitpid WUNTRACED, SIGCHLD).
fn stop_process(s: &mut Scheduler, tgid: u64, sig: u64) {
    let mut any = false;
    for t in s.tasks.iter_mut().filter(|t| t.tgid == tgid && t.state != State::Finished && t.is_user()) {
        if t.exiting.is_some() {
            return;
        }
        t.stop_sig = sig;
        any = true;
        if interruptible(t.state) {
            wake(t);
        }
    }
    if !any {
        return;
    }
    crate::scheduler::attention();
    if let Some(leader) = s.tasks.iter_mut().find(|t| t.id == tgid) {
        leader.stop_report = sig as u32;
    }
    notify_parent_job(s, tgid, 5, sig as i32); // CLD_STOPPED
}

/// (19단계) SIGCONT: 멈춘(또는 멈추려던) 프로세스를 다시 움직여요.
fn continue_process(s: &mut Scheduler, tgid: u64) {
    let mut was = false;
    for t in s.tasks.iter_mut().filter(|t| t.tgid == tgid && t.state != State::Finished && t.is_user()) {
        crate::signal::drop_pending(t, STOP_BITS);
        if tracing::on_cont(t) || t.stop_sig != 0 || t.state == State::Stopped {
            was = true;
        }
        t.stop_sig = 0;
        if t.state == State::Stopped {
            wake(t);
        }
    }
    if was {
        crate::scheduler::attention();
        if let Some(leader) = s.tasks.iter_mut().find(|t| t.id == tgid) {
            leader.stop_report = 0xffff;
        }
        notify_parent_job(s, tgid, 6, SIGCONT as i32); // CLD_CONTINUED
    }
}

/// (19단계) 자식이 멈췄거나 다시 움직였어요: 기다리던 부모를 깨우고 SIGCHLD를 보내요(SA_NOCLDSTOP이 아니면).
fn notify_parent_job(s: &mut Scheduler, tgid: u64, code: i32, status: i32) {
    let Some(parent) = s.tasks.iter().find(|t| t.id == tgid).map(|t| t.parent) else { return };
    for t in s.tasks.iter_mut() {
        if t.state == (State::WaitingForExit { pid: tgid }) || (t.state == State::WaitingForChild && t.tgid == parent) {
            wake(t);
        }
    }
    let send = s
        .tasks
        .iter()
        .find(|t| t.tgid == parent && t.state != State::Finished)
        .is_some_and(|p| p.is_user() && p.sigactions[SIGCHLD as usize].flags & SA_NOCLDSTOP == 0);
    if send {
        post_process(s, parent, SIGCHLD, crate::task::SigInfo { code, pid: tgid as u32, status, ..Default::default() });
    }
}

/// (19단계) 사용자 모드로 돌아가기 전에(signal::deliver): 멈추라는 표시가 있으면 SIGCONT까지 잠들어요.
/// 돌려주는 값: 멈췄다가 깨어났나요?
pub fn stop_if_asked() -> bool {
    without_interrupts(|| {
        {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            let t = me_mut(s);
            // (48단계) 지켜보는 태스크는 추적자에게 보이는 방법으로 멈춰요(ptrace::trap_if_asked).
            if t.stop_sig == 0 || t.exiting.is_some() || t.state == State::Finished || t.x.trace.tracer != 0 {
                return false;
            }
            sleep_current(t, State::Stopped);
        }
        schedule();
        true
    })
}

/// (19단계) 지금 프로세스를 sig로 멈춰요(막아 두었다가 푼 SIGTSTP 등을 deliver가 처리할 때).
pub fn stop_self(sig: u64) {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let (tgid, pgid, sid) = {
        let t = me_mut(s);
        (t.tgid, t.pgid, t.sid)
    };
    if sig == SIGSTOP || !group_orphaned(s, pgid, sid) {
        stop_process(s, tgid, sig);
    }
}

/// (13단계) 프로세스(스레드 그룹) tgid에게 보내는 시그널(kill, SIGCHLD, Ctrl+C). 리눅스처럼 스레드 하나가 받아요:
/// rt_sigtimedwait로 기다리는 스레드, 막지 않은 스레드(첫 스레드 먼저) 순서로 골라요. 모두 막았으면 첫 스레드에 쌓여요.
fn post_process(s: &mut Scheduler, tgid: u64, sig: u64, info: crate::task::SigInfo) -> Option<bool> {
    let bit = if sig == 0 { 0 } else { sig_bit(sig) };
    let mut members: Vec<(u64, u64, u64)> = s
        .tasks
        .iter()
        .filter(|t| t.tgid == tgid && t.state != State::Finished && t.is_user())
        .map(|t| (t.id, t.sigwait, t.sigmask))
        .collect();
    if members.is_empty() {
        return None;
    }
    members.sort_by_key(|m| (m.0 != tgid, m.0));
    let pick = members
        .iter()
        .find(|m| m.1 & bit != 0)
        .or_else(|| members.iter().find(|m| m.2 & bit & !UNBLOCKABLE_BITS == 0))
        .unwrap_or(&members[0])
        .0;
    post(s, pick, sig, info)
}

/// 지금 태스크가 끝났거나 끝나는 중인가요? (시그널을 보낸 뒤 부른 쪽이 바로 exit_current 해야 하는지)
fn current_doomed(s: &Scheduler) -> bool {
    s.tasks.iter().find(|t| t.id == s.cur()).is_some_and(|t| t.state == State::Finished || t.exiting.is_some())
}

/// 1..=64번 시그널의 비트. 리눅스의 sigset_t처럼 n번은 비트 n-1이에요.
pub const fn sig_bit(sig: u64) -> u64 {
    1u64 << (sig - 1)
}

/// 막을 수 없는 시그널(SIGKILL, SIGSTOP)의 비트
pub const UNBLOCKABLE_BITS: u64 = sig_bit(SIGKILL) | sig_bit(19);

/// (12단계) 시그널을 보낸 결과
pub struct SignalResult {
    /// 받은 프로세스 수
    pub matched: usize,
    /// 기본 동작으로 끝난 프로세스들 (번호, 이름)
    pub terminated: Vec<(u64, String)>,
    /// 그중에 지금 실행 중인 태스크가 있었나요? 그러면 부른 쪽이 바로 exit_current나 reschedule을 해야 해요.
    pub current_terminated: bool,
}

/// (8단계) 시그널 보내기. target > 0이면 그 프로세스 하나, target < 0이면 그룹 -target 전체.
/// (12단계) 받는 쪽이 정해 둔 대로 해요: 처리 함수가 있으면 기다리는 시그널로 넣고(돌아갈 때 불러 줘요),
/// 무시면 버리고, 기본 동작이 끝내기면 끝내요.
pub fn signal_ex(target: i64, sig: u64, code: i32) -> Result<SignalResult, SysError> {
    signal_inner(target, sig, code, false)
}

/// (38단계) 사용자 프로그램의 kill: 보낼 수 있는 상대에게만 보내요(리눅스 규칙).
/// 같은 사용자(진짜·유효 사용자가 상대의 진짜·저장된 사용자와 같음)이거나 root여야 하고, SIGCONT는 같은 세션이면 돼요.
/// 정책 안이면 같은 세션(정책) 안의 프로세스만. 하나도 못 보내면 EPERM.
pub fn signal_user(target: i64, sig: u64) -> Result<SignalResult, SysError> {
    signal_inner(target, sig, 0, true)
}

fn may_signal_task(sender: &Task, t: &Task, sig: u64) -> bool {
    let c = &sender.cred;
    let user_ok = c.euid == 0
        || c.uid == t.cred.uid
        || c.euid == t.cred.uid
        || c.uid == t.cred.suid
        || c.euid == t.cred.suid
        || (sig == 18 && sender.sid == t.sid);
    user_ok && crate::policy::in_scope(&c.policy, &t.cred.policy)
}

/// (38단계) tgkill/tkill 앞에서: 스레드 tid에게 보내도 되나요?
pub fn may_signal_thread(tid: u64, sig: u64) -> Result<(), SysError> {
    let guard = SCHED.lock();
    let s = guard.as_ref().unwrap();
    let Some(me) = s.tasks.iter().find(|t| t.id == s.cur()) else { return Ok(()) };
    match s.tasks.iter().find(|t| t.id == tid && t.state != State::Finished && t.is_user()) {
        Some(t) if !may_signal_task(me, t, sig) => Err(SysError::Perm),
        _ => Ok(()),
    }
}

fn signal_inner(target: i64, sig: u64, code: i32, from_user: bool) -> Result<SignalResult, SysError> {
    if sig > 64 {
        return Err(SysError::Invalid);
    }
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let sender = s.cur();
    let sender_uid = me_mut(s).cred.uid;
    // (13단계) 받는 쪽은 프로세스(스레드 그룹) 단위예요. 스레드 번호로 불러도 그 스레드의 프로세스가 받아요.
    let mut targets: Vec<(u64, String)> = Vec::new();
    let me = if from_user { s.tasks.iter().position(|t| t.id == sender) } else { None };
    let my_tgid = me.map(|i| s.tasks[i].tgid);
    let mut refused = 0;
    for t in s.tasks.iter().filter(|t| t.state != State::Finished && t.is_user()) {
        let hit = match target {
            -1 => Some(t.tgid) != my_tgid && !(t.parent == KERNEL && t.name == "svd" && t.cred.uid == 0),
            1.. => t.id == target as u64,
            _ => t.pgid == target.unsigned_abs(),
        };
        if hit && !targets.iter().any(|(g, _)| *g == t.tgid) {
            if let Some(i) = me {
                if !may_signal_task(&s.tasks[i], t, sig) {
                    refused += 1;
                    continue;
                }
            }
            targets.push((t.tgid, t.name.clone()));
        }
    }
    if targets.is_empty() && refused > 0 {
        return Err(SysError::Perm);
    }
    // 끝났지만 아직 안 거둔 프로세스에게는 보낸 셈 쳐요(리눅스와 같아요). kill -0로 "아직 있나요?"를 묻는 셸이 있어요.
    if targets.is_empty() && from_user && s.exited.iter().any(|z| if target > 0 { z.pid == target as u64 } else { z.pgid == target.unsigned_abs() }) {
        let c = &me_mut(s).cred;
        let (uid, euid, free) = (c.uid, c.euid, c.policy.is_none());
        let mine = |z: &Zombie| euid == 0 || z.uid == uid || z.uid == euid;
        let hit = s.exited.iter().filter(|z| if target > 0 { z.pid == target as u64 } else { z.pgid == target.unsigned_abs() }).filter(|z| mine(z)).count();
        return if hit > 0 && (free || s.exited.iter().any(|z| z.pid == target as u64 && z.parent == sender)) {
            Ok(SignalResult { matched: hit, terminated: Vec::new(), current_terminated: false })
        } else {
            Err(SysError::Perm)
        };
    }
    if targets.is_empty() {
        // 커널 태스크(0번, idle, net)는 사용자가 끝낼 수 없어요.
        return Err(if s.tasks.iter().any(|t| t.id == target as u64 && t.state != State::Finished) { SysError::Invalid } else { SysError::NoProcess });
    }
    let mut result = SignalResult { matched: targets.len(), terminated: Vec::new(), current_terminated: false };
    if sig == 0 {
        return Ok(result);
    }
    let info = crate::task::SigInfo { code, pid: sender as u32, uid: sender_uid, ..Default::default() };
    for (id, name) in targets {
        if post_process(s, id, sig, info) == Some(true) {
            result.terminated.push((id, name));
        }
    }
    result.current_terminated = current_doomed(s);
    Ok(result)
}

/// (13단계) tgkill/tkill: 스레드 tid 하나에게 콕 집어 보내요. tgid > 0이면 그 프로세스의 스레드여야 해요.
/// 돌려주는 값: 지금 스레드(의 프로세스)가 그 때문에 끝나야 하나요?
pub fn signal_thread(tgid: i64, tid: u64, sig: u64) -> Result<bool, SysError> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let ok = s.tasks.iter().any(|t| t.id == tid && t.state != State::Finished && t.is_user() && (tgid <= 0 || t.tgid == tgid as u64));
    if !ok {
        return Err(SysError::NoProcess);
    }
    if sig == 0 {
        return Ok(false);
    }
    let (sender, sender_uid) = s.tasks.iter().find(|t| t.id == s.cur()).map_or((0, 0), |t| (t.tgid, t.cred.uid));
    // SI_TKILL(-6): tkill/tgkill로 보낸 시그널이라는 표시
    post(s, tid, sig, crate::task::SigInfo { code: -6, pid: sender as u32, uid: sender_uid, ..Default::default() });
    Ok(current_doomed(s))
}

/// 예전 모양: (받은 수, 지금 태스크가 끝났는지)
pub fn signal(target: i64, sig: u64) -> Result<(usize, bool), SysError> {
    signal_ex(target, sig, 0).map(|r| (r.matched, r.current_terminated))
}

/// (12단계) 커널이 지금 태스크에게 시그널을 보내요(SIGPIPE 등). 기본 동작이 끝내기면 돌아오지 않아요.
pub fn signal_self(sig: u64) {
    let terminated = {
        let mut guard = SCHED.lock();
        let s = guard.as_mut().unwrap();
        let id = s.cur();
        post(s, id, sig, crate::task::SigInfo { code: 0x80, ..Default::default() });
        current_doomed(s)
    };
    if terminated {
        exit_current(-(sig as i64));
    }
}

/// (48단계) 지금 스레드가 스스로 일으킨 시그널(잘못된 메모리, 나누기 0, seccomp의 SIGSYS)을 억지로 보내요.
/// 막아 두었거나 무시하기로 했으면 리눅스처럼 기본 동작으로 되돌리고 풀어서 꼭 처리되게 해요(대개 끝나요).
/// 기본 동작이 끝내기면 돌아오지 않아요. 처리 함수가 있으면 사용자 모드로 돌아갈 때(deliver) 불려요.
pub fn force_signal(sig: u64, info: crate::task::SigInfo) {
    let terminated = {
        let mut guard = SCHED.lock();
        let s = guard.as_mut().unwrap();
        let id = s.cur();
        let t = me_mut(s);
        let tgid = t.tgid;
        if t.sigmask & sig_bit(sig) != 0 || t.sigactions[sig as usize].handler == 1 {
            t.sigmask &= !sig_bit(sig);
            for o in s.tasks.iter_mut().filter(|o| o.tgid == tgid) {
                o.sigactions[sig as usize] = crate::task::SigAction::default();
            }
        }
        post(s, id, sig, info);
        current_doomed(s)
    };
    if terminated {
        exit_current(-(sig as i64));
    }
}

/// (12단계) 지금 태스크에 "처리할" 시그널이 와 있나요? (막지 않았고, 무시가 아닌 것)
/// 잠들어 있던 시스템 호출이 깨어나서 이걸 보고 EINTR로 돌아가요.
pub fn signal_pending() -> bool {
    // (16단계) 지난번 확인 뒤로 시그널이나 끝내기 부탁이 하나도 없었으면 락 없이 "없음".
    if without_interrupts(current_quiet) {
        return false;
    }
    let guard = SCHED.lock();
    let Some(s) = guard.as_ref() else { return false };
    s.tasks.iter().find(|t| t.id == s.cur()).is_some_and(|t| has_signal(t))
}

/// (34단계) signalfd 읽기: mask 안의 기다리는 시그널 하나를 꺼내요. 지금 스레드 것 먼저, 그다음 같은 프로세스의 다른 스레드 것.
pub fn take_signal(mask: u64) -> Option<(u64, crate::task::SigInfo)> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut()?;
    let me = s.cur();
    let tgid = s.tasks.iter().find(|t| t.id == me)?.tgid;
    let pick = s
        .tasks
        .iter()
        .filter(|t| t.tgid == tgid && t.state != State::Finished && t.pending & mask != 0)
        .min_by_key(|t| (t.id != me, t.id))?
        .id;
    let t = s.tasks.iter_mut().find(|t| t.id == pick)?;
    let ready = t.pending & mask;
    let sig = ready.trailing_zeros() as u64 + 1;
    Some((sig, crate::signal::pop_pending(t, sig)))
}

/// (34단계) signalfd poll: mask 안의 시그널이 이 프로세스에 와 있나요?
pub fn signal_queued(mask: u64) -> bool {
    let guard = SCHED.lock();
    let Some(s) = guard.as_ref() else { return false };
    let me = s.cur();
    let Some(tgid) = s.tasks.iter().find(|t| t.id == me).map(|t| t.tgid) else { return false };
    s.tasks.iter().any(|t| t.tgid == tgid && t.state != State::Finished && t.pending & mask != 0)
}

/// 이 태스크에 처리할 시그널이 와 있나요? (13단계) 프로세스가 끝나는 중이면 언제나 "예"예요.
fn has_signal(t: &Task) -> bool {
    has_signal_but(t, 0)
}

/// except의 시그널은 빼고 봐요.
fn has_signal_but(t: &Task, except: u64) -> bool {
    // (19단계) 멈추라는 표시도: 잠든 시스템 호출에서 나와 멈춰야 해요(다시 움직이면 그 호출을 다시 해요).
    if t.exiting.is_some() || t.stop_sig != 0 || t.x.trace.wants_trap() {
        return true;
    }
    let mut ready = t.pending & !(t.sigmask & !UNBLOCKABLE_BITS) & !except;
    while ready != 0 {
        let sig = ready.trailing_zeros() as u64 + 1;
        ready &= ready - 1;
        if t.x.trace.tracer != 0 || disposition(t, sig) != Disposition::Ignore {
            return true;
        }
    }
    false
}

/// (12단계) 시그널이 올 때까지 자요(pause, sigsuspend). 시그널이 깨워 줘요.
pub fn wait_for_signal() {
    block_current(State::Sleeping { until: u64::MAX });
}

/// Ctrl+C: 앞쪽(foreground) 그룹 전체에 SIGINT를 보내요. 키보드 인터럽트 처리 함수가 불러요.
/// (끝난 프로세스들, 그중 지금 실행 중이던 게 있었는지, 끝나지 않고 시그널을 받은 프로세스가 있었는지)
/// SIGINT를 무시하는 셸은 받은 것으로 치지 않아요.
pub fn interrupt_foreground() -> (Vec<(u64, String)>, bool, bool) {
    let pgid = foreground();
    if pgid == 0 {
        return (Vec::new(), false, false);
    }
    let catchers = {
        let guard = SCHED.lock();
        let Some(s) = guard.as_ref() else { return (Vec::new(), false, false) };
        s.tasks
            .iter()
            .filter(|t| t.state != State::Finished && t.is_user() && t.pgid == pgid)
            .filter(|t| disposition(t, SIGINT) == Disposition::Handler || t.sigmask & sig_bit(SIGINT) != 0)
            .count()
    };
    match signal_ex(-(pgid as i64), SIGINT, 0x80) {
        Ok(r) => (r.terminated, r.current_terminated, catchers > 0),
        Err(_) => (Vec::new(), false, false),
    }
}


/// (8단계) 파이프 상태가 바뀌었어요: 그 파이프를 기다리던 태스크를 깨워요.
pub fn wake_pipe_waiters(id: u64) {
    POLL_SEQ.fetch_add(1, Ordering::SeqCst);
    if WAITERS.load(Ordering::SeqCst) == 0 {
        return;
    }
    let mut guard = SCHED.lock();
    if let Some(s) = guard.as_mut() {
        for t in s.tasks.iter_mut() {
            if t.state == (State::WaitingForPipe { id }) || matches!(t.state, State::WaitingForPoll { .. }) {
                wake(t);
            }
        }
    }
}

/// (8단계) 파이프를 기다리며 잠들어요. 부르는 쪽이 인터럽트를 끈 채로 조건을 확인한 뒤 불러요.
/// (15단계) seq: 조건을 확인하기 전에 읽어 둔 POLL_SEQ. 그 사이 누가 깨웠으면 잠들지 않고 바로 돌아와요.
pub fn wait_for_pipe(id: u64, seq: u64) {
    block_current_seq(State::WaitingForPipe { id }, Some(seq), !0);
}

/// 지금 바로 다음 태스크로 넘겨요(sched_yield, 키보드 등). 인터럽트가 꺼진 채로 불러도 돼요.
/// (16단계) 다른 태스크가 없으면 그대로 돌아와요.
pub fn reschedule() {
    schedule();
}

/// (6단계) 지금 idle이 돌고 있다면 바로 다른 태스크로 넘겨요(인터럽트 처리 함수 안에서 불러요).
/// (16단계) 락 없이 CPU별 값으로 봐요.
pub fn preempt_idle() {
    let cpu = cpu_id();
    if IDLE_NOW[cpu].load(Ordering::Relaxed) && (QLEN[cpu].load(Ordering::Relaxed) > 0 || others_have(cpu, 1)) {
        schedule();
    }
}

/// 지금 태스크를 ticks만큼 재워요.
pub fn sleep(ticks: u64) {
    let now = crate::interrupts::TICKS.load(Ordering::Relaxed);
    block_current(State::Sleeping { until: now + ticks });
}

/// 다음 틱까지 쉬어요. sleep과 달리 시그널이 와 있어도 쉬고, 끝나라는 시그널만 바로 깨워요. 메모리가 돌아오기를 기다리는 곳(oom.rs)에서 써요:
/// sleep은 SIGCHLD가 와 있으면 바로 돌아와서, 10초를 기다린다던 것이 1초 만에 끝나고 애먼 셸이 죽었어요.
pub fn nap() {
    let until = crate::interrupts::TICKS.load(Ordering::Relaxed) + 1;
    while crate::interrupts::TICKS.load(Ordering::Relaxed) < until && with_current(|t| t.exiting.is_none()) {
        block_current(State::WaitingForAudit { until });
    }
}

/// 키보드 입력을 기다려요. ready()가 이미 참이면 바로 돌아와요.
/// "확인"과 "잠들기" 사이에 인터럽트가 끼어들면 깨우기를 잃어버리니 둘 다 인터럽트를 끈 채로 해요.
/// (16단계) 셸이 CPU 0이 아닌 CPU에서 돌 수 있게 되면서, 인터럽트를 끄는 것만으로는 모자라요(키보드 인터럽트는
/// CPU 0으로 와요). 확인 전에 POLL_SEQ를 읽어 두고, 그 사이 깨우기가 있었으면 잠들지 않아요.
pub fn wait_for_key(ready: fn() -> bool) {
    without_interrupts(|| {
        let seq = poll_seq();
        if !ready() {
            block_current_seq(State::WaitingForKey, Some(seq), !0);
        }
    });
}

pub fn wake_key_waiters() {
    POLL_SEQ.fetch_add(1, Ordering::SeqCst);
    let mut guard = SCHED.lock();
    if let Some(s) = guard.as_mut() {
        for t in s.tasks.iter_mut().filter(|t| t.state == State::WaitingForKey || matches!(t.state, State::WaitingForPoll { .. })) {
            wake(t);
        }
    }
}

// ---- (6단계) 네트워크용 기다리기 ------------------------------------------------

/// net 커널 태스크 번호(0이면 아직 없음)
static NET_TASK: AtomicU64 = AtomicU64::new(0);

pub fn set_net_task(id: u64) {
    NET_TASK.store(id, Ordering::Relaxed);
}

/// net 태스크가 잠드는 곳: ready()가 거짓이면 패킷이 오거나(인터럽트가 깨워 줌) until이 될 때까지 자요.
/// 확인과 잠들기 사이에 인터럽트가 끼면 깨우기를 놓치니 인터럽트를 끈 채로 해요.
/// (16단계) net 태스크도 CPU 0이 아닌 곳에서 돌 수 있어서, 키보드처럼 POLL_SEQ로 깨우기를 놓치지 않게 해요.
pub fn wait_for_nic(until: u64, ready: impl Fn() -> bool) {
    without_interrupts(|| {
        let seq = poll_seq();
        if !ready() {
            block_current_seq(State::WaitingForNic { until }, Some(seq), !0);
        }
    });
}

/// 네트워크 카드 인터럽트가 불러요: 자고 있는 net 태스크를 깨워요.
pub fn wake_net_task() {
    wake_nic_waiter(NET_TASK.load(Ordering::Relaxed));
}

/// (53단계) wait_for_nic으로 자는 커널 태스크 하나를 깨워요(net 태스크, vsock 태스크).
pub fn wake_nic_waiter(id: u64) {
    if id == 0 {
        return;
    }
    POLL_SEQ.fetch_add(1, Ordering::SeqCst);
    let mut guard = SCHED.lock();
    if let Some(s) = guard.as_mut() {
        if let Some(t) = s.tasks.iter_mut().find(|t| t.id == id) {
            if matches!(t.state, State::WaitingForNic { .. }) {
                wake(t);
            }
        }
    }
}

/// 시스템 호출이 네트워크 일을 기다리며 잠들어요. 부르는 쪽이 인터럽트를 끈 채로 조건을 확인한 뒤 불러요.
/// until이 0이면 누가 깨울 때까지 자요.
pub fn wait_for_net(until: u64, seq: u64) {
    block_current_seq(State::WaitingForNet { until }, Some(seq), !0);
}

/// (17단계) 정해진 소켓 일만 기다리며 잠들어요. mask는 net::key_bit들의 모음.
pub fn wait_for_net_mask(until: u64, seq: u64, mask: u64) {
    block_current_seq(State::WaitingForNet { until }, Some(seq), mask);
}

/// 네트워크에 무슨 일이 생겼어요: 기다리던 태스크를 모두 깨워 각자 조건을 다시 보게 해요.
/// (17단계) mask: 일이 생긴 소켓들의 비트(net::key_bit). 그 비트를 기다리는 태스크만 깨워요.
/// 패킷 하나에 네트워크를 기다리는 모든 태스크(다른 서버, 다른 일꾼)를 깨워 다른 CPU로 IPI를 보내던 걸 줄여요.
/// 비트가 겹쳐 잘못 깨우는 일은 있어도(깨어나서 다시 확인하고 다시 자요), 깨워야 할 태스크를 빠뜨리지는 않아요.
pub fn wake_net_waiters(mask: u64) {
    POLL_SEQ.fetch_add(1, Ordering::SeqCst);
    // (15단계) 기다리는 태스크가 하나도 없으면 스케줄러 락을 잡지 않아요(net 태스크가 패킷마다 부르거든요).
    if WAITERS.load(Ordering::SeqCst) == 0 {
        return;
    }
    let mut guard = SCHED.lock();
    if let Some(s) = guard.as_mut() {
        for t in s.tasks.iter_mut() {
            if matches!(t.state, State::WaitingForNet { .. } | State::WaitingForPoll { .. }) && t.net_mask & mask != 0 {
                wake(t);
            }
        }
    }
}

/// (15단계) 파이프·네트워크·poll을 기다리며 자는 태스크 수(대략). 0이면 깨우는 쪽이 락을 건너뛰어요.
/// 잠드는 쪽이 POLL_SEQ를 다시 보기 전에 올리므로, 건너뛴 깨우기는 잠드는 쪽이 알아채요.
static WAITERS: AtomicUsize = AtomicUsize::new(0);

/// (14단계) 파이프·키보드·네트워크에 일이 생길 때마다 1씩 늘어요. epoll의 EPOLLET가
/// "지난번 알린 뒤로 새 일이 있었나"를 볼 때 써요.
pub static POLL_SEQ: AtomicU64 = AtomicU64::new(0);

/// (15단계) 조건을 확인하기 전에 불러요: 지금의 POLL_SEQ. 이걸 wait_for_*에 넘겨요.
pub fn poll_seq() -> u64 {
    POLL_SEQ.load(Ordering::SeqCst)
}

/// (12단계) poll/select가 잠들어요. 부르는 쪽이 인터럽트를 끈 채로 "준비된 것이 없다"를 확인한 뒤 불러요.
pub fn wait_for_poll(until: u64, seq: u64) {
    block_current_seq(State::WaitingForPoll { until }, Some(seq), !0);
}

/// (17단계) poll/epoll이 잠들어요. mask: 지켜보는 소켓들의 비트(파이프·키보드는 따로 깨워요).
pub fn wait_for_poll_mask(until: u64, seq: u64, mask: u64) {
    block_current_seq(State::WaitingForPoll { until }, Some(seq), mask);
}

/// (53단계) 커널 기록을 받아 가는 호스트가 따라잡기를 기다리며 잠들어요(audit::throttle).
/// 끝내라는 부탁을 받은 태스크는 자지 않아요. 돌려주는 값: 계속 기다려도 되나요?
pub fn wait_for_audit(until: u64, seq: u64) -> bool {
    if with_current(|t| t.exiting.is_some() || t.state == State::Finished) {
        return false;
    }
    block_current_seq(State::WaitingForAudit { until }, Some(seq), !0);
    true
}

/// (54단계) 파일에 쓸 차례를 기다리며 잠들어요(vfs::begin_write). 기록을 기다릴 때처럼 시그널로는 깨지 않고, 끝내라는 부탁에는 깨요.
/// 돌려주는 값: 계속 기다려도 되나요?
pub fn wait_for_turn(until: u64, seq: u64) -> bool {
    wait_for_audit(until, seq)
}

/// (54단계) 파일 쓰기 차례가 넘어갔어요.
pub fn wake_turn_waiters() {
    wake_audit_waiters();
}

/// (53단계) 호스트가 커널 기록을 받아 갔어요: 기다리던 프로그램을 깨워요.
pub fn wake_audit_waiters() {
    POLL_SEQ.fetch_add(1, Ordering::SeqCst);
    if WAITERS.load(Ordering::SeqCst) == 0 {
        return;
    }
    let mut guard = SCHED.lock();
    if let Some(s) = guard.as_mut() {
        for t in s.tasks.iter_mut().filter(|t| matches!(t.state, State::WaitingForAudit { .. })) {
            wake(t);
        }
    }
}

/// 이 번호의 태스크가 아직 살아 있나요? (주인 없는 소켓을 치울 때 봐요)
pub fn task_alive(id: u64) -> bool {
    let guard = SCHED.lock();
    guard.as_ref().map_or(false, |s| s.tasks.iter().any(|t| (t.id == id || t.tgid == id) && t.state != State::Finished))
}

/// 지금 태스크의 칸을 빌려요(스케줄러 락을 쥔 채로). 도는 태스크는 목록에서 빠지지 않으니 언제나 있어요.
#[allow(clippy::mut_from_ref)]
fn me_mut(_s: &mut Scheduler) -> &mut Task {
    unsafe { &mut *CUR_PTR[cpu_id()].load(Ordering::Relaxed) }
}

/// 커널 태스크 0번이 셸을 기다릴 때 써요: pid가 끝날 때까지 기다리고 종료 코드를 돌려줘요.
/// 그런 태스크가 없으면 None. 여기도 "확인하고 잠들기"라서 인터럽트를 끈 채로 해요.
pub fn wait(pid: u64) -> Option<i64> {
    without_interrupts(|| loop {
        {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            if let Some(i) = s.exited.iter().position(|z| z.pid == pid) {
                return Some(s.exited.remove(i).code);
            }
            if pid == s.cur() || !s.tasks.iter().any(|t| t.id == pid && t.state != State::Finished) {
                return None;
            }
            sleep_current(me_mut(s), State::WaitingForExit { pid });
        }
        schedule();
        // 깨어나면 다시 확인해요(이번엔 exited 목록에 있을 거예요).
    })
}

/// (8단계) waitpid: 자식이 끝나기를 기다려 (pid, 종료 코드)를 돌려줘요. 좀비 기록은 이때 지워져요.
///   pid > 0: 그 자식만,  pid == -1: 자식 아무나
///   nohang: 끝난 자식이 아직 없으면 기다리지 않고 Ok(None) (셸이 백그라운드 작업을 치울 때 써요)
/// 기다릴 자식이 하나도 없으면 Err(NoChild).
pub fn waitpid(pid: i64, nohang: bool) -> Result<Option<(u64, i64)>, SysError> {
    match waitpid_opts(pid, if nohang { 1 } else { 0 })? {
        Some((p, WaitStatus::Exited(code))) => Ok(Some((p, code))),
        Some(_) => Ok(None),
        None => Ok(None),
    }
}

/// (19단계) waitpid가 알려 주는 것: 끝남(종료 코드), 멈춤(시그널), 다시 움직임
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WaitStatus {
    /// (48단계) 내가 ptrace로 지켜보는 태스크가 멈췄어요(시그널, 또는 SIGTRAP | 이벤트 << 8)
    Trapped(u32),
    Exited(i64),
    Stopped(u64),
    Continued,
}

/// (19단계) 옵션: 1 = WNOHANG, 2 = WUNTRACED(멈춘 자식도), 8 = WCONTINUED(다시 움직인 자식도).
/// pid: > 0 그 자식, -1 아무나, 0 내 그룹의 자식, < -1 그룹 -pid의 자식
pub fn waitpid_opts(pid: i64, options: u64) -> Result<Option<(u64, WaitStatus)>, SysError> {
    waitpid_ex(pid, options, true, false)
}

/// (34단계) waitid용: exited가 false면 끝난 자식은 보지 않아요(WEXITED 없음). nowait면 보고만 하고 그대로 둬요(WNOWAIT).
pub fn waitpid_ex(pid: i64, options: u64, exited: bool, nowait: bool) -> Result<Option<(u64, WaitStatus)>, SysError> {
    let nohang = options & 1 != 0;
    // (48단계) SIGCHLD가 아닌 시그널로 만든 자식은 __WCLONE(그것만)이나 __WALL(모두)이 있어야 보여요.
    let wanted = |cloned: bool| options & 0x4000_0000 != 0 || cloned == (options & 0x8000_0000 != 0);
    let mut slept = false;
    without_interrupts(|| loop {
        {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            // (46단계) 자다가 시그널로 깼으면 먼저 EINTR이에요. 깨는 사이에 끝난 자식을 함께 거두면, 시그널 처리기에서 wait를 빠져나가는
            // bash가 그 자식을 잃고 끝없이 기다려요. 자식이 끝나서 온 SIGCHLD는 빼요(그건 자식을 바로 돌려줘요).
            if slept && has_signal_but(me_mut(s), sig_bit(SIGCHLD)) {
                return Err(SysError::Interrupted);
            }
            let me = me_mut(s).tgid;
            let my_pgid = me_mut(s).pgid;
            let want_pgid = if pid == 0 { Some(my_pgid) } else if pid < -1 { Some(pid.unsigned_abs()) } else { None };
            // (48단계) 내가 지켜보는 것들의 멈춤과 끝
            if let Some(got) = tracing::wait_traced(s, me, pid, want_pgid, exited, nowait) {
                return Ok(Some(got));
            }
            let traced = tracing::may_wait(s, me, pid, want_pgid);
            // 멈추거나 다시 움직인 자식(프로세스의 첫 스레드에 적혀 있어요)
            if options & (2 | 8) != 0 {
                for t in s.tasks.iter_mut().filter(|t| t.id == t.tgid && t.parent == me && t.tgid != me && t.state != State::Finished && t.is_user() && wanted(t.x.proc.cloned())) {
                    let hit = if pid > 0 { t.tgid == pid as u64 } else { want_pgid.is_none_or(|g| t.pgid == g) };
                    if !hit || t.stop_report == 0 || t.x.trace.tracer == me {
                        continue;
                    }
                    if t.stop_report == 0xffff && options & 8 != 0 {
                        if !nowait {
                            t.stop_report = 0;
                        }
                        return Ok(Some((t.tgid, WaitStatus::Continued)));
                    }
                    if t.stop_report != 0xffff && options & 2 != 0 {
                        let sig = t.stop_report as u64;
                        if !nowait {
                            t.stop_report = 0;
                        }
                        return Ok(Some((t.tgid, WaitStatus::Stopped(sig))));
                    }
                }
            }
            // 그룹으로 고르면, 그 그룹에 있던(지금 그 그룹인) 자식만. 좀비는 그룹을 기억하지 않아서 "아무나"로 봐요.
            let pid = if pid > 0 { pid } else { -1 };
            let alive_in_group = |s: &Scheduler| {
                s.tasks.iter().any(|t| t.parent == me && t.tgid != me && t.state != State::Finished && wanted(t.x.proc.cloned()) && want_pgid.is_none_or(|g| t.pgid == g))
            };
            if want_pgid.is_some() && !traced && !alive_in_group(s) && !s.exited.iter().any(|z| z.parent == me && wanted(z.cloned)) {
                return Err(SysError::NoChild);
            }
            let mine = |p: u64| pid == -1 || p == pid as u64;
            if let Some(i) = s.exited.iter().position(|z| z.parent == me && mine(z.pid) && wanted(z.cloned)).filter(|_| exited) {
                if nowait {
                    return Ok(Some((s.exited[i].pid, WaitStatus::Exited(s.exited[i].code))));
                }
                crate::undo::reaped(); // (50단계)
                let z = s.exited.remove(i);
                return Ok(Some((z.pid, WaitStatus::Exited(z.code))));
            }
            let alive = traced || s.tasks.iter().any(|t| t.parent == me && t.tgid != me && t.state != State::Finished && mine(t.tgid) && wanted(t.x.proc.cloned()));
            if !alive {
                return Err(SysError::NoChild);
            }
            if nohang {
                return Ok(None);
            }
            if has_signal(me_mut(s)) {
                return Err(SysError::Interrupted);
            }
            let state = if pid == -1 { State::WaitingForChild } else { State::WaitingForExit { pid: pid as u64 } };
            sleep_current(me_mut(s), state);
            slept = true;
        }
        schedule();
    })
}

// ---- (48단계) POSIX 타이머, pidfd, vfork가 쓰는 것들 ------------------------------------------------

/// 지금 태스크의 타이머 묶음을 락 없이 봐요(타이머 인터럽트의 CPU 시간 세기).
pub fn with_timers(f: impl FnOnce(&crate::ptimer::State)) {
    with_current_unlocked(|t| f(&t.x.timers))
}

/// 울린 타이머의 시그널들을 보내요. 무시돼서 줄에 서지 않은 것은 다음 울림을 바로 이어 가게 해요.
fn send_timers(s: &mut Scheduler, fires: Vec<crate::ptimer::Fire>) {
    for f in fires {
        match f.tid {
            Some(tid) => post(s, tid, f.sig, f.info),
            None => post_process(s, f.tgid, f.sig, f.info),
        };
        if crate::ptimer::is_timer(&f.info) && !s.tasks.iter().any(|t| t.tgid == f.tgid && t.state != State::Finished && crate::signal::has_timer(t, f.info.addr)) {
            crate::ptimer::not_queued(&s.tasks, &f);
        }
    }
}

/// siginfo를 실은 시그널(rt_sigqueueinfo, rt_tgsigqueueinfo, pidfd_send_signal). tid가 있으면 tgid의 그 스레드에게.
/// kill과 같은 권한 규칙(같은 사용자나 root, 정책 안이면 같은 세션)이에요. 실시간 시그널 줄이 꽉 찼으면 EAGAIN.
/// 돌려주는 값: 지금 프로세스가 그 때문에 끝나야 하나요?
pub fn queue_signal(tgid: u64, tid: Option<u64>, sig: u64, info: crate::task::SigInfo) -> Result<bool, SysError> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let alive = |t: &Task| t.state != State::Finished && t.is_user();
    let target = match tid {
        Some(tid) => s.tasks.iter().find(|t| alive(t) && t.id == tid && t.tgid == tgid),
        // kill처럼 스레드 번호로 불러도 그 프로세스가 받아요.
        None => s.tasks.iter().find(|t| alive(t) && (t.tgid == tgid || t.id == tgid)),
    }
    .ok_or(SysError::NoProcess)?;
    let me = s.tasks.iter().find(|t| t.id == s.cur()).ok_or(SysError::NoProcess)?;
    if target.tgid != me.tgid && !may_signal_task(me, target, sig) {
        return Err(SysError::Perm);
    }
    if sig == 0 {
        return Ok(false);
    }
    let group = target.tgid;
    if sig >= 32 && s.tasks.iter().any(|t| t.tgid == group && tid.is_none_or(|x| x == t.id) && t.x.rtq.len() >= crate::signal::RT_QUEUE_MAX) {
        return Err(SysError::Again);
    }
    match tid {
        Some(tid) => post(s, tid, sig, info),
        None => post_process(s, group, sig, info),
    };
    Ok(current_doomed(s))
}

/// pidfd_open: 이 번호로 pidfd를 만들어도 되나요? 살아 있는 프로세스나 아직 안 거둔 좀비여야 해요(스레드 번호는 EINVAL).
/// 정책 안이면 같은 세션 안의 프로세스만.
pub fn pidfd_target(pid: u64) -> Result<(), SysError> {
    let guard = SCHED.lock();
    let s = guard.as_ref().unwrap();
    let me = s.tasks.iter().find(|t| t.id == s.cur()).ok_or(SysError::NoProcess)?;
    let mut users = s.tasks.iter().filter(|t| t.state != State::Finished && t.is_user());
    if let Some(t) = users.clone().find(|t| t.tgid == pid) {
        return if crate::policy::in_scope(&me.cred.policy, &t.cred.policy) { Ok(()) } else { Err(SysError::Perm) };
    }
    if users.any(|t| t.id == pid) {
        return Err(SysError::Invalid);
    }
    if s.exited.iter().any(|z| z.pid == pid && (me.cred.policy.is_none() || z.parent == me.tgid)) {
        return Ok(());
    }
    Err(SysError::NoProcess)
}

/// 아직 아무도 거두지 않은 좀비인가요?
pub fn is_zombie(pid: u64) -> bool {
    SCHED.lock().as_ref().unwrap().exited.iter().any(|z| z.pid == pid)
}

/// pidfd_getfd: 프로세스 tgid의 파일 번호표. 들여다볼 권한(ptrace와 같은 규칙)을 여기서 봐요.
pub fn files_of(tgid: u64) -> Result<crate::task::Files, SysError> {
    let guard = SCHED.lock();
    let s = guard.as_ref().unwrap();
    let me = s.tasks.iter().find(|t| t.id == s.cur()).ok_or(SysError::NoProcess)?;
    let t = s.tasks.iter().find(|t| t.tgid == tgid && t.state != State::Finished && t.is_user()).ok_or(SysError::NoProcess)?;
    if t.tgid != me.tgid && !crate::ptrace::may_access(&me.cred, t) {
        return Err(SysError::Perm);
    }
    Ok(t.files.clone())
}

/// 프로세스가 끝났어요: pidfd를 poll·epoll로 기다리는 태스크들을 깨워요.
fn wake_pidfds(s: &mut Scheduler) {
    if !crate::pidfd::in_use() {
        return;
    }
    POLL_SEQ.fetch_add(1, Ordering::SeqCst);
    for t in s.tasks.iter_mut().filter(|t| matches!(t.state, State::WaitingForPoll { .. })) {
        wake(t);
    }
}

/// vfork한 부모: 자식이 exec하거나 끝날 때까지 자요. 시그널로는 안 깨고, 끝내기(SIGKILL, exit_group)만 깨워요.
pub fn wait_vfork(v: &crate::pidfd::Vfork) {
    without_interrupts(|| loop {
        {
            let mut guard = SCHED.lock();
            let t = me_mut(guard.as_mut().unwrap());
            if v.done.load(Ordering::SeqCst) || t.exiting.is_some() || t.state == State::Finished {
                return;
            }
            sleep_current(t, State::WaitingForVfork { id: v.id });
        }
        schedule();
    })
}

fn wake_vfork(s: &mut Scheduler, v: &crate::pidfd::Vfork) {
    v.done.store(true, Ordering::SeqCst);
    for t in s.tasks.iter_mut().filter(|t| t.state == State::WaitingForVfork { id: v.id }) {
        wake(t);
    }
}

/// exec가 새 프로그램으로 바꿨어요: vfork로 기다리던 부모를 놓아줘요.
pub fn vfork_done() {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    if let Some(v) = me_mut(s).x.proc.take_vfork() {
        wake_vfork(s, &v);
    }
}

/// (48단계) 지금 태스크의 compat 깃발(ptrace, seccomp)을 락 없이 봐요. 0이면 시스템 호출 길에서 할 일이 없어요.
pub fn current_hot() -> u32 {
    with_current_unlocked(|t| t.x.hot.load(Ordering::Relaxed))
}

/// (48단계) 지금 태스크의 seccomp 상태와 거르개를 락 없이 봐요. 까닭은 seccomp.rs 맨 위에 있어요.
pub fn current_seccomp() -> (u8, *const crate::seccomp::Filter) {
    with_current_unlocked(|t| t.x.sec.fast())
}

/// (48단계) 지금 프로세스의 살아 있는 스레드 모두를 락 한 번 안에서 봐요. 첫 인자는 지금 스레드 번호예요.
pub fn with_members<R>(f: impl FnOnce(u64, &mut [&mut Task]) -> R) -> R {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let me = s.cur();
    let tgid = s.tasks.iter().find(|t| t.id == me).map_or(me, |t| t.tgid);
    let mut list: Vec<&mut Task> = s.tasks.iter_mut().filter(|t| t.tgid == tgid && t.state != State::Finished).map(|t| &mut **t).collect();
    f(me, &mut list)
}

/// (48단계) 커널이 정한 설명을 실은 시그널을 프로세스에게(mq_notify). 이미 끝났으면 아무 일도 없어요.
pub fn post_info(tgid: u64, sig: u64, info: crate::task::SigInfo) {
    let mut guard = SCHED.lock();
    if let Some(s) = guard.as_mut() {
        let _ = post_process(s, tgid, sig, info);
    }
}

/// (48단계) 지금 태스크의 이름 공간을 락 없이 봐요(자기 자신만 바꿔요). 스케줄러가 켜진 뒤에만 불러요.
pub fn with_ns<R>(f: impl FnOnce(&crate::ns::State) -> R) -> R {
    with_current_unlocked(|t| f(&t.x.ns))
}

/// (48단계) unshare(CLONE_FILES): 다른 스레드와 함께 쓰던 파일 표를 내 것으로 베껴요.
pub fn unshare_files() {
    let shared = with_current(|t| t.files.clone());
    // 태스크, CPU별 사본, shared 셋보다 많이 가리키고 있으면 함께 쓰는 표예요. 아니어도 베끼는 건 해가 없어요.
    let own = crate::task::new_files_from(shared.lock().clone());
    let old = without_interrupts(|| {
        let a = with_current(|t| core::mem::replace(&mut t.files, own.clone()));
        let b = unsafe { (*CPU_FILES[cpu_id()].files.get()).replace(own) };
        (a, b)
    });
    drop(old);
    drop(shared);
}

/// 지금 프로세스를 끝내요(리눅스의 exit_group). 다시는 돌아오지 않아요.
/// 자기 스택과 주소 공간은 자기가 지울 수 없어요(지금 그 위에서 실행 중이니까요).
/// 다른 태스크로 넘어간 뒤 스케줄러가 대신 지워 줘요.
/// (13단계) 스레드가 여럿이면 다른 스레드들에게도 끝내 달라고 알려요(kill_group). 프로세스의 종료 코드(좀비)는
/// 마지막 스레드가 끝날 때 남아요.
pub fn exit_current(code: i64) -> ! {
    crate::ptrace::exit_event(code); // (48단계)
    crate::sysmisc::exit_robust(); // (48단계) 쥐고 있던 robust 잠금
    without_interrupts(|| {
        // (8단계) 파일 디스크립터는 지금 바로 닫아요(스케줄러 락 밖에서).
        // 파이프의 쓰는 쪽이면 이때 읽는 쪽이 EOF를 받아요.
        // (13단계) 표는 스레드들이 함께 쓰지만, 프로세스 전체가 끝나니 표를 통째로 비워요.
        let table = {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            let tgid = me_mut(s).tgid;
            if live_members(s, tgid) > 1 {
                kill_group(s, tgid, code);
            }
            me_mut(s).files.clone()
        };
        let fds = core::mem::take(&mut table.lock().fds);
        drop(fds);
        drop(table);
        crate::fsmisc::process_gone(current_tgid()); // (48단계) fcntl 잠금을 모두 풀어요.
        {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            let id = s.cur();
            finish(s, id, code);
        }
        schedule();
    });
    unreachable!("finished task was scheduled again");
}

/// (13단계) 스레드 하나만 끝내요(리눅스의 exit, pthread_exit이 불러요). 마지막 스레드면 프로세스가 끝나요.
/// clear_child_tid가 있으면 그 u32를 0으로 쓰고 futex로 기다리던 스레드(pthread_join)를 깨워요.
pub fn exit_thread(code: i64) -> ! {
    crate::ptrace::exit_event(code); // (48단계)
    crate::sysmisc::exit_robust(); // (48단계)
    without_interrupts(|| {
        let (others, ctid, l4) = {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            let t = me_mut(s);
            let (tgid, ctid, l4) = (t.tgid, t.clear_child_tid, t.l4());
            (live_members(s, tgid) > 1, ctid, l4)
        };
        if !others {
            exit_current(code);
        }
        if ctid != 0 {
            if let Ok(b) = crate::syscall::user_bytes_mut(ctid, 4) {
                b.copy_from_slice(&0u32.to_le_bytes());
                futex_wake(l4, ctid, 1);
            }
        }
        {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            let id = s.cur();
            finish(s, id, code);
        }
        after_finish(current_tgid());
        schedule();
    });
    unreachable!("finished thread was scheduled again");
}

/// (48단계) 이 프로세스의 ITIMER_REAL(alarm, setitimer): (울릴 틱, 반복 간격). 어느 스레드가 걸었든 하나예요.
pub fn real_timer() -> (u64, u64) {
    let mut found = (0, 0);
    with_group(|t| {
        if t.alarm_at != 0 {
            found = (t.alarm_at, t.alarm_interval);
        }
    });
    found
}

/// 앞서 건 것은 사라져요. at이 0이면 끄기만 해요.
pub fn set_real_timer(at: u64, interval: u64) {
    with_group(|t| (t.alarm_at, t.alarm_interval) = (0, 0));
    with_current(|t| (t.alarm_at, t.alarm_interval) = (at, interval));
    note_deadline(at);
}

/// 스레드 하나만 끝나요: 그 스레드에 적힌 ITIMER_REAL을 남은 스레드에게 넘겨요.
fn pass_alarm(s: &mut Scheduler, from: u64, tgid: u64) {
    let Some(t) = s.tasks.iter_mut().find(|t| t.id == from && t.alarm_at != 0) else { return };
    let timer = core::mem::take(&mut t.alarm_at);
    let interval = t.alarm_interval;
    if let Some(o) = s.tasks.iter_mut().find(|t| t.tgid == tgid && t.state != State::Finished) {
        (o.alarm_at, o.alarm_interval) = (timer, interval);
        note_deadline(timer);
    }
}

/// (48단계) 프로세스의 마지막 스레드가 exit_current를 지나지 않고 끝났을 때(남이 보낸 SIGKILL 등): fcntl 잠금을 풀어요.
/// 잠금 표의 락은 스케줄러 락보다 순위가 낮아서 finish 안에서는 못 해요.
fn after_finish(tgid: u64) {
    if crate::fsmisc::any_locks() && !tgid_alive(tgid) {
        crate::fsmisc::process_gone(tgid);
    }
}

/// (13단계) 프로세스가 끝나는 중이라 이 스레드가 사용자 모드로 돌아가지 않고 끝나요(signal::deliver가 불러요).
pub fn exit_if_dying() {
    // (15단계) 지난번 확인 뒤로 아무 일도 없었으면 락 없이 끝내요.
    if without_interrupts(current_quiet) {
        return;
    }
    // 흔한 경우(아무 일 없음)는 락 한 번으로 끝내요.
    let (finished, exiting) = with_current(|t| (t.state == State::Finished, t.exiting));
    // (14단계) 다른 CPU가 이 태스크를 이미 끝냈으면(Finished) 바로 비켜요.
    if finished {
        without_interrupts(schedule);
        unreachable!("finished task was scheduled again");
    }
    if exiting.is_none() {
        return;
    }
    let code = with_current(|t| t.exiting);
    if let Some(code) = code {
        crate::sysmisc::exit_robust(); // (48단계)
        without_interrupts(|| {
            {
                let mut guard = SCHED.lock();
                let s = guard.as_mut().unwrap();
                let id = s.cur();
                finish(s, id, code);
            }
            after_finish(current_tgid());
            schedule();
        });
        unreachable!("dying thread was scheduled again");
    }
}

/// (13단계) exec 직전: 같은 프로세스의 다른 스레드를 그 자리에서 끝내요(새 프로그램에는 스레드가 하나뿐이에요).
pub fn kill_other_threads() {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let me = s.cur();
    let tgid = me_mut(s).tgid;
    let mut ids = Vec::new();
    for t in s.tasks.iter_mut().filter(|t| t.tgid == tgid && t.id != me && t.state != State::Finished) {
        serial_println!("[sched] #{} {} exec 때문에 스레드 끝남", t.id, t.name);
        t.state = State::Finished;
        let _ = crate::ptimer::thread_gone(t); // (48단계) 쓴 CPU 시간은 남겨요(타이머는 exec가 곧 지워요).
        // (16단계) 줄에서 빼고, 다른 CPU에서 돌고 있으면 그 CPU가 곧 비키게 해요(IPI는 deactivate가 보내요).
        deactivate(t);
        ids.push(t.id);
    }
    for id in &ids {
        tracing::on_exit(s, *id, 0); // (48단계)
        pass_alarm(s, *id, tgid);
    }
    if !ids.is_empty() {
        attention();
        MAYBE_DEAD.store(true, Ordering::Relaxed);
    }
}

// ---- (13단계) futex ---------------------------------------------------------------

/// futex WAIT로 잠들어요. 부르는 쪽이 인터럽트를 끈 채로 "값이 아직 그대로"를 확인한 뒤 불러요.
/// 돌려주는 값: WAKE가 깨웠으면 true(시간이 다 됐거나 시그널이 깨웠으면 false).
pub fn futex_sleep(l4: u64, addr: u64, until: u64) -> bool {
    with_current(|t| t.futex_woken = false);
    block_current(State::WaitingForFutex { l4, addr, until });
    with_current(|t| core::mem::take(&mut t.futex_woken))
}

/// 주소 공간 l4의 addr에서 기다리는 스레드를 n개까지 깨워요. 깨운 수를 돌려줘요.
pub fn futex_wake(l4: u64, addr: u64, n: u64) -> u64 {
    let mut guard = SCHED.lock();
    let Some(s) = guard.as_mut() else { return 0 };
    let mut woken = 0;
    for t in s.tasks.iter_mut() {
        if woken >= n {
            break;
        }
        if let State::WaitingForFutex { l4: tl4, addr: ta, .. } = t.state {
            if tl4 == l4 && ta == addr {
                t.futex_woken = true;
                wake(t);
                woken += 1;
            }
        }
    }
    woken
}

/// FUTEX_REQUEUE: addr에서 기다리는 스레드를 wake개 깨우고, 그다음 move개는 깨우지 않고 addr2로 옮겨요.
/// (pthread_cond_broadcast가 써요: 모두 깨우면 한꺼번에 뮤텍스로 몰려드니, 하나만 깨우고 나머지는 뮤텍스 줄로 옮겨요.)
/// (깨운 수, 옮긴 수)를 돌려줘요.
pub fn futex_requeue(l4: u64, addr: u64, wake_n: u64, l4b: u64, addr2: u64, mv: u64) -> (u64, u64) {
    let mut guard = SCHED.lock();
    let Some(s) = guard.as_mut() else { return (0, 0) };
    let (mut woken, mut moved) = (0, 0);
    for t in s.tasks.iter_mut() {
        if let State::WaitingForFutex { l4: tl4, addr: ta, until } = t.state {
            if tl4 == l4 && ta == addr {
                if woken < wake_n {
                    t.futex_woken = true;
                    wake(t);
                    woken += 1;
                } else if moved < mv {
                    t.state = State::WaitingForFutex { l4: l4b, addr: addr2, until };
                    moved += 1;
                } else {
                    break;
                }
            }
        }
    }
    (woken, moved)
}

/// 지금 태스크의 화면 칸 번호. 처음 부르면 빈 칸을 하나 줘요. 다 차 있으면 None.
pub fn current_panel() -> Option<usize> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    if let Some(p) = me_mut(s).panel {
        return Some(p);
    }
    let free = (0..PANELS).find(|p| s.tasks.iter().all(|t| t.panel != Some(*p)))?;
    me_mut(s).panel = Some(free);
    Some(free)
}

fn block_current(state: State) {
    block_current_seq(state, None, !0);
}

/// (15단계) 잠들기. 큰 커널 잠금이 없으니 "조건 확인"과 "잠들기" 사이에 다른 CPU가 조건을 바꾸고 깨울 수 있어요.
/// 그래서 깨우는 쪽은 (데이터를 바꾼 뒤) POLL_SEQ를 올리고 나서 스케줄러 락을 잡고, 잠드는 쪽은 스케줄러 락
/// 안에서 POLL_SEQ가 확인 전에 읽은 값(seq) 그대로일 때만 잠들어요. 둘 중 하나는 반드시 상대를 봐요.
/// 시그널도 마찬가지예요: 잠들기 직전에 처리할 시그널이 와 있으면 잠들지 않아요(깨어난 쪽이 EINTR을 봐요).
fn block_current_seq(state: State, seq: Option<u64>, net_mask: u64) {
    without_interrupts(|| {
        let counted = seq.is_some();
        {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            if counted {
                WAITERS.fetch_add(1, Ordering::SeqCst);
                if POLL_SEQ.load(Ordering::SeqCst) != seq.unwrap() {
                    WAITERS.fetch_sub(1, Ordering::SeqCst);
                    return;
                }
            }
            let t = me_mut(s);
            let dying = matches!(state, State::WaitingForAudit { .. }) && t.exiting.is_some();
            if dying || interruptible(state) && t.is_user() && has_signal(t) {
                if counted {
                    WAITERS.fetch_sub(1, Ordering::SeqCst);
                }
                return;
            }
            t.net_mask = net_mask;
            sleep_current(t, state);
        }
        schedule();
        if counted {
            WAITERS.fetch_sub(1, Ordering::SeqCst);
        }
    });
}

// ---- (16단계) 시각이 정해진 일(잠 깨기, alarm, 끝나지 않는 스레드) -------------------------------

/// 가장 이른 "시각이 정해진 일"의 틱. 이 시각 전에는 타이머가 스케줄러 락을 잡고 목록을 돌지 않아요.
/// 잠들 때(note_deadline), alarm을 정할 때 앞당겨지고, 목록을 돌 때 다시 계산돼요.
static NEXT_DUE: AtomicU64 = AtomicU64::new(0);
/// (33단계) RLIMIT_CPU를 볼 때가 됐어요(tick_current가 켜요).
static CPU_CHECK: AtomicBool = AtomicBool::new(false);

/// 이 시각(틱)에 할 일이 생겼어요.
pub fn note_deadline(tick: u64) {
    if tick != 0 {
        NEXT_DUE.fetch_min(tick, Ordering::SeqCst);
    }
}

fn state_deadline(state: State) -> Option<u64> {
    match state {
        State::Sleeping { until } | State::WaitingForNic { until } | State::WaitingForPoll { until } | State::WaitingForAudit { until } => Some(until),
        State::WaitingForNet { until } if until != 0 => Some(until),
        State::WaitingForFutex { until, .. } => Some(until),
        _ => None,
    }
}

/// 타이머 인터럽트 처리 함수가 CPU 0에서 매번 불러요(인터럽트는 꺼져 있어요).
pub fn on_timer_tick(now: u64) {
    crate::nic::doorbell();
    crate::anonfd::on_tick(now); // (34단계) timerfd 깨우기
    if now >= NEXT_DUE.load(Ordering::SeqCst) || CPU_CHECK.swap(false, Ordering::Relaxed) || crate::ptimer::cpu_armed() {
        timed_events(now);
    }
    tick_current(cpu_id());
}

/// 시각이 된 일들을 해요: 잠 깨우기, SIGALRM, 끝나지 않는 스레드 끝내기. 다음 시각도 다시 계산해요.
fn timed_events(now: u64) {
    let mut guard = SCHED.lock();
    let Some(s) = guard.as_mut() else { return };
    // 먼저 "없음"으로 두고 목록을 돌며 다시 채워요. 그사이 다른 CPU가 note_deadline을 불러도 fetch_min이라 남아요.
    NEXT_DUE.store(u64::MAX, Ordering::SeqCst);
    let mut alarms = Vec::new();
    let mut stuck = Vec::new();
    for t in s.tasks.iter_mut() {
        if let Some(until) = state_deadline(t.state) {
            if now >= until {
                wake(t);
            } else {
                note_deadline(until);
            }
        }
        // (13단계) 끝내 달라고 한 지 1초가 넘었는데 아직 잠들어 있는 스레드: 깨워도 다시 잠드는 곳에 있나 봐요.
        // 그 자리에서 끝내요(그 스레드가 쥐고 있던 것은 못 풀 수도 있어요. 로그에 남겨요).
        if t.exiting.is_some() && t.state != State::Finished {
            if !matches!(t.state, State::Ready | State::Running) && now.saturating_sub(t.exiting_since) > STUCK_TICKS {
                stuck.push(t.id);
            } else {
                note_deadline(t.exiting_since + STUCK_TICKS + 1);
            }
        }
        // (12단계) alarm/setitimer 시각이 됐어요: SIGALRM. 반복 간격이 있으면 다음 시각을 정해요.
        if t.alarm_at != 0 && t.state != State::Finished {
            if now >= t.alarm_at {
                t.alarm_at = if t.alarm_interval != 0 { now.saturating_add(t.alarm_interval) } else { 0 };
                alarms.push(t.id);
            }
            note_deadline(t.alarm_at);
        }
    }
    for id in stuck {
        serial_println!("[sched] #{} 끝나지 않고 잠들어 있어서 대신 끝내요", id);
        finish(s, id, 0);
    }
    // (33단계) RLIMIT_CPU: 프로세스가 쓴 CPU 시간(모든 스레드의 합, 초)이 soft를 넘으면 SIGXCPU(넘은 뒤 1초마다),
    // hard를 넘으면 SIGKILL.
    let mut cpu_sigs: Vec<(u64, u64)> = Vec::new();
    let mut seen: Vec<u64> = Vec::new();
    for t in s.tasks.iter() {
        let lim = t.rlimits[crate::rlimit::CPU];
        if lim.cur == crate::rlimit::INFINITY || !t.is_user() || t.state == State::Finished || seen.contains(&t.tgid) {
            continue;
        }
        seen.push(t.tgid);
        let ticks: u64 = s.tasks.iter().filter(|o| o.tgid == t.tgid).map(|o| o.cpu_ticks.load(Ordering::Relaxed)).sum();
        let secs = ticks / crate::pic::TIMER_HZ as u64;
        if lim.max != crate::rlimit::INFINITY && secs >= lim.max {
            cpu_sigs.push((t.tgid, SIGKILL));
        } else if secs >= lim.cur && secs > t.cpu_warned {
            cpu_sigs.push((t.tgid, crate::rlimit::SIGXCPU));
        }
    }
    for &(tgid, sig) in &cpu_sigs {
        let secs = s.tasks.iter().filter(|o| o.tgid == tgid).map(|o| o.cpu_ticks.load(Ordering::Relaxed)).sum::<u64>() / crate::pic::TIMER_HZ as u64;
        for t in s.tasks.iter_mut().filter(|t| t.tgid == tgid) {
            t.cpu_warned = secs;
        }
        serial_println!("[sched] #{} CPU 시간 한도({}초)를 넘었어요: 시그널 {}", tgid, secs, sig);
        post_process(s, tgid, sig, crate::task::SigInfo { code: 0x80, ..Default::default() });
    }
    for id in alarms {
        // (13단계) alarm은 프로세스에게 가요.
        let tgid = s.tasks.iter().find(|t| t.id == id).map_or(id, |t| t.tgid);
        post_process(s, tgid, SIGALRM, crate::task::SigInfo { code: 0x80, ..Default::default() });
    }
    // (48단계) POSIX 타이머와 ITIMER_VIRTUAL·PROF
    let fires = crate::ptimer::due(&s.tasks);
    send_timers(s, fires);
    // 지금 태스크가 끝났으면 tick_current가 on_rq가 꺼진 걸 보고 바꿔요.
}

// ---- 태스크 바꾸기 --------------------------------------------------------------------

/// 다음 태스크를 골라 전환해요. 반드시 인터럽트가 꺼진 상태에서 불러야 해요.
///
/// (15단계) 큰 커널 잠금은 CPU가 아니라 태스크 몫이에요. 바꾸기 전에 이 태스크가 쥔 만큼 내놓고,
/// 다시 돌게 되면 그만큼 다시 잡아요.
///
/// (16단계) 스케줄러 락은 잡지 않아요. 자기 CPU의 실행 대기열 락만 잡고, 그 락을 쥔 채로 새 태스크로 건너가요
/// (건너간 쪽의 finish_switch가 풀어요). 그래야 옛 태스크의 레지스터를 다 저장하기 전에 다른 CPU가 그 태스크를
/// 데려가는 일이 없어요. 고르는 순서:
///   1. 내 줄 맨 앞
///   2. 내 줄이 비었으면 다른 CPU 줄에서 훔쳐 오기(놀게 될 때는 1개 이상, 지금 태스크가 더 돌 수 있을 때는 2개 이상 선 줄)
///   3. 지금 태스크가 더 돌 수 있으면 그대로, 아니면 idle
fn schedule() {
    unsafe { core::arch::asm!("cli", options(nomem, nostack)) };
    // (17단계) 이 CPU가 쌓아 둔 보낼 패킷을 카드에 알려요. 시스템 호출마다 알리지 않고 태스크가 잠들거나
    // 바뀔 때 한 번에 알려서, QEMU로 빠져나가는 비싼 TDT 쓰기를 줄여요.
    crate::nic::doorbell();
    // 1. 끝난 태스크를 치워요(어느 CPU 위에도, 어느 줄에도 없는 것만). 목록에서 빼는 것만 락 안에서 하고,
    //    주소 공간과 열린 파일 정리는 락 밖에서 해요(오래 걸리고, 파이프를 닫으면 스케줄러 락을 또 잡거든요).
    if MAYBE_DEAD.load(Ordering::Relaxed) {
        let dead = {
            let mut guard = SCHED.lock();
            reap(guard.as_mut().unwrap())
        };
        cleanup(dead);
    }

    // 2. 이 태스크가 쥔 큰 커널 잠금을 내놔요.
    let depth = crate::smp::bkl_switch_out();

    let cpu = cpu_id();
    let mut rq = RQ[cpu].lock();
    rq.slice_used = 0;
    let prev = rq.curr;
    let prev_t = unsafe { prev.get() };
    let prev_runnable = prev != rq.idle && prev_t.on_rq;

    // 3. 다음 태스크 고르기
    let mut next = rq.queue.pop_front();
    if next.is_some() {
        QLEN[cpu].store(rq.queue.len(), Ordering::Relaxed);
    } else {
        let min_len = if prev_runnable { 2 } else { 1 };
        next = steal(cpu, min_len);
        if next.is_some() {
            if prev_runnable { &STATS.pulls } else { &STATS.steals }.fetch_add(1, Ordering::Relaxed);
        }
    }
    let next = match next {
        Some(n) => {
            if prev_runnable {
                // 지금 태스크는 줄 끝으로. 놀고 있는 CPU가 있으면 데려가게 해요.
                push(&mut rq, cpu, prev);
                mark_kick();
            }
            n
        }
        None if prev_runnable => prev,
        None => rq.idle,
    };
    if next == prev {
        drop(rq);
        kick_if_marked();
        crate::smp::bkl_switch_in(depth);
        return;
    }

    // 4. 바꿔 끼우기
    let next_t = unsafe { next.get() };
    rq.curr = next;
    next_t.on_cpu.store(true, Ordering::Relaxed);
    next_t.cpu.store(cpu, Ordering::Relaxed);
    CURRENT[cpu].store(next_t.id, Ordering::Relaxed);
    CUR_PTR[cpu].store(next.0, Ordering::Relaxed);
    IDLE_NOW[cpu].store(next == rq.idle, Ordering::Relaxed);
    SWITCH_PREV[cpu].store(prev.0, Ordering::Relaxed);
    QUIET[cpu].store(0, Ordering::Relaxed);
    // (15단계) 이 CPU의 "지금 태스크의 파일 표" 사본을 바꿔 끼워요. 옛것은 락을 푼 뒤(finish_switch) 버려요.
    unsafe {
        let slot = &mut *CPU_FILES[cpu].files.get();
        let old = core::mem::replace(slot, Some(next_t.files.clone()));
        *CPU_FILES[cpu].drop_later.get() = old;
    }
    SWITCHES.fetch_add(1, Ordering::Relaxed);
    STATS.switches[cpu].fetch_add(1, Ordering::Relaxed);

    // 5. (4단계) 사용자 프로세스라면, 사용자 모드에서 커널로 들어올 때 쓸 스택을 알려 줘요.
    if let (true, Some(kstack)) = (next_t.is_user(), next_t.kstack.as_ref()) {
        gdt::set_kernel_stack(kstack.top());
    }
    let new_l4 = next_t.l4();
    // (11단계) 부동소수점/SSE 레지스터와 FS 기준 주소를 바꿔 끼워요.
    if prev_t.is_user() {
        crate::task::save_fpu(&mut prev_t.fpu);
    }
    if let Some(user) = next_t.user.as_ref() {
        crate::task::load_fpu(&next_t.fpu);
        crate::task::write_fs_base(user.fs_base);
    }
    let old_rsp = &mut prev_t.rsp as *mut u64;
    let new_rsp = next_t.rsp;
    // 줄 락은 쥔 채로 건너가요. 건너간 쪽(아래의 finish_switch나 task_start)이 풀어요.
    core::mem::forget(rq);
    // 6. (4단계) 주소 공간을 바꿔요. 같은 주소 공간이면(커널 태스크끼리) 그대로 둬요.
    if memory::current_l4() != new_l4 {
        unsafe { memory::switch_l4(new_l4) };
    }
    unsafe { switch_context(old_rsp, new_rsp) };
    // 누군가 이 태스크로 다시 건너왔어요(다른 CPU일 수도 있어요). 건너온 쪽이 쥐고 온 줄 락을 풀어요.
    finish_switch();
    crate::smp::bkl_switch_in(depth);
}

/// (15단계) 태스크를 바꾼 직후, 새 태스크 쪽에서 불러요: 옛 태스크가 쥐고 건너온 락을 풀어요.
/// 새로 만든 태스크는 schedule() 안이 아니라 task_start에서 처음 돌기 시작하니 거기서도 불러요.
/// (16단계) 풀기 전에 비켜 준 태스크의 on_cpu를 꺼요. 이제 그 태스크의 레지스터가 스택에 다 저장됐으니,
/// 다른 CPU가 데려가도 돼요.
pub fn finish_switch() {
    let cpu = cpu_id();
    let prev = SWITCH_PREV[cpu].swap(core::ptr::null_mut(), Ordering::Relaxed);
    if !prev.is_null() {
        unsafe { (*prev).on_cpu.store(false, Ordering::Release) };
    }
    unsafe { RQ[cpu].unlock_handoff() };
    // (15단계) 바꿔 끼우고 남은 옛 파일 표 사본은 락 밖에서 버려요(마지막 사본이면 파일이 닫히며 누군가를 깨울 수 있어요).
    let old = unsafe { (*CPU_FILES[cpu].drop_later.get()).take() };
    drop(old);
    kick_if_marked();
}

/// (15단계) CPU마다 "지금 돌고 있는 태스크의 파일 표" 사본. 문맥 전환 때만 바뀌고, 그 CPU 자신만 읽어요
/// (인터럽트를 끈 채로). 덕분에 read/write마다 스케줄러 락을 잡고 태스크를 찾지 않아도 돼요.
struct CpuFiles {
    files: core::cell::UnsafeCell<Option<crate::task::Files>>,
    drop_later: core::cell::UnsafeCell<Option<crate::task::Files>>,
}
unsafe impl Sync for CpuFiles {}
static CPU_FILES: [CpuFiles; MAX_CPUS] = [const {
    CpuFiles { files: core::cell::UnsafeCell::new(None), drop_later: core::cell::UnsafeCell::new(None) }
}; MAX_CPUS];

/// (15단계) "누군가 시그널을 보냈거나, 끝내라고 했거나, 시그널 마스크를 바꿨다"는 세대 번호.
/// 그런 일이 생길 때마다 1씩 올라요. 시스템 호출이 끝날 때마다 스케줄러 락을 잡고 "나한테 온 시그널 있나?"를
/// 확인하던 것을, 마지막으로 확인한 뒤 이 번호가 그대로면 건너뛰어요.
static ATTN: AtomicU64 = AtomicU64::new(0);
/// CPU마다 "지금 태스크는 ATTN이 이 값(+1)일 때 확인했고 할 일이 없었다". 0이면 모름. 문맥 전환 때 0으로.
static QUIET: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

pub fn attention() {
    ATTN.fetch_add(1, Ordering::SeqCst);
}

/// 인터럽트를 끈 채로 불러요. 지난번 확인 뒤로 아무 일도 없었으면 true.
pub fn current_quiet() -> bool {
    let q = QUIET[cpu_id()].load(Ordering::Relaxed);
    q != 0 && q - 1 == ATTN.load(Ordering::SeqCst)
}

/// 확인을 시작하기 전에 읽어 두는 세대 번호
pub fn attention_snapshot() -> u64 {
    ATTN.load(Ordering::SeqCst)
}

/// 확인해 보니 할 일이 없었다고 적어 둬요(확인 전에 읽은 세대 번호로).
pub fn mark_quiet(gen: u64) {
    QUIET[cpu_id()].store(gen + 1, Ordering::Relaxed);
}

/// (15단계) 지금 태스크의 파일 표. 스케줄러 락 없이 CPU별 사본에서 꺼내요(없으면 예전처럼 찾아요).
pub fn current_files() -> crate::task::Files {
    let cached = without_interrupts(|| unsafe { (*CPU_FILES[cpu_id()].files.get()).clone() });
    cached.unwrap_or_else(|| with_current(|t| t.files.clone()))
}

fn kick_if_marked() {
    if crate::smp::online() > 1 && take_kick() {
        kick_idle_cpus();
    }
}

/// 목록에서 뺀 끝난 태스크들의 뒷정리(락 밖에서).
fn cleanup(dead: Vec<Box<Task>>) {
    if dead.is_empty() {
        return;
    }
    let removed = dead.len();
    for mut t in dead {
        if let Some(panel) = t.panel {
            // 화면 코드는 아직 큰 커널 잠금 아래에 있어요.
            let _bkl = crate::smp::bkl_enter_at(crate::smp::SITE_OTHER);
            console::clear_panel(panel);
        }
        let mut frames = t.kstack.as_ref().map_or(0, |k| k.size() / memory::PAGE_SIZE) as usize;
        if let Some(user) = t.user.take() {
            // 이 프로세스의 사용자 페이지, 페이지 테이블, L4 테이블을 모두 반납해요.
            // 어느 CPU의 CR3에도 없는 주소 공간이라 지워도 안전해요(같은 주소 공간이면 Arc가 둘 이상이에요).
            // (15단계) 같은 프로세스의 스레드 둘이 서로 다른 CPU에서 동시에 정리될 수 있어요. 그때 둘 다
            // "Arc가 둘 남았네"를 보고 아무도 안 돌려주면 메모리가 새요. Arc::into_inner는 마지막 하나만 받아요.
            let l4 = user.l4;
            if alloc::sync::Arc::into_inner(user.mm).is_some() {
                frames += memory::free_address_space(l4);
            }
        }
        crate::serial_println_limited!("[sched] #{} {} 정리: 프레임 {}개 반납", t.id, t.name, frames);
        after_finish(t.tgid); // 다른 태스크가 대신 끝낸 것(timed_events)까지
        // 나머지(KernelStack, 열린 파일 표 등)는 여기서 버려지면서 정리돼요.
    }
    FREEING.fetch_sub(1, Ordering::SeqCst);
    REAPED.fetch_add(removed as u64, Ordering::Relaxed);
}

/// Finished 태스크를 목록에서 빼요(뒷정리는 cleanup이 락 밖에서 해요).
/// (13단계) 주소 공간은 그걸 쓰는 마지막 스레드가 정리될 때만 돌려받아요(장부 Arc가 하나만 남았을 때).
/// (16단계) 어느 CPU 위에도 없고(on_cpu) 어느 줄에도 없는(on_rq) 태스크만 빼요. 그래야 줄과 CPU가 들고 있는
/// 태스크 주소가 언제나 살아 있어요.
fn reap(s: &mut Scheduler) -> Vec<Box<Task>> {
    let mut dead = Vec::new();
    let mut left = false;
    let mut i = 0;
    while i < s.tasks.len() {
        if dead.len() >= REAP_BATCH {
            left = true; // 나머지는 다음 번에(할 일이 없으면 타이머 틱마다).
            break;
        }
        let t = &s.tasks[i];
        if t.state == State::Finished {
            if !t.on_rq && !t.on_cpu.load(Ordering::Acquire) {
                dead.push(s.tasks.remove(i));
                continue;
            }
            left = true;
        }
        i += 1;
    }
    MAYBE_DEAD.store(left, Ordering::Relaxed);
    if !dead.is_empty() {
        FREEING.fetch_add(1, Ordering::SeqCst); // cleanup이 내려요
        TASK_COUNT.store(s.tasks.len(), Ordering::Relaxed);
    }
    dead
}

// ---- (16단계) 고장 찾기: F12를 누르면 태스크와 실행 대기열을 시리얼로 찍어요 -----------------------

/// 키보드 인터럽트가 F12에서 불러요. 멈춘 것처럼 보일 때 누가 어디서 무엇을 기다리는지 봐요.
/// 락은 try_lock만 해요(이미 누가 쥐고 있으면 그 부분은 건너뛰어요).
pub fn debug_dump() {
    without_interrupts(|| {
        let slots = CPU_SLOTS.load(Ordering::Relaxed).max(1);
        for cpu in 0..slots {
            match RQ[cpu].try_lock() {
                Some(rq) => {
                    let ids: Vec<u64> = rq.queue.iter().map(|r| unsafe { r.get() }.id).collect();
                    let cur = if rq.curr.is_null() { 0 } else { unsafe { rq.curr.get() }.id };
                    serial_println!("[dump] cpu {}: 지금 #{}, 줄 {:?}, 시간 조각 {}", cpu, cur, ids, rq.slice_used);
                }
                None => serial_println!("[dump] cpu {}: 줄 락을 누가 쥐고 있어요", cpu),
            }
        }
        match SCHED.try_lock() {
            Some(guard) => {
                if let Some(s) = guard.as_ref() {
                    for t in s.tasks.iter() {
                        serial_println!(
                            "[dump] #{} {} {:?} on_rq={} on_cpu={} cpu={}",
                            t.id,
                            t.name,
                            t.state,
                            t.on_rq,
                            t.on_cpu.load(Ordering::Relaxed),
                            t.cpu.load(Ordering::Relaxed)
                        );
                    }
                }
            }
            None => serial_println!("[dump] 스케줄러 락을 누가 쥐고 있어요"),
        }
        serial_println!(
            "[dump] POLL_SEQ {} WAITERS {} NEXT_DUE {} TICKS {}",
            POLL_SEQ.load(Ordering::Relaxed),
            WAITERS.load(Ordering::Relaxed),
            NEXT_DUE.load(Ordering::Relaxed),
            crate::interrupts::TICKS.load(Ordering::Relaxed)
        );
    });
}

/// (46단계) 폴더 이름이 바뀌었어요: 지금 폴더를 글자로 기억하니, 그 폴더(또는 그 아래)에 있던 프로세스의 글자도 고쳐요.
/// 같은 마운트 표를 쓰는 프로세스만요(다른 표에서는 같은 글자가 다른 폴더예요).
pub fn folder_moved(old: &str, new: &str) {
    folders_moved(&[(String::from(old), String::from(new))]);
}

/// 폴더 여럿이 한꺼번에 옮겨졌어요(맞바꾸기, 되돌리기). 프로세스마다 가장 안쪽 것 하나만 따라가요.
pub fn folders_moved(list: &[(String, String)]) {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let id = s.cur();
    let Some(mnt) = s.tasks.iter().find(|t| t.id == id).map(|t| t.x.ns.mnt_key()) else { return };
    for t in s.tasks.iter_mut().filter(|t| t.is_user() && t.x.ns.mnt_key() == mnt) {
        let inside = |old: &str| t.cwd.strip_prefix(old).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
        if let Some((old, new)) = list.iter().filter(|(old, _)| inside(old)).max_by_key(|(old, _)| old.len()) {
            t.cwd = alloc::format!("{}{}", new, &t.cwd[old.len()..]);
        }
    }
}
