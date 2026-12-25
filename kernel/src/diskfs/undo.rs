//! (50단계) 명령 단위 되돌리기의 디스크 쪽 부품이에요. fs/undo.rs와 이름도 뜻도 같아요.
//!
//! 옛 내용은 "그림자 아이노드"가 들고 있어요: 이름도 링크도 없는 보통 파일(링크 수 0)이고, 파일 안의 같은 자리(블록 번호)에
//! 옛 블록을 매달아요. 어느 자리를 남겼는지는 메모리의 Saved.kept가 알아요. 남긴 자리인데 그림자에 블록이 없으면 원래
//! 구멍이었던 거예요(그래서 구멍에 쓸 때는 디스크를 하나도 안 써요). (55단계) 되돌리기 쪽지(notes.rs)가 그림자를 붙잡고 있으면 껐다
//! 켜도 남아요. 아무 쪽지도 안 붙잡은 그림자는 링크 수 0인 고아라서 다음 마운트가 비워 줘요.
//!
//! 지키는 약속:
//!   - 남기지 않은 자리는 지금 파일의 그 자리가 곧 옛 내용이에요(옛 크기까지).
//!   - 그림자에는 옛 크기를 넘는 블록이 없고, 마지막 블록에서 옛 크기를 넘는 부분은 0이에요(되돌린 뒤 늘리면 0이 보여야 해요).
//!   - 블록 하나를 두 아이노드가 함께 갖는 순간이 디스크에 남지 않아요. 옮길 때는 그림자의 표를 먼저 끊고(그림자가 내려놓고),
//!     파일을 고치고, 그림자에 새 표를 이어요. 도중에 꺼지면 새는 블록이 생길 수는 있어도 파일은 옛 내용이나 새 내용이에요.
//!
//! 겹쳐 쓰기는 옛 내용을 새 블록에 복사해서 그림자에 줘요. 파일의 표를 안 건드려서, 이어질 쓰기가 실패하거나 도중에 꺼져도
//! 파일이 온전하고(새 블록의 쓰레기가 보일 일이 없어요) 디스크에서 이어져 있던 자리도 그대로예요. 자르기와 맞바꾸기는
//! 복사 없이 블록 번호만 옮기고, 표가 통째로 해당되면 표의 번호만 옮겨요. O_TRUNC는 크기와 상관없이 아이노드 쓰기 몇 번이에요.

use super::*;

/// 파일 하나에 있을 수 있는 블록 자리 수
const LIMIT: usize = DIRECT + PTRS + PTRS * PTRS;
/// 겹쳐 쓸 옛 블록을 한 번에 복사할 수(64 KiB)
const COPY_BATCH: usize = 16;

/// 파일 하나의 옛 내용
pub struct Saved {
    size: u64,
    /// 그림자 아이노드(0이면 아직 없어요)
    shadow: u32,
    /// 옛 내용을 남긴 자리들. 모두 옛 크기 안쪽이에요.
    kept: Ranges,
    /// (55단계) kept 가운데 그림자의 블록만 보고는 알 수 없는 자리(구멍)가 든 구간들. 디스크의 쪽지에는 이것만 적어요.
    noted: Ranges,
    /// 쪽지에 적을 것이 바뀔 때마다 늘어요.
    rev: u32,
    /// 그림자가 쥔 블록 수(표 블록 포함)
    held: u64,
}

impl Saved {
    /// 남겨 둔 내용의 파일 크기
    pub fn size(&self) -> u64 {
        self.size
    }

    /// 쥐고 있는 디스크 바이트
    pub fn held(&self) -> u64 {
        self.held * BLOCK_SIZE as u64
    }

    /// (55단계) 쪽지(notes.rs)를 다시 적어야 하는지 알게: undo_note가 돌려줄 것이 바뀌면 달라져요.
    pub fn rev(&self) -> u32 {
        self.rev
    }

    pub fn shadow(&self) -> u32 {
        self.shadow
    }

    fn note(&mut self, lo: usize, hi: usize) {
        self.noted.insert(lo, hi);
        self.rev += 1;
    }
}

/// 자리 번호의 구간들(시작 -> 끝, 끝은 빼고). 붙은 구간은 합쳐서, 차례로 쓴 큰 파일도 구간 하나예요.
#[derive(Clone, Default)]
struct Ranges(BTreeMap<u32, u32>);

impl Ranges {
    /// at에서, 또는 at보다 앞에서 시작하는 마지막 구간의 끝
    fn end_at(&self, at: usize) -> usize {
        self.0.range(..=at as u32).next_back().map_or(0, |(_, &e)| e as usize)
    }

    fn contains(&self, i: usize) -> bool {
        self.end_at(i) > i
    }

    /// [lo, hi)가 다 들어 있나요
    fn covers(&self, lo: usize, hi: usize) -> bool {
        lo >= hi || self.end_at(lo) >= hi
    }

    /// [lo, hi)와 겹치는 곳이 있나요
    fn overlaps(&self, lo: usize, hi: usize) -> bool {
        lo < hi && self.end_at(hi - 1) > lo
    }

    fn insert(&mut self, lo: usize, hi: usize) {
        if lo >= hi {
            return;
        }
        let (mut lo, mut hi) = (lo as u32, hi as u32);
        if let Some((&s, &e)) = self.0.range(..lo).next_back() {
            if e >= lo {
                lo = s;
                hi = hi.max(e);
            }
        }
        while let Some((&s, &e)) = self.0.range(lo..=hi).next() {
            self.0.remove(&s);
            hi = hi.max(e);
        }
        self.0.insert(lo, hi);
    }

    fn remove(&mut self, lo: u32, hi: u32) {
        let hit: Vec<(u32, u32)> = self.0.range(..hi).rev().take_while(|(_, &e)| e > lo).map(|(&s, &e)| (s, e)).collect();
        for (s, e) in hit {
            self.0.remove(&s);
            if s < lo {
                self.0.insert(s, lo);
            }
            if e > hi {
                self.0.insert(hi, e);
            }
        }
    }

    /// hi부터 뒤를 버려요.
    fn clip(&mut self, hi: usize) {
        self.0.split_off(&(hi as u32));
        if let Some((_, e)) = self.0.iter_mut().next_back() {
            *e = (*e).min(hi as u32);
        }
    }

    /// [lo, hi) 가운데 안 들어 있는 곳
    fn missing(&self, lo: usize, hi: usize) -> Ranges {
        let mut out = Ranges::default();
        let mut at = lo.max(self.end_at(lo));
        for (&s, &e) in self.0.range(lo as u32..) {
            if s as usize >= hi {
                break;
            }
            out.insert(at, s as usize);
            at = at.max(e as usize);
        }
        out.insert(at, hi);
        out
    }
}

/// 크기가 size인 파일의 블록 자리 수
fn blocks(size: u64) -> usize {
    size.div_ceil(BLOCK_SIZE as u64) as usize
}

fn is_empty(table: &Block) -> bool {
    table.iter().all(|&b| b == 0)
}

impl Inode {
    /// 블록 표만 빈 사본
    fn without_map(&self) -> Inode {
        Inode { direct: [0; DIRECT], indirect: 0, dindirect: 0, ..*self }
    }

    fn map(&self) -> ([u32; DIRECT], u32, u32) {
        (self.direct, self.indirect, self.dindirect)
    }
}

impl DiskFs {
    // -----------------------------------------------------------------------
    // 이름
    // -----------------------------------------------------------------------

    /// 디렉터리를 한 번만 훑어서 (name의 칸과 아이노드, 처음 빈칸)을 찾아요. 빈칸이 없으면 맨 뒤 다음 칸이에요.
    fn undo_scan(&mut self, dir: u32, name: &str) -> Result<(Option<(usize, u32)>, usize), SysError> {
        let mut d = self.live(dir)?;
        if !d.is_dir() {
            return Err(SysError::NotDir);
        }
        let mut raw = vec![0u8; d.size as usize];
        self.read_data(&mut d, 0, &mut raw)?;
        let (mut found, mut free) = (None, None);
        for (slot, e) in raw.chunks_exact(DIRENT_SIZE).enumerate() {
            let ino = get_u32(e, 0);
            if ino == 0 {
                free = free.or(Some(slot));
            } else if e[6..6 + (e[4] as usize).min(MAX_NAME)] == *name.as_bytes() {
                found = Some((slot, ino));
                break;
            }
        }
        Ok((found, free.unwrap_or(raw.len() / DIRENT_SIZE)))
    }

    /// 이름을 떼요. 파일도 되고, 비어 있지 않은 디렉터리도 돼요. 떼어 낸 아이노드 번호를 돌려줘요.
    /// 링크 수: 파일 -1, 디렉터리 -2(자기 이름과 "."), 부모 디렉터리는 하위 디렉터리를 잃으면 -1.
    /// 링크 수와 연 사람이 모두 0이 되면 그 자리에서 지워지니, 다시 붙일 거면 먼저 opened()로 잡아 두세요.
    /// 안 잡아 둔 채로 안이 찬 디렉터리를 떼면 안의 파일을 잃어버리니까 NotEmpty로 거절해요.
    pub fn undo_detach(&mut self, dir: u32, name: &str) -> Result<u32, SysError> {
        self.op(|fs| fs.undo_detach_in(dir, name))
    }

    fn undo_detach_in(&mut self, dir: u32, name: &str) -> Result<u32, SysError> {
        let (slot, ino) = self.undo_scan(dir, name)?.0.ok_or(SysError::NotFound)?;
        let mut inode = self.live(ino)?;
        let is_dir = inode.is_dir();
        if is_dir && !self.is_open(ino) && !self.dir_entries(ino)?.is_empty() {
            return Err(SysError::NotEmpty);
        }
        self.write_dir_slot(dir, slot, &[0u8; DIRENT_SIZE])?;
        self.touch_dir(dir, -(is_dir as i32))?;
        inode.nlink = inode.nlink.saturating_sub(if is_dir { 2 } else { 1 });
        inode.ctime = Time::now();
        self.write_inode(ino, &inode)?;
        if inode.nlink == 0 && !self.is_open(ino) {
            self.destroy(ino)?;
        }
        Ok(ino)
    }

    /// 있는 아이노드를 빈 이름에 붙여요(undo_detach의 반대). 이미 있는 이름이면 Exists.
    /// 디렉터리는 이름이 하나뿐이어야 해요: 다른 곳에 붙어 있으면 부른 쪽이 먼저 떼야 해요.
    /// 디렉터리를 늘릴 블록이 모자라면(ENOSPC) 아무것도 안 바뀌어요.
    pub fn undo_attach(&mut self, dir: u32, name: &str, ino: u32) -> Result<(), SysError> {
        self.op(|fs| fs.undo_attach_in(dir, name, ino))
    }

    fn undo_attach_in(&mut self, dir: u32, name: &str, ino: u32) -> Result<(), SysError> {
        Self::check_name(name)?;
        let old = self.live(ino)?;
        if ino == ROOT || ino == dir {
            return Err(SysError::Invalid);
        }
        let (found, slot) = self.undo_scan(dir, name)?;
        if found.is_some() {
            return Err(SysError::Exists);
        }
        if self.undo_need(dir, slot * DIRENT_SIZE / BLOCK_SIZE)? > self.room() {
            return Err(SysError::NoSpace);
        }
        // 링크 수를 먼저 올리고 이름을 적어요. 거꾸로 하다 꺼지면 링크 수 0인 아이노드를 가리키는 이름이 남고,
        // 다음 마운트가 그 아이노드를 고아로 보고 지워서 이름이 엉뚱한 파일을 가리키게 돼요.
        let is_dir = old.is_dir();
        let mut inode = old;
        inode.nlink += if is_dir { 2 } else { 1 };
        inode.ctime = Time::now();
        self.write_inode(ino, &inode)?;
        let mut entry = [0u8; DIRENT_SIZE];
        put_u32(&mut entry, 0, ino);
        entry[4] = name.len() as u8;
        entry[5] = (inode.mode >> 12) as u8;
        entry[6..6 + name.len()].copy_from_slice(name.as_bytes());
        if let Err(e) = self.write_dir_slot(dir, slot, &entry) {
            let _ = self.write_inode(ino, &old);
            return Err(e);
        }
        self.touch_dir(dir, is_dir as i32)
    }

    /// ino의 index번째 자리에 블록을 두려면 새로 받아야 할 블록 수(표 블록 포함)
    fn undo_need(&mut self, ino: u32, index: usize) -> Result<u32, SysError> {
        let mut n = self.live(ino)?;
        if self.block_of(&mut n, index, false)?.is_some() {
            return Ok(0);
        }
        Ok(if index < DIRECT {
            1
        } else if index < DIRECT + PTRS {
            1 + (n.indirect == 0) as u32
        } else if n.dindirect == 0 {
            3
        } else {
            1 + self.table_slot(n.dindirect, (index - DIRECT - PTRS) / PTRS, false, false)?.is_none() as u32
        })
    }

    // -----------------------------------------------------------------------
    // 내용
    // -----------------------------------------------------------------------

    /// (54단계) 여기서부터는 디스크 쪽 블록을 만지니까, 모아 둔 내용을 먼저 내보내요.
    fn undo_file(&mut self, ino: u32) -> Result<Inode, SysError> {
        self.settle(ino)?;
        self.undo_regular(ino)
    }

    fn undo_regular(&mut self, ino: u32) -> Result<Inode, SysError> {
        let n = self.live(ino)?;
        match n.mode & S_IFMT {
            S_IFREG => Ok(n),
            S_IFDIR => Err(SysError::IsDir),
            _ => Err(SysError::Invalid),
        }
    }

    /// 지금 크기를 기억해요. 디스크는 안 건드려요. 보통 파일만 돼요(디렉터리 IsDir, 나머지 Invalid).
    pub fn undo_begin(&mut self, ino: u32) -> Result<Saved, SysError> {
        let mut n = self.undo_regular(ino)?;
        self.newest(ino, &mut n);
        Ok(Saved { size: n.size, shadow: 0, kept: Ranges::default(), noted: Ranges::default(), rev: 0, held: 0 })
    }

    /// [off, off+len)에 쓰기 전에: 덮일 블록 가운데 아직 안 남긴 것을 남겨요. 새로 쥔 바이트를 돌려줘요.
    /// ENOSPC여도 saved는 그대로 쓸 수 있어요(그때까지 남긴 블록은 옳은 내용이에요).
    pub fn undo_save(&mut self, ino: u32, saved: &mut Saved, off: u64, len: u64) -> Result<u64, SysError> {
        self.op(|fs| fs.undo_save_in(ino, saved, off, len))
    }

    fn undo_save_in(&mut self, ino: u32, saved: &mut Saved, off: u64, len: u64) -> Result<u64, SysError> {
        let end = off.saturating_add(len).min(saved.size);
        if off >= end || saved.kept.covers((off / BLOCK_SIZE as u64) as usize, blocks(end)) {
            return Ok(0);
        }
        let before = saved.held();
        let (from, to) = ((off / BLOCK_SIZE as u64) as usize, blocks(end));
        // (54단계) 남길 자리가 디스크에 있는 그대로면 다른 자리에 모아 둔 것은 건드리지 않아요.
        let mut file = if self.dirty_in(ino, from, to) { self.undo_file(ino)? } else { self.undo_regular(ino)? };
        self.undo_keep(&mut file, saved, from, to)?;
        Ok(saved.held() - before)
    }

    /// 파일을 new_len으로 줄이기 전에: 잘려 나갈 내용을 남기고 파일을 new_len으로 줄여요(이어서 set_size를 불러도 괜찮아요).
    /// 블록은 복사하지 않고 옮겨요(끝이 블록 가운데면 그 블록 하나만 복사해요). 새로 쥔 바이트를 돌려줘요.
    /// ENOSPC면 파일은 그대로고 saved도 쓸 수 있어요.
    pub fn undo_save_cut(&mut self, ino: u32, saved: &mut Saved, new_len: u64) -> Result<u64, SysError> {
        self.op(|fs| fs.undo_save_cut_in(ino, saved, new_len))
    }

    fn undo_save_cut_in(&mut self, ino: u32, saved: &mut Saved, new_len: u64) -> Result<u64, SysError> {
        let end = blocks(saved.size);
        let from = (new_len / BLOCK_SIZE as u64) as usize; // 끝이 걸친 자리
        if new_len >= saved.size || saved.kept.covers(from, end) {
            return Ok(0);
        }
        let mut file = self.undo_file(ino)?;
        if new_len >= file.size {
            return Ok(0);
        }
        let before = saved.held();
        let lo = blocks(new_len);
        if lo > from {
            // 끝이 걸친 블록은 뒷부분이 0으로 지워질 거라 복사해요.
            self.undo_keep(&mut file, saved, from, lo)?;
        }
        if !saved.kept.covers(lo, end) {
            // 옛 크기 뒤로 늘어난 부분까지 함께 옮겨서 표를 통째로 옮길 수 있게 해요(늘어난 부분은 undo_trade가 버려요).
            let moved = saved.kept.missing(lo, LIMIT);
            self.undo_trade(ino, &mut file, saved, &moved, false)?;
            saved.kept.insert(lo, end);
            saved.note(lo, end);
        }
        // 파일에 남은 것(남긴 뒤에 새로 쓴 블록들)을 돌려주고 크기를 줄여요.
        self.set_size(ino, new_len)?;
        Ok(saved.held().saturating_sub(before))
    }

    /// 맞바꾸기: 파일은 남겨 둔 내용과 크기로 돌아가고, saved는 방금까지의 파일 내용을 갖게 돼요. 두 번 하면 제자리예요.
    /// ENOSPC면 둘 다 그대로예요(입출력 오류는 되돌리지 못해요: 그때는 saved를 버려 주세요).
    /// 권한과 주인은 안 건드려요(mtime, ctime은 지금이 돼요).
    pub fn undo_swap(&mut self, ino: u32, saved: &mut Saved) -> Result<(), SysError> {
        self.op(|fs| fs.undo_swap_in(ino, saved))
    }

    fn undo_swap_in(&mut self, ino: u32, saved: &mut Saved) -> Result<(), SysError> {
        if self.ro {
            return Err(SysError::ReadOnly);
        }
        let mut file = self.undo_file(ino)?;
        let (now_size, size) = (file.size, saved.size);
        let (now_end, end) = (blocks(now_size), blocks(size));
        if now_size > size && size % BLOCK_SIZE as u64 != 0 {
            // 옛 끝이 걸친 블록에 이어 쓴 경우: 파일에는 끝 뒤가 0인 블록이 돌아가야 해요.
            self.undo_keep(&mut file, saved, end - 1, end)?;
        }
        // 남긴 자리와, 옛 크기 뒤로 늘어난 자리를 바꿔요.
        let mut moved = saved.kept.clone();
        moved.insert(end, LIMIT);
        let now = Time::now();
        file.size = size;
        file.mtime = now;
        file.ctime = now;
        if now_end > end || !saved.kept.0.is_empty() {
            self.undo_trade(ino, &mut file, saved, &moved, true)?;
            // (55단계) 그림자의 블록이 이제 파일의 것이에요. 맞바꾼 일이 확실히 디스크에 가기 전에 그 자리에 덮어쓰면, 꺼졌을 때
            // 남겨 둔 내용이 망가져요. 그래서 다음 덮어쓰기 앞에서 저널을 적고 flush하게 해요.
            self.saves_new = true;
        } else {
            self.write_inode(ino, &file)?;
        }
        // 이제 saved는 방금까지의 내용이에요: 바꾼 자리는 모두 그림자에 있어요.
        moved.clip(now_end);
        saved.noted = moved.clone();
        saved.rev += 1;
        saved.kept = moved;
        saved.size = now_size;
        Ok(())
    }

    /// 남겨 둔 것을 버려요. 가리키는 표를 먼저 끊고 블록을 돌려줘서, 도중에 꺼져도 다음 마운트가 헷갈리지 않아요.
    /// 읽기 전용으로 바뀐 디스크면 그림자가 그대로 남고, 다음 마운트가 비워요.
    /// 그 사이 다시 마운트하거나 포맷한 디스크면(연 사람 표에 그림자가 없어요) 같은 번호의 남의 파일을 지우지 않게 그냥 둬요.
    pub fn undo_release(&mut self, saved: Saved) {
        if saved.shadow != 0 && self.opens.remove(&saved.shadow).is_some() {
            if self.ro {
                self.unclaimed.push(saved.shadow); // (55단계) 다시 rw가 되면 sweep이 비워요.
                return;
            }
            let _ = self.op(|fs| fs.undo_drop(saved.shadow));
        }
    }

    /// (55단계) 쪽지에 적을 글: 옛 크기와, 그림자의 블록만 보고는 모르는 자리들. 너무 길면 None.
    pub fn undo_note(&mut self, saved: &Saved) -> Result<Option<Vec<u8>>, SysError> {
        let mut out = saved.size.to_le_bytes().to_vec();
        let slim;
        let list = if saved.noted.0.len() <= 16 {
            &saved.noted
        } else {
            // 그림자에 블록이 있는 자리는 안 적어도 알 수 있어요.
            let mut left = saved.noted.clone();
            let mut n = self.undo_shadow_of(saved)?;
            for (lo, hi) in self.undo_blocks(&mut n)?.0 {
                left.remove(lo, hi);
            }
            slim = left;
            &slim
        };
        for (lo, hi) in &list.0 {
            out.extend(lo.to_le_bytes());
            out.extend(hi.to_le_bytes());
        }
        Ok(Some(out).filter(|o| o.len() <= notes::NOTE_MAX / 2))
    }

    fn undo_shadow_of(&mut self, saved: &Saved) -> Result<Inode, SysError> {
        if saved.shadow == 0 { Ok(Inode::new(S_IFREG, 0, 0)) } else { self.read_inode(saved.shadow) }
    }

    /// 쪽지에서 되살려요(마운트한 뒤). 그림자를 다시 붙잡아요.
    pub fn undo_revive(&mut self, shadow: u32, note: &[u8]) -> Result<Saved, SysError> {
        if note.len() < 8 || note.len() % 8 != 0 {
            return Err(SysError::Io);
        }
        let mut saved = Saved { size: get_u64(note, 0), shadow, kept: Ranges::default(), noted: Ranges::default(), rev: 0, held: 0 };
        for r in note[8..].chunks_exact(8) {
            let (lo, hi) = (get_u32(r, 0) as usize, get_u32(r, 4) as usize);
            if lo >= hi || hi > blocks(saved.size) {
                return Err(SysError::Io);
            }
            saved.noted.insert(lo, hi);
        }
        saved.kept = saved.noted.clone();
        if shadow != 0 {
            let mut n = self.read_inode(shadow)?;
            if n.mode != S_IFREG || n.nlink != 0 {
                return Err(SysError::Io);
            }
            saved.held = self.undo_count(&n)?;
            for (lo, hi) in self.undo_blocks(&mut n)?.0 {
                saved.kept.insert(lo as usize, hi as usize);
            }
            self.opened(shadow);
        }
        Ok(saved)
    }

    /// 블록이 있는 자리들
    fn undo_blocks(&mut self, n: &mut Inode) -> Result<Ranges, SysError> {
        let mut out = Ranges::default();
        for i in (0..DIRECT).filter(|&i| n.direct[i] != 0) {
            out.insert(i, i + 1);
        }
        let mut leaves = vec![(n.indirect, DIRECT)];
        if n.dindirect != 0 {
            let top = self.get_block(n.dindirect)?;
            leaves.extend((0..PTRS).map(|j| (get_u32(&top[..], j * 4), DIRECT + PTRS + j * PTRS)));
        }
        for (table, base) in leaves.into_iter().filter(|l| l.0 != 0) {
            let t = self.get_block(table)?;
            for i in (0..PTRS).filter(|i| get_u32(&t[..], i * 4) != 0) {
                out.insert(base + i, base + i + 1);
            }
        }
        Ok(out)
    }

    /// (55단계) 디스크를 내려요: 그림자를 지우지 않고 놓아요(쪽지가 남아서 다음 마운트 때 다시 잡아요).
    pub fn undo_leave(&mut self, saved: Saved) {
        if saved.shadow != 0 {
            self.leave(saved.shadow);
        }
    }

    /// 쥐고 있는 바이트(디스크). save·cut·swap 뒤에 바뀌어요.
    pub fn undo_held(saved: &Saved) -> u64 {
        saved.held()
    }

    // -----------------------------------------------------------------------
    // 안쪽 일
    // -----------------------------------------------------------------------

    /// 그림자 아이노드를 읽어요. 아직 없으면 만들어요(연 사람이 하나 있는 것으로 세요).
    fn undo_shadow(&mut self, saved: &mut Saved) -> Result<Inode, SysError> {
        if saved.shadow != 0 {
            return self.read_inode(saved.shadow);
        }
        let mut n = Inode::new(S_IFREG, 0, 0);
        n.nlink = 0;
        saved.shadow = self.alloc_inode(&n)?;
        self.opened(saved.shadow);
        saved.rev += 1;
        Ok(n)
    }

    /// [from, to) 가운데 아직 안 남긴 자리를 남겨요(구멍은 표시만, 블록은 복사).
    fn undo_keep(&mut self, file: &mut Inode, saved: &mut Saved, from: usize, to: usize) -> Result<(), SysError> {
        let mut todo = Vec::with_capacity(COPY_BATCH);
        for (lo, hi) in saved.kept.missing(from, to).0 {
            for i in lo as usize..hi as usize {
                match self.block_of(file, i, false)? {
                    Some((b, _)) => todo.push((i, b)),
                    None => {
                        saved.kept.insert(i, i + 1);
                        saved.note(i, i + 1);
                    }
                }
                if todo.len() == COPY_BATCH {
                    self.undo_copy(saved, &todo)?;
                    todo.clear();
                }
            }
        }
        if !todo.is_empty() {
            self.undo_copy(saved, &todo)?;
        }
        Ok(())
    }

    /// (자리, 파일의 블록)들의 내용을 새 블록에 복사해서 그림자에 매달아요.
    /// 순서: 내용을 다 쓰고, 표에 적고, 그다음에야 남긴 것으로 쳐요.
    fn undo_copy(&mut self, saved: &mut Saved, list: &[(usize, u32)]) -> Result<(), SysError> {
        let mut shadow = self.undo_shadow(saved)?;
        let (map, free) = (shadow.map(), self.free_blocks);
        self.ready(list.len() as u32 + 3)?; // (55단계)
        let new = self.undo_alloc(list.len())?;
        let (linked, mut r) = match self.undo_copy_data(saved.size, list, &new) {
            Ok(()) => self.undo_link(&mut shadow, list, &new),
            Err(e) => (0, Err(e)),
        };
        if shadow.map() != map {
            r = r.and(self.write_inode(saved.shadow, &shadow));
        }
        for &(i, _) in &list[..linked] {
            saved.kept.insert(i, i + 1);
        }
        let _ = self.undo_free(&new[linked..]);
        saved.held += (free - self.free_blocks) as u64;
        r
    }

    fn undo_copy_data(&mut self, size: u64, list: &[(usize, u32)], new: &[u32]) -> Result<(), SysError> {
        let mut buf = vec![0u8; list.len() * BLOCK_SIZE];
        for (&(i, b), out) in list.iter().zip(buf.chunks_exact_mut(BLOCK_SIZE)) {
            // 옛 크기를 넘는 부분은 0으로 남겨요.
            let n = (size - (i * BLOCK_SIZE) as u64).min(BLOCK_SIZE as u64) as usize;
            out[..n].copy_from_slice(&self.get_block(b)?[..n]);
        }
        // 이어진 블록은 한 번에 써요. 당분간 읽을 일이 없으니 캐시에는 안 넣어요.
        let mut at = 0;
        while at < new.len() {
            let run = (1..new.len() - at).find(|&k| new[at + k] != new[at] + k as u32).unwrap_or(new.len() - at);
            self.disk.write_sectors(new[at] * SECTORS_PER_BLOCK, &buf[at * BLOCK_SIZE..(at + run) * BLOCK_SIZE])?;
            at += run;
        }
        self.wrote_fresh(new.len()); // (55단계)
        self.saves_new = true;
        Ok(())
    }

    /// 새 블록들을 그림자의 표에 적어요(자리 순서대로). 적은 수를 함께 돌려줘요.
    pub(super) fn undo_link(&mut self, shadow: &mut Inode, list: &[(usize, u32)], new: &[u32]) -> (usize, Result<(), SysError>) {
        let mut at = 0;
        while at < list.len() {
            if list[at].0 < DIRECT {
                shadow.direct[list[at].0] = new[at];
                at += 1;
                continue;
            }
            // 같은 표에 들어갈 것들을 한 번에 적어요.
            let from = at;
            let r = self.undo_leaf(shadow, list[at].0).and_then(|(table, base)| {
                let mut t = self.get_block(table)?;
                while at < list.len() && list[at].0 < base + PTRS {
                    put_u32(&mut t[..], (list[at].0 - base) * 4, new[at]);
                    at += 1;
                }
                self.put_block(table, &t)
            });
            if r.is_err() {
                return (from, r);
            }
        }
        (at, Ok(()))
    }

    /// index번째 자리를 담은 표와 그 표의 첫 자리(없으면 만들어요)
    fn undo_leaf(&mut self, inode: &mut Inode, index: usize) -> Result<(u32, usize), SysError> {
        if index < DIRECT + PTRS {
            if inode.indirect == 0 {
                inode.indirect = self.alloc_block(true)?;
            }
            return Ok((inode.indirect, DIRECT));
        }
        if inode.dindirect == 0 {
            inode.dindirect = self.alloc_block(true)?;
        }
        let j = (index - DIRECT - PTRS) / PTRS;
        let (table, _) = self.table_slot(inode.dindirect, j, true, true)?.ok_or(SysError::Io)?;
        Ok((table, DIRECT + PTRS + j * PTRS))
    }

    /// moved에 든 자리에서 파일과 그림자의 블록 번호를 맞바꾸고, 둘 다 디스크에 적어요. file은 부른 쪽이 고친 채로 받아요.
    /// giving: 되돌릴 때(true)는 그림자의 블록이 모두 moved 안에 있고, 자를 때(false)는 moved 안에 그림자의 블록이 없어요.
    /// 자를 때는 옛 크기 뒤로 딸려 온 부분을 버려요. 새 표가 필요한데 자리가 없으면(ENOSPC) 바꾸기 전에 멈춰요.
    fn undo_trade(&mut self, ino: u32, file: &mut Inode, saved: &mut Saved, moved: &Ranges, giving: bool) -> Result<(), SysError> {
        let mut shadow = self.undo_shadow(saved)?;
        let map = shadow.map();
        // 1. 그림자에 표가 필요한 곳에 빈 표를 미리 달아요. 뒤로는 새 블록을 받을 일이 없어요.
        let mut r = self.undo_tables(file.indirect, &mut shadow.indirect, 1, DIRECT, moved);
        if r.is_ok() {
            r = self.undo_tables(file.dindirect, &mut shadow.dindirect, 2, DIRECT + PTRS, moved);
        }
        if r.is_err() {
            if shadow.map() != map {
                self.write_inode(saved.shadow, &shadow)?;
            }
            saved.held = self.undo_count(&shadow)?;
            return r;
        }
        // 2. 디스크의 그림자가 블록을 모두 내려놔요.
        if map != shadow.without_map().map() {
            self.write_inode(saved.shadow, &shadow.without_map())?;
        }
        // 3. 바꿔서 파일을 적어요.
        let mut trash = Vec::new();
        for i in 0..DIRECT {
            if moved.contains(i) {
                core::mem::swap(&mut file.direct[i], &mut shadow.direct[i]);
            }
        }
        (file.indirect, shadow.indirect) =
            self.undo_swap_table(file.indirect, shadow.indirect, 1, DIRECT, moved, giving, &mut trash)?;
        (file.dindirect, shadow.dindirect) =
            self.undo_swap_table(file.dindirect, shadow.dindirect, 2, DIRECT + PTRS, moved, giving, &mut trash)?;
        let grown = if giving { 0 } else { file.size.saturating_sub(saved.size) };
        self.write_inode(ino, file)?;
        // 4. 그림자에 새 표를 이어요.
        if grown > 0 {
            let end = blocks(saved.size);
            self.free_from(&mut shadow, end, &mut trash)?;
            let within = (saved.size % BLOCK_SIZE as u64) as usize;
            if within != 0 {
                if let Some((b, _)) = self.block_of(&mut shadow, end - 1, false)? {
                    let mut data = self.get_block(b)?;
                    data[within..].fill(0);
                    self.put_block(b, &data)?;
                }
            }
        }
        self.write_inode(saved.shadow, &shadow)?;
        self.undo_free(&trash)?;
        saved.held = self.undo_count(&shadow)?;
        Ok(())
    }

    /// 파일의 표 f에 옮길 블록이 있나요?
    fn undo_moves_any(&mut self, f: u32, depth: u32, base: usize, moved: &Ranges) -> Result<bool, SysError> {
        let (end, step) = if depth == 1 { (base + PTRS, 1) } else { (base + PTRS * PTRS, PTRS) };
        if f == 0 || !moved.overlaps(base, end) {
            return Ok(false);
        }
        if moved.covers(base, end) {
            return Ok(true);
        }
        let t = self.get_block(f)?;
        for j in 0..PTRS {
            let (b, at) = (get_u32(&t[..], j * 4), base + j * step);
            if b != 0 && if depth == 1 { moved.contains(at) } else { self.undo_moves_any(b, 1, at, moved)? } {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// 파일의 표 f에서 일부만 옮겨야 하는데 그림자에 표 k가 없으면 빈 표를 달아요. 옮길 블록이 없으면 안 달아요
    /// (꽉 찬 디스크에서도 되돌릴 수 있게요). 실패해도 이미 단 표는 k(와 그 위의 표)에 적혀 있어요.
    fn undo_tables(&mut self, f: u32, k: &mut u32, depth: u32, base: usize, moved: &Ranges) -> Result<(), SysError> {
        let end = base + if depth == 1 { PTRS } else { PTRS * PTRS };
        if f == 0 || !moved.overlaps(base, end) || moved.covers(base, end) {
            return Ok(());
        }
        if *k == 0 {
            if !self.undo_moves_any(f, depth, base, moved)? {
                return Ok(());
            }
            self.ready(1)?;
            *k = self.alloc_block(true)?;
        }
        if depth == 2 {
            let tf = self.get_block(f)?;
            for j in 0..PTRS {
                let mut tk = self.get_block(*k)?;
                let old = get_u32(&tk[..], j * 4);
                let mut new = old;
                let r = self.undo_tables(get_u32(&tf[..], j * 4), &mut new, 1, base + j * PTRS, moved);
                if new != old {
                    put_u32(&mut tk[..], j * 4, new);
                    self.put_block(*k, &tk)?;
                }
                r?;
            }
        }
        Ok(())
    }

    /// 표 하나(depth 1은 데이터 블록의 표, 2는 표의 표)에서 moved에 든 자리를 맞바꿔요. 새 (파일 쪽, 그림자 쪽) 번호를 줘요.
    /// 통째로 해당되면 표를 열지 않고 번호만 바꿔요. 다 비게 된 표는 trash에 모아 뒀다가 아무도 안 가리킬 때 돌려줘요.
    #[allow(clippy::too_many_arguments)]
    fn undo_swap_table(&mut self, f: u32, k: u32, depth: u32, base: usize, moved: &Ranges, giving: bool, trash: &mut Vec<u32>)
        -> Result<(u32, u32), SysError> {
        let end = base + if depth == 1 { PTRS } else { PTRS * PTRS };
        if (f == 0 && k == 0) || !moved.overlaps(base, end) {
            return Ok((f, k));
        }
        if moved.covers(base, end) {
            return Ok((k, f));
        }
        if f == 0 {
            // 그림자에 있는 건 모두 돌려주거나(되돌리기) 하나도 안 건드려요(자르기).
            return Ok(if giving { (k, 0) } else { (0, k) });
        }
        if k == 0 {
            return Ok((f, 0)); // 옮길 블록이 있었으면 undo_tables가 표를 달아 뒀어요.
        }
        let (mut tf, mut tk) = (self.get_block(f)?, self.get_block(k)?);
        let mut changed = false;
        for j in 0..PTRS {
            let (a, b) = (get_u32(&tf[..], j * 4), get_u32(&tk[..], j * 4));
            let (na, nb) = if depth == 2 {
                self.undo_swap_table(a, b, 1, base + j * PTRS, moved, giving, trash)?
            } else if a != b && moved.contains(base + j) {
                (b, a)
            } else {
                (a, b)
            };
            if (na, nb) != (a, b) {
                put_u32(&mut tf[..], j * 4, na);
                put_u32(&mut tk[..], j * 4, nb);
                changed = true;
            }
        }
        let mut finish = |table: u32, t: &Block| -> Result<u32, SysError> {
            if is_empty(t) {
                trash.push(table);
                return Ok(0);
            }
            if changed {
                self.put_block(table, t)?;
            }
            Ok(table)
        };
        Ok((finish(f, &tf)?, finish(k, &tk)?))
    }

    /// 파일이 정말 쓰는 바이트(구멍은 빼고, 표 블록은 넣고). 지운 파일을 붙잡아 두는 값이에요.
    pub fn undo_used(&mut self, ino: u32) -> Result<u64, SysError> {
        let inode = self.live(ino)?;
        Ok((self.undo_count(&inode)? + self.dirty_blocks(ino)) * BLOCK_SIZE as u64)
    }

    /// 아이노드가 가리키는 블록 수(표 포함)
    fn undo_count(&mut self, inode: &Inode) -> Result<u64, SysError> {
        let direct = inode.direct.iter().filter(|&&b| b != 0).count() as u64;
        Ok(direct + self.undo_count_table(inode.indirect, 1)? + self.undo_count_table(inode.dindirect, 2)?)
    }

    fn undo_count_table(&mut self, table: u32, depth: u32) -> Result<u64, SysError> {
        if table == 0 {
            return Ok(0);
        }
        let t = self.get_block(table)?;
        let mut n = 1;
        for j in 0..PTRS {
            let b = get_u32(&t[..], j * 4);
            if b != 0 {
                n += if depth == 2 { self.undo_count_table(b, 1)? } else { 1 };
            }
        }
        Ok(n)
    }

    /// 그림자 아이노드와 그 블록을 돌려줘요. 표를 끊고 나서 블록을 돌려주는 순서예요.
    fn undo_drop(&mut self, ino: u32) -> Result<(), SysError> {
        let inode = self.read_inode(ino)?;
        if inode.mode & S_IFMT != S_IFREG || inode.nlink != 0 {
            return Err(SysError::Invalid); // 그림자가 아니에요.
        }
        let mut gone: Vec<u32> = inode.direct.iter().copied().filter(|&b| b != 0).collect();
        if inode.dindirect != 0 {
            let mut top = self.get_block(inode.dindirect)?;
            for j in 0..PTRS {
                let leaf = get_u32(&top[..], j * 4);
                if leaf != 0 {
                    put_u32(&mut top[..], j * 4, 0);
                    self.put_block(inode.dindirect, &top)?;
                    let list = self.undo_leaf_blocks(leaf)?;
                    self.undo_free(&list)?;
                }
            }
            gone.push(inode.dindirect);
        }
        if inode.indirect != 0 {
            gone.extend(self.undo_leaf_blocks(inode.indirect)?);
        }
        self.write_inode(ino, &Inode { mode: 0, ..Inode::new(0, 0, 0) })?;
        self.free_inodes += 1;
        self.inode_hint = self.inode_hint.min(ino);
        self.undo_free(&gone)
    }

    /// 표 블록과 그 표가 가리키는 블록들
    fn undo_leaf_blocks(&mut self, table: u32) -> Result<Vec<u32>, SysError> {
        let t = self.get_block(table)?;
        let mut list: Vec<u32> = (0..PTRS).map(|i| get_u32(&t[..], i * 4)).filter(|&b| b != 0).collect();
        list.push(table);
        Ok(list)
    }

    /// 빈 데이터 블록 n개를 받아요(되도록 이어진 자리). 비트맵 블록은 한 번씩만 써요. 모자라면 하나도 안 받아요.
    pub(super) fn undo_alloc(&mut self, n: usize) -> Result<Vec<u32>, SysError> {
        if self.ro {
            return Err(SysError::ReadOnly);
        }
        if (self.room() as usize) < n {
            return Err(SysError::NoSpace);
        }
        let (start, end) = (self.sb.data_start, self.sb.total_blocks);
        let hint = self.block_hint.clamp(start, end - 1);
        let new: Vec<u32> = (hint..end).chain(start..hint).filter(|&b| self.takeable(b)).take(n).collect();
        if new.len() < n {
            return Err(SysError::NoSpace);
        }
        self.block_hint = new.last().map_or(hint, |b| b + 1);
        self.free_blocks -= n as u32;
        if let Err(e) = self.undo_bits(&new, true) {
            // (54단계) 디스크에 못 적었으면 메모리의 비트맵도 되돌려요. 다시 해 볼 때마다 자리를 잃지 않게요.
            for &b in &new {
                self.bitmap[b as usize / 8] &= !(1 << (b % 8));
            }
            self.free_blocks += n as u32;
            return Err(e);
        }
        Ok(new)
    }

    /// 블록들을 돌려줘요. 비트맵 블록은 한 번씩만 써요.
    pub(super) fn undo_free(&mut self, list: &[u32]) -> Result<(), SysError> {
        let ours = |fs: &DiskFs, b: u32| b >= fs.sb.data_start && b < fs.sb.total_blocks && fs.bit(b);
        let good: Vec<u32> = list.iter().copied().filter(|&b| ours(self, b)).collect();
        for &b in &good {
            self.drop_block(b, true);
            self.block_hint = self.block_hint.min(b);
        }
        self.free_blocks += good.len() as u32;
        self.undo_bits(&good, false)?;
        self.park(&good); // (55단계) 돌려준 일이 확실히 디스크에 간 다음에 다시 써요.
        // 이미 빈 블록이 섞여 있었으면 파일 시스템이 망가진 거예요.
        if good.len() == list.len() { Ok(()) } else { Err(SysError::Io) }
    }

    fn undo_bits(&mut self, list: &[u32], used: bool) -> Result<(), SysError> {
        let mut dirty = Vec::new();
        for &b in list {
            let byte = b as usize / 8;
            if used {
                self.bitmap[byte] |= 1 << (b % 8);
            } else {
                self.bitmap[byte] &= !(1 << (b % 8));
            }
            if !dirty.contains(&(byte / BLOCK_SIZE)) {
                dirty.push(byte / BLOCK_SIZE);
            }
        }
        for which in dirty {
            let mut b = Box::new([0u8; BLOCK_SIZE]);
            b.copy_from_slice(&self.bitmap[which * BLOCK_SIZE..(which + 1) * BLOCK_SIZE]);
            self.put_block(self.sb.bitmap_start + which as u32, &b)?;
        }
        Ok(())
    }
}
