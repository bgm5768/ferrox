//! 시스템 호출: 사용자 프로그램이 커널에게 일을 부탁하는 유일한 통로.
//!
//! 링 3의 프로그램은 화면에 직접 쓸 수도, 키보드 포트를 읽을 수도, 다른 프로세스의
//! 메모리를 볼 수도 없어요. 대신 `int 0x80` 명령으로 커널을 불러요.
//!
//! 왜 int 0x80인가요? x86_64에는 더 빠른 `syscall` 명령이 있어요. 하지만 syscall은
//! 스택을 바꿔 주지 않아서 커널이 첫 명령부터 직접 스택을 갈아타야 하고, 몇 가지 함정도 있어요.
//! int 0x80은 그냥 "소프트웨어 인터럽트"라서 지금까지 만든 인터럽트 장치를 그대로 써요.
//!   - CPU가 TSS의 rsp0(그 프로세스의 커널 스택)로 알아서 갈아타요.
//!   - 돌아갈 주소와 사용자 스택을 인터럽트와 똑같은 모양으로 쌓아 줘요.
//!   - 시스템 호출 안에서 잠들어도(키보드 기다리기 등) 그 스택에 그대로 남아 있다가 깨어나면 이어서 해요.
//! 대신 조금 느려요. README의 "다음에 할 수 있는 것"에 syscall로 바꾸는 이야기를 적어 뒀어요.
//!
//! 약속(호출 규약): rax = 시스템 호출 번호, rdi, rsi, rdx, r10, r8 = 인자 1~5(5번째는 6단계에서 추가),
//! 돌아올 때 rax = 결과. 0 이상이면 성공, 음수면 오류 번호(-SysError)예요.
//! 다른 레지스터는 모두 그대로 돌려놔요.
//!
//! 가장 중요한 규칙: 사용자가 넘긴 주소는 절대 믿지 않아요. 커널은 모든 메모리를 볼 수 있으니,
//! 확인 없이 "이 주소에 써 줘"를 들어주면 사용자가 커널에게 커널 메모리를 대신 망가뜨려 달라고
//! 부탁할 수 있어요. 그래서 모든 포인터가 사용자 공간 안이고 실제로 매핑돼 있는지 먼저 봐요.

use crate::{fs, vfs};
use crate::net::{self, tcp, udp, wire};
use crate::memory::{self, PAGE_SIZE, USER_END, USER_START};
use crate::task::{Handle, MAX_FILES};
use crate::{allocator, interrupts, keyboard, pic, port, process, scheduler, console};
use core::arch::global_asm;
use core::sync::atomic::Ordering;

/// 시스템 호출 번호 (user/src/lib.rs와 똑같아야 해요)
pub mod nr {
    pub const EXIT: u64 = 0;
    pub const WRITE: u64 = 1;
    pub const READ: u64 = 2;
    pub const OPEN: u64 = 3;
    pub const CLOSE: u64 = 4;
    pub const LIST: u64 = 5;
    pub const SPAWN: u64 = 6;
    pub const WAIT: u64 = 7;
    pub const GETPID: u64 = 8;
    pub const SLEEP: u64 = 9;
    pub const PS: u64 = 10;
    pub const KILL: u64 = 11;
    pub const MKDIR: u64 = 12;
    pub const REMOVE: u64 = 13;
    pub const CHDIR: u64 = 14;
    pub const GETCWD: u64 = 15;
    pub const PANEL: u64 = 16;
    pub const UPTIME: u64 = 17;
    pub const SYSINFO: u64 = 18;
    // 5단계에서 늘어난 것
    pub const SYNC: u64 = 19;
    pub const STATFS: u64 = 20;
    pub const FORMAT: u64 = 21;
    pub const SHUTDOWN: u64 = 22;
    // 6단계: 네트워크
    pub const NET_INFO: u64 = 23;
    pub const NET_CONFIG: u64 = 24;
    pub const ARP_LIST: u64 = 25;
    pub const PING: u64 = 26;
    pub const UDP_BIND: u64 = 27;
    pub const UDP_SEND: u64 = 28;
    pub const UDP_RECV: u64 = 29;
    pub const TCP_CONNECT: u64 = 30;
    pub const LSPCI: u64 = 31;
    pub const NETSTAT: u64 = 32;
}

/// open의 flags 비트
const O_WRITE: u64 = 1;
const O_CREATE: u64 = 2;
const O_TRUNCATE: u64 = 4;
const O_APPEND: u64 = 8;

/// 오류 번호. 숫자는 유닉스의 errno를 흉내 냈어요.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SysError {
    NotFound = 2,
    NoProcess = 3,
    Io = 5,
    BadExec = 8,
    BadFd = 9,
    NoMemory = 12,
    Fault = 14,
    Busy = 16,
    Exists = 17,
    NotDir = 20,
    IsDir = 21,
    Invalid = 22,
    TooManyFiles = 24,
    NoSpace = 28,
    NoSys = 38,
    NotEmpty = 39,
    // 6단계: 네트워크
    NoDevice = 19,
    AddrInUse = 98,
    NetUnreachable = 101,
    ConnReset = 104,
    NotConnected = 107,
    TimedOut = 110,
    ConnRefused = 111,
    HostUnreachable = 113,
}

type SysResult = Result<u64, SysError>;

/// 시스템 호출 입구에서 스택에 쌓은 레지스터들. 아래(낮은 주소)부터 순서대로예요.
/// 끝의 다섯 칸은 CPU가 int 0x80 때 자동으로 쌓은 값이에요(InterruptStackFrame과 같아요).
#[repr(C)]
pub struct Registers {
    r15: u64, r14: u64, r13: u64, r12: u64, r11: u64, r10: u64, r9: u64, r8: u64,
    rbp: u64, rdi: u64, rsi: u64, rdx: u64, rcx: u64, rbx: u64, rax: u64,
    rip: u64, cs: u64, rflags: u64, rsp: u64, ss: u64,
}

// 입구 어셈블리: 레지스터를 모두 쌓고, 그 위치를 Rust 함수에 넘기고, 되돌려 놓고, iretq.
// 정렬 계산: CPU가 쌓은 5칸(40바이트) + 우리가 쌓는 15칸(120바이트) = 160바이트라서
// call 직전에 스택이 16바이트 경계에 맞아요(호출 규약이 요구해요).
global_asm!(
    ".global syscall_entry",
    "syscall_entry:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",           // 사용자가 방향 플래그를 켜 두었어도 Rust 코드는 꺼져 있다고 가정해요.
    "mov rdi, rsp",  // 첫 인자 = 쌓은 레지스터들의 주소
    "call {dispatch}",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    dispatch = sym dispatch,
);

unsafe extern "C" {
    pub fn syscall_entry();
}

/// 번호를 보고 알맞은 함수를 불러요. 결과는 rax에 넣어 돌려줘요.
/// 인터럽트 게이트로 들어와서 인터럽트는 꺼져 있어요. 그래서 시스템 호출 하나는 도중에
/// 다른 태스크에게 빼앗기지 않아요(스스로 잠드는 경우만 빼고요).
extern "C" fn dispatch(regs: &mut Registers) {
    let (a, b, c, d, e) = (regs.rdi, regs.rsi, regs.rdx, regs.r10, regs.r8);
    let result = match regs.rax {
        nr::EXIT => scheduler::exit_current(a as i64),
        nr::WRITE => sys_write(a, b, c),
        nr::READ => sys_read(a, b, c),
        nr::OPEN => sys_open(a, b, c),
        nr::CLOSE => sys_close(a),
        nr::LIST => sys_list(a, b, c, d),
        nr::SPAWN => sys_spawn(a, b, c, d),
        nr::WAIT => scheduler::wait(a).map(|code| code as u64).ok_or(SysError::NoProcess),
        nr::GETPID => Ok(scheduler::current_id()),
        nr::SLEEP => {
            // 밀리초 -> 타이머 틱(10 ms). 0이 되지 않게 올림해요.
            let ms_per_tick = 1000 / pic::TIMER_HZ as u64;
            scheduler::sleep(a.div_ceil(ms_per_tick));
            Ok(0)
        }
        nr::PS => sys_ps(a, b),
        nr::KILL => sys_kill(a),
        nr::MKDIR => user_path(a, b).and_then(|path| vfs::mkdir(&path)).map(|_| 0),
        nr::REMOVE => user_path(a, b).and_then(|path| vfs::remove(&path)).map(|_| 0),
        nr::CHDIR => sys_chdir(a, b),
        nr::GETCWD => sys_getcwd(a, b),
        nr::PANEL => sys_panel(a, b),
        nr::UPTIME => Ok(interrupts::TICKS.load(Ordering::Relaxed) * 1000 / pic::TIMER_HZ as u64),
        nr::SYSINFO => sys_sysinfo(a),
        nr::SYNC => vfs::sync().map(|_| 0),
        nr::STATFS => sys_statfs(a, b, c),
        nr::FORMAT => vfs::format_disk().map(|_| 0),
        nr::SHUTDOWN => sys_shutdown(),
        nr::NET_INFO => sys_net_info(a),
        nr::NET_CONFIG => sys_net_config(a, b, c, d),
        nr::ARP_LIST => sys_arp_list(a, b),
        nr::PING => sys_ping(a, b, c, d),
        nr::UDP_BIND => sys_udp_bind(a),
        nr::UDP_SEND => sys_udp_send(a, b, c, d),
        nr::UDP_RECV => sys_udp_recv(a, b, c, d, e),
        nr::TCP_CONNECT => sys_tcp_connect(a, b, c),
        nr::LSPCI => sys_lspci(a, b),
        nr::NETSTAT => sys_netstat(a, b),
        _ => Err(SysError::NoSys),
    };
    regs.rax = match result {
        Ok(value) => value,
        Err(e) => (-(e as i64)) as u64,
    };
}

// ---------------------------------------------------------------------------
// 사용자 포인터 검사
// ---------------------------------------------------------------------------

/// 한 번에 주고받는 최대 바이트 수. 인터럽트를 끈 채로 너무 오래 복사하지 않게 해요.
const MAX_IO: u64 = 64 * 1024;

/// [ptr, ptr+len)이 전부 사용자 공간 안이고, 지금 주소 공간에 사용자 권한으로 매핑돼 있는지 봐요.
/// write면 쓰기 권한도 봐요. 하나라도 어긋나면 Fault.
fn check_user(ptr: u64, len: u64, write: bool) -> Result<(), SysError> {
    if len == 0 {
        return Ok(());
    }
    let end = ptr.checked_add(len).ok_or(SysError::Fault)?;
    if ptr < USER_START || end > USER_END || len > MAX_IO {
        return Err(SysError::Fault);
    }
    let l4 = memory::current_l4();
    let mut page = ptr & !(PAGE_SIZE - 1);
    while page < end {
        match memory::translate(l4, page) {
            Some(t) if t.user && (t.writable || !write) => {}
            _ => return Err(SysError::Fault),
        }
        page += PAGE_SIZE;
    }
    Ok(())
}

/// 사용자 메모리를 읽기 전용 바이트 조각으로 빌려 와요(검사한 뒤에).
/// 지금 CR3가 그 프로세스의 주소 공간이라 사용자 주소를 그대로 읽을 수 있어요.
fn user_bytes<'a>(ptr: u64, len: u64) -> Result<&'a [u8], SysError> {
    check_user(ptr, len, false)?;
    if len == 0 {
        return Ok(&[]);
    }
    Ok(unsafe { core::slice::from_raw_parts(ptr as *const u8, len as usize) })
}

fn user_bytes_mut<'a>(ptr: u64, len: u64) -> Result<&'a mut [u8], SysError> {
    check_user(ptr, len, true)?;
    if len == 0 {
        return Ok(&mut []);
    }
    Ok(unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, len as usize) })
}

fn user_str<'a>(ptr: u64, len: u64) -> Result<&'a str, SysError> {
    if len > 256 {
        return Err(SysError::Invalid);
    }
    core::str::from_utf8(user_bytes(ptr, len)?).map_err(|_| SysError::Invalid)
}

/// 사용자가 준 경로를 지금 디렉터리 기준으로 풀어 절대 경로로 만들어요.
fn user_path(ptr: u64, len: u64) -> Result<alloc::string::String, SysError> {
    let path = user_str(ptr, len)?;
    if path.is_empty() {
        return Err(SysError::Invalid);
    }
    let cwd = scheduler::with_current(|t| t.cwd.clone());
    Ok(fs::resolve(&cwd, path))
}

// ---------------------------------------------------------------------------
// 파일과 입출력
// ---------------------------------------------------------------------------

fn handle(fd: u64) -> Result<Handle, SysError> {
    scheduler::with_current(|t| t.files.get(fd as usize).copied().flatten()).ok_or(SysError::BadFd)
}

fn set_offset(fd: u64, new_offset: usize) {
    scheduler::with_current(|t| {
        if let Some(Some(Handle::File { offset, .. })) = t.files.get_mut(fd as usize) {
            *offset = new_offset;
        }
    });
}

fn sys_write(fd: u64, ptr: u64, len: u64) -> SysResult {
    let bytes = user_bytes(ptr, len)?;
    match handle(fd)? {
        Handle::Console => {
            console::console_write(bytes);
            Ok(len)
        }
        Handle::File { file, offset, writable: true } => {
            let n = vfs::write(file, offset, bytes)?;
            set_offset(fd, offset + n);
            Ok(n as u64)
        }
        // (6단계) TCP: 보내기 버퍼에 다 넣을 때까지(필요하면 ACK를 기다리며) 이어서 넣어요.
        Handle::Tcp { id } => {
            let mut done = 0;
            while done < bytes.len() {
                done += net::wait_until(u64::MAX, |stack| tcp::send(stack, id, &bytes[done..]))?;
            }
            Ok(done as u64)
        }
        _ => Err(SysError::BadFd),
    }
}

fn sys_read(fd: u64, ptr: u64, len: u64) -> SysResult {
    let buf = user_bytes_mut(ptr, len)?;
    match handle(fd)? {
        Handle::Keyboard => loop {
            // 한 줄이 완성될 때까지 잠들어요. 그동안 다른 프로세스가 CPU를 써요.
            // 줄 편집(글자 찍기, 백스페이스)은 키보드 인터럽트가 커널 안에서 해 줘요.
            if let Some(line) = keyboard::take_line() {
                let text = line.as_str().as_bytes();
                let n = text.len().min(buf.len());
                buf[..n].copy_from_slice(&text[..n]);
                if n < buf.len() {
                    buf[n] = b'\n';
                    return Ok(n as u64 + 1);
                }
                return Ok(n as u64);
            }
            scheduler::wait_for_key(keyboard::has_line);
        },
        Handle::File { file, offset, .. } => {
            let n = vfs::read(file, offset, buf)?;
            set_offset(fd, offset + n);
            Ok(n as u64)
        }
        Handle::Console => Err(SysError::BadFd),
        // (6단계) TCP: 데이터가 올 때까지 기다려요. 상대가 끊으면 0(파일 끝처럼).
        Handle::Tcp { id } => net::wait_until(u64::MAX, |stack| tcp::recv(stack, id, buf)).map(|n| n as u64),
        // (6단계) UDP를 read로 읽으면 다음 데이터그램의 내용만 줘요(보낸 곳은 버려요).
        Handle::Udp { id } => net::wait_until(u64::MAX, |stack| udp::take(stack, id)).map(|d| {
            let n = d.data.len().min(buf.len());
            buf[..n].copy_from_slice(&d.data[..n]);
            n as u64
        }),
    }
}

fn sys_open(ptr: u64, len: u64, flags: u64) -> SysResult {
    let path = user_path(ptr, len)?;
    let writable = flags & O_WRITE != 0;
    // 경로가 /disk로 시작하면 디스크, 아니면 램디스크. 어느 쪽인지는 vfs가 정해요.
    let file = if flags & O_CREATE != 0 { vfs::create(&path)? } else { vfs::lookup(&path)? };
    if vfs::is_dir(file)? {
        return Err(SysError::IsDir);
    }
    if writable && flags & O_TRUNCATE != 0 {
        vfs::truncate(file)?;
    }
    let offset = if flags & O_APPEND != 0 { vfs::size(file)? } else { 0 };
    alloc_fd(Handle::File { file, offset, writable })
}

/// 비어 있는 가장 작은 파일 번호에 handle을 넣어요.
fn alloc_fd(handle: Handle) -> SysResult {
    scheduler::with_current(|t| {
        // 비어 있는 가장 작은 번호를 줘요.
        let fd = match t.files.iter().position(|f| f.is_none()) {
            Some(free) => free,
            None if t.files.len() < MAX_FILES => {
                t.files.push(None);
                t.files.len() - 1
            }
            None => return Err(SysError::TooManyFiles),
        };
        t.files[fd] = Some(handle);
        Ok(fd as u64)
    })
}

fn sys_close(fd: u64) -> SysResult {
    let closed = scheduler::with_current(|t| match t.files.get_mut(fd as usize) {
        Some(slot @ Some(_)) => Ok(slot.take().unwrap()),
        _ => Err(SysError::BadFd),
    })?;
    // (6단계) 소켓이면 네트워크 스택에도 알려요(UDP는 포트를 놓고, TCP는 FIN으로 끊어요).
    match closed {
        Handle::Udp { id } => {
            net::with_stack(|stack| udp::close(stack, id));
        }
        Handle::Tcp { id } => {
            net::with_stack(|stack| tcp::close(stack, id));
        }
        _ => {}
    }
    Ok(0)
}

/// 디렉터리 목록 한 칸(사용자 라이브러리의 DirEntry와 모양이 같아요). 40바이트.
#[repr(C)]
struct DirEntry {
    size: u64,
    is_dir: u8,
    name_len: u8,
    name: [u8; fs::MAX_NAME],
}

/// list(경로, 경로 길이, 결과 배열, 배열 칸 수): 항목을 배열에 채우고 전체 항목 수를 돌려줘요.
/// 배열이 모자라면 앞에서부터 들어가는 만큼만 채워요.
fn sys_list(ptr: u64, len: u64, out: u64, max: u64) -> SysResult {
    let path = user_path(ptr, len)?;
    let size = core::mem::size_of::<DirEntry>() as u64;
    let buf = user_bytes_mut(out, max.checked_mul(size).ok_or(SysError::Fault)?)?;
    let entries = vfs::list(&path)?;
    for (i, e) in entries.iter().take(max as usize).enumerate() {
        let mut name = [0u8; fs::MAX_NAME];
        name[..e.name.len()].copy_from_slice(e.name.as_bytes());
        let entry = DirEntry { size: e.size as u64, is_dir: e.is_dir as u8, name_len: e.name.len() as u8, name };
        let dst = buf[i * size as usize..].as_mut_ptr() as *mut DirEntry;
        unsafe { dst.write_unaligned(entry) };
    }
    Ok(entries.len() as u64)
}

fn sys_chdir(ptr: u64, len: u64) -> SysResult {
    let path = user_path(ptr, len)?;
    if !vfs::is_dir(vfs::lookup(&path)?)? {
        return Err(SysError::NotDir);
    }
    scheduler::with_current(|t| t.cwd = path);
    Ok(0)
}

fn sys_getcwd(ptr: u64, len: u64) -> SysResult {
    let buf = user_bytes_mut(ptr, len)?;
    let cwd = scheduler::with_current(|t| t.cwd.clone());
    if cwd.len() > buf.len() {
        return Err(SysError::Invalid);
    }
    buf[..cwd.len()].copy_from_slice(cwd.as_bytes());
    Ok(cwd.len() as u64)
}

// ---------------------------------------------------------------------------
// 프로세스
// ---------------------------------------------------------------------------

fn sys_spawn(path_ptr: u64, path_len: u64, args_ptr: u64, args_len: u64) -> SysResult {
    let path = user_str(path_ptr, path_len)?;
    let args = user_str(args_ptr, args_len)?;
    let cwd = scheduler::with_current(|t| t.cwd.clone());
    process::spawn(&cwd, path, args)
}

fn sys_kill(pid: u64) -> SysResult {
    match scheduler::kill(pid) {
        Ok(name) => {
            console::kernel_message(format_args!("process #{} {} was killed", pid, name));
            Ok(0)
        }
        Err("no such process") | Err("already finished") => Err(SysError::NoProcess),
        Err(_) => Err(SysError::Invalid),
    }
}

/// ps 한 칸(사용자 라이브러리의 ProcInfo와 모양이 같아요). 56바이트.
#[repr(C)]
struct ProcInfo {
    pid: u64,
    parent: u64,
    cpu_ms: u64,
    l4: u64,
    pages: u32,
    state: u8,
    is_user: u8,
    name_len: u8,
    _pad: u8,
    name: [u8; 16],
}

fn sys_ps(out: u64, max: u64) -> SysResult {
    let size = core::mem::size_of::<ProcInfo>() as u64;
    let buf = user_bytes_mut(out, max.checked_mul(size).ok_or(SysError::Fault)?)?;
    let tasks = scheduler::snapshot();
    for (i, t) in tasks.iter().take(max as usize).enumerate() {
        let mut name = [0u8; 16];
        let n = t.name.len().min(16);
        name[..n].copy_from_slice(&t.name.as_bytes()[..n]);
        // 상태 번호: 0 ready, 1 running, 2 sleeping, 3 wait-key, 4 wait-exit, 5 finished, 6 wait-nic, 7 wait-net
        let state = match t.state {
            crate::task::State::Ready => 0,
            crate::task::State::Running => 1,
            crate::task::State::Sleeping { .. } => 2,
            crate::task::State::WaitingForKey => 3,
            crate::task::State::WaitingForExit { .. } => 4,
            crate::task::State::Finished => 5,
            crate::task::State::WaitingForNic { .. } => 6,
            crate::task::State::WaitingForNet { .. } => 7,
        };
        let info = ProcInfo {
            pid: t.id,
            parent: t.parent,
            cpu_ms: t.cpu_ticks * 1000 / pic::TIMER_HZ as u64,
            l4: t.l4,
            pages: t.pages as u32,
            state,
            is_user: t.is_user as u8,
            name_len: n as u8,
            _pad: 0,
            name,
        };
        let dst = buf[i * size as usize..].as_mut_ptr() as *mut ProcInfo;
        unsafe { dst.write_unaligned(info) };
    }
    Ok(tasks.len() as u64)
}

/// panel(글자, 길이): 화면 위쪽 칸 하나를 이 프로세스에게 주고 거기에 글을 써요.
fn sys_panel(ptr: u64, len: u64) -> SysResult {
    let text = user_str(ptr, len.min(80))?;
    let panel = scheduler::current_panel().ok_or(SysError::NoSpace)?;
    console::draw_panel(panel, text, console::Color::LightCyan);
    Ok(0)
}

/// 시스템 정보(사용자 라이브러리의 SysInfo와 모양이 같아요)
#[repr(C)]
struct SysInfo {
    uptime_ms: u64,
    heap_used: u64,
    heap_size: u64,
    frames_used: u64,
    memory_bytes: u64,
    tasks: u64,
    switches: u64,
}

fn sys_sysinfo(out: u64) -> SysResult {
    let buf = user_bytes_mut(out, core::mem::size_of::<SysInfo>() as u64)?;
    let heap = allocator::stats();
    let (frames_used, memory_bytes) = memory::frame_stats();
    let info = SysInfo {
        uptime_ms: interrupts::TICKS.load(Ordering::Relaxed) * 1000 / pic::TIMER_HZ as u64,
        heap_used: heap.used,
        heap_size: heap.size,
        frames_used: frames_used as u64,
        memory_bytes,
        tasks: scheduler::TASK_COUNT.load(Ordering::Relaxed) as u64,
        switches: scheduler::SWITCHES.load(Ordering::Relaxed),
    };
    unsafe { (buf.as_mut_ptr() as *mut SysInfo).write_unaligned(info) };
    Ok(0)
}

// ---------------------------------------------------------------------------
// 5단계: 디스크
// ---------------------------------------------------------------------------

/// statfs(경로, 경로 길이, 결과): 그 경로가 속한 파일 시스템의 크기와 사용량(df 명령)
fn sys_statfs(ptr: u64, len: u64, out: u64) -> SysResult {
    let path = user_path(ptr, len)?;
    let buf = user_bytes_mut(out, core::mem::size_of::<vfs::FsStat>() as u64)?;
    let stat = vfs::stat(&path)?;
    unsafe { (buf.as_mut_ptr() as *mut vfs::FsStat).write_unaligned(stat) };
    Ok(0)
}

/// shutdown: 디스크를 깔끔하게 내리고 QEMU의 전원을 꺼요. 돌아오지 않아요(끄기에 실패하면 멈춰 있어요).
fn sys_shutdown() -> SysResult {
    let result = vfs::unmount_all();
    if result.is_ok() {
        console::kernel_message(format_args!("disk synced and marked clean. powering off..."));
    } else {
        console::kernel_message(format_args!("disk error while syncing! powering off anyway..."));
    }
    crate::serial_println!("[my_os] shutdown: unmount result {:?}", result);
    unsafe {
        // ACPI 전원 끄기. 원래는 ACPI 표를 읽어 포트와 값을 알아내야 하지만, QEMU의 PC는
        // 0x604 포트에 0x2000을 쓰면 꺼진다고 정해져 있어요. 0xB004는 옛날 QEMU와 Bochs용이에요.
        port::outw(0x604, 0x2000);
        port::outw(0xB004, 0x2000);
        core::arch::asm!("cli");
    }
    console::kernel_message(format_args!("power-off did not work. it is now safe to turn off the computer."));
    loop {
        unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
    }
}

// ---------------------------------------------------------------------------
// 6단계: 네트워크
// ---------------------------------------------------------------------------
//
// IPv4 주소는 u32 하나로 주고받아요. 10.0.2.15 = 0x0A00020F (앞자리가 큰 자리).
// UDP에서 "주소와 포트"는 (ip << 16) | port 로 u64 하나에 담아요.

/// ifconfig가 보는 정보(사용자 라이브러리의 NetInfo와 모양이 같아요). 120바이트.
#[repr(C)]
struct NetInfo {
    mac: [u8; 6],
    /// 0 없음, 1 DHCP, 2 고정 주소
    how: u8,
    link_up: u8,
    ip: u32,
    mask: u32,
    gateway: u32,
    dns: u32,
    /// 255면 인터럽트 없이 폴링
    irq: u8,
    /// 0 꺼짐, 1 OFFER 기다림, 2 ACK 기다림, 3 주소 받음, 4 실패
    dhcp_state: u8,
    _pad: [u8; 2],
    lease_secs: u32,
    rx_packets: u64,
    tx_packets: u64,
    rx_bytes: u64,
    tx_bytes: u64,
    tx_dropped: u64,
    interrupts: u64,
    arp_in: u64,
    icmp_in: u64,
    udp_in: u64,
    tcp_in: u64,
    dropped: u64,
}

fn sys_net_info(out: u64) -> SysResult {
    let buf = user_bytes_mut(out, core::mem::size_of::<NetInfo>() as u64)?;
    let nic = crate::e1000::NIC.lock();
    let nic = nic.as_ref().ok_or(SysError::NoDevice)?;
    let info = net::with_stack(|s| NetInfo {
        mac: s.mac,
        how: s.config.how as u8,
        link_up: nic.link_up() as u8,
        ip: wire::ip_to_u32(s.config.ip),
        mask: wire::ip_to_u32(s.config.mask),
        gateway: wire::ip_to_u32(s.config.gateway),
        dns: wire::ip_to_u32(s.config.dns),
        irq: if net::uses_irq() { nic.irq } else { 255 },
        dhcp_state: s.dhcp.state as u8,
        _pad: [0; 2],
        lease_secs: s.dhcp.lease_secs,
        rx_packets: nic.rx_packets,
        tx_packets: nic.tx_packets,
        rx_bytes: nic.rx_bytes,
        tx_bytes: nic.tx_bytes,
        tx_dropped: nic.tx_dropped,
        interrupts: nic.interrupts,
        arp_in: s.stats.arp_in,
        icmp_in: s.stats.icmp_in,
        udp_in: s.stats.udp_in,
        tcp_in: s.stats.tcp_in,
        dropped: s.stats.dropped,
    })
    .ok_or(SysError::NoDevice)?;
    unsafe { (buf.as_mut_ptr() as *mut NetInfo).write_unaligned(info) };
    Ok(0)
}

/// net_config(op, a, b, c)
///   op 0: DHCP로 주소 다시 받기(최대 10초 기다림). 받은 주소를 돌려줘요.
///   op 1: 고정 주소 a, 마스크 b, 게이트웨이 c (DHCP는 멈춰요)
///   op 2: DNS 서버를 a로
fn sys_net_config(op: u64, a: u64, b: u64, c: u64) -> SysResult {
    match op {
        0 => {
            net::with_stack(|s| net::dhcp::start(s, net::now_ticks())).ok_or(SysError::NoDevice)?;
            net::kick();
            net::wait_until(net::deadline_from_ms(10_000), |s| match s.dhcp.state {
                net::dhcp::State::Bound => Some(Ok(wire::ip_to_u32(s.config.ip) as u64)),
                net::dhcp::State::Failed => Some(Err(SysError::TimedOut)),
                _ => None,
            })
        }
        1 => {
            let ip = wire::u32_to_ip(a as u32);
            let mask = wire::u32_to_ip(b as u32);
            let gateway = wire::u32_to_ip(c as u32);
            if ip == wire::ZERO_IP || ip[0] == 127 || ip[0] >= 224 {
                return Err(SysError::Invalid);
            }
            net::with_stack(|s| {
                s.dhcp.state = net::dhcp::State::Off;
                s.config.ip = ip;
                s.config.mask = mask;
                s.config.gateway = gateway;
                s.config.how = net::How::Static;
                s.arp.clear();
                crate::serial_println!("[net] 고정 주소 {}/{} 게이트웨이 {}", wire::IpFmt(ip), wire::IpFmt(mask), wire::IpFmt(gateway));
            })
            .ok_or(SysError::NoDevice)?;
            Ok(0)
        }
        2 => net::with_stack(|s| s.config.dns = wire::u32_to_ip(a as u32)).map(|_| 0).ok_or(SysError::NoDevice),
        _ => Err(SysError::Invalid),
    }
}

/// ARP 표 한 칸. 16바이트.
#[derive(Clone, Copy)]
#[repr(C)]
struct ArpEntry {
    ip: u32,
    mac: [u8; 6],
    _pad: [u8; 2],
    age_secs: u32,
}

fn sys_arp_list(out: u64, max: u64) -> SysResult {
    let size = core::mem::size_of::<ArpEntry>() as u64;
    let buf = user_bytes_mut(out, max.checked_mul(size).ok_or(SysError::Fault)?)?;
    let now = net::now_ticks();
    let entries: alloc::vec::Vec<ArpEntry> = net::with_stack(|s| {
        s.arp
            .entries
            .iter()
            .map(|e| ArpEntry { ip: wire::ip_to_u32(e.ip), mac: e.mac, _pad: [0; 2], age_secs: ((now - e.updated) / pic::TIMER_HZ as u64) as u32 })
            .collect()
    })
    .ok_or(SysError::NoDevice)?;
    for (i, e) in entries.iter().take(max as usize).enumerate() {
        unsafe { (buf[i * size as usize..].as_mut_ptr() as *mut ArpEntry).write_unaligned(*e) };
    }
    Ok(entries.len() as u64)
}

/// ping 결과(사용자 라이브러리의 PingReply와 모양이 같아요)
#[repr(C)]
struct PingReply {
    rtt_us: u64,
    ttl: u32,
    bytes: u32,
}

/// ping(주소, 순번, 기다릴 ms, 결과): 에코 요청을 하나 보내고 답을 기다려요.
fn sys_ping(ip: u64, seq: u64, timeout_ms: u64, out: u64) -> SysResult {
    let buf = user_bytes_mut(out, core::mem::size_of::<PingReply>() as u64)?;
    let target = wire::u32_to_ip(ip as u32);
    let id = scheduler::current_id() as u16;
    let seq = seq as u16;
    let started = net::now_ticks();
    // 다음 홉: 같은 망이면 목적지, 아니면 게이트웨이. 그 주소의 ARP가 실패하면 "호스트에 닿을 수 없음".
    let next_hop = net::with_stack(|s| {
        net::icmp::send_echo(s, target, id, seq)?;
        Ok::<_, SysError>(if s.config.same_subnet(target) { target } else { s.config.gateway })
    })
    .ok_or(SysError::NoDevice)??;
    net::kick();
    let result = net::wait_until(net::deadline_from_ms(timeout_ms.clamp(1, 60_000)), |s| {
        if let Some(r) = net::icmp::take_result(s, id, seq) {
            return Some(Ok(r));
        }
        if s.arp.failed_since(next_hop, started) {
            return Some(Err(SysError::HostUnreachable));
        }
        None
    });
    if result.is_err() {
        net::with_stack(|s| net::icmp::forget(s, id, seq));
    }
    match result? {
        net::icmp::PingResult::Reply { rtt_us, ttl, bytes } => {
            let reply = PingReply { rtt_us, ttl: ttl as u32, bytes: bytes as u32 };
            unsafe { (buf.as_mut_ptr() as *mut PingReply).write_unaligned(reply) };
            Ok(0)
        }
        // 코드 3은 "포트에 닿을 수 없음"(호스트는 있음), 나머지(0 망, 1 호스트 ...)는 갈 수 없다는 뜻이에요.
        net::icmp::PingResult::Unreachable(3) => Err(SysError::ConnRefused),
        net::icmp::PingResult::Unreachable(_) => Err(SysError::HostUnreachable),
    }
}

/// udp_bind(포트): UDP 소켓을 열어 파일 번호를 돌려줘요. 포트 0이면 아무 빈 포트나.
fn sys_udp_bind(port: u64) -> SysResult {
    if port > 65535 {
        return Err(SysError::Invalid);
    }
    let owner = scheduler::current_id();
    let id = net::with_stack(|s| udp::bind(s, port as u16, owner)).ok_or(SysError::NoDevice)??;
    alloc_fd(Handle::Udp { id }).inspect_err(|_| {
        net::with_stack(|s| udp::close(s, id));
    })
}

fn udp_id(fd: u64) -> Result<u32, SysError> {
    match handle(fd)? {
        Handle::Udp { id } => Ok(id),
        _ => Err(SysError::BadFd),
    }
}

/// udp_send(fd, 데이터, 길이, (ip << 16) | port)
fn sys_udp_send(fd: u64, ptr: u64, len: u64, addr: u64) -> SysResult {
    let id = udp_id(fd)?;
    let data = user_bytes(ptr, len)?;
    if data.len() > net::MTU - 28 {
        return Err(SysError::Invalid); // 조각내기(fragmentation)는 안 해요.
    }
    let dst = wire::u32_to_ip((addr >> 16) as u32);
    let port = (addr & 0xffff) as u16;
    net::with_stack(|s| udp::send(s, id, dst, port, data)).ok_or(SysError::NoDevice)??;
    net::kick();
    Ok(len)
}

/// udp_recv(fd, 버퍼, 길이, 기다릴 ms(0이면 끝없이), 보낸 곳을 적을 주소(0이면 안 적음))
fn sys_udp_recv(fd: u64, ptr: u64, len: u64, timeout_ms: u64, from_out: u64) -> SysResult {
    let id = udp_id(fd)?;
    let buf = user_bytes_mut(ptr, len)?;
    if from_out != 0 {
        check_user(from_out, 8, true)?;
    }
    let d = net::wait_until(net::deadline_from_ms(timeout_ms), |s| udp::take(s, id))?;
    let n = d.data.len().min(buf.len());
    buf[..n].copy_from_slice(&d.data[..n]);
    if from_out != 0 {
        let addr = ((wire::ip_to_u32(d.from) as u64) << 16) | d.from_port as u64;
        unsafe { (from_out as *mut u64).write_unaligned(addr) };
    }
    Ok(n as u64)
}

/// tcp_connect(ip, 포트, 기다릴 ms): 연결을 맺고 파일 번호를 돌려줘요. 그다음엔 read/write/close로 써요.
fn sys_tcp_connect(ip: u64, port: u64, timeout_ms: u64) -> SysResult {
    if port == 0 || port > 65535 {
        return Err(SysError::Invalid);
    }
    let owner = scheduler::current_id();
    let remote = wire::u32_to_ip(ip as u32);
    let id = net::with_stack(|s| tcp::connect(s, owner, remote, port as u16)).ok_or(SysError::NoDevice)??;
    net::kick();
    let result = net::wait_until(net::deadline_from_ms(timeout_ms.clamp(1, 120_000)), |s| tcp::connect_result(s, id));
    if let Err(e) = result {
        net::with_stack(|s| tcp::close(s, id));
        return Err(e);
    }
    alloc_fd(Handle::Tcp { id }).inspect_err(|_| {
        net::with_stack(|s| tcp::close(s, id));
    })
}

/// lspci 한 칸. 16바이트.
#[repr(C)]
struct PciEntry {
    vendor: u16,
    device: u16,
    bus: u8,
    slot: u8,
    function: u8,
    class: u8,
    subclass: u8,
    irq: u8,
    _pad: [u8; 6],
}

fn sys_lspci(out: u64, max: u64) -> SysResult {
    let size = core::mem::size_of::<PciEntry>() as u64;
    let buf = user_bytes_mut(out, max.checked_mul(size).ok_or(SysError::Fault)?)?;
    let devices = crate::pci::DEVICES.lock();
    for (i, d) in devices.iter().take(max as usize).enumerate() {
        let e = PciEntry {
            vendor: d.vendor,
            device: d.device,
            bus: d.bus,
            slot: d.slot,
            function: d.function,
            class: d.class,
            subclass: d.subclass,
            irq: d.irq,
            _pad: [0; 6],
        };
        unsafe { (buf[i * size as usize..].as_mut_ptr() as *mut PciEntry).write_unaligned(e) };
    }
    Ok(devices.len() as u64)
}

/// netstat 한 칸(소켓 하나). 24바이트.
#[derive(Clone, Copy)]
#[repr(C)]
struct SocketEntry {
    /// 1 UDP, 2 TCP
    kind: u8,
    /// TCP 상태 번호(사용자 라이브러리의 tcp_state_name 참고). UDP는 0
    state: u8,
    _pad: u16,
    local_port: u16,
    remote_port: u16,
    remote_ip: u32,
    /// 아직 안 읽은 데이터그램 수(UDP) 또는 바이트 수(TCP)
    queued: u32,
    owner: u64,
}

fn sys_netstat(out: u64, max: u64) -> SysResult {
    let size = core::mem::size_of::<SocketEntry>() as u64;
    let buf = user_bytes_mut(out, max.checked_mul(size).ok_or(SysError::Fault)?)?;
    let entries: alloc::vec::Vec<SocketEntry> = net::with_stack(|s| {
        let mut v = alloc::vec::Vec::new();
        for u in s.udp.sockets.iter() {
            v.push(SocketEntry { kind: 1, state: 0, _pad: 0, local_port: u.port, remote_port: 0, remote_ip: 0, queued: u.queue.len() as u32, owner: u.owner });
        }
        for c in s.tcp.conns.iter() {
            v.push(SocketEntry {
                kind: 2,
                state: c.state as u8,
                _pad: 0,
                local_port: c.local_port,
                remote_port: c.remote_port,
                remote_ip: wire::ip_to_u32(c.remote),
                queued: c.recv_buf.len() as u32,
                owner: c.owner,
            });
        }
        v
    })
    .ok_or(SysError::NoDevice)?;
    for (i, e) in entries.iter().take(max as usize).enumerate() {
        unsafe { (buf[i * size as usize..].as_mut_ptr() as *mut SocketEntry).write_unaligned(*e) };
    }
    Ok(entries.len() as u64)
}
