//! (19단계) 터미널(tty) 줄 규칙. 리눅스의 n_tty와 같은 일을 해요.
//!
//! 18단계까지는 키보드 인터럽트가 직접 한 줄을 편집했고, 프로그램은 언제나 Enter까지 친 한 줄만 받았어요.
//! 그래서 vi, less, 셸의 화살표 키와 기록(history)처럼 "키 하나하나"를 받아야 하는 프로그램이 돌 수 없었어요.
//! 이제 키보드는 바이트(글자와 ESC [ A 같은 화살표 코드)만 만들고, 그 바이트를 어떻게 다룰지는
//! 프로그램이 termios(tcsetattr)로 정해요.
//!   ICANON 켜짐(보통): 커널이 한 줄을 편집해요(지우기, Ctrl+U, Ctrl+W). Enter를 쳐야 읽혀요.
//!   ICANON 꺼짐(raw):  누른 키가 곧바로 읽혀요. vi, less, ash의 줄 편집기가 이렇게 써요.
//!   ECHO: 친 글자를 화면에 다시 보여 줘요. ISIG: Ctrl+C, Ctrl+\, Ctrl+Z를 시그널로 바꿔요.
//!   ICRNL: Enter(\r)를 \n으로. OPOST|ONLCR: 내보낼 때 \n을 \r\n으로.
//! 앞쪽(foreground) 프로세스 그룹만 읽을 수 있어요. 뒤쪽 작업이 읽으려 하면 SIGTTIN으로 멈춰요(작업 제어).

use crate::lock::IrqLock;
use crate::scheduler;
use crate::syscall::{SysError, SysResult};
use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

// c_iflag
const INLCR: u32 = 0o100;
const IGNCR: u32 = 0o200;
const ICRNL: u32 = 0o400;
const IXON: u32 = 0o2000;
const ISTRIP: u32 = 0o40;
/// (37단계) 입력이 UTF-8이에요: 지우기(Backspace, Ctrl+W)가 여러 바이트 글자를 한 글자로 지워요.
const IUTF8: u32 = 0o40000;
// c_oflag
pub const OPOST: u32 = 0o1;
pub const ONLCR: u32 = 0o4;
const OCRNL: u32 = 0o10;
// c_lflag
const ISIG: u32 = 0o1;
const ICANON: u32 = 0o2;
const ECHO: u32 = 0o10;
const ECHOE: u32 = 0o20;
const ECHOK: u32 = 0o40;
const ECHONL: u32 = 0o100;
const NOFLSH: u32 = 0o200;
const TOSTOP: u32 = 0o400;
const ECHOCTL: u32 = 0o1000;
const ECHOKE: u32 = 0o4000;
const IEXTEN: u32 = 0o100000;
// c_cc 번호
const VINTR: usize = 0;
const VQUIT: usize = 1;
const VERASE: usize = 2;
const VKILL: usize = 3;
const VEOF: usize = 4;
const VTIME: usize = 5;
const VMIN: usize = 6;
const VSTART: usize = 8;
const VSTOP: usize = 9;
const VSUSP: usize = 10;
const VEOL: usize = 11;
const VREPRINT: usize = 12;
const VWERASE: usize = 14;
const VLNEXT: usize = 15;
const VEOL2: usize = 16;
const NCCS: usize = 19;

/// 한 줄에 담을 수 있는 최대 글자 수(리눅스와 같아요)
const MAX_CANON: usize = 4095;
/// 읽히기를 기다리는 바이트를 이만큼까지만 쌓아요.
const MAX_INPUT: usize = 16384;
/// 입력 큐에서 "여기서 읽기를 끊어요"(빈 줄의 Ctrl+D = 파일 끝, 또는 줄 중간의 Ctrl+D)
const MARK: u16 = 0x100;

#[derive(Clone, Copy)]
pub struct Termios {
    pub iflag: u32,
    pub oflag: u32,
    pub cflag: u32,
    pub lflag: u32,
    pub line: u8,
    pub cc: [u8; NCCS],
}

impl Termios {
    pub const fn default() -> Termios {
        let mut cc = [0u8; NCCS];
        cc[VINTR] = 3; // Ctrl+C
        cc[VQUIT] = 0x1c; // Ctrl+\
        cc[VERASE] = 0x7f; // Backspace
        cc[VKILL] = 0x15; // Ctrl+U
        cc[VEOF] = 4; // Ctrl+D
        cc[VMIN] = 1;
        cc[VSTART] = 0x11; // Ctrl+Q
        cc[VSTOP] = 0x13; // Ctrl+S
        cc[VSUSP] = 0x1a; // Ctrl+Z
        cc[VREPRINT] = 0x12; // Ctrl+R
        cc[13] = 0x0f; // VDISCARD Ctrl+O
        cc[VWERASE] = 0x17; // Ctrl+W
        cc[VLNEXT] = 0x16; // Ctrl+V
        Termios {
            iflag: ICRNL | IXON | IUTF8,
            oflag: OPOST | ONLCR,
            cflag: 0o277, // B38400 | CS8 | CREAD | HUPCL
            lflag: ISIG | ICANON | ECHO | ECHOE | ECHOK | ECHOCTL | ECHOKE | IEXTEN,
            line: 0,
            cc,
        }
    }

    /// 커널의 struct termios(36바이트) 모양으로
    pub fn to_bytes(&self) -> [u8; 36] {
        let mut b = [0u8; 36];
        b[0..4].copy_from_slice(&self.iflag.to_le_bytes());
        b[4..8].copy_from_slice(&self.oflag.to_le_bytes());
        b[8..12].copy_from_slice(&self.cflag.to_le_bytes());
        b[12..16].copy_from_slice(&self.lflag.to_le_bytes());
        b[16] = self.line;
        b[17..36].copy_from_slice(&self.cc);
        b
    }

    pub fn from_bytes(b: &[u8]) -> Termios {
        let word = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        let mut cc = [0u8; NCCS];
        cc.copy_from_slice(&b[17..36]);
        Termios { iflag: word(0), oflag: word(4), cflag: word(8), lflag: word(12), line: b[16], cc }
    }

    /// c_cc의 특수 글자가 c인가요? 0(_POSIX_VDISABLE)은 "꺼짐"이에요.
    fn is(&self, which: usize, c: u8) -> bool {
        self.cc[which] != 0 && self.cc[which] == c
    }
}

struct Tty {
    termios: Termios,
    /// 지금 편집 중인 줄(ICANON). Enter를 치면 ready로 옮겨요.
    edit: Vec<u8>,
    /// 읽힐 차례를 기다리는 바이트들. MARK는 "여기서 끊어요".
    ready: VecDeque<u16>,
    /// Ctrl+V 다음 글자는 특수 글자로 보지 않아요.
    lnext: bool,
    /// TIOCSWINSZ로 정한 크기(0이면 화면 크기)
    winsize: (u16, u16),
}

/// (20단계) 콘솔이 아니라는 뜻의 번호
pub const CONSOLE_INDEX: u32 = u32::MAX;
/// (20단계) pty에서 프로그램이 쓴 글자가 주인(master) 쪽에 이만큼까지 쌓여요.
const PTY_BUF: usize = 65536;

/// (20단계) 터미널 하나. 19단계까지는 화면+키보드 콘솔 하나뿐이라 전역 변수였어요.
/// 이제 가상 터미널(pty)마다 하나씩 있어요. 줄 규칙(termios, 한 줄 편집, 메아리)은 모두 같고,
/// 다른 것은 두 가지예요.
///   - 글자가 어디서 오나요: 콘솔은 키보드, pty는 주인 쪽(/dev/ptmx)이 write한 바이트
///   - 글자가 어디로 가나요: 콘솔은 화면, pty는 주인 쪽이 read할 버퍼(out)
pub struct Terminal {
    /// pty 번호(/dev/pts/N). 콘솔은 CONSOLE_INDEX.
    pub index: u32,
    inner: IrqLock<Tty>,
    /// 출력 처리 플래그(OPOST, ONLCR ...)는 쓰기마다 보니까, 락 없이 읽게 따로 둬요.
    oflag: AtomicU32,
    lflag: AtomicU32,
    /// 기다리기/깨우기 번호(파이프와 같은 방식, pty만)
    pub id: u64,
    /// 앞쪽 프로세스 그룹과 이 터미널을 제어 터미널로 가진 세션(pty만. 콘솔은 scheduler::foreground)
    fg: AtomicU64,
    pub sid: AtomicU64,
    /// pty: 프로그램이 쓴(OPOST를 거친) 바이트. 주인 쪽이 read로 가져가요.
    out: IrqLock<VecDeque<u8>>,
    pub master_open: AtomicBool,
    /// pty: 하인(slave, /dev/pts/N) 쪽을 연 수와, 한 번이라도 열렸는지
    pub slaves: AtomicU32,
    pub slave_seen: AtomicBool,
    /// unlockpt 전에는 하인 쪽을 열 수 없어요(TIOCSPTLCK).
    pub locked: AtomicBool,
    /// /dev/pts/N의 주인과 권한(grantpt, login의 fchown)
    pub owner: AtomicU32,
    pub group: AtomicU32,
    pub mode: AtomicU32,
}

const DEFAULT_LFLAG: u32 = ISIG | ICANON | ECHO | ECHOE | ECHOK | ECHOCTL | ECHOKE | IEXTEN;

impl Terminal {
    pub const fn new(index: u32, id: u64) -> Terminal {
        Terminal {
            index,
            inner: IrqLock::new(Tty { termios: Termios::default(), edit: Vec::new(), ready: VecDeque::new(), lnext: false, winsize: (0, 0) }),
            oflag: AtomicU32::new(OPOST | ONLCR),
            lflag: AtomicU32::new(DEFAULT_LFLAG),
            id,
            fg: AtomicU64::new(0),
            sid: AtomicU64::new(0),
            out: IrqLock::new(VecDeque::new()),
            master_open: AtomicBool::new(true),
            slaves: AtomicU32::new(0),
            slave_seen: AtomicBool::new(false),
            locked: AtomicBool::new(true),
            owner: AtomicU32::new(0),
            group: AtomicU32::new(5),
            mode: AtomicU32::new(0o620),
        }
    }

    pub fn is_console(&self) -> bool {
        self.index == CONSOLE_INDEX
    }

    /// 주인 쪽이 닫혔나요?(행업) 그러면 하인 쪽 읽기는 파일 끝, 쓰기는 EIO예요.
    pub fn hung_up(&self) -> bool {
        !self.is_console() && !self.master_open.load(Ordering::SeqCst)
    }

    pub fn foreground(&self) -> u64 {
        if self.is_console() { scheduler::foreground() } else { self.fg.load(Ordering::SeqCst) }
    }

    pub fn set_foreground(&self, pgid: u64) {
        if self.is_console() {
            scheduler::set_foreground(pgid);
        } else {
            self.fg.store(pgid, Ordering::SeqCst);
        }
    }

    /// 읽을 것이 생겼어요: 기다리던 쪽을 깨워요.
    pub fn wake(&self) {
        if self.is_console() {
            scheduler::wake_key_waiters();
        } else {
            scheduler::wake_pipe_waiters(self.id);
        }
    }

    /// 바이트들이 들어왔어요(키보드, pty 주인 쪽의 write, TIOCSTI, 화면의 위치 보고).
    /// 메아리는 락을 놓은 뒤에 찍어요.
    pub fn receive(&self, bytes: &[u8]) -> Outcome {
        let mut out = Outcome::default();
        let mut echo: Vec<u8> = Vec::new();
        {
            let mut tty = self.inner.lock();
            for &b in bytes {
                input_byte(&mut tty, b, &mut echo, &mut out);
            }
        }
        if !echo.is_empty() {
            self.write(&echo);
        }
        out
    }

    /// 지금 읽을 것이 있나요? (poll, select, 잠들기 전 확인)
    pub fn readable(&self) -> bool {
        !self.inner.lock().ready.is_empty()
    }

    /// 읽을 수 있는 바이트 수(FIONREAD)
    pub fn pending(&self) -> usize {
        self.inner.lock().ready.iter().filter(|&&v| v != MARK).count()
    }

    /// ready에서 buf만큼 꺼내요. canonical이면 한 줄(또는 MARK)까지만.
    fn take(&self, buf: &mut [u8]) -> Option<usize> {
        let mut tty = self.inner.lock();
        if tty.ready.is_empty() {
            return None;
        }
        let canon = tty.termios.lflag & ICANON != 0;
        let mut n = 0;
        while n < buf.len() {
            let Some(&v) = tty.ready.front() else { break };
            if v == MARK {
                if n == 0 || canon {
                    tty.ready.pop_front();
                }
                break;
            }
            tty.ready.pop_front();
            buf[n] = v as u8;
            n += 1;
            if canon && v == b'\n' as u16 {
                break;
            }
        }
        Some(n)
    }

    /// 이 터미널이 지금 프로세스의 제어 터미널인가요? (콘솔은 제어 터미널이 따로 없는 프로세스 모두의 것)
    fn is_my_ctty(&self) -> bool {
        scheduler::with_current(|t| match &t.ctty {
            Some(c) => core::ptr::eq(&**c, self),
            // (53단계) 호스트가 시킨 명령에는 제어 터미널이 없어요.
            None => self.is_console() && t.cred.job == 0,
        })
    }

    /// 뒤쪽 작업이 터미널을 쓰면 안 될 때: 그 그룹에 시그널을 보내고 EINTR(멈췄다가 다시 움직이면 시스템 호출을
    /// 다시 해요). 그 시그널을 무시하거나 막아 두었으면 EIO. 앞쪽이면 Ok.
    /// (20단계) 제어 터미널이 아닌 터미널에는 작업 제어를 하지 않아요(리눅스와 같아요).
    fn job_check(&self, sig: u64) -> Result<(), SysError> {
        let fg = self.foreground();
        let me = scheduler::with_current(|t| t.pgid);
        if fg == 0 || me == fg || !self.is_my_ctty() {
            return Ok(());
        }
        let ignored = scheduler::with_current(|t| {
            scheduler::disposition(t, sig) == scheduler::Disposition::Ignore || t.sigmask & scheduler::sig_bit(sig) != 0
        });
        if ignored {
            return Err(SysError::Io);
        }
        // (46단계) 고아 그룹은 멈춰도 다시 움직여 줄 셸이 없어요. 멈추지 않고 바로 거절해요(리눅스의 EIO).
        if scheduler::my_group_orphaned() {
            return Err(if sig == scheduler::SIGTTOU { SysError::NotTty } else { SysError::Io });
        }
        let _ = scheduler::signal(-(me as i64), sig);
        Err(SysError::Interrupted)
    }

    /// read(터미널): 앞쪽 그룹만. ICANON이면 한 줄이 완성될 때까지, 아니면 VMIN/VTIME대로 기다려요.
    pub fn read(&self, buf: &mut [u8], nonblock: bool) -> SysResult {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.is_console() && host_job() {
            return Err(SysError::Io);
        }
        self.job_check(scheduler::SIGTTIN)?;
        let (canon, vmin, vtime) = {
            let t = self.inner.lock().termios;
            (t.lflag & ICANON != 0, t.cc[VMIN], t.cc[VTIME])
        };
        // VMIN = 0, VTIME > 0: VTIME x 0.1초까지 한 글자를 기다려요. VMIN = VTIME = 0: 기다리지 않아요.
        let deadline = if !canon && vmin == 0 {
            Some(crate::clock::uptime_ns() + vtime as u64 * 100_000_000)
        } else {
            None
        };
        loop {
            let seq = scheduler::poll_seq();
            if let Some(n) = self.take(buf) {
                if !self.is_console() {
                    // 입력 자리가 생겼어요(주인 쪽이 기다릴 수도 있어요).
                    scheduler::wake_pipe_waiters(self.id);
                }
                return Ok(n as u64);
            }
            if self.hung_up() {
                return Ok(0);
            }
            if nonblock {
                return Err(SysError::Again);
            }
            if let Some(d) = deadline {
                if crate::clock::uptime_ns() >= d {
                    return Ok(0);
                }
                if scheduler::signal_pending() {
                    return Err(SysError::Interrupted);
                }
                scheduler::sleep(1);
                crate::syscall::still_user(buf, true)?;
                continue;
            }
            if scheduler::signal_pending() {
                return Err(SysError::Interrupted);
            }
            if self.is_console() {
                scheduler::wait_for_key(console_readable);
            } else {
                scheduler::wait_for_pipe(self.id, seq);
            }
            // 자는 사이에 뒤쪽으로 밀려났을 수도 있어요.
            self.job_check(scheduler::SIGTTIN)?;
            crate::syscall::still_user(buf, true)?;
        }
    }

    /// OPOST|ONLCR이면 \n을 \r\n으로 바꿔요.
    fn post(&self, bytes: &[u8]) -> Option<Vec<u8>> {
        let oflag = self.oflag.load(Ordering::Relaxed);
        if oflag & OPOST != 0 && oflag & (ONLCR | OCRNL) != 0 && bytes.iter().any(|&b| b == b'\n' || b == b'\r') {
            let mut v = Vec::with_capacity(bytes.len() + 16);
            for &b in bytes {
                match b {
                    b'\n' if oflag & ONLCR != 0 => v.extend_from_slice(b"\r\n"),
                    b'\r' if oflag & OCRNL != 0 => v.push(b'\n'),
                    _ => v.push(b),
                }
            }
            Some(v)
        } else {
            None
        }
    }

    /// 터미널에 찍어요(메아리, 커널). pty는 자리가 없으면 버려요(기다리지 않아요).
    pub fn write(&self, bytes: &[u8]) {
        let converted = self.post(bytes);
        let bytes = converted.as_deref().unwrap_or(bytes);
        if self.is_console() {
            let reply = crate::console::console_write(bytes);
            // 화면이 "커서 위치를 알려 줘"(ESC [ 6 n)에 답한 것은 입력으로 들어가요.
            if !reply.is_empty() {
                let o = self.receive(&reply);
                if o.wake {
                    scheduler::wake_key_waiters();
                }
            }
        } else {
            {
                let mut out = self.out.lock();
                let room = PTY_BUF.saturating_sub(out.len());
                out.extend(&bytes[..bytes.len().min(room)]);
            }
            scheduler::wake_pipe_waiters(self.id);
        }
    }

    /// write 시스템 호출: TOSTOP이 켜져 있으면 뒤쪽 작업의 쓰기는 SIGTTOU로 멈춰요.
    /// (20단계) pty는 주인 쪽 버퍼에 자리가 날 때까지 기다리며 다 넣어요. 주인 쪽이 닫혔으면 EIO.
    pub fn user_write(&self, bytes: &[u8], nonblock: bool) -> SysResult {
        if self.lflag.load(Ordering::Relaxed) & TOSTOP != 0 {
            match self.job_check(scheduler::SIGTTOU) {
                Ok(()) | Err(SysError::Io) => {} // 무시하면 그냥 써요.
                Err(SysError::NotTty) => return Err(SysError::Io),
                Err(e) => return Err(e),
            }
        }
        if self.is_console() {
            self.write(bytes);
            return Ok(bytes.len() as u64);
        }
        if self.hung_up() {
            return Err(SysError::Io);
        }
        let converted = self.post(bytes);
        let data = converted.as_deref().unwrap_or(bytes);
        let mut done = 0;
        while done < data.len() {
            let seq = scheduler::poll_seq();
            let n = {
                let mut out = self.out.lock();
                let room = PTY_BUF.saturating_sub(out.len());
                let n = room.min(data.len() - done);
                out.extend(&data[done..done + n]);
                n
            };
            if n > 0 {
                done += n;
                scheduler::wake_pipe_waiters(self.id);
                continue;
            }
            if self.hung_up() {
                return Err(SysError::Io);
            }
            if nonblock || scheduler::signal_pending() {
                if done > 0 {
                    break;
                }
                return Err(if nonblock { SysError::Again } else { SysError::Interrupted });
            }
            scheduler::wait_for_pipe(self.id, seq);
            crate::syscall::still_user(data, false)?;
        }
        Ok(bytes.len() as u64)
    }

    // ---- pty 주인 쪽 ----

    /// 주인 쪽 read: 프로그램이 쓴 글자. 하인 쪽이 모두 닫혔으면 EIO(script, sudo가 이걸로 끝을 알아요).
    pub fn master_read(&self, buf: &mut [u8], nonblock: bool) -> SysResult {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let seq = scheduler::poll_seq();
            let n = {
                let mut out = self.out.lock();
                let n = buf.len().min(out.len());
                for (dst, src) in buf.iter_mut().zip(out.drain(..n)) {
                    *dst = src;
                }
                n
            };
            if n > 0 {
                scheduler::wake_pipe_waiters(self.id);
                return Ok(n as u64);
            }
            if self.slave_seen.load(Ordering::SeqCst) && self.slaves.load(Ordering::SeqCst) == 0 {
                return Err(SysError::Io);
            }
            if nonblock {
                return Err(SysError::Again);
            }
            if scheduler::signal_pending() {
                return Err(SysError::Interrupted);
            }
            scheduler::wait_for_pipe(self.id, seq);
            crate::syscall::still_user(buf, true)?;
        }
    }

    /// 주인 쪽 write: 키보드에서 친 것처럼 줄 규칙에 넣어요. Ctrl+C는 이 터미널의 앞쪽 그룹에 시그널.
    pub fn master_write(&self, bytes: &[u8]) -> SysResult {
        let o = self.receive(bytes);
        if o.wake {
            self.wake();
        }
        if let Some(sig) = o.signal {
            self.wake();
            let fg = self.foreground();
            if fg != 0 {
                let _ = scheduler::signal(-(fg as i64), sig);
            }
        }
        Ok(bytes.len() as u64)
    }

    /// 주인 쪽이 읽을 바이트 수(FIONREAD)
    pub fn master_pending(&self) -> usize {
        self.out.lock().len()
    }

    /// (poll) 주인 쪽: (읽을 것이 있나, 하인 쪽이 모두 닫혔나)
    pub fn master_poll(&self) -> (bool, bool) {
        let data = !self.out.lock().is_empty();
        (data, self.slave_seen.load(Ordering::SeqCst) && self.slaves.load(Ordering::SeqCst) == 0)
    }

    // ---- ioctl ----

    pub fn termios(&self) -> Termios {
        self.inner.lock().termios
    }

    /// tcsetattr. flush면 아직 안 읽은 입력을 버려요(TCSETSF).
    /// ICANON을 끄면 편집 중이던 줄은 바로 읽을 수 있게 넘겨요(리눅스와 같아요).
    pub fn set_termios(&self, t: Termios, flush: bool) -> Result<(), SysError> {
        // 뒤쪽 작업이 터미널 설정을 바꾸려 하면 SIGTTOU(무시하면 그냥 바꿔요).
        match self.job_check(scheduler::SIGTTOU) {
            Ok(()) | Err(SysError::Io) => {}
            Err(SysError::NotTty) => return Err(SysError::Io), // (46단계) 고아 그룹
            Err(e) => return Err(e),
        }
        self.set_termios_raw(t, flush);
        Ok(())
    }

    /// 작업 제어 확인 없이(pty 주인 쪽이 바꿀 때)
    pub fn set_termios_raw(&self, t: Termios, flush: bool) {
        let wake = {
            let mut tty = self.inner.lock();
            if flush {
                tty.ready.clear();
                tty.edit.clear();
            }
            let was_canon = tty.termios.lflag & ICANON != 0;
            tty.termios = t;
            self.oflag.store(t.oflag, Ordering::Relaxed);
            self.lflag.store(t.lflag, Ordering::Relaxed);
            if was_canon && t.lflag & ICANON == 0 && !tty.edit.is_empty() {
                let line = core::mem::take(&mut tty.edit);
                for b in line {
                    push_ready(&mut tty, b as u16);
                }
                true
            } else {
                false
            }
        };
        if wake {
            self.wake();
        }
    }

    /// TCFLSH: 0 = 입력 버리기, 1 = 출력 버리기, 2 = 둘 다
    pub fn flush(&self, which: u64) -> Result<(), SysError> {
        if which > 2 {
            return Err(SysError::Invalid);
        }
        if which != 1 {
            let mut tty = self.inner.lock();
            tty.ready.clear();
            tty.edit.clear();
        }
        if which != 0 && !self.is_console() {
            self.out.lock().clear();
            scheduler::wake_pipe_waiters(self.id);
        }
        Ok(())
    }

    /// 창 크기(줄, 칸). 콘솔은 화면에서 상태 표시줄과 태스크 칸을 뺀 글 영역이에요. pty는 정해 준 값(처음엔 24x80).
    pub fn winsize(&self) -> (u16, u16) {
        let set = self.inner.lock().winsize;
        if set.0 != 0 && set.1 != 0 {
            return set;
        }
        if !self.is_console() {
            return (24, 80);
        }
        let (cols, rows) = crate::console::term_size();
        (rows as u16, cols as u16)
    }

    pub fn set_winsize(&self, rows: u16, cols: u16) {
        let changed = {
            let mut tty = self.inner.lock();
            let changed = tty.winsize != (rows, cols);
            tty.winsize = (rows, cols);
            changed
        };
        // 앞쪽 그룹에 창 크기가 바뀌었다고 알려요(SIGWINCH).
        let fg = self.foreground();
        if fg != 0 && (changed || self.is_console()) {
            let _ = scheduler::signal(-(fg as i64), 28);
        }
    }

    /// (20단계) 주인 쪽이 닫혔어요(행업): 이 터미널을 쓰던 세션에 SIGHUP과 SIGCONT를 보내요.
    pub fn hangup(&self) {
        self.master_open.store(false, Ordering::SeqCst);
        let fg = self.fg.load(Ordering::SeqCst);
        let sid = self.sid.load(Ordering::SeqCst);
        if fg != 0 {
            let _ = scheduler::signal(-(fg as i64), 1);
            let _ = scheduler::signal(-(fg as i64), 18);
        }
        if sid != 0 && sid != fg {
            let _ = scheduler::signal(sid as i64, 1);
            let _ = scheduler::signal(sid as i64, 18);
        }
        self.wake();
        scheduler::wake_pipe_waiters(self.id);
    }
}

/// (53단계) 지금 프로세스가 호스트가 vsock으로 시킨 명령(과 그 자손)인가요?
/// 그런 명령은 로그인 콘솔을 가로챌 수 없어요: 키보드를 읽지 못하고(EIO), 앞쪽 그룹·글자 넣기 같은 터미널 설정도
/// 못 해요(ENOTTY). /dev/console을 직접 열든, 로그인 셸의 열린 파일을 건네받든 같아요. 화면에 쓰는 것은 돼요.
/// 가상 터미널(pty)을 새로 여는 프로그램(script, tmux)은 예전 그대로예요.
pub fn host_job() -> bool {
    scheduler::current_job() != 0
}

/// 화면과 키보드 콘솔(/dev/tty1, /dev/console)
pub static CONSOLE: Terminal = Terminal::new(CONSOLE_INDEX, 0);

fn console_readable() -> bool {
    CONSOLE.readable()
}

/// 키보드 입력 하나를 처리한 결과: 깨울 일이 있나요, 보낼 시그널이 있나요?
#[derive(Default)]
pub struct Outcome {
    pub wake: bool,
    pub signal: Option<u64>,
}

/// 키보드(또는 TIOCSTI, 화면의 위치 보고)가 바이트들을 넣어요.
pub fn receive(bytes: &[u8]) -> Outcome {
    CONSOLE.receive(bytes)
}

fn echo_char(t: &Termios, c: u8, echo: &mut Vec<u8>) {
    if t.lflag & ECHO == 0 {
        return;
    }
    if t.lflag & ECHOCTL != 0 && (c < 0x20 && c != b'\t' && c != b'\n' || c == 0x7f) {
        echo.push(b'^');
        echo.push(if c == 0x7f { b'?' } else { c + 0x40 });
    } else {
        echo.push(c);
    }
}

/// 한 줄에서 글자 하나를 지우는 메아리(ECHOE면 "\b \b"). ^X로 찍힌 제어 문자는 두 칸이에요.
fn erase_echo(t: &Termios, c: u8, echo: &mut Vec<u8>) {
    if t.lflag & ECHO == 0 {
        return;
    }
    let width = if t.lflag & ECHOCTL != 0 && (c < 0x20 && c != b'\t' || c == 0x7f) {
        2
    } else if c & 0xc0 == 0x80 {
        0 // UTF-8 이어지는 바이트는 칸을 차지하지 않아요.
    } else {
        1
    };
    for _ in 0..width {
        if t.lflag & ECHOE != 0 {
            echo.extend_from_slice(b"\x08 \x08");
        } else {
            echo.push(0x08);
        }
    }
}

/// (37단계) 한 줄 편집 중인 글에서 마지막 글자 하나를 지우고 메아리를 보내요.
/// IUTF8이면 UTF-8 한 글자(여러 바이트)를 통째로 지우고, 한글처럼 넓은 글자는 두 칸을 지워요.
fn erase_last(t: &Termios, edit: &mut Vec<u8>, echo: &mut Vec<u8>) {
    let Some(last) = edit.pop() else { return };
    if t.iflag & IUTF8 == 0 || last & 0xc0 != 0x80 && last < 0xc0 {
        erase_echo(t, last, echo);
        return;
    }
    // 이어지는 바이트(10xxxxxx)를 거슬러 올라가 첫 바이트까지 모아요(최대 4바이트).
    let mut bytes = alloc::vec![last];
    while last & 0xc0 == 0x80 && bytes.len() < 4 {
        match edit.last() {
            Some(&b) if b & 0xc0 == 0x80 => {
                bytes.insert(0, edit.pop().unwrap());
            }
            Some(&b) if b >= 0xc0 => {
                bytes.insert(0, edit.pop().unwrap());
                break;
            }
            _ => break,
        }
    }
    let width = match core::str::from_utf8(&bytes).ok().and_then(|s| s.chars().next()) {
        Some(ch) => crate::wcwidth::wcwidth(ch as u32).max(0) as usize,
        None => 1, // 깨진 바이트: 화면에는 U+FFFD 한 칸으로 보였어요.
    };
    if t.lflag & ECHO == 0 {
        return;
    }
    for _ in 0..width {
        if t.lflag & ECHOE != 0 {
            echo.extend_from_slice(b"\x08 \x08");
        } else {
            echo.push(0x08);
        }
    }
}

fn push_ready(tty: &mut Tty, v: u16) {
    if tty.ready.len() < MAX_INPUT {
        tty.ready.push_back(v);
    }
}

fn input_byte(tty: &mut Tty, mut c: u8, echo: &mut Vec<u8>, out: &mut Outcome) {
    let t = tty.termios;
    if t.iflag & ISTRIP != 0 {
        c &= 0x7f;
    }
    let literal = core::mem::take(&mut tty.lnext);
    if !literal {
        if c == b'\r' {
            if t.iflag & IGNCR != 0 {
                return;
            }
            if t.iflag & ICRNL != 0 {
                c = b'\n';
            }
        } else if c == b'\n' && t.iflag & INLCR != 0 {
            c = b'\r';
        }
        if t.lflag & ISIG != 0 {
            let sig = if t.is(VINTR, c) {
                Some(scheduler::SIGINT)
            } else if t.is(VQUIT, c) {
                Some(3)
            } else if t.is(VSUSP, c) {
                Some(scheduler::SIGTSTP)
            } else {
                None
            };
            if let Some(sig) = sig {
                if t.lflag & NOFLSH == 0 {
                    tty.edit.clear();
                    tty.ready.clear();
                }
                echo_char(&t, c, echo);
                out.signal = Some(sig);
                return;
            }
        }
        // 흐름 제어(Ctrl+S, Ctrl+Q): 화면 멈추기는 하지 않지만, 켜져 있으면 프로그램에 넘기지 않아요.
        if t.iflag & IXON != 0 && (t.is(VSTOP, c) || t.is(VSTART, c)) {
            return;
        }
    }
    if t.lflag & ICANON == 0 {
        push_ready(tty, c as u16);
        echo_char(&t, c, echo);
        out.wake = true;
        return;
    }
    // ---- 한 줄 편집(ICANON) ----
    if !literal {
        if t.is(VERASE, c) || c == 0x08 {
            erase_last(&t, &mut tty.edit, echo);
            return;
        }
        if t.is(VKILL, c) {
            while let Some(last) = tty.edit.pop() {
                if t.lflag & ECHOKE != 0 || t.lflag & ECHOE != 0 {
                    erase_echo(&t, last, echo);
                }
            }
            if t.lflag & ECHOKE == 0 && t.lflag & ECHOK != 0 && t.lflag & ECHO != 0 {
                echo.push(b'\n');
            }
            return;
        }
        if t.lflag & IEXTEN != 0 && t.is(VWERASE, c) {
            while tty.edit.last().is_some_and(|b| *b == b' ' || *b == b'\t') {
                erase_last(&t, &mut tty.edit, echo);
            }
            while tty.edit.last().is_some_and(|b| *b != b' ' && *b != b'\t') {
                erase_last(&t, &mut tty.edit, echo);
            }
            return;
        }
        if t.lflag & IEXTEN != 0 && t.is(VLNEXT, c) {
            tty.lnext = true;
            if t.lflag & ECHO != 0 {
                echo.extend_from_slice(b"^\x08");
            }
            return;
        }
        if t.lflag & IEXTEN != 0 && t.is(VREPRINT, c) {
            if t.lflag & ECHO != 0 {
                echo_char(&t, c, echo);
                echo.push(b'\n');
                echo.extend_from_slice(&tty.edit);
            }
            return;
        }
        if t.is(VEOF, c) {
            // 줄의 내용(없으면 빈 것)을 넘기고 거기서 끊어요. 빈 줄이면 읽는 쪽이 0 = 파일 끝을 받아요.
            let line = core::mem::take(&mut tty.edit);
            for b in line {
                push_ready(tty, b as u16);
            }
            push_ready(tty, MARK);
            out.wake = true;
            return;
        }
        if c == b'\n' || t.is(VEOL, c) || t.is(VEOL2, c) {
            let line = core::mem::take(&mut tty.edit);
            for b in line {
                push_ready(tty, b as u16);
            }
            push_ready(tty, c as u16);
            if t.lflag & ECHO != 0 || (c == b'\n' && t.lflag & ECHONL != 0) {
                echo.push(c);
            }
            out.wake = true;
            return;
        }
    }
    if tty.edit.len() < MAX_CANON {
        tty.edit.push(c);
        echo_char(&t, c, echo);
    }
}

// ---------------------------------------------------------------------------
// 콘솔용 (19단계 함수 이름 그대로)
// ---------------------------------------------------------------------------

pub fn readable() -> bool {
    CONSOLE.readable()
}

pub fn pending() -> usize {
    CONSOLE.pending()
}

pub fn read(buf: &mut [u8], nonblock: bool) -> SysResult {
    CONSOLE.read(buf, nonblock)
}

pub fn write(bytes: &[u8]) {
    CONSOLE.write(bytes)
}

pub fn user_write(bytes: &[u8]) -> SysResult {
    CONSOLE.user_write(bytes, false)
}

/// Ctrl+C 같은 시그널을 앞쪽 그룹에 보내요(키보드 인터럽트가 불러요).
/// 돌려주는 값: 지금 돌던 태스크가 그 때문에 끝났나요?
pub fn signal_foreground(sig: u64) -> bool {
    let fg = scheduler::foreground();
    if fg == 0 {
        return false;
    }
    match scheduler::signal_ex(-(fg as i64), sig, 0x80) {
        Ok(r) => r.current_terminated,
        Err(_) => false,
    }
}

// ---------------------------------------------------------------------------
// (20단계) 제어 터미널
// ---------------------------------------------------------------------------

/// (46단계) 콘솔을 제어 터미널로 가진 세션(콘솔의 로그인 셸). 0이면 아직 없어요.
pub static CONSOLE_SID: AtomicU64 = AtomicU64::new(0);

/// (46단계) 지금 프로세스가 콘솔 세션의 것인가요? root는 어느 세션에서든 콘솔을 다룰 수 있어요.
pub fn owns_console() -> bool {
    let sid = CONSOLE_SID.load(Ordering::SeqCst);
    scheduler::with_current(|t| t.cred.euid == 0 || (sid != 0 && t.sid == sid))
}

/// (46단계) 이 그룹을 터미널의 앞쪽에 세워도 되나요? 있는 그룹이고(ESRCH), 내 세션의 것이어야 해요(EPERM).
pub fn may_front(pgid: u64) -> Result<(), SysError> {
    match scheduler::group_session(pgid) {
        None => Err(SysError::NoProcess),
        Some(sid) if sid == scheduler::with_current(|t| t.sid) => Ok(()),
        Some(_) => Err(SysError::Perm),
    }
}

/// 콘솔에 TIOCSCTTY: root인 세션 대장이 부르면(getty, cttyhack) 콘솔이 그 세션의 것이 돼요.
pub fn console_sctty() -> Result<(), SysError> {
    if !owns_console() {
        return Err(SysError::Perm);
    }
    let me = scheduler::current_tgid();
    if scheduler::with_current(|t| t.sid) == me {
        CONSOLE_SID.store(me, Ordering::SeqCst);
    }
    scheduler::with_group(|x| x.ctty = None);
    Ok(())
}

/// 이 터미널을 지금 프로세스(세션 대장)의 제어 터미널로 삼아요. 앞쪽 그룹은 대장의 그룹이 돼요.
pub fn set_ctty(t: &alloc::sync::Arc<Terminal>) {
    let (sid, pgid) = scheduler::with_current(|x| (x.sid, x.pgid));
    t.sid.store(sid, Ordering::SeqCst);
    t.fg.store(pgid, Ordering::SeqCst);
    let t = t.clone();
    scheduler::with_group(move |x| x.ctty = Some(t.clone()));
}

/// O_NOCTTY 없이 하인 쪽을 열었어요: 제어 터미널이 없는 세션 대장이고, 다른 세션이 쓰지 않는 pty면 잡아요.
pub fn maybe_acquire(t: &alloc::sync::Arc<Terminal>) {
    let me = scheduler::current_tgid();
    let leader = scheduler::with_current(|x| x.sid == me && x.ctty.is_none());
    if leader && t.sid.load(Ordering::SeqCst) == 0 {
        set_ctty(t);
    }
}

/// TIOCSCTTY: 세션 대장만. 다른 세션이 쓰고 있으면 root가 force(arg 1)로만 빼앗을 수 있어요.
pub fn ioctl_sctty(t: &alloc::sync::Arc<Terminal>, force: bool) -> Result<(), SysError> {
    let me = scheduler::current_tgid();
    let (sid, has) = scheduler::with_current(|x| (x.sid, x.ctty.as_ref().map(|c| alloc::sync::Arc::ptr_eq(c, t))));
    if has == Some(true) {
        return Ok(());
    }
    if sid != me || has.is_some() {
        return Err(SysError::Perm);
    }
    let other = t.sid.load(Ordering::SeqCst);
    if other != 0 && other != me && !(force && crate::vfs::cred().euid == 0) {
        return Err(SysError::Perm);
    }
    set_ctty(t);
    Ok(())
}

/// TIOCNOTTY: 제어 터미널을 놓아요. 세션 대장이 놓으면 그 터미널은 세션이 없어져요.
pub fn ioctl_notty() {
    let me = scheduler::current_tgid();
    let (sid, ctty) = scheduler::with_current(|x| (x.sid, x.ctty.clone()));
    if let Some(t) = ctty {
        if sid == me {
            t.sid.store(0, Ordering::SeqCst);
            t.fg.store(0, Ordering::SeqCst);
        }
    }
    scheduler::with_group(|x| x.ctty = None);
}
