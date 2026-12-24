//! (33단계) 메모리가 모자랄 때(OOM, out of memory): 프로세스 하나를 골라 끝내고 그 메모리로 계속해요.
//!
//! 32단계까지는 사용자 페이지를 붙일 프레임이 없으면 그 자리에서 폴트를 낸 프로세스를 "잘못된 메모리 접근"으로
//! 끝냈어요. 셸에는 `Segmentation fault`(139)로 보였고, 진짜 이유는 시리얼 로그에만 남았어요.
//! 이제 리눅스의 OOM killer처럼 해요.
//!   1. 프레임을 못 받은 곳(vm::fault_in, vm::break_cow)이 `out_of_memory`를 불러요.
//!   2. 사용자 프로세스 중 점수가 가장 높은 것을 골라요. 점수 = 붙어 있는 페이지 수
//!      + oom_score_adj × 전체 페이지 / 1000. oom_score_adj가 -1000이면 고르지 않아요.
//!   3. 그 프로세스에 SIGKILL을 보내고, 커널 메시지(dmesg)와 감사 기록(/proc/audit, "oom")에 남겨요.
//!   4. 프레임을 기다리던 쪽은 잠깐 자고 다시 해 봐요. 끝낸 프로세스의 메모리는 스케줄러가 치울 때 돌아와요.
//! 고른 게 자기 자신이면 그 자리에서 SIGKILL로 끝나요(셸에는 `Killed`, 137).
//! 끝내는 중인 프로세스가 있으면 새로 고르지 않고 끝나기를 기다려요(한꺼번에 여럿을 끝내지 않게요).
//! 새 프로그램을 켜거나 파일을 mmap할 때도 같아요(Room). 전에는 바로 ENOMEM이라, 큰 프로그램 옆의 `ls`가 "Out of memory"로 안 켜졌어요.

use crate::scheduler;
use alloc::string::String;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// 끝내라고 한 프로세스(0이면 없음)와 그때의 틱
static VICTIM: AtomicU64 = AtomicU64::new(0);
static VICTIM_AT: AtomicU64 = AtomicU64::new(0);
/// 지금까지 끝낸 수(/proc/vmstat의 oom_kill)
pub static KILLS: AtomicU64 = AtomicU64::new(0);

/// 누군가 끝낼 프로세스를 고르는 중
static PICKING: AtomicBool = AtomicBool::new(false);

/// 끝내라고 한 프로세스가 이만큼(틱) 지나도 안 끝나면 다른 것을 골라요.
const WAIT_TICKS: u64 = 300;
/// 이만큼 다시 해 봐도 프레임이 안 나오면 포기하고 지금 프로세스를 끝내요(10 ms × 1000 = 10초).
const GIVE_UP: u32 = 1000;
/// 페이지 하나를 붙이는 데 드는 프레임 수(페이지와 페이지 테이블 셋). 이만큼도 안 남았으면 모자란 거예요.
/// 0개일 때만 모자란다고 보면, 한두 개 남은 채로 붙이기에 자꾸 실패하는 쪽이 쉬지도 않고 1000번을 다 써 버려서 애먼 프로세스가 끝나요.
const NEED: usize = 4;

struct Candidate {
    tgid: u64,
    name: String,
    uid: u32,
    adj: i32,
    pages: usize,
    vsize: u64,
    dying: bool,
}

fn candidates() -> alloc::vec::Vec<Candidate> {
    let mut v: alloc::vec::Vec<Candidate> = alloc::vec::Vec::new();
    scheduler::with_each(|t| {
        let Some(u) = t.user.as_ref() else { return };
        if let Some(c) = v.iter_mut().find(|c| c.tgid == t.tgid) {
            c.dying |= t.exiting.is_some();
            if t.id == t.tgid {
                c.name = t.name.clone();
            }
            return;
        }
        let mm = u.mm();
        let vsize: u64 = mm.regions.iter().map(|r| r.end - r.start).sum::<u64>() + mm.pages as u64 * 4096;
        v.push(Candidate {
            tgid: t.tgid,
            name: t.name.clone(),
            uid: t.cred.uid,
            adj: t.oom_score_adj,
            pages: mm.pages,
            vsize,
            dying: t.exiting.is_some(),
        });
    });
    v
}

/// /proc/<pid>/oom_score: 0 ~ 1000(전체 메모리 중 몫 + adj)
pub fn score(pages: usize, adj: i32) -> u64 {
    let total = (crate::memory::frame_stats().1 / 4096).max(1) as i64;
    let points = pages as i64 * 1000 / total + adj as i64;
    points.clamp(0, 1000) as u64
}

fn points(c: &Candidate, total: i64) -> i64 {
    c.pages as i64 + c.adj as i64 * total / 1000
}

/// 끝낼 프로세스 고르기: 점수가 가장 높은 것
fn pick(list: &[Candidate]) -> Option<u64> {
    let total = (crate::memory::frame_stats().1 / 4096).max(1) as i64;
    list.iter().filter(|c| c.adj > -1000 && !c.dying).max_by_key(|c| (points(c, total), c.tgid)).map(|c| c.tgid)
}

/// choose의 답
enum Step {
    /// 메모리가 돌아오는 중이거나 조금 돌아왔어요(기다릴 만큼 기다렸어요). 다시 해 보세요.
    Again,
    /// 메모리가 모자라지 않은데도 자꾸 실패해요.
    Enough,
    /// 지금 프로세스가 이미 끝나는 중이에요.
    Dying,
    /// 이 프로세스를 끝낼 차례예요. 0이면 고를 것이 없어요. PICKING을 쥔 채예요(kill 앞에 놓아요).
    Pick(u64, alloc::vec::Vec<Candidate>),
}

/// 기다려야 하는지, 끝낼 것을 골라야 하는지 정해요.
fn choose(tries: u32) -> Step {
    let me = scheduler::current_tgid();
    // (45단계 점검) 한 번에 한 CPU만 골라요. 둘이 함께 고르면, 하나가 방금 끝내라고 한 것을 빼고 엉뚱한 것을 하나 더 끝내요.
    if PICKING.swap(true, Ordering::Acquire) {
        scheduler::sleep(1);
        return Step::Again;
    }
    let now = crate::interrupts::TICKS.load(Ordering::Relaxed);
    let list = candidates();
    if list.iter().any(|c| c.dying && c.tgid == me) {
        PICKING.store(false, Ordering::Release);
        return Step::Dying;
    }
    // 끝내는 중인 프로세스(내가 보낸 SIGKILL이든 다른 이유든)가 있으면 그게 끝나기를 기다려요.
    let v = VICTIM.load(Ordering::Relaxed);
    let waiting = (v != 0 && scheduler::tgid_present(v) && now.saturating_sub(VICTIM_AT.load(Ordering::Relaxed)) < WAIT_TICKS)
        || list.iter().any(|c| c.dying)
        || scheduler::unreaped_user();
    // 확인하는 사이에 메모리가 돌아왔으면 다시 해 봐요. 그래도 안 되면 쉬었다가 해요(tries가 기다린 시간이 되게).
    if waiting || crate::memory::free_frames() >= NEED {
        PICKING.store(false, Ordering::Release);
        if waiting || tries > 0 {
            scheduler::sleep(1);
        }
        return if waiting { Step::Again } else { Step::Enough };
    }
    // (50단계) 프로세스를 끝내기 전에 되돌리기 기록부터 놓아요.
    if crate::undo::reclaim(None) {
        PICKING.store(false, Ordering::Release);
        return Step::Again;
    }
    // (53단계) list를 만든 뒤 이 CPU가 오래 멈춰 있었으면(가상 CPU는 그럴 수 있어요) 그 사이에 메모리를 다 쓴 프로세스가
    // list에 없을 수 있어요. 그러면 엉뚱한 셸을 끝내요. 지금 다시 골라도 같은 프로세스일 때만 끝내요.
    let victim = pick(&list);
    let list = candidates();
    if pick(&list) != victim || list.iter().any(|c| c.dying) || crate::memory::free_frames() >= NEED {
        PICKING.store(false, Ordering::Release);
        scheduler::sleep(1);
        return Step::Again;
    }
    Step::Pick(victim.unwrap_or(0), list)
}

/// 고른 것을 적고, 다음 사람이 고를 수 있게 놓고, 끝내요.
fn finish(victim: u64, list: &[Candidate]) {
    VICTIM.store(victim, Ordering::Relaxed);
    VICTIM_AT.store(crate::interrupts::TICKS.load(Ordering::Relaxed), Ordering::Relaxed);
    PICKING.store(false, Ordering::Release);
    kill(victim, list, "");
    scheduler::sleep(1);
}

/// 프레임이 모자라서 부르는 곳이에요. 돌아오면 다시 해 보세요. 지금 프로세스를 끝내기로 했으면 돌아오지 않아요.
/// tries: 이번 폴트에서 몇 번째로 부르는지(0부터)
pub fn out_of_memory(tries: u32) {
    // (45단계 점검) 아무도 안 붙인 파일 페이지가 있으면 그것부터 돌려받아요. 그걸로 되면 아무도 끝내지 않아요.
    if tries < GIVE_UP && crate::shm::reclaim(512) > 0 {
        return;
    }
    let me = scheduler::current_tgid();
    if tries >= GIVE_UP {
        kill(me, &candidates(), "gave up waiting");
    }
    match choose(tries) {
        Step::Again | Step::Enough => {}
        // 이미 끝내라는 말을 들은 프로세스가 더 달라고 했으면 기다리지 말고 지금 끝나요.
        Step::Dying => scheduler::exit_current(scheduler::with_current(|t| t.exiting).unwrap_or(-(scheduler::SIGKILL as i64))),
        Step::Pick(victim, list) => finish(if victim == 0 { me } else { victim }, &list),
    }
}

/// 커널이 프로그램이나 파일을 메모리에 올리는 동안(exec, 파일 mmap) 프레임이 모자랄 때 써요.
/// 부르는 쪽은 새 주소 공간 같은 것을 손에 들고 있어서 여기서 끝나면 안 돼요. 그래서 out_of_memory와 달리 지금 프로세스는 끝내지 않고,
/// 더 해 봐도 소용없으면 false를 줘요(그러면 치우고 ENOMEM을 돌려주세요).
pub struct Room {
    /// 노는 파일 페이지를 돌려받은 횟수, 끝나는 프로세스를 기다린 횟수, 메모리가 있는데도 실패한 횟수
    reclaimed: u32,
    tries: u32,
    odd: u32,
    /// 이 일에 모두 드는 페이지 수. 이보다 작은 프로세스는 끝내지 않아요(큰 프로그램을 켜려고 작은 것을 줄줄이 끝내지 않게요).
    need: usize,
}

impl Room {
    pub fn new(need: usize) -> Room {
        Room { reclaimed: 0, tries: 0, odd: 0, need }
    }

    /// 이 일을 하면서 한 번이라도 모자랐나요? 그러면 조금씩 나눠 해요.
    pub fn tight(&self) -> bool {
        self.reclaimed + self.tries + self.odd > 0
    }

    /// 프레임을 못 받았어요. true면 다시 해 보세요.
    pub fn more(&mut self) -> bool {
        if self.reclaimed < 1000 && crate::shm::reclaim(256) > 0 {
            self.reclaimed += 1;
            return true;
        }
        self.tries += 1;
        // 5초까지만 기다려요.
        if self.tries > 500 {
            return false;
        }
        match choose(self.tries) {
            Step::Again => true,
            // 메모리가 있는데도 1초 동안 실패하면 다른 까닭이에요.
            Step::Enough => {
                self.odd += 1;
                self.odd <= 100
            }
            Step::Dying => false,
            Step::Pick(victim, list) => {
                let big = list.iter().any(|c| c.tgid == victim && c.pages > self.need);
                if !big || victim == scheduler::current_tgid() {
                    PICKING.store(false, Ordering::Release);
                    return false;
                }
                finish(victim, &list);
                true
            }
        }
    }
}

/// victim에게 SIGKILL을 보내고 기록해요. victim이 지금 프로세스면 돌아오지 않아요.
fn kill(victim: u64, list: &[Candidate], why: &str) {
    let me = scheduler::current_tgid();
    let (my_name, my_adj) = scheduler::with_current(|t| (t.name.clone(), t.oom_score_adj));
    crate::serial_println!("[oom] {} invoked oom-killer: order=0, oom_score_adj={}", my_name, my_adj);
    if let Some(c) = list.iter().find(|c| c.tgid == victim) {
        crate::console::kernel_message(format_args!(
            "Out of memory: Killed process {} ({}) total-vm:{}kB, anon-rss:{}kB, file-rss:0kB, shmem-rss:0kB, UID:{} oom_score_adj:{}",
            c.tgid,
            c.name,
            c.vsize / 1024,
            c.pages * 4,
            c.uid,
            c.adj
        ));
        crate::audit::oom(c.tgid, &c.name, c.uid, c.pages as u64 * 4);
    }
    if !why.is_empty() {
        crate::serial_println!("[oom] {}", why);
    }
    KILLS.fetch_add(1, Ordering::Relaxed);
    // SI_KERNEL(0x80): 커널이 보낸 시그널
    let doomed = match scheduler::signal_ex(victim as i64, scheduler::SIGKILL, 0x80) {
        Ok(r) => r.current_terminated,
        Err(_) => victim == me,
    };
    if doomed || victim == me {
        scheduler::exit_current(-(scheduler::SIGKILL as i64));
    }
}
