//! http: 아주 작은 HTTP/1.0 클라이언트. 우리 TCP로 연결해서 GET 요청을 보내고 답을 찍어요.
//!
//! 쓰는 법: http IP PORT [PATH]   예: http 10.0.2.2 8000 /
//! 이름(도메인)은 받지 않아요. 주소가 필요하면 nslookup으로 먼저 찾아요.
//! 응답이 길면 앞의 3 KiB만 찍고 나머지는 바이트 수만 세요.

#![no_std]
#![no_main]

use core::fmt::Write;
use ulib::{color, print, println, Ipv4, StrBuf, TcpStream};

ulib::entry!(main);

const SHOW: usize = 3 * 1024;

fn main(args: &str) -> i64 {
    let (ip, rest) = ulib::split_first_word(args);
    let (port, path) = ulib::split_first_word(rest);
    let (Some(ip), Some(port)) = (Ipv4::parse(ip), port.parse::<u16>().ok()) else {
        println!("usage: http IP PORT [PATH]   e.g. http 10.0.2.2 8000 /");
        return 2;
    };
    let path = if path.is_empty() { "/" } else { path };
    print!("connecting to {}:{} ... ", ip, port);
    ulib::flush();
    let stream = match TcpStream::connect(ip, port, 5000) {
        Ok(s) => s,
        Err(e) => {
            println!("{}{}{}", color::RED, e, color::RESET);
            return 1;
        }
    };
    println!("{}connected{}", color::GREEN, color::RESET);
    let mut request = StrBuf::<256>::new();
    let _ = write!(request, "GET {} HTTP/1.0\r\nHost: {}:{}\r\nUser-Agent: my_os-http/0.6\r\nConnection: close\r\n\r\n", path, ip, port);
    if let Err(e) = stream.write_all(request.as_str().as_bytes()) {
        println!("http: send failed: {}", e);
        return 1;
    }
    let mut buf = [0u8; 1024];
    let mut total = 0usize;
    loop {
        let n = match stream.read(&mut buf) {
            Ok(0) => break, // 서버가 다 보내고 연결을 닫았어요.
            Ok(n) => n,
            Err(e) => {
                println!("\n{}http: {}{}", color::RED, e, color::RESET);
                return 1;
            }
        };
        if total < SHOW {
            let show = n.min(SHOW - total);
            // 글자가 아닌 바이트는 .으로 찍어요(\r은 빼요).
            for &b in &buf[..show] {
                match b {
                    b'\n' | b'\t' | 0x20..=0x7e => print!("{}", b as char),
                    b'\r' => {}
                    _ => print!("."),
                }
            }
        }
        total += n;
    }
    ulib::flush();
    println!();
    if total > SHOW {
        println!("{}... ({} more bytes not shown){}", color::GRAY, total - SHOW, color::RESET);
    }
    println!("{}({} bytes received, connection closed by the server){}", color::GRAY, total, color::RESET);
    0
}
