//! (14단계) 로컬 APIC과 ACPI MADT
//!
//! CPU마다 "로컬 APIC"이라는 인터럽트 장치가 붙어 있어요. 메모리 주소(보통 0xFEE00000)에
//! 레지스터가 보이고, 이것으로
//!   - 다른 CPU에게 인터럽트를 보내고(IPI),
//!   - CPU마다 따로 도는 타이머를 켜요.
//! 키보드, 디스크, 네트워크 같은 장치 인터럽트는 지금처럼 0번 CPU의 옛 PIC으로 받아요
//! (I/O APIC으로 여러 CPU에 나눠 주는 것은 로드맵에 있어요).
//!
//! 어떤 CPU들이 있는지는 펌웨어가 만든 ACPI 표 중 MADT("APIC")에 적혀 있어요.

use crate::memory;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

const REG_ID: u64 = 0x20;
const REG_TPR: u64 = 0x80;
const REG_EOI: u64 = 0xb0;
const REG_SVR: u64 = 0xf0;
const REG_ESR: u64 = 0x280;
const REG_ICR_LOW: u64 = 0x300;
const REG_ICR_HIGH: u64 = 0x310;
const REG_LVT_TIMER: u64 = 0x320;
const REG_LVT_LINT0: u64 = 0x350;
const REG_LVT_LINT1: u64 = 0x360;
const REG_LVT_ERROR: u64 = 0x370;
const REG_TIMER_INIT: u64 = 0x380;
const REG_TIMER_CURRENT: u64 = 0x390;
const REG_TIMER_DIVIDE: u64 = 0x3e0;

const MASKED: u32 = 1 << 16;

static BASE: AtomicU64 = AtomicU64::new(0);
/// 타이머 한 틱(10 ms)에 로컬 APIC 타이머가 세는 수(16분주)
static COUNT_PER_TICK: AtomicU32 = AtomicU32::new(0);

fn read(reg: u64) -> u32 {
    unsafe { ((BASE.load(Ordering::Relaxed) + reg) as *const u32).read_volatile() }
}

fn write(reg: u64, value: u32) {
    unsafe { ((BASE.load(Ordering::Relaxed) + reg) as *mut u32).write_volatile(value) };
}

fn rdmsr(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    unsafe { core::arch::asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nostack, preserves_flags)) };
    ((hi as u64) << 32) | lo as u64
}

pub fn present() -> bool {
    BASE.load(Ordering::Relaxed) != 0
}

/// 0번 CPU: 로컬 APIC 레지스터를 매핑하고 켜요.
pub fn init_bsp() -> Result<u64, &'static str> {
    let physical = rdmsr(0x1b) & 0xf_ffff_f000;
    // (25단계) PIT이 없는 기계에서는 ioapic::start가 부팅 초기에 이미 켰어요. 두 번째로 켜면 타이머가 멈춰요.
    if present() {
        return Ok(physical);
    }
    let virt = memory::map_mmio(physical, 0x1000)?;
    BASE.store(virt, Ordering::Relaxed);
    enable_local(true);
    Ok(physical)
}

/// 이 CPU의 로컬 APIC을 켜요. 0번 CPU는 옛 PIC 인터럽트가 계속 들어오게 LINT0을 ExtINT로 둬요.
pub fn enable_local(bsp: bool) {
    write(REG_TPR, 0);
    write(REG_SVR, 0x100 | crate::smp::VECTOR_SPURIOUS as u32);
    write(REG_LVT_TIMER, MASKED);
    write(REG_LVT_ERROR, MASKED);
    if bsp {
        write(REG_LVT_LINT0, 0x700); // ExtINT: PIC이 보내는 인터럽트를 그대로 받아요
        write(REG_LVT_LINT1, 0x400); // NMI
    } else {
        write(REG_LVT_LINT0, MASKED);
        write(REG_LVT_LINT1, 0x400);
    }
    write(REG_ESR, 0);
    write(REG_ESR, 0);
    eoi();
}

pub fn id() -> u32 {
    if !present() {
        return 0;
    }
    read(REG_ID) >> 24
}

pub fn eoi() {
    write(REG_EOI, 0);
}

fn send(apic_id: u32, low: u32) {
    write(REG_ICR_HIGH, apic_id << 24);
    write(REG_ICR_LOW, low);
    while read(REG_ICR_LOW) & (1 << 12) != 0 {
        core::hint::spin_loop();
    }
}

pub fn send_ipi(apic_id: u32, vector: u8) {
    send(apic_id, vector as u32);
}

pub fn send_init(apic_id: u32) {
    send(apic_id, 0x4500); // INIT, level assert
}

pub fn send_sipi(apic_id: u32, page: u8) {
    send(apic_id, 0x4600 | page as u32); // Start-up: CPU가 page * 4096에서 리얼 모드로 시작해요
}

pub fn send_nmi_all_but_self() {
    if present() {
        write(REG_ICR_HIGH, 0);
        write(REG_ICR_LOW, 0xc_0400); // 나를 뺀 모두, NMI
    }
}

/// 0번 CPU의 PIT로 로컬 APIC 타이머와 TSC의 빠르기를 재요.
/// (44단계) 예전에는 PIT 틱(10 ms) 5번 = 50 ms를 기다렸어요. 이제 PIT 채널 0의 카운터를 직접 읽어(latch)
/// 8 ms만 재요. 틱 인터럽트가 늦게 오는 만큼의 오차(TCG에서 수십 µs)도 없어져서 더 정확해요.
/// (44단계 점검) 호스트가 바빠 이 CPU가 재는 도중 멈췄다 가면 다시 재요. 계산은 pitcal.rs에 있어요.
pub fn calibrate() {
    use crate::pitcal::{self, Sample};
    let divisor = pitcal::PIT_HZ as u32 / crate::pic::TIMER_HZ;
    let mut sample = || unsafe {
        let before = crate::net::rdtsc();
        crate::port::outb(0x43, 0x00); // 채널 0 값 붙잡기(latch)
        let apic = read(REG_TIMER_CURRENT);
        let after = crate::net::rdtsc();
        let lo = crate::port::inb(0x40) as u32;
        let hi = crate::port::inb(0x40) as u32;
        Sample { before, after, apic, pit: lo | hi << 8 }
    };
    write(REG_TIMER_DIVIDE, 0x3); // 16으로 나눠요
    write(REG_LVT_TIMER, MASKED);
    // 인터럽트가 끼면 읽기 사이가 벌어져요. 한 번 재는 동안(8 ms)만 막고, 다시 잴 때는 그 사이에 밀린 틱을 받아요.
    let result = pitcal::measure(divisor, |d| {
        crate::interrupts::without_interrupts(|| {
            write(REG_TIMER_INIT, u32::MAX);
            pitcal::window(d, &mut sample)
        })
    });
    write(REG_TIMER_INIT, 0);
    let Some(w) = result else {
        // PIT이 멈췄어요(pic::init 때는 돌았어요). 끝없이 기다리지 않고 PIT 없는 기계처럼 다른 데서 알아내요.
        let per_us = crate::ioapic::measure_tsc().map(|r| r.0).unwrap_or(1000);
        crate::serial_println!("[!!] PIT counter does not move, TSC {} MHz from another clock", per_us);
        crate::net::set_tsc_per_us(per_us);
        calibrate_with_tsc(per_us);
        return;
    };
    if !w.clean {
        crate::clock::TSC_TRUSTED.store(false, Ordering::Relaxed);
        crate::serial_println!("[!!] 호스트가 너무 바빠서 TSC 빠르기를 깨끗하게 재지 못했어요. 시계가 조금 틀릴 수 있어요");
    }
    // 10 ms 틱 하나에 APIC 타이머가 세는 값
    COUNT_PER_TICK.store((w.per_us(w.apic, 10_000) as u32).max(1000), Ordering::Relaxed);
    crate::net::set_tsc_per_us(w.per_us(w.tsc, 1));
}

/// (25단계) PIT 없이: TSC 빠르기(사이클/µs)를 알 때 로컬 APIC 타이머가 10 ms에 몇을 세는지 TSC로 재요.
/// (44단계 점검) 정확히 10 ms에 멈추지 못하고 더 지났으면(호스트가 바쁠 때) 실제로 지난 만큼으로 셈해요.
pub fn calibrate_with_tsc(tsc_per_us: u64) {
    write(REG_TIMER_DIVIDE, 0x3);
    write(REG_LVT_TIMER, MASKED);
    let want = tsc_per_us * 10_000;
    write(REG_TIMER_INIT, u32::MAX);
    let start = crate::net::rdtsc();
    while crate::net::rdtsc() - start < want {
        core::hint::spin_loop();
    }
    let used = (u32::MAX - read(REG_TIMER_CURRENT)) as u64;
    let took = (crate::net::rdtsc() - start).max(1);
    write(REG_TIMER_INIT, 0);
    COUNT_PER_TICK.store(((used as u128 * want as u128 / took as u128) as u32).max(1000), Ordering::Relaxed);
}

/// (25단계) 0번 CPU도 로컬 APIC 타이머로 100 Hz를 울려요(PIT 대신). vector는 PIT과 같은 32번이에요.
pub fn start_bsp_timer(vector: u8) {
    write(REG_TIMER_DIVIDE, 0x3);
    write(REG_LVT_TIMER, (1 << 17) | vector as u32);
    write(REG_TIMER_INIT, COUNT_PER_TICK.load(Ordering::Relaxed));
}

pub fn count_per_tick() -> u32 {
    COUNT_PER_TICK.load(Ordering::Relaxed)
}

/// AP: 100 Hz로 주기적으로 울리는 타이머를 켜요(스케줄러가 시간 조각을 나눌 때 써요).
pub fn start_timer() {
    write(REG_TIMER_DIVIDE, 0x3);
    write(REG_LVT_TIMER, (1 << 17) | crate::smp::VECTOR_LAPIC_TIMER as u32);
    write(REG_TIMER_INIT, COUNT_PER_TICK.load(Ordering::Relaxed));
}

// ---------------------------------------------------------------------------
// ACPI
// ---------------------------------------------------------------------------

fn phys<T: Copy>(address: u64) -> T {
    unsafe { (memory::phys_to_virt(address) as *const T).read_unaligned() }
}

fn checksum_ok(address: u64, len: usize) -> bool {
    let bytes = unsafe { core::slice::from_raw_parts(memory::phys_to_virt(address) as *const u8, len) };
    bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b)) == 0
}

/// MADT에서 켤 수 있는 CPU들의 로컬 APIC ID를 모아요.
/// (23단계) ACPI가 없을 때(QEMU microvm acpi=off, 옛 Firecracker): 인텔 MP 표에서 CPU의 로컬 APIC ID를 찾아요.
/// "_MP_" 떠 있는 포인터(16바이트 경계)를 EBDA 첫 1 KiB, 기본 메모리 마지막 1 KiB, 0xF0000~0xFFFFF에서 찾고,
/// 그것이 가리키는 "PCMP" 설정 표에서 프로세서 칸(종류 0, 20바이트, 켜짐 비트)을 모아요.
pub fn mp_table_cpus() -> Result<Vec<u32>, &'static str> {
    let table = mp_table()?;
    let len = phys::<u16>(table + 4) as u64;
    // 칸 수(34번 칸)는 0으로 두는 만드는 쪽도 있어서(QEMU microvm) 표 길이 끝까지 읽어요.
    let mut ids = Vec::new();
    let mut at = table + 44;
    while at < table + len {
        match phys::<u8>(at) {
            0 => {
                let id = phys::<u8>(at + 1);
                let flags = phys::<u8>(at + 3);
                if flags & 1 != 0 {
                    ids.push(id as u32);
                }
                at += 20;
            }
            1..=4 => at += 8,
            _ => return Err("unknown MP table entry"),
        }
    }
    if ids.is_empty() {
        return Err("no processors in the MP table");
    }
    Ok(ids)
}

/// MP 설정 표("PCMP")의 물리 주소
fn mp_table() -> Result<u64, &'static str> {
    let ebda = (phys::<u16>(0x40e) as u64) << 4;
    let mut areas: Vec<(u64, u64)> = Vec::new();
    if (0x80000..0xa0000).contains(&ebda) {
        areas.push((ebda, 1024));
    }
    areas.push((0x9fc00, 1024));
    areas.push((0xf0000, 0x10000));
    let mut fp = None;
    'search: for (start, len) in areas {
        let mut a = start;
        while a + 16 <= start + len {
            if phys::<[u8; 4]>(a) == *b"_MP_" && phys::<u8>(a + 8) == 1 && checksum_ok(a, 16) {
                fp = Some(a);
                break 'search;
            }
            a += 16;
        }
    }
    let fp = fp.ok_or("no MP floating pointer")?;
    let table = phys::<u32>(fp + 4) as u64;
    if table == 0 {
        return Err("MP default configuration (no table)");
    }
    if phys::<[u8; 4]>(table) != *b"PCMP" {
        return Err("bad MP table signature");
    }
    let len = phys::<u16>(table + 4) as u64;
    if !checksum_ok(table, len as usize) {
        return Err("bad MP table checksum");
    }
    Ok(table)
}

/// (25단계) RSDT/XSDT에서 이름(sig)이 같은 ACPI 표의 물리 주소를 찾아요.
pub fn find_table(rsdp: u64, want: &[u8; 4]) -> Result<u64, &'static str> {
    let sig: [u8; 8] = phys(rsdp);
    if &sig != b"RSD PTR " {
        return Err("bad RSDP signature");
    }
    let revision: u8 = phys(rsdp + 15);
    let (table, entry_size) = if revision >= 2 {
        let xsdt: u64 = phys(rsdp + 24);
        if xsdt != 0 { (xsdt, 8) } else { (phys::<u32>(rsdp + 16) as u64, 4) }
    } else {
        (phys::<u32>(rsdp + 16) as u64, 4)
    };
    let len: u32 = phys(table + 4);
    if len < 36 || !checksum_ok(table, len as usize) {
        return Err("bad RSDT/XSDT");
    }
    let count = (len as u64 - 36) / entry_size;
    for i in 0..count {
        let at = table + 36 + i * entry_size;
        let sdt = if entry_size == 8 { phys::<u64>(at) } else { phys::<u32>(at) as u64 };
        let sig: [u8; 4] = phys(sdt);
        if &sig == want {
            return Ok(sdt);
        }
    }
    Err("no such ACPI table")
}

/// (25단계) MADT의 첫 I/O APIC(주소, 첫 GSI)과 ISA IRQ 바꿔 끼우기 칸들(IRQ, GSI, 극성·트리거 비트).
pub fn madt_ioapic(rsdp: u64) -> Result<(u64, u32, Vec<(u8, u32, u16)>), &'static str> {
    let sdt = find_table(rsdp, b"APIC")?;
    let mlen: u32 = phys(sdt + 4);
    let mut ioapic = None;
    let mut overrides = Vec::new();
    let mut p = sdt + 44;
    while p + 2 <= sdt + mlen as u64 {
        let kind: u8 = phys(p);
        let elen: u8 = phys(p + 1);
        if elen < 2 {
            break;
        }
        if kind == 1 && elen >= 12 && ioapic.is_none() {
            ioapic = Some((phys::<u32>(p + 4) as u64, phys::<u32>(p + 8)));
        } else if kind == 2 && elen >= 10 {
            overrides.push((phys::<u8>(p + 3), phys::<u32>(p + 4), phys::<u16>(p + 8)));
        }
        p += elen as u64;
    }
    let (address, gsi) = ioapic.ok_or("no I/O APIC in the MADT")?;
    Ok((address, gsi, overrides))
}

/// (25단계) ACPI가 없을 때: MP 표의 I/O APIC 칸(종류 2)에서 주소를 찾아요.
pub fn mp_table_ioapic() -> Result<(u64, u32, Vec<(u8, u32, u16)>), &'static str> {
    let table = mp_table()?;
    let len = phys::<u16>(table + 4) as u64;
    let mut at = table + 44;
    while at < table + len {
        match phys::<u8>(at) {
            0 => at += 20,
            2 => {
                if phys::<u8>(at + 3) & 1 != 0 {
                    return Ok((phys::<u32>(at + 4) as u64, 0, Vec::new()));
                }
                at += 8;
            }
            1 | 3 | 4 => at += 8,
            _ => break,
        }
    }
    Err("no I/O APIC in the MP table")
}

pub fn madt_cpus(rsdp: u64) -> Result<Vec<u32>, &'static str> {
    let sig: [u8; 8] = phys(rsdp);
    if &sig != b"RSD PTR " {
        return Err("bad RSDP signature");
    }
    let revision: u8 = phys(rsdp + 15);
    let (table, entry_size) = if revision >= 2 {
        let xsdt: u64 = phys(rsdp + 24);
        if xsdt != 0 { (xsdt, 8) } else { (phys::<u32>(rsdp + 16) as u64, 4) }
    } else {
        (phys::<u32>(rsdp + 16) as u64, 4)
    };
    let len: u32 = phys(table + 4);
    if len < 36 || !checksum_ok(table, len as usize) {
        return Err("bad RSDT/XSDT");
    }
    let count = (len as u64 - 36) / entry_size;
    for i in 0..count {
        let at = table + 36 + i * entry_size;
        let sdt = if entry_size == 8 { phys::<u64>(at) } else { phys::<u32>(at) as u64 };
        let sig: [u8; 4] = phys(sdt);
        if &sig != b"APIC" {
            continue;
        }
        let mlen: u32 = phys(sdt + 4);
        let mut ids = Vec::new();
        let mut p = sdt + 44;
        while p + 2 <= sdt + mlen as u64 {
            let kind: u8 = phys(p);
            let elen: u8 = phys(p + 1);
            if elen < 2 {
                break;
            }
            if kind == 0 && elen >= 8 {
                let apic_id: u8 = phys(p + 3);
                let flags: u32 = phys(p + 4);
                if flags & 0b11 != 0 {
                    ids.push(apic_id as u32);
                }
            } else if kind == 9 && elen >= 16 {
                let apic_id: u32 = phys(p + 4);
                let flags: u32 = phys(p + 8);
                if flags & 0b11 != 0 {
                    ids.push(apic_id);
                }
            }
            p += elen as u64;
        }
        return Ok(ids);
    }
    Err("no MADT")
}

// ---------------------------------------------------------------------------
// (25단계) ACPI 전원 끄기
// ---------------------------------------------------------------------------

/// 부팅 때 받은 RSDP 물리 주소(없으면 0)
static RSDP: AtomicU64 = AtomicU64::new(0);

pub fn set_rsdp(rsdp: Option<u64>) {
    RSDP.store(rsdp.unwrap_or(0), Ordering::Relaxed);
}

/// DSDT에서 \_S5_ 패키지의 첫 값(SLP_TYP)을 찾아요. AML을 다 해석하지 않고 흔한 모양만 읽어요:
/// `_S5_` 12(PackageOp) 길이 개수 값...  값은 0A xx(바이트), 00(Zero), 01(One) 중 하나예요.
fn s5_sleep_type(dsdt: u64) -> Option<u8> {
    let len: u32 = phys(dsdt + 4);
    if !(36..0x10_0000).contains(&len) {
        return None;
    }
    let bytes = unsafe { core::slice::from_raw_parts(memory::phys_to_virt(dsdt) as *const u8, len as usize) };
    let at = bytes.windows(4).position(|w| w == b"_S5_")?;
    let mut i = at + 4;
    if *bytes.get(i)? != 0x12 {
        return None;
    }
    i += 1;
    let lead = *bytes.get(i)?;
    i += 1 + (lead >> 6) as usize; // 패키지 길이(1~4바이트)
    i += 1; // 원소 개수
    match *bytes.get(i)? {
        0x0a => bytes.get(i + 1).copied(),
        0x00 => Some(0),
        0x01 => Some(1),
        v if v < 8 => Some(v),
        _ => None,
    }
}

/// ACPI 일반 주소(GAS, 12바이트)에 1바이트를 써요. 공간 0 = 메모리, 1 = I/O 포트.
fn gas_write_u8(gas: u64, value: u8) -> bool {
    let space: u8 = phys(gas);
    let address: u64 = phys(gas + 4);
    if address == 0 {
        return false;
    }
    match space {
        0 => match memory::map_mmio(address, 1) {
            Ok(v) => {
                unsafe { (v as *mut u8).write_volatile(value) };
                true
            }
            Err(_) => false,
        },
        1 => {
            unsafe { crate::port::outb(address as u16, value) };
            true
        }
        _ => false,
    }
}

/// FADT를 보고 S5(전원 끄기)로 들어가요. 돌아오면 실패예요.
/// - 축소 하드웨어 ACPI(Cloud Hypervisor, QEMU microvm acpi=on): 잠자기 제어 레지스터에 SLP_TYP<<2 | SLP_EN(1<<5).
/// - 보통 PC: PM1a 제어 블록에 SLP_TYP<<10 | SLP_EN(1<<13).
pub fn acpi_power_off() -> Option<&'static str> {
    let rsdp = RSDP.load(Ordering::Relaxed);
    if rsdp == 0 {
        return None;
    }
    let fadt = find_table(rsdp, b"FACP").ok()?;
    let len: u32 = phys(fadt + 4);
    let flags: u32 = if len >= 116 { phys(fadt + 112) } else { 0 };
    let mut dsdt = phys::<u32>(fadt + 40) as u64;
    if len >= 148 {
        let x: u64 = phys(fadt + 140);
        if x != 0 {
            dsdt = x;
        }
    }
    let hw_reduced = flags & (1 << 20) != 0;
    let typ = if dsdt != 0 { s5_sleep_type(dsdt) } else { None };
    crate::serial_println!("[acpi] FADT {:#x} (길이 {}), 축소 하드웨어 {}, _S5_ SLP_TYP {:?}", fadt, len, hw_reduced, typ);
    if hw_reduced && len >= 256 {
        let typ = typ.unwrap_or(5);
        // 쓰는 순간 VM이 꺼질 수 있어서 먼저 적어요.
        crate::serial_println!("[my_os] ACPI sleep control register로 끄기를 보내요(공간 {}, 주소 {:#x}, 값 {:#x})",
            phys::<u8>(fadt + 244), phys::<u64>(fadt + 248), ((typ & 7) << 2) | (1 << 5));
        if gas_write_u8(fadt + 244, ((typ & 7) << 2) | (1 << 5)) {
            return Some("ACPI sleep control register");
        }
    }
    let pm1a = if len >= 68 { phys::<u32>(fadt + 64) } else { 0 };
    if pm1a != 0 && pm1a <= 0xffff {
        let typ = typ.unwrap_or(0) as u16;
        crate::serial_println!("[my_os] ACPI PM1a control block {:#x}로 끄기를 보내요(값 {:#x})", pm1a, ((typ & 7) << 10) | (1 << 13));
        unsafe { crate::port::outw(pm1a as u16, ((typ & 7) << 10) | (1 << 13)) };
        return Some("ACPI PM1a control block");
    }
    None
}

