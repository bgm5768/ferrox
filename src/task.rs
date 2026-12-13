//! 태스크(커널 스레드)와 문맥 전환.
//!
//! 태스크 = "실행 중인 일 하나". 태스크마다 자기 스택이 따로 있어요.
//! CPU는 하나라서 한 순간에는 태스크 하나만 실행돼요. 다른 태스크로 넘어가려면
//! 지금 태스크의 CPU 상태를 어딘가 저장하고, 다음 태스크의 상태를 꺼내 와야 해요.
//! 이걸 "문맥 전환(context switch)"이라고 해요.
//!
//! 무엇을 저장해야 할까요? 전환은 항상 `switch_context`라는 "함수 호출"로 일어나요.
//! Rust/C 호출 규약에서 함수를 부르는 쪽은 이미 rax, rcx, rdx, rsi, rdi, r8~r11을
//! 망가져도 되는 레지스터로 여겨요(호출자 저장 레지스터). 그래서 우리는 나머지
//! "피호출자 저장 레지스터" 6개(rbx, rbp, r12~r15)와 스택 포인터(rsp)만 지키면 돼요.
//! rip(다음에 실행할 주소)는 `call`이 스택에 쌓아 둔 돌아갈 주소라서, 스택만 바꾸면 따라와요.
//! (타깃 설정에서 SSE를 껐으니 부동소수점 레지스터는 저장할 필요가 없어요.)

use alloc::boxed::Box;
use alloc::vec;
use core::arch::global_asm;

/// 태스크 하나의 스택 크기. 커널 태스크라 16 KiB면 충분해요.
pub const STACK_SIZE: usize = 16 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// 실행할 수 있고 차례를 기다리는 중
    Ready,
    /// 지금 CPU에서 실행 중 (항상 딱 하나)
    Running,
    /// 정해진 시각(타이머 틱)까지 자는 중
    Sleeping { until: u64 },
    /// 키보드 입력이 올 때까지 기다리는 중
    WaitingForKey,
    /// 끝났음. 스케줄러가 다음 차례에 스택을 돌려받고 목록에서 지워요.
    Finished,
}

impl State {
    pub fn name(&self) -> &'static str {
        match self {
            State::Ready => "ready",
            State::Running => "running",
            State::Sleeping { .. } => "sleeping",
            State::WaitingForKey => "wait-key",
            State::Finished => "finished",
        }
    }
}

/// 태스크가 처음 실행할 함수. 인자 하나(usize)를 받아요.
pub type Entry = fn(usize);

pub struct Task {
    pub id: u64,
    pub name: &'static str,
    pub state: State,
    /// 이 태스크가 쉬고 있을 때의 스택 포인터. 레지스터들은 이 주소 위에 쌓여 있어요.
    pub rsp: u64,
    /// 스택 메모리(힙에서 받아요). 부팅할 때부터 돌던 셸 태스크는 부트로더 스택을 써서 None이에요.
    pub stack: Option<Box<[u8]>>,
    /// 화면 위쪽 태스크 칸 번호(없으면 None)
    pub panel: Option<usize>,
    /// 이 태스크가 실행 중일 때 타이머가 몇 번 울렸는지 = 대략 쓴 CPU 시간
    pub cpu_ticks: u64,
}

impl Task {
    /// 부팅할 때부터 돌고 있던 흐름(kernel_main)을 태스크로 등록해요.
    /// 처음 다른 태스크로 바뀌는 순간 rsp가 채워져요.
    pub fn from_boot(id: u64, name: &'static str) -> Task {
        Task { id, name, state: State::Running, rsp: 0, stack: None, panel: None, cpu_ticks: 0 }
    }

    /// 새 태스크를 만들어요. 스택을 "방금 switch_context가 레지스터를 저장한 모양"으로
    /// 미리 꾸며 두면, 처음 전환될 때 switch_context가 그걸 꺼내서 task_trampoline으로 `ret`해요.
    ///
    /// 스택 꼭대기(높은 주소)부터 이렇게 쌓아요.
    ///   [top-8 ] task_trampoline 주소   <- ret이 여기로 점프
    ///   [top-16] rbp = 0
    ///   [top-24] rbx = 0
    ///   [top-32] r12 = entry 함수 주소  <- 트램펄린이 꺼내 써요
    ///   [top-40] r13 = arg
    ///   [top-48] r14 = 0
    ///   [top-56] r15 = 0               <- rsp가 여기를 가리켜요
    pub fn new(id: u64, name: &'static str, entry: Entry, arg: usize, panel: Option<usize>) -> Task {
        let mut stack = vec![0u8; STACK_SIZE].into_boxed_slice();
        // 스택 꼭대기는 16바이트 경계에 맞춰요(호출 규약이 요구해요).
        let top = (stack.as_mut_ptr() as u64 + STACK_SIZE as u64) & !0xf;
        let frame: [u64; 7] = [
            0,                                     // r15
            0,                                     // r14
            arg as u64,                            // r13
            entry as *const () as u64,             // r12
            0,                                     // rbx
            0,                                     // rbp
            task_trampoline as *const () as u64,   // 돌아갈 주소
        ];
        let rsp = top - 8 * frame.len() as u64;
        unsafe { (rsp as *mut [u64; 7]).write(frame) };
        Task { id, name, state: State::Ready, rsp, stack: Some(stack), panel, cpu_ticks: 0 }
    }
}

// ---------------------------------------------------------------------------
// 어셈블리 부분
// ---------------------------------------------------------------------------

unsafe extern "C" {
    /// 지금 태스크의 레지스터를 스택에 저장하고 rsp를 *old_rsp에 적은 다음,
    /// new_rsp로 스택을 바꿔서 그 태스크의 레지스터를 꺼내고 돌아가요.
    /// 호출한 쪽에서 보면 "함수를 불렀는데 한참 뒤에(다시 차례가 왔을 때) 돌아오는" 모양이에요.
    pub fn switch_context(old_rsp: *mut u64, new_rsp: u64);
    fn task_trampoline();
}

global_asm!(
    ".global switch_context",
    "switch_context:", // rdi = old_rsp를 적을 곳, rsi = new_rsp
    // 1. 지금 태스크의 피호출자 저장 레지스터를 자기 스택에 쌓아요.
    "push rbp",
    "push rbx",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    // 2. 스택 포인터를 태스크 구조체에 적어 둬요.
    "mov [rdi], rsp",
    // 3. 다른 태스크의 스택으로 갈아타요. 이 줄부터는 다른 태스크예요.
    "mov rsp, rsi",
    // 4. 그 태스크가 예전에 쌓아 둔 레지스터를 꺼내요(쌓은 순서의 반대).
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop rbx",
    "pop rbp",
    // 5. 그 태스크가 switch_context를 불렀던 곳으로 돌아가요.
    //    처음 실행되는 태스크라면 Task::new가 넣어 둔 task_trampoline으로 가요.
    "ret",
    "",
    ".global task_trampoline",
    "task_trampoline:",
    // 새 태스크의 첫 출발점. r12 = entry, r13 = arg (Task::new가 넣어 둠)
    "mov rdi, r12",
    "mov rsi, r13",
    "call {start}",
    "ud2", // task_start는 돌아오지 않아요. 혹시 돌아오면 일부러 예외를 내요.
    start = sym task_start,
);

/// 모든 새 태스크가 처음 실행하는 Rust 함수.
/// entry는 어셈블리에서 숫자로 넘어와서, 여기서 다시 함수 포인터로 바꿔요.
extern "C" fn task_start(entry: usize, arg: usize) -> ! {
    let entry: Entry = unsafe { core::mem::transmute(entry) };
    // 스케줄러는 인터럽트를 끈 채로 전환해요. 새 태스크는 돌아갈 인터럽트 처리 함수가
    // 없으니(iretq로 IF가 복원되지 않으니) 여기서 직접 켜야 타이머가 다시 와요.
    unsafe { core::arch::asm!("sti", options(nomem, nostack)) };
    entry(arg);
    // 함수가 끝나면 태스크도 끝. 스케줄러에게 알리고 다시는 돌아오지 않아요.
    crate::scheduler::exit_current()
}
