//! (12단계) 시그널 처리 함수 부르기.
//!
//! 11단계까지 시그널은 "끝내기"와 "무시" 두 가지뿐이었어요. 이제 리눅스처럼 프로그램이 정해 둔
//! 함수(시그널 처리 함수)를 불러 줘요. 순서는 이래요.
//!
//!   1. 누가 시그널을 보내면(kill, Ctrl+C, 자식이 끝남, alarm ...) 받는 쪽 태스크의 `pending`에
//!      비트를 켜요(scheduler.rs의 post). 자고 있었으면 깨워요. 깨어난 시스템 호출은 EINTR로 돌아가요.
//!   2. 그 태스크가 커널에서 사용자 모드로 돌아가기 직전(시스템 호출 끝, 타이머/키보드 인터럽트 끝)에
//!      `deliver`가 불려요. 처리할 시그널이 있으면 사용자 스택에 "시그널 프레임"을 쌓아요.
//!      프레임에는 지금 레지스터 전부, 부동소수점 상태, 막아 둔 시그널 목록이 들어가요(리눅스의 rt_sigframe과 같은 모양).
//!   3. 돌아갈 곳(rip)을 처리 함수로 바꾸고 rdi=시그널 번호, rsi=siginfo, rdx=ucontext를 넣어요.
//!      처리 함수가 `ret` 하면 프레임 맨 위에 넣어 둔 restorer(C 라이브러리의 작은 함수)로 가요.
//!   4. restorer가 rt_sigreturn(15번)을 부르면 `sigreturn`이 프레임에서 레지스터를 모두 되돌려요.
//!      프로그램은 시그널이 오기 전 하던 일을 그대로 이어서 해요.
//!
//! 프레임 모양 (낮은 주소부터, 리눅스 x86_64와 같아요. musl이 이 모양을 그대로 읽어요)
//!   +0    pretcode: restorer 주소 (처리 함수의 "돌아갈 주소")
//!   +8    ucontext: uc_flags, uc_link, uc_stack(24바이트), uc_mcontext(sigcontext 256바이트), uc_sigmask
//!   +312  siginfo (128바이트)
//!   ...   (16바이트 경계에 맞춘) fxsave 512바이트: 부동소수점/SSE 레지스터

use crate::scheduler::{self, Disposition, UNBLOCKABLE_BITS};
use crate::syscall::{self, Registers, SysError};
use crate::task::{AltStack, FpuState, SigAction, SigInfo};
use crate::memory;

#[allow(dead_code)]
pub const SA_SIGINFO: u64 = 4;
pub const SA_RESTORER: u64 = 0x0400_0000;
pub const SA_ONSTACK: u64 = 0x0800_0000;
pub const SA_RESTART: u64 = 0x1000_0000;
pub const SA_NODEFER: u64 = 0x4000_0000;
pub const SA_RESETHAND: u64 = 0x8000_0000;

pub const SS_ONSTACK: u32 = 1;
pub const SS_DISABLE: u32 = 2;
pub const MINSIGSTKSZ: u64 = 2048;

/// 시그널 처리 함수가 쓰지 않는다고 약속된 스택 아래 128바이트(red zone)는 건너뛰어요.
const RED_ZONE: u64 = 128;
const UCONTEXT_SIZE: u64 = 304;
const SIGINFO_SIZE: u64 = 128;
const FRAME_SIZE: u64 = 8 + UCONTEXT_SIZE + SIGINFO_SIZE;
const FPSTATE_SIZE: u64 = 512;
/// ucontext 안에서 sigcontext(레지스터들)가 시작하는 곳과 uc_sigmask 자리
const MCONTEXT: usize = 40;
const SIGMASK: usize = 296;

/// 사용자 프로그램이 바꿀 수 있는 rflags 비트: CF PF AF ZF SF TF DF OF AC
/// (48단계) TF도: 스스로 한 명령씩 도는 프로그램(SIGTRAP 처리 함수)이 돌아온 뒤에도 이어져요.
const USER_FLAGS: u64 = 0x1 | 0x4 | 0x10 | 0x40 | 0x80 | 0x100 | 0x400 | 0x800 | 0x4_0000;

/// 이 시스템 호출이 시그널 때문에 EINTR로 끊겼을 때, 처리 함수가 SA_RESTART면 다시 해도 되나요?
/// 리눅스처럼 "시간을 재며 기다리는 것"과 "시그널을 기다리는 것"은 다시 하지 않고 EINTR을 줘요.
fn restartable(number: u64) -> bool {
    !matches!(
        number,
        7 | 23 | 34 | 35 | 130 | 128 | 230 | 232 | 270 | 271 | 281 // poll select pause nanosleep sigsuspend sigtimedwait clock_nanosleep epoll_wait pselect6 ppoll epoll_pwait
    )
}

/// 지금 태스크가 rsp에서 sigaltstack 위에 있나요?
fn on_altstack(alt: &AltStack, rsp: u64) -> bool {
    !alt.disabled && rsp > alt.sp && rsp - alt.sp <= alt.size
}

/// sigaltstack에 보여 줄 ss_flags
pub fn altstack_flags(alt: &AltStack, rsp: u64) -> u32 {
    if alt.disabled {
        SS_DISABLE
    } else if on_altstack(alt, rsp) {
        SS_ONSTACK
    } else {
        0
    }
}

enum Next {
    Terminate(u64),
    Stop(u64),
    Handle { sig: u64, act: SigAction, info: SigInfo, alt: AltStack, old_mask: u64 },
    /// (48단계) 추적자에게 먼저 보여 줘야 해요(ptrace).
    Trace(u64, SigInfo),
}

/// 사용자 모드로 돌아가기 직전에 불러요(인터럽트는 꺼져 있어요). 처리할 시그널이 있으면
/// 끝내거나(기본 동작), 처리 함수로 가도록 regs를 바꿔요.
/// interrupted: 방금 끝난 시스템 호출이 EINTR로 끊겼다면 그 번호(SA_RESTART로 다시 할지 정해요).
pub fn deliver(regs: &mut Registers, interrupted: Option<u64>) {
    // (46단계) 멈췄다 다시 움직일 때마다 처음부터 다시 봐요. 자기를 다시 부르지 않고 돌아서, 멈춤 시그널이 몇 번을
    // 되풀이해 와도 커널 스택을 더 쓰지 않아요.
    let (mut interrupted, mut stopped) = (interrupted, false);
    while let Again::Yes(left) = deliver_inner(regs, interrupted, stopped) {
        interrupted = left;
        stopped = true;
    }
}

enum Again {
    No,
    /// 멈췄다가 다시 움직였어요. 남은 시그널을 처음부터 다시 봐요(안의 값은 아직 끊긴 채인 시스템 호출).
    Yes(Option<u64>),
}

/// stopped: 이번에 멈췄다가 다시 움직였는지. 그러면 처리 함수 없이 끊긴 시스템 호출은 (sleep, poll도) 다시 해요.
fn deliver_inner(regs: &mut Registers, interrupted: Option<u64>, mut stopped: bool) -> Again {
    if regs.cs & 3 != 3 {
        return Again::No;
    }
    // (15단계) 대부분은 할 일이 없어요. 락 한 번으로 확인하고, 할 일이 있을 때만 큰 커널 잠금을 잡아요.
    if scheduler::current_quiet() && !stopped {
        return Again::No;
    }
    let gen = scheduler::attention_snapshot();
    let busy = scheduler::with_current(|t| {
        t.state == crate::task::State::Finished
            || t.exiting.is_some()
            || t.saved_mask.is_some()
            || t.stop_sig != 0
            || t.x.trace.wants_trap()
            || t.pending & !(t.sigmask & !UNBLOCKABLE_BITS) != 0
    });
    if !busy && !stopped {
        scheduler::mark_quiet(gen);
        return Again::No;
    }
    let _bkl = crate::smp::bkl_enter_at(crate::smp::SITE_SIGNAL);
    // (13단계) 프로세스 전체가 끝나는 중이면(다른 스레드가 exit_group을 불렀거나 끝내는 시그널) 여기서 끝나요.
    scheduler::exit_if_dying();
    // (19단계) 프로세스를 멈추라는 표시(SIGSTOP, Ctrl+Z)가 있으면 SIGCONT가 올 때까지 여기서 잠들어요.
    // 깨어나면 끊겼던 시스템 호출은 아래에서 조용히 다시 해요(처리 함수가 없으면).
    let mut interrupted = interrupted;
    let traced = scheduler::current_hot() & crate::compat::HOT_TRACE != 0;
    if traced {
        let at = regs as *mut Registers as usize;
        let no_restart = scheduler::with_current(|t| {
            t.x.trace.frame = at; // (48단계) exit_event가 볼 레지스터
            core::mem::take(&mut t.x.trace.no_restart)
        });
        if no_restart {
            interrupted = None;
        }
    }
    // (48단계) 추적자가 정말로 처리하라고 돌려준 시그널
    let mut injected: Option<(u64, SigInfo)> = None;
    let mut reset_sig = 0u64;
    let next = loop {
    // (48단계) 지켜보는 태스크는 추적자에게 보이는 방법으로 멈춰요(단체 멈춤, PTRACE_INTERRUPT).
    while crate::ptrace::trap_if_asked(regs, interrupted) || scheduler::stop_if_asked() {
        stopped = true;
        scheduler::exit_if_dying();
    }
    let next = scheduler::with_current(|t| {
        if !t.is_user() {
            return None;
        }
        loop {
            let ready = t.pending & !(t.sigmask & !UNBLOCKABLE_BITS);
            if ready == 0 && injected.is_none() {
                // sigsuspend/ppoll이 잠깐 바꾼 마스크를 되돌려요.
                if let Some(mask) = t.saved_mask.take() {
                    t.sigmask = mask;
                    crate::scheduler::attention();
                }
                return None;
            }
            let (sig, info) = match injected.take() {
                Some((sig, info)) => {
                    if scheduler::sig_bit(sig) & t.sigmask & !UNBLOCKABLE_BITS != 0 {
                        push_pending(t, sig, info); // 추적자가 바꾼 시그널이 막혀 있어요: 풀릴 때까지 기다려요.
                        continue;
                    }
                    (sig, info)
                }
                None => {
                    let sig = crate::trap::first_ready(t, ready);
                    let info = pop_pending(t, sig);
                    if t.x.trace.tracer != 0 && sig != scheduler::SIGKILL {
                        return Some(Next::Trace(sig, info));
                    }
                    (sig, info)
                }
            };
            let bit = scheduler::sig_bit(sig);
            match scheduler::disposition(t, sig) {
                Disposition::Ignore => continue,
                Disposition::Terminate => return Some(Next::Terminate(sig)),
                Disposition::Stop => return Some(Next::Stop(sig)),
                Disposition::Handler => {
                    let act = t.sigactions[sig as usize];
                    let old_mask = t.saved_mask.take().unwrap_or(t.sigmask);
                    let mut mask = t.sigmask | act.mask;
                    if act.flags & SA_NODEFER == 0 {
                        mask |= bit;
                    }
                    t.sigmask = mask & !UNBLOCKABLE_BITS;
                    crate::scheduler::attention();
                    if act.flags & SA_RESETHAND != 0 {
                        reset_sig = sig;
                    }
                    return Some(Next::Handle { sig, act, info, alt: t.altstack, old_mask });
                }
            }
        }
    });
        match next {
            Some(Next::Trace(sig, info)) => {
                injected = crate::ptrace::signal_stop(regs, sig, info, &mut interrupted);
                stopped = true;
                scheduler::exit_if_dying();
            }
            other => break other,
        }
    };
    if traced {
        // 멈춘 사이에 추적자가 rax를 바꿨으면 끊긴 호출을 다시 하지 않아요.
        interrupted = interrupted.filter(|_| regs.rax == (-(SysError::Interrupted as i64)) as u64);
        if !matches!(next, Some(Next::Terminate(_))) {
            scheduler::with_current(|t| t.x.trace.frame = 0);
        }
    }
    if reset_sig != 0 {
        // SA_RESETHAND: 한 번 처리하면 기본 동작으로. (13단계) 처리 방법은 프로세스의 스레드 모두가 같이 써요.
        scheduler::with_group(|t| {
            t.sigactions[reset_sig as usize] = SigAction::default();
            if reset_sig == scheduler::SIGINT {
                t.ignore_sigint = false;
            }
        });
    }
    match next {
        Some(Next::Trace(..)) => {}
        None => {
            // 처리 함수 없이 끊긴 시스템 호출(막아 둔 시그널이 풀리며 사라진 경우 등)은 조용히 다시 해요.
            if let Some(number) = interrupted {
                // 멈췄다 움직인 경우엔 sleep, poll 같은 것도 다시 해요(sigsuspend, pause, sigtimedwait은 빼고).
                if restartable(number) || (stopped && !matches!(number, 34 | 130 | 128)) {
                    regs.rax = number;
                    regs.rip -= 2;
                }
            }
        }
        Some(Next::Stop(sig)) => {
            // (19단계) 막아 두었다가 푼 멈춤 시그널: 프로세스를 멈추고, 다시 움직이면 나머지를 처리해요.
            scheduler::stop_self(sig);
            return Again::Yes(interrupted);
        }
        Some(Next::Terminate(sig)) => {
            crate::serial_println!("[signal] #{} 시그널 {}번 기본 동작으로 끝남", scheduler::current_id(), sig);
            scheduler::exit_current(-(sig as i64));
        }
        Some(Next::Handle { sig, act, info, alt, old_mask }) => {
            if let Some(number) = interrupted {
                // syscall(0f 05)과 int 0x80(cd 80)은 둘 다 2바이트라서 rip을 2 되돌리면 다시 불러요.
                if act.flags & SA_RESTART != 0 && restartable(number) {
                    regs.rax = number;
                    regs.rip -= 2;
                }
            }
            let stepping = traced && crate::ptrace::before_handler(regs);
            if setup_frame(regs, sig, &act, &info, &alt, old_mask).is_err() {
                // 스택에 프레임을 쌓을 수 없어요(스택이 망가졌거나 restorer가 없음). 리눅스처럼 SIGSEGV로 끝내요.
                let name = scheduler::with_current(|t| t.name.clone());
                crate::console::kernel_message(format_args!(
                    "process #{} {} killed: could not deliver signal {}", scheduler::current_id(), name, sig
                ));
                scheduler::exit_current(scheduler::EXIT_FAULT);
            }
            if stepping {
                crate::ptrace::step_into(regs);
            }
        }
    }
    Again::No
}

// ---- (48단계) siginfo와 실시간 시그널 줄 ---------------------------------------------------

/// 실시간 시그널(32~64번)은 같은 번호가 여러 번 와도 하나하나 줄을 서요(POSIX). 프로세스마다 이만큼까지.
pub const RT_QUEUE_MAX: usize = 1024;

/// 시그널 하나를 기다리는 시그널로 넣어요. 보통 시그널은 이미 와 있으면 버리고(리눅스처럼 먼저 온 설명이 남아요),
/// 실시간 시그널은 뒤에 줄을 세워요. POSIX 타이머의 시그널은 번호가 뭐든 타이머마다 하나씩 줄을 서요
/// (타이머 하나에 많아야 하나라서 줄 길이를 보지 않아요).
pub fn push_pending(t: &mut crate::task::Task, sig: u64, info: SigInfo) {
    let bit = scheduler::sig_bit(sig);
    if t.pending & bit != 0 {
        let timer = crate::ptimer::is_timer(&info);
        if timer || (sig >= 32 && t.x.rtq.len() < RT_QUEUE_MAX) {
            t.x.rtq.push_back((sig as u8, info));
        }
        return;
    }
    t.pending |= bit;
    t.siginfo[sig as usize] = info;
}

/// 기다리던 시그널 하나를 꺼내요. 같은 번호가 줄에 더 있으면 비트는 켜진 채로 다음 것이 앞으로 와요.
pub fn pop_pending(t: &mut crate::task::Task, sig: u64) -> SigInfo {
    let mut info = pop_raw(t, sig);
    if crate::ptimer::is_timer(&info) {
        crate::ptimer::delivered(t, &mut info);
    }
    info
}

fn pop_raw(t: &mut crate::task::Task, sig: u64) -> SigInfo {
    let info = t.siginfo[sig as usize];
    if let Some(i) = t.x.rtq.iter().position(|e| e.0 as u64 == sig) {
        t.siginfo[sig as usize] = t.x.rtq.remove(i).unwrap().1;
        return info;
    }
    t.pending &= !scheduler::sig_bit(sig);
    info
}

/// bits의 시그널들을 버려요(SIGCONT가 멈추는 시그널을 지울 때 등). 타이머의 것이면 그 타이머에게 알려 줘요.
pub fn drop_pending(t: &mut crate::task::Task, bits: u64) {
    while t.pending & bits != 0 {
        pop_pending(t, (t.pending & bits).trailing_zeros() as u64 + 1);
    }
}

/// 이 태스크에 서 있는 POSIX 타이머 시그널을 빼내요. gen이 0이면 모두, 아니면 그 타이머의 것만.
pub fn take_timers(t: &mut crate::task::Task, gen: u64) -> alloc::vec::Vec<(u64, SigInfo)> {
    let hit = |i: &SigInfo| crate::ptimer::is_timer(i) && (gen == 0 || i.addr == gen);
    let mut out = alloc::vec::Vec::new();
    t.x.rtq.retain(|e| {
        let h = hit(&e.1);
        if h {
            out.push((e.0 as u64, e.1));
        }
        !h
    });
    let mut bits = t.pending;
    while bits != 0 {
        let sig = bits.trailing_zeros() as u64 + 1;
        bits &= bits - 1;
        if hit(&t.siginfo[sig as usize]) {
            out.push((sig, pop_raw(t, sig)));
        }
    }
    out
}

/// 타이머 gen의 시그널이 이 태스크에 서 있나요?
pub fn has_timer(t: &crate::task::Task, gen: u64) -> bool {
    let hit = |i: &SigInfo| crate::ptimer::is_timer(i) && i.addr == gen;
    t.x.rtq.iter().any(|e| hit(&e.1)) || (1..=64).any(|s| t.pending & scheduler::sig_bit(s) != 0 && hit(&t.siginfo[s as usize]))
}

pub const SI_QUEUE: i32 = -1;
pub const SI_TIMER: i32 = -2;
pub const SI_KERNEL: i32 = 0x80;

/// 리눅스 siginfo_t(128바이트). 어느 칸을 채우는지는 시그널과 si_code에 따라 달라요.
pub fn siginfo_bytes(sig: u64, info: &SigInfo) -> [u8; 128] {
    let mut b = [0u8; 128];
    b[0..4].copy_from_slice(&(sig as i32).to_le_bytes());
    b[4..8].copy_from_slice(&info.errno.to_le_bytes());
    b[8..12].copy_from_slice(&info.code.to_le_bytes());
    let fault = matches!(sig, 4 | 5 | 7 | 8 | 11) && info.code > 0 && info.code != SI_KERNEL;
    if fault {
        b[16..24].copy_from_slice(&info.addr.to_le_bytes());
    } else if sig == 31 && info.code == 1 {
        // SYS_SECCOMP: si_call_addr, si_syscall, si_arch
        b[16..24].copy_from_slice(&info.addr.to_le_bytes());
        b[24..28].copy_from_slice(&info.status.to_le_bytes());
        b[28..32].copy_from_slice(&info.uid.to_le_bytes());
    } else {
        // kill: si_pid, si_uid / SI_TIMER: si_timerid, si_overrun
        b[16..20].copy_from_slice(&info.pid.to_le_bytes());
        b[20..24].copy_from_slice(&info.uid.to_le_bytes());
        if sig == scheduler::SIGCHLD && info.code > 0 {
            b[24..28].copy_from_slice(&info.status.to_le_bytes());
        } else {
            b[24..32].copy_from_slice(&info.value.to_le_bytes());
        }
    }
    b
}

fn put(buf: &mut [u8], at: usize, value: u64) {
    buf[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

fn get(buf: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(buf[at..at + 8].try_into().unwrap())
}

/// 사용자 스택에 시그널 프레임을 쌓고 regs를 처리 함수로 돌려요.
fn setup_frame(regs: &mut Registers, sig: u64, act: &SigAction, info: &SigInfo, alt: &AltStack, old_mask: u64) -> Result<(), SysError> {
    if act.flags & SA_RESTORER == 0 || act.restorer == 0 || act.handler >= memory::USER_END {
        return Err(SysError::Fault); // (48단계) 처리 함수가 사용자 주소가 아니어도요(그리로 iretq하면 커널 안에서 예외가 나요).
    }
    let mut sp = if act.flags & SA_ONSTACK != 0 && !alt.disabled && !on_altstack(alt, regs.rsp) {
        alt.sp.wrapping_add(alt.size)
    } else {
        regs.rsp.wrapping_sub(RED_ZONE)
    };
    sp = sp.wrapping_sub(FPSTATE_SIZE) & !63;
    let fp = sp;
    sp = (sp.wrapping_sub(FRAME_SIZE) & !15).wrapping_sub(8);
    // 처리 함수에 들어갈 때 rsp % 16 == 8 (방금 call로 들어온 것과 같아요). 프레임 전체를 한 번에 검사해요.
    let total = fp.wrapping_sub(sp) + FPSTATE_SIZE;
    let dst = syscall::user_bytes_mut(sp, total)?;

    let mut frame = [0u8; FRAME_SIZE as usize];
    put(&mut frame, 0, act.restorer);
    let uc = 8usize;
    // uc_flags, uc_link = 0. uc_stack:
    put(&mut frame, uc + 16, alt.sp);
    frame[uc + 24..uc + 28].copy_from_slice(&altstack_flags(alt, regs.rsp).to_le_bytes());
    put(&mut frame, uc + 32, alt.size);
    // sigcontext: r8..r15, rdi, rsi, rbp, rbx, rdx, rax, rcx, rsp, rip, eflags, cs/gs/fs/ss, err, trapno, oldmask, cr2, fpstate
    let mc = uc + MCONTEXT;
    let fault = scheduler::with_current(|t| t.x.fault); // (48단계)
    let gregs = [
        regs.r8, regs.r9, regs.r10, regs.r11, regs.r12, regs.r13, regs.r14, regs.r15,
        regs.rdi, regs.rsi, regs.rbp, regs.rbx, regs.rdx, regs.rax, regs.rcx, regs.rsp, regs.rip, regs.rflags,
        (regs.cs & 0xffff) | ((regs.ss & 0xffff) << 48),
        fault.err, fault.trapno, old_mask, fault.cr2, fp,
    ];
    for (i, v) in gregs.iter().enumerate() {
        put(&mut frame, mc + i * 8, *v);
    }
    put(&mut frame, uc + SIGMASK, old_mask);
    // siginfo
    let si = 8 + UCONTEXT_SIZE as usize;
    frame[si..si + 128].copy_from_slice(&siginfo_bytes(sig, info));
    dst[..FRAME_SIZE as usize].copy_from_slice(&frame);

    // 부동소수점/SSE 레지스터: 지금 CPU에 이 태스크의 값이 들어 있어요. 저장하고, 처리 함수는 깨끗한 상태로 시작해요.
    let mut area = FpuState::initial();
    crate::task::save_fpu(&mut area);
    let off = (fp - sp) as usize;
    dst[off..off + 512].copy_from_slice(&area.0);
    crate::task::reset_fpu();

    regs.rdi = sig;
    regs.rsi = sp + si as u64;
    regs.rdx = sp + uc as u64;
    regs.rax = 0;
    regs.rsp = sp;
    regs.rip = act.handler;
    regs.rflags &= !(0x400 | 0x100 | 0x4_0000); // DF, TF, AC 끄기
    Ok(())
}

/// rt_sigreturn: 처리 함수가 끝났어요. 프레임에 저장해 둔 레지스터와 마스크를 되돌려요.
/// 돌려주는 값이 rax 자리에 들어가니, 저장해 둔 rax를 돌려줘요.
pub fn sigreturn(regs: &mut Registers) -> Result<u64, SysError> {
    // 처리 함수의 ret이 pretcode를 꺼냈으니 지금 rsp가 곧 ucontext예요.
    let uc = regs.rsp;
    let b = match syscall::user_bytes(uc, UCONTEXT_SIZE) {
        Ok(b) => b,
        Err(_) => bad_frame(),
    };
    let mut frame = [0u8; UCONTEXT_SIZE as usize];
    frame.copy_from_slice(b);
    let g = |i: usize| get(&frame, MCONTEXT + i * 8);
    let rip = g(16);
    let rsp = g(15);
    // 이상한 주소로 iretq하면 커널 안에서 예외가 나요. 사용자 영역인지 꼭 확인해요.
    if !(memory::USER_START..memory::USER_END).contains(&rip) || rsp > memory::USER_END {
        bad_frame();
    }
    let fpstate = g(23);
    if fpstate != 0 {
        let src = match syscall::user_bytes(fpstate, FPSTATE_SIZE) {
            Ok(b) => b,
            Err(_) => bad_frame(),
        };
        let mut area = FpuState::initial();
        area.0.copy_from_slice(src);
        // MXCSR의 쓰면 안 되는 비트가 켜져 있으면 fxrstor가 커널 안에서 예외를 내요. 걸러 내요.
        let mut probe = FpuState::initial();
        crate::task::save_fpu(&mut probe);
        let mut mask = u32::from_le_bytes(probe.0[28..32].try_into().unwrap());
        if mask == 0 {
            mask = 0xffbf;
        }
        let mxcsr = u32::from_le_bytes(area.0[24..28].try_into().unwrap()) & mask;
        area.0[24..28].copy_from_slice(&mxcsr.to_le_bytes());
        crate::task::load_fpu(&area);
    } else {
        crate::task::reset_fpu();
    }
    regs.r8 = g(0); regs.r9 = g(1); regs.r10 = g(2); regs.r11 = g(3);
    regs.r12 = g(4); regs.r13 = g(5); regs.r14 = g(6); regs.r15 = g(7);
    regs.rdi = g(8); regs.rsi = g(9); regs.rbp = g(10); regs.rbx = g(11);
    regs.rdx = g(12); regs.rcx = g(14);
    regs.rsp = rsp;
    regs.rip = rip;
    regs.rflags = (regs.rflags & !USER_FLAGS) | (g(17) & USER_FLAGS) | 0x202;
    let mask = get(&frame, SIGMASK) & !UNBLOCKABLE_BITS;
    scheduler::with_current(|t| t.sigmask = mask);
    crate::scheduler::attention();
    Ok(g(13))
}

fn bad_frame() -> ! {
    let name = scheduler::with_current(|t| t.name.clone());
    crate::console::kernel_message(format_args!("process #{} {} killed: bad signal frame", scheduler::current_id(), name));
    scheduler::exit_current(scheduler::EXIT_FAULT);
}
