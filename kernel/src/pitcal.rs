//! (44단계 점검) PIT 채널 0의 카운터로 TSC와 로컬 APIC 타이머의 빠르기를 재는 계산.
//!
//! 장치를 만지는 곳은 apic::calibrate이고, 여기에는 계산만 있어요. 그래서 호스트에서 가짜 PIT으로도 시험할 수
//! 있어요(tools/pitcaltest/main.rs가 이 파일을 그대로 가져가요).
//!
//! 채널 0은 모드 3(사각파)이라 카운터가 PIT 똑딱임마다 2씩 줄고, 반 주기(약 5 ms)마다 divisor로 다시 차요.
//! 그래서 카운터만 보면 "다시 찬" 것을 한 번까지만 알 수 있어요. 호스트가 바빠서 이 가상 CPU가 읽기와 읽기 사이에
//! 5 ms 넘게 멈춰 있으면 한 바퀴를 놓치고, 시간을 실제보다 짧게 세서 TSC가 1.5배 빠른 것처럼 나와요.
//! TSC는 멈춰 있는 동안에도 흐르니 읽기 사이의 TSC 간격으로 이런 일을 알아채고 다시 재요.

/// PIT 카운터를 붙잡은 순간의 값들
#[derive(Clone, Copy)]
pub struct Sample {
    /// 붙잡기 바로 앞과 뒤의 TSC. 둘 사이가 벌어졌으면 언제 붙잡았는지 정확히 몰라요.
    pub before: u64,
    pub after: u64,
    /// 로컬 APIC 타이머(줄어드는 카운터)
    pub apic: u32,
    pub pit: u32,
}

impl Sample {
    fn width(&self) -> u64 {
        self.after.saturating_sub(self.before)
    }
    fn middle(&self) -> u64 {
        self.before + self.width() / 2
    }
}

/// 한 번 잰 결과
#[derive(Clone, Copy, Debug)]
pub struct Window {
    /// 지난 시간. 카운터 값 1 = PIT 똑딱임 반
    pub halves: u64,
    pub tsc: u64,
    pub apic: u64,
    /// 놓친 바퀴가 없다고 믿을 수 있는지
    pub clean: bool,
}

pub const PIT_HZ: u64 = 1_193_182;
/// 한 번 재는 시간. PIT 틱(10 ms)보다 짧아서, 그동안 인터럽트를 막아도 틱을 두 개 겹쳐 잃지 않아요.
pub const WINDOW_US: u64 = 8_000;
/// 놓친 바퀴가 있으면 이만큼까지 다시 재요.
pub const TRIES: usize = 6;
/// 카운터가 이만큼(TSC) 동안, 그리고 이만큼 읽도록 그대로면 PIT이 멈춘 거예요.
const STUCK_CYCLES: u64 = 200_000_000;
const STUCK_READS: u32 = 1_000;

/// 한 번 재요. PIT이 세고 있지 않거나 값이 이상하면 None이에요(끝없이 돌지 않아요).
pub fn window(divisor: u32, sample: &mut impl FnMut() -> Sample) -> Option<Window> {
    let want = WINDOW_US * PIT_HZ * 2 / 1_000_000;
    let mut start = sample();
    let mut last = start;
    let mut narrow = start.width();
    let mut halves = 0u64;
    let mut max_gap = 0u64;
    let mut reads = 0u32;
    let (mut moved_at, mut same) = (start.after, 0u32);
    loop {
        let now = sample();
        reads = reads.saturating_add(1);
        if now.pit > divisor || last.pit > divisor {
            return None;
        }
        if now.pit != last.pit {
            (moved_at, same) = (now.after, 0);
        } else {
            same = same.saturating_add(1);
            if same >= STUCK_READS && now.after.saturating_sub(moved_at) > STUCK_CYCLES {
                return None;
            }
        }
        // 줄었으면 그만큼, 다시 찼으면(값이 커짐) 0까지 남은 만큼 + 새로 찬 값에서 줄어든 만큼
        halves += if now.pit <= last.pit { last.pit - now.pit } else { last.pit + divisor - now.pit } as u64;
        max_gap = max_gap.max(now.after.saturating_sub(last.before));
        narrow = narrow.min(now.width());
        last = now;
        // 처음 몇 번 가운데 가장 깔끔하게 붙잡은 것을 출발점으로 삼아요(맨 처음은 캐시가 비어서 느려요).
        if reads <= 8 && now.width() <= start.width() {
            start = now;
            halves = 0;
            max_gap = 0;
            continue;
        }
        if halves < want {
            continue;
        }
        let tsc = now.middle().saturating_sub(start.middle());
        // 끝점도 깔끔해야 해요(0.1%나 가장 좁은 것의 두 배까지). 아니면 조금 더 읽어 봐요.
        let sharp = |s: &Sample| s.width() <= (tsc / 1000).max(narrow * 2);
        if !sharp(&now) && halves < want + want / 4 {
            continue;
        }
        // 한 바퀴를 놓쳤다면 그 간격은 반 주기보다 길어요. 여유를 둬서 반 주기의 1/4을 넘으면 믿지 않아요.
        // (간격 / tsc가 (divisor / 4) / halves보다 작아야 해요. 놓치면 halves가 작아지는 것까지 셈한 여유예요.)
        let clean = sharp(&now) && sharp(&start) && max_gap as u128 * halves as u128 * 4 < tsc as u128 * divisor as u128;
        return Some(Window { halves, tsc, apic: start.apic.wrapping_sub(now.apic) as u64, clean });
    }
}

/// 깨끗하게 잴 때까지 몇 번 재요. 끝내 못 재면 TSC가 가장 느리게 나온 것을 골라요
/// (바퀴를 놓치면 언제나 실제보다 빠르게 나오니까, 가장 느린 것이 진짜에 가까워요).
pub fn measure(divisor: u32, mut one: impl FnMut(u32) -> Option<Window>) -> Option<Window> {
    let mut best: Option<Window> = None;
    for _ in 0..TRIES {
        let Some(w) = one(divisor) else { break };
        if w.clean {
            return Some(w);
        }
        let slower = match &best {
            Some(b) => (w.tsc as u128 * b.halves as u128) < b.tsc as u128 * w.halves as u128,
            None => true,
        };
        if slower {
            best = Some(w);
        }
    }
    best
}

impl Window {
    /// 이 시간 동안 count만큼 셌다면 us 마이크로초에는 얼마인지
    pub fn per_us(&self, count: u64, us: u64) -> u64 {
        // 지난 시간(초) = halves / 2 / PIT_HZ
        (count as u128 * us as u128 * 2 * PIT_HZ as u128 / (self.halves.max(1) as u128 * 1_000_000)) as u64
    }
}

/// (44단계 점검) 10 ms 틱이 하나 왔을 때 시계를 몇 틱 보낼지. 보통은 1이에요.
///
/// 틱은 인터럽트라서, 0번 CPU가 10 ms 넘게 인터럽트를 못 받으면(커널이 막아 두었거나 호스트가 이 가상 CPU를 쉬게 했을 때)
/// 여러 개가 하나로 합쳐져요. 하나로만 세면 시계가 그만큼 늦어져요. TSC로 진짜 지난 시간을 봐서 빠진 만큼 더 세요.
/// 하이퍼바이저에 따라 밀린 틱을 나중에 몰아서 주기도 해서, 더 센 만큼은 뒤따라 바로 오는 틱에서 도로 빼요.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TickDebt {
    /// 지난 시간에서 센 틱을 뺀 나머지(TSC). 틱이 조금 늦거나 이른 것을 다음 틱으로 넘겨요.
    pub left: i64,
    /// 더 세어 둔 틱
    pub ahead: u64,
}

/// 이보다 오래 비었으면(VM을 멈춰 두었거나 TSC가 이상해요) 메우지 않아요: 1분
pub const MAX_CATCH_UP: u64 = 6_000;

impl TickDebt {
    pub const NEW: TickDebt = TickDebt { left: 0, ahead: 0 };

    /// gap = 지난 틱 뒤로 흐른 TSC, period = 한 틱의 TSC(모르면 0)
    pub fn count(&mut self, gap: u64, period: u64) -> u64 {
        if period == 0 || gap / period > MAX_CATCH_UP {
            *self = TickDebt::NEW;
            return 1;
        }
        let (p, total) = (period as i64, self.left + gap as i64);
        let n = ((total + p / 2).max(0) / p) as u64;
        // 더 세어 둔 것이 없으면 틱은 언제나 적어도 하나예요(TSC가 느려져도 시계가 서지 않아요).
        let n = if n == 0 && self.ahead == 0 { 1 } else { n };
        self.left = (total - n as i64 * p).clamp(-p, p);
        match n {
            0 => self.ahead -= 1,
            // 고르게 온 틱이면, PIT과 TSC의 빠르기를 잰 오차가 쌓이지 않게 나머지를 조금씩 잊어요.
            1 if gap > period / 4 * 3 => self.left -= self.left / 16,
            1 => {}
            _ => self.ahead = (self.ahead + n - 1).min(MAX_CATCH_UP),
        }
        n
    }

    /// 0번 CPU가 인터럽트를 못 받고 있는 동안 다른 CPU가 대신 보낼 틱 수. 두 틱 넘게 비었을 때만 0보다 커요.
    /// 이만큼은 0번 CPU의 틱이 뒤늦게 올 수 있으니 더 세어 둔 것으로 적어요.
    pub fn lend(&mut self, gap: u64, period: u64) -> u64 {
        if period == 0 || gap < 2 * period || gap / period > MAX_CATCH_UP {
            return 0;
        }
        let (p, total) = (period as i64, self.left + gap as i64);
        let n = (total / p) as u64;
        self.left = total - n as i64 * p;
        self.ahead = (self.ahead + n).min(MAX_CATCH_UP);
        n
    }
}
