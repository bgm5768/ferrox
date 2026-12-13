//! (9단계) 사용자 힙: Vec, String, Box를 쓸 수 있게 해 주는 메모리 할당기.
//!
//! 8단계까지 사용자 프로그램에는 힙이 없어서 모든 버퍼가 고정 크기였어요.
//! 패키지 관리자는 크기를 미리 알 수 없는 것(내려받은 패키지, 저장소 색인)을 다뤄야 해서 힙을 만들었어요.
//!
//! 두 층으로 되어 있어요.
//!   1. 커널: sbrk 시스템 호출(43번). "힙 끝을 n바이트 올려 줘" 하면 페이지를 붙여 주고 옛 끝 주소를 돌려줘요.
//!      힙은 0x90_0000_0000에서 시작해 위로 자라요(최대 16 MiB).
//!   2. 여기: 커널에서 큰 덩어리(최소 64 KiB)를 받아 와서 작게 잘라 나눠 주는 "빈 칸 목록" 할당기.
//!
//! 빈 칸 목록: 비어 있는 덩어리들을 주소 순서로 이은 연결 리스트예요. 각 빈 덩어리의 맨 앞 16바이트에
//! (크기, 다음 빈 덩어리 주소)를 적어 둬요. 빈 곳에 적으니 따로 메모리가 필요 없어요.
//!
//!   alloc:   목록을 앞에서부터 보면서 들어갈 만한 첫 덩어리를 찾아요(first fit). 남는 뒷부분은 다시 빈 칸으로.
//!            못 찾으면 sbrk로 커널에게 더 받아 와요.
//!   dealloc: 덩어리를 주소 순서 자리에 다시 끼우고, 바로 앞뒤의 빈 덩어리와 붙어 있으면 하나로 합쳐요.
//!            (안 합치면 작은 조각만 잔뜩 남아서 큰 할당이 실패해요. 이걸 "단편화"라고 해요.)
//!
//! 나눠 준 덩어리 바로 앞 16바이트에는 (덩어리 시작 주소, 덩어리 크기)를 적어 둬요. dealloc할 때
//! 그걸 보고 원래 덩어리를 되찾아요. 사용자 프로그램에는 스레드가 없어서 잠금 없이 써도 안전해요.
//! 돌려받은 메모리를 커널에 돌려주지는 않아요. 프로세스가 끝나면 커널이 주소 공간과 함께 한꺼번에 거둬요.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr;

/// 커널에게 한 번에 받아 오는 최소 크기
const GROW_MIN: usize = 64 * 1024;
/// 모든 덩어리는 16바이트 단위예요(헤더도 16바이트).
const UNIT: usize = 16;
/// 빈 칸으로 남길 최소 크기. 이보다 작은 자투리는 그냥 붙여서 나눠 줘요.
const MIN_FREE: usize = 32;

/// 빈 덩어리의 맨 앞에 적는 정보
struct FreeBlock {
    size: usize,
    next: *mut FreeBlock,
}

pub struct Heap {
    /// 빈 칸 목록의 첫 덩어리 (주소 순서)
    head: UnsafeCell<*mut FreeBlock>,
    /// 지금까지 커널에서 받은 바이트 수와, 나눠 주고 아직 안 돌려받은 바이트 수 (heap 정보용)
    stats: UnsafeCell<(usize, usize)>,
}

// 스레드가 없는 프로그램이라 여러 곳에서 동시에 만질 일이 없어요.
unsafe impl Sync for Heap {}

#[global_allocator]
pub static HEAP: Heap = Heap { head: UnsafeCell::new(ptr::null_mut()), stats: UnsafeCell::new((0, 0)) };

fn align_up(x: usize, align: usize) -> usize {
    (x + align - 1) & !(align - 1)
}

/// sbrk(n): 힙 끝을 n바이트 올리고 옛 끝을 받아요. 실패하면 None.
pub fn sbrk(increment: usize) -> Option<usize> {
    let r = crate::syscall(crate::nr::SBRK, increment as u64, 0, 0, 0);
    if r < 0 { None } else { Some(r as usize) }
}

impl Heap {
    /// (커널에서 받은 바이트, 지금 쓰는 바이트)
    pub fn stats(&self) -> (usize, usize) {
        unsafe { *self.stats.get() }
    }

    /// 빈 덩어리 [start, start+size)를 주소 순서 자리에 넣고 앞뒤 이웃과 합쳐요.
    unsafe fn insert_free(&self, start: usize, size: usize) {
        unsafe {
            let head = self.head.get();
            let mut prev: *mut FreeBlock = ptr::null_mut();
            let mut cur = *head;
            while !cur.is_null() && (cur as usize) < start {
                prev = cur;
                cur = (*cur).next;
            }
            let block = start as *mut FreeBlock;
            block.write(FreeBlock { size, next: cur });
            if prev.is_null() {
                *head = block;
            } else {
                (*prev).next = block;
            }
            // 뒤 이웃과 붙어 있으면 합쳐요.
            if !cur.is_null() && start + size == cur as usize {
                (*block).size += (*cur).size;
                (*block).next = (*cur).next;
            }
            // 앞 이웃과 붙어 있으면 합쳐요.
            if !prev.is_null() && prev as usize + (*prev).size == start {
                (*prev).size += (*block).size;
                (*prev).next = (*block).next;
            }
        }
    }

    /// 목록에서 들어갈 자리를 찾아 잘라 줘요. 못 찾으면 null.
    unsafe fn take(&self, size: usize, align: usize) -> *mut u8 {
        unsafe {
            let head = self.head.get();
            let mut prev: *mut FreeBlock = ptr::null_mut();
            let mut cur = *head;
            while !cur.is_null() {
                let start = cur as usize;
                let block_size = (*cur).size;
                // 돌려줄 주소: 헤더(16바이트) 뒤에서 align을 맞춘 곳
                let user = align_up(start + UNIT, align);
                let end = align_up(user + size, UNIT);
                if end <= start + block_size {
                    let next = (*cur).next;
                    // 목록에서 이 덩어리를 빼요.
                    if prev.is_null() { *head = next } else { (*prev).next = next }
                    // 뒤에 넉넉히 남으면 다시 빈 칸으로 돌려놔요.
                    let mut used = block_size;
                    if start + block_size - end >= MIN_FREE {
                        used = end - start;
                        self.insert_free(end, start + block_size - end);
                    }
                    // 헤더: (덩어리 시작, 덩어리 크기)
                    let header = (user - UNIT) as *mut usize;
                    header.write(start);
                    header.add(1).write(used);
                    (*self.stats.get()).1 += used;
                    return user as *mut u8;
                }
                prev = cur;
                cur = (*cur).next;
            }
            ptr::null_mut()
        }
    }
}

unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe {
            let align = layout.align().max(UNIT);
            let size = layout.size().max(1);
            let p = self.take(size, align);
            if !p.is_null() {
                return p;
            }
            // 모자라요. 커널에서 더 받아 와요(정렬 여유와 헤더까지 넉넉히).
            let want = align_up((size + align + UNIT).max(GROW_MIN), 4096);
            let Some(old_end) = sbrk(want) else { return ptr::null_mut() };
            (*self.stats.get()).0 += want;
            self.insert_free(old_end, want);
            self.take(size, align)
        }
    }

    unsafe fn dealloc(&self, p: *mut u8, _layout: Layout) {
        unsafe {
            let header = (p as usize - UNIT) as *const usize;
            let start = header.read();
            let size = header.add(1).read();
            (*self.stats.get()).1 -= size;
            self.insert_free(start, size);
        }
    }
}
