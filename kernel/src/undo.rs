//! (50단계) 명령 단위 되돌리기: 명령 하나가 바꾼 파일을 모아 두었다가 한 번에 취소해요.
//!
//! 에이전트가 `rm -rf project`를 잘못 쳐도 `undo` 한 번이면 돌아와요. VM 통째 스냅샷보다 가볍고, 명령마다 따로예요.
//!
//! 방법: "무엇을 했나"가 아니라 "바뀌기 전에 어땠나"를 명령마다 적어 둬요(처음 건드릴 때 한 번만).
//!   - 이름: (디렉터리, 이름) → 전에 가리키던 아이노드(없었으면 None). 지운 파일은 커널이 "열어 둔 것"으로 쳐서 남겨 둬요.
//!   - 내용: 덮이거나 잘려 나간 부분만(fs/undo.rs, diskfs/undo.rs). O_TRUNC는 복사 없이 옮겨요.
//!   - 권한·주인·시각
//! 되돌리기는 적어 둔 것과 지금 것을 맞바꾸는 일이에요. 그래서 한 번 더 맞바꾸면 되돌리기를 되돌려요(redo).
//!
//! 명령이란?
//!   - `run`: 여기서부터 자식까지 전부가 명령 하나
//!   - `on`, `each`: 기록하는 셸(recorder)의 자식마다 명령 하나. 셸이 터미널에서 읽기 시작하면 친 줄 하나가 명령 하나예요.
//!     터미널이 아니면 자식을 거둔(wait) 뒤의 첫 fork부터 새 명령이에요(그래서 파이프라인은 명령 하나예요).
//! 기록은 프로세스 자격(Cred)에 붙어서 fork·exec·setuid가 물려받고, 뗄 수 없어요(38단계 정책과 같아요).
//!
//! 나중 변경 지키기: 명령 A가 건드린 것을 그 뒤에 다른 누가(다른 명령이든 기록 밖 프로세스든) 바꾸면, A의 그 칸에 "누가"를 적어요.
//! 그게 남아 있으면 A만 되돌리지 않아요(남의 일을 지우게 되니까요). 나중 명령을 먼저 되돌리면 그 표시가 지워져요.
//!
//! 못 되돌리는 것: 네트워크로 보낸 것, 다른 프로세스에 보낸 시그널, mount, 시계. 명령마다 "outside"로 적어서 보여 줘요.
//! (55단계) 디스크에 있는 파일의 기록은 그 디스크에도 적어 둬서 껐다 켜도 되돌릴 수 있어요(undo/notes.rs). 메모리의 파일(램디스크,
//! tmpfs)은 파일째 사라지니 기록도 커널 메모리에만 있어요.
//!
//! 락: 기록 전체가 락 하나(UNDO, 27)예요. 이걸 쥔 채로 파일 시스템 락(28)을 잡아요. 감사 기록은 락을 놓은 뒤에 적어요.
//! 되돌리기 전체를 이 락(인터럽트 꺼짐)과 큰 커널 잠금 안에서 해서, 반만 되돌아간 모습을 아무도 못 봐요.

use crate::diskfs::SavedDisk;
use crate::fs::SavedRam;
use crate::lock::IrqLock;
use crate::scheduler;
use crate::syscall::SysError;
use crate::vfs::{self, Cred, FileId, Meta, SetAttr, S_IFDIR, S_IFMT, S_IFREG, S_ISVTX, W_OK, X_OK};
use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

mod notes;
pub use notes::adopt;
use notes::{grab_for, Kept, Slip};

/// 아이노드 하나를 숫자 하나로: 램디스크는 번호 그대로, 디스크는 1<<40 | 칸<<32 | 번호
type Node = u64;
const DISK_BIT: u64 = 1 << 40;
/// 기록을 담아 두는 곳의 수: 0은 메모리(램디스크 내용과 기록 자체), 1+칸은 디스크
const STORES: usize = 1 + vfs::MAX_DISKS;
/// 끝난 명령을 몇 개까지 남길까요
const MAX_CMDS: usize = 512;
/// 기록 한 줄에 드는 메모리 어림(BTreeMap 칸, 색인, 문자열 머리)
const REC_COST: u64 = 320;
/// 명령마다 적어 둘 "바깥일" 수
const MAX_OUTSIDE: usize = 32;
/// 답장에서 다른 셸의 명령 번호를 몇 개까지 댈까요
const FEW: usize = 8;
/// 답장에 담을 줄 수
const MAX_LINES: usize = 1000;
const UNMOUNTED: &str = "its disk was unmounted";
/// (55단계) 까닭 가운데 디스크에 남겨서 다시 켠 뒤에도 말해 주는 것(자리가 번호예요)
const LOST: [&str; 5] = ["its old data was not kept", TOO_BIG, NO_ROOM, DISK_FULL, DROPPED];
const TOO_BIG: &str = "it is bigger than the history limit";
const NO_ROOM: &str = "there was no room to keep the old content";
const DROPPED: &str = "it was dropped to make room";
const DISK_FULL: &str = "the disk is full, and the new content needed the room of the old";
/// "기록 밖"의 누군가
const OUTSIDE: u64 = 0;

pub static UNDO_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("undo", crate::lock::rank::UNDO);
static STATE: IrqLock<State> = IrqLock::named(&UNDO_CLASS, State::new());
/// 남겨 둔 명령 수(0이면 기록 밖 프로세스는 아무것도 안 봐도 돼요)
static KEPT: AtomicUsize = AtomicUsize::new(0);

// ---------------------------------------------------------------------------
// 프로세스에 붙는 것
// ---------------------------------------------------------------------------

/// 기록 하나(세션): `on`, `each`, `run`을 한 번 할 때마다 생겨요.
#[derive(Debug)]
pub struct Session {
    id: u64,
    /// (55단계) 언제 켠 커널의 세션인지(notes::boot)
    boot: u64,
    /// 바깥 세션들(`on` 안에서 `run`을 하면 바깥 것이 여기 있어요)
    outer: Vec<u64>,
    /// 봉했나요: 안에서는 기록을 버리거나 한도를 바꾸거나 끄지 못해요.
    sealed: bool,
    /// 남길 자리가 없으면 옛 기록을 버리는 대신 바꾸는 일을 막아요(ENOSPC).
    strict: bool,
    /// root(정책 없음)가 시작했나요. 보통 사용자의 기록은 다른 사람의 자리를 못 차지하게 덜 지켜 줘요.
    by_root: bool,
    single: bool,
    /// 시작한 쪽의 정책(38단계). 같은 정책 안(이나 더 안쪽)에서 한 것은 그 정책 안의 다른 셸도 되돌릴 수 있어요.
    policy: Option<Arc<crate::policy::Layers>>,
    epoch: AtomicU64,
    /// 이번 차례에 누가 뭔가 했나요(터미널을 읽을 때마다 차례를 넘기지 않게)
    dirty: AtomicBool,
    reaped: AtomicBool,
    tty: AtomicBool,
    /// recorder가 방금 스스로 만들거나 비운 파일(아이노드 + 1)
    made: AtomicU64,
    /// 이 세션의 살아 있는 손잡이 수
    live: AtomicUsize,
}

impl Session {
    /// 보통 사용자의 strict: 못 밀어내는 대신 몫이 정해져 있어요.
    fn pinned(&self) -> bool {
        self.strict && !self.by_root
    }
}

/// 프로세스 자격에 들어 있는 손잡이
#[derive(Debug)]
pub struct Handle {
    session: Arc<Session>,
    recorder: bool,
    /// 자식: 어느 명령인지(차례 << 1 | 셸이 한 일과 함께인가)
    group: AtomicU64,
    /// 붙은 명령(0이면 아직)
    cmd: AtomicU64,
    labeled: AtomicBool,
    /// 터미널의 앞 그룹이 되겠다고 한 프로세스(작업 관리를 하는 셸이 켜질 때 하는 일)
    boss: AtomicU64,
}

impl Handle {
    fn new(session: Arc<Session>, recorder: bool, group: u64) -> Arc<Handle> {
        session.live.fetch_add(1, Relaxed);
        Arc::new(Handle { session, recorder, group: AtomicU64::new(group), cmd: AtomicU64::new(0), labeled: AtomicBool::new(false), boss: AtomicU64::new(0) })
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.session.live.fetch_sub(1, Relaxed);
    }
}

/// fork·spawn: 자식의 손잡이. 스케줄러 락 안에서 불러서 원자 변수만 써요. holds: 부모가 이 파일을 쓰기로 열어 뒀나요
pub fn forked(parent: &Option<Arc<Handle>>, holds: impl FnOnce(Node) -> bool) -> Option<Arc<Handle>> {
    let p = parent.as_ref()?;
    if !p.recorder {
        return Some(p.clone());
    }
    let s = &p.session;
    s.dirty.store(true, Relaxed);
    if s.tty.load(Relaxed) {
        return Some(Handle::new(s.clone(), false, s.epoch.load(Relaxed) << 1));
    }
    // ash는 `cmd > f`의 f를 셸 자신이 만들고 나서 fork해요. 그 파일을 물려받는 자식이면 셸이 한 그 일과 한 명령이에요.
    let mine = s.made.swap(0, Relaxed);
    if mine != 0 && holds(mine - 1) {
        return Some(Handle::new(s.clone(), false, s.epoch.load(Relaxed) << 1 | 1));
    }
    if s.reaped.swap(false, Relaxed) {
        s.epoch.fetch_add(1, Relaxed);
    }
    Some(Handle::new(s.clone(), false, s.epoch.load(Relaxed) << 1))
}

/// fork하는 프로세스: 자식이 물려받을 열린 파일을 봐요.
pub fn forked_from(parent: &crate::task::Task) -> Option<Arc<Handle>> {
    forked(&parent.cred.undo, |n| {
        parent.files.lock().fds.iter().flatten().any(|f| matches!(&f.handle, crate::task::Handle::File { file, writable: true } if node_of(*file) == Some(n)))
    })
}

/// 자식을 거뒀어요(wait). 터미널을 안 읽는 recorder면 다음 fork부터 새 명령이에요.
pub fn reaped() {
    if let Some(h) = current() {
        if h.recorder {
            h.session.reaped.store(true, Relaxed);
        }
    }
}

/// tcsetpgrp: 터미널을 pgid 그룹에 줘요. 실행된 프로그램이 자기 자신에게 주면 작업 관리를 하는 셸이에요(bash, ash, su, sudo).
/// 셸이 fork한 자식도 exec 전에 같은 일을 하지만, 그때는 아직 이름표(labeled)가 없어요.
pub fn tty_owner(pgid: u64) {
    if let Some(h) = current() {
        if !h.recorder && !h.session.sealed && h.labeled.load(Relaxed) && pgid == scheduler::current_tgid() {
            h.boss.store(pgid, Relaxed);
        }
    }
}

/// 기록하는 셸 안에서 다시 띄운 셸(`bash`, `su`)도 줄마다 명령이 되게, 스스로 기록하는 셸로 바꿔요.
/// 안 그러면 그 안에서 친 것이 모두 명령 하나("bash")라서, undo 한 번에 한 시간 일이 날아가요. 봉한 기록에서는 안 해요.
fn promote(h: &Arc<Handle>) {
    if scheduler::current_is_multithreaded() {
        return;
    }
    let mut st = hold();
    let id = st.next_session;
    st.next_session += 1;
    let mut outer = h.session.outer.clone();
    outer.push(h.session.id);
    let s = Arc::new(Session {
        id, boot: notes::boot(), outer, sealed: false, strict: h.session.strict, by_root: h.session.by_root, single: false, policy: vfs::cred().policy,
        epoch: AtomicU64::new(1), dirty: AtomicBool::new(false), reaped: AtomicBool::new(false), tty: AtomicBool::new(true), made: AtomicU64::new(0), live: AtomicUsize::new(0),
    });
    if let Some(paths) = st.ignore.get(&h.session.id).map(|ig| ig.paths.clone()) {
        st.ignore.insert(id, Ignored { paths, nodes: Vec::new() });
    }
    let new = Handle::new(s, true, 2);
    scheduler::with_group(|t| t.cred.undo = Some(new.clone()));
}

/// 터미널에서 읽어요. recorder면 여기부터 새 명령이에요(친 줄 하나 = 명령 하나).
pub fn tty_read() {
    if let Some(h) = current() {
        if !h.recorder && h.boss.load(Relaxed) == scheduler::current_tgid() && !h.session.sealed {
            promote(&h);
        }
        if h.recorder {
            h.session.tty.store(true, Relaxed);
            if h.session.dirty.swap(false, Relaxed) {
                h.session.epoch.fetch_add(1, Relaxed);
            }
        }
    }
}

fn current() -> Option<Arc<Handle>> {
    scheduler::current_undo()
}

/// 봉한 기록 안에서는 못 해요: 끄기, 내리기, 포맷(기록이 통째로 사라져요).
pub fn deny_sealed(op: &str) -> Result<(), SysError> {
    match current() {
        Some(h) if h.session.sealed => {
            crate::audit::undo("refused", &format!(",\"what\":\"{}\"", op), -1);
            Err(SysError::Perm)
        }
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// 명령 하나의 기록
// ---------------------------------------------------------------------------

enum Saved {
    Ram(SavedRam),
    Disk(u8, SavedDisk),
}

impl Saved {
    fn held(&self) -> u64 {
        match self {
            Saved::Ram(s) => s.held(),
            Saved::Disk(_, s) => s.held(),
        }
    }
    /// 디스크의 쪽지에 적을 것이 바뀌면 달라져요.
    fn rev(&self) -> u32 {
        if let Saved::Disk(_, s) = self { s.rev() } else { 0 }
    }
}

struct NameRec {
    before: Option<Node>,
    seq: u64,
    /// 이 이름을 나중에 바꾼 명령들(0은 기록 밖)
    later: Vec<u64>,
}

/// 명령이 아는 아이노드 하나. 여기 있는 동안 "열린 것"으로 쳐서 지워지지 않아요.
struct NodeRec {
    path: String,
    seq: u64,
    created: bool,
    is_dir: bool,
    /// 처음 건드리기 전의 권한·주인·시각
    attr: Option<Meta>,
    /// chmod·chown·touch로 직접 바꿨나요(아니면 시각만 되돌려요)
    explicit: bool,
    /// 이 명령이 연 적 없는 파일이에요: 밖에서 열어 물려준 번호(로그로 돌려 둔 표준 출력)로 썼어요.
    /// 그 뒤에 누가 또 썼으면 되돌리기를 막지 않고 이 파일만 빼요.
    inherited: bool,
    data: Option<Saved>,
    data_held: u64,
    /// (48단계) 처음 바꾸기 전의 확장 속성, 그리고 그 값으로 셈한 자리
    xattr: Option<crate::xattr::Attrs>,
    xattr_cost: u64,
    /// 이 명령이 지워서 이름이 없어진 파일의 크기
    unlinked: u64,
    /// (54단계) 이 명령이 만든 파일이면 만든 디렉터리(이름은 path의 마지막 부분이에요)
    home: Option<Node>,
    later_data: Vec<u64>,
    later_attr: Vec<u64>,
    later_times: Vec<u64>,
    /// 이 디렉터리·파일을 나중에 지운 쪽
    gone_by: Vec<u64>,
}

struct Cmd {
    id: u64,
    /// (55단계) 언제 켠 커널에서 한 명령인지
    boot: u64,
    session: Arc<Session>,
    pid: u64,
    uid: u32,
    time_ns: u64,
    label: String,
    parts: u8,
    names: Kept<(Node, String), NameRec>,
    nodes: Kept<Node, NodeRec>,
    /// 바꾼 유효 사용자들(root가 아니면 자기 것만 되돌려요)
    uids: Vec<u32>,
    outside: Vec<String>,
    outside_more: u64,
    lost: Option<&'static str>,
    undone: bool,
    undone_seq: u64,
    /// 이 명령이 처음 적힐 때의 next_undo: 다른 명령이 되돌려진 것이 그 전인지 뒤인지 가려요
    born: u64,
    held: [u64; STORES],
    rec_bytes: u64,
    seq: u64,
    /// 이 명령이 디렉터리를 다른 폴더로 옮겼나요, 그 뒤 누가 또 옮겼나요
    /// (55단계: 곳마다 비트 하나. 고리는 한 파일 시스템 안에서만 생기니까, 다른 곳에서 옮긴 것은 상관없어요)
    moves_dirs: u16,
    later_moves: Vec<u64>,
    /// 최근에 푼 경로(열린 번호로 쓸 때 이름을 알려고요)
    hints: VecDeque<(Node, String)>,
    /// 이 명령이 직접 쓰기로 연 파일들(아직 안 쓴 것도)
    opens: BTreeMap<Node, String>,
    /// (55단계) 디스크마다 적어 둔 머리 쪽지
    heads: [Option<Slip>; vfs::MAX_DISKS],
    /// 머리 쪽지를 다시 적어야 해요.
    touched: bool,
    /// 디스크에 안 적는 명령이에요(적을 자리가 없었거나, 디스크를 내리는 중).
    unkept: bool,
    /// (55단계) 못 되돌리게 된 명령이 바꿨던 곳들(곳마다 비트 하나): 그 디스크에 머리 쪽지만 남겨요.
    lost_on: u16,
    /// (55단계) 이 명령이 도는 동안 전원이 나갔어요.
    cut: bool,
    /// (55단계) 끝난 것을 아직 못 봤어요. 이 표시가 디스크에 남은 채로 켜지면 cut이에요.
    open: bool,
}

impl Cmd {
    fn changed(&self) -> bool {
        !self.names.is_empty() || self.nodes.values().any(|n| n.data.is_some() || n.explicit)
    }
    /// 사람에게 보일 이름. 실행한 프로그램이 없으면(셸 내장 명령, `> 파일`) 처음 바꾼 것으로 알려 줘요.
    fn what(&self) -> Cow<'_, str> {
        if self.parts > 0 || !self.label.is_empty() && !self.label.starts_with('(') {
            return Cow::Borrowed(&self.label);
        }
        let shell = if self.label.is_empty() { "(shell)" } else { &self.label };
        let name = self.names.iter().min_by_key(|(_, r)| r.seq).map(|((d, n), r)| {
            let dir = self.nodes.get(d).map(|x| x.path.as_str()).unwrap_or("");
            (r.seq, if r.before.is_none() != self.undone { "created" } else { "removed or replaced" }, join(dir, n))
        });
        let file = self.nodes.values().filter(|r| !r.created && (r.data.is_some() || r.explicit)).min_by_key(|r| r.seq);
        let file = file.map(|r| (r.seq, if r.data.is_some() { "wrote" } else { "chmod" }, r.path.clone()));
        match name.into_iter().chain(file).min_by_key(|x| x.0) {
            Some((_, verb, path)) => Cow::Owned(format!("{} {} {}", shell, verb, path)),
            None => Cow::Borrowed(shell),
        }
    }
}

#[derive(Default)]
struct Ignored {
    paths: Vec<String>,
    nodes: Vec<Node>,
}

impl Ignored {
    fn add(&mut self, n: Node) {
        if !self.nodes.contains(&n) {
            if self.nodes.len() >= 8 {
                self.nodes.remove(0);
            }
            self.nodes.push(n);
        }
    }
}

/// (54단계) 버린 기록이 쥐고 있던 것. 락을 놓은 뒤 조금씩 나눠 치워요(파일 수천 개를 한 번에 치우면 모든 CPU가 몇 초씩 멈춰요).
enum Late {
    /// 되살릴 길 없이 지워진 파일(gone_for_good의 n, bytes, uid)
    Gone(Node, u64, u32),
    Data(Box<Saved>),
    Close(Node),
    /// (55단계) 디스크의 쪽지(칸, 자리)
    Note(u8, u32),
}

/// (55단계) Late의 줄을 작은 덩어리로 나눠 둬요. 파일 수천 개를 지운 명령을 메모리가 바닥났을 때 버리면, 한 덩어리로는 1 MiB가 넘는
/// 이어진 자리를 달라고 하다 커널이 멈췄어요. 덩어리는 작아서 커널 몫으로 남겨 둔 메모리에서 늘 나와요.
#[derive(Default)]
struct Pile {
    parts: VecDeque<VecDeque<Late>>,
    len: usize,
}

impl Pile {
    fn push_back(&mut self, x: Late) {
        const PART: usize = 128;
        if self.parts.back().is_none_or(|p| p.len() >= PART) {
            self.parts.push_back(VecDeque::with_capacity(PART));
        }
        self.parts.back_mut().unwrap().push_back(x);
        self.len += 1;
    }

    fn pop_front(&mut self) -> Option<Late> {
        let part = self.parts.front_mut()?;
        let x = part.pop_front();
        if part.is_empty() {
            self.parts.pop_front();
        }
        self.len -= x.is_some() as usize;
        x
    }

    fn len(&self) -> usize {
        self.len
    }
}

struct State {
    late: Pile,
    cmds: BTreeMap<u64, Cmd>,
    next: u64,
    next_session: u64,
    next_undo: u64,
    /// (세션, 차례와 종류) → 명령
    groups: BTreeMap<(u64, u64), u64>,
    /// 색인: 어느 명령이 이 이름·아이노드를 적어 뒀나
    names: BTreeMap<(Node, u64), Vec<u64>>,
    nodes: BTreeMap<Node, Vec<u64>>,
    ignore: BTreeMap<u64, Ignored>,
    replies: BTreeMap<u64, String>,
    held: [u64; STORES],
    /// 그 가운데 보통 사용자의 strict 기록이 쥔 것
    pinned: [u64; STORES],
    limit_ram: u64,
    limit_disk: u64,
    /// 자리가 없어서 버린 명령들(번호, 이름)
    gone: VecDeque<(u64, String)>,
    notes: Vec<(&'static str, String, i64)>,
    /// 락을 놓은 뒤 이 프로세스의 터미널에 보여 줄 말(이 명령은 되돌릴 수 없게 됐어요)
    tell: Vec<String>,
    /// 셸이 스스로 연 파일의 경로(세션, 아이노드): 자식이 물려받은 번호로 쓰면 이름을 알려 줘요.
    fds: VecDeque<(u64, Node, String)>,
    /// (55단계) 디스크가 꽉 차서 옛 기록을 버린다고 마지막으로 말한 때
    told_full: u64,
    told_mem: u64,
    dropped: u64,
    undos: u64,
    redos: u64,
    refused: u64,
}

impl State {
    const fn new() -> State {
        State {
            late: Pile { parts: VecDeque::new(), len: 0 }, cmds: BTreeMap::new(), next: 1, next_session: 1, next_undo: 1, groups: BTreeMap::new(), names: BTreeMap::new(), nodes: BTreeMap::new(),
            ignore: BTreeMap::new(), replies: BTreeMap::new(), held: [0; STORES], pinned: [0; STORES], limit_ram: 0, limit_disk: 25, gone: VecDeque::new(),
            notes: Vec::new(), tell: Vec::new(), fds: VecDeque::new(), told_full: 0, told_mem: 0, dropped: 0, undos: 0, redos: 0, refused: 0,
        }
    }
}

fn node_of(id: FileId) -> Option<Node> {
    match id {
        FileId::Ram(i) => Some(i as u64),
        FileId::Disk(s, i) => Some(DISK_BIT | (s as u64) << 32 | i as u64),
        _ => None,
    }
}

fn id_of(n: Node) -> FileId {
    if n & DISK_BIT != 0 { FileId::Disk((n >> 32) as u8, n as u32) } else { FileId::Ram(n as usize) }
}

fn store_of(n: Node) -> usize {
    if n & DISK_BIT != 0 { 1 + (n >> 32) as u8 as usize } else { 0 }
}

fn hash(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

/// 새로 넣었으면 true
fn add(v: &mut Vec<u64>, who: u64) -> bool {
    let new = !v.contains(&who);
    if new {
        v.push(who);
    }
    new
}

fn toggle(v: &mut Vec<u64>, who: u64) {
    match v.iter().position(|&x| x == who) {
        Some(i) => {
            v.remove(i);
        }
        None => v.push(who),
    }
}

/// who가 이제 되돌릴 수 없게 됐어요(기록을 버림): 표시를 "기록 밖"으로 바꿔요.
fn settle_who(v: &mut Vec<u64>, who: u64) -> bool {
    let at = v.iter().position(|&x| x == who);
    if let Some(i) = at {
        v.remove(i);
        add(v, OUTSIDE);
    }
    at.is_some()
}

/// who를 빼요. 있었으면 true
fn cut(v: &mut Vec<u64>, who: u64) -> bool {
    let n = v.len();
    v.retain(|&x| x != who);
    v.len() < n
}

// ---------------------------------------------------------------------------
// 파일 시스템 손
// ---------------------------------------------------------------------------

/// 마운트를 건너지 않고 이름 하나 찾기
fn fs_lookup(dir: Node, name: &str) -> Option<Node> {
    match id_of(dir) {
        FileId::Ram(d) => vfs::ram(|r| r.lookup(d, name)).ok().map(|i| i as u64),
        FileId::Disk(s, d) => vfs::disk(s, |x| x.lookup(d, name)).ok().and_then(|i| node_of(FileId::Disk(s, i))),
        _ => None,
    }
}

fn fs_meta(n: Node) -> Result<Meta, SysError> {
    vfs::meta(id_of(n))
}

fn alive(n: Node) -> bool {
    fs_meta(n).is_ok_and(|m| m.nlink > 0)
}

fn fs_detach(dir: Node, name: &str) -> Result<(), SysError> {
    grab_for(dir);
    match id_of(dir) {
        FileId::Ram(d) => vfs::ram(|r| r.undo_detach(d, name)).map(|_| ()),
        FileId::Disk(s, d) => vfs::disk(s, |x| x.undo_detach(d, name)).map(|_| ()),
        _ => Err(SysError::Invalid),
    }
}

fn fs_attach(dir: Node, name: &str, child: Node) -> Result<(), SysError> {
    grab_for(dir);
    match (id_of(dir), id_of(child)) {
        (FileId::Ram(d), FileId::Ram(c)) => vfs::ram(|r| r.undo_attach(d, name, c)),
        (FileId::Disk(s, d), FileId::Disk(t, c)) if s == t => vfs::disk(s, |x| x.undo_attach(d, name, c)),
        _ => Err(SysError::CrossDevice),
    }
}

fn fs_names(dir: Node) -> Vec<String> {
    let list = match id_of(dir) {
        FileId::Ram(d) => vfs::ram(|r| r.readdir(d)),
        FileId::Disk(s, d) => vfs::disk(s, |x| x.readdir(d)),
        _ => return Vec::new(),
    };
    list.map(|l| l.into_iter().map(|e| e.name).collect()).unwrap_or_default()
}

fn fs_setattr(n: Node, a: &SetAttr) -> Result<(), SysError> {
    grab_for(n);
    match id_of(n) {
        FileId::Ram(i) => vfs::ram(|r| r.setattr(i, a)),
        FileId::Disk(s, i) => vfs::disk(s, |d| d.setattr(i, a)),
        _ => Ok(()),
    }
}

/// 이름이 없어진 보통 파일을 붙잡아 두는 데 드는 바이트
fn kept_bytes(n: Node, m: &Meta) -> u64 {
    match id_of(n) {
        _ if m.mode & S_IFMT != S_IFREG => 0,
        FileId::Disk(s, i) => vfs::disk(s, |d| d.undo_used(i)).unwrap_or(0),
        _ => m.size.next_multiple_of(4096),
    }
}

fn data_begin(n: Node) -> Result<Saved, SysError> {
    match id_of(n) {
        FileId::Ram(i) => vfs::ram(|r| {
            crate::shm::sync_back_in(r, i)?;
            r.undo_begin(i)
        })
        .map(Saved::Ram),
        FileId::Disk(s, i) => vfs::disk(s, |d| d.undo_begin(i)).map(|x| Saved::Disk(s, x)),
        _ => Err(SysError::Invalid),
    }
}

fn data_save(n: Node, saved: &mut Saved, off: u64, len: u64) -> Result<(), SysError> {
    match (id_of(n), saved) {
        (FileId::Ram(i), Saved::Ram(s)) => vfs::ram(|r| {
            crate::shm::sync_back_in(r, i)?;
            r.undo_save(i, s, off, len).map(|_| ())
        }),
        (FileId::Disk(slot, i), Saved::Disk(_, s)) => vfs::disk(slot, |d| d.undo_save(i, s, off, len)).map(|_| ()),
        _ => Err(SysError::Invalid),
    }
}

fn data_cut(n: Node, saved: &mut Saved, len: u64) -> Result<(), SysError> {
    match (id_of(n), saved) {
        (FileId::Ram(i), Saved::Ram(s)) => vfs::ram(|r| {
            crate::shm::sync_back_in(r, i)?;
            r.undo_save_cut(i, s, len).map(|_| ())
        }),
        (FileId::Disk(slot, i), Saved::Disk(_, s)) => vfs::disk(slot, |d| d.undo_save_cut(i, s, len)).map(|_| ()),
        _ => Err(SysError::Invalid),
    }
}

/// (51단계) 내용이 바뀌는 일이라, 쓰기처럼 "이미지 그대로" 표시와 커널이 기억하는 지문을 앞뒤로 지워요. 안 그러면 서명된
/// 내용일 때 기억한 지문이, 다시 하기(redo)로 들어온 서명 없는 내용에 붙어요.
fn data_swap(n: Node, saved: &mut Saved) -> Result<(), SysError> {
    grab_for(n);
    crate::signed::changed(id_of(n));
    let r = data_swap_inner(n, saved);
    crate::signed::changed(id_of(n));
    r
}

fn data_swap_inner(n: Node, saved: &mut Saved) -> Result<(), SysError> {
    match (id_of(n), saved) {
        (FileId::Ram(i), Saved::Ram(s)) => vfs::ram(|r| {
            r.not_image(i);
            crate::shm::sync_back_in(r, i)?;
            r.undo_swap(i, s)?;
            crate::shm::refresh_in(r, i);
            Ok(())
        }),
        (FileId::Disk(slot, i), Saved::Disk(_, s)) => vfs::disk(slot, |d| d.undo_swap(i, s)),
        _ => Err(SysError::Invalid),
    }
}

fn data_release(saved: Saved) {
    match saved {
        Saved::Ram(s) => {
            let _ = vfs::ram(|r| {
                r.undo_release(s);
                Ok(())
            });
        }
        Saved::Disk(slot, s) => {
            notes::grab(slot);
            let _ = vfs::disk(slot, |d| {
                d.undo_release(s);
                Ok(())
            });
        }
    }
}

/// 붙잡아 둔 아이노드를 놓아요(이름이 없으면 지워져요). 기록 락 안에서만 불러요.
fn node_close(n: Node) {
    grab_for(n);
    vfs::close_id(id_of(n));
}

// ---------------------------------------------------------------------------
// 명령 찾기와 치우기
// ---------------------------------------------------------------------------

/// 지금 살아 있는 프로세스가 붙어 있는 명령들
fn live_cmds() -> BTreeSet<u64> {
    let mut set = BTreeSet::new();
    scheduler::with_each(|t| {
        if let Some(h) = t.cred.undo.as_ref() {
            if !h.recorder {
                let c = h.cmd.load(Relaxed);
                if c != 0 {
                    set.insert(c);
                }
            }
        }
    });
    set
}

/// 기록하는 셸 자신이 하는 일(내장 명령)이 속할 묶음: 지금 치고 있는 줄
fn shell_group(s: &Session) -> u64 {
    s.epoch.load(Relaxed) << 1 | !s.tty.load(Relaxed) as u64
}

/// 손잡이가 이미 붙어 있는 명령(없으면 0). bind와 달리 새로 만들지 않아요.
fn bound(st: &State, h: &Handle) -> u64 {
    match h.cmd.load(Relaxed) {
        0 if h.recorder => st.groups.get(&(h.session.id, shell_group(&h.session))).copied().unwrap_or(0),
        c => c,
    }
}

/// 손잡이가 붙을 명령(없으면 새로)
fn bind(st: &mut State, h: &Arc<Handle>) -> u64 {
    let usable = |st: &State, id: u64| st.cmds.get(&id).is_some_and(|c| !c.undone);
    let c = h.cmd.load(Relaxed);
    if c != 0 && usable(st, c) {
        return c;
    }
    let s = &h.session;
    let group = if h.recorder {
        s.dirty.store(true, Relaxed);
        shell_group(s)
    } else {
        h.group.load(Relaxed)
    };
    let key = (s.id, group);
    let id = match st.groups.get(&key) {
        Some(&g) if usable(st, g) => g,
        _ => {
            sweep(st);
            let id = st.next;
            st.next += 1;
            let (pid, uid, name) = scheduler::with_current(|t| (t.tgid, t.cred.uid, t.name.clone()));
            st.cmds.insert(id, Cmd {
                id, boot: notes::boot(), session: s.clone(), pid, uid, time_ns: crate::clock::now_ns(), label: if h.recorder { format!("({})", name) } else { String::new() }, parts: 0,
                names: Kept::default(), nodes: Kept::default(), uids: Vec::new(), outside: Vec::new(), outside_more: 0, lost: None, undone: false, undone_seq: 0, born: st.next_undo,
                held: [0; STORES], rec_bytes: 0, seq: 0, moves_dirs: 0, later_moves: Vec::new(), hints: VecDeque::new(), opens: BTreeMap::new(),
                heads: [None; vfs::MAX_DISKS], touched: false, unkept: false, lost_on: 0, cut: false, open: true,
            });
            notes::OPEN.store(true, Relaxed);
            st.groups.insert(key, id);
            KEPT.store(st.cmds.len(), Relaxed);
            id
        }
    };
    if !h.recorder {
        h.cmd.store(id, Relaxed);
    }
    id
}

/// 끝났는데 바꾼 것이 없는 명령을 치우고, 너무 많으면 오래된 것부터 버려요.
fn sweep(st: &mut State) {
    let live = live_cmds();
    notes::close_ended(st, &live);
    let empty: Vec<u64> = st.cmds.values().filter(|c| !live.contains(&c.id) && !c.changed() && c.lost.is_none()).map(|c| c.id).collect();
    for id in empty {
        forget(st, id); // 쥐고 있던 것은 다음 `with`나 매초 도는 태스크가 치워요.
    }
    // 끝난 명령은 더 쓰지 않으니 "연 파일" 표가 필요 없어요(한도에 안 세는 메모리예요).
    for c in st.cmds.values_mut().filter(|c| !live.contains(&c.id)) {
        c.hints = VecDeque::new();
        c.opens = BTreeMap::new();
    }
    while st.cmds.len() > MAX_CMDS {
        let Some(old) = st.cmds.values().find(|c| !live.contains(&c.id) && (!c.session.strict || !c.session.by_root || c.lost.is_some())).map(|c| c.id) else { break };
        drop_old(st, old);
    }
    let cmds = &st.cmds;
    st.groups.retain(|_, id| cmds.contains_key(id));
    let sessions: BTreeSet<u64> = if st.ignore.len() > 8 { cmds.values().map(|c| c.session.id).collect() } else { BTreeSet::new() };
    if st.ignore.len() > 8 {
        let mut open = sessions;
        scheduler::with_each(|t| {
            if let Some(h) = t.cred.undo.as_ref() {
                open.insert(h.session.id);
            }
        });
        st.ignore.retain(|s, _| open.contains(s));
    }
}

/// (54단계) 아이노드 n이 되살릴 길 없이 지워졌어요(지운 명령을 포기했거나 버렸거나 기록 밖에서 지움). 다른 명령이 붙잡고 있으면:
/// 만든 명령에서는 처음부터 안 만든 것처럼 빼고, 고치기만 한 명령에게는(지운 사람과 같은 사용자면) 자리 값을 넘겨요. 안 그러면
/// 되돌릴 수도 없는 큰 파일이 아무 한도에도 안 걸린 채 디스크를 차지해요. 돌려주는 값: 자리 값을 넘겨받은 명령.
fn gone_for_good(st: &mut State, n: Node, bytes: u64, uid: u32) -> Option<u64> {
    let mut heir = None;
    for o in st.nodes.get(&n).cloned().unwrap_or_default().into_iter().rev() {
        let Some(mut h) = st.cmds.remove(&o) else { continue };
        if h.nodes.get(&n).is_some_and(|x| x.created) && !h.undone && !alive(n) {
            // 만들기 전에 없었고 지금도 없는 이름은 되돌릴 것이 없어요(이 파일의 이름만요. 다른 이름은 지운 명령을 되돌리면 돌아와요).
            let x = &h.nodes[&n];
            if let Some(d) = x.home {
                let key = (d, String::from(x.path.rsplit('/').next().unwrap_or("")));
                if h.names.get(&key).is_some_and(|x| x.before.is_none()) && fs_lookup(d, &key.1).is_none() {
                    unname(st, &mut h, d, &key.1);
                }
            }
            unknow(st, &mut h, n);
        } else if let Some(x) = h.nodes.get_mut(&n).filter(|x| heir.is_none() && x.unlinked == 0 && h.uid == uid) {
            x.unlinked = bytes;
            heir = Some(o);
            charge(st, &mut h, store_of(n), 0, bytes);
        }
        st.cmds.insert(o, h);
    }
    heir
}

/// 기록 칸들을 모두 놓아요. 색인은 여기서, 남긴 내용과 붙잡아 둔 아이노드는 나중에(clear_some) 조금씩 놓아요.
fn release(st: &mut State, c: &mut Cmd) {
    let id = c.id;
    notes::erase_heads(st, c); // 이제 이 명령은 껐다 켜도 안 살아나요. 나머지 쪽지는 천천히 지워요.
    let (names, slips) = c.names.drain();
    for (dir, name) in names.into_keys() {
        unindex_name(st, dir, &name, id, true);
    }
    for (k, s) in slips.into_iter().filter(|(k, _)| store_of(k.0) > 0) {
        st.late.push_back(Late::Note(store_of(k.0) as u8 - 1, s.at));
    }
    let (nodes, mut slips) = c.nodes.drain();
    for (n, r) in nodes {
        if let Some(s) = slips.remove(&n).filter(|_| store_of(n) > 0) {
            st.late.push_back(Late::Note(store_of(n) as u8 - 1, s.at));
        }
        unindex_node(st, n, id, true);
        if let Some(d) = r.data {
            st.late.push_back(Late::Data(Box::new(d)));
        }
        if r.unlinked > 0 {
            st.late.push_back(Late::Gone(n, r.unlinked, c.uid));
        }
        st.late.push_back(Late::Close(n));
    }
    LATE.store(st.late.len(), Relaxed);
    if c.moves_dirs != 0 {
        for o in st.cmds.values_mut() {
            if settle_who(&mut o.later_moves, id) {
                o.touch();
            }
        }
    }
    for s in 0..STORES {
        st.held[s] -= c.held[s];
        if c.session.pinned() {
            st.pinned[s] -= c.held[s];
        }
        c.held[s] = 0;
    }
    c.rec_bytes = 0;
    c.hints.clear();
    c.opens.clear();
}

/// 치울 것(State::late)의 수. 락 없이 "할 일이 없다"를 알려고요.
static LATE: AtomicUsize = AtomicUsize::new(0);

/// 버린 기록이 쥐고 있던 것을 1밀리초어치쯤 치워요. 남았으면 true.
fn clear_some(st: &mut State) -> bool {
    let start = crate::clock::now_ns();
    while let Some(x) = st.late.pop_front() {
        match x {
            Late::Data(d) => data_release(*d),
            Late::Close(n) => node_close(n),
            Late::Note(slot, at) => {
                notes::grab(slot);
                let _ = vfs::disk(slot, |d| d.note_del(at));
            }
            Late::Gone(n, bytes, uid) => {
                if let Some(h) = gone_for_good(st, n, bytes, uid) {
                    settle(st, h);
                }
            }
        }
        crate::smp::service_flush_here(); // 인터럽트를 끈 채라, 페이지 표를 고치고 우리를 기다리는 CPU에게 답해요.
        if crate::clock::now_ns().saturating_sub(start) > 1_000_000 {
            break;
        }
    }
    LATE.store(st.late.len(), Relaxed);
    st.late.len() > 0
}

/// 락을 쥔 채로 다 치워요: 디스크 자리가 당장 필요하거나 디스크를 내릴 때. 치운 것이 있으면 true.
fn clear_all(st: &mut State) -> bool {
    let any = st.late.len() > 0;
    while clear_some(st) {}
    any
}

/// clear_free로 치우고 있는 태스크 수. 그동안 clear_late는 돕지 않아요: 큰 커널 잠금을 쥔 채라서 모두가 기다리게 돼요.
static FREEING: AtomicUsize = AtomicUsize::new(0);

/// 락 밖에서 부르고, 조금씩 다 치워요. 조각 사이에 다른 CPU가 락을 잡을 틈을 줘요. 인터럽트는 안 열어요: 부른 쪽은 아직 하던 일이
/// 남아서(쓸 자리를 이미 정했거나 막 만든 파일을 열기 전) 다른 태스크로 바뀌면 안 돼요.
fn clear_late() {
    while FREEING.load(Relaxed) == 0 && LATE.load(Relaxed) > 0 && locked(clear_some) {
        give_way();
    }
}

/// STATE를 기다리는 CPU 수
static WANT: AtomicUsize = AtomicUsize::new(0);

/// STATE를 잡아요. 기다리는 동안 WANT에 세요.
fn hold() -> crate::lock::IrqLockGuard<'static, State> {
    WANT.fetch_add(1, Relaxed);
    let g = STATE.lock();
    WANT.fetch_sub(1, Relaxed);
    g
}

/// 락에 줄이 없어서, 놓자마자 다시 잡으면 기다리는 CPU가 내리 못 잡아요. 기다리던 쪽이 다 잡을 때까지(길어도 2밀리초) 비켜 줘요.
fn give_way() {
    let start = crate::clock::now_ns();
    while WANT.load(Relaxed) > 0 && crate::clock::now_ns().saturating_sub(start) < 2_000_000 {
        core::hint::spin_loop();
    }
}

/// `clear_late`와 같은데 조각 사이에 인터럽트를 받고 큰 커널 잠금도 놓아요. 할 일을 마친 곳(큰 기록을 버리게 한 지우기, `undo` 부탁)이
/// 불러요. 작은 파일 하나 지운 프로그램이 남의 일을 떠맡아 몇 초씩 멈추면 안 돼요.
pub fn clear_free() {
    if LATE.load(Relaxed) > 0 {
        FREEING.fetch_add(1, Relaxed);
        vfs::without_bkl(|| {
            while LATE.load(Relaxed) > 0 && locked(clear_some) {
                vfs::let_interrupts_in();
                give_way();
            }
        });
        FREEING.fetch_sub(1, Relaxed);
    }
}

/// 매초 도는 writeback 태스크가 불러요: 아무도 안 치우고 있는 나머지를 치워요. (55단계) 아직 안 적은 쪽지(명령의 이름)도 적어요.
pub fn clear_rest() {
    if notes::waiting() {
        vfs::without_bkl(|| locked(notes::idle));
    }
    if FREEING.load(Relaxed) == 0 {
        clear_free();
    }
}

/// 색인에서 빼요. for_good이면 이 명령을 다시 되돌릴 수 없으니, 다른 명령의 "나중에 바꾼 쪽"을 기록 밖으로 바꿔요.
fn unindex_name(st: &mut State, dir: Node, name: &str, id: u64, for_good: bool) {
    let key = (dir, hash(name));
    if let Some(v) = st.names.get_mut(&key) {
        v.retain(|&x| x != id);
        let others = v.clone();
        if others.is_empty() {
            st.names.remove(&key);
        }
        for o in others {
            if let Some(c) = st.cmds.get_mut(&o) {
                c.names.tweak(&(dir, String::from(name)), |r| if for_good { settle_who(&mut r.later, id) } else { cut(&mut r.later, id) });
            }
        }
    }
}

fn unindex_node(st: &mut State, n: Node, id: u64, for_good: bool) {
    if let Some(v) = st.nodes.get_mut(&n) {
        v.retain(|&x| x != id);
        let others = v.clone();
        if others.is_empty() {
            st.nodes.remove(&n);
        }
        for o in others {
            if let Some(c) = st.cmds.get_mut(&o) {
                c.nodes.tweak_late(&n, |r| if for_good { settle_who(&mut r.later_times, id) } else { cut(&mut r.later_times, id) });
                c.nodes.tweak(&n, |r| {
                    let mut hit = false;
                    for v in [&mut r.later_data, &mut r.later_attr, &mut r.gone_by] {
                        hit |= if for_good { settle_who(v, id) } else { cut(v, id) };
                    }
                    hit
                });
            }
        }
    }
}

/// 명령을 통째로 잊어요.
fn forget(st: &mut State, id: u64) {
    if let Some(mut c) = st.cmds.remove(&id) {
        release(st, &mut c);
        KEPT.store(st.cmds.len(), Relaxed);
    }
}

/// 자리가 모자라서 오래된 명령을 버려요(감사 기록에 남아요).
fn drop_old(st: &mut State, id: u64) {
    let Some(c) = st.cmds.get(&id) else { return };
    // (55단계) 더 오래된 명령이 남아 있으면 이름과 까닭은 남겨요. 통째로 잊으면 `undo`가 이것을 건너뛰고 엉뚱한 옛 명령을
    // 되돌려요(큰 rm을 되돌리려다 그 전에 고친 편지가 옛것으로 돌아갔어요).
    let same = |o: &Cmd| o.session.id == c.session.id || o.uid == c.uid;
    let gap = c.lost.is_none() && c.changed() && !c.undone && st.cmds.range(..id).any(|(_, o)| same(o) && !o.undone && o.lost.is_none() && o.changed());
    let mut f = format!(",\"cmds\":[{}]", id);
    crate::audit::field(&mut f, "what", &c.what());
    st.notes.push(("drop", f, 0));
    if gap {
        st.dropped += 1;
        lose(st, id, DROPPED);
        return;
    }
    if st.gone.len() >= 64 {
        st.gone.pop_front();
    }
    let label = c.what().into_owned();
    st.gone.push_back((id, label));
    st.dropped += 1;
    forget(st, id);
}

/// 이 명령은 이제 되돌릴 수 없어요(너무 큼, 디스크를 내림). 이름과 까닭만 남겨요.
fn lose(st: &mut State, id: u64, why: &'static str) {
    let Some(mut c) = st.cmds.remove(&id) else { return };
    c.label = c.what().into_owned(); // 칸을 놓으면 "처음 바꾼 것"을 알 수 없어요.
    if why != UNMOUNTED {
        // (55단계) 바꾼 디스크마다 "이 명령은 못 되돌려요"를 남겨요. 안 그러면 다시 켠 뒤 `undo to`가 말없이 건너뛰어요.
        c.lost_on = c.names.keys().map(|k| store_of(k.0)).chain(c.nodes.iter().filter(|(_, r)| r.data.is_some() || r.explicit).map(|(&n, _)| store_of(n))).fold(0, |m, s| m | 1 << s);
    }
    release(st, &mut c);
    if c.lost.is_none() {
        c.lost = Some(why);
        c.touch();
        if why != DROPPED {
            let mut f = format!(",\"cmds\":[{}]", id);
            crate::audit::field(&mut f, "what", &c.what());
            crate::audit::field(&mut f, "why", why);
            st.notes.push(("lost", f, 0));
        }
        if !c.session.sealed && why != UNMOUNTED && why != DROPPED {
            let what = if c.undone { "redone" } else { "undone" }; // 방금 되돌린 명령이면 다시 하는 것만 안 돼요.
            st.tell.push(format!("undo: command {} ({}) can NOT be {}: {}\r\n", id, esc(&c.what()), what, why));
        }
    }
    st.cmds.insert(id, c);
}

/// 이 곳의 한도(바이트)
fn limit(st: &mut State, store: usize) -> u64 {
    if store == 0 {
        if st.limit_ram == 0 {
            st.limit_ram = (crate::memory::frame_stats().1 / 8).clamp(4 << 20, 256 << 20);
        }
        return st.limit_ram;
    }
    let total = vfs::disk(store as u8 - 1, |d| d.stats()).map(|s| s.total_blocks as u64 * 4096).unwrap_or(0);
    total / 100 * st.limit_disk
}

/// 자리가 모자랄 때 버려도 되는 명령인가요: 끝났고, 내 세션이거나 끝난 세션이거나 봉하지 않은 세션.
/// strict 세션의 기록은 아무도 못 밀어내요. 보통 사용자가 봉한 기록은 돌고 있어도 자리가 없으면 밀려나요(root의 기록이 먼저예요).
fn evictable(c: &Cmd, me: u64, session: Option<u64>, live: &BTreeSet<u64>, store: usize) -> bool {
    c.id != me && c.held[store] > 0 && !c.session.strict && !live.contains(&c.id)
        && (Some(c.session.id) == session || c.session.live.load(Relaxed) == 0 || !c.session.sealed || !c.session.by_root)
}

/// 버릴 것 하나: 내 세션 → 끝난 세션 → 봉하지 않은 세션 순서로 가장 오래된 것
/// 보통 사용자(uid)면 자기 것을 먼저 버리고, 남의 것은 others일 때만 버려요.
/// worth면 메모리를 비우려는 것이라, 버려도 얼마 안 나오는 것(small)은 안 골라요.
fn victim(st: &State, me: u64, session: Option<u64>, live: &BTreeSet<u64>, store: usize, uid: u32, others: bool, worth: bool) -> Option<u64> {
    let ok = |c: &&Cmd| evictable(c, me, session, live, store) && (uid == 0 || others || c.uid == uid) && !(worth && small(c, store));
    st.cmds
        .values()
        .filter(ok)
        .find(|c| Some(c.session.id) == session && (uid == 0 || c.uid == uid))
        .or_else(|| st.cmds.values().filter(ok).find(|c| uid != 0 && c.uid == uid))
        .or_else(|| st.cmds.values().filter(ok).find(|c| c.session.live.load(Relaxed) == 0))
        .or_else(|| st.cmds.values().find(ok))
        .map(|c| c.id)
}

/// (55단계) 디스크에 남긴 기록은 메모리에 이름과 번호만 있어서 버려도 메모리가 얼마 안 나오고, 껐다 켜도 남는다고 약속한 것이에요.
/// 큰 프로그램 하나나 꽉 찬 /tmp 때문에 모두 사라지면 안 되니, 메모리의 128분의 1을 넘게 쥔 것만 메모리를 비우려고 버려요.
fn small(c: &Cmd, store: usize) -> bool {
    store == 0 && c.heads.iter().any(|h| h.is_some()) && c.held[0] <= crate::memory::frame_stats().1 / 128
}

/// store에 need바이트를 더 둘 자리를 만들어요(옛 기록을 버려서라도). 다 버려도 모자라면 아무것도 안 버리고 false.
fn make_room(st: &mut State, me: u64, store: usize, need: u64, pinned: bool) -> bool {
    let max = limit(st, store);
    // 보통 사용자의 strict 기록은 못 밀어내니까, 모두 합쳐 한도의 4분의 1까지만 줘요. 안 그러면 한 사람이 자리를 다 차지해서
    // 아무도(root도) 기록을 못 남겨요.
    if pinned && st.pinned[store] + need > max / 4 {
        return false;
    }
    if st.held[store] + need <= max {
        return true;
    }
    let live = live_cmds();
    let session = st.cmds.get(&me).map(|c| c.session.id);
    // 보통 사용자는 자기 기록이 한도의 4분의 1을 안 넘을 때만 남의 기록을 밀어낼 수 있어요. 안 그러면 큰 파일 몇 개를
    // 지웠다 만드는 것만으로 다른 사람(root)의 되돌리기를 없앨 수 있어요.
    let uid = st.cmds.get(&me).map(|c| c.uid).unwrap_or_else(|| if me == u64::MAX { 0 } else { vfs::cred().uid });
    let held = |mine: bool, gone: bool| -> u64 {
        st.cmds.values().filter(|c| (c.uid == uid) == mine && (!gone || evictable(c, me, session, &live, store))).map(|c| c.held[store]).sum()
    };
    let (own, own_can) = (held(true, false), held(true, true));
    let share = uid == 0 || own - own_can + need <= max / 4;
    let can = own_can + if share { held(false, true) } else { 0 };
    if st.held[store] - can.min(st.held[store]) + need > max {
        return false;
    }
    while st.held[store] + need > max {
        match victim(st, me, session, &live, store, uid, share, false) {
            Some(v) => drop_old(st, v),
            None => return false,
        }
    }
    true
}

/// 명령이 쥔 양이 바뀌었어요.
fn charge(st: &mut State, c: &mut Cmd, store: usize, old: u64, new: u64) {
    let now = (c.held[store] + new).saturating_sub(old);
    let (up, down) = (now.saturating_sub(c.held[store]), c.held[store].saturating_sub(now));
    c.held[store] = now;
    st.held[store] = st.held[store] + up - down;
    if c.session.pinned() {
        st.pinned[store] = st.pinned[store] + up - down;
    }
}

/// 한도를 넘었으면 옛 기록을 버리고, 이 명령 혼자서도 너무 크면 이 명령을 포기해요.
fn settle(st: &mut State, id: u64) {
    for store in 0..STORES {
        let Some(held) = st.cmds.get(&id).filter(|c| c.held[store] > 0 && !c.session.strict).map(|c| c.held[store]) else { continue };
        // 명령 하나가 한도의 8분의 7을 넘으면 그 명령만 포기해요. 안 그러면 큰 것 하나가 옛 기록을 다 밀어내고 자기도 못 남아요.
        let max = limit(st, store);
        if held > max - max / 8 || !make_room(st, id, store, 0, false) {
            lose(st, id, TOO_BIG);
            return;
        }
    }
}

/// 락을 놓은 뒤: 모아 둔 감사 기록을 적어요.
fn flush(notes: Vec<(&'static str, String, i64)>) {
    for (op, fields, ret) in notes {
        crate::audit::undo(op, &fields, ret);
    }
}

/// `with` 안에서 도는 CPU(+1). 그 안에서 부른 vfs·정책 함수가 다시 여기로 오면(경로 풀기, 막았다는 기록) 락을 또 잡지 않게 해요.
static HOLDER: AtomicUsize = AtomicUsize::new(0);

fn inside() -> bool {
    HOLDER.load(Relaxed) == crate::smp::cpu_id() + 1
}

/// 락을 잡고 f를 한 뒤, 락 밖에서 버린 기록을 치우고 감사 기록을 적어요.
fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let (r, more) = locked(|st| {
        let had = st.late.len();
        let r = f(st);
        (r, st.late.len() > had)
    });
    if more {
        clear_late();
    }
    r
}

fn locked<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let (r, notes, tell) = {
        let mut st = hold();
        HOLDER.store(crate::smp::cpu_id() + 1, Relaxed);
        let r = f(&mut st);
        notes::save(&mut st); // (55단계)
        notes::let_go();
        HOLDER.store(0, Relaxed);
        (r, core::mem::take(&mut st.notes), core::mem::take(&mut st.tell))
    };
    if !tell.is_empty() {
        let (ctty, pgid) = scheduler::with_current(|t| (t.ctty.clone(), t.pgid));
        for line in &tell {
            match &ctty {
                Some(t) => t.write(line.as_bytes()),
                // 콘솔은 제어 터미널을 따로 적지 않아요. 앞쪽 작업일 때만 말해요(뒤에서 도는 서비스는 조용히).
                None if scheduler::foreground() == pgid => crate::tty::write(line.as_bytes()),
                None => {}
            }
        }
    }
    if !notes.is_empty() {
        flush(notes);
    }
    r
}

// ---------------------------------------------------------------------------
// 적기: vfs가 바꾸기 앞뒤에 불러요
// ---------------------------------------------------------------------------

/// 경로를 풀었어요(vfs::walk). 열린 번호로 쓸 때 어느 파일인지 말해 주려고 최근 것만 기억해요.
pub fn walked(h: &Arc<Handle>, path: &str, id: FileId) {
    let Some(n) = node_of(id) else { return };
    if inside() {
        return;
    }
    let mut st = hold();
    if is_history(&st, h, path) {
        st.ignore.entry(h.session.id).or_default().add(n);
    }
    let c = bind(&mut st, h);
    if let Some(c) = st.cmds.get_mut(&c) {
        if c.nodes.contains_key(&n) || c.hints.back().is_some_and(|(m, _)| *m == n) {
            return;
        }
        if c.hints.len() >= 64 {
            c.hints.pop_front();
        }
        c.hints.push_back((n, String::from(path)));
    }
}

/// 쓰기로 열었어요: 경로를 기억하고, "이 명령이 직접 연 파일"로 적어요.
pub fn opened(id: FileId, path: &str) {
    let (Some(h), Some(n)) = (current(), node_of(id)) else { return };
    let real = if h.recorder { real(path) } else { String::new() };
    let mut st = hold();
    if h.recorder {
        st.fds.retain(|(s, m, _)| (*s, *m) != (h.session.id, n));
        if st.fds.len() >= 128 {
            st.fds.pop_front();
        }
        st.fds.push_back((h.session.id, n, real));
    }
    let id = bind(&mut st, &h);
    if let Some(c) = st.cmds.get_mut(&id) {
        if let Some(r) = c.nodes.quiet(&n) {
            if core::mem::replace(&mut r.inherited, false) {
                c.nodes.touch(&n);
            }
        } else if c.lost.is_none() && c.opens.len() < 4096 {
            c.opens.insert(n, String::from(path));
        }
    }
}

/// 이 셸이 스스로 적는 기록 파일인가요? `ignore`로 알려 준 것, 또는 봉하지 않은 기록 셸 자신이 쓰는 .bash_history·.ash_history
fn is_history(st: &State, h: &Handle, path: &str) -> bool {
    st.ignore.get(&h.session.id).is_some_and(|ig| ignored_path(&ig.paths, path))
        || h.recorder && !h.session.sealed && path.rsplit('/').next().is_some_and(|n| n.starts_with(".bash_history") || n.starts_with(".ash_history"))
}

/// 셸의 기록 파일(.ash_history)과 그 곁의 임시 파일
fn ignored_path(list: &[String], path: &str) -> bool {
    list.iter().any(|p| path == p || (path.len() > p.len() + 1 && path.starts_with(p.as_str()) && matches!(path.as_bytes()[p.len()], b'-' | b'.')))
}

/// 아이노드를 기록에 넣어요(처음이면 붙잡고, 지금 권한·시각을 적어요).
fn know(st: &mut State, c: &mut Cmd, n: Node, path: impl FnOnce(&Cmd) -> String, created: bool) {
    if c.nodes.contains_key(&n) {
        return;
    }
    let meta = fs_meta(n).ok();
    let path = path(c);
    vfs::opened(id_of(n));
    let cost = REC_COST + path.len() as u64;
    c.seq += 1;
    c.nodes.insert(n, NodeRec {
        path, seq: c.seq, created, is_dir: meta.is_some_and(|m| m.is_dir()), attr: if created { None } else { meta }, explicit: false, inherited: false, data: None, data_held: 0, xattr: None, xattr_cost: 0,
        unlinked: 0, home: None, later_data: Vec::new(), later_attr: Vec::new(), later_times: Vec::new(), gone_by: Vec::new(),
    });
    c.rec_bytes += cost;
    charge(st, c, 0, 0, cost);
    // 시각은 누가 건드리든 바뀌니, 이 아이노드를 아는 다른 명령에게 알려요(되돌릴 때 이 표시를 거꾸로 뒤집어요).
    let others = st.nodes.entry(n).or_default();
    let list = others.clone();
    others.push(c.id);
    for o in list {
        if let Some(x) = st.cmds.get_mut(&o) {
            x.nodes.tweak_late(&n, |x| add(&mut x.later_times, c.id));
        }
    }
}

/// 되돌리거나 다시 하는 길에 비로소 알게 된 아이노드(하드 링크)예요. know처럼 "방금 바꿨다"고 적으면, 이 명령보다
/// 나중 것에는 거꾸로 된 표시가 남아요(나중 것을 다시 할 때 시각이 안 돌아왔어요). 처음부터 알고 있었을 때와 같게 맞춰요:
/// 나중 명령은 지금 되어 있으면, 먼저 한 명령은 그 뒤에 되돌려졌으면 "나중에 바꾼 쪽"이에요.
fn know_late(st: &mut State, c: &mut Cmd, n: Node, path: &str) {
    if c.nodes.contains_key(&n) {
        return;
    }
    let others = st.nodes.get(&n).cloned().unwrap_or_default();
    know(st, c, n, |_| String::from(path), false);
    fn touched_after(a: &Cmd, b: &Cmd) -> bool {
        if a.id > b.id { !a.undone } else { a.undone && a.undone_seq >= b.born }
    }
    for o in others {
        let Some(x) = st.cmds.get_mut(&o) else { continue };
        if touched_after(x, c) {
            if let Some(r) = c.nodes.get_mut(&n) {
                add(&mut r.later_times, o);
            }
        }
        if !touched_after(c, x) {
            if let Some(r) = x.nodes.get_mut(&n) {
                r.later_times.retain(|&w| w != c.id);
            }
        }
    }
}

/// 아이노드 하나를 기록에서 빼요(만들었다가 스스로 지운 임시 파일).
fn unknow(st: &mut State, c: &mut Cmd, n: Node) {
    let Some(r) = c.nodes.remove(&n) else { return };
    unindex_node(st, n, c.id, false);
    let cost = REC_COST + r.path.len() as u64 + r.xattr_cost;
    c.rec_bytes = c.rec_bytes.saturating_sub(cost);
    charge(st, c, 0, cost, 0);
    charge(st, c, store_of(n), r.unlinked + r.data_held, 0);
    grab_for(n);
    if let Some(d) = r.data {
        data_release(d);
    }
    // 지운 디렉터리 안의 이름들도 함께(디렉터리가 사라지니 가리킬 곳이 없어요)
    if r.is_dir {
        let inside: Vec<String> = c.names.range((n, String::new())..).take_while(|((d, _), _)| *d == n).map(|((_, s), _)| s.clone()).collect();
        for name in inside {
            unname(st, c, n, &name);
        }
    }
    node_close(n);
}

fn unname(st: &mut State, c: &mut Cmd, dir: Node, name: &str) {
    if c.names.remove(&(dir, String::from(name))).is_some() {
        unindex_name(st, dir, name, c.id, false);
        let cost = REC_COST + name.len() as u64;
        c.rec_bytes = c.rec_bytes.saturating_sub(cost);
        charge(st, c, 0, cost, 0);
    }
}

/// 이름 하나를 바꾸는 일(만들기, 지우기, 옮기기의 한쪽)의 앞뒤를 잇는 표
pub struct Naming {
    active: bool,
    who: u64,
    dir: Node,
    name: String,
    path: String,
    victim: Option<Node>,
    victim_meta: Option<Meta>,
    /// 0이 아니면 이 세션의 셸 기록 파일이에요. 새로 만든 파일도 빼 둘 번호에 넣어야 해요.
    ignored: u64,
    /// (55단계) 이름을 바꾸는 일과 그 쪽지가 저널 기록 하나로 들어가게 묶어 둔 디스크
    held: Option<u8>,
    /// 시작할 때 옛 기록을 버려서 치울 것이 생겼나요
    more: bool,
}

/// 이름을 바꾸기 전에 불러요. strict인데 남길 자리가 없으면 ENOSPC.
pub fn naming(dir: FileId, name: &str, path: &str) -> Result<Naming, SysError> {
    let mut u = Naming { active: false, who: OUTSIDE, dir: 0, name: String::new(), path: String::new(), victim: None, victim_meta: None, ignored: 0, held: None, more: false };
    let h = current();
    if h.is_none() && KEPT.load(Relaxed) == 0 {
        return Ok(u);
    }
    let Some(d) = node_of(dir) else { return Ok(u) };
    let victim = fs_lookup(d, name);
    let meta = victim.and_then(|v| fs_meta(v).ok());
    u.active = true;
    u.dir = d;
    u.name = String::from(name);
    u.path = String::from(path);
    u.victim = victim;
    u.victim_meta = meta;
    if let FileId::Disk(s, _) = dir {
        u.held = notes::hold_disk(s).ok().map(|_| s);
    }
    if let Some(h) = h {
        locked(|st| -> Result<(), SysError> {
            if is_history(st, &h, path) {
                u.ignored = h.session.id;
                return Ok(()); // 셸이 스스로 적는 기록 파일: 기록 밖이 한 일로 쳐요.
            }
            let id = bind(st, &h);
            u.who = id;
            if st.cmds[&id].lost.is_some() {
                return Ok(());
            }
            if h.session.strict {
                let pinned = h.session.pinned();
                let gone = victim.zip(meta).filter(|(_, m)| m.nlink == 1).map(|(v, m)| kept_bytes(v, &m)).unwrap_or(0);
                let mine = victim.is_some_and(|v| st.cmds[&id].nodes.get(&v).is_some_and(|r| r.created));
                let store = store_of(d);
                if !make_room(st, id, 0, 2 * REC_COST + 512, pinned) || (gone > 0 && !mine && !make_room(st, id, store, gone, pinned)) {
                    st.refused += 1;
                    let mut f = format!(",\"cmds\":[{}]", id);
                    crate::audit::field(&mut f, "what", path);
                    st.notes.push(("full", f, -28));
                    return Err(SysError::NoSpace);
                }
            }
            // 디렉터리의 시각은 바뀌기 전에 적어 둬야 해요.
            let mut c = st.cmds.remove(&id).unwrap();
            know(st, &mut c, d, |_| canon_parent(path), false);
            st.cmds.insert(id, c);
            Ok(())
        })?;
        u.more = LATE.load(Relaxed) > 0;
    }
    if let Some(v) = victim {
        vfs::opened(id_of(v)); // 지운 뒤에도 잠깐 볼 수 있게
    }
    if let Some(s) = u.held {
        notes::whole(s, true); // 여기부터 쪽지를 적을 때까지가 한 덩어리예요.
    }
    Ok(u)
}

/// 이 프로세스가 준 경로를 진짜 루트에서 본 경로로(43단계: chroot 안의 프로그램이 고친 파일도 밖에서 알아볼 수 있게)
fn real(path: &str) -> String {
    vfs::real_path(&vfs::canonical(path).unwrap_or_else(|_| String::from(path)))
}

/// path가 있는 디렉터리의 진짜 경로
fn canon_parent(path: &str) -> String {
    let t = path.trim_end_matches('/');
    let p = match t.rfind('/') {
        Some(0) | None => "/",
        Some(i) => &t[..i],
    };
    real(p)
}

fn join(dir: &str, name: &str) -> String {
    if dir == "/" { format!("/{}", name) } else { format!("{}/{}", dir, name) }
}

/// recorder가 스스로 파일을 만들거나 비웠어요(곧 fork해서 그 파일을 자식의 출력으로 줄지도 몰라요).
fn made(n: Node) {
    if let Some(h) = current().filter(|h| h.recorder) {
        h.session.made.store(n + 1, Relaxed);
    }
}

/// 잠깐 붙잡아 둔 아이노드는 어떤 길로 끝나도 놓아요(rename의 두 번째 이름이 ENOSPC면 done 없이 버려져요).
impl Drop for Naming {
    fn drop(&mut self) {
        if let Some(v) = self.victim {
            vfs::close_id(id_of(v));
        }
        if let Some(s) = self.held {
            notes::free_disk(s);
        }
    }
}

impl Naming {
    /// 이름을 바꾸는 일이 끝났어요. created면 새 아이노드를 만든 거예요.
    /// 돌려주는 값: 이 일로 큰 기록을 버려서 치울 것이 생겼나요(부른 쪽이 마지막에 clear_free를 불러요. 이름이 남는 일이면 여기서 치워요).
    pub fn done(self, ok: bool, created: bool) -> bool {
        if !self.active {
            return false;
        }
        let mut more = self.more;
        let now = if ok { fs_lookup(self.dir, &self.name) } else { self.victim };
        if ok && now != self.victim {
            more |= locked(|st| {
                let had = st.late.len();
                // 이름이 바뀐 옛 아이노드는 번호가 다시 쓰일 수 있으니 "빼 둘 파일"에서 꺼내요.
                for ig in st.ignore.values_mut() {
                    ig.nodes.retain(|&m| Some(m) != self.victim);
                }
                if let (Some(n), true) = (now, self.ignored != 0) {
                    st.ignore.entry(self.ignored).or_default().add(n);
                }
                self.record(st, now, created);
                st.late.len() > had
            });
            if let (true, Some(n)) = (created, now) {
                made(n);
            }
        }
        drop(self); // 묶은 것을 먼저 풀어요. 치우는 일은 길 수 있어요.
        if more && now.is_some() {
            clear_late();
        }
        more
    }

    fn record(&self, st: &mut State, now: Option<Node>, created: bool) {
        let (dir, name, who) = (self.dir, self.name.as_str(), self.who);
        let gone = self.victim.filter(|&v| !alive(v));
        // 1. 이 이름을 적어 둔 다른 명령에게 알려요.
        for o in st.names.get(&(dir, hash(name))).cloned().unwrap_or_default() {
            if o != who {
                if let Some(c) = st.cmds.get_mut(&o) {
                    c.names.tweak(&(dir, String::from(name)), |r| add(&mut r.later, who));
                }
            }
        }
        for o in st.nodes.get(&dir).cloned().unwrap_or_default() {
            if o != who {
                if let Some(c) = st.cmds.get_mut(&o) {
                    c.nodes.tweak_late(&dir, |r| add(&mut r.later_times, who));
                }
            }
        }
        if let Some(v) = gone {
            for o in st.nodes.get(&v).cloned().unwrap_or_default() {
                if o != who {
                    if let Some(c) = st.cmds.get_mut(&o) {
                        c.nodes.tweak(&v, |r| add(&mut r.gone_by, who));
                    }
                }
            }
        }
        if who == OUTSIDE || st.cmds.get(&who).is_some_and(|c| c.lost.is_some()) {
            if let (Some(v), Some(m)) = (gone, self.victim_meta) {
                if let Some(h) = gone_for_good(st, v, kept_bytes(v, &m), vfs::cred().uid) {
                    settle(st, h);
                }
            }
            return;
        }
        // 2. 내 기록
        let Some(mut c) = st.cmds.remove(&who) else { return };
        if c.lost.is_none() {
            let euid = vfs::cred().euid;
            if !c.uids.contains(&euid) {
                c.uids.push(euid);
                c.touch();
            }
            let key = (dir, String::from(name));
            match c.names.get(&key).map(|r| r.before) {
                Some(b) if b == now => unname(st, &mut c, dir, name), // 처음으로 돌아왔어요.
                Some(_) => {}
                None => {
                    if let Some(v) = self.victim {
                        if !c.nodes.contains_key(&v) {
                            know(st, &mut c, v, |c| join(&c.nodes[&dir].path, name), false);
                            c.nodes.get_mut(&v).unwrap().attr = self.victim_meta; // 이름을 바꾸기 전의 것으로
                        }
                    }
                    c.seq += 1;
                    let cost = REC_COST + name.len() as u64;
                    c.names.insert(key, NameRec { before: self.victim, seq: c.seq, later: Vec::new() });
                    c.rec_bytes += cost;
                    charge(st, &mut c, 0, 0, cost);
                    add(st.names.entry((dir, hash(name))).or_default(), who);
                }
            }
            if let Some(n) = now {
                if created {
                    know(st, &mut c, n, |c| join(&c.nodes[&dir].path, name), true);
                    if let Some(r) = c.nodes.get_mut(&n).filter(|r| r.created) {
                        r.home.get_or_insert(dir);
                    }
                } else if let Some(r) = c.nodes.get_mut(&n) {
                    // 옮겨 왔거나 다시 이름이 생겼어요.
                    let old = core::mem::take(&mut r.unlinked);
                    charge(st, &mut c, store_of(n), old, 0);
                }
            }
            if let Some(v) = gone {
                if c.nodes.get(&v).is_some_and(|r| r.created) {
                    unknow(st, &mut c, v);
                } else if let (Some(r), Some(m)) = (c.nodes.get_mut(&v), self.victim_meta) {
                    if m.mode & S_IFMT == S_IFREG {
                        let old = core::mem::replace(&mut r.unlinked, kept_bytes(v, &m));
                        let new = r.unlinked;
                        charge(st, &mut c, store_of(v), old, new);
                    }
                }
            }
        }
        st.cmds.insert(who, c);
        settle(st, who);
    }
}

/// 디렉터리가 다른 폴더로 옮겨졌어요. 디렉터리를 옮긴 적 있는 다른 명령은 이제 함부로 되돌리면 고리가 생길 수 있어요.
pub fn dir_moved(u: &Naming) {
    if !u.active {
        return;
    }
    let mut st = hold();
    let bit = 1u16 << store_of(u.dir);
    for c in st.cmds.values_mut() {
        if c.id == u.who {
            c.moves_dirs |= bit;
            c.touch();
        } else if c.moves_dirs & bit != 0 && add(&mut c.later_moves, u.who) {
            c.touch();
        }
    }
}

/// 내용을 바꾸기 전에 할 일
#[derive(Clone, Copy, PartialEq)]
enum Touch {
    Write(u64, u64),
    Cut(u64),
}

/// [off, off+len)에 쓰기 전에 불러요.
pub fn before_write(id: FileId, off: usize, len: usize) -> Result<(), SysError> {
    if len == 0 {
        return Ok(());
    }
    before_data(id, Touch::Write(off as u64, len as u64))
}

/// 크기를 len으로 바꾸기 전에 불러요.
pub fn before_resize(id: FileId, len: u64) -> Result<(), SysError> {
    if let (0, Some(n)) = (len, node_of(id)) {
        made(n);
    }
    before_data(id, Touch::Cut(len))
}

/// 쓰기 가능한 MAP_SHARED로 붙이기 전에: 메모리로 쓰는 것은 안 보이니까 파일 전체를 남겨 둬요.
pub fn before_map(id: FileId) -> Result<(), SysError> {
    if current().is_none() && KEPT.load(Relaxed) == 0 {
        return Ok(());
    }
    let size = vfs::meta(id).map(|m| m.size).unwrap_or(0);
    before_data(id, Touch::Write(0, size.max(1)))
}

fn before_data(id: FileId, what: Touch) -> Result<(), SysError> {
    let h = current();
    if h.is_none() && KEPT.load(Relaxed) == 0 {
        return Ok(());
    }
    let Some(n) = node_of(id) else { return Ok(()) };
    with(|st| {
        let mut who = OUTSIDE;
        if let Some(h) = &h {
            if !st.ignore.get(&h.session.id).is_some_and(|ig| ig.nodes.contains(&n)) {
                who = bind(st, h);
            }
        }
        for o in st.nodes.get(&n).cloned().unwrap_or_default() {
            if o != who {
                if let Some(c) = st.cmds.get_mut(&o) {
                    c.nodes.tweak_late(&n, |r| add(&mut r.later_times, who));
                    c.nodes.tweak(&n, |r| (r.data.is_some() || r.created) && add(&mut r.later_data, who));
                }
            }
        }
        if who == OUTSIDE || st.cmds[&who].lost.is_some() {
            return Ok(());
        }
        let strict = st.cmds[&who].session.strict;
        let mut c = st.cmds.remove(&who).unwrap();
        let mut r = keep_data(st, &mut c, n, what);
        // 자리가 없으면 옛 기록을 버리며 다시 해 봐요.
        let store = store_of(n);
        while r == Err(SysError::NoSpace) && !strict {
            if !clear_all(st) {
                let live = live_cmds();
                let Some(v) = victim(st, who, Some(c.session.id), &live, store, c.uid, c.uid == 0, true) else { break };
                drop_old(st, v);
                clear_all(st);
            }
            r = keep_data(st, &mut c, n, what);
        }
        st.cmds.insert(who, c);
        match r {
            Ok(()) => {
                settle(st, who);
                Ok(())
            }
            Err(e) if strict => {
                st.refused += 1;
                let f = format!(",\"cmds\":[{}],\"what\":\"write\"", who);
                st.notes.push(("full", f, -(e as i64)));
                Err(e)
            }
            Err(_) => {
                lose(st, who, NO_ROOM);
                Ok(())
            }
        }
    })
}

/// 덮이거나 잘릴 내용을 이 명령의 기록에 남겨요.
fn keep_data(st: &mut State, c: &mut Cmd, n: Node, what: Touch) -> Result<(), SysError> {
    let m = fs_meta(n)?;
    if m.mode & S_IFMT != S_IFREG {
        return Ok(());
    }
    if !c.nodes.contains_key(&n) {
        if m.nlink == 0 {
            return Ok(()); // 이름 없는 파일(memfd, 지운 임시 파일)은 닫으면 사라져요.
        }
        let inherited = !c.opens.contains_key(&n) && !c.hints.iter().any(|(m, _)| *m == n);
        let path = hint(&st.fds, c, n);
        know(st, c, n, |_| path, false);
        c.nodes.get_mut(&n).unwrap().inherited = inherited;
    }
    let euid = vfs::cred().euid;
    if !c.uids.contains(&euid) {
        c.uids.push(euid);
        c.touch();
    }
    let (strict, id, store) = (c.session.strict, c.id, store_of(n));
    let r = c.nodes.quiet(&n).unwrap();
    if r.created {
        return Ok(());
    }
    if r.data.is_none() {
        r.data = Some(data_begin(n)?);
        c.nodes.touch(&n);
        grab_for(n); // (55단계) 옛 내용과 쪽지를 저널 기록 하나로
    }
    let mut saved = c.nodes.quiet(&n).unwrap().data.take().unwrap();
    let rev = saved.rev();
    if strict {
        // 넉넉히 잡아서 먼저 자리를 봐요(덮는 만큼, 자르는 만큼).
        let need = match what {
            Touch::Write(off, len) => (off + len).min(m.size).saturating_sub(off).next_multiple_of(4096) + 4096 * (off < m.size) as u64,
            Touch::Cut(len) => m.size.saturating_sub(len).next_multiple_of(4096),
        };
        // 이 명령은 지금 목록에서 빠져 있어서 버려질 걱정이 없어요.
        if need > 0 && !make_room(st, id, store, need, c.session.pinned()) {
            c.nodes.quiet(&n).unwrap().data = Some(saved);
            return Err(SysError::NoSpace);
        }
        clear_all(st);
    }
    let res = match what {
        Touch::Write(off, len) => data_save(n, &mut saved, off, len),
        Touch::Cut(len) if len < m.size => data_cut(n, &mut saved, len),
        Touch::Cut(_) => Ok(()),
    };
    let held = saved.held();
    if saved.rev() != rev {
        c.nodes.touch(&n);
    }
    let r = c.nodes.quiet(&n).unwrap();
    r.data = Some(saved);
    let old = core::mem::replace(&mut r.data_held, held);
    charge(st, c, store, old, held);
    res
}

/// 이 명령이 최근에 푼 경로 가운데 n을 가리키던 것
fn hint(fds: &VecDeque<(u64, Node, String)>, c: &Cmd, n: Node) -> String {
    if let Some(p) = c.opens.get(&n) {
        return real(p);
    }
    match c.hints.iter().rev().find(|(m, _)| *m == n) {
        Some((_, p)) => real(p),
        None => match fds.iter().find(|(s, m, _)| (*s, *m) == (c.session.id, n)) {
            Some((_, _, p)) => p.clone(),
            None => format!("(file {})", n & 0xffff_ffff),
        },
    }
}

/// (48단계) 확장 속성을 바꾸기 전에 불러요. 권한처럼 적고, 지금 속성을 통째로 남겨 둬요.
pub fn before_xattr(id: FileId, now: &crate::xattr::Attrs) -> Result<(), SysError> {
    before_attr(id)?;
    let (Some(h), Some(n)) = (current(), node_of(id)) else { return Ok(()) };
    with(|st| {
        let who = bind(st, &h);
        let Some(mut c) = st.cmds.remove(&who) else { return Ok(()) };
        let cost = crate::xattr::cost(now) as u64;
        let mut full = false;
        // explicit이 아니면 before_attr가 일부러 안 적은 거예요(만든 파일, 셸 기록 파일).
        if c.nodes.get(&n).is_some_and(|r| r.explicit && !r.created && r.xattr.is_none()) {
            full = c.session.strict && !make_room(st, who, 0, cost, c.session.pinned());
            if !full {
                let r = c.nodes.get_mut(&n).unwrap();
                r.xattr = Some(now.clone());
                r.xattr_cost = cost;
                c.rec_bytes += cost;
                charge(st, &mut c, 0, 0, cost);
            }
        }
        st.cmds.insert(who, c);
        settle(st, who);
        if full { Err(SysError::NoSpace) } else { Ok(()) }
    })
}

/// 권한·주인·시각을 바꾸기 전에 불러요(chmod, chown, utimensat).
pub fn before_attr(id: FileId) -> Result<(), SysError> {
    let h = current();
    if h.is_none() && KEPT.load(Relaxed) == 0 {
        return Ok(());
    }
    let Some(n) = node_of(id) else { return Ok(()) };
    with(|st| {
        let mut who = OUTSIDE;
        if let Some(h) = &h {
            if !st.ignore.get(&h.session.id).is_some_and(|ig| ig.nodes.contains(&n)) {
                who = bind(st, h);
            }
        }
        for o in st.nodes.get(&n).cloned().unwrap_or_default() {
            if o != who {
                if let Some(c) = st.cmds.get_mut(&o) {
                    c.nodes.tweak_late(&n, |r| add(&mut r.later_times, who));
                    c.nodes.tweak(&n, |r| add(&mut r.later_attr, who));
                }
            }
        }
        if who == OUTSIDE || st.cmds[&who].lost.is_some() {
            return Ok(());
        }
        if fs_meta(n).is_ok_and(|m| m.nlink == 0) && !st.cmds[&who].nodes.contains_key(&n) {
            return Ok(());
        }
        let mut c = st.cmds.remove(&who).unwrap();
        let ok = !c.session.strict || make_room(st, who, 0, REC_COST + 512, c.session.pinned());
        if ok {
            if !c.nodes.contains_key(&n) {
                let path = hint(&st.fds, &c, n);
                know(st, &mut c, n, |_| path, false);
            }
            let r = c.nodes.get_mut(&n).unwrap();
            if !r.created {
                r.explicit = true;
                let euid = vfs::cred().euid;
                if !c.uids.contains(&euid) {
                    c.uids.push(euid);
                    c.touch();
                }
            }
        }
        st.cmds.insert(who, c);
        settle(st, who);
        if ok { Ok(()) } else { Err(SysError::NoSpace) }
    })
}

/// 자리가 없어요(파일 시스템이 ENOSPC, 또는 메모리가 모자라요): 오래된 기록 하나를 버려요. 버렸으면 true(다시 해 보세요).
/// (54단계) 버릴 옛 기록이 없는데 지금 명령이 바로 이 파일의 옛 내용을 쥐고 있으면, 지금 명령의 기록을 포기해요. 꽉 찬 디스크에서
/// `echo 새것 > 설정파일`이 옛 내용의 자리를 못 써서 빈 파일만 남기던 것이에요(리눅스에서는 되는 일이에요).
pub fn reclaim(id: Option<FileId>) -> bool {
    if KEPT.load(Relaxed) == 0 && LATE.load(Relaxed) == 0 {
        return false;
    }
    let store = id.and_then(node_of).map(store_of).unwrap_or(0);
    let h = current();
    with(|st| {
        if clear_all(st) {
            return true;
        }
        let live = live_cmds();
        // 파일 쓸 자리 때문이면 보통 사용자는 자기 기록만 버려요. 메모리가 모자랄 때(id가 없어요)는 누구의 것이든요.
        let uid = vfs::cred().uid;
        // 지금 명령은 옛 기록이 아니에요. 셸 내장 명령의 것을 여기서 말없이 버리면, 이어지는 쓰기가 막 비운 파일을 "옛 내용"으로 새로 적어서
        // `undo`가 빈 파일을 돌려줬어요.
        let me = h.as_ref().map_or(0, |h| bound(st, h));
        let shell = h.as_ref().is_some_and(|h| h.recorder);
        let session = h.as_ref().map(|h| h.session.id);
        let old = match id {
            // 메모리가 바닥났어요: 누구 것이든 가장 오래된 것부터요.
            None => st.cmds.values().find(|c| evictable(c, me, session, &live, 0) && !small(c, 0)).map(|c| c.id),
            Some(_) => victim(st, me, session, &live, store, uid, false, true),
        };
        match old {
            Some(v) => {
                let kept = st.cmds[&v].heads.iter().any(|h| h.is_some());
                drop_old(st, v);
                clear_all(st);
                // 말없이 사라지면 안 돼요. 큰 쓰기 하나가 여러 개를 버리니 1분에 한 번만 말해요.
                let now = crate::clock::now_ns();
                if store > 0 && now.saturating_sub(st.told_full) > 60_000_000_000 {
                    st.told_full = now;
                    st.tell.push(String::from("undo: the disk is full, so the history of older commands is being dropped to make room\r\n"));
                } else if store == 0 && kept && now.saturating_sub(st.told_mem) > 60_000_000_000 {
                    st.told_mem = now;
                    st.tell.push(String::from("undo: memory ran out, so the history of a large command was dropped to make room (see undo list)\r\n"));
                }
                true
            }
            None => {
                let holds = |c: &&Cmd| {
                    let this = id.and_then(node_of).and_then(|n| c.nodes.get(&n)).is_some_and(|r| r.data_held > 0);
                    !c.session.strict && (this || shell && c.held[store] > 0)
                };
                let mine = st.cmds.get(&me).filter(holds).is_some();
                if mine {
                    lose(st, me, DISK_FULL);
                    clear_all(st);
                }
                mine
            }
        }
    })
}

/// (55단계) 남겨 둔 명령 수(부팅 화면용)
pub fn kept() -> usize {
    KEPT.load(Relaxed)
}

/// (55단계) 되돌릴 수 있는 명령 수(부팅 화면용)
pub fn undoable() -> usize {
    hold().cmds.values().filter(|c| c.lost.is_none()).count()
}

/// (55단계) 도는 동안 전원이 나간 명령 수(부팅 화면용)
pub fn cut_off() -> usize {
    hold().cmds.values().filter(|c| c.cut && !c.undone).count()
}

/// (54단계) 기록이 이 디스크에서 붙잡고 있는 아이노드 수(DiskFs::open_count에서 빼면 프로그램이 연 것만 남아요)
pub fn pins(slot: u8) -> usize {
    if KEPT.load(Relaxed) == 0 && LATE.load(Relaxed) == 0 {
        return 0;
    }
    with(|st| {
        clear_all(st);
        let held = |r: &NodeRec| 1 + matches!(&r.data, Some(Saved::Disk(_, s)) if s.shadow() != 0) as usize; // 옛 내용을 쥔 그림자도 연 것으로 세요.
        st.cmds.values().map(|c| c.nodes.iter().filter(|(&n, _)| store_of(n) == 1 + slot as usize).map(|(_, r)| held(r)).sum::<usize>()).sum()
    })
}

/// 디스크를 내리거나 포맷해요: 그 디스크가 든 기록을 모두 놓아요. 봉한 기록 안에서는 못 해요.
/// (55단계) 내릴 때는 디스크에 적어 둔 기록이 남아서, 다시 붙이면(adopt) 돌아와요.
pub fn leave_disk(slot: u8, op: &str) -> Result<(), SysError> {
    deny_sealed(op)?;
    if KEPT.load(Relaxed) == 0 && LATE.load(Relaxed) == 0 {
        return Ok(());
    }
    let store = 1 + slot as usize;
    with(|st| {
        clear_all(st);
        notes::save_all(st);
        for c in st.cmds.values_mut().filter(|c| c.lost.is_some()) {
            c.heads[slot as usize] = None; // 쪽지는 디스크에 남아요(포맷이면 함께 사라져요).
            c.lost_on &= !(1 << store);
        }
        let hit: Vec<u64> = st.cmds.values().filter(|c| c.nodes.keys().any(|&n| store_of(n) == store)).map(|c| c.id).collect();
        // 두 디스크를 함께 바꾼 명령은 한쪽만 되돌리면 안 되니 버려요.
        let (keep, drop): (Vec<u64>, Vec<u64>) = hit.into_iter().partition(|id| op == "umount" && st.cmds[id].nodes.keys().all(|&n| matches!(store_of(n), s if s == 0 || s == store)));
        for id in drop {
            lose(st, id, UNMOUNTED);
        }
        notes::save(st);
        for id in &keep {
            st.cmds.get_mut(id).unwrap().unkept = true;
        }
        for id in keep {
            let mut c = st.cmds.remove(&id).unwrap();
            let label = c.what().into_owned();
            notes::leave(st, &mut c, slot);
            c.label = label;
            st.cmds.insert(id, c);
            lose(st, id, UNMOUNTED);
        }
        clear_all(st); // 락을 놓기 전에요. 디스크를 내린 뒤에는 놓을 곳이 없어요.
    });
    Ok(())
}

/// 끄기 직전: 디스크에 적을 것을 다 적고, 붙잡아 둔 파일을 모두 놓아요.
pub fn shutdown() {
    locked(|st| {
        clear_all(st);
        notes::close_ended(st, &BTreeSet::new());
        notes::save_all(st);
        let ids: Vec<u64> = st.cmds.keys().copied().collect();
        for c in st.cmds.values_mut() {
            c.unkept = true;
        }
        for id in ids {
            let mut c = st.cmds.remove(&id).unwrap();
            for slot in 0..vfs::MAX_DISKS {
                notes::leave(st, &mut c, slot as u8);
            }
            st.cmds.insert(id, c);
            forget(st, id);
        }
        clear_all(st);
    });
}

// ---------------------------------------------------------------------------
// 감사 기록(30단계)과 맞물리는 곳
// ---------------------------------------------------------------------------

/// 감사 기록 줄에 붙일 명령 번호. 기록하지 않는 프로세스면 None.
pub fn tag(h: &Option<Arc<Handle>>) -> Option<u64> {
    let h = h.as_ref()?;
    if inside() {
        return Some(h.cmd.load(Relaxed)).filter(|&c| c != 0);
    }
    Some(bind(&mut hold(), h))
}

/// 프로그램 실행: 명령의 이름은 처음 실행한 프로그램의 인자예요(커널이 본 그대로).
pub fn on_exec(argv: &[Vec<u8>]) {
    let Some(h) = current() else { return };
    // `rm x; undo`의 undo는 되돌릴 명령의 이름이 아니에요.
    if argv.first().is_some_and(|a| a.rsplit(|&b| b == b'/').next() == Some(b"undo")) {
        return;
    }
    if !h.recorder && h.labeled.swap(true, Relaxed) {
        return;
    }
    let mut st = hold();
    let id = bind(&mut st, &h);
    let Some(c) = st.cmds.get_mut(&id) else { return };
    if h.recorder {
        // 기록하는 셸 자신이 프로그램을 바꿨어요(`undo on sh -c ...`): 자식이 이름을 주기 전까지 이걸 써요.
        if c.parts == 0 && !c.changed() {
            c.label = format!("({})", argv_text(argv));
            c.touch();
        }
        return;
    }
    if c.parts == 0 {
        // `echo x > f; sync`: 셸이 먼저 한 일이 있으면 그것도 이름에 넣어요. 안 그러면 "sync"로만 보여요.
        c.label = if c.label.starts_with('(') && c.changed() { c.what().into_owned() } else { String::new() };
        c.parts = !c.label.is_empty() as u8;
    }
    if c.parts >= 4 {
        return;
    }
    if c.parts > 0 {
        c.label.push_str(" + ");
    }
    c.label.push_str(&argv_text(argv));
    c.parts += 1;
    c.touch();
}

fn argv_text(argv: &[Vec<u8>]) -> String {
    let mut text = String::new();
    for a in argv {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&String::from_utf8_lossy(&a[..a.len().min(200)]));
        if text.len() > 200 {
            break;
        }
    }
    if text.len() > 200 {
        let mut end = 197;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("...");
    }
    text
}

/// 되돌릴 수 없는 바깥일을 지금 명령에 적어요.
pub fn outside(text: &str) {
    let Some(h) = current() else { return };
    let mut st = hold();
    let id = bind(&mut st, &h);
    if let Some(c) = st.cmds.get_mut(&id) {
        if c.outside.iter().any(|t| t == text) {
            return;
        }
        if c.outside.len() < MAX_OUTSIDE {
            c.outside.push(String::from(text));
        } else {
            c.outside_more += 1;
        }
        c.touch();
    }
}

/// 감사 기록에 적은 일 가운데 파일이 아닌 것(네트워크, mount). fields는 `,"proto":"tcp","addr":"..."` 같은 조각이에요.
pub fn audited(ev: &str, fields: &str) {
    if !matches!(ev, "connect" | "sendto" | "accept" | "mount" | "umount" | "format") || current().is_none() {
        return;
    }
    if fields.contains("\"proto\":\"unix\"") {
        return; // socket_note가 상대까지 보고 적어요.
    }
    let get = |key: &str| {
        let k = format!("\"{}\":\"", key);
        fields.find(&k).map(|i| &fields[i + k.len()..]).and_then(|r| r.find('"').map(|e| &r[..e]))
    };
    let mut s = String::from(ev);
    for key in ["proto", "addr", "path"] {
        if let Some(v) = get(key) {
            s.push(' ');
            s.push_str(v);
        }
    }
    outside(&s);
}

/// 유닉스 소켓으로 기록 밖의 프로그램(crond, svd, sshd ...)과 이야기해요: 그쪽이 대신 바꾼 것은 이 명령의 기록에 없어요.
/// 시스템 기록(/dev/log)에 남기는 말은 빼요(남아 있어야 하는 것이고, su만 써도 나와요).
pub fn socket_note(pid: u64, name: &str) {
    let Some(me) = current() else { return };
    if name == "/dev/log" {
        return;
    }
    let mine = bind(&mut hold(), &me);
    let mut other = Some(String::from("gone"));
    scheduler::with_each(|t| {
        if t.id == pid {
            let same = t.cred.undo.as_ref().is_some_and(|h| h.cmd.load(Relaxed) == mine);
            other = if same { None } else { Some(t.name.clone()) };
        }
    });
    if let Some(who) = other {
        outside(&format!("message to {} ({})", name, who));
    }
}

/// 시그널을 보내기 전에: 상대가 이 명령 밖이면 적을 글을 만들어 둬요(보낸 뒤에는 상대가 없을 수 있어요).
/// (48단계) ptrace, process_vm_writev, pidfd_getfd처럼 남의 프로세스를 부리는 일: 봉한 기록 안에서는 같은 기록 안의
/// 프로세스만 돼요. 안 그러면 밖의 프로세스를 시켜서 기록에 안 남게 파일을 바꿀 수 있어요. 스케줄러 락 안에서 불러요.
pub fn may_control(me: &Option<Arc<Handle>>, target: &Option<Arc<Handle>>) -> bool {
    let Some(s) = me.as_ref().map(|h| &h.session) else { return true };
    // 봉한 세션 안에서 다시 시작한 기록도 봉한 것으로 쳐요(바깥 번호를 물려받아요).
    if !s.sealed {
        return true;
    }
    target.as_ref().is_some_and(|t| t.session.id == s.id || t.session.outer.contains(&s.id))
}

pub fn signal_note(target: i64, sig: u64) -> Option<String> {
    let me = current()?;
    if sig == 0 {
        return None;
    }
    if target == -1 {
        return Some(format!("signal {} to every process", sig));
    }
    let mine = bind(&mut hold(), &me);
    let mut found = None;
    scheduler::with_each(|t| {
        let hit = if target > 0 { t.id == target as u64 } else { t.pgid == target.unsigned_abs() };
        let same = t.cred.undo.as_ref().is_some_and(|h| h.cmd.load(Relaxed) == mine);
        if hit && !same && found.is_none() {
            found = Some((t.tgid, t.name.clone()));
        }
    });
    found.map(|(pid, name)| format!("signal {} to pid {} ({})", sig, pid, name))
}

// ---------------------------------------------------------------------------
// 되돌리기
// ---------------------------------------------------------------------------

/// 되돌리기를 막는 칸 하나
struct Conflict {
    path: String,
    who: u64,
    what: &'static str,
    key: Key,
}

enum Key {
    Name(Node, String),
    Under(Node),
    Data(Node),
    Attr(Node),
    /// 이 명령이 만든 것인데 남이 이어 썼어요: 남겨 둬야 해요.
    Keep(Node),
}

enum Fail {
    None(String),
    Running(u64),
    /// 부탁한 쪽이 아직 그 명령 안에 있어요.
    Inside(u64, String),
    Denied(String),
    Conflict(u64, Vec<Conflict>),
    Lost(String),
    Bad(String),
    Space(SysError),
    /// 여럿을 되돌리다 도중에 멈췄어요: 다 만든 답장과 오류 번호
    Partial(String, SysError),
}

impl Fail {
    fn errno(&self) -> SysError {
        match self {
            Fail::None(_) => SysError::NotFound,
            Fail::Running(_) | Fail::Inside(..) => SysError::Busy,
            Fail::Denied(_) => SysError::Perm,
            Fail::Conflict(..) => SysError::Exists,
            Fail::Lost(_) => SysError::Range,
            Fail::Bad(_) => SysError::Invalid,
            Fail::Space(e) | Fail::Partial(_, e) => *e,
        }
    }
}

/// 이름 하나를 어떻게 바꿀지: (디렉터리, 이름, 지금, 되돌린 뒤, 순서)
type Step = (Node, String, Option<Node>, Option<Node>, u64);

fn plan(c: &Cmd) -> Vec<Step> {
    let mut v: Vec<Step> = c
        .names
        .iter()
        .map(|((d, n), r)| (*d, n.clone(), fs_lookup(*d, n), r.before, r.seq))
        .filter(|s| s.2 != s.3)
        .collect();
    v.sort_by_key(|s| s.4);
    v
}

/// 되돌리면 남의 일을 지우게 되는 칸들
fn conflicts(st: &State, c: &Cmd) -> Vec<Conflict> {
    let mut out = Vec::new();
    let steps = plan(c);
    let attached: BTreeSet<Node> = steps.iter().filter_map(|s| s.3).collect();
    let last = |v: &Vec<u64>| v.iter().copied().max().unwrap_or(OUTSIDE);
    let mut bad_dirs = BTreeSet::new();
    for (n, r) in c.nodes.iter() {
        let live = alive(*n) || attached.contains(n);
        if r.is_dir && !live && !r.created && c.names.range((*n, String::new())..).next().is_some_and(|((d, _), _)| d == n) {
            bad_dirs.insert(*n);
            out.push(Conflict { path: r.path.clone(), who: last(&r.gone_by), what: "gone", key: Key::Under(*n) });
        }
        if r.data.is_some() || r.created {
            if !live && r.data.is_some() {
                out.push(Conflict { path: r.path.clone(), who: last(&r.gone_by), what: "gone", key: Key::Data(*n) });
            } else if live && !r.later_data.is_empty() {
                let key = if r.created { Key::Keep(*n) } else { Key::Data(*n) };
                out.push(Conflict { path: r.path.clone(), who: last(&r.later_data), what: "content", key });
            }
        }
        if r.explicit && !r.later_attr.is_empty() && live {
            out.push(Conflict { path: r.path.clone(), who: last(&r.later_attr), what: "mode", key: Key::Attr(*n) });
        }
    }
    for ((d, name), r) in c.names.iter() {
        if !r.later.is_empty() && !bad_dirs.contains(d) {
            out.push(Conflict { path: join(&c.nodes[d].path, name), who: last(&r.later), what: "name", key: Key::Name(*d, name.clone()) });
        }
    }
    // 다른 파일 시스템이 붙어 있는 디렉터리를 떼면 내릴 길이 없어져요.
    for s in &steps {
        if s.2.is_some() && vfs::is_mountpoint(id_of(s.0), &s.1) {
            out.push(Conflict { path: join(&c.nodes[&s.0].path, &s.1), who: OUTSIDE, what: "mounted", key: Key::Name(s.0, s.1.clone()) });
        }
    }
    // 사라질 디렉터리 안에 남이 만든 것이 있나요?
    let detached: BTreeSet<(Node, &str)> = steps.iter().filter(|s| s.2.is_some()).map(|s| (s.0, s.1.as_str())).collect();
    for s in &steps {
        let Some(cur) = s.2 else { continue };
        if attached.contains(&cur) || !c.nodes.get(&cur).is_some_and(|r| r.is_dir) {
            continue;
        }
        for name in fs_names(cur) {
            if !detached.contains(&(cur, name.as_str())) {
                let who = st.names.get(&(cur, hash(&name))).and_then(|v| v.iter().copied().filter(|&x| x != c.id).max()).unwrap_or(OUTSIDE);
                out.push(Conflict { path: join(&c.nodes[&cur].path, &name), who, what: "inside", key: Key::Keep(cur) });
                break;
            }
        }
    }
    if c.moves_dirs != 0 && !c.later_moves.is_empty() {
        for s in &steps {
            if let Some(b) = s.3 {
                if c.nodes.get(&b).is_some_and(|r| r.is_dir) && alive(b) {
                    out.push(Conflict { path: join(&c.nodes[&s.0].path, &s.1), who: last(&c.later_moves), what: "moved", key: Key::Name(s.0, s.1.clone()) });
                }
            }
        }
    }
    out
}

/// 되돌리기에서 잠깐 빼 둔 칸들. 되돌리기가 정말 되면 그때 버리고, 안 되면 그대로 도로 넣어요.
#[derive(Default)]
struct Shelf {
    names: Vec<((Node, String), NameRec)>,
    data: Vec<(Node, Saved, u64)>,
    attrs: Vec<Node>,
    keeps: Vec<(Node, bool, Vec<u64>)>,
}

/// skip: 막는 칸을 빼 둬요(그 칸은 지금 그대로 둬요).
fn set_aside(c: &mut Cmd, list: Vec<Conflict>, shelf: &mut Shelf) {
    let mut name = |c: &mut Cmd, key: (Node, String)| {
        if let Some(r) = c.names.remove(&key) {
            shelf.names.push((key, r));
        }
    };
    for x in list {
        match x.key {
            Key::Name(d, n) => name(c, (d, n)),
            Key::Under(d) => {
                let inside: Vec<String> = c.names.range((d, String::new())..).take_while(|((x, _), _)| *x == d).map(|((_, s), _)| s.clone()).collect();
                for n in inside {
                    name(c, (d, n));
                }
            }
            Key::Data(n) => {
                if let Some(r) = c.nodes.get_mut(&n) {
                    if let Some(d) = r.data.take() {
                        shelf.data.push((n, d, core::mem::take(&mut r.data_held)));
                    }
                }
            }
            Key::Attr(n) => {
                if let Some(r) = c.nodes.get_mut(&n) {
                    r.explicit = false;
                    shelf.attrs.push(n);
                }
            }
            Key::Keep(n) => {
                let hold: Vec<(Node, String)> = c.names.keys().filter(|(d, s)| fs_lookup(*d, s) == Some(n)).cloned().collect();
                for key in hold {
                    name(c, key);
                }
                if let Some(r) = c.nodes.get_mut(&n) {
                    // 이제 남의 것이기도 해요.
                    shelf.keeps.push((n, core::mem::replace(&mut r.created, false), core::mem::take(&mut r.later_data)));
                }
            }
        }
    }
}

/// 빼 둔 칸을 도로 넣어요(되돌리기를 안 하기로 했거나 도중에 안 됐어요).
fn put_back(c: &mut Cmd, shelf: Shelf) {
    for (n, created, later) in shelf.keeps.into_iter().rev() {
        if let Some(r) = c.nodes.get_mut(&n) {
            r.created |= created;
            if !later.is_empty() {
                r.later_data = later;
            }
        }
    }
    for n in shelf.attrs {
        if let Some(r) = c.nodes.get_mut(&n) {
            r.explicit = true;
        }
    }
    for (n, d, held) in shelf.data {
        if let Some(r) = c.nodes.get_mut(&n) {
            r.data = Some(d);
            r.data_held = held;
        }
    }
    for (k, r) in shelf.names {
        c.names.insert(k, r);
    }
}

/// 빼 둔 칸을 버려요: 이 칸은 이제 되돌릴 수 없어요.
fn throw_away(st: &mut State, c: &mut Cmd, shelf: Shelf) {
    for ((d, name), _) in shelf.names {
        unindex_name(st, d, &name, c.id, true);
        let cost = REC_COST + name.len() as u64;
        c.rec_bytes = c.rec_bytes.saturating_sub(cost);
        charge(st, c, 0, cost, 0);
    }
    for (n, d, held) in shelf.data {
        data_release(d);
        charge(st, c, store_of(n), held, 0);
    }
}

/// 이 명령이 옛 내용을 쥔 파일들에 모아 둔 새 내용을 내보내요.
fn send_out(c: &Cmd) -> Result<(), SysError> {
    for (n, r) in c.nodes.iter() {
        if let (Some(Saved::Disk(slot, _)), FileId::Disk(_, i)) = (&r.data, id_of(*n)) {
            vfs::disk(*slot, |d| d.settle(i))?;
        }
    }
    Ok(())
}

/// 지금 상태와 적어 둔 상태를 맞바꿔요. 도중에 안 되면 한 일을 거꾸로 되돌려 놓아요.
fn swap(st: &mut State, c: &mut Cmd) -> Result<Vec<String>, SysError> {
    // (55단계) 바꿀 파일에 모아 둔 내용을 먼저 내보내요. 여기부터는 구조만 바뀌고 통째로 저널 기록 하나라서, 꺼져도 다 되돌렸거나
    // 하나도 안 되돌렸어요.
    send_out(c)?;
    let steps = plan(c);
    // 도중에 자리가 모자라서 반만 적는 일이 없게, 디스크마다 넉넉히 비워 놓고 시작해요. 부른 쪽이 쪽지까지 적고 나서 풀어요(undo_one).
    let need = 16 + steps.len() + 4 * c.nodes.values().filter(|r| r.data.is_some()).count();
    for slot in c.nodes.keys().map(|&n| store_of(n)).filter(|&s| s > 0).collect::<BTreeSet<usize>>() {
        let slot = slot as u8 - 1;
        notes::grab(slot);
        vfs::disk(slot, |d| d.prepare(need as u32))?;
        notes::whole(slot, true);
    }
    let dirs = dirs_at(c, &steps);
    let mut lines = Vec::new();
    // 지금의 권한·시각은 이름을 옮기기 전에 봐 둬요(옮기면 디렉터리 시각이 바뀌어요).
    let now: Vec<(Node, Meta)> = c.nodes.iter().filter(|(_, r)| r.attr.is_some() || r.is_dir).filter_map(|(n, _)| fs_meta(*n).ok().map(|m| (*n, m))).collect();
    for s in &steps {
        let p = join(&c.nodes[&s.0].path, &s.1);
        lines.push(format!("{}\t{}", match (s.2, s.3) { (None, _) => "restored", (_, None) => "removed", _ => "replaced" }, esc(&p)));
        // 떼어 낼 것도 붙잡아 둬야 다시 붙일 수 있어요(하드 링크처럼 아직 모르는 아이노드).
        if let Some(cur) = s.2 {
            know_late(st, c, cur, &p);
        }
    }
    let mut detached = Vec::new();
    let mut attached = Vec::new();
    let mut swapped = Vec::new();
    let mut fail = None;
    // 안쪽(나중에 만든 것)부터 떼고, 바깥(나중에 지운 것)부터 붙여요.
    for s in steps.iter().rev().filter(|s| s.2.is_some()) {
        match fs_detach(s.0, &s.1) {
            Ok(()) => detached.push(s),
            Err(e) => {
                fail = Some(e);
                break;
            }
        }
    }
    if fail.is_none() {
        for s in steps.iter().rev() {
            if let Some(b) = s.3 {
                match fs_attach(s.0, &s.1, b) {
                    Ok(()) => attached.push(s),
                    Err(e) => {
                        fail = Some(e);
                        break;
                    }
                }
            }
        }
    }
    if fail.is_none() {
        for (n, r) in c.nodes.iter_mut() {
            if let Some(d) = r.data.as_mut() {
                match data_swap(*n, d) {
                    Ok(()) => swapped.push(*n),
                    Err(e) => {
                        fail = Some(e);
                        break;
                    }
                }
                if !r.created {
                    lines.push(format!("content\t{}", esc(&r.path)));
                }
            }
        }
    }
    if let Some(e) = fail {
        for n in swapped {
            if let Some(d) = c.nodes.get_mut(&n).and_then(|r| r.data.as_mut()) {
                let _ = data_swap(n, d);
            }
        }
        for s in attached.iter().rev() {
            let _ = fs_detach(s.0, &s.1);
        }
        for s in detached.iter().rev() {
            let _ = fs_attach(s.0, &s.1, s.2.unwrap());
        }
        for (n, m) in now {
            let _ = fs_setattr(n, &SetAttr { atime: Some(m.atime), mtime: Some(m.mtime), ..Default::default() });
        }
        return Err(e);
    }
    for (n, m) in now {
        let r = c.nodes.get_mut(&n).unwrap();
        // (48단계) 확장 속성도 지금 것과 맞바꿔요.
        if r.explicit && r.xattr.is_some() {
            if let Ok(cur) = crate::xattr::load(id_of(n)) {
                if crate::xattr::store(id_of(n), r.xattr.clone().unwrap(), true).is_ok() {
                    r.xattr = Some(cur);
                }
            }
        }
        // 이 명령이 만든 디렉터리는 처음이면 적어 둔 것이 없어요. 다시 할 때 쓰려고 지금 시각만 적어 둬요.
        let Some(old) = r.attr.replace(m) else { continue };
        let mut a = SetAttr::default();
        if r.explicit {
            a.mode = Some(old.mode & 0o7777);
            a.uid = Some(old.uid);
            a.gid = Some(old.gid);
            if r.data.is_none() {
                lines.push(format!("mode\t{}", esc(&r.path)));
            }
        }
        if r.later_times.is_empty() {
            a.atime = Some(old.atime);
            a.mtime = Some(old.mtime);
        } else {
            // 나중에 다른 누가 바꿨으면 시각은 지금 그대로 둬요(이름을 붙이며 바뀐 것만 되돌려요).
            a.atime = Some(m.atime);
            a.mtime = Some(m.mtime);
        }
        let _ = fs_setattr(n, &a);
    }
    for s in &steps {
        c.names.get_mut(&(s.0, s.1.clone())).unwrap().before = s.2;
    }
    // 옮겨진 폴더 안에 있던 프로세스의 지금 디렉터리도 따라가요(이름 바꾸기와 같아요).
    if !dirs.is_empty() {
        let now: BTreeMap<Node, String> = dirs_at(c, &plan(c)).into_iter().collect();
        let list: Vec<(String, String)> = dirs.into_iter().filter_map(|(n, old)| now.get(&n).map(|new| (old, new.clone()))).collect();
        scheduler::folders_moved(&list);
    }
    // 다른 명령의 "나중에 바꾼 쪽" 표시를 뒤집어요: 되돌렸으면 지워지고, 다시 했으면 생겨요.
    let id = c.id;
    for (d, name) in c.names.keys() {
        for o in st.names.get(&(*d, hash(name))).cloned().unwrap_or_default() {
            if let Some(r) = st.cmds.get_mut(&o).and_then(|x| x.names.get_mut(&(*d, name.clone()))) {
                toggle(&mut r.later, id);
            }
        }
    }
    for (n, r) in c.nodes.iter() {
        for o in st.nodes.get(n).cloned().unwrap_or_default() {
            if let Some(x) = st.cmds.get_mut(&o).and_then(|x| x.nodes.get_mut(n)) {
                toggle(&mut x.later_times, id);
                if (r.data.is_some() || r.created) && (x.data.is_some() || x.created) {
                    toggle(&mut x.later_data, id);
                }
                if r.explicit {
                    toggle(&mut x.later_attr, id);
                }
            }
        }
    }
    if c.moves_dirs != 0 {
        for o in st.cmds.values_mut().filter(|o| o.moves_dirs & c.moves_dirs != 0) {
            toggle(&mut o.later_moves, id);
            o.touch();
        }
    }
    // 쥔 양을 다시 재요(되돌리면 지운 파일은 살아나고 만든 파일은 이름이 없어져요).
    let nodes: Vec<Node> = c.nodes.keys().copied().collect();
    for n in nodes {
        let m = fs_meta(n).ok();
        let r = c.nodes.get_mut(&n).unwrap();
        let old = r.unlinked + r.data_held;
        r.unlinked = m.filter(|m| m.nlink == 0).map(|m| kept_bytes(n, &m)).unwrap_or(0);
        r.data_held = r.data.as_ref().map(|d| d.held()).unwrap_or(0);
        let new = r.unlinked + r.data_held;
        charge(st, c, store_of(n), old, new);
    }
    c.undone = !c.undone;
    c.undone_seq = st.next_undo;
    c.touch();
    st.next_undo += 1;
    Ok(lines)
}

/// 이 명령이 옮긴 디렉터리를 따라, 적어 둔 경로를 지금 경로로 바꿔요.
fn path_now(moved: &BTreeMap<&str, String>, path: &str) -> String {
    let mut p = String::from(path);
    for _ in 0..4 {
        // 안쪽 폴더부터 바깥으로 가며 옮긴 폴더를 찾아요.
        let mut at = if moved.is_empty() { 0 } else { p.len() };
        let next = loop {
            if at == 0 {
                break None;
            }
            if let Some(new) = moved.get(&p[..at]) {
                break Some(format!("{}{}", new, &p[at..]));
            }
            at = p[..at].rfind('/').unwrap_or(0);
        };
        match next {
            Some(n) if n != p => p = n,
            _ => break,
        }
    }
    p
}

/// 이 명령이 옮긴 디렉터리들: 적어 둔 경로 -> 지금 경로. 되돌리기 한 번에 한 번만 만들어요(칸마다 모든 칸을 다시 보면
/// 파일 수천 개를 되돌리는 데 몇 분이 걸려요).
fn moved_dirs<'a>(c: &'a Cmd, steps: &[Step]) -> BTreeMap<&'a str, String> {
    let mut m = BTreeMap::new();
    for s in steps {
        let Some(r) = s.2.and_then(|cur| c.nodes.get(&cur)).filter(|r| r.is_dir && !r.path.is_empty()) else { continue };
        let new = join(&c.nodes[&s.0].path, &s.1);
        if new != r.path {
            m.insert(r.path.as_str(), new);
        }
    }
    m
}

/// 이 칸들에서 자리를 옮기는 디렉터리: (아이노드, 지금 경로)
fn dirs_at(c: &Cmd, steps: &[Step]) -> Vec<(Node, String)> {
    let back: BTreeSet<Node> = steps.iter().filter_map(|s| s.3).collect();
    let moved = moved_dirs(c, steps);
    steps
        .iter()
        .filter_map(|s| s.2.filter(|n| back.contains(n) && c.nodes.get(n).map_or_else(|| is_dir_node(id_of(*n)), |r| r.is_dir)).map(|n| (n, s)))
        .map(|(n, s)| (n, path_now(&moved, &join(&path_now(&moved, &c.nodes[&s.0].path), &s.1))))
        .collect()
}

/// 이 사람이 이 명령을 되돌려도 되나요?
/// - 봉한 기록 안이면 자기 세션(과 그 안쪽) 것만
/// - root(정책 없음)면 무엇이든
/// - 보통 사용자는 자기가 한 것만, 그것도 지금 그 자리에 쓸 수 있을 때만(그 사이 권한을 잃었으면 안 돼요)
/// - 정책 안이면 자기 세션이나 같은 정책 안에서 한 것만, 정책이 쓰기를 허락하는 경로만
fn may_undo(c: &Cmd, who: &Cred, h: &Option<Arc<Handle>>) -> Result<(), String> {
    if !visible(c, who, h) {
        return Err(format!("command {} is not yours", c.id));
    }
    if who.euid == 0 && who.policy.is_none() {
        return Ok(());
    }
    if who.euid != 0 && c.uids.iter().any(|&u| u != who.euid) {
        return Err(format!("command {} also changed things as another user", c.id));
    }
    let steps = plan(c);
    let attached: BTreeSet<Node> = steps.iter().filter_map(|s| s.3).collect();
    let made = |n: &Node| c.nodes.get(n).is_some_and(|r| r.created);
    let moved = moved_dirs(c, &steps);
    let mut seen = BTreeSet::new();
    let may = |n: Node, want: u32| fs_meta(n).is_ok_and(|m| vfs::permitted(&m, who, want));
    // 지금 살아 있는 폴더는 적어 둔 경로로 지금도 닿아야 해요(남이 옮겼거나 막았으면 안 돼요).
    let mut place = |n: Node, path: &str| -> Result<String, String> {
        let p = path_now(&moved, path);
        if seen.insert(n) && alive(n) && !attached.contains(&n) && !made(&n) {
            match vfs::walk_as(&p, false, who) {
                Ok(w) if node_of(w.id) == Some(n) => {}
                _ => return Err(format!("{} is out of your reach now", p)),
            }
        }
        Ok(p)
    };
    for s in &steps {
        let dir = place(s.0, &c.nodes[&s.0].path)?;
        let p = join(&dir, &s.1);
        if !may(s.0, W_OK | X_OK) {
            return Err(format!("you may not write in {}", dir));
        }
        if let (Ok(d), Some(cur)) = (fs_meta(s.0), s.2) {
            if who.euid != 0 && d.mode & S_ISVTX != 0 && d.uid != who.euid && !fs_meta(cur).is_ok_and(|m| m.uid == who.euid) {
                return Err(format!("{} belongs to someone else", p));
            }
        }
        if crate::policy::check_canon(&p, crate::policy::Access::Write).is_err() {
            return Err(format!("the policy does not allow writing {}", p));
        }
    }
    for (n, r) in c.nodes.iter().filter(|(_, r)| !r.created && !(r.inherited && !r.explicit) && (r.data.is_some() || r.explicit)) {
        let p = place(*n, &r.path)?;
        let owner = fs_meta(*n).is_ok_and(|m| m.uid == who.euid || who.euid == 0);
        if !(owner || r.data.is_some() && !r.explicit && may(*n, W_OK)) {
            return Err(format!("you may not change {}", p));
        }
        if crate::policy::check_canon(&p, crate::policy::Access::Write).is_err() {
            return Err(format!("the policy does not allow writing {}", p));
        }
    }
    Ok(())
}

/// 이 사람에게 보이는 명령인가요?
fn visible(c: &Cmd, who: &Cred, h: &Option<Arc<Handle>>) -> bool {
    let in_mine = |h: &Arc<Handle>| c.session.id == h.session.id || c.session.outer.contains(&h.session.id);
    match h {
        Some(h) if h.session.sealed => in_mine(h) && (who.euid == 0 || c.uid == who.euid || c.uid == who.uid),
        _ if who.policy.is_some() => (h.as_ref().is_some_and(in_mine) || crate::policy::in_scope(&who.policy, &c.session.policy)) && (who.euid == 0 || c.uid == who.uid),
        _ => who.euid == 0 || c.uid == who.uid,
    }
}

struct Asker {
    who: Cred,
    h: Option<Arc<Handle>>,
    pid: u64,
    /// 공유 메모리(MAP_SHARED)를 붙여 뒀나요
    maps: bool,
}

impl Asker {
    /// `last`로 고를 명령인가요: 기록 안에서는 자기 세션 것만, 밖에서는(`ssh 호스트 undo`) `undo run`·`each`로 돌린 것과
    /// 끝난 세션의 것만. 다른 터미널에서 지금 쓰는 셸이 방금 한 일은 번호를 대야 되돌려요.
    fn mine(&self, c: &Cmd) -> bool {
        visible(c, &self.who, &self.h)
            && match &self.h {
                Some(h) => c.session.id == h.session.id || c.session.outer.contains(&h.session.id),
                None => c.session.sealed || c.session.live.load(Relaxed) == 0,
            }
    }
    fn own_cmd(&self) -> u64 {
        self.h.as_ref().map(|h| h.cmd.load(Relaxed)).unwrap_or(0)
    }
    fn admin(&self) -> bool {
        self.who.euid == 0 && self.who.policy.is_none() && !self.h.as_ref().is_some_and(|h| h.session.sealed)
    }
}

/// 되돌리기(redo면 다시 하기) 하나. dry면 확인만 해요.
fn undo_one(st: &mut State, a: &Asker, id: u64, redo: bool, skip: bool, dry: bool) -> Result<(Vec<String>, Vec<String>), Fail> {
    let live = live_cmds();
    let c = find(st, a, id)?;
    if live.contains(&id) {
        return Err(Fail::Running(id));
    }
    if let Some(why) = c.lost {
        return Err(Fail::Lost(format!("command {} cannot be undone: {}", id, why)));
    }
    if c.undone != redo || !c.changed() {
        return Err(Fail::None(if redo { format!("command {} is not undone", id) } else if c.undone { format!("command {} is already undone", id) } else { format!("command {} changed nothing", id) }));
    }
    if c.nodes.keys().any(|&n| n & DISK_BIT != 0 && vfs::disk_is_ro((n >> 32) as u8)) {
        return Err(Fail::Space(SysError::ReadOnly));
    }
    let mut skipped = Vec::new();
    let mut c = st.cmds.remove(&id).unwrap();
    // 밖에서 물려준 파일(로그)에 그 뒤 누가 또 썼거나, 이 사람이 못 만지면: 그 파일만 빼고 되돌려요.
    let free = a.who.euid == 0 && a.who.policy.is_none();
    let back: BTreeSet<Node> = c.names.values().filter_map(|r| r.before).collect();
    let soft: Vec<Conflict> = c
        .nodes
        .iter()
        .filter(|(n, r)| r.inherited && r.data.is_some() && (!r.later_data.is_empty() || !(alive(**n) || back.contains(n)) || !free))
        .map(|(n, r)| Conflict { path: r.path.clone(), who: r.later_data.iter().copied().max().unwrap_or(OUTSIDE), what: "content", key: Key::Data(*n) })
        .collect();
    for x in &soft {
        skipped.push(format!("skipped\t{}\t{}\t{}", esc(&x.path), who_text(x.who), x.what));
    }
    let mut shelf = Shelf::default();
    set_aside(&mut c, soft, &mut shelf);
    let mut rounds = 0;
    let r = loop {
        if let Err(e) = may_undo(&c, &a.who, &a.h) {
            break Err(Fail::Denied(e));
        }
        let list = conflicts(st, &c);
        if list.is_empty() {
            break Ok(());
        }
        if !skip || rounds > 200 {
            break Err(Fail::Conflict(id, list));
        }
        for x in &list {
            skipped.push(format!("skipped\t{}\t{}\t{}", esc(&x.path), who_text(x.who), x.what));
        }
        set_aside(&mut c, list, &mut shelf);
        rounds += 1;
        if !c.changed() {
            // 다 빼고 나니 되돌릴 것이 없어요. 여기서 "되돌렸다"고 하면 아무것도 안 하고 기록만 버려요.
            break Err(Fail::None(format!("nothing was undone: everything command {} changed was changed again later (undo -p {} shows by what)", id, id)));
        }
    };
    let r = r.and_then(|_| if dry { Ok(preview(&c)) } else { swap(st, &mut c).map_err(Fail::Space) });
    // 정말 되돌렸을 때만 뺀 칸을 버려요. 거절된 되돌리기가 기록을 축내면 안 돼요.
    if r.is_ok() && !dry {
        throw_away(st, &mut c, shelf);
    } else {
        put_back(&mut c, shelf);
    }
    let mut out = r.map(|mut lines| {
        lines.append(&mut skipped);
        for t in &c.outside {
            lines.push(format!("outside\t{}", esc(t)));
        }
        if c.outside_more > 0 {
            lines.push(format!("outside\tand {} more", c.outside_more));
        }
        (lines, c.outside.clone())
    });
    st.cmds.insert(id, c);
    if !dry {
        if out.is_ok() {
            settle(st, id);
        }
        // (55단계) 파일과 쪽지가 맞는 때예요. `undo to`가 이어서 다음 명령을 되돌리다 저널을 적어도 괜찮아요.
        notes::save(st);
        for slot in 0..vfs::MAX_DISKS {
            notes::whole(slot as u8, false);
        }
    }
    if let Ok((lines, _)) = &mut out {
        lines.dedup();
    }
    out
}

/// 되돌리면 할 일(check)
fn preview(c: &Cmd) -> Vec<String> {
    let mut v = Vec::new();
    for s in plan(c) {
        let p = join(&c.nodes[&s.0].path, &s.1);
        v.push(format!("{}\t{}", match (s.2, s.3) { (None, _) => "restored", (_, None) => "removed", _ => "replaced" }, esc(&p)));
    }
    for r in c.nodes.values().filter(|r| !r.created) {
        if r.data.is_some() {
            v.push(format!("content\t{}", esc(&r.path)));
        } else if r.explicit {
            v.push(format!("mode\t{}", esc(&r.path)));
        }
    }
    v
}

fn find<'a>(st: &'a State, a: &Asker, id: u64) -> Result<&'a Cmd, Fail> {
    match st.cmds.get(&id) {
        // 지금 이 undo를 부른 줄의 번호예요. 아무것도 안 바꿨으니 남이 보기에는 없는 명령이에요.
        Some(c) if id == a.own_cmd() && !c.changed() && c.lost.is_none() => Err(Fail::None(format!("there is no command {}", id))),
        Some(c) if visible(c, &a.who, &a.h) => Ok(c),
        _ => match st.gone.iter().find(|(g, _)| *g == id) {
            Some((_, what)) if a.who.euid == 0 && a.who.policy.is_none() => Err(Fail::Lost(format!("command {} ({}) was dropped to make room", id, what))),
            Some(_) => Err(Fail::Lost(format!("command {} was dropped to make room", id))),
            None => Err(Fail::None(format!("there is no command {}", id))),
        },
    }
}

fn who_text(who: u64) -> String {
    if who == OUTSIDE { String::from("outside") } else { format!("command {}", who) }
}

/// 답장은 탭으로 나눈 줄이라, 경로의 탭·줄바꿈·제어 문자는 글자로 바꿔요.
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {
                let mut b = [0u8; 4];
                for x in c.encode_utf8(&mut b).bytes() {
                    let _ = write!(out, "\\x{:02x}", x);
                }
            }
            c => out.push(c),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// /proc/self/undo
// ---------------------------------------------------------------------------

/// 기록 안의 프로세스가 지금 명령에서 떠나요(`rm x; undo`처럼 한 줄에 쳤을 때). 봉한 기록에서는 안 해요.
/// 같은 파이프라인(`undo | head`)도 함께 떠나요. 이 명령이 다른 프로그램(스크립트, 파이썬)의 일이면 안 떠나요:
/// 그 프로그램이 한 일을 통째로 되돌리게 되니까요.
fn step_out(st: &mut State, a: &Asker) {
    let Some(h) = &a.h else { return };
    if h.session.sealed || h.recorder {
        return;
    }
    let own = h.cmd.load(Relaxed);
    // 너무 커서 포기한 명령(`rm 큰것; undo`)에서도 떠나요. 안 그러면 그 명령을 건너뛰고 엉뚱한 옛 명령을 되돌려요.
    if !st.cmds.get(&own).is_some_and(|c| c.changed() || c.lost.is_some()) {
        return;
    }
    let pgid = scheduler::with_current(|t| t.pgid);
    let mut shared = false;
    let mut friends: Vec<Arc<Handle>> = alloc::vec![h.clone()];
    scheduler::with_each(|t| {
        if let Some(x) = t.cred.undo.as_ref().filter(|x| !x.recorder && x.cmd.load(Relaxed) == own) {
            if Arc::ptr_eq(x, h) {
                shared |= t.tgid != a.pid;
            } else if t.pgid == pgid && friends.len() < 64 {
                friends.push(x.clone());
            }
        }
    });
    if shared {
        return;
    }
    let e = h.session.epoch.fetch_add(1, Relaxed) + 1;
    for x in friends {
        x.group.store(e << 1, Relaxed);
        x.cmd.store(0, Relaxed);
    }
}

/// 지금 명령이 무언가 바꿨는데 아직 그 안에 있어요(스크립트나 파이썬 안에서 부른 undo).
fn inside_own(st: &State, a: &Asker) -> Option<Fail> {
    // 남(root)의 명령 안에 있는 사용자에게 그 명령의 이름을 알려 주면 안 돼요.
    let c = st.cmds.get(&a.own_cmd()).filter(|c| c.changed() && !c.undone && visible(c, &a.who, &a.h))?;
    Some(Fail::Inside(c.id, c.what().into_owned()))
}

fn pick(st: &mut State, a: &Asker, word: &str, redo: bool) -> Result<u64, Fail> {
    if word != "last" {
        return word.parse().map_err(|_| Fail::Bad(format!("not a command number: {}", esc(word))));
    }
    let own = a.own_cmd();
    if redo {
        return st
            .cmds
            .values()
            .filter(|c| c.undone && a.mine(c))
            .max_by_key(|c| c.undone_seq)
            .map(|c| c.id)
            .ok_or_else(|| {
                let n = st.cmds.values().filter(|c| c.undone && visible(c, &a.who, &a.h)).count();
                Fail::None(match n {
                    0 => String::from("nothing to redo"),
                    1 => String::from("nothing to redo in this shell, but one undone command of another shell can be redone: see undo list, then undo redo ID"),
                    n => format!("nothing to redo in this shell, but {} undone commands of other shells can be redone: see undo list, then undo redo ID", n),
                })
            });
    }
    if let Some(f) = inside_own(st, a) {
        return Err(f);
    }
    if let Some((id, why)) = st.cmds.get(&own).filter(|c| visible(c, &a.who, &a.h)).and_then(|c| c.lost.map(|w| (c.id, w))) {
        return Err(Fail::Lost(format!("command {} cannot be undone: {}", id, why)));
    }
    let live = live_cmds();
    let found = st
        .cmds
        .values()
        .rev()
        .find(|c| c.id != own && !c.undone && (c.changed() || c.lost.is_some()) && a.mine(c))
        .map(|c| (c.id, live.contains(&c.id)));
    match found {
        Some((id, true)) => Err(Fail::Running(id)),
        Some((id, false)) => Ok(id),
        None => {
            // 다른 셸(또는 이 셸 바깥)이 한 일은 번호를 대야 되돌려요. 있다는 것은 알려 줘요.
            let n = st.cmds.values().filter(|c| !c.undone && c.changed() && visible(c, &a.who, &a.h)).count();
            Err(Fail::None(match n {
                0 => String::from("nothing to undo"),
                1 => String::from("nothing to undo in this shell, but one command of another shell can be undone: see undo list, then undo ID"),
                n => format!("nothing to undo in this shell, but {} commands of other shells can be undone: see undo list, then undo ID", n),
            }))
        }
    }
}

/// /proc/self/undo에 쓰기: 부탁 하나. 답은 이어서 읽어요.
pub fn request(bytes: &[u8]) -> Result<usize, SysError> {
    let text = core::str::from_utf8(bytes).unwrap_or("").trim();
    let words: Vec<&str> = text.split_whitespace().collect();
    // bash의 echo는 줄과 줄바꿈을 writev 하나에 두 조각으로 보내요. 뒤 조각("\n")은 부탁이 아니에요(앞 답을 덮지 않게).
    if bytes == b"\n" {
        return Ok(1);
    }
    let maps = matches!(words.first(), Some(&"each") | Some(&"run"))
        && scheduler::with_current(|t| t.user.as_ref().is_some_and(|u| u.mm().regions.iter().any(|r| matches!(r.kind, crate::vm::Kind::Shared) && r.flags & 2 != 0)));
    let a = Asker { who: vfs::cred(), h: current(), pid: scheduler::current_tgid(), maps };
    let r = match words.first().copied() {
        Some("kill") if words.len() == 2 => kill(&a, words[1]),
        Some(_) => locked(|st| {
            clear_all(st); // 옆에서 아직 치우는 중이면 그 자리까지 쓸 수 있게요.
            serve(st, &a, &words)
        }),
        None => Err(Fail::Bad(String::from("empty request"))),
    };
    clear_free();
    let (reply, r) = match r {
        Ok(s) => (s, Ok(bytes.len())),
        Err(f) => {
            let e = f.errno();
            (fail_text(&f), Err(e))
        }
    };
    if r.is_err() && !matches!(words.first(), Some(&"check") | Some(&"show")) {
        let mut f = String::new();
        crate::audit::field(&mut f, "what", &text.chars().take(64).collect::<String>());
        crate::audit::undo("refused", &f, -(*r.as_ref().unwrap_err() as i64));
    }
    let mut st = hold();
    if st.replies.len() > 32 {
        let mut pids = BTreeSet::new();
        scheduler::with_each(|t| {
            pids.insert(t.tgid);
        });
        st.replies.retain(|p, _| pids.contains(p));
    }
    st.replies.insert(a.pid, reply);
    r
}

fn cut_lines(mut lines: Vec<String>) -> String {
    let more = lines.len().saturating_sub(MAX_LINES);
    // 바깥일은 잘리지 않게 앞에 둬요.
    if more > 0 {
        lines.sort_by_key(|l| !(l.starts_with("outside") || l.starts_with("others")));
        lines.truncate(MAX_LINES);
        lines.push(format!("more\t{}", more));
    }
    let mut s = lines.join("\n");
    if !s.is_empty() {
        s.push('\n');
    }
    s
}

fn fail_text(f: &Fail) -> String {
    match f {
        Fail::Partial(s, _) => s.clone(),
        Fail::None(m) => format!("error\tnone\t{}\n", m),
        Fail::Running(id) => format!("error\trunning\tcommand {} is still running\n", id),
        Fail::Inside(id, what) => format!("error\tinside\tthis undo runs inside command {} ({}), which has changed files; leave it first, then undo\n", id, esc(what)),
        Fail::Denied(m) => format!("error\tdenied\t{}\n", esc(m)),
        Fail::Lost(m) => format!("error\tlost\t{}\n", esc(m)),
        Fail::Bad(m) => format!("error\tbad\t{}\n", m),
        Fail::Space(SysError::ReadOnly) => String::from("error\tio\tthe disk is mounted read-only\n"),
        Fail::Space(SysError::NoSpace) => String::from("error\tspace\tthere is no room to undo this\n"),
        Fail::Space(e) => format!("error\tio\tthe file system failed ({:?})\n", e),
        Fail::Conflict(id, list) => {
            let lines = list.iter().map(|x| format!("conflict\t{}\t{}\t{}", esc(&x.path), who_text(x.who), x.what)).collect();
            format!("error\tconflict\tcommand {} cannot be undone alone: {} thing{} changed afterwards\n{}", id, list.len(), if list.len() == 1 { "" } else { "s" }, cut_lines(lines))
        }
    }
}

/// 감사 기록에 남길 조각
fn undo_note(ids: &[u64], n: usize, outside: &[String]) -> String {
    let mut f = String::from(",\"cmds\":[");
    for (i, id) in ids.iter().enumerate() {
        let _ = write!(f, "{}{}", if i > 0 { "," } else { "" }, id);
    }
    let _ = write!(f, "],\"restored\":{},\"outside\":[", n);
    for (i, t) in outside.iter().enumerate() {
        if i > 0 {
            f.push(',');
        }
        f.push('"');
        crate::audit::esc(&mut f, t);
        f.push('"');
    }
    f.push(']');
    f
}

fn serve(st: &mut State, a: &Asker, words: &[&str]) -> Result<String, Fail> {
    let bad = || Fail::Bad(format!("unknown request: {}", esc(&words.join(" "))));
    match words {
        [mode @ ("on" | "each" | "run"), rest @ ..] => {
            let strict = match rest {
                [] => false,
                ["strict"] => true,
                _ => return Err(bad()),
            };
            if a.h.as_ref().is_some_and(|h| h.session.sealed) {
                return Err(Fail::Running(a.own_cmd()));
            }
            if *mode == "on" && a.h.as_ref().is_some_and(|h| h.recorder) {
                return Ok(String::from("ok\ton\n")); // 이미 기록하는 셸이에요.
            }
            if scheduler::current_is_multithreaded() {
                return Err(Fail::Bad(String::from("a process with several threads cannot start recording")));
            }
            if *mode != "on" && a.maps {
                // 봉하기 전에 붙여 둔 공유 메모리로 쓰는 것은 커널이 못 봐요. exec하면 떨어지니 `undo run -- 명령`은 괜찮아요.
                return Err(Fail::Bad(String::from("a process with shared memory maps cannot start a sealed recording")));
            }
            let id = st.next_session;
            st.next_session += 1;
            let outer = a.h.as_ref().map(|h| {
                let mut v = h.session.outer.clone();
                v.push(h.session.id);
                v
            });
            let s = Arc::new(Session {
                id, boot: notes::boot(), outer: outer.unwrap_or_default(), sealed: *mode != "on", strict: strict || a.h.as_ref().is_some_and(|h| h.session.strict),
                by_root: a.who.euid == 0 && a.who.policy.is_none() || !strict && a.h.as_ref().is_some_and(|h| h.session.strict && h.session.by_root), single: *mode == "run", policy: a.who.policy.clone(),
                epoch: AtomicU64::new(1), dirty: AtomicBool::new(false), reaped: AtomicBool::new(false), tty: AtomicBool::new(false), made: AtomicU64::new(0), live: AtomicUsize::new(0),
            });
            let h = Handle::new(s, *mode != "run", 2);
            scheduler::with_group(|t| t.cred.undo = Some(h.clone()));
            let mut f = String::new();
            crate::audit::field(&mut f, "mode", mode);
            let _ = write!(f, ",\"session\":{},\"strict\":{}", id, strict);
            st.notes.push(("start", f, 0));
            if *mode == "run" {
                let c = bind(st, &h);
                return Ok(format!("ok\trun\t{}\n", c));
            }
            Ok(format!("ok\t{}\n", mode))
        }
        ["next"] => match &a.h {
            Some(h) if h.recorder => {
                h.session.epoch.fetch_add(1, Relaxed);
                Ok(String::from("ok\tnext\n"))
            }
            _ => Err(Fail::Denied(String::from("only the recording shell can start a new command"))),
        },
        // 셸이 스스로 적는 기록 파일(.ash_history)은 "명령이 바꾼 것"으로 치지 않아요. 봉하지 않은 셸 자신만 정할 수 있어요.
        ["ignore", path] => match &a.h {
            Some(h) if h.recorder && !h.session.sealed && path.starts_with('/') => {
                let e = st.ignore.entry(h.session.id).or_default();
                if e.paths.len() >= 4 {
                    return Err(Fail::Bad(String::from("at most 4 ignored files")));
                }
                e.paths.push(String::from(*path));
                if let Some(n) = vfs::lookup(path).ok().and_then(node_of) {
                    e.nodes.push(n);
                }
                Ok(String::from("ok\tignore\n"))
            }
            _ => Err(Fail::Denied(String::from("only an unsealed recording shell can ignore a file"))),
        },
        [verb @ ("undo" | "redo" | "check"), id, rest @ ..] => {
            let skip = match rest {
                [] => false,
                ["skip"] => true,
                _ => return Err(bad()),
            };
            step_out(st, a);
            let redo = *verb == "redo";
            let id = pick(st, a, id, redo)?;
            let dry = *verb == "check";
            let (lines, outside) = undo_one(st, a, id, redo, skip, dry)?;
            if !dry {
                if redo {
                    st.redos += 1;
                } else {
                    st.undos += 1;
                }
                st.notes.push((if redo { "redo" } else { "undo" }, undo_note(&[id], lines.len(), &outside), 0));
            }
            Ok(format!("ok\t{}\t{}\n{}", verb, id, cut_lines(lines)))
        }
        ["to", id] => {
            step_out(st, a);
            let from = pick(st, a, id, false)?;
            // (55단계) 끝난 셸에서 한 이 사용자의 명령도 함께요. 껐다 켜면 모든 명령이 끝난 셸의 것이에요.
            let ended = |c: &Cmd| c.session.live.load(Relaxed) == 0 && c.uid == a.who.uid;
            if !find(st, a, from).is_ok_and(|c| a.mine(c) || ended(c)) {
                find(st, a, from)?;
                return Err(Fail::Bad(format!("command {0} belongs to another shell or user: undo it alone with \"undo {0}\"", from)));
            }
            let (ids, others): (Vec<u64>, Vec<u64>) = st
                .cmds
                .values()
                .rev()
                .filter(|c| c.id >= from && c.id != a.own_cmd() && !c.undone && (c.changed() || c.lost.is_some()) && visible(c, &a.who, &a.h))
                .map(|c| c.id)
                .partition(|id| { let c = &st.cmds[id]; a.mine(c) || ended(c) });
            if ids.is_empty() {
                return Err(Fail::None(String::from("nothing to undo")));
            }
            for id in &ids {
                send_out(&st.cmds[id]).map_err(Fail::Space)?; // 되도록 전부가 저널 기록 하나로 들어가게요.
            }
            let mut all = Vec::new();
            let mut outs = Vec::new();
            let mut done = Vec::new();
            let mut fail = None;
            for id in ids {
                match undo_one(st, a, id, false, false, false) {
                    Ok((mut l, mut o)) => {
                        all.append(&mut l);
                        outs.append(&mut o);
                        done.push(id);
                        st.undos += 1;
                    }
                    Err(f) => {
                        fail = Some(f);
                        break;
                    }
                }
            }
            if !done.is_empty() {
                st.notes.push(("undo", undo_note(&done, all.len(), &outs), 0));
            }
            match fail {
                None => {
                    let ids: Vec<String> = done.iter().map(|i| i.to_string()).collect();
                    if !others.is_empty() {
                        let list: Vec<String> = others.iter().rev().take(FEW).map(|i| i.to_string()).collect();
                        all.push(format!("others\t{}\t{}", others.len(), list.join(", ")));
                    }
                    Ok(format!("ok\tto\t{}\n{}", ids.join("\t"), cut_lines(all)))
                }
                Some(f) if done.is_empty() => Err(f),
                Some(f) => Err(Fail::Partial(fail_text(&f) + &cut_lines(all), f.errno())),
            }
        }
        ["show", id] => {
            let id = pick(st, a, id, false)?;
            let live = live_cmds();
            let c = find(st, a, id)?;
            let mut s = format!("ok\tshow\t{0}\ninfo\t{0}\t{1}\t{2}\t{3}\t{4}\t{5}.{6:06}\n", c.id, state(c, &live), esc(&c.what()), c.uid, c.pid, c.time_ns / 1_000_000_000, c.time_ns / 1000 % 1_000_000);
            if let Some(w) = c.lost {
                let _ = writeln!(s, "lost\t{}", w);
            }
            let mut v = Vec::new();
            // 이름이 지금 이 명령 전과 같아요: 나중에 다른 명령이 도로 지웠거나 돌려놨어요. 목록의 수와 맞게 이것도 보여 줘요.
            for ((d, name), r) in c.names.iter().filter(|_| !c.undone).filter(|((d, n), r)| fs_lookup(*d, n) == r.before) {
                v.push(format!("{}\t{}\tnow", if r.before.is_none() { "created" } else { "replaced" }, esc(&join(&c.nodes[d].path, name))));
            }
            for x in plan(c) {
                let p = join(&c.nodes[&x.0].path, &x.1);
                // 되돌린 뒤라면 방향이 거꾸로예요: 명령이 한 일은 그대로 "지웠다"예요.
                let (before, after) = if c.undone { (x.2, x.3) } else { (x.3, x.2) };
                v.push(format!("{}\t{}", match (before, after) { (Some(_), None) => "deleted", (None, _) => "created", _ => "replaced" }, esc(&p)));
            }
            for r in c.nodes.values().filter(|r| !r.created) {
                if r.data.is_some() {
                    v.push(format!("content\t{}", esc(&r.path)));
                } else if r.explicit {
                    v.push(format!("mode\t{}", esc(&r.path)));
                }
            }
            for t in &c.outside {
                v.push(format!("outside\t{}", esc(t)));
            }
            s.push_str(&cut_lines(v));
            Ok(s)
        }
        ["forget", what] => {
            if !a.admin() {
                return Err(Fail::Denied(String::from("only root outside a sealed recording can forget history")));
            }
            let live = live_cmds();
            let ids: Vec<u64> = if *what == "all" {
                st.cmds.values().filter(|c| !live.contains(&c.id)).map(|c| c.id).collect()
            } else {
                let id = pick(st, a, what, false)?;
                find(st, a, id)?;
                if live.contains(&id) {
                    return Err(Fail::Running(id));
                }
                alloc::vec![id]
            };
            // 읽기 전용인 디스크의 쪽지는 못 지워요. 잊었다고 해 놓고 껐다 켜면 돌아오면 안 돼요.
            let stuck = |id: &u64| st.cmds[id].heads.iter().enumerate().any(|(s, h)| h.is_some() && vfs::disk_is_ro(s as u8));
            if ids.iter().any(stuck) {
                return Err(Fail::Space(SysError::ReadOnly));
            }
            for &id in &ids {
                forget(st, id);
            }
            st.notes.push(("forget", undo_note(&ids, 0, &[]), 0));
            Ok(String::from("ok\tforget\n"))
        }
        ["limit", rest @ ..] if !rest.is_empty() => {
            if !a.admin() {
                return Err(Fail::Denied(String::from("only root outside a sealed recording can change the limits")));
            }
            let (mut ram, mut disk) = (None, None);
            for w in rest {
                match w.split_once('=').map(|(k, v)| (k, v.parse::<u64>())) {
                    Some(("ram", Ok(v))) if v >= 1 && v <= crate::memory::frame_stats().1 / 2 >> 20 => ram = Some(v << 20),
                    Some(("disk", Ok(v))) if v <= 90 => disk = Some(v),
                    _ => return Err(Fail::Bad(format!("bad limit: {} (ram=MiB up to half of memory, disk=PERCENT up to 90)", esc(w)))),
                }
            }
            st.limit_ram = ram.unwrap_or_else(|| limit(st, 0));
            st.limit_disk = disk.unwrap_or(st.limit_disk);
            for s in 0..STORES {
                make_room(st, u64::MAX, s, 0, false);
            }
            let f = format!(",\"ram\":{},\"disk\":{}", st.limit_ram, st.limit_disk);
            st.notes.push(("limit", f, 0));
            Ok(String::from("ok\tlimit\n"))
        }
        _ => Err(bad()),
    }
}

/// kill ID: 그 명령에 아직 도는 프로세스를 모두 끝내고 기다려요.
fn kill(a: &Asker, word: &str) -> Result<String, Fail> {
    let id = with(|st| {
        let id = match word.parse() {
            Ok(id) => id,
            Err(_) => return Err(Fail::Bad(format!("not a command number: {}", esc(word)))),
        };
        find(st, a, id).map(|_| id)
    })?;
    if a.own_cmd() == id {
        return Err(Fail::Denied(String::from("that is the command asking")));
    }
    let mut n = 0;
    for _ in 0..500 {
        let mut pids = Vec::new();
        let mut denied = false;
        scheduler::with_each(|t| {
            if t.id == t.tgid && t.cred.undo.as_ref().is_some_and(|h| !h.recorder && h.cmd.load(Relaxed) == id) {
                if a.who.euid != 0 && a.who.euid != t.cred.uid {
                    denied = true;
                } else if t.exiting.is_none() {
                    pids.push(t.tgid);
                }
            }
        });
        if denied {
            return Err(Fail::Denied(format!("command {} runs as another user", id)));
        }
        if !live_cmds().contains(&id) {
            crate::audit::undo("kill", &format!(",\"cmds\":[{}],\"killed\":{}", id, n), 0);
            return Ok(format!("ok\tkill\t{}\n", id));
        }
        for p in pids {
            n += 1;
            let _ = scheduler::signal_ex(p as i64, scheduler::SIGKILL, 0x80);
        }
        scheduler::sleep(1);
    }
    Err(Fail::Running(id))
}

fn state(c: &Cmd, live: &BTreeSet<u64>) -> &'static str {
    if c.lost.is_some() {
        "lost"
    } else if live.contains(&c.id) {
        "running"
    } else if c.undone {
        "undone"
    } else if c.cut {
        "cut"
    } else {
        "done"
    }
}

/// /proc/<pid>/undo 읽기: 자기 것이고 답장이 있으면 그 답장, 아니면 지금 기록 상태
pub fn text_of(pid: u64, uid: u32, h: &Option<Arc<Handle>>) -> Result<String, SysError> {
    // 남의 기록 상태(세션, 명령 번호)는 root만 봐요.
    let me = vfs::cred();
    let mine = pid == scheduler::current_tgid();
    if !mine && me.euid != 0 && uid != me.uid {
        return Err(SysError::Access);
    }
    let st = hold();
    if mine {
        if let Some(r) = st.replies.get(&pid) {
            return Ok(r.clone());
        }
    }
    let mut s = String::new();
    match h {
        None => s.push_str("mode\tnone\nsealed\t0\nstrict\t0\nsession\t0\ncommand\t0\n"),
        Some(h) => {
            let x = &h.session;
            let mode = if x.single { "run" } else if x.sealed { "each" } else { "on" };
            let _ = write!(s, "mode\t{}\nsealed\t{}\nstrict\t{}\nsession\t{}\ncommand\t{}\nrecorder\t{}\n", mode, x.sealed as u8, x.strict as u8, x.id, h.cmd.load(Relaxed), h.recorder as u8);
        }
    }
    Ok(s)
}

/// /proc/undo: 보이는 명령을 JSON 한 줄씩(오래된 것부터)
pub fn list_text() -> String {
    let who = vfs::cred();
    let h = current();
    let live = live_cmds();
    let st = hold();
    let mut s = String::new();
    for c in st.cmds.values().filter(|c| (c.changed() || c.lost.is_some()) && visible(c, &who, &h)) {
        let _ = write!(s, "{{\"cmd\":{},\"session\":{},\"pid\":{},\"uid\":{},\"t\":{}.{:06}", c.id, c.session.id, c.pid, c.uid, c.time_ns / 1_000_000_000, c.time_ns / 1000 % 1_000_000);
        crate::audit::field(&mut s, "what", &c.what());
        let mut later: Vec<u64> = Vec::new();
        let recs = c.names.values().map(|r| &r.later).chain(c.nodes.values().filter(|r| r.data.is_some() || r.created).map(|r| &r.later_data));
        for v in recs.chain(c.nodes.values().filter(|r| r.explicit).map(|r| &r.later_attr)) {
            for &w in v {
                add(&mut later, w);
            }
        }
        later.sort_unstable();
        let files = c.nodes.values().filter(|r| !r.created && (r.data.is_some() || r.explicit)).count();
        let _ = write!(s, ",\"state\":\"{}\",\"names\":{},\"files\":{},\"held\":{}", state(c, &live), c.names.len(), files, c.held.iter().sum::<u64>());
        let ids: Vec<String> = later.iter().filter(|&&w| w != OUTSIDE).map(|w| w.to_string()).collect();
        let _ = write!(s, ",\"later\":[{}],\"later_outside\":{},\"outside\":[", ids.join(","), later.contains(&OUTSIDE));
        for (i, t) in c.outside.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push('"');
            crate::audit::esc(&mut s, t);
            s.push('"');
        }
        s.push(']');
        crate::audit::field(&mut s, "lost", c.lost.unwrap_or(""));
        // boot: 같은 때 켜고 한 명령끼리 같은 수(JSON을 읽는 쪽이 정확히 담을 수 있게 작게)
        let _ = write!(s, ",\"before_boot\":{},\"boot\":{}}}\n", c.boot != notes::boot(), c.boot & 0xffff_ffff);
    }
    s
}

/// /proc/undo_status
pub fn status_text() -> String {
    let live = live_cmds();
    let mut st = hold();
    let mut s = String::new();
    let kept = st.cmds.values().filter(|c| c.changed()).count();
    let undone = st.cmds.values().filter(|c| c.undone).count();
    let limit_ram = limit(&mut st, 0);
    let limit_disk: u64 = (1..STORES).map(|i| limit(&mut st, i)).sum();
    let held_disk: u64 = st.held[1..].iter().sum();
    for (k, v) in [
        ("commands", kept as u64), ("running", live.len() as u64), ("undone", undone as u64), ("dropped", st.dropped), ("undo", st.undos), ("redo", st.redos),
        ("refused", st.refused), ("held_ram", st.held[0]), ("limit_ram", limit_ram), ("held_disk", held_disk), ("limit_disk", limit_disk), ("limit_disk_percent", st.limit_disk),
    ] {
        let _ = writeln!(s, "{}\t{}", k, v);
    }
    s
}

/// 디렉터리인가요(vfs::rename이 옮기는 것이 디렉터리인지 알려고)
pub fn is_dir_node(id: FileId) -> bool {
    vfs::meta(id).is_ok_and(|m| m.mode & S_IFMT == S_IFDIR)
}
