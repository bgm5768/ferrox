//! DHCP 클라이언트: 네트워크에 "제 주소 하나 주세요"라고 부탁해서 IP 주소를 받아요.
//!
//! 처음엔 내 IP가 없어서(0.0.0.0) 모두에게(255.255.255.255) 물어요. 네 번 주고받아요.
//!
//!   나 -> 모두    DISCOVER  "주소 줄 수 있는 서버 있어요?"
//!   서버 -> 나    OFFER     "10.0.2.15 어때요? 게이트웨이는 10.0.2.2, DNS는 10.0.2.3"
//!   나 -> 모두    REQUEST   "그 서버가 준 10.0.2.15를 쓸게요"   (다른 서버들도 듣고 "안 뽑혔구나" 알아요)
//!   서버 -> 나    ACK       "좋아요, 하루 동안 쓰세요"
//!
//! QEMU의 사용자 네트워크(slirp)에는 DHCP 서버가 들어 있어서 늘 10.0.2.15를 줘요.
//!
//! 메시지는 UDP 68번(클라이언트) <-> 67번(서버)으로 오가고, 모양은 옛 BOOTP 형식(앞 236바이트)
//! 뒤에 "마법 쿠키" 4바이트와 옵션(번호, 길이, 값)을 붙인 거예요.
//!   0 op(1 요청, 2 응답) | 1 하드웨어 종류 | 2 MAC 길이 | 3 hops | 4~7 xid(대화 번호)
//!   8~9 secs | 10~11 flags | 12 ciaddr | 16 yiaddr("당신 주소") | 20 siaddr | 24 giaddr
//!   28~43 chaddr(내 MAC) | 44~107 서버 이름 | 108~235 부트 파일 | 236~239 쿠키 | 240~ 옵션

use super::wire::{self, be32, ip_at, IpFmt, Ipv4, BROADCAST_IP, ZERO_IP};
use super::{rdtsc, How, Stack};
use crate::serial_println;
use alloc::vec::Vec;

pub const CLIENT_PORT: u16 = 68;
pub const SERVER_PORT: u16 = 67;

const MAGIC: [u8; 4] = [99, 130, 83, 99];
// 메시지 종류(옵션 53번의 값)
const DISCOVER: u8 = 1;
const OFFER: u8 = 2;
const REQUEST: u8 = 3;
const ACK: u8 = 5;
const NAK: u8 = 6;
// 옵션 번호
const OPT_PAD: u8 = 0;
const OPT_MASK: u8 = 1;
const OPT_ROUTER: u8 = 3;
const OPT_DNS: u8 = 6;
const OPT_REQUESTED_IP: u8 = 50;
const OPT_LEASE: u8 = 51;
const OPT_MSG_TYPE: u8 = 53;
const OPT_SERVER_ID: u8 = 54;
const OPT_PARAM_LIST: u8 = 55;
const OPT_END: u8 = 255;

/// 답이 없으면 2초 뒤 다시, 네 번까지
const RETRY_TICKS: u64 = 200;
const MAX_TRIES: u8 = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Off,
    /// DISCOVER를 보내고 OFFER를 기다려요.
    Selecting,
    /// REQUEST를 보내고 ACK를 기다려요.
    Requesting,
    /// 주소를 받았어요.
    Bound,
    /// 답이 없어서 포기했어요(셸에서 dhcp를 치면 다시 해요).
    Failed,
}

#[derive(Clone, Copy, Default)]
struct Offer {
    ip: Ipv4,
    server: Ipv4,
    mask: Ipv4,
    router: Ipv4,
    dns: Ipv4,
    lease_secs: u32,
}

pub struct Dhcp {
    pub state: State,
    xid: u32,
    tries: u8,
    /// (44단계 점검) 이번 시도에서 받은 거절(NAK) 수
    naks: u8,
    next_try: u64,
    offer: Offer,
    pub server: Ipv4,
    pub lease_secs: u32,
    pub bound_at: u64,
}

impl Dhcp {
    pub fn new() -> Dhcp {
        Dhcp { state: State::Off, xid: 0, tries: 0, naks: 0, next_try: 0, offer: Offer::default(), server: ZERO_IP, lease_secs: 0, bound_at: 0 }
    }

    /// (44단계 점검) 아직 주소를 부탁하는 중인가요?
    pub fn running(&self) -> bool {
        matches!(self.state, State::Selecting | State::Requesting)
    }
}

/// 처음부터 다시 시작해요. 지금 주소는 내려놓아요(새로 받을 때까지 주소 없음).
pub fn start(stack: &mut Stack, now: u64) {
    stack.config.ip = ZERO_IP;
    stack.config.how = How::None;
    super::arp::with(|a| a.clear());
    let d = &mut stack.dhcp;
    d.state = State::Selecting;
    d.xid = rdtsc() as u32 ^ 0x6d79_6f73; // 대화 번호: 답이 내 질문에 대한 것인지 구별해요.
    d.tries = 1;
    d.naks = 0;
    d.next_try = now + RETRY_TICKS;
    send(stack, DISCOVER);
}

/// (44단계 점검) 이 컴퓨터가 쓸 수 있는 주소인가요? 0.x, 127.x, 멀티캐스트, 브로드캐스트는 아니에요.
/// 서버가 이상한 주소를 주면 그 답은 못 들은 걸로 해요. (0.0.0.0을 받아 적으면 "받았음"인데 주소가 없어서,
/// 다시 묻지도 않고 대비용 주소로 넘어가지도 않았어요.)
fn usable(ip: Ipv4) -> bool {
    ip[0] != 0 && ip[0] != 127 && ip[0] < 224
}

/// DISCOVER나 REQUEST를 만들어 보내요.
fn send(stack: &mut Stack, kind: u8) {
    let mut m = Vec::with_capacity(300);
    m.extend_from_slice(&[1, 1, 6, 0]); // 요청, 이더넷, MAC 6바이트, hops 0
    wire::push32(&mut m, stack.dhcp.xid);
    wire::push16(&mut m, 0); // secs
    wire::push16(&mut m, 0x8000); // flags: 답을 브로드캐스트로 달라고 해요(아직 내 IP가 없으니까요).
    m.resize(28, 0); // ciaddr, yiaddr, siaddr, giaddr = 0
    m.extend_from_slice(&stack.mac);
    m.resize(236, 0); // chaddr 나머지, 서버 이름, 부트 파일
    m.extend_from_slice(&MAGIC);
    m.extend_from_slice(&[OPT_MSG_TYPE, 1, kind]);
    if kind == REQUEST {
        let offer = stack.dhcp.offer;
        m.extend_from_slice(&[OPT_REQUESTED_IP, 4]);
        m.extend_from_slice(&offer.ip);
        m.extend_from_slice(&[OPT_SERVER_ID, 4]);
        m.extend_from_slice(&offer.server);
    }
    // 받고 싶은 정보: 서브넷 마스크, 게이트웨이, DNS 서버
    m.extend_from_slice(&[OPT_PARAM_LIST, 3, OPT_MASK, OPT_ROUTER, OPT_DNS]);
    m.push(OPT_END);
    m.resize(300, 0); // 옛 BOOTP 서버는 300바이트보다 짧은 메시지를 싫어해요.
    // 출발지 IP 0.0.0.0, 도착지 255.255.255.255 (send_ip는 지금 내 IP = 0을 출발지로 써요)
    let _ = super::udp::send_from(stack, CLIENT_PORT, wire::mapped(BROADCAST_IP), SERVER_PORT, &m);
}

/// (44단계) 처음 받은 주소를 부팅 기록에 한 번 찍었는지
static REPORTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// 받은 DHCP 메시지 처리
pub fn receive(stack: &mut Stack, m: &[u8]) {
    if m.len() < 240 || m[0] != 2 || be32(m, 4) != stack.dhcp.xid || m[28..34] != stack.mac || m[236..240] != MAGIC {
        return; // 남의 대화이거나 모양이 틀렸어요.
    }
    let mut offer = Offer { ip: ip_at(m, 16), lease_secs: 86400, ..Offer::default() };
    let mut kind = 0;
    // 옵션 읽기: [번호, 길이, 값...] 이 255(끝)까지 이어져요. 0은 길이 없는 채움 바이트예요.
    let mut i = 240;
    while i < m.len() {
        let code = m[i];
        if code == OPT_END {
            break;
        }
        if code == OPT_PAD {
            i += 1;
            continue;
        }
        let Some(&len) = m.get(i + 1) else { break };
        let len = len as usize;
        let Some(value) = m.get(i + 2..i + 2 + len) else { break };
        match code {
            OPT_MSG_TYPE if len >= 1 => kind = value[0],
            OPT_MASK if len >= 4 => offer.mask = ip_at(value, 0),
            OPT_ROUTER if len >= 4 => offer.router = ip_at(value, 0),
            OPT_DNS if len >= 4 => offer.dns = ip_at(value, 0),
            OPT_SERVER_ID if len >= 4 => offer.server = ip_at(value, 0),
            OPT_LEASE if len >= 4 => offer.lease_secs = be32(value, 0),
            _ => {}
        }
        i += 2 + len;
    }
    let now = super::now_ticks();
    match (stack.dhcp.state, kind) {
        (State::Selecting, OFFER) if usable(offer.ip) => {
            serial_println!("[dhcp] OFFER {} (서버 {})", IpFmt(offer.ip), IpFmt(offer.server));
            stack.dhcp.offer = offer;
            stack.dhcp.state = State::Requesting;
            stack.dhcp.tries = 1;
            stack.dhcp.next_try = now + RETRY_TICKS;
            send(stack, REQUEST);
        }
        (State::Requesting, ACK) if usable(offer.ip) => {
            let offered = stack.dhcp.offer;
            let mask = if offer.mask == ZERO_IP { offered.mask } else { offer.mask };
            stack.config.ip = offer.ip;
            stack.config.mask = if mask == ZERO_IP { [255, 255, 255, 0] } else { mask };
            stack.config.gateway = if offer.router == ZERO_IP { offered.router } else { offer.router };
            stack.config.dns = if offer.dns == ZERO_IP { offered.dns } else { offer.dns };
            stack.config.how = How::Dhcp;
            stack.dhcp.state = State::Bound;
            stack.dhcp.server = if offer.server == ZERO_IP { offered.server } else { offer.server };
            stack.dhcp.lease_secs = offer.lease_secs;
            stack.dhcp.bound_at = now;
            serial_println!(
                "[dhcp] ACK: 주소 {} 마스크 {} 게이트웨이 {} DNS {} (임대 {}초)",
                IpFmt(stack.config.ip),
                IpFmt(stack.config.mask),
                IpFmt(stack.config.gateway),
                IpFmt(stack.config.dns),
                offer.lease_secs
            );
            // (44단계) 부팅은 DHCP를 기다리지 않아요. 처음 주소를 받으면 예전에 부팅이 찍던 줄을 여기서 찍어요
            // (자동 시험이 이 줄을 봐요).
            if !REPORTED.swap(true, core::sync::atomic::Ordering::Relaxed) {
                serial_println!("[ok] DHCP: {}/{} gateway {} dns {} ({})", IpFmt(stack.config.ip), IpFmt(stack.config.mask),
                    IpFmt(stack.config.gateway), IpFmt(stack.config.dns), if super::uses_irq() { "interrupts" } else { "polling" });
            }
            super::wake_users();
        }
        (State::Requesting, NAK) => {
            // (44단계 점검) 첫 거절이면 바로, 그다음부터는 쉬었다가 처음부터 다시 해요. 늘 거절하는 서버와 쉬지 않고
            // 주고받지 않게요. 네 번 거절당하면 답이 없을 때처럼 포기해요.
            let d = &mut stack.dhcp;
            d.naks += 1;
            if d.naks >= MAX_TRIES {
                serial_println!("[dhcp] 서버가 계속 거절해요(NAK). 포기해요.");
                give_up(stack);
                return;
            }
            serial_println!("[dhcp] NAK: 처음부터 다시 해요");
            d.state = State::Selecting;
            d.xid = d.xid.wrapping_add(1); // 앞 대화의 늦은 답은 안 들어요.
            d.tries = 0;
            d.next_try = now + (d.naks as u64 - 1) * RETRY_TICKS; // DISCOVER는 poll이 보내요.
        }
        _ => {}
    }
}

/// 2초 동안 답이 없으면 다시 보내요. 네 번째도 없으면 포기해요.
pub fn poll(stack: &mut Stack, now: u64) {
    let d = &mut stack.dhcp;
    if !d.running() || now < d.next_try {
        return;
    }
    if d.tries >= MAX_TRIES {
        serial_println!("[dhcp] 서버가 답하지 않아요. 포기해요.");
        give_up(stack);
        return;
    }
    d.tries += 1;
    d.next_try = now + RETRY_TICKS;
    let kind = if d.state == State::Selecting { DISCOVER } else { REQUEST };
    send(stack, kind);
}

/// 포기해요. 주소가 하나도 없으면 대비용 고정 주소를 써요. 그래야 DHCP 서버가 없는 곳에서도
/// 바로 ping을 해 볼 수 있어요. (이미 주소가 있으면 그대로 둬요.)
fn give_up(stack: &mut Stack) {
    stack.dhcp.state = State::Failed;
    if stack.config.ip == ZERO_IP {
        stack.config.ip = super::FALLBACK_IP;
        stack.config.mask = super::FALLBACK_MASK;
        stack.config.gateway = super::FALLBACK_GATEWAY;
        stack.config.dns = super::FALLBACK_DNS;
        stack.config.how = How::Fallback;
        serial_println!("[dhcp] 대비용 고정 주소 {}를 써요.", IpFmt(super::FALLBACK_IP));
    }
    super::wake_users();
}
