//! pkg: my_os의 패키지 관리자 (9단계, 10단계에서 서명 확인 추가).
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
//!   pkg key list          믿는 서명 키 보기 (10단계)
//!   pkg key add FILE.pub  서명 키를 믿기로 하기 (지문을 보여 주고 y/N을 물어요)
//!   pkg key remove ID     pkg key add로 더한 키 빼기
//!
//! 10단계: 색인(INDEX)은 서명(INDEX.sig)이 믿는 키로 맞아야만 받아요. 색인의 일련번호(serial)가
//! 이미 받은 것보다 작으면(옛 색인을 다시 내밀면) 거절해요. 패키지 파일에서 설치할 때는 옆에
//! FILE.mpk.sig가 있어야 해요. 자세한 건 sign.rs와 README의 "패키지 서명"을 보세요.
//!
//! 51단계: 패키지 안의 서명된 파일 목록(share/signed/<이름>.signed)을 깐 뒤 /proc/signed에 알려요.
//! 커널이 그 서명을 직접 확인하고, 서명된 프로그램만 실행하는 중이면 이 목록에 있는 것만 실행해요.
//!
//! 디스크 위의 자리
//!   /disk/bin, /disk/share ...      패키지가 깐 파일 (셸이 /bin 다음에 /disk/bin에서 프로그램을 찾아요)
//!   /disk/var/pkg/index             마지막으로 받은 색인
//!   /disk/var/pkg/index.sig         그 색인의 서명 (읽을 때마다 다시 확인해요)
//!   /disk/var/pkg/keys/<id>.pub     pkg key add로 믿기로 한 공개 키
//!   /etc/pkg/keys/<이름>.pub        OS 이미지에 구운 공개 키 (램디스크, 빌드할 때 정해져요)
//!   /disk/var/pkg/repo              저장소 주소 ("10.0.2.2 8080")
//!   /disk/var/pkg/installed/<이름>  설치 기록: 매니페스트 + 깐 파일 목록

#![no_std]
#![no_main]

extern crate alloc;

mod format;
mod sha256;
mod sign;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use format::{Index, IndexEntry, Manifest, Version};
use ulib::files::{exists, list_names, mkdir_all, read_file, write_exec_file, write_file};
use ulib::{color, print, println, Ipv4, O_WRITE};

ulib::entry!(main);

const ROOT: &str = "/disk";
const VAR: &str = "/disk/var/pkg";
const DB: &str = "/disk/var/pkg/installed";
const INDEX: &str = "/disk/var/pkg/index";
const INDEX_SIG: &str = "/disk/var/pkg/index.sig";
const REPO: &str = "/disk/var/pkg/repo";
/// (51단계) 커널의 서명 검사 창구
const PROC_SIGNED: &str = "/proc/signed";
const DEFAULT_REPO: (Ipv4, u16) = (Ipv4([10, 0, 2, 2]), 8080);
/// 패키지 하나의 최대 크기(내려받기 기준)
/// (39단계) 1 MiB -> 64 MiB: 핵심판은 Python(약 23 MB), git, OpenSSL 같은 큰 프로그램도 패키지로 받아요.
const MAX_PACKAGE: usize = 64 * 1024 * 1024;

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
        "key" | "keys" => key(rest),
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
    println!("  key list          show the signing keys this OS trusts");
    println!("  key add FILE.pub  trust one more signing key");
    println!("  key remove ID     stop trusting a key added with key add");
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
    // 다른 저장소의 색인은 일련번호가 따로 가요. 옛 저장소의 색인을 지워서 새 저장소와 섞이지 않게 해요.
    let _ = ulib::remove(INDEX);
    let _ = ulib::remove(INDEX_SIG);
    let _ = ulib::sync();
    println!("repository set to http://{}:{}/  (run pkg update)", ip, port);
    Ok(())
}

/// 저장소에서 파일 하나를 받아요.
fn download(path: &str, show_progress: bool) -> Res<Vec<u8>> {
    let (ip, port) = repo_address();
    // (39단계) 큰 파일은 16 KiB마다 찍으면 줄이 수천 개라, 퍼센트가 바뀔 때만(작은 파일은 10% 단위로) 찍어요.
    let mut shown = usize::MAX;
    let response = ulib::httpget::get(ip, port, path, MAX_PACKAGE, |got, total| {
        // 다 받기 전에만 찍어요(작은 파일은 아무것도 안 찍혀요).
        if show_progress && total > 0 && got < total {
            let pct = got * 100 / total;
            let step = if total > 4 * 1024 * 1024 { pct / 10 * 10 } else { pct };
            if step != shown {
                shown = step;
                print!("{}%..", step);
                ulib::flush();
            }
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
    let sig = match download("/INDEX.sig", false) {
        Ok(sig) => sig,
        Err(e) if e.contains("(404)") => {
            println!();
            return Err("the repository has no INDEX.sig: its package list is not signed. refused\n  (sign it on your computer: python3 tools/pkgtool.py index repo)".into());
        }
        Err(e) => return Err(e),
    };
    println!();
    // 1) 서명 확인. 서버가 준 내용을 하나라도 믿기 전에 먼저 해요.
    let keys = sign::trusted_keys();
    let signer = sign::check("INDEX", &bytes, sign::CONTEXT_INDEX, &sig, &keys)?;
    // 2) 저장하기 전에 읽을 수 있는지 확인해요. 망가진 색인으로 옛것을 덮지 않게요.
    let text = core::str::from_utf8(&bytes).map_err(|_| "INDEX is not text")?;
    let index = format::parse_index(text)?;
    // 3) 되돌리기 막기: 이미 받은(그리고 서명이 맞는) 색인보다 번호가 작으면 거절해요.
    if let Ok((old, _)) = load_index_with(&keys) {
        if index.serial < old.serial {
            return Err(format!(
                "this INDEX (serial {}) is OLDER than the one you already have (serial {}). refused\n  someone may be replaying an old package list to make you install old versions.\n  (if you really want to go back: rm {} and pkg update)",
                index.serial, old.serial, INDEX
            ));
        }
    }
    mkdir_all(VAR).map_err(|e| format!("{}: {}", VAR, e))?;
    write_file(INDEX, &bytes).map_err(|e| format!("{}: {}", INDEX, e))?;
    write_file(INDEX_SIG, &sig).map_err(|e| format!("{}: {}", INDEX_SIG, e))?;
    let _ = ulib::sync();
    println!("signature ok: signed by {} ({})", signer.name, signer.id);
    println!("{}{} packages available{} (index serial {})", color::GREEN, index.entries.len(), color::RESET, index.serial);
    let installed = load_installed()?;
    let newer = installed.iter().filter(|m| index.entries.iter().any(|e| e.name == m.name && e.version > m.version)).count();
    if newer > 0 {
        println!("{} installed package(s) can be upgraded (pkg upgrade)", newer);
    }
    Ok(())
}

/// 저장해 둔 색인을 읽어요. 디스크에 있는 것도 다시 서명을 확인해요(디스크의 파일을 누가 바꿨을 수도 있으니까).
fn load_index_with(keys: &[sign::Key]) -> Res<(Index, sign::Key)> {
    let bytes = read_file(INDEX).map_err(|_| String::from("no package list yet. run: pkg update"))?;
    let sig = read_file(INDEX_SIG).map_err(|_| String::from("the saved package list has no signature (from stage 9?). run: pkg update"))?;
    let signer = sign::check("the saved INDEX", &bytes, sign::CONTEXT_INDEX, &sig, keys).map_err(|e| format!("{}\n  run: pkg update", e))?;
    let text = core::str::from_utf8(&bytes).map_err(|_| "saved INDEX is not text")?;
    Ok((format::parse_index(text)?, signer.clone()))
}

fn load_index() -> Res<Vec<IndexEntry>> {
    Ok(load_index_with(&sign::trusted_keys())?.0.entries)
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
    let loaded = load_index_with(&sign::trusted_keys()).ok();
    let installed = load_installed()?;
    let e = loaded.as_ref().and_then(|(i, _)| i.entries.iter().find(|e| e.name == name));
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
        if let Some((index, key)) = &loaded {
            println!("  checked by : index serial {}, signed by {} ({})", index.serial, key.name, key.id);
        }
    }
    let needed_by: Vec<&str> = installed.iter().filter(|o| o.depends.iter().any(|d| d.name == name)).map(|o| o.name.as_str()).collect();
    match m {
        Some(m) => {
            println!("  installed  : version {}{}", m.version, if e.is_none() { " (not in the repository)" } else { "" });
            if !needed_by.is_empty() {
                println!("  needed by  : {}", needed_by.join(", "));
            }
            for f in m.files.iter().filter(|f| !is_signed_list(f)) {
                println!("    {}/{}", ROOT, f);
            }
            if let Some(f) = m.files.iter().find(|f| is_signed_list(f)) {
                println!("  signed list: {}/{}", ROOT, f);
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
        report_installed(install_bytes(&bytes, Some(e))?);
    }
    let _ = ulib::sync();
    println!("{}done.{}", color::GREEN, color::RESET);
    Ok(())
}

/// 내 디스크에 있는 .mpk 파일에서 설치해요. 색인이 없으니 옆의 FILE.mpk.sig로 패키지 자체의 서명을 확인해요(10단계).
/// 의존성은 이미 설치돼 있거나 색인에서 받을 수 있어야 해요.
fn install_file(path: &str) -> Res<()> {
    let bytes = read_file(path).map_err(|e| format!("{}: {}", path, e))?;
    let sig_path = format!("{}.sig", path);
    let sig = read_file(&sig_path).map_err(|_| format!("{}: no signature file {}. refused\n  (copy the .sig next to it: pkgtool.py makes NAME.mpk.sig beside every package)", path, sig_path))?;
    let keys = sign::trusted_keys();
    let signer = sign::check(path, &bytes, sign::CONTEXT_PACKAGE, &sig, &keys)?;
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
    println!("{} {} from {}: signed by {} ({}), crc ok", pkg.manifest.name, pkg.manifest.version, path, signer.name, signer.id);
    let done = install_bytes(&bytes, None)?;
    let _ = ulib::sync();
    report_installed(done);
    Ok(())
}

/// "installed (N files)". (51단계) 커널이 이 패키지의 프로그램을 실행해 주지 않을 것 같으면 그 까닭도 알려요.
fn report_installed((files, warning): (usize, Option<String>)) {
    println!("{}installed{} ({})", color::GREEN, color::RESET, plural(files, "file"));
    if let Some(w) = warning {
        println!("{}warning: {}{}", color::YELLOW, w, color::RESET);
    }
}

/// 검사를 다 통과한 뒤에야 디스크에 써요. 쓰는 순서: 파일들 -> (올리기면) 옛 파일 정리 -> 설치 기록.
/// 기록을 맨 마지막에 써서, 도중에 꺼져도 "깔렸다고 적혔는데 파일이 없는" 일은 없어요.
/// 돌려주는 값: (깐 파일 수, 사람에게 보여 줄 경고). 서명된 파일 목록은 우리가 덧붙인 것이라 파일 수에 안 넣어요.
fn install_bytes(bytes: &[u8], expected: Option<&IndexEntry>) -> Res<(usize, Option<String>)> {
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
        // (19단계) bin/ 아래 파일은 실행 권한을 줘요. 이제 실행 권한이 없으면 실행되지 않아요.
        let made = if path.starts_with("bin/") { write_exec_file(&full, data) } else { write_file(&full, data) };
        made.map_err(|e| format!("{}: {}", full, e))?;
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
    // 7) (51단계) 커널에게 새 목록 알리기
    Ok((m.files.iter().filter(|f| !is_signed_list(f)).count(), load_signed_list(&m.name, &pkg.files)))
}

fn is_signed_list(path: &str) -> bool {
    path.starts_with(format::SIGNED_DIR)
}

/// (51단계) 방금 깐 서명된 파일 목록을 커널이 읽게 해요. 믿을지는 커널이 서명을 보고 정하니, 여기선 경로만 말해요.
/// 파일은 이미 다 깔렸으니 거절당해도 설치 실패는 아니에요. 대신 돌려준 글을 경고로 보여 줘요.
fn load_signed_list(name: &str, files: &[(String, Vec<u8>)]) -> Option<String> {
    let status = read_file(PROC_SIGNED).ok()?; // 이 창구가 없는 커널이면 할 일이 없어요.
    let mode = status_line(&status, "mode").unwrap_or_default();
    let enforce = mode == "enforce";
    let list = format::signed_list(name);
    if !files.iter().any(|(p, _)| *p == list) {
        let runs = files.iter().any(|(p, d)| format::can_run(p, d));
        return (enforce && runs).then(|| {
            format!("{} has no signed file list, so the kernel will not run its programs (signed programs only)", name)
        });
    }
    let e = write_once(PROC_SIGNED, &format!("load {}/{}\n", ROOT, list)).err()?;
    if mode == "off" {
        return None; // 아무것도 막지 않는 상태라 알릴 것이 없어요. 커널 기록에는 남아요.
    }
    let status = read_file(PROC_SIGNED).unwrap_or_default();
    let reason = status_line(&status, "last_error").filter(|r| !r.is_empty()).unwrap_or_default();
    let effect = if enforce { "\n  its programs may not run: only signed programs do now" } else { "" };
    Some(format!("the kernel refused the signed file list of {}: {}{}{}{}", name, e, if reason.is_empty() { "" } else { ": " }, reason, effect))
}

/// /proc/signed에서 "열쇠: 값" (또는 "열쇠 값") 줄의 값
fn status_line(text: &[u8], key: &str) -> Option<String> {
    let text = core::str::from_utf8(text).ok()?;
    let rest = text.lines().filter_map(|l| l.strip_prefix(key)).find(|r| r.starts_with([':', ' ', '\t']))?;
    Some(rest.trim_start_matches(':').trim().to_string())
}

/// 이미 있는 파일에 한 번에 써요. write_file은 "없으면 만들기"로 여는데, /proc 안에는 만들 수 없어서 늘 거절돼요.
/// 나눠 쓰면 커널이 줄 하나를 두 명령으로 볼 수 있으니 write는 꼭 한 번이에요.
fn write_once(path: &str, line: &str) -> ulib::Result<()> {
    let fd = ulib::open(path, O_WRITE)?;
    let result = ulib::write(fd, line.as_bytes());
    let _ = ulib::close(fd);
    result.map(|_| ())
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
            if ulib::remove(&format!("{}/{}", ROOT, f)).is_ok() && !is_signed_list(f) {
                gone += 1;
            }
        }
        remove_empty_dirs(&m.files);
        // (51단계) 커널도 이 패키지의 지문을 잊게 해요(복사해 둔 파일도 더는 안 돌게). 목록이 없던 패키지면 거절이 정상이에요.
        if m.files.iter().any(|f| is_signed_list(f)) {
            let _ = write_once(PROC_SIGNED, &format!("unload {}\n", name));
        }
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

// ---------------------------------------------------------------------------
// key: 믿는 서명 키 (10단계)
// ---------------------------------------------------------------------------

fn key(args: &str) -> Res<()> {
    let (sub, rest) = ulib::split_first_word(args);
    match sub {
        "" | "list" => key_list(),
        "add" => key_add(rest.trim()),
        "remove" | "rm" => key_remove(rest.trim()),
        _ => Err("usage: pkg key list | pkg key add FILE.pub | pkg key remove ID".into()),
    }
}

fn key_list() -> Res<()> {
    let keys = sign::trusted_keys();
    if keys.is_empty() {
        println!("{}no trusted signing keys.{} pkg will refuse every package list and package file.", color::YELLOW, color::RESET);
        println!("  on your computer: python3 tools/pkgtool.py keygen NAME, then cargo build again");
        println!("  or here: pkg key add FILE.pub");
        return Ok(());
    }
    println!("{:<20} {:<16}  where", "NAME", "ID");
    for k in &keys {
        let place = if k.builtin { "built into the OS image" } else { "added with pkg key add" };
        println!("{}{:<20}{} {:<16}  {} ({})", color::CYAN, k.name, color::RESET, k.id, place, k.path);
    }
    Ok(())
}

/// 키 파일을 읽어 지문을 보여 주고, y라고 답하면 /disk/var/pkg/keys/<id>.pub로 복사해요.
/// 묻는 이유: 이 파일을 어디서 받았든(같은 저장소에서 받았을 수도 있어요) 진짜 내 키인지는 사람만
/// 알 수 있어요. 내 컴퓨터에서 pkgtool.py keygen이나 keys가 보여 준 id와 같은지 눈으로 비교하세요.
fn key_add(path: &str) -> Res<()> {
    if path.is_empty() {
        return Err("usage: pkg key add FILE.pub".into());
    }
    let bytes = read_file(path).map_err(|e| format!("{}: {}", path, e))?;
    let text = core::str::from_utf8(&bytes).map_err(|_| format!("{}: not text", path))?;
    let new = sign::parse_public_key(text, false, path).map_err(|e| format!("{}: {}", path, e))?;
    if let Some(k) = sign::trusted_keys().iter().find(|k| k.id == new.id) {
        println!("key {} ({}) is already trusted ({})", k.name, k.id, k.path);
        return Ok(());
    }
    println!("key name: {}", new.name);
    println!("key id  : {}{}{}", color::WHITE, new.id, color::RESET);
    let hex: String = new.key.iter().map(|b| format!("{:02x}", b)).collect();
    println!("key     : {}", hex);
    println!("anyone holding the secret half of this key can make packages this OS installs.");
    println!("compare the id with what pkgtool.py printed on YOUR computer (pkgtool.py keys).");
    print!("trust this key? [y/N] ");
    ulib::flush();
    let mut reader = ulib::LineReader::new(0);
    let answer = reader.next_line().unwrap_or("").trim().to_ascii_lowercase();
    if answer != "y" && answer != "yes" {
        println!("not added.");
        return Ok(());
    }
    mkdir_all(sign::DISK_DIR).map_err(|e| format!("{}: {}", sign::DISK_DIR, e))?;
    let dest = format!("{}/{}.pub", sign::DISK_DIR, new.id);
    write_file(&dest, &bytes).map_err(|e| format!("{}: {}", dest, e))?;
    let _ = ulib::sync();
    println!("{}trusted{} {} ({}) -> {}", color::GREEN, color::RESET, new.name, new.id, dest);
    Ok(())
}

fn key_remove(which: &str) -> Res<()> {
    if which.is_empty() {
        return Err("usage: pkg key remove ID (or NAME)".into());
    }
    let keys = sign::trusted_keys();
    let found: Vec<&sign::Key> = keys.iter().filter(|k| k.id == which || k.name == which).collect();
    let k = match found.as_slice() {
        [] => return Err(format!("no trusted key '{}' (see pkg key list)", which)),
        [k] => *k,
        _ => return Err(format!("several keys are named '{}'. use the id", which)),
    };
    if k.builtin {
        return Err(format!(
            "{} ({}) is built into the OS image. to drop it, delete keys/{}.pub on your computer and run cargo build",
            k.name, k.id, k.name
        ));
    }
    ulib::remove(&k.path).map_err(|e| format!("{}: {}", k.path, e))?;
    let _ = ulib::sync();
    println!("removed key {} ({}). packages signed only by it are refused from now on", k.name, k.id);
    Ok(())
}
