//! ATA(IDE) 디스크 드라이버: PIO나 DMA로 섹터(512바이트)를 읽고 써요.
//!
//! 왜 ATA PIO인가요?
//!   - QEMU의 기본 PC(i440FX)에는 IDE 컨트롤러가 처음부터 들어 있어요. `-drive ...,index=1`만 주면
//!     디스크가 하나 더 붙어요. PCI 장치를 찾거나 설정할 필요가 없어요.
//!   - I/O 포트 8개와 2개만 다루면 돼요. 명령을 보내고, 상태 레지스터를 보며 기다리고,
//!     데이터 포트로 16비트씩 256번 주고받으면 섹터 하나예요.
//!   - 대신 느려요. CPU가 바이트를 하나하나 옮기고(PIO = Programmed I/O), 끝날 때까지 상태를
//!     계속 들여다봐요(폴링). 그래서 54단계부터는 되도록 DMA를 써요(아래).
//!
//! IDE 컨트롤러에는 버스(채널)가 둘 있고, 버스마다 디스크를 두 개(마스터, 슬레이브) 붙일 수 있어요.
//!   버스      명령 포트(base)   제어 포트(ctrl)   QEMU -drive index
//!   주(0)     0x1F0 ~ 0x1F7    0x3F6             0 = 마스터(부팅 디스크), 1 = 슬레이브(데이터 디스크)
//!   보조(1)   0x170 ~ 0x177    0x376             2, 3
//!
//! 명령 포트(base + n)
//!   +0 데이터(16비트)   +1 오류(읽기)/기능(쓰기)   +2 섹터 수   +3 LBA 0~7비트
//!   +4 LBA 8~15비트     +5 LBA 16~23비트          +6 드라이브 선택 + LBA 24~27비트
//!   +7 상태(읽기)/명령(쓰기)
//! 제어 포트: 읽으면 "대체 상태"(읽어도 인터럽트 상태가 안 바뀌어요), 쓰면 장치 제어(인터럽트 끄기, 리셋).
//!
//! (54단계) PCI IDE 컨트롤러가 버스 마스터 DMA를 할 줄 알면(QEMU의 PIIX3, 옛 PC) DMA로 주고받아요. CPU가 2바이트씩 옮기지 않고,
//! 메모리 조각의 표(PRD)를 컨트롤러에 알려 주면 장치가 직접 읽고 써요. 끝났는지는 지금처럼 폴링으로 봐요. KVM 없는 QEMU에서
//! 128 KiB를 쓰는 데 80 ms쯤 걸리던 것이 1 ms 안쪽이 돼요. DMA가 실패하면 그 디스크는 PIO로 돌아가요.
//!   버스 마스터 포트(PCI BAR4 + 0, 보조 버스는 + 8)
//!     +0 명령(비트 0 시작, 비트 3은 1이면 디스크 -> 메모리)   +2 상태(비트 0 하는 중, 1 오류, 2 인터럽트)   +4 PRD 표의 물리 주소
//!
//! 주소는 28비트 LBA(Logical Block Address)를 써요: 섹터 번호 0, 1, 2 ... 로 부르는 방식이에요.
//! 28비트면 2^28 * 512 = 128 GiB까지 돼요. 우리 디스크(몇 MiB)에는 넉넉해요.

use crate::port::{inb, inw, outb, outl, outw};
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

pub const SECTOR_SIZE: usize = 512;

// 상태 레지스터 비트
const STATUS_ERR: u8 = 1 << 0; // 직전 명령이 실패했어요. 오류 레지스터에 이유가 있어요.
const STATUS_DRQ: u8 = 1 << 3; // 데이터를 주고받을 준비가 됐어요(Data ReQuest).
const STATUS_DF: u8 = 1 << 5; // 장치 고장(Device Fault)
const STATUS_BSY: u8 = 1 << 7; // 바빠요. 이 비트가 켜져 있으면 다른 비트는 믿으면 안 돼요.

// 명령
const CMD_READ_SECTORS: u8 = 0x20;
const CMD_WRITE_SECTORS: u8 = 0x30;
const CMD_READ_DMA: u8 = 0xC8;
const CMD_WRITE_DMA: u8 = 0xCA;
const CMD_CACHE_FLUSH: u8 = 0xE7;
const CMD_IDENTIFY: u8 = 0xEC;

/// 장치 제어 레지스터의 nIEN 비트: 1이면 디스크가 인터럽트(IRQ 14/15)를 보내지 않아요.
/// 우리는 폴링으로 기다리니 인터럽트가 필요 없어요.
const CONTROL_NO_INTERRUPTS: u8 = 1 << 1;

// 버스 마스터 명령과 상태의 비트
const BM_START: u8 = 1 << 0;
const BM_TO_MEMORY: u8 = 1 << 3;
const BM_ACTIVE: u8 = 1 << 0;
const BM_ERROR: u8 = 1 << 1;
const BM_INTERRUPT: u8 = 1 << 2;
/// PRD 표의 마지막 줄 표시
const PRD_END: u32 = 1 << 31;
/// DMA 버퍼 페이지 수. 명령 하나는 최대 255섹터라 32장이면 넉넉해요.
const DMA_PAGES: usize = 32;
const PAGE: usize = 4096;
/// DMA가 끝나기를 기다리는 한도(TSC). virtio-blk와 같아요.
const DMA_TSC_LIMIT: u64 = 30_000_000_000;

/// 상태를 몇 번까지 들여다보고 포기할지. QEMU에서는 보통 몇십 번 안에 끝나요.
const POLL_LIMIT: u32 = 10_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtaError {
    /// 그 자리에 디스크가 없어요.
    NoDevice,
    /// 디스크가 아닌 장치(CD-ROM 같은 ATAPI)예요.
    NotAta,
    /// 기다려도 BSY가 꺼지지 않거나 DRQ가 켜지지 않았어요.
    Timeout,
    /// 디스크가 ERR 비트로 실패를 알렸어요. 값은 오류 레지스터예요.
    DeviceError(u8),
    /// 장치 고장(DF) 비트가 켜졌어요.
    DeviceFault,
    /// 디스크 크기를 넘는 섹터 번호예요.
    OutOfRange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bus {
    Primary,
    Secondary,
}

/// 디스크 하나의 자리(어느 버스의 마스터/슬레이브)와 IDENTIFY로 알아낸 정보.
pub struct AtaDisk {
    base: u16,
    ctrl: u16,
    slave: bool,
    /// 전체 섹터 수 (28비트 LBA로 쓸 수 있는 섹터 수)
    pub sectors: u32,
    /// 디스크가 알려 준 모델 이름. QEMU는 "QEMU HARDDISK"라고 해요.
    pub model: String,
    /// 디스크가 DMA를 할 줄 안대요(IDENTIFY 49번 워드의 비트 8).
    can_dma: bool,
    dma: Option<Dma>,
}

/// 버스 마스터 DMA에 쓰는 것
struct Dma {
    /// 버스 마스터 포트의 시작
    port: u16,
    /// PRD 표가 든 페이지, 데이터 페이지들: (물리, 가상)
    table: (u64, u64),
    pages: Vec<(u64, u64)>,
    /// 한 번이라도 실패하면 꺼요.
    on: AtomicBool,
}

impl Dma {
    fn new(dev: &crate::pci::Device, bus: Bus) -> Option<Dma> {
        let crate::pci::Bar::Io(base) = dev.bar(4) else { return None };
        if base == 0 {
            return None; // 펌웨어가 포트를 정해 주지 않았어요.
        }
        // PRD는 32비트 물리 주소만 적을 수 있어요.
        let frame = || crate::virtio::dma_frame().filter(|f| f.0 + PAGE as u64 <= 1 << 32);
        let table = frame()?;
        let pages = (0..DMA_PAGES).map(|_| frame()).collect::<Option<Vec<_>>>()?;
        dev.set_command(dev.command() | crate::pci::CMD_IO_SPACE | crate::pci::CMD_BUS_MASTER);
        let port = base + if bus == Bus::Secondary { 8 } else { 0 };
        Some(Dma { port, table, pages, on: AtomicBool::new(true) })
    }
}

impl AtaDisk {
    /// 버스와 위치를 골라 디스크가 있는지 묻고(IDENTIFY), 있으면 정보를 채워 돌려줘요.
    pub fn probe(bus: Bus, slave: bool) -> Result<AtaDisk, AtaError> {
        let (base, ctrl) = match bus {
            Bus::Primary => (0x1F0, 0x3F6),
            Bus::Secondary => (0x170, 0x376),
        };
        let mut disk = AtaDisk { base, ctrl, slave, sectors: 0, model: String::new(), can_dma: false, dma: None };
        unsafe {
            // 이 버스의 디스크가 인터럽트를 보내지 않게 해요.
            outb(ctrl, CONTROL_NO_INTERRUPTS);
            // 상태가 0xFF면 버스에 아무것도 안 붙어 있어요(아무도 신호를 안 당겨서 전부 1로 읽혀요).
            if inb(base + 7) == 0xFF {
                return Err(AtaError::NoDevice);
            }
            disk.select(0);
            outb(base + 2, 0);
            outb(base + 3, 0);
            outb(base + 4, 0);
            outb(base + 5, 0);
            outb(base + 7, CMD_IDENTIFY);
            if inb(base + 7) == 0 {
                return Err(AtaError::NoDevice); // 상태 0: 그 자리에 장치가 없어요.
            }
            disk.wait_not_busy()?;
            // ATAPI 장치(CD-ROM 등)는 여기에 특별한 값을 넣어 "나는 ATA가 아니에요"라고 알려요.
            if inb(base + 4) != 0 || inb(base + 5) != 0 {
                return Err(AtaError::NotAta);
            }
            disk.wait_data()?;
            // IDENTIFY 결과: 256개 워드(512바이트)의 장치 정보.
            let mut words = [0u16; 256];
            for w in words.iter_mut() {
                *w = inw(base);
            }
            // 60~61번 워드: 28비트 LBA로 쓸 수 있는 섹터 수
            disk.sectors = words[60] as u32 | (words[61] as u32) << 16;
            disk.can_dma = words[49] & (1 << 8) != 0;
            // 27~46번 워드: 모델 이름 40글자. 워드마다 두 글자가 뒤바뀌어 들어 있어요(큰 바이트가 먼저).
            for w in &words[27..47] {
                for byte in [(w >> 8) as u8, *w as u8] {
                    disk.model.push(if byte.is_ascii_graphic() || byte == b' ' { byte as char } else { '?' });
                }
            }
            let trimmed = String::from(disk.model.trim_end());
            disk.model = trimmed;
        }
        if disk.sectors == 0 {
            return Err(AtaError::NotAta); // LBA를 못 쓰는 아주 옛날 디스크
        }
        Ok(disk)
    }

    /// (54단계) PCI IDE 컨트롤러를 찾아 DMA를 준비해요. 안 되면 그대로 PIO예요.
    pub fn with_dma(mut self, bus: Bus, pci: &[crate::pci::Device]) -> AtaDisk {
        if self.can_dma {
            self.dma = pci.iter().find(|d| (d.class, d.subclass) == (1, 1)).and_then(|d| Dma::new(d, bus));
        }
        crate::serial_println!("[disk] ATA {:#x}: {}", self.base, if self.dma.is_some() { "DMA" } else { "PIO" });
        self
    }

    /// DMA로 해 봤으면 Some(결과). 못 쓰거나 실패했으면 None(PIO로 해요).
    fn try_dma(&self, lba: u32, count: u8, command: u8, bytes: usize) -> Option<()> {
        let dma = self.dma.as_ref().filter(|d| d.on.load(Ordering::Relaxed))?;
        let r = self.run_dma(dma, lba, count, command, bytes);
        if let Err(e) = r {
            crate::serial_println!("[disk] DMA {:#x} 섹터 {}: {:?}. 이제부터 PIO로 해요", command, lba, e);
            dma.on.store(false, Ordering::Relaxed);
            return None;
        }
        Some(())
    }

    fn run_dma(&self, dma: &Dma, lba: u32, count: u8, command: u8, bytes: usize) -> Result<(), AtaError> {
        let pages = bytes.div_ceil(PAGE);
        for (i, &(phys, _)) in dma.pages[..pages].iter().enumerate() {
            let len = (bytes - i * PAGE).min(PAGE) as u32;
            let last = if i + 1 == pages { PRD_END } else { 0 };
            let at = (dma.table.1 as usize + i * 8) as *mut u32;
            unsafe {
                at.write_volatile(phys as u32);
                at.add(1).write_volatile(len | last);
            }
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        let direction = if command == CMD_READ_DMA { BM_TO_MEMORY } else { 0 };
        unsafe {
            outb(dma.port, direction);
            outl(dma.port + 4, dma.table.0 as u32);
            outb(dma.port + 2, BM_ERROR | BM_INTERRUPT); // 1을 쓰면 지워져요.
            self.start(lba, count, command)?;
            outb(dma.port, direction | BM_START);
            let start = crate::net::rdtsc();
            let status = loop {
                let s = inb(dma.port + 2);
                if s & BM_ACTIVE == 0 || s & BM_ERROR != 0 {
                    break s;
                }
                if crate::net::rdtsc().wrapping_sub(start) > DMA_TSC_LIMIT {
                    outb(dma.port, 0);
                    return Err(AtaError::Timeout);
                }
                core::hint::spin_loop();
            };
            // 장치가 다 옮겼다고 할 때까지 기다린 다음에 멈춰요(진짜 PIIX는 ACTIVE가 먼저 꺼질 수 있어요).
            let idle = self.wait_not_busy();
            outb(dma.port, 0);
            idle?;
            self.check_error()?;
            if status & BM_ERROR != 0 {
                return Err(AtaError::DeviceFault);
            }
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        Ok(())
    }

    pub fn size_bytes(&self) -> u64 {
        self.sectors as u64 * SECTOR_SIZE as u64
    }

    /// lba부터 연속된 섹터를 buf 크기만큼(512바이트의 배수, 최대 255개) 읽어요.
    /// 명령 한 번에 여러 섹터를 받으면, 섹터마다 명령을 보내는 것보다 훨씬 빨라요.
    pub fn read_sectors(&self, lba: u32, buf: &mut [u8]) -> Result<(), AtaError> {
        let count = self.sector_count(lba, buf.len())?;
        if self.try_dma(lba, count, CMD_READ_DMA, buf.len()).is_some() {
            for (part, &(_, v)) in buf.chunks_mut(PAGE).zip(&self.dma.as_ref().unwrap().pages) {
                part.copy_from_slice(unsafe { core::slice::from_raw_parts(v as *const u8, part.len()) });
            }
            return Ok(());
        }
        self.start(lba, count, CMD_READ_SECTORS)?;
        for sector in buf.chunks_exact_mut(SECTOR_SIZE) {
            unsafe {
                // 섹터마다 "준비됐어요(DRQ)"를 기다린 뒤 256워드를 받아요.
                self.wait_data()?;
                for pair in sector.chunks_exact_mut(2) {
                    // 16비트씩 읽어요. x86은 리틀 엔디언이라 아래 바이트가 먼저예요.
                    let word = inw(self.base);
                    pair[0] = word as u8;
                    pair[1] = (word >> 8) as u8;
                }
            }
        }
        Ok(())
    }

    /// lba부터 연속된 섹터에 buf를 써요. 디스크(QEMU)가 자기 캐시에 들고 있을 수 있어서,
    /// 정말 기록됐는지 확실히 하려면 나중에 flush를 불러요.
    pub fn write_sectors(&self, lba: u32, buf: &[u8]) -> Result<(), AtaError> {
        let count = self.sector_count(lba, buf.len())?;
        if let Some(dma) = self.dma.as_ref().filter(|d| d.on.load(Ordering::Relaxed)) {
            for (part, &(_, v)) in buf.chunks(PAGE).zip(&dma.pages) {
                unsafe { core::slice::from_raw_parts_mut(v as *mut u8, part.len()) }.copy_from_slice(part);
            }
            if self.try_dma(lba, count, CMD_WRITE_DMA, buf.len()).is_some() {
                return Ok(());
            }
        }
        self.start(lba, count, CMD_WRITE_SECTORS)?;
        for sector in buf.chunks_exact(SECTOR_SIZE) {
            unsafe {
                self.wait_data()?;
                for pair in sector.chunks_exact(2) {
                    outw(self.base, pair[0] as u16 | (pair[1] as u16) << 8);
                }
            }
        }
        unsafe {
            // 다 보냈으면 디스크가 받아 적을 때까지 기다리고 오류를 확인해요.
            self.wait_not_busy()?;
            self.check_error()
        }
    }

    /// (54단계) 흩어진 페이지들을 lba부터 이어서 써요(최대 DMA_PAGES장, 255섹터까지라 31장).
    pub fn write_pages(&self, lba: u32, pages: &[&[u8; PAGE]]) -> Result<(), AtaError> {
        let count = self.sector_count(lba, pages.len() * PAGE)?;
        if let Some(dma) = self.dma.as_ref().filter(|d| d.on.load(Ordering::Relaxed)) {
            for (p, &(_, v)) in pages.iter().zip(&dma.pages) {
                unsafe { core::slice::from_raw_parts_mut(v as *mut u8, PAGE) }.copy_from_slice(&p[..]);
            }
            if self.try_dma(lba, count, CMD_WRITE_DMA, pages.len() * PAGE).is_some() {
                return Ok(());
            }
        }
        for (i, p) in pages.iter().enumerate() {
            self.write_sectors(lba + (i * PAGE / SECTOR_SIZE) as u32, &p[..])?;
        }
        Ok(())
    }

    /// 버퍼 크기를 섹터 수로 바꾸고, 범위를 확인해요.
    fn sector_count(&self, lba: u32, len: usize) -> Result<u8, AtaError> {
        let count = len / SECTOR_SIZE;
        if len % SECTOR_SIZE != 0 || count == 0 || count > 255 {
            return Err(AtaError::OutOfRange);
        }
        let end = lba as u64 + count as u64;
        if end > self.sectors as u64 || end > 1 << 28 {
            return Err(AtaError::OutOfRange);
        }
        Ok(count as u8)
    }

    /// 디스크의 쓰기 캐시를 비우라고 해요(CACHE FLUSH). sync와 shutdown이 불러요.
    pub fn flush(&self) -> Result<(), AtaError> {
        unsafe {
            self.wait_not_busy()?;
            self.select(0);
            outb(self.base + 7, CMD_CACHE_FLUSH);
            self.wait_not_busy()?;
            self.check_error()
        }
    }

    /// 읽기/쓰기 명령을 보내요: 드라이브 선택 + LBA + 섹터 수 + 명령.
    fn start(&self, lba: u32, count: u8, command: u8) -> Result<(), AtaError> {
        unsafe {
            self.wait_not_busy()?;
            self.select(lba);
            outb(self.base + 2, count); // 섹터 수 (0은 256개라는 뜻이라 쓰지 않아요)
            outb(self.base + 3, lba as u8);
            outb(self.base + 4, (lba >> 8) as u8);
            outb(self.base + 5, (lba >> 16) as u8);
            outb(self.base + 7, command);
        }
        Ok(())
    }

    /// 드라이브 선택 레지스터: 0xE0 = "LBA 방식" + 항상 1인 비트들, 4번 비트 = 슬레이브,
    /// 아래 4비트 = LBA의 24~27비트. 선택을 바꾸면 디스크가 알아듣는 데 400ns쯤 걸려요.
    unsafe fn select(&self, lba: u32) {
        unsafe {
            outb(self.base + 6, 0xE0 | (self.slave as u8) << 4 | ((lba >> 24) & 0x0F) as u8);
            self.delay_400ns();
        }
    }

    /// 대체 상태 포트를 네 번 읽으면 대략 400ns가 지나요(한 번에 100ns쯤). 명령을 보낸 직후의
    /// 상태는 아직 이전 값일 수 있어서, 디스크가 따라잡을 시간을 줘요.
    unsafe fn delay_400ns(&self) {
        for _ in 0..4 {
            unsafe { inb(self.ctrl) };
        }
    }

    /// BSY가 꺼질 때까지 기다려요.
    unsafe fn wait_not_busy(&self) -> Result<u8, AtaError> {
        unsafe { self.delay_400ns() };
        for _ in 0..POLL_LIMIT {
            let status = unsafe { inb(self.ctrl) };
            if status & STATUS_BSY == 0 {
                return Ok(status);
            }
            core::hint::spin_loop();
        }
        Err(AtaError::Timeout)
    }

    /// 데이터를 주고받을 준비(DRQ)가 될 때까지 기다려요. 그 사이 오류가 나면 바로 알려요.
    unsafe fn wait_data(&self) -> Result<(), AtaError> {
        for _ in 0..POLL_LIMIT {
            let status = unsafe { self.wait_not_busy()? };
            if status & STATUS_ERR != 0 {
                return Err(AtaError::DeviceError(unsafe { inb(self.base + 1) }));
            }
            if status & STATUS_DF != 0 {
                return Err(AtaError::DeviceFault);
            }
            if status & STATUS_DRQ != 0 {
                return Ok(());
            }
        }
        Err(AtaError::Timeout)
    }

    /// 정식 상태 레지스터를 읽어 오류를 확인해요(이걸 읽어야 디스크의 인터럽트 대기도 풀려요).
    unsafe fn check_error(&self) -> Result<(), AtaError> {
        let status = unsafe { inb(self.base + 7) };
        if status & STATUS_ERR != 0 {
            return Err(AtaError::DeviceError(unsafe { inb(self.base + 1) }));
        }
        if status & STATUS_DF != 0 {
            return Err(AtaError::DeviceFault);
        }
        Ok(())
    }
}
