//! VGA 텍스트 모드 화면 출력.
//!
//! BIOS로 부팅하면 화면은 80x25 글자 모드예요. 메모리 주소 0xb8000에
//! 값을 쓰면 그게 곧바로 화면에 나타나요. 칸 하나는 2바이트예요.
//!   - 1바이트: 글자 (ASCII 코드)
//!   - 1바이트: 색 (위 4비트 = 배경색, 아래 4비트 = 글자색)

use crate::lock::SpinLock;
use crate::port::outb;
use core::fmt;

const WIDTH: usize = 80;
const HEIGHT: usize = 25;
const BUFFER: *mut u16 = 0xb8000 as *mut u16;

#[allow(dead_code)]
#[derive(Clone, Copy)]
#[repr(u8)]
pub enum Color {
    Black = 0, Blue = 1, Green = 2, Cyan = 3, Red = 4, Magenta = 5, Brown = 6,
    LightGray = 7, DarkGray = 8, LightBlue = 9, LightGreen = 10, LightCyan = 11,
    LightRed = 12, Pink = 13, Yellow = 14, White = 15,
}

pub struct Writer {
    row: usize,
    column: usize,
    color: u8,
}

/// 빈 칸과 스크롤로 새로 생긴 줄은 항상 검은 바탕으로 채워요.
const BLANK: u16 = (Color::Black as u16) << 12 | (Color::LightGray as u16) << 8 | b' ' as u16;

/// 화면은 하나뿐이니 전역 Writer도 하나만 두고, 락으로 보호해요.
pub static WRITER: SpinLock<Writer> = SpinLock::new(Writer {
    row: 0,
    column: 0,
    color: (Color::Black as u8) << 4 | Color::LightGreen as u8,
});

impl Writer {
    pub fn set_color(&mut self, fg: Color, bg: Color) {
        self.color = (bg as u8) << 4 | fg as u8;
    }

    /// 화면의 (row, col) 칸에 값을 써요.
    /// write_volatile을 쓰는 이유: 컴파일러는 "아무도 안 읽는 메모리"라며
    /// 이 쓰기를 지워버릴 수 있는데, 실제로는 화면 하드웨어가 읽고 있거든요.
    fn put(&self, row: usize, col: usize, cell: u16) {
        unsafe { BUFFER.add(row * WIDTH + col).write_volatile(cell) }
    }

    fn get(&self, row: usize, col: usize) -> u16 {
        unsafe { BUFFER.add(row * WIDTH + col).read_volatile() }
    }

    pub fn write_byte(&mut self, byte: u8) {
        match byte {
            b'\n' => self.new_line(),
            byte => {
                if self.column >= WIDTH {
                    self.new_line();
                }
                let cell = (self.color as u16) << 8 | byte as u16;
                self.put(self.row, self.column, cell);
                self.column += 1;
            }
        }
    }

    pub fn write_str_bytes(&mut self, s: &str) {
        for byte in s.bytes() {
            match byte {
                // 출력할 수 있는 ASCII 글자와 줄바꿈만 그대로 써요.
                0x20..=0x7e | b'\n' => self.write_byte(byte),
                // 한글 같은 다른 글자는 VGA 글꼴에 없어서 ■ 모양(0xfe)으로 대신해요.
                _ => self.write_byte(0xfe),
            }
        }
    }

    /// 다음 줄로 내려가요. 이미 맨 아랫줄이면 화면을 한 줄 위로 올려요(스크롤).
    fn new_line(&mut self) {
        self.column = 0;
        if self.row < HEIGHT - 1 {
            self.row += 1;
            return;
        }
        for row in 1..HEIGHT {
            for col in 0..WIDTH {
                self.put(row - 1, col, self.get(row, col));
            }
        }
        self.clear_row(HEIGHT - 1);
    }

    fn clear_row(&self, row: usize) {
        for col in 0..WIDTH {
            self.put(row, col, BLANK);
        }
    }

    /// 화면을 지우고, BIOS가 켜 둔 깜빡이는 커서도 숨겨요.
    pub fn clear_screen(&mut self) {
        for row in 0..HEIGHT {
            self.clear_row(row);
        }
        self.row = 0;
        self.column = 0;
        // VGA 컨트롤러의 0x0A번 레지스터(커서 시작) 5번 비트를 켜면 커서가 사라져요.
        unsafe {
            outb(0x3d4, 0x0a);
            outb(0x3d5, 0x20);
        }
    }
}

/// fmt::Write를 구현하면 format!처럼 {}가 들어간 출력을 쓸 수 있어요.
impl fmt::Write for Writer {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.write_str_bytes(s);
        Ok(())
    }
}

#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    use core::fmt::Write;
    WRITER.lock().write_fmt(args).unwrap();
}

/// 표준 라이브러리의 print!와 똑같이 쓰는 화면 출력 매크로.
#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => ($crate::vga::_print(format_args!($($arg)*)));
}

#[macro_export]
macro_rules! println {
    () => ($crate::print!("\n"));
    ($($arg:tt)*) => ($crate::print!("{}\n", format_args!($($arg)*)));
}
