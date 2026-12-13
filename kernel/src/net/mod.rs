//! 직접 만든 작은 네트워크 스택.
//!
//! 패킷은 층(layer)을 따라 올라가고 내려와요. 받은 이더넷 프레임 하나는 이렇게 풀려요.
//!
//!   [이더넷 헤더 14B | IPv4 헤더 20B | UDP 헤더 8B | 데이터 ...]
//!      누구 MAC에게      누구 IP에게      몇 번 포트로
//!
//!   e1000 드라이버 ──> ethernet (이 파일) ──┬─> arp.rs   (IP 주소 -> MAC 주소 알아내기)
//!                                          └─> ipv4 (이 파일) ──┬─> icmp.rs (ping)
//!                                                               ├─> udp.rs  ──> dhcp.rs (포트 68), 사용자 소켓
//!                                                               └─> tcp.rs  (작은 TCP 클라이언트)
//!
//! 보낼 때는 거꾸로 내려가요. 각 층은 자기 헤더를 앞에 붙여 아래 층에 넘겨요.
//!
//! 누가 실행하나요?
//!   - "net" 커널 태스크: 카드가 인터럽트를 보내면 깨어나서 받은 패킷을 모두 처리하고,
//!     타이머 일(ARP 재시도, DHCP 재시도, TCP 재전송, 주인 없는 소켓 정리)을 하고 다시 잠들어요.
//!   - 시스템 호출: 사용자 프로그램이 보내기(ping, UDP 보내기, TCP 연결)를 부탁하면 그 자리에서
//!     패킷을 만들어 보내고, 답을 기다려야 하면 잠들어요. net 태스크가 답을 넣고 깨워 줘요.
//! 스택의 모든 상태는 NET 락 하나 안에 있었어요(16단계까지).
//! (17단계) TCP는 NET 락 밖으로 나왔어요. 연결마다 락이 있고(tcp.rs), 연결 표는 64칸으로 나눠 칸마다
//! 잠가요. ARP 표, 루프백 줄, 카드의 보내기/받기 링도 각자 락이 있어요. 주소 설정은 원자 변수에도
//! 적어 둬서 락 없이 읽어요. 그래서 한 CPU가 연결 A를 처리하는 동안 다른 CPU가 연결 B를 처리할 수 있어요.
//! NET 락에는 UDP, ICMP(ping), DHCP와 설정만 남았어요. 락 순서는 docs/LOCKING.md에 있어요.

pub mod arp;
pub mod dhcp;
pub mod icmp;
pub mod tcp;
pub mod udp;
pub mod wire;

use crate::e1000::{NIC, NIC_RX};
use crate::interrupts::TICKS;
use crate::lock::IrqLock;
use crate::syscall::SysError;
use crate::{pic, scheduler, serial_println};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use wire::{be16, ip_at, Ipv4, Mac, BROADCAST_IP, BROADCAST_MAC, ZERO_IP};

/// 이더넷 헤더의 "다음은 무엇" 번호(EtherType)
pub const ETH_IPV4: u16 = 0x0800;
pub const ETH_ARP: u16 = 0x0806;
/// IPv4 헤더의 "다음은 무엇" 번호(프로토콜)
pub const PROTO_ICMP: u8 = 1;
pub const PROTO_TCP: u8 = 6;
pub const PROTO_UDP: u8 = 17;

/// 한 번에 보낼 수 있는 IP 패킷 크기(이더넷의 MTU)
pub const MTU: usize = 1500;

/// 주소를 어떻게 얻었는지
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum How {
    None,
    Dhcp,
    Static,
    /// DHCP가 끝내 답하지 않아서 미리 정해 둔 주소(FALLBACK_*)를 쓴 경우
    Fallback,
}

/// DHCP가 실패했을 때 쓰는 대비용 고정 주소. QEMU 사용자 네트워크(slirp)의 기본값과 같아요.
/// 다른 네트워크라면 셸에서 `ifconfig IP MASK GW`로 바꾸면 돼요.
pub const FALLBACK_IP: Ipv4 = [10, 0, 2, 15];
pub const FALLBACK_MASK: Ipv4 = [255, 255, 255, 0];
pub const FALLBACK_GATEWAY: Ipv4 = [10, 0, 2, 2];
pub const FALLBACK_DNS: Ipv4 = [10, 0, 2, 3];

/// 이 컴퓨터의 네트워크 설정
#[derive(Clone, Copy)]
pub struct Config {
    pub ip: Ipv4,
    pub mask: Ipv4,
    pub gateway: Ipv4,
    pub dns: Ipv4,
    pub how: How,
}

impl Config {
    /// dst가 같은 네트워크(서브넷)에 있나요? 있으면 직접 보내고, 없으면 게이트웨이에게 맡겨요.
    pub fn same_subnet(&self, dst: Ipv4) -> bool {
        (0..4).all(|i| dst[i] & self.mask[i] == self.ip[i] & self.mask[i])
    }

    /// 서브넷 브로드캐스트 주소(예: 10.0.2.255)
    pub fn subnet_broadcast(&self) -> Ipv4 {
        let mut b = [0; 4];
        for i in 0..4 {
            b[i] = self.ip[i] | !self.mask[i];
        }
        b
    }

    pub fn configured(&self) -> bool {
        self.ip != ZERO_IP
    }
}

/// 층마다 센 숫자(ifconfig에 보여요). (17단계) 락 없이 세려고 원자 변수예요.
pub struct Stats {
    pub arp_in: AtomicU64,
    pub icmp_in: AtomicU64,
    pub udp_in: AtomicU64,
    pub tcp_in: AtomicU64,
    pub dropped: AtomicU64,
}

pub static STATS: Stats = Stats {
    arp_in: AtomicU64::new(0),
    icmp_in: AtomicU64::new(0),
    udp_in: AtomicU64::new(0),
    tcp_in: AtomicU64::new(0),
    dropped: AtomicU64::new(0),
};

/// 버린 패킷 하나 세기
pub fn dropped() {
    STATS.dropped.fetch_add(1, Ordering::Relaxed);
}

// ---------------------------------------------------------------------------
// (17단계) 락 없이 읽는 설정: 내 MAC, IP, 마스크, 게이트웨이, DNS
// ---------------------------------------------------------------------------

static MAC_BITS: AtomicU64 = AtomicU64::new(0);
static CFG_IP: AtomicU32 = AtomicU32::new(0);
static CFG_MASK: AtomicU32 = AtomicU32::new(0);
static CFG_GATEWAY: AtomicU32 = AtomicU32::new(0);
static CFG_DNS: AtomicU32 = AtomicU32::new(0);
static CFG_HOW: AtomicU8 = AtomicU8::new(0);
static IP_ID: AtomicU32 = AtomicU32::new(0);
static SOCKET_ID: AtomicU32 = AtomicU32::new(0);

pub fn mac() -> Mac {
    let b = MAC_BITS.load(Ordering::Relaxed).to_le_bytes();
    [b[0], b[1], b[2], b[3], b[4], b[5]]
}

/// 지금 설정(락 없이). 설정이 바뀌는 순간에 읽으면 잠깐 옛 값과 새 값이 섞일 수 있지만,
/// 설정은 DHCP나 ifconfig 때만 바뀌고 그때 오가던 패킷은 어차피 다시 보내져요.
pub fn config() -> Config {
    Config {
        ip: wire::u32_to_ip(CFG_IP.load(Ordering::Acquire)),
        mask: wire::u32_to_ip(CFG_MASK.load(Ordering::Acquire)),
        gateway: wire::u32_to_ip(CFG_GATEWAY.load(Ordering::Acquire)),
        dns: wire::u32_to_ip(CFG_DNS.load(Ordering::Acquire)),
        how: match CFG_HOW.load(Ordering::Acquire) {
            1 => How::Dhcp,
            2 => How::Static,
            3 => How::Fallback,
            _ => How::None,
        },
    }
}

/// NET 락 안의 설정을 원자 변수에 옮겨 적어요(NET 락을 놓기 전에 불러요).
fn publish(c: &Config) {
    CFG_MASK.store(wire::ip_to_u32(c.mask), Ordering::Release);
    CFG_GATEWAY.store(wire::ip_to_u32(c.gateway), Ordering::Release);
    CFG_DNS.store(wire::ip_to_u32(c.dns), Ordering::Release);
    CFG_HOW.store(match c.how { How::None => 0, How::Dhcp => 1, How::Static => 2, How::Fallback => 3 }, Ordering::Release);
    CFG_IP.store(wire::ip_to_u32(c.ip), Ordering::Release);
    STATUS_IP.store(wire::ip_to_u32(c.ip), Ordering::Relaxed);
}

/// 새 소켓/연결 번호
pub fn alloc_socket_id() -> u32 {
    SOCKET_ID.fetch_add(1, Ordering::Relaxed) + 1
}

/// 이 곳으로 보낼 때 쓸 내 주소(127.x면 그 주소 그대로)
pub fn source_ip(dst: Ipv4) -> Ipv4 {
    if dst[0] == 127 { dst } else { config().ip }
}

pub struct Stack {
    pub mac: Mac,
    pub config: Config,
    pub icmp: icmp::Icmp,
    pub udp: udp::Udp,
    pub dhcp: dhcp::Dhcp,
    next_port: u16,
    last_cleanup: u64,
}

pub static NET_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("net", crate::lock::rank::NET);
pub static NET: IrqLock<Option<Stack>> = IrqLock::named(&NET_CLASS, None);

/// (17단계) 자기 자신(내 IP, 127.x)에게 보낸 패킷. 카드로 내보내지 않고 net 태스크가 받은 것처럼 처리해요.
/// 이더넷 헤더 자리(14바이트)까지 든 프레임 모양이에요.
pub static LOOPBACK_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("loopback", crate::lock::rank::LOOPBACK);
static LOOPBACK: IrqLock<Vec<Vec<u8>>> = IrqLock::named(&LOOPBACK_CLASS, Vec::new());

/// 소켓에 뭔가 도착해서 기다리던 프로세스를 깨워야 하나요? (락을 놓은 뒤에 깨우려고 표시만 해 둬요)
/// 상태 표시줄에 보일 지금 주소(인터럽트 안에서 락 없이 읽으려고 따로 적어 둬요)
pub static STATUS_IP: AtomicU32 = AtomicU32::new(0);
/// (17단계) net 태스크가 이번 바퀴를 마치면 깨울 소켓 비트들(key_bit). !0이면 네트워크를 기다리는 모두.
static WAKE_MASK: AtomicU64 = AtomicU64::new(0);
/// 카드가 인터럽트를 쓰나요? 아니면 net 태스크가 틱마다 확인해요(폴링).
static USE_IRQ: AtomicBool = AtomicBool::new(false);
/// TSC(CPU 시계)가 1마이크로초에 몇 번 똑딱이는지. ping 시간을 재는 데 써요.
static TSC_PER_US: AtomicU64 = AtomicU64::new(1);

pub fn now_ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

/// 밀리초를 타이머 틱(10 ms)으로. 올림해요.
pub fn ms_to_ticks(ms: u64) -> u64 {
    ms.div_ceil(1000 / pic::TIMER_HZ as u64)
}

/// CPU의 타임스탬프 카운터. 켜진 뒤로 CPU 시계가 몇 번 똑딱였는지예요. 아주 잘게 시간을 잴 수 있어요.
pub fn rdtsc() -> u64 {
    unsafe { core::arch::x86_64::_rdtsc() }
}

pub fn tsc_to_us(cycles: u64) -> u64 {
    cycles / TSC_PER_US.load(Ordering::Relaxed).max(1)
}

/// 타이머(10 ms 틱)로 TSC의 빠르기를 재요. 틱 경계에서 시작해서 5틱(50 ms) 동안 센 값으로 나눠요.
pub fn calibrate_tsc() {
    let wait_tick = |t: u64| {
        while now_ticks() < t {
            unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
        }
    };
    let start_tick = now_ticks() + 1;
    wait_tick(start_tick);
    let start = rdtsc();
    wait_tick(start_tick + 5);
    let cycles = rdtsc() - start;
    TSC_PER_US.store((cycles / 50_000).max(1), Ordering::Relaxed);
}

impl Stack {
    /// (12단계) 이 곳으로 보낼 때 쓸 내 주소. 127.x(루프백)로 보낼 땐 그 주소 그대로,
    /// 아니면 DHCP로 받은 내 IP예요. TCP/UDP 체크섬의 "가짜 헤더"에도 같은 주소가 들어가야 해요.
    pub fn source_ip(&self, dst: Ipv4) -> Ipv4 {
        if dst[0] == 127 { dst } else { self.config.ip }
    }

    pub fn alloc_socket_id(&mut self) -> u32 {
        alloc_socket_id()
    }

    /// 비어 있는 임시 포트 하나(49152~65535). 사용자가 포트 0을 달라고 할 때 써요.
    pub fn alloc_port(&mut self) -> u16 {
        loop {
            self.next_port = if self.next_port >= 65535 { 49152 } else { self.next_port + 1 };
            let port = self.next_port;
            if !self.udp.port_in_use(port) && !tcp::port_in_use(port) {
                return port;
            }
        }
    }

    /// IP 패킷으로 보내요. (17단계) 실제 일은 NET 락이 필요 없는 ip_out이 해요.
    /// 다만 설정은 이 스택의 것(DHCP 도중일 수 있어요)을 써요.
    pub fn send_ip(&mut self, dst: Ipv4, protocol: u8, payload: &[u8]) -> Result<(), SysError> {
        ip_out_with(&self.config, dst, protocol, payload)
    }

    /// 시간이 지나야 하는 일들(UDP/DHCP 쪽). net 태스크가 틱마다 불러요.
    fn poll(&mut self, now: u64) {
        dhcp::poll(self, now);
        // 1초마다: 끝난 프로세스가 닫지 않고 남긴 소켓을 치워요(Ctrl+C로 끝난 경우 등).
        if now >= self.last_cleanup + 100 {
            self.last_cleanup = now;
            self.udp.sockets.retain(|s| scheduler::task_alive(s.owner));
        }
    }
}

// ---------------------------------------------------------------------------
// 이더넷 층 (17단계: NET 락 없이)
// ---------------------------------------------------------------------------

/// 이더넷 프레임으로 감싸서 카드로 보내요.
///   [도착지 MAC 6B | 출발지 MAC 6B | EtherType 2B | 내용]
pub fn send_frame(dst: Mac, ethertype: u16, payload: &[u8]) {
    let mut frame = Vec::with_capacity(14 + payload.len());
    frame.extend_from_slice(&[0; 14]);
    frame.extend_from_slice(payload);
    send_ready_frame(dst, ethertype, &mut frame);
}

/// 앞 14바이트를 비워 둔 프레임에 이더넷 헤더를 채워서 보내요.
/// 보내기 링에 넣기만 하고, 카드에 알리기는 flush_tx(문 두드리기)가 락 밖에서 해요.
fn send_ready_frame(dst: Mac, ethertype: u16, frame: &mut [u8]) {
    frame[0..6].copy_from_slice(&dst);
    frame[6..12].copy_from_slice(&mac());
    frame[12..14].copy_from_slice(&ethertype.to_be_bytes());
    let ring_now = match NIC.lock().as_mut() {
        Some(nic) => nic.transmit(frame).1,
        None => false,
    };
    if ring_now {
        crate::e1000::doorbell();
    }
}

/// 받은 이더넷 프레임 하나를 처리해요.
fn handle_frame(frame: &[u8]) {
    if frame.len() < 14 {
        dropped();
        return;
    }
    let payload = &frame[14..];
    match be16(frame, 12) {
        ETH_ARP => arp::receive(payload),
        ETH_IPV4 => receive_ip(true, payload),
        _ => dropped(), // IPv6 같은 건 모르니 버려요.
    }
}

// ---------------------------------------------------------------------------
// IPv4 층
// ---------------------------------------------------------------------------

/// IPv4 헤더(20바이트, 옵션 없음)를 붙여 dst로 보내요. (17단계) NET 락이 필요 없어요.
///
///   0      버전 4 + 헤더 길이 5(x4바이트) = 0x45
///   1      서비스 종류(안 씀)
///   2~3    전체 길이
///   4~5    식별 번호(조각 맞추기용)
///   6~7    플래그(DF = 조각내지 마세요) + 조각 위치
///   8      TTL: 라우터를 지날 때마다 1씩 줄고 0이 되면 버려져요(빙빙 도는 패킷 막기)
///   9      프로토콜(ICMP 1, TCP 6, UDP 17)
///   10~11  헤더 체크섬
///   12~15  출발지 IP,  16~19 도착지 IP
pub fn ip_out(dst: Ipv4, protocol: u8, payload: &[u8]) -> Result<(), SysError> {
    ip_out_with(&config(), dst, protocol, payload)
}

fn ip_out_with(config: &Config, dst: Ipv4, protocol: u8, payload: &[u8]) -> Result<(), SysError> {
    if 20 + payload.len() > MTU {
        return Err(SysError::Invalid);
    }
    // 이더넷 헤더 자리(14바이트)를 미리 비워 두고 만들어요. 그러면 복사를 한 번 덜 해요.
    let mut frame = Vec::with_capacity(14 + 20 + payload.len());
    frame.extend_from_slice(&[0; 14]);
    frame.extend_from_slice(&[0x45, 0]);
    wire::push16(&mut frame, (20 + payload.len()) as u16);
    let id = IP_ID.fetch_add(1, Ordering::Relaxed) as u16;
    wire::push16(&mut frame, id);
    wire::push16(&mut frame, 0x4000); // DF
    frame.extend_from_slice(&[64, protocol, 0, 0]);
    let src = if dst[0] == 127 { dst } else { config.ip };
    frame.extend_from_slice(&src);
    frame.extend_from_slice(&dst);
    let sum = wire::checksum(&frame[14..34], 0);
    wire::put16(&mut frame, 24, sum);
    frame.extend_from_slice(payload);
    route(config, dst, frame)
}

/// 다 만든 IP 패킷을 어느 MAC 주소로 보낼지 정해요(라우팅).
///   - 브로드캐스트 주소면 모두에게(ff:ff:ff:ff:ff:ff)
///   - 내 IP면 카드로 안 보내고 루프백(나에게 돌려주기)
///   - 같은 서브넷이면 그 컴퓨터에게 직접, 아니면 게이트웨이(라우터)에게
///   그 IP의 MAC 주소는 ARP로 알아내요. 아직 모르면 패킷을 잠깐 줄 세워 두고 ARP로 물어봐요.
fn route(config: &Config, dst: Ipv4, mut frame: Vec<u8>) -> Result<(), SysError> {
    if dst == BROADCAST_IP || (config.configured() && dst == config.subnet_broadcast()) {
        send_ready_frame(BROADCAST_MAC, ETH_IPV4, &mut frame);
        return Ok(());
    }
    if !config.configured() {
        return Err(SysError::NetUnreachable);
    }
    if dst == config.ip || dst[0] == 127 {
        LOOPBACK.lock().push(frame);
        kick();
        return Ok(());
    }
    let next_hop = if config.same_subnet(dst) {
        dst
    } else if config.gateway != ZERO_IP {
        config.gateway
    } else {
        return Err(SysError::NetUnreachable);
    };
    let known = arp::ARP.lock().lookup(next_hop);
    match known {
        Some(mac) => send_ready_frame(mac, ETH_IPV4, &mut frame),
        None => arp::queue_and_ask(next_hop, frame[14..].to_vec()),
    }
    Ok(())
}

/// 받은 IP 패킷을 확인하고 위층(ICMP/UDP/TCP)으로 넘겨요.
/// (17단계) TCP는 NET 락 없이, UDP와 ICMP는 NET 락을 잡고 처리해요.
fn receive_ip(from_wire: bool, data: &[u8]) {
    if data.len() < 20 || data[0] >> 4 != 4 {
        dropped();
        return;
    }
    let header_len = (data[0] & 0x0f) as usize * 4;
    let total_len = be16(data, 2) as usize;
    if header_len < 20 || total_len < header_len || total_len > data.len() {
        dropped();
        return;
    }
    // 헤더 체크섬: 체크섬 칸까지 포함해 더하면 0이 나와야 해요.
    if wire::checksum(&data[..header_len], 0) != 0 {
        dropped();
        return;
    }
    // 조각난 패킷(MF 플래그가 있거나 조각 위치가 0이 아님)은 다시 맞추지 않고 버려요.
    let fragment = be16(data, 6);
    if fragment & 0x2000 != 0 || fragment & 0x1fff != 0 {
        dropped();
        return;
    }
    let ttl = data[8];
    let protocol = data[9];
    let src = ip_at(data, 12);
    let dst = ip_at(data, 16);
    let config = config();
    let for_me = dst == config.ip
        // (12단계) 루프백(카드를 거치지 않은 패킷)이면 127.x도 내 주소예요.
        || (!from_wire && dst[0] == 127)
        || dst == BROADCAST_IP
        || (config.configured() && dst == config.subnet_broadcast())
        // 주소가 아직 없을 때(DHCP 중)는 내 MAC으로 온 UDP를 받아요. DHCP 답이 그렇게 오거든요.
        || (!config.configured() && protocol == PROTO_UDP);
    if !for_me {
        dropped();
        return;
    }
    let packet = &data[..total_len];
    let payload = &data[header_len..total_len];
    match protocol {
        PROTO_TCP => tcp::receive(src, dst, payload),
        PROTO_ICMP => {
            locked(|s| icmp::receive(s, src, dst, ttl, packet, payload));
        }
        PROTO_UDP => {
            locked(|s| udp::receive(s, src, dst, packet, payload));
        }
        _ => dropped(),
    }
}

/// NET 락을 잡고 f를 해요. 놓기 전에 바뀌었을지 모르는 설정을 원자 변수에도 적어요.
fn locked<R>(f: impl FnOnce(&mut Stack) -> R) -> Option<R> {
    let mut guard = NET.lock();
    let stack = guard.as_mut()?;
    let r = f(stack);
    publish(&stack.config);
    Some(r)
}

/// 소켓에 데이터가 도착했다고 표시해요. net 태스크가 락을 놓은 뒤 기다리던 프로세스를 깨워요.
pub fn wake_users() {
    WAKE_MASK.store(!0, Ordering::Relaxed);
}

/// (17단계) 소켓(연결·듣는 소켓) 번호를 깨우기 비트로. 번호가 차례로 늘어서 64개까지는 겹치지 않아요.
#[inline]
pub fn key_bit(id: u32) -> u64 {
    1u64 << (id % 64)
}

/// (17단계) 이 소켓을 기다리는 태스크만 깨워 달라고 표시해요(net 태스크가 이번 바퀴 끝에 깨워요).
pub fn wake_key(id: u32) {
    WAKE_MASK.fetch_or(key_bit(id), Ordering::Relaxed);
}

/// 스택을 잠깐 빌려 f를 실행해요. 카드가 없어 스택이 없으면 None.
/// (16단계) 그사이 보낼 프레임이 생겼으면 NET 락을 놓은 뒤 카드에 한 번에 알려요.
pub fn with_stack<R>(f: impl FnOnce(&mut Stack) -> R) -> Option<R> {
    let r = locked(f);
    flush_tx();
    r
}

/// 네트워크 카드가 있나요?
pub fn present() -> bool {
    MAC_BITS.load(Ordering::Relaxed) != 0
}

/// (16단계) 써 둔 보내기 프레임을 카드에 알려요. 락 밖에서 불러요: 카드 레지스터 쓰기는 가상 기계에서
/// 느린 일이라, 락을 쥔 채로 하면 다른 CPU가 그동안 그 락을 기다려요.
/// (17단계) 카드 락도 잡지 않아요(e1000::doorbell). 알릴 것이 없으면 원자 변수 두 개만 보고 끝나요.
pub fn flush_tx() {
    crate::e1000::doorbell();
}

/// (17단계) 시스템 호출 쪽에서 패킷을 링에 넣은 뒤 불러요. 바로 알려요. 이 CPU가 잠들 때까지 모아 두었더니
/// 바쁜 서버의 응답이 다음 틱까지 늦어져서 웹 서버가 느려졌어요(docs/LOCKING.md 7절).
#[inline]
pub fn tx_later() {
    crate::e1000::doorbell();
}

/// net 태스크를 깨워요(루프백 패킷이 생겼을 때, 시스템 호출이 무언가 보냈을 때).
pub fn kick() {
    scheduler::wake_net_task();
}

// ---------------------------------------------------------------------------
// 초기화와 net 태스크
// ---------------------------------------------------------------------------

/// 카드를 찾았으면 스택을 만들고, net 태스크를 띄우고, DHCP를 시작해요.
pub fn init() -> Result<(), &'static str> {
    let (mac, irq) = {
        let guard = NIC.lock();
        let nic = guard.as_ref().ok_or("no network card")?;
        (nic.mac, nic.irq)
    };
    calibrate_tsc();
    let mut bits = [0u8; 8];
    bits[..6].copy_from_slice(&mac);
    MAC_BITS.store(u64::from_le_bytes(bits), Ordering::Relaxed);
    IP_ID.store(rdtsc() as u32 & 0xffff, Ordering::Relaxed);
    *NET.lock() = Some(Stack {
        mac,
        config: Config { ip: ZERO_IP, mask: ZERO_IP, gateway: ZERO_IP, dns: ZERO_IP, how: How::None },
        icmp: icmp::Icmp::new(),
        udp: udp::Udp::new(),
        dhcp: dhcp::Dhcp::new(),
        next_port: 49152 + (rdtsc() % 1000) as u16,
        last_cleanup: 0,
    });
    // PCI 펌웨어가 정해 준 IRQ가 있으면 인터럽트를 써요. 없으면(0xFF) 폴링해요.
    if irq < 16 {
        crate::interrupts::set_nic_irq(irq);
        USE_IRQ.store(true, Ordering::Relaxed);
    }
    let id = scheduler::spawn_kernel("net", net_task, 0).ok_or("cannot start the net task")?;
    scheduler::set_net_task(id);
    start_dhcp();
    Ok(())
}

pub fn start_dhcp() {
    locked(|stack| dhcp::start(stack, now_ticks()));
    flush_tx();
}

pub fn uses_irq() -> bool {
    USE_IRQ.load(Ordering::Relaxed)
}

/// 받은 패킷을 한 번에 이만큼까지 꺼내요(받기 링 락을 한 번만 잡게).
const RX_BATCH: usize = 32;

/// net 커널 태스크: 받은 패킷 처리 -> 타이머 일 -> 잠들기, 를 끝없이 반복해요.
fn net_task(_: usize) {
    // (15단계) net 태스크는 큰 커널 잠금 없이 돌아요.
    crate::smp::bkl_release_all();
    serial_println!("[net] net 태스크 시작 (인터럽트 {})", if uses_irq() { "사용" } else { "없음, 폴링" });
    let mut last_poll = 0u64;
    let mut last_cleanup = 0u64;
    loop {
        // 1. 받은 패킷을 처리해요. 너무 많이 몰려와도 타이머 일을 굶기지 않게 한 번에 64개까지만.
        //    (17단계) 받기 링 락은 32개씩 한 번만 잡고, TCP는 NET 락 없이 연결 락만 잡고 처리해요.
        for _ in 0..2 {
            let frames = NIC_RX.lock().as_mut().map(|rx| rx.receive_batch(RX_BATCH)).unwrap_or_default();
            let n = frames.len();
            for frame in frames {
                handle_frame(&frame);
            }
            if n < RX_BATCH {
                break;
            }
        }
        // (16단계) 답으로 쓴 프레임을 한 번에 보내요.
        flush_tx();
        // 2. 루프백 패킷(나에게 보낸 것)
        let looped = core::mem::take(&mut *LOOPBACK.lock());
        for frame in looped {
            receive_ip(false, &frame[14..]);
        }
        flush_tx();
        // 3. 타이머 일(틱이 바뀌었을 때만: 재전송 시각은 틱 단위예요)
        let now = now_ticks();
        if now != last_poll {
            last_poll = now;
            arp::poll(now);
            tcp::poll(now);
            locked(|stack| stack.poll(now));
            if now >= last_cleanup + 100 {
                last_cleanup = now;
                tcp::close_orphans();
            }
            flush_tx();
        }
        // 4. 소켓에 뭔가 왔으면 기다리던 사용자 프로세스를 깨워요(락을 다 놓은 뒤에).
        let mask = WAKE_MASK.swap(0, Ordering::Relaxed);
        if mask != 0 {
            scheduler::wake_net_waiters(mask);
        }
        // 5. 잠들기: 인터럽트가 오거나 시간이 되면 깨요. 인터럽트를 쓰면 0.1초, 폴링이면 한 틱(10 ms)마다.
        //    "확인하고 잠들기"는 인터럽트를 끈 채로 해야 깨우기를 놓치지 않아요(스케줄러가 해 줘요).
        //    (17단계) TCP 재전송·정리 시각이 그 전이면 그때 깨요.
        let next = tcp::next_timer();
        let timeout = if !uses_irq() { 1 } else if next == u64::MAX { 10 } else { next.saturating_sub(now_ticks()).clamp(1, 10) };
        scheduler::wait_for_nic(now_ticks() + timeout, || {
            !LOOPBACK.lock().is_empty() || NIC_RX.lock().as_ref().is_some_and(|rx| rx.has_packet())
        });
    }
}

/// 카드의 인터럽트 처리 함수(interrupts.rs)가 불러요. 인터럽트는 꺼져 있어요.
/// (17단계) 락 없이 ICR만 읽어요.
pub fn on_interrupt() {
    crate::e1000::take_interrupt_cause(); // 읽어야 카드가 인터럽트 선을 내려요.
}

/// 사용자 프로세스가 net 일을 기다릴 때 쓰는 도우미(NET 락 안의 것: UDP, ping, DHCP).
/// check가 Some을 돌려주면 그 값으로 끝, 아니면 deadline(틱)까지 잠들었다가 다시 확인해요.
/// deadline이 u64::MAX면 끝없이 기다려요(Ctrl+C로만 끝나요).
pub fn wait_until<T>(deadline: u64, mut check: impl FnMut(&mut Stack) -> Option<Result<T, SysError>>) -> Result<T, SysError> {
    wait_cond(deadline, || match locked(|s| check(s)) {
        None => Some(Err(SysError::NoDevice)),
        Some(r) => r,
    })
}

/// (17단계) 락 없이 쓰는 기다리기 도우미(TCP는 연결 락만 잡아요). check가 알아서 필요한 락을 잡아요.
pub fn wait_cond<T>(deadline: u64, check: impl FnMut() -> Option<Result<T, SysError>>) -> Result<T, SysError> {
    wait_cond_mask(deadline, !0, check)
}

/// (17단계) wait_cond와 같지만, mask(key_bit들)에 해당하는 소켓에 일이 생겼을 때만 깨요.
pub fn wait_cond_mask<T>(deadline: u64, mask: u64, mut check: impl FnMut() -> Option<Result<T, SysError>>) -> Result<T, SysError> {
    loop {
        // (15단계) 확인하기 전에 POLL_SEQ를 읽어 둬요. 확인과 잠들기 사이에 net 태스크가 다른 CPU에서
        // 일을 끝내고 깨우면 POLL_SEQ가 바뀌어 있어서 잠들지 않아요.
        let seq = crate::scheduler::poll_seq();
        let done = check();
        if let Some(result) = done {
            return result;
        }
        if now_ticks() >= deadline {
            return Err(SysError::TimedOut);
        }
        // (12단계) 처리할 시그널이 왔으면 기다리기를 그만둬요(EINTR).
        if crate::scheduler::signal_pending() {
            return Err(SysError::Interrupted);
        }
        scheduler::wait_for_net_mask(deadline, seq, mask);
    }
}

/// 사람이 읽을 수 있는 시간(ms)을 마감 틱으로. 0이면 끝없이.
pub fn deadline_from_ms(ms: u64) -> u64 {
    if ms == 0 { u64::MAX } else { now_ticks() + ms_to_ticks(ms) }
}
