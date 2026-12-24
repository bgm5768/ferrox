//! (48단계) ptrace의 스케줄러 쪽. scheduler.rs의 자식 모듈이라 태스크 목록과 스케줄러 락을 바로 써요.
//!
//! 멈추고 움직이는 순서(다른 CPU에 있어도 깨우기를 잃지 않게 모두 스케줄러 락 안에서 정해요)
//!   1. 추적 대상이 스스로 멈춰요(stop_current): 멈춘 까닭과 레지스터 자리를 적고 State::Traced로 잠들면서,
//!      같은 락 안에서 추적자를 깨우고 SIGCHLD를 보내요.
//!   2. 추적자는 wait4로 까닭을 받고, 레지스터·메모리를 보거나 고친 뒤(with_stopped) 다시 움직여요(resume).
//!      with_stopped는 대상이 정말 CPU에서 내려왔을 때만(on_cpu가 꺼짐) 일을 시켜요. 레지스터와 fpu는 그때 다 저장돼 있어요.
//!   3. Traced인 태스크를 깨우는 것은 추적자의 부탁, 추적자가 끝남, SIGKILL(kill_group) 셋뿐이에요.
//!
//! 끝난 것 알리기: 지켜보던 스레드가 끝나면 `trace_exits`에 적어 추적자가 wait4로 가져가게 해요. 프로세스가 끝났는데
//! 추적자가 진짜 부모가 아니면, 진짜 부모에게는 추적자가 가져간 다음(또는 추적자가 끝난 다음) 알려요(리눅스와 같아요).

use super::*;
use crate::ptrace::{Mode, Phase, Stop, EVENT_STOP, OPT_EXITKILL, TF};
use crate::syscall::Registers;
use crate::task::SigInfo;
use crate::vfs::Cred;

/// 지켜보던 스레드가 끝난 기록
pub struct TraceExit {
    tid: u64,
    tracer: u64,
    /// None: 첫 스레드가 먼저 끝났고 프로세스에 다른 스레드가 남아 있어요(다 끝나야 알려요).
    code: Option<i64>,
    /// 추적자가 가져간 다음 진짜 부모에게 알릴 것
    real: Option<Died>,
}

/// 다시 움직일 때 추적자가 준 것
pub struct Resume {
    pub sig: u64,
    pub info: Option<(u64, SigInfo)>,
    pub orig_rax: u64,
}

/// 추적자가 안 가져간 끝난 기록은 이만큼까지
const KEEP_TRACE_EXITS: usize = 1024;

const CLD_EXITED: i32 = 1;
const CLD_KILLED: i32 = 2;
const CLD_TRAPPED: i32 = 4;

/// 추적자(프로세스 번호)를 깨우고 SIGCHLD를 보내요.
fn notify_tracer(s: &mut Scheduler, tracer: u64, tid: u64, uid: u32, code: i32, status: i32) {
    for t in s.tasks.iter_mut().filter(|t| t.tgid == tracer) {
        if t.state == State::WaitingForChild || t.state == (State::WaitingForExit { pid: tid }) {
            wake(t);
        }
    }
    let send = s
        .tasks
        .iter()
        .find(|t| t.tgid == tracer && t.state != State::Finished)
        .is_some_and(|p| p.is_user() && (code != CLD_TRAPPED || p.sigactions[SIGCHLD as usize].flags & SA_NOCLDSTOP == 0));
    if send {
        post_process(s, tracer, SIGCHLD, SigInfo { code, pid: tid as u32, uid, status, ..Default::default() });
    }
}

/// 지금 태스크가 멈춰서 추적자를 기다려요. 추적자가 없거나 끝나는 중이면 멈추지 않고 None.
/// 돌아온 뒤에는 SIGKILL로 깨어났을 수도 있으니 부른 쪽이 exit_if_dying을 불러요.
pub fn stop_current(stop: Stop, regs: &mut Registers, orig_rax: u64) -> Option<Resume> {
    let at = regs as *mut Registers as usize;
    without_interrupts(|| {
        {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            let t = me_mut(s);
            if t.x.trace.tracer == 0 || t.exiting.is_some() || t.state == State::Finished {
                return None;
            }
            let (id, uid, code) = (t.id, t.cred.uid, stop.code);
            let tr = &mut t.x.trace;
            tr.trap_stop = false;
            if code >> 8 == EVENT_STOP {
                tr.trap_notify = false;
            }
            if let Some(msg) = stop.msg {
                tr.event_msg = msg;
            }
            tr.regs = at;
            tr.orig_rax = orig_rax;
            tr.inject = 0;
            tr.listening = false;
            tr.stop = Some(stop);
            let tracer = tr.tracer;
            sleep_current(t, State::Traced);
            notify_tracer(s, tracer, id, uid, CLD_TRAPPED, (code & 0x7f) as i32);
        }
        schedule();
        let mut guard = SCHED.lock();
        let tr = &mut me_mut(guard.as_mut().unwrap()).x.trace;
        let stop = tr.stop.take();
        tr.listening = false;
        tr.regs = 0;
        if tr.tracer == 0 && core::mem::take(&mut tr.forced_tf) {
            // 한 걸음씩 가던 중에 추적자가 사라졌어요.
            unsafe { (*(at as *mut Registers)).rflags &= !TF };
        }
        Some(Resume { sig: core::mem::take(&mut tr.inject), info: stop.and_then(|s| s.info), orig_rax: tr.orig_rax })
    })
}

/// 내가 지켜보는 대상인가요? (요청은 붙은 스레드만 할 수 있어요. TRACEME로 이어졌으면 부모의 아무 스레드나)
fn mine(t: &Task, my_tgid: u64, my_id: u64) -> bool {
    let tr = &t.x.trace;
    t.state != State::Finished && tr.tracer != 0 && tr.tracer == my_tgid && (tr.tracer_thread == 0 || tr.tracer_thread == my_id)
}

/// 멈춰 있는 내 추적 대상에게 f를 해요(스케줄러 락 안이라 사용자 메모리를 건드리면 안 돼요).
/// 대상이 아니거나 멈춰 있지 않으면 ESRCH. f는 (대상, 내 자격)을 받아요.
pub fn with_stopped<R>(tid: u64, f: impl FnOnce(&mut Task, &Cred) -> Result<R, SysError>) -> Result<R, SysError> {
    without_interrupts(|| loop {
        {
            let mut guard = SCHED.lock();
            let s = guard.as_mut().unwrap();
            let me = me_mut(s);
            let (my_tgid, my_id, cred) = (me.tgid, me.id, me.cred.clone());
            let t = s.tasks.iter_mut().find(|t| t.id == tid && mine(t, my_tgid, my_id)).ok_or(SysError::NoProcess)?;
            if t.state != State::Traced || t.x.trace.stop.is_none() || t.x.trace.listening {
                return Err(SysError::NoProcess);
            }
            if !t.on_cpu.load(Ordering::Acquire) {
                return f(t, &cred);
            }
        }
        // 막 멈춘 참이라 아직 그 CPU 위에 있어요. 큰 커널 잠금을 잠깐 내놓으며(schedule) 비키기를 기다려요.
        schedule();
        core::hint::spin_loop();
    })
}

/// 멈춘 대상을 다시 움직여요(with_stopped 안에서).
pub fn resume(t: &mut Task, mode: Mode, sig: u64) {
    let tr = &mut t.x.trace;
    if tr.regs != 0 {
        let r = unsafe { &mut *(tr.regs as *mut Registers) };
        if mode == Mode::Step {
            if r.rflags & TF == 0 {
                r.rflags |= TF;
                tr.forced_tf = true;
            }
        } else if tr.forced_tf {
            r.rflags &= !TF;
            tr.forced_tf = false;
        }
    }
    tr.mode = mode;
    tr.inject = sig;
    wake(t);
}

/// 지켜보기를 그만둬요(상태만). 멈춰 있으면 부른 쪽이 resume해요.
fn unlink(t: &mut Task) {
    let tr = &mut t.x.trace;
    tr.tracer = 0;
    tr.tracer_thread = 0;
    tr.options = 0;
    tr.seized = false;
    tr.trap_stop = false;
    tr.trap_notify = false;
    tr.born = false;
    tr.mode = Mode::Cont;
    // 프로세스 전체가 멈춰 있던 중이면(SIGSTOP, Ctrl+Z) 이제 보통 방법으로 멈춰요. SIGCONT가 움직여요.
    if tr.group_stop != 0 {
        t.stop_sig = core::mem::take(&mut tr.group_stop);
    }
    t.x.refresh_hot();
    attention();
}

/// PTRACE_DETACH (with_stopped 안에서)
pub fn detach(t: &mut Task, sig: u64) {
    unlink(t);
    resume(t, Mode::Cont, sig);
}

/// PTRACE_ATTACH, PTRACE_SEIZE
pub fn attach(tid: u64, seize: bool, options: u32) -> Result<(), SysError> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let me = me_mut(s);
    let (my_tgid, my_id, cred) = (me.tgid, me.id, me.cred.clone());
    let t = s.tasks.iter_mut().find(|t| t.id == tid && t.state != State::Finished).ok_or(SysError::NoProcess)?;
    if t.tgid == my_tgid || t.exiting.is_some() || !crate::ptrace::may_access(&cred, t) || t.x.trace.tracer != 0 {
        return Err(SysError::Perm);
    }
    t.x.trace.link(my_tgid, my_id, seize, options);
    t.x.refresh_hot();
    if t.state == State::Stopped {
        // 이미 멈춰 있던 프로세스: 깨워서 추적자에게 보이는 멈춤으로 바꿔요.
        t.x.trace.trap_stop = true;
        wake(t);
    }
    attention();
    if !seize {
        post(s, tid, SIGSTOP, SigInfo { code: crate::signal::SI_KERNEL, ..Default::default() });
    }
    nudge(tid);
    Ok(())
}

/// PTRACE_TRACEME: 내 부모가 나를 지켜보게 해요.
pub fn trace_me() -> Result<(), SysError> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let parent = me_mut(s).parent;
    let cred = s.tasks.iter().find(|t| t.tgid == parent && t.is_user() && t.state != State::Finished).map(|t| t.cred.clone()).ok_or(SysError::Perm)?;
    let me = me_mut(s);
    // 부모가 나를 들여다봐도 되는 사이여야 해요(setuid로 권한을 얻은 자식이 부모에게 자기를 맡기지 못하게).
    if parent == me.tgid || me.x.trace.tracer != 0 || !crate::ptrace::may_access(&cred, me) {
        return Err(SysError::Perm);
    }
    me.x.trace.link(parent, 0, false, 0);
    me.x.refresh_hot();
    Ok(())
}

/// PTRACE_INTERRUPT: 멈춰 있지 않아도 돼요. SEIZE로 붙은 것만.
pub fn interrupt(tid: u64) -> Result<(), SysError> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let me = me_mut(s);
    let (my_tgid, my_id, cred) = (me.tgid, me.id, me.cred.clone());
    let t = s.tasks.iter_mut().find(|t| t.id == tid && mine(t, my_tgid, my_id)).ok_or(SysError::NoProcess)?;
    if !crate::ptrace::owner_ok(&cred, t) {
        return Err(SysError::Perm);
    }
    if !t.x.trace.seized {
        return Err(SysError::Io);
    }
    t.x.trace.trap_stop = true;
    if interruptible(t.state) || (t.state == State::Traced && t.x.trace.listening) {
        wake(t);
    }
    attention();
    nudge(tid);
    Ok(())
}

/// PTRACE_LISTEN: 멈춘 채로 두고 SIGCONT나 INTERRUPT를 기다려요(with_stopped 안에서).
pub fn listen(t: &mut Task) -> Result<(), SysError> {
    let tr = &mut t.x.trace;
    if !tr.seized || !tr.stop.as_ref().is_some_and(|s| s.code >> 8 == EVENT_STOP) {
        return Err(SysError::Io);
    }
    tr.listening = true;
    if tr.trap_notify {
        wake(t); // 멈춘 사이에 SIGCONT가 이미 왔어요.
    }
    Ok(())
}

/// PTRACE_KILL
pub fn kill(tid: u64) -> Result<(), SysError> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let me = me_mut(s);
    let (my_tgid, my_id, cred) = (me.tgid, me.id, me.cred.clone());
    let t = s.tasks.iter().find(|t| t.id == tid && mine(t, my_tgid, my_id)).ok_or(SysError::NoProcess)?;
    if !crate::ptrace::owner_ok(&cred, t) {
        return Err(SysError::Perm);
    }
    let tgid = t.tgid;
    kill_group(s, tgid, -(SIGKILL as i64));
    Ok(())
}

/// SIGCONT가 왔어요(continue_process): 지켜보는 스레드의 표시를 정리해요. 멈춰 있던 것이면 true.
pub(super) fn on_cont(t: &mut Task) -> bool {
    let tr = &mut t.x.trace;
    if tr.tracer == 0 {
        return false;
    }
    let was = core::mem::take(&mut tr.group_stop) != 0;
    if tr.seized {
        tr.trap_notify = true;
        attention();
        if t.state == State::Traced && tr.listening {
            wake(t);
        }
    }
    was
}

/// 태스크 id가 막 끝났어요(finish가 state를 Finished로 바꾼 직후). 추적자에게 남길 기록을 쓰고, 이 태스크가 지켜보던
/// 것들을 놓아줘요.
pub(super) fn on_exit(s: &mut Scheduler, id: u64, code: i64) {
    let Some(t) = s.tasks.iter_mut().find(|t| t.id == id) else { return };
    let (tgid, uid) = (t.tgid, t.cred.uid);
    let tracer = t.x.trace.tracer;
    t.x.trace = crate::ptrace::State::new();
    if tracer != 0 {
        if id == tgid {
            // 첫 스레드: 프로세스의 마지막 스레드가 끝날 때(hold_exit) 알려요.
            s.trace_exits.push(TraceExit { tid: id, tracer, code: None, real: None });
        } else {
            s.trace_exits.push(TraceExit { tid: id, tracer, code: Some(code), real: None });
            notify_exit(s, tracer, id, uid, code);
        }
    }
    // 가져가지 않는 추적자가 기록을 끝없이 쌓지 못하게: 오래된 것부터 버려요(보통 좀비의 KEEP_EXIT_CODES와 같아요).
    if s.trace_exits.len() > KEEP_TRACE_EXITS {
        if let Some(i) = s.trace_exits.iter().position(|e| e.code.is_some()) {
            if let Some(d) = s.trace_exits.remove(i).real {
                report_exit(s, d);
            }
        }
    }
    // 이 스레드(또는 끝난 프로세스)가 지켜보던 것들
    let over = live_members(s, tgid) == 0;
    let mut kill = Vec::new();
    for t in s.tasks.iter_mut() {
        let tr = &t.x.trace;
        if tr.tracer != tgid || t.state == State::Finished || !(over || tr.tracer_thread == id) {
            continue;
        }
        if tr.options & OPT_EXITKILL != 0 && !kill.contains(&t.tgid) {
            kill.push(t.tgid);
        }
        // 시그널 앞에서 멈췄는데 추적자가 아직 못 봤으면 그 시그널은 그대로 전해요.
        let sig = match tr.stop.as_ref() {
            Some(st) if !st.reported && st.phase == Phase::Signal => st.code as u64,
            _ => 0,
        };
        let stopped = t.state == State::Traced;
        unlink(t);
        if stopped {
            release(t, sig);
        }
    }
    for g in kill {
        kill_group(s, g, -(SIGKILL as i64));
    }
    if over && s.trace_exits.iter().any(|e| e.tracer == tgid) {
        let (gone, keep): (Vec<TraceExit>, Vec<TraceExit>) = core::mem::take(&mut s.trace_exits).into_iter().partition(|e| e.tracer == tgid);
        s.trace_exits = keep;
        for e in gone {
            if let Some(d) = e.real {
                report_exit(s, d);
            }
        }
    }
}

/// 추적자가 사라져서 멈춰 있던 대상을 그냥 움직여요. 아직 CPU에서 내려오는 중일 수도 있어서(레지스터를 만지면 안 돼요)
/// TF는 대상이 깨어나서 스스로 지워요(stop_current).
fn release(t: &mut Task, sig: u64) {
    t.x.trace.inject = sig;
    wake(t);
}

fn notify_exit(s: &mut Scheduler, tracer: u64, tid: u64, uid: u32, code: i64) {
    let killed = (-64..=-1).contains(&code);
    let (c, st) = if killed { (CLD_KILLED, (-code) as i32) } else { (CLD_EXITED, (code & 0xff) as i32) };
    notify_tracer(s, tracer, tid, uid, c, st);
}

/// (46단계) 추적자가 아직 안 가져가서 부모에게 알리기를 미룬 프로세스들
pub(super) fn held_exits(s: &Scheduler) -> impl Iterator<Item = &Died> {
    s.trace_exits.iter().filter_map(|e| e.real.as_ref())
}

/// 프로세스가 끝났어요(finish): 지켜보던 추적자가 진짜 부모가 아니면 추적자에게 먼저 알리고, 진짜 부모에게 알리는 일은
/// 추적자가 가져갈 때까지 미뤄요(None). 추적자가 곧 부모면 그대로 돌려줘요(부모에게 한 번만 알리면 돼요).
/// 부모가 hostctl이면 둘 다에게 바로 알려요.
pub(super) fn hold_exit(s: &mut Scheduler, dead: Died, heir: u64) -> Option<Died> {
    let (tgid, code, uid) = (dead.pid, dead.code, dead.uid);
    // 이 프로세스를 부모로 적어 둔 미뤄 둔 기록은 좀비처럼 heir(맡을 프로세스, 없으면 커널)에게 넘어가요.
    for e in s.trace_exits.iter_mut() {
        if let Some(d) = e.real.as_mut().filter(|d| d.parent == tgid) {
            d.parent = heir;
        }
    }
    let Some(i) = s.trace_exits.iter().position(|e| e.tid == tgid && e.code.is_none()) else { return Some(dead) };
    if s.trace_exits[i].tracer == dead.parent {
        s.trace_exits.remove(i);
        return Some(dead);
    }
    // (53단계) 부모가 커널 태스크(호스트 명령을 돌보는 hostctl)면 미루지 않아요. 추적자가 끝을 가져가지 않고 버티면
    // 호스트는 명령이 끝난 것도, 시간이 다 된 것도 영영 모르게 되니까요.
    let host = s.tasks.iter().any(|t| t.id == dead.parent && t.id != KERNEL && !t.is_user());
    let e = &mut s.trace_exits[i];
    e.code = Some(code);
    let tracer = e.tracer;
    let now = if host {
        Some(dead)
    } else {
        e.real = Some(dead);
        None
    };
    notify_exit(s, tracer, tgid, uid, code);
    now
}

fn wanted(pid: i64, pgid: Option<u64>, t: &Task) -> bool {
    if pid > 0 { t.id == pid as u64 } else { pgid.is_none_or(|g| t.pgid == g) }
}

/// wait4·waitid: me가 지켜보는 것 중에 알릴 것이 있나요? (멈춤은 WUNTRACED 없이도 알려요)
pub(super) fn wait_traced(s: &mut Scheduler, me: u64, pid: i64, pgid: Option<u64>, exited: bool, nowait: bool) -> Option<(u64, WaitStatus)> {
    for t in s.tasks.iter_mut().filter(|t| t.x.trace.tracer == me && t.state == State::Traced) {
        if !wanted(pid, pgid, t) {
            continue;
        }
        let id = t.id;
        if let Some(st) = t.x.trace.stop.as_mut().filter(|st| !st.reported) {
            st.reported = !nowait;
            return Some((id, WaitStatus::Trapped(st.code)));
        }
    }
    if !exited {
        return None;
    }
    let i = s.trace_exits.iter().position(|e| e.tracer == me && e.code.is_some() && (pid <= 0 || e.tid == pid as u64))?;
    let (tid, code) = (s.trace_exits[i].tid, s.trace_exits[i].code?);
    if !nowait {
        if let Some(d) = s.trace_exits.remove(i).real {
            report_exit(s, d);
        }
    }
    Some((tid, WaitStatus::Exited(code)))
}

/// wait4가 기다려 볼 것이 남아 있나요(지켜보는 것, 또는 추적자가 아직 안 가져간 내 자식)?
pub(super) fn may_wait(s: &Scheduler, me: u64, pid: i64, pgid: Option<u64>) -> bool {
    s.tasks.iter().any(|t| t.x.trace.tracer == me && t.state != State::Finished && wanted(pid, pgid, t))
        || s.trace_exits.iter().any(|e| {
            (e.tracer == me || e.real.as_ref().is_some_and(|d| d.parent == me)) && (pid <= 0 || e.tid == pid as u64)
        })
}

/// exec의 setuid·setgid 비트를 봐도 되나요? 지켜보는 쪽이 root가 아니거나 더 좁은 정책 안이면 안 돼요.
pub fn suid_ok() -> bool {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let me = me_mut(s);
    let (tracer, policy) = (me.x.trace.tracer, me.cred.policy.clone());
    tracer == 0
        || s.tasks
            .iter()
            .find(|t| t.tgid == tracer && t.state != State::Finished)
            .is_none_or(|t| t.cred.euid == 0 && crate::policy::in_scope(&t.cred.policy, &policy))
}

/// exec로 자격이 바뀐 뒤: 지켜보던 쪽이 이제 나를 볼 수 없는 사이면 떼어 내요. 아직 지켜보면 true.
pub fn recheck_tracer() -> bool {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let tracer = me_mut(s).x.trace.tracer;
    if tracer == 0 {
        return false;
    }
    let cred = s.tasks.iter().find(|t| t.tgid == tracer && t.state != State::Finished).map(|t| t.cred.clone());
    let me = me_mut(s);
    let ok = cred.is_some_and(|c| crate::ptrace::owner_ok(&c, me));
    if !ok {
        unlink(me);
    }
    ok
}

/// 지금 스레드에게 시그널을 하나 넣어요(멈춘 곳에서 추적자가 준 시그널, exec 뒤의 SIGTRAP).
pub fn send_self(sig: u64, info: SigInfo) {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let id = s.cur();
    post(s, id, sig, info);
}

/// 다른 프로세스의 주소 공간을 잠깐 빌려요. 들고 있는 동안 그 프로세스가 끝나도 메모리가 사라지지 않고,
/// 내가 마지막이면 놓을 때 대신 돌려줘요. 페이지 표를 고치는 일은 모두 큰 커널 잠금 아래라서, 빌린 쪽도 잠금을 쥐고 봐요.
pub struct MmRef {
    pub l4: u64,
    mm: Option<crate::task::SharedMm>,
}

impl MmRef {
    fn of(t: &Task) -> Option<MmRef> {
        t.user.as_ref().map(|u| MmRef { l4: u.l4, mm: Some(u.mm.clone()) })
    }

    pub fn with_mm<R>(&self, f: impl FnOnce(&mut crate::task::Mm) -> R) -> R {
        f(&mut self.mm.as_ref().unwrap().lock())
    }
}

impl Drop for MmRef {
    fn drop(&mut self) {
        if let Some(mm) = self.mm.take() {
            if alloc::sync::Arc::into_inner(mm).is_some() {
                memory::free_address_space(self.l4);
            }
        }
    }
}

/// 멈춘 대상의 주소 공간(PEEK, POKE)
pub fn stopped_mm(tid: u64) -> Result<MmRef, SysError> {
    with_stopped(tid, |t, cred| {
        if !crate::ptrace::may_access(cred, t) {
            return Err(SysError::Perm);
        }
        MmRef::of(t).ok_or(SysError::NoProcess)
    })
}

/// process_vm_readv/writev의 대상: (주소 공간, 나 자신의 프로세스인가요)
pub fn access_mm(tid: u64) -> Result<(MmRef, bool), SysError> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let me = me_mut(s);
    let (my_tgid, cred) = (me.tgid, me.cred.clone());
    let t = s.tasks.iter().find(|t| t.id == tid && t.state != State::Finished).ok_or(SysError::NoProcess)?;
    let own = t.tgid == my_tgid;
    if !own && !crate::ptrace::may_access(&cred, t) {
        return Err(SysError::Perm);
    }
    Ok((MmRef::of(t).ok_or(SysError::Perm)?, own))
}

/// (51단계) 이 태스크의 정책
pub fn policy_of(tid: u64) -> Option<alloc::sync::Arc<crate::policy::Layers>> {
    let guard = SCHED.lock();
    guard.as_ref().unwrap().tasks.iter().find(|t| t.id == tid).and_then(|t| t.cred.policy.clone())
}

/// (46단계) /proc/<pid>/auxv: 보조 벡터의 복사본
pub fn auxv(tid: u64) -> Result<alloc::sync::Arc<[u8]>, SysError> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let me = me_mut(s);
    let (my_tgid, cred) = (me.tgid, me.cred.clone());
    let t = s.tasks.iter().find(|t| t.id == tid && t.state != State::Finished).ok_or(SysError::NoProcess)?;
    if t.tgid != my_tgid && !crate::ptrace::may_access(&cred, t) {
        return Err(SysError::Access);
    }
    t.user.as_ref().map(|u| u.auxv.clone()).ok_or(SysError::Access)
}

/// (46단계) 그 태스크의 주소 공간 번호(들여다봐도 될 때만)와, 나 자신의 프로세스인가요
pub fn space_of(tid: u64) -> Result<(u32, bool), SysError> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let me = me_mut(s);
    let (my_tgid, cred) = (me.tgid, me.cred.clone());
    let t = s.tasks.iter().find(|t| t.id == tid && t.state != State::Finished).ok_or(SysError::NoProcess)?;
    let own = t.tgid == my_tgid;
    if !own && !crate::ptrace::may_access(&cred, t) {
        return Err(SysError::Access);
    }
    t.user.as_ref().map(|u| (u.mm_id, own)).ok_or(SysError::Access)
}

/// (46단계) 번호가 space인 주소 공간. 쓰는 프로세스가 다 끝났거나 exec로 바뀌었으면 Ok(None).
/// 열 때 물었어도 다시 물어요: 그 공간을 쓰는 모두를 들여다봐도 되는 사이여야 해요.
/// 돌려주는 값: (주소 공간, 나 자신의 것인가요, 그 공간을 쓰는 남의 프로세스들, 내가 ptrace로 지켜보고 있나요)
pub fn space(space: u32) -> Result<Option<(MmRef, bool, Vec<u64>, bool)>, SysError> {
    let mut guard = SCHED.lock();
    let s = guard.as_mut().unwrap();
    let me = me_mut(s);
    let (my_tgid, cred) = (me.tgid, me.cred.clone());
    let (mut found, mut own, mut others, mut traced) = (None, false, Vec::new(), false);
    for t in s.tasks.iter().filter(|t| t.state != State::Finished && t.user.as_ref().is_some_and(|u| u.mm_id == space)) {
        if t.tgid == my_tgid {
            own = true;
        } else if !crate::ptrace::may_access(&cred, t) {
            return Err(SysError::Access);
        } else if others.last() != Some(&t.tgid) {
            others.push(t.tgid);
        }
        traced |= t.x.trace.tracer != 0 && t.x.trace.tracer == my_tgid;
        if found.is_none() {
            found = MmRef::of(t);
        }
    }
    Ok(found.map(|m| (m, own, others, traced)))
}

/// 감사 기록용: 태스크 이름
pub fn name_of(tid: u64) -> Option<String> {
    let guard = SCHED.lock();
    guard.as_ref().unwrap().tasks.iter().find(|t| t.id == tid).map(|t| t.name.clone())
}
