//! (30단계) 커널이 남기는 기록(감사 기록, audit log).
//!
//! 에이전트가 VM 안에서 무엇을 했는지 사람이 나중에 확인할 수 있게, 커널이 직접 한 줄씩 적어요.
//!   - 프로그램 실행(execve): 경로와 인자
//!   - 파일 바꾸기: 쓰려고 열기, 만들기·지우기·이름 바꾸기·링크·권한·주인·크기 바꾸기
//!   - 네트워크: connect, bind, listen, accept, 처음 보는 상대에게 보내는 UDP(sendto)
//!   - (33단계) 메모리가 모자라 커널이 끝낸 프로세스("oom"), 자원 한도 바꾸기("rlimit")
//!
//! 한 줄은 JSON 하나예요. 예:
//!   {"seq":12,"t":1765878000.123456,"pid":57,"ppid":56,"uid":0,"comm":"sh","ev":"exec","path":"/bin/ls","argv":["ls","-l"],"ret":0}
//!
//! 어디로 가나요?
//!   - 커널 안 고리 버퍼(256 KiB): /proc/audit 로 읽어요(root만). 넘치면 오래된 줄부터 버리고 그 수를 세요.
//!   - 두 번째 시리얼 포트(COM2, 0x2f8)가 있으면 같은 줄을 바로 내보내요. 호스트가 `-serial file:audit.jsonl`
//!     처럼 붙이면 VM 바깥 파일에 쌓여요. 한 글자씩 기다렸다 보내서 버리는 줄이 없어요.
//!
//! 끌 수 없어요: 끄는 시스템 호출도, 설정 파일도, 명령줄 옵션도 없어요. root여도 /proc/audit는 읽기만 돼요.
//! 기록은 커널이 시스템 호출을 마친 자리에서 남기니, 사용자 프로그램이 건너뛸 길이 없어요.
//! 내보낼 곳(COM2)은 VM을 켜는 호스트가 정해요.

use crate::lock::IrqLock;
use crate::port::{inb, outb};
use crate::syscall::SysError;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// 고리 버퍼 크기(바이트)
pub const RING_BYTES: usize = 256 * 1024;
const COM2: u16 = 0x2f8;
/// 인자 하나, 인자 전체를 몇 바이트까지 적을까요(넘으면 자르고 "cut":true를 붙여요)
const ARG_MAX: usize = 512;
const ARGV_MAX: usize = 2048;

struct Ring {
    lines: VecDeque<String>,
    bytes: usize,
    seq: u64,
    dropped: u64,
}

static RING: IrqLock<Ring> = IrqLock::new(Ring { lines: VecDeque::new(), bytes: 0, seq: 0, dropped: 0 });
static READY: AtomicBool = AtomicBool::new(false);
static COM2_OK: AtomicBool = AtomicBool::new(false);
static COM2_BYTES: AtomicU64 = AtomicU64::new(0);

/// 두 번째 시리얼 포트가 있나 보고(스크래치 레지스터에 쓴 값이 다시 읽히나요?), 있으면 COM1처럼 맞춰요.
fn probe_com2() -> bool {
    unsafe {
        outb(COM2 + 7, 0x5a);
        if inb(COM2 + 7) != 0x5a {
            return false;
        }
        outb(COM2 + 7, 0xa5);
        if inb(COM2 + 7) != 0xa5 {
            return false;
        }
        outb(COM2 + 1, 0x00);
        outb(COM2 + 3, 0x80);
        outb(COM2 + 0, 0x03);
        outb(COM2 + 1, 0x00);
        outb(COM2 + 3, 0x03);
        outb(COM2 + 2, 0xc7);
        outb(COM2 + 4, 0x03);
    }
    true
}

/// 보내기 FIFO(16바이트)가 비었을 때(상태 5번 비트) 16바이트를 한꺼번에 넣어요.
/// 글자마다 상태를 읽으면 포트 읽기가 두 배라서, VM에서는 그만큼 느려요.
fn com2_write(s: &str) {
    for chunk in s.as_bytes().chunks(16) {
        unsafe {
            while inb(COM2 + 5) & 0x20 == 0 {
                core::hint::spin_loop();
            }
            for &b in chunk {
                outb(COM2, b);
            }
        }
    }
    COM2_BYTES.fetch_add(s.len() as u64, Ordering::Relaxed);
}

/// 힙이 생긴 뒤 한 번 불러요. 첫 줄은 "boot"예요.
pub fn init() {
    let com2 = probe_com2();
    COM2_OK.store(com2, Ordering::Relaxed);
    READY.store(true, Ordering::Release);
    let mut s = String::new();
    let _ = write!(s, "\"t\":");
    time(&mut s);
    let _ = write!(s, ",\"ev\":\"boot\",\"release\":\"{}\",\"com2\":{}", crate::procfs::RELEASE, com2);
    push(s);
    crate::serial_println!(
        "[audit] 커널 기록을 켰어요: /proc/audit{}",
        if com2 { ", 두 번째 시리얼(COM2)로도 내보내요" } else { " (COM2 없음)" }
    );
}

fn time(s: &mut String) {
    let ns = crate::clock::now_ns();
    let _ = write!(s, "{}.{:06}", ns / 1_000_000_000, (ns / 1000) % 1_000_000);
}

/// 몸통(`"t":...` 부터)에 번호를 붙여 버퍼와 COM2에 넣어요.
fn push(body: String) {
    let mut r = RING.lock();
    let mut line = String::with_capacity(body.len() + 24);
    let _ = write!(line, "{{\"seq\":{},", r.seq);
    line.push_str(&body);
    line.push_str("}\n");
    r.seq += 1;
    // 줄 순서가 seq 순서와 같도록, 버퍼 락을 쥔 채로 내보내요.
    if COM2_OK.load(Ordering::Relaxed) {
        com2_write(&line);
    }
    r.bytes += line.len();
    r.lines.push_back(line);
    while r.bytes > RING_BYTES {
        match r.lines.pop_front() {
            Some(old) => {
                r.bytes -= old.len();
                r.dropped += 1;
            }
            None => break,
        }
    }
}

/// JSON 문자열 안에 넣을 수 있게 바꿔요("와 \, 제어 문자).
pub fn esc(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
}

/// `"key":"값"`
pub fn field(out: &mut String, key: &str, value: &str) {
    let _ = write!(out, ",\"{}\":\"", key);
    esc(out, value);
    out.push('"');
}

/// 지금 프로세스 정보로 몸통을 시작해요.
fn head(ev: &str) -> String {
    let (pid, ppid, uid, euid, name, pol) = crate::scheduler::with_current(|t| {
        (t.tgid, t.parent, t.cred.uid, t.cred.euid, t.name.clone(), crate::policy::audit_tag(&t.cred.policy))
    });
    let mut s = String::with_capacity(160);
    s.push_str("\"t\":");
    time(&mut s);
    let _ = write!(s, ",\"pid\":{},\"ppid\":{},\"uid\":{}", pid, ppid, uid);
    if euid != uid {
        let _ = write!(s, ",\"euid\":{}", euid);
    }
    field(&mut s, "comm", &name);
    // (38단계) 정책 안 프로세스: 정책 이름과 세션 번호(같은 세션의 줄을 모아 볼 수 있어요)
    if let Some((pname, id)) = pol {
        field(&mut s, "policy", &pname);
        let _ = write!(s, ",\"sbx\":{}", id);
    }
    let _ = write!(s, ",\"ev\":\"{}\"", ev);
    s
}

/// 이 결과를 적을까요? 성공과 "허락 안 됨"만 적어요(없는 파일 찾기 같은 실패는 너무 많아요).
/// 논블로킹 connect의 EINPROGRESS도 접속 시도라 적어요.
fn worth(result: &Result<u64, SysError>) -> bool {
    matches!(result, Ok(_) | Err(SysError::Access) | Err(SysError::Perm) | Err(SysError::InProgress))
}

fn ret_of(result: &Result<u64, SysError>) -> i64 {
    match result {
        Ok(v) => *v as i64,
        Err(e) => -(*e as i64),
    }
}

/// 시스템 호출 전에 모은 것(경로는 호출 뒤에 바뀌거나 사라질 수 있어서 먼저 풀어요)
pub struct Pending {
    pub ev: &'static str,
    /// `,"path":"..."` 처럼 쉼표로 시작하는 JSON 조각
    pub fields: String,
    pub post: Post,
}

/// 호출이 끝난 뒤에야 알 수 있는 것
pub enum Post {
    Nothing,
    /// listen: 커널이 고른 포트
    Listen(u64),
    /// accept: 새 번호(결과)의 상대 주소
    Accept,
}

/// 시스템 호출을 마친 뒤 불러요.
pub fn finish(p: Pending, result: &Result<u64, SysError>) {
    if !READY.load(Ordering::Acquire) || !worth(result) {
        return;
    }
    let mut s = head(p.ev);
    s.push_str(&p.fields);
    match p.post {
        Post::Nothing => {}
        Post::Listen(fd) => {
            if let Some(port) = crate::socket::audit_local_port(fd) {
                let _ = write!(s, ",\"port\":{}", port);
            }
        }
        Post::Accept => {
            let Ok(new_fd) = result else { return };
            match crate::socket::audit_peer(*new_fd) {
                Some(peer) => field(&mut s, "addr", &peer),
                None => return, // AF_UNIX accept는 적지 않아요(같은 VM 안의 이야기).
            }
        }
    }
    let _ = write!(s, ",\"ret\":{}", ret_of(result));
    push(s);
}

/// 프로그램 실행. path는 절대 경로, argv는 사용자가 넘긴 그대로.
/// child가 Some이면 새 프로세스를 만들어 실행한 것(spawn)이고, 그 pid를 "child"로 적어요.
pub fn exec(path: &str, argv: &[Vec<u8>], child: Option<u64>, result: &Result<u64, SysError>) {
    if !READY.load(Ordering::Acquire) || !worth(result) {
        return;
    }
    let mut s = head(if child.is_some() { "spawn" } else { "exec" });
    if let Some(pid) = child {
        let _ = write!(s, ",\"child\":{}", pid);
    }
    field(&mut s, "path", path);
    s.push_str(",\"argv\":[");
    let mut total = 0;
    let mut cut = false;
    for (i, a) in argv.iter().enumerate() {
        if total >= ARGV_MAX {
            cut = true;
            break;
        }
        let take = a.len().min(ARG_MAX).min(ARGV_MAX - total);
        if take < a.len() {
            cut = true;
        }
        total += take;
        if i > 0 {
            s.push(',');
        }
        s.push('"');
        esc(&mut s, &String::from_utf8_lossy(&a[..take]));
        s.push('"');
    }
    s.push(']');
    if cut {
        s.push_str(",\"cut\":true");
    }
    let _ = write!(s, ",\"ret\":{}", ret_of(result));
    push(s);
}

/// (33단계) 메모리가 모자라서 커널이 프로세스를 끝냈어요. pid·comm은 그때 프레임을 달라던 프로세스, victim은 끝낸 프로세스.
pub fn oom(victim: u64, name: &str, uid: u32, rss_kb: u64) {
    if !READY.load(Ordering::Acquire) {
        return;
    }
    let mut s = head("oom");
    let _ = write!(s, ",\"victim\":{},\"victim_uid\":{}", victim, uid);
    field(&mut s, "victim_comm", name);
    let _ = write!(s, ",\"rss_kb\":{},\"sig\":9", rss_kb);
    push(s);
}

/// (33단계) 자원 한도를 바꿨어요(setrlimit, prlimit64). 실패한 "허락 안 됨"도 적어요.
pub fn rlimit(target: u64, resource: u64, cur: u64, max: u64, result: &Result<u64, SysError>) {
    if !READY.load(Ordering::Acquire) || !worth(result) {
        return;
    }
    let mut s = head("rlimit");
    let lim = |v: u64| if v == u64::MAX { alloc::string::String::from("-1") } else { alloc::format!("{}", v) };
    let _ = write!(s, ",\"target\":{},\"resource\":{},\"cur\":{},\"max\":{},\"ret\":{}", target, resource, lim(cur), lim(max), ret_of(result));
    push(s);
}

/// (48단계) seccomp가 한 일. action: strict, native, kill_process, kill_thread, trap, log, errno, trace.
/// 끝내는 일은 늘 적고, 나머지는 프로그램이 1초에 수만 번 일으킬 수도 있어서 1초에 몇 줄까지만 적어요
/// (안 그러면 옛 기록이 고리 버퍼에서 밀려나요). 건너뛴 수는 다음 줄의 "skipped"예요.
pub fn seccomp(action: &str, nr: u64, ip: u64, sig: u64) {
    static SECOND: AtomicU64 = AtomicU64::new(0);
    static COUNT: AtomicU64 = AtomicU64::new(0);
    static SKIPPED: AtomicU64 = AtomicU64::new(0);
    const PER_SECOND: u64 = 20;
    if !READY.load(Ordering::Acquire) {
        return;
    }
    if !matches!(action, "strict" | "native" | "kill_process" | "kill_thread") {
        let now = crate::clock::uptime_ns() / 1_000_000_000;
        if SECOND.swap(now, Ordering::Relaxed) != now {
            COUNT.store(0, Ordering::Relaxed);
        }
        if COUNT.fetch_add(1, Ordering::Relaxed) >= PER_SECOND {
            SKIPPED.fetch_add(1, Ordering::Relaxed);
            return;
        }
    }
    let mut s = head("seccomp");
    field(&mut s, "action", action);
    let _ = write!(s, ",\"syscall\":{},\"ip\":\"{:#x}\"", nr as i64, ip);
    if sig != 0 {
        let _ = write!(s, ",\"sig\":{}", sig);
    }
    let skipped = SKIPPED.swap(0, Ordering::Relaxed);
    if skipped != 0 {
        let _ = write!(s, ",\"skipped\":{}", skipped);
    }
    push(s);
}

/// (38단계) 정책이 막은 일. op: read, write, exec, connect, listen, admin, native, signal, mmap-exec ...
pub fn deny(op: &str, what: &str, policy: &str, id: u64) {
    if !READY.load(Ordering::Acquire) {
        return;
    }
    let mut s = head("deny");
    field(&mut s, "op", op);
    field(&mut s, "what", what);
    // head가 이미 가장 안쪽 정책을 적었어요. 막은 것이 바깥쪽 정책이면 그 이름도 적어요.
    if !s.contains(&alloc::format!("\"sbx\":{}", id)) {
        field(&mut s, "by", policy);
        let _ = write!(s, ",\"by_sbx\":{}", id);
    }
    let _ = write!(s, ",\"ret\":-13");
    push(s);
}

/// (51단계) 다른 모듈이 만든 줄 하나. fields는 field()로 만든 `,"key":"값"` 조각들(없으면 빈 글).
pub fn event(ev: &str, fields: &str, ret: i64) {
    if !READY.load(Ordering::Acquire) {
        return;
    }
    let mut s = head(ev);
    s.push_str(fields);
    let _ = write!(s, ",\"ret\":{}", ret);
    push(s);
}

/// (38단계) 정책을 붙였어요(layers가 Some) 또는 정책 글이 틀렸어요(error).
pub fn policy_applied(layers: Option<&alloc::sync::Arc<crate::policy::Layers>>, error: &str) {
    if !READY.load(Ordering::Acquire) {
        return;
    }
    let mut s = head("policy");
    match layers {
        Some(l) => {
            let p = l.list.last().unwrap();
            field(&mut s, "name", &p.name);
            let _ = write!(s, ",\"session\":{},\"layers\":{},\"ret\":0", p.id, l.list.len());
        }
        None => {
            field(&mut s, "error", error);
            let _ = write!(s, ",\"ret\":-22");
        }
    }
    push(s);
}

/// /proc/audit: 버퍼에 남은 줄 전체(오래된 것부터)
pub fn read_all() -> Vec<u8> {
    let r = RING.lock();
    let mut out = Vec::with_capacity(r.bytes);
    for l in r.lines.iter() {
        out.extend_from_slice(l.as_bytes());
    }
    out
}

/// /proc/audit_status
pub fn status_text() -> String {
    let r = RING.lock();
    let mut s = String::new();
    let _ = writeln!(s, "lines\t{}", r.seq);
    let _ = writeln!(s, "kept\t{}", r.lines.len());
    let _ = writeln!(s, "dropped\t{}", r.dropped);
    let _ = writeln!(s, "bytes\t{}", r.bytes);
    let _ = writeln!(s, "ring_bytes\t{}", RING_BYTES);
    let _ = writeln!(s, "com2\t{}", if COM2_OK.load(Ordering::Relaxed) { "yes" } else { "no" });
    let _ = writeln!(s, "com2_bytes\t{}", COM2_BYTES.load(Ordering::Relaxed));
    s
}
