//! cat [파일...]: 파일 내용을 그대로 표준 출력으로 보내요.
//! open으로 파일을 열고, read로 조금씩 읽어서 write(1)로 보내요.
//!
//! (8단계) 파일 이름이 없으면 표준 입력(0번)을 읽어요. 그래서 파이프 가운데에 둘 수 있어요:
//! `ls /bin | cat | wc`. 키보드에서 읽을 때는 Ctrl+D(빈 줄에서)가 "끝"이에요.

#![no_std]
#![no_main]

use ulib::eprintln;

ulib::entry!(main);

fn main(args: &str) -> i64 {
    if args.trim().is_empty() {
        return copy(0, "(stdin)");
    }
    let mut status = 0;
    for path in args.split_whitespace() {
        let fd = match ulib::open(path, ulib::O_READ) {
            Ok(fd) => fd,
            Err(e) => {
                eprintln!("cat: {}: {}", path, e);
                status = 1;
                continue;
            }
        };
        status |= copy(fd, path);
        let _ = ulib::close(fd);
    }
    status
}

/// fd에서 끝(0)이 나올 때까지 읽어서 1번으로 써요.
fn copy(fd: u64, name: &str) -> i64 {
    let mut buf = [0u8; 512];
    loop {
        match ulib::read(fd, &mut buf) {
            Ok(0) => return 0,
            Ok(n) => {
                if ulib::write(1, &buf[..n]).is_err() {
                    return 1;
                }
            }
            Err(e) => {
                eprintln!("cat: {}: {}", name, e);
                return 1;
            }
        }
    }
}
