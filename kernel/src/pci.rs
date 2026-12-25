//! PCI 버스 훑기: 컴퓨터에 꽂힌 장치(네트워크 카드 같은)를 찾아요.
//!
//! 키보드나 디스크(ATA)는 "옛날부터 정해진 포트 번호"에 있어서 그냥 그 포트를 쓰면 됐어요.
//! 네트워크 카드는 달라요. PCI 버스에 꽂히는 장치라서, 어느 자리에 꽂혔는지, 레지스터가
//! 메모리 어디에 보이는지, 몇 번 IRQ를 쓰는지가 컴퓨터마다 달라요. 그래서 먼저 버스를 훑어서
//! 장치를 찾고, 그 장치의 "설정 공간(configuration space)"을 읽어서 알아내야 해요.
//!
//! 설정 공간 읽는 법 (옛날 방식, "구성 메커니즘 1번"):
//!   1. 0xCF8 포트에 "어느 장치의 몇 번째 칸을 볼지"를 32비트 주소로 써요.
//!        비트 31: 켜야 함(enable)  | 23~16: 버스 | 15~11: 장치 | 10~8: 기능 | 7~2: 칸(4바이트 단위)
//!   2. 0xCFC 포트에서 32비트를 읽으면(또는 쓰면) 그 칸의 값이에요.
//!
//! 설정 공간 앞부분(모든 장치가 같은 모양)
//!   0x00: 제조사 번호(vendor, 16비트) | 장치 번호(device, 16비트)
//!   0x04: 명령(command, 16비트)       | 상태(status)
//!   0x08: 개정 | 프로그래밍 인터페이스 | 하위 분류(subclass) | 분류(class)
//!   0x0C: ... | 헤더 종류(header type, 비트 7이 켜져 있으면 기능이 여러 개)
//!   0x10~0x24: BAR 0~5 (장치 레지스터가 보이는 주소)
//!   0x3C: 인터럽트 선(IRQ 번호, 펌웨어가 정해 둬요)

use crate::port::{inl, outl};
use alloc::vec::Vec;

const CONFIG_ADDRESS: u16 = 0xCF8;
const CONFIG_DATA: u16 = 0xCFC;

/// 명령 레지스터 비트
pub const CMD_IO_SPACE: u16 = 1 << 0; // I/O 포트 BAR를 쓰게 함
pub const CMD_MEMORY_SPACE: u16 = 1 << 1; // 메모리(MMIO) BAR를 쓰게 함
pub const CMD_BUS_MASTER: u16 = 1 << 2; // 장치가 스스로 메모리를 읽고 쓰게(DMA) 함
pub const CMD_INTERRUPT_DISABLE: u16 = 1 << 10; // 1이면 장치가 인터럽트를 못 보냄

/// 찾은 장치 하나.
#[derive(Clone, Copy, Debug)]
pub struct Device {
    pub bus: u8,
    pub slot: u8,
    pub function: u8,
    pub vendor: u16,
    pub device: u16,
    pub class: u8,
    pub subclass: u8,
    pub irq: u8,
}

impl Device {
    pub fn read32(&self, offset: u8) -> u32 {
        read32(self.bus, self.slot, self.function, offset)
    }

    pub fn write32(&self, offset: u8, value: u32) {
        write32(self.bus, self.slot, self.function, offset, value)
    }

    pub fn command(&self) -> u16 {
        self.read32(0x04) as u16
    }

    /// 명령 레지스터를 바꿔요. 같은 32비트 칸의 위쪽 16비트(상태)는 "1을 쓰면 지워지는" 비트라서
    /// 0을 써서 건드리지 않아요.
    pub fn set_command(&self, value: u16) {
        self.write32(0x04, value as u32);
    }

    /// BAR(Base Address Register) n번이 가리키는 주소.
    /// 비트 0이 0이면 메모리 주소(MMIO), 1이면 I/O 포트예요. 아래 몇 비트는 종류 표시라서 지워요.
    /// 64비트 메모리 BAR(비트 2~1 = 10)라면 다음 BAR가 위쪽 32비트예요.
    pub fn bar(&self, n: u8) -> Bar {
        let offset = 0x10 + n * 4;
        let low = self.read32(offset);
        if low & 1 == 1 {
            return Bar::Io((low & !0b11) as u16);
        }
        let mut address = (low & !0b1111) as u64;
        if (low >> 1) & 0b11 == 0b10 {
            address |= (self.read32(offset + 4) as u64) << 32;
        }
        Bar::Memory(address)
    }

    /// 이 BAR가 차지하는 크기. 모든 비트를 1로 써 보고 다시 읽으면, 장치가 "고정된 0"으로 남겨 둔
    /// 아래쪽 비트 수로 크기를 알 수 있어요(크기 64 KiB면 아래 16비트가 0으로 돌아와요).
    /// 읽은 뒤에는 원래 값을 되돌려 놔요.
    pub fn bar_size(&self, n: u8) -> u64 {
        let offset = 0x10 + n * 4;
        let original = self.read32(offset);
        self.write32(offset, 0xffff_ffff);
        let probed = self.read32(offset);
        self.write32(offset, original);
        let mask = if original & 1 == 1 { probed & !0b11 } else { probed & !0b1111 };
        (!mask).wrapping_add(1) as u64
    }

    /// 사람이 읽을 수 있는 분류 이름(lspci용)
    pub fn class_name(&self) -> &'static str {
        match (self.class, self.subclass) {
            (0x01, 0x01) => "IDE controller",
            (0x01, _) => "storage",
            (0x02, 0x00) => "Ethernet controller",
            (0x02, _) => "network",
            (0x03, _) => "display (VGA)",
            (0x06, 0x00) => "host bridge",
            (0x06, 0x01) => "ISA bridge",
            (0x06, 0x80) => "bridge (other)",
            (0x06, _) => "bridge",
            (0x0c, 0x03) => "USB controller",
            _ => "other",
        }
    }
}

#[derive(Clone, Copy, Debug)]
#[allow(dead_code)] // I/O 포트 BAR는 e1000에서는 안 써요.
pub enum Bar {
    Memory(u64),
    Io(u16),
}

fn address(bus: u8, slot: u8, function: u8, offset: u8) -> u32 {
    (1 << 31) | ((bus as u32) << 16) | ((slot as u32) << 11) | ((function as u32) << 8) | (offset as u32 & 0xfc)
}

pub fn read32(bus: u8, slot: u8, function: u8, offset: u8) -> u32 {
    // 주소 쓰기와 데이터 읽기 사이에 다른 코드가 끼어들면 엉뚱한 칸을 읽으니 인터럽트를 꺼요.
    crate::interrupts::without_interrupts(|| unsafe {
        outl(CONFIG_ADDRESS, address(bus, slot, function, offset));
        inl(CONFIG_DATA)
    })
}

pub fn write32(bus: u8, slot: u8, function: u8, offset: u8, value: u32) {
    crate::interrupts::without_interrupts(|| unsafe {
        outl(CONFIG_ADDRESS, address(bus, slot, function, offset));
        outl(CONFIG_DATA, value);
    })
}

/// 모든 버스, 모든 자리, 모든 기능을 훑어 장치 목록을 만들어요.
/// 없는 자리는 제조사 번호가 0xFFFF로 읽혀요. 256 x 32 x 8 = 6만5천 번이지만 금방 끝나요.
pub fn scan() -> Vec<Device> {
    let mut found = Vec::new();
    for bus in 0..=255u8 {
        for slot in 0..32u8 {
            let header = read32(bus, slot, 0, 0x0C);
            if read32(bus, slot, 0, 0x00) as u16 == 0xffff {
                continue;
            }
            // 헤더 종류의 비트 7: 기능(function)이 여러 개인 장치. 아니면 0번 기능만 봐요.
            let functions = if (header >> 16) & 0x80 != 0 { 8 } else { 1 };
            for function in 0..functions {
                let id = read32(bus, slot, function, 0x00);
                if id as u16 == 0xffff {
                    continue;
                }
                let class = read32(bus, slot, function, 0x08);
                let irq = read32(bus, slot, function, 0x3C) as u8;
                found.push(Device {
                    bus,
                    slot,
                    function,
                    vendor: id as u16,
                    device: (id >> 16) as u16,
                    class: (class >> 24) as u8,
                    subclass: (class >> 16) as u8,
                    irq,
                });
                let d = found.last().unwrap();
                crate::serial_println!("[pci] {:02x}:{:02x}.{} {:04x}:{:04x} {}", bus, slot, function, d.vendor, d.device, d.class_name());
            }
        }
    }
    found
}

/// 부팅 때 훑은 목록을 기억해 둬요(lspci가 보여 줘요).
pub static DEVICES: crate::lock::IrqLock<Vec<Device>> = crate::lock::IrqLock::new(Vec::new());
