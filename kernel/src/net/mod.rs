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
//! 스택의 모든 상태는 NET 락 하나 안에 있어요. CPU가 하나라서 이걸로 충분해요.

pub mod arp;
pub mod dhcp;
pub mod icmp;
pub mod tcp;
pub mod udp;
pub mod wire;

use crate::e1000::NIC;
use crate::interrupts::TICKS;
use crate::lock::IrqLock;
use crate::syscall::SysError;
use crate::{pic, scheduler, serial_println};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use wire::{be16, ip_at, mac_at, Ipv4, Mac, BROADCAST_IP, BROADCAST_MAC, ZERO_IP};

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

/// 층마다 센 숫자(ifconfig에 보여요)
#[derive(Default, Clone, Copy)]
pub struct Stats {
    pub arp_in: u64,
    pub icmp_in: u64,
    pub udp_in: u64,
    pub tcp_in: u64,
    pub dropped: u64,
}

pub struct Stack {
    pub mac: Mac,
    pub config: Config,
    pub arp: arp::Arp,
    pub icmp: icmp::Icmp,
    pub udp: udp::Udp,
    pub tcp: tcp::Tcp,
    pub dhcp: dhcp::Dhcp,
    pub stats: Stats,
    /// 자기 자신(내 IP)에게 보낸 패킷. 카드로 내보내지 않고 net 태스크가 받은 것처럼 처리해요.
    loopback: Vec<Vec<u8>>,
    next_ip_id: u16,
    next_socket_id: u32,
    next_port: u16,
    last_cleanup: u64,
}

pub static NET_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("net", crate::lock::rank::NET);
pub static NET: IrqLock<Option<Stack>> = IrqLock::named(&NET_CLASS, None);

/// 소켓에 뭔가 도착해서 기다리던 프로세스를 깨워야 하나요? (락을 놓은 뒤에 깨우려고 표시만 해 둬요)
/// 상태 표시줄에 보일 지금 주소(인터럽트 안에서 락 없이 읽으려고 따로 적어 둬요)
pub static STATUS_IP: AtomicU32 = AtomicU32::new(0);
static WAKE_USERS: AtomicBool = AtomicBool::new(false);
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
        self.next_socket_id += 1;
        self.next_socket_id
    }

    /// 비어 있는 임시 포트 하나(49152~65535). 사용자가 포트 0을 달라고 할 때 써요.
    pub fn alloc_port(&mut self) -> u16 {
        loop {
            self.next_port = if self.next_port >= 65535 { 49152 } else { self.next_port + 1 };
            let port = self.next_port;
            if !self.udp.port_in_use(port) && !self.tcp.port_in_use(port) {
                return port;
            }
        }
    }

    // -----------------------------------------------------------------------
    // 이더넷 층
    // -----------------------------------------------------------------------

    /// 이더넷 프레임으로 감싸서 카드로 보내요.
    ///   [도착지 MAC 6B | 출발지 MAC 6B | EtherType 2B | 내용]
    pub fn send_frame(&mut self, dst: Mac, ethertype: u16, payload: &[u8]) {
        let mut frame = Vec::with_capacity(14 + payload.len());
        frame.extend_from_slice(&dst);
        frame.extend_from_slice(&self.mac);
        wire::push16(&mut frame, ethertype);
        frame.extend_from_slice(payload);
        if let Some(nic) = NIC.lock().as_mut() {
            nic.transmit(&frame);
        }
        TX_PENDING.store(true, Ordering::Release);
    }

    /// 받은 이더넷 프레임 하나를 처리해요.
    fn handle_frame(&mut self, frame: &[u8]) {
        if frame.len() < 14 {
            self.stats.dropped += 1;
            return;
        }
        let src = mac_at(frame, 6);
        let payload = &frame[14..];
        match be16(frame, 12) {
            ETH_ARP => arp::receive(self, payload),
            ETH_IPV4 => self.receive_ip(Some(src), payload),
            _ => self.stats.dropped += 1, // IPv6 같은 건 모르니 버려요.
        }
    }

    // -----------------------------------------------------------------------
    // IPv4 층
    // -----------------------------------------------------------------------

    /// IPv4 헤더(20바이트, 옵션 없음)를 붙여 dst로 보내요.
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
    pub fn send_ip(&mut self, dst: Ipv4, protocol: u8, payload: &[u8]) -> Result<(), SysError> {
        if 20 + payload.len() > MTU {
            return Err(SysError::Invalid);
        }
        let mut packet = Vec::with_capacity(20 + payload.len());
        packet.extend_from_slice(&[0x45, 0]);
        wire::push16(&mut packet, (20 + payload.len()) as u16);
        self.next_ip_id = self.next_ip_id.wrapping_add(1);
        wire::push16(&mut packet, self.next_ip_id);
        wire::push16(&mut packet, 0x4000); // DF
        packet.extend_from_slice(&[64, protocol, 0, 0]);
        let src = self.source_ip(dst);
        packet.extend_from_slice(&src);
        packet.extend_from_slice(&dst);
        let sum = wire::checksum(&packet[..20], 0);
        wire::put16(&mut packet, 10, sum);
        packet.extend_from_slice(payload);
        self.route(dst, packet)
    }

    /// 다 만든 IP 패킷을 어느 MAC 주소로 보낼지 정해요(라우팅).
    ///   - 브로드캐스트 주소면 모두에게(ff:ff:ff:ff:ff:ff)
    ///   - 내 IP면 카드로 안 보내고 루프백(나에게 돌려주기)
    ///   - 같은 서브넷이면 그 컴퓨터에게 직접, 아니면 게이트웨이(라우터)에게
    ///   그 IP의 MAC 주소는 ARP로 알아내요. 아직 모르면 패킷을 잠깐 줄 세워 두고 ARP로 물어봐요.
    fn route(&mut self, dst: Ipv4, packet: Vec<u8>) -> Result<(), SysError> {
        if dst == BROADCAST_IP || (self.config.configured() && dst == self.config.subnet_broadcast()) {
            self.send_frame(BROADCAST_MAC, ETH_IPV4, &packet);
            return Ok(());
        }
        if !self.config.configured() {
            return Err(SysError::NetUnreachable);
        }
        if dst == self.config.ip || dst[0] == 127 {
            self.loopback.push(packet);
            kick();
            return Ok(());
        }
        let next_hop = if self.config.same_subnet(dst) {
            dst
        } else if self.config.gateway != ZERO_IP {
            self.config.gateway
        } else {
            return Err(SysError::NetUnreachable);
        };
        match self.arp.lookup(next_hop) {
            Some(mac) => {
                self.send_frame(mac, ETH_IPV4, &packet);
                Ok(())
            }
            None => {
                arp::queue_and_ask(self, next_hop, packet);
                Ok(())
            }
        }
    }

    /// 받은 IP 패킷을 확인하고 위층(ICMP/UDP/TCP)으로 넘겨요.
    fn receive_ip(&mut self, _src_mac: Option<Mac>, data: &[u8]) {
        if data.len() < 20 || data[0] >> 4 != 4 {
            self.stats.dropped += 1;
            return;
        }
        let header_len = (data[0] & 0x0f) as usize * 4;
        let total_len = be16(data, 2) as usize;
        if header_len < 20 || total_len < header_len || total_len > data.len() {
            self.stats.dropped += 1;
            return;
        }
        // 헤더 체크섬: 체크섬 칸까지 포함해 더하면 0이 나와야 해요.
        if wire::checksum(&data[..header_len], 0) != 0 {
            self.stats.dropped += 1;
            return;
        }
        // 조각난 패킷(MF 플래그가 있거나 조각 위치가 0이 아님)은 다시 맞추지 않고 버려요.
        let fragment = be16(data, 6);
        if fragment & 0x2000 != 0 || fragment & 0x1fff != 0 {
            self.stats.dropped += 1;
            return;
        }
        let ttl = data[8];
        let protocol = data[9];
        let src = ip_at(data, 12);
        let dst = ip_at(data, 16);
        let for_me = dst == self.config.ip
            // (12단계) 루프백(카드를 거치지 않은 패킷)이면 127.x도 내 주소예요.
            || (_src_mac.is_none() && dst[0] == 127)
            || dst == BROADCAST_IP
            || (self.config.configured() && dst == self.config.subnet_broadcast())
            // 주소가 아직 없을 때(DHCP 중)는 내 MAC으로 온 UDP를 받아요. DHCP 답이 그렇게 오거든요.
            || (!self.config.configured() && protocol == PROTO_UDP);
        if !for_me {
            self.stats.dropped += 1;
            return;
        }
        let packet = &data[..total_len];
        let payload = &data[header_len..total_len];
        match protocol {
            PROTO_ICMP => icmp::receive(self, src, dst, ttl, packet, payload),
            PROTO_UDP => udp::receive(self, src, dst, packet, payload),
            PROTO_TCP => tcp::receive(self, src, dst, payload),
            _ => self.stats.dropped += 1,
        }
    }

    /// 시간이 지나야 하는 일들. net 태스크가 깰 때마다 불러요.
    fn poll(&mut self, now: u64) {
        arp::poll(self, now);
        dhcp::poll(self, now);
        tcp::poll(self, now);
        // 1초마다: 끝난 프로세스가 닫지 않고 남긴 소켓을 치워요(Ctrl+C로 끝난 경우 등).
        if now >= self.last_cleanup + 100 {
            self.last_cleanup = now;
            self.udp.sockets.retain(|s| scheduler::task_alive(s.owner));
            tcp::close_orphans(self);
        }
    }
}

/// 소켓에 데이터가 도착했다고 표시해요. net 태스크가 락을 놓은 뒤 기다리던 프로세스를 깨워요.
pub fn wake_users() {
    WAKE_USERS.store(true, Ordering::Relaxed);
}

/// 스택을 잠깐 빌려 f를 실행해요. 카드가 없어 스택이 없으면 None.
/// (16단계) 그사이 보낼 프레임이 생겼으면 NET 락을 놓은 뒤 카드에 한 번에 알려요.
pub fn with_stack<R>(f: impl FnOnce(&mut Stack) -> R) -> Option<R> {
    let r = NET.lock().as_mut().map(f);
    flush_tx();
    r
}

/// (16단계) 카드에 써 둔(아직 알리지 않은) 보내기 프레임이 있나요?
static TX_PENDING: AtomicBool = AtomicBool::new(false);

/// (16단계) 써 둔 보내기 프레임을 카드에 알려요. NET 락 밖에서 불러요: 카드 레지스터 쓰기는 가상 기계에서
/// 느린 일이라, NET 락을 쥔 채로 하면 다른 CPU가 그동안 NET 락을 기다려요.
pub fn flush_tx() {
    if TX_PENDING.load(Ordering::Relaxed) && TX_PENDING.swap(false, Ordering::Acquire) {
        if let Some(nic) = NIC.lock().as_mut() {
            nic.flush_tx();
        }
    }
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
    *NET.lock() = Some(Stack {
        mac,
        config: Config { ip: ZERO_IP, mask: ZERO_IP, gateway: ZERO_IP, dns: ZERO_IP, how: How::None },
        arp: arp::Arp::new(),
        icmp: icmp::Icmp::new(),
        udp: udp::Udp::new(),
        tcp: tcp::Tcp::new(),
        dhcp: dhcp::Dhcp::new(),
        stats: Stats::default(),
        loopback: Vec::new(),
        next_ip_id: 0,
        next_socket_id: 0,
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
    if let Some(stack) = NET.lock().as_mut() {
        dhcp::start(stack, now_ticks());
    }
    flush_tx();
}

pub fn uses_irq() -> bool {
    USE_IRQ.load(Ordering::Relaxed)
}

/// net 커널 태스크: 받은 패킷 처리 -> 타이머 일 -> 잠들기, 를 끝없이 반복해요.
fn net_task(_: usize) {
    // (15단계) net 태스크는 큰 커널 잠금 없이 돌아요. NIC, NET, 스케줄러 락만 써요.
    crate::smp::bkl_release_all();
    serial_println!("[net] net 태스크 시작 (인터럽트 {})", if uses_irq() { "사용" } else { "없음, 폴링" });
    loop {
        // 1. 받은 패킷을 모두 처리해요. 너무 많이 몰려와도 타이머 일을 굶기지 않게 한 번에 64개까지만.
        for _ in 0..64 {
            let frame = NIC.lock().as_mut().and_then(|nic| nic.receive());
            let Some(frame) = frame else { break };
            if let Some(stack) = NET.lock().as_mut() {
                stack.handle_frame(&frame);
            }
        }
        // (16단계) 다 읽은 받기 칸을 한 번에 돌려주고, 답으로 쓴 프레임도 한 번에 보내요.
        if let Some(nic) = NIC.lock().as_mut() {
            nic.rx_release();
        }
        flush_tx();
        // 2. 루프백 패킷(나에게 보낸 것)
        let looped = NET.lock().as_mut().map(|s| core::mem::take(&mut s.loopback)).unwrap_or_default();
        for packet in looped {
            if let Some(stack) = NET.lock().as_mut() {
                stack.receive_ip(None, &packet);
            }
        }
        flush_tx();
        // 3. 타이머 일
        if let Some(stack) = NET.lock().as_mut() {
            stack.poll(now_ticks());
            STATUS_IP.store(wire::ip_to_u32(stack.config.ip), Ordering::Relaxed);
        }
        flush_tx();
        // 4. 소켓에 뭔가 왔으면 기다리던 사용자 프로세스를 깨워요(락을 다 놓은 뒤에).
        if WAKE_USERS.swap(false, Ordering::Relaxed) {
            scheduler::wake_net_waiters();
        }
        // 5. 잠들기: 인터럽트가 오거나 시간이 되면 깨요. 인터럽트를 쓰면 0.1초, 폴링이면 한 틱(10 ms)마다.
        //    "확인하고 잠들기"는 인터럽트를 끈 채로 해야 깨우기를 놓치지 않아요(스케줄러가 해 줘요).
        let timeout = if uses_irq() { 10 } else { 1 };
        scheduler::wait_for_nic(now_ticks() + timeout, || {
            let pending = NET.lock().as_ref().is_some_and(|s| !s.loopback.is_empty());
            pending || NIC.lock().as_ref().is_some_and(|nic| nic.has_packet())
        });
    }
}

/// 카드의 인터럽트 처리 함수(interrupts.rs)가 불러요. 인터럽트는 꺼져 있어요.
pub fn on_interrupt() {
    if let Some(nic) = NIC.lock().as_mut() {
        nic.take_interrupt_cause(); // 읽어야 카드가 인터럽트 선을 내려요.
    }
}

/// 사용자 프로세스가 net 일을 기다릴 때 쓰는 도우미.
/// check가 Some을 돌려주면 그 값으로 끝, 아니면 deadline(틱)까지 잠들었다가 다시 확인해요.
/// deadline이 u64::MAX면 끝없이 기다려요(Ctrl+C로만 끝나요).
pub fn wait_until<T>(deadline: u64, mut check: impl FnMut(&mut Stack) -> Option<Result<T, SysError>>) -> Result<T, SysError> {
    loop {
        // (15단계) 확인하기 전에 POLL_SEQ를 읽어 둬요. 확인과 잠들기 사이에 net 태스크가 다른 CPU에서
        // 일을 끝내고 깨우면 POLL_SEQ가 바뀌어 있어서 잠들지 않아요.
        let seq = crate::scheduler::poll_seq();
        {
            let mut guard = NET.lock();
            let stack = guard.as_mut().ok_or(SysError::NoDevice)?;
            let done = check(stack);
            drop(guard);
            flush_tx();
            if let Some(result) = done {
                return result;
            }
        }
        if now_ticks() >= deadline {
            return Err(SysError::TimedOut);
        }
        // (12단계) 처리할 시그널이 왔으면 기다리기를 그만둬요(EINTR).
        if crate::scheduler::signal_pending() {
            return Err(SysError::Interrupted);
        }
        // 시스템 호출 안이라 인터럽트는 이미 꺼져 있어요. 그래서 위의 확인과 잠들기 사이에
        // net 태스크가 끼어들 틈이 없어요.
        scheduler::wait_for_net(deadline, seq);
    }
}

/// 사람이 읽을 수 있는 시간(ms)을 마감 틱으로. 0이면 끝없이.
pub fn deadline_from_ms(ms: u64) -> u64 {
    if ms == 0 { u64::MAX } else { now_ticks() + ms_to_ticks(ms) }
}
