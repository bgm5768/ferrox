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
    pub bad: Vec<u32> }
pub struct Disk { pub sectors: u32, pub data: Rc<RefCell<Data>> }
impl Disk {
    pub fn ram(blocks: u32) -> Disk {
        Disk { sectors: blocks * 8, data: Rc::new(RefCell::new(Data { bytes: vec![0; blocks as usize * 4096], left: None, writes: 0, requests: 0, stable: vec![], keep_stable: false, flushes: 0, fail_after: None, lost: false, bad: vec![] })) }
    }
    pub fn from_bytes(bytes: Vec<u8>) -> Disk {
        Disk { sectors: (bytes.len() / 512) as u32, data: Rc::new(RefCell::new(Data { bytes, left: None, writes: 0, requests: 0, stable: vec![], keep_stable: false, flushes: 0, fail_after: None, lost: false, bad: vec![] })) }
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
        if d.keep_stable && !d.lost { d.stable = d.bytes.clone(); }
        Ok(())
    }
}
