//! 라운드 로빈 스케줄러.
//!
//! 태스크 목록을 돌아가며 차례로 CPU를 줘요(라운드 로빈).
//! 언제 다음 태스크로 넘어갈까요? 두 가지 경우예요.
//!   1. 선점(preemption): 타이머 인터럽트가 올 때마다 `on_timer_tick`이 불려요.
//!      태스크가 무한 루프를 돌며 양보하지 않아도 강제로 차례를 넘겨요.
//!   2. 양보: 태스크가 `sleep`하거나 키보드 입력을 기다리거나 끝나면 스스로 넘겨요.
//!
//! 태스크 0번은 셸이에요. 부팅 때부터 돌던 흐름(kernel_main)이 그대로 셸이 되고,
//! 부트로더가 만들어 준 스택(아래에 가드 페이지가 있는 스택)을 계속 써요.
//!
//! 태스크 1번 idle은 특별해요. 다른 태스크가 모두 자거나 기다릴 때만 실행되고,
//! `hlt`로 CPU를 재우며 다음 인터럽트를 기다려요.
//!
//! 규칙 하나: 전환은 언제나 인터럽트가 꺼진 상태에서 해요. 목록을 고치는 도중이나
//! 스택을 바꾸는 도중에 타이머가 끼어들면 엉망이 되니까요.

use crate::interrupts::without_interrupts;
use crate::lock::IrqLock;
use crate::task::{switch_context, Entry, State, Task};
use crate::{serial_println, vga};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// 타이머가 몇 번 울릴 때마다 다음 태스크로 넘길지(타임 슬라이스).
/// 타이머가 100 Hz라서 2면 20 ms예요.
pub const TIME_SLICE_TICKS: u64 = 2;

/// 화면 위쪽 태스크 칸 개수(vga.rs의 PANEL_COUNT와 같아요).
const PANELS: usize = vga::PANEL_COUNT;

struct Scheduler {
    tasks: Vec<Task>,
    /// 지금 실행 중인 태스크의 id
    current: u64,
    next_id: u64,
    /// 지금 태스크가 이번 차례에 쓴 틱 수
    slice_used: u64,
}

static SCHED: IrqLock<Option<Scheduler>> = IrqLock::new(None);

/// 상태 표시줄이 락 없이 읽을 수 있게 따로 세어 둬요.
pub static SWITCHES: AtomicU64 = AtomicU64::new(0);
pub static TASK_COUNT: AtomicUsize = AtomicUsize::new(0);
/// 끝난 뒤 스택까지 회수된 태스크 수
pub static REAPED: AtomicU64 = AtomicU64::new(0);

const SHELL: u64 = 0;
const IDLE: u64 = 1;

/// 지금 흐름(kernel_main)을 셸 태스크(0번)로 등록하고, idle 태스크(1번)를 만들며 스케줄러를 켜요.
pub fn init() {
    let mut tasks = Vec::new();
    tasks.push(Task::from_boot(SHELL, "shell"));
    tasks.push(Task::new(IDLE, "idle", idle_task, 0, None));
    *SCHED.lock() = Some(Scheduler { tasks, current: SHELL, next_id: 2, slice_used: 0 });
    TASK_COUNT.store(2, Ordering::Relaxed);
}

/// 할 일이 없을 때 도는 태스크: 다음 인터럽트까지 CPU를 재워요(전기를 아껴요).
fn idle_task(_: usize) {
    loop {
        unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
    }
}

/// 새 태스크를 만들어 목록 끝에 넣어요. 다음 차례가 오면 실행돼요.
/// want_panel이면 화면 위쪽 칸을 하나 줘요. 칸이 다 차 있으면 None.
pub fn spawn(name: &'static str, entry: Entry, want_panel: bool) -> Option<u64> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut()?;
    let panel = if want_panel {
        // 아직 누구도 안 쓰는 칸을 찾아요. 칸 번호를 태스크 함수의 인자로 넘겨요.
        Some((0..PANELS).find(|p| s.tasks.iter().all(|t| t.panel != Some(*p)))?)
    } else {
        None
    };
    let id = s.next_id;
    s.next_id += 1;
    s.tasks.push(Task::new(id, name, entry, panel.unwrap_or(0), panel));
    TASK_COUNT.store(s.tasks.len(), Ordering::Relaxed);
    Some(id)
}

/// 지금 실행 중인 태스크의 id.
pub fn current_id() -> u64 {
    SCHED.lock().as_ref().map_or(0, |s| s.current)
}

/// ps 명령용: 태스크 목록을 복사해서 돌려줘요.
/// 화면에 찍는 동안 스케줄러 락을 잡고 있지 않으려고 복사해요.
pub struct TaskInfo {
    pub id: u64,
    pub name: &'static str,
    pub state: State,
    pub cpu_ticks: u64,
    pub stack_bytes: usize,
}

pub fn snapshot() -> Vec<TaskInfo> {
    let guard = SCHED.lock();
    let s = guard.as_ref().unwrap();
    s.tasks
        .iter()
        .map(|t| TaskInfo {
            id: t.id,
            name: t.name,
            state: t.state,
            cpu_ticks: t.cpu_ticks,
            stack_bytes: t.stack.as_ref().map_or(0, |st| st.len()),
        })
        .collect()
}

/// kill 명령: 태스크를 끝난 상태로 표시해요. 실제 정리(스택 회수)는 다음 전환 때 해요.
/// 지금 실행 중인 자기 자신과 idle, 셸은 끝낼 수 없어요.
pub fn kill(id: u64) -> Result<&'static str, &'static str> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    if id == SHELL || id == IDLE {
        return Err("shell and idle cannot be killed");
    }
    if id == s.current {
        return Err("a task cannot kill itself here");
    }
    match s.tasks.iter_mut().find(|t| t.id == id) {
        None => Err("no such task"),
        Some(t) if t.state == State::Finished => Err("already finished"),
        Some(t) => {
            // 이 태스크는 지금 실행 중이 아니니(CPU가 하나고 지금은 우리가 실행 중)
            // 어딘가 안전한 곳(전환 지점)에서 멈춰 있어요. 다시 실행만 안 하면 돼요.
            t.state = State::Finished;
            Ok(t.name)
        }
    }
}

/// 지금 태스크를 ticks만큼 재워요. 그동안 다른 태스크가 CPU를 써요.
pub fn sleep(ticks: u64) {
    let now = crate::interrupts::TICKS.load(Ordering::Relaxed);
    block_current(State::Sleeping { until: now + ticks });
}

/// 키보드 입력을 기다려요. ready()가 이미 참이면 바로 돌아와요.
///
/// "확인"과 "잠들기" 사이에 인터럽트가 끼어들면 안 돼요. 확인했을 때는 입력이 없었는데,
/// 잠들기 직전에 키보드 인터럽트가 와서 깨우고 지나가면, 우리는 그 뒤에 잠들어서
/// 아무도 깨워 주지 않아요("잃어버린 깨우기"). 그래서 둘 다 인터럽트를 끈 채로 해요.
pub fn wait_for_key(ready: fn() -> bool) {
    without_interrupts(|| {
        if !ready() {
            block_current(State::WaitingForKey);
        }
    });
}

/// 키보드 인터럽트가 불러요: 입력을 기다리던 태스크를 깨워요.
pub fn wake_key_waiters() {
    let mut guard = SCHED.lock();
    if let Some(s) = guard.as_mut() {
        for t in s.tasks.iter_mut().filter(|t| t.state == State::WaitingForKey) {
            t.state = State::Ready;
        }
    }
}

/// 지금 태스크를 끝내요. task_start가 태스크 함수가 끝나면 불러요.
pub fn exit_current() -> ! {
    {
        let mut guard = SCHED.lock();
        let s = guard.as_mut().unwrap();
        let id = s.current;
        let task = s.tasks.iter_mut().find(|t| t.id == id).unwrap();
        task.state = State::Finished;
        serial_println!("[sched] 태스크 #{} {} 끝남", id, task.name);
    }
    // 자기 스택은 자기가 지울 수 없어요(지금 그 위에서 실행 중이니까요).
    // 다른 태스크로 넘어간 뒤 스케줄러가 대신 지워 줘요.
    block_current(State::Finished);
    unreachable!("finished task was scheduled again");
}

/// 지금 태스크의 상태를 바꾸고 다른 태스크에게 CPU를 넘겨요.
fn block_current(state: State) {
    without_interrupts(|| {
        {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            let id = s.current;
            s.tasks.iter_mut().find(|t| t.id == id).unwrap().state = state;
        }
        schedule();
        // 다시 차례가 오면 여기서 이어서 실행돼요. 그다음 인터럽트가 원래대로 켜져요.
    });
}

/// 타이머 인터럽트 처리 함수가 매번 불러요(인터럽트는 꺼져 있어요).
pub fn on_timer_tick(now: u64) {
    let switch = {
        let mut guard = SCHED.lock();
        let Some(s) = guard.as_mut() else { return };
        // 1. 잘 시간이 다 된 태스크를 깨워요.
        for t in s.tasks.iter_mut() {
            if let State::Sleeping { until } = t.state {
                if now >= until {
                    t.state = State::Ready;
                }
            }
        }
        // 2. 지금 태스크의 CPU 사용 시간을 세고, 차례를 다 썼는지 봐요.
        let id = s.current;
        if let Some(t) = s.tasks.iter_mut().find(|t| t.id == id) {
            t.cpu_ticks += 1;
        }
        s.slice_used += 1;
        // idle은 다른 태스크가 깨어나면 바로 비켜 줘요.
        s.slice_used >= TIME_SLICE_TICKS || id == IDLE
    };
    if switch {
        schedule();
    }
}

/// 다음 태스크를 골라 전환해요. 반드시 인터럽트가 꺼진 상태에서 불러야 해요.
fn schedule() {
    let (old_rsp, new_rsp) = {
        let mut guard = SCHED.lock();
        let s = guard.as_mut().unwrap();
        s.slice_used = 0;

        // 1. 끝난 태스크를 치워요. 지금 실행 중인 태스크는 빼고요(그 스택 위에 있으니까요).
        reap(s);

        // 2. 지금 태스크가 계속 실행할 수 있는 상태였다면 줄 끝으로 돌려보내요.
        let cur = s.tasks.iter().position(|t| t.id == s.current).unwrap();
        if s.tasks[cur].state == State::Running {
            s.tasks[cur].state = State::Ready;
        }

        // 3. 지금 태스크 바로 다음부터 한 바퀴 돌며 Ready인 태스크를 찾아요(라운드 로빈).
        //    한 바퀴 끝에는 자기 자신도 후보예요. idle은 건너뛰어요.
        let n = s.tasks.len();
        let next = (1..=n)
            .map(|step| (cur + step) % n)
            .find(|&i| s.tasks[i].id != IDLE && s.tasks[i].state == State::Ready)
            .unwrap_or_else(|| s.tasks.iter().position(|t| t.id == IDLE).unwrap()); // 아무도 없으면 idle
        s.tasks[next].state = State::Running;
        if next == cur {
            return; // 그대로 계속 실행
        }
        s.current = s.tasks[next].id;
        SWITCHES.fetch_add(1, Ordering::Relaxed);
        let old_rsp = &mut s.tasks[cur].rsp as *mut u64;
        (old_rsp, s.tasks[next].rsp)
        // 여기서 락이 풀려요. 인터럽트는 여전히 꺼져 있어서 아무도 끼어들지 못해요.
    };
    // old_rsp는 목록(Vec) 안을 가리켜요. 전환 직후 바로 쓰고 버리니 괜찮아요.
    unsafe { switch_context(old_rsp, new_rsp) };
}

/// Finished 태스크를 목록에서 빼고 스택(힙 메모리)과 화면 칸을 돌려받아요.
fn reap(s: &mut Scheduler) {
    let current = s.current;
    let before = s.tasks.len();
    s.tasks.retain(|t| {
        let dead = t.state == State::Finished && t.id != current;
        if dead {
            if let Some(panel) = t.panel {
                vga::clear_panel(panel);
            }
            serial_println!("[sched] 태스크 #{} {} 정리: 스택 {} 바이트 회수", t.id, t.name, t.stack.as_ref().map_or(0, |st| st.len()));
        }
        !dead // retain이 false인 태스크를 버리면서 스택 Box도 drop돼요
    });
    let removed = before - s.tasks.len();
    if removed > 0 {
        REAPED.fetch_add(removed as u64, Ordering::Relaxed);
        TASK_COUNT.store(s.tasks.len(), Ordering::Relaxed);
    }
}
