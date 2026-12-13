//! sort [-r] [-n] [파일]: 줄을 정렬해서 보여 줘요. 파일이 없으면 표준 입력을 읽어요.
//!   -r  거꾸로     -n  숫자 크기로
//!
//! 사용자 프로그램에는 힙이 없어서, 고정 크기 버퍼(16 KiB, 512줄)에 모두 담아 두고 정렬해요.
//! 그보다 많으면 앞부분만 정렬하고 그렇다고 알려 줘요.

#![no_std]
#![no_main]

use ulib::{eprintln, print, LineReader};

ulib::entry!(main);

const TEXT_SIZE: usize = 16 * 1024;
const MAX_LINES: usize = 512;

static mut TEXT: [u8; TEXT_SIZE] = [0; TEXT_SIZE];
/// 줄 하나 = TEXT 안의 (시작, 길이)
static mut LINES: [(u32, u32); MAX_LINES] = [(0, 0); MAX_LINES];

fn main(args: &str) -> i64 {
    let (mut reverse, mut numeric) = (false, false);
    let mut file = None;
    for word in args.split_whitespace() {
        match word {
            "-r" => reverse = true,
            "-n" => numeric = true,
            "-rn" | "-nr" => (reverse, numeric) = (true, true),
            _ => file = Some(word),
        }
    }
    let fd = match file {
        Some(path) => match ulib::open(path, ulib::O_READ) {
            Ok(fd) => fd,
            Err(e) => {
                eprintln!("sort: {}: {}", path, e);
                return 1;
            }
        },
        None => 0,
    };
    // 전역 버퍼를 한 번만 빌려 써요(프로그램 안에 스레드가 없으니 안전해요).
    let text = unsafe { &mut *(&raw mut TEXT) };
    let lines = unsafe { &mut *(&raw mut LINES) };

    let mut reader = LineReader::new(fd);
    let (mut used, mut count, mut dropped) = (0usize, 0usize, 0u64);
    while let Some(line) = reader.next_line() {
        let bytes = line.as_bytes();
        if count == MAX_LINES || used + bytes.len() > TEXT_SIZE {
            dropped += 1;
            continue;
        }
        text[used..used + bytes.len()].copy_from_slice(bytes);
        lines[count] = (used as u32, bytes.len() as u32);
        used += bytes.len();
        count += 1;
    }

    let get = |&(start, len): &(u32, u32)| -> &[u8] { &text[start as usize..(start + len) as usize] };
    let lines = &mut lines[..count];
    lines.sort_unstable_by(|a, b| {
        let order = if numeric { number(get(a)).cmp(&number(get(b))) } else { get(a).cmp(get(b)) };
        if reverse { order.reverse() } else { order }
    });
    for l in lines.iter() {
        print!("{}\n", core::str::from_utf8(get(l)).unwrap_or("?"));
    }
    ulib::flush();
    if dropped > 0 {
        eprintln!("sort: too many lines, {} were left out", dropped);
    }
    0
}

/// 줄 앞의 숫자(없으면 0). -n 정렬에 써요.
fn number(line: &[u8]) -> i64 {
    let s = core::str::from_utf8(line).unwrap_or("").trim_start();
    let end = s.char_indices().find(|&(i, c)| !(c.is_ascii_digit() || (i == 0 && c == '-'))).map_or(s.len(), |(i, _)| i);
    s[..end].parse().unwrap_or(0)
}
