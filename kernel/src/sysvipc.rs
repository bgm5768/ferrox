//! (34단계) System V IPC: 공유 메모리(shm), 세마포어(sem), 메시지 큐(msg).
//!
//! 옛날 방식이지만 PostgreSQL, 오래된 데몬들, 시험 도구(ipcs, ipcrm)가 아직 써요.
//! 셋 다 "키(key) -> 번호(id)" 표를 커널이 들고 있고, 프로세스가 끝나도 IPC_RMID로 지울 때까지 남아요.
//!
//! 공유 메모리: 조각 하나마다 이름 없는 램디스크 파일 하나를 만들어 두고(memfd와 같아요), shmat은
//! 그 파일을 MAP_SHARED로 붙여요(27단계의 공유 페이지 표). 그래서 붙인 모든 프로세스가 같은 프레임을 봐요.
//! 세마포어와 메시지 큐: 커널 안의 값과 줄. 기다리는 쪽은 파이프와 같은 방법(wait_for_pipe)으로 자요.
//!
//! 번호: 칸 번호 + 32768 × 그 칸을 다시 쓴 횟수(리눅스와 같은 모양). ipcs가 쓰는 *_STAT은 칸 번호로 불러요.
//!
//! 아직 없는 것: SEM_UNDO(끝날 때 되돌리기)는 받기만 하고 되돌리지 않아요. MSG_COPY, SHM_LOCK. (48단계: IPC 이름 공간마다 표가 따로 있어요, ns.rs)
//! shm_nattch는 shmat한 프로세스 + 그 프로세스가 fork한 자식을 세요(exec나 끝난 프로세스는 다음 호출 때 빠져요).

use crate::lock::IrqLock;
use crate::scheduler;
use crate::syscall::{SysError, SysResult};
use crate::vfs::{self, FileId};
use alloc::collections::VecDeque;
use alloc::vec::Vec;

pub const IPC_PRIVATE: i32 = 0;
const IPC_CREAT: u64 = 0o1000;
const IPC_EXCL: u64 = 0o2000;
const IPC_NOWAIT: u64 = 0o4000;
const IPC_RMID: u64 = 0;
const IPC_SET: u64 = 1;
const IPC_STAT: u64 = 2;
const IPC_INFO: u64 = 3;
const SHM_STAT: u64 = 13;
const SHM_INFO: u64 = 14;
const SHM_STAT_ANY: u64 = 15;
const SEM_STAT: u64 = 18;
const SEM_INFO: u64 = 19;
const SEM_STAT_ANY: u64 = 20;
const MSG_STAT: u64 = 11;
const MSG_INFO: u64 = 12;
const MSG_STAT_ANY: u64 = 13;
const GETPID: u64 = 11;
const GETVAL: u64 = 12;
const GETALL: u64 = 13;
const GETNCNT: u64 = 14;
const GETZCNT: u64 = 15;
const SETVAL: u64 = 16;
const SETALL: u64 = 17;
const SHM_RDONLY: u64 = 0o10000;
const SHM_RND: u64 = 0o20000;
const SHM_REMAP: u64 = 0o40000;
const MSG_NOERROR: u64 = 0o10000;
const MSG_EXCEPT: u64 = 0o20000;
const MSG_COPY: u64 = 0o40000;

/// 한계(리눅스 기본값에 맞췄어요)
const SEQ_MULT: i32 = 32768;
const MAX_IDS: usize = 4096;
const SHMMAX: u64 = 1 << 30;
const SEMMSL: u64 = 32000;
const SEMOPM: u64 = 500;
const SEMVMX: i32 = 32767;
const MSGMAX: u64 = 8192;
const MSGMNB: u64 = 16384;

fn now_secs() -> u64 {
    crate::clock::now_ns() / 1_000_000_000
}

// ---- 권한 -----------------------------------------------------------------------------------

#[derive(Clone)]
struct Perm {
    key: i32,
    uid: u32,
    gid: u32,
    cuid: u32,
    cgid: u32,
    mode: u32,
    seq: u16,
    /// (46단계) 만든 쪽의 정책: 정책 안에서는 같은 세션이나 그 안쪽이 만든 것만 써요(mqueue, 시그널과 같은 규칙).
    policy: Option<alloc::sync::Arc<crate::policy::Layers>>,
}

impl Perm {
    fn new(key: i32, mode: u32, seq: u16) -> Perm {
        let c = vfs::cred();
        Perm { key, uid: c.euid, gid: c.egid, cuid: c.euid, cgid: c.egid, mode: mode & 0o777, seq, policy: c.policy.clone() }
    }

    /// want: 4 읽기, 2 쓰기(바꾸기)
    fn allows(&self, want: u32) -> bool {
        let c = vfs::cred();
        if !crate::policy::in_scope(&c.policy, &self.policy) {
            return false;
        }
        if c.euid == 0 {
            return true;
        }
        let bits = if c.euid == self.uid || c.euid == self.cuid {
            self.mode >> 6
        } else if c.in_group(self.gid) || c.in_group(self.cgid) {
            self.mode >> 3
        } else {
            self.mode
        } & 7;
        bits & want == want
    }

    fn owner(&self) -> bool {
        let c = vfs::cred();
        (c.euid == 0 || c.euid == self.uid || c.euid == self.cuid) && crate::policy::in_scope(&c.policy, &self.policy)
    }

    /// struct ipc64_perm (48바이트)
    fn bytes(&self) -> [u8; 48] {
        let mut b = [0u8; 48];
        b[0..4].copy_from_slice(&self.key.to_le_bytes());
        b[4..8].copy_from_slice(&self.uid.to_le_bytes());
        b[8..12].copy_from_slice(&self.gid.to_le_bytes());
        b[12..16].copy_from_slice(&self.cuid.to_le_bytes());
        b[16..20].copy_from_slice(&self.cgid.to_le_bytes());
        b[20..24].copy_from_slice(&self.mode.to_le_bytes());
        b[24..26].copy_from_slice(&self.seq.to_le_bytes());
        b
    }

    /// IPC_SET: uid, gid, mode(아래 9비트)만 바꿔요.
    fn set_from(&mut self, b: &[u8]) {
        self.uid = u32::from_le_bytes(b[4..8].try_into().unwrap());
        self.gid = u32::from_le_bytes(b[8..12].try_into().unwrap());
        self.mode = (self.mode & !0o777) | (u32::from_le_bytes(b[20..24].try_into().unwrap()) & 0o777);
    }
}

fn make_id(slot: usize, seq: u16) -> i32 {
    slot as i32 + SEQ_MULT * seq as i32
}

fn split_id(id: u64) -> Option<(usize, u16)> {
    let id = id as i32;
    if id < 0 {
        return None;
    }
    Some(((id % SEQ_MULT) as usize, (id / SEQ_MULT) as u16))
}

/// 칸 표: 칸마다 (다시 쓴 횟수, 내용)
struct Table<T> {
    slots: Vec<(u16, Option<T>)>,
}

impl<T> Table<T> {
    const fn new() -> Table<T> {
        Table { slots: Vec::new() }
    }
    fn get(&mut self, id: u64) -> Option<&mut T> {
        let (slot, seq) = split_id(id)?;
        match self.slots.get_mut(slot) {
            Some((s, Some(v))) if *s == seq => Some(v),
            _ => None,
        }
    }
    fn get_slot(&mut self, slot: u64) -> Option<(i32, &mut T)> {
        match self.slots.get_mut(slot as usize) {
            Some((s, Some(v))) => Some((make_id(slot as usize, *s), v)),
            _ => None,
        }
    }
    /// 빈 칸을 골라 (칸, seq)를 돌려줘요.
    fn reserve(&mut self) -> Option<(usize, u16)> {
        if let Some(i) = self.slots.iter().position(|(_, v)| v.is_none()) {
            self.slots[i].0 = self.slots[i].0.wrapping_add(1) % (i16::MAX as u16);
            return Some((i, self.slots[i].0));
        }
        if self.slots.len() >= MAX_IDS {
            return None;
        }
        self.slots.push((0, None));
        Some((self.slots.len() - 1, 0))
    }
    fn remove(&mut self, id: u64) -> Option<T> {
        let (slot, seq) = split_id(id)?;
        match self.slots.get_mut(slot) {
            Some((s, v)) if *s == seq => v.take(),
            _ => None,
        }
    }
    fn iter(&self) -> impl Iterator<Item = (i32, &T)> {
        self.slots.iter().enumerate().filter_map(|(i, (s, v))| v.as_ref().map(|v| (make_id(i, *s), v)))
    }
    fn max_slot(&self) -> usize {
        self.slots.iter().rposition(|(_, v)| v.is_some()).unwrap_or(0)
    }
    fn count(&self) -> usize {
        self.slots.iter().filter(|(_, v)| v.is_some()).count()
    }
}

/// 키로 찾기, 또는 새로 만들기. 돌려주는 값: Ok(Some(id)) = 있던 것, Ok(None) = 새로 만들어야 함
fn lookup_key<T>(t: &Table<T>, key: i32, flags: u64, perm_of: impl Fn(&T) -> Perm) -> Result<Option<i32>, SysError> {
    if key == IPC_PRIVATE {
        return Ok(None);
    }
    match t.iter().find(|(_, v)| perm_of(v).key == key) {
        Some((id, v)) => {
            if flags & IPC_CREAT != 0 && flags & IPC_EXCL != 0 {
                return Err(SysError::Exists);
            }
            let want = (flags as u32 >> 6) & 6; // 요청한 모드의 주인 칸(읽기/쓰기)
            if !perm_of(v).allows(want) {
                return Err(SysError::Access);
            }
            Ok(Some(id))
        }
        None if flags & IPC_CREAT == 0 => Err(SysError::NotFound),
        None => Ok(None),
    }
}

// ---- 공유 메모리 -------------------------------------------------------------------------------

struct Shm {
    perm: Perm,
    size: u64,
    ino: usize,
    atime: u64,
    dtime: u64,
    ctime: u64,
    cpid: u32,
    lpid: u32,
    removed: bool,
    /// (프로세스, 붙인 주소)
    attaches: Vec<(u64, u64)>,
}

/// (48단계) IPC 이름 공간 하나의 표 셋. 처음 이름 공간의 것은 INIT이에요.
pub struct Tables {
    shms: IrqLock<Table<Shm>>,
    sems: IrqLock<Table<SemSet>>,
    msgs: IrqLock<Table<MsgQ>>,
    /// POSIX 메시지 큐의 이름들(mqueue.rs)
    mqs: IrqLock<crate::mqueue::Names>,
}

/// 지금 태스크의 IPC 이름 공간에 있는 POSIX 메시지 큐 이름들
pub fn mqueues() -> &'static IrqLock<crate::mqueue::Names> {
    &crate::ns::current_ipc().map_or(&INIT, |n| &n.tables).mqs
}

impl Tables {
    pub const fn new() -> Tables {
        Tables { shms: IrqLock::new(Table::new()), sems: IrqLock::new(Table::new()), msgs: IrqLock::new(Table::new()), mqs: IrqLock::new(crate::mqueue::Names::new()) }
    }

    /// 이름 공간이 사라져요: 공유 메모리의 숨은 파일을 닫아요(아직 붙어 있는 페이지는 그 프로세스가 들고 있어요).
    pub fn clear(&self) {
        let slots = core::mem::take(&mut self.shms.lock().slots);
        for s in slots.into_iter().filter_map(|(_, s)| s) {
            vfs::closed(FileId::Ram(s.ino));
        }
        drop(self.mqs.lock().take_named());
    }
}

static INIT: Tables = Tables::new();

/// 지금 태스크의 IPC 이름 공간에 있는 표
struct Cur<T: 'static>(fn(&'static Tables) -> &'static IrqLock<Table<T>>);

impl<T> Cur<T> {
    fn lock(&self) -> crate::lock::IrqLockGuard<'static, Table<T>> {
        (self.0)(crate::ns::current_ipc().map_or(&INIT, |n| &n.tables)).lock()
    }
}

static SHMS: Cur<Shm> = Cur(|t| &t.shms);

/// 모든 이름 공간의 공유 메모리 표. 붙인 것은 unshare·setns로 이름 공간을 옮겨도 그대로 붙어 있어요.
fn each_shms(mut f: impl FnMut(&mut Table<Shm>)) {
    f(&mut INIT.shms.lock());
    for n in crate::ns::ipc_namespaces() {
        f(&mut n.tables.shms.lock());
    }
}

/// 끝났거나 exec한 프로세스의 붙이기를 빼고, 지운 표시가 있고 붙인 곳이 없는 조각을 치워요.
/// 숨은 파일을 닫는 일(vfs)은 락 밖에서 해요.
fn shm_sweep() {
    let mut dead: Vec<usize> = Vec::new();
    each_shms(|t| {
        for (_, slot) in t.slots.iter_mut() {
            let Some(s) = slot else { continue };
            s.attaches.retain(|&(tgid, _)| scheduler::tgid_alive(tgid));
            if s.removed && s.attaches.is_empty() {
                dead.push(s.ino);
                *slot = None;
            }
        }
    });
    for ino in dead {
        vfs::closed(FileId::Ram(ino));
    }
}

pub fn shmget(key: u64, size: u64, flags: u64) -> SysResult {
    shm_sweep();
    let key = key as i32;
    {
        let mut t = SHMS.lock();
        if let Some(id) = lookup_key(&t, key, flags, |s| s.perm.clone())? {
            let s = t.get(id as u64).unwrap();
            if size > s.size {
                return Err(SysError::Invalid);
            }
            return Ok(id as u64);
        }
    }
    if size == 0 || size > SHMMAX {
        return Err(SysError::Invalid);
    }
    // 숨은 램디스크 파일: 만들고, 열린 채로 두고, 이름은 지워요.
    let id = vfs::anon_ram_file(0o600)?;
    let FileId::Ram(ino) = id else { return Err(SysError::NoSpace) };
    if let Err(e) = vfs::set_size(id, size) {
        vfs::closed(id);
        return Err(e);
    }
    let now = now_secs();
    let mut t = SHMS.lock();
    // 그 사이에 같은 키가 생겼으면(다른 CPU) 그걸 써요.
    if key != IPC_PRIVATE {
        let found = t.iter().find(|(_, s)| s.perm.key == key).map(|(i, _)| i);
        if let Some(other) = found {
            drop(t);
            vfs::closed(id);
            return Ok(other as u64);
        }
    }
    let Some((slot, seq)) = t.reserve() else {
        drop(t);
        vfs::closed(id);
        return Err(SysError::NoSpace);
    };
    t.slots[slot].1 = Some(Shm {
        perm: Perm::new(key, flags as u32, seq),
        size,
        ino,
        atime: 0,
        dtime: 0,
        ctime: now,
        cpid: scheduler::current_tgid() as u32,
        lpid: 0,
        removed: false,
        attaches: Vec::new(),
    });
    Ok(make_id(slot, seq) as u64)
}

pub fn shmat(id: u64, addr: u64, flags: u64) -> SysResult {
    shm_sweep();
    let (ino, size) = {
        let mut t = SHMS.lock();
        let s = t.get(id).ok_or(SysError::Invalid)?;
        let want = if flags & SHM_RDONLY != 0 { 4 } else { 6 };
        if !s.perm.allows(want) {
            return Err(SysError::Access);
        }
        (s.ino, s.size)
    };
    let mut at = addr;
    if at != 0 {
        if flags & SHM_RND != 0 {
            at &= !0xfff;
        } else if at & 0xfff != 0 {
            return Err(SysError::Invalid);
        }
    }
    let prot = if flags & SHM_RDONLY != 0 { 1 } else { 3 };
    // MAP_SHARED, 주소를 줬으면 MAP_FIXED(SHM_REMAP) 또는 MAP_FIXED_NOREPLACE
    let mut mflags = 0x01;
    if at != 0 {
        mflags |= if flags & SHM_REMAP != 0 { 0x10 } else { 0x10_0000 };
    }
    let got = crate::linux::mmap_file(at, size, prot, mflags, Some(FileId::Ram(ino)), 0).map_err(|e| if e == SysError::Exists { SysError::Invalid } else { e })?;
    let me = scheduler::current_tgid();
    let mut t = SHMS.lock();
    if let Some(s) = t.get(id) {
        s.attaches.push((me, got));
        s.atime = now_secs();
        s.lpid = me as u32;
    }
    Ok(got)
}

pub fn shmdt(addr: u64) -> SysResult {
    let me = scheduler::current_tgid();
    let size = {
        let mut found = None;
        each_shms(|t| for (_, slot) in t.slots.iter_mut() {
            let Some(s) = slot else { continue };
            if found.is_some() {
                break;
            }
            if let Some(i) = s.attaches.iter().position(|&(p, a)| p == me && a == addr) {
                s.attaches.remove(i);
                s.dtime = now_secs();
                s.lpid = me as u32;
                found = Some(s.size);
            }
        });
        found.ok_or(SysError::Invalid)?
    };
    crate::linux::sys_munmap(addr, size)?;
    shm_sweep();
    Ok(0)
}

/// fork: 부모가 붙인 조각은 자식에게도 붙어 있어요(주소 공간을 나눠 가지니까요).
pub fn forked(parent: u64, child: u64) {
    each_shms(|t| for (_, slot) in t.slots.iter_mut() {
        let Some(s) = slot else { continue };
        let add: Vec<(u64, u64)> = s.attaches.iter().filter(|&&(p, _)| p == parent).map(|&(_, a)| (child, a)).collect();
        s.attaches.extend(add);
    });
}

/// exec: 주소 공간이 바뀌어 붙인 것이 다 떨어져요.
pub fn exec_dropped(tgid: u64) {
    each_shms(|t| for (_, slot) in t.slots.iter_mut() {
        if let Some(s) = slot {
            s.attaches.retain(|&(p, _)| p != tgid);
        }
    });
}

pub fn shmctl(id: u64, cmd: u64, buf: u64) -> SysResult {
    shm_sweep();
    let cmd = cmd & 0xff; // musl은 IPC_64(0x100)를 붙여 불러요.
    match cmd {
        IPC_INFO => {
            // struct shminfo: shmmax, shmmin, shmmni, shmseg, shmall, 그리고 빈 칸 4개(ulong)
            let mut b = [0u8; 72];
            let vals = [SHMMAX, 1, MAX_IDS as u64, MAX_IDS as u64, SHMMAX / 4096];
            for (i, v) in vals.iter().enumerate() {
                b[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
            }
            crate::linux::write_user(buf, &b)?;
            return Ok(SHMS.lock().max_slot() as u64);
        }
        SHM_INFO => {
            // struct shm_info: int used_ids, ulong shm_tot, shm_rss, shm_swp, swap_attempts, swap_successes
            let t = SHMS.lock();
            let tot: u64 = t.iter().map(|(_, s)| s.size.div_ceil(4096)).sum();
            let mut b = [0u8; 48];
            b[0..4].copy_from_slice(&(t.count() as u32).to_le_bytes());
            b[8..16].copy_from_slice(&tot.to_le_bytes());
            b[16..24].copy_from_slice(&tot.to_le_bytes());
            let max = t.max_slot();
            drop(t);
            crate::linux::write_user(buf, &b)?;
            return Ok(max as u64);
        }
        _ => {}
    }
    let mut t = SHMS.lock();
    let (real_id, s) = if cmd == SHM_STAT || cmd == SHM_STAT_ANY {
        let (rid, s) = t.get_slot(id).ok_or(SysError::Invalid)?;
        (rid, s)
    } else {
        (id as i32, t.get(id).ok_or(SysError::Invalid)?)
    };
    match cmd {
        IPC_STAT | SHM_STAT | SHM_STAT_ANY => {
            if cmd != SHM_STAT_ANY && !s.perm.allows(4) {
                return Err(SysError::Access);
            }
            // struct shmid64_ds (112바이트)
            let mut b = [0u8; 112];
            let mut p = s.perm.clone();
            if s.removed {
                p.mode |= 0o1000; // SHM_DEST
                p.key = IPC_PRIVATE;
            }
            b[0..48].copy_from_slice(&p.bytes());
            b[48..56].copy_from_slice(&s.size.to_le_bytes());
            b[56..64].copy_from_slice(&s.atime.to_le_bytes());
            b[64..72].copy_from_slice(&s.dtime.to_le_bytes());
            b[72..80].copy_from_slice(&s.ctime.to_le_bytes());
            b[80..84].copy_from_slice(&s.cpid.to_le_bytes());
            b[84..88].copy_from_slice(&s.lpid.to_le_bytes());
            b[88..96].copy_from_slice(&(s.attaches.len() as u64).to_le_bytes());
            drop(t);
            crate::linux::write_user(buf, &b)?;
            Ok(if cmd == IPC_STAT { 0 } else { real_id as u64 })
        }
        IPC_SET => {
            if !s.perm.owner() {
                return Err(SysError::Perm);
            }
            drop(t);
            let b = crate::syscall::user_bytes(buf, 48)?.to_vec();
            let mut t = SHMS.lock();
            if let Some(s) = t.get(id) {
                s.perm.set_from(&b);
                s.ctime = now_secs();
            }
            Ok(0)
        }
        IPC_RMID => {
            if !s.perm.owner() {
                return Err(SysError::Perm);
            }
            s.removed = true;
            s.ctime = now_secs();
            drop(t);
            shm_sweep();
            Ok(0)
        }
        // SHM_LOCK(11), SHM_UNLOCK(12): 스왑이 없어서 할 일이 없어요.
        11 | 12 => Ok(0),
        _ => Err(SysError::Invalid),
    }
}

// ---- 세마포어 ------------------------------------------------------------------------------------

struct SemSet {
    perm: Perm,
    vals: Vec<u16>,
    pids: Vec<u32>,
    /// 줄어들기를 기다리는 수, 0이 되기를 기다리는 수(GETNCNT, GETZCNT)
    ncnt: Vec<u32>,
    zcnt: Vec<u32>,
    otime: u64,
    ctime: u64,
    wait_id: u64,
}

static SEMS: Cur<SemSet> = Cur(|t| &t.sems);

pub fn semget(key: u64, nsems: u64, flags: u64) -> SysResult {
    let key = key as i32;
    let mut t = SEMS.lock();
    if let Some(id) = lookup_key(&t, key, flags, |s| s.perm.clone())? {
        if nsems > t.get(id as u64).unwrap().vals.len() as u64 {
            return Err(SysError::Invalid);
        }
        return Ok(id as u64);
    }
    if nsems == 0 || nsems > SEMMSL {
        return Err(SysError::Invalid);
    }
    let (slot, seq) = t.reserve().ok_or(SysError::NoSpace)?;
    let n = nsems as usize;
    t.slots[slot].1 = Some(SemSet {
        perm: Perm::new(key, flags as u32, seq),
        vals: alloc::vec![0; n],
        pids: alloc::vec![0; n],
        ncnt: alloc::vec![0; n],
        zcnt: alloc::vec![0; n],
        otime: 0,
        ctime: now_secs(),
        wait_id: crate::pipe::new_wait_id(),
    });
    Ok(make_id(slot, seq) as u64)
}

/// semop / semtimedop. timeout_ns가 Some이면 그만큼만 기다려요.
pub fn semop(id: u64, sops: u64, nsops: u64, timeout_ns: Option<u64>) -> SysResult {
    if nsops == 0 {
        return Err(SysError::Invalid);
    }
    if nsops > SEMOPM {
        return Err(SysError::TooBig);
    }
    let raw_ops = crate::syscall::user_bytes(sops, nsops * 6)?.to_vec();
    let ops: Vec<(usize, i16, u16)> = raw_ops
        .chunks(6)
        .map(|c| (u16::from_le_bytes([c[0], c[1]]) as usize, i16::from_le_bytes([c[2], c[3]]), u16::from_le_bytes([c[4], c[5]])))
        .collect();
    let alter = ops.iter().any(|o| o.1 != 0);
    let deadline = timeout_ns.map(|ns| crate::anonfd::now_tick().saturating_add(crate::clock::ticks_for(ns)));
    let me = scheduler::current_tgid() as u32;
    loop {
        let seq = scheduler::poll_seq();
        let wait_id;
        let blocked_on;
        {
            let mut t = SEMS.lock();
            let s = match t.get(id) {
                Some(s) => s,
                None => return Err(SysError::IdRemoved),
            };
            if !s.perm.allows(if alter { 2 } else { 4 }) {
                return Err(SysError::Access);
            }
            if ops.iter().any(|o| o.0 >= s.vals.len()) {
                return Err(SysError::FileTooBig);
            }
            // 모두 되거나 하나도 안 되거나: 복사본에 해 보고 다 되면 옮겨요.
            let mut vals = s.vals.clone();
            let mut block: Option<(usize, bool)> = None;
            for &(num, op, flg) in &ops {
                let v = vals[num] as i32;
                if op > 0 {
                    if v + op as i32 > SEMVMX {
                        return Err(SysError::Range);
                    }
                    vals[num] = (v + op as i32) as u16;
                } else if op < 0 {
                    if v >= -(op as i32) {
                        vals[num] = (v + op as i32) as u16;
                    } else {
                        if flg as u64 & IPC_NOWAIT != 0 {
                            return Err(SysError::Again);
                        }
                        block = Some((num, false));
                        break;
                    }
                } else if v != 0 {
                    if flg as u64 & IPC_NOWAIT != 0 {
                        return Err(SysError::Again);
                    }
                    block = Some((num, true));
                    break;
                }
            }
            match block {
                None => {
                    let changed = vals != s.vals;
                    s.vals = vals;
                    for &(num, _, _) in &ops {
                        s.pids[num] = me;
                    }
                    s.otime = now_secs();
                    let w = s.wait_id;
                    drop(t);
                    if changed {
                        scheduler::wake_pipe_waiters(w);
                    }
                    return Ok(0);
                }
                Some((num, zero)) => {
                    if zero { s.zcnt[num] += 1 } else { s.ncnt[num] += 1 }
                    wait_id = s.wait_id;
                    blocked_on = (num, zero);
                }
            }
        }
        let now = crate::anonfd::now_tick();
        let mut stop: Option<SysError> = None;
        if deadline.is_some_and(|d| now >= d) {
            stop = Some(SysError::Again);
        } else if scheduler::signal_pending() {
            stop = Some(SysError::Interrupted);
        } else {
            if let Some(d) = deadline {
                crate::anonfd::wake_at(d, wait_id);
            }
            scheduler::wait_for_pipe(wait_id, seq);
        }
        // 기다리는 수를 되돌려요(그 사이에 지워졌을 수도 있어요).
        let mut t = SEMS.lock();
        if let Some(s) = t.get(id) {
            let (num, zero) = blocked_on;
            if zero { s.zcnt[num] = s.zcnt[num].saturating_sub(1) } else { s.ncnt[num] = s.ncnt[num].saturating_sub(1) }
        } else {
            return Err(SysError::IdRemoved);
        }
        drop(t);
        if let Some(e) = stop {
            return Err(e);
        }
    }
}

pub fn semctl(id: u64, num: u64, cmd: u64, arg: u64) -> SysResult {
    let cmd = cmd & 0xff;
    if cmd == IPC_INFO || cmd == SEM_INFO {
        // struct seminfo: semmap, semmni, semmns, semmnu, semmsl, semopm, semume, semusz, semvmx, semaem (int 10개)
        let t = SEMS.lock();
        let used = t.count() as i32;
        let total: i32 = t.iter().map(|(_, s)| s.vals.len() as i32).sum();
        let max = t.max_slot();
        drop(t);
        let vals: [i32; 10] = if cmd == SEM_INFO {
            [MAX_IDS as i32, MAX_IDS as i32, i32::MAX, used, SEMMSL as i32, SEMOPM as i32, used, total, SEMVMX, 0]
        } else {
            [MAX_IDS as i32, MAX_IDS as i32, i32::MAX, MAX_IDS as i32, SEMMSL as i32, SEMOPM as i32, MAX_IDS as i32, 20, SEMVMX, SEMVMX]
        };
        let mut b = [0u8; 40];
        for (i, v) in vals.iter().enumerate() {
            b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        crate::linux::write_user(arg, &b)?;
        return Ok(max as u64);
    }
    let mut t = SEMS.lock();
    let (real_id, s) = if cmd == SEM_STAT || cmd == SEM_STAT_ANY {
        t.get_slot(id).ok_or(SysError::Invalid)?
    } else {
        (id as i32, t.get(id).ok_or(SysError::Invalid)?)
    };
    let n = s.vals.len();
    let needs_num = matches!(cmd, GETVAL | GETPID | GETNCNT | GETZCNT | SETVAL);
    if needs_num && num as usize >= n {
        return Err(SysError::Invalid);
    }
    let i = num as usize;
    match cmd {
        GETVAL | GETPID | GETNCNT | GETZCNT | GETALL | IPC_STAT | SEM_STAT if !s.perm.allows(4) => Err(SysError::Access),
        SETVAL | SETALL if !s.perm.allows(2) => Err(SysError::Access),
        GETVAL => Ok(s.vals[i] as u64),
        GETPID => Ok(s.pids[i] as u64),
        GETNCNT => Ok(s.ncnt[i] as u64),
        GETZCNT => Ok(s.zcnt[i] as u64),
        GETALL => {
            let b: Vec<u8> = s.vals.iter().flat_map(|v| v.to_le_bytes()).collect();
            drop(t);
            crate::linux::write_user(arg, &b)?;
            Ok(0)
        }
        SETVAL => {
            let v = arg as i32;
            if !(0..=SEMVMX).contains(&v) {
                return Err(SysError::Range);
            }
            s.vals[i] = v as u16;
            s.pids[i] = scheduler::current_tgid() as u32;
            s.ctime = now_secs();
            let w = s.wait_id;
            drop(t);
            scheduler::wake_pipe_waiters(w);
            Ok(0)
        }
        SETALL => {
            drop(t);
            let b = crate::syscall::user_bytes(arg, n as u64 * 2)?.to_vec();
            let vals: Vec<u16> = b.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            if vals.iter().any(|&v| v as i32 > SEMVMX) {
                return Err(SysError::Range);
            }
            let mut t = SEMS.lock();
            let s = t.get(id).ok_or(SysError::Invalid)?;
            s.vals = vals;
            s.ctime = now_secs();
            let w = s.wait_id;
            drop(t);
            scheduler::wake_pipe_waiters(w);
            Ok(0)
        }
        IPC_STAT | SEM_STAT | SEM_STAT_ANY => {
            // struct semid64_ds (104바이트)
            let mut b = [0u8; 104];
            b[0..48].copy_from_slice(&s.perm.bytes());
            b[48..56].copy_from_slice(&s.otime.to_le_bytes());
            b[64..72].copy_from_slice(&s.ctime.to_le_bytes());
            b[80..88].copy_from_slice(&(n as u64).to_le_bytes());
            drop(t);
            crate::linux::write_user(arg, &b)?;
            Ok(if cmd == IPC_STAT { 0 } else { real_id as u64 })
        }
        IPC_SET => {
            if !s.perm.owner() {
                return Err(SysError::Perm);
            }
            drop(t);
            let b = crate::syscall::user_bytes(arg, 48)?.to_vec();
            let mut t = SEMS.lock();
            if let Some(s) = t.get(id) {
                s.perm.set_from(&b);
                s.ctime = now_secs();
            }
            Ok(0)
        }
        IPC_RMID => {
            if !s.perm.owner() {
                return Err(SysError::Perm);
            }
            let w = s.wait_id;
            crate::anonfd::forget(w);
            t.remove(id);
            drop(t);
            scheduler::wake_pipe_waiters(w); // 기다리던 쪽은 EIDRM을 받아요.
            Ok(0)
        }
        _ => Err(SysError::Invalid),
    }
}

// ---- 메시지 큐 ---------------------------------------------------------------------------------

struct MsgQ {
    perm: Perm,
    msgs: VecDeque<(i64, Vec<u8>)>,
    bytes: u64,
    qbytes: u64,
    stime: u64,
    rtime: u64,
    ctime: u64,
    lspid: u32,
    lrpid: u32,
    wait_id: u64,
}

static MSGS: Cur<MsgQ> = Cur(|t| &t.msgs);

pub fn msgget(key: u64, flags: u64) -> SysResult {
    let key = key as i32;
    let mut t = MSGS.lock();
    if let Some(id) = lookup_key(&t, key, flags, |q| q.perm.clone())? {
        return Ok(id as u64);
    }
    let (slot, seq) = t.reserve().ok_or(SysError::NoSpace)?;
    t.slots[slot].1 = Some(MsgQ {
        perm: Perm::new(key, flags as u32, seq),
        msgs: VecDeque::new(),
        bytes: 0,
        qbytes: MSGMNB,
        stime: 0,
        rtime: 0,
        ctime: now_secs(),
        lspid: 0,
        lrpid: 0,
        wait_id: crate::pipe::new_wait_id(),
    });
    Ok(make_id(slot, seq) as u64)
}

pub fn msgsnd(id: u64, ptr: u64, size: u64, flags: u64) -> SysResult {
    if size > MSGMAX {
        return Err(SysError::Invalid);
    }
    let mtype = crate::linux::read_u64(ptr)? as i64;
    if mtype <= 0 {
        return Err(SysError::Invalid);
    }
    let data = crate::syscall::user_bytes(ptr + 8, size)?.to_vec();
    loop {
        let seq = scheduler::poll_seq();
        let wait_id = {
            let mut t = MSGS.lock();
            let q = match t.get(id) {
                Some(q) => q,
                None => return Err(SysError::IdRemoved),
            };
            if !q.perm.allows(2) {
                return Err(SysError::Access);
            }
            // (46단계) 빈 메시지도 자리를 차지하니 수에도 같은 한도를 둬요(리눅스와 같아요).
            if q.bytes + size <= q.qbytes && (q.msgs.len() as u64) < q.qbytes {
                q.bytes += size;
                q.msgs.push_back((mtype, data));
                q.stime = now_secs();
                q.lspid = scheduler::current_tgid() as u32;
                let w = q.wait_id;
                drop(t);
                scheduler::wake_pipe_waiters(w);
                return Ok(0);
            }
            if flags & IPC_NOWAIT != 0 {
                return Err(SysError::Again);
            }
            q.wait_id
        };
        if scheduler::signal_pending() {
            return Err(SysError::Interrupted);
        }
        scheduler::wait_for_pipe(wait_id, seq);
    }
}

pub fn msgrcv(id: u64, ptr: u64, size: u64, typ: i64, flags: u64) -> SysResult {
    if (size as i64) < 0 {
        return Err(SysError::Invalid);
    }
    if flags & MSG_COPY != 0 {
        return Err(SysError::Invalid);
    }
    let pick = |msgs: &VecDeque<(i64, Vec<u8>)>| -> Option<usize> {
        if typ == 0 {
            return if msgs.is_empty() { None } else { Some(0) };
        }
        if typ > 0 {
            return msgs.iter().position(|(t, _)| if flags & MSG_EXCEPT != 0 { *t != typ } else { *t == typ });
        }
        // 음수: |typ| 이하 중 가장 작은 종류(같으면 먼저 온 것)
        let lim = typ.unsigned_abs() as i64;
        let mut best: Option<usize> = None;
        for (i, (t, _)) in msgs.iter().enumerate() {
            if *t <= lim && best.is_none_or(|b| *t < msgs[b].0) {
                best = Some(i);
            }
        }
        best
    };
    loop {
        let seq = scheduler::poll_seq();
        let wait_id = {
            let mut t = MSGS.lock();
            let q = match t.get(id) {
                Some(q) => q,
                None => return Err(SysError::IdRemoved),
            };
            if !q.perm.allows(4) {
                return Err(SysError::Access);
            }
            if let Some(i) = pick(&q.msgs) {
                let len = q.msgs[i].1.len() as u64;
                if len > size && flags & MSG_NOERROR == 0 {
                    return Err(SysError::TooBig);
                }
                let (mtype, data) = q.msgs.remove(i).unwrap();
                q.bytes -= len;
                q.rtime = now_secs();
                q.lrpid = scheduler::current_tgid() as u32;
                let w = q.wait_id;
                drop(t);
                let n = (len.min(size)) as usize;
                let mut out = Vec::with_capacity(8 + n);
                out.extend_from_slice(&mtype.to_le_bytes());
                out.extend_from_slice(&data[..n]);
                crate::linux::write_user(ptr, &out)?;
                scheduler::wake_pipe_waiters(w);
                return Ok(n as u64);
            }
            if flags & IPC_NOWAIT != 0 {
                return Err(SysError::NoMsg);
            }
            q.wait_id
        };
        if scheduler::signal_pending() {
            return Err(SysError::Interrupted);
        }
        scheduler::wait_for_pipe(wait_id, seq);
    }
}

pub fn msgctl(id: u64, cmd: u64, buf: u64) -> SysResult {
    let cmd = cmd & 0xff;
    if cmd == IPC_INFO || cmd == MSG_INFO {
        // struct msginfo: msgpool, msgmap, msgmax, msgmnb, msgmni, msgssz, msgtql(int), msgseg(ushort)
        let t = MSGS.lock();
        let used = t.count() as i32;
        let qnum: i32 = t.iter().map(|(_, q)| q.msgs.len() as i32).sum();
        let qbytes: i32 = t.iter().map(|(_, q)| q.bytes as i32).sum();
        let max = t.max_slot();
        drop(t);
        let vals: [i32; 7] = if cmd == MSG_INFO {
            [used, qnum, MSGMAX as i32, MSGMNB as i32, MAX_IDS as i32, 16, qbytes]
        } else {
            [MAX_IDS as i32 * MSGMNB as i32 / 1024, MAX_IDS as i32, MSGMAX as i32, MSGMNB as i32, MAX_IDS as i32, 16, i32::MAX]
        };
        let mut b = [0u8; 32];
        for (i, v) in vals.iter().enumerate() {
            b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        b[28..30].copy_from_slice(&0xffffu16.to_le_bytes());
        crate::linux::write_user(buf, &b)?;
        return Ok(max as u64);
    }
    let mut t = MSGS.lock();
    let (real_id, q) = if cmd == MSG_STAT || cmd == MSG_STAT_ANY {
        t.get_slot(id).ok_or(SysError::Invalid)?
    } else {
        (id as i32, t.get(id).ok_or(SysError::Invalid)?)
    };
    match cmd {
        IPC_STAT | MSG_STAT | MSG_STAT_ANY => {
            if cmd != MSG_STAT_ANY && !q.perm.allows(4) {
                return Err(SysError::Access);
            }
            // struct msqid64_ds (120바이트)
            let mut b = [0u8; 120];
            b[0..48].copy_from_slice(&q.perm.bytes());
            b[48..56].copy_from_slice(&q.stime.to_le_bytes());
            b[56..64].copy_from_slice(&q.rtime.to_le_bytes());
            b[64..72].copy_from_slice(&q.ctime.to_le_bytes());
            b[72..80].copy_from_slice(&q.bytes.to_le_bytes());
            b[80..88].copy_from_slice(&(q.msgs.len() as u64).to_le_bytes());
            b[88..96].copy_from_slice(&q.qbytes.to_le_bytes());
            b[96..100].copy_from_slice(&q.lspid.to_le_bytes());
            b[100..104].copy_from_slice(&q.lrpid.to_le_bytes());
            drop(t);
            crate::linux::write_user(buf, &b)?;
            Ok(if cmd == IPC_STAT { 0 } else { real_id as u64 })
        }
        IPC_SET => {
            if !q.perm.owner() {
                return Err(SysError::Perm);
            }
            drop(t);
            let b = crate::syscall::user_bytes(buf, 96)?.to_vec();
            let qbytes = u64::from_le_bytes(b[88..96].try_into().unwrap());
            let mut t = MSGS.lock();
            let q = t.get(id).ok_or(SysError::Invalid)?;
            if qbytes > MSGMNB && vfs::cred().euid != 0 {
                return Err(SysError::Perm);
            }
            q.perm.set_from(&b);
            q.qbytes = qbytes;
            q.ctime = now_secs();
            let w = q.wait_id;
            drop(t);
            scheduler::wake_pipe_waiters(w);
            Ok(0)
        }
        IPC_RMID => {
            if !q.perm.owner() {
                return Err(SysError::Perm);
            }
            let w = q.wait_id;
            t.remove(id);
            drop(t);
            scheduler::wake_pipe_waiters(w);
            Ok(0)
        }
        _ => Err(SysError::Invalid),
    }
}

/// /proc/sysvipc/shm, sem, msg (ipcs가 먼저 보는 곳은 아니지만 사람이 보기 좋아요)
pub fn proc_text(which: &str) -> alloc::string::String {
    use alloc::format;
    let mut s = alloc::string::String::new();
    match which {
        "shm" => {
            s += "       key      shmid perms                  size  cpid  lpid nattch   uid   gid  cuid  cgid      atime      dtime      ctime\n";
            for (id, x) in SHMS.lock().iter() {
                s += &format!(
                    "{:>10} {:>10}  {:>4o} {:>21} {:>5} {:>5} {:>6} {:>5} {:>5} {:>5} {:>5} {:>10} {:>10} {:>10}\n",
                    x.perm.key, id, x.perm.mode, x.size, x.cpid, x.lpid, x.attaches.len(), x.perm.uid, x.perm.gid, x.perm.cuid, x.perm.cgid, x.atime, x.dtime, x.ctime
                );
            }
        }
        "sem" => {
            s += "       key      semid perms      nsems   uid   gid  cuid  cgid      otime      ctime\n";
            for (id, x) in SEMS.lock().iter() {
                s += &format!(
                    "{:>10} {:>10}  {:>4o} {:>10} {:>5} {:>5} {:>5} {:>5} {:>10} {:>10}\n",
                    x.perm.key, id, x.perm.mode, x.vals.len(), x.perm.uid, x.perm.gid, x.perm.cuid, x.perm.cgid, x.otime, x.ctime
                );
            }
        }
        _ => {
            s += "       key      msqid perms      cbytes       qnum lspid lrpid   uid   gid  cuid  cgid      stime      rtime      ctime\n";
            for (id, x) in MSGS.lock().iter() {
                s += &format!(
                    "{:>10} {:>10}  {:>4o}  {:>10} {:>10} {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} {:>10} {:>10} {:>10}\n",
                    x.perm.key, id, x.perm.mode, x.bytes, x.msgs.len(), x.lspid, x.lrpid, x.perm.uid, x.perm.gid, x.perm.cuid, x.perm.cgid, x.stime, x.rtime, x.ctime
                );
            }
        }
    }
    s
}
