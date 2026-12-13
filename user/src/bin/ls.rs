//! ls [디렉터리]: 디렉터리 안의 파일과 디렉터리를 보여 줘요. list 시스템 호출을 써요.
//!
//! (8단계) 표준 출력이 화면이 아니면(파이프나 파일로 가면) 한 줄에 이름 하나만 찍어요.
//! 그래야 `ls /bin | grep e`나 `ls | wc -l`처럼 다른 프로그램이 읽기 좋아요.
//! 진짜 유닉스의 ls도 똑같이 해요.

#![no_std]
#![no_main]

use ulib::{color, eprintln, println, DirEntry};

ulib::entry!(main);

fn main(args: &str) -> i64 {
    let path = if args.trim().is_empty() { "." } else { args.trim() };
    let mut entries = [DirEntry::EMPTY; 64];
    let total = match ulib::list(path, &mut entries) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("ls: {}: {}", path, e);
            return 1;
        }
    };
    let pretty = ulib::stdout_is_terminal();
    for e in &entries[..total.min(entries.len())] {
        if !pretty {
            ulib::print!("{}\n", e.name());
        } else if e.is_dir != 0 {
            println!("  {}{}/{}", color::BLUE, e.name(), color::RESET);
        } else {
            println!("  {:24} {:>7} bytes", e.name(), e.size);
        }
    }
    if total > entries.len() && pretty {
        println!("  ... and {} more", total - entries.len());
    }
    ulib::flush();
    0
}
