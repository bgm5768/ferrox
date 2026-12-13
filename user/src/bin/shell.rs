//! 사용자 공간 셸. 3단계에서는 커널 안에 있던 셸이 이제는 보통 프로그램이에요.
//!
//! 링 3에서 돌아서 하드웨어도, 커널 메모리도 건드릴 수 없어요. 키보드에서 한 줄 받기,
//! 화면에 쓰기, 파일 열기, 프로그램 띄우기를 모두 시스템 호출로 커널에 부탁해요.
//!
//! 셸 안에서 바로 하는 명령(내장 명령): help, cd, pwd, echo, mkdir, rm, ps, kill, sleep,
//! mem, clear, exit, run, 그리고 5단계에서 늘어난 df, sync, format, shutdown
//! 그 밖의 단어는 프로그램 이름으로 보고 /bin/<이름>을 새 프로세스로 띄워요(ls, cat, hello ...).
//! 줄 끝에 &를 붙이면 기다리지 않고 뒤에서 돌게 둬요.

#![no_std]
#![no_main]

use core::fmt::Write;
use ulib::{color, print, println, ProcInfo, StrBuf};

ulib::entry!(main);

fn main(_args: &str) -> i64 {
    println!(
        "{}my_os shell{} (pid {}, running in ring 3). Type {}help{} for commands.",
        color::YELLOW,
        color::RESET,
        ulib::getpid(),
        color::WHITE,
        color::RESET
    );
    let mut line = [0u8; 128];
    loop {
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
        let text = core::str::from_utf8(&line[..n]).unwrap_or("").trim();
        if text.is_empty() {
            continue;
        }
        if let Some(code) = run_line(text) {
            return code; // exit 명령
        }
    }
}

/// 한 줄을 실행해요. exit 명령이면 Some(종료 코드).
fn run_line(text: &str) -> Option<i64> {
    let (command, rest) = ulib::split_first_word(text);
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
        "echo" => echo(rest),
        "mkdir" => report("mkdir", rest, ulib::mkdir(rest)),
        "rm" => report("rm", rest, ulib::remove(rest)),
        "ps" => ps(),
        "kill" => match rest.parse::<u64>() {
            Ok(pid) => {
                if let Err(e) = ulib::kill(pid) {
                    println!("kill: {}: {}", pid, e);
                }
            }
            Err(_) => println!("usage: kill PID"),
        },
        "sleep" => match rest.parse::<u64>() {
            Ok(secs) => ulib::sleep_ms(secs * 1000),
            Err(_) => println!("usage: sleep SECONDS"),
        },
        "mem" => mem(),
        "df" => df(),
        "sync" => match ulib::sync() {
            Ok(()) => println!("synced: everything written so far is on the disk"),
            Err(e) => println!("sync: {}", e),
        },
        "format" => format(rest),
        "shutdown" | "poweroff" => {
            println!("syncing the disk and powering off...");
            ulib::shutdown();
        }
        "clear" => print!("\x0c"),
        "exit" => return Some(rest.parse().unwrap_or(0)),
        "run" => {
            let (program, args) = ulib::split_first_word(rest);
            run_program(program, args);
        }
        _ => run_program(command, rest),
    }
    ulib::flush();
    None
}

fn help() {
    println!("{}built-in:{} help cd pwd echo mkdir rm ps kill sleep mem clear exit", color::WHITE, color::RESET);
    println!("  echo TEXT > FILE   write a file     echo TEXT >> FILE   append");
    println!("{}disk:{} df   sync   shutdown   format yes (erases /disk)", color::WHITE, color::RESET);
    println!("  files under /disk are saved on the disk and survive a reboot. / and /tmp are RAM.");
    println!("{}programs in /bin:{} ls [DIR], cat FILE..., cp FROM TO, hello [ARGS], counter, bad [WHAT]", color::WHITE, color::RESET);
    println!("  add & at the end to run in the background, Ctrl+C stops the one you wait for");
    println!("  try: echo hi > /disk/note.txt   then shutdown, boot again, cat /disk/note.txt");
}

fn report(what: &str, path: &str, result: ulib::Result<()>) {
    if path.is_empty() {
        println!("usage: {} PATH", what);
    } else if let Err(e) = result {
        println!("{}: {}: {}", what, path, e);
    }
}

/// echo TEXT, echo TEXT > FILE, echo TEXT >> FILE
fn echo(rest: &str) {
    // >>를 먼저 찾아야 >와 헷갈리지 않아요.
    let (text, file, flags) = if let Some(i) = rest.find(">>") {
        (rest[..i].trim(), rest[i + 2..].trim(), ulib::O_WRITE | ulib::O_CREATE | ulib::O_APPEND)
    } else if let Some(i) = rest.find('>') {
        (rest[..i].trim(), rest[i + 1..].trim(), ulib::O_WRITE | ulib::O_CREATE | ulib::O_TRUNCATE)
    } else {
        println!("{}", rest);
        return;
    };
    if file.is_empty() {
        println!("echo: missing file name after >");
        return;
    }
    let fd = match ulib::open(file, flags) {
        Ok(fd) => fd,
        Err(e) => {
            println!("echo: {}: {}", file, e);
            return;
        }
    };
    let result = ulib::write(fd, text.as_bytes()).and_then(|_| ulib::write(fd, b"\n"));
    if let Err(e) = result {
        println!("echo: {}: {}", file, e);
    }
    let _ = ulib::close(fd);
}

/// 프로그램을 띄워요. 이름에 /가 없으면 /bin/에서 찾아요.
fn run_program(name: &str, args: &str) {
    if name.is_empty() {
        println!("usage: run PROGRAM [ARGS]");
        return;
    }
    let (args, background) = match args.strip_suffix('&') {
        Some(a) => (a.trim_end(), true),
        None if name.ends_with('&') => ("", true),
        None => (args, false),
    };
    let name = name.trim_end_matches('&');
    let mut path = StrBuf::<64>::new();
    if name.contains('/') {
        let _ = path.write_str(name);
    } else {
        let _ = write!(path, "/bin/{}", name);
    }
    let pid = match ulib::spawn(path.as_str(), args) {
        Ok(pid) => pid,
        Err(ulib::Error::NOT_FOUND) => {
            println!("{}: command not found (type help)", name);
            return;
        }
        Err(e) => {
            println!("{}: {}", name, e);
            return;
        }
    };
    if background {
        println!("[{}] {} running in the background", pid, name);
        return;
    }
    match ulib::wait(pid) {
        Ok(0) => {}
        Ok(code) => println!("{}({} exited with code {}){}", color::GRAY, name, code, color::RESET),
        Err(e) => println!("wait: {}", e),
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
