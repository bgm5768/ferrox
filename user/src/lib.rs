//! ulib: 사용자 프로그램들이 같이 쓰는 작은 라이브러리.
//!
//! 사용자 프로그램은 링 3에서 돌아서 커널의 함수를 직접 부를 수 없어요.
//! 할 수 있는 건 레지스터에 번호와 인자를 넣고 `int 0x80`을 실행하는 것뿐이에요.
//! 이 라이브러리는 그 과정을 보통 함수처럼 쓸 수 있게 감싸 줘요.
//!
//! 표준 라이브러리(std)는 리눅스나 윈도우 같은 OS에 맞춰 만들어져서 우리 OS에서는 쓸 수 없어요.
//! 그래서 println!, 파일 열기, 프로그램 시작 같은 걸 여기서 아주 작게 직접 만들어요.
//! 8단계까지는 힙(메모리 할당)이 없어서 모든 버퍼가 스택이나 고정 크기 배열이었어요.
//! (9단계) heap.rs에 할당기를 만들어서 이제 Vec, String, Box도 쓸 수 있어요. 커널의 sbrk가 바탕이에요.

#![no_std]

extern crate alloc;

pub mod heap;
pub mod files;
pub mod httpget;

use core::arch::asm;
use core::fmt;

// ---------------------------------------------------------------------------
// 시스템 호출 (커널의 src/syscall.rs와 번호가 같아야 해요)
// ---------------------------------------------------------------------------

pub mod nr {
    pub const EXIT: u64 = 0;
    pub const WRITE: u64 = 1;
    pub const READ: u64 = 2;
    pub const OPEN: u64 = 3;
    pub const CLOSE: u64 = 4;
    pub const LIST: u64 = 5;
    pub const SPAWN: u64 = 6;
    pub const WAIT: u64 = 7;
    pub const GETPID: u64 = 8;
    pub const SLEEP: u64 = 9;
    pub const PS: u64 = 10;
    pub const KILL: u64 = 11;
    pub const MKDIR: u64 = 12;
    pub const REMOVE: u64 = 13;
    pub const CHDIR: u64 = 14;
    pub const GETCWD: u64 = 15;
    pub const PANEL: u64 = 16;
    pub const UPTIME: u64 = 17;
    pub const SYSINFO: u64 = 18;
    pub const SYNC: u64 = 19;
    pub const STATFS: u64 = 20;
    pub const FORMAT: u64 = 21;
    pub const SHUTDOWN: u64 = 22;
    // 6단계: 네트워크
    pub const NET_INFO: u64 = 23;
    pub const NET_CONFIG: u64 = 24;
    pub const ARP_LIST: u64 = 25;
    pub const PING: u64 = 26;
    pub const UDP_BIND: u64 = 27;
    pub const UDP_SEND: u64 = 28;
    pub const UDP_RECV: u64 = 29;
    pub const TCP_CONNECT: u64 = 30;
    pub const LSPCI: u64 = 31;
    pub const NETSTAT: u64 = 32;
    // 8단계: fork, exec, 파이프
    pub const FORK: u64 = 33;
    pub const EXEC: u64 = 34;
    pub const WAITPID: u64 = 35;
    pub const DUP: u64 = 36;
    pub const DUP2: u64 = 37;
    pub const PIPE: u64 = 38;
    pub const SETPGID: u64 = 39;
    pub const SET_FOREGROUND: u64 = 40;
    pub const FD_KIND: u64 = 41;
    pub const IGNORE_SIGINT: u64 = 42;
    // 9단계
    pub const SBRK: u64 = 43;
    pub const LOCKSTAT: u64 = 44;
}

/// 시스템 호출 하나. rax = 번호, rdi, rsi, rdx, r10 = 인자, 돌아오면 rax = 결과.
/// 커널은 다른 레지스터를 모두 그대로 돌려놓기로 약속했어요.
#[inline(always)]
pub fn syscall(number: u64, a: u64, b: u64, c: u64, d: u64) -> i64 {
    let ret: i64;
    unsafe {
        asm!(
            "int 0x80",
            inlateout("rax") number as i64 => ret,
            in("rdi") a,
            in("rsi") b,
            in("rdx") c,
            in("r10") d,
            options(nostack),
        );
    }
    ret
}

/// 인자가 다섯 개인 시스템 호출(6단계의 udp_recv가 써요). 다섯 번째는 r8이에요.
#[inline(always)]
pub fn syscall5(number: u64, a: u64, b: u64, c: u64, d: u64, e: u64) -> i64 {
    let ret: i64;
    unsafe {
        asm!(
            "int 0x80",
            inlateout("rax") number as i64 => ret,
            in("rdi") a,
            in("rsi") b,
            in("rdx") c,
            in("r10") d,
            in("r8") e,
            options(nostack),
        );
    }
    ret
}

/// 커널이 돌려주는 오류. 숫자는 커널의 SysError와 같아요.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error(pub i64);

impl Error {
    pub const NOT_FOUND: Error = Error(2);
    pub const NO_PROCESS: Error = Error(3);
    pub const NO_CHILD: Error = Error(10);
    pub const TIMED_OUT: Error = Error(110);

    pub fn message(&self) -> &'static str {
        match self.0 {
            1 => "not permitted",
            2 => "no such file or directory",
            3 => "no such process",
            5 => "disk I/O error",
            8 => "not a program (bad ELF)",
            9 => "bad file descriptor",
            10 => "no child processes",
            12 => "out of memory",
            13 => "permission denied",
            14 => "bad address (the kernel refused the pointer)",
            16 => "busy (in use)",
            17 => "already exists",
            20 => "not a directory",
            21 => "is a directory",
            22 => "invalid argument",
            24 => "too many open files",
            28 => "no space left",
            38 => "unknown system call",
            39 => "directory not empty",
            19 => "no network card",
            98 => "address (port) already in use",
            101 => "network unreachable (no IP address yet?)",
            104 => "connection reset by peer",
            107 => "not connected",
            110 => "timed out",
            111 => "connection refused",
            113 => "no route to host (nobody answered ARP)",
            _ => "unknown error",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.message())
    }
}

pub type Result<T> = core::result::Result<T, Error>;

/// 음수면 오류, 아니면 값.
fn check(ret: i64) -> Result<u64> {
    if ret < 0 { Err(Error(-ret)) } else { Ok(ret as u64) }
}

pub fn exit(code: i64) -> ! {
    flush();
    syscall(nr::EXIT, code as u64, 0, 0, 0);
    unreachable!()
}

pub fn write(fd: u64, bytes: &[u8]) -> Result<usize> {
    check(syscall(nr::WRITE, fd, bytes.as_ptr() as u64, bytes.len() as u64, 0)).map(|n| n as usize)
}

pub fn read(fd: u64, buf: &mut [u8]) -> Result<usize> {
    check(syscall(nr::READ, fd, buf.as_mut_ptr() as u64, buf.len() as u64, 0)).map(|n| n as usize)
}

/// open의 flags
pub const O_READ: u64 = 0;
pub const O_WRITE: u64 = 1;
pub const O_CREATE: u64 = 2;
pub const O_TRUNCATE: u64 = 4;
pub const O_APPEND: u64 = 8;
/// (19단계) 새로 만들 때 실행 권한(rwxr-xr-x)을 줘요. 없으면 rw-r--r--예요.
pub const O_EXEC: u64 = 16;

pub fn open(path: &str, flags: u64) -> Result<u64> {
    check(syscall(nr::OPEN, path.as_ptr() as u64, path.len() as u64, flags, 0))
}

pub fn close(fd: u64) -> Result<()> {
    check(syscall(nr::CLOSE, fd, 0, 0, 0)).map(|_| ())
}

/// 디렉터리 항목 하나(커널과 모양이 같아야 해요)
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DirEntry {
    pub size: u64,
    pub is_dir: u8,
    name_len: u8,
    name: [u8; 30],
}

impl DirEntry {
    pub const EMPTY: DirEntry = DirEntry { size: 0, is_dir: 0, name_len: 0, name: [0; 30] };
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len as usize]).unwrap_or("?")
    }
}

/// 디렉터리 목록을 entries에 채우고, 전체 항목 수를 돌려줘요.
pub fn list(path: &str, entries: &mut [DirEntry]) -> Result<usize> {
    check(syscall(nr::LIST, path.as_ptr() as u64, path.len() as u64, entries.as_mut_ptr() as u64, entries.len() as u64))
        .map(|n| n as usize)
}

/// 프로그램을 새 프로세스로 띄워요. 새 프로세스 번호를 돌려줘요.
pub fn spawn(path: &str, args: &str) -> Result<u64> {
    check(syscall(nr::SPAWN, path.as_ptr() as u64, path.len() as u64, args.as_ptr() as u64, args.len() as u64))
}

/// 프로세스가 끝날 때까지 기다리고 종료 코드를 돌려줘요.
/// 종료 코드는 음수일 수도 있어서(강제로 끝난 경우) 오류와 헷갈리지 않게 따로 다뤄요.
/// 커널은 "그런 프로세스 없음"일 때만 -3을 돌려주고, 종료 코드 -3은 쓰지 않기로 약속했어요.
pub fn wait(pid: u64) -> Result<i64> {
    let ret = syscall(nr::WAIT, pid, 0, 0, 0);
    if ret == -3 { Err(Error::NO_PROCESS) } else { Ok(ret) }
}

pub fn getpid() -> u64 {
    syscall(nr::GETPID, 0, 0, 0, 0) as u64
}

pub fn sleep_ms(ms: u64) {
    syscall(nr::SLEEP, ms, 0, 0, 0);
}

/// ps 한 줄(커널과 모양이 같아야 해요)
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ProcInfo {
    pub pid: u64,
    pub parent: u64,
    pub cpu_ms: u64,
    pub page_table: u64,
    pub pages: u32,
    pub state: u8,
    pub is_user: u8,
    name_len: u8,
    _pad: u8,
    name: [u8; 16],
}

impl ProcInfo {
    pub const EMPTY: ProcInfo =
        ProcInfo { pid: 0, parent: 0, cpu_ms: 0, page_table: 0, pages: 0, state: 0, is_user: 0, name_len: 0, _pad: 0, name: [0; 16] };
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len as usize]).unwrap_or("?")
    }
    pub fn state_name(&self) -> &'static str {
        match self.state {
            0 => "ready",
            1 => "running",
            2 => "sleeping",
            3 => "wait-key",
            4 => "wait-exit",
            5 => "finished",
            6 => "wait-nic",
            7 => "wait-net",
            8 => "zombie",
            9 => "wait-pipe",
            10 => "wait-child",
            _ => "?",
        }
    }
}

pub fn ps(out: &mut [ProcInfo]) -> usize {
    syscall(nr::PS, out.as_mut_ptr() as u64, out.len() as u64, 0, 0).max(0) as usize
}

/// 시그널 번호 (유닉스와 같아요). 우리 OS에서는 받으면 끝나는 것뿐이에요(SIGINT는 무시할 수 있어요).
pub const SIGINT: u64 = 2;
pub const SIGKILL: u64 = 9;
pub const SIGTERM: u64 = 15;

/// kill(대상, 시그널): 대상이 양수면 그 프로세스, 음수면 그 번호의 프로세스 그룹 전체.
pub fn kill(target: i64, sig: u64) -> Result<u64> {
    check(syscall(nr::KILL, target as u64, sig, 0, 0))
}

// ---------------------------------------------------------------------------
// 8단계: fork, exec, waitpid, 파일 디스크립터, 파이프
// ---------------------------------------------------------------------------

/// 지금 프로세스를 복제해요. 부모에게는 Ok(자식 번호), 자식에게는 Ok(0)이 돌아와요.
/// 출력 버퍼를 먼저 비워요. 안 그러면 버퍼에 남은 글자가 부모와 자식에서 두 번 찍혀요.
pub fn fork() -> Result<u64> {
    flush();
    check(syscall(nr::FORK, 0, 0, 0, 0))
}

/// 지금 프로세스를 path 프로그램으로 바꿔요. 성공하면 돌아오지 않아요. 돌아왔다면 실패한 거예요.
/// 파일 디스크립터(0, 1, 2와 열어 둔 파일, 파이프)는 그대로 새 프로그램에게 넘어가요.
pub fn exec(path: &str, args: &str) -> Error {
    flush();
    let ret = syscall(nr::EXEC, path.as_ptr() as u64, path.len() as u64, args.as_ptr() as u64, args.len() as u64);
    Error(-ret)
}

pub const WNOHANG: u64 = 1;

/// 자식이 끝나기를 기다려요. pid가 -1이면 자식 아무나.
/// Ok(Some((끝난 자식 번호, 종료 코드))), nohang인데 아직 끝난 자식이 없으면 Ok(None),
/// 기다릴 자식이 없으면 Err(NO_CHILD).
pub fn waitpid(pid: i64, nohang: bool) -> Result<Option<(u64, i64)>> {
    let mut code: i64 = 0;
    let ret = syscall(nr::WAITPID, pid as u64, &mut code as *mut i64 as u64, if nohang { WNOHANG } else { 0 }, 0);
    check(ret).map(|p| if p == 0 { None } else { Some((p, code)) })
}

/// 같은 열린 파일을 가리키는 새 번호를 만들어요.
pub fn dup(fd: u64) -> Result<u64> {
    check(syscall(nr::DUP, fd, 0, 0, 0))
}

/// new 번호가 old와 같은 것을 가리키게 해요(new가 열려 있었으면 닫혀요).
pub fn dup2(old: u64, new: u64) -> Result<u64> {
    if new == 1 {
        flush(); // 표준 출력이 바뀌기 전에, 모아 둔 글자는 원래 가던 곳으로 보내요.
    }
    let r = check(syscall(nr::DUP2, old, new, 0, 0));
    unsafe { STDOUT_KIND = -1 }; // 표준 출력이 화면인지 다시 알아봐요.
    r
}

/// 파이프를 만들어요. (읽는 쪽 번호, 쓰는 쪽 번호)
pub fn pipe() -> Result<(u64, u64)> {
    let mut fds = [0u64; 2];
    check(syscall(nr::PIPE, fds.as_mut_ptr() as u64, 0, 0, 0)).map(|_| (fds[0], fds[1]))
}

/// 프로세스를 그룹에 넣어요. pid 0은 자기 자신, pgid 0은 pid와 같은 번호(새 그룹).
pub fn setpgid(pid: u64, pgid: u64) -> Result<()> {
    check(syscall(nr::SETPGID, pid, pgid, 0, 0)).map(|_| ())
}

/// 키보드 입력과 Ctrl+C를 받을 앞쪽(foreground) 그룹을 정해요(셸이 써요).
pub fn set_foreground(pgid: u64) {
    syscall(nr::SET_FOREGROUND, pgid, 0, 0, 0);
}

/// Ctrl+C(SIGINT)를 무시할지 정해요. 셸이 자기를 지키려고 켜요. exec하면 다시 꺼져요.
pub fn ignore_sigint(ignore: bool) {
    syscall(nr::IGNORE_SIGINT, ignore as u64, 0, 0, 0);
}

/// 파일 번호가 가리키는 것의 종류
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FdKind {
    Closed,
    Keyboard,
    Console,
    File,
    Pipe,
    Socket,
}

pub fn fd_kind(fd: u64) -> FdKind {
    match syscall(nr::FD_KIND, fd, 0, 0, 0) {
        1 => FdKind::Keyboard,
        2 => FdKind::Console,
        3 => FdKind::File,
        4 => FdKind::Pipe,
        5 => FdKind::Socket,
        _ => FdKind::Closed,
    }
}

/// 표준 출력(1번)이 화면인가요? 아니면(파이프나 파일이면) 색깔 코드를 빼고 써요.
/// 진짜 유닉스 프로그램들도 isatty()로 같은 일을 해요(ls가 파이프로 갈 때 한 줄에 하나씩 찍는 것처럼).
pub fn stdout_is_terminal() -> bool {
    unsafe {
        if STDOUT_KIND < 0 {
            STDOUT_KIND = (fd_kind(1) == FdKind::Console) as i64;
        }
        STDOUT_KIND == 1
    }
}

/// -1 = 아직 모름, 0 = 화면 아님, 1 = 화면
static mut STDOUT_KIND: i64 = -1;

/// 표준 입력이나 파일에서 한 줄씩 읽는 도우미(grep, wc, head, sort가 써요).
/// 힙이 없어서 고정 크기 버퍼를 써요. 한 줄이 LINE_MAX보다 길면 잘라서 여러 줄로 줘요.
pub struct LineReader {
    fd: u64,
    buf: [u8; 512],
    start: usize,
    end: usize,
    line: [u8; LINE_MAX],
    eof: bool,
}

pub const LINE_MAX: usize = 256;

impl LineReader {
    pub fn new(fd: u64) -> LineReader {
        LineReader { fd, buf: [0; 512], start: 0, end: 0, line: [0; LINE_MAX], eof: false }
    }

    /// 다음 줄(끝의 \n은 빼고). 더 없으면 None.
    pub fn next_line(&mut self) -> Option<&str> {
        let mut len = 0;
        loop {
            if self.start == self.end {
                if self.eof {
                    break;
                }
                match read(self.fd, &mut self.buf) {
                    Ok(0) | Err(_) => {
                        self.eof = true;
                        break;
                    }
                    Ok(n) => {
                        self.start = 0;
                        self.end = n;
                    }
                }
            }
            let b = self.buf[self.start];
            self.start += 1;
            if b == b'\n' {
                return Some(core::str::from_utf8(&self.line[..len]).unwrap_or("?"));
            }
            self.line[len] = b;
            len += 1;
            if len == LINE_MAX {
                break;
            }
        }
        if len == 0 && self.eof {
            None
        } else {
            Some(core::str::from_utf8(&self.line[..len]).unwrap_or("?"))
        }
    }
}

pub fn mkdir(path: &str) -> Result<()> {
    check(syscall(nr::MKDIR, path.as_ptr() as u64, path.len() as u64, 0, 0)).map(|_| ())
}

pub fn remove(path: &str) -> Result<()> {
    check(syscall(nr::REMOVE, path.as_ptr() as u64, path.len() as u64, 0, 0)).map(|_| ())
}

pub fn chdir(path: &str) -> Result<()> {
    check(syscall(nr::CHDIR, path.as_ptr() as u64, path.len() as u64, 0, 0)).map(|_| ())
}

/// 지금 디렉터리를 buf에 받아 &str로 돌려줘요.
pub fn getcwd(buf: &mut [u8]) -> &str {
    let n = syscall(nr::GETCWD, buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0);
    if n < 0 { "?" } else { core::str::from_utf8(&buf[..n as usize]).unwrap_or("?") }
}

/// 화면 위쪽 칸 하나에 글을 써요(칸은 처음 부를 때 커널이 하나 정해 줘요).
pub fn panel(text: &str) -> Result<()> {
    check(syscall(nr::PANEL, text.as_ptr() as u64, text.len() as u64, 0, 0)).map(|_| ())
}

pub fn uptime_ms() -> u64 {
    syscall(nr::UPTIME, 0, 0, 0, 0) as u64
}

/// 시스템 정보(커널과 모양이 같아야 해요)
#[repr(C)]
#[derive(Default)]
pub struct SysInfo {
    pub uptime_ms: u64,
    pub heap_used: u64,
    pub heap_size: u64,
    pub frames_used: u64,
    pub memory_bytes: u64,
    pub tasks: u64,
    pub switches: u64,
    /// (8단계) fork 뒤 나눠 쓰는 중인 프레임 수, copy-on-write로 복사한 수, 복사 없이 되찾은 수
    pub shared_frames: u64,
    pub cow_copies: u64,
    pub cow_reuses: u64,
    /// (14단계) 켜진 CPU 수, 커널 잠금을 기다린 횟수, 다른 CPU의 TLB를 비운 횟수, CPU끼리 보낸 인터럽트 수
    pub cpus: u64,
    pub bkl_contended: u64,
    pub shootdowns: u64,
    pub ipis: u64,
}

/// (15단계) 락 통계를 글로 받아요. flags 1 = 0으로 되돌리기, 2|4 = 깨울 때 놀던 CPU 깨우기 켜기, 2 = 끄기
pub fn lockstat(buf: &mut [u8], flags: u64) -> i64 {
    syscall(nr::LOCKSTAT, buf.as_mut_ptr() as u64, buf.len() as u64, flags, 0)
}

pub fn sysinfo() -> SysInfo {
    let mut info = SysInfo::default();
    syscall(nr::SYSINFO, &mut info as *mut SysInfo as u64, 0, 0, 0);
    info
}

// ---------------------------------------------------------------------------
// 5단계: 디스크
// ---------------------------------------------------------------------------

/// 디스크 캐시를 비워 달라고 해요. 이게 끝나면 지금까지 쓴 내용은 디스크에 있어요.
pub fn sync() -> Result<()> {
    check(syscall(nr::SYNC, 0, 0, 0, 0)).map(|_| ())
}

/// 파일 시스템 크기와 사용량(커널의 FsStat과 모양이 같아야 해요)
#[repr(C)]
#[derive(Default)]
pub struct FsStat {
    pub total_bytes: u64,
    pub used_bytes: u64,
    /// 만들 수 있는 파일 수. 0이면 제한 없음(램디스크).
    pub total_files: u64,
    pub used_files: u64,
    pub block_size: u64,
    /// 1이면 디스크(재부팅해도 남음)
    pub persistent: u64,
}

/// path가 속한 파일 시스템의 크기와 사용량
pub fn statfs(path: &str) -> Result<FsStat> {
    let mut stat = FsStat::default();
    check(syscall(nr::STATFS, path.as_ptr() as u64, path.len() as u64, &mut stat as *mut FsStat as u64, 0))?;
    Ok(stat)
}

/// /disk를 지우고 새로 포맷해요. 디스크 파일을 열어 둔 프로세스가 있으면 Busy.
pub fn format_disk() -> Result<()> {
    check(syscall(nr::FORMAT, 0, 0, 0, 0)).map(|_| ())
}

/// 디스크를 깔끔하게 내리고 전원을 꺼요. 돌아오지 않아요.
pub fn shutdown() -> ! {
    flush();
    syscall(nr::SHUTDOWN, 0, 0, 0, 0);
    // 돌아왔으면 커널이 거절한 거예요(정책 안, 봉한 되돌리기 기록 안).
    println!("shutdown: not permitted");
    exit(1);
}

// ---------------------------------------------------------------------------
// print!, println!
// ---------------------------------------------------------------------------

/// 글자를 조금 모았다가 한 번에 write해요. 글자마다 시스템 호출을 하면 느리거든요.
/// 사용자 프로그램에는 스레드가 없으니 전역 버퍼 하나를 써도 안전해요.
const OUT_SIZE: usize = 256;
static mut OUT: [u8; OUT_SIZE] = [0; OUT_SIZE];
static mut OUT_LEN: usize = 0;

/// 모아 둔 글자를 표준 출력(1번)으로 보내요.
/// (8단계) 표준 출력이 화면이 아니면(파이프, 파일) 색깔 코드(ESC [ ... m)를 빼고 보내요.
/// 그래야 `ps | grep shell`이나 `ls > 파일`에 이상한 글자가 섞이지 않아요.
pub fn flush() {
    unsafe {
        let len = OUT_LEN;
        if len > 0 {
            OUT_LEN = 0;
            let out = &mut *(&raw mut OUT);
            let len = if stdout_is_terminal() { len } else { strip_colors(&mut out[..len]) };
            let _ = write(1, &out[..len]);
        }
    }
}

/// 색깔 코드를 지우고 남은 길이를 돌려줘요(제자리에서 앞으로 당겨요).
fn strip_colors(bytes: &mut [u8]) -> usize {
    let (mut read, mut write) = (0, 0);
    while read < bytes.len() {
        if bytes[read] == 0x1b {
            // ESC [ 숫자;숫자 m 까지 건너뛰어요.
            while read < bytes.len() && bytes[read] != b'm' {
                read += 1;
            }
            read += 1;
            continue;
        }
        bytes[write] = bytes[read];
        write += 1;
        read += 1;
    }
    write
}

/// (8단계) 표준 오류(2번)로 바로 써요. 오류 메시지는 파이프로 흘러가지 않고 화면에 남아요.
/// (`cat 없는파일 | wc`에서 오류가 wc에게 세어지지 않게요.)
struct Stderr;

impl fmt::Write for Stderr {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let _ = write(2, s.as_bytes());
        Ok(())
    }
}

#[doc(hidden)]
pub fn _eprint(args: fmt::Arguments) {
    flush();
    let _ = fmt::Write::write_fmt(&mut Stderr, args);
}

#[macro_export]
macro_rules! eprintln {
    ($($arg:tt)*) => ($crate::_eprint(format_args!("{}\n", format_args!($($arg)*))));
}

struct Stdout;

impl fmt::Write for Stdout {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            unsafe {
                if OUT_LEN == OUT_SIZE {
                    flush();
                }
                (*(&raw mut OUT))[OUT_LEN] = b;
                OUT_LEN += 1;
            }
        }
        Ok(())
    }
}

#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    let _ = fmt::Write::write_fmt(&mut Stdout, args);
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => ($crate::_print(format_args!($($arg)*)));
}

#[macro_export]
macro_rules! println {
    () => ($crate::print!("\n"));
    ($($arg:tt)*) => {{
        $crate::_print(format_args!("{}\n", format_args!($($arg)*)));
        $crate::flush();
    }};
}

/// 고정 크기 버퍼에 format!처럼 글을 만들어요(힙이 없어서요).
pub struct StrBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StrBuf<N> {
    pub const fn new() -> Self {
        StrBuf { buf: [0; N], len: 0 }
    }
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
    pub fn clear(&mut self) {
        self.len = 0;
    }
    pub fn from_str(text: &str) -> Self {
        let mut s = Self::new();
        let _ = fmt::Write::write_str(&mut s, text);
        s
    }
}

impl<const N: usize> fmt::Write for StrBuf<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let n = s.len().min(N - self.len);
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

/// 색 코드(커널의 화면 출력이 알아들어요)
pub mod color {
    pub const RESET: &str = "\x1b[0m";
    pub const RED: &str = "\x1b[31m";
    pub const GREEN: &str = "\x1b[32m";
    pub const YELLOW: &str = "\x1b[33m";
    pub const BLUE: &str = "\x1b[34m";
    pub const CYAN: &str = "\x1b[36m";
    pub const WHITE: &str = "\x1b[37m";
    pub const GRAY: &str = "\x1b[90m";
}

// ---------------------------------------------------------------------------
// 6단계: 네트워크
// ---------------------------------------------------------------------------

/// IPv4 주소. [10, 0, 2, 15] 처럼 사람이 읽는 순서 그대로예요.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Ipv4(pub [u8; 4]);

impl Ipv4 {
    pub const ZERO: Ipv4 = Ipv4([0; 4]);
    /// 커널과 주고받는 u32 모양(앞자리가 큰 자리)
    pub fn to_u32(self) -> u32 {
        u32::from_be_bytes(self.0)
    }
    pub fn from_u32(v: u32) -> Ipv4 {
        Ipv4(v.to_be_bytes())
    }
    /// "10.0.2.2" -> Ipv4. 숫자 네 개가 아니면 None.
    pub fn parse(s: &str) -> Option<Ipv4> {
        let mut out = [0u8; 4];
        let mut parts = s.trim().split('.');
        for b in out.iter_mut() {
            let p = parts.next()?;
            if p.is_empty() || p.len() > 3 || !p.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            *b = p.parse::<u16>().ok().filter(|&n| n <= 255)? as u8;
        }
        if parts.next().is_some() {
            return None;
        }
        Some(Ipv4(out))
    }
}

impl fmt::Display for Ipv4 {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let [a, b, c, d] = self.0;
        // {:<15} 같은 폭 지정이 먹게 한 번에 써요.
        let mut s = StrBuf::<16>::new();
        let _ = fmt::Write::write_fmt(&mut s, format_args!("{}.{}.{}.{}", a, b, c, d));
        f.pad(s.as_str())
    }
}

pub struct MacFmt(pub [u8; 6]);

impl fmt::Display for MacFmt {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let m = self.0;
        write!(f, "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", m[0], m[1], m[2], m[3], m[4], m[5])
    }
}

/// ifconfig가 보는 정보(커널의 NetInfo와 모양이 같아야 해요)
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct NetInfo {
    pub mac: [u8; 6],
    /// 0 없음, 1 DHCP, 2 고정
    pub how: u8,
    pub link_up: u8,
    pub ip: u32,
    pub mask: u32,
    pub gateway: u32,
    pub dns: u32,
    /// 255면 폴링
    pub irq: u8,
    pub dhcp_state: u8,
    /// (18단계) 0 없음, 1 e1000, 2 virtio-net
    pub nic: u8,
    /// (18단계) 받기 대기열 수
    pub rx_queues: u8,
    pub lease_secs: u32,
    pub rx_packets: u64,
    pub tx_packets: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub tx_dropped: u64,
    pub interrupts: u64,
    pub arp_in: u64,
    pub icmp_in: u64,
    pub udp_in: u64,
    pub tcp_in: u64,
    pub dropped: u64,
}

pub fn net_info() -> Result<NetInfo> {
    let mut info = NetInfo::default();
    check(syscall(nr::NET_INFO, &mut info as *mut NetInfo as u64, 0, 0, 0))?;
    Ok(info)
}

/// DHCP로 주소를 다시 받아요(최대 10초). 받은 주소를 돌려줘요.
pub fn dhcp() -> Result<Ipv4> {
    check(syscall(nr::NET_CONFIG, 0, 0, 0, 0)).map(|v| Ipv4::from_u32(v as u32))
}

pub fn set_static_ip(ip: Ipv4, mask: Ipv4, gateway: Ipv4) -> Result<()> {
    check(syscall(nr::NET_CONFIG, 1, ip.to_u32() as u64, mask.to_u32() as u64, gateway.to_u32() as u64)).map(|_| ())
}

pub fn set_dns(ip: Ipv4) -> Result<()> {
    check(syscall(nr::NET_CONFIG, 2, ip.to_u32() as u64, 0, 0)).map(|_| ())
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ArpEntry {
    pub ip: u32,
    pub mac: [u8; 6],
    _pad: [u8; 2],
    pub age_secs: u32,
}

impl ArpEntry {
    pub const EMPTY: ArpEntry = ArpEntry { ip: 0, mac: [0; 6], _pad: [0; 2], age_secs: 0 };
}

/// ARP 표를 out에 채우고 전체 칸 수를 돌려줘요.
pub fn arp_list(out: &mut [ArpEntry]) -> Result<usize> {
    check(syscall(nr::ARP_LIST, out.as_mut_ptr() as u64, out.len() as u64, 0, 0)).map(|n| n as usize)
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct PingReply {
    pub rtt_us: u64,
    pub ttl: u32,
    pub bytes: u32,
}

/// 에코 요청 하나를 보내고 timeout_ms까지 답을 기다려요.
pub fn ping(ip: Ipv4, seq: u16, timeout_ms: u64) -> Result<PingReply> {
    let mut reply = PingReply::default();
    check(syscall(nr::PING, ip.to_u32() as u64, seq as u64, timeout_ms, &mut reply as *mut PingReply as u64))?;
    Ok(reply)
}

fn pack(ip: Ipv4, port: u16) -> u64 {
    ((ip.to_u32() as u64) << 16) | port as u64
}

/// UDP 소켓. 버리면(drop) 저절로 닫혀요.
pub struct UdpSocket {
    fd: u64,
}

impl UdpSocket {
    /// port에 묶인 소켓을 열어요. 0이면 커널이 빈 포트를 골라요.
    pub fn bind(port: u16) -> Result<UdpSocket> {
        check(syscall(nr::UDP_BIND, port as u64, 0, 0, 0)).map(|fd| UdpSocket { fd })
    }
    pub fn send_to(&self, data: &[u8], ip: Ipv4, port: u16) -> Result<usize> {
        check(syscall(nr::UDP_SEND, self.fd, data.as_ptr() as u64, data.len() as u64, pack(ip, port))).map(|n| n as usize)
    }
    /// 데이터그램 하나를 받아요. timeout_ms가 0이면 끝없이 기다려요. (바이트 수, 보낸 주소, 보낸 포트)
    pub fn recv_from(&self, buf: &mut [u8], timeout_ms: u64) -> Result<(usize, Ipv4, u16)> {
        let mut from: u64 = 0;
        let n = check(syscall5(nr::UDP_RECV, self.fd, buf.as_mut_ptr() as u64, buf.len() as u64, timeout_ms, &mut from as *mut u64 as u64))?;
        Ok((n as usize, Ipv4::from_u32((from >> 16) as u32), from as u16))
    }
}

impl Drop for UdpSocket {
    fn drop(&mut self) {
        let _ = close(self.fd);
    }
}

/// TCP 연결. read/write는 보통 파일처럼 하면 돼요. 버리면 FIN으로 끊어요.
pub struct TcpStream {
    fd: u64,
}

impl TcpStream {
    pub fn connect(ip: Ipv4, port: u16, timeout_ms: u64) -> Result<TcpStream> {
        check(syscall(nr::TCP_CONNECT, ip.to_u32() as u64, port as u64, timeout_ms, 0)).map(|fd| TcpStream { fd })
    }
    pub fn write_all(&self, bytes: &[u8]) -> Result<()> {
        write(self.fd, bytes).map(|_| ())
    }
    /// 0이면 상대가 연결을 끝냈어요.
    pub fn read(&self, buf: &mut [u8]) -> Result<usize> {
        read(self.fd, buf)
    }
}

impl Drop for TcpStream {
    fn drop(&mut self) {
        let _ = close(self.fd);
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PciEntry {
    pub vendor: u16,
    pub device: u16,
    pub bus: u8,
    pub slot: u8,
    pub function: u8,
    pub class: u8,
    pub subclass: u8,
    pub irq: u8,
    _pad: [u8; 6],
}

impl PciEntry {
    pub const EMPTY: PciEntry = PciEntry { vendor: 0, device: 0, bus: 0, slot: 0, function: 0, class: 0, subclass: 0, irq: 0, _pad: [0; 6] };
}

pub fn lspci(out: &mut [PciEntry]) -> Result<usize> {
    check(syscall(nr::LSPCI, out.as_mut_ptr() as u64, out.len() as u64, 0, 0)).map(|n| n as usize)
}

/// netstat 한 줄(소켓 하나)
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SocketEntry {
    /// 1 UDP, 2 TCP
    pub kind: u8,
    pub state: u8,
    _pad: u16,
    pub local_port: u16,
    pub remote_port: u16,
    pub remote_ip: u32,
    pub queued: u32,
    pub owner: u64,
}

impl SocketEntry {
    pub const EMPTY: SocketEntry = SocketEntry { kind: 0, state: 0, _pad: 0, local_port: 0, remote_port: 0, remote_ip: 0, queued: 0, owner: 0 };
    pub fn state_name(&self) -> &'static str {
        if self.kind == 1 {
            return "-";
        }
        match self.state {
            0 => "SYN_SENT",
            1 => "ESTABLISHED",
            2 => "FIN_WAIT_1",
            3 => "FIN_WAIT_2",
            4 => "CLOSE_WAIT",
            5 => "LAST_ACK",
            _ => "CLOSED",
        }
    }
}

pub fn netstat(out: &mut [SocketEntry]) -> Result<usize> {
    check(syscall(nr::NETSTAT, out.as_mut_ptr() as u64, out.len() as u64, 0, 0)).map(|n| n as usize)
}

/// 숫자 파싱 도우미("5" -> Some(5))
pub fn parse_u64(s: &str) -> Option<u64> {
    s.trim().parse().ok()
}

// ---------------------------------------------------------------------------
// 프로그램 시작과 패닉
// ---------------------------------------------------------------------------

/// 프로그램의 main을 정해요. 이렇게 써요: `ulib::entry!(main);`
/// main은 `fn main(args: &str) -> i64` 모양이고, 돌려준 값이 종료 코드가 돼요.
///
/// 커널은 ELF의 시작 주소(_start)로 뛰어들면서 rdi = 인자 글자의 주소, rsi = 길이를 넣어 줘요.
/// 인자 글자는 커널이 사용자 스택 맨 위에 복사해 둔 거예요.
///
/// (11단계) _start는 작은 어셈블리예요. 커널은 이제 리눅스와 같은 모양으로 스택을 꾸며 주고,
/// rsp는 argc가 있는 16의 배수 주소예요. 보통 함수는 "call로 불려서 rsp가 16의 배수 + 8"인 상태로
/// 시작한다고 가정하니까, rsp를 16에 맞춘 뒤 call로 진짜 시작 함수(__ulib_main)를 불러요.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        core::arch::global_asm!(
            ".globl _start",
            "_start:",
            "and rsp, -16",
            "call __ulib_main",
            "ud2",
        );
        #[unsafe(no_mangle)]
        pub extern "C" fn __ulib_main(arg_ptr: *const u8, arg_len: usize) -> ! {
            let bytes = unsafe { core::slice::from_raw_parts(arg_ptr, arg_len) };
            let args = core::str::from_utf8(bytes).unwrap_or("");
            let code = $main(args);
            $crate::exit(code)
        }
    };
}

/// 사용자 프로그램이 패닉하면: 메시지를 찍고 종료 코드 101로 끝나요.
/// 커널은 아무 영향도 받지 않아요.
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    println!("{}panic: {}{}", color::RED, info.message(), color::RESET);
    exit(101)
}

/// 문자열에서 첫 단어와 나머지를 나눠요. ("cat a b" -> ("cat", "a b"))
pub fn split_first_word(s: &str) -> (&str, &str) {
    let s = s.trim();
    match s.find(' ') {
        Some(i) => (&s[..i], s[i + 1..].trim_start()),
        None => (s, ""),
    }
}
