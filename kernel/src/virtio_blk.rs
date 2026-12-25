//! (24단계) virtio-blk: 가상 기계용 디스크
//!
//! Firecracker와 Cloud Hypervisor가 주는 디스크는 virtio-blk 하나뿐이에요(IDE·ATA 흉내가 없어요).
//! 18단계의 virtio 공통 부분(virtio.rs)을 그대로 써서, PCI(QEMU `virtio-blk-pci`)와
//! virtio-mmio(Firecracker, QEMU `microvm`) 둘 다 같은 코드로 다뤄요.
//!
//! 요청 하나는 설명서 사슬 하나예요.
//!   [머리 16바이트: 종류 u32, 0 u32, 섹터 번호 u64] -> [데이터 페이지들] -> [상태 1바이트(장치가 써요)]
//! 읽기면 데이터 칸에 "장치가 쓴다(WRITE)" 표시를 해요.
//!
//! 지금은 한 번에 요청 하나만 보내고, 끝날 때까지 used 링을 들여다보며 기다려요(폴링).
//! ATA 드라이버와 같은 방식이라 파일 시스템(diskfs.rs)은 바뀌지 않아요. 디스크 락(DISK)을 쥔 채로 불려요.
//! 데이터는 미리 잡아 둔 페이지(바운스 버퍼)를 거쳐요. 호출하는 쪽 버퍼의 물리 주소를 몰라도 돼요.

use crate::ata::{AtaError, SECTOR_SIZE};
use crate::lock::SpinLock;
use crate::pci::Device;
use crate::serial_println;
use crate::virtio::{self, Queue, Transport, DESC_NEXT, DESC_WRITE, F_VERSION_1, NO_VECTOR};
use alloc::string::String;
use alloc::vec::Vec;

/// PCI 장치 번호: 옛·새 겸용(transitional)과 새것만(modern)
const DEVICE_TRANSITIONAL: u16 = 0x1001;
const DEVICE_MODERN: u16 = 0x1042;
/// virtio-mmio 장치 종류 2 = 블록 장치
const MMIO_ID_BLOCK: u32 = 2;

/// 기능 비트
const F_RO: u64 = 1 << 5;
const F_FLUSH: u64 = 1 << 9;

/// 요청 종류
const T_IN: u32 = 0;
const T_OUT: u32 = 1;
const T_FLUSH: u32 = 4;

/// 상태 바이트
const S_OK: u8 = 0;
const S_UNSUPPORTED: u8 = 2;

/// 바운스 버퍼 페이지 수: 32 x 4 KiB = 128 KiB. ATA처럼 한 번에 255섹터까지 받아요.
const PAGES: usize = 32;
const PAGE: usize = 4096;
/// 줄 크기(설명서 칸 수). 요청 하나에 머리 + 페이지들 + 상태 = 최대 34칸이 들어요.
const QUEUE_WANT: u16 = 64;
/// 기다리기 한도: TSC 30_000_000_000번(3 GHz면 10초, 1 GHz면 30초)
const TSC_LIMIT: u64 = 30_000_000_000;

struct Inner {
    t: Transport,
    q: Queue,
    /// 머리(0..16)와 상태(16)가 들어 있는 페이지: (물리, 가상)
    hdr: (u64, u64),
    pages: Vec<(u64, u64)>,
    /// 요청 하나에 실을 수 있는 페이지 수(줄 크기 - 2와 PAGES 가운데 작은 것)
    max_pages: usize,
    requests: u64,
}

pub struct VirtioBlk {
    inner: SpinLock<Inner>,
    pub sectors: u64,
    pub read_only: bool,
    pub flush: bool,
    pub place: String,
}

#[derive(Debug)]
pub enum InitError {
    NotFound,
    Virtio(virtio::Error),
    NoMemory,
}

impl From<virtio::Error> for InitError {
    fn from(e: virtio::Error) -> Self {
        InitError::Virtio(e)
    }
}

/// (32단계) 블록 장치를 모두 켜요: 명령줄에 적힌 순서의 virtio-mmio, 그다음 PCI 순서.
/// 리눅스와 같은 순서라 같은 VM 설정이면 같은 이름(vda, vdb ...)이 나와요. QEMU microvm은 붙인 순서대로
/// 적어요(그래서 실행기는 루트 디스크를 먼저 붙여요).
pub fn probe_all(mmio: &[virtio::MmioDevice], pci: &[Device]) -> Vec<VirtioBlk> {
    let mut out = Vec::new();
    let mut blocks: Vec<&virtio::MmioDevice> = Vec::new();
    for d in mmio {
        if let Ok(t) = Transport::new_mmio(d.phys, d.size) {
            if t.mmio_device_id() == MMIO_ID_BLOCK {
                blocks.push(d);
            }
        }
    }
    for d in blocks {
        let Ok(t) = Transport::new_mmio(d.phys, d.size) else { continue };
        match start(t, alloc::format!("virtio-mmio {:#x} irq {}", d.phys, d.irq)) {
            Ok(b) => out.push(b),
            Err(e) => serial_println!("[virtio-blk] {:#x}: {:?}", d.phys, e),
        }
    }
    for dev in pci.iter().filter(|d| d.vendor == virtio::VENDOR && (d.device == DEVICE_TRANSITIONAL || d.device == DEVICE_MODERN)) {
        match Transport::new(*dev).map_err(InitError::from).and_then(|t| {
            start(t, alloc::format!("virtio-pci {:02x}:{:02x}.{}", dev.bus, dev.slot, dev.function))
        }) {
            Ok(b) => out.push(b),
            Err(e) => serial_println!("[virtio-blk] pci {:02x}:{:02x}: {:?}", dev.bus, dev.slot, e),
        }
    }
    out
}

/// virtio-mmio 장치들(커널 명령줄) 가운데 첫 블록 장치, 없으면 PCI의 첫 virtio-blk를 켜요.
pub fn probe(mmio: &[virtio::MmioDevice], pci: &[Device]) -> Result<VirtioBlk, InitError> {
    for d in mmio {
        let t = match Transport::new_mmio(d.phys, d.size) {
            Ok(t) => t,
            Err(_) => continue,
        };
        if t.mmio_device_id() != MMIO_ID_BLOCK {
            continue;
        }
        return start(t, alloc::format!("virtio-mmio {:#x} irq {}", d.phys, d.irq));
    }
    if let Some(dev) = pci
        .iter()
        .find(|d| d.vendor == virtio::VENDOR && (d.device == DEVICE_TRANSITIONAL || d.device == DEVICE_MODERN))
    {
        let t = Transport::new(*dev)?;
        return start(t, alloc::format!("virtio-pci {:02x}:{:02x}.{}", dev.bus, dev.slot, dev.function));
    }
    Err(InitError::NotFound)
}

fn start(t: Transport, place: String) -> Result<VirtioBlk, InitError> {
    t.reset();
    t.set_status(virtio::STATUS_ACKNOWLEDGE);
    t.set_status(virtio::STATUS_ACKNOWLEDGE | virtio::STATUS_DRIVER);
    let offered = t.device_features();
    let features = offered & (F_VERSION_1 | F_RO | F_FLUSH);
    if features & F_VERSION_1 == 0 {
        t.set_status(virtio::STATUS_FAILED);
        return Err(InitError::Virtio(virtio::Error::Features));
    }
    if let Err(e) = t.set_features(features) {
        t.set_status(virtio::STATUS_FAILED);
        return Err(e.into());
    }
    // 장치 설정 구역: capacity u64(512바이트 섹터 수)가 맨 앞이에요.
    let sectors = t.device_u32(0) as u64 | (t.device_u32(4) as u64) << 32;
    t.disable_config_interrupt();
    // 인터럽트 없이 폴링해요(EVENT_IDX도 안 써요).
    let (mut q, _) = t.setup_queue(0, QUEUE_WANT, NO_VECTOR, false)?;
    q.no_interrupts();
    if q.size < 3 {
        t.set_status(virtio::STATUS_FAILED);
        return Err(InitError::Virtio(virtio::Error::Queue("queue too small")));
    }
    let hdr = virtio::dma_frame().ok_or(InitError::NoMemory)?;
    let mut pages = Vec::with_capacity(PAGES);
    for _ in 0..PAGES {
        pages.push(virtio::dma_frame().ok_or(InitError::NoMemory)?);
    }
    t.enable_queue(0);
    t.set_status(t.status() | virtio::STATUS_DRIVER_OK);
    let max_pages = (q.size as usize - 2).min(PAGES);
    serial_println!(
        "[virtio-blk] {} features {:#x}, {} sectors, queue {}, {} KiB per request",
        place, features, sectors, q.size, max_pages * PAGE / 1024
    );
    Ok(VirtioBlk {
        inner: SpinLock::new(Inner { t, q, hdr, pages, max_pages, requests: 0 }),
        sectors,
        read_only: features & F_RO != 0,
        flush: features & F_FLUSH != 0,
        place,
    })
}

impl Inner {
    /// 요청 하나를 보내고 끝날 때까지 기다려요. 데이터는 이미 self.pages에 있거나(쓰기) 그리로 받아요(읽기).
    fn submit(&mut self, kind: u32, sector: u64, bytes: usize) -> Result<(), AtaError> {
        let (hp, hv) = self.hdr;
        unsafe {
            core::ptr::write_volatile(hv as *mut u32, kind);
            core::ptr::write_volatile((hv + 4) as *mut u32, 0);
            core::ptr::write_volatile((hv + 8) as *mut u64, sector);
            core::ptr::write_volatile((hv + 16) as *mut u8, 0xff);
        }
        self.q.set_desc(0, hp, 16, DESC_NEXT, 1);
        let mut i: u16 = 1;
        let mut left = bytes;
        let mut page = 0;
        while left > 0 {
            let len = left.min(PAGE);
            let flags = DESC_NEXT | if kind == T_IN { DESC_WRITE } else { 0 };
            self.q.set_desc(i, self.pages[page].0, len as u32, flags, i + 1);
            i += 1;
            page += 1;
            left -= len;
        }
        self.q.set_desc(i, hp + 16, 1, DESC_WRITE, 0);
        self.q.push(0);
        self.q.publish();
        if self.q.kick_prepare() {
            self.q.notify_addr().send();
        }
        let start = crate::net::rdtsc();
        loop {
            if self.q.pop_used().is_some() {
                break;
            }
            if self.t.mmio_device_id() != 0 {
                // virtio-mmio: 인터럽트 선을 쓰지 않지만 장치가 올려 둔 원인 비트는 지워 둬요.
                self.t.mmio_ack_interrupt();
            }
            if crate::net::rdtsc().wrapping_sub(start) > TSC_LIMIT {
                return Err(AtaError::Timeout);
            }
            core::hint::spin_loop();
        }
        self.requests += 1;
        match unsafe { core::ptr::read_volatile((hv + 16) as *const u8) } {
            S_OK => Ok(()),
            S_UNSUPPORTED => Err(AtaError::NotAta),
            s => Err(AtaError::DeviceError(s)),
        }
    }
}

impl VirtioBlk {
    fn check(&self, lba: u64, len: usize) -> Result<(), AtaError> {
        if len % SECTOR_SIZE != 0 || len == 0 || lba + (len / SECTOR_SIZE) as u64 > self.sectors {
            return Err(AtaError::OutOfRange);
        }
        Ok(())
    }

    pub fn read_sectors(&self, lba: u64, buf: &mut [u8]) -> Result<(), AtaError> {
        self.check(lba, buf.len())?;
        let mut inner = self.inner.lock();
        let chunk = inner.max_pages * PAGE;
        let mut done = 0;
        while done < buf.len() {
            let n = (buf.len() - done).min(chunk);
            inner.submit(T_IN, lba + (done / SECTOR_SIZE) as u64, n)?;
            let mut off = 0;
            for &(_, v) in inner.pages.iter() {
                if off >= n {
                    break;
                }
                let m = (n - off).min(PAGE);
                let src = unsafe { core::slice::from_raw_parts(v as *const u8, m) };
                buf[done + off..done + off + m].copy_from_slice(src);
                off += m;
            }
            done += n;
        }
        Ok(())
    }

    pub fn write_sectors(&self, lba: u64, buf: &[u8]) -> Result<(), AtaError> {
        self.check(lba, buf.len())?;
        if self.read_only {
            return Err(AtaError::DeviceError(0));
        }
        let mut inner = self.inner.lock();
        let chunk = inner.max_pages * PAGE;
        let mut done = 0;
        while done < buf.len() {
            let n = (buf.len() - done).min(chunk);
            let mut off = 0;
            for &(_, v) in inner.pages.iter() {
                if off >= n {
                    break;
                }
                let m = (n - off).min(PAGE);
                let dst = unsafe { core::slice::from_raw_parts_mut(v as *mut u8, m) };
                dst.copy_from_slice(&buf[done + off..done + off + m]);
                off += m;
            }
            inner.submit(T_OUT, lba + (done / SECTOR_SIZE) as u64, n)?;
            done += n;
        }
        Ok(())
    }

    /// (54단계) 흩어진 페이지들을 lba부터 이어서 써요.
    pub fn write_pages(&self, lba: u64, pages: &[&[u8; PAGE]]) -> Result<(), AtaError> {
        self.check(lba, pages.len() * PAGE)?;
        if self.read_only {
            return Err(AtaError::DeviceError(0));
        }
        let mut inner = self.inner.lock();
        let per = inner.max_pages;
        for (i, part) in pages.chunks(per).enumerate() {
            for (p, &(_, v)) in part.iter().zip(inner.pages.iter()) {
                unsafe { core::slice::from_raw_parts_mut(v as *mut u8, PAGE) }.copy_from_slice(&p[..]);
            }
            inner.submit(T_OUT, lba + (i * per * PAGE / SECTOR_SIZE) as u64, part.len() * PAGE)?;
        }
        Ok(())
    }

    /// 장치의 쓰기 캐시를 비워요. FLUSH 기능이 없으면 장치가 바로바로 쓰는 것이라 할 일이 없어요.
    pub fn flush(&self) -> Result<(), AtaError> {
        if !self.flush {
            return Ok(());
        }
        self.inner.lock().submit(T_FLUSH, 0, 0)
    }

    /// 지금까지 끝낸 요청 수
    pub fn requests(&self) -> u64 {
        self.inner.lock().requests
    }
}
