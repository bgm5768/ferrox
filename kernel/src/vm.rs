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
    /// (48단계) 파일의 개인 사본(MAP_PRIVATE). 내용은 mmap할 때 복사했어요. Mmap과 다른 점은 madvise·mremap이 봐요.
    File,
    /// (48단계) MAP_SHARED인데 쓸 수 없는 번호로 붙인 것(또는 쓰기가 봉인된 memfd): 나중에 mprotect로도 쓰기를 못 켜요.
    /// 같은 프레임을 보고 있어서, 켜 주면 읽기만 되는 파일을 고칠 수 있게 돼요.
    SharedRo,
}

impl Kind {
    /// (48단계) 다른 곳과 같은 프레임을 보는 매핑인가요?
    pub fn is_shared(self) -> bool {
        matches!(self, Kind::Shared | Kind::SharedRo)
    }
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

/// (51단계) 넘치면 맨 위 페이지에서 멈춰요. 그런 크기는 부른 쪽의 범위 검사(checked_add, USER_END)에 걸려요.
pub fn page_up(a: u64) -> u64 {
    a.saturating_add(PAGE_SIZE - 1) & !(PAGE_SIZE - 1)
}

/// 한 프로세스가 가질 수 있는 구역 수(리눅스 vm.max_map_count의 기본값). 넘으면 ENOMEM이에요.
pub const MAX_REGIONS: usize = 65530;

/// (45단계 점검) 구역 목록이 n개 더 늘어도 되나요? 목록을 고치기 전에 불러요. 메모리가 바닥났거나 너무 많으면 false이고,
/// 부른 쪽은 ENOMEM으로 거절해요. 작은 mmap을 만 번 넘게 하는 프로그램(`tail /dev/zero`)이 메모리를 다 쓰면
/// 목록을 옮길 자리를 못 받아 커널이 멈추던 것을 고쳤어요.
pub fn room(regions: &mut Vec<Region>, n: usize) -> bool {
    regions.len() + n <= MAX_REGIONS && regions.try_reserve(n).is_ok()
}

/// 구역 목록에서 [start, end)를 빼요. 걸친 구역은 잘라서 남는 부분만 남겨요.
/// 목록은 늘 주소 순서이고 겹치지 않아요. 가운데를 잘라 내면 하나 늘 수 있으니 room(1)을 먼저 봐요.
pub fn remove_range(regions: &mut Vec<Region>, start: u64, end: u64) {
    if start >= end {
        return;
    }
    // [first, last)가 걸친 구역들이에요.
    let first = regions.partition_point(|r| r.end <= start);
    let last = first + regions[first..].partition_point(|r| r.start < end);
    if first == last {
        return;
    }
    let head = Region { end: start, ..regions[first] };
    let tail = Region { start: end, ..regions[last - 1] };
    let left = [head, tail].into_iter().filter(|r| r.start < r.end);
    regions.splice(first..last, left);
}

/// 구역 하나를 넣어요(겹치는 부분은 먼저 빼요). 둘까지 늘 수 있으니 room(2)를 먼저 봐요.
pub fn insert(regions: &mut Vec<Region>, region: Region) {
    remove_range(regions, region.start, region.end);
    let at = regions.partition_point(|r| r.start < region.start);
    regions.insert(at, region);
}

/// at을 걸치는 구역이 있으면 at에서 둘로 나눠요.
fn split(regions: &mut Vec<Region>, at: u64) {
    let i = regions.partition_point(|r| r.end <= at);
    if let Some(r) = regions.get(i).copied().filter(|r| r.start < at) {
        regions[i].end = at;
        regions.insert(i + 1, Region { start: at, ..r });
    }
}

/// [start, end) 안의 구역들 권한을 바꿔요(mprotect). 양 끝에서 나뉠 수 있으니 room(2)를 먼저 봐요.
pub fn set_flags(regions: &mut Vec<Region>, start: u64, end: u64, flags: u64) {
    split(regions, start);
    split(regions, end);
    for r in regions.iter_mut().filter(|r| r.start >= start && r.end <= end) {
        r.flags = flags;
    }
}

/// [MMAP_BASE, MMAP_END)에서 len바이트가 들어가는 첫 빈자리. 구역 사이에 가드로 한 페이지씩 띄워요.
/// (14단계) base부터 찾아요(ASLR로 프로그램마다 달라요). 거기서 못 찾으면 MMAP_BASE부터 다시 찾아요.
pub fn find_gap(regions: &[Region], len: u64, base: u64) -> Option<u64> {
    find_gap_from(regions, len, base.clamp(MMAP_BASE, MMAP_END)).or_else(|| find_gap_from(regions, len, MMAP_BASE))
}

fn find_gap_from(regions: &[Region], len: u64, base: u64) -> Option<u64> {
    let mut candidate = base;
    for r in regions[regions.partition_point(|r| r.end <= base)..].iter().take_while(|r| r.start < MMAP_END) {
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
    // (33단계) 프레임이 모자라면 oom.rs가 프로세스 하나를 끝내고(또는 끝나기를 기다리고) 돌아와요. 그러면 다시 해 봐요.
    // 지금 프로세스를 끝내기로 했으면 out_of_memory가 돌아오지 않아요.
    let mut tries = 0;
    loop {
        // (13단계) 스레드들이 같은 주소 공간을 쓰니, "이미 붙어 있나 확인"과 "붙이기" 사이에 다른 스레드가 끼어들지 않게
        // 인터럽트를 끈 채로 해요(CPU가 하나라 이걸로 충분해요).
        match crate::interrupts::without_interrupts(|| fault_in_locked(address, write, exec)) {
            Fault::Mapped => return true,
            Fault::No => return false,
            Fault::NoMemory => {
                crate::oom::out_of_memory(tries);
                tries += 1;
            }
        }
    }
}

/// (33단계) 페이지 붙이기의 결과
enum Fault {
    Mapped,
    /// 붙일 곳이 아니에요(진짜 잘못된 접근)
    No,
    /// 프레임이 모자라요
    NoMemory,
}

fn fault_in_locked(address: u64, write: bool, exec: bool) -> Fault {
    if !(USER_START..USER_END).contains(&address) {
        return Fault::No;
    }
    let page = page_down(address);
    let found = scheduler::with_current(|t| {
        let user = t.user.as_ref()?;
        let mm = user.mm();
        let r = mm.regions.get(mm.regions.partition_point(|r| r.end <= address)).filter(|r| r.start <= address)?;
        Some((user.l4, r.flags, r.kind))
    });
    let Some((l4, flags, kind)) = found else { return Fault::No };
    if kind.is_shared() || flags == 0 || (write && flags & WRITABLE == 0) || (exec && flags & NO_EXECUTE != 0) {
        return Fault::No;
    }
    if memory::translate(l4, page).is_some() {
        return Fault::No; // 이미 붙어 있는데 폴트가 났다면 권한 문제예요(여기서 고칠 일이 아니에요).
    }
    let Some(frame) = memory::alloc_zeroed_frame() else {
        return Fault::NoMemory;
    };
    if memory::map(l4, page, frame, flags).is_err() {
        memory::free_frame(frame);
        return Fault::NoMemory; // 페이지 테이블에 쓸 프레임이 모자랐어요.
    }
    scheduler::with_current(|t| {
        if let Some(u) = t.user.as_mut() {
            u.mm().pages += 1;
        }
    });
    Fault::Mapped
}

/// (46단계) fault_in과 같지만 프레임이 모자라면 기다리지 않고 false
pub fn fault_in_now(address: u64, write: bool) -> bool {
    matches!(crate::interrupts::without_interrupts(|| fault_in_locked(address, write, false)), Fault::Mapped)
}

/// (33단계) fork 뒤 나눠 쓰는(copy-on-write) 페이지에 쓰기: 복사본을 만들어 갈아타요. 그런 페이지가 아니면 false.
/// 복사본 프레임이 모자라면 fault_in처럼 oom.rs에게 맡기고 다시 해 봐요.
pub fn break_cow(l4: u64, address: u64) -> bool {
    let mut tries = 0;
    loop {
        match memory::break_cow(l4, address) {
            Some(done) => return done,
            None => {
                crate::oom::out_of_memory(tries);
                tries += 1;
            }
        }
    }
}

/// (33단계) RLIMIT_AS / RLIMIT_DATA: 지금 프로세스가 구역을 len바이트 더 받아도 되나요?
/// data면 RLIMIT_DATA(brk와 쓰기 가능한 비공유 mmap)도 봐요. replace는 새 구역이 덮어쓸 범위(그만큼은 빼고 세요).
pub fn within_limits(len: u64, data: bool, replace: Option<(u64, u64)>) -> bool {
    use crate::rlimit::{AS, DATA, INFINITY};
    scheduler::with_current(|t| {
        let as_limit = t.rlimits[AS].cur;
        let data_limit = if data { t.rlimits[DATA].cur } else { INFINITY };
        if as_limit == INFINITY && data_limit == INFINITY {
            return true;
        }
        let Some(u) = t.user.as_ref() else { return true };
        let mm = u.mm();
        let (mut total, mut data_total) = (0u64, 0u64);
        for r in mm.regions.iter() {
            let mut size = r.end - r.start;
            if let Some((s, e)) = replace {
                size -= r.end.min(e).saturating_sub(r.start.max(s));
            }
            total += size;
            if r.kind == Kind::Brk || (matches!(r.kind, Kind::Mmap | Kind::File) && r.flags & WRITABLE != 0) {
                data_total += size;
            }
        }
        total.saturating_add(len) <= as_limit && data_total.saturating_add(len) <= data_limit
    })
}

/// [start, end)에 붙어 있는 페이지를 모두 떼요(munmap, brk 줄이기). 뗀 페이지 수를 돌려줘요.
pub fn unmap_range(l4: u64, start: u64, end: u64) -> usize {
    let mut removed = 0;
    let mut page = page_down(start);
    while page < end {
        let next = memory::skip_hole(l4, page); // (48단계)
        if next != page {
            page = next;
            continue;
        }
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
