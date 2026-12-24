//! (22단계) PVH 진입: 펌웨어와 부트로더 없이 VM 관리자가 커널 파일을 바로 켜는 길.
//!
//! 21단계까지는 언제나 bootloader 0.11이 커널을 켰어요. 펌웨어(SeaBIOS나 OVMF)가 디스크에서 부트로더를 읽고,
//! 부트로더가 커널과 램디스크를 디스크에서 읽어 메모리에 올리고, 페이지 테이블을 만든 뒤 커널로 뛰어요.
//! PC에서는 필요한 일이지만 VM에서는 시간 낭비예요. VM 관리자(QEMU의 -kernel, Firecracker, Cloud Hypervisor)는
//! 커널 파일과 램디스크를 직접 메모리에 넣어 줄 수 있거든요.
//!
//! 그 약속 중 하나가 PVH예요(원래 Xen에서 나왔어요). 약속은 이래요.
//!   1. 커널 ELF에 "Xen" 이름의 노트(종류 18, XEN_ELFNOTE_PHYS32_ENTRY)를 넣어 32비트 진입 주소(물리 주소)를 알려요.
//!   2. VM 관리자는 ELF의 LOAD 구역을 그 물리 주소(p_paddr)에 올리고, 램디스크도 메모리에 넣어요.
//!   3. CPU를 32비트 보호 모드(페이징 꺼짐, 인터럽트 꺼짐)로 진입 주소에서 시작시키고,
//!      ebx에 hvm_start_info 구조체의 물리 주소를 넣어 줘요. 그 안에 메모리 지도, 램디스크 위치, 명령줄이 있어요.
//!
//! 커널은 가상 주소 0xffffffff80000000에 링크돼 있어요. build.rs가 커널 ELF를 한 벌 복사해서(ferrox-vmlinux)
//! 물리 주소 칸(p_paddr)을 "가상 주소 - 0xffffffff80000000 + KERNEL_PHYS"로 고쳐 써요. 그래서 그 파일은
//! 물리 주소 2 MiB부터 올라가요. bootloader 0.11은 p_paddr을 보지 않으니 같은 커널이 두 길 모두로 켜져요.
//!
//! 여기서 하는 일
//!   pvh_start32 (32비트 어셈블리): 임시 GDT, 페이지 테이블 두 개(낮은 1 GiB 제자리 매핑 + 커널 매핑)를 만들고
//!     롱 모드(64비트)로 들어간 뒤 높은 주소로 뛰어요.
//!   pvh_main (러스트): 물리 메모리 전체를 0x4000_0000_0000에 매핑하고(bootloader가 하던 일),
//!     hvm_start_info를 bootloader_api의 BootInfo 모양으로 바꿔 kernel_main을 불러요.
//!     그래서 kernel_main 아래의 커널은 어느 길로 왔는지 거의 몰라요.

use bootloader_api::info::{MemoryRegion, MemoryRegionKind, Optional};
use bootloader_api::BootInfo;
use core::arch::global_asm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// 커널이 링크된 가상 주소(kernel/.cargo/config.toml의 --image-base).
pub const KERNEL_VIRT: u64 = 0xffff_ffff_8000_0000;
/// PVH로 켤 때 커널이 올라가는 물리 주소. build.rs의 PVH_KERNEL_PHYS와 같아야 해요.
/// 2 MiB 경계라 커널 매핑을 2 MiB 큰 페이지로 만들 수 있어요.
pub const KERNEL_PHYS: u64 = 0x20_0000;
/// 물리 메모리 전체를 매핑하는 곳(bootloader 설정의 physical_memory와 같은 곳, L4 칸 128번).
const PHYS_MAP: u64 = 0x0000_4000_0000_0000;

/// PVH로 켜졌나요?
pub static BOOTED: AtomicBool = AtomicBool::new(false);
/// 커널에 들어온 순간의 TSC. PVH 길은 32비트 어셈블리 첫 줄에서, bootloader 길은 kernel_main 첫 줄에서 적어요.
#[unsafe(no_mangle)]
pub static PVH_ENTRY_TSC: AtomicU64 = AtomicU64::new(0);

global_asm!(
    r#"
    /* ---- 1. ELF 노트: VM 관리자가 이걸 보고 PVH로 켜요 ---- */
    .section .note.Xen, "aR", @note
    .balign 4
    .long 4                     /* 이름 길이 ("Xen\0") */
    .long 8                     /* 내용 길이 */
    .long 18                    /* XEN_ELFNOTE_PHYS32_ENTRY */
    .asciz "Xen"
    .balign 4
    .quad pvh_start32 - 0xffffffff80000000 + 0x200000
    .balign 4

    /* ---- 2. 32비트 진입 코드 ---- */
    /* 이 코드는 물리 주소에서(페이징 없이) 돌아요. 기호의 물리 주소 = 기호 - 0xffffffff80000000 + 0x200000 */
    .section .text.pvh, "ax"
    .code32
    .global pvh_start32
pvh_start32:
    cli
    cld
    mov %ebx, %esi                                  /* hvm_start_info의 물리 주소. 64비트까지 들고 가요. */
    rdtsc
    mov %eax, (PVH_ENTRY_TSC - 0xffffffff80000000 + 0x200000)
    mov %edx, (PVH_ENTRY_TSC - 0xffffffff80000000 + 0x200000 + 4)

    lgdt (pvh_gdt_desc - 0xffffffff80000000 + 0x200000)
    mov $0x10, %eax
    mov %eax, %ds
    mov %eax, %es
    mov %eax, %ss

    /* 페이지 테이블 다섯 장을 0으로 지워요(VM 관리자가 메모리를 0으로 준다고 믿지 않아요). */
    mov $(pvh_pml4 - 0xffffffff80000000 + 0x200000), %edi
    mov $(5 * 4096 / 4), %ecx
    xor %eax, %eax
    rep stosl

    /* L4[0] -> 낮은 L3, L4[511] -> 높은 L3 */
    mov $(pvh_pdpt_low - 0xffffffff80000000 + 0x200000 + 3), %eax
    mov %eax, (pvh_pml4 - 0xffffffff80000000 + 0x200000)
    mov $(pvh_pdpt_high - 0xffffffff80000000 + 0x200000 + 3), %eax
    mov %eax, (pvh_pml4 - 0xffffffff80000000 + 0x200000 + 511 * 8)
    /* 낮은 L3[0] -> 낮은 L2 (물리 0~1 GiB 제자리), 높은 L3[510] -> 커널 L2 (0xffffffff80000000~) */
    mov $(pvh_pd_low - 0xffffffff80000000 + 0x200000 + 3), %eax
    mov %eax, (pvh_pdpt_low - 0xffffffff80000000 + 0x200000)
    mov $(pvh_pd_high - 0xffffffff80000000 + 0x200000 + 3), %eax
    mov %eax, (pvh_pdpt_high - 0xffffffff80000000 + 0x200000 + 510 * 8)

    /* 낮은 L2: 2 MiB 큰 페이지 512개 = 물리 0~1 GiB */
    mov $(pvh_pd_low - 0xffffffff80000000 + 0x200000), %edi
    xor %ecx, %ecx
1:
    mov %ecx, %eax
    shl $21, %eax
    or $0x83, %eax                                  /* 있음 | 쓰기 | 큰 페이지 */
    mov %eax, (%edi, %ecx, 8)
    inc %ecx
    cmp $512, %ecx
    jb 1b

    /* 커널 L2: 커널 끝(_end)까지만 2 MiB 큰 페이지로. 물리 KERNEL_PHYS부터. */
    mov $(pvh_pd_high - 0xffffffff80000000 + 0x200000), %edi
    mov $(_end - 0xffffffff80000000 + 0x200000 + 0x1fffff), %edx
    shr $21, %edx                                   /* 매핑할 끝(2 MiB 단위, 물리) */
    mov $1, %ecx                                    /* 물리 2 MiB(=KERNEL_PHYS)부터 */
    xor %ebx, %ebx                                  /* L2 칸 번호 */
2:
    mov %ecx, %eax
    shl $21, %eax
    or $0x83, %eax
    mov %eax, (%edi, %ebx, 8)
    inc %ecx
    inc %ebx
    cmp %edx, %ecx
    jb 2b

    /* CR4.PAE, CR3, EFER.LME + EFER.NXE, CR0.PG + CR0.WP: 롱 모드 켜기 */
    mov %cr4, %eax
    or $(1 << 5), %eax
    mov %eax, %cr4
    mov $(pvh_pml4 - 0xffffffff80000000 + 0x200000), %eax
    mov %eax, %cr3
    mov $0xc0000080, %ecx
    rdmsr
    or $((1 << 8) | (1 << 11)), %eax
    wrmsr
    mov %cr0, %eax
    or $((1 << 31) | (1 << 16) | 1), %eax
    mov %eax, %cr0
    ljmp $0x08, $(pvh_start64 - 0xffffffff80000000 + 0x200000)

    .code64
pvh_start64:
    /* 아직 낮은 제자리 매핑에서 돌고 있어요. 높은 주소(커널이 링크된 곳)로 뛰어요. */
    movabs $pvh_high64, %rax
    jmp *%rax
pvh_high64:
    xor %eax, %eax
    mov %eax, %ds
    mov %eax, %es
    mov %eax, %ss
    mov %eax, %fs
    mov %eax, %gs
    movabs $pvh_stack_top, %rsp
    mov %esi, %edi                                  /* 첫 인자: hvm_start_info 물리 주소 */
    xor %ebp, %ebp
    call pvh_main
3:
    hlt
    jmp 3b

    .section .rodata.pvh, "a"
    .balign 8
pvh_gdt:
    .quad 0
    .quad 0x00af9a000000ffff                        /* 0x08: 64비트 코드 */
    .quad 0x00cf92000000ffff                        /* 0x10: 데이터 */
pvh_gdt_desc:
    .word 23
    .long pvh_gdt - 0xffffffff80000000 + 0x200000

    .section .bss.pvh, "aw", @nobits
    .balign 4096
pvh_pml4:      .skip 4096
pvh_pdpt_low:  .skip 4096
pvh_pd_low:    .skip 4096
pvh_pdpt_high: .skip 4096
pvh_pd_high:   .skip 4096
    .global pvh_pml4
pvh_stack_bottom:
    .skip 128 * 1024                                /* 태스크 0번의 커널 스택 (bootloader 길과 같은 128 KiB) */
pvh_stack_top:
    .text
"#,
    options(att_syntax)
);

unsafe extern "C" {
    static mut pvh_pml4: [u64; 512];
}

/// Xen의 hvm_start_info (arch-x86/hvm/start_info.h). 버전 1부터 메모리 지도가 들어 있어요.
#[repr(C)]
struct StartInfo {
    magic: u32,
    version: u32,
    flags: u32,
    nr_modules: u32,
    modlist_paddr: u64,
    cmdline_paddr: u64,
    rsdp_paddr: u64,
    memmap_paddr: u64,
    memmap_entries: u32,
    reserved: u32,
}
const START_MAGIC: u32 = 0x336e_c578;

#[repr(C)]
struct ModListEntry {
    paddr: u64,
    size: u64,
    cmdline_paddr: u64,
    reserved: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MemMapEntry {
    addr: u64,
    size: u64,
    kind: u32,
    reserved: u32,
}

/// 커널 안의 정적 변수 주소(가상)를 물리 주소로.
fn kernel_phys(virt: u64) -> u64 {
    virt - KERNEL_VIRT + KERNEL_PHYS
}

#[repr(C, align(4096))]
struct Table([u64; 512]);

/// 물리 메모리 매핑용 페이지 테이블. L3 한 장 + 1 GiB마다 L2 한 장. 64 GiB까지예요.
const PHYS_MAP_GIB: usize = 64;
static mut PHYS_L3: Table = Table([0; 512]);
static mut PHYS_L2: [Table; PHYS_MAP_GIB] = [const { Table([0; 512]) }; PHYS_MAP_GIB];

const MAX_REGIONS: usize = 128;
static mut REGIONS: [MemoryRegion; MAX_REGIONS] =
    [const { MemoryRegion { start: 0, end: 0, kind: MemoryRegionKind::Bootloader } }; MAX_REGIONS];
static mut BOOT_INFO: core::mem::MaybeUninit<BootInfo> = core::mem::MaybeUninit::uninit();

/// 커널 명령줄(VM 관리자가 준 것). Firecracker는 virtio-mmio 장치 위치를 여기로 알려 줘요.
static mut CMDLINE: [u8; 512] = [0; 512];
static CMDLINE_LEN: AtomicU64 = AtomicU64::new(0);

/// (44단계) 명령줄에 이 낱말(`ferrox.selftest`)이나 `낱말=1`이 있는지. BIOS·UEFI(부트로더)로 켜면 명령줄이 없어서 늘 거짓이에요.
pub fn cmdline_flag(flag: &str) -> bool {
    cmdline().split_whitespace().any(|w| w == flag || w.strip_prefix(flag).and_then(|r| r.strip_prefix('=')).map(|v| v == "1" || v == "on" || v == "yes").unwrap_or(false))
}

pub fn cmdline() -> &'static str {
    let len = CMDLINE_LEN.load(Ordering::Relaxed) as usize;
    let bytes: &[u8; 512] = unsafe { &*(&raw const CMDLINE) };
    let bytes = &bytes[..len];
    core::str::from_utf8(bytes).unwrap_or("")
}

unsafe extern "C" {
    static _end: u8;
}

/// 32비트 어셈블리가 64비트로 올라온 뒤 부르는 곳. 아직 낮은 1 GiB 제자리 매핑이 살아 있어요.
#[unsafe(no_mangle)]
extern "C" fn pvh_main(start_info: u64) -> ! {
    crate::serial::init();
    BOOTED.store(true, Ordering::Relaxed);
    assert!(start_info < 0x4000_0000, "hvm_start_info above 1 GiB");
    // VM 관리자마다 구조체를 두는 자리가 달라서(8바이트 경계가 아닐 수도 있어요) 모두 read_unaligned로 복사해 읽어요.
    let si = unsafe { (start_info as *const StartInfo).read_unaligned() };
    if si.magic != START_MAGIC {
        crate::serial_println!("[pvh] hvm_start_info 마법 수가 틀려요: {:#x}", si.magic);
        loop {}
    }
    if si.version < 1 || si.memmap_paddr == 0 {
        crate::serial_println!("[pvh] 메모리 지도가 없어요(hvm_start_info 버전 {}). 켤 수 없어요.", si.version);
        loop {}
    }
    let mut memmap_copy = [MemMapEntry { addr: 0, size: 0, kind: 0, reserved: 0 }; 64];
    let entries = (si.memmap_entries as usize).min(memmap_copy.len());
    for (i, e) in memmap_copy[..entries].iter_mut().enumerate() {
        *e = unsafe { (si.memmap_paddr as *const MemMapEntry).add(i).read_unaligned() };
    }
    let memmap = &memmap_copy[..entries];

    // --- 1. 물리 메모리 전체를 PHYS_MAP에 매핑 (2 MiB 큰 페이지) ---------------------------
    // RAM(1), ACPI(3, 4) 구역의 끝까지 매핑해요. 장치 레지스터는 memory::map_mmio가 따로 매핑해요.
    let top = memmap
        .iter()
        .filter(|e| matches!(e.kind, 1 | 3 | 4))
        .map(|e| e.addr + e.size)
        .max()
        .unwrap_or(0);
    let gib = (top.div_ceil(1 << 30) as usize).clamp(1, PHYS_MAP_GIB);
    unsafe {
        let l3 = &mut *(&raw mut PHYS_L3);
        let l2s = &mut *(&raw mut PHYS_L2);
        for g in 0..gib {
            for i in 0..512 {
                l2s[g].0[i] = ((g as u64) << 30) + ((i as u64) << 21) | 0x83;
            }
            l3.0[g] = kernel_phys(&l2s[g] as *const Table as u64) | 3;
        }
        let pml4 = &mut *(&raw mut pvh_pml4);
        pml4[((PHYS_MAP >> 39) & 0x1ff) as usize] = kernel_phys(l3 as *const Table as u64) | 3;
        core::arch::asm!("mov {0}, cr3", "mov cr3, {0}", out(reg) _, options(nostack));
    }
    let phys = |p: u64| PHYS_MAP + p;

    // --- 2. 메모리 지도 --------------------------------------------------------------------
    let kernel_end = kernel_phys(&raw const _end as u64);
    let mut ramdisk = (0u64, 0u64);
    if si.nr_modules > 0 && si.modlist_paddr != 0 {
        let m = unsafe { (phys(si.modlist_paddr) as *const ModListEntry).read_unaligned() };
        ramdisk = (m.paddr, m.size);
    }
    // 쓰면 안 되는 곳: 커널, 램디스크. (hvm_start_info는 1 MiB 아래라 프레임 할당기가 쓰지 않아요.
    // 다 읽은 뒤라 나중에 AP 트램펄린이 그 자리를 써도 괜찮아요.)
    let holes = [(KERNEL_PHYS, (kernel_end + 0xfff) & !0xfff), (ramdisk.0 & !0xfff, (ramdisk.0 + ramdisk.1 + 0xfff) & !0xfff)];
    let regions = unsafe { &mut *(&raw mut REGIONS) };
    let mut n = 0;
    let mut push = |start: u64, end: u64, kind: MemoryRegionKind| {
        if end > start && n < MAX_REGIONS {
            regions[n] = MemoryRegion { start, end, kind };
            n += 1;
        }
    };
    for e in memmap {
        let (start, end) = (e.addr, e.addr + e.size);
        if e.kind != 1 {
            push(start, end, MemoryRegionKind::UnknownBios(e.kind));
            continue;
        }
        // 쓸 수 있는 구역에서 구멍을 빼고 남은 조각들
        let mut pieces = Pieces::one(start, end);
        for &(hs, he) in holes.iter().filter(|h| h.1 > h.0) {
            pieces = pieces.cut(hs, he, &mut push);
        }
        for &(s, e2) in pieces.iter() {
            // 프레임 할당기는 4 KiB 경계의 프레임만 다뤄요. 조각을 안쪽으로 맞춰요.
            push((s + 0xfff) & !0xfff, e2 & !0xfff, MemoryRegionKind::Usable);
        }
    }

    // --- 3. 명령줄 ------------------------------------------------------------------------
    if si.cmdline_paddr != 0 {
        let src = phys(si.cmdline_paddr) as *const u8;
        let buf = unsafe { &mut *(&raw mut CMDLINE) };
        let mut len = 0;
        while len < buf.len() {
            let c = unsafe { src.add(len).read() };
            if c == 0 {
                break;
            }
            buf[len] = c;
            len += 1;
        }
        CMDLINE_LEN.store(len as u64, Ordering::Relaxed);
    }

    // --- 4. ACPI RSDP: hvm_start_info에 없으면 BIOS 영역(EBDA, 0xE0000~0xFFFFF)에서 찾아요 ---------
    let rsdp = if si.rsdp_paddr != 0 { Some(si.rsdp_paddr) } else { find_rsdp(phys) };

    // --- 5. BootInfo를 만들어 kernel_main으로 --------------------------------------------
    let info = unsafe {
        let info = (*(&raw mut BOOT_INFO)).write(BootInfo::new((&mut regions[..n]).into()));
        info.physical_memory_offset = Optional::Some(PHYS_MAP);
        info.rsdp_addr = rsdp.into();
        if ramdisk.1 > 0 {
            info.ramdisk_addr = Optional::Some(PHYS_MAP + ramdisk.0);
            info.ramdisk_len = ramdisk.1;
        }
        info.kernel_addr = KERNEL_PHYS;
        info.kernel_len = kernel_end - KERNEL_PHYS;
        info.kernel_image_offset = KERNEL_VIRT - KERNEL_PHYS;
        info
    };
    crate::serial_println!("[pvh] 펌웨어 없이 PVH로 켜졌어요: hvm_start_info {:#x}, 메모리 지도 {}칸, 물리 메모리 {} GiB 매핑, 램디스크 {} KiB, 명령줄 \"{}\"",
        start_info, memmap.len(), gib, ramdisk.1 / 1024, cmdline());
    crate::kernel_main(info)
}

/// 쓸 수 있는 구역 조각들에서 [hs, he)를 잘라 내는 작은 도우미.
/// (힙이 아직 없어서 Vec을 못 써요. 조각은 많아야 몇 개라 고정 크기 배열로 해요.)
#[derive(Clone, Copy)]
struct Pieces {
    items: [(u64, u64); 8],
    len: usize,
}

impl Pieces {
    fn one(s: u64, e: u64) -> Pieces {
        let mut p = Pieces { items: [(0, 0); 8], len: 0 };
        p.add(s, e);
        p
    }

    fn iter(&self) -> core::slice::Iter<'_, (u64, u64)> {
        self.items[..self.len].iter()
    }

    /// 구멍 [hs, he)를 빼요. 잘려 나간 부분은 Bootloader 구역으로 알려요(커널과 램디스크).
    fn cut(self, hs: u64, he: u64, push: &mut impl FnMut(u64, u64, MemoryRegionKind)) -> Pieces {
        let mut out = Pieces { items: [(0, 0); 8], len: 0 };
        for &(s, e) in self.iter() {
            if he <= s || hs >= e {
                out.add(s, e);
                continue;
            }
            out.add(s, hs.max(s).min(e));
            push(hs.max(s), he.min(e), MemoryRegionKind::Bootloader);
            out.add(he.min(e).max(s), e);
        }
        out
    }

    fn add(&mut self, s: u64, e: u64) {
        if e > s && self.len < self.items.len() {
            self.items[self.len] = (s, e);
            self.len += 1;
        }
    }
}

/// ACPI 규격의 RSDP 찾기: EBDA 첫 1 KiB와 0xE0000~0xFFFFF에서 16바이트 경계마다 "RSD PTR "를 찾고 합계를 확인해요.
fn find_rsdp(phys: impl Fn(u64) -> u64) -> Option<u64> {
    let ebda = (unsafe { (phys(0x40e) as *const u16).read_unaligned() } as u64) << 4;
    let ranges = [(ebda, ebda + 1024), (0xe0000, 0x100000)];
    for (start, end) in ranges {
        if start == 0 {
            continue;
        }
        let mut p = start;
        while p + 20 <= end {
            let bytes = unsafe { core::slice::from_raw_parts(phys(p) as *const u8, 20) };
            if &bytes[..8] == b"RSD PTR " && bytes.iter().fold(0u8, |a, &b| a.wrapping_add(b)) == 0 {
                return Some(p);
            }
            p += 16;
        }
    }
    None
}

/// (22단계) 커널에 들어온 뒤 첫 사용자 프로그램을 띄우기 직전까지 걸린 시간과, 그때 쓰고 있는 메모리를 알려요.
/// 이 줄은 시리얼과 커널 기록(dmesg)에 남아요. 형식을 바꾸면 tools/boot_time.py도 고쳐야 해요.
pub fn report_boot() {
    let cycles = crate::net::rdtsc().saturating_sub(PVH_ENTRY_TSC.load(Ordering::Relaxed));
    let us = crate::net::tsc_to_us(cycles);
    let (frames, usable) = crate::memory::frame_stats();
    let used_kib = frames as u64 * 4;
    crate::serial_println!("[boot] kernel entry -> first program: {}.{:03} ms, memory in use {} KiB of {} KiB, path {}",
        us / 1000, us % 1000, used_kib, usable / 1024,
        if BOOTED.load(Ordering::Relaxed) { "pvh" } else { "bootloader" });
}
