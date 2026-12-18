//! 인텔 e1000(82540EM) 네트워크 카드 드라이버.
//!
//! QEMU가 기본으로 흉내 내는 네트워크 카드예요. 진짜 인텔 카드의 설명서(8254x 개발자 매뉴얼)대로
//! 동작해서, 여기서 익힌 방식이 실제 하드웨어 드라이버와 거의 같아요.
//!
//! 이 카드와 이야기하는 방법은 두 가지예요.
//!   1. 레지스터(MMIO): 카드의 레지스터가 물리 메모리 주소(PCI BAR0)에 보여요. 그 주소를 읽고 쓰면
//!      카드에 명령하는 거예요. (ATA 디스크는 I/O 포트였지만 이 카드는 메모리 주소예요.)
//!   2. DMA와 링(ring): 패킷 내용은 레지스터로 한 바이트씩 주고받지 않아요. 커널이 메모리에
//!      "설명서(descriptor) 표"와 버퍼를 만들어 두고 그 물리 주소를 카드에 알려 주면,
//!      카드가 스스로(DMA) 메모리를 읽고 써요. CPU는 그동안 다른 일을 해요.
//!
//! 링은 칸이 정해진 둥근 줄이에요. 커널과 카드가 "머리(head)"와 "꼬리(tail)" 두 번호로 나눠 써요.
//!
//!   받기 링(RX, 128칸 — 17단계에서 32칸에서 늘렸어요)
//!     - 카드는 head부터 tail 직전까지의 칸에 받은 패킷을 채우고, 채운 칸에 DD(다 됐음) 표시를 해요.
//!     - 커널은 DD가 켜진 칸에서 패킷을 꺼내고, 표시를 지우고, tail을 그 칸으로 옮겨 "다시 써도 돼요"라고 알려요.
//!
//!   보내기 링(TX, 64칸 — 17단계에서 16칸에서 늘렸어요)
//!     - 커널이 tail 칸에 패킷 주소와 길이를 적고 tail을 한 칸 밀면, 카드가 head부터 그 칸까지 보내요.
//!     - 보낸 칸에는 카드가 DD 표시를 해 줘요. 커널은 DD가 켜진 칸만 다시 써요.
//!
//! 인터럽트: 패킷을 받으면 카드가 IRQ(QEMU에서는 보통 11번)를 올려요. 처리 함수는 ICR(인터럽트 원인)
//! 레지스터를 읽어 표시를 지우고, 네트워크 태스크를 깨우기만 해요. 진짜 처리는 그 태스크가 해요.
//!
//! (17단계) 락을 둘로 나눴어요. 보내기 링은 NIC 락(여러 CPU가 동시에 보내요), 받기 링은 NIC_RX 락
//! (net 태스크만 써요). 보내기 링의 꼬리(TDT) 레지스터 쓰기는 가상 기계에서 아주 느린 일이라(QEMU가
//! 그 자리에서 패킷을 내보내요) 락 밖에서 해요: 보내는 쪽은 "여기까지 채웠어요"를 원자 변수에 적고,
//! doorbell()이 한 번에 한 CPU만 그 값을 레지스터에 써요. 그동안 다른 CPU는 기다리지 않고 지나가요.
//! 인터럽트 원인(ICR) 읽기도 락 없이 해요.

use crate::memory::{self, PAGE_SIZE};
use crate::pci::{self, Bar, Device};
use crate::{serial_println, lock::IrqLock};
use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// QEMU의 e1000 = 인텔 82540EM. (82545EM도 같은 방식이라 같이 받아 줘요.)
const INTEL: u16 = 0x8086;
const SUPPORTED: &[u16] = &[0x100e, 0x100f];

// --- 레지스터 위치 (BAR0에서 몇 바이트 떨어져 있는지) ---------------------------
const CTRL: usize = 0x0000; // 장치 제어
const STATUS: usize = 0x0008; // 장치 상태 (비트 1 = 링크 연결됨)
const EERD: usize = 0x0014; // EEPROM 읽기
const ICR: usize = 0x00C0; // 인터럽트 원인. 읽으면 지워져요.
const IMS: usize = 0x00D0; // 인터럽트 켜기(1을 쓴 원인만 켜져요)
const IMC: usize = 0x00D8; // 인터럽트 끄기
const RCTL: usize = 0x0100; // 받기 제어
const TCTL: usize = 0x0400; // 보내기 제어
const TIPG: usize = 0x0410; // 패킷 사이 간격
const RDBAL: usize = 0x2800; // 받기 링 주소(아래 32비트)
const RDBAH: usize = 0x2804; // 받기 링 주소(위 32비트)
const RDLEN: usize = 0x2808; // 받기 링 크기(바이트)
const RDH: usize = 0x2810; // 받기 head
const RDT: usize = 0x2818; // 받기 tail
const TDBAL: usize = 0x3800;
const TDBAH: usize = 0x3804;
const TDLEN: usize = 0x3808;
const TDH: usize = 0x3810;
const TDT: usize = 0x3818;
const MTA: usize = 0x5200; // 멀티캐스트 표 (128칸)
const RAL0: usize = 0x5400; // 받을 MAC 주소(아래 4바이트)
const RAH0: usize = 0x5404; // 받을 MAC 주소(위 2바이트 + "유효" 비트 31)

// --- 레지스터 비트 ----------------------------------------------------------
const CTRL_ASDE: u32 = 1 << 5; // 속도 자동 감지
const CTRL_SLU: u32 = 1 << 6; // 링크 올리기
const CTRL_RST: u32 = 1 << 26; // 카드 초기화(리셋)
const STATUS_LU: u32 = 1 << 1; // 링크가 연결됨

const RCTL_EN: u32 = 1 << 1; // 받기 켜기
const RCTL_BAM: u32 = 1 << 15; // 브로드캐스트(ff:ff:ff:ff:ff:ff) 패킷도 받기. ARP와 DHCP에 꼭 필요해요.
/// (35단계) 멀티캐스트 다 받기: IPv6 이웃 찾기(33:33:..)에 필요해요.
const RCTL_MPE: u32 = 1 << 4;
const RCTL_SECRC: u32 = 1 << 26; // 패킷 끝의 CRC 4바이트는 떼고 주기
// 버퍼 크기 비트(16~17)가 00이면 2048바이트예요. 그래서 따로 켜지 않아요.

const TCTL_EN: u32 = 1 << 1; // 보내기 켜기
const TCTL_PSP: u32 = 1 << 3; // 너무 짧은 패킷은 60바이트까지 0으로 채우기
const TCTL_CT: u32 = 0x0f << 4; // 충돌 재시도 횟수(반이중용, 설명서 권장값)
const TCTL_COLD: u32 = 0x40 << 12; // 충돌 거리(전이중 권장값)

// 인터럽트 원인 비트
pub const ICR_LSC: u32 = 1 << 2; // 링크 상태 바뀜
pub const ICR_RXDMT0: u32 = 1 << 4; // 받기 링의 빈칸이 얼마 안 남음
pub const ICR_RXO: u32 = 1 << 6; // 받기 링이 넘침(패킷을 버림)
pub const ICR_RXT0: u32 = 1 << 7; // 패킷을 받음

// 설명서(descriptor)의 비트
const RX_DD: u8 = 1 << 0; // 카드가 이 칸을 다 채움
const RX_EOP: u8 = 1 << 1; // 패킷의 마지막 조각
const TX_CMD_EOP: u8 = 1 << 0; // 패킷의 마지막 조각
const TX_CMD_IFCS: u8 = 1 << 1; // CRC를 카드가 붙여 줘요
const TX_CMD_RS: u8 = 1 << 3; // 다 보내면 status에 DD를 써 줘요
const TX_DD: u8 = 1 << 0;

const RX_COUNT: usize = 128;
const TX_COUNT: usize = 64;
/// 버퍼 하나 크기. 이더넷 프레임은 길어야 1518바이트라 2048이면 충분해요.
const BUFFER_SIZE: usize = 2048;

/// 받기 설명서 한 칸(16바이트). 모양은 카드가 정한 그대로예요.
#[repr(C)]
#[derive(Clone, Copy)]
struct RxDesc {
    address: u64, // 버퍼의 물리 주소 (커널이 적음)
    length: u16,  // 받은 길이 (카드가 적음)
    checksum: u16,
    status: u8, // DD, EOP (카드가 적음)
    errors: u8,
    special: u16,
}

/// 보내기 설명서 한 칸(16바이트)
#[repr(C)]
#[derive(Clone, Copy)]
struct TxDesc {
    address: u64, // 보낼 데이터의 물리 주소
    length: u16,
    cso: u8,
    command: u8, // EOP, IFCS, RS
    status: u8,  // DD (카드가 적음)
    css: u8,
    special: u16,
}

pub struct E1000 {
    regs: u64,
    pub mac: [u8; 6],
    pub irq: u8,
    tx_ring: *mut TxDesc,
    tx_buffers: [(u64, u64); TX_COUNT],
    tx_next: usize,
    pub tx_packets: u64,
    pub tx_bytes: u64,
    pub tx_dropped: u64,
}

/// (17단계) 받기 링. 보내기와 따로 잠가요.
pub struct RxRing {
    regs: u64,
    rx_ring: *mut RxDesc,
    rx_buffers: [(u64, u64); RX_COUNT],
    rx_next: usize,
    rx_unreleased: usize,
    rx_last: usize,
    pub rx_packets: u64,
    pub rx_bytes: u64,
}

unsafe impl Send for RxRing {}

/// (17단계) 레지스터 주소(락 없이 ICR을 읽고 TDT를 쓰려고 따로 둬요)
static REGS: AtomicU64 = AtomicU64::new(0);
/// 인터럽트 횟수
pub static INTERRUPTS: AtomicU64 = AtomicU64::new(0);
/// 보내기 링: 커널이 여기까지 채웠어요(다음에 TDT에 쓸 값)
static TX_TAIL: AtomicU32 = AtomicU32::new(0);
/// 보내기 링: 카드에 마지막으로 알린 TDT 값
static TX_RUNG: AtomicU32 = AtomicU32::new(0);
/// 지금 누가 TDT를 쓰는 중인가요?
static DOORBELL_BUSY: AtomicBool = AtomicBool::new(false);
/// TDT를 실제로 쓴 횟수(lockstat에 보여요)
pub static DOORBELLS: AtomicU64 = AtomicU64::new(0);
/// lockstat용 패킷 수 (lockstat reset으로 0이 됨)
static STAT_TX: AtomicU64 = AtomicU64::new(0);
static STAT_RX: AtomicU64 = AtomicU64::new(0);
static STAT_IRQ_BASE: AtomicU64 = AtomicU64::new(0);
static STAT_BELL_BASE: AtomicU64 = AtomicU64::new(0);

pub fn reset_stats() {
    STAT_TX.store(0, Ordering::Relaxed);
    STAT_RX.store(0, Ordering::Relaxed);
    STAT_IRQ_BASE.store(INTERRUPTS.load(Ordering::Relaxed), Ordering::Relaxed);
    STAT_BELL_BASE.store(DOORBELLS.load(Ordering::Relaxed), Ordering::Relaxed);
}

/// (인터럽트, 도어벨, 보낸 패킷, 받은 패킷) — 마지막 reset 이후
pub fn stats() -> (u64, u64, u64, u64) {
    (
        INTERRUPTS.load(Ordering::Relaxed) - STAT_IRQ_BASE.load(Ordering::Relaxed),
        DOORBELLS.load(Ordering::Relaxed) - STAT_BELL_BASE.load(Ordering::Relaxed),
        STAT_TX.load(Ordering::Relaxed),
        STAT_RX.load(Ordering::Relaxed),
    )
}

unsafe impl Send for E1000 {}

/// 카드는 하나만 다뤄요.
pub static NIC_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("nic-tx", crate::lock::rank::NIC);
pub static NIC: IrqLock<Option<E1000>> = IrqLock::named(&NIC_CLASS, None);
pub static NIC_RX_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("nic-rx", crate::lock::rank::NIC_RX);
pub static NIC_RX: IrqLock<Option<RxRing>> = IrqLock::named(&NIC_RX_CLASS, None);

fn mmio_read(reg: usize) -> u32 {
    let base = REGS.load(Ordering::Relaxed);
    if base == 0 {
        return 0;
    }
    unsafe { read_volatile((base + reg as u64) as *const u32) }
}

fn mmio_write(reg: usize, value: u32) {
    let base = REGS.load(Ordering::Relaxed);
    if base != 0 {
        unsafe { write_volatile((base + reg as u64) as *mut u32, value) }
    }
}

/// (17단계) 인터럽트 원인 읽기(읽으면 카드가 인터럽트 선을 내려요). 락이 필요 없어요.
pub fn take_interrupt_cause() -> u32 {
    INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    mmio_read(ICR)
}

/// (17단계) 채워 둔 보내기 칸을 카드에 알려요(TDT 쓰기). 어떤 락도 쥐지 않고 불러도 돼요.
/// 한 번에 한 CPU만 써요. 이미 누가 쓰는 중이면 그냥 돌아가요: 그 CPU가 쓰고 나서 꼬리가 더 밀렸는지
/// 다시 보고 한 번 더 써 줘요. 그래서 알림을 잃지 않고, 기다리는 CPU도 없어요.
pub fn doorbell() {
    loop {
        if TX_TAIL.load(Ordering::SeqCst) == TX_RUNG.load(Ordering::SeqCst) {
            return;
        }
        if DOORBELL_BUSY.swap(true, Ordering::SeqCst) {
            return;
        }
        let tail = TX_TAIL.load(Ordering::SeqCst);
        if tail != TX_RUNG.load(Ordering::SeqCst) {
            mmio_write(TDT, tail);
            TX_RUNG.store(tail, Ordering::SeqCst);
            DOORBELLS.fetch_add(1, Ordering::Relaxed);
        }
        DOORBELL_BUSY.store(false, Ordering::SeqCst);
    }
}

/// 카드에 아직 알리지 않은 보내기 칸 수
fn tx_unrung() -> usize {
    (TX_TAIL.load(Ordering::SeqCst) as usize + TX_COUNT - TX_RUNG.load(Ordering::SeqCst) as usize) % TX_COUNT
}

/// 카드를 켜지 못한 까닭(부팅 화면에 Debug 모양으로 찍어요)
#[derive(Debug)]
#[allow(dead_code)] // Map의 글자는 Debug로만 읽어요.
pub enum InitError {
    NotFound,
    NoMemoryBar,
    Map(&'static str),
    NoMemory,
}

impl E1000 {
    fn read(&self, reg: usize) -> u32 {
        unsafe { read_volatile((self.regs + reg as u64) as *const u32) }
    }

    fn write(&self, reg: usize, value: u32) {
        // volatile: 컴파일러가 "같은 곳에 두 번 쓰네, 하나는 빼자" 같은 최적화를 못 하게 해요.
        // 장치 레지스터는 쓰는 것 자체가 명령이라 하나도 빠지면 안 돼요.
        unsafe { write_volatile((self.regs + reg as u64) as *mut u32, value) }
    }

    pub fn link_up(&self) -> bool {
        self.read(STATUS) & STATUS_LU != 0
    }

    /// EEPROM에서 16비트 한 칸을 읽어요. MAC 주소가 0~2번 칸에 들어 있어요.
    fn eeprom_read(&self, word: u32) -> Option<u16> {
        self.write(EERD, (word << 8) | 1); // 비트 0 = 시작
        for _ in 0..100_000 {
            let value = self.read(EERD);
            if value & (1 << 4) != 0 {
                // 비트 4 = 다 읽었음. 값은 위쪽 16비트에 있어요.
                return Some((value >> 16) as u16);
            }
        }
        None
    }

    /// 이더넷 프레임 하나를 보내요. 보내기 링이 꽉 찼으면 버려요(false).
    /// (17단계) 칸을 채우고 꼬리 값을 TX_TAIL에 적기만 해요. 카드에 알리기(TDT)는 락을 놓은 뒤
    /// doorbell()이 해요. 돌려주는 두 번째 값이 참이면 알리지 않은 칸이 많이 쌓였으니 곧 알려야 해요.
    pub fn transmit(&mut self, frame: &[u8]) -> (bool, bool) {
        if frame.len() > BUFFER_SIZE {
            self.tx_dropped += 1;
            return (false, false);
        }
        let i = self.tx_next;
        let desc = unsafe { read_volatile(self.tx_ring.add(i)) };
        // 한 번이라도 쓴 칸인데 아직 DD가 없다 = 카드가 아직 못 보냈어요. 링이 꽉 찼어요.
        if desc.command != 0 && desc.status & TX_DD == 0 {
            self.tx_dropped += 1;
            return (false, true);
        }
        let (physical, virt) = self.tx_buffers[i];
        unsafe {
            core::ptr::copy_nonoverlapping(frame.as_ptr(), virt as *mut u8, frame.len());
            write_volatile(
                self.tx_ring.add(i),
                TxDesc {
                    address: physical,
                    length: frame.len() as u16,
                    cso: 0,
                    command: TX_CMD_EOP | TX_CMD_IFCS | TX_CMD_RS,
                    status: 0,
                    css: 0,
                    special: 0,
                },
            );
        }
        self.tx_next = (i + 1) % TX_COUNT;
        TX_TAIL.store(self.tx_next as u32, Ordering::SeqCst);
        self.tx_packets += 1;
        STAT_TX.fetch_add(1, Ordering::Relaxed);
        self.tx_bytes += frame.len() as u64;
        (true, tx_unrung() >= TX_COUNT / 4)
    }
}

impl RxRing {
    fn write(&self, reg: usize, value: u32) {
        unsafe { write_volatile((self.regs + reg as u64) as *mut u32, value) }
    }

    /// 받은 패킷이 있으면 하나 꺼내요(복사본). 없으면 None. 오류 난 칸은 빈 Vec로 돌려줘요.
    fn receive(&mut self) -> Option<Vec<u8>> {
        let i = self.rx_next;
        let desc = unsafe { read_volatile(self.rx_ring.add(i)) };
        if desc.status & RX_DD == 0 {
            return None;
        }
        let mut packet = Vec::new();
        if desc.status & RX_EOP != 0 && desc.errors == 0 {
            let len = (desc.length as usize).min(BUFFER_SIZE);
            let data = unsafe { core::slice::from_raw_parts(self.rx_buffers[i].1 as *const u8, len) };
            packet.extend_from_slice(data);
            self.rx_packets += 1;
            STAT_RX.fetch_add(1, Ordering::Relaxed);
            self.rx_bytes += len as u64;
        }
        unsafe {
            let d = self.rx_ring.add(i);
            write_volatile(&raw mut (*d).status, 0);
        }
        self.rx_last = i;
        self.rx_unreleased += 1;
        if self.rx_unreleased >= RX_COUNT / 4 {
            self.rx_release();
        }
        self.rx_next = (i + 1) % RX_COUNT;
        Some(packet)
    }

    /// (17단계) 받은 패킷을 max개까지 한 번에 꺼내요(락을 한 번만 잡게). 다 읽은 칸은 카드에 돌려줘요.
    pub fn receive_batch(&mut self, max: usize) -> Vec<Vec<u8>> {
        let mut v = Vec::new();
        while v.len() < max {
            match self.receive() {
                Some(p) => v.push(p),
                None => break,
            }
        }
        self.rx_release();
        v
    }

    /// (16단계) 다 읽은 받기 칸을 카드에 돌려줘요(RDT 한 번).
    pub fn rx_release(&mut self) {
        if self.rx_unreleased > 0 {
            self.write(RDT, self.rx_last as u32);
            self.rx_unreleased = 0;
        }
    }

    /// 받을 패킷이 있나요? (태스크가 잠들기 전에 확인해요)
    pub fn has_packet(&self) -> bool {
        let desc = unsafe { read_volatile(self.rx_ring.add(self.rx_next)) };
        desc.status & RX_DD != 0
    }
}

fn dma_frame() -> Option<(u64, u64)> {
    let physical = memory::alloc_zeroed_frame()?;
    Some((physical, memory::phys_to_virt(physical)))
}

/// PCI 버스에서 e1000을 찾아 초기화하고 NIC에 넣어요.
pub fn init(devices: &[Device]) -> Result<(), InitError> {
    let dev = *devices
        .iter()
        .find(|d| d.vendor == INTEL && SUPPORTED.contains(&d.device))
        .ok_or(InitError::NotFound)?;

    // 1. PCI 설정: 메모리 BAR를 켜고, 버스 마스터(DMA)를 허락하고, 인터럽트를 막지 않게 해요.
    let command = (dev.command() | pci::CMD_MEMORY_SPACE | pci::CMD_BUS_MASTER) & !pci::CMD_INTERRUPT_DISABLE;
    dev.set_command(command);
    let Bar::Memory(mmio_physical) = dev.bar(0) else { return Err(InitError::NoMemoryBar) };
    let size = dev.bar_size(0).max(PAGE_SIZE);
    let regs = memory::map_mmio(mmio_physical, size).map_err(InitError::Map)?;
    serial_println!("[e1000] {:02x}:{:02x}.{} BAR0={:#x} ({} KiB) -> {:#x}, IRQ {}",
        dev.bus, dev.slot, dev.function, mmio_physical, size / 1024, regs, dev.irq);

    // 2. 링과 버퍼를 만들 메모리. 링 하나는 프레임 하나에 들어가요(32칸 x 16바이트 = 512바이트).
    //    버퍼는 2048바이트라 프레임 하나에 두 개씩 넣어요.
    let (rx_ring_phys, rx_ring_virt) = dma_frame().ok_or(InitError::NoMemory)?;
    let (tx_ring_phys, tx_ring_virt) = dma_frame().ok_or(InitError::NoMemory)?;
    let mut rx_buffers = [(0u64, 0u64); RX_COUNT];
    let mut tx_buffers = [(0u64, 0u64); TX_COUNT];
    for pair in rx_buffers.chunks_mut(2).chain(tx_buffers.chunks_mut(2)) {
        let (phys, virt) = dma_frame().ok_or(InitError::NoMemory)?;
        for (k, slot) in pair.iter_mut().enumerate() {
            *slot = (phys + (k * BUFFER_SIZE) as u64, virt + (k * BUFFER_SIZE) as u64);
        }
    }

    let mut nic = E1000 {
        regs,
        mac: [0; 6],
        irq: dev.irq,
        tx_ring: tx_ring_virt as *mut TxDesc,
        tx_buffers,
        tx_next: 0,
        tx_packets: 0,
        tx_bytes: 0,
        tx_dropped: 0,
    };
    let rx = RxRing {
        regs,
        rx_ring: rx_ring_virt as *mut RxDesc,
        rx_buffers,
        rx_next: 0,
        rx_unreleased: 0,
        rx_last: 0,
        rx_packets: 0,
        rx_bytes: 0,
    };

    // 3. 카드 리셋. 인터럽트를 모두 끄고, 리셋 비트를 쓰고, 비트가 저절로 내려갈 때까지 기다려요.
    nic.write(IMC, 0xffff_ffff);
    nic.write(CTRL, nic.read(CTRL) | CTRL_RST);
    for _ in 0..1_000_000 {
        if nic.read(CTRL) & CTRL_RST == 0 {
            break;
        }
    }
    nic.write(IMC, 0xffff_ffff);
    let _ = nic.read(ICR); // 리셋 전에 쌓인 원인을 지워요.

    // 4. MAC 주소: EEPROM의 0~2번 칸(16비트씩, 작은 쪽 바이트가 먼저).
    //    EEPROM을 못 읽으면 리셋 뒤 RAL0/RAH0에 들어 있는 값을 써요.
    match (nic.eeprom_read(0), nic.eeprom_read(1), nic.eeprom_read(2)) {
        (Some(a), Some(b), Some(c)) => {
            for (i, word) in [a, b, c].iter().enumerate() {
                nic.mac[i * 2] = *word as u8;
                nic.mac[i * 2 + 1] = (*word >> 8) as u8;
            }
        }
        _ => {
            let low = nic.read(RAL0);
            let high = nic.read(RAH0);
            nic.mac = [low as u8, (low >> 8) as u8, (low >> 16) as u8, (low >> 24) as u8, high as u8, (high >> 8) as u8];
        }
    }
    // 카드에게 "이 MAC으로 온 패킷만 받아요"라고 알려요(RAH의 비트 31 = 이 칸이 유효함).
    let m = nic.mac;
    nic.write(RAL0, u32::from_le_bytes([m[0], m[1], m[2], m[3]]));
    nic.write(RAH0, u16::from_le_bytes([m[4], m[5]]) as u32 | (1 << 31));
    for i in 0..128 {
        nic.write(MTA + i * 4, 0); // 멀티캐스트는 받지 않아요.
    }

    // 5. 링크 올리기
    nic.write(CTRL, (nic.read(CTRL) | CTRL_SLU | CTRL_ASDE) & !CTRL_RST);

    // 6. 받기 링: 칸마다 버퍼 주소를 적고, 링 주소와 크기를 알려 줘요.
    //    head = 0, tail = 마지막 칸: "0번부터 30번까지 채워도 돼요". (tail 칸은 비워 두는 약속이라
    //    한 칸은 늘 놀아요. 그래야 head == tail이 "빈 링"이라는 뜻으로 헷갈리지 않아요.)
    for i in 0..RX_COUNT {
        unsafe {
            write_volatile(
                rx.rx_ring.add(i),
                RxDesc { address: rx.rx_buffers[i].0, length: 0, checksum: 0, status: 0, errors: 0, special: 0 },
            );
        }
    }
    nic.write(RDBAL, rx_ring_phys as u32);
    nic.write(RDBAH, (rx_ring_phys >> 32) as u32);
    nic.write(RDLEN, (RX_COUNT * 16) as u32);
    nic.write(RDH, 0);
    nic.write(RDT, (RX_COUNT - 1) as u32);
    nic.write(RCTL, RCTL_EN | RCTL_BAM | RCTL_MPE | RCTL_SECRC);

    // 7. 보내기 링: 처음에는 모두 비어 있어요(head = tail = 0).
    nic.write(TDBAL, tx_ring_phys as u32);
    nic.write(TDBAH, (tx_ring_phys >> 32) as u32);
    nic.write(TDLEN, (TX_COUNT * 16) as u32);
    nic.write(TDH, 0);
    nic.write(TDT, 0);
    nic.write(TCTL, TCTL_EN | TCTL_PSP | TCTL_CT | TCTL_COLD);
    // 패킷 사이 간격: 설명서가 구리선 연결에 권하는 값(10, 8, 6)이에요.
    nic.write(TIPG, 10 | (8 << 10) | (6 << 20));

    // 8. 인터럽트: 받음, 받기 링이 거의 참, 넘침, 링크 바뀜만 켜요.
    //    보내기 완료(TXDW)는 켜지 않아요. 보낼 때 DD 표시만 보면 되거든요.
    nic.write(IMS, ICR_RXT0 | ICR_RXDMT0 | ICR_RXO | ICR_LSC);
    let _ = nic.read(ICR);

    REGS.store(regs, Ordering::SeqCst);
    *NIC_RX.lock() = Some(rx);
    *NIC.lock() = Some(nic);
    Ok(())
}
