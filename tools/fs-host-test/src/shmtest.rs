//! MAP_SHARED로 붙인 램디스크 파일을 고치고 되돌려요. 진짜 shm.rs를 써요.
use crate::fs::{FileSystem, SavedRam, FS};
use crate::model::{Content, Rng, B};
use crate::{memory, shm};

fn fs<R>(f: impl FnOnce(&mut FileSystem) -> R) -> R { f(FS.lock().as_mut().unwrap()) }
struct F { ino: usize, c: Content, hist: Vec<(SavedRam, Content)>, pos: usize, maps: Vec<(u64, u64, bool)>, cached: std::collections::BTreeSet<u64> }

fn verify(f: &F) {
    assert_eq!(fs(|x| x.size(f.ino)).unwrap() as u64, f.c.size);
    let mut buf = vec![0u8; f.c.size as usize];
    let n = fs(|x| x.read(f.ino, 0, &mut buf)).unwrap();
    shm::overlay_read(f.ino, 0, &mut buf[..n]);
    for (b, part) in buf.chunks(4096).enumerate() { assert!(part == &f.c.block(b as u32)[..part.len()], "read: ino {} block {b}", f.ino); }
    for &(page, frame, live) in &f.maps {
        if live { let mem = unsafe { &*(frame as *const [u8; 4096]) }; assert!(mem[..] == f.c.block(page as u32)[..], "mapped page {page} of {}", f.ino); }
    }
}
fn cut_maps(f: &mut F) { let end = f.c.size.div_ceil(B); for m in f.maps.iter_mut() { if m.0 >= end { m.2 = false; } } f.cached.retain(|&p| p < end); }

pub fn run(seed: u64, rounds: u64, ops: u64) {
    let mut done = 0;
    for s in seed..seed + rounds {
        let mut r = Rng(s.wrapping_mul(0x9E3779B97F4A7C15) | 1);
        crate::fs::init(crate::world::initrd()).unwrap();
        let bin = fs(|x| x.lookup(0, "bin")).unwrap();
        let mut files: Vec<F> = (0..12).map(|i| {
            let ino = fs(|x| x.lookup(bin, &format!("f{i}"))).unwrap();
            fs(|x| x.opened(ino));
            let mut c = Content::default();
            c.write(0, &fs(|x| x.data(ino).unwrap().to_vec()));
            F { ino, c, hist: vec![], pos: 0, maps: vec![], cached: Default::default() }
        }).collect();
        for _ in 0..ops {
            done += 1;
            let k = r.below(12) as usize;
            let f = &mut files[k];
            let ino = f.ino;
            if f.pos != f.hist.len() || f.hist.is_empty() || r.chance(8) {
                f.hist.truncate(f.pos);
                f.hist.push((fs(|x| { shm::sync_back_in(x, ino)?; x.undo_begin(ino) }).unwrap(), f.c.clone()));
                f.pos += 1;
            }
            let top = f.pos - 1;
            match r.below(10) {
                0 | 1 => if f.c.size > 0 { let p = r.below(f.c.size.div_ceil(B)); let mut got = vec![]; assert!(shm::file_pages(ino, p, 1, true, &mut got)); let fr = got[0]; f.maps.push((p, fr, true)); f.cached.insert(p); },
                2 | 3 => {
                    // 메모리로 쓰기: 기록하는 쪽이 미리 옮기고 남겨 둔 경우
                    let live: Vec<_> = f.maps.iter().filter(|m| m.2).copied().collect();
                    if live.is_empty() { continue; }
                    let (p, fr, _) = *r.pick(&live);
                    let room = (f.c.size - p * B).min(B);
                    let at = r.below(room); let n = 1 + r.below(room - at);
                    shm::sync_back(ino).unwrap();
                    fs(|x| x.undo_save(ino, &mut f.hist[top].0, p * B + at, n)).unwrap();
                    let v = vec![r.next() as u8 | 1; n as usize];
                    unsafe { std::ptr::copy_nonoverlapping(v.as_ptr(), (fr + at) as *mut u8, v.len()) };
                    f.c.write(p * B + at, &v);
                }
                4 | 5 => {
                    let off = r.below(f.c.size + 5000); let v = vec![r.next() as u8 | 1; 1 + r.below(9000) as usize];
                    fs(|x| { shm::sync_back_in(x, ino)?; x.undo_save(ino, &mut f.hist[top].0, off, v.len() as u64)?; x.write(ino, off as usize, &v) }).unwrap();
                    shm::write_through(ino, off as usize, &v);
                    f.c.write(off, &v);
                }
                6 => {
                    let len = if r.chance(2) { 0 } else { r.below(f.c.size + 3000) };
                    fs(|x| { shm::sync_back_in(x, ino)?; if len < f.c.size { x.undo_save_cut(ino, &mut f.hist[top].0, len)?; } x.set_size(ino, len as usize) }).unwrap();
                    shm::truncate(ino, len as usize);
                    f.c.set_size(len);
                    cut_maps(f);
                }
                7 | 8 => for _ in 0..1 + r.below(3) {
                    let redo = r.chance(2);
                    if if redo { f.pos == f.hist.len() } else { f.pos == 0 } { continue; }
                    let at = if redo { f.pos } else { f.pos - 1 };
                    let (sv, other) = &mut f.hist[at];
                    fs(|x| { shm::sync_back_in(x, ino)?; x.undo_swap(ino, sv)?; shm::refresh_in(x, ino); Ok::<(), crate::syscall::SysError>(()) }).unwrap();
                    std::mem::swap(other, &mut f.c);
                    f.pos = if redo { at + 1 } else { at };
                    cut_maps(f);
                    verify(f);
                },
                _ => if !f.maps.is_empty() { let i = r.below(f.maps.len() as u64) as usize; memory::release_frame(f.maps.swap_remove(i).1); },
            }
            if r.chance(3) { verify(&files[k]); }
            assert_eq!(shm::pages(), files.iter().map(|f| f.cached.len()).sum::<usize>(), "cached pages");
        }
        // 다 되돌리면 initrd를 다시 가리켜야 해요. 읽기만 하는 매핑은 sync_back이 힙으로 옮기지 않아야 하고요.
        for f in &mut files {
            while f.pos > 0 {
                f.pos -= 1;
                let (sv, other) = &mut f.hist[f.pos];
                shm::sync_back(f.ino).unwrap(); fs(|x| x.undo_swap(f.ino, sv)).unwrap(); shm::refresh(f.ino);
                std::mem::swap(other, &mut f.c); cut_maps(f); verify(f);
            }
            shm::sync_back(f.ino).unwrap();
        }
        assert_eq!(fs(|x| x.heap_bytes()), 0);
        for (i, f) in files.drain(..).enumerate() {
            for m in f.maps { memory::release_frame(m.1); }
            fs(|x| x.unlink(bin, &format!("f{i}"))).unwrap();
            fs(|x| x.closed(f.ino));
        }
        assert_eq!((memory::live_frames(), shm::pages()), (0, 0), "frames leaked");
    }
    println!("shm: {done} ops ok");
}
