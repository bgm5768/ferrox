//! 부품 하나를 하는 도중에 전원이 나간 것처럼 하고 다시 마운트해요.
use crate::model::B;
use crate::world::{Disk, Fs, World};
use std::collections::BTreeMap;

pub fn run(seed: u64, rounds: u64, _ops: u64) {
    crate::allocator::AVAIL.set(0);
    // 부품 -> (시험 수, 도중에 끊긴 수, 샌 블록, 이미 빈 블록을 가리킴, 마운트 실패)
    let mut table: BTreeMap<&str, [u64; 5]> = BTreeMap::new();
    for s in seed..seed + rounds {
        let mut w = World::new(Disk::new([400, 900][(s % 2) as usize]), s);
        for _ in 0..60 + s % 150 { w.step(); }
        w.verify_all();
        let all = w.files();
        let done: Vec<u64> = all.iter().copied().filter(|i| w.nodes[i].pos > 0).collect();
        if done.is_empty() { continue; }
        let i = *w.r.pick(&done);
        let undone = w.nodes[&i].pos != w.nodes[&i].hist.len();
        let old = w.nodes[&i].content.clone();
        let top = w.nodes[&i].pos - 1;
        let mut new = old.clone();
        let left = w.r.below(24);
        w.fs.data.borrow_mut().left = Some(left);
        let start = w.fs.data.borrow().writes;
        let mut names: Option<(u64, String, u64, bool)> = None;
        let op = match w.r.below(8) {
            0 | 1 => { new = w.nodes[&i].hist[top].1.clone(); let n = w.nodes.get_mut(&i).unwrap(); if w.fs.swap(i, &mut n.hist[top].0).is_err() { continue; } "swap" }
            2 => { if undone { continue; } let off = w.off(); let n = w.nodes.get_mut(&i).unwrap(); if w.fs.save(i, &mut n.hist[top].0, off, 40_000).is_err() { continue; } "save" }
            3 => {
                if undone || old.size == 0 { continue; }
                let len = if w.r.chance(2) { 0 } else { w.r.below(old.size) };
                new.set_size(len);
                let n = w.nodes.get_mut(&i).unwrap();
                if w.fs.cut(i, &mut n.hist[top].0, len).is_err() { continue; }
                if len == 0 { "cut to 0" } else { "cut" }
            }
            4 => { let n = w.nodes.get_mut(&i).unwrap(); let (s, _) = n.hist.remove(0); w.fs.release(s); "release" }
            // 견줘 보려고: 원래 있던 함수들
            6 => { if old.size == 0 { continue; } new.set_size(0); w.fs.set_size(i, 0).unwrap(); "(old) trunc" }
            7 => { if w.nodes[&i].names > 0 { continue; } w.fs.closed(i); "(old) closed" }
            _ => {
                let root = w.fs.root();
                let kids: Vec<_> = w.nodes[&root].kids.iter().filter(|(_, i)| !w.nodes[i].is_dir).map(|(n, i)| (n.clone(), *i)).collect();
                if kids.is_empty() { continue; }
                let (n, f) = w.r.pick(&kids).clone();
                if w.r.chance(2) { w.fs.opened(f); w.fs.detach(root, &n).unwrap(); names = Some((root, n, f, false)); "detach" }
                else { if w.fs.attach(root, "zz", f).is_err() { continue; } names = Some((root, "zz".into(), f, true)); "attach" }
            }
        };
        let wrote = w.fs.data.borrow().writes - start;
        let e = table.entry(op).or_default();
        e[0] += 1;
        if wrote > left { e[1] += 1; }
        let bytes = w.fs.data.borrow().bytes.clone();
        let r = crate::image::check(&bytes);
        assert!(r.double.is_empty(), "seed {s} {op}: block owned twice {:?}", r.double);
        if !r.freed.is_empty() { e[3] += 1; }
        let d = crate::blockdev::Disk::from_bytes(bytes);
        let data = d.data.clone();
        let (fs, _) = match crate::diskfs::DiskFs::mount(d, false, false) { Ok(x) => x, Err((err, _)) => { e[4] += 1; if !op.starts_with("cut") && !op.starts_with("(old)") { panic!("seed {s} {op}: mount {err:?}") } continue; } };
        let mut fs = Disk { fs, data };
        let r = crate::image::check(&fs.data.borrow().bytes);
        assert!(r.double.is_empty());
        e[2] += r.leaked as u64;
        // 다른 파일은 그대로, 이 파일은 블록마다 옛 내용이거나 새 내용
        let mut named: Vec<u64> = w.nodes.values().filter(|n| n.names > 0).flat_map(|n| n.kids.values().copied()).collect();
        named.sort(); named.dedup();
        for f in named {
            let n = &w.nodes[&f];
            if n.is_dir || !w.nodes.contains_key(&f) { continue; }
            if let Some((_, _, x, false)) = names { if x == f { continue; } }
            let size = fs.meta(f).unwrap().size;
            if f != i { assert_eq!(size, n.content.size); } else { assert!(size == old.size || size == new.size, "seed {s} {op} size {size}"); }
            for b in 0..size.div_ceil(B) as u32 {
                if b > 80 && b % 97 != 0 && !n.content.blocks.contains_key(&b) { continue; }
                let mut buf = [0u8; 4096];
                fs.read(f, b as u64 * B, &mut buf).unwrap();
                let ok = if f != i { buf == n.content.block(b) } else { buf == old.block(b) || buf == new.block(b) || (op.starts_with("cut") || op == "(old) trunc") && buf == [0; 4096]
                    || op == "swap" && size.min(old.size.min(new.size)).div_ceil(B) == b as u64 + 1 };
                assert!(ok, "seed {s} {op}: content of {f} (target {i}) block {b}");
            }
        }
        if let Some((d, n, f, attach)) = names {
            // 이름이 있으면 가리키는 아이노드가 살아 있고 링크 수가 1 이상이어야 해요.
            if let Ok(x) = fs.lookup(d, &n) { assert_eq!(x, f); assert!(fs.meta(f).unwrap().nlink > 0, "{op}: name without link"); } else { assert!(wrote > left || !attach); }
        }
    }
    println!("{:<13} {:>8} {:>8} {:>8} {:>10} {:>12}", "op", "runs", "cut off", "leaked", "stale ptr", "mount fails");
    for (k, v) in table { println!("{k:<13} {:>8} {:>8} {:>8} {:>10} {:>12}", v[0], v[1], v[2], v[3], v[4]); }
}
