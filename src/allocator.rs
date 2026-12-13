//! 커널 힙: Box, Vec, String 같은 alloc 타입이 쓸 메모리.
//!
//! 1. 가상 주소 HEAP_START부터 HEAP_SIZE만큼의 페이지를 빈 프레임에 매핑해요.
//! 2. 그 구역을 나눠 주는 할당기를 `#[global_allocator]`로 등록해요.
//!    그러면 Rust의 alloc 크레이트가 메모리가 필요할 때마다 이 할당기를 불러요.
//!
//! 할당기는 가장 단순한 "범프(bump) 할당기"예요. 포인터 하나를 앞으로 밀면서
//! 나눠 주기만 하고, 하나씩 돌려받지는 않아요. 대신 빌려 간 것이 전부
//! 돌아오면(개수가 0이 되면) 맨 처음부터 다시 써요. 3단계 이후에 더 똑똑한
//! 할당기(빈 조각 목록을 관리하는 방식)로 바꿔 볼 수 있어요.

use crate::interrupts::without_interrupts;
use crate::lock::SpinLock;
use crate::memory::{FrameAllocator, Paging, PAGE_SIZE, WRITABLE};
use core::alloc::{GlobalAlloc, Layout};

/// 힙이 시작되는 가상 주소. 아무도 쓰지 않는 곳으로 골랐어요(L4 칸 160번).
pub const HEAP_START: u64 = 0x0000_5000_0000_0000;
pub const HEAP_SIZE: u64 = 128 * 1024; // 128 KiB

/// 힙 페이지들을 매핑하고 할당기를 준비해요.
pub fn init(paging: &Paging, frames: &mut FrameAllocator) -> Result<(), &'static str> {
    let mut page = HEAP_START;
    while page < HEAP_START + HEAP_SIZE {
        let frame = frames.allocate().ok_or("out of physical frames")?;
        paging.map(page, frame, WRITABLE, frames)?;
        page += PAGE_SIZE;
    }
    without_interrupts(|| {
        let mut heap = ALLOCATOR.0.lock();
        heap.start = HEAP_START;
        heap.end = HEAP_START + HEAP_SIZE;
        heap.next = HEAP_START;
    });
    Ok(())
}

pub struct BumpHeap {
    start: u64,
    end: u64,
    next: u64,              // 다음에 나눠 줄 주소
    pub live: usize,        // 아직 안 돌아온 할당 개수
    pub total_allocs: usize, // 지금까지 할당한 횟수
}

pub struct Locked(SpinLock<BumpHeap>);

#[global_allocator]
pub static ALLOCATOR: Locked = Locked(SpinLock::new(BumpHeap {
    start: 0,
    end: 0,
    next: 0,
    live: 0,
    total_allocs: 0,
}));

/// 힙 사용량: (사용 중인 바이트, 전체 바이트, 살아 있는 할당 개수, 총 할당 횟수)
pub fn stats() -> (u64, u64, usize, usize) {
    without_interrupts(|| {
        let h = ALLOCATOR.0.lock();
        (h.next - h.start, h.end - h.start, h.live, h.total_allocs)
    })
}

/// addr을 align의 배수로 올림해요. align은 항상 2의 거듭제곱이라 비트 연산으로 돼요.
fn align_up(addr: u64, align: u64) -> u64 {
    (addr + align - 1) & !(align - 1)
}

unsafe impl GlobalAlloc for Locked {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        without_interrupts(|| {
            let mut heap = self.0.lock();
            let start = align_up(heap.next, layout.align() as u64);
            let end = match start.checked_add(layout.size() as u64) {
                Some(end) if end <= heap.end => end,
                _ => return core::ptr::null_mut(), // 힙이 가득 찼어요
            };
            heap.next = end;
            heap.live += 1;
            heap.total_allocs += 1;
            start as *mut u8
        })
    }

    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {
        without_interrupts(|| {
            let mut heap = self.0.lock();
            heap.live -= 1;
            if heap.live == 0 {
                // 빌려 간 게 전부 돌아왔으니 처음부터 다시 쓸 수 있어요.
                heap.next = heap.start;
            }
        })
    }
}
