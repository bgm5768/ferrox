//! 락 두 가지.
//!
//! 커널에는 표준 라이브러리의 Mutex가 없어서 직접 만들어요.
//!
//! - `SpinLock`: 락이 풀릴 때까지 CPU가 계속 확인하며 기다리는(spin) 가장 단순한 락.
//! - `IrqLock` (3단계 새로 추가): 락을 잡는 동안 인터럽트를 꺼 두는 락.
//!
//! CPU가 하나뿐인 지금 커널에서는 공유 데이터를 모두 `IrqLock`으로 보호해요.
//! 인터럽트를 끄면 두 가지가 한 번에 해결되거든요.
//!   1. 데드락 방지: 락을 잡은 코드에 인터럽트 처리 함수가 끼어들어 같은 락을
//!      기다리는 일이 없어요. (2단계에서 `without_interrupts`로 감싸던 일)
//!   2. 선점 방지: 3단계부터는 타이머 인터럽트가 오면 다른 태스크로 바뀌어요.
//!      인터럽트가 꺼져 있으면 락을 잡은 태스크가 중간에 쫓겨나지 않으니,
//!      다른 태스크가 "반쯤 고친" 데이터를 보는 일이 없어요.

use core::arch::asm;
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

// ---------------------------------------------------------------------------
// IrqLock: 인터럽트를 끄고 잡는 락
// ---------------------------------------------------------------------------

pub struct IrqLock<T> {
    inner: SpinLock<T>,
}

impl<T> IrqLock<T> {
    pub const fn new(value: T) -> Self {
        IrqLock { inner: SpinLock::new(value) }
    }

    /// 순서가 중요해요: 인터럽트를 먼저 끄고 락을 잡아요.
    /// 반대로 하면 "락은 잡았는데 인터럽트는 아직 켜진" 짧은 틈에 타이머가 끼어들 수 있어요.
    pub fn lock(&self) -> IrqLockGuard<'_, T> {
        let was_enabled = interrupts_enabled();
        unsafe { asm!("cli", options(nomem, nostack)) };
        IrqLockGuard { guard: Some(self.inner.lock()), was_enabled }
    }

    /// 패닉 처리 전용. SpinLock::force_unlock과 같아요.
    pub unsafe fn force_unlock(&self) {
        unsafe { self.inner.force_unlock() }
    }
}

pub struct IrqLockGuard<'a, T> {
    guard: Option<SpinLockGuard<'a, T>>,
    /// 락을 잡기 전에 인터럽트가 켜져 있었는지. 풀 때 원래대로 돌려놔요.
    was_enabled: bool,
}

impl<T> Deref for IrqLockGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.guard.as_ref().unwrap()
    }
}

impl<T> DerefMut for IrqLockGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.guard.as_mut().unwrap()
    }
}

impl<T> Drop for IrqLockGuard<'_, T> {
    fn drop(&mut self) {
        // 잡을 때와 반대 순서: 락을 먼저 풀고, 그다음 인터럽트를 원래대로 돌려놔요.
        drop(self.guard.take());
        if self.was_enabled {
            unsafe { asm!("sti", options(nomem, nostack)) };
        }
    }
}

/// 지금 인터럽트가 켜져 있는지: RFLAGS 레지스터의 9번 비트(IF)를 봐요.
pub fn interrupts_enabled() -> bool {
    let flags: u64;
    unsafe { asm!("pushfq", "pop {}", out(reg) flags, options(nomem, preserves_flags)) };
    flags & (1 << 9) != 0
}
