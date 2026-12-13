//! udpsend: UDP 데이터그램 하나를 보내고, 2초 동안 답이 오면 보여 줘요.
//!
//! 쓰는 법: udpsend IP PORT TEXT
//! 예: 다른 쪽에서 udpecho를 돌리고 있으면 보낸 글자가 그대로 돌아와요.

#![no_std]
#![no_main]

use ulib::{color, println, Error, Ipv4, UdpSocket};

ulib::entry!(main);

fn main(args: &str) -> i64 {
    let (ip, rest) = ulib::split_first_word(args);
    let (port, text) = ulib::split_first_word(rest);
    let (Some(ip), Some(port)) = (Ipv4::parse(ip), port.parse::<u16>().ok()) else {
        println!("usage: udpsend IP PORT TEXT");
        return 2;
    };
    let socket = match UdpSocket::bind(0) {
        Ok(s) => s,
        Err(e) => {
            println!("udpsend: {}", e);
            return 1;
        }
    };
    if let Err(e) = socket.send_to(text.as_bytes(), ip, port) {
        println!("udpsend: {}", e);
        return 1;
    }
    println!("sent {} bytes to {}:{}", text.len(), ip, port);
    let mut buf = [0u8; 1472];
    match socket.recv_from(&mut buf, 2000) {
        Ok((n, from, from_port)) => {
            let reply = core::str::from_utf8(&buf[..n]).unwrap_or("(not text)");
            println!("{}reply from {}:{}{} ({} bytes): {}", color::GREEN, from, from_port, color::RESET, n, reply);
            0
        }
        Err(Error::TIMED_OUT) => {
            println!("{}(no reply within 2 s){}", color::GRAY, color::RESET);
            0
        }
        Err(e) => {
            println!("udpsend: {}", e);
            1
        }
    }
}
