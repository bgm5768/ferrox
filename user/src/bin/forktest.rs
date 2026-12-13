//! forktest: fork가 정말 프로세스를 "둘로" 만드는지, copy-on-write가 어떻게 도는지 보여 줘요.
//!
//! 1. 큰 배열(64 KiB = 16페이지)을 채워 둬요.
//! 2. fork해요. 이 순간에는 부모와 자식이 같은 물리 페이지를 나눠 써요(복사 0번).
//! 3. 자식이 배열 한 페이지와 변수 하나를 바꿔요. 그 페이지만 복사돼요.
//! 4. 부모는 자식을 기다린 뒤, 자기 배열과 변수가 그대로인지 확인해요.

#![no_std]
#![no_main]

use ulib::{color, println};

ulib::entry!(main);

const SIZE: usize = 64 * 1024;
static mut BIG: [u8; SIZE] = [0; SIZE];
static mut COUNTER: u64 = 100;

fn main(_args: &str) -> i64 {
    let big = unsafe { &mut *(&raw mut BIG) };
    big.fill(b'P'); // 부모의 표시. 이때 16페이지가 실제로 생겨요.

    let before = ulib::sysinfo();
    println!("{}forktest{}: parent pid {}, counter = {}", color::YELLOW, color::RESET, ulib::getpid(), unsafe { COUNTER });
    println!("before fork: shared frames {}, COW copies {}", before.shared_frames, before.cow_copies);

    let child = match ulib::fork() {
        Ok(pid) => pid,
        Err(e) => {
            println!("fork failed: {}", e);
            return 1;
        }
    };

    if child == 0 {
        // ---- 여기는 자식 ----
        let after_fork = ulib::sysinfo();
        println!(
            "  child : pid {} (my parent is {}), fork returned 0",
            ulib::getpid(),
            parent_of(ulib::getpid())
        );
        println!("  child : right after fork, shared frames {}", after_fork.shared_frames);
        // 한 페이지만 쓰고, 변수 하나를 바꿔요. 쓰는 순간 페이지 폴트 -> 그 페이지만 복사.
        big[0] = b'C';
        unsafe { COUNTER += 1 };
        let after_write = ulib::sysinfo();
        println!(
            "  child : wrote 1 byte + 1 variable -> COW copies +{}, counter = {}",
            after_write.cow_copies - after_fork.cow_copies,
            unsafe { COUNTER }
        );
        println!("  child : big[0] = '{}', exiting with code 7", big[0] as char);
        return 7;
    }

    // ---- 여기는 부모 ----
    println!("  parent: fork returned {} (the child's pid)", child);
    match ulib::waitpid(child as i64, false) {
        Ok(Some((pid, code))) => println!("  parent: waitpid -> child {} exited with code {}", pid, code),
        other => println!("  parent: waitpid: {:?}", other.map(|_| ())),
    }
    let ok = big[0] == b'P' && big[SIZE - 1] == b'P' && unsafe { COUNTER } == 100;
    println!(
        "  parent: big[0] = '{}', counter = {} -> {}",
        big[0] as char,
        unsafe { COUNTER },
        if ok { "my memory was not touched by the child" } else { "BUG: the child changed my memory!" }
    );
    // 끝난 자식의 페이지 표는 스케줄러가 다음 전환 때 거둬요. 잠깐 쉬어서 그 시간을 줘요.
    ulib::sleep_ms(50);
    let end = ulib::sysinfo();
    println!("after: shared frames {}, COW copies {}, reused without copy {}", end.shared_frames, end.cow_copies, end.cow_reuses);
    if ok { 0 } else { 1 }
}

/// ps 목록에서 부모 번호를 찾아요.
fn parent_of(pid: u64) -> u64 {
    let mut list = [ulib::ProcInfo::EMPTY; 32];
    let n = ulib::ps(&mut list).min(list.len());
    list[..n].iter().find(|p| p.pid == pid).map_or(0, |p| p.parent)
}
