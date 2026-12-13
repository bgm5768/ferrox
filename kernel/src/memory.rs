//! 페이징: 가상 주소를 물리 주소로 바꾸는 4단계 페이지 테이블 다루기.
//!
//! x86_64에서 프로그램이 쓰는 주소는 모두 "가상 주소"예요. CPU는 매번 페이지 테이블을
//! 따라가서 진짜 메모리 위치(물리 주소)를 찾아요. 메모리는 4 KiB(4096바이트)짜리
//! 조각으로 나뉘는데, 가상 쪽 조각을 "페이지", 물리 쪽 조각을 "프레임"이라고 불러요.
//!
//! 가상 주소 48비트는 이렇게 쪼개져요.
//!   [ L4 번호 9비트 | L3 번호 9비트 | L2 번호 9비트 | L1 번호 9비트 | 페이지 안 위치 12비트 ]
//! CR3 레지스터가 L4 테이블의 물리 주소를 갖고 있고, 각 테이블은 칸이 512개예요.
//!
//! 4단계에서 달라진 점: 주소 공간이 여러 개예요.
//!   - 커널 주소 공간: 부트로더가 만든 페이지 테이블. 커널 태스크가 써요.
//!   - 사용자 주소 공간: 프로세스마다 하나. L4 테이블을 새로 만들고,
//!     커널이 쓰는 L4 칸은 커널 것을 그대로 "복사"해서 같은 아래 단계 테이블을 가리키게 해요(공유).
//!     L4 칸 1번(USER_SLOT)만 그 프로세스 전용이에요. 그래서 CR3를 바꾸면
//!     사용자 영역만 통째로 바뀌고, 커널 코드와 데이터는 어느 주소 공간에서나 그대로 보여요.
//!   - 페이지 칸의 USER 비트: 이 비트가 L4부터 L1까지 "모든 단계"에서 켜져 있어야
//!     링 3(사용자 모드) 코드가 그 페이지에 접근할 수 있어요. 커널 페이지에는 이 비트가 없어서,
//!     사용자 프로그램이 커널 메모리를 건드리면 페이지 폴트가 나요.

use crate::lock::IrqLock;
use bootloader_api::info::{MemoryRegion, MemoryRegionKind};
use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

pub const PAGE_SIZE: u64 = 4096;

/// 페이지 테이블 칸(64비트)의 플래그들.
pub const PRESENT: u64 = 1 << 0; // 이 칸이 쓰이고 있음
pub const WRITABLE: u64 = 1 << 1; // 쓰기 가능
pub const USER: u64 = 1 << 2; // 사용자 모드(링 3)에서도 접근 가능
const HUGE_PAGE: u64 = 1 << 7; // L3/L2에서 켜져 있으면 1 GiB/2 MiB짜리 큰 페이지
pub const NO_EXECUTE: u64 = 1 << 63; // 이 페이지의 바이트를 명령으로 실행하면 안 됨
/// (6단계) 장치 레지스터(MMIO)용: 캐시를 거치지 않고 매번 진짜로 읽고 써요.
/// PWT = 바로 쓰기(write-through), PCD = 캐시 끄기(cache disable).
pub const WRITE_THROUGH: u64 = 1 << 3;
pub const NO_CACHE: u64 = 1 << 4;
/// 칸에서 다음 테이블(또는 프레임)의 물리 주소가 들어 있는 비트(12~51번).
const ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;

/// 사용자 공간: L4 칸 1번이 맡는 512 GiB. 사용자 프로그램은 모두 이 안에서만 살아요.
pub const USER_SLOT: usize = 1;
pub const USER_START: u64 = 0x0000_0080_0000_0000;
pub const USER_END: u64 = 0x0000_0100_0000_0000;

/// 페이지 테이블 하나: 8바이트 칸 512개 = 딱 4 KiB.
#[repr(align(4096))]
pub struct PageTable {
    pub entries: [u64; 512],
}

/// 물리 메모리 전체가 매핑된 가상 주소의 시작. 물리 주소 p는 가상 주소 PHYS_OFFSET + p로 읽어요.
static PHYS_OFFSET: AtomicU64 = AtomicU64::new(0);
/// 부트로더가 만든 커널 주소 공간의 L4 테이블 물리 주소.
static KERNEL_L4: AtomicU64 = AtomicU64::new(0);
/// 물리 프레임 할당기. 여러 곳(힙, 커널 스택, 프로세스 로더, 인터럽트 중 정리)에서 쓰니 전역으로 둬요.
static FRAMES: IrqLock<Option<FrameAllocator>> = IrqLock::new(None);

/// 부팅 때 한 번 불러요. 안전하지 않은 이유: offset이나 메모리 지도가 틀리면 엉뚱한 메모리를 망가뜨려요.
/// (7단계) 메모리 지도는 이제 bootloader_api의 MemoryRegion 목록이에요. UEFI 펌웨어가 준 지도를
/// 부트로더가 정리해서 넘겨줘요(BIOS로 부팅하면 E820 지도를 정리한 것이고요).
pub unsafe fn init(physical_memory_offset: u64, memory_map: &'static [MemoryRegion]) {
    PHYS_OFFSET.store(physical_memory_offset, Ordering::Relaxed);
    KERNEL_L4.store(current_l4(), Ordering::Relaxed);
    *FRAMES.lock() = Some(FrameAllocator::new(memory_map));
}

pub fn kernel_l4() -> u64 {
    KERNEL_L4.load(Ordering::Relaxed)
}

/// 물리 주소를 커널이 읽고 쓸 수 있는 가상 주소로 바꿔요.
pub fn phys_to_virt(physical: u64) -> u64 {
    PHYS_OFFSET.load(Ordering::Relaxed) + physical
}

/// CR3 레지스터에서 지금 쓰는 L4 테이블의 물리 주소를 읽어요.
pub fn current_l4() -> u64 {
    let cr3: u64;
    unsafe { asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags)) };
    cr3 & ADDRESS_MASK
}

/// 주소 공간을 바꿔요. CR3에 쓰면 CPU가 주소 변환 캐시(TLB)도 함께 비워요.
/// 안전하지 않은 이유: 지금 실행 중인 코드와 스택이 새 주소 공간에도 매핑돼 있어야 해요.
/// (커널 영역은 모든 주소 공간이 공유하니 괜찮아요.)
pub unsafe fn switch_l4(l4: u64) {
    unsafe { asm!("mov cr3, {}", in(reg) l4, options(nostack, preserves_flags)) };
}

/// 물리 주소에 있는 페이지 테이블을 가상 주소를 통해 빌려 와요.
fn table_at(physical: u64) -> &'static mut PageTable {
    unsafe { &mut *(phys_to_virt(physical) as *mut PageTable) }
}

/// 가상 주소에서 level 단계 테이블의 칸 번호(0~511)를 꺼내요.
pub fn table_index(virt: u64, level: u64) -> usize {
    ((virt >> (12 + 9 * (level - 1))) & 0x1ff) as usize
}

// ---------------------------------------------------------------------------
// 프레임 할당과 반납
// ---------------------------------------------------------------------------

pub fn alloc_frame() -> Option<u64> {
    FRAMES.lock().as_mut()?.allocate()
}

/// 0으로 채운 프레임. 페이지 테이블과 사용자 페이지는 반드시 깨끗해야 해요.
/// (쓰레기 값이 "존재함"으로 읽히거나, 다른 프로세스가 쓰던 데이터가 보이면 큰일이에요.)
pub fn alloc_zeroed_frame() -> Option<u64> {
    let frame = alloc_frame()?;
    unsafe { core::ptr::write_bytes(phys_to_virt(frame) as *mut u8, 0, PAGE_SIZE as usize) };
    Some(frame)
}

pub fn free_frame(frame: u64) {
    if let Some(frames) = FRAMES.lock().as_mut() {
        frames.free(frame);
    }
}

/// (지금 쓰고 있는 프레임 수, 쓸 수 있는 메모리 바이트 수)
pub fn frame_stats() -> (usize, u64) {
    let guard = FRAMES.lock();
    let frames = guard.as_ref().unwrap();
    (frames.in_use, frames.usable_bytes())
}

// ---------------------------------------------------------------------------
// 매핑
// ---------------------------------------------------------------------------

/// 주소 공간 `l4`에서 가상 페이지 `page`를 물리 프레임 `frame`에 연결해요.
/// 중간 단계 테이블이 없으면 새 프레임으로 만들어요.
/// flags에 USER가 있으면 중간 단계 칸에도 USER를 켜요(모든 단계에 있어야 효과가 있으니까요).
pub fn map(l4: u64, page: u64, frame: u64, flags: u64) -> Result<(), &'static str> {
    if page % PAGE_SIZE != 0 || frame % PAGE_SIZE != 0 {
        return Err("address is not 4 KiB aligned");
    }
    let mut table = table_at(l4);
    for level in (2..=4).rev() {
        let entry = &mut table.entries[table_index(page, level)];
        if *entry & PRESENT == 0 {
            let new_table = alloc_zeroed_frame().ok_or("out of physical frames")?;
            *entry = new_table | PRESENT | WRITABLE | (flags & USER);
        } else if *entry & HUGE_PAGE != 0 {
            return Err("already covered by a huge page");
        } else {
            *entry |= flags & USER;
        }
        table = table_at(*entry & ADDRESS_MASK);
    }
    let entry = &mut table.entries[table_index(page, 1)];
    if *entry & PRESENT != 0 {
        return Err("page is already mapped");
    }
    *entry = frame | flags | PRESENT;
    flush(page);
    Ok(())
}

/// 매핑을 지우고, 그 페이지가 쓰던 프레임 주소를 돌려줘요(프레임 반납은 부른 쪽이 해요).
pub fn unmap(l4: u64, page: u64) -> Option<u64> {
    let mut table = table_at(l4);
    for level in (2..=4).rev() {
        let entry = table.entries[table_index(page, level)];
        if entry & PRESENT == 0 || entry & HUGE_PAGE != 0 {
            return None;
        }
        table = table_at(entry & ADDRESS_MASK);
    }
    let entry = &mut table.entries[table_index(page, 1)];
    if *entry & PRESENT == 0 {
        return None;
    }
    let frame = *entry & ADDRESS_MASK;
    *entry = 0;
    flush(page);
    Some(frame)
}

/// CPU의 주소 변환 캐시(TLB)에서 이 페이지에 대한 옛 기억을 지워요.
fn flush(page: u64) {
    unsafe { asm!("invlpg [{}]", in(reg) page, options(nostack, preserves_flags)) };
}

/// 주소 하나를 변환한 결과.
pub struct Translation {
    pub physical: u64,
    /// 모든 단계에 USER 비트가 있어서 사용자 모드가 접근할 수 있는지
    pub user: bool,
    /// 모든 단계에 WRITABLE 비트가 있어서 쓸 수 있는지
    pub writable: bool,
}

/// 가상 주소를 물리 주소로 바꿔요. CPU가 하는 일을 소프트웨어로 똑같이 따라 해요.
/// 권한 비트는 단계마다 AND로 모아요(한 단계라도 막혀 있으면 막힌 거예요).
pub fn translate(l4: u64, virt: u64) -> Option<Translation> {
    let mut table_phys = l4;
    let (mut user, mut writable) = (true, true);
    for level in (1..=4).rev() {
        let entry = table_at(table_phys).entries[table_index(virt, level)];
        if entry & PRESENT == 0 {
            return None;
        }
        user &= entry & USER != 0;
        writable &= entry & WRITABLE != 0;
        let next = entry & ADDRESS_MASK;
        if (level == 3 || level == 2) && entry & HUGE_PAGE != 0 {
            let low_mask = (1u64 << (12 + 9 * (level - 1))) - 1;
            return Some(Translation { physical: (next & !low_mask) + (virt & low_mask), user, writable });
        }
        table_phys = next;
    }
    Some(Translation { physical: table_phys + (virt & 0xfff), user, writable })
}

/// 커널 주소 공간에서 L4 칸이 비어 있으면 빈 L3 테이블을 미리 만들어 둬요.
/// 프로세스 주소 공간은 "만들 때" 커널 L4 칸을 복사하므로, 나중에 새 L4 칸을 쓰기 시작하면
/// 이미 만들어진 프로세스에는 안 보여요. 그래서 커널이 쓸 영역의 L4 칸은 부팅 때 미리 채워요.
pub fn prepare_kernel_slot(virt: u64) -> Result<(), &'static str> {
    let entry = &mut table_at(kernel_l4()).entries[table_index(virt, 4)];
    if *entry & PRESENT == 0 {
        let new_table = alloc_zeroed_frame().ok_or("out of physical frames")?;
        *entry = new_table | PRESENT | WRITABLE;
    }
    Ok(())
}

/// 커널 주소 공간에서 쓰이고 있는 L4 칸 번호들(부팅 로그와 README 설명용).
pub fn used_kernel_slots() -> impl Iterator<Item = usize> {
    let table = table_at(kernel_l4());
    (0..512).filter(move |&i| table.entries[i] & PRESENT != 0)
}

pub fn user_slot_is_free() -> bool {
    table_at(kernel_l4()).entries[USER_SLOT] & PRESENT == 0
}

// ---------------------------------------------------------------------------
// (6단계) 장치 레지스터(MMIO) 매핑
// ---------------------------------------------------------------------------

/// 장치 레지스터를 매핑하는 영역(L4 칸 176번). 힙(160번)과 커널 스택(192번) 사이의 빈 칸이에요.
const MMIO_START: u64 = 0x0000_5800_0000_0000;
static MMIO_NEXT: AtomicU64 = AtomicU64::new(MMIO_START);

/// 물리 주소 [physical, physical+size)에 있는 장치 레지스터를 커널 주소 공간에 매핑하고
/// 그 가상 주소를 돌려줘요.
///
/// 왜 따로 매핑하나요? 부트로더가 물리 메모리 전체를 매핑해 주긴 했지만, 보통 메모리처럼
/// "캐시를 쓰는" 매핑이에요. 장치 레지스터를 캐시에 담아 두면 CPU가 옛 값을 읽거나,
/// 쓴 값이 장치에 늦게 닿을 수 있어요. 그래서 캐시를 끈(NO_CACHE) 매핑을 따로 만들어요.
/// 레지스터에는 명령을 둘 일이 없으니 실행도 금지해요.
pub fn map_mmio(physical: u64, size: u64) -> Result<u64, &'static str> {
    prepare_kernel_slot(MMIO_START)?;
    let pages = size.div_ceil(PAGE_SIZE);
    let virt = MMIO_NEXT.fetch_add(pages * PAGE_SIZE, Ordering::Relaxed);
    let base = physical & !(PAGE_SIZE - 1);
    for i in 0..pages {
        map(kernel_l4(), virt + i * PAGE_SIZE, base + i * PAGE_SIZE, WRITABLE | NO_CACHE | WRITE_THROUGH | NO_EXECUTE)?;
    }
    Ok(virt + (physical - base))
}

// ---------------------------------------------------------------------------
// 프로세스 주소 공간 만들기와 지우기
// ---------------------------------------------------------------------------

/// 새 사용자 주소 공간을 만들어 그 L4 테이블의 물리 주소를 돌려줘요.
/// 커널의 L4 칸을 모두 복사하되 USER 비트는 지워서, 사용자 모드에서는 커널 쪽이 안 보이게 해요.
pub fn new_address_space() -> Option<u64> {
    let l4 = alloc_zeroed_frame()?;
    let kernel = table_at(kernel_l4());
    let new = table_at(l4);
    for i in 0..512 {
        if i != USER_SLOT {
            new.entries[i] = kernel.entries[i] & !USER;
        }
    }
    Some(l4)
}

/// 사용자 주소 공간을 지워요: 사용자 칸 아래의 모든 페이지 프레임과 페이지 테이블,
/// 그리고 L4 테이블 자체를 반납해요. 반납한 프레임 수를 돌려줘요.
/// 커널 칸은 공유하는 것이라 건드리지 않아요. 지금 쓰고 있는 주소 공간을 지우면 안 돼요.
pub fn free_address_space(l4: u64) -> usize {
    fn free_table(table_phys: u64, level: u64) -> usize {
        let mut freed = 0;
        // 주의: `for entry in table.entries`라고 쓰면 4 KiB 배열 전체가 스택에 복사돼요.
        // 커널 스택은 16 KiB뿐이라, 재귀까지 더해지면 넘쳐요(실제로 겪은 버그예요). 그래서 참조로 돌아요.
        for &entry in table_at(table_phys).entries.iter() {
            if entry & PRESENT == 0 {
                continue;
            }
            let next = entry & ADDRESS_MASK;
            if level > 1 {
                freed += free_table(next, level - 1); // 아래 단계 테이블
            } else {
                free_frame(next); // L1 칸이 가리키는 건 진짜 데이터 프레임
                freed += 1;
            }
        }
        free_frame(table_phys);
        freed + 1
    }
    let user_entry = table_at(l4).entries[USER_SLOT];
    let mut freed = 0;
    if user_entry & PRESENT != 0 {
        freed += free_table(user_entry & ADDRESS_MASK, 3);
    }
    free_frame(l4);
    freed + 1
}

// ---------------------------------------------------------------------------
// 물리 프레임 할당기
// ---------------------------------------------------------------------------

/// 물리 프레임 할당기.
///
/// 부트로더가 넘겨준 메모리 지도에서 "쓸 수 있음(Usable)" 구역을 앞에서부터 4 KiB씩 나눠 줘요.
/// 4단계에서 "반납"이 생겼어요. 프로세스가 끝나면 그 페이지들을 돌려받아야 하거든요.
/// 반납된 프레임은 연결 리스트에 꿰어 두고 다음 할당 때 먼저 써요.
/// 연결 정보(다음 프레임 주소)는 빈 프레임 자기 안에 적어요(힙의 빈 조각 목록과 같은 생각이에요).
/// 이 주소 아래의 물리 메모리는 프레임 할당기가 나눠 주지 않아요.
const LOW_MEMORY_END: u64 = 0x10_0000;

pub struct FrameAllocator {
    memory_map: &'static [MemoryRegion],
    region: usize, // 지금 나눠 주고 있는 구역의 번호
    next: u64,     // 그 구역에서 다음에 줄 프레임의 물리 주소
    free_list: Option<u64>,
    pub in_use: usize,
}

impl FrameAllocator {
    fn new(memory_map: &'static [MemoryRegion]) -> FrameAllocator {
        FrameAllocator { memory_map, region: 0, next: 0, free_list: None, in_use: 0 }
    }

    fn allocate(&mut self) -> Option<u64> {
        // 1. 반납된 프레임이 있으면 그것부터 써요.
        if let Some(frame) = self.free_list {
            let next = unsafe { (phys_to_virt(frame) as *const u64).read() };
            self.free_list = if next == u64::MAX { None } else { Some(next) };
            self.in_use += 1;
            return Some(frame);
        }
        // 2. 없으면 메모리 지도에서 아직 안 나눠 준 프레임을 줘요.
        while self.region < self.memory_map.len() {
            let region = &self.memory_map[self.region];
            if region.kind == MemoryRegionKind::Usable {
                // (7단계) 1 MiB 아래는 쓰지 않아요. UEFI 지도에서는 0번지 근처도 "쓸 수 있음"으로
                // 나오는데, 물리 주소 0은 "없음"과 헷갈리기 쉽고, 나중에 다른 CPU 코어를 깨울 때
                // (리얼 모드 코드는 1 MiB 아래에 있어야 해요) 이 영역이 필요해요.
                let start = region.start.max(LOW_MEMORY_END);
                let end = region.end;
                if self.next < start {
                    self.next = start;
                }
                if self.next + PAGE_SIZE <= end {
                    let frame = self.next;
                    self.next += PAGE_SIZE;
                    self.in_use += 1;
                    return Some(frame);
                }
            }
            // 다음 구역으로. 구역이 주소 순서대로라는 보장이 없어서 시작점을 새로 잡아요.
            self.region += 1;
            self.next = 0;
        }
        None
    }

    fn free(&mut self, frame: u64) {
        // 빈 프레임의 첫 8바이트에 "다음 빈 프레임"을 적어요. 목록 끝은 u64::MAX로 표시해요.
        let next = self.free_list.unwrap_or(u64::MAX);
        unsafe { (phys_to_virt(frame) as *mut u64).write(next) };
        self.free_list = Some(frame);
        self.in_use -= 1;
    }

    fn usable_bytes(&self) -> u64 {
        self.memory_map
            .iter()
            .filter(|r| r.kind == MemoryRegionKind::Usable && r.end > LOW_MEMORY_END)
            .map(|r| r.end - r.start.max(LOW_MEMORY_END))
            .sum()
    }
}
