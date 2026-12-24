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
//!
//! (53단계) 호스트가 vsock 1001번 포트로도 같은 줄을 받아 가요(hostctl.rs). 받아 가는 중에 VM 안의 프로그램이 기록을
//! 쏟아 내서 오래된 줄을 밀어내지 못하게 두 가지를 해요.
//!   - 받아 가는 쪽이 고리의 절반 넘게 밀리면, 방금 줄을 쓴 프로그램이 시스템 호출에서 돌아가기 전에 기다려요
//!     (한 번에 최대 2초, `throttle`). 커널 태스크는 기다리지 않아요.
//!   - 아직 받아 가지 않은 줄은 고리 크기를 넘어도 잠깐 더 들고 있어요(`overflow`까지).
//! 그래도 넘치면 받아 가는 쪽은 몇 번부터 몇 번까지 잃었는지("ev":"lost")를 받아요. 말없이 사라지는 줄은 없어요.

use crate::lock::IrqLock;
use crate::port::{inb, outb};
use crate::syscall::SysError;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

/// 고리 버퍼 크기(바이트)
pub const RING_BYTES: usize = 256 * 1024;
const COM2: u16 = 0x2f8;
/// 인자 하나, 인자 전체를 몇 바이트까지 적을까요(넘으면 자르고 "cut":true를 붙여요)
const ARG_MAX: usize = 512;
const ARGV_MAX: usize = 2048;

/// 한 줄과, 그 줄을 쓴 프로세스가 속한 호스트 명령의 번호(없으면 0)
struct Line {
    job: u64,
    text: String,
}

struct Ring {
    lines: VecDeque<Line>,
    bytes: usize,
    seq: u64,
    dropped: u64,
    /// (53단계) 지금까지 넣은 바이트 수(버린 것까지). 맨 앞 줄은 end - bytes에서 시작해요.
    end: u64,
    /// (53단계) 모든 줄을 따라 읽는(follow) 호스트마다: 어디까지 받아 갔나(end와 같은 셈)
    followers: [Option<u64>; FOLLOWERS_MAX],
}

/// (53단계) 따라 읽는 호스트는 이만큼까지(hostctl.rs의 기록 연결 수와 같아요)
pub const FOLLOWERS_MAX: usize = 4;
/// (53단계) 한 번에 이만큼만 기다려요(틱)
const THROTTLE_TICKS: u64 = 2 * crate::pic::TIMER_HZ as u64;
/// (53단계) 따라 읽는 호스트 수. 0이면(보통) throttle은 이 숫자 하나만 봐요.
static FOLLOWING: AtomicUsize = AtomicUsize::new(0);
/// (53단계) 새 줄이 생기면 깨울 연결(기록을 받아 가는 모든 연결) 수와, 기다리기 번호
static READERS: AtomicUsize = AtomicUsize::new(0);
static WAIT_ID: AtomicU64 = AtomicU64::new(0);

static RING: IrqLock<Ring> = IrqLock::new(Ring { lines: VecDeque::new(), bytes: 0, seq: 0, dropped: 0, end: 0, followers: [None; FOLLOWERS_MAX] });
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
    push_as(s, 0); // 아직 스케줄러가 없어요.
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
    let (job, _) = crate::scheduler::mark_audit_write();
    push_as(body, job);
    // (53단계) 기록을 받아 가는 연결이 있으면 깨워요(RING 락을 놓은 뒤).
    if READERS.load(Ordering::SeqCst) != 0 {
        crate::scheduler::wake_pipe_waiters(WAIT_ID.load(Ordering::Relaxed));
    }
}

fn push_as(body: String, job: u64) {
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
    r.end += line.len() as u64;
    r.lines.push_back(Line { job, text: line });
    trim(&mut r);
}

/// 고리 크기를 넘는 오래된 줄을 버려요. (53단계) 따라 읽는 호스트가 아직 안 받아 간 줄은 overflow까지 남겨요.
/// 많이 넘쳐 있던 것은 여러 번에 나눠 버려요(락을 쥔 채 오래 있지 않게).
fn trim(r: &mut Ring) {
    let unread = r.followers.iter().flatten().min().copied();
    for _ in 0..64 {
        if r.bytes <= RING_BYTES {
            return;
        }
        let first = r.end - r.bytes as u64;
        if unread.is_some_and(|at| at <= first) && r.bytes <= RING_BYTES + overflow() {
            return;
        }
        let Some(old) = r.lines.pop_front() else { return };
        r.bytes -= old.text.len();
        r.dropped += 1;
    }
}

/// (53단계) 받아 가지 않은 줄 때문에 고리가 더 커질 수 있는 양: 메모리의 1/32, 512 KiB ~ 8 MiB
fn overflow() -> usize {
    static BYTES: AtomicUsize = AtomicUsize::new(0);
    let known = BYTES.load(Ordering::Relaxed);
    if known != 0 {
        return known;
    }
    let bytes = (crate::memory::frame_stats().1 as usize / 32).clamp(512 * 1024, 8 * 1024 * 1024);
    BYTES.store(bytes, Ordering::Relaxed);
    bytes
}

// ---------------------------------------------------------------------------
// (53단계) 호스트가 받아 가기(hostctl.rs가 불러요)
// ---------------------------------------------------------------------------

/// 다음 줄이 받을 번호
pub fn next_seq() -> u64 {
    RING.lock().seq
}

/// 기록을 받아 가는 연결 하나. 살아 있는 동안 새 줄이 생기면 깨워 줘요(poll로 자는 태스크를).
pub struct Reader {
    /// 다음에 줄 줄의 번호
    pub cursor: u64,
    /// 이 호스트 명령의 줄만(0이면 모든 줄)
    job: u64,
    /// 모든 줄을 따라 읽는 연결이면 Ring.followers의 칸
    slot: Option<usize>,
}

impl Reader {
    pub fn new(from: u64, job: u64, follow: bool) -> Reader {
        if WAIT_ID.load(Ordering::Relaxed) == 0 {
            WAIT_ID.store(crate::pipe::new_wait_id(), Ordering::Relaxed);
        }
        READERS.fetch_add(1, Ordering::SeqCst);
        let mut slot = None;
        if follow && job == 0 {
            let mut r = RING.lock();
            // from번 줄이 어디서 시작하는지(이미 버렸으면 맨 앞, 아직 없으면 맨 끝)
            let first = r.seq - r.lines.len() as u64;
            let skip = from.saturating_sub(first).min(r.lines.len() as u64) as usize;
            let left: usize = r.lines.iter().skip(skip).map(|l| l.text.len()).sum();
            let at = r.end - left as u64;
            slot = r.followers.iter().position(|f| f.is_none());
            if let Some(i) = slot {
                r.followers[i] = Some(at);
                FOLLOWING.fetch_add(1, Ordering::SeqCst);
            }
        }
        Reader { cursor: from, job, slot }
    }

    /// cursor부터 end번 앞까지의 줄을 out 뒤에 붙여요(out이 want바이트쯤 찰 때까지). 그새 버려진 줄이 있으면
    /// 그 자리에 "lost" 줄을 넣어요. 돌려주는 값: 나아갔나요(베꼈거나, 다른 명령의 줄을 건너뛰었거나)?
    pub fn copy(&mut self, end: u64, want: usize, out: &mut Vec<u8>) -> bool {
        let before = self.cursor;
        let mut caught_up = false;
        {
            let mut r = RING.lock();
            let first = r.seq - r.lines.len() as u64;
            let mut at = self.slot.and_then(|i| r.followers[i]).unwrap_or(0);
            if self.cursor < first.min(end) {
                let to = first.min(end);
                let mut s = String::new();
                let _ = writeln!(s, "{{\"ev\":\"lost\",\"from\":{},\"to\":{}}}", self.cursor, to);
                out.extend_from_slice(s.as_bytes());
                self.cursor = to;
                at = r.end - r.bytes as u64;
            }
            // 락을 쥔 채로 오래 있지 않게 한 번에 1024줄까지만 봐요.
            let mut looked = 0;
            while self.cursor < end && looked < 1024 && out.len() < want {
                let Some(l) = r.lines.get((self.cursor - first) as usize) else { break };
                if self.job == 0 || l.job == self.job {
                    out.extend_from_slice(l.text.as_bytes());
                }
                at += l.text.len() as u64;
                self.cursor += 1;
                looked += 1;
            }
            if let Some(i) = self.slot {
                if self.cursor >= r.seq {
                    at = r.end;
                }
                let was = r.end - r.followers[i].unwrap_or(r.end);
                r.followers[i] = Some(at);
                caught_up = was > BEHIND && r.end - at <= BEHIND;
            }
            trim(&mut r);
        }
        if caught_up {
            crate::scheduler::wake_audit_waiters();
        }
        self.cursor != before
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        READERS.fetch_sub(1, Ordering::SeqCst);
        if let Some(i) = self.slot {
            RING.lock().followers[i] = None;
            FOLLOWING.fetch_sub(1, Ordering::SeqCst);
            crate::scheduler::wake_audit_waiters();
        }
    }
}

/// 이만큼 넘게 밀리면 쓰는 쪽이 기다려요(고리의 절반).
const BEHIND: u64 = RING_BYTES as u64 / 2;

/// 시스템 호출에서 돌아가기 직전에 불러요(큰 커널 잠금 말고는 아무 락도 쥐지 않은 자리). 방금 줄을 쓴 사용자
/// 프로그램은, 따라 읽는 호스트가 절반 넘게 밀려 있으면 따라잡을 때까지 자요. 한 번에 최대 2초예요.
pub fn throttle() {
    if FOLLOWING.load(Ordering::Relaxed) == 0 || !crate::scheduler::take_audit_write() {
        return;
    }
    let ticks = || crate::interrupts::TICKS.load(Ordering::Relaxed);
    let until = ticks() + THROTTLE_TICKS;
    loop {
        let seq = crate::scheduler::poll_seq();
        let behind = {
            let r = RING.lock();
            r.followers.iter().flatten().any(|at| r.end - at > BEHIND)
        };
        if !behind || ticks() >= until || !crate::scheduler::wait_for_audit(until, seq) {
            return;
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
    let (pid, ppid, uid, euid, name, pol, root, undo, job) = crate::scheduler::with_current(|t| {
        (t.tgid, t.parent, t.cred.uid, t.cred.euid, t.name.clone(), crate::policy::audit_tag(&t.cred.policy), t.cred.root.as_ref().map(|r| r.path.clone()), t.cred.undo.clone(), t.cred.job)
    });
    let mut s = String::with_capacity(160);
    s.push_str("\"t\":");
    time(&mut s);
    let _ = write!(s, ",\"pid\":{},\"ppid\":{},\"uid\":{}", pid, ppid, uid);
    if euid != uid {
        let _ = write!(s, ",\"euid\":{}", euid);
    }
    field(&mut s, "comm", &name);
    // (53단계) 호스트가 vsock으로 시킨 명령이면 그 번호
    if job != 0 {
        let _ = write!(s, ",\"job\":{}", job);
    }
    // (38단계) 정책 안 프로세스: 정책 이름과 세션 번호(같은 세션의 줄을 모아 볼 수 있어요)
    if let Some((pname, id)) = pol {
        field(&mut s, "policy", &pname);
        let _ = write!(s, ",\"sbx\":{}", id);
    }
    // (43단계) chroot 안 프로세스: 아래 경로들은 이 루트 안 기준이에요.
    if let Some(r) = root {
        field(&mut s, "root", &r);
    }
    // (50단계) 되돌리기 기록을 하는 프로세스: 명령 번호(`undo list`의 번호와 같아요)
    if let Some(cmd) = crate::undo::tag(&undo) {
        let _ = write!(s, ",\"cmd\":{}", cmd);
    }
    let _ = write!(s, ",\"ev\":\"{}\"", ev);
    s
}

/// (50단계) 되돌리기: op는 undo, redo, start, kill, forget, drop, lost, full, limit, refused. fields는 쉼표로 시작하는 JSON 조각
pub fn undo(op: &str, fields: &str, ret: i64) {
    if !READY.load(Ordering::Acquire) {
        return;
    }
    let mut s = head("undo");
    field(&mut s, "op", op);
    s.push_str(fields);
    let _ = write!(s, ",\"ret\":{}", ret);
    push(s);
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
    // (50단계) 네트워크로 보낸 것처럼 되돌릴 수 없는 일은 명령 기록에도 적어요.
    crate::undo::audited(p.ev, &p.fields);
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
    if child.is_none() && result.is_ok() {
        crate::undo::on_exec(argv);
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
        out.extend_from_slice(l.text.as_bytes());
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
