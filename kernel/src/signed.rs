//! (51단계) 서명된 프로그램만 실행.
//!
//! 에이전트가 VM 안에서 무엇을 내려받거나 만들어도, 믿는 사람이 서명하지 않은 프로그램은 돌지 않게 해요.
//! 켜면 커널이 실행할 코드가 들어오는 모든 자리에서 파일을 확인해요.
//!
//! 믿는 파일(둘 중 하나)
//!   1. 부팅 램디스크(initrd)에서 온 뒤 한 번도 안 바뀐 파일. VM을 켜는 호스트가 준 것이라 믿어요(fs.rs의 image 표시).
//!      root=/dev/vdX 이고 그 장치가 통째로 읽기 전용이면 그 루트 디스크의 파일도요.
//!   2. 내용의 SHA-256이 "서명된 파일 목록"에 있는 파일. 경로와 이름은 안 봐요. 내용만 봐요.
//!
//! 서명된 파일 목록: pkgtool.py가 패키지마다 만들어 share/signed/NAME.signed로 넣는 글이에요.
//!     my_os signed files 1
//!     package: python
//!     version: 3.12.3
//!     serial: 1797059950
//!     file: <sha256> <크기> bin/python3
//!     end: 1
//!     key: <공개 키 이름표>
//!     sig: <Ed25519 서명>
//!   서명하는 메시지는 CONTEXT + 첫 줄부터 end 줄까지의 바이트 그대로예요. 같은 패키지의 옛 목록(더 작은 serial)은
//!   거절해요. 구멍이 있던 옛 프로그램을 다시 돌리지 못하게요. 이 기억은 메모리에 있어서 재부팅하면 다시 시작해요.
//!
//! 믿는 공개 키: 부팅 때 한 번만 읽는 램디스크의 /etc/pkg/keys/*.pub와 명령줄 ferrox.signkey=HEX64.
//! `pkg key add`로 더한 키(/disk)는 패키지를 깔 때만 쓰고 실행에는 안 써요. VM 안의 root가 더할 수 있으니까요.
//!
//! 켜는 법: off -> log(적기만) -> enforce(막기). 올리기만 되고, 내리려면 VM을 다시 켜야 해요.
//!   명령줄 ferrox.signed=enforce, 램디스크의 /etc/ferrox/signed.conf 첫 낱말, root가 /proc/signed에 쓰기,
//!   또는 정책 줄 `require signed`(그 세션만).
//!
//! 확인하는 자리(다른 프로세스를 고치는 ptrace·process_vm_writev는 check_modify, mremap으로 늘리는 것은 check_new_exec)
//!   - execve: 실행 파일, #! 스크립트, 그 해석기, 동적 로더
//!   - mmap(PROT_EXEC): 파일은 확인한 바이트를 그대로 붙여요(확인한 뒤에 파일을 바꿔도 소용없게).
//!     익명 메모리와 MAP_SHARED는 언제나 거절이에요.
//!   - mprotect로 실행을 새로 켜기: 거절
//!
//! 못 막는 것: 서명된 해석기가 읽는 글(`sh 파일`, `python3 파일`). 커널에는 그냥 파일 읽기로 보여요.
//! 그런 것까지 막으려면 정책(policy.rs)으로 읽을 곳을 좁혀야 해요.

use crate::audit::field;
use crate::lock::IrqLock;
use crate::syscall::SysError;
use crate::vfs::{self, FileId};
use alloc::borrow::Cow;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::{AtomicU64, AtomicU8, AtomicUsize, Ordering};
use ed25519_compact::{PublicKey, Signature};

/// pkg와 같은 SHA-256
#[path = "../../user/src/bin/pkg/sha256.rs"]
mod sha256;
use sha256::{sha256, to_hex, Sha256};

type Hash = [u8; 32];

/// 서명하는 메시지의 앞머리. tools/pkgtool.py의 CONTEXT_FILES와 한 글자도 다르면 안 돼요.
const CONTEXT: &[u8] = b"my_os signed files v1\0";
const KEYS_DIR: &str = "/etc/pkg/keys";
const CONF: &str = "/etc/ferrox/signed.conf";
const LIST_DIRS: [&str; 2] = ["/etc/ferrox/signed", "/disk/share/signed"];
const MAX_LIST: usize = 1024 * 1024;
const MAX_SIGS: usize = 8;
const MAX_KEYS: usize = 32;
const MAX_LISTS: usize = 512;
/// 모든 목록의 지문 수(하나에 32바이트라 4 MiB)
const MAX_HASHES: usize = 128 * 1024;
const MAX_CACHE: usize = 128;

const OFF: u8 = 0;
const LOG: u8 = 1;
const ENFORCE: u8 = 2;
const MODES: [&str; 3] = ["off", "log", "enforce"];

static MODE: AtomicU8 = AtomicU8::new(OFF);
/// 장치째 읽기 전용인 루트 디스크의 칸(없으면 255). 부팅 때 한 번 정해요.
static TRUSTED_DISK: AtomicU8 = AtomicU8::new(255);
static ALLOWED: AtomicU64 = AtomicU64::new(0);
static DENIED: AtomicU64 = AtomicU64::new(0);
static WOULD_DENY: AtomicU64 = AtomicU64::new(0);

struct Key {
    name: String,
    id: String,
    key: PublicKey,
}

struct List {
    package: String,
    version: String,
    serial: u64,
    key_id: String,
    files: usize,
    /// 정렬된 지문들. unload하면 비어요. 그래도 serial은 남겨서 옛 목록이 다시 못 들어와요.
    hashes: Vec<Hash>,
    loaded: bool,
}

struct State {
    keys: Vec<Key>,
    lists: Vec<List>,
    error: String,
}

/// 아래 락 셋은 서로 겹쳐 잡지 않아요.
pub static CLASS: crate::lock::LockClass = crate::lock::LockClass::new("signed", crate::lock::rank::SIGNED);

/// 부팅 때 읽어 둔 공개 키 글 (어디서 왔나, 내용). 처음 필요할 때 풀어요: 서명 검사를 안 쓰는 부팅이 느려지지 않게요.
static KEY_TEXTS: IrqLock<Vec<(String, String)>> = IrqLock::named(&CLASS, Vec::new());

/// 이 락을 쥔 채로 파일을 읽거나 잠들지 않아요.
static STATE: IrqLock<State> = IrqLock::named(&CLASS, State { keys: Vec::new(), lists: Vec::new(), error: String::new() });

/// 파일 지문 기억. 내용이 바뀌는 모든 자리(vfs.rs)가 changed()로 지워요.
struct Cached {
    id: FileId,
    size: usize,
    hash: Hash,
    /// 넣을 때마다 다른 번호. "읽는 동안 지워졌다가 다시 들어온" 것을 알아봐요.
    stamp: u64,
}

static CACHE: IrqLock<Vec<Cached>> = IrqLock::named(&CLASS, Vec::new());
static CACHED: AtomicUsize = AtomicUsize::new(0);
/// 아무 파일이든 내용이 바뀔 때마다 1씩
static CHANGES: AtomicU64 = AtomicU64::new(0);
static STAMP: AtomicU64 = AtomicU64::new(1);

// ---------------------------------------------------------------------------
// 지금 검사하나요?
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Off,
    Log,
    Enforce,
    /// 정책의 require signed(VM 전체는 꺼져 있거나 log)
    Policy,
}

impl Scope {
    fn name(self) -> &'static str {
        match self {
            Scope::Off => "off",
            Scope::Log => "log",
            Scope::Enforce => "enforce",
            Scope::Policy => "policy",
        }
    }
}

fn scope() -> Scope {
    let mode = MODE.load(Ordering::Acquire);
    if mode == ENFORCE {
        Scope::Enforce
    } else if crate::policy::requires_signed() {
        Scope::Policy
    } else if mode == LOG {
        Scope::Log
    } else {
        Scope::Off
    }
}

/// 지금 프로세스에서 실행할 코드를 확인하나요(log 포함)?
pub fn watching() -> bool {
    scope() != Scope::Off
}

// ---------------------------------------------------------------------------
// 지문
// ---------------------------------------------------------------------------

/// id의 내용이 바뀌려고 하거나 방금 바뀌었어요.
pub fn changed(id: FileId) {
    CHANGES.fetch_add(1, Ordering::AcqRel);
    if CACHED.load(Ordering::Acquire) == 0 || !matches!(id, FileId::Ram(_) | FileId::Disk(..)) {
        return;
    }
    let mut c = CACHE.lock();
    c.retain(|e| e.id != id);
    CACHED.store(c.len(), Ordering::Release);
}

/// 기억해도 되는 파일인가요? MAP_SHARED로 붙인 파일은 커널 몰래 바뀔 수 있어서 안 돼요.
fn cacheable(id: FileId) -> bool {
    match id {
        FileId::Ram(i) => !crate::shm::has(i),
        FileId::Disk(..) => true,
        _ => false,
    }
}

fn cached(id: FileId) -> Option<(usize, Hash, u64)> {
    if CACHED.load(Ordering::Acquire) == 0 || !cacheable(id) {
        return None;
    }
    CACHE.lock().iter().find(|e| e.id == id).map(|e| (e.size, e.hash, e.stamp))
}

fn remember(id: FileId, size: usize, hash: Hash) {
    let mut c = CACHE.lock();
    c.retain(|e| e.id != id);
    if c.len() >= MAX_CACHE {
        c.remove(0);
    }
    c.push(Cached { id, size, hash, stamp: STAMP.fetch_add(1, Ordering::Relaxed) });
    CACHED.store(c.len(), Ordering::Release);
}

fn digest(data: &[u8]) -> Hash {
    let mut h = Sha256::new();
    for part in data.chunks(64 * 1024) {
        h.update(part);
        vfs::let_interrupts_in(); // 큰 파일이면 수백 ms도 걸려요. 조각 사이에 밀린 인터럽트를 받아요.
    }
    h.finish()
}

/// 파일 전체와 그 지문. 지문은 언제나 돌려주는 바로 그 바이트의 것이에요.
fn read_hashed(id: FileId) -> Result<(Vec<u8>, Hash), SysError> {
    let before = cached(id);
    let changes = CHANGES.load(Ordering::Acquire);
    let data = vfs::read_part(id, 0, usize::MAX)?;
    if let Some((size, hash, stamp)) = before {
        // 읽는 동안 안 바뀌었으면(기억이 그대로 있으면) 다시 계산하지 않아요.
        if size == data.len() && cached(id).is_some_and(|(_, _, s)| s == stamp) {
            return Ok((data, hash));
        }
    }
    let hash = digest(&data);
    if cacheable(id) && CHANGES.load(Ordering::Acquire) == changes {
        remember(id, data.len(), hash);
    }
    Ok((data, hash))
}

fn listed(hash: &Hash) -> bool {
    STATE.lock().lists.iter().any(|l| l.hashes.binary_search(hash).is_ok())
}

/// 내용을 볼 것도 없이 믿는 파일(호스트가 준 그대로)
fn from_host(id: FileId) -> bool {
    match id {
        FileId::Disk(s, _) => s == TRUSTED_DISK.load(Ordering::Relaxed),
        _ => vfs::is_image(id),
    }
}

// ---------------------------------------------------------------------------
// 막기
// ---------------------------------------------------------------------------

/// 믿지 않는 코드예요. 적고, log가 아니면 EACCES.
fn refuse(scope: Scope, how: &str, path: &str, hash: Option<&Hash>) -> Result<(), SysError> {
    let log_only = scope == Scope::Log;
    if log_only { &WOULD_DENY } else { &DENIED }.fetch_add(1, Ordering::Relaxed);
    if scope == Scope::Policy {
        crate::policy::count_unsigned();
    }
    let mut f = String::new();
    field(&mut f, "how", how);
    field(&mut f, "path", path);
    if let Some(h) = hash {
        field(&mut f, "sha256", &to_hex(h));
    }
    field(&mut f, "mode", scope.name());
    crate::audit::event("unsigned", &f, if log_only { 0 } else { -(SysError::Access as i64) });
    crate::serial_println_limited!("[signed] 서명 안 된 코드{}: {} {}", if log_only { "(적기만 해요)" } else { "를 막았어요" }, how, path);
    if log_only { Ok(()) } else { Err(SysError::Access) }
}

fn allow() {
    ALLOWED.fetch_add(1, Ordering::Relaxed);
}

fn shown(path: &str) -> String {
    vfs::real_path(&vfs::canonical(path).unwrap_or_else(|_| path.to_string()))
}

/// 실행할 파일(how: "exec")이나 해석기·동적 로더("interp")를 통째로 읽어요. 검사하는 중이면 믿는 파일만 돌려줘요.
/// initrd에 든 파일은 복사하지 않고 그 자리를 그대로 줘요(안 그러면 10 MB짜리 python3을 켜는 데 잠깐 10 MB가 더 들어요).
pub fn read_exec(path: &str, how: &str) -> Result<Cow<'static, [u8]>, SysError> {
    let scope = scope();
    if scope == Scope::Off {
        return vfs::read_whole(vfs::lookup(path)?);
    }
    let id = vfs::lookup(path)?;
    if vfs::is_dir(id)? {
        return Err(SysError::IsDir);
    }
    let how_of = |data: &[u8]| if how == "exec" && data.starts_with(b"#!") { "script" } else { how }.to_string();
    if from_host(id) {
        let data = vfs::read_whole(id)?;
        // 읽은 뒤에 봐요: 아직 원래 그대로라면 방금 읽은 것도 원래 내용이에요(이 표시는 다시 켜지지 않아요).
        if from_host(id) {
            allow();
            return Ok(data);
        }
    }
    if !matches!(id, FileId::Ram(_) | FileId::Disk(..)) {
        refuse(scope, how, &shown(path), None)?;
        return vfs::read_whole(id);
    }
    let (data, hash) = read_hashed(id)?;
    if listed(&hash) {
        allow();
    } else {
        refuse(scope, &how_of(&data), &shown(path), Some(&hash))?;
    }
    Ok(Cow::Owned(data))
}

/// mmap(PROT_EXEC). file이 None이면 익명 메모리예요. Some(바이트)를 돌려주면 그게 확인한 내용의 [offset, offset+len)이니,
/// 파일을 다시 읽지 말고 그걸 붙여야 해요. None이면 파일을 그냥 붙여도 돼요.
pub fn check_map(file: Option<FileId>, path: &str, shared: bool, offset: u64, len: u64) -> Result<Option<Vec<u8>>, SysError> {
    let scope = scope();
    if scope == Scope::Off {
        return Ok(None);
    }
    let Some(id) = file else {
        return refuse(scope, "memory", "(anonymous memory)", None).map(|_| None);
    };
    if shared {
        // 같이 쓰는 매핑은 확인한 뒤에도 내용이 바뀔 수 있어요.
        return refuse(scope, "shared", path, None).map(|_| None);
    }
    if from_host(id) {
        allow();
        return Ok(None); // 붙일 때까지 바뀔 틈이 없어요: 램디스크는 큰 커널 잠금 아래에서 한 번에 읽고, 디스크는 읽기 전용이에요.
    }
    if !matches!(id, FileId::Ram(_) | FileId::Disk(..)) {
        return refuse(scope, "mmap", path, None).map(|_| None);
    }
    let from = usize::try_from(offset).map_err(|_| SysError::Invalid)?;
    let to = from.saturating_add(len as usize);
    // 이미 확인한 파일이면 붙일 부분만 읽고, 읽는 동안 안 바뀌었는지 봐요.
    if let Some((_, hash, stamp)) = cached(id) {
        if listed(&hash) {
            let part = vfs::read_part(id, from, to)?;
            if cached(id).is_some_and(|(_, _, s)| s == stamp) {
                allow();
                return Ok(Some(part));
            }
        }
    }
    let (mut data, hash) = read_hashed(id)?;
    if !listed(&hash) {
        return refuse(scope, "mmap", path, Some(&hash)).map(|_| None);
    }
    allow();
    data.truncate(to);
    data.drain(..from.min(data.len()));
    Ok(Some(data))
}

/// mprotect로 실행할 수 없던 곳을 실행할 수 있게 바꾸려고 해요.
pub fn check_new_exec(op: &str, addr: u64) -> Result<(), SysError> {
    match scope() {
        Scope::Off => Ok(()),
        s => refuse(s, "memory", &format!("({} {:#x})", op, addr), None),
    }
}

/// 다른 프로세스(tid)의 메모리나 레지스터를 고치기: ptrace의 쓰기와 process_vm_writev(48단계).
/// ptrace는 읽기만 되는 코드 페이지에도 쓸 수 있어서, 허락하면 믿는 프로그램 안에 아무 코드나 넣을 수 있어요.
/// 보기만 하는 것(strace)은 그대로 돼요. 부르는 쪽이 밖에 있어도 대상이 require signed 정책 안이면 막아요.
pub fn check_modify(tid: u64, op: &str) -> Result<(), SysError> {
    let scope = match scope() {
        Scope::Off | Scope::Log if crate::policy::requires_signed_in(&crate::scheduler::tracing::policy_of(tid)) => Scope::Policy,
        Scope::Off => return Ok(()),
        s => s,
    };
    refuse(scope, op, &format!("(pid {})", tid), None)
}

// ---------------------------------------------------------------------------
// 서명된 파일 목록
// ---------------------------------------------------------------------------

struct Parsed<'a> {
    package: &'a str,
    version: &'a str,
    serial: u64,
    hashes: Vec<Hash>,
    /// 서명한 부분(첫 줄부터 end 줄까지)
    signed: &'a [u8],
    sigs: Vec<(&'a str, [u8; 64])>,
}

/// 소문자 16진수만
fn hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let t = text.as_bytes();
    if t.len() != N * 2 {
        return None;
    }
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut out = [0u8; N];
    for (o, p) in out.iter_mut().zip(t.chunks(2)) {
        *o = digit(p[0])? << 4 | digit(p[1])?;
    }
    Some(out)
}

/// 앞에 0이 없는 십진수만("0"은 돼요)
fn number(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|c| c.is_ascii_digit()) || (text.len() > 1 && text.starts_with('0')) {
        return None;
    }
    text.parse().ok()
}

fn good_name(s: &str, extra: &[u8], max: usize) -> bool {
    (1..=max).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || extra.contains(&c))
}

/// 정한 모양에서 한 글자라도 벗어나면 거절해요. 서명 도구와 커널이 같은 글을 다르게 읽을 틈을 두지 않으려고요.
fn parse(data: &[u8]) -> Result<Parsed<'_>, String> {
    let text = core::str::from_utf8(data).map_err(|_| "not UTF-8 text")?;
    let body = text.strip_suffix('\n').ok_or("the last line does not end with a newline")?;
    let mut pos = 0; // 지금까지 읽은 줄들의 끝(바이트)
    let mut n = 0;
    let mut lines = body.split('\n').map(|l| {
        pos += l.len() + 1;
        n += 1;
        (l, pos, n)
    });
    let bad = |n: usize, want: &str| format!("line {} should be '{}'", n, want);
    let mut next = |want: &str| lines.next().ok_or_else(|| format!("ends before '{}'", want));

    let (l, _, n) = next("my_os signed files 1")?;
    if l != "my_os signed files 1" {
        return Err(bad(n, "my_os signed files 1"));
    }
    let (l, _, n) = next("package: NAME")?;
    let package = l.strip_prefix("package: ").filter(|v| good_name(v, b"+._-", 64) && v.as_bytes()[0].is_ascii_alphanumeric()).ok_or_else(|| bad(n, "package: NAME"))?;
    let (l, _, n) = next("version: VERSION")?;
    let version = l.strip_prefix("version: ").filter(|v| good_name(v, b"+._~-", 64)).ok_or_else(|| bad(n, "version: VERSION"))?;
    let (l, _, n) = next("serial: NUMBER")?;
    let serial = l.strip_prefix("serial: ").and_then(number).ok_or_else(|| bad(n, "serial: NUMBER"))?;
    let mut hashes: Vec<Hash> = Vec::new();
    let signed = loop {
        let (l, end, n) = next("file: or end:")?;
        if let Some(rest) = l.strip_prefix("file: ") {
            let mut parts = rest.splitn(3, ' ');
            let hash = parts.next().and_then(hex::<32>);
            let size = parts.next().and_then(number);
            let path = parts.next().filter(|p| !p.is_empty() && !p.chars().any(char::is_control));
            let (Some(hash), Some(_), Some(_)) = (hash, size, path) else { return Err(bad(n, "file: SHA256 SIZE PATH")) };
            hashes.push(hash);
            continue;
        }
        let count = l.strip_prefix("end: ").and_then(number).ok_or_else(|| bad(n, "file: SHA256 SIZE PATH' or 'end: COUNT"))?;
        if count == 0 || count != hashes.len() as u64 {
            return Err(format!("'end: {}' does not match the {} 'file:' lines", count, hashes.len()));
        }
        break &data[..end];
    };
    let mut sigs = Vec::new();
    while let Ok((l, _, n)) = next("key: ID") {
        let id = l.strip_prefix("key: ").filter(|v| hex::<8>(v).is_some()).ok_or_else(|| bad(n, "key: ID"))?;
        let (l, _, n) = next("sig: SIGNATURE")?;
        let sig = l.strip_prefix("sig: ").and_then(hex::<64>).ok_or_else(|| bad(n, "sig: SIGNATURE"))?;
        if sigs.len() == MAX_SIGS {
            return Err(format!("more than {} signatures", MAX_SIGS));
        }
        sigs.push((id, sig));
    }
    if sigs.is_empty() {
        return Err("the list is not signed".into());
    }
    hashes.sort_unstable();
    hashes.dedup();
    hashes.shrink_to_fit();
    Ok(Parsed { package, version, serial, hashes, signed, sigs })
}

/// 믿는 키의 맞는 서명이 하나라도 있으면 그 키의 이름표
fn signer(p: &Parsed) -> Result<String, String> {
    let mut why = String::from("signed only by keys this kernel does not trust");
    for (id, sig) in &p.sigs {
        let Some(key) = STATE.lock().keys.iter().find(|k| k.id == *id).map(|k| k.key) else { continue };
        let good = key.verify_incremental(&Signature::new(*sig)).and_then(|mut v| {
            v.absorb(CONTEXT);
            v.absorb(p.signed);
            v.verify()
        });
        match good {
            Ok(()) => return Ok(id.to_string()),
            Err(_) => why = format!("the signature by {} is wrong", id),
        }
    }
    Err(why)
}

/// 목록 파일 하나를 읽어 확인하고 넣어요.
fn load(path: &str) -> Result<(), SysError> {
    settle_keys();
    let mut about = (String::new(), 0u64);
    let result = load_inner(path, &mut about);
    let mut f = String::new();
    field(&mut f, "path", path);
    if !about.0.is_empty() {
        field(&mut f, "name", &about.0);
        let _ = write!(f, ",\"serial\":{}", about.1);
    }
    if let Err((_, why)) = &result {
        field(&mut f, "error", why);
    }
    crate::audit::event("signed-list", &f, result.as_ref().map_or_else(|(e, _)| -(*e as i64), |_| 0));
    result.map_err(|(e, why)| fail(e, format!("{}: {}", path, why)))
}

fn load_inner(path: &str, about: &mut (String, u64)) -> Result<(), (SysError, String)> {
    let io = |e: SysError| (e, format!("cannot read it ({:?})", e));
    let id = vfs::lookup(path).map_err(io)?;
    let meta = vfs::meta(id).map_err(io)?;
    if !matches!(id, FileId::Ram(_) | FileId::Disk(..)) || meta.mode & 0o170000 != 0o100000 {
        return Err((SysError::Invalid, "not a regular file".into()));
    }
    if meta.size > MAX_LIST as u64 {
        return Err((SysError::Invalid, format!("larger than {} bytes", MAX_LIST)));
    }
    let data = vfs::read_part(id, 0, MAX_LIST).map_err(io)?;
    let p = parse(&data).map_err(|e| (SysError::Invalid, e))?;
    let key_id = signer(&p).map_err(|e| (SysError::Access, e))?;
    // 여기부터는 서명이 맞아서 이름과 번호를 믿어도 돼요.
    *about = (p.package.to_string(), p.serial);
    let files = p.hashes.len();
    let new = List { package: p.package.into(), version: p.version.into(), serial: p.serial, key_id, files, hashes: p.hashes, loaded: true };
    let mut s = STATE.lock();
    let total: usize = s.lists.iter().filter(|l| l.package != new.package).map(|l| l.hashes.len()).sum();
    if total + files > MAX_HASHES {
        return Err((SysError::NoSpace, format!("too many signed files (at most {})", MAX_HASHES)));
    }
    if let Some(old) = s.lists.iter_mut().find(|l| l.package == new.package) {
        if new.serial < old.serial {
            return Err((SysError::Access, format!("older than the list already loaded for {} (serial {} < {})", new.package, new.serial, old.serial)));
        }
        *old = new;
    } else if s.lists.len() >= MAX_LISTS {
        return Err((SysError::NoSpace, format!("too many lists (at most {})", MAX_LISTS)));
    } else {
        s.lists.push(new);
    }
    Ok(())
}

/// 지운 패키지: 지문을 비워요. serial은 남겨서, 더 옛 목록은 계속 거절해요.
fn unload(name: &str) -> Result<(), SysError> {
    let mut s = STATE.lock();
    let Some(l) = s.lists.iter_mut().find(|l| l.package == name && l.loaded) else {
        drop(s);
        return Err(fail(SysError::NotFound, format!("unload {}: no such list", name)));
    };
    l.hashes = Vec::new();
    l.files = 0;
    l.loaded = false;
    let serial = l.serial;
    drop(s);
    let mut f = String::new();
    field(&mut f, "name", name);
    let _ = write!(f, ",\"serial\":{}", serial);
    crate::audit::event("signed-unload", &f, 0);
    Ok(())
}

// ---------------------------------------------------------------------------
// /proc/signed
// ---------------------------------------------------------------------------

fn fail(e: SysError, why: String) -> SysError {
    crate::serial_println_limited!("[signed] 거절: {}", why);
    STATE.lock().error = why;
    e
}

fn raise(to: u8) -> Result<(), SysError> {
    let old = MODE.fetch_max(to, Ordering::AcqRel);
    if old > to {
        return Err(fail(SysError::Perm, format!("the mode can only be raised (it is {})", MODES[old as usize])));
    }
    if old < to {
        let mut f = String::new();
        field(&mut f, "mode", MODES[to as usize]);
        crate::audit::event("signed-mode", &f, 0);
        crate::serial_println!("[signed] 서명된 프로그램만 실행: {} -> {}", MODES[old as usize], MODES[to as usize]);
    }
    Ok(())
}

/// /proc/signed에 쓰기: `log`, `enforce`, `load 경로`, `unload 패키지` 가운데 하나
pub fn command(bytes: &[u8]) -> Result<usize, SysError> {
    if vfs::cred().euid != 0 {
        return Err(fail(SysError::Access, "only root can do this".into()));
    }
    if let Err(e) = crate::policy::deny_admin("signed") {
        return Err(fail(e, "not allowed inside a policy".into()));
    }
    let text = core::str::from_utf8(bytes).unwrap_or("\n\n");
    let line = text.strip_suffix('\n').unwrap_or(text);
    if line.contains('\n') || line.len() > 4096 {
        return Err(fail(SysError::Invalid, "write one short line at a time".into()));
    }
    match line.split_once(' ') {
        None if line == "off" => raise(OFF)?,
        None if line == "log" => raise(LOG)?,
        None if line == "enforce" => raise(ENFORCE)?,
        Some(("load", path)) if path.starts_with('/') => load(path)?,
        Some(("unload", name)) if good_name(name, b"+._-", 64) => unload(name)?,
        _ => return Err(fail(SysError::Invalid, "use: log, enforce, load /PATH or unload PACKAGE".into())),
    }
    Ok(bytes.len())
}

pub fn status_text() -> String {
    settle_keys();
    let mut out = String::new();
    let s = STATE.lock();
    let _ = writeln!(out, "mode: {}", MODES[MODE.load(Ordering::Acquire) as usize]);
    let _ = writeln!(out, "keys: {}", s.keys.len());
    for k in &s.keys {
        let _ = writeln!(out, "key: {} {}", k.name, k.id);
    }
    let _ = writeln!(out, "lists: {}", s.lists.iter().filter(|l| l.loaded).count());
    for l in &s.lists {
        if l.loaded {
            let _ = writeln!(out, "list: {} {} serial={} files={} key={}", l.package, l.version, l.serial, l.files, l.key_id);
        } else {
            let _ = writeln!(out, "unloaded: {} serial={}", l.package, l.serial);
        }
    }
    let _ = writeln!(out, "allowed: {}", ALLOWED.load(Ordering::Relaxed));
    let _ = writeln!(out, "denied: {}", DENIED.load(Ordering::Relaxed));
    let _ = writeln!(out, "would_deny: {}", WOULD_DENY.load(Ordering::Relaxed));
    let _ = writeln!(out, "last_error: {}", if s.error.is_empty() { "-" } else { &s.error });
    out
}

// ---------------------------------------------------------------------------
// 부팅
// ---------------------------------------------------------------------------

/// 공개 키 글(pkg의 sign.rs와 같은 모양)을 풀어 넣어요.
fn add_key(text: &str) -> Result<(), String> {
    let mut lines = text.lines();
    if lines.next() != Some("my_os public key 1") {
        return Err("not a public key file".into());
    }
    let (mut name, mut key) = ("", None);
    for l in lines {
        match l.split_once(':') {
            Some(("name", v)) => name = v.trim(),
            Some(("key", v)) => key = hex::<32>(v.trim()),
            _ => {}
        }
    }
    let key = PublicKey::new(key.ok_or("no key of 64 lowercase hex digits")?);
    key.validate().map_err(|_| "not a usable Ed25519 public key")?;
    let mut id = to_hex(&sha256(&key[..]));
    id.truncate(16);
    let name: String = name.chars().filter(|c| c.is_ascii_graphic()).take(32).collect();
    let mut s = STATE.lock();
    if s.keys.iter().any(|k| k.id == id) {
        return Ok(());
    }
    if s.keys.len() >= MAX_KEYS {
        return Err(format!("more than {} keys", MAX_KEYS));
    }
    s.keys.push(Key { name: if name.is_empty() { "?".into() } else { name }, id, key });
    Ok(())
}

fn settle_keys() {
    let texts = core::mem::take(&mut *KEY_TEXTS.lock());
    for (from, text) in texts {
        if let Err(e) = add_key(&text) {
            crate::serial_println!("[signed] {}: {}", from, e);
        }
    }
}

fn files_in(dir: &str, suffix: &str) -> Vec<String> {
    let Ok(list) = vfs::lookup(dir).and_then(vfs::readdir) else { return Vec::new() };
    let mut names: Vec<String> = list.into_iter().filter(|e| e.name.ends_with(suffix)).map(|e| format!("{}/{}", dir, e.name)).collect();
    names.sort();
    names
}

/// 첫 사용자 프로그램 전에 한 번. 켜져 있거나 목록이 있으면 화면에 보일 한 줄을 돌려줘요.
pub fn init() -> Option<String> {
    if let Some(slot) = vfs::read_only_root() {
        TRUSTED_DISK.store(slot, Ordering::Relaxed);
    }
    let mut mode = OFF;
    let mut ask = |word: &str, from: &str| {
        mode = mode.max(match word {
            "off" => OFF,
            "log" => LOG,
            "enforce" => ENFORCE,
            _ => {
                // 잘못 적었다고 조용히 꺼 두면 지켜지는 줄 알아요. 센 쪽으로 해요.
                crate::serial_println!("[signed] {}의 '{}'을 몰라서 enforce로 해요(off, log, enforce)", from, word);
                ENFORCE
            }
        });
    };
    let mut keys = Vec::new();
    // 1) 호스트가 준 명령줄
    for w in crate::pvh::cmdline().split_whitespace() {
        if let Some(v) = w.strip_prefix("ferrox.signed=") {
            ask(v, "명령줄");
        } else if let Some(v) = w.strip_prefix("ferrox.signkey=") {
            keys.push(("ferrox.signkey".to_string(), format!("my_os public key 1\nname: cmdline\nkey: {}\n", v)));
        }
    }
    // 2) 이미지의 키와 설정. 바꿀 수 있는 디스크가 루트면 그 안의 것은 믿지 않아요. 읽는 건 지금 한 번뿐이에요.
    let from_image = |path: &str| -> Option<String> {
        let id = vfs::lookup(path).ok()?;
        if !from_host(id) {
            crate::serial_println!("[signed] {}: 부팅 이미지에서 온 것이 아니라서 안 믿어요", path);
            return None;
        }
        Some(String::from_utf8_lossy(&vfs::read_part(id, 0, 4096).ok()?).into_owned())
    };
    for path in files_in(KEYS_DIR, ".pub") {
        if let Some(text) = from_image(&path) {
            keys.push((path, text));
        }
    }
    let any_key = !keys.is_empty();
    *KEY_TEXTS.lock() = keys;
    if let Some(text) = from_image(CONF) {
        if let Some(word) = text.lines().find_map(|l| l.split('#').next().unwrap_or("").split_whitespace().next()) {
            ask(word, CONF);
        }
    }
    let _ = raise(mode);
    // 3) 깔려 있는 목록들. 서명을 확인하니 어디에 있든 괜찮아요. 믿는 키가 없으면 볼 것도 없어요.
    let lists: Vec<String> = LIST_DIRS.iter().flat_map(|d| files_in(d, ".signed")).collect();
    if any_key {
        for path in &lists {
            let _ = load(path);
        }
    }
    if mode == OFF && lists.is_empty() {
        return None;
    }
    settle_keys();
    let s = STATE.lock();
    Some(format!("signed programs: {}, {} key(s), {} list(s), {} file(s)", MODES[mode as usize], s.keys.len(), s.lists.len(),
        s.lists.iter().map(|l| l.files).sum::<usize>()))
}
