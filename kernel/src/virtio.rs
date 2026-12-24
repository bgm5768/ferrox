//! (18단계) virtio: 가상 기계를 위해 만든 장치 규격
//!
//! e1000은 "진짜 인텔 카드"를 흉내 내요. 그래서 QEMU는 진짜 카드의 레지스터 하나하나를 흉내 내야 하고,
//! 커널이 레지스터를 읽거나 쓸 때마다 가상 기계 밖(QEMU)으로 빠져나가요. virtio는 처음부터 가상 기계용으로
//! 만든 규격이에요. 커널과 장치가 **메모리에 둔 줄(virtqueue)** 로 이야기해서, 빠져나가는 일이 아주 적어요.
//!
//! 이 파일은 virtio 장치 공통 부분이에요(네트워크 카드는 virtio_net.rs).
//!   1. PCI "현대식(modern, virtio 1.x)" 연결: 설정 공간의 capability 목록에서 네 가지 구역을 찾아요.
//!        COMMON(공통 설정: 기능 고르기, 줄 만들기), NOTIFY(장치 두드리기), ISR, DEVICE(장치마다 다른 설정, 예: MAC)
//!      각 구역은 어느 BAR의 몇 바이트째에 있는지가 적혀 있어요.
//!   2. MSI-X: 장치가 인터럽트를 "로컬 APIC 주소에 값 쓰기"로 보내요. 옛 PIC을 거치지 않고, 줄마다 다른
//!      번호로, **원하는 CPU에게 바로** 보낼 수 있어요. 받기 줄마다 다른 CPU로 보내는 데 써요.
//!   3. split virtqueue: 설명서 표(desc) + 커널이 채우는 avail 링 + 장치가 채우는 used 링.
//!      EVENT_IDX 기능으로 "언제 두드려 줄지, 언제 인터럽트를 보낼지"를 서로 알려서 두드리기와 인터럽트를 줄여요.
//!
//! 옛 방식(legacy, I/O 포트 BAR0)은 쓰지 않아요. QEMU의 virtio-net-pci는 기본으로 두 방식을 함께 내놓아서
//! 현대식만으로 충분해요. 현대식 구역을 못 찾으면 이 카드는 쓰지 않고 e1000을 찾아요.

use crate::memory;
use crate::pci::{Bar, Device};
use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

/// 완전한 메모리 장벽(mfence). 컴파일러도 앞뒤 메모리 접근을 넘겨 옮기지 못해요(asm에 nomem이 없어서).
/// "내가 쓴 값을 장치가 보기 전에 장치가 쓴 값을 읽는" 일을 막아요(EVENT_IDX에 꼭 필요).
#[inline(always)]
fn full_barrier() {
    unsafe { core::arch::asm!("mfence", options(nostack, preserves_flags)) };
}

pub const VENDOR: u16 = 0x1af4;

// 공통 설정 구역(COMMON)의 칸
const DEVICE_FEATURE_SELECT: u64 = 0x00;
const DEVICE_FEATURE: u64 = 0x04;
const DRIVER_FEATURE_SELECT: u64 = 0x08;
const DRIVER_FEATURE: u64 = 0x0c;
const MSIX_CONFIG: u64 = 0x10;
const NUM_QUEUES: u64 = 0x12;
const DEVICE_STATUS: u64 = 0x14;
const QUEUE_SELECT: u64 = 0x16;
const QUEUE_SIZE: u64 = 0x18;
const QUEUE_MSIX_VECTOR: u64 = 0x1a;
const QUEUE_ENABLE: u64 = 0x1c;
const QUEUE_NOTIFY_OFF: u64 = 0x1e;
const QUEUE_DESC: u64 = 0x20;
const QUEUE_DRIVER: u64 = 0x28;
const QUEUE_DEVICE: u64 = 0x30;

// (23단계) virtio-mmio(버전 2) 레지스터 칸. 모두 32비트로 읽고 써요.
const MMIO_MAGIC: u64 = 0x000; // "virt"
const MMIO_VERSION: u64 = 0x004;
const MMIO_DEVICE_ID: u64 = 0x008;
const MMIO_DEVICE_FEATURES: u64 = 0x010;
const MMIO_DEVICE_FEATURES_SEL: u64 = 0x014;
const MMIO_DRIVER_FEATURES: u64 = 0x020;
const MMIO_DRIVER_FEATURES_SEL: u64 = 0x024;
const MMIO_QUEUE_SEL: u64 = 0x030;
const MMIO_QUEUE_NUM_MAX: u64 = 0x034;
const MMIO_QUEUE_NUM: u64 = 0x038;
const MMIO_QUEUE_READY: u64 = 0x044;
const MMIO_QUEUE_NOTIFY: u64 = 0x050;
const MMIO_INTERRUPT_STATUS: u64 = 0x060;
const MMIO_INTERRUPT_ACK: u64 = 0x064;
const MMIO_STATUS: u64 = 0x070;
const MMIO_QUEUE_DESC_LOW: u64 = 0x080;
const MMIO_QUEUE_DRIVER_LOW: u64 = 0x090;
const MMIO_QUEUE_DEVICE_LOW: u64 = 0x0a0;
const MMIO_CONFIG: u64 = 0x100;

/// (23단계) 커널 명령줄의 `virtio_mmio.device=<크기>@<주소>:<IRQ>` 하나.
/// Firecracker와 QEMU microvm은 virtio 장치를 PCI 대신 이렇게 알려 줘요(리눅스와 같은 형식).
/// 크기는 512, 4K, 0x200처럼 와요. 주소는 0x로 시작해요.
#[derive(Clone, Copy, Debug)]
pub struct MmioDevice {
    pub phys: u64,
    pub size: u64,
    pub irq: u8,
}

fn parse_num(s: &str) -> Option<u64> {
    let (digits, mult) = match s.as_bytes().last()? {
        b'K' | b'k' => (&s[..s.len() - 1], 1024),
        b'M' | b'm' => (&s[..s.len() - 1], 1024 * 1024),
        _ => (s, 1),
    };
    let v = if let Some(hex) = digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()?
    } else {
        digits.parse::<u64>().ok()?
    };
    v.checked_mul(mult)
}

/// 명령줄에서 virtio-mmio 장치들을 찾아요.
pub fn mmio_devices(cmdline: &str) -> Vec<MmioDevice> {
    let mut out = Vec::new();
    for word in cmdline.split_ascii_whitespace() {
        let Some(spec) = word.strip_prefix("virtio_mmio.device=") else { continue };
        let Some((size, rest)) = spec.split_once('@') else { continue };
        // <주소>:<IRQ>[:<장치 번호>]
        let mut parts = rest.split(':');
        let (Some(addr), Some(irq)) = (parts.next(), parts.next()) else { continue };
        if let (Some(size), Some(phys), Some(irq)) = (parse_num(size), parse_num(addr), parse_num(irq)) {
            if size > 0 && irq < 256 {
                out.push(MmioDevice { phys, size, irq: irq as u8 });
            }
        }
    }
    out
}

// 장치 상태 비트
pub const STATUS_ACKNOWLEDGE: u8 = 1;
pub const STATUS_DRIVER: u8 = 2;
pub const STATUS_DRIVER_OK: u8 = 4;
pub const STATUS_FEATURES_OK: u8 = 8;
pub const STATUS_FAILED: u8 = 0x80;

/// 모든 virtio 장치 공통 기능 비트
pub const F_RING_EVENT_IDX: u64 = 1 << 29;
pub const F_VERSION_1: u64 = 1 << 32;

/// "인터럽트 없음" (MSI-X 칸 번호 자리에 써요)
pub const NO_VECTOR: u16 = 0xffff;

// 설명서(desc) 표시
pub const DESC_NEXT: u16 = 1;
pub const DESC_WRITE: u16 = 2;

#[derive(Debug)]
#[allow(dead_code)] // 글자는 Debug로만 읽어요.
pub enum Error {
    NoCapability(&'static str),
    Map(&'static str),
    Features,
    NoMemory,
    Queue(&'static str),
}

/// virtio 장치 하나와 이야기하는 통로.
/// (23단계) PCI(현대식)와 MMIO(virtio-mmio 버전 2, Firecracker·QEMU microvm) 두 가지예요. mmio가 0이 아니면 MMIO예요.
pub struct Transport {
    pub dev: Option<Device>,
    /// (23단계) virtio-mmio 레지스터가 매핑된 가상 주소(PCI면 0)
    mmio: u64,
    common: u64,
    notify: u64,
    notify_mult: u32,
    pub device_cfg: u64,
    msix_cap: u8,
    pub msix_table: u64,
    pub msix_count: u16,
}

unsafe impl Send for Transport {}
unsafe impl Sync for Transport {}

fn r8(a: u64) -> u8 {
    unsafe { read_volatile(a as *const u8) }
}
fn r16(a: u64) -> u16 {
    unsafe { read_volatile(a as *const u16) }
}
fn r32(a: u64) -> u32 {
    unsafe { read_volatile(a as *const u32) }
}
fn w8(a: u64, v: u8) {
    unsafe { write_volatile(a as *mut u8, v) }
}
fn w16(a: u64, v: u16) {
    unsafe { write_volatile(a as *mut u16, v) }
}
fn w32(a: u64, v: u32) {
    unsafe { write_volatile(a as *mut u32, v) }
}
fn w64(a: u64, v: u64) {
    // 64비트 칸은 32비트 두 번으로 써요(규격이 허락해요).
    w32(a, v as u32);
    w32(a + 4, (v >> 32) as u32);
}

impl Transport {
    /// PCI capability 목록을 훑어 virtio 구역 네 가지와 MSI-X 표를 찾고, 필요한 BAR를 매핑해요.
    pub fn new(dev: Device) -> Result<Transport, Error> {
        // BAR 크기를 재는 동안(모든 비트에 1을 써 봐요)은 메모리 BAR를 꺼 둬요.
        let original = dev.command();
        dev.set_command(original & !crate::pci::CMD_MEMORY_SPACE);
        let status = (dev.read32(0x04) >> 16) as u16;
        if status & (1 << 4) == 0 {
            return Err(Error::NoCapability("no capability list"));
        }
        let mut mapped: [u64; 6] = [0; 6];
        let mut map_bar = |bar: u8| -> Result<u64, Error> {
            let b = bar as usize;
            if b >= 6 {
                return Err(Error::NoCapability("bad BAR number"));
            }
            if mapped[b] == 0 {
                let Bar::Memory(physical) = dev.bar(bar) else { return Err(Error::NoCapability("I/O BAR")) };
                if physical == 0 {
                    return Err(Error::NoCapability("BAR not assigned by the firmware"));
                }
                let size = dev.bar_size(bar).max(memory::PAGE_SIZE);
                mapped[b] = memory::map_mmio(physical, size).map_err(Error::Map)?;
            }
            Ok(mapped[b])
        };
        let (mut common, mut notify, mut device_cfg, mut notify_mult) = (0, 0, 0, 0);
        let (mut msix_cap, mut msix_table, mut msix_count) = (0u8, 0u64, 0u16);
        let mut ptr = (dev.read32(0x34) & 0xfc) as u8;
        let mut guard = 0;
        while ptr != 0 && guard < 48 {
            guard += 1;
            let head = dev.read32(ptr);
            let id = head as u8;
            let next = (head >> 8) as u8;
            if id == 0x09 {
                // virtio 구역: cfg_type, bar, offset, length
                let cfg_type = (head >> 24) as u8;
                let bar = dev.read32(ptr + 4) as u8;
                let offset = dev.read32(ptr + 8) as u64;
                match cfg_type {
                    1 if common == 0 => common = map_bar(bar)? + offset,
                    2 if notify == 0 => {
                        notify = map_bar(bar)? + offset;
                        notify_mult = dev.read32(ptr + 16);
                    }
                    4 if device_cfg == 0 => device_cfg = map_bar(bar)? + offset,
                    _ => {}
                }
            } else if id == 0x11 {
                // MSI-X: 표 크기(칸 수 - 1)와 표가 있는 BAR, 그 안의 위치
                let control = (head >> 16) as u16;
                msix_count = (control & 0x7ff) + 1;
                let table = dev.read32(ptr + 4);
                msix_table = map_bar((table & 7) as u8)? + (table & !7) as u64;
                msix_cap = ptr;
            }
            ptr = next & 0xfc;
        }
        // 메모리 BAR를 켜고 DMA(버스 마스터)를 허락해요. 인터럽트는 MSI-X로만 받으니 옛 INTx 선은 꺼요.
        dev.set_command(original | crate::pci::CMD_MEMORY_SPACE | crate::pci::CMD_BUS_MASTER | crate::pci::CMD_INTERRUPT_DISABLE);
        if common == 0 || notify == 0 {
            return Err(Error::NoCapability("no modern virtio capabilities"));
        }
        Ok(Transport { dev: Some(dev), mmio: 0, common, notify, notify_mult, device_cfg, msix_cap, msix_table, msix_count })
    }

    /// (23단계) virtio-mmio 장치 하나. phys는 레지스터 구역의 물리 주소, size는 그 크기예요.
    /// 버전 2(현대식)만 받아요. QEMU는 `-global virtio-mmio.force-legacy=false`를 줘야 버전 2를 내놓아요.
    pub fn new_mmio(phys: u64, size: u64) -> Result<Transport, Error> {
        let base = memory::map_mmio(phys, size.max(0x200)).map_err(Error::Map)?;
        if r32(base + MMIO_MAGIC) != 0x7472_6976 {
            return Err(Error::NoCapability("no virtio-mmio magic"));
        }
        if r32(base + MMIO_VERSION) != 2 {
            return Err(Error::NoCapability("virtio-mmio version is not 2 (legacy device)"));
        }
        Ok(Transport {
            dev: None,
            mmio: base,
            common: 0,
            notify: base + MMIO_QUEUE_NOTIFY,
            notify_mult: 0,
            device_cfg: base + MMIO_CONFIG,
            msix_cap: 0,
            msix_table: 0,
            msix_count: 0,
        })
    }

    /// (23단계) virtio-mmio 장치 종류(1 = 네트워크, 2 = 블록). PCI면 0.
    pub fn mmio_device_id(&self) -> u32 {
        if self.mmio == 0 { 0 } else { r32(self.mmio + MMIO_DEVICE_ID) }
    }

    /// (23단계) virtio-mmio: 인터럽트 원인을 읽고 "받았어요"라고 알려요. 그래야 장치가 인터럽트 선을 내려요.
    pub fn mmio_ack_interrupt(&self) -> u32 {
        if self.mmio == 0 {
            return 0;
        }
        let status = r32(self.mmio + MMIO_INTERRUPT_STATUS);
        if status != 0 {
            w32(self.mmio + MMIO_INTERRUPT_ACK, status);
        }
        status
    }

    pub fn status(&self) -> u8 {
        if self.mmio != 0 {
            return r32(self.mmio + MMIO_STATUS) as u8;
        }
        r8(self.common + DEVICE_STATUS)
    }

    pub fn set_status(&self, s: u8) {
        if self.mmio != 0 {
            return w32(self.mmio + MMIO_STATUS, s as u32);
        }
        w8(self.common + DEVICE_STATUS, s);
    }

    /// 장치 초기화: 0을 쓰고 다시 0이 읽힐 때까지 기다려요.
    pub fn reset(&self) {
        self.set_status(0);
        for _ in 0..1_000_000 {
            if self.status() == 0 {
                break;
            }
            core::hint::spin_loop();
        }
    }

    /// 장치가 내놓은 기능 64비트
    pub fn device_features(&self) -> u64 {
        if self.mmio != 0 {
            w32(self.mmio + MMIO_DEVICE_FEATURES_SEL, 0);
            let lo = r32(self.mmio + MMIO_DEVICE_FEATURES) as u64;
            w32(self.mmio + MMIO_DEVICE_FEATURES_SEL, 1);
            let hi = r32(self.mmio + MMIO_DEVICE_FEATURES) as u64;
            return lo | (hi << 32);
        }
        w32(self.common + DEVICE_FEATURE_SELECT, 0);
        let lo = r32(self.common + DEVICE_FEATURE) as u64;
        w32(self.common + DEVICE_FEATURE_SELECT, 1);
        let hi = r32(self.common + DEVICE_FEATURE) as u64;
        lo | (hi << 32)
    }

    /// 쓸 기능을 알리고 FEATURES_OK를 켜요. 장치가 받아들이지 않으면 Err.
    pub fn set_features(&self, features: u64) -> Result<(), Error> {
        if self.mmio != 0 {
            w32(self.mmio + MMIO_DRIVER_FEATURES_SEL, 0);
            w32(self.mmio + MMIO_DRIVER_FEATURES, features as u32);
            w32(self.mmio + MMIO_DRIVER_FEATURES_SEL, 1);
            w32(self.mmio + MMIO_DRIVER_FEATURES, (features >> 32) as u32);
        } else {
            w32(self.common + DRIVER_FEATURE_SELECT, 0);
            w32(self.common + DRIVER_FEATURE, features as u32);
            w32(self.common + DRIVER_FEATURE_SELECT, 1);
            w32(self.common + DRIVER_FEATURE, (features >> 32) as u32);
        }
        self.set_status(self.status() | STATUS_FEATURES_OK);
        if self.status() & STATUS_FEATURES_OK == 0 {
            return Err(Error::Features);
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub fn num_queues(&self) -> u16 {
        if self.mmio != 0 {
            return 0; // MMIO에는 이 칸이 없어요.
        }
        r16(self.common + NUM_QUEUES)
    }

    /// 설정이 바뀌었다는 인터럽트는 받지 않아요. (MMIO는 인터럽트 선이 하나라 끌 칸이 없어요.)
    pub fn disable_config_interrupt(&self) {
        if self.mmio != 0 {
            return;
        }
        w16(self.common + MSIX_CONFIG, NO_VECTOR);
    }

    /// MSI-X를 켜요(표의 칸들은 처음에 모두 가려 둬요).
    pub fn enable_msix(&self) -> bool {
        let Some(dev) = self.dev else { return false };
        if self.msix_cap == 0 || self.msix_table == 0 {
            return false;
        }
        for i in 0..self.msix_count as u64 {
            w32(self.msix_table + i * 16 + 12, 1);
        }
        let head = dev.read32(self.msix_cap);
        let control = ((head >> 16) as u16 | 0x8000) & !0x4000; // 켜기, 전체 가리기 끄기
        dev.write32(self.msix_cap, (head & 0xffff) | ((control as u32) << 16));
        true
    }

    /// MSI-X 표의 칸 하나: 이 칸의 인터럽트를 apic_id CPU에게 vector 번호로 보내요.
    /// x86에서 MSI 주소는 0xFEE0_0000 | (APIC ID << 12), 값은 인터럽트 번호예요(고정 전달, 가장자리 방식).
    pub fn set_msix_entry(&self, entry: u16, apic_id: u32, vector: u8) {
        if entry >= self.msix_count {
            return;
        }
        let e = self.msix_table + entry as u64 * 16;
        w32(e + 12, 1); // 바꾸는 동안 가려요
        w32(e, 0xfee0_0000 | ((apic_id & 0xff) << 12));
        w32(e + 4, 0);
        w32(e + 8, vector as u32);
        w32(e + 12, 0);
    }

    /// 줄 하나를 만들어 장치에 알려요. size는 장치가 허락하는 최대보다 크지 않은 2의 거듭제곱.
    /// msix: 이 줄의 인터럽트가 쓸 MSI-X 칸(없으면 NO_VECTOR). 장치가 거절하면 NO_VECTOR로 돌아와요.
    pub fn setup_queue(&self, index: u16, want: u16, msix: u16, event_idx: bool) -> Result<(Queue, u16), Error> {
        if self.mmio != 0 {
            return self.setup_queue_mmio(index, want, event_idx);
        }
        w16(self.common + QUEUE_SELECT, index);
        let max = r16(self.common + QUEUE_SIZE);
        if max == 0 {
            return Err(Error::Queue("queue not available"));
        }
        let mut size = want.min(max);
        while !size.is_power_of_two() {
            size -= 1;
        }
        w16(self.common + QUEUE_SIZE, size);
        let desc = memory::alloc_zeroed_frame().ok_or(Error::NoMemory)?;
        let avail = memory::alloc_zeroed_frame().ok_or(Error::NoMemory)?;
        let used = memory::alloc_zeroed_frame().ok_or(Error::NoMemory)?;
        // 한 페이지(4 KiB)에 들어가야 해요: 설명서 16 x 256, used 8 x 256 + 6
        if size as usize * 16 > memory::PAGE_SIZE as usize {
            return Err(Error::Queue("queue too big"));
        }
        w64(self.common + QUEUE_DESC, desc);
        w64(self.common + QUEUE_DRIVER, avail);
        w64(self.common + QUEUE_DEVICE, used);
        w16(self.common + QUEUE_MSIX_VECTOR, msix);
        let got = r16(self.common + QUEUE_MSIX_VECTOR);
        let off = r16(self.common + QUEUE_NOTIFY_OFF) as u64;
        let q = Queue {
            index,
            size,
            desc: memory::phys_to_virt(desc),
            avail: memory::phys_to_virt(avail),
            used: memory::phys_to_virt(used),
            notify_addr: self.notify + off * self.notify_mult as u64,
            avail_idx: 0,
            last_used: 0,
            added: 0,
            event_idx,
            notify_wide: false,
        };
        Ok((q, got))
    }

    /// (23단계) virtio-mmio 줄 만들기: 줄 번호를 고르고 크기와 세 구역의 물리 주소를 64비트를 32비트 둘로 나눠 써요.
    fn setup_queue_mmio(&self, index: u16, want: u16, event_idx: bool) -> Result<(Queue, u16), Error> {
        let b = self.mmio;
        w32(b + MMIO_QUEUE_SEL, index as u32);
        if r32(b + MMIO_QUEUE_READY) != 0 {
            return Err(Error::Queue("queue already in use"));
        }
        let max = r32(b + MMIO_QUEUE_NUM_MAX).min(u16::MAX as u32) as u16;
        if max == 0 {
            return Err(Error::Queue("queue not available"));
        }
        let mut size = want.min(max);
        while !size.is_power_of_two() {
            size -= 1;
        }
        if size as usize * 16 > memory::PAGE_SIZE as usize {
            return Err(Error::Queue("queue too big"));
        }
        w32(b + MMIO_QUEUE_NUM, size as u32);
        let desc = memory::alloc_zeroed_frame().ok_or(Error::NoMemory)?;
        let avail = memory::alloc_zeroed_frame().ok_or(Error::NoMemory)?;
        let used = memory::alloc_zeroed_frame().ok_or(Error::NoMemory)?;
        for (lo, addr) in [(MMIO_QUEUE_DESC_LOW, desc), (MMIO_QUEUE_DRIVER_LOW, avail), (MMIO_QUEUE_DEVICE_LOW, used)] {
            w32(b + lo, addr as u32);
            w32(b + lo + 4, (addr >> 32) as u32);
        }
        let q = Queue {
            index,
            size,
            desc: memory::phys_to_virt(desc),
            avail: memory::phys_to_virt(avail),
            used: memory::phys_to_virt(used),
            notify_addr: b + MMIO_QUEUE_NOTIFY,
            avail_idx: 0,
            last_used: 0,
            added: 0,
            event_idx,
            notify_wide: true,
        };
        Ok((q, NO_VECTOR))
    }

    /// 줄을 켜요(DRIVER_OK 전에).
    pub fn enable_queue(&self, index: u16) {
        if self.mmio != 0 {
            w32(self.mmio + MMIO_QUEUE_SEL, index as u32);
            w32(self.mmio + MMIO_QUEUE_READY, 1);
            return;
        }
        w16(self.common + QUEUE_SELECT, index);
        w16(self.common + QUEUE_ENABLE, 1);
    }

    pub fn device_u8(&self, off: u64) -> u8 {
        r8(self.device_cfg + off)
    }

    pub fn device_u16(&self, off: u64) -> u16 {
        r16(self.device_cfg + off)
    }

    /// (24단계) 장치 설정의 32비트 칸. 64비트 값(virtio-blk의 용량)은 두 번 읽어요.
    pub fn device_u32(&self, off: u64) -> u32 {
        r32(self.device_cfg + off)
    }
}

/// split virtqueue 하나. 메모리 모양은 규격이 정한 그대로예요.
///   desc[size]:  { 주소 u64, 길이 u32, 표시 u16, 다음 u16 }
///   avail:       { 표시 u16, idx u16, ring[size] u16, used_event u16 }   (커널이 써요)
///   used:        { 표시 u16, idx u16, ring[size] {id u32, len u32}, avail_event u16 }   (장치가 써요)
/// idx는 계속 늘어나는 16비트 수이고, 칸 번호는 idx % size예요.
pub struct Queue {
    pub index: u16,
    pub size: u16,
    desc: u64,
    avail: u64,
    used: u64,
    notify_addr: u64,
    avail_idx: u16,
    pub last_used: u16,
    added: u16,
    event_idx: bool,
    /// (23단계) 두드리기를 32비트로 써야 하나요? (virtio-mmio의 QueueNotify는 32비트 칸이에요)
    notify_wide: bool,
}

unsafe impl Send for Queue {}

/// (23단계) 장치 두드리기에 필요한 것: 주소, 줄 번호, 폭. 락 밖에서 send()해요.
#[derive(Clone, Copy)]
pub struct Kick {
    addr: u64,
    index: u16,
    wide: bool,
}

impl Kick {
    pub fn send(self) {
        if self.wide {
            w32(self.addr, self.index as u32);
        } else {
            w16(self.addr, self.index);
        }
    }
}

/// EVENT_IDX 규칙: 상대가 "event 번호를 넘으면 알려 줘"라고 했을 때, old → new로 넘어가며 그 번호를 지났나요?
#[inline]
fn need_event(event: u16, new: u16, old: u16) -> bool {
    new.wrapping_sub(event).wrapping_sub(1) < new.wrapping_sub(old)
}

impl Queue {
    /// 설명서 한 칸을 적어요.
    pub fn set_desc(&mut self, i: u16, address: u64, len: u32, flags: u16, next: u16) {
        let d = self.desc + i as u64 * 16;
        unsafe {
            write_volatile(d as *mut u64, address);
            write_volatile((d + 8) as *mut u32, len);
            write_volatile((d + 12) as *mut u16, flags);
            write_volatile((d + 14) as *mut u16, next);
        }
    }

    /// 설명서 칸 i를 avail 링에 올려요(아직 장치에 보이지 않아요: publish가 idx를 써야 보여요).
    pub fn push(&mut self, head: u16) {
        let slot = self.avail + 4 + (self.avail_idx % self.size) as u64 * 2;
        w16(slot, head);
        self.avail_idx = self.avail_idx.wrapping_add(1);
        self.added = self.added.wrapping_add(1);
    }

    /// 올린 칸들을 장치에 보여 줘요(avail.idx 쓰기).
    pub fn publish(&mut self) {
        fence(Ordering::Release);
        w16(self.avail + 2, self.avail_idx);
    }

    /// 지난번 확인 뒤로 올린 칸이 있고, 장치가 "두드려 달라"고 했나요? 참이면 notify()를 불러야 해요.
    /// (리눅스 virtqueue_kick_prepare와 같아요.)
    pub fn kick_prepare(&mut self) -> bool {
        if self.added == 0 {
            return false;
        }
        // avail.idx 쓰기가 장치의 avail_event 읽기보다 먼저 보여야 해요.
        full_barrier();
        let new = self.avail_idx;
        let old = new.wrapping_sub(self.added);
        self.added = 0;
        if self.event_idx {
            let event = r16(self.used + 4 + self.size as u64 * 8);
            need_event(event, new, old)
        } else {
            r16(self.used) & 1 == 0 // VRING_USED_F_NO_NOTIFY
        }
    }

    /// 장치를 두드려요(이 줄 번호를 notify 주소에 쓰기). QEMU로 빠져나가요. 락 밖에서 불러도 돼요.
    pub fn notify_addr(&self) -> Kick {
        Kick { addr: self.notify_addr, index: self.index, wide: self.notify_wide }
    }

    /// 장치가 돌려준(used) 칸이 있나요?
    pub fn used_pending(&self) -> bool {
        r16(self.used + 2) != self.last_used
    }

    /// 장치가 돌려준 칸 하나: (설명서 번호, 장치가 쓴 길이)
    pub fn pop_used(&mut self) -> Option<(u16, u32)> {
        self.pop_used_wide().map(|(id, len)| (id as u16, len))
    }

    /// (53단계) pop_used와 같은데 번호를 장치가 쓴 32비트 그대로 줘요(부르는 쪽이 범위를 확인할 수 있게).
    pub fn pop_used_wide(&mut self) -> Option<(u32, u32)> {
        if !self.used_pending() {
            return None;
        }
        fence(Ordering::Acquire);
        let e = self.used + 4 + (self.last_used % self.size) as u64 * 8;
        let id = r32(e);
        let len = r32(e + 4);
        self.last_used = self.last_used.wrapping_add(1);
        Some((id, len))
    }

    /// 다음 used 칸이 생기면 인터럽트를 보내 달라고 알려요(EVENT_IDX). 그사이 이미 생겼으면 참.
    /// 처리하는 동안에는 이걸 부르지 않아서 인터럽트가 오지 않아요(리눅스 NAPI와 비슷해요).
    pub fn arm(&mut self) -> bool {
        if self.event_idx {
            w16(self.avail + 4 + self.size as u64 * 2, self.last_used);
        } else {
            w16(self.avail, 0); // 인터럽트 막기 끄기
        }
        full_barrier();
        self.used_pending()
    }

    /// 인터럽트를 받지 않을 줄(보내기 줄): EVENT_IDX가 없을 때 쓰는 VRING_AVAIL_F_NO_INTERRUPT
    pub fn no_interrupts(&mut self) {
        if !self.event_idx {
            w16(self.avail, 1);
        }
    }
}


/// DMA용 프레임 하나: (물리, 가상)
pub fn dma_frame() -> Option<(u64, u64)> {
    let p = memory::alloc_zeroed_frame()?;
    Some((p, memory::phys_to_virt(p)))
}

/// 2048바이트 버퍼 n개(한 페이지에 두 개씩)
pub fn dma_buffers(n: usize) -> Option<Vec<(u64, u64)>> {
    let mut v = Vec::with_capacity(n);
    while v.len() < n {
        let (p, vaddr) = dma_frame()?;
        v.push((p, vaddr));
        if v.len() < n {
            v.push((p + 2048, vaddr + 2048));
        }
    }
    Some(v)
}
