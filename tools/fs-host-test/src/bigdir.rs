//! 이름이 아주 많은 디렉터리: 직접 블록, 간접 표, 이중 간접 표가 새로 필요한 순간에 자리가 0~3개만 남아 있을 때의 undo_attach
use crate::syscall::SysError as E;
use crate::world::{Disk, Fs};
pub fn run() {
    crate::allocator::AVAIL.set(0);
    for (slots, need) in [(16u32, 1u64), (12 * 16, 2), (13 * 16, 1), (1036 * 16, 3), (1037 * 16, 1)] {
        let mut w = Disk::new(5000);
        let (d, f, fill) = (w.mkdir(1, "d").unwrap(), w.create(1, "f").unwrap(), w.create(1, "fill").unwrap());
        for i in 0..slots { w.attach(d, &format!("e{i}"), f).unwrap(); }
        assert_eq!(w.meta(f).unwrap().nlink, slots + 1);
        // 자리를 거의 다 채워요.
        let mut at = 0;
        while w.counters().0 > 3 { w.write(fill, at, &[7; 4096]).unwrap(); at += 4096; }
        while w.counters().0 > 0 { w.write(fill, at, &[7; 4096]).unwrap(); at += 4096; }
        for free in 0..=3u64 {
            while w.counters().0 < free { at -= 4096; w.set_size(fill, at).unwrap(); }
            assert_eq!(w.counters().0, free, "slots {slots}");
            let before = (w.counters(), w.meta(d).unwrap().size, w.meta(f).unwrap().nlink);
            let r = w.attach(d, "last", f);
            let after = (w.counters(), w.meta(d).unwrap().size, w.meta(f).unwrap().nlink);
            if free < need { assert_eq!(r, Err(E::NoSpace)); assert_eq!(after, before); assert_eq!(w.lookup(d, "last"), Err(E::NotFound)); }
            else { assert_eq!(r, Ok(())); assert_eq!(after.0.0, free - need, "slots {slots} free {free}"); assert_eq!(w.lookup(d, "last"), Ok(f)); assert_eq!(w.detach(d, "last"), Ok(f)); break; }
        }
        // 가운데 이름을 떼었다 붙이면 빈칸을 다시 써요.
        let size = w.meta(d).unwrap().size;
        assert_eq!(w.detach(d, "e5"), Ok(f)); w.attach(d, "e5b", f).unwrap();
        assert_eq!(w.meta(d).unwrap().size, size);
        assert_eq!(w.readdir(d).len() as u32, slots);
        let r = crate::image::check(&w.data.borrow().bytes);
        assert!(r.double.is_empty() && r.freed.is_empty() && r.leaked == 0);
        println!("dir with {slots} names: ok");
    }
    // 잘못된 부탁
    let mut w = Disk::new(200);
    let d = w.mkdir(1, "d").unwrap();
    let f = w.create(d, "f").unwrap();
    let l = w.fs.symlink(1, "l", "d/f", 0, 0).unwrap() as u64;
    assert_eq!(w.begin(d).err(), Some(E::IsDir)); assert_eq!(w.begin(l).err(), Some(E::Invalid)); assert_eq!(w.begin(150).err(), Some(E::NotFound));
    assert_eq!(w.attach(d, "x", d), Err(E::Invalid)); assert_eq!(w.attach(f, "x", l), Err(E::NotDir)); assert_eq!(w.attach(d, "f", l), Err(E::Exists));
    assert_eq!(w.attach(d, "a/b", l), Err(E::Invalid)); assert_eq!(w.attach(d, &"x".repeat(251), l), Err(E::NameTooLong)); assert_eq!(w.detach(f, "x"), Err(E::NotDir));
    w.write(f, 0, &[1; 9000]).unwrap();
    let mut s = w.begin(f).unwrap();
    w.save(f, &mut s, 0, u64::MAX).unwrap();
    assert_eq!(w.save(f, &mut s, u64::MAX, u64::MAX), Ok(0));
    assert!(w.fs.has_open_files());
    w.fs.remount(true).unwrap();
    assert_eq!(w.swap(f, &mut s), Err(E::ReadOnly));
    let before = w.data.borrow().writes;
    w.release(s);
    assert_eq!(w.data.borrow().writes, before);
    assert!(!w.fs.has_open_files());
    // 다시 마운트한 뒤 옛 Saved를 버려도 같은 번호를 새로 쓰는 파일은 멀쩡해야 해요.
    let mut w = Disk::new(200);
    let f = w.create(1, "f").unwrap();
    w.write(f, 0, &[1; 9000]).unwrap();
    let mut s = w.begin(f).unwrap();
    w.save(f, &mut s, 0, 9000).unwrap();
    let bytes = w.data.borrow().bytes.clone();
    let mut w = Disk::mount(crate::blockdev::Disk::from_bytes(bytes));
    let g = w.create(1, "g").unwrap();
    w.write(g, 0, &[2; 9000]).unwrap();
    w.release(s);
    w.opened(g); w.closed(g);
    let mut b = [0; 9000];
    assert_eq!(w.read(g, 0, &mut b), Ok(9000)); assert!(b == [2; 9000]);
    let r = crate::image::check(&w.data.borrow().bytes);
    assert!(r.double.is_empty() && r.freed.is_empty() && r.leaked == 0);
    println!("bad requests: ok");
}
pub fn cost() {
    crate::allocator::AVAIL.set(1 << 30);
    let mut w = Disk::new(20000);
    let f = w.create(1, "f").unwrap();
    for i in 0..256u64 { w.write(f, i * 65536, &[3; 65536]).unwrap(); }
    let mut last = (0, std::time::Instant::now());
    let mut show = |w: &Disk, what: &str| { let n = w.data.borrow().requests; println!("{what:<44} {:>6} disk writes {:>8.1?}", n - last.0, last.1.elapsed()); last = (n, std::time::Instant::now()); };
    show(&w, "(setup: 16 MiB file)");
    let mut s = w.begin(f).unwrap(); show(&w, "begin");
    w.save(f, &mut s, 16 << 20, 65536).unwrap(); show(&w, "save, 64 KiB append");
    w.save(f, &mut s, 0, 65536).unwrap(); show(&w, "save, 64 KiB overwrite");
    w.save(f, &mut s, 0, 65536).unwrap(); show(&w, "save, same 64 KiB again");
    w.swap(f, &mut s).unwrap(); show(&w, "swap (16 blocks)");
    w.swap(f, &mut s).unwrap(); show(&w, "swap back");
    let mut t = w.begin(f).unwrap();
    w.cut(f, &mut t, 0).unwrap(); show(&w, "cut 16 MiB to 0");
    w.swap(f, &mut t).unwrap(); show(&w, "swap 16 MiB back");
    w.swap(f, &mut t).unwrap(); show(&w, "swap again");
    w.release(t); show(&w, "release 16 MiB");
    w.release(s); show(&w, "release 16 blocks");
}
/// 자리가 하나도 없는 디스크에서도 되는 일: 겹쳐 쓴 것 되돌리기, 0으로 자르기, 되돌리기, 떼기·붙이기
pub fn full() {
    crate::allocator::AVAIL.set(0);
    let mut w = Disk::new(3000);
    let (f, fill) = (w.create(1, "f").unwrap(), w.create(1, "fill").unwrap());
    for i in 0..100u64 { w.write(f, i * 65536, &[3; 65536]).unwrap(); } // 6.4 MiB: 이중 간접 표까지
    let mut s = w.begin(f).unwrap();
    for at in [0, 5 << 20] { w.save(f, &mut s, at, 9000).unwrap(); w.write(f, at, &[4; 9000]).unwrap(); }
    // 앞쪽만 고친 기록: 이중 간접 표가 있는 파일이어도 새 표가 필요 없어야 해요.
    let mut s0 = w.begin(f).unwrap();
    w.save(f, &mut s0, 0, 100).unwrap();
    let mut at = 0;
    while w.counters().0 > 0 { w.write(fill, at, &[7; 4096]).unwrap(); at += 4096; }
    w.swap(f, &mut s0).unwrap(); w.swap(f, &mut s0).unwrap(); w.release(s0);
    while w.counters().0 > 0 { w.write(fill, at, &[7; 4096]).unwrap(); at += 4096; }
    let same = |w: &mut Disk, v: u8| { let mut b = [0; 9000]; for at in [0u64, 5 << 20] { w.read(f, at, &mut b).unwrap(); assert!(b == [v; 9000]); } assert_eq!(w.meta(f).unwrap().size, 6553600); };
    for _ in 0..3 { w.swap(f, &mut s).unwrap(); same(&mut w, 3); w.swap(f, &mut s).unwrap(); same(&mut w, 4); }
    let mut t = w.begin(f).unwrap();
    assert_eq!(w.save(f, &mut t, 0, 10), Err(E::NoSpace));
    w.cut(f, &mut t, 0).unwrap(); assert_eq!(w.counters().0, 0);
    w.swap(f, &mut t).unwrap(); same(&mut w, 4);
    w.swap(f, &mut s).unwrap(); same(&mut w, 3);
    w.opened(f); assert_eq!(w.detach(1, "f"), Ok(f)); w.attach(1, "f2", f).unwrap(); w.closed(f);
    w.release(s); w.release(t); same(&mut w, 3);
    let r = crate::image::check(&w.data.borrow().bytes);
    assert!(r.double.is_empty() && r.freed.is_empty() && r.leaked == 0);
    println!("full disk: ok");
}
