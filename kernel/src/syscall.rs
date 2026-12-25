//! 시스템 호출: 사용자 프로그램이 커널에게 일을 부탁하는 유일한 통로.
//!
//! 링 3의 프로그램은 화면에 직접 쓸 수도, 키보드 포트를 읽을 수도, 다른 프로세스의
//! 메모리를 볼 수도 없어요. 대신 `int 0x80` 명령으로 커널을 불러요.
//!
//! 왜 int 0x80인가요? x86_64에는 더 빠른 `syscall` 명령이 있어요. 하지만 syscall은
//! 스택을 바꿔 주지 않아서 커널이 첫 명령부터 직접 스택을 갈아타야 하고, 몇 가지 함정도 있어요.
//! int 0x80은 그냥 "소프트웨어 인터럽트"라서 지금까지 만든 인터럽트 장치를 그대로 써요.
//!   - CPU가 TSS의 rsp0(그 프로세스의 커널 스택)로 알아서 갈아타요.
//!   - 돌아갈 주소와 사용자 스택을 인터럽트와 똑같은 모양으로 쌓아 줘요.
//!   - 시스템 호출 안에서 잠들어도(키보드 기다리기 등) 그 스택에 그대로 남아 있다가 깨어나면 이어서 해요.
//! 대신 조금 느려요. README의 "다음에 할 수 있는 것"에 syscall로 바꾸는 이야기를 적어 뒀어요.
//!
//! 약속(호출 규약): rax = 시스템 호출 번호, rdi, rsi, rdx, r10, r8 = 인자 1~5(5번째는 6단계에서 추가),
//! 돌아올 때 rax = 결과. 0 이상이면 성공, 음수면 오류 번호(-SysError)예요.
//! 다른 레지스터는 모두 그대로 돌려놔요.
//!
//! 가장 중요한 규칙: 사용자가 넘긴 주소는 절대 믿지 않아요. 커널은 모든 메모리를 볼 수 있으니,
//! 확인 없이 "이 주소에 써 줘"를 들어주면 사용자가 커널에게 커널 메모리를 대신 망가뜨려 달라고
//! 부탁할 수 있어요. 그래서 모든 포인터가 사용자 공간 안이고 실제로 매핑돼 있는지 먼저 봐요.

use crate::{fs, vfs};
use crate::net::{self, tcp, udp, wire};
use crate::memory::{self, PAGE_SIZE, USER_END, USER_START};
use crate::task::{Fd, Handle, OpenFile, MAX_FILES};
use crate::pipe::{Pipe, Progress};
use alloc::sync::Arc;
use crate::{allocator, interrupts, keyboard, pic, port, process, scheduler, console};
use core::arch::global_asm;
use core::sync::atomic::Ordering;

/// 시스템 호출 번호 (user/src/lib.rs와 똑같아야 해요)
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
    // 5단계에서 늘어난 것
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
    // 9단계: 사용자 힙
    pub const SBRK: u64 = 43;
    // (15단계)
    pub const LOCKSTAT: u64 = 44;
}

/// open의 flags 비트
const O_WRITE: u64 = 1;
const O_CREATE: u64 = 2;
const O_TRUNCATE: u64 = 4;
const O_APPEND: u64 = 8;

/// 오류 번호. 숫자는 유닉스의 errno를 흉내 냈어요.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SysError {
    NotFound = 2,
    NoProcess = 3,
    NoChild = 10,
    Io = 5,
    BadExec = 8,
    BadFd = 9,
    NoMemory = 12,
    Fault = 14,
    Busy = 16,
    Exists = 17,
    NotDir = 20,
    IsDir = 21,
    Invalid = 22,
    /// (14단계) W^X: 쓰기와 실행을 한꺼번에 달라고 하면 거절(EACCES)
    Access = 13,
    TooManyFiles = 24,
    NoSpace = 28,
    NoSys = 38,
    NotEmpty = 39,
    // 11단계: 리눅스 프로그램이 기대하는 오류 번호들
    Perm = 1,
    TooBig = 7,
    Again = 11,
    NotTty = 25,
    Spipe = 29,
    Pipe = 32,
    Range = 34,
    NameTooLong = 36,
    CrossDevice = 18,
    // 6단계: 네트워크
    NoDevice = 19,
    AddrInUse = 98,
    NetUnreachable = 101,
    ConnReset = 104,
    NotConnected = 107,
    TimedOut = 110,
    ConnRefused = 111,
    HostUnreachable = 113,
    // 12단계: 시그널과 소켓
    Interrupted = 4,
    NotSock = 88,
    DestAddrRequired = 89,
    MsgSize = 90,
    NoProtoOpt = 92,
    ProtoNoSupport = 93,
    OpNotSupp = 95,
    AfNoSupport = 97,
    AddrNotAvail = 99,
    IsConn = 106,
    Already = 114,
    InProgress = 115,
    // 19단계: 파일 시스템
    FileTooBig = 27,
    ReadOnly = 30,
    TooManyLinks = 31,
    Loop = 40,
    TextBusy = 26,
    // 20단계: AF_UNIX
    NxIo = 6,
    ProtoType = 91,
    // 32단계: mount
    NotBlock = 15,
    // 53단계: vsock
    SockTypeNoSupport = 94,
    Domain = 33,
    // 34단계: System V IPC
    IdRemoved = 43,
    NoMsg = 42,
    // 48단계: 확장 속성, 파일 잠금, ptrace, 잡다한 호환
    Deadlock = 35,
    NoLock = 37,
    NoData = 61,
    Overflow = 75,
    Users = 87,
    // 46단계: AF_UNIX로 건네는 중인 파일이 너무 많음
    TooManyRefs = 109,
}

pub(crate) type SysResult = Result<u64, SysError>;

/// 시스템 호출 입구에서 스택에 쌓은 레지스터들. 아래(낮은 주소)부터 순서대로예요.
/// 끝의 다섯 칸은 CPU가 int 0x80 때 자동으로 쌓은 값이에요(InterruptStackFrame과 같아요).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Registers {
    pub r15: u64, pub r14: u64, pub r13: u64, pub r12: u64, pub r11: u64, pub r10: u64, pub r9: u64, pub r8: u64,
    pub rbp: u64, pub rdi: u64, pub rsi: u64, pub rdx: u64, pub rcx: u64, pub rbx: u64, pub rax: u64,
    pub rip: u64, pub cs: u64, pub rflags: u64, pub rsp: u64, pub ss: u64,
}

// 입구 어셈블리: 레지스터를 모두 쌓고, 그 위치를 Rust 함수에 넘기고, 되돌려 놓고, iretq.
// 정렬 계산: CPU가 쌓은 5칸(40바이트) + 우리가 쌓는 15칸(120바이트) = 160바이트라서
// call 직전에 스택이 16바이트 경계에 맞아요(호출 규약이 요구해요).
global_asm!(
    ".global syscall_entry",
    "syscall_entry:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",           // 사용자가 방향 플래그를 켜 두었어도 Rust 코드는 꺼져 있다고 가정해요.
    "mov rdi, rsp",  // 첫 인자 = 쌓은 레지스터들의 주소
    "call {dispatch}",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    dispatch = sym dispatch,
);

unsafe extern "C" {
    pub fn syscall_entry();
}

/// 번호를 보고 알맞은 함수를 불러요. 결과는 rax에 넣어 돌려줘요.
/// 인터럽트 게이트로 들어와서 인터럽트는 꺼져 있어요. 그래서 시스템 호출 하나는 도중에
/// 다른 태스크에게 빼앗기지 않아요(스스로 잠드는 경우만 빼고요).
extern "C" fn dispatch(regs: &mut Registers) {
    // (14단계) 큰 커널 잠금. 함수가 끝나면(사용자 모드로 돌아가기 직전) 저절로 풀려요.
    let _bkl = crate::smp::bkl_enter_at(crate::smp::SITE_INT80);
    scheduler::exit_if_dying();
    let (a, b, c, d, e) = (regs.rdi, regs.rsi, regs.rdx, regs.r10, regs.r8);
    // (30단계) 우리 OS 방식 호출도 리눅스 방식과 똑같이 커널 기록에 남겨요(이 입구로 돌아갈 수 없게).
    let pending = audit_before(regs.rax, a, b, c, d);
    // (38단계) 정책 안에서는 이 입구의 몇 가지(읽고 쓰기, 끝내기, 시간 등)만 돼요. 나머지는 리눅스 입구로만.
    let allowed = crate::policy::native_allowed(regs.rax);
    // (48단계) seccomp가 걸린 프로세스는 이 입구를 쓸 수 없어요(거르개는 리눅스 번호만 봐요). SIGSYS로 끝나요.
    if scheduler::current_hot() != 0 {
        crate::compat::native_enter(regs);
    }
    let result = if let Err(e) = allowed { Err(e) } else { match regs.rax {
        // (48단계) 리눅스 쪽의 같은 일(reboot, 디스크 포맷, 주소 설정)처럼 root만
        nr::FORMAT | nr::SHUTDOWN | nr::NET_CONFIG if vfs::cred().euid != 0 => Err(SysError::Perm),
        nr::EXIT => scheduler::exit_current(a as i64),
        nr::WRITE => sys_write(a, b, c),
        nr::READ => sys_read(a, b, c),
        nr::OPEN => sys_open(a, b, c),
        nr::CLOSE => sys_close(a),
        nr::LIST => sys_list(a, b, c, d),
        nr::SPAWN => sys_spawn(a, b, c, d),
        // 7단계까지의 wait(pid): 종료 코드만 돌려줘요. 이제 waitpid(pid)와 같은 일을 해요.
        // (종료 코드 -3과 "그런 프로세스 없음"이 헷갈리지 않게 커널은 -3이라는 종료 코드를 쓰지 않아요.)
        nr::WAIT => scheduler::waitpid(a as i64, false)
            .map(|r| r.map_or(0, |(_, code)| code as u64))
            .map_err(|_| SysError::NoProcess),
        nr::GETPID => Ok(scheduler::current_tgid()),
        nr::SLEEP => {
            // 밀리초 -> 타이머 틱(10 ms). 0이 되지 않게 올림해요.
            let ms_per_tick = 1000 / pic::TIMER_HZ as u64;
            scheduler::sleep(a.div_ceil(ms_per_tick));
            Ok(0)
        }
        nr::PS => sys_ps(a, b),
        nr::KILL => sys_kill(a as i64, b),
        nr::MKDIR => user_path(a, b).and_then(|path| vfs::mkdir(&path, 0o755)).map(|_| 0),
        nr::REMOVE => user_path(a, b).and_then(|path| vfs::remove(&path)).map(|_| 0),
        nr::CHDIR => sys_chdir(a, b),
        nr::GETCWD => sys_getcwd(a, b),
        nr::PANEL => sys_panel(a, b),
        nr::UPTIME => Ok(interrupts::TICKS.load(Ordering::Relaxed) * 1000 / pic::TIMER_HZ as u64),
        nr::SYSINFO => sys_sysinfo(a),
        nr::SYNC => vfs::sync().map(|_| 0),
        nr::STATFS => sys_statfs(a, b, c),
        nr::FORMAT => vfs::format_disk().map(|_| 0),
        nr::SHUTDOWN => sys_shutdown(),
        nr::NET_INFO => sys_net_info(a),
        nr::NET_CONFIG => sys_net_config(a, b, c, d),
        nr::ARP_LIST => sys_arp_list(a, b),
        nr::PING => sys_ping(a, b, c, d),
        nr::UDP_BIND => sys_udp_bind(a),
        nr::UDP_SEND => sys_udp_send(a, b, c, d),
        nr::UDP_RECV => sys_udp_recv(a, b, c, d, e),
        nr::TCP_CONNECT => sys_tcp_connect(a, b, c),
        nr::LSPCI => sys_lspci(a, b),
        nr::NETSTAT => sys_netstat(a, b),
        nr::FORK => sys_fork(regs),
        nr::EXEC => sys_exec(regs, a, b, c, d),
        nr::WAITPID => sys_waitpid(a as i64, b, c),
        nr::DUP => sys_dup(a),
        nr::DUP2 => sys_dup2(a, b),
        nr::PIPE => sys_pipe(a),
        nr::SETPGID => sys_setpgid(a, b),
        // (46단계) 콘솔 세션만, (53단계) 호스트가 시킨 명령은 말고
        nr::SET_FOREGROUND if crate::tty::host_job() || !crate::tty::owns_console() => Err(SysError::Perm),
        nr::SET_FOREGROUND => crate::tty::may_front(a).map(|_| {
            scheduler::set_foreground(a);
            0
        }),
        nr::FD_KIND => sys_fd_kind(a),
        nr::SBRK => sys_sbrk(a),
        nr::LOCKSTAT => sys_lockstat(a, b, c),
        nr::IGNORE_SIGINT => {
            scheduler::with_current(|t| t.ignore_sigint = a != 0);
            Ok(0)
        }
        _ => Err(SysError::NoSys),
    } };
    if let Some(p) = pending {
        crate::audit::finish(p, &result);
    }
    crate::audit::throttle(); // (53단계)
    regs.rax = match result {
        Ok(value) => value,
        Err(e) => (-(e as i64)) as u64,
    };
    // (12단계) 막아 두었다 풀린 시그널 등이 있으면 여기서 처리해요(우리 프로그램은 처리 함수가 없어서 끝내기/무시뿐이에요).
    crate::signal::deliver(regs, None);
}

/// (30단계) 우리 OS 방식 호출 중 파일을 바꾸거나 네트워크에 닿는 것(실행은 process.rs가 적어요)
fn audit_before(number: u64, a: u64, b: u64, c: u64, d: u64) -> Option<crate::audit::Pending> {
    use crate::audit::{field, Pending, Post};
    let ip_text = |ip: u32, port: u64| {
        let ip = wire::u32_to_ip(ip);
        alloc::format!("{}.{}.{}.{}:{}", ip[0], ip[1], ip[2], ip[3], port)
    };
    let mut f = alloc::string::String::new();
    let ev = match number {
        nr::OPEN | nr::MKDIR | nr::REMOVE => {
            if number == nr::OPEN && c & (O_WRITE | O_CREATE | O_TRUNCATE) == 0 {
                return None;
            }
            let path = user_path(a, b).ok()?;
            if crate::linux::audit_skip(&path) {
                return None;
            }
            field(&mut f, "path", &path);
            match number {
                nr::OPEN => {
                    let mut fl = alloc::string::String::new();
                    for (bit, ch) in [(O_WRITE, 'w'), (O_CREATE, 'c'), (O_TRUNCATE, 't'), (O_APPEND, 'a')] {
                        if c & bit != 0 {
                            fl.push(ch);
                        }
                    }
                    field(&mut f, "flags", &fl);
                    "open"
                }
                nr::MKDIR => "mkdir",
                _ => "unlink",
            }
        }
        nr::FORMAT => {
            field(&mut f, "path", "/disk");
            "format"
        }
        nr::TCP_CONNECT => {
            field(&mut f, "proto", "tcp");
            field(&mut f, "addr", &ip_text(a as u32, b));
            "connect"
        }
        nr::UDP_BIND => {
            field(&mut f, "proto", "udp");
            field(&mut f, "addr", &ip_text(0, a));
            "bind"
        }
        nr::UDP_SEND => {
            field(&mut f, "proto", "udp");
            field(&mut f, "addr", &ip_text((d >> 16) as u32, d & 0xffff));
            "sendto"
        }
        nr::PING => {
            field(&mut f, "proto", "icmp");
            field(&mut f, "addr", &ip_text(a as u32, 0));
            "sendto"
        }
        _ => return None,
    };
    let _ = d;
    Some(Pending { ev, fields: f, post: Post::Nothing })
}

// ---------------------------------------------------------------------------
// 사용자 포인터 검사
// ---------------------------------------------------------------------------

/// 한 번에 주고받는 최대 바이트 수. 인터럽트를 끈 채로 너무 오래 복사하지 않게 해요.
pub(crate) const MAX_IO: u64 = 64 * 1024;

/// [ptr, ptr+len)이 전부 사용자 공간 안이고, 지금 주소 공간에 사용자 권한으로 매핑돼 있는지 봐요.
/// write면 쓰기 권한도 봐요. 하나라도 어긋나면 Fault.
pub(crate) fn check_user(ptr: u64, len: u64, write: bool) -> Result<(), SysError> {
    if len == 0 {
        return Ok(());
    }
    let end = ptr.checked_add(len).ok_or(SysError::Fault)?;
    if ptr < USER_START || end > USER_END || len > MAX_IO {
        return Err(SysError::Fault);
    }
    let l4 = memory::current_l4();
    let mut page = ptr & !(PAGE_SIZE - 1);
    while page < end {
        match memory::translate(l4, page) {
            Some(t) if t.user && (t.writable || !write) => {}
            // (8단계) fork 뒤 나눠 쓰는(copy-on-write) 페이지예요. 커널이 대신 써 주기 전에 먼저
            // 자기 것으로 복사해 둬요. 그냥 쓰면 다른 프로세스의 메모리까지 바뀌어 버려요.
            // (15단계) 페이지 테이블을 고치는 일은 아직 큰 커널 잠금 아래에서 해요(잠금 없이 들어온 시스템 호출도요).
            Some(t) if t.user && write && {
                let _bkl = crate::smp::bkl_enter_at(crate::smp::SITE_USERMEM);
                crate::vm::break_cow(l4, page)
            } => {}
            // (11단계) 아직 안 붙인 스택/brk/mmap 페이지면 지금 붙여요(프로그램이 직접 건드린 것처럼).
            None if {
                let _bkl = crate::smp::bkl_enter_at(crate::smp::SITE_USERMEM);
                crate::vm::fault_in(page, write, false)
            } => {}
            _ => return Err(SysError::Fault),
        }
        page += PAGE_SIZE;
    }
    Ok(())
}

/// 사용자 메모리를 읽기 전용 바이트 조각으로 빌려 와요(검사한 뒤에).
/// 지금 CR3가 그 프로세스의 주소 공간이라 사용자 주소를 그대로 읽을 수 있어요.
pub(crate) fn user_bytes<'a>(ptr: u64, len: u64) -> Result<&'a [u8], SysError> {
    check_user(ptr, len, false)?;
    if len == 0 {
        return Ok(&[]);
    }
    Ok(unsafe { core::slice::from_raw_parts(ptr as *const u8, len as usize) })
}

pub(crate) fn user_bytes_mut<'a>(ptr: u64, len: u64) -> Result<&'a mut [u8], SysError> {
    check_user(ptr, len, true)?;
    if len == 0 {
        return Ok(&mut []);
    }
    Ok(unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, len as usize) })
}

/// 기다렸다가 깨어난 다음, 들고 있던 사용자 버퍼에 다시 손대기 전에 불러요. 자는 동안은 큰 커널 잠금을 놓으니,
/// 같은 주소 공간의 다른 스레드가 fork로 그 페이지를 나눠 쓰기로 바꾸거나 munmap으로 떼었을 수 있어요.
/// 그 스레드가 벌써 끝났을 수도 있어서, 지금 스레드가 하나뿐이어도 봐요. 커널 안의 버퍼면 아무것도 안 해요.
pub(crate) fn still_user(buf: &[u8], write: bool) -> Result<(), SysError> {
    let at = buf.as_ptr() as u64;
    if buf.is_empty() || at >= USER_END {
        return Ok(());
    }
    check_user(at, buf.len() as u64, write)
}

fn user_str<'a>(ptr: u64, len: u64) -> Result<&'a str, SysError> {
    if len > 256 {
        return Err(SysError::Invalid);
    }
    core::str::from_utf8(user_bytes(ptr, len)?).map_err(|_| SysError::Invalid)
}

/// 사용자가 준 경로를 지금 디렉터리 기준으로 풀어 절대 경로로 만들어요.
fn user_path(ptr: u64, len: u64) -> Result<alloc::string::String, SysError> {
    let path = user_str(ptr, len)?;
    if path.is_empty() {
        return Err(SysError::Invalid);
    }
    let cwd = crate::vfs::cwd();
    Ok(fs::resolve(&cwd, path))
}

// ---------------------------------------------------------------------------
// 파일과 입출력
// ---------------------------------------------------------------------------

/// 파일 번호가 가리키는 열린 파일. 주의: 돌려받은 Arc를 쥔 채로 잠들지 않아요.
/// 잠든 사이에 이 프로세스가 kill되면 커널 스택이 그냥 버려져서 Arc가 영영 줄지 않거든요.
/// (그러면 파이프가 "아직 열려 있다"고 믿어서 상대가 EOF를 못 받아요.)
pub(crate) fn file(fd: u64) -> Result<Fd, SysError> {
    // (15단계) 스케줄러 락 없이: CPU별로 기억해 둔 "지금 태스크의 파일 표"에서 찾아요.
    let files = scheduler::current_files();
    let found = files.lock().fds.get(fd as usize).cloned().flatten();
    found.ok_or(SysError::BadFd)
}

pub(crate) fn handle(fd: u64) -> Result<Handle, SysError> {
    file(fd).map(|f| f.handle.clone())
}

/// (12단계) 이 번호가 O_NONBLOCK으로 열려 있나요?
pub(crate) fn nonblocking(fd: u64) -> bool {
    file(fd).is_ok_and(|f| f.nonblocking())
}

pub(crate) fn sys_write(fd: u64, ptr: u64, len: u64) -> SysResult {
    write_bytes(fd, user_bytes(ptr, len)?)
}

/// (54단계) O_SYNC·O_DSYNC로 연 파일이면 방금 쓴 것을 디스크까지 보내요.
pub(crate) fn sync_write(flags: u32, file: vfs::FileId) -> Result<(), SysError> {
    if flags & crate::task::O_SYNC != 0 { vfs::fsync(file) } else { Ok(()) }
}

pub(crate) fn write_bytes(fd: u64, bytes: &[u8]) -> SysResult {
    let open = file(fd)?;
    match open.handle.clone() {
        Handle::Console | Handle::Keyboard => {
            drop(open);
            crate::tty::user_write(bytes)
        }
        // (20단계) 가상 터미널: 하인 쪽은 터미널에 쓰기, 주인 쪽은 키보드로 치기
        Handle::PtySlave(t) => {
            let nonblock = open.nonblocking();
            drop(open);
            t.user_write(bytes, nonblock)
        }
        Handle::PtyMaster(t) => {
            drop(open);
            t.master_write(bytes)
        }
        Handle::File { file, writable: true } => {
            drop(open); // 기다리는 동안에는 Arc를 쥐고 있지 않아요.
            // (54단계) 차례를 받은 다음에 자리를 정해요. 그래야 여럿이 한 파일에 이어 써도 서로 덮지 않아요.
            let turn = vfs::begin_write(file)?;
            still_user(bytes, false)?;
            let open = self::file(fd)?;
            if !matches!(open.handle, Handle::File { file: now, writable: true } if now == file) {
                return Err(SysError::BadFd); // 그사이 다른 스레드가 이 번호를 닫았어요.
            }
            // (19단계) O_APPEND로 열었으면 언제나 파일 끝에 붙여 써요(>> 와 로그 파일).
            let flags = open.flags.load(Ordering::Relaxed);
            let append = flags & 0x400 != 0;
            let offset = if append { vfs::size(file)? } else { open.offset.load(Ordering::Relaxed) };
            let ipath = if crate::inotify::active() { Some(open.path.clone()) } else { None };
            drop(open); // 디스크 쓰기 중에 인터럽트가 잠깐 켜져요. Arc를 쥐고 있지 않아요.
            // (33단계) RLIMIT_FSIZE: 한도까지만 써요. 한 바이트도 못 쓰면 SIGXFSZ와 EFBIG.
            let room = crate::rlimit::file_room(offset as u64, bytes.len() as u64)? as usize;
            let n = vfs::write(file, offset, &bytes[..room])?;
            if let Some(p) = ipath {
                crate::inotify::in_parent_real(&p, file, crate::inotify::IN_MODIFY); // (34단계, 43단계: 진짜 경로)
            }
            if let Ok(open) = self::file(fd) {
                open.offset.store(offset + n, Ordering::Relaxed);
            }
            drop(turn);
            sync_write(flags, file)?;
            Ok(n as u64)
        }
        // (8단계) 파이프: 다 넣을 때까지 자리가 나기를 기다리며 넣어요.
        Handle::PipeWrite(_) | Handle::PipeBoth(_) => {
            drop(open);
            pipe_write(fd, bytes)
        }
        Handle::EventFd(_) => {
            drop(open);
            eventfd_write(fd, bytes)
        }
        Handle::Anon(_) => {
            drop(open);
            anon_io(fd, |a| {
                still_user(bytes, false)?;
                a.try_write(bytes)
            })
        }
        // (12단계) 리눅스식 소켓
        Handle::Socket(sock) => {
            let nonblock = open.nonblocking();
            drop(open);
            crate::socket::send(&sock, bytes, 0, nonblock, None)
        }
        // (6단계) TCP: 보내기 버퍼에 다 넣을 때까지(필요하면 ACK를 기다리며) 이어서 넣어요.
        Handle::Tcp { conn } => {
            let mut done = 0;
            while done < bytes.len() {
                done += net::wait_cond_mask(u64::MAX, net::key_bit(conn.id), || match still_user(&bytes[done..], false) {
                    Ok(()) => tcp::send(&conn, &bytes[done..]),
                    Err(e) => Some(Err(e)),
                })?;
            }
            Ok(done as u64)
        }
        _ => Err(SysError::BadFd),
    }
}

pub(crate) fn sys_read(fd: u64, ptr: u64, len: u64) -> SysResult {
    let buf = user_bytes_mut(ptr, len)?;
    let open = file(fd)?;
    let handle = open.handle.clone();
    match handle {
        Handle::Keyboard | Handle::Console => {
            let nonblock = open.nonblocking();
            drop(open);
            crate::undo::tty_read(); // (50단계)
            crate::tty::read(buf, nonblock)
        }
        Handle::PtySlave(t) => {
            let nonblock = open.nonblocking();
            drop(open);
            crate::undo::tty_read(); // (50단계)
            t.read(buf, nonblock)
        }
        Handle::PtyMaster(t) => {
            let nonblock = open.nonblocking();
            drop(open);
            t.master_read(buf, nonblock)
        }
        Handle::File { file, .. } => {
            if !open.readable() {
                return Err(SysError::BadFd); // (48단계) O_WRONLY, O_PATH
            }
            let offset = open.offset.load(Ordering::Relaxed);
            drop(open);
            let n = vfs::read(file, offset, buf)?;
            if let Ok(open) = self::file(fd) {
                open.offset.store(offset + n, Ordering::Relaxed);
            }
            Ok(n as u64)
        }
        // (8단계) 파이프: 데이터가 올 때까지 기다려요. 쓰는 쪽이 모두 닫히면 0(파일 끝).
        Handle::PipeRead(_) | Handle::PipeBoth(_) => {
            drop(open);
            pipe_read(fd, buf)
        }
        Handle::PipeWrite(_) | Handle::Epoll(_) => Err(SysError::BadFd),
        // (28단계) eventfd: 8바이트 숫자 하나
        Handle::EventFd(_) => {
            drop(open);
            eventfd_read(fd, buf)
        }
        // (34단계) timerfd, signalfd, inotify
        Handle::Anon(_) => {
            drop(open);
            anon_io(fd, |a| {
                still_user(buf, true)?;
                a.try_read(buf)
            })
        }
        Handle::Dir { .. } => Err(SysError::IsDir),
        Handle::Null => Ok(0),
        Handle::Socket(sock) => {
            let nonblock = open.nonblocking();
            drop(open);
            crate::socket::recv(&sock, buf, 0, nonblock).map(|r| r.0)
        }
        // (6단계) TCP: 데이터가 올 때까지 기다려요. 상대가 끊으면 0(파일 끝처럼).
        Handle::Tcp { conn } => net::wait_cond_mask(u64::MAX, net::key_bit(conn.id), || match still_user(buf, true) {
            Ok(()) => tcp::recv(&conn, buf),
            Err(e) => Some(Err(e)),
        })
        .map(|n| n as u64),
        // (6단계) UDP를 read로 읽으면 다음 데이터그램의 내용만 줘요(보낸 곳은 버려요).
        Handle::Udp { id } => net::wait_until(u64::MAX, |stack| udp::take(stack, id)).and_then(|d| {
            still_user(buf, true)?;
            let n = d.data.len().min(buf.len());
            buf[..n].copy_from_slice(&d.data[..n]);
            Ok(n as u64)
        }),
    }
}

/// 터미널에서 읽기. (19단계) 줄 규칙(ICANON, VMIN ...)은 tty.rs가 termios대로 해요.
pub(crate) fn keyboard_read(buf: &mut [u8]) -> SysResult {
    crate::tty::read(buf, false)
}

fn sys_open(ptr: u64, len: u64, flags: u64) -> SysResult {
    let path = user_path(ptr, len)?;
    let writable = flags & O_WRITE != 0;
    // 경로가 /disk로 시작하면 디스크, 아니면 램디스크. 어느 쪽인지는 vfs가 정해요.
    let perm = if flags & 16 != 0 { 0o755 } else { 0o644 };
    let file = if flags & O_CREATE != 0 { match vfs::create(&path, perm) { Ok(f) => f, Err(SysError::Exists) => vfs::lookup(&path)?, Err(e) => return Err(e) } } else { vfs::lookup(&path)? };
    let m = vfs::meta(file)?;
    if m.is_dir() {
        return Err(SysError::IsDir);
    }
    // (48단계) 리눅스 쪽 open과 똑같이 파일 권한을 물어요.
    if !vfs::permitted(&m, &vfs::cred(), if writable { vfs::R_OK | vfs::W_OK } else { vfs::R_OK }) {
        return Err(SysError::Access);
    }
    if writable && flags & O_TRUNCATE != 0 {
        vfs::truncate(file)?;
    }
    let offset = if flags & O_APPEND != 0 { vfs::size(file)? } else { 0 };
    let open = OpenFile::with_offset(Handle::File { file, writable }, offset);
    if flags & O_APPEND != 0 {
        open.flags.store(0x400, Ordering::Relaxed);
    }
    alloc_fd(open)
}

/// 비어 있는 가장 작은 파일 번호에 열린 파일을 넣어요.
/// 실패하면 그 열린 파일은 스케줄러 락 "밖에서" 버려져요(OpenFile::drop이 락을 잡을 수 있어서요).
pub(crate) fn alloc_fd(open: Fd) -> SysResult {
    alloc_fd_from(open, 0)
}

/// (11단계) min 이상에서 비어 있는 가장 작은 번호 (fcntl F_DUPFD가 써요)
pub(crate) fn alloc_fd_from(open: Fd, min: usize) -> SysResult {
    if min >= MAX_FILES {
        return Err(SysError::Invalid);
    }
    let result = scheduler::with_current(|t| {
        // (33단계) RLIMIT_NOFILE: 이 번호 이상은 주지 않아요.
        let limit = (t.rlimits[crate::rlimit::NOFILE].cur.min(MAX_FILES as u64)) as usize;
        if min >= limit {
            return Err(open);
        }
        let mut table = t.files.lock();
        if table.fds.len() < min {
            table.fds.resize(min, None);
        }
        // 비어 있는 가장 작은 번호를 줘요.
        let fd = match table.fds.iter().skip(min).position(|f| f.is_none()) {
            Some(free) if free + min < limit => free + min,
            Some(_) => return Err(open),
            None if table.fds.len() < limit => {
                table.fds.push(None);
                table.fds.len() - 1
            }
            None => return Err(open),
        };
        table.fds[fd] = Some(open);
        table.set_cloexec(fd, false); // (11단계) 새 번호는 "exec 때 닫기" 표시 없이 시작해요.
        Ok(fd as u64)
    });
    result.map_err(|open| {
        drop(open);
        SysError::TooManyFiles
    })
}

/// close: 번호를 비워요. 그 열린 파일을 가리키는 번호가 더 없으면 진짜로 닫혀요(OpenFile::drop).
/// (소켓이면 네트워크 스택에 알리고, 파이프면 상대를 깨워요.)
pub(crate) fn sys_close(fd: u64) -> SysResult {
    let closed = scheduler::with_current(|t| {
        let mut table = t.files.lock();
        let taken = table.fds.get_mut(fd as usize).and_then(|slot| slot.take());
        if taken.is_some() {
            table.set_cloexec(fd as usize, false);
        }
        taken.ok_or(SysError::BadFd)
    })?;
    crate::fsmisc::fd_closed(Some(&closed)); // (48단계) fcntl 잠금
    drop(closed); // 스케줄러 락을 놓은 뒤에 버려요.
    Ok(0)
}

/// 디렉터리 목록 한 칸(사용자 라이브러리의 DirEntry와 모양이 같아요). 40바이트.
#[repr(C)]
struct DirEntry {
    size: u64,
    is_dir: u8,
    name_len: u8,
    name: [u8; LIST_NAME],
}

/// 우리 OS 프로그램(ulib)이 아는 이름 칸 크기. (19단계) 이름은 255바이트까지 되지만 이 옛 호출은 30바이트까지만 보여 줘요.
const LIST_NAME: usize = 30;

/// list(경로, 경로 길이, 결과 배열, 배열 칸 수): 항목을 배열에 채우고 전체 항목 수를 돌려줘요.
/// 배열이 모자라면 앞에서부터 들어가는 만큼만 채워요.
fn sys_list(ptr: u64, len: u64, out: u64, max: u64) -> SysResult {
    let path = user_path(ptr, len)?;
    let size = core::mem::size_of::<DirEntry>() as u64;
    let buf = user_bytes_mut(out, max.checked_mul(size).ok_or(SysError::Fault)?)?;
    if !vfs::permitted(&vfs::meta(vfs::lookup(&path)?)?, &vfs::cred(), vfs::R_OK) {
        return Err(SysError::Access); // (48단계)
    }
    let entries = vfs::list(&path)?;
    for (i, e) in entries.iter().take(max as usize).enumerate() {
        let mut name = [0u8; LIST_NAME];
        let n = e.name.len().min(LIST_NAME);
        name[..n].copy_from_slice(&e.name.as_bytes()[..n]);
        let entry = DirEntry { size: e.size as u64, is_dir: e.is_dir as u8, name_len: n as u8, name };
        let dst = buf[i * size as usize..].as_mut_ptr() as *mut DirEntry;
        unsafe { dst.write_unaligned(entry) };
    }
    Ok(entries.len() as u64)
}

fn sys_chdir(ptr: u64, len: u64) -> SysResult {
    let path = user_path(ptr, len)?;
    crate::linuxfs::chdir(&path)
}

fn sys_getcwd(ptr: u64, len: u64) -> SysResult {
    let buf = user_bytes_mut(ptr, len)?;
    let cwd = crate::vfs::cwd();
    if matches!(crate::vfs::walk(&cwd, false), Err(SysError::NotFound | SysError::NotDir)) {
        return Err(SysError::NotFound); // 지금 디렉터리가 지워졌어요.
    }
    if cwd.len() > buf.len() {
        return Err(SysError::Invalid);
    }
    buf[..cwd.len()].copy_from_slice(cwd.as_bytes());
    Ok(cwd.len() as u64)
}

// ---------------------------------------------------------------------------
// 프로세스
// ---------------------------------------------------------------------------

fn sys_spawn(path_ptr: u64, path_len: u64, args_ptr: u64, args_len: u64) -> SysResult {
    let path = user_str(path_ptr, path_len)?;
    let args = user_str(args_ptr, args_len)?;
    nproc_room()?;
    let cwd = crate::vfs::cwd();
    process::spawn(&cwd, path, args)
}

/// kill(대상, 시그널): 대상 > 0이면 그 프로세스, 대상 < 0이면 그 번호의 프로세스 그룹 전체.
/// 시그널 0은 7단계 프로그램과 맞추려고 SIGKILL로 봐요(7단계의 kill은 인자가 하나였어요).
pub(crate) fn sys_kill(target: i64, sig: u64) -> SysResult {
    if target == 0 {
        return Err(SysError::Invalid);
    }
    let sig = if sig == 0 { scheduler::SIGKILL } else { sig };
    // (46단계) 리눅스 방식 kill과 같은 규칙: 보낼 수 있는 상대(같은 사용자, 또는 root)에게만
    let r = scheduler::signal_user(target, sig)?;
    let (count, me) = (r.matched, r.current_terminated);
    if sig == scheduler::SIGKILL && target > 0 && count > 0 {
        console::kernel_message(format_args!("process #{} was killed", target));
    }
    if me {
        // 자기 자신(이나 자기 그룹)에게 보냈어요. 지금 끝내요.
        // 종료 코드는 -시그널 번호예요(SIGINT -2, SIGKILL -9, SIGTERM -15).
        scheduler::exit_current(-(sig as i64));
    }
    Ok(count as u64)
}

// ---------------------------------------------------------------------------
// (8단계) fork, exec, waitpid
// ---------------------------------------------------------------------------

/// fork: 지금 프로세스를 통째로 복제해요. 부모에게는 자식 번호, 자식에게는 0을 돌려줘요.
///
/// "한 번 불렀는데 두 번 돌아오는" 함수예요. 어떻게?
///   - 부모: 평소처럼 이 함수가 끝나면 dispatch가 rax에 자식 번호를 넣고 iretq로 돌아가요.
///   - 자식: 새 커널 스택에서 fork_child_start가 돌아요. 부모가 int 0x80 할 때 쌓은 레지스터를
///           그대로 복사해 두었다가(rax만 0으로 바꿔서) 꺼내고 iretq해요. 그러면 자식은
///           부모와 똑같은 주소의 똑같은 명령 다음에서, 똑같은 레지스터로 "fork가 0을 돌려줬다"고 보고 이어서 돌아요.
///
/// 주소 공간은 copy-on-write로 복제해요(memory.rs). 파일 디스크립터 표는 Arc를 복제해서
/// 부모와 자식이 같은 열린 파일을 가리켜요(파일 위치도 같이 써요).
fn sys_fork(regs: &Registers) -> SysResult {
    fork_with(regs, None, None)
}

/// (33단계) RLIMIT_NPROC: root가 아니면 이 사용자의 프로세스(와 스레드) 수를 넘게 만들 수 없어요.
fn nproc_room() -> Result<(), SysError> {
    let (uid, euid, nproc) = scheduler::with_current(|t| (t.cred.uid, t.cred.euid, t.rlimits[crate::rlimit::NPROC].cur));
    if uid != 0 && euid != 0 && nproc != crate::rlimit::INFINITY && scheduler::processes_of(uid) as u64 >= nproc {
        return Err(SysError::Again);
    }
    // (46단계) 프로세스 수백 개가 메모리를 다 쓰기 전에 거절해요. 커널이 일할 몫과 root가 정리하러 들어올 몫을 남겨요.
    // 남길 몫은 메모리 크기에 맞춰요(root는 0.4%). 보통 사용자는 프로세스가 많을수록 더 남겨서(8개부터 하나에 128 KB씩, 많아야 8 MB), 몇 개 안 쓰는 사용자는
    // 메모리가 거의 찼어도 명령을 켤 수 있고 포크 폭탄은 먼저 막혀요. 전에는 언제나 8 MB라서, 48 MB 기계에서는 프로그램 하나만 커도 아무것도 안 켜졌어요.
    let root = uid == 0 || euid == 0;
    let total = (memory::frame_stats().1 / PAGE_SIZE) as usize;
    let base = (total / 256).clamp(64, 256);
    let many = if root { 0 } else { scheduler::processes_of(uid) };
    let floor = if root { base } else { (base + many.saturating_sub(8) * 32).min(2048) };
    if !crate::oom::fork_room(floor, many > 64) {
        return Err(SysError::NoMemory);
    }
    // (46단계) 온 기계의 태스크 자리. 메모리가 모자란 것과 달리 EAGAIN이에요(리눅스의 threads-max와 같아요).
    if !crate::kstack::has_room(root) {
        return Err(SysError::Again);
    }
    Ok(())
}

/// (11단계) fork의 몸통. 리눅스의 clone(자식 스택을 따로 주는 posix_spawn/vfork 방식)도 이걸 써요.
/// child_stack이 있으면 자식은 그 스택에서 돌아가고, tls가 있으면 자식의 FS 기준 주소가 그 값이 돼요.
pub fn fork_with(regs: &Registers, child_stack: Option<u64>, tls: Option<u64>) -> SysResult {
    fork_setup(regs, child_stack, tls, &mut |_, _| {})
}

/// (48단계) setup(자식, 부모)은 자식이 돌기 전에 스케줄러 락 안에서 한 번 불려요(clone3의 나머지 설정, pidfd.rs).
pub fn fork_setup(regs: &Registers, child_stack: Option<u64>, tls: Option<u64>, setup: &mut dyn FnMut(&mut crate::task::Task, &crate::task::Task)) -> SysResult {
    nproc_room()?;
    if tls.is_some_and(|t| t >= USER_END) {
        return Err(SysError::Perm); // (48단계) arch_prctl(ARCH_SET_FS)와 같은 규칙
    }
    let parent_l4 = scheduler::with_current(|t| t.user.as_ref().map(|u| u.l4)).ok_or(SysError::Invalid)?;
    // (33단계) 프레임이 모자라면 리눅스처럼 OOM 처리를 불러요. 막 끝난 프로세스의 메모리가 아직
    // 정리되기 전이면 잠깐 기다렸다 다시 해 봐요(기다리는 셸이 그 사이에 fork하다 실패하지 않게요).
    let mut tries = 0u32;
    let (child_l4, pages) = loop {
        match memory::fork_address_space(parent_l4) {
            Some(x) => break x,
            None => {
                tries += 1;
                if tries > crate::oom::PATIENCE {
                    return Err(SysError::NoMemory);
                }
                crate::oom::out_of_memory(tries);
            }
        }
    };

    let mut child_regs = *regs;
    child_regs.rax = 0; // 자식이 받는 fork의 결과
    if let Some(sp) = child_stack {
        child_regs.rsp = sp;
    }
    let boxed = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(child_regs)) as usize;
    // (11단계) 부모가 지금 CPU에 들고 있는 부동소수점/SSE 값을 자식에게 그대로 줘요.
    let mut fpu = crate::task::FpuState::initial();
    crate::task::save_fpu(&mut fpu);

    let pid = scheduler::add_child(|id, parent| {
        let mut user = parent.user.as_ref()?.forked(child_l4);
        if let Some(tls) = tls {
            user.fs_base = tls;
        }
        // (13단계) 자식의 부모는 "프로세스"예요(스레드가 fork해도).
        let mut child = crate::task::Task::new_kernel(id, &parent.name, parent.tgid, fork_child_start, boxed)?;
        child.user = Some(user);
        // 파일 디스크립터 표는 복사본(칸마다 Arc 복제: 같은 열린 파일을 가리켜요. cloexec 표시도 같이요).
        child.files = crate::task::new_files_from(parent.files.lock().clone());
        child.cwd = parent.cwd.clone();
        child.pgid = parent.pgid;
        child.ignore_sigint = parent.ignore_sigint;
        child.sigactions = parent.sigactions;
        child.sigmask = parent.sigmask;
        // (19단계) 사용자, 세션, 실행 정보도 물려받아요.
        child.cred = parent.cred.clone();
        child.cred.undo = crate::undo::forked_from(parent); // (50단계)
        child.sid = parent.sid;
        child.ctty = parent.ctty.clone();
        child.cmdline = parent.cmdline.clone();
        child.exe = parent.exe.clone();
        child.nice = parent.nice;
        child.rlimits = parent.rlimits;
        child.oom_score_adj = parent.oom_score_adj;
        child.x = parent.x.inherited(false); // (48단계)
        // (12단계) 기다리던 시그널과 alarm은 물려주지 않고, sigaltstack은 물려줘요(리눅스와 같아요).
        child.altstack = parent.altstack;
        child.fpu = fpu;
        setup(&mut child, parent);
        Some(child)
    });
    match pid {
        Some(pid) => {
            crate::sysvipc::forked(scheduler::current_tgid(), pid); // (34단계) SysV 공유 메모리도 붙은 채로
            crate::serial_println_limited!("[proc] fork: #{} -> #{}, 나눠 쓰는 사용자 페이지 {}개", scheduler::current_id(), pid, pages);
            Ok(pid)
        }
        None => {
            // 커널 스택이 모자랐어요. 만든 것을 되돌려요.
            drop(unsafe { alloc::boxed::Box::from_raw(boxed as *mut Registers) });
            memory::free_address_space(child_l4);
            Err(SysError::NoMemory)
        }
    }
}

/// (13단계) 같은 프로세스 안에 새 스레드를 만들어요(clone에 CLONE_THREAD). 새 스레드의 번호(tid)를 돌려줘요.
///
/// fork와 다른 점: 주소 공간을 복제하지 않고 같은 L4와 같은 장부(Mm)를 함께 써요. 파일 표는 CLONE_FILES면
/// 함께 쓰고(pthread는 언제나 그래요), 아니면 복사해요. 프로세스 번호(tgid)와 부모는 만든 스레드와 같아요.
/// 새 스레드는 newsp 스택에서, 부모와 같은 레지스터로 syscall 다음 명령부터 rax = 0을 받고 시작해요.
pub fn clone_thread(regs: &Registers, flags: u64, stack: u64, ptid: u64, ctid: u64, tls: Option<u64>) -> SysResult {
    use crate::linux::{CLONE_CHILD_CLEARTID, CLONE_CHILD_SETTID, CLONE_PARENT_SETTID};
    const CLONE_FILES: u64 = 0x400;
    if tls.is_some_and(|t| t >= USER_END) {
        return Err(SysError::Perm); // (48단계) arch_prctl(ARCH_SET_FS)와 같은 규칙
    }
    nproc_room()?;
    let mut child_regs = *regs;
    child_regs.rax = 0;
    child_regs.rsp = stack;
    let boxed = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(child_regs)) as usize;
    let mut fpu = crate::task::FpuState::initial();
    crate::task::save_fpu(&mut fpu);
    // 새 스레드가 돌기 전에 ptid/ctid에 번호를 적어야 해요(새 스레드가 곧바로 자기 번호를 읽을 수 있어요).
    // 그래서 만들기와 적기를 인터럽트를 끈 채로 한 번에 해요.
    let tid = crate::interrupts::without_interrupts(|| {
    let tid = scheduler::add_child(|id, parent| {
        let fs_base = tls.unwrap_or(parent.user.as_ref()?.fs_base);
        let user = parent.user.as_ref()?.thread(fs_base);
        let mut child = crate::task::Task::new_kernel(id, &parent.name, parent.parent, fork_child_start, boxed)?;
        child.tgid = parent.tgid;
        child.user = Some(user);
        child.files = if flags & CLONE_FILES != 0 {
            parent.files.clone()
        } else {
            crate::task::new_files_from(parent.files.lock().clone())
        };
        child.cwd = parent.cwd.clone();
        child.pgid = parent.pgid;
        child.ignore_sigint = parent.ignore_sigint;
        child.sigactions = parent.sigactions;
        child.sigmask = parent.sigmask;
        // (19단계) 사용자, 세션, 실행 정보도 물려받아요.
        child.cred = parent.cred.clone();
        child.sid = parent.sid;
        child.ctty = parent.ctty.clone();
        child.cmdline = parent.cmdline.clone();
        child.exe = parent.exe.clone();
        child.nice = parent.nice;
        child.rlimits = parent.rlimits;
        child.oom_score_adj = parent.oom_score_adj;
        child.x = parent.x.inherited(true); // (48단계)
        child.fpu = fpu;
        if flags & CLONE_CHILD_CLEARTID != 0 {
            child.clear_child_tid = ctid;
        }
        Some(child)
    })?;
    // 주소 공간이 같으니 어느 스레드에서 적어도 같은 곳이에요.
    if flags & CLONE_PARENT_SETTID != 0 && ptid != 0 {
        let _ = crate::linux::write_user(ptid, &(tid as u32).to_le_bytes());
    }
    if flags & CLONE_CHILD_SETTID != 0 && ctid != 0 {
        let _ = crate::linux::write_user(ctid, &(tid as u32).to_le_bytes());
    }
    Some(tid)
    });
    let Some(tid) = tid else {
        drop(unsafe { alloc::boxed::Box::from_raw(boxed as *mut Registers) });
        return Err(SysError::NoMemory);
    };
    crate::serial_println_limited!("[proc] 스레드: #{} 프로세스에 새 스레드 #{}", scheduler::current_tgid(), tid);
    Ok(tid)
}

/// fork로 생긴 자식이 처음 실행하는 커널 함수. arg는 부모의 레지스터 복사본(Box)이에요.
/// 그 값을 자기 커널 스택에 놓고, syscall_entry의 끝부분과 똑같이 꺼내서 iretq해요.
fn fork_child_start(arg: usize) {
    let mut regs: Registers = *unsafe { alloc::boxed::Box::from_raw(arg as *mut Registers) };
    // (13단계) 처음 돌기도 전에 프로세스가 끝나는 중이 됐으면(exit_group) 사용자 모드로 가지 않고 끝나요.
    scheduler::exit_if_dying();
    crate::pidfd::child_start(); // (48단계) CLONE_CHILD_SETTID
    unsafe { core::arch::asm!("cli", options(nomem, nostack)) };
    // (48단계) 추적자가 fork를 따라오는 중이면(PTRACE_O_TRACEFORK) 첫 명령을 하기 전에 멈춰요.
    if scheduler::current_hot() != 0 {
        crate::ptrace::child_start(&mut regs);
    }
    // (14단계) 사용자 모드로 가니 큰 커널 잠금을 내놔요.
    crate::smp::bkl_release_all();
    unsafe {
        core::arch::asm!(
            "cli",          // iretq까지 인터럽트가 끼어들면 안 돼요(rsp를 직접 옮기니까요).
            "mov rsp, {}",  // 스택을 레지스터 복사본의 맨 앞(r15)으로 옮겨요.
            "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
            "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
            "iretq",        // rip, cs, rflags, rsp, ss: 부모가 int 0x80을 부른 바로 다음으로
            in(reg) &regs as *const Registers,
            options(noreturn),
        );
    }
}

/// exec(경로, 경로 길이, 인자, 인자 길이): 지금 프로세스를 새 프로그램으로 바꿔요.
/// 성공하면 돌아오지 않아요(정확히는, 새 프로그램의 시작 주소로 "돌아가요").
fn sys_exec(regs: &mut Registers, path_ptr: u64, path_len: u64, args_ptr: u64, args_len: u64) -> SysResult {
    // 인자는 옛 주소 공간에 있어요. 주소 공간을 바꾸기 전에 커널로 복사해 둬요.
    let path = alloc::string::String::from(user_str(path_ptr, path_len)?);
    let args = alloc::string::String::from(user_str(args_ptr, args_len)?);
    let cwd = crate::vfs::cwd();
    let image = process::exec(&cwd, &path, process::Args::from_line(&path, &args))?;
    set_new_image(regs, &image);
    Ok(0)
}

/// exec가 끝난 뒤: 시스템 호출에서 돌아갈 때 새 프로그램의 시작점으로 가게 레지스터를 바꿔요.
pub fn set_new_image(regs: &mut Registers, image: &process::NewImage) {
    // 시스템 호출에서 돌아갈 때 iretq가 꺼낼 값들을 새 프로그램의 시작점으로 바꿔요.
    // 레지스터는 모두 0으로: 옛 프로그램의 값이 새 프로그램에 새어 들어가지 않게요.
    *regs = Registers {
        r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
        rbp: 0, rdi: image.arg_ptr, rsi: image.arg_len, rdx: 0, rcx: 0, rbx: 0, rax: 0,
        rip: image.entry, cs: crate::gdt::USER_CODE as u64, rflags: 0x202, rsp: image.stack_pointer, ss: crate::gdt::USER_DATA as u64,
    };
}

/// waitpid(pid, 종료 코드를 적을 주소, 옵션): 끝난 자식의 번호를 돌려줘요.
/// pid가 -1이면 자식 아무나. 옵션 1(WNOHANG)이면 기다리지 않고, 끝난 자식이 없으면 0.
pub(crate) fn sys_waitpid(pid: i64, status_out: u64, options: u64) -> SysResult {
    if status_out != 0 {
        check_user(status_out, 8, true)?;
    }
    if pid == 0 || pid < -1 {
        return Err(SysError::Invalid);
    }
    match scheduler::waitpid(pid, options & 1 != 0)? {
        Some((pid, code)) => {
            if status_out != 0 {
                // 잠든 사이에 주소 공간이 바뀌진 않았지만(우리가 exec하지 않았으니), 한 번 더 확인해요.
                check_user(status_out, 8, true)?;
                unsafe { (status_out as *mut i64).write_unaligned(code) };
            }
            Ok(pid)
        }
        None => Ok(0),
    }
}

// ---------------------------------------------------------------------------
// (8단계) 파일 디스크립터 복제와 파이프
// ---------------------------------------------------------------------------

/// dup(fd): 같은 열린 파일을 가리키는 새 번호(비어 있는 가장 작은 번호)를 만들어요.
pub(crate) fn sys_dup(fd: u64) -> SysResult {
    alloc_fd(file(fd)?)
}

/// dup2(old, new): new 번호가 old와 같은 열린 파일을 가리키게 해요. new가 열려 있었으면 먼저 닫아요.
/// 셸이 리다이렉션과 파이프에 써요: dup2(파이프의 쓰는 쪽, 1) 하면 표준 출력이 파이프로 가요.
pub(crate) fn sys_dup2(old: u64, new: u64) -> SysResult {
    if new as usize >= MAX_FILES || new >= crate::rlimit::current(crate::rlimit::NOFILE) {
        return Err(SysError::BadFd);
    }
    let open = file(old)?;
    if old == new {
        return Ok(new);
    }
    let replaced = scheduler::with_current(|t| {
        let mut table = t.files.lock();
        if table.fds.len() <= new as usize {
            table.fds.resize(new as usize + 1, None);
        }
        table.set_cloexec(new as usize, false);
        table.fds[new as usize].replace(open)
    });
    crate::fsmisc::fd_closed(replaced.as_ref()); // (48단계) fcntl 잠금
    drop(replaced); // 원래 있던 것은 락 밖에서 닫아요.
    Ok(new)
}

/// pipe(결과 주소): 파이프를 만들어 [읽는 쪽 번호, 쓰는 쪽 번호]를 u64 두 칸에 적어요.
/// (11단계) 파이프를 만들어 (읽는 쪽, 쓰는 쪽) 번호를 돌려줘요.
pub(crate) fn make_pipe() -> Result<(u64, u64), SysError> {
    let pipe = Arc::new(Pipe::new());
    let read_fd = alloc_fd(OpenFile::new(Handle::PipeRead(pipe.clone())))?;
    match alloc_fd(OpenFile::new(Handle::PipeWrite(pipe))) {
        Ok(fd) => Ok((read_fd, fd)),
        Err(e) => {
            let _ = sys_close(read_fd);
            Err(e)
        }
    }
}

fn sys_pipe(out: u64) -> SysResult {
    check_user(out, 16, true)?;
    let pipe = Arc::new(Pipe::new());
    let read_fd = alloc_fd(OpenFile::new(Handle::PipeRead(pipe.clone())))?;
    let write_fd = match alloc_fd(OpenFile::new(Handle::PipeWrite(pipe))) {
        Ok(fd) => fd,
        Err(e) => {
            let _ = sys_close(read_fd);
            return Err(e);
        }
    };
    unsafe { (out as *mut [u64; 2]).write_unaligned([read_fd, write_fd]) };
    Ok(0)
}

/// 파이프에서 읽어요. 비어 있으면 잠들었다가 다시 봐요.
/// 잠들 때는 파이프의 Arc를 쥐고 있지 않아요(file() 설명 참고). 깨어나면 번호로 다시 찾아요.
pub(crate) fn pipe_read(fd: u64, buf: &mut [u8]) -> SysResult {
    if buf.is_empty() {
        return Ok(0);
    }
    loop {
        let seq = scheduler::poll_seq();
        let (progress, id) = match handle(fd)? {
            Handle::PipeRead(pipe) | Handle::PipeBoth(pipe) => (pipe.try_read(buf), pipe.id),
            _ => return Err(SysError::BadFd),
        };
        match progress {
            Progress::Done(n) => return Ok(n as u64),
            _ if scheduler::signal_pending() => return Err(SysError::Interrupted),
            _ if nonblocking(fd) => return Err(SysError::Again),
            _ => scheduler::wait_for_pipe(id, seq),
        }
        still_user(buf, true)?;
    }
}

/// (28단계) eventfd 읽기: 8바이트보다 작으면 EINVAL. 카운터가 0이면 잠들었다가 다시 봐요.
pub(crate) fn eventfd_read(fd: u64, buf: &mut [u8]) -> SysResult {
    if buf.len() < 8 {
        return Err(SysError::Invalid);
    }
    loop {
        let seq = scheduler::poll_seq();
        let (progress, id) = match handle(fd)? {
            Handle::EventFd(ev) => (ev.try_read(), ev.id),
            _ => return Err(SysError::BadFd),
        };
        match progress {
            crate::eventfd::Try::Done(v) => {
                buf[..8].copy_from_slice(&v.to_le_bytes());
                return Ok(8);
            }
            _ if scheduler::signal_pending() => return Err(SysError::Interrupted),
            _ if nonblocking(fd) => return Err(SysError::Again),
            _ => scheduler::wait_for_pipe(id, seq),
        }
        still_user(buf, true)?;
    }
}

/// (28단계) eventfd 쓰기: 8바이트 숫자를 카운터에 더해요. 0xffff_ffff_ffff_ffff는 EINVAL,
/// 넘칠 것 같으면 누가 읽어 갈 때까지 기다려요.
pub(crate) fn eventfd_write(fd: u64, bytes: &[u8]) -> SysResult {
    if bytes.len() < 8 {
        return Err(SysError::Invalid);
    }
    let n = u64::from_le_bytes(bytes[..8].try_into().unwrap());
    if n == u64::MAX {
        return Err(SysError::Invalid);
    }
    loop {
        let seq = scheduler::poll_seq();
        let (progress, id) = match handle(fd)? {
            Handle::EventFd(ev) => (ev.try_write(n), ev.id),
            _ => return Err(SysError::BadFd),
        };
        match progress {
            crate::eventfd::Try::Done(_) => return Ok(8),
            _ if scheduler::signal_pending() => return Err(SysError::Interrupted),
            _ if nonblocking(fd) => return Err(SysError::Again),
            _ => scheduler::wait_for_pipe(id, seq),
        }
    }
}

/// (34단계) 이름 없는 파일 번호(timerfd, signalfd, inotify)를 읽거나 써요. 지금 할 게 없으면 잠들었다가 다시 봐요.
pub(crate) fn anon_io(fd: u64, mut op: impl FnMut(&dyn crate::anonfd::AnonFile) -> Result<Option<usize>, SysError>) -> SysResult {
    loop {
        let seq = scheduler::poll_seq();
        let a = match handle(fd)? {
            Handle::Anon(a) => a,
            _ => return Err(SysError::BadFd),
        };
        match op(a.as_ref())? {
            Some(n) => return Ok(n as u64),
            None if scheduler::signal_pending() => return Err(SysError::Interrupted),
            None if nonblocking(fd) => return Err(SysError::Again),
            None => scheduler::wait_for_pipe(a.wait_id(), seq),
        }
    }
}

/// 파이프에 써요. 다 넣을 때까지 자리가 나기를 기다려요.
/// 읽는 쪽이 없으면 이 프로세스를 끝내요(유닉스의 SIGPIPE와 같은 기본 동작).
pub(crate) fn pipe_write(fd: u64, bytes: &[u8]) -> SysResult {
    let mut done = 0;
    while done < bytes.len() {
        let seq = scheduler::poll_seq();
        let (progress, id) = match handle(fd)? {
            Handle::PipeWrite(pipe) | Handle::PipeBoth(pipe) => (pipe.try_write(&bytes[done..]), pipe.id),
            _ => return Err(SysError::BadFd),
        };
        match progress {
            Progress::Done(n) => done += n,
            Progress::WouldBlock if scheduler::signal_pending() || nonblocking(fd) => {
                return if done > 0 { Ok(done as u64) } else if nonblocking(fd) { Err(SysError::Again) } else { Err(SysError::Interrupted) };
            }
            Progress::WouldBlock => {
                scheduler::wait_for_pipe(id, seq);
                if let Err(e) = still_user(&bytes[done..], false) {
                    return if done > 0 { Ok(done as u64) } else { Err(e) };
                }
            }
            Progress::Broken => {
                // (12단계) SIGPIPE를 보내요. 기본 동작이면 여기서 끝나고(돌아오지 않아요),
                // 무시하거나 처리 함수가 있으면 EPIPE 오류를 받아요(처리 함수는 돌아갈 때 불려요).
                crate::serial_println!("[pipe] #{} 읽는 쪽이 없는 파이프에 씀: SIGPIPE", scheduler::current_id());
                scheduler::signal_self(scheduler::SIGPIPE);
                return if done > 0 { Ok(done as u64) } else { Err(SysError::Pipe) };
            }
        }
    }
    Ok(done as u64)
}

/// setpgid(pid, pgid): 프로세스를 그룹에 넣어요. pid 0은 자기 자신, pgid 0은 "pid와 같은 번호".
/// 자기 자신이나 자기 자식만 바꿀 수 있어요.
pub(crate) fn sys_setpgid(pid: u64, pgid: u64) -> SysResult {
    // (13단계) 프로세스 번호(tgid) 단위로 해요: 그 프로세스의 스레드 모두가 같은 그룹에 들어가요.
    let me = scheduler::current_tgid();
    let pid = if pid == 0 { me } else { pid };
    let pgid = if pgid == 0 { pid } else { pgid };
    if pid > i32::MAX as u64 || pgid > i32::MAX as u64 {
        return Err(SysError::Invalid);
    }
    let sid = scheduler::with_current(|t| t.sid);
    // (46단계) 그룹은 세션 안의 것이에요: 세션 대장은 못 옮기고, 다른 세션의 프로세스나 그룹도 안 돼요(리눅스와 같아요).
    // 옮길 수 있으면 남의 터미널에서 "앞쪽 작업"인 척할 수 있어요.
    let mut target = None;
    scheduler::with_each(|t| {
        if t.is_user() && t.tgid == pid && (t.tgid == me || t.parent == me) {
            target = Some((t.sid, t.tgid != me && t.x.proc.execed()));
        }
    });
    let (target_sid, execed) = target.ok_or(SysError::NoProcess)?;
    if target_sid != sid || pid == target_sid {
        return Err(SysError::Perm);
    }
    if execed {
        return Err(SysError::Access); // 이미 다른 프로그램이 된 자식은 스스로만 옮겨요.
    }
    if pgid != pid && scheduler::group_session(pgid) != Some(sid) {
        return Err(SysError::Perm);
    }
    scheduler::with_each(|t| {
        if t.tgid == pid && t.is_user() {
            t.pgid = pgid;
        }
    });
    Ok(0)
}

/// fd_kind(fd): 번호가 무엇을 가리키는지. 0 없음, 1 키보드, 2 화면, 3 파일, 4 파이프, 5 소켓.
/// 프로그램이 "화면에 쓰는 중인지, 파이프로 가는 중인지"를 알고 싶을 때 써요(색깔을 뺄지 등).
fn sys_fd_kind(fd: u64) -> SysResult {
    Ok(match handle(fd) {
        Err(_) => 0,
        Ok(Handle::Keyboard) => 1,
        Ok(Handle::Console) => 2,
        Ok(Handle::File { .. } | Handle::Dir { .. } | Handle::Null) => 3,
        Ok(Handle::PipeRead(_) | Handle::PipeWrite(_) | Handle::PipeBoth(_)) => 4,
        Ok(Handle::Udp { .. } | Handle::Tcp { .. } | Handle::Socket(_)) => 5,
        Ok(Handle::Epoll(_)) => 6,
        Ok(Handle::EventFd(_) | Handle::Anon(_)) => 7,
        Ok(Handle::PtySlave(_)) => 2,
        Ok(Handle::PtyMaster(_)) => 4,
    })
}

/// ps 한 칸(사용자 라이브러리의 ProcInfo와 모양이 같아요). 56바이트.
#[repr(C)]
struct ProcInfo {
    pid: u64,
    parent: u64,
    cpu_ms: u64,
    l4: u64,
    pages: u32,
    state: u8,
    is_user: u8,
    name_len: u8,
    _pad: u8,
    name: [u8; 16],
}

fn sys_ps(out: u64, max: u64) -> SysResult {
    let size = core::mem::size_of::<ProcInfo>() as u64;
    let buf = user_bytes_mut(out, max.checked_mul(size).ok_or(SysError::Fault)?)?;
    let tasks = scheduler::snapshot();
    for (i, t) in tasks.iter().take(max as usize).enumerate() {
        let mut name = [0u8; 16];
        let n = t.name.len().min(16);
        name[..n].copy_from_slice(&t.name.as_bytes()[..n]);
        // 상태 번호: 0 ready, 1 running, 2 sleeping, 3 wait-key, 4 wait-exit, 5 finished, 6 wait-nic, 7 wait-net
        let state = match t.state {
            crate::task::State::Ready => 0,
            crate::task::State::Running => 1,
            crate::task::State::Sleeping { .. } => 2,
            crate::task::State::WaitingForKey => 3,
            crate::task::State::WaitingForExit { .. } => 4,
            crate::task::State::Finished => 5,
            crate::task::State::WaitingForNic { .. } => 6,
            crate::task::State::WaitingForNet { .. } => 7,
            crate::task::State::WaitingForChild => 10,
            crate::task::State::WaitingForPipe { .. } => 9,
            crate::task::State::WaitingForPoll { .. } => 7,
            crate::task::State::WaitingForFutex { .. } | crate::task::State::WaitingForVfork { .. } => 2,
            crate::task::State::Stopped | crate::task::State::Traced => 11,
            crate::task::State::WaitingForAudit { .. } => 2,
        };
        // (8단계) 8 = 좀비
        let state = if t.zombie { 8 } else { state };
        let info = ProcInfo {
            pid: t.id,
            parent: t.parent,
            cpu_ms: t.cpu_ticks * 1000 / pic::TIMER_HZ as u64,
            l4: t.l4,
            pages: t.pages as u32,
            state,
            is_user: t.is_user as u8,
            name_len: n as u8,
            // (16단계) 마지막으로 돈(또는 줄 선) CPU
            _pad: t.cpu as u8,
            name,
        };
        let dst = buf[i * size as usize..].as_mut_ptr() as *mut ProcInfo;
        unsafe { dst.write_unaligned(info) };
    }
    Ok(tasks.len() as u64)
}

/// panel(글자, 길이): 화면 위쪽 칸 하나를 이 프로세스에게 주고 거기에 글을 써요.
fn sys_panel(ptr: u64, len: u64) -> SysResult {
    let text = user_str(ptr, len.min(80))?;
    let panel = scheduler::current_panel().ok_or(SysError::NoSpace)?;
    console::draw_panel(panel, text, console::Color::LightCyan);
    Ok(0)
}

/// 시스템 정보(사용자 라이브러리의 SysInfo와 모양이 같아요)
#[repr(C)]
struct SysInfo {
    uptime_ms: u64,
    heap_used: u64,
    heap_size: u64,
    frames_used: u64,
    memory_bytes: u64,
    tasks: u64,
    switches: u64,
    // (8단계) copy-on-write 통계
    shared_frames: u64,
    cow_copies: u64,
    cow_reuses: u64,
    // (14단계) CPU 여러 개
    cpus: u64,
    bkl_contended: u64,
    shootdowns: u64,
    ipis: u64,
}

fn sys_sysinfo(out: u64) -> SysResult {
    let buf = user_bytes_mut(out, core::mem::size_of::<SysInfo>() as u64)?;
    let heap = allocator::stats();
    let (frames_used, memory_bytes) = memory::frame_stats();
    let info = SysInfo {
        uptime_ms: interrupts::TICKS.load(Ordering::Relaxed) * 1000 / pic::TIMER_HZ as u64,
        heap_used: heap.used,
        heap_size: heap.size,
        frames_used: frames_used as u64,
        memory_bytes,
        tasks: scheduler::TASK_COUNT.load(Ordering::Relaxed) as u64,
        switches: scheduler::SWITCHES.load(Ordering::Relaxed),
        shared_frames: memory::shared_frames() as u64,
        cow_copies: memory::COW_COPIES.load(Ordering::Relaxed),
        cow_reuses: memory::COW_REUSES.load(Ordering::Relaxed),
        cpus: crate::smp::online() as u64,
        bkl_contended: crate::smp::BKL_CONTENDED.load(Ordering::Relaxed),
        shootdowns: crate::smp::SHOOTDOWNS.load(Ordering::Relaxed),
        ipis: crate::smp::IPIS.load(Ordering::Relaxed),
    };
    unsafe { (buf.as_mut_ptr() as *mut SysInfo).write_unaligned(info) };
    Ok(0)
}

// ---------------------------------------------------------------------------
// 5단계: 디스크
// ---------------------------------------------------------------------------

/// statfs(경로, 경로 길이, 결과): 그 경로가 속한 파일 시스템의 크기와 사용량(df 명령)
fn sys_statfs(ptr: u64, len: u64, out: u64) -> SysResult {
    let path = user_path(ptr, len)?;
    let buf = user_bytes_mut(out, core::mem::size_of::<vfs::FsStat>() as u64)?;
    let stat = vfs::stat(&path)?;
    unsafe { (buf.as_mut_ptr() as *mut vfs::FsStat).write_unaligned(stat) };
    Ok(0)
}

/// shutdown: 디스크를 깔끔하게 내리고 QEMU의 전원을 꺼요. 돌아오지 않아요(끄기에 실패하면 멈춰 있어요).
fn sys_shutdown() -> SysResult {
    crate::undo::deny_sealed("reboot")?; // (50단계) 리눅스 쪽 reboot와 같아요: 끄면 기록이 사라져요.
    power_off(false)
}

/// (19단계) 디스크를 깨끗이 내리고 끄거나(reboot=false) 다시 켜요(reboot=true).
pub(crate) fn power_off(reboot: bool) -> SysResult {
    let result = vfs::unmount_all();
    if result.is_ok() {
        console::kernel_message(format_args!("disk synced and marked clean. powering off..."));
    } else {
        console::kernel_message(format_args!("disk error while syncing! powering off anyway..."));
    }
    crate::serial_println!("[my_os] shutdown: unmount result {:?}", result);
    if reboot {
        console::kernel_message(format_args!("rebooting..."));
        unsafe {
            // 키보드 컨트롤러로 CPU를 다시 시작해요(PC의 오래된 방법). 안 되면 0xCF9 리셋 레지스터.
            port::outb(0x64, 0xFE);
            port::outb(0xCF9, 0x06);
        }
    }
    // (25단계) ACPI 표(FADT)를 읽어 끄기. Cloud Hypervisor처럼 축소 하드웨어 ACPI면 잠자기 제어 레지스터를 써요.
    if let Some(how) = crate::apic::acpi_power_off() {
        // VM 관리자가 끄는 데 조금 걸려요(QEMU는 다음 차례에 끝내요). 1초 기다려도 켜져 있으면 다른 방법으로 가요.
        let start = crate::net::rdtsc();
        while crate::net::tsc_to_us(crate::net::rdtsc() - start) < 1_000_000 {
            core::hint::spin_loop();
        }
        crate::serial_println!("[my_os] {}에 썼는데 아직 켜져 있어요", how);
    }
    unsafe {
        // ACPI 전원 끄기. 원래는 ACPI 표를 읽어 포트와 값을 알아내야 하지만, QEMU의 PC는
        // 0x604 포트에 0x2000을 쓰면 꺼진다고 정해져 있어요. 0xB004는 옛날 QEMU와 Bochs용이에요.
        port::outw(0x604, 0x2000);
        port::outw(0xB004, 0x2000);
        core::arch::asm!("cli");
    }
    // (24단계) ACPI가 없는 microVM(Firecracker, QEMU microvm)에는 전원 끄기 장치가 없어요.
    // Firecracker는 i8042 리셋(0x64에 0xFE)을 "게스트가 꺼졌다"로 받아요. 그래도 안 꺼지면 CPU를 일부러
    // 세 번 겹친 예외(triple fault)로 리셋해요. QEMU는 -no-reboot이면 리셋 대신 끝나요(실행기가 붙여요).
    if crate::smp::NO_ACPI.load(core::sync::atomic::Ordering::Relaxed) {
        crate::serial_println!("[my_os] ACPI가 없어요: i8042 리셋, 그다음 triple fault로 끝내요");
        unsafe {
            port::outb(0x64, 0xFE);
            let empty: [u8; 10] = [0; 10]; // 크기 0인 인터럽트 표
            core::arch::asm!("lidt [{}]", "int3", in(reg) empty.as_ptr(), options(noreturn));
        }
    }
    console::kernel_message(format_args!("power-off did not work. it is now safe to turn off the computer."));
    loop {
        unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
    }
}

// ---------------------------------------------------------------------------
// 6단계: 네트워크
// ---------------------------------------------------------------------------
//
// IPv4 주소는 u32 하나로 주고받아요. 10.0.2.15 = 0x0A00020F (앞자리가 큰 자리).
// UDP에서 "주소와 포트"는 (ip << 16) | port 로 u64 하나에 담아요.

/// ifconfig가 보는 정보(사용자 라이브러리의 NetInfo와 모양이 같아요). 120바이트.
#[repr(C)]
struct NetInfo {
    mac: [u8; 6],
    /// 0 없음, 1 DHCP, 2 고정 주소
    how: u8,
    link_up: u8,
    ip: u32,
    mask: u32,
    gateway: u32,
    dns: u32,
    /// 255면 인터럽트 없이 폴링
    irq: u8,
    /// 0 꺼짐, 1 OFFER 기다림, 2 ACK 기다림, 3 주소 받음, 4 실패
    dhcp_state: u8,
    /// (18단계) 카드 종류: 0 없음, 1 e1000, 2 virtio-net
    nic: u8,
    /// (18단계) 받기 대기열 수
    rx_queues: u8,
    lease_secs: u32,
    rx_packets: u64,
    tx_packets: u64,
    rx_bytes: u64,
    tx_bytes: u64,
    tx_dropped: u64,
    interrupts: u64,
    arp_in: u64,
    icmp_in: u64,
    udp_in: u64,
    tcp_in: u64,
    dropped: u64,
}

fn sys_net_info(out: u64) -> SysResult {
    let buf = user_bytes_mut(out, core::mem::size_of::<NetInfo>() as u64)?;
    if !crate::nic::present() {
        return Err(SysError::NoDevice);
    }
    let link_up = crate::nic::link_up();
    // (18단계) virtio-net은 MSI-X라 옛 IRQ 번호가 없어요: 받기 줄의 인터럽트 번호(0x60)를 보여 줘요.
    let irq = crate::nic::legacy_irq().unwrap_or(crate::virtio_net::RX_VECTOR_BASE);
    let (tx_packets, tx_bytes, tx_dropped, rx_packets, rx_bytes) = crate::nic::counters();
    let st = |c: &core::sync::atomic::AtomicU64| c.load(Ordering::Relaxed);
    let info = net::with_stack(|s| NetInfo {
        mac: s.mac,
        how: s.config.how as u8,
        link_up: link_up as u8,
        ip: wire::ip_to_u32(s.config.ip),
        mask: wire::ip_to_u32(s.config.mask),
        gateway: wire::ip_to_u32(s.config.gateway),
        dns: wire::ip_to_u32(s.config.dns),
        irq: if net::uses_irq() { irq } else { 255 },
        dhcp_state: s.dhcp.state as u8,
        nic: crate::nic::kind() as u8,
        rx_queues: crate::nic::rx_queues() as u8,
        lease_secs: s.dhcp.lease_secs,
        rx_packets,
        tx_packets,
        rx_bytes,
        tx_bytes,
        tx_dropped,
        interrupts: crate::nic::total_interrupts(),
        arp_in: st(&net::STATS.arp_in),
        icmp_in: st(&net::STATS.icmp_in),
        udp_in: st(&net::STATS.udp_in),
        tcp_in: st(&net::STATS.tcp_in),
        dropped: st(&net::STATS.dropped),
    })
    .ok_or(SysError::NoDevice)?;
    unsafe { (buf.as_mut_ptr() as *mut NetInfo).write_unaligned(info) };
    Ok(0)
}

/// net_config(op, a, b, c)
///   op 0: DHCP로 주소 다시 받기(최대 10초 기다림). 받은 주소를 돌려줘요.
///   op 1: 고정 주소 a, 마스크 b, 게이트웨이 c (DHCP는 멈춰요)
///   op 2: DNS 서버를 a로
fn sys_net_config(op: u64, a: u64, b: u64, c: u64) -> SysResult {
    match op {
        0 => {
            net::with_stack(|s| net::dhcp::start(s, net::now_ticks())).ok_or(SysError::NoDevice)?;
            net::kick();
            net::wait_until(net::deadline_from_ms(10_000), |s| match s.dhcp.state {
                net::dhcp::State::Bound => Some(Ok(wire::ip_to_u32(s.config.ip) as u64)),
                net::dhcp::State::Failed => Some(Err(SysError::TimedOut)),
                _ => None,
            })
        }
        1 => {
            let ip = wire::u32_to_ip(a as u32);
            let mask = wire::u32_to_ip(b as u32);
            let gateway = wire::u32_to_ip(c as u32);
            if ip == wire::ZERO_IP || ip[0] == 127 || ip[0] >= 224 {
                return Err(SysError::Invalid);
            }
            net::with_stack(|s| {
                s.dhcp.state = net::dhcp::State::Off;
                s.config.ip = ip;
                s.config.mask = mask;
                s.config.gateway = gateway;
                s.config.how = net::How::Static;
                net::arp::with(|a| a.clear());
                crate::serial_println!("[net] 고정 주소 {}/{} 게이트웨이 {}", wire::IpFmt(ip), wire::IpFmt(mask), wire::IpFmt(gateway));
            })
            .ok_or(SysError::NoDevice)?;
            Ok(0)
        }
        2 => {
            // (44단계 점검) 첫 DHCP가 아직이면 끝난 뒤에 적어요. 먼저 적으면 곧 올 DHCP 답의 DNS가 덮어써요.
            net::wait_first_address(&wire::mapped(wire::u32_to_ip(a as u32)), 0)?;
            net::with_stack(|s| s.config.dns = wire::u32_to_ip(a as u32)).map(|_| 0).ok_or(SysError::NoDevice)
        }
        _ => Err(SysError::Invalid),
    }
}

/// ARP 표 한 칸. 16바이트.
#[derive(Clone, Copy)]
#[repr(C)]
struct ArpEntry {
    ip: u32,
    mac: [u8; 6],
    _pad: [u8; 2],
    age_secs: u32,
}

fn sys_arp_list(out: u64, max: u64) -> SysResult {
    let size = core::mem::size_of::<ArpEntry>() as u64;
    let buf = user_bytes_mut(out, max.checked_mul(size).ok_or(SysError::Fault)?)?;
    let now = net::now_ticks();
    if !net::stack_up() {
        return Err(SysError::NoDevice);
    }
    let entries: alloc::vec::Vec<ArpEntry> = net::arp::with(|a| {
        a.entries
            .iter()
            .map(|e| ArpEntry { ip: wire::ip_to_u32(e.ip), mac: e.mac, _pad: [0; 2], age_secs: ((now - e.updated) / pic::TIMER_HZ as u64) as u32 })
            .collect()
    });
    for (i, e) in entries.iter().take(max as usize).enumerate() {
        unsafe { (buf[i * size as usize..].as_mut_ptr() as *mut ArpEntry).write_unaligned(*e) };
    }
    Ok(entries.len() as u64)
}

/// ping 결과(사용자 라이브러리의 PingReply와 모양이 같아요)
#[repr(C)]
struct PingReply {
    rtt_us: u64,
    ttl: u32,
    bytes: u32,
}

/// ping(주소, 순번, 기다릴 ms, 결과): 에코 요청을 하나 보내고 답을 기다려요.
fn sys_ping(ip: u64, seq: u64, timeout_ms: u64, out: u64) -> SysResult {
    let target = wire::u32_to_ip(ip as u32);
    // (44단계 점검) 부팅 직후면 첫 DHCP가 끝나기를 기다려요.
    net::wait_first_address(&wire::mapped(target), 0)?;
    let buf = user_bytes_mut(out, core::mem::size_of::<PingReply>() as u64)?;
    let id = scheduler::current_id() as u16;
    let seq = seq as u16;
    let started = net::now_ticks();
    // 다음 홉: 같은 망이면 목적지, 아니면 게이트웨이. 그 주소의 ARP가 실패하면 "호스트에 닿을 수 없음".
    let next_hop = net::with_stack(|s| {
        net::icmp::send_echo(s, target, id, seq)?;
        Ok::<_, SysError>(if s.config.same_subnet(target) { target } else { s.config.gateway })
    })
    .ok_or(SysError::NoDevice)??;
    net::kick();
    let result = net::wait_until(net::deadline_from_ms(timeout_ms.clamp(1, 60_000)), |s| {
        if let Some(r) = net::icmp::take_result(s, id, seq) {
            return Some(Ok(r));
        }
        if net::arp::with(|a| a.failed_since(next_hop, started)) {
            return Some(Err(SysError::HostUnreachable));
        }
        None
    });
    if result.is_err() {
        net::with_stack(|s| net::icmp::forget(s, id, seq));
    }
    match result? {
        net::icmp::PingResult::Reply { rtt_us, ttl, bytes } => {
            still_user(buf, true)?;
            let reply = PingReply { rtt_us, ttl: ttl as u32, bytes: bytes as u32 };
            unsafe { (buf.as_mut_ptr() as *mut PingReply).write_unaligned(reply) };
            Ok(0)
        }
        // 코드 3은 "포트에 닿을 수 없음"(호스트는 있음), 나머지(0 망, 1 호스트 ...)는 갈 수 없다는 뜻이에요.
        net::icmp::PingResult::Unreachable(3) => Err(SysError::ConnRefused),
        net::icmp::PingResult::Unreachable(_) => Err(SysError::HostUnreachable),
    }
}

/// udp_bind(포트): UDP 소켓을 열어 파일 번호를 돌려줘요. 포트 0이면 아무 빈 포트나.
fn sys_udp_bind(port: u64) -> SysResult {
    if port > 65535 {
        return Err(SysError::Invalid);
    }
    let owner = scheduler::current_tgid();
    let id = net::with_stack(|s| udp::bind(s, port as u16, owner)).ok_or(SysError::NoDevice)??;
    alloc_fd(OpenFile::new(Handle::Udp { id })) // 실패하면 OpenFile::drop이 소켓을 닫아요.
}

fn udp_id(fd: u64) -> Result<u32, SysError> {
    match handle(fd)? {
        Handle::Udp { id } => Ok(id),
        _ => Err(SysError::BadFd),
    }
}

/// udp_send(fd, 데이터, 길이, (ip << 16) | port)
fn sys_udp_send(fd: u64, ptr: u64, len: u64, addr: u64) -> SysResult {
    let id = udp_id(fd)?;
    let dst = wire::u32_to_ip((addr >> 16) as u32);
    net::wait_first_address(&wire::mapped(dst), 0)?; // (44단계 점검)
    let data = user_bytes(ptr, len)?;
    if data.len() > net::MTU - 28 {
        return Err(SysError::Invalid); // 조각내기(fragmentation)는 안 해요.
    }
    let port = (addr & 0xffff) as u16;
    net::with_stack(|s| udp::send(s, id, wire::mapped(dst), port, data)).ok_or(SysError::NoDevice)??;
    net::kick();
    Ok(len)
}

/// udp_recv(fd, 버퍼, 길이, 기다릴 ms(0이면 끝없이), 보낸 곳을 적을 주소(0이면 안 적음))
fn sys_udp_recv(fd: u64, ptr: u64, len: u64, timeout_ms: u64, from_out: u64) -> SysResult {
    let id = udp_id(fd)?;
    let buf = user_bytes_mut(ptr, len)?;
    if from_out != 0 {
        check_user(from_out, 8, true)?;
    }
    let d = net::wait_until(net::deadline_from_ms(timeout_ms), |s| udp::take(s, id))?;
    still_user(buf, true)?;
    let n = d.data.len().min(buf.len());
    buf[..n].copy_from_slice(&d.data[..n]);
    if from_out != 0 {
        check_user(from_out, 8, true)?;
        let addr = ((wire::ip_to_u32(wire::v4_of(&d.from).unwrap_or(wire::ZERO_IP)) as u64) << 16) | d.from_port as u64;
        unsafe { (from_out as *mut u64).write_unaligned(addr) };
    }
    Ok(n as u64)
}

/// tcp_connect(ip, 포트, 기다릴 ms): 연결을 맺고 파일 번호를 돌려줘요. 그다음엔 read/write/close로 써요.
fn sys_tcp_connect(ip: u64, port: u64, timeout_ms: u64) -> SysResult {
    if port == 0 || port > 65535 {
        return Err(SysError::Invalid);
    }
    let owner = scheduler::current_tgid();
    let remote = wire::u32_to_ip(ip as u32);
    if !net::stack_up() {
        return Err(SysError::NoDevice);
    }
    net::wait_first_address(&wire::mapped(remote), 0)?; // (44단계 점검)
    let conn = tcp::connect(owner, 0, wire::mapped(remote), port as u16)?;
    net::kick();
    let result = net::wait_cond_mask(net::deadline_from_ms(timeout_ms.clamp(1, 120_000)), net::key_bit(conn.id), || tcp::connect_result(&conn));
    if let Err(e) = result {
        tcp::close(&conn);
        return Err(e);
    }
    alloc_fd(OpenFile::new(Handle::Tcp { conn })) // 실패하면 OpenFile::drop이 연결을 닫아요.
}

/// lspci 한 칸. 16바이트.
#[repr(C)]
struct PciEntry {
    vendor: u16,
    device: u16,
    bus: u8,
    slot: u8,
    function: u8,
    class: u8,
    subclass: u8,
    irq: u8,
    _pad: [u8; 6],
}

fn sys_lspci(out: u64, max: u64) -> SysResult {
    let size = core::mem::size_of::<PciEntry>() as u64;
    let buf = user_bytes_mut(out, max.checked_mul(size).ok_or(SysError::Fault)?)?;
    let devices = crate::pci::DEVICES.lock();
    for (i, d) in devices.iter().take(max as usize).enumerate() {
        let e = PciEntry {
            vendor: d.vendor,
            device: d.device,
            bus: d.bus,
            slot: d.slot,
            function: d.function,
            class: d.class,
            subclass: d.subclass,
            irq: d.irq,
            _pad: [0; 6],
        };
        unsafe { (buf[i * size as usize..].as_mut_ptr() as *mut PciEntry).write_unaligned(e) };
    }
    Ok(devices.len() as u64)
}

/// netstat 한 칸(소켓 하나). 24바이트.
#[derive(Clone, Copy)]
#[repr(C)]
struct SocketEntry {
    /// 1 UDP, 2 TCP
    kind: u8,
    /// TCP 상태 번호(사용자 라이브러리의 tcp_state_name 참고). UDP는 0
    state: u8,
    _pad: u16,
    local_port: u16,
    remote_port: u16,
    remote_ip: u32,
    /// 아직 안 읽은 데이터그램 수(UDP) 또는 바이트 수(TCP)
    queued: u32,
    owner: u64,
}

fn sys_netstat(out: u64, max: u64) -> SysResult {
    let size = core::mem::size_of::<SocketEntry>() as u64;
    let buf = user_bytes_mut(out, max.checked_mul(size).ok_or(SysError::Fault)?)?;
    let entries: alloc::vec::Vec<SocketEntry> = net::with_stack(|s| {
        let mut v = alloc::vec::Vec::new();
        for u in s.udp.sockets.iter() {
            v.push(SocketEntry { kind: 1, state: 0, _pad: 0, local_port: u.port, remote_port: 0, remote_ip: 0, queued: u.queue.len() as u32, owner: u.owner });
        }
        v
    })
    .ok_or(SysError::NoDevice)?;
    // (17단계) TCP 연결은 NET 락 밖의 표에 있어요.
    let mut entries = entries;
    tcp::for_each(|c| {
        entries.push(SocketEntry {
            kind: 2,
            state: c.state as u8,
            _pad: 0,
            local_port: c.local_port,
            remote_port: c.remote_port,
            remote_ip: wire::ip_to_u32(wire::v4_of(&c.remote).unwrap_or(wire::ZERO_IP)),
            queued: c.recv_buf.len() as u32,
            owner: c.owner,
        });
    });
    for (i, e) in entries.iter().take(max as usize).enumerate() {
        unsafe { (buf[i * size as usize..].as_mut_ptr() as *mut SocketEntry).write_unaligned(*e) };
    }
    Ok(entries.len() as u64)
}

// ---------------------------------------------------------------------------
// (9단계) 사용자 힙: sbrk
// ---------------------------------------------------------------------------

/// sbrk(늘릴 바이트 수): 힙 끝을 그만큼 올리고, "늘리기 전의 끝" 주소를 돌려줘요.
/// 0을 주면 지금 끝만 알려 줘요. 사용자 라이브러리의 메모리 할당기(ulib의 Heap)가 이걸 불러서
/// Vec이나 String이 쓸 메모리를 받아요. 유닉스의 옛 brk/sbrk와 같은 생각이에요.
///
/// 새로 필요한 페이지는 지금 바로 0으로 채운 프레임을 붙여요(게으른 할당은 하지 않아요).
/// 줄이기(음수)는 받지 않아요. 힙 페이지는 프로세스가 끝날 때 주소 공간과 같이 반납되고,
/// fork하면 다른 사용자 페이지처럼 copy-on-write로 나눠 가져요.
fn sys_sbrk(increment: u64) -> SysResult {
    use crate::process::{HEAP_MAX, HEAP_START};
    let (l4, old_end) = scheduler::with_current(|t| t.user.as_ref().map(|u| (u.l4, u.mm().heap_end))).ok_or(SysError::Invalid)?;
    if increment == 0 {
        return Ok(old_end);
    }
    let new_end = old_end.checked_add(increment).ok_or(SysError::NoMemory)?;
    if new_end - HEAP_START > HEAP_MAX {
        return Err(SysError::NoMemory);
    }
    // 이미 매핑된 마지막 페이지 다음부터, 새 끝을 덮는 페이지까지 붙여요.
    let first_new = (old_end + PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
    let mut page = first_new;
    let mut added = 0usize;
    while page < new_end {
        let ok = memory::alloc_zeroed_frame()
            .map(|frame| memory::map(l4, page, frame, memory::USER | memory::WRITABLE | memory::NO_EXECUTE).is_ok())
            .unwrap_or(false);
        if !ok {
            // 메모리가 모자라요. 이번에 붙인 것을 되돌리고 거절해요.
            let mut undo = first_new;
            while undo < page {
                if let Some(frame) = memory::unmap(l4, undo) {
                    memory::free_frame(frame);
                }
                undo += PAGE_SIZE;
            }
            return Err(SysError::NoMemory);
        }
        added += 1;
        page += PAGE_SIZE;
    }
    scheduler::with_current(|t| {
        if let Some(u) = t.user.as_mut() {
            let mut mm = u.mm();
            mm.heap_end = new_end;
            mm.pages += added;
        }
    });
    Ok(old_end)
}

/// (15단계) lockstat: 락마다 붐비는 정도, 큰 커널 잠금을 어디서 기다렸는지, 락 순서 위반을 글로 써 줘요.
/// flags 1이면 숫자를 모두 0으로 되돌려요(부하 시험 직전에 써요).
fn sys_lockstat(ptr: u64, len: u64, flags: u64) -> SysResult {
    use core::fmt::Write;
    if flags != 0 && crate::vfs::cred().euid != 0 {
        return Err(SysError::Perm); // (48단계) 통계 지우기와 스케줄러 조절은 root만
    }
    if flags & 1 != 0 {
        for c in crate::lock::classes() {
            c.reset();
        }
        crate::smp::reset_stats();
        crate::scheduler::reset_stats();
        crate::nic::reset_stats();
        for c in crate::net::RX_BY_CPU.iter() {
            c.store(0, Ordering::Relaxed);
        }
        return Ok(0);
    }
    if flags & 2 != 0 {
        crate::scheduler::WAKE_KICK.store(flags & 4 != 0, Ordering::Relaxed);
        return Ok(0);
    }
    if flags & 8 != 0 {
        crate::scheduler::PLACE.store(((flags >> 8) & 0xff) as usize, Ordering::Relaxed);
        return Ok(0);
    }
    // (18단계) 받기 처리 방법(0 net 태스크, 1 인터럽트 받은 CPU)과 받기 줄을 맡을 CPU(실험용)
    if flags & 16 != 0 {
        crate::net::RX_MODE.store(((flags >> 8) & 0xff) as u8, Ordering::Relaxed);
        return Ok(0);
    }
    if flags & 32 != 0 {
        crate::net::set_rx_cpu(((flags >> 8) & 0xff) as usize, ((flags >> 16) & 0xff) as usize);
        return Ok(0);
    }
    let mut out = alloc::string::String::new();
    let _ = writeln!(out, "LOCK          ACQUIRED   CONTENDED  SPINS");
    for c in crate::lock::classes() {
        let (a, w, sp) = c.totals();
        if a == 0 {
            continue;
        }
        let _ = writeln!(out, "{:<12} {:>9}  {:>9}  {:>12}", c.name, a, w, sp);
    }
    let mut sites = crate::smp::bkl_sites();
    sites.sort_by(|x, y| y.3.cmp(&x.3).then(y.1.cmp(&x.1)));
    let _ = writeln!(out, "BKL by place  TAKEN      WAITED     SPINS");
    for (site, taken, waited, spins) in sites.iter().take(12) {
        let name = site_name(*site);
        let _ = writeln!(out, "{:<12} {:>9}  {:>9}  {:>12}", name, taken, waited, spins);
    }
    let _ = writeln!(
        out,
        "lock order violations {}, wake kicks {} ({}), TLB shootdowns {}, IPIs {}",
        crate::lock::VIOLATIONS.load(Ordering::Relaxed),
        crate::scheduler::WAKE_KICKS.load(Ordering::Relaxed),
        if crate::scheduler::WAKE_KICK.load(Ordering::Relaxed) { "on" } else { "off" },
        crate::smp::SHOOTDOWNS.load(Ordering::Relaxed),
        crate::smp::IPIS.load(Ordering::Relaxed)
    );
    // (17단계) 네트워크 카드 알림 횟수: 도어벨(TDT 쓰기)과 인터럽트는 QEMU로 빠져나가는 비싼 일
    {
        let (irqs, bells, txp, rxp) = crate::nic::stats();
        let _ = writeln!(
            out,
            "nic: {}, interrupts {}, tx doorbells {}, tx packets {}, rx packets {}",
            crate::nic::name(), irqs, bells, txp, rxp
        );
        // (18단계) 받은 패킷을 어느 CPU가 처리했는지, 받기 줄마다 인터럽트가 어느 CPU로 가는지
        let n = crate::smp::online().max(1);
        let _ = write!(out, "rx by cpu:");
        for c in 0..n {
            let _ = write!(out, " {}", crate::net::RX_BY_CPU[c].load(Ordering::Relaxed));
        }
        let _ = write!(out, " (mode {}", crate::net::RX_MODE.load(Ordering::Relaxed));
        if crate::virtio_net::present() {
            let _ = write!(out, ", queues {} -> cpu", crate::virtio_net::pairs());
            for q in 0..crate::virtio_net::pairs() {
                let _ = write!(out, " {}", crate::virtio_net::RX_CPU[q].load(Ordering::Relaxed));
            }
        }
        let _ = writeln!(out, ")");
        let _ = writeln!(out, "tcp: syn dropped (accept queue full) {}, retransmits {}",
            crate::net::tcp::SYN_DROPS.load(Ordering::Relaxed), crate::net::tcp::RETRANSMITS.load(Ordering::Relaxed));
    }
    let _ = writeln!(out, "heap: per-cpu cache hits {}, misses {}, cached {} KiB",
        crate::allocator::CACHE_HITS.load(Ordering::Relaxed), crate::allocator::CACHE_MISSES.load(Ordering::Relaxed),
        crate::allocator::cached_bytes() / 1024);
    for (outer, inner, n) in crate::lock::violations() {
        let _ = writeln!(out, "  {} held while taking {} ({} times)", outer, inner, n);
    }
    // (16단계) CPU별 실행 대기열 통계
    crate::scheduler::stats_text(&mut out);
    let bytes = out.as_bytes();
    let n = bytes.len().min(len as usize);
    user_bytes_mut(ptr, n as u64)?.copy_from_slice(&bytes[..n]);
    Ok(n as u64)
}

fn site_name(site: usize) -> alloc::string::String {
    use crate::smp::*;
    let s = match site {
        SITE_INT80 => "int80",
        SITE_FAULT => "pagefault",
        SITE_EXCEPTION => "exception",
        SITE_TIMER => "timer",
        SITE_LAPIC => "lapic-timer",
        SITE_RESCHED => "resched-ipi",
        SITE_NIC => "nic-irq",
        SITE_KEYBOARD => "keyboard",
        SITE_SWITCH => "after-sleep",
        SITE_KERNEL => "kernel-task",
        SITE_USERMEM => "user-memory",
        SITE_SIGNAL => "signal",
        SITE_OTHER => "other",
        n if n >= SITE_LINUX => return alloc::format!("linux#{}", n - SITE_LINUX),
        _ => "?",
    };
    alloc::string::String::from(s)
}
