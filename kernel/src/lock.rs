//! 락 두 가지.
//!
//! 커널에는 표준 라이브러리의 Mutex가 없어서 직접 만들어요.
//!
//! - `SpinLock`: 락이 풀릴 때까지 CPU가 계속 확인하며 기다리는(spin) 가장 단순한 락.
//! - `IrqLock` (3단계 새로 추가): 락을 잡는 동안 인터럽트를 꺼 두는 락.
//!
//! 인터럽트를 끄면 두 가지가 한 번에 해결돼요.
//!   1. 데드락 방지: 락을 잡은 코드에 인터럽트 처리 함수가 끼어들어 같은 락을
//!      기다리는 일이 없어요. (2단계에서 `without_interrupts`로 감싸던 일)
//!   2. 선점 방지: 3단계부터는 타이머 인터럽트가 오면 다른 태스크로 바뀌어요.
//!      인터럽트가 꺼져 있으면 락을 잡은 태스크가 중간에 쫓겨나지 않으니,
//!      다른 태스크가 "반쯤 고친" 데이터를 보는 일이 없어요.
//!
//! (15단계) 큰 커널 잠금(BKL)을 쪼개면서 락이 여러 개가 됐어요. 그래서 두 가지를 더했어요.
//!   3. 락 종류(LockClass): 락마다 이름과 "순위"가 있어요. CPU마다 지금 쥔 락 목록을 기억해 두고,
//!      순위가 높은(안쪽) 락을 쥔 채 순위가 낮은(바깥쪽) 락을 잡으려 하면 "순서 위반"으로 적어요.
//!      두 CPU가 A→B, B→A 순서로 잡으면 서로를 영원히 기다리는(데드락) 일이 생기는데,
//!      모두가 같은 순서로만 잡으면 그런 일이 생길 수 없어요. 리눅스의 lockdep을 아주 작게 흉내 낸 거예요.
//!      위반은 멈추지 않고 기록만 해요. `lockstat` 프로그램으로 볼 수 있어요.
//!   4. 통계: 락마다 몇 번 잡혔는지, 그중 몇 번 기다렸는지, 기다리며 몇 바퀴 돌았는지 세요.
//!      어떤 락이 붐비는지 알아야 다음에 무엇을 쪼갤지 정할 수 있어요.
//!   그리고 기다리는 동안 다른 CPU의 "TLB 비워 줘" 요청을 들어줘요(smp.rs의 shootdown 참고).

use crate::smp::MAX_CPUS;
use core::arch::asm;
use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering};

// ---------------------------------------------------------------------------
// 락 종류와 통계
// ---------------------------------------------------------------------------

/// 락 종류 하나. 같은 종류의 락(예: 소켓마다 하나씩 있는 락)은 통계와 순위를 함께 써요.
pub struct LockClass {
    pub name: &'static str,
    /// 순위: 작을수록 바깥쪽(먼저 잡는 쪽). 0이면 순서 검사를 하지 않아요(화면, 직렬 포트처럼 어디서나 잡는 락).
    pub rank: u8,
    /// CPU마다 따로 세요(한 칸을 여러 CPU가 같이 고치면 그것도 느려져서요).
    acquired: [AtomicU64; MAX_CPUS],
    contended: [AtomicU64; MAX_CPUS],
    spins: [AtomicU64; MAX_CPUS],
}

impl LockClass {
    pub const fn new(name: &'static str, rank: u8) -> LockClass {
        LockClass {
            name,
            rank,
            acquired: [const { AtomicU64::new(0) }; MAX_CPUS],
            contended: [const { AtomicU64::new(0) }; MAX_CPUS],
            spins: [const { AtomicU64::new(0) }; MAX_CPUS],
        }
    }

    /// (잡은 횟수, 기다린 횟수, 기다리며 돈 바퀴 수)
    pub fn totals(&self) -> (u64, u64, u64) {
        let sum = |a: &[AtomicU64; MAX_CPUS]| a.iter().map(|x| x.load(Ordering::Relaxed)).sum::<u64>();
        (sum(&self.acquired), sum(&self.contended), sum(&self.spins))
    }

    pub fn reset(&self) {
        for c in 0..MAX_CPUS {
            self.acquired[c].store(0, Ordering::Relaxed);
            self.contended[c].store(0, Ordering::Relaxed);
            self.spins[c].store(0, Ordering::Relaxed);
        }
    }

    /// 큰 커널 잠금처럼 이 파일 밖에서 만든 잠금도 같은 표에 적을 수 있게요.
    pub fn record(&self, cpu: usize, contended: bool, spins: u64) {
        // CPU마다 따로 세는 칸이라 원자적 더하기(lock add)까지는 필요 없어요.
        // 인터럽트가 딱 그 사이에 끼면 한 번쯤 덜 셀 수 있지만, 통계라서 괜찮아요.
        let a = &self.acquired[cpu];
        a.store(a.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
        if contended {
            let c = &self.contended[cpu];
            c.store(c.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
            let s = &self.spins[cpu];
            s.store(s.load(Ordering::Relaxed) + spins, Ordering::Relaxed);
        }
    }
}

/// 이름을 붙이지 않은 락은 모두 여기로 세요.
pub static OTHER: LockClass = LockClass::new("other", 0);

/// 락 순서 규칙(바깥쪽 -> 안쪽). 숫자가 작은 락을 먼저 잡아야 해요.
/// 큰 커널 잠금(BKL)은 이 모두보다 바깥이라, 어떤 락도 쥐지 않은 채로만 잡아요.
pub mod rank {
    pub const EPOLL: u8 = 10;
    pub const SOCKET: u8 = 20;
    /// (20단계) AF_UNIX 소켓 하나, 그리고 이름 장부(둘을 함께 쥐지 않아요)
    pub const UNIX: u8 = 21;
    pub const UNIX_NAMES: u8 = 22;
    pub const PIPE: u8 = 25;
    /// (48단계) 파일 잠금 표(flock, fcntl). 깨우기는 놓은 뒤에 해요.
    pub const FILE_LOCKS: u8 = 26;
    /// (54단계) 디스크 파일 쓰기 차례표. 이걸 쥔 채로 다른 락을 잡지 않아요.
    pub const TURNS: u8 = 26;
    /// (50단계) 되돌리기 기록. 이걸 쥔 채로 파일 시스템 락을 잡아요.
    pub const UNDO: u8 = 27;
    pub const DISK: u8 = 28;
    /// (48단계) 램디스크 파일의 확장 속성·memfd 봉인 표. 램디스크 락 안에서 잡아요(파일이 사라질 때).
    pub const XATTR: u8 = 29;
    pub const NET: u8 = 30;
    /// (17단계) TCP listen 표와 쓰는 포트 장부
    pub const TCP_LISTEN: u8 = 31;
    /// (17단계) TCP 연결 해시 표의 칸 하나(칸마다 락이 따로 있어요)
    pub const TCP_HASH: u8 = 32;
    /// (17단계) TCP 연결 하나
    pub const TCP_CONN: u8 = 34;
    /// (17단계) listen 소켓 하나의 accept 대기열. 연결 락 안에서 잡아요(맺어진 연결을 넣을 때).
    pub const ACCEPT: u8 = 35;
    /// (17단계) ARP 표
    pub const ARP: u8 = 36;
    /// (35단계) IPv6 이웃 표(NDP)와 내 IPv6 주소
    pub const NDP: u8 = 37;
    /// (17단계) 루프백(나에게 보낸 패킷) 줄
    pub const LOOPBACK: u8 = 38;
    /// (53단계) vsock: 소켓 하나 → 연결 표 → 연결 하나(와 accept 줄), 그리고 장치 줄(VSOCK_DEV)
    pub const VSOCK: u8 = 39;
    pub const VSOCK_TABLE: u8 = 40;
    pub const VSOCK_CONN: u8 = 41;
    pub const VSOCK_DEV: u8 = 72;
    pub const SCHED: u8 = 50;
    /// (16단계) CPU별 실행 대기열. 스케줄러 락 안에서 잡을 수 있어요. 둘을 함께 쥘 때는 try_lock만 써요(일 훔치기).
    pub const RUNQUEUE: u8 = 51;
    // 파일 표와 주소 공간 장부는 "지금 태스크"를 찾은 다음(스케줄러 락 안에서) 잡는 곳이 많아요.
    pub const FD_TABLE: u8 = 52;
    /// (48단계) 프로세스의 POSIX 타이머 표. 스케줄러 락 안에서 잡고, 이 안에서는 다른 락을 잡지 않아요.
    pub const PTIMER: u8 = 53;
    pub const MM: u8 = 54;
    pub const KSTACK: u8 = 60;
    /// (27단계) MAP_SHARED 파일 페이지 표. 램디스크 락 안에서 잡고, 이 안에서 fork 나눔 표(SHARED)를 잡아요.
    pub const SHM: u8 = 61;
    /// (45단계 점검) shm.rs가 표를 어디까지 훑었는지. 램디스크 락 안, 표 락 밖에서 잡아요.
    pub const SHM_CURSOR: u8 = 60;
    pub const SHARED: u8 = 62;
    /// (40단계) 64 → 95: 커널 힙이 모자라면 힙 락을 쥔 채 프레임을 받아 늘려요. 그래서 힙보다 안쪽이에요.
    /// 프레임 락 안에서는 다른 락도, 힙도 잡지 않아요.
    pub const FRAMES: u8 = 95;
    /// (17단계) 카드의 보내기 링. 문 두드리기(TDT 쓰기)는 이 락 밖에서 해요.
    pub const NIC: u8 = 70;
    /// (17단계) 카드의 받기 링(net 태스크만 써요)
    pub const NIC_RX: u8 = 71;
    /// (51단계) 서명된 프로그램 목록·공개 키·파일 지문. 이 안에서는 힙만 써요.
    pub const SIGNED: u8 = 80;
    pub const HEAP: u8 = 90;
    /// (40단계) 큰 조각(64 KiB 이상) 영역. 이 안에서 프레임을 받아요.
    pub const HEAP_BIG: u8 = 92;
}

/// lockstat이 보여 줄 락 종류 목록(lock.rs가 아닌 곳에서 만든 것들). 각 파일이 자기 종류를 여기 알려요.
pub fn classes() -> [&'static LockClass; 42] {
    [
        &crate::undo::UNDO_CLASS,
        &crate::signed::CLASS,
        &crate::smp::BKL_CLASS,
        &crate::scheduler::SCHED_CLASS,
        &crate::scheduler::RQ_CLASS,
        &crate::net::NET_CLASS,
        &crate::socket::SOCKET_CLASS,
        &crate::unix::UNIX_CLASS,
        &crate::unix::UNIX_NAMES_CLASS,
        &crate::pipe::PIPE_CLASS,
        &crate::epoll::EPOLL_CLASS,
        &crate::task::FD_CLASS,
        &crate::task::MM_CLASS,
        &crate::memory::FRAMES_CLASS,
        &crate::memory::SHARED_CLASS,
        &crate::kstack::KSTACK_CLASS,
        &crate::allocator::HEAP_CLASS,
        &crate::allocator::BIG_CLASS,
        &crate::e1000::NIC_CLASS,
        &crate::e1000::NIC_RX_CLASS,
        &crate::virtio_net::TX_CLASS,
        &crate::virtio_net::RX_CLASS,
        &crate::net::tcp::LISTEN_CLASS,
        &crate::net::tcp::HASH_CLASS,
        &crate::net::tcp::CONN_CLASS,
        &crate::net::tcp::ACCEPT_CLASS,
        &crate::net::arp::ARP_CLASS,
        &crate::net::LOOPBACK_CLASS,
        &crate::vfs::DISK_CLASS,
        &crate::fs::FS_CLASS,
        &crate::shm::CACHE_CLASS,
        &crate::eventfd::EVENTFD_CLASS,
        &crate::ptimer::PTIMER_CLASS,
        &crate::fsmisc::LOCK_CLASS,
        &crate::vfs::TURNS_CLASS,
        &crate::fsmisc::SEAL_CLASS,
        &crate::xattr::CLASS,
        &crate::vsock::SOCK_CLASS,
        &crate::vsock::TABLE_CLASS,
        &crate::vsock::CONN_CLASS,
        &crate::virtio_vsock::DEV_CLASS,
        &OTHER,
    ]
}

// ---------------------------------------------------------------------------
// CPU마다 "지금 쥔 락" 목록과 순서 위반 기록
// ---------------------------------------------------------------------------

const HELD_MAX: usize = 16;

struct Held {
    depth: AtomicUsize,
    classes: [AtomicPtr<LockClass>; HELD_MAX],
}

static HELD: [Held; MAX_CPUS] = [const {
    Held { depth: AtomicUsize::new(0), classes: [const { AtomicPtr::new(core::ptr::null_mut()) }; HELD_MAX] }
}; MAX_CPUS];

/// 순서 위반 횟수
pub static VIOLATIONS: AtomicU64 = AtomicU64::new(0);
/// 처음 본 위반 몇 가지: (쥐고 있던 락, 새로 잡으려던 락)
const LOG_MAX: usize = 8;
static VIOLATION_LOG: [(AtomicPtr<LockClass>, AtomicPtr<LockClass>, AtomicU64); LOG_MAX] =
    [const { (AtomicPtr::new(core::ptr::null_mut()), AtomicPtr::new(core::ptr::null_mut()), AtomicU64::new(0)) }; LOG_MAX];

/// 순서 검사를 켤지(기본 켬). 성능을 잴 때 검사 비용을 빼 보려고 끌 수 있어요.
pub static CHECK_ORDER: AtomicBool = AtomicBool::new(true);

/// 인터럽트를 잠깐 끈 채로 f를 해요(목록을 고치는 도중에 인터럽트 처리 함수가 끼어들면 목록이 꼬여요).
#[inline]
pub fn irq_off<R>(f: impl FnOnce() -> R) -> R {
    let was = interrupts_enabled();
    unsafe { asm!("cli", options(nomem, nostack)) };
    let r = f();
    if was {
        unsafe { asm!("sti", options(nomem, nostack)) };
    }
    r
}

fn record_violation(outer: &'static LockClass, inner: &'static LockClass) {
    VIOLATIONS.fetch_add(1, Ordering::Relaxed);
    let o = outer as *const LockClass as *mut LockClass;
    let i = inner as *const LockClass as *mut LockClass;
    for slot in VIOLATION_LOG.iter() {
        if slot.0.load(Ordering::Relaxed) == o && slot.1.load(Ordering::Relaxed) == i {
            slot.2.fetch_add(1, Ordering::Relaxed);
            return;
        }
    }
    for slot in VIOLATION_LOG.iter() {
        if slot.0.compare_exchange(core::ptr::null_mut(), o, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
            slot.1.store(i, Ordering::Release);
            slot.2.fetch_add(1, Ordering::Relaxed);
            return;
        }
    }
}

/// 처음 본 위반들: (바깥에 쥐고 있던 락 이름, 새로 잡으려던 락 이름, 횟수)
pub fn violations() -> alloc::vec::Vec<(&'static str, &'static str, u64)> {
    let mut v = alloc::vec::Vec::new();
    for slot in VIOLATION_LOG.iter() {
        let o = slot.0.load(Ordering::Acquire);
        let i = slot.1.load(Ordering::Acquire);
        if !o.is_null() && !i.is_null() {
            unsafe { v.push(((*o).name, (*i).name, slot.2.load(Ordering::Relaxed))) };
        }
    }
    v
}

/// 이 CPU가 지금 쥔 락 수
pub fn held_count() -> usize {
    HELD[crate::smp::cpu_id()].depth.load(Ordering::Relaxed)
}

/// 이 CPU가 가장 최근에 잡은(아직 쥔) 락 종류
fn held_top(cpu: usize) -> Option<&'static LockClass> {
    let d = HELD[cpu].depth.load(Ordering::Relaxed);
    if d == 0 || d > HELD_MAX {
        return None;
    }
    let p = HELD[cpu].classes[d - 1].load(Ordering::Relaxed);
    (!p.is_null()).then(|| unsafe { &*p })
}

/// (46단계) 이 CPU가 스케줄러 락(이나 그보다 안쪽 락)을 쥐고 있나요?
pub fn holds_scheduler() -> bool {
    let h = &HELD[crate::smp::cpu_id()];
    let d = h.depth.load(Ordering::Relaxed);
    d > HELD_MAX || h.classes[..d].iter().any(|c| unsafe { c.load(Ordering::Relaxed).as_ref() }.is_some_and(|c| c.rank >= rank::SCHED))
}

/// 큰 커널 잠금을 잡기 직전에 불러요: 다른 락을 쥔 채 BKL을 기다리면 데드락이 날 수 있어요.
pub fn check_before_bkl(bkl: &'static LockClass) {
    let cpu = crate::smp::cpu_id();
    if let Some(top) = held_top(cpu) {
        record_violation(top, bkl);
    }
}

fn push_held(cpu: usize, class: &'static LockClass) {
    let h = &HELD[cpu];
    let d = h.depth.load(Ordering::Relaxed);
    if CHECK_ORDER.load(Ordering::Relaxed) && class.rank != 0 {
        for i in 0..d.min(HELD_MAX) {
            let p = h.classes[i].load(Ordering::Relaxed);
            if p.is_null() {
                continue;
            }
            let held = unsafe { &*p };
            if held.rank != 0 && held.rank > class.rank {
                record_violation(held, class);
                break;
            }
        }
    }
    if d < HELD_MAX {
        h.classes[d].store(class as *const LockClass as *mut LockClass, Ordering::Relaxed);
    }
    h.depth.store(d + 1, Ordering::Relaxed);
}

fn pop_held(cpu: usize, class: &'static LockClass) {
    let h = &HELD[cpu];
    let d = h.depth.load(Ordering::Relaxed);
    if d == 0 {
        return;
    }
    let target = class as *const LockClass as *mut LockClass;
    // 보통은 맨 위(가장 최근)예요. 순서가 뒤섞여 풀리면 아래에서 찾아 빼요.
    let top = d.min(HELD_MAX);
    let mut found = None;
    for i in (0..top).rev() {
        if h.classes[i].load(Ordering::Relaxed) == target {
            found = Some(i);
            break;
        }
    }
    if let Some(i) = found {
        for j in i..top - 1 {
            let next = h.classes[j + 1].load(Ordering::Relaxed);
            h.classes[j].store(next, Ordering::Relaxed);
        }
        h.classes[top - 1].store(core::ptr::null_mut(), Ordering::Relaxed);
    }
    h.depth.store(d - 1, Ordering::Relaxed);
}

// ---------------------------------------------------------------------------
// SpinLock
// ---------------------------------------------------------------------------

pub struct SpinLock<T> {
    locked: AtomicBool,
    class: &'static LockClass,
    value: UnsafeCell<T>,
}

// 락이 동시 접근을 막아 주므로, 여러 곳에서 공유해도 안전하다고 컴파일러에게 알려요.
unsafe impl<T: Send> Sync for SpinLock<T> {}

impl<T> SpinLock<T> {
    pub const fn new(value: T) -> Self {
        SpinLock { locked: AtomicBool::new(false), class: &OTHER, value: UnsafeCell::new(value) }
    }

    /// (15단계) 이름과 순위가 있는 락
    pub const fn named(class: &'static LockClass, value: T) -> Self {
        SpinLock { locked: AtomicBool::new(false), class, value: UnsafeCell::new(value) }
    }

    pub fn lock(&self) -> SpinLockGuard<'_, T> {
        // (46단계) CPU 번호는 인터럽트를 끈 채로 읽어요(커널 태스크가 그 사이 다른 CPU로 옮겨 갈 수 있어요).
        let cpu = irq_off(|| {
            let cpu = crate::smp::cpu_id();
            push_held(cpu, self.class);
            cpu
        });
        self.acquire(cpu)
    }

    /// 인터럽트가 이미 꺼진 상태에서 잡을 때(IrqLock): cli/sti를 또 하지 않아요.
    fn lock_irqs_off(&self) -> SpinLockGuard<'_, T> {
        let cpu = crate::smp::cpu_id();
        push_held(cpu, self.class);
        self.acquire(cpu)
    }

    #[inline]
    fn acquire(&self, cpu: usize) -> SpinLockGuard<'_, T> {
        // false -> true 로 바꾸는 데 성공할 때까지 반복해요.
        let mut spins = 0u64;
        let mut contended = false;
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            contended = true;
            // 풀릴 때까지는 읽기만 해요(쓰기를 시도하면 캐시 줄이 CPU 사이를 오가서 더 느려요).
            while self.locked.load(Ordering::Relaxed) {
                spins += 1;
                crate::smp::service_flush_here();
                core::hint::spin_loop();
            }
        }
        self.class.record(cpu, contended, spins);
        SpinLockGuard { lock: self }
    }

    /// 지금 잠겨 있으면 기다리지 않고 None
    pub fn try_lock(&self) -> Option<SpinLockGuard<'_, T>> {
        if self.locked.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            return None;
        }
        let cpu = irq_off(|| {
            let cpu = crate::smp::cpu_id();
            push_held(cpu, self.class);
            cpu
        });
        self.class.record(cpu, false, 0);
        Some(SpinLockGuard { lock: self })
    }

    /// 패닉 처리 전용: 누가 락을 잡은 채로 멈췄어도 억지로 풀어요.
    /// 예를 들어 글자를 찍던 도중 예외가 나서 패닉으로 오면, 화면 락이 잡혀 있어
    /// 패닉 메시지를 영원히 못 찍게 돼요. 커널이 곧 멈출 때만 써야 해요.
    pub unsafe fn force_unlock(&self) {
        self.locked.store(false, Ordering::Release);
    }

    /// (15단계) 스케줄러 전용: 다른 태스크가 잡아 둔(guard를 forget한) 락을 이 CPU에서 풀어요.
    /// 태스크를 바꾸는 동안 스케줄러 락을 쥔 채 건너가고, 건너간 쪽에서 풀 때 써요.
    pub unsafe fn unlock_handoff(&self) {
        self.locked.store(false, Ordering::Release);
        irq_off(|| pop_held(crate::smp::cpu_id(), self.class));
    }
}

/// 이 값이 사라질 때(스코프를 벗어날 때) 자동으로 락을 풀어요.
pub struct SpinLockGuard<'a, T> {
    lock: &'a SpinLock<T>,
}

impl<T> Deref for SpinLockGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.lock.value.get() }
    }
}

impl<T> DerefMut for SpinLockGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.lock.value.get() }
    }
}

impl<T> Drop for SpinLockGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
        let class = self.lock.class;
        irq_off(|| pop_held(crate::smp::cpu_id(), class));
    }
}

impl<'a, T> SpinLockGuard<'a, T> {
    /// 인터럽트가 꺼진 채로 풀 때(IrqLock): cli/sti를 또 하지 않아요.
    fn release_irqs_off(self) {
        let lock = self.lock;
        core::mem::forget(self);
        lock.locked.store(false, Ordering::Release);
        pop_held(crate::smp::cpu_id(), lock.class);
    }
}

// ---------------------------------------------------------------------------
// IrqLock: 인터럽트를 끄고 잡는 락
// ---------------------------------------------------------------------------

pub struct IrqLock<T> {
    inner: SpinLock<T>,
}

impl<T> IrqLock<T> {
    pub const fn new(value: T) -> Self {
        IrqLock { inner: SpinLock::new(value) }
    }

    pub const fn named(class: &'static LockClass, value: T) -> Self {
        IrqLock { inner: SpinLock::named(class, value) }
    }

    /// 순서가 중요해요: 인터럽트를 먼저 끄고 락을 잡아요.
    /// 반대로 하면 "락은 잡았는데 인터럽트는 아직 켜진" 짧은 틈에 타이머가 끼어들 수 있어요.
    pub fn lock(&self) -> IrqLockGuard<'_, T> {
        let was_enabled = interrupts_enabled();
        unsafe { asm!("cli", options(nomem, nostack)) };
        IrqLockGuard { guard: Some(self.inner.lock_irqs_off()), was_enabled }
    }

    pub fn try_lock(&self) -> Option<IrqLockGuard<'_, T>> {
        let was_enabled = interrupts_enabled();
        unsafe { asm!("cli", options(nomem, nostack)) };
        match self.inner.try_lock() {
            Some(g) => Some(IrqLockGuard { guard: Some(g), was_enabled }),
            None => {
                if was_enabled {
                    unsafe { asm!("sti", options(nomem, nostack)) };
                }
                None
            }
        }
    }

    /// 패닉 처리 전용. SpinLock::force_unlock과 같아요.
    pub unsafe fn force_unlock(&self) {
        unsafe { self.inner.force_unlock() }
    }

    /// 스케줄러 전용. SpinLock::unlock_handoff와 같아요(인터럽트는 꺼진 채로 둬요).
    pub unsafe fn unlock_handoff(&self) {
        unsafe { self.inner.unlock_handoff() }
    }
}

pub struct IrqLockGuard<'a, T> {
    guard: Option<SpinLockGuard<'a, T>>,
    /// 락을 잡기 전에 인터럽트가 켜져 있었는지. 풀 때 원래대로 돌려놔요.
    was_enabled: bool,
}

impl<T> Deref for IrqLockGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.guard.as_ref().unwrap()
    }
}

impl<T> DerefMut for IrqLockGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.guard.as_mut().unwrap()
    }
}

impl<T> Drop for IrqLockGuard<'_, T> {
    fn drop(&mut self) {
        // 잡을 때와 반대 순서: 락을 먼저 풀고, 그다음 인터럽트를 원래대로 돌려놔요.
        if let Some(g) = self.guard.take() {
            g.release_irqs_off();
        }
        if self.was_enabled {
            unsafe { asm!("sti", options(nomem, nostack)) };
        }
    }
}

/// 지금 인터럽트가 켜져 있는지: RFLAGS 레지스터의 9번 비트(IF)를 봐요.
pub fn interrupts_enabled() -> bool {
    let flags: u64;
    unsafe { asm!("pushfq", "pop {}", out(reg) flags, options(nomem, preserves_flags)) };
    flags & (1 << 9) != 0
}
