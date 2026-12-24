//! 48단계: 모자란 리눅스 호환을 모아 잇는 곳이에요.
//!
//! 기능마다 파일이 따로 있어요(ptrace, seccomp, ns, ptimer, pidfd, xattr, fsmisc, sysmisc). 여기서는
//!  - 태스크마다 들고 다니는 상태(`TaskExt`, Task의 `x` 칸)를 한곳에 모으고
//!  - 시스템 호출 길의 두 자리(들어갈 때, 나올 때)와 감사 기록을 각 파일로 나눠 주고
//!  - linux.rs가 모르는 번호를 각 파일에 물어봐요.
//!
//! 시스템 호출 길은 아주 자주 지나가요. ptrace도 seccomp도 안 쓰는 태스크는 `hot`이 0이라 여기 들어오지 않아요.

use crate::syscall::SysResult;
use crate::syscall::Registers;
use crate::task::SigInfo;
use alloc::collections::VecDeque;
use core::sync::atomic::{AtomicU32, Ordering};

/// 시스템 호출에 들어가고 나올 때 멈춰야 해요(ptrace).
pub const HOT_TRACE: u32 = 1;
/// 시스템 호출을 걸러야 해요(seccomp).
pub const HOT_SECCOMP: u32 = 2;

/// 태스크(스레드)마다 붙는 48단계 상태. 바꾸는 건 자기 자신이거나, 스케줄러 락을 쥔 쪽이에요.
pub struct TaskExt {
    /// HOT_* 비트. 다른 CPU의 추적자가 켤 수도 있어서 원자 변수예요.
    pub hot: AtomicU32,
    /// 실시간 시그널(32~64번) 줄. 첫 하나는 pending·siginfo에 있고, 여기는 그다음 것들이에요(signal.rs).
    pub rtq: VecDeque<(u8, SigInfo)>,
    pub trace: crate::ptrace::State,
    pub sec: crate::seccomp::State,
    pub ns: crate::ns::State,
    pub timers: crate::ptimer::State,
    pub proc: crate::pidfd::State,
    pub misc: crate::sysmisc::State,
    /// 마지막 CPU 예외(trap.rs). 시그널 프레임에 보여 줘요.
    pub fault: crate::trap::Fault,
}

impl TaskExt {
    pub fn new() -> TaskExt {
        TaskExt {
            hot: AtomicU32::new(0),
            rtq: VecDeque::new(),
            trace: crate::ptrace::State::new(),
            sec: crate::seccomp::State::new(),
            ns: crate::ns::State::new(),
            timers: crate::ptimer::State::new(),
            proc: crate::pidfd::State::new(),
            misc: crate::sysmisc::State::new(),
            fault: Default::default(),
        }
    }

    /// fork(thread = false)나 clone(CLONE_THREAD)이 만든 아이의 상태. 기다리는 시그널은 물려받지 않아요.
    pub fn inherited(&self, thread: bool) -> TaskExt {
        let x = TaskExt {
            hot: AtomicU32::new(0),
            rtq: VecDeque::new(),
            trace: self.trace.inherited(thread),
            sec: self.sec.inherited(thread),
            ns: self.ns.inherited(thread),
            timers: self.timers.inherited(thread),
            proc: self.proc.inherited(thread),
            misc: self.misc.inherited(thread),
            fault: Default::default(),
        };
        x.refresh_hot();
        x
    }

    /// execve가 새 프로그램으로 바꾸기로 했어요(되돌릴 수 없는 자리).
    pub fn on_exec(&mut self) {
        self.trace.on_exec();
        self.sec.on_exec();
        self.ns.on_exec();
        self.timers.on_exec();
        self.proc.on_exec();
        self.misc.on_exec();
        self.refresh_hot();
    }

    /// 상태를 바꾼 뒤에는 꼭 불러요: 시스템 호출 길이 볼 깃발을 다시 정해요.
    pub fn refresh_hot(&self) {
        let mut h = 0;
        if self.trace.wants_syscalls() {
            h |= HOT_TRACE;
        }
        if self.sec.active() {
            h |= HOT_SECCOMP;
        }
        self.hot.store(h, Ordering::SeqCst);
    }

    pub fn proc_ext(&self) -> ProcExt {
        ProcExt { tracer: self.trace.tracer_pid(), ..self.sec.proc_ext() }
    }
}

/// /proc/<pid>/status에 쓰는 것
#[derive(Clone, Default)]
pub struct ProcExt {
    pub tracer: u64,
    pub no_new_privs: bool,
    /// 0 = 없음, 1 = strict, 2 = filter
    pub seccomp: u8,
    pub seccomp_filters: u32,
    /// PR_SET_DUMPABLE 0이거나 사용자가 바뀐 프로세스: /proc/<pid>의 파일 주인이 root예요(같은 사용자도 못 들여다봐요).
    pub undumpable: bool,
}

/// 리눅스 시스템 호출에 들어가기 직전(hot != 0일 때만). 순서는 리눅스와 같아요: ptrace가 먼저 멈춰서 번호와
/// 인자를 바꿀 수 있고, seccomp는 그 바뀐 것을 봐요. 돌려준 값이 Some이면 시스템 호출은 하지 않아요.
pub fn syscall_enter(regs: &mut Registers, hot: u32) -> Option<SysResult> {
    if hot & HOT_TRACE != 0 {
        if let Some(r) = crate::ptrace::syscall_enter(regs) {
            return Some(r);
        }
    }
    // ptrace가 멈춰 있는 사이에 바뀌었을 수 있어서 깃발 대신 상태를 다시 봐요.
    if crate::scheduler::current_hot() & HOT_SECCOMP != 0 {
        return crate::seccomp::check(regs);
    }
    None
}

/// 시스템 호출이 끝나고 결과를 rax에 넣은 뒤(시그널을 처리하기 전). number는 들어올 때(바꾼 뒤) 번호예요.
pub fn syscall_exit(regs: &mut Registers, number: u64) {
    crate::ptrace::syscall_exit(regs, number);
}

/// int 0x80(우리 OS 방식 호출)에 들어갈 때(hot != 0일 때만).
pub fn native_enter(regs: &mut Registers) {
    crate::seccomp::check_native(regs);
}

/// linux.rs가 모르는 번호. None이면 여기에도 없어요(ENOSYS).
pub fn call(number: u64, regs: &mut Registers) -> Option<SysResult> {
    crate::ptrace::call(number, regs)
        .or_else(|| crate::seccomp::call(number, regs))
        .or_else(|| crate::ptimer::call(number, regs))
        .or_else(|| crate::pidfd::call(number, regs))
        .or_else(|| crate::xattr::call(number, regs))
        .or_else(|| crate::fsmisc::call(number, regs))
        .or_else(|| crate::ns::call(number, regs))
        .or_else(|| crate::sysmisc::call(number, regs))
}

/// 감사 기록에 남길 호출이면 미리 모아요(audit.rs).
#[inline]
pub fn audit_before(number: u64, regs: &Registers) -> Option<crate::audit::Pending> {
    // 기록할 것이 있는 번호만(모든 시스템 호출이 여기를 지나가요). 모듈에 번호를 더하면 여기에도 적어요.
    if !matches!(number, 56 | 101 | 157 | 188..=190 | 197..=199 | 272 | 308 | 311 | 317 | 435 | 437 | 438 | 452) {
        return None;
    }
    audit_modules(number, regs)
}

#[inline(never)]
fn audit_modules(number: u64, regs: &Registers) -> Option<crate::audit::Pending> {
    crate::ptrace::audit_before(number, regs)
        .or_else(|| crate::seccomp::audit_before(number, regs))
        .or_else(|| crate::pidfd::audit_before(number, regs))
        .or_else(|| crate::xattr::audit_before(number, regs))
        .or_else(|| crate::fsmisc::audit_before(number, regs))
        .or_else(|| crate::ns::audit_before(number, regs))
}

/// exec할 때 setuid·setgid 비트를 볼까요? no_new_privs이거나, root가 아닌 프로세스가 지켜보고 있으면 안 봐요.
pub fn suid_allowed() -> bool {
    crate::seccomp::suid_allowed() && crate::ptrace::suid_allowed()
}
