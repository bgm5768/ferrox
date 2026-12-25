//! (54단계) 쓰기를 모으는 동안 전원이 나가면: 다시 마운트해서 약속을 지켰는지 봐요.
//!   - 마운트가 되고, 두 파일이 나눠 가진 블록도, 비트맵에 없는 블록을 가리키는 파일도 없어요.
//!   - 파일의 블록마다 그 파일에 언젠가(마지막 fsync 뒤로) 있던 내용이에요. 남의 내용이나 쓰레기가 보이면 안 돼요.
//!   - fsync한 뒤 안 바꾼 파일은 그대로예요. 장치의 쓰기 캐시까지 잃어도요(마지막 flush 때의 그림).
//!   - 다른 파일에 쓰고 이름을 바꿔 덮은 파일은 옛 내용이거나 새 내용이에요. 빈 파일이 아니에요.
use crate::diskfs::DiskFs;
use crate::model::{Content, Rng, B};
use std::collections::BTreeMap;

struct File { now: Content, seen: Vec<Content>, synced: bool, full: bool }

fn mount(bytes: Vec<u8>, s: u64) -> DiskFs {
    let d = crate::blockdev::Disk::from_bytes(bytes);
    DiskFs::mount(d, false, false).unwrap_or_else(|e| panic!("seed {s}: mount {:?}", e.0)).0
}

fn matches(fs: &mut DiskFs, i: u32, c: &Content) -> bool {
    fs.meta(i).unwrap().size == c.size && (0..c.size.div_ceil(B) as u32).all(|b| {
        let mut buf = [0u8; 4096];
        fs.read(i, b as u64 * B, &mut buf).unwrap();
        buf == c.block(b)
    })
}

pub fn run(seed: u64, rounds: u64, ops: u64) {
    let (mut cut, mut kept, mut lost, mut stable_ok, mut leaked) = (0, 0, 0, 0, 0u64);
    for s in seed..seed + rounds {
        let mut r = Rng(s.wrapping_mul(0x9E3779B97F4A7C15) | 1);
        crate::allocator::AVAIL.set(if s % 5 == 0 { 0 } else { 1 << 30 });
        let disk = crate::blockdev::Disk::ram([300, 1500, 4000][(s % 3) as usize]);
        let data = disk.data.clone();
        let mut fs = DiskFs::mount(disk, false, false).map_err(|e| e.0).unwrap().0;
        data.borrow_mut().keep_stable = s % 2 == 0;
        let left = r.below(600);
        data.borrow_mut().left = Some(left);
        let start = data.borrow().writes;
        let gone = |d: &std::rc::Rc<std::cell::RefCell<crate::blockdev::Data>>| d.borrow().writes - start > left;
        let mut names: BTreeMap<String, u32> = BTreeMap::new();
        let mut files: BTreeMap<u32, File> = BTreeMap::new();
        let mut before = names.clone();
        let mut dead: Vec<u32> = vec![];
        let mut stable: BTreeMap<u32, (String, Content)> = BTreeMap::new();
        for _ in 0..ops {
            before = names.clone();
            let name = format!("n{}", r.below(8));
            let have = names.get(&name).copied();
            match r.below(16) {
                0..=2 => if have.is_none() {
                    if let Ok(i) = fs.create(1, &name, 0o644, 0, 0) {
                        dead.retain(|&d| d != i);
                        files.insert(i, File { now: Content::default(), seen: vec![Content::default()], synced: false, full: false });
                        names.insert(name, i);
                    }
                },
                3..=8 => if let Some(i) = have {
                    let f = files.get_mut(&i).unwrap();
                    let off = if r.chance(3) { r.below(60) * B + r.below(4) * 700 } else { f.now.size };
                    let len = if r.chance(2) { 1 + r.below(6000) } else { 1 + r.below(200_000) } as usize;
                    let k = r.next();
                    let bytes: Vec<u8> = (0..len as u64).map(|x| (x.wrapping_mul(k | 1) >> 7) as u8 | 1).collect();
                    stable.remove(&i);
                    if let Ok(n) = fs.write(i, off, &bytes) { f.now.write(off, &bytes[..n]); f.seen.push(f.now.clone()); f.synced = false; f.full = false; }
                    while fs.over_limit() { fs.flush_step(u64::MAX).unwrap(); }
                },
                9 => if let Some(i) = have {
                    let f = files.get_mut(&i).unwrap();
                    let len = if r.chance(2) { 0 } else { r.below(f.now.size + 5000) };
                    stable.remove(&i);
                    fs.set_size(i, len).unwrap();
                    f.now.set_size(len); f.seen.push(f.now.clone()); f.synced = false; f.full = false;
                },
                10 | 11 => if let Some(i) = have {
                    fs.fsync(i).unwrap();
                    if !gone(&data) { let f = files.get_mut(&i).unwrap(); f.seen = vec![f.now.clone()]; f.synced = true; stable.insert(i, (name, f.now.clone())); }
                },
                12 => if let Some(i) = have {
                    let to = format!("n{}", r.below(8));
                    if to == name { continue; }
                    stable.remove(&i);
                    if let Some(o) = names.get(&to) { stable.remove(o); }
                    fs.rename(1, &name, 1, &to).unwrap();
                    if let Some(o) = names.insert(to, i) { dead.push(o); }
                    names.remove(&name);
                    files.get_mut(&i).unwrap().full = true; // 이름보다 내용이 먼저 나갔어요.
                },
                13 => if let Some(i) = have { stable.remove(&i); fs.unlink(1, &name).unwrap(); names.remove(&name); dead.push(i); },
                _ => { let c = fs.next_epoch(); for _ in 0..r.below(4) { fs.flush_step(c).unwrap(); } }
            }
            fs.audit();
            if gone(&data) { break; }
        }
        cut += gone(&data) as u32;
        let (bytes, st) = { let d = data.borrow(); (d.bytes.clone(), d.stable.clone()) };
        let img = crate::image::check(&bytes);
        assert!(img.double.is_empty(), "seed {s}: block owned twice {:?}", img.double);
        assert!(img.freed.is_empty(), "seed {s}: pointer to a free block {:?}", img.freed);
        leaked += img.leaked as u64;
        let mut fs2 = mount(bytes, s);
        for name in (0..8).map(|i| format!("n{i}")) {
            let i = fs2.lookup(1, &name).ok();
            // 이름을 덮는 rename은 옛 이름을 먼저 떼요(5단계부터 그래요, 저널이 고칠 일). 그 사이에 꺼지면 그 이름이 없어요.
            if i.is_none() && before.get(&name).is_some() && names.get(&name) != before.get(&name) { continue; }
            assert!(i == before.get(&name).copied() || i == names.get(&name).copied(), "seed {s}: {name} is {i:?}, was {:?} -> {:?}", before.get(&name), names.get(&name));
            let Some(i) = i else { continue };
            if dead.contains(&i) && names.get(&name) != Some(&i) && files[&i].seen.is_empty() { continue; }
            let f = &files[&i];
            let size = fs2.meta(i).unwrap().size;
            assert!(f.seen.iter().any(|c| c.size >= size), "seed {s}: {name} is too long ({size})");
            for b in 0..size.div_ceil(B) as u32 {
                let mut buf = [0u8; 4096];
                let n = fs2.read(i, b as u64 * B, &mut buf).unwrap();
                // 끝이 걸친 블록은 크기까지만 견줘요.
                assert!(f.seen.iter().any(|c| buf[..n] == c.block(b)[..n]), "seed {s}: {name} (inode {i}) block {b} of {size}: never written there");
            }
            if (f.synced || f.full) && names.get(&name) == Some(&i) || f.full && before.get(&name) != Some(&i) {
                if !gone(&data) || f.synced { assert!(matches(&mut fs2, i, &f.now), "seed {s}: {name} was fsynced or renamed and is not whole"); }
            }
            if matches(&mut fs2, i, &f.now) { kept += 1 } else { lost += 1 }
        }
        // 이름을 바꿔 덮는 도중에 꺼졌어요: 새 파일이 보이면 온전해야 해요.
        for (name, i) in &names {
            if before.get(name) != Some(i) && files[i].full && fs2.lookup(1, name) == Ok(*i) {
                assert!(matches(&mut fs2, *i, &files[i].now), "seed {s}: {name} renamed before its content");
            }
        }
        if !st.is_empty() {
            let mut fs3 = mount(st, s);
            for (i, (name, c)) in &stable {
                assert_eq!(fs3.lookup(1, name), Ok(*i), "seed {s}: {name} fsynced, name gone from the device");
                assert!(matches(&mut fs3, *i, c), "seed {s}: {name} fsynced, content gone from the device");
                stable_ok += 1;
            }
        }
    }
    println!("wbcrash: {rounds} runs ok, {cut} cut off; files whole {kept}, older or shorter {lost}, fsynced files checked on the flushed image {stable_ok}, leaked blocks {leaked}");
}

/// 디스크가 쓰기 오류를 내기 시작하면: 쓴 내용은 메모리에 남아 읽히고, fsync가 오류를 알리고, 디스크가 돌아오면 다 나가요.
pub fn errors(seed: u64, rounds: u64) {
    crate::allocator::AVAIL.set(1 << 30);
    let mut failed = 0;
    for s in seed..seed + rounds {
        let mut r = Rng(s.wrapping_mul(0x9E3779B97F4A7C15) | 1);
        let disk = crate::blockdev::Disk::ram(3000);
        let data = disk.data.clone();
        let mut fs = DiskFs::mount(disk, false, false).map_err(|e| e.0).unwrap().0;
        let f: Vec<u32> = (0..3).map(|k| fs.create(1, &format!("f{k}"), 0o644, 0, 0).unwrap()).collect();
        let mut c = vec![Content::default(); 3];
        for round in 0..2 {
            for k in 0..3 {
                let (off, len) = (r.below(1200) * B, 1 + r.below(500_000) as usize);
                let bytes = vec![(1 + r.below(255)) as u8; len];
                if let Ok(n) = fs.write(f[k], off, &bytes) { c[k].write(off, &bytes[..n]); }
            }
            if round == 0 { let at = data.borrow().writes + r.below(80); data.borrow_mut().fail_after = Some(at); }
            for k in 0..3 { if fs.fsync(f[k]).is_err() { failed += 1; } assert!(matches(&mut fs, f[k], &c[k]), "seed {s}: lost after an error"); }
            data.borrow_mut().fail_after = None;
        }
        fs.sync().unwrap();
        fs.audit();
        let img = crate::image::check(&data.borrow().bytes);
        assert!(img.double.is_empty() && img.freed.is_empty(), "seed {s}");
        let mut fs2 = mount(data.borrow().bytes.clone(), s);
        for k in 0..3 { assert!(matches(&mut fs2, f[k], &c[k]), "seed {s}: not on disk"); }
    }
    println!("wberror: {rounds} runs ok, {failed} fsyncs reported the error");
}
