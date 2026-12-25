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

use crate::lock::irq_off;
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
pub static APIC_IDS: [AtomicU32; MAX_CPUS] = [const { AtomicU32::new(0) }; MAX_CPUS];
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
/// (54단계) 지금 큰 커널 잠금을 기다리는 CPU 수
static BKL_WAITERS: AtomicUsize = AtomicUsize::new(0);
/// (54단계) bkl_yield가 상대를 기다리며 도는 바퀴 수의 한도. 기다리는 CPU가 (VM이라) 잠깐 안 돌고 있을 수도 있어서요.
const GIVE_WAY: usize = 1000;
/// 잠금을 기다린 횟수(통계: 커널 잠금이 얼마나 붐비는지)
pub static BKL_CONTENDED: AtomicU64 = AtomicU64::new(0);
/// CPU끼리 보낸 인터럽트(IPI) 수
pub static IPIS: AtomicU64 = AtomicU64::new(0);
/// (15단계) lockstat에 함께 보이는 큰 커널 잠금의 통계 칸
pub static BKL_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("BKL", 0);

/// (15단계) 큰 커널 잠금을 "어디서" 잡으려다 기다렸는지 세요. 무엇부터 잠금 밖으로 빼낼지 정하려고요.
/// 0..SITE_COUNT: 아래 SITE_* 번호, 리눅스 시스템 호출은 SITE_LINUX + 호출 번호.
pub const SITE_INT80: usize = 0;
pub const SITE_FAULT: usize = 1;
pub const SITE_EXCEPTION: usize = 2;
pub const SITE_TIMER: usize = 3;
pub const SITE_LAPIC: usize = 4;
pub const SITE_RESCHED: usize = 5;
pub const SITE_NIC: usize = 6;
pub const SITE_KEYBOARD: usize = 7;
pub const SITE_SWITCH: usize = 8; // 잠들었다 깨어난 태스크가 다시 잡을 때
pub const SITE_KERNEL: usize = 9; // 커널 태스크, 부팅
pub const SITE_USERMEM: usize = 10; // 사용자 메모리를 붙이거나 COW를 깰 때
pub const SITE_SIGNAL: usize = 11; // 시그널 전달
pub const SITE_OTHER: usize = 12;
pub const SITE_LINUX: usize = 16;
pub const SITE_COUNT: usize = SITE_LINUX + 512;
/// 자리마다: (기다린 횟수, 기다리며 돈 바퀴 수)
static SITE_WAITS: [AtomicU64; SITE_COUNT] = [const { AtomicU64::new(0) }; SITE_COUNT];
static SITE_SPINS: [AtomicU64; SITE_COUNT] = [const { AtomicU64::new(0) }; SITE_COUNT];
/// 자리마다 잡은 횟수
static SITE_TAKES: [AtomicU64; SITE_COUNT] = [const { AtomicU64::new(0) }; SITE_COUNT];

/// (자리 번호, 잡은 횟수, 기다린 횟수, 돈 바퀴 수) 중 잡은 적이 있는 것만
pub fn bkl_sites() -> alloc::vec::Vec<(usize, u64, u64, u64)> {
    (0..SITE_COUNT)
        .map(|i| (i, SITE_TAKES[i].load(Ordering::Relaxed), SITE_WAITS[i].load(Ordering::Relaxed), SITE_SPINS[i].load(Ordering::Relaxed)))
        .filter(|s| s.1 > 0)
        .collect()
}

pub fn reset_stats() {
    for i in 0..SITE_COUNT {
        SITE_TAKES[i].store(0, Ordering::Relaxed);
        SITE_WAITS[i].store(0, Ordering::Relaxed);
        SITE_SPINS[i].store(0, Ordering::Relaxed);
    }
    BKL_CONTENDED.store(0, Ordering::Relaxed);
    SHOOTDOWNS.store(0, Ordering::Relaxed);
    IPIS.store(0, Ordering::Relaxed);
}

/// 큰 커널 잠금을 잡아요. 같은 CPU가 이미 쥐고 있으면 깊이만 하나 늘려요.
/// 기다리는 동안 다른 CPU가 TLB를 비워 달라고 하면 들어줘요. 그러지 않으면 잠금을 쥔 CPU가
/// "TLB 다 비웠어?" 하고 기다리고, 이쪽은 "잠금 언제 풀어?" 하고 기다려서 둘 다 멈춰요.
pub fn bkl_lock() {
    bkl_lock_at(SITE_OTHER)
}

/// (46단계) 이 아래의 잠금 함수들은 "내 CPU 번호 읽기 → 주인 칸·깊이 칸 보거나 바꾸기"를 인터럽트를 끈 채로 한 번에 해요.
/// 인터럽트를 켜고 도는 커널 태스크(부팅 흐름, net, loadavg)는 그 사이에 타이머 때문에 다른 CPU로 옮겨 갈 수 있어요.
/// 그러면 옛 CPU 번호로 남의 칸을 고쳐서, 아무도 안 쥔 잠금을 쥔 것으로 적거나 쥔 CPU를 잘못 알게 돼요(드물게 부팅이 멈추던 까닭).
pub fn bkl_lock_at(site: usize) {
    let nested = irq_off(|| {
        let me = cpu_id();
        let mine = BKL_OWNER.load(Ordering::Relaxed) == me + 1;
        if mine {
            BKL_DEPTH[me].fetch_add(1, Ordering::Relaxed);
        }
        mine
    });
    if nested {
        return;
    }
    // (15단계) 다른 락을 쥔 채 큰 커널 잠금을 기다리면 안 돼요(그 락을 기다리는 CPU가 잠금을 쥐고 있을 수 있어요).
    crate::lock::check_before_bkl(&BKL_CLASS);
    let mut spins = 0u64;
    let take = || {
        irq_off(|| {
            let me = cpu_id();
            let got = BKL_OWNER.compare_exchange(0, me + 1, Ordering::Acquire, Ordering::Relaxed).is_ok();
            if got {
                BKL_DEPTH[me].store(1, Ordering::Relaxed);
            }
            got
        })
    };
    // 기다리는 동안은 인터럽트를 부르기 전 그대로 둬요(켜져 있었으면 그 사이 다른 CPU로 옮겨 가도 괜찮아요).
    let mut waiting = false;
    while !take() {
        if !waiting {
            waiting = true;
            BKL_WAITERS.fetch_add(1, Ordering::Relaxed);
        }
        while BKL_OWNER.load(Ordering::Relaxed) != 0 {
            spins += 1;
            service_flush_here();
            core::hint::spin_loop();
        }
    }
    if waiting {
        BKL_WAITERS.fetch_sub(1, Ordering::Relaxed);
    }
    let site = site.min(SITE_COUNT - 1);
    SITE_TAKES[site].fetch_add(1, Ordering::Relaxed);
    if spins > 0 {
        BKL_CONTENDED.fetch_add(1, Ordering::Relaxed);
        SITE_WAITS[site].fetch_add(1, Ordering::Relaxed);
        SITE_SPINS[site].fetch_add(spins, Ordering::Relaxed);
    }
    BKL_CLASS.record(cpu_id(), spins > 0, spins); // 통계 칸이라 옮겨 갔어도 괜찮아요
}

/// 비어 있을 때만 잡아요(이미 내가 쥐고 있으면 한 겹 더). 못 잡으면 None.
pub fn bkl_try_enter() -> Option<BklGuard> {
    irq_off(|| {
        let me = cpu_id();
        if BKL_OWNER.load(Ordering::Relaxed) == me + 1 {
            BKL_DEPTH[me].fetch_add(1, Ordering::Relaxed);
            return Some(BklGuard(()));
        }
        if BKL_OWNER.compare_exchange(0, me + 1, Ordering::Acquire, Ordering::Relaxed).is_ok() {
            BKL_DEPTH[me].store(1, Ordering::Relaxed);
            return Some(BklGuard(()));
        }
        None
    })
}

/// 한 겹 풀어요. 마지막 겹이면 잠금을 내놔요.
pub fn bkl_unlock() {
    irq_off(|| {
        let me = cpu_id();
        let depth = BKL_DEPTH[me].load(Ordering::Relaxed);
        debug_assert!(depth > 0);
        if depth > 1 {
            BKL_DEPTH[me].store(depth - 1, Ordering::Relaxed);
            return;
        }
        leave(me);
    })
}

/// 사용자 모드로 돌아가거나 쉬러(idle) 갈 때: 몇 겹이든 모두 풀어요.
pub fn bkl_release_all() {
    irq_off(|| {
        let me = cpu_id();
        if BKL_OWNER.load(Ordering::Relaxed) == me + 1 {
            leave(me);
        }
    })
}

/// 인터럽트가 꺼진 동안만 불러요.
fn leave(me: usize) {
    BKL_DEPTH[me].store(0, Ordering::Relaxed);
    BKL_OWNER.store(0, Ordering::Release);
    // 잠금을 내놓은 뒤, 놀고 있는 다른 CPU가 할 일이 있으면 깨워요.
    if online() > 1 && crate::scheduler::take_kick() {
        crate::scheduler::kick_idle_cpus();
    }
}

/// (54단계) 다른 CPU가 큰 커널 잠금을 기다리고 있나요?
pub fn bkl_wanted() -> bool {
    BKL_WAITERS.load(Ordering::Relaxed) > 0
}

/// (54단계) 기다리는 CPU가 있으면 큰 커널 잠금을 한 번 넘겨주고 다시 잡아요. 이 잠금은 줄을 세우지 않아서, 놓자마자 다시 잡으면
/// 기다리던 CPU가 알아채기 전에 또 잡게 돼요. 그래서 누가 가져갈 때까지(한도까지) 기다렸다 줄을 서요. 시스템 호출 안에서만 불러요
/// (인터럽트가 꺼져 있어요). 그사이 주소 공간이 바뀔 수 있으니 부른 쪽은 사용자 버퍼를 다시 확인해야 해요.
pub fn bkl_yield() {
    if !bkl_wanted() {
        return;
    }
    let depth = bkl_switch_out();
    if depth == 0 {
        return;
    }
    let mut n = 0;
    while n < GIVE_WAY && BKL_OWNER.load(Ordering::Relaxed) == 0 {
        n += 1;
        service_flush_here();
        core::hint::spin_loop();
    }
    bkl_switch_in(depth);
}

/// (15단계) 태스크를 바꾸기 직전: 이 태스크가 쥔 큰 커널 잠금을 몇 겹이든 내놓고, 몇 겹이었는지 돌려줘요.
/// 잠금은 이제 CPU가 아니라 태스크 몫이에요. 잠든 태스크가 잠금을 쥐고 있으면 다른 CPU가 커널에 못 들어와요.
pub fn bkl_switch_out() -> usize {
    let me = cpu_id();
    if BKL_OWNER.load(Ordering::Relaxed) != me + 1 {
        return 0;
    }
    let depth = BKL_DEPTH[me].load(Ordering::Relaxed);
    BKL_DEPTH[me].store(0, Ordering::Relaxed);
    BKL_OWNER.store(0, Ordering::Release);
    depth
}

/// (15단계) 다시 돌게 된 태스크가 전에 쥐고 있던 만큼 다시 잡아요(다른 CPU에서 깨어날 수도 있어요).
pub fn bkl_switch_in(depth: usize) {
    if depth == 0 {
        return;
    }
    bkl_lock_at(SITE_SWITCH);
    BKL_DEPTH[cpu_id()].store(depth, Ordering::Relaxed); // schedule()이 인터럽트를 끈 채로 불러요
}

/// 지금 이 CPU가 쥔 깊이
pub fn bkl_depth() -> usize {
    irq_off(|| {
        let me = cpu_id();
        if BKL_OWNER.load(Ordering::Relaxed) == me + 1 { BKL_DEPTH[me].load(Ordering::Relaxed) } else { 0 }
    })
}

pub fn bkl_set_depth(depth: usize) {
    irq_off(|| {
        let me = cpu_id();
        debug_assert_eq!(BKL_OWNER.load(Ordering::Relaxed), me + 1);
        BKL_DEPTH[me].store(depth, Ordering::Relaxed);
    })
}

pub fn bkl_held() -> bool {
    irq_off(|| BKL_OWNER.load(Ordering::Relaxed) == cpu_id() + 1)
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

/// 어디서 잡는지 적으며 잡아요(통계용).
#[must_use]
pub fn bkl_enter_at(site: usize) -> BklGuard {
    bkl_lock_at(site);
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

/// (15단계) CPU마다 요청 번호표: 보낸 쪽이 SEQ를 하나 올리고, 받은 쪽이 처리한 SEQ를 DONE에 적어요.
/// 보내는 CPU가 여럿이어도, 각자 "내 번호까지 처리됐나"만 보면 돼요.
static FLUSH_SEQ: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
static FLUSH_DONE: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

/// 이 CPU에 온 "TLB 비워 줘" 요청을 들어줘요. 락을 기다리며 도는 곳(lock.rs)에서도 불러요.
#[inline]
pub fn service_flush_here() {
    let me = cpu_id();
    if FLUSH_SEQ[me].load(Ordering::Relaxed) != FLUSH_DONE[me].load(Ordering::Relaxed) {
        // (46단계) 번호를 다시 읽어요: 그새 다른 CPU로 옮겨 갔으면, 비우지도 않은 CPU를 비웠다고 적게 돼요.
        irq_off(|| service_flush(cpu_id()));
    }
}

fn flush_all_here() {
    let cr3: u64;
    unsafe {
        asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags));
        asm!("mov cr3, {}", in(reg) cr3, options(nostack, preserves_flags));
    }
}

/// 인터럽트가 꺼진 동안만 불러요(me가 지금 이 CPU여야 해요).
fn service_flush(me: usize) {
    let seq = FLUSH_SEQ[me].load(Ordering::Acquire);
    if seq == FLUSH_DONE[me].load(Ordering::Acquire) {
        return;
    }
    let req = FLUSH_REQ[me].swap(0, Ordering::AcqRel);
    if req == 0 || req == FLUSH_ALL {
        // req가 0이면 앞선 처리가 이미 가져갔어요. 그래도 번호표를 맞추려면 확실하게 전부 비워요.
        flush_all_here();
    } else {
        unsafe { asm!("invlpg [{}]", in(reg) req, options(nostack, preserves_flags)) };
    }
    // 번호표는 앞으로만 가요(다른 처리가 더 큰 번호를 이미 적었을 수 있어요).
    FLUSH_DONE[me].fetch_max(seq, Ordering::AcqRel);
}

/// 주소 공간 `l4`의 페이지 하나(또는 전부)를 바꿨으니, 그 주소 공간을 쓰고 있는 다른 CPU에게 TLB를
/// 비우라고 하고 끝날 때까지 기다려요. 커널 주소(커널 L4)는 모든 주소 공간에 있으니 모든 CPU에게 보내요.
/// (15단계) 이제 여러 CPU가 동시에 보낼 수 있어요. 요청을 합치고(다르면 "전부"), 번호표로 끝났는지 봐요.
pub fn shootdown(l4: u64, page: Option<u64>) {
    if online() > 1 {
        irq_off(|| shootdown_irqs_off(l4, page));
    }
}

/// (46단계) 끝까지 한 CPU에서 해요. 부른 쪽이 다른 CPU에서 자기 TLB를 비운 뒤 여기로 옮겨 왔을 수도 있으니,
/// 이 CPU의 것도 한 번 더 비워요(옛 CPU에게는 아래에서 요청이 가요).
fn shootdown_irqs_off(l4: u64, page: Option<u64>) {
    let me = cpu_id();
    match page {
        Some(p) if p != 0 && p != FLUSH_ALL => unsafe { asm!("invlpg [{}]", in(reg) p, options(nostack, preserves_flags)) },
        _ => flush_all_here(),
    }
    let everyone = l4 == memory::kernel_l4();
    let mut tickets = [0u64; MAX_CPUS];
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
        // 이미 다른 요청이 남아 있으면 전부 비우기로 합쳐요.
        let mut cur = FLUSH_REQ[cpu].load(Ordering::Acquire);
        loop {
            let want = if cur == 0 || cur == req { req } else { FLUSH_ALL };
            match FLUSH_REQ[cpu].compare_exchange(cur, want, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => break,
                Err(now) => cur = now,
            }
        }
        tickets[cpu] = FLUSH_SEQ[cpu].fetch_add(1, Ordering::AcqRel) + 1;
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
            while FLUSH_DONE[cpu].load(Ordering::Acquire) < tickets[cpu] {
                // 다른 CPU가 나에게 보낸 요청도 들어줘요(서로 기다리다 멈추지 않게).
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
/// (24단계) ACPI 표가 없는 기계(microVM)인가요? 전원 끄기 방법을 고를 때 봐요.
pub static NO_ACPI: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

pub fn start_aps(memory_map: &[bootloader_api::info::MemoryRegion], rsdp: Option<u64>, max: usize) -> usize {
    APIC_IDS[0].store(apic::id(), Ordering::Relaxed);
    note_l4(memory::current_l4());
    NO_ACPI.store(rsdp.is_none(), core::sync::atomic::Ordering::Relaxed);
    let ids = match rsdp {
        Some(rsdp) => match apic::madt_cpus(rsdp) {
            Ok(ids) => {
                serial_println!("[smp] ACPI MADT: 로컬 APIC {:?}, 나는 {}", ids.as_slice(), apic::id());
                ids
            }
            Err(e) => {
                serial_println!("[smp] ACPI MADT를 읽지 못했어요({}). CPU 하나로 돌아요", e);
                return 1;
            }
        },
        // (23단계) ACPI가 없는 microVM: MP 표를 봐요.
        None => match apic::mp_table_cpus() {
            Ok(ids) => {
                serial_println!("[smp] ACPI가 없어서 MP 표를 봤어요: 로컬 APIC {:?}, 나는 {}", ids.as_slice(), apic::id());
                ids
            }
            Err(e) => {
                serial_println!("[smp] ACPI도 MP 표도 없어요({}). CPU 하나로 돌아요", e);
                return 1;
            }
        },
    };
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
