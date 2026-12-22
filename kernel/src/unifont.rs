//! (37단계) 한글, 한자, 가나, 그림 글자 같은 글자 모양: GNU Unifont 15.1.01.
//!
//! 출처: Ubuntu unifont 패키지(1:15.1.01)의 unifont.hex(평면 0)와 unifont_all.hex(U+1F000~1FAFF).
//! Unifont는 GPLv2+(글꼴 끼워 넣기 예외)와 SIL OFL 1.1 두 가지로 배포돼요. 여기서는 OFL 1.1로 써요.
//! 전문은 이 폴더의 UNIFONT-LICENSE.txt에 있어요.
//!
//! tools/mkfont.py가 unifont.bin을 만들어요(모양은 그 파일 맨 위 설명). 글자 하나는 가로 8픽셀(좁은 글자)이나
//! 16픽셀(넓은 글자), 세로 16픽셀이에요. ASCII와 상자 선처럼 예전 글꼴(font.rs, Spleen)에 있는 글자는
//! 그대로 Spleen으로 그리고, 나머지만 여기서 꺼내요.

static DATA: &[u8] = include_bytes!("unifont.bin");

const PAGES: usize = 0x200;
const PAGE_TABLE: usize = 12;
const SLOTS: usize = PAGE_TABLE + PAGES * 2;

fn u16_at(at: usize) -> usize {
    u16::from_le_bytes([DATA[at], DATA[at + 1]]) as usize
}

fn u32_at(at: usize) -> usize {
    u32::from_le_bytes([DATA[at], DATA[at + 1], DATA[at + 2], DATA[at + 3]]) as usize
}

/// 글자 모양: 좁은 글자면 16바이트(한 줄 1바이트), 넓은 글자면 32바이트(한 줄 2바이트).
#[derive(Clone, Copy)]
pub struct Glyph {
    pub bits: &'static [u8],
    pub wide: bool,
}

impl Glyph {
    /// line번 줄(0~15)의 16픽셀. 맨 왼쪽 픽셀이 가장 높은 비트(0x8000)예요. 좁은 글자는 왼쪽 8픽셀만 차요.
    #[inline(always)]
    pub fn row(&self, line: usize) -> u16 {
        if self.wide {
            (self.bits[line * 2] as u16) << 8 | self.bits[line * 2 + 1] as u16
        } else {
            (self.bits[line] as u16) << 8
        }
    }
}

/// 글자 번호 c의 모양. 없으면 None.
pub fn glyph(c: u32) -> Option<Glyph> {
    let c = c as usize;
    if &DATA[..8] != b"FXFONT01" || c >> 8 >= PAGES {
        return None;
    }
    let page = u16_at(PAGE_TABLE + (c >> 8) * 2);
    if page == 0xffff {
        return None;
    }
    let slot = u32_at(SLOTS + (page * 256 + (c & 0xff)) * 4);
    if slot == 0 {
        return None;
    }
    let count = u32_at(8);
    let data = SLOTS + count * 256 * 4;
    let wide = slot & 1 != 0;
    let at = data + (slot >> 1);
    let len = if wide { 32 } else { 16 };
    DATA.get(at..at + len).map(|bits| Glyph { bits, wide })
}

/// 들어 있는 글자 수(/proc/console 설명과 부팅 메시지용)
pub fn count() -> usize {
    let mut n = 0;
    if &DATA[..8] != b"FXFONT01" {
        return 0;
    }
    let pages = u32_at(8);
    for i in 0..pages * 256 {
        if u32_at(SLOTS + i * 4) != 0 {
            n += 1;
        }
    }
    n
}
