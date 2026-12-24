//! (20단계) AF_UNIX 소켓: 같은 컴퓨터 안의 프로그램끼리 쓰는 소켓이에요.
//!
//! - 모양: SOCK_STREAM(바이트 흐름), SOCK_DGRAM(데이터그램), SOCK_SEQPACKET(경계가 있는 연결)
//! - 이름: 파일 경로(bind가 S_IFSOCK 파일을 만들어요), 추상 이름(맨 앞이 0바이트), 이름 없음
//! - socketpair, listen/accept/connect, shutdown
//! - SCM_RIGHTS(열린 파일 번호를 다른 프로세스에 건네기), SO_PEERCRED(상대의 pid/uid/gid)
//!
//! 소켓 하나는 `Unix` 하나예요. 받은 데이터는 받는 쪽의 rx 줄에 쌓이고, 기다리기/깨우기는
//! 파이프와 같은 방법(wait_for_pipe / wake_pipe_waiters, 소켓마다 번호 하나)을 써요.
//! AF_UNIX 시스템 호출은 큰 커널 잠금(BKL) 안에서 돌아요(파일 이름과 파일 번호 표를 만지니까요).
//! 상태는 소켓마다 락 하나로 지키고, 두 소켓의 락을 한꺼번에 쥐지 않아요.

use crate::lock::{IrqLock, LockClass};
use crate::scheduler;
use crate::syscall::{self, SysError, SysResult};
use crate::task::Fd;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;

pub static UNIX_CLASS: LockClass = LockClass::new("unix", crate::lock::rank::UNIX);
pub static UNIX_NAMES_CLASS: LockClass = LockClass::new("unix-names", crate::lock::rank::UNIX_NAMES);

pub const SOCK_STREAM: u32 = 1;
pub const SOCK_DGRAM: u32 = 2;
pub const SOCK_SEQPACKET: u32 = 5;

const AF_UNIX: u16 = 1;
/// 받는 쪽 줄에 쌓아 둘 수 있는 바이트 수(이만큼 차면 보내는 쪽이 기다려요)
const RX_LIMIT: usize = 212_992;
/// 데이터그램 하나의 최대 크기
const DGRAM_MAX: usize = 65_536;
/// (46단계) 받는 쪽 줄에 쌓아 둘 수 있는 메시지 수: 빈(0바이트) 메시지도 커널 메모리를 쓰니까요.
const RX_COUNT: usize = 1024;
/// 메시지 하나에 실어 보낼 수 있는 파일 번호 수(리눅스 SCM_MAX_FD)
const MAX_FDS: usize = 253;

const MSG_PEEK: u64 = 0x2;
const MSG_TRUNC: u32 = 0x20;
const MSG_CTRUNC: u32 = 0x8;
const MSG_DONTWAIT: u64 = 0x40;
const MSG_WAITALL: u64 = 0x100;
const MSG_NOSIGNAL: u64 = 0x4000;
const MSG_CMSG_CLOEXEC: u64 = 0x4000_0000;

const SOL_SOCKET: i32 = 1;
const SCM_RIGHTS: i32 = 1;
const SCM_CREDENTIALS: i32 = 2;

/// 보낸 프로세스(pid, uid, gid)
#[derive(Clone, Copy, Default)]
pub struct Ucred {
    pub pid: u32,
    pub uid: u32,
    pub gid: u32,
}

impl Ucred {
    fn current() -> Ucred {
        scheduler::with_current(|t| Ucred { pid: t.tgid as u32, uid: t.cred.euid, gid: t.cred.egid })
    }
}

struct Msg {
    data: Vec<u8>,
    /// SCM_RIGHTS로 건넨 열린 파일들(받는 쪽이 꺼내면 새 번호를 받아요)
    fds: Vec<Fd>,
    /// 그 파일들을 보낸 사용자의 몫(메시지가 사라지거나 파일을 꺼내면 돌려줘요)
    flight: Option<Flight>,
    /// 보낸 소켓의 이름(데이터그램, recvfrom이 돌려줘요)
    from: Vec<u8>,
    cred: Ucred,
}

#[derive(Default)]
struct St {
    rx: VecDeque<Msg>,
    rx_bytes: usize,
    /// 연결된 상대(스트림/시퀀스 패킷), 또는 connect로 정한 기본 받는 곳(데이터그램)
    peer: Option<Arc<Unix>>,
    connected: bool,
    /// 내 이름(sockaddr_un의 sun_path 부분: 경로면 끝에 0, 추상이면 맨 앞이 0). 비었으면 이름 없음.
    name: Vec<u8>,
    /// 이름 장부의 열쇠(닫을 때 지워요)
    key: Option<Vec<u8>>,
    listening: bool,
    backlog: usize,
    /// accept를 기다리는 연결(서버 쪽 소켓들)
    pending: VecDeque<Arc<Unix>>,
    /// 상대가 닫았거나 쓰기를 닫았어요: 다 읽고 나면 0(파일 끝)
    eof: bool,
    shut_rd: bool,
    shut_wr: bool,
    closed: bool,
    /// 상대가 connect/socketpair 때의 신원(SO_PEERCRED)
    peer_cred: Ucred,
    /// listen 때(또는 만들 때) 나의 신원: 연결해 온 쪽이 SO_PEERCRED로 봐요
    my_cred: Ucred,
    passcred: bool,
}

pub struct Unix {
    /// 기다리기/깨우기 번호(파이프와 같은 번호 공간)
    pub id: u64,
    pub ty: u32,
    st: IrqLock<St>,
}

/// (46단계) 보냈지만 아직 안 받은 파일 번호 수: (uid, 수). 소켓끼리 서로를 건네면 아무도 못 닫는 고리가 생길 수 있어서,
/// 사용자마다 한도(RLIMIT_NOFILE)를 둬요. 리눅스도 같은 까닭으로 ETOOMANYREFS를 줘요.
static FLYING: IrqLock<Vec<(u32, usize)>> = IrqLock::new(Vec::new());

struct Flight {
    uid: u32,
    n: usize,
}

impl Flight {
    fn new(n: usize) -> Result<Option<Flight>, SysError> {
        if n == 0 {
            return Ok(None);
        }
        let (uid, root) = scheduler::with_current(|t| (t.cred.uid, t.cred.euid == 0));
        let limit = crate::rlimit::current(crate::rlimit::NOFILE) as usize;
        let mut all = FLYING.lock();
        let i = all.iter().position(|e| e.0 == uid).unwrap_or_else(|| {
            all.push((uid, 0));
            all.len() - 1
        });
        if all[i].1 > limit && !root {
            return Err(SysError::TooManyRefs);
        }
        all[i].1 += n;
        Ok(Some(Flight { uid, n }))
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        let mut all = FLYING.lock();
        if let Some(i) = all.iter().position(|e| e.0 == self.uid) {
            all[i].1 -= self.n;
            if all[i].1 == 0 {
                all.swap_remove(i);
            }
        }
    }
}

/// (46단계) 닫힌 소켓에 남아 있던 메시지들을 버려요. 메시지 안에 소켓이, 그 소켓 안에 또 소켓이 들어 있을 수 있어서,
/// 버리는 도중에 또 불리면 줄에 넣기만 하고 돌아가요. 그래서 몇 겹이든 커널 스택을 더 쓰지 않아요.
fn bury(rx: VecDeque<Msg>) {
    static GRAVE: IrqLock<(bool, Vec<Msg>)> = IrqLock::new((false, Vec::new()));
    {
        let mut g = GRAVE.lock();
        g.1.extend(rx);
        if g.0 {
            return;
        }
        g.0 = true;
    }
    loop {
        let next = {
            let mut g = GRAVE.lock();
            let m = g.1.pop();
            g.0 = m.is_some();
            m
        };
        match next {
            Some(m) => drop(m), // 락 밖에서
            None => return,
        }
    }
}

/// 이름 장부: 열쇠 → 소켓. 경로 이름은 "P" + 아이노드 열쇠, 추상 이름은 "A" + 이름.
static NAMES: IrqLock<BTreeMap<Vec<u8>, Weak<Unix>>> = IrqLock::named(&UNIX_NAMES_CLASS, BTreeMap::new());

impl Unix {
    pub fn new(ty: u32) -> Arc<Unix> {
        let st = St { my_cred: Ucred::current(), ..St::default() };
        Arc::new(Unix { id: crate::pipe::new_wait_id(), ty, st: IrqLock::named(&UNIX_CLASS, st) })
    }

    fn stream_like(&self) -> bool {
        self.ty != SOCK_DGRAM
    }
}

fn wake(u: &Unix) {
    scheduler::wake_pipe_waiters(u.id);
}

/// 될 때까지 기다려요(파이프처럼). check가 None이면 아직이에요.
fn wait_on<T>(id: u64, nonblock: bool, mut check: impl FnMut() -> Option<Result<T, SysError>>) -> Result<T, SysError> {
    loop {
        let seq = scheduler::poll_seq();
        if let Some(r) = check() {
            return r;
        }
        if nonblock {
            return Err(SysError::Again);
        }
        if scheduler::signal_pending() {
            return Err(SysError::Interrupted);
        }
        scheduler::wait_for_pipe(id, seq);
    }
}

fn broken(flags: u64) -> SysError {
    if flags & MSG_NOSIGNAL == 0 {
        scheduler::signal_self(scheduler::SIGPIPE);
    }
    SysError::Pipe
}

// ---------------------------------------------------------------------------
// 주소(struct sockaddr_un: u16 종류 | 이름 최대 108바이트)
// ---------------------------------------------------------------------------

enum Addr {
    /// 이름 없음(주소 길이가 2)
    Unnamed,
    Path(alloc::string::String),
    Abstract(Vec<u8>),
}

fn read_addr(ptr: u64, len: u64) -> Result<Addr, SysError> {
    if len < 2 || len > 110 {
        return Err(SysError::Invalid);
    }
    let b = syscall::user_bytes(ptr, len)?;
    if u16::from_le_bytes([b[0], b[1]]) != AF_UNIX {
        return Err(SysError::Invalid);
    }
    let rest = &b[2..];
    if rest.is_empty() {
        return Ok(Addr::Unnamed);
    }
    if rest[0] == 0 {
        return Ok(Addr::Abstract(rest[1..].to_vec()));
    }
    let end = rest.iter().position(|&c| c == 0).unwrap_or(rest.len());
    let path = core::str::from_utf8(&rest[..end]).map_err(|_| SysError::Invalid)?;
    if path.is_empty() {
        return Ok(Addr::Unnamed);
    }
    Ok(Addr::Path(alloc::string::String::from(path)))
}

/// 주소를 사용자에게 돌려줘요. lenp(u32)에는 버퍼 크기가 들어 있고, 진짜 길이를 다시 적어요.
fn write_addr(ptr: u64, lenp: u64, name: &[u8]) -> Result<(), SysError> {
    if ptr == 0 || lenp == 0 {
        return Ok(());
    }
    let room = u32::from_le_bytes(syscall::user_bytes(lenp, 4)?.try_into().unwrap()) as usize;
    let mut b = Vec::with_capacity(2 + name.len());
    b.extend_from_slice(&AF_UNIX.to_le_bytes());
    b.extend_from_slice(name);
    let n = room.min(b.len());
    if n > 0 {
        crate::linux::write_user(ptr, &b[..n])?;
    }
    crate::linux::write_user(lenp, &(b.len() as u32).to_le_bytes())
}

fn path_key(path: &str) -> Result<Vec<u8>, SysError> {
    let id = crate::vfs::lookup(path)?;
    let m = crate::vfs::meta(id)?;
    if m.mode & crate::vfs::S_IFMT != crate::vfs::S_IFSOCK {
        return Err(SysError::ConnRefused);
    }
    if !crate::vfs::permitted(&m, &crate::vfs::cred(), crate::vfs::W_OK) {
        return Err(SysError::Access);
    }
    let mut k = Vec::from(&b"P"[..]);
    k.extend_from_slice(&crate::linuxfs::fifo_key(id).to_le_bytes());
    Ok(k)
}

/// (46단계) 소켓 파일의 마지막 이름이 지워졌어요(linuxfs::name_gone).
pub(crate) fn name_gone(file: u64) {
    let mut k = Vec::from(&b"P"[..]);
    k.extend_from_slice(&file.to_le_bytes());
    let gone = NAMES.lock().remove(&k);
    drop(gone);
}

fn abstract_key(name: &[u8]) -> Vec<u8> {
    let mut k = Vec::from(&b"A"[..]);
    k.extend_from_slice(name);
    k
}

/// 이름으로 묶인 소켓을 찾아요.
fn find(addr: &Addr) -> Result<Arc<Unix>, SysError> {
    let key = match addr {
        Addr::Unnamed => return Err(SysError::Invalid),
        Addr::Path(p) => {
            let p = &crate::linuxfs::path_from(crate::linuxfs::AT_FDCWD, p)?; // (43단계 점검) 상대 경로는 지금 디렉터리에서
            // (38단계) 정책: 소켓 이름에 닿으려면 그 경로에 쓰기가 돼야 해요(리눅스도 소켓 파일의 w 권한을 봐요).
            crate::policy::check_path(p, true, crate::policy::Access::Write)?;
            path_key(p)?
        }
        Addr::Abstract(n) => {
            crate::policy::check_abstract(n)?;
            abstract_key(n)
        }
    };
    let target = NAMES.lock().get(&key).and_then(|w| w.upgrade());
    match target {
        Some(t) if !t.st.lock().closed => {
            let name = match addr {
                Addr::Path(p) => p.clone(),
                Addr::Abstract(n) => alloc::format!("@{}", alloc::string::String::from_utf8_lossy(n)),
                Addr::Unnamed => alloc::string::String::new(),
            };
            let pid = t.st.lock().my_cred.pid;
            crate::undo::socket_note(pid as u64, &name); // (50단계)
            Ok(t)
        }
        _ => Err(SysError::ConnRefused),
    }
}

/// 이름 없는 소켓에 추상 이름을 하나 붙여요(리눅스의 autobind: 5자리 16진수).
static AUTOBIND: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

fn autobind(u: &Arc<Unix>) {
    if !u.st.lock().name.is_empty() {
        return;
    }
    loop {
        let n = AUTOBIND.fetch_add(1, core::sync::atomic::Ordering::Relaxed) & 0xfffff;
        let text = alloc::format!("{:05x}", n);
        let key = abstract_key(text.as_bytes());
        let mut names = NAMES.lock();
        if names.get(&key).is_some_and(|w| w.strong_count() > 0) {
            continue;
        }
        names.insert(key.clone(), Arc::downgrade(u));
        drop(names);
        let mut s = u.st.lock();
        let mut name = alloc::vec![0u8];
        name.extend_from_slice(text.as_bytes());
        s.name = name;
        s.key = Some(key);
        return;
    }
}

// ---------------------------------------------------------------------------
// 시스템 호출들(socket.rs가 AF_UNIX 소켓이면 이리로 보내요)
// ---------------------------------------------------------------------------

/// socket.rs가 쓰는 주소 돌려주기
pub fn write_addr_pub(ptr: u64, lenp: u64, name: &[u8]) -> Result<(), SysError> {
    write_addr(ptr, lenp, name)
}

pub fn socketpair(ty: u32) -> (Arc<Unix>, Arc<Unix>) {
    let a = Unix::new(ty);
    let b = Unix::new(ty);
    let me = Ucred::current();
    {
        let mut s = a.st.lock();
        s.peer = Some(b.clone());
        s.connected = true;
        s.peer_cred = me;
    }
    {
        let mut s = b.st.lock();
        s.peer = Some(a.clone());
        s.connected = true;
        s.peer_cred = me;
    }
    (a, b)
}

pub fn bind(u: &Arc<Unix>, addr: u64, len: u64) -> SysResult {
    let a = read_addr(addr, len)?;
    if !u.st.lock().name.is_empty() {
        return Err(SysError::Invalid);
    }
    let (key, name) = match a {
        Addr::Unnamed => {
            autobind(u);
            return Ok(0);
        }
        Addr::Abstract(n) => {
            let key = abstract_key(&n);
            let mut name = alloc::vec![0u8];
            name.extend_from_slice(&n);
            (key, name)
        }
        Addr::Path(p) => {
            // (43단계 점검) 상대 경로는 지금 디렉터리에서 풀어요(전에는 늘 "/"에서 풀었어요). 이름은 준 그대로 기억해요.
            let id = crate::vfs::mksock(&crate::linuxfs::path_from(crate::linuxfs::AT_FDCWD, &p)?, 0o777)?;
            let mut key = Vec::from(&b"P"[..]);
            key.extend_from_slice(&crate::linuxfs::fifo_key(id).to_le_bytes());
            let mut name = Vec::from(p.as_bytes());
            name.push(0);
            (key, name)
        }
    };
    {
        let mut names = NAMES.lock();
        // (43단계 점검) 경로 이름은 방금 새로 만든 아이노드예요. 장부에 같은 번호가 있으면 이미 지운 옛 소켓 파일의
        // 번호가 다시 쓰인 것이라 덮어써요(옛 소켓은 close에서 자기 것인지 보고 지워요).
        if key[0] == b'A' && names.get(&key).is_some_and(|w| w.strong_count() > 0) {
            return Err(SysError::AddrInUse);
        }
        names.insert(key.clone(), Arc::downgrade(u));
    }
    let mut s = u.st.lock();
    s.name = name;
    s.key = Some(key);
    Ok(0)
}

pub fn listen(u: &Arc<Unix>, backlog: u64) -> SysResult {
    if !u.stream_like() {
        return Err(SysError::OpNotSupp);
    }
    let mut s = u.st.lock();
    if s.connected {
        return Err(SysError::Invalid);
    }
    if s.name.is_empty() {
        drop(s);
        autobind(u);
        s = u.st.lock();
    }
    s.listening = true;
    s.backlog = (backlog as i32).clamp(1, 4096) as usize;
    s.my_cred = Ucred::current();
    Ok(0)
}

pub fn connect(u: &Arc<Unix>, addr: u64, len: u64, nonblock: bool) -> SysResult {
    let a = read_addr(addr, len)?;
    if u.ty == SOCK_DGRAM {
        // 데이터그램: 기본 받는 곳만 정해요. AF_UNSPEC(길이 2보다 짧은 것 포함)이면 풀어요.
        if matches!(a, Addr::Unnamed) {
            u.st.lock().peer = None;
            return Ok(0);
        }
        let t = find(&a)?;
        if t.ty != SOCK_DGRAM {
            return Err(SysError::ProtoType);
        }
        let mut s = u.st.lock();
        s.peer = Some(t);
        s.peer_cred = Ucred::current();
        return Ok(0);
    }
    {
        let s = u.st.lock();
        if s.connected {
            return Err(SysError::IsConn);
        }
        if s.listening {
            return Err(SysError::Invalid);
        }
    }
    let listener = find(&a)?;
    if listener.ty != u.ty {
        return Err(SysError::ProtoType);
    }
    // 서버 쪽 소켓을 새로 만들어 listen 줄에 넣어요. accept가 꺼내 가요.
    let server = Unix::new(u.ty);
    let me = Ucred::current();
    let (lname, their) = {
        let l = listener.st.lock();
        (l.name.clone(), l.my_cred)
    };
    {
        let mut s = server.st.lock();
        s.peer = Some(u.clone());
        s.connected = true;
        s.name = lname;
        s.peer_cred = me;
        s.my_cred = their;
    }
    wait_on(listener.id, nonblock, || {
        let mut l = listener.st.lock();
        if !l.listening || l.closed || l.shut_rd {
            return Some(Err(SysError::ConnRefused));
        }
        if l.pending.len() >= l.backlog {
            return None;
        }
        l.pending.push_back(server.clone());
        Some(Ok(()))
    })?;
    {
        let mut s = u.st.lock();
        s.peer = Some(server.clone());
        s.connected = true;
        s.peer_cred = their;
    }
    wake(&listener);
    Ok(0)
}

pub fn accept(u: &Arc<Unix>, nonblock: bool) -> Result<(Arc<Unix>, Vec<u8>), SysError> {
    if !u.stream_like() {
        return Err(SysError::OpNotSupp);
    }
    let server = wait_on(u.id, nonblock, || {
        let mut s = u.st.lock();
        // (46단계) shutdown 뒤에도 이미 줄 선 연결은 꺼내 줘요.
        match s.pending.pop_front() {
            None if !s.listening || s.shut_rd => Some(Err(SysError::Invalid)),
            server => server.map(Ok),
        }
    })?;
    // 자리가 났으니 connect에서 기다리는 쪽을 깨워요.
    wake(u);
    let client = server.st.lock().peer.clone();
    let client_name = match client {
        Some(c) => c.st.lock().name.clone(),
        None => Vec::new(),
    };
    Ok((server, client_name))
}

/// 보내기. 돌려주는 값: 보낸 바이트 수
pub fn send(u: &Arc<Unix>, data: &[u8], fds: Vec<Fd>, flags: u64, nonblock: bool, to: Option<(u64, u64)>) -> SysResult {
    let nonblock = nonblock || flags & MSG_DONTWAIT != 0;
    let cred = Ucred::current();
    let target = if let Some((addr, len)) = to.filter(|_| u.ty == SOCK_DGRAM) {
        let a = read_addr(addr, len)?;
        let t = find(&a)?;
        if t.ty != SOCK_DGRAM {
            return Err(SysError::ProtoType);
        }
        t
    } else {
        let s = u.st.lock();
        if s.shut_wr {
            drop(s);
            return Err(broken(flags));
        }
        match &s.peer {
            Some(p) => p.clone(),
            // (41단계) 리눅스처럼 ENOTCONN이에요. musl의 syslog()는 이 값을 보고 /dev/log에 다시 이어요
            // (EDESTADDRREQ였을 때는 syslogd보다 먼저 뜬 klogd가 기록을 계속 버렸어요).
            None if u.ty == SOCK_DGRAM => return Err(SysError::NotConnected),
            // 이어져 있다가 상대가 닫았어요.
            None if s.connected => {
                drop(s);
                return Err(broken(flags));
            }
            None => return Err(SysError::NotConnected),
        }
    };
    let flight = Flight::new(fds.len())?;
    if u.ty == SOCK_DGRAM {
        if data.len() > DGRAM_MAX {
            return Err(SysError::MsgSize);
        }
        let unnamed = u.st.lock().name.is_empty();
        let wants_cred = target.st.lock().passcred;
        if unnamed && wants_cred {
            autobind(u);
        }
        let from = u.st.lock().name.clone();
        let mut msg = Some(Msg { data: data.to_vec(), fds, flight, from, cred });
        wait_on(target.id, nonblock, || {
            let mut t = target.st.lock();
            if t.closed || t.shut_rd {
                return Some(Err(SysError::ConnRefused));
            }
            if t.rx_bytes + data.len() > RX_LIMIT && !t.rx.is_empty() || t.rx.len() >= RX_COUNT {
                return None;
            }
            t.rx_bytes += data.len();
            t.rx.push_back(msg.take().unwrap());
            Some(Ok(()))
        })?;
        wake(&target);
        return Ok(data.len() as u64);
    }
    // 스트림/시퀀스 패킷: 상대의 줄에 넣어요. 스트림은 자리가 나는 만큼 나눠 넣어요.
    if u.ty == SOCK_SEQPACKET && data.len() > RX_LIMIT {
        return Err(SysError::MsgSize);
    }
    // (46단계) 스트림에 0바이트를 보내는 건 아무 일도 아니에요. 빈 메시지를 넣으면 받는 쪽이 파일 끝으로 알아요.
    if data.is_empty() && u.ty == SOCK_STREAM {
        return if target.st.lock().closed { Err(broken(flags)) } else { Ok(0) };
    }
    let mut done = 0usize;
    let (mut fds, mut flight) = (Some(fds), flight);
    loop {
        let r = wait_on(target.id, nonblock && done == 0, || {
            if let Err(e) = syscall::still_user(&data[done..], false) {
                return Some(Err(e));
            }
            let mut t = target.st.lock();
            if t.closed || t.shut_rd {
                return Some(Err(SysError::Pipe));
            }
            let room = RX_LIMIT.saturating_sub(t.rx_bytes);
            let need = if u.ty == SOCK_SEQPACKET { data.len() } else { (data.len() - done).min(1) };
            if room < need && !(t.rx.is_empty() && u.ty == SOCK_SEQPACKET) || t.rx.len() >= RX_COUNT {
                return None;
            }
            let take = if u.ty == SOCK_SEQPACKET { data.len() } else { room.min(data.len() - done) };
            let chunk = data[done..done + take].to_vec();
            t.rx_bytes += chunk.len();
            t.rx.push_back(Msg { data: chunk, fds: fds.take().unwrap_or_default(), flight: flight.take(), from: Vec::new(), cred });
            Some(Ok(take))
        });
        match r {
            Ok(n) => {
                done += n;
                wake(&target);
                if done >= data.len() {
                    return Ok(done as u64);
                }
                if nonblock {
                    return Ok(done as u64);
                }
            }
            Err(_) if done > 0 => return Ok(done as u64),
            Err(SysError::Pipe) => return Err(broken(flags)),
            Err(e) => return Err(e),
        }
    }
}

/// 받은 결과
pub struct Received {
    /// 버퍼에 담은 바이트 수(MSG_TRUNC 데이터그램이면 메시지의 진짜 길이는 full)
    pub n: usize,
    pub full: usize,
    pub fds: Vec<Fd>,
    pub from: Vec<u8>,
    pub cred: Option<Ucred>,
    pub truncated: bool,
}

pub fn recv(u: &Arc<Unix>, buf: &mut [u8], flags: u64, nonblock: bool) -> Result<Received, SysError> {
    let nonblock = nonblock || flags & MSG_DONTWAIT != 0;
    let peek = flags & MSG_PEEK != 0;
    if u.stream_like() {
        let s = u.st.lock();
        if !s.connected && !(u.ty == SOCK_STREAM && s.eof) {
            return Err(if s.listening { SysError::Invalid } else { SysError::NotConnected });
        }
    }
    let waitall = flags & MSG_WAITALL != 0 && u.ty == SOCK_STREAM && !peek;
    let mut got = Received { n: 0, full: 0, fds: Vec::new(), from: Vec::new(), cred: None, truncated: false };
    loop {
        let r = wait_on(u.id, nonblock || got.n > 0, || {
            if let Err(e) = syscall::still_user(buf, true) {
                return Some(Err(e));
            }
            let mut s = u.st.lock();
            let passcred = s.passcred;
            if s.rx.is_empty() {
                if s.eof || s.shut_rd || (u.stream_like() && s.peer.is_none()) {
                    return Some(Ok(true));
                }
                return None;
            }
            if u.ty != SOCK_STREAM {
                // 메시지 하나를 통째로(남는 부분은 버려요)
                let m = if peek { None } else { s.rx.pop_front() };
                let (len, data_copy, fds, from, cred) = match &m {
                    Some(m) => (m.data.len(), None, m.fds.clone(), m.from.clone(), m.cred),
                    None => {
                        let f = s.rx.front().unwrap();
                        (f.data.len(), Some(f.data.clone()), Vec::new(), f.from.clone(), f.cred)
                    }
                };
                if let Some(m) = &m {
                    s.rx_bytes -= m.data.len();
                }
                drop(s);
                let src = m.as_ref().map(|m| &m.data[..]).or(data_copy.as_deref()).unwrap();
                let n = len.min(buf.len());
                buf[..n].copy_from_slice(&src[..n]);
                got.n = n;
                got.full = len;
                got.truncated = n < len;
                got.fds = fds;
                got.from = from;
                got.cred = if passcred { Some(cred) } else { None };
                return Some(Ok(true));
            }
            // 스트림: 앞에서부터 이어 담아요. 파일 번호가 붙은 메시지를 만나면 거기서 멈춰요.
            if passcred && got.cred.is_none() {
                got.cred = s.rx.front().map(|m| m.cred);
            }
            if peek {
                for m in s.rx.iter() {
                    if got.n >= buf.len() || (!m.fds.is_empty() && got.n > 0) {
                        break;
                    }
                    let k = m.data.len().min(buf.len() - got.n);
                    buf[got.n..got.n + k].copy_from_slice(&m.data[..k]);
                    got.n += k;
                }
            } else {
                while got.n < buf.len() {
                    let Some(m) = s.rx.front_mut() else { break };
                    if !m.fds.is_empty() && (got.n > 0 || !got.fds.is_empty()) {
                        break;
                    }
                    let k = m.data.len().min(buf.len() - got.n);
                    buf[got.n..got.n + k].copy_from_slice(&m.data[..k]);
                    got.n += k;
                    got.fds.append(&mut m.fds);
                    m.flight = None;
                    m.data.drain(..k);
                    let empty = m.data.is_empty();
                    s.rx_bytes -= k;
                    if empty {
                        s.rx.pop_front();
                    } else {
                        break;
                    }
                }
            }
            Some(Ok(false))
        });
        match r {
            Ok(_) => {}
            Err(SysError::Again | SysError::Interrupted) if got.n > 0 => break,
            Err(e) => return Err(e),
        }
        if !peek {
            // 자리가 났어요: 보내려고 기다리는 쪽을 깨워요.
            wake(u);
        }
        if !waitall || got.n >= buf.len() || !got.fds.is_empty() {
            break;
        }
        let s = u.st.lock();
        if s.rx.is_empty() && (s.eof || s.shut_rd || s.peer.is_none()) {
            break;
        }
    }
    got.full = got.full.max(got.n);
    Ok(got)
}

pub fn shutdown(u: &Arc<Unix>, how: u64) -> SysResult {
    let peer = {
        let mut s = u.st.lock();
        // (46단계) 이어지지 않은 소켓도 받아 줘요(리눅스와 같아요). listen 소켓이면 그만 기다려요:
        // accept에서 자던 스레드는 EINVAL로, 새로 거는 connect는 ECONNREFUSED로 돌아가요.
        if how == 0 || how == 2 {
            s.shut_rd = true;
        }
        if how == 1 || how == 2 {
            s.shut_wr = true;
        }
        s.peer.clone()
    };
    if let Some(p) = peer.filter(|_| u.stream_like()) {
        let mut ps = p.st.lock();
        if how == 1 || how == 2 {
            ps.eof = true;
        }
        drop(ps);
        wake(&p);
    }
    wake(u);
    Ok(0)
}

/// 마지막 번호가 닫혔어요(socket.rs의 Drop이 불러요).
pub fn close(u: &Arc<Unix>) {
    let (peer, pending, key, rx) = {
        let mut s = u.st.lock();
        s.closed = true;
        s.rx_bytes = 0;
        (s.peer.take(), core::mem::take(&mut s.pending), s.key.take(), core::mem::take(&mut s.rx))
    };
    if let Some(k) = key {
        let mut names = NAMES.lock();
        if names.get(&k).is_some_and(|w| w.as_ptr() == Arc::as_ptr(u)) {
            names.remove(&k);
        }
    }
    if let Some(p) = peer.filter(|_| u.stream_like()) {
        let mut ps = p.st.lock();
        ps.eof = true;
        ps.peer = None;
        drop(ps);
        wake(&p);
    }
    // accept되지 못한 연결들: 그 상대(연결해 온 쪽)에게 끊겼다고 알려요.
    for srv in pending {
        close(&srv);
    }
    wake(u);
    // 줄에 남은 메시지(건넨 파일들 포함)는 락 밖에서 버려요.
    bury(rx);
}

pub fn getsockname(u: &Arc<Unix>, addr: u64, lenp: u64) -> SysResult {
    let name = u.st.lock().name.clone();
    write_addr(addr, lenp, &name)?;
    Ok(0)
}

pub fn getpeername(u: &Arc<Unix>, addr: u64, lenp: u64) -> SysResult {
    let peer = u.st.lock().peer.clone().ok_or(SysError::NotConnected)?;
    let name = peer.st.lock().name.clone();
    write_addr(addr, lenp, &name)?;
    Ok(0)
}

pub fn set_passcred(u: &Unix, on: bool) {
    u.st.lock().passcred = on;
}

/// getsockopt(SOL_SOCKET, ...)
pub fn sockopt(u: &Unix, name: u64) -> Option<Vec<u8>> {
    let s = u.st.lock();
    let int = |v: i32| Some(v.to_le_bytes().to_vec());
    match name {
        3 => int(u.ty as i32),                 // SO_TYPE
        4 => int(0),                           // SO_ERROR
        7 | 8 => int(RX_LIMIT as i32),         // SO_SNDBUF, SO_RCVBUF
        16 => int(s.passcred as i32),          // SO_PASSCRED
        30 => int(s.listening as i32),         // SO_ACCEPTCONN
        38 => int(0),                          // SO_PROTOCOL
        39 => int(AF_UNIX as i32),             // SO_DOMAIN
        17 => {
            // SO_PEERCRED: struct ucred { pid, uid, gid }
            if !s.connected && !(u.ty == SOCK_DGRAM && s.peer.is_some()) {
                let c = Ucred { pid: 0, uid: u32::MAX, gid: u32::MAX };
                return Some([c.pid.to_le_bytes(), c.uid.to_le_bytes(), c.gid.to_le_bytes()].concat());
            }
            let c = s.peer_cred;
            Some([c.pid.to_le_bytes(), c.uid.to_le_bytes(), c.gid.to_le_bytes()].concat())
        }
        _ => None,
    }
}

pub fn poll_bits(u: &Unix) -> u16 {
    const POLLIN: u16 = 1;
    const POLLOUT: u16 = 4;
    const POLLHUP: u16 = 0x10;
    const POLLRDHUP: u16 = 0x2000;
    let (peer, bits) = {
        let s = u.st.lock();
        let mut bits = 0;
        if s.listening {
            return match (s.pending.is_empty(), s.shut_rd, s.shut_wr) {
                (true, false, _) => 0,
                (false, false, _) => POLLIN,
                (_, true, false) => POLLIN | POLLRDHUP,
                (_, true, true) => POLLIN | POLLRDHUP | POLLHUP,
            };
        }
        if !s.rx.is_empty() || s.eof || s.shut_rd {
            bits |= POLLIN;
        }
        if s.eof || s.shut_rd {
            bits |= POLLRDHUP;
        }
        if u.stream_like() {
            if !s.connected {
                return POLLOUT | POLLHUP;
            }
            if s.peer.is_none() || (s.eof && s.shut_wr) {
                bits |= POLLHUP;
            }
        }
        (if s.shut_wr { None } else { s.peer.clone() }, bits)
    };
    let writable = match peer {
        Some(p) => {
            let ps = p.st.lock();
            ps.closed || ps.rx_bytes < RX_LIMIT && ps.rx.len() < RX_COUNT
        }
        None => u.ty == SOCK_DGRAM,
    };
    bits | if writable { POLLOUT } else { 0 }
}

/// FIONREAD
pub fn pending(u: &Unix) -> usize {
    let s = u.st.lock();
    if u.ty == SOCK_STREAM { s.rx_bytes } else { s.rx.front().map_or(0, |m| m.data.len()) }
}

// ---------------------------------------------------------------------------
// sendmsg/recvmsg의 제어 메시지(cmsg)
// ---------------------------------------------------------------------------

/// sendmsg의 제어 메시지에서 SCM_RIGHTS 파일 번호들을 꺼내요.
pub fn read_rights(control: u64, len: u64) -> Result<Vec<Fd>, SysError> {
    let mut fds = Vec::new();
    if control == 0 || len < 16 {
        return Ok(fds);
    }
    let b = syscall::user_bytes(control, len.min(64 * 1024))?;
    let mut at = 0usize;
    while at + 16 <= b.len() {
        let clen = u64::from_le_bytes(b[at..at + 8].try_into().unwrap()) as usize;
        let level = i32::from_le_bytes(b[at + 8..at + 12].try_into().unwrap());
        let ty = i32::from_le_bytes(b[at + 12..at + 16].try_into().unwrap());
        if clen < 16 || clen > b.len() - at {
            return Err(SysError::Invalid);
        }
        if level == SOL_SOCKET && ty == SCM_RIGHTS {
            for c in b[at + 16..at + clen].chunks_exact(4) {
                let fd = i32::from_le_bytes(c.try_into().unwrap());
                if fd < 0 {
                    return Err(SysError::BadFd);
                }
                fds.push(syscall::file(fd as u64)?);
                if fds.len() > MAX_FDS {
                    return Err(SysError::TooManyFiles);
                }
            }
        } else if level == SOL_SOCKET && ty == SCM_CREDENTIALS {
            // 보낸 쪽이 적은 신원은 보지 않아요. 받는 쪽은 언제나 커널이 아는 진짜 신원을 받아요.
        } else {
            return Err(SysError::Invalid);
        }
        at += (clen + 7) & !7;
    }
    Ok(fds)
}

/// recvmsg: 받은 파일들에 새 번호를 주고 제어 메시지를 써요. 돌려주는 값: (쓴 길이, 메시지 플래그)
pub fn write_control(control: u64, room: u64, fds: Vec<Fd>, cred: Option<Ucred>, flags: u64) -> Result<(u64, u32), SysError> {
    let mut out: Vec<u8> = Vec::new();
    let mut mflags = 0u32;
    let room = if control == 0 { 0 } else { room as usize };
    if let Some(c) = cred {
        if out.len() + 32 <= room {
            out.extend_from_slice(&28u64.to_le_bytes());
            out.extend_from_slice(&SOL_SOCKET.to_le_bytes());
            out.extend_from_slice(&SCM_CREDENTIALS.to_le_bytes());
            out.extend_from_slice(&c.pid.to_le_bytes());
            out.extend_from_slice(&c.uid.to_le_bytes());
            out.extend_from_slice(&c.gid.to_le_bytes());
            out.extend_from_slice(&[0u8; 4]);
        } else {
            mflags |= MSG_CTRUNC;
        }
    }
    if !fds.is_empty() {
        let fit = if room >= out.len() + 16 { (room - out.len() - 16) / 4 } else { 0 };
        let n = fds.len().min(fit);
        if n < fds.len() {
            mflags |= MSG_CTRUNC;
        }
        if n > 0 {
            let mut nums = Vec::new();
            for f in fds.into_iter().take(n) {
                let fd = syscall::alloc_fd(f)?;
                if flags & MSG_CMSG_CLOEXEC != 0 {
                    crate::linux::set_cloexec(fd, true);
                }
                nums.push(fd as i32);
            }
            let clen = 16 + 4 * nums.len();
            out.extend_from_slice(&(clen as u64).to_le_bytes());
            out.extend_from_slice(&SOL_SOCKET.to_le_bytes());
            out.extend_from_slice(&SCM_RIGHTS.to_le_bytes());
            for n in nums {
                out.extend_from_slice(&n.to_le_bytes());
            }
            while out.len() % 8 != 0 && out.len() < room {
                out.push(0);
            }
        }
    }
    if !out.is_empty() {
        crate::linux::write_user(control, &out)?;
    }
    Ok((out.len() as u64, mflags))
}

pub fn trunc_flag(truncated: bool) -> u32 {
    if truncated { MSG_TRUNC } else { 0 }
}
