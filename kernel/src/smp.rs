//! (14단계) CPU 여러 개(SMP)
//!
//! 13단계까지는 CPU가 하나라서, 인터럽트만 끄면(cli) 아무도 끼어들 수 없었어요.
//! 이제 CPU가 여러 개라 진짜로 "동시에" 커널에 들어올 수 있어요. 이 파일이 그걸 정리해요.
//!
//! 1. CPU 번호: 각 CPU는 자기만의 GDT를 써요(gdt.rs). `sgdt`로 지금 CPU의 GDT 주소를 읽으면
//!    몇 번째 CPU인지 알 수 있어요. GS 레지스터를 쓰지 않는 이유는, 사용자 프로그램이
//!    GS를 마음대로 바꿀 수 있어서 커널이 믿을 수 없기 때문이에요.
//! 2. 큰 커널 잠금(BKL, Big Kernel Lock): 커널 코드는 한 번에 CPU 하나만 실행해요.
//!    사용자 모드 코드(계산)는 모든 CPU에서 진짜로 동시에 돌아요. 리눅스 2.0이 처음 SMP를
//!    지원할 때 쓴 방법과 같아요. 커널 안의 수많은 "CPU가 하나라서 안전했던" 코드를 한꺼번에 지켜 줘요.
//!    - 사용자 모드에서 커널로 들어올 때(시스템 호출, 인터럽트, 예외) 잡고, 돌아갈 때 풀어요.
//!    - 같은 CPU에서는 여러 번 잡을 수 있어요(깊이를 세요). 인터럽트가 겹쳐 들어와도 괜찮아요.
//!    - 태스크를 바꿀 때(schedule)는 잠금을 쥔 채로 바꾸고, 깊이만 태스크마다 따로 기억해요.
//! 3. TLB 비우기(shootdown): 한 CPU가 페이지 테이블을 바꾸면, 같은 주소 공간을 쓰는 다른 CPU의
//!    TLB(주소 변환 캐시)에 옛 값이 남아 있을 수 있어요. IPI(CPU끼리 보내는 인터럽트)로 비우라고 알려요.
//! 4. AP(나머지 CPU) 깨우기: 부팅할 때는 BSP(0번 CPU)만 돌아요. ACPI 표(MADT)에서 CPU 목록을 읽고,
//!    INIT-SIPI-SIPI 신호를 보내 리얼 모드(16비트)부터 64비트까지 올라오게 해요(trampoline).

use crate::{apic, gdt, memory, serial_println};
use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

pub const MAX_CPUS: usize = 16;

/// CPU끼리 보내는 인터럽트 번호
pub const VECTOR_RESCHED: u8 = 0xf0; // 할 일이 생겼으니 스케줄러를 돌려 봐요
pub const VECTOR_FLUSH: u8 = 0xf1; // TLB를 비워요
pub const VECTOR_LAPIC_TIMER: u8 = 0xef; // AP의 로컬 APIC 타이머
pub const VECTOR_SPURIOUS: u8 = 0xff;

/// 켜진 CPU 수
pub static ONLINE: AtomicUsize = AtomicUsize::new(1);
/// CPU 번호 -> 로컬 APIC ID
static APIC_IDS: [AtomicU32; MAX_CPUS] = [const { AtomicU32::new(0) }; MAX_CPUS];
static CPU_ONLINE: [AtomicBool; MAX_CPUS] = [const { AtomicBool::new(false) }; MAX_CPUS];

pub fn online() -> usize {
    ONLINE.load(Ordering::Relaxed)
}

pub fn is_online(cpu: usize) -> bool {
    cpu == 0 || CPU_ONLINE[cpu].load(Ordering::Acquire)
}

/// 지금 이 코드를 실행하는 CPU의 번호(0부터).
#[inline]
pub fn cpu_id() -> usize {
    gdt::cpu_index()
}

// ---------------------------------------------------------------------------
// 큰 커널 잠금
// ---------------------------------------------------------------------------

/// 잠금을 쥔 CPU 번호 + 1 (0이면 아무도 안 쥠). 부팅할 때는 0번 CPU가 쥐고 시작해요.
static BKL_OWNER: AtomicUsize = AtomicUsize::new(1);
/// CPU마다 몇 겹으로 쥐었는지
static BKL_DEPTH: [AtomicUsize; MAX_CPUS] = {
    let mut d = [const { AtomicUsize::new(0) }; MAX_CPUS];
    d[0] = AtomicUsize::new(1);
    d
};
/// 잠금을 기다린 횟수(통계: 커널 잠금이 얼마나 붐비는지)
pub static BKL_CONTENDED: AtomicU64 = AtomicU64::new(0);
/// CPU끼리 보낸 인터럽트(IPI) 수
pub static IPIS: AtomicU64 = AtomicU64::new(0);

/// 큰 커널 잠금을 잡아요. 같은 CPU가 이미 쥐고 있으면 깊이만 하나 늘려요.
/// 기다리는 동안 다른 CPU가 TLB를 비워 달라고 하면 들어줘요. 그러지 않으면 잠금을 쥔 CPU가
/// "TLB 다 비웠어?" 하고 기다리고, 이쪽은 "잠금 언제 풀어?" 하고 기다려서 둘 다 멈춰요.
pub fn bkl_lock() {
    let me = cpu_id();
    if BKL_OWNER.load(Ordering::Relaxed) == me + 1 {
        BKL_DEPTH[me].fetch_add(1, Ordering::Relaxed);
        return;
    }
    let mut waited = false;
    while BKL_OWNER.compare_exchange_weak(0, me + 1, Ordering::Acquire, Ordering::Relaxed).is_err() {
        waited = true;
        service_flush(me);
        core::hint::spin_loop();
    }
    if waited {
        BKL_CONTENDED.fetch_add(1, Ordering::Relaxed);
    }
    BKL_DEPTH[me].store(1, Ordering::Relaxed);
}

/// 한 겹 풀어요. 마지막 겹이면 잠금을 내놔요.
pub fn bkl_unlock() {
    let me = cpu_id();
    let depth = BKL_DEPTH[me].load(Ordering::Relaxed);
    debug_assert!(depth > 0);
    if depth > 1 {
        BKL_DEPTH[me].store(depth - 1, Ordering::Relaxed);
        return;
    }
    leave(me);
}

/// 사용자 모드로 돌아가거나 쉬러(idle) 갈 때: 몇 겹이든 모두 풀어요.
pub fn bkl_release_all() {
    let me = cpu_id();
    if BKL_OWNER.load(Ordering::Relaxed) == me + 1 {
        leave(me);
    }
}

fn leave(me: usize) {
    // 잠금을 내놓기 전에, 놀고 있는 다른 CPU가 할 일이 있으면 깨워요.
    if online() > 1 && crate::scheduler::take_kick() {
        crate::scheduler::kick_idle_cpus();
    }
    BKL_DEPTH[me].store(0, Ordering::Relaxed);
    BKL_OWNER.store(0, Ordering::Release);
}

/// 태스크를 바꿀 때 쓰는 깊이 읽기/쓰기(잠금 자체는 CPU가 계속 쥐고 있어요).
pub fn bkl_depth() -> usize {
    BKL_DEPTH[cpu_id()].load(Ordering::Relaxed)
}

pub fn bkl_set_depth(depth: usize) {
    let me = cpu_id();
    debug_assert_eq!(BKL_OWNER.load(Ordering::Relaxed), me + 1);
    BKL_DEPTH[me].store(depth, Ordering::Relaxed);
}

pub fn bkl_held() -> bool {
    BKL_OWNER.load(Ordering::Relaxed) == cpu_id() + 1
}

/// 스코프를 벗어나면 저절로 한 겹 푸는 잠금. 인터럽트/시스템 호출 처리 함수 맨 앞에서 써요.
pub struct BklGuard(());

impl Drop for BklGuard {
    fn drop(&mut self) {
        bkl_unlock();
    }
}

#[must_use]
pub fn bkl_enter() -> BklGuard {
    bkl_lock();
    BklGuard(())
}

// ---------------------------------------------------------------------------
// TLB 비우기
// ---------------------------------------------------------------------------

/// CPU마다: 지금 CR3에 올린 L4(주소 공간)
static CUR_L4: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
/// CPU마다: 비워 달라는 요청. 0 = 없음, FLUSH_ALL = 전부, 그 밖 = 그 페이지 주소
static FLUSH_REQ: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
const FLUSH_ALL: u64 = u64::MAX;
pub static SHOOTDOWNS: AtomicU64 = AtomicU64::new(0);

pub fn note_l4(l4: u64) {
    CUR_L4[cpu_id()].store(l4, Ordering::Relaxed);
}

fn service_flush(me: usize) {
    let req = FLUSH_REQ[me].load(Ordering::Acquire);
    if req == 0 {
        return;
    }
    if req == FLUSH_ALL {
        let cr3: u64;
        unsafe {
            asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags));
            asm!("mov cr3, {}", in(reg) cr3, options(nostack, preserves_flags));
        }
    } else {
        unsafe { asm!("invlpg [{}]", in(reg) req, options(nostack, preserves_flags)) };
    }
    FLUSH_REQ[me].store(0, Ordering::Release);
}

/// 주소 공간 `l4`의 페이지 하나(또는 전부)를 바꿨으니, 그 주소 공간을 쓰고 있는 다른 CPU에게 TLB를
/// 비우라고 하고 끝날 때까지 기다려요. 커널 주소(커널 L4)는 모든 주소 공간에 있으니 모든 CPU에게 보내요.
/// 큰 커널 잠금을 쥔 CPU만 부르므로 보내는 쪽은 한 번에 하나예요.
pub fn shootdown(l4: u64, page: Option<u64>) {
    let n = online();
    if n <= 1 {
        return;
    }
    let me = cpu_id();
    let everyone = l4 == memory::kernel_l4();
    let mut sent = 0u32;
    for cpu in 0..MAX_CPUS {
        if cpu == me || !is_online(cpu) {
            continue;
        }
        if !everyone && CUR_L4[cpu].load(Ordering::Relaxed) != l4 {
            continue;
        }
        let req = match page {
            Some(p) if p != 0 && p != FLUSH_ALL => p,
            _ => FLUSH_ALL,
        };
        // 이미 다른 요청이 남아 있으면 전부 비우기로 바꿔요.
        if FLUSH_REQ[cpu].swap(req, Ordering::AcqRel) != 0 {
            FLUSH_REQ[cpu].store(FLUSH_ALL, Ordering::Release);
        }
        IPIS.fetch_add(1, Ordering::Relaxed);
        apic::send_ipi(APIC_IDS[cpu].load(Ordering::Relaxed), VECTOR_FLUSH);
        sent |= 1 << cpu;
    }
    if sent == 0 {
        return;
    }
    SHOOTDOWNS.fetch_add(1, Ordering::Relaxed);
    for cpu in 0..MAX_CPUS {
        if sent & (1 << cpu) != 0 {
            let mut spins = 0u64;
            while FLUSH_REQ[cpu].load(Ordering::Acquire) != 0 {
                // 다른 CPU가 나에게 보낸 요청도 들어줘요(보내는 쪽은 하나지만 혹시 모르니까요).
                service_flush(me);
                core::hint::spin_loop();
                spins += 1;
                if spins == 200_000_000 {
                    serial_println!("[smp] CPU {}가 TLB 비우기에 답하지 않아요", cpu);
                }
            }
        }
    }
}

/// TLB 비우기 IPI 처리 함수. 잠금을 잡지 않아요(보낸 CPU가 잠금을 쥔 채 기다리니까요).
pub extern "x86-interrupt" fn flush_handler(_frame: crate::interrupts::InterruptStackFrame) {
    service_flush(cpu_id());
    apic::eoi();
}

pub extern "x86-interrupt" fn spurious_handler(_frame: crate::interrupts::InterruptStackFrame) {}

/// 패닉: 다른 CPU를 모두 멈춰요(NMI라서 인터럽트를 꺼 둔 CPU도 받아요).
pub fn halt_others() {
    if online() > 1 {
        apic::send_nmi_all_but_self();
    }
}

/// 다른 CPU에게 "스케줄러를 돌려 봐" 하고 알려요.
pub fn resched(cpu: usize) {
    if cpu != cpu_id() && is_online(cpu) {
        IPIS.fetch_add(1, Ordering::Relaxed);
        apic::send_ipi(APIC_IDS[cpu].load(Ordering::Relaxed), VECTOR_RESCHED);
    }
}

// ---------------------------------------------------------------------------
// AP 깨우기
// ---------------------------------------------------------------------------

// 16비트 리얼 모드 -> 32비트 보호 모드 -> 64비트 롱 모드로 올라가는 코드.
// 이 바이트들을 1 MiB 아래 물리 페이지에 복사해서 AP가 거기서 시작하게 해요.
// 복사한 뒤 뒤쪽의 칸(주소, 스택 등)을 채워 넣어요.
global_asm!(
    ".section .text.ap_trampoline, \"ax\"",
    ".global ap_tramp_start",
    ".global ap_tramp_end",
    ".code16",
    "ap_tramp_start:",
    "cli",
    "cld",
    "movw %cs, %ax",
    "movw %ax, %ds",
    "xorl %ebx, %ebx",
    "movw %ax, %bx",
    "shll $4, %ebx",                        // ebx = 이 페이지의 물리 주소
    "lgdtl (ap_gdtr - ap_tramp_start)",
    "movl %cr0, %eax",
    "orl $1, %eax",
    "movl %eax, %cr0",                      // 보호 모드 켜기
    "ljmpl *(ap_far32 - ap_tramp_start)",
    ".code32",
    "ap_pm32:",
    "movw $0x10, %ax",
    "movw %ax, %ds",
    "movw %ax, %es",
    "movw %ax, %ss",
    "movl %cr4, %eax",
    "orl $0x20, %eax",                      // PAE
    "movl %eax, %cr4",
    "movl (ap_cr3 - ap_tramp_start)(%ebx), %eax",
    "movl %eax, %cr3",
    "movl $0xC0000080, %ecx",               // EFER
    "rdmsr",
    "orl $0x901, %eax",                     // LME(롱 모드) + NXE(실행 금지 비트) + SCE(syscall)
    "wrmsr",
    "movl %cr0, %eax",
    "orl $0x80010001, %eax",                // PG(페이징) + WP(커널도 읽기 전용 지킴) + PE
    "movl %eax, %cr0",
    "ljmpl *(ap_far64 - ap_tramp_start)(%ebx)",
    ".code64",
    "ap_lm64:",
    "movl %ebx, %ebx",
    "movq (ap_stack - ap_tramp_start)(%rbx), %rsp",
    "movq (ap_arg - ap_tramp_start)(%rbx), %rdi",
    "movq (ap_entry - ap_tramp_start)(%rbx), %rax",
    "call *%rax",
    "ud2",
    ".balign 8",
    "ap_gdt:",
    ".quad 0",
    ".quad 0x00cf9a000000ffff",             // 0x08: 32비트 코드
    ".quad 0x00cf92000000ffff",             // 0x10: 데이터
    ".quad 0x00af9a000000ffff",             // 0x18: 64비트 코드
    ".global ap_gdtr",
    "ap_gdtr:",
    ".word 31",
    ".long 0",
    ".global ap_far32",
    "ap_far32:",
    ".long 0",
    ".word 0x08",
    ".global ap_far64",
    "ap_far64:",
    ".long 0",
    ".word 0x18",
    ".balign 8",
    ".global ap_cr3",
    "ap_cr3: .quad 0",
    ".global ap_stack",
    "ap_stack: .quad 0",
    ".global ap_entry",
    "ap_entry: .quad 0",
    ".global ap_arg",
    "ap_arg: .quad 0",
    ".global ap_gdt",
    ".global ap_pm32",
    ".global ap_lm64",
    "ap_tramp_end:",
    ".code64",
    ".text",
    options(att_syntax),
);

unsafe extern "C" {
    static ap_tramp_start: u8;
    static ap_tramp_end: u8;
    static ap_gdt: u8;
    static ap_gdtr: u8;
    static ap_far32: u8;
    static ap_far64: u8;
    static ap_pm32: u8;
    static ap_lm64: u8;
    static ap_cr3: u8;
    static ap_stack: u8;
    static ap_entry: u8;
    static ap_arg: u8;
}

fn sym_offset(sym: *const u8) -> u64 {
    sym as u64 - (&raw const ap_tramp_start) as u64
}

/// AP가 64비트로 올라와서 처음 부르는 Rust 함수.
extern "C" fn ap_main(cpu: usize) -> ! {
    crate::interrupts::load_idt();
    gdt::init_cpu(cpu);
    crate::task::enable_sse();
    crate::linux::init_cpu();
    crate::security::enable_cpu_features();
    unsafe { memory::switch_l4(memory::kernel_l4()) };
    apic::enable_local(false);
    bkl_lock();
    crate::scheduler::add_idle_cpu(cpu);
    CPU_ONLINE[cpu].store(true, Ordering::Release);
    ONLINE.fetch_add(1, Ordering::AcqRel);
    serial_println!("[smp] CPU {} (APIC ID {}) 켜짐", cpu, apic::id());
    apic::start_timer();
    crate::scheduler::idle_loop()
}

pub static AP_RESULT: AtomicUsize = AtomicUsize::new(0);

/// 0번 CPU에서 불러요: ACPI 표에 있는 나머지 CPU를 하나씩 깨워요. 켜진 CPU 수를 돌려줘요.
pub fn start_aps(memory_map: &[bootloader_api::info::MemoryRegion], rsdp: Option<u64>, max: usize) -> usize {
    APIC_IDS[0].store(apic::id(), Ordering::Relaxed);
    note_l4(memory::current_l4());
    let Some(rsdp) = rsdp else {
        serial_println!("[smp] ACPI RSDP가 없어요. CPU 하나로 돌아요");
        return 1;
    };
    let ids = match apic::madt_cpus(rsdp) {
        Ok(ids) => ids,
        Err(e) => {
            serial_println!("[smp] ACPI MADT를 읽지 못했어요({}). CPU 하나로 돌아요", e);
            return 1;
        }
    };
    serial_println!("[smp] ACPI MADT: 로컬 APIC {:?}, 나는 {}", ids.as_slice(), apic::id());
    // 트램펄린을 둘 1 MiB 아래의 빈 페이지(메모리 지도에서 Usable인 곳)를 찾아요.
    use bootloader_api::info::MemoryRegionKind;
    let page = (0x1000u64..0x9f000).step_by(0x1000).find(|&p| {
        memory_map.iter().any(|r| r.kind == MemoryRegionKind::Usable && r.start <= p && p + 0x1000 <= r.end)
    });
    let Some(page) = page else {
        serial_println!("[smp] 1 MiB 아래에 빈 페이지가 없어서 다른 CPU를 깨울 수 없어요");
        return 1;
    };
    let size = (&raw const ap_tramp_end) as u64 - (&raw const ap_tramp_start) as u64;
    assert!(size <= 0x1000);
    // AP용 임시 주소 공간: 커널 쪽은 그대로, 트램펄린 페이지는 물리 주소 = 가상 주소로 매핑.
    let Some(temp_l4) = memory::new_address_space() else { return 1 };
    assert!(temp_l4 < 0x1_0000_0000, "AP page table must be below 4 GiB");
    memory::map(temp_l4, page, page, memory::WRITABLE).expect("trampoline map");

    let base = memory::phys_to_virt(page);
    let patch = |sym: *const u8, value: u64, bytes: usize| unsafe {
        let at = (base + sym_offset(sym)) as *mut u8;
        core::ptr::copy_nonoverlapping(value.to_le_bytes().as_ptr(), at, bytes);
    };
    let mut started = 1;
    for &apic_id in ids.iter() {
        if apic_id == apic::id() || started >= max.min(MAX_CPUS) {
            continue;
        }
        let cpu = started;
        let Some(stack) = crate::kstack::KernelStack::new() else { break };
        let top = stack.top() & !0xf;
        core::mem::forget(stack); // 이 CPU의 idle 스택으로 영원히 써요.
        unsafe {
            core::ptr::copy_nonoverlapping(&raw const ap_tramp_start, base as *mut u8, size as usize);
        }
        patch(&raw const ap_gdtr, 0, 0); // 자리 확인용(아무것도 안 바꿔요)
        unsafe {
            let at = (base + sym_offset(&raw const ap_gdtr) + 2) as *mut u32;
            at.write_unaligned((page + sym_offset(&raw const ap_gdt)) as u32);
        }
        patch(&raw const ap_far32, page + sym_offset(&raw const ap_pm32), 4);
        patch(&raw const ap_far64, page + sym_offset(&raw const ap_lm64), 4);
        patch(&raw const ap_cr3, temp_l4, 8);
        patch(&raw const ap_stack, top, 8);
        patch(&raw const ap_entry, ap_main as *const () as u64, 8);
        patch(&raw const ap_arg, cpu as u64, 8);
        APIC_IDS[cpu].store(apic_id, Ordering::Relaxed);

        // INIT, 10 ms 쉬고, SIPI 두 번(인텔 설명서의 순서).
        apic::send_init(apic_id);
        wait_ms(10);
        for _ in 0..2 {
            if CPU_ONLINE[cpu].load(Ordering::Acquire) {
                break;
            }
            apic::send_sipi(apic_id, (page >> 12) as u8);
            wait_ms(2);
        }
        // AP는 0번 CPU가 쥔 큰 커널 잠금을 기다려야 해요. 잠깐 내놓고 기다려요.
        let depth = bkl_depth();
        bkl_release_all();
        let mut ok = false;
        for _ in 0..1000 {
            if CPU_ONLINE[cpu].load(Ordering::Acquire) {
                ok = true;
                break;
            }
            spin_us(1000);
        }
        bkl_lock();
        bkl_set_depth(depth);
        if ok {
            started += 1;
        } else {
            serial_println!("[smp] APIC ID {} CPU가 깨어나지 않았어요", apic_id);
        }
    }
    started
}

fn wait_ms(ms: u64) {
    spin_us(ms * 1000);
}

/// TSC로 잰 바쁜 기다림(타이머 인터럽트 없이도 돼요).
fn spin_us(us: u64) {
    let start = crate::net::rdtsc();
    while crate::net::tsc_to_us(crate::net::rdtsc() - start) < us {
        core::hint::spin_loop();
    }
}
