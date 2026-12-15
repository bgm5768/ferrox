//! PS/2 키보드: 스캔 코드를 바이트로 바꿔 터미널(tty.rs)에 넘겨요.
//!
//! 키보드는 글자가 아니라 "몇 번 키가 눌렸다/떼어졌다"는 숫자(스캔 코드)를 보내요.
//! QEMU와 대부분의 PC는 "스캔 코드 세트 1"을 써요.
//!   - 누를 때: 0x01~0x58 같은 값 (예: A = 0x1E)
//!   - 뗄 때: 누를 때 값에 0x80을 더한 값 (예: A를 떼면 0x9E)
//!   - 0xE0이 먼저 오면 화살표 같은 확장 키예요.
//!
//! (19단계) 18단계까지는 여기서 한 줄을 편집했어요. 이제 키보드는 리눅스 콘솔과 같은 바이트만 만들어요.
//!   Enter = \r, Backspace = 0x7f, Ctrl+글자 = 0x01~0x1a, Alt+글자 = ESC 글자
//!   화살표 = ESC [ A/B/C/D, Home = ESC [ 1 ~, End = ESC [ 4 ~, Insert/Delete = ESC [ 2 ~ / 3 ~,
//!   PgUp/PgDn = ESC [ 5 ~ / 6 ~, F1~F5 = ESC [ [ A ~ E, F6~F10 = ESC [ 17 ~ ...
//! 한 줄 편집, Ctrl+C 같은 시그널, 메아리는 터미널 줄 규칙(tty.rs)이 termios 설정대로 해요.

use crate::lock::IrqLock;

/// 미국식 배열. 스캔 코드를 배열 위치로 써서 글자를 찾아요. 0은 "글자 없는 키".
const NORMAL: &[u8; 58] = b"\0\x1b1234567890-=\x7f\tqwertyuiop[]\r\0asdfghjkl;'`\0\\zxcvbnm,./\0*\0 ";
const SHIFTED: &[u8; 58] = b"\0\x1b!@#$%^&*()_+\x7f\tQWERTYUIOP{}\r\0ASDFGHJKL:\"~\0|ZXCVBNM<>?\0*\0 ";
/// 숫자 키패드(Num Lock 켜짐): 0x47~0x53
const KEYPAD: &[u8; 13] = b"789-456+1230.";

const LEFT_SHIFT: u8 = 0x2a;
const RIGHT_SHIFT: u8 = 0x36;
const CAPS_LOCK: u8 = 0x3a;
const NUM_LOCK: u8 = 0x45;
const CONTROL: u8 = 0x1d; // 왼쪽 Ctrl. 오른쪽 Ctrl은 0xE0 다음에 같은 값이 와요.
const ALT: u8 = 0x38; // 왼쪽 Alt. 오른쪽 Alt(AltGr)는 0xE0 다음에 같은 값이 와요.
const RELEASED: u8 = 0x80;
const EXTENDED_PREFIX: u8 = 0xe0;

struct KeyboardState {
    shift: bool,
    control: bool,
    alt: bool,
    caps_lock: bool,
    num_lock: bool,
    extended: bool,
}

static STATE: IrqLock<KeyboardState> = IrqLock::new(KeyboardState {
    shift: false,
    control: false,
    alt: false,
    caps_lock: false,
    num_lock: true,
    extended: false,
});

/// 키 하나가 만든 바이트들(가장 긴 것: ESC [ 2 4 ~ 다섯 바이트, Alt면 하나 더)
pub struct Bytes {
    buf: [u8; 8],
    len: usize,
}

impl Bytes {
    fn new() -> Bytes {
        Bytes { buf: [0; 8], len: 0 }
    }
    fn push(&mut self, b: u8) {
        if self.len < self.buf.len() {
            self.buf[self.len] = b;
            self.len += 1;
        }
    }
    fn extend(&mut self, s: &[u8]) {
        for &b in s {
            self.push(b);
        }
    }
    pub fn as_slice(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

/// 화살표·편집 키(0xE0 다음 코드, 또는 Num Lock이 꺼진 키패드)가 보내는 글자들
fn special(key: u8) -> Option<&'static [u8]> {
    Some(match key {
        0x48 => b"\x1b[A",  // 위
        0x50 => b"\x1b[B",  // 아래
        0x4d => b"\x1b[C",  // 오른쪽
        0x4b => b"\x1b[D",  // 왼쪽
        0x47 => b"\x1b[1~", // Home
        0x4f => b"\x1b[4~", // End
        0x52 => b"\x1b[2~", // Insert
        0x53 => b"\x1b[3~", // Delete
        0x49 => b"\x1b[5~", // Page Up
        0x51 => b"\x1b[6~", // Page Down
        _ => return None,
    })
}

/// F1~F11 (F12는 고장 찾기용 태스크 목록이라 보내지 않아요)
fn function_key(key: u8) -> Option<&'static [u8]> {
    Some(match key {
        0x3b => b"\x1b[[A",
        0x3c => b"\x1b[[B",
        0x3d => b"\x1b[[C",
        0x3e => b"\x1b[[D",
        0x3f => b"\x1b[[E",
        0x40 => b"\x1b[17~",
        0x41 => b"\x1b[18~",
        0x42 => b"\x1b[19~",
        0x43 => b"\x1b[20~",
        0x44 => b"\x1b[21~",
        0x57 => b"\x1b[23~",
        _ => return None,
    })
}

/// 키보드 인터럽트 처리 함수가 스캔 코드 하나마다 불러요. 터미널에 넘길 바이트들을 돌려줘요.
pub fn handle_scancode(code: u8) -> Bytes {
    let mut out = Bytes::new();
    let mut state = STATE.lock();

    if code == EXTENDED_PREFIX {
        state.extended = true;
        return out;
    }
    let released = code & RELEASED != 0;
    let key = code & !RELEASED;

    if state.extended {
        state.extended = false;
        match key {
            CONTROL => state.control = !released,
            ALT => state.alt = !released,
            _ if released => {}
            0x1c => out.push(b'\r'), // 키패드 Enter
            0x35 => out.push(b'/'),  // 키패드 /
            0x2a | 0x37 => {}        // Print Screen의 앞뒤 조각
            _ => {
                if let Some(seq) = special(key) {
                    if state.alt {
                        out.push(0x1b);
                    }
                    out.extend(seq);
                }
            }
        }
        return out;
    }

    match key {
        LEFT_SHIFT | RIGHT_SHIFT => {
            state.shift = !released;
            return out;
        }
        CONTROL => {
            state.control = !released;
            return out;
        }
        ALT => {
            state.alt = !released;
            return out;
        }
        CAPS_LOCK if !released => {
            state.caps_lock = !state.caps_lock;
            return out;
        }
        NUM_LOCK if !released => {
            state.num_lock = !state.num_lock;
            return out;
        }
        _ => {}
    }
    if released {
        return out;
    }
    if let Some(seq) = function_key(key) {
        out.extend(seq);
        return out;
    }
    // 키패드: Num Lock이면 숫자, 아니면 화살표·편집 키
    if (0x47..=0x53).contains(&key) {
        if state.num_lock && !state.shift {
            out.push(KEYPAD[(key - 0x47) as usize]);
        } else if let Some(seq) = special(key) {
            out.extend(seq);
        } else {
            out.push(KEYPAD[(key - 0x47) as usize]);
        }
        return out;
    }
    if key as usize >= NORMAL.len() {
        return out;
    }

    let mut ch = if state.shift { SHIFTED[key as usize] } else { NORMAL[key as usize] };
    if ch == 0 {
        return out;
    }
    if state.caps_lock && ch.is_ascii_alphabetic() {
        // Caps Lock은 글자만 대소문자를 뒤집어요(Shift와 같이 누르면 다시 소문자).
        ch = if ch.is_ascii_lowercase() { ch.to_ascii_uppercase() } else { ch.to_ascii_lowercase() };
    }
    if state.control {
        ch = match ch {
            b'a'..=b'z' | b'A'..=b'Z' => ch & 0x1f,
            b'@' | b' ' | b'2' => 0,
            b'[' | b'{' | b'3' => 0x1b,
            b'\\' | b'|' | b'4' => 0x1c,
            b']' | b'}' | b'5' => 0x1d,
            b'^' | b'~' | b'6' => 0x1e,
            b'_' | b'-' | b'/' | b'?' | b'7' => 0x1f,
            b'8' | 0x7f => 0x7f,
            _ => ch,
        };
    }
    if state.alt {
        out.push(0x1b);
    }
    out.push(ch);
    out
}
