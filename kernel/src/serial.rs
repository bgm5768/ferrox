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

#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    use core::fmt::Write;
    SERIAL.lock().write_fmt(args).unwrap();
}

#[macro_export]
macro_rules! serial_println {
    () => ($crate::serial::_print(format_args!("\n")));
    ($($arg:tt)*) => ($crate::serial::_print(format_args!("{}\n", format_args!($($arg)*))));
}
