//! 아주 단순한 스핀락.
//!
//! 커널에는 표준 라이브러리의 Mutex가 없어서 직접 만들어요.
//! 락이 풀릴 때까지 CPU가 계속 확인하며 기다리는(spin) 방식이에요.
//! CPU는 하나지만 인터럽트가 아무 때나 끼어들기 때문에 공유 데이터를 보호해야 해요.

use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};

pub struct SpinLock<T> {
    locked: AtomicBool,
    value: UnsafeCell<T>,
}

// 락이 동시 접근을 막아 주므로, 여러 곳에서 공유해도 안전하다고 컴파일러에게 알려요.
unsafe impl<T: Send> Sync for SpinLock<T> {}

impl<T> SpinLock<T> {
    pub const fn new(value: T) -> Self {
        SpinLock { locked: AtomicBool::new(false), value: UnsafeCell::new(value) }
    }

    pub fn lock(&self) -> SpinLockGuard<'_, T> {
        // false -> true 로 바꾸는 데 성공할 때까지 반복해요.
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        SpinLockGuard { lock: self }
    }

    /// 패닉 처리 전용: 누가 락을 잡은 채로 멈췄어도 억지로 풀어요.
    /// 예를 들어 글자를 찍던 도중 예외가 나서 패닉으로 오면, 화면 락이 잡혀 있어
    /// 패닉 메시지를 영원히 못 찍게 돼요. 커널이 곧 멈출 때만 써야 해요.
    pub unsafe fn force_unlock(&self) {
        self.locked.store(false, Ordering::Release);
    }
}

/// 이 값이 사라질 때(스코프를 벗어날 때) 자동으로 락을 풀어요.
pub struct SpinLockGuard<'a, T> {
    lock: &'a SpinLock<T>,
}

impl<T> Deref for SpinLockGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.lock.value.get() }
    }
}

impl<T> DerefMut for SpinLockGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.lock.value.get() }
    }
}

impl<T> Drop for SpinLockGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
    }
}
