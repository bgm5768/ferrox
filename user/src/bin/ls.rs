//! ls [디렉터리]: 디렉터리 안의 파일과 디렉터리를 보여 줘요. list 시스템 호출을 써요.

#![no_std]
#![no_main]

use ulib::{color, println, DirEntry};

ulib::entry!(main);

fn main(args: &str) -> i64 {
    let path = if args.trim().is_empty() { "." } else { args.trim() };
    let mut entries = [DirEntry::EMPTY; 64];
    let total = match ulib::list(path, &mut entries) {
        Ok(n) => n,
        Err(e) => {
            println!("ls: {}: {}", path, e);
            return 1;
        }
    };
    for e in &entries[..total.min(entries.len())] {
        if e.is_dir != 0 {
            println!("  {}{}/{}", color::BLUE, e.name(), color::RESET);
        } else {
            println!("  {:24} {:>7} bytes", e.name(), e.size);
        }
    }
    if total > entries.len() {
        println!("  ... and {} more", total - entries.len());
    }
    0
}
