//! (18단계) 네트워크 카드 고르기: virtio-net이 있으면 그것을, 없으면 e1000을 써요.
//! 네트워크 스택(net/)은 이 파일의 함수만 불러서 어느 카드인지 몰라도 돼요.
//! QEMU에서 어느 카드를 꽂을지는 실행기(src/main.rs)의 MYOS_NIC=virtio|e1000으로 정해요.

use crate::pci::Device;
use crate::{e1000, virtio_net};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    None,
    E1000,
    Virtio,
}

static KIND: AtomicU8 = AtomicU8::new(0);

pub fn kind() -> Kind {
    match KIND.load(Ordering::Relaxed) {
        1 => Kind::E1000,
        2 => Kind::Virtio,
        _ => Kind::None,
    }
}

pub fn present() -> bool {
    kind() != Kind::None
}

/// 카드를 찾아 켜요. 성공하면 부팅 화면에 쓸 한 줄을 돌려줘요.
pub fn init(devices: &[Device]) -> Result<alloc::string::String, alloc::string::String> {
    use alloc::format;
    match virtio_net::init(devices, virtio_net::MAX_PAIRS) {
        Ok(()) => {
            KIND.store(2, Ordering::Relaxed);
            return Ok(format!(
                "virtio-net NIC: MAC {}, {} queue pair(s) of {} (256 RX + 256 TX each), MSI-X {}",
                crate::net::wire::MacFmt(virtio_net::mac()),
                virtio_net::pairs(),
                virtio_net::MAX_DEVICE_PAIRS.load(Ordering::Relaxed),
                if virtio_net::MSIX.load(Ordering::Relaxed) { "on" } else { "off (polling)" }
            ));
        }
        Err(virtio_net::InitError::NotFound) => {}
        Err(e) => crate::serial_println!("[nic] virtio-net did not start: {:?}, trying e1000", e),
    }
    // (23단계) PCI가 없는 microVM(Firecracker, QEMU microvm): 커널 명령줄이 알려 준 virtio-mmio 장치
    let mmio = crate::virtio::mmio_devices(crate::pvh::cmdline());
    if !mmio.is_empty() {
        match virtio_net::init_mmio(&mmio, virtio_net::MAX_PAIRS) {
            Ok(irq) => {
                KIND.store(2, Ordering::Relaxed);
                return Ok(format!(
                    "virtio-net NIC (virtio-mmio): MAC {}, IRQ {}, {} queue pair(s) (256 RX + 256 TX each)",
                    crate::net::wire::MacFmt(virtio_net::mac()),
                    irq,
                    virtio_net::pairs()
                ));
            }
            Err(virtio_net::InitError::NotFound) => {}
            Err(e) => return Err(format!("virtio-mmio net: {:?}", e)),
        }
    }
    match e1000::init(devices) {
        Ok(()) => {
            KIND.store(1, Ordering::Relaxed);
            let (mac, irq) = e1000::NIC.lock().as_ref().map(|n| (n.mac, n.irq)).unwrap();
            Ok(format!("e1000 NIC: MAC {}, IRQ {}, 128 RX + 64 TX DMA descriptors", crate::net::wire::MacFmt(mac), irq))
        }
        Err(e) => Err(format!("{:?}", e)),
    }
}

pub fn name() -> &'static str {
    match kind() {
        Kind::E1000 => "e1000",
        Kind::Virtio => "virtio-net",
        Kind::None => "none",
    }
}

pub fn mac() -> Option<[u8; 6]> {
    match kind() {
        Kind::E1000 => e1000::NIC.lock().as_ref().map(|n| n.mac),
        Kind::Virtio => Some(virtio_net::mac()),
        Kind::None => None,
    }
}

/// 옛 PIC IRQ 번호(e1000, (23단계) virtio-mmio). PCI virtio-net은 MSI-X라서 None.
pub fn legacy_irq() -> Option<u8> {
    match kind() {
        Kind::E1000 => e1000::NIC.lock().as_ref().map(|n| n.irq).filter(|&i| i < 16),
        Kind::Virtio => Some(virtio_net::MMIO_IRQ.load(Ordering::Relaxed)).filter(|&i| i != 0 && i < 16),
        Kind::None => None,
    }
}

/// 옛 IRQ 선 인터럽트: 카드의 원인 레지스터를 읽어 선을 내려요(인터럽트 안, 락 없이 또는 짧게).
pub fn ack_legacy_interrupt() {
    match kind() {
        Kind::E1000 => {
            e1000::take_interrupt_cause();
        }
        Kind::Virtio => {
            if virtio_net::ack_mmio_interrupt() != 0 {
                virtio_net::INTERRUPTS.fetch_add(1, Ordering::Relaxed);
            }
        }
        Kind::None => {}
    }
}

/// 프레임 하나를 보내요. e1000은 링에 넣고 필요하면 문을 두드려요(락 밖). virtio는 transmit이 다 해요.
pub fn transmit(frame: &[u8]) {
    match kind() {
        Kind::E1000 => {
            let ring_now = match e1000::NIC.lock().as_mut() {
                Some(nic) => nic.transmit(frame).1,
                None => false,
            };
            if ring_now {
                e1000::doorbell();
            }
        }
        Kind::Virtio => {
            virtio_net::transmit(frame);
        }
        Kind::None => {}
    }
}

/// (17단계) 미뤄 둔 e1000 문 두드리기. virtio-net은 미루지 않아서 할 일이 없어요.
#[inline]
pub fn doorbell() {
    if KIND.load(Ordering::Relaxed) == 1 {
        e1000::doorbell();
    }
}

/// 받기 줄 수
pub fn rx_queues() -> usize {
    match kind() {
        Kind::E1000 => 1,
        Kind::Virtio => virtio_net::pairs(),
        Kind::None => 0,
    }
}

pub fn receive_batch(q: usize, max: usize) -> Vec<Vec<u8>> {
    match kind() {
        Kind::E1000 => e1000::NIC_RX.lock().as_mut().map(|rx| rx.receive_batch(max)).unwrap_or_default(),
        Kind::Virtio => virtio_net::receive_batch(q, max),
        Kind::None => Vec::new(),
    }
}

pub fn has_packet(q: usize) -> bool {
    match kind() {
        Kind::E1000 => e1000::NIC_RX.lock().as_ref().is_some_and(|rx| rx.has_packet()),
        Kind::Virtio => virtio_net::has_packet(q),
        Kind::None => false,
    }
}

/// 받기 줄을 다 비운 뒤: 다음 패킷에 인터럽트를 달라고 해요. 그사이 왔으면 true.
pub fn rx_arm(q: usize) -> bool {
    match kind() {
        Kind::Virtio => virtio_net::rx_arm(q),
        _ => false,
    }
}

pub fn link_up() -> bool {
    match kind() {
        Kind::E1000 => e1000::NIC.lock().as_ref().is_some_and(|n| n.link_up()),
        Kind::Virtio => virtio_net::link_up(),
        Kind::None => false,
    }
}

/// (tx 보낸 수, tx 바이트, tx 버림, rx 받은 수, rx 바이트)
pub fn counters() -> (u64, u64, u64, u64, u64) {
    match kind() {
        Kind::E1000 => {
            let (tp, tb, td) = e1000::NIC.lock().as_ref().map_or((0, 0, 0), |n| (n.tx_packets, n.tx_bytes, n.tx_dropped));
            let (rp, rb) = e1000::NIC_RX.lock().as_ref().map_or((0, 0), |rx| (rx.rx_packets, rx.rx_bytes));
            (tp, tb, td, rp, rb)
        }
        Kind::Virtio => virtio_net::counters(),
        Kind::None => (0, 0, 0, 0, 0),
    }
}

pub fn total_interrupts() -> u64 {
    match kind() {
        Kind::E1000 => e1000::INTERRUPTS.load(Ordering::Relaxed),
        Kind::Virtio => virtio_net::INTERRUPTS.load(Ordering::Relaxed),
        Kind::None => 0,
    }
}

pub fn reset_stats() {
    e1000::reset_stats();
    virtio_net::reset_stats();
}

/// (인터럽트, 문 두드리기, 보낸 패킷, 받은 패킷), 마지막 reset 뒤로
pub fn stats() -> (u64, u64, u64, u64) {
    match kind() {
        Kind::Virtio => virtio_net::stats(),
        _ => e1000::stats(),
    }
}
