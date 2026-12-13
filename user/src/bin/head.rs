//! head [-n 줄수] [파일]: 앞에서부터 몇 줄만 보여 줘요(기본 10줄).
//!
//! 필요한 만큼 읽으면 바로 끝나요. 그러면 파이프의 읽는 쪽이 닫히고,
//! 앞에서 계속 쓰던 프로그램은 "깨진 파이프"(SIGPIPE)로 끝나요. `counter | head -n 3`으로 볼 수 있어요.

#![no_std]
#![no_main]

use ulib::{eprintln, print, LineReader};

ulib::entry!(main);

fn main(args: &str) -> i64 {
    let mut count = 10u64;
    let mut file = None;
    let mut words = args.split_whitespace();
    while let Some(word) = words.next() {
        if word == "-n" {
            match words.next().and_then(ulib::parse_u64) {
                Some(n) => count = n,
                None => {
                    eprintln!("usage: head [-n LINES] [FILE]");
                    return 1;
                }
            }
        } else if let Some(n) = word.strip_prefix('-').and_then(ulib::parse_u64) {
            count = n; // head -3 처럼 써도 돼요.
        } else {
            file = Some(word);
        }
    }
    let fd = match file {
        Some(path) => match ulib::open(path, ulib::O_READ) {
            Ok(fd) => fd,
            Err(e) => {
                eprintln!("head: {}: {}", path, e);
                return 1;
            }
        },
        None => 0,
    };
    let mut reader = LineReader::new(fd);
    let mut shown = 0;
    while shown < count {
        match reader.next_line() {
            Some(line) => print!("{}\n", line),
            None => break,
        }
        shown += 1;
    }
    ulib::flush();
    0
}
