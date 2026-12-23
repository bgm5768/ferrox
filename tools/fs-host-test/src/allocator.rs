use std::cell::Cell;
thread_local! {
    pub static AVAIL: Cell<u64> = const { Cell::new(1 << 30) };
    /// 몇 번째 물음에 "메모리가 없어요"라고 답할까(0이면 안 해요)
    pub static FAIL_IN: Cell<u32> = const { Cell::new(0) };
}
pub fn available() -> u64 {
    let n = FAIL_IN.get();
    if n > 0 { FAIL_IN.set(n - 1); if n == 1 { return 0; } }
    AVAIL.get()
}
