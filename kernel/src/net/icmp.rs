//! ICMP: IP의 "알림 쪽지". ping이 바로 ICMP예요.
//!
//!   echo request (종류 8) -> "살아 있어요?"   echo reply (종류 0) -> "네, 살아 있어요"
//!   destination unreachable (종류 3) -> "거기로는 못 가요"(코드 3이면 "그 포트는 아무도 안 들어요")
//!
//! ICMP 헤더(8바이트): 0 종류 | 1 코드 | 2~3 체크섬 | 4~5 식별자(id) | 6~7 순번(seq) | 데이터...
//! echo reply는 request의 id, seq, 데이터를 그대로 돌려줘요. ping은 id와 seq로 자기 답을 찾아요.

use super::wire::{self, be16, ip_at, Ipv4};
use super::{rdtsc, tsc_to_us, Stack, PROTO_ICMP};
use alloc::collections::VecDeque;
use alloc::vec::Vec;

pub const ECHO_REPLY: u8 = 0;
pub const UNREACHABLE: u8 = 3;
pub const ECHO_REQUEST: u8 = 8;

/// ping 하나의 결과
#[derive(Clone, Copy, Debug)]
pub enum PingResult {
    /// 답이 왔어요: 걸린 시간(마이크로초), 답의 TTL, 데이터 바이트 수
    Reply { rtt_us: u64, ttl: u8, bytes: usize },
    /// 라우터가 "거기로 못 가요"라고 알려 왔어요(코드)
    Unreachable(u8),
}

/// 답을 기다리는 ping
pub struct PingWait {
    pub id: u16,
    pub seq: u16,
    pub sent_tsc: u64,
    pub result: Option<PingResult>,
}

pub struct Icmp {
    pub waits: Vec<PingWait>,
    pub echo_replied: u64,
    /// (19단계) 리눅스 프로그램의 raw ICMP 소켓(socket(AF_INET, SOCK_RAW, IPPROTO_ICMP), busybox ping).
    /// 받은 ICMP 패킷을 IP 헤더째로 소켓마다 한 부씩 넣어 둬요.
    pub raw: Vec<RawSock>,
    /// (35단계) raw ICMPv6 소켓(socket(AF_INET6, SOCK_RAW, IPPROTO_ICMPV6), busybox ping6).
    /// IPv4와 달리 IP 헤더 없이 ICMPv6 메시지만 받아요(리눅스와 같아요).
    pub raw6: Vec<RawSock6>,
}

pub struct RawSock6 {
    pub id: u32,
    /// (보낸 곳, 홉 제한, ICMPv6 메시지)
    pub queue: VecDeque<(super::wire::Ip6, u8, Vec<u8>)>,
    /// ICMP6_FILTER: 비트가 켜진 종류는 막아요(struct icmp6_filter와 같은 모양)
    pub filter: [u32; 8],
}

pub struct RawSock {
    pub id: u32,
    pub queue: VecDeque<(Ipv4, Vec<u8>)>,
}

/// 소켓 하나에 쌓아 둘 패킷 수(넘으면 오래된 것부터 버려요)
const RAW_QUEUE: usize = 64;

impl Icmp {
    pub fn new() -> Icmp {
        Icmp { waits: Vec::new(), echo_replied: 0, raw: Vec::new(), raw6: Vec::new() }
    }
}

/// (19단계) raw ICMP 소켓 열기·닫기·꺼내기
pub fn raw_open(stack: &mut Stack) -> u32 {
    let id = stack.alloc_socket_id();
    stack.icmp.raw.push(RawSock { id, queue: VecDeque::new() });
    id
}

pub fn raw_close(stack: &mut Stack, id: u32) {
    stack.icmp.raw.retain(|r| r.id != id);
}

pub fn raw_take(stack: &mut Stack, id: u32, peek: bool) -> Option<(Ipv4, Vec<u8>)> {
    let r = stack.icmp.raw.iter_mut().find(|r| r.id == id)?;
    if peek { r.queue.front().cloned() } else { r.queue.pop_front() }
}

pub fn raw_peek_len(stack: &mut Stack, id: u32) -> Option<usize> {
    stack.icmp.raw.iter().find(|r| r.id == id).and_then(|r| r.queue.front().map(|p| p.1.len()))
}

/// 프로그램이 만든 ICMP 메시지(헤더 + 데이터, 체크섬 포함)를 그대로 보내요.
pub fn raw_send(stack: &mut Stack, dst: Ipv4, msg: &[u8]) -> Result<(), crate::syscall::SysError> {
    stack.send_ip(dst, PROTO_ICMP, msg)
}

/// ICMP 메시지를 만들어 보내요(체크섬은 헤더와 데이터 전체에 대해 계산해요).
fn send(stack: &mut Stack, dst: Ipv4, kind: u8, code: u8, rest_of_header: [u8; 4], data: &[u8]) -> Result<(), crate::syscall::SysError> {
    let mut msg = Vec::with_capacity(8 + data.len());
    msg.extend_from_slice(&[kind, code, 0, 0]);
    msg.extend_from_slice(&rest_of_header);
    msg.extend_from_slice(data);
    let sum = wire::checksum(&msg, 0);
    wire::put16(&mut msg, 2, sum);
    stack.send_ip(dst, PROTO_ICMP, &msg)
}

/// ping 보내기. 데이터는 56바이트(리눅스 ping과 같은 크기)로, 알아보기 쉬운 글자를 채워요.
pub fn send_echo(stack: &mut Stack, target: Ipv4, id: u16, seq: u16) -> Result<(), crate::syscall::SysError> {
    let mut data = [0u8; 56];
    for (i, b) in data.iter_mut().enumerate() {
        *b = b"my_os ping! "[i % 12];
    }
    let mut header = [0u8; 4];
    header[..2].copy_from_slice(&id.to_be_bytes());
    header[2..].copy_from_slice(&seq.to_be_bytes());
    // 같은 id/seq로 예전에 기다리던 게 있으면 지우고 새로 기다려요.
    stack.icmp.waits.retain(|w| !(w.id == id && w.seq == seq));
    stack.icmp.waits.push(PingWait { id, seq, sent_tsc: rdtsc(), result: None });
    if stack.icmp.waits.len() > 32 {
        stack.icmp.waits.remove(0);
    }
    send(stack, target, ECHO_REQUEST, 0, header, &data)
}

/// 기다리던 ping의 결과를 꺼내요(결과가 있으면 목록에서 지워요).
pub fn take_result(stack: &mut Stack, id: u16, seq: u16) -> Option<PingResult> {
    let i = stack.icmp.waits.iter().position(|w| w.id == id && w.seq == seq && w.result.is_some())?;
    stack.icmp.waits.remove(i).result
}

pub fn forget(stack: &mut Stack, id: u16, seq: u16) {
    stack.icmp.waits.retain(|w| !(w.id == id && w.seq == seq));
}

/// "그 포트는 아무도 안 들어요" 알리기. 원래 패킷의 IP 헤더와 그 뒤 8바이트를 담아 보내요.
/// (그래야 보낸 쪽이 어떤 패킷에 대한 답인지 알 수 있어요.)
pub fn send_port_unreachable(stack: &mut Stack, original_ip_packet: &[u8]) {
    let src = ip_at(original_ip_packet, 12);
    let header_len = (original_ip_packet[0] & 0x0f) as usize * 4;
    let quoted = &original_ip_packet[..(header_len + 8).min(original_ip_packet.len())];
    let _ = send(stack, src, UNREACHABLE, 3, [0; 4], quoted);
}

/// 받은 ICMP 처리
pub fn receive(stack: &mut Stack, src: Ipv4, dst: Ipv4, ttl: u8, ip_packet: &[u8], data: &[u8]) {
    super::STATS.icmp_in.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    if data.len() < 8 || wire::checksum(data, 0) != 0 {
        super::dropped();
        return;
    }
    // (19단계) raw 소켓마다 IP 헤더째로 한 부씩(리눅스와 같아요). 커널이 할 일(답장 등)은 그대로 해요.
    if !stack.icmp.raw.is_empty() {
        let header_len = (ip_packet[0] & 0x0f) as usize * 4;
        let whole = &ip_packet[..(header_len + data.len()).min(ip_packet.len())];
        for r in stack.icmp.raw.iter_mut() {
            if r.queue.len() >= RAW_QUEUE {
                r.queue.pop_front();
            }
            r.queue.push_back((src, whole.to_vec()));
        }
        super::wake_users();
    }
    match data[0] {
        // 누가 나에게 ping을 했어요. 받은 그대로(id, seq, 데이터) 돌려줘요.
        // 브로드캐스트 ping에는 답하지 않아요(한 번에 모두가 답하면 네트워크가 시끄러워요).
        ECHO_REQUEST if dst == stack.config.ip || dst[0] == 127 => {
            let mut rest = [0u8; 4];
            rest.copy_from_slice(&data[4..8]);
            stack.icmp.echo_replied += 1;
            let _ = send(stack, src, ECHO_REPLY, 0, rest, &data[8..]);
        }
        // 내 ping의 답이에요. id와 seq가 맞는 기다림을 찾아 걸린 시간을 적어요.
        ECHO_REPLY => {
            let (id, seq) = (be16(data, 4), be16(data, 6));
            let now = rdtsc();
            if let Some(w) = stack.icmp.waits.iter_mut().find(|w| w.id == id && w.seq == seq && w.result.is_none()) {
                w.result = Some(PingResult::Reply { rtt_us: tsc_to_us(now - w.sent_tsc), ttl, bytes: data.len() - 8 });
                super::wake_users();
            }
        }
        // "못 가요" 알림. 안에 원래 패킷(IP 헤더 + 앞 8바이트)이 들어 있어요.
        // 그게 내 ping이었다면 그 ping의 결과로 적어요.
        UNREACHABLE => {
            let inner = &data[8..];
            if inner.len() >= 28 && inner[9] == PROTO_ICMP {
                let inner_header = (inner[0] & 0x0f) as usize * 4;
                let echo = &inner[inner_header..];
                if echo.len() >= 8 && echo[0] == ECHO_REQUEST {
                    let (id, seq) = (be16(echo, 4), be16(echo, 6));
                    if let Some(w) = stack.icmp.waits.iter_mut().find(|w| w.id == id && w.seq == seq) {
                        w.result = Some(PingResult::Unreachable(data[1]));
                        super::wake_users();
                    }
                }
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// (35단계) raw ICMPv6 소켓
// ---------------------------------------------------------------------------

pub fn raw6_open(stack: &mut Stack) -> u32 {
    let id = stack.alloc_socket_id();
    stack.icmp.raw6.push(RawSock6 { id, queue: VecDeque::new(), filter: [0; 8] });
    id
}

pub fn raw6_close(stack: &mut Stack, id: u32) {
    stack.icmp.raw6.retain(|r| r.id != id);
}

pub fn raw6_set_filter(stack: &mut Stack, id: u32, filter: [u32; 8]) {
    if let Some(r) = stack.icmp.raw6.iter_mut().find(|r| r.id == id) {
        r.filter = filter;
    }
}

pub fn raw6_take(stack: &mut Stack, id: u32, peek: bool) -> Option<(super::wire::Ip6, u8, Vec<u8>)> {
    let r = stack.icmp.raw6.iter_mut().find(|r| r.id == id)?;
    if peek { r.queue.front().cloned() } else { r.queue.pop_front() }
}

pub fn raw6_peek_len(stack: &mut Stack, id: u32) -> Option<usize> {
    stack.icmp.raw6.iter().find(|r| r.id == id).and_then(|r| r.queue.front().map(|p| p.2.len()))
}

/// 받은 ICMPv6 메시지를 거르개를 지나는 소켓마다 한 부씩
pub fn raw6_deliver(stack: &mut Stack, src: &super::wire::Ip6, hop: u8, msg: &[u8]) {
    let kind = msg[0] as usize;
    let mut any = false;
    for r in stack.icmp.raw6.iter_mut() {
        if r.filter[kind >> 5] & (1 << (kind & 31)) != 0 {
            continue;
        }
        if r.queue.len() >= RAW_QUEUE {
            r.queue.pop_front();
        }
        r.queue.push_back((*src, hop, msg.to_vec()));
        any = true;
    }
    if any {
        super::wake_users();
    }
}
