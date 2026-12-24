//! (48단계) CPU 예외를 진짜 시그널로 바꿔요.
//!
//! 47단계까지는 사용자 프로그램이 잘못된 메모리를 건드리거나 0으로 나누면 커널이 그 자리에서 끝냈어요.
//! 리눅스 프로그램 가운데는 이 시그널을 받아서 쓰는 것이 있어요(스택 넘침을 알려 주는 Rust·Go, 쓰레기 모으기에
//! mprotect를 쓰는 언어 실행기, 디버거 ...). 이제 siginfo(까닭과 주소)를 채워 처리 함수를 부르고, 처리 함수가
//! 돌아가면 그 명령을 다시 실행해요. 처리 함수가 없으면 예전처럼 화면에 까닭을 남기고 끝나요.
//!
//!   #DE 0으로 나누기 → SIGFPE         #UD 모르는 명령 → SIGILL        #BP int3, #DB 한 명령씩 → SIGTRAP
//!   #GP 금지된 일 → SIGSEGV           #PF 페이지 폴트 → SIGSEGV(파일 끝 뒤의 공유 매핑은 SIGBUS)
//!   #SS #NP #TS 세그먼트 → SIGBUS     #AC 안 맞는 주소 → SIGBUS       #MF #XM 부동소수점 → SIGFPE
//!
//! 예전에는 IDT 칸이 없던 예외(#DB, #SS, #NP, #AC, #MF, #XM)도 이제 제 이름과 제 시그널로 처리해요.
//!
//! #DB만 따로 스택(IST 2번)을 써요. 이 예외는 커널이 막을 수 없는 순간(syscall 입구에서 아직 사용자 스택일 때)에도
//! 올 수 있는 종류라서요. 사용자 모드에서 온 것이면 입구가 바로 그 태스크의 커널 스택으로 옮겨요(거기서 잠들 수
//! 있어야 하니까요). gdt.rs의 FMASK와 인터럽트 게이트가 TF를 끄니 커널 안에서는 원래 오지 않아요.

use crate::memory::{self, NO_EXECUTE, USER_END, USER_START, WRITABLE};
use crate::scheduler;
use crate::signal::SI_KERNEL;
use crate::syscall::Registers;
use crate::task::SigInfo;
use crate::{console, println, process, serial_println};
use core::arch::{asm, global_asm};
use core::fmt;

const DE: u64 = 0;
const DB: u64 = 1;
const BP: u64 = 3;
const UD: u64 = 6;
const TS: u64 = 10;
const NP: u64 = 11;
const SS: u64 = 12;
const GP: u64 = 13;
const PF: u64 = 14;
const MF: u64 = 16;
const AC: u64 = 17;
const XM: u64 = 19;

const SIGILL: u64 = 4;
const SIGTRAP: u64 = 5;
const SIGBUS: u64 = 7;
const SIGFPE: u64 = 8;
const SIGSEGV: u64 = 11;
const SIGSYS: u64 = 31;

const ILL_ILLOPN: i32 = 2;
const TRAP_BRKPT: i32 = 1;
const TRAP_TRACE: i32 = 2;
const TRAP_HWBKPT: i32 = 4;
const BUS_ADRALN: i32 = 1;
const BUS_ADRERR: i32 = 2;
const FPE_INTDIV: i32 = 1;
const FPE_FLTDIV: i32 = 3;
const FPE_FLTOVF: i32 = 4;
const FPE_FLTUND: i32 = 5;
const FPE_FLTRES: i32 = 6;
const FPE_FLTINV: i32 = 7;
const SEGV_MAPERR: i32 = 1;
const SEGV_ACCERR: i32 = 2;

/// 마지막으로 받은 예외. 시그널 프레임(ucontext)의 trapno, err, cr2 칸에 그대로 보여 줘요(리눅스와 같아요).
#[derive(Clone, Copy, Default)]
pub struct Fault {
    pub trapno: u64,
    pub err: u64,
    pub cr2: u64,
}

// 입구들. syscall_entry와 같은 모양(syscall::Registers)으로 쌓아서 signal::deliver가 rip/rsp를 바꿀 수 있어요.
// CPU가 에러 코드를 쌓는 예외는 그 칸이 마침 rax 자리예요: 맞바꾸면 rax는 제자리에, 에러 코드는 rax에 남아요.
global_asm!(
    r#"
.macro FERROX_PUSH_REST
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
.endm
.macro FERROX_TRAP name vector
.global \name
\name:
    push rax
    FERROX_PUSH_REST
    xor esi, esi
    mov edx, \vector
    jmp ferrox_trap_common
.endm
.macro FERROX_TRAP_ERR name vector
.global \name
\name:
    xchg [rsp], rax
    FERROX_PUSH_REST
    mov rsi, rax
    mov edx, \vector
    jmp ferrox_trap_common
.endm
    FERROX_TRAP trap_de 0
    FERROX_TRAP trap_bp 3
    FERROX_TRAP trap_ud 6
    FERROX_TRAP_ERR trap_ts 10
    FERROX_TRAP_ERR trap_np 11
    FERROX_TRAP_ERR trap_ss 12
    FERROX_TRAP_ERR trap_gp 13
    FERROX_TRAP_ERR trap_pf 14
    FERROX_TRAP trap_mf 16
    FERROX_TRAP_ERR trap_ac 17
    FERROX_TRAP trap_xm 19

# 1번 #DB: IST 2번 스택으로 들어와요. [rsp] = rip, cs, rflags, rsp, ss
.global trap_db
trap_db:
    test byte ptr [rsp + 8], 3
    jz 2f
    push rax
    mov rax, rsp
    swapgs
    mov rsp, gs:[16]
    swapgs
    push qword ptr [rax + 40]
    push qword ptr [rax + 32]
    push qword ptr [rax + 24]
    push qword ptr [rax + 16]
    push qword ptr [rax + 8]
    push qword ptr [rax]
    FERROX_PUSH_REST
    xor esi, esi
    mov edx, 1
    jmp ferrox_trap_common
2:
    push rax
    push rcx
    push rdx
    push rsi
    push rdi
    push r8
    push r9
    push r10
    push r11
    cld
    lea rdi, [rsp + 9 * 8 + 16]
    call {kernel_debug}
    pop r11
    pop r10
    pop r9
    pop r8
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rax
    iretq

ferrox_trap_common:
    cld
    mov rdi, rsp
    call {handler}
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
    iretq
"#,
    handler = sym trap_handler,
    kernel_debug = sym kernel_debug,
);

unsafe extern "C" {
    fn trap_de();
    fn trap_db();
    fn trap_bp();
    fn trap_ud();
    fn trap_ts();
    fn trap_np();
    fn trap_ss();
    fn trap_gp();
    fn trap_pf();
    fn trap_mf();
    fn trap_ac();
    fn trap_xm();
}

/// IDT에 넣을 것: (번호, 입구, IST 번호, DPL). int3만 사용자 프로그램이 직접 부를 수 있어요(DPL 3).
pub fn entries() -> [(usize, u64, u8, u16); 12] {
    let e = |n: u64, f: unsafe extern "C" fn(), ist: u8, dpl: u16| (n as usize, f as *const () as u64, ist, dpl);
    [
        e(DE, trap_de, 0, 0),
        e(DB, trap_db, crate::gdt::DEBUG_IST, 0),
        e(BP, trap_bp, 0, 3),
        e(UD, trap_ud, 0, 0),
        e(TS, trap_ts, 0, 0),
        e(NP, trap_np, 0, 0),
        e(SS, trap_ss, 0, 0),
        e(GP, trap_gp, 0, 0),
        e(PF, trap_pf, 0, 0),
        e(MF, trap_mf, 0, 0),
        e(AC, trap_ac, 0, 0),
        e(XM, trap_xm, 0, 0),
    ]
}

/// 로그에 찍는 모양: 예전 InterruptStackFrame과 같아요.
struct Frame<'a>(&'a Registers);

impl fmt::Debug for Frame<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "rip={:#x} rsp={:#x} flags={:#x}", self.0.rip, self.0.rsp, self.0.rflags)
    }
}

pub fn read_cr2() -> u64 {
    let address: u64;
    unsafe { asm!("mov {}, cr2", out(reg) address, options(nomem, nostack, preserves_flags)) };
    address
}

/// 까닭(DR6)을 읽고 다음을 위해 지워요. CPU는 스스로 지우지 않아요.
fn take_dr6() -> u64 {
    let v: u64;
    unsafe {
        asm!("mov {}, dr6", out(reg) v, options(nomem, nostack, preserves_flags));
        asm!("mov dr6, {}", in(reg) 0xffff_0ff0u64, options(nomem, nostack, preserves_flags));
    }
    v
}

/// 커널 안에서 난 #DB. 올 길이 없지만(위 설명), 왔다면 디버그 레지스터와 TF를 끄고 하던 일을 계속해요.
/// 작은 비상 스택에서 도니 글자를 찍지 않아요.
extern "C" fn kernel_debug(rflags: &mut u64) {
    take_dr6();
    unsafe { asm!("mov dr7, {}", in(reg) 0x400u64, options(nomem, nostack, preserves_flags)) };
    *rflags &= !0x100;
}

/// 사용자 코드의 rip 자리에 있는 첫 바이트를 봐요(어떤 명령이었는지 설명하려고요).
/// 그 페이지가 사용자 페이지로 매핑돼 있을 때만 읽어요.
fn user_byte_at(address: u64) -> Option<u8> {
    let t = memory::translate(memory::current_l4(), address)?;
    t.user.then(|| unsafe { *(memory::phys_to_virt(t.physical) as *const u8) })
}

/// 부동소수점 예외의 까닭. 켜진 예외 비트에서 막아 둔(mask) 것을 뺀 나머지예요.
fn fpe_code(raised: u32) -> i32 {
    if raised & 0x01 != 0 {
        FPE_FLTINV
    } else if raised & 0x04 != 0 {
        FPE_FLTDIV
    } else if raised & 0x08 != 0 {
        FPE_FLTOVF
    } else if raised & 0x12 != 0 {
        FPE_FLTUND
    } else if raised & 0x20 != 0 {
        FPE_FLTRES
    } else {
        SI_KERNEL
    }
}

fn x87_raised() -> u32 {
    let (mut cw, mut sw) = (0u16, 0u16);
    unsafe {
        asm!("fnstcw [{}]", in(reg) &mut cw, options(nostack, preserves_flags));
        asm!("fnstsw [{}]", in(reg) &mut sw, options(nostack, preserves_flags));
    }
    (sw & !cw & 0x3f) as u32
}

fn sse_raised() -> u32 {
    let mut m = 0u32;
    unsafe { asm!("stmxcsr [{}]", in(reg) &mut m, options(nostack, preserves_flags)) };
    m & !(m >> 7) & 0x3f
}

/// 모든 예외가 여기로 와요(인터럽트는 꺼져 있어요). 돌아가면 regs의 자리에서 계속해요.
extern "C" fn trap_handler(regs: &mut Registers, code: u64, vector: u64) {
    // CR2는 다음 페이지 폴트가 덮어쓰니 무엇보다 먼저 읽어요.
    let cr2 = if vector == PF { read_cr2() } else { 0 };
    if regs.cs & 3 != 3 {
        return in_kernel(regs, code, vector, cr2);
    }
    let site = if vector == PF { crate::smp::SITE_FAULT } else { crate::smp::SITE_EXCEPTION };
    // (14단계) 다른 CPU가 커널 안에 있으면 기다려요(페이지 테이블은 한 번에 한 CPU만 고쳐요).
    let _bkl = crate::smp::bkl_enter_at(site);
    if vector == PF && fixed(cr2, code) {
        return;
    }
    let rip = regs.rip;
    let at = |code| SigInfo { code, addr: rip, ..Default::default() };
    let kernel_sent = SigInfo { code: SI_KERNEL, ..Default::default() };
    match vector {
        DE => raise(regs, SIGFPE, at(FPE_INTDIV), Fault { trapno: DE, err: 0, cr2 }, "divide by zero"),
        UD => raise(regs, SIGILL, at(ILL_ILLOPN), Fault { trapno: UD, err: 0, cr2 }, "invalid instruction"),
        BP => raise(regs, SIGTRAP, kernel_sent, Fault { trapno: BP, err: 0, cr2 }, "breakpoint (int3)"),
        DB => {
            let dr6 = take_dr6();
            // ptrace가 한 명령씩 보는 중이면 추적자가 받아요.
            if dr6 & 0x4000 != 0 && crate::ptrace::on_debug(regs) {
                crate::signal::deliver(regs, None);
                return;
            }
            let why = if dr6 & 0x4000 != 0 {
                TRAP_TRACE
            } else if dr6 & 0xf != 0 {
                TRAP_HWBKPT
            } else {
                TRAP_BRKPT // icebp(0xf1)
            };
            raise(regs, SIGTRAP, at(why), Fault { trapno: DB, err: 0, cr2 }, "debug trap");
        }
        TS | NP | SS => raise(regs, SIGBUS, kernel_sent, Fault { trapno: vector, err: code, cr2 }, "bad segment or stack address"),
        AC => raise(regs, SIGBUS, SigInfo { code: BUS_ADRALN, ..Default::default() }, Fault { trapno: AC, err: code, cr2 }, "misaligned memory access"),
        MF => raise(regs, SIGFPE, at(fpe_code(x87_raised())), Fault { trapno: MF, err: 0, cr2 }, "floating point error"),
        XM => raise(regs, SIGFPE, at(fpe_code(sse_raised())), Fault { trapno: XM, err: 0, cr2 }, "floating point error"),
        PF => page_fault(regs, cr2, code),
        // 13번: 권한이나 세그먼트 규칙을 어기면 와요(사용자 모드에서 cli, hlt, in/out 같은 "특권 명령" ...).
        _ => {
            let what = match user_byte_at(regs.rip) {
                Some(0xfa) => "privileged instruction (cli)",
                Some(0xf4) => "privileged instruction (hlt)",
                Some(0xe4..=0xe7) | Some(0xec..=0xef) => "privileged instruction (port I/O)",
                Some(0x0f) => "privileged instruction",
                _ => "general protection fault",
            };
            raise(regs, SIGSEGV, kernel_sent, Fault { trapno: GP, err: code, cr2 }, what);
        }
    }
}

/// 커널 코드가 낸 예외는 버그예요. 부팅 때 일부러 하는 int3만 빼고 멈춰요.
fn in_kernel(regs: &mut Registers, code: u64, vector: u64, cr2: u64) {
    if vector == PF && lent_page(cr2, code) {
        return;
    }
    let frame = Frame(regs);
    match vector {
        BP => {
            println!("[exception] BREAKPOINT caught at {:#x}, continuing", regs.rip);
            serial_println!("[예외] 중단점(int3)을 잡았어요: {:?}", frame);
            return;
        }
        PF => {
            let action = if code & 16 != 0 { "execute" } else if code & 2 != 0 { "write" } else { "read" };
            let present = if code & 1 != 0 { "protection violation" } else { "page not mapped" };
            panic!("PAGE FAULT at {:#x} ({}, {})\n{:?}", cr2, action, present, frame);
        }
        GP => panic!("GENERAL PROTECTION FAULT code={:#x}\n{:?}", code, frame),
        DE => panic!("DIVIDE ERROR\n{:?}", frame),
        UD => panic!("INVALID OPCODE\n{:?}", frame),
        _ => panic!("CPU EXCEPTION {} code={:#x}\n{:?}", vector, code, frame),
    }
}

/// (46단계) 시스템 호출이 빌려 간 사용자 버퍼에서 난 폴트예요. 빌릴 때 확인했어도, 커널이 자는 사이에 같은 프로세스의
/// 다른 스레드가 그 페이지를 바꿀 수 있어요. true면 같은 명령을 다시 실행하면 돼요.
///  - fork: 페이지가 copy-on-write가 됐어요. 사용자 코드가 쓴 것처럼 복사해 줘요.
///  - munmap, mprotect: 쓸 곳이 없어졌어요. 커널이 하던 일을 마치게 빈 페이지를 끼우고, 프로세스는 끝내요.
///
/// 커널은 이런 폴트가 난 채로 아무 락이나 쥐고 있을 수 있어서, 여기서는 자거나 메모리를 기다리지 않아요.
fn lent_page(address: u64, code: u64) -> bool {
    let (write, exec) = (code & 2 != 0, code & 16 != 0);
    if exec || !(USER_START..USER_END).contains(&address) || crate::lock::holds_scheduler() {
        return false;
    }
    if !scheduler::with_current(|t| t.is_user() && t.state != crate::task::State::Finished) {
        return false;
    }
    let _bkl = crate::smp::bkl_enter_at(crate::smp::SITE_USERMEM);
    let l4 = memory::current_l4();
    if memory::access_allowed(l4, address, write, false) {
        unsafe { asm!("invlpg [{}]", in(reg) address, options(nostack, preserves_flags)) };
        return true;
    }
    if code & 3 == 3 && memory::break_cow(l4, address) == Some(true) {
        return true;
    }
    if code & 1 == 0 && crate::vm::fault_in_now(address, write) {
        return true;
    }
    let page = address & !(memory::PAGE_SIZE - 1);
    let Some(frame) = memory::alloc_zeroed_frame() else { return false };
    crate::vm::unmap_range(l4, page, page + memory::PAGE_SIZE);
    if memory::map(l4, page, frame, memory::USER | WRITABLE | NO_EXECUTE).is_err() {
        memory::free_frame(frame);
        return false;
    }
    let id = scheduler::current_id();
    serial_println!("[kernel] #{} 시스템 호출 중에 버퍼 {:#x}가 사라졌어요: 끝내요", id, address);
    let _ = scheduler::signal(id as i64, scheduler::SIGKILL);
    true
}

/// 진짜 잘못이 아닌 페이지 폴트를 고쳐요. true면 같은 명령을 다시 실행하면 돼요.
///
/// 에러 코드: 비트 0 = 매핑은 있지만 권한 위반(0이면 매핑 없음), 비트 1 = 쓰기, 비트 2 = 사용자 모드,
/// 비트 4 = 명령을 가져오다가(실행 금지 페이지를 실행)
fn fixed(address: u64, code: u64) -> bool {
    let user_address = (USER_START..USER_END).contains(&address);
    let (write, exec) = (code & 2 != 0, code & 16 != 0);
    // (14단계) 다른 CPU가 이미 이 페이지를 고쳐 놨는데(COW 복사 등) 내 TLB에 옛 값이 남아서 난 폴트면,
    // TLB만 비우고 다시 해 보면 돼요.
    if user_address && memory::access_allowed(memory::current_l4(), address, write, exec) {
        unsafe { asm!("invlpg [{}]", in(reg) address, options(nostack, preserves_flags)) };
        return true;
    }
    // (8단계) 사용자 페이지에 "쓰기"를 하다가 권한 위반(비트 0과 1)이 났고, 그 페이지가 fork 뒤
    // 나눠 쓰는(copy-on-write) 페이지라면 잘못이 아니에요. 지금 복사해 주고 그냥 돌아가면,
    // CPU가 같은 명령을 다시 실행하고 이번에는 잘 써져요.
    if code & 3 == 3 && user_address && crate::vm::break_cow(memory::current_l4(), address) {
        return true;
    }
    // (11단계) 아직 안 붙인 페이지(스택이 자라는 곳, brk/mmap으로 받은 곳)를 처음 건드렸어요.
    // 그 구역에 맞는 권한으로 새 페이지를 붙이고 돌아가면 CPU가 같은 명령을 다시 실행해요.
    code & 1 == 0 && crate::vm::fault_in(address, write, exec)
}

/// 14번: 진짜로 잘못된 접근. 까닭과 주소를 시그널에 담아요.
fn page_fault(regs: &mut Registers, address: u64, code: u64) {
    use core::fmt::Write;
    let (write, exec) = (code & 2 != 0, code & 16 != 0);
    let action = if exec { "execute" } else if write { "write" } else { "read" };
    let user_address = (USER_START..USER_END).contains(&address);
    let mut text = console::PanelText::new();
    let _ = if !user_address {
        if address < 0x1000 {
            write!(text, "null pointer {} at {:#x}", action, address)
        } else {
            write!(text, "tried to {} kernel memory at {:#x}", action, address)
        }
    } else if (process::USER_STACK_GUARD..process::USER_STACK_GUARD + memory::PAGE_SIZE).contains(&address) {
        write!(text, "stack overflow (hit guard page {:#x})", address)
    } else if code & 1 != 0 {
        write!(text, "{} not allowed at {:#x}", action, address)
    } else {
        write!(text, "{} of unmapped memory at {:#x}", action, address)
    };
    let region = scheduler::with_current(|t| {
        let mm = t.user.as_ref()?.mm();
        mm.regions.iter().find(|r| r.start <= address && address < r.end).map(|r| (r.flags, r.kind))
    });
    let (sig, why) = match region {
        // 커널 주소는 그 자리에 무엇이 있는지 알려 주지 않아요. 늘 "매핑 없음"이에요.
        _ if !user_address => (SIGSEGV, SEGV_MAPERR),
        Some((flags, kind)) => {
            let allowed = flags != 0 && (!write || flags & WRITABLE != 0) && (!exec || flags & NO_EXECUTE == 0);
            // 공유 파일 매핑은 mmap할 때 파일 끝까지만 붙여요. 허락된 접근인데 페이지가 없으면 파일 끝 뒤예요.
            if kind.is_shared() && allowed && code & 1 == 0 { (SIGBUS, BUS_ADRERR) } else { (SIGSEGV, SEGV_ACCERR) }
        }
        None if code & 1 != 0 => (SIGSEGV, SEGV_ACCERR),
        None => (SIGSEGV, SEGV_MAPERR),
    };
    let err = if user_address { code } else { code | 1 };
    raise(regs, sig, SigInfo { code: why, addr: address, ..Default::default() }, Fault { trapno: PF, err, cr2: address }, text.as_str());
}

/// 지금 스레드에 시그널을 보내고 처리 함수로 돌려요. 처리 함수가 없거나(기본 동작) 막아 두었으면 끝나요:
/// 화면에 빨간 글씨로 까닭을 남기고, 이 함수는 돌아가지 않아요.
fn raise(regs: &mut Registers, sig: u64, info: SigInfo, fault: Fault, what: &str) {
    let (dies, id, name) = scheduler::with_current(|t| {
        t.x.fault = fault;
        let handled = t.sigactions[sig as usize].handler > 1 && t.sigmask & scheduler::sig_bit(sig) == 0;
        // 추적자가 있으면 시그널을 먼저 보고 버릴 수도 있어요. 아직 끝난 게 아니에요.
        let dies = !handled && t.x.trace.tracer_pid() == 0;
        (dies, t.id, dies.then(|| t.name.clone()))
    });
    if dies {
        // 일부러 자꾸 죽는 프로그램이 화면과 로그를 채우지 못하게 1초에 50번까지만 적어요.
        static LIMIT: crate::serial::LogLimit = crate::serial::LogLimit::new();
        if LIMIT.allow_up_to(50) {
            let name = name.unwrap_or_default();
            console::kernel_message(format_args!("process #{} {} killed: {}", id, name, what));
            serial_println!("[kernel] #{} {} 강제 종료: {} ({:?})", id, name, what, Frame(regs));
        }
    }
    scheduler::force_signal(sig, info);
    crate::signal::deliver(regs, None);
}

/// 기다리는 시그널 가운데 먼저 처리할 것. 지금 명령이 스스로 일으킨 것(예외)이 먼저예요. 다른 시그널의 처리 함수가
/// 끼어들면 예외 프레임의 rip이 엉뚱한 곳을 가리키게 되거든요(리눅스의 dequeue_synchronous_signal).
pub fn first_ready(t: &crate::task::Task, ready: u64) -> u64 {
    [SIGSEGV, SIGBUS, SIGILL, SIGTRAP, SIGFPE, SIGSYS]
        .into_iter()
        .find(|s| ready & scheduler::sig_bit(*s) != 0 && t.siginfo[*s as usize].code > 0)
        .unwrap_or(ready.trailing_zeros() as u64 + 1)
}
