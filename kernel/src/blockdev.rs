//! (24단계) 데이터 디스크 하나: ATA(IDE) 또는 virtio-blk
//!
//! 파일 시스템(diskfs.rs, diskfs1.rs)은 이 Disk만 봐요. 섹터 단위로 읽고 쓰고 비우는(flush) 일만 하면 돼요.

use crate::ata::{AtaDisk, AtaError};
use crate::virtio_blk::VirtioBlk;
use alloc::string::String;

/// (39단계) ATA 명령 하나로 읽고 쓰는 섹터 수(한도는 255)
const ATA_CHUNK: usize = 128;

enum Kind {
    Ata(AtaDisk),
    Virtio(VirtioBlk),
}

pub struct Disk {
    /// 전체 섹터 수(512바이트). MyFS는 32비트 블록 번호를 써서 2 TiB까지만 봐요.
    pub sectors: u32,
    /// 어느 디스크인지 사람이 읽을 이름
    pub model: String,
    kind: Kind,
}

impl Disk {
    pub fn ata(disk: AtaDisk, place: &str) -> Disk {
        let model = alloc::format!("ATA {}, {}", place, disk.model);
        Disk { sectors: disk.sectors, model, kind: Kind::Ata(disk) }
    }

    pub fn virtio(disk: VirtioBlk) -> Disk {
        let model = alloc::format!("{}{}", disk.place, if disk.read_only { ", read-only" } else { "" });
        Disk { sectors: disk.sectors.min(u32::MAX as u64) as u32, model, kind: Kind::Virtio(disk) }
    }

    /// (32단계) 장치가 읽기 전용인가요(virtio-blk VIRTIO_BLK_F_RO, QEMU readonly=on)
    pub fn read_only(&self) -> bool {
        matches!(&self.kind, Kind::Virtio(d) if d.read_only)
    }

    pub fn size_bytes(&self) -> u64 {
        self.sectors as u64 * crate::ata::SECTOR_SIZE as u64
    }

    pub fn read_sectors(&self, lba: u32, buf: &mut [u8]) -> Result<(), AtaError> {
        match &self.kind {
            // (39단계) ATA 명령 하나는 255섹터까지예요. 32단계의 미리 읽기(블록 32개 = 256섹터)가 IDE 디스크에서
            // OutOfRange(I/O error)로 실패해서, 큰 파일을 다시 켠 뒤 처음 읽으면 49152바이트에서 멈췄어요. 128섹터씩 나눠요.
            Kind::Ata(d) => {
                for (i, part) in buf.chunks_mut(ATA_CHUNK * crate::ata::SECTOR_SIZE).enumerate() {
                    d.read_sectors(lba + (i * ATA_CHUNK) as u32, part)?;
                }
                Ok(())
            }
            Kind::Virtio(d) => d.read_sectors(lba as u64, buf),
        }
    }

    pub fn write_sectors(&self, lba: u32, buf: &[u8]) -> Result<(), AtaError> {
        match &self.kind {
            Kind::Ata(d) => {
                for (i, part) in buf.chunks(ATA_CHUNK * crate::ata::SECTOR_SIZE).enumerate() {
                    d.write_sectors(lba + (i * ATA_CHUNK) as u32, part)?;
                }
                Ok(())
            }
            Kind::Virtio(d) => d.write_sectors(lba as u64, buf),
        }
    }

    pub fn flush(&self) -> Result<(), AtaError> {
        match &self.kind {
            Kind::Ata(d) => d.flush(),
            Kind::Virtio(d) => d.flush(),
        }
    }

    /// virtio-blk면 지금까지 끝낸 요청 수
    pub fn virtio_requests(&self) -> Option<u64> {
        match &self.kind {
            Kind::Ata(_) => None,
            Kind::Virtio(d) => Some(d.requests()),
        }
    }
}
