//! (11단계) 커널의 난수 만들기.
//!
//! 진짜 하드웨어 난수기를 쓰지는 않아요. 부팅 때 CPU 클럭 카운터(rdtsc)와 실시간 시계로 씨앗을 정하고,
//! 부를 때마다 rdtsc를 더 섞어서 xorshift 계열 계산으로 다음 수를 만들어요.
//! 암호에 쓸 만큼 안전하지는 않아요(README의 "아직 없는 것"). getrandom 시스템 호출과
//! 프로그램 시작 때 주는 무작위 16바이트(AT_RANDOM)가 이걸 써요.

use core::sync::atomic::{AtomicU64, Ordering};

static STATE: AtomicU64 = AtomicU64::new(0x9e37_79b9_7f4a_7c15);

fn rdtsc() -> u64 {
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// 씨앗을 섞어 넣어요(부팅 때 한 번).
pub fn seed(extra: u64) {
    STATE.fetch_xor(extra ^ rdtsc().rotate_left(17), Ordering::Relaxed);
}

/// 다음 64비트 수 (splitmix64)
pub fn next() -> u64 {
    let x = STATE.fetch_add(0x9e37_79b9_7f4a_7c15 ^ (rdtsc() & 0xff), Ordering::Relaxed);
    let mut z = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// buf를 난수로 채워요.
pub fn fill(buf: &mut [u8]) {
    for chunk in buf.chunks_mut(8) {
        let v = next().to_le_bytes();
        chunk.copy_from_slice(&v[..chunk.len()]);
    }
}
