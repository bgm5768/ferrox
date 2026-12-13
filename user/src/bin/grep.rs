//! grep [-v] [-c] [-i] 글자 [파일]: 글자가 들어 있는 줄만 골라서 보여 줘요.
//! 파일이 없으면 표준 입력을 읽어요. 그래서 `ls /bin | grep e`처럼 파이프 끝에 붙여 써요.
//!
//!   -v  글자가 없는 줄만
//!   -c  줄 대신 맞은 줄 수만
//!   -i  대소문자 무시
//!
//! 정규식은 없어요. 그냥 "이 글자 조각이 들어 있나"만 봐요.
//! 종료 코드는 유닉스와 같아요: 맞은 줄이 있으면 0, 없으면 1, 오류면 2.

#![no_std]
#![no_main]

use ulib::{eprintln, print, println, LineReader};

ulib::entry!(main);

fn main(args: &str) -> i64 {
    let (mut invert, mut count, mut ignore_case) = (false, false, false);
    let mut pattern = None;
    let mut file = None;
    for word in args.split_whitespace() {
        match word {
            "-v" => invert = true,
            "-c" => count = true,
            "-i" => ignore_case = true,
            _ if pattern.is_none() => pattern = Some(word),
            _ => file = Some(word),
        }
    }
    let Some(pattern) = pattern else {
        eprintln!("usage: grep [-v] [-c] [-i] TEXT [FILE]");
        return 2;
    };
    let fd = match file {
        Some(path) => match ulib::open(path, ulib::O_READ) {
            Ok(fd) => fd,
            Err(e) => {
                eprintln!("grep: {}: {}", path, e);
                return 2;
            }
        },
        None => 0,
    };
    let mut reader = LineReader::new(fd);
    let mut matched = 0u64;
    while let Some(line) = reader.next_line() {
        if contains(line, pattern, ignore_case) != invert {
            matched += 1;
            if !count {
                print!("{}\n", line);
            }
        }
    }
    if count {
        println!("{}", matched);
    }
    ulib::flush();
    if matched > 0 { 0 } else { 1 }
}

/// line 안에 pattern이 들어 있나요?
fn contains(line: &str, pattern: &str, ignore_case: bool) -> bool {
    if !ignore_case {
        return line.contains(pattern);
    }
    let (l, p) = (line.as_bytes(), pattern.as_bytes());
    if p.len() > l.len() {
        return false;
    }
    (0..=l.len() - p.len()).any(|i| l[i..i + p.len()].eq_ignore_ascii_case(p))
}
