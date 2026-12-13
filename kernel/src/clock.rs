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

static BOOT_EPOCH: AtomicU64 = AtomicU64::new(0);

fn cmos(reg: u8) -> u8 {
    unsafe {
        outb(0x70, reg | 0x80); // 0x80: NMI 끄기 비트(관례)
        inb(0x71)
    }
}

fn read_raw() -> [u8; 7] {
    // 0x0A 칸의 비트 7 = 시계가 지금 값을 바꾸는 중. 끝날 때까지 기다려요.
    while cmos(0x0a) & 0x80 != 0 {}
    [cmos(0x00), cmos(0x02), cmos(0x04), cmos(0x07), cmos(0x08), cmos(0x09), cmos(0x32)]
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

/// 부팅 때 한 번 RTC를 읽어요. 읽은 시각(유닉스 시간)을 돌려줘요.
pub fn init() -> u64 {
    // 두 번 같은 값이 나올 때까지 읽어요(읽는 도중에 초가 넘어갈 수 있어서요).
    let mut a = read_raw();
    loop {
        let b = read_raw();
        if a == b {
            break;
        }
        a = b;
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
    let epoch = days_from_civil(year, month, day) * 86400 + hour * 3600 + min * 60 + sec;
    let epoch = epoch.max(0) as u64;
    // 부팅 뒤 이미 지난 틱만큼 빼서 "틱 0일 때의 시각"으로 적어 둬요.
    let ticks = crate::interrupts::TICKS.load(Ordering::Relaxed);
    BOOT_EPOCH.store(epoch.saturating_sub(ticks / crate::pic::TIMER_HZ as u64), Ordering::Relaxed);
    epoch
}

/// 부팅 뒤 지난 시간(나노초). 타이머 틱이 10 ms라서 10 ms 단위로 늘어요.
pub fn uptime_ns() -> u64 {
    let ticks = crate::interrupts::TICKS.load(Ordering::Relaxed);
    ticks * (1_000_000_000 / crate::pic::TIMER_HZ as u64)
}

/// 지금 시각(유닉스 시간, 나노초)
pub fn now_ns() -> u64 {
    BOOT_EPOCH.load(Ordering::Relaxed) * 1_000_000_000 + uptime_ns()
}
