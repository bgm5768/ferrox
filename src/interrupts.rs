//! IDT(인터럽트 디스크립터 테이블)와 인터럽트 처리 함수들.
//!
//! IDT는 "인터럽트 번호 -> 처리 함수 주소" 표예요. 칸이 256개 있어요.
//!   - 0~31번: CPU 예외 (0으로 나누기, 페이지 폴트 등). 번호가 정해져 있어요.
//!   - 32번 이후: 우리가 마음대로 쓰는 번호. PIC가 타이머(32), 키보드(33)를 보내요.
//!
//! 처리 함수는 `extern "x86-interrupt"` 방식으로 만들어요. 보통 함수와 달리,
//! 모든 레지스터를 저장했다가 되돌려 놓고 `ret` 대신 `iretq`로 돌아가요.
//! 인터럽트는 아무 때나 끼어들기 때문에, 원래 하던 일이 아무것도 모르게 해야 하거든요.

use crate::gdt::{TablePointer, DOUBLE_FAULT_IST, KERNEL_CODE};
use crate::pic::{self, KEYBOARD_VECTOR, TIMER_VECTOR};
use crate::{keyboard, println, scheduler, serial_println, vga};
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
        // 0xE = 인터럽트 게이트: 들어올 때 CPU가 인터럽트를 자동으로 꺼 줘요.
        // 0x8000 = 존재 비트. 아래 3비트는 IST 번호(0이면 지금 스택을 그대로 써요).
        let options = 0x8000 | (0xE << 8) | (ist as u16 & 0b111);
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
const BREAKPOINT: usize = 3;
const DOUBLE_FAULT: usize = 8;
const GENERAL_PROTECTION: usize = 13;
const PAGE_FAULT: usize = 14;

static mut IDT: [IdtEntry; 256] = [IdtEntry::EMPTY; 256];

/// IDT를 채우고 CPU에 등록해요.
pub fn init() {
    unsafe {
        let idt = &mut *(&raw mut IDT);
        idt[BREAKPOINT] = IdtEntry::new(breakpoint_handler as *const () as u64, 0);
        // 더블 폴트만 비상 스택(IST 1번)을 써요.
        idt[DOUBLE_FAULT] = IdtEntry::new(double_fault_handler as *const () as u64, DOUBLE_FAULT_IST);
        idt[GENERAL_PROTECTION] = IdtEntry::new(general_protection_handler as *const () as u64, 0);
        idt[PAGE_FAULT] = IdtEntry::new(page_fault_handler as *const () as u64, 0);
        idt[TIMER_VECTOR as usize] = IdtEntry::new(timer_handler as *const () as u64, 0);
        idt[KEYBOARD_VECTOR as usize] = IdtEntry::new(keyboard_handler as *const () as u64, 0);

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
/// 되돌아갈 수 없는 상황이라 화면에 알리고 멈춰요.
extern "x86-interrupt" fn double_fault_handler(frame: InterruptStackFrame, _code: u64) -> ! {
    serial_println!("[예외] 더블 폴트! {:?}", frame);
    panic!("DOUBLE FAULT (ran on the emergency IST stack)\n{:?}", frame);
}

/// 13번: 권한이나 세그먼트 규칙을 어기면 와요.
extern "x86-interrupt" fn general_protection_handler(frame: InterruptStackFrame, code: u64) {
    panic!("GENERAL PROTECTION FAULT code={:#x}\n{:?}", code, frame);
}

/// 14번: 매핑되지 않았거나 권한이 없는 메모리를 건드리면 와요.
/// CR2 레지스터에 문제의 주소가, 에러 코드에 이유가 들어 있어요.
extern "x86-interrupt" fn page_fault_handler(frame: InterruptStackFrame, code: u64) {
    let address: u64;
    unsafe { asm!("mov {}, cr2", out(reg) address, options(nomem, nostack, preserves_flags)) };
    let present = if code & 1 != 0 { "protection violation" } else { "page not mapped" };
    let action = if code & 2 != 0 { "write" } else { "read" };
    panic!("PAGE FAULT at {:#x} ({}, {})\n{:?}", address, action, present, frame);
}

// ---------------------------------------------------------------------------
// 하드웨어 인터럽트 처리 함수
// ---------------------------------------------------------------------------

/// 부팅 후 타이머 인터럽트가 온 횟수. 초당 TIMER_HZ번 늘어나요.
pub static TICKS: AtomicU64 = AtomicU64::new(0);

/// 32번: 타이머. 횟수를 세고, 상태 표시줄을 그리고, 스케줄러에게 알려요.
///
/// 3단계의 핵심: 스케줄러가 여기서 다른 태스크로 전환할 수 있어요.
/// 그러면 이 함수는 "전환한 태스크가 다시 차례를 받을 때까지" 돌아오지 않아요.
/// 지금 태스크의 레지스터와 iretq로 돌아갈 정보는 모두 지금 태스크의 스택에 남아 있어서,
/// 나중에 다시 차례가 오면 아무 일 없었던 것처럼 iretq로 원래 하던 일에 돌아가요.
///
/// 그래서 EOI는 전환하기 "전에" 보내야 해요. 다음 태스크가 이 함수로 돌아오지 않는
/// 새 태스크라면, EOI를 안 보낸 PIC가 다음 타이머를 영영 안 보내거든요.
extern "x86-interrupt" fn timer_handler(_frame: InterruptStackFrame) {
    let ticks = TICKS.fetch_add(1, Ordering::Relaxed) + 1;
    if ticks % 10 == 0 {
        vga::draw_status(ticks);
    }
    pic::end_of_interrupt(TIMER_VECTOR);
    scheduler::on_timer_tick(ticks);
}

/// 33번: 키보드. 키를 누르거나 뗄 때마다 와요.
/// 0x60번 포트에서 "스캔 코드"(어느 키가 눌렸는지를 나타내는 숫자)를 꼭 읽어야
/// 키보드가 다음 키를 보내 줘요.
extern "x86-interrupt" fn keyboard_handler(_frame: InterruptStackFrame) {
    let scancode = unsafe { crate::port::inb(0x60) };
    if keyboard::handle_scancode(scancode) {
        // 한 줄이 완성됐어요. 입력을 기다리며 자던 셸 태스크를 깨워요.
        scheduler::wake_key_waiters();
    }
    pic::end_of_interrupt(KEYBOARD_VECTOR);
}
