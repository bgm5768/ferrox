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
use crate::linuxfs as lfs;
use crate::vm::{self, Kind, Region};
use crate::{console, fs, pic};
use alloc::string::String;
use alloc::sync::Arc;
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
    pub const EXECVEAT: u64 = 322;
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
    pub const SETRLIMIT: u64 = 160;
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
    pub const EVENTFD: u64 = 284;
    pub const EVENTFD2: u64 = 290;
    pub const PRLIMIT64: u64 = 302;
    pub const RENAMEAT2: u64 = 316;
    pub const GETRANDOM: u64 = 318;
    pub const STATX: u64 = 332;
    // (19단계) 파일 시스템, 사용자, 시스템
    pub const SENDFILE: u64 = 40;
    pub const SETREUID: u64 = 113;
    pub const SETREGID: u64 = 114;
    pub const SETGROUPS: u64 = 116;
    pub const SETRESUID: u64 = 117;
    pub const GETRESUID: u64 = 118;
    pub const SETRESGID: u64 = 119;
    pub const GETRESGID: u64 = 120;
    pub const SETFSUID: u64 = 122;
    pub const SETFSGID: u64 = 123;
    pub const UTIME: u64 = 132;
    pub const MKNOD: u64 = 133;
    pub const GETPRIORITY: u64 = 140;
    pub const SETPRIORITY: u64 = 141;
    pub const CHROOT: u64 = 161;
    pub const SETTIMEOFDAY: u64 = 164;
    pub const MOUNT: u64 = 165;
    pub const UMOUNT2: u64 = 166;
    pub const REBOOT: u64 = 169;
    pub const SETHOSTNAME: u64 = 170;
    pub const SETDOMAINNAME: u64 = 171;
    pub const SYSLOG: u64 = 103;
    pub const FADVISE64: u64 = 221;
    pub const CLOCK_SETTIME: u64 = 227;
    pub const ADJTIMEX: u64 = 159;
    pub const CLOCK_ADJTIME: u64 = 305;
    pub const UTIMES: u64 = 235;
    pub const MKNODAT: u64 = 259;
    pub const FCHOWNAT: u64 = 260;
    pub const FUTIMESAT: u64 = 261;
    pub const LINKAT: u64 = 265;
    pub const SYMLINKAT: u64 = 266;
    pub const FALLOCATE: u64 = 285;
    pub const SYNCFS: u64 = 306;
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
    // (48단계) ptrace로 지켜보거나 seccomp가 걸린 태스크만: 들어가기 전에 멈추고(번호·인자를 바꿀 수 있어요), 거르고.
    // Some이면 시스템 호출을 하지 않고 그 결과를 줘요.
    let hot = scheduler::current_hot();
    let skip = if hot != 0 { crate::compat::syscall_enter(regs, hot) } else { None };
    let number = regs.rax;
    // (14단계) 커널 코드는 한 번에 CPU 하나만: 큰 커널 잠금을 잡아요. 함수가 끝나면 저절로 풀려요.
    // (15단계) 네트워크·파이프·epoll·시간처럼 자기 락으로 지키는 일은 잠금 없이 해요(needs_bkl 참고).
    let _bkl = needs_bkl(number, regs)
        .then(|| crate::smp::bkl_enter_at(crate::smp::SITE_LINUX + (number as usize).min(511)));
    // (30단계) 커널 기록에 남길 호출이면 경로·주소를 먼저 풀어 두고, 끝난 뒤 결과와 함께 적어요.
    let result = match skip {
        Some(r) => r,
        None => {
            let pending = audit_before(number, regs);
            let result = call(regs);
            if let Some(p) = pending {
                crate::audit::finish(p, &result);
            }
            result
        }
    };
    // (53단계) 기록을 받아 가는 호스트가 많이 밀려 있으면, 방금 기록을 쓴 프로그램이 조금 기다려요.
    crate::audit::throttle();
    let interrupted = (result == Err(SysError::Interrupted)).then_some(number);
    set_result(regs, result);
    // (48단계) 끝난 뒤 멈춤(ptrace). 부르는 도중에 붙었을 수도 있으니 깃발을 다시 봐요.
    if scheduler::current_hot() & crate::compat::HOT_TRACE != 0 {
        crate::compat::syscall_exit(regs, number);
    }
    // (12단계) 사용자 모드로 돌아가기 전에, 처리할 시그널이 있으면 처리 함수로 보내요.
    crate::signal::deliver(regs, interrupted);
}

/// (30단계) 커널 기록: 파일을 바꾸거나 네트워크에 닿는 호출이면, 호출 전에 경로와 주소를 풀어 둬요.
/// (지우기·이름 바꾸기는 호출 뒤에 경로가 사라지니까 먼저 풀어야 해요.) 실행(execve)은 process::exec가 적어요.
fn audit_before(number: u64, regs: &Registers) -> Option<crate::audit::Pending> {
    use crate::audit::{field, Pending, Post};
    use core::fmt::Write;
    let (a, b, c, d, e) = (regs.rdi, regs.rsi, regs.rdx, regs.r10, regs.r8);
    let path = |dirfd: i64, ptr: u64| -> Option<String> {
        let p = match lfs::path_at(dirfd, ptr) {
            // (43단계 점검) chroot 안에서 루트 밖 디렉터리 번호로 닿으려던 것도 적어요(결과는 EACCES).
            Err(SysError::Access) => return lfs::outside_path(dirfd, ptr),
            r => r.ok()?,
        };
        (!audit_skip(&p)).then_some(p)
    };
    let fd_path = |fd: u64| -> Option<String> {
        // (43단계) 기록의 경로는 루트 안 기준이에요("root" 칸이 붙어요).
        let p = crate::procfs::describe_fd_view(&*syscall::file(fd).ok()?);
        (p.starts_with(['/', '(']) && !audit_skip(&p)).then_some(p)
    };
    let mut f = String::new();
    let ev = match number {
        nr::OPEN | nr::OPENAT | nr::CREAT => {
            let (dirfd, ptr, flags) = match number {
                nr::OPEN => (AT_FDCWD, a, b),
                nr::OPENAT => (a as i32 as i64, b, c),
                _ => (AT_FDCWD, a, lfs::O_CREAT | lfs::O_WRONLY | lfs::O_TRUNC),
            };
            if flags & (lfs::O_WRONLY | lfs::O_RDWR | lfs::O_CREAT | lfs::O_TRUNC) == 0 {
                return None;
            }
            field(&mut f, "path", &path(dirfd, ptr)?);
            let mut fl = String::new();
            for (bit, ch) in [(lfs::O_WRONLY | lfs::O_RDWR, 'w'), (lfs::O_CREAT, 'c'), (lfs::O_TRUNC, 't'), (lfs::O_APPEND, 'a')] {
                if flags & bit != 0 {
                    fl.push(ch);
                }
            }
            field(&mut f, "flags", &fl);
            "open"
        }
        nr::MKDIR | nr::MKDIRAT | nr::MKNOD | nr::MKNODAT => {
            let (dirfd, ptr, mode) = if matches!(number, nr::MKDIR | nr::MKNOD) { (AT_FDCWD, a, b) } else { (a as i32 as i64, b, c) };
            field(&mut f, "path", &path(dirfd, ptr)?);
            let _ = write!(f, ",\"mode\":\"{:04o}\"", mode & 0o7777);
            if matches!(number, nr::MKDIR | nr::MKDIRAT) { "mkdir" } else { "mknod" }
        }
        nr::MOUNT => {
            field(&mut f, "path", &lfs::path_at(AT_FDCWD, b).ok()?);
            if let Ok(src) = lfs::c_text(a) {
                field(&mut f, "src", &src);
            }
            if let Ok(t) = lfs::c_text(c) {
                field(&mut f, "fstype", &t);
            }
            let _ = write!(f, ",\"flags\":{}", d);
            "mount"
        }
        nr::UMOUNT2 => {
            field(&mut f, "path", &lfs::path_at(AT_FDCWD, a).ok()?);
            "umount"
        }
        // (43단계) 루트 바꾸기도 적어요. 그 뒤 이 프로세스의 줄에는 "root"가 붙어요(경로가 그 안 기준이라서요).
        nr::CHROOT => {
            field(&mut f, "path", &lfs::path_at(AT_FDCWD, a).ok()?);
            "chroot"
        }
        nr::RMDIR | nr::UNLINK | nr::UNLINKAT => {
            let (dirfd, ptr, flags) = match number {
                nr::RMDIR => (AT_FDCWD, a, lfs::AT_REMOVEDIR),
                nr::UNLINK => (AT_FDCWD, a, 0),
                _ => (a as i32 as i64, b, c),
            };
            field(&mut f, "path", &path(dirfd, ptr)?);
            if flags & lfs::AT_REMOVEDIR != 0 { "rmdir" } else { "unlink" }
        }
        nr::RENAME | nr::RENAMEAT | nr::RENAMEAT2 => {
            let (od, op, nd, np) = if number == nr::RENAME { (AT_FDCWD, a, AT_FDCWD, b) } else { (a as i32 as i64, b, c as i32 as i64, d) };
            field(&mut f, "path", &path(od, op)?);
            field(&mut f, "to", &path(nd, np)?);
            "rename"
        }
        nr::LINK | nr::LINKAT => {
            let (od, op, nd, np) = if number == nr::LINK { (AT_FDCWD, a, AT_FDCWD, b) } else { (a as i32 as i64, b, c as i32 as i64, d) };
            field(&mut f, "path", &path(nd, np)?);
            field(&mut f, "target", &path(od, op)?);
            "link"
        }
        nr::SYMLINK | nr::SYMLINKAT => {
            let (target, nd, np) = if number == nr::SYMLINK { (a, AT_FDCWD, b) } else { (a, b as i32 as i64, c) };
            field(&mut f, "path", &path(nd, np)?);
            field(&mut f, "target", &String::from_utf8_lossy(&c_string(target, 4096).ok()?));
            "symlink"
        }
        nr::CHMOD | nr::FCHMODAT | nr::FCHMOD => {
            let (p, mode) = match number {
                nr::CHMOD => (path(AT_FDCWD, a)?, b),
                nr::FCHMODAT => (path(a as i32 as i64, b)?, c),
                _ => (fd_path(a)?, b),
            };
            field(&mut f, "path", &p);
            let _ = write!(f, ",\"mode\":\"{:04o}\"", mode & 0o7777);
            "chmod"
        }
        nr::CHOWN | nr::LCHOWN | nr::FCHOWNAT | nr::FCHOWN => {
            let (p, uid, gid) = match number {
                nr::CHOWN | nr::LCHOWN => (path(AT_FDCWD, a)?, b, c),
                nr::FCHOWNAT => (path(a as i32 as i64, b)?, c, d),
                _ => (fd_path(a)?, b, c),
            };
            field(&mut f, "path", &p);
            let _ = write!(f, ",\"owner\":{},\"group\":{}", uid as u32 as i32, gid as u32 as i32);
            "chown"
        }
        nr::TRUNCATE | nr::FTRUNCATE => {
            let p = if number == nr::TRUNCATE { path(AT_FDCWD, a)? } else { fd_path(a)? };
            field(&mut f, "path", &p);
            let _ = write!(f, ",\"size\":{}", b as i64);
            "truncate"
        }
        nr::CONNECT | nr::BIND => {
            field(&mut f, "proto", socket::audit_proto(a)?);
            field(&mut f, "addr", &socket::audit_addr(b, c)?);
            if number == nr::CONNECT { "connect" } else { "bind" }
        }
        nr::LISTEN => {
            field(&mut f, "proto", socket::audit_proto(a)?);
            return Some(Pending { ev: "listen", fields: f, post: Post::Listen(a) });
        }
        nr::ACCEPT | nr::ACCEPT4 => {
            let proto = socket::audit_proto(a)?;
            if !matches!(proto, "tcp" | "vsock") {
                return None;
            }
            field(&mut f, "proto", proto);
            return Some(Pending { ev: "accept", fields: f, post: Post::Accept });
        }
        // 주소를 붙여 보내는 UDP·ICMP: 이 소켓에서 상대가 바뀔 때만 적어요(DNS 질문 하나하나를 다 적지는 않아요).
        nr::SENDTO if e != 0 => {
            let proto = socket::audit_proto(a)?;
            if !matches!(proto, "udp" | "icmp") || !socket::audit_new_dest(a, e, regs.r9) {
                return None;
            }
            field(&mut f, "proto", proto);
            field(&mut f, "addr", &socket::audit_addr(e, regs.r9)?);
            "sendto"
        }
        _ => return crate::compat::audit_before(number, regs),
    };
    Some(Pending { ev, fields: f, post: Post::Nothing })
}

/// (30단계) 장치·/proc·/sys는 파일 바꾸기로 적지 않아요(터미널 열기, /dev/null로 버리기가 너무 많아요).
pub fn audit_skip(path: &str) -> bool {
    path.starts_with("/dev/") || path.starts_with("/proc/") || path.starts_with("/sys/") || path == "/dev/null"
}

/// (15단계) 이 시스템 호출에 큰 커널 잠금이 필요한가요?
///
/// 잠금 없이 하는 것(자기 락이 따로 있어요)
///   - 번호(pid/tid)와 양보: 사용자 메모리에 손대지 않으니 어느 프로세스든
///   - 시간, CPU 번호, 잠자기: 스레드가 하나뿐인 프로세스만(답을 사용자 버퍼에 적어요)
///   - 소켓, epoll, poll/select, 파이프 만들기, 그리고 소켓·파이프·epoll 번호에 대한 read/write/close/fcntl/ioctl:
///     스레드가 하나뿐인 프로세스만
/// 스레드가 여럿이면 잠금을 잡아요. 다른 스레드가 munmap으로 버퍼를 떼어 내는 동안 커널이 그 버퍼에 쓰면 안 되는데,
/// 주소 공간(mm)을 지키는 일은 아직 큰 커널 잠금이 해요. 파일 시스템, 메모리, 프로세스(fork/exec/exit), 시그널도 아직 잠금 아래예요.
fn needs_bkl(number: u64, regs: &Registers) -> bool {
    match number {
        nr::GETPID | nr::GETTID | nr::GETPPID | nr::GETUID | nr::GETEUID | nr::GETGID | nr::GETEGID
        | nr::SCHED_YIELD => return false,
        _ => {}
    }
    if scheduler::current_is_multithreaded() {
        return true;
    }
    match number {
        nr::CLOCK_GETTIME | nr::CLOCK_GETRES | nr::GETTIMEOFDAY | nr::TIME | nr::GETCPU | nr::NANOSLEEP | nr::CLOCK_NANOSLEEP => false,
        // (20단계) AF_UNIX 소켓은 큰 커널 잠금 안에서 돌아요(파일 이름, 파일 번호 건네기).
        nr::BIND | nr::LISTEN | nr::ACCEPT | nr::ACCEPT4 | nr::CONNECT | nr::SENDTO | nr::RECVFROM
        | nr::SENDMSG | nr::RECVMSG | nr::SHUTDOWN | nr::SETSOCKOPT | nr::GETSOCKOPT | nr::GETSOCKNAME
        | nr::GETPEERNAME if is_unix_socket(regs.rdi) => true,
        nr::SOCKET | nr::BIND | nr::LISTEN | nr::ACCEPT | nr::ACCEPT4 | nr::CONNECT | nr::SENDTO | nr::RECVFROM
        | nr::SENDMSG | nr::RECVMSG | nr::SHUTDOWN | nr::SETSOCKOPT | nr::GETSOCKOPT | nr::GETSOCKNAME
        | nr::GETPEERNAME | nr::SOCKETPAIR | nr::EPOLL_CREATE | nr::EPOLL_CREATE1 | nr::EPOLL_CTL | nr::EPOLL_WAIT
        | nr::EPOLL_PWAIT | nr::POLL | nr::PPOLL | nr::SELECT | nr::PSELECT6 | nr::PIPE | nr::PIPE2 | nr::EVENTFD | nr::EVENTFD2 => false,
        nr::READ | nr::WRITE | nr::READV | nr::WRITEV | nr::CLOSE | nr::FCNTL | nr::IOCTL | nr::FSTAT => {
            !fd_has_own_lock(regs.rdi)
        }
        _ => true,
    }
}

/// (20단계) 이 번호가 AF_UNIX 소켓인가요?
fn is_unix_socket(fd: u64) -> bool {
    syscall::file(fd).is_ok_and(|f| matches!(&f.handle, Handle::Socket(s) if s.ux.is_some()))
}

/// 이 번호가 소켓·파이프·epoll·/dev/null처럼 자기 락으로 지키는 것인가요?
/// (20단계) AF_UNIX 소켓은 아니에요(닫을 때 건네받은 파일들을 버리니까요).
fn fd_has_own_lock(fd: u64) -> bool {
    if is_unix_socket(fd) {
        return false;
    }
    syscall::file(fd).is_ok_and(|f| {
        matches!(
            f.handle,
            Handle::Socket(_) | Handle::PipeRead(_) | Handle::PipeWrite(_) | Handle::PipeBoth(_) | Handle::Epoll(_) | Handle::Null | Handle::EventFd(_) | Handle::Anon(_)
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
        nr::OPEN => lfs::sys_openat(AT_FDCWD, a, b, c),
        nr::OPENAT => lfs::sys_openat(a as i32 as i64, b, c, d),
        nr::CREAT => lfs::sys_openat(AT_FDCWD, a, lfs::O_CREAT | lfs::O_WRONLY | lfs::O_TRUNC, b),
        nr::CLOSE => syscall::sys_close(a),
        nr::STAT => lfs::sys_stat(a, b, true),
        nr::LSTAT => lfs::sys_stat(a, b, false),
        nr::NEWFSTATAT => lfs::sys_newfstatat(a as i32 as i64, b, c, d),
        nr::FSTAT => lfs::sys_fstat(a, b),
        nr::STATX => lfs::sys_statx(a as i32 as i64, b, c, d, e),
        nr::LSEEK => sys_lseek(a, b as i64, c),
        nr::PREAD64 => sys_pread(a, b, c, d),
        nr::PWRITE64 => sys_pwrite(a, b, c, d),
        nr::READV => sys_readv(a, b, c),
        nr::WRITEV => sys_writev(a, b, c),
        nr::MMAP => sys_mmap(a, b, c, d, e, f),
        nr::MUNMAP => sys_munmap(a, b),
        nr::MPROTECT => sys_mprotect(a, b, c),
        nr::BRK => sys_brk(a),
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
        nr::GETITIMER => sys_getitimer(a, b),
        nr::SETITIMER => sys_setitimer(a, b, c),
        nr::IOCTL => sys_ioctl(a, b, c),
        nr::ACCESS => lfs::sys_faccessat(AT_FDCWD, a, b, 0),
        nr::FACCESSAT => lfs::sys_faccessat(a as i32 as i64, b, c, 0),
        nr::FACCESSAT2 => lfs::sys_faccessat(a as i32 as i64, b, c, d),
        nr::PIPE => sys_pipe2(a, 0),
        nr::PIPE2 => sys_pipe2(a, b),
        nr::EPOLL_CREATE => if (a as i32) <= 0 { Err(SysError::Invalid) } else { crate::epoll::create(0) },
        nr::EPOLL_CREATE1 => crate::epoll::create(a),
        // (28단계) eventfd
        nr::EVENTFD => sys_eventfd2(a, 0),
        nr::EVENTFD2 => sys_eventfd2(a, b),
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
        nr::GETDENTS64 => lfs::sys_getdents64(a, b, c),
        nr::GETCWD => lfs::sys_getcwd(a, b),
        nr::CHDIR => lfs::sys_chdir(a),
        nr::FCHDIR => lfs::sys_fchdir(a),
        nr::MKDIR => lfs::sys_mkdirat(AT_FDCWD, a, b),
        nr::MKDIRAT => lfs::sys_mkdirat(a as i32 as i64, b, c),
        nr::MKNOD => lfs::sys_mknodat(AT_FDCWD, a, b, c),
        nr::MKNODAT => lfs::sys_mknodat(a as i32 as i64, b, c, d),
        nr::RMDIR => lfs::sys_unlinkat(AT_FDCWD, a, lfs::AT_REMOVEDIR),
        nr::UNLINK => lfs::sys_unlinkat(AT_FDCWD, a, 0),
        nr::UNLINKAT => lfs::sys_unlinkat(a as i32 as i64, b, c),
        nr::RENAME => lfs::sys_renameat(AT_FDCWD, a, AT_FDCWD, b, 0),
        nr::RENAMEAT => lfs::sys_renameat(a as i32 as i64, b, c as i32 as i64, d, 0),
        nr::RENAMEAT2 => lfs::sys_renameat(a as i32 as i64, b, c as i32 as i64, d, e),
        nr::READLINK => lfs::sys_readlinkat(AT_FDCWD, a, b, c),
        nr::READLINKAT => lfs::sys_readlinkat(a as i32 as i64, b, c, d),
        nr::LINK => lfs::sys_linkat(AT_FDCWD, a, AT_FDCWD, b, 0),
        nr::LINKAT => lfs::sys_linkat(a as i32 as i64, b, c as i32 as i64, d, e),
        nr::SYMLINK => lfs::sys_symlinkat(a, AT_FDCWD, b),
        nr::SYMLINKAT => lfs::sys_symlinkat(a, b as i32 as i64, c),
        nr::CHMOD => lfs::sys_fchmodat(AT_FDCWD, a, b, 0),
        nr::FCHMOD => lfs::sys_fchmod(a, b),
        nr::FCHMODAT => lfs::sys_fchmodat(a as i32 as i64, b, c, 0),
        nr::CHOWN => lfs::sys_fchownat(AT_FDCWD, a, b, c, 0),
        nr::LCHOWN => lfs::sys_fchownat(AT_FDCWD, a, b, c, lfs::AT_SYMLINK_NOFOLLOW),
        nr::FCHOWN => lfs::sys_fchown(a, b, c),
        nr::FCHOWNAT => lfs::sys_fchownat(a as i32 as i64, b, c, d, e),
        nr::UTIMENSAT => lfs::sys_utimensat(a as i32 as i64, b, c, d),
        nr::UTIMES => lfs::sys_utimes(AT_FDCWD, a, b),
        nr::FUTIMESAT => lfs::sys_utimes(a as i32 as i64, b, c),
        nr::UTIME => lfs::sys_utime(a, b),
        nr::UMASK => lfs::sys_umask(a),
        nr::TRUNCATE => lfs::sys_truncate(a, b),
        nr::FTRUNCATE => lfs::sys_ftruncate(a, b),
        nr::FSYNC | nr::FDATASYNC => sys_fsync(a),
        nr::SYNC => vfs::sync().map(|_| 0),
        nr::SYNCFS => syscall::file(a).and_then(|f| if f.path_only() { Err(SysError::BadFd) } else { drop(f); vfs::sync() }).map(|_| 0),
        nr::STATFS => lfs::sys_statfs(a, b),
        nr::FSTATFS => lfs::sys_fstatfs(a, b),
        nr::FADVISE64 => Ok(0),
        // (43단계) chroot: root만, 정책 밖에서만(linuxfs::sys_chroot)
        nr::CHROOT => lfs::sys_chroot(a),
        // (32단계) mount, umount2: tmpfs, proc, devtmpfs, bind, 디스크(MyFS), remount ro/rw. root만.
        nr::MOUNT => lfs::sys_mount(a, b, c, d, e),
        nr::UMOUNT2 => lfs::sys_umount2(a, b),
        nr::SETHOSTNAME => lfs::sys_sethostname(a, b, false),
        nr::SETDOMAINNAME => lfs::sys_sethostname(a, b, true),
        nr::SYSLOG => sys_syslog(a, b, c),
        nr::REBOOT => sys_reboot(a, b, c),
        nr::GETPRIORITY => sys_getpriority(a, b),
        nr::SETPRIORITY => sys_setpriority(a, b, c),
        nr::SETTIMEOFDAY => sys_settime(a, 1000),
        nr::CLOCK_SETTIME => if a == 0 { sys_settime(b, 1) } else { Err(SysError::Invalid) },
        nr::ADJTIMEX => sys_adjtimex(a),
        nr::CLOCK_ADJTIME => if a == 0 { sys_adjtimex(b) } else { Err(SysError::Invalid) },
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
        nr::SOCKETPAIR => socket::sys_socketpair(a, b, c, d), // (20단계) AF_UNIX

        // 프로세스
        nr::GETPID => Ok(scheduler::current_tgid()),
        nr::GETTID => Ok(scheduler::current_id()),
        // 부모가 먼저 끝나 맡을 프로세스가 없으면 /proc의 PPid처럼 1이에요.
        nr::GETPPID => Ok(scheduler::with_current(|t| t.parent).max((scheduler::current_tgid() != 1) as u64)),
        nr::GETUID => Ok(vfs::cred().uid as u64),
        nr::GETGID => Ok(vfs::cred().gid as u64),
        nr::GETEUID => Ok(vfs::cred().euid as u64),
        nr::GETEGID => Ok(vfs::cred().egid as u64),
        nr::SETUID => lfs::sys_setuid(a),
        nr::SETGID => lfs::sys_setgid(a),
        nr::SETREUID => lfs::sys_setreuid(a, b),
        nr::SETREGID => lfs::sys_setregid(a, b),
        nr::SETRESUID => lfs::sys_setresuid(a, b, c),
        nr::SETRESGID => lfs::sys_setresgid(a, b, c),
        nr::GETRESUID => lfs::sys_getres(a, b, c, false),
        nr::GETRESGID => lfs::sys_getres(a, b, c, true),
        nr::SETFSUID => lfs::sys_setfsid(a, false),
        nr::SETFSGID => lfs::sys_setfsid(a, true),
        nr::GETGROUPS => lfs::sys_getgroups(a, b),
        nr::SETGROUPS => lfs::sys_setgroups(a, b),
        nr::GETPGRP => Ok(scheduler::with_current(|t| t.pgid)),
        nr::GETPGID => getpgid(a),
        nr::GETSID => getsid(a),
        nr::SETPGID => syscall::sys_setpgid(a, b),
        nr::SETSID => {
            let me = scheduler::current_tgid();
            // 이미 그룹 대장이면 안 돼요. (46단계) 내가 떠난 뒤에도 내 번호의 그룹이 남아 있을 때도요(한 그룹이 두 세션에 걸쳐요).
            if scheduler::group_session(me).is_some() {
                return Err(SysError::Perm);
            }
            scheduler::with_group(|t| {
                t.pgid = me;
                t.sid = me;
                t.ctty = None; // (20단계) 새 세션에는 제어 터미널이 없어요.
            });
            Ok(me)
        }
        nr::FORK => syscall::fork_with(regs, None, None),
        nr::VFORK => sys_clone(regs, CLONE_VM | CLONE_VFORK | scheduler::SIGCHLD, 0, 0, 0, 0),
        nr::CLONE => sys_clone(regs, a, b, c, d, e),
        nr::EXECVE => sys_execve(regs, a, b, c),
        nr::EXECVEAT => sys_execveat(regs, a as i32 as i64, b, c, d, e),
        // (13단계) exit는 스레드 하나만, exit_group은 프로세스 전체를 끝내요.
        nr::EXIT => scheduler::exit_thread((a & 0xff) as i64),
        nr::EXIT_GROUP => scheduler::exit_current((a & 0xff) as i64),
        nr::WAIT4 => sys_wait4(a as i32 as i64, b, c, d),
        nr::KILL => sys_kill(a as i32 as i64, b),
        nr::TKILL => sys_tgkill(0, a, b),
        nr::TGKILL if a as i32 <= 0 => Err(SysError::Invalid), // (46단계) 프로세스 번호를 안 보는 건 tkill뿐이에요.
        nr::TGKILL => sys_tgkill(a as i32 as i64, b, c),
        nr::UNAME => sys_uname(a),
        nr::SYSINFO => sys_sysinfo(a),
        nr::TIMES => crate::sysmisc::times(a),
        nr::GETRUSAGE => crate::sysmisc::getrusage(a, b),
        nr::GETRLIMIT => sys_prlimit64(0, a, 0, b),
        nr::SETRLIMIT => sys_prlimit64(0, a, b, 0),
        nr::PRLIMIT64 => sys_prlimit64(a, b, c, d),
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
        nr::RSEQ => Err(SysError::NoSys),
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
        nr::NANOSLEEP => sys_nanosleep(a, 0, 0, b),
        nr::CLOCK_NANOSLEEP => sys_nanosleep(c, b, a, d),
        // (34단계) timerfd, signalfd, inotify, memfd, waitid, preadv, SysV IPC 등
        n if crate::linuxext::handles(n) => crate::linuxext::call(n, a, b, c, d, e, f),
        // (48단계) ptrace, seccomp, 이름 공간, pidfd, clone3, POSIX 타이머, 확장 속성 등
        _ => match crate::compat::call(number, regs) {
            Some(r) => r,
            None => {
                report_unknown(number);
                Err(SysError::NoSys)
            }
        },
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
pub(crate) fn c_out(ptr: u64, len: u64) -> Result<(), SysError> {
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
pub(crate) fn c_string(ptr: u64, max: usize) -> Result<Vec<u8>, SysError> {
    let mut out = Vec::new();
    let mut at = ptr;
    loop {
        let page_end = (at | (PAGE_SIZE - 1)).checked_add(1).ok_or(SysError::Fault)?; // 맨 끝 페이지면 넘쳐요.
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


pub(crate) use crate::linuxfs::{path_at, AT_FDCWD};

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
    scheduler::with_current(|t| t.files.lock().set_cloexec(fd as usize, on));
}

/// (21단계) 보통 파일은 MAX_IO(64 KiB)보다 큰 read/write도 한 번에 끝까지 해요(64 KiB씩 나눠서).
/// 리눅스에서 보통 파일 쓰기는 디스크가 차지 않는 한 짧게 끝나지 않아요. OpenSSH의 sftp-server는
/// 짧게 쓰이면 다시 쓰지 않고 바로 "Failure"를 돌려줘서, 요즘 scp(SFTP)로 파일을 못 올렸어요.
const FILE_IO_MAX: u64 = 0x7fff_f000;

fn chunked(ptr: u64, len: u64, mut step: impl FnMut(u64, u64) -> SysResult) -> SysResult {
    let len = len.min(FILE_IO_MAX);
    let mut done = 0;
    while done < len {
        let chunk = (len - done).min(syscall::MAX_IO);
        match step(ptr + done, chunk) {
            Ok(n) => {
                done += n;
                if n < chunk {
                    break;
                }
            }
            Err(e) if done == 0 => return Err(e),
            Err(_) => break,
        }
    }
    Ok(done)
}

fn sys_read(fd: u64, ptr: u64, len: u64) -> SysResult {
    match syscall::handle(fd)? {
        Handle::Null => Ok(0),
        Handle::File { .. } => chunked(ptr, len, |p, n| syscall::sys_read(fd, p, n)),
        _ => syscall::sys_read(fd, ptr, len.min(syscall::MAX_IO)),
    }
}

fn sys_write(fd: u64, ptr: u64, len: u64) -> SysResult {
    match syscall::handle(fd)? {
        Handle::Null => syscall::user_bytes(ptr, len.min(syscall::MAX_IO)).map(|_| len),
        Handle::File { writable: false, .. } => Err(SysError::BadFd),
        Handle::File { file, .. } => {
            // (54단계) 여러 번에 나눠 쓰는 큰 쓰기도 남의 쓰기와 섞이지 않게 차례를 끝까지 쥐어요.
            let _turn = if len > syscall::MAX_IO { vfs::begin_write(file)? } else { None };
            chunked(ptr, len, |p, n| syscall::sys_write(fd, p, n))
        }
        _ => syscall::sys_write(fd, ptr, len.min(syscall::MAX_IO)),
    }
}

pub(crate) fn sys_pread(fd: u64, ptr: u64, len: u64, offset: u64) -> SysResult {
    if (offset as i64) < 0 {
        return Err(SysError::Invalid); // (46단계)
    }
    match syscall::handle(fd)? {
        Handle::File { .. } if !syscall::file(fd)?.readable() => Err(SysError::BadFd), // (48단계) O_WRONLY, O_PATH
        Handle::File { file, .. } => chunked(ptr, len, |p, n| {
            let buf = syscall::user_bytes_mut(p, n)?;
            vfs::read(file.clone(), offset.saturating_add(p - ptr) as usize, buf).map(|n| n as u64)
        }),
        Handle::Dir { .. } => Err(SysError::IsDir),
        _ => Err(SysError::Spipe),
    }
}

/// (54단계) fsync, fdatasync: 그 파일을 디스크까지 내보내요. 53단계까지는 번호를 보지 않고 모든 디스크를 비웠어요.
pub(crate) fn sys_fsync(fd: u64) -> SysResult {
    let open = syscall::file(fd)?;
    let id = match &open.handle {
        _ if open.path_only() => return Err(SysError::BadFd),
        Handle::File { file, .. } | Handle::Dir { file, .. } => *file,
        _ => return Err(SysError::Invalid),
    };
    drop(open);
    vfs::fsync(id).map(|_| 0)
}

pub(crate) fn sys_pwrite(fd: u64, ptr: u64, len: u64, offset: u64) -> SysResult {
    if (offset as i64) < 0 {
        return Err(SysError::Invalid); // (46단계)
    }
    match syscall::handle(fd)? {
        Handle::File { file, writable: true } => chunked(ptr, len, |p, n| {
            let turn = vfs::begin_write(file)?; // (54단계) 차례를 받은 다음에 버퍼와 자리를 봐요.
            let bytes = syscall::user_bytes(p, n)?;
            // (46단계) O_APPEND로 연 파일이면 자리를 줘도 끝에 써요(리눅스와 같아요).
            let flags = syscall::file(fd)?.flags.load(core::sync::atomic::Ordering::Relaxed);
            let append = flags & 0x400 != 0;
            let at = if append { vfs::size(file.clone())? as u64 } else { offset.saturating_add(p - ptr) };
            let room = crate::rlimit::file_room(at, n)? as usize; // (33단계) RLIMIT_FSIZE
            let n = vfs::write(file.clone(), at as usize, &bytes[..room])?;
            drop(turn);
            syscall::sync_write(flags, file)?;
            Ok(n as u64)
        }),
        Handle::File { .. } => Err(SysError::BadFd),
        _ => Err(SysError::Spipe),
    }
}

/// readv/writev: 여러 조각(iovec: 주소, 길이)을 차례로. printf가 쌓아 둔 글자와 새 글자를 한 번에 쓸 때 musl이 써요.
pub(crate) fn sys_readv(fd: u64, iov: u64, count: u64) -> SysResult {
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

pub(crate) fn sys_writev(fd: u64, iov: u64, count: u64) -> SysResult {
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
        return crate::tty::user_write(&all);
    }
    // 짧은 글은 한 번에 써요: 파이프에서는 다른 프로세스의 글과 섞이지 않고, /proc의 설정 파일은 bash의 echo처럼
    // 글과 줄바꿈을 두 조각으로 주어도 한 명령으로 봐요.
    if count > 1 && matches!(syscall::handle(fd)?, Handle::PipeWrite(_) | Handle::PipeBoth(_) | Handle::File { file: vfs::FileId::Proc(_), .. }) {
        let mut parts = alloc::vec::Vec::new();
        let mut sum = 0u64;
        for i in 0..count.min(1024) {
            let part = (read_u64(iov + i * 16)?, read_u64(iov + i * 16 + 8)?);
            sum = sum.saturating_add(part.1);
            parts.push(part);
        }
        if sum <= crate::pipe::PIPE_SIZE as u64 {
            let mut all = alloc::vec::Vec::with_capacity(sum as usize);
            for (base, len) in parts.into_iter().filter(|p| p.1 > 0) {
                all.extend_from_slice(syscall::user_bytes(base, len)?);
            }
            return syscall::write_bytes(fd, &all);
        }
    }
    // (54단계) 파일이면 조각들 사이에 남의 쓰기가 끼어들지 않게 차례를 끝까지 쥐어요(로그 한 줄이 글과 줄바꿈 두 조각인 경우).
    let _turn = match syscall::handle(fd)? {
        Handle::File { file, writable: true } if count > 1 => vfs::begin_write(file)?,
        _ => None,
    };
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
        // rewinddir(0)와 seekdir(getdents가 준 자리)
        Handle::Dir { .. } if offset >= 0 && whence == 0 => {
            open.offset.store(offset as usize, Ordering::Relaxed);
            return Ok(offset as u64);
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

/// (28단계) eventfd2(처음 값, 깃발): EFD_SEMAPHORE(1), EFD_NONBLOCK(O_NONBLOCK), EFD_CLOEXEC(O_CLOEXEC)
fn sys_eventfd2(initial: u64, flags: u64) -> SysResult {
    const EFD_SEMAPHORE: u64 = 1;
    let nb = crate::task::O_NONBLOCK as u64;
    if flags & !(EFD_SEMAPHORE | nb | O_CLOEXEC) != 0 {
        return Err(SysError::Invalid);
    }
    // 처음 값은 unsigned int(32비트)예요.
    let ev = alloc::sync::Arc::new(crate::eventfd::EventFd::new(initial & 0xffff_ffff, flags & EFD_SEMAPHORE != 0));
    let fd = syscall::alloc_fd(crate::task::OpenFile::new(Handle::EventFd(ev)))?;
    if flags & O_CLOEXEC != 0 {
        set_cloexec(fd, true);
    }
    if flags & nb != 0 {
        if let Ok(open) = syscall::file(fd) {
            open.flags.fetch_or(nb as u32, core::sync::atomic::Ordering::Relaxed);
        }
    }
    Ok(fd)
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
        // (48단계) memfd 봉인
        1034 => crate::fsmisc::get_seals(&open),
        1033 => crate::fsmisc::add_seals(&open, arg),
        // 파이프 버퍼 크기(F_SETPIPE_SZ, F_GETPIPE_SZ)
        1031 | 1032 => match &open.handle {
            Handle::PipeRead(p) | Handle::PipeWrite(p) | Handle::PipeBoth(p) if !open.path_only() => {
                if cmd == 1031 { p.set_capacity(arg & 0xffff_ffff) } else { Ok(p.capacity()) }.map(|n| n as u64)
            }
            _ => Err(SysError::BadFd),
        },
        F_GETFD => Ok(scheduler::current_files().lock().cloexec(fd as usize) as u64),
        F_SETFD => {
            set_cloexec(fd, arg & 1 != 0);
            Ok(0)
        }
        F_GETFL => Ok(match &open.handle {
            Handle::File { writable: true, .. } if !open.readable() => O_WRONLY,
            Handle::File { writable: true, .. } => O_RDWR,
            Handle::File { .. } | Handle::Dir { .. } | Handle::Keyboard | Handle::PipeRead(_) => 0,
            Handle::Console | Handle::PipeWrite(_) => O_WRONLY,
            _ => O_RDWR,
        } | (open.flags.load(core::sync::atomic::Ordering::Relaxed) & (crate::task::O_NONBLOCK | 0x400 | crate::task::O_PATH | crate::task::O_SYNC)) as u64),
        // (12단계) O_NONBLOCK만 바꿀 수 있어요: 읽을 게 없으면 기다리지 않고 바로 EAGAIN.
        F_SETFL => {
            // (19단계) O_APPEND(0x400)도 바꿀 수 있어요.
            for bit in [crate::task::O_NONBLOCK, 0x400] {
                if arg & bit as u64 != 0 {
                    open.flags.fetch_or(bit, core::sync::atomic::Ordering::Relaxed);
                } else {
                    open.flags.fetch_and(!bit, core::sync::atomic::Ordering::Relaxed);
                }
            }
            Ok(0)
        }
        // (48단계) 진짜 잠금(fsmisc.rs). 36~38은 F_OFD_GETLK, F_OFD_SETLK, F_OFD_SETLKW
        F_SETLK | F_SETLKW | F_GETLK | 36..=38 => {
            drop(open);
            crate::fsmisc::fcntl_lock(fd, cmd, arg)
        }
        _ => Err(SysError::Invalid),
    }
}

/// getdents64: 열린 디렉터리의 항목을 리눅스 모양(linux_dirent64)으로 줘요. readdir()이 이걸 불러요.
///   u64 아이노드, i64 다음 위치, u16 이 항목의 길이, u8 종류(4 디렉터리, 8 파일), 이름, 0, (8바이트 정렬)
/// 어디까지 줬는지는 열린 파일의 offset에 "항목 번호"로 적어 둬요. "."과 ".."도 넣어요.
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
const TCSBRK: u64 = 0x5409;
const TCXONC: u64 = 0x540a;
const TCFLSH: u64 = 0x540b;
const TIOCSCTTY: u64 = 0x540e;
const TIOCOUTQ: u64 = 0x5411;
const TIOCSTI: u64 = 0x5412;
const TIOCSWINSZ: u64 = 0x5414;
const TIOCNOTTY: u64 = 0x5422;
const TIOCGSID: u64 = 0x5429;
const TCSBRKP: u64 = 0x5425;
const KDGKBTYPE: u64 = 0x4b33;
const KDGETMODE: u64 = 0x4b3b;
const FIONREAD: u64 = 0x541b;
const FIONBIO: u64 = 0x5421;

/// (20단계) ioctl이 다룰 터미널: 콘솔이거나 pty
enum TermRef {
    Console,
    Pty(Arc<crate::tty::Terminal>),
}

impl TermRef {
    fn get(&self) -> &crate::tty::Terminal {
        match self {
            TermRef::Console => &crate::tty::CONSOLE,
            TermRef::Pty(t) => t,
        }
    }
}

const TIOCGPTN: u64 = 0x80045430;
const TIOCSPTLCK: u64 = 0x40045431;
const TIOCGPTLCK: u64 = 0x80045439;
const TIOCGPTPEER: u64 = 0x5441;
const TIOCPKT: u64 = 0x5420;
const TIOCEXCL: u64 = 0x540c;
const TIOCNXCL: u64 = 0x540d;
const TIOCVHANGUP: u64 = 0x5437;

fn sys_ioctl(fd: u64, request: u64, arg: u64) -> SysResult {
    // 리눅스는 요청 번호를 32비트(unsigned int)로 봐요. musl의 ioctl()은 int로 받아서 넘기므로
    // 0x8000_0000 이상인 번호(TIOCGPTN 같은 "읽기" 요청)는 위 32비트가 1로 채워져 와요. 그걸 잘라 내요.
    let request = request & 0xffff_ffff;
    let h = syscall::handle(fd)?;
    if syscall::file(fd)?.path_only() {
        return Err(SysError::BadFd); // (48단계) O_PATH
    }
    let term = match &h {
        // (53단계) 호스트가 시킨 명령에게 콘솔은 터미널이 아니에요(tty::host_job).
        Handle::Keyboard | Handle::Console if crate::tty::host_job() => None,
        Handle::Keyboard | Handle::Console => Some(TermRef::Console),
        Handle::PtySlave(t) | Handle::PtyMaster(t) => Some(TermRef::Pty(t.clone())),
        _ => None,
    };
    let master = matches!(h, Handle::PtyMaster(_));
    let tty = term.is_some();
    let t = term.as_ref().map(|r| r.get());
    match request {
        // (20단계) 주인 쪽만: 번호, 잠금, 하인 쪽 열기
        TIOCGPTN if master => {
            write_user(arg, &t.unwrap().index.to_le_bytes())?;
            Ok(0)
        }
        TIOCSPTLCK if master => {
            let v = u32::from_le_bytes(syscall::user_bytes(arg, 4)?.try_into().unwrap());
            t.unwrap().locked.store(v != 0, core::sync::atomic::Ordering::SeqCst);
            Ok(0)
        }
        TIOCGPTLCK if master => {
            let v = t.unwrap().locked.load(core::sync::atomic::Ordering::SeqCst) as u32;
            write_user(arg, &v.to_le_bytes())?;
            Ok(0)
        }
        TIOCGPTPEER if master => {
            let Some(TermRef::Pty(p)) = &term else { return Err(SysError::NotTty) };
            crate::pty::open_slave(p)?;
            let open = crate::task::OpenFile::new(Handle::PtySlave(p.clone()));
            open.flags.store((arg & crate::task::O_NONBLOCK as u64) as u32, core::sync::atomic::Ordering::Relaxed);
            let nfd = syscall::alloc_fd(open)?;
            if arg & 0x8_0000 != 0 {
                set_cloexec(nfd, true);
            }
            Ok(nfd)
        }
        TIOCPKT if master => {
            let v = u32::from_le_bytes(syscall::user_bytes(arg, 4)?.try_into().unwrap());
            if v != 0 { Err(SysError::Invalid) } else { Ok(0) }
        }
        // isatty()는 이걸로 "터미널인가"를 봐요. 터미널이면 printf가 줄마다 내보내고, 아니면 모아서 내보내요.
        // (19단계) 진짜 터미널 설정: vi, less, ash의 줄 편집기가 글자 하나씩 읽기(raw)로 바꿔요.
        TIOCGWINSZ if tty => {
            let (rows, cols) = t.unwrap().winsize();
            let mut b = [0u8; 8];
            b[0..2].copy_from_slice(&rows.to_le_bytes());
            b[2..4].copy_from_slice(&cols.to_le_bytes());
            write_user(arg, &b)?;
            Ok(0)
        }
        TIOCSWINSZ if tty => {
            let b = syscall::user_bytes(arg, 8)?;
            t.unwrap().set_winsize(u16::from_le_bytes([b[0], b[1]]), u16::from_le_bytes([b[2], b[3]]));
            Ok(0)
        }
        TCGETS if tty => {
            write_user(arg, &t.unwrap().termios().to_bytes())?;
            Ok(0)
        }
        TCSETS | TCSETSW | TCSETSF if tty => {
            let nt = crate::tty::Termios::from_bytes(syscall::user_bytes(arg, 36)?);
            if master {
                t.unwrap().set_termios_raw(nt, request == TCSETSF);
            } else {
                t.unwrap().set_termios(nt, request == TCSETSF)?;
            }
            Ok(0)
        }
        TCFLSH if tty => t.unwrap().flush(arg).map(|_| 0),
        TCSBRK | TCSBRKP | TCXONC | TIOCEXCL | TIOCNXCL if tty => Ok(0),
        TIOCOUTQ if tty => {
            write_user(arg, &0u32.to_le_bytes())?;
            Ok(0)
        }
        // 키를 친 것처럼 넣기(루트만)
        TIOCSTI if tty && !master => {
            if vfs::cred().euid != 0 {
                return Err(SysError::Perm);
            }
            crate::policy::deny_admin("TIOCSTI")?;
            let c = syscall::user_bytes(arg, 1)?[0];
            let t = t.unwrap();
            if t.receive(&[c]).wake {
                t.wake();
            }
            Ok(0)
        }
        TIOCSCTTY if tty && !master => match &term {
            Some(TermRef::Pty(p)) => crate::tty::ioctl_sctty(p, arg == 1).map(|_| 0),
            _ => crate::tty::console_sctty().map(|_| 0),
        },
        TIOCNOTTY if tty && !master => {
            crate::tty::ioctl_notty();
            Ok(0)
        }
        TIOCVHANGUP if tty && !master => {
            if vfs::cred().euid != 0 {
                return Err(SysError::Perm);
            }
            crate::policy::deny_admin("TIOCVHANGUP")?;
            Ok(0)
        }
        TIOCGSID if tty => {
            let sid = match &term {
                Some(TermRef::Pty(p)) => p.sid.load(core::sync::atomic::Ordering::SeqCst),
                _ => scheduler::with_current(|t| t.sid),
            };
            if sid == 0 {
                return Err(SysError::NotTty);
            }
            write_user(arg, &(sid as u32).to_le_bytes())?;
            Ok(0)
        }
        KDGKBTYPE if tty && !matches!(term, Some(TermRef::Pty(_))) => {
            write_user(arg, &[2u8])?; // KB_101
            Ok(0)
        }
        KDGETMODE if tty && !matches!(term, Some(TermRef::Pty(_))) => {
            write_user(arg, &0u32.to_le_bytes())?; // KD_TEXT
            Ok(0)
        }
        TIOCGPGRP if tty => {
            // (46단계) 제어 터미널이어야 해요(주인 쪽 번호로는 언제나 물어볼 수 있어요). 셸은 ENOTTY를 보고 작업 제어를 끄는데,
            // 남의 앞쪽 그룹을 알려 주면 "앞쪽이 될 때까지" SIGTTIN으로 끝없이 멈춰요.
            let t = t.unwrap();
            let mine = if t.is_console() {
                crate::tty::owns_console()
            } else {
                master || scheduler::with_current(|x| x.ctty.as_ref().is_some_and(|c| core::ptr::eq(&**c, t)))
            };
            if !mine {
                return Err(SysError::NotTty);
            }
            // 정해진 앞쪽 그룹이 없으면 부른 프로세스의 그룹을 알려 줘요(셸이 작업 제어를 켤 수 있게).
            let fg = match t.foreground() {
                0 => scheduler::with_current(|t| t.pgid),
                fg => fg,
            };
            write_user(arg, &(fg as u32).to_le_bytes())?;
            Ok(0)
        }
        TIOCSPGRP if tty => {
            let pgid = u32::from_le_bytes(syscall::user_bytes(arg, 4)?.try_into().unwrap()) as i32;
            if pgid <= 0 {
                return Err(SysError::Invalid);
            }
            // (46단계) 제어 터미널이어야 하고(주인 쪽 번호로 불러도), 같은 세션에 있는 그룹이어야 해요. 터미널은 앞쪽 그룹에
            // 시그널을 보내니, 아무 그룹이나 고를 수 있으면 안 돼요. 콘솔은 콘솔 세션의 것이에요.
            let t = t.unwrap();
            let mine = if t.is_console() {
                crate::tty::owns_console()
            } else {
                scheduler::with_current(|x| x.ctty.as_ref().is_some_and(|c| core::ptr::eq(&**c, t)))
            };
            if !mine {
                return Err(SysError::NotTty);
            }
            crate::tty::may_front(pgid as u64)?;
            t.set_foreground(pgid as u64);
            crate::undo::tty_owner(pgid as u64); // (50단계)
            Ok(0)
        }
        // (12단계) 지금 바로 읽을 수 있는 바이트 수
        FIONREAD => {
            let n = match &h {
                Handle::Socket(sock) => crate::socket::pending(sock),
                Handle::PipeRead(p) | Handle::PipeBoth(p) => p.len(),
                Handle::Keyboard | Handle::Console => crate::tty::pending(),
                Handle::PtySlave(t) => t.pending(),
                Handle::PtyMaster(t) => t.master_pending(),
                Handle::Anon(a) => a.readable_bytes(), // (34단계) inotify 등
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
        // (36단계) /dev/rtc0: hwclock이 쓰는 날짜·시각 읽기와 쓰기
        _ if matches!(h, Handle::File { file: vfs::FileId::Dev(vfs::DEV_RTC), .. }) => rtc_ioctl(request, arg),
        // (53단계) /dev/vsock의 IOCTL_VM_SOCKETS_GET_LOCAL_CID
        _ if matches!(h, Handle::File { file: vfs::FileId::Dev(vfs::DEV_VSOCK), .. }) && request == 0x7b9 => {
            write_user(arg, &crate::vsock::local_cid().to_le_bytes()).map(|_| 0)
        }
        // (19단계) 소켓의 장치 ioctl(ifconfig, route)
        _ if matches!(h, Handle::Socket(_)) => crate::netif::ioctl(request, arg).unwrap_or(Err(SysError::NotTty)),
        _ => Err(SysError::NotTty),
    }
}

// (36단계) RTC ioctl 번호. struct rtc_time은 int 9개(36바이트): 초, 분, 시, 일, 달(0~11), 해(-1900), 요일, 해의 날, 서머타임.
const RTC_RD_TIME: u64 = 0x8024_7009;
const RTC_SET_TIME: u64 = 0x4024_700a;
const RTC_AIE_ON: u64 = 0x7001;
const RTC_PIE_OFF: u64 = 0x7006;
const RTC_ALM_READ: u64 = 0x8024_7008;
const RTC_WKALM_RD: u64 = 0x8028_7010;
const RTC_IRQP_READ: u64 = 0x8008_700b;

fn rtc_ioctl(request: u64, arg: u64) -> SysResult {
    match request {
        RTC_RD_TIME => {
            let t = crate::clock::rtc_read().ok_or(SysError::Io)?;
            let f = [t.sec, t.min, t.hour, t.day, t.month - 1, t.year - 1900, t.wday(), t.yday(), 0];
            let mut b = [0u8; 36];
            for (i, v) in f.iter().enumerate() {
                b[i * 4..i * 4 + 4].copy_from_slice(&(*v as i32).to_le_bytes());
            }
            write_user(arg, &b)?;
            Ok(0)
        }
        RTC_SET_TIME => {
            // 리눅스는 CAP_SYS_TIME이 있어야 해요.
            if vfs::cred().euid != 0 {
                return Err(SysError::Perm);
            }
            crate::policy::deny_admin("RTC_SET_TIME")?;
            let b = syscall::user_bytes(arg, 36)?;
            let f = |i: usize| i32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()) as i64;
            let t = crate::clock::RtcTime { sec: f(0), min: f(1), hour: f(2), day: f(3), month: f(4) + 1, year: f(5) + 1900 };
            if !crate::clock::rtc_write(&t) {
                return Err(SysError::Invalid);
            }
            crate::undo::outside("hardware clock set"); // (50단계)
            Ok(0)
        }
        // 인터럽트(1초마다, 알람, 주기)와 알람은 없어요. hwclock은 EINVAL이면 바쁘게 기다리며 초가 바뀌는 때를 찾아요.
        RTC_AIE_ON..=RTC_PIE_OFF | RTC_ALM_READ | RTC_WKALM_RD | RTC_IRQP_READ => Err(SysError::Invalid),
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
            // (19단계) 줄 규칙대로 읽을 것이 있으면(ICANON이면 완성된 줄). 뒤쪽 작업은 읽으면 SIGTTIN을 받으니
            // "읽을 수 있음"으로 알려 줘요(리눅스와 같아요).
            let fg = scheduler::foreground();
            let background = fg != 0 && scheduler::with_current(|t| t.pgid) != fg;
            POLLOUT | if crate::tty::readable() || background { POLLIN } else { 0 }
        }
        Handle::File { .. } | Handle::Dir { .. } | Handle::Null => POLLIN | POLLOUT,
        // (20단계) 가상 터미널
        Handle::PtySlave(t) => {
            let fg = t.foreground();
            let background = fg != 0 && scheduler::with_current(|x| x.pgid) != fg;
            if t.hung_up() { POLLIN | POLLHUP } else { POLLOUT | if t.readable() || background { POLLIN } else { 0 } }
        }
        Handle::PtyMaster(t) => {
            let (data, closed) = t.master_poll();
            POLLOUT | if data { POLLIN } else { 0 } | if closed { POLLHUP } else { 0 }
        }
        Handle::PipeRead(p) => {
            let (data, _, _, writer_closed) = p.poll_state();
            (if data || writer_closed { POLLIN } else { 0 }) | if writer_closed { POLLHUP } else { 0 }
        }
        Handle::PipeBoth(p) => {
            let (data, room, _, _) = p.poll_state();
            (if data { POLLIN } else { 0 }) | if room { POLLOUT } else { 0 }
        }
        Handle::PipeWrite(p) => {
            let (_, room, reader_closed, _) = p.poll_state();
            if reader_closed { POLLOUT | POLLERR } else if room { POLLOUT } else { 0 }
        }
        Handle::Socket(sock) => crate::socket::poll_bits(sock),
        Handle::Epoll(ep) => if ep.any_ready() { POLLIN } else { 0 },
        // (28단계) 카운터가 0이 아니면 읽기, 더할 자리가 있으면 쓰기
        Handle::EventFd(ev) => {
            let (r, w) = ev.poll_state();
            (if r { POLLIN } else { 0 }) | if w { POLLOUT } else { 0 }
        }
        // (34단계) timerfd, signalfd, inotify
        Handle::Anon(a) => {
            let (r, w) = a.poll_state();
            (if r { POLLIN } else { 0 }) | if w { POLLOUT } else { 0 }
        }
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
    Ok(Some(crate::clock::ticks_for(sec.saturating_mul(1_000_000_000).saturating_add(nsec))))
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
    if count > crate::task::MAX_FILES as u64 {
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
    let ticks = if ms < 0 { None } else { Some(crate::clock::ticks_for(ms as u64 * 1_000_000)) };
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
        let mut b = [0u8; 16];
        b.copy_from_slice(syscall::user_bytes(timeout, 16)?);
        // 리눅스의 select는 100만 마이크로초 이상도 초로 바꿔 받아 줘요.
        let (sec, usec) = (i64::from_le_bytes(b[0..8].try_into().unwrap()), i64::from_le_bytes(b[8..16].try_into().unwrap()));
        if sec < 0 || usec < 0 {
            return Err(SysError::Invalid);
        }
        b[0..8].copy_from_slice(&sec.saturating_add(usec / 1_000_000).to_le_bytes());
        b[8..16].copy_from_slice(&(usec % 1_000_000).to_le_bytes());
        Some(crate::clock::ticks_for(read_timeval_ns(&b)?))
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
    // (33단계) RLIMIT_AS / RLIMIT_DATA를 넘으면 늘리지 않아요(brk는 실패하면 옛 끝을 돌려줘요. malloc이 mmap으로 넘어가요).
    if new_top > old_top && !vm::within_limits(new_top - start, true, Some((start, start + process::BRK_MAX))) {
        return Ok(end);
    }
    if !region_room() {
        return Ok(end);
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
/// 파일은 지금 바로 복사해 넣어요(MAP_PRIVATE: 바꿔도 파일은 그대로).
/// (27단계) MAP_SHARED는 shm.rs: 램디스크 파일이면 파일 페이지의 프레임을 모두가 같이 붙이고,
/// 익명이면 0으로 찬 프레임을 지금 다 붙여서 fork한 자식과 같이 써요. 디스크 파일의 쓰기 가능 MAP_SHARED는 아직 못 해요.
fn sys_mmap(addr: u64, len: u64, prot: u64, flags: u64, fd: u64, offset: u64) -> SysResult {
    if len == 0 || offset % PAGE_SIZE != 0 {
        return Err(SysError::Invalid);
    }
    // (51단계) 아래의 덧셈이 넘치지 않게 여기서 걸러요.
    if len > USER_END {
        return Err(SysError::NoMemory);
    }
    if offset > i64::MAX as u64 - USER_END {
        return Err(SysError::Invalid);
    }
    let anonymous = flags & MAP_ANONYMOUS != 0;
    let shared = flags & MAP_SHARED != 0;
    // (38단계) 정책 안: 실행할 메모리는 exec 규칙 안의 파일에서만 올려요(익명 메모리는 안 돼요).
    if prot & 4 != 0 && crate::policy::active() {
        let path = if anonymous { None } else { Some(crate::procfs::describe_fd(&*syscall::file(fd)?)) };
        crate::policy::check_map_exec(path.as_deref())?;
    }
    let mut read_only = false;
    // (45단계 점검) 다 붙일 때까지 열린 파일을 쥐고 있어요. 그 사이 다른 스레드가 닫고 지우면 아이노드 번호가 다른
    // 파일에 다시 쓰여서, 남의 파일 내용이 붙을 수 있어요.
    let _open;
    let file = if anonymous {
        None
    } else {
        let open = syscall::file(fd)?;
        if open.path_only() {
            return Err(SysError::BadFd);
        }
        if !open.readable() {
            return Err(SysError::Access); // (48단계) O_WRONLY로는 못 붙여요(리눅스와 같아요).
        }
        let file = match open.handle.clone() {
            Handle::File { file, writable } => {
                // (48단계) 쓰기를 봉인한 memfd: 쓰기로는 못 붙이고, 읽기로 붙인 것도 나중에 못 바꿔요.
                let sealed = crate::fsmisc::write_sealed(file);
                if sealed && shared && prot & 2 != 0 {
                    return Err(SysError::Perm);
                }
                read_only = !writable || sealed;
                if shared && !read_only && matches!(file, vfs::FileId::Ram(_)) {
                    crate::undo::before_map(file)?; // (50단계)
                }
                if shared && prot & 2 != 0 {
                    if !matches!(file, vfs::FileId::Ram(_)) {
                        // 공유 쓰기 매핑: 쓴 내용이 디스크 파일로 돌아가야 하는데, 그걸 아직 못 해요.
                        return Err(SysError::NoDevice);
                    }
                    if !writable {
                        return Err(SysError::Access);
                    }
                }
                Some(file)
            }
            _ => return Err(SysError::NoDevice),
        };
        _open = open;
        file
    };
    // (51단계) 서명된 프로그램만 실행: 실행할 메모리는 믿는 파일에서만 올려요. 확인한 바이트를 받아서 그대로 붙여요.
    let checked = if prot & 4 != 0 && crate::signed::watching() {
        let path = if anonymous { alloc::string::String::new() } else { crate::procfs::describe_fd(&*syscall::file(fd)?) };
        crate::signed::check_map(file, &path, shared, offset, vm::page_up(len))?
    } else {
        None
    };
    mmap_file_as(addr, len, prot, flags, file, offset, read_only, checked)
}

/// (34단계) mmap의 몸통. file이 None이면 익명. SysV shmat도 이걸 불러요(숨은 램디스크 파일을 MAP_SHARED로).
/// (45단계) 램디스크 파일의 MAP_PRIVATE를 복사 없이 나눠 붙인 페이지 수(부팅 뒤 모두)
pub static PRIVATE_SHARED_PAGES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub(crate) fn mmap_file(addr: u64, len: u64, prot: u64, flags: u64, file: Option<vfs::FileId>, offset: u64) -> SysResult {
    mmap_file_as(addr, len, prot, flags, file, offset, prot & 2 == 0, None) // shmat(SHM_RDONLY)도 나중에 쓰기를 못 켜요.
}

/// read_only: 쓸 수 없는 번호로 붙여요. MAP_SHARED면 mprotect로도 쓰기를 못 켜요(48단계).
/// checked: (51단계) 서명을 확인한 바이트(offset부터). 있으면 파일을 다시 읽지 않고 이걸 붙여요.
fn mmap_file_as(addr: u64, len: u64, prot: u64, flags: u64, file: Option<vfs::FileId>, offset: u64, read_only: bool, checked: Option<Vec<u8>>) -> SysResult {
    let len = vm::page_up(len);
    if len > USER_END {
        return Err(SysError::NoMemory); // (48단계) 뒤의 주소 계산이 넘치지 않게
    }
    offset.checked_add(len).ok_or(SysError::Overflow)?;
    let shared = flags & MAP_SHARED != 0;
    let anonymous = file.is_none();
    // 같이 쓰는 매핑: 익명이거나 램디스크 파일
    let shm_ino = match file {
        Some(vfs::FileId::Ram(i)) if shared => Some(i),
        _ => None,
    };
    let shared_kind = shared && (anonymous || shm_ino.is_some());
    crate::security::check_wx(prot, "mmap")?;
    let page_flags = vm::prot_to_flags(prot);
    // (48단계) 디스크 파일의 MAP_SHARED는 읽기용 복사본이라, 쓰기를 켜면 쓴 것이 조용히 사라져요. 그것도 막아요.
    let kind = if shared && file.is_some() && (read_only || !shared_kind) {
        Kind::SharedRo
    } else if shared_kind {
        Kind::Shared
    } else if file.is_some() {
        Kind::File
    } else {
        Kind::Mmap
    };
    let region = |start: u64| Region { start, end: start + len, flags: page_flags, kind };
    let fixed = flags & (MAP_FIXED | MAP_FIXED_NOREPLACE) != 0;
    // (33단계) RLIMIT_AS / RLIMIT_DATA
    if !vm::within_limits(len, !shared && prot & 2 != 0, fixed.then(|| (addr, addr.saturating_add(len)))) {
        return Err(SysError::NoMemory);
    }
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
        if !region_room() {
            return Err(SysError::NoMemory);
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
            if !vm::room(&mut mm.regions, 2) {
                return None;
            }
            vm::insert(&mut mm.regions, region(gap));
            Some((u.l4, gap))
        })
        .ok_or(SysError::NoMemory)?
    };
    if let (Some(ino), false) = (shm_ino, read_only) {
        vfs::mapped_writable(ino);
    }
    if shared_kind {
        // PROT_NONE도 프레임은 붙여 둬요(USER 비트 없이). 나중에 mprotect로 열면 같은 프레임이 보여요.
        let map_flags = if page_flags == 0 { memory::NO_EXECUTE } else { page_flags } | memory::SHARED_MAP;
        let size = match file {
            Some(f) => vfs::size(f)? as u64,
            None => u64::MAX,
        };
        let mut page = start;
        let mut added = 0;
        if let Some(ino) = shm_ino {
            // 파일 끝 뒤는 붙이지 않아요(건드리면 잘못된 접근).
            return map_file_pages(l4, start, len, ino, offset, size, map_flags, true);
        }
        crate::shm::make_room((len / PAGE_SIZE) as usize);
        while page < start + len {
            let Some(frame) = crate::shm::anon_page() else {
                return unmap_failed(start, len, added);
            };
            if memory::map(l4, page, frame, map_flags).is_err() {
                memory::release_frame(frame);
                return unmap_failed(start, len, added);
            }
            added += 1;
            page += PAGE_SIZE;
        }
        scheduler::with_current(|t| t.user.as_ref().unwrap().mm().pages += added);
        return Ok(start);
    }
    if let Some(file) = file {
        // 파일 내용을 지금 복사해 넣어요. 페이지를 붙일 땐 쓰기 가능으로 붙였다가 끝나고 원래 권한으로 바꿔요.
        let size = match &checked {
            Some(bytes) => offset + bytes.len() as u64,
            None => vfs::size(file)? as u64,
        };
        let mut page = start;
        let mut added = 0;
        // (45단계) 램디스크 파일의 MAP_PRIVATE는 복사하지 않고 페이지 표(shm.rs의 CACHE)의 프레임을 나눠 붙여요.
        // 동적 라이브러리(libcrypto.so 같은)를 여러 프로그램이 붙여도 프레임은 한 벌이에요. 쓰기 가능한 매핑은
        // 읽기 전용 + copy-on-write로 붙여서, 처음 쓸 때 그 페이지만 자기 복사본으로 갈라져요(fork와 같은 방식).
        // (51단계) 서명을 보는 동안 실행할 페이지는 나눠 붙이지 않아요. 파일에 쓴 것이 표의 프레임에도 바로 들어가서, 확인한 뒤에
        // 파일을 고치면 돌고 있는 코드가 바뀌어요.
        let own_copy = checked.is_some() || (prot & 4 != 0 && crate::signed::watching());
        if let (vfs::FileId::Ram(ino), false) = (file, own_copy) {
            if offset % PAGE_SIZE == 0 && page_flags != 0 {
                let ro_flags = (page_flags & !memory::WRITABLE)
                    | if page_flags & memory::WRITABLE != 0 { memory::COPY_ON_WRITE } else { 0 };
                // 파일 끝 뒤는 그대로 둬요(건드리면 0으로 찬 페이지가 생겨요).
                return map_file_pages(l4, start, len, ino, offset, size, ro_flags, false);
            }
        }
        crate::shm::make_room((len / PAGE_SIZE) as usize);
        let mut room = crate::oom::Room::new((len / PAGE_SIZE) as usize);
        while page < start + len {
            let file_at = offset + (page - start);
            if page_flags == 0 || file_at >= size {
                break; // (48단계) 여기부터는 붙일 것이 없어요.
            }
            let Some(frame) = memory::alloc_zeroed_frame() else {
                if room.more() {
                    continue;
                }
                return unmap_failed(start, len, added);
            };
            let buf = unsafe { core::slice::from_raw_parts_mut(memory::phys_to_virt(frame) as *mut u8, PAGE_SIZE as usize) };
            let read = match &checked {
                Some(bytes) => {
                    let part = &bytes[(page - start) as usize..];
                    let n = part.len().min(buf.len());
                    buf[..n].copy_from_slice(&part[..n]);
                    Ok(n)
                }
                None => vfs::read(file, file_at as usize, buf),
            };
            if read.is_err() || memory::map(l4, page, frame, page_flags).is_err() {
                memory::free_frame(frame);
                if read.is_ok() && room.more() {
                    continue;
                }
                let _ = unmap_failed(start, len, added);
                return Err(read.err().unwrap_or(SysError::NoMemory));
            }
            added += 1;
            page += PAGE_SIZE;
        }
        scheduler::with_current(|t| t.user.as_ref().unwrap().mm().pages += added);
    }
    Ok(start)
}

/// (45단계 점검) mmap이 도중에 실패했어요: 붙인 만큼(added)을 이 프로세스 몫에 적은 뒤에 모두 떼요.
/// 안 적고 떼면 페이지 수(/proc의 RSS, OOM 점수)가 실제보다 적게 남아요.
fn unmap_failed(start: u64, len: u64, added: usize) -> SysResult {
    scheduler::with_current(|t| t.user.as_ref().unwrap().mm().pages += added);
    sys_munmap(start, len)?;
    Err(SysError::NoMemory)
}

/// (45단계) 램디스크 파일 ino의 페이지를 복사하지 않고 그대로 붙여요(shm.rs의 표). shared: MAP_SHARED인가요.
fn map_file_pages(l4: u64, start: u64, len: u64, ino: usize, offset: u64, size: u64, flags: u64, shared: bool) -> SysResult {
    let total = (len / PAGE_SIZE).min(size.saturating_sub(offset).div_ceil(PAGE_SIZE)) as usize;
    crate::shm::make_room(total);
    let mut frames = Vec::with_capacity(64);
    let mut added = 0usize;
    let mut room = crate::oom::Room::new(total);
    'pages: while added < total {
        // 모자랄 때는 조금씩 붙여요. 한 번에 다 가져가면 페이지 테이블에 쓸 프레임이 안 남아요.
        let n = (total - added).min(if room.tight() { 8 } else { usize::MAX });
        let got_all = crate::shm::file_pages(ino, offset / PAGE_SIZE + added as u64, n, shared, &mut frames);
        for (i, &frame) in frames.iter().enumerate() {
            if memory::map(l4, start + added as u64 * PAGE_SIZE, frame, flags).is_err() {
                for &f in &frames[i..] {
                    memory::release_frame(f);
                }
                if room.more() {
                    continue 'pages;
                }
                return unmap_failed(start, len, added);
            }
            added += 1;
        }
        if !got_all && !room.more() {
            return unmap_failed(start, len, added);
        }
    }
    if !shared {
        PRIVATE_SHARED_PAGES.fetch_add(added as u64, core::sync::atomic::Ordering::Relaxed);
    }
    scheduler::with_current(|t| t.user.as_ref().unwrap().mm().pages += added);
    Ok(start)
}

/// (45단계 점검) 구역 목록에 두 개까지 더 적을 자리가 있나요(vm::room). 페이지를 건드리기 전에 봐요.
fn region_room() -> bool {
    scheduler::with_current(|t| t.user.as_ref().is_some_and(|u| vm::room(&mut u.mm().regions, 2)))
}

pub(crate) fn sys_munmap(addr: u64, len: u64) -> SysResult {
    if addr % PAGE_SIZE != 0 || len == 0 {
        return Err(SysError::Invalid);
    }
    let end = addr.checked_add(vm::page_up(len)).ok_or(SysError::Invalid)?;
    if addr < USER_START || end > USER_END {
        return Err(SysError::Invalid);
    }
    let l4 = scheduler::with_current(|t| t.user.as_ref().map(|u| u.l4)).ok_or(SysError::Invalid)?;
    if !region_room() {
        return Err(SysError::NoMemory);
    }
    vm::unmap_range(l4, addr, end);
    scheduler::with_current(|t| vm::remove_range(&mut t.user.as_ref().unwrap().mm().regions, addr, end));
    Ok(0)
}

pub(crate) fn sys_mprotect(addr: u64, len: u64, prot: u64) -> SysResult {
    if addr % PAGE_SIZE != 0 {
        return Err(SysError::Invalid);
    }
    let end = addr.checked_add(vm::page_up(len)).ok_or(SysError::Invalid)?;
    if addr < USER_START || end > USER_END {
        return Err(SysError::NoMemory);
    }
    crate::security::check_wx(prot, "mprotect")?;
    // (38단계) 정책 안: 실행할 수 없던 곳을 실행할 수 있게 바꾸지 못해요(쓴 내용을 코드로 만드는 길).
    // (51단계) 서명된 프로그램만 실행할 때도 같아요.
    if prot & 4 != 0 && (crate::policy::active() || crate::signed::watching()) {
        let ok = scheduler::with_current(|t| {
            let mm = t.user.as_ref().unwrap().mm();
            let mut covered = addr;
            let mut regs: Vec<(u64, u64, u64)> = mm.regions.iter().filter(|r| r.start < end && r.end > addr).map(|r| (r.start, r.end, r.flags)).collect();
            regs.sort_by_key(|r| r.0);
            for (st, en, fl) in regs {
                if st > covered || fl == 0 || fl & memory::NO_EXECUTE != 0 {
                    return false;
                }
                covered = en;
            }
            covered >= end
        });
        if !ok {
            if crate::policy::active() {
                return Err(crate::policy::deny_new_exec(addr));
            }
            crate::signed::check_new_exec("mprotect", addr)?;
        }
    }
    // (48단계) 쓸 수 없는 번호로 붙인 MAP_SHARED는 쓰기를 못 켜요(켜면 읽기만 되는 파일이 고쳐져요).
    if prot & 2 != 0 && scheduler::with_current(|t| t.user.as_ref().unwrap().mm().regions.iter().any(|r| r.kind == Kind::SharedRo && r.start < end && r.end > addr)) {
        return Err(SysError::Access);
    }
    let flags = vm::prot_to_flags(prot);
    let l4 = scheduler::with_current(|t| t.user.as_ref().map(|u| u.l4)).ok_or(SysError::Invalid)?;
    if !region_room() {
        return Err(SysError::NoMemory);
    }
    let mut page = addr;
    while page < end {
        let next = memory::skip_hole(l4, page); // (48단계)
        if next != page {
            page = next;
            continue;
        }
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
        let ns = crate::linuxext::read_timespec(timeout)?; // (46단계) 음수나 1초 넘는 나노초는 EINVAL
        crate::interrupts::TICKS.load(core::sync::atomic::Ordering::Relaxed) + crate::clock::ticks_for(ns)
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
            t.sigwait = 0;
            Some((sig, crate::signal::pop_pending(t, sig)))
        });
        if let Some((sig, si)) = got {
            if info != 0 {
                write_user(info, &crate::signal::siginfo_bytes(sig, &si))?;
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
    let left = scheduler::real_timer().0.saturating_sub(now).div_ceil(hz);
    scheduler::set_real_timer(if secs == 0 { 0 } else { now + secs.min(1 << 32) * hz }, 0);
    left
}

fn itimerval(interval_ticks: u64, value_ticks: u64) -> [u8; 32] {
    let mut b = [0u8; 32];
    b[0..16].copy_from_slice(&timeval(interval_ticks.saturating_mul(TICK_NS)));
    b[16..32].copy_from_slice(&timeval(value_ticks.saturating_mul(TICK_NS)));
    b
}

/// (48단계) 음수나 100만 마이크로초 이상이면 EINVAL(전에는 큰 값에서 셈이 넘쳤어요).
fn read_timeval_ns(b: &[u8]) -> Result<u64, SysError> {
    let sec = u64::from_le_bytes(b[0..8].try_into().unwrap());
    let usec = u64::from_le_bytes(b[8..16].try_into().unwrap());
    if sec as i64 <= -1 || usec >= 1_000_000 {
        return Err(SysError::Invalid);
    }
    Ok(sec.saturating_mul(1_000_000_000).saturating_add(usec * 1000))
}

/// getitimer/setitimer: ITIMER_REAL(0)은 벽시계 시간으로 SIGALRM. (48단계) VIRTUAL(1)·PROF(2)는 CPU 시간(ptimer.rs)
fn sys_getitimer(which: u64, out: u64) -> SysResult {
    if which > 2 {
        return Err(SysError::Invalid);
    }
    if which != 0 {
        let (interval, left) = crate::ptimer::get_itimer(which);
        write_user(out, &itimerval(interval, left))?;
        return Ok(0);
    }
    let now = now_tick();
    let (at, interval) = scheduler::real_timer();
    write_user(out, &itimerval(interval, at.saturating_sub(now)))?;
    Ok(0)
}

fn sys_setitimer(which: u64, new: u64, old: u64) -> SysResult {
    if which > 2 {
        return Err(SysError::Invalid);
    }
    if old != 0 {
        sys_getitimer(which, old)?;
    }
    if which != 0 {
        let (mut value, mut interval) = (0, 0);
        if new != 0 {
            let b = syscall::user_bytes(new, 32)?;
            (interval, value) = (read_timeval_ns(&b[0..16])?.div_ceil(TICK_NS), read_timeval_ns(&b[16..32])?.div_ceil(TICK_NS));
        }
        crate::ptimer::set_itimer(which, value, interval);
        return Ok(0);
    }
    if new != 0 {
        let b = syscall::user_bytes(new, 32)?;
        let interval = read_timeval_ns(&b[0..16])?.div_ceil(TICK_NS);
        let value = crate::clock::ticks_for(read_timeval_ns(&b[16..32])?);
        scheduler::set_real_timer(if value == 0 { 0 } else { now_tick().saturating_add(value) }, interval);
    } else {
        scheduler::set_real_timer(0, 0); // (46단계) NULL이면 끄기예요(리눅스와 같아요).
    }
    Ok(0)
}

/// kill(pid, sig): pid > 0 그 프로세스, 0 내 그룹, -n 그룹 n.
pub(crate) fn sys_kill(pid: i64, sig: u64) -> SysResult {
    if sig > 64 {
        return Err(SysError::Invalid);
    }
    let target = match pid {
        0 => -(scheduler::with_current(|t| t.pgid) as i64),
        // 보낼 수 있는 프로세스 모두에게(나와 init 자리인 svd는 빼요). 봉한 기록 안에서는 밖의 것까지 건드리니 안 돼요.
        -1 => {
            crate::undo::deny_sealed("kill -1")?;
            -1
        }
        p => p,
    };
    if target == 1 && !crate::procfs::user_pid_exists(1) {
        return signal_init(sig);
    }
    // (38단계) 보낼 수 있는 상대만: 같은 사용자(또는 root), 정책 안이면 같은 세션
    let note = crate::undo::signal_note(target, sig); // (50단계)
    let r = scheduler::signal_user(target, sig)?;
    if let Some(n) = note {
        crate::undo::outside(&n);
    }
    if r.current_terminated {
        // 자기 자신에게 보냈고 기본 동작이 끝내기예요(abort()의 SIGABRT 등). 지금 끝내요.
        scheduler::exit_current(-(sig as i64));
    }
    Ok(0)
}

/// (19단계) 1번(init) 자리는 커널이 맡아요(/proc/1). busybox의 poweroff, reboot, halt는 리눅스에서처럼
/// init에게 시그널을 보내서 끄라고 해요: halt는 SIGUSR1, poweroff는 SIGUSR2, reboot는 SIGTERM.
fn signal_init(sig: u64) -> SysResult {
    if vfs::cred().euid != 0 {
        return Err(SysError::Perm);
    }
    crate::policy::deny_admin("signal init")?;
    crate::undo::deny_sealed("reboot")?; // (50단계)
    match sig {
        0 => Ok(0),
        10 | 12 => syscall::power_off(false),
        15 => syscall::power_off(true),
        _ => Ok(0), // init은 다른 시그널은 무시해요(리눅스의 init처럼).
    }
}

// ---------------------------------------------------------------------------
// 프로세스: clone, execve, wait4
// ---------------------------------------------------------------------------

const CLONE_VM: u64 = 0x100;
const CLONE_VFORK: u64 = 0x4000;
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
/// 같이 쓰며 자식이 exec할 때까지 부모를 재우기"예요. 메모리는 copy-on-write로 복제해도 자식이 하는 일(따로 받은
/// 스택에서 exec 하기)은 똑같이 돼요. (48단계) 부모 재우기는 이제 진짜로 해요.
fn sys_clone(regs: &Registers, flags: u64, stack: u64, ptid: u64, ctid: u64, tls: u64) -> SysResult {
    crate::pidfd::legacy_clone(regs, flags, stack, ptid, ctid, tls) // (48단계) clone3과 같은 몸통
}

fn sys_execve(regs: &mut Registers, path: u64, argv: u64, envp: u64) -> SysResult {
    let path = c_string(path, 4096)?;
    let path = String::from_utf8(path).map_err(|_| SysError::NotFound)?;
    exec_path(regs, path, argv, envp)
}

/// (21단계) execveat: dirfd 기준 경로, 또는 AT_EMPTY_PATH(0x1000)면 열어 둔 파일 그 자체를 실행해요(fexecve).
/// dropbear가 연결마다 자기 자신을 다시 실행할 때(fexecve) 써요. 그래야 연결마다 주소 배치(ASLR)가 새로 정해져요.
fn sys_execveat(regs: &mut Registers, dirfd: i64, path: u64, argv: u64, envp: u64, flags: u64) -> SysResult {
    const AT_EMPTY_PATH: u64 = 0x1000;
    const AT_SYMLINK_NOFOLLOW: u64 = 0x100;
    if flags & !(AT_EMPTY_PATH | AT_SYMLINK_NOFOLLOW) != 0 {
        return Err(SysError::Invalid);
    }
    let raw = c_string(path, 4096)?;
    let full = if raw.is_empty() {
        if flags & AT_EMPTY_PATH == 0 {
            return Err(SysError::NotFound);
        }
        let f = syscall::file(dirfd as u64)?;
        if !matches!(f.handle, Handle::File { .. }) || f.path.is_empty() {
            return Err(SysError::Access);
        }
        // (43단계) 열린 파일은 진짜 경로를 기억해요. 루트 밖 파일이면 실행하지 않아요.
        vfs::view_path(&f.path).ok_or(SysError::Access)?
    } else {
        crate::linuxfs::path_at(dirfd, path)?
    };
    exec_path(regs, full, argv, envp)
}

fn exec_path(regs: &mut Registers, path: String, argv: u64, envp: u64) -> SysResult {
    let mut total = 0;
    let mut argv = c_string_array(argv, &mut total)?;
    let envp = c_string_array(envp, &mut total)?;
    if argv.is_empty() {
        argv.push(Vec::from(path.as_bytes()));
    }
    let cwd = vfs::cwd();
    let image = process::exec(&cwd, &path, process::Args::from_argv(argv, envp))?;
    syscall::set_new_image(regs, &image);
    crate::sysvipc::exec_dropped(scheduler::current_tgid()); // (34단계) 붙여 둔 SysV 공유 메모리가 떨어져요.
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

fn sys_wait4(pid: i64, status: u64, options: u64, rusage: u64) -> SysResult {
    if status != 0 {
        c_out(status, 4)?;
    }
    // (19단계) 쓰레기 값이 보이지 않게 먼저 0으로 채워요(busybox time).
    if rusage != 0 {
        write_user(rusage, &[0u8; 144])?;
    }
    // (19단계) WUNTRACED(2), WCONTINUED(8): 멈추거나 다시 움직인 자식도 알려 줘요(셸의 작업 제어).
    // (48단계) __WALL(0x40000000), __WCLONE(0x80000000)도
    match scheduler::waitpid_opts(pid, options & (1 | 2 | 8 | 0xc000_0000))? {
        Some((child, st)) => {
            let value = match st {
                scheduler::WaitStatus::Exited(code) => wait_status(code),
                scheduler::WaitStatus::Stopped(sig) => ((sig as u32) << 8) | 0x7f,
                scheduler::WaitStatus::Trapped(code) => (code << 8) | 0x7f, // (48단계) ptrace
                scheduler::WaitStatus::Continued => 0xffff,
            };
            if status != 0 {
                write_user(status, &value.to_le_bytes())?;
            }
            // (48단계) 끝난 자식이 쓴 CPU 시간
            if matches!(st, scheduler::WaitStatus::Exited(_)) {
                let ticks = crate::sysmisc::reaped(child);
                if rusage != 0 {
                    write_user(rusage, &crate::sysmisc::rusage_bytes(ticks))?;
                }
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

fn getsid(pid: u64) -> SysResult {
    let me = scheduler::current_tgid();
    if pid == 0 || pid == me {
        return Ok(scheduler::with_current(|t| t.sid));
    }
    let mut found = None;
    scheduler::with_each(|t| {
        if t.tgid == pid && t.is_user() {
            found = Some(t.sid);
        }
    });
    found.ok_or(SysError::NoProcess)
}

/// (19단계) syslog(klogctl): dmesg가 커널 기록을 읽어요.
fn sys_syslog(kind: u64, buf: u64, len: u64) -> SysResult {
    match kind {
        0 | 1 => Ok(0), // 닫기/열기
        2 => {
            // (41단계) 리눅스처럼 새 글자만 주고, 없으면 기다려요(klogd). 시그널이 오면 EINTR.
            // 커널 메시지는 스케줄러 안에서도 찍혀서 깨우기를 걸지 않고, 0.1초마다 다시 봐요.
            if vfs::cred().euid != 0 {
                return Err(SysError::Perm);
            }
            if len == 0 {
                return Ok(0);
            }
            loop {
                let got = crate::klog::read_new(len as usize);
                if !got.is_empty() {
                    write_user(buf, &got)?;
                    return Ok(got.len() as u64);
                }
                if scheduler::signal_pending() {
                    return Err(SysError::Interrupted);
                }
                scheduler::sleep((pic::TIMER_HZ as u64 / 10).max(1));
            }
        }
        3 | 4 => {
            let all = crate::klog::read_all();
            let n = all.len().min(len as usize);
            let from = all.len() - n; // 버퍼가 작으면 마지막 부분을 줘요.
            write_user(buf, &all[from..])?;
            if kind == 4 {
                crate::klog::clear();
            }
            Ok(n as u64)
        }
        5 => {
            if vfs::cred().euid != 0 {
                return Err(SysError::Perm);
            }
            crate::policy::deny_admin("syslog clear")?;
            crate::klog::clear();
            Ok(0)
        }
        // 콘솔로 찍는 수준. (46단계) 커널 메시지는 모두 "정보"(6)라서, 수준이 6 이하면 콘솔(시리얼)에 안 찍고 dmesg에만 남겨요.
        6 | 7 | 8 => {
            if vfs::cred().euid != 0 {
                return Err(SysError::Perm);
            }
            crate::policy::deny_admin("syslog console level")?;
            if kind == 8 && !(1..=8).contains(&(len as i32)) {
                return Err(SysError::Invalid);
            }
            crate::serial::CONSOLE_OFF.store(kind == 6 || kind == 8 && (len as i32) <= 6, core::sync::atomic::Ordering::Relaxed);
            Ok(0)
        }
        9 => Ok(crate::klog::unread() as u64),
        10 => Ok(crate::klog::len() as u64),
        _ => Err(SysError::Invalid),
    }
}

/// (19단계) reboot: busybox의 poweroff, reboot, halt
fn sys_reboot(magic1: u64, magic2: u64, cmd: u64) -> SysResult {
    if magic1 as u32 != 0xfee1_dead || !matches!(magic2 as u32, 672274793 | 85072278 | 369367448 | 537993216) {
        return Err(SysError::Invalid);
    }
    if vfs::cred().euid != 0 {
        return Err(SysError::Perm);
    }
    crate::policy::deny_admin("reboot")?;
    crate::undo::deny_sealed("reboot")?; // (50단계) 끄면 기록이 사라져요.
    match cmd as u32 {
        0x4321_fedc | 0xcdef_0123 => syscall::power_off(false),
        0x0123_4567 => syscall::power_off(true),
        0 | 0x89ab_cdef => Ok(0), // Ctrl+Alt+Del 켜기/끄기
        _ => Err(SysError::Invalid),
    }
}

/// get/setpriority가 가리키는 것: 0 프로세스, 1 프로세스 그룹, 2 사용자. who가 0이면 나(내 그룹, 내 사용자)예요.
fn prio_match(which: u64, who: u64) -> Result<impl Fn(&crate::task::Task) -> bool, SysError> {
    if which > 2 {
        return Err(SysError::Invalid);
    }
    let who = who as u32 as u64;
    let who = match which {
        _ if who != 0 => who,
        0 => scheduler::current_tgid(),
        1 => scheduler::with_current(|t| t.pgid),
        _ => vfs::cred().uid as u64,
    };
    Ok(move |t: &crate::task::Task| {
        t.is_user()
            && match which {
                0 => t.tgid == who,
                1 => t.pgid == who,
                _ => t.cred.uid as u64 == who,
            }
    })
}

fn sys_getpriority(which: u64, who: u64) -> SysResult {
    let hit = prio_match(which, who)?;
    let mut best: Option<i32> = None;
    scheduler::with_each(|t| {
        if hit(t) {
            best = Some(best.map_or(t.nice, |b| b.min(t.nice)));
        }
    });
    // 커널은 20 - nice를 돌려줘요(음수를 피하려고). musl이 다시 nice로 바꿔요.
    best.map(|n| (20 - n) as u64).ok_or(SysError::NoProcess)
}

pub(crate) fn sys_setpriority(which: u64, who: u64, prio: u64) -> SysResult {
    let hit = prio_match(which, who)?;
    let nice = (prio as i32).clamp(-20, 19);
    let c = vfs::cred();
    let mut found = false;
    let mut denied = false;
    scheduler::with_each(|t| {
        if hit(t) {
            found = true;
            if (c.euid != 0 && (nice < t.nice || t.cred.uid != c.euid)) || !crate::policy::in_scope(&c.policy, &t.cred.policy) {
                // (38단계) 정책 안이면 같은 세션의 프로세스만
                denied = true;
            } else {
                t.nice = nice;
            }
        }
    });
    if !found {
        Err(SysError::NoProcess)
    } else if denied {
        Err(SysError::Access)
    } else {
        Ok(0)
    }
}

/// (29단계) adjtimex / clock_adjtime(CLOCK_REALTIME): NTP 프로그램(busybox ntpd, chrony)이 시계를 맞추는 문.
/// struct timex(208바이트)를 읽고, 바꾸라는 칸만 바꾸고, 지금 값을 써서 돌려줘요.
/// 리눅스는 ADJ_OFFSET을 PLL로 조금씩(slew) 맞추지만, Ferrox는 그 자리에서 한 번에 옮겨요(step).
/// CLOCK_MONOTONIC은 어느 쪽이든 그대로라 sleep과 타이머는 흔들리지 않아요.
fn sys_adjtimex(ptr: u64) -> SysResult {
    use core::sync::atomic::{AtomicI64, Ordering};
    const ADJ_OFFSET: u32 = 0x0001;
    const ADJ_FREQUENCY: u32 = 0x0002;
    const ADJ_MAXERROR: u32 = 0x0004;
    const ADJ_ESTERROR: u32 = 0x0008;
    const ADJ_STATUS: u32 = 0x0010;
    const ADJ_TIMECONST: u32 = 0x0020;
    const ADJ_SETOFFSET: u32 = 0x0100;
    const ADJ_NANO: u32 = 0x2000;
    const ADJ_TICK: u32 = 0x4000;
    const ADJ_OFFSET_SS_READ: u32 = 0xa001;
    const STA_UNSYNC: i64 = 0x0040;
    const STA_NANO: i64 = 0x2000;
    static FREQ: AtomicI64 = AtomicI64::new(0);
    static MAXERROR: AtomicI64 = AtomicI64::new(16_000_000);
    static ESTERROR: AtomicI64 = AtomicI64::new(16_000_000);
    static STATUS: AtomicI64 = AtomicI64::new(STA_UNSYNC);
    static CONSTANT: AtomicI64 = AtomicI64::new(2);
    static NANO: AtomicI64 = AtomicI64::new(0);

    let b = syscall::user_bytes(ptr, 208)?;
    let get = |off: usize| i64::from_le_bytes(b[off..off + 8].try_into().unwrap());
    let mut modes = u32::from_le_bytes(b[0..4].try_into().unwrap());
    if modes == ADJ_OFFSET_SS_READ {
        modes = 0; // 남은 slew 읽기: 늘 0
    }
    let (offset, freq, maxerr, esterr, status, constant, tv_sec, tv_frac) =
        (get(8), get(16), get(24), get(32), i32::from_le_bytes(b[40..44].try_into().unwrap()) as i64, get(48), get(72), get(80));
    if modes != 0 && vfs::cred().euid != 0 {
        return Err(SysError::Perm);
    }
    if modes != 0 {
        crate::policy::deny_admin("adjtimex")?;
        crate::undo::outside("clock adjusted"); // (50단계)
    }
    if modes & ADJ_TICK != 0 {
        return Err(SysError::Invalid); // 틱 길이는 바꿀 수 없어요
    }
    if modes & ADJ_NANO != 0 {
        NANO.store(1, Ordering::Relaxed);
    } else if modes & 0x1000 != 0 {
        NANO.store(0, Ordering::Relaxed); // ADJ_MICRO
    }
    let nano = NANO.load(Ordering::Relaxed) != 0;
    if modes & ADJ_SETOFFSET != 0 {
        if tv_frac < 0 || tv_frac >= if nano { 1_000_000_000 } else { 1_000_000 } {
            return Err(SysError::Invalid);
        }
        let frac_ns = if nano { tv_frac } else { tv_frac * 1000 };
        crate::clock::step(tv_sec.saturating_mul(1_000_000_000).saturating_add(frac_ns));
    }
    if modes & ADJ_OFFSET != 0 && modes & ADJ_SETOFFSET == 0 {
        let ns = if nano { offset } else { offset.saturating_mul(1000) };
        // 리눅스와 같은 한계(±0.5초). 그보다 크면 잘라요.
        crate::clock::step(ns.clamp(-500_000_000, 500_000_000));
    }
    if modes & ADJ_FREQUENCY != 0 {
        FREQ.store(freq.clamp(-(500 << 16), 500 << 16), Ordering::Relaxed);
    }
    if modes & ADJ_MAXERROR != 0 {
        MAXERROR.store(maxerr, Ordering::Relaxed);
    }
    if modes & ADJ_ESTERROR != 0 {
        ESTERROR.store(esterr, Ordering::Relaxed);
    }
    if modes & ADJ_STATUS != 0 {
        STATUS.store(status & 0xffff, Ordering::Relaxed);
    }
    if modes & ADJ_TIMECONST != 0 {
        CONSTANT.store(constant, Ordering::Relaxed);
    }
    let st = (STATUS.load(Ordering::Relaxed) & !STA_NANO) | if nano { STA_NANO } else { 0 };
    let now = crate::clock::now_ns();
    let mut out = [0u8; 208];
    out[0..4].copy_from_slice(&modes.to_le_bytes());
    let put = |o: &mut [u8; 208], off: usize, v: i64| o[off..off + 8].copy_from_slice(&v.to_le_bytes());
    put(&mut out, 16, FREQ.load(Ordering::Relaxed));
    put(&mut out, 24, MAXERROR.load(Ordering::Relaxed));
    put(&mut out, 32, ESTERROR.load(Ordering::Relaxed));
    out[40..44].copy_from_slice(&(st as i32).to_le_bytes());
    put(&mut out, 48, CONSTANT.load(Ordering::Relaxed));
    put(&mut out, 56, 1); // precision(µs)
    put(&mut out, 64, 500 << 16); // tolerance(ppm << 16)
    put(&mut out, 72, (now / 1_000_000_000) as i64);
    put(&mut out, 80, if nano { (now % 1_000_000_000) as i64 } else { (now % 1_000_000_000 / 1000) as i64 });
    put(&mut out, 88, (1_000_000 / pic::TIMER_HZ as u64) as i64); // tick(µs)
    write_user(ptr, &out)?;
    Ok(if st & STA_UNSYNC != 0 { 5 } else { 0 }) // TIME_ERROR / TIME_OK
}

/// settimeofday / clock_settime(CLOCK_REALTIME). unit: 두 번째 칸이 몇 ns 단위인지(timeval 1000, timespec 1).
fn sys_settime(ptr: u64, unit: u64) -> SysResult {
    if vfs::cred().euid != 0 {
        return Err(SysError::Perm);
    }
    crate::policy::deny_admin("settime")?;
    if ptr == 0 {
        return Ok(0);
    }
    let sec = read_u64(ptr)?;
    let frac = read_u64(ptr + 8)?;
    // (46단계) 리눅스의 timespec64_valid_settod: 나노초로 센 시각에서 30년은 남아 있어야 해요.
    const SEC_MAX: u64 = i64::MAX as u64 / 1_000_000_000 - 30 * 365 * 86_400;
    if sec >= SEC_MAX || frac >= 1_000_000_000 / unit {
        return Err(SysError::Invalid);
    }
    crate::clock::set_now(sec * 1_000_000_000 + frac * unit);
    crate::undo::outside("clock set"); // (50단계)
    Ok(0)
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
/// (27단계) futex의 "누구를 기다리나" 열쇠. 보통은 (주소 공간, 가상 주소)예요. MAP_SHARED 페이지면
/// 프로세스마다 가상 주소가 달라도 같은 프레임이니 (0, 물리 주소)로 해요. 그래야 다른 프로세스의
/// sem_post(FUTEX_WAKE)가 sem_wait(FUTEX_WAIT)로 자는 프로세스를 깨워요(Python multiprocessing의 잠금).
pub(crate) fn futex_key(l4: u64, addr: u64) -> (u64, u64) {
    match memory::shared_phys(l4, addr) {
        Some(phys) => (0, phys),
        None => (l4, addr),
    }
}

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
                let mut ns = (sec as u64).saturating_mul(1_000_000_000).saturating_add(nsec as u64);
                if cmd == 9 {
                    // WAIT_BITSET: 절대 시각(CLOCK_MONOTONIC, 또는 FUTEX_CLOCK_REALTIME이면 벽시계)
                    let now = if op & FUTEX_CLOCK_REALTIME != 0 { crate::clock::now_ns() } else { crate::clock::uptime_ns() };
                    ns = ns.saturating_sub(now);
                }
                now_tick + crate::clock::ticks_for(ns)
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
                    Ok(Some({ let (k, a) = futex_key(l4, addr); scheduler::futex_sleep(k, a, until) }))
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
            { let (k, a) = futex_key(l4, addr); Ok(scheduler::futex_wake(k, a, val.min(i32::MAX as u64))) }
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
            let ((k, a), (k2, a2)) = (futex_key(l4, addr), futex_key(l4, addr2));
            let (woken, moved) = scheduler::futex_requeue(k, a, val.min(i32::MAX as u64), k2, a2, timeout.min(i32::MAX as u64));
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
            let mut woken = { let (k, a) = futex_key(l4, addr); scheduler::futex_wake(k, a, val.min(i32::MAX as u64)) };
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
                woken += { let (k, a) = futex_key(l4, addr2); scheduler::futex_wake(k, a, timeout.min(i32::MAX as u64)) };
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
    scheduler::may_signal_thread(tid, sig)?;
    let note = crate::undo::signal_note(tid as i64, sig); // (50단계)
    let r = scheduler::signal_thread(tgid, tid, sig)?;
    if let Some(n) = note {
        crate::undo::outside(&n);
    }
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

/// (33단계) getrlimit, setrlimit, prlimit64(pid, resource, new, old). 몸통은 rlimit.rs예요.
fn sys_prlimit64(pid: u64, resource: u64, new: u64, old: u64) -> SysResult {
    let new_limit = if new != 0 {
        let mut b = [0u8; 16];
        b.copy_from_slice(syscall::user_bytes(new, 16)?);
        Some(crate::rlimit::decode(&b))
    } else {
        None
    };
    let pid = pid as u32 as i32;
    if pid < 0 {
        return Err(SysError::Invalid);
    }
    let result = crate::rlimit::prlimit(pid as u64, resource, new_limit);
    if let Some(l) = new_limit {
        let target = if pid == 0 { scheduler::current_tgid() } else { pid as u64 };
        crate::audit::rlimit(target, resource, l.cur, l.max, &result.map(|_| 0));
    }
    let prev = result?;
    if old != 0 {
        write_user(old, &crate::rlimit::encode(prev))?;
    }
    Ok(0)
}

fn sys_uname(out: u64) -> SysResult {
    let mut b = [0u8; 65 * 6];
    let host = crate::procfs::hostname();
    let dom = crate::procfs::domainname();
    let fields = ["Linux", host.as_str(), crate::procfs::RELEASE, crate::procfs::VERSION_TEXT, "x86_64", dom.as_str()];
    for (i, f) in fields.iter().enumerate() {
        let n = f.len().min(64);
        b[i * 65..i * 65 + n].copy_from_slice(&f.as_bytes()[..n]);
    }
    write_user(out, &b)?;
    Ok(0)
}

/// struct sysinfo (112바이트)
fn sys_sysinfo(out: u64) -> SysResult {
    let (used_frames, usable) = memory::frame_stats();
    let mut b = [0u8; 112];
    let uptime = crate::clock::uptime_ns() / 1_000_000_000;
    b[0..8].copy_from_slice(&uptime.to_le_bytes());
    let loads = crate::procfs::loads_sysinfo();
    for i in 0..3 {
        b[8 + i * 8..16 + i * 8].copy_from_slice(&loads[i].to_le_bytes());
    }
    b[32..40].copy_from_slice(&usable.to_le_bytes()); // totalram
    b[40..48].copy_from_slice(&usable.saturating_sub(used_frames as u64 * PAGE_SIZE).to_le_bytes()); // freeram
    let procs = scheduler::task_count() as u16;
    b[80..82].copy_from_slice(&procs.to_le_bytes());
    b[104..108].copy_from_slice(&1u32.to_le_bytes()); // mem_unit
    write_user(out, &b)?;
    Ok(0)
}

pub(crate) fn timespec(ns: u64) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[0..8].copy_from_slice(&(ns / 1_000_000_000).to_le_bytes());
    b[8..16].copy_from_slice(&(ns % 1_000_000_000).to_le_bytes());
    b
}

pub(crate) fn timeval(ns: u64) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[0..8].copy_from_slice(&(ns / 1_000_000_000).to_le_bytes());
    b[8..16].copy_from_slice(&((ns % 1_000_000_000) / 1000).to_le_bytes());
    b
}

fn sys_clock_gettime(clock: u64, out: u64) -> SysResult {
    let ns = match clock {
        0 | 5 => crate::clock::now_ns(),           // CLOCK_REALTIME(_COARSE): 벽시계
        1 | 4 | 6 | 7 => crate::clock::uptime_ns(), // MONOTONIC, BOOTTIME: 부팅 뒤 지난 시간
        // (48단계) 프로세스(모든 스레드)나 스레드 하나가 쓴 CPU 시간, pthread_getcpuclockid의 시계
        _ => crate::ptimer::cpu_clock_ns(clock).ok_or(SysError::Invalid)?,
    };
    write_user(out, &timespec(ns))?;
    Ok(0)
}

/// nanosleep(요청, 남은 시간) / clock_nanosleep(시계, 플래그, 요청, 남은 시간)
/// TIMER_ABSTIME(플래그 1)이면 요청이 "그 시각까지".
fn sys_nanosleep(req: u64, flags: u64, clock: u64, rem: u64) -> SysResult {
    let b = syscall::user_bytes(req, 16)?;
    let sec = i64::from_le_bytes(b[0..8].try_into().unwrap());
    let nsec = i64::from_le_bytes(b[8..16].try_into().unwrap());
    if sec < 0 || !(0..1_000_000_000).contains(&nsec) {
        return Err(SysError::Invalid);
    }
    let mut ns = (sec as u64).saturating_mul(1_000_000_000).saturating_add(nsec as u64);
    if flags & 1 != 0 {
        let now = if clock == 0 { crate::clock::now_ns() } else { crate::clock::uptime_ns() };
        ns = ns.saturating_sub(now);
    }
    let tick = 1_000_000_000 / pic::TIMER_HZ as u64;
    let ticks = crate::clock::ticks_for(ns);
    // (12단계) 자는 동안 처리할 시그널이 오면 깨어나서 EINTR을 돌려줘요.
    let until = crate::interrupts::TICKS.load(core::sync::atomic::Ordering::Relaxed) + ticks;
    loop {
        let now = crate::interrupts::TICKS.load(core::sync::atomic::Ordering::Relaxed);
        if now >= until {
            return Ok(0);
        }
        if scheduler::signal_pending() {
            // (19단계) 남은 시간을 rem에 적어요(상대 시간일 때). busybox sleep은 req와 rem에 같은 곳을 줘서,
            // 멈췄다가(Ctrl+Z) 다시 움직이면 커널이 같은 호출을 다시 해서 남은 시간만 더 자요.
            if rem != 0 && flags & 1 == 0 {
                let left = (until - now).saturating_mul(tick).min(ns); // 아주 긴 잠은 올림한 틱이 u64 끝을 넘을 수 있어요.
                let mut out = [0u8; 16];
                out[0..8].copy_from_slice(&((left / 1_000_000_000) as i64).to_le_bytes());
                out[8..16].copy_from_slice(&((left % 1_000_000_000) as i64).to_le_bytes());
                let _ = write_user(rem, &out);
            }
            return Err(SysError::Interrupted);
        }
        scheduler::sleep(until - now);
    }
}
