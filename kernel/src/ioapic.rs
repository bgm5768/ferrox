//! (25단계) 옛 PIC·PIT이 없는 기계: I/O APIC으로 장치 인터럽트를 받고, 로컬 APIC 타이머로 시계를 돌려요.
//!
//! PC에는 1980년대부터 8259 PIC(인터럽트 모으는 칩)와 8254 PIT(타이머 칩)이 있었어요. 24단계까지 Ferrox는
//! 0번 CPU의 시계(100 Hz)를 PIT으로, 키보드·시리얼·네트워크 인터럽트를 PIC으로 받았어요.
//! 그런데 Cloud Hypervisor는 둘 다 없어요(KVM의 I/O APIC만 있어요). 그래서 이런 기계에서는:
//!
//! 1. PIT이 도는지 먼저 봐요. 카운터가 움직이지 않으면 PIT이 없는 거예요.
//! 2. TSC(CPU 시계 카운터) 빠르기를 다른 데서 알아내요: KVM 시계(kvmclock)나 하이퍼바이저 CPUID,
//!    CMOS RTC의 주기 신호(1024 Hz), CPUID 0x15/0x16, 마지막으로 RTC 초가 바뀌는 순간.
//! 3. 로컬 APIC 타이머를 TSC에 맞춰 재고, 0번 CPU에서도 100 Hz로 울리게 해요. 인터럽트 번호는 PIT과
//!    같은 32번이라 타이머 처리 함수는 그대로예요.
//! 4. 장치 IRQ(시리얼 4번, virtio-mmio 카드 등)는 I/O APIC에서 PIC과 같은 번호(32 + IRQ)로 0번 CPU에 보내요.
//!    EOI(처리 끝)는 PIC 대신 로컬 APIC에 보내요. `pic::unmask`와 `pic::end_of_interrupt`가 알아서 골라요.

use crate::port::{inb, outb};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// I/O APIC으로 돌고 있는지(PIC·PIT 없음)
pub static ACTIVE: AtomicBool = AtomicBool::new(false);
static BASE: AtomicU64 = AtomicU64::new(0);
static PHYSICAL: AtomicU64 = AtomicU64::new(0);
static GSI_BASE: AtomicU32 = AtomicU32::new(0);
static PINS: AtomicU32 = AtomicU32::new(0);
/// TSC 빠르기를 어디서 알아냈는지(dmesg와 /proc에 보여요)
static SOURCE: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

pub const SOURCES: [&str; 6] = ["PIT", "kvmclock", "hypervisor CPUID", "RTC 1024 Hz", "CPUID 0x15", "RTC seconds"];

pub fn tsc_source() -> &'static str {
    SOURCES[SOURCE.load(Ordering::Relaxed)]
}

// ---------------------------------------------------------------------------
// 1. PIT이 있나요?
// ---------------------------------------------------------------------------

fn rdtsc() -> u64 {
    unsafe { core::arch::x86_64::_rdtsc() }
}

fn pit_count() -> u16 {
    unsafe {
        outb(0x43, 0x00); // 채널 0 값을 잡아 둬요(latch)
        let lo = inb(0x40) as u16;
        let hi = inb(0x40) as u16;
        (hi << 8) | lo
    }
}

/// PIT 채널 0이 세고 있으면 true. 없는 포트는 늘 같은 값(QEMU는 0xFF, 다른 VM은 0)을 돌려줘요.
/// pic::init이 채널 0을 100 Hz로 맞춘 뒤에 불러요.
pub fn pit_works() -> bool {
    let first = pit_count();
    let start = rdtsc();
    // 있으면 1 µs 안에 바뀌어요. 없으면 TSC 2억 사이클(빠른 CPU에서 0.1초 남짓)까지만 봐요.
    while rdtsc().wrapping_sub(start) < 200_000_000 {
        let now = pit_count();
        if now != first {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// 2. TSC 빠르기
// ---------------------------------------------------------------------------

fn cpuid(leaf: u32) -> (u32, u32, u32, u32) {
    let r = unsafe { core::arch::x86_64::__cpuid(leaf) };
    (r.eax, r.ebx, r.ecx, r.edx)
}

fn wrmsr(msr: u32, value: u64) {
    unsafe { core::arch::asm!("wrmsr", in("ecx") msr, in("eax") value as u32, in("edx") (value >> 32) as u32, options(nostack, preserves_flags)) };
}

/// KVM 위에서: 하이퍼바이저 CPUID 0x40000010(TSC kHz) 또는 kvmclock의 배율로 TSC 빠르기(사이클/µs)를 얻어요.
fn tsc_from_kvm() -> Option<(u64, usize)> {
    let (_, _, ecx, _) = cpuid(1);
    if ecx & (1 << 31) == 0 {
        return None; // 하이퍼바이저 위가 아니에요
    }
    let (max, b, c, d) = cpuid(0x4000_0000);
    let mut sig = [0u8; 12];
    sig[..4].copy_from_slice(&b.to_le_bytes());
    sig[4..8].copy_from_slice(&c.to_le_bytes());
    sig[8..].copy_from_slice(&d.to_le_bytes());
    if max >= 0x4000_0010 {
        let (khz, ..) = cpuid(0x4000_0010);
        if khz >= 1000 {
            return Some((khz as u64 / 1000, 2));
        }
    }
    if &sig[..9] != b"KVMKVMKVM" {
        return None;
    }
    let (features, ..) = cpuid(0x4000_0001);
    let msr = if features & (1 << 3) != 0 {
        0x4b56_4d01 // MSR_KVM_SYSTEM_TIME_NEW
    } else if features & 1 != 0 {
        0x12 // 옛 MSR_KVM_SYSTEM_TIME
    } else {
        return None;
    };
    // pvclock 구조체(32바이트)를 둘 물리 페이지 하나. KVM이 여기에 배율(mul)과 자리 이동(shift)을 적어 줘요.
    let frame = crate::memory::alloc_zeroed_frame()?;
    let virt = crate::memory::phys_to_virt(frame);
    wrmsr(msr, frame | 1);
    let read = |off: u64| unsafe { ((virt + off) as *const u32).read_volatile() };
    let mut mul = 0u32;
    let mut shift = 0i8;
    for _ in 0..1000 {
        let version = read(0);
        if version == 0 || version & 1 != 0 {
            core::hint::spin_loop();
            continue;
        }
        mul = read(24);
        shift = unsafe { ((virt + 28) as *const i8).read_volatile() };
        if read(0) == version {
            break;
        }
    }
    wrmsr(msr, 0);
    if mul == 0 {
        return None;
    }
    // ns = (tsc << shift) * mul / 2^32  →  tsc 1개 = mul * 2^shift / 2^32 ns
    let hz = if shift >= 0 {
        (1_000_000_000u128 << 32) / ((mul as u128) << shift)
    } else {
        ((1_000_000_000u128 << 32) << (-shift) as u32) / mul as u128
    };
    Some(((hz / 1_000_000) as u64, 1))
}

/// (29단계) KVM 위에서: kvmclock으로 호스트의 벽시계(유닉스 시간, 나노초)를 읽어요.
/// RTC는 초 단위라 1초 가까이 틀릴 수 있지만, kvmclock은 호스트 시각을 나노초까지 알려 줘요.
/// 벽시계 = (kvmclock이 0이던 때의 호스트 시각: MSR_KVM_WALL_CLOCK) + (그 뒤 지난 시간: pvclock의 system_time + TSC 차이).
/// KVM이 아니면 None. (클라우드 작업 컴퓨터에 KVM이 없어서 아직 진짜 KVM에서는 못 시험했어요.)
pub fn kvm_wall_clock_ns() -> Option<u64> {
    let (_, _, ecx, _) = cpuid(1);
    if ecx & (1 << 31) == 0 {
        return None;
    }
    let (max, b, c, d) = cpuid(0x4000_0000);
    let mut sig = [0u8; 12];
    sig[..4].copy_from_slice(&b.to_le_bytes());
    sig[4..8].copy_from_slice(&c.to_le_bytes());
    sig[8..].copy_from_slice(&d.to_le_bytes());
    if &sig[..9] != b"KVMKVMKVM" || max < 0x4000_0001 {
        return None;
    }
    let (features, ..) = cpuid(0x4000_0001);
    let (wall_msr, time_msr) = if features & (1 << 3) != 0 {
        (0x4b56_4d00, 0x4b56_4d01) // MSR_KVM_WALL_CLOCK_NEW, MSR_KVM_SYSTEM_TIME_NEW
    } else if features & 1 != 0 {
        (0x11, 0x12) // 옛 MSR_KVM_WALL_CLOCK, MSR_KVM_SYSTEM_TIME
    } else {
        return None;
    };
    // 한 페이지에: 0번지 벽시계(version, sec, nsec), 64번지 pvclock(이 CPU의 시간 정보).
    let frame = crate::memory::alloc_zeroed_frame()?;
    let virt = crate::memory::phys_to_virt(frame);
    let r32 = |off: u64| unsafe { ((virt + off) as *const u32).read_volatile() };
    let r64 = |off: u64| unsafe { ((virt + off) as *const u64).read_volatile() };
    wrmsr(time_msr, (frame + 64) | 1);
    wrmsr(wall_msr, frame);
    let mut result = None;
    for _ in 0..1000 {
        let wv = r32(0);
        let tv = r32(64);
        if wv & 1 != 0 || tv == 0 || tv & 1 != 0 {
            core::hint::spin_loop();
            continue;
        }
        let (sec, nsec) = (r32(4) as u64, r32(8) as u64);
        let tsc_stamp = r64(64 + 8);
        let system_time = r64(64 + 16);
        let mul = r32(64 + 24) as u128;
        let shift = unsafe { ((virt + 64 + 28) as *const i8).read_volatile() };
        let mut delta = rdtsc().saturating_sub(tsc_stamp) as u128;
        delta = if shift >= 0 { delta << shift } else { delta >> (-shift) as u32 };
        let since = system_time + ((delta * mul) >> 32) as u64;
        if r32(0) == wv && r32(64) == tv {
            if mul != 0 && sec != 0 && nsec < 1_000_000_000 {
                result = Some(sec * 1_000_000_000 + nsec + since);
            }
            break;
        }
    }
    wrmsr(time_msr, 0);
    // 벽시계 MSR은 적는 그 순간에 한 번만 페이지에 써 줘요(0을 적으면 물리 주소 0에 써 버려요). 그래서 페이지만 돌려줘요.
    crate::memory::free_frame(frame);
    result
}

fn cmos_read(reg: u8) -> u8 {
    unsafe {
        outb(0x70, 0x80 | reg); // 0x80: 읽는 동안 NMI를 막아요
        inb(0x71)
    }
}

fn cmos_write(reg: u8, value: u8) {
    unsafe {
        outb(0x70, 0x80 | reg);
        outb(0x71, value);
    }
}

/// CMOS RTC의 주기 신호(1024 Hz)를 레지스터 C로 세어 50번(약 49 ms) 동안 TSC가 얼마나 가는지 재요.
/// 인터럽트는 쓰지 않아요(I/O APIC에서 8번은 막혀 있어요). 신호가 안 오면 None.
fn tsc_from_rtc_periodic() -> Option<u64> {
    let a = cmos_read(0x0a);
    let b = cmos_read(0x0b);
    if a == 0xff && b == 0xff {
        return None; // CMOS가 없어요
    }
    cmos_write(0x0a, (a & 0xf0) | 0x06); // 1024 Hz
    cmos_write(0x0b, b | 0x40); // 주기 신호 켜기(PIE)
    let _ = cmos_read(0x0c);
    let wait_flag = || {
        for _ in 0..2_000_000 {
            if cmos_read(0x0c) & 0x40 != 0 {
                return true;
            }
        }
        false
    };
    let mut result = None;
    if wait_flag() {
        let start = rdtsc();
        let mut ok = true;
        for _ in 0..50 {
            if !wait_flag() {
                ok = false;
                break;
            }
        }
        let cycles = rdtsc() - start;
        if ok {
            // 50번 = 50/1024초 = 48828.125 µs
            result = Some(cycles * 1024 / 50_000_000);
        }
    }
    cmos_write(0x0b, b);
    cmos_write(0x0a, a);
    let _ = cmos_read(0x0c);
    result.filter(|&r| r > 0)
}

/// CPUID 0x15(TSC와 수정 발진기의 비)나 0x16(기본 MHz)
fn tsc_from_cpuid() -> Option<u64> {
    let (max, ..) = cpuid(0);
    if max >= 0x15 {
        let (den, num, crystal, _) = cpuid(0x15);
        if den != 0 && num != 0 && crystal != 0 {
            return Some(crystal as u64 * num as u64 / den as u64 / 1_000_000);
        }
    }
    if max >= 0x16 {
        let (mhz, ..) = cpuid(0x16);
        if mhz != 0 {
            return Some(mhz as u64 & 0xffff);
        }
    }
    None
}

/// 마지막 방법: RTC 초가 바뀌는 순간 두 번 사이(1초)를 재요. 최대 2초 걸려요.
fn tsc_from_rtc_seconds() -> Option<u64> {
    let next_second = || {
        let s = cmos_read(0x00);
        for _ in 0..50_000_000u64 {
            if cmos_read(0x00) != s {
                return true;
            }
        }
        false
    };
    if !next_second() {
        return None;
    }
    let start = rdtsc();
    if !next_second() {
        return None;
    }
    Some((rdtsc() - start) / 1_000_000)
}

pub fn measure_tsc() -> Option<(u64, usize)> {
    if let Some(r) = tsc_from_kvm() {
        return Some(r);
    }
    if let Some(r) = tsc_from_rtc_periodic() {
        return Some((r, 3));
    }
    if let Some(r) = tsc_from_cpuid() {
        return Some((r, 4));
    }
    tsc_from_rtc_seconds().map(|r| (r, 5))
}

// ---------------------------------------------------------------------------
// 3. I/O APIC
// ---------------------------------------------------------------------------

fn read(reg: u32) -> u32 {
    let base = BASE.load(Ordering::Relaxed);
    unsafe {
        (base as *mut u32).write_volatile(reg);
        ((base + 0x10) as *const u32).read_volatile()
    }
}

fn write(reg: u32, value: u32) {
    let base = BASE.load(Ordering::Relaxed);
    unsafe {
        (base as *mut u32).write_volatile(reg);
        ((base + 0x10) as *mut u32).write_volatile(value);
    }
}

/// ISA IRQ 번호(0~15)를 I/O APIC 입력 번호와 극성·트리거로 바꿔요(ACPI MADT의 바꿔 끼우기 칸).
static OVERRIDES: crate::lock::SpinLock<[(u32, u16); 16]> = crate::lock::SpinLock::new([(u32::MAX, 0); 16]);

/// IRQ 선 하나를 켜요: 0번 CPU의 vector번으로 보내요.
pub fn enable(irq: u8, vector: u8) {
    let (gsi, flags) = {
        let o = OVERRIDES.lock();
        if (irq as usize) < 16 && o[irq as usize].0 != u32::MAX { o[irq as usize] } else { (irq as u32, 0) }
    };
    let pin = gsi.wrapping_sub(GSI_BASE.load(Ordering::Relaxed));
    if pin >= PINS.load(Ordering::Relaxed) {
        crate::serial_println!("[ioapic] IRQ {} (GSI {}) is outside the I/O APIC", irq, gsi);
        return;
    }
    let mut low = vector as u32; // 고정 전달, 물리 목적지
    if flags & 0b11 == 0b11 {
        low |= 1 << 13; // 낮을 때 켜짐
    }
    if (flags >> 2) & 0b11 == 0b11 {
        low |= 1 << 15; // 레벨 트리거
    }
    write(0x10 + 2 * pin + 1, crate::apic::id() << 24);
    write(0x10 + 2 * pin, low);
}

pub fn pins() -> u32 {
    PINS.load(Ordering::Relaxed)
}

pub fn physical() -> u64 {
    PHYSICAL.load(Ordering::Relaxed)
}

/// PIT이 없는 기계에서 pic::init 대신: 로컬 APIC과 I/O APIC을 켜고, 0번 CPU의 100 Hz 시계를 로컬 APIC 타이머로 돌려요.
pub fn start(rsdp: Option<u64>) -> Result<(), &'static str> {
    // 옛 PIC이 있더라도 모두 막아요.
    unsafe {
        outb(0x21, 0xff);
        outb(0xa1, 0xff);
    }
    crate::apic::init_bsp()?;
    let (tsc_per_us, source) = measure_tsc().ok_or("could not measure the TSC")?;
    SOURCE.store(source, Ordering::Relaxed);
    crate::net::set_tsc_per_us(tsc_per_us);
    crate::apic::calibrate_with_tsc(tsc_per_us);

    let info = rsdp.and_then(|r| crate::apic::madt_ioapic(r).ok()).or_else(|| crate::apic::mp_table_ioapic().ok());
    let (physical, gsi_base, overrides) = info.unwrap_or((0xfec0_0000, 0, alloc::vec::Vec::new()));
    {
        let mut o = OVERRIDES.lock();
        for (irq, gsi, flags) in overrides {
            if (irq as usize) < 16 {
                o[irq as usize] = (gsi, flags);
            }
        }
    }
    let virt = crate::memory::map_mmio(physical, 0x20)?;
    BASE.store(virt, Ordering::Relaxed);
    PHYSICAL.store(physical, Ordering::Relaxed);
    GSI_BASE.store(gsi_base, Ordering::Relaxed);
    let pins = ((read(1) >> 16) & 0xff) + 1;
    if pins == 0x100 {
        return Err("no I/O APIC at that address");
    }
    PINS.store(pins, Ordering::Relaxed);
    for pin in 0..pins {
        write(0x10 + 2 * pin, 1 << 16); // 모두 막아 두고 필요한 것만 켜요
    }
    ACTIVE.store(true, Ordering::Relaxed);
    crate::apic::start_bsp_timer(crate::pic::TIMER_VECTOR);
    crate::serial_println!("[ioapic] no PIT: TSC {} MHz from {}, local APIC timer {} counts per 10 ms, I/O APIC at {:#x} with {} pins",
        tsc_per_us, tsc_source(), crate::apic::count_per_tick(), physical, pins);
    Ok(())
}
