//! wc [-l|-w|-c] [파일]: 줄 수, 단어 수, 바이트 수를 세요. 파일이 없으면 표준 입력을 세요.
//! `cat 파일 | wc`, `ls /bin | wc -l`처럼 써요.

#![no_std]
#![no_main]

use ulib::{eprintln, println};

ulib::entry!(main);

fn main(args: &str) -> i64 {
    let mut only = None;
    let mut file = None;
    for word in args.split_whitespace() {
        match word {
            "-l" | "-w" | "-c" => only = Some(word),
            _ => file = Some(word),
        }
    }
    let fd = match file {
        Some(path) => match ulib::open(path, ulib::O_READ) {
            Ok(fd) => fd,
            Err(e) => {
                eprintln!("wc: {}: {}", path, e);
                return 1;
            }
        },
        None => 0,
    };
    let (mut lines, mut words, mut bytes) = (0u64, 0u64, 0u64);
    let mut in_word = false;
    let mut buf = [0u8; 512];
    loop {
        let n = match ulib::read(fd, &mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                eprintln!("wc: {}", e);
                return 1;
            }
        };
        for &b in &buf[..n] {
            bytes += 1;
            if b == b'\n' {
                lines += 1;
            }
            let space = b == b' ' || b == b'\n' || b == b'\t' || b == b'\r';
            if !space && !in_word {
                words += 1;
            }
            in_word = !space;
        }
    }
    match only {
        Some("-l") => println!("{}", lines),
        Some("-w") => println!("{}", words),
        Some(_) => println!("{}", bytes),
        None => println!("{:7} {:7} {:7}", lines, words, bytes),
    }
    0
}
