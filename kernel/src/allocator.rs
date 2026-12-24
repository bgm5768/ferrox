//! 커널 힙: Box, Vec, String 같은 alloc 타입이 쓸 메모리.
//!
//! 1. 가상 주소 HEAP_START부터 페이지를 빈 프레임에 매핑해요. (40단계) 처음엔 HEAP_INITIAL만, 모자라면 늘려요.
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
/// (40단계) 힙은 켤 때 HEAP_INITIAL만 매핑하고, 모자라면 그때 HEAP_GROW씩(더 큰 요청은 그만큼) 늘려요.
/// 39단계까지는 192 MiB를 켤 때 한꺼번에 매핑해서, 쓰지 않아도 메모리를 192 MiB 넘게 잡고
/// 매핑에만 release 커널로 약 225 ms가 걸렸어요. 가상 주소 자리는 HEAP_MAX까지 비워 둬요.
pub const HEAP_INITIAL: u64 = 4 * 1024 * 1024;
const HEAP_GROW: u64 = 2 * 1024 * 1024;
pub const HEAP_MAX: u64 = 4 * 1024 * 1024 * 1024;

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
    /// (46단계) 돌아온 조각을 크기 반마다 모아 두는 곳(아래 "같은 크기끼리 모아 두기"를 보세요)
    kept: [*mut FreeBlock; CLASSES],
    kept_blocks: usize,
}

// 날 포인터가 들어 있어도, 락 안에서만 만지니 여러 곳에서 써도 괜찮아요.
unsafe impl Send for ListHeap {}

pub struct Locked(IrqLock<ListHeap>);

pub static HEAP_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("heap", crate::lock::rank::HEAP);
#[global_allocator]
pub static ALLOCATOR: Locked =
    Locked(IrqLock::named(&HEAP_CLASS, ListHeap { head: null_mut(), size: 0, used: 0, live: 0, total_allocs: 0, kept: [null_mut(); CLASSES], kept_blocks: 0 }));

static READY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// (19단계) 힙을 쓸 수 있나요? (커널 기록이 힙이 생기기 전에는 아무것도 남기지 않으려고 봐요)
pub fn ready() -> bool {
    READY.load(core::sync::atomic::Ordering::Acquire)
}

/// (40단계) 큰 조각 영역을 켰나요(그 L4 칸을 만든 뒤에 켜요).
static BIG_ON: AtomicBool = AtomicBool::new(false);

/// 힙의 첫 HEAP_INITIAL을 매핑하고 커다란 빈 조각 하나로 등록해요.
pub fn init() -> Result<(), &'static str> {
    let mut heap = ALLOCATOR.0.lock();
    if !heap.grow(HEAP_INITIAL) {
        return Err("out of physical frames");
    }
    drop(heap);
    // (40단계) 큰 조각 영역의 L4 칸을 미리 만들어요(프로세스 주소 공간이 만들 때 복사해 가요).
    if memory::used_kernel_slots().any(|i| i == memory::table_index(BIG_START, 4)) {
        return Err("L4 slot for big allocations is already in use");
    }
    memory::prepare_kernel_slot(BIG_START)?;
    BIG_ON.store(true, Ordering::Release);
    READY.store(true, core::sync::atomic::Ordering::Release);
    Ok(())
}

/// (40단계) 힙을 더 늘리면 얻을 수 있는 바이트(지금 힙의 빈 곳 + 남은 프레임, 남겨 둔 몫은 빼요).
/// 램디스크 파일 쓰기와 디스크 캐시가 이 안에서만 커지게 봐요.
pub fn available() -> u64 {
    let heap_free = {
        let h = ALLOCATOR.0.lock();
        h.size - h.used
    };
    heap_free.saturating_sub(cached_bytes()) + memory::free_frames() as u64 * PAGE_SIZE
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
    let (mut free_blocks, mut largest_free) = (heap.kept_blocks, 0);
    let mut block = heap.head;
    while !block.is_null() {
        unsafe {
            free_blocks += 1;
            largest_free = largest_free.max((*block).size);
            block = (*block).next;
        }
    }
    let big = BIG_BYTES.load(Ordering::Relaxed);
    Stats { used: heap.used.saturating_sub(cached_bytes()) + big, size: heap.size + big, live: heap.live, total_allocs: heap.total_allocs, free_blocks, largest_free }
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

    /// (40단계) 힙 끝에 페이지를 더 매핑해서 at_least 바이트 이상 늘려요. 프레임은 남겨 둔 몫까지 써요.
    /// 힙 락을 쥔 채 불러요(프레임 락은 힙 락보다 안쪽이에요). 다른 CPU의 TLB는 비울 필요가 없어요:
    /// 처음 매핑하는 주소라 어느 CPU도 옛 값을 기억하지 않고, 프로세스 주소 공간은 힙의 L4 칸을 같이 써요.
    fn grow(&mut self, at_least: u64) -> bool {
        let want = align_up(at_least.max(HEAP_GROW), HEAP_GROW);
        let start = HEAP_START + self.size;
        if self.size + want > HEAP_MAX {
            return false;
        }
        // 프레임이 모자라면 매핑을 시작하지 않아요(반쯤 늘다 실패하면 그 프레임은 힙에 묶여 돌아오지 않아요).
        // 커널 몫으로 남겨 둔 프레임은 작은 할당(1 MiB 이하)만 써요. 큰 할당(램디스크 파일 같은)은 실패하고
        // 부른 쪽이 ENOSPC 같은 오류로 돌려줘요.
        let pages = (want / PAGE_SIZE) as usize;
        let tables = pages / 512 + 3;
        let floor = if at_least > 1024 * 1024 { memory::RESERVE_FRAMES } else { 0 };
        if memory::free_frames_all() < pages + tables + floor {
            return false;
        }
        let mut mapped = 0;
        while mapped < want {
            let Some(frame) = memory::alloc_frame_reserve() else { break };
            if memory::map_reserve(memory::kernel_l4(), start + mapped, frame, WRITABLE | memory::NO_EXECUTE).is_err() {
                memory::free_frame(frame);
                break;
            }
            mapped += PAGE_SIZE;
        }
        if mapped == 0 {
            return false;
        }
        self.size += mapped;
        unsafe { self.insert_free(start, mapped) };
        GROWS.fetch_add(1, Ordering::Relaxed);
        mapped >= at_least
    }

    /// take, 그리고 자리가 없으면 힙을 늘려서 한 번 더.
    unsafe fn take_or_grow(&mut self, size: u64, align: u64) -> *mut u8 {
        let p = unsafe { self.take(size, align) };
        if !p.is_null() {
            return p;
        }
        // (46단계) 모아 둔 조각을 목록에 돌려주면 이웃과 붙어 자리가 날 수 있어요.
        if self.kept_blocks > 0 {
            unsafe { self.give_back_kept() };
            let p = unsafe { self.take(size, align) };
            if !p.is_null() {
                return p;
            }
        }
        // 끝의 빈 조각과 붙을 수 있게, 정렬 몫까지 넉넉히 늘려요.
        if !self.grow(size + align) {
            return null_mut();
        }
        unsafe { self.take(size, align) }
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

    // -----------------------------------------------------------------------
    // (46단계) 같은 크기끼리 모아 두기
    //
    // 빈 조각 목록은 주소 순서라, 하나 돌려줄 때마다 앞에서부터 자리를 찾아 걸어가요. 디스크 캐시처럼 4 KiB 조각이
    // 수천 개 오가면 목록이 길어져서, 큰 프로그램(ffmpeg, cmake)이 돌수록 점점 느려졌어요. 그래서 자주 쓰는
    // 크기는 돌아온 조각을 크기마다 따로 쌓아 두고 그대로 다시 줘요(걷지 않아요). 다른 크기의 자리가 모자라면
    // 그때 한꺼번에 주소 순서로 줄을 세워 목록에 합치고, 이웃끼리 붙여요. 그래도 모자랄 때만 힙을 늘려요.
    // -----------------------------------------------------------------------

    /// 크기 반의 조각 하나를 받아 둬요.
    unsafe fn keep(&mut self, addr: u64, class: usize) {
        let block = addr as *mut FreeBlock;
        unsafe { block.write(FreeBlock { size: class_size(class), next: self.kept[class] }) };
        self.kept[class] = block;
        self.kept_blocks += 1;
    }

    /// 모아 둔 조각 하나를 꺼내요. 없으면 null.
    unsafe fn take_kept(&mut self, class: usize) -> *mut u8 {
        let block = self.kept[class];
        if !block.is_null() {
            self.kept[class] = unsafe { (*block).next };
            self.kept_blocks -= 1;
        }
        block as *mut u8
    }

    /// 크기 반의 조각 하나: 모아 둔 것부터, 없으면 여러 개 몫을 한 번에 잘라 나머지를 모아 둬요.
    unsafe fn take_class(&mut self, class: usize) -> *mut u8 {
        unsafe {
            let p = self.take_kept(class);
            if !p.is_null() {
                return p;
            }
            let size = class_size(class);
            let n = refill(class) as u64;
            let p = self.take(size * n, UNIT);
            if p.is_null() {
                return self.take_or_grow(size, UNIT);
            }
            for i in (1..n).rev() {
                self.keep(p as u64 + i * size, class);
            }
            p
        }
    }

    /// 모아 둔 조각을 모두 빈 조각 목록에 돌려줘요.
    unsafe fn give_back_kept(&mut self) {
        // 병합 정렬: runs[i]에는 줄 선 조각 2^i개가 있거나 비어 있어요(재귀도, 따로 쓰는 메모리도 없어요).
        let mut runs: [*mut FreeBlock; 40] = [null_mut(); 40];
        unsafe {
            for class in 0..CLASSES {
                let mut block = core::mem::replace(&mut self.kept[class], null_mut());
                while !block.is_null() {
                    let next = (*block).next;
                    (*block).next = null_mut();
                    let mut run = block;
                    let mut i = 0;
                    while !runs[i].is_null() {
                        run = merge_by_addr(core::mem::replace(&mut runs[i], null_mut()), run);
                        i += 1;
                    }
                    runs[i] = run;
                    block = next;
                }
            }
            self.kept_blocks = 0;
            let mut all = self.head;
            for run in runs {
                all = merge_by_addr(all, run);
            }
            self.head = all;
            // 딱 붙은 이웃을 합쳐요.
            let mut block = all;
            while !block.is_null() {
                let next = (*block).next;
                if !next.is_null() && block as u64 + (*block).size == next as u64 {
                    (*block).size += (*next).size;
                    (*block).next = (*next).next;
                } else {
                    block = next;
                }
            }
        }
    }
}

/// 주소 순서로 줄 선 두 목록을 하나로 합쳐요.
unsafe fn merge_by_addr(mut a: *mut FreeBlock, mut b: *mut FreeBlock) -> *mut FreeBlock {
    let mut head: *mut FreeBlock = null_mut();
    let mut tail: *mut FreeBlock = null_mut();
    unsafe {
        while !a.is_null() && !b.is_null() {
            let first = if (a as u64) < (b as u64) { &mut a } else { &mut b };
            let block = *first;
            *first = (*block).next;
            if tail.is_null() {
                head = block;
            } else {
                (*tail).next = block;
            }
            tail = block;
        }
        let rest = if a.is_null() { b } else { a };
        if tail.is_null() {
            return rest;
        }
        (*tail).next = rest;
    }
    head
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

const CLASSES: usize = 9; // 16 B .. 2 KiB, 그리고 (46단계) 딱 4 KiB(디스크 캐시 블록, 페이지 크기 버퍼)
const PAGE_CLASS: usize = CLASSES - 1;
const SMALLEST_SHIFT: u32 = 4;

/// 바구니가 비었을 때 한꺼번에 받아 오는 개수
const fn refill(class: usize) -> usize {
    if class == PAGE_CLASS { 8 } else { 16 }
}

/// 바구니에 담아 두는 최대 개수(4 KiB 조각은 CPU마다 64 KiB까지만)
const fn cache_max(class: usize) -> usize {
    if class == PAGE_CLASS { 16 } else { 64 }
}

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
/// (40단계) 힙을 늘린 횟수
pub static GROWS: AtomicU64 = AtomicU64::new(0);

pub fn enable_cpu_caches() {
    CACHES_ON.store(true, Ordering::Release);
}

pub fn cached_bytes() -> u64 {
    CACHED_BYTES.load(Ordering::Relaxed)
}

/// 바구니 번호. 2 KiB를 넘거나(4 KiB는 빼고) 16바이트보다 큰 정렬이 필요하면 None(큰 목록으로 가요).
/// 작은 조각은 바구니를 켜기 전에도 늘 반 크기(2의 거듭제곱)로 잘라요. 그래야 켜기 전에 받은 조각이
/// 켠 뒤에 바구니로 돌아와도 크기가 맞아요.
fn class_of(layout: Layout) -> Option<usize> {
    if layout.align() as u64 > UNIT || layout.size() > 2048 {
        // (46단계) 딱 4 KiB만 받아요. 2~4 KiB를 4 KiB로 올리면 버리는 메모리가 많아요.
        return (layout.align() as u64 <= UNIT && layout.size() == 4096).then_some(PAGE_CLASS);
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
        if is_big(layout) && BIG_ON.load(Ordering::Relaxed) {
            return unsafe { big_alloc(layout.size()) };
        }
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
            let first = unsafe { heap.take_class(class) };
            if first.is_null() {
                return first;
            }
            let mut got = 1u64;
            for _ in 1..refill(class) {
                let p = unsafe { heap.take_kept(class) };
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
        let mut heap = self.0.lock();
        let (ptr, size) = match class {
            Some(class) => (unsafe { heap.take_class(class) }, class_size(class)),
            None => {
                let (size, align) = fit(layout);
                (unsafe { heap.take_or_grow(size, align) }, size)
            }
        };
        if !ptr.is_null() {
            heap.used += size;
            heap.live += 1;
            heap.total_allocs += 1;
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // 큰 조각인지는 주소로 가려요(BIG_ON을 켜기 전에 힙에서 받은 큰 조각도 있을 수 있어요).
        if (ptr as u64) >= BIG_START && (ptr as u64) < BIG_END {
            unsafe { big_free(ptr, layout.size()) };
            return;
        }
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
            let max = cache_max(class);
            if bin.count > max {
                // 너무 많이 모였어요. 절반을 큰 목록에 돌려줘요.
                let mut heap = self.0.lock();
                for _ in 0..max / 2 {
                    let n = bin.head;
                    bin.head = unsafe { (*n).next };
                    bin.count -= 1;
                    unsafe { heap.keep(n as u64, class) };
                    heap.used -= size;
                    heap.live -= 1;
                }
                CACHED_BYTES.fetch_sub(size * (max / 2) as u64, Ordering::Relaxed);
            }
            return;
        }
        let mut heap = self.0.lock();
        let size = match class {
            Some(class) => {
                unsafe { heap.keep(ptr as u64, class) };
                class_size(class)
            }
            None => {
                let size = fit(layout).0;
                unsafe { heap.insert_free(ptr as u64, size) };
                size
            }
        };
        heap.used -= size;
        heap.live -= 1;
    }
}

// ---------------------------------------------------------------------------
// (40단계) 큰 조각(64 KiB 이상)은 따로: 페이지를 바로 매핑해 주고, 돌려받으면 프레임을 프레임 할당기에 돌려줘요.
//
// 힙은 늘기만 하고 줄지 않아서, 램디스크에 큰 파일을 썼다 지우면 그 메모리가 힙에 묶여 사용자 프로그램이 못 썼어요
// (48 MB VM에서 /tmp에 8 MB를 썼다 지우면 다음 명령이 Out of memory). 큰 파일 내용, 큰 버퍼는 여기로 와요.
// 리눅스의 vmalloc과 같은 생각이에요. 가상 주소는 L4 칸 161번(512 GiB)에서 차례로 쓰고, 돌려받은 자리는
// "더러운" 목록에 모았다가 128개가 차면 모든 CPU의 TLB를 한 번 비우고 다시 써요(커널 스택 kstack.rs와 같은 방식).
// ---------------------------------------------------------------------------

const BIG_MIN: usize = 64 * 1024;
pub const BIG_START: u64 = 0x0000_5080_0000_0000;
const BIG_END: u64 = BIG_START + (1 << 39);
const RANGES: usize = 256;
const FLUSH_AT: usize = 128;

struct Big {
    next: u64,
    clean: [(u64, u64); RANGES], // (시작, 페이지 수): 바로 다시 써도 되는 자리
    nclean: usize,
    dirty: [(u64, u64); RANGES], // 돌려받았지만 다른 CPU의 TLB에 옛 기억이 남았을 수 있는 자리
    ndirty: usize,
}

pub static BIG_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("heap-big", crate::lock::rank::HEAP_BIG);
static BIG: IrqLock<Big> = IrqLock::named(&BIG_CLASS, Big { next: BIG_START, clean: [(0, 0); RANGES], nclean: 0, dirty: [(0, 0); RANGES], ndirty: 0 });
/// 큰 조각으로 나가 있는 바이트(페이지 단위)
pub static BIG_BYTES: AtomicU64 = AtomicU64::new(0);

fn is_big(layout: Layout) -> bool {
    layout.size() >= BIG_MIN && layout.align() as u64 <= PAGE_SIZE
}

impl Big {
    fn take_va(&mut self, pages: u64) -> Option<u64> {
        if let Some(i) = self.clean[..self.nclean].iter().position(|&(_, n)| n >= pages) {
            let (start, n) = self.clean[i];
            if n == pages {
                self.nclean -= 1;
                self.clean[i] = self.clean[self.nclean];
            } else {
                self.clean[i] = (start + pages * PAGE_SIZE, n - pages);
            }
            return Some(start);
        }
        if self.ndirty >= FLUSH_AT || self.next + pages * PAGE_SIZE > BIG_END {
            self.recycle();
            if let Some(i) = self.clean[..self.nclean].iter().position(|&(_, n)| n >= pages) {
                let (start, n) = self.clean[i];
                self.clean[i] = (start + pages * PAGE_SIZE, n - pages);
                if n == pages {
                    self.nclean -= 1;
                    self.clean[i] = self.clean[self.nclean];
                }
                return Some(start);
            }
        }
        if self.next + pages * PAGE_SIZE > BIG_END {
            return None;
        }
        let start = self.next;
        self.next += pages * PAGE_SIZE;
        Some(start)
    }

    /// 모든 CPU의 TLB를 비우고 더러운 자리를 깨끗한 자리로 옮겨요.
    fn recycle(&mut self) {
        if self.ndirty == 0 {
            return;
        }
        crate::smp::shootdown(memory::kernel_l4(), None);
        memory::flush_all();
        while self.ndirty > 0 {
            if self.nclean == RANGES {
                self.join();
            }
            self.ndirty -= 1;
            let r = self.dirty[self.ndirty];
            if self.nclean < RANGES {
                self.clean[self.nclean] = r;
                self.nclean += 1;
            } // 자리가 없으면 그 가상 주소는 버려요(512 GiB라 넉넉해요).
        }
        self.join();
    }

    /// (53단계) 맞닿은 자리를 하나로 이어요. 잇지 않으면 쪼개진 조각만 남아 목록이 차고, 새 주소만 쓰게 되면서
    /// 페이지 테이블이 프로그램 실행 1000번에 1.4 MiB씩 늘었어요.
    fn join(&mut self) {
        let n = self.nclean;
        self.clean[..n].sort_unstable();
        let mut last = 0;
        for i in 1..n {
            let (start, pages) = self.clean[i];
            if self.clean[last].0 + self.clean[last].1 * PAGE_SIZE == start {
                self.clean[last].1 += pages;
            } else {
                last += 1;
                self.clean[last] = (start, pages);
            }
        }
        self.nclean = if n == 0 { 0 } else { last + 1 };
    }

    fn give_back(&mut self, start: u64, pages: u64) {
        if self.ndirty < RANGES {
            self.dirty[self.ndirty] = (start, pages);
            self.ndirty += 1;
        }
    }
}

unsafe fn big_alloc(size: usize) -> *mut u8 {
    let pages = (size as u64).div_ceil(PAGE_SIZE);
    let mut big = BIG.lock();
    let Some(start) = big.take_va(pages) else { return null_mut() };
    // (45단계 점검) grow와 같은 규칙이에요: 1 MiB까지는 커널 몫으로 남겨 둔 프레임도 써요.
    let small = size <= 1024 * 1024;
    let (alloc, map): (fn() -> Option<u64>, fn(u64, u64, u64, u64) -> _) =
        if small { (memory::alloc_frame_reserve, memory::map_reserve) } else { (memory::alloc_frame, memory::map) };
    for i in 0..pages {
        let ok = match alloc() {
            Some(frame) => map(memory::kernel_l4(), start + i * PAGE_SIZE, frame, WRITABLE | memory::NO_EXECUTE)
                .map_err(|_| memory::free_frame(frame))
                .is_ok(),
            None => false,
        };
        if !ok {
            for j in 0..i {
                if let Some(frame) = memory::unmap_local(memory::kernel_l4(), start + j * PAGE_SIZE) {
                    memory::free_frame(frame);
                }
            }
            big.give_back(start, pages);
            return null_mut();
        }
    }
    BIG_BYTES.fetch_add(pages * PAGE_SIZE, Ordering::Relaxed);
    start as *mut u8
}

unsafe fn big_free(ptr: *mut u8, size: usize) {
    let pages = (size as u64).div_ceil(PAGE_SIZE);
    let start = ptr as u64;
    let mut big = BIG.lock();
    for i in 0..pages {
        if let Some(frame) = memory::unmap_local(memory::kernel_l4(), start + i * PAGE_SIZE) {
            memory::free_frame(frame);
        }
    }
    big.give_back(start, pages);
    BIG_BYTES.fetch_sub(pages * PAGE_SIZE, Ordering::Relaxed);
}
