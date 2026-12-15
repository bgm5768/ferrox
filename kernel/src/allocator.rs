//! 커널 힙: Box, Vec, String 같은 alloc 타입이 쓸 메모리.
//!
//! 1. 가상 주소 HEAP_START부터 HEAP_SIZE만큼의 페이지를 빈 프레임에 매핑해요.
//! 2. 그 구역을 나눠 주는 할당기를 `#[global_allocator]`로 등록해요.
//!
//! 3단계에서 할당기를 바꿨어요(4단계도 같아요). 2단계의 범프 할당기는 하나씩 돌려받지 못해서,
//! 태스크를 만들고 지울 때마다 스택(16 KiB)이 쌓이기만 하고 회수되지 않거든요.
//!
//! 새 할당기는 "빈 조각 목록(free list)" 방식이에요.
//!   - 비어 있는 메모리 조각들을 주소 순서로 연결 리스트에 꿰어 둬요.
//!     리스트의 연결 정보(크기, 다음 조각 주소)는 빈 조각 자기 자신 안에 적어요.
//!     빈 메모리니까 거기 써도 아무도 안 다쳐요.
//!   - 할당: 앞에서부터 보다가 충분히 큰 조각을 찾으면 필요한 만큼 잘라 줘요(first fit).
//!     남는 앞뒤 부분은 다시 목록에 넣어요.
//!   - 해제: 돌려받은 조각을 주소 순서에 맞게 끼워 넣고, 바로 옆 조각과 붙여요(병합).
//!     붙이지 않으면 힙이 잘게 쪼개져서 큰 할당이 실패해요(단편화).

use crate::lock::IrqLock;
use crate::memory::{self, PAGE_SIZE, WRITABLE};
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::null_mut;

/// 힙이 시작되는 가상 주소. 아무도 쓰지 않는 곳으로 골랐어요(L4 칸 160번).
pub const HEAP_START: u64 = 0x0000_5000_0000_0000;
/// 4단계에서는 램디스크 파일 시스템의 파일 내용도 힙에 들어가서 4 MiB로 늘렸어요.
/// (태스크 스택은 이제 힙이 아니라 가드 페이지가 있는 따로 영역에서 받아요. kstack.rs)
pub const HEAP_SIZE: u64 = 192 * 1024 * 1024; // (19단계) 32 MiB → 192 MiB: busybox, 큰 파일(램디스크 96 MiB까지), 디스크 캐시

/// 빈 조각의 머리. 빈 조각의 맨 앞 16바이트에 그대로 적혀 있어요.
struct FreeBlock {
    size: u64,
    next: *mut FreeBlock,
}

/// 모든 조각은 16바이트 단위로 자르고 16바이트 경계에서 시작해요.
/// 그래야 남는 조각도 항상 FreeBlock 머리를 담을 수 있어요.
const UNIT: u64 = 16;

pub struct ListHeap {
    head: *mut FreeBlock, // 주소가 가장 낮은 빈 조각
    size: u64,
    used: u64,
    pub live: usize,         // 아직 안 돌아온 할당 개수
    pub total_allocs: usize, // 지금까지 할당한 횟수
}

// 날 포인터가 들어 있어도, 락 안에서만 만지니 여러 곳에서 써도 괜찮아요.
unsafe impl Send for ListHeap {}

pub struct Locked(IrqLock<ListHeap>);

pub static HEAP_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("heap", crate::lock::rank::HEAP);
#[global_allocator]
pub static ALLOCATOR: Locked =
    Locked(IrqLock::named(&HEAP_CLASS, ListHeap { head: null_mut(), size: 0, used: 0, live: 0, total_allocs: 0 }));

static READY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// (19단계) 힙을 쓸 수 있나요? (커널 기록이 힙이 생기기 전에는 아무것도 남기지 않으려고 봐요)
pub fn ready() -> bool {
    READY.load(core::sync::atomic::Ordering::Acquire)
}

/// 힙 페이지들을 매핑하고, 힙 전체를 커다란 빈 조각 하나로 등록해요.
pub fn init() -> Result<(), &'static str> {
    let mut page = HEAP_START;
    while page < HEAP_START + HEAP_SIZE {
        let frame = memory::alloc_frame().ok_or("out of physical frames")?;
        memory::map(memory::kernel_l4(), page, frame, WRITABLE | memory::NO_EXECUTE)?;
        page += PAGE_SIZE;
    }
    let mut heap = ALLOCATOR.0.lock();
    heap.size = HEAP_SIZE;
    unsafe { heap.insert_free(HEAP_START, HEAP_SIZE) };
    READY.store(true, core::sync::atomic::Ordering::Release);
    Ok(())
}

/// 힙 상태 한눈에 보기. (4단계에서는 used와 size만 sysinfo로 보여 줘요.)
#[allow(dead_code)]
pub struct Stats {
    pub used: u64,
    pub size: u64,
    pub live: usize,
    pub total_allocs: usize,
    pub free_blocks: usize,
    pub largest_free: u64,
}

pub fn stats() -> Stats {
    let heap = ALLOCATOR.0.lock();
    let (mut free_blocks, mut largest_free) = (0, 0);
    let mut block = heap.head;
    while !block.is_null() {
        unsafe {
            free_blocks += 1;
            largest_free = largest_free.max((*block).size);
            block = (*block).next;
        }
    }
    Stats { used: heap.used.saturating_sub(cached_bytes()), size: heap.size, live: heap.live, total_allocs: heap.total_allocs, free_blocks, largest_free }
}

/// addr을 align의 배수로 올림해요. align은 항상 2의 거듭제곱이라 비트 연산으로 돼요.
fn align_up(addr: u64, align: u64) -> u64 {
    (addr + align - 1) & !(align - 1)
}

/// 요청을 16바이트 단위로 맞춰요: (실제로 쓸 크기, 시작 주소 정렬)
fn fit(layout: Layout) -> (u64, u64) {
    let size = align_up((layout.size() as u64).max(UNIT), UNIT);
    let align = (layout.align() as u64).max(UNIT);
    (size, align)
}

impl ListHeap {
    /// [addr, addr+size) 를 빈 조각 목록에 주소 순서대로 끼워 넣고, 이웃과 붙여요.
    unsafe fn insert_free(&mut self, addr: u64, size: u64) {
        unsafe {
            // 1. 들어갈 자리 찾기: prev < addr < next 가 되는 곳.
            let mut prev: *mut FreeBlock = null_mut();
            let mut next = self.head;
            while !next.is_null() && (next as u64) < addr {
                prev = next;
                next = (*next).next;
            }

            // 2. 새 조각을 만들고 끼워 넣어요.
            let block = addr as *mut FreeBlock;
            block.write(FreeBlock { size, next });
            if prev.is_null() {
                self.head = block;
            } else {
                (*prev).next = block;
            }

            // 3. 뒤 조각과 딱 붙어 있으면 하나로 합쳐요.
            if !next.is_null() && addr + size == next as u64 {
                (*block).size += (*next).size;
                (*block).next = (*next).next;
            }
            // 4. 앞 조각과 딱 붙어 있으면 하나로 합쳐요.
            if !prev.is_null() && prev as u64 + (*prev).size == addr {
                (*prev).size += (*block).size;
                (*prev).next = (*block).next;
            }
        }
    }

    /// 크기가 맞는 첫 번째 빈 조각을 찾아 잘라 줘요.
    unsafe fn take(&mut self, size: u64, align: u64) -> *mut u8 {
        unsafe {
            let mut prev: *mut FreeBlock = null_mut();
            let mut block = self.head;
            while !block.is_null() {
                let block_start = block as u64;
                let block_end = block_start + (*block).size;
                let start = align_up(block_start, align);
                let end = start + size;
                if end <= block_end {
                    // 이 조각을 목록에서 빼고,
                    let next = (*block).next;
                    if prev.is_null() {
                        self.head = next;
                    } else {
                        (*prev).next = next;
                    }
                    // 정렬 때문에 남은 앞부분과, 쓰고 남은 뒷부분을 다시 돌려 넣어요.
                    if start > block_start {
                        self.insert_free(block_start, start - block_start);
                    }
                    if block_end > end {
                        self.insert_free(end, block_end - end);
                    }
                    return start as *mut u8;
                }
                prev = block;
                block = (*block).next;
            }
            null_mut() // 들어갈 자리가 없어요
        }
    }
}

// ---------------------------------------------------------------------------
// (18단계) CPU마다 작은 조각 바구니
//
// 위의 빈 조각 목록은 락 하나(heap)를 모든 CPU가 같이 써요. 게다가 할당과 해제가 목록을 앞에서부터
// 훑어서 느려요. 네트워크 패킷 하나마다 Vec 몇 개를 만들고 버리니, CPU 4개가 동시에 패킷을 받으면
// heap 락 앞에 줄이 길게 서요(17단계까지 lockstat에서 가장 많이 기다린 락).
//
// 그래서 2 KiB 이하 작은 조각은 크기 반(16, 32, ... 2048바이트, 2의 거듭제곱)마다 CPU별 바구니에
// 모아 둬요. 바구니는 그 CPU만 만지고, 만지는 동안 인터럽트를 꺼서(인터럽트 처리기도 할당해요)
// 락이 필요 없어요. 바구니가 비면 큰 목록에서 한꺼번에 16개를 받아 오고, 64개를 넘으면 절반을 돌려줘요.
// 리눅스의 슬랩 할당기가 CPU마다 두는 캐시와 같은 생각이에요.
// ---------------------------------------------------------------------------

use crate::smp::MAX_CPUS;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const CLASSES: usize = 8; // 16 B .. 2 KiB
const SMALLEST_SHIFT: u32 = 4;
const REFILL: usize = 16;
const CACHE_MAX: usize = 64;

struct Node {
    next: *mut Node,
}

#[derive(Clone, Copy)]
struct Bin {
    head: *mut Node,
    count: usize,
}

struct CpuCache {
    bins: [Bin; CLASSES],
}

struct Caches(UnsafeCell<[CpuCache; MAX_CPUS]>);
// 각 CPU는 자기 칸만, 인터럽트를 끈 채로 만져요.
unsafe impl Sync for Caches {}

static CACHES: Caches = Caches(UnsafeCell::new(
    [const { CpuCache { bins: [Bin { head: null_mut(), count: 0 }; CLASSES] } }; MAX_CPUS],
));
/// CPU들이 모두 자기 GDT를 갖춘 뒤에 켜요(그 전에는 CPU 번호를 믿을 수 없어요).
static CACHES_ON: AtomicBool = AtomicBool::new(false);
/// 바구니에 들어 있는 바이트(통계용. 힙의 "사용 중"에서 빼서 보여 줘요).
static CACHED_BYTES: AtomicU64 = AtomicU64::new(0);
/// 바구니에서 바로 나간 할당 수 / 큰 목록까지 간 수
pub static CACHE_HITS: AtomicU64 = AtomicU64::new(0);
pub static CACHE_MISSES: AtomicU64 = AtomicU64::new(0);

pub fn enable_cpu_caches() {
    CACHES_ON.store(true, Ordering::Release);
}

pub fn cached_bytes() -> u64 {
    CACHED_BYTES.load(Ordering::Relaxed)
}

/// 바구니 번호. 2 KiB를 넘거나 16바이트보다 큰 정렬이 필요하면 None(큰 목록으로 가요).
/// 작은 조각은 바구니를 켜기 전에도 늘 반 크기(2의 거듭제곱)로 잘라요. 그래야 켜기 전에 받은 조각이
/// 켠 뒤에 바구니로 돌아와도 크기가 맞아요.
fn class_of(layout: Layout) -> Option<usize> {
    if layout.align() as u64 > UNIT || layout.size() > 2048 {
        return None;
    }
    let size = (layout.size() as u64).max(UNIT);
    let shift = 64 - (size - 1).leading_zeros();
    Some((shift - SMALLEST_SHIFT) as usize)
}

fn class_size(class: usize) -> u64 {
    1 << (class as u32 + SMALLEST_SHIFT)
}

/// 인터럽트를 끄고 이 CPU의 바구니를 빌려줘요. 돌려받으면 원래대로 켜요.
struct IrqOff(bool);
impl IrqOff {
    fn new() -> IrqOff {
        let was = crate::lock::interrupts_enabled();
        unsafe { core::arch::asm!("cli", options(nomem, nostack)) };
        IrqOff(was)
    }
}
impl Drop for IrqOff {
    fn drop(&mut self) {
        if self.0 {
            unsafe { core::arch::asm!("sti", options(nomem, nostack)) };
        }
    }
}

/// 인터럽트가 꺼진 동안만 불러요.
unsafe fn my_cache() -> &'static mut CpuCache {
    unsafe { &mut (*CACHES.0.get())[crate::smp::cpu_id()] }
}

unsafe impl GlobalAlloc for Locked {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let class = class_of(layout);
        if let (Some(class), true) = (class, CACHES_ON.load(Ordering::Relaxed)) {
            let _off = IrqOff::new();
            let bin = unsafe { &mut my_cache().bins[class] };
            if !bin.head.is_null() {
                let node = bin.head;
                bin.head = unsafe { (*node).next };
                bin.count -= 1;
                CACHED_BYTES.fetch_sub(class_size(class), Ordering::Relaxed);
                CACHE_HITS.fetch_add(1, Ordering::Relaxed);
                return node as *mut u8;
            }
            // 바구니가 비었어요. 큰 목록에서 한꺼번에 받아 와요(인터럽트는 계속 꺼져 있어서 CPU가 안 바뀌어요).
            CACHE_MISSES.fetch_add(1, Ordering::Relaxed);
            let size = class_size(class);
            let mut heap = self.0.lock();
            let first = unsafe { heap.take(size, UNIT) };
            if first.is_null() {
                return first;
            }
            let mut got = 1u64;
            for _ in 1..REFILL {
                let p = unsafe { heap.take(size, UNIT) };
                if p.is_null() {
                    break;
                }
                let node = p as *mut Node;
                unsafe { node.write(Node { next: bin.head }) };
                bin.head = node;
                bin.count += 1;
                got += 1;
            }
            heap.used += size * got;
            heap.live += got as usize;
            heap.total_allocs += got as usize;
            CACHED_BYTES.fetch_add(size * (got - 1), Ordering::Relaxed);
            return first;
        }
        let (size, align) = match class {
            Some(class) => (class_size(class), UNIT),
            None => fit(layout),
        };
        let mut heap = self.0.lock();
        let ptr = unsafe { heap.take(size, align) };
        if !ptr.is_null() {
            heap.used += size;
            heap.live += 1;
            heap.total_allocs += 1;
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let class = class_of(layout);
        if let (Some(class), true) = (class, CACHES_ON.load(Ordering::Relaxed)) {
            let _off = IrqOff::new();
            let bin = unsafe { &mut my_cache().bins[class] };
            let node = ptr as *mut Node;
            unsafe { node.write(Node { next: bin.head }) };
            bin.head = node;
            bin.count += 1;
            let size = class_size(class);
            CACHED_BYTES.fetch_add(size, Ordering::Relaxed);
            if bin.count > CACHE_MAX {
                // 너무 많이 모였어요. 절반을 큰 목록에 돌려줘요.
                let mut heap = self.0.lock();
                for _ in 0..CACHE_MAX / 2 {
                    let n = bin.head;
                    bin.head = unsafe { (*n).next };
                    bin.count -= 1;
                    unsafe { heap.insert_free(n as u64, size) };
                    heap.used -= size;
                    heap.live -= 1;
                }
                CACHED_BYTES.fetch_sub(size * (CACHE_MAX / 2) as u64, Ordering::Relaxed);
            }
            return;
        }
        let size = match class {
            Some(class) => class_size(class),
            None => fit(layout).0,
        };
        let mut heap = self.0.lock();
        unsafe { heap.insert_free(ptr as u64, size) };
        heap.used -= size;
        heap.live -= 1;
    }
}
