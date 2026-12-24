//! 프레임 흉내: 번호가 곧 주소. 몫(share)을 세서 새거나 두 번 놓으면 잡아요.
use std::cell::RefCell;
use std::collections::HashMap;
pub const PAGE_SIZE: u64 = 4096;
thread_local! { static FRAMES: RefCell<HashMap<u64, u32>> = RefCell::new(HashMap::new()); }
pub fn frame_stats() -> (usize, u64) { (0, 1 << 30) }
pub fn phys_to_virt(p: u64) -> u64 { p }
pub fn alloc_zeroed_frame() -> Option<u64> {
    let p = Box::into_raw(Box::new([0u8; 4096])) as u64;
    FRAMES.with(|f| f.borrow_mut().insert(p, 1));
    Some(p)
}
pub fn share_frame(p: u64) { FRAMES.with(|f| *f.borrow_mut().get_mut(&p).expect("share of dead frame") += 1) }
pub fn release_frame(p: u64) -> bool {
    FRAMES.with(|f| {
        let mut f = f.borrow_mut();
        let n = f.get_mut(&p).expect("release of dead frame");
        *n -= 1;
        if *n == 0 { f.remove(&p); drop(unsafe { Box::from_raw(p as *mut [u8; 4096]) }); return true; }
        false
    })
}
pub fn free_frame(p: u64) { release_frame(p); }
pub fn share_frames(ps: &[u64]) { for &p in ps { share_frame(p) } }
pub fn frame_shared(p: u64) -> bool { FRAMES.with(|f| f.borrow().get(&p).is_some_and(|n| *n > 1)) }
pub fn free_frames() -> usize { 1 << 18 }
pub fn live_frames() -> usize { FRAMES.with(|f| f.borrow().len()) }
