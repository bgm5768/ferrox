//! ulib: 사용자 프로그램들이 같이 쓰는 작은 라이브러리.
//!
//! 사용자 프로그램은 링 3에서 돌아서 커널의 함수를 직접 부를 수 없어요.
//! 할 수 있는 건 레지스터에 번호와 인자를 넣고 `int 0x80`을 실행하는 것뿐이에요.
//! 이 라이브러리는 그 과정을 보통 함수처럼 쓸 수 있게 감싸 줘요.
//!
//! 표준 라이브러리(std)는 리눅스나 윈도우 같은 OS에 맞춰 만들어져서 우리 OS에서는 쓸 수 없어요.
//! 그래서 println!, 파일 열기, 프로그램 시작 같은 걸 여기서 아주 작게 직접 만들어요.
//! 힙(메모리 할당)도 없어요. 모든 버퍼는 스택이나 고정 크기 배열이에요.

#![no_std]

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

/// 커널이 돌려주는 오류. 숫자는 커널의 SysError와 같아요.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error(pub i64);

impl Error {
    pub const NOT_FOUND: Error = Error(2);
    pub const NO_PROCESS: Error = Error(3);

    pub fn message(&self) -> &'static str {
        match self.0 {
            2 => "no such file or directory",
            3 => "no such process",
            5 => "disk I/O error",
            8 => "not a program (bad ELF)",
            9 => "bad file descriptor",
            12 => "out of memory",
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
            _ => "finished",
        }
    }
}

pub fn ps(out: &mut [ProcInfo]) -> usize {
    syscall(nr::PS, out.as_mut_ptr() as u64, out.len() as u64, 0, 0).max(0) as usize
}

pub fn kill(pid: u64) -> Result<()> {
    check(syscall(nr::KILL, pid, 0, 0, 0)).map(|_| ())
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
    loop {}
}

// ---------------------------------------------------------------------------
// print!, println!
// ---------------------------------------------------------------------------

/// 글자를 조금 모았다가 한 번에 write해요. 글자마다 시스템 호출을 하면 느리거든요.
/// 사용자 프로그램에는 스레드가 없으니 전역 버퍼 하나를 써도 안전해요.
const OUT_SIZE: usize = 256;
static mut OUT: [u8; OUT_SIZE] = [0; OUT_SIZE];
static mut OUT_LEN: usize = 0;

/// 모아 둔 글자를 화면(표준 출력, 1번)으로 보내요.
pub fn flush() {
    unsafe {
        let len = OUT_LEN;
        if len > 0 {
            let out = &*(&raw const OUT);
            let _ = write(1, &out[..len]);
            OUT_LEN = 0;
        }
    }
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
// 프로그램 시작과 패닉
// ---------------------------------------------------------------------------

/// 프로그램의 main을 정해요. 이렇게 써요: `ulib::entry!(main);`
/// main은 `fn main(args: &str) -> i64` 모양이고, 돌려준 값이 종료 코드가 돼요.
///
/// 커널은 ELF의 시작 주소(_start)로 뛰어들면서 rdi = 인자 글자의 주소, rsi = 길이를 넣어 줘요.
/// 인자 글자는 커널이 사용자 스택 맨 위에 복사해 둔 거예요.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn _start(arg_ptr: *const u8, arg_len: usize) -> ! {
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
