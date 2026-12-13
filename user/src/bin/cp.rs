//! cp 원본 사본: 파일 하나를 복사해요. 5단계에서 늘어난 프로그램이에요.
//!
//! 램디스크와 디스크를 오가며 복사할 수 있어요. 예를 들어 `cp /bin/hello /disk/hello`로
//! 프로그램을 디스크에 저장해 두면, 재부팅한 뒤 `/disk/hello`로 디스크에서 실행할 수 있어요.
//! open, read, write만 쓰니 이 프로그램은 파일이 어디(램, 디스크)에 있는지 몰라요. 그건 커널의 일이에요.

#![no_std]
#![no_main]

use ulib::println;

ulib::entry!(main);

fn main(args: &str) -> i64 {
    let mut words = args.split_whitespace();
    let (Some(from), Some(to), None) = (words.next(), words.next(), words.next()) else {
        println!("usage: cp FROM TO");
        return 1;
    };
    let src = match ulib::open(from, ulib::O_READ) {
        Ok(fd) => fd,
        Err(e) => {
            println!("cp: {}: {}", from, e);
            return 1;
        }
    };
    let dst = match ulib::open(to, ulib::O_WRITE | ulib::O_CREATE | ulib::O_TRUNCATE) {
        Ok(fd) => fd,
        Err(e) => {
            println!("cp: {}: {}", to, e);
            let _ = ulib::close(src);
            return 1;
        }
    };
    // 4 KiB씩 읽어서 그대로 써요. 사용자 스택이 64 KiB라 이 정도 버퍼는 괜찮아요.
    let mut buf = [0u8; 4096];
    let mut total = 0usize;
    let status = loop {
        let n = match ulib::read(src, &mut buf) {
            Ok(0) => break 0,
            Ok(n) => n,
            Err(e) => {
                println!("cp: {}: {}", from, e);
                break 1;
            }
        };
        match ulib::write(dst, &buf[..n]) {
            Ok(written) if written == n => {}
            // 일부만 써졌으면 디스크가 꽉 찬 거예요.
            Ok(_) => {
                println!("cp: {}: {}", to, ulib::Error(28));
                break 1;
            }
            Err(e) => {
                println!("cp: {}: {}", to, e);
                break 1;
            }
        }
        total += n;
    };
    let _ = ulib::close(src);
    let _ = ulib::close(dst);
    if status == 0 {
        println!("copied {} bytes", total);
    }
    status
}
