//! motd: "오늘의 인사(message of the day)". 커다란 제목, 켜진 시간, 오늘의 한마디를 보여 줘요. (9단계 패키지 "motd")
//!
//! 혼자서 다 하지 않고 다른 패키지의 프로그램을 불러요.
//!   - 제목은 banner 패키지의 /disk/bin/banner
//!   - 한마디는 fortune 패키지의 /disk/bin/fortune (그건 또 sayings 패키지의 글을 읽어요)
//! 그래서 motd 패키지는 banner와 fortune에 의존해요. pkg install motd 한 번이면 네 패키지가 같이 깔려요.
//!
//!   motd            제목은 "MY OS"
//!   motd TEXT       제목을 TEXT로

#![no_std]
#![no_main]

use ulib::{color, println};

ulib::entry!(main);

/// 프로그램 하나를 실행하고 끝날 때까지 기다려요. 실패하면 이유를 알려 줘요.
fn run(path: &str, args: &str, package: &str) -> bool {
    match ulib::spawn(path, args) {
        Ok(pid) => {
            let _ = ulib::wait(pid);
            true
        }
        Err(e) => {
            println!("motd: {}: {} (is the '{}' package installed?)", path, e, package);
            false
        }
    }
}

fn main(args: &str) -> i64 {
    let title = if args.trim().is_empty() { "MY OS" } else { args.trim() };
    let ok1 = run("/disk/bin/banner", title, "banner");
    let up = ulib::uptime_ms() / 1000;
    println!("{}up {} min {} s. today's saying:{}", color::GRAY, up / 60, up % 60, color::RESET);
    let ok2 = run("/disk/bin/fortune", "", "fortune");
    if ok1 && ok2 { 0 } else { 1 }
}
