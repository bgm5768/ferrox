//! seq [시작] 끝: 숫자를 한 줄에 하나씩 찍어요. `seq 100 | wc -l`, `seq 20 | sort -rn | head -n 3`처럼
//! 파이프 연습용 재료를 만들 때 좋아요.

#![no_std]
#![no_main]

use ulib::{eprintln, print};

ulib::entry!(main);

fn main(args: &str) -> i64 {
    let mut words = args.split_whitespace().map(ulib::parse_u64);
    let (first, last) = match (words.next(), words.next()) {
        (Some(Some(end)), None) => (1, end),
        (Some(Some(start)), Some(Some(end))) => (start, end),
        _ => {
            eprintln!("usage: seq [FIRST] LAST");
            return 1;
        }
    };
    for n in first..=last {
        print!("{}\n", n);
    }
    ulib::flush();
    0
}
