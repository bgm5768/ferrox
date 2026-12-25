//! (55단계) 디스크에 남기는 쪽지: 되돌리기 기록(undo.rs)이 껐다 켜도 남아 있게 해요.
//!
//! 기록이 하는 말("이 명령은 이 이름을 지웠고, 전에는 이 아이노드였어요")을 쪽지 하나하나로 숨은 아이노드(uid가 NOTE_UID)에 적어요.
//! 쪽지도 구조 블록처럼 put_block으로 고쳐서, 파일을 바꾸는 일과 같은 저널 기록에 들어가요. 그래서 꺼져도 둘이 어긋나지 않아요:
//! 지운 파일이 있으면 그것을 되살릴 쪽지도 있고, 쪽지가 있으면 그것이 붙잡은 옛 내용도 있어요.
//!
//!   파일은 32바이트 칸의 배열이에요. 0번 칸은 머리, 쪽지 하나는 이어진 칸 몇 개예요.
//!     칸 수 u16 (0이면 빈칸) | 글 길이 u16 | 붙잡은 아이노드 u32 | 그 아이노드의 세대 u32 | 그림자 아이노드 u32 | 글
//!
//! 붙잡은 아이노드: 이름이 없어진(링크 수 0) 파일이라도 쪽지가 붙잡고 있으면 마운트할 때 안 지워요. 아이노드 번호는 다시 쓰일 수
//! 있어서 세대(만들 때마다 달라지는 수)까지 같아야 해요. 그림자는 그 파일의 옛 내용을 쥔 이름 없는 아이노드예요(undo.rs).
//!
//! 옛 커널(54단계까지)은 쪽지를 몰라서 붙잡아 둔 파일을 지워 버려요. 그래서 깔끔히 내릴 때 머리에 마운트 횟수를 적어 두고, 다음에
//! 켤 때 다르면(그 사이에 옛 커널이 썼으면) 쪽지를 모두 버려요.

use super::*;

pub(super) const NOTE_UID: u32 = 0x4E4F_5445;
const MAGIC: u64 = u64::from_le_bytes(*b"MyFSnote");
/// 칸 하나의 크기
pub const UNIT: usize = 32;
const HEAD: usize = 16;
const PER_BLOCK: u32 = (BLOCK_SIZE / UNIT) as u32;
/// 한 번에 늘리는 블록 수
const GROW: u32 = 4;
/// 쪽지 하나의 가장 긴 글
pub const NOTE_MAX: usize = 60_000;

pub(super) struct Notes {
    ino: u32,
    /// 파일의 칸 수
    units: u32,
    /// 빈칸들: 시작 -> 수(붙은 것은 합쳐요)
    free: BTreeMap<u32, u32>,
}

impl Notes {
    fn give(&mut self, mut at: u32, mut n: u32) {
        if let Some((&s, &len)) = self.free.range(..at).next_back() {
            if s + len == at {
                self.free.remove(&s);
                (at, n) = (s, n + len);
            }
        }
        if let Some(len) = self.free.remove(&(at + n)) {
            n += len;
        }
        self.free.insert(at, n);
    }

    fn take(&mut self, n: u32) -> Option<u32> {
        let (&at, &len) = self.free.iter().find(|(_, &len)| len >= n)?;
        self.free.remove(&at);
        if len > n {
            self.free.insert(at + n, len - n);
        }
        Some(at)
    }
}

/// 마운트할 때 읽은 쪽지 하나
pub struct Note {
    /// 쪽지의 자리(이름처럼 써요)
    pub at: u32,
    /// 붙잡은 아이노드(없으면 0). 그새 없어졌거나 다른 파일이 됐으면 ok가 false예요.
    pub ino: u32,
    /// 옛 내용을 쥔 그림자(없으면 0)
    pub shadow: u32,
    pub ok: bool,
    pub body: Vec<u8>,
}

/// 글 length바이트 쪽지가 차지하는 칸 수
fn units(len: usize) -> u32 {
    (HEAD + len).div_ceil(UNIT) as u32
}

/// 글 length바이트 쪽지가 차지하는 바이트
pub fn note_bytes(len: usize) -> u64 {
    units(len) as u64 * UNIT as u64
}

impl DiskFs {
    /// 쪽지를 남길 수 있는 디스크인가요(저널이 있어야 해요)
    pub fn keeps_notes(&self) -> bool {
        !self.ro && self.log.is_some()
    }

    /// 쪽지를 적어요. at이 0이면 새로, 아니면 그 자리의 것을 고쳐요(길어지면 자리가 바뀔 수 있어요). 쪽지의 자리를 돌려줘요.
    /// holds: 붙잡을 아이노드와 그림자(0이면 없음). 자리가 없으면 ENOSPC이고 옛 쪽지는 그대로예요.
    pub fn note_set(&mut self, at: u32, holds: (u32, u32), body: &[u8]) -> Result<u32, SysError> {
        if !self.keeps_notes() || body.len() > NOTE_MAX {
            return Err(SysError::NoSpace);
        }
        self.op(|fs| fs.note_put(at, holds, body))
    }

    fn note_put(&mut self, at: u32, (ino, shadow): (u32, u32), body: &[u8]) -> Result<u32, SysError> {
        self.open_notes()?;
        let need = units(body.len());
        let have = if at != 0 { self.note_size(at)? } else { 0 };
        let place = if have >= need && have <= need * 2 { at } else { self.note_room(need)? };
        let gen = if ino != 0 { self.read_inode(ino)?.gen } else { 0 };
        let size = if place == at { have } else { need };
        let mut raw = vec![0u8; size as usize * UNIT]; // 남는 칸은 0으로
        raw[..2].copy_from_slice(&(size as u16).to_le_bytes());
        raw[2..4].copy_from_slice(&(body.len() as u16).to_le_bytes());
        put_u32(&mut raw, 4, ino);
        put_u32(&mut raw, 8, gen);
        put_u32(&mut raw, 12, shadow);
        raw[HEAD..HEAD + body.len()].copy_from_slice(body);
        self.note_bytes_at(place, &raw)?;
        if place != at && at != 0 {
            self.note_clear(at, have)?;
        }
        Ok(place)
    }

    /// 쪽지를 지워요.
    pub fn note_del(&mut self, at: u32) -> Result<(), SysError> {
        if at == 0 || self.log.is_none() || self.notes.is_none() {
            return Ok(());
        }
        if self.ro {
            self.doomed.push(at); // 다시 rw가 되면 지워요.
            return Ok(());
        }
        self.op(|fs| {
            let have = fs.note_size(at)?;
            fs.note_clear(at, have)
        })
    }

    fn note_clear(&mut self, at: u32, n: u32) -> Result<(), SysError> {
        if n == 0 {
            return Err(SysError::Io);
        }
        self.note_bytes_at(at, &vec![0u8; n as usize * UNIT])?;
        let notes = self.notes.as_mut().unwrap();
        notes.give(at, n);
        // 끝이 많이 비었으면 파일을 줄여요.
        let (ino, units) = (notes.ino, notes.units);
        if notes.free.first_key_value() == Some((&1, &(units - 1))) {
            // 쪽지가 하나도 없어요: 파일째 지워서 자리를 모두 돌려줘요.
            self.notes = None;
            self.sb.notes = 0;
            return self.destroy(ino);
        }
        if let Some((&s, &len)) = notes.free.iter().next_back() {
            let keep = s.div_ceil(PER_BLOCK) + GROW;
            if s + len == units && units / PER_BLOCK > keep + 4 * GROW {
                notes.free.insert(s, keep * PER_BLOCK - s);
                notes.units = keep * PER_BLOCK;
                self.set_size(ino, keep as u64 * BLOCK_SIZE as u64)?;
            }
        }
        Ok(())
    }

    /// 쪽지가 차지한 칸 수
    fn note_size(&mut self, at: u32) -> Result<u32, SysError> {
        let ino = self.notes.as_ref().ok_or(SysError::NotFound)?.ino;
        let (mut n, mut h) = (self.read_inode(ino)?, [0u8; 2]);
        if self.read_data(&mut n, at as u64 * UNIT as u64, &mut h)? == h.len() { Ok(u16::from_le_bytes(h) as u32) } else { Err(SysError::Io) }
    }

    /// 칸 at부터 바이트들을 고쳐요(블록은 이미 있어요).
    fn note_bytes_at(&mut self, at: u32, raw: &[u8]) -> Result<(), SysError> {
        let mut n = self.read_inode(self.notes.as_ref().unwrap().ino)?;
        let mut done = 0;
        while done < raw.len() {
            let pos = at as usize * UNIT + done;
            let (i, within) = (pos / BLOCK_SIZE, pos % BLOCK_SIZE);
            let len = (BLOCK_SIZE - within).min(raw.len() - done);
            let (b, _) = self.block_of(&mut n, i, false)?.ok_or(SysError::Io)?;
            let mut page = self.get_block(b)?;
            page[within..within + len].copy_from_slice(&raw[done..done + len]);
            self.put_block(b, &page)?;
            done += len;
        }
        Ok(())
    }

    /// 이어진 빈칸 n개. 모자라면 파일을 늘려요.
    fn note_room(&mut self, n: u32) -> Result<u32, SysError> {
        if let Some(at) = self.notes.as_mut().unwrap().take(n) {
            return Ok(at);
        }
        let (ino, units) = { let x = self.notes.as_ref().unwrap(); (x.ino, x.units) };
        let more = n.div_ceil(PER_BLOCK).max(GROW);
        if self.room() < more + 3 {
            return Err(SysError::NoSpace);
        }
        self.ready(more + 3)?;
        let mut node = self.read_inode(ino)?;
        for i in 0..more {
            let (b, _) = self.block_of(&mut node, (units / PER_BLOCK + i) as usize, true)?.ok_or(SysError::Io)?;
            self.put_block(b, &[0u8; BLOCK_SIZE])?;
        }
        node.size = (units as u64 / PER_BLOCK as u64 + more as u64) * BLOCK_SIZE as u64;
        self.write_inode(ino, &node)?;
        let notes = self.notes.as_mut().unwrap();
        notes.units += more * PER_BLOCK;
        notes.give(units, more * PER_BLOCK);
        notes.take(n).ok_or(SysError::NoSpace)
    }

    /// 쪽지 파일이 없으면 만들어요.
    fn open_notes(&mut self) -> Result<(), SysError> {
        if self.notes.is_some() {
            return Ok(());
        }
        if self.room() < GROW + 3 {
            return Err(SysError::NoSpace);
        }
        let mut n = Inode::new(S_IFREG, NOTE_UID, journal::LOG_GID);
        let ino = self.alloc_inode(&n)?;
        let (b, _) = self.block_of(&mut n, 0, true)?.ok_or(SysError::Io)?;
        let mut head = Box::new([0u8; BLOCK_SIZE]);
        put_u64(&mut head[..], 0, MAGIC);
        self.put_block(b, &head)?;
        n.size = BLOCK_SIZE as u64;
        n.gen = self.read_inode(ino)?.gen;
        self.write_inode(ino, &n)?;
        self.sb.notes = ino; // 디스크의 슈퍼블록에는 내릴 때 가요. 그 전에 꺼지면 표시를 보고 찾아요.
        self.notes = Some(Notes { ino, units: PER_BLOCK, free: BTreeMap::from([(1, PER_BLOCK - 1)]) });
        Ok(())
    }

    /// 읽기 전용인 동안 못 지운 쪽지들을 지워요.
    pub(super) fn clear_doomed(&mut self) -> Result<(), SysError> {
        let list = core::mem::take(&mut self.doomed);
        if list.is_empty() {
            return Ok(());
        }
        self.op(|fs| list.into_iter().try_for_each(|at| fs.note_del(at)))
    }

    pub(super) fn is_notes(n: &Inode) -> bool {
        n.mode == S_IFREG && n.uid == NOTE_UID && n.gid == journal::LOG_GID && n.nlink == 1
    }

    /// 마운트할 때: 쪽지 파일을 읽어요. 믿을 수 없으면(망가졌거나 그 사이에 옛 커널이 썼어요) false.
    pub(super) fn load_notes(&mut self, ino: u32) -> Result<bool, SysError> {
        let mut n = self.read_inode(ino)?;
        if !Self::is_notes(&n) || n.size == 0 || n.size % BLOCK_SIZE as u64 != 0 || n.size > u32::MAX as u64 {
            return Ok(false);
        }
        // 디스크보다 클 수는 없어요. 망가진 크기 때문에 커널이 메모리를 다 쓰지 않게요.
        let mut raw = Vec::new();
        if n.size > self.sb.total_blocks as u64 * BLOCK_SIZE as u64 || raw.try_reserve_exact(n.size as usize).is_err() {
            return Ok(false);
        }
        raw.resize(n.size as usize, 0u8);
        self.read_data(&mut n, 0, &mut raw)?;
        if get_u64(&raw, 0) != MAGIC || !(self.sb.logged || get_u32(&raw, 8) == self.sb.mount_count) {
            return Ok(false);
        }
        let mut notes = Notes { ino, units: (raw.len() / UNIT) as u32, free: BTreeMap::new() };
        let mut found = Vec::new();
        let mut at = 1;
        while at < notes.units {
            let r = &raw[at as usize * UNIT..];
            let (n, len) = (u16::from_le_bytes([r[0], r[1]]) as u32, u16::from_le_bytes([r[2], r[3]]) as usize);
            if n == 0 {
                notes.give(at, 1);
                at += 1;
                continue;
            }
            if at + n > notes.units || units(len) > n {
                return Ok(false);
            }
            let (held, gen, shadow) = (get_u32(r, 4), get_u32(r, 8), get_u32(r, 12));
            let there = |fs: &mut Self, i: u32| if i == 0 || i >= fs.sb.inode_count { Ok(None) } else { fs.read_inode(i).map(Some) };
            let ok = (held == 0 || there(self, held)?.is_some_and(|i| i.mode != 0 && i.gen == gen))
                && (shadow == 0 || there(self, shadow)?.is_some_and(|i| i.mode == S_IFREG && i.nlink == 0));
            found.push(Note { at, ino: held, shadow, ok, body: r[HEAD..HEAD + len].to_vec() });
            at += n;
        }
        self.notes = Some(notes);
        self.found = found;
        Ok(true)
    }

    /// 이 아이노드를 붙잡은 쪽지가 있나요(마운트할 때 읽은 것 가운데)
    pub(super) fn noted_inodes(&self) -> BTreeSet<u32> {
        self.found.iter().filter(|n| n.ok).flat_map(|n| [n.ino, n.shadow]).filter(|&i| i != 0).collect()
    }

    /// 마운트할 때 읽은 쪽지들을 가져가요. 붙잡은 아이노드를 쓰려면 opened로 잡고 나서 sweep을 불러야 해요.
    /// again: 이미 챙겨 갔던 것을 다시(내리려고 놓았는데 못 내렸을 때).
    pub fn take_notes(&mut self, again: bool) -> Vec<Note> {
        if let (true, Some(n)) = (again && self.found.is_empty() && !self.ro, self.notes.as_ref()) {
            let ino = n.ino;
            let logged = core::mem::replace(&mut self.sb.logged, true);
            let _ = self.load_notes(ino);
            self.sb.logged = logged;
        }
        core::mem::take(&mut self.found)
    }

    /// 쪽지를 다 챙긴 다음에: 이름도 없고 아무도 안 붙잡은 아이노드를 비워요. 비운 수를 돌려줘요.
    pub fn sweep(&mut self) -> Result<usize, SysError> {
        let mut n = 0;
        for ino in core::mem::take(&mut self.unclaimed) {
            if !self.opens.contains_key(&ino) && matches!(self.read_inode(ino), Ok(i) if i.mode != 0 && i.nlink == 0) {
                self.op(|fs| fs.destroy(ino))?;
                n += 1;
            }
        }
        Ok(n)
    }

    /// 깔끔히 내리기 전에: 다음 커널이 쪽지를 믿어도 되는지 알게 마운트 횟수를 적어요.
    pub(super) fn sign_notes(&mut self) -> Result<(), SysError> {
        let Some(ino) = self.notes.as_ref().map(|n| n.ino) else { return Ok(()) };
        let mut n = self.read_inode(ino)?;
        let (b, _) = self.block_of(&mut n, 0, false)?.ok_or(SysError::Io)?;
        let mut head = self.get_block(b)?;
        put_u32(&mut head[..], 8, self.sb.mount_count);
        self.put_block(b, &head)
    }

    /// 되돌리기 기록이 이 아이노드를 놓아요. 지우지는 않아요(쪽지가 디스크에 남아서 다음 마운트 때 다시 잡아요).
    pub fn leave(&mut self, ino: u32) {
        if let Some(n) = self.opens.get_mut(&ino) {
            *n -= 1;
            if *n == 0 {
                self.opens.remove(&ino);
                self.rewritten.remove(&ino);
            }
        }
    }
}
