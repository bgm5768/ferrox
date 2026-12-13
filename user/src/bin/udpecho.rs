//! udpecho: UDP 에코 서버. 받은 데이터그램을 보낸 곳으로 그대로 돌려보내요.
//!
//! 쓰는 법: udpecho [PORT]   (기본 7번, 옛날부터 "echo" 서비스의 포트예요)
//! QEMU를 hostfwd=udp::5555-:7 로 띄우면, 바깥 컴퓨터에서 localhost:5555로 보낸 UDP가
//! 이 프로그램에 도착해요. Ctrl+C로 끝내요.

#![no_std]
#![no_main]

use ulib::{color, println, UdpSocket};

ulib::entry!(main);

fn main(args: &str) -> i64 {
    let port = if args.is_empty() { 7 } else { args.parse::<u16>().unwrap_or(0) };
    if port == 0 {
        println!("usage: udpecho [PORT]");
        return 2;
    }
    let socket = match UdpSocket::bind(port) {
        Ok(s) => s,
        Err(e) => {
            println!("udpecho: port {}: {}", port, e);
            return 1;
        }
    };
    println!("udp echo server on port {} (Ctrl+C to stop)", port);
    let mut buf = [0u8; 1472];
    let mut count = 0u64;
    loop {
        let (n, from, from_port) = match socket.recv_from(&mut buf, 0) {
            Ok(r) => r,
            Err(e) => {
                println!("udpecho: {}", e);
                return 1;
            }
        };
        count += 1;
        let text = core::str::from_utf8(&buf[..n]).unwrap_or("(not text)");
        println!("{}#{} {}:{}{} {} bytes: {}", color::CYAN, count, from, from_port, color::RESET, n, text.trim_end());
        if let Err(e) = socket.send_to(&buf[..n], from, from_port) {
            println!("udpecho: reply failed: {}", e);
        }
    }
}
