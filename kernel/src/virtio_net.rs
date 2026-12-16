//! (18단계) virtio-net 네트워크 카드 드라이버
//!
//! 줄(virtqueue)은 짝으로 있어요: 받기 줄 2q, 보내기 줄 2q+1. 장치가 여러 짝을 내놓으면(MQ 기능, QEMU의
//! tap 연결에서 `queues=N`) 짝마다 받기 줄을 다른 CPU에게 맡겨요. 장치는 연결(flow)마다 한 받기 줄을 써서,
//! 한 연결의 패킷 순서는 그대로예요.
//!
//! 받기: 줄마다 2 KiB 버퍼 256개를 미리 장치에 줘요. 장치가 패킷을 쓰고 used 링에 돌려주면 MSI-X 인터럽트가
//! 그 줄을 맡은 CPU에게 바로 가요. 그 CPU가 인터럽트 안에서 패킷을 꺼내 처리하고(net/mod.rs의 rx_irq),
//! 버퍼를 다시 줘요. 처리하는 동안은 인터럽트를 다시 켜지 않아요(EVENT_IDX로 "다음 번호에서 알려 줘"를
//! 쓰지 않음). 다 비운 뒤에 켜요. 리눅스의 NAPI와 같은 생각이에요.
//!
//! 보내기: CPU 번호로 보내기 줄을 골라요(짝이 하나면 모두 같은 줄). 줄마다 락이 따로 있어요.
//! 보내기가 끝났다는 인터럽트는 받지 않고, 다음에 보낼 때 돌려받은 칸을 거둬요.
//! 장치 두드리기(notify)는 락 밖에서 하고, 장치가 "아직 처리 중이니 안 두드려도 돼"라고 하면 건너뛰어요.
//!
//! 패킷마다 앞에 12바이트 virtio_net_hdr이 붙어요. 체크섬 떠넘기기 같은 기능은 쓰지 않으니 0으로 채워요.

use crate::lock::{IrqLock, LockClass};
use crate::pci::Device;
use crate::serial_println;
use crate::virtio::{self, Queue, Transport, DESC_WRITE, F_RING_EVENT_IDX, F_VERSION_1, NO_VECTOR};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

pub const DEVICE_TRANSITIONAL: u16 = 0x1000;
pub const DEVICE_MODERN: u16 = 0x1041;

// virtio-net 기능 비트
const F_MAC: u64 = 1 << 5;
const F_STATUS: u64 = 1 << 16;
const F_CTRL_VQ: u64 = 1 << 17;
const F_MQ: u64 = 1 << 22;

/// 짝(받기 줄 + 보내기 줄) 최대 수
pub const MAX_PAIRS: usize = 8;
/// 받기 줄 MSI-X 인터럽트 번호: 0x60 + 줄 번호
pub const RX_VECTOR_BASE: u8 = 0x60;
const QUEUE_SIZE: u16 = 256;
const HDR: usize = 12;
const BUF: usize = 2048;
const NO_EVENT_IDX: bool = false;

pub struct TxQueue {
    q: Queue,
    bufs: Vec<(u64, u64)>,
    free: Vec<u16>,
    pub packets: u64,
    pub bytes: u64,
    pub dropped: u64,
}

pub struct RxQueue {
    q: Queue,
    bufs: Vec<(u64, u64)>,
    pub packets: u64,
    pub bytes: u64,
}

pub static TX_CLASS: LockClass = LockClass::new("vnet-tx", crate::lock::rank::NIC);
pub static RX_CLASS: LockClass = LockClass::new("vnet-rx", crate::lock::rank::NIC_RX);
pub static TX: [IrqLock<Option<TxQueue>>; MAX_PAIRS] = [const { IrqLock::named(&TX_CLASS, None) }; MAX_PAIRS];
pub static RX: [IrqLock<Option<RxQueue>>; MAX_PAIRS] = [const { IrqLock::named(&RX_CLASS, None) }; MAX_PAIRS];

/// 쓰는 짝 수(0이면 카드 없음)
pub static PAIRS: AtomicUsize = AtomicUsize::new(0);
/// 장치가 내놓은 최대 짝 수
pub static MAX_DEVICE_PAIRS: AtomicUsize = AtomicUsize::new(0);
/// MSI-X 인터럽트를 쓰나요? (아니면 net 태스크가 틱마다 확인)
pub static MSIX: AtomicBool = AtomicBool::new(false);
pub static INTERRUPTS: AtomicU64 = AtomicU64::new(0);
pub static NOTIFIES: AtomicU64 = AtomicU64::new(0);
static TX_STAT: AtomicU64 = AtomicU64::new(0);
static RX_STAT: AtomicU64 = AtomicU64::new(0);
/// 받기 줄 q의 인터럽트가 가는 CPU
pub static RX_CPU: [AtomicUsize; MAX_PAIRS] = [const { AtomicUsize::new(0) }; MAX_PAIRS];
/// 장치 통로(MSI-X 표를 다시 쓰려고 둬요)
static TRANSPORT: IrqLock<Option<Transport>> = IrqLock::new(None);
static MAC: AtomicU64 = AtomicU64::new(0);
static HAS_STATUS: AtomicBool = AtomicBool::new(false);

pub fn present() -> bool {
    PAIRS.load(Ordering::Relaxed) != 0
}

pub fn pairs() -> usize {
    PAIRS.load(Ordering::Relaxed)
}

pub fn mac() -> [u8; 6] {
    let b = MAC.load(Ordering::Relaxed).to_le_bytes();
    [b[0], b[1], b[2], b[3], b[4], b[5]]
}

pub fn link_up() -> bool {
    if !HAS_STATUS.load(Ordering::Relaxed) {
        return true;
    }
    TRANSPORT.lock().as_ref().is_some_and(|t| t.device_u16(6) & 1 != 0)
}

#[derive(Debug)]
#[allow(dead_code)]
pub enum InitError {
    NotFound,
    Virtio(virtio::Error),
    NoMemory,
    Control,
}

impl From<virtio::Error> for InitError {
    fn from(e: virtio::Error) -> Self {
        InitError::Virtio(e)
    }
}

/// PCI에서 virtio-net을 찾아 켜요. 줄 짝 수는 min(장치 최대, want, MAX_PAIRS).
pub fn init(devices: &[Device], want_pairs: usize) -> Result<(), InitError> {
    let dev = *devices
        .iter()
        .find(|d| d.vendor == virtio::VENDOR && (d.device == DEVICE_TRANSITIONAL || d.device == DEVICE_MODERN))
        .ok_or(InitError::NotFound)?;
    let t = Transport::new(dev)?;
    let place = alloc::format!("{:02x}:{:02x}.{}", dev.bus, dev.slot, dev.function);
    start(t, want_pairs, &place)
}

/// (23단계) virtio-mmio 장치들(커널 명령줄에서 찾은 것) 가운데 네트워크 카드를 켜요.
/// MSI-X가 없어서 인터럽트 선 하나(옛 PIC IRQ)를 써요. 켠 장치의 IRQ를 돌려줘요.
pub fn init_mmio(devices: &[virtio::MmioDevice], want_pairs: usize) -> Result<u8, InitError> {
    for d in devices {
        let t = match Transport::new_mmio(d.phys, d.size) {
            Ok(t) => t,
            Err(e) => {
                serial_println!("[virtio-mmio] {:#x}: {:?}", d.phys, e);
                continue;
            }
        };
        if t.mmio_device_id() != 1 {
            continue; // 네트워크 카드가 아니에요(2는 블록 장치).
        }
        let place = alloc::format!("mmio {:#x} irq {}", d.phys, d.irq);
        start(t, want_pairs, &place)?;
        MMIO_IRQ.store(d.irq, Ordering::Relaxed);
        return Ok(d.irq);
    }
    Err(InitError::NotFound)
}

/// (23단계) virtio-mmio 카드의 IRQ(0이면 PCI 카드이거나 카드 없음)
pub static MMIO_IRQ: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// (23단계) virtio-mmio 카드가 인터럽트 선을 올렸으면 원인을 읽고 내려요. 원인 비트(1 = 줄, 2 = 설정)를 돌려줘요.
pub fn ack_mmio_interrupt() -> u32 {
    if MMIO_IRQ.load(Ordering::Relaxed) == 0 {
        return 0;
    }
    TRANSPORT.lock().as_ref().map_or(0, |t| t.mmio_ack_interrupt())
}

fn start(t: Transport, want_pairs: usize, place: &str) -> Result<(), InitError> {
    // 1. 리셋 -> "알아봤어요" -> "드라이버 있어요"
    t.reset();
    t.set_status(virtio::STATUS_ACKNOWLEDGE);
    t.set_status(virtio::STATUS_ACKNOWLEDGE | virtio::STATUS_DRIVER);
    // 2. 기능 고르기
    let offered = t.device_features();
    let wanted = F_VERSION_1 | F_MAC | F_STATUS | F_CTRL_VQ | F_MQ | if NO_EVENT_IDX { 0 } else { F_RING_EVENT_IDX };
    let mut features = offered & wanted;
    if features & F_VERSION_1 == 0 {
        t.set_status(virtio::STATUS_FAILED);
        return Err(InitError::Virtio(virtio::Error::Features));
    }
    if features & F_CTRL_VQ == 0 {
        features &= !F_MQ; // MQ는 제어 줄이 있어야 켤 수 있어요.
    }
    if let Err(e) = t.set_features(features) {
        t.set_status(virtio::STATUS_FAILED);
        return Err(e.into());
    }
    let event_idx = features & F_RING_EVENT_IDX != 0;
    // 3. MAC과 최대 짝 수(장치 설정 구역: mac[6], status u16, max_virtqueue_pairs u16)
    let mut mac = [0u8; 6];
    if features & F_MAC != 0 {
        for (i, b) in mac.iter_mut().enumerate() {
            *b = t.device_u8(i as u64);
        }
    } else {
        mac = [0x52, 0x54, 0x00, 0x12, 0x34, 0x99];
    }
    let max_pairs = if features & F_MQ != 0 { t.device_u16(8).max(1) as usize } else { 1 };
    MAX_DEVICE_PAIRS.store(max_pairs, Ordering::Relaxed);
    let pairs = max_pairs.min(want_pairs.max(1)).min(MAX_PAIRS);
    // 4. MSI-X: 받기 줄 q는 MSI-X 칸 q를 써요. 칸이 모자라면 인터럽트 없이(폴링).
    let msix = t.msix_count as usize >= pairs && t.enable_msix();
    t.disable_config_interrupt();
    // 5. 줄 만들기
    for q in 0..pairs {
        let vector = if msix { q as u16 } else { NO_VECTOR };
        let (rxq, got) = t.setup_queue((2 * q) as u16, QUEUE_SIZE, vector, event_idx)?;
        if msix && got != vector {
            serial_println!("[virtio-net] rx queue {} refused MSI-X entry {}", q, vector);
        }
        let (mut txq, _) = t.setup_queue((2 * q + 1) as u16, QUEUE_SIZE, NO_VECTOR, event_idx)?;
        txq.no_interrupts();
        let mut rx = RxQueue { bufs: virtio::dma_buffers(rxq.size as usize).ok_or(InitError::NoMemory)?, q: rxq, packets: 0, bytes: 0 };
        for i in 0..rx.q.size {
            let (p, _) = rx.bufs[i as usize];
            rx.q.set_desc(i, p, BUF as u32, DESC_WRITE, 0);
            rx.q.push(i);
        }
        rx.q.publish();
        let tx = TxQueue {
            bufs: virtio::dma_buffers(txq.size as usize).ok_or(InitError::NoMemory)?,
            free: (0..txq.size).rev().collect(),
            q: txq,
            packets: 0,
            bytes: 0,
            dropped: 0,
        };
        t.enable_queue((2 * q) as u16);
        t.enable_queue((2 * q + 1) as u16);
        *RX[q].lock() = Some(rx);
        *TX[q].lock() = Some(tx);
    }
    // 제어 줄(여러 짝을 켜려면 필요해요)
    let ctrl = if pairs > 1 {
        let (c, _) = t.setup_queue((2 * max_pairs) as u16, 16, NO_VECTOR, event_idx)?;
        t.enable_queue((2 * max_pairs) as u16);
        Some(c)
    } else {
        None
    };
    // 6. 준비 끝
    t.set_status(t.status() | virtio::STATUS_DRIVER_OK);
    // 받기 버퍼를 줬다고 알려요.
    for q in 0..pairs {
        let kick = RX[q].lock().as_ref().unwrap().q.notify_addr();
        kick.send();
    }
    if let Some(mut c) = ctrl {
        set_queue_pairs(&mut c, pairs as u16)?;
    }
    let mut bits = [0u8; 8];
    bits[..6].copy_from_slice(&mac);
    MAC.store(u64::from_le_bytes(bits), Ordering::Relaxed);
    HAS_STATUS.store(features & F_STATUS != 0, Ordering::Relaxed);
    MSIX.store(msix, Ordering::Relaxed);
    serial_println!(
        "[virtio-net] {} features {:#x}, {} of {} queue pairs, MSI-X {} ({} entries), event_idx {}",
        place, features, pairs, max_pairs, msix, t.msix_count, event_idx
    );
    *TRANSPORT.lock() = Some(t);
    PAIRS.store(pairs, Ordering::Release);
    Ok(())
}

/// 제어 줄로 "짝 N개를 쓸게요"(VIRTIO_NET_CTRL_MQ, VQ_PAIRS_SET)를 보내고 답을 기다려요(부팅 때 한 번).
fn set_queue_pairs(c: &mut Queue, pairs: u16) -> Result<(), InitError> {
    let (p, v) = virtio::dma_frame().ok_or(InitError::NoMemory)?;
    unsafe {
        // [class 1B, cmd 1B] [pairs u16] [ack 1B]
        core::ptr::write_volatile(v as *mut u8, 4);
        core::ptr::write_volatile((v + 1) as *mut u8, 0);
        core::ptr::write_volatile((v + 2) as *mut u16, pairs);
        core::ptr::write_volatile((v + 4) as *mut u8, 0xff);
    }
    c.set_desc(0, p, 2, virtio::DESC_NEXT, 1);
    c.set_desc(1, p + 2, 2, virtio::DESC_NEXT, 2);
    c.set_desc(2, p + 4, 1, DESC_WRITE, 0);
    c.push(0);
    c.publish();
    c.notify_addr().send();
    for _ in 0..50_000_000u64 {
        if c.pop_used().is_some() {
            let ack = unsafe { core::ptr::read_volatile((v + 4) as *const u8) };
            return if ack == 0 { Ok(()) } else { Err(InitError::Control) };
        }
        core::hint::spin_loop();
    }
    Err(InitError::Control)
}

/// 받기 줄 q의 인터럽트를 cpu에게 보내요. 부팅 때는 MSI-X 칸을 가려 둔 채로(로컬 APIC가 아직 꺼져 있어요)
/// net 태스크가 틱마다 확인하다가, CPU가 다 켜진 뒤 이걸로 칸을 열어요.
pub fn set_rx_cpu(q: usize, cpu: usize) {
    if q >= pairs() || !MSIX.load(Ordering::Relaxed) {
        return;
    }
    let apic = crate::smp::APIC_IDS[cpu].load(Ordering::Relaxed);
    if let Some(t) = TRANSPORT.lock().as_ref() {
        t.set_msix_entry(q as u16, apic, RX_VECTOR_BASE + q as u8);
    }
    RX_CPU[q].store(cpu, Ordering::Relaxed);
}

/// 프레임 하나를 보내요. 줄이 꽉 차면 버리고 false.
pub fn transmit(frame: &[u8]) -> bool {
    let n = pairs();
    if n == 0 || frame.len() + HDR > BUF {
        return false;
    }
    let q = crate::smp::cpu_id() % n;
    let (ok, kick) = {
        let mut guard = TX[q].lock();
        let Some(tx) = guard.as_mut() else { return false };
        while let Some((id, _)) = tx.q.pop_used() {
            tx.free.push(id);
        }
        match tx.free.pop() {
            None => {
                tx.dropped += 1;
                (false, None)
            }
            Some(id) => {
                let (p, v) = tx.bufs[id as usize];
                unsafe {
                    core::ptr::write_bytes(v as *mut u8, 0, HDR);
                    core::ptr::copy_nonoverlapping(frame.as_ptr(), (v as usize + HDR) as *mut u8, frame.len());
                }
                // 짧은 프레임(60바이트 미만)은 장치가 알아서 채워요.
                tx.q.set_desc(id, p, (HDR + frame.len()) as u32, 0, 0);
                tx.q.push(id);
                tx.q.publish();
                tx.packets += 1;
                tx.bytes += frame.len() as u64;
                let kick = if tx.q.kick_prepare() { Some(tx.q.notify_addr()) } else { None };
                (true, kick)
            }
        }
    };
    if ok {
        TX_STAT.fetch_add(1, Ordering::Relaxed);
    }
    if let Some(kick) = kick {
        NOTIFIES.fetch_add(1, Ordering::Relaxed);
        kick.send();
    }
    ok
}

/// 받기 줄 q에서 패킷을 max개까지 꺼내요(버퍼는 바로 장치에 돌려줘요).
pub fn receive_batch(q: usize, max: usize) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    let kick = {
        let mut guard = RX[q].lock();
        let Some(rx) = guard.as_mut() else { return frames };
        while frames.len() < max {
            let Some((id, len)) = rx.q.pop_used() else { break };
            let len = len as usize;
            if len > HDR && len <= BUF {
                let (_, v) = rx.bufs[id as usize];
                let data = unsafe { core::slice::from_raw_parts((v as usize + HDR) as *const u8, len - HDR) };
                frames.push(data.to_vec());
                rx.packets += 1;
                rx.bytes += (len - HDR) as u64;
            }
            rx.q.push(id); // 같은 버퍼(설명서 id는 버퍼 id와 같아요)를 다시 줘요.
        }
        if frames.is_empty() {
            None
        } else {
            rx.q.publish();
            if rx.q.kick_prepare() { Some(rx.q.notify_addr()) } else { None }
        }
    };
    RX_STAT.fetch_add(frames.len() as u64, Ordering::Relaxed);
    if let Some(kick) = kick {
        NOTIFIES.fetch_add(1, Ordering::Relaxed);
        kick.send();
    }
    frames
}

pub fn has_packet(q: usize) -> bool {
    RX[q].lock().as_ref().is_some_and(|rx| rx.q.used_pending())
}

/// 받기 줄 q를 다 비웠으니 다음 패킷에 인터럽트를 달라고 해요. 그사이 이미 왔으면 true(다시 비워야 해요).
pub fn rx_arm(q: usize) -> bool {
    RX[q].lock().as_mut().is_some_and(|rx| rx.q.arm())
}

/// (tx 보낸 수, tx 바이트, tx 버림, rx 받은 수, rx 바이트) 모든 줄 합계
pub fn counters() -> (u64, u64, u64, u64, u64) {
    let mut c = (0, 0, 0, 0, 0);
    for q in 0..pairs() {
        if let Some(tx) = TX[q].lock().as_ref() {
            c.0 += tx.packets;
            c.1 += tx.bytes;
            c.2 += tx.dropped;
        }
        if let Some(rx) = RX[q].lock().as_ref() {
            c.3 += rx.packets;
            c.4 += rx.bytes;
        }
    }
    c
}

static STAT_BASE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

pub fn reset_stats() {
    STAT_BASE[0].store(INTERRUPTS.load(Ordering::Relaxed), Ordering::Relaxed);
    STAT_BASE[1].store(NOTIFIES.load(Ordering::Relaxed), Ordering::Relaxed);
    STAT_BASE[2].store(TX_STAT.load(Ordering::Relaxed), Ordering::Relaxed);
    STAT_BASE[3].store(RX_STAT.load(Ordering::Relaxed), Ordering::Relaxed);
}

/// lockstat용: (인터럽트, 장치 두드리기, 보낸 패킷, 받은 패킷), 마지막 reset 뒤로
pub fn stats() -> (u64, u64, u64, u64) {
    let d = |a: &AtomicU64, b: &AtomicU64| a.load(Ordering::Relaxed).wrapping_sub(b.load(Ordering::Relaxed));
    (d(&INTERRUPTS, &STAT_BASE[0]), d(&NOTIFIES, &STAT_BASE[1]), d(&TX_STAT, &STAT_BASE[2]), d(&RX_STAT, &STAT_BASE[3]))
}

