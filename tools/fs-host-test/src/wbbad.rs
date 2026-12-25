//! (54단계) 모아 쓰기가 나쁜 일을 만났을 때: 못 쓰는 블록, 쉬지 않고 쓰는 파일, 쓰다가 꺼진 자리.
use crate::blockdev::{Data, Disk};
use crate::diskfs::{DiskFs, MountInfo, Tries};
use crate::image;
use std::cell::RefCell;
use std::rc::Rc;

thread_local! { static LOG: std::cell::Cell<bool> = const { std::cell::Cell::new(true) }; }

fn new(blocks: u32) -> (DiskFs, Rc<RefCell<Data>>) {
    let disk = Disk::ram(blocks);
    let data = disk.data.clone();
    (mount(disk, false).0, data)
}

fn mount(d: Disk, ro: bool) -> (DiskFs, MountInfo) {
    DiskFs::mount_with(d, ro, false, LOG.get()).map_err(|e| e.0).unwrap()
}

/// vfs.rs의 writeback 태스크가 1초마다 하는 일
fn tick(fs: &mut DiskFs, mut between: impl FnMut(&mut DiskFs)) {
    let cut = fs.next_epoch();
    let mut left = fs.dirty_bytes() as usize / 4096 * 2;
    let mut tries = Tries::default();
    while left > 0 {
        let r = fs.flush_step(cut);
        left = left.saturating_sub(r.unwrap_or(0));
        if !tries.go_on(r, fs.dirty_files()) { break }
        between(fs);
        fs.audit();
    }
    let _ = fs.commit();
}

fn on_disk(data: &Rc<RefCell<Data>>, ino: u32) -> u64 {
    image::check(&data.borrow().bytes).inodes[&ino].size
}

pub fn run() {
    crate::allocator::AVAIL.set(1 << 30);
    // 저널이 있는 디스크와, 자리가 없어서 저널 없이 쓰는 디스크 둘 다요.
    for log in [true, false] {
        LOG.set(log);
        bad_free_block();
        bad_own_block();
        bad_inode_block();
        busy_writer();
        allocate_cut();
        read_only_first();
        tail_cut();
    }
    println!("wbbad ok");
}

/// 빈 블록 하나를 못 쓰면 다른 자리에 써요.
fn bad_free_block() {
    let (mut fs, data) = new(3000);
    let p = fs.create(1, "probe", 0o644, 0, 0).unwrap();
    fs.write(p, 0, &[1; 4096]).unwrap();
    fs.settle_all().unwrap();
    let next = image::check(&data.borrow().bytes).inodes[&p].map[&0] + 1;
    data.borrow_mut().bad = vec![next];
    let (a, b) = (fs.create(1, "a", 0o644, 0, 0).unwrap(), fs.create(1, "b", 0o644, 0, 0).unwrap());
    fs.write(a, 0, &[2; 4096]).unwrap();
    fs.write(b, 0, &[3; 4096]).unwrap();
    for _ in 0..3 { tick(&mut fs, |_| ()); }
    assert_eq!((on_disk(&data, a), on_disk(&data, b), fs.dirty_bytes()), (4096, 4096, 0));
    fs.unmount().unwrap();
}

/// 한 파일의 블록이 망가져도 다른 파일은 나가고, 그 파일만 오류를 봐요.
fn bad_own_block() {
    let (mut fs, data) = new(3000);
    let (a, b) = (fs.create(1, "a", 0o644, 0, 0).unwrap(), fs.create(1, "b", 0o644, 0, 0).unwrap());
    fs.write(a, 0, &[2; 4096]).unwrap();
    fs.settle_all().unwrap();
    let own = image::check(&data.borrow().bytes).inodes[&a].map[&0];
    data.borrow_mut().bad = vec![own];
    fs.write(a, 0, &[4; 4096]).unwrap();
    fs.next_epoch();
    fs.write(b, 0, &vec![3; 900 * 4096]).unwrap();
    tick(&mut fs, |_| ());
    assert_eq!(on_disk(&data, b), 900 * 4096);
    fs.write(b, 0, &vec![5; 900 * 4096]).unwrap();
    assert!(fs.fsync(b).is_ok() && fs.fsync(a).is_err());
    fs.write(b, 0, &vec![6; 900 * 4096]).unwrap();
    assert!(fs.sync().is_err() && fs.dirty_of(b) == 0);
    assert!(fs.unmount().is_err());
    data.borrow_mut().bad.clear();
    fs.unmount().unwrap();
}

/// 아이노드를 못 적는 동안 다시 해 봐도 블록이 새지 않아요.
fn bad_inode_block() {
    let (mut fs, data) = new(3000);
    let a = fs.create(1, "a", 0o644, 0, 0).unwrap();
    let body: Vec<u8> = (0..60 * 4096).map(|i| (i / 4096) as u8 + 1).collect();
    fs.write(a, 0, &body).unwrap();
    let start = u32::from_le_bytes(data.borrow().bytes[32..36].try_into().unwrap());
    data.borrow_mut().bad = vec![start + a / 32];
    for _ in 0..60 { tick(&mut fs, |_| ()); }
    fs.audit();
    data.borrow_mut().bad.clear();
    fs.sync().unwrap();
    fs.audit();
    let mut back = vec![0; body.len()];
    assert!(fs.read(a, 0, &mut back).unwrap() == body.len() && back == body);
    fs.unmount().unwrap();
    assert_eq!(image::check(&data.borrow().bytes).leaked, 0);
    if LOG.get() { return; } // 저널이 있으면 새는 블록이 없어요.
    // 실패한 채로 지우면: 받아 둔 블록은 다음 마운트가 되찾아요.
    let (mut fs, data) = new(3000);
    let a = fs.create(1, "a", 0o644, 0, 0).unwrap();
    fs.write(a, 0, &body).unwrap();
    data.borrow_mut().bad = vec![start + a / 32];
    tick(&mut fs, |_| ());
    data.borrow_mut().bad.clear();
    fs.unlink(1, "a").unwrap();
    fs.audit();
    fs.unmount().unwrap();
    let bytes = data.borrow().bytes.clone();
    let leaked = image::check(&bytes).leaked;
    let (_, info) = mount(Disk::from_bytes(bytes), false);
    assert!(leaked > 0 && info.leaked == leaked as usize, "leaked {leaked}, found {}", info.leaked);
}

/// 한 파일에 쉬지 않고 써도 다른 파일이 1초 안에 나가요.
fn busy_writer() {
    let (mut fs, data) = new(8000);
    let (a, b) = (fs.create(1, "a", 0o644, 0, 0).unwrap(), fs.create(1, "b", 0o644, 0, 0).unwrap());
    let chunk = vec![7u8; 40 * 4096];
    fs.write(a, 0, &chunk).unwrap();
    fs.next_epoch();
    fs.write(b, 0, &[3; 100]).unwrap();
    tick(&mut fs, |fs| { fs.write(a, 0, &chunk).unwrap(); });
    assert_eq!(on_disk(&data, b), 100);
}

/// fallocate 도중에 꺼져도 지운 파일의 옛 내용이 보이지 않아요.
fn allocate_cut() {
    for cut in 0..120 {
        let (mut fs, data) = new(1000);
        let v = fs.create(1, "v", 0o644, 0, 0).unwrap();
        fs.write(v, 39 * 4096, &[1; 4096]).unwrap();
        fs.sync().unwrap();
        let s = fs.create(1, "secret", 0o600, 0, 0).unwrap();
        fs.write(s, 0, &vec![0xEE; 400 * 4096]).unwrap();
        fs.sync().unwrap();
        fs.unlink(1, "secret").unwrap();
        data.borrow_mut().left = Some(cut);
        let _ = fs.allocate(v, 0, 40 * 4096);
        let (mut fs, _) = mount(Disk::from_bytes(data.borrow().bytes.clone()), false);
        let v = fs.lookup(1, "v").unwrap();
        let mut buf = vec![0; 40 * 4096];
        let n = fs.read(v, 0, &mut buf).unwrap();
        assert!(!buf[..n].contains(&0xEE), "cut {cut}");
    }
}

/// 깔끔히 안 내린 디스크를 읽기 전용으로 먼저 붙였다가 rw로 바꿔 내려도, 다음 마운트가 정리해요.
fn read_only_first() {
    let (mut fs, data) = new(1000);
    let a = fs.create(1, "a", 0o644, 0, 0).unwrap();
    fs.write(a, 0, &vec![1; 20 * 4096]).unwrap();
    data.borrow_mut().left = Some(5);
    let _ = fs.settle_all();
    let d = Disk::from_bytes(data.borrow().bytes.clone());
    let data = d.data.clone();
    let (mut fs, _) = mount(d, true);
    fs.remount(false).unwrap();
    fs.unmount().unwrap();
    let bytes = data.borrow().bytes.clone();
    let leaked = image::check(&bytes).leaked as usize;
    let (mut fs, info) = mount(Disk::from_bytes(bytes), false);
    assert!((leaked > 0) != LOG.get() && info.leaked == leaked);
    fs.unmount().unwrap();
}

/// 이어 쓰다가 꺼진 파일을 나중에 늘리면 새 자리는 0이에요.
fn tail_cut() {
    let old = 13 * 4096 + 100;
    for cut in 0..60 {
        let (mut fs, data) = new(1000);
        let v = fs.create(1, "v", 0o644, 0, 0).unwrap();
        fs.write(v, 0, &vec![1; old]).unwrap();
        fs.sync().unwrap();
        data.borrow_mut().left = Some(cut);
        fs.write(v, old as u64, &vec![0xAB; 20 * 4096]).unwrap();
        let _ = fs.settle_all();
        let (mut fs, _) = mount(Disk::from_bytes(data.borrow().bytes.clone()), false);
        let size = fs.size(v).unwrap() as usize;
        fs.set_size(v, 40 * 4096).unwrap();
        let mut buf = vec![0; 40 * 4096];
        fs.read(v, 0, &mut buf).unwrap();
        assert!(size >= old && buf[size..].iter().all(|&x| x == 0), "cut {cut} size {size}");
        fs.audit();
    }
}
