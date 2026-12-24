//! (33단계) 자원 한도: getrlimit, setrlimit, prlimit64, /proc/<pid>/limits.
//!
//! 32단계까지는 getrlimit이 정해진 값만 돌려주고 setrlimit은 아무 일도 안 했어요(`ulimit -v 50000`을 해도
//! 그대로 100 MiB를 받았어요). 이제 프로세스마다 한도 16개(soft, hard)를 들고 있고, fork와 스레드가 물려받고,
//! exec 뒤에도 남아요(리눅스와 같아요). 지키는 한도:
//!   - RLIMIT_AS(주소 공간)와 RLIMIT_DATA(brk + 쓰기 가능한 비공유 mmap): 넘으면 mmap·brk가 ENOMEM
//!   - RLIMIT_NOFILE: 이 번호 이상은 안 줘요(EMFILE). dup2로 그 위를 가리키면 EBADF
//!   - RLIMIT_FSIZE: 파일을 이 크기 넘게 키우면 SIGXFSZ, 무시했으면 EFBIG. 한도까지는 써요
//!   - RLIMIT_NPROC: root가 아닌 사용자의 프로세스 수. 넘으면 fork가 EAGAIN
//!   - RLIMIT_CPU: 쓴 CPU 시간(초)이 soft를 넘으면 SIGXCPU(1초마다), hard를 넘으면 SIGKILL
//! 나머지(STACK, CORE, MEMLOCK 등)는 적어 두고 돌려주기만 해요.
//!
//! 규칙(리눅스와 같아요): soft는 hard를 넘을 수 없고(EINVAL), hard를 올리는 건 root만 돼요(EPERM).
//! NOFILE은 fd 표 크기(4096)를 넘길 수 없어요(EPERM).

use crate::syscall::SysError;
use alloc::string::String;
use core::fmt::Write;

pub const INFINITY: u64 = u64::MAX;
pub const COUNT: usize = 16;

pub const CPU: usize = 0;
pub const FSIZE: usize = 1;
pub const DATA: usize = 2;
pub const STACK: usize = 3;
pub const NPROC: usize = 6;
pub const NOFILE: usize = 7;
pub const AS: usize = 9;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Limit {
    pub cur: u64,
    pub max: u64,
}

pub type Limits = [Limit; COUNT];

const INF: Limit = Limit { cur: INFINITY, max: INFINITY };

/// 새 프로세스(커널이 띄운 첫 프로그램)의 한도. 리눅스의 흔한 기본값을 따르되, 이 커널이 실제로 가진 크기에 맞춰요.
pub const fn defaults() -> Limits {
    let mut l = [INF; COUNT];
    l[4] = Limit { cur: 0, max: INFINITY }; // RLIMIT_CORE: 코어 파일은 만들지 않아요
    l[STACK] = Limit { cur: crate::process::USER_STACK_SIZE, max: INFINITY };
    l[NOFILE] = Limit { cur: 1024, max: crate::task::MAX_FILES as u64 }; // (46단계) 리눅스처럼 보통 1024, 올리면 4096
    // (46단계) root가 아닌 사용자 한 명의 프로세스 수. 온 기계의 자리(kstack.rs)의 절반이에요.
    l[NPROC] = Limit { cur: 512, max: 512 };
    l[8] = Limit { cur: 8 * 1024 * 1024, max: 8 * 1024 * 1024 }; // RLIMIT_MEMLOCK
    l[12] = Limit { cur: 819_200, max: 819_200 }; // RLIMIT_MSGQUEUE
    l[13] = Limit { cur: 0, max: 0 }; // RLIMIT_NICE
    l[14] = Limit { cur: 0, max: 0 }; // RLIMIT_RTPRIO
    l
}

/// 지금 프로세스의 한도(soft) 하나
pub fn current(resource: usize) -> u64 {
    crate::scheduler::with_current(|t| t.rlimits[resource].cur)
}

/// /proc/<pid>/limits의 줄 이름과 단위(리눅스와 같은 순서와 글자)
const NAMES: [(&str, &str); COUNT] = [
    ("Max cpu time", "seconds"),
    ("Max file size", "bytes"),
    ("Max data size", "bytes"),
    ("Max stack size", "bytes"),
    ("Max core file size", "bytes"),
    ("Max resident set", "bytes"),
    ("Max processes", "processes"),
    ("Max open files", "files"),
    ("Max locked memory", "bytes"),
    ("Max address space", "bytes"),
    ("Max file locks", "locks"),
    ("Max pending signals", "signals"),
    ("Max msgqueue size", "bytes"),
    ("Max nice priority", ""),
    ("Max realtime priority", ""),
    ("Max realtime timeout", "us"),
];

fn value(v: u64) -> String {
    if v == INFINITY { String::from("unlimited") } else { alloc::format!("{}", v) }
}

/// /proc/<pid>/limits
pub fn table(l: &Limits, out: &mut String) {
    let _ = writeln!(out, "{:<25} {:<20} {:<20} {:<10}", "Limit", "Soft Limit", "Hard Limit", "Units");
    for (i, (name, unit)) in NAMES.iter().enumerate() {
        let _ = writeln!(out, "{:<25} {:<20} {:<20} {:<10}", name, value(l[i].cur), value(l[i].max), unit);
    }
}

/// prlimit64(pid, resource, new, old)의 몸통. pid 0은 자기 자신.
/// new가 Some이면 바꾸고, 바꾸기 전 값을 돌려줘요.
pub fn prlimit(pid: u64, resource: u64, new: Option<Limit>) -> Result<Limit, SysError> {
    if resource as usize >= COUNT {
        return Err(SysError::Invalid);
    }
    let r = resource as usize;
    let me = crate::scheduler::current_tgid();
    let target = if pid == 0 { me } else { pid };
    let caller = crate::vfs::cred();
    let mut found: Option<(Limit, crate::vfs::Cred)> = None;
    crate::scheduler::with_each(|t| {
        if t.is_user() && t.tgid == target && found.is_none() {
            found = Some((t.rlimits[r], t.cred.clone()));
        }
    });
    let (old, owner) = found.ok_or(SysError::NoProcess)?;
    let Some(new) = new else { return Ok(old) };
    // 남의 프로세스는 root이거나 같은 사용자여야 바꿀 수 있어요.
    // (46단계) 리눅스처럼 uid·gid 셋이 모두 같아야 해요(권한을 잠깐 내려놓은 프로그램은 남이에요).
    let same = [owner.uid, owner.euid, owner.suid].iter().all(|u| *u == caller.uid) && [owner.gid, owner.egid, owner.sgid].iter().all(|g| *g == caller.gid);
    if target != me && caller.euid != 0 && !same {
        return Err(SysError::Perm);
    }
    // (38단계) 정책 안이면 같은 세션의 프로세스만
    if target != me && !crate::policy::in_scope(&caller.policy, &owner.policy) {
        return Err(SysError::Perm);
    }
    if new.cur > new.max {
        return Err(SysError::Invalid);
    }
    if new.max > old.max && caller.euid != 0 {
        return Err(SysError::Perm);
    }
    if r == NOFILE && new.max > crate::task::MAX_FILES as u64 {
        return Err(SysError::Perm);
    }
    crate::scheduler::with_each(|t| {
        if t.tgid == target {
            t.rlimits[r] = new;
            if r == CPU {
                // 한도를 다시 정하면 SIGXCPU를 처음부터 다시 셀 수 있게 해요.
                t.cpu_warned = 0;
            }
        }
    });
    Ok(old)
}

/// 사용자 메모리의 Limit 구조(rlim_cur, rlim_max)
pub fn decode(b: &[u8; 16]) -> Limit {
    Limit { cur: u64::from_le_bytes(b[0..8].try_into().unwrap()), max: u64::from_le_bytes(b[8..16].try_into().unwrap()) }
}

pub fn encode(l: Limit) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[0..8].copy_from_slice(&l.cur.to_le_bytes());
    b[8..16].copy_from_slice(&l.max.to_le_bytes());
    b
}

/// RLIMIT_FSIZE: 파일 끝을 `end`까지 키우려고 해요. 한도 안에서 쓸 수 있는 바이트 수를 돌려줘요.
/// 한 바이트도 못 쓰면 SIGXFSZ를 보내고(기본 동작은 끝내기) EFBIG.
pub fn file_room(offset: u64, len: u64) -> Result<u64, SysError> {
    let limit = current(FSIZE);
    if len == 0 || limit == INFINITY || offset.saturating_add(len) <= limit {
        return Ok(len);
    }
    if offset >= limit {
        crate::scheduler::signal_self(SIGXFSZ);
        return Err(SysError::FileTooBig);
    }
    Ok(limit - offset)
}

/// ftruncate/truncate로 len까지 키울 수 있나요?
pub fn check_size(len: u64) -> Result<(), SysError> {
    let limit = current(FSIZE);
    if limit != INFINITY && len > limit {
        crate::scheduler::signal_self(SIGXFSZ);
        return Err(SysError::FileTooBig);
    }
    Ok(())
}

pub const SIGXCPU: u64 = 24;
pub const SIGXFSZ: u64 = 25;
