//! 사용자 프로세스 만들기: 파일 시스템에서 ELF 실행 파일을 읽어 새 주소 공간에 올려요.
//!
//! ELF는 리눅스 등에서 쓰는 실행 파일 형식이에요. 우리가 필요한 건 딱 두 가지예요.
//!   - 헤더의 진입점(entry): 프로그램이 시작할 주소
//!   - 프로그램 헤더 중 LOAD 항목들: "파일의 이 부분(offset, filesz)을 메모리의 이 주소(vaddr)에
//!     memsz만큼 올려라. 권한은 읽기/쓰기/실행 중 이것." memsz가 filesz보다 크면 남는 부분은
//!     0으로 채워요(.bss, 초기값이 0인 전역 변수들).
//!
//! 순서
//!   1. 새 주소 공간(L4 테이블)을 만들어요. 커널 칸은 공유, 사용자 칸은 비어 있어요.
//!   2. LOAD 항목마다 페이지를 할당해 매핑하고, 파일 내용을 복사해요.
//!      이때 새 주소 공간은 아직 CR3에 없으니, 물리 메모리 매핑(phys_to_virt)으로 프레임에 직접 써요.
//!   3. 사용자 스택을 매핑하고, 인자 문자열을 스택 꼭대기에 복사해요.
//!      스택 아래 한 페이지는 일부러 비워 둬서 가드 페이지가 돼요.
//!      (11단계) 스택은 8 MiB까지 자랄 수 있고, 쓸 때 페이지가 붙어요(vm.rs). 스택 꼭대기는
//!      리눅스 프로그램이 기대하는 모양(argc, argv, envp, 보조 벡터)으로 꾸며요. 아래 setup_stack 참고.
//!   4. 태스크를 만들어 스케줄러에 넣어요. 처음 차례가 오면 enter_user_mode가 링 3으로 내려가요.

use crate::{fs, vfs};
use crate::oom::Room;
use crate::memory::{self, NATIVE_START, NO_EXECUTE, PAGE_SIZE, USER, USER_END, USER_START, WRITABLE};
use crate::scheduler;
use crate::syscall::SysError;
use crate::task::UserInfo;
use crate::vm::{self, Kind, Region};
use alloc::string::String;
use alloc::vec::Vec;

/// 사용자 스택 꼭대기. 사용자 공간 맨 끝에서 한 페이지 아래예요.
pub const USER_STACK_TOP: u64 = USER_END - PAGE_SIZE;
/// (11단계) 스택이 자랄 수 있는 최대 크기: 8 MiB (리눅스의 기본값과 같아요). 처음엔 꼭대기 몇 페이지만 붙어 있고,
/// 나머지는 프로그램이 스택을 더 쓰면 그때 붙어요. 10단계까지는 64 KiB를 처음부터 다 붙였어요.
pub const USER_STACK_SIZE: u64 = 8 * 1024 * 1024;
/// 스택 바로 아래의 가드 페이지 (매핑하지 않아요)
pub const USER_STACK_GUARD: u64 = USER_STACK_TOP - USER_STACK_SIZE - PAGE_SIZE;

/// (9단계) 사용자 힙이 시작하는 주소. 프로그램(0x80_0000_0000)에서 64 GiB 위라 프로그램과 겹칠 일이 없고,
/// 스택(512 GiB 영역의 맨 꼭대기)과도 아주 멀어요. 힙은 sbrk 시스템 호출로 위쪽으로 자라요.
///
///   0x40_0000       (11단계) 리눅스 프로그램 (보통의 정적 실행 파일)
///   0x55_5560_0000  (11단계) 리눅스 프로그램 (위치 독립 실행 파일, static-pie)
///   0x80_0000_0000  우리 OS 프로그램 (.text .rodata .data .bss)
///   0x90_0000_0000  힙  ->  자라는 방향 (최대 HEAP_MAX)
///   0xa0_0000_0000  (11단계) mmap으로 받는 메모리
///   ...             (비어 있음)
///   0xFF_FFFF_F000  <- 사용자 스택 (아래로 자라요, 최대 8 MiB)
pub const HEAP_START: u64 = 0x0000_0090_0000_0000;
/// 프로세스 하나의 힙 최대 크기: 256 MiB(리눅스식 brk와 같아요). 넘치게 달라고 하면 NoMemory로 거절해요.
/// (39단계) 16 MiB -> 256 MiB: 핵심판의 pkg가 23 MB짜리 Python 패키지를 메모리에 받아서 확인한 뒤 풀어요.
pub const HEAP_MAX: u64 = 256 * 1024 * 1024;
/// (11단계) 위치 독립 실행 파일(ELF 종류 ET_DYN)을 올리는 곳. 2 MiB 경계예요.
/// 리눅스도 이런 파일을 0x5555_5555_4000 근처에 올려요. 그 흉내예요.
pub const PIE_BASE: u64 = 0x0000_0055_5560_0000;
/// (26단계) 동적 로더(PT_INTERP에 적힌 /lib/ld-musl-x86_64.so.1)를 올리는 곳. 리눅스 프로그램(PIE_BASE)과
/// 우리 OS 프로그램(0x80_0000_0000) 사이예요. ASLR로 0~32 MiB 무작위로 띄워요.
pub const INTERP_BASE: u64 = 0x0000_007f_0000_0000;
/// (11단계) 리눅스식 brk 힙의 최대 크기
pub const BRK_MAX: u64 = 256 * 1024 * 1024;
/// (11단계) 인자와 환경 변수를 합친 최대 크기. 넘으면 E2BIG.
const MAX_ARG_BYTES: usize = 128 * 1024;

/// (11단계) 새 프로그램에게 넘길 것들
pub struct Args {
    /// argv: 리눅스 프로그램이 main(argc, argv)로 받는 인자들. argv[0]은 프로그램 이름이에요.
    pub argv: Vec<Vec<u8>>,
    /// envp: 환경 변수들("PATH=/bin" 같은 문자열)
    pub envp: Vec<Vec<u8>>,
    /// 우리 OS 프로그램(ulib)이 받는 "인자 한 줄". 10단계까지와 똑같이 rdi, rsi로 넘겨요.
    pub line: Vec<u8>,
}

impl Args {
    /// 우리 OS 방식(인자 한 줄)에서 만들어요: 셸이 `lua -e "print(1)"`을 실행하면 line은 `-e "print(1)"`이고,
    /// argv는 ["lua", "-e", "print(1)"]이에요. 따옴표로 묶은 것은 한 인자가 돼요(따옴표는 빠져요).
    pub fn from_line(name: &str, line: &str) -> Args {
        let mut argv = alloc::vec![Vec::from(name.as_bytes())];
        argv.extend(split_words(line));
        Args { argv, envp: default_env(), line: Vec::from(line.as_bytes()) }
    }

    /// 리눅스 방식(argv 배열)에서 만들어요. line은 argv[1..]을 빈칸으로 이어요.
    pub fn from_argv(argv: Vec<Vec<u8>>, envp: Vec<Vec<u8>>) -> Args {
        let mut line = Vec::new();
        for (i, a) in argv.iter().skip(1).enumerate() {
            if i > 0 {
                line.push(b' ');
            }
            line.extend_from_slice(a);
        }
        Args { argv, envp, line }
    }
}

/// 인자 한 줄을 낱말로 나눠요. 빈칸이 경계이고, "..."나 '...' 안의 빈칸은 경계가 아니에요.
fn split_words(line: &str) -> Vec<Vec<u8>> {
    let mut words = Vec::new();
    let mut word = Vec::new();
    let mut in_word = false;
    let mut quote: Option<u8> = None;
    for &b in line.as_bytes() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => word.push(b),
            None if b == b'"' || b == b'\'' => {
                quote = Some(b);
                in_word = true;
            }
            None if b == b' ' || b == b'\t' => {
                if in_word {
                    words.push(core::mem::take(&mut word));
                    in_word = false;
                }
            }
            None => {
                word.push(b);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(word);
    }
    words
}

/// (11단계) 우리 OS 셸이 띄운 프로그램이 받는 환경 변수. 램디스크의 /etc/environment에서 읽어요
/// ("이름=값" 한 줄에 하나, #으로 시작하는 줄은 설명). 파일이 없으면 기본값을 써요.
pub fn default_env() -> Vec<Vec<u8>> {
    let mut env = Vec::new();
    if let Ok(text) = vfs::read_all("/etc/environment") {
        for line in text.split(|&b| b == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.is_empty() || line[0] == b'#' || !line.contains(&b'=') {
                continue;
            }
            env.push(Vec::from(line));
        }
    }
    if env.is_empty() {
        for v in ["PATH=/bin:/disk/bin", "HOME=/home", "TERM=dumb"] {
            env.push(Vec::from(v.as_bytes()));
        }
    }
    env
}

/// 프로그램 파일을 실행해요. 새 프로세스의 pid를 돌려줘요.
/// cwd는 상대 경로를 풀 기준 디렉터리, args는 프로그램에게 넘길 인자 문자열이에요.
pub fn spawn(cwd: &str, path: &str, args: &str) -> Result<u64, SysError> {
    spawn_with(cwd, path, Args::from_line(path, args), |_| {})
}

/// (53단계) spawn의 몸통. 자격(cred)은 지금 태스크의 것에서 나오고(exec과 같은 검사를 지나요), setup은 새 프로세스가
/// 실행 대기열에 서기 **전에** 그 태스크를 꾸며요(열린 파일, 세션). 그래서 덜 꾸며진 채로 도는 순간이 없어요.
/// setup은 스케줄러 락 안에서 불리니, 그 안에서 다른 스케줄러 함수를 부르거나 파이프를 닫으면 안 돼요.
pub fn spawn_with(cwd: &str, path: &str, args: Args, setup: impl FnOnce(&mut crate::task::Task)) -> Result<u64, SysError> {
    let resolved = fs::resolve(cwd, path);
    let name = resolved.rsplit('/').next().unwrap_or("?");
    let argv = args.argv.clone();
    let (l4, built) = match build(cwd, path, args) {
        Ok(b) => b,
        Err(e) => {
            crate::audit::exec(&resolved, &argv, None, &Err(e));
            return Err(e);
        }
    };
    let user = built.user_info(l4);
    // (48단계) fork처럼 만든 쪽의 이름 공간·seccomp를 물려줘요. 부팅 때(커널 태스크)는 처음 값이에요.
    let ext = scheduler::with_current(|t| t.x.inherited(false));
    let Built { cred, cmdline, exe, entry, pages, .. } = built;
    // (53단계) 새 프로세스를 만들고 기록을 적을 때까지 인터럽트를 꺼요: 새 프로세스의 첫 줄보다 "spawn" 줄이 먼저예요.
    let pid = crate::interrupts::without_interrupts(|| {
        let pid = scheduler::add_user(name, user, move |t| {
            let old = core::mem::replace(&mut t.x, ext);
            t.x.sec.exec_creds(&cred, &cred, true);
            let undo = crate::undo::forked(&cred.undo, |_| false); // (50단계) 원자 변수만 써요
            t.cred = cred;
            t.cred.undo = undo;
            t.cmdline = cmdline;
            t.exe = exe;
            setup(t);
            old
        });
        if let Some(pid) = pid {
            // (30단계) 커널 기록: 새 프로세스 pid가 이 프로그램을 시작했어요.
            crate::audit::exec(&resolved, &argv, Some(pid), &Ok(0));
        }
        pid
    });
    match pid {
        Some(pid) => {
            crate::serial_println_limited!("[proc] #{} {} 시작: 진입점 {:#x}, 사용자 페이지 {}개, L4 프레임 {:#x}", pid, resolved, entry, pages, l4);
            Ok(pid)
        }
        None => {
            memory::free_address_space(l4);
            Err(SysError::NoMemory)
        }
    }
}

/// (8단계) exec가 끝난 뒤 사용자 모드로 돌아갈 곳
pub struct NewImage {
    pub entry: u64,
    pub stack_pointer: u64,
    pub arg_ptr: u64,
    pub arg_len: u64,
}

/// (8단계) exec: 지금 프로세스의 프로그램을 path로 "갈아 끼워요". 새 프로세스를 만들지 않아요.
///
///   바뀌는 것: 주소 공간 전체(코드, 데이터, 스택), 이름, SIGINT 무시 설정
///   그대로인 것: pid, 부모, 프로세스 그룹, 지금 디렉터리, 그리고 파일 디스크립터 표 전부
///                ((11단계) FD_CLOEXEC 표시가 있는 번호는 닫아요. 리눅스와 같아요.)
///
/// 파일 디스크립터 표가 그대로라는 게 핵심이에요. 셸은 fork한 자식에서 0번, 1번을 파이프나
/// 파일로 바꿔 놓고 exec해요. 새 프로그램(grep 등)은 아무것도 모른 채 read(0), write(1)을 하는데
/// 그게 파이프로 가요. 이게 유닉스가 리다이렉션과 파이프를 만드는 방법이에요.
///
/// 새 주소 공간을 다 만든 다음에야 옛것을 버려요. 그래서 파일이 없거나 ELF가 잘못돼서 실패하면
/// 옛 프로그램이 멀쩡히 남아 오류를 받아요(셸 자식이 "command not found"를 찍을 수 있어요).
pub fn exec(cwd: &str, path: &str, args: Args) -> Result<NewImage, SysError> {
    // (30단계) 커널 기록: 실행은 여기 한 곳을 지나요(리눅스 execve·execveat, 우리 OS의 exec 호출 모두).
    let resolved = fs::resolve(cwd, path);
    let argv = args.argv.clone();
    let (l4, built) = match build(cwd, path, args) {
        Ok(b) => b,
        Err(e) => {
            crate::audit::exec(&resolved, &argv, None, &Err(e));
            return Err(e);
        }
    };
    crate::audit::exec(&resolved, &argv, None, &Ok(0));
    drop(argv);
    let name = String::from(built.path.rsplit('/').next().unwrap_or("?"));
    // (48단계) 실행만 되고 읽을 수 없는 프로그램은 다른 프로세스가 메모리를 들여다봐서도 안 돼요(dumpable = 0).
    let readable = built.cred.euid == 0 || [&built.path, &built.exe].iter().all(|p| {
        vfs::walk(p, true).and_then(|w| vfs::meta(w.id)).is_ok_and(|m| vfs::permitted(&m, &built.cred, vfs::R_OK))
    });

    // (13단계) 스레드가 여럿인 프로세스가 exec하면 다른 스레드는 모두 사라져요(리눅스와 같아요).
    // 그 스레드들은 옛 주소 공간을 쓰고 있으니, 옛 주소 공간은 그들이 정리될 때 돌려받아요.
    let robust = crate::sysmisc::robust_lists(); // (48단계) 모두가 쥐고 있던 robust 잠금: 옛 주소 공간이 있을 때 풀어요.
    scheduler::kill_other_threads();
    crate::sysmisc::release_robust(&robust);

    // 여기부터는 실패하지 않아요. 새 주소 공간으로 갈아타고 옛것을 버려요.
    let (old_l4, old_mm, closed) = scheduler::with_current(|t| {
        let user = t.user.as_mut().expect("exec on a kernel task");
        let old = user.l4;
        let new_user = built.user_info(l4);
        let old_mm = core::mem::replace(user, new_user).mm;
        t.clear_child_tid = 0;
        t.name = name;
        t.x.sec.exec_creds(&t.cred, &built.cred, readable); // (48단계)
        t.cred = built.cred.clone();
        t.cmdline = built.cmdline.clone();
        t.exe = built.exe.clone();
        t.ignore_sigint = false;
        // (11단계) 프로그램 함수로 정해 둔 시그널 처리는 새 프로그램에 없으니 기본으로 돌려요.
        // "무시"는 그대로 물려줘요(유닉스 규칙: nohup이 이걸 써요).
        for a in t.sigactions.iter_mut() {
            if a.handler > 1 {
                *a = crate::task::SigAction::default();
            }
        }
        if t.sigactions[scheduler::SIGINT as usize].handler == 1 {
            t.ignore_sigint = true;
        }
        // (12단계) 옛 프로그램의 시그널 전용 스택은 이제 없는 메모리예요.
        t.altstack = crate::task::AltStack { sp: 0, size: 0, disabled: true };
        t.saved_mask = None;
        crate::ptimer::exec_drop(t); // (48단계)
        t.x.on_exec(); // (48단계)
        // (11단계) FD_CLOEXEC 번호들을 닫아요(락 밖에서 버려요).
        let mut closed = Vec::new();
        let mut table = t.files.lock();
        for fd in 0..table.fds.len() {
            if table.cloexec(fd) {
                table.set_cloexec(fd, false);
                if let Some(f) = table.fds[fd].take() {
                    closed.push(f);
                }
            }
        }
        drop(table);
        (old, old_mm, closed)
    });
    for f in &closed {
        crate::fsmisc::fd_closed(Some(f)); // (48단계) fcntl 잠금
    }
    drop(closed);
    unsafe { memory::switch_l4(l4) };
    // 옛 프로그램의 부동소수점/SSE 레지스터 값이 새 프로그램에 남지 않게 처음 상태로 돌려요.
    crate::task::reset_fpu();
    crate::task::write_fs_base(0);
    scheduler::vfork_done(); // (48단계) vfork한 부모가 기다리고 있었으면 이제 움직여요.
    // 옛 주소 공간을 쓰는 스레드가 더 없을 때만 지금 돌려받아요(남은 것은 그 스레드들이 정리될 때).
    // (48단계) process_vm_readv로 잠깐 빌려 간 쪽(tracing::MmRef)이 있어도 마지막으로 놓는 하나만 돌려줘요.
    let freed = if alloc::sync::Arc::into_inner(old_mm).is_some() { memory::free_address_space(old_l4) } else { 0 };
    crate::serial_println_limited!("[proc] #{} exec {}: 진입점 {:#x}, 옛 주소 공간 프레임 {}개 반납", scheduler::current_id(), built.path, built.entry, freed);
    Ok(NewImage { entry: built.entry, stack_pointer: built.stack_pointer, arg_ptr: built.arg_ptr, arg_len: built.arg_len })
}

/// 새 주소 공간에 다 올려 둔 프로그램
struct Built {
    path: String,
    /// (19단계) exec 뒤의 자격(setuid/setgid 비트 반영), /proc/<pid>/cmdline과 exe
    cred: crate::vfs::Cred,
    cmdline: Vec<u8>,
    exe: String,
    entry: u64,
    stack_pointer: u64,
    arg_ptr: u64,
    arg_len: u64,
    pages: usize,
    brk_start: u64,
    /// (46단계) /proc/<pid>/auxv에 보일 것
    auxv: alloc::sync::Arc<[u8]>,
    /// (46단계) 힙과 mmap 자리도 무작위로 할까요(personality)
    random: bool,
}

impl Built {
    fn user_info(&self, l4: u64) -> UserInfo {
        let mut user = UserInfo::new(l4, self.entry, self.stack_pointer, self.arg_ptr, self.arg_len, self.pages);
        user.auxv = self.auxv.clone();
        {
            let mut mm = user.mm();
            // (14단계) ASLR: brk 힙 시작을 0~32 MiB 무작위로 띄워요.
            let brk = self.brk_start + if self.random { crate::security::random_pages(8192) } else { 0 };
            if !self.random {
                mm.mmap_base = vm::MMAP_BASE;
            }
            mm.brk_start = brk;
            mm.brk_end = brk;
            mm.regions.push(Region { start: USER_STACK_GUARD + PAGE_SIZE, end: USER_STACK_TOP, flags: USER | WRITABLE | NO_EXECUTE, kind: Kind::Stack });
        }
        user
    }
}

/// 프로그램 파일을 읽어 새 주소 공간에 올리고 스택까지 꾸며요. 실패하면 만든 주소 공간은 버려요.
fn build(cwd: &str, path: &str, args: Args) -> Result<(u64, Built), SysError> {
    let mut resolved = fs::resolve(cwd, path);
    let mut args = args;
    // (38단계) 정책: exec 규칙 안의 파일인가요? argv[0]의 이름도 파일 이름과 같아야 해요.
    crate::policy::check_exec(&resolved, args.argv.first().map(|a| a.as_slice()))?;
    // (19단계) 실행 권한(x 비트)과 setuid/setgid.
    let mut cred = crate::linuxfs::exec_cred(&resolved)?;
    // (43단계) 실행 파일도 진짜 경로로 기억해요(/proc/PID/exe를 밖에서 보면 진짜 경로).
    let exe = vfs::real_path(&vfs::canonical(&resolved).unwrap_or(resolved.clone()));
    // (51단계) 읽으면서 서명된 프로그램인지도 봐요. 확인한 바이트를 그대로 올려서, 그 사이에 파일을 바꿔도 소용없어요.
    let mut file = crate::signed::read_exec(&resolved, "exec")?;
    // (11단계) "#!"로 시작하는 스크립트: 첫 줄에 적힌 해석기를 대신 실행하고 스크립트 경로를 인자로 줘요.
    //   #!/bin/lua          ->  /bin/lua 스크립트경로 인자들...
    // 한 번만 풀어요(해석기가 또 스크립트면 거절).
    if file.starts_with(b"#!") {
        let first = file[2..].split(|&b| b == b'\n').next().unwrap_or(b"");
        let first = core::str::from_utf8(first).map_err(|_| SysError::BadExec)?.trim();
        let (interp, opt) = match first.find([' ', '\t']) {
            Some(i) => (&first[..i], first[i..].trim()),
            None => (first, ""),
        };
        if interp.is_empty() {
            return Err(SysError::BadExec);
        }
        let mut argv = alloc::vec![Vec::from(interp.as_bytes())];
        if !opt.is_empty() {
            argv.push(Vec::from(opt.as_bytes()));
        }
        argv.push(Vec::from(resolved.as_bytes()));
        argv.extend(args.argv.into_iter().skip(1));
        args = Args::from_argv(argv, args.envp);
        resolved = fs::resolve(cwd, interp);
        // (38단계) 스크립트의 해석기(#!/bin/sh)도 exec 규칙 안이어야 해요.
        crate::policy::check_exec(&resolved, None)?;
        // (48단계) 스크립트의 setuid 비트는 안 봐요. 리눅스처럼 실제로 도는 해석기의 비트만 봐요.
        cred = crate::linuxfs::exec_cred(&resolved)?;
        file = crate::signed::read_exec(&resolved, "interp")?;
        if file.starts_with(b"#!") {
            return Err(SysError::BadExec);
        }
    }
    let mut cmdline = Vec::new();
    for a in args.argv.iter() {
        cmdline.extend_from_slice(a);
        cmdline.push(0);
    }
    let random = crate::seccomp::randomize(&cred);
    let room = &mut Room::new(file.len() / PAGE_SIZE as usize);
    let l4 = loop {
        match memory::new_address_space() {
            Some(l4) => break l4,
            None if room.more() => {}
            None => return Err(SysError::NoMemory),
        }
    };
    let result = load_elf(l4, &file, &resolved, PIE_BASE, room).and_then(|mut elf| {
        drop(file);
        if elf.interp.is_some() {
            load_interp(l4, &mut elf, &resolved, random, room)?;
        }
        let (sp, arg_ptr, stack_pages, auxv) = setup_stack(l4, &args, &resolved, &elf, &cred, random, room)?;
        Ok(Built {
            path: resolved.clone(),
            cred,
            cmdline,
            exe,
            entry: elf.start(),
            stack_pointer: sp,
            arg_ptr,
            arg_len: args.line.len() as u64,
            pages: elf.pages + stack_pages,
            brk_start: elf.brk_start,
            auxv: auxv.into(),
            random,
        })
    });
    match result {
        Ok(b) => Ok((l4, b)),
        Err(e) => {
            memory::free_address_space(l4);
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------------
// ELF 읽기
// ---------------------------------------------------------------------------

const ET_EXEC: u16 = 2;
const ET_DYN: u16 = 3;
const PT_LOAD: u32 = 1;
const PT_INTERP: u32 = 3;
const PT_PHDR: u32 = 6;
const PF_X: u32 = 1; // 실행 가능
const PF_W: u32 = 2; // 쓰기 가능

/// 파일의 [at, at + len). (51단계) 헤더에 적힌 숫자는 아무 값이나 될 수 있어서 더하기도 확인해요.
fn bytes_at(b: &[u8], at: usize, len: usize) -> Result<&[u8], SysError> {
    at.checked_add(len).and_then(|end| b.get(at..end)).ok_or(SysError::BadExec)
}
fn read_u16(b: &[u8], at: usize) -> Result<u16, SysError> {
    bytes_at(b, at, 2).map(|s| u16::from_le_bytes(s.try_into().unwrap()))
}
fn read_u32(b: &[u8], at: usize) -> Result<u32, SysError> {
    bytes_at(b, at, 4).map(|s| u32::from_le_bytes(s.try_into().unwrap()))
}
fn read_u64(b: &[u8], at: usize) -> Result<u64, SysError> {
    bytes_at(b, at, 8).map(|s| u64::from_le_bytes(s.try_into().unwrap()))
}

/// (45단계 점검) 0으로 채운 새 페이지 하나를 page에 붙이고 그 프레임을 돌려줘요. 모자라면 노는 파일 페이지를 돌려받고 다시 해 봐요.
/// 안 그러면 `free`에는 빈 메모리가 수십 MB로 보이는데 python3은 "Out of memory"로 안 켜졌어요.
/// 그래도 없으면 oom.rs가 메모리를 가장 많이 쓰는 프로세스를 끝내요(room).
fn program_page(l4: u64, page: u64, flags: u64, room: &mut Room) -> Result<u64, SysError> {
    loop {
        if let Some(frame) = memory::alloc_zeroed_frame() {
            if memory::map(l4, page, frame, flags).is_ok() {
                return Ok(frame);
            }
            memory::free_frame(frame); // 페이지 테이블에 쓸 프레임이 모자랐어요.
        }
        if !room.more() {
            return Err(SysError::NoMemory);
        }
    }
}

/// 올린 프로그램에 대해 스택(보조 벡터)에 적어 줄 것들
struct Elf {
    entry: u64,
    /// 메모리에 올라간 프로그램 헤더 표의 주소, 칸 크기, 칸 수 (AT_PHDR, AT_PHENT, AT_PHNUM)
    phdr: u64,
    phent: u64,
    phnum: u64,
    /// 올린 페이지 수
    pages: usize,
    /// 프로그램 끝 다음 페이지 (리눅스식 brk 힙이 여기서 시작해요)
    brk_start: u64,
    /// (26단계) PT_INTERP에 적힌 동적 로더 경로 (정적 프로그램이면 None)
    interp: Option<String>,
    /// (26단계) 동적 로더를 올린 곳(AT_BASE)과 그 진입점. 동적 로더가 없으면 0이에요.
    interp_base: u64,
    interp_entry: u64,
}

impl Elf {
    /// 처음 실행할 곳: 동적 로더가 있으면 로더, 없으면 프로그램 자신
    fn start(&self) -> u64 {
        if self.interp_entry != 0 { self.interp_entry } else { self.entry }
    }
}

/// ELF 파일을 주소 공간 l4에 올려요.
/// 파일은 사용자가 만든 것일 수도 있으니 모든 숫자를 의심하고 확인해요.
///
/// (11단계) 두 종류를 받아요.
///   ET_EXEC: 정해진 주소에 올려야 하는 보통의 실행 파일. 우리 OS 프로그램(0x80_0000_0000)과
///            `musl-gcc -static`으로 만든 리눅스 프로그램(0x400000)이 이거예요.
///   ET_DYN:  어디에 올려도 되는 위치 독립 실행 파일(`-static-pie`, Rust의 linux-musl 기본값).
///            PIE_BASE에 올리고 모든 주소에 PIE_BASE를 더해요. 주소를 고쳐 쓰는(재배치) 일은
///            프로그램이 시작하자마자 스스로 해요(musl의 rcrt1.o). 커널은 AT_PHDR만 정확히 알려 주면 돼요.
/// (26단계) 동적 링크 프로그램(PT_INTERP, "공유 라이브러리를 불러 줄 프로그램"이 따로 있는 것)은
///            로더 경로를 Elf.interp에 담아 돌려줘요. 로더를 올리는 일은 build()가 해요.
/// dyn_base: ET_DYN 파일을 올릴 곳 (프로그램은 PIE_BASE, 동적 로더는 INTERP_BASE 근처)
fn load_elf(l4: u64, elf: &[u8], path: &str, dyn_base: u64, room: &mut Room) -> Result<Elf, SysError> {
    // ELF 헤더: 0x7f 'E' 'L' 'F', 64비트(2), 리틀 엔디언(1), 실행 파일(2) 또는 위치 독립(3), x86_64(0x3e)
    if elf.get(0..4) != Some(b"\x7fELF") || elf.get(4) != Some(&2) || elf.get(5) != Some(&1) {
        return Err(SysError::BadExec);
    }
    let kind = read_u16(elf, 16)?;
    if (kind != ET_EXEC && kind != ET_DYN) || read_u16(elf, 18)? != 0x3e {
        return Err(SysError::BadExec);
    }
    let bias = if kind == ET_DYN { dyn_base } else { 0 };
    let entry = read_u64(elf, 24)?.checked_add(bias).ok_or(SysError::BadExec)?;
    let ph_offset = read_u64(elf, 32)? as usize;
    let ph_size = read_u16(elf, 54)? as usize;
    let ph_count = read_u16(elf, 56)? as usize;
    if !(USER_START..USER_STACK_GUARD).contains(&entry) || ph_size < 56 || ph_count > 64 || ph_offset > elf.len() {
        return Err(SysError::BadExec);
    }

    let mut pages = 0;
    let mut highest = 0;
    let mut phdr = None;
    let mut interp = None;
    for i in 0..ph_count {
        let ph = ph_offset.checked_add(i * ph_size).ok_or(SysError::BadExec)?;
        let kind = read_u32(elf, ph)?;
        if elf.len() - ph < 56 {
            return Err(SysError::BadExec); // (48단계) 항목이 파일 밖으로 나가요.
        }
        if kind == PT_INTERP {
            // (26단계) 로더 경로: 파일 안의 글자(끝에 NUL). 절대 경로만 받아요.
            let offset = read_u64(elf, ph + 8)? as usize;
            let size = read_u64(elf, ph + 32)? as usize;
            if size < 2 || size > 256 {
                return Err(SysError::BadExec);
            }
            let bytes = bytes_at(elf, offset, size)?;
            let text = core::str::from_utf8(bytes.split(|&b| b == 0).next().unwrap_or(b"")).map_err(|_| SysError::BadExec)?;
            if !text.starts_with('/') {
                return Err(SysError::BadExec);
            }
            let _ = path;
            interp = Some(String::from(text));
            continue;
        }
        if kind == PT_PHDR {
            phdr = Some(read_u64(elf, ph + 16)?.wrapping_add(bias));
        }
        if kind != PT_LOAD {
            continue; // LOAD가 아닌 항목(스택 설정 정보 등)은 건너뛰어요.
        }
        let flags = read_u32(elf, ph + 4)?;
        let offset = read_u64(elf, ph + 8)? as usize;
        let vaddr = read_u64(elf, ph + 16)?.checked_add(bias).ok_or(SysError::BadExec)?;
        let filesz = read_u64(elf, ph + 32)?;
        let memsz = read_u64(elf, ph + 40)?;
        let end = vaddr.checked_add(memsz).ok_or(SysError::BadExec)?;
        // 사용자 공간 밖(특히 커널 쪽)에 올려 달라는 파일은 거절해요.
        // (11단계) mmap 영역과 겹쳐도 안 돼요.
        if vaddr < USER_START || end > vm::MMAP_BASE || filesz > memsz {
            return Err(SysError::BadExec);
        }
        let file_bytes = bytes_at(elf, offset, filesz as usize)?;
        // 프로그램 헤더 표가 이 구역 안에 들어 있으면, 메모리에서 그 주소를 알 수 있어요(AT_PHDR).
        if phdr.is_none() && offset <= ph_offset && ph_offset < offset + filesz as usize {
            phdr = Some(vaddr + (ph_offset - offset) as u64);
        }
        highest = highest.max(end);

        // 페이지 권한: 항상 USER. 쓰기 가능한 구역만 WRITABLE, 실행할 구역이 아니면 NO_EXECUTE.
        // (14단계) W^X: 쓰기와 실행이 함께 켜진 구역은 받지 않아요(코드를 고쳐 쓰는 공격을 막아요).
        if flags & PF_W != 0 && flags & PF_X != 0 {
            crate::serial_println!("[exec] W^X: 쓰기와 실행이 함께 켜진 구역이 있어서 실행을 거절해요 ({:#x})", vaddr);
            return Err(SysError::BadExec);
        }
        let mut page_flags = USER;
        if flags & PF_W != 0 {
            page_flags |= WRITABLE;
        }
        if flags & PF_X == 0 {
            page_flags |= NO_EXECUTE;
        }

        let mut page = vaddr & !(PAGE_SIZE - 1);
        while page < end {
            // 이 페이지의 프레임: 이미 매핑돼 있으면(앞 구역과 한 페이지를 나눠 쓰면) 그걸 써요.
            // (11단계) 그때 권한은 두 구역의 것을 합쳐요(한쪽이 쓰기면 쓰기 가능, 한쪽이 실행이면 실행 가능).
            // C 프로그램은 "읽기만" 구역과 "읽고 쓰기" 구역이 한 페이지를 나눠 쓰는 일이 흔해요.
            let frame = match memory::translate(l4, page) {
                Some(t) => {
                    let old = memory::page_flags(l4, page).unwrap_or(USER | NO_EXECUTE);
                    let merged = USER | ((old | page_flags) & WRITABLE) | (old & page_flags & NO_EXECUTE);
                    memory::protect_user(l4, page, merged);
                    t.physical & !(PAGE_SIZE - 1)
                }
                None => {
                    let frame = program_page(l4, page, page_flags, room)?;
                    pages += 1;
                    frame
                }
            };
            // 파일 내용 중 이 페이지에 들어갈 부분을 복사해요. 나머지는 이미 0이에요.
            let copy_start = page.max(vaddr);
            let copy_end = (page + PAGE_SIZE).min(vaddr + filesz);
            if copy_start < copy_end {
                let src = &file_bytes[(copy_start - vaddr) as usize..(copy_end - vaddr) as usize];
                let dst = memory::phys_to_virt(frame) + (copy_start - page);
                unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), dst as *mut u8, src.len()) };
            }
            page += PAGE_SIZE;
        }
    }
    if pages == 0 {
        return Err(SysError::BadExec);
    }
    let _ = NATIVE_START;
    Ok(Elf {
        entry,
        phdr: phdr.unwrap_or(0),
        phent: ph_size as u64,
        phnum: ph_count as u64,
        pages,
        brk_start: vm::page_up(highest),
        interp,
        interp_base: 0,
        interp_entry: 0,
    })
}

/// (26단계) 동적 링크 프로그램의 로더(ld.so)를 같은 주소 공간에 올려요.
/// 로더는 위치 독립(ET_DYN)이어야 하고, 로더가 또 로더를 부르면 거절해요(리눅스와 같아요).
/// 그다음 일(공유 라이브러리 찾기, mmap으로 올리기, 주소 고치기)은 로더가 사용자 공간에서 해요.
fn load_interp(l4: u64, main: &mut Elf, path: &str, random: bool, room: &mut Room) -> Result<(), SysError> {
    let interp = main.interp.clone().ok_or(SysError::BadExec)?;
    // (38단계) 동적 로더도 실행하는 코드예요.
    crate::policy::check_exec(&interp, None)?;
    let data = match crate::signed::read_exec(&interp, "interp") {
        Ok(d) => d,
        Err(SysError::NoMemory) => return Err(SysError::NoMemory),
        Err(SysError::Access) => return Err(SysError::Access),
        Err(e) => {
            // 화면과 시리얼 둘 다에 알려요(셸의 "not found"만으로는 무엇이 없는지 알 수 없으니까요).
            let text = alloc::format!("{}: dynamically linked, but its loader {} is missing\n", path, interp);
            crate::console::console_write(text.as_bytes());
            return Err(e);
        }
    };
    if read_u16(&data, 16)? != ET_DYN {
        return Err(SysError::BadExec);
    }
    let base = INTERP_BASE + if random { crate::security::random_pages(8192) } else { 0 };
    let loaded = load_elf(l4, &data, &interp, base, room)?;
    if loaded.interp.is_some() {
        return Err(SysError::BadExec);
    }
    main.interp_base = base;
    main.interp_entry = loaded.entry;
    main.pages += loaded.pages;
    Ok(())
}

// ---------------------------------------------------------------------------
// 처음 스택 꾸미기
// ---------------------------------------------------------------------------

/// 보조 벡터(auxv)의 종류 번호. 커널이 프로그램에게 "너는 이런 곳에 올라가 있어"를 알려 주는 표예요.
const AT_NULL: u64 = 0;
const AT_PHDR: u64 = 3;
const AT_PHENT: u64 = 4;
const AT_PHNUM: u64 = 5;
const AT_PAGESZ: u64 = 6;
const AT_BASE: u64 = 7;
const AT_FLAGS: u64 = 8;
const AT_ENTRY: u64 = 9;
const AT_UID: u64 = 11;
const AT_EUID: u64 = 12;
const AT_GID: u64 = 13;
const AT_EGID: u64 = 14;
const AT_HWCAP: u64 = 16;
const AT_CLKTCK: u64 = 17;
const AT_SECURE: u64 = 23;
const AT_RANDOM: u64 = 25;
const AT_EXECFN: u64 = 31;

/// 사용자 스택을 매핑하고 프로그램에게 줄 것을 꼭대기에 놓아요. (처음 rsp, 인자 한 줄의 주소, 붙인 페이지 수)를 돌려줘요.
///
/// (11단계) 리눅스(System V x86_64 ABI)가 정한 모양이에요. 높은 주소가 위.
///
///   USER_STACK_TOP  --------
///                   글자들: 인자 한 줄(우리 OS 프로그램용), argv 문자열, envp 문자열, 실행 파일 경로
///                   무작위 16바이트 (AT_RANDOM: C 라이브러리가 스택 보호 값을 만들 때 써요)
///                   (16바이트 정렬)
///                   보조 벡터: (종류, 값) 쌍들 ... (AT_NULL, 0)
///                   envp[0] ... envp[n-1], NULL
///                   argv[0] ... argv[argc-1], NULL
///   rsp ->          argc                       <- rsp가 16의 배수인 곳
///
/// C 프로그램의 _start는 rsp에서 argc를 읽고, 그 위의 배열들을 따라가요.
/// 우리 OS 프로그램(ulib)은 10단계까지처럼 rdi = 인자 한 줄의 주소, rsi = 길이를 받아요.
/// 둘 다 같은 스택을 받아서, 커널은 어느 쪽 프로그램인지 구별할 필요가 없어요.
fn setup_stack(l4: u64, args: &Args, path: &str, elf: &Elf, cred: &crate::vfs::Cred, aslr: bool, room: &mut Room) -> Result<(u64, u64, usize, Vec<u8>), SysError> {
    let total: usize = args.argv.iter().chain(args.envp.iter()).map(|a| a.len() + 1 + 8).sum::<usize>() + args.line.len() + path.len();
    if total > MAX_ARG_BYTES || args.argv.is_empty() {
        return Err(SysError::TooBig);
    }
    // 커널 힙에 스택 꼭대기 모양을 먼저 만들고, 마지막에 한꺼번에 사용자 페이지로 복사해요.
    // 위쪽(글자들)은 높은 주소부터 아래로 쌓아요.
    let mut strings: Vec<u8> = Vec::new(); // 거꾸로 쌓지 않고, 크기를 먼저 정한 뒤 앞에서부터 채워요.
    let mut place = |bytes: &[u8], nul: bool| -> usize {
        let at = strings.len();
        strings.extend_from_slice(bytes);
        if nul {
            strings.push(0);
        }
        at
    };
    let line_at = place(&args.line, true);
    let argv_at: Vec<usize> = args.argv.iter().map(|a| place(a, true)).collect();
    let envp_at: Vec<usize> = args.envp.iter().map(|e| place(e, true)).collect();
    let execfn_at = place(path.as_bytes(), true);
    let mut random = [0u8; 16];
    crate::random::fill(&mut random);
    let random_at = place(&random, false);

    // (14단계) ASLR: 스택 꼭대기를 0~1 MiB 무작위로 내려요(16바이트 단위).
    let strings_base = (USER_STACK_TOP - if aslr { crate::security::random_stack_offset() } else { 0 } - strings.len() as u64) & !0xf;
    let addr = |at: usize| strings_base + at as u64;

    let mut words: Vec<u64> = Vec::new();
    words.push(args.argv.len() as u64);
    words.extend(argv_at.iter().map(|&a| addr(a)));
    words.push(0);
    words.extend(envp_at.iter().map(|&a| addr(a)));
    words.push(0);
    let hwcap = unsafe { core::arch::x86_64::__cpuid(1).edx } as u64;
    // (26단계) AT_SECURE: setuid/setgid로 권한이 바뀐 프로그램이면 1. 그러면 C 라이브러리와 동적 로더가
    // LD_PRELOAD, LD_LIBRARY_PATH 같은 환경 변수를 믿지 않아요(사용자가 root 프로그램에 자기 라이브러리를 끼우지 못하게).
    let secure = (cred.euid != cred.uid || cred.egid != cred.gid) as u64;
    let auxv_from = words.len();
    for (k, v) in [
        (AT_PHDR, elf.phdr), (AT_PHENT, elf.phent), (AT_PHNUM, elf.phnum),
        (AT_PAGESZ, PAGE_SIZE), (AT_BASE, elf.interp_base), (AT_FLAGS, 0), (AT_ENTRY, elf.entry),
        (AT_UID, cred.uid as u64), (AT_EUID, cred.euid as u64), (AT_GID, cred.gid as u64), (AT_EGID, cred.egid as u64),
        (AT_HWCAP, hwcap), (AT_CLKTCK, crate::pic::TIMER_HZ as u64), (AT_SECURE, secure),
        (AT_RANDOM, addr(random_at)), (AT_EXECFN, addr(execfn_at)), (AT_NULL, 0),
    ] {
        words.push(k);
        words.push(v);
    }
    let auxv = words[auxv_from..].iter().flat_map(|w| w.to_le_bytes()).collect();
    // rsp(argc 자리)가 16의 배수가 되게 해요.
    let mut sp = strings_base - words.len() as u64 * 8;
    if sp % 16 != 0 {
        sp -= 8;
        words.push(0); // 맨 위에 빈칸 하나 (보조 벡터 뒤라 아무도 안 봐요)
    }
    let sp_end = sp + words.len() as u64 * 8;
    let _ = sp_end;

    // 꼭대기부터 sp까지 덮는 페이지를 지금 붙여요. 나머지 스택은 쓸 때 붙어요(vm.rs).
    let first_page = sp & !(PAGE_SIZE - 1);
    let mut page = first_page;
    let mut pages = 0;
    while page < USER_STACK_TOP {
        program_page(l4, page, USER | WRITABLE | NO_EXECUTE, room)?;
        pages += 1;
        page += PAGE_SIZE;
    }
    // 새 주소 공간은 아직 CR3에 없으니, 페이지마다 물리 메모리 매핑으로 찾아 써요.
    copy_to_user_space(l4, strings_base, &strings)?;
    let mut word_bytes = Vec::with_capacity(words.len() * 8);
    for w in &words {
        word_bytes.extend_from_slice(&w.to_le_bytes());
    }
    copy_to_user_space(l4, sp, &word_bytes)?;
    Ok((sp, addr(line_at), pages, auxv))
}

/// 아직 CR3에 올리지 않은 주소 공간 l4의 address에 bytes를 써요(페이지 경계를 넘어도 돼요).
fn copy_to_user_space(l4: u64, address: u64, bytes: &[u8]) -> Result<(), SysError> {
    let mut done = 0;
    while done < bytes.len() {
        let at = address + done as u64;
        let t = memory::translate(l4, at).ok_or(SysError::Fault)?;
        let room = (PAGE_SIZE - (at & (PAGE_SIZE - 1))) as usize;
        let n = room.min(bytes.len() - done);
        unsafe { core::ptr::copy_nonoverlapping(bytes[done..].as_ptr(), memory::phys_to_virt(t.physical) as *mut u8, n) };
        done += n;
    }
    Ok(())
}
