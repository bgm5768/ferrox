//! 메모리 디스크. left를 정하면 그만큼 블록을 쓴 뒤의 쓰기는 디스크에 닿지 않아요(전원이 나간 것처럼).
use crate::ata::{AtaError, SECTOR_SIZE};
use std::cell::RefCell;
use std::rc::Rc;
pub struct Data { pub bytes: Vec<u8>, pub left: Option<u64>, pub writes: u64, pub requests: u64,
    /// (54단계) 마지막 flush 때의 그림. keep_stable이면 남겨요(장치의 쓰기 캐시까지 잃은 것처럼 볼 때).
    pub stable: Vec<u8>, pub keep_stable: bool, pub flushes: u64,
    /// (54단계) 이 수만큼 쓴 뒤로는 쓰기가 오류를 내요.
    pub fail_after: Option<u64>,
    /// (54단계) 전원이 나가서 잃은 쓰기가 있어요.
    pub lost: bool,
    /// 언제나 못 쓰는 블록들
    pub bad: Vec<u32>,
    /// (55단계) 장치의 쓰기 캐시: 마지막 flush 뒤로 쓴 것들(섹터, 내용). Some이면 stable은 flush된 것만 든 그림이에요.
    pub cached: Option<Vec<(usize, Vec<u8>)>>,
    /// (요청 수, 제비뽑기, odds): 그만큼 요청한 순간에 전원이 나가요. 그때의 그림과 flush 수를 snap에 둬요.
    pub cut_in: Option<(u64, crate::model::Rng, u64)>,
    pub snap: Option<(Vec<u8>, u64)> }
pub struct Disk { pub sectors: u32, pub data: Rc<RefCell<Data>> }
impl Disk {
    pub fn ram(blocks: u32) -> Disk {
        Disk { sectors: blocks * 8, data: Rc::new(RefCell::new(Data { bytes: vec![0; blocks as usize * 4096], left: None, writes: 0, requests: 0, stable: vec![], keep_stable: false, flushes: 0, fail_after: None, lost: false, bad: vec![], cached: None, cut_in: None, snap: None })) }
    }
    pub fn from_bytes(bytes: Vec<u8>) -> Disk {
        Disk { sectors: (bytes.len() / 512) as u32, data: Rc::new(RefCell::new(Data { bytes, left: None, writes: 0, requests: 0, stable: vec![], keep_stable: false, flushes: 0, fail_after: None, lost: false, bad: vec![], cached: None, cut_in: None, snap: None })) }
    }
    pub fn read_sectors(&self, lba: u32, buf: &mut [u8]) -> Result<(), AtaError> {
        let at = lba as usize * SECTOR_SIZE;
        let d = self.data.borrow();
        buf.copy_from_slice(d.bytes.get(at..at + buf.len()).ok_or(AtaError::OutOfRange)?);
        Ok(())
    }
    pub fn write_sectors(&self, lba: u32, buf: &[u8]) -> Result<(), AtaError> {
        let mut d = self.data.borrow_mut();
        if d.fail_after.is_some_and(|n| d.writes >= n) { return Err(AtaError::Timeout); }
        let (from, to) = (lba / 8, (lba + (buf.len() / SECTOR_SIZE) as u32).div_ceil(8));
        if d.bad.iter().any(|b| (from..to).contains(b)) { return Err(AtaError::Timeout); }
        d.requests += 1;
        if let Some(c) = &mut d.cached { c.push((lba as usize, buf.to_vec())); }
        if let Some((n, mut r, odds)) = d.cut_in.take() {
            if n == 0 { let g = d.power_cut(&mut r, odds); d.snap = Some((g, d.flushes)); } else { d.cut_in = Some((n - 1, r, odds)); }
        }
        for (i, b) in buf.chunks(4096).enumerate() {
            let at = lba as usize * SECTOR_SIZE + i * 4096;
            if at + b.len() > d.bytes.len() { return Err(AtaError::OutOfRange); }
            d.writes += 1;
            match &mut d.left { Some(0) => { d.lost = true; continue }, Some(n) => *n -= 1, None => {} }
            d.bytes[at..at + b.len()].copy_from_slice(b);
        }
        Ok(())
    }
    pub fn write_pages(&self, lba: u32, pages: &[&[u8; 4096]]) -> Result<(), AtaError> {
        self.write_sectors(lba, &pages.iter().flat_map(|p| p.iter().copied()).collect::<Vec<u8>>())
    }
    pub fn flush(&self) -> Result<(), AtaError> {
        let mut d = self.data.borrow_mut();
        d.flushes += 1;
        if let Some(c) = d.cached.as_mut().map(std::mem::take) {
            for (lba, b) in c { d.stable[lba * 512..lba * 512 + b.len()].copy_from_slice(&b); }
        }
        if d.keep_stable && !d.lost { d.stable = d.bytes.clone(); }
        Ok(())
    }
    pub fn cache_on(&self) { let mut d = self.data.borrow_mut(); d.stable = d.bytes.clone(); d.cached = Some(vec![]); }
}
impl Data {
    /// 전원이 나갔어요: flush된 것은 다 있고, 그 뒤에 쓴 것은 섹터마다 제비뽑기예요(장치는 아무 순서로나 써요). odds 가운데 1만큼 잃어요.
    pub fn power_cut(&self, r: &mut crate::model::Rng, odds: u64) -> Vec<u8> {
        let mut out = self.stable.clone();
        for (lba, b) in self.cached.as_ref().unwrap() {
            // 요청 하나가 통째로 가거나 안 갈 때도 많아요.
            let whole = if r.chance(2) { Some(!r.chance(odds)) } else { None };
            for (i, s) in b.chunks(512).enumerate() {
                if whole.unwrap_or_else(|| !r.chance(odds)) { let at = (lba + i) * 512; out[at..at + s.len()].copy_from_slice(s); }
            }
        }
        out
    }
}
