//! 패킷을 바이트로 읽고 쓰는 도구들, 그리고 인터넷 체크섬.
//!
//! 네트워크의 숫자는 모두 "빅 엔디언(network byte order)"이에요. 큰 자리 바이트가 먼저 와요.
//! x86 CPU는 반대(리틀 엔디언)라서, 2바이트나 4바이트 숫자를 읽고 쓸 때 꼭 순서를 바꿔야 해요.
//! 예: 포트 80(0x0050)은 선 위에서 [0x00, 0x50] 순서예요.

use alloc::vec::Vec;
use core::fmt;

pub type Mac = [u8; 6];
pub type Ipv4 = [u8; 4];

pub const BROADCAST_MAC: Mac = [0xff; 6];
pub const BROADCAST_IP: Ipv4 = [255, 255, 255, 255];
pub const ZERO_IP: Ipv4 = [0, 0, 0, 0];

/// 빅 엔디언 2바이트 읽기. 범위를 벗어나면 0 (그 전에 길이를 확인하고 부르세요).
pub fn be16(data: &[u8], at: usize) -> u16 {
    match data.get(at..at + 2) {
        Some(b) => u16::from_be_bytes([b[0], b[1]]),
        None => 0,
    }
}

pub fn be32(data: &[u8], at: usize) -> u32 {
    match data.get(at..at + 4) {
        Some(b) => u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
        None => 0,
    }
}

pub fn ip_at(data: &[u8], at: usize) -> Ipv4 {
    let mut ip = [0; 4];
    ip.copy_from_slice(&data[at..at + 4]);
    ip
}

pub fn mac_at(data: &[u8], at: usize) -> Mac {
    let mut mac = [0; 6];
    mac.copy_from_slice(&data[at..at + 6]);
    mac
}

/// Vec 끝에 빅 엔디언으로 덧붙이기
pub fn push16(buf: &mut Vec<u8>, value: u16) {
    buf.extend_from_slice(&value.to_be_bytes());
}

pub fn push32(buf: &mut Vec<u8>, value: u32) {
    buf.extend_from_slice(&value.to_be_bytes());
}

/// 이미 만든 버퍼의 at 위치에 2바이트를 써요(체크섬 칸 채우기 등).
pub fn put16(buf: &mut [u8], at: usize, value: u16) {
    buf[at..at + 2].copy_from_slice(&value.to_be_bytes());
}

pub fn ip_to_u32(ip: Ipv4) -> u32 {
    u32::from_be_bytes(ip)
}

pub fn u32_to_ip(value: u32) -> Ipv4 {
    value.to_be_bytes()
}

/// 인터넷 체크섬(RFC 1071). IP, ICMP, UDP, TCP가 모두 같은 방법을 써요.
///
/// 데이터를 2바이트씩 끊어 모두 더하는데, 16비트를 넘어 올라간 자리(올림)는 다시 아래에 더해요
/// ("1의 보수 덧셈"). 마지막에 비트를 모두 뒤집은 값이 체크섬이에요.
/// 받는 쪽은 체크섬 칸까지 포함해서 똑같이 더해 보면 0이 나와야 해요(뒤집기 전 0xFFFF).
///
/// `initial`은 미리 더해 둔 값이에요. UDP와 TCP는 "가짜 헤더"(출발지/도착지 IP 등)를 먼저 더해요.
pub fn checksum(data: &[u8], initial: u32) -> u16 {
    let mut sum = initial;
    let mut chunks = data.chunks_exact(2);
    for pair in &mut chunks {
        sum += u16::from_be_bytes([pair[0], pair[1]]) as u32;
    }
    if let [last] = chunks.remainder() {
        sum += (*last as u32) << 8; // 홀수 길이면 마지막 바이트 뒤에 0이 있다고 쳐요.
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// UDP와 TCP 체크섬에 먼저 더하는 "가짜 헤더(pseudo header)":
/// 출발지 IP, 도착지 IP, 0, 프로토콜 번호, 길이. 이걸 넣으면 패킷이 엉뚱한 주소로 배달됐을 때도 들켜요.
pub fn pseudo_header_sum(src: Ipv4, dst: Ipv4, protocol: u8, length: usize) -> u32 {
    let mut sum = 0u32;
    sum += u16::from_be_bytes([src[0], src[1]]) as u32;
    sum += u16::from_be_bytes([src[2], src[3]]) as u32;
    sum += u16::from_be_bytes([dst[0], dst[1]]) as u32;
    sum += u16::from_be_bytes([dst[2], dst[3]]) as u32;
    sum += protocol as u32;
    sum += length as u32;
    sum
}

/// 화면에 찍기: 10.0.2.15
pub struct IpFmt(pub Ipv4);

impl fmt::Display for IpFmt {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let [a, b, c, d] = self.0;
        write!(f, "{}.{}.{}.{}", a, b, c, d)
    }
}

/// 화면에 찍기: 52:54:00:12:34:56
pub struct MacFmt(pub Mac);

impl fmt::Display for MacFmt {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let m = self.0;
        write!(f, "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", m[0], m[1], m[2], m[3], m[4], m[5])
    }
}
