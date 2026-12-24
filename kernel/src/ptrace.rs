//! 48단계: ptrace. 다른 프로세스를 멈추고 들여다보기(strace, 디버거), process_vm_readv/writev
//!
//! 한 프로세스(추적자)가 다른 스레드(대상)에 붙으면, 대상은 정해진 자리에서 스스로 멈추고 추적자를 기다려요.
//!
//!   - 시스템 호출에 들어가기 전과 나온 뒤(PTRACE_SYSCALL로 움직였을 때): syscall_enter, syscall_exit
//!   - 시그널을 받기 직전: signal_stop. 추적자가 시그널을 바꾸거나 없앨 수 있어요(SIGKILL만 빼고).
//!   - fork·vfork·clone·exec·exit, seccomp의 RET_TRACE: event_stop (PTRACE_SETOPTIONS로 켠 것만)
//!   - 프로세스 전체가 멈출 때(SIGSTOP)와 PTRACE_INTERRUPT: trap_if_asked
//!   - 명령 하나마다(PTRACE_SINGLESTEP): rflags의 TF를 켜 두면 CPU가 1번 예외(#DB)를 내요: on_debug
//!
//! 추적자는 wait4로 "왜 멈췄는지"를 받고, 멈춘 동안 레지스터(PTRACE_GETREGS)와 메모리(PTRACE_PEEKDATA,
//! process_vm_readv)를 보고 고쳐요. 멈추고 깨우는 일은 sched_trace.rs(scheduler::tracing)가 해요.
//!
//! 안전 규칙
//!   - 붙을 때만이 아니라 요청마다 권한을 다시 봐요(may_access, owner_ok). 대상이 권한을 얻으면 더는 못 봐요.
//!   - root가 아닌 추적자가 지켜보는 동안에는 setuid 프로그램이 권한을 얻지 못해요(suid_allowed).
//!   - (38단계) 정책 안에서는 같은 세션이나 그 안쪽만 지켜볼 수 있고, 남의 메모리·레지스터를 고치지는 못해요.
//!     고칠 수 있으면 "새 실행 메모리 금지" 같은 규칙을 돌아갈 수 있으니까요. 그래서 strace로 보기만 돼요.
//!   - 레지스터를 넣을 때 커널로 가는 주소, 특권 비트, 세그먼트는 받지 않아요(write_regs).
//!   - 읽기 전용 페이지에 쓰면(중단점 심기) 그 프로세스만의 복사본을 만들어 써요. 나눠 쓰던 프레임은 그대로예요.
//!
//! int 0x80(우리 OS 방식 호출)에는 들어가고 나올 때 멈추지 않아요. 시그널 멈춤은 거기서도 돼요.

use crate::memory::{self, PAGE_SIZE, USER, USER_END, USER_START, WRITABLE};
use crate::scheduler::{self, tracing};
use crate::syscall::Registers;
use crate::syscall::{SysError, SysResult};
use crate::task::{SigInfo, Task};
use crate::vfs::Cred;

// ---- 상태 ---------------------------------------------------------------------------------

/// 추적자가 대상을 어떻게 움직였나요?
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// PTRACE_CONT: 시그널과 이벤트에서만 멈춰요.
    Cont,
    /// PTRACE_SYSCALL: 다음 시스템 호출의 앞이나 뒤에서도 멈춰요.
    Syscall,
    /// PTRACE_SINGLESTEP: 명령 하나만 하고 멈춰요.
    Step,
}

/// 멈춘 자리의 종류
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Signal,
    Other,
    Entry,
    Exit,
    /// RET_TRACE의 데이터
    Seccomp(u32),
}

/// 멈춘 까닭
pub struct Stop {
    /// wait 상태의 위쪽(status >> 8): 시그널 번호, 또는 SIGTRAP | 이벤트 << 8
    pub code: u32,
    /// wait4가 이미 가져갔나요?
    pub reported: bool,
    /// PTRACE_GETSIGINFO가 보여 줄 것(붙기만 한 것의 단체 멈춤이면 없음)
    pub info: Option<(u64, SigInfo)>,
    pub phase: Phase,
    /// PTRACE_GETEVENTMSG가 줄 값(바꿀 때만)
    pub msg: Option<u64>,
}

/// 태스크마다 들고 다니는 상태(compat.rs의 TaskExt)
pub struct State {
    /// 지켜보는 프로세스(0이면 없음)
    pub tracer: u64,
    /// 붙은 스레드. 0이면(PTRACE_TRACEME) 추적자 프로세스의 아무 스레드나 요청할 수 있어요.
    pub tracer_thread: u64,
    pub seized: bool,
    pub options: u32,
    pub mode: Mode,
    pub stop: Option<Stop>,
    pub event_msg: u64,
    /// 멈춘 동안 커널 스택에 있는 사용자 레지스터의 자리(0이면 없음)
    pub regs: usize,
    /// 시스템 호출 번호(시스템 호출 안이 아니면 -1). 추적자가 고치면 그 번호를 대신 해요.
    pub orig_rax: u64,
    /// 다시 움직일 때 넣어 달라는 시그널
    pub inject: u64,
    /// PTRACE_LISTEN: 멈춘 채로 SIGCONT를 기다려요.
    pub listening: bool,
    /// 곧 멈춰야 해요(PTRACE_INTERRUPT, 갓 붙은 자식), SIGCONT가 왔다고 알려야 해요.
    pub trap_stop: bool,
    pub trap_notify: bool,
    /// 자동으로 붙은 새 자식(SEIZE가 아닌 것): SIGSTOP으로 시작해요.
    pub born: bool,
    /// 프로세스 전체가 이 시그널로 멈춰 있어요.
    pub group_stop: u64,
    /// TF를 추적자가 켰어요(프로그램이 스스로 켠 것과 구별해요).
    pub forced_tf: bool,
    /// 이번 시스템 호출이 만들 자식의 이벤트(1 fork, 2 vfork, 3 clone, 0 아님)
    child_event: u32,
    /// 그 이벤트를 이미 알렸나요(child_made)?
    child_told: bool,
    /// 시스템 호출에 들어올 때 syscall_enter를 지났나요(도중에 붙은 것과 구별해요)?
    entered: bool,
    exec_pending: bool,
    exit_reported: bool,
    /// 지금 커널에 들어온 자리의 레지스터(시스템 호출이나 signal::deliver 안일 때만, 아니면 0). exit_event가 봐요.
    pub frame: usize,
    /// 건너뛴 시스템 호출(NR_SKIP)의 결과
    skip_rax: u64,
    /// 추적자가 끊긴 시스템 호출의 결과를 정했어요: signal::deliver가 다시 하지 않아요.
    pub no_restart: bool,
}

impl State {
    pub const fn new() -> State {
        State {
            tracer: 0,
            tracer_thread: 0,
            seized: false,
            options: 0,
            mode: Mode::Cont,
            stop: None,
            event_msg: 0,
            regs: 0,
            orig_rax: !0,
            inject: 0,
            listening: false,
            trap_stop: false,
            trap_notify: false,
            born: false,
            group_stop: 0,
            forced_tf: false,
            child_event: 0,
            child_told: false,
            entered: false,
            exec_pending: false,
            exit_reported: false,
            frame: 0,
            skip_rax: ENOSYS_RAX,
            no_restart: false,
        }
    }

    /// 추적자가 막 붙었어요. 방금 떨어진 앞 추적자가 남긴 것(아직 안 들어간 시그널, TF)은 그대로 둬요.
    pub fn link(&mut self, tracer: u64, thread: u64, seized: bool, options: u32) {
        *self = State { tracer, tracer_thread: thread, seized, options, inject: self.inject, forced_tf: self.forced_tf, ..State::new() };
    }

    /// fork·clone한 아이: 추적자가 그 이벤트를 켜 두었으면 아이도 같은 추적자가 지켜보며 멈춘 채로 시작해요.
    pub fn inherited(&self, _thread: bool) -> State {
        if self.tracer == 0 || self.child_event == 0 || self.options & (1 << self.child_event) == 0 {
            return State::new();
        }
        State {
            tracer: self.tracer,
            tracer_thread: self.tracer_thread,
            seized: self.seized,
            options: self.options,
            trap_stop: self.seized,
            born: !self.seized,
            ..State::new()
        }
    }

    /// 새 프로그램으로 바뀔 때
    pub fn on_exec(&mut self) {
        self.exec_pending = self.tracer != 0;
        self.forced_tf = false;
    }

    /// 시스템 호출 길에 들러야 하나요? (지켜보는 태스크는 언제나: 자식 이벤트도 거기서 봐요)
    pub fn wants_syscalls(&self) -> bool {
        self.tracer != 0
    }

    /// 사용자 모드로 돌아가기 전에 멈춰야 하나요?
    pub fn wants_trap(&self) -> bool {
        self.tracer != 0 && (self.trap_stop || self.trap_notify || self.born)
    }

    pub fn tracer_pid(&self) -> u64 {
        self.tracer
    }
}

// ---- 번호 ---------------------------------------------------------------------------------

const NR_PTRACE: u64 = 101;
const NR_VM_READV: u64 = 310;
const NR_VM_WRITEV: u64 = 311;
/// 추적자가 시스템 호출 번호를 -1로 바꾸면 그 호출을 건너뛰어요(seccomp 이벤트에서 바꾼 것이 여기까지 와요).
const NR_SKIP: u64 = !0;

const SIGTRAP: u64 = 5;
const SYSGOOD: u32 = 0x80;
const TRAP_BRKPT: i32 = 1;
const TRAP_TRACE: i32 = 2;
/// rflags의 트랩 비트: 켜져 있으면 명령 하나마다 #DB가 나요.
pub const TF: u64 = 0x100;

const EV_VFORK: u32 = 2;
const EV_EXEC: u32 = 4;
const EV_VFORK_DONE: u32 = 5;
const EV_EXIT: u32 = 6;
const EV_SECCOMP: u32 = 7;
pub const EVENT_STOP: u32 = 128;

const OPT_SYSGOOD: u32 = 1;
pub const OPT_EXITKILL: u32 = 0x10_0000;
const OPT_SUSPEND_SECCOMP: u32 = 0x20_0000;
const OPT_ALL: u32 = 0xff | OPT_EXITKILL | OPT_SUSPEND_SECCOMP;

const ENOSYS_RAX: u64 = (-38i64) as u64;
const EINTR_RAX: u64 = (-4i64) as u64;

/// 우리 번호면 Some(결과), 아니면 None
pub fn call(number: u64, regs: &mut Registers) -> Option<SysResult> {
    let (a, b, c, d, e, f) = (regs.rdi, regs.rsi, regs.rdx, regs.r10, regs.r8, regs.r9);
    match number {
        NR_PTRACE => Some(sys_ptrace(a, b as i32 as i64, c, d)),
        NR_VM_READV => Some(sys_process_vm(a as i32 as i64, b, c, d, e, f, false)),
        NR_VM_WRITEV => Some(sys_process_vm(a as i32 as i64, b, c, d, e, f, true)),
        NR_SKIP => scheduler::with_current(|t| (t.x.trace.tracer != 0).then_some(Ok(t.x.trace.skip_rax))),
        _ => None,
    }
}

/// 붙는 일과 남의 메모리에 쓰는 일은 커널 기록에 남겨요.
pub fn audit_before(number: u64, regs: &Registers) -> Option<crate::audit::Pending> {
    use core::fmt::Write;
    let (op, pid) = match number {
        NR_PTRACE => match regs.rdi {
            0 => ("traceme", scheduler::current_tgid()),
            16 => ("attach", regs.rsi as u32 as u64),
            0x4206 => ("seize", regs.rsi as u32 as u64),
            _ => return None,
        },
        NR_VM_WRITEV if regs.rdi as u32 as u64 != scheduler::current_tgid() => ("vm-write", regs.rdi as u32 as u64),
        _ => return None,
    };
    let mut fields = alloc::string::String::new();
    crate::audit::field(&mut fields, "op", op);
    let _ = write!(fields, ",\"target\":{}", pid);
    if let Some(name) = tracing::name_of(pid) {
        crate::audit::field(&mut fields, "target_comm", &name);
    }
    Some(crate::audit::Pending { ev: "ptrace", fields, post: crate::audit::Post::Nothing })
}

// ---- 권한 ---------------------------------------------------------------------------------

/// 사용자와 정책으로 볼 때 caller가 target을 지켜봐도 되는 사이인가요(dumpable은 빼고)?
pub fn owner_ok(caller: &Cred, target: &Task) -> bool {
    if !target.is_user() {
        return false;
    }
    let t = &target.cred;
    let same = [t.uid, t.euid, t.suid].iter().all(|u| *u == caller.uid) && [t.gid, t.egid, t.sgid].iter().all(|g| *g == caller.gid);
    (caller.euid == 0 || same) && crate::policy::in_scope(&caller.policy, &t.policy) && crate::undo::may_control(&caller.undo, &t.undo)
}

/// caller가 target의 메모리·레지스터·번호표를 들여다봐도 되나요(ptrace, process_vm_readv, pidfd_getfd, kcmp ...)?
/// 리눅스의 PTRACE_MODE_ATTACH_REALCREDS: root이거나, 대상의 uid·gid 셋이 모두 내 것과 같고 dumpable이어야 해요.
/// 그리고 (38단계) 정책 안에서는 같은 세션이나 그 안쪽만. root여도 정책은 넘지 못해요.
/// 요청 하나하나마다 새로 물어야 해요(붙은 뒤에 대상이 권한을 얻을 수도 있어요).
pub fn may_access(caller: &Cred, target: &Task) -> bool {
    owner_ok(caller, target) && (caller.euid == 0 || target.x.sec.dumpable())
}

/// root가 아닌 프로세스가 지켜보는 동안에는 setuid 프로그램이 권한을 얻지 못해요.
pub fn suid_allowed() -> bool {
    tracing::suid_ok()
}

/// 지금 태스크를 누가 지켜보고 있나요? (예외 처리가 "바로 끝내기" 대신 시그널로 보낼지 정할 때 봐요)
pub fn current_traced() -> bool {
    scheduler::current_hot() & crate::compat::HOT_TRACE != 0
}

// ---- 멈추는 자리 ---------------------------------------------------------------------------

fn me_info(code: i32) -> SigInfo {
    let (pid, uid) = scheduler::with_current(|t| (t.tgid as u32, t.cred.uid));
    // SIGTRAP은 siginfo_bytes가 주소 칸(si_addr)으로 적어요. 커널 이벤트에서는 그 자리가 si_pid, si_uid예요.
    SigInfo { code, pid, uid, addr: pid as u64 | (uid as u64) << 32, ..Default::default() }
}

/// 이벤트로 멈춰요. 시스템 호출 안이면 rax는 리눅스처럼 -ENOSYS로 보여 주고, 끝나면 진짜 결과로 돌려놔요.
fn event_stop(regs: &mut Registers, event: u32, msg: u64, phase: Phase, orig: u64) -> Option<tracing::Resume> {
    let code = SIGTRAP as u32 | event << 8;
    tracing::stop_current(Stop { code, reported: false, info: Some((SIGTRAP, me_info(code as i32))), phase, msg: Some(msg) }, regs, orig)
}

fn syscall_stop(regs: &mut Registers, phase: Phase, orig: u64) -> Option<tracing::Resume> {
    let good = scheduler::with_current(|t| t.x.trace.options & OPT_SYSGOOD != 0);
    let code = SIGTRAP as u32 | if good { SYSGOOD } else { 0 };
    let msg = if phase == Phase::Entry { 1 } else { 2 };
    let r = tracing::stop_current(Stop { code, reported: false, info: Some((SIGTRAP, me_info(code as i32))), phase, msg: Some(msg) }, regs, orig);
    scheduler::exit_if_dying();
    if let Some(r) = r.as_ref().filter(|r| r.sig != 0) {
        // 시스템 호출 자리에서 준 시그널은 새로 보낸 것처럼 처리해요.
        tracing::send_self(r.sig, SigInfo { code: crate::signal::SI_KERNEL, ..Default::default() });
    }
    r
}

/// 이 시스템 호출이 자식을 만들면 어떤 이벤트인가요? (리눅스의 kernel_clone과 같은 규칙)
fn child_event_of(regs: &Registers) -> u32 {
    // clone3의 인자는 사용자 메모리에 있어요: 읽는 동안 다른 스레드가 돌려주지 못하게 잠금을 쥐어요.
    let _bkl = (regs.rax == 435).then(|| crate::smp::bkl_enter_at(crate::smp::SITE_OTHER));
    let (flags, exit_signal) = match regs.rax {
        57 => return 1,
        58 => return EV_VFORK,
        56 => (regs.rdi, regs.rdi & 0xff),
        435 => match (crate::linux::read_u64(regs.rdi), crate::linux::read_u64(regs.rdi.wrapping_add(32))) {
            (Ok(f), Ok(s)) => (f, s),
            _ => return 0,
        },
        _ => return 0,
    };
    const CLONE_VFORK: u64 = 0x4000;
    const CLONE_UNTRACED: u64 = 0x80_0000;
    if flags & CLONE_UNTRACED != 0 {
        0
    } else if flags & CLONE_VFORK != 0 {
        EV_VFORK
    } else if exit_signal != scheduler::SIGCHLD {
        3
    } else {
        1
    }
}

/// 한 걸음씩 가는 중에 시스템 호출에 들어왔으면 TF를 걷어요(fork한 아이나 시그널 프레임에 새지 않게).
/// 나갈 때 syscall_exit이 멈춰 주니 명령을 놓치지 않아요.
fn drop_step_flag(regs: &mut Registers) {
    if scheduler::with_current(|t| core::mem::take(&mut t.x.trace.forced_tf)) {
        regs.rflags &= !TF;
    }
}

/// 시스템 호출에 들어가기 전. Some이면 시스템 호출을 하지 않아요.
pub fn syscall_enter(regs: &mut Registers) -> Option<SysResult> {
    let nr = regs.rax;
    let at = regs as *mut Registers as usize;
    let stop = scheduler::with_current(|t| {
        let tr = &mut t.x.trace;
        tr.entered = true;
        tr.frame = at;
        tr.skip_rax = ENOSYS_RAX;
        tr.exec_pending = false;
        tr.orig_rax = nr;
        tr.mode == Mode::Syscall
    });
    let mut skip = None;
    if stop {
        regs.rax = ENOSYS_RAX;
        let nr = syscall_stop(regs, Phase::Entry, nr).map_or(nr, |r| r.orig_rax);
        if nr as i64 == -1 {
            skip = Some(Ok(regs.rax));
        } else {
            regs.rax = nr;
        }
    }
    drop_step_flag(regs);
    let ev = if skip.is_none() { child_event_of(regs) } else { 0 };
    scheduler::with_current(|t| {
        t.x.trace.child_event = ev;
        t.x.trace.child_told = false;
    });
    skip
}

/// seccomp의 RET_TRACE: 추적자에게 PTRACE_EVENT_SECCOMP로 알리고 멈춰요. 추적자가 없거나 그 이벤트를 안 켰으면
/// false(부른 쪽이 ENOSYS를 줘요). true면 추적자가 번호나 인자를 바꿨을 수 있으니 regs를 다시 봐야 해요.
pub fn seccomp_stop(regs: &mut Registers, data: u16) -> bool {
    if !scheduler::with_current(|t| t.x.trace.tracer != 0 && t.x.trace.options & (1 << EV_SECCOMP) != 0) {
        return false;
    }
    let nr = regs.rax;
    regs.rax = ENOSYS_RAX;
    let r = event_stop(regs, EV_SECCOMP, data as u64, Phase::Seccomp(data as u32), nr);
    scheduler::exit_if_dying();
    let shown = regs.rax;
    regs.rax = r.map_or(nr, |r| r.orig_rax);
    drop_step_flag(regs);
    let ev = child_event_of(regs);
    scheduler::with_current(|t| {
        t.x.trace.child_event = ev;
        t.x.trace.skip_rax = shown;
    });
    true
}

/// seccomp_stop에서 추적자가 번호를 -1로 바꿔 건너뛰기로 했을 때의 결과(추적자가 적은 rax)
pub fn skip_result() -> SysResult {
    Ok(scheduler::with_current(|t| t.x.trace.skip_rax))
}

/// 아이를 막 만들었고, 이제 그 아이가 exec하거나 끝나기를 기다리려고 해요(vfork). 잠들기 전에 불러야 해요: 추적자는 이
/// 이벤트를 보고 멈춰 있는 아이를 움직이거든요. 부르지 않으면 시스템 호출이 끝날 때 알려요.
pub fn child_made(child: u64) {
    if !current_traced() {
        return;
    }
    let go = scheduler::with_current(|t| {
        let tr = &mut t.x.trace;
        if tr.frame == 0 || tr.child_event == 0 || tr.child_told || tr.options & (1 << tr.child_event) == 0 {
            return None;
        }
        tr.child_told = true;
        Some((tr.frame, tr.child_event, tr.orig_rax))
    });
    let Some((at, ev, orig)) = go else { return };
    let regs = unsafe { &mut *(at as *mut Registers) };
    let rax = core::mem::replace(&mut regs.rax, ENOSYS_RAX);
    event_stop(regs, ev, child, Phase::Other, orig);
    scheduler::exit_if_dying();
    regs.rax = rax;
}

/// 시그널 때문에 끊긴 시스템 호출은 리눅스처럼 "다시 할 참"이라는 번호를 보여 줘요(strace의 ERESTARTSYS).
fn restart_code(number: u64) -> Option<i64> {
    match number {
        7 | 35 | 230 => Some(-516),              // poll, nanosleep: ERESTART_RESTARTBLOCK
        23 | 34 | 130 | 270 | 271 => Some(-514), // select, pause, sigsuspend, pselect6, ppoll: ERESTARTNOHAND
        128 | 232 | 281 => None,                 // sigtimedwait, epoll_wait: 진짜 EINTR
        15 | NR_SKIP => None,                    // sigreturn이 되돌린 rax, 추적자가 건너뛴 호출
        _ => Some(-512),                         // ERESTARTSYS
    }
}

/// 시스템 호출이 끝난 뒤(결과는 rax에 있어요)
pub fn syscall_exit(regs: &mut Registers, number: u64) {
    struct Now {
        orig: u64,
        ev: u32,
        told: bool,
        exec: bool,
        options: u32,
        seized: bool,
    }
    let Some(now) = scheduler::with_current(|t| {
        let tr = &mut t.x.trace;
        if tr.tracer == 0 {
            return None;
        }
        let entered = core::mem::take(&mut tr.entered);
        tr.frame = 0;
        let orig = if entered { tr.orig_rax } else { number };
        Some(Now { orig, ev: core::mem::take(&mut tr.child_event), told: core::mem::take(&mut tr.child_told), exec: core::mem::take(&mut tr.exec_pending), options: tr.options, seized: tr.seized })
    }) else {
        return;
    };
    // 1. exec로 새 프로그램이 됐어요.
    if now.exec {
        if !tracing::recheck_tracer() {
            return;
        }
        if now.options & (1 << EV_EXEC) != 0 {
            let result = core::mem::replace(&mut regs.rax, ENOSYS_RAX);
            event_stop(regs, EV_EXEC, scheduler::current_id(), Phase::Other, now.orig);
            scheduler::exit_if_dying();
            if regs.rax == ENOSYS_RAX {
                regs.rax = result;
            }
        } else if !now.seized {
            let (pid, uid) = scheduler::with_current(|t| (t.tgid as u32, t.cred.uid));
            tracing::send_self(SIGTRAP, SigInfo { pid, uid, ..Default::default() });
        }
    }
    // 2. 자식을 만들었어요(rax = 자식 번호).
    if now.ev != 0 && regs.rax as i64 > 0 {
        let child = regs.rax;
        // vfork는 아이가 exec하거나 끝난 뒤에 돌아와요. 여기 왔으면 "끝났다"도 알려요.
        // (exit_if_dying이 돌아오지 않을 수 있어서, 힙에 든 것을 쥔 채로 멈추지 않아요.)
        let done = if now.ev == EV_VFORK { EV_VFORK_DONE } else { now.ev };
        for (ev, go) in [(now.ev, !now.told), (done, done != now.ev)] {
            if !go || now.options & (1 << ev) == 0 {
                continue;
            }
            regs.rax = ENOSYS_RAX;
            event_stop(regs, ev, child, Phase::Other, now.orig);
            scheduler::exit_if_dying();
            if regs.rax == ENOSYS_RAX {
                regs.rax = child;
            }
        }
    }
    // 3. 나올 때 멈춤. 위에서 멈춘 사이에 추적자가 모드를 바꿨을 수 있어서 다시 봐요.
    match scheduler::with_current(|t| (t.x.trace.tracer != 0).then_some(t.x.trace.mode)) {
        Some(Mode::Syscall) => {
            let shown = if regs.rax == EINTR_RAX { restart_code(now.orig) } else { None };
            if let Some(v) = shown {
                regs.rax = v as u64;
            }
            syscall_stop(regs, Phase::Exit, now.orig);
            match shown {
                Some(v) if regs.rax == v as u64 => regs.rax = EINTR_RAX,
                // 추적자가 결과를 정했어요(EINTR로 바꿨더라도): 다시 하지 않아요.
                Some(_) => scheduler::with_current(|t| t.x.trace.no_restart = true),
                None => {}
            }
        }
        // 한 걸음씩 가는 중이면 시스템 호출도 한 걸음이에요.
        Some(Mode::Step) => scheduler::force_signal(SIGTRAP, SigInfo { code: TRAP_BRKPT, addr: regs.rip, ..Default::default() }),
        _ => {}
    }
}

/// 끝나기 직전(PTRACE_O_TRACEEXIT). 레지스터는 아직 볼 수 있어요. code는 우리 방식의 종료 코드(음수면 시그널).
pub fn exit_event(code: i64) {
    if scheduler::current_hot() & crate::compat::HOT_TRACE == 0 {
        return;
    }
    let go = scheduler::with_current(|t| {
        let ok = t.exiting.is_none() && t.x.trace.frame != 0 && t.x.trace.options & (1 << EV_EXIT) != 0 && !t.x.trace.exit_reported;
        t.x.trace.exit_reported |= ok;
        ok.then_some((t.x.trace.orig_rax, t.x.trace.frame))
    });
    // 예외(페이지 폴트 등)로 들어와 끝나는 중이면 레지스터가 없어서(frame이 0) 멈추지 않아요.
    let Some((orig, at)) = go else { return };
    let status = if (-64..=-1).contains(&code) { (-code) as u64 } else { (code as u64 & 0xff) << 8 };
    let regs = unsafe { &mut *(at as *mut Registers) };
    event_stop(regs, EV_EXIT, status, Phase::Other, orig);
}

/// 처리할 시그널 하나를 추적자에게 먼저 보여 줘요(signal.rs의 deliver). 돌려주는 값: 정말로 처리할 시그널(없앴으면 None).
/// interrupted: 끊긴 시스템 호출 번호. 추적자가 orig_rax를 -1로 바꾸면(디버거가 함수를 부를 때) 다시 하지 않아요.
pub fn signal_stop(regs: &mut Registers, sig: u64, info: SigInfo, interrupted: &mut Option<u64>) -> Option<(u64, SigInfo)> {
    let stop = Stop { code: sig as u32, reported: false, info: Some((sig, info)), phase: Phase::Signal, msg: None };
    let Some(r) = tracing::stop_current(stop, regs, interrupted.unwrap_or(!0)) else { return Some((sig, info)) };
    if (r.orig_rax as i64) < 0 {
        *interrupted = None;
    }
    match r.sig {
        0 => None,
        s if s == sig => Some((sig, r.info.map_or(info, |i| i.1))),
        // 다른 시그널로 바꿨어요: 추적자가 kill로 보낸 것처럼 보여요.
        s => {
            let (tracer, uid) = scheduler::with_current(|t| (t.x.trace.tracer as u32, t.cred.uid));
            Some((s, SigInfo { pid: tracer, uid, ..Default::default() }))
        }
    }
}

/// 사용자 모드로 돌아가기 전: 단체 멈춤(SIGSTOP), PTRACE_INTERRUPT, 갓 붙은 자식이면 멈춰요. 멈췄다 왔으면 true.
pub fn trap_if_asked(regs: &mut Registers, interrupted: Option<u64>) -> bool {
    if !current_traced() {
        return false;
    }
    let what = scheduler::with_current(|t| {
        if t.x.trace.tracer == 0 || t.exiting.is_some() {
            return None;
        }
        if core::mem::take(&mut t.x.trace.born) {
            // 자동으로 붙은 새 자식: SIGSTOP을 받은 것으로 시작해요(아래에서 시그널 멈춤이 돼요).
            crate::signal::push_pending(t, scheduler::SIGSTOP, SigInfo::default());
            return None;
        }
        let joined = t.stop_sig != 0;
        let tr = &mut t.x.trace;
        if joined {
            tr.group_stop = core::mem::take(&mut t.stop_sig);
        }
        if !joined && !tr.trap_stop && !tr.trap_notify {
            return None;
        }
        if !tr.seized && tr.group_stop == 0 {
            tr.trap_stop = false;
            tr.trap_notify = false;
            return None;
        }
        Some((tr.seized, tr.group_stop))
    });
    let Some((seized, group)) = what else { return false };
    let sig = if group != 0 { group } else { SIGTRAP };
    let orig = interrupted.unwrap_or(!0);
    if seized {
        let code = sig as u32 | EVENT_STOP << 8;
        tracing::stop_current(Stop { code, reported: false, info: Some((sig, me_info(code as i32))), phase: Phase::Other, msg: Some(0) }, regs, orig);
    } else {
        tracing::stop_current(Stop { code: sig as u32, reported: false, info: None, phase: Phase::Other, msg: None }, regs, orig);
    }
    true
}

/// 처리 함수로 가기 전에: 한 걸음씩 가는 중이면 TF를 걷고 true(처리 함수의 첫 명령 앞에서 멈춰야 해요: step_into).
pub fn before_handler(regs: &mut Registers) -> bool {
    drop_step_flag(regs);
    scheduler::with_current(|t| t.x.trace.tracer != 0 && t.x.trace.mode == Mode::Step)
}

pub fn step_into(regs: &mut Registers) {
    let info = me_info(SIGTRAP as i32);
    tracing::stop_current(Stop { code: SIGTRAP as u32, reported: false, info: Some((SIGTRAP, info)), phase: Phase::Other, msg: None }, regs, !0);
    scheduler::exit_if_dying();
}

/// 갓 만들어진 아이가 처음 사용자 모드로 가기 전(hot != 0일 때만, 인터럽트를 끈 채로).
pub fn child_start(regs: &mut Registers) {
    crate::signal::deliver(regs, None);
}

// ---- 한 걸음씩(#DB) -------------------------------------------------------------------------

/// 1번 예외(#DB)가 사용자 모드에서 났을 때(trap.rs가 불러요). 우리가 켠 TF 때문이면 SIGTRAP(TRAP_TRACE)을 넣고 true.
/// 부른 쪽은 이어서 signal::deliver를 불러요. false면 프로그램이 스스로 일으킨 것이에요.
pub fn on_debug(regs: &mut Registers) -> bool {
    let (forced, stepping) = scheduler::with_current(|t| {
        let tr = &mut t.x.trace;
        (core::mem::take(&mut tr.forced_tf), tr.tracer != 0 && tr.mode == Mode::Step)
    });
    if forced {
        regs.rflags &= !TF;
    }
    if stepping {
        scheduler::force_signal(SIGTRAP, SigInfo { code: TRAP_TRACE, addr: regs.rip, ..Default::default() });
    }
    forced || stepping
}

// ---- ptrace(101) ---------------------------------------------------------------------------

/// 리눅스 user_regs_struct: r15 r14 r13 r12 rbp rbx r11 r10 r9 r8 rax rcx rdx rsi rdi orig_rax rip cs eflags rsp ss
/// fs_base gs_base ds es fs gs
const REGS: usize = 27;
const REGS_BYTES: usize = REGS * 8;
/// 리눅스의 사용자 세그먼트 번호. 우리 번호와 달라도 이렇게 보여 줘요(strace는 cs로 64비트인지 알아봐요).
const LINUX_CS: u64 = 0x33;
const LINUX_SS: u64 = 0x2b;
/// struct user의 크기와 디버그 레지스터 자리(PEEKUSER)
const USER_AREA: u64 = 928;
const DEBUG_REGS: core::ops::Range<u64> = 848..912;
/// 사용자가 바꿔도 되는 플래그: CF PF AF ZF SF DF OF AC, 그리고 TF
const EDITABLE_FLAGS: u64 = 0x1 | 0x4 | 0x10 | 0x40 | 0x80 | TF | 0x400 | 0x800 | 0x4_0000;

fn regs_of(t: &Task) -> Result<&'static mut Registers, SysError> {
    match t.x.trace.regs {
        0 => Err(SysError::Io),
        // 대상은 멈춰서 CPU에서 내려왔고(with_stopped), 이 자리는 그 커널 스택 위에 그대로 있어요.
        at => Ok(unsafe { &mut *(at as *mut Registers) }),
    }
}

fn read_regs(t: &Task) -> Result<[u64; REGS], SysError> {
    let r = regs_of(t)?;
    // 추적자가 켠 TF는 보여 주지 않아요(프로그램이 켠 것처럼 보이면 안 돼요).
    let flags = if t.x.trace.forced_tf { r.rflags & !TF } else { r.rflags };
    let fs = t.user.as_ref().map_or(0, |u| u.fs_base);
    Ok([
        r.r15, r.r14, r.r13, r.r12, r.rbp, r.rbx, r.r11, r.r10, r.r9, r.r8, r.rax, r.rcx, r.rdx, r.rsi, r.rdi,
        t.x.trace.orig_rax, r.rip, LINUX_CS, flags, r.rsp, LINUX_SS, fs, 0, 0, 0, 0, 0,
    ])
}

/// 레지스터를 넣어요. 받아들일 수 없는 값이 하나라도 있으면 아무것도 바꾸지 않고 EIO.
fn write_regs(t: &mut Task, v: &[u64; REGS]) -> Result<(), SysError> {
    let old = read_regs(t)?;
    let r = regs_of(t)?;
    // 커널 주소나 canonical이 아닌 주소로 iretq하면 커널 안에서 예외가 나요. 세그먼트는 바꿀 수 없어요.
    // fs_base는 사용자 주소만(MSR에 넣을 때 예외가 나지 않게), gs_base는 없는 셈 쳐요.
    if v[16] >= USER_END || v[19] > USER_END || v[21] >= USER_END || v[22] != 0 {
        return Err(SysError::Io);
    }
    if v[17] != LINUX_CS || v[20] != LINUX_SS || v[23..27] != old[23..27] {
        return Err(SysError::Io);
    }
    (r.r15, r.r14, r.r13, r.r12, r.rbp, r.rbx) = (v[0], v[1], v[2], v[3], v[4], v[5]);
    (r.r11, r.r10, r.r9, r.r8, r.rax, r.rcx) = (v[6], v[7], v[8], v[9], v[10], v[11]);
    (r.rdx, r.rsi, r.rdi, r.rip, r.rsp) = (v[12], v[13], v[14], v[16], v[19]);
    if v[18] & TF != 0 {
        t.x.trace.forced_tf = false; // 이제 추적자가 "프로그램의 것"으로 정한 TF예요.
    }
    let keep_tf = if t.x.trace.forced_tf { TF } else { 0 };
    r.rflags = (r.rflags & !EDITABLE_FLAGS) | (v[18] & EDITABLE_FLAGS) | keep_tf | 0x202;
    // 시스템 호출 번호는 리눅스처럼 32비트로 봐요(-1이면 건너뛰기).
    t.x.trace.orig_rax = if v[15] as u32 == u32::MAX { !0 } else { v[15] };
    if let Some(u) = t.user.as_mut() {
        u.fs_base = v[21];
    }
    Ok(())
}

fn regs_bytes(v: &[u64; REGS]) -> [u8; REGS_BYTES] {
    let mut b = [0u8; REGS_BYTES];
    for (i, x) in v.iter().enumerate() {
        b[i * 8..i * 8 + 8].copy_from_slice(&x.to_le_bytes());
    }
    b
}

fn regs_from(b: &[u8; REGS_BYTES]) -> [u64; REGS] {
    core::array::from_fn(|i| u64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap()))
}

/// fxrstor가 받아 주는 값인가요? MXCSR의 없는 비트가 켜져 있으면 커널 안에서 예외가 나요.
fn fpu_ok(b: &[u8; 512]) -> bool {
    let mut probe = crate::task::FpuState::initial();
    crate::task::save_fpu(&mut probe);
    let mask = match u32::from_le_bytes(probe.0[28..32].try_into().unwrap()) {
        0 => 0xffbf,
        m => m,
    };
    u32::from_le_bytes(b[24..28].try_into().unwrap()) & !mask == 0
}

/// siginfo 128바이트 -> SigInfo (signal::siginfo_bytes의 반대). (시그널 번호, 설명)
fn parse_siginfo(b: &[u8]) -> (u64, SigInfo) {
    let i = |at: usize| i32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let q = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
    let sig = i(0) as u32 as u64;
    let mut s = SigInfo { errno: i(4), code: i(8), pid: i(16) as u32, uid: i(20) as u32, addr: q(16), ..Default::default() };
    if sig == 31 && s.code == 1 {
        s.status = i(24);
        s.uid = i(28) as u32;
    } else {
        s.status = i(24);
        s.value = q(24);
        // addr은 잘못된 주소를 싣는 시그널에만. 커널 타이머의 시그널은 addr로 알아봐서(ptimer.rs) 흉내 낼 수 없어야 해요.
        if s.code <= 0 || !matches!(sig, 4 | 5 | 7 | 8 | 11) {
            s.addr = 0;
        }
    }
    (sig, s)
}

/// 남의 메모리나 레지스터를 고치는 일: 정책 안에서는 안 돼요(감사 기록에 남아요).
/// (51단계) 서명된 프로그램만 도는 곳에서도 안 돼요(코드를 고쳐 넣는 길이에요).
fn may_modify(tid: u64) -> Result<(), SysError> {
    crate::policy::deny_admin("ptrace-write")?;
    stopped(tid, |_| Ok(()))?; // 멈춰 둔 내 대상일 때만 묻고 적어요(아니면 ESRCH, 고친 적 없는 일을 적지 않아요).
    crate::signed::check_modify(tid, "ptrace")
}

/// 대상의 레지스터 등을 봐도 되나요? (요청마다)
fn stopped<R>(tid: u64, f: impl FnOnce(&mut Task) -> Result<R, SysError>) -> Result<R, SysError> {
    tracing::with_stopped(tid, |t, cred| if owner_ok(cred, t) { f(t) } else { Err(SysError::Perm) })
}

fn put_u64(ptr: u64, v: u64) -> SysResult {
    crate::linux::write_user(ptr, &v.to_le_bytes())?;
    Ok(0)
}

fn sys_ptrace(request: u64, pid: i64, addr: u64, data: u64) -> SysResult {
    const TRACEME: u64 = 0;
    const PEEKTEXT: u64 = 1;
    const PEEKDATA: u64 = 2;
    const PEEKUSER: u64 = 3;
    const POKETEXT: u64 = 4;
    const POKEDATA: u64 = 5;
    const POKEUSER: u64 = 6;
    const CONT: u64 = 7;
    const KILL: u64 = 8;
    const SINGLESTEP: u64 = 9;
    const GETREGS: u64 = 12;
    const SETREGS: u64 = 13;
    const GETFPREGS: u64 = 14;
    const SETFPREGS: u64 = 15;
    const ATTACH: u64 = 16;
    const DETACH: u64 = 17;
    const SYSCALL: u64 = 24;
    const SETOPTIONS: u64 = 0x4200;
    const GETEVENTMSG: u64 = 0x4201;
    const GETSIGINFO: u64 = 0x4202;
    const SETSIGINFO: u64 = 0x4203;
    const GETREGSET: u64 = 0x4204;
    const SETREGSET: u64 = 0x4205;
    const SEIZE: u64 = 0x4206;
    const INTERRUPT: u64 = 0x4207;
    const LISTEN: u64 = 0x4208;
    const GETSIGMASK: u64 = 0x420a;
    const SETSIGMASK: u64 = 0x420b;
    const GET_SYSCALL_INFO: u64 = 0x420e;

    if request == TRACEME {
        return tracing::trace_me().map(|_| 0);
    }
    if pid <= 0 {
        return Err(SysError::NoProcess);
    }
    let tid = pid as u64;
    match request {
        ATTACH => tracing::attach(tid, false, 0).map(|_| 0),
        SEIZE => {
            if addr != 0 || data & !(OPT_ALL as u64) != 0 {
                return Err(SysError::Io);
            }
            check_options(data)?;
            tracing::attach(tid, true, data as u32).map(|_| 0)
        }
        INTERRUPT => tracing::interrupt(tid).map(|_| 0),
        KILL => tracing::kill(tid).map(|_| 0),
        // 떼는 것은 권한을 잃었어도 돼요(멈춘 채로 남겨 두지 않게). 시그널은 보낼 수 있는 사이일 때만 넣어요.
        DETACH => {
            if data > 64 {
                return Err(SysError::Io);
            }
            tracing::with_stopped(tid, |t, cred| {
                let sig = if owner_ok(cred, t) { data } else { 0 };
                tracing::detach(t, sig);
                Ok(0)
            })
        }
        CONT | SYSCALL | SINGLESTEP => {
            if data > 64 {
                return Err(SysError::Io);
            }
            let mode = match request {
                CONT => Mode::Cont,
                SYSCALL => Mode::Syscall,
                _ => Mode::Step,
            };
            stopped(tid, |t| {
                tracing::resume(t, mode, data);
                Ok(0)
            })
        }
        LISTEN => stopped(tid, tracing::listen).map(|_| 0),
        SETOPTIONS => {
            if data & !(OPT_ALL as u64) != 0 {
                return Err(SysError::Invalid);
            }
            check_options(data)?;
            stopped(tid, |t| {
                t.x.trace.options = data as u32;
                Ok(0)
            })
        }
        GETEVENTMSG => put_u64(data, stopped(tid, |t| Ok(t.x.trace.event_msg))?),
        GETSIGINFO => {
            let (sig, info) = stopped(tid, |t| t.x.trace.stop.as_ref().and_then(|s| s.info).ok_or(SysError::Invalid))?;
            crate::linux::write_user(data, &crate::signal::siginfo_bytes(sig, &info))?;
            Ok(0)
        }
        SETSIGINFO => {
            may_modify(tid)?;
            let b = crate::syscall::user_bytes(data, 128)?;
            let new = parse_siginfo(b);
            stopped(tid, |t| {
                let info = t.x.trace.stop.as_mut().and_then(|s| s.info.as_mut()).ok_or(SysError::Invalid)?;
                *info = new;
                Ok(0)
            })
        }
        GETSIGMASK => {
            if addr != 8 {
                return Err(SysError::Invalid);
            }
            put_u64(data, stopped(tid, |t| Ok(t.saved_mask.unwrap_or(t.sigmask)))?)
        }
        SETSIGMASK => {
            if addr != 8 {
                return Err(SysError::Invalid);
            }
            may_modify(tid)?;
            let mask = crate::linux::read_u64(data)? & !scheduler::UNBLOCKABLE_BITS;
            stopped(tid, |t| {
                match t.saved_mask.as_mut() {
                    Some(m) => *m = mask,
                    None => t.sigmask = mask,
                }
                Ok(0)
            })?;
            scheduler::attention();
            Ok(0)
        }
        GETREGS => {
            let v = stopped(tid, |t| read_regs(t))?;
            crate::linux::write_user(data, &regs_bytes(&v))?;
            Ok(0)
        }
        SETREGS => {
            may_modify(tid)?;
            let mut b = [0u8; REGS_BYTES];
            b.copy_from_slice(crate::syscall::user_bytes(data, REGS_BYTES as u64)?);
            stopped(tid, |t| write_regs(t, &regs_from(&b))).map(|_| 0)
        }
        GETFPREGS => {
            let b = stopped(tid, |t| Ok(t.fpu.0))?;
            crate::linux::write_user(data, &b)?;
            Ok(0)
        }
        SETFPREGS => {
            let mut b = [0u8; 512];
            b.copy_from_slice(crate::syscall::user_bytes(data, 512)?);
            may_modify(tid)?;
            set_fpu(tid, &b)
        }
        GETREGSET | SETREGSET => regset(tid, addr, data, request == SETREGSET),
        PEEKUSER => {
            if addr % 8 != 0 || addr >= USER_AREA {
                return Err(SysError::Io);
            }
            let v = stopped(tid, |t| Ok(read_regs(t)?.get(addr as usize / 8).copied().unwrap_or(0)))?;
            put_u64(data, v)
        }
        POKEUSER => {
            if addr % 8 != 0 || addr >= USER_AREA {
                return Err(SysError::Io);
            }
            may_modify(tid)?;
            let i = addr as usize / 8;
            stopped(tid, |t| {
                if i >= REGS {
                    // 하드웨어 중단점은 없어요. 0으로 지우는 것만 받아요.
                    return if DEBUG_REGS.contains(&addr) && data == 0 { Ok(0) } else { Err(SysError::Io) };
                }
                let mut v = read_regs(t)?;
                v[i] = data;
                write_regs(t, &v).map(|_| 0)
            })
        }
        PEEKTEXT | PEEKDATA => {
            let mm = tracing::stopped_mm(tid)?;
            let mut b = [0u8; 8];
            read_all(&mm, addr, &mut b, true).map_err(|_| SysError::Io)?;
            drop(mm);
            crate::linux::write_user(data, &b)?;
            Ok(0)
        }
        POKETEXT | POKEDATA => {
            may_modify(tid)?;
            let mm = tracing::stopped_mm(tid)?;
            write_all(&mm, addr, &data.to_le_bytes(), true).map_err(|e| if e == SysError::NoMemory { e } else { SysError::Io })?;
            Ok(0)
        }
        GET_SYSCALL_INFO => syscall_info(tid, addr, data),
        _ => {
            // 모르는 요청도 대상이 내 것이고 멈춰 있을 때만 EIO, 아니면 ESRCH(리눅스와 같아요).
            stopped(tid, |_| Ok(()))?;
            Err(SysError::Io)
        }
    }
}

fn check_options(data: u64) -> Result<(), SysError> {
    // seccomp를 잠깐 끄는 옵션은 누구에게도 주지 않아요.
    if data & OPT_SUSPEND_SECCOMP as u64 != 0 { Err(SysError::Perm) } else { Ok(()) }
}

/// 부르기 전에 may_modify로 물어봐요.
fn set_fpu(tid: u64, b: &[u8; 512]) -> SysResult {
    if !fpu_ok(b) {
        return Err(SysError::Invalid);
    }
    stopped(tid, |t| {
        t.fpu.0 = *b;
        Ok(0)
    })
}

/// PTRACE_GETREGSET/SETREGSET: data는 iovec {자리, 길이}. 실제로 옮긴 길이를 iovec에 돌려 적어요.
fn regset(tid: u64, which: u64, iov: u64, set: bool) -> SysResult {
    const NT_PRSTATUS: u64 = 1;
    const NT_PRFPREG: u64 = 2;
    let (base, len) = (crate::linux::read_u64(iov)?, crate::linux::read_u64(iov.wrapping_add(8))?);
    let full = match which {
        NT_PRSTATUS => REGS_BYTES,
        NT_PRFPREG => 512,
        _ => {
            stopped(tid, |_| Ok(()))?;
            return Err(SysError::Invalid);
        }
    };
    let n = len.min(full as u64) as usize;
    if n % 8 != 0 {
        return Err(SysError::Invalid);
    }
    if set {
        may_modify(tid)?;
        let src = alloc::vec::Vec::from(crate::syscall::user_bytes(base, n as u64)?);
        if which == NT_PRSTATUS {
            stopped(tid, |t| {
                let mut b = regs_bytes(&read_regs(t)?);
                b[..n].copy_from_slice(&src);
                write_regs(t, &regs_from(&b))
            })?;
        } else {
            let mut b = stopped(tid, |t| Ok(t.fpu.0))?;
            b[..n].copy_from_slice(&src);
            set_fpu(tid, &b)?;
        }
    } else if which == NT_PRSTATUS {
        let v = stopped(tid, |t| read_regs(t))?;
        crate::linux::write_user(base, &regs_bytes(&v)[..n])?;
    } else {
        let b = stopped(tid, |t| Ok(t.fpu.0))?;
        crate::linux::write_user(base, &b[..n])?;
    }
    put_u64(iov.wrapping_add(8), n as u64)
}

/// PTRACE_GET_SYSCALL_INFO: strace가 시스템 호출의 번호·인자·결과를 한 번에 받아 가요.
fn syscall_info(tid: u64, size: u64, out: u64) -> SysResult {
    const AUDIT_ARCH_X86_64: u32 = 0xc000_003e;
    let (b, n) = stopped(tid, |t| {
        let phase = t.x.trace.stop.as_ref().map_or(Phase::Other, |s| s.phase);
        let good = t.x.trace.options & OPT_SYSGOOD != 0;
        let v = read_regs(t)?;
        let mut b = [0u8; 88];
        b[4..8].copy_from_slice(&AUDIT_ARCH_X86_64.to_le_bytes());
        b[8..16].copy_from_slice(&v[16].to_le_bytes());
        b[16..24].copy_from_slice(&v[19].to_le_bytes());
        let args = [v[15], v[14], v[13], v[12], v[7], v[9], v[8]]; // 번호, rdi, rsi, rdx, r10, r8, r9
        let (op, n) = match phase {
            Phase::Entry if good => (1u8, 80),
            Phase::Exit if good => (2, 33),
            Phase::Seccomp(_) => (3, 84),
            _ => (0, 24),
        };
        b[0] = op;
        if op == 1 || op == 3 {
            for (i, a) in args.iter().enumerate() {
                b[24 + i * 8..32 + i * 8].copy_from_slice(&a.to_le_bytes());
            }
        }
        if let Phase::Seccomp(d) = phase {
            b[80..84].copy_from_slice(&d.to_le_bytes());
        }
        if op == 2 {
            b[24..32].copy_from_slice(&v[10].to_le_bytes());
            b[32] = (-4095..0).contains(&(v[10] as i64)) as u8;
        }
        Ok((b, n))
    })?;
    crate::linux::write_user(out, &b[..n.min(size as usize)])?;
    Ok(n as u64)
}

// ---- 남의 메모리 ----------------------------------------------------------------------------

/// 한 페이지 안을 읽어요. force면(PTRACE_PEEK) PROT_NONE 페이지도 돼요. 아직 안 붙인 페이지는 0으로 읽혀요(붙이지 않아요).
/// 페이지 표가 바뀌지 않게 큰 커널 잠금을 쥐고 불러요(ptrace와 process_vm은 언제나 쥐고 들어와요).
fn read_page(mm: &tracing::MmRef, addr: u64, out: &mut [u8], force: bool) -> Result<(), SysError> {
    if addr < USER_START || addr >= USER_END {
        return Err(SysError::Fault);
    }
    let page = addr & !(PAGE_SIZE - 1);
    match memory::user_entry(mm.l4, page) {
        Some((frame, flags)) if flags & USER != 0 || force => {
            let src = memory::phys_to_virt(frame + (addr - page)) as *const u8;
            unsafe { core::ptr::copy_nonoverlapping(src, out.as_mut_ptr(), out.len()) };
            Ok(())
        }
        Some(_) => Err(SysError::Fault),
        None => {
            let ok = mm.with_mm(|m| m.regions.iter().any(|r| r.start <= addr && addr < r.end && !r.kind.is_shared() && (r.flags != 0 || force)));
            if !ok {
                return Err(SysError::Fault);
            }
            out.fill(0);
            Ok(())
        }
    }
}

/// 한 페이지 안에 써요. force면(PTRACE_POKE) 읽기 전용 페이지에도 쓰되, 나눠 쓰던 프레임이면 먼저 이 프로세스만의
/// 복사본으로 바꿔요. MAP_SHARED 페이지는 쓰기 가능하게 붙인 것만(그때는 함께 쓰는 모두에게 보여요).
fn write_page(mm: &tracing::MmRef, addr: u64, data: &[u8], force: bool) -> Result<(), SysError> {
    if addr < USER_START || addr >= USER_END {
        return Err(SysError::Fault);
    }
    let page = addr & !(PAGE_SIZE - 1);
    if memory::user_entry(mm.l4, page).is_none() {
        let flags = mm.with_mm(|m| m.regions.iter().find(|r| r.start <= addr && addr < r.end && !r.kind.is_shared()).map_or(0, |r| r.flags));
        if flags == 0 || (flags & WRITABLE == 0 && !force) {
            return Err(SysError::Fault);
        }
        let frame = memory::alloc_zeroed_frame().ok_or(SysError::NoMemory)?;
        if memory::map(mm.l4, page, frame, flags).is_err() {
            memory::free_frame(frame);
            return Err(SysError::NoMemory);
        }
        mm.with_mm(|m| m.pages += 1);
    }
    let (_, flags) = memory::user_entry(mm.l4, page).ok_or(SysError::Fault)?;
    if flags & memory::SHARED_MAP != 0 {
        if flags & WRITABLE == 0 || (flags & USER == 0 && !force) {
            return Err(SysError::Fault);
        }
    } else if flags & memory::COPY_ON_WRITE != 0 {
        memory::break_cow(mm.l4, page).ok_or(SysError::NoMemory)?;
    } else if flags & WRITABLE == 0 {
        if !force {
            return Err(SysError::Fault);
        }
        memory::own_private(mm.l4, page).ok_or(SysError::NoMemory)?;
    } else if flags & USER == 0 && !force {
        return Err(SysError::Fault);
    }
    let (frame, _) = memory::user_entry(mm.l4, page).ok_or(SysError::Fault)?;
    let dst = memory::phys_to_virt(frame + (addr - page)) as *mut u8;
    unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len()) };
    Ok(())
}

fn in_page(addr: u64) -> usize {
    (PAGE_SIZE - addr % PAGE_SIZE) as usize
}

fn read_all(mm: &tracing::MmRef, addr: u64, out: &mut [u8], force: bool) -> Result<(), SysError> {
    let mut done = 0;
    while done < out.len() {
        let at = addr.checked_add(done as u64).ok_or(SysError::Fault)?;
        let n = in_page(at).min(out.len() - done);
        read_page(mm, at, &mut out[done..done + n], force)?;
        done += n;
    }
    Ok(())
}

fn write_all(mm: &tracing::MmRef, addr: u64, data: &[u8], force: bool) -> Result<(), SysError> {
    let mut done = 0;
    while done < data.len() {
        let at = addr.checked_add(done as u64).ok_or(SysError::Fault)?;
        let n = in_page(at).min(data.len() - done);
        write_page(mm, at, &data[done..done + n], force)?;
        done += n;
    }
    Ok(())
}

// ---- /proc/<pid>/mem, /proc/<pid>/auxv ------------------------------------------------------

/// (46단계) mem을 열어요: ptrace로 붙을 수 있는 사이여야 하고, 지금의 주소 공간 번호에 묶여요.
/// 남의 것을 쓰려고 여는 일은 process_vm_writev처럼 정책이 막고 커널 기록에 남아요.
pub fn mem_open(tid: u64, writable: bool) -> Result<u32, SysError> {
    let r = tracing::space_of(tid);
    if !writable || matches!(r, Ok((_, true))) {
        return r.map(|v| v.0);
    }
    let r = r.and_then(|v| crate::policy::deny_admin("proc-mem-write").map(|_| v.0));
    let mut fields = alloc::string::String::new();
    crate::audit::field(&mut fields, "op", "mem-open-write");
    let _ = core::fmt::Write::write_fmt(&mut fields, format_args!(",\"target\":{}", tid));
    crate::audit::finish(crate::audit::Pending { ev: "ptrace", fields, post: crate::audit::Post::Nothing }, &r.map(|_| 0));
    r
}

pub fn auxv(tid: u64) -> Result<alloc::sync::Arc<[u8]>, SysError> {
    tracing::auxv(tid)
}

/// /proc/<pid>/maps: (시작, 끝, 권한 비트, 이름표). 들여다봐도 되는 프로세스만(주소가 드러나면 ASLR이 소용없어요).
/// 구역 표(regions)에는 스택, 힙, mmap만 있고 exec가 올린 프로그램 조각은 없어서, 구역 밖에 붙은 페이지를
/// 페이지 표에서 찾아 함께 보여요.
pub fn maps(tid: u64) -> Result<alloc::vec::Vec<(u64, u64, u64, Option<crate::vm::Kind>)>, SysError> {
    let Some((mm, ..)) = tracing::space(tracing::space_of(tid)?.0)? else { return Ok(alloc::vec::Vec::new()) };
    let mut out: alloc::vec::Vec<_> = mm.with_mm(|m| m.regions.iter().map(|r| (r.start, r.end, r.flags, Some(r.kind))).collect());
    out.sort_unstable_by_key(|r| r.0);
    let known = out.len();
    let (mut i, mut page) = (0, USER_START);
    let mut run: Option<(u64, u64, u64)> = None;
    while page < USER_END {
        while i < known && out[i].1 <= page {
            i += 1;
        }
        let hole = memory::skip_hole(mm.l4, page);
        let next = if i < known && out[i].0 <= page { out[i].1 } else { hole };
        if next > page {
            page = next;
            continue;
        }
        if let Some((_, bits)) = memory::user_entry(mm.l4, page) {
            // 나눠 쓰는 중(COW)이면 지금은 읽기 전용으로 붙어 있어도 쓸 수 있는 곳이에요.
            let writable = if bits & memory::COPY_ON_WRITE != 0 { WRITABLE } else { bits & WRITABLE };
            let flags = bits & (USER | memory::NO_EXECUTE) | writable;
            match &mut run {
                Some(r) if r.1 == page && r.2 == flags => r.1 = page + PAGE_SIZE,
                _ => {
                    out.extend(run.take().map(|r| (r.0, r.1, r.2, None)));
                    run = Some((page, page + PAGE_SIZE, flags));
                }
            }
        }
        page += PAGE_SIZE;
    }
    out.extend(run.map(|r| (r.0, r.1, r.2, None)));
    out.sort_unstable_by_key(|r| r.0);
    Ok(out)
}

/// 파일 위치 = 주소. 읽을 수 있는 데까지만 읽고, 한 바이트도 못 읽으면 EIO. 주소 공간이 사라졌으면 0(파일 끝).
/// 페이지 권한을 넘어서는 일(PROT_NONE 읽기, 읽기 전용에 쓰기)은 내가 지켜보고 있는 대상에게만 돼요
/// (리눅스의 CONFIG_PROC_MEM_FORCE_PTRACE와 같아요). 자기 코드를 이 길로 고쳐 W^X를 넘지 못해요.
pub fn mem_read(space: u32, addr: u64, out: &mut [u8]) -> Result<usize, SysError> {
    let Some((mm, _, _, force)) = tracing::space(space)? else { return Ok(0) };
    let mut done = 0;
    while done < out.len() {
        let at = addr.saturating_add(done as u64);
        let n = in_page(at).min(out.len() - done);
        if read_page(&mm, at, &mut out[done..done + n], force).is_err() {
            break;
        }
        done += n;
    }
    if done == 0 && !out.is_empty() { Err(SysError::Io) } else { Ok(done) }
}

pub fn mem_write(space: u32, addr: u64, data: &[u8]) -> Result<usize, SysError> {
    let Some((mm, own, others, force)) = tracing::space(space)? else { return Ok(0) };
    if !own {
        crate::policy::deny_admin("proc-mem-write")?;
        for tid in others {
            crate::signed::check_modify(tid, "/proc/pid/mem")?; // (51단계) ptrace의 쓰기와 같은 길이에요
        }
    }
    let mut done = 0;
    while done < data.len() {
        let at = addr.saturating_add(done as u64);
        let n = in_page(at).min(data.len() - done);
        match write_page(&mm, at, &data[done..done + n], force) {
            Ok(()) => done += n,
            Err(SysError::NoMemory) if done == 0 => return Err(SysError::NoMemory),
            Err(_) => break,
        }
    }
    if done == 0 && !data.is_empty() { Err(SysError::Io) } else { Ok(done) }
}

/// iovec 목록을 커널로 가져와요. 길이의 합이 ssize_t를 넘으면 EINVAL.
fn iovecs(ptr: u64, count: u64) -> Result<alloc::vec::Vec<(u64, u64)>, SysError> {
    if count > 1024 {
        return Err(SysError::Invalid);
    }
    let raw = crate::syscall::user_bytes(ptr, count * 16)?;
    let q = |b: &[u8]| u64::from_le_bytes(b.try_into().unwrap());
    let list: alloc::vec::Vec<(u64, u64)> = raw.chunks_exact(16).map(|c| (q(&c[..8]), q(&c[8..]))).collect();
    let mut total = 0u64;
    for (_, len) in &list {
        total = total.checked_add(*len).filter(|t| *t <= i64::MAX as u64).ok_or(SysError::Invalid)?;
    }
    Ok(list)
}

/// iovec 목록을 앞에서부터 조금씩 지나가요.
struct Cursor {
    list: alloc::vec::Vec<(u64, u64)>,
    i: usize,
    off: u64,
}

impl Cursor {
    fn new(list: alloc::vec::Vec<(u64, u64)>) -> Cursor {
        Cursor { list, i: 0, off: 0 }
    }

    /// 지금 자리와 그 조각에 남은 길이(다 지났으면 None)
    fn at(&mut self) -> Option<(u64, u64)> {
        while let Some((base, len)) = self.list.get(self.i) {
            if self.off < *len {
                return Some((base.wrapping_add(self.off), len - self.off));
            }
            self.i += 1;
            self.off = 0;
        }
        None
    }
}

/// 한 번에 옮기는 최대 길이. 그보다 길면 옮긴 만큼만 돌려줘요(리눅스도 덜 옮길 수 있다고 약속해요).
const VM_MAX: u64 = 16 << 20;
/// 커널 버퍼 하나로 옮기는 길이
const VM_CHUNK: u64 = 16 << 10;

/// process_vm_readv / process_vm_writev: 멈추지 않은 프로세스의 메모리도 한 번에 옮겨요.
/// 권한은 ptrace로 붙을 때와 같고, 그 프로세스 스스로 읽고 쓸 수 있는 페이지만 돼요.
///
/// 조금씩(VM_CHUNK) 커널 버퍼를 거쳐 옮기고, 조각마다 권한을 다시 봐요. 내 메모리를 건드리는 동안에는(페이지가 모자라면
/// 내가 끝날 수도 있어요) 상대의 주소 공간을 들고 있지 않아요.
fn sys_process_vm(pid: i64, lvec: u64, lcount: u64, rvec: u64, rcount: u64, flags: u64, write: bool) -> SysResult {
    if flags != 0 {
        return Err(SysError::Invalid);
    }
    let sum = |v: &[(u64, u64)]| v.iter().map(|x| x.1).sum::<u64>();
    let (lv, rv) = (iovecs(lvec, lcount)?, iovecs(rvec, rcount)?);
    let total = sum(&lv).min(sum(&rv)).min(VM_MAX);
    let (mut local, mut remote) = (Cursor::new(lv), Cursor::new(rv));
    if pid <= 0 {
        return Err(SysError::NoProcess);
    }
    let own = tracing::access_mm(pid as u64)?.1;
    if write && !own {
        crate::policy::deny_admin("process_vm_writev")?;
        crate::signed::check_modify(pid as u64, "process_vm_writev")?;
    }
    let mut buf = alloc::vec![0u8; VM_CHUNK.min(total) as usize];
    let mut done = 0u64;
    while done < total {
        let want = (total - done).min(VM_CHUNK) as usize;
        // 1. 버퍼 채우기, 2. 버퍼 비우기. 도중에 막히면 거기까지만 옮긴 것으로 쳐요.
        let (got, e1) = if write { fill_local(&mut local, &mut buf[..want]) } else { with_remote(pid, |mm| copy_remote(mm, &mut remote, &mut buf[..want], false)) };
        let (put, e2) = if write { with_remote(pid, |mm| copy_remote(mm, &mut remote, &mut buf[..got], true)) } else { drain_local(&mut local, &buf[..got]) };
        done += put as u64;
        if let Some(e) = e2.or(e1) {
            return if done > 0 { Ok(done) } else { Err(e) };
        }
        // 큰 옮기기 도중에도 다른 태스크가 돌고, 끝내라는 시그널을 볼 수 있게 1 MiB마다 쉬어요.
        if done % (1 << 20) == 0 && done < total {
            if scheduler::signal_pending() {
                break;
            }
            scheduler::reschedule();
        }
    }
    Ok(done)
}

/// (옮긴 길이, 막힌 까닭)
type Moved = (usize, Option<SysError>);

fn with_remote(pid: i64, f: impl FnOnce(&tracing::MmRef) -> Moved) -> Moved {
    match tracing::access_mm(pid as u64) {
        Ok((mm, _)) => f(&mm),
        Err(e) => (0, Some(e)),
    }
}

/// 상대의 메모리와 버퍼 사이를 옮겨요(write면 버퍼 -> 상대).
fn copy_remote(mm: &tracing::MmRef, at: &mut Cursor, buf: &mut [u8], write: bool) -> Moved {
    let mut done = 0;
    while done < buf.len() {
        let Some((addr, left)) = at.at() else { break };
        let n = (left.min(in_page(addr) as u64) as usize).min(buf.len() - done);
        let part = &mut buf[done..done + n];
        let step = if write { write_page(mm, addr, part, false) } else { read_page(mm, addr, part, false) };
        if let Err(e) = step {
            return (done, Some(e));
        }
        at.off += n as u64;
        done += n;
    }
    (done, None)
}

fn fill_local(at: &mut Cursor, buf: &mut [u8]) -> Moved {
    let mut done = 0;
    while done < buf.len() {
        let Some((addr, left)) = at.at() else { break };
        let n = (left.min(in_page(addr) as u64) as usize).min(buf.len() - done);
        match crate::syscall::user_bytes(addr, n as u64) {
            Ok(src) => buf[done..done + n].copy_from_slice(src),
            Err(e) => return (done, Some(e)),
        }
        at.off += n as u64;
        done += n;
    }
    (done, None)
}

fn drain_local(at: &mut Cursor, buf: &[u8]) -> Moved {
    let mut done = 0;
    while done < buf.len() {
        let Some((addr, left)) = at.at() else { break };
        let n = (left.min(in_page(addr) as u64) as usize).min(buf.len() - done);
        if let Err(e) = crate::linux::write_user(addr, &buf[done..done + n]) {
            return (done, Some(e));
        }
        at.off += n as u64;
        done += n;
    }
    (done, None)
}
