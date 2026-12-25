//! 디스크 그림을 diskfs.rs와 따로 읽어서 검사해요: 쓰는 비트 하나하나를 꼭 한 아이노드가 가리키나.
use std::collections::BTreeMap;
fn u32_at(b: &[u8], at: usize) -> u32 { u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) }
pub struct Ino { pub mode: u32, pub uid: u32, pub nlink: u32, pub size: u64, pub map: BTreeMap<u32, u32>, pub blocks: u64 }
pub struct Report { pub inodes: BTreeMap<u32, Ino>, pub leaked: usize, pub double: Vec<u32>, pub freed: Vec<(u32, u32)>, pub free: u32, pub free_inodes: u32 }
fn u64_at(b: &[u8], at: usize) -> u64 { u64::from_le_bytes(b[at..at + 8].try_into().unwrap()) }
fn mix(mut h: u64, b: &[u8]) -> u64 { for w in b.chunks_exact(8) { h = (h ^ u64_at(w, 0)).wrapping_mul(0x9E3779B97F4A7C15); h ^= h >> 32; } h }
/// (55단계) 저널에 남은 일을 다시 한 그림. journal.rs를 안 쓰고 적힌 모양만 보고 따로 해요. 저널이 꺼져 있으면 그대로예요.
pub fn replay(img: &[u8]) -> Vec<u8> {
    let mut out = img.to_vec();
    if &img[..8] != b"MYOSDISK" || u32_at(img, 8) != 3 { return out; }
    let blk = |b: u32| &img[b as usize * 4096..(b as usize + 1) * 4096];
    let (ino, istart) = (u32_at(img, 52), u32_at(img, 32));
    let n = &blk(istart + ino / 32)[(ino % 32) as usize * 128..][..128];
    let count = (u64_at(n, 16) / 4096) as u32;
    let ptr = |i: u32| if i < 12 { u32_at(n, 60 + i as usize * 4) } else if i < 1036 { u32_at(blk(u32_at(n, 108)), (i - 12) as usize * 4) } else { let j = i - 1036; u32_at(blk(u32_at(blk(u32_at(n, 112)), (j / 1024) as usize * 4)), (j % 1024) as usize * 4) };
    let map: Vec<u32> = (0..count).map(ptr).collect();
    let head = blk(map[0]);
    assert!(&head[..8] == b"MyFSlogH" && mix(2, &head[..24]) == u64_at(head, 24), "journal head");
    // (번호, 앞 검사값, 검사값, 자리, 내용)
    let mut all: Vec<(u64, u64, u64, usize, Vec<u8>)> = vec![];
    let mut at = 1;
    while at < map.len() {
        let b = blk(map[at]);
        let k = u32_at(b, 36) as usize;
        at += 1;
        if &b[..8] != b"MyFSlogR" || k == 0 || at - 1 + k > map.len() { continue; }
        let mut body: Vec<u8> = map[at - 1..at - 1 + k].iter().flat_map(|&m| blk(m).to_vec()).collect();
        body[24..32].fill(0);
        if mix(1, &body) != u64_at(b, 24) || u64_at(b, 8) < u64_at(head, 8) { continue; }
        body.truncate(u32_at(b, 32) as usize);
        if u32_at(b, 44) & 1 != 0 {
            let far: Vec<u8> = body[76..].chunks_exact(4).flat_map(|c| blk(u32_at(c, 0)).to_vec()).collect();
            if mix(1, &far) != u64_at(&body, 64) { continue; }
            let total = u32_at(&body, 72) as usize;
            body = [&body[..64], &far[64..total]].concat();
        }
        all.push((u64_at(b, 8), u64_at(b, 16), u64_at(b, 24), at - 1, body));
        at += k - 1;
    }
    let (mut seq, mut prev, mut chain) = (u64_at(head, 8), u64_at(head, 16), vec![]);
    while let Some(r) = all.iter().filter(|r| r.0 == seq && r.1 == prev).max_by_key(|r| (all.iter().any(|x| x.0 == seq + 1 && x.1 == r.2), r.3)) { seq += 1; prev = r.2; chain.push(r); }
    let mut dead: BTreeMap<u32, u64> = BTreeMap::new();
    for r in &chain { for c in r.4[64..64 + u32_at(&r.4, 40) as usize * 4].chunks_exact(4) { dead.insert(u32_at(c, 0), r.0); } }
    for r in &chain {
        let b = &r.4;
        let mut at = 64 + u32_at(b, 40) as usize * 4;
        let half = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as usize;
        while at < b.len() {
            let (block, k, zero) = (u32_at(b, at), half(at + 4), half(at + 6) != 0);
            let live = dead.get(&block).is_none_or(|&d| r.0 >= d);
            let page = &mut out[block as usize * 4096..(block as usize + 1) * 4096];
            if live && zero { page.fill(0); }
            at += 8;
            for _ in 0..k { let (from, len) = (half(at), half(at + 2)); if live { page[from..from + len].copy_from_slice(&b[at + 4..at + 4 + len]); } at += 4 + len; }
        }
    }
    out
}
/// 저널과 되돌리기 기록을 담은 숨은 아이노드
pub fn hidden(uid: u32) -> bool { uid == 0x4A4F5552 || uid == 0x4E4F5445 }
pub fn check(img: &[u8]) -> Report {
    let img = &replay(img)[..];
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
        let mut e = Ino { mode, uid: u32_at(n, 4), nlink: u32_at(n, 12), size: u64::from_le_bytes(n[16..24].try_into().unwrap()), map: BTreeMap::new(), blocks: 0 };
        let mut own = |b: u32, r: &mut Report| {
            assert!(b >= data && b < total, "wild pointer {b} in inode {ino}");
            if owner.insert(b, ino).is_some() { r.double.push(b); }
            if !bit(b) { r.freed.push((ino, b)); }
        };
        if u32_at(n, 116) != 0 { own(u32_at(n, 116), &mut r); } // 확장 속성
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
