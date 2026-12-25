//! (54단계) 파일 내용 쓰기를 모아서 디스크에 보내요.
//!
//! 53단계까지는 쓰기 시스템 호출이 블록(4 KiB)마다 디스크에 세 번(비트맵, 표나 아이노드, 내용) 쓰고 기다렸어요.
//! 이제 보통 파일의 내용은 메모리의 "더러운 페이지"에 먼저 담고, 나중에 여러 블록을 한꺼번에 내보내요.
//!
//!   write()  -> 페이지에 담기. 새 블록이 필요하면 자리만 세어 둬요(reserved). 디스크는 읽기만 해요.
//!   내보내기 -> 이어진 빈 블록을 한 번에 받고(비트맵 한 번), 내용을 큰 요청으로 쓰고, 표와 아이노드를 한 번씩 써요.
//!
//! 내보내는 때: 더러운 지 1초쯤 뒤(vfs.rs의 writeback 태스크), 너무 많이 쌓였을 때(쓰는 프로그램이 직접), fsync·sync·umount·
//! 끄기, O_SYNC 쓰기, 이름 바꾸기 앞, 비우고 다시 쓴 파일을 닫을 때(작으면 바로).
//!
//! 지키는 약속:
//!   - 이름, 디렉터리, 권한, 링크 수, 크기 줄이기는 전처럼 그 자리에서 디스크에 써요. 늦어지는 것은 파일에 쓴 내용과 늘어난 크기뿐이에요.
//!   - 순서는 비트맵 -> 내용 -> 표 -> 아이노드. 도중에 꺼지면 파일은 짧은 채로 남아요. 남이 쓰던 블록의 내용이 보이는 일은 없어요.
//!   - 자리는 write() 때 표 블록까지 정확히 세어 둬요. 그래서 디스크가 차면 write()가 바로 ENOSPC를 내고, 나중에 내보낼 때 모자라지 않아요.
//!   - 더러운 페이지가 있는 파일의 디스크 쪽 블록을 만지는 일(크기 바꾸기, fallocate, 되돌리기)은 먼저 그 파일을 내보내요(settle).
//!   - 입출력 오류가 나면 페이지를 버리지 않아요. fsync와 다음 쓰기가 오류를 알리고, 다음에 다시 해 봐요.

use super::*;
use alloc::collections::BTreeSet;

/// 한 번에 내보내는 페이지 수(128 KiB, virtio-blk 요청 하나). 이만큼마다 디스크 락을 놓아요.
pub const BATCH: usize = 32;
/// flush_step 한 번에 내보내는 파일 수
const STEP_FILES: usize = 4;
/// 메모리가 이보다 적게 남으면 모으지 않고 바로 내보내요.
const LOW_MEMORY: u64 = 2 * 1024 * 1024;
/// 새로 받아야 할 표의 이름: 0 = 간접, j + 1 = 이중 간접의 j번째, TOP = 이중 간접
const TOP: u32 = u32::MAX;

struct Page {
    data: Box<Block>,
    /// 디스크에 아직 자리가 없어요(구멍이거나 파일 끝 뒤).
    fresh: bool,
}

/// 파일 하나의 아직 안 내보낸 내용
pub(super) struct Dirty {
    size: u64,
    mtime: Time,
    ctime: Time,
    pages: BTreeMap<u32, Page>,
    /// 새 페이지들 때문에 받아야 할 표
    tables: BTreeSet<u32>,
    /// 처음 더러워진 때(DiskFs::epoch)
    epoch: u64,
    /// 마지막으로 내보내 본 차례(DiskFs::rounds). 작은 것부터 돌아가며 내보내요.
    round: u64,
    /// 블록은 받았는데 표나 아이노드를 못 적은 자리: 페이지 번호나 TABLE | 표 이름 -> 블록. 다음에 다시 할 때 그대로 써요.
    given: BTreeMap<u64, u32>,
    /// 마지막으로 쓴 뒤에, 쓰려고 연 프로그램이 닫았어요(다 쓴 파일로 봐요).
    finished: bool,
}

/// Dirty::given에서 표를 가리키는 표시
const TABLE: u64 = 1 << 32;

impl Dirty {
    /// 아직 비트맵에서 안 받은(맡아 두기만 한) 블록 수
    fn owed(&self) -> u32 {
        (self.pages.values().filter(|p| p.fresh).count() + self.tables.len() - self.given.len()) as u32
    }
}

/// index번째 자리의 (표 이름, 표 안의 칸)
fn table_of(index: u32) -> Option<(u32, usize)> {
    let i = index as usize;
    if i < DIRECT {
        None
    } else if i < DIRECT + PTRS {
        Some((0, i - DIRECT))
    } else {
        let i = i - DIRECT - PTRS;
        Some((1 + (i / PTRS) as u32, i % PTRS))
    }
}

impl DiskFs {
    /// 새로 받을 수 있는 블록 수(남이 맡아 둔 자리는 빼요)
    pub(super) fn room(&self) -> u32 {
        self.free_blocks.saturating_sub(self.reserved)
    }

    /// 아직 안 내보낸 바이트(/proc/meminfo의 Dirty)
    pub fn dirty_bytes(&self) -> u64 {
        (self.dirty_pages * BLOCK_SIZE) as u64
    }

    /// 아직 안 내보낸 크기와 시각(없으면 디스크의 아이노드가 맞아요)
    pub(super) fn newest(&self, ino: u32, n: &mut Inode) {
        if let Some(d) = self.dirty.get(&ino) {
            n.size = d.size;
            n.mtime = d.mtime;
            n.ctime = later(n.ctime, d.ctime);
        }
    }

    /// setattr이 시각을 정하면 내보낼 때 옛 시각으로 덮지 않게 해요.
    pub(super) fn dirty_times(&mut self, ino: u32, mtime: Option<Time>) {
        if let (Some(d), Some(t)) = (self.dirty.get_mut(&ino), mtime) {
            d.mtime = t;
        }
    }

    // -----------------------------------------------------------------------
    // 담기, 읽기
    // -----------------------------------------------------------------------

    pub(super) fn write_dirty(&mut self, ino: u32, mut n: Inode, offset: u64, bytes: &[u8]) -> Result<usize, SysError> {
        if self.ro {
            return Err(SysError::ReadOnly);
        }
        let end = offset.checked_add(bytes.len() as u64).ok_or(SysError::FileTooBig)?;
        if end > MAX_FILE_SIZE {
            return Err(SysError::FileTooBig);
        }
        let mut d = self.dirty.remove(&ino).unwrap_or_else(|| self.clean(&n));
        let (done, result) = self.fill(&mut d, &mut n, offset, bytes);
        if done > 0 {
            d.size = d.size.max(offset + done as u64);
            let now = Time::now();
            d.mtime = now;
            d.ctime = now;
            d.finished = false;
        }
        if !d.pages.is_empty() {
            self.dirty.insert(ino, d);
        }
        match result {
            Err(e) if done == 0 => Err(e),
            _ => Ok(done),
        }
    }

    /// 아직 아무것도 안 담은 표
    fn clean(&self, n: &Inode) -> Dirty {
        Dirty {
            size: n.size,
            mtime: n.mtime,
            ctime: n.ctime,
            pages: BTreeMap::new(),
            tables: BTreeSet::new(),
            epoch: self.epoch,
            round: 0,
            given: BTreeMap::new(),
            finished: false,
        }
    }

    /// (48단계) fallocate: [offset, offset + len) 가운데 아직 블록이 없는 곳에 0으로 찬 블록을 받아 둬요.
    /// 파일 길이는 그대로 둬요. 부르는 쪽이 작게 나눠 불러요. 자리가 모자라면 받은 데까지는 남아요.
    /// (54단계) 0을 다 쓴 다음에 표에 이어요. 전에는 먼저 이어서, 그 사이에 꺼지면 지운 파일의 옛 내용이 보였어요.
    pub fn allocate(&mut self, ino: u32, offset: u64, len: u64) -> Result<(), SysError> {
        self.op(|fs| fs.allocate_in(ino, offset, len))
    }

    fn allocate_in(&mut self, ino: u32, offset: u64, len: u64) -> Result<(), SysError> {
        if self.ro {
            return Err(SysError::ReadOnly);
        }
        self.settle(ino)?;
        let mut n = self.live(ino)?;
        let end = offset.checked_add(len).filter(|e| *e <= MAX_FILE_SIZE).ok_or(SysError::FileTooBig)?;
        let mut d = self.clean(&n);
        d.ctime = Time::now();
        let mut result = Ok(());
        for i in (offset / BLOCK_SIZE as u64) as u32..end.div_ceil(BLOCK_SIZE as u64) as u32 {
            let page = match self.block_of(&mut n, i as usize, false) {
                Ok(Some(_)) => continue,
                Ok(None) => self.new_page(&mut d, &mut n, i, true),
                Err(e) => Err(e),
            };
            match page {
                Ok(p) => d.pages.insert(i, p),
                Err(e) => {
                    result = Err(e);
                    break;
                }
            };
            self.dirty_pages += 1;
        }
        if d.pages.is_empty() {
            n.ctime = d.ctime;
            self.write_inode(ino, &n)?;
        } else {
            self.dirty.insert(ino, d);
            self.settle(ino)?;
        }
        result
    }

    /// 아직 비트맵에 안 적힌, 이 파일의 블록 수(표 포함)
    pub(super) fn dirty_blocks(&self, ino: u32) -> u64 {
        self.dirty.get(&ino).map_or(0, |d| d.pages.values().filter(|p| p.fresh).count() + d.tables.len()) as u64
    }

    fn fill(&mut self, d: &mut Dirty, n: &mut Inode, offset: u64, bytes: &[u8]) -> (usize, Result<(), SysError>) {
        let mut done = 0;
        while done < bytes.len() {
            let pos = offset + done as u64;
            let (index, within) = ((pos / BLOCK_SIZE as u64) as u32, (pos % BLOCK_SIZE as u64) as usize);
            let len = (BLOCK_SIZE - within).min(bytes.len() - done);
            if !d.pages.contains_key(&index) {
                match self.new_page(d, n, index, len == BLOCK_SIZE) {
                    Ok(p) => d.pages.insert(index, p),
                    Err(e) => return (done, Err(e)),
                };
                self.dirty_pages += 1;
            }
            let page = d.pages.get_mut(&index).unwrap();
            page.data[within..within + len].copy_from_slice(&bytes[done..done + len]);
            done += len;
        }
        (done, Ok(()))
    }

    /// 담을 페이지 하나: 있던 블록이면 옛 내용(다 덮을 거면 안 읽어요), 새 자리면 0과 자리 맡기.
    fn new_page(&mut self, d: &mut Dirty, n: &mut Inode, index: u32, whole: bool) -> Result<Page, SysError> {
        if let Some((b, _)) = self.block_of(n, index as usize, false)? {
            let mut data = if whole { Box::new([0u8; BLOCK_SIZE]) } else { self.get_block(b)? };
            // 파일 끝 뒤는 언제나 0이어야 해요(쓰다가 꺼진 디스크에는 끝 뒤에 옛 쓰기가 남아 있을 수 있어요).
            let end = d.size.saturating_sub(index as u64 * BLOCK_SIZE as u64).min(BLOCK_SIZE as u64) as usize;
            data[end..].fill(0);
            return Ok(Page { data, fresh: false });
        }
        let mut need = Vec::new();
        match table_of(index) {
            None => {}
            Some((0, _)) => {
                if n.indirect == 0 {
                    need.push(0);
                }
            }
            Some((key, _)) => {
                if n.dindirect == 0 {
                    need.extend([TOP, key]);
                } else if self.table_slot(n.dindirect, key as usize - 1, false, false)?.is_none() {
                    need.push(key);
                }
            }
        }
        need.retain(|k| !d.tables.contains(k));
        if self.room() < 1 + need.len() as u32 {
            return Err(SysError::NoSpace);
        }
        self.reserved += 1 + need.len() as u32;
        d.tables.extend(need);
        Ok(Page { data: Box::new([0u8; BLOCK_SIZE]), fresh: true })
    }

    /// 디스크에서 읽은 것 위에 아직 안 내보낸 페이지를 덮어 줘요. n은 newest를 거친 아이노드예요.
    pub(super) fn read_dirty(&mut self, ino: u32, n: &mut Inode, offset: u64, buf: &mut [u8]) -> Result<usize, SysError> {
        let got = self.read_data(n, offset, buf)?;
        let (Some(d), true) = (self.dirty.get(&ino), got > 0) else { return Ok(got) };
        let bs = BLOCK_SIZE as u64;
        let end = offset + got as u64;
        for (&i, p) in d.pages.range((offset / bs) as u32..=((end - 1) / bs) as u32) {
            let at = i as u64 * bs;
            let (from, to) = (at.max(offset), (at + bs).min(end));
            buf[(from - offset) as usize..(to - offset) as usize].copy_from_slice(&p.data[(from - at) as usize..(to - at) as usize]);
        }
        Ok(got)
    }

    // -----------------------------------------------------------------------
    // 내보내기
    // -----------------------------------------------------------------------

    /// 쌓아 둬도 되는 페이지 수. 메모리가 모자라면 0(담자마자 내보내요).
    fn dirty_limit(&self) -> usize {
        if crate::allocator::available() < LOW_MEMORY { 0 } else { self.cache_limit / 4 }
    }

    /// 너무 많이 쌓였나요? 쓰는 쪽이 새로 쓰기 전에 flush_step으로 줄여요.
    pub fn over_limit(&self) -> bool {
        self.dirty_pages > 0 && self.dirty_pages > self.dirty_limit()
    }

    /// 이제부터 더러워지는 파일은 새 때로 쳐요. 돌려준 값으로 flush_step을 부르면 지금까지 더러워진 파일만 내보내요.
    pub fn next_epoch(&mut self) -> u64 {
        self.epoch += 1;
        self.epoch
    }

    /// before보다 먼저 더러워진 파일을 돌아가며 한 묶음 내보내요. 내보낸 페이지 수를 돌려줘요(0이면 할 일이 없어요).
    /// 작은 파일은 묶음 하나에 여럿이 들어가요. 파일마다 요청이 셋쯤 드니까 STEP_FILES개까지만요.
    /// 오류가 난 파일은 줄 맨 뒤로 가요. 그래서 이어서 부르면 다른 파일들은 나가요(부르는 쪽: Tries).
    pub fn flush_step(&mut self, before: u64) -> Result<usize, SysError> {
        let start = self.dirty_pages;
        for _ in 0..STEP_FILES {
            let next = self.dirty.iter().filter(|(_, d)| d.epoch < before).min_by_key(|(_, d)| (d.round, d.epoch)).map(|(i, _)| *i);
            let Some(ino) = next else { break };
            if !self.flush_part(ino, false)? {
                self.commit_if_big()?;
            }
            if start - self.dirty_pages >= BATCH / 2 {
                break;
            }
        }
        if start == self.dirty_pages {
            self.commit()?; // (55단계) 다 내보냈어요. 새 블록들을 이은 것을 저널에 적어요.
        }
        Ok(start - self.dirty_pages)
    }

    /// 파일 하나를 한 묶음 내보내요. 남은 것이 있으면 true.
    pub fn flush_some(&mut self, ino: u32) -> Result<bool, SysError> {
        self.flush_part(ino, true)
    }

    /// alone: 이 파일을 다 내보냈으면 저널에도 적어요(아니면 부른 쪽이 여러 파일을 모아서 적어요).
    fn flush_part(&mut self, ino: u32, alone: bool) -> Result<bool, SysError> {
        let Some(mut d) = self.dirty.remove(&ino) else { return Ok(false) };
        self.rounds += 1;
        d.round = self.rounds;
        let r = self.flush_batch(ino, &mut d);
        let more = !d.pages.is_empty();
        if more {
            self.dirty.insert(ino, d);
        }
        r?;
        if more { self.commit_if_big()? } else if alone { self.commit()? }
        Ok(more)
    }

    /// 파일 하나를 다 내보내요.
    pub fn settle(&mut self, ino: u32) -> Result<(), SysError> {
        while self.flush_some(ino)? {}
        Ok(())
    }

    /// 모두 내보내요. 못 내보내는 파일이 있어도 나머지는 내보낸 다음 오류를 알려요.
    pub fn settle_all(&mut self) -> Result<(), SysError> {
        let mut tries = Tries::default();
        while tries.go_on(self.flush_step(u64::MAX), self.dirty_files()) {}
        tries.result()
    }

    pub(super) fn finished(&mut self, ino: u32) {
        if let Some(d) = self.dirty.get_mut(&ino) {
            d.finished = true;
        }
    }

    /// ino의 디스크에 있는 내용을 없애기 전에 먼저 내보낼 파일들: 다 쓰고 닫은 것만요(그 내용의 사본일 수 있어요). 아직 쓰는 중인
    /// 큰 파일은 기다리지 않아요. 디스크에 내용이 없던 파일(막 만든 임시 파일)을 없앨 때는 없어요.
    pub fn copies_before(&mut self, ino: u32) -> Vec<u32> {
        if self.dirty.is_empty() || !matches!(self.read_inode(ino), Ok(n) if n.mode & S_IFMT == S_IFREG && n.size > 0) {
            return Vec::new();
        }
        self.dirty.iter().filter(|(&i, d)| i != ino && d.finished).map(|(&i, _)| i).collect()
    }

    /// 아직 안 내보낸 것이 있는 파일 수
    pub fn dirty_files(&self) -> usize {
        self.dirty.len()
    }

    /// 이 파일에 아직 안 내보낸 페이지 수
    pub fn dirty_of(&self, ino: u32) -> usize {
        self.dirty.get(&ino).map_or(0, |d| d.pages.len())
    }

    /// [from, to) 자리에 아직 안 내보낸 페이지가 있나요
    pub(super) fn dirty_in(&self, ino: u32, from: usize, to: usize) -> bool {
        from < to && self.dirty.get(&ino).is_some_and(|d| d.pages.range(from as u32..to as u32).next().is_some())
    }

    /// 쓴 것을 내보내지 않고 버려요(지운 파일, 0으로 자른 파일).
    pub(super) fn discard(&mut self, ino: u32) {
        if let Some(d) = self.dirty.remove(&ino) {
            self.dirty_pages -= d.pages.len();
            self.reserved -= d.owed();
            self.leaked |= !d.given.is_empty(); // 받아 둔 블록은 다음에 마운트할 때 되찾아요.
        }
    }

    fn flush_batch(&mut self, ino: u32, d: &mut Dirty) -> Result<(), SysError> {
        let mut inode = self.read_inode(ino)?;
        let list: Vec<(u32, bool)> = d.pages.iter().take(BATCH).map(|(&i, p)| (i, p.fresh)).collect();
        let Some(&(last, _)) = list.last() else { return Ok(()) };
        // 1. 이 묶음에 필요한 새 블록(표 먼저, 내용은 이어지게)을 비트맵 한 번으로 받아요.
        let mut keys: Vec<u32> = Vec::new();
        for (key, _) in list.iter().filter(|p| p.1).filter_map(|p| table_of(p.0)) {
            for k in [TOP, key] {
                if (k != TOP || key != 0) && d.tables.contains(&k) && !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
        // 지난번에 받아 두고 못 이은 블록이 있으면 그것부터 써요.
        let slots: Vec<u64> = keys.iter().map(|&k| TABLE | k as u64).chain(list.iter().filter(|p| p.1).map(|p| p.0 as u64)).collect();
        let need = slots.iter().filter(|s| !d.given.contains_key(s)).count() as u32;
        if list.iter().any(|p| !p.1) && (self.saves_new || self.saves_loose) {
            // (55단계) 있던 블록을 덮어요. 되돌리기 기록에 남긴 옛 내용이 확실히 디스크에 있어야 해요.
            self.commit_now()?;
            self.flush_device()?;
        }
        self.ready(need)?;
        self.reserved -= need; // 맡아 둔 자리를 이제 써요.
        let new = match if need > 0 { self.undo_alloc(need as usize) } else { Ok(Vec::new()) } {
            Ok(new) => new,
            Err(e) => {
                self.reserved += need;
                return Err(e);
            }
        };
        let mut newest = new.iter().copied();
        let all: Vec<u32> = slots.iter().filter_map(|s| d.given.get(s).copied().or_else(|| newest.next())).collect();
        let (tables, blocks) = all.split_at(keys.len());
        // 2. 내용을 다 써요. 디스크에서 이어진 블록은 요청 하나로요.
        let mut place: Vec<(u32, u32)> = Vec::with_capacity(list.len()); // (자리, 블록)
        let mut written = Ok(());
        let mut next = blocks.iter();
        for &(i, fresh) in &list {
            let b = if fresh { Ok(next.next().copied()) } else { self.block_of(&mut inode, i as usize, false).map(|f| f.map(|f| f.0)) };
            match b.and_then(|b| b.ok_or(SysError::Io)) {
                Ok(b) => place.push((i, b)),
                Err(e) => {
                    written = Err(e);
                    break;
                }
            }
        }
        if let Err(e) = written.and_then(|_| self.write_pages(d, &place)) {
            // 아직 아무도 새 블록을 안 가리켜요. 다음에는 다른 자리에 써 보게(못 쓰는 블록일 수 있어요) 찾기 시작할 곳은 그 뒤로 둬요.
            let hint = self.block_hint;
            self.leaked |= self.undo_free(&new).is_err();
            self.block_hint = hint;
            self.reserved += need;
            return Err(e);
        }
        if list.iter().any(|p| p.1) {
            self.wrote_fresh(list.len()); // (55단계)
        }
        // 3. 표를 잇고 아이노드를 적어요. 크기는 내보낸 데까지만 늘려요.
        let fresh: Vec<(u32, u32)> = list.iter().zip(&place).filter(|(l, _)| l.1).map(|(_, p)| *p).collect();
        let fresh_table = |k: u32| keys.iter().position(|&x| x == k).map(|i| tables[i]);
        let size = if d.pages.len() > list.len() { inode.size.max(d.size.min((last as u64 + 1) * BLOCK_SIZE as u64)) } else { d.size };
        let linked = self.link_new(&mut inode, &fresh, fresh_table).and_then(|_| {
            inode.size = size;
            inode.mtime = d.mtime;
            inode.ctime = later(inode.ctime, d.ctime);
            self.write_inode(ino, &inode)
        });
        if let Err(e) = linked {
            // 표나 아이노드가 디스크에서는 이미 가리킬지도 몰라서 블록을 돌려주지 않아요. 적어 뒀다가 다시 할 때 같은 자리에 써요.
            d.given.extend(slots.iter().copied().zip(all.iter().copied()));
            return Err(e);
        }
        // 4. 내보낸 페이지는 블록 캐시로 옮겨요.
        for (i, b) in place {
            if let Some(p) = d.pages.remove(&i) {
                self.clock += 1;
                self.drop_block(b, false);
                self.remember(b, p.data);
            }
        }
        for k in &keys {
            d.tables.remove(k);
        }
        for s in &slots {
            d.given.remove(s);
        }
        self.dirty_pages -= list.len();
        Ok(())
    }

    /// 시험용(tools/fs-host-test): 세어 둔 수가 진짜와 맞는지, 더러운 파일이 모두 살아 있는지 봐요.
    #[allow(dead_code)]
    pub fn audit(&mut self) {
        assert_eq!(self.dirty_pages, self.dirty.values().map(|d| d.pages.len()).sum::<usize>());
        assert_eq!(self.reserved as usize, self.dirty.values().map(|d| d.owed() as usize).sum::<usize>());
        assert!(self.reserved <= self.free_blocks, "reserved {} of {}", self.reserved, self.free_blocks);
        for ino in self.dirty.keys().copied().collect::<Vec<_>>() {
            let mut n = self.live(ino).expect("dirty file is gone");
            assert!(!self.dirty[&ino].pages.is_empty() && self.dirty[&ino].size >= n.size);
            let given: Vec<u64> = self.dirty[&ino].given.keys().copied().collect();
            for (i, fresh) in self.dirty[&ino].pages.iter().map(|(&i, p)| (i, p.fresh)).filter(|p| !given.contains(&(p.0 as u64))).collect::<Vec<_>>() {
                assert_eq!(self.block_of(&mut n, i as usize, false).unwrap().is_none(), fresh, "page {} of {}", i, ino);
            }
        }
    }

    /// 페이지들을 (자리, 블록) 표대로 써요.
    fn write_pages(&mut self, d: &Dirty, place: &[(u32, u32)]) -> Result<(), SysError> {
        let mut order = place.to_vec();
        order.sort_unstable_by_key(|p| p.1);
        let mut pages: Vec<&Block> = Vec::with_capacity(order.len());
        let mut at = 0;
        while at < order.len() {
            let run = (1..order.len() - at).find(|&k| order[at + k].1 != order[at].1 + k as u32).unwrap_or(order.len() - at);
            pages.clear();
            pages.extend(order[at..at + run].iter().map(|(i, _)| &*d.pages[i].data));
            self.disk.write_pages(order[at].1 * SECTORS_PER_BLOCK, &pages)?;
            at += run;
        }
        Ok(())
    }

    /// 새 블록들을(자리 순서) 표에 적어요. 새 표는 다 채운 다음에 위에서 가리켜요.
    fn link_new(&mut self, inode: &mut Inode, fresh: &[(u32, u32)], new_table: impl Fn(u32) -> Option<u32>) -> Result<(), SysError> {
        let mut mids: Vec<(usize, u32)> = Vec::new(); // 이중 간접에 새로 달 (칸, 표)
        let mut at = 0;
        while at < fresh.len() {
            let Some((key, _)) = table_of(fresh[at].0) else {
                inode.direct[fresh[at].0 as usize] = fresh[at].1;
                at += 1;
                continue;
            };
            let made = new_table(key);
            let table = match (made, key) {
                (Some(t), _) => t,
                (None, 0) => inode.indirect,
                (None, k) => self.table_slot(inode.dindirect, k as usize - 1, false, false)?.ok_or(SysError::Io)?.0,
            };
            let mut t = if made.is_some() { Box::new([0u8; BLOCK_SIZE]) } else { self.get_block(table)? };
            while let Some((_, slot)) = fresh.get(at).and_then(|f| table_of(f.0)).filter(|x| x.0 == key) {
                put_u32(&mut t[..], slot * 4, fresh[at].1);
                at += 1;
            }
            self.put_block(table, &t)?;
            match (made, key) {
                (Some(t), 0) => inode.indirect = t,
                (Some(t), k) => mids.push((k as usize - 1, t)),
                _ => {}
            }
        }
        if !mids.is_empty() {
            let made = new_table(TOP);
            let top = made.unwrap_or(inode.dindirect);
            let mut t = if made.is_some() { Box::new([0u8; BLOCK_SIZE]) } else { self.get_block(top)? };
            for (j, b) in mids {
                put_u32(&mut t[..], j * 4, b);
            }
            self.put_block(top, &t)?;
            inode.dindirect = top;
        }
        Ok(())
    }
}

/// 못 내보내는 파일이 있을 때 언제까지 이어서 해 볼지: 한 바퀴(파일 수만큼)를 내리 실패하면 그만둬요.
#[derive(Default)]
pub struct Tries {
    failed: Option<SysError>,
    run: usize,
}

impl Tries {
    /// flush_step의 결과를 보고 더 해 볼까요? files: 아직 남은 더러운 파일 수
    pub fn go_on(&mut self, step: Result<usize, SysError>, files: usize) -> bool {
        match step {
            Ok(n) => {
                self.run = 0;
                n > 0
            }
            Err(e) => {
                self.failed.get_or_insert(e);
                self.run += 1;
                self.run <= files
            }
        }
    }

    /// 처음 만난 오류
    pub fn result(self) -> Result<(), SysError> {
        self.failed.map_or(Ok(()), Err)
    }
}

fn later(a: Time, b: Time) -> Time {
    if (a.sec, a.nsec) >= (b.sec, b.nsec) { a } else { b }
}
