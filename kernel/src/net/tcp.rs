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
//!
//! (17단계) 잠금: 16단계까지는 모든 연결이 NET 락 하나 안의 Vec에 있었어요. 이제는
//!   - 연결 하나 = ConnCell 하나(Arc). 그 안의 IrqLock<Conn>이 연결 락이에요. 소켓은 연결 번호 대신
//!     이 Arc를 들고 있어서, 읽기/쓰기/poll이 표를 찾지 않고 바로 자기 연결 락만 잡아요.
//!   - 받은 조각이 어느 연결 것인지는 해시 표(64칸, 칸마다 락)로 찾아요: (내 포트, 상대 IP, 상대 포트).
//!   - listen 소켓 = ListenCell. accept 대기열은 그 안의 락으로 지켜요. 맺어진 연결은
//!     연결 락을 쥔 채 대기열에 들어가요(락 순서: 연결 34 → 대기열 35).
//!   - listen 중인 포트와 내가 건 연결이 쓰는 포트는 TABLE(31)에 적어 둬요.
//! 그래서 net 태스크가 연결 A의 조각을 처리하는 동안 다른 CPU의 프로그램이 연결 B를 읽고 쓸 수 있어요.
//! 한 연결의 조각은 그 연결 락을 쥔 채로 보내기 링에 넣어서, 같은 연결의 조각 순서가 뒤바뀌지 않아요.

use super::wire::{self, be16, be32, Addr};
use super::{now_ticks, rdtsc, PROTO_TCP};
use crate::lock::{rank, IrqLock, LockClass};
use crate::syscall::SysError;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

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
/// (35단계) IPv6는 헤더가 40바이트라 1500 - 40 - 20
const OUR_MSS6: u16 = 1440;

/// (35단계) 이 상대와 쓸 내 MSS
fn our_mss(remote: &Addr) -> u16 {
    if wire::is_v4(remote) { OUR_MSS } else { OUR_MSS6 }
}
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

#[allow(dead_code)]
pub struct Conn {
    pub id: u32,
    pub owner: u64,
    pub local_port: u16,
    pub remote: Addr,
    pub remote_port: u16,
    /// (12단계) 내 쪽 주소. 보통은 내 IP, 127.0.0.1로 맺은 연결이면 127.0.0.1이에요.
    pub local_ip: Addr,
    /// (12단계) 서버 쪽 연결이면 어느 listen 소켓으로 들어왔는지(None이면 내가 건 연결).
    /// (17단계) 번호 대신 대기열을 가리켜요(약한 참조: listen 소켓이 닫히면 사라져요).
    listener: Option<Weak<ListenCell>>,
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

/// 순번은 32비트에서 빙 돌아요(0xFFFFFFFF 다음이 0). 그래서 "a가 b보다 앞인가"는 뺄셈 부호로 봐요.
fn seq_lt(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

fn seq_le(a: u32, b: u32) -> bool {
    a == b || seq_lt(a, b)
}

/// TCP 조각 하나를 바이트로 만들어요(체크섬까지).
#[allow(clippy::too_many_arguments)]
fn build(src_ip: Addr, dst_ip: Addr, src_port: u16, dst_port: u16, seq: u32, ack: u32, flags: u8, window: u16, payload: &[u8]) -> Vec<u8> {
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
        wire::push16(&mut s, our_mss(&dst_ip));
    }
    s.extend_from_slice(payload);
    let sum = wire::checksum(&s, wire::pseudo_sum(&src_ip, &dst_ip, PROTO_TCP, s.len()));
    wire::put16(&mut s, 16, sum);
    s
}

impl Conn {
    fn window(&self) -> u16 {
        (RECV_CAP - self.recv_buf.len()).min(65535) as u16
    }

    fn segment(&self, seq: u32, flags: u8, payload: &[u8]) -> Vec<u8> {
        let ack = if flags & ACK != 0 { self.rcv_nxt } else { 0 };
        build(self.local_ip, self.remote, self.local_port, self.remote_port, seq, ack, flags, self.window(), payload)
    }

    fn arm_timer(&mut self, now: u64) {
        if self.retransmit_at == 0 {
            self.retransmit_at = now + self.rto;
        }
    }

    /// 보낼 수 있는 만큼 조각을 만들어요(창 크기 안에서). 데이터를 다 보냈고 앱이 닫았으면 FIN도요.
    fn output(&mut self, now: u64, out: &mut Vec<Vec<u8>>) {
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
            out.push(self.segment(seq, ACK | PSH, &bytes));
            self.sent += n;
            self.snd_nxt = seq.wrapping_add(n as u32);
            self.bytes_out += n as u64;
            self.arm_timer(now);
        }
        if self.fin_wanted && !self.fin_sent && self.sent == self.send_buf.len() {
            let seq = self.snd_una.wrapping_add(self.sent as u32);
            out.push(self.segment(seq, FIN | ACK, &[]));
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
        crate::serial_println_limited!("[tcp] {}:{} {} 상태에서 끝남: {:?}", wire::AddrFmt(self.remote), self.remote_port, self.state.name(), error);
        if self.error.is_none() {
            self.error = Some(error);
        }
        self.state = State::Closed;
        self.retransmit_at = 0;
        self.closed_at = now;
    }
}


/// 만든 조각들을 IP 층으로 보내요. (17단계) 연결 락을 쥔 채로 불러요: 같은 연결의 조각이
/// 다른 CPU의 조각과 순서가 뒤바뀌지 않게요. 카드에 알리기(문 두드리기)는 락을 놓은 뒤에 해요.
fn send_all(local: &Addr, remote: Addr, segments: Vec<Vec<u8>>) {
    for s in segments {
        let _ = super::ip_out_any(local, remote, PROTO_TCP, &s);
    }
}

// ---------------------------------------------------------------------------
// (17단계) 연결 표
// ---------------------------------------------------------------------------

pub static LISTEN_CLASS: LockClass = LockClass::new("tcp-listen", rank::TCP_LISTEN);
pub static HASH_CLASS: LockClass = LockClass::new("tcp-hash", rank::TCP_HASH);
pub static CONN_CLASS: LockClass = LockClass::new("tcp-conn", rank::TCP_CONN);
pub static ACCEPT_CLASS: LockClass = LockClass::new("accept-queue", rank::ACCEPT);

/// 연결 하나. 바뀌지 않는 주소 네 개는 락 밖에 두고(표에서 찾을 때 락 없이 비교), 나머지는 conn 락 안에.
pub struct ConnCell {
    pub id: u32,
    pub local_port: u16,
    pub remote: Addr,
    pub remote_port: u16,
    /// 내가 건 연결이면 참(포트 장부에서 포트를 빌렸어요). accept로 들어온 연결은 거짓.
    client: bool,
    pub conn: IrqLock<Conn>,
}

pub type ConnRef = Arc<ConnCell>;

/// listen 소켓 하나
pub struct ListenCell {
    pub id: u32,
    pub port: u16,
    /// (35단계) 어떤 주소에서 오는 연결을 받나요(IPv4만, IPv6과 IPv4 둘 다, IPv6만)
    pub fam: Fam,
    /// (42단계) bind한 내 주소. 127.0.0.1에 묶었으면 eth0 주소로 온 연결은 안 받아요(RST).
    pub addr: Addr,
    q: IrqLock<AcceptQ>,
}

pub type ListenRef = Arc<ListenCell>;

/// accept 대기열: 맺어졌지만(ESTABLISHED) 아직 accept()가 꺼내 가지 않은 연결들
struct AcceptQ {
    owner: u64,
    /// accept 안 된 연결을 이만큼까지 받아 둬요. 넘치면 새 SYN은 못 들은 척해요(상대가 다시 보내요).
    backlog: usize,
    ready: VecDeque<ConnRef>,
    accepted_total: u64,
    closed: bool,
}

/// listen 중인 포트들과, 내가 건 연결이 쓰는 내 포트의 수
struct Table {
    listeners: Vec<ListenRef>,
    ports: BTreeMap<u16, u32>,
}

static TABLE: IrqLock<Table> = IrqLock::named(&LISTEN_CLASS, Table { listeners: Vec::new(), ports: BTreeMap::new() });

/// 해시 표 칸 수. 칸마다 락이 따로라 서로 다른 칸의 연결은 서로 기다리지 않아요.
const BUCKETS: usize = 64;
static HASH: [IrqLock<Vec<ConnRef>>; BUCKETS] = [const { IrqLock::named(&HASH_CLASS, Vec::new()) }; BUCKETS];

/// 연결 수(표에 들어 있는 것). 재전송 타이머를 볼 것이 있는지 빨리 알려고 따로 세요.
static CONNS: AtomicUsize = AtomicUsize::new(0);
/// 재전송 시각이 걸린 연결이 있을지도 몰라요(net 태스크가 자주 깨어야 해요).
/// (17단계) 가장 이른 재전송·정리 시각(틱). u64::MAX면 없음, 0이면 "곧 다시 계산해 줘요".
static NEXT_TIMER: AtomicU64 = AtomicU64::new(u64::MAX);
/// (18단계) accept 대기열이 꽉 차서 못 들은 척한 SYN 수, 다시 보낸 조각 수(lockstat이 보여 줘요)
pub static SYN_DROPS: AtomicU64 = AtomicU64::new(0);
pub static RETRANSMITS: AtomicU64 = AtomicU64::new(0);
pub static RESETS_SENT: AtomicU64 = AtomicU64::new(0);

fn bucket(local_port: u16, remote: Addr, remote_port: u16) -> usize {
    // (35단계) 16바이트 주소를 4바이트씩 섞어요. IPv4 매핑이면 마지막 4바이트가 IPv4 주소예요.
    let mut h = 0u32;
    for k in 0..4 {
        h ^= u32::from_be_bytes([remote[4 * k], remote[4 * k + 1], remote[4 * k + 2], remote[4 * k + 3]]).rotate_left(7 * k as u32 + 7);
    }
    let x = (local_port as u32) ^ ((remote_port as u32) << 16) ^ h;
    (x.wrapping_mul(0x9E37_79B1) >> 26) as usize % BUCKETS
}

/// 이 주소의 가장 최근 연결을 찾아요(닫힌 것일 수도 있어요: 부르는 쪽이 상태를 봐요).
/// 새 연결은 늘 뒤에 붙고, 같은 주소의 새 연결은 옛 연결이 닫힌 뒤에만 생기니 "가장 뒤의 것"이면 돼요.
fn lookup(local_port: u16, remote: Addr, remote_port: u16) -> Option<ConnRef> {
    let b = HASH[bucket(local_port, remote, remote_port)].lock();
    b.iter().rev().find(|c| c.local_port == local_port && c.remote == remote && c.remote_port == remote_port).cloned()
}

fn insert(cell: &ConnRef) {
    if cell.client {
        *TABLE.lock().ports.entry(cell.local_port).or_insert(0) += 1;
    }
    HASH[bucket(cell.local_port, cell.remote, cell.remote_port)].lock().push(cell.clone());
    CONNS.fetch_add(1, Ordering::Relaxed);
}

/// 표에서 빼요(연결 락을 쥐지 않은 채로 불러요).
fn remove(cell: &ConnRef) {
    let removed = {
        let mut b = HASH[bucket(cell.local_port, cell.remote, cell.remote_port)].lock();
        let before = b.len();
        b.retain(|c| !Arc::ptr_eq(c, cell));
        before != b.len()
    };
    if removed {
        CONNS.fetch_sub(1, Ordering::Relaxed);
        if cell.client {
            let mut t = TABLE.lock();
            if let Some(n) = t.ports.get_mut(&cell.local_port) {
                *n -= 1;
                if *n == 0 {
                    t.ports.remove(&cell.local_port);
                }
            }
        }
    }
}

/// 이 포트를 누가 쓰나요? (listen 중이거나, 내가 건 연결이 이 포트에서 나갔어요)
pub fn port_in_use(port: u16) -> bool {
    let t = TABLE.lock();
    t.ports.contains_key(&port) || t.listeners.iter().any(|l| l.port == port)
}

/// (35단계) bind가 묻는 것: 이 포트를 이 종류로 쓸 수 있나요? IPv4와 "IPv6만" 소켓은 같은 포트를 나눠 써요.
pub fn port_in_use_by(port: u16, fam: Fam) -> bool {
    let t = TABLE.lock();
    t.ports.contains_key(&port) || t.listeners.iter().any(|l| l.port == port && l.fam.clashes(fam))
}

/// 모든 연결을 하나씩(연결 락을 잡고) 봐요. netstat이 써요.
pub fn for_each(mut f: impl FnMut(&Conn)) {
    for b in HASH.iter() {
        let list: Vec<ConnRef> = b.lock().clone();
        for cell in list {
            f(&cell.conn.lock());
        }
    }
}

/// 재전송을 기다리는 연결이 있나요? (net 태스크가 얼마나 자주 깰지 정해요)
/// net 태스크가 언제 tcp::poll을 다시 불러야 하나요(틱). u64::MAX면 할 일이 없어요.
pub fn next_timer() -> u64 {
    NEXT_TIMER.load(Ordering::Relaxed)
}

fn new_conn(id: u32, owner: u64, local_ip: Addr, local_port: u16, remote: Addr, remote_port: u16, state: State, now: u64) -> Conn {
    let iss = rdtsc() as u32;
    Conn {
        id,
        owner,
        local_port,
        remote,
        remote_port,
        local_ip,
        listener: None,
        accepted: false,
        state,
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
    }
}

// ---------------------------------------------------------------------------
// 프로그램 쪽(시스템 호출)
// ---------------------------------------------------------------------------

/// (12단계) 내 쪽 포트를 정해서(bind 뒤 connect) 연결해요. 0이면 빈 포트를 골라요.
/// 연결을 돌려주고, 맺어질 때까지는 부른 쪽이 기다려요(connect_result).
pub fn connect(owner: u64, local_port: u16, remote: Addr, remote_port: u16) -> Result<ConnRef, SysError> {
    // (44단계 점검) 127.x는 주소를 받기 전에도 돼요(부팅이 DHCP를 기다리지 않아서 그런 때가 생겨요).
    if matches!(wire::v4_of(&remote), Some(v4) if v4[0] != 127) && !super::config().configured() {
        return Err(SysError::NetUnreachable);
    }
    if remote_port == 0 {
        return Err(SysError::Invalid);
    }
    let local_port = if local_port == 0 { super::with_stack(|s| s.alloc_port()).ok_or(SysError::NoDevice)? } else { local_port };
    let id = super::alloc_socket_id();
    let now = now_ticks();
    let conn = new_conn(id, owner, super::source_addr(&remote), local_port, remote, remote_port, State::SynSent, now);
    let cell = Arc::new(ConnCell { id, local_port, remote, remote_port, client: true, conn: IrqLock::named(&CONN_CLASS, conn) });
    insert(&cell);
    NEXT_TIMER.store(0, Ordering::Relaxed);
    let result = {
        let mut c = cell.conn.lock();
        let syn = c.segment(c.iss, SYN, &[]);
        let r = super::ip_out_any(&c.local_ip, remote, PROTO_TCP, &syn);
        if r.is_err() {
            c.state = State::Closed;
            c.closed_by_app = true;
        }
        r
    };
    super::tx_later();
    result.map(|_| cell)
}

/// 연결이 맺어졌나요? Some(Ok)이면 됐고, Some(Err)면 실패, None이면 아직이에요.
pub fn connect_result(cell: &ConnCell) -> Option<Result<(), SysError>> {
    let c = cell.conn.lock();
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
pub fn send(cell: &ConnCell, bytes: &[u8]) -> Option<Result<usize, SysError>> {
    let now = now_ticks();
    let r = {
        let mut c = cell.conn.lock();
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
        c.output(now, &mut out);
        if c.retransmit_at != 0 {
            NEXT_TIMER.store(0, Ordering::Relaxed);
        }
        send_all(&c.local_ip, c.remote, out);
        Some(Ok(n))
    };
    super::tx_later();
    r
}

/// 받기 버퍼에서 읽어요. 데이터가 없고 상대가 다 보냈으면(FIN) Some(Ok(0)) = 파일 끝과 같아요.
pub fn recv(cell: &ConnCell, buf: &mut [u8]) -> Option<Result<usize, SysError>> {
    let mut sent = false;
    let r = {
        let mut c = cell.conn.lock();
        if !c.recv_buf.is_empty() {
            let was_small = (c.window() as usize) < c.mss;
            let n = buf.len().min(c.recv_buf.len());
            for (dst, src) in buf.iter_mut().zip(c.recv_buf.drain(..n)) {
                *dst = src;
            }
            // 창이 거의 닫혀 있었다면, 이제 비었다고 알려 줘야 상대가 다시 보내요(창 갱신).
            if was_small && matches!(c.state, State::Established | State::FinWait1 | State::FinWait2) {
                let update = c.segment(c.snd_nxt, ACK, &[]);
                send_all(&c.local_ip, c.remote, alloc::vec![update]);
                sent = true;
            }
            Some(Ok(n))
        } else if c.fin_received {
            // (12단계) 상대가 FIN으로 끝냈다면, 그 뒤에 RST가 왔어도 읽기는 "파일 끝"이에요.
            Some(Ok(0))
        } else if let Some(e) = c.error {
            Some(Err(e))
        } else if c.state == State::Closed {
            Some(Ok(0))
        } else {
            None
        }
    };
    if sent {
        super::tx_later();
    }
    r
}

/// (12단계) MSG_PEEK: 받기 버퍼를 비우지 않고 들여다봐요.
pub fn peek(cell: &ConnCell, buf: &mut [u8]) -> Option<Result<usize, SysError>> {
    let c = cell.conn.lock();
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

/// 앱이 소켓을 닫았어요. 남은 데이터를 보내고 FIN으로 끊어요. 연결 정리는 나중에 poll이 해요.
pub fn close(cell: &ConnCell) {
    let now = now_ticks();
    {
        let mut c = cell.conn.lock();
        c.closed_by_app = true;
        c.closed_at = now;
        let mut out = Vec::new();
        match c.state {
            State::SynSent => c.state = State::Closed,
            State::Established | State::CloseWait => {
                c.fin_wanted = true;
                c.output(now, &mut out);
            }
            _ => {}
        }
        send_all(&c.local_ip, c.remote, out);
    }
    NEXT_TIMER.store(0, Ordering::Relaxed);
    super::tx_later();
}

/// (12단계) 한쪽만 닫기(shutdown SHUT_WR): 남은 데이터를 보내고 FIN을 보내지만, 받기는 계속해요.
pub fn shutdown_write(cell: &ConnCell) {
    let now = now_ticks();
    {
        let mut c = cell.conn.lock();
        let mut out = Vec::new();
        if matches!(c.state, State::Established | State::CloseWait) && !c.fin_wanted {
            c.fin_wanted = true;
            c.output(now, &mut out);
        }
        send_all(&c.local_ip, c.remote, out);
    }
    NEXT_TIMER.store(0, Ordering::Relaxed);
    super::tx_later();
}

/// (12단계) poll/select용: 읽을 게 있나요(데이터, 파일 끝, 오류)? 쓸 자리가 있나요? 닫혔나요?
pub fn readiness(cell: &ConnCell) -> (bool, bool, bool, bool) {
    let c = cell.conn.lock();
    let error = c.error.is_some();
    let closed = c.state == State::Closed;
    let readable = !c.recv_buf.is_empty() || c.fin_received || closed || error;
    let writable = error || closed || (matches!(c.state, State::Established | State::CloseWait) && !c.fin_wanted && c.send_buf.len() < SEND_CAP);
    (readable, writable, error, closed)
}

/// (12단계) 받기 버퍼에 쌓인 바이트 수(FIONREAD)
pub fn pending_bytes(cell: &ConnCell) -> usize {
    cell.conn.lock().recv_buf.len()
}

/// (12단계) 내 주소와 포트, 상대 주소와 포트.
pub fn endpoints(cell: &ConnCell) -> (Addr, u16, Addr, u16) {
    let local_ip = cell.conn.lock().local_ip;
    (local_ip, cell.local_port, cell.remote, cell.remote_port)
}

/// (12단계) 연결의 오류(SO_ERROR)
pub fn error_of(cell: &ConnCell) -> Option<SysError> {
    cell.conn.lock().error
}

/// (12단계) 포트를 열어 두고 연결을 기다려요(listen). 0이면 빈 포트를 골라요.
pub fn listen(port: u16, fam: Fam, addr: Addr, owner: u64, backlog: usize) -> Result<ListenRef, SysError> {
    let port = if port == 0 { super::with_stack(|s| s.alloc_port()).ok_or(SysError::NoDevice)? } else { port };
    let mut t = TABLE.lock();
    if t.ports.contains_key(&port) || t.listeners.iter().any(|l| l.port == port && l.fam.clashes(fam)) {
        return Err(SysError::AddrInUse);
    }
    let q = AcceptQ { owner, backlog: backlog.clamp(1, 128), ready: VecDeque::new(), accepted_total: 0, closed: false };
    let l = Arc::new(ListenCell { id: super::alloc_socket_id(), port, fam, addr, q: IrqLock::named(&ACCEPT_CLASS, q) });
    t.listeners.push(l.clone());
    Ok(l)
}

/// listen을 다시 부르면 대기열 크기만 바꿔요.
pub fn set_backlog(l: &ListenCell, backlog: usize) {
    l.q.lock().backlog = backlog.clamp(1, 128);
}

/// (12단계) 맺어진 연결 하나를 꺼내요. 없으면 None(기다려요).
pub fn accept(l: &ListenCell, owner: u64) -> Option<Result<ConnRef, SysError>> {
    loop {
        let cell = {
            let mut q = l.q.lock();
            if q.closed {
                return Some(Err(SysError::Invalid)); // (46단계) 기다리는 사이 다른 스레드가 shutdown했어요.
            }
            let cell = q.ready.pop_front()?;
            q.accepted_total += 1;
            cell
        };
        let mut c = cell.conn.lock();
        // 대기열에서 기다리는 사이 상대가 RST로 끊었으면 건너뛰어요(poll이 표에서 치워요).
        if c.state == State::Closed && !c.fin_received {
            continue;
        }
        c.accepted = true;
        c.owner = owner;
        drop(c);
        return Some(Ok(cell));
    }
}

/// (12단계) accept를 기다리는 연결이 있나요? (poll/select가 봐요)
pub fn accept_ready(l: &ListenCell) -> bool {
    !l.q.lock().ready.is_empty()
}

/// (12단계) listen 소켓을 닫아요. 아직 accept 안 된 연결은 RST로 끊어요.
pub fn close_listener(l: &ListenRef) {
    crate::serial_println!("[socket] TCP 포트 {} 닫음", l.port);
    TABLE.lock().listeners.retain(|x| !Arc::ptr_eq(x, l));
    let waiting: Vec<ConnRef> = {
        let mut q = l.q.lock();
        q.closed = true;
        q.ready.drain(..).collect()
    };
    let now = now_ticks();
    for cell in waiting {
        let mut c = cell.conn.lock();
        reset_and_close(&mut c, now);
    }
    super::tx_later();
}

/// 상대에게 RST를 보내고 연결을 닫힌 것으로(앱도 닫은 것으로) 해요. poll이 표에서 치워요.
fn reset_and_close(c: &mut Conn, now: u64) {
    if !matches!(c.state, State::Closed | State::SynSent) {
        let reset = c.segment(c.snd_nxt, RST | ACK, &[]);
        RESETS_SENT.fetch_add(1, Ordering::Relaxed);
        send_all(&c.local_ip, c.remote, alloc::vec![reset]);
    }
    c.state = State::Closed;
    c.retransmit_at = 0;
    c.closed_by_app = true;
    c.closed_at = now;
}

// ---------------------------------------------------------------------------
// 받은 조각 처리(net 태스크가 NET 락 없이 불러요)
// ---------------------------------------------------------------------------

/// 받은 TCP 조각 처리
pub fn receive(src: Addr, dst: Addr, data: &[u8]) {
    super::STATS.tcp_in.fetch_add(1, Ordering::Relaxed);
    if data.len() < 20 || wire::checksum(data, wire::pseudo_sum(&src, &dst, PROTO_TCP, data.len())) != 0 {
        super::dropped();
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
        super::dropped();
        return;
    }
    let payload = &data[header_len..];
    let now = now_ticks();

    if let Some(cell) = lookup(dst_port, src, src_port) {
        let mut c = cell.conn.lock();
        if c.state != State::Closed {
            segment_arrived(&cell, &mut c, seq, ack, flags, window, &data[20..header_len], payload, now);
            if c.retransmit_at != 0 {
                NEXT_TIMER.store(0, Ordering::Relaxed);
            }
            return;
        }
    }

    // (35단계) IPv6는 IPv4 주소가 없어도 돼요(링크 로컬, ::1).
    // (44단계 점검) 127.x도요.
    let configured = super::config().configured() || !matches!(wire::v4_of(&src), Some(v4) if v4[0] != 127);
    // (12단계) listen 중인 포트로 온 새 연결 요청(SYN)이면 받아요.
    if flags & (SYN | ACK | RST) == SYN && configured {
        // (35단계) IPv4로 온 것은 IPv4 소켓이 먼저, 없으면 IPv6 소켓(IPV6_V6ONLY가 아니면)이 받아요.
        let listener = {
            let t = TABLE.lock();
            t.listeners
                .iter()
                .filter(|l| l.port == dst_port && l.fam.accepts(&src) && wire::bound_to(&l.addr, &dst))
                .min_by_key(|l| l.fam != Fam::V4)
                .cloned()
        };
        if let Some(l) = listener {
            let owner = {
                let q = l.q.lock();
                if q.closed || q.ready.len() >= q.backlog {
                    SYN_DROPS.fetch_add(1, Ordering::Relaxed);
                    return; // 대기열이 꽉 찼어요. 못 들은 척하면 상대가 조금 뒤 다시 SYN을 보내요.
                }
                q.owner
            };
            let id = super::alloc_socket_id();
            let mut conn = new_conn(id, owner, dst, dst_port, src, src_port, State::SynReceived, now);
            conn.listener = Some(Arc::downgrade(&l));
            conn.snd_wnd = window;
            conn.mss = parse_mss(&data[20..header_len]).unwrap_or(536).min(our_mss(&src) as usize);
            conn.rcv_nxt = seq.wrapping_add(1);
            let cell = Arc::new(ConnCell { id, local_port: dst_port, remote: src, remote_port: src_port, client: false, conn: IrqLock::named(&CONN_CLASS, conn) });
            insert(&cell);
            NEXT_TIMER.store(0, Ordering::Relaxed);
            let c = cell.conn.lock();
            let syn_ack = c.segment(c.iss, SYN | ACK, &[]);
            let _ = super::ip_out_any(&dst, src, PROTO_TCP, &syn_ack);
            return;
        }
    }
    // 이 포트에서 기다리는 연결이 없어요. RST로 "여기 아무도 없어요"라고 알려요(RST에는 답하지 않아요).
    if flags & RST == 0 && configured {
        let len = payload.len() as u32 + (flags & SYN != 0) as u32 + (flags & FIN != 0) as u32;
        let reset = if flags & ACK != 0 {
            build(dst, src, dst_port, src_port, ack, 0, RST, 0, &[])
        } else {
            build(dst, src, dst_port, src_port, 0, seq.wrapping_add(len), RST | ACK, 0, &[])
        };
        RESETS_SENT.fetch_add(1, Ordering::Relaxed);
        let _ = super::ip_out_any(&dst, src, PROTO_TCP, &reset);
    }
}

/// 살아 있는 연결에 조각이 왔어요. 연결 락을 쥔 채로 불러요.
#[allow(clippy::too_many_arguments)]
fn segment_arrived(cell: &ConnRef, c: &mut Conn, seq: u32, ack: u32, flags: u8, window: u32, options: &[u8], payload: &[u8], now: u64) {
    let mut out = Vec::new();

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
        super::wake_key(c.id);
        return;
    }

    // --- (12단계) SYN_RECEIVED: 상대의 ACK를 기다리는 중 ------------------------
    if c.state == State::SynReceived {
        if flags & SYN != 0 && flags & ACK == 0 {
            // 상대가 SYN을 다시 보냈어요(내 SYN+ACK가 사라졌나 봐요). 다시 답해요.
            out.push(c.segment(c.iss, SYN | ACK, &[]));
            send_all(&c.local_ip, c.remote, out);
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
        crate::serial_println_limited!("[tcp] {}:{} 에서 연결이 들어왔어요 (포트 {})", wire::AddrFmt(c.remote), c.remote_port, c.local_port);
        // (17단계) accept 대기열에 넣어요(연결 락 34 → 대기열 락 35 순서).
        let listener = c.listener.take().and_then(|w| w.upgrade());
        let queued = match listener {
            Some(l) => {
                super::wake_key(l.id); // accept()가 그 듣는 소켓을 기다리고 있을지도 몰라요.
                let mut q = l.q.lock();
                if q.closed {
                    false
                } else {
                    q.ready.push_back(cell.clone());
                    true
                }
            }
            None => false,
        };
        if !queued {
            // listen 소켓이 그새 닫혔어요: 받을 사람이 없어요.
            reset_and_close(c, now);
            return;
        }
        super::wake_key(c.id);
        // 이 ACK에 데이터나 FIN이 같이 실려 올 수도 있어서, 아래로 이어서 처리해요.
    }

    // --- SYN_SENT: SYN+ACK를 기다리는 중 -----------------------------------------
    if c.state == State::SynSent {
        if flags & (SYN | ACK) == SYN | ACK && ack == c.snd_nxt {
            c.rcv_nxt = seq.wrapping_add(1);
            c.snd_una = ack;
            c.snd_wnd = window;
            c.mss = parse_mss(options).unwrap_or(536).min(our_mss(&c.remote) as usize);
            c.state = State::Established;
            crate::serial_println_limited!("[tcp] {}:{} 연결됨 ({}, 상대 MSS {})", wire::AddrFmt(c.remote), c.remote_port, c.state.name(), c.mss);
            c.retransmit_at = 0;
            c.retries = 0;
            c.rto = FIRST_RTO;
            out.push(c.segment(c.snd_nxt, ACK, &[]));
            c.output(now, &mut out);
            super::wake_key(c.id);
        }
        send_all(&c.local_ip, c.remote, out);
        return;
    }

    // --- (12단계) 앱이 이미 닫은 연결에 데이터가 오면 받을 사람이 없어요: RST로 알려요(리눅스와 같아요).
    if c.closed_by_app && !payload.is_empty() {
        let reset = c.segment(c.snd_nxt, RST | ACK, &[]);
        c.state = State::Closed;
        c.retransmit_at = 0;
        RESETS_SENT.fetch_add(1, Ordering::Relaxed);
        send_all(&c.local_ip, c.remote, alloc::vec![reset]);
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
        super::wake_key(c.id); // 보내기 버퍼에 자리가 났어요.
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
                super::wake_key(c.id);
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
        super::wake_key(c.id);
    }
    if need_ack {
        out.push(c.segment(c.snd_nxt, ACK, &[]));
    }
    c.output(now, &mut out);
    send_all(&c.local_ip, c.remote, out);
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

// ---------------------------------------------------------------------------
// 타이머와 정리(net 태스크가 틱마다)
// ---------------------------------------------------------------------------

/// 재전송 타이머와 정리. net 태스크가 틱마다 불러요. 표의 칸을 하나씩 돌며, 칸 락은 목록을 복사할 때만 잡아요.
pub fn poll(now: u64) {
    if CONNS.load(Ordering::Relaxed) == 0 {
        NEXT_TIMER.store(u64::MAX, Ordering::Relaxed);
        return;
    }
    // 처음에 "없음"으로 두고 끝에 계산한 값과 작은 쪽을 남겨요. 그 사이 누가 0(곧 다시)으로 바꾸면 0이 남아요.
    NEXT_TIMER.store(u64::MAX, Ordering::Relaxed);
    let mut next = u64::MAX;
    for b in HASH.iter() {
        let list: Vec<ConnRef> = {
            let b = b.lock();
            if b.is_empty() {
                continue;
            }
            b.clone()
        };
        let mut dead = Vec::new();
        for cell in list.iter() {
            let mut c = cell.conn.lock();
            retransmit(&mut c, now);
            if c.retransmit_at != 0 {
                next = next.min(c.retransmit_at);
            }
            if c.closed_by_app && c.state != State::Closed {
                next = next.min(c.closed_at + LINGER_TICKS);
            }
            // 다 끝났고 앱도 닫은 연결, 또는 앱이 닫은 지 오래된 연결을 치워요.
            // (12단계) accept되기 전에 끝나 버린 서버 쪽 연결도요.
            let unaccepted = !cell.client && !c.accepted;
            let done_by_app = c.closed_by_app && (c.state == State::Closed || now > c.closed_at + LINGER_TICKS);
            if done_by_app || (unaccepted && c.state == State::Closed) {
                dead.push(cell.clone());
            }
        }
        for cell in dead {
            remove(&cell);
        }
    }
    NEXT_TIMER.fetch_min(next, Ordering::Relaxed);
}

/// 연결 하나의 재전송 시각이 지났으면 다시 보내요.
fn retransmit(c: &mut Conn, now: u64) {
    if c.retransmit_at == 0 || now < c.retransmit_at || c.state == State::Closed {
        return;
    }
    if c.retries >= MAX_RETRIES {
        crate::serial_println!("[tcp] {}:{} 응답 없음, 연결을 포기해요", wire::AddrFmt(c.remote), c.remote_port);
        c.fail(SysError::TimedOut, now);
        super::wake_key(c.id);
        return;
    }
    // ACK가 안 왔어요: 간격을 두 배로 늘리고, ACK 받은 곳부터 다시 보내요(go-back-N).
    c.retries += 1;
    c.retransmits += 1;
    RETRANSMITS.fetch_add(1, Ordering::Relaxed);
    c.rto = (c.rto * 2).min(6400);
    c.retransmit_at = now + c.rto;
    let mut out = Vec::new();
    if c.state == State::SynSent {
        out.push(c.segment(c.iss, SYN, &[]));
    } else if c.state == State::SynReceived {
        out.push(c.segment(c.iss, SYN | ACK, &[]));
    } else {
        c.sent = 0;
        c.snd_nxt = c.snd_una;
        if c.fin_sent {
            c.fin_sent = false;
        }
        c.output(now, &mut out);
    }
    send_all(&c.local_ip, c.remote, out);
}

/// 주인 프로세스가 닫지 않고 끝나 버린 연결: RST를 보내 상대에게 알리고 치워요.
/// 주인이 살아 있는지 보는 일(스케줄러 락)은 연결 락을 놓고 해요.
pub fn close_orphans() {
    let mut candidates: Vec<(ConnRef, u64)> = Vec::new();
    for b in HASH.iter() {
        let list: Vec<ConnRef> = b.lock().clone();
        for cell in list {
            let owner = {
                let c = cell.conn.lock();
                if c.closed_by_app {
                    continue;
                }
                c.owner
            };
            candidates.push((cell, owner));
        }
    }
    let now = now_ticks();
    for (cell, owner) in candidates {
        if crate::scheduler::task_alive(owner) {
            continue;
        }
        let mut c = cell.conn.lock();
        if c.closed_by_app {
            continue;
        }
        if matches!(c.state, State::SynReceived) {
            c.state = State::Closed;
        }
        reset_and_close(&mut c, now);
    }
}

/// (19단계) listen 중인 (소켓 번호, 포트) 목록. /proc/net/tcp가 써요.
pub fn listeners() -> alloc::vec::Vec<(u32, u16, Fam, Addr)> {
    TABLE.lock().listeners.iter().map(|l| (l.id, l.port, l.fam, l.addr)).collect()
}

/// (35단계) 소켓이 받는 주소 종류
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fam {
    /// AF_INET 소켓: IPv4만
    V4,
    /// AF_INET6 소켓: IPv6과 IPv4(::ffff:a.b.c.d로 보여요) 둘 다
    V6,
    /// AF_INET6 + IPV6_V6ONLY: IPv6만
    V6Only,
}

impl Fam {
    pub fn accepts(self, from: &Addr) -> bool {
        match self {
            Fam::V4 => wire::is_v4(from),
            Fam::V6 => true,
            Fam::V6Only => !wire::is_v4(from),
        }
    }

    /// 같은 포트를 함께 쓸 수 없나요? IPv4와 "IPv6만"끼리만 함께 써요.
    pub fn clashes(self, other: Fam) -> bool {
        !matches!((self, other), (Fam::V4, Fam::V6Only) | (Fam::V6Only, Fam::V4))
    }
}
