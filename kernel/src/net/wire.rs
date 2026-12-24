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

// ---------------------------------------------------------------------------
// (35단계) IPv6 주소(16바이트)
// ---------------------------------------------------------------------------

/// IPv6 주소 16바이트. 화면에는 2바이트씩 16진수 8칸(fe80::5054:ff:fe12:3456)으로 써요.
pub type Ip6 = [u8; 16];

/// (35단계) TCP·UDP 안에서 쓰는 주소. IPv4도 IPv6 모양으로 담아요: ::ffff:a.b.c.d("IPv4 매핑 주소").
/// 그래서 TCP·UDP는 주소가 하나의 모양이고, 보낼 때만 v4인지 v6인지 보고 다른 길로 내보내요.
pub type Addr = Ip6;

pub const V6_ANY: Ip6 = [0; 16];
pub const V6_LOOPBACK: Ip6 = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
/// 같은 링크의 모든 노드 ff02::1, 모든 라우터 ff02::2
pub const V6_ALL_NODES: Ip6 = [0xff, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
pub const V6_ALL_ROUTERS: Ip6 = [0xff, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2];

/// IPv4를 ::ffff:a.b.c.d로
pub const fn mapped(v4: Ipv4) -> Addr {
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, v4[0], v4[1], v4[2], v4[3]]
}

/// ::ffff:a.b.c.d면 a.b.c.d
pub fn v4_of(a: &Addr) -> Option<Ipv4> {
    if a[..10] == [0; 10] && a[10] == 0xff && a[11] == 0xff {
        Some([a[12], a[13], a[14], a[15]])
    } else {
        None
    }
}

pub fn is_v4(a: &Addr) -> bool {
    v4_of(a).is_some()
}

pub fn ip6_at(data: &[u8], at: usize) -> Ip6 {
    let mut ip = [0; 16];
    ip.copy_from_slice(&data[at..at + 16]);
    ip
}

/// 루프백 주소인가요? (127.x 또는 ::1)
pub fn is_loopback(a: &Addr) -> bool {
    match v4_of(a) {
        Some(v4) => v4[0] == 127,
        None => *a == V6_LOOPBACK,
    }
}

pub fn is_unspecified(a: &Addr) -> bool {
    *a == V6_ANY || *a == mapped(ZERO_IP)
}

/// (42단계) bound에 묶은 소켓이 dst로 온 것을 받나요? 주소 없이 묶었으면(0.0.0.0, ::) 다 받아요.
pub fn bound_to(bound: &Addr, dst: &Addr) -> bool {
    is_unspecified(bound) || bound == dst
}

pub fn is_multicast6(a: &Ip6) -> bool {
    a[0] == 0xff
}

pub fn is_link_local6(a: &Ip6) -> bool {
    a[0] == 0xfe && a[1] & 0xc0 == 0x80
}

/// (35단계) 가짜 헤더 합: 두 주소가 다 IPv4 매핑이면 IPv4 가짜 헤더, 아니면 IPv6 가짜 헤더
/// (출발지 16 | 도착지 16 | 길이 4바이트 | 0 0 0 다음 헤더).
pub fn pseudo_sum(src: &Addr, dst: &Addr, protocol: u8, length: usize) -> u32 {
    if let (Some(s), Some(d)) = (v4_of(src), v4_of(dst)) {
        return pseudo_header_sum(s, d, protocol, length);
    }
    let mut sum = 0u32;
    for pair in src.chunks_exact(2).chain(dst.chunks_exact(2)) {
        sum += u16::from_be_bytes([pair[0], pair[1]]) as u32;
    }
    sum += (length as u32) >> 16;
    sum += (length as u32) & 0xffff;
    sum += protocol as u32;
    sum
}

/// 화면에 찍기(RFC 5952): 가장 긴 0 칸들을 ::로 줄이고, IPv4 매핑은 ::ffff:1.2.3.4
pub struct Ip6Fmt(pub Ip6);

impl fmt::Display for Ip6Fmt {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let a = &self.0;
        if let Some(v4) = v4_of(a) {
            return write!(f, "::ffff:{}", IpFmt(v4));
        }
        let w: [u16; 8] = core::array::from_fn(|i| u16::from_be_bytes([a[2 * i], a[2 * i + 1]]));
        // 가장 긴 0 칸 묶음(2칸 이상)
        let (mut best, mut best_len, mut i) = (8usize, 0usize, 0usize);
        while i < 8 {
            if w[i] == 0 {
                let start = i;
                while i < 8 && w[i] == 0 {
                    i += 1;
                }
                if i - start > best_len && i - start >= 2 {
                    best = start;
                    best_len = i - start;
                }
            } else {
                i += 1;
            }
        }
        let mut i = 0;
        while i < 8 {
            if i == best {
                f.write_str("::")?;
                i += best_len;
                continue;
            }
            if i > 0 && i != best + best_len {
                f.write_str(":")?;
            }
            write!(f, "{:x}", w[i])?;
            i += 1;
        }
        Ok(())
    }
}

/// TCP·UDP 주소 찍기: IPv4 매핑이면 1.2.3.4, 아니면 [IPv6]
pub struct AddrFmt(pub Addr);

impl fmt::Display for AddrFmt {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match v4_of(&self.0) {
            Some(v4) => write!(f, "{}", IpFmt(v4)),
            None => write!(f, "[{}]", Ip6Fmt(self.0)),
        }
    }
}

/// 글자 → IPv6 주소. "::1", "fe80::1", "::ffff:1.2.3.4"
pub fn parse_ip6(s: &str) -> Option<Ip6> {
    let (head, tail) = match s.find("::") {
        Some(i) => (&s[..i], Some(&s[i + 2..])),
        None => (s, None),
    };
    fn groups(part: &str, out: &mut Vec<u16>, allow_v4: bool) -> Option<()> {
        if part.is_empty() {
            return Some(());
        }
        let pieces: Vec<&str> = part.split(':').collect();
        for (k, p) in pieces.iter().enumerate() {
            if allow_v4 && k == pieces.len() - 1 && p.contains('.') {
                let mut v = [0u8; 4];
                let mut n = 0;
                for q in p.split('.') {
                    if n == 4 {
                        return None;
                    }
                    v[n] = q.parse().ok()?;
                    n += 1;
                }
                if n != 4 {
                    return None;
                }
                out.push(u16::from_be_bytes([v[0], v[1]]));
                out.push(u16::from_be_bytes([v[2], v[3]]));
            } else {
                if p.is_empty() || p.len() > 4 {
                    return None;
                }
                out.push(u16::from_str_radix(p, 16).ok()?);
            }
        }
        Some(())
    }
    let mut a = Vec::new();
    let mut b = Vec::new();
    groups(head, &mut a, tail.is_none())?;
    if let Some(t) = tail {
        groups(t, &mut b, true)?;
        if a.len() + b.len() > 7 {
            return None;
        }
        while a.len() + b.len() < 8 {
            a.push(0);
        }
    }
    a.extend(b);
    if a.len() != 8 {
        return None;
    }
    let mut ip = [0u8; 16];
    for (i, w) in a.iter().enumerate() {
        ip[2 * i..2 * i + 2].copy_from_slice(&w.to_be_bytes());
    }
    Some(ip)
}
