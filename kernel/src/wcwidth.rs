//! (37단계) 글자 하나가 화면에서 몇 칸을 차지하는지: musl 1.2.4의 wcwidth와 똑같이 셈해요.
//!
//! bash(readline), coreutils, busybox 같은 프로그램은 musl의 wcwidth로 글자 폭을 재서 커서를 옮겨요.
//! 콘솔이 다른 표를 쓰면 한 글자만 어긋나도 줄 편집 화면이 깨지니, musl의 표(wcwidth_table.rs)를 그대로 써요.
//!   0   글자 위에 얹는 표시(결합 문자), 폭 없는 글자
//!   1   보통 글자
//!   2   한글, 한자, 가나 같은 넓은 글자와 그림 글자
//!   -1  제어 문자, 글자가 아닌 번호

#[path = "wcwidth_table.rs"]
mod table;

pub fn wcwidth(wc: u32) -> i32 {
    if wc < 0xff {
        return if (wc + 1) & 0x7f >= 0x21 { 1 } else if wc != 0 { -1 } else { 0 };
    }
    if (wc & 0xfffe_ffff) < 0xfffe {
        let hi = (wc >> 8) as usize;
        let lo = ((wc & 255) >> 3) as usize;
        let bit = wc & 7;
        if (table::NONSPACING[table::NONSPACING[hi] as usize * 32 + lo] >> bit) & 1 != 0 {
            return 0;
        }
        if (table::WIDE[table::WIDE[hi] as usize * 32 + lo] >> bit) & 1 != 0 {
            return 2;
        }
        return 1;
    }
    if wc & 0xfffe == 0xfffe {
        return -1;
    }
    if wc.wrapping_sub(0x20000) < 0x20000 {
        return 2;
    }
    if wc == 0xe0001 || wc.wrapping_sub(0xe0020) < 0x5f || wc.wrapping_sub(0xe0100) < 0xef {
        return 0;
    }
    1
}
