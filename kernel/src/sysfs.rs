//! (36단계) /sys: 장치를 파일로 보여 주는 가짜 파일 시스템(sysfs).
//!
//! /proc처럼 디스크에 아무것도 없고, 읽을 때마다 그 순간의 값으로 글자를 만들어요. 리눅스 프로그램이
//! 흔히 읽는 곳만 있어요.
//!
//!   /sys/devices/system/cpu/online, possible, present, offline, kernel_max, cpuN/online
//!   /sys/class/net/<장치>/address, mtu, operstate, carrier, ifindex, flags, type, statistics/...
//!   /sys/block/<디스크>/dev, size, ro, removable, uevent, queue/rotational, logical_block_size
//!   /sys/class/block/<디스크>, /sys/dev/block/<주:부> -> ../../block/<디스크>
//!   /sys/class/rtc/rtc0/name, date, time, since_epoch, hctosys, dev (RTC가 있을 때만)
//!   /sys/dev/char/252:0 -> ../../class/rtc/rtc0
//!   /sys/kernel/mm/transparent_hugepage/enabled
//!   /sys/fs (비어 있어요. cgroup은 없어요)
//!
//! 자리는 procfs의 ProcId를 같이 써요(kind가 BASE 이상이면 여기). arg는 CPU 번호, 장치 번호, 디스크 칸이에요.
//! 모두 읽기 전용이에요.

use crate::procfs::ProcId;
use crate::syscall::SysError;
use crate::vfs::{DirEnt, S_IFDIR, S_IFLNK, S_IFREG};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

pub const BASE: u16 = 400;
pub const ROOT: u16 = 400;
const BLOCK: u16 = 401;
const CLASS: u16 = 402;
const CLASS_NET: u16 = 403;
const CLASS_BLOCK: u16 = 404;
const CLASS_RTC: u16 = 405;
const DEV: u16 = 406;
const DEV_BLOCK: u16 = 407;
const DEV_CHAR: u16 = 408;
const DEVICES: u16 = 409;
const SYSTEM: u16 = 410;
const CPU: u16 = 411;
const FS: u16 = 412;
const KERNEL: u16 = 413;
const KMM: u16 = 414;
const THP: u16 = 415;
// /sys/devices/system/cpu
const CPU_ONLINE: u16 = 420;
const CPU_POSSIBLE: u16 = 421;
const CPU_PRESENT: u16 = 422;
const CPU_OFFLINE: u16 = 423;
const CPU_KMAX: u16 = 424;
const CPU_N: u16 = 425;
const CPU_N_ONLINE: u16 = 426;
// /sys/block/<디스크> (arg = 칸)
const BLK: u16 = 430;
const BLK_DEV: u16 = 431;
const BLK_SIZE: u16 = 432;
const BLK_RO: u16 = 433;
const BLK_REMOVABLE: u16 = 434;
const BLK_UEVENT: u16 = 435;
const BLK_QUEUE: u16 = 436;
const Q_ROT: u16 = 437;
const Q_LBS: u16 = 438;
const Q_PBS: u16 = 439;
// /sys/class/net/<장치> (arg = 장치 번호)
const NET: u16 = 440;
const NET_ADDRESS: u16 = 441;
const NET_ADDR_LEN: u16 = 442;
const NET_BROADCAST: u16 = 443;
const NET_MTU: u16 = 444;
const NET_OPERSTATE: u16 = 445;
const NET_CARRIER: u16 = 446;
const NET_IFINDEX: u16 = 447;
const NET_IFLINK: u16 = 448;
const NET_TYPE: u16 = 449;
const NET_FLAGS: u16 = 450;
const NET_TXQLEN: u16 = 451;
const NET_UEVENT: u16 = 452;
const NET_STATS: u16 = 453;
const ST_RX_BYTES: u16 = 454;
const ST_TX_BYTES: u16 = 455;
const ST_RX_PACKETS: u16 = 456;
const ST_TX_PACKETS: u16 = 457;
const ST_RX_ERRORS: u16 = 458;
const ST_TX_ERRORS: u16 = 459;
const ST_RX_DROPPED: u16 = 460;
const ST_TX_DROPPED: u16 = 461;
// /sys/class/rtc/rtc0
const RTC: u16 = 470;
const RTC_NAME: u16 = 471;
const RTC_DATE: u16 = 472;
const RTC_TIME: u16 = 473;
const RTC_EPOCH: u16 = 474;
const RTC_HCTOSYS: u16 = 475;
const RTC_DEVF: u16 = 476;
const RTC_UEVENT: u16 = 477;
// 링크
const LINK_CLASS_BLOCK: u16 = 480;
const LINK_DEV_BLOCK: u16 = 481;
const LINK_DEV_CHAR_RTC: u16 = 482;
// /sys/kernel/mm/transparent_hugepage
const THP_ENABLED: u16 = 490;

const DIR: u32 = S_IFDIR | 0o755;
const FILE: u32 = S_IFREG | 0o444;
const LINK: u32 = S_IFLNK | 0o777;

/// 이름이 늘 같은 자리: (번호, 부모, 이름, 종류와 권한)
const NODES: &[(u16, u16, &str, u32)] = &[
    (BLOCK, ROOT, "block", DIR),
    (CLASS, ROOT, "class", DIR),
    (DEV, ROOT, "dev", DIR),
    (DEVICES, ROOT, "devices", DIR),
    (FS, ROOT, "fs", DIR),
    (KERNEL, ROOT, "kernel", DIR),
    (CLASS_BLOCK, CLASS, "block", DIR),
    (CLASS_NET, CLASS, "net", DIR),
    (CLASS_RTC, CLASS, "rtc", DIR),
    (DEV_BLOCK, DEV, "block", DIR),
    (DEV_CHAR, DEV, "char", DIR),
    (SYSTEM, DEVICES, "system", DIR),
    (CPU, SYSTEM, "cpu", DIR),
    (CPU_ONLINE, CPU, "online", FILE),
    (CPU_POSSIBLE, CPU, "possible", FILE),
    (CPU_PRESENT, CPU, "present", FILE),
    (CPU_OFFLINE, CPU, "offline", FILE),
    (CPU_KMAX, CPU, "kernel_max", FILE),
    (CPU_N_ONLINE, CPU_N, "online", FILE),
    (KMM, KERNEL, "mm", DIR),
    (THP, KMM, "transparent_hugepage", DIR),
    (THP_ENABLED, THP, "enabled", FILE),
    (BLK_DEV, BLK, "dev", FILE),
    (BLK_SIZE, BLK, "size", FILE),
    (BLK_RO, BLK, "ro", FILE),
    (BLK_REMOVABLE, BLK, "removable", FILE),
    (BLK_UEVENT, BLK, "uevent", FILE),
    (BLK_QUEUE, BLK, "queue", DIR),
    (Q_ROT, BLK_QUEUE, "rotational", FILE),
    (Q_LBS, BLK_QUEUE, "logical_block_size", FILE),
    (Q_PBS, BLK_QUEUE, "physical_block_size", FILE),
    (NET_ADDRESS, NET, "address", FILE),
    (NET_ADDR_LEN, NET, "addr_len", FILE),
    (NET_BROADCAST, NET, "broadcast", FILE),
    (NET_MTU, NET, "mtu", FILE),
    (NET_OPERSTATE, NET, "operstate", FILE),
    (NET_CARRIER, NET, "carrier", FILE),
    (NET_IFINDEX, NET, "ifindex", FILE),
    (NET_IFLINK, NET, "iflink", FILE),
    (NET_TYPE, NET, "type", FILE),
    (NET_FLAGS, NET, "flags", FILE),
    (NET_TXQLEN, NET, "tx_queue_len", FILE),
    (NET_UEVENT, NET, "uevent", FILE),
    (NET_STATS, NET, "statistics", DIR),
    (ST_RX_BYTES, NET_STATS, "rx_bytes", FILE),
    (ST_TX_BYTES, NET_STATS, "tx_bytes", FILE),
    (ST_RX_PACKETS, NET_STATS, "rx_packets", FILE),
    (ST_TX_PACKETS, NET_STATS, "tx_packets", FILE),
    (ST_RX_ERRORS, NET_STATS, "rx_errors", FILE),
    (ST_TX_ERRORS, NET_STATS, "tx_errors", FILE),
    (ST_RX_DROPPED, NET_STATS, "rx_dropped", FILE),
    (ST_TX_DROPPED, NET_STATS, "tx_dropped", FILE),
    (RTC_NAME, RTC, "name", FILE),
    (RTC_DATE, RTC, "date", FILE),
    (RTC_TIME, RTC, "time", FILE),
    (RTC_EPOCH, RTC, "since_epoch", FILE),
    (RTC_HCTOSYS, RTC, "hctosys", FILE),
    (RTC_DEVF, RTC, "dev", FILE),
    (RTC_UEVENT, RTC, "uevent", FILE),
];

fn id(kind: u16, arg: u32) -> ProcId {
    ProcId { pid: 0, kind, arg }
}

/// 디스크 칸들: (칸, 이름, 장치 번호, 크기 바이트, 읽기 전용)
fn disks() -> Vec<(u32, String, u64, u64, bool)> {
    crate::vfs::DISK
        .lock()
        .iter()
        .enumerate()
        .map(|(i, d)| (i as u32, d.name.clone(), d.devno, d.size_bytes, d.raw_ro))
        .collect()
}

fn disk(slot: u32) -> Option<(u32, String, u64, u64, bool)> {
    disks().into_iter().find(|d| d.0 == slot)
}

fn iface(index: u32) -> Option<crate::netif::Iface> {
    crate::netif::list().into_iter().find(|i| i.index == index)
}

fn cpus() -> u32 {
    crate::smp::online().max(1) as u32
}

/// 이 자리가 지금 있나요(디스크 칸, 장치, CPU가 사라지지 않았나요)?
fn exists(p: ProcId) -> bool {
    match parent_kind(p.kind) {
        Some(BLK) | Some(BLK_QUEUE) => disk(p.arg).is_some(),
        Some(NET) | Some(NET_STATS) => iface(p.arg).is_some(),
        Some(RTC) => crate::clock::rtc_present(),
        Some(CPU_N) => p.arg < cpus(),
        _ => match p.kind {
            BLK | LINK_CLASS_BLOCK | LINK_DEV_BLOCK => disk(p.arg).is_some(),
            NET => iface(p.arg).is_some(),
            RTC | LINK_DEV_CHAR_RTC => crate::clock::rtc_present(),
            CPU_N => p.arg < cpus(),
            _ => true,
        },
    }
}

/// 이 종류의 자리가 어느 "여러 개인 디렉터리" 아래에 있나요(arg를 물려받는 자리)
fn parent_kind(kind: u16) -> Option<u16> {
    let mut k = kind;
    loop {
        let parent = NODES.iter().find(|e| e.0 == k)?.1;
        if matches!(parent, BLK | NET | RTC | CPU_N) {
            return Some(parent);
        }
        k = parent;
    }
}

pub fn mode_of(p: ProcId) -> Result<u32, SysError> {
    if !exists(p) {
        return Err(SysError::NotFound);
    }
    match p.kind {
        ROOT | BLK | NET | RTC | CPU_N => Ok(DIR),
        LINK_CLASS_BLOCK | LINK_DEV_BLOCK | LINK_DEV_CHAR_RTC => Ok(LINK),
        k => NODES.iter().find(|e| e.0 == k).map(|e| e.3).ok_or(SysError::NotFound),
    }
}

/// 여러 개인 자리들: (이름, 자리)
fn dynamic(dir: ProcId) -> Vec<(String, ProcId)> {
    let mut v = Vec::new();
    match dir.kind {
        BLOCK => {
            for d in disks() {
                v.push((d.1, id(BLK, d.0)));
            }
        }
        CLASS_BLOCK => {
            for d in disks() {
                v.push((d.1, id(LINK_CLASS_BLOCK, d.0)));
            }
        }
        DEV_BLOCK => {
            for d in disks() {
                v.push((format!("{}:{}", d.2 >> 8, d.2 & 0xff), id(LINK_DEV_BLOCK, d.0)));
            }
        }
        DEV_CHAR if crate::clock::rtc_present() => {
            let n = crate::vfs::RTC_DEVNO;
            v.push((format!("{}:{}", n >> 8, n & 0xff), id(LINK_DEV_CHAR_RTC, 0)));
        }
        CLASS_NET => {
            for i in crate::netif::list() {
                v.push((String::from(i.name), id(NET, i.index)));
            }
        }
        CLASS_RTC if crate::clock::rtc_present() => v.push((String::from("rtc0"), id(RTC, 0))),
        CPU => {
            for n in 0..cpus() {
                v.push((format!("cpu{}", n), id(CPU_N, n)));
            }
        }
        _ => {}
    }
    v
}

pub fn lookup(dir: ProcId, name: &str) -> Result<ProcId, SysError> {
    if mode_of(dir)? & 0o170000 != S_IFDIR {
        return Err(SysError::NotDir);
    }
    if let Some(e) = NODES.iter().find(|e| e.1 == dir.kind && e.2 == name) {
        return Ok(id(e.0, dir.arg));
    }
    dynamic(dir).into_iter().find(|(n, _)| n == name).map(|(_, p)| p).ok_or(SysError::NotFound)
}

fn ino(p: ProcId) -> u64 {
    ((p.kind as u64) << 12) | (p.arg as u64 & 0xfff)
}

pub fn readdir(dir: ProcId) -> Result<Vec<DirEnt>, SysError> {
    if mode_of(dir)? & 0o170000 != S_IFDIR {
        return Err(SysError::NotDir);
    }
    let mut out = Vec::new();
    for e in NODES.iter().filter(|e| e.1 == dir.kind) {
        out.push(DirEnt { name: String::from(e.2), ino: ino(id(e.0, dir.arg)), mode: e.3 & 0o170000, at: 0 });
    }
    for (name, p) in dynamic(dir) {
        let mode = mode_of(p).unwrap_or(DIR);
        out.push(DirEnt { name, ino: ino(p), mode: mode & 0o170000, at: 0 });
    }
    Ok(out)
}

pub fn ino_of(p: ProcId) -> u64 {
    ino(p) + 2
}

pub fn readlink(p: ProcId) -> Result<String, SysError> {
    match p.kind {
        LINK_CLASS_BLOCK | LINK_DEV_BLOCK => Ok(format!("../../block/{}", disk(p.arg).ok_or(SysError::NotFound)?.1)),
        LINK_DEV_CHAR_RTC if crate::clock::rtc_present() => Ok(String::from("../../class/rtc/rtc0")),
        _ => Err(SysError::Invalid),
    }
}

/// "0-3"처럼 이어진 번호를 줄여 써요.
fn ranges(on: impl Iterator<Item = u32>) -> String {
    let mut s = String::new();
    let mut run: Option<(u32, u32)> = None;
    let flush = |s: &mut String, r: (u32, u32)| {
        if !s.is_empty() {
            s.push(',');
        }
        if r.0 == r.1 {
            let _ = write!(s, "{}", r.0);
        } else {
            let _ = write!(s, "{}-{}", r.0, r.1);
        }
    };
    for n in on {
        run = match run {
            Some((a, b)) if b + 1 == n => Some((a, n)),
            Some(r) => {
                flush(&mut s, r);
                Some((n, n))
            }
            None => Some((n, n)),
        };
    }
    if let Some(r) = run {
        flush(&mut s, r);
    }
    s
}

fn mac_text(m: [u8; 6]) -> String {
    format!("{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", m[0], m[1], m[2], m[3], m[4], m[5])
}

pub fn content(p: ProcId) -> Result<Vec<u8>, SysError> {
    if !exists(p) {
        return Err(SysError::NotFound);
    }
    let mut s = String::new();
    match p.kind {
        CPU_ONLINE => s = ranges((0..cpus()).filter(|&c| crate::smp::is_online(c as usize))),
        CPU_POSSIBLE | CPU_PRESENT => s = ranges(0..cpus()),
        CPU_OFFLINE => {}
        CPU_KMAX => s = format!("{}", crate::smp::MAX_CPUS - 1),
        CPU_N_ONLINE => s = String::from(if crate::smp::is_online(p.arg as usize) { "1" } else { "0" }),
        THP_ENABLED => s = String::from("always madvise [never]"),
        BLK_DEV | BLK_SIZE | BLK_RO | BLK_REMOVABLE | BLK_UEVENT | Q_ROT | Q_LBS | Q_PBS => {
            let (_, name, devno, size, ro) = disk(p.arg).ok_or(SysError::NotFound)?;
            s = match p.kind {
                BLK_DEV => format!("{}:{}", devno >> 8, devno & 0xff),
                // 512바이트 칸 수
                BLK_SIZE => format!("{}", size / 512),
                BLK_RO => String::from(if ro { "1" } else { "0" }),
                BLK_REMOVABLE => String::from("0"),
                BLK_UEVENT => format!("MAJOR={}\nMINOR={}\nDEVNAME={}\nDEVTYPE=disk", devno >> 8, devno & 0xff, name),
                // ATA(hd*)는 돌아가는 디스크인 셈 쳐요. virtio(vd*)는 아니에요.
                Q_ROT => String::from(if name.starts_with("hd") { "1" } else { "0" }),
                _ => String::from("512"),
            };
        }
        k if (NET_ADDRESS..=ST_TX_DROPPED).contains(&k) => {
            let i = iface(p.arg).ok_or(SysError::NotFound)?;
            let lo = i.name == "lo";
            let (rx_bytes, rx_packets, rx_drop, tx_bytes, tx_packets, tx_drop) = if lo { (0, 0, 0, 0, 0, 0) } else { crate::net::eth_stats() };
            s = match k {
                NET_ADDRESS => mac_text(i.mac),
                NET_ADDR_LEN => String::from("6"),
                NET_BROADCAST => mac_text(if lo { [0; 6] } else { [0xff; 6] }),
                NET_MTU => format!("{}", i.mtu),
                // 리눅스의 lo는 "unknown"이에요(켜짐·꺼짐을 알리는 장치가 아니라서요).
                NET_OPERSTATE => String::from(if lo { "unknown" } else { "up" }),
                NET_CARRIER => String::from("1"),
                NET_IFINDEX | NET_IFLINK => format!("{}", i.index),
                NET_TYPE => format!("{}", i.hwtype),
                // IFF_RUNNING(0x40), IFF_LOWER_UP은 operstate 쪽이라 flags에는 없어요(리눅스와 같아요).
                NET_FLAGS => format!("{:#x}", i.flags & 0xffff & !0x40),
                NET_TXQLEN => String::from("1000"),
                NET_UEVENT => format!("INTERFACE={}\nIFINDEX={}", i.name, i.index),
                ST_RX_BYTES => format!("{}", rx_bytes),
                ST_TX_BYTES => format!("{}", tx_bytes),
                ST_RX_PACKETS => format!("{}", rx_packets),
                ST_TX_PACKETS => format!("{}", tx_packets),
                ST_RX_DROPPED => format!("{}", rx_drop),
                ST_TX_DROPPED => format!("{}", tx_drop),
                _ => String::from("0"),
            };
        }
        RTC_NAME => s = String::from("rtc_cmos"),
        RTC_HCTOSYS => s = String::from("1"),
        RTC_DEVF => s = format!("{}:{}", crate::vfs::RTC_DEVNO >> 8, crate::vfs::RTC_DEVNO & 0xff),
        RTC_UEVENT => s = format!("MAJOR={}\nMINOR={}\nDEVNAME=rtc0", crate::vfs::RTC_DEVNO >> 8, crate::vfs::RTC_DEVNO & 0xff),
        RTC_DATE | RTC_TIME | RTC_EPOCH => {
            let t = crate::clock::rtc_read().ok_or(SysError::Io)?;
            s = match p.kind {
                RTC_DATE => format!("{:04}-{:02}-{:02}", t.year, t.month, t.day),
                RTC_TIME => format!("{:02}:{:02}:{:02}", t.hour, t.min, t.sec),
                _ => format!("{}", t.epoch()),
            };
        }
        _ => return Err(SysError::IsDir),
    }
    s.push('\n');
    Ok(s.into_bytes())
}
