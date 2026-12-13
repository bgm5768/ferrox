//! 아주 작은 TCP. (12단계부터 서버 쪽도: listen으로 포트를 열어 두고 accept로 연결을 받아요.)
//!
//! UDP가 "편지 한 통"이라면 TCP는 "전화 통화"예요. 먼저 연결을 맺고, 그다음 바이트를 순서대로,
//! 빠짐없이 주고받아요. 그러려고 바이트마다 번호(순번, sequence number)를 매기고,
//! 받은 쪽은 "여기까지 잘 받았어요"(ACK 번호)를 돌려줘요. ACK가 안 오면 보낸 쪽이 다시 보내요.
//!
//! 연결 맺기(3-way handshake):
//!     나 -> 서버   SYN       seq=x            "통화하실래요? 제 번호는 x부터예요"
//!     서버 -> 나   SYN+ACK   seq=y, ack=x+1   "좋아요. 제 번호는 y부터, x까지 들었어요"
//!     나 -> 서버   ACK       ack=y+1          "y까지 들었어요" -> 연결됨(ESTABLISHED)
//! 끊기: 양쪽이 각자 FIN("저는 더 보낼 게 없어요")을 보내고 서로 ACK해요.
//!
//! TCP 헤더(옵션 없이 20바이트)
//!   0~1 출발지 포트 | 2~3 도착지 포트 | 4~7 순번 | 8~11 ACK 번호
//!   12 헤더 길이(위 4비트, x4바이트) | 13 플래그(FIN 1, SYN 2, RST 4, PSH 8, ACK 16)
//!   14~15 창 크기(내가 더 받을 수 있는 바이트) | 16~17 체크섬 | 18~19 긴급 포인터
//!
//! 이 구현이 하는 것: 연결 맺기(클라이언트 쪽만), 순서대로 온 데이터 받기, 데이터 보내기(창 크기 지킴),
//! 시간 안에 ACK가 없으면 다시 보내기(간격을 두 배씩 늘리며 6번까지), FIN으로 끊기, RST 처리,
//! 닫힌 포트로 온 연결 요청에 RST로 답하기.
//! (12단계) 서버 쪽 연결 받기(3-way handshake를 거꾸로):
//!     상대 -> 나   SYN        "통화하실래요?"         -> 새 연결을 SYN_RECEIVED로 만들어요
//!     나 -> 상대   SYN+ACK    "좋아요"
//!     상대 -> 나   ACK        -> ESTABLISHED. accept()가 이 연결을 꺼내 가요(그 전까진 대기열에 있어요).
//! 하지 않는 것: 순서가 뒤바뀐 조각 모아 두기(버리고 다시 받아요),
//! 혼잡 제어(느린 시작 등), TIME_WAIT 기다리기, 긴급 데이터, 창 크기 배율 옵션.

use super::wire::{self, be16, be32, Ipv4};
use super::{now_ticks, rdtsc, Stack, PROTO_TCP};
use crate::syscall::SysError;
use alloc::collections::VecDeque;
use alloc::vec::Vec;

const FIN: u8 = 1;
const SYN: u8 = 2;
const RST: u8 = 4;
const PSH: u8 = 8;
const ACK: u8 = 16;

/// 받기 버퍼 크기(= 처음 알려 주는 창 크기). 사용자가 안 읽어 가면 창이 줄어서 상대가 기다려요.
const RECV_CAP: usize = 32 * 1024;
/// 보내기 버퍼 크기. 꽉 차면 write가 ACK를 기다리며 잠들어요.
const SEND_CAP: usize = 16 * 1024;
/// 우리가 받을 수 있는 가장 큰 조각(MSS): 1500 - IP 20 - TCP 20
const OUR_MSS: u16 = 1460;
/// 첫 재전송 시간 1초, 실패할 때마다 두 배, 6번까지
const FIRST_RTO: u64 = 100;
const MAX_RETRIES: u8 = 6;
/// 앱이 닫았는데 상대가 FIN을 안 보내면 10초 뒤에 그냥 치워요.
const LINGER_TICKS: u64 = 1000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    SynSent,
    /// (12단계) 서버 쪽: SYN을 받고 SYN+ACK를 보냈어요. 상대의 ACK를 기다려요.
    SynReceived,
    Established,
    /// 내가 FIN을 보냈고 ACK를 기다려요.
    FinWait1,
    /// 내 FIN은 ACK 받았고 상대의 FIN을 기다려요.
    FinWait2,
    /// 상대가 FIN을 보냈어요(상대는 더 안 보냄). 나는 아직 보낼 수 있어요.
    CloseWait,
    /// 상대의 FIN 뒤에 내 FIN을 보냈고 ACK를 기다려요.
    LastAck,
    Closed,
}

impl State {
    pub fn name(&self) -> &'static str {
        match self {
            State::SynSent => "SYN_SENT",
            State::SynReceived => "SYN_RECEIVED",
            State::Established => "ESTABLISHED",
            State::FinWait1 => "FIN_WAIT_1",
            State::FinWait2 => "FIN_WAIT_2",
            State::CloseWait => "CLOSE_WAIT",
            State::LastAck => "LAST_ACK",
            State::Closed => "CLOSED",
        }
    }
}

pub struct Conn {
    pub id: u32,
    pub owner: u64,
    pub local_port: u16,
    pub remote: Ipv4,
    pub remote_port: u16,
    /// (12단계) 내 쪽 주소. 보통은 내 IP, 127.0.0.1로 맺은 연결이면 127.0.0.1이에요.
    pub local_ip: Ipv4,
    /// (12단계) 서버 쪽 연결이면 어느 listen 소켓으로 들어왔는지(0이면 내가 건 연결).
    pub listener: u32,
    /// (12단계) accept()가 이미 꺼내 갔나요?
    pub accepted: bool,
    pub state: State,
    /// 처음 순번(무작위). 연결마다 달라야 옛 연결의 늦은 패킷과 헷갈리지 않아요.
    iss: u32,
    /// 상대가 아직 ACK하지 않은 첫 번호
    snd_una: u32,
    /// 다음에 보낼 번호
    snd_nxt: u32,
    /// 상대가 받을 수 있다고 알려 온 창 크기
    snd_wnd: u32,
    /// 상대의 MSS
    mss: usize,
    /// 다음에 받기를 기대하는 번호(= 상대에게 보낼 ACK 번호)
    rcv_nxt: u32,
    /// snd_una부터의 보낼 바이트들. 앞의 `sent`개는 이미 보냈지만 아직 ACK를 못 받은 것.
    send_buf: VecDeque<u8>,
    sent: usize,
    pub recv_buf: VecDeque<u8>,
    /// 앱이 close했어요: 남은 데이터를 다 보낸 뒤 FIN을 보내요.
    fin_wanted: bool,
    fin_sent: bool,
    pub fin_received: bool,
    pub error: Option<SysError>,
    rto: u64,
    /// 이 시각까지 ACK가 없으면 다시 보내요. 0이면 기다리는 것 없음.
    retransmit_at: u64,
    retries: u8,
    pub closed_by_app: bool,
    closed_at: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub retransmits: u64,
}

/// (12단계) listen 중인 포트 하나. 들어온 연결들은 conns에 listener = 이 id로 들어가요.
pub struct Listener {
    pub id: u32,
    pub port: u16,
    pub owner: u64,
    /// accept 안 된 연결을 이만큼까지 받아 둬요. 넘치면 새 SYN은 못 들은 척해요(상대가 다시 보내요).
    pub backlog: usize,
    pub accepted_total: u64,
}

pub struct Tcp {
    pub conns: Vec<Conn>,
    pub listeners: Vec<Listener>,
    pub resets_sent: u64,
}

impl Tcp {
    pub fn new() -> Tcp {
        Tcp { conns: Vec::new(), listeners: Vec::new(), resets_sent: 0 }
    }

    pub fn port_in_use(&self, port: u16) -> bool {
        self.conns.iter().any(|c| c.local_port == port && c.listener == 0) || self.listeners.iter().any(|l| l.port == port)
    }

    pub fn find(&mut self, id: u32) -> Option<&mut Conn> {
        self.conns.iter_mut().find(|c| c.id == id)
    }
}

/// 순번은 32비트에서 빙 돌아요(0xFFFFFFFF 다음이 0). 그래서 "a가 b보다 앞인가"는 뺄셈 부호로 봐요.
fn seq_lt(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

fn seq_le(a: u32, b: u32) -> bool {
    a == b || seq_lt(a, b)
}

/// TCP 조각 하나를 바이트로 만들어요(체크섬까지).
#[allow(clippy::too_many_arguments)]
fn build(src_ip: Ipv4, dst_ip: Ipv4, src_port: u16, dst_port: u16, seq: u32, ack: u32, flags: u8, window: u16, payload: &[u8]) -> Vec<u8> {
    let with_mss = flags & SYN != 0;
    let header_len = if with_mss { 24 } else { 20 };
    let mut s = Vec::with_capacity(header_len + payload.len());
    wire::push16(&mut s, src_port);
    wire::push16(&mut s, dst_port);
    wire::push32(&mut s, seq);
    wire::push32(&mut s, ack);
    s.push(((header_len / 4) as u8) << 4);
    s.push(flags);
    wire::push16(&mut s, window);
    wire::push16(&mut s, 0); // 체크섬 자리
    wire::push16(&mut s, 0);
    if with_mss {
        // 옵션: MSS(종류 2, 길이 4) "한 조각에 이만큼까지 받을 수 있어요"
        s.extend_from_slice(&[2, 4]);
        wire::push16(&mut s, OUR_MSS);
    }
    s.extend_from_slice(payload);
    let sum = wire::checksum(&s, wire::pseudo_header_sum(src_ip, dst_ip, PROTO_TCP, s.len()));
    wire::put16(&mut s, 16, sum);
    s
}

impl Conn {
    fn window(&self) -> u16 {
        (RECV_CAP - self.recv_buf.len()).min(65535) as u16
    }

    fn segment(&self, my_ip: Ipv4, seq: u32, flags: u8, payload: &[u8]) -> Vec<u8> {
        let ack = if flags & ACK != 0 { self.rcv_nxt } else { 0 };
        let _ = my_ip;
        build(self.local_ip, self.remote, self.local_port, self.remote_port, seq, ack, flags, self.window(), payload)
    }

    fn arm_timer(&mut self, now: u64) {
        if self.retransmit_at == 0 {
            self.retransmit_at = now + self.rto;
        }
    }

    /// 보낼 수 있는 만큼 조각을 만들어요(창 크기 안에서). 데이터를 다 보냈고 앱이 닫았으면 FIN도요.
    fn output(&mut self, my_ip: Ipv4, now: u64, out: &mut Vec<Vec<u8>>) {
        if !matches!(self.state, State::Established | State::CloseWait | State::FinWait1 | State::LastAck) {
            return;
        }
        while self.sent < self.send_buf.len() && !self.fin_sent {
            let in_flight = self.snd_nxt.wrapping_sub(self.snd_una) as usize;
            let room = (self.snd_wnd as usize).saturating_sub(in_flight);
            let n = (self.send_buf.len() - self.sent).min(self.mss).min(room);
            if n == 0 {
                break; // 상대의 창이 꽉 찼어요. ACK가 오면 다시 해요.
            }
            let bytes: Vec<u8> = self.send_buf.range(self.sent..self.sent + n).copied().collect();
            let seq = self.snd_una.wrapping_add(self.sent as u32);
            out.push(self.segment(my_ip, seq, ACK | PSH, &bytes));
            self.sent += n;
            self.snd_nxt = seq.wrapping_add(n as u32);
            self.bytes_out += n as u64;
            self.arm_timer(now);
        }
        if self.fin_wanted && !self.fin_sent && self.sent == self.send_buf.len() {
            let seq = self.snd_una.wrapping_add(self.sent as u32);
            out.push(self.segment(my_ip, seq, FIN | ACK, &[]));
            self.snd_nxt = seq.wrapping_add(1);
            self.fin_sent = true;
            self.state = match self.state {
                State::Established => State::FinWait1,
                State::CloseWait => State::LastAck,
                other => other,
            };
            self.arm_timer(now);
        }
    }

    fn fail(&mut self, error: SysError, now: u64) {
        crate::serial_println_limited!("[tcp] {}:{} {} 상태에서 끝남: {:?}", wire::IpFmt(self.remote), self.remote_port, self.state.name(), error);
        if self.error.is_none() {
            self.error = Some(error);
        }
        self.state = State::Closed;
        self.retransmit_at = 0;
        self.closed_at = now;
    }
}

/// 만든 조각들을 IP 층으로 보내요.
fn send_all(stack: &mut Stack, remote: Ipv4, segments: Vec<Vec<u8>>) {
    for s in segments {
        let _ = stack.send_ip(remote, PROTO_TCP, &s);
    }
}

/// 연결을 시작해요(SYN 보내기). 연결 번호를 돌려주고, 맺어질 때까지는 부른 쪽이 기다려요.
pub fn connect(stack: &mut Stack, owner: u64, remote: Ipv4, remote_port: u16) -> Result<u32, SysError> {
    connect_from(stack, owner, 0, remote, remote_port)
}

/// (12단계) 내 쪽 포트를 정해서(bind 뒤 connect) 연결해요. 0이면 빈 포트를 골라요.
pub fn connect_from(stack: &mut Stack, owner: u64, local_port: u16, remote: Ipv4, remote_port: u16) -> Result<u32, SysError> {
    if !stack.config.configured() {
        return Err(SysError::NetUnreachable);
    }
    if remote_port == 0 {
        return Err(SysError::Invalid);
    }
    let id = stack.alloc_socket_id();
    let local_port = if local_port == 0 { stack.alloc_port() } else { local_port };
    let iss = rdtsc() as u32;
    let now = now_ticks();
    let conn = Conn {
        id,
        owner,
        local_port,
        remote,
        remote_port,
        local_ip: stack.source_ip(remote),
        listener: 0,
        accepted: false,
        state: State::SynSent,
        iss,
        snd_una: iss,
        snd_nxt: iss.wrapping_add(1), // SYN도 번호 하나를 써요.
        snd_wnd: 0,
        mss: 536,
        rcv_nxt: 0,
        send_buf: VecDeque::new(),
        sent: 0,
        recv_buf: VecDeque::new(),
        fin_wanted: false,
        fin_sent: false,
        fin_received: false,
        error: None,
        rto: FIRST_RTO,
        retransmit_at: now + FIRST_RTO,
        retries: 0,
        closed_by_app: false,
        closed_at: 0,
        bytes_in: 0,
        bytes_out: 0,
        retransmits: 0,
    };
    let syn = conn.segment(stack.config.ip, iss, SYN, &[]);
    stack.tcp.conns.push(conn);
    stack.send_ip(remote, PROTO_TCP, &syn)?;
    Ok(id)
}

/// 연결이 맺어졌나요? Some(Ok)이면 됐고, Some(Err)면 실패, None이면 아직이에요.
pub fn connect_result(stack: &mut Stack, id: u32) -> Option<Result<(), SysError>> {
    let c = stack.tcp.find(id)?;
    if let Some(e) = c.error {
        return Some(Err(e));
    }
    match c.state {
        State::SynSent | State::SynReceived => None,
        _ => Some(Ok(())),
    }
}

/// 사용자가 write한 바이트를 보내기 버퍼에 넣고 보낼 수 있는 만큼 보내요.
/// 버퍼가 꽉 찼으면 None(기다려야 해요).
pub fn send(stack: &mut Stack, id: u32, bytes: &[u8]) -> Option<Result<usize, SysError>> {
    let my_ip = stack.config.ip;
    let now = now_ticks();
    let c = match stack.tcp.find(id) {
        None => return Some(Err(SysError::BadFd)),
        Some(c) => c,
    };
    if let Some(e) = c.error {
        return Some(Err(e));
    }
    if !matches!(c.state, State::Established | State::CloseWait) || c.fin_wanted {
        return Some(Err(SysError::NotConnected));
    }
    let room = SEND_CAP - c.send_buf.len();
    if room == 0 {
        return None;
    }
    let n = room.min(bytes.len());
    c.send_buf.extend(&bytes[..n]);
    let mut out = Vec::new();
    c.output(my_ip, now, &mut out);
    let remote = c.remote;
    send_all(stack, remote, out);
    Some(Ok(n))
}

/// 받기 버퍼에서 읽어요. 데이터가 없고 상대가 다 보냈으면(FIN) Some(Ok(0)) = 파일 끝과 같아요.
pub fn recv(stack: &mut Stack, id: u32, buf: &mut [u8]) -> Option<Result<usize, SysError>> {
    let my_ip = stack.config.ip;
    let c = match stack.tcp.find(id) {
        None => return Some(Err(SysError::BadFd)),
        Some(c) => c,
    };
    if !c.recv_buf.is_empty() {
        let was_small = (c.window() as usize) < c.mss;
        let n = buf.len().min(c.recv_buf.len());
        for (dst, src) in buf.iter_mut().zip(c.recv_buf.drain(..n)) {
            *dst = src;
        }
        // 창이 거의 닫혀 있었다면, 이제 비었다고 알려 줘야 상대가 다시 보내요(창 갱신).
        if was_small && matches!(c.state, State::Established | State::FinWait1 | State::FinWait2) {
            let update = c.segment(my_ip, c.snd_nxt, ACK, &[]);
            let remote = c.remote;
            send_all(stack, remote, alloc::vec![update]);
        }
        return Some(Ok(n));
    }
    // (12단계) 상대가 FIN으로 끝냈다면, 그 뒤에 RST가 왔어도 읽기는 "파일 끝"이에요.
    if c.fin_received {
        return Some(Ok(0));
    }
    if let Some(e) = c.error {
        return Some(Err(e));
    }
    if c.state == State::Closed {
        return Some(Ok(0));
    }
    None
}

/// 앱이 소켓을 닫았어요. 남은 데이터를 보내고 FIN으로 끊어요. 연결 정리는 나중에 poll이 해요.
pub fn close(stack: &mut Stack, id: u32) {
    let my_ip = stack.config.ip;
    let now = now_ticks();
    let Some(c) = stack.tcp.find(id) else { return };
    c.closed_by_app = true;
    c.closed_at = now;
    let mut out = Vec::new();
    match c.state {
        State::SynSent => c.state = State::Closed,
        State::Established | State::CloseWait => {
            c.fin_wanted = true;
            c.output(my_ip, now, &mut out);
        }
        _ => {}
    }
    let remote = c.remote;
    send_all(stack, remote, out);
}

/// 받은 TCP 조각 처리
pub fn receive(stack: &mut Stack, src: Ipv4, dst: Ipv4, data: &[u8]) {
    stack.stats.tcp_in += 1;
    if data.len() < 20 || wire::checksum(data, wire::pseudo_header_sum(src, dst, PROTO_TCP, data.len())) != 0 {
        stack.stats.dropped += 1;
        return;
    }
    let src_port = be16(data, 0);
    let dst_port = be16(data, 2);
    let seq = be32(data, 4);
    let ack = be32(data, 8);
    let header_len = (data[12] >> 4) as usize * 4;
    let flags = data[13];
    let window = be16(data, 14) as u32;
    if header_len < 20 || header_len > data.len() {
        stack.stats.dropped += 1;
        return;
    }
    let payload = &data[header_len..];
    let my_ip = stack.config.ip;
    let now = now_ticks();

    let Some(i) = stack
        .tcp
        .conns
        .iter()
        .position(|c| c.local_port == dst_port && c.remote == src && c.remote_port == src_port && c.state != State::Closed)
    else {
        // (12단계) listen 중인 포트로 온 새 연결 요청(SYN)이면 받아요.
        if flags & (SYN | ACK | RST) == SYN && stack.config.configured() {
            if let Some(l) = stack.tcp.listeners.iter().find(|l| l.port == dst_port) {
                let (lid, owner, backlog) = (l.id, l.owner, l.backlog);
                let waiting = stack.tcp.conns.iter().filter(|c| c.listener == lid && !c.accepted).count();
                if waiting >= backlog {
                    return; // 대기열이 꽉 찼어요. 못 들은 척하면 상대가 조금 뒤 다시 SYN을 보내요.
                }
                let id = stack.alloc_socket_id();
                let iss = rdtsc() as u32;
                let conn = Conn {
                    id,
                    owner,
                    local_port: dst_port,
                    remote: src,
                    remote_port: src_port,
                    local_ip: dst,
                    listener: lid,
                    accepted: false,
                    state: State::SynReceived,
                    iss,
                    snd_una: iss,
                    snd_nxt: iss.wrapping_add(1),
                    snd_wnd: window,
                    mss: parse_mss(&data[20..header_len]).unwrap_or(536).min(OUR_MSS as usize),
                    rcv_nxt: seq.wrapping_add(1),
                    send_buf: VecDeque::new(),
                    sent: 0,
                    recv_buf: VecDeque::new(),
                    fin_wanted: false,
                    fin_sent: false,
                    fin_received: false,
                    error: None,
                    rto: FIRST_RTO,
                    retransmit_at: now + FIRST_RTO,
                    retries: 0,
                    closed_by_app: false,
                    closed_at: 0,
                    bytes_in: 0,
                    bytes_out: 0,
                    retransmits: 0,
                };
                let syn_ack = conn.segment(my_ip, iss, SYN | ACK, &[]);
                stack.tcp.conns.push(conn);
                let _ = stack.send_ip(src, PROTO_TCP, &syn_ack);
                return;
            }
        }
        // 이 포트에서 기다리는 연결이 없어요. RST로 "여기 아무도 없어요"라고 알려요(RST에는 답하지 않아요).
        if flags & RST == 0 && stack.config.configured() {
            let len = payload.len() as u32 + (flags & SYN != 0) as u32 + (flags & FIN != 0) as u32;
            let reset = if flags & ACK != 0 {
                build(dst, src, dst_port, src_port, ack, 0, RST, 0, &[])
            } else {
                build(dst, src, dst_port, src_port, 0, seq.wrapping_add(len), RST | ACK, 0, &[])
            };
            stack.tcp.resets_sent += 1;
            let _ = stack.send_ip(src, PROTO_TCP, &reset);
        }
        return;
    };

    let mut out = Vec::new();
    let c = &mut stack.tcp.conns[i];

    // --- RST: 상대가 연결을 끊어 버렸어요 ---------------------------------------
    if flags & RST != 0 {
        if c.state == State::SynSent {
            // SYN에 RST가 왔다 = 그 포트에서 아무도 안 들어요.
            if flags & ACK != 0 && ack == c.snd_nxt {
                c.fail(SysError::ConnRefused, now);
            }
        } else if seq == c.rcv_nxt {
            // (12단계) 리눅스처럼: 상대가 이미 FIN을 보낸 뒤(CLOSE_WAIT)의 RST는 "파이프가 끊겼다"(EPIPE),
            // 그 밖에는 "연결이 끊겼다"(ECONNRESET).
            let error = if c.state == State::CloseWait { SysError::Pipe } else { SysError::ConnReset };
            c.fail(error, now);
        }
        super::wake_users();
        return;
    }

    // --- (12단계) SYN_RECEIVED: 상대의 ACK를 기다리는 중 ------------------------
    if c.state == State::SynReceived {
        if flags & SYN != 0 && flags & ACK == 0 {
            // 상대가 SYN을 다시 보냈어요(내 SYN+ACK가 사라졌나 봐요). 다시 답해요.
            out.push(c.segment(my_ip, c.iss, SYN | ACK, &[]));
            let remote = c.remote;
            send_all(stack, remote, out);
            return;
        }
        if flags & ACK == 0 || ack != c.snd_nxt {
            return;
        }
        c.snd_una = ack;
        c.snd_wnd = window;
        c.state = State::Established;
        c.retransmit_at = 0;
        c.retries = 0;
        c.rto = FIRST_RTO;
        crate::serial_println_limited!("[tcp] {}:{} 에서 연결이 들어왔어요 (포트 {})", wire::IpFmt(c.remote), c.remote_port, c.local_port);
        super::wake_users(); // accept()가 기다리고 있을지도 몰라요.
        // 이 ACK에 데이터나 FIN이 같이 실려 올 수도 있어서, 아래로 이어서 처리해요.
    }

    // --- SYN_SENT: SYN+ACK를 기다리는 중 -----------------------------------------
    if c.state == State::SynSent {
        if flags & (SYN | ACK) == SYN | ACK && ack == c.snd_nxt {
            c.rcv_nxt = seq.wrapping_add(1);
            c.snd_una = ack;
            c.snd_wnd = window;
            c.mss = parse_mss(&data[20..header_len]).unwrap_or(536).min(OUR_MSS as usize);
            c.state = State::Established;
            crate::serial_println_limited!("[tcp] {}:{} 연결됨 ({}, 상대 MSS {})", wire::IpFmt(c.remote), c.remote_port, c.state.name(), c.mss);
            c.retransmit_at = 0;
            c.retries = 0;
            c.rto = FIRST_RTO;
            out.push(c.segment(my_ip, c.snd_nxt, ACK, &[]));
            c.output(my_ip, now, &mut out);
            super::wake_users();
        }
        let remote = c.remote;
        send_all(stack, remote, out);
        return;
    }

    // --- (12단계) 앱이 이미 닫은 연결에 데이터가 오면 받을 사람이 없어요: RST로 알려요(리눅스와 같아요).
    if c.closed_by_app && !payload.is_empty() {
        let reset = c.segment(my_ip, c.snd_nxt, RST | ACK, &[]);
        c.state = State::Closed;
        c.retransmit_at = 0;
        let remote = c.remote;
        stack.tcp.resets_sent += 1;
        send_all(stack, remote, alloc::vec![reset]);
        return;
    }

    // --- ACK 처리: 내가 보낸 것 중 어디까지 받았나 ------------------------------
    if flags & ACK != 0 && seq_lt(c.snd_una, ack) && seq_le(ack, c.snd_nxt) {
        let mut acked = ack.wrapping_sub(c.snd_una) as usize;
        let fin_acked = c.fin_sent && ack == c.snd_nxt;
        if fin_acked {
            acked -= 1; // FIN이 쓴 번호 하나는 데이터가 아니에요.
        }
        let data_acked = acked.min(c.send_buf.len());
        c.send_buf.drain(..data_acked);
        c.sent -= data_acked.min(c.sent);
        c.snd_una = ack;
        c.retries = 0;
        c.rto = FIRST_RTO;
        c.retransmit_at = if c.snd_una == c.snd_nxt { 0 } else { now + c.rto };
        if fin_acked {
            c.state = match c.state {
                State::FinWait1 if c.fin_received => State::Closed,
                State::FinWait1 => State::FinWait2,
                State::LastAck => State::Closed,
                other => other,
            };
            if c.state == State::Closed {
                c.closed_at = now;
            }
        }
        super::wake_users(); // 보내기 버퍼에 자리가 났어요.
    }
    if flags & ACK != 0 {
        c.snd_wnd = window;
    }

    // --- 데이터 받기: 기대한 번호부터 온 것만 받아요 -----------------------------
    let mut need_ack = false;
    let receiving = matches!(c.state, State::Established | State::FinWait1 | State::FinWait2);
    if !payload.is_empty() {
        need_ack = true; // 순서가 틀렸어도 ACK를 보내요. "나는 아직 rcv_nxt를 기다려요"라는 뜻이에요.
        if seq == c.rcv_nxt && receiving {
            let room = RECV_CAP - c.recv_buf.len();
            let n = payload.len().min(room);
            c.recv_buf.extend(&payload[..n]);
            c.rcv_nxt = c.rcv_nxt.wrapping_add(n as u32);
            c.bytes_in += n as u64;
            if n > 0 {
                super::wake_users();
            }
        }
    }
    // --- FIN: 상대는 더 보낼 게 없어요 -------------------------------------------
    if flags & FIN != 0 && seq.wrapping_add(payload.len() as u32) == c.rcv_nxt && !c.fin_received {
        c.rcv_nxt = c.rcv_nxt.wrapping_add(1);
        c.fin_received = true;
        need_ack = true;
        c.state = match c.state {
            State::Established => State::CloseWait,
            // 내 FIN이 이미 ACK됐으면(FIN_WAIT_2) 이제 양쪽 다 끝났어요. (TIME_WAIT는 생략해요.)
            State::FinWait2 => State::Closed,
            other => other, // FIN_WAIT_1: 내 FIN의 ACK가 오면 닫혀요(위의 ACK 처리)
        };
        if c.state == State::Closed {
            c.closed_at = now;
        }
        super::wake_users();
    }
    if need_ack {
        out.push(c.segment(my_ip, c.snd_nxt, ACK, &[]));
    }
    c.output(my_ip, now, &mut out);
    let remote = c.remote;
    send_all(stack, remote, out);
}

/// SYN+ACK의 옵션에서 MSS를 찾아요. [종류, 길이, 값] 모양이고, 0은 끝, 1은 채움이에요.
fn parse_mss(options: &[u8]) -> Option<usize> {
    let mut i = 0;
    while i < options.len() {
        match options[i] {
            0 => break,
            1 => i += 1,
            kind => {
                let len = *options.get(i + 1)? as usize;
                if len < 2 {
                    break;
                }
                if kind == 2 && len == 4 {
                    return Some(be16(options, i + 2) as usize);
                }
                i += len;
            }
        }
    }
    None
}

/// 재전송 타이머와 정리. net 태스크가 자주 불러요.
pub fn poll(stack: &mut Stack, now: u64) {
    let my_ip = stack.config.ip;
    let mut sends: Vec<(Ipv4, Vec<Vec<u8>>)> = Vec::new();
    for c in stack.tcp.conns.iter_mut() {
        if c.retransmit_at == 0 || now < c.retransmit_at || c.state == State::Closed {
            continue;
        }
        if c.retries >= MAX_RETRIES {
            crate::serial_println!("[tcp] {}:{} 응답 없음, 연결을 포기해요", wire::IpFmt(c.remote), c.remote_port);
            c.fail(SysError::TimedOut, now);
            super::wake_users();
            continue;
        }
        // ACK가 안 왔어요: 간격을 두 배로 늘리고, ACK 받은 곳부터 다시 보내요(go-back-N).
        c.retries += 1;
        c.retransmits += 1;
        c.rto = (c.rto * 2).min(6400);
        c.retransmit_at = now + c.rto;
        let mut out = Vec::new();
        if c.state == State::SynSent {
            out.push(c.segment(my_ip, c.iss, SYN, &[]));
        } else if c.state == State::SynReceived {
            out.push(c.segment(my_ip, c.iss, SYN | ACK, &[]));
        } else {
            c.sent = 0;
            c.snd_nxt = c.snd_una;
            if c.fin_sent {
                c.fin_sent = false;
            }
            c.output(my_ip, now, &mut out);
        }
        sends.push((c.remote, out));
    }
    for (remote, out) in sends {
        send_all(stack, remote, out);
    }
    // 다 끝났고 앱도 닫은 연결, 또는 앱이 닫은 지 오래된 연결을 치워요.
    // (12단계) accept되기 전에 끝나 버린 서버 쪽 연결도요.
    stack.tcp.conns.retain(|c| {
        let unaccepted = c.listener != 0 && !c.accepted;
        let done_by_app = c.closed_by_app && (c.state == State::Closed || now > c.closed_at + LINGER_TICKS);
        !(done_by_app || (unaccepted && c.state == State::Closed))
    });
}

/// 주인 프로세스가 닫지 않고 끝나 버린 연결: RST를 보내 상대에게 알리고 치워요.
pub fn close_orphans(stack: &mut Stack) {
    let my_ip = stack.config.ip;
    let mut resets = Vec::new();
    stack.tcp.conns.retain(|c| {
        if c.closed_by_app || crate::scheduler::task_alive(c.owner) {
            return true;
        }
        if c.state != State::Closed && c.state != State::SynSent && c.state != State::SynReceived {
            resets.push((c.remote, c.segment(my_ip, c.snd_nxt, RST | ACK, &[])));
        }
        false
    });
    for (remote, s) in resets {
        let _ = stack.send_ip(remote, PROTO_TCP, &s);
    }
}

/// (12단계) 포트를 열어 두고 연결을 기다려요(listen). 0이면 빈 포트를 골라요.
pub fn listen(stack: &mut Stack, port: u16, owner: u64, backlog: usize) -> Result<(u32, u16), SysError> {
    let port = if port == 0 { stack.alloc_port() } else { port };
    if stack.tcp.port_in_use(port) {
        return Err(SysError::AddrInUse);
    }
    let id = stack.alloc_socket_id();
    stack.tcp.listeners.push(Listener { id, port, owner, backlog: backlog.clamp(1, 128), accepted_total: 0 });
    Ok((id, port))
}

/// (12단계) 맺어진 연결 하나를 꺼내요. 없으면 None(기다려요).
pub fn accept(stack: &mut Stack, listener: u32, owner: u64) -> Option<Result<u32, SysError>> {
    let Some(l) = stack.tcp.listeners.iter_mut().find(|l| l.id == listener) else {
        return Some(Err(SysError::BadFd));
    };
    let c = stack
        .tcp
        .conns
        .iter_mut()
        .find(|c| c.listener == listener && !c.accepted && !matches!(c.state, State::SynReceived | State::Closed))?;
    c.accepted = true;
    c.owner = owner;
    l.accepted_total += 1;
    Some(Ok(c.id))
}

/// (12단계) accept를 기다리는 연결이 있나요? (poll/select가 봐요)
pub fn accept_ready(stack: &Stack, listener: u32) -> bool {
    stack.tcp.conns.iter().any(|c| c.listener == listener && !c.accepted && !matches!(c.state, State::SynReceived | State::Closed))
}

/// (12단계) listen 소켓을 닫아요. 아직 accept 안 된 연결은 RST로 끊어요.
pub fn close_listener(stack: &mut Stack, listener: u32) {
    stack.tcp.listeners.retain(|l| l.id != listener);
    let mut resets = Vec::new();
    stack.tcp.conns.retain(|c| {
        if c.listener != listener || c.accepted {
            return true;
        }
        if c.state != State::Closed {
            resets.push((c.remote, c.segment(c.local_ip, c.snd_nxt, RST | ACK, &[])));
        }
        false
    });
    for (remote, s) in resets {
        let _ = stack.send_ip(remote, PROTO_TCP, &s);
    }
}

/// (12단계) 한쪽만 닫기(shutdown SHUT_WR): 남은 데이터를 보내고 FIN을 보내지만, 받기는 계속해요.
pub fn shutdown_write(stack: &mut Stack, id: u32) {
    let my_ip = stack.config.ip;
    let now = now_ticks();
    let Some(c) = stack.tcp.find(id) else { return };
    let mut out = Vec::new();
    if matches!(c.state, State::Established | State::CloseWait) && !c.fin_wanted {
        c.fin_wanted = true;
        c.output(my_ip, now, &mut out);
    }
    let remote = c.remote;
    send_all(stack, remote, out);
}

/// (12단계) poll/select용: 읽을 게 있나요(데이터, 파일 끝, 오류)? 쓸 자리가 있나요?
pub fn readiness(stack: &mut Stack, id: u32) -> (bool, bool, bool) {
    let Some(c) = stack.tcp.find(id) else { return (true, true, true) };
    let error = c.error.is_some();
    let readable = !c.recv_buf.is_empty() || c.fin_received || c.state == State::Closed || error;
    let writable = error
        || c.state == State::Closed
        || (matches!(c.state, State::Established | State::CloseWait) && !c.fin_wanted && c.send_buf.len() < SEND_CAP);
    (readable, writable, error)
}

/// (12단계) 받기 버퍼에 쌓인 바이트 수(FIONREAD)
pub fn pending_bytes(stack: &mut Stack, id: u32) -> usize {
    stack.tcp.find(id).map_or(0, |c| c.recv_buf.len())
}

/// (12단계) 보내기가 끝났나요? (shutdown 뒤 남은 상태 확인용) 상대 주소와 포트, 내 주소와 포트.
pub fn endpoints(stack: &mut Stack, id: u32) -> Option<(Ipv4, u16, Ipv4, u16)> {
    stack.tcp.find(id).map(|c| (c.local_ip, c.local_port, c.remote, c.remote_port))
}

/// (12단계) 연결의 오류를 꺼내요(SO_ERROR). 한 번 꺼내면 지워지지는 않아요(간단하게).
pub fn error_of(stack: &mut Stack, id: u32) -> Option<SysError> {
    stack.tcp.find(id).and_then(|c| c.error)
}

/// (12단계) MSG_PEEK: 받기 버퍼를 비우지 않고 들여다봐요.
pub fn peek(stack: &mut Stack, id: u32, buf: &mut [u8]) -> Option<Result<usize, SysError>> {
    let c = match stack.tcp.find(id) {
        None => return Some(Err(SysError::BadFd)),
        Some(c) => c,
    };
    if !c.recv_buf.is_empty() {
        let n = buf.len().min(c.recv_buf.len());
        for (dst, src) in buf.iter_mut().zip(c.recv_buf.iter()) {
            *dst = *src;
        }
        return Some(Ok(n));
    }
    if let Some(e) = c.error {
        return Some(Err(e));
    }
    if c.fin_received || c.state == State::Closed {
        return Some(Ok(0));
    }
    None
}
