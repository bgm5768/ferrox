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
use crate::task::{State, Task};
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
/// 이만큼(10 ms씩 10초) 기다려도 프레임이 안 나오면, 끝나는 중인 프로세스가 있어도 가장 큰 것을 하나 더 끝내요.
/// 전에는 기다리던 쪽이 스스로 끝났어요. 바쁜 컴퓨터에서 큰 프로그램 수십 개가 돌아온 메모리를 번번이 먼저 가져가면,
/// 메모리를 거의 안 쓰는 셸이 10초 뒤에 죽었어요.
const PUSH: u32 = 1000;
/// 메모리가 있는데도 이만큼(5분) 실패하면 메모리 탓이 아니에요. 그때만 기다리던 쪽을 끝내요.
const GIVE_UP: u32 = 30_000;
/// exec, mmap, fork는 끝나는 중인 프로세스가 있는 동안 이만큼(30초)까지 기다려요.
pub const PATIENCE: u32 = 3000;
/// fork가 모자랄 때 끝내도 되는 프로세스의 크기(페이지, 4 MiB). 이보다 작은 것이 아주 많아서 모자라면 포크 폭탄이라 거절해요.
const FORK_BIG: usize = 1024;
/// 페이지 하나를 붙이는 데 드는 프레임 수(페이지와 페이지 테이블 셋). 이만큼도 안 남았으면 모자란 거예요.
/// 0개일 때만 모자란다고 보면, 한두 개 남은 채로 붙이기에 자꾸 실패하는 쪽이 쉬지도 않고 1000번을 다 써 버려서 애먼 프로세스가 끝나요.
const NEED: usize = 4;

/// 고른 프로세스. 이름까지 고정 크기예요: 커널 힙도 바닥났을 수 있는 자리라서 여기서는 힙을 쓰지 않아요.
#[derive(Clone, Copy)]
struct Victim {
    tgid: u64,
    name: [u8; 32],
    uid: u32,
    adj: i32,
    pages: usize,
    vsize: u64,
}

impl Victim {
    fn name(&self) -> &str {
        let len = self.name.iter().position(|b| *b == 0).unwrap_or(self.name.len());
        core::str::from_utf8(&self.name[..len]).unwrap_or("?")
    }
}

/// 태스크를 한 번 훑은 결과
struct Survey {
    /// 끝내는 중인 프로세스가 있나요? 그중에 지금 프로세스도 있나요?
    dying: bool,
    me_dying: bool,
    best: Option<Victim>,
}

/// 끝낼 프로세스 고르기: 점수가 가장 높은 것.
/// 크기가 비슷한 것이 여럿이면(차이가 절반과 1 MiB 안) 그중 메모리를 가장 많이 쓰는 사용자의 것에서 가장 나중에 켠 것을 골라요. 작은 자식 수십 개가
/// 메모리를 다 쓸 때, 크기가 비슷할 뿐 먼저부터 있던 셸과 서비스를 끝내지 않게요.
fn survey() -> Survey {
    let me = scheduler::current_tgid();
    let total = (crate::memory::frame_stats().1 / 4096).max(1) as i64;
    let points = |t: &Task| -> Option<i64> {
        let u = t.user.as_ref()?;
        (t.oom_score_adj > -1000 && t.exiting.is_none()).then(|| u.mm().pages as i64 + t.oom_score_adj as i64 * total / 1000)
    };
    scheduler::with_tasks(|tasks| {
        let live = || tasks.iter().filter(|t| t.state != State::Finished && t.user.is_some());
        let dying = live().any(|t| t.exiting.is_some());
        let me_dying = live().any(|t| t.exiting.is_some() && t.tgid == me);
        let Some(top) = live().filter_map(|t| points(t)).max() else { return Survey { dying, me_dying, best: None } };
        let near = |t: &Task| points(t).is_some_and(|p| p >= top - (top / 2).clamp(0, 256));
        // 메모리를 가장 많이 쓰는 사용자. 힙 없이 앞에서부터 16명까지만 세요. root와 서비스는 절반으로 쳐요(남의 프로그램 때문에 끝나지 않게).
        let mut users = [(0u32, 0usize); 16];
        let mut n = 0;
        for t in live().filter(|t| t.id == t.tgid && t.exiting.is_none()) {
            let k = users[..n].iter().position(|u| u.0 == t.cred.uid).unwrap_or(n);
            if k == users.len() {
                continue;
            }
            n = n.max(k + 1);
            let pages = t.user.as_ref().unwrap().mm().pages;
            users[k] = (t.cred.uid, users[k].1 + if t.cred.uid < 1000 { pages / 2 } else { pages });
        }
        let uid = users[..n].iter().max_by_key(|u| u.1).map_or(0, |u| u.0);
        let best = live().filter(|t| near(t)).max_by_key(|t| (t.cred.uid == uid, t.tgid, t.id == t.tgid)).map(|t| {
            let mm = t.user.as_ref().unwrap().mm();
            let mut name = [0; 32];
            let mut len = t.name.len().min(name.len());
            while !t.name.is_char_boundary(len) {
                len -= 1;
            }
            name[..len].copy_from_slice(&t.name.as_bytes()[..len]);
            let vsize = mm.regions.iter().map(|r| r.end - r.start).sum::<u64>() + mm.pages as u64 * 4096;
            Victim { tgid: t.tgid, name, uid: t.cred.uid, adj: t.oom_score_adj, pages: mm.pages, vsize }
        });
        Survey { dying, me_dying, best }
    })
}

/// /proc/<pid>/oom_score: 0 ~ 1000(전체 메모리 중 몫 + adj)
pub fn score(pages: usize, adj: i32) -> u64 {
    let total = (crate::memory::frame_stats().1 / 4096).max(1) as i64;
    let points = pages as i64 * 1000 / total + adj as i64;
    points.clamp(0, 1000) as u64
}

/// choose의 답
enum Step {
    /// 메모리가 돌아오는 중이거나 조금 돌아왔어요(기다릴 만큼 기다렸어요). 다시 해 보세요.
    Again,
    /// 메모리가 모자라지 않은데도 자꾸 실패해요.
    Enough,
    /// 지금 프로세스가 이미 끝나는 중이에요.
    Dying,
    /// 이 프로세스를 끝낼 차례예요. None이면 고를 것이 없어요. PICKING을 쥔 채예요(kill 앞에 놓아요).
    Pick(Option<Victim>),
}

/// 기다려야 하는지, 끝낼 것을 골라야 하는지 정해요. short: 빈 프레임이 이보다 적으면 모자란 거예요.
fn choose(tries: u32, short: usize) -> Step {
    // (45단계 점검) 한 번에 한 CPU만 골라요. 둘이 함께 고르면, 하나가 방금 끝내라고 한 것을 빼고 엉뚱한 것을 하나 더 끝내요.
    if PICKING.swap(true, Ordering::Acquire) {
        scheduler::nap();
        return Step::Again;
    }
    let now = crate::interrupts::TICKS.load(Ordering::Relaxed);
    let first = survey();
    if first.me_dying {
        PICKING.store(false, Ordering::Release);
        return Step::Dying;
    }
    // 끝내는 중인 프로세스(내가 보낸 SIGKILL이든 다른 이유든)가 있으면 그게 끝나기를 기다려요.
    let v = VICTIM.load(Ordering::Relaxed);
    let push = tries > 0 && tries % PUSH == 0;
    let waiting = !push && ((v != 0 && scheduler::tgid_present(v) && now.saturating_sub(VICTIM_AT.load(Ordering::Relaxed)) < WAIT_TICKS)
        || first.dying
        || scheduler::unreaped_user());
    // 확인하는 사이에 메모리가 돌아왔으면 다시 해 봐요. 그래도 안 되면 쉬었다가 해요(tries가 기다린 시간이 되게).
    if waiting || crate::memory::free_frames() >= short {
        PICKING.store(false, Ordering::Release);
        if waiting || tries > 0 {
            scheduler::nap();
        }
        return if waiting { Step::Again } else { Step::Enough };
    }
    // (50단계) 프로세스를 끝내기 전에 되돌리기 기록부터 놓아요.
    if crate::undo::reclaim(None) {
        PICKING.store(false, Ordering::Release);
        return Step::Again;
    }
    // (53단계) 훑은 뒤 이 CPU가 오래 멈춰 있었으면(가상 CPU는 그럴 수 있어요) 그 사이에 메모리를 다 쓴 프로세스를
    // 못 봤을 수 있어요. 그러면 엉뚱한 셸을 끝내요. 지금 다시 골라도 같은 프로세스일 때만 끝내요.
    let again = survey();
    let tgid = |s: &Survey| s.best.map(|v| v.tgid);
    if tgid(&again) != tgid(&first) || !push && again.dying || push && again.best.is_none() || crate::memory::free_frames() >= short {
        PICKING.store(false, Ordering::Release);
        scheduler::nap();
        return Step::Again;
    }
    Step::Pick(again.best)
}

/// 고른 것을 적고, 다음 사람이 고를 수 있게 놓고, 끝내요. None이면 지금 프로세스를 끝내요.
fn finish(victim: Option<Victim>) {
    VICTIM.store(victim.map_or(scheduler::current_tgid(), |v| v.tgid), Ordering::Relaxed);
    VICTIM_AT.store(crate::interrupts::TICKS.load(Ordering::Relaxed), Ordering::Relaxed);
    PICKING.store(false, Ordering::Release);
    kill(victim, "");
    scheduler::nap();
}

/// 프레임이 모자라서 부르는 곳이에요. 돌아오면 다시 해 보세요. 지금 프로세스를 끝내기로 했으면 돌아오지 않아요.
/// tries: 이번 폴트에서 몇 번째로 부르는지(0부터)
pub fn out_of_memory(tries: u32) {
    // (45단계 점검) 아무도 안 붙인 파일 페이지가 있으면 그것부터 돌려받아요. 그걸로 되면 아무도 끝내지 않아요.
    if tries < GIVE_UP && crate::shm::reclaim(512) > 0 {
        return;
    }
    match choose(tries, NEED) {
        Step::Enough if tries >= GIVE_UP => kill(None, "gave up waiting"),
        Step::Again | Step::Enough => {}
        // 이미 끝내라는 말을 들은 프로세스가 더 달라고 했으면 기다리지 말고 지금 끝나요.
        Step::Dying => scheduler::exit_current(scheduler::with_current(|t| t.exiting).unwrap_or(-(scheduler::SIGKILL as i64))),
        Step::Pick(victim) => finish(victim),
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
    /// root의 일이면 보통 사용자의 작은 것도 이만큼까지는 끝내요(포크 폭탄이 도는 동안에도 root의 명령이 켜지게).
    small: u32,
}

impl Room {
    pub fn new(need: usize) -> Room {
        Room { reclaimed: 0, tries: 0, odd: 0, need, small: if scheduler::with_current(|t| t.cred.euid) == 0 { 16 } else { 0 } }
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
        if self.tries > PATIENCE {
            return false;
        }
        match choose(self.tries, NEED) {
            Step::Again => true,
            // 메모리가 있는데도 1초 동안 실패하면 다른 까닭이에요.
            Step::Enough => {
                self.odd += 1;
                self.odd <= 100
            }
            Step::Dying => false,
            Step::Pick(victim) => {
                let big = victim.is_some_and(|v| v.pages > self.need);
                let small = !big && self.small > 0 && victim.is_some_and(|v| v.uid >= 1000);
                self.small -= small as u32;
                if !big && !small || victim.is_some_and(|v| v.tgid == scheduler::current_tgid()) {
                    PICKING.store(false, Ordering::Release);
                    return false;
                }
                finish(victim);
                true
            }
        }
    }
}

/// fork할 때: 빈 프레임이 floor개가 될 때까지 기다려요. 못 채우면 false(ENOMEM).
/// 가장 큰 프로세스가 메모리의 넷 중 하나를 넘게 쥐었거나, 4 MiB를 넘고 내 것이면(root는 누구 것이든) 끝내고 계속해요.
/// 작은 프로세스가 아주 많아서 모자라면(포크 폭탄) 아무도 끝내지 않고 거절해요. root가 fork할 때는 보통 사용자의 작은 것도
/// 끝내요: 그래야 포크 폭탄이 도는 동안에도 root가 명령을 켜서 정리할 수 있어요.
/// crowd: 이미 프로세스를 아주 많이 켠 사용자예요. 0.5초만 기다리고, 끝낼 것도 고르지 않고 거절해요.
pub fn fork_room(floor: usize, crowd: bool) -> bool {
    let (uid, euid) = scheduler::with_current(|t| (t.cred.uid, t.cred.euid));
    let me = scheduler::current_tgid();
    let huge = (crate::memory::frame_stats().1 / 4096) as usize / 4;
    let ticks = || crate::interrupts::TICKS.load(Ordering::Relaxed);
    // 아무도 끝나는 중이 아닌데 모자라기 시작한 때. 막 끝난 프로세스의 메모리는 조금 뒤에 돌아오니 0.5초는 기다려 봐요.
    let mut still = ticks();
    let mut tries = 0;
    while crate::memory::free_frames() < floor {
        tries += 1;
        if tries > if crowd { 50 } else { PATIENCE } {
            return false;
        }
        // 파일 페이지와 태스크 전체를 훑는 일은 0.1초에 한 번만 해요. 포크 폭탄 수백 개가 저마다 10 ms마다 훑으면 root의 명령까지 몇 초씩 걸려요.
        if tries % 10 != 1 || crowd && tries > 1 {
            scheduler::nap();
            continue;
        }
        if crate::shm::reclaim(floor) > 0 {
            continue;
        }
        if crowd {
            scheduler::nap();
            continue;
        }
        match choose(tries, floor) {
            Step::Again | Step::Enough => still = ticks(),
            Step::Dying => return false,
            Step::Pick(victim) => {
                let root = uid == 0 || euid == 0;
                if victim.is_some_and(|v| {
                    v.tgid != me && (v.pages > huge || v.pages > FORK_BIG && (root || v.uid == uid) || root && v.uid >= 1000)
                }) {
                    finish(victim);
                    still = ticks();
                    continue;
                }
                PICKING.store(false, Ordering::Release);
                if ticks() - still >= 50 {
                    return false;
                }
                scheduler::nap();
            }
        }
    }
    true
}

/// victim에게 SIGKILL을 보내고 기록해요. None이면 지금 프로세스예요. 지금 프로세스를 끝냈으면 돌아오지 않아요.
fn kill(victim: Option<Victim>, why: &str) {
    let me = scheduler::current_tgid();
    let my_adj = scheduler::with_current(|t| t.oom_score_adj);
    crate::serial_println!("[oom] process {} invoked oom-killer: order=0, oom_score_adj={}", me, my_adj);
    if let Some(v) = victim {
        crate::console::kernel_message(format_args!(
            "Out of memory: Killed process {} ({}) total-vm:{}kB, anon-rss:{}kB, file-rss:0kB, shmem-rss:0kB, UID:{} oom_score_adj:{}",
            v.tgid,
            v.name(),
            v.vsize / 1024,
            v.pages * 4,
            v.uid,
            v.adj
        ));
        crate::audit::oom(v.tgid, v.name(), v.uid, v.pages as u64 * 4);
    }
    if !why.is_empty() {
        crate::serial_println!("[oom] {}", why);
    }
    KILLS.fetch_add(1, Ordering::Relaxed);
    let victim = victim.map_or(me, |v| v.tgid);
    // SI_KERNEL(0x80): 커널이 보낸 시그널
    let doomed = match scheduler::signal_ex(victim as i64, scheduler::SIGKILL, 0x80) {
        Ok(r) => r.current_terminated,
        Err(_) => victim == me,
    };
    if doomed || victim == me {
        scheduler::exit_current(-(scheduler::SIGKILL as i64));
    }
}
