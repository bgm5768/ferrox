//! UDP: 포트 번호를 붙인 편지 한 통. 잘 도착했는지 확인하지 않고, 순서도 지켜 주지 않아요.
//! 대신 아주 단순해서 DHCP, DNS 같은 짧은 묻고 답하기에 많이 써요.
//!
//! UDP 헤더(8바이트): 0~1 출발지 포트 | 2~3 도착지 포트 | 4~5 길이(헤더 포함) | 6~7 체크섬
//!
//! 사용자 프로그램은 "소켓"으로 UDP를 써요. 포트 하나를 빌리면(bind) 그 포트로 온 데이터그램이
//! 소켓의 줄(큐)에 쌓이고, 프로그램이 recv로 하나씩 꺼내 가요. 줄이 꽉 차면 새로 온 건 버려요.

use super::tcp::Fam;
use super::wire::{self, be16, Addr, BROADCAST_IP};
use super::{dhcp, icmp, Stack, PROTO_UDP};
use crate::syscall::SysError;
use alloc::collections::VecDeque;
use alloc::vec::Vec;

/// 소켓 하나가 쌓아 둘 데이터그램 수
const QUEUE_LIMIT: usize = 16;

pub struct Datagram {
    /// (35단계) IPv4도 ::ffff:a.b.c.d 모양으로 담아요.
    pub from: Addr,
    pub from_port: u16,
    pub data: Vec<u8>,
}

pub struct Socket {
    pub id: u32,
    pub port: u16,
    /// (35단계) 어떤 주소에서 온 데이터그램을 받나요
    pub fam: Fam,
    /// (42단계) bind한 내 주소. 127.0.0.1에 묶었으면 eth0 주소로 온 것은 안 받아요.
    pub addr: Addr,
    /// 이 소켓을 연 프로세스. 그 프로세스가 끝나면 소켓도 치워요.
    pub owner: u64,
    pub queue: VecDeque<Datagram>,
    pub dropped: u64,
}

pub struct Udp {
    pub sockets: Vec<Socket>,
    pub port_unreachable_sent: u64,
}

impl Udp {
    pub fn new() -> Udp {
        Udp { sockets: Vec::new(), port_unreachable_sent: 0 }
    }

    pub fn port_in_use(&self, port: u16) -> bool {
        self.sockets.iter().any(|s| s.port == port)
    }

    /// (35단계) IPv4 소켓과 "IPv6만" 소켓은 같은 포트를 나눠 써요.
    pub fn port_in_use_by(&self, port: u16, fam: Fam) -> bool {
        self.sockets.iter().any(|s| s.port == port && s.fam.clashes(fam))
    }

    pub fn find(&mut self, id: u32) -> Option<&mut Socket> {
        self.sockets.iter_mut().find(|s| s.id == id)
    }
}

/// 포트를 빌려요. 0이면 빈 임시 포트를 골라 줘요. 커널이 쓰는 68번(DHCP)은 못 빌려요.
pub fn bind(stack: &mut Stack, port: u16, owner: u64) -> Result<u32, SysError> {
    bind_fam(stack, port, Fam::V4, wire::V6_ANY, owner)
}

/// (35단계) 주소 종류까지 정해서 포트를 빌려요(AF_INET6 소켓).
pub fn bind_fam(stack: &mut Stack, port: u16, fam: Fam, addr: Addr, owner: u64) -> Result<u32, SysError> {
    let port = if port == 0 { stack.alloc_port() } else { port };
    if port == dhcp::CLIENT_PORT {
        return Err(SysError::AddrInUse);
    }
    // 끝난 프로세스가 남긴 소켓이면 치우고 다시 줘요.
    stack.udp.sockets.retain(|s| !(s.port == port && !crate::scheduler::task_alive(s.owner)));
    if stack.udp.port_in_use_by(port, fam) {
        return Err(SysError::AddrInUse);
    }
    let id = stack.alloc_socket_id();
    stack.udp.sockets.push(Socket { id, port, fam, addr, owner, queue: VecDeque::new(), dropped: 0 });
    Ok(id)
}

pub fn close(stack: &mut Stack, id: u32) {
    stack.udp.sockets.retain(|s| s.id != id);
}

pub fn local_port(stack: &mut Stack, id: u32) -> Option<u16> {
    stack.udp.find(id).map(|s| s.port)
}

/// UDP 데이터그램 하나를 만들어 IP 층에 넘겨요.
pub fn send_from(stack: &mut Stack, src_port: u16, dst: Addr, dst_port: u16, data: &[u8]) -> Result<(), SysError> {
    let length = 8 + data.len();
    let ip_header = if wire::is_v4(&dst) { 20 } else { 40 };
    if ip_header + length > super::MTU {
        return Err(SysError::Invalid); // 조각내기는 안 해요. 1472바이트까지만.
    }
    let mut d = Vec::with_capacity(length);
    wire::push16(&mut d, src_port);
    wire::push16(&mut d, dst_port);
    wire::push16(&mut d, length as u16);
    wire::push16(&mut d, 0);
    d.extend_from_slice(data);
    let src = match wire::v4_of(&dst) {
        Some(v4) => wire::mapped(stack.source_ip(v4)),
        None => super::source_addr(&dst),
    };
    let mut sum = wire::checksum(&d, wire::pseudo_sum(&src, &dst, PROTO_UDP, length));
    if sum == 0 {
        sum = 0xffff; // UDP에서 0은 "체크섬 안 씀"이라는 뜻이라, 계산 결과가 0이면 0xFFFF로 보내요.
    }
    wire::put16(&mut d, 6, sum);
    match wire::v4_of(&dst) {
        Some(v4) => stack.send_ip(v4, PROTO_UDP, &d),
        None => super::ipv6::out(&src, &dst, PROTO_UDP, &d),
    }
}

pub fn send(stack: &mut Stack, id: u32, dst: Addr, dst_port: u16, data: &[u8]) -> Result<(), SysError> {
    let port = local_port(stack, id).ok_or(SysError::BadFd)?;
    if dst_port == 0 {
        return Err(SysError::Invalid);
    }
    send_from(stack, port, dst, dst_port, data)
}

/// (12단계) 줄에 데이터그램이 있나요? 있으면 맨 앞 것의 크기(poll, FIONREAD용)
pub fn peek_len(stack: &mut Stack, id: u32) -> Option<usize> {
    stack.udp.find(id).and_then(|s| s.queue.front().map(|d| d.data.len()))
}

/// (12단계) MSG_PEEK: 맨 앞 데이터그램을 꺼내지 않고 복사해서 줘요.
pub fn peek(stack: &mut Stack, id: u32) -> Option<Result<Datagram, SysError>> {
    match stack.udp.find(id) {
        None => Some(Err(SysError::BadFd)),
        Some(s) => s.queue.front().map(|d| Ok(Datagram { from: d.from, from_port: d.from_port, data: d.data.clone() })),
    }
}

/// 줄에서 데이터그램 하나를 꺼내요.
pub fn take(stack: &mut Stack, id: u32) -> Option<Result<Datagram, SysError>> {
    match stack.udp.find(id) {
        None => Some(Err(SysError::BadFd)),
        Some(s) => s.queue.pop_front().map(Ok),
    }
}

/// 받은 UDP 처리
/// (35단계) src·dst는 IPv4면 ::ffff:a.b.c.d예요. ip_packet은 ICMP "포트에 아무도 없어요"에 담을 원래 패킷.
pub fn receive(stack: &mut Stack, src: Addr, dst: Addr, ip_packet: &[u8], data: &[u8]) {
    super::STATS.udp_in.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    if data.len() < 8 {
        super::dropped();
        return;
    }
    let src_port = be16(data, 0);
    let dst_port = be16(data, 2);
    let length = be16(data, 4) as usize;
    if length < 8 || length > data.len() {
        super::dropped();
        return;
    }
    let data = &data[..length];
    // 체크섬이 0이면 보낸 쪽이 계산하지 않은 거예요(UDP에서는 허락돼요).
    if be16(data, 6) != 0 && wire::checksum(data, wire::pseudo_sum(&src, &dst, PROTO_UDP, length)) != 0 {
        super::dropped();
        return;
    }
    let payload = &data[8..];
    // (44단계 점검) DHCP 답은 바깥에서만 와요. 루프백(127.x)에서 온 것은 이 컴퓨터 안의 프로그램이 보낸 거라 안 들어요.
    if dst_port == dhcp::CLIENT_PORT && matches!(wire::v4_of(&src), Some(v4) if v4[0] != 127) {
        dhcp::receive(stack, payload);
        return;
    }
    let v4 = wire::is_v4(&src);
    if matches!(wire::v4_of(&src), Some(ip) if ip[0] != 127) && !stack.config.configured() {
        return;
    }
    // (35단계) 같은 포트에 IPv4 소켓과 "IPv6만" 소켓이 함께 있을 수 있어요. 받을 수 있는 쪽으로(IPv4 소켓 먼저).
    let found = stack
        .udp
        .sockets
        .iter_mut()
        .filter(|s| s.port == dst_port && s.fam.accepts(&src) && wire::bound_to(&s.addr, &dst))
        .min_by_key(|s| s.fam != Fam::V4);
    match found {
        Some(socket) => {
            if socket.queue.len() >= QUEUE_LIMIT {
                socket.dropped += 1;
            } else {
                socket.queue.push_back(Datagram { from: src, from_port: src_port, data: payload.to_vec() });
                super::wake_users();
            }
        }
        None => {
            // 아무도 안 듣는 포트. 나에게 직접 온 것이면 "포트에 아무도 없어요"라고 알려 줘요.
            if !v4 {
                if !wire::is_multicast6(&dst) {
                    stack.udp.port_unreachable_sent += 1;
                    super::ipv6::send_port_unreachable(&src, &dst, ip_packet);
                }
            } else if wire::v4_of(&dst) != Some(BROADCAST_IP) && wire::v4_of(&dst) != Some(stack.config.subnet_broadcast()) {
                stack.udp.port_unreachable_sent += 1;
                icmp::send_port_unreachable(stack, ip_packet);
            }
        }
    }
}
