//! 시리얼 포트(COM1) 출력.
//!
//! 화면과 별개로, 글자를 시리얼 포트로도 보내요. QEMU는 이걸 터미널에
//! 그대로 보여 줘서, 화면 없이도 커널이 뭘 하는지 볼 수 있어요.
//! 나중에 자동 테스트를 만들 때도 이 출력을 써요.

use crate::lock::IrqLock;
use crate::port::{inb, outb};
use core::fmt;

const COM1: u16 = 0x3f8;

pub struct Serial;

pub static SERIAL: IrqLock<Serial> = IrqLock::new(Serial);

/// 시리얼 칩(16550 UART)을 초기화해요. 속도 38400bps, 8비트, 패리티 없음.
pub fn init() {
    unsafe {
        outb(COM1 + 1, 0x00); // 인터럽트 끄기 (아직 인터럽트를 안 다뤄요)
        outb(COM1 + 3, 0x80); // 속도 설정 모드 켜기
        outb(COM1 + 0, 0x03); // 속도 분주값 하위 바이트: 115200 / 3 = 38400bps
        outb(COM1 + 1, 0x00); //               상위 바이트
        outb(COM1 + 3, 0x03); // 8비트, 패리티 없음, 정지 비트 1개 (속도 설정 모드 끄기)
        outb(COM1 + 2, 0xc7); // FIFO 켜기
        outb(COM1 + 4, 0x0b); // 송신 준비
    }
}

/// (23단계) 시리얼로 들어오는 글자도 받아요. Firecracker 같은 microVM에는 키보드가 없고 시리얼 콘솔만 있어요.
/// "받은 글자가 있어요" 인터럽트(IRQ 4)를 켜요. 처리 함수는 interrupts.rs의 serial_handler예요.
pub fn enable_input() {
    unsafe {
        while inb(COM1 + 5) & 1 != 0 {
            inb(COM1); // 켜기 전에 쌓인 글자는 버려요.
        }
        outb(COM1 + 4, 0x0b); // DTR, RTS, OUT2(OUT2가 켜져야 인터럽트가 PIC로 가요)
        outb(COM1 + 1, 0x01); // 받기 인터럽트만 켜기
    }
}

/// (23단계) 받은 글자를 다 꺼내요(인터럽트 안에서 불러요). 몇 개 꺼냈는지 돌려줘요.
pub fn read_pending(buf: &mut [u8]) -> usize {
    let mut n = 0;
    unsafe {
        while n < buf.len() && inb(COM1 + 5) & 1 != 0 {
            buf[n] = inb(COM1);
            n += 1;
        }
    }
    n
}

impl Serial {
    pub fn write_byte(&mut self, byte: u8) {
        unsafe {
            // 상태 레지스터의 5번 비트가 1이 되면 "보낼 준비 됨"이에요.
            while inb(COM1 + 5) & 0x20 == 0 {
                core::hint::spin_loop();
            }
            outb(COM1, byte);
        }
    }
}

impl fmt::Write for Serial {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        // 시리얼은 UTF-8 바이트를 그대로 보내므로 터미널에서 한글도 보여요.
        for byte in s.bytes() {
            self.write_byte(byte);
        }
        Ok(())
    }
}

/// 바이트 하나를 그대로 보내요(사용자 프로그램의 출력을 시리얼에도 비춰 줄 때 써요).
pub fn write_raw(byte: u8) {
    SERIAL.lock().write_byte(byte);
}

/// (46단계) 커널 메시지를 시리얼에 찍지 않아요(dmesg -n 1). 커널 기록에는 남고, 패닉은 언제나 찍어요.
pub static CONSOLE_OFF: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    use core::fmt::Write;
    // (19단계) 커널 메시지는 dmesg로도 볼 수 있게 커널 기록(klog)에도 남겨요.
    crate::klog::push_fmt(args);
    if CONSOLE_OFF.load(core::sync::atomic::Ordering::Relaxed) && !crate::PANICKING.load(core::sync::atomic::Ordering::Relaxed) {
        return;
    }
    SERIAL.lock().write_fmt(args).unwrap();
}

/// (44단계 점검) 진행 메시지: ferrox.quiet=1이면 커널 기록에만 남기고 시리얼에는 내지 않아요.
#[doc(hidden)]
pub fn _print_progress(args: fmt::Arguments) {
    if QUIET.load(core::sync::atomic::Ordering::Relaxed) {
        crate::klog::push_fmt(args);
    } else {
        _print(args);
    }
}

#[macro_export]
macro_rules! serial_println {
    () => ($crate::serial::_print(format_args!("\n")));
    ($($arg:tt)*) => ($crate::serial::_print(format_args!("{}\n", format_args!($($arg)*))));
}

/// (16단계) 같은 종류의 커널 메시지를 1초에 몇 줄까지만 내보내요.
/// 시리얼 포트는 글자 하나마다 가상 기계가 멈췄다 가는 느린 장치라, 요청마다 남기는 로그(연결이 들어왔어요,
/// 프로세스 시작·끝 등)가 부하 시험에서 CPU 시간을 꽤 먹었어요. 넘친 줄은 세어 두었다가 한 줄로 알려요.
pub struct LogLimit {
    second: core::sync::atomic::AtomicU64,
    count: core::sync::atomic::AtomicU32,
    dropped: core::sync::atomic::AtomicU32,
}

/// (44단계) 진행 메시지를 끌지(명령줄 ferrox.quiet=1). 끄면 진행 메시지([proc], [sched] ...)를 시리얼에 내지 않아요.
/// (44단계 점검) 커널 기록(dmesg, /var/log/messages)에는 그대로 남아요. 오류, 패닉, 정책이 막은 일은 끄지 않아요.
pub static QUIET: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// 한 곳(메시지 종류)에서 1초에 내보내는 최대 줄 수
pub const LOG_LINES_PER_SECOND: u32 = 10;

impl LogLimit {
    pub const fn new() -> LogLimit {
        use core::sync::atomic::{AtomicU32, AtomicU64};
        LogLimit { second: AtomicU64::new(0), count: AtomicU32::new(0), dropped: AtomicU32::new(0) }
    }

    pub fn allow(&self) -> bool {
        self.allow_up_to(LOG_LINES_PER_SECOND)
    }

    pub fn allow_up_to(&self, lines: u32) -> bool {
        use core::sync::atomic::Ordering::Relaxed;
        let now = crate::interrupts::TICKS.load(Relaxed) / crate::pic::TIMER_HZ as u64;
        let seen = self.second.load(Relaxed);
        if seen != now && self.second.compare_exchange(seen, now, Relaxed, Relaxed).is_ok() {
            self.count.store(0, Relaxed);
            let dropped = self.dropped.swap(0, Relaxed);
            if dropped > 0 {
                _print_progress(format_args!("[klog] (같은 종류 메시지 {}줄 생략)\n", dropped));
            }
        }
        if self.count.fetch_add(1, Relaxed) < lines {
            true
        } else {
            self.dropped.fetch_add(1, Relaxed);
            false
        }
    }
}

/// serial_println과 같은데, 이 자리에서 1초에 LOG_LINES_PER_SECOND줄까지만 내보내요(진행 메시지용).
#[macro_export]
macro_rules! serial_println_limited {
    ($($arg:tt)*) => {{
        static LIMIT: $crate::serial::LogLimit = $crate::serial::LogLimit::new();
        if LIMIT.allow() {
            $crate::serial::_print_progress(format_args!("{}\n", format_args!($($arg)*)));
        }
    }};
}

/// (44단계 점검) serial_println_limited와 같은데 ferrox.quiet=1이어도 내보내요(막은 일, 오류).
#[macro_export]
macro_rules! serial_warn_limited {
    ($($arg:tt)*) => {{
        static LIMIT: $crate::serial::LogLimit = $crate::serial::LogLimit::new();
        if LIMIT.allow() {
            $crate::serial::_print(format_args!("{}\n", format_args!($($arg)*)));
        }
    }};
}
