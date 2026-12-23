//! 디스크 그림을 diskfs.rs와 따로 읽어서 검사해요: 쓰는 비트 하나하나를 꼭 한 아이노드가 가리키나.
use std::collections::BTreeMap;
fn u32_at(b: &[u8], at: usize) -> u32 { u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) }
pub struct Ino { pub mode: u32, pub nlink: u32, pub size: u64, pub map: BTreeMap<u32, u32>, pub blocks: u64 }
pub struct Report { pub inodes: BTreeMap<u32, Ino>, pub leaked: usize, pub double: Vec<u32>, pub freed: Vec<(u32, u32)>, pub free: u32, pub free_inodes: u32 }
pub fn check(img: &[u8]) -> Report {
    let blk = |b: u32| &img[b as usize * 4096..(b as usize + 1) * 4096];
    let sb = blk(0);
    let (total, icount, bm, istart, data) = (u32_at(sb, 16), u32_at(sb, 20), u32_at(sb, 24), u32_at(sb, 32), u32_at(sb, 40));
    let bit = |b: u32| blk(bm + b / 32768)[(b % 32768) as usize / 8] & (1 << (b % 8)) != 0;
    let mut owner: BTreeMap<u32, u32> = BTreeMap::new();
    let mut r = Report { inodes: BTreeMap::new(), leaked: 0, double: vec![], freed: vec![], free: 0, free_inodes: 0 };
    for ino in 1..icount {
        let at = (ino % 32) as usize * 128;
        let n = &blk(istart + ino / 32)[at..at + 128];
        let mode = u32_at(n, 0);
        if mode == 0 { if ino >= 2 { r.free_inodes += 1; } continue; }
        let mut e = Ino { mode, nlink: u32_at(n, 12), size: u64::from_le_bytes(n[16..24].try_into().unwrap()), map: BTreeMap::new(), blocks: 0 };
        let mut own = |b: u32, r: &mut Report| {
            assert!(b >= data && b < total, "wild pointer {b} in inode {ino}");
            if owner.insert(b, ino).is_some() { r.double.push(b); }
            if !bit(b) { r.freed.push((ino, b)); }
        };
        for i in 0..12 { let b = u32_at(n, 60 + i * 4); if b != 0 { own(b, &mut r); e.map.insert(i as u32, b); e.blocks += 1; } }
        let mut leaf = |t: u32, base: u32, e: &mut Ino, r: &mut Report| {
            own(t, r); e.blocks += 1;
            for i in 0..1024 { let b = u32_at(blk(t), i as usize * 4); if b != 0 { own(b, r); e.map.insert(base + i, b); e.blocks += 1; } }
        };
        let (ind, dind) = (u32_at(n, 108), u32_at(n, 112));
        if ind != 0 { leaf(ind, 12, &mut e, &mut r); }
        if dind != 0 {
            for j in 0..1024 { let t = u32_at(blk(dind), j as usize * 4); if t != 0 { leaf(t, 1036 + j * 1024, &mut e, &mut r); } }
            let mut own2 = |b: u32, r: &mut Report| { if owner.insert(b, ino).is_some() { r.double.push(b); } if !bit(b) { r.freed.push((ino, b)); } };
            own2(dind, &mut r); e.blocks += 1;
        }
        r.inodes.insert(ino, e);
    }
    for b in data..total { if bit(b) { if !owner.contains_key(&b) { r.leaked += 1; } } else { r.free += 1; } }
    r
}
