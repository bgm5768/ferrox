//! 8259 PIC(프로그래머블 인터럽트 컨트롤러)와 PIT 타이머 설정.
//!
//! 키보드, 타이머 같은 장치는 CPU에 직접 연결되지 않고 PIC를 거쳐요.
//! PC에는 PIC가 두 개(주 PIC, 보조 PIC) 있고, 각각 장치 8개씩 받아요(IRQ 0~15).
//!   - IRQ 0: 타이머(PIT)
//!   - IRQ 1: 키보드
//!
//! 문제는 PIC가 처음에 IRQ 0~7을 CPU 인터럽트 8~15번으로 보낸다는 점이에요.
//! 그 번호는 이미 CPU 예외(8번 = 더블 폴트!)가 쓰고 있어서, 32번 이후로 옮겨야 해요.

use crate::port::{inb, outb};

/// 주 PIC가 보내는 인터럽트 번호의 시작. IRQ 0 = 32번, IRQ 1 = 33번이에요.
pub const PIC1_OFFSET: u8 = 32;
pub const PIC2_OFFSET: u8 = PIC1_OFFSET + 8;

pub const TIMER_VECTOR: u8 = PIC1_OFFSET; // 32
pub const KEYBOARD_VECTOR: u8 = PIC1_OFFSET + 1; // 33

const PIC1_COMMAND: u16 = 0x20;
const PIC1_DATA: u16 = 0x21;
const PIC2_COMMAND: u16 = 0xa0;
const PIC2_DATA: u16 = 0xa1;

/// 1초에 타이머 인터럽트가 몇 번 오게 할지.
pub const TIMER_HZ: u32 = 100;

/// 옛날 장치는 느려서, 명령 사이에 아주 잠깐 쉬어 줘야 해요.
/// 아무도 안 쓰는 0x80번 포트에 쓰기를 하면 그만큼 시간이 흘러요.
fn io_wait() {
    unsafe { outb(0x80, 0) };
}

/// (25단계) 어떤 방식으로 켰는지
pub enum Mode {
    Pic,
    /// PIT이 돌지 않아요. 메모리와 힙이 준비된 뒤 ioapic::start로 I/O APIC과 로컬 APIC 타이머를 켜요.
    NoPit,
}

/// PIC 두 개를 초기화하고, 타이머와 키보드 인터럽트만 켜요.
/// (25단계) PIT이 돌지 않으면(Cloud Hypervisor처럼 PIC·PIT이 없는 기계) NoPit을 돌려줘요.
pub fn init() -> Mode {
    init_legacy();
    if crate::ioapic::pit_works() { Mode::Pic } else { Mode::NoPit }
}

fn init_legacy() {
    unsafe {
        // ICW1: "초기화를 시작할게요, ICW4도 보낼게요."
        outb(PIC1_COMMAND, 0x11);
        io_wait();
        outb(PIC2_COMMAND, 0x11);
        io_wait();
        // ICW2: 인터럽트 번호의 시작값 (32, 40).
        outb(PIC1_DATA, PIC1_OFFSET);
        io_wait();
        outb(PIC2_DATA, PIC2_OFFSET);
        io_wait();
        // ICW3: 보조 PIC는 주 PIC의 IRQ 2번 선에 연결돼 있어요.
        outb(PIC1_DATA, 1 << 2);
        io_wait();
        outb(PIC2_DATA, 2);
        io_wait();
        // ICW4: 8086 모드.
        outb(PIC1_DATA, 0x01);
        io_wait();
        outb(PIC2_DATA, 0x01);
        io_wait();

        // 마스크: 비트가 1이면 그 IRQ는 꺼져요. IRQ 0(타이머)과 1(키보드)만 켜요.
        outb(PIC1_DATA, 0b1111_1100);
        outb(PIC2_DATA, 0b1111_1111);
    }
    set_timer_frequency(TIMER_HZ);
}

/// PIT 타이머 칩은 1초에 1,193,182번 똑딱여요. 이 값을 나눌 수(divisor)를 정해 주면
/// "divisor번 똑딱일 때마다 한 번" 인터럽트를 보내요. 기본값은 초당 약 18.2번이에요.
fn set_timer_frequency(hz: u32) {
    let divisor = (1_193_182 / hz) as u16;
    unsafe {
        // 채널 0, 하위/상위 바이트 순서로 보냄, 모드 3(사각파).
        outb(0x43, 0x36);
        outb(0x40, (divisor & 0xff) as u8);
        outb(0x40, (divisor >> 8) as u8);
    }
}

/// "인터럽트 처리 끝났어요"(EOI) 신호. 이걸 안 보내면 PIC가 다음 인터럽트를 보내지 않아요.
pub fn end_of_interrupt(vector: u8) {
    if crate::ioapic::ACTIVE.load(core::sync::atomic::Ordering::Relaxed) {
        crate::apic::eoi();
        return;
    }
    unsafe {
        // 보조 PIC에서 온 인터럽트라면 둘 다에게 알려야 해요.
        if vector >= PIC2_OFFSET {
            outb(PIC2_COMMAND, 0x20);
        }
        outb(PIC1_COMMAND, 0x20);
    }
}

/// (6단계) IRQ 선 하나를 켜요. 보조 PIC(8~15)의 선이라면 주 PIC의 2번 선(연결선)도 켜야 해요.
pub fn unmask(irq: u8) {
    if crate::ioapic::ACTIVE.load(core::sync::atomic::Ordering::Relaxed) {
        crate::ioapic::enable(irq, PIC1_OFFSET + irq);
        return;
    }
    unsafe {
        if irq < 8 {
            outb(PIC1_DATA, inb(PIC1_DATA) & !(1 << irq));
        } else {
            outb(PIC2_DATA, inb(PIC2_DATA) & !(1 << (irq - 8)));
            outb(PIC1_DATA, inb(PIC1_DATA) & !(1 << 2));
        }
    }
}

/// 디버깅용: 지금 켜져 있는 IRQ 마스크를 읽어요.
#[allow(dead_code)]
pub fn masks() -> (u8, u8) {
    unsafe { (inb(PIC1_DATA), inb(PIC2_DATA)) }
}
