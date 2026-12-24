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
//!     L4 칸 0번과 1번(USER_SLOTS)만 그 프로세스 전용이에요. 그래서 CR3를 바꾸면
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
/// (8단계) 페이지 칸의 9번 비트는 CPU가 쓰지 않고 OS가 마음대로 쓰라고 비워 둔 비트예요.
/// 여기에 "copy-on-write로 나눠 쓰는 중"이라고 표시해요. 이 비트가 켜진 칸은 WRITABLE이 꺼져 있어서
/// 쓰려고 하면 페이지 폴트가 나고, 폴트 처리 함수가 이 비트를 보고 "진짜 잘못"이 아니라
/// "이제 복사할 때"라는 걸 알아요.
pub const COPY_ON_WRITE: u64 = 1 << 9;
/// (27단계) MAP_SHARED로 붙인 페이지(CPU가 안 쓰는 비트). fork가 copy-on-write로 바꾸지 않고 그대로 나눠요(shm.rs).
pub const SHARED_MAP: u64 = 1 << 10;
/// 칸에서 다음 테이블(또는 프레임)의 물리 주소가 들어 있는 비트(12~51번).
const ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;

/// 사용자 공간: L4 칸 0번과 1번이 맡는 1 TiB. 사용자 프로그램은 모두 이 안에서만 살아요.
/// 10단계까지는 1번 칸(0x80_0000_0000부터)만 썼어요. (11단계) 리눅스용 프로그램은 보통 0x400000(0번 칸)에
/// 올라가길 바라서, 커널을 주소 공간 맨 위(511번 칸)로 옮기고 0번 칸도 사용자에게 줬어요.
pub const USER_SLOTS: [usize; 2] = [0, 1];
/// 맨 아래 64 KiB는 절대 매핑하지 않아요. 널 포인터(0번지 근처)를 건드리면 반드시 페이지 폴트가 나게요.
/// (리눅스의 mmap_min_addr와 같은 값이에요.)
pub const USER_START: u64 = 0x0000_0000_0001_0000;
pub const USER_END: u64 = 0x0000_0100_0000_0000;
/// (9단계까지의) 우리 OS 프로그램이 올라가는 곳. 1번 칸의 시작이에요.
pub const NATIVE_START: u64 = 0x0000_0080_0000_0000;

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
pub static FRAMES_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("frames", crate::lock::rank::FRAMES);
static FRAMES: IrqLock<Option<FrameAllocator>> = IrqLock::named(&FRAMES_CLASS, None);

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
    // (14단계) 이 CPU가 어떤 주소 공간을 쓰는지 적어 둬요(TLB 비우기 대상을 고를 때 봐요).
    crate::smp::note_l4(l4);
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

/// (40단계) 커널 힙이 늘 때 쓸 몫으로 남겨 두는 프레임 수(4 MiB). 사용자 페이지, 페이지 테이블, 커널 스택 같은
/// 보통 할당은 빈 프레임이 이만큼 남으면 실패해요(사용자 페이지면 33단계의 OOM이 프로세스를 끝내요).
/// 힙은 켤 때 다 잡지 않고 쓸 만큼 늘리므로, 이 몫이 없으면 메모리를 다 쓴 순간 커널이 멈춰요.
pub const RESERVE_FRAMES: usize = 1024;

pub fn alloc_frame() -> Option<u64> {
    let mut g = FRAMES.lock();
    let f = g.as_mut()?;
    if f.free_frames() <= RESERVE_FRAMES {
        return None;
    }
    f.allocate()
}

/// (40단계) 남겨 둔 몫까지 쓰는 할당. 커널 힙을 늘릴 때만 써요.
pub fn alloc_frame_reserve() -> Option<u64> {
    FRAMES.lock().as_mut()?.allocate()
}

/// (40단계) 남겨 둔 몫까지 센 빈 프레임 수
pub fn free_frames_all() -> usize {
    FRAMES.lock().as_ref().map(|f| f.free_frames()).unwrap_or(0)
}

/// (40단계) 보통 할당이 쓸 수 있는 빈 프레임 수(남겨 둔 몫은 빼요)
pub fn free_frames() -> usize {
    FRAMES.lock().as_ref().map(|f| f.free_frames().saturating_sub(RESERVE_FRAMES)).unwrap_or(0)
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
    map_with(l4, page, frame, flags, alloc_frame)
}

/// (40단계) 커널 힙을 늘릴 때: 중간 단계 테이블도 남겨 둔 몫에서 받아요.
pub fn map_reserve(l4: u64, page: u64, frame: u64, flags: u64) -> Result<(), &'static str> {
    map_with(l4, page, frame, flags, alloc_frame_reserve)
}

fn map_with(l4: u64, page: u64, frame: u64, flags: u64, alloc: fn() -> Option<u64>) -> Result<(), &'static str> {
    if page % PAGE_SIZE != 0 || frame % PAGE_SIZE != 0 {
        return Err("address is not 4 KiB aligned");
    }
    let mut table = table_at(l4);
    for level in (2..=4).rev() {
        let entry = &mut table.entries[table_index(page, level)];
        if *entry & PRESENT == 0 {
            let new_table = alloc().ok_or("out of physical frames")?;
            unsafe { core::ptr::write_bytes(phys_to_virt(new_table) as *mut u8, 0, PAGE_SIZE as usize) };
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
    let frame = unmap_local(l4, page)?;
    crate::smp::shootdown(l4, Some(page));
    Some(frame)
}

/// (14단계) 이 CPU의 TLB만 비우는 unmap. 다른 CPU에는 옛 기억이 남을 수 있어요.
/// 아무도 다시 쓰지 않을 주소(끝난 태스크의 커널 스택)에만 써요. 그 주소를 다시 쓰기 전에
/// 모든 CPU를 한 번에 비워요(kstack.rs). 리눅스의 vmalloc도 이렇게 몰아서 비워요.
pub fn unmap_local(l4: u64, page: u64) -> Option<u64> {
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

/// 이 CPU의 TLB를 모두 비워요(CR3를 다시 써요. 전역 페이지는 쓰지 않아서 모두 비워져요).
pub fn flush_all() {
    unsafe {
        let cr3: u64;
        asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags));
        asm!("mov cr3, {}", in(reg) cr3, options(nostack, preserves_flags));
    }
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

pub fn user_slots_are_free() -> bool {
    USER_SLOTS.iter().all(|&slot| table_at(kernel_l4()).entries[slot] & PRESENT == 0)
}

/// (11단계) 부트로더가 L4 칸 0번에 남긴 "제자리 매핑"(가상 주소 = 물리 주소)을 지워요.
/// 부트로더는 커널로 뛰어드는 순간에 쓸 코드 한 페이지와 GDT를 이렇게 매핑해 둬요. 커널이 자기 GDT를
/// 올린(gdt::init) 뒤에는 아무도 쓰지 않아요. 지우면 0번 칸이 비어서 사용자 공간으로 쓸 수 있어요.
/// 지운 칸 아래의 페이지 테이블 프레임은 부트로더 몫 메모리라 그대로 둬요(몇 KiB예요).
pub fn release_low_slot() -> usize {
    let table = table_at(kernel_l4());
    let mut cleared = 0;
    for &slot in USER_SLOTS.iter() {
        if table.entries[slot] & PRESENT != 0 {
            table.entries[slot] = 0;
            cleared += 1;
        }
    }
    unsafe { switch_l4(current_l4()) }; // TLB를 비워요.
    cleared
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
    let base = physical & !(PAGE_SIZE - 1);
    // 페이지 중간에서 시작하는 구역(virtio-mmio의 0x...e00 같은)도 끝까지 덮어요.
    let pages = (physical - base + size).div_ceil(PAGE_SIZE);
    let virt = MMIO_NEXT.fetch_add(pages * PAGE_SIZE, Ordering::Relaxed);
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
        if !USER_SLOTS.contains(&i) {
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
                // L1 칸이 가리키는 건 진짜 데이터 프레임. (8단계) fork로 나눠 쓰는 프레임일 수
                // 있으니 바로 반납하지 않고 "내 몫"만 내려놔요. 마지막 사용자일 때만 반납돼요.
                if release_frame(next) {
                    freed += 1;
                }
            }
        }
        free_frame(table_phys);
        freed + 1
    }
    let mut freed = 0;
    for &slot in USER_SLOTS.iter() {
        let user_entry = table_at(l4).entries[slot];
        if user_entry & PRESENT != 0 {
            freed += free_table(user_entry & ADDRESS_MASK, 3);
        }
    }
    free_frame(l4);
    freed + 1
}

// ---------------------------------------------------------------------------
// (8단계) fork와 copy-on-write
// ---------------------------------------------------------------------------
//
// fork는 "지금 프로세스와 똑같은 프로세스"를 하나 더 만들어요. 가장 단순한 방법은 사용자 페이지를
// 전부 복사하는 거예요. 셸은 사용자 페이지가 30개쯤이라 120 KiB를 복사하게 되는데, 대부분은
// 자식이 곧바로 exec해서 버려질 복사예요. 그래서 진짜 OS들은 copy-on-write를 써요.
//
//   fork 직후                                부모가 페이지 P에 쓰면
//   부모 L1 ─┐                               부모 L1 ──▶ 새 프레임 B (A를 복사한 것, 쓰기 가능)
//            ├──▶ 프레임 A (읽기 전용, 나눔)   자식 L1 ──▶ 프레임 A (이제 혼자라 다음 쓰기 때 그냥 쓰기 가능으로)
//   자식 L1 ─┘
//
//   1. fork: 자식 주소 공간에 부모의 프레임을 "그대로" 연결해요. 쓰기 가능했던 페이지는 양쪽 모두
//      WRITABLE을 끄고 COPY_ON_WRITE 표시를 켜요. 프레임마다 "몇 명이 나눠 쓰는지"를 세어요.
//   2. 누군가 그런 페이지에 쓰면 페이지 폴트가 나요. 폴트 처리 함수(break_cow)가
//        - 나눠 쓰는 사람이 더 있으면: 새 프레임에 복사해서 자기 것으로 바꾸고 수를 하나 줄여요.
//        - 자기 혼자 남았으면: 복사 없이 쓰기 가능으로 바꾸기만 해요.
//      그리고 그 명령을 다시 실행하면 이번엔 잘 써져요. 프로그램은 아무 일도 몰라요.
//   3. 프로세스가 끝날 때(free_address_space) 나눠 쓰는 프레임은 수만 줄이고, 마지막 사람일 때만 반납해요.
//
// "몇 명이 나눠 쓰는지"는 나눠 쓰는 프레임만 표(BTreeMap)에 적어요. 표에 없으면 주인이 하나예요.
// 프레임 전체에 대한 배열을 만들면 메모리 크기에 비례하는 표가 필요하지만, 이 방법은 나눠 쓰는
// 프레임 수만큼만 써요.

use alloc::collections::BTreeMap;

/// 나눠 쓰는 프레임 -> 나눠 쓰는 주소 공간 수(2 이상)
pub static SHARED_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("cow-shared", crate::lock::rank::SHARED);
static SHARED: IrqLock<BTreeMap<u64, u32>> = IrqLock::named(&SHARED_CLASS, BTreeMap::new());
/// 통계: copy-on-write 때문에 실제로 복사한 페이지 수, 복사 없이 다시 쓰기 가능으로 바꾼 수
pub static COW_COPIES: AtomicU64 = AtomicU64::new(0);
pub static COW_REUSES: AtomicU64 = AtomicU64::new(0);

/// 나눠 쓰는 사람을 한 명 늘려요.
pub fn share_frame(frame: u64) {
    *SHARED.lock().entry(frame).or_insert(1) += 1;
}

/// (45단계 점검) 여러 프레임을 한 번에(락을 한 번만 잡아요)
pub fn share_frames(frames: &[u64]) {
    let mut shared = SHARED.lock();
    for &f in frames {
        *shared.entry(f).or_insert(1) += 1;
    }
}

/// (48단계) 이 프레임을 둘 이상이 쓰고 있나요?
pub fn frame_shared(frame: u64) -> bool {
    SHARED.lock().contains_key(&frame)
}

/// 한 주소 공간이 이 프레임을 더 이상 안 써요. 마지막 사용자였으면 반납하고 true.
pub fn release_frame(frame: u64) -> bool {
    {
        let mut shared = SHARED.lock();
        if let Some(count) = shared.get_mut(&frame) {
            *count -= 1;
            if *count == 1 {
                shared.remove(&frame);
            }
            return false;
        }
    }
    free_frame(frame);
    true
}

/// 지금 나눠 쓰고 있는 프레임 수 (mem 명령에 보여요)
pub fn shared_frames() -> usize {
    SHARED.lock().len()
}

/// 주소 공간 l4에서 페이지 page의 L1 칸을 찾아요(중간 테이블이 없으면 None).
fn l1_entry(l4: u64, page: u64) -> Option<&'static mut u64> {
    let mut table = table_at(l4);
    for level in (2..=4).rev() {
        let entry = table.entries[table_index(page, level)];
        if entry & PRESENT == 0 || entry & HUGE_PAGE != 0 {
            return None;
        }
        table = table_at(entry & ADDRESS_MASK);
    }
    Some(&mut table.entries[table_index(page, 1)])
}

/// (48단계) page를 덮는 중간 테이블이 없으면 그 테이블이 맡는 범위의 끝(다음에 볼 주소), 있으면 page 그대로.
/// 아주 큰 범위(수십 TiB까지 부를 수 있어요)를 훑는 동안 커널이 붙잡혀 있지 않게, 빈 곳을 통째로 건너뛰어요.
pub fn skip_hole(l4: u64, page: u64) -> u64 {
    let mut table = table_at(l4);
    for level in (2..=4).rev() {
        let entry = table.entries[table_index(page, level)];
        if entry & PRESENT == 0 || entry & HUGE_PAGE != 0 {
            let span = PAGE_SIZE << (9 * (level as u32 - 1));
            return (page & !(span - 1)).saturating_add(span);
        }
        table = table_at(entry & ADDRESS_MASK);
    }
    page
}

/// fork: 부모 주소 공간(parent_l4)을 copy-on-write로 복제한 새 주소 공간을 만들어요.
/// 반드시 부모의 주소 공간이 지금 CR3에 있을 때 불러요(부모 쪽 TLB를 비워야 하니까요).
/// (새 L4 테이블 주소, 나눠 쓰게 된 사용자 페이지 수)를 돌려줘요.
pub fn fork_address_space(parent_l4: u64) -> Option<(u64, usize)> {
    let child_l4 = new_address_space()?;
    let mut pages = 0;
    let mut failed = false;

    // 사용자 칸(L4 0번, 1번) 아래를 L3 -> L2 -> L1 순으로 훑어요. 칸 번호로 가상 주소를 다시 만들어요.
    'slots: for &slot in USER_SLOTS.iter() {
        let user_entry = table_at(parent_l4).entries[slot];
        if user_entry & PRESENT != 0 {
            let l3 = table_at(user_entry & ADDRESS_MASK);
            for i3 in 0..512 {
                let e3 = l3.entries[i3];
                if e3 & PRESENT == 0 {
                    continue;
                }
                let l2 = table_at(e3 & ADDRESS_MASK);
                for i2 in 0..512 {
                    let e2 = l2.entries[i2];
                    if e2 & PRESENT == 0 {
                        continue;
                    }
                    let l1 = table_at(e2 & ADDRESS_MASK);
                    for i1 in 0..512 {
                        let entry = &mut l1.entries[i1];
                        if *entry & PRESENT == 0 {
                            continue;
                        }
                        let page = ((slot as u64) << 39) | ((i3 as u64) << 30) | ((i2 as u64) << 21) | ((i1 as u64) << 12);
                        // 쓰기 가능하던 페이지: 부모 쪽도 읽기 전용 + COW 표시로 바꿔요.
                        // 읽기 전용(코드, 상수) 페이지는 원래 아무도 못 쓰니 그냥 나눠 써요.
                        // (27단계) MAP_SHARED 페이지는 둘이 같은 프레임을 계속 같이 써야 하니 그대로 둬요.
                        if *entry & WRITABLE != 0 && *entry & SHARED_MAP == 0 {
                            *entry = (*entry & !WRITABLE) | COPY_ON_WRITE;
                        }
                        let frame = *entry & ADDRESS_MASK;
                        let flags = *entry & !ADDRESS_MASK & !PRESENT;
                        if map(child_l4, page, frame, flags).is_err() {
                            failed = true; // 페이지 테이블용 프레임이 모자라요.
                            break 'slots;
                        }
                        share_frame(frame);
                        pages += 1;
                    }
                }
            }
        }
    }
    // 부모 쪽 칸들을 읽기 전용으로 바꿨으니 CPU의 주소 변환 캐시(TLB)에 남은 "쓰기 가능" 기억을
    // 지워야 해요. CR3를 다시 쓰면 전부 비워져요.
    unsafe { switch_l4(current_l4()) };
    // (14단계) 같은 주소 공간을 쓰는 다른 CPU(같은 프로세스의 다른 스레드)도 TLB를 비워야
    // 방금 읽기 전용(COW)으로 바꾼 페이지에 옛 "쓰기 가능" 정보로 쓰지 않아요.
    crate::smp::shootdown(parent_l4, None);
    if failed {
        free_address_space(child_l4); // 이미 나눈 것은 수를 줄이며 돌려놔요.
        return None;
    }
    Some((child_l4, pages))
}

/// 페이지 폴트(또는 커널이 사용자 메모리에 쓰기 전)에 불러요: page가 copy-on-write 페이지면
/// 자기만의 쓰기 가능한 페이지로 만들고 Some(true). COW 페이지가 아니면 Some(false)(진짜 잘못된 접근).
/// (33단계) 복사본 프레임이 모자라면 None: vm::break_cow가 oom.rs에게 맡기고 다시 해요.
pub fn break_cow(l4: u64, address: u64) -> Option<bool> {
    let page = address & !(PAGE_SIZE - 1);
    let Some(entry) = l1_entry(l4, page) else { return Some(false) };
    if *entry & PRESENT == 0 || *entry & COPY_ON_WRITE == 0 {
        return Some(false);
    }
    let old = *entry & ADDRESS_MASK;
    let flags = (*entry & !ADDRESS_MASK & !COPY_ON_WRITE) | WRITABLE;
    let still_shared = SHARED.lock().contains_key(&old);
    if still_shared {
        // 다른 프로세스도 쓰고 있어요: 복사본을 만들어 갈아타요.
        let Some(new) = alloc_frame() else { return None };
        unsafe { core::ptr::copy_nonoverlapping(phys_to_virt(old) as *const u8, phys_to_virt(new) as *mut u8, PAGE_SIZE as usize) };
        release_frame(old); // 나눠 쓰는 수를 하나 줄여요(아직 누가 쓰니 반납은 안 돼요).
        *entry = new | flags;
        COW_COPIES.fetch_add(1, Ordering::Relaxed);
    } else {
        // 다른 쪽은 이미 복사해 갔거나 끝났어요. 이제 혼자 쓰니 복사할 필요가 없어요.
        *entry = old | flags;
        COW_REUSES.fetch_add(1, Ordering::Relaxed);
    }
    flush(page);
    crate::smp::shootdown(l4, Some(page));
    Some(true)
}

/// (48단계) 사용자 페이지 하나의 (프레임, 칸의 권한 비트 모두). ptrace와 process_vm_readv가 남의 메모리를 볼 때 써요.
/// 큰 커널 잠금을 쥐고 불러요(칸을 고치는 일이 모두 그 아래예요).
pub fn user_entry(l4: u64, page: u64) -> Option<(u64, u64)> {
    let entry = *l1_entry(l4, page)?;
    (entry & PRESENT != 0).then_some((entry & ADDRESS_MASK, entry & !ADDRESS_MASK))
}

/// (48단계) 읽기 전용 비공유 페이지에 ptrace로 쓰기 전에: 다른 주소 공간과 나눠 쓰는 프레임이면 복사본으로 바꿔요.
/// 권한은 그대로예요(프로그램에게는 계속 읽기 전용). 프레임이 모자라면 None.
pub fn own_private(l4: u64, page: u64) -> Option<()> {
    let entry = l1_entry(l4, page)?;
    let old = *entry & ADDRESS_MASK;
    if !SHARED.lock().contains_key(&old) {
        return Some(());
    }
    let new = alloc_frame()?;
    unsafe { core::ptr::copy_nonoverlapping(phys_to_virt(old) as *const u8, phys_to_virt(new) as *mut u8, PAGE_SIZE as usize) };
    *entry = new | (*entry & !ADDRESS_MASK);
    crate::smp::shootdown(l4, Some(page));
    release_frame(old);
    COW_COPIES.fetch_add(1, Ordering::Relaxed);
    Some(())
}

/// (27단계) addr이 MAP_SHARED 페이지 안이면 그 물리 주소(futex 열쇠로 써요).
pub fn shared_phys(l4: u64, addr: u64) -> Option<u64> {
    let page = addr & !(PAGE_SIZE - 1);
    let entry = *l1_entry(l4, page)?;
    (entry & PRESENT != 0 && entry & SHARED_MAP != 0).then(|| (entry & ADDRESS_MASK) | (addr & (PAGE_SIZE - 1)))
}

/// (11단계) 매핑된 사용자 페이지의 권한(USER/WRITABLE/NO_EXECUTE). copy-on-write 페이지는 "쓰기 가능"으로 쳐요.
pub fn page_flags(l4: u64, page: u64) -> Option<u64> {
    let entry = *l1_entry(l4, page)?;
    if entry & PRESENT == 0 {
        return None;
    }
    let mut flags = entry & (USER | WRITABLE | NO_EXECUTE);
    if entry & COPY_ON_WRITE != 0 {
        flags |= WRITABLE;
    }
    Some(flags)
}

/// (11단계) munmap 등에서: 사용자 페이지 하나의 매핑을 지우고 프레임을 "내 몫만" 내려놔요.
/// fork로 나눠 쓰는 프레임이면 수만 줄어요. 매핑돼 있었으면 true.
pub fn unmap_user(l4: u64, page: u64) -> bool {
    match unmap(l4, page) {
        Some(frame) => {
            release_frame(frame);
            true
        }
        None => false,
    }
}

/// (48단계) mremap: 사용자 페이지 하나를 다른 주소로 옮겨요(프레임도, COW·공유 표시도 그대로). 안 붙어 있으면 할 일이 없어요.
/// Err: 새 자리의 페이지 표에 쓸 프레임이 모자라요(옛 자리는 그대로예요).
pub fn move_user_page(l4: u64, from: u64, to: u64) -> Result<(), &'static str> {
    let Some(raw) = l1_entry(l4, from).map(|e| *e).filter(|e| e & PRESENT != 0) else { return Ok(()) };
    // USER를 줘서 중간 표들이 사용자 것이 되게 하고, 마지막 칸은 원래 비트 그대로 덮어써요.
    map(l4, to, raw & ADDRESS_MASK, USER | NO_EXECUTE)?;
    *l1_entry(l4, to).unwrap() = raw;
    flush(to);
    unmap(l4, from);
    Ok(())
}

/// (11단계) mprotect: 매핑된 사용자 페이지의 권한을 바꿔요. flags는 USER/WRITABLE/NO_EXECUTE 조합이에요.
/// 쓰기를 허락할 때, 그 프레임을 fork로 나눠 쓰고 있으면 바로 쓰기 가능으로 만들면 안 돼요(남의 것도 바뀌니까요).
/// 그럴 땐 copy-on-write 표시만 켜 두면, 처음 쓸 때 페이지 폴트가 나서 복사돼요.
/// 매핑돼 있지 않으면 false. present가 아닌 페이지(PROT_NONE)는 USER 비트를 꺼서 표현해요.
pub fn protect_user(l4: u64, page: u64, flags: u64) -> bool {
    let Some(entry) = l1_entry(l4, page) else { return false };
    if *entry & PRESENT == 0 {
        return false;
    }
    let frame = *entry & ADDRESS_MASK;
    let mut new = frame | PRESENT | (flags & (USER | NO_EXECUTE)) | (*entry & SHARED_MAP);
    if flags & WRITABLE != 0 && *entry & SHARED_MAP != 0 {
        new |= WRITABLE; // (27단계) MAP_SHARED: 다 같이 쓰는 페이지라 복사하면 안 돼요.
    } else if flags & WRITABLE != 0 {
        let shared = SHARED.lock().contains_key(&frame);
        if shared {
            new |= COPY_ON_WRITE;
        } else {
            new |= WRITABLE;
        }
    }
    *entry = new;
    flush(page);
    crate::smp::shootdown(l4, Some(page));
    true
}

/// (14단계) 지금 페이지 테이블이 이 접근(읽기/쓰기/실행)을 허락하는지. 허락하는데 폴트가 났다면
/// 다른 CPU가 막 고친 것을 이 CPU의 TLB가 아직 몰랐던 거예요.
pub fn access_allowed(l4: u64, address: u64, write: bool, exec: bool) -> bool {
    let page = address & !(PAGE_SIZE - 1);
    let Some(entry) = l1_entry(l4, page) else { return false };
    let e = *entry;
    e & PRESENT != 0 && e & USER != 0 && (!write || e & WRITABLE != 0) && (!exec || e & NO_EXECUTE == 0)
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
    /// (40단계) 나눠 줄 수 있는 프레임 전부(처음에 한 번 세요)
    total: usize,
}

impl FrameAllocator {
    fn new(memory_map: &'static [MemoryRegion]) -> FrameAllocator {
        let mut f = FrameAllocator { memory_map, region: 0, next: 0, free_list: None, in_use: 0, total: 0 };
        f.total = memory_map
            .iter()
            .filter(|r| r.kind == MemoryRegionKind::Usable && r.end > LOW_MEMORY_END)
            .map(|r| ((r.end & !(PAGE_SIZE - 1)).saturating_sub((r.start.max(LOW_MEMORY_END) + PAGE_SIZE - 1) & !(PAGE_SIZE - 1)) / PAGE_SIZE) as usize)
            .sum();
        f
    }

    fn free_frames(&self) -> usize {
        self.total.saturating_sub(self.in_use)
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
