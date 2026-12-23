pub const SECTOR_SIZE: usize = 512;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum AtaError { Timeout, OutOfRange }
