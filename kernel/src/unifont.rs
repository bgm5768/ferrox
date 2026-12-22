//! (37단계) 한글, 한자, 가나, 그림 글자 같은 글자 모양: GNU Unifont 15.1.01.
//!
//! 출처: Ubuntu unifont 패키지(1:15.1.01)의 unifont.hex(평면 0)와 unifont_all.hex(U+1F000~1FAFF).
//! Unifont는 GPLv2+(글꼴 끼워 넣기 예외)와 SIL OFL 1.1 두 가지로 배포돼요. 여기서는 OFL 1.1로 써요.
//! 전문은 이 폴더의 UNIFONT-LICENSE.txt에 있어요.
//!
//! tools/mkfont.py가 글꼴 파일을 만들어요(모양은 그 파일 맨 위 설명). 글자 하나는 가로 8픽셀(좁은 글자)이나
//! 16픽셀(넓은 글자), 세로 16픽셀이에요. ASCII와 상자 선처럼 예전 글꼴(font.rs, Spleen)에 있는 글자는
//! 그대로 Spleen으로 그리고, 나머지만 여기서 꺼내요.
//!
//! (42단계) 커널에는 작은 글꼴(unifont-ko.bin, 약 0.5 MB)만 넣어요: 라틴·그리스·키릴, 문장 부호와 기호,
//! 상자 선, 한글 전부, 전각 글자. 전체 글꼴(c/fonts/unifont.bin, 약 2 MB)은 전체판 램디스크의
//! /usr/share/consolefonts/unifont.bin에 있고, 부팅 때 load_from_initrd()가 찾으면 그걸로 바꿔요.
//! 핵심판에는 그 파일이 없어서 한자·가나·그림 글자는 U+FFFD로 그려요.

use core::sync::atomic::{AtomicPtr, Ordering};

static SMALL: &[u8] = include_bytes!("unifont-ko.bin");

/// 지금 쓰는 글꼴. null이면 SMALL. 한 번 바꾸면 그대로예요(바꾸기 전에 읽던 CPU는 옛 글꼴을 끝까지 읽어도 괜찮아요:
/// 두 글꼴 모두 'static이에요).
static ACTIVE: AtomicPtr<&'static [u8]> = AtomicPtr::new(core::ptr::null_mut());

/// 전체 글꼴이 있는 램디스크 경로
pub const FULL_PATH: &str = "/usr/share/consolefonts/unifont.bin";

#[inline(always)]
fn data() -> &'static [u8] {
    let p = ACTIVE.load(Ordering::Acquire);
    if p.is_null() {
        SMALL
    } else {
        // 안전: p는 use_full_font가 Box::leak으로 만든 것이고 다시 풀지 않아요.
        unsafe { *p }
    }
}

/// 글꼴 파일 모양이 맞는지: 머리, 쪽 번호표, 자리표가 파일 안에 다 들어 있어야 해요.
fn valid(d: &[u8]) -> bool {
    if d.len() < SLOTS || &d[..8] != b"FXFONT01" {
        return false;
    }
    let pages = u32::from_le_bytes([d[8], d[9], d[10], d[11]]) as usize;
    if pages > PAGES || d.len() < SLOTS + pages * 256 * 4 {
        return false;
    }
    (0..PAGES).all(|i| {
        let p = u16::from_le_bytes([d[PAGE_TABLE + i * 2], d[PAGE_TABLE + i * 2 + 1]]) as usize;
        p == 0xffff || p < pages
    })
}

/// (42단계) 이 글꼴로 바꿔요. 모양이 틀리면 false이고 그대로 작은 글꼴을 써요.
/// 글자 하나를 꺼낼 때 범위를 넘으면 None이라(get), 모양 자리가 틀려도 커널이 멈추지는 않아요.
pub fn use_full_font(font: &'static [u8]) -> bool {
    if !valid(font) {
        return false;
    }
    let cell: &'static mut &'static [u8] = alloc::boxed::Box::leak(alloc::boxed::Box::new(font));
    let old = ACTIVE.swap(cell, Ordering::AcqRel);
    // 예전 칸은 다른 CPU가 아직 읽고 있을 수 있어서 풀지 않아요(부팅 때 한 번이라 새는 건 16바이트예요).
    let _ = old;
    true
}

/// (42단계) 램디스크에 전체 글꼴(FULL_PATH)이 있으면 그걸로 바꿔요. 바꾸면 글자 수를 돌려줘요.
/// fs::init 뒤, 사용자 프로그램이 돌기 전에 한 번 불러요. initrd 파일 그대로면(고친 적 없으면) 복사하지 않아요.
pub fn load_from_initrd() -> Option<usize> {
    let font = {
        let guard = crate::fs::FS.lock();
        let fs = guard.as_ref()?;
        let mut ino = crate::fs::ROOT;
        for part in FULL_PATH.split('/').filter(|p| !p.is_empty()) {
            ino = fs.lookup(ino, part).ok()?;
        }
        fs.static_data(ino)?
    };
    if use_full_font(font) {
        Some(count())
    } else {
        None
    }
}

const PAGES: usize = 0x200;
const PAGE_TABLE: usize = 12;
const SLOTS: usize = PAGE_TABLE + PAGES * 2;

fn u16_at(d: &[u8], at: usize) -> usize {
    u16::from_le_bytes([d[at], d[at + 1]]) as usize
}

fn u32_at(d: &[u8], at: usize) -> usize {
    u32::from_le_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]]) as usize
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
    let d = data();
    let c = c as usize;
    if &d[..8] != b"FXFONT01" || c >> 8 >= PAGES {
        return None;
    }
    let page = u16_at(d, PAGE_TABLE + (c >> 8) * 2);
    if page == 0xffff {
        return None;
    }
    let slot = u32_at(d, SLOTS + (page * 256 + (c & 0xff)) * 4);
    if slot == 0 {
        return None;
    }
    let count = u32_at(d, 8);
    let base = SLOTS + count * 256 * 4;
    let wide = slot & 1 != 0;
    let at = base + (slot >> 1);
    let len = if wide { 32 } else { 16 };
    d.get(at..at + len).map(|bits| Glyph { bits, wide })
}

/// 들어 있는 글자 수(/proc/console 설명과 부팅 메시지용)
pub fn count() -> usize {
    let d = data();
    let mut n = 0;
    if &d[..8] != b"FXFONT01" {
        return 0;
    }
    let pages = u32_at(d, 8);
    for i in 0..pages * 256 {
        if u32_at(d, SLOTS + i * 4) != 0 {
            n += 1;
        }
    }
    n
}
