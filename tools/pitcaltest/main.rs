//! (44단계 점검) kernel/src/pitcal.rs를 호스트에서 가짜 PIT으로 시험해요. tools/run_tests.py가 컴파일하고 불러요.
//! 가짜 시계는 읽을 때마다 조금씩 가고, 정해 둔 순간에 "호스트가 이 CPU를 잠깐 멈춘 것"처럼 훌쩍 뛰어요.
#[path = "../../kernel/src/pitcal.rs"]
mod pitcal;

use pitcal::{measure, window, Sample, TickDebt, MAX_CATCH_UP, PIT_HZ};

const TSC_MHZ: u64 = 2100;
const APIC_MHZ: f64 = 62.5;

struct Fake {
    ns: u64,
    divisor: u64,
    /// (이 시각이 지나면, 붙잡기 앞/붙잡은 뒤 TSC 전/읽기 사이 중 어디서, 몇 ns 멈출지)
    stops: Vec<(u64, u8, u64)>,
}

impl Fake {
    fn stop(&mut self, place: u8) {
        if let Some(i) = self.stops.iter().position(|s| s.0 <= self.ns && s.1 == place) {
            self.ns += self.stops.remove(i).2;
        }
    }
    fn sample(&mut self) -> Sample {
        self.ns += 700;
        self.stop(2);
        let before = self.ns * TSC_MHZ / 1000;
        self.stop(0);
        // QEMU와 KVM의 모드 3 계산과 같아요: count - (2 * 지난 똑딱임) % count
        let ticks = (self.ns as u128 * PIT_HZ as u128 / 1_000_000_000) as u64;
        let pit = (self.divisor - (2 * ticks) % self.divisor) as u32;
        self.stop(1);
        self.ns += 300;
        let apic = u32::MAX - (self.ns as f64 * APIC_MHZ / 1000.0) as u32;
        Sample { before, after: self.ns * TSC_MHZ / 1000, apic, pit }
    }
}

fn main() {
    let (mut ok, mut failed) = (0, 0);
    let mut check = |name: &str, good: bool, detail: String| {
        if good {
            ok += 1;
        } else {
            failed += 1;
            println!("FAIL {} {}", name, detail);
        }
    };
    let mut seed = 44u64;
    let mut rnd = |n: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    // 홀수·짝수 divisor, 출발점 여러 곳, 멈춤 0~3번(0.05~23 ms)
    for i in 0..4000u64 {
        let divisor = if i % 2 == 0 { 11931 } else { 11932 };
        let ns = rnd(50_000_000);
        let stops = (0..i % 4).map(|_| (ns + rnd(20_000_000), rnd(3) as u8, 50_000 + rnd(23_000_000))).collect::<Vec<_>>();
        let text = format!("divisor {} start {} stops {:?}", divisor, ns, stops);
        let mut f = Fake { ns, divisor, stops };
        let w = measure(divisor as u32, |d| window(d, &mut || f.sample()));
        let (tsc, apic) = w.map(|w| (w.per_us(w.tsc, 1000), w.per_us(w.apic, 10_000))).unwrap_or((0, 0));
        check("rate", tsc.abs_diff(TSC_MHZ * 1000) <= TSC_MHZ * 5 && apic.abs_diff(625_000) <= 3_125,
            format!("{} -> tsc {} kHz, apic {} per tick", text, tsc, apic));
        check("time", f.ns - ns < 160_000_000, format!("{} took {} ns", text, f.ns - ns));
    }
    // 늘 바쁜 호스트: 읽기 40번마다 6 ms씩 멈춰도 끝나고, 가장 그럴듯한 값을 줘요.
    let stops = (0..400).map(|i| (i * 6_040_000, 2, 6_000_000)).collect();
    let mut f = Fake { ns: 0, divisor: 11931, stops };
    check("always busy", measure(11931, |d| window(d, &mut || f.sample())).is_some(), String::new());
    // 멈춘 PIT, 없는 PIT(0xffff): 끝없이 돌지 않고 None
    for pit in [0u32, 5000, 0xffff] {
        let mut t = 0u64;
        let r = window(11931, &mut || {
            t += 2000;
            Sample { before: t, after: t + 500, apic: 0, pit }
        });
        check("stuck PIT", r.is_none() && t < 1_000_000_000, format!("{} {:?}", pit, r));
    }
    // 틱 메우기: 10 ms마다 오는 틱이 막혀서(0~3초) 하나로 합쳐지거나, 밀렸다가 한꺼번에 와도 시계가 맞아요.
    for i in 0..400u64 {
        let burst = i % 2 == 1; // 하이퍼바이저가 밀린 틱을 다 돌려주는 경우
        let wrong = if i % 4 < 2 { 0 } else { 63_000 }; // 잰 빠르기의 오차 ±0.3%까지
        let period = 21_000_000u64 + rnd(2 * wrong + 1) - wrong;
        let (mut debt, mut last, mut count, mut due, mut worst) = (TickDebt::NEW, 0u64, 0u64, 1u64, 0i64);
        let mut now = 0u64; // us
        while now < 60_000_000 {
            now = now.max(due * 10_000) + rnd(300);
            if rnd(40) == 0 {
                let most = if rnd(4) == 0 { 3_000_000 } else { 30_000 };
                let end = now + rnd(most); // 0번 CPU의 인터럽트가 막힌 동안
                // 절반은 다른 CPU가 살아서 10 ms마다 대신 봐요. 그동안에도 시계가 맞아야 해요.
                while i % 8 >= 4 && now + 10_000 < end {
                    now += 10_000;
                    let n = debt.lend((now - last) * 2100, period);
                    if n > 0 {
                        (count, last) = (count + n, now);
                    }
                    worst = worst.max((count as i64 - (now / 10_000) as i64).abs() - 1);
                }
                now = end;
            }
            count += debt.count((now - last) * 2100, period);
            last = now;
            due = if burst { due + 1 } else { now / 10_000 + 1 };
            worst = worst.max((count as i64 - (now / 10_000) as i64).abs());
        }
        // 막힌 동안과 틱이 몰려오는 동안은 TSC로만 세니, 빠르기를 잘못 쟀으면 60초의 0.6%까지는 틀릴 수 있어요.
        check("ticks", worst <= if wrong == 0 { 2 } else { 36 }, format!("burst {} period {}: off by {} ticks", burst, period, worst));
    }
    // TSC를 모르거나, 안 가거나, VM을 오래 멈춰 뒀으면 틱은 하나씩. 느린 TSC여도 시계가 서지 않아요.
    let mut d = TickDebt::NEW;
    let one = [d.count(5, 0), d.count(0, 100), d.count(0, 100), d.count(0, 100), d.count(100 * (MAX_CATCH_UP + 1), 100)];
    check("ticks without a usable TSC", one == [1; 5], format!("{:?}", one));
    check("slow TSC", (0..100).all(|_| d.count(10, 100) >= 1), String::new());
    println!("{} passed, {} failed", ok, failed);
    std::process::exit((failed > 0) as i32);
}
