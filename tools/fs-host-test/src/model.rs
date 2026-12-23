use std::collections::BTreeMap;
use std::rc::Rc;
pub const B: u64 = 4096;
type Blk = Rc<[u8; 4096]>;

pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0.wrapping_mul(0x2545F4914F6CDD1D) >> 11 }
    pub fn below(&mut self, n: u64) -> u64 { if n == 0 { 0 } else { self.next() % n } }
    pub fn chance(&mut self, n: u64) -> bool { self.below(n) == 0 }
    pub fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T { &v[self.below(v.len() as u64) as usize] }
}

/// 파일 내용의 단순한 모형: 없는 블록은 0
#[derive(Clone, Default)]
pub struct Content { pub size: u64, pub blocks: BTreeMap<u32, Blk> }
impl Content {
    pub fn write(&mut self, off: u64, bytes: &[u8]) {
        let mut done = 0;
        while done < bytes.len() {
            let pos = off + done as u64;
            let (b, at) = ((pos / B) as u32, (pos % B) as usize);
            let n = (4096 - at).min(bytes.len() - done);
            let e = self.blocks.entry(b).or_insert_with(|| Rc::new([0; 4096]));
            Rc::make_mut(e)[at..at + n].copy_from_slice(&bytes[done..done + n]);
            done += n;
        }
        self.size = self.size.max(off + bytes.len() as u64);
    }
    pub fn set_size(&mut self, len: u64) {
        if len < self.size {
            self.blocks.split_off(&(len.div_ceil(B) as u32));
            if len % B != 0 {
                if let Some(e) = self.blocks.get_mut(&((len / B) as u32)) { Rc::make_mut(e)[(len % B) as usize..].fill(0); }
            }
        }
        self.size = len;
    }
    pub fn block(&self, b: u32) -> [u8; 4096] { self.blocks.get(&b).map_or([0; 4096], |x| **x) }
}
