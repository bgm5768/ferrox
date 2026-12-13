//! ping: ICMP 에코 요청을 보내고 답을 기다려요. 리눅스의 ping과 비슷하게 찍어요.
//!
//! 쓰는 법: ping IP [COUNT]   (COUNT 기본 4, 0이면 Ctrl+C까지 계속)
//! 실제 일(패킷 만들기, ARP, 답 맞추기, 시간 재기)은 모두 커널의 net/icmp.rs가 해요.
//! 이 프로그램은 시스템 호출 ping을 1초마다 부르고 결과를 모아 보여 줄 뿐이에요.

#![no_std]
#![no_main]

use ulib::{color, println, Error, Ipv4};

ulib::entry!(main);

fn main(args: &str) -> i64 {
    let (target, rest) = ulib::split_first_word(args);
    let Some(ip) = Ipv4::parse(target) else {
        println!("usage: ping IP [COUNT]   e.g. ping 10.0.2.2   (names are not resolved, use nslookup)");
        return 2;
    };
    let count = if rest.is_empty() { 4 } else { ulib::parse_u64(rest).unwrap_or(4) };
    println!("PING {} 56 data bytes", ip);
    let (mut sent, mut received) = (0u64, 0u64);
    let (mut min, mut max, mut total) = (u64::MAX, 0u64, 0u64);
    let mut seq: u16 = 1;
    loop {
        let started = ulib::uptime_ms();
        sent += 1;
        match ulib::ping(ip, seq, 1000) {
            Ok(r) => {
                received += 1;
                min = min.min(r.rtt_us);
                max = max.max(r.rtt_us);
                total += r.rtt_us;
                println!(
                    "{} bytes from {}: icmp_seq={} ttl={} time={}.{:03} ms",
                    r.bytes + 8,
                    ip,
                    seq,
                    r.ttl,
                    r.rtt_us / 1000,
                    r.rtt_us % 1000
                );
            }
            Err(Error::TIMED_OUT) => println!("{}request timeout for icmp_seq={}{}", color::YELLOW, seq, color::RESET),
            Err(e) => println!("{}icmp_seq={}: {}{}", color::RED, seq, e, color::RESET),
        }
        if count != 0 && sent >= count {
            break;
        }
        seq = seq.wrapping_add(1);
        // 1초에 하나씩 보내요(답이 빨리 왔으면 남은 시간만큼 자요).
        let spent = ulib::uptime_ms() - started;
        if spent < 1000 {
            ulib::sleep_ms(1000 - spent);
        }
    }
    let loss = (sent - received) * 100 / sent;
    println!("--- {} ping statistics ---", ip);
    println!("{} packets transmitted, {} received, {}% packet loss", sent, received, loss);
    if received > 0 {
        let avg = total / received;
        println!(
            "rtt min/avg/max = {}.{:03}/{}.{:03}/{}.{:03} ms",
            min / 1000,
            min % 1000,
            avg / 1000,
            avg % 1000,
            max / 1000,
            max % 1000
        );
    }
    if received > 0 { 0 } else { 1 }
}
