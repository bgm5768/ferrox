//! (19단계) /proc: 커널 안의 정보를 파일처럼 보여 주는 가짜 파일 시스템.
//!
//! 디스크에 아무것도 없어요. 파일을 읽을 때마다 그 순간의 정보로 글자를 새로 만들어요.
//! busybox의 ps, top, free, uptime, mount, df, ifconfig, netstat, route가 여기를 읽어요.
//!
//!   /proc/meminfo, uptime, loadavg, cpuinfo, stat, version, mounts, filesystems, cmdline, ...
//!   /proc/self            -> 지금 프로세스 번호로 가는 링크
//!   /proc/<pid>/stat, status, statm, cmdline, comm, environ, exe, cwd, root, fd/<n>, task/<tid>
//!   /proc/net/dev, route, tcp, udp, arp, unix
//!   /proc/sys/kernel/hostname(쓰기 가능), osrelease, ostype, version, pid_max

use crate::syscall::SysError;
use crate::vfs::{DirEnt, Meta, Time, DEV_PROC, S_IFDIR, S_IFLNK, S_IFREG};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::{AtomicU64, Ordering};

/// /proc 안의 한 자리. pid가 0이면 프로세스와 상관없는 자리예요.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ProcId {
    pub pid: u32,
    pub kind: u16,
    /// fd 번호, 또는 스레드로 본 자리면 1
    pub arg: u32,
}

/// (36단계) /sys의 뿌리. kind가 sysfs::BASE 이상인 자리는 sysfs.rs가 맡아요.
pub const SYSFS_ROOT: ProcId = ProcId { pid: 0, kind: crate::sysfs::ROOT, arg: 0 };

fn is_sys(id: ProcId) -> bool {
    id.pid == 0 && id.kind >= crate::sysfs::BASE
}

impl ProcId {
    pub const ROOT: ProcId = ProcId { pid: 0, kind: K_ROOT, arg: 0 };
    const fn top(kind: u16) -> ProcId {
        ProcId { pid: 0, kind, arg: 0 }
    }
}

const K_ROOT: u16 = 0;
// /proc 바로 아래 파일들
const K_MEMINFO: u16 = 1;
const K_UPTIME: u16 = 2;
const K_LOADAVG: u16 = 3;
const K_CPUINFO: u16 = 4;
const K_MOUNTS: u16 = 5;
const K_STAT: u16 = 6;
const K_VERSION: u16 = 7;
const K_FILESYSTEMS: u16 = 8;
const K_CMDLINE: u16 = 9;
const K_SELF: u16 = 10;
const K_THREAD_SELF: u16 = 11;
const K_NET: u16 = 12;
const K_SYS: u16 = 13;
const K_DEVICES: u16 = 15;
const K_PARTITIONS: u16 = 16;
const K_SWAPS: u16 = 17;
const K_INTERRUPTS: u16 = 18;
const K_KMSG: u16 = 19;
/// (30단계) 커널 기록
const K_AUDIT: u16 = 20;
const K_AUDIT_STATUS: u16 = 21;
/// (37단계) 화면에 보이는 글자들
const K_CONSOLE: u16 = 22;
/// (38단계) 정책 숫자(모든 세션)
const K_POLICY_STATUS: u16 = 23;
/// (48단계) 파일 잠금
const K_LOCKS: u16 = 24;
/// (51단계) 서명된 프로그램만 실행
const K_SIGNED: u16 = 25;
/// (50단계) 되돌리기: 명령 목록과 숫자
const K_UNDO: u16 = 160;
const K_UNDO_STATUS: u16 = 161;
const K_PUNDO: u16 = 162;
// /proc/net
const K_NET_DEV: u16 = 30;
const K_NET_ROUTE: u16 = 31;
const K_NET_TCP: u16 = 32;
const K_NET_UDP: u16 = 33;
const K_NET_ARP: u16 = 34;
const K_NET_UNIX: u16 = 35;
const K_NET_TCP6: u16 = 36;
const K_NET_UDP6: u16 = 37;
const K_NET_RAW: u16 = 38;
const K_NET_RAW6: u16 = 39;
/// (53단계)
const K_NET_VSOCK: u16 = 40;
/// (35단계)
const K_NET_IF_INET6: u16 = 54;
const K_NET_IPV6_ROUTE: u16 = 55;
// /proc/sys
const K_SYS_KERNEL: u16 = 41;
const K_HOSTNAME: u16 = 42;
const K_OSRELEASE: u16 = 43;
const K_OSTYPE: u16 = 44;
const K_SYSVERSION: u16 = 45;
const K_PIDMAX: u16 = 46;
const K_DOMAINNAME: u16 = 47;
// (34단계) /proc/sysvipc
const K_SYSVIPC: u16 = 50;
const K_SYSVIPC_SHM: u16 = 51;
const K_SYSVIPC_SEM: u16 = 52;
const K_SYSVIPC_MSG: u16 = 53;
// /proc/<pid>
const K_PID: u16 = 100;
const K_PSTAT: u16 = 101;
const K_PSTATUS: u16 = 102;
const K_PCMDLINE: u16 = 103;
const K_PCOMM: u16 = 104;
const K_PEXE: u16 = 105;
const K_PCWD: u16 = 106;
const K_PFD: u16 = 107;
const K_PFDN: u16 = 108;
const K_PENVIRON: u16 = 109;
const K_PSTATM: u16 = 110;
const K_PROOT: u16 = 111;
const K_PMOUNTS: u16 = 113;
const K_PTASK: u16 = 114;
const K_PMAPS: u16 = 115;
const K_PMOUNTINFO: u16 = 116;
const K_PLIMITS: u16 = 117;
const K_POOMADJ: u16 = 118;
const K_POOMSCORE: u16 = 119;
/// (38단계) 프로세스의 정책: 읽으면 규칙, 자기 자신이 쓰면 정책을 하나 더 쌓아요. policy_error는 쓰다 틀린 까닭.
const K_PPOLICY: u16 = 120;
const K_PPOLICY_ERROR: u16 = 121;
/// (48단계) 열린 파일마다 위치·깃발, pidfd면 가리키는 프로세스
const K_PFDINFO: u16 = 124;
const K_PFDINFON: u16 = 125;
/// (46단계) 프로세스의 메모리(그 주소를 파일 위치로)와 보조 벡터. gdb가 여기로 읽고 써요.
/// 열린 mem은 K_PMEM_OPEN이고, arg가 열 때의 주소 공간 번호(UserInfo::mm_id)예요.
const K_PMEM: u16 = 126;
const K_PMEM_OPEN: u16 = 127;
const K_PAUXV: u16 = 128;
/// (48단계) /proc/<pid>/ns와 그 아래 링크(K_PNS_LINK + ns::NAMES의 차례), 그리고 링크를 따라간 이름 공간 자체
const K_PNS: u16 = 130;
const K_PNS_LINK: u16 = 131;
const K_PNS_FILE: u16 = 141;

/// (번호, 이름, 종류)
const TOP: &[(u16, &str, u32)] = &[
    (K_MEMINFO, "meminfo", S_IFREG | 0o444),
    (K_UPTIME, "uptime", S_IFREG | 0o444),
    (K_LOADAVG, "loadavg", S_IFREG | 0o444),
    (K_CPUINFO, "cpuinfo", S_IFREG | 0o444),
    (K_MOUNTS, "mounts", S_IFLNK | 0o777),
    (K_STAT, "stat", S_IFREG | 0o444),
    (K_VERSION, "version", S_IFREG | 0o444),
    (K_FILESYSTEMS, "filesystems", S_IFREG | 0o444),
    (K_CMDLINE, "cmdline", S_IFREG | 0o444),
    (K_SELF, "self", S_IFLNK | 0o777),
    (K_THREAD_SELF, "thread-self", S_IFLNK | 0o777),
    (K_NET, "net", S_IFDIR | 0o555),
    (K_SYS, "sys", S_IFDIR | 0o555),
    (K_SYSVIPC, "sysvipc", S_IFDIR | 0o555),
    (K_DEVICES, "devices", S_IFREG | 0o444),
    (K_PARTITIONS, "partitions", S_IFREG | 0o444),
    (K_SWAPS, "swaps", S_IFREG | 0o444),
    (K_INTERRUPTS, "interrupts", S_IFREG | 0o444),
    (K_KMSG, "kmsg", S_IFREG | 0o400),
    (K_AUDIT, "audit", S_IFREG | 0o400),
    (K_AUDIT_STATUS, "audit_status", S_IFREG | 0o444),
    (K_CONSOLE, "console", S_IFREG | 0o400),
    (K_POLICY_STATUS, "policy_status", S_IFREG | 0o444),
    (K_LOCKS, "locks", S_IFREG | 0o444),
    (K_SIGNED, "signed", S_IFREG | 0o644),
    (K_UNDO, "undo", S_IFREG | 0o444),
    (K_UNDO_STATUS, "undo_status", S_IFREG | 0o444),
];

const NET: &[(u16, &str, u32)] = &[
    (K_NET_DEV, "dev", S_IFREG | 0o444),
    (K_NET_ROUTE, "route", S_IFREG | 0o444),
    (K_NET_TCP, "tcp", S_IFREG | 0o444),
    (K_NET_UDP, "udp", S_IFREG | 0o444),
    (K_NET_ARP, "arp", S_IFREG | 0o444),
    (K_NET_UNIX, "unix", S_IFREG | 0o444),
    (K_NET_TCP6, "tcp6", S_IFREG | 0o444),
    (K_NET_UDP6, "udp6", S_IFREG | 0o444),
    (K_NET_RAW, "raw", S_IFREG | 0o444),
    (K_NET_RAW6, "raw6", S_IFREG | 0o444),
    (K_NET_VSOCK, "vsock", S_IFREG | 0o444),
    (K_NET_IF_INET6, "if_inet6", S_IFREG | 0o444),
    (K_NET_IPV6_ROUTE, "ipv6_route", S_IFREG | 0o444),
];

const SYSVIPC: &[(u16, &str, u32)] = &[
    (K_SYSVIPC_SHM, "shm", S_IFREG | 0o444),
    (K_SYSVIPC_SEM, "sem", S_IFREG | 0o444),
    (K_SYSVIPC_MSG, "msg", S_IFREG | 0o444),
];

const SYS_KERNEL: &[(u16, &str, u32)] = &[
    (K_HOSTNAME, "hostname", S_IFREG | 0o644),
    (K_DOMAINNAME, "domainname", S_IFREG | 0o644),
    (K_OSRELEASE, "osrelease", S_IFREG | 0o444),
    (K_OSTYPE, "ostype", S_IFREG | 0o444),
    (K_SYSVERSION, "version", S_IFREG | 0o444),
    (K_PIDMAX, "pid_max", S_IFREG | 0o444),
];

const PID: &[(u16, &str, u32)] = &[
    (K_PSTAT, "stat", S_IFREG | 0o444),
    (K_PSTATUS, "status", S_IFREG | 0o444),
    (K_PSTATM, "statm", S_IFREG | 0o444),
    (K_PCMDLINE, "cmdline", S_IFREG | 0o444),
    (K_PCOMM, "comm", S_IFREG | 0o644),
    (K_PENVIRON, "environ", S_IFREG | 0o400),
    (K_PEXE, "exe", S_IFLNK | 0o777),
    (K_PCWD, "cwd", S_IFLNK | 0o777),
    (K_PROOT, "root", S_IFLNK | 0o777),
    (K_PFD, "fd", S_IFDIR | 0o500),
    (K_PFDINFO, "fdinfo", S_IFDIR | 0o500),
    (K_PMOUNTS, "mounts", S_IFREG | 0o444),
    (K_PMAPS, "maps", S_IFREG | 0o444),
    (K_PMOUNTINFO, "mountinfo", S_IFREG | 0o444),
    (K_PLIMITS, "limits", S_IFREG | 0o444),
    (K_POOMADJ, "oom_score_adj", S_IFREG | 0o644),
    (K_POOMSCORE, "oom_score", S_IFREG | 0o444),
    (K_PPOLICY, "policy", S_IFREG | 0o644),
    (K_PPOLICY_ERROR, "policy_error", S_IFREG | 0o444),
    (K_PUNDO, "undo", S_IFREG | 0o644),
    (K_PTASK, "task", S_IFDIR | 0o555),
    (K_PNS, "ns", S_IFDIR | 0o511),
    (K_PMEM, "mem", S_IFREG | 0o600),
    (K_PAUXV, "auxv", S_IFREG | 0o400),
];

// ---------------------------------------------------------------------------
// 이름과 시스템 정보
// ---------------------------------------------------------------------------

pub const RELEASE: &str = "55.0-ferrox";
pub const VERSION_TEXT: &str = "#53 SMP Ferrox stage 53 (hobby OS in Rust)";

/// 호스트 이름(sethostname, /etc/hostname, /proc/sys/kernel/hostname)
static HOSTNAME: crate::lock::IrqLock<[u8; 65]> = crate::lock::IrqLock::new(*b"ferrox\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
static DOMAINNAME: crate::lock::IrqLock<[u8; 65]> = crate::lock::IrqLock::new(*b"(none)\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0");

/// (48단계) 지금 태스크의 UTS 이름 공간에 있는 칸(호스트 이름, 도메인 이름)
fn uts_slots() -> (&'static crate::lock::IrqLock<[u8; 65]>, &'static crate::lock::IrqLock<[u8; 65]>) {
    match crate::ns::current_uts() {
        Some(u) => (&u.host, &u.dom),
        None => (&HOSTNAME, &DOMAINNAME),
    }
}

/// 새 UTS 이름 공간이 물려받을 이름 둘
pub fn uts_names() -> ([u8; 65], [u8; 65]) {
    let (h, d) = uts_slots();
    let host = *h.lock();
    let dom = *d.lock();
    (host, dom)
}

/// /proc/<pid>/ns/<이름> 링크면 (pid, 종류)
pub fn ns_link(id: ProcId) -> Option<(u64, u32)> {
    let n = crate::ns::NAMES.len() as u16;
    (K_PNS_LINK..K_PNS_LINK + n).contains(&id.kind).then(|| (id.pid as u64, (id.kind - K_PNS_LINK) as u32))
}

/// 그 링크가 가리키는 것(경로 풀기가 물어봐요)
pub fn follow_ns(id: crate::vfs::FileId) -> Option<crate::vfs::FileId> {
    let crate::vfs::FileId::Proc(p) = id else { return None };
    ns_link(p).map(|(_, which)| crate::vfs::FileId::Proc(ProcId { kind: K_PNS_FILE + which as u16, ..p }))
}

/// (46단계) 파일을 열 때(권한 비트는 이미 봤어요): mem과 auxv는 ptrace로 붙을 수 있는 사이여야 해요.
/// mem이면 지금의 주소 공간에 묶어서 돌려줘요. 나머지는 그대로예요.
pub fn on_open(id: crate::vfs::FileId, writable: bool) -> Result<crate::vfs::FileId, SysError> {
    match id {
        crate::vfs::FileId::Proc(p) if p.kind == K_PMEM => {
            let arg = crate::ptrace::mem_open(p.pid as u64, writable)?;
            Ok(crate::vfs::FileId::Proc(ProcId { kind: K_PMEM_OPEN, arg, ..p }))
        }
        crate::vfs::FileId::Proc(p) if p.kind == K_PAUXV => crate::ptrace::auxv(p.pid as u64).map(|_| id),
        _ => Ok(id),
    }
}

/// (46단계) 열어 둔 /proc/<pid>/mem이면 그 주소 공간의 번호
pub fn mem_space(id: ProcId) -> Option<u32> {
    (id.kind == K_PMEM_OPEN).then_some(id.arg)
}

fn name_of(b: &[u8; 65]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(64);
    String::from_utf8_lossy(&b[..end]).into_owned()
}

pub fn hostname() -> String {
    name_of(&uts_slots().0.lock())
}

pub fn domainname() -> String {
    name_of(&uts_slots().1.lock())
}

fn set_name(slot: &crate::lock::IrqLock<[u8; 65]>, name: &[u8]) -> Result<(), SysError> {
    let name = match name.iter().position(|&c| c == b'\n' || c == 0) {
        Some(i) => &name[..i],
        None => name,
    };
    if name.len() > 64 {
        return Err(SysError::Invalid);
    }
    let mut b = slot.lock();
    *b = [0; 65];
    b[..name.len()].copy_from_slice(name);
    Ok(())
}

pub fn set_hostname(name: &[u8]) -> Result<(), SysError> {
    set_name(uts_slots().0, name)
}

pub fn set_domainname(name: &[u8]) -> Result<(), SysError> {
    set_name(uts_slots().1, name)
}

/// 부팅한 시각(유닉스 시간)
pub fn boot_time() -> Time {
    let now = crate::clock::now_ns();
    let up = crate::clock::uptime_ns();
    let b = now.saturating_sub(up);
    Time { sec: (b / 1_000_000_000) as i64, nsec: 0 }
}

// ---------------------------------------------------------------------------
// 부하 평균(loadavg): 5초마다 "실행할 수 있는 태스크 수"를 재서 1분, 5분, 15분 지수 평균을 내요.
// 리눅스와 같은 고정 소수점 계산(11비트)이에요.
// ---------------------------------------------------------------------------

const FSHIFT: u64 = 11;
const FIXED_1: u64 = 1 << FSHIFT;
const EXP_1: u64 = 1884;
const EXP_5: u64 = 2014;
const EXP_15: u64 = 2037;
static LOAD: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

fn calc_load(load: u64, exp: u64, active: u64) -> u64 {
    (load * exp + active * (FIXED_1 - exp)) / FIXED_1
}

/// 커널 태스크 "loadavg": 5초마다 깨어나 셈을 해요.
pub fn loadavg_task(_: usize) {
    loop {
        crate::scheduler::sleep(5 * crate::pic::TIMER_HZ as u64);
        // 지금 이 태스크도 돌고 있으니 하나 빼요.
        let active = crate::scheduler::runnable_count().saturating_sub(1) as u64 * FIXED_1;
        for (i, exp) in [EXP_1, EXP_5, EXP_15].iter().enumerate() {
            let old = LOAD[i].load(Ordering::Relaxed);
            LOAD[i].store(calc_load(old, *exp, active), Ordering::Relaxed);
        }
    }
}

/// sysinfo가 쓰는 값(1 << 16 단위)
pub fn loads_sysinfo() -> [u64; 3] {
    let mut out = [0; 3];
    for (i, o) in out.iter_mut().enumerate() {
        *o = LOAD[i].load(Ordering::Relaxed) << (16 - FSHIFT);
    }
    out
}

fn load_text(v: u64) -> String {
    let v = v + FIXED_1 / 200;
    format!("{}.{:02}", v >> FSHIFT, ((v & (FIXED_1 - 1)) * 100) >> FSHIFT)
}

// ---------------------------------------------------------------------------
// 프로세스 정보 모으기
// ---------------------------------------------------------------------------

pub struct PInfo {
    pub tid: u64,
    pub tgid: u64,
    pub ppid: u64,
    pub pgid: u64,
    pub sid: u64,
    pub name: String,
    pub state: char,
    pub ticks: u64,
    pub threads: usize,
    pub pages: usize,
    pub cmdline: Vec<u8>,
    pub exe: String,
    pub cwd: String,
    pub cred: crate::vfs::Cred,
    pub start_ns: u64,
    pub nice: i32,
    pub sigmask: u64,
    pub pending: u64,
    pub ignored: u64,
    pub caught: u64,
    pub fds: Vec<(usize, String)>,
    pub is_user: bool,
    pub cpu: usize,
    pub vsize: u64,
    /// (33단계) 자원 한도와 oom_score_adj
    pub rlimits: crate::rlimit::Limits,
    pub oom_score_adj: i32,
    /// (48단계) ptrace, seccomp, 이름 공간
    pub ext: crate::compat::ProcExt,
}

fn state_char(t: &crate::task::Task) -> char {
    use crate::task::State;
    match t.state {
        State::Ready | State::Running => 'R',
        State::Finished => 'Z',
        State::Stopped => 'T',
        State::Traced => 't',
        _ => 'S',
    }
}

/// (43단계) 진짜 경로를 읽는 프로세스의 루트 안 경로로 보여 줘요. 루트 밖이면 진짜 경로 그대로예요
/// (리눅스도 루트 밖은 그대로 보여 줘요). 경로가 아닌 것(pipe:[..])은 그대로.
fn shown(real: String) -> String {
    if real.starts_with('/') {
        crate::vfs::view_path(&real).unwrap_or(real)
    } else {
        real
    }
}

/// describe_fd를 읽는 프로세스의 루트 안 경로로(감사 기록용).
/// (43단계 점검) 루트 밖 파일은 앞에 (unreachable)을 붙여요. 안 그러면 루트 안의 같은 이름 파일처럼 읽혀요.
pub fn describe_fd_view(f: &crate::task::OpenFile) -> String {
    let real = describe_fd(f);
    if real.starts_with('/') && !real.starts_with("/dev/") && crate::vfs::view_path(&real).is_none() {
        return format!("(unreachable){}", real);
    }
    shown(real)
}

/// (43단계 점검) 링크를 따라갈 때 쓰는 진짜 경로: /proc/PID/exe·cwd·root와, 파일이나 디렉터리를 연 fd/N.
/// 장치, 파이프처럼 자리가 없는 것은 None이에요(readlink의 글을 그대로 써요).
pub fn magic_path(id: ProcId) -> Option<String> {
    use crate::task::Handle;
    use crate::vfs::FileId;
    if is_sys(id) {
        return None;
    }
    match id.kind {
        K_PEXE => gather(id.pid as u64, id.arg == 1, false).map(|i| i.exe),
        K_PCWD => gather(id.pid as u64, id.arg == 1, false).map(|i| i.cwd),
        K_PROOT => gather(id.pid as u64, id.arg == 1, false).map(|i| i.cred.root.as_ref().map_or_else(|| String::from("/"), |r| r.path.clone())),
        K_PFDN => {
            let mut open = None;
            crate::scheduler::with_each(|t| {
                if open.is_none() && t.id == id.pid as u64 {
                    open = t.files.lock().fds.get(id.arg as usize).cloned().flatten();
                }
            });
            let open = open?;
            match &open.handle {
                Handle::Dir { path, .. } => Some(path.clone()),
                Handle::File { file: FileId::Ram(_) | FileId::Disk(..), .. } if !open.path.is_empty() => Some(open.path.clone()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// /proc/PID/mounts·mountinfo에 보여 줄 마운트: 그 프로세스의 마운트 이름공간(48단계)에서, chroot했으면 그 루트 안의 것만(43단계)
fn mounts_of(id: ProcId) -> Result<Vec<crate::vfs::Mount>, SysError> {
    let pid = if id.pid == 0 { crate::scheduler::current_tgid() } else { id.pid as u64 };
    Ok(crate::vfs::seen_mounts(crate::vfs::mount_table_of(pid)?, &cred_of(id)?))
}

/// /proc/PID/mounts처럼 그 프로세스의 눈으로 보여 줄 것: PID의 자격(PID가 없는 파일이면 읽는 쪽)
fn cred_of(id: ProcId) -> Result<crate::vfs::Cred, SysError> {
    if id.pid == 0 {
        return Ok(crate::vfs::cred());
    }
    gather(id.pid as u64, id.arg == 1, false).map(|i| i.cred).ok_or(SysError::NotFound)
}

/// fd 하나가 가리키는 것(readlink /proc/pid/fd/N). 파일·디렉터리는 진짜 경로예요(정책 검사도 이걸 써요).
pub fn describe_fd(f: &crate::task::OpenFile) -> String {
    use crate::task::Handle;
    match &f.handle {
        Handle::Keyboard | Handle::Console => String::from("/dev/tty1"),
        Handle::PtySlave(t) => alloc::format!("/dev/pts/{}", t.index),
        Handle::PtyMaster(_) => String::from("/dev/ptmx"),
        Handle::Null => String::from("/dev/null"),
        Handle::File { .. } => {
            if f.path.is_empty() {
                String::from("/(unknown)")
            } else {
                f.path.clone()
            }
        }
        Handle::Dir { path, .. } => path.clone(),
        Handle::PipeRead(p) | Handle::PipeWrite(p) | Handle::PipeBoth(p) => format!("pipe:[{}]", p.as_ref() as *const _ as usize as u64 % 100_000_000),
        Handle::Udp { id } => format!("socket:[{}]", 20000 + id),
        Handle::Tcp { .. } => String::from("socket:[tcp]"),
        Handle::Socket(s) => format!("socket:[{}]", s.as_ref() as *const _ as usize as u64 % 100_000_000),
        Handle::Epoll(_) => String::from("anon_inode:[eventpoll]"),
        Handle::EventFd(_) => String::from("anon_inode:[eventfd]"),
        Handle::Anon(a) => a.link_text().unwrap_or_else(|| format!("anon_inode:[{}]", a.kind())),
    }
}

/// pid의 프로세스(thread면 그 스레드) 정보. with_fds면 fd 목록도 모아요.
pub fn gather(pid: u64, thread: bool, with_fds: bool) -> Option<PInfo> {
    let i = gather_task(pid, thread, with_fds);
    if i.is_none() && pid == 1 && !user_pid_exists(1) {
        return Some(init_info());
    }
    i.map(|mut i| {
        // (19단계) 부모가 사용자 프로세스가 아니면(커널이 띄운 셸, svd) 리눅스처럼 1번(init)의 자식으로 보여요.
        if i.ppid != 0 && !user_pid_exists(i.ppid) || i.ppid == 0 {
            i.ppid = 1;
        }
        i
    })
}

pub fn user_pid_exists(pid: u64) -> bool {
    crate::scheduler::any_task(|t| t.is_user() && t.state != crate::task::State::Finished && t.tgid == pid)
}

/// (19단계) 1번 프로세스 자리. Ferrox에는 init 프로그램이 따로 없고 커널이 그 일을 해요.
/// 그래서 ps, pstree가 리눅스처럼 1번에서 시작할 수 있게 /proc/1을 커널 몫으로 보여 줘요.
fn init_info() -> PInfo {
    PInfo {
        tid: 1,
        tgid: 1,
        ppid: 0,
        pgid: 1,
        sid: 1,
        name: String::from("init"),
        state: 'S',
        ticks: 0,
        threads: 1,
        pages: 0,
        cmdline: b"init\0".to_vec(),
        exe: String::from("/boot/kernel"),
        cwd: String::from("/"),
        cred: crate::vfs::Cred::root(),
        start_ns: 0,
        nice: 0,
        sigmask: 0,
        pending: 0,
        ignored: !0,
        caught: 0,
        fds: Vec::new(),
        is_user: true,
        cpu: 0,
        vsize: 0,
        rlimits: crate::rlimit::defaults(),
        oom_score_adj: 0,
        ext: crate::compat::ProcExt::default(),
    }
}

fn gather_task(pid: u64, thread: bool, with_fds: bool) -> Option<PInfo> {
    let mut info: Option<PInfo> = None;
    let mut ticks = 0u64;
    let mut threads = 0usize;
    crate::scheduler::with_each(|t| {
        if t.state == crate::task::State::Finished || !t.is_user() {
            return;
        }
        let mine = if thread { t.id == pid } else { t.tgid == pid };
        if !mine {
            return;
        }
        ticks += t.cpu_ticks.load(Ordering::Relaxed);
        threads += 1;
        if (thread && t.id == pid) || (!thread && (t.id == t.tgid || info.is_none())) {
            let (pages, vsize) = t
                .user
                .as_ref()
                .map(|u| {
                    let mm = u.mm();
                    let v: u64 = mm.regions.iter().map(|r| r.end - r.start).sum();
                    (mm.pages, v + mm.pages as u64 * 4096)
                })
                .unwrap_or((0, 0));
            let mut ignored = 0u64;
            let mut caught = 0u64;
            for (n, a) in t.sigactions.iter().enumerate().skip(1) {
                if a.handler == 1 {
                    ignored |= 1 << (n - 1);
                } else if a.handler > 1 {
                    caught |= 1 << (n - 1);
                }
            }
            let fds = if with_fds {
                t.files
                    .lock()
                    .fds
                    .iter()
                    .enumerate()
                    .filter_map(|(i, f)| f.as_ref().map(|f| (i, describe_fd(f))))
                    .collect()
            } else {
                Vec::new()
            };
            info = Some(PInfo {
                tid: t.id,
                tgid: t.tgid,
                ppid: t.parent,
                pgid: t.pgid,
                sid: t.sid,
                name: t.name.clone(),
                state: state_char(t),
                ticks: 0,
                threads: 0,
                pages,
                cmdline: t.cmdline.clone(),
                exe: t.exe.clone(),
                cwd: t.cwd.clone(),
                cred: t.cred.clone(),
                start_ns: t.start_ns,
                nice: t.nice,
                sigmask: t.sigmask,
                pending: t.pending,
                ignored,
                caught,
                fds,
                is_user: true,
                cpu: t.cpu.load(Ordering::Relaxed),
                vsize,
                rlimits: t.rlimits,
                oom_score_adj: t.oom_score_adj,
                ext: t.x.proc_ext(),
            });
        }
    });
    let mut i = info?;
    i.ticks = if thread { i.ticks } else { ticks };
    if thread {
        crate::scheduler::with_each(|t| {
            if t.id == pid {
                i.ticks = t.cpu_ticks.load(Ordering::Relaxed);
            }
        });
    }
    i.threads = threads;
    // 프로세스 전체 상태: 스레드 중 하나라도 돌고 있으면 R
    Some(i)
}

/// 살아 있는 사용자 프로세스 번호들(tgid)
pub fn pids() -> Vec<u64> {
    let mut v = Vec::new();
    crate::scheduler::with_each(|t| {
        if t.is_user() && t.state != crate::task::State::Finished && !v.contains(&t.tgid) {
            v.push(t.tgid);
        }
    });
    if !v.contains(&1) {
        v.push(1);
    }
    v.sort_unstable();
    v
}

fn tids(tgid: u64) -> Vec<u64> {
    let mut v = Vec::new();
    if tgid == 1 && !user_pid_exists(1) {
        v.push(1);
    }
    crate::scheduler::with_each(|t| {
        if t.is_user() && t.tgid == tgid && t.state != crate::task::State::Finished {
            v.push(t.id);
        }
    });
    v.sort_unstable();
    v
}

fn exists(pid: u32, thread: bool) -> bool {
    if pid == 1 && !user_pid_exists(1) {
        return true;
    }
    crate::scheduler::any_task(|t| {
        t.is_user() && t.state != crate::task::State::Finished && if thread { t.id == pid as u64 } else { t.tgid == pid as u64 }
    })
}

// ---------------------------------------------------------------------------
// vfs가 부르는 것들
// ---------------------------------------------------------------------------

fn table_for(id: ProcId) -> Option<&'static [(u16, &'static str, u32)]> {
    match id.kind {
        K_ROOT => Some(TOP),
        K_NET => Some(NET),
        K_SYSVIPC => Some(SYSVIPC),
        K_SYS_KERNEL => Some(SYS_KERNEL),
        K_PID => Some(PID),
        _ => None,
    }
}

fn mode_of(id: ProcId) -> Result<u32, SysError> {
    let all = [TOP, NET, SYSVIPC, SYS_KERNEL, PID];
    match id.kind {
        K_ROOT | K_PID | K_SYS => Ok(S_IFDIR | 0o555),
        K_SYS_KERNEL => Ok(S_IFDIR | 0o555),
        K_PFDN => Ok(S_IFLNK | 0o700),
        K_PFDINFON => Ok(S_IFREG | 0o400),
        K_PNS_LINK..K_PNS_FILE => Ok(S_IFLNK | 0o777),
        K_PNS_FILE..=150 => Ok(S_IFREG | 0o444),
        k => all.iter().flat_map(|t| t.iter()).find(|e| e.0 == k).map(|e| e.2).ok_or(SysError::NotFound),
    }
}

pub fn lookup(dir: ProcId, name: &str) -> Result<ProcId, SysError> {
    if is_sys(dir) {
        return crate::sysfs::lookup(dir, name);
    }
    match dir.kind {
        K_ROOT => {
            if let Ok(n) = name.parse::<u32>() {
                if exists(n, false) {
                    return Ok(ProcId { pid: n, kind: K_PID, arg: 0 });
                }
                return Err(SysError::NotFound);
            }
            TOP.iter().find(|e| e.1 == name).map(|e| ProcId::top(e.0)).ok_or(SysError::NotFound)
        }
        K_NET => NET.iter().find(|e| e.1 == name).map(|e| ProcId::top(e.0)).ok_or(SysError::NotFound),
        K_SYSVIPC => SYSVIPC.iter().find(|e| e.1 == name).map(|e| ProcId::top(e.0)).ok_or(SysError::NotFound),
        K_SYS => {
            if name == "kernel" {
                Ok(ProcId::top(K_SYS_KERNEL))
            } else {
                Err(SysError::NotFound)
            }
        }
        K_SYS_KERNEL => SYS_KERNEL.iter().find(|e| e.1 == name).map(|e| ProcId::top(e.0)).ok_or(SysError::NotFound),
        K_PID => {
            if !exists(dir.pid, dir.arg == 1) {
                return Err(SysError::NotFound);
            }
            if dir.arg == 1 && name == "task" {
                return Err(SysError::NotFound);
            }
            PID.iter()
                .find(|e| e.1 == name)
                .map(|e| ProcId { pid: dir.pid, kind: e.0, arg: dir.arg })
                .ok_or(SysError::NotFound)
        }
        K_PNS => {
            let i = crate::ns::NAMES.iter().position(|n| *n == name).ok_or(SysError::NotFound)?;
            Ok(ProcId { kind: K_PNS_LINK + i as u16, ..dir })
        }
        K_PFD | K_PFDINFO => {
            let n: u32 = name.parse().map_err(|_| SysError::NotFound)?;
            let info = gather(dir.pid as u64, dir.arg == 1, true).ok_or(SysError::NotFound)?;
            if info.fds.iter().any(|(i, _)| *i == n as usize) {
                Ok(ProcId { pid: dir.pid, kind: if dir.kind == K_PFD { K_PFDN } else { K_PFDINFON }, arg: n })
            } else {
                Err(SysError::NotFound)
            }
        }
        K_PTASK => {
            let n: u64 = name.parse().map_err(|_| SysError::NotFound)?;
            if tids(dir.pid as u64).contains(&n) {
                Ok(ProcId { pid: n as u32, kind: K_PID, arg: 1 })
            } else {
                Err(SysError::NotFound)
            }
        }
        _ => Err(SysError::NotDir),
    }
}

pub fn meta(id: ProcId) -> Result<Meta, SysError> {
    let boot = boot_time();
    // (46단계) 열어 둔 mem의 fstat은 이름으로 본 것과 같아요(pid 칸은 스레드 번호일 수도 있어요).
    let id = if id.kind == K_PMEM_OPEN && !is_sys(id) { ProcId { kind: K_PMEM, arg: 1, ..id } } else { id };
    if is_sys(id) {
        let mode = crate::sysfs::mode_of(id)?;
        return Ok(Meta {
            mode,
            uid: 0,
            gid: 0,
            nlink: if mode & 0o170000 == S_IFDIR { 2 } else { 1 },
            // 리눅스 sysfs처럼 파일 크기는 4096으로 보여요(진짜 길이는 읽어 봐야 알아요).
            size: if mode & 0o170000 == S_IFREG { 4096 } else { 0 },
            atime: boot,
            mtime: boot,
            ctime: boot,
            rdev: 0,
            blocks: 0,
            blksize: 4096,
            ino: crate::sysfs::ino_of(id),
            dev: crate::vfs::DEV_SYSFS,
        });
    }
    let mode = mode_of(id)?;
    let (mut uid, mut gid, mut t) = (0, 0, boot);
    if id.pid != 0 {
        let info = gather(id.pid as u64, id.arg == 1, false).ok_or(SysError::NotFound)?;
        uid = info.cred.euid;
        gid = info.cred.egid;
        // (48단계) dumpable이 아닌 프로세스의 파일은 root 것이에요. 폴더 자체(ps가 봐요)는 그대로 둬요.
        // 단, 자기 자신의 정책과 되돌리기 파일은 자기 것이에요: 커널이 어차피 자기 프로세스의 부탁만 받는데, root에서 보통
        // 사용자로 내려온 프로그램(su, sshd의 자식)이 exec 전에 스스로 정책을 걸거나 되돌리지 못했어요.
        // (46단계) 누구나 보는 폴더(0555)만 그대로 둬요. fd 같은 폴더는 이름만으로도 여는 파일을 알려 줘요(리눅스의
        // task_dump_owner와 같아요). 자기 fd 폴더는 언제나 볼 수 있어요(proc_fd_permission): 권한을 내려놓은 프로그램도
        // /dev/fd와 /proc/self/fd를 써요.
        let own = matches!(id.kind, K_PPOLICY | K_PPOLICY_ERROR | K_PUNDO | K_PFD) && info.tgid == crate::scheduler::current_tgid();
        if info.ext.undumpable && mode != S_IFDIR | 0o555 && !own {
            (uid, gid) = (0, 0);
        }
        let ns = boot.sec as u64 * 1_000_000_000 + info.start_ns;
        t = Time { sec: (ns / 1_000_000_000) as i64, nsec: (ns % 1_000_000_000) as u32 };
    }
    // (48단계) 이름 공간은 어느 pid로 보든 같은 (장치, 아이노드)예요.
    if (K_PNS_FILE..=150).contains(&id.kind) {
        let (dev, ino) = crate::ns::identity(id.pid as u64, (id.kind - K_PNS_FILE) as u32)?;
        return Ok(Meta { mode, uid: 0, gid: 0, nlink: 1, size: 0, atime: t, mtime: t, ctime: t, rdev: 0, blocks: 0, blksize: 4096, ino, dev });
    }
    let ino = ((id.pid as u64) << 24) | ((id.kind as u64) << 12) | (id.arg as u64 & 0xfff);
    Ok(Meta {
        mode,
        uid,
        gid,
        nlink: if mode & 0o170000 == S_IFDIR { 2 } else { 1 },
        size: 0,
        atime: t,
        mtime: t,
        ctime: t,
        rdev: 0,
        blocks: 0,
        blksize: 1024,
        ino: ino + 2,
        dev: DEV_PROC,
    })
}

pub fn readdir(id: ProcId) -> Result<Vec<DirEnt>, SysError> {
    if is_sys(id) {
        return crate::sysfs::readdir(id);
    }
    let mut out = Vec::new();
    let push = |out: &mut Vec<DirEnt>, name: String, kind: u16, mode: u32, pid: u32, arg: u32| {
        let ino = ((pid as u64) << 24) | ((kind as u64) << 12) | (arg as u64 & 0xfff);
        out.push(DirEnt { name, ino: ino + 2, mode: mode & 0o170000, at: 0 });
    };
    match id.kind {
        K_ROOT => {
            for e in TOP {
                push(&mut out, e.1.to_string(), e.0, e.2, 0, 0);
            }
            for p in pids() {
                push(&mut out, p.to_string(), K_PID, S_IFDIR, p as u32, 0);
            }
        }
        K_SYS => push(&mut out, String::from("kernel"), K_SYS_KERNEL, S_IFDIR, 0, 0),
        K_PFD => {
            let info = gather(id.pid as u64, id.arg == 1, true).ok_or(SysError::NotFound)?;
            for (n, _) in info.fds {
                push(&mut out, n.to_string(), K_PFDN, S_IFLNK, id.pid, n as u32);
            }
        }
        K_PFDINFO => {
            let info = gather(id.pid as u64, id.arg == 1, true).ok_or(SysError::NotFound)?;
            for (n, _) in info.fds {
                push(&mut out, n.to_string(), K_PFDINFON, S_IFREG, id.pid, n as u32);
            }
        }
        K_PNS => {
            for (i, n) in crate::ns::NAMES.iter().enumerate() {
                push(&mut out, n.to_string(), K_PNS_LINK + i as u16, S_IFLNK, id.pid, id.arg);
            }
        }
        K_PTASK => {
            for t in tids(id.pid as u64) {
                push(&mut out, t.to_string(), K_PID, S_IFDIR, t as u32, 1);
            }
        }
        _ => {
            let table = table_for(id).ok_or(SysError::NotDir)?;
            for e in table {
                if id.kind == K_PID && id.arg == 1 && e.0 == K_PTASK {
                    continue;
                }
                push(&mut out, e.1.to_string(), e.0, e.2, id.pid, id.arg);
            }
        }
    }
    Ok(out)
}

/// (46단계) exe, cwd, fd 링크: 내 프로세스이거나 들여다볼 수 있는(ptrace와 같은 규칙) 프로세스만
fn may_look(pid: u64) -> Result<(), SysError> {
    let (me, mine) = (crate::vfs::cred(), crate::scheduler::current_tgid());
    if me.euid == 0 {
        return Ok(());
    }
    let mut ok = None;
    crate::scheduler::with_each(|t| {
        if t.id == pid || t.tgid == pid && ok.is_none() {
            ok = Some(t.tgid == mine || crate::ptrace::may_access(&me, t));
        }
    });
    match ok {
        Some(false) => Err(SysError::Access),
        _ => Ok(()), // 없는 프로세스면 아래에서 ENOENT
    }
}

pub fn readlink(id: ProcId) -> Result<String, SysError> {
    if is_sys(id) {
        return crate::sysfs::readlink(id);
    }
    if matches!(id.kind, K_PEXE | K_PCWD | K_PROOT | K_PFDN) {
        may_look(id.pid as u64)?;
    }
    match id.kind {
        K_SELF => Ok(crate::scheduler::current_tgid().to_string()),
        K_THREAD_SELF => Ok(format!("{}/task/{}", crate::scheduler::current_tgid(), crate::scheduler::current_id())),
        K_MOUNTS => Ok(String::from("self/mounts")),
        K_PEXE => Ok(shown(gather(id.pid as u64, id.arg == 1, false).ok_or(SysError::NotFound)?.exe)),
        // (43단계) chroot한 프로세스의 cwd·root: 커널은 진짜 경로로 기억해요. 읽는 쪽의 루트 안 경로로 보여 줘요
        // (밖에서 보면 진짜 경로, 같은 루트 안에서 보면 "/"부터).
        K_PCWD | K_PROOT => {
            let info = gather(id.pid as u64, id.arg == 1, false).ok_or(SysError::NotFound)?;
            if id.kind == K_PROOT {
                Ok(shown(info.cred.root.as_ref().map(|r| r.path.clone()).unwrap_or_else(|| String::from("/"))))
            } else {
                Ok(shown(info.cwd))
            }
        }
        _ if ns_link(id).is_some() => crate::ns::link_text(id.pid as u64, (id.kind - K_PNS_LINK) as u32),
        K_PFDN => {
            let info = gather(id.pid as u64, id.arg == 1, true).ok_or(SysError::NotFound)?;
            info.fds.into_iter().find(|(n, _)| *n == id.arg as usize).map(|(_, s)| shown(s)).ok_or(SysError::NotFound)
        }
        _ => Err(SysError::Invalid),
    }
}

/// (48단계) /proc/<pid>/fdinfo/<n>
fn fd_info(pid: u64, fd: usize) -> Option<String> {
    let mut found = None;
    crate::scheduler::with_each(|t| {
        if found.is_none() && (t.id == pid || t.tgid == pid) {
            let table = t.files.lock();
            found = table.fds.get(fd).cloned().flatten().map(|f| (f, table.cloexec(fd as usize)));
        }
    });
    let (f, cloexec) = found?;
    let mut flags = f.flags.load(Ordering::Relaxed);
    if cloexec {
        flags |= 0o2000000;
    }
    let mut s = String::new();
    let _ = writeln!(s, "pos:\t{}\nflags:\t0{:o}\nmnt_id:\t0", f.offset.load(Ordering::Relaxed), flags);
    if let crate::task::Handle::Anon(a) = &f.handle {
        s.push_str(&a.fdinfo());
    }
    Some(s)
}

/// /proc/<pid>/fd/<n>인가요? 그렇다면 (pid, n). open이 그 fd를 그대로 복사해요.
pub fn fd_target(id: ProcId) -> Option<(u64, bool, usize)> {
    (id.kind == K_PFDN).then_some((id.pid as u64, id.arg == 1, id.arg as usize))
}

pub fn write(id: ProcId, bytes: &[u8]) -> Result<usize, SysError> {
    let c = crate::vfs::cred();
    match id.kind {
        K_HOSTNAME | K_DOMAINNAME if c.euid != 0 => Err(SysError::Access),
        K_HOSTNAME | K_DOMAINNAME if crate::policy::active() => crate::policy::deny_admin("sethostname").map(|_| 0),
        K_HOSTNAME => set_hostname(bytes).map(|_| bytes.len()),
        K_DOMAINNAME => set_domainname(bytes).map(|_| bytes.len()),
        K_PCOMM => {
            let name = crate::seccomp::clean_name(bytes.trim_ascii_end()); // (48단계) 제어 글자는 '?'로
            let pid = id.pid as u64;
            // (46단계) 내 프로세스의 스레드 이름만 바꿔요(리눅스는 다른 프로세스면 EINVAL).
            let (mine, mut done) = (crate::scheduler::current_tgid(), false);
            crate::scheduler::with_each(|t| {
                if t.id == pid && t.tgid == mine {
                    t.name = name.clone();
                    done = true;
                }
            });
            if done { Ok(bytes.len()) } else { Err(SysError::Invalid) }
        }
        // (38단계) 자기 자신에게만 정책을 붙일 수 있어요(남에게 붙이거나 떼는 길은 없어요).
        K_PPOLICY => {
            // (46단계) setuid 프로그램이 물려받은 번호에 무심코 쓴 글로 정책이 붙지 않게
            if c.uid != c.euid {
                return Err(SysError::Perm);
            }
            let info = gather(id.pid as u64, false, false).ok_or(SysError::NotFound)?;
            if info.tgid != crate::scheduler::current_tgid() {
                return Err(SysError::Perm);
            }
            crate::policy::apply(bytes)
        }
        K_SIGNED => crate::signed::command(bytes),
        // (50단계) 되돌리기 부탁도 자기 자신의 파일로만
        K_PUNDO => {
            let info = gather(id.pid as u64, false, false).ok_or(SysError::NotFound)?;
            if info.tgid != crate::scheduler::current_tgid() {
                return Err(SysError::Perm);
            }
            crate::undo::request(bytes)
        }
        // (33단계) oom_score_adj: -1000 ~ 1000. 낮추기(덜 끝내지게)는 root만, 남의 프로세스는 root만.
        K_POOMADJ => {
            let text = core::str::from_utf8(bytes).map_err(|_| SysError::Invalid)?.trim();
            let adj: i32 = text.parse().map_err(|_| SysError::Invalid)?;
            if !(-1000..=1000).contains(&adj) {
                return Err(SysError::Invalid);
            }
            let info = gather(id.pid as u64, false, false).ok_or(SysError::NotFound)?;
            if !info.is_user || info.tgid == 1 && !user_pid_exists(1) {
                return Err(SysError::Access);
            }
            if c.euid != 0 && (info.cred.uid != c.uid || adj < info.oom_score_adj) {
                return Err(SysError::Access);
            }
            let tgid = info.tgid;
            crate::scheduler::with_each(|t| {
                if t.tgid == tgid {
                    t.oom_score_adj = adj;
                }
            });
            Ok(bytes.len())
        }
        _ => Err(SysError::Access),
    }
}

/// 파일 내용(읽을 때마다 새로 만들어요)
pub fn content(id: ProcId) -> Result<Vec<u8>, SysError> {
    if is_sys(id) {
        return crate::sysfs::content(id);
    }
    let mut s = String::new();
    match id.kind {
        K_MEMINFO => meminfo(&mut s),
        K_UPTIME => {
            let up = crate::clock::uptime_ns();
            let idle = idle_ticks_total() * (1_000_000_000 / crate::pic::TIMER_HZ as u64);
            let _ = writeln!(s, "{}.{:02} {}.{:02}", up / 1_000_000_000, (up / 10_000_000) % 100, idle / 1_000_000_000, (idle / 10_000_000) % 100);
        }
        K_LOADAVG => {
            let l = [0, 1, 2].map(|i| LOAD[i].load(Ordering::Relaxed));
            let _ = writeln!(
                s,
                "{} {} {} {}/{} {}",
                load_text(l[0]),
                load_text(l[1]),
                load_text(l[2]),
                crate::scheduler::runnable_count(),
                crate::scheduler::task_count(),
                crate::scheduler::last_id()
            );
        }
        K_CPUINFO => cpuinfo(&mut s),
        K_MOUNTS | K_PMOUNTS => s = crate::vfs::mounts_text(mounts_of(id)?),
        // (28단계) GNU df·findmnt가 읽는 꼴: 번호 부모 장치 뿌리 자리 옵션 - 종류 원본 옵션
        K_PMOUNTINFO => {
            // (32단계) 마운트 표 그대로: 진짜 부모 번호와 장치 번호(st_dev와 같아요)
            for m in mounts_of(id)? {
                let dev = crate::vfs::meta(m.root).map(|x| x.dev).unwrap_or(0);
                let opt = match (m.ro, m.nosuid) {
                    (true, false) => "ro,relatime",
                    (false, false) => "rw,relatime",
                    (true, true) => "ro,nosuid,relatime",
                    (false, true) => "rw,nosuid,relatime",
                };
                let _ = writeln!(s, "{} {} {}:{} {} {} {} - {} {} {}", m.id, m.parent, dev >> 8, dev & 0xff, m.bind_root, m.path, opt, m.fstype, m.source, opt);
            }
        }
        K_STAT => stat(&mut s),
        K_VERSION => {
            let _ = writeln!(s, "Linux version {} (ferrox@build) (rustc nightly, musl userland) {}", RELEASE, VERSION_TEXT);
        }
        K_FILESYSTEMS => s.push_str("nodev\tsysfs\nnodev\tramfs\nnodev\ttmpfs\nnodev\tproc\nnodev\tdevtmpfs\n\tmyfs\n"),
        K_CMDLINE => {
            // (23단계) PVH로 켜졌으면 VMM(QEMU, Firecracker)이 준 진짜 명령줄을 보여 줘요.
            let given = crate::pvh::cmdline().trim();
            if given.is_empty() {
                s.push_str("console=tty1 root=/dev/ram0 init=/bin/init\n");
            } else {
                s.push_str(given);
                s.push('\n');
            }
        }
        K_DEVICES => s.push_str("Character devices:\n  1 mem\n  4 tty\n  5 /dev/tty\n  5 /dev/console\n\nBlock devices:\n  3 ide0\n 22 ide1\n254 virtblk\n"),
        K_PARTITIONS => {
            s.push_str("major minor  #blocks  name\n\n");
            for d in crate::vfs::DISK.lock().iter() {
                let _ = writeln!(s, "{:4} {:7} {:9} {}", d.devno >> 8, d.devno & 0xff, d.size_bytes / 1024, d.name);
            }
        }
        K_LOCKS => crate::fsmisc::locks_text(&mut s),
        K_SWAPS => s.push_str("Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority\n"),
        K_INTERRUPTS => {
            let _ = writeln!(s, "  0: {:10}   timer", crate::interrupts::TICKS.load(Ordering::Relaxed));
        }
        K_KMSG => return Ok(crate::klog::read_all()),
        K_CONSOLE => s = crate::console::screen_text(),
        K_AUDIT => return Ok(crate::audit::read_all()),
        K_AUDIT_STATUS => s.push_str(&crate::audit::status_text()),
        K_POLICY_STATUS => s.push_str(&crate::policy::status_text()),
        K_SIGNED => s.push_str(&crate::signed::status_text()),
        K_UNDO => s.push_str(&crate::undo::list_text()),
        K_UNDO_STATUS => s.push_str(&crate::undo::status_text()),
        K_SYSVIPC_SHM => s = crate::sysvipc::proc_text("shm"),
        K_SYSVIPC_SEM => s = crate::sysvipc::proc_text("sem"),
        K_SYSVIPC_MSG => s = crate::sysvipc::proc_text("msg"),
        K_NET_VSOCK => crate::vsock::proc_text(&mut s),
        K_NET_DEV | K_NET_ROUTE | K_NET_TCP | K_NET_UDP | K_NET_ARP | K_NET_UNIX | K_NET_TCP6 | K_NET_UDP6 | K_NET_RAW | K_NET_RAW6 => crate::net::proc_text(id.kind - K_NET_DEV, &mut s),
        K_NET_IF_INET6 => crate::net::proc_text(10, &mut s),
        K_NET_IPV6_ROUTE => crate::net::proc_text(11, &mut s),
        K_HOSTNAME => {
            s = hostname();
            s.push('\n');
        }
        K_DOMAINNAME => {
            s = domainname();
            s.push('\n');
        }
        K_OSRELEASE => {
            let _ = writeln!(s, "{}", RELEASE);
        }
        K_OSTYPE => s.push_str("Linux\n"),
        K_SYSVERSION => {
            let _ = writeln!(s, "{}", VERSION_TEXT);
        }
        K_PIDMAX => s.push_str("32768\n"),
        // 내용은 vfs가 mem_read로 바로 읽어요(길이는 리눅스처럼 0으로 보여요).
        K_PMEM | K_PMEM_OPEN => {}
        K_PAUXV => return crate::ptrace::auxv(id.pid as u64).map(|v| v.to_vec()),
        K_PFDINFON => s = fd_info(id.pid as u64, id.arg as usize).ok_or(SysError::NotFound)?,
        K_PSTAT | K_PSTATUS | K_PSTATM | K_PCMDLINE | K_PCOMM | K_PENVIRON | K_PMAPS | K_PLIMITS | K_POOMADJ | K_POOMSCORE | K_PPOLICY | K_PPOLICY_ERROR | K_PUNDO => {
            let info = gather(id.pid as u64, id.arg == 1, false).ok_or(SysError::NotFound)?;
            match id.kind {
                K_PSTAT => pid_stat(&info, &mut s),
                K_PSTATUS => pid_status(&info, &mut s),
                K_PSTATM => {
                    let pages = info.vsize / 4096;
                    let _ = writeln!(s, "{} {} 0 0 0 {} 0", pages, info.pages, pages);
                }
                K_PCMDLINE => return Ok(info.cmdline),
                K_PCOMM => {
                    let _ = writeln!(s, "{}", info.name);
                }
                K_PMAPS => pid_maps(&info, id.pid as u64, &mut s)?,
                K_PLIMITS => crate::rlimit::table(&info.rlimits, &mut s),
                K_POOMADJ => {
                    let _ = writeln!(s, "{}", info.oom_score_adj);
                }
                K_POOMSCORE => {
                    let _ = writeln!(s, "{}", crate::oom::score(info.pages, info.oom_score_adj));
                }
                K_PPOLICY => s.push_str(&crate::policy::text_of(&info.cred.policy)),
                K_PPOLICY_ERROR => s.push_str(&crate::policy::error_text(info.tgid)),
                K_PUNDO => s.push_str(&crate::undo::text_of(info.tgid, info.cred.uid, &info.cred.undo)?),
                _ => {}
            }
        }
        _ => return Err(if mode_of(id)? & 0o170000 == S_IFDIR { SysError::IsDir } else { SysError::Invalid }),
    }
    Ok(s.into_bytes())
}

/// (46단계) /proc/<pid>/maps. 이름은 [stack], [heap]과 실행 파일만 알아요. mmap으로 올린 파일(공유 라이브러리)은
/// 내용을 복사해 두고 어느 파일인지는 적어 두지 않아서 이름 없이 보여요.
fn pid_maps(info: &PInfo, tid: u64, s: &mut String) -> Result<(), SysError> {
    use crate::memory::{NO_EXECUTE, USER, WRITABLE};
    use crate::vm::Kind;
    let list = crate::ptrace::maps(tid)?;
    // 보조 벡터의 AT_PHDR(3)이 든 이어진 조각들이 실행 파일이에요(나머지 하나는 동적 로더).
    let auxv = crate::ptrace::auxv(tid)?;
    let aux = |key: u64| auxv.chunks_exact(16).find(|e| e[0..8] == key.to_le_bytes()).map_or(0, |e| u64::from_le_bytes(e[8..16].try_into().unwrap()));
    let phdr = aux(3);
    const GAP: u64 = 0x20_0000; // 조각 사이의 틈은 많아야 2 MiB(정렬)
    let (mut from, mut to) = (0, 0);
    for &(start, end, _, _) in list.iter().filter(|r| r.3.is_none()) {
        if start > to + GAP {
            if (from..to).contains(&phdr) {
                break;
            }
            from = start;
        }
        to = end;
    }
    if !(from..to).contains(&phdr) {
        (from, to) = (0, 0);
    }
    // 조각이 파일의 어디에서 왔는지. libffi는 이 값으로 자기 코드를 한 번 더 붙여서, 0이라고 하면 엉뚱한 곳으로 뛰었어요
    // (파이썬 ctypes의 콜백이 SIGSEGV로 끝났어요).
    let mut headers = alloc::vec![0u8; if to > from && aux(4) == 56 { aux(5).min(64) as usize * 56 } else { 0 }];
    let read = !headers.is_empty() && matches!(crate::ptrace::mem_read(crate::scheduler::tracing::space_of(tid)?.0, phdr, &mut headers), Ok(n) if n == headers.len());
    let q = |h: &[u8], at: usize| u64::from_le_bytes(h[at..at + 8].try_into().unwrap());
    // (붙인 곳, 파일 자리, 길이): PT_LOAD만, 페이지로 맞춰서
    let loads: Vec<(u64, u64, u64)> = headers.chunks_exact(56).filter(|h| read && h[..4] == 1u32.to_le_bytes())
        .map(|h| (q(h, 16) & !0xfff, q(h, 8) & !0xfff, (q(h, 16) & 0xfff).saturating_add(q(h, 32)))).collect();
    let bias = loads.first().map_or(0, |l| from.wrapping_sub(l.0));
    let offset = |start: u64| {
        let at = start.wrapping_sub(bias);
        loads.iter().rev().find(|l| at >= l.0 && at - l.0 < l.2).map(|l| l.1 + (at - l.0))
    };
    let exe = crate::vfs::walk(&info.exe, true).and_then(|w| crate::vfs::meta(w.id)).ok().map(|m| (m.dev, m.ino));
    for (start, end, flags, kind) in list {
        let bit = |on: bool, c: char| if on { c } else { '-' };
        let shared = kind.is_some_and(Kind::is_shared);
        let line = s.len();
        let at = offset(start).filter(|_| kind.is_none() && (from..to).contains(&start));
        let mine = at.is_some();
        let (dev, ino) = exe.filter(|_| mine).unwrap_or((0, 0));
        let _ = write!(s, "{:08x}-{:08x} {}{}{}{} {:08x} {:02x}:{:02x} {} ", start, end, bit(flags & USER != 0, 'r'),
            bit(flags & USER != 0 && flags & WRITABLE != 0, 'w'), bit(flags & USER != 0 && flags & NO_EXECUTE == 0, 'x'),
            if shared { 's' } else { 'p' }, at.unwrap_or(0), dev >> 8, dev & 0xff, ino);
        let name = match kind {
            Some(Kind::Stack) => "[stack]",
            Some(Kind::Brk) => "[heap]",
            None if mine => &info.exe,
            _ => "",
        };
        if !name.is_empty() {
            while s.len() - line < 73 {
                s.push(' ');
            }
            s.push_str(name);
        }
        s.push('\n');
    }
    Ok(())
}

fn kb(bytes: u64) -> u64 {
    bytes / 1024
}

fn meminfo(s: &mut String) {
    let (used_frames, usable) = crate::memory::frame_stats();
    let total = usable;
    let used = used_frames as u64 * 4096;
    let free = total.saturating_sub(used);
    let heap = crate::allocator::stats();
    // (40단계) initrd를 그대로 가리키는 파일은 RAM(MemTotal) 밖이라 빼요.
    let ram_used = crate::fs::FS.lock().as_ref().map(|r| r.heap_bytes()).unwrap_or(0);
    let dirty: u64 = crate::vfs::DISK.lock().iter().filter_map(|d| d.fs.as_ref()).map(|f| f.dirty_bytes()).sum(); // (54단계)
    let cache: u64 = crate::vfs::DISK.lock().iter().filter_map(|d| d.fs.as_ref()).map(|f| f.cache_kib() as u64 * 1024).sum();
    // 커널 힙 중 아직 안 쓴 부분도 "사용 가능"으로 쳐 줘요(램디스크 파일과 디스크 캐시가 거기서 받아요).
    // (45단계 점검) 아무도 안 붙인 파일 페이지(shm.rs)는 모자라면 바로 돌려받으니 그것도요.
    let idle = crate::shm::idle_pages() as u64 * 4096;
    let avail = free + heap.size.saturating_sub(heap.used) + idle;
    let _ = writeln!(s, "MemTotal:       {:8} kB", kb(total));
    let _ = writeln!(s, "MemFree:        {:8} kB", kb(free));
    let _ = writeln!(s, "MemAvailable:   {:8} kB", kb(avail));
    let _ = writeln!(s, "Buffers:        {:8} kB", kb(cache));
    let _ = writeln!(s, "Cached:         {:8} kB", kb(ram_used as u64));
    let _ = writeln!(s, "SwapCached:     {:8} kB", 0);
    let _ = writeln!(s, "Active:         {:8} kB", kb(used));
    let _ = writeln!(s, "Inactive:       {:8} kB", 0);
    let _ = writeln!(s, "SwapTotal:      {:8} kB", 0);
    let _ = writeln!(s, "SwapFree:       {:8} kB", 0);
    let _ = writeln!(s, "Dirty:          {:8} kB", kb(dirty));
    let _ = writeln!(s, "Shmem:          {:8} kB", kb(ram_used as u64));
    // (45단계) 램디스크 파일 페이지 표(shm.rs)의 프레임: MAP_SHARED와, 복사 없이 나눠 붙인 MAP_PRIVATE(동적 라이브러리)
    let _ = writeln!(s, "Mapped:         {:8} kB", crate::shm::pages() as u64 * 4);
    let _ = writeln!(s, "Slab:           {:8} kB", kb(heap.used));
    let _ = writeln!(s, "SReclaimable:   {:8} kB", kb(idle));
    let _ = writeln!(s, "KernelStack:    {:8} kB", 0);
    let _ = writeln!(s, "PageTables:     {:8} kB", 0);
    let _ = writeln!(s, "CommitLimit:    {:8} kB", kb(total));
    let _ = writeln!(s, "VmallocTotal:   {:8} kB", kb(heap.size));
}

/// CPU마다 (쉰 틱, 사용자 틱, 커널 틱)
fn cpu_times() -> Vec<(u64, u64, u64)> {
    let n = crate::smp::online().max(1);
    let mut v = alloc::vec![(0u64, 0u64, 0u64); n];
    crate::scheduler::with_each(|t| {
        let ticks = t.cpu_ticks.load(Ordering::Relaxed);
        let cpu = t.cpu.load(Ordering::Relaxed).min(n - 1);
        if t.name.starts_with("idle") && !t.is_user() {
            v[cpu].0 += ticks;
        } else if t.is_user() {
            v[cpu].1 += ticks;
        } else {
            v[cpu].2 += ticks;
        }
    });
    // 쉰 태스크의 틱을 따로 세지 않는 CPU가 있어서, 지난 시간에서 일한 시간을 뺀 값을 써요.
    let now = crate::interrupts::TICKS.load(Ordering::Relaxed);
    for c in v.iter_mut() {
        c.0 = now.saturating_sub(c.1 + c.2).max(c.0.min(now));
    }
    v
}

fn idle_ticks_total() -> u64 {
    cpu_times().iter().map(|c| c.0).sum()
}

fn stat(s: &mut String) {
    let cpus = cpu_times();
    let (mut i, mut u, mut k) = (0, 0, 0);
    for c in &cpus {
        i += c.0;
        u += c.1;
        k += c.2;
    }
    let _ = writeln!(s, "cpu  {} 0 {} {} 0 0 0 0 0 0", u, k, i);
    for (n, c) in cpus.iter().enumerate() {
        let _ = writeln!(s, "cpu{} {} 0 {} {} 0 0 0 0 0 0", n, c.1, c.2, c.0);
    }
    let _ = writeln!(s, "intr {}", crate::interrupts::TICKS.load(Ordering::Relaxed));
    let _ = writeln!(s, "ctxt {}", crate::scheduler::switch_count());
    let _ = writeln!(s, "btime {}", boot_time().sec);
    let _ = writeln!(s, "processes {}", crate::scheduler::last_id());
    let _ = writeln!(s, "procs_running {}", crate::scheduler::runnable_count());
    let _ = writeln!(s, "procs_blocked 0");
}

fn cpuid(leaf: u32) -> (u32, u32, u32, u32) {
    let r = unsafe { core::arch::x86_64::__cpuid(leaf) };
    (r.eax, r.ebx, r.ecx, r.edx)
}

fn cpuinfo(s: &mut String) {
    let (_, b, c, d) = cpuid(0);
    let mut vendor = Vec::new();
    for r in [b, d, c] {
        vendor.extend_from_slice(&r.to_le_bytes());
    }
    let vendor = String::from_utf8_lossy(&vendor).into_owned();
    let mut brand = Vec::new();
    let (max_ext, ..) = cpuid(0x8000_0000);
    if max_ext >= 0x8000_0004 {
        for leaf in 0x8000_0002..=0x8000_0004u32 {
            let (a, b, c, d) = cpuid(leaf);
            for r in [a, b, c, d] {
                brand.extend_from_slice(&r.to_le_bytes());
            }
        }
    }
    let brand = String::from_utf8_lossy(&brand).trim_matches(char::from(0)).trim().to_string();
    let (sig, _, ecx, edx) = cpuid(1);
    let family = (sig >> 8) & 0xf;
    let model = ((sig >> 4) & 0xf) | (((sig >> 16) & 0xf) << 4);
    let mut flags = String::new();
    let names_edx = [(0, "fpu"), (4, "tsc"), (5, "msr"), (6, "pae"), (8, "cx8"), (9, "apic"), (15, "cmov"), (19, "clflush"), (23, "mmx"), (24, "fxsr"), (25, "sse"), (26, "sse2")];
    let names_ecx = [(0, "pni"), (9, "ssse3"), (19, "sse4_1"), (20, "sse4_2"), (23, "popcnt"), (25, "aes"), (28, "avx"), (30, "rdrand")];
    for (bit, name) in names_edx {
        if edx & (1 << bit) != 0 {
            flags.push_str(name);
            flags.push(' ');
        }
    }
    for (bit, name) in names_ecx {
        if ecx & (1 << bit) != 0 {
            flags.push_str(name);
            flags.push(' ');
        }
    }
    let n = crate::smp::online().max(1);
    for cpu in 0..n {
        let _ = writeln!(s, "processor\t: {}", cpu);
        let _ = writeln!(s, "vendor_id\t: {}", vendor);
        let _ = writeln!(s, "cpu family\t: {}", family);
        let _ = writeln!(s, "model\t\t: {}", model);
        let _ = writeln!(s, "model name\t: {}", if brand.is_empty() { "QEMU Virtual CPU" } else { &brand });
        let _ = writeln!(s, "stepping\t: {}", sig & 0xf);
        let _ = writeln!(s, "cpu MHz\t\t: {}.000", crate::clock::tsc_mhz());
        let _ = writeln!(s, "physical id\t: 0");
        let _ = writeln!(s, "siblings\t: {}", n);
        let _ = writeln!(s, "core id\t\t: {}", cpu);
        let _ = writeln!(s, "cpu cores\t: {}", n);
        let _ = writeln!(s, "apicid\t\t: {}", cpu);
        let _ = writeln!(s, "fpu\t\t: yes");
        let _ = writeln!(s, "flags\t\t: {}", flags.trim_end());
        let _ = writeln!(s, "bogomips\t: {}.00", crate::clock::tsc_mhz() * 2);
        let _ = writeln!(s, "address sizes\t: 40 bits physical, 48 bits virtual");
        s.push('\n');
    }
}

fn pid_stat(i: &PInfo, s: &mut String) {
    let start = i.start_ns / (1_000_000_000 / crate::pic::TIMER_HZ as u64);
    let tty = 0x0401; // tty1
    let _ = writeln!(
        s,
        "{} ({}) {} {} {} {} {} {} 4194304 0 0 0 0 {} 0 0 0 {} {} {} 0 {} {} {} 18446744073709551615 4194304 4194304 0 0 0 {} {} {} {} 0 0 0 17 {} 0 0 0 0 0",
        if i.threads > 0 && i.tid != i.tgid { i.tid } else { i.tgid },
        i.name,
        i.state,
        i.ppid,
        i.pgid,
        i.sid,
        tty,
        crate::scheduler::foreground(),
        i.ticks,
        20 + i.nice,
        i.nice,
        i.threads,
        start,
        i.vsize,
        i.pages,
        i.pending,
        i.sigmask,
        i.ignored,
        i.caught,
        i.cpu
    );
}

fn pid_status(i: &PInfo, s: &mut String) {
    let c = &i.cred;
    let state = match i.state {
        'R' => "R (running)",
        'T' => "T (stopped)",
        't' => "t (tracing stop)",
        'Z' => "Z (zombie)",
        _ => "S (sleeping)",
    };
    let _ = writeln!(s, "Name:\t{}", i.name);
    let _ = writeln!(s, "Umask:\t{:04o}", c.umask);
    let _ = writeln!(s, "State:\t{}", state);
    let _ = writeln!(s, "Tgid:\t{}", i.tgid);
    let _ = writeln!(s, "Pid:\t{}", i.tid);
    let _ = writeln!(s, "PPid:\t{}", i.ppid);
    let _ = writeln!(s, "TracerPid:\t{}", i.ext.tracer);
    let _ = writeln!(s, "Uid:\t{}\t{}\t{}\t{}", c.uid, c.euid, c.suid, c.euid);
    let _ = writeln!(s, "Gid:\t{}\t{}\t{}\t{}", c.gid, c.egid, c.sgid, c.egid);
    let _ = writeln!(s, "FDSize:\t{}", 256);
    let mut groups = String::new();
    for g in &c.groups {
        let _ = write!(groups, "{} ", g);
    }
    let _ = writeln!(s, "Groups:\t{}", groups);
    let _ = writeln!(s, "VmPeak:\t{:8} kB", i.vsize / 1024);
    let _ = writeln!(s, "VmSize:\t{:8} kB", i.vsize / 1024);
    let _ = writeln!(s, "VmRSS:\t{:8} kB", i.pages * 4);
    let _ = writeln!(s, "Threads:\t{}", i.threads);
    let _ = writeln!(s, "SigPnd:\t{:016x}", i.pending);
    let _ = writeln!(s, "ShdPnd:\t{:016x}", 0);
    let _ = writeln!(s, "SigBlk:\t{:016x}", i.sigmask);
    let _ = writeln!(s, "SigIgn:\t{:016x}", i.ignored);
    let _ = writeln!(s, "SigCgt:\t{:016x}", i.caught);
    // (48단계) 능력, no_new_privs, seccomp(0 없음, 1 strict, 2 filter)와 거르개 수
    let (eff, prm) = crate::seccomp::caps(c);
    let _ = writeln!(s, "CapInh:\t{:016x}\nCapPrm:\t{:016x}\nCapEff:\t{:016x}", 0, prm, eff);
    let _ = writeln!(s, "CapBnd:\t{:016x}\nCapAmb:\t{:016x}", crate::seccomp::CAP_ALL, 0);
    let _ = writeln!(s, "NoNewPrivs:\t{}\nSeccomp:\t{}\nSeccomp_filters:\t{}", i.ext.no_new_privs as u8, i.ext.seccomp, i.ext.seccomp_filters);
    let _ = writeln!(s, "Cpus_allowed_list:\t0-{}", crate::smp::online().max(1) - 1);
}
