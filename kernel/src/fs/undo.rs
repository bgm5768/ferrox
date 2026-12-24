//! (50단계) 명령 단위 되돌리기의 램디스크 쪽 부품이에요. 무엇을 언제 적어 둘지는 기록하는 쪽이 정하고,
//! 여기는 "이름 떼기·붙이기"와 "내용 남겨 두기·맞바꾸기"만 해요.
//!
//! 내용은 두 가지 모양으로 남겨요.
//!   - 통째로(Whole): 파일을 비우고 새로 쓰는 흔한 경우. Vec을 그대로 옮겨 와서 복사하지 않아요. initrd를 그 자리에서
//!     가리키던 파일(Static)은 조각만 기억하면 되니까 메모리를 하나도 안 써요.
//!   - 블록으로(Blocks): 일부만 고칠 때. 덮일 4 KiB 블록만 복사해 둬요.
//!
//! 지키는 약속: 남겨 두지 않은 블록은 지금 파일의 그 자리가 곧 옛 내용이에요(size까지). 그래서 파일 끝 뒤에 붙여 쓰기만 하면
//! 남길 게 없고, 맞바꿀 때 늘어난 꼬리를 옮기면 돼요. 남긴 블록에서 파일 끝을 넘는 부분은 늘 0이에요.

use super::{FileData, FileSystem, Kind, RAM_MARGIN, ROOT};
use crate::syscall::SysError;
use crate::vfs::Time;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

const BLOCK: usize = 4096;

enum Content {
    Whole(FileData),
    Blocks(BTreeMap<u32, Vec<u8>>),
}

/// 파일 하나의 옛 내용(undo_begin 때의 크기와, 그 뒤에 바뀐 부분의 원래 내용)
pub struct Saved {
    size: usize,
    content: Content,
}

impl Saved {
    /// 남겨 둔 내용의 파일 크기
    pub fn size(&self) -> u64 {
        self.size as u64
    }

    /// 쥐고 있는 힙 바이트. initrd를 가리키는 조각은 0이에요.
    pub fn held(&self) -> u64 {
        match &self.content {
            Content::Whole(FileData::Owned(v)) => v.capacity() as u64,
            Content::Whole(FileData::Static(_)) => 0,
            Content::Blocks(m) => (m.len() * BLOCK) as u64,
        }
    }
}

/// 힙에서 need바이트를 더 써도 커널 몫이 남나요?
fn room(need: usize) -> Result<(), SysError> {
    if need as u64 + RAM_MARGIN > crate::allocator::available() {
        return Err(SysError::NoSpace);
    }
    Ok(())
}

/// from을 담은 새 버퍼(cap만큼 자리를 잡아요). 메모리가 모자라면 커널을 멈추지 않고 ENOSPC예요.
fn copied(from: &[u8], cap: usize) -> Result<Vec<u8>, SysError> {
    let mut v = Vec::new();
    v.try_reserve_exact(cap.max(from.len())).map_err(|_| SysError::NoSpace)?;
    v.extend_from_slice(from);
    Ok(v)
}

/// data의 [from, to) 부분(data보다 뒤면 있는 만큼만)
fn part(data: &[u8], from: usize, to: usize) -> &[u8] {
    &data[from.min(data.len())..to.min(data.len()).max(from.min(data.len()))]
}

/// v(옛 크기에 맞춘 내용) 위에 남겨 둔 블록을 덮어요.
fn overlay(v: &mut [u8], blocks: &BTreeMap<u32, Vec<u8>>) {
    for (&b, old) in blocks {
        let at = b as usize * BLOCK;
        if at < v.len() {
            let n = BLOCK.min(v.len() - at);
            v[at..at + n].copy_from_slice(&old[..n]);
        }
    }
}

/// 옛 내용 전체를 새 버퍼에 만들어요.
fn before(data: &[u8], size: usize, blocks: &BTreeMap<u32, Vec<u8>>) -> Result<Vec<u8>, SysError> {
    room(size)?;
    let mut v = copied(part(data, 0, size), size)?;
    v.resize(size, 0);
    overlay(&mut v, blocks);
    Ok(v)
}

impl FileSystem {
    /// 이름을 떼요. 파일도 되고, 비어 있지 않은 디렉터리도 돼요. 떼어 낸 아이노드 번호를 돌려줘요.
    /// 링크 수: 파일 -1, 디렉터리 -2(자기 이름과 "."), 부모 디렉터리는 하위 디렉터리를 잃으면 -1.
    /// 링크 수와 연 사람이 모두 0이 되면 그 자리에서 지워지니, 다시 붙일 거면 먼저 opened()로 잡아 두세요.
    /// 안 잡아 둔 채로 안이 찬 디렉터리를 떼면 안의 파일을 잃어버리니까 NotEmpty로 거절해요.
    pub fn undo_detach(&mut self, dir: usize, name: &str) -> Result<usize, SysError> {
        let ino = self.lookup(dir, name)?;
        if ino == ROOT {
            return Err(SysError::Busy);
        }
        let is_dir = self.is_dir(ino)?;
        if is_dir && self.inode(ino)?.opens == 0 && !self.entries(ino)?.is_empty() {
            return Err(SysError::NotEmpty);
        }
        let now = Time::now();
        self.entries_mut(dir)?.retain(|(n, _)| n != name);
        let d = self.inode_mut(dir)?;
        d.mtime = now;
        d.ctime = now;
        d.nlink = d.nlink.saturating_sub(is_dir as u32);
        let n = self.inode_mut(ino)?;
        n.ctime = now;
        n.nlink = n.nlink.saturating_sub(if is_dir { 2 } else { 1 });
        self.maybe_free(ino);
        Ok(ino)
    }

    /// 있는 아이노드를 빈 이름에 붙여요(undo_detach의 반대). 이미 있는 이름이면 Exists.
    /// 디렉터리는 이름이 하나뿐이어야 해요: 다른 곳에 붙어 있으면 부른 쪽이 먼저 떼야 해요.
    pub fn undo_attach(&mut self, dir: usize, name: &str, ino: usize) -> Result<(), SysError> {
        Self::check_name(name)?;
        let is_dir = self.is_dir(ino)?;
        if ino == ROOT || ino == dir {
            return Err(SysError::Invalid);
        }
        if self.entries(dir)?.iter().any(|(n, _)| n == name) {
            return Err(SysError::Exists);
        }
        let now = Time::now();
        self.entries_mut(dir)?.push((String::from(name), ino));
        let d = self.inode_mut(dir)?;
        d.mtime = now;
        d.ctime = now;
        d.nlink += is_dir as u32;
        let n = self.inode_mut(ino)?;
        n.ctime = now;
        n.nlink += if is_dir { 2 } else { 1 };
        Ok(())
    }

    /// 지금 크기를 기억해요. 내용은 아직 복사하지 않아요. 보통 파일만 돼요(디렉터리 IsDir, 나머지 Invalid).
    pub fn undo_begin(&mut self, ino: usize) -> Result<Saved, SysError> {
        match &self.inode(ino)?.kind {
            // initrd를 그대로 가리키는 파일: 그 조각만 기억하면 옛 내용이 다 있는 거예요.
            Kind::File(FileData::Static(s)) => Ok(Saved { size: s.len(), content: Content::Whole(FileData::Static(s)) }),
            Kind::File(d) if d.is_empty() => Ok(Saved { size: 0, content: Content::Whole(FileData::Owned(Vec::new())) }),
            Kind::File(d) => Ok(Saved { size: d.len(), content: Content::Blocks(BTreeMap::new()) }),
            Kind::Dir(_) => Err(SysError::IsDir),
            _ => Err(SysError::Invalid),
        }
    }

    /// [off, off+len)에 쓰기 전에: 덮일 블록 가운데 아직 안 남긴 것을 남겨요. 새로 쥔 바이트를 돌려줘요.
    /// ENOSPC여도 saved는 그대로 쓸 수 있어요(그때까지 남긴 블록은 옳은 내용이에요).
    pub fn undo_save(&mut self, ino: usize, saved: &mut Saved, off: u64, len: u64) -> Result<u64, SysError> {
        let size = saved.size;
        let before_held = saved.held();
        let end = off.saturating_add(len).min(size as u64) as usize;
        let Content::Blocks(blocks) = &mut saved.content else { return Ok(0) };
        if off >= end as u64 {
            return Ok(0);
        }
        let data = self.data(ino)?;
        if size <= BLOCK {
            // 작은 파일: 블록 하나를 다 잡지 않고 딱 맞게 통째로 남겨요.
            saved.content = Content::Whole(FileData::Owned(before(data, size, blocks)?));
            return Ok(saved.held().saturating_sub(before_held));
        }
        for b in off as usize / BLOCK..end.div_ceil(BLOCK) {
            if blocks.contains_key(&(b as u32)) {
                continue;
            }
            room(BLOCK)?;
            let mut old = copied(part(data, b * BLOCK, size.min((b + 1) * BLOCK)), BLOCK)?;
            old.resize(BLOCK, 0);
            blocks.insert(b as u32, old);
        }
        Ok(saved.held() - before_held)
    }

    /// 파일을 new_len으로 줄이기 전에: 잘려 나갈 내용을 남겨요. 새로 쥔 바이트를 돌려줘요.
    /// 거의 다 자르면(0으로 자르기 포함) 복사하지 않고 Vec을 통째로 옮겨 와요. 그때는 파일이 이미 new_len으로 줄어 있어요
    /// (부른 쪽은 그대로 set_size를 부르면 돼요). ENOSPC면 파일은 그대로예요.
    pub fn undo_save_cut(&mut self, ino: usize, saved: &mut Saved, new_len: u64) -> Result<u64, SysError> {
        let size = saved.size;
        let held = saved.held();
        let Content::Blocks(blocks) = &mut saved.content else { return Ok(0) };
        let n = self.inode_mut(ino)?;
        let Kind::File(data) = &mut n.kind else { return Err(SysError::Invalid) };
        let now_len = data.len();
        if new_len >= size as u64 || new_len >= now_len as u64 {
            return Ok(0);
        }
        let new_len = new_len as usize;
        if new_len > size / 8 {
            return self.undo_save(ino, saved, new_len as u64, (size - new_len) as u64);
        }
        room(new_len)?;
        let head = FileData::Owned(copied(&data[..new_len], new_len)?);
        let was_static = matches!(data, FileData::Static(_));
        let whole = match data {
            // 옮겨 올 Vec이 옛 내용보다 훨씬 크면(그사이 크게 늘었으면) 필요한 만큼만 새로 만들어요.
            FileData::Owned(v) if v.capacity() <= size * 2 => {
                if now_len < size && v.capacity() < size {
                    room(size)?;
                    v.try_reserve_exact(size - now_len).map_err(|_| SysError::NoSpace)?;
                }
                let mut v = core::mem::take(v);
                v.resize(size, 0);
                overlay(&mut v, blocks);
                v
            }
            _ => before(data, size, blocks)?,
        };
        *data = head;
        self.total = self.total - now_len + new_len;
        if was_static {
            self.static_bytes -= now_len;
        }
        saved.content = Content::Whole(FileData::Owned(whole));
        Ok(saved.held().saturating_sub(held))
    }

    /// 맞바꾸기: 파일은 남겨 둔 내용과 크기로 돌아가고, saved는 방금까지의 파일 내용을 갖게 돼요. 두 번 하면 제자리예요.
    /// ENOSPC면 둘 다 그대로예요. 권한과 주인은 안 건드려요(mtime, ctime은 지금이 돼요).
    pub fn undo_swap(&mut self, ino: usize, saved: &mut Saved) -> Result<(), SysError> {
        let n = self.inode_mut(ino)?;
        let Kind::File(data) = &mut n.kind else { return Err(SysError::Invalid) };
        let (now_len, size) = (data.len(), saved.size);
        let was_static = matches!(data, FileData::Static(_));
        match (&mut saved.content, &mut *data) {
            (Content::Whole(w), d) => core::mem::swap(w, d),
            // 꼬리가 옛 내용보다 길면: 꼬리를 블록으로 옮기는 것보다 옛 내용을 새로 만들고 Vec을 통째로 넘기는 게 싸요.
            (Content::Blocks(blocks), FileData::Owned(v)) if now_len <= size * 2 => {
                // 1. 메모리가 드는 일을 먼저 다 해요. 여기까지는 실패해도 아무것도 안 바뀌어요.
                let mut tail = Vec::new();
                if now_len > size {
                    let (first, end) = (size / BLOCK, now_len.div_ceil(BLOCK));
                    room((end - first) * BLOCK)?;
                    tail.try_reserve_exact(end - first).map_err(|_| SysError::NoSpace)?;
                    for b in first..end {
                        if !blocks.contains_key(&(b as u32)) {
                            let mut now = copied(part(v, b * BLOCK, (b + 1) * BLOCK), BLOCK)?;
                            now.resize(BLOCK, 0);
                            tail.push((b as u32, now));
                        }
                    }
                } else if v.capacity() < size {
                    room(size)?;
                    v.try_reserve_exact(size - now_len).map_err(|_| SysError::NoSpace)?;
                }
                // 2. 남겨 둔 블록과 파일의 그 자리를 맞바꿔요. 양쪽 다 끝을 넘는 부분은 0이에요.
                v.resize(now_len.max(size), 0);
                for (&b, old) in blocks.iter_mut() {
                    let at = b as usize * BLOCK;
                    if at < v.len() {
                        let n = BLOCK.min(v.len() - at);
                        v[at..at + n].swap_with_slice(&mut old[..n]);
                    }
                }
                blocks.extend(tail);
                blocks.retain(|&b, _| (b as usize) * BLOCK < now_len);
                v.truncate(size);
            }
            (Content::Blocks(blocks), d) => {
                let old = FileData::Owned(before(d, size, blocks)?);
                saved.content = Content::Whole(core::mem::replace(d, old));
            }
        }
        let is_static = matches!(data, FileData::Static(_));
        let now = Time::now();
        n.mtime = now;
        n.ctime = now;
        saved.size = now_len;
        self.total = self.total - now_len + size;
        if was_static {
            self.static_bytes -= now_len;
        }
        if is_static {
            self.static_bytes += size;
        }
        Ok(())
    }

    /// 남겨 둔 것을 버려요.
    pub fn undo_release(&mut self, saved: Saved) {
        drop(saved);
    }

    /// 쥐고 있는 바이트(힙). save·cut·swap 뒤에 바뀌어요.
    pub fn undo_held(saved: &Saved) -> u64 {
        saved.held()
    }

    /// 파일 안의 bytes만 바꿔 넣어요(시각은 그대로, 파일 끝을 넘는 부분은 버려요). 같은 내용이면 아무것도 안 해요.
    /// shm::sync_back이 MAP_SHARED 페이지의 내용을 파일로 옮길 때 써요.
    pub fn undo_patch(&mut self, ino: usize, offset: usize, bytes: &[u8]) -> Result<(), SysError> {
        let n = self.inode_mut(ino)?;
        let Kind::File(data) = &mut n.kind else { return Err(SysError::Invalid) };
        let len = data.len();
        let end = (offset + bytes.len()).min(len);
        if offset >= end || data[offset..end] == bytes[..end - offset] {
            return Ok(());
        }
        let was_static = matches!(data, FileData::Static(_));
        if was_static {
            room(len)?;
        }
        data.make_mut(0)?[offset..end].copy_from_slice(&bytes[..end - offset]);
        if was_static {
            self.static_bytes -= len;
        }
        Ok(())
    }
}
