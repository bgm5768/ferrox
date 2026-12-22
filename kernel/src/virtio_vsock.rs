//! (53단계) virtio-vsock 장치 드라이버: vsock 패킷을 장치와 주고받는 줄(virtqueue)만 다뤄요.
//! 패킷 안의 약속(연결, credit, 닫기)과 소켓은 vsock.rs 몫이에요.
//!
//! 장치는 두 모습이에요: 커널 명령줄이 알려 주는 virtio-mmio(Firecracker, QEMU microvm)와 PCI(QEMU `-M pc`,
//! Cloud Hypervisor). 줄은 셋이에요: 0 받기, 1 보내기, 2 알림(VM을 옮겼으니 연결을 다 끊으라는 말).
//!
//! 패킷 하나는 설명서 두 칸이에요: 머리 44바이트 -> 데이터(최대 4 KiB, 이어진 물리 메모리 한 페이지).
//! 옛 Firecracker는 정확히 이 모양(머리 한 칸 + 데이터 한 칸)만 받아서 그대로 맞췄어요.
//!   칸 번호 = 자리(slot) x 2: 자리 k의 머리는 2k번, 데이터는 2k+1번 설명서예요.
//!
//! 받기: 버퍼를 미리 모두 장치에 주고, 돌려받은 것을 vsock 태스크가 처리한 뒤 다시 줘요.
//! 보내기: 빈 자리가 없으면 Full. 기다리는 쪽(연결 번호)을 적어 두고, 그때만 "보내기 끝" 인터럽트를 받아요.
//!
//! 장치도 믿지 않아요: 돌려준 번호가 지금 장치에 맡긴 칸인지, 길이가 버퍼 안인지 늘 확인해요. 머리는 공유 메모리라
//! 장치가 또 바꿀 수 있어서 한 번만 복사해 와서 그 사본만 봐요.

use crate::lock::{IrqLock, LockClass};
use crate::pci::Device;
use crate::serial_println;
use crate::virtio::{self, Kick, Queue, Transport, DESC_NEXT, DESC_WRITE, F_RING_EVENT_IDX, F_VERSION_1, NO_VECTOR};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};

const MMIO_ID_VSOCK: u32 = 19;
const PCI_MODERN: u16 = 0x1053;
/// 옛·새 겸용 번호(QEMU가 vhost-vsock-pci에 쓰던 것)
const PCI_TRANSITIONAL: u16 = 0x1012;

/// 패킷 머리 길이와 패킷 하나에 싣는 데이터의 최대 길이
pub const HDR: usize = 44;
pub const DATA: usize = 4096;
/// 설명서 칸 수. 자리(패킷)는 그 절반이라 줄마다 64개예요(받기 버퍼 256 KiB).
const QUEUE_WANT: u16 = 128;
/// 머리들은 한 페이지에 64바이트 간격으로 둬요(64 x 64 = 4096).
const HDR_STRIDE: u64 = 64;
/// 보내기 자리 가운데 이만큼은 커널 연결과 제어 패킷 몫이에요. 사용자 프로그램이 줄을 꽉 채워도 호스트의
/// 명령 통로(hostctl)와 닫기·credit 알림은 막히지 않아요.
const TX_RESERVE: usize = 8;
/// 부팅 때 미리 잡아 두는 보내기 데이터 페이지 수. 나머지는 처음 쓸 때 잡아요.
const TX_PREALLOC: usize = 8;
const EV_SLOTS: u16 = 8;

pub static DEV_CLASS: LockClass = LockClass::new("vsock-dev", crate::lock::rank::VSOCK_DEV);

struct Rx {
    q: Queue,
    hdr: (u64, u64),
    data: Vec<(u64, u64)>,
    /// 지금 장치에 맡긴 자리인가요?
    posted: Vec<bool>,
}

struct Tx {
    q: Queue,
    hdr: (u64, u64),
    data: Vec<Option<(u64, u64)>>,
    busy: Vec<bool>,
    /// 빈 자리들. 끝에서 꺼내서, 한가하면 늘 같은 몇 자리(페이지)만 써요.
    free: Vec<u16>,
    /// 자리가 나면 깨울 것들: (기다리기 번호(0은 vsock 태스크), 남겨 둔 자리도 쓰나요?)
    waiters: Vec<(u64, bool)>,
}

struct Ev {
    q: Queue,
    buf: (u64, u64),
    posted: [bool; EV_SLOTS as usize],
}

static RX: IrqLock<Option<Rx>> = IrqLock::named(&DEV_CLASS, None);
static TX: IrqLock<Option<Tx>> = IrqLock::named(&DEV_CLASS, None);
static EV: IrqLock<Option<Ev>> = IrqLock::named(&DEV_CLASS, None);
static TRANSPORT: IrqLock<Option<Transport>> = IrqLock::named(&DEV_CLASS, None);

/// virtio-mmio면 그 IRQ 번호(0이면 PCI)
static MMIO_IRQ: AtomicU8 = AtomicU8::new(0);
static MSIX: AtomicBool = AtomicBool::new(false);
pub static INTERRUPTS: AtomicU64 = AtomicU64::new(0);
pub static RX_PACKETS: AtomicU64 = AtomicU64::new(0);
pub static TX_PACKETS: AtomicU64 = AtomicU64::new(0);
/// 장치가 돌려준 말이 안 되는 칸(번호나 길이)
pub static BAD_USED: AtomicU64 = AtomicU64::new(0);

/// 보내기가 안 된 까닭
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TxError {
    /// 빈 자리가 없어요
    Full,
    /// 데이터 페이지를 잡을 메모리가 없어요
    NoMemory,
}

// ---------------------------------------------------------------------------
// 찾기와 켜기
// ---------------------------------------------------------------------------

/// 첫 vsock 장치를 켜고 이 VM의 CID를 돌려줘요(리눅스도 하나만 써요). 없으면 None.
pub fn probe(pci: &[Device]) -> Option<u32> {
    for d in virtio::mmio_devices(crate::pvh::cmdline()) {
        let Ok(t) = Transport::new_mmio(d.phys, d.size) else { continue };
        if t.mmio_device_id() != MMIO_ID_VSOCK {
            continue;
        }
        MMIO_IRQ.store(d.irq, Ordering::Relaxed);
        return init(t, &alloc::format!("virtio-mmio {:#x} irq {}", d.phys, d.irq));
    }
    let dev = pci.iter().find(|d| d.vendor == virtio::VENDOR && matches!(d.device, PCI_MODERN | PCI_TRANSITIONAL))?;
    let place = alloc::format!("virtio-pci {:02x}:{:02x}.{}", dev.bus, dev.slot, dev.function);
    match Transport::new(*dev) {
        Ok(t) => init(t, &place),
        Err(e) => {
            serial_println!("[vsock] {}: {:?}", place, e);
            None
        }
    }
}

fn init(t: Transport, place: &str) -> Option<u32> {
    match setup(&t) {
        Ok(cid) => {
            serial_println!("[vsock] {}: CID {}", place, cid);
            *TRANSPORT.lock() = Some(t);
            Some(cid)
        }
        Err(e) => {
            t.set_status(virtio::STATUS_FAILED);
            RX.lock().take();
            TX.lock().take();
            EV.lock().take();
            serial_println!("[vsock] {}: {:?}", place, e);
            None
        }
    }
}

fn setup(t: &Transport) -> Result<u32, virtio::Error> {
    use virtio::Error;
    t.reset();
    t.set_status(virtio::STATUS_ACKNOWLEDGE);
    t.set_status(virtio::STATUS_ACKNOWLEDGE | virtio::STATUS_DRIVER);
    let features = t.device_features() & (F_VERSION_1 | F_RING_EVENT_IDX);
    if features & F_VERSION_1 == 0 || t.device_cfg == 0 {
        return Err(Error::Features);
    }
    t.set_features(features)?;
    let event_idx = features & F_RING_EVENT_IDX != 0;
    let cid = read_cid(t).ok_or(Error::Queue("bad guest CID"))?;
    // 세 줄이 MSI-X 칸 하나(0번)를 함께 써요. 칸은 start_irq가 열 때까지 가려져 있어요.
    let msix = t.msix_count >= 1 && t.enable_msix();
    t.disable_config_interrupt();
    let entry = if msix { 0 } else { NO_VECTOR };
    let mut refused = false;
    let mut queue = |index: u16, want: u16| -> Result<Queue, Error> {
        let (q, got) = t.setup_queue(index, want, entry, event_idx)?;
        refused |= got != entry;
        Ok(q)
    };
    let (rq, mut tq, eq) = (queue(0, QUEUE_WANT)?, queue(1, QUEUE_WANT)?, queue(2, EV_SLOTS)?);
    MSIX.store(msix && !refused, Ordering::Relaxed);
    let (rx_slots, tx_slots) = (rq.size as usize / 2, tq.size as usize / 2);
    if rx_slots < 2 || tx_slots <= TX_RESERVE {
        return Err(Error::Queue("queue too small"));
    }
    let frame = || virtio::dma_frame().ok_or(Error::NoMemory);

    let mut rx = Rx { q: rq, hdr: frame()?, data: Vec::with_capacity(rx_slots), posted: alloc::vec![false; rx_slots] };
    for slot in 0..rx_slots as u16 {
        rx.data.push(frame()?);
        rx.post(slot);
    }
    rx.q.publish();

    tq.no_interrupts();
    let mut tx = Tx {
        q: tq,
        hdr: frame()?,
        data: alloc::vec![None; tx_slots],
        busy: alloc::vec![false; tx_slots],
        free: (0..tx_slots as u16).rev().collect(),
        waiters: Vec::new(),
    };
    for d in tx.data.iter_mut().take(TX_PREALLOC) {
        *d = Some(frame()?);
    }

    let mut ev = Ev { q: eq, buf: frame()?, posted: [false; EV_SLOTS as usize] };
    for i in 0..ev.q.size {
        ev.post(i);
    }
    ev.q.publish();

    for i in 0..3 {
        t.enable_queue(i);
    }
    t.set_status(t.status() | virtio::STATUS_DRIVER_OK);
    rx.q.notify_addr().send();
    ev.q.notify_addr().send();
    *RX.lock() = Some(rx);
    *TX.lock() = Some(tx);
    *EV.lock() = Some(ev);
    Ok(cid)
}

/// 장치 설정 구역의 guest_cid(u64). 0~2는 정해진 뜻이 있고 0xffffffff는 "아무 CID"라 VM의 번호가 될 수 없어요.
fn read_cid(t: &Transport) -> Option<u32> {
    let cid = t.device_u32(0) as u64 | (t.device_u32(4) as u64) << 32;
    (cid > 2 && cid < u32::MAX as u64).then_some(cid as u32)
}

/// 알림 줄이 "VM을 옮겼어요"라고 한 뒤: CID를 다시 읽어요.
pub fn reread_cid() -> Option<u32> {
    TRANSPORT.lock().as_ref().and_then(read_cid)
}

/// CPU들과 인터럽트 컨트롤러가 준비된 뒤 인터럽트를 열어요. 못 열면 false(태스크가 틱마다 확인해요).
pub fn start_irq() -> bool {
    let irq = MMIO_IRQ.load(Ordering::Relaxed);
    if irq != 0 {
        let ioapic = crate::ioapic::ACTIVE.load(Ordering::Relaxed);
        let reachable = irq < 16 || (ioapic && (irq as u32) < crate::ioapic::pins() && irq < 32);
        // 타이머 0, 키보드 1, PIC 연결선 2, 시리얼 4, 그리고 네트워크 카드의 선은 이미 주인이 있어요.
        if !reachable || matches!(irq, 1 | 2 | 4) || crate::nic::legacy_irq() == Some(irq) {
            serial_println!("[vsock] IRQ {}을 쓸 수 없어서 틱마다 확인해요", irq);
            return false;
        }
        // 이미 올라가 있던 선은 내려 둬야 다음에 올라가는 순간(가장자리)이 인터럽트가 돼요.
        ack();
        crate::interrupts::set_vsock_irq(irq);
        ack();
        return true;
    }
    if !MSIX.load(Ordering::Relaxed) || !crate::apic::present() {
        return false;
    }
    crate::interrupts::set_vsock_msix();
    if let Some(t) = TRANSPORT.lock().as_ref() {
        t.set_msix_entry(0, crate::smp::APIC_IDS[0].load(Ordering::Relaxed), crate::interrupts::VSOCK_MSIX_VECTOR);
    }
    true
}

fn ack() {
    if let Some(t) = TRANSPORT.lock().as_ref() {
        // 원인을 지우는 사이에 새 원인이 서면 선이 안 내려가요. 다 지워질 때까지(몇 번만) 봐요.
        for _ in 0..8 {
            if t.mmio_ack_interrupt() == 0 {
                break;
            }
        }
    }
}

/// 인터럽트 안에서: 선만 내려요(MSI-X는 할 일이 없어요). 패킷은 vsock 태스크가 처리해요.
pub fn on_interrupt() {
    INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    if MMIO_IRQ.load(Ordering::Relaxed) != 0 {
        ack();
    }
}

// ---------------------------------------------------------------------------
// 받기(vsock 태스크만 불러요)
// ---------------------------------------------------------------------------

impl Rx {
    fn post(&mut self, slot: u16) {
        let (hdr, _) = self.hdr;
        self.q.set_desc(2 * slot, hdr + slot as u64 * HDR_STRIDE, HDR as u32, DESC_WRITE | DESC_NEXT, 2 * slot + 1);
        self.q.set_desc(2 * slot + 1, self.data[slot as usize].0, DATA as u32, DESC_WRITE, 0);
        self.q.push(2 * slot);
        self.posted[slot as usize] = true;
    }
}

/// 받은 패킷 하나. 다 보면 rx_done(slot)으로 버퍼를 돌려줘요.
pub struct RxPacket {
    pub slot: u16,
    pub hdr: [u8; HDR],
    /// 장치가 쓴 데이터 길이(머리 뒤). 언제나 DATA 이하예요.
    pub len: usize,
    data: *const u8,
}

impl RxPacket {
    /// 데이터의 앞 n바이트를 q 뒤에 이어 붙여요. n은 len 이하여야 해요(넘으면 len까지만).
    pub fn append_to(&self, q: &mut alloc::collections::VecDeque<u8>, n: usize) {
        let n = n.min(self.len);
        // 이 자리는 rx_done을 부를 때까지 우리 것이라 다른 곳에서 고치지 않아요.
        q.extend(unsafe { core::slice::from_raw_parts(self.data, n) });
    }
}

pub fn rx_pop() -> Option<RxPacket> {
    let mut g = RX.lock();
    let rx = g.as_mut()?;
    // 한 번에 줄 크기만큼만 봐요(장치가 엉터리 번호를 끝없이 돌려줘도 여기 갇히지 않게).
    for _ in 0..rx.q.size {
        let (id, used) = rx.q.pop_used_wide()?;
        if id % 2 != 0 || !rx.posted.get(id as usize / 2).copied().unwrap_or(false) {
            BAD_USED.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let slot = (id / 2) as u16;
        rx.posted[slot as usize] = false;
        let used = used as usize;
        if used < HDR || used > HDR + DATA {
            BAD_USED.fetch_add(1, Ordering::Relaxed);
            rx.post(slot);
            continue;
        }
        let mut hdr = [0u8; HDR];
        let from = (rx.hdr.1 + slot as u64 * HDR_STRIDE) as *const u8;
        unsafe { core::ptr::copy_nonoverlapping(from, hdr.as_mut_ptr(), HDR) };
        RX_PACKETS.fetch_add(1, Ordering::Relaxed);
        return Some(RxPacket { slot, hdr, len: used - HDR, data: rx.data[slot as usize].1 as *const u8 });
    }
    None
}

pub fn rx_done(p: RxPacket) {
    if let Some(rx) = RX.lock().as_mut() {
        rx.post(p.slot);
    }
}

/// 돌려준 버퍼들을 장치에 보여 줘요.
pub fn rx_publish() {
    let kick = RX.lock().as_mut().and_then(|rx| {
        rx.q.publish();
        rx.q.kick_prepare().then(|| rx.q.notify_addr())
    });
    if let Some(k) = kick {
        k.send();
    }
}

impl Ev {
    fn post(&mut self, i: u16) {
        self.q.set_desc(i, self.buf.0 + i as u64 * 8, 8, DESC_WRITE, 0);
        self.q.push(i);
        self.posted[i as usize] = true;
    }
}

/// 알림 줄: "연결을 모두 끊으세요"(TRANSPORT_RESET, 번호 0)가 왔나요?
pub fn take_reset() -> bool {
    let mut g = EV.lock();
    let Some(ev) = g.as_mut() else { return false };
    let mut reset = false;
    for _ in 0..EV_SLOTS {
        let Some((id, used)) = ev.q.pop_used_wide() else { break };
        if id >= ev.q.size as u32 || !ev.posted[id as usize] {
            BAD_USED.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let what = unsafe { core::ptr::read_volatile((ev.buf.1 + id as u64 * 8) as *const u32) };
        reset |= used >= 4 && what == 0;
        ev.post(id as u16);
        ev.q.publish();
    }
    reset
}

/// 태스크가 잠들기 직전: 다음 일에 인터럽트를 달라고 해요. 그사이 이미 일이 생겼으면 true.
pub fn arm() -> bool {
    let rx = RX.lock().as_mut().is_some_and(|r| r.q.arm());
    let ev = EV.lock().as_mut().is_some_and(|e| e.q.arm());
    let tx = TX.lock().as_mut().is_some_and(|t| !t.waiters.is_empty() && t.q.arm());
    rx || ev || tx
}

/// 태스크가 깨어나 일하는 동안에는 받기 인터럽트가 필요 없어요.
pub fn disarm() {
    if let Some(r) = RX.lock().as_mut() {
        r.q.no_interrupts();
    }
}

// ---------------------------------------------------------------------------
// 보내기(아무 데서나. 연결 락을 쥔 채로 불러서 한 연결의 순서가 지켜져요)
// ---------------------------------------------------------------------------

impl Tx {
    /// 장치가 다 보낸 자리를 거둬요.
    fn reap(&mut self) {
        for _ in 0..self.q.size {
            let Some((id, _)) = self.q.pop_used_wide() else { break };
            let slot = id as usize / 2;
            if id % 2 != 0 || !self.busy.get(slot).copied().unwrap_or(false) {
                BAD_USED.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            self.busy[slot] = false;
            self.free.push(slot as u16);
        }
    }

    fn room(&self, prio: bool) -> bool {
        self.free.len() > if prio { 0 } else { TX_RESERVE }
    }
}

/// 패킷 하나를 줄에 올려요. prio는 커널 연결과 제어 패킷(남겨 둔 자리까지 써요).
/// Ok(Some(kick))이면 부른 쪽이 락을 놓은 뒤 kick.send()로 장치를 두드려요.
pub fn send(hdr: &[u8; HDR], data: &[u8], prio: bool) -> Result<Option<Kick>, TxError> {
    let mut g = TX.lock();
    let Some(tx) = g.as_mut() else { return Err(TxError::Full) };
    tx.reap();
    if !tx.room(prio) {
        return Err(TxError::Full);
    }
    let Some(slot) = tx.free.pop() else { return Err(TxError::Full) };
    let k = slot as usize;
    let n = data.len().min(DATA);
    if n > 0 {
        if tx.data[k].is_none() {
            tx.data[k] = virtio::dma_frame();
        }
        let Some((phys, virt)) = tx.data[k] else {
            tx.free.push(slot);
            return Err(TxError::NoMemory);
        };
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), virt as *mut u8, n) };
        tx.q.set_desc(2 * slot + 1, phys, n as u32, 0, 0);
    }
    let off = slot as u64 * HDR_STRIDE;
    unsafe { core::ptr::copy_nonoverlapping(hdr.as_ptr(), (tx.hdr.1 + off) as *mut u8, HDR) };
    let (flags, next) = if n > 0 { (DESC_NEXT, 2 * slot + 1) } else { (0, 0) };
    tx.q.set_desc(2 * slot, tx.hdr.0 + off, HDR as u32, flags, next);
    tx.busy[k] = true;
    tx.q.push(2 * slot);
    tx.q.publish();
    TX_PACKETS.fetch_add(1, Ordering::Relaxed);
    Ok(tx.q.kick_prepare().then(|| tx.q.notify_addr()))
}

/// 보낼 자리가 있나요?
pub fn tx_room(prio: bool) -> bool {
    TX.lock().as_mut().is_some_and(|tx| {
        tx.reap();
        tx.room(prio)
    })
}

/// 자리가 나면 id를 깨워 달라고 적어 둬요. 그새 자리가 났으면 적지 않고 true(바로 다시 해 보세요).
/// why가 NoMemory면 자리와 상관없이 적어요: 태스크가 가끔 확인할 때 깨워서 다시 해 보게 해요.
pub fn wait_tx(id: u64, prio: bool, why: TxError) -> bool {
    let mut g = TX.lock();
    let Some(tx) = g.as_mut() else { return false };
    if why == TxError::Full {
        tx.reap();
        if tx.room(prio) {
            return true;
        }
    }
    if !tx.waiters.contains(&(id, prio)) {
        tx.waiters.push((id, prio));
    }
    // 확인하고 인터럽트를 켜는 사이에 끝난 것이 있으면 다시 거둬 봐요.
    while why == TxError::Full && tx.q.arm() {
        tx.reap();
        if tx.room(prio) {
            tx.waiters.retain(|&w| w != (id, prio));
            return true;
        }
    }
    false
}

/// 자리가 났으면 기다리던 것들을 꺼내 줘요(vsock 태스크가 깨워요).
pub fn take_tx_waiters() -> Vec<u64> {
    let mut g = TX.lock();
    let Some(tx) = g.as_mut() else { return Vec::new() };
    if tx.waiters.is_empty() {
        return Vec::new();
    }
    tx.reap();
    // 남겨 둔 자리만 났으면 그 자리를 쓸 수 있는 것만 깨워요.
    let (all, some) = (tx.room(false), tx.room(true));
    let mut out = Vec::new();
    tx.waiters.retain(|&(id, prio)| {
        let go = all || (some && prio);
        if go {
            out.push(id);
        }
        !go
    });
    if tx.waiters.is_empty() {
        tx.q.no_interrupts();
    }
    out
}
