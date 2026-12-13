//! VGA 텍스트 모드 화면 출력.
//!
//! BIOS로 부팅하면 화면은 80x25 글자 모드예요. 메모리 주소 0xb8000에
//! 값을 쓰면 그게 곧바로 화면에 나타나요. 칸 하나는 2바이트예요.
//!   - 1바이트: 글자 (ASCII 코드)
//!   - 1바이트: 색 (위 4비트 = 배경색, 아래 4비트 = 글자색)
//!
//! 화면 배치(3단계와 같아요):
//!   0번 줄      상태 표시줄 (타이머 인터럽트가 그려요)
//!   1~4번 줄    프로세스 칸 8개 (2열 x 4줄, 칸마다 40글자). panel 시스템 호출로 그려요.
//!   5번 줄      구분선
//!   6~24번 줄   글 영역 (여기만 스크롤돼요)
//!
//! 4단계: 사용자 프로그램은 화면 메모리를 직접 볼 수 없어요(0xb8000은 커널 페이지예요).
//! write(1, ...) 시스템 호출을 하면 커널이 console_write로 대신 찍어 줘요.
//! 그때 몇 가지 제어 문자를 알아들어요.
//!   \x0c (폼 피드)       글 영역 지우기 (셸의 clear 명령)
//!   ESC [ 숫자 m       글자색 바꾸기 (터미널에서 쓰는 ANSI 색 코드의 일부)
//!
//! 화면은 여러 태스크가 같이 쓰는 자원이라 WRITER 락(IrqLock)으로 보호해요.
//! 락을 잡는 동안은 인터럽트가 꺼져서, 글을 쓰다가 다른 태스크로 바뀌는 일이 없어요.

use crate::lock::IrqLock;
use crate::port::outb;
use core::fmt;
use core::sync::atomic::Ordering;

const WIDTH: usize = 80;
const HEIGHT: usize = 25;
const BUFFER: *mut u16 = 0xb8000 as *mut u16;
/// 태스크 칸: 1번 줄부터 PANEL_ROWS줄, 한 줄에 2칸.
const PANEL_TOP: usize = 1;
const PANEL_ROWS: usize = 4;
const PANEL_WIDTH: usize = WIDTH / 2;
pub const PANEL_COUNT: usize = PANEL_ROWS * 2;
/// 태스크 칸과 글 영역 사이의 구분선
const DIVIDER: usize = PANEL_TOP + PANEL_ROWS;
/// 글을 쓰는 첫 줄
const TOP: usize = DIVIDER + 1;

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
    /// ANSI 색 코드를 읽는 중인지: 0 = 보통, 1 = ESC를 봤음, 2 = ESC [ 다음 숫자를 읽는 중
    escape: u8,
    escape_number: u16,
}

/// 기본 글자색
const DEFAULT_COLOR: u8 = (Color::Black as u8) << 4 | Color::LightGray as u8;

/// 빈 칸과 스크롤로 새로 생긴 줄은 항상 검은 바탕으로 채워요.
const BLANK: u16 = (Color::Black as u16) << 12 | (Color::LightGray as u16) << 8 | b' ' as u16;

/// 화면은 하나뿐이니 전역 Writer도 하나만 두고, 락으로 보호해요.
pub static WRITER: IrqLock<Writer> = IrqLock::new(Writer {
    row: TOP,
    column: 0,
    color: DEFAULT_COLOR,
    escape: 0,
    escape_number: 0,
});

impl Writer {
    pub fn set_color(&mut self, fg: Color, bg: Color) {
        self.color = (bg as u8) << 4 | fg as u8;
    }

    /// 화면의 (row, col) 칸에 값을 써요.
    /// write_volatile을 쓰는 이유: 컴파일러는 "아무도 안 읽는 메모리"라며
    /// 이 쓰기를 지워버릴 수 있는데, 실제로는 화면 하드웨어가 읽고 있거든요.
    fn put(&self, row: usize, col: usize, cell: u16) {
        put(row, col, cell)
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

    /// 사용자 프로그램이 보낸 바이트를 찍어요. 제어 문자와 ANSI 색 코드를 처리해요.
    pub fn write_console_byte(&mut self, byte: u8) {
        match (self.escape, byte) {
            (0, 0x1b) => self.escape = 1,
            (0, 0x0c) => self.clear_screen(),
            (0, b'\t') => {
                // 탭: 다음 4의 배수 칸까지 띄워요.
                let spaces = 4 - self.column % 4;
                for _ in 0..spaces {
                    self.write_byte(b' ');
                }
            }
            (0, b'\n') | (0, 0x20..=0x7e) => self.write_byte(byte),
            (0, b'\r') => {}
            (0, _) => self.write_byte(0xfe), // 다른 글자(한글 등)는 VGA 글꼴에 없어서 ■로 대신해요.
            (1, b'[') => {
                self.escape = 2;
                self.escape_number = 0;
            }
            (2, b'0'..=b'9') => {
                self.escape_number = self.escape_number.saturating_mul(10).saturating_add((byte - b'0') as u16);
            }
            (2, b';') => {
                self.apply_ansi(self.escape_number);
                self.escape_number = 0;
            }
            (2, b'm') => {
                self.apply_ansi(self.escape_number);
                self.escape = 0;
            }
            _ => self.escape = 0, // 모르는 코드는 버려요.
        }
    }

    fn apply_ansi(&mut self, code: u16) {
        let fg = match code {
            0 => {
                self.color = DEFAULT_COLOR;
                return;
            }
            1 => return, // 굵게: 그냥 넘어가요.
            30 | 90 => Color::DarkGray,
            31 | 91 => Color::LightRed,
            32 | 92 => Color::LightGreen,
            33 | 93 => Color::Yellow,
            34 | 94 => Color::LightBlue,
            35 | 95 => Color::Pink,
            36 | 96 => Color::LightCyan,
            37 | 97 => Color::White,
            _ => return,
        };
        self.color = (self.color & 0xf0) | fg as u8;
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
        for row in TOP + 1..HEIGHT {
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

    /// 글 영역을 지우고 커서를 맨 앞으로 옮겨요. 상태 표시줄과 태스크 칸은 그대로 둬요.
    pub fn clear_screen(&mut self) {
        for row in TOP..HEIGHT {
            self.clear_row(row);
        }
        // 구분선
        let color = (Color::LightGray as u16) << 8;
        for col in 0..WIDTH {
            self.put(DIVIDER, col, color | 0xc4); // 0xc4 = 가로줄 모양 글자
        }
        self.row = TOP;
        self.column = 0;
        // 커서 모양: VGA 레지스터 0x0A(시작 줄)와 0x0B(끝 줄)에 14, 15를 넣으면
        // 글자 칸 아래쪽에 얇은 밑줄 커서가 깜빡여요. (1단계에서는 숨겼어요.)
        unsafe {
            outb(0x3d4, 0x0a);
            outb(0x3d5, 14);
            outb(0x3d4, 0x0b);
            outb(0x3d5, 15);
        }
        self.move_cursor();
    }

    /// 깜빡이는 커서를 지금 쓰는 위치로 옮겨요.
    /// 커서 위치는 "몇 번째 칸인지"를 VGA 레지스터 0x0E(위 바이트), 0x0F(아래 바이트)에 써요.
    fn move_cursor(&self) {
        let pos = (self.row * WIDTH + self.column.min(WIDTH - 1)) as u16;
        unsafe {
            outb(0x3d4, 0x0f);
            outb(0x3d5, (pos & 0xff) as u8);
            outb(0x3d4, 0x0e);
            outb(0x3d5, (pos >> 8) as u8);
        }
    }

    /// 백스페이스: 한 칸 뒤로 가서 그 칸을 지워요. 줄의 맨 앞이면 윗줄 끝으로 가요.
    pub fn backspace(&mut self) {
        if self.column > 0 {
            self.column -= 1;
        } else if self.row > TOP {
            self.row -= 1;
            self.column = WIDTH - 1;
        } else {
            return;
        }
        self.put(self.row, self.column, BLANK);
        self.move_cursor();
    }
}

/// 화면의 (row, col) 칸에 값을 써요.
/// write_volatile을 쓰는 이유: 컴파일러는 "아무도 안 읽는 메모리"라며
/// 이 쓰기를 지워버릴 수 있는데, 실제로는 화면 하드웨어가 읽고 있거든요.
fn put(row: usize, col: usize, cell: u16) {
    unsafe { BUFFER.add(row * WIDTH + col).write_volatile(cell) }
}

/// 맨 윗줄 상태 표시줄을 그려요. 타이머 인터럽트가 부르니 락 없이 0번 줄에만 바로 써요.
/// 0번 줄은 Writer가 절대 건드리지 않아서 서로 부딪히지 않아요.
pub fn draw_status(ticks: u64) {
    let color = (Color::Blue as u16) << 4 | Color::White as u16;
    let mut line = StatusLine { buf: [b' '; WIDTH], len: 0 };
    let hz = crate::pic::TIMER_HZ as u64;
    let _ = fmt::write(
        &mut line,
        format_args!(
            " my_os stage 6   uptime {}.{}s   tasks {}   switches {}   ip {}",
            ticks / hz,
            ticks % hz / 10,
            crate::scheduler::TASK_COUNT.load(Ordering::Relaxed),
            crate::scheduler::SWITCHES.load(Ordering::Relaxed),
            // 인터럽트 안이라 네트워크 스택의 락은 잡지 않아요. net 태스크가 적어 둔 값을 읽기만 해요.
            crate::net::wire::IpFmt(crate::net::STATUS_IP.load(Ordering::Relaxed).to_be_bytes())
        ),
    );
    for (col, &byte) in line.buf.iter().enumerate() {
        put(0, col, color << 8 | byte as u16);
    }
}

/// 힙 없이 글자를 모으는 작은 고정 크기 버퍼(인터럽트 안에서는 메모리 할당을 피해요).
struct StatusLine {
    buf: [u8; WIDTH],
    len: usize,
}

impl fmt::Write for StatusLine {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            if self.len < WIDTH {
                self.buf[self.len] = b;
                self.len += 1;
            }
        }
        Ok(())
    }
}

/// fmt::Write를 구현하면 format!처럼 {}가 들어간 출력을 쓸 수 있어요.
impl fmt::Write for Writer {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.write_str_bytes(s);
        self.move_cursor();
        Ok(())
    }
}

/// write 시스템 호출이 부르는 화면 출력. 한 번의 write는 락 하나로 통째로 찍혀요.
/// 시리얼 포트에도 똑같이 보내서, 테스트할 때 터미널에서도 볼 수 있어요.
pub fn console_write(bytes: &[u8]) {
    let mut writer = WRITER.lock();
    for &b in bytes {
        writer.write_console_byte(b);
        if b != 0x0c && b != 0x1b {
            crate::serial::write_raw(b);
        }
    }
    writer.move_cursor();
}

/// 커널이 사용자에게 알리는 한 줄(빨간 글씨). 프로세스를 강제로 끝낼 때 써요.
/// 인터럽트 처리 함수에서도 부르니 힙을 쓰지 않아요.
pub fn kernel_message(args: fmt::Arguments) {
    use core::fmt::Write;
    {
        let mut writer = WRITER.lock();
        if writer.column != 0 {
            writer.write_byte(b'\n');
        }
        let saved = writer.color;
        writer.set_color(Color::LightRed, Color::Black);
        let _ = writer.write_str("[kernel] ");
        let _ = writer.write_fmt(args);
        writer.write_byte(b'\n');
        writer.color = saved;
        writer.move_cursor();
    }
    crate::serial_println!("[kernel] {}", args);
}

/// 키보드 처리 함수가 부르는 백스페이스.
pub fn backspace() {
    WRITER.lock().backspace();
}

/// 태스크 칸 하나에 글자를 그려요. 칸 너비(40글자)를 넘는 부분은 잘라요.
/// 칸은 Writer가 건드리지 않는 줄에 있지만, 화면 전체를 한 락으로 다루는 게 규칙이라
/// 같은 WRITER 락을 잡아요. 그래서 칸을 반쯤 그리다가 다른 태스크로 바뀌는 일이 없어요.
pub fn draw_panel(panel: usize, text: &str, fg: Color) {
    let row = PANEL_TOP + panel / 2;
    let col0 = (panel % 2) * PANEL_WIDTH;
    let color = (Color::Black as u16) << 12 | (fg as u16) << 8;
    let mut bytes = text.bytes();
    let _screen = WRITER.lock();
    for col in 0..PANEL_WIDTH - 1 {
        let b = bytes.next().filter(|b| (0x20..=0x7e).contains(b)).unwrap_or(b' ');
        put(row, col0 + col, color | b as u16);
    }
}

/// 태스크가 끝나면 스케줄러가 그 칸을 지워요.
pub fn clear_panel(panel: usize) {
    draw_panel(panel, "", Color::DarkGray);
}

/// 힙 없이 짧은 글자를 만드는 버퍼. 태스크 칸 그리기에 써요.
pub struct PanelText {
    buf: [u8; WIDTH],
    len: usize,
}

impl PanelText {
    pub fn new() -> PanelText {
        PanelText { buf: [0; WIDTH], len: 0 }
    }
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl fmt::Write for PanelText {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            if self.len < WIDTH {
                self.buf[self.len] = b;
                self.len += 1;
            }
        }
        Ok(())
    }
}

/// 태스크 칸에 format!처럼 쓰는 매크로: panel!(칸, 색, "형식", 값...)
#[macro_export]
macro_rules! panel {
    ($panel:expr, $color:expr, $($arg:tt)*) => {{
        let mut text = $crate::vga::PanelText::new();
        let _ = core::fmt::Write::write_fmt(&mut text, format_args!($($arg)*));
        $crate::vga::draw_panel($panel, text.as_str(), $color);
    }};
}

#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    use core::fmt::Write;
    // WRITER는 IrqLock이라 잡는 동안 인터럽트가 꺼져요. 그래서 한 번의 print!는
    // 다른 태스크의 출력과 섞이지 않고 통째로 찍혀요.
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
