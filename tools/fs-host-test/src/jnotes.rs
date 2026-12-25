//! (55단계) 디스크에 남긴 되돌리기 쪽지: 옛 내용을 남기고, 맞바꾸고, 지우고, 버리는 일을 하다가 아무 데서나 꺼져요. 다시 켜면
//!   - 쪽지는 묶음(hold ~ let_go) 사이의 어느 한 순간과 똑같아요.
//!   - 쪽지에서 되살린 옛 내용은 남길 때의 내용 그대로예요. 맞바꾸면 파일이 그 내용이 돼요.
//!   - 쪽지가 붙잡은 파일(이름이 없어도)은 그대로 있고, 아무도 안 붙잡은 이름 없는 아이노드는 하나도 안 남아요.
use crate::diskfs::{DiskFs, SavedDisk};
use crate::model::{Content, Rng};
use std::collections::BTreeMap;

#[derive(Clone, Default)]
struct Slot {
    /// 지금 내용(sync가 끝났으면 whole)
    now: Content, whole: bool,
    old: Option<Content>,
    /// 이름을 지웠나요(쪽지가 붙잡고 있어요)
    gone: bool, ino: u32,
    /// 쪽지가 있나요
    noted: bool,
}
type Slots = BTreeMap<u32, Slot>;

fn check(fs: &mut DiskFs, i: u32, c: &Content, what: &str) {
    let m = fs.meta(i).unwrap();
    assert_eq!(m.size, c.size, "{what}: size");
    let mut b = vec![0; m.size as usize];
    assert_eq!(fs.read(i, 0, &mut b).unwrap(), b.len());
    for (n, p) in b.chunks(4096).enumerate() { assert!(*p == c.block(n as u32)[..p.len()], "{what}: block {n} of {}", m.size.div_ceil(4096)); }
}

fn text(ver: u64, k: u32, s: &Slot, data: Option<Vec<u8>>, pad: usize) -> Vec<u8> {
    let mut b = vec![7, k as u8, s.gone as u8, data.is_some() as u8];
    b.extend(ver.to_le_bytes());
    b.extend((pad as u32).to_le_bytes());
    b.extend((0..pad).map(|i| (i * 7 + pad) as u8));
    b.extend(data.unwrap_or_default());
    b
}

pub fn run(seed: u64, rounds: u64, ops: u64) {
    let (mut cuts, mut revived, mut newest, mut swapped, mut kept, mut full) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    for s in seed..seed + rounds {
        let mut r = Rng(s.wrapping_mul(0x9E3779B97F4A7C15) | 1);
        crate::allocator::AVAIL.set(if s % 4 == 0 { 0 } else { 1 << 30 });
        let blocks = [600u32, 1500, 4000][(s % 3) as usize];
        let mut bytes = vec![0u8; blocks as usize * 4096];
        let mut slots: Slots = Slots::new();
        let mut ver = 0u64;
        for life in 0..5 {
            let disk = crate::blockdev::Disk::from_bytes(bytes);
            let data = disk.data.clone();
            let (mut fs, info) = DiskFs::mount(disk, false, false).unwrap_or_else(|e| panic!("mount {:?}", e.0));
            assert!(info.journal);
            // 되살리기
            let mut notes: BTreeMap<u32, (u32, Option<SavedDisk>)> = BTreeMap::new();
            for n in fs.take_notes(false) {
                assert!(n.ok, "seed {s} life {life}: a note that lost its file");
                let k = n.body[1] as u32;
                let pad = u32::from_le_bytes(n.body[12..16].try_into().unwrap()) as usize;
                fs.opened(n.ino);
                let saved = if n.body[3] != 0 { Some(fs.undo_revive(n.shadow, &n.body[16 + pad..]).unwrap()) } else { None };
                assert!(notes.insert(k, (n.at, saved)).is_none(), "two notes for {k}");
                revived += 1;
            }
            fs.sweep().unwrap();
            let mut pinned: BTreeMap<u32, u32> = slots.iter().filter(|(k, _)| notes.contains_key(k)).map(|(k, x)| (*k, x.ino)).collect();
            for (k, x) in &slots { if x.whole { check(&mut fs, x.ino, &x.now, &format!("seed {s} life {life} file {k}")); } }
            // 옛 내용이 맞는지: 가끔 맞바꿔 봐요(두 번이면 제자리).
            for (k, (_, saved)) in notes.iter_mut() {
                let x = &slots[k];
                if let Some(sv) = saved {
                    if r.chance(2) {
                        if fs.undo_swap(x.ino, sv).is_ok() {
                            check(&mut fs, x.ino, x.old.as_ref().unwrap(), &format!("seed {s} life {life} old content of {k}"));
                            fs.undo_swap(x.ino, sv).unwrap();
                            if x.whole { check(&mut fs, x.ino, &x.now, "back again"); }
                            swapped += 1;
                        } else { full += 1; }
                    }
                }
            }
            fs.commit().unwrap();
            fs.sync().unwrap();
            for (k, x) in slots.iter_mut() { if !x.whole { x.now = Content::default(); let m = fs.meta(x.ino).unwrap().size; let mut b = vec![0; m as usize]; fs.read(x.ino, 0, &mut b).unwrap(); x.now.write(0, &b); x.now.set_size(m); x.whole = true; let _ = k; } }
            // 쪽지에 적힌 판 번호를 다시 맞춰요(맞바꾸고 돌아온 그림자의 모양이 달라졌을 수 있어요).
            fs.hold();
            ver += 1;
            for (k, (at, saved)) in notes.iter_mut() {
                let body = match saved { Some(sv) => Some(fs.undo_note(sv).unwrap().unwrap()), None => None };
                *at = fs.note_set(*at, (slots[k].ino, saved.as_ref().map_or(0, |s| s.shadow())), &text(ver, *k, &slots[k], body, 0)).unwrap();
            }
            fs.let_go().unwrap();
            fs.sync().unwrap();
            crate::blockdev::Disk { sectors: 0, data: data.clone() }.cache_on();
            let odds = [2, 4, 20, u64::MAX][r.below(4) as usize];
            if !r.chance(5) { let most = [10, 60, 400][r.below(3) as usize]; let n = r.below(most); data.borrow_mut().cut_in = Some((n, Rng(r.next() | 1), odds)); }
            let mut states: Vec<Slots> = vec![slots.clone()];
            let mut flushes = data.borrow().flushes;
            for _ in 0..r.below(ops) + 1 {
                let k = r.below(6) as u32;
                let kind = r.below(12);
                let mut x = slots.get(&k).cloned();
                if let Some(x) = x.as_mut().filter(|x| !x.whole && kind <= 6) {
                    // 옛 내용이 될 것부터 디스크에 보내요. 안 그러면 되살린 옛 내용도 덜 간 쓰기예요.
                    fs.sync().unwrap();
                    if data.borrow().snap.is_some() { break; }
                    x.whole = true; slots.insert(k, x.clone()); *states.last_mut().unwrap() = slots.clone();
                }
                if std::env::var("TRACE").is_ok() { println!("s{s} l{life} state {} k{k} kind {kind} {:?} flushes {} commits {}", states.len(), x.as_ref().map(|x| (x.now.size, x.old.as_ref().map(|o| o.size), x.gone, x.noted)), data.borrow().flushes, fs.log_stats().commits); }
                fs.hold();
                let commits = fs.log_stats().commits;
                let mut after: Option<(u32, Content, u64, Vec<u8>)> = None;
                let mut dead = false;
                match (kind, &mut x) {
                    (_, None) => {
                        let Ok(i) = fs.create(1, &format!("f{k}"), 0o644, 0, 0) else { fs.let_go().unwrap(); continue };
                        let len = r.below(60_000) as usize; let q = r.next();
                        let b: Vec<u8> = (0..len as u64).map(|x| (x.wrapping_mul(q | 1) >> 9) as u8 | 1).collect();
                        let n = fs.write(i, 0, &b).unwrap_or(0);
                        let mut c = Content::default(); if n > 0 { c.write(0, &b[..n]); }
                        x = Some(Slot { now: c, whole: false, old: None, gone: false, ino: i, noted: false });
                    }
                    (0..=4, Some(x)) => {
                        // 쓰기 앞에 옛 내용을 남기고 쪽지를 적어요. 쓰기는 묶음 밖이에요.
                        let mut e = notes.remove(&k).unwrap_or((0, None));
                        if e.0 == 0 { fs.opened(x.ino); pinned.insert(k, x.ino); }
                        let fresh = e.1.is_none();
                        let mut sv = match e.1.take() { Some(s) => s, None => fs.undo_begin(x.ino).unwrap() };
                        let cut = kind == 4;
                        let (off, len) = (r.below(x.now.size + 3000), 1 + r.below(30_000));
                        let to = if r.chance(2) { 0 } else { off };
                        let ok = if cut { fs.undo_save_cut(x.ino, &mut sv, to).is_ok() } else { fs.undo_save(x.ino, &mut sv, off, len).is_ok() };
                        if fresh { x.old = Some(x.now.clone()); }
                        if cut && ok && to < x.now.size { fs.set_size(x.ino, to).unwrap(); x.now.set_size(to); x.whole = false; }
                        let body = fs.undo_note(&sv).unwrap().unwrap();
                        ver += 1;
                        let pad = if r.chance(6) { r.below(5000) as usize } else { r.below(60) as usize };
                        match fs.note_set(e.0, (x.ino, sv.shadow()), &text(ver, k, x, Some(body), pad)) {
                            Ok(at) => { notes.insert(k, (at, Some(sv))); }
                            Err(_) => { full += 1; if e.0 != 0 { fs.note_del(e.0).unwrap(); } fs.undo_release(sv); x.old = None; fs.closed(x.ino); pinned.remove(&k); if x.gone { dead = true; } }
                        }
                        if ok && !cut && !dead {
                            let q = r.next(); let i = x.ino;
                            let b: Vec<u8> = (0..len).map(|x| (x.wrapping_mul(q | 1) >> 9) as u8 | 1).collect();
                            x.whole = false;
                            let was = x.now.clone(); x.now.write(off, &b);
                            after = Some((i, was, off, b));
                        }
                    }
                    (5 | 6, Some(x)) => if let Some((at, Some(sv))) = notes.get_mut(&k).map(|n| (n.0, n.1.as_mut())) {
                        if fs.undo_swap(x.ino, sv).is_ok() {
                            let old = x.old.replace(x.now.clone()).unwrap(); x.now = old;
                            let body = fs.undo_note(sv).unwrap().unwrap(); ver += 1;
                            let at2 = fs.note_set(at, (x.ino, sv.shadow()), &text(ver, k, x, Some(body), 0));
                            match at2 { Ok(a) => notes.get_mut(&k).unwrap().0 = a, Err(_) => panic!("seed {s}: a note could not be rewritten") }
                            swapped += 1;
                        }
                    },
                    (7 | 8, Some(x)) => if let Some((at, sv)) = notes.remove(&k) {
                        fs.note_del(at).unwrap();
                        if let Some(sv) = sv { fs.undo_release(sv); }
                        fs.closed(x.ino); pinned.remove(&k); x.old = None;
                        dead = x.gone;
                    },
                    (9 | 10, Some(x)) if !x.gone => {
                        let e = notes.remove(&k).unwrap_or((0, None));
                        if e.0 == 0 { fs.opened(x.ino); pinned.insert(k, x.ino); }
                        fs.undo_detach(1, &format!("f{k}")).unwrap(); x.gone = true;
                        let body = e.1.as_ref().map(|sv| fs.undo_note(sv).unwrap().unwrap()); ver += 1;
                        match fs.note_set(e.0, (x.ino, e.1.as_ref().map_or(0, |s| s.shadow())), &text(ver, k, x, body, 0)) {
                            Ok(at) => { notes.insert(k, (at, e.1)); kept += 1; }
                            Err(_) => { full += 1; fs.undo_attach(1, &format!("f{k}"), x.ino).unwrap(); x.gone = false; if e.0 != 0 { notes.insert(k, e); } else { fs.closed(x.ino); pinned.remove(&k); } }
                        }
                    }
                    (_, Some(x)) if x.gone => if fs.undo_attach(1, &format!("f{k}"), x.ino).is_ok() {
                        x.gone = false; let (at, sv) = notes.remove(&k).unwrap();
                        let body = sv.as_ref().map(|sv| fs.undo_note(sv).unwrap().unwrap()); ver += 1;
                        let at = fs.note_set(at, (x.ino, sv.as_ref().map_or(0, |s| s.shadow())), &text(ver, k, x, body, 0)).unwrap();
                        notes.insert(k, (at, sv));
                    },
                    _ => {}
                }
                match x { Some(mut x) if !dead => { x.noted = notes.contains_key(&k); slots.insert(k, x); } _ => { slots.remove(&k); } }
                let early = fs.log_stats().commits != commits;
                fs.let_go().unwrap();
                fs.audit();
                let cut = data.borrow().snap.is_some();
                let now = data.borrow().snap.as_ref().map_or(data.borrow().flushes, |s| s.1);
                if now != flushes { flushes = now; let keep = states.len() - 1; if !early { states.drain(..keep); } }
                states.push(slots.clone());
                if let Some((i, mut was, off, b)) = after {
                    let n = fs.write(i, off, &b).unwrap_or(0); // 꽉 찬 디스크면 덜 써져요.
                    if n < b.len() { if n > 0 { was.write(off, &b[..n]); } slots.get_mut(&k).unwrap().now = was; *states.last_mut().unwrap() = slots.clone(); }
                }
                if cut || data.borrow().snap.is_some() { break; }
                if r.chance(3) { fs.sync().unwrap(); for x in slots.values_mut() { x.whole = true; } if data.borrow().snap.is_none() { states = vec![slots.clone()]; } flushes = data.borrow().flushes; }
                while fs.over_limit() { fs.flush_step(u64::MAX).unwrap(); }
                if data.borrow().snap.is_some() { break; }
            }
            cuts += 1;
            let clean = data.borrow().snap.is_none() && r.chance(3);
            if clean {
                fs.sync().unwrap();
                for x in slots.values_mut() { x.whole = true; }
                states = vec![slots.clone()];
                for (_, (_, sv)) in std::mem::take(&mut notes) { if let Some(sv) = sv { fs.undo_leave(sv); } }
                for (_, i) in std::mem::take(&mut pinned) { fs.leave(i); }
                assert!(!fs.has_open_files());
                fs.unmount().unwrap();
            }
            drop(fs);
            let snap = data.borrow_mut().snap.take();
            let img = if clean { data.borrow().bytes.clone() } else { snap.map_or_else(|| data.borrow().power_cut(&mut r, odds), |s| s.0) };
            let c = crate::image::check(&img);
            assert!(c.double.is_empty() && c.freed.is_empty() && c.leaked == 0, "seed {s} life {life}: double {:?} freed {:?} leaked {}", c.double, c.freed, c.leaked);
            // 어느 순간으로 돌아갔나요? 쪽지의 판 번호와 이름으로 찾아요.
            let d2 = crate::blockdev::Disk::from_bytes(img.clone());
            let after = d2.data.clone();
            let (mut fs2, _) = DiskFs::mount(d2, false, false).unwrap_or_else(|e| panic!("seed {s} life {life}: mount after the cut {:?}", e.0));
            let found: BTreeMap<u32, (u32, bool, bool)> = fs2.take_notes(false).iter().map(|n| { assert!(n.ok, "seed {s} life {life}: a note without its file"); (n.body[1] as u32, (n.ino, n.body[2] != 0, n.body[3] != 0)) }).collect();
            let names: BTreeMap<String, u32> = fs2.readdir(1).unwrap().into_iter().map(|e| (e.name, e.ino as u32)).collect();
            let fits = |x: &Slots| {
                x.iter().filter(|(_, s)| s.noted).map(|(k, s)| (*k, (s.ino, s.gone, s.old.is_some()))).collect::<BTreeMap<_, _>>() == found
                    && x.iter().filter(|(_, s)| !s.gone).map(|(k, s)| (format!("f{k}"), s.ino)).collect::<BTreeMap<_, _>>() == names
            };
            let i = states.iter().rposition(fits).unwrap_or_else(|| panic!("seed {s} life {life}: names and notes that never were together: {found:?} {names:?}"));
            if i + 1 == states.len() { newest += 1; }
            // 옛 내용은 나중 순간의 swap이 이미 바꿨을 수도 있어요: 같은 순간이 여럿이면 내용까지 맞는 것을 골라요.
            let same: Vec<(usize, &Slots)> = states.iter().enumerate().filter(|x| fits(x.1)).collect();
            let (mut chosen, mut why) = (None, String::new());
            'pick: for (at, cand) in same.iter().rev() {
                let d3 = crate::blockdev::Disk::from_bytes(img.clone());
                let (mut f3, _) = DiskFs::mount(d3, false, false).unwrap_or_else(|e| panic!("{:?}", e.0));
                for n in f3.take_notes(false) {
                    let k = n.body[1] as u32;
                    if n.body[3] == 0 { continue; }
                    let pad = u32::from_le_bytes(n.body[12..16].try_into().unwrap()) as usize;
                    f3.opened(n.ino);
                    let mut sv = f3.undo_revive(n.shadow, &n.body[16 + pad..]).unwrap();
                    if f3.undo_swap(n.ino, &mut sv).is_err() { continue; }
                    let c = cand[&k].old.as_ref().unwrap();
                    let size = f3.meta(n.ino).unwrap().size;
                    let mut b = vec![0; size as usize]; f3.read(n.ino, 0, &mut b).unwrap();
                    if size != c.size || b.chunks(4096).enumerate().any(|(i, p)| *p != c.block(i as u32)[..p.len()]) {
                        let bad: Vec<usize> = b.chunks(4096).enumerate().filter(|(i, p)| **p != c.block(*i as u32)[..p.len()]).map(|x| x.0).collect();
                        why += &format!("\nmoment {at} of {}: slot {k} {} bytes, want {}, wrong blocks {bad:?} (zero: {:?}), gone {}", states.len(), size, c.size, bad.iter().map(|&i| b[i * 4096..].iter().take(4096).all(|&x| x == 0)).collect::<Vec<_>>(), cand[&k].gone);
                        continue 'pick;
                    }
                }
                chosen = Some((*at, (*cand).clone())); break;
            }
            let (i, c) = chosen.unwrap_or_else(|| panic!("seed {s} life {life}: an old content that never was ({} candidates, odds {odds}){why}", same.len()));
            slots = c;
            // 이 순간 뒤에 쓴 내용은 섞여 있을 수 있어요.
            for (k, x) in slots.iter_mut() { if states[i..].iter().any(|n| n.get(k).is_none_or(|n| !n.whole)) { x.whole = false; } }
            fs2.sweep().unwrap();
            drop(fs2);
            let _ = after;
            bytes = img;
        }
    }
    println!("jnotes: {cuts} power cuts or clean shutdowns ok; {revived} notes revived, {newest} times the newest state, {swapped} swaps, {kept} deleted files kept, {full} times no room");
}
