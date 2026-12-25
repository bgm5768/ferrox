//! 두 파일 시스템을 같은 무작위 일로 몰면서 단순한 모형과 견줘요.
use crate::model::{Content, Rng, B};
use crate::syscall::SysError as E;
use crate::vfs::*;
use std::collections::BTreeMap;

pub trait Fs {
    type Saved;
    fn root(&self) -> u64;
    fn create(&mut self, d: u64, n: &str) -> Result<u64, E>;
    fn mkdir(&mut self, d: u64, n: &str) -> Result<u64, E>;
    fn link(&mut self, d: u64, n: &str, i: u64) -> Result<(), E>;
    fn unlink(&mut self, d: u64, n: &str) -> Result<(), E>;
    fn rmdir(&mut self, d: u64, n: &str) -> Result<(), E>;
    fn rename(&mut self, a: u64, x: &str, b: u64, y: &str) -> Result<(), E>;
    fn detach(&mut self, d: u64, n: &str) -> Result<u64, E>;
    fn attach(&mut self, d: u64, n: &str, i: u64) -> Result<(), E>;
    fn opened(&mut self, i: u64);
    fn closed(&mut self, i: u64);
    fn readdir(&mut self, d: u64) -> Vec<(String, u64)>;
    fn lookup(&mut self, d: u64, n: &str) -> Result<u64, E>;
    fn meta(&mut self, i: u64) -> Result<Meta, E>;
    fn read(&mut self, i: u64, off: u64, buf: &mut [u8]) -> Result<usize, E>;
    fn write(&mut self, i: u64, off: u64, b: &[u8]) -> Result<usize, E>;
    fn set_size(&mut self, i: u64, len: u64) -> Result<(), E>;
    fn begin(&mut self, i: u64) -> Result<Self::Saved, E>;
    fn save(&mut self, i: u64, s: &mut Self::Saved, off: u64, len: u64) -> Result<u64, E>;
    fn cut(&mut self, i: u64, s: &mut Self::Saved, len: u64) -> Result<u64, E>;
    fn swap(&mut self, i: u64, s: &mut Self::Saved) -> Result<(), E>;
    fn release(&mut self, s: Self::Saved);
    fn held(s: &Self::Saved) -> u64;
    /// 남은 자리: 다 버린 뒤 처음 값으로 돌아와야 해요
    fn counters(&self) -> (u64, u64);
    /// 구조 검사. held: 살아 있는 Saved들이 쥔 바이트의 합, content: 지금 있는 파일들
    fn check(&mut self, held: u64, nodes: &BTreeMap<u64, Node<Self::Saved>>) where Self: Sized;
    fn spots(&self) -> &'static [u64];
    fn max_write(&self) -> u64;
    fn inject(&mut self, _r: &mut Rng) {}
    fn calm(&mut self) {}
    /// (54단계) 모아 둔 쓰기를 조금 내보내기(writeback 태스크가 아무 때나 하는 일)
    fn background(&mut self, _r: &mut Rng) {}
}

pub struct Ram(pub crate::fs::FileSystem, pub bool);
impl Fs for Ram {
    type Saved = crate::fs::SavedRam;
    fn root(&self) -> u64 { 0 }
    fn create(&mut self, d: u64, n: &str) -> Result<u64, E> { self.0.create(d as usize, n, 0o644, 0, 0).map(|i| i as u64) }
    fn mkdir(&mut self, d: u64, n: &str) -> Result<u64, E> { self.0.mkdir(d as usize, n, 0o755, 0, 0).map(|i| i as u64) }
    fn link(&mut self, d: u64, n: &str, i: u64) -> Result<(), E> { self.0.link(d as usize, n, i as usize) }
    fn unlink(&mut self, d: u64, n: &str) -> Result<(), E> { self.0.unlink(d as usize, n) }
    fn rmdir(&mut self, d: u64, n: &str) -> Result<(), E> { self.0.rmdir(d as usize, n) }
    fn rename(&mut self, a: u64, x: &str, b: u64, y: &str) -> Result<(), E> { self.0.rename(a as usize, x, b as usize, y) }
    fn detach(&mut self, d: u64, n: &str) -> Result<u64, E> { self.0.undo_detach(d as usize, n).map(|i| i as u64) }
    fn attach(&mut self, d: u64, n: &str, i: u64) -> Result<(), E> { self.0.undo_attach(d as usize, n, i as usize) }
    fn opened(&mut self, i: u64) { self.0.opened(i as usize) }
    fn closed(&mut self, i: u64) { self.0.closed(i as usize) }
    fn readdir(&mut self, d: u64) -> Vec<(String, u64)> { self.0.readdir(d as usize).unwrap().into_iter().map(|e| (e.name, (e.ino & 0xffff_ffff) - 1)).collect() }
    fn lookup(&mut self, d: u64, n: &str) -> Result<u64, E> { self.0.lookup(d as usize, n).map(|i| i as u64) }
    fn meta(&mut self, i: u64) -> Result<Meta, E> { self.0.meta(i as usize) }
    fn read(&mut self, i: u64, off: u64, buf: &mut [u8]) -> Result<usize, E> { self.0.read(i as usize, off as usize, buf) }
    fn write(&mut self, i: u64, off: u64, b: &[u8]) -> Result<usize, E> { self.0.write(i as usize, off as usize, b) }
    fn set_size(&mut self, i: u64, len: u64) -> Result<(), E> { self.0.set_size(i as usize, len as usize) }
    fn begin(&mut self, i: u64) -> Result<Self::Saved, E> { self.0.undo_begin(i as usize) }
    fn save(&mut self, i: u64, s: &mut Self::Saved, off: u64, len: u64) -> Result<u64, E> { self.0.undo_save(i as usize, s, off, len) }
    fn cut(&mut self, i: u64, s: &mut Self::Saved, len: u64) -> Result<u64, E> { self.0.undo_save_cut(i as usize, s, len) }
    fn swap(&mut self, i: u64, s: &mut Self::Saved) -> Result<(), E> { self.0.undo_swap(i as usize, s) }
    fn release(&mut self, s: Self::Saved) { self.0.undo_release(s) }
    fn held(s: &Self::Saved) -> u64 { crate::fs::FileSystem::undo_held(s) }
    fn counters(&self) -> (u64, u64) { (self.0.heap_bytes() as u64, self.0.usage().1 as u64) }
    fn check(&mut self, _held: u64, nodes: &BTreeMap<u64, Node<Self::Saved>>) {
        let total: u64 = nodes.values().filter(|n| !n.is_dir).map(|n| n.content.size).sum();
        assert_eq!(self.0.usage().0 as u64, total, "total");
        assert_eq!(self.0.usage().1, nodes.len(), "inodes");
        let stat: u64 = nodes.keys().filter_map(|&i| self.0.data(i as usize).ok()).filter(|d| in_image(d)).map(|d| d.len() as u64).sum();
        assert_eq!(self.0.heap_bytes() as u64, total - stat, "static_bytes");
    }
    fn spots(&self) -> &'static [u64] { &[0, 0, 0, 1, 2, 5, 9, 20, 40] }
    fn max_write(&self) -> u64 { 60_000 }
    fn inject(&mut self, r: &mut Rng) { if self.1 && r.chance(20) { crate::allocator::FAIL_IN.set(1 + r.below(6) as u32) } }
    fn calm(&mut self) { crate::allocator::FAIL_IN.set(0) }
}

static IMAGE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
fn in_image(d: &[u8]) -> bool { !d.is_empty() && IMAGE.get().unwrap().as_ptr_range().contains(&d.as_ptr()) }
pub fn initrd() -> &'static [u8] {
    IMAGE.get_or_init(|| {
        let mut r = Rng(77);
        let mut v = b"MYOSINI2".to_vec();
        let sizes = [0u32, 1, 100, 4095, 4096, 4097, 8192, 20_000, 65_536, 100_001, 300_000, 12_288];
        v.extend((sizes.len() as u32).to_le_bytes());
        for (i, len) in sizes.iter().enumerate() {
            let p = format!("/bin/f{i}");
            v.extend((p.len() as u16).to_le_bytes());
            v.extend(p.as_bytes());
            v.extend(0o100755u32.to_le_bytes());
            v.extend([0; 8]);
            v.extend(len.to_le_bytes());
            v.extend((0..*len).map(|_| r.next() as u8));
        }
        v
    })
}

pub struct Disk { pub fs: crate::diskfs::DiskFs, pub data: std::rc::Rc<std::cell::RefCell<crate::blockdev::Data>> }
impl Disk {
    pub fn new(blocks: u32) -> Disk {
        let d = crate::blockdev::Disk::ram(blocks);
        Disk::mount(d)
    }
    pub fn mount(d: crate::blockdev::Disk) -> Disk {
        let data = d.data.clone();
        let (fs, _) = crate::diskfs::DiskFs::mount(d, false, false).map_err(|e| e.0).expect("mount");
        Disk { fs, data }
    }
}
impl Fs for Disk {
    type Saved = crate::diskfs::SavedDisk;
    fn root(&self) -> u64 { 1 }
    fn create(&mut self, d: u64, n: &str) -> Result<u64, E> { self.fs.create(d as u32, n, 0o644, 0, 0).map(|i| i as u64) }
    fn mkdir(&mut self, d: u64, n: &str) -> Result<u64, E> { self.fs.mkdir(d as u32, n, 0o755, 0, 0).map(|i| i as u64) }
    fn link(&mut self, d: u64, n: &str, i: u64) -> Result<(), E> { self.fs.link(d as u32, n, i as u32) }
    fn unlink(&mut self, d: u64, n: &str) -> Result<(), E> { self.fs.unlink(d as u32, n) }
    fn rmdir(&mut self, d: u64, n: &str) -> Result<(), E> { self.fs.rmdir(d as u32, n) }
    fn rename(&mut self, a: u64, x: &str, b: u64, y: &str) -> Result<(), E> { self.fs.rename(a as u32, x, b as u32, y) }
    fn detach(&mut self, d: u64, n: &str) -> Result<u64, E> { self.fs.undo_detach(d as u32, n).map(|i| i as u64) }
    fn attach(&mut self, d: u64, n: &str, i: u64) -> Result<(), E> { self.fs.undo_attach(d as u32, n, i as u32) }
    fn opened(&mut self, i: u64) { self.fs.opened(i as u32) }
    fn closed(&mut self, i: u64) { self.fs.closed(i as u32) }
    fn readdir(&mut self, d: u64) -> Vec<(String, u64)> { self.fs.readdir(d as u32).unwrap().into_iter().map(|e| (e.name, e.ino)).collect() }
    fn lookup(&mut self, d: u64, n: &str) -> Result<u64, E> { self.fs.lookup(d as u32, n).map(|i| i as u64) }
    fn meta(&mut self, i: u64) -> Result<Meta, E> { self.fs.meta(i as u32) }
    fn read(&mut self, i: u64, off: u64, buf: &mut [u8]) -> Result<usize, E> { self.fs.read(i as u32, off, buf) }
    fn write(&mut self, i: u64, off: u64, b: &[u8]) -> Result<usize, E> { self.fs.write(i as u32, off, b) }
    fn set_size(&mut self, i: u64, len: u64) -> Result<(), E> { self.fs.set_size(i as u32, len) }
    fn begin(&mut self, i: u64) -> Result<Self::Saved, E> { self.fs.undo_begin(i as u32) }
    fn save(&mut self, i: u64, s: &mut Self::Saved, off: u64, len: u64) -> Result<u64, E> { self.fs.undo_save(i as u32, s, off, len) }
    fn cut(&mut self, i: u64, s: &mut Self::Saved, len: u64) -> Result<u64, E> { self.fs.undo_save_cut(i as u32, s, len) }
    fn swap(&mut self, i: u64, s: &mut Self::Saved) -> Result<(), E> { self.fs.undo_swap(i as u32, s) }
    fn release(&mut self, s: Self::Saved) { self.fs.undo_release(s) }
    fn held(s: &Self::Saved) -> u64 { crate::diskfs::DiskFs::undo_held(s) }
    fn counters(&self) -> (u64, u64) { let s = self.fs.stats().unwrap(); (s.free_blocks as u64, s.free_inodes as u64) }
    fn background(&mut self, r: &mut Rng) {
        // 가끔은 메모리가 모자란 척해요(담자마자 내보내야 하는 때).
        if r.chance(50) { crate::allocator::AVAIL.set(if r.chance(2) { 0 } else { 1 << 30 }); }
        match r.below(6) {
            0 => { let cut = self.fs.next_epoch(); for _ in 0..r.below(3) { self.fs.flush_step(cut).unwrap(); } }
            1 if r.chance(4) => self.fs.sync().unwrap(),
            _ => while self.fs.over_limit() { self.fs.flush_step(u64::MAX).unwrap(); },
        }
        self.fs.audit();
    }
    fn check(&mut self, held: u64, nodes: &BTreeMap<u64, Node<Self::Saved>>) {
        self.fs.audit();
        self.fs.settle_all().unwrap();
        self.fs.audit();
        assert_eq!(self.fs.dirty_bytes(), 0);
        let d = self.data.borrow();
        let bytes = crate::image::replay(&d.bytes);
        let r = crate::image::check(&bytes);
        assert!(r.double.is_empty() && r.freed.is_empty() && r.leaked == 0, "double {:?} freed {:?} leaked {}", r.double, r.freed, r.leaked);
        let s = self.fs.stats().unwrap();
        assert_eq!((s.free_blocks, s.free_inodes), (r.free, r.free_inodes), "counters vs bitmap");
        // 노드에 없는 아이노드는 모두 그림자(링크 0): 그 블록의 합이 held의 합
        let mut shadow = 0;
        for (i, n) in &r.inodes {
            if crate::image::hidden(n.uid) { continue; }
            match nodes.get(&(*i as u64)) {
                None => { assert_eq!(n.nlink, 0, "stray inode {i}"); shadow += n.blocks; }
                Some(m) if !m.is_dir => {
                    // 디스크 그림에서 바로 읽은 내용도 모형과 같아야 해요(캐시만 맞으면 안 되니까요).
                    assert_eq!(n.size, m.content.size);
                    for (&at, &b) in &n.map {
                        assert!((at as u64) < n.size.div_ceil(B), "block past end in {i}");
                        assert!(bytes[b as usize * 4096..(b as usize + 1) * 4096] == m.content.block(at)[..], "raw content of {i} at {at}");
                    }
                    for (at, c) in &m.content.blocks { assert!(n.map.contains_key(at) || c.iter().all(|&x| x == 0), "lost block {at} of {i}"); }
                }
                _ => {}
            }
        }
        for i in nodes.keys() { assert!(r.inodes.contains_key(&(*i as u32)), "lost inode {i}"); }
        assert_eq!(shadow * 4096, held, "held");
    }
    fn spots(&self) -> &'static [u64] { &[0, 0, 0, 0, 3, 8, 11, 14, 60, 1030, 1036, 1040, 2059, 2061, 3085] }
    fn max_write(&self) -> u64 { 150_000 }
}

pub struct Node<S> {
    pub is_dir: bool,
    pub names: u32,
    pub kids: BTreeMap<String, u64>,
    pub content: Content,
    /// 이 파일의 기록: (Saved, 반대쪽 내용). hist[..pos]는 한 일, 뒤는 되돌린 일
    pub hist: Vec<(S, Content)>,
    pub pos: usize,
    /// 붙들고 있는 수(limbo)
    pub limbo: u32,
}
impl<S> Node<S> {
    pub fn new(is_dir: bool) -> Node<S> { Node { is_dir, names: 0, kids: BTreeMap::new(), content: Content::default(), hist: vec![], pos: 0, limbo: 0 } }
    fn opens(&self) -> u32 { self.limbo + !self.hist.is_empty() as u32 }
}

#[derive(Default, Debug)]
pub struct Stats { ops: u64, writes: u64, cuts: u64, swaps: u64, nospace: u64, names: u64, checks: u64, drops: u64, grew_on_error: u64 }

pub struct World<F: Fs> { pub fs: F, pub nodes: BTreeMap<u64, Node<F::Saved>>, pub r: Rng, pub st: Stats }

impl<F: Fs> World<F> {
    pub fn new(fs: F, seed: u64) -> World<F> {
        let mut w = World { nodes: BTreeMap::new(), r: Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1), st: Stats::default(), fs };
        let root = w.fs.root();
        w.scan(root);
        w.nodes.get_mut(&root).unwrap().names = 1;
        w
    }
    fn scan(&mut self, d: u64) {
        let mut n = Node::new(true);
        for (name, i) in self.fs.readdir(d) {
            n.kids.insert(name, i);
            if self.fs.meta(i).unwrap().is_dir_() { self.scan(i) } else {
                let mut f = Node::new(false);
                let mut buf = vec![0; self.fs.meta(i).unwrap().size as usize];
                self.fs.read(i, 0, &mut buf).unwrap();
                f.content.write(0, &buf);
                self.nodes.insert(i, f);
            }
            self.nodes.get_mut(&i).unwrap().names = 1;
        }
        self.nodes.insert(d, n);
    }
    fn dirs(&self) -> Vec<u64> { self.nodes.iter().filter(|(_, n)| n.is_dir).map(|(i, _)| *i).collect() }
    pub fn files(&self) -> Vec<u64> { self.nodes.iter().filter(|(_, n)| !n.is_dir).map(|(i, _)| *i).collect() }
    fn name(&mut self) -> String { let i = self.r.below(24); if i == 0 { "x".repeat(250) } else { format!("n{i}") } }
    fn n(&mut self, i: u64) -> &mut Node<F::Saved> { self.nodes.get_mut(&i).unwrap() }

    /// 이름도 연 사람도 없으면 진짜로 없어졌어야 해요
    fn gone(&mut self, i: u64) {
        let n = &self.nodes[&i];
        if n.names == 0 && n.opens() == 0 {
            assert!(n.kids.is_empty());
            self.nodes.remove(&i);
            assert_eq!(self.fs.meta(i).map(|_| ()), Err(E::NotFound), "inode {i} should be gone");
        }
    }
    fn below(&self, d: u64, top: u64) -> bool { d == top || self.nodes[&top].kids.values().any(|&k| self.nodes[&k].is_dir && self.below(d, k)) }

    /// 이 파일의 기록을 자르기: from부터 뒤(되돌린 것), 또는 오래된 것
    fn drop_hist(&mut self, i: u64, range: std::ops::Range<usize>) {
        if self.nodes[&i].hist.is_empty() { return; }
        let gone: Vec<_> = self.n(i).hist.drain(range.clone()).collect();
        if range.start < self.n(i).pos { let cut = range.end.min(self.n(i).pos) - range.start; self.n(i).pos -= cut; }
        for (s, _) in gone { self.st.drops += 1; self.fs.release(s); }
        if self.nodes[&i].hist.is_empty() { self.fs.closed(i); self.gone(i); }
    }
    fn begin(&mut self, i: u64) {
        let (pos, len) = (self.nodes[&i].pos, self.nodes[&i].hist.len());
        if len == 0 { self.fs.opened(i); }
        let s = self.fs.begin(i).unwrap();
        let n = self.n(i);
        n.hist.push((s, n.content.clone()));
        if pos < len { let l = n.hist.len(); n.hist.swap(pos, l - 1); let l = l; self.drop_hist(i, pos + 1..l); }
        self.n(i).pos = pos + 1;
        assert_eq!(self.n(i).hist.len(), pos + 1);
    }
    pub fn swap(&mut self, i: u64, redo: bool) -> bool {
        let n = self.nodes.get_mut(&i).unwrap();
        if if redo { n.pos == n.hist.len() } else { n.pos == 0 } { return false; }
        let at = if redo { n.pos } else { n.pos - 1 };
        let (s, other) = &mut n.hist[at];
        self.st.swaps += 1;
        if std::env::var("TRACE").is_ok_and(|v| v == i.to_string()) { eprintln!("swap redo={redo} at {at}: {} <-> {} held {}", n.content.size, other.size, F::held(s)); }
        match self.fs.swap(i, s) {
            Ok(()) => { std::mem::swap(other, &mut n.content); n.pos = if redo { at + 1 } else { at }; true }
            Err(E::NoSpace) => { self.st.nospace += 1; self.fs.calm(); self.verify(i); false }
            Err(e) => panic!("swap: {e:?}"),
        }
    }
    pub fn off(&mut self) -> u64 {
        let spot = *self.r.pick(self.fs.spots()) * B;
        spot + match self.r.below(4) { 0 => 0, 1 => self.r.below(100), 2 => self.r.below(3 * B), _ => self.r.below(4) * B }
    }
    fn len(&mut self) -> u64 {
        match self.r.below(5) { 0 => 1 + self.r.below(50), 1 => 1 + self.r.below(5000), 2 => B, 3 => (1 + self.r.below(4)) * B, _ => 1 + { let m = self.fs.max_write(); self.r.below(m) } }
    }
    /// 기록 하나를 준비하고 파일을 고쳐요. 되돌린 채면 새 기록을 시작해요.
    pub fn edit(&mut self, i: u64) {
        let trace = std::env::var("TRACE").is_ok_and(|v| v == i.to_string());
        let n = &self.nodes[&i];
        if n.pos == 0 || n.pos != n.hist.len() || self.r.chance(6) { self.begin(i); }
        let size = self.nodes[&i].content.size;
        let top = self.nodes[&i].pos - 1;
        let held = F::held(&self.nodes[&i].hist[top].0);
        let kind = self.r.below(10);
        let r = if kind < 6 {
            // 쓰기(이어 쓰기가 자주)
            let off = if self.r.chance(3) { size } else { self.off() };
            let len = self.len();
            let seed = self.r.next();
            let bytes: Vec<u8> = (0..len).map(|k| (k.wrapping_mul(seed | 1) >> 7) as u8 | 1).collect();
            if trace { eprintln!("write {off} +{len} size {size} pos {}", top + 1); }
            let n = self.nodes.get_mut(&i).unwrap();
            self.st.writes += 1;
            self.fs.inject(&mut self.r);
            let r = self.fs.save(i, &mut n.hist[top].0, off, len);
            r.and_then(|h| { assert_eq!(F::held(&n.hist[top].0).max(held), held + h); if off >= n.hist[top].1.size { assert_eq!(h, 0); } let r = self.fs.write(i, off, &bytes);
                // 원래 있던 diskfs의 버그: 파일 끝 뒤에 쓰다 자리가 없으면(ENOSPC, 0바이트) 크기만 off로 늘어나요.
                if r == Err(E::NoSpace) && off > n.content.size && self.fs.meta(i).unwrap().size == off { n.content.set_size(off); self.st.grew_on_error += 1; }
                r }).map(|k| n.content.write(off, &bytes[..k]))
        } else {
            let len = if self.r.chance(3) { 0 } else if self.r.chance(3) { self.off() } else { self.r.below(size + 1) };
            if trace { eprintln!("size {size} -> {len} pos {}", top + 1); }
            let n = self.nodes.get_mut(&i).unwrap();
            self.st.cuts += 1;
            self.fs.inject(&mut self.r);
            let r = if len < size { self.fs.cut(i, &mut n.hist[top].0, len) } else { Ok(0) };
            r.and_then(|h| { if len < size { assert_eq!(F::held(&n.hist[top].0).max(held), held + h); } self.fs.set_size(i, len) }).map(|_| n.content.set_size(len))
        };
        self.fs.calm();
        if trace { eprintln!("   {r:?} held {}", F::held(&self.nodes[&i].hist[top].0)); }
        match r {
            Ok(()) => {}
            Err(E::NoSpace) => { self.st.nospace += 1; self.after_nospace(i) }
            Err(e) => panic!("edit: {e:?}"),
        }
    }
    /// 실패한 뒤: 파일은 모형과 같아야 하고, 기록은 계속 쓸 수 있어야 해요. 가끔은 자리를 비워요.
    fn after_nospace(&mut self, i: u64) {
        self.verify(i);
        if self.r.chance(3) { let f = self.files(); let v = *self.r.pick(&f); let l = self.nodes[&v].hist.len(); self.drop_hist(v, 0..l); }
        if self.r.chance(3) { let f = self.files(); let v = *self.r.pick(&f); if self.nodes[&v].hist.is_empty() { self.fs.set_size(v, 0).unwrap(); self.n(v).content.set_size(0); } }
    }
    pub fn verify(&mut self, i: u64) {
        let n = &self.nodes[&i];
        let m = self.fs.meta(i).unwrap();
        self.st.checks += 1;
        let want = if n.is_dir { (if n.names > 0 { 2 } else { 0 }) + n.kids.values().filter(|k| self.nodes[k].is_dir).count() as u32 } else { n.names };
        assert_eq!(m.nlink, want, "nlink of {i} dir={}", n.is_dir);
        if n.is_dir {
            let have: BTreeMap<String, u64> = self.fs.readdir(i).into_iter().collect();
            assert_eq!(have, n.kids);
            return;
        }
        assert_eq!(m.size, n.content.size, "size of {i}");
        let end = m.size.div_ceil(B) as u32;
        let mut look: Vec<u32> = n.content.blocks.keys().copied().collect();
        if end <= 80 { look = (0..end).collect(); } else { for _ in 0..8 { look.push(self.r.below(end as u64) as u32); } look.push(end - 1); }
        for b in look {
            let mut buf = [0u8; 4096];
            let k = self.fs.read(i, b as u64 * B, &mut buf).unwrap();
            assert_eq!(k as u64, (m.size - b as u64 * B).min(B));
            assert!(buf == n.content.block(b), "content of {i} at block {b} (size {})", m.size);
        }
    }
    pub fn verify_all(&mut self) {
        for i in self.nodes.keys().copied().collect::<Vec<_>>() { self.verify(i); }
        let held = self.nodes.values().flat_map(|n| n.hist.iter()).map(|h| F::held(&h.0)).sum();
        self.fs.check(held, &self.nodes);
    }
    fn nospace<T>(&mut self, r: Result<T, E>) -> Option<T> {
        match r { Ok(v) => Some(v), Err(E::NoSpace) => { self.st.nospace += 1; None } Err(e) => panic!("name op: {e:?}") }
    }
    pub fn name_op(&mut self) {
        self.st.names += 1;
        let dirs = self.dirs();
        let d = *self.r.pick(&dirs);
        let name = self.name();
        let have = self.nodes[&d].kids.get(&name).copied();
        let live = self.nodes[&d].names > 0;
        match self.r.below(9) {
            0 | 1 => if live && self.nodes.len() < 60 {
                let r = self.fs.create(d, &name);
                if have.is_some() { assert_eq!(r, Err(E::Exists)); return; }
                if let Some(i) = self.nospace(r) { let mut n = Node::new(false); n.names = 1; assert!(self.nodes.insert(i, n).is_none()); self.n(d).kids.insert(name, i); }
            },
            2 => if live && dirs.len() < 15 {
                let r = self.fs.mkdir(d, &name);
                if have.is_some() { assert_eq!(r, Err(E::Exists)); return; }
                if let Some(i) = self.nospace(r) { let mut n = Node::new(true); n.names = 1; assert!(self.nodes.insert(i, n).is_none()); self.n(d).kids.insert(name, i); }
            },
            3 => {
                let files: Vec<u64> = self.files().into_iter().filter(|f| self.nodes[f].names > 0).collect();
                if files.is_empty() || !live { return; }
                let f = *self.r.pick(&files);
                let r = self.fs.link(d, &name, f);
                if have.is_some() { assert_eq!(r, Err(E::Exists)); return; }
                if self.nospace(r).is_some() { self.n(f).names += 1; self.n(d).kids.insert(name, f); }
            }
            4 => if let Some(i) = have {
                let n = &self.nodes[&i];
                if n.is_dir {
                    let r = self.fs.rmdir(d, &name);
                    if !n.kids.is_empty() { assert_eq!(r, Err(E::NotEmpty)); return; }
                    r.unwrap();
                    self.n(i).names = 0;
                } else { self.fs.unlink(d, &name).unwrap(); self.n(i).names -= 1; }
                self.n(d).kids.remove(&name);
                self.gone(i);
            },
            5 | 6 => {
                let kids: Vec<_> = self.nodes[&d].kids.clone().into_iter().collect();
                if kids.is_empty() { assert_eq!(self.fs.detach(d, &name), Err(E::NotFound)); return; }
                let (name, i) = self.r.pick(&kids).clone();
                let n = &self.nodes[&i];
                if n.is_dir && n.opens() == 0 && !n.kids.is_empty() { assert_eq!(self.fs.detach(d, &name), Err(E::NotEmpty)); }
                let hold = n.is_dir || !self.r.chance(4);
                if hold { self.fs.opened(i); self.n(i).limbo += 1; }
                assert_eq!(self.fs.detach(d, &name), Ok(i));
                self.n(d).kids.remove(&name);
                self.n(i).names -= 1;
                self.gone(i);
            }
            7 => {
                let limbo: Vec<u64> = self.nodes.iter().filter(|(_, n)| n.limbo > 0).map(|(i, _)| *i).collect();
                if limbo.is_empty() { return; }
                let i = *self.r.pick(&limbo);
                if self.nodes[&i].is_dir && (self.nodes[&i].names > 0 || self.below(d, i)) { return; }
                let before = self.fs.counters();
                let r = self.fs.attach(d, &name, i);
                if have.is_some() { assert_eq!(r, Err(E::Exists)); return; }
                if r == Err(E::NoSpace) { assert_eq!(self.fs.counters(), before, "failed attach used something"); }
                if self.nospace(r).is_some() { self.n(i).names += 1; self.n(d).kids.insert(name, i); } else { self.verify(i); self.verify(d); }
            }
            _ => {
                // 붙들고 있던 것 하나 놓기(안이 찬 디렉터리는 안부터 떼야 해요)
                let limbo: Vec<u64> = self.nodes.iter().filter(|(_, n)| n.limbo > 0 && (n.names > 0 || n.kids.is_empty())).map(|(i, _)| *i).collect();
                if limbo.is_empty() { return; }
                let i = *self.r.pick(&limbo);
                self.n(i).limbo -= 1;
                self.fs.closed(i);
                self.gone(i);
            }
        }
        if self.r.chance(3) && self.nodes.contains_key(&d) { self.verify(d); }
        // 이름 바꾸기(있던 함수)와도 섞어요
        if self.r.chance(4) {
            let dirs = self.dirs();
            let (a, b) = (*self.r.pick(&dirs), *self.r.pick(&dirs));
            let kids: Vec<_> = self.nodes[&a].kids.clone().into_iter().collect();
            if kids.is_empty() || self.nodes[&b].names == 0 { return; }
            let (x, i) = self.r.pick(&kids).clone();
            let y = self.name();
            if self.nodes[&i].is_dir && self.below(b, i) { return; }
            let old = self.nodes[&b].kids.get(&y).copied();
            let ok = old.map_or(true, |o| o == i || match (self.nodes[&i].is_dir, self.nodes[&o].is_dir) { (true, true) => self.nodes[&o].kids.is_empty(), (false, false) => true, _ => false });
            let r = self.fs.rename(a, &x, b, &y);
            if !ok { assert!(matches!(r, Err(E::NotEmpty | E::IsDir | E::NotDir))); return; }
            if self.nospace(r).is_none() || old == Some(i) { return; }
            if let Some(o) = old { let dir = self.nodes[&o].is_dir; let n = self.n(o); n.names = if dir { 0 } else { n.names - 1 }; self.n(b).kids.remove(&y); }
            self.n(a).kids.remove(&x);
            self.n(b).kids.insert(y, i);
            if let Some(o) = old { self.gone(o); }
        }
    }
    pub fn step(&mut self) {
        self.st.ops += 1;
        self.fs.background(&mut self.r);
        let files = self.files();
        if files.is_empty() || self.r.chance(5) { self.name_op(); return; }
        let i = *self.r.pick(&files[..files.len().min(12)]);
        match self.r.below(20) {
            0..=11 => self.edit(i),
            12..=14 => { for _ in 0..=self.r.below(4) { self.fs.inject(&mut self.r); let r = self.swap(i, false); self.fs.calm(); if !r { break; } } }
            15 | 16 => { for _ in 0..=self.r.below(4) { self.fs.inject(&mut self.r); let r = self.swap(i, true); self.fs.calm(); if !r { break; } } }
            17 => { // 두 번 바꾸면 제자리(쥔 양도)
                let held = self.nodes[&i].hist.get(self.nodes[&i].pos.wrapping_sub(1)).map(|h| F::held(&h.0));
                if self.swap(i, false) { self.verify(i); if self.swap(i, true) { let p = self.nodes[&i].pos - 1; let now = F::held(&self.nodes[&i].hist[p].0); if self.fs.root() == 1 && now > held.unwrap() + 4096 * 4 { panic!("held grew {held:?} -> {now}") } } }
            }
            18 => { let l = self.nodes[&i].hist.len(); if l > 0 { let k = if self.r.chance(4) || self.nodes[&i].pos == 0 { l } else { 1 }; self.drop_hist(i, 0..k) } }
            _ => { let l = self.nodes[&i].hist.len(); if l > 6 { let k = if self.nodes[&i].pos < l - 6 { l } else { l - 6 }; self.drop_hist(i, 0..k) } }
        }
        if self.nodes.contains_key(&i) && self.r.chance(2) { self.verify(i); }
    }
    /// 모두 되돌리고 모두 버려요.
    pub fn finish(&mut self) {
        for i in self.files() {
            while self.nodes[&i].pos > 0 { if !self.swap(i, false) { break; } }
            self.verify(i);
            if self.nodes[&i].hist.len() > 0 { let l = self.nodes[&i].hist.len(); self.drop_hist(i, 0..l); }
        }
        self.verify_all();
    }
    /// root 아래를 다 지우고 붙들고 있던 것도 다 놓아요.
    pub fn wipe(&mut self) {
        for i in self.files() { let l = self.nodes[&i].hist.len(); self.drop_hist(i, 0..l); }
        for d in self.dirs() { for (name, i) in self.nodes[&d].kids.clone() {
            self.fs.opened(i); self.n(i).limbo += 1;
            assert_eq!(self.fs.detach(d, &name), Ok(i));
            self.n(d).kids.remove(&name); self.n(i).names -= 1;
        } }
        for i in self.nodes.keys().copied().collect::<Vec<_>>() { while self.nodes.get(&i).is_some_and(|n| n.limbo > 0) { self.n(i).limbo -= 1; self.fs.closed(i); self.gone(i); } }
        assert_eq!(self.nodes.len(), 1);
        self.verify_all();
    }
}
trait IsDir { fn is_dir_(&self) -> bool; }
impl IsDir for Meta { fn is_dir_(&self) -> bool { self.mode & S_IFMT == S_IFDIR } }

fn drive<F: Fs>(w: &mut World<F>, ops: u64) {
    for k in 0..ops {
        w.step();
        if k % 256 == 0 { w.verify_all(); }
    }
    w.verify_all();
}

pub fn run_ram(seed: u64, rounds: u64, ops: u64) {
    let mut sum = 0;
    for s in seed..seed + rounds {
        CUR.set(s);
        crate::fs::init(initrd()).unwrap();
        let fs = crate::fs::FS.lock().take().unwrap();
        let mut w = World::new(Ram(fs, false), s);
        w.verify_all();
        assert_eq!(w.fs.counters().0, 0, "nothing on the heap at first");
        // initrd 파일들을 고쳤다 되돌리면 다시 initrd를 가리켜야 해요(힙 0).
        for _ in 0..200 { let f = w.files(); let i = *w.r.pick(&f); w.edit(i); if w.r.chance(3) { w.swap(i, false); } if w.r.chance(3) { w.swap(i, true); } }
        let f = w.files();
        for i in f { while w.nodes[&i].pos > 0 { assert!(w.swap(i, false)); } }
        assert_eq!(w.fs.counters().0, 0, "all undone: heap");
        w.verify_all();
        w.fs.1 = true;
        drive(&mut w, ops);
        w.finish();
        w.wipe();
        assert_eq!(w.fs.counters(), (0, 1));
        sum += w.st.ops;
        if s % 8 == 0 || rounds < 5 { println!("ram seed {s}: {:?}", w.st); }
    }
    println!("ram: {sum} ops ok");
}
thread_local! { pub static CUR: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }

pub fn run_disk(seed: u64, rounds: u64, ops: u64) {
    let mut sum = 0;
    for s in seed..seed + rounds {
        CUR.set(s);
        crate::allocator::AVAIL.set(0);
        // 작은 디스크는 자리가 자주 모자라고, 큰 디스크는 넉넉해요.
        let blocks = [130, 220, 400, 5000][(s % 4) as usize];
        let mut w = World::new(Disk::new(blocks), s);
        let start = w.fs.counters();
        for part in 0..4 {
            drive(&mut w, ops / 4);
            if part == 1 { w.finish(); }
            if part == 2 {
                // 껐다 켜기: 기록은 사라지고 그림자는 다음 마운트가 비워요.
                // 떼어 둔 디렉터리가 안이 찬 채로 꺼지면 안의 것이 새요(부른 쪽이 안부터 떼는 게 약속이라) 먼저 비워요.
                loop {
                    let full: Vec<u64> = w.nodes.iter().filter(|(_, n)| n.is_dir && n.names == 0 && !n.kids.is_empty()).map(|(i, _)| *i).collect();
                    if full.is_empty() { break; }
                    for d in full { for (name, i) in w.nodes[&d].kids.clone() {
                        w.fs.opened(i); w.n(i).limbo += 1;
                        assert_eq!(w.fs.detach(d, &name), Ok(i));
                        w.n(d).kids.remove(&name); w.n(i).names -= 1;
                    } }
                }
                w.verify_all();
                let nodes = std::mem::take(&mut w.nodes);
                let bytes = w.fs.data.borrow().bytes.clone();
                w.fs = Disk::mount(crate::blockdev::Disk::from_bytes(bytes));
                w.nodes = nodes;
                for i in w.nodes.keys().copied().collect::<Vec<_>>() { let n = w.n(i); n.hist.clear(); n.pos = 0; n.limbo = 0; }
                w.nodes.retain(|_, n| n.names > 0);
                w.verify_all();
            }
        }
        w.finish();
        w.wipe();
        // 뿌리 디렉터리 자신의 블록만 남아요.
        let root = crate::image::check(&w.fs.data.borrow().bytes).inodes[&1].blocks;
        assert_eq!(w.fs.counters(), (start.0 - root, start.1), "free blocks and inodes are back");
        sum += w.st.ops;
        if s % 8 < 4 && s < seed + 8 { println!("disk seed {s} ({blocks} blocks): {:?}, disk writes {}", w.st, w.fs.data.borrow().writes); }
    }
    println!("disk: {sum} ops ok");
}
