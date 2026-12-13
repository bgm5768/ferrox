//! guess: 수 맞히기 놀이. 1부터 100 사이의 수를 7번 안에 맞혀요. (9단계 패키지 "games")
//! 맞히면 banner 패키지의 /disk/bin/banner로 크게 축하해요. 그래서 games 패키지는 banner에 의존해요.
//!
//!   guess          시작 (수를 치고 Enter, q는 그만)
//!   guess -s N     (시험용) 정답을 N으로 정해서 시작

#![no_std]
#![no_main]

use ulib::{color, print, println, LineReader};

ulib::entry!(main);

const TRIES: u32 = 7;

fn main(args: &str) -> i64 {
    let (flag, rest) = ulib::split_first_word(args);
    let secret = if flag == "-s" {
        ulib::parse_u64(rest).unwrap_or(42)
    } else {
        // 켜진 뒤 지난 시간으로 섞어서 1~100
        (ulib::uptime_ms().wrapping_mul(2654435761) >> 5) % 100 + 1
    };
    println!("I picked a number from 1 to 100. You have {} tries.", TRIES);
    let mut reader = LineReader::new(0);
    for round in 1..=TRIES {
        print!("try {}: ", round);
        ulib::flush();
        let Some(line) = reader.next_line() else { return 1 };
        let line = line.trim();
        if line == "q" {
            println!("it was {}. bye!", secret);
            return 0;
        }
        let Some(n) = ulib::parse_u64(line) else {
            println!("that is not a number");
            continue;
        };
        if n == secret {
            match ulib::spawn("/disk/bin/banner", "YOU WIN!") {
                Ok(pid) => {
                    let _ = ulib::wait(pid);
                }
                Err(_) => println!("YOU WIN! (install the banner package for a bigger cheer)"),
            }
            println!("{}{} in {} tries{}", color::GREEN, secret, round, color::RESET);
            return 0;
        }
        println!("{}", if n < secret { "higher" } else { "lower" });
    }
    println!("out of tries. it was {}.", secret);
    0
}
