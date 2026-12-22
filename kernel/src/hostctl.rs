//! (53단계) 호스트가 vsock으로 보낸 명령을 커널이 직접 받아 실행하고, 커널 기록을 내보내요.
//!
//! 이 일을 하는 사용자 프로그램(에이전트 데몬)은 없어요. 모두 커널 태스크라서 VM 안의 누구도, root여도 이것을
//! 끝내거나 바꿔치기하거나 들여다볼 수 없어요. 포트 1000~1009는 사용자 프로그램이 묶을 수 없고, 커널은 호스트(CID 2)가
//! 장치를 거쳐 보낸 연결만 받아요(vsock.rs).
//!
//!   1000번 = 명령: 연결 하나에 명령 하나. 호스트가 EXEC를 보내면 커널이 프로그램을 띄우고, 표준 입출력을 이어 주고,
//!                  끝나면 종료 코드를 보내요.
//!   1001번 = 기록: 호스트가 24바이트로 물으면 /proc/audit와 같은 JSON 줄을 보내요. 따라 읽기(follow)도 돼요.
//!
//! 명령마다 번호(job)가 있어요. 그 번호는 프로세스의 자격(vfs::Cred)에 들어 있어서 fork·exec·setuid·sudo가 그대로
//! 물려받고, 바꾸는 시스템 호출이 없어요. 시간이 다 되거나 호스트가 가 버리면 그 번호의 프로세스를 하나도 남김없이
//! 끝내요(setsid로 숨어도, 두 번 fork해도). 커널 기록에도 `"job":N`이 붙어요.
//!
//! 명령을 띄우는 순서(`start_command`): 이 커널 태스크가 먼저 스스로 그 명령의 신분이 돼요(번호 → 정책 → 사용자).
//! 그다음 실행 파일을 찾고 올리니, 실행 비트·정책의 exec 규칙·setuid 같은 검사가 보통 execve와 똑같이 그 신분으로
//! 돌아요. 새 프로세스는 자격·열린 파일·세션이 다 정해진 뒤에야 실행 대기열에 서요(process::spawn_with).
//! 하나라도 잘못되면(없는 사용자, 틀린 정책) 아무것도 실행하지 않고 ERROR를 보내요.
//!
//! 프레임 = 8바이트 머리 { 종류 u8, 0 u8, 0 u16, 길이 u32 LE } + 몸통. 모양이 틀린 프레임이 오면 ERROR를 보내고 끊어요.

use crate::interrupts::{without_interrupts, TICKS};
use crate::pipe::{Pipe, Progress};
use crate::syscall::SysError;
use crate::task::{new_files, Handle, OpenFile};
use crate::vfs::{self, Cred};
use crate::vsock::{self, Conn, Io, KListener};
use crate::{audit, clock, fs, linuxfs, pic, policy, process, scheduler, smp};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

// 게스트 → 호스트
const HELLO: u8 = 0x01;
const STARTED: u8 = 0x02;
const STDOUT: u8 = 0x03;
const STDERR: u8 = 0x04;
const EXIT: u8 = 0x05;
const ERROR: u8 = 0x06;
// 호스트 → 게스트
const EXEC: u8 = 0x10;
const STDIN: u8 = 0x11;
const STDIN_EOF: u8 = 0x12;
const SIGNAL: u8 = 0x13;

const HEAD: usize = 8;
const MAX_FRAME: usize = 64 * 1024;
const MAX_EXEC: usize = 256 * 1024;

/// EXEC의 FLAGS: 표준 입력을 보낼 거예요(없으면 /dev/null) / 끝난 뒤 남은 프로세스도 끝내요
const F_STDIN: u32 = 1;
const F_KILL_LEFT: u32 = 2;

/// 한꺼번에 돌리는 명령 수, 기록을 받아 가는 연결 수
const MAX_CONTROL: usize = 32;
const MAX_AUDIT: usize = audit::FOLLOWERS_MAX;
static CONTROLS: AtomicUsize = AtomicUsize::new(0);
static AUDITS: AtomicUsize = AtomicUsize::new(0);
static NEXT_JOB: AtomicU64 = AtomicU64::new(1);

/// 끝난 연결을 닫기 전에 호스트가 마저 읽기를 기다리는 시간, 끝낸 프로세스들이 사라지기를 기다리는 시간(틱)
const LINGER: u64 = 2 * pic::TIMER_HZ as u64;
const KILL_WAIT: u64 = 10 * pic::TIMER_HZ as u64;

/// 기본 PATH(/etc/environment의 모든 폴더가 들어 있어요). VM 안에서 고칠 수 있는 파일에서 읽지 않아요.
const DEFAULT_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/disk/bin";

/// 부팅 마지막에(서비스와 로그인보다 먼저) 불러요. vsock 장치가 없으면 아무 일도 안 해요.
pub fn start() {
    let Some(control) = vsock::kernel_listen(vsock::PORT_CONTROL, MAX_CONTROL * 2) else { return };
    let Some(records) = vsock::kernel_listen(vsock::PORT_AUDIT, MAX_AUDIT * 2) else { return };
    let a = scheduler::spawn_kernel("hostctl-accept", accept_control, Box::into_raw(Box::new(control)) as usize);
    let b = scheduler::spawn_kernel("hostctl-accept", accept_audit, Box::into_raw(Box::new(records)) as usize);
    if a.is_none() || b.is_none() {
        crate::serial_println!("[hostctl] 커널 태스크를 못 띄웠어요. 호스트 명령을 받지 못해요");
    } else {
        crate::serial_println!("[hostctl] vsock {}번에서 호스트의 명령을, {}번에서 기록 요청을 받아요", vsock::PORT_CONTROL, vsock::PORT_AUDIT);
    }
}

fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

/// 이 커널 태스크는 큰 커널 잠금 없이 돌고(파이프·vsock·스케줄러는 자기 락이 있어요), 깨어나면 줄 맨 앞에 서요.
fn settle() {
    scheduler::with_current(|t| t.urgent = true);
    without_interrupts(smp::bkl_release_all);
}

// ---------------------------------------------------------------------------
// 연결 받기
// ---------------------------------------------------------------------------

fn accept_control(arg: usize) {
    accept_loop(arg, &CONTROLS, MAX_CONTROL, control_task, |conn| {
        let mut out = hello();
        out.extend(error_frame("busy", 16, "too many commands are running at once (at most 32)"));
        let _ = conn.try_send(&out);
    })
}

fn accept_audit(arg: usize) {
    accept_loop(arg, &AUDITS, MAX_AUDIT, audit_task, |conn| {
        let _ = conn.try_send(&audit_error("busy", "too many audit readers (at most 4)"));
    })
}

/// 연결마다 커널 태스크를 하나씩 띄워요. max개가 넘으면 busy로 그 까닭만 알려 주고 끊어요.
fn accept_loop(arg: usize, count: &'static AtomicUsize, max: usize, task: fn(usize), busy: fn(&Conn)) {
    let listener: Arc<KListener> = *unsafe { Box::from_raw(arg as *mut Arc<KListener>) };
    settle();
    loop {
        let conn = listener.accept();
        // 늘리는 것은 이 태스크뿐이라, 보고 나서 늘려도 max를 넘지 않아요.
        if count.load(Ordering::SeqCst) < max {
            count.fetch_add(1, Ordering::SeqCst);
            let boxed = Box::into_raw(Box::new(conn.clone())) as usize;
            if scheduler::spawn_kernel("hostctl", task, boxed).is_some() {
                continue;
            }
            // 커널 스택이나 메모리가 모자라요.
            drop(unsafe { Box::from_raw(boxed as *mut Arc<Conn>) });
            count.fetch_sub(1, Ordering::SeqCst);
        }
        // 이 태스크는 기다리지 않아요(여기서 기다리면 다음 연결을 못 받아요). 짧아서 한 번에 들어가요.
        busy(&conn);
        conn.shutdown_send();
        conn.close();
    }
}

/// 다 보낼 때까지 기다려요. 호스트가 가 버리면 false.
fn send_all(conn: &Conn, data: &[u8]) -> bool {
    let mut at = 0;
    while at < data.len() {
        let seq = scheduler::poll_seq();
        match conn.try_send(&data[at..]) {
            Io::Done(n) if n > 0 => at += n,
            Io::Closed => return false,
            _ if conn.hung_up() => return false,
            _ => scheduler::wait_for_poll(u64::MAX, seq),
        }
    }
    true
}

/// 할 말을 다 했어요: 보내기를 닫고, 호스트가 읽고 끊을 때까지(최대 2초) 기다렸다가 닫아요.
/// 그사이 호스트가 보내던 것(남은 표준 입력 등)은 읽어서 버려요.
fn finish_conn(conn: &Conn) {
    conn.shutdown_send();
    let until = ticks() + LINGER;
    let mut trash = alloc::vec![0u8; 4096];
    loop {
        let seq = scheduler::poll_seq();
        if conn.hung_up() || ticks() >= until {
            break;
        }
        match conn.try_recv(&mut trash) {
            Io::Done(0) | Io::Closed => break,
            Io::Done(_) => continue,
            Io::WouldBlock => scheduler::wait_for_poll(until, seq),
        }
    }
    conn.close();
}

// ---------------------------------------------------------------------------
// 프레임
// ---------------------------------------------------------------------------

fn put_head(out: &mut [u8], kind: u8, len: usize) {
    out[..HEAD].copy_from_slice(&[kind, 0, 0, 0, 0, 0, 0, 0]);
    out[4..HEAD].copy_from_slice(&(len as u32).to_le_bytes());
}

fn frame(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut f = alloc::vec![0u8; HEAD];
    put_head(&mut f, kind, body.len());
    f.extend_from_slice(body);
    f
}

fn hello() -> Vec<u8> {
    let mut s = String::from("{\"ferrox\":\"control\",\"proto\":1");
    audit::field(&mut s, "release", crate::procfs::RELEASE);
    s.push('}');
    frame(HELLO, s.as_bytes())
}

fn error_frame(error: &str, errno: i64, message: &str) -> Vec<u8> {
    let mut s = String::from("{\"error\":\"");
    s.push_str(error);
    let _ = write!(s, "\",\"errno\":{}", errno);
    audit::field(&mut s, "message", message);
    s.push('}');
    frame(ERROR, s.as_bytes())
}

/// 명령을 실행하지 않은(또는 연결을 끊는) 까닭
struct Failure {
    error: &'static str,
    errno: i64,
    message: String,
}

fn fail<T>(error: &'static str, errno: i64, message: impl Into<String>) -> Result<T, Failure> {
    Err(Failure { error, errno, message: message.into() })
}

fn bad<T>(message: impl Into<String>) -> Result<T, Failure> {
    fail("bad-request", 22, message)
}

/// 커널 오류를 규약의 낱말로
fn fail_sys<T>(e: SysError, what: &str) -> Result<T, Failure> {
    let (error, text) = match e {
        SysError::NotFound => ("not-found", "no such file or directory"),
        SysError::NotDir => ("not-found", "not a directory"),
        SysError::Access => ("denied", "permission denied"),
        SysError::Perm => ("denied", "operation not permitted"),
        SysError::BadExec => ("exec", "not a program this system can run"),
        SysError::TooBig => ("exec", "arguments and environment are too long"),
        SysError::NoMemory => ("exec", "out of memory or tasks"),
        _ => ("exec", "cannot run"),
    };
    fail(error, e as i64, alloc::format!("{}: {}", what, text))
}

/// 호스트에게서 받은 바이트에서 프레임을 하나씩 꺼내요. 몸통이 다 온 프레임만 줘요.
/// 받은 만큼만 자리를 잡으니, 머리에 큰 길이를 적어 보낸다고 메모리를 쓰지는 않아요.
struct Inbox {
    buf: Vec<u8>,
    at: usize,
    chunk: Vec<u8>,
}

impl Inbox {
    fn new() -> Inbox {
        Inbox { buf: Vec::new(), at: 0, chunk: alloc::vec![0u8; 16 * 1024] }
    }

    /// 다 온 프레임이 있으면 (종류, 몸통이 시작하는 자리, 끝나는 자리)
    fn next(&self) -> Result<Option<(u8, usize, usize)>, Failure> {
        let b = &self.buf[self.at..];
        if b.len() < HEAD {
            return Ok(None);
        }
        let len = u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
        let ok = match b[0] {
            EXEC => len <= MAX_EXEC,
            STDIN => len <= MAX_FRAME,
            STDIN_EOF => len == 0,
            SIGNAL => len == 4,
            other => return bad(alloc::format!("unknown frame type {:#04x}", other)),
        };
        if b[1..4] != [0; 3] {
            return bad("reserved bytes of a frame header must be zero");
        }
        if !ok {
            return bad(alloc::format!("frame type {:#04x} cannot be {} bytes long", b[0], len));
        }
        let from = self.at + HEAD;
        Ok((b.len() >= HEAD + len).then_some((b[0], from, from + len)))
    }

    /// to 앞까지 다 썼어요.
    fn consume(&mut self, to: usize) {
        self.at = to;
        if self.at == self.buf.len() {
            self.at = 0;
            if self.buf.capacity() > 2 * MAX_FRAME {
                self.buf = Vec::new(); // EXEC가 컸으면 그 자리를 돌려줘요.
            } else {
                self.buf.clear();
            }
        } else if self.at >= MAX_FRAME {
            self.buf.drain(..self.at);
            self.at = 0;
        }
    }

    fn fill(&mut self, conn: &Conn) -> Io {
        let r = conn.try_recv(&mut self.chunk);
        if let Io::Done(n) = r {
            self.buf.extend_from_slice(&self.chunk[..n]);
        }
        r
    }
}

// ---------------------------------------------------------------------------
// EXEC 읽기
// ---------------------------------------------------------------------------

enum PolicyFrom {
    /// VM 안의 /etc/ferrox/policy/<이름>.policy
    Name(String),
    /// 호스트가 보낸 글
    Text(Vec<u8>),
}

#[derive(Default)]
struct Request {
    argv: Vec<Vec<u8>>,
    env: Vec<Vec<u8>>,
    cwd: Option<String>,
    user: Option<String>,
    policies: Vec<PolicyFrom>,
    timeout_ms: Option<u64>,
    flags: Option<u32>,
}

/// EXEC 몸통: { 꼬리표 u16, 0 u16, 길이 u32, 바이트 }가 이어져요. 모르는 것이 하나라도 있으면 거절해요
/// (모르고 지나친 것이 "이 정책으로 막아 줘"였을 수도 있으니까요).
fn parse_exec(mut b: &[u8]) -> Result<Request, Failure> {
    let mut r = Request::default();
    while !b.is_empty() {
        if b.len() < 8 {
            return bad("EXEC ends in the middle of an item");
        }
        let tag = u16::from_le_bytes([b[0], b[1]]);
        let zero = u16::from_le_bytes([b[2], b[3]]);
        let len = u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
        if zero != 0 {
            return bad("reserved bytes of an EXEC item must be zero");
        }
        let Some(v) = b[8..].get(..len) else { return bad("EXEC item is longer than the frame") };
        b = &b[8 + len..];
        let once = |seen: bool| if seen { bad(alloc::format!("EXEC item {} is given twice", tag)) } else { Ok(()) };
        match tag {
            1 | 2 if v.contains(&0) => return bad("arguments and environment cannot contain a NUL byte"),
            1 => r.argv.push(Vec::from(v)),
            2 => {
                if !matches!(v.iter().position(|&c| c == b'='), Some(i) if i > 0) {
                    return bad("environment items look like NAME=value");
                }
                r.env.push(Vec::from(v));
            }
            3 => {
                once(r.cwd.is_some())?;
                r.cwd = Some(text(v, "working directory", 4095)?);
            }
            4 => {
                once(r.user.is_some())?;
                r.user = Some(text(v, "user", 64)?);
            }
            5 => {
                let name = text(v, "policy name", 64)?;
                if name.contains('/') {
                    return fail("policy", 22, "a policy name cannot contain '/'");
                }
                r.policies.push(PolicyFrom::Name(name));
            }
            6 => r.policies.push(PolicyFrom::Text(Vec::from(v))),
            7 => {
                once(r.timeout_ms.is_some())?;
                let Ok(v) = v.try_into() else { return bad("the timeout is a u64") };
                r.timeout_ms = Some(u64::from_le_bytes(v));
            }
            8 => {
                once(r.flags.is_some())?;
                let Ok(v) = v.try_into() else { return bad("the flags are a u32") };
                let f = u32::from_le_bytes(v);
                if f & !(F_STDIN | F_KILL_LEFT) != 0 {
                    return bad(alloc::format!("unknown flags {:#x}", f));
                }
                r.flags = Some(f);
            }
            _ => return bad(alloc::format!("unknown EXEC item {}", tag)),
        }
    }
    if r.argv.is_empty() {
        return bad("EXEC has no arguments");
    }
    Ok(r)
}

fn text(v: &[u8], what: &str, max: usize) -> Result<String, Failure> {
    match core::str::from_utf8(v) {
        Ok(s) if !s.is_empty() && s.len() <= max && !s.contains('\0') => Ok(String::from(s)),
        _ => bad(alloc::format!("bad {} (UTF-8, 1 to {} bytes, no NUL)", what, max)),
    }
}

// ---------------------------------------------------------------------------
// 명령 띄우기
// ---------------------------------------------------------------------------

struct Account {
    uid: u32,
    gid: u32,
    groups: Vec<u32>,
    name: String,
    home: String,
    shell: String,
}

/// 설정 파일을 읽어요: 보통 파일만, max바이트까지만(누가 /etc/passwd를 거대한 파일이나 파이프로 바꿔 놓아도
/// 커널이 메모리를 다 쓰거나 멈추지 않게).
fn read_small(path: &str, max: usize) -> Result<Vec<u8>, SysError> {
    let id = vfs::lookup(path)?;
    let m = vfs::meta(id)?;
    if m.mode & vfs::S_IFMT != vfs::S_IFREG {
        return Err(SysError::Invalid);
    }
    if m.size > max as u64 {
        return Err(SysError::FileTooBig);
    }
    let mut data = alloc::vec![0u8; m.size as usize];
    let n = vfs::read(id, 0, &mut data)?;
    data.truncate(n);
    Ok(data)
}

fn account(uid: u32, gid: u32, name: &str, home: &str, shell: &str) -> Account {
    let path = |p: &str, other: &str| String::from(if p.starts_with('/') { p } else { other });
    Account { uid, gid, groups: Vec::new(), name: String::from(name), home: path(home, "/"), shell: path(shell, "/bin/sh") }
}

/// 이름이나 숫자 uid → 사용자. 보조 그룹은 /etc/group에 이름이 적힌 그룹 모두(login, sandbox -u와 같아요).
fn find_user(who: &str) -> Option<Account> {
    let passwd = read_small("/etc/passwd", 1 << 20).unwrap_or_default();
    let passwd = String::from_utf8_lossy(&passwd);
    // 이름:비밀번호:uid:gid:설명:집:셸
    let find = |want: &dyn Fn(&str, u32) -> bool| {
        passwd.lines().find_map(|line| {
            let f: Vec<&str> = line.split(':').collect();
            let [name, _, uid, gid, _, home, shell] = f[..] else { return None };
            let (uid, gid) = (uid.parse::<u32>().ok()?, gid.parse::<u32>().ok()?);
            let ok = !name.is_empty() && uid != u32::MAX && gid != u32::MAX && want(name, uid);
            ok.then(|| account(uid, gid, name, home, shell))
        })
    };
    let number = if who.bytes().all(|c| c.is_ascii_digit()) { who.parse::<u32>().ok().filter(|&n| n != u32::MAX) } else { None };
    let mut a = match find(&|name, _| name == who).or_else(|| number.and_then(|n| find(&|_, uid| uid == n))) {
        Some(a) => a,
        // /etc/passwd를 못 읽어도 root는 언제나 root예요.
        None if who == "root" || number == Some(0) => account(0, 0, "root", "/root", ""),
        // 이름 없는 번호: 그룹은 nogroup이에요. uid와 같은 번호의 그룹(6 = disk, 10 = wheel ...)을 주면 안 돼요.
        None => account(number?, 65534, who, "/", ""),
    };
    a.groups.push(a.gid);
    let groups = read_small("/etc/group", 1 << 20).unwrap_or_default();
    for line in String::from_utf8_lossy(&groups).lines() {
        let f: Vec<&str> = line.split(':').collect();
        let [_, _, gid, members] = f[..] else { continue };
        let Ok(gid) = gid.parse::<u32>() else { continue };
        if gid != u32::MAX && members.split(',').any(|m| m == a.name) && !a.groups.contains(&gid) && a.groups.len() < 64 {
            a.groups.push(gid);
        }
    }
    Some(a)
}

/// 띄운 명령
struct Job {
    job: u64,
    pid: u64,
    audit_from: u64,
    started_ns: u64,
    deadline_ns: Option<u64>,
    kill_left: bool,
    /// 커널 쪽 파이프 끝: 표준 입력에 쓰는 쪽, 표준 출력과 표준 오류를 읽는 쪽
    stdin: Option<Arc<Pipe>>,
    output: [Option<Arc<Pipe>>; 2],
}

/// 명령을 띄워요. 지금 태스크가 그 명령의 신분이 된 뒤 돌아오지 않으니, 명령마다 새 커널 태스크에서 한 번만 불러요.
/// 시스템 호출처럼 큰 커널 잠금을 쥐고 인터럽트를 끈 채로 불러요(파일 시스템과 주소 공간 코드가 그렇게 짜여 있어요).
fn start_command(req: Request) -> Result<Job, Failure> {
    let audit_from = audit::next_seq();
    let job = NEXT_JOB.fetch_add(1, Ordering::Relaxed);
    // 1. 번호부터: 여기서부터 이 태스크가 남기는 기록에도 "job"이 붙어요.
    scheduler::with_current(|t| t.cred = Cred { job, ..Cred::root() });
    let who = req.user.as_deref().unwrap_or("root");
    let Some(user) = find_user(who) else {
        return fail("no-such-user", 2, alloc::format!("no such user: {}", who));
    };
    // 2. 정책 글을 모두 읽고 나서 차례로 붙여요(앞의 정책이 뒤의 정책 파일을 못 읽게 할 수도 있어요).
    //    sandbox -u처럼 root일 때 붙여요: 규칙의 경로에 있는 심볼릭 링크를 끝까지 풀 수 있어요.
    let mut texts = Vec::new();
    for p in req.policies {
        texts.push(match p {
            PolicyFrom::Text(t) => t,
            PolicyFrom::Name(name) => {
                let path = alloc::format!("/etc/ferrox/policy/{}.policy", name);
                match read_small(&path, 64 * 1024) {
                    Ok(t) => t,
                    Err(e) => return fail("policy", e as i64, alloc::format!("cannot read {}", path)),
                }
            }
        });
    }
    for t in &texts {
        if let Err(e) = policy::apply(t) {
            return fail("policy", e as i64, String::from(policy::error_text(scheduler::current_tgid()).trim_end()));
        }
    }
    // 3. 그 사용자가 돼요.
    scheduler::with_current(|t| {
        let c = &mut t.cred;
        (c.uid, c.euid, c.suid) = (user.uid, user.uid, user.uid);
        (c.gid, c.egid, c.sgid) = (user.gid, user.gid, user.gid);
        c.groups = user.groups.clone();
    });
    // 4. 작업 폴더: 그 사용자가 들어갈 수 있어야 해요. 정하지 않았으면 집, 집이 없으면 /.
    match &req.cwd {
        Some(dir) if !dir.starts_with('/') => return bad("the working directory must be an absolute path"),
        Some(dir) => {
            if let Err(e) = linuxfs::chdir(dir) {
                return fail_sys(e, dir);
            }
        }
        None => {
            let _ = linuxfs::chdir(&user.home);
        }
    }
    let cwd = scheduler::with_current(|t| t.cwd.clone());
    // 5. 환경 변수: 커널에 적힌 기본값 위에 호스트가 보낸 것을 덮어요.
    let base = [("PATH", DEFAULT_PATH), ("HOME", &user.home), ("USER", &user.name), ("LOGNAME", &user.name), ("SHELL", &user.shell), ("TERM", "dumb")];
    let mut env: Vec<Vec<u8>> = base.iter().map(|(k, v)| alloc::format!("{}={}", k, v).into_bytes()).collect();
    for item in req.env {
        let key = &item[..=item.iter().position(|&c| c == b'=').unwrap_or(0)];
        match env.iter().position(|e| e.starts_with(key)) {
            Some(i) => env[i] = item,
            None => env.push(item),
        }
    }
    // 6. 실행 파일을 찾아 올려요.
    let shown = String::from(String::from_utf8_lossy(&req.argv[0][..req.argv[0].len().min(200)]));
    let path = match find_program(&req.argv[0], &cwd, &env) {
        Ok(p) => p,
        Err(e) => return fail_sys(e, &shown),
    };
    let flags = req.flags.unwrap_or(0);
    let stdin = (flags & F_STDIN != 0).then(|| Arc::new(Pipe::new()));
    let output = [Arc::new(Pipe::new()), Arc::new(Pipe::new())];
    let files = new_files(alloc::vec![
        Some(OpenFile::new(match &stdin {
            Some(p) => Handle::PipeRead(p.clone()),
            None => Handle::Null,
        })),
        Some(OpenFile::new(Handle::PipeWrite(output[0].clone()))),
        Some(OpenFile::new(Handle::PipeWrite(output[1].clone()))),
    ]);
    // 새 세션의 대장이고 제어 터미널은 없어요. 키보드도, 콘솔의 앞쪽 그룹도 이 명령의 것이 아니에요(tty::host_job).
    let spawned = process::spawn_with(&cwd, &path, process::Args::from_argv(req.argv, env), |t| {
        t.files = files;
        t.sid = t.id;
        t.pgid = t.id;
        t.ctty = None;
    });
    let started_ns = clock::uptime_ns();
    match spawned {
        Ok(pid) => Ok(Job {
            job,
            pid,
            audit_from,
            started_ns,
            deadline_ns: req.timeout_ms.filter(|&ms| ms != 0).map(|ms| started_ns.saturating_add(ms.saturating_mul(1_000_000))),
            kill_left: flags & F_KILL_LEFT != 0,
            stdin,
            output: output.map(Some),
        }),
        Err(e) => fail_sys(e, &shown),
    }
}

/// 실행할 파일의 경로. /가 있으면 그대로, 없으면 PATH의 폴더를 차례로 봐요(execvp처럼 권한이 없는 것은 지나치고,
/// 끝까지 없었을 때 "권한 없음"이라고 알려 줘요). 지금 태스크의 신분과 정책으로 봐요.
fn find_program(argv0: &[u8], cwd: &str, env: &[Vec<u8>]) -> Result<String, SysError> {
    let name = core::str::from_utf8(argv0).map_err(|_| SysError::NotFound)?;
    if name.is_empty() {
        return Err(SysError::NotFound);
    }
    if name.contains('/') {
        return Ok(String::from(name));
    }
    let path = env.iter().find_map(|e| e.strip_prefix(b"PATH=")).unwrap_or(b"");
    let path = core::str::from_utf8(path).unwrap_or("");
    let c = vfs::cred();
    let mut result = SysError::NotFound;
    for dir in path.split(':') {
        let full = fs::resolve(cwd, &alloc::format!("{}/{}", if dir.is_empty() { "." } else { dir }, name));
        let look = || {
            let m = vfs::meta(vfs::walk(&full, true)?.id)?;
            if m.is_dir() || !vfs::permitted(&m, &c, vfs::X_OK) {
                return Err(SysError::Access);
            }
            policy::check_exec(&full, Some(argv0))
        };
        match look() {
            Ok(()) => return Ok(full),
            Err(SysError::Access) => result = SysError::Access,
            Err(_) => {}
        }
    }
    Err(result)
}

// ---------------------------------------------------------------------------
// 명령 하나 돌보기
// ---------------------------------------------------------------------------

/// 살아 있는 동안 자리 하나를 차지해요.
struct Counted(Option<&'static AtomicUsize>);

impl Counted {
    fn release(&mut self) {
        if let Some(c) = self.0.take() {
            c.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.release();
    }
}

/// 연결 하나를 맡는 커널 태스크
fn control_task(arg: usize) {
    let conn: Arc<Conn> = *unsafe { Box::from_raw(arg as *mut Arc<Conn>) };
    settle();
    let mut counted = Counted(Some(&CONTROLS));
    let last = serve(&conn, &mut Inbox::new());
    // 자리를 먼저 비우고 마지막 말을 보내요: 호스트는 그 말을 듣자마자 다음 명령을 보낼 수 있어요.
    counted.release();
    match last {
        Some(last) if send_all(&conn, &last) => finish_conn(&conn),
        _ => conn.close(),
    }
}

/// 명령 하나를 받아 끝까지 돌봐요. 돌려주는 값: 마지막으로 보낼 프레임(EXIT나 ERROR). 호스트가 가 버렸으면 None.
fn serve(conn: &Conn, inbox: &mut Inbox) -> Option<Vec<u8>> {
    if !send_all(conn, &hello()) {
        return None;
    }
    let started = match wait_exec(conn, inbox)? {
        Ok(req) => without_interrupts(|| {
            let _bkl = smp::bkl_enter_at(smp::SITE_KERNEL);
            start_command(req)
        }),
        Err(f) => Err(f),
    };
    match started {
        Ok(job) => Relay::new(conn, inbox, job).run(),
        Err(f) => Some(error_frame(f.error, f.errno, &f.message)),
    }
}

/// 첫 프레임을 기다려요. EXEC여야 해요. 호스트가 그 전에 가 버리면 None.
fn wait_exec(conn: &Conn, inbox: &mut Inbox) -> Option<Result<Request, Failure>> {
    loop {
        let seq = scheduler::poll_seq();
        match inbox.next() {
            Err(f) => return Some(Err(f)),
            Ok(Some((EXEC, from, to))) => {
                let req = parse_exec(&inbox.buf[from..to]);
                inbox.consume(to);
                return Some(req);
            }
            Ok(Some(_)) => return Some(bad("the first frame must be EXEC")),
            Ok(None) => {}
        }
        match inbox.fill(conn) {
            Io::Done(0) | Io::Closed => return None,
            Io::Done(_) => {}
            Io::WouldBlock if conn.hung_up() => return None,
            Io::WouldBlock => scheduler::wait_for_poll(u64::MAX, seq),
        }
    }
}

/// 그 명령의 프로세스가 하나도 남지 않을 때까지 끝내요. fork하던 중인 것도 다음 바퀴에 잡혀요.
fn kill_all(job: u64) {
    let give_up = ticks() + KILL_WAIT;
    loop {
        let seq = scheduler::poll_seq();
        if scheduler::kill_job(job) == 0 {
            return;
        }
        if ticks() > give_up {
            crate::serial_println!("[hostctl] 명령 {}의 프로세스가 10초가 지나도 끝나지 않아요", job);
            return;
        }
        scheduler::wait_for_poll(ticks() + 1, seq);
    }
}

/// 도는 명령과 호스트 사이의 중계. 어느 한쪽이 막혀도(호스트가 안 읽음, 프로그램이 표준 입력을 안 읽음) 나머지는
/// 계속 움직이게, 할 수 있는 것을 모두 한 번씩 해 보고 아무것도 못 했을 때만 자요.
struct Relay<'a> {
    conn: &'a Conn,
    inbox: &'a mut Inbox,
    job: Job,
    /// 호스트에게 보낼 프레임들과 어디까지 보냈나. 다 보낸 뒤에야 파이프에서 더 꺼내요.
    tx: Vec<u8>,
    sent: usize,
    /// 표준 입력 파이프에 넣는 중인 STDIN 프레임(inbox.buf 안의 자리). 다 넣기 전에는 호스트에게서 더 받지 않아요.
    feeding: Option<(usize, usize)>,
    stdin_wanted: bool,
    stdin_ended: bool,
    /// 호스트가 더 보낼 것이 없대요.
    host_done: bool,
    /// 끝났으면 (종료 코드, 걸린 시간 ns). 그때 파이프에 있던 만큼(left)만 더 꺼내요.
    exited: Option<(Option<i64>, u64)>,
    left: [usize; 2],
    timed_out: bool,
}

/// 중계를 그만두는 까닭: 호스트가 가 버렸거나(None) 규약을 어겼어요(Some).
type Stop = Option<Failure>;

impl<'a> Relay<'a> {
    fn new(conn: &'a Conn, inbox: &'a mut Inbox, job: Job) -> Relay<'a> {
        let s = alloc::format!("{{\"job\":{},\"pid\":{},\"audit_from\":{}}}", job.job, job.pid, job.audit_from);
        let stdin_wanted = job.stdin.is_some();
        Relay {
            conn,
            inbox,
            job,
            tx: frame(STARTED, s.as_bytes()),
            sent: 0,
            feeding: None,
            stdin_wanted,
            stdin_ended: false,
            host_done: false,
            exited: None,
            left: [usize::MAX; 2],
            timed_out: false,
        }
    }

    /// 끝까지 중계해요. 돌려주는 값은 serve와 같아요.
    fn run(mut self) -> Option<Vec<u8>> {
        let last = loop {
            let seq = scheduler::poll_seq();
            let moved = match self.step() {
                Ok(moved) => moved,
                Err(stop) => {
                    // EXIT를 보내기 전에 연결이 끝났어요: 이 명령을 남겨 두지 않아요.
                    kill_all(self.job.job);
                    break stop.map(|f| error_frame(f.error, f.errno, &f.message));
                }
            };
            if self.exited.is_some() && self.sent == self.tx.len() && self.left == [0; 2] {
                break Some(self.exit_frame());
            }
            if !moved {
                let until = match self.job.deadline_ns {
                    Some(d) if self.exited.is_none() && !self.timed_out => {
                        let tick = 1_000_000_000 / pic::TIMER_HZ as u64;
                        ticks().saturating_add(d.saturating_sub(clock::uptime_ns()) / tick + 1)
                    }
                    _ => u64::MAX,
                };
                scheduler::wait_for_poll(until, seq);
            }
        };
        // 커널 쪽 파이프 끝을 닫아요: 남아 있는 배경 프로세스는 이제 쓰면 SIGPIPE, 읽으면 파일 끝이에요.
        self.close_stdin();
        for p in self.job.output.iter_mut() {
            if let Some(p) = p.take() {
                p.close_reader();
            }
        }
        last
    }

    /// 할 수 있는 일을 한 번씩 해요. 하나라도 나아갔으면 true.
    fn step(&mut self) -> Result<bool, Stop> {
        let mut moved = false;
        if self.conn.hung_up() {
            return Err(None);
        }
        // 1. 호스트로 보내기, 다 보냈으면 파이프에서 꺼내기
        if self.sent < self.tx.len() {
            match self.conn.try_send(&self.tx[self.sent..]) {
                Io::Done(n) => {
                    self.sent += n;
                    moved |= n > 0;
                }
                Io::WouldBlock => {}
                Io::Closed => return Err(None),
            }
        }
        if self.sent == self.tx.len() {
            self.tx.clear();
            self.sent = 0;
            // 프로그램이 그새 더 썼으면 몇 번 이어서 꺼내 한 번에 보내요.
            while self.tx.len() < MAX_FRAME / 2 && (self.pull(0) | self.pull(1)) {
                moved = true;
            }
        }
        // 2. 호스트에게서 받아 표준 입력에 넣기
        moved |= self.listen()?;
        moved |= self.feed();
        // 3. 프로그램이 끝났나, 시간이 다 됐나
        if self.exited.is_none() {
            let now = clock::uptime_ns();
            let code = match scheduler::waitpid(self.job.pid as i64, true) {
                Ok(None) => None,
                Ok(Some((_, code))) => Some(Some(code)),
                Err(_) => Some(None), // 기록이 없어요(생기면 안 되는 일이지만, 기다리다 멈추지는 않아요).
            };
            if let Some(code) = code {
                if self.job.kill_left {
                    kill_all(self.job.job);
                }
                self.exited = Some((code, now.saturating_sub(self.job.started_ns)));
                // 프로그램이 쓴 것은 모두 이미 파이프에 있어요. 그만큼만 더 보내요: 남은 배경 프로세스가 파이프를
                // 쥐고 계속 써도 거기에 매이지 않아요.
                self.left = [0, 1].map(|i: usize| self.job.output[i].as_ref().map_or(0, |p| p.len()));
                moved = true;
            } else if !self.timed_out && self.job.deadline_ns.is_some_and(|d| now >= d) {
                self.timed_out = true;
                kill_all(self.job.job);
                moved = true;
            }
        }
        Ok(moved)
    }

    /// 표준 출력(0)이나 표준 오류(1) 파이프에서 꺼내 프레임 하나로 만들어요.
    fn pull(&mut self, which: usize) -> bool {
        let want = self.left[which].min(crate::pipe::PIPE_SIZE);
        let Some(p) = self.job.output[which].as_ref() else {
            self.left[which] = 0;
            return false;
        };
        if want == 0 {
            return false;
        }
        let at = self.tx.len();
        self.tx.resize(at + HEAD + want, 0);
        match p.try_read(&mut self.tx[at + HEAD..]) {
            Progress::Done(0) => {
                // 파일 끝: 쓰는 쪽이 모두 닫혔어요.
                self.tx.truncate(at);
                p.close_reader();
                self.job.output[which] = None;
                self.left[which] = 0;
                true
            }
            Progress::Done(n) => {
                self.tx.truncate(at + HEAD + n);
                put_head(&mut self.tx[at..], if which == 0 { STDOUT } else { STDERR }, n);
                if self.exited.is_some() {
                    self.left[which] -= n;
                }
                true
            }
            _ => {
                self.tx.truncate(at);
                false
            }
        }
    }

    /// 호스트가 보낸 프레임을 처리해요.
    fn listen(&mut self) -> Result<bool, Stop> {
        let mut moved = false;
        while self.feeding.is_none() {
            match self.inbox.next().map_err(Some)? {
                Some((STDIN, from, to)) => {
                    if !self.stdin_wanted || self.stdin_ended {
                        return bad("STDIN without the stdin flag or after STDIN_EOF").map_err(Some);
                    }
                    self.feeding = Some((from, to));
                    moved = true;
                }
                Some((STDIN_EOF, _, to)) => {
                    self.stdin_ended = true;
                    self.inbox.consume(to);
                    moved = true;
                }
                Some((SIGNAL, from, to)) => {
                    let b = &self.inbox.buf[from..to];
                    let sig = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64;
                    self.inbox.consume(to);
                    if !(1..=64).contains(&sig) {
                        return bad(alloc::format!("no such signal: {}", sig)).map_err(Some);
                    }
                    scheduler::signal_job(self.job.job, sig);
                    moved = true;
                }
                Some(_) => return bad("only one EXEC per connection").map_err(Some),
                None if self.host_done => break,
                None => match self.inbox.fill(self.conn) {
                    // 호스트가 보내기만 닫았어요: 표준 입력의 끝이에요(가 버린 것은 hung_up이 알려 줘요).
                    Io::Done(0) => {
                        self.host_done = true;
                        self.stdin_ended = true;
                        moved = true;
                    }
                    Io::Done(_) => moved = true,
                    Io::WouldBlock => break,
                    Io::Closed => return Err(None),
                },
            }
        }
        Ok(moved)
    }

    /// 받아 둔 STDIN 프레임을 파이프에 넣을 수 있는 만큼 넣어요.
    fn feed(&mut self) -> bool {
        let Some((from, to)) = self.feeding else {
            if self.stdin_ended && self.job.stdin.is_some() {
                self.close_stdin();
                return true;
            }
            return false;
        };
        let n = match &self.job.stdin {
            Some(p) if from < to => match p.try_write(&self.inbox.buf[from..to]) {
                Progress::Done(n) => n,
                Progress::WouldBlock => return false,
                // 프로그램이 표준 입력을 닫았어요. 나머지는 받아서 버려요(호스트가 보내다 막히지 않게).
                Progress::Broken => {
                    self.close_stdin();
                    to - from
                }
            },
            _ => to - from,
        };
        if from + n == to {
            self.feeding = None;
            self.inbox.consume(to);
        } else {
            self.feeding = Some((from + n, to));
        }
        true
    }

    fn close_stdin(&mut self) {
        if let Some(p) = self.job.stdin.take() {
            p.close_writer();
        }
    }

    fn exit_frame(&self) -> Vec<u8> {
        let (code, ns) = self.exited.unwrap_or((None, 0));
        // 커널의 약속: -1 ~ -64는 그 시그널로 끝난 것이에요(wait4와 같아요).
        let (code, signal) = match code {
            Some(c) if (-64..=-1).contains(&c) => (None, Some(-c)),
            Some(c) => (Some(c & 0xff), None),
            None => (None, None),
        };
        let show = |v: Option<i64>| v.map_or(String::from("null"), |v| alloc::format!("{}", v));
        let s = alloc::format!(
            "{{\"job\":{},\"pid\":{},\"code\":{},\"signal\":{},\"timed_out\":{},\"duration_us\":{},\"audit_to\":{}}}",
            self.job.job,
            self.job.pid,
            show(code),
            show(signal),
            self.timed_out,
            ns / 1000,
            audit::next_seq()
        );
        frame(EXIT, s.as_bytes())
    }
}

// ---------------------------------------------------------------------------
// 커널 기록 내보내기 (1001번)
// ---------------------------------------------------------------------------

/// 요청: "FXA1", flags u32(1 = 따라 읽기), from_seq u64, job u64(0 = 모든 줄)
const AUDIT_MAGIC: &[u8; 4] = b"FXA1";
const AUDIT_REQUEST: usize = 24;
/// 한 번에 이만큼씩 베껴 보내요.
const AUDIT_CHUNK: usize = 32 * 1024;

fn audit_error(error: &str, message: &str) -> Vec<u8> {
    let mut s = String::from("{\"ev\":\"error\"");
    audit::field(&mut s, "error", error);
    audit::field(&mut s, "message", message);
    s.push_str("}\n");
    s.into_bytes()
}

fn audit_task(arg: usize) {
    let conn: Arc<Conn> = *unsafe { Box::from_raw(arg as *mut Arc<Conn>) };
    settle();
    let _counted = Counted(Some(&AUDITS));
    if send_records(&conn) {
        finish_conn(&conn);
    } else {
        conn.close();
    }
}

/// 돌려주는 값: 할 말을 다 하고 끝났나요(false면 호스트가 가 버렸어요)?
fn send_records(conn: &Conn) -> bool {
    let mut req = [0u8; AUDIT_REQUEST];
    let mut got = 0;
    while got < AUDIT_REQUEST {
        let seq = scheduler::poll_seq();
        match conn.try_recv(&mut req[got..]) {
            Io::Done(0) | Io::Closed => return false,
            Io::Done(n) => got += n,
            Io::WouldBlock if conn.hung_up() => return false,
            Io::WouldBlock => scheduler::wait_for_poll(u64::MAX, seq),
        }
    }
    let word = |at: usize| u64::from_le_bytes([0, 1, 2, 3, 4, 5, 6, 7].map(|i| req[at + i]));
    let flags = (word(0) >> 32) as u32;
    if &req[..4] != AUDIT_MAGIC || flags & !1 != 0 {
        return send_all(conn, &audit_error("bad-request", "expected FXA1, flags 0 or 1, from_seq, job"));
    }
    let follow = flags & 1 != 0;
    // 따라 읽기가 아니면 지금까지 적힌 줄만이에요.
    let end = if follow { u64::MAX } else { audit::next_seq() };
    let mut reader = audit::Reader::new(word(8), word(16), follow);
    let mut out: Vec<u8> = Vec::with_capacity(AUDIT_CHUNK);
    let mut sent = 0;
    loop {
        let seq = scheduler::poll_seq();
        if conn.hung_up() {
            return false;
        }
        let mut moved = false;
        if sent < out.len() {
            match conn.try_send(&out[sent..]) {
                Io::Done(n) => {
                    sent += n;
                    moved = n > 0;
                }
                Io::WouldBlock => {}
                Io::Closed => return false,
            }
        }
        if sent == out.len() {
            if reader.cursor >= end {
                return true;
            }
            out.clear();
            sent = 0;
            moved |= reader.copy(end, AUDIT_CHUNK, &mut out);
        }
        if !moved {
            scheduler::wait_for_poll(u64::MAX, seq);
        }
    }
}
