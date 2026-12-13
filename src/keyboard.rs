//! PS/2 키보드: 스캔 코드를 글자로 바꾸고, 한 줄 입력(줄 편집)을 처리해요.
//!
//! 키보드는 글자가 아니라 "몇 번 키가 눌렸다/떼어졌다"는 숫자(스캔 코드)를 보내요.
//! QEMU와 대부분의 PC는 "스캔 코드 세트 1"을 써요.
//!   - 누를 때: 0x01~0x58 같은 값 (예: A = 0x1E)
//!   - 뗄 때: 누를 때 값에 0x80을 더한 값 (예: A를 떼면 0x9E)
//!   - 0xE0이 먼저 오면 화살표 같은 확장 키예요. 지금은 무시해요.

use crate::lock::IrqLock;
use crate::{print, vga};

/// 미국식 배열. 스캔 코드를 배열 위치로 써서 글자를 찾아요. 0은 "글자 없는 키".
const NORMAL: &[u8; 58] = b"\0\x1b1234567890-=\x08\tqwertyuiop[]\n\0asdfghjkl;'`\0\\zxcvbnm,./\0*\0 ";
const SHIFTED: &[u8; 58] = b"\0\x1b!@#$%^&*()_+\x08\tQWERTYUIOP{}\n\0ASDFGHJKL:\"~\0|ZXCVBNM<>?\0*\0 ";

const LEFT_SHIFT: u8 = 0x2a;
const RIGHT_SHIFT: u8 = 0x36;
const CAPS_LOCK: u8 = 0x3a;
const RELEASED: u8 = 0x80;
const EXTENDED_PREFIX: u8 = 0xe0;

/// 한 줄에 받을 수 있는 최대 글자 수. 프롬프트("> ")까지 한 화면 줄에 들어가게 해요.
pub const MAX_LINE: usize = 76;

/// 입력 중인 한 줄.
#[derive(Clone, Copy)]
pub struct Line {
    bytes: [u8; MAX_LINE],
    len: usize,
}

impl Line {
    const fn new() -> Line {
        Line { bytes: [0; MAX_LINE], len: 0 }
    }

    pub fn as_str(&self) -> &str {
        // 넣을 때 ASCII만 넣으니 항상 올바른 UTF-8이에요.
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

struct KeyboardState {
    shift: bool,
    caps_lock: bool,
    extended: bool,
    /// 지금 입력하고 있는 줄
    editing: Line,
    /// Enter를 눌러 완성된 줄. 본 코드(main)가 가져가면 None이 돼요.
    finished: Option<Line>,
}

static STATE: IrqLock<KeyboardState> = IrqLock::new(KeyboardState {
    shift: false,
    caps_lock: false,
    extended: false,
    editing: Line::new(),
    finished: None,
});

/// 키보드 인터럽트 처리 함수가 스캔 코드 하나마다 불러요.
/// Enter로 한 줄이 완성되면 true를 돌려줘요(그러면 셸 태스크를 깨워요).
pub fn handle_scancode(code: u8) -> bool {
    let mut state = STATE.lock();

    if code == EXTENDED_PREFIX {
        state.extended = true;
        return false;
    }
    if state.extended {
        // 확장 키(화살표, 오른쪽 Ctrl 등)의 두 번째 바이트는 건너뛰어요.
        state.extended = false;
        return false;
    }

    let released = code & RELEASED != 0;
    let key = code & !RELEASED;

    match key {
        LEFT_SHIFT | RIGHT_SHIFT => {
            state.shift = !released;
            return false;
        }
        CAPS_LOCK if !released => {
            state.caps_lock = !state.caps_lock;
            return false;
        }
        _ => {}
    }
    if released || key as usize >= NORMAL.len() {
        return false;
    }

    let mut ch = if state.shift { SHIFTED[key as usize] } else { NORMAL[key as usize] };
    if state.caps_lock && ch.is_ascii_alphabetic() {
        // Caps Lock은 글자만 대소문자를 뒤집어요(Shift와 같이 누르면 다시 소문자).
        ch = if ch.is_ascii_lowercase() { ch.to_ascii_uppercase() } else { ch.to_ascii_lowercase() };
    }

    match ch {
        b'\n' => {
            print!("\n");
            // 이전 줄을 아직 main이 안 가져갔다면 새 줄로 덮어써요.
            state.finished = Some(state.editing);
            state.editing = Line::new();
            return true;
        }
        0x08 => {
            // 백스페이스: 줄에 글자가 있을 때만 하나 지워요. 프롬프트는 지우면 안 되니까요.
            if state.editing.len > 0 {
                state.editing.len -= 1;
                vga::backspace();
            }
        }
        0x20..=0x7e => {
            if state.editing.len < MAX_LINE {
                let len = state.editing.len;
                state.editing.bytes[len] = ch;
                state.editing.len += 1;
                print!("{}", ch as char);
            }
        }
        _ => {} // Esc, Tab 같은 키는 무시해요.
    }
    false
}

/// 완성된 줄이 있으면 가져가요. 셸 태스크가 불러요.
/// 키보드 인터럽트도 같은 STATE 락을 잡지만, IrqLock이 잡는 동안 인터럽트를 꺼 줘요.
pub fn take_line() -> Option<Line> {
    STATE.lock().finished.take()
}

/// 가져갈 줄이 있는지만 봐요. 셸이 잠들기 직전에 확인해요.
pub fn has_line() -> bool {
    STATE.lock().finished.is_some()
}
