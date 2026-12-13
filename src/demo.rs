//! 데모 태스크들. 셸의 `spawn` 명령으로 띄워요.
//! 각 태스크는 화면 위쪽에서 자기 칸(인자로 받은 칸 번호)에만 그려요.

use crate::scheduler;
use crate::vga::Color;
use crate::panel;
use crate::task::Entry;
use crate::interrupts::TICKS;
use core::sync::atomic::Ordering;

/// spawn 명령이 아는 데모 이름과 함수
pub const DEMOS: [(&str, Entry); 3] =
    [("counter", counter), ("spinner", spinner), ("bar", bar)];


/// 쉬지 않고 숫자를 세요. sleep도 양보도 안 하는 "욕심쟁이" 태스크예요.
/// 그래도 셸과 다른 태스크가 멈추지 않는다면, 타이머 선점이 제대로 된다는 뜻이에요.
pub fn counter(panel: usize) {
    let id = scheduler::current_id();
    let mut n: u64 = 0;
    loop {
        n += 1;
        if n % 200_000 == 0 {
            panel!(panel, Color::LightCyan, "#{} counter  {}", id, n);
        }
    }
}

/// 0.1초마다 한 칸씩 도는 막대. 그 사이에는 sleep으로 CPU를 양보해요.
pub fn spinner(panel: usize) {
    let id = scheduler::current_id();
    let frames = [b'|', b'/', b'-', b'\\'];
    let mut turn: u64 = 0;
    loop {
        let ch = frames[(turn % 4) as usize] as char;
        panel!(panel, Color::Yellow, "#{} spinner  {}  turns {}", id, ch, turn);
        turn += 1;
        scheduler::sleep(10); // 10틱 = 0.1초
    }
}

/// 0부터 100%까지 진행 막대를 채우고 끝나는 태스크.
/// 함수가 돌아오면 태스크가 끝나고, 스케줄러가 스택을 회수하고 칸을 지워요.
pub fn bar(panel: usize) {
    let id = scheduler::current_id();
    let started = TICKS.load(Ordering::Relaxed);
    for percent in (0..=100).step_by(5) {
        let filled = percent / 5; // 막대 20칸
        let mut bar = [b'.'; 20];
        bar[..filled].fill(b'#');
        let bar = core::str::from_utf8(&bar).unwrap_or("");
        panel!(panel, Color::LightGreen, "#{} bar [{}] {:3}%", id, bar, percent);
        scheduler::sleep(15);
    }
    let took = TICKS.load(Ordering::Relaxed) - started;
    panel!(panel, Color::White, "#{} bar done in {}.{:02}s, exiting", id, took / 100, took % 100);
    scheduler::sleep(100); // 1초 동안 "done"을 보여 준 뒤 끝나요
}
