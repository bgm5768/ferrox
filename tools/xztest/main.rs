//! (42단계) kernel/xz/src/xz.rs를 호스트에서 시험하는 작은 프로그램. tools/test_xz.py가 컴파일하고 불러요.
//!     xztest IN.xz OUT     풀어서 OUT에 써요. 실패하면 "ERR 이유"를 찍고 끝 코드 1
//!     xztest --bench IN.xz 여러 번 풀어 MB/s를 찍어요
extern crate alloc;

#[path = "../../kernel/xz/src/xz.rs"]
#[allow(dead_code)]
mod xz;

use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args[1] == "--bench" {
        let data = std::fs::read(&args[2]).unwrap();
        let size = xz::uncompressed_size(&data).unwrap();
        let mut out = vec![0u8; size];
        let t = Instant::now();
        let n = 3;
        for _ in 0..n {
            xz::decompress(&data, &mut out).unwrap();
        }
        let s = t.elapsed().as_secs_f64() / n as f64;
        println!("{} bytes in {:.3} s = {:.1} MB/s", size, s, size as f64 / s / 1e6);
        return;
    }
    let data = std::fs::read(&args[1]).unwrap();
    let r = xz::uncompressed_size(&data).and_then(|size| {
        let mut out = vec![0u8; size];
        xz::decompress(&data, &mut out).map(|_| out)
    });
    match r {
        Ok(out) => std::fs::write(&args[2], out).unwrap(),
        Err(e) => {
            println!("ERR {}", e);
            std::process::exit(1);
        }
    }
}
