//! 라운드 로빈 스케줄러.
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
//! 태스크 0번은 커널 자신(부팅 흐름)이에요. 사용자 셸을 띄우고, 셸이 끝나면 새로 띄워요.
//! 태스크 1번 idle은 다른 태스크가 모두 자거나 기다릴 때만 실행돼요.
//!
//! 규칙: 전환은 언제나 인터럽트가 꺼진 상태에서 해요.

use crate::interrupts::without_interrupts;
use crate::lock::IrqLock;
use crate::task::{switch_context, Entry, Fd, State, Task, UserInfo};
use crate::{gdt, memory, serial_println, console};
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use crate::syscall::SysError;
use crate::smp::{cpu_id, MAX_CPUS};

/// 타이머가 몇 번 울릴 때마다 다음 태스크로 넘길지. 100 Hz라서 2면 20 ms예요.
pub const TIME_SLICE_TICKS: u64 = 2;

const PANELS: usize = console::PANEL_COUNT;
/// 좀비를 최대 몇 개까지 기억할지. 넘치면 가장 오래된 것부터 잊어요(부모가 안 가져가는 경우 대비).
const KEEP_EXIT_CODES: usize = 64;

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

/// (8단계) 시그널 번호. 유닉스와 같은 번호를 써요. 우리 OS의 시그널은 "기본 동작"만 있어요:
/// 받으면 끝나요(SIGINT는 무시하도록 정할 수 있어요). 사용자 처리 함수는 아직 없어요(README 참고).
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

struct Scheduler {
    tasks: Vec<Task>,
    /// (14단계) CPU마다 지금 돌고 있는 태스크
    current: [u64; MAX_CPUS],
    next_id: u64,
    slice_used: [u64; MAX_CPUS],
    /// (14단계) CPU마다 할 일이 없을 때 도는 idle 태스크 (NONE = 아직 없음)
    idle: [u64; MAX_CPUS],
    /// 좀비들. wait가 가져가면 지워요.
    exited: Vec<Zombie>,
}

/// (15단계) 스케줄러 락. 큰 커널 잠금 없이도 여러 CPU가 태스크 목록을 안전하게 고칠 수 있게 해요.
/// 태스크를 바꾸는 동안에는 이 락을 쥔 채 건너가고, 건너간 쪽(새 태스크)이 풀어요(schedule 참고).
pub static SCHED_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("scheduler", crate::lock::rank::SCHED);
static SCHED: IrqLock<Option<Scheduler>> = IrqLock::named(&SCHED_CLASS, None);
/// (15단계) 치울(Finished) 태스크가 있을지도 몰라요. 없으면 schedule()이 락을 한 번 덜 잡아요.
static MAYBE_DEAD: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// (15단계) 잠든 태스크를 깨울 때 놀고 있는 CPU를 IPI로 깨워 바로 데려가게 할지.
pub static WAKE_KICK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);
pub static WAKE_KICKS: AtomicU64 = AtomicU64::new(0);

pub static SWITCHES: AtomicU64 = AtomicU64::new(0);
pub static TASK_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static REAPED: AtomicU64 = AtomicU64::new(0);

pub const KERNEL: u64 = 0;
pub const IDLE: u64 = 1;
const NONE: u64 = u64::MAX;

impl Scheduler {
    /// 지금 이 CPU에서 도는 태스크
    fn cur(&self) -> u64 {
        self.current[cpu_id()]
    }

    fn is_idle(&self, id: u64) -> bool {
        self.idle.contains(&id)
    }

    /// 이 태스크가 지금 어느 CPU 위에서 돌고 있는지
    fn running_on(&self, id: u64) -> Option<usize> {
        self.current.iter().position(|&c| c == id)
    }
}

/// (14단계) 태스크가 다른 CPU에서 돌고 있으면 그 CPU에게 스케줄러를 돌려 보라고 알려요.
/// (시그널을 받았거나 끝났을 때 다음 타이머까지 기다리지 않게요.)
fn nudge(s: &Scheduler, id: u64) {
    if let Some(cpu) = s.running_on(id) {
        crate::smp::resched(cpu);
    }
}

/// 지금 흐름(kernel_main)을 태스크 0번으로 등록하고 idle 태스크(1번)를 만들어요.
pub fn init() {
    let mut tasks = Vec::new();
    tasks.push(Task::from_boot(KERNEL, "kernel"));
    tasks.push(Task::new_kernel(IDLE, "idle", KERNEL, idle_task, 0).expect("no kernel stack for idle"));
    let mut current = [NONE; MAX_CPUS];
    current[0] = KERNEL;
    let mut idle = [NONE; MAX_CPUS];
    idle[0] = IDLE;
    *SCHED.lock() = Some(Scheduler { tasks, current, next_id: 2, slice_used: [0; MAX_CPUS], idle, exited: Vec::new() });
    TASK_COUNT.store(2, Ordering::Relaxed);
}

fn idle_task(_: usize) {
    idle_loop()
}

/// (14단계) 할 일이 없는 CPU가 도는 곳. 큰 커널 잠금을 내놓고 인터럽트가 올 때까지 쉬어요.
/// 인터럽트(타이머, 다른 CPU의 IPI)가 오면 처리 함수가 잠금을 잡고 스케줄러를 돌려요.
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
    s.tasks.push(Task::from_boot(id, &name));
    s.current[cpu] = id;
    s.idle[cpu] = id;
    TASK_COUNT.store(s.tasks.len(), Ordering::Relaxed);
}

/// (14단계) 큰 커널 잠금을 내놓기 직전에 불러요. 기다리는(Ready) 태스크가 있는데 놀고 있는 CPU가
/// 있으면 IPI로 깨워요. 그래야 새로 만든 스레드가 바로 다른 CPU에서 돌기 시작해요.
/// (14단계) "놀고 있는 CPU가 데려가면 좋을 태스크가 생겼다"는 표시. 새로 만든 태스크(fork, 스레드)와
/// 타이머에 밀려난 태스크일 때만 켜요. 커널 잠금을 풀 때 이게 켜져 있으면 놀고 있는 CPU를 IPI로 깨워요.
/// 잠에서 깬 태스크(파이프·네트워크·키보드)는 깨운 CPU가 곧 직접 돌리는 일이 많아서 켜지 않아요.
/// 그때마다 다른 CPU를 깨우면 커널 잠금 다툼과 IPI만 늘어서, 웹 서버 시험에서 처리량이 절반이 됐어요.
/// (놀고 있는 CPU도 10 ms마다 타이머로 깨어나 일을 찾아요.)
static KICK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

#[inline]
pub fn mark_kick() {
    KICK.store(true, core::sync::atomic::Ordering::Relaxed);
}

pub fn take_kick() -> bool {
    KICK.load(core::sync::atomic::Ordering::Relaxed) && KICK.swap(false, core::sync::atomic::Ordering::Relaxed)
}

pub fn kick_idle_cpus() {
    let guard = SCHED.lock();
    let Some(s) = guard.as_ref() else { return };
    let mut ready = s.tasks.iter().filter(|t| t.state == State::Ready && !s.is_idle(t.id)).count();
    if ready == 0 {
        return;
    }
    let me = cpu_id();
    for cpu in 0..MAX_CPUS {
        if ready == 0 {
            break;
        }
        if cpu != me && s.current[cpu] != NONE && s.current[cpu] == s.idle[cpu] && crate::smp::is_online(cpu) {
            crate::smp::resched(cpu);
            ready -= 1;
        }
    }
}

/// (15단계) 잠든 태스크를 n개 깨웠어요. 놀고 있는 다른 CPU가 있으면 하나 깨워 바로 데려가게 해요.
/// 큰 커널 잠금이 있던 14단계에는 이렇게 하면 서로 잠금만 기다려서 느려졌는데(위 KICK 설명),
/// 이제 네트워크·파이프 일은 잠금 없이 돌아서 깨운 쪽과 깨어난 쪽이 진짜로 함께 돌 수 있어요.
fn kick_for_wake(s: &Scheduler, woken: usize) {
    if woken == 0 || crate::smp::online() <= 1 || !WAKE_KICK.load(Ordering::Relaxed) {
        return;
    }
    let me = cpu_id();
    let mut left = woken;
    for cpu in 0..MAX_CPUS {
        if left == 0 {
            break;
        }
        if cpu != me && s.current[cpu] != NONE && s.current[cpu] == s.idle[cpu] && crate::smp::is_online(cpu) {
            WAKE_KICKS.fetch_add(1, Ordering::Relaxed);
            crate::smp::resched(cpu);
            left -= 1;
        }
    }
}

/// (14단계) 다른 CPU가 보낸 "스케줄러를 돌려 봐" IPI.
pub fn on_resched() {
    let switch = {
        let guard = SCHED.lock();
        let Some(s) = guard.as_ref() else { return };
        let id = s.cur();
        s.is_idle(id) || current_doomed(s)
    };
    if switch {
        schedule();
    }
}

/// (14단계) AP의 타이머 틱: 이 CPU에서 도는 태스크의 시간 조각만 세요.
pub fn on_cpu_tick() {
    let switch = {
        let mut guard = SCHED.lock();
        let Some(s) = guard.as_mut() else { return };
        let cpu = cpu_id();
        let id = s.current[cpu];
        if let Some(t) = s.tasks.iter_mut().find(|t| t.id == id) {
            t.cpu_ticks += 1;
        }
        s.slice_used[cpu] += 1;
        current_doomed(s) || s.slice_used[cpu] >= TIME_SLICE_TICKS || s.is_idle(id)
    };
    if switch {
        schedule();
    }
}

/// 커널 태스크를 새로 띄워요.
pub fn spawn_kernel(name: &str, entry: Entry, arg: usize) -> Option<u64> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut()?;
    let id = s.next_id;
    let task = Task::new_kernel(id, name, s.cur(), entry, arg)?;
    s.next_id += 1;
    s.tasks.push(task);
    mark_kick();
    TASK_COUNT.store(s.tasks.len(), Ordering::Relaxed);
    Some(id)
}

/// 사용자 프로세스를 목록에 넣어요. 주소 공간은 process.rs가 이미 만들어 왔어요.
/// 커널 스택이 모자라 실패하면 None (주소 공간 정리는 부른 쪽이 해요).
pub fn add_user(name: &str, user: UserInfo) -> Option<u64> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let id = s.next_id;
    let me = s.cur();
    // (13단계) 부모는 "프로세스"(스레드 그룹) 번호예요. 스레드가 띄워도 부모는 그 프로세스예요.
    let parent = s.tasks.iter().find(|t| t.id == me).map_or(me, |t| t.tgid);
    // 새 프로세스는 부모의 지금 디렉터리를 물려받아요.
    let cwd = s.tasks.iter().find(|t| t.id == me).map_or_else(|| String::from("/"), |t| t.cwd.clone());
    let mut task = Task::new_user(id, name, parent, cwd, user)?;
    // (8단계) 커널이 띄운 프로세스(셸)는 자기만의 그룹, 프로세스가 띄운 것은 부모의 그룹에 들어가요.
    task.pgid = s.tasks.iter().find(|t| t.id == me && t.is_user()).map_or(id, |t| t.pgid);
    s.next_id += 1;
    s.tasks.push(task);
    mark_kick();
    TASK_COUNT.store(s.tasks.len(), Ordering::Relaxed);
    Some(id)
}

/// (8단계) fork: 지금 태스크를 보고 자식 태스크를 만들어 목록에 넣어요. make는 (새 번호, 부모)를 받아
/// 자식 태스크를 만들어 와요. 커널 스택이 모자라면 None을 돌려주면 돼요.
pub fn add_child(make: impl FnOnce(u64, &Task) -> Option<Task>) -> Option<u64> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let id = s.next_id;
    let parent = s.tasks.iter().find(|t| t.id == s.cur())?;
    let task = make(id, parent)?;
    s.next_id += 1;
    s.tasks.push(task);
    mark_kick();
    TASK_COUNT.store(s.tasks.len(), Ordering::Relaxed);
    Some(id)
}

pub fn current_id() -> u64 {
    SCHED.lock().as_ref().map_or(0, |s| s.cur())
}

/// (13단계) 지금 태스크의 프로세스 번호(스레드 그룹 번호). getpid가 돌려주는 값이에요.
pub fn current_tgid() -> u64 {
    let guard = SCHED.lock();
    guard.as_ref().map_or(0, |s| s.tasks.iter().find(|t| t.id == s.cur()).map_or(s.cur(), |t| t.tgid))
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
pub fn current_is_multithreaded() -> bool {
    with_current(|t| t.user.as_ref().is_some_and(|u| alloc::sync::Arc::strong_count(&u.mm) > 1))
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
pub fn with_current<R>(f: impl FnOnce(&mut Task) -> R) -> R {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let id = s.cur();
    f(s.tasks.iter_mut().find(|t| t.id == id).unwrap())
}

/// (8단계) 모든 태스크에 f를 해요(setpgid가 자식의 그룹을 바꿀 때 써요). f 안에서 다른 스케줄러 함수를 부르면 안 돼요.
pub fn with_each(mut f: impl FnMut(&mut Task)) {
    let mut guard = SCHED.lock();
    for t in guard.as_mut().unwrap().tasks.iter_mut().filter(|t| t.state != State::Finished) {
        f(t);
    }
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
            state: t.state,
            cpu_ticks: t.cpu_ticks,
            is_user: t.is_user(),
            pages: t.user.as_ref().map_or(0, |u| u.mm().pages),
            l4: t.l4(),
            zombie: false,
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
    crate::scheduler::attention();
    MAYBE_DEAD.store(true, Ordering::Relaxed);
    // 프로세스 전체가 끝나는 중이었다면(exit_group, 끝내는 시그널) 그 코드가 프로세스의 종료 코드예요.
    let code = task.exiting.unwrap_or(code);
    let tgid = task.tgid;
    let parent = task.parent;
    let name = task.name.clone();
    if live_members(s, tgid) > 0 {
        serial_println!("[sched] #{} {} 스레드 끝남(프로세스 #{}은 계속), 코드 {}", id, name, tgid, code);
        return;
    }
    let id = tgid;
    serial_println!("[sched] #{} {} 끝남, 종료 코드 {}", id, name, code);
    // (8단계) 고아 처리: 이 프로세스의 아직 살아 있는 자식은 커널(0번)이 맡아요.
    // 이 프로세스가 안 가져간 자식들의 좀비 기록은 이제 가져갈 부모가 없으니 지워요.
    for t in s.tasks.iter_mut().filter(|t| t.parent == id && t.tgid != id) {
        t.parent = KERNEL;
    }
    s.exited.retain(|z| z.parent != id);
    if s.exited.len() >= KEEP_EXIT_CODES {
        s.exited.remove(0);
    }
    // (12단계) 부모가 SIGCHLD를 무시(SIG_IGN)하거나 SA_NOCLDWAIT로 정해 두었으면 좀비를 남기지 않아요(리눅스와 같아요).
    let (no_zombie, parent_is_user) = s
        .tasks
        .iter()
        .find(|t| t.tgid == parent && t.state != State::Finished)
        .map_or((false, false), |p| {
            let a = p.sigactions[SIGCHLD as usize];
            (p.is_user() && (a.handler == 1 || a.flags & SA_NOCLDWAIT != 0), p.is_user())
        });
    if !no_zombie {
        s.exited.push(Zombie { pid: id, parent, code, name });
    }
    for t in s.tasks.iter_mut() {
        // 이 번호를 콕 집어 기다리던 태스크, 그리고 "자식 아무나"를 기다리던 부모(의 스레드)를 깨워요.
        if t.state == (State::WaitingForExit { pid: id }) || (t.state == State::WaitingForChild && t.tgid == parent) {
            t.state = State::Ready;
        }
    }
    // (12단계) 부모에게 SIGCHLD를 보내요. si_code: 1 = 스스로 끝남(CLD_EXITED), 2 = 시그널로 끝남(CLD_KILLED)
    if parent_is_user {
        let killed = (-64..=-1).contains(&code);
        let info = crate::task::SigInfo {
            code: if killed { 2 } else { 1 },
            pid: id as u32,
            status: if killed { (-code) as i32 } else { (code & 0xff) as i32 },
        };
        post_process(s, parent, SIGCHLD, info);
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
        }
        if interruptible(t.state) {
            t.state = State::Ready;
        }
    }
    // (14단계) 다른 CPU에서 사용자 코드를 돌리고 있는 스레드에게 바로 알려요.
    if crate::smp::online() > 1 {
        let me = s.cur();
        for t in s.tasks.iter().filter(|t| t.tgid == tgid && t.id != me) {
            nudge(s, t.id);
        }
    }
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
}

/// 기본 동작(SIG_DFL)이 무엇인지. 멈추기(SIGSTOP, SIGTSTP 등)는 아직 없어서 무시로 봐요.
pub fn default_action(sig: u64) -> Disposition {
    match sig {
        17 | 18 | 23 | 28 => Disposition::Ignore,          // SIGCHLD, SIGCONT, SIGURG, SIGWINCH
        19 | 20 | 21 | 22 => Disposition::Ignore,          // SIGSTOP, SIGTSTP, SIGTTIN, SIGTTOU (멈추기 대신 무시)
        _ => Disposition::Terminate,
    }
}

/// 이 태스크가 sig를 받으면 무엇을 하나요?
pub fn disposition(t: &Task, sig: u64) -> Disposition {
    if sig == SIGKILL {
        return Disposition::Terminate;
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
            nudge(s, t.id);
        }
    }
    result
}

fn post_inner(s: &mut Scheduler, id: u64, sig: u64, info: crate::task::SigInfo) -> Option<bool> {
    let t = s.tasks.iter_mut().find(|t| t.id == id && t.state != State::Finished && t.is_user())?;
    if sig == 0 {
        return Some(false);
    }
    let bit = sig_bit(sig);
    let blocked = bit & t.sigmask & !UNBLOCKABLE_BITS != 0;
    let disp = disposition(t, sig);
    if t.sigwait & bit != 0 {
        // rt_sigtimedwait가 이 시그널을 기다리는 중: 막혀 있어도 넣어 두고 깨워요.
        t.pending |= bit;
        crate::scheduler::attention();
        t.siginfo[sig as usize] = info;
        if interruptible(t.state) {
            t.state = State::Ready;
        }
        return Some(false);
    }
    if disp == Disposition::Ignore && (t.sigactions[sig as usize].handler == 1 || !blocked) {
        return Some(false);
    }
    if blocked {
        // 막아 둔 시그널은 기다리게 해요. 막기를 풀면(sigprocmask) 그때 처리해요.
        t.pending |= bit;
        crate::scheduler::attention();
        t.siginfo[sig as usize] = info;
        return Some(false);
    }
    match disp {
        Disposition::Ignore => Some(false),
        Disposition::Handler => {
            t.pending |= bit;
            crate::scheduler::attention();
            t.siginfo[sig as usize] = info;
            if interruptible(t.state) {
                t.state = State::Ready;
            }
            Some(false)
        }
        Disposition::Terminate => {
            // (13단계) 스레드가 여럿이면 프로세스 전체를 끝내요(각 스레드가 스스로 끝나게 깨워요).
            let tgid = t.tgid;
            if live_members(s, tgid) > 1 {
                kill_group(s, tgid, -(sig as i64));
            } else {
                finish(s, id, -(sig as i64));
            }
            Some(true)
        }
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
    if sig > 64 {
        return Err(SysError::Invalid);
    }
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let sender = s.cur();
    // (13단계) 받는 쪽은 프로세스(스레드 그룹) 단위예요. 스레드 번호로 불러도 그 스레드의 프로세스가 받아요.
    let mut targets: Vec<(u64, String)> = Vec::new();
    for t in s.tasks.iter().filter(|t| t.state != State::Finished && t.is_user()) {
        let hit = if target > 0 { t.id == target as u64 } else { t.pgid == target.unsigned_abs() };
        if hit && !targets.iter().any(|(g, _)| *g == t.tgid) {
            targets.push((t.tgid, t.name.clone()));
        }
    }
    if targets.is_empty() {
        // 커널 태스크(0번, idle, net)는 사용자가 끝낼 수 없어요.
        return Err(if s.tasks.iter().any(|t| t.id == target as u64 && t.state != State::Finished) { SysError::Invalid } else { SysError::NoProcess });
    }
    let mut result = SignalResult { matched: targets.len(), terminated: Vec::new(), current_terminated: false };
    if sig == 0 {
        return Ok(result);
    }
    let info = crate::task::SigInfo { code, pid: sender as u32, status: 0 };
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
    let sender = s.tasks.iter().find(|t| t.id == s.cur()).map_or(0, |t| t.tgid);
    // SI_TKILL(-6): tkill/tgkill로 보낸 시그널이라는 표시
    post(s, tid, sig, crate::task::SigInfo { code: -6, pid: sender as u32, status: 0 });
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
        post(s, id, sig, crate::task::SigInfo { code: 0x80, pid: 0, status: 0 });
        current_doomed(s)
    };
    if terminated {
        exit_current(-(sig as i64));
    }
}

/// (12단계) 지금 태스크에 "처리할" 시그널이 와 있나요? (막지 않았고, 무시가 아닌 것)
/// 잠들어 있던 시스템 호출이 깨어나서 이걸 보고 EINTR로 돌아가요.
pub fn signal_pending() -> bool {
    let guard = SCHED.lock();
    let Some(s) = guard.as_ref() else { return false };
    s.tasks.iter().find(|t| t.id == s.cur()).is_some_and(has_signal)
}

/// 이 태스크에 처리할 시그널이 와 있나요? (13단계) 프로세스가 끝나는 중이면 언제나 "예"예요.
fn has_signal(t: &Task) -> bool {
    if t.exiting.is_some() {
        return true;
    }
    let mut ready = t.pending & !(t.sigmask & !UNBLOCKABLE_BITS);
    while ready != 0 {
        let sig = ready.trailing_zeros() as u64 + 1;
        ready &= ready - 1;
        if disposition(t, sig) != Disposition::Ignore {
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
        let mut woken = 0;
        for t in s.tasks.iter_mut() {
            if t.state == (State::WaitingForPipe { id }) || matches!(t.state, State::WaitingForPoll { .. }) {
                t.state = State::Ready;
                woken += 1;
            }
        }
        kick_for_wake(s, woken);
    }
}

/// (8단계) 파이프를 기다리며 잠들어요. 부르는 쪽이 인터럽트를 끈 채로 조건을 확인한 뒤 불러요.
/// (15단계) seq: 조건을 확인하기 전에 읽어 둔 POLL_SEQ. 그 사이 누가 깨웠으면 잠들지 않고 바로 돌아와요.
pub fn wait_for_pipe(id: u64, seq: u64) {
    block_current_seq(State::WaitingForPipe { id }, Some(seq));
}

/// 지금 바로 다음 태스크로 넘겨요. 인터럽트 처리 함수 안에서(인터럽트가 꺼진 채로) 불러요.
pub fn reschedule() {
    schedule();
}

/// (6단계) 지금 idle이 돌고 있다면 바로 다른 태스크로 넘겨요(인터럽트 처리 함수 안에서 불러요).
pub fn preempt_idle() {
    let idle = SCHED.lock().as_ref().is_some_and(|s| s.is_idle(s.cur()));
    if idle {
        schedule();
    }
}

/// 지금 태스크를 ticks만큼 재워요.
pub fn sleep(ticks: u64) {
    let now = crate::interrupts::TICKS.load(Ordering::Relaxed);
    block_current(State::Sleeping { until: now + ticks });
}

/// 키보드 입력을 기다려요. ready()가 이미 참이면 바로 돌아와요.
/// "확인"과 "잠들기" 사이에 인터럽트가 끼어들면 깨우기를 잃어버리니 둘 다 인터럽트를 끈 채로 해요.
pub fn wait_for_key(ready: fn() -> bool) {
    without_interrupts(|| {
        if !ready() {
            block_current(State::WaitingForKey);
        }
    });
}

pub fn wake_key_waiters() {
    POLL_SEQ.fetch_add(1, Ordering::SeqCst);
    let mut guard = SCHED.lock();
    if let Some(s) = guard.as_mut() {
        for t in s.tasks.iter_mut().filter(|t| t.state == State::WaitingForKey || matches!(t.state, State::WaitingForPoll { .. })) {
            t.state = State::Ready;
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
pub fn wait_for_nic(until: u64, ready: impl Fn() -> bool) {
    without_interrupts(|| {
        if !ready() {
            block_current(State::WaitingForNic { until });
        }
    });
}

/// 네트워크 카드 인터럽트가 불러요: 자고 있는 net 태스크를 깨워요.
pub fn wake_net_task() {
    let id = NET_TASK.load(Ordering::Relaxed);
    if id == 0 {
        return;
    }
    let mut guard = SCHED.lock();
    if let Some(s) = guard.as_mut() {
        if let Some(t) = s.tasks.iter_mut().find(|t| t.id == id) {
            if matches!(t.state, State::WaitingForNic { .. }) {
                t.state = State::Ready;
            }
        }
    }
}

/// 시스템 호출이 네트워크 일을 기다리며 잠들어요. 부르는 쪽이 인터럽트를 끈 채로 조건을 확인한 뒤 불러요.
/// until이 0이면 누가 깨울 때까지 자요.
pub fn wait_for_net(until: u64, seq: u64) {
    block_current_seq(State::WaitingForNet { until }, Some(seq));
}

/// 네트워크에 무슨 일이 생겼어요: 기다리던 태스크를 모두 깨워 각자 조건을 다시 보게 해요.
pub fn wake_net_waiters() {
    POLL_SEQ.fetch_add(1, Ordering::SeqCst);
    // (15단계) 기다리는 태스크가 하나도 없으면 스케줄러 락을 잡지 않아요(net 태스크가 패킷마다 부르거든요).
    if WAITERS.load(Ordering::SeqCst) == 0 {
        return;
    }
    let mut guard = SCHED.lock();
    if let Some(s) = guard.as_mut() {
        let mut woken = 0;
        for t in s.tasks.iter_mut() {
            if matches!(t.state, State::WaitingForNet { .. } | State::WaitingForPoll { .. }) {
                t.state = State::Ready;
                woken += 1;
            }
        }
        kick_for_wake(s, woken);
    }
}

/// (15단계) 파이프·네트워크·poll을 기다리며 자는 태스크 수(대략). 0이면 깨우는 쪽이 락을 건너뛰어요.
/// 잠드는 쪽이 POLL_SEQ를 다시 보기 전에 올리므로, 건너뛴 깨우기는 잠드는 쪽이 알아채요.
static WAITERS: AtomicUsize = AtomicUsize::new(0);

/// (14단계) 파이프·키보드·네트워크에 일이 생길 때마다 1씩 늘어요. epoll의 EPOLLET가
/// "지난번 알린 뒤로 새 일이 있었나"를 볼 때 써요.
pub static POLL_SEQ: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// (15단계) 조건을 확인하기 전에 불러요: 지금의 POLL_SEQ. 이걸 wait_for_*에 넘겨요.
pub fn poll_seq() -> u64 {
    POLL_SEQ.load(Ordering::SeqCst)
}

/// (12단계) poll/select가 잠들어요. 부르는 쪽이 인터럽트를 끈 채로 "준비된 것이 없다"를 확인한 뒤 불러요.
pub fn wait_for_poll(until: u64, seq: u64) {
    block_current_seq(State::WaitingForPoll { until }, Some(seq));
}

/// 이 번호의 태스크가 아직 살아 있나요? (주인 없는 소켓을 치울 때 봐요)
pub fn task_alive(id: u64) -> bool {
    let guard = SCHED.lock();
    guard.as_ref().map_or(false, |s| s.tasks.iter().any(|t| (t.id == id || t.tgid == id) && t.state != State::Finished))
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
            let me = s.cur();
            s.tasks.iter_mut().find(|t| t.id == me).unwrap().state = State::WaitingForExit { pid };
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
    without_interrupts(|| loop {
        {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            let me_thread = s.cur();
            // (13단계) 자식은 "프로세스"의 자식이에요. 어느 스레드가 기다려도 돼요.
            let me = s.tasks.iter().find(|t| t.id == me_thread).map_or(me_thread, |t| t.tgid);
            let mine = |p: u64| pid == -1 || p == pid as u64;
            if let Some(i) = s.exited.iter().position(|z| z.parent == me && mine(z.pid)) {
                let z = s.exited.remove(i);
                return Ok(Some((z.pid, z.code)));
            }
            let alive = s.tasks.iter().any(|t| t.parent == me && t.tgid != me && t.state != State::Finished && mine(t.tgid));
            if !alive {
                return Err(SysError::NoChild);
            }
            if nohang {
                return Ok(None);
            }
            // (12단계) 기다리는 동안 처리할 시그널이 오면 EINTR(처리 함수가 끝나면 SA_RESTART로 다시 기다려요).
            if s.tasks.iter().find(|t| t.id == me_thread).is_some_and(has_signal) {
                return Err(SysError::Interrupted);
            }
            let state = if pid == -1 { State::WaitingForChild } else { State::WaitingForExit { pid: pid as u64 } };
            s.tasks.iter_mut().find(|t| t.id == me_thread).unwrap().state = state;
        }
        schedule();
    })
}

/// 지금 프로세스를 끝내요(리눅스의 exit_group). 다시는 돌아오지 않아요.
/// 자기 스택과 주소 공간은 자기가 지울 수 없어요(지금 그 위에서 실행 중이니까요).
/// 다른 태스크로 넘어간 뒤 스케줄러가 대신 지워 줘요.
/// (13단계) 스레드가 여럿이면 다른 스레드들에게도 끝내 달라고 알려요(kill_group). 프로세스의 종료 코드(좀비)는
/// 마지막 스레드가 끝날 때 남아요.
pub fn exit_current(code: i64) -> ! {
    without_interrupts(|| {
        // (8단계) 파일 디스크립터는 지금 바로 닫아요(스케줄러 락 밖에서).
        // 파이프의 쓰는 쪽이면 이때 읽는 쪽이 EOF를 받아요.
        // (13단계) 표는 스레드들이 함께 쓰지만, 프로세스 전체가 끝나니 표를 통째로 비워요.
        let table = {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            let id = s.cur();
            let tgid = s.tasks.iter().find(|t| t.id == id).map_or(id, |t| t.tgid);
            if live_members(s, tgid) > 1 {
                kill_group(s, tgid, code);
            }
            let t = s.tasks.iter_mut().find(|t| t.id == id).unwrap();
            let files = t.files.clone();
            files
        };
        let fds = core::mem::take(&mut table.lock().fds);
        drop(fds);
        drop(table);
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
    without_interrupts(|| {
        let (others, ctid, l4) = {
            let guard = SCHED.lock();
            let s = guard.as_ref().unwrap();
            let t = s.tasks.iter().find(|t| t.id == s.cur()).unwrap();
            (live_members(s, t.tgid) > 1, t.clear_child_tid, t.l4())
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
        schedule();
    });
    unreachable!("finished thread was scheduled again");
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
        without_interrupts(|| {
            {
                let mut guard = SCHED.lock();
                let s = guard.as_mut().unwrap();
                let id = s.cur();
                finish(s, id, code);
            }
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
    let tgid = s.tasks.iter().find(|t| t.id == me).map_or(me, |t| t.tgid);
    for t in s.tasks.iter_mut().filter(|t| t.tgid == tgid && t.id != me && t.state != State::Finished) {
        serial_println!("[sched] #{} {} exec 때문에 스레드 끝남", t.id, t.name);
        t.state = State::Finished;
        crate::scheduler::attention();
        MAYBE_DEAD.store(true, Ordering::Relaxed);
    }
    let ids: Vec<u64> = s.tasks.iter().filter(|t| t.tgid == tgid && t.id != me).map(|t| t.id).collect();
    for id in ids {
        nudge(s, id);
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
                t.state = State::Ready;
                t.futex_woken = true;
                woken += 1;
            }
        }
    }
    kick_for_wake(s, woken as usize);
    woken
}

/// FUTEX_REQUEUE: addr에서 기다리는 스레드를 wake개 깨우고, 그다음 move개는 깨우지 않고 addr2로 옮겨요.
/// (pthread_cond_broadcast가 써요: 모두 깨우면 한꺼번에 뮤텍스로 몰려드니, 하나만 깨우고 나머지는 뮤텍스 줄로 옮겨요.)
/// (깨운 수, 옮긴 수)를 돌려줘요.
pub fn futex_requeue(l4: u64, addr: u64, wake: u64, addr2: u64, mv: u64) -> (u64, u64) {
    let mut guard = SCHED.lock();
    let Some(s) = guard.as_mut() else { return (0, 0) };
    let (mut woken, mut moved) = (0, 0);
    for t in s.tasks.iter_mut() {
        if let State::WaitingForFutex { l4: tl4, addr: ta, until } = t.state {
            if tl4 == l4 && ta == addr {
                if woken < wake {
                    t.state = State::Ready;
                    t.futex_woken = true;
                    woken += 1;
                } else if moved < mv {
                    t.state = State::WaitingForFutex { l4, addr: addr2, until };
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
    let id = s.cur();
    if let Some(p) = s.tasks.iter().find(|t| t.id == id).and_then(|t| t.panel) {
        return Some(p);
    }
    let free = (0..PANELS).find(|p| s.tasks.iter().all(|t| t.panel != Some(*p)))?;
    s.tasks.iter_mut().find(|t| t.id == id).unwrap().panel = Some(free);
    Some(free)
}

fn block_current(state: State) {
    block_current_seq(state, None);
}

/// (15단계) 잠들기. 큰 커널 잠금이 없으니 "조건 확인"과 "잠들기" 사이에 다른 CPU가 조건을 바꾸고 깨울 수 있어요.
/// 그래서 깨우는 쪽은 (데이터를 바꾼 뒤) POLL_SEQ를 올리고 나서 스케줄러 락을 잡고, 잠드는 쪽은 스케줄러 락
/// 안에서 POLL_SEQ가 확인 전에 읽은 값(seq) 그대로일 때만 잠들어요. 둘 중 하나는 반드시 상대를 봐요.
/// 시그널도 마찬가지예요: 잠들기 직전에 처리할 시그널이 와 있으면 잠들지 않아요(깨어난 쪽이 EINTR을 봐요).
fn block_current_seq(state: State, seq: Option<u64>) {
    without_interrupts(|| {
        let counted = seq.is_some();
        {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            let id = s.cur();
            if counted {
                WAITERS.fetch_add(1, Ordering::SeqCst);
                if POLL_SEQ.load(Ordering::SeqCst) != seq.unwrap() {
                    WAITERS.fetch_sub(1, Ordering::SeqCst);
                    return;
                }
            }
            let t = s.tasks.iter_mut().find(|t| t.id == id).unwrap();
            if interruptible(state) && t.is_user() && has_signal(t) {
                if counted {
                    WAITERS.fetch_sub(1, Ordering::SeqCst);
                }
                return;
            }
            t.state = state;
        }
        schedule();
        if counted {
            WAITERS.fetch_sub(1, Ordering::SeqCst);
        }
    });
}

/// 타이머 인터럽트 처리 함수가 매번 불러요(인터럽트는 꺼져 있어요).
pub fn on_timer_tick(now: u64) {
    let switch = {
        let mut guard = SCHED.lock();
        let Some(s) = guard.as_mut() else { return };
        let mut alarms = Vec::new();
        let mut stuck = Vec::new();
        for t in s.tasks.iter_mut() {
            match t.state {
                State::Sleeping { until } | State::WaitingForNic { until } if now >= until => { t.state = State::Ready; }
                State::WaitingForNet { until } if until != 0 && now >= until => { t.state = State::Ready; }
                State::WaitingForPoll { until } if now >= until => { t.state = State::Ready; }
                State::WaitingForFutex { until, .. } if now >= until => { t.state = State::Ready; }
                _ => {}
            }
            // (13단계) 끝내 달라고 한 지 1초가 넘었는데 아직 잠들어 있는 스레드: 깨워도 다시 잠드는 곳에 있나 봐요.
            // 그 자리에서 끝내요(그 스레드가 쥐고 있던 것은 못 풀 수도 있어요. 로그에 남겨요).
            if t.exiting.is_some() && !matches!(t.state, State::Ready | State::Running | State::Finished)
                && now.saturating_sub(t.exiting_since) > 100 {
                stuck.push(t.id);
            }
            // (12단계) alarm/setitimer 시각이 됐어요: SIGALRM. 반복 간격이 있으면 다음 시각을 정해요.
            if t.alarm_at != 0 && now >= t.alarm_at && t.state != State::Finished {
                t.alarm_at = if t.alarm_interval != 0 { now + t.alarm_interval } else { 0 };
                alarms.push(t.id);
            }
        }
        for id in stuck {
            serial_println!("[sched] #{} 끝나지 않고 잠들어 있어서 대신 끝내요", id);
            finish(s, id, 0);
        }
        let mut current_died = false;
        for id in alarms {
            // (13단계) alarm은 프로세스에게 가요.
            let tgid = s.tasks.iter().find(|t| t.id == id).map_or(id, |t| t.tgid);
            if post_process(s, tgid, SIGALRM, crate::task::SigInfo { code: 0x80, pid: 0, status: 0 }) == Some(true)
                && current_doomed(s) {
                current_died = true;
            }
        }
        let cpu = cpu_id();
        let id = s.current[cpu];
        if let Some(t) = s.tasks.iter_mut().find(|t| t.id == id) {
            t.cpu_ticks += 1;
        }
        s.slice_used[cpu] += 1;
        current_died || current_doomed(s) || s.slice_used[cpu] >= TIME_SLICE_TICKS || s.is_idle(id)
    };
    if switch {
        schedule();
    }
}

/// 다음 태스크를 골라 전환해요. 반드시 인터럽트가 꺼진 상태에서 불러야 해요.
///
/// (15단계) 바뀐 점
///   - 큰 커널 잠금은 이제 CPU가 아니라 태스크 몫이에요. 바꾸기 전에 이 태스크가 쥔 만큼(몇 겹이든) 내놓고,
///     다시 돌게 되면 그만큼 다시 잡아요. 잠든 태스크가 잠금을 쥔 채로 있으면 다른 CPU가 커널에 못 들어와요.
///   - 스케줄러 락을 쥔 채로 새 태스크로 건너가요(switch_context). 건너간 쪽이 락을 풀어요.
///     그래야 "옛 태스크의 레지스터를 스택에 다 저장하기 전에" 다른 CPU가 그 태스크를 골라 돌리는 일이 없어요.
///     (14단계에는 큰 커널 잠금이 이걸 막아 줬어요.)
///   - 다른 CPU에서 아직 돌고 있는 태스크는 고르지 않아요(Ready로 깨워졌어도 아직 그 CPU 위에 있을 수 있어요).
fn schedule() {
    unsafe { core::arch::asm!("cli", options(nomem, nostack)) };
    // 1. 끝난 태스크를 치워요(지금 실행 중인 태스크는 빼고요). 목록에서 빼는 것만 락 안에서 하고,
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

    let mut guard = SCHED.lock();
    let (old_rsp, new_rsp, new_l4) = {
        let s = guard.as_mut().unwrap();
        let cpu = cpu_id();
        s.slice_used[cpu] = 0;

        // 3. 지금 태스크가 계속 실행할 수 있는 상태였다면 줄 끝으로 돌려보내요.
        let cur = s.tasks.iter().position(|t| t.id == s.cur()).unwrap();
        if s.tasks[cur].state == State::Running {
            s.tasks[cur].state = State::Ready;
        }

        // 4. 지금 태스크 바로 다음부터 한 바퀴 돌며 Ready인 태스크를 찾아요(라운드 로빈).
        //    다른 CPU 위에 있는 태스크는 빼요.
        let n = s.tasks.len();
        let current = s.current;
        let next = (1..=n)
            .map(|step| (cur + step) % n)
            .find(|&i| {
                let t = &s.tasks[i];
                t.state == State::Ready && !s.is_idle(t.id) && (i == cur || !current.contains(&t.id))
            })
            .unwrap_or_else(|| s.tasks.iter().position(|t| t.id == s.idle[cpu]).unwrap());
        s.tasks[next].state = State::Running;
        // 밀려난 태스크가 있으면 놀고 있는 CPU가 데려가게 해요.
        if next != cur && s.tasks[cur].state == State::Ready && !s.is_idle(s.tasks[cur].id) {
            mark_kick();
        }
        if next == cur {
            drop(guard);
            kick_if_marked();
            crate::smp::bkl_switch_in(depth);
            return;
        }
        s.current[cpu] = s.tasks[next].id;
        QUIET[cpu].store(0, Ordering::Relaxed);
        // (15단계) 이 CPU의 "지금 태스크의 파일 표" 사본을 바꿔 끼워요. 옛것은 락을 푼 뒤(finish_switch) 버려요.
        unsafe {
            let slot = &mut *CPU_FILES[cpu].files.get();
            let old = core::mem::replace(slot, Some(s.tasks[next].files.clone()));
            *CPU_FILES[cpu].drop_later.get() = old;
        }
        SWITCHES.fetch_add(1, Ordering::Relaxed);

        // 5. (4단계) 사용자 프로세스라면, 사용자 모드에서 커널로 들어올 때 쓸 스택을 알려 줘요.
        let next_task = &s.tasks[next];
        if let (true, Some(kstack)) = (next_task.is_user(), next_task.kstack.as_ref()) {
            gdt::set_kernel_stack(kstack.top());
        }
        let new_l4 = next_task.l4();
        // (11단계) 부동소수점/SSE 레지스터와 FS 기준 주소를 바꿔 끼워요.
        if s.tasks[cur].is_user() {
            crate::task::save_fpu(&mut s.tasks[cur].fpu);
        }
        let next_task = &s.tasks[next];
        if let Some(user) = next_task.user.as_ref() {
            crate::task::load_fpu(&next_task.fpu);
            crate::task::write_fs_base(user.fs_base);
        }
        let old_rsp = &mut s.tasks[cur].rsp as *mut u64;
        (old_rsp, s.tasks[next].rsp, new_l4)
    };
    // 스케줄러 락은 쥔 채로 건너가요. 건너간 쪽(아래의 unlock_handoff나 task_start)이 풀어요.
    core::mem::forget(guard);
    // 6. (4단계) 주소 공간을 바꿔요. 같은 주소 공간이면(커널 태스크끼리) 그대로 둬요.
    if memory::current_l4() != new_l4 {
        unsafe { memory::switch_l4(new_l4) };
    }
    unsafe { switch_context(old_rsp, new_rsp) };
    // 누군가 이 태스크로 다시 건너왔어요(다른 CPU일 수도 있어요). 건너온 쪽이 쥐고 온 스케줄러 락을 풀어요.
    finish_switch();
    crate::smp::bkl_switch_in(depth);
}

/// (15단계) 태스크를 바꾼 직후, 새 태스크 쪽에서 불러요: 옛 태스크가 쥐고 건너온 스케줄러 락을 풀어요.
/// 새로 만든 태스크는 schedule() 안이 아니라 task_start에서 처음 돌기 시작하니 거기서도 불러요.
pub fn finish_switch() {
    unsafe { SCHED.unlock_handoff() };
    // (15단계) 바꿔 끼우고 남은 옛 파일 표 사본은 스케줄러 락 밖에서 버려요(마지막 사본이면 파일이 닫히며 누군가를 깨울 수 있어요).
    let old = unsafe { (*CPU_FILES[cpu_id()].drop_later.get()).take() };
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
static CPU_FILES: [CpuFiles; crate::smp::MAX_CPUS] = [const {
    CpuFiles { files: core::cell::UnsafeCell::new(None), drop_later: core::cell::UnsafeCell::new(None) }
}; crate::smp::MAX_CPUS];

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
fn cleanup(dead: Vec<Task>) {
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
        serial_println!("[sched] #{} {} 정리: 프레임 {}개 반납", t.id, t.name, frames);
        // 나머지(KernelStack, 열린 파일 표 등)는 여기서 버려지면서 정리돼요.
    }
    REAPED.fetch_add(removed as u64, Ordering::Relaxed);
}

/// Finished 태스크를 목록에서 빼요(뒷정리는 cleanup이 락 밖에서 해요).
/// (13단계) 주소 공간은 그걸 쓰는 마지막 스레드가 정리될 때만 돌려받아요(장부 Arc가 하나만 남았을 때).
fn reap(s: &mut Scheduler) -> Vec<Task> {
    // (14단계) 어느 CPU에서든 아직 돌고 있는(그 스택 위에 있는) 태스크는 치우면 안 돼요.
    let current = s.current;
    let mut dead = Vec::new();
    let mut left = false;
    let mut i = 0;
    while i < s.tasks.len() {
        if s.tasks[i].state == State::Finished {
            if !current.contains(&s.tasks[i].id) {
                dead.push(s.tasks.remove(i));
                continue;
            }
            left = true;
        }
        i += 1;
    }
    MAYBE_DEAD.store(left, Ordering::Relaxed);
    if !dead.is_empty() {
        TASK_COUNT.store(s.tasks.len(), Ordering::Relaxed);
    }
    dead
}
