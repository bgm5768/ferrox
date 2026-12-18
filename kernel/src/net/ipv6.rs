//! (35단계) IPv6: 16바이트 주소, 40바이트 헤더, 그리고 ARP 대신 "이웃 찾기"(NDP, ICMPv6 안에 있어요).
//!
//! IPv6 헤더(40바이트)
//!   0~3   버전 6 + 트래픽 클래스 + 흐름 표시      4~5 뒤에 오는 바이트 수(헤더 빼고)
//!   6     다음 헤더(TCP 6, UDP 17, ICMPv6 58)     7   홉 제한(IPv4의 TTL)
//!   8~23  출발지 주소                              24~39 도착지 주소
//! IPv4와 달리 헤더 체크섬이 없고, 길에서 조각내지 않아요(우리도 조각을 만들지도 맞추지도 않아요).
//!
//! 주소는 이렇게 얻어요.
//!   - 링크 로컬 fe80::(MAC으로 만든 64비트): 카드가 있으면 바로 생겨요. 같은 링크 안에서만 써요.
//!   - 전역 주소(SLAAC): 라우터에게 "라우터 계세요?"(RS)라고 물으면 라우터 알림(RA)이 와요. 그 안의
//!     접두사(예: QEMU는 fec0::/64)에 MAC으로 만든 64비트를 붙여 내 주소로 써요. RA를 보낸 라우터가
//!     기본 게이트웨이, RA의 RDNSS 옵션이 DNS 서버예요.
//!   - 명령줄 `ipv6=주소/길이[,게이트웨이]`로 고정할 수도 있어요(RA가 없는 Firecracker 같은 곳).
//!   - ::1(루프백)은 늘 있어요.
//! MAC 주소는 ARP 대신 ICMPv6 이웃 요청(NS)을 "요청 노드 멀티캐스트" ff02::1:ffXX:XXXX로 보내 알아내요.
//! 중복 주소 확인(DAD)과 MLD(멀티캐스트 가입 알리기)는 하지 않아요.

use super::wire::{self, be16, ip6_at, Ip6, Ip6Fmt, Mac, V6_ALL_NODES, V6_ALL_ROUTERS, V6_ANY, V6_LOOPBACK};
use super::{now_ticks, ETH_IPV6, PROTO_ICMPV6, PROTO_TCP, PROTO_UDP};
use crate::lock::IrqLock;
use crate::syscall::SysError;
use alloc::vec::Vec;

pub const ICMP6_UNREACH: u8 = 1;
pub const ICMP6_ECHO_REQUEST: u8 = 128;
pub const ICMP6_ECHO_REPLY: u8 = 129;
const ND_RS: u8 = 133;
const ND_RA: u8 = 134;
const ND_NS: u8 = 135;
const ND_NA: u8 = 136;

const MAX_NEIGH: usize = 32;
/// 이웃 짝을 믿는 시간 10분, 묻고 1초마다 다시, 세 번까지
const NEIGH_LIFETIME: u64 = 10 * 60 * 100;
const RETRY_TICKS: u64 = 100;
const MAX_TRIES: u8 = 3;
const MAX_QUEUED: usize = 8;
/// RS는 1초 간격으로 세 번
const RS_TRIES: u8 = 3;

struct Neigh {
    ip: Ip6,
    mac: Mac,
    updated: u64,
}

struct Waiting {
    ip: Ip6,
    tries: u8,
    next_try: u64,
    /// 이더넷 헤더 자리(14바이트)까지 든 프레임
    frames: Vec<Vec<u8>>,
}

/// 내 IPv6 주소 하나(전역)
#[derive(Clone, Copy)]
pub struct Global {
    pub addr: Ip6,
    pub prefix_len: u8,
    /// 이 시각(틱)이 지나면 버려요. u64::MAX면 끝없이.
    pub until: u64,
    /// RA로 얻었나요(아니면 명령줄·ip 명령으로 고정)
    pub slaac: bool,
}

pub struct Nd {
    pub card: bool,
    pub mac: Mac,
    /// 링크 로컬 주소(카드가 있을 때만)
    pub ll: Ip6,
    pub global: Option<Global>,
    /// 기본 게이트웨이(라우터의 링크 로컬 주소)와 그 RA의 유효 시각
    pub router: Option<Ip6>,
    router_until: u64,
    pub dns: Option<Ip6>,
    neigh: Vec<Neigh>,
    waiting: Vec<Waiting>,
    rs_tries: u8,
    rs_next: u64,
    // 센 숫자들
    pub packets_in: u64,
    pub packets_out: u64,
    pub ra_in: u64,
    pub ns_sent: u64,
    pub na_sent: u64,
    pub echo_replied: u64,
}

impl Nd {
    const fn new() -> Nd {
        Nd {
            card: false,
            mac: [0; 6],
            ll: V6_ANY,
            global: None,
            router: None,
            router_until: 0,
            dns: None,
            neigh: Vec::new(),
            waiting: Vec::new(),
            rs_tries: 0,
            rs_next: u64::MAX,
            packets_in: 0,
            packets_out: 0,
            ra_in: 0,
            ns_sent: 0,
            na_sent: 0,
            echo_replied: 0,
        }
    }

    fn lookup(&self, ip: &Ip6) -> Option<Mac> {
        let now = now_ticks();
        self.neigh.iter().find(|n| n.ip == *ip && now - n.updated < NEIGH_LIFETIME).map(|n| n.mac)
    }

    fn learn(&mut self, ip: Ip6, mac: Mac) -> Vec<Vec<u8>> {
        let now = now_ticks();
        if let Some(n) = self.neigh.iter_mut().find(|n| n.ip == ip) {
            n.mac = mac;
            n.updated = now;
        } else {
            if self.neigh.len() >= MAX_NEIGH {
                let oldest = (0..self.neigh.len()).min_by_key(|&i| self.neigh[i].updated).unwrap();
                self.neigh.remove(oldest);
            }
            self.neigh.push(Neigh { ip, mac, updated: now });
        }
        match self.waiting.iter().position(|w| w.ip == ip) {
            Some(i) => self.waiting.remove(i).frames,
            None => Vec::new(),
        }
    }

    fn global_addr(&self) -> Option<Ip6> {
        self.global.filter(|g| now_ticks() < g.until).map(|g| g.addr)
    }

    pub fn is_mine(&self, a: &Ip6) -> bool {
        *a == V6_LOOPBACK || (self.card && *a == self.ll) || self.global_addr() == Some(*a)
    }

    /// 같은 링크(접두사 안)에 있나요? 있으면 직접, 없으면 라우터로 보내요.
    fn on_link(&self, a: &Ip6) -> bool {
        if wire::is_link_local6(a) {
            return true;
        }
        match self.global {
            Some(g) => prefix_eq(a, &g.addr, g.prefix_len),
            None => false,
        }
    }
}

pub static ND_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("ndp", crate::lock::rank::NDP);
pub static ND: IrqLock<Nd> = IrqLock::named(&ND_CLASS, Nd::new());

fn prefix_eq(a: &Ip6, b: &Ip6, len: u8) -> bool {
    let len = len.min(128) as usize;
    let (bytes, bits) = (len / 8, len % 8);
    if a[..bytes] != b[..bytes] {
        return false;
    }
    bits == 0 || (a[bytes] ^ b[bytes]) >> (8 - bits) == 0
}

/// MAC으로 만든 64비트 인터페이스 번호(수정된 EUI-64): 52:54:00:12:34:56 -> 5054:00ff:fe12:3456
fn eui64(mac: &Mac) -> [u8; 8] {
    [mac[0] ^ 2, mac[1], mac[2], 0xff, 0xfe, mac[3], mac[4], mac[5]]
}

fn with_iid(prefix: &Ip6, mac: &Mac) -> Ip6 {
    let mut a = *prefix;
    a[8..].copy_from_slice(&eui64(mac));
    a
}

/// 요청 노드 멀티캐스트 주소 ff02::1:ffXX:XXXX (주소의 마지막 3바이트)
fn solicited_node(a: &Ip6) -> Ip6 {
    let mut m = [0xff, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0xff, 0, 0, 0];
    m[13..].copy_from_slice(&a[13..]);
    m
}

/// IPv6 멀티캐스트의 MAC: 33:33 + 주소의 마지막 4바이트
fn multicast_mac(a: &Ip6) -> Mac {
    [0x33, 0x33, a[12], a[13], a[14], a[15]]
}

/// 카드의 MAC으로 링크 로컬 주소를 정하고, 명령줄 ipv6=가 있으면 그 주소를 써요. 아니면 RS를 준비해요.
pub fn init(card: Option<Mac>) {
    let fixed = card.and_then(|_| cmdline_ipv6(crate::pvh::cmdline()));
    let mut nd = ND.lock();
    if let Some(mac) = card {
        nd.card = true;
        nd.mac = mac;
        let mut ll = [0u8; 16];
        ll[0] = 0xfe;
        ll[1] = 0x80;
        nd.ll = with_iid(&ll, &mac);
        if let Some((addr, plen, gw)) = fixed {
            nd.global = Some(Global { addr, prefix_len: plen, until: u64::MAX, slaac: false });
            if gw != V6_ANY {
                nd.router = Some(gw);
                nd.router_until = u64::MAX;
            }
            crate::serial_println!("[net6] 명령줄 ipv6=: 고정 주소 {}/{}", Ip6Fmt(addr), plen);
        } else {
            nd.rs_tries = 0;
            nd.rs_next = 0;
        }
        crate::serial_println!("[net6] 링크 로컬 주소 {}", Ip6Fmt(nd.ll));
    }
}

/// `ipv6=주소/길이[,게이트웨이]`
fn cmdline_ipv6(cmdline: &str) -> Option<(Ip6, u8, Ip6)> {
    let spec = cmdline.split_ascii_whitespace().find_map(|w| w.strip_prefix("ipv6="))?;
    let (addr_part, gw) = match spec.split_once(',') {
        Some((a, g)) => (a, wire::parse_ip6(g)?),
        None => (spec, V6_ANY),
    };
    let (a, plen) = match addr_part.split_once('/') {
        Some((a, p)) => (a, p.parse::<u8>().ok()?.min(128)),
        None => (addr_part, 64),
    };
    let addr = wire::parse_ip6(a)?;
    if wire::is_multicast6(&addr) || addr == V6_ANY || addr == V6_LOOPBACK {
        return None;
    }
    Some((addr, plen, gw))
}

/// 이 곳으로 보낼 때 쓸 내 주소
pub fn source_for(dst: &Ip6) -> Ip6 {
    let nd = ND.lock();
    if *dst == V6_LOOPBACK || !nd.card {
        return V6_LOOPBACK;
    }
    if nd.is_mine(dst) {
        return *dst;
    }
    if wire::is_link_local6(dst) || (wire::is_multicast6(dst) && dst[1] & 0x0f <= 2) {
        return nd.ll;
    }
    nd.global_addr().unwrap_or(nd.ll)
}

pub fn is_mine(a: &Ip6) -> bool {
    ND.lock().is_mine(a)
}

/// IPv6 패킷으로 보내요(홉 제한 64).
pub fn out(src: &Ip6, dst: &Ip6, next: u8, payload: &[u8]) -> Result<(), SysError> {
    out_hop(src, dst, next, 64, payload)
}

fn out_hop(src: &Ip6, dst: &Ip6, next: u8, hop: u8, payload: &[u8]) -> Result<(), SysError> {
    if 40 + payload.len() > super::MTU {
        return Err(SysError::MsgSize);
    }
    let mut frame = Vec::with_capacity(14 + 40 + payload.len());
    frame.extend_from_slice(&[0; 14]);
    frame.extend_from_slice(&[0x60, 0, 0, 0]);
    wire::push16(&mut frame, payload.len() as u16);
    frame.push(next);
    frame.push(hop);
    frame.extend_from_slice(src);
    frame.extend_from_slice(dst);
    frame.extend_from_slice(payload);
    route(dst, frame)
}

/// 다 만든 IPv6 프레임을 어디로 보낼지: 나 자신이면 루프백, 멀티캐스트면 33:33:..., 아니면 이웃 찾기로 MAC을 알아내요.
fn route(dst: &Ip6, mut frame: Vec<u8>) -> Result<(), SysError> {
    let next_hop = {
        let mut nd = ND.lock();
        if nd.is_mine(dst) {
            nd.packets_out += 1;
            drop(nd);
            frame[12..14].copy_from_slice(&ETH_IPV6.to_be_bytes());
            super::LOOPBACK.lock().push(frame);
            super::kick();
            return Ok(());
        }
        if !nd.card || !super::present() {
            return Err(SysError::NetUnreachable);
        }
        nd.packets_out += 1;
        if wire::is_multicast6(dst) {
            drop(nd);
            super::send_ready_frame(multicast_mac(dst), ETH_IPV6, &mut frame);
            return Ok(());
        }
        let hop = if nd.on_link(dst) {
            *dst
        } else {
            match nd.router {
                Some(r) if now_ticks() < nd.router_until => r,
                _ => return Err(SysError::NetUnreachable),
            }
        };
        if let Some(mac) = nd.lookup(&hop) {
            drop(nd);
            super::send_ready_frame(mac, ETH_IPV6, &mut frame);
            return Ok(());
        }
        let now = now_ticks();
        if let Some(w) = nd.waiting.iter_mut().find(|w| w.ip == hop) {
            if w.frames.len() < MAX_QUEUED {
                w.frames.push(frame);
            }
            return Ok(());
        }
        nd.waiting.push(Waiting { ip: hop, tries: 1, next_try: now + RETRY_TICKS, frames: alloc::vec![frame] });
        hop
    };
    send_ns(&next_hop);
    Ok(())
}

/// ICMPv6 메시지의 체크섬을 채워 보내요(체크섬 칸은 2~3).
fn send_icmp6(src: &Ip6, dst: &Ip6, hop: u8, mut msg: Vec<u8>) -> Result<(), SysError> {
    msg[2] = 0;
    msg[3] = 0;
    let sum = wire::checksum(&msg, wire::pseudo_sum(src, dst, PROTO_ICMPV6, msg.len()));
    wire::put16(&mut msg, 2, sum);
    out_hop(src, dst, PROTO_ICMPV6, hop, &msg)
}

/// 이웃 요청(NS): "target 가진 분, MAC 알려 주세요"
fn send_ns(target: &Ip6) {
    let (src, mac) = {
        let mut nd = ND.lock();
        nd.ns_sent += 1;
        (nd.ll, nd.mac)
    };
    let mut m = alloc::vec![ND_NS, 0, 0, 0, 0, 0, 0, 0];
    m.extend_from_slice(target);
    m.extend_from_slice(&[1, 1]);
    m.extend_from_slice(&mac);
    let _ = send_icmp6(&src, &solicited_node(target), 255, m);
}

/// 이웃 알림(NA): "target은 저예요, MAC은 이거예요"
fn send_na(to: &Ip6, target: &Ip6, solicited: bool) {
    let mac = {
        let mut nd = ND.lock();
        nd.na_sent += 1;
        nd.mac
    };
    let flags = if solicited { 0x60 } else { 0x20 }; // S(요청에 대한 답) + O(덮어쓰기)
    let mut m = alloc::vec![ND_NA, 0, 0, 0, flags, 0, 0, 0];
    m.extend_from_slice(target);
    m.extend_from_slice(&[2, 1]);
    m.extend_from_slice(&mac);
    let dst = if *to == V6_ANY { V6_ALL_NODES } else { *to };
    let _ = send_icmp6(target, &dst, 255, m);
}

/// 라우터 요청(RS)
fn send_rs() {
    let (src, mac) = {
        let nd = ND.lock();
        (nd.ll, nd.mac)
    };
    let mut m = alloc::vec![ND_RS, 0, 0, 0, 0, 0, 0, 0];
    m.extend_from_slice(&[1, 1]);
    m.extend_from_slice(&mac);
    let _ = send_icmp6(&src, &V6_ALL_ROUTERS, 255, m);
}

/// 타이머 일: RS 다시 보내기, 이웃 요청 다시 보내기·포기하기. net 태스크가 틱마다 불러요.
pub fn poll(now: u64) {
    let mut ask = Vec::new();
    let mut rs = false;
    {
        let mut nd = ND.lock();
        if !nd.card {
            return;
        }
        if now >= nd.rs_next && super::present() {
            if nd.rs_tries < RS_TRIES && nd.global.is_none() {
                nd.rs_tries += 1;
                nd.rs_next = now + RETRY_TICKS;
                rs = true;
            } else {
                nd.rs_next = u64::MAX;
            }
        }
        if !nd.waiting.is_empty() {
            let mut gave_up = Vec::new();
            for w in nd.waiting.iter_mut() {
                if now >= w.next_try {
                    if w.tries >= MAX_TRIES {
                        gave_up.push(w.ip);
                    } else {
                        w.tries += 1;
                        w.next_try = now + RETRY_TICKS;
                        ask.push(w.ip);
                    }
                }
            }
            if !gave_up.is_empty() {
                nd.waiting.retain(|w| !gave_up.contains(&w.ip));
                for ip in gave_up {
                    crate::serial_println_limited!("[net6] {} 에서 이웃 알림이 없어요. 기다리던 패킷을 버려요.", Ip6Fmt(ip));
                }
            }
        }
    }
    if rs {
        send_rs();
    }
    for ip in ask {
        send_ns(&ip);
    }
}

/// 받은 IPv6 패킷(카드에서, 또는 루프백)
pub fn receive(from_wire: bool, data: &[u8]) {
    if data.len() < 40 || data[0] >> 4 != 6 {
        super::dropped();
        return;
    }
    let plen = be16(data, 4) as usize;
    if 40 + plen > data.len() {
        super::dropped();
        return;
    }
    let packet = &data[..40 + plen];
    let mut next = data[6];
    let hop = data[7];
    let src = ip6_at(data, 8);
    let dst = ip6_at(data, 24);
    let for_me = {
        let mut nd = ND.lock();
        let mine = (from_wire && dst != V6_LOOPBACK && src != V6_LOOPBACK && nd.is_mine(&dst))
            || (!from_wire && nd.is_mine(&dst))
            || dst == V6_ALL_NODES
            || (nd.card && dst == solicited_node(&nd.ll))
            || nd.global_addr().is_some_and(|g| dst == solicited_node(&g));
        if mine {
            nd.packets_in += 1;
        }
        mine
    };
    if !for_me {
        super::dropped();
        return;
    }
    // 확장 헤더 건너뛰기: 홉별 옵션(0), 도착지 옵션(60), 라우팅(43, 남은 곳이 0일 때). 조각(44)은 버려요.
    let mut at = 40;
    loop {
        match next {
            0 | 60 | 43 => {
                if at + 8 > packet.len() {
                    super::dropped();
                    return;
                }
                if next == 43 && packet[at + 3] != 0 {
                    super::dropped();
                    return;
                }
                next = packet[at];
                at += (packet[at + 1] as usize + 1) * 8;
                if at > packet.len() {
                    super::dropped();
                    return;
                }
            }
            _ => break,
        }
    }
    let payload = &packet[at..];
    match next {
        PROTO_TCP => super::tcp::receive(src, dst, payload),
        PROTO_UDP => {
            super::locked(|s| super::udp::receive(s, src, dst, packet, payload));
        }
        PROTO_ICMPV6 => icmp6_receive(src, dst, hop, payload),
        _ => super::dropped(),
    }
}

/// 옵션들(8바이트 단위 길이)에서 종류 kind의 값을 찾아요.
fn nd_option(mut opts: &[u8], kind: u8) -> Option<&[u8]> {
    while opts.len() >= 8 {
        let len = opts[1] as usize * 8;
        if len == 0 || len > opts.len() {
            return None;
        }
        if opts[0] == kind {
            return Some(&opts[..len]);
        }
        opts = &opts[len..];
    }
    None
}

fn icmp6_receive(src: Ip6, dst: Ip6, hop: u8, msg: &[u8]) {
    super::STATS.icmp_in.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    if msg.len() < 8 || wire::checksum(msg, wire::pseudo_sum(&src, &dst, PROTO_ICMPV6, msg.len())) != 0 {
        super::dropped();
        return;
    }
    // 이웃 찾기 메시지는 홉 제한이 255여야 해요(다른 링크에서 온 가짜를 막아요).
    match msg[0] {
        ND_NS if hop == 255 && msg.len() >= 24 => {
            let target = ip6_at(msg, 8);
            let (mine, flush) = {
                let mut nd = ND.lock();
                let mine = nd.card && nd.is_mine(&target) && target != V6_LOOPBACK;
                let mut flush = Vec::new();
                if src != V6_ANY {
                    if let Some(o) = nd_option(&msg[24..], 1) {
                        if o.len() >= 8 {
                            flush = nd.learn(src, [o[2], o[3], o[4], o[5], o[6], o[7]]);
                        }
                    }
                }
                (mine, flush)
            };
            send_flushed(flush);
            if mine {
                send_na(&src, &target, src != V6_ANY);
            }
        }
        ND_NA if hop == 255 && msg.len() >= 24 => {
            let target = ip6_at(msg, 8);
            if let Some(o) = nd_option(&msg[24..], 2) {
                if o.len() >= 8 {
                    let flush = ND.lock().learn(target, [o[2], o[3], o[4], o[5], o[6], o[7]]);
                    send_flushed(flush);
                }
            }
        }
        ND_RA if hop == 255 && msg.len() >= 16 && wire::is_link_local6(&src) => ra_receive(&src, msg),
        _ => {}
    }
    super::locked(|s| super::icmp::raw6_deliver(s, &src, hop, msg));
    if msg[0] == ICMP6_ECHO_REQUEST {
        let mut reply = msg.to_vec();
        reply[0] = ICMP6_ECHO_REPLY;
        let from = if wire::is_multicast6(&dst) { source_for(&src) } else { dst };
        ND.lock().echo_replied += 1;
        let _ = send_icmp6(&from, &src, 64, reply);
    }
}

fn send_flushed(frames: Vec<Vec<u8>>) {
    if frames.is_empty() {
        return;
    }
    // 방금 배운 MAC으로 기다리던 프레임들을 보내요(목적지는 프레임마다 같은 다음 홉이에요).
    for mut f in frames {
        let dst = ip6_at(&f, 14 + 24);
        let mac = {
            let nd = ND.lock();
            let hop = if nd.on_link(&dst) { dst } else { nd.router.unwrap_or(dst) };
            nd.lookup(&hop)
        };
        if let Some(mac) = mac {
            super::send_ready_frame(mac, ETH_IPV6, &mut f);
        }
    }
    super::kick();
}

/// 라우터 알림(RA): 접두사로 전역 주소를 만들고(SLAAC), 보낸 라우터를 게이트웨이로, RDNSS를 DNS로.
fn ra_receive(src: &Ip6, msg: &[u8]) {
    let router_life = be16(msg, 6) as u64;
    let opts = &msg[16..];
    let now = now_ticks();
    let mut nd = ND.lock();
    nd.ra_in += 1;
    nd.rs_next = u64::MAX;
    if let Some(o) = nd_option(opts, 1) {
        if o.len() >= 8 {
            let _ = nd.learn(*src, [o[2], o[3], o[4], o[5], o[6], o[7]]);
        }
    }
    if router_life > 0 {
        nd.router = Some(*src);
        nd.router_until = now + router_life * 100;
    } else if nd.router == Some(*src) {
        nd.router = None;
    }
    // 접두사 정보(3): 길이 64이고 A(자동 설정) 표시가 있으면 SLAAC
    let mut rest = opts;
    while let Some(o) = nd_option(rest, 3) {
        if o.len() >= 32 {
            let plen = o[2];
            let auto = o[3] & 0x40 != 0;
            let valid = u32::from_be_bytes([o[4], o[5], o[6], o[7]]) as u64;
            let prefix = ip6_at(o, 16);
            let fixed = nd.global.is_some_and(|g| !g.slaac);
            if auto && plen == 64 && !wire::is_link_local6(&prefix) && !fixed {
                let addr = with_iid(&prefix, &nd.mac);
                let until = if valid == 0xffff_ffff { u64::MAX } else { now + valid * 100 };
                let new = nd.global.map(|g| g.addr) != Some(addr);
                nd.global = Some(Global { addr, prefix_len: 64, until, slaac: true });
                if new {
                    crate::serial_println!("[net6] 라우터 {} 가 알려 준 접두사로 주소 {}/64", Ip6Fmt(*src), Ip6Fmt(addr));
                }
            }
        }
        // 다음 옵션부터 다시 찾아요.
        let off = o.as_ptr() as usize - rest.as_ptr() as usize + o.len();
        rest = &rest[off..];
    }
    // RDNSS(25): 수명 4바이트 뒤 주소들
    if let Some(o) = nd_option(opts, 25) {
        if o.len() >= 24 {
            nd.dns = Some(ip6_at(o, 8));
        }
    }
}

/// UDP 포트에 아무도 없어요: ICMPv6 "도착지에 갈 수 없음"(종류 1, 코드 4). 원래 패킷을 담아 보내요.
pub fn send_port_unreachable(orig_src: &Ip6, orig_dst: &Ip6, ip_packet: &[u8]) {
    let mut m = alloc::vec![ICMP6_UNREACH, 4, 0, 0, 0, 0, 0, 0];
    m.extend_from_slice(&ip_packet[..ip_packet.len().min(1280 - 48)]);
    let _ = send_icmp6(orig_dst, orig_src, 64, m);
}

/// raw ICMPv6 소켓(ping6)이 보내는 메시지: 체크섬은 커널이 채워요(리눅스와 같아요).
pub fn raw_send(dst: &Ip6, msg: &[u8], hop: u8) -> Result<(), SysError> {
    if msg.len() < 4 {
        return Err(SysError::Invalid);
    }
    let src = source_for(dst);
    send_icmp6(&src, dst, hop, msg.to_vec())
}

// ---------------------------------------------------------------------------
// /proc/net/if_inet6, ipv6_route
// ---------------------------------------------------------------------------

fn hex32(a: &Ip6) -> alloc::string::String {
    let mut s = alloc::string::String::new();
    for b in a {
        let _ = core::fmt::Write::write_fmt(&mut s, format_args!("{:02x}", b));
    }
    s
}

/// (35단계) netlink(ip -6 addr)용: (장치 번호, 주소, 접두사 길이, 범위, 고정인가)
pub fn addrs() -> Vec<(u32, Ip6, u8, u8, bool)> {
    let nd = ND.lock();
    let mut v = alloc::vec![(1, V6_LOOPBACK, 128, 254, true)];
    if nd.card {
        if let Some(g) = nd.global.filter(|g| now_ticks() < g.until) {
            v.push((2, g.addr, g.prefix_len, 0, !g.slaac));
        }
        v.push((2, nd.ll, 64, 253, true));
    }
    v
}

/// (35단계) netlink(ip -6 route)용: (목적지, 길이, 게이트웨이, 장치 번호)
pub fn routes() -> Vec<(Ip6, u8, Option<Ip6>, u32)> {
    let nd = ND.lock();
    let mut v = Vec::new();
    if nd.card {
        if let Some(g) = nd.global.filter(|g| now_ticks() < g.until) {
            v.push((mask_prefix(&g.addr, g.prefix_len), g.prefix_len, None, 2));
        }
        let mut ll = [0u8; 16];
        ll[0] = 0xfe;
        ll[1] = 0x80;
        v.push((ll, 64, None, 2));
        if let Some(r) = nd.router.filter(|_| now_ticks() < nd.router_until) {
            v.push((V6_ANY, 0, Some(r), 2));
        }
    }
    v
}

fn mask_prefix(a: &Ip6, len: u8) -> Ip6 {
    let mut p = *a;
    for (i, b) in p.iter_mut().enumerate() {
        let keep = (len as usize).saturating_sub(i * 8).min(8);
        *b &= (0xffu16 << (8 - keep)) as u8;
    }
    p
}

pub fn proc_if_inet6(s: &mut alloc::string::String) {
    use core::fmt::Write;
    let nd = ND.lock();
    let _ = writeln!(s, "{} 01 80 10 80       lo", hex32(&V6_LOOPBACK));
    if nd.card {
        if let Some(g) = nd.global_addr() {
            let plen = nd.global.map_or(64, |g| g.prefix_len);
            let _ = writeln!(s, "{} 02 {:02x} 00 {:02x}     eth0", hex32(&g), plen, if nd.global.is_some_and(|g| g.slaac) { 0x00 } else { 0x80 });
        }
        let _ = writeln!(s, "{} 02 40 20 80     eth0", hex32(&nd.ll));
    }
}

pub fn proc_route(s: &mut alloc::string::String) {
    use core::fmt::Write;
    let nd = ND.lock();
    let z = hex32(&V6_ANY);
    if nd.card {
        if let Some(g) = nd.global.filter(|g| now_ticks() < g.until) {
            let p = mask_prefix(&g.addr, g.prefix_len);
            let _ = writeln!(s, "{} {:02x} {} 00 {} 00000100 00000001 00000000 00000001     eth0", hex32(&p), g.prefix_len, z, z);
        }
        let mut ll = [0u8; 16];
        ll[0] = 0xfe;
        ll[1] = 0x80;
        let _ = writeln!(s, "{} 40 {} 00 {} 00000100 00000001 00000000 00000001     eth0", hex32(&ll), z, z);
        if let Some(r) = nd.router.filter(|_| now_ticks() < nd.router_until) {
            let _ = writeln!(s, "{} 00 {} 00 {} 00000400 00000001 00000000 00000003     eth0", z, z, hex32(&r));
        }
    }
    let _ = writeln!(s, "{} 80 {} 00 {} 00000000 00000001 00000000 00000001       lo", hex32(&V6_LOOPBACK), z, z);
}
