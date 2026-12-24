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
pub mod ipv6;
pub mod tcp;
pub mod udp;
pub mod wire;

use crate::nic;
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
/// (35단계)
pub const ETH_IPV6: u16 = 0x86DD;
/// IPv4 헤더의 "다음은 무엇" 번호(프로토콜)
pub const PROTO_ICMP: u8 = 1;
pub const PROTO_TCP: u8 = 6;
pub const PROTO_UDP: u8 = 17;
/// (35단계) IPv6의 ICMP
pub const PROTO_ICMPV6: u8 = 58;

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

/// (35단계) TCP·UDP 모양 주소로: IPv4면 ::ffff:(내 IPv4), IPv6면 ipv6::source_for
pub fn source_addr(dst: &wire::Addr) -> wire::Addr {
    match wire::v4_of(dst) {
        Some(v4) => wire::mapped(source_ip(v4)),
        None => ipv6::source_for(dst),
    }
}

/// (35단계) bind할 수 있는 내 주소인가요? (127.x, 내 IPv4, ::1, 내 IPv6 주소)
pub fn is_local_addr(a: &wire::Addr) -> bool {
    match wire::v4_of(a) {
        Some(v4) => v4[0] == 127 || (present() && v4 == config().ip && config().configured()),
        None => ipv6::is_mine(a),
    }
}

/// (35단계) TCP가 쓰는 보내기: 주소가 IPv4 매핑이면 IPv4로, 아니면 IPv6로 내보내요.
pub fn ip_out_any(src: &wire::Addr, dst: wire::Addr, protocol: u8, payload: &[u8]) -> Result<(), SysError> {
    match wire::v4_of(&dst) {
        Some(v4) => ip_out(v4, protocol, payload),
        None => ipv6::out(src, &dst, protocol, payload),
    }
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

/// (22단계) 다른 곳(apic::calibrate)에서 잰 TSC 빠르기를 적어요.
pub fn set_tsc_per_us(per_us: u64) {
    TSC_PER_US.store(per_us.max(1), Ordering::Relaxed);
}

pub fn tsc_per_us() -> u64 {
    TSC_PER_US.load(Ordering::Relaxed)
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
pub(crate) fn send_ready_frame(dst: Mac, ethertype: u16, frame: &mut [u8]) {
    frame[0..6].copy_from_slice(&dst);
    frame[6..12].copy_from_slice(&mac());
    frame[12..14].copy_from_slice(&ethertype.to_be_bytes());
    nic::transmit(frame);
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
        // (35단계)
        ETH_IPV6 => ipv6::receive(true, payload),
        _ => dropped(),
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
    if !config.configured() && dst[0] != 127 {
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
    // (44단계 점검) 카드로 들어온 127.x는 가짜예요(루프백은 카드를 거치지 않아요).
    if from_wire && (src[0] == 127 || dst[0] == 127) {
        dropped();
        return;
    }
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
        PROTO_TCP => tcp::receive(wire::mapped(src), wire::mapped(dst), payload),
        PROTO_ICMP => {
            locked(|s| icmp::receive(s, src, dst, ttl, packet, payload));
        }
        PROTO_UDP => {
            locked(|s| udp::receive(s, wire::mapped(src), wire::mapped(dst), packet, payload));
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
    // (44단계 점검) 첫 DHCP가 끝났으면(주소를 받았거나, 포기하고 대비용 주소를 썼거나, 고정 주소로 바꿨거나) 기다리던 쪽을 깨워요.
    if FIRST_DHCP.load(Ordering::Relaxed) && (stack.config.configured() || !stack.dhcp.running()) {
        FIRST_DHCP.store(false, Ordering::Release);
        wake_users();
        kick();
    }
    Some(r)
}

/// (44단계 점검) 부팅 뒤 첫 DHCP가 아직 안 끝났나요? 부팅이 DHCP를 기다리지 않아서, 로그인하자마자(또는 서비스가 뜨자마자)
/// 네트워크를 쓰는 프로그램이 주소보다 먼저 올 수 있어요. 그동안만 wait_first_address가 잠깐 기다려 줘요.
static FIRST_DHCP: AtomicBool = AtomicBool::new(false);
/// 첫 DHCP를 시작한 틱. 기다리는 한도를 여기서부터 세요(그래서 여러 번 불러도 다 더한 시간이 한도를 못 넘어요).
static FIRST_DHCP_AT: AtomicU64 = AtomicU64::new(0);
/// 기다리는 한도: DHCP가 포기할 때까지(DISCOVER 8초 + REQUEST 8초). 보통은 그 전에 FIRST_DHCP가 꺼져서 깨어나요.
const FIRST_WAIT_TICKS: u64 = 17 * pic::TIMER_HZ as u64;

/// (44단계 점검) dst로 보내려면 첫 DHCP가 끝나기를 기다려야 하나요? 루프백, IPv6, 브로드캐스트(DHCP 프로그램이 써요)는 아니에요.
pub fn needs_first_address(dst: &wire::Addr) -> bool {
    FIRST_DHCP.load(Ordering::Acquire) && matches!(wire::v4_of(dst), Some(v4) if v4[0] != 127 && v4 != BROADCAST_IP)
}

/// (44단계 점검) needs_first_address면 첫 DHCP가 끝날 때까지 잠들어요. 락을 쥐지 않고 불러요. 정책 검사는 부르기 전에 끝내요.
/// 논블로킹 소켓도 똑같이 기다려요: musl의 이름 찾기와 curl의 connect가 논블로킹이라, 안 기다리면 부팅 직후에 실패해요
/// (musl은 ENETUNREACH를 못 본 척하고 5초를 헛돌아요). 부팅 뒤 한 번뿐이라 이벤트 고리가 잠깐 멈추는 쪽이 나아요.
/// timeout(틱, 0이면 없음)은 부른 쪽의 한도(SO_SNDTIMEO 등)예요. 한도가 지나면 그냥 돌아가고, 그다음 보내기가 ENETUNREACH를 줘요.
/// 시그널이 오면 Interrupted.
pub fn wait_first_address(dst: &wire::Addr, timeout: u64) -> Result<(), SysError> {
    if !needs_first_address(dst) {
        return Ok(());
    }
    let mut deadline = FIRST_DHCP_AT.load(Ordering::Relaxed) + FIRST_WAIT_TICKS;
    if timeout != 0 {
        deadline = deadline.min(now_ticks().saturating_add(timeout));
    }
    match wait_cond(deadline, || (!FIRST_DHCP.load(Ordering::Acquire)).then_some(Ok(()))) {
        Err(SysError::TimedOut) => Ok(()),
        r => r,
    }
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

/// (23단계) 스택이 켜졌나요? 카드가 없어도 127.0.0.1용 스택은 켜져요.
pub fn stack_up() -> bool {
    STACK_UP.load(Ordering::Relaxed)
}

static STACK_UP: AtomicBool = AtomicBool::new(false);

/// (16단계) 써 둔 보내기 프레임을 카드에 알려요. 락 밖에서 불러요: 카드 레지스터 쓰기는 가상 기계에서
/// 느린 일이라, 락을 쥔 채로 하면 다른 CPU가 그동안 그 락을 기다려요.
/// (17단계) 카드 락도 잡지 않아요(e1000::doorbell). 알릴 것이 없으면 원자 변수 두 개만 보고 끝나요.
pub fn flush_tx() {
    nic::doorbell();
}

/// (17단계) 시스템 호출 쪽에서 패킷을 링에 넣은 뒤 불러요. 바로 알려요. 이 CPU가 잠들 때까지 모아 두었더니
/// 바쁜 서버의 응답이 다음 틱까지 늦어져서 웹 서버가 느려졌어요(docs/LOCKING.md 7절).
#[inline]
pub fn tx_later() {
    nic::doorbell();
}

/// net 태스크를 깨워요(루프백 패킷이 생겼을 때, 시스템 호출이 무언가 보냈을 때).
pub fn kick() {
    scheduler::wake_net_task();
}

// ---------------------------------------------------------------------------
// 초기화와 net 태스크
// ---------------------------------------------------------------------------

/// 카드를 찾았으면 스택을 만들고, net 태스크를 띄우고, DHCP를 시작해요.
/// (23단계) 카드가 없으면(네트워크 없는 microVM) 127.0.0.1만 쓰는 스택을 만들어요. 서비스들이 서로 이야기할 수 있게요.
pub fn init() -> Result<(), &'static str> {
    let card = nic::mac();
    let mac = card.unwrap_or([0; 6]);
    // (22단계) 로컬 APIC를 재면서 TSC도 이미 쟀으면 다시 기다리지 않아요(부팅이 50 ms 빨라져요).
    if TSC_PER_US.load(Ordering::Relaxed) <= 1 {
        calibrate_tsc();
    }
    let mut bits = [0u8; 8];
    bits[..6].copy_from_slice(&mac);
    MAC_BITS.store(u64::from_le_bytes(bits), Ordering::Relaxed);
    IP_ID.store(rdtsc() as u32 & 0xffff, Ordering::Relaxed);
    *NET.lock() = Some(Stack {
        mac,
        config: if card.is_some() {
            Config { ip: ZERO_IP, mask: ZERO_IP, gateway: ZERO_IP, dns: ZERO_IP, how: How::None }
        } else {
            Config { ip: [127, 0, 0, 1], mask: [255, 0, 0, 0], gateway: ZERO_IP, dns: ZERO_IP, how: How::Static }
        },
        icmp: icmp::Icmp::new(),
        udp: udp::Udp::new(),
        dhcp: dhcp::Dhcp::new(),
        next_port: 49152 + (rdtsc() % 1000) as u16,
        last_cleanup: 0,
    });
    // e1000: PCI 펌웨어가 정해 준 IRQ가 있으면 인터럽트를 써요. 없으면(0xFF) 폴링해요.
    // (18단계) virtio-net: 로컬 APIC를 켠 뒤(CPU를 다 깨운 뒤) start_msix가 MSI-X를 켜요. 그때까지는 폴링해요.
    if let Some(irq) = nic::legacy_irq() {
        crate::interrupts::set_nic_irq(irq);
        USE_IRQ.store(true, Ordering::Relaxed);
    }
    // (23단계) 명령줄에 리눅스식 `ip=주소::게이트웨이:마스크::장치:off[:DNS]`가 있으면 DHCP 없이 그 주소를 써요.
    // Firecracker에는 DHCP 서버가 없어서 호스트가 이렇게 알려 줘요.
    let fixed = if card.is_some() { cmdline_ip(crate::pvh::cmdline()) } else { None };
    if let Some(c) = fixed {
        locked(|s| s.config = c);
        serial_println!("[net] 명령줄 ip=: 고정 주소 {}/{} 게이트웨이 {} DNS {}",
            wire::IpFmt(c.ip), wire::IpFmt(c.mask), wire::IpFmt(c.gateway), wire::IpFmt(c.dns));
    }
    // (35단계) IPv6 링크 로컬 주소(MAC에서 만들어요). 카드가 있으면 라우터에게 물어(RS) 전역 주소도 얻어요.
    ipv6::init(card);
    let id = scheduler::spawn_kernel("net", net_task, 0).ok_or("cannot start the net task")?;
    scheduler::set_net_task(id);
    STACK_UP.store(true, Ordering::Relaxed);
    if card.is_some() && fixed.is_none() {
        start_dhcp();
    }
    Ok(())
}

fn parse_ip(s: &str) -> Option<Ipv4> {
    let mut ip = [0u8; 4];
    let mut parts = s.split('.');
    for b in ip.iter_mut() {
        *b = parts.next()?.parse().ok()?;
    }
    if parts.next().is_some() { None } else { Some(ip) }
}

/// (23단계) `ip=<내 주소>:<서버>:<게이트웨이>:<마스크>:<이름>:<장치>:<자동 설정>:<DNS0>`(리눅스 nfsroot 형식).
/// 내 주소가 있고 자동 설정이 off/none(또는 비어 있음)일 때만 고정 주소로 써요. `ip=dhcp`면 None(DHCP).
pub fn cmdline_ip(cmdline: &str) -> Option<Config> {
    let spec = cmdline.split_ascii_whitespace().find_map(|w| w.strip_prefix("ip="))?;
    let f: Vec<&str> = spec.split(':').collect();
    let ip = parse_ip(f.first()?)?;
    if ip == ZERO_IP || ip[0] == 127 || ip[0] >= 224 {
        return None;
    }
    let field = |i: usize| f.get(i).copied().unwrap_or("");
    if !matches!(field(6), "" | "off" | "none" | "static") {
        return None;
    }
    let gateway = parse_ip(field(2)).unwrap_or(ZERO_IP);
    let mask = parse_ip(field(3)).unwrap_or(match ip[0] {
        0..=127 => [255, 0, 0, 0],
        128..=191 => [255, 255, 0, 0],
        _ => [255, 255, 255, 0],
    });
    let dns = parse_ip(field(7)).unwrap_or(ZERO_IP);
    Some(Config { ip, mask, gateway, dns, how: How::Static })
}

pub fn start_dhcp() {
    locked(|stack| {
        let now = now_ticks();
        dhcp::start(stack, now);
        FIRST_DHCP_AT.store(now, Ordering::Relaxed);
        FIRST_DHCP.store(true, Ordering::Release);
    });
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
        // 1. 받은 패킷을 처리해요. 너무 많이 몰려와도 타이머 일을 굶기지 않게 한 줄에 한 번에 64개까지만.
        //    (17단계) 받기 링 락은 32개씩 한 번만 잡고, TCP는 NET 락 없이 연결 락만 잡고 처리해요.
        //    (18단계) virtio-net은 보통 인터럽트를 받은 CPU가 처리하고(rx_irq), net 태스크는 그 CPU가 다 못 한
        //    줄(RX_PENDING)과 인터럽트가 아직 없을 때(부팅 중)만 처리해요.
        for q in 0..nic::rx_queues() {
            // 먼저 RX_PENDING을 지워야 해요. (e1000처럼 net 태스크가 늘 비우는 경우에도 안 지우면 이 표시가 남아
            // 아래 "잠들기" 조건이 늘 참이 되고, net 태스크가 잠들지 않고 계속 돌아요.)
            let pending = RX_PENDING[q].swap(false, Ordering::AcqRel);
            if pending || task_handles_rx() {
                if rx_drain(q, 2 * RX_BATCH) {
                    RX_PENDING[q].store(true, Ordering::Release);
                }
            }
        }
        // (16단계) 답으로 쓴 프레임을 한 번에 보내요.
        flush_tx();
        // 2. 루프백 패킷(나에게 보낸 것)
        let looped = core::mem::take(&mut *LOOPBACK.lock());
        for frame in looped {
            // (35단계) IPv6 루프백 프레임은 EtherType 칸에 0x86DD를 적어 둬요(IPv4는 0).
            if be16(&frame, 12) == ETH_IPV6 {
                ipv6::receive(false, &frame[14..]);
            } else {
                receive_ip(false, &frame[14..]);
            }
        }
        flush_tx();
        // 3. 타이머 일(틱이 바뀌었을 때만: 재전송 시각은 틱 단위예요)
        let now = now_ticks();
        if now != last_poll {
            last_poll = now;
            arp::poll(now);
            ipv6::poll(now);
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
            !LOOPBACK.lock().is_empty()
                || (0..nic::rx_queues()).any(|q| RX_PENDING[q].load(Ordering::Acquire) || (task_handles_rx() && nic::has_packet(q)))
        });
    }
}

/// 카드의 인터럽트 처리 함수(interrupts.rs)가 불러요. 인터럽트는 꺼져 있어요.
/// (17단계) 락 없이 ICR만 읽어요.
pub fn on_interrupt() {
    nic::ack_legacy_interrupt(); // 읽어야 카드가 인터럽트 선을 내려요.
}

// ---------------------------------------------------------------------------
// (18단계) 받기 줄 비우기: 인터럽트를 받은 CPU가 그 자리에서
// ---------------------------------------------------------------------------

/// 받기 줄마다: 지금 누가 비우고 있나요? 한 줄은 한 번에 한 곳(CPU 하나)만 비워서 패킷 순서가 지켜져요.
static RX_BUSY: [AtomicBool; crate::virtio_net::MAX_PAIRS] = [const { AtomicBool::new(false) }; crate::virtio_net::MAX_PAIRS];
/// 비우는 중에 또 인터럽트가 왔어요(비우던 쪽이 놓은 뒤 한 번 더 봐요).
static RX_AGAIN: [AtomicBool; crate::virtio_net::MAX_PAIRS] = [const { AtomicBool::new(false) }; crate::virtio_net::MAX_PAIRS];
/// 인터럽트 안에서 다 못 비운 줄: net 태스크가 이어서 비워요.
static RX_PENDING: [AtomicBool; crate::virtio_net::MAX_PAIRS] = [const { AtomicBool::new(false) }; crate::virtio_net::MAX_PAIRS];
/// (18단계) 받은 패킷을 처리한 CPU별 개수(lockstat의 "rx by cpu", 시험이 봐요)
pub static RX_BY_CPU: [AtomicU64; crate::smp::MAX_CPUS] = [const { AtomicU64::new(0) }; crate::smp::MAX_CPUS];
/// 받기 처리 방법(`lockstat rx task|irq`). 0: net 태스크가 모아서 처리(17단계처럼, CPU 1개일 때 기본), 1: 인터럽트를 받은 CPU가 그 자리에서 처리(CPU 2개 이상일 때 기본)
pub static RX_MODE: AtomicU8 = AtomicU8::new(1);

/// net 태스크가 받기 줄을 직접 봐야 하나요? (e1000, 인터럽트 전(부팅 중), 또는 RX_MODE 0)
fn task_handles_rx() -> bool {
    !crate::virtio_net::present() || !MSIX_ON.load(Ordering::Relaxed) || RX_MODE.load(Ordering::Relaxed) == 0
}

static MSIX_ON: AtomicBool = AtomicBool::new(false);

/// 받기 줄 q를 budget개까지 비우고 처리해요. 다 비웠으면 인터럽트를 다시 켜요(virtio). 남았으면 true.
fn rx_drain(q: usize, budget: usize) -> bool {
    let cpu = crate::smp::cpu_id();
    let mut more = false;
    loop {
        if RX_BUSY[q].swap(true, Ordering::Acquire) {
            // 다른 곳이 비우는 중: 그쪽이 놓을 때 한 번 더 보게 해요.
            RX_AGAIN[q].store(true, Ordering::Release);
            return false;
        }
        RX_AGAIN[q].store(false, Ordering::Relaxed);
        let mut done = 0;
        loop {
            let frames = nic::receive_batch(q, RX_BATCH);
            let n = frames.len();
            for frame in frames {
                handle_frame(&frame);
            }
            done += n;
            RX_BY_CPU[cpu].fetch_add(n as u64, Ordering::Relaxed);
            if n < RX_BATCH {
                // 비었어요: 다음 패킷에 인터럽트를 달라고 하고, 그사이 왔으면 계속 비워요.
                if nic::rx_arm(q) {
                    continue;
                }
                break;
            }
            if done >= budget {
                more = true;
                break;
            }
        }
        RX_BUSY[q].store(false, Ordering::Release);
        if more || !RX_AGAIN[q].swap(false, Ordering::AcqRel) {
            return more;
        }
    }
}

/// (18단계) CPU가 다 켜진 뒤 main이 불러요: virtio-net 받기 줄 인터럽트(MSI-X)를 CPU들에 나눠 줘요.
/// 줄 q는 CPU (q + 1) % n에게. CPU 0은 타이머와 키보드를 맡고 있어서 짝이 하나뿐이면 CPU 1이 받아요.
pub fn start_msix() {
    if !crate::virtio_net::present() || !crate::virtio_net::MSIX.load(Ordering::Relaxed) {
        return;
    }
    let n = crate::smp::online().max(1);
    if n == 1 {
        // CPU가 하나뿐이면 인터럽트 안에서 패킷마다 처리하는 것보다, 인터럽트는 net 태스크만 깨우고 net 태스크가
        // 모아서 한 번에 처리하는 편이 훨씬 빨라요(tap에서 웹 서버 약 4,000 -> 7,900 req/s). 나눌 CPU가 없으니까요.
        RX_MODE.store(0, Ordering::Relaxed);
    }
    for q in 0..crate::virtio_net::pairs() {
        crate::interrupts::set_netrx_vector(q);
        crate::virtio_net::set_rx_cpu(q, (q + 1) % n);
    }
    USE_IRQ.store(true, Ordering::Relaxed);
    MSIX_ON.store(true, Ordering::Release);
    kick();
}

/// 받기 줄 q를 cpu에게 맡겨요(`lockstat rxcpu Q CPU`, 실험용).
pub fn set_rx_cpu(q: usize, cpu: usize) {
    if cpu < crate::smp::online() {
        crate::virtio_net::set_rx_cpu(q, cpu);
    }
}

/// 받기 줄 q의 MSI-X 인터럽트(interrupts.rs가 EOI를 보낸 뒤 불러요). 인터럽트는 꺼져 있어요.
pub fn rx_irq(q: usize) {
    crate::virtio_net::INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    if RX_MODE.load(Ordering::Relaxed) == 0 {
        RX_PENDING[q].store(true, Ordering::Release);
        kick();
        return;
    }
    let cpu = crate::smp::cpu_id();
    scheduler::IN_NET_IRQ[cpu].store(true, Ordering::Relaxed);
    if rx_drain(q, 4 * RX_BATCH) {
        // 너무 많이 왔어요: 나머지는 net 태스크가(이 CPU가 사용자 일을 너무 오래 못 하지 않게).
        RX_PENDING[q].store(true, Ordering::Release);
        kick();
    }
    flush_tx();
    let mask = WAKE_MASK.swap(0, Ordering::Relaxed);
    if mask != 0 {
        scheduler::wake_net_waiters(mask);
    }
    scheduler::IN_NET_IRQ[cpu].store(false, Ordering::Relaxed);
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

// ---------------------------------------------------------------------------
// (19단계) /proc/net/* 글. busybox의 netstat, route, arp, ifconfig가 읽어요.
// ---------------------------------------------------------------------------

fn hex_ip(ip: Ipv4) -> alloc::string::String {
    alloc::format!("{:02X}{:02X}{:02X}{:02X}", ip[3], ip[2], ip[1], ip[0])
}

/// (35단계) /proc/net/tcp6 모양: 4바이트 묶음마다 작은 끝 u32로 찍어요(리눅스와 같아요).
fn hex_ip6(ip: &wire::Addr) -> alloc::string::String {
    let mut s = alloc::string::String::new();
    for w in ip.chunks(4) {
        s.push_str(&hex_ip([w[0], w[1], w[2], w[3]]));
    }
    s
}

fn tcp_state_num(st: tcp::State) -> u8 {
    match st {
        tcp::State::Established => 1,
        tcp::State::SynSent => 2,
        tcp::State::SynReceived => 3,
        tcp::State::FinWait1 => 4,
        tcp::State::FinWait2 => 5,
        tcp::State::Closed => 7,
        tcp::State::CloseWait => 8,
        tcp::State::LastAck => 9,
    }
}

/// (35단계) TCP 연결 줄(v6: tcp6 파일이면 IPv6 연결만, 아니면 IPv4만)
fn tcp_conn_lines(v6: bool) -> alloc::vec::Vec<(wire::Addr, u16, wire::Addr, u16, u8, usize, u32)> {
    let mut lines = alloc::vec::Vec::new();
    tcp::for_each(|c| {
        if wire::is_v4(&c.remote) != v6 {
            lines.push((c.local_ip, c.local_port, c.remote, c.remote_port, tcp_state_num(c.state), c.recv_buf.len(), c.id));
        }
    });
    lines
}

/// kind: 0=dev 1=route 2=tcp 3=udp 4=arp 5=unix 6=tcp6 7=udp6 8=raw 9=raw6 10=if_inet6 11=ipv6_route
/// (36단계) eth0 세기: (받은 바이트, 받은 패킷, 받다 버린 것, 보낸 바이트, 보낸 패킷, 보내다 버린 것). /sys/class/net이 읽어요.
pub fn eth_stats() -> (u64, u64, u64, u64, u64, u64) {
    if !present() {
        return (0, 0, 0, 0, 0, 0);
    }
    let (tp, tb, td, rp, rb) = crate::nic::counters();
    (rb, rp, STATS.dropped.load(Ordering::Relaxed), tb, tp, td)
}

pub fn proc_text(kind: u16, s: &mut alloc::string::String) {
    use core::fmt::Write;
    match kind {
        0 => {
            s.push_str("Inter-|   Receive                                                |  Transmit\n");
            s.push_str(" face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n");
            let _ = writeln!(s, "    lo: {:8} {:7} 0 0 0 0 0 0 {:8} {:7} 0 0 0 0 0 0", 0, 0, 0, 0);
            if present() {
                let (tp, tb, td, rp, rb) = crate::nic::counters();
                let drop = STATS.dropped.load(Ordering::Relaxed);
                let _ = writeln!(s, "  eth0: {:8} {:7} 0 {} 0 0 0 0 {:8} {:7} 0 {} 0 0 0 0", rb, rp, drop, tb, tp, td);
            }
        }
        1 => {
            s.push_str("Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n");
            let c = config();
            if present() && c.configured() {
                let mut net = [0u8; 4];
                for i in 0..4 {
                    net[i] = c.ip[i] & c.mask[i];
                }
                if c.gateway != ZERO_IP {
                    let _ = writeln!(s, "eth0\t00000000\t{}\t0003\t0\t0\t0\t00000000\t0\t0\t0", hex_ip(c.gateway));
                }
                let _ = writeln!(s, "eth0\t{}\t00000000\t0001\t0\t0\t0\t{}\t0\t0\t0", hex_ip(net), hex_ip(c.mask));
            }
        }
        2 => {
            s.push_str("  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n");
            let mut n = 0;
            for (id, port, _, lip) in tcp::listeners().into_iter().filter(|l| l.2 == tcp::Fam::V4) {
                let lip = hex_ip(wire::v4_of(&lip).unwrap_or(ZERO_IP));
                let _ = writeln!(s, "{:4}: {}:{:04X} 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 {}", n, lip, port, id);
                n += 1;
            }
            for (lip, lp, rip, rp, st, rx, id) in tcp_conn_lines(false) {
                let (lip, rip) = (wire::v4_of(&lip).unwrap_or(ZERO_IP), wire::v4_of(&rip).unwrap_or(ZERO_IP));
                let _ = writeln!(
                    s,
                    "{:4}: {}:{:04X} {}:{:04X} {:02X} 00000000:{:08X} 00:00000000 00000000     0        0 {}",
                    n, hex_ip(lip), lp, hex_ip(rip), rp, st, rx, id
                );
                n += 1;
            }
        }
        3 => {
            s.push_str("  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops\n");
            let list: alloc::vec::Vec<(u32, u16, u64, wire::Addr)> =
                with_stack(|st| st.udp.sockets.iter().filter(|x| x.fam == tcp::Fam::V4).map(|x| (x.id, x.port, x.dropped, x.addr)).collect()).unwrap_or_default();
            for (n, (id, port, dropped, lip)) in list.into_iter().enumerate() {
                let lip = hex_ip(wire::v4_of(&lip).unwrap_or(ZERO_IP));
                let _ = writeln!(s, "{:4}: {}:{:04X} 00000000:0000 07 00000000:00000000 00:00000000 00000000     0        0 {} 2 0000000000000000 {}", n, lip, port, id, dropped);
            }
        }
        4 => {
            s.push_str("IP address       HW type     Flags       HW address            Mask     Device\n");
            let list: alloc::vec::Vec<(Ipv4, Mac)> = arp::with(|a| a.entries.iter().map(|e| (e.ip, e.mac)).collect());
            for (ip, m) in list {
                let ips = alloc::format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3]);
                let _ = writeln!(
                    s,
                    "{:<16} 0x1         0x2         {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}     *        eth0",
                    ips, m[0], m[1], m[2], m[3], m[4], m[5]
                );
            }
        }
        // (35단계) tcp6·udp6·raw6. 듣는 소켓·데이터그램 소켓은 :: 에, 연결은 진짜 주소로 찍어요.
        6 => {
            s.push_str("  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n");
            let z = hex_ip6(&wire::V6_ANY);
            let mut n = 0;
            for (id, port, _, lip) in tcp::listeners().into_iter().filter(|l| l.2 != tcp::Fam::V4) {
                let _ = writeln!(s, "{:4}: {}:{:04X} {}:0000 0A 00000000:00000000 00:00000000 00000000     0        0 {}", n, hex_ip6(&lip), port, z, id);
                n += 1;
            }
            for (lip, lp, rip, rp, st, rx, id) in tcp_conn_lines(true) {
                let _ = writeln!(
                    s,
                    "{:4}: {}:{:04X} {}:{:04X} {:02X} 00000000:{:08X} 00:00000000 00000000     0        0 {}",
                    n, hex_ip6(&lip), lp, hex_ip6(&rip), rp, st, rx, id
                );
                n += 1;
            }
        }
        7 | 9 => {
            s.push_str("  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops\n");
            let z = hex_ip6(&wire::V6_ANY);
            let list: alloc::vec::Vec<(u32, u16, wire::Addr)> = with_stack(|st| {
                if kind == 7 {
                    st.udp.sockets.iter().filter(|x| x.fam != tcp::Fam::V4).map(|x| (x.id, x.port, x.addr)).collect()
                } else {
                    st.icmp.raw6.iter().map(|r| (r.id, 58, wire::V6_ANY)).collect()
                }
            })
            .unwrap_or_default();
            for (n, (id, port, lip)) in list.into_iter().enumerate() {
                let _ = writeln!(s, "{:4}: {}:{:04X} {}:0000 07 00000000:00000000 00:00000000 00000000     0        0 {} 2 0000000000000000 0", n, hex_ip6(&lip), port, z, id);
            }
        }
        // (35단계) /proc/net/if_inet6, /proc/net/ipv6_route
        10 => ipv6::proc_if_inet6(s),
        11 => ipv6::proc_route(s),
        8 => {
            s.push_str("  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops\n");
            let list: alloc::vec::Vec<u32> = with_stack(|st| st.icmp.raw.iter().map(|r| r.id).collect()).unwrap_or_default();
            for (n, id) in list.into_iter().enumerate() {
                let _ = writeln!(s, "{:4}: 00000000:0001 00000000:0000 07 00000000:00000000 00:00000000 00000000     0        0 {} 2 0000000000000000 0", n, id);
            }
        }
        _ => {
            s.push_str("Num       RefCount Protocol Flags    Type St Inode Path\n");
        }
    }
}
