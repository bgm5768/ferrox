//! (11단계) 리눅스 시스템 호출 층: 리눅스용으로 컴파일한 프로그램을 그대로 돌려요.
//!
//! 리눅스 x86_64 프로그램은 `syscall` 명령으로 커널을 불러요. rax = 번호(리눅스 번호표),
//! rdi, rsi, rdx, r10, r8, r9 = 인자 여섯 개. 결과는 rax로 돌려주고, 실패면 -오류번호(-2 = ENOENT 등)예요.
//! 우리 OS 프로그램은 10단계까지처럼 `int 0x80`과 우리 번호표(syscall.rs)를 써요.
//! 들어오는 문이 달라서 커널은 "이 프로세스가 어느 쪽인지" 따로 기억할 필요가 없어요.
//!
//! C 라이브러리(musl)가 printf, fopen, malloc 같은 것을 이 시스템 호출들로 만들어요. 그래서
//! 이 파일이 맞게 대답하면, 평범한 C 프로그램을 `musl-gcc -static`으로 다시 컴파일해서 우리 OS에 올릴 수 있어요.
//!
//! 여기 없는 번호는 -ENOSYS(38, "그런 시스템 호출 없음")를 돌려줘요. 처음 한 번은 시리얼 로그에 적어서
//! 어떤 프로그램이 무엇을 바랐는지 알 수 있게 해요. 아직 없는 큰 것: 스레드, 시그널 처리 함수 부르기,
//! 소켓, 공유 메모리, 권한(사용자는 언제나 root, uid 0).

use crate::memory::{self, PAGE_SIZE, USER_END, USER_START};
use crate::process::{self, USER_STACK_GUARD};
use crate::scheduler;
use crate::socket;
use crate::syscall::{self, Registers, SysError};
use crate::task::{Handle, OpenFile, SigAction};
use crate::vfs::{self, FileId};
use crate::vm::{self, Kind, Region};
use crate::{console, fs, pic};
use alloc::string::String;
use alloc::vec::Vec;
use core::arch::global_asm;
use core::sync::atomic::Ordering;

type SysResult = Result<u64, SysError>;

// ---------------------------------------------------------------------------
// 입구
// ---------------------------------------------------------------------------

// syscall 명령은 int 0x80과 달리 스택을 바꿔 주지도, 아무것도 쌓아 주지도 않아요.
//   rcx = 돌아갈 주소(rip), r11 = 플래그(rflags), rsp = 아직 사용자 스택
// 그래서 직접 커널 스택으로 바꾸고, int 0x80 때 CPU가 쌓는 것과 똑같은 5칸
// (ss, rsp, rflags, cs, rip)을 손으로 쌓아요. 그러면 그 아래는 syscall.rs의 Registers와 모양이 같아서
// fork, exec가 쓰는 코드를 그대로 쓰고, 돌아갈 때도 iretq 하나로 돼요.
// 인터럽트는 꺼진 채로 들어와요(gdt.rs의 FMASK). CPU가 하나라 임시 칸 하나로 충분해요.
global_asm!(
    ".global linux_syscall_entry",
    "linux_syscall_entry:",
    // (14단계) CPU가 여러 개라 임시 칸도 CPU마다 따로예요. swapgs로 GS를 잠깐 "이 CPU의 칸"으로
    // 바꿔서 쓰고 곧바로 되돌려요. 인터럽트가 꺼진 채로 들어오니 그 사이에 끼어들 것이 없어요.
    "swapgs",
    "mov gs:[8], rsp",                 // 사용자 rsp를 잠깐 적어 두고
    "mov rsp, gs:[16]",                // 이 CPU에서 도는 태스크의 커널 스택 꼭대기로 바꿔요.
    "push {user_ss}",                  // ss
    "push qword ptr gs:[8]",           // rsp
    "swapgs",
    "push r11",                        // rflags
    "push {user_cs}",                  // cs
    "push rcx",                        // rip
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    "mov rdi, rsp",
    "call {dispatch}",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    user_ss = const crate::gdt::USER_DATA as u64,
    user_cs = const crate::gdt::USER_CODE as u64,
    dispatch = sym linux_dispatch,
);

unsafe extern "C" {
    fn linux_syscall_entry();
}

pub fn init() {
    init_cpu();
}

/// (14단계) CPU마다 syscall MSR을 채워요.
pub fn init_cpu() {
    crate::gdt::init_syscall(linux_syscall_entry as usize as u64);
}

/// 리눅스 시스템 호출 번호 (arch/x86/entry/syscalls/syscall_64.tbl)
#[allow(dead_code)]
mod nr {
    pub const READ: u64 = 0;
    pub const WRITE: u64 = 1;
    pub const OPEN: u64 = 2;
    pub const CLOSE: u64 = 3;
    pub const STAT: u64 = 4;
    pub const FSTAT: u64 = 5;
    pub const LSTAT: u64 = 6;
    pub const POLL: u64 = 7;
    pub const LSEEK: u64 = 8;
    pub const MMAP: u64 = 9;
    pub const MPROTECT: u64 = 10;
    pub const MUNMAP: u64 = 11;
    pub const BRK: u64 = 12;
    pub const RT_SIGACTION: u64 = 13;
    pub const RT_SIGPROCMASK: u64 = 14;
    pub const IOCTL: u64 = 16;
    pub const PREAD64: u64 = 17;
    pub const PWRITE64: u64 = 18;
    pub const READV: u64 = 19;
    pub const WRITEV: u64 = 20;
    pub const ACCESS: u64 = 21;
    pub const PIPE: u64 = 22;
    pub const SCHED_YIELD: u64 = 24;
    pub const MREMAP: u64 = 25;
    pub const MSYNC: u64 = 26;
    pub const MADVISE: u64 = 28;
    pub const DUP: u64 = 32;
    pub const DUP2: u64 = 33;
    pub const PAUSE: u64 = 34;
    pub const NANOSLEEP: u64 = 35;
    pub const ALARM: u64 = 37;
    pub const GETPID: u64 = 39;
    pub const CLONE: u64 = 56;
    pub const FORK: u64 = 57;
    pub const VFORK: u64 = 58;
    pub const EXECVE: u64 = 59;
    pub const EXIT: u64 = 60;
    pub const WAIT4: u64 = 61;
    pub const KILL: u64 = 62;
    pub const UNAME: u64 = 63;
    pub const FCNTL: u64 = 72;
    pub const FLOCK: u64 = 73;
    pub const FSYNC: u64 = 74;
    pub const FDATASYNC: u64 = 75;
    pub const TRUNCATE: u64 = 76;
    pub const FTRUNCATE: u64 = 77;
    pub const GETCWD: u64 = 79;
    pub const CHDIR: u64 = 80;
    pub const FCHDIR: u64 = 81;
    pub const RENAME: u64 = 82;
    pub const MKDIR: u64 = 83;
    pub const RMDIR: u64 = 84;
    pub const CREAT: u64 = 85;
    pub const LINK: u64 = 86;
    pub const UNLINK: u64 = 87;
    pub const SYMLINK: u64 = 88;
    pub const READLINK: u64 = 89;
    pub const CHMOD: u64 = 90;
    pub const FCHMOD: u64 = 91;
    pub const CHOWN: u64 = 92;
    pub const FCHOWN: u64 = 93;
    pub const LCHOWN: u64 = 94;
    pub const UMASK: u64 = 95;
    pub const GETTIMEOFDAY: u64 = 96;
    pub const GETRLIMIT: u64 = 97;
    pub const GETRUSAGE: u64 = 98;
    pub const SYSINFO: u64 = 99;
    pub const TIMES: u64 = 100;
    pub const GETUID: u64 = 102;
    pub const GETGID: u64 = 104;
    pub const SETUID: u64 = 105;
    pub const SETGID: u64 = 106;
    pub const GETEUID: u64 = 107;
    pub const GETEGID: u64 = 108;
    pub const SETPGID: u64 = 109;
    pub const GETPPID: u64 = 110;
    pub const GETPGRP: u64 = 111;
    pub const SETSID: u64 = 112;
    pub const GETGROUPS: u64 = 115;
    pub const GETPGID: u64 = 121;
    pub const GETSID: u64 = 124;
    pub const SIGALTSTACK: u64 = 131;
    pub const STATFS: u64 = 137;
    pub const FSTATFS: u64 = 138;
    pub const PRCTL: u64 = 157;
    pub const ARCH_PRCTL: u64 = 158;
    pub const SYNC: u64 = 162;
    pub const GETTID: u64 = 186;
    pub const TKILL: u64 = 200;
    pub const TIME: u64 = 201;
    pub const FUTEX: u64 = 202;
    pub const SCHED_GETAFFINITY: u64 = 204;
    // (14단계) 지금 어느 CPU에서 도는지
    pub const GETCPU: u64 = 309;
    pub const GETDENTS64: u64 = 217;
    pub const SET_TID_ADDRESS: u64 = 218;
    pub const CLOCK_GETTIME: u64 = 228;
    pub const CLOCK_GETRES: u64 = 229;
    pub const CLOCK_NANOSLEEP: u64 = 230;
    pub const EXIT_GROUP: u64 = 231;
    pub const TGKILL: u64 = 234;
    pub const OPENAT: u64 = 257;
    pub const MKDIRAT: u64 = 258;
    pub const NEWFSTATAT: u64 = 262;
    pub const UNLINKAT: u64 = 263;
    pub const RENAMEAT: u64 = 264;
    pub const READLINKAT: u64 = 267;
    pub const FCHMODAT: u64 = 268;
    pub const FACCESSAT: u64 = 269;
    pub const PPOLL: u64 = 271;
    pub const SET_ROBUST_LIST: u64 = 273;
    pub const UTIMENSAT: u64 = 280;
    pub const DUP3: u64 = 292;
    pub const PIPE2: u64 = 293;
    // (14단계) epoll
    pub const EPOLL_CREATE: u64 = 213;
    pub const EPOLL_WAIT: u64 = 232;
    pub const EPOLL_CTL: u64 = 233;
    pub const EPOLL_PWAIT: u64 = 281;
    pub const EPOLL_CREATE1: u64 = 291;
    pub const PRLIMIT64: u64 = 302;
    pub const RENAMEAT2: u64 = 316;
    pub const GETRANDOM: u64 = 318;
    pub const STATX: u64 = 332;
    pub const RSEQ: u64 = 334;
    pub const FACCESSAT2: u64 = 439;
    // 12단계: 시그널
    pub const RT_SIGRETURN: u64 = 15;
    pub const GETITIMER: u64 = 36;
    pub const SETITIMER: u64 = 38;
    pub const RT_SIGPENDING: u64 = 127;
    pub const RT_SIGTIMEDWAIT: u64 = 128;
    pub const RT_SIGQUEUEINFO: u64 = 129;
    pub const RT_SIGSUSPEND: u64 = 130;
    // 12단계: 소켓과 기다리기
    pub const SELECT: u64 = 23;
    pub const SOCKET: u64 = 41;
    pub const CONNECT: u64 = 42;
    pub const ACCEPT: u64 = 43;
    pub const SENDTO: u64 = 44;
    pub const RECVFROM: u64 = 45;
    pub const SENDMSG: u64 = 46;
    pub const RECVMSG: u64 = 47;
    pub const SHUTDOWN: u64 = 48;
    pub const BIND: u64 = 49;
    pub const LISTEN: u64 = 50;
    pub const GETSOCKNAME: u64 = 51;
    pub const GETPEERNAME: u64 = 52;
    pub const SOCKETPAIR: u64 = 53;
    pub const SETSOCKOPT: u64 = 54;
    pub const GETSOCKOPT: u64 = 55;
    pub const PSELECT6: u64 = 270;
    pub const ACCEPT4: u64 = 288;
}

/// 번호를 보고 알맞은 함수를 불러요. 인자는 rdi, rsi, rdx, r10, r8, r9 (리눅스 규칙: rcx 대신 r10).
extern "C" fn linux_dispatch(regs: &mut Registers) {
    // 다른 CPU가 이 스레드를 이미 끝냈으면(kill, exit_group) 시스템 호출을 하지 않고 끝나요.
    scheduler::exit_if_dying();
    let number = regs.rax;
    // (14단계) 커널 코드는 한 번에 CPU 하나만: 큰 커널 잠금을 잡아요. 함수가 끝나면 저절로 풀려요.
    // (15단계) 네트워크·파이프·epoll·시간처럼 자기 락으로 지키는 일은 잠금 없이 해요(needs_bkl 참고).
    let _bkl = needs_bkl(number, regs)
        .then(|| crate::smp::bkl_enter_at(crate::smp::SITE_LINUX + (number as usize).min(511)));
    let result = call(regs);
    let interrupted = (result == Err(SysError::Interrupted)).then_some(number);
    set_result(regs, result);
    // (12단계) 사용자 모드로 돌아가기 전에, 처리할 시그널이 있으면 처리 함수로 보내요.
    crate::signal::deliver(regs, interrupted);
}

/// (15단계) 이 시스템 호출에 큰 커널 잠금이 필요한가요?
///
/// 잠금 없이 하는 것(자기 락이 따로 있어요)
///   - 시간, 번호(pid/tid), CPU 번호, 양보, 잠자기: 어느 프로세스든
///   - 소켓, epoll, poll/select, 파이프 만들기, 그리고 소켓·파이프·epoll 번호에 대한 read/write/close/fcntl/ioctl:
///     스레드가 하나뿐인 프로세스만
/// 스레드가 여럿이면 잠금을 잡아요. 다른 스레드가 munmap으로 버퍼를 떼어 내는 동안 커널이 그 버퍼에 쓰면 안 되는데,
/// 주소 공간(mm)을 지키는 일은 아직 큰 커널 잠금이 해요. 파일 시스템, 메모리, 프로세스(fork/exec/exit), 시그널도 아직 잠금 아래예요.
fn needs_bkl(number: u64, regs: &Registers) -> bool {
    match number {
        nr::GETPID | nr::GETTID | nr::GETPPID | nr::GETUID | nr::GETEUID | nr::GETGID | nr::GETEGID
        | nr::CLOCK_GETTIME | nr::CLOCK_GETRES | nr::GETTIMEOFDAY | nr::TIME | nr::SCHED_YIELD | nr::GETCPU
        | nr::NANOSLEEP | nr::CLOCK_NANOSLEEP => return false,
        _ => {}
    }
    if scheduler::current_is_multithreaded() {
        return true;
    }
    match number {
        nr::SOCKET | nr::BIND | nr::LISTEN | nr::ACCEPT | nr::ACCEPT4 | nr::CONNECT | nr::SENDTO | nr::RECVFROM
        | nr::SENDMSG | nr::RECVMSG | nr::SHUTDOWN | nr::SETSOCKOPT | nr::GETSOCKOPT | nr::GETSOCKNAME
        | nr::GETPEERNAME | nr::SOCKETPAIR | nr::EPOLL_CREATE | nr::EPOLL_CREATE1 | nr::EPOLL_CTL | nr::EPOLL_WAIT
        | nr::EPOLL_PWAIT | nr::POLL | nr::PPOLL | nr::SELECT | nr::PSELECT6 | nr::PIPE | nr::PIPE2 => false,
        nr::READ | nr::WRITE | nr::READV | nr::WRITEV | nr::CLOSE | nr::FCNTL | nr::IOCTL | nr::FSTAT => {
            !fd_has_own_lock(regs.rdi)
        }
        _ => true,
    }
}

/// 이 번호가 소켓·파이프·epoll·/dev/null처럼 자기 락으로 지키는 것인가요?
fn fd_has_own_lock(fd: u64) -> bool {
    syscall::file(fd).is_ok_and(|f| {
        matches!(
            f.handle,
            Handle::Socket(_) | Handle::PipeRead(_) | Handle::PipeWrite(_) | Handle::Epoll(_) | Handle::Null
                | Handle::Tcp { .. } | Handle::Udp { .. }
        )
    })
}

fn call(regs: &mut Registers) -> SysResult {
    let (a, b, c, d, e) = (regs.rdi, regs.rsi, regs.rdx, regs.r10, regs.r8);
    let f = regs.r9;
    let number = regs.rax;
    match number {
        nr::READ => sys_read(a, b, c),
        nr::WRITE => sys_write(a, b, c),
        nr::OPEN => sys_openat(AT_FDCWD, a, b, c),
        nr::OPENAT => sys_openat(a as i64, b, c, d),
        nr::CREAT => sys_openat(AT_FDCWD, a, O_CREAT | O_WRONLY | O_TRUNC, b),
        nr::CLOSE => syscall::sys_close(a),
        nr::STAT | nr::LSTAT => path_at(AT_FDCWD, a).and_then(|p| stat_path(&p, b)),
        nr::NEWFSTATAT => sys_newfstatat(a as i64, b, c, d),
        nr::FSTAT => sys_fstat(a, b),
        nr::STATX => Err(SysError::NoSys), // musl는 이게 없으면 newfstatat으로 바꿔 불러요.
        nr::LSEEK => sys_lseek(a, b as i64, c),
        nr::PREAD64 => sys_pread(a, b, c, d),
        nr::PWRITE64 => sys_pwrite(a, b, c, d),
        nr::READV => sys_readv(a, b, c),
        nr::WRITEV => sys_writev(a, b, c),
        nr::MMAP => sys_mmap(a, b, c, d, e, f),
        nr::MUNMAP => sys_munmap(a, b),
        nr::MPROTECT => sys_mprotect(a, b, c),
        nr::BRK => sys_brk(a),
        nr::MREMAP => Err(SysError::NoMemory), // musl의 realloc은 이게 안 되면 새로 받아서 복사해요.
        nr::MADVISE | nr::MSYNC => Ok(0),
        nr::RT_SIGACTION => sys_rt_sigaction(a, b, c),
        nr::RT_SIGPROCMASK => sys_rt_sigprocmask(a, b, c),
        nr::SIGALTSTACK => sys_sigaltstack(a, b, regs.rsp),
        nr::RT_SIGRETURN => crate::signal::sigreturn(regs),
        nr::RT_SIGPENDING => {
            let p = scheduler::with_current(|t| t.pending);
            write_user(a, &p.to_le_bytes()).map(|_| 0)
        }
        nr::RT_SIGSUSPEND => sys_rt_sigsuspend(a),
        nr::RT_SIGTIMEDWAIT => sys_rt_sigtimedwait(a, b, c),
        nr::RT_SIGQUEUEINFO => sys_kill(a as i32 as i64, b),
        nr::GETITIMER => sys_getitimer(a, b),
        nr::SETITIMER => sys_setitimer(a, b, c),
        nr::IOCTL => sys_ioctl(a, b, c),
        nr::ACCESS => path_at(AT_FDCWD, a).and_then(|p| access(&p)),
        nr::FACCESSAT | nr::FACCESSAT2 => path_at(a as i64, b).and_then(|p| access(&p)),
        nr::PIPE => sys_pipe2(a, 0),
        nr::PIPE2 => sys_pipe2(a, b),
        nr::EPOLL_CREATE => if (a as i32) <= 0 { Err(SysError::Invalid) } else { crate::epoll::create(0) },
        nr::EPOLL_CREATE1 => crate::epoll::create(a),
        nr::EPOLL_CTL => crate::epoll::ctl(a, b, c, d),
        nr::EPOLL_WAIT => crate::epoll::wait(a, b, c, c_int(d), 0),
        nr::EPOLL_PWAIT => crate::epoll::wait(a, b, c, c_int(d), e),
        nr::DUP => syscall::sys_dup(a),
        nr::DUP2 => {
            if a == b { syscall::file(a).map(|_| b) } else { syscall::sys_dup2(a, b) }
        }
        nr::DUP3 => {
            if a == b {
                Err(SysError::Invalid)
            } else {
                syscall::sys_dup2(a, b).inspect(|&fd| {
                    if c & O_CLOEXEC != 0 {
                        set_cloexec(fd, true);
                    }
                })
            }
        }
        nr::FCNTL => sys_fcntl(a, b, c),
        nr::FLOCK => syscall::file(a).map(|_| 0),
        nr::GETDENTS64 => sys_getdents64(a, b, c),
        nr::GETCWD => sys_getcwd(a, b),
        nr::CHDIR => path_at(AT_FDCWD, a).and_then(|p| chdir(p)),
        nr::FCHDIR => match syscall::handle(a)? {
            Handle::Dir { path, .. } => chdir(path),
            _ => Err(SysError::NotDir),
        },
        nr::MKDIR => path_at(AT_FDCWD, a).and_then(|p| vfs::mkdir(&p)).map(|_| 0),
        nr::MKDIRAT => path_at(a as i64, b).and_then(|p| vfs::mkdir(&p)).map(|_| 0),
        nr::RMDIR => path_at(AT_FDCWD, a).and_then(|p| remove(&p, true)),
        nr::UNLINK => path_at(AT_FDCWD, a).and_then(|p| remove(&p, false)),
        nr::UNLINKAT => path_at(a as i64, b).and_then(|p| remove(&p, c & AT_REMOVEDIR != 0)),
        nr::RENAME => sys_rename(AT_FDCWD, a, AT_FDCWD, b),
        nr::RENAMEAT | nr::RENAMEAT2 => sys_rename(a as i64, b, c as i64, d),
        nr::READLINK | nr::READLINKAT => Err(SysError::Invalid), // 심볼릭 링크가 없어요.
        nr::LINK | nr::SYMLINK => Err(SysError::Perm),
        nr::CHMOD | nr::FCHMOD | nr::FCHMODAT | nr::CHOWN | nr::FCHOWN | nr::LCHOWN | nr::UTIMENSAT => Ok(0),
        nr::UMASK => Ok(0o022),
        nr::TRUNCATE => path_at(AT_FDCWD, a).and_then(|p| vfs::lookup(&p)).and_then(|id| truncate(id, b)),
        nr::FTRUNCATE => match syscall::handle(a)? {
            Handle::File { file, writable: true } => truncate(file, b),
            _ => Err(SysError::Invalid),
        },
        nr::FSYNC | nr::FDATASYNC | nr::SYNC => vfs::sync().map(|_| 0),
        nr::STATFS => path_at(AT_FDCWD, a).and_then(|p| statfs(&p, b)),
        nr::FSTATFS => match syscall::handle(a)? {
            Handle::File { file: FileId::Disk(_), .. } => statfs("/disk", b),
            _ => statfs("/", b),
        },
        nr::POLL => sys_poll(a, b, c),
        nr::PPOLL => sys_ppoll(a, b, c, d),
        nr::SELECT => sys_select(a, b, c, d, e),
        nr::PSELECT6 => sys_pselect6(a, b, c, d, e, f),

        // (12단계) 소켓
        nr::SOCKET => socket::sys_socket(a, b, c),
        nr::BIND => socket::sys_bind(a, b, c),
        nr::LISTEN => socket::sys_listen(a, b),
        nr::ACCEPT => socket::sys_accept(a, b, c, 0),
        nr::ACCEPT4 => socket::sys_accept(a, b, c, d),
        nr::CONNECT => socket::sys_connect(a, b, c),
        nr::SENDTO => socket::sys_sendto(a, b, c, d, e, f),
        nr::RECVFROM => socket::sys_recvfrom(a, b, c, d, e, f),
        nr::SENDMSG => socket::sys_sendmsg(a, b, c),
        nr::RECVMSG => socket::sys_recvmsg(a, b, c),
        nr::SHUTDOWN => socket::sys_shutdown(a, b),
        nr::GETSOCKNAME => socket::sys_getsockname(a, b, c),
        nr::GETPEERNAME => socket::sys_getpeername(a, b, c),
        nr::SETSOCKOPT => socket::sys_setsockopt(a, b, c, d, e),
        nr::GETSOCKOPT => socket::sys_getsockopt(a, b, c, d, e),
        nr::SOCKETPAIR => Err(SysError::OpNotSupp), // AF_UNIX가 아직 없어요.

        // 프로세스
        nr::GETPID => Ok(scheduler::current_tgid()),
        nr::GETTID => Ok(scheduler::current_id()),
        nr::GETPPID => Ok(scheduler::with_current(|t| t.parent)),
        nr::GETUID | nr::GETGID | nr::GETEUID | nr::GETEGID => Ok(0),
        nr::SETUID | nr::SETGID => if a == 0 { Ok(0) } else { Err(SysError::Perm) },
        nr::GETGROUPS => Ok(0),
        nr::GETPGRP => Ok(scheduler::with_current(|t| t.pgid)),
        nr::GETPGID | nr::GETSID => getpgid(a),
        nr::SETPGID => syscall::sys_setpgid(a, b),
        nr::SETSID => {
            let me = scheduler::current_tgid();
            scheduler::with_group(|t| t.pgid = me);
            Ok(me)
        }
        nr::FORK | nr::VFORK => syscall::fork_with(regs, None, None),
        nr::CLONE => sys_clone(regs, a, b, c, d, e),
        nr::EXECVE => sys_execve(regs, a, b, c),
        // (13단계) exit는 스레드 하나만, exit_group은 프로세스 전체를 끝내요.
        nr::EXIT => scheduler::exit_thread((a & 0xff) as i64),
        nr::EXIT_GROUP => scheduler::exit_current((a & 0xff) as i64),
        nr::WAIT4 => sys_wait4(a as i32 as i64, b, c),
        nr::KILL => sys_kill(a as i32 as i64, b),
        nr::TKILL => sys_tgkill(0, a, b),
        nr::TGKILL => sys_tgkill(a as i32 as i64, b, c),
        nr::UNAME => sys_uname(a),
        nr::SYSINFO => sys_sysinfo(a),
        nr::TIMES => sys_times(a),
        nr::GETRUSAGE => sys_getrusage(b),
        nr::GETRLIMIT => getrlimit(a, b),
        nr::PRLIMIT64 => if c != 0 && b != 3 { Ok(0) } else { getrlimit(b, d) },
        nr::GETCPU => {
            let cpu = crate::smp::cpu_id() as u32;
            if a != 0 {
                write_user(a, &cpu.to_le_bytes())?;
            }
            if b != 0 {
                write_user(b, &0u32.to_le_bytes())?;
            }
            Ok(0)
        }
        nr::SCHED_GETAFFINITY => {
            if b < 8 {
                return Err(SysError::Invalid);
            }
            // (14단계) 켜진 CPU 수만큼 비트를 켜요. pigz 같은 프로그램이 스레드 수를 정할 때 봐요.
            let n = crate::smp::online() as u32;
            let mask: u64 = if n >= 64 { u64::MAX } else { (1u64 << n) - 1 };
            write_user(c, &mask.to_le_bytes()).map(|_| 8)
        }
        nr::SCHED_YIELD => {
            scheduler::reschedule();
            Ok(0)
        }
        nr::ARCH_PRCTL => sys_arch_prctl(a, b),
        nr::SET_TID_ADDRESS => {
            scheduler::with_current(|t| t.clear_child_tid = a);
            Ok(scheduler::current_id())
        }
        nr::SET_ROBUST_LIST => Ok(0),
        nr::RSEQ => Err(SysError::NoSys),
        nr::PRCTL => Ok(0),
        nr::FUTEX => sys_futex(a, b, c, d, e, f),
        nr::GETRANDOM => sys_getrandom(a, b),
        nr::PAUSE => {
            // (12단계) 처리할 시그널이 올 때까지 자요. 처리 함수가 끝나면 EINTR(-1)을 돌려줘요.
            loop {
                if scheduler::signal_pending() {
                    return Err(SysError::Interrupted);
                }
                scheduler::wait_for_signal();
            }
        }
        nr::ALARM => Ok(sys_alarm(a)),

        // 시간
        nr::TIME => {
            let secs = crate::clock::now_ns() / 1_000_000_000;
            if a != 0 {
                write_user(a, &secs.to_le_bytes())?;
            }
            Ok(secs)
        }
        nr::GETTIMEOFDAY => {
            if a != 0 {
                let ns = crate::clock::now_ns();
                write_user(a, &timeval(ns))?;
            }
            Ok(0)
        }
        nr::CLOCK_GETTIME => sys_clock_gettime(a, b),
        nr::CLOCK_GETRES => {
            if b != 0 {
                write_user(b, &timespec(1_000_000_000 / pic::TIMER_HZ as u64))?;
            }
            Ok(0)
        }
        nr::NANOSLEEP => sys_nanosleep(a, 0, 0),
        nr::CLOCK_NANOSLEEP => sys_nanosleep(c, b, a),
        _ => {
            report_unknown(number);
            Err(SysError::NoSys)
        }
    }
}

fn set_result(regs: &mut Registers, result: SysResult) {
    regs.rax = match result {
        Ok(value) => value,
        Err(e) => (-(e as i64)) as u64,
    };
}

/// 모르는 번호는 처음 한 번만 로그에 적어요(같은 번호를 계속 부르는 프로그램이 로그를 덮지 않게).
fn report_unknown(number: u64) {
    static SEEN: crate::lock::IrqLock<[u64; 8]> = crate::lock::IrqLock::new([0; 8]);
    let mut seen = SEEN.lock();
    let word = (number / 64) as usize;
    if word < seen.len() && seen[word] & (1 << (number % 64)) == 0 {
        seen[word] |= 1 << (number % 64);
        drop(seen);
        let name = scheduler::with_current(|t| t.name.clone());
        crate::serial_println!("[linux] #{} {}: 아직 없는 리눅스 시스템 호출 {}번 -> ENOSYS", scheduler::current_id(), name, number);
    }
}

// ---------------------------------------------------------------------------
// 사용자 메모리 읽고 쓰기
// ---------------------------------------------------------------------------

/// [ptr, ptr+len)이 쓸 수 있는 사용자 메모리인지
fn c_out(ptr: u64, len: u64) -> Result<(), SysError> {
    syscall::check_user(ptr, len, true)
}

pub(crate) fn write_user(ptr: u64, bytes: &[u8]) -> Result<(), SysError> {
    let dst = syscall::user_bytes_mut(ptr, bytes.len() as u64)?;
    dst.copy_from_slice(bytes);
    Ok(())
}

pub(crate) fn read_u64(ptr: u64) -> Result<u64, SysError> {
    let b = syscall::user_bytes(ptr, 8)?;
    Ok(u64::from_le_bytes(b.try_into().unwrap()))
}

/// C 문자열(0으로 끝나는 바이트들)을 커널로 복사해요. 페이지 경계를 넘을 수 있어서 한 페이지씩 봐요.
fn c_string(ptr: u64, max: usize) -> Result<Vec<u8>, SysError> {
    let mut out = Vec::new();
    let mut at = ptr;
    loop {
        let page_end = (at | (PAGE_SIZE - 1)) + 1;
        let chunk = syscall::user_bytes(at, page_end - at)?;
        if let Some(i) = chunk.iter().position(|&b| b == 0) {
            out.extend_from_slice(&chunk[..i]);
            return Ok(out);
        }
        out.extend_from_slice(chunk);
        if out.len() > max {
            return Err(SysError::NameTooLong);
        }
        at = page_end;
    }
}

/// argv나 envp처럼 "문자열 주소들의 배열, 끝은 NULL"을 읽어요.
fn c_string_array(ptr: u64, total: &mut usize) -> Result<Vec<Vec<u8>>, SysError> {
    let mut out = Vec::new();
    if ptr == 0 {
        return Ok(out);
    }
    for i in 0..4096u64 {
        let p = read_u64(ptr + i * 8)?;
        if p == 0 {
            return Ok(out);
        }
        let s = c_string(p, 128 * 1024)?;
        *total += s.len() + 1;
        if *total > 128 * 1024 {
            return Err(SysError::TooBig);
        }
        out.push(s);
    }
    Err(SysError::TooBig)
}

// ---------------------------------------------------------------------------
// 경로
// ---------------------------------------------------------------------------

const AT_FDCWD: i64 = -100;
const AT_REMOVEDIR: u64 = 0x200;
const AT_EMPTY_PATH: u64 = 0x1000;

/// 경로 인자를 절대 경로로 풀어요. dirfd가 AT_FDCWD면 지금 디렉터리 기준, 열린 디렉터리면 그 디렉터리 기준.
fn path_at(dirfd: i64, ptr: u64) -> Result<String, SysError> {
    let raw = c_string(ptr, 4096)?;
    if raw.is_empty() {
        return Err(SysError::NotFound);
    }
    let path = core::str::from_utf8(&raw).map_err(|_| SysError::NotFound)?;
    let base = if path.starts_with('/') || dirfd == AT_FDCWD {
        scheduler::with_current(|t| t.cwd.clone())
    } else {
        match syscall::handle(dirfd as u64)? {
            Handle::Dir { path, .. } => path,
            _ => return Err(SysError::NotDir),
        }
    };
    Ok(fs::resolve(&base, path))
}

/// /dev 아래의 특별한 이름. 램디스크에는 /dev가 없어서 여기서 알아봐요.
fn device(path: &str) -> Option<Handle> {
    match path {
        "/dev/null" => Some(Handle::Null),
        "/dev/tty" | "/dev/console" => Some(Handle::Console),
        _ => None,
    }
}

fn access(path: &str) -> SysResult {
    if device(path).is_some() || path == "/dev" {
        return Ok(0);
    }
    vfs::lookup(path).map(|_| 0)
}

fn chdir(path: String) -> SysResult {
    if !vfs::is_dir(vfs::lookup(&path)?)? {
        return Err(SysError::NotDir);
    }
    scheduler::with_group(|t| t.cwd = path.clone());
    Ok(0)
}

fn remove(path: &str, want_dir: bool) -> SysResult {
    let is_dir = vfs::is_dir(vfs::lookup(path)?)?;
    if is_dir && !want_dir {
        return Err(SysError::IsDir);
    }
    if !is_dir && want_dir {
        return Err(SysError::NotDir);
    }
    vfs::remove(path).map(|_| 0)
}

fn sys_getcwd(ptr: u64, size: u64) -> SysResult {
    let cwd = scheduler::with_current(|t| t.cwd.clone());
    if cwd.len() + 1 > size as usize {
        return Err(SysError::Range);
    }
    let mut bytes = Vec::from(cwd.as_bytes());
    bytes.push(0);
    write_user(ptr, &bytes)?;
    Ok(bytes.len() as u64) // 리눅스는 끝의 0까지 센 길이를 돌려줘요.
}

/// rename: 같은 이름으로 옮기기. 파일 시스템이 "옮기기"를 몰라서 파일은 복사한 뒤 원래 것을 지워요.
/// 디렉터리를 옮기는 건 아직 못 해요(EXDEV, "다른 장치라 못 옮김"으로 답해요. mv 같은 프로그램은 그러면 스스로 복사해요).
fn sys_rename(olddir: i64, old: u64, newdir: i64, new: u64) -> SysResult {
    let from = path_at(olddir, old)?;
    let to = path_at(newdir, new)?;
    let id = vfs::lookup(&from)?;
    if from == to {
        return Ok(0);
    }
    if vfs::is_dir(id)? {
        return Err(SysError::CrossDevice);
    }
    let data = vfs::read_all(&from)?;
    if let Ok(existing) = vfs::lookup(&to) {
        if vfs::is_dir(existing)? {
            return Err(SysError::IsDir);
        }
        vfs::remove(&to)?;
    }
    let target = vfs::create(&to)?;
    let mut done = 0;
    while done < data.len() {
        done += vfs::write(target, done, &data[done..])?;
    }
    vfs::remove(&from)?;
    Ok(0)
}

/// 파일 길이를 len으로. 우리 파일 시스템은 "0으로 비우기"만 알아서, 줄일 땐 비운 뒤 앞부분을 다시 써요.
fn truncate(id: FileId, len: u64) -> SysResult {
    let size = vfs::size(id)? as u64;
    if len == size {
        return Ok(0);
    }
    let mut data = alloc::vec![0u8; size.min(len) as usize];
    let n = vfs::read(id, 0, &mut data)?;
    data.truncate(n);
    data.resize(len as usize, 0);
    vfs::truncate(id)?;
    let mut done = 0;
    while done < data.len() {
        done += vfs::write(id, done, &data[done..])?;
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// 파일 열기, 읽기, 쓰기
// ---------------------------------------------------------------------------

const O_WRONLY: u64 = 1;
const O_RDWR: u64 = 2;
const O_ACCMODE: u64 = 3;
const O_CREAT: u64 = 0x40;
const O_EXCL: u64 = 0x80;
const O_TRUNC: u64 = 0x200;
const O_APPEND: u64 = 0x400;
const O_DIRECTORY: u64 = 0x1_0000;
const O_CLOEXEC: u64 = 0x8_0000;

pub(crate) fn set_cloexec(fd: u64, on: bool) {
    if fd >= 64 {
        return;
    }
    scheduler::with_current(|t| {
        let mut table = t.files.lock();
        if on {
            table.cloexec |= 1 << fd;
        } else {
            table.cloexec &= !(1 << fd);
        }
    });
}

fn sys_openat(dirfd: i64, ptr: u64, flags: u64, _mode: u64) -> SysResult {
    let path = path_at(dirfd, ptr)?;
    let mode = flags & O_ACCMODE;
    let writable = mode == O_WRONLY || mode == O_RDWR;
    let open = if let Some(dev) = device(&path) {
        OpenFile::new(dev)
    } else {
        let existing = vfs::lookup(&path);
        let file = match existing {
            Ok(_) if flags & O_CREAT != 0 && flags & O_EXCL != 0 => return Err(SysError::Exists),
            Ok(id) => id,
            Err(SysError::NotFound) if flags & O_CREAT != 0 => vfs::create(&path)?,
            Err(e) => return Err(e),
        };
        if vfs::is_dir(file)? {
            if writable {
                return Err(SysError::IsDir);
            }
            OpenFile::new(Handle::Dir { file, path })
        } else {
            if flags & O_DIRECTORY != 0 {
                return Err(SysError::NotDir);
            }
            if writable && flags & O_TRUNC != 0 {
                vfs::truncate(file)?;
            }
            // O_APPEND: 처음 위치를 파일 끝으로 둬요(같은 파일에 동시에 쓰는 프로그램이 없다는 가정).
            let offset = if flags & O_APPEND != 0 { vfs::size(file)? } else { 0 };
            OpenFile::with_offset(Handle::File { file, writable }, offset)
        }
    };
    let fd = syscall::alloc_fd(open)?;
    if flags & O_CLOEXEC != 0 {
        set_cloexec(fd, true);
    }
    Ok(fd)
}

fn sys_read(fd: u64, ptr: u64, len: u64) -> SysResult {
    let len = len.min(syscall::MAX_IO);
    match syscall::handle(fd)? {
        Handle::Null => Ok(0),
        // 리눅스에서는 터미널(1, 2번)에서도 읽을 수 있어요. 우리 화면은 키보드와 같은 곳이라 키보드에서 읽어요.
        Handle::Console => {
            let buf = syscall::user_bytes_mut(ptr, len)?;
            syscall::keyboard_read(buf)
        }
        _ => syscall::sys_read(fd, ptr, len),
    }
}

fn sys_write(fd: u64, ptr: u64, len: u64) -> SysResult {
    let len = len.min(syscall::MAX_IO);
    match syscall::handle(fd)? {
        Handle::Null => syscall::user_bytes(ptr, len).map(|_| len),
        Handle::Keyboard => {
            // 리눅스에서는 0번(터미널)에 써도 화면에 나와요.
            let bytes = syscall::user_bytes(ptr, len)?;
            console::console_write(bytes);
            Ok(len)
        }
        Handle::File { writable: false, .. } => Err(SysError::BadFd),
        _ => syscall::sys_write(fd, ptr, len),
    }
}

fn sys_pread(fd: u64, ptr: u64, len: u64, offset: u64) -> SysResult {
    match syscall::handle(fd)? {
        Handle::File { file, .. } => {
            let buf = syscall::user_bytes_mut(ptr, len.min(syscall::MAX_IO))?;
            vfs::read(file, offset as usize, buf).map(|n| n as u64)
        }
        Handle::Dir { .. } => Err(SysError::IsDir),
        _ => Err(SysError::Spipe),
    }
}

fn sys_pwrite(fd: u64, ptr: u64, len: u64, offset: u64) -> SysResult {
    match syscall::handle(fd)? {
        Handle::File { file, writable: true } => {
            let bytes = syscall::user_bytes(ptr, len.min(syscall::MAX_IO))?;
            vfs::write(file, offset as usize, bytes).map(|n| n as u64)
        }
        Handle::File { .. } => Err(SysError::BadFd),
        _ => Err(SysError::Spipe),
    }
}

/// readv/writev: 여러 조각(iovec: 주소, 길이)을 차례로. printf가 쌓아 둔 글자와 새 글자를 한 번에 쓸 때 musl이 써요.
fn sys_readv(fd: u64, iov: u64, count: u64) -> SysResult {
    let mut total = 0;
    for i in 0..count.min(1024) {
        let base = read_u64(iov + i * 16)?;
        let len = read_u64(iov + i * 16 + 8)?;
        if len == 0 {
            continue;
        }
        let n = match sys_read(fd, base, len) {
            Ok(n) => n,
            Err(e) if total == 0 => return Err(e),
            Err(_) => break,
        };
        total += n;
        if n < len {
            break;
        }
    }
    Ok(total)
}

fn sys_writev(fd: u64, iov: u64, count: u64) -> SysResult {
    // (15단계) 화면에 쓰는 writev는 조각들을 모아 한 번에 찍어요. 조각마다 따로 찍으면 다른 CPU의
    // 커널 메시지가 한 줄 한가운데(예: 글자와 줄바꿈 사이) 끼어들 수 있어요.
    if matches!(syscall::handle(fd)?, Handle::Console | Handle::Keyboard) {
        let mut all = alloc::vec::Vec::new();
        for i in 0..count.min(1024) {
            let base = read_u64(iov + i * 16)?;
            let len = read_u64(iov + i * 16 + 8)?;
            let room = (syscall::MAX_IO as usize).saturating_sub(all.len());
            let take = (len as usize).min(room);
            if take > 0 {
                all.extend_from_slice(syscall::user_bytes(base, take as u64)?);
            }
        }
        console::console_write(&all);
        return Ok(all.len() as u64);
    }
    let mut total = 0;
    for i in 0..count.min(1024) {
        let base = read_u64(iov + i * 16)?;
        let len = read_u64(iov + i * 16 + 8)?;
        if len == 0 {
            continue;
        }
        let n = match sys_write(fd, base, len) {
            Ok(n) => n,
            Err(e) if total == 0 => return Err(e),
            Err(_) => break,
        };
        total += n;
        if n < len {
            break;
        }
    }
    Ok(total)
}

fn sys_lseek(fd: u64, offset: i64, whence: u64) -> SysResult {
    let open = syscall::file(fd)?;
    let size = match &open.handle {
        Handle::File { file, .. } => vfs::size(*file)? as i64,
        Handle::Dir { .. } if offset == 0 && whence == 0 => {
            open.offset.store(0, Ordering::Relaxed);
            return Ok(0);
        }
        Handle::Null => return Ok(0),
        _ => return Err(SysError::Spipe),
    };
    let base = match whence {
        0 => 0,                                             // SEEK_SET
        1 => open.offset.load(Ordering::Relaxed) as i64,    // SEEK_CUR
        2 => size,                                          // SEEK_END
        _ => return Err(SysError::Invalid),
    };
    let new = base.checked_add(offset).ok_or(SysError::Invalid)?;
    if new < 0 {
        return Err(SysError::Invalid);
    }
    open.offset.store(new as usize, Ordering::Relaxed);
    Ok(new as u64)
}

fn sys_pipe2(out: u64, flags: u64) -> SysResult {
    c_out(out, 8)?;
    let mut fds = [0u64; 2];
    // 우리 pipe는 u64 두 칸에 적지만, 리눅스는 int(4바이트) 두 칸이에요. 커널 안에서 만들고 바꿔 적어요.
    let (r, w) = syscall::make_pipe()?;
    fds[0] = r;
    fds[1] = w;
    let mut bytes = [0u8; 8];
    bytes[..4].copy_from_slice(&(fds[0] as u32).to_le_bytes());
    bytes[4..].copy_from_slice(&(fds[1] as u32).to_le_bytes());
    if let Err(e) = write_user(out, &bytes) {
        let _ = syscall::sys_close(r);
        let _ = syscall::sys_close(w);
        return Err(e);
    }
    if flags & O_CLOEXEC != 0 {
        set_cloexec(r, true);
        set_cloexec(w, true);
    }
    // (15단계) pipe2(O_NONBLOCK): 두 끝 모두 기다리지 않게 열어요(전에는 이 깃발을 빠뜨렸어요).
    let nb = crate::task::O_NONBLOCK;
    if flags & nb as u64 != 0 {
        for fd in [r, w] {
            if let Ok(open) = syscall::file(fd) {
                open.flags.fetch_or(nb, core::sync::atomic::Ordering::Relaxed);
            }
        }
    }
    Ok(0)
}

const F_DUPFD: u64 = 0;
const F_GETFD: u64 = 1;
const F_SETFD: u64 = 2;
const F_GETFL: u64 = 3;
const F_SETFL: u64 = 4;
const F_GETLK: u64 = 5;
const F_SETLK: u64 = 6;
const F_SETLKW: u64 = 7;
const F_DUPFD_CLOEXEC: u64 = 1030;

fn sys_fcntl(fd: u64, cmd: u64, arg: u64) -> SysResult {
    let open = syscall::file(fd)?;
    match cmd {
        F_DUPFD | F_DUPFD_CLOEXEC => {
            let new = syscall::alloc_fd_from(open, arg as usize)?;
            if cmd == F_DUPFD_CLOEXEC {
                set_cloexec(new, true);
            }
            Ok(new)
        }
        F_GETFD => Ok((fd < 64 && scheduler::current_files().lock().cloexec & (1 << fd) != 0) as u64),
        F_SETFD => {
            set_cloexec(fd, arg & 1 != 0);
            Ok(0)
        }
        F_GETFL => Ok(match &open.handle {
            Handle::File { writable: true, .. } => O_RDWR,
            Handle::File { .. } | Handle::Dir { .. } | Handle::Keyboard | Handle::PipeRead(_) => 0,
            Handle::Console | Handle::PipeWrite(_) => O_WRONLY,
            _ => O_RDWR,
        } | (open.flags.load(core::sync::atomic::Ordering::Relaxed) & crate::task::O_NONBLOCK) as u64),
        // (12단계) O_NONBLOCK만 바꿀 수 있어요: 읽을 게 없으면 기다리지 않고 바로 EAGAIN.
        F_SETFL => {
            let nb = crate::task::O_NONBLOCK;
            if arg & nb as u64 != 0 {
                open.flags.fetch_or(nb, core::sync::atomic::Ordering::Relaxed);
            } else {
                open.flags.fetch_and(!nb, core::sync::atomic::Ordering::Relaxed);
            }
            Ok(0)
        }
        // 잠금: 프로세스끼리 같은 파일을 잠그며 쓰는 일이 아직 없어서 "잘 잠갔다"고만 해요.
        F_SETLK | F_SETLKW => Ok(0),
        F_GETLK => {
            // struct flock의 l_type(맨 앞 2바이트)을 F_UNLCK(2)로: 아무도 안 잠갔어요.
            write_user(arg, &2u16.to_le_bytes())?;
            Ok(0)
        }
        _ => Err(SysError::Invalid),
    }
}

/// getdents64: 열린 디렉터리의 항목을 리눅스 모양(linux_dirent64)으로 줘요. readdir()이 이걸 불러요.
///   u64 아이노드, i64 다음 위치, u16 이 항목의 길이, u8 종류(4 디렉터리, 8 파일), 이름, 0, (8바이트 정렬)
/// 어디까지 줬는지는 열린 파일의 offset에 "항목 번호"로 적어 둬요. "."과 ".."도 넣어요.
fn sys_getdents64(fd: u64, ptr: u64, len: u64) -> SysResult {
    let open = syscall::file(fd)?;
    let (dir, path) = match &open.handle {
        Handle::Dir { file, path } => (*file, path.clone()),
        _ => return Err(SysError::NotDir),
    };
    let mut entries: Vec<(u64, u8, String)> = Vec::new();
    entries.push((ino(dir), 4, String::from(".")));
    entries.push((1, 4, String::from("..")));
    for e in vfs::list(&path)? {
        let child = fs::resolve(&path, &e.name);
        let id = vfs::lookup(&child).map(ino).unwrap_or(0);
        entries.push((id, if e.is_dir { 4 } else { 8 }, e.name));
    }
    let start = open.offset.load(Ordering::Relaxed);
    let mut out: Vec<u8> = Vec::new();
    let mut next = start;
    for (i, (id, kind, name)) in entries.iter().enumerate().skip(start) {
        let reclen = (19 + name.len() + 1 + 7) & !7;
        if out.len() + reclen > len as usize {
            break;
        }
        let at = out.len();
        out.resize(at + reclen, 0);
        out[at..at + 8].copy_from_slice(&id.to_le_bytes());
        out[at + 8..at + 16].copy_from_slice(&((i + 1) as u64).to_le_bytes());
        out[at + 16..at + 18].copy_from_slice(&(reclen as u16).to_le_bytes());
        out[at + 18] = *kind;
        out[at + 19..at + 19 + name.len()].copy_from_slice(name.as_bytes());
        next = i + 1;
    }
    if out.is_empty() && next < entries.len() {
        return Err(SysError::Invalid); // 버퍼가 항목 하나도 못 담아요.
    }
    write_user(ptr, &out)?;
    open.offset.store(next, Ordering::Relaxed);
    Ok(out.len() as u64)
}

// ---------------------------------------------------------------------------
// stat
// ---------------------------------------------------------------------------

const S_IFIFO: u32 = 0o010000;
const S_IFCHR: u32 = 0o020000;
const S_IFDIR: u32 = 0o040000;
const S_IFREG: u32 = 0o100000;
const S_IFSOCK: u32 = 0o140000;

fn ino(id: FileId) -> u64 {
    match id {
        FileId::Ram(n) => n as u64 + 1,
        FileId::Disk(n) => n as u64 + 1,
    }
}

/// struct stat (x86_64, 144바이트)를 채워요.
fn write_stat(out: u64, dev: u64, ino: u64, mode: u32, size: u64, rdev: u64) -> SysResult {
    let mut b = [0u8; 144];
    b[0..8].copy_from_slice(&dev.to_le_bytes());
    b[8..16].copy_from_slice(&ino.to_le_bytes());
    b[16..24].copy_from_slice(&1u64.to_le_bytes()); // st_nlink
    b[24..28].copy_from_slice(&mode.to_le_bytes());
    // st_uid, st_gid = 0 (root)
    b[40..48].copy_from_slice(&rdev.to_le_bytes());
    b[48..56].copy_from_slice(&size.to_le_bytes());
    b[56..64].copy_from_slice(&4096u64.to_le_bytes()); // st_blksize
    b[64..72].copy_from_slice(&size.div_ceil(512).to_le_bytes()); // st_blocks (512바이트 단위)
    // 파일 시스템이 시각을 적어 두지 않아서, 세 시각 모두 "부팅한 때"로 해요.
    let boot = (crate::clock::now_ns() - crate::clock::uptime_ns()) / 1_000_000_000;
    for at in [72, 88, 104] {
        b[at..at + 8].copy_from_slice(&boot.to_le_bytes());
    }
    write_user(out, &b)?;
    Ok(0)
}

fn stat_id(id: FileId, out: u64) -> SysResult {
    let dev = match id { FileId::Ram(_) => 1, FileId::Disk(_) => 2 };
    if vfs::is_dir(id)? {
        write_stat(out, dev, ino(id), S_IFDIR | 0o755, 4096, 0)
    } else {
        write_stat(out, dev, ino(id), S_IFREG | 0o755, vfs::size(id)? as u64, 0)
    }
}

fn stat_handle(handle: &Handle, out: u64) -> SysResult {
    match handle {
        Handle::File { file, .. } | Handle::Dir { file, .. } => stat_id(*file, out),
        // 터미널은 "문자 장치". 리눅스의 /dev/tty1처럼 주 번호 4.
        Handle::Keyboard | Handle::Console => write_stat(out, 3, 1, S_IFCHR | 0o620, 0, 4 << 8 | 1),
        Handle::Null => write_stat(out, 3, 3, S_IFCHR | 0o666, 0, 1 << 8 | 3),
        Handle::PipeRead(p) | Handle::PipeWrite(p) => write_stat(out, 4, p.id, S_IFIFO | 0o600, 0, 0),
        Handle::Udp { .. } | Handle::Tcp { .. } | Handle::Socket(_) => write_stat(out, 5, 1, S_IFSOCK | 0o777, 0, 0),
        // 리눅스는 anon_inode: 종류 비트가 없는 파일로 보여요.
        Handle::Epoll(_) => write_stat(out, 6, 1, 0o600, 0, 0),
    }
}

fn stat_path(path: &str, out: u64) -> SysResult {
    if let Some(dev) = device(path) {
        return stat_handle(&dev, out);
    }
    if path == "/dev" {
        return write_stat(out, 3, 2, S_IFDIR | 0o755, 0, 0);
    }
    stat_id(vfs::lookup(path)?, out)
}

fn sys_fstat(fd: u64, out: u64) -> SysResult {
    let h = syscall::handle(fd)?;
    stat_handle(&h, out)
}

fn sys_newfstatat(dirfd: i64, ptr: u64, out: u64, flags: u64) -> SysResult {
    if flags & AT_EMPTY_PATH != 0 && c_string(ptr, 1).map(|s| s.is_empty()).unwrap_or(false) {
        if dirfd == AT_FDCWD {
            let cwd = scheduler::with_current(|t| t.cwd.clone());
            return stat_path(&cwd, out);
        }
        return sys_fstat(dirfd as u64, out);
    }
    let path = path_at(dirfd, ptr)?;
    stat_path(&path, out)
}

/// struct statfs (120바이트)
fn statfs(path: &str, out: u64) -> SysResult {
    let s = vfs::stat(path)?;
    let bs = s.block_size.max(1);
    let mut b = [0u8; 120];
    let fields: [u64; 7] = [
        if s.persistent == 1 { 0xEF53 } else { 0x0102_1994 }, // f_type: ext2처럼 / tmpfs처럼
        bs,
        s.total_bytes / bs,
        (s.total_bytes - s.used_bytes) / bs,
        (s.total_bytes - s.used_bytes) / bs,
        s.total_files,
        s.total_files.saturating_sub(s.used_files),
    ];
    for (i, v) in fields.iter().enumerate() {
        b[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
    }
    b[64..72].copy_from_slice(&30u64.to_le_bytes()); // f_namelen
    b[72..80].copy_from_slice(&bs.to_le_bytes()); // f_frsize
    write_user(out, &b)?;
    Ok(0)
}

// ---------------------------------------------------------------------------
// 터미널, poll
// ---------------------------------------------------------------------------

const TCGETS: u64 = 0x5401;
const TCSETS: u64 = 0x5402;
const TCSETSW: u64 = 0x5403;
const TCSETSF: u64 = 0x5404;
const TIOCGPGRP: u64 = 0x540f;
const TIOCSPGRP: u64 = 0x5410;
const TIOCGWINSZ: u64 = 0x5413;
const FIONREAD: u64 = 0x541b;
const FIONBIO: u64 = 0x5421;

fn sys_ioctl(fd: u64, request: u64, arg: u64) -> SysResult {
    let h = syscall::handle(fd)?;
    let tty = matches!(h, Handle::Keyboard | Handle::Console);
    match request {
        // isatty()는 이걸로 "터미널인가"를 봐요. 터미널이면 printf가 줄마다 내보내고, 아니면 모아서 내보내요.
        TIOCGWINSZ if tty => {
            let (cols, rows) = console::size();
            let mut b = [0u8; 8];
            b[0..2].copy_from_slice(&(rows as u16).to_le_bytes());
            b[2..4].copy_from_slice(&(cols as u16).to_le_bytes());
            write_user(arg, &b)?;
            Ok(0)
        }
        TCGETS if tty => {
            // 커널의 struct termios(36바이트). 줄 단위 입력(ICANON)과 메아리(ECHO)가 켜진 터미널이라고 답해요.
            let mut b = [0u8; 36];
            b[0..4].copy_from_slice(&0x0500u32.to_le_bytes()); // c_iflag: ICRNL | IXON
            b[4..8].copy_from_slice(&0x0005u32.to_le_bytes()); // c_oflag: OPOST | ONLCR
            b[8..12].copy_from_slice(&0x00bfu32.to_le_bytes()); // c_cflag: B38400 | CS8 | CREAD
            b[12..16].copy_from_slice(&0x8a3bu32.to_le_bytes()); // c_lflag: ISIG | ICANON | ECHO | ...
            b[17] = 3; // c_cc[VINTR] = Ctrl+C
            b[21] = 4; // c_cc[VEOF] = Ctrl+D
            write_user(arg, &b)?;
            Ok(0)
        }
        // 터미널 설정 바꾸기(글자 하나씩 읽기 등)는 아직 못 해요. "됐다"고만 답해요.
        TCSETS | TCSETSW | TCSETSF if tty => Ok(0),
        TIOCGPGRP if tty => {
            let fg = scheduler::foreground();
            write_user(arg, &(fg as u32).to_le_bytes())?;
            Ok(0)
        }
        TIOCSPGRP if tty => {
            let pgid = u32::from_le_bytes(syscall::user_bytes(arg, 4)?.try_into().unwrap());
            scheduler::set_foreground(pgid as u64);
            Ok(0)
        }
        // (12단계) 지금 바로 읽을 수 있는 바이트 수
        FIONREAD => {
            let n = match &h {
                Handle::Socket(sock) => crate::socket::pending(sock),
                Handle::PipeRead(p) => p.len(),
                _ => 0,
            };
            write_user(arg, &(n as u32).to_le_bytes())?;
            Ok(0)
        }
        // (12단계) FIONBIO: fcntl(O_NONBLOCK)와 같아요.
        FIONBIO => {
            let on = u32::from_le_bytes(syscall::user_bytes(arg, 4)?.try_into().unwrap()) != 0;
            let open = syscall::file(fd)?;
            let nb = crate::task::O_NONBLOCK;
            if on {
                open.flags.fetch_or(nb, core::sync::atomic::Ordering::Relaxed);
            } else {
                open.flags.fetch_and(!nb, core::sync::atomic::Ordering::Relaxed);
            }
            Ok(0)
        }
        _ => Err(SysError::NotTty),
    }
}

/// (12단계) 번호 하나가 지금 무엇을 할 수 있는지(poll의 revents 비트). events에 없는 것은 빼되,
/// 오류(ERR), 끊김(HUP), 잘못된 번호(NVAL)는 리눅스처럼 늘 알려 줘요.
fn c_int(v: u64) -> i64 {
    v as i32 as i64
}

/// (17단계) 이 번호를 기다리며 잠들 때 어떤 네트워크 일에 깨면 되는지(net::key_bit들).
/// 파이프·키보드는 자기 깨우기가 따로 있어 0, 모르는 것은 아무 네트워크 일에나(!0).
pub(crate) fn fd_net_mask(fd: u64) -> u64 {
    let Ok(open) = syscall::file(fd) else { return 0 };
    match &open.handle {
        Handle::Socket(sock) => crate::socket::net_mask(sock),
        Handle::Tcp { conn } => crate::net::key_bit(conn.id),
        Handle::Udp { .. } | Handle::Epoll(_) => !0,
        _ => 0,
    }
}

pub(crate) fn fd_revents(fd: u64, events: u16) -> u16 {
    use crate::socket::{POLLERR, POLLHUP, POLLIN, POLLNVAL, POLLOUT, POLLRDNORM, POLLWRNORM};
    let Ok(open) = syscall::file(fd) else { return POLLNVAL };
    let mut bits = match &open.handle {
        Handle::Keyboard | Handle::Console => {
            // 키보드는 한 줄이 다 들어와야 읽을 수 있어요. 뒤에서 도는 작업은 바로 "파일 끝"이라 읽을 수 있는 셈이에요.
            let fg = scheduler::foreground();
            let background = fg != 0 && scheduler::with_current(|t| t.pgid) != fg;
            POLLOUT | if crate::keyboard::has_line() || background { POLLIN } else { 0 }
        }
        Handle::File { .. } | Handle::Dir { .. } | Handle::Null => POLLIN | POLLOUT,
        Handle::PipeRead(p) => {
            let (data, _, _, writer_closed) = p.poll_state();
            (if data || writer_closed { POLLIN } else { 0 }) | if writer_closed { POLLHUP } else { 0 }
        }
        Handle::PipeWrite(p) => {
            let (_, room, reader_closed, _) = p.poll_state();
            if reader_closed { POLLOUT | POLLERR } else if room { POLLOUT } else { 0 }
        }
        Handle::Socket(sock) => crate::socket::poll_bits(sock),
        Handle::Epoll(ep) => if ep.any_ready() { POLLIN } else { 0 },
        Handle::Udp { id } => {
            let id = *id;
            POLLOUT | if crate::net::with_stack(|s| crate::net::udp::peek_len(s, id)).flatten().is_some() { POLLIN } else { 0 }
        }
        Handle::Tcp { conn } => {
            let (r, w, e, _) = crate::net::tcp::readiness(conn);
            (if r { POLLIN } else { 0 }) | (if w { POLLOUT } else { 0 }) | if e { POLLERR } else { 0 }
        }
    };
    if bits & POLLIN != 0 {
        bits |= POLLRDNORM;
    }
    if bits & POLLOUT != 0 {
        bits |= POLLWRNORM;
    }
    bits & (events | POLLERR | POLLHUP | POLLNVAL)
}

/// 마감 시각(틱). u64::MAX는 끝없이.
fn deadline_after_ticks(ticks: Option<u64>) -> u64 {
    match ticks {
        None => u64::MAX,
        Some(t) => now_tick().saturating_add(t),
    }
}

fn timespec_ticks(ptr: u64) -> Result<Option<u64>, SysError> {
    if ptr == 0 {
        return Ok(None);
    }
    let b = syscall::user_bytes(ptr, 16)?;
    let sec = u64::from_le_bytes(b[0..8].try_into().unwrap());
    let nsec = u64::from_le_bytes(b[8..16].try_into().unwrap());
    if (sec as i64) < 0 || nsec >= 1_000_000_000 {
        return Err(SysError::Invalid);
    }
    Ok(Some(sec.saturating_mul(1_000_000_000).saturating_add(nsec).div_ceil(TICK_NS)))
}

/// ppoll/pselect6의 "기다리는 동안만 쓸 시그널 마스크". 돌아갈 때 signal::deliver가 되돌려요.
pub(crate) fn swap_mask_for_wait_pub(set: u64) -> Result<(), SysError> {
    swap_mask_for_wait(set)
}

pub(crate) fn now_tick_pub() -> u64 {
    now_tick()
}

fn swap_mask_for_wait(set: u64) -> Result<(), SysError> {
    if set == 0 {
        return Ok(());
    }
    let mask = read_u64(set)? & !scheduler::UNBLOCKABLE_BITS;
    scheduler::with_current(|t| {
        if t.saved_mask.is_none() {
            t.saved_mask = Some(t.sigmask);
            crate::scheduler::attention();
        }
        t.sigmask = mask;
        crate::scheduler::attention();
    });
    Ok(())
}

/// poll(번호 목록, 개수, 시간 제한 ms): 목록 중 하나라도 준비될 때까지(또는 시간이 될 때까지) 기다려요.
/// struct pollfd: i32 fd | i16 events | i16 revents (8바이트)
/// 아무것도 준비되지 않았으면 잠들고, 파이프·키보드·네트워크에 일이 생길 때마다 깨어나 다시 봐요.
fn do_poll(fds: u64, count: u64, deadline: u64) -> SysResult {
    if count > 1024 {
        return Err(SysError::Invalid);
    }
    syscall::check_user(fds, count * 8, true)?;
    loop {
        let seq = scheduler::poll_seq();
        let mut ready = 0;
        let mut mask = 0u64;
        for i in 0..count {
            let at = fds + i * 8;
            let b = syscall::user_bytes(at, 8)?;
            let fd = i32::from_le_bytes(b[0..4].try_into().unwrap());
            let events = u16::from_le_bytes(b[4..6].try_into().unwrap());
            let revents = if fd < 0 { 0 } else { fd_revents(fd as u64, events) };
            if revents != 0 {
                ready += 1;
            } else if fd >= 0 {
                mask |= fd_net_mask(fd as u64);
            }
            write_user(at + 6, &revents.to_le_bytes())?;
        }
        if ready > 0 || now_tick() >= deadline {
            return Ok(ready);
        }
        if scheduler::signal_pending() {
            return Err(SysError::Interrupted);
        }
        scheduler::wait_for_poll_mask(deadline, seq, mask);
    }
}

fn sys_poll(fds: u64, count: u64, timeout_ms: u64) -> SysResult {
    let ms = timeout_ms as i32;
    let ticks = if ms < 0 { None } else { Some((ms as u64 * pic::TIMER_HZ as u64).div_ceil(1000)) };
    do_poll(fds, count, deadline_after_ticks(ticks))
}

fn sys_ppoll(fds: u64, count: u64, timeout: u64, sigmask: u64) -> SysResult {
    let deadline = deadline_after_ticks(timespec_ticks(timeout)?);
    swap_mask_for_wait(sigmask)?;
    do_poll(fds, count, deadline)
}

/// select(번호 수, 읽기 집합, 쓰기 집합, 예외 집합, 시간): poll과 같은데 번호를 비트 집합(fd_set)으로 줘요.
fn do_select(nfds: u64, sets: [u64; 3], deadline: u64) -> SysResult {
    use crate::socket::{POLLERR, POLLHUP, POLLIN, POLLNVAL, POLLOUT, POLLPRI};
    if nfds > 1024 {
        return Err(SysError::Invalid);
    }
    let words = nfds.div_ceil(64) as usize;
    let mut want = [[0u64; 16]; 3];
    for (k, &ptr) in sets.iter().enumerate() {
        if ptr != 0 {
            for w in 0..words {
                want[k][w] = read_u64(ptr + w as u64 * 8)?;
            }
        }
    }
    loop {
        let seq = scheduler::poll_seq();
        let mut mask = 0u64;
        let mut got = [[0u64; 16]; 3];
        let mut count = 0;
        for fd in 0..nfds as usize {
            let (w, bit) = (fd / 64, 1u64 << (fd % 64));
            let asked = [want[0][w] & bit != 0, want[1][w] & bit != 0, want[2][w] & bit != 0];
            if !asked.iter().any(|&a| a) {
                continue;
            }
            let r = fd_revents(fd as u64, POLLIN | POLLOUT | POLLPRI);
            mask |= fd_net_mask(fd as u64);
            if r & POLLNVAL != 0 {
                return Err(SysError::BadFd);
            }
            let hits = [r & (POLLIN | POLLHUP | POLLERR) != 0, r & (POLLOUT | POLLERR) != 0, r & POLLPRI != 0];
            for k in 0..3 {
                if asked[k] && hits[k] {
                    got[k][w] |= bit;
                    count += 1;
                }
            }
        }
        if count > 0 || now_tick() >= deadline {
            for (k, &ptr) in sets.iter().enumerate() {
                if ptr != 0 {
                    for w in 0..words {
                        write_user(ptr + w as u64 * 8, &got[k][w].to_le_bytes())?;
                    }
                }
            }
            return Ok(count);
        }
        if scheduler::signal_pending() {
            return Err(SysError::Interrupted);
        }
        scheduler::wait_for_poll_mask(deadline, seq, mask);
    }
}

fn sys_select(nfds: u64, r: u64, w: u64, e: u64, timeout: u64) -> SysResult {
    let ticks = if timeout == 0 {
        None
    } else {
        let b = syscall::user_bytes(timeout, 16)?;
        if (i64::from_le_bytes(b[0..8].try_into().unwrap())) < 0 {
            return Err(SysError::Invalid);
        }
        Some(read_timeval_ticks(b))
    };
    let result = do_select(nfds, [r, w, e], deadline_after_ticks(ticks));
    if timeout != 0 && result == Ok(0) {
        write_user(timeout, &[0u8; 16])?; // 리눅스처럼 남은 시간(0)을 적어요.
    }
    result
}

fn sys_pselect6(nfds: u64, r: u64, w: u64, e: u64, timeout: u64, sig: u64) -> SysResult {
    let deadline = deadline_after_ticks(timespec_ticks(timeout)?);
    if sig != 0 {
        // 여섯째 인자는 { 마스크 주소, 마스크 크기 } 묶음이에요.
        let set = read_u64(sig)?;
        swap_mask_for_wait(set)?;
    }
    do_select(nfds, [r, w, e], deadline)
}

// ---------------------------------------------------------------------------
// 메모리: brk, mmap, munmap, mprotect
// ---------------------------------------------------------------------------

/// brk(주소): 프로그램 끝 바로 뒤의 "데이터 영역 끝"을 옮겨요. musl의 malloc이 작은 메모리를 받을 때 써요.
/// 0이나 이상한 값을 주면 지금 끝을 돌려줘요(리눅스와 같아요). 페이지는 쓸 때 붙어요.
fn sys_brk(addr: u64) -> SysResult {
    let (l4, start, end) = scheduler::with_current(|t| t.user.as_ref().map(|u| { let m = u.mm(); (u.l4, m.brk_start, m.brk_end) })).ok_or(SysError::Invalid)?;
    if addr < start || addr > start + process::BRK_MAX || start == 0 {
        return Ok(end);
    }
    let old_top = vm::page_up(end);
    let new_top = vm::page_up(addr);
    // 늘릴 곳이 다른 것(mmap 등)과 겹치면 거절해요.
    if new_top > old_top {
        let clash = scheduler::with_current(|t| {
            t.user.as_ref().unwrap().mm().regions.iter().any(|r| r.kind != Kind::Brk && r.start < new_top && r.end > old_top)
        });
        if clash {
            return Ok(end);
        }
    }
    if new_top < old_top {
        vm::unmap_range(l4, new_top, old_top);
    }
    scheduler::with_current(|t| {
        let u = t.user.as_mut().unwrap();
        let mut mm = u.mm();
        mm.brk_end = addr;
        vm::remove_range(&mut mm.regions, start, start + process::BRK_MAX);
        if new_top > start {
            vm::insert(&mut mm.regions, Region { start, end: new_top, flags: memory::USER | memory::WRITABLE | memory::NO_EXECUTE, kind: Kind::Brk });
        }
    });
    Ok(addr)
}

const MAP_SHARED: u64 = 0x01;
const MAP_FIXED: u64 = 0x10;
const MAP_ANONYMOUS: u64 = 0x20;
const MAP_FIXED_NOREPLACE: u64 = 0x10_0000;

/// mmap: 메모리를 받아요. 익명(MAP_ANONYMOUS)이면 0으로 찬 메모리, 아니면 파일 내용.
/// 익명 메모리는 페이지를 바로 붙이지 않고 쓸 때 붙여요(vm.rs). 그래서 커다랗게 받아도 쓴 만큼만 들어요.
/// 파일은 지금 바로 복사해 넣어요(MAP_PRIVATE: 바꿔도 파일은 그대로). MAP_SHARED로 파일을 쓰는 건 아직 못 해요.
fn sys_mmap(addr: u64, len: u64, prot: u64, flags: u64, fd: u64, offset: u64) -> SysResult {
    if len == 0 || offset % PAGE_SIZE != 0 {
        return Err(SysError::Invalid);
    }
    let len = vm::page_up(len);
    let anonymous = flags & MAP_ANONYMOUS != 0;
    let file = if anonymous {
        None
    } else {
        match syscall::handle(fd)? {
            Handle::File { file, writable } => {
                if flags & MAP_SHARED != 0 && prot & 2 != 0 {
                    // 공유 쓰기 매핑: 쓴 내용이 파일로 돌아가야 하는데, 그걸 아직 못 해요.
                    let _ = writable;
                    return Err(SysError::NoDevice);
                }
                Some(file)
            }
            _ => return Err(SysError::NoDevice),
        }
    };
    crate::security::check_wx(prot, "mmap")?;
    let page_flags = vm::prot_to_flags(prot);
    let region = |start: u64| Region { start, end: start + len, flags: page_flags, kind: Kind::Mmap };
    let fixed = flags & (MAP_FIXED | MAP_FIXED_NOREPLACE) != 0;
    let (l4, start) = if fixed {
        if addr % PAGE_SIZE != 0 || addr < USER_START || addr.checked_add(len).map_or(true, |e| e > USER_STACK_GUARD) {
            return Err(SysError::Invalid);
        }
        let l4 = scheduler::with_current(|t| t.user.as_ref().map(|u| u.l4)).ok_or(SysError::Invalid)?;
        if flags & MAP_FIXED_NOREPLACE != 0 {
            let used = scheduler::with_current(|t| t.user.as_ref().unwrap().mm().regions.iter().any(|r| r.start < addr + len && r.end > addr));
            if used {
                return Err(SysError::Exists);
            }
        }
        vm::unmap_range(l4, addr, addr + len);
        scheduler::with_current(|t| vm::insert(&mut t.user.as_ref().unwrap().mm().regions, region(addr)));
        (l4, addr)
    } else {
        // (13단계) 빈 곳 찾기와 그 자리 차지하기를 한 번에 해요. 그 사이에 다른 스레드가 같은 자리를 가져가지 않게요.
        scheduler::with_current(|t| {
            let u = t.user.as_ref().unwrap();
            let mut mm = u.mm();
            let gap = vm::find_gap(&mm.regions, len, mm.mmap_base)?;
            vm::insert(&mut mm.regions, region(gap));
            Some((u.l4, gap))
        })
        .ok_or(SysError::NoMemory)?
    };
    if let Some(file) = file {
        // 파일 내용을 지금 복사해 넣어요. 페이지를 붙일 땐 쓰기 가능으로 붙였다가 끝나고 원래 권한으로 바꿔요.
        let size = vfs::size(file)? as u64;
        let mut page = start;
        let mut added = 0;
        while page < start + len {
            let file_at = offset + (page - start);
            if page_flags != 0 && file_at < size {
                let frame = memory::alloc_zeroed_frame().ok_or(SysError::NoMemory)?;
                let buf = unsafe { core::slice::from_raw_parts_mut(memory::phys_to_virt(frame) as *mut u8, PAGE_SIZE as usize) };
                vfs::read(file, file_at as usize, buf)?;
                memory::map(l4, page, frame, page_flags).map_err(|_| SysError::NoMemory)?;
                added += 1;
            }
            page += PAGE_SIZE;
        }
        scheduler::with_current(|t| t.user.as_ref().unwrap().mm().pages += added);
    }
    Ok(start)
}

fn sys_munmap(addr: u64, len: u64) -> SysResult {
    if addr % PAGE_SIZE != 0 || len == 0 {
        return Err(SysError::Invalid);
    }
    let end = addr.checked_add(vm::page_up(len)).ok_or(SysError::Invalid)?;
    if addr < USER_START || end > USER_END {
        return Err(SysError::Invalid);
    }
    let l4 = scheduler::with_current(|t| t.user.as_ref().map(|u| u.l4)).ok_or(SysError::Invalid)?;
    vm::unmap_range(l4, addr, end);
    scheduler::with_current(|t| vm::remove_range(&mut t.user.as_ref().unwrap().mm().regions, addr, end));
    Ok(0)
}

fn sys_mprotect(addr: u64, len: u64, prot: u64) -> SysResult {
    if addr % PAGE_SIZE != 0 {
        return Err(SysError::Invalid);
    }
    let end = addr.checked_add(vm::page_up(len)).ok_or(SysError::Invalid)?;
    if addr < USER_START || end > USER_END {
        return Err(SysError::NoMemory);
    }
    crate::security::check_wx(prot, "mprotect")?;
    let flags = vm::prot_to_flags(prot);
    let l4 = scheduler::with_current(|t| t.user.as_ref().map(|u| u.l4)).ok_or(SysError::Invalid)?;
    let mut page = addr;
    while page < end {
        memory::protect_user(l4, page, flags);
        page += PAGE_SIZE;
    }
    scheduler::with_current(|t| vm::set_flags(&mut t.user.as_ref().unwrap().mm().regions, addr, end, flags));
    Ok(0)
}

// ---------------------------------------------------------------------------
// (12단계) 시그널
// ---------------------------------------------------------------------------

fn sys_rt_sigaction(sig: u64, act: u64, old: u64) -> SysResult {
    if sig == 0 || sig > 64 || ((sig == 9 || sig == 19) && act != 0) {
        return Err(SysError::Invalid);
    }
    let current = scheduler::with_current(|t| t.sigactions[sig as usize]);
    if old != 0 {
        let mut b = [0u8; 32];
        b[0..8].copy_from_slice(&current.handler.to_le_bytes());
        b[8..16].copy_from_slice(&current.flags.to_le_bytes());
        b[16..24].copy_from_slice(&current.restorer.to_le_bytes());
        b[24..32].copy_from_slice(&current.mask.to_le_bytes());
        write_user(old, &b)?;
    }
    if act != 0 {
        let b = syscall::user_bytes(act, 32)?;
        let word = |i: usize| u64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap());
        let new = SigAction { handler: word(0), flags: word(1), restorer: word(2), mask: word(3) & !scheduler::UNBLOCKABLE_BITS };
        // (13단계) 처리 방법은 프로세스 전체의 것이라 스레드 모두에 적어요.
        scheduler::with_group(|t| {
            t.sigactions[sig as usize] = new;
            if sig == scheduler::SIGINT {
                t.ignore_sigint = new.handler == 1;
            }
            // 무시로 바꾸면 이미 와서 기다리던 그 시그널도 버려요(POSIX).
            if scheduler::disposition(t, sig) == scheduler::Disposition::Ignore {
                t.pending &= !scheduler::sig_bit(sig);
            }
        });
    }
    Ok(0)
}

fn sys_rt_sigprocmask(how: u64, set: u64, old: u64) -> SysResult {
    let current = scheduler::with_current(|t| t.sigmask);
    if old != 0 {
        write_user(old, &current.to_le_bytes())?;
    }
    if set != 0 {
        let s = read_u64(set)?;
        let new = match how {
            0 => current | s,  // SIG_BLOCK
            1 => current & !s, // SIG_UNBLOCK
            2 => s,            // SIG_SETMASK
            _ => return Err(SysError::Invalid),
        };
        // SIGKILL, SIGSTOP은 막을 수 없어요. 막기를 풀어 준 시그널이 와 있었다면 돌아갈 때 처리해요(deliver).
        scheduler::with_current(|t| t.sigmask = new & !scheduler::UNBLOCKABLE_BITS);
        crate::scheduler::attention();
    }
    Ok(0)
}

/// rt_sigsuspend(마스크): 마스크를 잠깐 바꾸고 처리할 시그널이 올 때까지 자요.
/// 처리 함수가 끝나면 원래 마스크로 돌아오고 EINTR을 돌려줘요.
fn sys_rt_sigsuspend(set: u64) -> SysResult {
    let mask = read_u64(set)? & !scheduler::UNBLOCKABLE_BITS;
    scheduler::with_current(|t| {
        if t.saved_mask.is_none() {
            t.saved_mask = Some(t.sigmask);
            crate::scheduler::attention();
        }
        t.sigmask = mask;
        crate::scheduler::attention();
    });
    loop {
        if scheduler::signal_pending() {
            return Err(SysError::Interrupted);
        }
        scheduler::wait_for_signal();
    }
}

/// rt_sigtimedwait(집합, siginfo, 시간 제한): 집합 안의 시그널이 올 때까지 기다렸다가 받아 가요(처리 함수 없이).
fn sys_rt_sigtimedwait(set: u64, info: u64, timeout: u64) -> SysResult {
    let set = read_u64(set)? & !scheduler::UNBLOCKABLE_BITS;
    let deadline = if timeout != 0 {
        let b = syscall::user_bytes(timeout, 16)?;
        let sec = u64::from_le_bytes(b[0..8].try_into().unwrap());
        let nsec = u64::from_le_bytes(b[8..16].try_into().unwrap());
        let tick = 1_000_000_000 / pic::TIMER_HZ as u64;
        crate::interrupts::TICKS.load(core::sync::atomic::Ordering::Relaxed) + (sec * 1_000_000_000 + nsec).div_ceil(tick)
    } else {
        u64::MAX
    };
    loop {
        let got = scheduler::with_current(|t| {
            let ready = t.pending & set;
            if ready == 0 {
                t.sigwait = set;
                return None;
            }
            let sig = ready.trailing_zeros() as u64 + 1;
            t.pending &= !scheduler::sig_bit(sig);
            t.sigwait = 0;
            Some((sig, t.siginfo[sig as usize]))
        });
        if let Some((sig, si)) = got {
            if info != 0 {
                let mut b = [0u8; 128];
                b[0..4].copy_from_slice(&(sig as i32).to_le_bytes());
                b[8..12].copy_from_slice(&si.code.to_le_bytes());
                b[16..20].copy_from_slice(&si.pid.to_le_bytes());
                write_user(info, &b)?;
            }
            return Ok(sig);
        }
        let now = crate::interrupts::TICKS.load(core::sync::atomic::Ordering::Relaxed);
        let stop = if now >= deadline {
            Some(SysError::Again)
        } else if scheduler::signal_pending() {
            Some(SysError::Interrupted)
        } else {
            None
        };
        if let Some(e) = stop {
            scheduler::with_current(|t| t.sigwait = 0);
            return Err(e);
        }
        if deadline == u64::MAX { scheduler::wait_for_signal() } else { scheduler::sleep(deadline - now) }
    }
}

/// sigaltstack(새 스택, 옛 스택). stack_t = { ss_sp, ss_flags(int), ss_size }
fn sys_sigaltstack(new: u64, old: u64, rsp: u64) -> SysResult {
    let alt = scheduler::with_current(|t| t.altstack);
    let on = crate::signal::altstack_flags(&alt, rsp) == crate::signal::SS_ONSTACK;
    if old != 0 {
        let mut b = [0u8; 24];
        b[0..8].copy_from_slice(&alt.sp.to_le_bytes());
        b[8..12].copy_from_slice(&crate::signal::altstack_flags(&alt, rsp).to_le_bytes());
        b[16..24].copy_from_slice(&alt.size.to_le_bytes());
        write_user(old, &b)?;
    }
    if new != 0 {
        let b = syscall::user_bytes(new, 24)?;
        let sp = u64::from_le_bytes(b[0..8].try_into().unwrap());
        let flags = u32::from_le_bytes(b[8..12].try_into().unwrap());
        let size = u64::from_le_bytes(b[16..24].try_into().unwrap());
        if on {
            return Err(SysError::Perm); // 그 스택 위에서 처리 함수가 도는 중에는 못 바꿔요.
        }
        let disabled = flags & crate::signal::SS_DISABLE != 0;
        if flags & !(crate::signal::SS_DISABLE | crate::signal::SS_ONSTACK | 0x8000_0000) != 0 {
            return Err(SysError::Invalid);
        }
        if !disabled && size < crate::signal::MINSIGSTKSZ {
            return Err(SysError::NoMemory);
        }
        let alt = crate::task::AltStack { sp, size, disabled };
        scheduler::with_current(|t| t.altstack = alt);
    }
    Ok(0)
}

const TICK_NS: u64 = 1_000_000_000 / pic::TIMER_HZ as u64;

fn now_tick() -> u64 {
    crate::interrupts::TICKS.load(core::sync::atomic::Ordering::Relaxed)
}

/// alarm(초): 그만큼 뒤에 SIGALRM. 0이면 취소. 앞서 걸어 둔 알람의 남은 초를 돌려줘요.
fn sys_alarm(secs: u64) -> u64 {
    let now = now_tick();
    let hz = pic::TIMER_HZ as u64;
    scheduler::with_current(|t| {
        let left = if t.alarm_at > now { (t.alarm_at - now).div_ceil(hz) } else { 0 };
        t.alarm_at = if secs == 0 { 0 } else { now + secs.min(1 << 32) * hz };
        scheduler::note_deadline(t.alarm_at);
        t.alarm_interval = 0;
        left
    })
}

fn itimerval(interval_ticks: u64, value_ticks: u64) -> [u8; 32] {
    let mut b = [0u8; 32];
    b[0..16].copy_from_slice(&timeval(interval_ticks * TICK_NS));
    b[16..32].copy_from_slice(&timeval(value_ticks * TICK_NS));
    b
}

fn read_timeval_ticks(b: &[u8]) -> u64 {
    let sec = u64::from_le_bytes(b[0..8].try_into().unwrap());
    let usec = u64::from_le_bytes(b[8..16].try_into().unwrap());
    (sec.saturating_mul(1_000_000_000) + usec * 1000).div_ceil(TICK_NS)
}

/// getitimer/setitimer: ITIMER_REAL(0)만 돼요(벽시계 시간으로 SIGALRM).
fn sys_getitimer(which: u64, out: u64) -> SysResult {
    if which != 0 {
        return Err(SysError::Invalid);
    }
    let now = now_tick();
    let (interval, at) = scheduler::with_current(|t| (t.alarm_interval, t.alarm_at));
    write_user(out, &itimerval(interval, at.saturating_sub(now)))?;
    Ok(0)
}

fn sys_setitimer(which: u64, new: u64, old: u64) -> SysResult {
    if which != 0 {
        return Err(SysError::Invalid);
    }
    if old != 0 {
        sys_getitimer(0, old)?;
    }
    if new != 0 {
        let b = syscall::user_bytes(new, 32)?;
        let interval = read_timeval_ticks(&b[0..16]);
        let value = read_timeval_ticks(&b[16..32]);
        let now = now_tick();
        scheduler::with_current(|t| {
            t.alarm_at = if value == 0 { 0 } else { now + value };
            scheduler::note_deadline(t.alarm_at);
            t.alarm_interval = interval;
        });
    }
    Ok(0)
}

/// kill(pid, sig): pid > 0 그 프로세스, 0 내 그룹, -n 그룹 n.
fn sys_kill(pid: i64, sig: u64) -> SysResult {
    if sig > 64 {
        return Err(SysError::Invalid);
    }
    let target = match pid {
        0 => -(scheduler::with_current(|t| t.pgid) as i64),
        -1 => return Err(SysError::Perm),
        p => p,
    };
    let r = scheduler::signal_ex(target, sig, 0)?;
    if r.current_terminated {
        // 자기 자신에게 보냈고 기본 동작이 끝내기예요(abort()의 SIGABRT 등). 지금 끝내요.
        scheduler::exit_current(-(sig as i64));
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// 프로세스: clone, execve, wait4
// ---------------------------------------------------------------------------

const CLONE_VM: u64 = 0x100;
const CLONE_SIGHAND: u64 = 0x800;
const CLONE_VFORK: u64 = 0x4000;
const CLONE_THREAD: u64 = 0x1_0000;
const CLONE_SETTLS: u64 = 0x8_0000;
pub(crate) const CLONE_PARENT_SETTID: u64 = 0x10_0000;
pub(crate) const CLONE_CHILD_CLEARTID: u64 = 0x20_0000;
pub(crate) const CLONE_CHILD_SETTID: u64 = 0x100_0000;

/// clone: musl은 fork(), posix_spawn()(system, popen이 써요), 그리고 (13단계) pthread_create를 이걸로 만들어요.
/// 인자: clone(flags, 새 스택, parent_tid 주소, child_tid 주소, tls)
///
/// CLONE_THREAD가 있으면 "같은 프로세스의 새 스레드"예요: 주소 공간(CLONE_VM), 파일 표(CLONE_FILES),
/// 시그널 처리 방법(CLONE_SIGHAND), 지금 디렉터리(CLONE_FS)를 함께 쓰고, 프로세스 번호(getpid)도 같아요.
/// 다른 점은 스레드 번호(gettid), 스택(newsp), FS 기준 주소(tls, 스레드 지역 변수), 시그널 마스크, 커널 스택이에요.
/// 새 스레드는 부모와 똑같은 레지스터로 syscall 바로 다음에서 시작하고 rax = 0을 받아요(fork와 같아요).
/// musl의 __clone은 새 스택에 (시작 함수, 인자)를 미리 놓아 두고, 0을 받은 쪽이 그걸 꺼내 불러요.
///
/// CLONE_THREAD가 없으면 예전처럼 fork로 복제해요. CLONE_VM|CLONE_VFORK(posix_spawn)는 원래 "부모 메모리를
/// 같이 쓰며 자식이 exec할 때까지 부모를 재우기"지만, copy-on-write로 복제해도 자식이 하는 일(따로 받은
/// 스택에서 exec 하기)은 똑같이 돼요.
fn sys_clone(regs: &Registers, flags: u64, stack: u64, ptid: u64, ctid: u64, tls: u64) -> SysResult {
    let settls = if flags & CLONE_SETTLS != 0 { Some(tls) } else { None };
    if flags & CLONE_THREAD != 0 {
        // 리눅스 규칙: 스레드는 시그널 처리 방법을, 시그널 처리 방법은 주소 공간을 함께 써야 해요.
        if flags & CLONE_SIGHAND == 0 || flags & CLONE_VM == 0 || stack == 0 {
            return Err(SysError::Invalid);
        }
        return syscall::clone_thread(regs, flags, stack, ptid, ctid, settls);
    }
    let _ = CLONE_VFORK;
    let stack = if stack != 0 { Some(stack) } else { None };
    let pid = syscall::fork_with(regs, stack, settls)?;
    if flags & CLONE_PARENT_SETTID != 0 && ptid != 0 {
        let _ = write_user(ptid, &(pid as u32).to_le_bytes());
    }
    Ok(pid)
}

fn sys_execve(regs: &mut Registers, path: u64, argv: u64, envp: u64) -> SysResult {
    let path = c_string(path, 4096)?;
    let path = String::from_utf8(path).map_err(|_| SysError::NotFound)?;
    let mut total = 0;
    let mut argv = c_string_array(argv, &mut total)?;
    let envp = c_string_array(envp, &mut total)?;
    if argv.is_empty() {
        argv.push(Vec::from(path.as_bytes()));
    }
    let cwd = scheduler::with_current(|t| t.cwd.clone());
    let image = process::exec(&cwd, &path, process::Args::from_argv(argv, envp))?;
    syscall::set_new_image(regs, &image);
    Ok(0)
}

/// 종료 코드를 리눅스의 wait 상태 값으로 바꿔요.
///   보통으로 끝남: (코드 & 0xff) << 8        WIFEXITED, WEXITSTATUS
///   시그널로 끝남: 시그널 번호                WIFSIGNALED, WTERMSIG
/// 우리 OS는 시그널로 끝난 것을 음수 코드(-9, -11 ...)로 적어요.
fn wait_status(code: i64) -> u32 {
    if (-64..=-1).contains(&code) {
        (-code) as u32
    } else {
        ((code as u64 & 0xff) << 8) as u32
    }
}

fn sys_wait4(pid: i64, status: u64, options: u64) -> SysResult {
    if status != 0 {
        c_out(status, 4)?;
    }
    // 0(같은 그룹 아무나)이나 -그룹 번호는 "아무 자식"으로 봐요.
    let pid = if pid <= 0 { -1 } else { pid };
    match scheduler::waitpid(pid, options & 1 != 0)? {
        Some((child, code)) => {
            if status != 0 {
                write_user(status, &wait_status(code).to_le_bytes())?;
            }
            Ok(child)
        }
        None => Ok(0),
    }
}

fn getpgid(pid: u64) -> SysResult {
    let me = scheduler::current_tgid();
    if pid == 0 || pid == me {
        return Ok(scheduler::with_current(|t| t.pgid));
    }
    let mut found = None;
    scheduler::with_each(|t| {
        if t.tgid == pid && t.is_user() {
            found = Some(t.pgid);
        }
    });
    found.ok_or(SysError::NoProcess)
}

fn sys_arch_prctl(code: u64, addr: u64) -> SysResult {
    const ARCH_SET_FS: u64 = 0x1002;
    const ARCH_GET_FS: u64 = 0x1003;
    match code {
        ARCH_SET_FS => {
            // 표준 형태(canonical)가 아닌 주소를 넣으면 CPU가 예외를 내요. 사용자 공간 안만 받아요.
            if addr >= USER_END {
                return Err(SysError::Perm);
            }
            scheduler::with_current(|t| t.user.as_mut().unwrap().fs_base = addr);
            crate::task::write_fs_base(addr);
            Ok(0)
        }
        ARCH_GET_FS => {
            let v = scheduler::with_current(|t| t.user.as_ref().unwrap().fs_base);
            write_user(addr, &v.to_le_bytes())?;
            Ok(0)
        }
        _ => Err(SysError::Invalid),
    }
}

/// (13단계) futex(주소, op, val, timeout 또는 val2, addr2, val3): 스레드들이 "기다리기와 깨우기"를 하는 곳.
///
/// pthread의 뮤텍스, 조건 변수, join은 모두 사용자 메모리의 정수 하나(u32)로 만들어져 있어요. 대개는
/// 원자 명령(lock cmpxchg)만으로 커널에 오지 않고 끝나요. 다툼이 생겼을 때만 커널에 와요.
///   FUTEX_WAIT(0):  *addr가 아직 val이면 잠들어요. 확인과 잠들기 사이에 WAKE를 놓치지 않게 인터럽트를 끈 채로 해요.
///                    다르면 바로 EAGAIN. 시간 제한(상대 시간 timespec)이 지나면 ETIMEDOUT, 시그널이 오면 EINTR.
///   FUTEX_WAKE(1):  addr에서 자는 스레드를 val개까지 깨워요. 깨운 수를 돌려줘요.
///   FUTEX_REQUEUE(3), FUTEX_CMP_REQUEUE(4): val개 깨우고 나머지 val2개는 addr2의 줄로 옮겨요.
///   FUTEX_WAKE_OP(5): addr에서 깨우고, addr2의 값을 바꾼 뒤 조건이 맞으면 addr2에서도 깨워요.
///   FUTEX_WAIT_BITSET(9), FUTEX_WAKE_BITSET(10): 시간 제한이 절대 시각이에요. 비트 집합은 "모두"로만 봐요.
/// FUTEX_PRIVATE_FLAG(128)는 "이 프로세스 안에서만"이라는 뜻인데, 우리는 언제나 (주소 공간, 주소)로 구별해서 같아요.
/// 기다리는 스레드는 주소 공간(L4)과 가상 주소로 찾아요. 같은 프로세스의 스레드는 L4가 같아요.
fn sys_futex(addr: u64, op: u64, val: u64, timeout: u64, addr2: u64, val3: u64) -> SysResult {
    const FUTEX_CLOCK_REALTIME: u64 = 256;
    let cmd = op & 0x7f;
    if addr % 4 != 0 {
        return Err(SysError::Invalid);
    }
    let l4 = scheduler::with_current(|t| t.user.as_ref().map(|u| u.l4)).ok_or(SysError::Invalid)?;
    match cmd {
        0 | 9 => {
            if cmd == 9 && val3 as u32 == 0 {
                return Err(SysError::Invalid);
            }
            let tick = 1_000_000_000 / pic::TIMER_HZ as u64;
            let now_tick = now_tick();
            let until = if timeout == 0 {
                u64::MAX
            } else {
                let b = syscall::user_bytes(timeout, 16)?;
                let sec = i64::from_le_bytes(b[0..8].try_into().unwrap());
                let nsec = i64::from_le_bytes(b[8..16].try_into().unwrap());
                if sec < 0 || !(0..1_000_000_000).contains(&nsec) {
                    return Err(SysError::Invalid);
                }
                let mut ns = sec as u64 * 1_000_000_000 + nsec as u64;
                if cmd == 9 {
                    // WAIT_BITSET: 절대 시각(CLOCK_MONOTONIC, 또는 FUTEX_CLOCK_REALTIME이면 벽시계)
                    let now = if op & FUTEX_CLOCK_REALTIME != 0 { crate::clock::now_ns() } else { crate::clock::uptime_ns() };
                    ns = ns.saturating_sub(now);
                }
                now_tick + ns.div_ceil(tick)
            };
            loop {
                // 값 확인과 잠들기를 인터럽트를 끈 채로: 그 사이에 다른 스레드가 값을 바꾸고 WAKE하면 놓치니까요.
                let r = crate::interrupts::without_interrupts(|| -> Result<Option<bool>, SysError> {
                    let now = u32::from_le_bytes(syscall::user_bytes(addr, 4)?.try_into().unwrap());
                    if now as u64 != val & 0xffff_ffff {
                        return Err(SysError::Again);
                    }
                    if scheduler::signal_pending() {
                        return Err(SysError::Interrupted);
                    }
                    if crate::interrupts::TICKS.load(Ordering::Relaxed) >= until {
                        return Err(SysError::TimedOut);
                    }
                    Ok(Some(scheduler::futex_sleep(l4, addr, until)))
                })?;
                if r == Some(true) {
                    return Ok(0);
                }
                // 시간이 다 됐거나 시그널: 다시 돌면서 확인해요. 값이 바뀌어 있으면 EAGAIN 대신 0을 줘요
                // (깨워 준 쪽이 값을 바꾼 뒤 WAKE했는데 우리가 먼저 시간 제한으로 깬 경우예요).
                if scheduler::signal_pending() {
                    return Err(SysError::Interrupted);
                }
                if crate::interrupts::TICKS.load(Ordering::Relaxed) >= until {
                    return Err(SysError::TimedOut);
                }
                let now = u32::from_le_bytes(syscall::user_bytes(addr, 4)?.try_into().unwrap());
                if now as u64 != val & 0xffff_ffff {
                    return Ok(0);
                }
            }
        }
        1 | 10 => {
            if cmd == 10 && val3 as u32 == 0 {
                return Err(SysError::Invalid);
            }
            Ok(scheduler::futex_wake(l4, addr, val.min(i32::MAX as u64)))
        }
        3 | 4 => {
            // val2(옮길 수)는 timeout 자리로 와요.
            if addr2 % 4 != 0 {
                return Err(SysError::Invalid);
            }
            if cmd == 4 {
                let now = u32::from_le_bytes(syscall::user_bytes(addr, 4)?.try_into().unwrap());
                if now != val3 as u32 {
                    return Err(SysError::Again);
                }
            }
            let (woken, moved) = scheduler::futex_requeue(l4, addr, val.min(i32::MAX as u64), addr2, timeout.min(i32::MAX as u64));
            Ok(if cmd == 4 { woken + moved } else { woken })
        }
        5 => {
            // FUTEX_WAKE_OP: val3 = (op << 28) | (cmp << 24) | (oparg << 12) | cmparg
            if addr2 % 4 != 0 {
                return Err(SysError::Invalid);
            }
            let encoded = val3 as u32;
            let wop = (encoded >> 28) & 7;
            let shift = (encoded >> 28) & 8 != 0;
            let cmp = (encoded >> 24) & 15;
            let mut oparg = (encoded >> 12) & 0xfff;
            let cmparg = encoded & 0xfff;
            if shift {
                oparg = 1u32.checked_shl(oparg).unwrap_or(0);
            }
            let old = crate::interrupts::without_interrupts(|| -> Result<u32, SysError> {
                let b = syscall::user_bytes_mut(addr2, 4)?;
                let old = u32::from_le_bytes(b[..4].try_into().unwrap());
                let new = match wop {
                    0 => oparg,
                    1 => old.wrapping_add(oparg),
                    2 => old | oparg,
                    3 => old & !oparg,
                    4 => old ^ oparg,
                    _ => return Err(SysError::NoSys),
                };
                b.copy_from_slice(&new.to_le_bytes());
                Ok(old)
            })?;
            let mut woken = scheduler::futex_wake(l4, addr, val.min(i32::MAX as u64));
            let ok = match cmp {
                0 => old == cmparg,
                1 => old != cmparg,
                2 => (old as i32) < cmparg as i32,
                3 => (old as i32) <= cmparg as i32,
                4 => (old as i32) > cmparg as i32,
                5 => (old as i32) >= cmparg as i32,
                _ => return Err(SysError::NoSys),
            };
            if ok {
                woken += scheduler::futex_wake(l4, addr2, timeout.min(i32::MAX as u64));
            }
            Ok(woken)
        }
        _ => {
            // PI(우선순위 상속) 뮤텍스 등은 아직 없어요.
            report_unknown(202);
            Err(SysError::NoSys)
        }
    }
}

/// (13단계) tgkill(프로세스, 스레드, 시그널) / tkill(스레드, 시그널): 스레드 하나에게 콕 집어 보내요.
/// (pthread_kill, pthread_cancel, raise()가 써요. musl의 raise는 tkill(gettid(), sig)이에요.)
fn sys_tgkill(tgid: i64, tid: u64, sig: u64) -> SysResult {
    if sig > 64 || tid == 0 || tid > i32::MAX as u64 {
        return Err(SysError::Invalid);
    }
    let r = scheduler::signal_thread(tgid, tid, sig)?;
    if r {
        // 자기 자신(이나 자기 프로세스)에게 보냈고 기본 동작이 끝내기예요. 지금 끝내요.
        scheduler::exit_current(-(sig as i64));
    }
    Ok(0)
}

fn sys_getrandom(ptr: u64, len: u64) -> SysResult {
    let len = len.min(syscall::MAX_IO);
    let buf = syscall::user_bytes_mut(ptr, len)?;
    crate::random::fill(buf);
    Ok(len)
}

fn getrlimit(resource: u64, out: u64) -> SysResult {
    if out == 0 {
        return Ok(0);
    }
    let (cur, max) = match resource {
        3 => (process::USER_STACK_SIZE, process::USER_STACK_SIZE), // RLIMIT_STACK
        7 => (crate::task::MAX_FILES as u64, crate::task::MAX_FILES as u64), // RLIMIT_NOFILE
        _ => (u64::MAX, u64::MAX), // 제한 없음(RLIM_INFINITY)
    };
    let mut b = [0u8; 16];
    b[0..8].copy_from_slice(&cur.to_le_bytes());
    b[8..16].copy_from_slice(&max.to_le_bytes());
    write_user(out, &b)?;
    Ok(0)
}

fn sys_uname(out: u64) -> SysResult {
    let mut b = [0u8; 65 * 6];
    let fields = ["my_os", "my_os", "18.0", "my_os stage 18 (hobby OS in Rust, SMP, virtio-net)", "x86_64", "(none)"];
    for (i, f) in fields.iter().enumerate() {
        b[i * 65..i * 65 + f.len()].copy_from_slice(f.as_bytes());
    }
    write_user(out, &b)?;
    Ok(0)
}

fn sys_sysinfo(out: u64) -> SysResult {
    let (free_frames, _) = memory::frame_stats();
    let mut b = [0u8; 112];
    let uptime = crate::clock::uptime_ns() / 1_000_000_000;
    b[0..8].copy_from_slice(&uptime.to_le_bytes());
    b[32..40].copy_from_slice(&(256u64 * 1024 * 1024).to_le_bytes()); // totalram (QEMU -m 256M)
    b[40..48].copy_from_slice(&(free_frames as u64 * PAGE_SIZE).to_le_bytes()); // freeram
    let procs = scheduler::snapshot().len() as u16;
    b[80..82].copy_from_slice(&procs.to_le_bytes());
    b[104..108].copy_from_slice(&1u32.to_le_bytes()); // mem_unit
    write_user(out, &b)?;
    Ok(0)
}

fn cpu_ticks() -> u64 {
    scheduler::with_current(|t| t.cpu_ticks.load(core::sync::atomic::Ordering::Relaxed))
}

/// times: 이 프로세스가 CPU를 쓴 시간(틱 = 1/100초). 커널 안에서 쓴 시간은 따로 세지 않아요.
fn sys_times(out: u64) -> SysResult {
    if out != 0 {
        let mut b = [0u8; 32];
        b[0..8].copy_from_slice(&cpu_ticks().to_le_bytes());
        write_user(out, &b)?;
    }
    Ok(crate::interrupts::TICKS.load(Ordering::Relaxed))
}

fn sys_getrusage(out: u64) -> SysResult {
    let mut b = [0u8; 144];
    let ns = cpu_ticks() * (1_000_000_000 / pic::TIMER_HZ as u64);
    b[0..16].copy_from_slice(&timeval(ns));
    write_user(out, &b)?;
    Ok(0)
}

fn timespec(ns: u64) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[0..8].copy_from_slice(&(ns / 1_000_000_000).to_le_bytes());
    b[8..16].copy_from_slice(&(ns % 1_000_000_000).to_le_bytes());
    b
}

fn timeval(ns: u64) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[0..8].copy_from_slice(&(ns / 1_000_000_000).to_le_bytes());
    b[8..16].copy_from_slice(&((ns % 1_000_000_000) / 1000).to_le_bytes());
    b
}

fn sys_clock_gettime(clock: u64, out: u64) -> SysResult {
    let ns = match clock {
        0 | 5 => crate::clock::now_ns(),           // CLOCK_REALTIME(_COARSE): 벽시계
        1 | 4 | 6 | 7 => crate::clock::uptime_ns(), // MONOTONIC, BOOTTIME: 부팅 뒤 지난 시간
        2 | 3 => cpu_ticks() * (1_000_000_000 / pic::TIMER_HZ as u64), // 이 프로세스가 쓴 CPU 시간
        _ => return Err(SysError::Invalid),
    };
    write_user(out, &timespec(ns))?;
    Ok(0)
}

/// nanosleep(요청, 남은 시간) / clock_nanosleep(시계, 플래그, 요청, 남은 시간)
/// TIMER_ABSTIME(플래그 1)이면 요청이 "그 시각까지".
fn sys_nanosleep(req: u64, flags: u64, clock: u64) -> SysResult {
    let b = syscall::user_bytes(req, 16)?;
    let sec = i64::from_le_bytes(b[0..8].try_into().unwrap());
    let nsec = i64::from_le_bytes(b[8..16].try_into().unwrap());
    if sec < 0 || !(0..1_000_000_000).contains(&nsec) {
        return Err(SysError::Invalid);
    }
    let mut ns = sec as u64 * 1_000_000_000 + nsec as u64;
    if flags & 1 != 0 {
        let now = if clock == 0 { crate::clock::now_ns() } else { crate::clock::uptime_ns() };
        ns = ns.saturating_sub(now);
    }
    let tick = 1_000_000_000 / pic::TIMER_HZ as u64;
    let ticks = ns.div_ceil(tick);
    // (12단계) 자는 동안 처리할 시그널이 오면 깨어나서 EINTR을 돌려줘요.
    let until = crate::interrupts::TICKS.load(core::sync::atomic::Ordering::Relaxed) + ticks;
    loop {
        let now = crate::interrupts::TICKS.load(core::sync::atomic::Ordering::Relaxed);
        if now >= until {
            return Ok(0);
        }
        if scheduler::signal_pending() {
            return Err(SysError::Interrupted);
        }
        scheduler::sleep(until - now);
    }
}
