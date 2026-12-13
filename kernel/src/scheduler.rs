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
//! 태스크 0번은 커널 자신(부팅 흐름)이에요. 사용자 셸을 띄우고, 셸이 끝나면 새로 띄워요.
//! 태스크 1번 idle은 다른 태스크가 모두 자거나 기다릴 때만 실행돼요.
//!
//! 규칙: 전환은 언제나 인터럽트가 꺼진 상태에서 해요.

use crate::interrupts::without_interrupts;
use crate::lock::IrqLock;
use crate::task::{switch_context, Entry, State, Task, UserInfo};
use crate::{gdt, memory, serial_println, console};
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// 타이머가 몇 번 울릴 때마다 다음 태스크로 넘길지. 100 Hz라서 2면 20 ms예요.
pub const TIME_SLICE_TICKS: u64 = 2;

const PANELS: usize = console::PANEL_COUNT;
/// 끝난 프로세스의 종료 코드를 기억해 두는 개수(아무도 기다리지 않는 백그라운드 프로세스 몫)
const KEEP_EXIT_CODES: usize = 32;

/// 종료 코드 약속: 0은 정상, 음수는 커널이 끝낸 경우예요.
pub const EXIT_KILLED: i64 = -9; // kill 명령
pub const EXIT_FAULT: i64 = -11; // 잘못된 메모리 접근이나 금지된 명령
pub const EXIT_INTERRUPTED: i64 = -2; // Ctrl+C

struct Scheduler {
    tasks: Vec<Task>,
    current: u64,
    next_id: u64,
    slice_used: u64,
    /// (pid, 종료 코드). wait가 가져가면 지워요.
    exited: Vec<(u64, i64)>,
}

static SCHED: IrqLock<Option<Scheduler>> = IrqLock::new(None);

pub static SWITCHES: AtomicU64 = AtomicU64::new(0);
pub static TASK_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static REAPED: AtomicU64 = AtomicU64::new(0);

pub const KERNEL: u64 = 0;
pub const IDLE: u64 = 1;

/// 지금 흐름(kernel_main)을 태스크 0번으로 등록하고 idle 태스크(1번)를 만들어요.
pub fn init() {
    let mut tasks = Vec::new();
    tasks.push(Task::from_boot(KERNEL, "kernel"));
    tasks.push(Task::new_kernel(IDLE, "idle", KERNEL, idle_task, 0).expect("no kernel stack for idle"));
    *SCHED.lock() = Some(Scheduler { tasks, current: KERNEL, next_id: 2, slice_used: 0, exited: Vec::new() });
    TASK_COUNT.store(2, Ordering::Relaxed);
}

fn idle_task(_: usize) {
    loop {
        unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
    }
}

/// 커널 태스크를 새로 띄워요.
pub fn spawn_kernel(name: &str, entry: Entry, arg: usize) -> Option<u64> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut()?;
    let id = s.next_id;
    let task = Task::new_kernel(id, name, s.current, entry, arg)?;
    s.next_id += 1;
    s.tasks.push(task);
    TASK_COUNT.store(s.tasks.len(), Ordering::Relaxed);
    Some(id)
}

/// 사용자 프로세스를 목록에 넣어요. 주소 공간은 process.rs가 이미 만들어 왔어요.
/// 커널 스택이 모자라 실패하면 None (주소 공간 정리는 부른 쪽이 해요).
pub fn add_user(name: &str, user: UserInfo) -> Option<u64> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let id = s.next_id;
    let parent = s.current;
    // 새 프로세스는 부모의 지금 디렉터리를 물려받아요.
    let cwd = s.tasks.iter().find(|t| t.id == parent).map_or_else(|| String::from("/"), |t| t.cwd.clone());
    let task = Task::new_user(id, name, parent, cwd, user)?;
    s.next_id += 1;
    s.tasks.push(task);
    TASK_COUNT.store(s.tasks.len(), Ordering::Relaxed);
    Some(id)
}

pub fn current_id() -> u64 {
    SCHED.lock().as_ref().map_or(0, |s| s.current)
}

/// 지금 실행 중인 태스크를 잠깐 빌려 f를 실행해요(시스템 호출이 파일 표 등을 볼 때 써요).
/// f 안에서 스케줄러 함수를 부르면 같은 락을 또 잡아서 멈춰 버리니 조심해요.
pub fn with_current<R>(f: impl FnOnce(&mut Task) -> R) -> R {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let id = s.current;
    f(s.tasks.iter_mut().find(|t| t.id == id).unwrap())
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
}

pub fn snapshot() -> Vec<TaskInfo> {
    let guard = SCHED.lock();
    let s = guard.as_ref().unwrap();
    s.tasks
        .iter()
        .map(|t| TaskInfo {
            id: t.id,
            parent: t.parent,
            name: t.name.clone(),
            state: t.state,
            cpu_ticks: t.cpu_ticks,
            is_user: t.is_user(),
            pages: t.user.as_ref().map_or(0, |u| u.pages),
            l4: t.l4(),
        })
        .collect()
}

/// 태스크를 끝난 상태로 바꾸고, 종료 코드를 남기고, 기다리던 태스크를 깨워요.
fn finish(s: &mut Scheduler, id: u64, code: i64) {
    let Some(task) = s.tasks.iter_mut().find(|t| t.id == id) else { return };
    if task.state == State::Finished {
        return;
    }
    task.state = State::Finished;
    serial_println!("[sched] #{} {} 끝남, 종료 코드 {}", id, task.name, code);
    if s.exited.len() >= KEEP_EXIT_CODES {
        s.exited.remove(0);
    }
    s.exited.push((id, code));
    for t in s.tasks.iter_mut() {
        if t.state == (State::WaitingForExit { pid: id }) {
            t.state = State::Ready;
        }
    }
}

/// kill: 다른 태스크를 끝내요. 실제 정리는 다음 전환 때 해요.
/// 그 태스크는 지금 실행 중이 아니니(CPU가 하나고 지금은 우리가 실행 중) 어딘가의
/// 전환 지점에서 멈춰 있어요. 다시 실행만 안 하면 돼요.
pub fn kill(id: u64) -> Result<String, &'static str> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    if id == KERNEL || id == IDLE {
        return Err("the kernel task and idle cannot be killed");
    }
    if id == s.current {
        return Err("use exit to end yourself");
    }
    let name = match s.tasks.iter().find(|t| t.id == id) {
        None => return Err("no such process"),
        Some(t) if t.state == State::Finished => return Err("already finished"),
        Some(t) => t.name.clone(),
    };
    finish(s, id, EXIT_KILLED);
    Ok(name)
}

/// Ctrl+C: 누군가(셸)가 기다리고 있는 "앞쪽(foreground)" 사용자 프로세스를 끝내요.
/// 키보드 인터럽트 처리 함수가 불러요. (번호, 이름, 지금 실행 중이었는지)를 돌려줘요.
/// 지금 실행 중이던 프로세스였다면 부른 쪽이 메시지를 찍고 reschedule()해야 해요.
pub fn interrupt_foreground() -> Option<(u64, String, bool)> {
    let result = {
        let mut guard = SCHED.lock();
        let s = guard.as_mut()?;
        // 사용자 프로세스가 기다리고 있는 대상만 골라요. 커널 태스크 0번은 셸을 기다리는데,
        // Ctrl+C로 셸이 꺼지면 안 되니까요.
        let victim = s.tasks.iter().find_map(|t| match t.state {
            State::WaitingForExit { pid } if t.is_user() => Some(pid),
            _ => None,
        })?;
        let name = s.tasks.iter().find(|t| t.id == victim)?.name.clone();
        finish(s, victim, EXIT_INTERRUPTED);
        (victim, name, victim == s.current)
    };
    Some(result)
}

/// 지금 바로 다음 태스크로 넘겨요. 인터럽트 처리 함수 안에서(인터럽트가 꺼진 채로) 불러요.
pub fn reschedule() {
    schedule();
}

/// (6단계) 지금 idle이 돌고 있다면 바로 다른 태스크로 넘겨요(인터럽트 처리 함수 안에서 불러요).
pub fn preempt_idle() {
    let idle = SCHED.lock().as_ref().is_some_and(|s| s.current == IDLE);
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
    let mut guard = SCHED.lock();
    if let Some(s) = guard.as_mut() {
        for t in s.tasks.iter_mut().filter(|t| t.state == State::WaitingForKey) {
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
pub fn wait_for_net(until: u64) {
    block_current(State::WaitingForNet { until });
}

/// 네트워크에 무슨 일이 생겼어요: 기다리던 태스크를 모두 깨워 각자 조건을 다시 보게 해요.
pub fn wake_net_waiters() {
    let mut guard = SCHED.lock();
    if let Some(s) = guard.as_mut() {
        for t in s.tasks.iter_mut() {
            if matches!(t.state, State::WaitingForNet { .. }) {
                t.state = State::Ready;
            }
        }
    }
}

/// 이 번호의 태스크가 아직 살아 있나요? (주인 없는 소켓을 치울 때 봐요)
pub fn task_alive(id: u64) -> bool {
    let guard = SCHED.lock();
    guard.as_ref().map_or(false, |s| s.tasks.iter().any(|t| t.id == id && t.state != State::Finished))
}

/// pid가 끝날 때까지 기다리고 종료 코드를 돌려줘요. 그런 태스크가 없으면 None.
/// 여기도 "확인하고 잠들기"라서 인터럽트를 끈 채로 해요.
pub fn wait(pid: u64) -> Option<i64> {
    without_interrupts(|| loop {
        {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            if let Some(i) = s.exited.iter().position(|(p, _)| *p == pid) {
                return Some(s.exited.remove(i).1);
            }
            if pid == s.current || !s.tasks.iter().any(|t| t.id == pid && t.state != State::Finished) {
                return None;
            }
            let me = s.current;
            s.tasks.iter_mut().find(|t| t.id == me).unwrap().state = State::WaitingForExit { pid };
        }
        schedule();
        // 깨어나면 다시 확인해요(이번엔 exited 목록에 있을 거예요).
    })
}

/// 지금 태스크를 끝내요. 다시는 돌아오지 않아요.
/// 자기 스택과 주소 공간은 자기가 지울 수 없어요(지금 그 위에서 실행 중이니까요).
/// 다른 태스크로 넘어간 뒤 스케줄러가 대신 지워 줘요.
pub fn exit_current(code: i64) -> ! {
    without_interrupts(|| {
        {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            let id = s.current;
            finish(s, id, code);
        }
        schedule();
    });
    unreachable!("finished task was scheduled again");
}

/// 지금 태스크의 화면 칸 번호. 처음 부르면 빈 칸을 하나 줘요. 다 차 있으면 None.
pub fn current_panel() -> Option<usize> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let id = s.current;
    if let Some(p) = s.tasks.iter().find(|t| t.id == id).and_then(|t| t.panel) {
        return Some(p);
    }
    let free = (0..PANELS).find(|p| s.tasks.iter().all(|t| t.panel != Some(*p)))?;
    s.tasks.iter_mut().find(|t| t.id == id).unwrap().panel = Some(free);
    Some(free)
}

fn block_current(state: State) {
    without_interrupts(|| {
        {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            let id = s.current;
            s.tasks.iter_mut().find(|t| t.id == id).unwrap().state = state;
        }
        schedule();
    });
}

/// 타이머 인터럽트 처리 함수가 매번 불러요(인터럽트는 꺼져 있어요).
pub fn on_timer_tick(now: u64) {
    let switch = {
        let mut guard = SCHED.lock();
        let Some(s) = guard.as_mut() else { return };
        for t in s.tasks.iter_mut() {
            match t.state {
                State::Sleeping { until } | State::WaitingForNic { until } if now >= until => t.state = State::Ready,
                State::WaitingForNet { until } if until != 0 && now >= until => t.state = State::Ready,
                _ => {}
            }
        }
        let id = s.current;
        if let Some(t) = s.tasks.iter_mut().find(|t| t.id == id) {
            t.cpu_ticks += 1;
        }
        s.slice_used += 1;
        s.slice_used >= TIME_SLICE_TICKS || id == IDLE
    };
    if switch {
        schedule();
    }
}

/// 다음 태스크를 골라 전환해요. 반드시 인터럽트가 꺼진 상태에서 불러야 해요.
fn schedule() {
    let (old_rsp, new_rsp, new_l4) = {
        let mut guard = SCHED.lock();
        let s = guard.as_mut().unwrap();
        s.slice_used = 0;

        // 1. 끝난 태스크를 치워요(지금 실행 중인 태스크는 빼고요).
        reap(s);

        // 2. 지금 태스크가 계속 실행할 수 있는 상태였다면 줄 끝으로 돌려보내요.
        let cur = s.tasks.iter().position(|t| t.id == s.current).unwrap();
        if s.tasks[cur].state == State::Running {
            s.tasks[cur].state = State::Ready;
        }

        // 3. 지금 태스크 바로 다음부터 한 바퀴 돌며 Ready인 태스크를 찾아요(라운드 로빈).
        let n = s.tasks.len();
        let next = (1..=n)
            .map(|step| (cur + step) % n)
            .find(|&i| s.tasks[i].id != IDLE && s.tasks[i].state == State::Ready)
            .unwrap_or_else(|| s.tasks.iter().position(|t| t.id == IDLE).unwrap());
        s.tasks[next].state = State::Running;
        if next == cur {
            return;
        }
        s.current = s.tasks[next].id;
        SWITCHES.fetch_add(1, Ordering::Relaxed);

        // 4. (4단계) 사용자 프로세스라면, 사용자 모드에서 커널로 들어올 때 쓸 스택을 알려 줘요.
        let next_task = &s.tasks[next];
        if let (true, Some(kstack)) = (next_task.is_user(), next_task.kstack.as_ref()) {
            gdt::set_kernel_stack(kstack.top());
        }
        let new_l4 = next_task.l4();
        let old_rsp = &mut s.tasks[cur].rsp as *mut u64;
        (old_rsp, s.tasks[next].rsp, new_l4)
    };
    // 5. (4단계) 주소 공간을 바꿔요. 같은 주소 공간이면(커널 태스크끼리) 그대로 둬요.
    //    CR3를 바꾸면 TLB가 비워져서 조금 느려지니, 필요할 때만 바꿔요.
    if memory::current_l4() != new_l4 {
        unsafe { memory::switch_l4(new_l4) };
    }
    unsafe { switch_context(old_rsp, new_rsp) };
}

/// Finished 태스크를 목록에서 빼고 커널 스택, 주소 공간, 화면 칸을 돌려받아요.
fn reap(s: &mut Scheduler) {
    let current = s.current;
    let before = s.tasks.len();
    s.tasks.retain(|t| {
        let dead = t.state == State::Finished && t.id != current;
        if dead {
            if let Some(panel) = t.panel {
                console::clear_panel(panel);
            }
            let mut frames = t.kstack.as_ref().map_or(0, |k| k.size() / memory::PAGE_SIZE) as usize;
            if let Some(user) = &t.user {
                // 이 프로세스의 사용자 페이지, 페이지 테이블, L4 테이블을 모두 반납해요.
                // 지금 CR3는 지금 태스크의 것이라 이 주소 공간을 지워도 안전해요.
                frames += memory::free_address_space(user.l4);
            }
            serial_println!("[sched] #{} {} 정리: 프레임 {}개 반납", t.id, t.name, frames);
        }
        !dead // false면 버려지면서 KernelStack의 drop이 스택 매핑을 지우고 프레임을 반납해요.
    });
    let removed = before - s.tasks.len();
    if removed > 0 {
        REAPED.fetch_add(removed as u64, Ordering::Relaxed);
        TASK_COUNT.store(s.tasks.len(), Ordering::Relaxed);
    }
}
