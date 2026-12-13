//! fortune: 한마디 모음에서 아무거나 하나 골라 보여 줘요. (9단계 패키지 "fortune"의 프로그램)
//!
//! 한마디들은 이 프로그램 안에 없어요. 다른 패키지 "sayings"가 /disk/share/sayings/ 에 깔아 둔
//! 글 파일들을 읽어요. 그래서 fortune 패키지는 sayings 패키지에 "의존"해요. pkg install fortune을 하면
//! pkg가 sayings를 먼저 받아서 깔아 줘요.
//!
//! 글 파일 모양: 한마디들 사이를 "%" 한 줄로 나눠요(옛 유닉스 fortune과 같은 모양).
//!
//!   fortune         아무거나 하나
//!   fortune -c      한마디가 모두 몇 개인지
//!   fortune N       N번째 한마디 (1부터)

#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use ulib::{color, println};

ulib::entry!(main);

const DIR: &str = "/disk/share/sayings";

fn main(args: &str) -> i64 {
    let names = match ulib::files::list_names(DIR) {
        Ok(n) => n,
        Err(e) => {
            println!("fortune: {}: {}", DIR, e);
            println!("fortune: the sayings are missing. install them: pkg install sayings");
            return 1;
        }
    };
    let mut sayings: Vec<String> = Vec::new();
    for name in names.iter().filter(|n| n.ends_with(".txt")) {
        let Ok(bytes) = ulib::files::read_file(&alloc::format!("{}/{}", DIR, name)) else { continue };
        let text = String::from_utf8_lossy(&bytes);
        for part in text.split("\n%\n") {
            let part = part.trim_matches(|c| c == '\n' || c == '%');
            if !part.trim().is_empty() {
                sayings.push(String::from(part));
            }
        }
    }
    if sayings.is_empty() {
        println!("fortune: no sayings found in {}", DIR);
        return 1;
    }
    let args = args.trim();
    if args == "-c" {
        println!("{}", sayings.len());
        return 0;
    }
    let pick = match ulib::parse_u64(args) {
        Some(n) if n >= 1 && (n as usize) <= sayings.len() => n as usize - 1,
        Some(_) => {
            println!("fortune: there are only {} sayings", sayings.len());
            return 2;
        }
        // 무작위 대신 시계: 켜진 뒤 지난 밀리초에 섞기를 조금 더해요.
        None => (ulib::uptime_ms().wrapping_mul(2654435761) >> 7) as usize % sayings.len(),
    };
    println!("{}{}{}", color::YELLOW, sayings[pick], color::RESET);
    0
}
