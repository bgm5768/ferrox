//! 48단계: 파일 쪽 나머지.
//!   - 커널 안에서 옮기기: sendfile, splice, tee, vmsplice (사용자 메모리를 거치지 않을 뿐, 페이지를 넘겨주지는 않고 복사해요)
//!   - 자리 잡아 두기: fallocate, 그리고 readahead, sync_file_range, mincore
//!   - openat2(풀 수 있는 경로를 좁혀서 열기), fchmodat2, renameat2의 맞바꾸기
//!   - 파일 잠금: flock, fcntl(F_SETLK, F_OFD_SETLK ...), /proc/locks
//!   - memfd 봉인(F_ADD_SEALS)

use crate::linux::{read_u64, write_user};
use crate::linuxfs as lfs;
use crate::lock::{IrqLock, LockClass};
use crate::pipe::{Pipe, Progress, PIPE_SIZE};
use crate::scheduler;
use crate::syscall::{self, Registers, SysError, SysResult};
use crate::task::{Fd, Handle, OpenFile};
use crate::vfs::{self, FileId};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

mod nr {
    pub const MINCORE: u64 = 27;
    pub const SENDFILE: u64 = 40;
    pub const FLOCK: u64 = 73;
    pub const READAHEAD: u64 = 187;
    pub const SPLICE: u64 = 275;
    pub const TEE: u64 = 276;
    pub const SYNC_FILE_RANGE: u64 = 277;
    pub const VMSPLICE: u64 = 278;
    pub const FALLOCATE: u64 = 285;
    pub const NAME_TO_HANDLE_AT: u64 = 303;
    pub const OPEN_BY_HANDLE_AT: u64 = 304;
    pub const OPENAT2: u64 = 437;
    pub const FCHMODAT2: u64 = 452;
}

/// 우리 번호면 Some(결과), 아니면 None
pub fn call(number: u64, regs: &mut Registers) -> Option<SysResult> {
    let (a, b, c, d, e, f) = (regs.rdi, regs.rsi, regs.rdx, regs.r10, regs.r8, regs.r9);
    Some(match number {
        nr::MINCORE => mincore(a, b, c),
        nr::SENDFILE => sendfile(a, b, c, d),
        nr::FLOCK => flock(a, b),
        nr::READAHEAD => readahead(a, b as i64, c),
        nr::SPLICE => splice(a, b, c, d, e, f),
        nr::TEE => tee(a, b, c, d),
        nr::SYNC_FILE_RANGE => sync_file_range(a, b as i64, c as i64, d),
        nr::VMSPLICE => vmsplice(a, b, c, d),
        nr::FALLOCATE => fallocate(a, b, c as i64, d as i64),
        // 파일 손잡이(handle)는 만들지 않아요. 부르는 쪽(NFS 서버, systemd)은 이 오류를 "이 파일 시스템은 안 돼요"로 읽어요.
        nr::NAME_TO_HANDLE_AT => Err(SysError::OpNotSupp),
        nr::OPEN_BY_HANDLE_AT => Err(SysError::OpNotSupp),
        nr::OPENAT2 => openat2(a as i32 as i64, b, c, d),
        nr::FCHMODAT2 => {
            if d & !(lfs::AT_SYMLINK_NOFOLLOW | lfs::AT_EMPTY_PATH) != 0 {
                Err(SysError::Invalid)
            } else {
                lfs::sys_fchmodat(a as i32 as i64, b, c, d)
            }
        }
        _ => return None,
    })
}

pub fn audit_before(number: u64, regs: &Registers) -> Option<crate::audit::Pending> {
    use crate::audit::{field, Pending, Post};
    if !matches!(number, nr::OPENAT2 | nr::FCHMODAT2) {
        return None;
    }
    let path = lfs::path_at(regs.rdi as i32 as i64, regs.rsi);
    let mut f = String::new();
    let ev = match number {
        nr::OPENAT2 => {
            let flags = read_u64(regs.rdx).ok()?;
            if flags & (lfs::O_WRONLY | lfs::O_RDWR | lfs::O_CREAT | lfs::O_TRUNC) == 0 {
                return None;
            }
            field(&mut f, "path", &path.ok().filter(|p| !crate::linux::audit_skip(p))?);
            let mut fl = String::new();
            for (bit, ch) in [(lfs::O_WRONLY | lfs::O_RDWR, 'w'), (lfs::O_CREAT, 'c'), (lfs::O_TRUNC, 't'), (lfs::O_APPEND, 'a')] {
                if flags & bit != 0 {
                    fl.push(ch);
                }
            }
            field(&mut f, "flags", &fl);
            "open"
        }
        nr::FCHMODAT2 => {
            let p = match path {
                Ok(p) => p,
                Err(_) => crate::procfs::describe_fd(&*syscall::file(regs.rdi).ok()?), // AT_EMPTY_PATH
            };
            if crate::linux::audit_skip(&p) {
                return None;
            }
            field(&mut f, "path", &p);
            let _ = write!(f, ",\"mode\":\"{:04o}\"", regs.rdx & 0o7777);
            "chmod"
        }
        _ => return None,
    };
    Some(Pending { ev, fields: f, post: Post::Nothing })
}

// ---------------------------------------------------------------------------
// 커널 안에서 옮기기
// ---------------------------------------------------------------------------

const CHUNK: usize = 64 * 1024;
/// 리눅스 MAX_RW_COUNT
const COUNT_MAX: u64 = 0x7fff_f000;

/// 커널 버퍼 bytes를 열린 번호 fd에 써요. 쓴 만큼(덜 쓸 수도 있어요)을 돌려줘요.
fn write_out(fd: u64, bytes: &[u8]) -> SysResult {
    let open = syscall::file(fd)?;
    let nonblock = open.nonblocking();
    match open.handle.clone() {
        Handle::File { file, writable: true } => {
            drop(open); // 기다리는 동안에는 Arc를 쥐고 있지 않아요.
            let turn = vfs::begin_write(file)?; // (54단계)
            let open = syscall::file(fd)?;
            if !matches!(open.handle, Handle::File { file: now, writable: true } if now == file) {
                return Err(SysError::BadFd);
            }
            let offset = open.offset.load(Ordering::Relaxed);
            let flags = open.flags.load(Ordering::Relaxed);
            let ipath = crate::inotify::active().then(|| open.path.clone());
            drop(open); // 디스크 쓰기 중에 인터럽트가 잠깐 켜져요. Arc를 쥐고 있지 않아요.
            let room = crate::rlimit::file_room(offset as u64, bytes.len() as u64)? as usize;
            let n = vfs::write(file, offset, &bytes[..room])?;
            if let Some(p) = ipath {
                crate::inotify::in_parent_real(&p, file, crate::inotify::IN_MODIFY);
            }
            if let Ok(open) = syscall::file(fd) {
                open.offset.store(offset + n, Ordering::Relaxed);
            }
            drop(turn);
            syscall::sync_write(flags, file)?;
            Ok(n as u64)
        }
        Handle::PipeWrite(_) | Handle::PipeBoth(_) => {
            drop(open);
            syscall::pipe_write(fd, bytes)
        }
        Handle::Socket(s) => {
            drop(open);
            crate::socket::send(&s, bytes, 0, nonblock, None)
        }
        Handle::Console | Handle::Keyboard => {
            drop(open);
            crate::tty::user_write(bytes)
        }
        Handle::PtySlave(t) => {
            drop(open);
            t.user_write(bytes, nonblock)
        }
        Handle::PtyMaster(t) => {
            drop(open);
            t.master_write(bytes)
        }
        Handle::Null => Ok(bytes.len() as u64),
        Handle::File { .. } | Handle::PipeRead(_) | Handle::Dir { .. } => Err(SysError::BadFd),
        _ => Err(SysError::Invalid),
    }
}

fn read_offset(ptr: u64) -> Result<u64, SysError> {
    let v = read_u64(ptr)?;
    if (v as i64) < 0 { Err(SysError::Invalid) } else { Ok(v) }
}

/// 내용을 읽을 수 있는 파일 번호
fn readable_file(fd: u64) -> Result<(Fd, FileId), SysError> {
    let open = syscall::file(fd)?;
    match open.handle {
        Handle::Dir { .. } => Err(SysError::IsDir),
        Handle::File { file, .. } if open.readable() => Ok((open, file)),
        Handle::File { .. } => Err(SysError::BadFd),
        _ => Err(SysError::Invalid),
    }
}

/// sendfile(나갈 곳, 들어올 파일, 위치, 길이). 나갈 곳이 기다리지 않는 소켓이고 가득 차면 보낸 만큼만 돌려줘요.
fn sendfile(out: u64, input: u64, offset: u64, count: u64) -> SysResult {
    let fout = syscall::file(out)?;
    if matches!(fout.handle, Handle::File { .. }) && fout.flags.load(Ordering::Relaxed) & 0x400 != 0 {
        return Err(SysError::Invalid); // O_APPEND
    }
    if matches!(fout.handle, Handle::File { writable: false, .. } | Handle::PipeRead(_) | Handle::Dir { .. }) {
        return Err(SysError::BadFd);
    }
    drop(fout);
    let (fin, file) = match readable_file(input) {
        Err(SysError::IsDir) => return Err(SysError::Invalid),
        r => r?,
    };
    let start = if offset != 0 { read_offset(offset)? } else { fin.offset.load(Ordering::Relaxed) as u64 };
    drop(fin);
    let count = count.min(COUNT_MAX);
    let mut buf = vec![0u8; CHUNK.min(count as usize)];
    let mut done = 0u64;
    let mut err = None;
    'outer: while done < count {
        let want = ((count - done) as usize).min(buf.len());
        let n = match vfs::read(file, (start + done) as usize, &mut buf[..want]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                err = Some(e);
                break;
            }
        };
        let mut at = 0;
        while at < n {
            match write_out(out, &buf[at..n]) {
                Ok(0) => break 'outer,
                Ok(w) => {
                    at += w as usize;
                    done += w;
                }
                Err(e) => {
                    err = Some(e);
                    break 'outer;
                }
            }
        }
        if n < want || scheduler::signal_pending() {
            break;
        }
        vfs::let_interrupts_in();
    }
    if let (0, Some(e)) = (done, err) {
        return Err(e);
    }
    if offset != 0 {
        write_user(offset, &(start + done).to_le_bytes())?;
    } else if let Ok(f) = syscall::file(input) {
        f.offset.store((start + done) as usize, Ordering::Relaxed);
    }
    Ok(done)
}

const SPLICE_F_NONBLOCK: u64 = 2;
/// MOVE 1, NONBLOCK 2, MORE 4, GIFT 8
const SPLICE_F_ALL: u64 = 0xf;

fn pipe_of(fd: u64, write: bool) -> Result<Arc<Pipe>, SysError> {
    match &syscall::file(fd)?.handle {
        Handle::PipeBoth(p) => Ok(p.clone()),
        Handle::PipeRead(p) if !write => Ok(p.clone()),
        Handle::PipeWrite(p) if write => Ok(p.clone()),
        _ => Err(SysError::BadFd),
    }
}

/// 파이프에서 꺼내거나(take) 베껴요. 비어 있으면 기다려요. 0이면 끝(EOF).
fn pipe_get(fd: u64, buf: &mut [u8], take: bool, nonblock: bool) -> Result<usize, SysError> {
    loop {
        let seq = scheduler::poll_seq();
        let p = pipe_of(fd, false)?;
        let r = if take { p.try_read(buf) } else { p.peek(buf) };
        let id = p.id;
        drop(p);
        match r {
            Progress::Done(n) => return Ok(n),
            _ if scheduler::signal_pending() => return Err(SysError::Interrupted),
            _ if nonblock || syscall::nonblocking(fd) => return Err(SysError::Again),
            _ => scheduler::wait_for_pipe(id, seq),
        }
    }
}

/// 파이프에 빈 자리가 생기기를 기다려요. 읽는 쪽이 없으면 SIGPIPE와 EPIPE.
fn pipe_room(fd: u64, nonblock: bool) -> Result<usize, SysError> {
    loop {
        let seq = scheduler::poll_seq();
        let p = pipe_of(fd, true)?;
        let (_, room, broken, _) = p.poll_state();
        let (free, id) = (p.capacity().saturating_sub(p.len()), p.id);
        drop(p);
        if broken {
            scheduler::signal_self(scheduler::SIGPIPE);
            return Err(SysError::Pipe);
        }
        if room {
            return Ok(free.max(1));
        }
        if scheduler::signal_pending() {
            return Err(SysError::Interrupted);
        }
        if nonblock || syscall::nonblocking(fd) {
            return Err(SysError::Again);
        }
        scheduler::wait_for_pipe(id, seq);
    }
}

/// splice: 둘 가운데 하나는 파이프여야 해요. 조금이라도 옮기면 바로 돌아와요(리눅스와 같아요).
fn splice(input: u64, off_in: u64, out: u64, off_out: u64, len: u64, flags: u64) -> SysResult {
    if flags & !SPLICE_F_ALL != 0 {
        return Err(SysError::Invalid);
    }
    let nonblock = flags & SPLICE_F_NONBLOCK != 0;
    let (fin, fout) = (syscall::file(input)?, syscall::file(out)?);
    if len == 0 {
        return Ok(0);
    }
    if fin.path_only() || fout.path_only() || matches!(fin.handle, Handle::PipeWrite(_)) || matches!(fout.handle, Handle::PipeRead(_)) {
        return Err(SysError::BadFd);
    }
    let len = (len.min(COUNT_MAX) as usize).min(CHUNK);
    match (&fin.handle, &fout.handle) {
        (Handle::PipeRead(a), Handle::PipeWrite(b)) => {
            if off_in != 0 || off_out != 0 {
                return Err(SysError::Spipe);
            }
            if Arc::ptr_eq(a, b) {
                return Err(SysError::Invalid);
            }
        }
        (Handle::PipeRead(_), _) if off_in != 0 => return Err(SysError::Spipe),
        (_, Handle::PipeWrite(_)) if off_out != 0 => return Err(SysError::Spipe),
        (Handle::PipeRead(_), _) | (_, Handle::PipeWrite(_)) => {}
        _ => return Err(SysError::Invalid),
    }
    let from_pipe = matches!(fin.handle, Handle::PipeRead(_));
    if from_pipe {
        // 파이프 -> 파일·소켓·파이프. 못 보낸 바이트는 파이프 맨 앞에 되돌려요.
        let target = match (&fout.handle, off_out) {
            (_, 0) => None,
            (Handle::File { file, writable: true }, _) => Some((*file, read_offset(off_out)?, fout.flags.load(Ordering::Relaxed))),
            (Handle::File { .. }, _) => return Err(SysError::BadFd),
            _ => return Err(SysError::Spipe),
        };
        match &fout.handle {
            Handle::File { writable: false, .. } | Handle::Dir { .. } => return Err(SysError::BadFd),
            Handle::File { .. } if fout.flags.load(Ordering::Relaxed) & 0x400 != 0 => return Err(SysError::Invalid), // O_APPEND
            _ => {}
        }
        let to_pipe = matches!(fout.handle, Handle::PipeWrite(_));
        drop((fin, fout));
        let len = if to_pipe { len.min(pipe_room(out, nonblock)?) } else { len };
        let mut buf = vec![0u8; len.min(PIPE_SIZE)];
        let n = pipe_get(input, &mut buf, true, nonblock)?;
        if n == 0 {
            return Ok(0);
        }
        let r = match target {
            Some((file, at, flags)) => vfs::begin_write(file).and_then(|turn| {
                let room = crate::rlimit::file_room(at, n as u64)?;
                let w = vfs::write(file, at as usize, &buf[..room as usize])?;
                drop(turn);
                syscall::sync_write(flags, file)?;
                Ok(w as u64)
            }),
            None => write_out(out, &buf[..n]),
        };
        let moved = *r.as_ref().unwrap_or(&0) as usize;
        if moved < n {
            if let Ok(p) = pipe_of(input, false) {
                p.unread(&buf[moved..n]);
            }
        }
        if let (Some((_, at, _)), Ok(w)) = (target, &r) {
            write_user(off_out, &(at + w).to_le_bytes())?;
        }
        return r;
    }
    // 파일·소켓 -> 파이프
    match fin.handle.clone() {
        Handle::File { file, .. } => {
            if !fin.readable() {
                return Err(SysError::BadFd);
            }
            let at = if off_in != 0 { read_offset(off_in)? } else { fin.offset.load(Ordering::Relaxed) as u64 };
            drop((fin, fout));
            let mut buf = vec![0u8; len.min(pipe_room(out, nonblock)?)];
            let n = vfs::read(file, at as usize, &mut buf)?;
            if n == 0 {
                return Ok(0);
            }
            let w = syscall::pipe_write(out, &buf[..n])?;
            if off_in != 0 {
                write_user(off_in, &(at + w).to_le_bytes())?;
            } else if let Ok(f) = syscall::file(input) {
                f.offset.store((at + w) as usize, Ordering::Relaxed);
            }
            Ok(w)
        }
        Handle::Socket(s) => {
            if off_in != 0 {
                return Err(SysError::Spipe);
            }
            let nb = nonblock || fin.nonblocking();
            drop((fin, fout));
            let mut buf = vec![0u8; len.min(pipe_room(out, nonblock)?)];
            let n = crate::socket::recv(&s, &mut buf, 0, nb)?.0 as usize;
            // 받은 것은 잃으면 안 돼서 다 들어갈 때까지 넣어요(자리는 방금 봤어요).
            if n == 0 { Ok(0) } else { syscall::pipe_write(out, &buf[..n]) }
        }
        _ => Err(SysError::Invalid),
    }
}

/// tee: 파이프에서 파이프로, 꺼내지 않고 베껴요.
fn tee(input: u64, out: u64, len: u64, flags: u64) -> SysResult {
    if flags & !SPLICE_F_ALL != 0 {
        return Err(SysError::Invalid);
    }
    let not_pipe = |e| if e == SysError::BadFd && syscall::file(input).is_ok() && syscall::file(out).is_ok() { SysError::Invalid } else { e };
    let (a, b) = (pipe_of(input, false).map_err(not_pipe)?, pipe_of(out, true).map_err(not_pipe)?);
    if Arc::ptr_eq(&a, &b) {
        return Err(SysError::Invalid);
    }
    drop((a, b));
    if len == 0 {
        return Ok(0);
    }
    let nonblock = flags & SPLICE_F_NONBLOCK != 0;
    // 먼저 읽을 것이 있는지, 그다음 넣을 자리가 있는지. 둘 다 있을 때 한 번에 옮겨요.
    let mut buf = vec![0u8; (len as usize).min(PIPE_SIZE)];
    if pipe_get(input, &mut buf[..1], false, nonblock)? == 0 {
        return Ok(0);
    }
    let room = pipe_room(out, nonblock)?.min(buf.len());
    let n = pipe_get(input, &mut buf[..room], false, nonblock)?;
    if n == 0 {
        return Ok(0);
    }
    syscall::pipe_write(out, &buf[..n])
}

/// vmsplice: 사용자 메모리 조각들을 파이프에 넣거나(쓰는 쪽) 파이프에서 받아요(읽는 쪽).
fn vmsplice(fd: u64, iov: u64, count: u64, flags: u64) -> SysResult {
    if flags & !SPLICE_F_ALL != 0 || count > 1024 {
        return Err(SysError::Invalid);
    }
    let nonblock = flags & SPLICE_F_NONBLOCK != 0;
    let write = match &syscall::file(fd)?.handle {
        Handle::PipeWrite(_) => true,
        Handle::PipeRead(_) => false,
        _ => return Err(SysError::BadFd),
    };
    let mut parts = Vec::new();
    for i in 0..count {
        let (base, len) = (read_u64(iov + i * 16)?, read_u64(iov + i * 16 + 8)?);
        if len != 0 {
            parts.push((base, len));
        }
    }
    let total: usize = parts.iter().fold(0usize, |t, p| t.saturating_add(p.1.min(PIPE_SIZE as u64) as usize)).min(PIPE_SIZE);
    if total == 0 {
        return Ok(0);
    }
    if write {
        let room = pipe_room(fd, nonblock)?.min(total);
        let mut buf = Vec::with_capacity(room);
        for (base, len) in parts {
            let n = (len as usize).min(room - buf.len());
            if n == 0 {
                break;
            }
            buf.extend_from_slice(syscall::user_bytes(base, n as u64)?);
        }
        return syscall::pipe_write(fd, &buf);
    }
    for &(base, len) in &parts {
        syscall::user_bytes_mut(base, len.min(PIPE_SIZE as u64))?; // 꺼낸 다음에 못 적는 일이 없게 먼저 봐요.
    }
    let mut buf = vec![0u8; total];
    let n = pipe_get(fd, &mut buf, true, nonblock)?;
    let mut at = 0;
    for (base, len) in parts {
        let k = (len as usize).min(n - at);
        if k == 0 {
            break;
        }
        write_user(base, &buf[at..at + k])?;
        at += k;
    }
    Ok(at as u64)
}

// ---------------------------------------------------------------------------
// 미리 잡기, 미리 읽기
// ---------------------------------------------------------------------------

const FALLOC_FL_KEEP_SIZE: u64 = 1;

/// fallocate: 뒤에 쓸 자리를 미리 받아 둬요. mode 0과 KEEP_SIZE만 해요(구멍 내기·당기기는 EOPNOTSUPP).
fn fallocate(fd: u64, mode: u64, offset: i64, len: i64) -> SysResult {
    if offset < 0 || len <= 0 {
        return Err(SysError::Invalid);
    }
    let end = (offset as u64).checked_add(len as u64).filter(|e| *e <= i64::MAX as u64).ok_or(SysError::FileTooBig)?;
    let file = match syscall::handle(fd)? {
        Handle::File { file, writable: true } => file,
        Handle::File { .. } | Handle::Dir { .. } | Handle::PipeRead(_) => return Err(SysError::BadFd),
        Handle::PipeWrite(_) | Handle::PipeBoth(_) => return Err(SysError::Spipe),
        _ => return Err(SysError::NoDevice),
    };
    if mode & !FALLOC_FL_KEEP_SIZE != 0 {
        return Err(SysError::OpNotSupp);
    }
    let keep = mode & FALLOC_FL_KEEP_SIZE != 0;
    let size = vfs::size(file)? as u64;
    if !keep && end > size {
        crate::rlimit::check_size(end)?;
    }
    match file {
        // 램디스크 파일은 구멍이 없어요(내용이 통째로 메모리에 있어요). 늘리면 그만큼 진짜로 잡아요.
        FileId::Ram(_) if end <= size => Ok(0),
        FileId::Ram(_) if keep => Err(SysError::OpNotSupp),
        FileId::Ram(_) => vfs::set_size(file, end).map(|_| 0),
        FileId::Disk(slot, ino) => {
            vfs::writable(file)?;
            if end > crate::diskfs::MAX_FILE_SIZE {
                return Err(SysError::FileTooBig);
            }
            // 모자랄 게 뻔하면 디스크를 다 채워 보지 않고 바로 알려요.
            let free = vfs::disk(slot, |d| d.stats())?.free_blocks as u64;
            if end.saturating_sub(size.max(offset as u64)) / 4096 > free {
                return Err(SysError::NoSpace);
            }
            // 블록을 모두 받은 다음에야 길이를 늘려요. 도중에 멈추면 파일 끝 뒤로 받은 것은 돌려줘요.
            vfs::flush_file(FileId::Disk(slot, ino))?; // (54단계) 디스크 락을 오래 쥐지 않게 미리 나눠 내보내요.
            let mut at = offset as u64;
            while at < end {
                let n = (CHUNK as u64 - at % CHUNK as u64).min(end - at);
                let mut r = vfs::disk(slot, |d| d.allocate(ino, at, n));
                at += n;
                vfs::let_interrupts_in();
                if r.is_ok() && at < end && scheduler::signal_pending() {
                    r = Err(SysError::Interrupted);
                }
                if let Err(e) = r {
                    let _ = vfs::disk(slot, |d| d.trim_tail(ino));
                    return Err(e);
                }
            }
            if !keep && end > size {
                vfs::set_size(file, end)?;
            }
            crate::inotify::target(file, crate::inotify::IN_MODIFY);
            Ok(0)
        }
        _ => Err(SysError::NoDevice),
    }
}

/// 디스크 파일이면 곧 읽을 블록을 캐시로 미리 읽어요(한 번에 1 MiB까지). 램디스크 파일은 할 일이 없어요.
fn readahead(fd: u64, offset: i64, count: u64) -> SysResult {
    let (_, file) = match readable_file(fd) {
        Err(SysError::IsDir) => return Err(SysError::Invalid),
        r => r?,
    };
    if vfs::meta(file)?.mode & vfs::S_IFMT != vfs::S_IFREG || offset < 0 {
        return Err(SysError::Invalid);
    }
    if let FileId::Disk(..) = file {
        let mut buf = vec![0u8; CHUNK];
        let mut at = offset as usize;
        let end = at.saturating_add(count.min(1 << 20) as usize);
        while at < end {
            match vfs::read(file, at, &mut buf[..(end - at).min(CHUNK)]) {
                Ok(n) if n > 0 => at += n,
                _ => break,
            }
        }
    }
    Ok(0)
}

/// (48단계) sync_file_range
fn sync_file_range(fd: u64, offset: i64, len: i64, flags: u64) -> SysResult {
    if flags & !7 != 0 || offset < 0 || len < 0 || offset.checked_add(len).is_none() {
        return Err(SysError::Invalid);
    }
    let open = syscall::file(fd)?;
    match &open.handle {
        _ if open.path_only() => Err(SysError::BadFd),
        // (54단계) 범위와 플래그를 가리지 않고 파일 전체를 장치로 보내요. 장치의 쓰기 캐시는 (리눅스처럼) 비우지 않아요.
        Handle::File { file, .. } | Handle::Dir { file, .. } => {
            let id = *file;
            drop(open);
            vfs::flush_file(id).map(|_| 0)
        }
        _ => Err(SysError::Spipe),
    }
}

/// mincore: 페이지마다 1바이트, 지금 메모리에 붙어 있으면 1. 받지 않은 주소가 끼어 있으면 ENOMEM.
fn mincore(addr: u64, len: u64, out: u64) -> SysResult {
    use crate::memory::PAGE_SIZE;
    if addr % PAGE_SIZE != 0 {
        return Err(SysError::Invalid);
    }
    let len = len.checked_add(PAGE_SIZE - 1).ok_or(SysError::NoMemory)? & !(PAGE_SIZE - 1);
    let end = addr.checked_add(len).filter(|e| *e <= crate::memory::USER_END).ok_or(SysError::NoMemory)?;
    let pages = len / PAGE_SIZE;
    let mut done = 0;
    while done < pages {
        let n = (pages - done).min(4096);
        let (start, stop) = (addr + done * PAGE_SIZE, addr + (done + n) * PAGE_SIZE);
        // 이 조각을 덮는 구역이 빈틈없이 이어지나요? 실행 파일의 코드·데이터는 구역 표에 없을 수 있어서 붙은 페이지도 쳐요.
        let (l4, regions) = scheduler::with_current(|t| {
            let u = t.user.as_ref().unwrap();
            let r: Vec<(u64, u64)> = u.mm().regions.iter().filter(|r| r.start < stop && r.end > start).map(|r| (r.start, r.end)).collect();
            (u.l4, r)
        });
        let mut v = vec![0u8; n as usize];
        for (i, slot) in v.iter_mut().enumerate() {
            let page = start + i as u64 * PAGE_SIZE;
            *slot = crate::memory::translate(l4, page).is_some() as u8;
            if *slot == 0 && !regions.iter().any(|r| r.0 <= page && page < r.1) {
                return Err(SysError::NoMemory);
            }
        }
        debug_assert!(stop <= end);
        write_user(out + done, &v)?;
        done += n;
        // 아주 큰 범위(PROT_NONE으로 잡아 둔 수십 GiB)를 보는 동안에도 다른 프로세스가 돌게 해요.
        scheduler::reschedule();
        scheduler::exit_if_dying();
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// openat2
// ---------------------------------------------------------------------------

const RESOLVE_NO_XDEV: u64 = 1;
const RESOLVE_NO_MAGICLINKS: u64 = 2;
const RESOLVE_NO_SYMLINKS: u64 = 4;
const RESOLVE_BENEATH: u64 = 8;
const RESOLVE_IN_ROOT: u64 = 0x10;
const RESOLVE_CACHED: u64 = 0x20;

/// openat2: 열기 깃발을 엄격히 보고(모르는 비트는 EINVAL), 경로를 푸는 길을 좁힐 수 있어요.
/// 경로를 조건대로 한 칸씩 다 풀어 링크 없는 절대 경로를 만들고, 그걸로 보통 open을 해요. 두 일은 큰 커널 잠금 안에서
/// 쉬지 않고 이어져서, 그 사이에 다른 프로세스가 링크를 바꿔치기할 수 없어요. 정책(38단계) 검사는 open이 그대로 해요.
fn openat2(dirfd: i64, ptr: u64, how: u64, size: u64) -> SysResult {
    if size < 24 {
        return Err(SysError::Invalid);
    }
    if size > 4096 {
        return Err(SysError::TooBig);
    }
    let h = syscall::user_bytes(how, size)?;
    if h[24..].iter().any(|b| *b != 0) {
        return Err(SysError::TooBig); // 우리가 모르는 새 칸을 써요.
    }
    let at = |i: usize| u64::from_le_bytes(h[i..i + 8].try_into().unwrap());
    let (mut flags, mode, resolve) = (at(0), at(8), at(16));
    // O_ACCMODE, CREAT, EXCL, NOCTTY, TRUNC, APPEND, NONBLOCK, DSYNC, FASYNC, DIRECT, LARGEFILE, DIRECTORY,
    // NOFOLLOW, NOATIME, CLOEXEC, SYNC, PATH, TMPFILE
    const KNOWN: u64 = 0o3 | 0o100 | 0o200 | 0o400 | 0o1000 | 0o2000 | 0o4000 | 0o10000 | 0o20000 | 0o40000 | 0o100000
        | 0o200000 | 0o400000 | 0o1000000 | 0o2000000 | 0o4000000 | 0o10000000 | 0o20000000;
    const O_TMPFILE: u64 = 0o20000000;
    if flags & !KNOWN != 0 || resolve & !0x3f != 0 || resolve & RESOLVE_BENEATH != 0 && resolve & RESOLVE_IN_ROOT != 0 {
        return Err(SysError::Invalid);
    }
    if flags & O_TMPFILE != 0 {
        return Err(SysError::OpNotSupp);
    }
    if mode & !0o7777 != 0 || mode != 0 && flags & lfs::O_CREAT == 0 {
        return Err(SysError::Invalid);
    }
    if flags & lfs::O_PATH != 0 && flags & !(lfs::O_PATH | lfs::O_DIRECTORY | lfs::O_NOFOLLOW | lfs::O_CLOEXEC) != 0 {
        return Err(SysError::Invalid);
    }
    if resolve & RESOLVE_CACHED != 0 {
        return Err(SysError::Again); // 캐시만으로 풀었다고 말할 수 없어요. 부른 쪽이 이 비트 없이 다시 해요.
    }
    if resolve == 0 {
        return lfs::open_abs(lfs::path_at(dirfd, ptr)?, flags, mode);
    }
    let raw = crate::linux::c_string(ptr, 4096)?;
    let path = core::str::from_utf8(&raw).map_err(|_| SysError::NotFound)?;
    if path.is_empty() {
        return Err(SysError::NotFound);
    }
    let base = if path.starts_with('/') && resolve & (RESOLVE_BENEATH | RESOLVE_IN_ROOT) == 0 {
        String::from("/")
    } else {
        base_of(dirfd)?
    };
    let follow = flags & lfs::O_NOFOLLOW == 0 && !(flags & lfs::O_CREAT != 0 && flags & lfs::O_EXCL != 0);
    let (full, done) = confine(&base, path, resolve, follow)?;
    if done {
        flags |= lfs::O_NOFOLLOW; // 다 풀었으니 마지막 칸도 더 따라가지 않아요.
    }
    lfs::open_abs(full, flags, mode)
}

/// 기준 디렉터리의 진짜 경로. 열린 번호는 연 때의 경로를 기억하는데, 그 사이 이름이 바뀌어 다른 것이 거기 있으면 ENOENT예요.
fn base_of(dirfd: i64) -> Result<String, SysError> {
    if dirfd == lfs::AT_FDCWD {
        return vfs::canonical(&vfs::cwd());
    }
    let open = syscall::file(dirfd as u64)?;
    let Handle::Dir { file, path, .. } = &open.handle else { return Err(SysError::NotDir) };
    // (43단계) 열린 번호는 진짜 경로를 기억해요. chroot했으면 그 루트 안 경로로 풀고, 밖이면 EACCES예요(base_dir와 같아요).
    let real = vfs::canonical(&vfs::view_path(path).ok_or(SysError::Access)?)?;
    if vfs::walk(&real, false)?.id != *file {
        return Err(SysError::NotFound);
    }
    Ok(real)
}

/// 지나온 디렉터리 한 칸: 무엇인지, 이름, 어느 마운트에 있는지(그 마운트의 루트)
struct Step {
    id: FileId,
    name: String,
    mount: FileId,
}

/// base 아래에서 path를 resolve 조건대로 풀어요. 링크도 ".."도 없는 절대 경로와 true를 돌려줘요(마지막 칸은 없을 수도
/// 있어요). 막지 않은 마법 링크로 끝나면 그 링크의 경로와 false예요.
fn confine(base: &str, path: &str, resolve: u64, follow: bool) -> Result<(String, bool), SysError> {
    let c = vfs::cred();
    let scoped = resolve & (RESOLVE_BENEATH | RESOLVE_IN_ROOT) != 0;
    let root = vfs::root_id();
    let mut stack = vec![Step { id: root, name: String::new(), mount: root }];
    for name in vfs::split(base) {
        let cur = stack.last().unwrap();
        let (id, crossed) = child(cur.id, &name)?;
        let mount = if crossed { id } else { cur.mount };
        stack.push(Step { id, name, mount });
    }
    let floor = stack.len(); // scoped면 이 아래로 못 내려가요.
    let mount = stack.last().unwrap().mount;
    let same_mount = |s: &Step| resolve & RESOLVE_NO_XDEV == 0 || s.mount == mount;
    // 절대 경로를 만났을 때: BENEATH는 안 되고, IN_ROOT는 기준 디렉터리, 아니면 진짜 루트로 가요.
    let jump = |stack: &mut Vec<Step>| -> Result<(), SysError> {
        if resolve & RESOLVE_BENEATH != 0 {
            return Err(SysError::CrossDevice);
        }
        stack.truncate(if scoped { floor } else { 1 });
        if same_mount(stack.last().unwrap()) { Ok(()) } else { Err(SysError::CrossDevice) }
    };
    if path.starts_with('/') {
        jump(&mut stack)?;
    }
    let mut must_be_dir = path.ends_with('/');
    let mut comps = vfs::split(path);
    let mut links = 0;
    while let Some(name) = comps.pop_front() {
        let cur = stack.last().unwrap();
        let m = vfs::meta(cur.id)?;
        if !m.is_dir() {
            return Err(SysError::NotDir);
        }
        if name == "." {
            must_be_dir |= comps.is_empty();
            continue;
        }
        if !vfs::permitted(&m, &c, vfs::X_OK) {
            return Err(SysError::Access);
        }
        if name == ".." {
            must_be_dir |= comps.is_empty();
            if scoped && stack.len() == floor {
                if resolve & RESOLVE_BENEATH != 0 {
                    return Err(SysError::CrossDevice);
                }
                continue; // IN_ROOT: 루트의 ".."은 루트예요.
            }
            if stack.len() > 1 {
                stack.pop();
            }
            if !same_mount(stack.last().unwrap()) {
                return Err(SysError::CrossDevice);
            }
            continue;
        }
        let last = comps.is_empty();
        let (id, crossed) = match child(cur.id, &name) {
            // 마지막 칸이 없으면 그 자리의 경로를 줘요(O_CREAT가 만들어요. 아니면 open이 ENOENT를 내요).
            Err(SysError::NotFound) if last && !must_be_dir => return Ok((text(&stack, Some(&name), false), true)),
            r => r?,
        };
        if vfs::is_link(id) && (!last || follow || must_be_dir) {
            if resolve & RESOLVE_NO_SYMLINKS != 0 {
                return Err(SysError::Loop);
            }
            links += 1;
            if links > 40 {
                return Err(SysError::Loop);
            }
            let target = vfs::readlink_id(id)?;
            // /proc의 "마법 링크"(exe, cwd, fd/N ...): 글자가 아니라 물건을 바로 가리켜요. 좁혀 풀 때는 밖으로 새는 길이라 막아요.
            if let FileId::Proc(p) = id {
                let magic = crate::procfs::fd_target(p).is_some() || target.starts_with('/') || target.contains(':');
                if magic && resolve & RESOLVE_NO_MAGICLINKS != 0 {
                    return Err(SysError::Loop);
                }
                if magic && (scoped || resolve & RESOLVE_NO_XDEV != 0) {
                    return Err(SysError::CrossDevice);
                }
                if magic && last {
                    // 마법 링크를 여는 것 자체는 막지 않았어요: 보통 open이 하던 대로 해요.
                    return Ok((text(&stack, Some(&name), false), false));
                }
            }
            if target.starts_with('/') {
                jump(&mut stack)?;
            }
            if last {
                must_be_dir |= target.ends_with('/');
            }
            let mut ahead = vfs::split(&target);
            ahead.extend(comps.drain(..));
            comps = ahead;
            continue;
        }
        if vfs::is_link(id) && resolve & RESOLVE_NO_SYMLINKS != 0 && follow {
            return Err(SysError::Loop);
        }
        let mount = if crossed { id } else { cur.mount };
        let step = Step { id, name, mount };
        if !same_mount(&step) {
            return Err(SysError::CrossDevice);
        }
        stack.push(step);
    }
    if must_be_dir && !vfs::meta(stack.last().unwrap().id)?.is_dir() {
        return Err(SysError::NotDir);
    }
    Ok((text(&stack, None, must_be_dir), true))
}

/// 디렉터리의 한 칸과, 마운트를 건너갔는지
fn child(dir: FileId, name: &str) -> Result<(FileId, bool), SysError> {
    let id = vfs::lookup_in(dir, name)?;
    let crossed = matches!(dir, FileId::Ram(_) | FileId::Disk(..)) && vfs::raw_child(dir, name) != id;
    Ok((id, crossed))
}

fn text(stack: &[Step], more: Option<&str>, dir: bool) -> String {
    let mut s = String::new();
    for n in stack[1..].iter().map(|x| x.name.as_str()).chain(more) {
        s.push('/');
        s.push_str(n);
    }
    if s.is_empty() || dir {
        s.push('/');
    }
    s
}

// ---------------------------------------------------------------------------
// renameat2(RENAME_EXCHANGE)
// ---------------------------------------------------------------------------

/// 두 경로가 가리키는 것을 한 번에 맞바꿔요. 권한은 rename을 두 번 하는 것과 같아요.
pub fn exchange(old: &str, new: &str) -> Result<(), SysError> {
    let c = vfs::cred();
    let busy = |e| if e == SysError::Exists { SysError::Busy } else { e };
    let (a, an) = vfs::walk_parent(old).map_err(busy)?;
    let (b, bn) = vfs::walk_parent(new).map_err(busy)?;
    crate::policy::check_path(old, false, crate::policy::Access::Write)?;
    crate::policy::check_path(new, false, crate::policy::Access::Write)?;
    if vfs::is_mountpoint(a, &an) || vfs::is_mountpoint(b, &bn) {
        return Err(SysError::Busy);
    }
    vfs::may_create(a, &c)?;
    vfs::may_create(b, &c)?;
    let (x, y) = (vfs::lookup_in(a, &an)?, vfs::lookup_in(b, &bn)?);
    vfs::sticky_ok(a, x, &c)?;
    vfs::sticky_ok(b, y, &c)?;
    if x == y {
        return Ok(());
    }
    // 하나가 다른 하나를 품고 있으면 안 돼요(디렉터리가 자기 안으로 들어가요).
    let place = |dir: &str, name: &str| vfs::canonical(&vfs::parent_text(dir)).map(|p| if p == "/" { alloc::format!("/{}", name) } else { alloc::format!("{}/{}", p, name) });
    let (px, py) = (place(old, &an)?, place(new, &bn)?);
    if py.starts_with(&alloc::format!("{}/", px)) || px.starts_with(&alloc::format!("{}/", py)) {
        return Err(SysError::Invalid);
    }
    let (u, v) = (crate::undo::naming(a, &an, old)?, crate::undo::naming(b, &bn, new)?); // (50단계)
    let r = match (a, b) {
        (FileId::Ram(p), FileId::Ram(q)) => vfs::ram(|r| r.exchange(p, &an, q, &bn)),
        (FileId::Disk(s, p), FileId::Disk(t, q)) if s == t => vfs::disk(s, |d| d.exchange(p, &an, q, &bn)),
        _ => Err(SysError::CrossDevice),
    };
    if r.is_ok() && a != b && (crate::undo::is_dir_node(x) || crate::undo::is_dir_node(y)) {
        crate::undo::dir_moved(&u);
    }
    u.done(r.is_ok(), false);
    v.done(r.is_ok(), false);
    r?;
    let (px, py) = (vfs::real_path(&px), vfs::real_path(&py));
    scheduler::folders_moved(&[(px.clone(), py.clone()), (py, px)]);
    if crate::inotify::active() {
        crate::inotify::moved(a, &an, b, &bn, x);
        crate::inotify::moved(b, &bn, a, &an, y);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 파일 잠금
// ---------------------------------------------------------------------------
//
// 세 가지가 있고, 리눅스처럼 flock은 나머지 둘과 서로 보지 않아요.
//   - flock(2):            열린 파일(OpenFile)의 것. 파일 전체. 마지막 번호가 닫힐 때 풀려요.
//   - fcntl F_SETLK:       프로세스의 것. 바이트 범위. 그 프로세스가 그 파일의 번호를 "하나라도" 닫으면 모두 풀려요(POSIX).
//   - fcntl F_OFD_SETLK:   열린 파일의 것. 바이트 범위. F_SETLK와 서로 막아요.
// 모두 권고(advisory) 잠금이라 read/write는 막지 않아요.
//
// 기다리기: 못 잡으면 LOCK_WAIT 번호로 자고, 누가 풀 때마다 모두 깨어 다시 봐요. F_SETLKW는 서로 기다리는 고리가 생기면
// EDEADLK예요(프로세스 하나가 한 번에 하나를 기다린다고 보고 64번까지 따라가요. flock과 OFD는 리눅스처럼 안 봐요).
// 개수 제한: 모두 합쳐 8192개, root가 아니면 사용자마다 1024개. 넘으면 ENOLCK.

const LOCKS_MAX: usize = 8192;
const LOCKS_PER_UID: usize = 1024;

/// 무엇을 잠갔나: 파일이면 (종류, 디스크 칸, 아이노드), 파이프·소켓이면 그 물건의 주소
type Key = (u8, u64, u64);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Owner {
    /// 프로세스 번호
    Process(u64),
    /// 열린 파일의 주소
    Open(usize),
}

#[derive(Clone, Copy, Debug)]
struct Lock {
    owner: Owner,
    uid: u32,
    pid: u64,
    write: bool,
    /// [start, end]. 끝까지면 u64::MAX
    start: u64,
    end: u64,
}

#[derive(Default)]
struct Locks {
    whole: Vec<Lock>,
    ranges: Vec<Lock>,
}

struct Table {
    files: BTreeMap<Key, Locks>,
    count: usize,
    /// F_SETLKW로 기다리는 중: (태스크, 프로세스, 막고 있는 프로세스)
    waits: Vec<(u64, u64, u64)>,
}

pub static LOCK_CLASS: LockClass = LockClass::new("file-locks", crate::lock::rank::FILE_LOCKS);
static LOCKS: IrqLock<Table> = IrqLock::named(&LOCK_CLASS, Table { files: BTreeMap::new(), count: 0, waits: Vec::new() });
/// 잠금 수. 0이면 파일을 닫을 때 락도 안 잡아요.
static COUNT: AtomicUsize = AtomicUsize::new(0);
static LOCK_WAIT: AtomicU64 = AtomicU64::new(0);

fn wait_id() -> u64 {
    match LOCK_WAIT.load(Ordering::SeqCst) {
        0 => {
            let id = crate::pipe::new_wait_id();
            LOCK_WAIT.compare_exchange(0, id, Ordering::SeqCst, Ordering::SeqCst).map_or_else(|old| old, |_| id)
        }
        id => id,
    }
}

fn key_of(h: &Handle) -> Key {
    let id = match h {
        Handle::File { file, .. } | Handle::Dir { file, .. } => *file,
        Handle::Keyboard | Handle::Console => FileId::Dev(vfs::DEV_TTY1),
        Handle::Null => FileId::Dev(vfs::DEV_NULL),
        Handle::PtySlave(t) => FileId::Dev(vfs::DEV_PTS_BASE + t.index as u16),
        Handle::PtyMaster(t) => return (6, Arc::as_ptr(t) as usize as u64, 0),
        Handle::PipeRead(p) | Handle::PipeWrite(p) | Handle::PipeBoth(p) => return (4, p.id, 0),
        Handle::Socket(s) => return (5, Arc::as_ptr(s) as usize as u64, 0),
        Handle::Epoll(e) => return (7, Arc::as_ptr(e) as usize as u64, 0),
        Handle::EventFd(e) => return (8, Arc::as_ptr(e) as usize as u64, 0),
        Handle::Anon(a) => return (9, a.wait_id(), 0),
        Handle::Udp { id } => return (10, *id as u64, 0),
        Handle::Tcp { conn } => return (11, conn.id as u64, 0),
    };
    match id {
        FileId::Ram(i) => (0, 0, i as u64),
        FileId::Disk(s, i) => (1, s as u64, i as u64),
        FileId::Dev(d) => (2, 0, d as u64),
        FileId::Proc(_) => (3, 0, vfs::meta(id).map_or(0, |m| m.ino)),
    }
}

impl Table {
    /// 막는 잠금 하나. 이미 끝난 프로세스의 것은 지우고 봐요(끝내기 길이 놓친 것이 있어도 영원히 막히지 않게).
    fn blocker(&mut self, key: Key, flock: bool, want: &Lock) -> Option<Lock> {
        let l = self.files.get_mut(&key)?;
        let list = if flock { &mut l.whole } else { &mut l.ranges };
        loop {
            let i = list.iter().position(|o| o.owner != want.owner && o.start <= want.end && want.start <= o.end && (o.write || want.write))?;
            match list[i].owner {
                Owner::Process(p) if !scheduler::tgid_alive(p) => {
                    list.remove(i);
                    self.count -= 1;
                }
                _ => return Some(list[i]),
            }
        }
    }

    fn room(&self, uid: u32, more: usize) -> bool {
        if self.count + more > LOCKS_MAX {
            return false;
        }
        // 전체가 한 사용자의 몫보다 적으면 세어 볼 것도 없어요.
        uid == 0 || self.count + more <= LOCKS_PER_UID || {
            let mine: usize = self.files.values().map(|l| l.whole.iter().chain(l.ranges.iter()).filter(|x| x.uid == uid).count()).sum();
            mine + more <= LOCKS_PER_UID
        }
    }

    /// 범위 잠금 바꾸기: 내 것 가운데 겹치는 부분을 잘라 내고(kind가 None이면 풀기만), 새 범위를 넣고, 같은 종류로 맞닿은 것은 이어요.
    fn set_range(&mut self, key: Key, want: Lock, unlock: bool) -> Result<(), SysError> {
        let old: Vec<Lock> = self.files.get(&key).map(|l| l.ranges.iter().filter(|o| o.owner == want.owner).copied().collect()).unwrap_or_default();
        let mut mine: Vec<Lock> = Vec::new();
        let mut new = want;
        for o in &old {
            let touches = o.start <= new.end.saturating_add(1) && new.start <= o.end.saturating_add(1);
            if !unlock && o.write == want.write && touches {
                new.start = new.start.min(o.start);
                new.end = new.end.max(o.end);
                continue;
            }
            if o.end < want.start || o.start > want.end {
                mine.push(*o);
                continue;
            }
            if o.start < want.start {
                mine.push(Lock { end: want.start - 1, ..*o });
            }
            if o.end > want.end {
                mine.push(Lock { start: want.end + 1, ..*o });
            }
        }
        if !unlock {
            mine.push(new);
        }
        if mine.len() > old.len() && !self.room(want.uid, mine.len() - old.len()) {
            return Err(SysError::NoLock);
        }
        mine.sort_by_key(|l| l.start);
        self.count = self.count + mine.len() - old.len();
        let l = self.files.entry(key).or_default();
        l.ranges.retain(|o| o.owner != want.owner);
        l.ranges.extend(mine);
        self.tidy(key);
        Ok(())
    }

    fn tidy(&mut self, key: Key) {
        if self.files.get(&key).is_some_and(|l| l.whole.is_empty() && l.ranges.is_empty()) {
            self.files.remove(&key);
        }
    }

    /// me가 blocker를 기다리면 서로 기다리는 고리가 생기나요?
    fn deadlock(&self, me: u64, blocker: u64) -> bool {
        let mut at = blocker;
        for _ in 0..64 {
            if at == me {
                return true;
            }
            match self.waits.iter().find(|w| w.1 == at) {
                Some(w) => at = w.2,
                None => return false,
            }
        }
        false
    }
}

/// 표를 고치고, 잠금이 줄었으면 기다리던 쪽을 깨워요(깨우기는 락을 놓은 뒤에).
fn with_table<R>(f: impl FnOnce(&mut Table) -> R) -> R {
    let mut t = LOCKS.lock();
    let r = f(&mut t);
    COUNT.store(t.count, Ordering::SeqCst);
    r
}

/// 걸린 잠금이 하나라도 있나요?
pub fn any_locks() -> bool {
    COUNT.load(Ordering::SeqCst) != 0
}

fn release(f: impl FnOnce(&mut Table)) {
    if COUNT.load(Ordering::SeqCst) == 0 {
        return;
    }
    let changed = with_table(|t| {
        let before = t.count;
        f(t);
        t.count != before
    });
    if changed {
        scheduler::wake_pipe_waiters(wait_id());
    }
}

fn drop_owner(t: &mut Table, key: Key, owner: Owner) {
    if let Some(l) = t.files.get_mut(&key) {
        let before = l.whole.len() + l.ranges.len();
        l.whole.retain(|o| o.owner != owner);
        l.ranges.retain(|o| o.owner != owner);
        t.count -= before - l.whole.len() - l.ranges.len();
    }
    t.tidy(key);
}

/// 열린 파일이 사라져요(OpenFile::drop): flock과 OFD 잠금을 풀어요.
pub fn open_file_gone(open: &OpenFile) {
    if COUNT.load(Ordering::SeqCst) != 0 {
        let key = key_of(&open.handle);
        release(|t| drop_owner(t, key, Owner::Open(open as *const OpenFile as usize)));
    }
}

/// 이 프로세스가 번호 하나를 닫았어요(close, dup2, exec): 그 파일의 fcntl 잠금이 모두 풀려요.
pub fn fd_closed(open: Option<&Fd>) {
    if let Some(Handle::Anon(a)) = open.map(|o| &o.handle) {
        crate::mqueue::fd_closed(&**a);
    }
    if let (Some(open), true) = (open, COUNT.load(Ordering::SeqCst) != 0) {
        let key = key_of(&open.handle);
        let me = scheduler::current_tgid();
        release(|t| drop_owner(t, key, Owner::Process(me)));
    }
}

/// 프로세스가 끝나요.
pub fn process_gone(tgid: u64) {
    release(|t| {
        let keys: Vec<Key> = t.files.iter().filter(|(_, l)| l.ranges.iter().any(|o| o.owner == Owner::Process(tgid))).map(|(k, _)| *k).collect();
        for k in keys {
            drop_owner(t, k, Owner::Process(tgid));
        }
    });
}

fn open_addr(open: &Fd) -> usize {
    Arc::as_ptr(open) as usize
}

/// 될 때까지(또는 바로) 잠가요. 기다리는 동안 열린 파일을 쥐고 있지 않고, 깨어날 때마다 번호가 그대로인지 봐요.
fn acquire(fd: u64, first: usize, wait: bool, posix: bool, mut step: impl FnMut(&Fd, &mut Table) -> Result<Option<Lock>, SysError>) -> SysResult {
    let (tid, me) = (scheduler::current_id(), scheduler::current_tgid());
    loop {
        let seq = scheduler::poll_seq();
        let open = syscall::file(fd)?;
        if open_addr(&open) != first {
            return Err(SysError::BadFd); // 기다리는 사이 다른 스레드가 닫았어요.
        }
        let blocked = with_table(|t| {
            t.waits.retain(|w| w.0 != tid);
            let b = step(&open, t)?;
            if let (Some(b), true, true) = (b, posix, wait) {
                if let Owner::Process(p) = b.owner {
                    if t.deadlock(me, p) {
                        return Err(SysError::Deadlock);
                    }
                    t.waits.push((tid, me, p));
                }
            }
            Ok(b.is_some())
        });
        drop(open);
        if !blocked? {
            return Ok(0);
        }
        if !wait {
            return Err(SysError::Again);
        }
        if !scheduler::signal_pending() {
            scheduler::wait_for_pipe(wait_id(), seq);
        }
        // (43단계 점검) 자는 동안 온 시그널부터 봐요. 안 그러면 SIGSTOP을 받은 프로세스가 잠금을 잡은 채로 멈춰요.
        if scheduler::signal_pending() {
            with_table(|t| t.waits.retain(|w| w.0 != tid));
            return Err(SysError::Interrupted);
        }
    }
}

fn flock(fd: u64, op: u64) -> SysResult {
    const LOCK_SH: u64 = 1;
    const LOCK_EX: u64 = 2;
    const LOCK_NB: u64 = 4;
    const LOCK_UN: u64 = 8;
    let op = op as u32 as u64; // 리눅스의 op는 32비트예요.
    // (43단계 점검) 잘못된 op는 번호를 보기 전에 EINVAL이에요(리눅스처럼).
    if !matches!(op & !LOCK_NB, LOCK_SH | LOCK_EX | LOCK_UN) {
        return Err(SysError::Invalid);
    }
    let open = syscall::file(fd)?;
    if open.path_only() {
        return Err(SysError::BadFd);
    }
    let (key, first) = (key_of(&open.handle), open_addr(&open));
    drop(open);
    let owner = Owner::Open(first);
    let write = match op & !LOCK_NB {
        LOCK_UN => {
            release(|t| {
                if let Some(l) = t.files.get_mut(&key) {
                    let before = l.whole.len();
                    l.whole.retain(|o| o.owner != owner);
                    t.count -= before - l.whole.len();
                }
                t.tidy(key);
            });
            return Ok(0);
        }
        op => op == LOCK_EX,
    };
    let want = Lock { owner, uid: vfs::cred().uid, pid: scheduler::current_tgid(), write, start: 0, end: u64::MAX };
    // 종류를 바꾸면(공유 <-> 혼자) 옛 잠금을 먼저 놓아요. 그 사이 남이 잡을 수 있고, NB로 실패하면 옛것도 없어요(리눅스와 같아요).
    let mut same = false;
    release(|t| {
        if let Some(l) = t.files.get_mut(&key) {
            same = l.whole.iter().any(|o| o.owner == owner && o.write == write);
            if !same {
                let before = l.whole.len();
                l.whole.retain(|o| o.owner != owner);
                t.count -= before - l.whole.len();
            }
        }
        t.tidy(key);
    });
    if same {
        return Ok(0);
    }
    acquire(fd, first, op & LOCK_NB == 0, false, |_, t| {
        if let Some(b) = t.blocker(key, true, &want) {
            return Ok(Some(b));
        }
        if !t.room(want.uid, 1) {
            return Err(SysError::NoLock);
        }
        let l = t.files.entry(key).or_default();
        if !l.whole.iter().any(|o| o.owner == owner) {
            l.whole.push(want);
            t.count += 1;
        }
        Ok(None)
    })
}

/// fcntl의 잠금 명령 여섯. struct flock(32바이트): l_type i16, l_whence i16, l_start i64(8), l_len i64(16), l_pid i32(24)
pub fn fcntl_lock(fd: u64, cmd: u64, arg: u64) -> SysResult {
    const F_RDLCK: i16 = 0;
    const F_WRLCK: i16 = 1;
    const F_UNLCK: i16 = 2;
    let (get, wait, ofd) = match cmd {
        5 => (true, false, false),
        6 => (false, false, false),
        7 => (false, true, false),
        36 => (true, false, true),
        37 => (false, false, true),
        _ => (false, true, true),
    };
    let mut raw = [0u8; 32];
    raw.copy_from_slice(syscall::user_bytes(arg, 32)?);
    let kind = i16::from_le_bytes([raw[0], raw[1]]);
    let whence = i16::from_le_bytes([raw[2], raw[3]]);
    let field = |i: usize| i64::from_le_bytes(raw[i..i + 8].try_into().unwrap());
    let (start, len) = (field(8), field(16));
    if ofd && raw[24..28] != [0; 4] {
        return Err(SysError::Invalid); // l_pid는 0이어야 해요.
    }
    let open = syscall::file(fd)?;
    if open.path_only() {
        return Err(SysError::BadFd);
    }
    let base = match whence {
        0 => 0,
        1 => open.offset.load(Ordering::Relaxed) as i64,
        2 => match &open.handle {
            Handle::File { file, .. } => vfs::size(*file)? as i64,
            _ => 0,
        },
        _ => return Err(SysError::Invalid),
    };
    let start = base.checked_add(start).ok_or(SysError::Overflow)?;
    // len이 음수면 [start + len, start - 1], 0이면 끝까지
    let (start, end) = match len {
        0 => (start, u64::MAX),
        l if l > 0 => (start, start.checked_add(l - 1).ok_or(SysError::Overflow)? as u64),
        l => (start.checked_add(l).ok_or(SysError::Overflow)?, start.wrapping_sub(1) as u64),
    };
    if start < 0 {
        return Err(SysError::Invalid);
    }
    let write = match kind {
        F_RDLCK => false,
        F_WRLCK => true,
        F_UNLCK if !get => false,
        _ => return Err(SysError::Invalid),
    };
    let first = open_addr(&open);
    let me = scheduler::current_tgid();
    let owner = if ofd { Owner::Open(first) } else { Owner::Process(me) };
    let want = Lock { owner, uid: vfs::cred().uid, pid: me, write, start: start as u64, end };
    let key = key_of(&open.handle);
    if get {
        drop(open);
        match with_table(|t| t.blocker(key, false, &want)) {
            None => raw[..2].copy_from_slice(&F_UNLCK.to_le_bytes()),
            Some(b) => {
                raw[..2].copy_from_slice(&(if b.write { F_WRLCK } else { F_RDLCK }).to_le_bytes());
                raw[2..4].fill(0);
                raw[8..16].copy_from_slice(&b.start.to_le_bytes());
                let len = if b.end == u64::MAX { 0 } else { b.end - b.start + 1 };
                raw[16..24].copy_from_slice(&len.to_le_bytes());
                let pid = if let Owner::Process(p) = b.owner { p as i32 } else { -1 };
                raw[24..28].copy_from_slice(&pid.to_le_bytes());
            }
        }
        write_user(arg, &raw)?;
        return Ok(0);
    }
    if kind == F_UNLCK {
        drop(open);
        let mut r = Ok(());
        // 가운데를 풀면 개수가 늘 수도 있어서, 줄었는지로 판단하지 않고 언제나 깨워요.
        with_table(|t| r = t.set_range(key, want, true));
        scheduler::wake_pipe_waiters(wait_id());
        return r.map(|_| 0);
    }
    // 읽기 잠금은 읽을 수 있는 번호로, 쓰기 잠금은 쓸 수 있는 번호로만.
    let allowed = match &open.handle {
        Handle::File { writable, .. } => if write { *writable } else { open.readable() },
        Handle::Dir { .. } => !write,
        Handle::PipeRead(_) => !write,
        Handle::PipeWrite(_) => write,
        _ => true,
    };
    drop(open);
    if !allowed {
        return Err(SysError::BadFd);
    }
    // 쓰기 -> 읽기로 낮추면 남이 들어올 수 있으니 깨워요.
    let r = acquire(fd, first, wait, !ofd, |_, t| match t.blocker(key, false, &want) {
        Some(b) => Ok(Some(b)),
        None => t.set_range(key, want, false).map(|_| None),
    });
    if r.is_ok() && !write {
        scheduler::wake_pipe_waiters(wait_id());
    }
    r
}

/// /proc/locks
pub fn locks_text(s: &mut String) {
    let list: Vec<(Key, bool, Lock)> = {
        let t = LOCKS.lock();
        t.files.iter().flat_map(|(k, l)| l.whole.iter().map(|x| (*k, true, *x)).chain(l.ranges.iter().map(|x| (*k, false, *x)))).collect()
    };
    for (i, (k, flock, l)) in list.iter().enumerate() {
        let (kind, pid) = match (flock, l.owner) {
            (true, _) => ("FLOCK ", l.pid as i64),
            (_, Owner::Process(p)) => ("POSIX ", p as i64),
            _ => ("OFDLCK", -1),
        };
        // 장치와 아이노드는 stat이 보여 주는 것과 같게
        let (dev, ino) = match k.0 {
            0 => vfs::meta(FileId::Ram(k.2 as usize)).map(|m| (m.dev, m.ino)).unwrap_or((vfs::DEV_RAM, k.2)),
            1 => (vfs::disk_devno(k.1 as u8), k.2),
            2 => (vfs::DEV_DEV, k.2),
            _ => (0, k.2),
        };
        let _ = write!(s, "{}: {} ADVISORY  {} {} {:02x}:{:02x}:{} {} ", i + 1, kind, if l.write { "WRITE" } else { "READ " }, pid, dev >> 8, dev & 0xff, ino, l.start);
        let _ = if l.end == u64::MAX { writeln!(s, "EOF") } else { writeln!(s, "{}", l.end) };
    }
}

// ---------------------------------------------------------------------------
// memfd 봉인
// ---------------------------------------------------------------------------
//
// 봉인은 떼지 못해요. 받는 쪽은 "이 파일은 더 바뀌지 않는다"를 믿고 읽어요. 그래서 바꾸는 길을 모두 막아요:
// write·truncate(vfs.rs가 불러요), 쓰기 가능한 MAP_SHARED(linux.rs의 sys_mmap과 mprotect).

const F_SEAL_SEAL: u32 = 1;
const F_SEAL_SHRINK: u32 = 2;
const F_SEAL_GROW: u32 = 4;
const F_SEAL_WRITE: u32 = 8;

pub static SEAL_CLASS: LockClass = LockClass::new("memfd-seals", crate::lock::rank::XATTR);
/// memfd로 만든 램디스크 아이노드 -> 봉인
static SEALS: IrqLock<BTreeMap<usize, u32>> = IrqLock::named(&SEAL_CLASS, BTreeMap::new());
/// 봉인이 하나라도 붙은 적이 있나요(없으면 쓰기 길에서 락을 안 잡아요)
static SEALED: AtomicUsize = AtomicUsize::new(0);

pub fn memfd_created(id: FileId, allow: bool) {
    if let FileId::Ram(i) = id {
        SEALS.lock().insert(i, if allow { 0 } else { F_SEAL_SEAL });
    }
}

pub fn forget_seals(ino: usize) {
    SEALS.lock().remove(&ino);
}

fn seals(ino: usize) -> u32 {
    if SEALED.load(Ordering::Relaxed) == 0 { 0 } else { SEALS.lock().get(&ino).copied().unwrap_or(0) }
}

pub fn write_sealed(id: FileId) -> bool {
    matches!(id, FileId::Ram(i) if seals(i) & F_SEAL_WRITE != 0)
}

pub fn seal_write(ino: usize, offset: usize, len: usize) -> Result<(), SysError> {
    let s = seals(ino);
    if s & F_SEAL_WRITE != 0 && len != 0 || s & F_SEAL_GROW != 0 && offset.saturating_add(len) > vfs::size(FileId::Ram(ino))? {
        return Err(SysError::Perm);
    }
    Ok(())
}

pub fn seal_resize(ino: usize, len: usize) -> Result<(), SysError> {
    let s = seals(ino);
    if s & (F_SEAL_SHRINK | F_SEAL_GROW) != 0 {
        let size = vfs::size(FileId::Ram(ino))?;
        if s & F_SEAL_SHRINK != 0 && len < size || s & F_SEAL_GROW != 0 && len > size {
            return Err(SysError::Perm);
        }
    }
    Ok(())
}

pub fn get_seals(open: &OpenFile) -> SysResult {
    match open.handle {
        Handle::File { file: FileId::Ram(i), .. } => Ok(SEALS.lock().get(&i).copied().unwrap_or(F_SEAL_SEAL) as u64),
        _ => Err(SysError::Invalid),
    }
}

pub fn add_seals(open: &OpenFile, arg: u64) -> SysResult {
    let Handle::File { file: FileId::Ram(i), writable } = open.handle else { return Err(SysError::Invalid) };
    // F_SEAL_FUTURE_WRITE(0x10), F_SEAL_EXEC(0x20)는 지키지 못해서 받지 않아요.
    if arg & !(F_SEAL_SEAL | F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE) as u64 != 0 {
        return Err(SysError::Invalid);
    }
    if !writable {
        return Err(SysError::Perm);
    }
    // 이미 붙여 둔 MAP_SHARED가 있으면 그걸로 고칠 수 있어요. 어느 쪽이 쓰기 가능한지는 안 세서, 읽기로 붙인 것이 있어도 EBUSY예요.
    if arg & F_SEAL_WRITE as u64 != 0 && crate::shm::mapped(i) {
        return Err(SysError::Busy);
    }
    let mut t = SEALS.lock();
    match t.get_mut(&i) {
        Some(s) if *s & F_SEAL_SEAL == 0 => {
            *s |= arg as u32;
            SEALED.store(1, Ordering::SeqCst);
            Ok(0)
        }
        _ => Err(SysError::Perm),
    }
}
