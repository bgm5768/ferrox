//! (55단계) 저널: 장치가 쓰기 캐시의 것을 아무 순서로나, 섹터마다 잃어도(찢어진 블록까지) 구조가 앞뒤가 맞는지 봐요.
//!   - 되살린 폴더 나무(이름, 아이노드, 권한, 링크 수, 심볼릭 링크)는 일 하나하나 사이의 어느 한 순간과 똑같아요: 반만 된 일이 없어요.
//!     그 순간은 마지막으로 flush된 때보다 뒤이고, 장치가 아무것도 안 잃었으면 바로 마지막 일 뒤(하던 중이면 그 앞이나 뒤)예요.
//!   - 새는 블록도, 두 파일이 나눠 가진 블록도, 비트맵에 없는 블록도 없어요.
//!   - 파일의 섹터마다 그 파일에 언젠가 있던 내용이에요. fsync한 뒤 안 바꾼 파일은 그대로예요.
//!   - 되살린 디스크에서 이어서 일하고, 또 꺼지고, 또 살려도 그래요.
use crate::diskfs::DiskFs;
use crate::model::{Content, Rng, B};
use std::collections::BTreeMap;

#[derive(Clone)]
struct File { now: Content, seen: Vec<Content>, synced: bool }
#[derive(Clone, Default)]
struct Dir { kids: BTreeMap<String, u32>, mode: u32 }
#[derive(Clone, Default)]
struct Tree { dirs: BTreeMap<u32, Dir>, files: BTreeMap<u32, u32>, links: BTreeMap<u32, String>, }

impl Tree {
    fn text(&self) -> String {
        let mut out = String::new();
        let mut todo = vec![(1u32, String::new())];
        while let Some((d, path)) = todo.pop() {
            out += &format!("{path}/ {d} {:o}\n", self.dirs[&d].mode);
            for (n, i) in &self.dirs[&d].kids {
                let p = format!("{path}/{n}");
                if self.dirs.contains_key(i) { todo.push((*i, p)); }
                else if let Some(t) = self.links.get(i) { out += &format!("{p} -> {t}\n"); }
                else { let nl = self.dirs.values().flat_map(|d| d.kids.values()).filter(|x| *x == i).count(); out += &format!("{p} {i} {:o} x{nl}\n", self.files[i]); }
            }
        }
        out
    }
}

/// 디스크에서 바로 읽은 나무(모형과 같은 모양의 글)
fn read_tree(fs: &mut DiskFs) -> String {
    let mut out = String::new();
    let mut todo = vec![(1u32, String::new())];
    while let Some((d, path)) = todo.pop() {
        out += &format!("{path}/ {d} {:o}\n", fs.meta(d).unwrap().mode & 0o7777);
        let mut kids: Vec<_> = fs.readdir(d).unwrap().into_iter().map(|e| (e.name, e.ino as u32)).collect();
        kids.sort();
        let subs = kids.iter().filter(|k| fs.is_dir(k.1).unwrap()).count() as u32;
        assert_eq!(fs.meta(d).unwrap().nlink, 2 + subs, "links of dir {d}");
        for (n, i) in kids {
            let p = format!("{path}/{n}");
            let m = fs.meta(i).unwrap();
            match m.mode & 0o170000 {
                0o040000 => todo.push((i, p)),
                0o120000 => out += &format!("{p} -> {}\n", fs.readlink(i).unwrap()),
                _ => out += &format!("{p} {i} {:o} x{}\n", m.mode & 0o7777, m.nlink),
            }
        }
    }
    out
}

pub fn run(seed: u64, rounds: u64, ops: u64) {
    let (mut cuts, mut whole, mut older, mut replays, mut fsynced, mut made) = (0u64, 0u64, 0u64, 0usize, 0u64, 0u64);
    let (mut split, mut midway) = (0, 0);
    let mut stats = crate::diskfs::LogStats::default();
    for s in seed..seed + rounds {
        let mut r = Rng(s.wrapping_mul(0x9E3779B97F4A7C15) | 1);
        crate::allocator::AVAIL.set(if s % 4 == 0 { 0 } else { 1 << 30 });
        let blocks = [300u32, 700, 2000, 6000][(s % 4) as usize];
        let mut bytes = vec![0u8; blocks as usize * 4096];
        let mut t = Tree::default();
        t.dirs.insert(1, Dir { kids: BTreeMap::new(), mode: 0o755 });
        let mut files: BTreeMap<u32, File> = BTreeMap::new();
        for life in 0..4 {
            let disk = crate::blockdev::Disk::from_bytes(bytes);
            let data = disk.data.clone();
            let (mut fs, info) = DiskFs::mount(disk, false, false).unwrap_or_else(|e| panic!("seed {s} life {life}: mount {:?}", e.0));
            assert!(info.journal, "seed {s}: no journal");
            replays += info.replayed;
            assert_eq!(read_tree(&mut fs), t.text(), "seed {s} life {life}");
            crate::blockdev::Disk { sectors: 0, data: data.clone() }.cache_on();
            let odds = [2, 4, 20, u64::MAX][r.below(4) as usize];
            // 넷에 셋은 요청 하나하나 사이 아무 데서나 꺼져요(checkpoint 도중에도요).
            if r.chance(4) { None } else { let most = [10, 60, 600][r.below(3) as usize]; Some(r.below(most)) }.map(|n| data.borrow_mut().cut_in = Some((n, Rng(r.next() | 1), odds)));
            // 어느 순간들이 되살아날 수 있나: 마지막 flush 뒤의 나무들
            let mut states: Vec<(Tree, BTreeMap<u32, File>)> = vec![(t.clone(), files.clone())];
            let mut flushes = data.borrow().flushes;
            let stop = r.below(ops) + 1;
            // 여러 일을 하나로 묶기(hold ~ let_go): 되살리면 다 있거나 하나도 없어야 해요. 자리가 모자라서 도중에 적은 때만 빼고요.
            let (mut group, mut inside, mut commits, mut groups_split) = (0u64, Vec::new(), 0, 0u64);
            let mut grave: BTreeMap<u32, Vec<Content>> = BTreeMap::new();
            for k in 0..stop {
                let dirs: Vec<u32> = t.dirs.keys().copied().collect();
                let d = *r.pick(&dirs);
                let name = format!("n{}", r.below(10));
                let have = t.dirs[&d].kids.get(&name).copied();
                if group == 0 && r.chance(40) { let most = if r.chance(3) { 400 } else { 20 }; group = 1 + r.below(most); fs.hold(); commits = fs.log_stats().commits; }
                let before = files.clone();
                let kind = if group > 0 { [21, r.below(19)][r.below(3).min(1) as usize] } else { r.below(24) };
                match kind {
                    0..=3 => if have.is_none() { if let Ok(i) = fs.create(d, &name, 0o644, 0, 0) {
                        t.dirs.get_mut(&d).unwrap().kids.insert(name, i); t.files.insert(i, 0o644);
                        files.insert(i, File { now: Content::default(), seen: vec![Content::default()], synced: false });
                    } },
                    4 => if have.is_none() && dirs.len() < 8 { if let Ok(i) = fs.mkdir(d, &name, 0o755, 0, 0) {
                        t.dirs.get_mut(&d).unwrap().kids.insert(name, i); t.dirs.insert(i, Dir { kids: BTreeMap::new(), mode: 0o755 });
                    } },
                    5 => if have.is_none() { let to = "x".repeat(1 + r.below(300) as usize); if let Ok(i) = fs.symlink(d, &name, &to, 0, 0) {
                        t.dirs.get_mut(&d).unwrap().kids.insert(name, i); t.links.insert(i, to);
                    } },
                    6 => { let f: Vec<u32> = t.files.keys().copied().collect(); if have.is_none() && !f.is_empty() { let i = *r.pick(&f); if fs.link(d, &name, i).is_ok() { t.dirs.get_mut(&d).unwrap().kids.insert(name, i); } } }
                    7 | 8 => if let Some(i) = have {
                        if t.dirs.contains_key(&i) {
                            let e = !t.dirs[&i].kids.is_empty();
                            let ok = fs.rmdir(d, &name).is_ok();
                            assert_eq!(ok, !e);
                            if ok { t.dirs.get_mut(&d).unwrap().kids.remove(&name); t.dirs.remove(&i); }
                        } else {
                            fs.unlink(d, &name).unwrap(); t.dirs.get_mut(&d).unwrap().kids.remove(&name);
                        }
                    },
                    9..=11 => {
                        let to = *r.pick(&dirs);
                        let n2 = format!("n{}", r.below(10));
                        if let Some(i) = have {
                            // 폴더를 자기 안으로 옮기지 않게 폴더는 같은 폴더 안에서만요.
                            let skip = t.dirs.contains_key(&i) && to != d;
                            let old = t.dirs[&to].kids.get(&n2).copied();
                            let swap = kind == 11 && old.is_some();
                            let skip = skip || swap && (t.dirs.contains_key(&old.unwrap()) || t.dirs.contains_key(&i));
                            let ok = if skip { false } else if swap { fs.exchange(d, &name, to, &n2).is_ok() } else { fs.rename(d, &name, to, &n2).is_ok() };
                            if ok && old != Some(i) && (d, &name) != (to, &n2) {
                                if swap { t.dirs.get_mut(&d).unwrap().kids.insert(name.clone(), old.unwrap()); } else {
                                    t.dirs.get_mut(&d).unwrap().kids.remove(&name);
                                    if let Some(o) = old { t.dirs.remove(&o); }
                                }
                                t.dirs.get_mut(&to).unwrap().kids.insert(n2, i);
                            }
                        }
                    }
                    12 => if let Some(i) = have { if t.files.contains_key(&i) { let m = r.below(0o1000) as u32; fs.setattr(i, &crate::vfs::SetAttr { mode: Some(m), ..Default::default() }).unwrap(); t.files.insert(i, m); } },
                    13..=17 => if let Some(i) = have.filter(|i| t.files.contains_key(i)) {
                        let f = files.get_mut(&i).unwrap();
                        let off = if r.chance(3) { r.below(60) * B + r.below(4) * 700 } else { f.now.size };
                        let len = if r.chance(2) { 1 + r.below(6000) } else { 1 + r.below(200_000) } as usize;
                        let k = r.next();
                        let b: Vec<u8> = (0..len as u64).map(|x| (x.wrapping_mul(k | 1) >> 7) as u8 | 1).collect();
                        if let Ok(n) = fs.write(i, off, &b) { f.now.write(off, &b[..n]); f.seen.push(f.now.clone()); f.synced = false; }
                        while fs.over_limit() { fs.flush_step(u64::MAX).unwrap(); }
                    },
                    18 => if let Some(i) = have.filter(|i| t.files.contains_key(i)) {
                        let f = files.get_mut(&i).unwrap();
                        let len = if r.chance(2) { 0 } else { r.below(f.now.size + 5000) };
                        fs.set_size(i, len).unwrap();
                        f.now.set_size(len); f.seen.push(f.now.clone()); f.synced = false;
                    },
                    19 | 20 => if let Some(i) = have.filter(|i| t.files.contains_key(i)) { fs.fsync(i).unwrap(); let f = files.get_mut(&i).unwrap(); f.seen = vec![f.now.clone()]; f.synced = true; },
                    21 => if let Some(i) = have { if t.files.contains_key(&i) { let len = if r.chance(3) { 4000 } else { 100 }; let x: Vec<u8> = (0..len).map(|_| r.next() as u8).collect(); let _ = fs.xattr_write(i, if r.chance(2) { Some(&x) } else { None }); } },
                    _ => { let c = fs.next_epoch(); for _ in 0..r.below(4) { fs.flush_step(c).unwrap(); } if r.chance(3) { fs.commit().unwrap(); fs.tidy().unwrap(); } }
                }
                let live: Vec<u32> = t.dirs.values().flat_map(|d| d.kids.values().copied()).collect();
                t.files.retain(|i, _| live.contains(i));
                t.links.retain(|i, _| live.contains(i));
                // 지운 파일의 내용도 기억해요: 지운 일이 없던 일이 되면, 지우기 전에 제자리에 덮은 내용이 보여도 돼요.
                for (i, f) in files.iter().filter(|(i, _)| !live.contains(i)) { grave.entry(*i).or_default().extend(f.seen.iter().cloned()); }
                files.retain(|i, _| live.contains(i));
                fs.audit();
                let cut_now = |d: &std::rc::Rc<std::cell::RefCell<crate::blockdev::Data>>| d.borrow().snap.is_some();
                if group > 0 && cut_now(&data) && fs.log_stats().commits == commits { midway += 1; break; } // 아직 안 적은 묶음
                if group > 0 {
                    group -= 1;
                    inside.push((t.clone(), files.clone()));
                    let last = group == 0 || k + 1 == stop;
                    if !last { continue; }
                    group = 0;
                    if fs.log_stats().commits != commits { groups_split += 1; states.append(&mut inside); flushes = u64::MAX; }
                    inside.clear();
                    fs.let_go().unwrap();
                }
                // flush가 있었으면 그 앞의 나무로는 못 돌아가요. (flush한 뒤 적은 기록은 아직 아니라서, 이번 일의 앞 상태는 남겨요.)
                let cut = cut_now(&data);
                let now = data.borrow().snap.as_ref().map_or(data.borrow().flushes, |s| s.1);
                if flushes == u64::MAX { flushes = now; } // 도중에 적은 묶음: 어디까지 갔는지 몰라서 모두 남겨요.
                if now != flushes { flushes = now; let keep = states.len() - 1; states.drain(..keep); }
                let durable = matches!(kind, 19 | 20) && have.is_some_and(|i| t.files.contains_key(&i));
                if durable && !cut { states.clear(); }
                states.push((t.clone(), files.clone()));
                if cut { if durable { files = before; } midway += 1; break; }
            }
            cuts += 1;
            split += groups_split;
            let st = fs.log_stats();
            stats.commits += st.commits; stats.commit_blocks += st.commit_blocks; stats.checkpoints += st.checkpoints; stats.flushes += st.flushes; stats.outside += st.outside;
            drop(fs);
            let snap = data.borrow_mut().snap.take();
            let quiet = snap.is_none();
            let cut = snap.map_or_else(|| data.borrow().power_cut(&mut r, odds), |s| s.0);
            let img = crate::image::check(&cut);
            assert!(img.double.is_empty() && img.freed.is_empty() && img.leaked == 0, "seed {s} life {life}: double {:?} freed {:?} leaked {}", img.double, img.freed, img.leaked);
            let d2 = crate::blockdev::Disk::from_bytes(cut);
            let after = d2.data.clone();
            let (mut fs2, info) = DiskFs::mount(d2, r.chance(4), false).unwrap_or_else(|e| panic!("seed {s} life {life}: mount after the cut {:?}", e.0));
            replays += info.replayed;
            let have = read_tree(&mut fs2);
            let at = states.iter().rposition(|x| x.0.text() == have).unwrap_or_else(|| panic!("seed {s} life {life}: a tree that never was (odds {odds}, {} candidates)\n{have}\n--- last\n{}", states.len(), t.text()));
            if odds == u64::MAX && quiet { assert_eq!(have, t.text(), "seed {s}: nothing was lost but the tree is older"); }
            if at + 1 == states.len() { whole += 1 } else { older += 1 }
            t = states[at].0.clone();
            for (&i, _) in &t.files.clone() {
                // 내용: 이 순간 뒤에 쓴 것이 보여도 돼요(제자리에 덮어쓰기는 저널을 안 거쳐요).
                let f = files.get(&i).cloned().or_else(|| states.iter().rev().find_map(|x| x.1.get(&i).cloned())).unwrap();
                let old = states[at].1[&i].clone();
                let size = fs2.meta(i).unwrap().size;
                let mut now = Content::default();
                let mut whole_file = vec![0u8; size as usize];
                fs2.read(i, 0, &mut whole_file).unwrap();
                for (n, sec) in whole_file.chunks(512).enumerate() {
                    let (b, w) = ((n / 8) as u32, n % 8 * 512);
                    let ok = f.seen.iter().chain(old.seen.iter()).chain(grave.get(&i).into_iter().flatten()).any(|c| c.block(b)[w..w + sec.len()] == *sec);
                    assert!(ok, "seed {s} life {life}: file {i} sector {n} of {size}: never written there (odds {odds})");
                }
                if f.synced && files.contains_key(&i) { assert!(size == f.now.size && (0..size.div_ceil(B) as u32).all(|b| { let c = f.now.block(b); let a = b as usize * 4096; let e = (a + 4096).min(whole_file.len()); whole_file[a..e] == c[..e - a] }), "seed {s} life {life}: file {i} was fsynced"); fsynced += 1; }
                now.write(0, &whole_file); now.set_size(size);
                files.insert(i, File { now: now.clone(), seen: vec![now], synced: false });
            }
            files.retain(|i, _| t.files.contains_key(i));
            made += t.files.len() as u64;
            if fs2.read_only() { fs2.remount(false).unwrap(); }
            if r.chance(2) { fs2.unmount().unwrap(); assert_eq!(u32::from_le_bytes(after.borrow().bytes[8..12].try_into().unwrap()), 2); }
            drop(fs2);
            bytes = after.borrow().bytes.clone();
        }
    }
    println!("jcrash: {cuts} power cuts ok ({midway} in the middle of something); tree newest {whole}, some earlier moment {older}; {made} files, {fsynced} fsynced and whole; {replays} records replayed; {split} groups split; {stats:?}");
}

fn noise(seed: u64, len: usize) -> Vec<u8> { let mut r = Rng(seed | 1); (0..len).map(|_| r.next() as u8).collect() }
fn open(bytes: Vec<u8>, ro: bool) -> (DiskFs, crate::diskfs::MountInfo, std::rc::Rc<std::cell::RefCell<crate::blockdev::Data>>) {
    let d = crate::blockdev::Disk::from_bytes(bytes);
    let data = d.data.clone();
    let (fs, info) = DiskFs::mount(d, ro, false).unwrap_or_else(|e| panic!("mount {:?}", e.0));
    (fs, info, data)
}
fn word(b: &[u8], at: usize) -> u32 { u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) }

/// 정해 둔 일들: 저널보다 큰 일, 저널의 못 쓰는 블록, 꽉 찬 디스크, 옛 디스크를 옮기기, 옛 커널이 다녀간 디스크
pub fn fixed() {
    crate::allocator::AVAIL.set(1 << 30);
    // 1. 저널보다 큰 일 하나: 요청 하나하나 사이에서 꺼져도 60개가 다 있거나 하나도 없어요.
    let (mut all, mut none) = (0, 0);
    for cut in 0..400u64 {
        let (mut fs, _, data) = open(vec![0; 2000 * 4096], false);
        let files: Vec<u32> = (0..60).map(|i| fs.create(1, &format!("f{i}"), 0o644, 0, 0).unwrap()).collect();
        fs.sync().unwrap();
        crate::blockdev::Disk { sectors: 0, data: data.clone() }.cache_on();
        data.borrow_mut().cut_in = Some((cut, Rng(cut * 7 + 1), [2, 4, 20][(cut % 3) as usize]));
        fs.hold();
        for (i, &f) in files.iter().enumerate() { fs.xattr_write(f, Some(&noise(i as u64 + 5, 4096))).unwrap(); }
        fs.let_go().unwrap();
        assert!(fs.log_stats().outside > 0 && fs.log_stats().blocks == 31, "{:?}", fs.log_stats());
        fs.sync().unwrap();
        for i in 0..30 { fs.unlink(1, &format!("f{i}")).unwrap(); }
        for i in 0..40 { let f = fs.create(1, &format!("g{i}"), 0o644, 0, 0).unwrap(); fs.write(f, 0, &noise(9, 30_000)).unwrap(); }
        fs.sync().unwrap();
        let Some((img, _)) = data.borrow_mut().snap.take() else { if cut < 20 { panic!("no cut") } else { continue } };
        let chk = crate::image::check(&img);
        assert!(chk.double.is_empty() && chk.freed.is_empty() && chk.leaked == 0);
        let (mut fs, _, _) = open(img, false);
        let have: Vec<bool> = files.iter().enumerate().skip(30).map(|(i, &f)| match fs.xattr_read(f).unwrap() { Some(x) => { assert!(x == noise(i as u64 + 5, 4096)); true } None => false }).collect();
        assert!(have.iter().all(|&h| h == have[0]), "half of a big change");
        if have[0] { all += 1 } else { none += 1 }
    }
    assert!(all > 0 && none > 0);
    println!("bigger than the journal: {all} all there, {none} not at all");
    // 2. 저널의 블록 몇 개를 못 써도 건너뛰어 써요. 되살리기도 돼요.
    for s in 0..30u64 {
        let (mut fs, _, data) = open(vec![0; 2000 * 4096], false);
        let b = data.borrow().bytes.clone();
        let (ino, istart) = (word(&b, 52), word(&b, 32));
        let node = istart as usize * 4096 + ino as usize * 128;
        let first = word(&b, node + 60);
        data.borrow_mut().bad = vec![first + 1 + s as u32 % 5, first + 9, first + 10];
        for i in 0..100 { fs.create(1, &format!("f{i}"), 0o644, 0, 0).unwrap(); }
        let img = data.borrow().bytes.clone();
        assert_eq!(crate::image::check(&img).inodes.values().filter(|n| n.mode == 0o100644).count(), 100);
        let (mut fs, info, _) = open(img, false);
        assert!(info.replayed > 0 && (0..100).all(|i| fs.lookup(1, &format!("f{i}")).is_ok()));
    }
    // 3. 자리가 하나도 없어도 이름 바꾸기, 지우기, 다시 쓰기가 돼요(돌려준 블록을 flush해서 풀어요).
    let (mut fs, _, data) = open(vec![0; 600 * 4096], false);
    let mut n = 0;
    while let Ok(f) = fs.create(1, &format!("f{n}"), 0o644, 0, 0) { n += 1; if fs.write(f, 0, &noise(n, 20_000)).unwrap_or(0) < 20_000 { break; } }
    for round in 0..50u64 {
        let i = round * 7 % (n - 1);
        fs.unlink(1, &format!("f{i}")).unwrap();
        let f = fs.create(1, &format!("f{i}"), 0o644, 0, 0).unwrap();
        assert_eq!(fs.write(f, 0, &noise(round, 20_000)).unwrap(), 20_000, "round {round}");
        fs.audit();
    }
    fs.unmount().unwrap();
    let c = crate::image::check(&data.borrow().bytes);
    assert!(c.leaked == 0 && c.double.is_empty() && c.freed.is_empty());
    // 4. 54단계까지의 디스크(저널 없음, 버전 2): 자료 그대로 저널만 생겨요. 깔끔히 내리면 버전 2라서 옛 커널도 읽어요.
    let d = crate::blockdev::Disk::ram(3000);
    let data = d.data.clone();
    let (mut fs, info) = DiskFs::mount_with(d, false, false, false).map_err(|e| e.0).unwrap();
    assert!(!info.journal);
    let sub = fs.mkdir(1, "sub", 0o755, 0, 0).unwrap();
    for i in 0..50u64 { let f = fs.create(sub, &format!("f{i}"), 0o600, 7, 7).unwrap(); fs.write(f, i * 5000, &noise(i, 40_000)).unwrap(); }
    let clean = data.borrow().bytes.clone(); // 안 내린 채로(전원이 나간 옛 디스크)
    fs.unmount().unwrap();
    let whole = |fs: &mut DiskFs, upto: u64| { let sub = fs.lookup(1, "sub").unwrap(); for i in 0..upto { let f = fs.lookup(sub, &format!("f{i}")).unwrap(); let mut b = vec![0; 40_000]; assert!(fs.read(f, i * 5000, &mut b).unwrap() == 40_000 && b == noise(i, 40_000)); assert_eq!((fs.meta(f).unwrap().uid, fs.meta(f).unwrap().mode), (7, 0o100600)); } };
    let old = data.borrow().bytes.clone();
    assert_eq!((word(&old, 8), word(&old, 52)), (2, 0));
    let (mut fs, info, data) = open(old, false);
    assert!(info.journal && info.journal_made && !info.formatted);
    whole(&mut fs, 50);
    assert_eq!(word(&data.borrow().bytes, 8), 3);
    fs.create(1, "new", 0o644, 0, 0).unwrap();
    fs.unmount().unwrap();
    let img = data.borrow().bytes.clone();
    assert_eq!((word(&img, 8), word(&img, 44)), (2, 1));
    // 옛 커널로 읽고 써도(저널을 모르고 그냥 v2로): 슈퍼블록의 저널 번호가 지워져요. 새 커널이 다시 찾아 써요.
    let mut by_old = img.clone();
    by_old[52..60].fill(0);
    let (mut fs, info, data) = open(by_old, false);
    assert!(info.journal && !info.journal_made && word(&data.borrow().bytes, 52) == word(&img, 52));
    whole(&mut fs, 50);
    fs.unlink(1, "new").unwrap();
    let (mut fs, info, _) = open(data.borrow().bytes.clone(), true); // 전원이 나간 뒤 읽기 전용으로
    assert!(info.replayed > 0 && fs.lookup(1, "new").is_err());
    whole(&mut fs, 50);
    fs.remount(false).unwrap();
    fs.mkdir(1, "more", 0o755, 0, 0).unwrap();
    fs.unmount().unwrap();
    // 저널을 만드는 도중에 꺼져도 다음에 다시 만들어요.
    for cut in 0..60 {
        for start in [&data.borrow().bytes.clone()[..0], &clean[..]] {
            if start.is_empty() { continue; }
            let d = crate::blockdev::Disk::from_bytes(start.to_vec());
            let data = d.data.clone();
            data.borrow_mut().left = Some(cut);
            let _ = DiskFs::mount(d, false, false);
            let (mut fs, info, data) = open(data.borrow().bytes.clone(), false);
            assert!(info.journal);
            let sub = fs.lookup(1, "sub").unwrap();
            assert_eq!(fs.readdir(sub).unwrap().len(), 50);
            fs.unmount().unwrap();
            let c = crate::image::check(&data.borrow().bytes);
            assert!(c.leaked == 0 && c.double.is_empty() && c.freed.is_empty() && c.inodes.values().filter(|n| crate::image::hidden(n.uid)).count() == 1, "cut {cut}: leaked {}", c.leaked);
        }
    }
    // 저널이 망가진 디스크: 쓰기로는 안 붙고, 읽기 전용으로는 붙어요.
    let (mut fs, _, data) = open(vec![0; 2000 * 4096], false);
    fs.create(1, "a", 0o644, 0, 0).unwrap();
    let mut img = data.borrow().bytes.clone();
    let node = word(&img, 32) as usize * 4096 + word(&img, 52) as usize * 128;
    let head = word(&img, node + 60) as usize * 4096;
    img[head..head + 8].fill(0xFF);
    assert_eq!(DiskFs::mount(crate::blockdev::Disk::from_bytes(img.clone()), false, false).err().map(|e| e.0), Some(crate::syscall::SysError::Io));
    assert!(DiskFs::mount(crate::blockdev::Disk::from_bytes(img), true, false).is_ok());
    // 아주 작은 디스크와 자리가 거의 없는 디스크는 저널 없이요.
    let (_, info, _) = open(vec![0; 100 * 4096], false);
    assert!(!info.journal);
    println!("journal: bad blocks, full disk, old disks, broken journal ok");
}
