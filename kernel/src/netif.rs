//! (19단계) 네트워크 장치 정보: 리눅스 프로그램(ifconfig, route, ip)이 장치를 보고 바꾸는 두 가지 길.
//!
//!   1. 소켓에 ioctl(SIOCGIFCONF, SIOCGIFADDR, SIOCSIFADDR, SIOCADDRT ...): 옛 방식, busybox ifconfig와 route
//!   2. 넷링크 소켓(socket(AF_NETLINK, SOCK_RAW, NETLINK_ROUTE)): 요즘 방식, busybox ip
//!
//! 장치는 둘이에요. lo(1번, 127.0.0.1/8)와 eth0(2번, 네트워크 카드, DHCP나 고정 주소).
//! 바꿀 수 있는 것: eth0의 주소와 마스크, 기본 게이트웨이(root만). 장치를 켜고 끄는 것은 "됐다"고만 해요.

use crate::net::{self, wire};
use crate::net::wire::Ipv4;
use crate::syscall::{self, SysError, SysResult};
use alloc::vec::Vec;

const IFF_UP: u32 = 0x1;
const IFF_BROADCAST: u32 = 0x2;
const IFF_LOOPBACK: u32 = 0x8;
const IFF_RUNNING: u32 = 0x40;
const IFF_MULTICAST: u32 = 0x1000;
const IFF_LOWER_UP: u32 = 0x10000;

const ARPHRD_ETHER: u16 = 1;
const ARPHRD_LOOPBACK: u16 = 772;

/// 장치 하나
pub struct Iface {
    pub index: u32,
    pub name: &'static str,
    pub ip: Ipv4,
    pub mask: Ipv4,
    pub mac: [u8; 6],
    pub flags: u32,
    pub mtu: u32,
    pub hwtype: u16,
}

impl Iface {
    pub fn prefix(&self) -> u8 {
        u32::from_be_bytes(self.mask).count_ones() as u8
    }

    pub fn broadcast(&self) -> Ipv4 {
        let mut b = [0; 4];
        for i in 0..4 {
            b[i] = self.ip[i] | !self.mask[i];
        }
        b
    }
}

/// 지금 있는 장치들
pub fn list() -> Vec<Iface> {
    let mut v = Vec::new();
    v.push(Iface {
        index: 1,
        name: "lo",
        ip: [127, 0, 0, 1],
        mask: [255, 0, 0, 0],
        mac: [0; 6],
        flags: IFF_UP | IFF_LOOPBACK | IFF_RUNNING | IFF_LOWER_UP,
        mtu: 65536,
        hwtype: ARPHRD_LOOPBACK,
    });
    if net::present() {
        let c = net::config();
        v.push(Iface {
            index: 2,
            name: "eth0",
            ip: c.ip,
            mask: c.mask,
            mac: net::mac(),
            flags: IFF_UP | IFF_BROADCAST | IFF_RUNNING | IFF_MULTICAST | IFF_LOWER_UP,
            mtu: net::MTU as u32,
            hwtype: ARPHRD_ETHER,
        });
    }
    v
}

fn by_name(name: &[u8]) -> Result<Iface, SysError> {
    let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
    let name = &name[..end];
    // "eth0:1" 같은 별칭은 없어요.
    list().into_iter().find(|i| i.name.as_bytes() == name).ok_or(SysError::NoDevice)
}

fn by_index(index: u32) -> Result<Iface, SysError> {
    list().into_iter().find(|i| i.index == index).ok_or(SysError::NoDevice)
}

fn root() -> Result<(), SysError> {
    if crate::vfs::cred().euid != 0 {
        return Err(SysError::Perm);
    }
    crate::policy::deny_admin("network config")
}

/// struct sockaddr_in(16바이트)
fn sockaddr(ip: Ipv4) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[0..2].copy_from_slice(&2u16.to_le_bytes());
    b[4..8].copy_from_slice(&ip);
    b
}

fn sockaddr_ip(b: &[u8]) -> Ipv4 {
    [b[4], b[5], b[6], b[7]]
}

/// eth0 설정 바꾸기(고정 주소로)
fn set_eth0(f: impl FnOnce(&mut net::Config)) -> Result<(), SysError> {
    net::with_stack(|s| {
        s.dhcp.state = net::dhcp::State::Off;
        f(&mut s.config);
        s.config.how = net::How::Static;
        net::arp::with(|a| a.clear());
    })
    .ok_or(SysError::NoDevice)
}

const SIOCADDRT: u64 = 0x890b;
const SIOCDELRT: u64 = 0x890c;
const SIOCGIFNAME: u64 = 0x8910;
const SIOCGIFCONF: u64 = 0x8912;
const SIOCGIFFLAGS: u64 = 0x8913;
const SIOCSIFFLAGS: u64 = 0x8914;
const SIOCGIFADDR: u64 = 0x8915;
const SIOCSIFADDR: u64 = 0x8916;
const SIOCGIFDSTADDR: u64 = 0x8917;
const SIOCGIFBRDADDR: u64 = 0x8919;
const SIOCSIFBRDADDR: u64 = 0x891a;
const SIOCGIFNETMASK: u64 = 0x891b;
const SIOCSIFNETMASK: u64 = 0x891c;
const SIOCGIFMETRIC: u64 = 0x891d;
const SIOCSIFMETRIC: u64 = 0x891e;
const SIOCGIFMTU: u64 = 0x8921;
const SIOCSIFMTU: u64 = 0x8922;
const SIOCGIFHWADDR: u64 = 0x8927;
const SIOCGIFINDEX: u64 = 0x8933;
const SIOCGIFTXQLEN: u64 = 0x8942;
const SIOCGIFMAP: u64 = 0x8970;

/// 소켓 번호에 온 ioctl. 장치 ioctl이 아니면 None.
pub fn ioctl(request: u64, arg: u64) -> Option<SysResult> {
    let known = matches!(
        request,
        SIOCADDRT | SIOCDELRT | SIOCGIFNAME | SIOCGIFCONF | SIOCGIFFLAGS | SIOCSIFFLAGS | SIOCGIFADDR | SIOCSIFADDR
            | SIOCGIFDSTADDR | SIOCGIFBRDADDR | SIOCSIFBRDADDR | SIOCGIFNETMASK | SIOCSIFNETMASK | SIOCGIFMETRIC
            | SIOCSIFMETRIC | SIOCGIFMTU | SIOCSIFMTU | SIOCGIFHWADDR | SIOCGIFINDEX | SIOCGIFTXQLEN | SIOCGIFMAP
    );
    if !known {
        return None;
    }
    Some(ioctl_inner(request, arg))
}

fn ioctl_inner(request: u64, arg: u64) -> SysResult {
    let write = crate::linux::write_user;
    match request {
        // struct ifconf { int len; char *buf; }: 장치마다 struct ifreq(40바이트: 이름 16 + 주소 16 + 빈칸 8)
        SIOCGIFCONF => {
            let b = syscall::user_bytes(arg, 16)?;
            let len = i32::from_le_bytes(b[0..4].try_into().unwrap()).max(0) as usize;
            let buf = u64::from_le_bytes(b[8..16].try_into().unwrap());
            let ifs = list();
            if buf == 0 {
                write(arg, &((ifs.len() * 40) as i32).to_le_bytes())?;
                return Ok(0);
            }
            let mut used = 0;
            for i in ifs.iter() {
                if used + 40 > len {
                    break;
                }
                let mut r = [0u8; 40];
                r[..i.name.len()].copy_from_slice(i.name.as_bytes());
                r[16..32].copy_from_slice(&sockaddr(i.ip));
                write(buf + used as u64, &r)?;
                used += 40;
            }
            write(arg, &(used as i32).to_le_bytes())?;
            Ok(0)
        }
        SIOCADDRT | SIOCDELRT => {
            // struct rtentry: 0 rt_pad1 | 8 rt_dst | 24 rt_gateway | 40 rt_genmask | 56 rt_flags(u16) ...
            root()?;
            let b = syscall::user_bytes(arg, 64)?;
            let dst = sockaddr_ip(&b[8..24]);
            let gw = sockaddr_ip(&b[24..40]);
            let flags = u16::from_le_bytes([b[56], b[57]]);
            const RTF_GATEWAY: u16 = 0x2;
            if dst != wire::ZERO_IP {
                // 서브넷 경로는 주소와 마스크로 저절로 정해져요. 그 밖의 경로 표는 없어요.
                let c = net::config();
                let mut subnet = [0u8; 4];
                for k in 0..4 {
                    subnet[k] = c.ip[k] & c.mask[k];
                }
                return if dst == subnet { Ok(0) } else { Err(SysError::OpNotSupp) };
            }
            if request == SIOCADDRT {
                if flags & RTF_GATEWAY == 0 {
                    return Err(SysError::OpNotSupp);
                }
                set_eth0(|c| c.gateway = gw)?;
            } else {
                set_eth0(|c| c.gateway = wire::ZERO_IP)?;
            }
            Ok(0)
        }
        _ => {
            // 나머지는 모두 struct ifreq(40바이트): 이름 16 | 값 24
            let req: [u8; 40] = syscall::user_bytes(arg, 40)?.try_into().unwrap();
            if request == SIOCGIFNAME {
                let index = u32::from_le_bytes(req[16..20].try_into().unwrap());
                let i = by_index(index)?;
                let mut name = [0u8; 16];
                name[..i.name.len()].copy_from_slice(i.name.as_bytes());
                write(arg, &name)?;
                return Ok(0);
            }
            let i = by_name(&req[..16])?;
            let mut out = [0u8; 24];
            match request {
                SIOCGIFFLAGS => out[0..2].copy_from_slice(&(i.flags as u16).to_le_bytes()),
                SIOCGIFADDR | SIOCGIFDSTADDR => {
                    if i.ip == wire::ZERO_IP {
                        return Err(SysError::AddrNotAvail);
                    }
                    out[..16].copy_from_slice(&sockaddr(i.ip));
                }
                SIOCGIFBRDADDR => out[..16].copy_from_slice(&sockaddr(i.broadcast())),
                SIOCGIFNETMASK => out[..16].copy_from_slice(&sockaddr(i.mask)),
                SIOCGIFMETRIC => {}
                SIOCGIFMTU => out[0..4].copy_from_slice(&i.mtu.to_le_bytes()),
                SIOCGIFINDEX => out[0..4].copy_from_slice(&i.index.to_le_bytes()),
                SIOCGIFTXQLEN => out[0..4].copy_from_slice(&1000u32.to_le_bytes()),
                SIOCGIFMAP => {}
                SIOCGIFHWADDR => {
                    out[0..2].copy_from_slice(&i.hwtype.to_le_bytes());
                    out[2..8].copy_from_slice(&i.mac);
                }
                SIOCSIFFLAGS | SIOCSIFMETRIC | SIOCSIFMTU | SIOCSIFBRDADDR => {
                    root()?;
                    return Ok(0);
                }
                SIOCSIFADDR | SIOCSIFNETMASK => {
                    root()?;
                    if i.index != 2 {
                        return Err(SysError::Perm);
                    }
                    let ip = sockaddr_ip(&req[16..32]);
                    if request == SIOCSIFADDR {
                        if ip == wire::ZERO_IP || ip[0] == 127 || ip[0] >= 224 {
                            return Err(SysError::Invalid);
                        }
                        set_eth0(|c| c.ip = ip)?;
                    } else {
                        set_eth0(|c| c.mask = ip)?;
                    }
                    crate::serial_println!("[net] ifconfig: eth0 {}", wire::IpFmt(net::config().ip));
                    return Ok(0);
                }
                _ => return Err(SysError::Invalid),
            }
            write(arg + 16, &out)?;
            Ok(0)
        }
    }
}

// ---------------------------------------------------------------------------
// 넷링크(NETLINK_ROUTE): busybox ip가 쓰는 길
// ---------------------------------------------------------------------------
//
// 메시지 = nlmsghdr(16바이트: 길이 u32 | 종류 u16 | 플래그 u16 | 순번 u32 | 보낸 이 pid u32) + 내용.
// 내용 뒤에는 속성(rtattr: 길이 u16 | 종류 u16 | 값, 4바이트 단위로 맞춤)이 이어져요.

const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const NLM_F_MULTI: u16 = 0x2;
const NLM_F_ACK: u16 = 0x4;
const NLM_F_DUMP: u16 = 0x300;

const RTM_NEWLINK: u16 = 16;
const RTM_GETLINK: u16 = 18;
const RTM_SETLINK: u16 = 19;
const RTM_NEWADDR: u16 = 20;
const RTM_DELADDR: u16 = 21;
const RTM_GETADDR: u16 = 22;
const RTM_NEWROUTE: u16 = 24;
const RTM_DELROUTE: u16 = 25;
const RTM_GETROUTE: u16 = 26;
const RTM_GETNEIGH: u16 = 30;
const RTM_GETRULE: u16 = 34;

struct Msg {
    buf: Vec<u8>,
}

impl Msg {
    fn new(kind: u16, flags: u16, seq: u32, pid: u32) -> Msg {
        let mut buf = Vec::with_capacity(128);
        buf.extend_from_slice(&[0; 4]);
        buf.extend_from_slice(&kind.to_le_bytes());
        buf.extend_from_slice(&flags.to_le_bytes());
        buf.extend_from_slice(&seq.to_le_bytes());
        buf.extend_from_slice(&pid.to_le_bytes());
        Msg { buf }
    }

    fn raw(&mut self, b: &[u8]) {
        self.buf.extend_from_slice(b);
    }

    fn attr(&mut self, kind: u16, value: &[u8]) {
        let len = 4 + value.len();
        self.buf.extend_from_slice(&(len as u16).to_le_bytes());
        self.buf.extend_from_slice(&kind.to_le_bytes());
        self.buf.extend_from_slice(value);
        while self.buf.len() % 4 != 0 {
            self.buf.push(0);
        }
    }

    fn finish(mut self, out: &mut Vec<u8>) {
        let len = self.buf.len() as u32;
        self.buf[0..4].copy_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&self.buf);
    }
}

/// 받은 요청 묶음(한 데이터그램)을 처리해서 돌려줄 답 데이터그램들을 만들어요.
pub fn netlink_request(data: &[u8], pid: u32, replies: &mut Vec<Vec<u8>>) -> Result<(), SysError> {
    let mut at = 0;
    while at + 16 <= data.len() {
        let len = u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        if len < 16 || at + len > data.len() {
            return Err(SysError::Invalid);
        }
        let msg = &data[at..at + len];
        let kind = u16::from_le_bytes([msg[4], msg[5]]);
        let flags = u16::from_le_bytes([msg[6], msg[7]]);
        let seq = u32::from_le_bytes(msg[8..12].try_into().unwrap());
        let body = &msg[16..];
        let mut out = Vec::new();
        let result = handle(kind, flags, seq, pid, body, &mut out);
        match result {
            Ok(true) => {
                // 덤프: 끝 표시
                let mut done = Msg::new(NLMSG_DONE, NLM_F_MULTI, seq, pid);
                done.raw(&0i32.to_le_bytes());
                done.finish(&mut out);
            }
            Ok(false) => {
                if flags & NLM_F_ACK != 0 {
                    error_msg(0, msg, seq, pid, &mut out);
                }
            }
            Err(e) => error_msg(-(e as i32), msg, seq, pid, &mut out),
        }
        if !out.is_empty() {
            replies.push(out);
        }
        at += (len + 3) & !3;
    }
    Ok(())
}

fn error_msg(code: i32, request: &[u8], seq: u32, pid: u32, out: &mut Vec<u8>) {
    let mut m = Msg::new(NLMSG_ERROR, 0, seq, pid);
    m.raw(&code.to_le_bytes());
    m.raw(&request[..16]);
    m.finish(out);
}

/// Ok(true)면 덤프(끝 표시를 붙여요), Ok(false)면 할 일을 했어요.
fn handle(kind: u16, flags: u16, seq: u32, pid: u32, body: &[u8], out: &mut Vec<u8>) -> Result<bool, SysError> {
    let family = body.first().copied().unwrap_or(0);
    let v4 = family == 0 || family == 2 || family == 17;
    // (35단계) IPv6(10) 주소와 경로도 알려 줘요.
    let v6 = family == 0 || family == 10 || family == 17;
    match kind {
        RTM_GETLINK if flags & NLM_F_DUMP != 0 || body.len() >= 8 => {
            let only = if flags & NLM_F_DUMP == 0 { i32::from_le_bytes(body[4..8].try_into().unwrap()) as u32 } else { 0 };
            let ifs = list();
            if only != 0 && !ifs.iter().any(|i| i.index == only) {
                return Err(SysError::NoDevice);
            }
            for i in ifs.iter().filter(|i| only == 0 || i.index == only) {
                link_msg(i, seq, pid, if only == 0 { NLM_F_MULTI } else { 0 }, out);
            }
            Ok(only == 0)
        }
        RTM_GETADDR => {
            if v4 {
                for i in list().iter().filter(|i| i.ip != wire::ZERO_IP) {
                    let mut m = Msg::new(RTM_NEWADDR, NLM_F_MULTI, seq, pid);
                    // ifaddrmsg: 종류 u8 | 접두사 길이 u8 | 플래그 u8 | 범위 u8 | 장치 번호 u32
                    let scope = if i.index == 1 { 254 } else { 0 }; // host / universe
                    m.raw(&[2, i.prefix(), 0x80, scope]); // IFA_F_PERMANENT
                    m.raw(&i.index.to_le_bytes());
                    m.attr(1, &i.ip); // IFA_ADDRESS
                    m.attr(2, &i.ip); // IFA_LOCAL
                    if i.index != 1 {
                        m.attr(4, &i.broadcast()); // IFA_BROADCAST
                    }
                    let mut label = Vec::from(i.name.as_bytes());
                    label.push(0);
                    m.attr(3, &label); // IFA_LABEL
                    m.finish(out);
                }
            }
            if v6 {
                for (index, ip, plen, scope, permanent) in net::ipv6::addrs() {
                    let mut m = Msg::new(RTM_NEWADDR, NLM_F_MULTI, seq, pid);
                    m.raw(&[10, plen, if permanent { 0x80 } else { 0 }, scope]);
                    m.raw(&index.to_le_bytes());
                    m.attr(1, &ip); // IFA_ADDRESS
                    m.finish(out);
                }
            }
            Ok(true)
        }
        RTM_GETROUTE => {
            if v4 && net::present() {
                let c = net::config();
                if c.configured() {
                    let mut subnet = [0u8; 4];
                    for k in 0..4 {
                        subnet[k] = c.ip[k] & c.mask[k];
                    }
                    let prefix = u32::from_be_bytes(c.mask).count_ones() as u8;
                    let proto = if c.how == net::How::Dhcp { 16 } else { 4 }; // dhcp / static
                    if c.gateway != wire::ZERO_IP {
                        let mut m = Msg::new(RTM_NEWROUTE, NLM_F_MULTI, seq, pid);
                        // rtmsg: 종류 | 목적지 길이 | 출발지 길이 | tos | 표(254 main) | 출처 | 범위 | 종류(1 unicast) | 플래그 u32
                        m.raw(&[2, 0, 0, 0, 254, proto, 0, 1]);
                        m.raw(&0u32.to_le_bytes());
                        m.attr(15, &254u32.to_le_bytes()); // RTA_TABLE
                        m.attr(5, &c.gateway); // RTA_GATEWAY
                        m.attr(4, &2u32.to_le_bytes()); // RTA_OIF
                        m.finish(out);
                    }
                    let mut m = Msg::new(RTM_NEWROUTE, NLM_F_MULTI, seq, pid);
                    m.raw(&[2, prefix, 0, 0, 254, 2, 253, 1]); // proto kernel, scope link
                    m.raw(&0u32.to_le_bytes());
                    m.attr(15, &254u32.to_le_bytes());
                    m.attr(1, &subnet); // RTA_DST
                    m.attr(7, &c.ip); // RTA_PREFSRC
                    m.attr(4, &2u32.to_le_bytes());
                    m.finish(out);
                }
            }
            if v6 {
                for (dst, plen, gw, oif) in net::ipv6::routes() {
                    let mut m = Msg::new(RTM_NEWROUTE, NLM_F_MULTI, seq, pid);
                    let (proto, scope) = if gw.is_some() { (9, 0) } else { (2, 0) }; // ra / kernel
                    m.raw(&[10, plen, 0, 0, 254, proto, scope, 1]);
                    m.raw(&0u32.to_le_bytes());
                    m.attr(15, &254u32.to_le_bytes());
                    if plen != 0 {
                        m.attr(1, &dst); // RTA_DST
                    }
                    if let Some(g) = gw {
                        m.attr(5, &g); // RTA_GATEWAY
                    }
                    m.attr(4, &oif.to_le_bytes());
                    m.finish(out);
                }
            }
            Ok(true)
        }
        RTM_GETNEIGH | RTM_GETRULE => Ok(true),
        RTM_SETLINK | RTM_NEWLINK => {
            root()?;
            Ok(false)
        }
        RTM_NEWADDR | RTM_DELADDR => {
            root()?;
            if body.len() < 8 {
                return Err(SysError::Invalid);
            }
            let prefix = body[1];
            let index = u32::from_le_bytes(body[4..8].try_into().unwrap());
            if index != 2 || family != 2 {
                return Err(SysError::OpNotSupp);
            }
            if kind == RTM_DELADDR {
                return Err(SysError::OpNotSupp);
            }
            let ip = find_attr(&body[8..], 2).or_else(|| find_attr(&body[8..], 1)).ok_or(SysError::Invalid)?;
            if ip.len() != 4 || prefix > 32 {
                return Err(SysError::Invalid);
            }
            let ip = [ip[0], ip[1], ip[2], ip[3]];
            let mask = if prefix == 0 { [0; 4] } else { (u32::MAX << (32 - prefix as u32)).to_be_bytes() };
            set_eth0(|c| {
                c.ip = ip;
                c.mask = mask;
            })?;
            Ok(false)
        }
        RTM_NEWROUTE | RTM_DELROUTE => {
            root()?;
            if body.len() < 12 {
                return Err(SysError::Invalid);
            }
            let dst_len = body[1];
            if dst_len != 0 {
                return Err(SysError::OpNotSupp);
            }
            if kind == RTM_DELROUTE {
                set_eth0(|c| c.gateway = wire::ZERO_IP)?;
            } else {
                let gw = find_attr(&body[12..], 5).ok_or(SysError::OpNotSupp)?;
                if gw.len() != 4 {
                    return Err(SysError::Invalid);
                }
                let gw = [gw[0], gw[1], gw[2], gw[3]];
                set_eth0(|c| c.gateway = gw)?;
            }
            Ok(false)
        }
        _ => Err(SysError::OpNotSupp),
    }
}

fn find_attr(mut attrs: &[u8], kind: u16) -> Option<&[u8]> {
    while attrs.len() >= 4 {
        let len = u16::from_le_bytes([attrs[0], attrs[1]]) as usize;
        let k = u16::from_le_bytes([attrs[2], attrs[3]]);
        if len < 4 || len > attrs.len() {
            return None;
        }
        if k == kind {
            return Some(&attrs[4..len]);
        }
        attrs = &attrs[((len + 3) & !3).min(attrs.len())..];
    }
    None
}

fn link_msg(i: &Iface, seq: u32, pid: u32, flags: u16, out: &mut Vec<u8>) {
    let mut m = Msg::new(RTM_NEWLINK, flags, seq, pid);
    // ifinfomsg: 종류 u8 | 빈칸 u8 | 장치 종류 u16 | 번호 i32 | 플래그 u32 | 바뀐 것 u32
    m.raw(&[0, 0]);
    m.raw(&i.hwtype.to_le_bytes());
    m.raw(&(i.index as i32).to_le_bytes());
    m.raw(&i.flags.to_le_bytes());
    m.raw(&0u32.to_le_bytes());
    let mut name = Vec::from(i.name.as_bytes());
    name.push(0);
    m.attr(3, &name); // IFLA_IFNAME
    m.attr(4, &i.mtu.to_le_bytes()); // IFLA_MTU
    m.attr(13, &1000u32.to_le_bytes()); // IFLA_TXQLEN
    m.attr(16, &[6]); // IFLA_OPERSTATE: UP
    m.attr(6, if i.index == 1 { b"noqueue\0" } else { b"pfifo_fast\0" }); // IFLA_QDISC
    m.attr(1, &i.mac); // IFLA_ADDRESS
    let bcast = if i.index == 1 { [0u8; 6] } else { [0xff; 6] };
    m.attr(2, &bcast); // IFLA_BROADCAST
    // IFLA_STATS(7): 16개의 u32 (ip -s link)
    let mut stats = [0u32; 16];
    if i.index == 2 {
        let (tp, tb, _td, rp, rb) = crate::nic::counters();
        stats[0] = rp as u32;
        stats[1] = tp as u32;
        stats[2] = rb as u32;
        stats[3] = tb as u32;
    }
    let mut sb = Vec::new();
    for v in stats {
        sb.extend_from_slice(&v.to_le_bytes());
    }
    m.attr(7, &sb);
    m.finish(out);
}
