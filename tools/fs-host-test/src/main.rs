#![allow(dead_code)]
extern crate alloc;
#[macro_export]
macro_rules! serial_println { ($($t:tt)*) => { if std::env::var("VERBOSE").is_ok() { println!($($t)*) } }; }
mod allocator; mod ata; mod blockdev; mod diskfs; mod diskfs1; mod fs; mod image; mod lock; mod memory; mod model; mod shm; mod syscall; mod vfs; mod xattr;
mod world; mod crash; mod wbcrash; mod jcrash; mod jnotes; mod wbbad; mod shmtest; mod bigdir;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let num = |i: usize, d: u64| a.get(i).map_or(d, |s| s.parse().unwrap());
    let (seed, rounds, ops) = (num(2, 1), num(3, 10), num(4, 5000));
    let t = std::time::Instant::now();
    match a.get(1).map(|s| s.as_str()) {
        Some("ram") => world::run_ram(seed, rounds, ops),
        Some("disk") => world::run_disk(seed, rounds, ops),
        Some("crash") => crash::run(seed, rounds, ops),
        Some("wbcrash") => wbcrash::run(seed, rounds, ops),
        Some("journal") => jcrash::fixed(),
        Some("jcrash") => jcrash::run(seed, rounds, ops),
        Some("jnotes") => jnotes::run(seed, rounds, ops),
        Some("wberror") => wbcrash::errors(seed, rounds),
        Some("wbbad") => wbbad::run(),
        Some("cost") => bigdir::cost(),
        Some("bigdir") => { bigdir::full(); bigdir::run() }
        Some("shm") => shmtest::run(seed, rounds, ops),
        _ => { eprintln!("ram|disk|crash|wbcrash|jcrash|jnotes|journal|wberror|wbbad|shm SEED ROUNDS OPS"); std::process::exit(2) }
    }
    println!("{:?}", t.elapsed());
}
