//! 메모리 디스크. left를 정하면 그만큼 블록을 쓴 뒤의 쓰기는 디스크에 닿지 않아요(전원이 나간 것처럼).
use crate::ata::{AtaError, SECTOR_SIZE};
use std::cell::RefCell;
use std::rc::Rc;
pub struct Data { pub bytes: Vec<u8>, pub left: Option<u64>, pub writes: u64, pub requests: u64 }
pub struct Disk { pub sectors: u32, pub data: Rc<RefCell<Data>> }
impl Disk {
    pub fn ram(blocks: u32) -> Disk {
        Disk { sectors: blocks * 8, data: Rc::new(RefCell::new(Data { bytes: vec![0; blocks as usize * 4096], left: None, writes: 0, requests: 0 })) }
    }
    pub fn from_bytes(bytes: Vec<u8>) -> Disk {
        Disk { sectors: (bytes.len() / 512) as u32, data: Rc::new(RefCell::new(Data { bytes, left: None, writes: 0, requests: 0 })) }
    }
    pub fn read_sectors(&self, lba: u32, buf: &mut [u8]) -> Result<(), AtaError> {
        let at = lba as usize * SECTOR_SIZE;
        let d = self.data.borrow();
        buf.copy_from_slice(d.bytes.get(at..at + buf.len()).ok_or(AtaError::OutOfRange)?);
        Ok(())
    }
    pub fn write_sectors(&self, lba: u32, buf: &[u8]) -> Result<(), AtaError> {
        let mut d = self.data.borrow_mut();
        d.requests += 1;
        for (i, b) in buf.chunks(4096).enumerate() {
            let at = lba as usize * SECTOR_SIZE + i * 4096;
            if at + b.len() > d.bytes.len() { return Err(AtaError::OutOfRange); }
            d.writes += 1;
            match &mut d.left { Some(0) => continue, Some(n) => *n -= 1, None => {} }
            d.bytes[at..at + b.len()].copy_from_slice(b);
        }
        Ok(())
    }
    pub fn flush(&self) -> Result<(), AtaError> { Ok(()) }
}
