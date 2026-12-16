//! (11단계) 게으른 메모리: "약속만 해 두고, 처음 건드릴 때 프레임을 붙이는" 사용자 메모리 구역들.
//!
//! 10단계까지는 프로그램이 메모리를 달라고 하면(스택, sbrk) 그 자리에서 프레임을 다 붙였어요.
//! C 프로그램은 다르게 행동해요.
//!   - 스택: 리눅스는 스택을 8 MiB까지 자라게 해 줘요. 그런데 대부분의 프로그램은 몇십 KiB만 써요.
//!   - mmap: C 라이브러리(musl)의 malloc은 큰 덩어리를 mmap으로 받아 두고 조금씩 나눠 써요.
//!   - brk: 프로그램 끝 바로 뒤의 힙을 늘려요.
//! 처음부터 다 붙이면 메모리가 금방 바닥나요. 그래서 진짜 OS들처럼 "구역(Region)"만 적어 두고,
//! 프로그램이 그 안의 페이지를 처음 건드려서 페이지 폴트가 나면 그때 0으로 채운 프레임을 붙여요
//! (요구 페이징, demand paging). 프로그램은 아무것도 몰라요. 폴트에서 돌아가면 같은 명령이 다시 실행되고
//! 이번에는 잘 돼요.
//!
//! 페이지 테이블이 "진짜로 붙어 있는 페이지"의 기록이고, 구역 목록은 "붙여도 되는 곳"의 기록이에요.
//! 프로그램 파일(ELF)에서 올린 부분은 처음부터 붙어 있어서 구역 목록에 없어도 돼요.

use crate::memory::{self, NO_EXECUTE, PAGE_SIZE, USER, USER_END, USER_START, WRITABLE};
use crate::scheduler;
use alloc::vec::Vec;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// 사용자 스택 (아래로 자라요)
    Stack,
    /// 리눅스식 brk 힙
    Brk,
    /// mmap으로 받은 메모리
    Mmap,
    /// (27단계) MAP_SHARED: 붙일 페이지는 mmap할 때 다 붙여요. 여기서 폴트가 나면(파일 끝 뒤) 진짜 잘못이에요.
    Shared,
}

/// 구역 하나: [start, end) 범위, 붙일 때 쓸 페이지 권한.
/// flags가 0이면 PROT_NONE(아무것도 못 함): 건드리면 진짜 잘못이에요(Rust의 스택 보호 페이지 등).
#[derive(Clone, Copy, Debug)]
pub struct Region {
    pub start: u64,
    pub end: u64,
    pub flags: u64,
    pub kind: Kind,
}

/// mmap이 주소를 고를 때 찾는 범위. 우리 OS 프로그램(0x80_0000_0000)과 그 힙(0x90_0000_0000) 위,
/// 스택 아래예요. 리눅스 프로그램 파일은 0x400000(일반)이나 PIE_BASE(위치 독립)에 있어서 겹치지 않아요.
pub const MMAP_BASE: u64 = 0x0000_00a0_0000_0000;
pub const MMAP_END: u64 = 0x0000_00f0_0000_0000;

/// PROT_READ/WRITE/EXEC(리눅스 mmap, mprotect의 비트) -> 페이지 권한
pub fn prot_to_flags(prot: u64) -> u64 {
    const PROT_READ: u64 = 1;
    const PROT_WRITE: u64 = 2;
    const PROT_EXEC: u64 = 4;
    if prot & (PROT_READ | PROT_WRITE | PROT_EXEC) == 0 {
        return 0;
    }
    let mut flags = USER;
    if prot & PROT_WRITE != 0 {
        flags |= WRITABLE;
    }
    if prot & PROT_EXEC == 0 {
        flags |= NO_EXECUTE;
    }
    flags
}

pub fn page_down(a: u64) -> u64 {
    a & !(PAGE_SIZE - 1)
}

pub fn page_up(a: u64) -> u64 {
    (a + PAGE_SIZE - 1) & !(PAGE_SIZE - 1)
}

/// 구역 목록에서 [start, end)를 빼요. 걸친 구역은 잘라서 남는 부분만 남겨요.
pub fn remove_range(regions: &mut Vec<Region>, start: u64, end: u64) {
    let mut out = Vec::with_capacity(regions.len() + 1);
    for r in regions.drain(..) {
        if r.end <= start || r.start >= end {
            out.push(r);
            continue;
        }
        if r.start < start {
            out.push(Region { end: start, ..r });
        }
        if r.end > end {
            out.push(Region { start: end, ..r });
        }
    }
    out.sort_by_key(|r| r.start);
    *regions = out;
}

/// 구역 하나를 넣어요(겹치는 부분은 먼저 빼요).
pub fn insert(regions: &mut Vec<Region>, region: Region) {
    remove_range(regions, region.start, region.end);
    regions.push(region);
    regions.sort_by_key(|r| r.start);
}

/// [start, end) 안의 구역들 권한을 바꿔요(mprotect).
pub fn set_flags(regions: &mut Vec<Region>, start: u64, end: u64, flags: u64) {
    let mut changed = Vec::new();
    for r in regions.iter() {
        if r.end > start && r.start < end {
            changed.push(Region { start: r.start.max(start), end: r.end.min(end), flags, kind: r.kind });
        }
    }
    for r in changed {
        insert(regions, r);
    }
}

/// [MMAP_BASE, MMAP_END)에서 len바이트가 들어가는 첫 빈자리. 구역 사이에 가드로 한 페이지씩 띄워요.
/// (14단계) base부터 찾아요(ASLR로 프로그램마다 달라요). 거기서 못 찾으면 MMAP_BASE부터 다시 찾아요.
pub fn find_gap(regions: &[Region], len: u64, base: u64) -> Option<u64> {
    find_gap_from(regions, len, base.clamp(MMAP_BASE, MMAP_END)).or_else(|| find_gap_from(regions, len, MMAP_BASE))
}

fn find_gap_from(regions: &[Region], len: u64, base: u64) -> Option<u64> {
    let mut candidate = base;
    for r in regions.iter().filter(|r| r.end > base && r.start < MMAP_END) {
        if r.start >= candidate + len + PAGE_SIZE {
            break;
        }
        candidate = candidate.max(r.end + PAGE_SIZE);
    }
    (candidate + len <= MMAP_END).then_some(candidate)
}

/// 페이지 폴트(또는 커널이 사용자 버퍼를 확인할 때)에 불러요: address가 게으른 구역 안이고
/// 그 접근이 허락된 것이면 0으로 채운 프레임을 붙이고 true. 아니면 false(진짜 잘못된 접근).
/// write: 쓰기였나요, exec: 명령 실행이었나요.
pub fn fault_in(address: u64, write: bool, exec: bool) -> bool {
    // (13단계) 스레드들이 같은 주소 공간을 쓰니, "이미 붙어 있나 확인"과 "붙이기" 사이에 다른 스레드가 끼어들지 않게
    // 인터럽트를 끈 채로 해요(CPU가 하나라 이걸로 충분해요).
    crate::interrupts::without_interrupts(|| fault_in_locked(address, write, exec))
}

fn fault_in_locked(address: u64, write: bool, exec: bool) -> bool {
    if !(USER_START..USER_END).contains(&address) {
        return false;
    }
    let page = page_down(address);
    let found = scheduler::with_current(|t| {
        let user = t.user.as_ref()?;
        let mm = user.mm();
        let r = mm.regions.iter().find(|r| r.start <= address && address < r.end)?;
        Some((user.l4, r.flags, r.kind))
    });
    let Some((l4, flags, kind)) = found else { return false };
    if kind == Kind::Shared || flags == 0 || (write && flags & WRITABLE == 0) || (exec && flags & NO_EXECUTE != 0) {
        return false;
    }
    if memory::translate(l4, page).is_some() {
        return false; // 이미 붙어 있는데 폴트가 났다면 권한 문제예요(여기서 고칠 일이 아니에요).
    }
    let Some(frame) = memory::alloc_zeroed_frame() else {
        crate::serial_println!("[vm] #{} 프레임이 모자라서 {:#x}에 페이지를 붙이지 못했어요", scheduler::current_id(), page);
        return false;
    };
    if memory::map(l4, page, frame, flags).is_err() {
        memory::free_frame(frame);
        return false;
    }
    scheduler::with_current(|t| {
        if let Some(u) = t.user.as_mut() {
            u.mm().pages += 1;
        }
    });
    true
}

/// [start, end)에 붙어 있는 페이지를 모두 떼요(munmap, brk 줄이기). 뗀 페이지 수를 돌려줘요.
pub fn unmap_range(l4: u64, start: u64, end: u64) -> usize {
    let mut removed = 0;
    let mut page = page_down(start);
    while page < end {
        if memory::unmap_user(l4, page) {
            removed += 1;
        }
        page += PAGE_SIZE;
    }
    scheduler::with_current(|t| {
        if let Some(u) = t.user.as_mut() {
            let mut mm = u.mm();
            mm.pages = mm.pages.saturating_sub(removed);
        }
    });
    removed
}
