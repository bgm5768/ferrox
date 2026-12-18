//! (32단계) 램디스크(initrd, "MYOSINI2") 안의 파일을 그대로 MyFS v2 디스크 이미지로 옮겨 적어요.
//! 커널이 `root=/dev/vda`로 이 이미지를 루트(/)로 붙여요(kernel/src/diskfs.rs와 같은 형식).
//!
//! 파일 내용은 디스크에 이어 붙여 적어요(간접 블록 표를 먼저 두고 데이터 블록은 한 줄로). 커널의 미리 읽기가
//! 이어진 블록을 한 요청으로 읽어요.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

const BLOCK: usize = 4096;
const INODE_SIZE: usize = 128;
const INODES_PER_BLOCK: u32 = (BLOCK / INODE_SIZE) as u32;
const DIRECT: usize = 12;
const PTRS: usize = BLOCK / 4;
const DIRENT: usize = 256;
const S_IFMT: u32 = 0o170000;
const S_IFDIR: u32 = 0o040000;
const S_IFREG: u32 = 0o100000;

struct Node {
    mode: u32,
    uid: u32,
    gid: u32,
    data: Vec<u8>,
    children: BTreeMap<String, String>,
}

fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

fn parent_of(path: &str) -> (&str, &str) {
    let i = path.rfind('/').unwrap();
    (if i == 0 { "/" } else { &path[..i] }, &path[i + 1..])
}

fn ensure_dir(tree: &mut BTreeMap<String, Node>, path: &str) {
    if tree.contains_key(path) {
        return;
    }
    let (p, name) = parent_of(path);
    ensure_dir(tree, p);
    tree.insert(path.to_string(), Node { mode: S_IFDIR | 0o755, uid: 0, gid: 0, data: Vec::new(), children: BTreeMap::new() });
    tree.get_mut(p).unwrap().children.insert(name.to_string(), path.to_string());
}

/// initrd를 읽어 size 바이트짜리 MyFS 이미지 out을 만들어요. (파일 수, 쓴 블록 수)를 돌려줘요.
pub fn build(initrd: &Path, out: &Path, size: u64) -> Result<(usize, u32), String> {
    let img = fs::read(initrd).map_err(|e| format!("{}: {}", initrd.display(), e))?;
    if img.len() < 12 || &img[..8] != b"MYOSINI2" {
        return Err("initrd: not MYOSINI2".into());
    }
    let mut tree: BTreeMap<String, Node> = BTreeMap::new();
    tree.insert("/".into(), Node { mode: S_IFDIR | 0o755, uid: 0, gid: 0, data: Vec::new(), children: BTreeMap::new() });
    let count = u32::from_le_bytes(img[8..12].try_into().unwrap()) as usize;
    let mut pos = 12;
    let take = |pos: &mut usize, n: usize| -> Result<&[u8], String> {
        let s = img.get(*pos..*pos + n).ok_or("initrd: truncated")?;
        *pos += n;
        Ok(s)
    };
    for _ in 0..count {
        let plen = u16::from_le_bytes(take(&mut pos, 2)?.try_into().unwrap()) as usize;
        let path = String::from_utf8(take(&mut pos, plen)?.to_vec()).map_err(|_| "initrd: bad path")?;
        let mode = u32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap());
        let uid = u32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap());
        let gid = u32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap());
        let dlen = u32::from_le_bytes(take(&mut pos, 4)?.try_into().unwrap()) as usize;
        let data = take(&mut pos, dlen)?.to_vec();
        let (p, name) = parent_of(&path);
        ensure_dir(&mut tree, p);
        if mode & S_IFMT == S_IFDIR {
            ensure_dir(&mut tree, &path);
            let n = tree.get_mut(&path).unwrap();
            n.mode = mode;
            n.uid = uid;
            n.gid = gid;
        } else {
            let mode = if mode & S_IFMT == 0 { S_IFREG | mode } else { mode };
            tree.insert(path.clone(), Node { mode, uid, gid, data, children: BTreeMap::new() });
            tree.get_mut(p).unwrap().children.insert(name.to_string(), path.clone());
        }
    }
    // 커널이 램디스크를 풀 때 만드는 폴더들(kernel/src/fs.rs init)과 마운트 자리
    for (dir, perm) in [("/tmp", 0o1777), ("/root", 0o700), ("/home", 0o755), ("/var", 0o755), ("/var/log", 0o755),
                        ("/var/tmp", 0o1777), ("/mnt", 0o755), ("/proc", 0o555), ("/dev", 0o755), ("/sys", 0o555),
                        ("/run", 0o755), ("/disk", 0o755)] {
        ensure_dir(&mut tree, dir);
        let n = tree.get_mut(dir).unwrap();
        n.mode = S_IFDIR | perm;
    }

    // 아이노드 번호: 루트 1, 나머지는 디렉터리를 먼저 훑는 순서(같은 폴더의 파일이 디스크에 이어져요)
    let mut order: Vec<String> = Vec::new();
    let mut stack = vec!["/".to_string()];
    while let Some(p) = stack.pop() {
        let kids: Vec<String> = tree[&p].children.values().cloned().collect();
        order.push(p);
        for k in kids.into_iter().rev() {
            stack.push(k);
        }
    }
    let ino_of: BTreeMap<String, u32> = order.iter().enumerate().map(|(i, p)| (p.clone(), i as u32 + 1)).collect();

    // 디렉터리 내용(256바이트 칸들)
    for p in &order {
        let n = &tree[p];
        if n.mode & S_IFMT != S_IFDIR {
            continue;
        }
        let mut d = vec![0u8; n.children.len() * DIRENT];
        for (i, (name, child)) in n.children.iter().enumerate() {
            if name.len() > DIRENT - 6 {
                return Err(format!("name too long: {}", child));
            }
            let e = &mut d[i * DIRENT..(i + 1) * DIRENT];
            put32(e, 0, ino_of[child]);
            e[4] = name.len() as u8;
            e[5] = (tree[child].mode >> 12) as u8;
            e[6..6 + name.len()].copy_from_slice(name.as_bytes());
        }
        tree.get_mut(p).unwrap().data = d;
    }

    // 모양 정하기: kernel/src/diskfs.rs의 format()과 같아요.
    let total_blocks = (size / BLOCK as u64) as u32;
    let bitmap_blocks = (total_blocks as usize).div_ceil(BLOCK * 8) as u32;
    let inode_count = ((total_blocks / 4).clamp(64, 65536) / INODES_PER_BLOCK) * INODES_PER_BLOCK;
    if order.len() as u32 + 2 > inode_count {
        return Err(format!("too many files ({}) for {} inodes", order.len(), inode_count));
    }
    let inode_blocks = inode_count / INODES_PER_BLOCK;
    let inode_start = 1 + bitmap_blocks;
    let data_start = inode_start + inode_blocks;

    let mut blocks: Vec<u8> = Vec::new(); // data_start부터의 블록들
    let mut next = data_start;
    let mut alloc = |blocks: &mut Vec<u8>, data: Option<&[u8]>| -> Result<u32, String> {
        if next >= total_blocks {
            return Err("rootfs image is full".into());
        }
        let b = next;
        next += 1;
        let at = blocks.len();
        blocks.resize(at + BLOCK, 0);
        if let Some(d) = data {
            blocks[at..at + d.len()].copy_from_slice(d);
        }
        Ok(b)
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let mut inodes = vec![0u8; inode_blocks as usize * BLOCK];
    for p in &order {
        let n = &tree[p];
        let ino = ino_of[p] as usize;
        let nblocks = n.data.len().div_ceil(BLOCK);
        let mut direct = [0u32; DIRECT];
        let (mut indirect, mut dindirect) = (0u32, 0u32);
        // 표 블록을 먼저 받아 두고(자리만), 데이터 블록은 한 줄로 이어 붙여요.
        let mut table_at: Vec<(u32, usize)> = Vec::new(); // (블록, blocks 안의 자리)
        if nblocks > DIRECT {
            indirect = alloc(&mut blocks, None)?;
            table_at.push((indirect, blocks.len() - BLOCK));
        }
        let mut mids: Vec<(u32, usize)> = Vec::new();
        if nblocks > DIRECT + PTRS {
            let need = (nblocks - DIRECT - PTRS).div_ceil(PTRS);
            dindirect = alloc(&mut blocks, None)?;
            let dat = blocks.len() - BLOCK;
            for i in 0..need {
                let m = alloc(&mut blocks, None)?;
                let mat = blocks.len() - BLOCK;
                put32(&mut blocks[dat..dat + BLOCK], i * 4, m);
                mids.push((m, mat));
            }
        }
        for i in 0..nblocks {
            let chunk = &n.data[i * BLOCK..((i + 1) * BLOCK).min(n.data.len())];
            let b = alloc(&mut blocks, Some(chunk))?;
            if i < DIRECT {
                direct[i] = b;
            } else if i < DIRECT + PTRS {
                let at = table_at[0].1;
                put32(&mut blocks[at..at + BLOCK], (i - DIRECT) * 4, b);
            } else {
                let j = i - DIRECT - PTRS;
                let at = mids[j / PTRS].1;
                put32(&mut blocks[at..at + BLOCK], (j % PTRS) * 4, b);
            }
        }
        let is_dir = n.mode & S_IFMT == S_IFDIR;
        let subdirs = n.children.values().filter(|c| tree[*c].mode & S_IFMT == S_IFDIR).count() as u32;
        let e = &mut inodes[ino * INODE_SIZE..(ino + 1) * INODE_SIZE];
        put32(e, 0, n.mode);
        put32(e, 4, n.uid);
        put32(e, 8, n.gid);
        put32(e, 12, if is_dir { 2 + subdirs } else { 1 });
        put64(e, 16, n.data.len() as u64);
        put64(e, 24, now);
        put64(e, 32, now);
        put64(e, 40, now);
        for (i, d) in direct.iter().enumerate() {
            put32(e, 60 + i * 4, *d);
        }
        put32(e, 108, indirect);
        put32(e, 112, dindirect);
    }
    let used_end = next;

    // 슈퍼블록
    let mut sb = vec![0u8; BLOCK];
    sb[..8].copy_from_slice(b"MYOSDISK");
    let fields = [2u32, BLOCK as u32, total_blocks, inode_count, 1, bitmap_blocks, inode_start, inode_blocks, data_start, 1, 0];
    for (i, v) in fields.iter().enumerate() {
        put32(&mut sb, 8 + i * 4, *v);
    }
    // 비트맵: 메타데이터, 쓴 데이터 블록, 디스크 끝 너머는 "쓰는 중"
    let mut bitmap = vec![0u8; bitmap_blocks as usize * BLOCK];
    for b in 0..(bitmap_blocks as usize * BLOCK * 8) as u32 {
        if b < used_end || b >= total_blocks {
            bitmap[b as usize / 8] |= 1 << (b % 8);
        }
    }

    let tmp = out.with_extension("tmp");
    let mut f = fs::File::create(&tmp).map_err(|e| format!("{}: {}", tmp.display(), e))?;
    let w = |f: &mut fs::File, block: u32, data: &[u8]| -> Result<(), String> {
        f.seek(SeekFrom::Start(block as u64 * BLOCK as u64)).map_err(|e| e.to_string())?;
        f.write_all(data).map_err(|e| e.to_string())
    };
    w(&mut f, 0, &sb)?;
    w(&mut f, 1, &bitmap)?;
    w(&mut f, inode_start, &inodes)?;
    w(&mut f, data_start, &blocks)?;
    f.set_len(total_blocks as u64 * BLOCK as u64).map_err(|e| e.to_string())?;
    drop(f);
    fs::rename(&tmp, out).map_err(|e| e.to_string())?;
    Ok((order.len(), used_end - data_start))
}
