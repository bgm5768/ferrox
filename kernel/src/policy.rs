//! (38단계) 프로세스별 권한: 정책 파일 하나로 "읽을 곳, 쓸 곳, 실행할 프로그램, 접속할 곳"을 정하고 커널이 지켜요.
//!
//! 에이전트 작업(세션) 하나에 정책을 하나 붙여요. 붙인 프로세스와 그 자식·손자는 모두 그 정책 안에 있고,
//! 정책은 뗄 수 없어요. root여도, setuid 프로그램을 실행해도 그대로예요. 정책에 없는 것은 모두 막아요.
//!
//! 정책 글(한 줄에 규칙 하나, #부터는 설명):
//!
//!   name agent                       이름(기록과 /proc에 보여요)
//!   read  /usr /etc /home/agent      읽기(파일 열기, 디렉터리 목록)
//!   write /tmp /home/agent/work      쓰기(읽기 포함): 열어서 쓰기, 만들기, 지우기, 이름 바꾸기, 권한·주인·시각 바꾸기
//!   exec  /bin /usr/bin /lib         실행(읽기 포함): execve, 동적 로더, PROT_EXEC로 파일 올리기
//!   connect tcp 10.0.2.2:8080        접속(TCP connect, UDP 보내기, ICMP). 프로토콜을 빼면 TCP와 UDP
//!   connect tcp *.example.com:443    도메인: 믿는 DNS 서버(dns)의 답과 /etc/hosts로 주소를 알아내요
//!   connect udp 10.0.2.0/24:*        주소 범위(CIDR)와 포트 범위(10-20), 아무 곳(*)
//!   listen tcp 8080                  그 포트에 bind/listen(포트 0으로 묶는 것은 언제나 돼요)
//!   dns 10.0.2.3                     이 DNS 서버에 묻는 것을 허락하고, 그 답으로 도메인 규칙의 주소를 배워요
//!   require signed                   (51단계) 서명된 프로그램만 실행해요(signed.rs). VM 전체는 꺼져 있어도 이 세션은 지켜요
//!
//! 경로 규칙은 그 경로와 그 아래 전부예요(/usr는 /usr/bin/ls도). 커널은 심볼릭 링크와 ..을 모두 푼 진짜 경로로 봐요.
//! 그래서 /tmp/x -> /etc/shadow 같은 링크로 돌아갈 수 없어요.
//!
//! 정책을 붙이는 법: 정책 글을 /proc/self/policy에 써요(`sandbox` 명령이 해 줘요). 이미 정책이 있으면 그 안쪽에
//! 하나 더 쌓여서, 두 정책이 모두 허락하는 것만 돼요(더 좁아지기만 해요). 글이 틀리면 EINVAL이고, 까닭은
//! /proc/self/policy_error에 있어요.
//!
//! 언제나 되는 것: /dev/null·zero·full·tty·ptmx·pts 읽고 쓰기, /dev/urandom·random 읽기, /proc와 /sys 읽기
//! (다른 세션 프로세스의 /proc/<pid>와 /proc/audit는 빼고), 정책 붙이기 전에 열어 둔 파일 번호 쓰기.
//!
//! 정책 안에서 함께 막는 것
//!   - setuid·setgid 비트(실행해도 사용자가 바뀌지 않아요), 관리 일(mount, 시계·이름 바꾸기, reboot, TIOCSTI,
//!     네트워크 설정): root여도 EPERM
//!   - 세션 밖 프로세스에 시그널 보내기, /proc/<pid>/fd로 남의 열린 파일 가져가기
//!   - 쓰기 위해 만든 메모리를 실행하기(익명 PROT_EXEC, 나중에 PROT_EXEC로 바꾸기), 추상 이름 AF_UNIX 접속
//!   - 우리 OS 자체 시스템 호출(int 0x80)은 몇 가지(읽고 쓰기, 끝내기, 시간)만
//!   - 실행할 때 argv[0]의 이름이 실행 파일 이름과 달라야 하면 막아요(busybox처럼 이름으로 고르는 프로그램을
//!     `/bin/ls`를 허락받고 argv[0]="rm"으로 부르는 길)
//!
//! 막은 일은 커널 기록(/proc/audit)에 "ev":"deny"로 남고, 정책 안 프로세스의 모든 기록 줄에 "policy"와 "sbx"(세션 번호)가 붙어요.

use crate::lock::IrqLock;
use crate::net::wire::{self, Addr};
use crate::syscall::SysError;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::{AtomicU64, Ordering};

const MAX_LAYERS: usize = 8;
const MAX_RULES: usize = 128;
const MAX_TEXT: usize = 16 * 1024;
const MAX_LEARNED: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    Read,
    Write,
    Exec,
}

impl Access {
    fn name(self) -> &'static str {
        match self {
            Access::Read => "read",
            Access::Write => "write",
            Access::Exec => "exec",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Proto {
    Tcp,
    Udp,
    Icmp,
    /// 프로토콜을 쓰지 않은 규칙: TCP와 UDP
    Both,
}

impl Proto {
    fn covers(self, p: Proto) -> bool {
        self == p || (self == Proto::Both && matches!(p, Proto::Tcp | Proto::Udp))
    }
    pub fn name(self) -> &'static str {
        match self {
            Proto::Tcp => "tcp",
            Proto::Udp => "udp",
            Proto::Icmp => "icmp",
            Proto::Both => "tcp+udp",
        }
    }
}

#[derive(Clone, Debug)]
enum Host {
    Any,
    /// 주소와 앞 비트 수(IPv4는 매핑 주소라 96 + n)
    Net(Addr, u8),
    /// 소문자 이름. "*.x.com"이면 x.com 아래 이름 모두(x.com 자신은 빼고)
    Name(String),
}

#[derive(Clone, Debug)]
struct NetRule {
    proto: Proto,
    host: Host,
    lo: u16,
    hi: u16,
}

#[derive(Clone, Debug)]
struct Learned {
    addr: Addr,
    rule: usize,
    name: String,
}

/// 정책 하나(세션 하나)
pub struct Policy {
    /// 세션 번호(붙일 때마다 1씩)
    pub id: u64,
    pub name: String,
    read: Vec<String>,
    write: Vec<String>,
    exec: Vec<String>,
    connect: Vec<NetRule>,
    listen: Vec<(Proto, u16, u16)>,
    dns: Vec<(Addr, u16)>,
    /// (51단계) require signed
    signed: bool,
    learned: IrqLock<Vec<Learned>>,
    pub denied: AtomicU64,
    /// 붙인 프로세스와 사용자
    pub by_pid: u64,
    pub by_uid: u32,
}

/// 쌓인 정책들(바깥쪽이 먼저). 프로세스 자격(Cred)에 들어 있어서 fork·스레드·exec가 그대로 물려받아요.
pub struct Layers {
    pub list: Vec<Arc<Policy>>,
}

impl core::fmt::Debug for Layers {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        write!(f, "Layers({})", self.list.len())
    }
}

impl Layers {
    fn inner(&self) -> &Arc<Policy> {
        self.list.last().unwrap()
    }
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
/// 정책을 붙인 횟수, 막은 횟수(모든 세션)
pub static APPLIED: AtomicU64 = AtomicU64::new(0);
pub static DENIED: AtomicU64 = AtomicU64::new(0);

/// 붙이다 틀린 까닭(프로세스 번호별, 최근 16개). /proc/<pid>/policy_error
static ERRORS: IrqLock<Vec<(u64, String)>> = IrqLock::new(Vec::new());

// ---------------------------------------------------------------------------
// 지금 프로세스
// ---------------------------------------------------------------------------

/// 지금 프로세스의 정책(없으면 None). 스케줄러 락 없이 봐요(정책은 그 프로세스 자신만 바꿔요).
pub fn current() -> Option<Arc<Layers>> {
    crate::scheduler::current_policy()
}

pub fn active() -> bool {
    crate::scheduler::current_has_policy()
}

/// caller가 target을 건드려도 되나요(시그널, /proc/<pid>)? 정책 밖이면 언제나, 정책 안이면 같은 세션이나 그 안쪽만.
pub fn in_scope(caller: &Option<Arc<Layers>>, target: &Option<Arc<Layers>>) -> bool {
    let Some(c) = caller else { return true };
    let Some(t) = target else { return false };
    t.list.len() >= c.list.len() && c.list.iter().zip(t.list.iter()).all(|(a, b)| Arc::ptr_eq(a, b))
}

// ---------------------------------------------------------------------------
// 막기와 기록
// ---------------------------------------------------------------------------

fn deny(layers: &Layers, who: &Policy, op: &str, what: &str) -> SysError {
    who.denied.fetch_add(1, Ordering::Relaxed);
    DENIED.fetch_add(1, Ordering::Relaxed);
    let _ = layers;
    crate::audit::deny(op, what, &who.name, who.id);
    crate::serial_warn_limited!("[policy] 정책 {}(세션 {})이 막았어요: {} {}", who.name, who.id, op, what);
    SysError::Access
}

/// (51단계) 서명된 프로그램만 실행하라는 정책이 하나라도 쌓여 있나요?
pub fn requires_signed() -> bool {
    active() && requires_signed_in(&current())
}

/// (51단계) 어떤 태스크의 정책(cred.policy)이 그런가요?
pub fn requires_signed_in(layers: &Option<Arc<Layers>>) -> bool {
    layers.as_ref().is_some_and(|l| l.list.iter().any(|p| p.signed))
}

/// (51단계) 그 규칙이 막은 것을 정책의 "막은 횟수"에도 더해요. 기록 줄은 signed.rs가 남겨요.
pub fn count_unsigned() {
    if let Some(l) = current() {
        for p in l.list.iter().filter(|p| p.signed) {
            p.denied.fetch_add(1, Ordering::Relaxed);
        }
        DENIED.fetch_add(1, Ordering::Relaxed);
    }
}

/// 정책이 있으면 op를 막았다고 적고 EPERM(관리 일), 없으면 Ok.
pub fn deny_admin(op: &str) -> Result<(), SysError> {
    if let Some(l) = current() {
        deny(&l, l.inner(), "admin", op);
        return Err(SysError::Perm);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 경로
// ---------------------------------------------------------------------------

/// path가 rule 자신이거나 그 아래인가요?
fn under(path: &str, rule: &str) -> bool {
    rule == "/" || path == rule || (path.len() > rule.len() && path.starts_with(rule) && path.as_bytes()[rule.len()] == b'/')
}

/// 정책 검사에 쓸 진짜 경로와 그것이 있는지. 마지막 칸이 없으면(만들기) 부모의 진짜 경로 + 이름.
/// follow_last가 false면 마지막 칸은 링크라도 따라가지 않아요(지우기, 이름 바꾸기, lstat처럼).
pub fn target(path: &str, follow_last: bool) -> Result<(String, bool), SysError> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok((String::from("/"), true));
    }
    let (dir, name) = match trimmed.rfind('/') {
        Some(i) => (&trimmed[..i], &trimmed[i + 1..]),
        None => ("", trimmed),
    };
    if follow_last || name == "." || name == ".." {
        match crate::vfs::canonical(trimmed) {
            Ok(p) => return Ok((p, true)),
            Err(SysError::NotFound) if name != "." && name != ".." => {}
            Err(e) => return Err(e),
        }
    }
    let parent = crate::vfs::canonical(if dir.is_empty() { "/" } else { dir })?;
    let exists = !follow_last && crate::vfs::lookup_nofollow(trimmed).is_ok();
    Ok((if parent == "/" { alloc::format!("/{}", name) } else { alloc::format!("{}/{}", parent, name) }, exists))
}

/// 언제나 되는 곳(장치 몇 개, /proc와 /sys 읽기)
fn implicit(layers: &Arc<Layers>, path: &str, acc: Access) -> bool {
    const RW: &[&str] = &["/dev/null", "/dev/zero", "/dev/full", "/dev/tty", "/dev/ptmx", "/dev/pts"];
    if acc != Access::Exec && RW.iter().any(|r| under(path, r)) {
        return true;
    }
    // 자기 정책 파일에 쓰기(정책을 하나 더 쌓아 더 좁히는 것)는 언제나 돼요.
    // (50단계) 자기 되돌리기 부탁도요(무엇을 되돌려도 되는지는 undo.rs가 정책까지 봐요).
    if acc == Access::Write {
        let me = crate::scheduler::current_tgid();
        if path == alloc::format!("/proc/{}/policy", me) || path == alloc::format!("/proc/{}/undo", me) {
            return true;
        }
    }
    if acc != Access::Read {
        return false;
    }
    if path == "/dev/urandom" || path == "/dev/random" || path == "/dev" || under(path, "/sys") {
        return true;
    }
    if under(path, "/proc") {
        let rest = path.trim_start_matches("/proc").trim_start_matches('/');
        let first = rest.split('/').next().unwrap_or("");
        if first == "audit" {
            return false;
        }
        if let Ok(pid) = first.parse::<u64>() {
            let mut found = None;
            crate::scheduler::with_each(|t| {
                if found.is_none() && (t.tgid == pid || t.id == pid) {
                    found = Some(t.cred.policy.clone());
                }
            });
            let me = Some(layers.clone());
            return found.is_some_and(|p| in_scope(&me, &p));
        }
        return true;
    }
    false
}

fn allows(p: &Policy, path: &str, acc: Access) -> bool {
    let hit = |list: &Vec<String>| list.iter().any(|r| under(path, r));
    match acc {
        Access::Read => hit(&p.read) || hit(&p.write) || hit(&p.exec),
        Access::Write => hit(&p.write),
        Access::Exec => hit(&p.exec),
    }
}

/// 진짜 경로 canon에 acc를 해도 되나요? 쌓인 정책이 모두 허락해야 해요.
pub fn check_canon_in(layers: &Arc<Layers>, canon: &str, acc: Access) -> Result<(), SysError> {
    if implicit(layers, canon, acc) {
        return Ok(());
    }
    for p in layers.list.iter() {
        if !allows(p, canon, acc) {
            return Err(deny(layers, p, acc.name(), canon));
        }
    }
    Ok(())
}

pub fn check_canon(canon: &str, acc: Access) -> Result<(), SysError> {
    match current() {
        Some(l) => check_canon_in(&l, canon, acc),
        None => Ok(()),
    }
}

/// 경로(절대 경로)에 acc를 해도 되나요? 정책이 없으면 경로를 풀지도 않아요.
pub fn check_path(path: &str, follow_last: bool, acc: Access) -> Result<(), SysError> {
    check_path_canon(path, follow_last, acc).map(|_| ())
}

/// 정책이 있으면 경로를 풀어서 검사하고 그 진짜 경로를 돌려줘요(열린 파일에 적어 둬요). 없으면 None.
/// 읽기·실행할 것이 없으면 막았다고 적지 않고 ENOENT예요(PATH를 차례로 찾아보는 일이 많아요).
pub fn check_path_canon(path: &str, follow_last: bool, acc: Access) -> Result<Option<String>, SysError> {
    let Some(l) = current() else { return Ok(None) };
    let (canon, exists) = target(path, follow_last)?;
    if !exists && acc != Access::Write {
        return Err(SysError::NotFound);
    }
    check_canon_in(&l, &canon, acc)?;
    Ok(Some(canon))
}

/// 실행: path는 실행할 파일(절대 경로). 마지막 칸의 링크는 따라가지 않은 경로가 exec 규칙 안이어야 해요.
/// argv0이 Some이면 그 이름(앞의 -와 디렉터리는 빼고)이 파일 이름과 같아야 해요.
pub fn check_exec(path: &str, argv0: Option<&[u8]>) -> Result<(), SysError> {
    let Some(l) = current() else { return Ok(()) };
    let (canon, exists) = target(path, false)?;
    if !exists {
        return Err(SysError::NotFound);
    }
    check_canon_in(&l, &canon, Access::Exec)?;
    if let Some(a) = argv0 {
        let a = core::str::from_utf8(a).unwrap_or("");
        let a = a.rsplit('/').next().unwrap_or("").trim_start_matches('-');
        let file = canon.rsplit('/').next().unwrap_or("");
        let invoked = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        if a != file && a != invoked {
            let what = alloc::format!("{} as argv[0]={}", canon, a);
            return Err(deny(&l, l.inner(), "exec", &what));
        }
    }
    Ok(())
}

/// mmap(PROT_EXEC)로 파일을 올려요. path는 열 때 적어 둔 진짜 경로(없으면 None: 익명 메모리).
pub fn check_map_exec(path: Option<&str>) -> Result<(), SysError> {
    let Some(l) = current() else { return Ok(()) };
    match path {
        Some(p) if p.starts_with('/') => check_canon_in(&l, p, Access::Exec),
        Some(p) => Err(deny(&l, l.inner(), "mmap-exec", p)),
        None => Err(deny(&l, l.inner(), "mmap-exec", "(anonymous memory)")),
    }
}

/// mprotect로 실행을 새로 켜요: 이미 실행할 수 있던 곳이 아니면 막아요(쓴 내용을 코드로 바꾸는 길).
pub fn deny_new_exec(addr: u64) -> SysError {
    match current() {
        Some(l) => deny(&l, l.inner(), "mprotect-exec", &alloc::format!("{:#x}", addr)),
        None => SysError::Access,
    }
}

// ---------------------------------------------------------------------------
// 네트워크
// ---------------------------------------------------------------------------

fn addr_text(a: &Addr) -> String {
    alloc::format!("{}", wire::AddrFmt(*a))
}

fn prefix_match(a: &Addr, net: &Addr, bits: u8) -> bool {
    let full = (bits / 8) as usize;
    if a[..full] != net[..full] {
        return false;
    }
    let rem = bits % 8;
    if rem == 0 {
        return true;
    }
    let mask = 0xffu8 << (8 - rem);
    a[full] & mask == net[full] & mask
}

fn name_match(rule: &str, name: &str) -> bool {
    match rule.strip_prefix("*.") {
        Some(base) => name.len() > base.len() + 1 && name.ends_with(base) && name.as_bytes()[name.len() - base.len() - 1] == b'.',
        None => rule == name,
    }
}

fn connect_ok(p: &Policy, proto: Proto, ip: &Addr, port: u16) -> bool {
    let learned = p.learned.lock();
    for (i, r) in p.connect.iter().enumerate() {
        if !r.proto.covers(proto) {
            continue;
        }
        if proto != Proto::Icmp && (port < r.lo || port > r.hi) {
            continue;
        }
        let host_ok = match &r.host {
            Host::Any => true,
            Host::Net(n, bits) => prefix_match(ip, n, *bits),
            Host::Name(_) => learned.iter().any(|l| l.rule == i && l.addr == *ip),
        };
        if host_ok {
            return true;
        }
    }
    drop(learned);
    matches!(proto, Proto::Udp | Proto::Tcp) && p.dns.iter().any(|(a, pt)| a == ip && *pt == port)
}

/// 접속(TCP connect, UDP 보내기, ICMP 보내기)
pub fn check_connect(proto: Proto, ip: &Addr, port: u16) -> Result<(), SysError> {
    let Some(l) = current() else { return Ok(()) };
    for p in l.list.iter() {
        if !connect_ok(p, proto, ip, port) {
            let what = if proto == Proto::Icmp { addr_text(ip) } else { alloc::format!("{} {}:{}", proto.name(), addr_text(ip), port) };
            return Err(deny(&l, p, "connect", &what));
        }
    }
    Ok(())
}

/// 포트 묶기(bind)와 기다리기(listen). port 0은 "아무 포트"라서 * 규칙이 있어야 해요(listen일 때).
pub fn check_listen(proto: Proto, port: u16) -> Result<(), SysError> {
    let Some(l) = current() else { return Ok(()) };
    for p in l.list.iter() {
        let ok = p.listen.iter().any(|&(pr, lo, hi)| pr.covers(proto) && if port == 0 { lo == 1 && hi == 65535 } else { port >= lo && port <= hi });
        if !ok {
            return Err(deny(&l, p, "listen", &alloc::format!("{} port {}", proto.name(), if port == 0 { String::from("(any)") } else { port.to_string() })));
        }
    }
    Ok(())
}

/// 추상 이름 AF_UNIX 소켓에 접속(세션 밖 서비스에 닿는 길이라 막아요)
pub fn check_abstract(name: &[u8]) -> Result<(), SysError> {
    let Some(l) = current() else { return Ok(()) };
    Err(deny(&l, l.inner(), "connect", &alloc::format!("unix:@{}", String::from_utf8_lossy(name))))
}

/// (53단계) vsock은 VM 밖(호스트)으로 가는 길이라 정책 안에서는 connect, listen, 포트를 정한 bind를 모두 막아요.
pub fn check_vsock(what: &str, cid: u32, port: u32) -> Result<(), SysError> {
    let Some(l) = current() else { return Ok(()) };
    Err(deny(&l, l.inner(), "vsock", &alloc::format!("{} {}", what, crate::vsock::addr_text(cid, port))))
}

/// 우리 OS 자체 시스템 호출(int 0x80) 가운데 정책 안에서도 되는 것
pub fn native_allowed(number: u64) -> Result<(), SysError> {
    use crate::syscall::nr;
    let Some(l) = current() else { return Ok(()) };
    match number {
        nr::EXIT | nr::WRITE | nr::READ | nr::CLOSE | nr::GETPID | nr::SLEEP | nr::UPTIME | nr::SYSINFO | nr::GETCWD
        | nr::WAIT | nr::WAITPID | nr::DUP | nr::DUP2 | nr::PIPE | nr::FD_KIND | nr::SBRK => Ok(()),
        _ => Err(deny(&l, l.inner(), "native", &alloc::format!("syscall {}", number))),
    }
}

// ---------------------------------------------------------------------------
// DNS 답에서 주소 배우기
// ---------------------------------------------------------------------------

/// 이 정책 안 프로세스가 UDP로 받은 것을 봐요. 믿는 DNS 서버(dns 규칙)가 보낸 답이고 물은 이름이
/// 도메인 규칙에 맞으면, 답의 A·AAAA 주소를 그 규칙의 주소로 배워요.
pub fn snoop_dns(from: &Addr, port: u16, data: &[u8]) {
    let Some(l) = current() else { return };
    for p in l.list.iter() {
        if !p.dns.iter().any(|(a, pt)| a == from && *pt == port) {
            continue;
        }
        if !p.connect.iter().any(|r| matches!(r.host, Host::Name(_))) {
            continue;
        }
        let Some((qname, addrs)) = parse_dns(data) else { continue };
        learn(p, &qname, &addrs);
    }
}

fn learn(p: &Policy, name: &str, addrs: &[Addr]) {
    let mut learned = p.learned.lock();
    for (i, r) in p.connect.iter().enumerate() {
        let Host::Name(rule) = &r.host else { continue };
        if !name_match(rule, name) {
            continue;
        }
        for a in addrs {
            if learned.iter().any(|l| l.rule == i && l.addr == *a) {
                continue;
            }
            if learned.len() >= MAX_LEARNED {
                learned.remove(0);
            }
            learned.push(Learned { addr: *a, rule: i, name: String::from(name) });
        }
    }
}

/// DNS 답 → (물은 이름, A·AAAA 주소들). 질문은 하나만 받아요.
fn parse_dns(b: &[u8]) -> Option<(String, Vec<Addr>)> {
    if b.len() < 12 || b[2] & 0x80 == 0 {
        return None; // 답이 아니에요
    }
    let qd = u16::from_be_bytes([b[4], b[5]]);
    let an = u16::from_be_bytes([b[6], b[7]]);
    if qd != 1 {
        return None;
    }
    let mut at = 12;
    let mut name = String::new();
    loop {
        let len = *b.get(at)? as usize;
        at += 1;
        if len == 0 {
            break;
        }
        if len > 63 {
            return None; // 질문 이름은 줄이지 않아요
        }
        let label = b.get(at..at + len)?;
        if !name.is_empty() {
            name.push('.');
        }
        for &c in label {
            name.push((c as char).to_ascii_lowercase());
        }
        at += len;
    }
    at += 4; // QTYPE, QCLASS
    let mut out = Vec::new();
    for _ in 0..an.min(64) {
        // 이름: 줄임 표시(0xc0)면 2바이트, 아니면 라벨들
        loop {
            let len = *b.get(at)?;
            if len & 0xc0 == 0xc0 {
                at += 2;
                break;
            }
            at += 1 + len as usize;
            if len == 0 {
                break;
            }
        }
        let head = b.get(at..at + 10)?;
        let ty = u16::from_be_bytes([head[0], head[1]]);
        let rdlen = u16::from_be_bytes([head[8], head[9]]) as usize;
        at += 10;
        let rd = b.get(at..at + rdlen)?;
        match (ty, rdlen) {
            (1, 4) => out.push(wire::mapped([rd[0], rd[1], rd[2], rd[3]])),
            (28, 16) => out.push(rd.try_into().ok()?),
            _ => {}
        }
        at += rdlen;
    }
    Some((name, out))
}

/// /etc/hosts에 적힌 이름 가운데 도메인 규칙에 맞는 것의 주소를 배워요(붙일 때 한 번).
fn learn_hosts(p: &Policy) {
    if !p.connect.iter().any(|r| matches!(r.host, Host::Name(_))) {
        return;
    }
    let Ok(text) = crate::vfs::read_all("/etc/hosts") else { return };
    let text = String::from_utf8_lossy(&text);
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        let mut words = line.split_whitespace();
        let Some(ip) = words.next().and_then(parse_addr) else { continue };
        for n in words {
            learn(p, &n.to_ascii_lowercase(), &[ip]);
        }
    }
}

// ---------------------------------------------------------------------------
// 정책 글 읽기
// ---------------------------------------------------------------------------

fn parse_v4(s: &str) -> Option<[u8; 4]> {
    let mut v = [0u8; 4];
    let mut n = 0;
    for part in s.split('.') {
        if n == 4 || part.is_empty() || part.len() > 3 {
            return None;
        }
        v[n] = part.parse().ok()?;
        n += 1;
    }
    (n == 4).then_some(v)
}

fn parse_addr(s: &str) -> Option<Addr> {
    if let Some(v4) = parse_v4(s) {
        return Some(wire::mapped(v4));
    }
    if s.contains(':') {
        return wire::parse_ip6(s);
    }
    None
}

fn parse_ports(s: &str) -> Result<(u16, u16), String> {
    if s == "*" {
        return Ok((1, 65535));
    }
    let one = |t: &str| -> Result<u16, String> {
        match t.parse::<u16>() {
            Ok(p) if p > 0 => Ok(p),
            _ => Err(alloc::format!("bad port '{}'", t)),
        }
    };
    match s.split_once('-') {
        Some((a, b)) => {
            let (a, b) = (one(a)?, one(b)?);
            if a > b {
                return Err(alloc::format!("bad port range '{}'", s));
            }
            Ok((a, b))
        }
        None => one(s).map(|p| (p, p)),
    }
}

fn parse_proto(w: &str) -> Option<Proto> {
    match w {
        "tcp" => Some(Proto::Tcp),
        "udp" => Some(Proto::Udp),
        "icmp" => Some(Proto::Icmp),
        _ => None,
    }
}

/// "주소:포트" 나누기. IPv6은 [::1]:80처럼 괄호로. 포트가 없으면 None.
fn split_host_port(s: &str) -> Result<(&str, Option<&str>), String> {
    if s.starts_with('[') {
        let end = s.find(']').ok_or_else(|| alloc::format!("missing ] in '{}'", s))?;
        // [v6]/len:port 도 돼요: ] 뒤의 /숫자까지가 주소예요.
        let after = &s[end + 1..];
        let host_end = end + 1 + after.find(':').unwrap_or(after.len());
        let host = &s[..host_end];
        return match &s[host_end..] {
            "" => Ok((host, None)),
            p => Ok((host, Some(&p[1..]))),
        };
    }
    match s.rsplit_once(':') {
        Some((h, p)) => Ok((h, Some(p))),
        None => Ok((s, None)),
    }
}

fn parse_host(h: &str) -> Result<Host, String> {
    if h == "*" {
        return Ok(Host::Any);
    }
    let (body, bits) = match h.split_once('/') {
        Some((b, n)) => (b, Some(n.parse::<u8>().map_err(|_| alloc::format!("bad prefix length in '{}'", h))?)),
        None => (h, None),
    };
    let body = body.trim_start_matches('[').trim_end_matches(']');
    if let Some(v4) = parse_v4(body) {
        let n = bits.unwrap_or(32);
        if n > 32 {
            return Err(alloc::format!("bad prefix length in '{}'", h));
        }
        return Ok(Host::Net(wire::mapped(v4), 96 + n));
    }
    if body.contains(':') {
        let a = wire::parse_ip6(body).ok_or_else(|| alloc::format!("bad IPv6 address '{}'", body))?;
        let n = bits.unwrap_or(128);
        if n > 128 {
            return Err(alloc::format!("bad prefix length in '{}'", h));
        }
        return Ok(Host::Net(a, n));
    }
    if bits.is_some() {
        return Err(alloc::format!("a name cannot have a prefix length: '{}'", h));
    }
    let name = body.trim_end_matches('.').to_ascii_lowercase();
    let check = name.strip_prefix("*.").unwrap_or(&name);
    if check.is_empty() || check.len() > 253 || !check.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'.') || check.contains('*') {
        return Err(alloc::format!("bad host name '{}'", h));
    }
    Ok(Host::Name(name))
}

/// 경로 규칙을 정리해요: 절대 경로, 겹 /와 끝 / 지우기, ..은 안 돼요. 있는 데까지는 링크를 풀어요.
/// exec 규칙의 마지막 칸이 파일을 가리키는 링크면(/bin/sh -> busybox) 링크 이름을 그대로 둬요.
/// 실행 검사는 실행한 이름(마지막 링크를 따라가지 않은 경로)으로 하니까요.
fn norm_exec_path(w: &str) -> Result<String, String> {
    let full = norm_path(w)?;
    let trimmed = w.trim_end_matches('/');
    if let Some(i) = trimmed.rfind('/') {
        if let Ok(id) = crate::vfs::lookup_nofollow(trimmed) {
            if crate::vfs::is_link(id) && crate::vfs::lookup(trimmed).and_then(crate::vfs::is_dir).map_or(true, |d| !d) {
                let parent = norm_path(if i == 0 { "/" } else { &trimmed[..i] })?;
                let name = &trimmed[i + 1..];
                return Ok(if parent == "/" { alloc::format!("/{}", name) } else { alloc::format!("{}/{}", parent, name) });
            }
        }
    }
    Ok(full)
}

fn norm_path(w: &str) -> Result<String, String> {
    if w == "*" {
        return Ok(String::from("/"));
    }
    if !w.starts_with('/') {
        return Err(alloc::format!("path must start with /: '{}'", w));
    }
    let mut parts: Vec<&str> = Vec::new();
    for c in w.split('/') {
        match c {
            "" | "." => {}
            ".." => return Err(alloc::format!("'..' is not allowed in a path: '{}'", w)),
            c => parts.push(c),
        }
    }
    // 있는 데까지 진짜 경로로 바꾸고 나머지는 그대로 붙여요(아직 없는 디렉터리 규칙도 맞게요).
    let mut keep = parts.len();
    loop {
        let mut head = String::new();
        for p in &parts[..keep] {
            head.push('/');
            head.push_str(p);
        }
        if head.is_empty() {
            head.push('/');
        }
        if let Ok(real) = crate::vfs::canonical(&head) {
            let mut out = real;
            for p in &parts[keep..] {
                if !out.ends_with('/') {
                    out.push('/');
                }
                out.push_str(p);
            }
            return Ok(out);
        }
        if keep == 0 {
            return Ok(head);
        }
        keep -= 1;
    }
}

fn parse(text: &str, id: u64) -> Result<Policy, String> {
    if text.len() > MAX_TEXT {
        return Err(alloc::format!("policy is longer than {} bytes", MAX_TEXT));
    }
    let mut p = Policy {
        id,
        name: String::from("unnamed"),
        read: Vec::new(),
        write: Vec::new(),
        exec: Vec::new(),
        connect: Vec::new(),
        listen: Vec::new(),
        dns: Vec::new(),
        signed: false,
        learned: IrqLock::new(Vec::new()),
        denied: AtomicU64::new(0),
        by_pid: 0,
        by_uid: 0,
    };
    let mut count = 0;
    for (n, raw) in text.lines().enumerate() {
        let line = match raw.find('#') {
            Some(i) => &raw[..i],
            None => raw,
        };
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some((&key, args)) = words.split_first() else { continue };
        let err = |m: String| alloc::format!("line {}: {}", n + 1, m);
        count += args.len().max(1);
        if count > MAX_RULES {
            return Err(err(alloc::format!("more than {} rules", MAX_RULES)));
        }
        match key {
            "name" => {
                let [name] = args else { return Err(err(String::from("name takes one word"))) };
                if name.len() > 32 || !name.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)) {
                    return Err(err(alloc::format!("bad name '{}' (letters, digits, - _ . up to 32)", name)));
                }
                p.name = String::from(*name);
            }
            "read" | "write" | "exec" => {
                if args.is_empty() {
                    return Err(err(alloc::format!("{} needs at least one path", key)));
                }
                for a in args {
                    let path = if key == "exec" { norm_exec_path(a) } else { norm_path(a) }.map_err(err)?;
                    match key {
                        "read" => p.read.push(path),
                        "write" => p.write.push(path),
                        _ => p.exec.push(path),
                    }
                }
            }
            "connect" => {
                let (proto, rest) = match args.first().and_then(|w| parse_proto(w)) {
                    Some(pr) => (pr, &args[1..]),
                    None => (Proto::Both, args),
                };
                if rest.is_empty() {
                    return Err(err(String::from("connect needs an address, like 10.0.2.2:80 or *.example.com:443")));
                }
                for a in rest {
                    let (h, port) = if proto == Proto::Icmp { (*a, None) } else { split_host_port(a).map_err(err)? };
                    let host = parse_host(h).map_err(err)?;
                    let (lo, hi) = match port {
                        Some(pt) => parse_ports(pt).map_err(err)?,
                        None => (1, 65535),
                    };
                    p.connect.push(NetRule { proto, host, lo, hi });
                }
            }
            "listen" => {
                let (proto, rest) = match args.first().and_then(|w| parse_proto(w)) {
                    Some(Proto::Icmp) => return Err(err(String::from("listen takes tcp or udp"))),
                    Some(pr) => (pr, &args[1..]),
                    None => (Proto::Both, args),
                };
                if rest.is_empty() {
                    return Err(err(String::from("listen needs a port, like 8080, 8000-8100 or *")));
                }
                for a in rest {
                    let (lo, hi) = parse_ports(a).map_err(err)?;
                    p.listen.push((proto, lo, hi));
                }
            }
            "dns" => {
                if args.is_empty() {
                    return Err(err(String::from("dns needs a server address, like 10.0.2.3")));
                }
                for a in args {
                    let (h, port) = split_host_port(a).map_err(err)?;
                    let h = h.trim_start_matches('[').trim_end_matches(']');
                    let ip = parse_addr(h).ok_or_else(|| err(alloc::format!("dns needs an IP address, not '{}'", h)))?;
                    let port = match port {
                        Some(pt) => parse_ports(pt).map_err(err)?.0,
                        None => 53,
                    };
                    p.dns.push((ip, port));
                }
            }
            "require" => match args {
                ["signed"] => p.signed = true,
                _ => return Err(err(String::from("require takes one word: signed"))),
            },
            other => {
                return Err(err(alloc::format!(
                    "unknown rule '{}' (use name, read, write, exec, connect, listen, dns, require)",
                    other
                )))
            }
        }
    }
    Ok(p)
}

fn set_error(pid: u64, msg: Option<String>) {
    let mut e = ERRORS.lock();
    e.retain(|(p, _)| *p != pid);
    if let Some(m) = msg {
        if e.len() >= 16 {
            e.remove(0);
        }
        e.push((pid, m));
    }
}

/// /proc/<pid>/policy_error
pub fn error_text(pid: u64) -> String {
    let e = ERRORS.lock();
    match e.iter().find(|(p, _)| *p == pid) {
        Some((_, m)) => alloc::format!("{}\n", m),
        None => String::new(),
    }
}

/// /proc/self/policy에 쓴 글로 지금 프로세스에 정책을 하나 더 쌓아요.
pub fn apply(bytes: &[u8]) -> Result<usize, SysError> {
    let pid = crate::scheduler::current_tgid();
    let fail = |msg: String| -> SysError {
        crate::audit::policy_applied(None, &msg);
        set_error(pid, Some(msg));
        SysError::Invalid
    };
    // (43단계) chroot 안에서는 정책을 붙이지 않아요. 정책 규칙은 진짜 경로인데 이 프로세스의 경로는 루트 안 기준이라
    // 뜻이 어긋나요. 정책을 붙인 뒤에는 chroot도 막혀요(linuxfs::sys_chroot).
    if crate::vfs::cred().root.is_some() {
        set_error(pid, Some(String::from("a process inside chroot cannot take a policy (apply it before chroot)")));
        return Err(SysError::Perm);
    }
    if crate::scheduler::current_is_multithreaded() {
        set_error(pid, Some(String::from("a process with several threads cannot take a policy (apply it before starting threads)")));
        return Err(SysError::Busy);
    }
    let text = core::str::from_utf8(bytes).map_err(|_| fail(String::from("the policy is not UTF-8 text")))?;
    let old = current();
    if old.as_ref().is_some_and(|l| l.list.len() >= MAX_LAYERS) {
        return Err(fail(alloc::format!("at most {} policies can be stacked", MAX_LAYERS)));
    }
    let mut p = parse(text, 0).map_err(fail)?;
    // (53단계) 번호는 한 번에 받아요: 디스크에서 읽는 사이 다른 태스크도 정책을 붙이면 같은 번호가 둘 생길 수 있었어요.
    p.id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    p.by_pid = pid;
    p.by_uid = crate::vfs::cred().uid;
    learn_hosts(&p);
    let p = Arc::new(p);
    let mut list = old.as_ref().map(|l| l.list.clone()).unwrap_or_default();
    list.push(p.clone());
    let layers = Arc::new(Layers { list });
    crate::scheduler::with_current(|t| t.cred.policy = Some(layers.clone()));
    APPLIED.fetch_add(1, Ordering::Relaxed);
    set_error(pid, None);
    crate::audit::policy_applied(Some(&layers), "");
    crate::serial_println_limited!("[policy] #{}에 정책 {}(세션 {})을 붙였어요(겹 {})", pid, p.name, p.id, layers.list.len());
    Ok(bytes.len())
}

/// /proc/<pid>/policy: 정책 글(규칙을 정리한 모양)과 숫자
pub fn text_of(layers: &Option<Arc<Layers>>) -> String {
    let mut s = String::new();
    let Some(l) = layers else {
        s.push_str("none\n");
        return s;
    };
    let _ = writeln!(s, "layers {}", l.list.len());
    for (k, p) in l.list.iter().enumerate() {
        let _ = writeln!(s, "# layer {}: session {}, set by pid {} uid {}, denied {}", k + 1, p.id, p.by_pid, p.by_uid, p.denied.load(Ordering::Relaxed));
        let _ = writeln!(s, "name {}", p.name);
        for (key, list) in [("read", &p.read), ("write", &p.write), ("exec", &p.exec)] {
            if !list.is_empty() {
                let _ = writeln!(s, "{} {}", key, list.join(" "));
            }
        }
        let learned = p.learned.lock();
        for (i, r) in p.connect.iter().enumerate() {
            let host = match &r.host {
                Host::Any => String::from("*"),
                Host::Net(a, bits) => {
                    if wire::is_v4(a) {
                        let v = wire::v4_of(a).unwrap();
                        if *bits == 128 { alloc::format!("{}", wire::IpFmt(v)) } else { alloc::format!("{}/{}", wire::IpFmt(v), bits - 96) }
                    } else if *bits == 128 {
                        alloc::format!("[{}]", addr_text(a))
                    } else {
                        alloc::format!("[{}]/{}", addr_text(a), bits)
                    }
                }
                Host::Name(n) => n.clone(),
            };
            let ports = if r.proto == Proto::Icmp {
                String::new()
            } else if r.lo == 1 && r.hi == 65535 {
                String::from(":*")
            } else if r.lo == r.hi {
                alloc::format!(":{}", r.lo)
            } else {
                alloc::format!(":{}-{}", r.lo, r.hi)
            };
            let proto = if r.proto == Proto::Both { "" } else { r.proto.name() };
            let _ = write!(s, "connect {}{}{}{}", proto, if proto.is_empty() { "" } else { " " }, host, ports);
            let seen: Vec<String> = learned.iter().filter(|x| x.rule == i).map(|x| alloc::format!("{}={}", x.name, addr_text(&x.addr))).collect();
            if !seen.is_empty() {
                let _ = write!(s, "   # learned {}", seen.join(" "));
            }
            s.push('\n');
        }
        drop(learned);
        for (pr, lo, hi) in p.listen.iter() {
            let proto = if *pr == Proto::Both { String::new() } else { alloc::format!("{} ", pr.name()) };
            if *lo == 1 && *hi == 65535 {
                let _ = writeln!(s, "listen {}*", proto);
            } else if lo == hi {
                let _ = writeln!(s, "listen {}{}", proto, lo);
            } else {
                let _ = writeln!(s, "listen {}{}-{}", proto, lo, hi);
            }
        }
        for (a, pt) in p.dns.iter() {
            let _ = writeln!(s, "dns {}:{}", addr_text(a), pt);
        }
        if p.signed {
            s.push_str("require signed\n");
        }
    }
    s
}

/// /proc/policy_status: 모든 세션을 합친 숫자
pub fn status_text() -> String {
    alloc::format!("applied\t{}\ndenied\t{}\n", APPLIED.load(Ordering::Relaxed), DENIED.load(Ordering::Relaxed))
}

/// 감사 기록 줄에 붙일 것: 가장 안쪽 정책의 이름과 세션 번호
pub fn audit_tag(layers: &Option<Arc<Layers>>) -> Option<(String, u64)> {
    layers.as_ref().map(|l| {
        let p = l.inner();
        (p.name.clone(), p.id)
    })
}

/// 실행할 때 setuid/setgid 비트를 볼까요? 정책 안에서는 보지 않아요(nosuid).
pub fn suid_allowed() -> bool {
    !active()
}
