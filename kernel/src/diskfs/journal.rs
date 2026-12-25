//! (55단계) 저널: 쓰다가 전원이 나가도 디스크의 구조(비트맵, 표, 아이노드, 폴더)가 어긋나지 않게 해요.
//!
//! 이름 하나를 바꾸는 일도 디스크의 여러 블록을 고쳐요. 54단계까지는 블록마다 제자리에 바로 써서, 그 사이에 꺼지면 반만 된 채로
//! 남았어요. 이제 구조를 고치는 일은 먼저 메모리에서만 하고(put_block), 일 하나가 끝나면 바뀐 바이트들을 저널이라는 따로 떼어 둔
//! 자리에 기록 하나로 이어 써요. 기록이 온전히 있으면 그 일은 된 것이고, 아니면 처음부터 없던 일이에요. 제자리에는 나중에 모아서 써요
//! (checkpoint). 꺼졌다 켜지면 마운트할 때 저널의 기록을 차례대로 제자리에 다시 해요(replay).
//!
//!   저널 = 숨은 아이노드(어느 폴더에도 없고 uid가 LOG_UID)가 가진 블록들
//!   +------+--------+--------+--------+------------------------+
//!   | 머리 | 기록 n | 기록   | 기록   | 옛 기록(번호가 작아요)    |   머리: 여기서부터 몇 번 기록이 살아 있는지
//!   |      |        | n + 1  | n + 2  |                        |
//!   +------+--------+--------+--------+------------------------+
//!   기록 = 머리 64바이트(번호, 앞 기록의 검사값, 이 기록의 검사값, 길이) + 돌려준 블록 번호들 + (블록, 바뀐 구간들)
//!   작은 일은 기록 하나가 블록 하나(4 KiB)라서, 제자리에 여러 번 쓰던 때보다 디스크 요청이 적어요.
//!
//! 지키는 약속:
//!   - 시스템 호출이 끝나면 이름, 폴더, 권한은 장치에 가 있어요(전과 같아요). 장치의 쓰기 캐시까지 비우는 것은 fsync와 sync예요.
//!   - 파일 내용은 저널에 안 적고 제자리에 써요. 새로 받은 블록의 내용은 기록보다 먼저 장치에 가게 flush해요(ordered). 그래서
//!     꺼진 뒤 파일에 남의 내용이나 쓰레기가 보이지 않아요.
//!   - 돌려준 블록은 돌려준 일이 확실히 디스크에 간(기록 + flush) 다음에만 다시 써요(held). 안 그러면 그 일이 없던 일이 됐을 때
//!     옛 파일이나 폴더가 남의 내용을 가리켜요.
//!   - 돌려준 블록의 옛 기록은 다시 하지 않아요(기록의 "돌려준 블록" 표). 그 자리에 그새 파일 내용이 들어갔을 수 있어요.
//!   - 제자리에는 기록이 확실히 디스크에 간 다음에 쓰고, 저널은 제자리에 확실히 간 다음에 비워요. 구간은 "이 바이트들은 이 값"이라서
//!     몇 번을 다시 해도 같고, 제자리에 쓰다 찢어진 블록도 고쳐요.
//!   - 저널의 못 쓰는 블록은 건너뛰어요. 기록 하나가 저널보다 크면(아주 큰 파일의 되돌리기) 내용은 빈 블록에 두고 번호만 적어요.
//!
//! 저널이 켜진 디스크는 슈퍼블록의 버전이 3이에요: 저널을 모르는 옛 커널이 덜 끝난 디스크를 만지지 못하게요. 깔끔히 내리면 2로
//! 돌아와서 옛 커널도 읽어요. 자리가 없는 디스크는 저널 없이 54단계처럼 써요(다음 마운트 때 다시 만들어 봐요).

use super::*;

/// 저널 아이노드의 표시(보통 파일은 이 uid를 가질 일이 없어요)
pub(super) const LOG_UID: u32 = 0x4A4F_5552;
pub(super) const LOG_GID: u32 = 0x4D79_4653;
const HEAD_MAGIC: u64 = u64::from_le_bytes(*b"MyFSlogH");
const REC_MAGIC: u64 = u64::from_le_bytes(*b"MyFSlogR");
/// 기록 머리의 크기
const REC_HEAD: usize = 64;
/// 저널의 가장 작은 크기와 가장 큰 크기(블록)
const LOG_MIN: u32 = 8;
const LOG_MAX: u32 = 2048;
/// 이보다 작은 디스크에는 저널을 안 만들어요(1 MiB).
const DISK_MIN: u32 = 256;
/// 일을 시작할 때 바로 받을 수 있어야 하는 블록 수(폴더 블록 하나와 그 표들, 되돌리기 기록)
const SPARE: u32 = 8;
/// 저널에 못 쓰는 블록이 있으면 이만큼까지 건너뛰어 봐요.
const SKIPS: usize = 8;
/// 기록의 표시: 내용은 빈 블록들에 있어요.
const F_OUTSIDE: u32 = 1;
/// 기록 번호는 이보다 작아요(망가진 번호에 더하다 넘치지 않게).
const SEQ_MAX: u64 = 1 << 62;

/// 아직 저널에 안 적은 일들
#[derive(Default)]
struct Txn {
    /// 고친 블록 -> 고치기 전 내용(None이면 캐시에 없던 블록: 0에서 시작한 것으로 적어요)
    base: BTreeMap<u32, Option<Box<Block>>>,
    /// 돌려준 블록 가운데 저널에만 있던(제자리에는 옛 내용인) 것의 내용. 이 일들보다 먼저 checkpoint하면 써 둬야 해요.
    gone: BTreeMap<u32, Box<Block>>,
    /// 저널에 옛 기록이 있는데 돌려줬거나 제자리에 바로 덮은 블록
    revoked: BTreeSet<u32>,
    /// 기록보다 먼저 장치에 가야 하는 내용을 썼어요.
    ordered: bool,
}

pub(super) struct Log {
    /// 저널의 i번째 블록이 디스크의 몇 번인지(0번은 머리)
    map: Vec<u32>,
    /// 다음 기록을 쓸 자리
    at: usize,
    /// 다음 기록의 번호, 마지막 기록의 검사값
    seq: u64,
    chain: u64,
    txn: Txn,
    /// 저널에 기록이 있는 블록
    logged: BTreeSet<u32>,
    /// 제자리에 아직 안 쓴 블록(캐시에서 못 빠져요)
    pinned: BTreeSet<u32>,
    /// 큰 기록의 내용이 들어 있는 빈 블록
    outside: Vec<u32>,
}

/// 저널이 하는 일의 수(시험과 lsdisk용)
#[derive(Clone, Copy, Default, Debug)]
pub struct LogStats {
    pub blocks: u32,
    pub commits: u64,
    pub commit_blocks: u64,
    pub checkpoints: u64,
    pub outside: u64,
    pub flushes: u64,
}

/// 찢어진 기록을 알아보는 검사값(8바이트씩 곱하고 섞어요). 일부러 꾸민 것을 막는 용도가 아니에요.
fn mix(mut h: u64, bytes: &[u8]) -> u64 {
    for w in bytes.chunks_exact(8) {
        h = (h ^ u64::from_le_bytes([w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7]])).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        h ^= h >> 32;
    }
    h
}

/// 이어 쓰는 블록들
struct Pages {
    list: Vec<Box<Block>>,
    at: usize,
}

impl Pages {
    fn new(from: usize) -> Pages {
        Pages { list: vec![Box::new([0u8; BLOCK_SIZE])], at: from }
    }

    fn push(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            if self.at == BLOCK_SIZE {
                self.list.push(Box::new([0u8; BLOCK_SIZE]));
                self.at = 0;
            }
            let n = bytes.len().min(BLOCK_SIZE - self.at);
            self.list.last_mut().unwrap()[self.at..self.at + n].copy_from_slice(&bytes[..n]);
            self.at += n;
            bytes = &bytes[n..];
        }
    }

    fn len(&self) -> usize {
        (self.list.len() - 1) * BLOCK_SIZE + self.at
    }

    fn hash(&self) -> u64 {
        self.list.iter().fold(1, |h, p| mix(h, &p[..]))
    }
}

/// 바뀐 구간들 [시작, 끝)
fn changes(old: &[u8], new: &Block) -> Vec<(u16, u16)> {
    let mut out: Vec<(u16, u16)> = Vec::new();
    const STEP: usize = 32;
    for at in (0..BLOCK_SIZE).step_by(STEP) {
        let (a, b) = (&old[at..at + STEP], &new[at..at + STEP]);
        if a == b {
            continue;
        }
        let from = at + a.iter().zip(b).position(|(x, y)| x != y).unwrap_or(0);
        let to = at + STEP - a.iter().zip(b).rev().position(|(x, y)| x != y).unwrap_or(0);
        match out.last_mut() {
            Some(l) if from - l.1 as usize <= 8 => l.1 = to as u16,
            _ => out.push((from as u16, to as u16)),
        }
    }
    out
}

/// 살아 있는 기록 하나
struct Record {
    seq: u64,
    prev: u64,
    hash: u64,
    at: usize,
    blocks: usize,
}

impl DiskFs {
    // -----------------------------------------------------------------------
    // 일 하나 묶기
    // -----------------------------------------------------------------------

    /// f가 고치는 것을 한 덩어리로 만들어요: 꺼져도 다 되어 있거나 하나도 안 되어 있어요. 겹쳐 부르면 바깥 것이 끝날 때 적어요.
    pub(super) fn op<R>(&mut self, f: impl FnOnce(&mut Self) -> Result<R, SysError>) -> Result<R, SysError> {
        if self.depth == 0 && !self.ro {
            self.ready(SPARE)?;
        }
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        self.whole &= self.depth > 0;
        let done = self.commit();
        r.and_then(|v| done.map(|_| v))
    }

    /// 여러 일을 한 덩어리로: hold와 let_go 사이의 일은 let_go 때 한꺼번에 적혀요. 큰 커널 잠금을 쥔 짧은 동안만 써요.
    pub fn hold(&mut self) {
        if self.depth == 0 && !self.ro {
            let _ = self.ready(3 * SPARE); // 오류는 이어지는 일이 만나요.
        }
        self.depth += 1;
    }

    /// 묶는 동안: 여기서부터는 반만 적히면 안 돼요. 자리가 모자라도 도중에 적지 않고 ENOSPC를 돌려줘요. 묶은 것을 풀면 저절로 꺼져요.
    pub fn whole(&mut self, on: bool) {
        self.whole = on && self.depth > 0;
    }

    /// 큰 일을 묶기 전에: 블록 n개쯤을 바로 받을 수 있게, 돌려준 블록을 풀어 둬요(앞뒤가 맞는 때에만 불러요).
    pub fn prepare(&mut self, n: u32) -> Result<(), SysError> {
        self.ready(n)
    }

    pub fn let_go(&mut self) -> Result<(), SysError> {
        self.depth = self.depth.saturating_sub(1);
        self.whole &= self.depth > 0;
        self.commit()
    }

    /// 묶는 중인가요. 다른 태스크의 fsync는 끝날 때까지 기다려야 해요(반만 된 것을 적으면 안 돼요).
    pub fn is_held(&self) -> bool {
        self.depth > 0
    }

    /// 지금까지 한 일을 저널에 적어요(묶는 중이면 그 일이 끝날 때 적혀요).
    pub fn commit(&mut self) -> Result<(), SysError> {
        if self.depth > 0 {
            return Ok(());
        }
        self.commit_now()
    }

    /// 지금까지 한 일이 너무 크게 쌓였으면 적어요(내보내기 도중에).
    pub(super) fn commit_if_big(&mut self) -> Result<(), SysError> {
        if self.log.as_ref().is_some_and(|l| l.txn.base.len() >= 64 || self.linked >= 1024) { self.commit() } else { Ok(()) }
    }

    /// 아직 안 적은 일이 있나요
    pub(super) fn uncommitted(&self) -> bool {
        self.log.as_ref().is_some_and(|l| !l.txn.base.is_empty() || !l.txn.revoked.is_empty())
    }

    /// 블록 n개를 바로 받을 수 있게 해요. 돌려준 블록이 아직 묶여 있어서 모자라면 저널을 적고 flush해서 풀어요. 디스크의 모양이
    /// 앞뒤가 맞는 때에만 불러요.
    pub(super) fn ready(&mut self, n: u32) -> Result<(), SysError> {
        let outside = self.log.as_ref().map_or(0, |l| l.outside.len());
        let short = |s: &Self, more: usize| ((s.free_blocks as usize).saturating_sub(s.wait_txn.len() + s.wait_flush.len() + more)) < n as usize;
        if self.log.is_none() || !short(self, outside) {
            return Ok(());
        }
        if self.whole {
            return Err(SysError::NoSpace);
        }
        if !self.wait_txn.is_empty() || !self.wait_flush.is_empty() {
            self.commit_now()?;
            self.flush_device()?;
        }
        if outside > 0 && short(self, outside) {
            self.with_log(|s, l| s.checkpoint(l))?;
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 블록 고치기
    // -----------------------------------------------------------------------

    /// 구조 블록을 고쳐요. 저널이 있으면 메모리에서만 고치고 무엇이 바뀌었는지 기억해요.
    pub(super) fn put_block(&mut self, block: u32, data: &Block) -> Result<(), SysError> {
        if self.ro {
            return Err(SysError::ReadOnly);
        }
        if self.log.is_none() {
            return self.put_through(block, data);
        }
        self.clock += 1;
        let clock = self.clock;
        let old = match self.cache.get_mut(&block) {
            Some(e) => {
                e.used = clock;
                if e.data[..] == data[..] {
                    return Ok(());
                }
                e.pin = true;
                Some(core::mem::replace(&mut e.data, Box::new(*data)))
            }
            None => {
                self.remember(block, Box::new(*data));
                self.cache.get_mut(&block).unwrap().pin = true;
                None
            }
        };
        let log = self.log.as_mut().unwrap();
        log.pinned.insert(block);
        log.txn.base.entry(block).or_insert(old);
        Ok(())
    }

    /// 캐시와 디스크의 제자리에 바로 써요(슈퍼블록, 저널이 없는 디스크).
    pub(super) fn put_through(&mut self, block: u32, data: &Block) -> Result<(), SysError> {
        if self.ro {
            return Err(SysError::ReadOnly);
        }
        self.disk.write_sectors(block * SECTORS_PER_BLOCK, &data[..])?;
        self.clock += 1;
        match self.cache.get_mut(&block) {
            Some(e) => {
                e.data.copy_from_slice(data);
                e.used = self.clock;
            }
            None => self.remember(block, Box::new(*data)),
        }
        Ok(())
    }

    /// 이 블록의 캐시를 버려요. freed: 돌려주는 블록이에요(아니면 제자리에 곧 새 내용을 통째로 덮어요).
    pub(super) fn drop_block(&mut self, block: u32, freed: bool) {
        let e = self.cache.remove(&block);
        let Some(log) = self.log.as_mut() else { return };
        let base = log.txn.base.remove(&block);
        if log.pinned.remove(&block) && freed {
            let committed = match base {
                Some(old) => old,
                None => e.map(|e| e.data),
            };
            if let Some(c) = committed {
                log.txn.gone.insert(block, c);
            }
        }
        if log.logged.contains(&block) {
            log.txn.revoked.insert(block);
            log.txn.ordered |= !freed;
        }
    }

    /// 새로 받은 블록에 내용을 바로 썼어요: 그 블록을 가리키는 기록보다 먼저 장치에 가야 해요.
    pub(super) fn wrote_fresh(&mut self, blocks: usize) {
        if let Some(l) = self.log.as_mut() {
            l.txn.ordered = true;
            self.linked += blocks;
        }
    }

    /// 돌려준 블록들을 확실해질 때까지 묶어 둬요.
    pub(super) fn park(&mut self, list: &[u32]) {
        if self.log.is_some() {
            for &b in list {
                self.held[b as usize / 8] |= 1 << (b % 8);
            }
            self.wait_txn.extend_from_slice(list);
        }
    }

    /// 지금 받아도 되는 빈 블록인가요
    pub(super) fn takeable(&self, block: u32) -> bool {
        !self.bit(block) && self.held[block as usize / 8] & (1 << (block % 8)) == 0
    }

    fn unpark(held: &mut [u8], list: &mut Vec<u32>) {
        for b in core::mem::take(list) {
            held[b as usize / 8] &= !(1 << (b % 8));
        }
    }

    /// 장치의 쓰기 캐시를 비워요. 그때까지 적은 기록이 확실해져서, 묶어 둔 블록을 풀어요.
    pub fn flush_device(&mut self) -> Result<(), SysError> {
        self.disk.flush()?;
        self.log_stats.flushes += 1;
        // 그때까지 적은 기록이 확실해졌어요: 그 기록들이 돌려준 블록을 다시 써도 돼요.
        Self::unpark(&mut self.held, &mut self.wait_flush);
        self.saves_loose = false;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 적기(commit)
    // -----------------------------------------------------------------------

    fn with_log<R>(&mut self, f: impl FnOnce(&mut Self, &mut Log) -> Result<R, SysError>) -> Result<R, SysError> {
        let mut log = self.log.take().ok_or(SysError::Invalid)?;
        let r = f(self, &mut log);
        self.log = Some(log);
        r
    }

    /// 묶는 중이어도 지금 적어요. 못 적으면 한 일은 메모리에 그대로 있고, 다음에 다시 해 봐요.
    pub(super) fn commit_now(&mut self) -> Result<(), SysError> {
        if !self.uncommitted() || self.ro {
            return Ok(());
        }
        if self.whole {
            crate::serial_println!("[disk] violation: 반만 된 일을 저널에 적어요");
        }
        self.with_log(|s, l| s.write_record(l))
    }

    fn write_record(&mut self, log: &mut Log) -> Result<(), SysError> {
        // 표 하나로 만들어요: 돌려준 블록, 바뀐 구간.
        let mut out = Pages::new(REC_HEAD);
        for b in &log.txn.revoked {
            out.push(&b.to_le_bytes());
        }
        let zero = [0u8; BLOCK_SIZE / 8]; // 커널 스택을 아껴요.
        let mut changed = false;
        for (&b, base) in &log.txn.base {
            let Some(e) = self.cache.get(&b) else { continue };
            let list = match base {
                Some(old) => changes(&old[..], &e.data),
                None => {
                    let mut l = Vec::new();
                    for (i, part) in e.data.chunks_exact(zero.len()).enumerate() {
                        if *part != zero {
                            l.push(((i * zero.len()) as u16, ((i + 1) * zero.len()) as u16));
                        }
                    }
                    l
                }
            };
            if list.is_empty() && base.is_some() {
                continue;
            }
            changed = true;
            out.push(&b.to_le_bytes());
            out.push(&(list.len() as u16).to_le_bytes());
            out.push(&(base.is_none() as u16).to_le_bytes());
            for (from, to) in list {
                out.push(&from.to_le_bytes());
                out.push(&(to - from).to_le_bytes());
                out.push(&e.data[from as usize..to as usize]);
            }
        }
        if changed || !log.txn.revoked.is_empty() {
            let revoked = log.txn.revoked.len() as u32;
            let mut n = out.list.len();
            if n + 1 > log.map.len() {
                // 저널보다 커요: 내용은 빈 블록에 쓰고 번호만 적어요.
                self.checkpoint(log)?;
                let Some(small) = self.put_outside(log, &out)? else {
                    // 빈 자리도 없어요. 저널 없이 제자리에 바로 써요(여기서 꺼지면 54단계까지처럼 반만 될 수 있어요).
                    let txn = core::mem::take(&mut log.txn);
                    if let Err(e) = self.checkpoint(log) {
                        log.txn = txn; // 못 썼으면 아직 안 적은 일이에요.
                        return Err(e);
                    }
                    return self.settled(log);
                };
                out = small;
                n = out.list.len();
            }
            if log.at + n > log.map.len() {
                self.checkpoint(log)?;
            }
            if log.txn.ordered {
                self.flush_device()?;
                log.txn.ordered = false;
            }
            self.append(log, out, revoked)?;
        }
        log.logged.extend(log.txn.base.keys().copied());
        self.settled(log)
    }

    /// 지금까지 한 일을 다 적었어요.
    fn settled(&mut self, log: &mut Log) -> Result<(), SysError> {
        log.txn = Txn::default();
        self.linked = 0;
        self.saves_loose |= core::mem::take(&mut self.saves_new);
        self.wait_flush.append(&mut self.wait_txn);
        if log.pinned.len() > self.cache_limit / 2 {
            // 제자리에 안 쓴 블록이 캐시를 너무 차지해요. 적기는 이미 했으니 못 비워도 이 일은 된 거예요.
            let _ = self.checkpoint(log);
        }
        Ok(())
    }

    /// 기록 하나를 저널 끝에 이어 써요. 못 쓰는 블록이면 몇 칸 건너뛰어 봐요.
    fn append(&mut self, log: &mut Log, mut out: Pages, revoked: u32) -> Result<(), SysError> {
        let (len, n) = (out.len() as u32, out.list.len());
        let outside = if out.list[0][REC_HEAD - 1] != 0 { F_OUTSIDE } else { 0 };
        let h = &mut out.list[0][..REC_HEAD];
        h.fill(0);
        put_u64(h, 0, REC_MAGIC);
        put_u64(h, 8, log.seq);
        put_u64(h, 16, log.chain);
        put_u32(h, 32, len);
        put_u32(h, 36, n as u32);
        put_u32(h, 40, revoked);
        put_u32(h, 44, outside);
        let hash = out.hash();
        put_u64(&mut out.list[0][..], 24, hash);
        let refs: Vec<&Block> = out.list.iter().map(|p| &**p).collect();
        let mut failed = SysError::Io;
        for skip in 0..SKIPS {
            let at = log.at + skip;
            if at + n > log.map.len() {
                break;
            }
            match self.write_runs(&log.map[at..at + n], &refs) {
                Ok(()) => {
                    log.at = at + n;
                    log.seq += 1;
                    log.chain = hash;
                    self.log_stats.commits += 1;
                    self.log_stats.commit_blocks += n as u64;
                    return Ok(());
                }
                Err(e) => failed = e,
            }
        }
        Err(failed)
    }

    /// 큰 기록의 내용을 빈 블록에 써요. 그 번호들을 담은 기록을 돌려줘요. 빈 블록이 모자라면 None.
    fn put_outside(&mut self, log: &mut Log, body: &Pages) -> Result<Option<Pages>, SysError> {
        let need = body.list.len();
        if (self.room() as usize) < need {
            return Ok(None);
        }
        let free: Vec<u32> = (self.sb.data_start..self.sb.total_blocks).filter(|&b| self.takeable(b)).take(need).collect();
        let mut small = Pages::new(REC_HEAD);
        if free.len() < need || (8 + need * 4).div_ceil(BLOCK_SIZE) + 2 > log.map.len() {
            return Ok(None);
        }
        let refs: Vec<&Block> = body.list.iter().map(|p| &**p).collect();
        self.write_runs(&free, &refs)?;
        log.txn.ordered = true;
        small.push(&body.hash().to_le_bytes());
        small.push(&(body.len() as u32).to_le_bytes());
        for b in &free {
            small.push(&b.to_le_bytes());
            self.held[*b as usize / 8] |= 1 << (b % 8);
        }
        log.outside.extend(free);
        small.list[0][REC_HEAD - 1] = 1; // append가 봐요.
        self.log_stats.outside += 1;
        Ok(Some(small))
    }

    /// 블록 번호들에 내용을 써요. 이어진 번호는 요청 하나로요(128 KiB까지).
    fn write_runs(&self, place: &[u32], pages: &[&Block]) -> Result<(), SysError> {
        let mut at = 0;
        while at < place.len() {
            let run = (1..(place.len() - at).min(BATCH)).find(|&k| place[at + k] != place[at] + k as u32).unwrap_or((place.len() - at).min(BATCH));
            self.disk.write_pages(place[at] * SECTORS_PER_BLOCK, &pages[at..at + run])?;
            at += run;
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 제자리에 쓰고 저널 비우기(checkpoint)
    // -----------------------------------------------------------------------

    /// 적은 것을 모두 제자리에 쓰고 저널을 비워요. 아직 안 적은 일(txn)은 고치기 전 내용으로 써요. 안 되면 저널은 그대로예요.
    fn checkpoint(&mut self, log: &mut Log) -> Result<(), SysError> {
        self.flush_device()?; // 기록이 먼저예요.
        let mut place: Vec<u32> = Vec::new();
        let mut pages: Vec<&Block> = Vec::new();
        let mut all: BTreeMap<u32, &Block> = log.txn.gone.iter().map(|(&b, p)| (b, &**p)).collect();
        for &b in &log.pinned {
            let page = match log.txn.base.get(&b) {
                Some(Some(old)) => Some(&**old),
                Some(None) => None, // 적은 적이 없는 블록이에요.
                None => self.cache.get(&b).map(|e| &*e.data),
            };
            all.extend(page.map(|p| (b, p)));
        }
        for (b, p) in all {
            place.push(b);
            pages.push(p);
        }
        self.write_runs(&place, &pages)?;
        self.disk.flush()?;
        self.write_head(log)?;
        self.disk.flush()?;
        self.log_stats.checkpoints += 1;
        self.log_stats.flushes += 2;
        log.at = 1;
        log.logged.clear();
        log.txn.revoked.clear();
        log.txn.gone.clear();
        for b in core::mem::take(&mut log.pinned) {
            if log.txn.base.contains_key(&b) {
                log.pinned.insert(b);
            } else if let Some(e) = self.cache.get_mut(&b) {
                e.pin = false;
            }
        }
        Self::unpark(&mut self.held, &mut log.outside);
        Ok(())
    }

    /// 저널이 꽤 찼으면 한가할 때(writeback 태스크) 미리 비워 둬요.
    pub fn tidy(&mut self) -> Result<(), SysError> {
        if self.ro || self.depth > 0 || !self.log.as_ref().is_some_and(|l| l.at * 2 > l.map.len()) {
            return Ok(());
        }
        self.commit_now()?;
        self.with_log(|s, l| s.checkpoint(l))
    }

    /// 머리: 다음 기록의 번호부터 살아 있어요(지금 저널에 있는 것은 모두 옛것이에요).
    fn write_head(&self, log: &Log) -> Result<(), SysError> {
        let mut b = Box::new([0u8; BLOCK_SIZE]);
        put_u64(&mut b[..], 0, HEAD_MAGIC);
        put_u64(&mut b[..], 8, log.seq);
        put_u64(&mut b[..], 16, log.chain);
        let h = mix(2, &b[..24]);
        put_u64(&mut b[..], 24, h);
        self.disk.write_sectors(log.map[0] * SECTORS_PER_BLOCK, &b[..])?;
        Ok(())
    }

    /// 깔끔히 내리기 전에: 모두 적고 제자리에 쓰고 저널을 비워요.
    pub(super) fn close_log(&mut self) -> Result<(), SysError> {
        if self.log.is_none() {
            return self.flush_device();
        }
        self.commit_now()?;
        self.with_log(|s, l| s.checkpoint(l))
    }

    pub fn log_stats(&self) -> LogStats {
        LogStats { blocks: self.log.as_ref().map_or(0, |l| l.map.len() as u32), ..self.log_stats }
    }

    // -----------------------------------------------------------------------
    // 만들기, 열기, 다시 하기
    // -----------------------------------------------------------------------

    /// 저널이 없는 디스크(54단계까지의 디스크, 막 포맷한 디스크)에 저널을 만들어요. 자리가 없으면 false. 도중에 꺼지면 이름 없는
    /// 아이노드가 남아서 다음 마운트가 치우고 다시 만들어요.
    pub(super) fn make_log(&mut self) -> Result<bool, SysError> {
        if self.sb.total_blocks < DISK_MIN || self.free_inodes == 0 {
            return Ok(false);
        }
        let mut size = (self.sb.total_blocks / 64).clamp(LOG_MIN * 2, LOG_MAX);
        // 남은 자리의 8분의 1까지만 써요.
        while size > LOG_MIN && self.room() / 8 < size {
            size /= 2;
        }
        if size < LOG_MIN || self.room() / 8 < size {
            return Ok(false);
        }
        let mut n = Inode::new(S_IFREG, LOG_UID, LOG_GID);
        n.nlink = 0;
        let ino = self.alloc_inode(&n)?;
        let map = self.undo_alloc(size as usize)?;
        static ZERO: Block = [0; BLOCK_SIZE];
        let refs = [&ZERO; BATCH];
        for part in map.chunks(BATCH) {
            self.write_runs(part, &refs[..part.len()])?;
        }
        let list: Vec<(usize, u32)> = map.iter().enumerate().map(|(i, &b)| (i, b)).collect();
        self.undo_link(&mut n, &list, &map).1?;
        let now = Time::now();
        let log = Log {
            map, at: 1, seq: (now.sec as u64) << 20 | 1, chain: now.nsec as u64, txn: Txn::default(), logged: BTreeSet::new(), pinned: BTreeSet::new(), outside: Vec::new(),
        };
        self.write_head(&log)?;
        n.nlink = 1;
        n.size = size as u64 * BLOCK_SIZE as u64;
        self.write_inode(ino, &n)?;
        self.disk.flush()?;
        self.sb.journal = ino;
        self.log = Some(log);
        Ok(true)
    }

    /// 저널 아이노드처럼 생겼나요
    pub(super) fn is_log(n: &Inode) -> bool {
        n.mode == S_IFREG && n.uid == LOG_UID && n.gid == LOG_GID && n.nlink == 1
    }

    /// 저널을 열어요. 저널이 아니거나 망가졌으면 None.
    pub(super) fn open_log(&mut self, ino: u32) -> Result<bool, SysError> {
        let mut n = self.read_inode(ino)?;
        let blocks = n.size / BLOCK_SIZE as u64;
        if !Self::is_log(&n) || blocks < LOG_MIN as u64 || blocks > LOG_MAX as u64 {
            return Ok(false);
        }
        let mut map = Vec::new();
        for i in 0..blocks as usize {
            match self.block_of(&mut n, i, false)? {
                Some((b, _)) if b >= self.sb.data_start && b < self.sb.total_blocks => map.push(b),
                _ => return Ok(false),
            }
        }
        let mut b = vec![0u8; BLOCK_SIZE];
        self.disk.read_sectors(map[0] * SECTORS_PER_BLOCK, &mut b)?;
        if get_u64(&b, 0) != HEAD_MAGIC || get_u64(&b, 24) != mix(2, &b[..24]) || get_u64(&b, 8) >= SEQ_MAX {
            return Ok(false);
        }
        self.log = Some(Log {
            map, at: 1, seq: get_u64(&b, 8), chain: get_u64(&b, 16), txn: Txn::default(), logged: BTreeSet::new(), pinned: BTreeSet::new(), outside: Vec::new(),
        });
        Ok(true)
    }

    /// 저널의 기록 하나를 읽어요. 온전하지 않으면 None.
    fn read_record(&self, log: &Log, at: usize) -> Result<Option<(Record, Vec<u8>)>, SysError> {
        let read = |list: &[u32]| -> Result<Vec<u8>, SysError> {
            let mut out = vec![0u8; list.len() * BLOCK_SIZE];
            let mut i = 0;
            while i < list.len() {
                let run = (1..(list.len() - i).min(READAHEAD)).find(|&k| list[i + k] != list[i] + k as u32).unwrap_or((list.len() - i).min(READAHEAD));
                self.disk.read_sectors(list[i] * SECTORS_PER_BLOCK, &mut out[i * BLOCK_SIZE..(i + run) * BLOCK_SIZE])?;
                i += run;
            }
            Ok(out)
        };
        let Ok(mut b) = read(&log.map[at..at + 1]) else { return Ok(None) }; // 못 읽는 블록은 건너뛰어요.
        let (n, len) = (get_u32(&b, 36) as usize, get_u32(&b, 32) as usize);
        if get_u64(&b, 0) != REC_MAGIC || !(log.seq..SEQ_MAX).contains(&get_u64(&b, 8)) || n == 0 || at + n > log.map.len() || len < REC_HEAD || len > n * BLOCK_SIZE {
            return Ok(None);
        }
        if n > 1 {
            b.extend(read(&log.map[at + 1..at + n])?);
        }
        let hash = get_u64(&b, 24);
        put_u64(&mut b, 24, 0);
        if mix(1, &b) != hash {
            return Ok(None);
        }
        let rec = Record { seq: get_u64(&b, 8), prev: get_u64(&b, 16), hash, at, blocks: n };
        if get_u32(&b, 44) & F_OUTSIDE == 0 {
            b.truncate(len);
            return Ok(Some((rec, b)));
        }
        // 내용이 빈 블록들에 있어요.
        if len < REC_HEAD + 12 {
            return Ok(None);
        }
        let (want, total) = (get_u64(&b, REC_HEAD), get_u32(&b, REC_HEAD + 8) as usize);
        let list: Vec<u32> = b[REC_HEAD + 12..len].chunks_exact(4).map(|c| get_u32(c, 0)).collect();
        if list.iter().any(|&x| x < self.sb.data_start || x >= self.sb.total_blocks) || total > list.len() * BLOCK_SIZE || total < REC_HEAD {
            return Ok(None);
        }
        let mut body = read(&list)?;
        if mix(1, &body) != want {
            return Ok(None);
        }
        body[..REC_HEAD].copy_from_slice(&b[..REC_HEAD]);
        body.truncate(total);
        Ok(Some((rec, body)))
    }

    /// 꺼지기 전에 적어 둔 일들을 캐시에 다시 해요. 다시 한 기록 수를 돌려줘요. 제자리에 쓰는 것은 부른 쪽이(rw면) checkpoint로 해요.
    pub(super) fn replay(&mut self) -> Result<usize, SysError> {
        self.with_log(|s, log| {
            // 1. 온전한 기록을 모두 찾고, 번호와 앞 기록의 검사값이 이어지는 줄을 골라요.
            let mut found: Vec<Record> = Vec::new();
            let mut revoked: BTreeMap<u64, Vec<u32>> = BTreeMap::new();
            let mut at = 1;
            while at < log.map.len() {
                match s.read_record(log, at)? {
                    Some((r, body)) => {
                        let n = (get_u32(&body, 40) as usize).min((body.len() - REC_HEAD) / 4);
                        revoked.insert(r.hash, body[REC_HEAD..REC_HEAD + n * 4].chunks_exact(4).map(|c| get_u32(c, 0)).collect());
                        at += r.blocks;
                        found.push(r);
                    }
                    None => at += 1,
                }
            }
            let mut chain: Vec<&Record> = Vec::new();
            let (mut seq, mut prev) = (log.seq, log.chain);
            loop {
                // 같은 번호가 둘이면(적다가 오류가 나서 뒤에 다시 적은 것) 뒤 기록이 이어지는 쪽, 아니면 나중에 적은 쪽이에요.
                let next = found.iter().filter(|r| r.seq == seq && r.prev == prev).max_by_key(|r| (found.iter().any(|x| x.seq == seq + 1 && x.prev == r.hash), r.at));
                let Some(r) = next else { break };
                (seq, prev) = (seq + 1, r.hash);
                chain.push(r);
            }
            // 2. 블록마다 마지막으로 돌려준 때. 그때까지의 기록은 다시 하지 않아요.
            let mut dead: BTreeMap<u32, u64> = BTreeMap::new();
            for r in &chain {
                for &b in &revoked[&r.hash] {
                    dead.insert(b, r.seq);
                }
            }
            // 3. 차례대로 다시 해요. 기록 r이 돌려준 블록이라도 r 안에서 새로 적은 것은 살아 있어요.
            for r in &chain {
                let (_, body) = s.read_record(log, r.at)?.ok_or(SysError::Io)?;
                s.redo(log, &body, |b| dead.get(&b).is_some_and(|&d| r.seq < d))?;
                log.at = r.at + r.blocks;
            }
            log.seq = seq;
            log.chain = prev;
            Ok(chain.len())
        })
    }

    fn redo(&mut self, log: &mut Log, body: &[u8], skip: impl Fn(u32) -> bool) -> Result<(), SysError> {
        let mut at = REC_HEAD + get_u32(body, 40) as usize * 4;
        let take = |at: &mut usize, n: usize| -> Result<usize, SysError> {
            let from = *at;
            *at += n;
            if *at <= body.len() { Ok(from) } else { Err(SysError::Io) }
        };
        let half = |i: usize| u16::from_le_bytes([body[i], body[i + 1]]) as usize;
        while at < body.len() {
            let i = take(&mut at, 8)?;
            let (b, ranges, zero) = (get_u32(body, i), half(i + 4), half(i + 6) != 0);
            if b == 0 || b >= self.sb.total_blocks {
                return Err(SysError::Io);
            }
            let skip = skip(b);
            let mut page = if skip || zero { Box::new([0u8; BLOCK_SIZE]) } else { self.get_block(b)? };
            for _ in 0..ranges {
                let r = take(&mut at, 4)?;
                let (from, len) = (half(r), half(r + 2));
                let data = take(&mut at, len)?;
                page.get_mut(from..from + len).ok_or(SysError::Io)?.copy_from_slice(&body[data..data + len]);
            }
            if !skip {
                self.cache.remove(&b);
                self.remember(b, page);
                self.cache.get_mut(&b).unwrap().pin = true;
                log.pinned.insert(b);
                log.logged.insert(b);
            }
        }
        // 저널을 비우지는 않고(기록이 아직 필요해요) 캐시만 덜어요: 제자리에 써 두면 못 박을 까닭이 없어요.
        if !self.ro && log.pinned.len() > CACHE_BLOCKS / 2 {
            let place: Vec<u32> = log.pinned.iter().copied().collect();
            let pages: Vec<&Block> = place.iter().map(|b| &*self.cache[b].data).collect();
            self.write_runs(&place, &pages)?;
            for b in core::mem::take(&mut log.pinned) {
                self.cache.get_mut(&b).unwrap().pin = false;
            }
        }
        Ok(())
    }
}
