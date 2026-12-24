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
//! (37단계) 칸에는 유니코드 글자 번호를 기억해요. ASCII와 상자 선처럼 예전 글꼴(font.rs, Spleen)에 있는 글자는
//! 그대로 그리고, 한글, 한자, 가나, 그림 글자 같은 나머지는 GNU Unifont(unifont.rs)에서 꺼내 그려요.
//! 글자 폭은 musl과 같은 wcwidth(wcwidth.rs)로 셈해요. 넓은 글자(폭 2)는 칸 두 개를 차지하고, 오른쪽 칸에는
//! "넓은 글자의 오른쪽 반"이라는 표시(RIGHT)를 남겨요. 깨진 UTF-8 바이트는 U+FFFD(물음표 마름모)로 보여요.
//! 첫가끝(조합형) 한글 자모가 이어서 오면 완성형 한 글자로 합쳐 그려요. 다른 결합 문자는 아직 그리지 않아요.

use crate::font;
use crate::unifont;
use crate::wcwidth::wcwidth;
use crate::lock::IrqLock;
use alloc::vec::Vec;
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

/// (37단계) 칸 하나의 값(u32): 아래 21비트가 유니코드 글자 번호, 21번 비트가 "넓은 글자의 오른쪽 반",
/// 위 8비트가 색(위 4비트 배경, 아래 4비트 글자색)이에요. 36단계까지는 "글자 | 색 << 8"의 u16이었어요.
pub type Cell = u32;
const CP_MASK: u32 = 0x1f_ffff;
const RIGHT: u32 = 1 << 21;

#[inline(always)]
const fn make_cell(color: u8, cp: u32) -> Cell {
    (color as u32) << 24 | cp
}

/// 칸 하나에 그릴 8x16 픽셀(한 줄 1바이트)을 만들어요.
fn cell_bits(cell: Cell) -> [u8; 16] {
    let cp = cell & CP_MASK;
    if cell & RIGHT == 0 {
        if let Some(b) = cp437(cp) {
            return font::FONT[b as usize];
        }
    }
    let wide_cell = cell & RIGHT != 0 || wcwidth(cp) == 2;
    let glyph = unifont::glyph(cp).or_else(|| unifont::glyph(0xfffd));
    let mut out = [0u8; 16];
    let Some(g) = glyph else { return font::FONT[0xfe] };
    for (line, o) in out.iter_mut().enumerate() {
        let row = g.row(line);
        *o = if wide_cell {
            if !g.wide {
                // 좁은 모양인데 두 칸을 차지하는 글자: 왼쪽 칸에만 그려요.
                if cell & RIGHT != 0 { 0 } else { (row >> 8) as u8 }
            } else if cell & RIGHT != 0 {
                row as u8
            } else {
                (row >> 8) as u8
            }
        } else if g.wide {
            // 넓은 모양인데 한 칸짜리 글자: 이웃한 두 픽셀을 하나로 합쳐 반으로 줄여요.
            let mut b = 0u8;
            for i in 0..8 {
                if row & (0xc000 >> (i * 2)) != 0 {
                    b |= 0x80 >> i;
                }
            }
            b
        } else {
            (row >> 8) as u8
        };
    }
    out
}

// 8x16 글자 하나를 그려요: at(왼쪽 위 픽셀의 주소), stride(한 줄의 바이트 수), bits(글자 16바이트), fg, bg.
// 어셈블리로 쓴 까닭: KVM 없는 QEMU는 두 페이지에 걸친 명령을 돌 때마다 다시 찾아서 수십 배 느려요. 컴파일러가 픽셀 반복문을 그런 자리에
// 놓으면(코드가 조금만 바뀌어도 그럴 수 있어요) 150줄을 내는 데 1분이 넘게 걸렸어요. 128바이트에 맞춰 두면 페이지를 넘지 않아요.
core::arch::global_asm!(
    ".macro CONSOLE_BLIT name, bytes",
    ".p2align 7",
    ".global \\name",
    "\\name:",
    "push rbx",
    "mov r9d, 16",
    "2:",
    "movzx eax, byte ptr [rdx]",
    "inc rdx",
    "shl eax, 24",
    "mov r10, rdi",
    "mov r11d, 8",
    "3:",
    "add eax, eax", // 맨 위 비트가 CF로 나와요.
    "mov ebx, r8d",
    "cmovc ebx, ecx",
    ".if \\bytes == 4",
    "mov dword ptr [r10], ebx",
    ".else",
    "mov word ptr [r10], bx",
    "shr ebx, 16",
    "mov byte ptr [r10 + 2], bl",
    ".endif",
    "add r10, \\bytes",
    "dec r11d",
    "jnz 3b",
    "add rdi, rsi",
    "dec r9d",
    "jnz 2b",
    "pop rbx",
    "ret",
    ".endm",
    ".text",
    "CONSOLE_BLIT console_blit32, 4",
    "CONSOLE_BLIT console_blit24, 3",
);
unsafe extern "sysv64" {
    fn console_blit32(at: *mut u8, stride: usize, bits: *const u8, fg: u32, bg: u32);
    fn console_blit24(at: *mut u8, stride: usize, bits: *const u8, fg: u32, bg: u32);
}

/// 칸 (row, col)에 글자 하나를 그려요. 색 바이트의 위 4비트가 배경색, 아래 4비트가 글자색이에요.
fn draw_cell(row: usize, col: usize, cell: Cell) {
    let s = screen();
    if !s.present || row >= s.rows || col >= s.cols {
        return;
    }
    let glyph = &cell_bits(cell);
    let fg = s.colors[(cell >> 24 & 0x0f) as usize];
    let bg = s.colors[(cell >> 28 & 0x0f) as usize];
    let x0 = col * font::WIDTH * s.scale;
    let y0 = row * font::HEIGHT * s.scale;
    if (s.bpp == 4 || s.bpp == 3) && s.scale == 1 {
        // 가장 흔한 경우(UEFI는 픽셀 4바이트, BIOS는 3바이트, 확대 없음)는 빠른 길로 그려요. 스크롤할 때 수천 칸을 그리니 차이가 커요.
        unsafe {
            let at = s.base.add((y0 * s.stride + x0) * s.bpp);
            if s.bpp == 4 {
                console_blit32(at, s.stride * 4, glyph.as_ptr(), fg, bg);
            } else {
                console_blit24(at, s.stride * 3, glyph.as_ptr(), fg, bg);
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
    /// 커서 위치(화면 전체의 칸 좌표). column == cols는 "줄 끝에 닿았음": 다음 글자가 오면 다음 줄로 가요.
    row: usize,
    column: usize,
    /// 지금 글자색(위 4비트 배경, 아래 4비트 글자). fg/bg/bold/reverse에서 계산해요.
    color: u8,
    fg: u8,
    bg: u8,
    bold: bool,
    reverse: bool,
    /// (19단계) 제어 코드를 읽는 중인 상태: 0 보통, 1 ESC 다음, 2 ESC [ (CSI), 3 한 바이트 건너뛰기,
    /// 5 ESC ] (OSC, BEL이나 ESC \ 까지), 6 OSC 안의 ESC
    escape: u8,
    params: [u16; 16],
    nparams: usize,
    /// CSI 바로 뒤의 '?' 같은 표시(0이면 없음)
    private: u8,
    /// 스크롤 영역(화면 전체의 줄 번호, 둘 다 포함). ESC [ r 로 바꿔요(vi, less).
    scroll_top: usize,
    scroll_bot: usize,
    /// 줄 끝에서 다음 줄로 넘어가기(ESC [ ? 7 h/l)
    autowrap: bool,
    cursor_visible: bool,
    /// ESC 7 / ESC [ s 로 저장한 커서와 색
    saved: (usize, usize, u8, u8, bool, bool),
    /// UTF-8 한 글자를 모으는 중: (지금까지의 값, 남은 바이트 수, 전체 바이트 수)
    utf8: (u32, u8, u8),
    /// 화면이 프로그램에 답할 것(ESC [ 6 n 에 대한 커서 위치 등). console_write가 꺼내 가요.
    reply: Vec<u8>,
    /// 다른 화면(ESC [ ? 1049 h): 원래 글 영역을 여기 맡겨 둬요.
    alt_saved: Option<Vec<Cell>>,
    /// 화면에 있는 칸 내용(Cell). 스크롤할 때 프레임버퍼를 읽지 않으려고 기억해 둬요.
    cells: [[Cell; MAX_COLS]; MAX_ROWS],
    /// 커서가 지금 그려져 있는 칸, 그리고 깜빡임 상태
    cursor_at: Option<(usize, usize)>,
    cursor_on: bool,
}

/// 기본 글자색
const DEFAULT_COLOR: u8 = (Color::Black as u8) << 4 | Color::LightGray as u8;

/// 빈 칸과 스크롤로 새로 생긴 줄은 항상 검은 바탕으로 채워요.
const BLANK: Cell = make_cell((Color::Black as u8) << 4 | Color::LightGray as u8, b' ' as u32);

/// ANSI 색 번호(0 검정, 1 빨강, 2 초록, 3 노랑, 4 파랑, 5 자홍, 6 청록, 7 흰색) -> VGA 팔레트 번호
const ANSI_TO_VGA: [u8; 8] = [0, 4, 2, 6, 1, 5, 3, 7];

/// 화면은 하나뿐이니 전역 Writer도 하나만 두고, 락으로 보호해요.
/// 락을 잡는 동안은 인터럽트가 꺼져서, 글을 쓰다가 다른 태스크로 바뀌는 일이 없어요.
pub static WRITER: IrqLock<Writer> = IrqLock::new(Writer {
    row: TOP,
    column: 0,
    color: DEFAULT_COLOR,
    fg: 7,
    bg: 0,
    bold: false,
    reverse: false,
    escape: 0,
    params: [0; 16],
    nparams: 0,
    private: 0,
    scroll_top: TOP,
    scroll_bot: usize::MAX,
    autowrap: true,
    cursor_visible: true,
    saved: (TOP, 0, 7, 0, false, false),
    utf8: (0, 0, 0),
    reply: Vec::new(),
    alt_saved: None,
    cells: [[BLANK; MAX_COLS]; MAX_ROWS],
    cursor_at: None,
    cursor_on: true,
});

/// 유니코드 글자 중 예전 글꼴(코드 페이지 437, Spleen)에 있는 것들. 없으면 None이고 Unifont로 그려요.
fn cp437(c: u32) -> Option<u8> {
    Some(match c {
        0x20..=0x7e => c as u8,
        0xa0 => b' ',
        0xb0 => 0xf8, 0xb1 => 0xf1, 0xb2 => 0xfd, 0xb7 => 0xfa, 0xe9 => 0x82, 0xfc => 0x81, 0xf6 => 0x94, 0xe4 => 0x84,
        0x2022 | 0x25cf => 0x07, 0x2026 => 0xfa, 0x2190 => 0x1b, 0x2191 => 0x18, 0x2192 => 0x1a, 0x2193 => 0x19,
        0x2500 | 0x2501 => 0xc4, 0x2502 | 0x2503 => 0xb3, 0x250c | 0x256d => 0xda, 0x2510 | 0x256e => 0xbf,
        0x2514 | 0x2570 => 0xc0, 0x2518 | 0x256f => 0xd9, 0x251c => 0xc3, 0x2524 => 0xb4, 0x252c => 0xc2,
        0x2534 => 0xc1, 0x253c => 0xc5, 0x2550 => 0xcd, 0x2551 => 0xba, 0x2554 => 0xc9, 0x2557 => 0xbb,
        0x255a => 0xc8, 0x255d => 0xbc, 0x2580 => 0xdf, 0x2584 => 0xdc, 0x2588 => 0xdb, 0x2591 => 0xb0,
        0x2592 => 0xb1, 0x2593 => 0xb2, 0x25a0 => 0xfe, 0x221a => 0xfb,
        _ => return None,
    })
}

/// (37단계) 첫가끝 한글 자모 합치기: 앞 칸의 글자 prev 뒤에 폭 0인 자모 c가 오면 완성형 글자를 돌려줘요.
///   초성(U+1100~1112) + 중성(U+1161~1175) -> 가~히 (받침 없음)
///   받침 없는 완성형 + 종성(U+11A8~11C2) -> 받침 있는 글자
/// macOS가 파일 이름을 이렇게 나눠서(NFD) 저장해요.
fn compose_hangul(prev: u32, c: u32) -> Option<u32> {
    match (prev, c) {
        (0x1100..=0x1112, 0x1161..=0x1175) => Some(0xac00 + ((prev - 0x1100) * 21 + (c - 0x1161)) * 28),
        (0xac00..=0xd7a3, 0x11a8..=0x11c2) if (prev - 0xac00) % 28 == 0 => Some(prev + (c - 0x11a7)),
        _ => None,
    }
}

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

    /// 스크롤 영역의 아랫줄(처음에는 화면 맨 아랫줄)
    fn bot(&self) -> usize {
        self.scroll_bot.min(self.rows() - 1)
    }

    /// 칸에 값을 쓰고 그려요. 이미 같은 값이면 그리지 않아요(바뀐 칸만 그리기).
    fn put(&mut self, row: usize, col: usize, cell: Cell) {
        if row >= MAX_ROWS || col >= MAX_COLS {
            return;
        }
        if self.cells[row][col] != cell {
            if self.cursor_at == Some((row, col)) {
                self.cursor_at = None; // 커서 자리가 새 글자로 덮였어요.
            }
            self.cells[row][col] = cell;
            draw_cell(row, col, cell);
        }
    }

    /// 지울 때 채우는 칸: 지금 배경색의 공백
    fn blank(&self) -> Cell {
        let bg = if self.reverse { self.fg & 7 } else { self.bg };
        make_cell(bg << 4 | Color::LightGray as u8, b' ' as u32)
    }

    /// (37단계) from..to 칸을 새로 쓰기 전에, 그 바깥에 걸친 넓은 글자의 반쪽을 지워요.
    /// (넓은 글자의 한쪽 반만 덮이면 다른 반이 엉뚱하게 남아요.)
    fn break_wide(&mut self, row: usize, from: usize, to: usize) {
        let cols = self.cols();
        if row >= MAX_ROWS || from >= to {
            return;
        }
        if from > 0 && from < cols && self.cells[row][from] & RIGHT != 0 {
            let b = self.blank();
            self.put(row, from - 1, b);
        }
        if to < cols && self.cells[row][to] & RIGHT != 0 {
            let b = self.blank();
            self.put(row, to, b);
        }
    }

    /// (37단계) 칸을 밀고 당긴 뒤(ESC [ @, ESC [ P) 짝을 잃은 넓은 글자 반쪽을 공백으로 바꿔요.
    fn fix_row(&mut self, row: usize) {
        let cols = self.cols();
        for col in 0..cols {
            let cell = self.cells[row][col];
            let lone_right = cell & RIGHT != 0
                && (col == 0 || self.cells[row][col - 1] | RIGHT != cell);
            let lone_left = cell & RIGHT == 0
                && wcwidth(cell & CP_MASK) == 2
                && (col + 1 >= cols || self.cells[row][col + 1] != cell | RIGHT);
            if lone_right || lone_left {
                let b = (cell & 0xff00_0000) | b' ' as u32;
                self.put(row, col, b);
            }
        }
    }

    fn update_color(&mut self) {
        let mut fg = self.fg;
        if self.bold && fg < 8 {
            fg += 8;
        }
        let (f, b) = if self.reverse { (self.bg, fg) } else { (fg, self.bg) };
        self.color = (b & 0x0f) << 4 | (f & 0x0f);
    }

    /// (37단계) 글자 하나(유니코드 번호)를 지금 위치에 찍고 폭만큼 오른쪽으로 가요(줄 끝이면 다음 줄로).
    ///   폭 1   칸 하나
    ///   폭 2   칸 두 개. 줄 끝에 한 칸만 남았으면 다음 줄로 넘어가서 찍어요(xterm, 리눅스 콘솔과 같아요).
    ///   폭 0   앞 글자에 얹는 글자. 한글 자모면 앞 글자와 합치고, 아니면 그리지 않아요.
    fn put_char(&mut self, cp: u32) {
        let cols = self.cols();
        let w = wcwidth(cp);
        if w == 0 {
            self.combine(cp);
            return;
        }
        if w < 0 && cp < 0xa0 {
            return; // C1 제어 문자: 그리지 않아요.
        }
        let (cp, width) = if w < 0 { (0xfffd, 1) } else if w == 2 && cols >= 2 { (cp, 2) } else { (cp, 1) };
        if self.column + width > cols {
            if self.autowrap {
                if width == 2 && self.column < cols {
                    // 남은 한 칸은 비워 두고 다음 줄로 가요.
                    let (row, col) = (self.row, self.column);
                    self.break_wide(row, col, col + 1);
                    let b = self.blank();
                    self.put(row, col, b);
                }
                self.column = 0;
                self.line_feed();
            } else {
                self.column = cols - width;
            }
        }
        let (row, col) = (self.row, self.column);
        self.break_wide(row, col, col + width);
        let cell = make_cell(self.color, cp);
        self.put(row, col, cell);
        if width == 2 {
            self.put(row, col + 1, cell | RIGHT);
        }
        self.column += width;
    }

    /// 폭 0인 글자를 바로 앞 칸의 글자와 합쳐요(한글 자모만).
    fn combine(&mut self, cp: u32) {
        let cols = self.cols();
        let row = self.row;
        let mut col = self.column.min(cols);
        if col == 0 {
            return;
        }
        col -= 1;
        if self.cells[row][col] & RIGHT != 0 && col > 0 {
            col -= 1;
        }
        let cell = self.cells[row][col];
        let Some(new) = compose_hangul(cell & CP_MASK, cp) else { return };
        let color = cell & 0xff00_0000;
        self.put(row, col, color | new);
        if col + 1 < cols && wcwidth(new) == 2 {
            self.put(row, col + 1, color | new | RIGHT);
        }
    }

    /// 커널 메시지(print!)용: 줄바꿈은 맨 앞으로 + 한 줄 아래
    pub fn write_char(&mut self, c: char) {
        match c {
            '\n' => self.new_line(),
            '\0'..='\x1f' | '\x7f' => {}
            c => self.put_char(c as u32),
        }
    }

    pub fn write_byte(&mut self, byte: u8) {
        self.write_char(byte as char);
    }

    /// 한 줄 아래로. 스크롤 영역의 맨 아랫줄이면 영역을 한 줄 올려요.
    fn line_feed(&mut self) {
        let bot = self.bot();
        if self.row == bot {
            self.scroll_up(self.scroll_top, bot, 1);
        } else if self.row < self.rows() - 1 {
            self.row += 1;
        }
    }

    /// 한 줄 위로(ESC M). 스크롤 영역의 맨 윗줄이면 영역을 한 줄 내려요.
    fn reverse_line_feed(&mut self) {
        if self.row == self.scroll_top {
            self.scroll_down(self.scroll_top, self.bot(), 1);
        } else if self.row > TOP {
            self.row -= 1;
        }
    }

    /// top..=bot 줄을 n줄 위로 올리고 아래를 비워요.
    fn scroll_up(&mut self, top: usize, bot: usize, n: usize) {
        if top > bot {
            return;
        }
        let n = n.min(bot - top + 1);
        self.hide_cursor();
        let cols = self.cols();
        for row in top..=bot - n {
            for col in 0..cols {
                let below = self.cells[row + n][col];
                self.put(row, col, below);
            }
        }
        let blank = self.blank();
        for row in bot + 1 - n..=bot {
            for col in 0..cols {
                self.put(row, col, blank);
            }
        }
    }

    /// top..=bot 줄을 n줄 아래로 내리고 위를 비워요.
    fn scroll_down(&mut self, top: usize, bot: usize, n: usize) {
        if top > bot {
            return;
        }
        let n = n.min(bot - top + 1);
        self.hide_cursor();
        let cols = self.cols();
        for row in (top + n..=bot).rev() {
            for col in 0..cols {
                let above = self.cells[row - n][col];
                self.put(row, col, above);
            }
        }
        let blank = self.blank();
        for row in top..top + n {
            for col in 0..cols {
                self.put(row, col, blank);
            }
        }
    }

    fn erase(&mut self, row: usize, from: usize, to: usize) {
        let blank = self.blank();
        self.break_wide(row, from, to.min(self.cols()));
        for col in from..to.min(self.cols()) {
            self.put(row, col, blank);
        }
    }

    /// 사용자 프로그램이 보낸 바이트를 찍어요. 제어 문자와 VT100(xterm, 리눅스 콘솔) 제어 코드를 처리해요.
    pub fn write_console_byte(&mut self, byte: u8) {
        match self.escape {
            0 => self.plain(byte),
            1 => {
                self.escape = 0;
                match byte {
                    b'[' => {
                        self.escape = 2;
                        self.params = [0; 16];
                        self.nparams = 0;
                        self.private = 0;
                    }
                    b']' => self.escape = 5,
                    b'(' | b')' | b'*' | b'+' | b'#' | b'%' => self.escape = 3,
                    b'7' => self.save_cursor(),
                    b'8' => self.restore_cursor(),
                    b'M' => self.reverse_line_feed(),
                    b'D' => self.line_feed(),
                    b'E' => {
                        self.column = 0;
                        self.line_feed();
                    }
                    b'c' => self.reset(),
                    _ => {} // ESC = / ESC > (키패드 모드) 등은 그냥 넘어가요.
                }
            }
            2 => match byte {
                b'0'..=b'9' => {
                    // (19단계) 지금 채우는 칸은 nparams - 1번이에요. 예전에는 두 번째 숫자부터 다음 칸에 들어가서
                    // ESC[39;1H가 3번째 줄로 갔어요(vi 화면이 깨졌어요).
                    if self.nparams == 0 {
                        self.nparams = 1;
                    }
                    let i = (self.nparams - 1).min(15);
                    self.params[i] = self.params[i].saturating_mul(10).saturating_add((byte - b'0') as u16);
                }
                b';' | b':' => {
                    if self.nparams == 0 {
                        self.nparams = 1;
                    }
                    self.nparams = (self.nparams + 1).min(16);
                }
                b'?' | b'>' | b'=' | b'<' => self.private = byte,
                0x20..=0x2f => {}
                0x40..=0x7e => {
                    self.escape = 0;
                    self.csi(byte);
                }
                0x1b => self.escape = 1,
                0x18 | 0x1a => self.escape = 0,
                _ => self.plain(byte), // 코드 한가운데의 \r, \b 같은 제어 문자도 처리해요(VT100과 같아요).
            },
            3 => self.escape = 0,
            5 => match byte {
                0x07 => self.escape = 0,
                0x1b => self.escape = 6,
                _ => {}
            },
            _ => self.escape = 0, // OSC 끝(ESC \)
        }
    }

    fn plain(&mut self, byte: u8) {
        // (37단계) UTF-8: 여러 바이트를 모아 한 글자로. 틀린 바이트(이어지는 바이트가 모자라거나, 너무 길게 쓴
        // 글자, 서로게이트, U+10FFFF보다 큰 번호)는 U+FFFD 하나로 보여요(리눅스 콘솔과 같아요).
        if self.utf8.1 > 0 {
            if byte & 0xc0 == 0x80 {
                self.utf8.0 = self.utf8.0 << 6 | (byte & 0x3f) as u32;
                self.utf8.1 -= 1;
                if self.utf8.1 == 0 {
                    let (c, _, len) = self.utf8;
                    let min = match len { 2 => 0x80, 3 => 0x800, _ => 0x10000 };
                    let ok = c >= min && c <= 0x10ffff && !(0xd800..=0xdfff).contains(&c);
                    self.put_char(if ok { c } else { 0xfffd });
                }
                return;
            }
            self.utf8 = (0, 0, 0);
            self.put_char(0xfffd);
        }
        match byte {
            0x1b => self.escape = 1,
            b'\r' => self.column = 0,
            b'\n' | 0x0b => self.line_feed(),
            // 폼 피드: 글 영역 지우기 (옛 셸(fsh)의 clear가 써요)
            0x0c => self.clear_screen(),
            0x08 => {
                self.column = self.column.min(self.cols() - 1);
                self.column = self.column.saturating_sub(1);
            }
            b'\t' => {
                let next = (self.column / 8 + 1) * 8;
                self.column = next.min(self.cols() - 1);
            }
            0x20..=0x7e => self.put_char(byte as u32),
            0xc2..=0xdf => self.utf8 = ((byte & 0x1f) as u32, 1, 2),
            0xe0..=0xef => self.utf8 = ((byte & 0x0f) as u32, 2, 3),
            0xf0..=0xf4 => self.utf8 = ((byte & 0x07) as u32, 3, 4),
            0x80..=0xff => self.put_char(0xfffd),
            _ => {} // 벨(0x07) 등 다른 제어 문자는 무시해요.
        }
    }

    /// n번째 숫자(없거나 0이면 기본값)
    fn param(&self, i: usize, default: u16) -> usize {
        if i < self.nparams && self.params[i] != 0 { self.params[i] as usize } else { default as usize }
    }

    fn goto(&mut self, row: usize, col: usize) {
        self.row = (TOP + row).min(self.rows() - 1);
        self.column = col.min(self.cols() - 1);
    }

    fn csi(&mut self, fin: u8) {
        let cols = self.cols();
        let rows = self.rows();
        if self.private == b'?' {
            let on = fin == b'h';
            if fin != b'h' && fin != b'l' {
                return;
            }
            for i in 0..self.nparams.max(1) {
                match self.params[i] {
                    25 => self.cursor_visible = on,
                    7 => self.autowrap = on,
                    47 | 1047 | 1049 => self.alt_screen(on),
                    _ => {}
                }
            }
            return;
        }
        if self.private != 0 {
            return; // ESC [ > c 같은 것은 무시
        }
        match fin {
            b'A' => {
                let limit = if self.row >= self.scroll_top { self.scroll_top } else { TOP };
                self.row = self.row.saturating_sub(self.param(0, 1)).max(limit);
                self.column = self.column.min(cols - 1);
            }
            b'B' | b'e' => {
                let limit = if self.row <= self.bot() { self.bot() } else { rows - 1 };
                self.row = (self.row + self.param(0, 1)).min(limit);
                self.column = self.column.min(cols - 1);
            }
            b'C' | b'a' => self.column = (self.column + self.param(0, 1)).min(cols - 1),
            b'D' => self.column = self.column.min(cols - 1).saturating_sub(self.param(0, 1)),
            b'E' => {
                self.row = (self.row + self.param(0, 1)).min(self.bot());
                self.column = 0;
            }
            b'F' => {
                self.row = self.row.saturating_sub(self.param(0, 1)).max(TOP);
                self.column = 0;
            }
            b'G' | b'`' => self.column = (self.param(0, 1) - 1).min(cols - 1),
            b'd' => self.row = (TOP + self.param(0, 1) - 1).min(rows - 1),
            b'H' | b'f' => self.goto(self.param(0, 1) - 1, self.param(1, 1) - 1),
            b'J' => {
                let row = self.row;
                let col = self.column.min(cols);
                match self.param(0, 0) {
                    0 => {
                        self.erase(row, col, cols);
                        for r in row + 1..rows {
                            self.erase(r, 0, cols);
                        }
                    }
                    1 => {
                        for r in TOP..row {
                            self.erase(r, 0, cols);
                        }
                        self.erase(row, 0, col + 1);
                    }
                    _ => {
                        for r in TOP..rows {
                            self.erase(r, 0, cols);
                        }
                    }
                }
            }
            b'K' => {
                let row = self.row;
                let col = self.column.min(cols);
                match self.param(0, 0) {
                    0 => self.erase(row, col, cols),
                    1 => self.erase(row, 0, col + 1),
                    _ => self.erase(row, 0, cols),
                }
            }
            b'L' if self.row >= self.scroll_top && self.row <= self.bot() => {
                let n = self.param(0, 1);
                self.scroll_down(self.row, self.bot(), n);
                self.column = 0;
            }
            b'M' if self.row >= self.scroll_top && self.row <= self.bot() => {
                let n = self.param(0, 1);
                self.scroll_up(self.row, self.bot(), n);
                self.column = 0;
            }
            b'@' => {
                let n = self.param(0, 1);
                let row = self.row;
                let col = self.column.min(cols - 1);
                for c in (col..cols).rev() {
                    let v = if c >= col + n { self.cells[row][c - n] } else { self.blank() };
                    self.put(row, c, v);
                }
                self.fix_row(row);
            }
            b'P' => {
                let n = self.param(0, 1);
                let row = self.row;
                let col = self.column.min(cols - 1);
                for c in col..cols {
                    let v = if c + n < cols { self.cells[row][c + n] } else { self.blank() };
                    self.put(row, c, v);
                }
                self.fix_row(row);
            }
            b'X' => {
                let col = self.column.min(cols - 1);
                let n = self.param(0, 1);
                self.erase(self.row, col, col + n);
            }
            b'S' => self.scroll_up(self.scroll_top, self.bot(), self.param(0, 1)),
            b'T' => self.scroll_down(self.scroll_top, self.bot(), self.param(0, 1)),
            b'm' => self.sgr(),
            b'r' => {
                let top = self.param(0, 1);
                let bot = self.param(1, (rows - TOP) as u16);
                if top < bot && TOP + bot - 1 < rows {
                    self.scroll_top = TOP + top - 1;
                    self.scroll_bot = TOP + bot - 1;
                    self.goto(0, 0);
                } else if self.nparams == 0 {
                    self.scroll_top = TOP;
                    self.scroll_bot = usize::MAX;
                    self.goto(0, 0);
                }
            }
            b's' => self.save_cursor(),
            b'u' => self.restore_cursor(),
            b'n' => match self.param(0, 0) {
                5 => self.reply.extend_from_slice(b"\x1b[0n"),
                6 => {
                    let text = alloc::format!("\x1b[{};{}R", self.row - TOP + 1, self.column.min(cols - 1) + 1);
                    self.reply.extend_from_slice(text.as_bytes());
                }
                _ => {}
            },
            b'c' => self.reply.extend_from_slice(b"\x1b[?6c"),
            _ => {}
        }
    }

    /// SGR(ESC [ ... m): 글자 모양과 색
    fn sgr(&mut self) {
        let n = self.nparams.max(1);
        let mut i = 0;
        while i < n {
            let p = self.params[i];
            match p {
                0 => {
                    self.fg = 7;
                    self.bg = 0;
                    self.bold = false;
                    self.reverse = false;
                }
                1 => self.bold = true,
                2 | 22 => self.bold = false,
                7 => self.reverse = true,
                27 => self.reverse = false,
                30..=37 => self.fg = ANSI_TO_VGA[(p - 30) as usize],
                39 => self.fg = 7,
                40..=47 => self.bg = ANSI_TO_VGA[(p - 40) as usize],
                49 => self.bg = 0,
                90..=97 => self.fg = ANSI_TO_VGA[(p - 90) as usize] + 8,
                100..=107 => self.bg = ANSI_TO_VGA[(p - 100) as usize] + 8,
                38 | 48 => {
                    // 256색(5;n)과 트루컬러(2;r;g;b): 16색 중 가까운 것으로
                    let color = match self.params.get(i + 1) {
                        Some(5) => {
                            let c = self.params.get(i + 2).copied().unwrap_or(7);
                            i += 2;
                            if c < 8 { ANSI_TO_VGA[c as usize] } else if c < 16 { ANSI_TO_VGA[(c - 8) as usize] + 8 } else { 7 }
                        }
                        Some(2) => {
                            let r = self.params.get(i + 2).copied().unwrap_or(0);
                            let g = self.params.get(i + 3).copied().unwrap_or(0);
                            let b = self.params.get(i + 4).copied().unwrap_or(0);
                            i += 4;
                            let idx = (r > 127) as usize | ((g > 127) as usize) << 1 | ((b > 127) as usize) << 2;
                            ANSI_TO_VGA[idx]
                        }
                        _ => 7,
                    };
                    if p == 38 { self.fg = color } else { self.bg = color & 7 }
                }
                _ => {} // 밑줄, 깜빡임 등은 그리지 않아요.
            }
            i += 1;
        }
        self.update_color();
    }

    fn save_cursor(&mut self) {
        self.saved = (self.row, self.column, self.fg, self.bg, self.bold, self.reverse);
    }

    fn restore_cursor(&mut self) {
        let (row, col, fg, bg, bold, reverse) = self.saved;
        self.row = row.clamp(TOP, self.rows() - 1);
        self.column = col.min(self.cols());
        self.fg = fg;
        self.bg = bg;
        self.bold = bold;
        self.reverse = reverse;
        self.update_color();
    }

    /// 다른 화면(ESC [ ? 1049 h/l): 전체 화면 프로그램이 끝나면 원래 글이 돌아와요.
    fn alt_screen(&mut self, on: bool) {
        let (cols, rows) = (self.cols(), self.rows());
        if on && self.alt_saved.is_none() {
            self.save_cursor();
            let mut saved = Vec::with_capacity((rows - TOP) * cols);
            for r in TOP..rows {
                saved.extend_from_slice(&self.cells[r][..cols]);
            }
            self.alt_saved = Some(saved);
            for r in TOP..rows {
                self.erase(r, 0, cols);
            }
        } else if !on {
            if let Some(saved) = self.alt_saved.take() {
                self.hide_cursor();
                for (i, cell) in saved.into_iter().enumerate() {
                    self.put(TOP + i / cols, i % cols, cell);
                }
                self.restore_cursor();
            }
        }
    }

    /// ESC c: 처음 상태로
    fn reset(&mut self) {
        self.fg = 7;
        self.bg = 0;
        self.bold = false;
        self.reverse = false;
        self.update_color();
        self.scroll_top = TOP;
        self.scroll_bot = usize::MAX;
        self.autowrap = true;
        self.cursor_visible = true;
        self.alt_saved = None;
        self.clear_screen();
    }

    /// 커널 메시지: (37단계) 이제 한글도 그대로 보여요(예전에는 ■였어요).
    pub fn write_str_bytes(&mut self, s: &str) {
        for c in s.chars() {
            self.write_char(c);
        }
    }

    /// 다음 줄 맨 앞으로 가요. 이미 맨 아랫줄이면 글 영역을 한 줄 위로 올려요(스크롤).
    fn new_line(&mut self) {
        self.column = 0;
        self.line_feed();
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
        for col in 0..self.cols() {
            self.put(DIVIDER, col, make_cell(Color::LightGray as u8, 0x2500)); // ─ (가로줄)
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
    /// 이제는 칸 아래쪽에 밑줄을 직접 그려요. (19단계) 프로그램이 커서를 숨겼으면(ESC [ ? 25 l) 그리지 않아요.
    fn move_cursor(&mut self) {
        if !self.cursor_visible {
            self.hide_cursor();
            return;
        }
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
}

/// (37단계) /proc/console: 화면 글 영역에 지금 보이는 글자들(UTF-8, 한 줄에 한 화면 줄, 줄 끝 공백은 빼요).
/// 넓은 글자의 오른쪽 반 칸은 건너뛰어요. 시험이 "화면에 정말 무엇이 그려졌는지"를 확인할 때 써요.
pub fn screen_text() -> alloc::string::String {
    let writer = WRITER.lock();
    let (cols, rows) = size();
    let mut out = alloc::string::String::new();
    if !screen().present {
        return out;
    }
    for row in TOP..rows.min(MAX_ROWS) {
        let mut line = alloc::string::String::new();
        for col in 0..cols.min(MAX_COLS) {
            let cell = writer.cells[row][col];
            if cell & RIGHT != 0 {
                continue;
            }
            line.push(char::from_u32(cell & CP_MASK).unwrap_or('\u{fffd}'));
        }
        out.push_str(line.trim_end_matches(' '));
        out.push('\n');
    }
    out
}

/// (19단계) 터미널 창 크기(칸, 줄): 상태 표시줄과 태스크 칸을 뺀 글 영역이에요(stty size, vi, less가 봐요).
pub fn term_size() -> (usize, usize) {
    let (cols, rows) = size();
    (cols, rows.saturating_sub(TOP).max(1))
}

/// 맨 윗줄 상태 표시줄을 그려요. 타이머 인터럽트가 부르니 락 없이 0번 줄에만 바로 그려요.
/// 0번 줄은 Writer가 절대 건드리지 않아서 서로 부딪히지 않아요.
/// (칸 배열을 쓰지 않으니 바뀐 칸만 그리기는 못 해요. 대신 바뀐 글자만 비교하려고 지난 내용을 기억해요.)
pub fn draw_status(ticks: u64) {
    static mut LAST: [u8; MAX_COLS] = [0; MAX_COLS];
    let color = (Color::Blue as u8) << 4 | Color::White as u8;
    let mut line = StatusLine { buf: [b' '; MAX_COLS], len: 0 };
    let hz = crate::pic::TIMER_HZ as u64;
    let s = screen();
    let _ = fmt::write(
        &mut line,
        format_args!(
            " Ferrox stage 53 ({} {}x{}, {} CPU)   uptime {}.{}s   tasks {}   switches {}   ip {}",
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
            draw_cell(0, col, make_cell(color, byte as u32));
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
/// (19단계) 돌려주는 값: 화면이 프로그램에 답할 바이트(ESC [ 6 n의 커서 위치 등). tty가 입력으로 넣어요.
pub fn console_write(bytes: &[u8]) -> Vec<u8> {
    let mut writer = WRITER.lock();
    // (15단계) 시리얼 락도 write 한 번 동안 쥐어요. 큰 커널 잠금 없이 도는 커널 메시지(net, 정리 등)가
    // 프로그램 출력 한 줄 한가운데 끼어들지 않게요. 순서: WRITER -> SERIAL.
    let mut serial = crate::serial::SERIAL.lock();
    for &b in bytes {
        writer.write_console_byte(b);
        if b != 0x0c {
            serial.write_byte(b);
        }
    }
    drop(serial);
    writer.move_cursor();
    core::mem::take(&mut writer.reply)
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

/// 태스크 칸 하나에 글자를 그려요. 칸 너비(화면 너비의 절반)를 넘는 부분은 잘라요.
/// 화면 전체를 한 락으로 다루는 게 규칙이라 같은 WRITER 락을 잡아요.
pub fn draw_panel(panel: usize, text: &str, fg: Color) {
    let row = PANEL_TOP + panel / 2;
    let mut writer = WRITER.lock();
    let width = writer.cols() / 2;
    let col0 = (panel % 2) * width;
    let color = (Color::Black as u8) << 4 | fg as u8;
    let mut bytes = text.bytes();
    for col in 0..width - 1 {
        let b = bytes.next().filter(|b| (0x20..=0x7e).contains(b)).unwrap_or(b' ');
        writer.put(row, col0 + col, make_cell(color, b as u32));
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
