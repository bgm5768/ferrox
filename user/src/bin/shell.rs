//! 사용자 공간 셸. 3단계에서는 커널 안에 있던 셸이 이제는 보통 프로그램이에요.
//!
//! 링 3에서 돌아서 하드웨어도, 커널 메모리도 건드릴 수 없어요. 키보드에서 한 줄 받기,
//! 화면에 쓰기, 파일 열기, 프로그램 띄우기를 모두 시스템 호출로 커널에 부탁해요.
//!
//! 8단계부터는 진짜 유닉스 셸처럼 fork + exec로 프로그램을 띄워요:
//!
//! ```text
//!   ls /bin | grep e > /tmp/e.txt &
//!   ───┬───   ───┬──   ─────┬─────  ┬
//!   1단계       2단계    출력 바꾸기   뒤에서 돌리기
//! ```
//!
//! 1. 줄을 `|`로 잘라 단계(stage)들로 나누고, 각 단계에서 `<`, `>`, `>>`를 떼어 내요.
//! 2. 단계 사이마다 pipe()로 파이프를 하나씩 만들어요.
//! 3. 단계마다 fork()해요. 자식은
//!      - setpgid로 작업 그룹(파이프라인 전체가 한 그룹)에 들어가고,
//!      - dup2로 0번(입력)을 앞 파이프의 읽는 쪽에, 1번(출력)을 뒤 파이프의 쓰는 쪽에 붙이고,
//!      - 파이프 원래 번호들은 닫고(안 닫으면 EOF가 오지 않아요!),
//!      - exec("/bin/이름")으로 자기를 그 프로그램으로 바꿔요.
//! 4. 셸은 자기 쪽 파이프 번호를 모두 닫고, 그룹을 앞쪽(foreground)으로 정한 뒤 waitpid로 기다려요.
//!    `&`가 있으면 기다리지 않고 작업 목록(jobs)에 적어 두었다가, 프롬프트를 찍기 전마다
//!    waitpid(-1, WNOHANG)로 끝난 자식을 거둬요(좀비 정리).
//!
//! 셸 안에서 바로 하는 명령(내장 명령): help, cd, pwd, echo, mkdir, rm, ps, kill, sleep,
//! mem, clear, exit, run, df, sync, format, shutdown, ifconfig, dhcp, arp, lspci, netstat,
//! 그리고 8단계의 jobs, wait. 내장 명령도 파이프에 넣을 수 있어요(`ps | grep shell`):
//! 그때는 fork한 자식 셸이 그 명령을 하고 끝나요.

#![no_std]
#![no_main]

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use ulib::{color, eprintln, print, println, Ipv4, MacFmt, ProcInfo, StrBuf};

ulib::entry!(main);

/// 파이프라인 한 줄에 단계는 최대 몇 개까지
const MAX_STAGES: usize = 8;
/// 동시에 기억하는 뒤쪽 작업 수
const MAX_JOBS: usize = 8;

/// (11단계) `sh -c "명령"`으로 불렸는지. C 프로그램의 system()과 popen()이 이렇게 불러요.
/// 그때는 명령 한 줄만 실행하고 끝나요. 프로세스 그룹과 키보드 주인은 건드리지 않아요(부른 프로그램의 것이니까요).
static NESTED: AtomicBool = AtomicBool::new(false);
/// (11단계) 마지막으로 앞쪽에서 실행한 명령의 종료 코드 (`sh -c`가 그대로 돌려줘요)
static LAST_CODE: AtomicI64 = AtomicI64::new(0);

fn main(args: &str) -> i64 {
    if let Some(command) = args.trim_start().strip_prefix("-c") {
        NESTED.store(true, Ordering::Relaxed);
        let command = command.trim();
        // 따옴표로 한 번 감싸 넘겨 오면 벗겨요: sh -c "ls /bin"
        let command = command
            .strip_prefix('"').and_then(|c| c.strip_suffix('"'))
            .or_else(|| command.strip_prefix('\'').and_then(|c| c.strip_suffix('\'')))
            .unwrap_or(command);
        let mut shell = Shell { jobs: [const { None }; MAX_JOBS] };
        if command.is_empty() {
            return 0;
        }
        if let Some(code) = shell.run_line(command) {
            return code;
        }
        ulib::flush();
        return LAST_CODE.load(Ordering::Relaxed);
    }
    // 셸은 자기만의 그룹을 갖고, 키보드의 주인(foreground)이 돼요.
    // Ctrl+C는 앞쪽 그룹 전체에 가는데, 셸 자신은 무시해요(셸이 죽으면 곤란하니까).
    let _ = ulib::setpgid(0, 0);
    ulib::set_foreground(ulib::getpid());
    ulib::ignore_sigint(true);
    println!(
        "{}my_os shell{} (pid {}, running in ring 3). Type {}help{} for commands.",
        color::YELLOW,
        color::RESET,
        ulib::getpid(),
        color::WHITE,
        color::RESET
    );
    let mut shell = Shell { jobs: [const { None }; MAX_JOBS] };
    let mut line = [0u8; 160];
    loop {
        shell.reap(false);
        let mut cwd_buf = [0u8; 128];
        print!("{}my_os{}:{}{}{}$ ", color::GREEN, color::RESET, color::CYAN, ulib::getcwd(&mut cwd_buf), color::RESET);
        ulib::flush();
        let n = match ulib::read(0, &mut line) {
            Ok(n) => n,
            Err(e) => {
                println!("read failed: {}", e);
                return 1;
            }
        };
        if n == 0 {
            // 빈 줄에서 Ctrl+D: 유닉스 셸처럼 끝내지 않고 알려만 줘요(실수로 셸을 잃지 않게).
            println!("(Ctrl+D: type exit to leave the shell)");
            continue;
        }
        let text = core::str::from_utf8(&line[..n]).unwrap_or("").trim();
        if text.is_empty() {
            continue;
        }
        if let Some(code) = shell.run_line(text) {
            return code; // exit 명령
        }
    }
}

// ---------------------------------------------------------------------------
// 줄 나누기: 단계, 리다이렉션, &
// ---------------------------------------------------------------------------

/// 파이프라인의 한 단계: 명령과 인자, 그리고 입력/출력 바꾸기
struct Stage<'a> {
    command: &'a str,
    args: StrBuf<128>,
    input: Option<&'a str>,
    output: Option<(&'a str, bool)>, // (파일, 이어 쓰기?)
}

/// "ls /bin > out.txt" 같은 한 단계를 나눠요. 잘못되면 Err(설명).
fn parse_stage(text: &str) -> Result<Stage<'_>, &'static str> {
    let mut stage = Stage { command: "", args: StrBuf::new(), input: None, output: None };
    let mut rest = text.trim();
    while !rest.is_empty() {
        // 다음 조각: 연산자(<, >, >>)이거나 공백까지의 단어
        let (op, after) = if let Some(r) = rest.strip_prefix(">>") {
            (Some(">>"), r)
        } else if let Some(r) = rest.strip_prefix('>') {
            (Some(">"), r)
        } else if let Some(r) = rest.strip_prefix('<') {
            (Some("<"), r)
        } else {
            (None, rest)
        };
        if let Some(op) = op {
            // 연산자 다음 단어가 파일 이름이에요(붙여 써도 돼요: >out.txt).
            let after = after.trim_start();
            let end = after.find(|c: char| c.is_whitespace() || c == '<' || c == '>').unwrap_or(after.len());
            let file = &after[..end];
            if file.is_empty() {
                return Err("missing file name after < or >");
            }
            match op {
                "<" => stage.input = Some(file),
                ">>" => stage.output = Some((file, true)),
                _ => stage.output = Some((file, false)),
            }
            rest = after[end..].trim_start();
            continue;
        }
        let end = rest.find(|c: char| c.is_whitespace() || c == '<' || c == '>').unwrap_or(rest.len());
        let word = &rest[..end];
        if stage.command.is_empty() {
            stage.command = word;
        } else {
            if !stage.args.as_str().is_empty() {
                let _ = stage.args.write_str(" ");
            }
            let _ = stage.args.write_str(word);
        }
        rest = rest[end..].trim_start();
    }
    if stage.command.is_empty() {
        return Err("empty command");
    }
    Ok(stage)
}

// ---------------------------------------------------------------------------
// 셸 상태: 뒤쪽 작업 목록
// ---------------------------------------------------------------------------

/// `&`로 띄운 작업 하나(파이프라인 하나 = 프로세스 그룹 하나)
struct Job {
    pgid: u64,
    pids: [u64; MAX_STAGES],
    count: usize,
    /// 아직 안 끝난 프로세스 수
    left: usize,
    /// 마지막 단계의 종료 코드
    last_code: i64,
    text: StrBuf<64>,
}

struct Shell {
    jobs: [Option<Job>; MAX_JOBS],
}

impl Shell {
    /// 한 줄을 실행해요. exit 명령이면 Some(종료 코드).
    fn run_line(&mut self, text: &str) -> Option<i64> {
        // 끝의 &: 뒤에서 돌리기
        let (text, background) = match text.strip_suffix('&') {
            Some(t) => (t.trim_end(), true),
            None => (text, false),
        };
        // | 로 단계 나누기
        let mut stages: [Option<Stage>; MAX_STAGES] = [const { None }; MAX_STAGES];
        let mut count = 0;
        for part in text.split('|') {
            if count == MAX_STAGES {
                println!("too many | (at most {} commands in a pipeline)", MAX_STAGES);
                return None;
            }
            match parse_stage(part) {
                Ok(stage) => stages[count] = Some(stage),
                Err(why) => {
                    println!("syntax error: {}", why);
                    return None;
                }
            }
            count += 1;
        }
        let stages = &stages[..count];

        // 내장 명령 하나뿐이고 앞에서 돈다면: fork하지 않고 셸 안에서 해요.
        // (cd나 exit는 셸 자신을 바꿔야 하니 꼭 여기서 해야 해요.)
        let first = stages[0].as_ref().unwrap();
        if count == 1 && !background && is_builtin(first.command) {
            return self.builtin_here(first);
        }
        self.run_pipeline(stages, text, background);
        None
    }

    /// 내장 명령을 셸 안에서 실행해요. 리다이렉션이 있으면 잠시 0번/1번을 바꿨다가 되돌려요.
    /// (`echo hello > /disk/a.txt`, `ps > /tmp/ps.txt`)
    fn builtin_here(&mut self, stage: &Stage) -> Option<i64> {
        // 원래 키보드(0번)와 화면(1번)을 dup으로 복사해 두었다가 끝나면 dup2로 되돌려요.
        let saved_in = stage.input.and_then(|_| ulib::dup(0).ok());
        let saved_out = stage.output.and_then(|_| ulib::dup(1).ok());
        let mut ok = true;
        if let Some(file) = stage.input {
            ok &= redirect(file, 0, 0).is_ok();
        }
        if let Some((file, append)) = stage.output {
            ok &= redirect(file, if append { ulib::O_APPEND } else { ulib::O_TRUNCATE }, 1).is_ok();
        }
        let result = if ok { builtin(self, stage.command, stage.args.as_str()) } else { None };
        ulib::flush();
        if let Some(fd) = saved_in {
            let _ = ulib::dup2(fd, 0);
            let _ = ulib::close(fd);
        }
        if let Some(fd) = saved_out {
            let _ = ulib::dup2(fd, 1); // 여기서 파일의 마지막 참조가 사라져 닫혀요.
            let _ = ulib::close(fd);
        }
        result
    }

    /// 파이프라인(또는 프로그램 하나)을 fork + exec로 띄워요.
    fn run_pipeline(&mut self, stages: &[Option<Stage>], text: &str, background: bool) {
        let count = stages.len();
        let mut pids = [0u64; MAX_STAGES];
        let mut started = 0;
        let mut pgid = 0u64;
        // 앞 단계가 써 줄 파이프의 읽는 쪽(첫 단계에는 없음)
        let mut prev_read: Option<u64> = None;

        for (i, stage) in stages.iter().enumerate() {
            let stage = stage.as_ref().unwrap();
            let last = i + 1 == count;
            // 다음 단계로 가는 파이프
            let next = if last {
                None
            } else {
                match ulib::pipe() {
                    Ok(p) => Some(p),
                    Err(e) => {
                        println!("pipe: {}", e);
                        break;
                    }
                }
            };
            let pid = match ulib::fork() {
                Ok(pid) => pid,
                Err(e) => {
                    println!("fork: {}", e);
                    if let Some((r, w)) = next {
                        let _ = ulib::close(r);
                        let _ = ulib::close(w);
                    }
                    break;
                }
            };
            if pid == 0 {
                // ---- 자식: 연결을 마치고 프로그램이 돼요. 돌아오지 않아요. ----
                child_stage(stage, pgid, prev_read, next);
            }
            // ---- 셸(부모) ----
            if pgid == 0 {
                pgid = pid; // 첫 프로세스의 번호가 그룹 번호가 돼요.
            }
            // 자식도 스스로 하지만, 누가 먼저 돌지 모르니 셸도 해 둬요(경쟁 없애기).
            if !NESTED.load(Ordering::Relaxed) {
                let _ = ulib::setpgid(pid, pgid);
            }
            pids[started] = pid;
            started += 1;
            // 셸이 들고 있던 파이프 끝은 이제 필요 없어요. 꼭 닫아야 해요:
            // 쓰는 쪽을 셸이 계속 들고 있으면, 읽는 쪽은 영원히 EOF를 못 받아요.
            if let Some(r) = prev_read.take() {
                let _ = ulib::close(r);
            }
            if let Some((r, w)) = next {
                let _ = ulib::close(w);
                prev_read = Some(r);
            }
        }
        if let Some(r) = prev_read {
            let _ = ulib::close(r);
        }
        if started == 0 {
            return;
        }

        if background {
            let mut job = Job { pgid, pids: [0; MAX_STAGES], count: started, left: started, last_code: 0, text: StrBuf::new() };
            job.pids[..started].copy_from_slice(&pids[..started]);
            let _ = job.text.write_str(&text[..text.len().min(60)]);
            match self.jobs.iter_mut().position(|j| j.is_none()) {
                Some(slot) => {
                    println!("[{}] {}", pgid, job.text.as_str());
                    self.jobs[slot] = Some(job);
                }
                None => println!("[{}] started (job list is full, it will not be reported)", pgid),
            }
            return;
        }

        // 앞쪽 작업: 키보드와 Ctrl+C를 이 그룹에게 넘기고 다 끝날 때까지 기다려요.
        let nested = NESTED.load(Ordering::Relaxed);
        if !nested {
            ulib::set_foreground(pgid);
        }
        let mut last_code = 0;
        for (i, &pid) in pids[..started].iter().enumerate() {
            match ulib::waitpid(pid as i64, false) {
                Ok(Some((_, code))) => {
                    if i + 1 == started {
                        last_code = code;
                    }
                }
                Ok(None) => {}
                Err(e) => println!("wait: {}", e),
            }
        }
        LAST_CODE.store(last_code, Ordering::Relaxed);
        if nested {
            return;
        }
        ulib::set_foreground(ulib::getpid());
        if last_code != 0 && started == count {
            let name = stages[count - 1].as_ref().unwrap().command;
            println!("{}({} exited with code {}{}){}", color::GRAY, name, last_code, code_meaning(last_code), color::RESET);
        }
    }

    /// 끝난 자식들을 거둬요(좀비 정리). block이면 뒤쪽 작업이 다 끝날 때까지 기다려요.
    fn reap(&mut self, block: bool) {
        loop {
            let (pid, code) = match ulib::waitpid(-1, !block) {
                Ok(Some(done)) => done,
                Ok(None) | Err(_) => return, // 끝난 자식이 아직 없거나, 자식이 하나도 없어요.
            };
            for slot in self.jobs.iter_mut() {
                let Some(job) = slot else { continue };
                let Some(i) = job.pids[..job.count].iter().position(|&p| p == pid) else { continue };
                job.left -= 1;
                if i + 1 == job.count {
                    job.last_code = code;
                }
                if job.left == 0 {
                    if job.last_code == 0 {
                        println!("[{}] done      {}", job.pgid, job.text.as_str());
                    } else {
                        println!("[{}] exit {}{}  {}", job.pgid, job.last_code, code_meaning(job.last_code), job.text.as_str());
                    }
                    *slot = None;
                }
            }
        }
    }

    fn jobs(&self) {
        let mut any = false;
        for job in self.jobs.iter().flatten() {
            any = true;
            print!("[{}] running   {}  (pids", job.pgid, job.text.as_str());
            for &pid in &job.pids[..job.count] {
                print!(" {}", pid);
            }
            println!(", {} still running)", job.left);
        }
        if !any {
            println!("(no background jobs)");
        }
    }
}

/// 종료 코드에 붙일 짧은 설명
fn code_meaning(code: i64) -> &'static str {
    match code {
        -2 => ", Ctrl+C",
        -9 => ", killed",
        -11 => ", crashed",
        -13 => ", broken pipe",
        -15 => ", terminated",
        127 => ", not found",
        _ => "",
    }
}

/// 파일을 열어서 target 번호(0 또는 1)에 붙여요. 실패하면 오류를 표준 오류에 찍어요.
fn redirect(file: &str, mode: u64, target: u64) -> Result<(), ()> {
    let flags = if target == 0 { ulib::O_READ } else { ulib::O_WRITE | ulib::O_CREATE | mode };
    let fd = match ulib::open(file, flags) {
        Ok(fd) => fd,
        Err(e) => {
            eprintln!("{}: {}", file, e);
            return Err(());
        }
    };
    let result = ulib::dup2(fd, target);
    let _ = ulib::close(fd);
    match result {
        Ok(_) => Ok(()),
        Err(e) => {
            eprintln!("dup2: {}", e);
            Err(())
        }
    }
}

/// fork한 자식이 할 일: 그룹에 들어가고, 입출력을 잇고, 프로그램이 돼요. 돌아오지 않아요.
fn child_stage(stage: &Stage, pgid: u64, prev_read: Option<u64>, next: Option<(u64, u64)>) -> ! {
    if !NESTED.load(Ordering::Relaxed) {
        let _ = ulib::setpgid(0, pgid); // pgid 0 = 내가 첫 단계라서 내 번호로 새 그룹
    }
    ulib::ignore_sigint(false); // 셸은 Ctrl+C를 무시하지만 자식은 받아야 해요.
    if let Some(r) = prev_read {
        let _ = ulib::dup2(r, 0); // 0번 = 앞 단계에서 오는 파이프
        let _ = ulib::close(r);
    }
    if let Some((r, w)) = next {
        let _ = ulib::dup2(w, 1); // 1번 = 다음 단계로 가는 파이프
        let _ = ulib::close(w);
        let _ = ulib::close(r); // 읽는 쪽은 다음 단계 것이에요. 들고 있으면 깨진 파이프를 못 알아채요.
    }
    // 파일 리다이렉션은 파이프보다 나중에: `ls > a | wc`면 ls의 출력은 파일로 가요(bash와 같아요).
    if let Some(file) = stage.input {
        if redirect(file, 0, 0).is_err() {
            ulib::exit(1);
        }
    }
    if let Some((file, append)) = stage.output {
        if redirect(file, if append { ulib::O_APPEND } else { ulib::O_TRUNCATE }, 1).is_err() {
            ulib::exit(1);
        }
    }
    if is_builtin(stage.command) {
        // 내장 명령은 이 자식 셸 안에서 하고 끝내요(ps | grep shell 같은 경우).
        let mut shell = Shell { jobs: [const { None }; MAX_JOBS] };
        let code = builtin(&mut shell, stage.command, stage.args.as_str()).unwrap_or(0);
        ulib::flush();
        ulib::exit(code);
    }
    let name = if stage.command == "run" { ulib::split_first_word(stage.args.as_str()).0 } else { stage.command };
    let args = if stage.command == "run" { ulib::split_first_word(stage.args.as_str()).1 } else { stage.args.as_str() };
    let mut path = StrBuf::<64>::new();
    if name.contains('/') {
        let _ = path.write_str(name);
    } else {
        let _ = write!(path, "/bin/{}", name);
    }
    // 성공하면 여기서 이 프로세스는 그 프로그램이 되고, 아래 줄은 영영 실행되지 않아요.
    let mut error = ulib::exec(path.as_str(), args);
    // (9단계) 찾는 길(PATH): /bin에 없으면 /disk/bin을 봐요. pkg로 설치한 프로그램이 거기 있어요.
    // 순서가 중요해요. /bin이 먼저라서, 패키지가 ls 같은 기본 프로그램을 가로챌 수 없어요.
    if error == ulib::Error::NOT_FOUND && !name.contains('/') {
        path.clear();
        let _ = write!(path, "{}/{}", DISK_BIN, name);
        error = ulib::exec(path.as_str(), args);
    }
    if error == ulib::Error::NOT_FOUND {
        eprintln!("{}: command not found (type help)", name);
    } else {
        eprintln!("{}: {}", name, error);
    }
    ulib::exit(127)
}

// ---------------------------------------------------------------------------
// 내장 명령
// ---------------------------------------------------------------------------

/// (9단계) 패키지로 설치한 프로그램이 사는 곳. /bin 다음으로 여기서 찾아요.
const DISK_BIN: &str = "/disk/bin";

const BUILTINS: &[&str] = &[
    "help", "cd", "pwd", "echo", "mkdir", "rm", "ps", "kill", "sleep", "mem", "df", "sync", "format", "ifconfig", "dhcp", "arp",
    "lspci", "netstat", "shutdown", "poweroff", "clear", "exit", "jobs", "wait", "lockstat",
];

fn is_builtin(command: &str) -> bool {
    BUILTINS.contains(&command)
}

/// 내장 명령 하나. exit면 Some(종료 코드).
fn builtin(shell: &mut Shell, command: &str, rest: &str) -> Option<i64> {
    match command {
        "help" => help(),
        "cd" => {
            let target = if rest.is_empty() { "/" } else { rest };
            if let Err(e) = ulib::chdir(target) {
                println!("cd: {}: {}", target, e);
            }
        }
        "pwd" => {
            let mut buf = [0u8; 128];
            println!("{}", ulib::getcwd(&mut buf));
        }
        "echo" => println!("{}", rest),
        "mkdir" => report("mkdir", rest, ulib::mkdir(rest)),
        "rm" => report("rm", rest, ulib::remove(rest)),
        "ps" => ps(),
        "kill" => kill(rest),
        "sleep" => match rest.parse::<u64>() {
            Ok(secs) => ulib::sleep_ms(secs * 1000),
            Err(_) => println!("usage: sleep SECONDS"),
        },
        "mem" => mem(),
        "lockstat" => lockstat(rest),
        "df" => df(),
        "sync" => match ulib::sync() {
            Ok(()) => println!("synced: everything written so far is on the disk"),
            Err(e) => println!("sync: {}", e),
        },
        "format" => format(rest),
        "ifconfig" => ifconfig(rest),
        "dhcp" => {
            println!("asking the DHCP server for an address...");
            match ulib::dhcp() {
                Ok(ip) => println!("got {}", ip),
                Err(e) => {
                    println!("dhcp: {}", e);
                    // 주소가 없던 상태면 커널이 대비용 고정 주소를 붙여 둬요. 무엇을 쓰는지 알려 줘요.
                    if let Ok(info) = ulib::net_info() {
                        if info.how == 3 {
                            println!("using the fallback address {} (change it with ifconfig)", Ipv4::from_u32(info.ip));
                        }
                    }
                }
            }
        }
        "arp" => arp(),
        "lspci" => lspci(),
        "netstat" => netstat(),
        "shutdown" | "poweroff" => {
            println!("syncing the disk and powering off...");
            ulib::shutdown();
        }
        "clear" => print!("\x0c"),
        "exit" => return Some(rest.parse().unwrap_or(0)),
        "jobs" => shell.jobs(),
        "wait" => {
            // 뒤쪽 작업이 모두 끝날 때까지 기다려요(waitpid(-1)을 자식이 없을 때까지).
            // 셸은 Ctrl+C를 무시하므로, 끝나지 않는 작업(counter 등)은 기다리지 마세요.
            let any = shell.jobs.iter().any(|j| j.is_some());
            shell.reap(true);
            if !any {
                println!("(no background jobs)");
            }
        }
        _ => {}
    }
    ulib::flush();
    None
}

fn help() {
    println!("{}built-in:{} help cd pwd echo mkdir rm ps kill sleep mem clear exit jobs wait", color::WHITE, color::RESET);
    println!("{}pipes:{} CMD | CMD | CMD    {}redirect:{} CMD > FILE   CMD >> FILE   CMD < FILE", color::WHITE, color::RESET, color::WHITE, color::RESET);
    println!("  CMD & runs in the background (jobs lists them, wait waits for them)");
    println!("  try: ls /bin | grep e    seq 20 | sort -rn | head -n 3    forktest");
    println!("{}tools:{} grep [-v -c -i] TEXT [FILE]  wc [-l -w -c]  head [-n N]  sort [-r -n]  seq [A] B", color::WHITE, color::RESET);
    println!("  kill [-INT|-TERM|-KILL] PID     kill %PGID stops a whole job. Ctrl+C stops the foreground job");
    println!("{}disk:{} df   sync   shutdown   format yes (erases /disk)", color::WHITE, color::RESET);
    println!("  files under /disk are saved on the disk and survive a reboot. / and /tmp are RAM.");
    println!("{}network:{} ifconfig [IP MASK GW]  dhcp  arp  lspci  netstat", color::WHITE, color::RESET);
    println!("  ping IP [COUNT]   udpsend IP PORT TEXT   udpecho [PORT]   http IP PORT [PATH] [-o FILE]   nslookup NAME [SERVER]");
    println!("{}programs in /bin:{} ls [DIR], cat [FILE...], cp FROM TO, hello [ARGS], counter, bad [WHAT], forktest", color::WHITE, color::RESET);
    println!("{}packages:{} pkg update | search [WORD] | info NAME | install NAME | remove NAME | list | upgrade", color::WHITE, color::RESET);
    println!("  installed programs go to /disk/bin. the shell looks in /bin first, then /disk/bin.");
    println!("{}Linux C programs (musl):{} chello cinfo cmem cfile cproc ccrash   lua [FILE]   (lua /home/hello.lua)", color::WHITE, color::RESET);
    println!("  sh -c CMD runs one command line (C programs use it for system() and popen())");
}

/// kill [-INT|-TERM|-KILL|-2|-9|-15] PID 또는 %PGID(작업 전체)
fn kill(rest: &str) {
    let mut sig = ulib::SIGTERM;
    let mut target = None;
    for word in rest.split_whitespace() {
        match word {
            "-INT" | "-2" => sig = ulib::SIGINT,
            "-TERM" | "-15" => sig = ulib::SIGTERM,
            "-KILL" | "-9" => sig = ulib::SIGKILL,
            _ => {
                target = if let Some(group) = word.strip_prefix('%') {
                    group.parse::<i64>().ok().map(|g| -g) // 음수 = 그룹 전체
                } else {
                    word.parse::<i64>().ok().filter(|&p| p > 0)
                }
            }
        }
    }
    let Some(target) = target else {
        println!("usage: kill [-INT|-TERM|-KILL] PID   or   kill %PGID (the number jobs shows)");
        return;
    };
    match ulib::kill(target, sig) {
        Ok(0) => println!("kill: nothing was stopped (protected from Ctrl+C?)"),
        Ok(_) => {}
        Err(e) => println!("kill: {}: {}", rest, e),
    }
}

fn report(what: &str, path: &str, result: ulib::Result<()>) {
    if path.is_empty() {
        println!("usage: {} PATH", what);
    } else if let Err(e) = result {
        println!("{}: {}: {}", what, path, e);
    }
}

fn ps() {
    let mut list = [ProcInfo::EMPTY; 32];
    let n = ulib::ps(&mut list).min(list.len());
    println!("{}  PID PARENT  NAME         MODE    STATE      CPU ms  PAGES  PAGE TABLE{}", color::WHITE, color::RESET);
    for p in &list[..n] {
        println!(
            "{:5} {:6}  {:12} {:7} {:9} {:7}  {:5}  {:#x}",
            p.pid,
            p.parent,
            p.name(),
            if p.is_user != 0 { "user" } else { "kernel" },
            p.state_name(),
            p.cpu_ms,
            p.pages,
            p.page_table
        );
    }
}

fn mem() {
    let info = ulib::sysinfo();
    println!("uptime        {}.{} s", info.uptime_ms / 1000, info.uptime_ms % 1000 / 100);
    println!("kernel heap   {} / {} KiB used", info.heap_used / 1024, info.heap_size / 1024);
    println!("RAM frames    {} in use ({} KiB) of {} MiB", info.frames_used, info.frames_used * 4, info.memory_bytes / 1024 / 1024);
    println!("tasks         {}   context switches {}", info.tasks, info.switches);
    println!(
        "fork sharing  {} frames shared copy-on-write, {} copied on write, {} taken back without copying",
        info.shared_frames, info.cow_copies, info.cow_reuses
    );
    println!(
        "cpus          {} online, kernel lock waited {} times, {} TLB shootdowns, {} IPIs",
        info.cpus, info.bkl_contended, info.shootdowns, info.ipis
    );
}

/// (15단계) lockstat: 락마다 몇 번 잡혔고 몇 번 기다렸는지, 큰 커널 잠금을 어디서 기다렸는지.
/// `lockstat reset`은 숫자를 0으로, `lockstat kick on|off`는 깨울 때 놀던 CPU를 깨울지 바꿔요(실험용).
/// (18단계) `lockstat rx irq|task`, `lockstat rxcpu Q CPU`: 받은 패킷을 어디서 처리할지 바꿔요(실험용).
fn lockstat(rest: &str) {
    let mut buf = [0u8; 8192];
    match rest.trim() {
        "reset" => {
            ulib::lockstat(&mut buf, 1);
            println!("lock statistics reset");
        }
        "kick on" => { ulib::lockstat(&mut buf, 2 | 4); }
        "kick off" => { ulib::lockstat(&mut buf, 2); }
        // (16단계) 깨운 태스크를 어느 CPU에 둘지 정하는 방법을 바꿔요(실험용, 0이 기본)
        r if r.starts_with("place ") => {
            let n: u64 = r[6..].trim().parse().unwrap_or(0);
            ulib::lockstat(&mut buf, 8 | (n << 8));
        }
        // (18단계) 받은 패킷을 어디서 처리할지: irq(대기열 인터럽트 안, 기본) 또는 task(net 태스크 하나)
        "rx irq" => { ulib::lockstat(&mut buf, 16 | (1 << 8)); }
        "rx task" => { ulib::lockstat(&mut buf, 16); }
        // (18단계) lockstat rxcpu Q CPU: 받기 대기열 Q의 인터럽트를 CPU에게 보내요
        r if r.starts_with("rxcpu ") => {
            let mut it = r[6..].split_whitespace().map(|x| x.parse::<u64>().unwrap_or(0));
            let (q, cpu) = (it.next().unwrap_or(0), it.next().unwrap_or(0));
            ulib::lockstat(&mut buf, 32 | (q << 8) | (cpu << 16));
        }
        _ => {
            let n = ulib::lockstat(&mut buf, 0);
            if n > 0 {
                print!("{}", core::str::from_utf8(&buf[..n as usize]).unwrap_or("?"));
            }
        }
    }
}

/// df: 파일 시스템마다 크기와 사용량. / 는 램디스크, /disk 는 디스크예요.
fn df() {
    println!("{}FS       MOUNT  SIZE KiB  USED KiB  FREE KiB  USE%  FILES      SAVED{}", color::WHITE, color::RESET);
    for (name, path) in [("ramdisk", "/"), ("MyFS", "/disk")] {
        let s = match ulib::statfs(path) {
            Ok(s) => s,
            Err(e) => {
                println!("{:8} {:6} ({})", name, path, e);
                continue;
            }
        };
        // /disk가 마운트되지 않았으면 / (램디스크)의 값이 돌아와요. 그러면 디스크가 없는 거예요.
        if path == "/disk" && s.persistent == 0 {
            println!("{:8} {:6} (no data disk attached)", name, path);
            continue;
        }
        let free = s.total_bytes.saturating_sub(s.used_bytes);
        let percent = if s.total_bytes == 0 { 0 } else { s.used_bytes * 100 / s.total_bytes };
        let mut files = StrBuf::<16>::new();
        if s.total_files == 0 {
            let _ = write!(files, "{}", s.used_files);
        } else {
            let _ = write!(files, "{}/{}", s.used_files, s.total_files);
        }
        println!(
            "{:8} {:6} {:>8}  {:>8}  {:>8}  {:>3}%  {:10} {}",
            name,
            path,
            s.total_bytes / 1024,
            s.used_bytes / 1024,
            free / 1024,
            percent,
            files.as_str(),
            if s.persistent != 0 { "yes" } else { "no" }
        );
    }
}

/// format yes: /disk를 새로 포맷해요. 실수로 지우지 않게 "yes"를 같이 쳐야 해요.
fn format(rest: &str) {
    if rest != "yes" {
        println!("format erases every file under /disk. type: format yes");
        return;
    }
    match ulib::format_disk() {
        Ok(()) => println!("/disk formatted: it is empty now"),
        Err(e) => println!("format: {}", e),
    }
}

// ---------------------------------------------------------------------------
// 6단계: 네트워크 명령
// ---------------------------------------------------------------------------

/// ifconfig: 주소와 카드 상태 보기. ifconfig IP [MASK [GW]] 이면 고정 주소로 바꿔요.
fn ifconfig(rest: &str) {
    if !rest.is_empty() {
        let mut words = rest.split_whitespace();
        let ip = words.next().and_then(Ipv4::parse);
        let mask = words.next().map_or(Some(Ipv4([255, 255, 255, 0])), Ipv4::parse);
        let gateway = words.next().map_or(Some(Ipv4::ZERO), Ipv4::parse);
        match (ip, mask, gateway) {
            (Some(ip), Some(mask), Some(gateway)) => match ulib::set_static_ip(ip, mask, gateway) {
                Ok(()) => println!("static address set. 'dhcp' goes back to DHCP."),
                Err(e) => println!("ifconfig: {}", e),
            },
            _ => {
                println!("usage: ifconfig [IP [MASK [GATEWAY]]]   e.g. ifconfig 10.0.2.20 255.255.255.0 10.0.2.2");
                return;
            }
        }
    }
    let info = match ulib::net_info() {
        Ok(i) => i,
        Err(e) => {
            println!("ifconfig: {}", e);
            return;
        }
    };
    let how = match info.how {
        1 => "dhcp",
        2 => "static",
        3 => "fallback (no DHCP answer)",
        _ => "none",
    };
    let dhcp = match info.dhcp_state {
        1 => "waiting for an offer",
        2 => "waiting for an ack",
        3 => "bound",
        4 => "failed",
        _ => "off",
    };
    // (18단계) 카드 이름과, virtio-net이면 받기 대기열 수(대기열마다 MSI-X 인터럽트가 따로 있어요)
    let mut card = StrBuf::<32>::new();
    match info.nic {
        2 => {
            let _ = write!(card, "virtio-net ({} queue{})", info.rx_queues, if info.rx_queues == 1 { "" } else { "s" });
        }
        _ => {
            let _ = write!(card, "e1000");
        }
    }
    let irq = if info.irq == 255 {
        StrBuf::<16>::from_str("polling")
    } else if info.nic == 2 {
        StrBuf::<16>::from_str("MSI-X")
    } else {
        irq_text(info.irq)
    };
    println!(
        "{}eth0{}  {}  MAC {}  link {}  {}",
        color::WHITE,
        color::RESET,
        card.as_str(),
        MacFmt(info.mac),
        if info.link_up != 0 { "up" } else { "DOWN" },
        irq.as_str()
    );
    println!(
        "      inet {}  mask {}  gateway {}  dns {}",
        Ipv4::from_u32(info.ip),
        Ipv4::from_u32(info.mask),
        Ipv4::from_u32(info.gateway),
        Ipv4::from_u32(info.dns)
    );
    if info.how == 1 {
        println!("      address from {} (DHCP {}, lease {} s)", how, dhcp, info.lease_secs);
    } else {
        println!("      address from {} (DHCP {})", how, dhcp);
    }
    println!("      RX {} packets {} bytes   TX {} packets {} bytes   TX dropped {}", info.rx_packets, info.rx_bytes, info.tx_packets, info.tx_bytes, info.tx_dropped);
    println!(
        "      interrupts {}   in: arp {} icmp {} udp {} tcp {}   dropped {}",
        info.interrupts, info.arp_in, info.icmp_in, info.udp_in, info.tcp_in, info.dropped
    );
}

fn irq_text(irq: u8) -> StrBuf<16> {
    let mut s = StrBuf::<16>::new();
    let _ = write!(s, "IRQ {}", irq);
    s
}

fn arp() {
    let mut list = [ulib::ArpEntry::EMPTY; 32];
    match ulib::arp_list(&mut list) {
        Ok(n) => {
            println!("{}IP ADDRESS       MAC ADDRESS        AGE{}", color::WHITE, color::RESET);
            for e in &list[..n.min(list.len())] {
                println!("{:<16} {}  {} s", Ipv4::from_u32(e.ip), MacFmt(e.mac), e.age_secs);
            }
            if n == 0 {
                println!("(empty: nobody has talked to us yet. try ping 10.0.2.2)");
            }
        }
        Err(e) => println!("arp: {}", e),
    }
}

fn lspci() {
    let mut list = [ulib::PciEntry::EMPTY; 32];
    let n = match ulib::lspci(&mut list) {
        Ok(n) => n.min(list.len()),
        Err(e) => {
            println!("lspci: {}", e);
            return;
        }
    };
    for d in &list[..n] {
        let class = match (d.class, d.subclass) {
            (0x01, 0x01) => "IDE controller",
            (0x01, _) => "storage controller",
            (0x02, 0x00) => "Ethernet controller",
            (0x02, _) => "network controller",
            (0x03, _) => "VGA display",
            (0x06, 0x00) => "host bridge",
            (0x06, 0x01) => "ISA bridge",
            (0x06, 0x80) => "bridge",
            (0x06, _) => "bridge",
            _ => "device",
        };
        let name = match (d.vendor, d.device) {
            (0x8086, 0x100e) => " (Intel 82540EM e1000)",
            (0x1af4, 0x1000) | (0x1af4, 0x1041) => " (virtio-net)",
            (0x8086, 0x1237) => " (Intel 440FX)",
            (0x8086, 0x7000) => " (Intel PIIX3)",
            (0x8086, 0x7010) => " (Intel PIIX3 IDE)",
            (0x8086, 0x7113) => " (Intel PIIX4 ACPI)",
            (0x1234, 0x1111) => " (QEMU VGA)",
            _ => "",
        };
        print!("{:02x}:{:02x}.{}  {:04x}:{:04x}  {}{}", d.bus, d.slot, d.function, d.vendor, d.device, class, name);
        if d.irq != 0 && d.irq != 255 {
            print!("  IRQ {}", d.irq);
        }
        println!();
    }
}

fn netstat() {
    let mut list = [ulib::SocketEntry::EMPTY; 32];
    let n = match ulib::netstat(&mut list) {
        Ok(n) => n.min(list.len()),
        Err(e) => {
            println!("netstat: {}", e);
            return;
        }
    };
    println!("{}PROTO  LOCAL   REMOTE                 STATE        QUEUED  PID{}", color::WHITE, color::RESET);
    for s in &list[..n] {
        let mut remote = StrBuf::<24>::new();
        if s.kind == 2 {
            let _ = write!(remote, "{}:{}", Ipv4::from_u32(s.remote_ip), s.remote_port);
        } else {
            let _ = remote.write_str("*");
        }
        println!(
            "{:6} {:<7} {:<22} {:<12} {:>6}  {}",
            if s.kind == 1 { "udp" } else { "tcp" },
            s.local_port,
            remote.as_str(),
            s.state_name(),
            s.queued,
            s.owner
        );
    }
    if n == 0 {
        println!("(no open sockets)");
    }
}
