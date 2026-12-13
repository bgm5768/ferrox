//! ARP: "이 IP 주소를 쓰는 컴퓨터의 MAC 주소가 뭐예요?"
//!
//! 이더넷 카드는 IP 주소를 몰라요. 프레임을 보내려면 상대의 MAC 주소(카드마다 붙은 6바이트 번호)가
//! 필요해요. 그래서 모두에게(브로드캐스트) 물어봐요.
//!
//!   나 -> 모두:   "10.0.2.2 가진 분? 저는 10.0.2.15, 52:54:00:12:34:56 이에요"   (요청, op 1)
//!   10.0.2.2 -> 나: "저예요. 52:55:0a:00:02:02 예요"                            (응답, op 2)
//!
//! 알아낸 짝은 캐시(표)에 적어 두고 한동안 다시 묻지 않아요. 답을 기다리는 동안 보내려던 패킷은
//! 줄 세워 두었다가 답이 오면 한꺼번에 보내요. 1초마다 다시 묻고, 세 번 묻고도 답이 없으면
//! 포기하고 그 패킷들을 버려요("host unreachable").
//!
//! ARP 패킷(28바이트)
//!   0~1 하드웨어 종류(이더넷 1)  2~3 프로토콜 종류(IPv4 0x0800)  4 MAC 길이 6  5 IP 길이 4
//!   6~7 op(1 요청, 2 응답)  8~13 보낸 쪽 MAC  14~17 보낸 쪽 IP  18~23 받는 쪽 MAC  24~27 받는 쪽 IP

use super::wire::{self, be16, ip_at, mac_at, Ipv4, Mac, BROADCAST_MAC};
use super::{now_ticks, ETH_ARP, ETH_IPV4, STATS};
use crate::lock::IrqLock;
use core::sync::atomic::Ordering;
use alloc::vec::Vec;

const OP_REQUEST: u16 = 1;
const OP_REPLY: u16 = 2;

/// 캐시에 둘 최대 칸 수
const MAX_ENTRIES: usize = 32;
/// 이만큼 지난 짝은 다시 물어봐요(10분). 그사이 그 IP를 다른 컴퓨터가 쓰게 됐을 수도 있으니까요.
const LIFETIME_TICKS: u64 = 10 * 60 * 100;
/// 답이 없으면 1초 뒤에 다시 물어요. 세 번까지.
const RETRY_TICKS: u64 = 100;
const MAX_TRIES: u8 = 3;
/// 한 주소의 답을 기다리며 줄 세워 둘 패킷 수
const MAX_QUEUED: usize = 8;

pub struct Entry {
    pub ip: Ipv4,
    pub mac: Mac,
    pub updated: u64,
}

/// 답을 기다리는 주소 하나
pub struct Waiting {
    pub ip: Ipv4,
    tries: u8,
    next_try: u64,
    packets: Vec<Vec<u8>>,
}

pub struct Arp {
    pub entries: Vec<Entry>,
    pub waiting: Vec<Waiting>,
    /// 세 번 물어도 답이 없었던 주소와 그때 시각(ping이 "host unreachable"을 알리려고 봐요)
    pub failed: Vec<(Ipv4, u64)>,
    pub requests_sent: u64,
    pub replies_sent: u64,
}

impl Arp {
    pub const fn new() -> Arp {
        Arp { entries: Vec::new(), waiting: Vec::new(), failed: Vec::new(), requests_sent: 0, replies_sent: 0 }
    }

    pub fn lookup(&self, ip: Ipv4) -> Option<Mac> {
        let now = now_ticks();
        self.entries.iter().find(|e| e.ip == ip && now - e.updated < LIFETIME_TICKS).map(|e| e.mac)
    }

    /// 짝을 적어요. 이미 있으면 고치고, 표가 꽉 찼으면 가장 오래된 칸을 지워요.
    fn insert(&mut self, ip: Ipv4, mac: Mac, now: u64) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.ip == ip) {
            e.mac = mac;
            e.updated = now;
            return;
        }
        if self.entries.len() >= MAX_ENTRIES {
            let oldest = (0..self.entries.len()).min_by_key(|&i| self.entries[i].updated).unwrap();
            self.entries.remove(oldest);
        }
        self.entries.push(Entry { ip, mac, updated: now });
    }

    /// ip 주소에 대해 "답 없음"이 since 이후에 기록됐나요?
    pub fn failed_since(&self, ip: Ipv4, since: u64) -> bool {
        self.failed.iter().any(|&(f, at)| f == ip && at >= since)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// ARP 패킷 하나를 만들어 보내요.
/// (17단계) ARP 표는 NET 락 밖으로 나왔어요. TCP가 NET 락 없이 보낼 때도 MAC 주소를 찾아야 하거든요.
pub static ARP_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("arp", crate::lock::rank::ARP);
pub static ARP: IrqLock<Arp> = IrqLock::named(&ARP_CLASS, Arp::new());

/// ARP 표를 잠깐 빌려요.
pub fn with<R>(f: impl FnOnce(&mut Arp) -> R) -> R {
    f(&mut ARP.lock())
}

/// ARP 패킷 하나를 만들어 보내요.
fn send(op: u16, target_mac: Mac, target_ip: Ipv4, frame_dst: Mac) {
    let mut p = Vec::with_capacity(28);
    wire::push16(&mut p, 1); // 이더넷
    wire::push16(&mut p, ETH_IPV4);
    p.extend_from_slice(&[6, 4]);
    wire::push16(&mut p, op);
    p.extend_from_slice(&super::mac());
    p.extend_from_slice(&super::config().ip);
    p.extend_from_slice(&target_mac);
    p.extend_from_slice(&target_ip);
    super::send_frame(frame_dst, ETH_ARP, &p);
}

fn send_request(ip: Ipv4) {
    ARP.lock().requests_sent += 1;
    send(OP_REQUEST, [0; 6], ip, BROADCAST_MAC);
}

/// MAC 주소를 모르는 곳으로 갈 IP 패킷: 줄 세워 두고 ARP로 물어봐요. 답이 오면 한꺼번에 보내요.
pub fn queue_and_ask(ip: Ipv4, packet: Vec<u8>) {
    let now = now_ticks();
    {
        let mut arp = ARP.lock();
        if let Some(mac) = arp.lookup(ip) {
            // 그사이 답이 왔어요.
            drop(arp);
            super::send_frame(mac, ETH_IPV4, &packet);
            return;
        }
        if let Some(w) = arp.waiting.iter_mut().find(|w| w.ip == ip) {
            if w.packets.len() < MAX_QUEUED {
                w.packets.push(packet);
            }
            return;
        }
        arp.waiting.push(Waiting { ip, tries: 1, next_try: now + RETRY_TICKS, packets: alloc::vec![packet] });
    }
    send_request(ip);
}

/// 받은 ARP 패킷 처리. 질문이 나에게 온 것이면 답하고, 보낸 쪽의 MAC은 표에 적어 둬요.
pub fn receive(data: &[u8]) {
    STATS.arp_in.fetch_add(1, Ordering::Relaxed);
    if data.len() < 28 || be16(data, 0) != 1 || be16(data, 2) != ETH_IPV4 || data[4] != 6 || data[5] != 4 {
        STATS.dropped.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let op = be16(data, 6);
    let sender_mac = mac_at(data, 8);
    let sender_ip = ip_at(data, 14);
    let target_ip = ip_at(data, 24);
    let now = now_ticks();
    let config = super::config();
    let me = config.ip;
    let mut flush = None;
    let mut reply = false;
    {
        let mut arp = ARP.lock();
        let known = arp.entries.iter().any(|e| e.ip == sender_ip);
        if sender_ip != [0; 4] && (known || (config.configured() && target_ip == me)) {
            arp.insert(sender_ip, sender_mac, now);
            if let Some(i) = arp.waiting.iter().position(|w| w.ip == sender_ip) {
                flush = Some(arp.waiting.remove(i));
            }
        }
        if op == OP_REQUEST && config.configured() && target_ip == me {
            arp.replies_sent += 1;
            reply = true;
        }
    }
    // 이 주소로 가려고 기다리던 패킷들을 이제 보내요(ARP 락을 놓은 뒤에).
    if let Some(waiting) = flush {
        for packet in waiting.packets {
            super::send_frame(sender_mac, ETH_IPV4, &packet);
        }
    }
    if reply {
        send(OP_REPLY, sender_mac, sender_ip, sender_mac);
    }
}

/// 답이 없는 질문은 1초마다 다시, 3번 넘게 답이 없으면 기다리던 패킷을 버려요.
pub fn poll(now: u64) {
    let mut ask = Vec::new();
    let mut gave_up = false;
    {
        let mut arp = ARP.lock();
        if arp.waiting.is_empty() {
            return;
        }
        let mut give_up = Vec::new();
        for w in arp.waiting.iter_mut() {
            if now >= w.next_try {
                if w.tries >= MAX_TRIES {
                    give_up.push(w.ip);
                } else {
                    w.tries += 1;
                    w.next_try = now + RETRY_TICKS;
                    ask.push(w.ip);
                }
            }
        }
        if !give_up.is_empty() {
            arp.waiting.retain(|w| !give_up.contains(&w.ip));
            for ip in give_up {
                crate::serial_println!("[arp] {} 에서 답이 없어요. 기다리던 패킷을 버려요.", wire::IpFmt(ip));
                arp.failed.retain(|(f, _)| *f != ip);
                arp.failed.push((ip, now));
                if arp.failed.len() > 8 {
                    arp.failed.remove(0);
                }
            }
            gave_up = true;
        }
    }
    for ip in ask {
        send_request(ip);
    }
    if gave_up {
        super::wake_users(); // ping이 기다리고 있다면 "host unreachable"을 알려 줄 수 있게
    }
}
