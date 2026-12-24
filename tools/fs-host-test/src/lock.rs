//! 락 흉내: 순위 검사만 해요(안쪽 락을 쥔 채 바깥쪽 락을 잡으면 멈춰요).
use std::cell::RefCell;
use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, MutexGuard};
pub struct LockClass { pub name: &'static str, pub rank: u8 }
impl LockClass { pub const fn new(name: &'static str, rank: u8) -> LockClass { LockClass { name, rank } } }
pub static OTHER: LockClass = LockClass::new("other", 0);
pub mod rank { pub const DISK: u8 = 28; pub const SHM_CURSOR: u8 = 60; pub const SHM: u8 = 61; }
thread_local! { static HELD: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) }; }
pub struct IrqLock<T> { class: &'static LockClass, m: Mutex<T> }
pub struct Guard<'a, T> { rank: u8, g: Option<MutexGuard<'a, T>> }
impl<T> IrqLock<T> {
    #[allow(dead_code)]
    pub const fn new(v: T) -> Self { IrqLock { class: &OTHER, m: Mutex::new(v) } }
    pub const fn named(class: &'static LockClass, v: T) -> Self { IrqLock { class, m: Mutex::new(v) } }
    pub fn lock(&self) -> Guard<'_, T> {
        let r = self.class.rank;
        HELD.with(|h| {
            let mut h = h.borrow_mut();
            assert!(h.iter().all(|&x| x < r), "lock order: {} while holding {:?}", self.class.name, h);
            h.push(r);
        });
        Guard { rank: r, g: Some(self.m.try_lock().unwrap_or_else(|_| panic!("deadlock on {}", self.class.name))) }
    }
}
pub fn held_shm() -> bool { HELD.with(|h| h.borrow().contains(&rank::SHM)) }
impl<T> Deref for Guard<'_, T> { type Target = T; fn deref(&self) -> &T { self.g.as_ref().unwrap() } }
impl<T> DerefMut for Guard<'_, T> { fn deref_mut(&mut self) -> &mut T { self.g.as_mut().unwrap() } }
impl<T> Drop for Guard<'_, T> {
    fn drop(&mut self) {
        self.g = None;
        HELD.with(|h| { let mut h = h.borrow_mut(); let i = h.iter().rposition(|&x| x == self.rank).unwrap(); h.remove(i); });
    }
}
