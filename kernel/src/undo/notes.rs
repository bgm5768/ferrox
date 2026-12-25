//! (55단계) 되돌리기 기록을 디스크에: 껐다 켜거나 갑자기 꺼져도 `undo`가 돼요.
//!
//! 기록의 디스크 몫(디스크에 있는 이름과 아이노드)을 칸마다 쪽지 하나로 그 디스크에 적어요(diskfs/notes.rs). 쪽지는 세 가지예요:
//!   머리(명령 하나) - 누가, 언제, 무슨 명령, 어느 세션
//!   이름            - (디렉터리, 이름), 전에 가리키던 아이노드
//!   아이노드        - 경로, 처음의 권한·시각, 옛 내용을 쥔 그림자, 붙잡아 둔 크기
//!
//! 언제 적나요? 기록의 표(Kept)가 고친 칸을 기억해 뒀다가, 기록 락을 놓기 직전(save)에 바뀐 쪽지만 적어요. 그동안 디스크는
//! "묶는 중"(grab)이라서, 옛 내용을 남기는 일과 쪽지가 저널 기록 하나로 들어가요. 이름을 바꾸는 일은 Naming이 처음부터 끝까지
//! 묶어서, 지운 파일은 있는데 되살릴 쪽지가 없는 때가 디스크에 남지 않아요. 되돌리기 한 번도 통째로 한 덩어리예요.
//!
//! 못 남기는 것: 메모리에 있는 파일(램디스크, tmpfs)은 껐다 켜면 파일째 사라지니 기록도 사라져요. 디스크에 쪽지를 적을 자리가
//! 없으면 그 명령은 53단계까지처럼 메모리에만 남겨요(unkept).

use super::*;
use core::ops::Deref;

/// 디스크에 적어 둔 쪽지 하나: 자리, 적은 글의 지문, 차지한 바이트
#[derive(Clone, Copy)]
pub(super) struct Slip {
    pub at: u32,
    hash: u64,
    bytes: u64,
}

/// 기록의 칸들을 가리키는 열쇠
pub(super) trait Place: Ord + Clone {
    /// 이 칸이 사는 디스크(램디스크면 None)
    fn slot(&self) -> Option<u8>;
}

fn slot_of(n: Node) -> Option<u8> {
    if n & DISK_BIT != 0 { Some((n >> 32) as u8) } else { None }
}

impl Place for Node {
    fn slot(&self) -> Option<u8> {
        slot_of(*self)
    }
}

impl Place for (Node, String) {
    fn slot(&self) -> Option<u8> {
        slot_of(self.0)
    }
}

/// 적을 것이 있나요
static DIRTY: AtomicBool = AtomicBool::new(false);

pub(super) fn dirty() -> bool {
    DIRTY.load(Relaxed)
}

pub(super) fn mark() {
    DIRTY.store(true, Relaxed);
}

/// 급하지 않게 적을 것이 있나요
static LATER: AtomicBool = AtomicBool::new(false);
/// 매초 이만큼까지 적어요.
const LATER_BATCH: usize = 32;
/// "아직 도는 중"이라고 적어 둔 명령이 있을지도 몰라요.
pub(super) static OPEN: AtomicBool = AtomicBool::new(false);

/// BTreeMap인데 어느 칸이 바뀌었는지(쪽지를 다시 적어야 하는지) 기억해요. 읽기는 그대로, 고치기는 아래 함수로만 해요.
pub(super) struct Kept<K, V> {
    map: BTreeMap<K, V>,
    slips: BTreeMap<K, Slip>,
    changed: BTreeSet<K>,
    /// 바뀌었지만 급하지 않은 칸(다른 명령이 시각을 또 바꿨다는 표시뿐이에요). 그 칸을 다시 적을 때나 한가할 때 적어요.
    late: BTreeSet<K>,
}

impl<K, V> Default for Kept<K, V> {
    fn default() -> Self {
        Kept { map: BTreeMap::new(), slips: BTreeMap::new(), changed: BTreeSet::new(), late: BTreeSet::new() }
    }
}

impl<K, V> Deref for Kept<K, V> {
    type Target = BTreeMap<K, V>;
    fn deref(&self) -> &BTreeMap<K, V> {
        &self.map
    }
}

impl<K: Place, V> Kept<K, V> {
    pub fn touch(&mut self, k: &K) {
        if k.slot().is_some() && !self.changed.contains(k) {
            self.changed.insert(k.clone());
            mark();
        }
    }
    /// 고칠 칸(고친 것으로 쳐요)
    pub fn get_mut(&mut self, k: &K) -> Option<&mut V> {
        if self.map.contains_key(k) {
            self.touch(k);
        }
        self.map.get_mut(k)
    }
    /// f가 true를 돌려주면 고친 것으로 쳐요.
    pub fn tweak(&mut self, k: &K, f: impl FnOnce(&mut V) -> bool) {
        if self.map.get_mut(k).is_some_and(f) {
            self.touch(k);
        }
    }
    /// tweak와 같은데, 쪽지는 나중에 적어도 돼요. 같은 폴더를 건드린 명령이 수백 개면 명령마다 그 수백 개를 다시 적게 되니까요.
    pub fn tweak_late(&mut self, k: &K, f: impl FnOnce(&mut V) -> bool) {
        if self.map.get_mut(k).is_some_and(f) && self.slips.contains_key(k) && !self.changed.contains(k) {
            self.late.insert(k.clone());
            LATER.store(true, Relaxed);
        }
    }
    /// 미뤄 둔 칸을 n개까지 적을 것으로 옮겨요. 옮긴 수를 돌려줘요.
    fn hurry(&mut self, n: usize) -> usize {
        let mut moved = 0;
        while moved < n {
            let Some(k) = self.late.pop_first() else { break };
            self.touch(&k);
            moved += 1;
        }
        moved
    }
    /// 쪽지에 안 적는 것만 고칠 때
    pub fn quiet(&mut self, k: &K) -> Option<&mut V> {
        self.map.get_mut(k)
    }
    pub fn insert(&mut self, k: K, v: V) {
        self.touch(&k);
        self.map.insert(k, v);
    }
    pub fn remove(&mut self, k: &K) -> Option<V> {
        let v = self.map.remove(k)?;
        self.touch(k);
        Some(v)
    }
    pub fn iter_mut(&mut self) -> alloc::collections::btree_map::IterMut<'_, K, V> {
        self.touch_all();
        self.map.iter_mut()
    }
    fn touch_all(&mut self) {
        let all: Vec<K> = self.map.keys().chain(self.slips.keys()).filter(|k| k.slot().is_some()).cloned().collect();
        if !all.is_empty() {
            self.changed.extend(all);
            mark();
        }
    }
    /// 칸들을 꺼내요. 쪽지는 slips로 따로 나와요.
    pub fn drain(&mut self) -> (BTreeMap<K, V>, BTreeMap<K, Slip>) {
        self.changed.clear();
        self.late.clear();
        (core::mem::take(&mut self.map), core::mem::take(&mut self.slips))
    }
}

// ---------------------------------------------------------------------------
// 묶기
// ---------------------------------------------------------------------------

/// 여기서부터 이 디스크에 하는 일은 반만 적히면 안 돼요(이름은 바꿨는데 쪽지는 아직인 때). 자리가 모자라도 도중에 저널을 적지 않고
/// ENOSPC로 알려요.
pub(super) fn whole(slot: u8, on: bool) {
    let _ = vfs::disk(slot, |d| {
        d.whole(on);
        Ok(())
    });
}

/// 기록 락 안에서 묶어 둔 디스크들. 락을 놓기 직전에 풀어요(let_go).
static GROUP: [AtomicBool; vfs::MAX_DISKS] = [const { AtomicBool::new(false) }; vfs::MAX_DISKS];

/// 기록 락 안에서: 여기서부터 이 디스크에 하는 일을 저널 기록 하나로 묶어요.
pub(super) fn grab(slot: u8) {
    if !GROUP[slot as usize].swap(true, Relaxed) && hold_disk(slot).is_err() {
        GROUP[slot as usize].store(false, Relaxed);
    }
}

pub(super) fn grab_for(n: Node) {
    if let Some(s) = slot_of(n) {
        grab(s);
    }
}

pub(super) fn let_go() {
    for (s, g) in GROUP.iter().enumerate() {
        if g.swap(false, Relaxed) {
            free_disk(s as u8);
        }
    }
}

pub(super) fn hold_disk(slot: u8) -> Result<(), SysError> {
    vfs::disk(slot, |d| {
        d.hold();
        Ok(())
    })
}

/// 묶은 것을 풀고 저널에 적어요. 장치 오류면 고친 것이 메모리에 남아서 다음 일이 다시 적어 봐요.
pub(super) fn free_disk(slot: u8) {
    let _ = vfs::disk(slot, |d| d.let_go());
}

// ---------------------------------------------------------------------------
// 글로 적고 읽기
// ---------------------------------------------------------------------------

const HEAD: u8 = 1;
const NAME: u8 = 2;
const NODE: u8 = 3;

struct Out(Vec<u8>);

impl Out {
    /// 작은 수는 짧게(7비트씩)
    fn num(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.0.push(v as u8 | 0x80);
            v >>= 7;
        }
        self.0.push(v as u8);
    }
    fn bytes(&mut self, b: &[u8]) {
        self.num(b.len() as u64);
        self.0.extend_from_slice(b);
    }
    fn list(&mut self, v: &[u64]) {
        self.num(v.len() as u64);
        for &x in v {
            self.num(x);
        }
    }
    fn time(&mut self, t: vfs::Time) {
        self.num(t.sec as u64);
        self.num(t.nsec as u64);
    }
}

struct In<'a>(&'a [u8]);

impl In<'_> {
    fn num(&mut self) -> Option<u64> {
        let mut v = 0;
        for i in 0..10 {
            let (&b, rest) = self.0.split_first()?;
            self.0 = rest;
            v |= ((b & 0x7f) as u64) << (7 * i);
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    fn bytes(&mut self) -> Option<Vec<u8>> {
        let n = self.num()? as usize;
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a.to_vec())
    }
    fn text(&mut self) -> Option<String> {
        String::from_utf8(self.bytes()?).ok()
    }
    fn list(&mut self) -> Option<Vec<u64>> {
        let n = self.num()?;
        (0..n).map(|_| self.num()).collect()
    }
    fn time(&mut self) -> Option<vfs::Time> {
        let sec = self.num()? as i64;
        Some(vfs::Time { sec: sec as _, nsec: self.num()? as _ })
    }
}

fn low(n: Node) -> u64 {
    n & 0xffff_ffff
}

fn head_text(c: &Cmd, slot: u8) -> Vec<u8> {
    let s = &c.session;
    let mut o = Out(alloc::vec![HEAD]);
    o.num(c.id);
    for v in [c.boot, c.pid, c.uid as u64, c.time_ns, c.outside_more, c.undone_seq, c.born, c.seq] {
        o.num(v);
    }
    let ram = c.names.keys().any(|k| k.slot().is_none()) || c.nodes.iter().any(|(n, r)| n.slot().is_none() && (r.data.is_some() || r.explicit));
    let moves = c.moves_dirs >> (1 + slot) & 1;
    let lost = c.lost.map_or(0, |w| 1 + LOST.iter().position(|&x| x == w).unwrap_or(0) as u64);
    o.num(c.undone as u64 | (moves as u64) << 1 | (ram as u64) << 2 | (c.cut as u64) << 3 | (c.open as u64) << 4 | lost << 5);
    o.bytes(c.label.as_bytes());
    o.list(&c.uids.iter().map(|&u| u as u64).collect::<Vec<u64>>());
    o.num(c.outside.len() as u64);
    for t in &c.outside {
        o.bytes(t.as_bytes());
    }
    o.list(&c.later_moves);
    o.num(s.id);
    o.num(s.boot);
    o.list(&s.outer);
    o.num(s.sealed as u64 | (s.strict as u64) << 1 | (s.by_root as u64) << 2 | (s.single as u64) << 3);
    o.0
}

fn name_text(id: u64, (dir, name): &(Node, String), r: &NameRec) -> Vec<u8> {
    let mut o = Out(alloc::vec![NAME]);
    o.num(id);
    o.num(low(*dir));
    o.num(r.before.map_or(0, low));
    o.num(r.seq);
    o.bytes(name.as_bytes());
    o.list(&r.later);
    o.0
}

fn node_text(id: u64, n: Node, r: &NodeRec) -> Result<Vec<u8>, SysError> {
    let mut o = Out(alloc::vec![NODE]);
    o.num(id);
    o.num(r.seq);
    let has = |b: bool, bit: u32| (b as u64) << bit;
    o.num(r.created as u64 | has(r.is_dir, 1) | has(r.explicit, 2) | has(r.inherited, 3) | has(r.attr.is_some(), 4) | has(r.data.is_some(), 5) | has(r.xattr.is_some(), 6));
    o.bytes(r.path.as_bytes());
    if let Some(m) = &r.attr {
        for v in [m.mode, m.uid, m.gid] {
            o.num(v as u64);
        }
        o.time(m.atime);
        o.time(m.mtime);
    }
    o.num(r.unlinked);
    o.num(r.home.map_or(0, low));
    for v in [&r.later_data, &r.later_attr, &r.later_times, &r.gone_by] {
        o.list(v);
    }
    if let Some(a) = &r.xattr {
        o.bytes(&crate::xattr::encode(a)?);
    }
    if let (Some(Saved::Disk(_, s)), Some(slot)) = (&r.data, slot_of(n)) {
        o.bytes(&vfs::disk(slot, |d| d.undo_note(s))?.ok_or(SysError::NoSpace)?);
    }
    Ok(o.0)
}

fn print(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325, |h, &x| (h ^ x as u64).wrapping_mul(0x100_0000_01b3))
}

/// 쪽지 하나를 적어요(글이 그대로면 안 적어요). (옛 바이트, 새 바이트)를 돌려줘요.
fn put(slot: u8, slip: &mut Option<Slip>, holds: (u32, u32), text: &[u8]) -> Result<(u64, u64), SysError> {
    let hash = print(text) ^ holds.1 as u64;
    let old = slip.map_or(0, |s| s.bytes);
    if slip.is_some_and(|s| s.hash == hash) {
        return Ok((old, old));
    }
    grab(slot);
    let at = vfs::disk(slot, |d| d.note_set(slip.map_or(0, |s| s.at), holds, text))?;
    let bytes = crate::diskfs::note_bytes(text.len());
    *slip = Some(Slip { at, hash, bytes });
    Ok((old, bytes))
}

fn wipe(slot: u8, slip: Slip) {
    grab(slot);
    let _ = vfs::disk(slot, |d| d.note_del(slip.at));
}

// ---------------------------------------------------------------------------
// 적기
// ---------------------------------------------------------------------------

impl Cmd {
    /// 머리 쪽지에 적는 것을 고쳤어요.
    pub(super) fn touch(&mut self) {
        self.touched = true;
        mark();
    }
}

/// 바뀐 쪽지들을 적어요(기록 락을 놓기 직전에).
pub(super) fn save(st: &mut State) {
    if !DIRTY.swap(false, Relaxed) {
        return;
    }
    let ids: Vec<u64> = st.cmds.values().filter(|c| c.touched || !c.names.changed.is_empty() || !c.nodes.changed.is_empty()).map(|c| c.id).collect();
    for id in ids {
        let mut c = st.cmds.remove(&id).unwrap();
        save_cmd(st, &mut c);
        st.cmds.insert(id, c);
    }
    DIRTY.store(false, Relaxed);
}

fn save_cmd(st: &mut State, c: &mut Cmd) {
    if c.lost.is_some() && c.touched {
        // 칸은 다 놓았고, "못 되돌려요"라는 머리만 남겨요. 자리가 없으면 할 수 없어요.
        let on = c.lost_on;
        for slot in (0..vfs::MAX_DISKS as u8).filter(|s| on >> (1 + s) & 1 != 0 && keeps(*s)) {
            let mut slip = c.heads[slot as usize];
            if let Ok(r) = put(slot, &mut slip, (0, 0), &head_text(c, slot)) {
                c.heads[slot as usize] = slip;
                charge(st, c, 1 + slot as usize, r.0, r.1);
            }
        }
    }
    if c.unkept || c.lost.is_some() {
        c.touched = false;
        c.names.changed.clear();
        c.nodes.changed.clear();
        return;
    }
    if !c.changed() {
        // 아직 아무것도 안 바꿨거나(폴더만 알아 뒀어요), 만든 임시 파일을 도로 지웠어요. 바꾸게 되면 그때 다 적어요.
        if c.heads.iter().any(|h| h.is_some()) {
            erase(st, c);
        }
        return;
    }
    match try_save(st, c) {
        Ok(later) => c.touched = later,
        Err(_) => {
            // 적을 자리가 없어요: 이 명령은 메모리에만 남겨요.
            erase(st, c);
            c.unkept = true;
            c.touched = false;
            c.names.changed.clear();
            c.nodes.changed.clear();
        }
    }
}

/// 읽기 전용인 디스크의 쪽지는 그대로 미뤄 두고 true를 돌려줘요(다시 rw가 되면 adopt가 적게 해요).
fn try_save(st: &mut State, c: &mut Cmd) -> Result<bool, SysError> {
    let mut later = false;
    let mut slots = [false; vfs::MAX_DISKS];
    for k in core::mem::take(&mut c.names.changed) {
        let Some(slot) = k.slot() else { continue };
        if vfs::disk_is_ro(slot) {
            c.names.changed.insert(k);
            continue;
        }
        if !keeps(slot) {
            continue;
        }
        slots[slot as usize] = true;
        let mut slip = c.names.slips.get(&k).copied();
        let r = match c.names.map.get(&k) {
            Some(r) => put(slot, &mut slip, (0, 0), &name_text(c.id, &k, r))?,
            None => drop_slip(slot, &mut slip),
        };
        match slip {
            Some(s) => c.names.slips.insert(k, s),
            None => c.names.slips.remove(&k),
        };
        charge(st, c, 1 + slot as usize, r.0, r.1);
    }
    for n in core::mem::take(&mut c.nodes.changed) {
        let Some(slot) = n.slot() else { continue };
        if vfs::disk_is_ro(slot) {
            c.nodes.changed.insert(n);
            continue;
        }
        if !keeps(slot) {
            continue;
        }
        c.nodes.late.remove(&n);
        slots[slot as usize] = true;
        let mut slip = c.nodes.slips.get(&n).copied();
        let r = match c.nodes.map.get(&n) {
            Some(r) => {
                let shadow = if let Some(Saved::Disk(_, s)) = &r.data { s.shadow() } else { 0 };
                put(slot, &mut slip, (n as u32, shadow), &node_text(c.id, n, r)?)?
            }
            None => drop_slip(slot, &mut slip),
        };
        match slip {
            Some(s) => c.nodes.slips.insert(n, s),
            None => c.nodes.slips.remove(&n),
        };
        charge(st, c, 1 + slot as usize, r.0, r.1);
    }
    for slot in 0..vfs::MAX_DISKS {
        if slots[slot] && c.heads[slot].is_none() || c.touched && c.heads[slot].is_some() {
            if vfs::disk_is_ro(slot as u8) {
                later = true;
                continue;
            }
            let mut slip = c.heads[slot];
            let r = put(slot as u8, &mut slip, (0, 0), &head_text(c, slot as u8))?;
            c.heads[slot] = slip;
            charge(st, c, 1 + slot, r.0, r.1);
        }
    }
    Ok(later)
}

/// 매초: 끝난 명령의 "도는 중" 표시를 지우고, 미뤄 둔 쪽지를 조금씩 적어요.
pub(super) fn idle(st: &mut State) {
    if OPEN.load(Relaxed) {
        close_ended(st, &live_cmds());
    }
    if LATER.load(Relaxed) {
        hurry(st, LATER_BATCH);
    }
}

pub(super) fn waiting() -> bool {
    dirty() || OPEN.load(Relaxed) || LATER.load(Relaxed)
}

/// 미뤄 둔 쪽지를 n개까지 적을 것으로 옮겨요(적는 것은 이어지는 save가 해요).
fn hurry(st: &mut State, mut n: usize) {
    for c in st.cmds.values_mut() {
        n -= c.nodes.hurry(n);
        if n == 0 {
            return;
        }
    }
    LATER.store(false, Relaxed);
}

/// 끝난 명령은 전원이 나가도 "도중에 끊긴 명령"이 아니에요.
pub(super) fn close_ended(st: &mut State, live: &BTreeSet<u64>) {
    let mut open = false;
    for c in st.cmds.values_mut().filter(|c| c.open) {
        c.open = live.contains(&c.id);
        open |= c.open;
        if !c.open && c.heads.iter().any(|h| h.is_some()) {
            c.touch();
        }
    }
    OPEN.store(open, Relaxed);
}

/// 디스크를 내리기 전에: 미뤄 둔 것까지 모두 적어요.
pub(super) fn save_all(st: &mut State) {
    hurry(st, usize::MAX);
    save(st);
}

fn keeps(slot: u8) -> bool {
    vfs::disk(slot, |d| Ok(d.keeps_notes())).unwrap_or(false)
}

fn drop_slip(slot: u8, slip: &mut Option<Slip>) -> (u64, u64) {
    let Some(s) = slip.take() else { return (0, 0) };
    wipe(slot, s);
    (s.bytes, 0)
}

/// 이 명령의 쪽지를 모두 지워요. 기록은 메모리에 남아요.
fn erase(st: &mut State, c: &mut Cmd) {
    erase_heads(st, c);
    let names = core::mem::take(&mut c.names.slips);
    let nodes = core::mem::take(&mut c.nodes.slips);
    for (slot, s) in names.into_iter().map(|(k, s)| (k.slot(), s)).chain(nodes.into_iter().map(|(k, s)| (k.slot(), s))) {
        let Some(slot) = slot else { continue };
        wipe(slot, s);
        charge(st, c, 1 + slot as usize, s.bytes, 0);
    }
    c.names.touch_all();
    c.nodes.touch_all();
}

/// 머리부터 지워요. 머리가 없는 쪽지는 다음 마운트가 버려요.
pub(super) fn erase_heads(st: &mut State, c: &mut Cmd) {
    for slot in 0..vfs::MAX_DISKS {
        let r = drop_slip(slot as u8, &mut c.heads[slot]);
        charge(st, c, 1 + slot, r.0, r.1);
    }
}

// ---------------------------------------------------------------------------
// 디스크를 내릴 때, 끌 때: 쪽지는 두고 메모리의 기록만 치워요
// ---------------------------------------------------------------------------

/// 이 명령의 store 몫을 디스크에 남긴 채로 놓아요. 남겼으면 true. 남은 몫(램디스크)은 부른 쪽이 release로 놓아요.
/// 먼저 save를 했고, 이 디스크에 닿은 명령은 모두 unkept로 해 둬야 해요(색인을 치우며 남의 쪽지를 고치지 않게).
pub(super) fn leave(st: &mut State, c: &mut Cmd, slot: u8) -> bool {
    if c.heads[slot as usize].is_none() {
        return false;
    }
    let (names, nslips) = c.names.drain();
    let (nodes, dslips) = c.nodes.drain();
    for ((dir, name), r) in names {
        if slot_of(dir) == Some(slot) {
            unindex_name(st, dir, &name, c.id, false);
        } else {
            c.names.map.insert((dir, name), r);
        }
    }
    for (n, r) in nodes {
        if slot_of(n) != Some(slot) {
            c.nodes.map.insert(n, r);
            continue;
        }
        unindex_node(st, n, c.id, false);
        let _ = vfs::disk(slot, |d| {
            if let Some(Saved::Disk(_, s)) = r.data {
                d.undo_leave(s);
            }
            d.leave(n as u32);
            Ok(())
        });
    }
    c.names.slips = nslips.into_iter().filter(|(k, _)| k.slot() != Some(slot)).collect();
    c.nodes.slips = dslips.into_iter().filter(|(k, _)| k.slot() != Some(slot)).collect();
    c.heads[slot as usize] = None;
    true
}

// ---------------------------------------------------------------------------
// 되살리기
// ---------------------------------------------------------------------------

/// 이번에 켠 것의 표(껐다 켜면 달라요). 0이면 아직 안 정했어요.
static BOOT: AtomicU64 = AtomicU64::new(0);

pub(super) fn boot() -> u64 {
    if BOOT.load(Relaxed) == 0 {
        BOOT.store((crate::random::next() ^ crate::clock::now_ns()) >> 8 | 1, Relaxed);
    }
    BOOT.load(Relaxed)
}

/// 번호와 바이트 수는 이보다 작아요. 망가진 쪽지의 엉뚱한 수를 더하다 넘치지 않게 해요.
const SANE: u64 = 1 << 48;

struct Head {
    cmd: Cmd,
    /// 메모리의 파일도 바꾼 명령이었나요
    ram: bool,
    bytes: u64,
}

fn read_head(i: &mut In, at: u32, bytes: u64, hash: u64, slot: u8) -> Option<Head> {
    let id = i.num()?;
    let mut v = [0u64; 8];
    for x in v.iter_mut() {
        *x = i.num()?;
    }
    let [boot, pid, uid, time_ns, outside_more, undone_seq, born, seq] = v;
    if [id, outside_more, undone_seq, born, seq].iter().any(|&x| x >= SANE) {
        return None;
    }
    let flags = i.num()?;
    let label = i.text()?;
    let uids = i.list()?.into_iter().map(|u| u as u32).collect();
    let outside = (0..i.num()?).map(|_| i.text()).collect::<Option<Vec<String>>>()?;
    let later_moves = i.list()?;
    let (sid, sboot, outer, f) = (i.num()?, i.num()?, i.list()?, i.num()?);
    if sid >= SANE || outer.iter().any(|&o| o >= SANE) {
        return None;
    }
    let session = Arc::new(Session {
        id: sid, boot: sboot, outer, sealed: f & 1 != 0, strict: f & 2 != 0, by_root: f & 4 != 0, single: f & 8 != 0, policy: None, epoch: AtomicU64::new(1),
        dirty: AtomicBool::new(false), reaped: AtomicBool::new(false), tty: AtomicBool::new(false), made: AtomicU64::new(0), live: AtomicUsize::new(0),
    });
    let mut heads = [None; vfs::MAX_DISKS];
    heads[slot as usize] = Some(Slip { at, hash, bytes });
    let cmd = Cmd {
        id, boot, session, pid, uid: uid as u32, time_ns, parts: (!label.is_empty() && !label.starts_with('(') || label.contains(" + ")) as u8, label, names: Kept::default(), nodes: Kept::default(), uids, outside, outside_more,
        lost: (flags >> 5 != 0).then(|| LOST.get((flags >> 5) as usize - 1).copied().unwrap_or(LOST[0])), undone: flags & 1 != 0,
        undone_seq, born, held: [0; STORES], rec_bytes: 0, seq, moves_dirs: (flags as u16 >> 1 & 1) << (1 + slot), later_moves, hints: VecDeque::new(), opens: BTreeMap::new(), heads, touched: false, unkept: false,
        lost_on: 0, cut: flags & 8 != 0, open: flags & 16 != 0,
    };
    Some(Head { cmd, ram: flags & 4 != 0, bytes })
}

fn read_name(i: &mut In, slot: u8) -> Option<(Node, String, NameRec)> {
    let full = |x: u64| node_of(FileId::Disk(slot, x as u32)).unwrap();
    let (dir, before, seq) = (i.num()?, i.num()?, i.num()?);
    let name = i.text()?;
    Some((full(dir), name, NameRec { before: Some(before).filter(|&b| b != 0).map(full), seq, later: i.list()? }))
}

/// 아이노드 칸과, 옛 내용이 있으면 그 글
fn read_node(i: &mut In, slot: u8, n: Node) -> Option<(NodeRec, Option<Vec<u8>>)> {
    let (seq, f) = (i.num()?, i.num()?);
    let is = |bit: u32| f >> bit & 1 != 0;
    let path = i.text()?;
    let attr = if is(4) {
        let mut m = fs_meta(n).ok()?;
        (m.mode, m.uid, m.gid) = (i.num()? as u32, i.num()? as u32, i.num()? as u32);
        (m.atime, m.mtime) = (i.time()?, i.time()?);
        Some(m)
    } else {
        None
    };
    let unlinked = i.num()?;
    if seq >= SANE || unlinked >= SANE {
        return None;
    }
    let home = Some(i.num()?).filter(|&h| h != 0).and_then(|h| node_of(FileId::Disk(slot, h as u32)));
    let (later_data, later_attr, later_times, gone_by) = (i.list()?, i.list()?, i.list()?, i.list()?);
    let xattr = if is(6) { Some(crate::xattr::decode(&i.bytes()?).ok()?) } else { None };
    let xattr_cost = xattr.as_ref().map_or(0, |a| crate::xattr::cost(a) as u64);
    let data = if is(5) { Some(i.bytes()?) } else { None };
    let r = NodeRec {
        path, seq, created: is(0), is_dir: is(1), attr, explicit: is(2), inherited: is(3), data: None, data_held: 0, xattr, xattr_cost, unlinked, home, later_data, later_attr, later_times, gone_by,
    };
    Some((r, data))
}

/// 디스크를 rw로 붙인 다음: 디스크에 남은 기록을 되살려요.
/// again: 내리려고 놓았는데 못 내려서 도로 챙겨요.
pub fn adopt(slot: u8, again: bool) {
    mark(); // 읽기 전용인 동안 미뤄 둔 쪽지가 있으면 이제 적어요.
    let Ok(notes) = vfs::disk(slot, |d| Ok(d.take_notes(again))) else { return };
    if !notes.is_empty() {
        let n = locked(|st| {
            let n = revive(st, slot, notes);
            KEPT.store(st.cmds.len(), Relaxed);
            make_room(st, u64::MAX, 1 + slot as usize, 0, false); // 한도가 줄었으면 오래된 것부터
            make_room(st, u64::MAX, 0, 0, false);
            n
        });
        if n > 0 {
            crate::serial_println!("[undo] 디스크에 남아 있던 명령 {}개를 다시 되돌릴 수 있어요(undo list)", n);
        }
    }
    if dirty() {
        locked(|_| ());
    }
    let _ = vfs::disk(slot, |d| d.sweep()); // 아무 기록도 안 붙잡은 이름 없는 파일을 비워요.
}

fn revive(st: &mut State, slot: u8, notes: Vec<crate::diskfs::Note>) -> usize {
    let me = boot();
    let mut heads: BTreeMap<u64, Head> = BTreeMap::new();
    let mut names = Vec::new();
    let mut nodes = Vec::new();
    let mut bad: BTreeSet<u64> = BTreeSet::new();
    let mut trash: Vec<u32> = Vec::new();
    // 1. 읽어요. 못 읽는 쪽지가 하나라도 있는 명령은 통째로 못 믿어요.
    for x in &notes {
        let mut i = In(x.body.get(1..).unwrap_or(&[]));
        let (hash, bytes) = (print(&x.body) ^ x.shadow as u64, crate::diskfs::note_bytes(x.body.len()));
        let slip = Slip { at: x.at, hash, bytes };
        let id = In(i.0).num().unwrap_or(0);
        let read = match x.body.first() {
            _ if !x.ok => None,
            Some(&HEAD) => read_head(&mut i, x.at, bytes, hash, slot).map(|h| {
                heads.insert(id, h);
            }),
            Some(&NAME) => i.num().and_then(|_| read_name(&mut i, slot)).map(|r| names.push((id, r, slip))),
            Some(&NODE) if x.ino != 0 => {
                let n = node_of(FileId::Disk(slot, x.ino)).unwrap();
                i.num().and_then(|_| read_node(&mut i, slot, n)).map(|r| nodes.push((id, n, r, x.shadow, slip)))
            }
            _ => None,
        };
        if read.is_none() {
            bad.insert(id);
            trash.push(x.at);
        }
    }
    // 2. 번호를 정해요. 그새 다른 명령이 쓴 번호면 새로 줘요.
    let (first, first_session) = (st.next, st.next_session);
    let mut ids: BTreeMap<u64, u64> = BTreeMap::new();
    let mut sessions: BTreeMap<(u64, u64), Arc<Session>> = BTreeMap::new();
    for (&old, h) in &heads {
        if bad.contains(&old) {
            continue;
        }
        let same = |c: &Cmd| c.boot == h.cmd.boot && c.time_ns == h.cmd.time_ns && c.pid == h.cmd.pid;
        let id = match st.cmds.get(&old) {
            Some(c) if same(c) => old,
            None if h.cmd.boot == me || old >= first => old,
            _ => {
                st.next = st.next.max(heads.keys().next_back().unwrap() + 1);
                st.next += 1;
                st.next - 1
            }
        };
        ids.insert(old, id);
        st.next = st.next.max(id + 1);
        st.next_undo = st.next_undo.max(h.cmd.undone_seq + 1).max(h.cmd.born);
        let s = &h.cmd.session;
        sessions.entry((s.boot, s.id)).or_insert_with(|| find_session(st, s, first_session));
    }
    let map = |v: &mut Vec<u64>| {
        let old = core::mem::take(v);
        for x in &old {
            add(v, ids.get(x).copied().unwrap_or(OUTSIDE));
        }
        *v != old
    };
    // 3. 명령들
    for (old, h) in heads {
        let slip = h.cmd.heads[slot as usize].unwrap();
        let Some(&id) = ids.get(&old) else {
            trash.push(slip.at);
            continue;
        };
        let mut c = h.cmd;
        let key = (c.session.boot, c.session.id);
        c.session = sessions[&key].clone();
        c.id = id;
        if map(&mut c.later_moves) || id != old || c.session.id != key.1 {
            c.touch();
        }
        if c.open {
            // 도는 동안 꺼졌어요(깔끔히 끄면 이 표시를 지워요).
            c.cut |= c.boot != me;
            c.open = c.boot == me;
            OPEN.store(true, Relaxed);
            c.touch();
        }
        if h.ram {
            add_text(&mut c.outside, if c.boot == me { "files that are not on this disk" } else { "files in memory (they are gone)" });
        }
        if let Some(mut was) = st.cmds.remove(&id) {
            if was.lost.is_none() {
                // 다른 디스크에서 먼저 되살린 같은 명령이에요. 거기에 이 디스크의 몫을 더해요.
                was.heads[slot as usize] = Some(slip);
                was.moves_dirs |= c.moves_dirs;
                was.cut |= c.cut;
                c = was;
            }
        }
        charge(st, &mut c, 1 + slot as usize, 0, h.bytes);
        st.cmds.insert(id, c);
    }
    // 4. 칸들
    nodes.sort_by_key(|x| x.0);
    names.sort_by_key(|x| x.0);
    for (old, n, (mut r, data), shadow, slip) in nodes {
        let Some(mut c) = ids.get(&old).and_then(|id| st.cmds.remove(id)) else {
            trash.push(slip.at);
            continue;
        };
        let id = c.id;
        let mut again = id != old;
        for v in [&mut r.later_data, &mut r.later_attr, &mut r.later_times, &mut r.gone_by] {
            again |= map(v);
        }
        vfs::opened(id_of(n));
        if let Some(text) = data {
            match vfs::disk(slot, |d| d.undo_revive(shadow, &text)) {
                Ok(s) => {
                    r.data_held = s.held();
                    r.data = Some(Saved::Disk(slot, s));
                }
                Err(_) => {
                    bad.insert(old);
                }
            }
        }
        let cost = REC_COST + r.path.len() as u64 + r.xattr_cost;
        c.rec_bytes += cost;
        charge(st, &mut c, 0, 0, cost);
        charge(st, &mut c, 1 + slot as usize, 0, slip.bytes + r.unlinked + r.data_held);
        st.nodes.entry(n).or_default().push(id);
        c.nodes.map.insert(n, r);
        c.nodes.slips.insert(n, slip);
        if again {
            c.nodes.touch(&n);
        }
        st.cmds.insert(id, c);
    }
    for (old, (dir, name, mut r), slip) in names {
        let Some(mut c) = ids.get(&old).and_then(|id| st.cmds.remove(id)) else {
            trash.push(slip.at);
            continue;
        };
        let id = c.id;
        let again = map(&mut r.later) || id != old;
        // 되돌릴 때 쓰는 칸들이 다 있어야 해요.
        if !c.nodes.contains_key(&dir) || r.before.is_some_and(|b| !c.nodes.contains_key(&b)) {
            bad.insert(old);
        }
        let cost = REC_COST + name.len() as u64;
        c.rec_bytes += cost;
        charge(st, &mut c, 0, 0, cost);
        charge(st, &mut c, 1 + slot as usize, 0, slip.bytes);
        add(st.names.entry((dir, hash(&name))).or_default(), id);
        let key = (dir, name);
        c.names.map.insert(key.clone(), r);
        c.names.slips.insert(key.clone(), slip);
        if again {
            c.names.touch(&key);
        }
        st.cmds.insert(id, c);
    }
    // 5. 못 믿을 것과 빈 것은 치워요.
    let mut n = 0;
    for (old, id) in &ids {
        if st.cmds.get(id).is_some_and(|c| c.lost.is_some()) && !bad.contains(old) {
            continue;
        }
        if bad.contains(old) || !st.cmds.get(id).is_some_and(|c| c.changed()) {
            forget(st, *id);
        } else {
            n += 1;
        }
    }
    grab(slot);
    for at in trash {
        let _ = vfs::disk(slot, |d| d.note_del(at));
    }
    n
}

fn add_text(v: &mut Vec<String>, text: &str) {
    if !v.iter().any(|t| t == text) {
        v.push(String::from(text));
    }
}

/// 이 세션이 아직 있으면(같은 부팅에서 내렸다 다시 붙인 디스크) 그것을, 아니면 끝난 세션으로 새로 만들어요.
fn find_session(st: &mut State, s: &Session, first: u64) -> Arc<Session> {
    let same = |x: &Arc<Session>| x.id == s.id && x.boot == s.boot;
    if let Some(c) = st.cmds.values().find(|c| same(&c.session)) {
        return c.session.clone();
    }
    let mut found = None;
    scheduler::with_each(|t| {
        if let Some(h) = t.cred.undo.as_ref().filter(|h| found.is_none() && same(&h.session)) {
            found = Some(h.session.clone());
        }
    });
    if let Some(f) = found {
        return f;
    }
    let ours = s.boot == boot();
    let id = if ours || s.id >= first { s.id } else { st.next_session };
    st.next_session = st.next_session.max(id + 1);
    // 바깥 세션 번호가 이번에 켠 뒤의 다른 세션과 겹치면 빼요(남의 명령이 자기 것으로 보이면 안 돼요).
    let outer: Vec<u64> = s.outer.iter().copied().filter(|&o| ours || o >= first).collect();
    for o in &outer {
        st.next_session = st.next_session.max(o + 1);
    }
    Arc::new(Session {
        id, boot: s.boot, outer, sealed: s.sealed, strict: s.strict, by_root: s.by_root, single: s.single, policy: None, epoch: AtomicU64::new(1), dirty: AtomicBool::new(false),
        reaped: AtomicBool::new(false), tty: AtomicBool::new(false), made: AtomicU64::new(0), live: AtomicUsize::new(0),
    })
}
