//! counter: 끝없이 숫자를 세며 화면 위쪽 칸에 보여 줘요(panel 시스템 호출).
//! 시간 조각이 끝나면 커널이 강제로 CPU를 빼앗아 가요(선점). 사용자 프로그램은
//! 인터럽트를 끌 수 없으니 CPU를 독차지할 수 없어요. `counter &`로 띄우고 kill로 끝내 보세요.

#![no_std]
#![no_main]

use core::fmt::Write;
use ulib::StrBuf;

ulib::entry!(main);

fn main(_args: &str) -> i64 {
    let pid = ulib::getpid();
    let mut count: u64 = 0;
    let mut text = StrBuf::<40>::new();
    loop {
        // 일부러 바쁘게 돌아요(잠들지 않아요).
        for _ in 0..200_000 {
            count = core::hint::black_box(count + 1);
        }
        text.clear();
        let _ = write!(text, "#{} counter (user) {}", pid, count / 200_000);
        if ulib::panel(text.as_str()).is_err() {
            // 칸이 다 차 있으면 그냥 계속 세요.
        }
    }
}
