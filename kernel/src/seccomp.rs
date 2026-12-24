//! 48단계: seccomp(시스템 호출 거르기), prctl, 능력(capget·capset) 묻기
//!
//! seccomp는 프로그램이 "나는 이제 이 시스템 호출만 쓸게요"라고 스스로 정하는 울타리예요. 거르개(고전 BPF 프로그램)를
//! 붙이면 시스템 호출마다 번호와 인자를 보고 통과, 오류, 시그널, 끝내기 중 하나를 골라요.
//!
//! 지키는 약속(38단계 정책과 같은 생각이에요):
//!  - 거르개는 한 번 붙으면 뗄 수도 느슨하게 할 수도 없어요. 새 거르개는 옛것 위에 겹치고, 모두 돌려서 가장 센 답을 골라요.
//!  - fork, 스레드, exec가 그대로 물려받아요. `Arc` 사슬이라 나눠 써요.
//!  - root가 아니면 no_new_privs를 먼저 켜야 해요. 안 그러면 setuid 프로그램을 거르개로 속여서(예: setuid가 실패했는데
//!    성공한 척) 권한을 얻을 수 있어요.
//!  - int 0x80(우리 OS 방식 호출)은 번호가 달라서 거르개가 볼 수 없어요. 그래서 seccomp가 걸리면 그 입구를 쓰는 순간 끝나요.
//!
//! 사슬은 자라기만 하고, 태스크가 살아 있는 동안 옛 거르개도 새 거르개가 붙들고 있어요. 그래서 자기 거르개는 락 없이
//! 봐도 돼요(`scheduler::current_seccomp`). 시스템 호출마다 스케줄러 락을 잡지 않으려고요.

use crate::linux::write_user;
use crate::lock::IrqLock;
use crate::scheduler;
use crate::syscall::{user_bytes, Registers, SysError, SysResult};
use crate::vfs::Cred;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, Ordering};

const NR_PRCTL: u64 = 157;
const NR_CAPGET: u64 = 125;
const NR_CAPSET: u64 = 126;
const NR_PERSONALITY: u64 = 135;
const NR_SECCOMP: u64 = 317;

const SIGSYS: u64 = 31;

pub const MODE_NONE: u8 = 0;
pub const MODE_STRICT: u8 = 1;
pub const MODE_FILTER: u8 = 2;

/// PR_SET_TIMERSLACK의 처음 값(리눅스와 같은 50마이크로초)
const SLACK_DEFAULT: u64 = 50_000;

// ---------------------------------------------------------------------------
// 태스크마다 들고 다니는 상태
// ---------------------------------------------------------------------------

/// 태스크마다 들고 다니는 상태(compat.rs의 TaskExt)
pub struct State {
    mode: AtomicU8,
    filter: Option<Arc<Filter>>,
    /// filter와 같은 것을 가리켜요. 자기 자신이 락 없이 읽는 자리예요.
    fast: AtomicPtr<Filter>,
    no_new_privs: bool,
    /// 프로세스 전체가 같은 값이에요(모든 스레드에 적어요).
    dumpable: bool,
    /// 부모가 끝나면 받을 시그널(0 = 없음)
    pub pdeathsig: u8,
    /// 고아가 된 후손을 맡아요. 프로세스 전체가 같은 값이에요.
    pub subreaper: bool,
    slack: u64,
    slack_default: u64,
    /// (46단계) personality: 0이거나 ADDR_NO_RANDOMIZE
    persona: u32,
}

impl State {
    pub fn new() -> State {
        State {
            mode: AtomicU8::new(MODE_NONE),
            filter: None,
            fast: AtomicPtr::new(core::ptr::null_mut()),
            no_new_privs: false,
            dumpable: true,
            pdeathsig: 0,
            subreaper: false,
            slack: SLACK_DEFAULT,
            slack_default: SLACK_DEFAULT,
            persona: 0,
        }
    }

    /// fork·clone한 아이가 물려받는 것. 부모가 끝날 때의 시그널과 "고아 맡기"는 fork한 아이에게 가지 않아요.
    pub fn inherited(&self, thread: bool) -> State {
        State {
            mode: AtomicU8::new(self.mode.load(Ordering::Relaxed)),
            filter: self.filter.clone(),
            fast: AtomicPtr::new(self.fast.load(Ordering::Relaxed)),
            no_new_privs: self.no_new_privs,
            dumpable: self.dumpable,
            pdeathsig: 0,
            subreaper: thread && self.subreaper,
            slack: self.slack,
            slack_default: self.slack,
            persona: self.persona,
        }
    }

    /// 새 프로그램으로 바뀔 때. 거르개와 no_new_privs는 그대로예요. dumpable은 exec_creds가 정해요.
    pub fn on_exec(&mut self) {}

    /// exec가 사용자 정보를 old에서 new로 바꾸기 직전(process.rs). readable: 새 사용자가 실행 파일을 읽을 수 있나요?
    /// 실행만 되고 못 읽는 파일이나 setuid로 바뀐 프로그램은 다른 프로세스가 들여다보면 안 돼요.
    pub fn exec_creds(&mut self, old: &Cred, new: &Cred, readable: bool) {
        self.dumpable = readable && new.euid == new.uid && new.egid == new.gid;
        if new.euid != old.uid || new.egid != old.gid {
            self.pdeathsig = 0;
        }
        if changes_who(old, new) {
            self.persona &= !ADDR_NO_RANDOMIZE;
        }
        self.creds_changed(old, new);
    }

    /// setuid·setgid 묶음이나 exec가 유효 사용자·그룹을 바꿨어요. 예전 권한으로 읽어 둔 비밀이 메모리에 남아 있을 수
    /// 있으니, 새 사용자의 다른 프로세스가 들여다보지 못하게 해요(리눅스 commit_creds와 같아요).
    pub fn creds_changed(&mut self, old: &Cred, new: &Cred) {
        if old.euid != new.euid || old.egid != new.egid {
            self.dumpable = false;
            self.pdeathsig = 0;
        }
    }

    pub fn active(&self) -> bool {
        self.mode.load(Ordering::Relaxed) != MODE_NONE
    }

    /// 락 없이 볼 짝(scheduler::current_seccomp)
    pub fn fast(&self) -> (u8, *const Filter) {
        // 붙일 때 fast를 먼저, mode를 나중에 적어요. mode가 보이면 fast도 보여요.
        let mode = self.mode.load(Ordering::Acquire);
        (mode, self.fast.load(Ordering::Acquire))
    }

    fn attach(&mut self, f: &Arc<Filter>) {
        self.fast.store(Arc::as_ptr(f) as *mut Filter, Ordering::Release);
        self.filter = Some(f.clone());
        self.mode.store(MODE_FILTER, Ordering::Release);
    }

    /// prctl(PR_SET_DUMPABLE). setuid로 권한이 달라진 프로그램은 false여야 해요(다른 사용자가 들여다보지 못하게).
    pub fn dumpable(&self) -> bool {
        self.dumpable
    }

    pub fn proc_ext(&self) -> crate::compat::ProcExt {
        crate::compat::ProcExt {
            no_new_privs: self.no_new_privs,
            seccomp: self.mode.load(Ordering::Relaxed),
            seccomp_filters: self.filter.as_ref().map_or(0, |f| f.depth),
            undumpable: !self.dumpable,
            ..Default::default()
        }
    }
}

/// (46단계) exec가 setuid·setgid 비트로 다른 권한을 얻나요?
fn changes_who(old: &Cred, new: &Cred) -> bool {
    old.euid != new.euid || old.egid != new.egid || new.euid != new.uid || new.egid != new.gid
}

/// (46단계) 새 프로그램의 자리를 무작위로 정할까요? personality(ADDR_NO_RANDOMIZE)로 껐으면 안 해요(gdb가 켜서, 실행할
/// 때마다 주소가 같아요). 권한이 바뀌는 프로그램은 부른 쪽이 뭐라고 했든 언제나 무작위예요.
pub fn randomize(new: &Cred) -> bool {
    scheduler::with_current(|t| t.x.sec.persona & ADDR_NO_RANDOMIZE == 0 || changes_who(&t.cred, new))
}

/// no_new_privs면 setuid 프로그램이 권한을 얻지 못해요.
pub fn suid_allowed() -> bool {
    !scheduler::with_current(|t| t.x.sec.no_new_privs)
}

// ---------------------------------------------------------------------------
// 고전 BPF: 검사기와 실행기
// ---------------------------------------------------------------------------

/// struct sock_filter 하나
#[derive(Clone, Copy)]
struct Insn {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

/// 거르개가 보는 것(struct seccomp_data, 64바이트): 번호, 아키텍처, 명령 주소, 인자 여섯
struct Data([u32; 16]);

const DATA_BYTES: u32 = 64;
const AUDIT_ARCH_X86_64: u32 = 0xc000_003e;
const MEM_WORDS: u32 = 16;
/// 거르개 하나의 최대 명령 수, 겹친 거르개 전체의 최대 명령 수(하나 겹칠 때마다 4를 더해요). 리눅스와 같아요.
const MAX_INSNS: usize = 4096;
const MAX_PATH: u32 = 32768;
/// 사용자(uid) 한 명이 커널에 둘 수 있는 거르개 크기. 리눅스는 메모리 cgroup이 하는 일이에요.
const MAX_USER_BYTES: usize = 4 * 1024 * 1024;

mod op {
    pub const LD_IMM: u16 = 0x00;
    pub const LDX_IMM: u16 = 0x01;
    pub const LD_ABS: u16 = 0x20; // LD|W|ABS
    pub const LD_MEM: u16 = 0x60;
    pub const LDX_MEM: u16 = 0x61;
    pub const LD_LEN: u16 = 0x80;
    pub const LDX_LEN: u16 = 0x81;
    pub const ST: u16 = 0x02;
    pub const STX: u16 = 0x03;
    pub const ADD_K: u16 = 0x04;
    pub const ADD_X: u16 = 0x0c;
    pub const SUB_K: u16 = 0x14;
    pub const SUB_X: u16 = 0x1c;
    pub const MUL_K: u16 = 0x24;
    pub const MUL_X: u16 = 0x2c;
    pub const DIV_K: u16 = 0x34;
    pub const DIV_X: u16 = 0x3c;
    pub const OR_K: u16 = 0x44;
    pub const OR_X: u16 = 0x4c;
    pub const AND_K: u16 = 0x54;
    pub const AND_X: u16 = 0x5c;
    pub const LSH_K: u16 = 0x64;
    pub const LSH_X: u16 = 0x6c;
    pub const RSH_K: u16 = 0x74;
    pub const RSH_X: u16 = 0x7c;
    pub const NEG: u16 = 0x84;
    pub const XOR_K: u16 = 0xa4;
    pub const XOR_X: u16 = 0xac;
    pub const JA: u16 = 0x05;
    pub const JEQ_K: u16 = 0x15;
    pub const JEQ_X: u16 = 0x1d;
    pub const JGT_K: u16 = 0x25;
    pub const JGT_X: u16 = 0x2d;
    pub const JGE_K: u16 = 0x35;
    pub const JGE_X: u16 = 0x3d;
    pub const JSET_K: u16 = 0x45;
    pub const JSET_X: u16 = 0x4d;
    pub const RET_K: u16 = 0x06;
    pub const RET_A: u16 = 0x16;
    pub const TAX: u16 = 0x07;
    pub const TXA: u16 = 0x87;
}

/// 거르개로 써도 되는 프로그램인가요? 리눅스의 bpf_check_classic, check_load_and_stores, seccomp_check_filter와 같은 규칙이에요.
/// 여기를 지나면 실행기는 늘 프로그램 안에서, 앞으로만 가다가 RET로 끝나요(뒤로 뛰는 명령이 없어요).
fn valid(p: &[Insn]) -> bool {
    use op::*;
    let n = p.len();
    if n == 0 || n > MAX_INSNS {
        return false;
    }
    for (pc, i) in p.iter().enumerate() {
        let left = (n - pc - 1) as u32; // 이 명령 뒤에 남은 명령 수
        let ok = match i.code {
            // 읽을 수 있는 건 seccomp_data 안의, 4바이트로 맞춘 칸뿐이에요.
            LD_ABS => i.k < DATA_BYTES && i.k & 3 == 0,
            LD_IMM | LDX_IMM | LD_LEN | LDX_LEN | TAX | TXA | RET_K | RET_A | NEG => true,
            ADD_K | ADD_X | SUB_K | SUB_X | MUL_K | MUL_X | DIV_X | AND_K | AND_X | OR_K | OR_X | XOR_K | XOR_X | LSH_X | RSH_X => true,
            DIV_K => i.k != 0,
            LSH_K | RSH_K => i.k < 32,
            LD_MEM | LDX_MEM | ST | STX => i.k < MEM_WORDS,
            JA => i.k < left,
            JEQ_K | JEQ_X | JGT_K | JGT_X | JGE_K | JGE_X | JSET_K | JSET_X => (i.jt as u32) < left && (i.jf as u32) < left,
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    if !matches!(p[n - 1].code, RET_K | RET_A) {
        return false;
    }
    // 임시 칸(M[0..16])은 쓴 적이 있어야 읽을 수 있어요. 어느 길로 와도요.
    let mut masks = alloc::vec![0xffffu16; n];
    let mut have = 0u16;
    for (pc, i) in p.iter().enumerate() {
        have &= masks[pc];
        match i.code {
            ST | STX => have |= 1 << i.k,
            LD_MEM | LDX_MEM if have & (1 << i.k) == 0 => return false,
            JA => {
                masks[pc + 1 + i.k as usize] &= have;
                have = !0;
            }
            JEQ_K | JEQ_X | JGT_K | JGT_X | JGE_K | JGE_X | JSET_K | JSET_X => {
                masks[pc + 1 + i.jt as usize] &= have;
                masks[pc + 1 + i.jf as usize] &= have;
                have = !0;
            }
            _ => {}
        }
    }
    true
}

/// 검사를 지난 프로그램을 돌려서 답(RET 값)을 받아요. X가 0인데 나누면 0(= 스레드 끝내기)이에요. 리눅스와 같아요.
fn execute(p: &[Insn], d: &Data) -> u32 {
    use op::*;
    let (mut a, mut x) = (0u32, 0u32);
    let mut mem = [0u32; MEM_WORDS as usize];
    let mut pc = 0;
    // 검사기가 RET로 끝난다고 확인했지만, 혹시 벗어나면 0(끝내기)으로 답해요.
    while let Some(i) = p.get(pc) {
        pc += 1;
        let k = i.k;
        let mut jump = |yes: bool| pc += if yes { i.jt } else { i.jf } as usize;
        match i.code {
            LD_ABS => a = d.0[(k / 4) as usize & 15],
            LD_IMM => a = k,
            LDX_IMM => x = k,
            LD_LEN => a = DATA_BYTES,
            LDX_LEN => x = DATA_BYTES,
            LD_MEM => a = mem[k as usize & 15],
            LDX_MEM => x = mem[k as usize & 15],
            ST => mem[k as usize & 15] = a,
            STX => mem[k as usize & 15] = x,
            JEQ_K => jump(a == k),
            JEQ_X => jump(a == x),
            JGT_K => jump(a > k),
            JGT_X => jump(a > x),
            JGE_K => jump(a >= k),
            JGE_X => jump(a >= x),
            JSET_K => jump(a & k != 0),
            JSET_X => jump(a & x != 0),
            JA => pc += k as usize,
            RET_K => return k,
            RET_A => return a,
            ADD_K => a = a.wrapping_add(k),
            ADD_X => a = a.wrapping_add(x),
            SUB_K => a = a.wrapping_sub(k),
            SUB_X => a = a.wrapping_sub(x),
            MUL_K => a = a.wrapping_mul(k),
            MUL_X => a = a.wrapping_mul(x),
            DIV_K => a = a.checked_div(k).unwrap_or(0),
            DIV_X => match a.checked_div(x) {
                Some(q) => a = q,
                None => return 0,
            },
            AND_K => a &= k,
            AND_X => a &= x,
            OR_K => a |= k,
            OR_X => a |= x,
            XOR_K => a ^= k,
            XOR_X => a ^= x,
            LSH_K => a = a.wrapping_shl(k),
            LSH_X => a = a.wrapping_shl(x),
            RSH_K => a = a.wrapping_shr(k),
            RSH_X => a = a.wrapping_shr(x),
            NEG => a = a.wrapping_neg(),
            TAX => x = a,
            TXA => a = x,
            _ => return 0,
        }
    }
    0
}

// ---------------------------------------------------------------------------
// 거르개 사슬
// ---------------------------------------------------------------------------

/// 거르개 하나. 만든 뒤에는 바뀌지 않아요. prev는 먼저 붙인 거르개예요.
pub struct Filter {
    prev: Option<Arc<Filter>>,
    insns: Vec<Insn>,
    /// SECCOMP_FILTER_FLAG_LOG: 오류·추적 답도 기록해요.
    log: bool,
    depth: u32,
    /// 이 사슬 전체의 무게(명령 수 + 거르개마다 4)
    weight: u32,
    /// 번호만 보고 늘 통과시키는 시스템 호출(사슬 전체). 흔한 호출은 거르개를 돌리지 않고 지나가요(리눅스 5.11의 action cache).
    always: [u64; ALWAYS_WORDS],
    uid: u32,
    bytes: usize,
}

const ALWAYS_WORDS: usize = 8;
const ALWAYS_NRS: u32 = (ALWAYS_WORDS * 64) as u32;

/// (uid, 거르개가 쓰는 바이트)
static USED: IrqLock<Vec<(u32, usize)>> = IrqLock::new(Vec::new());

fn charge(uid: u32, bytes: usize) -> bool {
    let mut used = USED.lock();
    match used.iter_mut().find(|u| u.0 == uid) {
        Some(u) if uid != 0 && u.1 + bytes > MAX_USER_BYTES => false,
        Some(u) => {
            u.1 += bytes;
            true
        }
        None => {
            used.push((uid, bytes));
            true
        }
    }
}

impl Drop for Filter {
    fn drop(&mut self) {
        {
            let mut used = USED.lock();
            if let Some(i) = used.iter().position(|u| u.0 == self.uid) {
                used[i].1 -= self.bytes;
                if used[i].1 == 0 {
                    used.swap_remove(i);
                }
            }
        }
        // 사슬이 수천 개일 수 있어요. 저절로 버리게 두면 함수가 그만큼 겹쳐 불려서 커널 스택이 모자라요. 하나씩 버려요.
        let mut next = self.prev.take();
        while let Some(f) = next {
            match Arc::try_unwrap(f) {
                Ok(mut f) => next = f.prev.take(),
                Err(_) => break,
            }
        }
    }
}

mod ret {
    pub const KILL_PROCESS: u32 = 0x8000_0000;
    pub const KILL_THREAD: u32 = 0;
    pub const TRAP: u32 = 0x0003_0000;
    pub const ERRNO: u32 = 0x0005_0000;
    pub const USER_NOTIF: u32 = 0x7fc0_0000;
    pub const TRACE: u32 = 0x7ff0_0000;
    pub const LOG: u32 = 0x7ffc_0000;
    pub const ALLOW: u32 = 0x7fff_0000;
    pub const ACTION: u32 = 0xffff_0000;
}

impl Filter {
    /// 사슬을 모두 돌려 가장 센 답을 골라요: (답, 그 거르개가 기록을 원하나요).
    /// 답의 위쪽 절반을 부호 있는 수로 견주면 작은 쪽이 더 세요(KILL_PROCESS < KILL_THREAD < TRAP < ... < ALLOW).
    fn run(&self, d: &Data) -> (u32, bool) {
        let mut best = (ret::ALLOW, false);
        let mut at = Some(self);
        while let Some(f) = at {
            let r = execute(&f.insns, d);
            if ((r & ret::ACTION) as i32) < ((best.0 & ret::ACTION) as i32) {
                best = (r, f.log);
            }
            at = f.prev.as_deref();
        }
        best
    }

    fn allows_always(&self, nr: u64) -> bool {
        nr < ALWAYS_NRS as u64 && self.always[(nr / 64) as usize] & (1 << (nr % 64)) != 0
    }
}

/// 번호와 아키텍처만 보고 꼭 ALLOW로 끝나나요? 다른 것을 읽거나 드문 명령을 만나면 "모름"(false)이에요.
/// steps는 남은 걸음 수예요. 큰 거르개를 붙일 때 512번을 모두 따라가느라 오래 걸리지 않게 해요.
fn const_allow(p: &[Insn], nr: u32, steps: &mut u32) -> bool {
    use op::*;
    let mut a = 0u32;
    let mut pc = 0;
    while let Some(i) = p.get(pc) {
        if *steps == 0 {
            return false;
        }
        *steps -= 1;
        pc += 1;
        let taken = match i.code {
            LD_ABS if i.k == 0 => {
                a = nr;
                continue;
            }
            LD_ABS if i.k == 4 => {
                a = AUDIT_ARCH_X86_64;
                continue;
            }
            AND_K => {
                a &= i.k;
                continue;
            }
            JA => {
                pc += i.k as usize;
                continue;
            }
            JEQ_K => a == i.k,
            JGT_K => a > i.k,
            JGE_K => a >= i.k,
            JSET_K => a & i.k != 0,
            RET_K => return i.k == ret::ALLOW,
            _ => return false,
        };
        pc += if taken { i.jt } else { i.jf } as usize;
    }
    false
}

/// 사용자가 준 struct sock_fprog를 읽고 검사해요.
fn read_program(uargs: u64) -> Result<Vec<Insn>, SysError> {
    let head = user_bytes(uargs, 16)?;
    let len = u16::from_le_bytes([head[0], head[1]]) as usize;
    let ptr = u64::from_le_bytes(head[8..16].try_into().unwrap());
    if len == 0 || len > MAX_INSNS {
        return Err(SysError::Invalid);
    }
    // root이거나 no_new_privs여야 해요. 아니면 setuid 프로그램을 거르개로 속일 수 있어요.
    let ok = scheduler::with_current(|t| t.cred.euid == 0 || t.x.sec.no_new_privs);
    if !ok {
        return Err(SysError::Access);
    }
    // 복사해 온 뒤에 검사해요. 검사한 뒤에 다른 스레드가 바꿔도 소용없게요.
    let raw = user_bytes(ptr, len as u64 * 8)?;
    let insns: Vec<Insn> = raw
        .chunks_exact(8)
        .map(|b| Insn { code: u16::from_le_bytes([b[0], b[1]]), jt: b[2], jf: b[3], k: u32::from_le_bytes([b[4], b[5], b[6], b[7]]) })
        .collect();
    if !valid(&insns) {
        return Err(SysError::Invalid);
    }
    Ok(insns)
}

const FLAG_TSYNC: u64 = 1;
const FLAG_LOG: u64 = 2;
const FLAG_SPEC_ALLOW: u64 = 4;
const FLAG_TSYNC_ESRCH: u64 = 16;

/// a가 b이거나 b의 조상인가요(b가 a 위에 겹친 것인가요)?
fn is_ancestor(a: &Option<Arc<Filter>>, b: &Option<Arc<Filter>>) -> bool {
    let Some(a) = a else { return true };
    let mut at = b.as_ref();
    while let Some(f) = at {
        if Arc::ptr_eq(a, f) {
            return true;
        }
        at = f.prev.as_ref();
    }
    false
}

fn set_filter(flags: u64, uargs: u64) -> SysResult {
    // NEW_LISTENER(거르개의 물음을 다른 프로세스가 답하기)는 없어요. 모르는 깃발이라고 답해요.
    if flags & !(FLAG_TSYNC | FLAG_LOG | FLAG_SPEC_ALLOW | FLAG_TSYNC_ESRCH) != 0 {
        return Err(SysError::Invalid);
    }
    let insns = read_program(uargs)?;
    let mut steps = 64 * ALWAYS_NRS;
    let mut always = [0u64; ALWAYS_WORDS];
    for nr in 0..ALWAYS_NRS {
        if const_allow(&insns, nr, &mut steps) {
            always[(nr / 64) as usize] |= 1 << (nr % 64);
        }
    }
    let bytes = insns.len() * core::mem::size_of::<Insn>() + core::mem::size_of::<Filter>();
    let uid = scheduler::with_current(|t| t.cred.uid);
    if !charge(uid, bytes) {
        return Err(SysError::NoMemory);
    }
    // 여기부터 실패하면 new가 버려지면서 charge한 만큼 돌려놔요.
    let mut new = Filter { prev: None, weight: insns.len() as u32 + 4, insns, log: flags & FLAG_LOG != 0, depth: 1, always, uid, bytes };
    // 견주기와 붙이기를 락 한 번 안에서 해요: 그사이에 다른 스레드가 거르개를 붙이거나 스레드를 만들지 못하게요.
    scheduler::with_members(|me, threads| {
        let i = threads.iter().position(|t| t.id == me).ok_or(SysError::NoProcess)?;
        let sec = &threads[i].x.sec;
        if sec.mode.load(Ordering::Relaxed) == MODE_STRICT {
            return Err(SysError::Invalid);
        }
        let (mine, nnp) = (sec.filter.clone(), sec.no_new_privs);
        if let Some(prev) = &mine {
            // 리눅스와 같은 셈: 새 것의 명령 수 + (옛것마다 명령 수 + 4)
            if new.insns.len() as u32 + prev.weight > MAX_PATH {
                return Err(SysError::NoMemory);
            }
            new.weight += prev.weight;
            new.depth = prev.depth + 1;
            for (a, p) in new.always.iter_mut().zip(prev.always) {
                *a &= p;
            }
        }
        if flags & FLAG_TSYNC != 0 {
            // 다른 스레드가 내 것과 다른 갈래의 거르개를 붙였으면 맞출 수 없어요. 그 스레드 번호를 알려 줘요.
            let odd = threads.iter().find(|t| {
                let s = &t.x.sec;
                match s.mode.load(Ordering::Relaxed) {
                    MODE_NONE => false,
                    MODE_FILTER => !is_ancestor(&s.filter, &mine),
                    _ => true,
                }
            });
            if let Some(t) = odd {
                return if flags & FLAG_TSYNC_ESRCH != 0 { Err(SysError::NoProcess) } else { Ok(t.id) };
            }
        }
        new.prev = mine;
        let new = Arc::new(new);
        for t in threads.iter_mut().filter(|t| t.id == me || flags & FLAG_TSYNC != 0) {
            t.x.sec.attach(&new);
            // 거르개를 맞춘 스레드도 no_new_privs를 물려받아야 해요. 아니면 그 스레드가 setuid 프로그램을 속일 수 있어요.
            t.x.sec.no_new_privs |= nnp;
            t.x.refresh_hot();
        }
        Ok(0)
    })
}

fn set_strict() -> SysResult {
    scheduler::with_current(|t| {
        if t.x.sec.mode.load(Ordering::Relaxed) == MODE_FILTER {
            return Err(SysError::Invalid);
        }
        t.x.sec.mode.store(MODE_STRICT, Ordering::Release);
        t.x.refresh_hot();
        Ok(0)
    })
}

fn sys_seccomp(operation: u64, flags: u64, uargs: u64) -> SysResult {
    match operation as u32 {
        0 if flags as u32 == 0 && uargs == 0 => set_strict(),
        1 => set_filter(flags as u32 as u64, uargs),
        // SECCOMP_GET_ACTION_AVAIL: 이 답을 진짜로 해 줄 수 있나요?
        2 if flags as u32 == 0 => {
            let a = u32::from_le_bytes(user_bytes(uargs, 4)?.try_into().unwrap());
            match a {
                ret::KILL_PROCESS | ret::KILL_THREAD | ret::TRAP | ret::ERRNO | ret::TRACE | ret::LOG | ret::ALLOW => Ok(0),
                _ => Err(SysError::OpNotSupp),
            }
        }
        // SECCOMP_GET_NOTIF_SIZES(3)는 NEW_LISTENER용이라 없어요.
        _ => Err(SysError::Invalid),
    }
}

// ---------------------------------------------------------------------------
// 시스템 호출 길
// ---------------------------------------------------------------------------

fn errno(e: u64) -> SysResult {
    Ok((e as i64).wrapping_neg() as u64)
}

/// seccomp가 이 태스크(only_thread면 이 스레드만)를 끝내요. 파일을 닫으니 큰 커널 잠금을 잡아요.
fn die(sig: u64, only_thread: bool) -> ! {
    let _bkl = crate::smp::bkl_enter_at(crate::smp::SITE_EXCEPTION);
    if only_thread {
        scheduler::exit_thread(-(sig as i64)) // 마지막 스레드였으면 프로세스가 이 시그널로 끝난 것이 돼요.
    } else {
        scheduler::exit_current(-(sig as i64))
    }
}

/// 거르개에 걸린 시스템 호출이면 Some(대신 돌려줄 결과)
pub fn check(regs: &mut Registers) -> Option<SysResult> {
    check_with(regs, false)
}

#[inline(never)]
fn check_with(regs: &mut Registers, traced: bool) -> Option<SysResult> {
    let (mode, filter) = scheduler::current_seccomp();
    if mode == MODE_NONE {
        return None;
    }
    let nr = regs.rax;
    if mode == MODE_STRICT {
        // read, write, exit, rt_sigreturn만. 나머지는 SIGKILL이에요.
        if matches!(nr, 0 | 1 | 15 | 60) {
            return None;
        }
        crate::audit::seccomp("strict", nr, regs.rip, 9);
        die(9, true);
    }
    // 이 태스크가 살아 있는 동안 자기 사슬의 거르개는 버려지지 않아요(파일 맨 위 설명).
    let filter = unsafe { &*filter };
    if filter.allows_always(nr) {
        return None;
    }
    let args = [regs.rip, regs.rdi, regs.rsi, regs.rdx, regs.r10, regs.r8, regs.r9];
    let mut d = Data([0; 16]);
    d.0[0] = nr as u32;
    d.0[1] = AUDIT_ARCH_X86_64;
    for (i, v) in args.iter().enumerate() {
        d.0[2 + i * 2] = *v as u32;
        d.0[3 + i * 2] = (*v >> 32) as u32;
    }
    let (answer, log) = filter.run(&d);
    let data = answer & !ret::ACTION;
    match answer & ret::ACTION {
        ret::ALLOW => None,
        ret::LOG => {
            crate::audit::seccomp("log", nr, regs.rip, 0);
            None
        }
        ret::ERRNO => {
            if log {
                crate::audit::seccomp("errno", nr, regs.rip, 0);
            }
            Some(errno(data.min(4095) as u64))
        }
        ret::TRAP => {
            crate::audit::seccomp("trap", nr, regs.rip, SIGSYS);
            let info = crate::task::SigInfo {
                code: 1, // SYS_SECCOMP
                errno: data as i32,
                status: nr as i32,
                uid: AUDIT_ARCH_X86_64,
                addr: regs.rip,
                ..Default::default()
            };
            let _bkl = crate::smp::bkl_enter_at(crate::smp::SITE_EXCEPTION);
            scheduler::force_signal(SIGSYS, info);
            // 처리 함수가 보는 rax는 들어올 때 값(번호)이에요. 함수가 ucontext의 rax를 바꿔 결과를 흉내 낼 수 있어요.
            Some(Ok(nr))
        }
        ret::TRACE => {
            if traced {
                return None; // 추적자에게 이미 물었어요. 바꾼 번호를 다시 거른 결과가 또 TRACE면 지나가요.
            }
            if log {
                crate::audit::seccomp("trace", nr, regs.rip, 0);
            }
            if !crate::ptrace::seccomp_stop(regs, data as u16) {
                return Some(Err(SysError::NoSys));
            }
            scheduler::exit_if_dying();
            if (regs.rax as i32) < 0 {
                return Some(crate::ptrace::skip_result()); // 추적자가 번호를 -1로 바꿨어요: 하지 않아요.
            }
            check_with(regs, true)
        }
        ret::USER_NOTIF => Some(Err(SysError::NoSys)), // 듣는 쪽이 없을 때의 리눅스 답
        ret::KILL_THREAD => {
            crate::audit::seccomp("kill_thread", nr, regs.rip, SIGSYS);
            die(SIGSYS, true)
        }
        // KILL_PROCESS와 모르는 답
        _ => {
            crate::audit::seccomp("kill_process", nr, regs.rip, SIGSYS);
            die(SIGSYS, false)
        }
    }
}

/// int 0x80 입구: seccomp가 걸려 있으면 SIGSYS(strict면 SIGKILL)로 끝나요. 이 입구의 번호는 리눅스 번호와 달라서
/// 거르개에게 물으면 엉뚱한 답이 나와요.
pub fn check_native(regs: &mut Registers) {
    let (mode, _) = scheduler::current_seccomp();
    if mode == MODE_NONE {
        return;
    }
    let sig = if mode == MODE_STRICT { 9 } else { SIGSYS };
    crate::audit::seccomp("native", regs.rax, regs.rip, sig);
    die(sig, false);
}

// ---------------------------------------------------------------------------
// prctl
// ---------------------------------------------------------------------------

/// 리눅스가 아는 마지막 능력 번호(CAP_CHECKPOINT_RESTORE)
const CAP_LAST: u64 = 40;
pub const CAP_ALL: u64 = (1 << (CAP_LAST + 1)) - 1;

/// 이 사용자의 능력: (유효, 허용). Ferrox의 검사는 모두 "유효 사용자가 root인가"라서, 능력도 그대로 보여 줘요.
pub fn caps(c: &Cred) -> (u64, u64) {
    let effective = if c.euid == 0 { CAP_ALL } else { 0 };
    let permitted = if c.euid == 0 || c.uid == 0 || c.suid == 0 { CAP_ALL } else { 0 };
    (effective, permitted)
}

/// 이름(comm)으로 쓸 글: 15바이트까지, 제어 글자는 '?'로. 이름은 커널 로그에도 찍혀서, 줄 바꿈이 들어가면
/// 가짜 로그 줄을 만들 수 있어요.
pub fn clean_name(bytes: &[u8]) -> String {
    let mut s = String::new();
    for c in String::from_utf8_lossy(bytes).chars() {
        let c = if c.is_control() { '?' } else { c };
        if s.len() + c.len_utf8() > 15 {
            break;
        }
        s.push(c);
    }
    s
}

fn put_i32(ptr: u64, v: i32) -> SysResult {
    write_user(ptr, &v.to_le_bytes()).map(|_| 0)
}

fn need_zero(args: &[u64]) -> Result<(), SysError> {
    if args.iter().any(|a| *a != 0) { Err(SysError::Invalid) } else { Ok(()) }
}

fn sys_prctl(option: u64, a: u64, b: u64, c: u64, d: u64) -> SysResult {
    use scheduler::{with_current, with_group};
    match option as i32 {
        // PR_SET_PDEATHSIG, PR_GET_PDEATHSIG. Ferrox는 부모 "프로세스"가 끝날 때 보내요(만든 스레드만 끝나면 안 보내요).
        1 => {
            if a > 64 {
                return Err(SysError::Invalid);
            }
            with_current(|t| t.x.sec.pdeathsig = a as u8);
            Ok(0)
        }
        2 => put_i32(a, with_current(|t| t.x.sec.pdeathsig) as i32),
        // PR_GET_DUMPABLE, PR_SET_DUMPABLE
        3 => Ok(with_current(|t| t.x.sec.dumpable) as u64),
        4 => {
            if a > 1 {
                return Err(SysError::Invalid);
            }
            with_group(|t| t.x.sec.dumpable = a == 1);
            Ok(0)
        }
        // PR_GET_KEEPCAPS, PR_SET_KEEPCAPS: root를 버리면서 능력만 남기는 건 못 해요. 켜 달라면 거절해요.
        7 => Ok(0),
        8 => match a {
            0 => Ok(0),
            1 => Err(SysError::Perm),
            _ => Err(SysError::Invalid),
        },
        // PR_SET_NAME, PR_GET_NAME: 스레드 이름(16바이트, 끝은 0)
        15 => {
            let mut raw = Vec::new();
            for i in 0..15 {
                match user_bytes(a.checked_add(i).ok_or(SysError::Fault)?, 1)?[0] {
                    0 => break,
                    ch => raw.push(ch),
                }
            }
            let name = clean_name(&raw);
            with_current(|t| t.name = name);
            Ok(0)
        }
        16 => {
            let name = with_current(|t| t.name.clone());
            let mut out = [0u8; 16];
            let n = name.len().min(15);
            out[..n].copy_from_slice(&name.as_bytes()[..n]);
            write_user(a, &out).map(|_| 0)
        }
        // PR_GET_SECCOMP, PR_SET_SECCOMP
        21 => Ok(scheduler::current_seccomp().0 as u64),
        22 => match a {
            1 => set_strict(),
            2 => set_filter(0, b),
            _ => Err(SysError::Invalid),
        },
        // PR_CAPBSET_READ, PR_CAPBSET_DROP: 능력 하나만 버리는 건 못 해요. 버린 척하지 않아요.
        23 => if a > CAP_LAST { Err(SysError::Invalid) } else { Ok(1) },
        24 => if a > CAP_LAST { Err(SysError::Invalid) } else { Err(SysError::Perm) },
        // PR_GET_TSC, PR_SET_TSC(PR_TSC_ENABLE): rdtsc는 늘 돼요.
        25 => put_i32(a, 1),
        26 => if a == 1 { Ok(0) } else { Err(SysError::Invalid) },
        // PR_GET_SECUREBITS, PR_SET_SECUREBITS
        27 => Ok(0),
        28 => if a == 0 && crate::vfs::cred().euid == 0 { Ok(0) } else { Err(SysError::Perm) },
        // PR_SET_TIMERSLACK(0 = 처음 값으로), PR_GET_TIMERSLACK. Ferrox 타이머는 틱에 맞춰 깨우니 알려 주는 값일 뿐이에요.
        29 => {
            with_current(|t| t.x.sec.slack = if a as i64 <= 0 { t.x.sec.slack_default } else { a });
            Ok(0)
        }
        30 => Ok(with_current(|t| t.x.sec.slack)),
        // PR_SET_CHILD_SUBREAPER, PR_GET_CHILD_SUBREAPER
        36 => {
            if a != 0 {
                ANY_REAPER.store(true, Ordering::Relaxed);
            }
            with_group(|t| t.x.sec.subreaper = a != 0);
            Ok(0)
        }
        37 => put_i32(a, with_current(|t| t.x.sec.subreaper) as i32),
        // PR_SET_NO_NEW_PRIVS(켜기만 돼요), PR_GET_NO_NEW_PRIVS
        38 => {
            if a != 1 {
                return Err(SysError::Invalid);
            }
            need_zero(&[b, c, d])?;
            with_current(|t| t.x.sec.no_new_privs = true);
            Ok(0)
        }
        39 => {
            need_zero(&[a, b, c, d])?;
            Ok(with_current(|t| t.x.sec.no_new_privs) as u64)
        }
        // PR_CAP_AMBIENT: 늘 비어 있어요. 묻기·내리기·비우기는 참이고, 올리기는 못 해요.
        47 => {
            need_zero(&[c, d])?;
            match a {
                4 => need_zero(&[b]).map(|_| 0),
                1 | 3 if b <= CAP_LAST => Ok(0),
                2 if b <= CAP_LAST => Err(SysError::Perm),
                _ => Err(SysError::Invalid),
            }
        }
        _ => Err(SysError::Invalid),
    }
}

static ANY_REAPER: AtomicBool = AtomicBool::new(false);

/// 부모가 끝났을 때 고아를 맡을 프로세스: 가장 가까운 살아 있는 조상 중 PR_SET_CHILD_SUBREAPER를 켠 것(scheduler::finish).
/// 돌려주는 값이 None이면 커널이 맡아요. info는 프로세스 번호로 (부모, 켰나요)를 찾아요.
pub fn find_reaper(mut at: u64, info: impl Fn(u64) -> Option<(u64, bool)>) -> Option<u64> {
    // 아무도 켠 적이 없으면(거의 늘 그래요) 조상을 따라가지 않아요. 스케줄러 락 안이라 짧아야 해요.
    if !ANY_REAPER.load(Ordering::Relaxed) {
        return None;
    }
    for _ in 0..4096 {
        let (parent, reaper) = info(at)?;
        if reaper {
            return Some(at);
        }
        at = parent;
    }
    None
}

// ---------------------------------------------------------------------------
// 능력, personality
// ---------------------------------------------------------------------------

/// struct __user_cap_header_struct {version, pid}. 돌려주는 값: (pid, 자료 칸 수 1 또는 2)
fn cap_header(hdr: u64) -> Result<Result<(i32, usize), SysError>, SysError> {
    let h = user_bytes(hdr, 8)?;
    let version = u32::from_le_bytes(h[0..4].try_into().unwrap());
    let pid = i32::from_le_bytes(h[4..8].try_into().unwrap());
    let words = match version {
        0x1998_0330 => 1,
        0x2007_1026 | 0x2008_0522 => 2,
        _ => {
            // 모르는 판이면 우리가 쓰는 판(3)을 적어 주고 EINVAL. 라이브러리가 이걸로 판을 알아내요.
            write_user(hdr, &0x2008_0522u32.to_le_bytes())?;
            return Ok(Err(SysError::Invalid));
        }
    };
    Ok(Ok((pid, words)))
}

fn sys_capget(hdr: u64, data: u64) -> SysResult {
    let (pid, words) = match cap_header(hdr)? {
        Ok(v) => v,
        Err(e) => return if data == 0 { Ok(0) } else { Err(e) },
    };
    if data == 0 {
        return Ok(0);
    }
    if pid < 0 {
        return Err(SysError::Invalid);
    }
    let cred = if pid == 0 {
        crate::vfs::cred()
    } else {
        let mut found = None;
        scheduler::with_each(|t| {
            if t.id == pid as u64 && t.is_user() {
                found = Some(t.cred.clone());
            }
        });
        found.ok_or(SysError::NoProcess)?
    };
    let (e, p) = caps(&cred);
    let mut out = [0u8; 24];
    for i in 0..words {
        out[i * 12..i * 12 + 4].copy_from_slice(&((e >> (32 * i)) as u32).to_le_bytes());
        out[i * 12 + 4..i * 12 + 8].copy_from_slice(&((p >> (32 * i)) as u32).to_le_bytes());
    }
    write_user(data, &out[..words * 12]).map(|_| 0)
}

/// 지금 가진 것과 똑같이 정하는 것만 돼요. 능력을 몇 개만 버려 달라면 EPERM이에요: Ferrox는 root의 힘을 나누지 못해서,
/// 성공했다고 하면 프로그램이 약해졌다고 잘못 믿어요. (약해지고 싶으면 setuid나 `sandbox` 정책을 써요.)
fn sys_capset(hdr: u64, data: u64) -> SysResult {
    let (pid, words) = cap_header(hdr)??;
    if pid != 0 && pid as i64 != scheduler::current_id() as i64 {
        return Err(SysError::Perm);
    }
    let raw = user_bytes(data, words as u64 * 12)?;
    let mut want = [0u64; 3]; // 유효, 허용, 물려줌
    for (i, b) in raw.chunks_exact(4).enumerate() {
        want[i % 3] |= (u32::from_le_bytes(b.try_into().unwrap()) as u64) << (32 * (i / 3));
    }
    let (e, p) = caps(&crate::vfs::cred());
    // 있지도 않은 번호의 비트는 리눅스처럼 버려요. 옛 판(1)은 위쪽 능력을 버리겠다는 뜻이 돼요(이것도 리눅스와 같아요).
    if want.map(|w| w & CAP_ALL) == [e, p, 0] { Ok(0) } else { Err(SysError::Perm) }
}

/// 리눅스 personality의 "주소 무작위 끄기"
const ADDR_NO_RANDOMIZE: u32 = 0x4_0000;

/// 묻기(0xffffffff), 보통 리눅스(0), 그리고 (46단계) 다음 exec부터 주소 무작위 끄기. 돌려주는 값은 옛 값이에요.
/// 다른 것(32비트 흉내, READ_IMPLIES_EXEC 등)은 해 주지 않으니 거절해요.
fn sys_personality(want: u64) -> SysResult {
    let want = want as u32;
    if want != u32::MAX && want & !ADDR_NO_RANDOMIZE != 0 {
        return Err(SysError::Invalid);
    }
    Ok(scheduler::with_current(|t| {
        let old = t.x.sec.persona;
        if want != u32::MAX {
            t.x.sec.persona = want;
        }
        old as u64
    }))
}

/// 우리 번호면 Some(결과), 아니면 None
pub fn call(number: u64, regs: &mut Registers) -> Option<SysResult> {
    let (a, b, c, d, e) = (regs.rdi, regs.rsi, regs.rdx, regs.r10, regs.r8);
    Some(match number {
        NR_SECCOMP => sys_seccomp(a, b, c),
        NR_PRCTL => sys_prctl(a, b, c, d, e),
        NR_CAPGET => sys_capget(a, b),
        NR_CAPSET => sys_capset(a, b),
        NR_PERSONALITY => sys_personality(a),
        _ => return None,
    })
}

/// 거르개 붙이기를 커널 기록에 남겨요: {"ev":"seccomp","action":"install","mode":"filter","insns":12,...}
/// 모든 시스템 호출이 지나가는 자리라, 우리 번호가 아니면 두 번 견주고 바로 나가요.
#[inline]
pub fn audit_before(number: u64, regs: &Registers) -> Option<crate::audit::Pending> {
    if number != NR_SECCOMP && number != NR_PRCTL { None } else { audit_install(number, regs) }
}

#[inline(never)]
fn audit_install(number: u64, regs: &Registers) -> Option<crate::audit::Pending> {
    let (mode, flags, prog) = match (number, regs.rdi as u32, regs.rsi) {
        (NR_SECCOMP, 0, _) => ("strict", 0, 0),
        (NR_SECCOMP, 1, flags) => ("filter", flags, regs.rdx),
        (NR_PRCTL, 22, 1) => ("strict", 0, 0),
        (NR_PRCTL, 22, 2) => ("filter", 0, regs.rdx),
        _ => return None,
    };
    let mut fields = String::new();
    crate::audit::field(&mut fields, "action", "install");
    crate::audit::field(&mut fields, "mode", mode);
    if prog != 0 {
        let len = user_bytes(prog, 2).ok().map(|b| u16::from_le_bytes([b[0], b[1]]))?;
        let _ = write!(fields, ",\"insns\":{},\"tsync\":{}", len, flags & FLAG_TSYNC != 0);
    }
    Some(crate::audit::Pending { ev: "seccomp", fields, post: crate::audit::Post::Nothing })
}
