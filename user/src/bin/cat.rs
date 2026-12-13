//! cat 파일...: 파일 내용을 화면에 그대로 보여 줘요.
//! open으로 파일을 열고, read로 조금씩 읽어서 write(1)로 화면에 보내요.

#![no_std]
#![no_main]

use ulib::println;

ulib::entry!(main);

fn main(args: &str) -> i64 {
    if args.trim().is_empty() {
        println!("usage: cat FILE...");
        return 1;
    }
    let mut status = 0;
    for path in args.split_whitespace() {
        let fd = match ulib::open(path, ulib::O_READ) {
            Ok(fd) => fd,
            Err(e) => {
                println!("cat: {}: {}", path, e);
                status = 1;
                continue;
            }
        };
        let mut buf = [0u8; 512];
        loop {
            match ulib::read(fd, &mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let _ = ulib::write(1, &buf[..n]);
                }
                Err(e) => {
                    println!("cat: {}: {}", path, e);
                    status = 1;
                    break;
                }
            }
        }
        let _ = ulib::close(fd);
    }
    status
}
