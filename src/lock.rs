//! 아주 단순한 스핀락.
//!
//! 커널에는 표준 라이브러리의 Mutex가 없어서 직접 만들어요.
//! 락이 풀릴 때까지 CPU가 계속 확인하며 기다리는(spin) 방식이에요.
//! 지금은 CPU 하나만 쓰지만, 2단계에서 인터럽트가 생기면 이게 꼭 필요해져요.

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
