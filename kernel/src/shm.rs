//! (27단계) 같이 쓰는 메모리: mmap(MAP_SHARED).
//!
//! 26단계까지 mmap은 언제나 "내 몫의 복사본"이었어요. 파일을 MAP_SHARED로 붙여도 내용을 복사해 넣었고,
//! 익명 MAP_SHARED도 fork하면 copy-on-write로 갈라졌어요. 그래서 두 프로세스가 같은 메모리를 볼 수 없었어요.
//! Python의 multiprocessing은 바로 이걸 써요. 잠금(세마포어)은 musl의 sem_open이 /dev/shm의 파일을
//! MAP_SHARED로 붙여서 만들고, 그 안의 futex로 다른 프로세스를 깨워요. 공유 값(Value, Array)도 같은 식이에요.
//!
//! 방법: 램디스크 파일의 페이지마다 "진짜 프레임" 하나를 정해 두는 표(CACHE)를 둬요.
//!   - MAP_SHARED로 파일을 붙이면, 그 페이지의 프레임이 표에 없으면 파일 내용으로 하나 만들고,
//!     있으면 그걸 그대로 내 주소 공간에 붙여요. 그래서 같은 파일을 붙인 모든 프로세스가 같은 프레임을 봐요.
//!   - 표에 프레임이 있는 페이지는 그 프레임이 진짜 내용이에요. read()는 파일 내용 위에 프레임을 덮어서 읽고,
//!     write()는 파일과 프레임 둘 다에 써요. 그래서 메모리로 쓴 것과 read/write가 서로 보여요.
//!   - 페이지 표 칸에는 SHARED_MAP 표시를 켜요. fork는 이 페이지를 copy-on-write로 바꾸지 않고 그대로 나눠요.
//!   - 프레임의 "몇 명이 쓰는지"(memory.rs의 share/release)는 표가 하나, 붙인 주소 공간마다 하나예요.
//!     파일이 지워지거나(마지막으로 닫힐 때) 짧아지면 표의 몫을 내려놔요. 마지막 사용자가 떼면 반납돼요.
//! 익명 MAP_SHARED는 표 없이, mmap할 때 0으로 찬 프레임을 다 붙여 두고(fork 뒤에 붙이면 갈라지니까요) SHARED_MAP으로 표시해요.
//!
//! 한계: 램디스크(/, /tmp, /run, /dev/shm) 파일만 MAP_SHARED로 쓸 수 있어요. 디스크(/disk) 파일은
//! 읽기 전용 MAP_SHARED만 되고(복사본), 쓰기 가능 MAP_SHARED는 ENODEV예요.

use crate::lock::IrqLock;
use crate::memory::{self, PAGE_SIZE};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

pub static CACHE_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("shm-pages", crate::lock::rank::SHM);
/// (램디스크 아이노드, 페이지 번호) -> 프레임
static CACHE: IrqLock<BTreeMap<(usize, u64), u64>> = IrqLock::named(&CACHE_CLASS, BTreeMap::new());
/// 통계: 지금 표에 있는 프레임 수는 CACHE.len(), 붙인 횟수는 여기
pub static MAPPED: AtomicU64 = AtomicU64::new(0);

/// 지금 표에 있는 프레임 수(/proc/meminfo의 Shmem)
pub fn pages() -> usize {
    CACHE.lock().len()
}

/// 파일 ino의 page번째 페이지 프레임. 없으면 파일 내용으로 만들어 표에 넣어요.
/// 받은 프레임은 부른 쪽 몫(share)이 하나 늘어 있어요. 그대로 페이지 표에 붙이면 돼요.
pub fn file_page(ino: usize, page: u64) -> Option<u64> {
    if let Some(&frame) = CACHE.lock().get(&(ino, page)) {
        memory::share_frame(frame);
        return Some(frame);
    }
    // 락 순서(램디스크 -> 이 표)를 지키려고 파일 내용은 표 락 밖에서 읽어요.
    let frame = memory::alloc_zeroed_frame()?;
    let buf = unsafe { core::slice::from_raw_parts_mut(memory::phys_to_virt(frame) as *mut u8, PAGE_SIZE as usize) };
    let _ = crate::vfs::read_ram_raw(ino, (page * PAGE_SIZE) as usize, buf);
    let mut cache = CACHE.lock();
    if let Some(&other) = cache.get(&(ino, page)) {
        // 그 사이 다른 CPU가 먼저 만들었어요. 그걸 써요.
        drop(cache);
        memory::free_frame(frame);
        memory::share_frame(other);
        return Some(other);
    }
    cache.insert((ino, page), frame);
    memory::share_frame(frame);
    MAPPED.fetch_add(1, Ordering::Relaxed);
    Some(frame)
}

/// 이 파일에 표에 든 페이지가 있나요? (read/write가 빨리 지나가려고)
fn has_pages(cache: &BTreeMap<(usize, u64), u64>, ino: usize) -> bool {
    cache.range((ino, 0)..=(ino, u64::MAX)).next().is_some()
}

/// read(): 파일에서 읽은 buf(파일의 offset부터) 위에, 표에 든 페이지 내용을 덮어요.
pub fn overlay_read(ino: usize, offset: usize, buf: &mut [u8]) {
    if buf.is_empty() {
        return;
    }
    let cache = CACHE.lock();
    if cache.is_empty() || !has_pages(&cache, ino) {
        return;
    }
    let first = offset as u64 / PAGE_SIZE;
    let last = (offset + buf.len() - 1) as u64 / PAGE_SIZE;
    for (&(_, page), &frame) in cache.range((ino, first)..=(ino, last)) {
        copy_page_part(page, frame, offset, buf.len(), |page_off, buf_off, n| unsafe {
            core::ptr::copy_nonoverlapping((memory::phys_to_virt(frame) + page_off as u64) as *const u8, buf[buf_off..].as_mut_ptr(), n)
        });
    }
}

/// write(): 파일에 쓴 bytes(파일의 offset부터)를 표에 든 페이지에도 써요.
pub fn write_through(ino: usize, offset: usize, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let cache = CACHE.lock();
    if cache.is_empty() || !has_pages(&cache, ino) {
        return;
    }
    let first = offset as u64 / PAGE_SIZE;
    let last = (offset + bytes.len() - 1) as u64 / PAGE_SIZE;
    for (&(_, page), &frame) in cache.range((ino, first)..=(ino, last)) {
        copy_page_part(page, frame, offset, bytes.len(), |page_off, buf_off, n| unsafe {
            core::ptr::copy_nonoverlapping(bytes[buf_off..].as_ptr(), (memory::phys_to_virt(frame) + page_off as u64) as *mut u8, n)
        });
    }
}

/// 페이지 page와 [offset, offset+len)이 겹치는 부분: (페이지 안 위치, 버퍼 안 위치, 길이)로 f를 불러요.
fn copy_page_part(page: u64, _frame: u64, offset: usize, len: usize, f: impl FnOnce(usize, usize, usize)) {
    let page_start = (page * PAGE_SIZE) as usize;
    let start = offset.max(page_start);
    let end = (offset + len).min(page_start + PAGE_SIZE as usize);
    if start < end {
        f(start - page_start, start - offset, end - start);
    }
}

/// 파일 길이가 len이 됐어요: 끝 뒤의 페이지는 표에서 빼고(붙인 사람은 그대로 들고 있어요),
/// 끝이 걸친 페이지는 끝 뒤를 0으로 채워요(다시 늘렸을 때 옛 내용이 보이지 않게요).
pub fn truncate(ino: usize, len: usize) {
    let mut gone = Vec::new();
    {
        let mut cache = CACHE.lock();
        if cache.is_empty() || !has_pages(&cache, ino) {
            return;
        }
        let keep = (len as u64).div_ceil(PAGE_SIZE);
        let drop: Vec<(usize, u64)> = cache.range((ino, keep)..=(ino, u64::MAX)).map(|(k, _)| *k).collect();
        for k in drop {
            if let Some(f) = cache.remove(&k) {
                gone.push(f);
            }
        }
        if len as u64 % PAGE_SIZE != 0 {
            if let Some(&frame) = cache.get(&(ino, len as u64 / PAGE_SIZE)) {
                let from = len as u64 % PAGE_SIZE;
                unsafe { core::ptr::write_bytes((memory::phys_to_virt(frame) + from) as *mut u8, 0, (PAGE_SIZE - from) as usize) };
            }
        }
    }
    for f in gone {
        memory::release_frame(f);
    }
}

/// 파일이 진짜로 지워졌어요(램디스크가 아이노드를 반납할 때): 표의 몫을 모두 내려놔요.
pub fn forget(ino: usize) {
    truncate(ino, 0);
}

/// (50단계) 표에 든 페이지의 내용을 파일로 옮겨요. 붙어 있는 동안은 프레임이 진짜 내용이라서, 파일의 옛 내용을 남기거나
/// 맞바꾸기 전에 불러야 메모리로만 쓴 것도 함께 남아요. 파일의 시각은 안 바꿔요. 표에 든 페이지가 없으면 아무 일도 안 해요.
/// ENOSPC는 initrd를 가리키던 파일을 힙으로 옮길 메모리가 없을 때뿐이에요.
/// 램디스크 락을 이미 쥐고 있으면 sync_back_in을 쓰세요.
pub fn sync_back(ino: usize) -> Result<(), crate::syscall::SysError> {
    match crate::fs::FS.lock().as_mut() {
        Some(fs) => sync_back_in(fs, ino),
        None => Ok(()),
    }
}

/// sync_back과 같아요. 램디스크 락을 쥔 채로 불러요(락 순서: 램디스크 -> 이 표).
pub fn sync_back_in(fs: &mut crate::fs::FileSystem, ino: usize) -> Result<(), crate::syscall::SysError> {
    let cache = CACHE.lock();
    if cache.is_empty() || !has_pages(&cache, ino) {
        return Ok(());
    }
    // 다른 CPU의 프로세스가 그 사이에도 프레임에 쓸 수 있어서, 한 장씩 옮겨 와서 견줘요.
    let mut page_copy = [0u8; PAGE_SIZE as usize];
    for (&(_, page), &frame) in cache.range((ino, 0)..=(ino, u64::MAX)) {
        unsafe { core::ptr::copy_nonoverlapping(memory::phys_to_virt(frame) as *const u8, page_copy.as_mut_ptr(), page_copy.len()) };
        fs.undo_patch(ino, (page * PAGE_SIZE) as usize, &page_copy)?;
    }
    Ok(())
}

/// (50단계) 파일 내용이 통째로 바뀌었어요(되돌리기): 새 끝 뒤의 페이지는 표에서 빼고(truncate와 같아요),
/// 남은 페이지는 파일 내용으로 다시 채워요. 붙여 둔 프로세스도 되돌린 내용을 봐요.
/// 램디스크 락을 이미 쥐고 있으면 refresh_in을 쓰세요.
pub fn refresh(ino: usize) {
    if let Some(fs) = crate::fs::FS.lock().as_ref() {
        refresh_in(fs, ino);
    }
}

/// refresh와 같아요. 램디스크 락을 쥔 채로 불러요.
pub fn refresh_in(fs: &crate::fs::FileSystem, ino: usize) {
    let data = fs.data(ino).unwrap_or(&[]);
    truncate(ino, data.len()); // 끝이 걸친 페이지의 끝 뒤도 여기서 0이 돼요.
    let cache = CACHE.lock();
    for (&(_, page), &frame) in cache.range((ino, 0)..=(ino, u64::MAX)) {
        let from = ((page * PAGE_SIZE) as usize).min(data.len());
        let part = &data[from..(from + PAGE_SIZE as usize).min(data.len())];
        unsafe { core::ptr::copy_nonoverlapping(part.as_ptr(), memory::phys_to_virt(frame) as *mut u8, part.len()) };
    }
}

/// 익명 MAP_SHARED: 0으로 찬 프레임 하나(부른 쪽 몫 하나).
pub fn anon_page() -> Option<u64> {
    MAPPED.fetch_add(1, Ordering::Relaxed);
    memory::alloc_zeroed_frame()
}
