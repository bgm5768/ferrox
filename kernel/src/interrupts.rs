//! IDT(인터럽트 디스크립터 테이블)와 인터럽트 처리 함수들.
//!
//! IDT는 "인터럽트 번호 -> 처리 함수 주소" 표예요. 칸이 256개 있어요.
//!   - 0~31번: CPU 예외 (0으로 나누기, 페이지 폴트 등). 번호가 정해져 있어요.
//!   - 32번 이후: 우리가 마음대로 쓰는 번호. PIC가 타이머(32), 키보드(33)를 보내요.
//!
//! 처리 함수는 `extern "x86-interrupt"` 방식으로 만들어요. 보통 함수와 달리,
//! 모든 레지스터를 저장했다가 되돌려 놓고 `ret` 대신 `iretq`로 돌아가요.
//! 인터럽트는 아무 때나 끼어들기 때문에, 원래 하던 일이 아무것도 모르게 해야 하거든요.
//!
//! 4단계에서 바뀐 점
//!   - 0x80번: 시스템 호출 입구. 링 3에서도 부를 수 있게 문을 열어 둔(DPL 3) 유일한 칸이에요.
//!   - 사용자 프로그램이 일으킨 예외(잘못된 메모리, 금지된 명령, 0으로 나누기)는 커널을 멈추지 않고
//!     그 프로세스만 끝내요. 예외가 링 3에서 났는지는 CPU가 쌓아 준 cs의 아래 2비트로 알아요.
//!   - 더블 폴트가 커널 스택의 보호 페이지 때문이면 그 태스크만 끝내요.
//!   - 키보드의 Ctrl+C가 앞에서 돌던 사용자 프로그램을 끝내요.

use crate::gdt::{TablePointer, DOUBLE_FAULT_IST, KERNEL_CODE};
use crate::pic::{self, KEYBOARD_VECTOR, TIMER_VECTOR};
use crate::scheduler::EXIT_FAULT;
use crate::{keyboard, kstack, memory, println, process, scheduler, serial_println, console};
use core::arch::asm;
use core::fmt;
use core::mem::size_of;
use core::sync::atomic::{AtomicU64, Ordering};

/// 인터럽트가 걸리면 CPU가 스택에 자동으로 쌓아 두는 값 5개.
/// 처리가 끝나면 iretq가 이 값으로 원래 자리에 돌아가요.
#[repr(C)]
pub struct InterruptStackFrame {
    pub instruction_pointer: u64, // 멈춘 곳(또는 다음 명령)의 주소
    pub code_segment: u64,
    pub cpu_flags: u64,
    pub stack_pointer: u64,
    pub stack_segment: u64,
}

impl fmt::Debug for InterruptStackFrame {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "rip={:#x} rsp={:#x} flags={:#x}",
            self.instruction_pointer, self.stack_pointer, self.cpu_flags
        )
    }
}

/// IDT 한 칸(16바이트). 처리 함수 주소가 세 조각으로 나뉘어 들어가요.
#[derive(Clone, Copy)]
#[repr(C)]
struct IdtEntry {
    offset_low: u16,
    selector: u16, // 처리 함수를 실행할 코드 세그먼트
    options: u16,  // IST 번호, 게이트 종류, 존재 비트
    offset_mid: u16,
    offset_high: u32,
    _reserved: u32,
}

impl IdtEntry {
    const EMPTY: IdtEntry = IdtEntry {
        offset_low: 0,
        selector: 0,
        options: 0,
        offset_mid: 0,
        offset_high: 0,
        _reserved: 0,
    };

    fn new(handler: u64, ist: u8) -> IdtEntry {
        IdtEntry::with_privilege(handler, ist, 0)
    }

    /// dpl = 이 칸을 `int n` 명령으로 직접 부를 수 있는 가장 낮은 권한.
    /// 0이면 커널만, 3이면 사용자 프로그램도 부를 수 있어요. 하드웨어 인터럽트와 CPU 예외는
    /// dpl과 상관없이 언제나 들어와요. dpl은 "소프트웨어로 부르는 것"만 막아요.
    fn with_privilege(handler: u64, ist: u8, dpl: u16) -> IdtEntry {
        // 0xE = 인터럽트 게이트: 들어올 때 CPU가 인터럽트를 자동으로 꺼 줘요.
        // 0x8000 = 존재 비트. 13~14번 비트 = dpl. 아래 3비트는 IST 번호(0이면 지금 스택을 써요).
        let options = 0x8000 | (dpl << 13) | (0xE << 8) | (ist as u16 & 0b111);
        IdtEntry {
            offset_low: handler as u16,
            selector: KERNEL_CODE,
            options,
            offset_mid: (handler >> 16) as u16,
            offset_high: (handler >> 32) as u32,
            _reserved: 0,
        }
    }
}

/// CPU 예외 번호들.
const DIVIDE_ERROR: usize = 0;
const NMI: usize = 2;
const BREAKPOINT: usize = 3;
const INVALID_OPCODE: usize = 6;
const DOUBLE_FAULT: usize = 8;
const GENERAL_PROTECTION: usize = 13;
const PAGE_FAULT: usize = 14;
/// 시스템 호출 번호. 리눅스가 옛날에 쓰던 번호를 따라 했어요.
pub const SYSCALL_VECTOR: usize = 0x80;

static mut IDT: [IdtEntry; 256] = [IdtEntry::EMPTY; 256];

/// IDT를 채우고 CPU에 등록해요.
pub fn init() {
    unsafe {
        let idt = &mut *(&raw mut IDT);
        idt[DIVIDE_ERROR] = IdtEntry::new(divide_error_handler as *const () as u64, 0);
        idt[BREAKPOINT] = IdtEntry::new(breakpoint_handler as *const () as u64, 0);
        idt[INVALID_OPCODE] = IdtEntry::new(invalid_opcode_handler as *const () as u64, 0);
        // 더블 폴트만 비상 스택(IST 1번)을 써요.
        idt[DOUBLE_FAULT] = IdtEntry::new(double_fault_handler as *const () as u64, DOUBLE_FAULT_IST);
        idt[GENERAL_PROTECTION] = IdtEntry::new(general_protection_handler as *const () as u64, 0);
        idt[PAGE_FAULT] = IdtEntry::new(page_fault_handler as *const () as u64, 0);
        // (48단계) 전에는 칸이 비어 있던 예외들
        idt[1] = IdtEntry::new(debug_handler as *const () as u64, 0);
        idt[10] = IdtEntry::new(invalid_tss_handler as *const () as u64, 0);
        idt[11] = IdtEntry::new(segment_not_present_handler as *const () as u64, 0);
        idt[12] = IdtEntry::new(stack_segment_handler as *const () as u64, 0);
        idt[16] = IdtEntry::new(x87_handler as *const () as u64, 0);
        idt[17] = IdtEntry::new(alignment_handler as *const () as u64, 0);
        idt[19] = IdtEntry::new(simd_handler as *const () as u64, 0);
        // (12단계) 타이머와 키보드는 어셈블리 입구(아래)를 거쳐요. 사용자 모드로 돌아가기 직전에
        // 시그널 처리 함수를 부를 수 있게 레지스터를 전부 쌓아 두려고요.
        idt[TIMER_VECTOR as usize] = IdtEntry::new(timer_entry as *const () as u64, 0);
        idt[KEYBOARD_VECTOR as usize] = IdtEntry::new(keyboard_entry as *const () as u64, 0);
        // 사용자 프로그램이 `int 0x80`으로 부를 수 있게 dpl 3으로 열어 둬요.
        idt[SYSCALL_VECTOR] = IdtEntry::with_privilege(crate::syscall::syscall_entry as *const () as u64, 0, 3);
        // (14단계) CPU끼리 보내는 인터럽트와 AP의 타이머
        idt[NMI] = IdtEntry::new(nmi_handler as *const () as u64, DOUBLE_FAULT_IST);
        idt[crate::smp::VECTOR_FLUSH as usize] = IdtEntry::new(crate::smp::flush_handler as *const () as u64, 0);
        idt[crate::smp::VECTOR_SPURIOUS as usize] = IdtEntry::new(crate::smp::spurious_handler as *const () as u64, 0);
        idt[crate::smp::VECTOR_RESCHED as usize] = IdtEntry::new(resched_entry as *const () as u64, 0);
        idt[crate::smp::VECTOR_LAPIC_TIMER as usize] = IdtEntry::new(lapic_timer_entry as *const () as u64, 0);
    }
    load_idt();
}

/// IDT를 이 CPU에 올려요. (14단계) 다른 CPU(AP)도 같은 IDT를 써요.
pub fn load_idt() {
    unsafe {
        let idt = &mut *(&raw mut IDT);
        let pointer = TablePointer {
            limit: (size_of::<[IdtEntry; 256]>() - 1) as u16,
            base: idt.as_ptr() as u64,
        };
        asm!("lidt [{}]", in(reg) &pointer, options(readonly, nostack, preserves_flags));
    }
}

// ---------------------------------------------------------------------------
// 인터럽트 켜고 끄기
// ---------------------------------------------------------------------------

/// CPU가 하드웨어 인터럽트를 받기 시작해요 (sti = set interrupt flag).
pub fn enable() {
    unsafe { asm!("sti", options(nomem, nostack)) };
}

/// 잠깐 인터럽트를 끈 채로 f를 실행해요.
///
/// 왜 필요할까요? 본 코드가 화면 락을 잡고 글자를 쓰는 도중에 키보드 인터럽트가 와서
/// 처리 함수도 화면 락을 잡으려 하면, 본 코드는 영원히 다시 실행되지 못하니
/// 락도 영원히 안 풀려요(데드락). 락을 잡는 동안만 인터럽트를 막으면 해결돼요.
///
/// 3단계부터 공유 데이터는 대부분 `lock::IrqLock`이 알아서 인터럽트를 꺼요.
/// 이 함수는 락 없이 "확인하고 잠들기"처럼 여러 단계를 한 번에 해야 할 때 써요.
pub fn without_interrupts<R>(f: impl FnOnce() -> R) -> R {
    let was_enabled = crate::lock::interrupts_enabled();
    if was_enabled {
        unsafe { asm!("cli", options(nomem, nostack)) };
    }
    let result = f();
    if was_enabled {
        enable();
    }
    result
}

// ---------------------------------------------------------------------------
// CPU 예외 처리 함수
// ---------------------------------------------------------------------------

/// 3번: int3 명령이 실행되면 와요. 디버거가 중단점을 걸 때 쓰는 명령이에요.
/// 처리하고 나면 커널은 아무 일 없었다는 듯이 다음 줄부터 계속 실행돼요.
extern "x86-interrupt" fn breakpoint_handler(frame: InterruptStackFrame) {
    println!("[exception] BREAKPOINT caught at {:#x}, continuing", frame.instruction_pointer);
    serial_println!("[예외] 중단점(int3)을 잡았어요: {:?}", frame);
}

/// 8번: 예외를 처리하는 도중에 또 예외가 나면 와요.
/// 이 함수는 IST 비상 스택에서 실행되니 원래 스택이 망가져 있어도 괜찮아요.
///
/// 4단계: 커널 스택이 넘쳐 보호 페이지를 건드리면 페이지 폴트가 나는데, CPU가 그 페이지 폴트
/// 정보를 같은 (넘친) 스택에 쌓으려다 또 실패해서 더블 폴트가 돼요. 이때 CR2에는 보호 페이지
/// 주소가 남아 있어요. 그 경우엔 그 태스크만 끝내고 커널은 계속 돌아요.
/// 이 함수는 돌아가지 않아요(넘친 스택으로 돌아갈 수는 없으니까요). 다른 태스크로 넘어가요.
extern "x86-interrupt" fn double_fault_handler(frame: InterruptStackFrame, _code: u64) -> ! {
    let address = read_cr2();
    serial_println!("[예외] 더블 폴트! cr2={:#x} {:?}", address, frame);
    if kstack::is_guard_page(address) {
        // 넘친 게 타이머 인터럽트를 받던 순간이었다면 그 인터럽트의 EOI가 영영 안 가요.
        // 그러면 PIC가 다음 타이머를 안 보내니, 여기서 대신 보내요(처리 중인 게 없으면 아무 일도 안 해요).
        pic::end_of_interrupt(TIMER_VECTOR);
        let id = scheduler::current_id();
        console::kernel_message(format_args!(
            "task #{} overflowed its kernel stack (guard page {:#x})",
            id, address
        ));
        scheduler::exit_current(EXIT_FAULT);
    }
    panic!("DOUBLE FAULT (ran on the emergency IST stack)\n{:?}", frame);
}

/// 예외가 사용자 모드(링 3)에서 났나요? CPU가 쌓아 준 cs의 아래 2비트가 그때의 권한이에요.
fn from_user(frame: &InterruptStackFrame) -> bool {
    frame.code_segment & 3 == 3
}

/// 사용자 프로그램이 규칙을 어겼어요. 커널은 멈추지 않고 그 프로세스만 끝내요.
/// 화면에 빨간 글씨로 이유를 남겨요. 이 함수는 돌아가지 않아요.
fn kill_user(what: &str, frame: &InterruptStackFrame) -> ! {
    let id = scheduler::current_id();
    let name = scheduler::with_current(|t| t.name.clone());
    console::kernel_message(format_args!("process #{} {} killed: {}", id, name, what));
    serial_println!("[kernel] #{} {} 강제 종료: {} ({:?})", id, name, what, frame);
    scheduler::exit_current(EXIT_FAULT);
}

/// 사용자 코드의 rip 자리에 있는 첫 바이트를 봐요(어떤 명령이었는지 설명하려고요).
/// 그 페이지가 사용자 페이지로 매핑돼 있을 때만 읽어요.
fn user_byte_at(address: u64) -> Option<u8> {
    let t = memory::translate(memory::current_l4(), address)?;
    t.user.then(|| unsafe { *(memory::phys_to_virt(t.physical) as *const u8) })
}

/// 0번: 0으로 나누기
extern "x86-interrupt" fn divide_error_handler(frame: InterruptStackFrame) {
    let _bkl = crate::smp::bkl_enter_at(crate::smp::SITE_EXCEPTION);
    if from_user(&frame) {
        kill_user("divide by zero", &frame);
    }
    panic!("DIVIDE ERROR\n{:?}", frame);
}

/// 6번: CPU가 모르는 명령(ud2 같은)
extern "x86-interrupt" fn invalid_opcode_handler(frame: InterruptStackFrame) {
    let _bkl = crate::smp::bkl_enter_at(crate::smp::SITE_EXCEPTION);
    if from_user(&frame) {
        kill_user("invalid instruction", &frame);
    }
    panic!("INVALID OPCODE\n{:?}", frame);
}

/// 13번: 권한이나 세그먼트 규칙을 어기면 와요.
/// 사용자 모드에서 cli, hlt, in/out 같은 "특권 명령"을 쓰면 여기로 와요.
extern "x86-interrupt" fn general_protection_handler(frame: InterruptStackFrame, code: u64) {
    let _bkl = crate::smp::bkl_enter_at(crate::smp::SITE_EXCEPTION);
    if from_user(&frame) {
        let what = match user_byte_at(frame.instruction_pointer) {
            Some(0xfa) => "privileged instruction (cli)",
            Some(0xf4) => "privileged instruction (hlt)",
            Some(0xe4..=0xe7) | Some(0xec..=0xef) => "privileged instruction (port I/O)",
            Some(0x0f) => "privileged instruction",
            _ => "general protection fault",
        };
        kill_user(what, &frame);
    }
    panic!("GENERAL PROTECTION FAULT code={:#x}\n{:?}", code, frame);
}

/// (48단계) 드문 예외들도 제 칸에서 받아서 그 프로그램만 끝내요. 커널 안에서 났으면 #GP와 같아요.
fn rare_fault(what: &str, frame: &InterruptStackFrame, code: u64) {
    let _bkl = crate::smp::bkl_enter_at(crate::smp::SITE_EXCEPTION);
    if from_user(frame) {
        kill_user(what, frame);
    }
    panic!("{} code={:#x}\n{:?}", what, code, frame);
}

/// 1번: 한 명령씩 가기(TF). syscall 입구는 TF를 꺼서 커널 안에서는 오지 않아요. 와도 그냥 돌아가요.
extern "x86-interrupt" fn debug_handler(frame: InterruptStackFrame) {
    if from_user(&frame) {
        rare_fault("debug trap", &frame, 0);
    }
}

extern "x86-interrupt" fn invalid_tss_handler(frame: InterruptStackFrame, code: u64) {
    rare_fault("invalid task state", &frame, code);
}

extern "x86-interrupt" fn segment_not_present_handler(frame: InterruptStackFrame, code: u64) {
    rare_fault("segment not present", &frame, code);
}

extern "x86-interrupt" fn stack_segment_handler(frame: InterruptStackFrame, code: u64) {
    rare_fault("stack segment fault", &frame, code);
}

extern "x86-interrupt" fn x87_handler(frame: InterruptStackFrame) {
    rare_fault("floating point exception (x87)", &frame, 0);
}

extern "x86-interrupt" fn alignment_handler(frame: InterruptStackFrame, code: u64) {
    rare_fault("alignment check", &frame, code);
}

extern "x86-interrupt" fn simd_handler(frame: InterruptStackFrame) {
    rare_fault("floating point exception (SSE)", &frame, 0);
}

fn read_cr2() -> u64 {
    let address: u64;
    unsafe { core::arch::asm!("mov {}, cr2", out(reg) address, options(nomem, nostack, preserves_flags)) };
    address
}

/// 14번: 매핑되지 않았거나 권한이 없는 메모리를 건드리면 와요.
/// CR2 레지스터에 문제의 주소가, 에러 코드에 이유가 들어 있어요.
///   비트 0: 1이면 매핑은 있지만 권한 위반, 0이면 매핑이 없음
///   비트 1: 1이면 쓰기, 0이면 읽기
///   비트 2: 1이면 사용자 모드에서 남
///   비트 4: 1이면 명령을 가져오다가 남(실행 금지 페이지를 실행)
extern "x86-interrupt" fn page_fault_handler(frame: InterruptStackFrame, code: u64) {
    let address = read_cr2();
    // (14단계) 다른 CPU가 커널 안에 있으면 기다려요(페이지 테이블은 한 번에 한 CPU만 고쳐요).
    let _bkl = crate::smp::bkl_enter_at(crate::smp::SITE_FAULT);
    // (14단계) 다른 CPU가 이미 이 페이지를 고쳐 놨는데(COW 복사 등) 내 TLB에 옛 값이 남아서 난 폴트면,
    // TLB만 비우고 다시 해 보면 돼요.
    if from_user(&frame) && (memory::USER_START..memory::USER_END).contains(&address)
        && memory::access_allowed(memory::current_l4(), address, code & 2 != 0, code & 16 != 0)
    {
        unsafe { asm!("invlpg [{}]", in(reg) address, options(nostack, preserves_flags)) };
        return;
    }
    let action = if code & 16 != 0 { "execute" } else if code & 2 != 0 { "write" } else { "read" };
    // (8단계) 사용자 페이지에 "쓰기"를 하다가 권한 위반(비트 0과 1)이 났고, 그 페이지가 fork 뒤
    // 나눠 쓰는(copy-on-write) 페이지라면 잘못이 아니에요. 지금 복사해 주고 그냥 돌아가면,
    // CPU가 같은 명령을 다시 실행하고 이번에는 잘 써져요.
    if from_user(&frame) && code & 3 == 3 && (memory::USER_START..memory::USER_END).contains(&address)
        && crate::vm::break_cow(memory::current_l4(), address)
    {
        return;
    }
    // (11단계) 아직 안 붙인 페이지(스택이 자라는 곳, brk/mmap으로 받은 곳)를 처음 건드렸어요.
    // 그 구역에 맞는 권한으로 새 페이지를 붙이고 돌아가면 CPU가 같은 명령을 다시 실행해요.
    if from_user(&frame) && code & 1 == 0 && crate::vm::fault_in(address, code & 2 != 0, code & 16 != 0) {
        return;
    }
    if from_user(&frame) {
        use core::fmt::Write;
        let mut text = console::PanelText::new();
        let _ = if address >= memory::USER_END || address < memory::USER_START {
            if address < 0x1000 {
                write!(text, "null pointer {} at {:#x}", action, address)
            } else {
                write!(text, "tried to {} kernel memory at {:#x}", action, address)
            }
        } else if (process::USER_STACK_GUARD..process::USER_STACK_GUARD + memory::PAGE_SIZE).contains(&address) {
            write!(text, "stack overflow (hit guard page {:#x})", address)
        } else if code & 1 != 0 {
            write!(text, "{} not allowed at {:#x}", action, address)
        } else {
            write!(text, "{} of unmapped memory at {:#x}", action, address)
        };
        kill_user(text.as_str(), &frame);
    }
    let present = if code & 1 != 0 { "protection violation" } else { "page not mapped" };
    panic!("PAGE FAULT at {:#x} ({}, {})\n{:?}", address, action, present, frame);
}

// ---------------------------------------------------------------------------
// 하드웨어 인터럽트 처리 함수
// ---------------------------------------------------------------------------

/// 부팅 후 타이머 인터럽트가 온 횟수. 초당 TIMER_HZ번 늘어나요.
pub static TICKS: AtomicU64 = AtomicU64::new(0);

// 32번: 타이머. 횟수를 세고, 상태 표시줄을 그리고, 스케줄러에게 알려요.
//
// 3단계의 핵심: 스케줄러가 여기서 다른 태스크로 전환할 수 있어요.
// 그러면 이 함수는 "전환한 태스크가 다시 차례를 받을 때까지" 돌아오지 않아요.
// 지금 태스크의 레지스터와 iretq로 돌아갈 정보는 모두 지금 태스크의 스택에 남아 있어서,
// 나중에 다시 차례가 오면 아무 일 없었던 것처럼 iretq로 원래 하던 일에 돌아가요.
//
// 그래서 EOI는 전환하기 "전에" 보내야 해요. 다음 태스크가 이 함수로 돌아오지 않는
// 새 태스크라면, EOI를 안 보낸 PIC가 다음 타이머를 영영 안 보내거든요.
// (12단계) 타이머와 키보드 인터럽트 입구. syscall_entry와 같은 모양으로 레지스터를 쌓아요(syscall::Registers).
// 그러면 처리가 끝나고 사용자 모드로 돌아가기 직전에 signal::deliver가 rip/rsp를 처리 함수로 바꿀 수 있어요.
// 계속 돌던 프로그램(예: while(!flag);)도 Ctrl+C나 kill을 받으면 처리 함수가 곧바로 불려요.
core::arch::global_asm!(
    ".global timer_entry",
    "timer_entry:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    "mov rdi, rsp",
    "call {timer}",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    ".global keyboard_entry",
    "keyboard_entry:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    "mov rdi, rsp",
    "call {keyboard}",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    ".global lapic_timer_entry",
    "lapic_timer_entry:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    "mov rdi, rsp",
    "call {lapic_timer}",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    ".global resched_entry",
    "resched_entry:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    "mov rdi, rsp",
    "call {resched}",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    timer = sym timer_handler,
    keyboard = sym keyboard_handler,
    lapic_timer = sym lapic_timer_handler,
    resched = sym resched_handler,
);

unsafe extern "C" {
    fn timer_entry();
    fn keyboard_entry();
    fn lapic_timer_entry();
    fn resched_entry();
}

// (18단계) virtio-net 받기 줄 0~7의 MSI-X 인터럽트 입구. 줄 번호를 rsi에 담아 같은 처리 함수를 불러요.
core::arch::global_asm!(
    ".global netrx_entry_0",
    "netrx_entry_0:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    "mov rdi, rsp",
    "mov esi, 0",
    "call {netrx}",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    ".global netrx_entry_1",
    "netrx_entry_1:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    "mov rdi, rsp",
    "mov esi, 1",
    "call {netrx}",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    ".global netrx_entry_2",
    "netrx_entry_2:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    "mov rdi, rsp",
    "mov esi, 2",
    "call {netrx}",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    ".global netrx_entry_3",
    "netrx_entry_3:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    "mov rdi, rsp",
    "mov esi, 3",
    "call {netrx}",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    ".global netrx_entry_4",
    "netrx_entry_4:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    "mov rdi, rsp",
    "mov esi, 4",
    "call {netrx}",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    ".global netrx_entry_5",
    "netrx_entry_5:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    "mov rdi, rsp",
    "mov esi, 5",
    "call {netrx}",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    ".global netrx_entry_6",
    "netrx_entry_6:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    "mov rdi, rsp",
    "mov esi, 6",
    "call {netrx}",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    ".global netrx_entry_7",
    "netrx_entry_7:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    "mov rdi, rsp",
    "mov esi, 7",
    "call {netrx}",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    netrx = sym netrx_handler,
);

unsafe extern "C" {
    fn netrx_entry_0();
    fn netrx_entry_1();
    fn netrx_entry_2();
    fn netrx_entry_3();
    fn netrx_entry_4();
    fn netrx_entry_5();
    fn netrx_entry_6();
    fn netrx_entry_7();
}

const NETRX_ENTRIES: [unsafe extern "C" fn(); 8] = [netrx_entry_0, netrx_entry_1, netrx_entry_2, netrx_entry_3, netrx_entry_4, netrx_entry_5, netrx_entry_6, netrx_entry_7];

/// (18단계) 받기 줄 q의 MSI-X 번호(0x60 + q)에 입구를 걸어요.
pub fn set_netrx_vector(q: usize) {
    if q >= NETRX_ENTRIES.len() {
        return;
    }
    let vector = crate::virtio_net::RX_VECTOR_BASE as usize + q;
    without_interrupts(|| unsafe {
        let idt = &mut *(&raw mut IDT);
        idt[vector] = IdtEntry::new(NETRX_ENTRIES[q] as *const () as u64, 0);
    });
}

/// (18단계) virtio-net 받기 줄의 MSI-X 인터럽트. 로컬 APIC에 바로 온 인터럽트라 PIC이 아닌 APIC에 EOI를 보내요.
/// 이 CPU가 그 자리에서 받은 패킷을 처리하고(net::rx_irq), 깨운 태스크가 이 CPU 줄에 섰는데 놀고 있었다면 바로 넘겨요.
extern "C" fn netrx_handler(regs: &mut crate::syscall::Registers, q: usize) {
    crate::apic::eoi();
    crate::net::rx_irq(q);
    scheduler::preempt_idle();
    crate::signal::deliver(regs, None);
}

/// (15단계) 상태 줄을 마지막으로 그린 틱
static LAST_STATUS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

extern "C" fn timer_handler(regs: &mut crate::syscall::Registers) {
    let ticks = crate::clock::tick();
    // (15단계) 타이머는 큰 커널 잠금 없이 돌아요. 화면 그리기만 아직 잠금 아래라서, 잠금이 비어 있을 때만 그려요
    // (다른 CPU가 오래 쥐고 있으면 이번 틱은 건너뛰어요. 상태 줄이 한 번 늦게 바뀔 뿐이에요).
    if let Some(_bkl) = crate::smp::bkl_try_enter() {
        // 지난번에 못 그렸으면(잠금이 바빴으면) 다음에 잠금이 빌 때 바로 그려요.
        if ticks >= LAST_STATUS.load(Ordering::Relaxed) + 10 {
            LAST_STATUS.store(ticks, Ordering::Relaxed);
            console::draw_status(ticks);
        }
        console::tick(ticks);
    }
    pic::end_of_interrupt(TIMER_VECTOR);
    scheduler::on_timer_tick(ticks);
    crate::signal::deliver(regs, None);
}

/// (14단계) AP의 로컬 APIC 타이머(100 Hz). 전체 시계(TICKS)는 0번 CPU의 PIT이 세고,
/// 여기서는 이 CPU에서 도는 태스크의 시간 조각만 세요.
extern "C" fn lapic_timer_handler(regs: &mut crate::syscall::Registers) {
    crate::apic::eoi();
    crate::clock::tick_elsewhere();
    // (15단계) 큰 커널 잠금 없이: 스케줄러는 자기 락이 있어요.
    scheduler::on_cpu_tick();
    crate::signal::deliver(regs, None);
}

/// (14단계) 다른 CPU가 "할 일이 생겼어" 또는 "네가 돌리는 태스크가 끝났어"라고 알려 왔어요.
extern "C" fn resched_handler(regs: &mut crate::syscall::Registers) {
    crate::apic::eoi();
    scheduler::on_resched();
    crate::signal::deliver(regs, None);
}

/// (14단계) NMI: 다른 CPU가 패닉이 나서 모두 멈추라고 했어요.
extern "x86-interrupt" fn nmi_handler(_frame: InterruptStackFrame) {
    if crate::PANICKING.load(Ordering::Relaxed) {
        loop {
            unsafe { asm!("cli", "hlt", options(nomem, nostack)) };
        }
    }
}

/// (6단계) 네트워크 카드 인터럽트가 들어오는 번호. set_nic_irq가 정해요.
static NIC_VECTOR: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// (6단계) 네트워크 카드의 IRQ 선에 처리 함수를 걸고 PIC에서 그 선을 켜요.
/// PCI 장치는 IRQ 번호가 고정돼 있지 않아서(QEMU에서는 보통 11번) 부팅 때 정해요.
pub fn set_nic_irq(irq: u8) {
    let vector = pic::PIC1_OFFSET + irq;
    NIC_VECTOR.store(vector, Ordering::Relaxed);
    without_interrupts(|| unsafe {
        let idt = &mut *(&raw mut IDT);
        idt[vector as usize] = IdtEntry::new(nic_handler as *const () as u64, 0);
    });
    pic::unmask(irq);
}

/// (6단계) 네트워크 카드: 패킷이 왔거나, 보내기가 끝났거나, 링크 상태가 바뀌었어요.
/// 여기서는 원인 레지스터를 읽어 카드를 진정시키고, net 태스크를 깨우기만 해요.
/// 패킷 처리는 시간이 걸리니 인터럽트 안에서 하지 않고 net 태스크가 해요.
extern "x86-interrupt" fn nic_handler(_frame: InterruptStackFrame) {
    // (15단계) 큰 커널 잠금 없이: 카드는 NIC 락, 깨우기는 스케줄러 락으로 지켜요.
    crate::net::on_interrupt();
    pic::end_of_interrupt(NIC_VECTOR.load(Ordering::Relaxed));
    scheduler::wake_net_task();
    // 아무도 할 일이 없어서 idle이 hlt 중이었다면 다음 타이머(최대 10 ms)까지 기다리지 말고 바로 넘겨요.
    scheduler::preempt_idle();
}

/// (23단계) 시리얼(COM1, IRQ 4)로 들어온 글자를 키보드 글자처럼 터미널에 넘겨요.
/// microVM(Firecracker, QEMU microvm)에는 키보드가 없어서 시리얼이 유일한 입력이에요.
pub fn enable_serial_input() {
    let vector = pic::PIC1_OFFSET + 4;
    without_interrupts(|| unsafe {
        let idt = &mut *(&raw mut IDT);
        idt[vector as usize] = IdtEntry::new(serial_handler as *const () as u64, 0);
    });
    crate::serial::enable_input();
    pic::unmask(4);
}

extern "x86-interrupt" fn serial_handler(_frame: InterruptStackFrame) {
    let mut buf = [0u8; 64];
    let n = crate::serial::read_pending(&mut buf);
    pic::end_of_interrupt(pic::PIC1_OFFSET + 4);
    if n == 0 {
        return;
    }
    {
        // 키보드 처리 함수와 같은 규칙: 터미널 줄 규칙은 큰 커널 잠금 안에서 불러요.
        let _bkl = crate::smp::bkl_enter_at(crate::smp::SITE_KEYBOARD);
        let outcome = crate::tty::receive(&buf[..n]);
        if outcome.wake || outcome.signal.is_some() {
            scheduler::wake_key_waiters();
        }
        if let Some(sig) = outcome.signal {
            crate::tty::signal_foreground(sig);
        }
    }
    scheduler::preempt_idle();
}

/// 33번: 키보드. 키를 누르거나 뗄 때마다 와요.
/// 0x60번 포트에서 "스캔 코드"(어느 키가 눌렸는지를 나타내는 숫자)를 꼭 읽어야
/// 키보드가 다음 키를 보내 줘요.
extern "C" fn keyboard_handler(regs: &mut crate::syscall::Registers) {
    let _bkl = crate::smp::bkl_enter_at(crate::smp::SITE_KEYBOARD);
    let scancode = unsafe { crate::port::inb(0x60) };
    // (16단계) F12: 태스크와 CPU별 실행 대기열을 시리얼로 찍어요(고장 찾기용).
    if scancode == 0x58 {
        scheduler::debug_dump();
    }
    let bytes = keyboard::handle_scancode(scancode);
    // EOI를 먼저 보내요. Ctrl+C 처리에서 다른 태스크로 넘어갈 수 있거든요.
    pic::end_of_interrupt(KEYBOARD_VECTOR);
    if !bytes.as_slice().is_empty() {
        // (19단계) 바이트를 터미널 줄 규칙에 넘겨요. 읽을 것이 생기면 기다리던 프로세스를 깨우고,
        // Ctrl+C / Ctrl+\ / Ctrl+Z는 앞쪽(foreground) 프로세스 그룹에 SIGINT / SIGQUIT / SIGTSTP를 보내요.
        let outcome = crate::tty::receive(bytes.as_slice());
        if outcome.wake {
            scheduler::wake_key_waiters();
        }
        if let Some(sig) = outcome.signal {
            scheduler::wake_key_waiters();
            if crate::tty::signal_foreground(sig) {
                // 끝낸 것 중에 지금 돌던 프로세스가 있으면 바로 다른 태스크로 넘겨요.
                scheduler::reschedule();
            }
        }
    }
    crate::signal::deliver(regs, None);
}
