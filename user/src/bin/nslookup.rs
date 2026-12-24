//! nslookup: DNS로 이름을 IPv4 주소로 바꿔요(A 레코드만).
//!
//! 쓰는 법: nslookup NAME [SERVER [PORT]]
//! SERVER를 안 주면 DHCP가 알려 준 DNS 서버(QEMU에서는 10.0.2.3)에 물어요.
//! 10.0.2.3은 QEMU가 바깥 컴퓨터의 DNS로 넘겨 주니, 바깥 인터넷에 닿는다는 점을 기억하세요.
//!
//! DNS 질문 모양(UDP 53번 포트)
//!   헤더 12바이트: id, 플래그(재귀 요청 0x0100), 질문 수 1, 답 수 0, 0, 0
//!   질문: 이름을 점으로 나눠 "길이+글자"로 늘어놓고 0으로 끝내요. 3www7example3com0
//!         그 뒤에 종류 A(1), 클래스 IN(1)
//! 답은 같은 모양의 헤더 + 질문 되풀이 + 답 레코드들이에요. 답 레코드의 이름은 보통
//! "앞의 어디를 보세요"(압축 포인터, 위 두 비트가 11)로 짧게 와요.

#![no_std]
#![no_main]

use ulib::{color, println, Ipv4, UdpSocket};

ulib::entry!(main);

fn main(args: &str) -> i64 {
    let (name, rest) = ulib::split_first_word(args);
    let (server, port) = ulib::split_first_word(rest);
    if name.is_empty() || name.len() > 200 {
        println!("usage: nslookup NAME [SERVER [PORT]]");
        return 2;
    }
    let server = if server.is_empty() {
        let mut info = ulib::net_info();
        // (44단계 점검) 부팅 직후라 DHCP가 아직 답을 기다리는 중이면(상태 1, 2) DNS 서버를 알게 될 때까지 기다려요.
        // DHCP는 길어야 16초쯤이면 포기해요.
        for _ in 0..170 {
            if !matches!(&info, Ok(i) if i.dns == 0 && matches!(i.dhcp_state, 1 | 2)) {
                break;
            }
            ulib::sleep_ms(100);
            info = ulib::net_info();
        }
        match info {
            Ok(info) if info.dns != 0 => Ipv4::from_u32(info.dns),
            _ => {
                println!("nslookup: no DNS server known. give one: nslookup NAME SERVER");
                return 1;
            }
        }
    } else {
        match Ipv4::parse(server) {
            Some(ip) => ip,
            None => {
                println!("nslookup: bad server address");
                return 2;
            }
        }
    };
    let port = if port.is_empty() { 53 } else { port.parse::<u16>().unwrap_or(53) };

    // --- 질문 만들기 ---
    let mut q = [0u8; 512];
    let id = (ulib::uptime_ms() as u16) ^ 0x5a5a;
    q[0..2].copy_from_slice(&id.to_be_bytes());
    q[2..4].copy_from_slice(&0x0100u16.to_be_bytes()); // 재귀로 찾아 주세요
    q[4..6].copy_from_slice(&1u16.to_be_bytes()); // 질문 1개
    let mut at = 12;
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            println!("nslookup: bad name");
            return 2;
        }
        q[at] = label.len() as u8;
        q[at + 1..at + 1 + label.len()].copy_from_slice(label.as_bytes());
        at += 1 + label.len();
    }
    q[at] = 0;
    q[at + 1..at + 5].copy_from_slice(&[0, 1, 0, 1]); // 종류 A, 클래스 IN
    at += 5;

    let socket = match UdpSocket::bind(0) {
        Ok(s) => s,
        Err(e) => {
            println!("nslookup: {}", e);
            return 1;
        }
    };
    println!("server {}:{}", server, port);
    let mut reply = [0u8; 512];
    let mut n = 0;
    // 답이 없으면 두 번 더 물어봐요(UDP는 잃어버릴 수 있어요).
    for _ in 0..3 {
        if let Err(e) = socket.send_to(&q[..at], server, port) {
            println!("nslookup: {}", e);
            return 1;
        }
        match socket.recv_from(&mut reply, 2000) {
            Ok((len, _, _)) if len >= 12 && reply[0..2] == id.to_be_bytes() => {
                n = len;
                break;
            }
            Ok(_) => {}
            Err(ulib::Error::TIMED_OUT) => {}
            Err(e) => {
                println!("nslookup: {}", e);
                return 1;
            }
        }
    }
    if n == 0 {
        println!("{}nslookup: no answer from {}{}", color::RED, server, color::RESET);
        return 1;
    }
    let r = &reply[..n];
    let rcode = r[3] & 0x0f;
    if rcode == 3 {
        println!("{}: no such name (NXDOMAIN)", name);
        return 1;
    } else if rcode != 0 {
        println!("{}: server error (rcode {})", name, rcode);
        return 1;
    }
    let questions = u16::from_be_bytes([r[4], r[5]]);
    let answers = u16::from_be_bytes([r[6], r[7]]);
    // 질문 부분을 건너뛰어요.
    let mut at = 12;
    for _ in 0..questions {
        let Some(next) = skip_name(r, at) else { return bad() };
        at = next + 4;
    }
    let mut found = 0;
    for _ in 0..answers {
        let Some(next) = skip_name(r, at) else { return bad() };
        if next + 10 > n {
            return bad();
        }
        let kind = u16::from_be_bytes([r[next], r[next + 1]]);
        let ttl = u32::from_be_bytes([r[next + 4], r[next + 5], r[next + 6], r[next + 7]]);
        let len = u16::from_be_bytes([r[next + 8], r[next + 9]]) as usize;
        let data = next + 10;
        if data + len > n {
            return bad();
        }
        if kind == 1 && len == 4 {
            let ip = Ipv4([r[data], r[data + 1], r[data + 2], r[data + 3]]);
            println!("{}{}{} has address {}{}{}  (ttl {} s)", color::WHITE, name, color::RESET, color::GREEN, ip, color::RESET, ttl);
            found += 1;
        } else if kind == 5 {
            println!("{} is an alias (CNAME)", name);
        }
        at = data + len;
    }
    if found == 0 {
        println!("{}: no IPv4 address in the answer", name);
        return 1;
    }
    0
}

/// 이름 하나를 건너뛰고 그다음 위치를 돌려줘요. 압축 포인터(2바이트)를 만나면 거기서 끝나요.
fn skip_name(r: &[u8], mut at: usize) -> Option<usize> {
    loop {
        let len = *r.get(at)? as usize;
        if len == 0 {
            return Some(at + 1);
        }
        if len & 0xc0 == 0xc0 {
            return Some(at + 2);
        }
        at += 1 + len;
    }
}

fn bad() -> i64 {
    println!("nslookup: the answer was malformed");
    1
}
