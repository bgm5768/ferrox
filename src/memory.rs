//! 페이징: 가상 주소를 물리 주소로 바꾸는 4단계 페이지 테이블 다루기.
//!
//! x86_64에서 프로그램이 쓰는 주소는 모두 "가상 주소"예요. CPU는 매번 페이지 테이블을
//! 따라가서 진짜 메모리 위치(물리 주소)를 찾아요. 메모리는 4 KiB(4096바이트)짜리
//! 조각으로 나뉘는데, 가상 쪽 조각을 "페이지", 물리 쪽 조각을 "프레임"이라고 불러요.
//!
//! 가상 주소 48비트는 이렇게 쪼개져요.
//!   [ L4 번호 9비트 | L3 번호 9비트 | L2 번호 9비트 | L1 번호 9비트 | 페이지 안 위치 12비트 ]
//! CR3 레지스터가 L4 테이블의 물리 주소를 갖고 있고, 각 테이블은 칸이 512개예요.
//! L4 칸 -> L3 테이블 -> L2 테이블 -> L1 테이블 -> 프레임, 이렇게 네 번 따라가요.
//!
//! 그런데 커널이 테이블을 읽으려면 테이블의 "물리 주소"에 접근해야 해요.
//! 부트로더에게 물리 메모리 전체를 가상 주소 `physical_memory_offset`부터 통째로
//! 매핑해 달라고 했어요(Cargo.toml의 map_physical_memory 기능).
//! 그래서 물리 주소 p는 가상 주소 `offset + p`로 읽을 수 있어요.

use bootloader::bootinfo::{MemoryMap, MemoryRegionType};
use core::arch::asm;

pub const PAGE_SIZE: u64 = 4096;

/// 페이지 테이블 칸(64비트)의 플래그들.
pub const PRESENT: u64 = 1 << 0; // 이 칸이 쓰이고 있음
pub const WRITABLE: u64 = 1 << 1; // 쓰기 가능
const HUGE_PAGE: u64 = 1 << 7; // L3/L2에서 켜져 있으면 1 GiB/2 MiB짜리 큰 페이지
/// 칸에서 다음 테이블(또는 프레임)의 물리 주소가 들어 있는 비트(12~51번).
const ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;

/// 페이지 테이블 하나: 8바이트 칸 512개 = 딱 4 KiB. 4 KiB 경계에 놓여야 해요.
#[repr(align(4096))]
pub struct PageTable {
    pub entries: [u64; 512],
}

/// 물리 주소를 다룰 때 필요한 정보를 묶어 둬요.
pub struct Paging {
    physical_memory_offset: u64,
}

impl Paging {
    /// 안전하지 않은 이유: offset이 틀리면 엉뚱한 메모리를 테이블로 착각해요.
    pub unsafe fn new(physical_memory_offset: u64) -> Paging {
        Paging { physical_memory_offset }
    }

    /// CR3 레지스터에서 지금 쓰는 L4 테이블의 물리 주소를 읽어요.
    pub fn level4_physical(&self) -> u64 {
        let cr3: u64;
        unsafe { asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags)) };
        cr3 & ADDRESS_MASK
    }

    /// 물리 주소에 있는 페이지 테이블을 가상 주소를 통해 빌려 와요.
    fn table_at(&self, physical: u64) -> &'static mut PageTable {
        let virt = self.physical_memory_offset + physical;
        unsafe { &mut *(virt as *mut PageTable) }
    }

    /// 가상 주소를 물리 주소로 바꿔요. CPU가 하는 일을 소프트웨어로 똑같이 따라 해 봐요.
    /// 매핑이 없으면 None이에요.
    pub fn translate(&self, virt: u64) -> Option<u64> {
        let mut table_phys = self.level4_physical();
        // 단계 4, 3, 2, 1 순서로 내려가요. 단계마다 쓰는 9비트가 달라요.
        for level in (1..=4).rev() {
            let index = table_index(virt, level);
            let entry = self.table_at(table_phys).entries[index];
            if entry & PRESENT == 0 {
                return None;
            }
            let next = entry & ADDRESS_MASK;
            // L3나 L2에서 큰 페이지를 만나면 여기서 끝이에요.
            // 남은 아래쪽 비트가 전부 "페이지 안 위치"가 돼요.
            if (level == 3 || level == 2) && entry & HUGE_PAGE != 0 {
                let page_bits = 12 + 9 * (level - 1); // L3: 30비트(1 GiB), L2: 21비트(2 MiB)
                let low_mask = (1u64 << page_bits) - 1;
                return Some((next & !low_mask) + (virt & low_mask));
            }
            table_phys = next;
        }
        // 마지막 table_phys는 프레임의 시작 주소예요. 페이지 안 위치(아래 12비트)를 더해요.
        Some(table_phys + (virt & 0xfff))
    }

    /// 가상 페이지 `page`를 물리 프레임 `frame`에 연결해요(매핑).
    /// 중간 단계 테이블이 없으면 프레임 할당기에서 새 프레임을 받아 테이블을 만들어요.
    pub fn map(
        &self,
        page: u64,
        frame: u64,
        flags: u64,
        frames: &mut FrameAllocator,
    ) -> Result<(), &'static str> {
        if page % PAGE_SIZE != 0 || frame % PAGE_SIZE != 0 {
            return Err("address is not 4 KiB aligned");
        }
        let mut table = self.table_at(self.level4_physical());
        // L4, L3, L2 칸을 따라 내려가면서, 비어 있으면 새 테이블을 만들어 붙여요.
        for level in (2..=4).rev() {
            let entry = &mut table.entries[table_index(page, level)];
            if *entry & PRESENT == 0 {
                let new_table = frames.allocate().ok_or("out of physical frames")?;
                // 새 테이블은 깨끗해야 해요. 쓰레기 값이 "존재함"으로 읽히면 큰일 나요.
                self.table_at(new_table).entries = [0; 512];
                // 중간 단계 칸은 넉넉하게 PRESENT|WRITABLE로 둬요.
                // 실제 권한은 마지막 L1 칸의 플래그로 정해져요.
                *entry = new_table | PRESENT | WRITABLE;
            } else if *entry & HUGE_PAGE != 0 {
                return Err("already covered by a huge page");
            }
            table = self.table_at(*entry & ADDRESS_MASK);
        }
        let entry = &mut table.entries[table_index(page, 1)];
        if *entry & PRESENT != 0 {
            return Err("page is already mapped");
        }
        *entry = frame | flags | PRESENT;
        // CPU는 주소 변환 결과를 TLB라는 캐시에 기억해 둬요.
        // 테이블을 고쳤으니 이 페이지에 대한 옛 기억을 지우라고 알려요.
        unsafe { asm!("invlpg [{}]", in(reg) page, options(nostack, preserves_flags)) };
        Ok(())
    }

    /// 물리 주소의 내용을 (물리 메모리 매핑을 통해) 직접 읽어요. 확인용이에요.
    pub fn read_physical_u64(&self, physical: u64) -> u64 {
        unsafe { ((self.physical_memory_offset + physical) as *const u64).read_volatile() }
    }
}

/// 가상 주소에서 level 단계 테이블의 칸 번호(0~511)를 꺼내요.
/// L1은 12번 비트부터, 한 단계 올라갈 때마다 9비트씩 위쪽을 봐요.
pub fn table_index(virt: u64, level: u64) -> usize {
    ((virt >> (12 + 9 * (level - 1))) & 0x1ff) as usize
}

/// 물리 프레임 할당기.
///
/// 부트로더가 넘겨준 메모리 지도에서 "쓸 수 있음(Usable)" 구역만 골라
/// 앞에서부터 4 KiB씩 차례로 나눠 줘요. 돌려받는 기능은 아직 없어요.
/// 지금 몇 번째 구역의 어디까지 나눠 줬는지만 기억하면 돼서 아주 단순해요.
pub struct FrameAllocator {
    memory_map: &'static MemoryMap,
    region: usize, // 지금 나눠 주고 있는 구역의 번호
    next: u64,     // 그 구역에서 다음에 줄 프레임의 물리 주소
    pub allocated: usize,
}

impl FrameAllocator {
    /// 안전하지 않은 이유: 메모리 지도가 틀리면 이미 쓰고 있는 메모리를 또 나눠 줘요.
    pub unsafe fn new(memory_map: &'static MemoryMap) -> FrameAllocator {
        FrameAllocator { memory_map, region: 0, next: 0, allocated: 0 }
    }

    /// 빈 프레임 하나의 물리 주소를 돌려줘요. 다 떨어지면 None.
    pub fn allocate(&mut self) -> Option<u64> {
        while self.region < self.memory_map.len() {
            let region = &self.memory_map[self.region];
            if region.region_type == MemoryRegionType::Usable {
                let start = region.range.start_addr();
                let end = region.range.end_addr();
                if self.next < start {
                    self.next = start;
                }
                if self.next + PAGE_SIZE <= end {
                    let frame = self.next;
                    self.next += PAGE_SIZE;
                    self.allocated += 1;
                    return Some(frame);
                }
            }
            // 이 구역은 다 썼거나 쓸 수 없는 구역이에요. 다음 구역으로 넘어가요.
            self.region += 1;
        }
        None
    }

    /// 쓸 수 있는 메모리의 총량(바이트).
    pub fn usable_bytes(&self) -> u64 {
        self.memory_map
            .iter()
            .filter(|r| r.region_type == MemoryRegionType::Usable)
            .map(|r| r.range.end_addr() - r.range.start_addr())
            .sum()
    }
}
