//! (12단계) 리눅스식 소켓: socket/bind/listen/accept/connect/send/recv ...
//!
//! 6단계부터 우리 OS에는 네트워크 스택(net/)이 있었어요. 우리 프로그램들은 udp_bind, tcp_connect 같은
//! 우리만의 시스템 호출로 썼죠. 리눅스 프로그램은 BSD 소켓이라는 다른 모양으로 써요.
//!
//!   서버:  s = socket(AF_INET, SOCK_STREAM)  ->  bind(s, 0.0.0.0:7777)  ->  listen(s)  ->  c = accept(s)
//!   손님:  s = socket(AF_INET, SOCK_STREAM)  ->  connect(s, 10.0.2.2:8000)  ->  write/read
//!   UDP:   s = socket(AF_INET, SOCK_DGRAM)   ->  bind(s, :7)  ->  recvfrom / sendto
//!
//! 이 파일은 그 모양을 우리 스택 위에 얹어요. 소켓 하나는 `Socket` 객체 하나이고, 파일 번호 표에는
//! `Handle::Socket(Arc<Socket>)`로 들어가요. 그래서 read/write/close/dup/fork가 파일처럼 그대로 돼요.
//!   - 아직 아무것도 안 한 TCP 소켓은 "빈 껍데기"예요. connect하면 스택 안에 연결(tcp::Conn)이 생기고,
//!     listen하면 스택 안에 Listener가 생겨요. accept는 새 Socket(연결 하나)을 만들어 새 번호로 줘요.
//!   - UDP 소켓은 bind(또는 첫 sendto) 때 스택 안에 udp::Socket이 생겨요. connect는 "상대를 기억"만 해요.
//!   - 마지막 번호가 닫히면(Arc가 사라지면) Drop이 스택 쪽도 닫아요. fork로 나눠 가진 소켓도
//!     모두 닫혀야 끊겨요. 그래서 스택 쪽 주인(owner)은 커널(0번)로 적어 둬요(프로세스 하나가
//!     끝났다고 치우지 않게요).
//!
//! 기다리기: 데이터가 없으면 net::wait_until로 잠들어요. O_NONBLOCK이나 MSG_DONTWAIT면 바로 EAGAIN,
//! SO_RCVTIMEO/SO_SNDTIMEO를 정했으면 그 시간만큼만 기다려요. 시그널이 오면 EINTR이에요.
//! 락 순서: 소켓의 inner 락 → NET 락(UDP) 또는 TCP 연결 락. 잠들 때는 소켓 락을 쥐고 있지 않아요.
//! (17단계) TCP 소켓은 연결 번호 대신 연결 자체(tcp::ConnRef, listen이면 tcp::ListenRef)를 들고 있어요.
//! 그래서 읽기/쓰기/poll이 NET 락도, 표 찾기도 없이 그 연결의 락만 잡아요.

use crate::lock::IrqLock;
pub static SOCKET_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("socket", crate::lock::rank::SOCKET);
use crate::net::tcp::Fam;
use crate::net::wire::{self, Addr, V6_ANY, ZERO_IP};
use crate::net::{self, tcp, udp, Stack};
use crate::scheduler;
use crate::syscall::{self, SysError, SysResult};
use crate::task::{Handle, OpenFile};
use alloc::sync::Arc;
use alloc::vec::Vec;

pub const AF_UNSPEC: u16 = 0;
pub const AF_INET: u16 = 2;
/// (35단계)
pub const AF_INET6: u16 = 10;
/// (19단계) 넷링크: 커널과 이야기하는 소켓(busybox ip가 장치·주소·경로를 물어요)
pub const AF_NETLINK: u16 = 16;
pub const SOCK_RAW: u64 = 3;
pub const SOCK_STREAM: u64 = 1;
pub const SOCK_DGRAM: u64 = 2;
pub const SOCK_NONBLOCK: u64 = 0x800;
pub const SOCK_CLOEXEC: u64 = 0x80000;

pub const MSG_OOB: u64 = 1;
pub const MSG_PEEK: u64 = 2;
pub const MSG_TRUNC: u64 = 0x20;
pub const MSG_DONTWAIT: u64 = 0x40;
pub const MSG_WAITALL: u64 = 0x100;
pub const MSG_NOSIGNAL: u64 = 0x4000;

pub const POLLIN: u16 = 0x1;
pub const POLLPRI: u16 = 0x2;
pub const POLLOUT: u16 = 0x4;
pub const POLLERR: u16 = 0x8;
pub const POLLHUP: u16 = 0x10;
pub const POLLNVAL: u16 = 0x20;
pub const POLLRDNORM: u16 = 0x40;
pub const POLLWRNORM: u16 = 0x100;

/// 스택 안 소켓의 주인. 커널 태스크(0번)는 끝나지 않아서, 스택이 "주인 없는 소켓"으로 치우지 않아요.
const OWNER: u64 = scheduler::KERNEL;
/// 블로킹 connect를 기다리는 가장 긴 시간(리눅스도 비슷하게 약 75초 뒤 포기해요). TCP 재전송 6번이 먼저 끝나요.
const CONNECT_TIMEOUT_TICKS: u64 = 75 * crate::pic::TIMER_HZ as u64;
/// UDP 데이터그램 하나의 최대 크기: 1500 - IP 20 - UDP 8 (조각내기를 안 해요)
const UDP_MAX: usize = net::MTU - 28;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Stream,
    Dgram,
    /// (19단계) raw ICMP(ping): 받은 ICMP 패킷을 IP 헤더째로 받고, 보낼 때는 ICMP 메시지를 그대로 보내요.
    Raw,
    /// (19단계) 넷링크(NETLINK_ROUTE)
    Netlink,
    /// (19단계) AF_UNIX 자리만: 만들 수 있고 ioctl(SIOCGIFINDEX 등, musl의 if_nametoindex가 써요)은 되지만,
    /// 주소에 묶거나 잇지는 못해요(connect는 ENOENT, bind는 EOPNOTSUPP). 진짜 AF_UNIX는 아직이에요.
    Unix,
}

struct Inner {
    kind: Kind,
    /// UDP: 스택 안 소켓 번호(bind하면 생겨요)
    udp: Option<u32>,
    /// TCP: 연결(connect나 accept로 생겨요)
    tcp: Option<tcp::ConnRef>,
    /// TCP: listen 중이면 그 대기열
    listener: Option<tcp::ListenRef>,
    /// (35단계) AF_INET6 소켓인가요? 주소를 sockaddr_in6으로 주고받고, IPv4 상대는 ::ffff:a.b.c.d로 보여요.
    v6: bool,
    /// (35단계) 받는 주소 종류(AF_INET은 V4, AF_INET6은 V6, IPV6_V6ONLY면 V6Only)
    fam: Fam,
    /// (35단계) IPV6_RECVHOPLIMIT: recvmsg에 홉 제한을 붙여 줘요(ping6가 ttl로 찍어요).
    /// 0이면 꺼짐, 아니면 제어 메시지 종류(IPV6_HOPLIMIT 52, 옛 IPV6_2292HOPLIMIT 8)
    hop_cmsg: i32,
    /// (35단계) IPV6_UNICAST_HOPS(raw ICMPv6 보낼 때)
    hops: u8,
    /// bind로 고른 내 주소와 포트(TCP는 connect/listen 때 이 포트를 써요). (35단계) IPv4는 ::ffff:a.b.c.d
    addr: Addr,
    port: u16,
    /// UDP: connect로 정한 상대(이 상대와만 주고받아요)
    peer: Option<(Addr, u16)>,
    /// TCP: 논블로킹 connect가 아직 끝나지 않았어요(EINPROGRESS 뒤)
    connecting: bool,
    shut_rd: bool,
    shut_wr: bool,
    /// SO_RCVTIMEO, SO_SNDTIMEO (틱, 0이면 끝없이)
    rcvtimeo: u64,
    sndtimeo: u64,
    /// 그 밖의 옵션은 적어 두기만 해요(getsockopt가 같은 값을 돌려줘요).
    reuseaddr: bool,
    keepalive: bool,
    broadcast: bool,
    nodelay: bool,
    /// 논블로킹 connect가 실패한 이유(SO_ERROR가 한 번 꺼내 가요)
    error: Option<SysError>,
    /// (19단계) raw ICMP: 스택 안 소켓 번호
    raw: Option<u32>,
    /// (19단계) 넷링크: 내 주소(pid)와 커널이 준 답(데이터그램)들
    nl_pid: u32,
    nl_queue: alloc::collections::VecDeque<Vec<u8>>,
    /// (30단계) 커널 기록: 마지막으로 적은 sendto 상대(같은 상대에게 또 보내면 다시 적지 않아요)
    audit_dest: Option<(Addr, u16)>,
}

pub struct Socket {
    inner: IrqLock<Inner>,
    /// (20단계) AF_UNIX 소켓이면 그 몸통(unix.rs). 다른 소켓은 None.
    pub(crate) ux: Option<Arc<crate::unix::Unix>>,
    /// (53단계) AF_VSOCK 소켓이면 그 몸통(vsock.rs). AF_UNIX와 달리 큰 커널 잠금 없이 돌아요.
    vs: Option<Arc<crate::vsock::Sock>>,
}

impl Socket {
    fn new(kind: Kind) -> Socket {
        Socket {
            inner: IrqLock::named(&SOCKET_CLASS, Inner {
                kind,
                udp: None,
                tcp: None,
                listener: None,
                v6: false,
                fam: Fam::V4,
                hop_cmsg: 0,
                hops: 64,
                addr: wire::mapped(ZERO_IP),
                port: 0,
                peer: None,
                connecting: false,
                shut_rd: false,
                shut_wr: false,
                rcvtimeo: 0,
                sndtimeo: 0,
                reuseaddr: false,
                keepalive: false,
                broadcast: false,
                nodelay: false,
                error: None,
                raw: None,
                nl_pid: 0,
                nl_queue: alloc::collections::VecDeque::new(),
                audit_dest: None,
            }),
            ux: None,
            vs: None,
        }
    }

    /// (53단계) AF_VSOCK 소켓
    fn new_vsock(v: Arc<crate::vsock::Sock>) -> Socket {
        let mut s = Socket::new(Kind::Unix);
        s.vs = Some(v);
        s
    }

    /// (20단계) AF_UNIX 소켓
    fn new_unix(u: Arc<crate::unix::Unix>) -> Socket {
        let mut s = Socket::new(Kind::Unix);
        s.ux = Some(u);
        s
    }

    pub fn kind(&self) -> Kind {
        self.inner.lock().kind
    }

    /// (35단계) AF_INET6 소켓인가요?
    pub fn is_v6(&self) -> bool {
        self.inner.lock().v6
    }
}

/// 마지막 번호가 닫혔어요: 스택 쪽도 닫아요(TCP는 FIN, listen은 대기 중인 연결에 RST).
impl Drop for Socket {
    fn drop(&mut self) {
        if let Some(u) = self.ux.take() {
            crate::unix::close(&u);
            return;
        }
        if let Some(v) = self.vs.take() {
            crate::vsock::close(&v);
            return;
        }
        let (udp, tcp, listener, raw, v6) = {
            let mut i = self.inner.lock();
            (i.udp, i.tcp.take(), i.listener.take(), i.raw, i.v6)
        };
        if let Some(id) = raw {
            if v6 {
                net::with_stack(|s| net::icmp::raw6_close(s, id));
            } else {
                net::with_stack(|s| net::icmp::raw_close(s, id));
            }
        }
        if let Some(id) = udp {
            net::with_stack(|s| udp::close(s, id));
        }
        if let Some(c) = tcp {
            tcp::close(&c);
        }
        if let Some(l) = listener {
            tcp::close_listener(&l);
        }
        net::kick();
    }
}

// ---------------------------------------------------------------------------
// 도우미
// ---------------------------------------------------------------------------

fn stack<R>(f: impl FnOnce(&mut Stack) -> R) -> Result<R, SysError> {
    net::with_stack(f).ok_or(SysError::NoDevice)
}

/// 기다리기. nonblock이면 한 번만 보고 EAGAIN, timeout(틱)이 있으면 그만큼만(넘으면 EAGAIN).
fn wait<T>(nonblock: bool, timeout: u64, mut check: impl FnMut(&mut Stack) -> Option<Result<T, SysError>>) -> Result<T, SysError> {
    if nonblock {
        return stack(|s| check(s))?.unwrap_or(Err(SysError::Again));
    }
    let deadline = if timeout == 0 { u64::MAX } else { net::now_ticks() + timeout };
    match net::wait_until(deadline, check) {
        Err(SysError::TimedOut) if timeout != 0 => Err(SysError::Again),
        r => r,
    }
}

/// (17단계) TCP용 기다리기: NET 락 없이, check가 연결 락만 잡아요.
/// (17단계) key: 기다리는 소켓 번호(연결이나 듣는 소켓). 그 소켓에 일이 생길 때만 깨요.
fn twait<T>(nonblock: bool, timeout: u64, key: u32, mut check: impl FnMut() -> Option<Result<T, SysError>>) -> Result<T, SysError> {
    if nonblock {
        let r = check().unwrap_or(Err(SysError::Again));
        net::tx_later();
        return r;
    }
    let deadline = if timeout == 0 { u64::MAX } else { net::now_ticks() + timeout };
    match net::wait_cond_mask(deadline, net::key_bit(key), check) {
        Err(SysError::TimedOut) if timeout != 0 => Err(SysError::Again),
        r => r,
    }
}

fn socket_of(fd: u64) -> Result<Arc<Socket>, SysError> {
    match syscall::handle(fd)? {
        Handle::Socket(s) => Ok(s),
        _ => Err(SysError::NotSock),
    }
}

/// struct sockaddr_in: u16 종류(AF_INET) | u16 포트(큰 끝) | 4바이트 IP | 8바이트 0
/// (35단계) struct sockaddr_in6(28바이트): u16 종류(AF_INET6) | u16 포트 | u32 흐름 표시 | 16바이트 주소 | u32 scope_id
/// 돌려주는 주소는 늘 16바이트 모양이에요(IPv4는 ::ffff:a.b.c.d). v6: 이 소켓이 AF_INET6인가요?
fn read_addr(ptr: u64, len: u64, v6: bool) -> Result<(u16, Addr, u16), SysError> {
    if len < 2 {
        return Err(SysError::Invalid);
    }
    let b = syscall::user_bytes(ptr, len.min(28))?;
    let family = u16::from_le_bytes([b[0], b[1]]);
    if family == AF_UNSPEC {
        return Ok((family, if v6 { V6_ANY } else { wire::mapped(ZERO_IP) }, 0));
    }
    match (family, v6) {
        (AF_INET, false) => {
            if b.len() < 8 {
                return Err(SysError::Invalid);
            }
            Ok((family, wire::mapped([b[4], b[5], b[6], b[7]]), u16::from_be_bytes([b[2], b[3]])))
        }
        (AF_INET6, true) => {
            if b.len() < 24 {
                return Err(SysError::Invalid);
            }
            Ok((family, wire::ip6_at(&b, 8), u16::from_be_bytes([b[2], b[3]])))
        }
        _ => Err(SysError::AfNoSupport),
    }
}

/// 주소를 사용자에게 돌려줘요. lenp에는 버퍼 크기가 들어 있고, 진짜 크기(16, IPv6은 28)를 다시 적어요.
fn write_addr(ptr: u64, lenp: u64, ip: Addr, port: u16, v6: bool) -> Result<(), SysError> {
    if ptr == 0 || lenp == 0 {
        return Ok(());
    }
    let len = u32::from_le_bytes(syscall::user_bytes(lenp, 4)?.try_into().unwrap()) as usize;
    let mut b = [0u8; 28];
    let size = if v6 {
        b[0..2].copy_from_slice(&AF_INET6.to_le_bytes());
        b[2..4].copy_from_slice(&port.to_be_bytes());
        b[8..24].copy_from_slice(&ip);
        if wire::is_link_local6(&ip) {
            b[24..28].copy_from_slice(&2u32.to_le_bytes()); // eth0
        }
        28
    } else {
        b[0..2].copy_from_slice(&AF_INET.to_le_bytes());
        b[2..4].copy_from_slice(&port.to_be_bytes());
        b[4..8].copy_from_slice(&wire::v4_of(&ip).unwrap_or(ZERO_IP));
        16
    };
    let n = len.min(size);
    if n > 0 {
        crate::linux::write_user(ptr, &b[..n])?;
    }
    crate::linux::write_user(lenp, &(size as u32).to_le_bytes())
}

/// 0.0.0.0(또는 ::)으로 connect/sendto하면 리눅스는 "나 자신"(127.0.0.1, ::1)으로 봐요.
fn fix_dst(ip: Addr) -> Addr {
    if ip == wire::mapped(ZERO_IP) {
        wire::mapped([127, 0, 0, 1])
    } else if ip == V6_ANY {
        wire::V6_LOOPBACK
    } else {
        ip
    }
}

/// (35단계) 이 소켓이 그 상대에게 보낼 수 있나요? IPV6_V6ONLY 소켓은 IPv4 상대에게 못 보내요.
fn check_dst(fam: Fam, dst: &Addr) -> Result<(), SysError> {
    if fam == Fam::V6Only && wire::is_v4(dst) { Err(SysError::NetUnreachable) } else { Ok(()) }
}

/// 읽는 쪽이 없는 곳에 썼어요: SIGPIPE(MSG_NOSIGNAL이면 빼고)와 EPIPE.
fn broken(nosignal: bool) -> SysResult {
    if !nosignal {
        scheduler::signal_self(scheduler::SIGPIPE);
    }
    Err(SysError::Pipe)
}

fn ticks_from_timeval(ptr: u64, len: u64) -> Result<u64, SysError> {
    if len < 16 {
        return Err(SysError::Invalid);
    }
    let b = syscall::user_bytes(ptr, 16)?;
    let sec = u64::from_le_bytes(b[0..8].try_into().unwrap());
    let usec = u64::from_le_bytes(b[8..16].try_into().unwrap());
    let tick_us = 1_000_000 / crate::pic::TIMER_HZ as u64;
    // (53단계) tv_sec가 -1처럼 아주 크면 더하다 넘쳐서 커널이 멈췄어요. 1000년쯤에서 잘라요(뒤에서 지금 시각을 또 더해요).
    Ok(sec.saturating_mul(crate::pic::TIMER_HZ as u64).saturating_add(usec.div_ceil(tick_us)).min(1 << 42))
}

fn timeval_from_ticks(ticks: u64) -> [u8; 16] {
    let hz = crate::pic::TIMER_HZ as u64;
    let mut b = [0u8; 16];
    b[0..8].copy_from_slice(&(ticks / hz).to_le_bytes());
    b[8..16].copy_from_slice(&((ticks % hz) * (1_000_000 / hz)).to_le_bytes());
    b
}

/// UDP 소켓이 아직 스택에 없으면 빈 포트로 만들어요(bind 없이 sendto한 경우).
fn ensure_udp(sock: &Socket) -> Result<u32, SysError> {
    let mut i = sock.inner.lock();
    if let Some(id) = i.udp {
        return Ok(id);
    }
    let fam = i.fam;
    let id = stack(|s| udp::bind_fam(s, 0, fam, wire::V6_ANY, OWNER))??;
    i.udp = Some(id);
    i.port = stack(|s| udp::local_port(s, id))?.unwrap_or(0);
    Ok(id)
}

/// 논블로킹 connect가 끝났는지 보고 상태를 정리해요. 끝났으면 Some(결과).
fn settle_connect(sock: &Socket) -> Option<Result<(), SysError>> {
    let mut i = sock.inner.lock();
    if !i.connecting {
        return Some(Ok(()));
    }
    let c = i.tcp.clone()?;
    let result = tcp::connect_result(&c)?;
    i.connecting = false;
    if let Err(e) = result {
        i.error = Some(e);
        i.tcp = None;
        drop(i);
        tcp::close(&c);
    }
    Some(result)
}

// ---------------------------------------------------------------------------
// 시스템 호출들
// ---------------------------------------------------------------------------

/// socket(종류, 모양, 프로토콜). AF_INET의 SOCK_STREAM(TCP)과 SOCK_DGRAM(UDP)만 돼요.
pub fn sys_socket(domain: u64, ty: u64, protocol: u64) -> SysResult {
    if domain == AF_NETLINK as u64 {
        // (19단계) NETLINK_ROUTE(0)만 있어요.
        if protocol != 0 || !matches!(ty & 0xf, SOCK_RAW | SOCK_DGRAM) {
            return Err(SysError::ProtoNoSupport);
        }
        return new_fd(Socket::new(Kind::Netlink), ty);
    }
    if domain == 1 {
        // (20단계) 진짜 AF_UNIX
        let t = (ty & 0xf) as u32;
        if !matches!(t, 1 | 2 | 5) || protocol != 0 {
            return Err(if protocol != 0 { SysError::ProtoNoSupport } else { SysError::Invalid });
        }
        return new_fd(Socket::new_unix(crate::unix::Unix::new(t)), ty);
    }
    if domain == crate::vsock::AF_VSOCK as u64 {
        return new_fd(Socket::new_vsock(crate::vsock::socket(ty, protocol)?), ty);
    }
    if domain != AF_INET as u64 && domain != AF_INET6 as u64 {
        return Err(SysError::AfNoSupport);
    }
    let v6 = domain == AF_INET6 as u64;
    let kind = match ty & 0xf {
        SOCK_STREAM if matches!(protocol, 0 | 6) => Kind::Stream,
        SOCK_DGRAM if matches!(protocol, 0 | 17) => Kind::Dgram,
        // (19단계) raw ICMP 소켓(ping). 리눅스처럼 root만 열 수 있어요. (35단계) IPv6은 ICMPv6(58)
        SOCK_RAW if (!v6 && protocol == 1) || (v6 && protocol == 58) => {
            if crate::vfs::cred().euid != 0 {
                return Err(SysError::Perm);
            }
            Kind::Raw
        }
        SOCK_STREAM | SOCK_DGRAM => return Err(SysError::ProtoNoSupport),
        _ => return Err(SysError::ProtoNoSupport), // 그 밖의 raw 소켓
    };
    if !net::stack_up() {
        return Err(SysError::NoDevice);
    }
    let sock = Socket::new(kind);
    if v6 {
        let mut i = sock.inner.lock();
        i.v6 = true;
        i.fam = Fam::V6;
        i.addr = V6_ANY;
    }
    if kind == Kind::Raw {
        let id = if v6 { stack(|s| net::icmp::raw6_open(s))? } else { stack(|s| net::icmp::raw_open(s))? };
        sock.inner.lock().raw = Some(id);
    }
    new_fd(sock, ty)
}

/// (20단계) socketpair(AF_UNIX, 모양, 0, sv[2]): 서로 이어진 소켓 두 개
pub fn sys_socketpair(domain: u64, ty: u64, protocol: u64, sv: u64) -> SysResult {
    if domain != 1 {
        return Err(SysError::OpNotSupp);
    }
    let t = (ty & 0xf) as u32;
    if !matches!(t, 1 | 2 | 5) {
        return Err(SysError::Invalid);
    }
    if protocol != 0 {
        return Err(SysError::ProtoNoSupport);
    }
    syscall::check_user(sv, 8, true)?;
    let (a, b) = crate::unix::socketpair(t);
    let fa = new_fd(Socket::new_unix(a), ty)?;
    let fb = match new_fd(Socket::new_unix(b), ty) {
        Ok(f) => f,
        Err(e) => {
            let _ = syscall::sys_close(fa);
            return Err(e);
        }
    };
    let mut out = [0u8; 8];
    out[0..4].copy_from_slice(&(fa as i32).to_le_bytes());
    out[4..8].copy_from_slice(&(fb as i32).to_le_bytes());
    crate::linux::write_user(sv, &out)?;
    Ok(0)
}

/// AF_UNIX 소켓이면 그 몸통
fn ux(sock: &Socket) -> Option<Arc<crate::unix::Unix>> {
    sock.ux.clone()
}

/// (53단계) AF_VSOCK 소켓이면 그 몸통
fn vs(sock: &Socket) -> Option<Arc<crate::vsock::Sock>> {
    sock.vs.clone()
}

fn new_fd(sock: Socket, flags: u64) -> SysResult {
    let open = OpenFile::new(Handle::Socket(Arc::new(sock)));
    if flags & SOCK_NONBLOCK != 0 {
        open.flags.fetch_or(crate::task::O_NONBLOCK, core::sync::atomic::Ordering::Relaxed);
    }
    let fd = syscall::alloc_fd(open)?;
    if flags & SOCK_CLOEXEC != 0 {
        crate::linux::set_cloexec(fd, true);
    }
    Ok(fd)
}

pub fn sys_bind(fd: u64, addr: u64, len: u64) -> SysResult {
    let sock = socket_of(fd)?;
    if let Some(u) = ux(&sock) {
        return crate::unix::bind(&u, addr, len);
    }
    if let Some(v) = vs(&sock) {
        return crate::vsock::bind(&v, addr, len);
    }
    match sock.kind() {
        Kind::Unix => return Err(SysError::OpNotSupp),
        Kind::Netlink => {
            // struct sockaddr_nl: 종류 u16 | 빈칸 u16 | pid u32 | 그룹 u32. pid 0이면 커널이 정해요(프로세스 번호).
            let b = syscall::user_bytes(addr, len.min(12))?;
            if b.len() < 8 {
                return Err(SysError::Invalid);
            }
            let pid = u32::from_le_bytes(b[4..8].try_into().unwrap());
            sock.inner.lock().nl_pid = if pid == 0 { scheduler::with_current(|t| t.tgid) as u32 } else { pid };
            return Ok(0);
        }
        Kind::Raw => return Ok(0),
        _ => {}
    }
    let v6 = sock.is_v6();
    let (family, ip, port) = read_addr(addr, len, v6)?;
    if family == AF_UNSPEC {
        return Err(SysError::AfNoSupport);
    }
    // (38단계) 정책: 정한 포트에 묶으려면 listen 규칙이 있어야 해요(포트 0은 언제나 돼요).
    if port != 0 {
        let proto = if sock.kind() == Kind::Dgram { crate::policy::Proto::Udp } else { crate::policy::Proto::Tcp };
        crate::policy::check_listen(proto, port)?;
    }
    if !wire::is_unspecified(&ip) {
        // (44단계 점검) DHCP로 받을 내 주소에 묶는 서버일 수 있어요. 첫 주소가 정해진 뒤에 봐요(정책 검사가 먼저예요).
        net::wait_first_address(&ip, 0)?;
        if !net::is_local_addr(&ip) {
            return Err(SysError::AddrNotAvail);
        }
    }
    let mut i = sock.inner.lock();
    let fam = i.fam;
    if i.udp.is_some() || i.tcp.is_some() || i.listener.is_some() || i.port != 0 {
        return Err(SysError::Invalid); // 이미 묶였어요.
    }
    match i.kind {
        Kind::Unix => return Err(SysError::OpNotSupp),
        Kind::Dgram => {
            let id = stack(|s| udp::bind_fam(s, port, fam, ip, OWNER))??;
            i.udp = Some(id);
            i.port = stack(|s| udp::local_port(s, id))?.unwrap_or(port);
        }
        Kind::Stream => {
            let port = stack(|s| {
                if port == 0 {
                    Ok(s.alloc_port())
                } else if tcp::port_in_use_by(port, fam) {
                    Err(SysError::AddrInUse)
                } else {
                    Ok(port)
                }
            })??;
            i.port = port;
        }
        Kind::Raw | Kind::Netlink => {}
    }
    i.addr = ip;
    Ok(0)
}

pub fn sys_listen(fd: u64, backlog: u64) -> SysResult {
    // (46단계) 음수는 리눅스처럼 "되는 만큼 많이"예요(listen(fd, -1)을 쓰는 프로그램이 있어요).
    let backlog = (backlog as u32).min(i32::MAX as u32) as u64;
    let sock = socket_of(fd)?;
    if let Some(u) = ux(&sock) {
        return crate::unix::listen(&u, backlog);
    }
    if let Some(v) = vs(&sock) {
        return crate::vsock::listen(&v, backlog);
    }
    let mut i = sock.inner.lock();
    if i.kind != Kind::Stream {
        return Err(SysError::OpNotSupp);
    }
    if i.tcp.is_some() {
        return Err(SysError::Invalid);
    }
    if let Some(l) = &i.listener {
        let backlog = (backlog as i32).clamp(1, 128) as usize;
        tcp::set_backlog(l, backlog);
        return Ok(0);
    }
    let backlog = (backlog as i32).clamp(1, 128) as usize;
    let port = i.port;
    // (38단계) 정책: 이 포트에서 기다려도 되나요? (묶지 않고 listen하면 아무 포트라 * 규칙이 있어야 해요)
    if crate::policy::active() {
        drop(i);
        crate::policy::check_listen(crate::policy::Proto::Tcp, port)?;
        i = sock.inner.lock();
    }
    let l = tcp::listen(port, i.fam, i.addr, OWNER, backlog)?;
    let port = l.port;
    i.listener = Some(l);
    i.port = port;
    crate::serial_println!("[socket] TCP 포트 {}에서 연결을 기다려요(listen)", port);
    Ok(0)
}

pub fn sys_accept(fd: u64, addr: u64, lenp: u64, flags: u64) -> SysResult {
    let sock = socket_of(fd)?;
    let nonblock = syscall::nonblocking(fd);
    if let Some(u) = ux(&sock) {
        let (server, name) = crate::unix::accept(&u, nonblock)?;
        let new_fd = new_fd(Socket::new_unix(server), flags)?;
        crate::unix::write_addr_pub(addr, lenp, &name)?;
        return Ok(new_fd);
    }
    if let Some(v) = vs(&sock) {
        return new_fd(Socket::new_vsock(crate::vsock::accept(&v, nonblock, addr, lenp)?), flags);
    }
    let (listener, timeout, v6, fam) = {
        let i = sock.inner.lock();
        (i.listener.clone().ok_or(SysError::Invalid)?, i.rcvtimeo, i.v6, i.fam)
    };
    let conn = twait(nonblock, timeout, listener.id, || tcp::accept(&listener, OWNER))?;
    let (local_ip, local_port, remote, remote_port) = tcp::endpoints(&conn);
    let new = Socket::new(Kind::Stream);
    {
        let mut i = new.inner.lock();
        i.tcp = Some(conn);
        i.addr = local_ip;
        i.port = local_port;
        i.v6 = v6;
        i.fam = fam;
    }
    // 번호를 못 받으면 new가 버려지면서(Drop) 연결도 닫혀요.
    let new_fd = new_fd(new, flags)?;
    write_addr(addr, lenp, remote, remote_port, v6)?;
    Ok(new_fd)
}

pub fn sys_connect(fd: u64, addr: u64, len: u64) -> SysResult {
    let sock = socket_of(fd)?;
    let nonblock = syscall::nonblocking(fd);
    if let Some(u) = ux(&sock) {
        return crate::unix::connect(&u, addr, len, nonblock);
    }
    if let Some(v) = vs(&sock) {
        return crate::vsock::connect(&v, addr, len, nonblock);
    }
    match sock.kind() {
        Kind::Netlink => return Ok(0),
        // (19단계) 묶인 AF_UNIX 소켓이 하나도 없으니, 어느 경로든 "그런 소켓 없음"이에요(syslog의 /dev/log 등).
        Kind::Unix => return Err(SysError::NotFound),
        Kind::Raw => {
            let (family, ip, _) = read_addr(addr, len, sock.is_v6())?;
            sock.inner.lock().peer = if family == AF_UNSPEC { None } else { Some((fix_dst(ip), 0)) };
            return Ok(0);
        }
        _ => {}
    }
    let (family, ip, port) = read_addr(addr, len, sock.is_v6())?;
    let fam = sock.inner.lock().fam;
    let kind = sock.kind();
    if kind == Kind::Dgram {
        // UDP의 connect는 "이제부터 이 상대와만"을 정할 뿐 패킷을 보내지 않아요. AF_UNSPEC이면 풀어요.
        if family == AF_UNSPEC {
            sock.inner.lock().peer = None;
            return Ok(0);
        }
        if port == 0 {
            return Err(SysError::Invalid);
        }
        check_dst(fam, &fix_dst(ip))?;
        // (44단계 점검) 뒤이은 getsockname이 내 주소를 말할 수 있게(프로그램들이 "내 IP"를 이렇게 알아내요)
        net::wait_first_address(&fix_dst(ip), 0)?;
        ensure_udp(&sock)?;
        sock.inner.lock().peer = Some((fix_dst(ip), port));
        return Ok(0);
    }
    if family == AF_UNSPEC {
        return Err(SysError::AfNoSupport);
    }
    check_dst(fam, &fix_dst(ip))?;
    // (38단계) 정책: 이 주소와 포트에 TCP로 접속해도 되나요?
    crate::policy::check_connect(crate::policy::Proto::Tcp, &fix_dst(ip), port)?;
    let mut timeout = sock.inner.lock().sndtimeo;
    if port != 0 && net::needs_first_address(&fix_dst(ip)) {
        // (44단계 점검) 부팅 직후: 첫 DHCP가 끝나기를 기다려요. 기다린 만큼 SO_SNDTIMEO에서 빼요.
        let start = net::now_ticks();
        net::wait_first_address(&fix_dst(ip), timeout)?;
        if timeout != 0 {
            timeout = timeout.saturating_sub(net::now_ticks() - start).max(1);
        }
    }
    let conn = {
        let mut i = sock.inner.lock();
        if i.listener.is_some() {
            return Err(SysError::Invalid);
        }
        if i.tcp.is_some() {
            drop(i);
            return match settle_connect(&sock) {
                None => Err(SysError::Already),
                Some(Ok(())) => {
                    if sock.inner.lock().tcp.is_some() { Err(SysError::IsConn) } else { Err(SysError::Invalid) }
                }
                Some(Err(e)) => Err(e),
            };
        }
        if port == 0 {
            return Err(SysError::ConnRefused);
        }
        let local_port = i.port;
        let conn = tcp::connect(OWNER, local_port, fix_dst(ip), port)?;
        i.tcp = Some(conn.clone());
        i.connecting = true;
        i.error = None;
        conn
    };
    net::kick();
    if nonblock {
        return Err(SysError::InProgress);
    }
    let timeout = if timeout == 0 { CONNECT_TIMEOUT_TICKS } else { timeout };
    match twait(false, timeout, conn.id, || tcp::connect_result(&conn)) {
        Ok(()) => {
            let mut i = sock.inner.lock();
            i.connecting = false;
            let (local_ip, local_port, _, _) = tcp::endpoints(&conn);
            i.addr = local_ip;
            i.port = local_port;
            Ok(0)
        }
        // 시그널: 연결 맺기는 계속돼요(리눅스와 같아요). 나중에 poll/SO_ERROR로 볼 수 있어요.
        Err(SysError::Interrupted) => Err(SysError::Interrupted),
        Err(e) => {
            let mut i = sock.inner.lock();
            i.connecting = false;
            i.tcp = None;
            drop(i);
            tcp::close(&conn);
            Err(if e == SysError::Again { SysError::TimedOut } else { e })
        }
    }
}

/// (44단계 점검) 데이터그램을 보내기 전에: 첫 DHCP가 아직이면 끝나기를 기다려요(net::wait_first_address).
/// bytes는 사용자 메모리를 빌린 것일 수 있고 자는 동안 바뀔 수 있어서, 기다려야 하면 먼저 복사해서 복사본을 돌려줘요.
fn wait_address(sock: &Socket, dst: &Addr, bytes: &[u8]) -> Result<Option<Vec<u8>>, SysError> {
    if !net::needs_first_address(dst) {
        return Ok(None);
    }
    let copy = bytes.to_vec();
    let timeout = sock.inner.lock().sndtimeo;
    net::wait_first_address(dst, timeout)?;
    Ok(Some(copy))
}

/// 보내기. TCP는 다 넣을 때까지(블로킹이면) 이어서, UDP는 데이터그램 하나.
pub fn send(sock: &Socket, bytes: &[u8], flags: u64, nonblock: bool, to: Option<(Addr, u16)>) -> SysResult {
    let nonblock = nonblock || flags & MSG_DONTWAIT != 0;
    let nosignal = flags & MSG_NOSIGNAL != 0;
    if let Some(u) = ux(sock) {
        return crate::unix::send(&u, bytes, Vec::new(), flags, nonblock, None);
    }
    if let Some(v) = vs(sock) {
        return crate::vsock::send(&v, bytes, flags, nonblock);
    }
    match sock.kind() {
        Kind::Unix => Err(SysError::NotConnected),
        Kind::Raw => {
            let (id, peer, v6, hops) = {
                let i = sock.inner.lock();
                (i.raw.ok_or(SysError::BadFd)?, i.peer, i.v6, i.hops)
            };
            let _ = id;
            let (dst, _) = to.or(peer).ok_or(SysError::DestAddrRequired)?;
            if bytes.len() > UDP_MAX + 8 {
                return Err(SysError::MsgSize);
            }
            let dst = fix_dst(dst);
            crate::policy::check_connect(crate::policy::Proto::Icmp, &dst, 0)?; // (38단계)
            if v6 {
                net::ipv6::raw_send(&dst, bytes, hops)?;
            } else {
                let v4 = wire::v4_of(&dst).ok_or(SysError::AfNoSupport)?;
                let copy = wait_address(sock, &dst, bytes)?;
                stack(|s| net::icmp::raw_send(s, v4, copy.as_deref().unwrap_or(bytes)))??;
            }
            net::kick();
            Ok(bytes.len() as u64)
        }
        Kind::Netlink => {
            let pid = netlink_pid(sock);
            let mut replies = Vec::new();
            crate::netif::netlink_request(bytes, pid, &mut replies)?;
            sock.inner.lock().nl_queue.extend(replies);
            Ok(bytes.len() as u64)
        }
        Kind::Dgram => {
            let id = ensure_udp(sock)?;
            let (peer, shut_wr, fam) = {
                let i = sock.inner.lock();
                (i.peer, i.shut_wr, i.fam)
            };
            if shut_wr {
                return broken(nosignal);
            }
            let (dst, port) = to.or(peer).ok_or(SysError::DestAddrRequired)?;
            check_dst(fam, &fix_dst(dst))?;
            // (38단계) 정책: 이 상대에게 UDP를 보내도 되나요? (데이터그램마다 봐요)
            crate::policy::check_connect(crate::policy::Proto::Udp, &fix_dst(dst), port)?;
            if bytes.len() > UDP_MAX {
                return Err(SysError::MsgSize);
            }
            let copy = wait_address(sock, &fix_dst(dst), bytes)?;
            stack(|s| udp::send(s, id, fix_dst(dst), port, copy.as_deref().unwrap_or(bytes)))??;
            net::kick();
            Ok(bytes.len() as u64)
        }
        Kind::Stream => {
            let (conn, shut_wr, connecting, timeout) = {
                let i = sock.inner.lock();
                (i.tcp.clone(), i.shut_wr, i.connecting, i.sndtimeo)
            };
            if shut_wr {
                return broken(nosignal);
            }
            let conn = conn.ok_or(SysError::NotConnected)?;
            if connecting {
                twait(nonblock, 0, conn.id, || tcp::connect_result(&conn))?;
                settle_connect(sock);
            }
            let mut done = 0;
            while done < bytes.len() {
                match twait(nonblock, timeout, conn.id, || match syscall::still_user(&bytes[done..], false) {
                    Ok(()) => tcp::send(&conn, &bytes[done..]),
                    Err(e) => Some(Err(e)),
                }) {
                    Ok(n) => done += n,
                    Err(_) if done > 0 => break,
                    Err(SysError::NotConnected | SysError::Pipe) => return broken(nosignal),
                    Err(e) => return Err(e),
                }
            }
            Ok(done as u64)
        }
    }
}

/// 받기. 돌려주는 값: (바이트 수, 보낸 곳)
pub fn recv(sock: &Socket, buf: &mut [u8], flags: u64, nonblock: bool) -> Result<(u64, Option<(Addr, u16)>), SysError> {
    recv_hop(sock, buf, flags, nonblock).map(|(n, from, _)| (n, from))
}

/// (35단계) recv와 같고, raw ICMPv6면 받은 패킷의 홉 제한도 줘요.
fn recv_hop(sock: &Socket, buf: &mut [u8], flags: u64, nonblock: bool) -> Result<(u64, Option<(Addr, u16)>, Option<u8>), SysError> {
    let nonblock = nonblock || flags & MSG_DONTWAIT != 0;
    let peek = flags & MSG_PEEK != 0;
    if let Some(v) = vs(sock) {
        return crate::vsock::recv(&v, crate::vsock::Buf::of(buf), flags, nonblock).map(|n| (n, None, None));
    }
    if flags & MSG_OOB != 0 {
        return Err(SysError::Invalid);
    }
    if let Some(u) = ux(sock) {
        // read()로 읽으면 함께 온 파일 번호는 버려요(리눅스와 같아요).
        let r = crate::unix::recv(&u, buf, flags, nonblock)?;
        let n = if flags & MSG_TRUNC != 0 { r.full } else { r.n };
        return Ok((n as u64, None, None));
    }
    match sock.kind() {
        Kind::Unix => Err(SysError::NotConnected),
        Kind::Raw => {
            let (id, timeout, v6) = {
                let i = sock.inner.lock();
                (i.raw.ok_or(SysError::BadFd)?, i.rcvtimeo, i.v6)
            };
            let (from, hop, data) = if v6 {
                wait(nonblock, timeout, |s| net::icmp::raw6_take(s, id, peek).map(Ok))?
            } else {
                let (from, data) = wait(nonblock, timeout, |s| net::icmp::raw_take(s, id, peek).map(Ok))?;
                (wire::mapped(from), 0, data)
            };
            syscall::still_user(buf, true)?;
            let n = data.len().min(buf.len());
            buf[..n].copy_from_slice(&data[..n]);
            let len = if flags & MSG_TRUNC != 0 { data.len() } else { n };
            Ok((len as u64, Some((from, 0)), v6.then_some(hop)))
        }
        Kind::Netlink => {
            let (nonblock, timeout) = (nonblock, sock.inner.lock().rcvtimeo);
            let deadline = if timeout == 0 { u64::MAX } else { net::now_ticks() + timeout };
            loop {
                let got = {
                    let mut i = sock.inner.lock();
                    if peek { i.nl_queue.front().cloned() } else { i.nl_queue.pop_front() }
                };
                if let Some(data) = got {
                    syscall::still_user(buf, true)?;
                    let n = data.len().min(buf.len());
                    buf[..n].copy_from_slice(&data[..n]);
                    let len = if flags & MSG_TRUNC != 0 { data.len() } else { n };
                    return Ok((len as u64, None, None));
                }
                // 답은 요청을 보낼 때 바로 만들어요. 비어 있으면 더 올 것이 없어요(알림 그룹은 없어요).
                if nonblock || net::now_ticks() >= deadline {
                    return Err(SysError::Again);
                }
                if scheduler::signal_pending() {
                    return Err(SysError::Interrupted);
                }
                scheduler::sleep(10);
            }
        }
        Kind::Dgram => {
            let id = ensure_udp(sock)?;
            let (peer, timeout) = {
                let i = sock.inner.lock();
                (i.peer, i.rcvtimeo)
            };
            loop {
                let d = wait(nonblock, timeout, |s| if peek { udp::peek(s, id) } else { udp::take(s, id) })?;
                // connect로 상대를 정했으면 다른 곳에서 온 건 버려요.
                if let Some((ip, port)) = peer {
                    if (d.from != ip && !(wire::is_loopback(&ip) && wire::is_loopback(&d.from))) || d.from_port != port {
                        if peek {
                            stack(|s| udp::take(s, id))?;
                        }
                        continue;
                    }
                }
                syscall::still_user(buf, true)?;
                let n = d.data.len().min(buf.len());
                buf[..n].copy_from_slice(&d.data[..n]);
                let len = if flags & MSG_TRUNC != 0 { d.data.len() } else { n };
                // (38단계) 정책 안: 믿는 DNS 서버의 답이면 도메인 규칙의 주소를 배워요.
                if crate::policy::active() {
                    crate::policy::snoop_dns(&d.from, d.from_port, &d.data);
                }
                return Ok((len as u64, Some((d.from, d.from_port)), None));
            }
        }
        Kind::Stream => {
            let (conn, shut_rd, connecting, timeout, listening) = {
                let i = sock.inner.lock();
                (i.tcp.clone(), i.shut_rd, i.connecting, i.rcvtimeo, i.listener.is_some())
            };
            if listening {
                return Err(SysError::NotConnected);
            }
            let conn = conn.ok_or(SysError::NotConnected)?;
            if shut_rd {
                return Ok((0, None, None));
            }
            if connecting {
                twait(nonblock, 0, conn.id, || tcp::connect_result(&conn))?;
                settle_connect(sock);
            }
            if buf.is_empty() {
                return Ok((0, None, None));
            }
            let mut done = 0;
            loop {
                let r = twait(nonblock, timeout, conn.id, || match syscall::still_user(&buf[done..], true) {
                    Ok(()) if peek => tcp::peek(&conn, &mut buf[done..]),
                    Ok(()) => tcp::recv(&conn, &mut buf[done..]),
                    Err(e) => Some(Err(e)),
                });
                match r {
                    Ok(0) => break,
                    Ok(n) => {
                        done += n;
                        if flags & MSG_WAITALL == 0 || peek || done == buf.len() {
                            break;
                        }
                    }
                    Err(_) if done > 0 => break,
                    Err(e) => return Err(e),
                }
            }
            Ok((done as u64, None, None))
        }
    }
}

pub fn sys_sendto(fd: u64, ptr: u64, len: u64, flags: u64, addr: u64, alen: u64) -> SysResult {
    let sock = socket_of(fd)?;
    let bytes = syscall::user_bytes(ptr, len.min(syscall::MAX_IO))?;
    if let Some(u) = ux(&sock) {
        let to = if addr != 0 { Some((addr, alen)) } else { None };
        return crate::unix::send(&u, bytes, Vec::new(), flags, syscall::nonblocking(fd), to);
    }
    if let Some(v) = vs(&sock).filter(|_| addr != 0 && alen as u32 != 0) {
        return Err(crate::vsock::no_dest(&v));
    }
    let to = if addr != 0 && matches!(sock.kind(), Kind::Dgram | Kind::Raw) {
        let (family, ip, port) = read_addr(addr, alen, sock.is_v6())?;
        if family == AF_UNSPEC {
            return Err(SysError::AfNoSupport);
        }
        if port == 0 && sock.kind() == Kind::Dgram {
            return Err(SysError::Invalid);
        }
        Some((ip, port))
    } else {
        None
    };
    send(&sock, bytes, flags, syscall::nonblocking(fd), to)
}

pub fn sys_recvfrom(fd: u64, ptr: u64, len: u64, flags: u64, addr: u64, lenp: u64) -> SysResult {
    let sock = socket_of(fd)?;
    if let Some(u) = ux(&sock) {
        let buf = syscall::user_bytes_mut(ptr, len.min(syscall::MAX_IO))?;
        let r = crate::unix::recv(&u, buf, flags, syscall::nonblocking(fd))?;
        if addr != 0 && lenp != 0 {
            if r.from.is_empty() && u.ty != crate::unix::SOCK_DGRAM {
                crate::linux::write_user(lenp, &0u32.to_le_bytes())?;
            } else {
                crate::unix::write_addr_pub(addr, lenp, &r.from)?;
            }
        }
        return Ok(if flags & MSG_TRUNC != 0 { r.full } else { r.n } as u64);
    }
    if let Some(v) = vs(&sock) {
        let n = crate::vsock::recv(&v, crate::vsock::Buf::User(ptr, len), flags, syscall::nonblocking(fd))?;
        if addr != 0 && lenp != 0 {
            crate::linux::write_user(lenp, &0u32.to_le_bytes())?; // 리눅스 vsock 스트림은 보낸 곳을 적지 않아요.
        }
        return Ok(n);
    }
    if flags & MSG_WAITALL != 0 && flags & MSG_PEEK == 0 && sock.kind() == Kind::Stream && len > syscall::MAX_IO {
        // MSG_WAITALL로 아주 큰 버퍼를 주면 64 KiB씩 나눠 채워요(한 번에 빌려 올 수 있는 사용자 메모리 한도).
        let mut done = 0;
        while done < len {
            let chunk = (len - done).min(syscall::MAX_IO);
            let buf = syscall::user_bytes_mut(ptr + done, chunk)?;
            match recv(&sock, buf, flags, syscall::nonblocking(fd)) {
                Ok((0, _)) => break,
                Ok((n, _)) => done += n,
                Err(_) if done > 0 => break,
                Err(e) => return Err(e),
            }
        }
        return Ok(done);
    }
    let buf = syscall::user_bytes_mut(ptr, len.min(syscall::MAX_IO))?;
    let (n, from) = recv(&sock, buf, flags, syscall::nonblocking(fd))?;
    if sock.kind() == Kind::Netlink {
        write_nl_addr(addr, lenp, 0)?;
        return Ok(n);
    }
    let v6 = sock.is_v6();
    match from {
        Some((ip, port)) => write_addr(addr, lenp, ip, port, v6)?,
        None if addr != 0 => {
            let none = if v6 { V6_ANY } else { wire::mapped(ZERO_IP) };
            let (_, _, ip, port) = peer_of(&sock).unwrap_or((none, 0, none, 0));
            write_addr(addr, lenp, ip, port, v6)?;
        }
        None => {}
    }
    Ok(n)
}

/// struct msghdr: name, namelen(u32), iov, iovlen, control, controllen, flags(u32)
fn read_msghdr(msg: u64) -> Result<(u64, u64, u64, u64), SysError> {
    let b = syscall::user_bytes(msg, 56)?;
    let name = u64::from_le_bytes(b[0..8].try_into().unwrap());
    let namelen = u32::from_le_bytes(b[8..12].try_into().unwrap()) as u64;
    let iov = u64::from_le_bytes(b[16..24].try_into().unwrap());
    let iovlen = u64::from_le_bytes(b[24..32].try_into().unwrap());
    Ok((name, namelen, iov, iovlen.min(1024)))
}

fn iov_parts(iov: u64, count: u64) -> Result<Vec<(u64, u64)>, SysError> {
    let mut parts = Vec::new();
    for k in 0..count {
        let base = crate::linux::read_u64(iov + k * 16)?;
        let len = crate::linux::read_u64(iov + k * 16 + 8)?;
        if len > i64::MAX as u64 {
            return Err(SysError::Invalid); // (46단계) 리눅스처럼 음수 길이는 EINVAL
        }
        parts.push((base, len));
    }
    Ok(parts)
}

/// sendmsg: 여러 조각을 한 덩어리로 모아 send와 같이 보내요. 제어 메시지(cmsg)는 안 봐요.
pub fn sys_sendmsg(fd: u64, msg: u64, flags: u64) -> SysResult {
    let sock = socket_of(fd)?;
    let (name, namelen, iov, iovlen) = read_msghdr(msg)?;
    let mut data = Vec::new();
    // (46단계) 스트림은 한 번에 보낼 만큼만 모으고 보낸 수를 돌려줘요(send와 같아요). 데이터그램은 자를 수 없어 EMSGSIZE예요.
    let stream = match ux(&sock) {
        Some(u) => u.ty == crate::unix::SOCK_STREAM,
        None => sock.kind() == Kind::Stream,
    };
    for (base, len) in iov_parts(iov, iovlen)? {
        let room = syscall::MAX_IO - data.len() as u64;
        if len > room && !stream {
            return Err(SysError::MsgSize);
        }
        data.extend_from_slice(syscall::user_bytes(base, len.min(room))?);
        if len >= room && stream {
            break;
        }
    }
    if let Some(u) = ux(&sock) {
        // (20단계) 제어 메시지: SCM_RIGHTS(파일 번호 건네기)
        let control = crate::linux::read_u64(msg + 32)?;
        let clen = crate::linux::read_u64(msg + 40)?;
        let fds = crate::unix::read_rights(control, clen)?;
        let to = if name != 0 && namelen > 0 { Some((name, namelen)) } else { None };
        return crate::unix::send(&u, &data, fds, flags, syscall::nonblocking(fd), to);
    }
    if let Some(v) = vs(&sock).filter(|_| name != 0 && namelen != 0) {
        return Err(crate::vsock::no_dest(&v));
    }
    let to = if name != 0 && matches!(sock.kind(), Kind::Dgram | Kind::Raw) {
        let (_, ip, port) = read_addr(name, namelen, sock.is_v6())?;
        Some((ip, port))
    } else {
        None
    };
    send(&sock, &data, flags, syscall::nonblocking(fd), to)
}

/// recvmsg: 받은 것을 여러 조각에 나눠 담아요.
pub fn sys_recvmsg(fd: u64, msg: u64, flags: u64) -> SysResult {
    let sock = socket_of(fd)?;
    let (name, _namelen, iov, iovlen) = read_msghdr(msg)?;
    let parts = iov_parts(iov, iovlen)?;
    // (53단계) 길이들은 사용자가 준 수라서 더하다 넘칠 수 있어요(넘치면 커널이 멈췄어요).
    let total: u64 = parts.iter().fold(0u64, |n, p| n.saturating_add(p.1)).min(syscall::MAX_IO);
    let mut buf = alloc::vec![0u8; total as usize];
    if let Some(u) = ux(&sock) {
        let r = crate::unix::recv(&u, &mut buf, flags, syscall::nonblocking(fd))?;
        let mut at = 0;
        for (base, len) in parts {
            if at >= r.n {
                break;
            }
            let k = (len as usize).min(r.n - at);
            crate::linux::write_user(base, &buf[at..at + k])?;
            at += k;
        }
        if name != 0 && (!r.from.is_empty() || u.ty == crate::unix::SOCK_DGRAM) {
            crate::unix::write_addr_pub(name, msg + 8, &r.from)?;
        } else {
            crate::linux::write_user(msg + 8, &0u32.to_le_bytes())?;
        }
        let control = crate::linux::read_u64(msg + 32)?;
        let room = crate::linux::read_u64(msg + 40)?;
        let (used, mut mflags) = crate::unix::write_control(control, room, r.fds, r.cred, flags)?;
        mflags |= crate::unix::trunc_flag(r.truncated);
        crate::linux::write_user(msg + 40, &used.to_le_bytes())?;
        crate::linux::write_user(msg + 48, &mflags.to_le_bytes())?;
        return Ok(if flags & MSG_TRUNC != 0 { r.full } else { r.n } as u64);
    }
    let (n, from, hop) = recv_hop(&sock, &mut buf, flags & !MSG_TRUNC, syscall::nonblocking(fd))?;
    let n = (n as usize).min(buf.len());
    let mut at = 0;
    for (base, len) in parts {
        if at >= n {
            break;
        }
        let k = (len as usize).min(n - at);
        crate::linux::write_user(base, &buf[at..at + k])?;
        at += k;
    }
    if name != 0 && sock.kind() == Kind::Netlink {
        write_nl_addr(name, msg + 8, 0)?;
    } else if name != 0 && sock.vs.is_none() {
        let v6 = sock.is_v6();
        let none = if v6 { V6_ANY } else { wire::mapped(ZERO_IP) };
        let (ip, port) = from.or_else(|| peer_of(&sock).map(|p| (p.2, p.3))).unwrap_or((none, 0));
        write_addr(name, msg + 8, ip, port, v6)?;
    } else {
        crate::linux::write_user(msg + 8, &0u32.to_le_bytes())?;
    }
    // (35단계) IPV6_RECVHOPLIMIT: 제어 메시지 하나(cmsg_len 20 | 수준 41 | 종류 52 또는 8 | int)
    let mut used = 0u64;
    let hop_cmsg = sock.inner.lock().hop_cmsg;
    if let Some(hop) = hop.filter(|_| hop_cmsg != 0) {
        let control = crate::linux::read_u64(msg + 32)?;
        let room = crate::linux::read_u64(msg + 40)?;
        if control != 0 && room >= 24 {
            let mut c = [0u8; 24];
            c[0..8].copy_from_slice(&20u64.to_le_bytes());
            c[8..12].copy_from_slice(&41i32.to_le_bytes());
            c[12..16].copy_from_slice(&hop_cmsg.to_le_bytes());
            c[16..20].copy_from_slice(&(hop as i32).to_le_bytes());
            crate::linux::write_user(control, &c)?;
            used = 24;
        }
    }
    // msg_controllen, msg_flags = 0
    crate::linux::write_user(msg + 40, &used.to_le_bytes())?;
    crate::linux::write_user(msg + 48, &0u32.to_le_bytes())?;
    Ok(n as u64)
}

pub fn sys_shutdown(fd: u64, how: u64) -> SysResult {
    let sock = socket_of(fd)?;
    if how > 2 {
        return Err(SysError::Invalid);
    }
    if let Some(u) = ux(&sock) {
        return crate::unix::shutdown(&u, how);
    }
    if let Some(v) = vs(&sock) {
        return crate::vsock::shutdown(&v, how);
    }
    let mut i = sock.inner.lock();
    // 듣는 소켓: 읽기를 닫으면 리눅스처럼 듣기를 그만둬요(accept에서 자던 스레드는 깨어나 EINVAL). 쓰기만 닫으면 아무 일도 없어요.
    if i.listener.is_some() {
        if how != 1 {
            let l = i.listener.take().unwrap();
            drop(i);
            tcp::close_listener(&l);
            net::kick();
            net::wake_users();
        }
        return Ok(0);
    }
    if i.kind == Kind::Stream && i.tcp.is_none() {
        return Err(SysError::NotConnected);
    }
    // (46단계) 상대를 정하지 않은 UDP: 리눅스처럼 표시는 하고 ENOTCONN이라고 답해요.
    let done = if i.kind == Kind::Dgram && i.peer.is_none() { Err(SysError::NotConnected) } else { Ok(0) };
    if how == 0 || how == 2 {
        i.shut_rd = true;
    }
    if how == 1 || how == 2 {
        i.shut_wr = true;
        if let Some(c) = i.tcp.clone() {
            drop(i);
            tcp::shutdown_write(&c);
            net::kick();
            net::wake_users();
            return Ok(0);
        }
    }
    drop(i);
    net::kick();
    net::wake_users();
    done
}

/// (내 주소, 내 포트, 상대 주소, 상대 포트). 상대가 없으면 None.
fn peer_of(sock: &Socket) -> Option<(Addr, u16, Addr, u16)> {
    let i = sock.inner.lock();
    if let Some(c) = &i.tcp {
        if i.connecting {
            return None;
        }
        return Some(tcp::endpoints(c));
    }
    i.peer.map(|(ip, port)| (i.addr, i.port, ip, port))
}

/// (19단계) 넷링크 소켓의 내 주소(pid). bind 전이면 지금 정해요.
fn netlink_pid(sock: &Socket) -> u32 {
    let mut i = sock.inner.lock();
    if i.nl_pid == 0 {
        i.nl_pid = scheduler::with_current(|t| t.tgid) as u32;
    }
    i.nl_pid
}

/// struct sockaddr_nl(12바이트): AF_NETLINK | 0 | pid | 그룹 0
fn write_nl_addr(ptr: u64, lenp: u64, pid: u32) -> Result<(), SysError> {
    if ptr == 0 || lenp == 0 {
        return Ok(());
    }
    let len = u32::from_le_bytes(syscall::user_bytes(lenp, 4)?.try_into().unwrap()) as usize;
    let mut b = [0u8; 12];
    b[0..2].copy_from_slice(&AF_NETLINK.to_le_bytes());
    b[4..8].copy_from_slice(&pid.to_le_bytes());
    let n = len.min(12);
    if n > 0 {
        crate::linux::write_user(ptr, &b[..n])?;
    }
    crate::linux::write_user(lenp, &12u32.to_le_bytes())
}

pub fn sys_getsockname(fd: u64, addr: u64, lenp: u64) -> SysResult {
    let sock = socket_of(fd)?;
    if let Some(u) = ux(&sock) {
        return crate::unix::getsockname(&u, addr, lenp);
    }
    if let Some(v) = vs(&sock) {
        return crate::vsock::getsockname(&v, addr, lenp);
    }
    if sock.kind() == Kind::Netlink {
        let pid = netlink_pid(&sock);
        write_nl_addr(addr, lenp, pid)?;
        return Ok(0);
    }
    let (ip, port) = match peer_of(&sock) {
        Some((ip, port, _, _)) if sock.inner.lock().tcp.is_some() => (ip, port),
        _ => {
            let i = sock.inner.lock();
            (i.addr, i.port)
        }
    };
    write_addr(addr, lenp, ip, port, sock.is_v6())?;
    Ok(0)
}

pub fn sys_getpeername(fd: u64, addr: u64, lenp: u64) -> SysResult {
    let sock = socket_of(fd)?;
    if let Some(u) = ux(&sock) {
        return crate::unix::getpeername(&u, addr, lenp);
    }
    if let Some(v) = vs(&sock) {
        return crate::vsock::getpeername(&v, addr, lenp);
    }
    let (_, _, ip, port) = peer_of(&sock).ok_or(SysError::NotConnected)?;
    write_addr(addr, lenp, ip, port, sock.is_v6())?;
    Ok(0)
}

const SOL_SOCKET: u64 = 1;
const IPPROTO_IP: u64 = 0;
const IPPROTO_TCP: u64 = 6;
const SO_REUSEADDR: u64 = 2;
const SO_TYPE: u64 = 3;
const SO_ERROR: u64 = 4;
const SO_BROADCAST: u64 = 6;
const SO_SNDBUF: u64 = 7;
const SO_RCVBUF: u64 = 8;
const SO_KEEPALIVE: u64 = 9;
const SO_LINGER: u64 = 13;
const SO_REUSEPORT: u64 = 15;
const SO_RCVTIMEO: u64 = 20;
const SO_SNDTIMEO: u64 = 21;
const SO_ACCEPTCONN: u64 = 30;
const SO_DOMAIN: u64 = 39;
const SO_PROTOCOL: u64 = 38;
const IPPROTO_IPV6: u64 = 41;
const IPV6_UNICAST_HOPS: u64 = 16;
const IPV6_V6ONLY: u64 = 26;
const IPV6_RECVHOPLIMIT: u64 = 51;
const IPV6_2292HOPLIMIT: u64 = 8;
const SOL_ICMPV6: u64 = 58;
const ICMP6_FILTER: u64 = 1;
const TCP_NODELAY: u64 = 1;
const TCP_MAXSEG: u64 = 2;

fn read_int(ptr: u64, len: u64) -> Result<i32, SysError> {
    if len < 4 {
        return Err(SysError::Invalid);
    }
    Ok(i32::from_le_bytes(syscall::user_bytes(ptr, 4)?.try_into().unwrap()))
}

pub fn sys_setsockopt(fd: u64, level: u64, name: u64, val: u64, len: u64) -> SysResult {
    let sock = socket_of(fd)?;
    if let Some(u) = ux(&sock) {
        // SO_PASSCRED만 뜻이 있어요. 나머지(버퍼 크기, 시간 제한 등)는 받아 두기만 해요.
        if level == SOL_SOCKET && name == 16 {
            crate::unix::set_passcred(&u, read_int(val, len)? != 0);
        }
        return if level == SOL_SOCKET { Ok(0) } else { Err(SysError::NoProtoOpt) };
    }
    if let Some(v) = vs(&sock) {
        return crate::vsock::setsockopt(&v, level, name, val, len);
    }
    let mut i = sock.inner.lock();
    match (level, name) {
        (SOL_SOCKET, SO_REUSEADDR | SO_REUSEPORT) => i.reuseaddr = read_int(val, len)? != 0,
        (SOL_SOCKET, SO_KEEPALIVE) => i.keepalive = read_int(val, len)? != 0,
        (SOL_SOCKET, SO_BROADCAST) => i.broadcast = read_int(val, len)? != 0,
        // 버퍼 크기는 정해져 있어요(TCP 받기 32 KiB, 보내기 16 KiB). 바꿨다고만 해요.
        (SOL_SOCKET, SO_SNDBUF | SO_RCVBUF) => {
            read_int(val, len)?;
        }
        (SOL_SOCKET, SO_LINGER) => {}
        (SOL_SOCKET, SO_RCVTIMEO) => i.rcvtimeo = ticks_from_timeval(val, len)?,
        (SOL_SOCKET, SO_SNDTIMEO) => i.sndtimeo = ticks_from_timeval(val, len)?,
        // 우리 TCP는 데이터를 모으지 않고 바로 보내요. 그래서 NODELAY는 언제나 켜진 셈이에요.
        (IPPROTO_TCP, TCP_NODELAY) => i.nodelay = read_int(val, len)? != 0,
        (IPPROTO_TCP, _) => {}
        (IPPROTO_IP, _) => {} // IP_TOS, IP_TTL 등: 받아 두기만 해요.
        // (35단계) IPv6 옵션
        (IPPROTO_IPV6, _) if !i.v6 => return Err(SysError::NoProtoOpt),
        (IPPROTO_IPV6, IPV6_V6ONLY) => {
            if i.port != 0 || i.tcp.is_some() {
                return Err(SysError::Invalid); // 묶은 뒤에는 못 바꿔요(리눅스와 같아요).
            }
            i.fam = if read_int(val, len)? != 0 { Fam::V6Only } else { Fam::V6 };
        }
        // busybox ping6는 옛 IPV6_2292HOPLIMIT(8)로 켜고, 제어 메시지도 그 종류로 받아요.
        (IPPROTO_IPV6, IPV6_RECVHOPLIMIT | IPV6_2292HOPLIMIT) => {
            let on = read_int(val, len)? != 0;
            i.hop_cmsg = if !on { 0 } else if name == IPV6_2292HOPLIMIT { 8 } else { 52 };
        }
        (IPPROTO_IPV6, IPV6_UNICAST_HOPS) => {
            let v = read_int(val, len)?;
            i.hops = if v < 0 { 64 } else { v.min(255) as u8 };
        }
        (IPPROTO_IPV6, _) => {}
        (SOL_ICMPV6, ICMP6_FILTER) => {
            let id = i.raw.filter(|_| i.v6).ok_or(SysError::NoProtoOpt)?;
            if len < 32 {
                return Err(SysError::Invalid);
            }
            let b = syscall::user_bytes(val, 32)?;
            let f: [u32; 8] = core::array::from_fn(|k| u32::from_le_bytes(b[4 * k..4 * k + 4].try_into().unwrap()));
            drop(i);
            stack(|s| net::icmp::raw6_set_filter(s, id, f))?;
            return Ok(0);
        }
        (1 | 255 | 270, _) => {} // (19단계) IPPROTO_ICMP, SOL_RAW, SOL_NETLINK: 받아 두기만 해요.
        _ => return Err(SysError::NoProtoOpt),
    }
    Ok(0)
}

pub fn sys_getsockopt(fd: u64, level: u64, name: u64, val: u64, lenp: u64) -> SysResult {
    let sock = socket_of(fd)?;
    if let Some(v) = vs(&sock) {
        return crate::vsock::getsockopt(&v, level, name, val, lenp);
    }
    let len = u32::from_le_bytes(syscall::user_bytes(lenp, 4)?.try_into().unwrap()) as usize;
    if let Some(u) = ux(&sock) {
        if level == SOL_SOCKET {
            if let Some(v) = crate::unix::sockopt(&u, name) {
                let n = len.min(v.len());
                crate::linux::write_user(val, &v[..n])?;
                crate::linux::write_user(lenp, &(n as u32).to_le_bytes())?;
                return Ok(0);
            }
        }
        if !matches!((level, name), (SOL_SOCKET, SO_RCVTIMEO | SO_SNDTIMEO)) {
            return Err(SysError::NoProtoOpt);
        }
    }
    if matches!((level, name), (SOL_SOCKET, SO_RCVTIMEO | SO_SNDTIMEO)) {
        let ticks = {
            let i = sock.inner.lock();
            if name == SO_RCVTIMEO { i.rcvtimeo } else { i.sndtimeo }
        };
        let b = timeval_from_ticks(ticks);
        let n = len.min(16);
        crate::linux::write_user(val, &b[..n])?;
        crate::linux::write_user(lenp, &(n as u32).to_le_bytes())?;
        return Ok(0);
    }
    if level == SOL_SOCKET && name == SO_ERROR {
        settle_connect(&sock);
    }
    let value: i32 = {
        let mut i = sock.inner.lock();
        match (level, name) {
            (SOL_SOCKET, SO_TYPE) => match i.kind { Kind::Stream => 1, Kind::Dgram => 2, _ => 3 },
            (SOL_SOCKET, SO_DOMAIN) => if i.kind == Kind::Netlink { AF_NETLINK as i32 } else if i.v6 { AF_INET6 as i32 } else { AF_INET as i32 },
            (SOL_SOCKET, SO_PROTOCOL) => match i.kind { Kind::Stream => 6, Kind::Dgram => 17, Kind::Raw => if i.v6 { 58 } else { 1 }, Kind::Netlink | Kind::Unix => 0 },
            (IPPROTO_IPV6, IPV6_V6ONLY) if i.v6 => (i.fam == Fam::V6Only) as i32,
            (IPPROTO_IPV6, IPV6_RECVHOPLIMIT) if i.v6 => (i.hop_cmsg == 52) as i32,
            (IPPROTO_IPV6, IPV6_2292HOPLIMIT) if i.v6 => (i.hop_cmsg == 8) as i32,
            (IPPROTO_IPV6, IPV6_UNICAST_HOPS) if i.v6 => i.hops as i32,
            (SOL_SOCKET, SO_ERROR) => {
                let e = i.error.take().or_else(|| {
                    i.tcp.as_ref().and_then(|c| tcp::error_of(c))
                });
                e.map_or(0, |e| e as i32)
            }
            (SOL_SOCKET, SO_REUSEADDR | SO_REUSEPORT) => i.reuseaddr as i32,
            (SOL_SOCKET, SO_KEEPALIVE) => i.keepalive as i32,
            (SOL_SOCKET, SO_BROADCAST) => i.broadcast as i32,
            (SOL_SOCKET, SO_SNDBUF) => 16 * 1024,
            (SOL_SOCKET, SO_RCVBUF) => 32 * 1024,
            (SOL_SOCKET, SO_ACCEPTCONN) => i.listener.is_some() as i32,
            (SOL_SOCKET, SO_LINGER) => 0,
            (IPPROTO_TCP, TCP_NODELAY) => i.nodelay as i32,
            (IPPROTO_TCP, TCP_MAXSEG) => if i.v6 { 1440 } else { 1460 },
            _ => return Err(SysError::NoProtoOpt),
        }
    };
    let n = len.min(4);
    crate::linux::write_user(val, &value.to_le_bytes()[..n])?;
    crate::linux::write_user(lenp, &(n as u32).to_le_bytes())?;
    Ok(0)
}

/// poll/select가 묻는 "지금 무엇을 할 수 있나"(POLLIN 등 비트)
/// (17단계) 이 소켓을 기다리며 잘 때 어떤 네트워크 일에 깨면 되는지(net::key_bit).
pub fn net_mask(sock: &Socket) -> u64 {
    if sock.ux.is_some() || sock.vs.is_some() {
        return 0; // AF_UNIX와 AF_VSOCK은 파이프처럼 깨워요(네트워크 일과 상관없어요).
    }
    let i = sock.inner.lock();
    if i.kind != Kind::Stream {
        return !0;
    }
    if let Some(l) = &i.listener {
        net::key_bit(l.id)
    } else if let Some(c) = &i.tcp {
        net::key_bit(c.id)
    } else {
        !0
    }
}

pub fn poll_bits(sock: &Socket) -> u16 {
    if let Some(u) = &sock.ux {
        return crate::unix::poll_bits(u);
    }
    if let Some(v) = &sock.vs {
        return crate::vsock::poll_bits(v);
    }
    let (kind, udp, tcp, listener, connecting, shut_rd, shut_wr) = {
        let i = sock.inner.lock();
        (i.kind, i.udp, i.tcp.clone(), i.listener.clone(), i.connecting, i.shut_rd, i.shut_wr)
    };
    match kind {
        Kind::Unix => 0,
        Kind::Raw => {
            let (id, v6) = {
                let i = sock.inner.lock();
                (i.raw, i.v6)
            };
            let readable = id.is_some_and(|id| {
                net::with_stack(|s| if v6 { net::icmp::raw6_peek_len(s, id) } else { net::icmp::raw_peek_len(s, id) }).flatten().is_some()
            });
            POLLOUT | if readable { POLLIN } else { 0 }
        }
        Kind::Netlink => POLLOUT | if sock.inner.lock().nl_queue.is_empty() { 0 } else { POLLIN },
        Kind::Dgram => {
            let readable = udp.is_some_and(|id| net::with_stack(|s| udp::peek_len(s, id)).flatten().is_some());
            let mut bits = POLLOUT;
            if readable || shut_rd {
                bits |= POLLIN;
            }
            bits
        }
        Kind::Stream => {
            if let Some(l) = listener {
                return if tcp::accept_ready(&l) { POLLIN } else { 0 };
            }
            let Some(conn) = tcp else {
                // 연결이 없는 TCP 소켓(만들기만 함, 또는 connect 실패): 리눅스처럼 OUT|HUP
                let failed = sock.inner.lock().error.is_some();
                return POLLOUT | POLLHUP | if failed { POLLERR } else { 0 };
            };
            if connecting {
                return match tcp::connect_result(&conn) {
                    None => 0,
                    Some(Ok(())) => POLLOUT,
                    Some(Err(_)) => POLLOUT | POLLERR | POLLHUP,
                };
            }
            let (r, w, e, closed) = tcp::readiness(&conn);
            let mut bits = 0;
            if r || shut_rd {
                bits |= POLLIN;
            }
            if w && !shut_wr {
                bits |= POLLOUT;
            }
            if e {
                bits |= POLLERR;
            }
            if closed {
                bits |= POLLHUP;
            }
            bits
        }
    }
}

/// FIONREAD: 지금 바로 읽을 수 있는 바이트 수
pub fn pending(sock: &Socket) -> usize {
    if let Some(u) = &sock.ux {
        return crate::unix::pending(u);
    }
    if let Some(v) = &sock.vs {
        return crate::vsock::pending(v);
    }
    let (udp, tcp, raw, v6) = {
        let i = sock.inner.lock();
        if i.kind == Kind::Netlink {
            return i.nl_queue.front().map_or(0, |d| d.len());
        }
        (i.udp, i.tcp.clone(), i.raw, i.v6)
    };
    if let Some(id) = raw {
        return net::with_stack(|s| if v6 { net::icmp::raw6_peek_len(s, id) } else { net::icmp::raw_peek_len(s, id) }.unwrap_or(0)).unwrap_or(0);
    }
    if let Some(c) = tcp {
        return tcp::pending_bytes(&c);
    }
    net::with_stack(|s| {
        if let Some(id) = udp {
            udp::peek_len(s, id).unwrap_or(0)
        } else {
            0
        }
    })
    .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// (30단계) 커널 기록(audit.rs)이 묻는 것들
// ---------------------------------------------------------------------------

fn ip_text(ip: Addr, port: u16) -> alloc::string::String {
    alloc::format!("{}:{}", wire::AddrFmt(ip), port)
}

/// 소켓 종류 이름. 넷링크(ip, ifconfig가 커널에 묻는 통로)는 None: 적지 않아요.
pub fn audit_proto(fd: u64) -> Option<&'static str> {
    let sock = socket_of(fd).ok()?;
    if sock.ux.is_some() {
        return Some("unix");
    }
    if sock.vs.is_some() {
        return Some("vsock");
    }
    match sock.kind() {
        Kind::Stream => Some("tcp"),
        Kind::Dgram => Some("udp"),
        Kind::Raw => Some("icmp"),
        Kind::Unix => Some("unix"),
        Kind::Netlink => None,
    }
}

/// struct sockaddr를 글자로: "1.2.3.4:80", "unix:/run/x.sock", 추상 이름은 "unix:@name".
/// AF_UNSPEC(UDP 연결 풀기)이나 읽을 수 없는 주소는 None.
pub fn audit_addr(ptr: u64, len: u64) -> Option<alloc::string::String> {
    if ptr == 0 || len < 2 {
        return None;
    }
    let b = syscall::user_bytes(ptr, len.min(110)).ok()?;
    let family = u16::from_le_bytes([b[0], b[1]]);
    match family {
        AF_INET if b.len() >= 8 => Some(ip_text(wire::mapped([b[4], b[5], b[6], b[7]]), u16::from_be_bytes([b[2], b[3]]))),
        AF_INET6 if b.len() >= 24 => Some(ip_text(wire::ip6_at(&b, 8), u16::from_be_bytes([b[2], b[3]]))),
        crate::vsock::AF_VSOCK => crate::vsock::audit_addr(b),
        1 => {
            let path = &b[2..];
            if path.is_empty() {
                return Some(alloc::string::String::from("unix:"));
            }
            if path[0] == 0 {
                let name = &path[1..];
                return Some(alloc::format!("unix:@{}", alloc::string::String::from_utf8_lossy(name)));
            }
            let end = path.iter().position(|&c| c == 0).unwrap_or(path.len());
            Some(alloc::format!("unix:{}", alloc::string::String::from_utf8_lossy(&path[..end])))
        }
        _ => None,
    }
}

/// listen 뒤: 이 소켓이 기다리는 TCP(또는 vsock) 포트
pub fn audit_local_port(fd: u64) -> Option<u32> {
    let sock = socket_of(fd).ok()?;
    if let Some(v) = &sock.vs {
        return crate::vsock::audit_local_port(v);
    }
    if sock.ux.is_some() {
        return None;
    }
    let i = sock.inner.lock();
    (i.port != 0).then_some(i.port as u32)
}

/// accept 뒤: 새 연결의 상대 주소(TCP, vsock만)
pub fn audit_peer(fd: u64) -> Option<alloc::string::String> {
    let sock = socket_of(fd).ok()?;
    if let Some(v) = &sock.vs {
        return crate::vsock::audit_peer(v);
    }
    if sock.ux.is_some() {
        return None;
    }
    let conn = sock.inner.lock().tcp.clone()?;
    let (_, _, remote, remote_port) = tcp::endpoints(&conn);
    Some(ip_text(remote, remote_port))
}

/// sendto의 상대가 이 소켓에서 처음(바로 앞과 다른) 상대인가요? 맞으면 기억하고 true.
pub fn audit_new_dest(fd: u64, ptr: u64, len: u64) -> bool {
    let Ok(sock) = socket_of(fd) else { return false };
    if sock.ux.is_some() || !matches!(sock.kind(), Kind::Dgram | Kind::Raw) {
        return false;
    }
    let Ok((family, ip, port)) = read_addr(ptr, len, sock.is_v6()) else { return false };
    if family == AF_UNSPEC {
        return false;
    }
    let mut i = sock.inner.lock();
    if i.audit_dest == Some((ip, port)) {
        return false;
    }
    i.audit_dest = Some((ip, port));
    true
}
