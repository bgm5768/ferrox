//! pkg: my_os의 패키지 관리자 (9단계).
//!
//! 저장소(내 컴퓨터에서 띄운 작은 HTTP 서버, 기본 10.0.2.2:8080)에서 패키지를 받아 /disk에 풀어요.
//! 우리 OS의 TCP(6단계)로 받고, 데이터 디스크(5단계)에 쓰니까 재부팅해도 남아요.
//!
//!   pkg update            저장소 색인(INDEX)을 받아 /disk/var/pkg/index에 저장
//!   pkg search [WORD]     색인에서 이름이나 설명에 WORD가 들어간 패키지 찾기
//!   pkg info NAME         패키지 하나의 자세한 정보(설치했으면 파일 목록까지)
//!   pkg install NAME...   의존성까지 받아서 설치 (FILE.mpk를 주면 그 파일에서 설치)
//!   pkg remove NAME       지우기(다른 설치된 패키지가 필요로 하면 거절)
//!   pkg list              설치된 패키지
//!   pkg upgrade           색인에 더 새 버전이 있는 설치된 패키지를 모두 올리기
//!   pkg repo [IP [PORT]]  저장소 주소 보기/바꾸기
//!
//! 디스크 위의 자리
//!   /disk/bin, /disk/share ...      패키지가 깐 파일 (셸이 /bin 다음에 /disk/bin에서 프로그램을 찾아요)
//!   /disk/var/pkg/index             마지막으로 받은 색인
//!   /disk/var/pkg/repo              저장소 주소 ("10.0.2.2 8080")
//!   /disk/var/pkg/installed/<이름>  설치 기록: 매니페스트 + 깐 파일 목록

#![no_std]
#![no_main]

extern crate alloc;

mod format;
mod sha256;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use format::{IndexEntry, Manifest, Version};
use ulib::files::{exists, list_names, mkdir_all, read_file, write_file};
use ulib::{color, print, println, Ipv4};

ulib::entry!(main);

const ROOT: &str = "/disk";
const VAR: &str = "/disk/var/pkg";
const DB: &str = "/disk/var/pkg/installed";
const INDEX: &str = "/disk/var/pkg/index";
const REPO: &str = "/disk/var/pkg/repo";
const DEFAULT_REPO: (Ipv4, u16) = (Ipv4([10, 0, 2, 2]), 8080);
/// 패키지 하나의 최대 크기(내려받기 기준)
const MAX_PACKAGE: usize = 1024 * 1024;

type Res<T> = Result<T, String>;

fn main(args: &str) -> i64 {
    let (command, rest) = ulib::split_first_word(args);
    if command.is_empty() || command == "help" || command == "-h" {
        usage();
        return if command.is_empty() { 2 } else { 0 };
    }
    if !exists(ROOT) {
        println!("pkg: there is no data disk ({}). packages are installed there.", ROOT);
        return 1;
    }
    let result = match command {
        "update" => update(),
        "search" => search(rest.trim()),
        "info" => info(rest.trim()),
        "list" => list(),
        "install" => install(rest),
        "remove" => remove(rest),
        "upgrade" => upgrade(),
        "repo" => repo(rest),
        _ => {
            usage();
            return 2;
        }
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            println!("{}pkg: {}{}", color::RED, e, color::RESET);
            1
        }
    }
}

fn usage() {
    println!("usage: pkg COMMAND");
    println!("  update            fetch the package list from the repository");
    println!("  search [WORD]     find packages by name or description");
    println!("  info NAME         show one package");
    println!("  install NAME...   download and install (with dependencies)");
    println!("  install FILE.mpk  install from a package file");
    println!("  remove NAME       uninstall (refused if another package needs it)");
    println!("  list              show installed packages");
    println!("  upgrade           install newer versions of installed packages");
    println!("  repo [IP [PORT]]  show or set the repository (default 10.0.2.2 8080)");
}

// ---------------------------------------------------------------------------
// 저장소와 색인
// ---------------------------------------------------------------------------

fn repo_address() -> (Ipv4, u16) {
    let Ok(bytes) = read_file(REPO) else { return DEFAULT_REPO };
    let text = core::str::from_utf8(&bytes).unwrap_or("");
    let (ip, port) = ulib::split_first_word(text.trim());
    match (Ipv4::parse(ip), port.trim().parse::<u16>().ok()) {
        (Some(ip), Some(port)) => (ip, port),
        (Some(ip), None) => (ip, DEFAULT_REPO.1),
        _ => DEFAULT_REPO,
    }
}

fn repo(args: &str) -> Res<()> {
    let (ip, port) = ulib::split_first_word(args);
    if ip.is_empty() {
        let (ip, port) = repo_address();
        println!("repository: http://{}:{}/", ip, port);
        return Ok(());
    }
    let ip = Ipv4::parse(ip).ok_or("bad IP address")?;
    let port: u16 = if port.is_empty() { 8080 } else { port.trim().parse().map_err(|_| "bad port")? };
    mkdir_all(VAR).map_err(|e| format!("{}: {}", VAR, e))?;
    write_file(REPO, format!("{} {}\n", ip, port).as_bytes()).map_err(|e| format!("{}: {}", REPO, e))?;
    println!("repository set to http://{}:{}/  (run pkg update)", ip, port);
    Ok(())
}

/// 저장소에서 파일 하나를 받아요.
fn download(path: &str, show_progress: bool) -> Res<Vec<u8>> {
    let (ip, port) = repo_address();
    let response = ulib::httpget::get(ip, port, path, MAX_PACKAGE, |got, total| {
        // 다 받기 전에만 찍어요(작은 파일은 아무것도 안 찍혀요).
        if show_progress && total > 0 && got < total {
            print!("{}%..", got * 100 / total);
            ulib::flush();
        }
    })
    .map_err(|e| format!("http://{}:{}{}: {}", ip, port, path, e))?;
    match response.status {
        200 => Ok(response.body),
        404 => Err(format!("http://{}:{}{}: not found on the server (404)", ip, port, path)),
        s => Err(format!("http://{}:{}{}: server answered {}", ip, port, path, s)),
    }
}

fn update() -> Res<()> {
    let (ip, port) = repo_address();
    print!("fetching http://{}:{}/INDEX ... ", ip, port);
    ulib::flush();
    let bytes = download("/INDEX", false)?;
    let text = core::str::from_utf8(&bytes).map_err(|_| "INDEX is not text")?;
    // 저장하기 전에 읽을 수 있는지 먼저 확인해요. 망가진 색인으로 옛것을 덮지 않게요.
    let entries = format::parse_index(text)?;
    mkdir_all(VAR).map_err(|e| format!("{}: {}", VAR, e))?;
    write_file(INDEX, &bytes).map_err(|e| format!("{}: {}", INDEX, e))?;
    let _ = ulib::sync();
    println!("{}{} packages available{}", color::GREEN, entries.len(), color::RESET);
    let installed = load_installed()?;
    let newer = installed.iter().filter(|m| entries.iter().any(|e| e.name == m.name && e.version > m.version)).count();
    if newer > 0 {
        println!("{} installed package(s) can be upgraded (pkg upgrade)", newer);
    }
    Ok(())
}

fn load_index() -> Res<Vec<IndexEntry>> {
    let bytes = read_file(INDEX).map_err(|_| String::from("no package list yet. run: pkg update"))?;
    let text = core::str::from_utf8(&bytes).map_err(|_| "saved INDEX is not text")?;
    format::parse_index(text)
}

// ---------------------------------------------------------------------------
// 설치 기록
// ---------------------------------------------------------------------------

fn load_installed() -> Res<Vec<Manifest>> {
    let Ok(names) = list_names(DB) else { return Ok(Vec::new()) };
    let mut out = Vec::new();
    for name in names {
        let path = format!("{}/{}", DB, name);
        let bytes = read_file(&path).map_err(|e| format!("{}: {}", path, e))?;
        let text = core::str::from_utf8(&bytes).map_err(|_| format!("{}: not text", path))?;
        out.push(Manifest::parse(text).map_err(|e| format!("{}: {}", path, e))?);
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn find<'a>(installed: &'a [Manifest], name: &str) -> Option<&'a Manifest> {
    installed.iter().find(|m| m.name == name)
}

// ---------------------------------------------------------------------------
// list, search, info
// ---------------------------------------------------------------------------

fn list() -> Res<()> {
    let installed = load_installed()?;
    if installed.is_empty() {
        println!("no packages installed. try: pkg update, pkg search, pkg install NAME");
        return Ok(());
    }
    for m in &installed {
        println!("{}{:<12}{} {:<8} {}", color::CYAN, m.name, color::RESET, m.version.to_string(), m.description);
    }
    println!("{}{} installed{}", color::GRAY, installed.len(), color::RESET);
    Ok(())
}

fn search(word: &str) -> Res<()> {
    let index = load_index()?;
    let installed = load_installed()?;
    let word = word.to_ascii_lowercase();
    let mut found = 0;
    for e in &index {
        if !word.is_empty() && !e.name.contains(word.as_str()) && !e.description.to_ascii_lowercase().contains(word.as_str()) {
            continue;
        }
        found += 1;
        let mark = match find(&installed, &e.name) {
            Some(m) if m.version < e.version => format!(" {}[installed {}, newer available]{}", color::YELLOW, m.version, color::RESET),
            Some(_) => format!(" {}[installed]{}", color::GREEN, color::RESET),
            None => String::new(),
        };
        println!("{}{:<12}{} {:<8} {}{}", color::CYAN, e.name, color::RESET, e.version.to_string(), e.description, mark);
    }
    if found == 0 {
        println!("no package matches '{}'", word);
    }
    Ok(())
}

fn info(name: &str) -> Res<()> {
    if name.is_empty() {
        return Err("usage: pkg info NAME".into());
    }
    let index = load_index().unwrap_or_default();
    let installed = load_installed()?;
    let e = index.iter().find(|e| e.name == name);
    let m = find(&installed, name);
    if e.is_none() && m.is_none() {
        return Err(format!("no package named '{}' (try pkg search)", name));
    }
    println!("{}{}{}", color::WHITE, name, color::RESET);
    if let Some(e) = e {
        println!("  description: {}", e.description);
        println!("  repository : version {}, {} bytes, file {}", e.version, e.size, e.file);
        println!("  depends on : {}", if e.depends.is_empty() { "nothing".into() } else { format::deps_to_string(&e.depends) });
        println!("  sha256     : {}", e.sha256);
    }
    let needed_by: Vec<&str> = installed.iter().filter(|o| o.depends.iter().any(|d| d.name == name)).map(|o| o.name.as_str()).collect();
    match m {
        Some(m) => {
            println!("  installed  : version {}{}", m.version, if e.is_none() { " (not in the repository)" } else { "" });
            if !needed_by.is_empty() {
                println!("  needed by  : {}", needed_by.join(", "));
            }
            for f in &m.files {
                println!("    {}/{}", ROOT, f);
            }
        }
        None => println!("  installed  : no"),
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// install: 의존성 풀기
// ---------------------------------------------------------------------------

/// 무엇을 어떤 순서로 설치할지 정해요(깊이 우선 탐색).
///
///   install motd  ->  motd는 fortune, banner가 필요 -> fortune은 sayings가 필요
///   방문 순서: motd -> fortune -> sayings(끝) -> banner(끝)
///   끝난 순서대로 줄 세우면: sayings, fortune, banner, motd   <- 의존성이 언제나 먼저 깔려요
///
/// 이미 설치돼 있고 조건(>=버전)을 만족하는 의존성은 건너뛰어요. 지금 방문 중인 패키지를 또 만나면
/// 순환(a -> b -> a)이라서 거절해요. targets는 사용자가 이름을 준 것(upgrade면 올릴 것들)이라,
/// 설치돼 있어도 색인에 새 버전이 있으면 다시 깔아요.
fn plan(index: &[IndexEntry], installed: &[Manifest], targets: &[&str]) -> Res<Vec<IndexEntry>> {
    let mut out: Vec<IndexEntry> = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    for t in targets {
        visit(index, installed, targets, t, None, None, &mut stack, &mut out)?;
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn visit(
    index: &[IndexEntry],
    installed: &[Manifest],
    targets: &[&str],
    name: &str,
    needed_by: Option<&str>,
    min: Option<&Version>,
    stack: &mut Vec<String>,
    out: &mut Vec<IndexEntry>,
) -> Res<()> {
    let ok_version = |v: &Version| min.map(|m| v >= m).unwrap_or(true);
    // 사용자가 고른 것(또는 upgrade가 올리려는 것)이면, 다른 패키지의 의존성으로 먼저 만나도 "고른 것"으로 다뤄요.
    // 그래야 upgrade에서 sayings가 fortune보다 먼저 올라가요.
    let target = targets.contains(&name);
    if let Some(planned) = out.iter().find(|e| e.name == name) {
        return if ok_version(&planned.version) { Ok(()) } else { Err(format!("{} needs {}>={}, but the repository has {}", needed_by.unwrap_or("?"), name, min.unwrap(), planned.version)) };
    }
    if stack.iter().any(|s| s == name) {
        let mut chain = stack.join(" -> ");
        chain.push_str(" -> ");
        chain.push_str(name);
        return Err(format!("dependency cycle: {}", chain));
    }
    let entry = index.iter().find(|e| e.name == name);
    if let Some(m) = find(installed, name) {
        let newer = entry.map(|e| e.version > m.version).unwrap_or(false);
        // 의존성: 조건만 맞으면 지금 것을 그대로 써요. 직접 고른 것: 새 버전이 있을 때만 다시 깔아요.
        if ok_version(&m.version) && !(target && newer) {
            if target {
                println!("{} {} is already installed (newest)", m.name, m.version);
            }
            return Ok(());
        }
    }
    let entry = match entry {
        Some(e) => e,
        None => {
            return Err(match needed_by {
                Some(by) => format!("{} needs '{}', which is not in the repository (try pkg update)", by, name),
                None => format!("no package named '{}' (try pkg update, pkg search)", name),
            })
        }
    };
    if !ok_version(&entry.version) {
        return Err(format!("{} needs {}>={}, but the repository has only {}", needed_by.unwrap_or("?"), name, min.unwrap(), entry.version));
    }
    stack.push(name.to_string());
    for d in &entry.depends {
        visit(index, installed, targets, &d.name, Some(name), d.min.as_ref(), stack, out)?;
    }
    stack.pop();
    out.push(entry.clone());
    Ok(())
}

fn install(args: &str) -> Res<()> {
    let targets: Vec<&str> = args.split_whitespace().collect();
    if targets.is_empty() {
        return Err("usage: pkg install NAME... | pkg install FILE.mpk".into());
    }
    if targets.len() == 1 && (targets[0].ends_with(".mpk") || targets[0].contains('/')) {
        return install_file(targets[0]);
    }
    let index = load_index()?;
    let installed = load_installed()?;
    let todo = plan(&index, &installed, &targets)?;
    if todo.is_empty() {
        return Ok(());
    }
    run_plan(&todo)
}

/// 정한 순서대로 받고, 검사하고, 풀어요.
fn run_plan(todo: &[IndexEntry]) -> Res<()> {
    let total: usize = todo.iter().map(|e| e.size).sum();
    print!("will install {} package(s), {} KiB:", todo.len(), total.div_ceil(1024));
    for e in todo {
        print!(" {} {}", e.name, e.version);
    }
    println!();
    for (i, e) in todo.iter().enumerate() {
        print!("[{}/{}] {} {}: downloading {} bytes ... ", i + 1, todo.len(), e.name, e.version, e.size);
        ulib::flush();
        let bytes = download(&format!("/{}", e.file), true)?;
        // 1) 색인의 크기와 SHA-256 지문이 맞나요? 아니면 받는 도중 망가졌거나 다른 파일이에요.
        if bytes.len() != e.size {
            return Err(format!("{}: size mismatch (index says {}, got {}). refused, nothing installed for it", e.file, e.size, bytes.len()));
        }
        let digest = sha256::to_hex(&sha256::sha256(&bytes));
        if !digest.eq_ignore_ascii_case(&e.sha256) {
            println!();
            return Err(format!("{}: SHA-256 mismatch, the download is corrupted. refused, nothing installed for it\n  index says {}\n  file gives {}", e.file, e.sha256, digest));
        }
        print!("sha256 ok, ");
        ulib::flush();
        let m = install_bytes(&bytes, Some(e))?;
        println!("{}installed{} ({})", color::GREEN, color::RESET, plural(m.files.len(), "file"));
    }
    let _ = ulib::sync();
    println!("{}done.{}", color::GREEN, color::RESET);
    Ok(())
}

/// 내 디스크에 있는 .mpk 파일에서 설치해요. 색인이 없으니 SHA-256 대신 파일 안의 CRC-32만 믿어요.
/// 의존성은 이미 설치돼 있거나 색인에서 받을 수 있어야 해요.
fn install_file(path: &str) -> Res<()> {
    let bytes = read_file(path).map_err(|e| format!("{}: {}", path, e))?;
    let pkg = format::unpack(&bytes).map_err(|e| format!("{}: {}. refused", path, e))?;
    let installed = load_installed()?;
    let missing: Vec<&str> = pkg
        .manifest
        .depends
        .iter()
        .filter(|d| !find(&installed, &d.name).map(|m| d.accepts(&m.version)).unwrap_or(false))
        .map(|d| d.name.as_str())
        .collect();
    if !missing.is_empty() {
        let index = load_index().map_err(|_| format!("{} needs {} first (no package list to fetch it from: pkg update)", pkg.manifest.name, missing.join(", ")))?;
        let todo = plan(&index, &installed, &missing)?;
        run_plan(&todo)?;
    }
    println!("{} {} from {}: crc ok", pkg.manifest.name, pkg.manifest.version, path);
    let m = install_bytes(&bytes, None)?;
    let _ = ulib::sync();
    println!("{}installed{} ({})", color::GREEN, color::RESET, plural(m.files.len(), "file"));
    Ok(())
}

/// 검사를 다 통과한 뒤에야 디스크에 써요. 쓰는 순서: 파일들 -> (올리기면) 옛 파일 정리 -> 설치 기록.
/// 기록을 맨 마지막에 써서, 도중에 꺼져도 "깔렸다고 적혔는데 파일이 없는" 일은 없어요.
fn install_bytes(bytes: &[u8], expected: Option<&IndexEntry>) -> Res<Manifest> {
    // 2) 패키지 안의 CRC-32, 구조, 매니페스트, 경로를 검사해요.
    let pkg = format::unpack(bytes).map_err(|e| format!("bad package: {}. refused", e))?;
    let m = pkg.manifest;
    if let Some(e) = expected {
        if m.name != e.name || m.version != e.version {
            return Err(format!("{} contains {} {}, but the index promised {} {}. refused", e.file, m.name, m.version, e.name, e.version));
        }
    }
    let installed = load_installed()?;
    for d in &m.depends {
        match find(&installed, &d.name) {
            Some(dep) if d.accepts(&dep.version) => {}
            _ => return Err(format!("{} needs {} which is not installed", m.name, d)),
        }
    }
    let old = find(&installed, &m.name);
    // 3) 다른 패키지의 파일을 덮어쓰면 안 돼요. 어느 패키지의 것도 아닌 파일(내가 직접 만든 것)도 지켜요.
    for f in &m.files {
        if let Some(owner) = installed.iter().find(|o| o.name != m.name && o.files.iter().any(|x| x == f)) {
            return Err(format!("{}/{} belongs to package {}. refused", ROOT, f, owner.name));
        }
        let mine = old.map(|o| o.files.iter().any(|x| x == f)).unwrap_or(false);
        if !mine && exists(&format!("{}/{}", ROOT, f)) {
            return Err(format!("{}/{} already exists and is not from any package. move it away first", ROOT, f));
        }
    }
    // 4) 풀기
    for (path, data) in &pkg.files {
        let full = format!("{}/{}", ROOT, path);
        if let Some(slash) = full.rfind('/') {
            mkdir_all(&full[..slash]).map_err(|e| format!("{}: {}", &full[..slash], e))?;
        }
        write_file(&full, data).map_err(|e| format!("{}: {}", full, e))?;
    }
    // 5) 올리기였다면: 새 버전에 없는 옛 파일을 지워요.
    if let Some(old) = old {
        for f in old.files.iter().filter(|f| !m.files.contains(f)) {
            let _ = ulib::remove(&format!("{}/{}", ROOT, f));
        }
        remove_empty_dirs(&old.files);
    }
    // 6) 설치 기록
    mkdir_all(DB).map_err(|e| format!("{}: {}", DB, e))?;
    let record = format!("{}/{}", DB, m.name);
    write_file(&record, m.to_record().as_bytes()).map_err(|e| format!("{}: {}", record, e))?;
    Ok(m)
}

/// 파일을 지운 뒤 비게 된 하위 디렉터리를 지워요(깊은 것부터). bin, share 같은 맨 윗단은 남겨요.
fn remove_empty_dirs(files: &[String]) {
    let mut dirs: Vec<&str> = Vec::new();
    for f in files {
        let mut p = f.as_str();
        while let Some(slash) = p.rfind('/') {
            p = &p[..slash];
            if p.contains('/') && !dirs.contains(&p) {
                dirs.push(p);
            }
        }
    }
    dirs.sort_by_key(|d| core::cmp::Reverse(d.matches('/').count()));
    for d in dirs {
        let _ = ulib::remove(&format!("{}/{}", ROOT, d)); // 비어 있지 않으면 커널이 거절해요. 괜찮아요.
    }
}

// ---------------------------------------------------------------------------
// remove, upgrade
// ---------------------------------------------------------------------------

fn remove(args: &str) -> Res<()> {
    let names: Vec<&str> = args.split_whitespace().collect();
    if names.is_empty() {
        return Err("usage: pkg remove NAME...".into());
    }
    for name in names {
        let installed = load_installed()?;
        let m = find(&installed, name).ok_or_else(|| format!("{} is not installed", name))?;
        let needed_by: Vec<&str> = installed.iter().filter(|o| o.depends.iter().any(|d| d.name == name)).map(|o| o.name.as_str()).collect();
        if !needed_by.is_empty() {
            return Err(format!("cannot remove {}: {} needs it (remove {} first)", name, needed_by.join(", "), if needed_by.len() == 1 { "that" } else { "those" }));
        }
        // 기록을 먼저 지우면, 도중에 꺼졌을 때 주인 없는 파일만 남아요(다시 깔 때 "already exists"로 알 수 있어요).
        // 파일을 먼저 지우면 기록은 있는데 파일이 없는 상태가 남아요. 여기선 파일 먼저, 기록은 마지막에 지워요.
        let mut gone = 0;
        for f in &m.files {
            if ulib::remove(&format!("{}/{}", ROOT, f)).is_ok() {
                gone += 1;
            }
        }
        remove_empty_dirs(&m.files);
        ulib::remove(&format!("{}/{}", DB, name)).map_err(|e| format!("{}/{}: {}", DB, name, e))?;
        let _ = ulib::sync();
        println!("removed {} {} ({})", m.name, m.version, plural(gone, "file"));
    }
    Ok(())
}

fn upgrade() -> Res<()> {
    let index = load_index()?;
    let installed = load_installed()?;
    let names: Vec<&str> = installed
        .iter()
        .filter(|m| index.iter().any(|e| e.name == m.name && e.version > m.version))
        .map(|m| m.name.as_str())
        .collect();
    if names.is_empty() {
        println!("everything is up to date ({} installed)", installed.len());
        return Ok(());
    }
    for n in &names {
        let (old, new) = (find(&installed, n).unwrap(), index.iter().find(|e| e.name == *n).unwrap());
        println!("{}: {} -> {}", n, old.version, new.version);
    }
    let todo = plan(&index, &installed, &names)?;
    run_plan(&todo)
}

/// 1 file, 2 files
fn plural(n: usize, word: &str) -> String {
    if n == 1 { format!("1 {}", word) } else { format!("{} {}s", n, word) }
}
