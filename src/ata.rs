//! ATA(IDE) 디스크 드라이버: PIO 방식으로 섹터(512바이트)를 읽고 써요.
//!
//! 왜 ATA PIO인가요?
//!   - QEMU의 기본 PC(i440FX)에는 IDE 컨트롤러가 처음부터 들어 있어요. `-drive ...,index=1`만 주면
//!     디스크가 하나 더 붙어요. PCI 장치를 찾거나 설정할 필요가 없어요.
//!   - I/O 포트 8개와 2개만 다루면 돼요. 명령을 보내고, 상태 레지스터를 보며 기다리고,
//!     데이터 포트로 16비트씩 256번 주고받으면 섹터 하나예요.
//!   - 대신 느려요. CPU가 바이트를 하나하나 옮기고(PIO = Programmed I/O), 끝날 때까지 상태를
//!     계속 들여다봐요(폴링). 진짜 OS는 DMA나 virtio-blk로 장치가 메모리에 직접 쓰게 하고,
//!     끝나면 인터럽트로 알려 받아요. README의 "한계"를 보세요.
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
//! 주소는 28비트 LBA(Logical Block Address)를 써요: 섹터 번호 0, 1, 2 ... 로 부르는 방식이에요.
//! 28비트면 2^28 * 512 = 128 GiB까지 돼요. 우리 디스크(몇 MiB)에는 넉넉해요.

use crate::port::{inb, inw, outb, outw};
use alloc::string::String;

pub const SECTOR_SIZE: usize = 512;

// 상태 레지스터 비트
const STATUS_ERR: u8 = 1 << 0; // 직전 명령이 실패했어요. 오류 레지스터에 이유가 있어요.
const STATUS_DRQ: u8 = 1 << 3; // 데이터를 주고받을 준비가 됐어요(Data ReQuest).
const STATUS_DF: u8 = 1 << 5; // 장치 고장(Device Fault)
const STATUS_BSY: u8 = 1 << 7; // 바빠요. 이 비트가 켜져 있으면 다른 비트는 믿으면 안 돼요.

// 명령
const CMD_READ_SECTORS: u8 = 0x20;
const CMD_WRITE_SECTORS: u8 = 0x30;
const CMD_CACHE_FLUSH: u8 = 0xE7;
const CMD_IDENTIFY: u8 = 0xEC;

/// 장치 제어 레지스터의 nIEN 비트: 1이면 디스크가 인터럽트(IRQ 14/15)를 보내지 않아요.
/// 우리는 폴링으로 기다리니 인터럽트가 필요 없어요.
const CONTROL_NO_INTERRUPTS: u8 = 1 << 1;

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
}

impl AtaDisk {
    /// 버스와 위치를 골라 디스크가 있는지 묻고(IDENTIFY), 있으면 정보를 채워 돌려줘요.
    pub fn probe(bus: Bus, slave: bool) -> Result<AtaDisk, AtaError> {
        let (base, ctrl) = match bus {
            Bus::Primary => (0x1F0, 0x3F6),
            Bus::Secondary => (0x170, 0x376),
        };
        let mut disk = AtaDisk { base, ctrl, slave, sectors: 0, model: String::new() };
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

    pub fn size_bytes(&self) -> u64 {
        self.sectors as u64 * SECTOR_SIZE as u64
    }

    /// lba부터 연속된 섹터를 buf 크기만큼(512바이트의 배수, 최대 255개) 읽어요.
    /// 명령 한 번에 여러 섹터를 받으면, 섹터마다 명령을 보내는 것보다 훨씬 빨라요.
    pub fn read_sectors(&self, lba: u32, buf: &mut [u8]) -> Result<(), AtaError> {
        let count = self.sector_count(lba, buf.len())?;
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
