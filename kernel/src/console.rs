//! 프레임버퍼 글자 콘솔 (7단계에서 console.rs를 대신해요).
//!
//! 6단계까지는 BIOS의 VGA 글자 모드를 썼어요. 0xb8000에 "글자 + 색" 2바이트를 쓰면
//! 그래픽 카드가 알아서 글꼴로 그려 줬죠. UEFI에는 그런 글자 모드가 없어요. 대신 부트로더가
//! "선형 프레임버퍼"를 넘겨줘요. 화면의 픽셀이 메모리에 줄줄이 놓인 큰 배열이에요.
//!   - 픽셀 (x, y)의 위치 = 시작 주소 + (y * stride + x) * 픽셀당 바이트 수
//!   - stride는 한 줄에 실제로 몇 픽셀이 들어 있는지예요(화면 너비보다 클 수 있어요).
//!   - 픽셀 형식: 보통 4바이트 BGR(파랑, 초록, 빨강, 안 씀). 3바이트나 RGB 순서일 수도 있어요.
//! 그래서 이제 글자는 우리가 직접 그려야 해요. 8x16 비트맵 글꼴(font.rs)에서 글자 모양을 꺼내
//! 켜진 비트는 글자색, 꺼진 비트는 배경색 픽셀로 칠해요.
//!
//! 바깥에서 보면 VGA 시절과 똑같이 "칸(글자 하나) 격자"로 다뤄요. 화면 크기에 따라 격자가 달라져요.
//! (1280x800이면 160x50칸.) 화면 배치도 그대로예요.
//!   0번 줄      상태 표시줄 (타이머 인터럽트가 그려요)
//!   1~4번 줄    프로세스 칸 8개 (2열 x 4줄). panel 시스템 호출로 그려요.
//!   5번 줄      구분선
//!   6번 줄부터  글 영역 (여기만 스크롤돼요)
//!
//! 칸 내용 기억하기: 프레임버퍼에서 픽셀을 "읽는" 건 진짜 PC에서 아주 느려요(그래픽 메모리는
//! 캐시가 안 되거든요). 그래서 화면에 있는 글자와 색을 CELLS 배열에 따로 기억해 두고,
//! 스크롤할 때는 이 배열만 옮긴 뒤 "바뀐 칸만" 다시 그려요. 빈 칸이 빈 칸으로 남는 곳은 안 그려요.
//!
//! 사용자 프로그램이 write(1, ...)로 보내는 제어 문자는 6단계와 같아요.
//!   \x0c (폼 피드)       글 영역 지우기 (셸의 clear 명령)
//!   ESC [ 숫자 m       글자색 바꾸기 (ANSI 색 코드의 일부)
//! 글꼴에 없는 글자(한글 등)는 ■로 대신해요. UTF-8 한 글자(여러 바이트)는 ■ 하나가 돼요.

use crate::font;
use crate::lock::IrqLock;
use core::fmt;
use core::sync::atomic::Ordering;

/// 격자의 최대 크기. 칸 내용 배열을 힙 없이 고정 크기로 잡으려고 정했어요.
/// 1920x1080 화면이면 240x67칸이라 넉넉해요. 더 큰 화면은 글자를 2배로 키워요(init 참고).
const MAX_COLS: usize = 240;
const MAX_ROWS: usize = 100;
/// 태스크 칸: 1번 줄부터 PANEL_ROWS줄, 한 줄에 2칸.
const PANEL_TOP: usize = 1;
const PANEL_ROWS: usize = 4;
pub const PANEL_COUNT: usize = PANEL_ROWS * 2;
/// 태스크 칸과 글 영역 사이의 구분선
const DIVIDER: usize = PANEL_TOP + PANEL_ROWS;
/// 글을 쓰는 첫 줄
const TOP: usize = DIVIDER + 1;
/// 커서 모양: 칸 아래쪽 2픽셀 줄(밑줄). 글꼴 기준 14, 15번 줄이에요.
const CURSOR_FIRST_LINE: usize = 14;

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Color {
    Black = 0, Blue = 1, Green = 2, Cyan = 3, Red = 4, Magenta = 5, Brown = 6,
    LightGray = 7, DarkGray = 8, LightBlue = 9, LightGreen = 10, LightCyan = 11,
    LightRed = 12, Pink = 13, Yellow = 14, White = 15,
}

/// 16색의 실제 색(빨강, 초록, 파랑). VGA 글자 모드의 기본 팔레트와 같은 값이라 6단계와 똑같아 보여요.
const PALETTE: [(u8, u8, u8); 16] = [
    (0x00, 0x00, 0x00), (0x00, 0x00, 0xaa), (0x00, 0xaa, 0x00), (0x00, 0xaa, 0xaa),
    (0xaa, 0x00, 0x00), (0xaa, 0x00, 0xaa), (0xaa, 0x55, 0x00), (0xaa, 0xaa, 0xaa),
    (0x55, 0x55, 0x55), (0x55, 0x55, 0xff), (0x55, 0xff, 0x55), (0x55, 0xff, 0xff),
    (0xff, 0x55, 0x55), (0xff, 0x55, 0xff), (0xff, 0xff, 0x55), (0xff, 0xff, 0xff),
];

/// 부트로더가 알려 준 픽셀 형식. 색 하나를 어떤 바이트로 쓸지가 달라요.
#[derive(Clone, Copy, Debug)]
pub enum PixelFormat {
    /// 빨강, 초록, 파랑 순서
    Rgb,
    /// 파랑, 초록, 빨강 순서 (UEFI에서 가장 흔해요)
    Bgr,
    /// 회색조 1바이트
    Gray,
    /// 그 밖의 배치: 각 색이 몇 번째 바이트에 있는지
    Other { red: u8, green: u8, blue: u8 },
}

/// main.rs가 부트로더 정보에서 꺼내 넘겨주는 프레임버퍼 설명.
#[derive(Clone, Copy, Debug)]
pub struct FrameBufferInfo {
    pub address: u64,
    pub byte_len: usize,
    pub width: usize,
    pub height: usize,
    /// 한 줄에 들어 있는 픽셀 수
    pub stride: usize,
    pub bytes_per_pixel: usize,
    pub format: PixelFormat,
}

/// 화면 정보. 부팅 때 init에서 한 번 정하고 그 뒤로는 읽기만 해요.
/// 타이머 인터럽트(상태 표시줄)도 락 없이 읽어야 해서, 락 대신 "한 번 쓰고 읽기만" 규칙을 지켜요.
#[derive(Clone, Copy)]
struct Screen {
    present: bool,
    base: *mut u8,
    stride: usize,
    bpp: usize,
    /// 글자 하나를 몇 배로 키워 그리는지 (아주 큰 화면에서 2)
    scale: usize,
    /// 화면 크기(픽셀)
    width: usize,
    height: usize,
    cols: usize,
    rows: usize,
    /// 16색을 이 화면의 픽셀 값으로 미리 바꿔 둔 것
    colors: [u32; 16],
    /// 어떻게 부팅했는지("UEFI" 또는 "BIOS"). 상태 표시줄에 보여요.
    firmware: &'static str,
}

static mut SCREEN: Screen = Screen {
    present: false,
    base: core::ptr::null_mut(),
    stride: 0,
    bpp: 0,
    scale: 1,
    width: 0,
    height: 0,
    cols: 80,
    rows: 25,
    colors: [0; 16],
    firmware: "?",
};

fn screen() -> &'static Screen {
    // 안전한 이유: SCREEN은 init에서 인터럽트가 켜지기 전에 한 번만 쓰고, 그 뒤로는 읽기만 해요.
    unsafe { &*core::ptr::addr_of!(SCREEN) }
}

/// 화면 크기(칸 수): (가로, 세로)
pub fn size() -> (usize, usize) {
    (screen().cols, screen().rows)
}

/// 부팅 때 맨 처음 불러요. 프레임버퍼가 없으면(None) 화면 출력은 조용히 건너뛰고 시리얼만 써요.
/// 안전하지 않은 이유: info의 주소가 정말 매핑된 프레임버퍼여야 해요.
pub unsafe fn init(info: Option<FrameBufferInfo>, firmware: &'static str) {
    unsafe { SCREEN.firmware = firmware };
    let Some(info) = info else { return };
    // 부트로더가 알려 준 크기가 서로 맞는지 확인해요. 틀리면 엉뚱한 메모리에 그리게 되니 화면을 쓰지 않아요.
    if info.stride < info.width || info.stride * info.height * info.bytes_per_pixel > info.byte_len || info.bytes_per_pixel == 0 {
        crate::serial_println!("[console] 프레임버퍼 정보가 이상해요: {:?}. 화면 없이 시리얼만 써요.", info);
        return;
    }
    // 아주 큰 화면(가로 2400픽셀 이상, 예: 4K)에서는 8x16 글자가 너무 작아서 2배로 그려요.
    let scale = if info.width >= 2400 { 2 } else { 1 };
    let cols = (info.width / (font::WIDTH * scale)).min(MAX_COLS);
    let rows = (info.height / (font::HEIGHT * scale)).min(MAX_ROWS);
    let mut colors = [0u32; 16];
    for (i, &(r, g, b)) in PALETTE.iter().enumerate() {
        colors[i] = match info.format {
            PixelFormat::Rgb => r as u32 | (g as u32) << 8 | (b as u32) << 16,
            PixelFormat::Bgr => b as u32 | (g as u32) << 8 | (r as u32) << 16,
            // 사람 눈은 초록을 가장 밝게 느껴서 초록에 가장 큰 무게를 줘요.
            PixelFormat::Gray => (r as u32 * 30 + g as u32 * 59 + b as u32 * 11) / 100,
            PixelFormat::Other { red, green, blue } => {
                (r as u32) << (red * 8) | (g as u32) << (green * 8) | (b as u32) << (blue * 8)
            }
        };
    }
    unsafe {
        SCREEN = Screen {
            present: cols >= 40 && rows >= TOP + 2,
            base: info.address as *mut u8,
            stride: info.stride,
            bpp: info.bytes_per_pixel,
            scale,
            width: info.width,
            height: info.height,
            cols,
            rows,
            colors,
            firmware,
        };
    }
}

/// 픽셀 하나 쓰기. write_volatile: 아무도 안 읽는 메모리라고 컴파일러가 지워 버리지 않게 해요.
#[inline(always)]
fn put_pixel(s: &Screen, x: usize, y: usize, value: u32) {
    let offset = (y * s.stride + x) * s.bpp;
    unsafe {
        let p = s.base.add(offset);
        match s.bpp {
            4 => (p as *mut u32).write_volatile(value),
            3 => {
                p.write_volatile(value as u8);
                p.add(1).write_volatile((value >> 8) as u8);
                p.add(2).write_volatile((value >> 16) as u8);
            }
            2 => (p as *mut u16).write_volatile(value as u16),
            _ => p.write_volatile(value as u8),
        }
    }
}

/// 칸 (row, col)에 글자 하나를 그려요. cell = 글자 | 색 << 8 (VGA 시절과 같은 모양의 u16).
/// 색 바이트의 위 4비트가 배경색, 아래 4비트가 글자색이에요.
fn draw_cell(row: usize, col: usize, cell: u16) {
    let s = screen();
    if !s.present || row >= s.rows || col >= s.cols {
        return;
    }
    let glyph = &font::FONT[(cell & 0xff) as usize];
    let fg = s.colors[(cell >> 8 & 0x0f) as usize];
    let bg = s.colors[(cell >> 12 & 0x0f) as usize];
    let x0 = col * font::WIDTH * s.scale;
    let y0 = row * font::HEIGHT * s.scale;
    if s.bpp == 4 && s.scale == 1 {
        // 가장 흔한 경우(픽셀 4바이트, 확대 없음)는 빠른 길로: 글자 한 줄(8픽셀)마다 줄의 시작 주소를
        // 한 번만 계산하고 u32 8개를 연달아 써요. 스크롤할 때 수천 칸을 그리니 차이가 커요.
        for (line, &bits) in glyph.iter().enumerate() {
            let row_ptr = unsafe { (s.base as *mut u32).add((y0 + line) * s.stride + x0) };
            for bit in 0..font::WIDTH {
                let value = if bits & (0x80 >> bit) != 0 { fg } else { bg };
                unsafe { row_ptr.add(bit).write_volatile(value) };
            }
        }
        return;
    }
    for (line, &bits) in glyph.iter().enumerate() {
        for dy in 0..s.scale {
            let y = y0 + line * s.scale + dy;
            for bit in 0..font::WIDTH {
                let value = if bits & (0x80 >> bit) != 0 { fg } else { bg };
                for dx in 0..s.scale {
                    put_pixel(s, x0 + bit * s.scale + dx, y, value);
                }
            }
        }
    }
}

/// 칸 아래쪽에 밑줄 커서를 그려요(또는 지우려면 그 칸을 draw_cell로 다시 그려요).
fn draw_cursor_line(row: usize, col: usize, color: Color) {
    let s = screen();
    if !s.present || row >= s.rows || col >= s.cols {
        return;
    }
    let value = s.colors[color as usize];
    let x0 = col * font::WIDTH * s.scale;
    let y0 = row * font::HEIGHT * s.scale;
    for y in CURSOR_FIRST_LINE * s.scale..font::HEIGHT * s.scale {
        for x in 0..font::WIDTH * s.scale {
            put_pixel(s, x0 + x, y0 + y, value);
        }
    }
}

pub struct Writer {
    row: usize,
    column: usize,
    color: u8,
    /// ANSI 색 코드를 읽는 중인지: 0 = 보통, 1 = ESC를 봤음, 2 = ESC [ 다음 숫자를 읽는 중
    escape: u8,
    escape_number: u16,
    /// 화면에 있는 칸 내용(글자 | 색 << 8). 스크롤할 때 프레임버퍼를 읽지 않으려고 기억해 둬요.
    cells: [[u16; MAX_COLS]; MAX_ROWS],
    /// 커서가 지금 그려져 있는 칸, 그리고 깜빡임 상태
    cursor_at: Option<(usize, usize)>,
    cursor_on: bool,
}

/// 기본 글자색
const DEFAULT_COLOR: u8 = (Color::Black as u8) << 4 | Color::LightGray as u8;

/// 빈 칸과 스크롤로 새로 생긴 줄은 항상 검은 바탕으로 채워요.
const BLANK: u16 = (Color::Black as u16) << 12 | (Color::LightGray as u16) << 8 | b' ' as u16;

/// 화면은 하나뿐이니 전역 Writer도 하나만 두고, 락으로 보호해요.
/// 락을 잡는 동안은 인터럽트가 꺼져서, 글을 쓰다가 다른 태스크로 바뀌는 일이 없어요.
pub static WRITER: IrqLock<Writer> = IrqLock::new(Writer {
    row: TOP,
    column: 0,
    color: DEFAULT_COLOR,
    escape: 0,
    escape_number: 0,
    cells: [[BLANK; MAX_COLS]; MAX_ROWS],
    cursor_at: None,
    cursor_on: true,
});

impl Writer {
    pub fn set_color(&mut self, fg: Color, bg: Color) {
        self.color = (bg as u8) << 4 | fg as u8;
    }

    fn cols(&self) -> usize {
        screen().cols
    }

    fn rows(&self) -> usize {
        screen().rows
    }

    /// 칸에 값을 쓰고 그려요. 이미 같은 값이면 그리지 않아요(바뀐 칸만 그리기).
    fn put(&mut self, row: usize, col: usize, cell: u16) {
        if row >= MAX_ROWS || col >= MAX_COLS {
            return;
        }
        if self.cells[row][col] != cell {
            self.cells[row][col] = cell;
            draw_cell(row, col, cell);
        }
    }

    pub fn write_byte(&mut self, byte: u8) {
        match byte {
            b'\n' => self.new_line(),
            byte => {
                if self.column >= self.cols() {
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
            // UTF-8의 이어지는 바이트(10xxxxxx)는 건너뛰어요. 첫 바이트에서 ■를 이미 찍었어요.
            (0, 0x80..=0xbf) => {}
            (0, _) => self.write_byte(0xfe), // 다른 글자(한글 등)는 글꼴에 없어서 ■로 대신해요.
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
                0x80..=0xbf => {} // UTF-8의 이어지는 바이트
                // 한글 같은 다른 글자는 글꼴에 없어서 ■ 모양(0xfe)으로 대신해요.
                _ => self.write_byte(0xfe),
            }
        }
    }

    /// 다음 줄로 내려가요. 이미 맨 아랫줄이면 글 영역을 한 줄 위로 올려요(스크롤).
    fn new_line(&mut self) {
        self.column = 0;
        let rows = self.rows();
        if self.row < rows - 1 {
            self.row += 1;
            return;
        }
        // 칸 배열에서 한 줄씩 위로 옮기며, 바뀐 칸만 다시 그려요.
        self.hide_cursor();
        let cols = self.cols();
        for row in TOP + 1..rows {
            for col in 0..cols {
                let below = self.cells[row][col];
                self.put(row - 1, col, below);
            }
        }
        self.clear_row(rows - 1);
    }

    fn clear_row(&mut self, row: usize) {
        for col in 0..self.cols() {
            self.put(row, col, BLANK);
        }
    }

    /// 처음 한 번: 화면 전체를 검게 칠해요. 격자에 안 들어가는 오른쪽, 아래쪽 자투리까지요.
    /// 빈 칸(공백 글자 + 검은 배경)은 픽셀이 모두 검은색이라, 칸 배열만 BLANK로 맞추면 돼요.
    pub fn clear_everything(&mut self) {
        let s = screen();
        if s.present {
            for y in 0..s.height {
                for x in 0..s.width {
                    put_pixel(s, x, y, s.colors[Color::Black as usize]);
                }
            }
        }
        for row in self.cells.iter_mut() {
            row.fill(BLANK);
        }
        self.cursor_at = None;
    }

    /// 글 영역을 지우고 커서를 맨 앞으로 옮겨요. 상태 표시줄과 태스크 칸은 그대로 둬요.
    pub fn clear_screen(&mut self) {
        self.hide_cursor();
        for row in TOP..self.rows() {
            self.clear_row(row);
        }
        // 구분선
        let color = (Color::LightGray as u16) << 8;
        for col in 0..self.cols() {
            self.put(DIVIDER, col, color | 0xc4); // 0xc4 = 가로줄 모양 글자(코드 페이지 437)
        }
        self.row = TOP;
        self.column = 0;
        self.move_cursor();
    }

    /// 커서가 그려져 있으면 그 칸을 원래 글자로 다시 그려 지워요.
    fn hide_cursor(&mut self) {
        if let Some((row, col)) = self.cursor_at.take() {
            draw_cell(row, col, self.cells[row][col]);
        }
    }

    /// 커서를 지금 쓰는 위치로 옮겨요. VGA 시절에는 하드웨어가 커서를 그려 줬지만,
    /// 이제는 칸 아래쪽에 밑줄을 직접 그려요.
    fn move_cursor(&mut self) {
        let pos = (self.row, self.column.min(self.cols() - 1));
        if self.cursor_at == Some(pos) {
            return;
        }
        self.hide_cursor();
        self.cursor_on = true;
        draw_cursor_line(pos.0, pos.1, Color::LightGray);
        self.cursor_at = Some(pos);
    }

    /// 타이머가 0.5초마다 불러서 커서를 깜빡이게 해요.
    fn blink(&mut self) {
        let Some((row, col)) = self.cursor_at else { return };
        self.cursor_on = !self.cursor_on;
        if self.cursor_on {
            draw_cursor_line(row, col, Color::LightGray);
        } else {
            draw_cell(row, col, self.cells[row][col]);
        }
    }

    /// 백스페이스: 한 칸 뒤로 가서 그 칸을 지워요. 줄의 맨 앞이면 윗줄 끝으로 가요.
    pub fn backspace(&mut self) {
        if self.column > 0 {
            self.column -= 1;
        } else if self.row > TOP {
            self.row -= 1;
            self.column = self.cols() - 1;
        } else {
            return;
        }
        self.hide_cursor();
        self.put(self.row, self.column, BLANK);
        self.move_cursor();
    }
}

/// 맨 윗줄 상태 표시줄을 그려요. 타이머 인터럽트가 부르니 락 없이 0번 줄에만 바로 그려요.
/// 0번 줄은 Writer가 절대 건드리지 않아서 서로 부딪히지 않아요.
/// (칸 배열을 쓰지 않으니 바뀐 칸만 그리기는 못 해요. 대신 바뀐 글자만 비교하려고 지난 내용을 기억해요.)
pub fn draw_status(ticks: u64) {
    static mut LAST: [u8; MAX_COLS] = [0; MAX_COLS];
    let color = (Color::Blue as u16) << 4 | Color::White as u16;
    let mut line = StatusLine { buf: [b' '; MAX_COLS], len: 0 };
    let hz = crate::pic::TIMER_HZ as u64;
    let s = screen();
    let _ = fmt::write(
        &mut line,
        format_args!(
            " my_os stage 16 ({} {}x{}, {} CPU)   uptime {}.{}s   tasks {}   switches {}   ip {}",
            s.firmware,
            s.width,
            s.height,
            crate::smp::online(),
            ticks / hz,
            ticks % hz / 10,
            crate::scheduler::TASK_COUNT.load(Ordering::Relaxed),
            crate::scheduler::SWITCHES.load(Ordering::Relaxed),
            // 인터럽트 안이라 네트워크 스택의 락은 잡지 않아요. net 태스크가 적어 둔 값을 읽기만 해요.
            crate::net::wire::IpFmt(crate::net::STATUS_IP.load(Ordering::Relaxed).to_be_bytes())
        ),
    );
    // 타이머 인터럽트 안에서만 불리고, 인터럽트는 겹치지 않으니 LAST를 혼자 써요.
    let last = unsafe { &mut *core::ptr::addr_of_mut!(LAST) };
    for col in 0..s.cols {
        let byte = line.buf[col];
        if last[col] != byte {
            last[col] = byte;
            draw_cell(0, col, color << 8 | byte as u16);
        }
    }
}

/// 타이머 인터럽트가 매번 불러요. 0.5초마다 커서를 깜빡여요.
pub fn tick(ticks: u64) {
    if ticks % (crate::pic::TIMER_HZ as u64 / 2) == 0 {
        WRITER.lock().blink();
    }
}

/// 힙 없이 글자를 모으는 작은 고정 크기 버퍼(인터럽트 안에서는 메모리 할당을 피해요).
struct StatusLine {
    buf: [u8; MAX_COLS],
    len: usize,
}

impl fmt::Write for StatusLine {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            if self.len < MAX_COLS {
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
    // (15단계) 시리얼 락도 write 한 번 동안 쥐어요. 큰 커널 잠금 없이 도는 커널 메시지(net, 정리 등)가
    // 프로그램 출력 한 줄 한가운데 끼어들지 않게요. 순서: WRITER -> SERIAL.
    let mut serial = crate::serial::SERIAL.lock();
    for &b in bytes {
        writer.write_console_byte(b);
        if b != 0x0c && b != 0x1b {
            serial.write_byte(b);
        }
    }
    drop(serial);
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

/// 태스크 칸 하나에 글자를 그려요. 칸 너비(화면 너비의 절반)를 넘는 부분은 잘라요.
/// 화면 전체를 한 락으로 다루는 게 규칙이라 같은 WRITER 락을 잡아요.
pub fn draw_panel(panel: usize, text: &str, fg: Color) {
    let row = PANEL_TOP + panel / 2;
    let mut writer = WRITER.lock();
    let width = writer.cols() / 2;
    let col0 = (panel % 2) * width;
    let color = (Color::Black as u16) << 12 | (fg as u16) << 8;
    let mut bytes = text.bytes();
    for col in 0..width - 1 {
        let b = bytes.next().filter(|b| (0x20..=0x7e).contains(b)).unwrap_or(b' ');
        writer.put(row, col0 + col, color | b as u16);
    }
}

/// 태스크가 끝나면 스케줄러가 그 칸을 지워요.
pub fn clear_panel(panel: usize) {
    draw_panel(panel, "", Color::DarkGray);
}

/// 힙 없이 짧은 글자를 만드는 버퍼. 태스크 칸 그리기에 써요.
pub struct PanelText {
    buf: [u8; MAX_COLS],
    len: usize,
}

impl PanelText {
    pub fn new() -> PanelText {
        PanelText { buf: [0; MAX_COLS], len: 0 }
    }
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl fmt::Write for PanelText {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            if self.len < MAX_COLS {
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
        let mut text = $crate::console::PanelText::new();
        let _ = core::fmt::Write::write_fmt(&mut text, format_args!($($arg)*));
        $crate::console::draw_panel($panel, text.as_str(), $color);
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
    ($($arg:tt)*) => ($crate::console::_print(format_args!($($arg)*)));
}

#[macro_export]
macro_rules! println {
    () => ($crate::print!("\n"));
    ($($arg:tt)*) => ($crate::print!("{}\n", format_args!($($arg)*)));
}
