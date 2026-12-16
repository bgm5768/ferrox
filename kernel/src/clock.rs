//! (11단계) 벽시계: 지금이 몇 년 몇 월 며칠 몇 시인지.
//!
//! PC에는 전원이 꺼져도 배터리로 도는 시계(CMOS 실시간 시계, RTC)가 있어요. 포트 0x70에 칸 번호를 쓰고
//! 0x71에서 값을 읽어요. 부팅 때 한 번 읽어서 "1970년 1월 1일 0시(UTC)부터 몇 초"(유닉스 시간)로 바꿔 두고,
//! 그다음부터는 타이머 틱(10 ms)을 더해서 지금 시각을 셈해요.
//! QEMU의 RTC는 기본으로 호스트 컴퓨터의 UTC 시각이에요.
//!
//! C 프로그램의 time(), gettimeofday(), clock_gettime()이 이걸 써요. 시간대는 없어요(언제나 UTC).

use crate::port::{inb, outb};
use core::sync::atomic::{AtomicU64, Ordering};

/// "부팅 순간(틱 0)"의 시각, 유닉스 시간 나노초. (29단계) 초에서 나노초로 바꿨어요. NTP가 맞춘 1초 아래 값을 잃지 않게요.
static BOOT_EPOCH_NS: AtomicU64 = AtomicU64::new(0);

fn cmos(reg: u8) -> u8 {
    unsafe {
        outb(0x70, reg | 0x80); // 0x80: NMI 끄기 비트(관례)
        inb(0x71)
    }
}

fn read_raw() -> Option<[u8; 7]> {
    // 0x0A 칸의 비트 7 = 시계가 지금 값을 바꾸는 중. 끝날 때까지 기다려요.
    // (23단계) RTC가 없는 기계(Firecracker)에서는 포트가 0xFF를 돌려줘서 이 비트가 늘 1이에요. 끝없이 기다리지 않아요
    // (바꾸는 중 표시는 2 ms 안에 꺼져요).
    let mut tries = 0u32;
    while cmos(0x0a) & 0x80 != 0 {
        tries += 1;
        if tries > 200_000 {
            return None;
        }
        core::hint::spin_loop();
    }
    Some([cmos(0x00), cmos(0x02), cmos(0x04), cmos(0x07), cmos(0x08), cmos(0x09), cmos(0x32)])
}

/// (23단계) 시각을 어디서 얻었나요?
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Rtc,
    /// 커널 명령줄의 `ferrox.time=<유닉스 시간>` (RTC가 없는 microVM에서 호스트가 알려 줘요)
    Cmdline,
    /// 아무 데서도 못 얻었어요. 1970년부터 시작해요.
    None,
}

/// 부팅 때 한 번: RTC를 읽고, 없거나 이상하면 명령줄의 ferrox.time=을 써요. (시각, 출처)를 돌려줘요.
pub fn init_any() -> (u64, Source) {
    let rtc = read_rtc();
    if let Some(epoch) = rtc {
        set_boot_epoch(epoch);
        return (epoch, Source::Rtc);
    }
    let given = crate::pvh::cmdline()
        .split_ascii_whitespace()
        .find_map(|w| w.strip_prefix("ferrox.time="))
        .and_then(|v| v.parse::<u64>().ok());
    match given {
        Some(epoch) => {
            set_boot_epoch(epoch);
            (epoch, Source::Cmdline)
        }
        None => {
            set_boot_epoch(0);
            (0, Source::None)
        }
    }
}

/// (29단계) 메모리가 준비된 뒤 한 번: KVM이면 kvmclock으로 호스트 시각을 나노초까지 읽어 시계를 다시 맞춰요
/// (RTC는 초 단위라 1초 가까이 틀릴 수 있어요). 2020년 뒤이고, 지금 시계가 2020년 뒤라면 그것과 5초 안으로
/// 맞을 때만 믿어요. 맞췄으면 바뀐 양(나노초)을 돌려줘요.
pub fn sync_from_kvmclock() -> Option<i64> {
    let ns = crate::ioapic::kvm_wall_clock_ns()?;
    const Y2020: u64 = 1_577_836_800_000_000_000;
    let current = now_ns();
    if ns < Y2020 || (current >= Y2020 && current.abs_diff(ns) > 5_000_000_000) {
        return None;
    }
    set_now(ns);
    Some(ns as i64 - current as i64)
}

fn set_boot_epoch(epoch: u64) {
    // 부팅 뒤 이미 지난 틱만큼 빼서 "틱 0일 때의 시각"으로 적어 둬요.
    let ticks = crate::interrupts::TICKS.load(Ordering::Relaxed);
    let up = ticks * (1_000_000_000 / crate::pic::TIMER_HZ as u64);
    BOOT_EPOCH_NS.store(epoch.saturating_mul(1_000_000_000).saturating_sub(up), Ordering::Relaxed);
}

/// 그레고리력 날짜를 1970-01-01부터 며칠째인지로 바꿔요.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// RTC를 읽어 유닉스 시간으로. RTC가 없거나 값이 말이 안 되면 None.
fn read_rtc() -> Option<u64> {
    // 두 번 같은 값이 나올 때까지 읽어요(읽는 도중에 초가 넘어갈 수 있어서요).
    let mut a = read_raw()?;
    let mut same = false;
    for _ in 0..10 {
        let b = read_raw()?;
        if a == b {
            same = true;
            break;
        }
        a = b;
    }
    if !same || a.iter().all(|&v| v == 0xff) {
        return None;
    }
    let status_b = cmos(0x0b);
    let bcd = status_b & 0x04 == 0; // 비트 2가 0이면 숫자가 BCD(0x59 = 59)로 들어 있어요.
    let conv = |v: u8| if bcd { (v & 0x0f) + (v >> 4) * 10 } else { v };
    let sec = conv(a[0]) as i64;
    let min = conv(a[1]) as i64;
    let pm = a[2] & 0x80 != 0;
    let mut hour = conv(a[2] & 0x7f) as i64;
    if status_b & 0x02 == 0 {
        // 12시간 표기
        hour %= 12;
        if pm {
            hour += 12;
        }
    }
    let day = conv(a[3]) as i64;
    let month = conv(a[4]) as i64;
    let mut year = conv(a[5]) as i64;
    let century = conv(a[6]) as i64;
    year += if (19..=21).contains(&century) { century * 100 } else { 2000 };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        return None;
    }
    let epoch = days_from_civil(year, month, day) * 86400 + hour * 3600 + min * 60 + sec;
    Some(epoch.max(0) as u64)
}

/// 부팅 뒤 지난 시간(나노초). 타이머 틱이 10 ms라서 10 ms 단위로 늘어요.
pub fn uptime_ns() -> u64 {
    // (19단계) 틱(10 ms)만 쓰면 ping이 0 ms나 10 ms만 보여요. 마지막 틱 뒤로 흐른 시간을 TSC로 더해요
    // (한 틱 길이를 넘지 않게). 거꾸로 가지 않게 지금까지 준 가장 큰 값보다 작으면 그 값을 줘요.
    let tick_ns = 1_000_000_000 / crate::pic::TIMER_HZ as u64;
    let (ticks, tsc) = loop {
        let s1 = TICK_SEQ.load(Ordering::Acquire);
        let ticks = crate::interrupts::TICKS.load(Ordering::Relaxed);
        let tsc = TICK_TSC.load(Ordering::Relaxed);
        if s1 & 1 == 0 && TICK_SEQ.load(Ordering::Acquire) == s1 {
            break (ticks, tsc);
        }
        core::hint::spin_loop();
    };
    let mut ns = ticks * tick_ns;
    if tsc != 0 {
        let extra = crate::net::tsc_to_us(rdtsc().saturating_sub(tsc)) * 1000;
        ns += extra.min(tick_ns - 1000);
    }
    let last = LAST_NS.fetch_max(ns, Ordering::Relaxed);
    ns.max(last)
}

static TICK_SEQ: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static TICK_TSC: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static LAST_NS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// (19단계) 타이머 틱마다: 틱 수를 늘리고 그때의 TSC를 함께 적어요.
pub fn tick() -> u64 {
    TICK_SEQ.fetch_add(1, Ordering::AcqRel);
    let ticks = crate::interrupts::TICKS.fetch_add(1, Ordering::Relaxed) + 1;
    TICK_TSC.store(rdtsc(), Ordering::Relaxed);
    TICK_SEQ.fetch_add(1, Ordering::AcqRel);
    ticks
}

/// 지금 시각(유닉스 시간, 나노초)
pub fn now_ns() -> u64 {
    BOOT_EPOCH_NS.load(Ordering::Relaxed) + uptime_ns()
}

static TSC_START: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static TICK_START: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

fn rdtsc() -> u64 {
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// (19단계) 부팅 때 한 번: TSC(CPU 시계 카운터)와 타이머 틱을 함께 적어 둬요. /proc/cpuinfo의 MHz를 재려고요.
pub fn mark_tsc() {
    TSC_START.store(rdtsc(), Ordering::Relaxed);
    TICK_START.store(crate::interrupts::TICKS.load(Ordering::Relaxed), Ordering::Relaxed);
}

/// (19단계) CPU 클럭(MHz) 어림값. 부팅 직후(1초 전)에는 0.
pub fn tsc_mhz() -> u64 {
    let ticks = crate::interrupts::TICKS.load(Ordering::Relaxed).saturating_sub(TICK_START.load(Ordering::Relaxed));
    if ticks < crate::pic::TIMER_HZ as u64 {
        return 0;
    }
    let cycles = rdtsc().saturating_sub(TSC_START.load(Ordering::Relaxed));
    cycles / (ticks * 1_000_000 / crate::pic::TIMER_HZ as u64)
}

/// (19단계) 시각 맞추기(date -s, settimeofday, clock_settime). ns는 유닉스 시간(나노초).
pub fn set_now(ns: u64) {
    let up = uptime_ns();
    BOOT_EPOCH_NS.store(ns.saturating_sub(up), Ordering::Relaxed);
}

/// (29단계) 지금 시각을 delta_ns만큼 옮겨요(adjtimex의 ADJ_SETOFFSET, ADJ_OFFSET). CLOCK_MONOTONIC은 그대로예요.
pub fn step(delta_ns: i64) {
    let _ = BOOT_EPOCH_NS.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |b| {
        Some(if delta_ns >= 0 { b.saturating_add(delta_ns as u64) } else { b.saturating_sub(delta_ns.unsigned_abs()) })
    });
}
