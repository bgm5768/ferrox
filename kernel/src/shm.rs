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
//! (45단계 점검) 표만 들고 있는(아무도 안 붙인) 프레임은 언제든 돌려줄 수 있어요(reclaim). 파일 내용과 같거나, 다르면
//! 파일에 옮겨 적고 버려요. 메모리가 모자랄 때(OOM으로 프로세스를 끝내기 전에)와 표가 RAM의 1/8을 넘을 때 해요.
//! 그래서 큰 파일을 붙였다 떼는 것만으로 메모리를 두 배로 잡아 둘 수 없어요.
//! 표를 바꾸는 일(넣기, 빼기, 파일 쓰기 따라 하기)은 모두 램디스크 락(FS)을 쥔 채로 해요. 안 그러면 파일을 읽어
//! 프레임을 채우는 사이에 다른 CPU가 파일에 쓴 것이 프레임에 빠져요.
//!
//! 한계: 램디스크(/, /tmp, /run, /dev/shm) 파일만 MAP_SHARED로 쓸 수 있어요. 디스크(/disk) 파일은
//! 읽기 전용 MAP_SHARED만 되고(복사본), 쓰기 가능 MAP_SHARED는 ENODEV예요.

use crate::lock::IrqLock;
use crate::memory::{self, PAGE_SIZE};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

pub static CACHE_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("shm-pages", crate::lock::rank::SHM);
/// 표 한 칸
#[derive(Clone, Copy)]
struct Entry {
    frame: u64,
    /// MAP_SHARED로 붙인 적이 있어요. 메모리로 쓴 내용이 파일에는 아직 없을 수 있어서, 버리기 전에 옮겨 적어요.
    shared: bool,
}

/// (램디스크 아이노드, 페이지 번호) -> 프레임. 고칠 때는 FS 락을 먼저 쥐어요.
static CACHE: IrqLock<BTreeMap<(usize, u64), Entry>> = IrqLock::named(&CACHE_CLASS, BTreeMap::new());
/// 통계: 지금 표에 있는 프레임 수는 CACHE.len(), 붙인 횟수는 여기
pub static MAPPED: AtomicU64 = AtomicU64::new(0);
/// 통계: 표에서 돌려준 프레임 수(/proc/vmstat의 pgsteal)
pub static RECLAIMED: AtomicU64 = AtomicU64::new(0);
/// 표가 이만큼(페이지) 커지면 안 쓰는 것을 돌려줘요.
static TRIM_AT: AtomicUsize = AtomicUsize::new(0);
/// reclaim이 다음에 볼 자리(늘 처음부터 보면 같은 것만 보니까요)
static CURSOR: IrqLock<(usize, u64)> = IrqLock::named(&CURSOR_CLASS, (0, 0));
static CURSOR_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("shm-cursor", crate::lock::rank::SHM_CURSOR);
/// 락을 한 번 쥐고 다루는 페이지 수(그동안 인터럽트가 꺼져 있어요)
const BATCH: usize = 64;

/// 지금 표에 있는 프레임 수(/proc/meminfo의 Mapped)
pub fn pages() -> usize {
    CACHE.lock().len()
}

/// 표만 들고 있어서 돌려줄 수 있는 프레임 수(/proc/meminfo의 MemAvailable, SReclaimable)
pub fn idle_pages() -> usize {
    CACHE.lock().values().filter(|e| !memory::frame_shared(e.frame)).count()
}

/// 파일 ino의 first번째부터 n페이지(BATCH까지)의 프레임을 out에 넣어요. 표에 없으면 파일 내용으로 만들어 표에 넣어요.
/// 받은 프레임은 부른 쪽 몫(share)이 하나씩 늘어 있어요. 그대로 페이지 표에 붙이면 돼요.
/// 프레임이 모자라거나 파일이 없으면 받은 데까지만 넣고 false. shared: MAP_SHARED로 붙이나요.
pub fn file_pages(ino: usize, first: u64, n: usize, shared: bool, out: &mut Vec<u64>) -> bool {
    out.clear();
    let mut spare = Vec::new();
    let mut complete = true;
    {
        let guard = crate::fs::FS.lock();
        let Some(ram) = guard.as_ref() else { return false };
        let mut cache = CACHE.lock();
        for page in first..first + n.min(BATCH) as u64 {
            if let Some(e) = cache.get_mut(&(ino, page)) {
                e.shared |= shared;
                out.push(e.frame);
                continue;
            }
            let Some(frame) = memory::alloc_zeroed_frame() else {
                complete = false;
                break;
            };
            let buf = unsafe { core::slice::from_raw_parts_mut(memory::phys_to_virt(frame) as *mut u8, PAGE_SIZE as usize) };
            if ram.read(ino, (page * PAGE_SIZE) as usize, buf).is_err() {
                spare.push(frame);
                complete = false;
                break;
            }
            cache.insert((ino, page), Entry { frame, shared });
            out.push(frame);
        }
        memory::share_frames(out);
    }
    MAPPED.fetch_add(out.len() as u64, Ordering::Relaxed);
    for f in spare {
        memory::free_frame(f);
    }
    complete
}

/// n페이지를 곧 써요. 빈 프레임이 모자라면 표에서 먼저 돌려받아요. 락을 쥐지 않고 불러요.
pub fn make_room(n: usize) {
    let limit = trim_limit();
    let held = pages();
    if held <= limit {
        TRIM_AT.store(limit, Ordering::Relaxed);
    } else if held > TRIM_AT.load(Ordering::Relaxed) {
        reclaim(held - limit / 2);
        // 다 붙어 있어서 못 줄였으면, 그보다 더 커질 때까지는 다시 훑지 않아요.
        TRIM_AT.store((pages() + limit / 4).max(limit), Ordering::Relaxed);
    }
    let want = n.saturating_add(ROOM);
    let free = memory::free_frames();
    if free < want && held > 0 {
        reclaim(want - free);
    }
}

/// 곧 쓸 것 말고도 이만큼은 비워 둬요(페이지 표, 커널 힙).
const ROOM: usize = 256;

fn trim_limit() -> usize {
    (memory::frame_stats().1 / PAGE_SIZE / 8) as usize
}

/// 표만 들고 있는 프레임을 want개까지 돌려줘요. 돌려준 수. 락을 쥐지 않고 불러요.
pub fn reclaim(want: usize) -> usize {
    let mut done = 0;
    let mut left = pages(); // 많아야 한 바퀴
    while done < want && left > 0 {
        let mut gone = Vec::with_capacity(BATCH);
        {
            let mut guard = crate::fs::FS.lock();
            let Some(ram) = guard.as_mut() else { return done };
            let mut cursor = CURSOR.lock();
            let mut cache = CACHE.lock();
            let mut some: Vec<((usize, u64), Entry)> = cache.range(*cursor..).take(BATCH).map(|(k, e)| (*k, *e)).collect();
            if some.is_empty() {
                some = cache.iter().take(BATCH).map(|(k, e)| (*k, *e)).collect();
            }
            let Some(last) = some.last() else { return done };
            *cursor = (last.0 .0, last.0 .1 + 1);
            left = left.saturating_sub(some.len());
            for (key, e) in some {
                if done + gone.len() >= want {
                    break;
                }
                if memory::frame_shared(e.frame) {
                    continue; // 누가 붙이고 있어요.
                }
                if e.shared {
                    let page = unsafe { core::slice::from_raw_parts(memory::phys_to_virt(e.frame) as *const u8, PAGE_SIZE as usize) };
                    if !ram.settle(key.0, (key.1 * PAGE_SIZE) as usize, page) {
                        continue; // 옮겨 적을 메모리가 없어요. 그대로 둬요.
                    }
                }
                cache.remove(&key);
                gone.push(e.frame);
            }
        }
        done += gone.len();
        for f in gone {
            memory::release_frame(f);
        }
    }
    RECLAIMED.fetch_add(done as u64, Ordering::Relaxed);
    done
}

/// 이 파일에 표에 든 페이지가 있나요? (read/write가 빨리 지나가려고)
fn has_pages(cache: &BTreeMap<(usize, u64), Entry>, ino: usize) -> bool {
    cache.range((ino, 0)..=(ino, u64::MAX)).next().is_some()
}

/// (51단계) MAP_SHARED로 붙인 적이 있는 파일인가요? 그런 파일은 커널 몰래(메모리에 바로) 바뀔 수 있어요.
pub fn has(ino: usize) -> bool {
    // (45단계) 표에는 MAP_PRIVATE로만 붙인 페이지도 있어요. 그건 아무도 몰래 못 바꿔요.
    CACHE.lock().range((ino, 0)..=(ino, u64::MAX)).any(|(_, e)| e.shared)
}

/// (FS 락을 쥔 채로 불러요) read(): 파일에서 읽은 buf(파일의 offset부터) 위에, 표에 든 페이지 내용을 덮어요.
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
    for (&(_, page), &Entry { frame, .. }) in cache.range((ino, first)..=(ino, last)) {
        copy_page_part(page, frame, offset, buf.len(), |page_off, buf_off, n| unsafe {
            core::ptr::copy_nonoverlapping((memory::phys_to_virt(frame) + page_off as u64) as *const u8, buf[buf_off..].as_mut_ptr(), n)
        });
    }
}

/// (FS 락을 쥔 채로 불러요) write(): 파일에 쓴 bytes(파일의 offset부터)를 표에 든 페이지에도 써요.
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
    for (&(_, page), &Entry { frame, .. }) in cache.range((ino, first)..=(ino, last)) {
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

/// (FS 락을 쥔 채로 불러요) 파일 길이가 len이 됐어요: 끝 뒤의 페이지는 표에서 빼고(붙인 사람은 그대로 들고 있어요),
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
                gone.push(f.frame);
            }
        }
        if len as u64 % PAGE_SIZE != 0 {
            if let Some(&Entry { frame, .. }) = cache.get(&(ino, len as u64 / PAGE_SIZE)) {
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
    for (&(_, page), &Entry { frame, .. }) in cache.range((ino, 0)..=(ino, u64::MAX)) {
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
    for (&(_, page), &Entry { frame, .. }) in cache.range((ino, 0)..=(ino, u64::MAX)) {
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

/// (48단계) 이 파일을 MAP_SHARED로 붙인 주소 공간이 남아 있나요? (memfd에 쓰기 봉인을 붙이기 전에 봐요)
pub fn mapped(ino: usize) -> bool {
    CACHE.lock().range((ino, 0)..=(ino, u64::MAX)).any(|(_, e)| e.shared && memory::frame_shared(e.frame))
}
