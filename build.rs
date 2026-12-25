//! 빌드 스크립트: 맨 위 폴더에서 `cargo build`/`cargo run`을 하면 먼저 이게 돌아요.
//! 7단계부터 이 스크립트가 "OS 한 벌"을 조립해요.
//!
//!   1. user/ 폴더의 사용자 프로그램들(shell, ls, cat, ...)을 빌드해요.
//!   2. rootfs/ 폴더의 파일과 사용자 프로그램을 묶어 초기 램디스크 이미지(initrd.img)를 만들어요.
//!      (10단계) keys/ 폴더의 공개 키(*.pub)도 /etc/pkg/keys/에 넣어요. pkg가 패키지 서명을 확인할 때
//!      믿는 키예요. 폴더는 환경 변수 MYOS_PKG_KEYS로 바꿀 수 있어요(자동 테스트가 그렇게 해요).
//!   3. kernel/ 폴더의 커널을 빌드해요.
//!   4. bootloader 크레이트(0.11)로 부팅 디스크 이미지 두 개를 만들어요.
//!        my_os-uefi.img: GPT 디스크. 그 안의 FAT "EFI 시스템 파티션"에
//!                        UEFI 부트로더(efi/boot/bootx64.efi), 커널, 램디스크가 들어가요.
//!        my_os-bios.img: MBR 디스크. 옛 BIOS용 부트로더 단계들과 같은 커널, 램디스크.
//!      커널 파일은 하나예요. 어느 부트로더로 왔든 커널은 같은 BootInfo를 받아요.
//!
//!   5. (42단계) 배포용 파일: xz로 압축한 램디스크(initrd-*.img.xz)와 심볼을 뺀 PVH 커널(ferrox-vmlinux.strip).
//!      MYOS_INITRD_XZ=1이면 4의 부팅 디스크 이미지에도 xz 램디스크를 넣어요. tools/mkdist.py가 target/dist/로 모아요.
//!
//! 만든 이미지의 경로는 환경 변수(UEFI_IMAGE, BIOS_IMAGE)로 src/main.rs에 넘겨요.
//! src/main.rs는 그 이미지로 QEMU를 띄우는 작은 프로그램이에요. 데이터 디스크(disk.img)가 없으면
//! 그 프로그램이 만들어요(6단계까지는 이 빌드 스크립트가 만들었어요).
//!
//! 램디스크 이미지 형식(직접 정한 아주 단순한 형식, 숫자는 모두 리틀 엔디언, 19단계):
//!   "MYOSINI2" (8바이트) | 항목 수 u32 |
//!   항목마다: 경로 길이 u16 | 경로 바이트 | 모드 u32 | uid u32 | gid u32 | 내용 길이 u32 | 내용 바이트
//!   모드는 리눅스 st_mode(종류 + 권한)예요. 폴더는 내용이 비고, 심볼릭 링크는 내용이 가리키는 경로예요.
//!
//! (19단계) 기본 명령은 busybox예요. c/busybox/applets.txt의 이름마다 /bin/busybox를 가리키는 링크를 만들어요.
//! 로그인 셸은 busybox의 ash(/bin/sh)이고, 예전 Rust 셸은 /bin/fsh로 남겨요.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// (28단계) GNU coreutils에서 쓰는 이름. busybox의 같은 이름 명령 대신 이걸 써요.
/// 빠진 것: chcon, runcon(SELinux 없음), who, users, pinky(로그인 기록 utmp 없음), kill, uptime, hostname(busybox 것).
const GNU_COREUTILS: &[&str] = &[
    "[", "b2sum", "base32", "base64", "basename", "basenc", "cat", "chgrp", "chmod", "chown", "chroot", "cksum", "comm",
    "cp", "csplit", "cut", "date", "dd", "df", "dir", "dircolors", "dirname", "du", "echo", "env", "expand", "expr",
    "factor", "false", "fmt", "fold", "groups", "head", "hostid", "id", "install", "join", "link", "ln", "logname", "ls",
    "md5sum", "mkdir", "mkfifo", "mknod", "mktemp", "mv", "nice", "nl", "nohup", "nproc", "numfmt", "od", "paste",
    "pathchk", "pr", "printenv", "printf", "ptx", "pwd", "readlink", "realpath", "rm", "rmdir", "seq", "sha1sum",
    "sha224sum", "sha256sum", "sha384sum", "sha512sum", "shred", "shuf", "sleep", "sort", "split", "stat", "stty",
    "sum", "sync", "tac", "tail", "tee", "test", "timeout", "touch", "tr", "true", "truncate", "tsort", "tty", "uname",
    "unexpand", "uniq", "unlink", "vdir", "wc", "whoami", "yes",
];

/// 사용자 프로그램 이름. user/src/bin/<이름>.rs 가 /bin/<이름> 이 돼요.
/// (19단계) ls, cat, grep 같은 이름은 busybox의 진짜 리눅스 명령이 맡아요. 그래서 겹치는 Rust 프로그램은 뺐어요.
const PROGRAMS: &[&str] = &[
    "hello", "counter", "bad", "udpsend", "udpecho", "http",
    // 8단계: fork 실험
    "forktest",
    // 9단계: 패키지 관리자. (fortune, calc 같은 데모 프로그램은 램디스크에 넣지 않아요. 패키지로만 받아요.)
    "pkg",
];

/// (19단계) 예전 셸(fsh)에만 있던 Ferrox 전용 명령. 같은 이름의 작은 스크립트가 fsh에게 넘겨요.
const FSH_COMMANDS: &[&str] = &["lockstat", "mem", "format", "dhcp", "lspci"];

const S_IFDIR: u32 = 0o040000;
const S_IFREG: u32 = 0o100000;
const S_IFLNK: u32 = 0o120000;

/// 램디스크에 들어갈 항목 하나
struct Entry {
    mode: u32,
    uid: u32,
    gid: u32,
    data: Vec<u8>,
}

fn file(mode: u32, data: Vec<u8>) -> Entry {
    Entry { mode: S_IFREG | mode, uid: 0, gid: 0, data }
}

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let target_json = root.join("kernel/x86_64-my_os.json");

    // 이 파일들이 바뀌었을 때만 다시 실행해요. (kernel/target, user/target은 빼야 해요.
    // 빌드할 때마다 바뀌는 폴더라, 넣으면 매번 처음부터 다시 빌드해요.)
    for path in [
        "user/src", "user/Cargo.toml", "user/link.ld", "user/build.rs", "user/.cargo",
        "kernel/src", "kernel/xz", "kernel/Cargo.toml", "kernel/x86_64-my_os.json", "kernel/.cargo",
        "rootfs", "c",
    ] {
        println!("cargo:rerun-if-changed={}", path);
    }
    let keys_dir = env::var("MYOS_PKG_KEYS").map(PathBuf::from).unwrap_or_else(|_| root.join("keys"));
    println!("cargo:rerun-if-env-changed=MYOS_PKG_KEYS");
    println!("cargo:rerun-if-changed={}", keys_dir.display());
    println!("cargo:rerun-if-env-changed=MYOS_CC");
    println!("cargo:rerun-if-env-changed=MYOS_MUSL_LDSO");

    // --- 1. 사용자 프로그램 ----------------------------------------------------
    // 사용자 프로그램은 크기가 작은 게 좋아서 언제나 release로 빌드해요.
    run_cargo(&root.join("user"), &["build", "--release", "--bins", "--target", target_json.to_str().unwrap()], "user programs in user/");

    // --- 2. 램디스크 이미지 ----------------------------------------------------
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    collect_dir(&root.join("rootfs"), "", &mut files);
    let mut entries: BTreeMap<String, Entry> = BTreeMap::new();
    for (path, data) in files.drain(..) {
        // 실행 파일 폴더의 파일과 "#!" 스크립트는 rwxr-xr-x, 비밀번호 파일은 root만, 나머지는 rw-r--r--
        let mode = if path == "/etc/shadow" {
            0o600
        } else if data.starts_with(b"#!") || path.starts_with("/bin/") || path.starts_with("/sbin/") || path.starts_with("/usr/bin/") {
            0o755
        } else {
            0o644
        };
        entries.insert(path, file(mode, data));
    }
    let bin_dir = root.join("user/target/x86_64-my_os/release");
    for name in PROGRAMS {
        let data = fs::read(bin_dir.join(name)).unwrap_or_else(|e| panic!("missing user program {}: {}", name, e));
        entries.insert(format!("/bin/{}", name), file(0o755, data));
    }
    // 예전 Rust 셸. busybox가 없으면 커널이 이걸 로그인 셸로 띄워요.
    let shell = fs::read(bin_dir.join("shell")).unwrap();
    entries.insert("/bin/fsh".to_string(), file(0o755, shell));
    // (11단계) 리눅스용 C 프로그램: c/programs/*.c 와 Lua를 musl로 빌드해서 /bin에 넣어요.
    build_c_programs(&root, &out_dir, &mut files);
    // (13단계) pigz: 스레드로 여러 조각을 한꺼번에 압축하는 진짜 pthread 프로그램. c/pigz/build.sh로 만든 파일이에요.
    match fs::read(root.join("c/pigz/pigz")) {
        Ok(data) => files.push(("/bin/pigz".to_string(), data)),
        Err(_) => println!("cargo:warning=c/pigz/pigz is missing: /bin/pigz is left out (run sh c/pigz/build.sh)"),
    }
    for (path, data) in files.drain(..) {
        entries.insert(path, file(0o755, data));
    }
    // (26단계) musl의 동적 로더는 ldd라는 이름으로 부르면 프로그램이 쓰는 공유 라이브러리를 보여 줘요.
    if entries.contains_key("/lib/ld-musl-x86_64.so.1") {
        entries.insert("/usr/bin/ldd".to_string(), Entry { mode: S_IFLNK | 0o777, uid: 0, gid: 0, data: b"/lib/ld-musl-x86_64.so.1".to_vec() });
    }
    // (20단계) bash, nano, man(mandoc), sudo: c/ports/build.sh로 만든 고치지 않은 프로그램이에요.
    // sudo는 setuid root(4755)라야 다른 사람 권한으로 명령을 돌릴 수 있어요.
    let ports = root.join("c/ports/bin");
    let mut have_ports = 0;
    // (48단계) strace는 시험 이미지에만 넣어요(TEST_PROGRAMS). 다른 판에서는 pkg install strace로 받아요(ports/strace).
    match fs::read(ports.join("strace")) {
        Ok(data) => {
            entries.insert("/bin/strace".to_string(), file(0o755, data));
        }
        Err(_) => println!("cargo:warning=c/ports/bin/strace is missing: the test image has no strace (run sh c/ports/build.sh strace)"),
    }
    for (name, path, mode) in [("bash", "/bin/bash", 0o755), ("nano", "/usr/bin/nano", 0o755), ("mandoc", "/usr/bin/mandoc", 0o755),
                               ("sudo", "/usr/bin/sudo", 0o4755), ("visudo", "/usr/sbin/visudo", 0o755)] {
        match fs::read(ports.join(name)) {
            Ok(data) => {
                entries.insert(path.to_string(), file(mode, data));
                have_ports += 1;
            }
            Err(_) => println!("cargo:warning=c/ports/bin/{} is missing: {} is left out (run sh c/ports/build.sh)", name, path),
        }
    }
    if entries.contains_key("/usr/bin/mandoc") {
        // mandoc은 불린 이름을 보고 man/apropos/whatis/makewhatis처럼 동작해요.
        for link in ["/usr/bin/man", "/usr/bin/apropos", "/usr/bin/whatis", "/usr/sbin/makewhatis"] {
            entries.insert(link.to_string(), Entry { mode: S_IFLNK | 0o777, uid: 0, gid: 0, data: b"/usr/bin/mandoc".to_vec() });
        }
    }
    // (21단계) ssh: dropbear 하나가 서버(dropbear), 클라이언트(dbclient = ssh), scp, 키 만들기(dropbearkey)를 다 해요.
    // 불린 이름을 보고 무엇을 할지 정해요. sftp-server는 OpenSSH의 것이에요(요즘 scp와 WinSCP는 SFTP로 옮겨요).
    match fs::read(ports.join("dropbearmulti")) {
        Ok(data) => {
            entries.insert("/usr/sbin/dropbearmulti".to_string(), file(0o755, data));
            for link in ["/usr/sbin/dropbear", "/usr/bin/dbclient", "/usr/bin/ssh", "/usr/bin/scp", "/usr/bin/dropbearkey",
                         "/usr/bin/dropbearconvert"] {
                entries.insert(link.to_string(), Entry { mode: S_IFLNK | 0o777, uid: 0, gid: 0, data: b"/usr/sbin/dropbearmulti".to_vec() });
            }
        }
        Err(_) => println!("cargo:warning=c/ports/bin/dropbearmulti is missing: ssh is left out (run sh c/ports/build.sh dropbear)"),
    }
    match fs::read(ports.join("sftp-server")) {
        Ok(data) => { entries.insert("/usr/libexec/sftp-server".to_string(), file(0o755, data)); }
        Err(_) => println!("cargo:warning=c/ports/bin/sftp-server is missing: sftp is left out (run sh c/ports/build.sh sftp)"),
    }
    // (21단계) TLS: curl(mbedTLS), HTTPS 앞단 서버 tlsd, 모질라 루트 인증서 묶음.
    for (name, path) in [("curl", "/usr/bin/curl"), ("tlsd", "/usr/sbin/tlsd")] {
        match fs::read(ports.join(name)) {
            Ok(data) => { entries.insert(path.to_string(), file(0o755, data)); }
            Err(_) => println!("cargo:warning=c/ports/bin/{} is missing: {} is left out (run sh c/ports/build.sh)", name, path),
        }
    }
    // (31단계) openssl 명령: 인증서·키 만들기, s_client로 TLS 서버 보기, 해시, 난수.
    match fs::read(ports.join("openssl")) {
        Ok(data) => {
            entries.insert("/usr/bin/openssl".to_string(), file(0o755, data));
            if let Ok(cnf) = fs::read(ports.join("openssl.cnf")) {
                entries.insert("/etc/ssl/openssl.cnf".to_string(), file(0o644, cnf));
            }
        }
        Err(_) => println!("cargo:warning=c/ports/bin/openssl is missing: openssl is left out (run sh c/ports/build.sh openssl)"),
    }
    // (45단계) 같이 쓰는 라이브러리: OpenSSL(libcrypto, libssl), libcurl(OpenSSL로), zlib.
    // 전에는 python3, openssl, curl, git-remote-http가 저마다 OpenSSL이나 mbedTLS를 안에 넣었어요.
    // 이제 /usr/lib에 한 벌만 두고 같이 써요. 프로그램의 RUNPATH($ORIGIN/../lib)와 musl의 기본 자리(/usr/lib)가 여기예요.
    // git-remote-curl.so는 git의 https 도우미예요(git이 https 주소를 볼 때만 dlopen해요).
    for name in ["libcrypto.so.3", "libssl.so.3", "libcurl.so.4", "libz.so.1", "git-remote-curl.so"] {
        match fs::read(ports.join("lib").join(name)) {
            Ok(data) => {
                entries.insert(format!("/usr/lib/{}", name), file(0o755, data));
            }
            Err(_) => println!("cargo:warning=c/ports/bin/lib/{} is missing: python3, openssl, curl and git need it (run sh c/ports/build.sh)", name),
        }
    }
    // (31단계) git의 http·https 전송: git이 https://... 주소를 보면 git-remote-https를 불러요(libcurl).
    // git이 하위 프로그램을 찾는 자리(exec-path)는 /usr/libexec/git-core예요.
    // (45단계) 도우미는 git과 합쳤어요. git이 부른 이름을 보고 /usr/lib/git-remote-curl.so를 불러 도우미로 돌아요.
    // 그래서 이 이름들은 git을 가리키는 링크예요.
    if ports.join("git").exists() {
        for link in ["git-remote-http", "git-remote-https", "git-remote-ftp", "git-remote-ftps"] {
            entries.insert(format!("/usr/libexec/git-core/{}", link),
                           Entry { mode: S_IFLNK | 0o777, uid: 0, gid: 0, data: b"/usr/bin/git".to_vec() });
        }
    }
    // (27단계) git: 하위 명령은 대부분 git 안에 있어요. ssh로 clone/push할 때 상대가 부르는 이름도 git으로 이어요.
    match fs::read(ports.join("git")) {
        Ok(data) => {
            entries.insert("/usr/bin/git".to_string(), file(0o755, data));
            for link in ["/usr/bin/git-upload-pack", "/usr/bin/git-receive-pack", "/usr/bin/git-upload-archive"] {
                entries.insert(link.to_string(), Entry { mode: S_IFLNK | 0o777, uid: 0, gid: 0, data: b"git".to_vec() });
            }
        }
        Err(_) => println!("cargo:warning=c/ports/bin/git is missing: git is left out (run sh c/ports/build.sh git)"),
    }
    // (27단계) Python 3.12: 확장 모듈을 모두 안에 넣은 python3 하나(musl 동적 링크)와, 미리 컴파일한 표준 라이브러리 zip이에요.
    // python3는 /usr/lib/python312.zip을 보고 자기 자리(prefix=/usr)를 알아요.
    match (fs::read(ports.join("python3")), fs::read(ports.join("python312.zip"))) {
        (Ok(bin), Ok(zip)) => {
            entries.insert("/usr/bin/python3".to_string(), file(0o755, bin));
            entries.insert("/usr/lib/python312.zip".to_string(), file(0o644, zip));
            for link in ["/usr/bin/python", "/usr/bin/python3.12"] {
                entries.insert(link.to_string(), Entry { mode: S_IFLNK | 0o777, uid: 0, gid: 0, data: b"python3".to_vec() });
            }
        }
        _ => println!("cargo:warning=c/ports/bin/python3 or python312.zip is missing: python is left out (run sh c/ports/build.sh python)"),
    }
    // (31단계) pip: 미리 컴파일한 pip.zip을 site-packages에 두고, pip.pth가 그 zip을 sys.path에 넣어요.
    // pip install은 같은 site-packages(램 디스크)에 풀어요. 설정은 /etc/pip.conf.
    match fs::read(ports.join("pip.zip")) {
        Ok(zip) if entries.contains_key("/usr/bin/python3") => {
            entries.insert("/usr/lib/python3.12/site-packages/pip.zip".to_string(), file(0o644, zip));
            entries.insert("/usr/lib/python3.12/site-packages/pip.pth".to_string(), file(0o644, b"pip.zip\n".to_vec()));
            let script = b"#!/usr/bin/python3\n# pip from /usr/lib/python3.12/site-packages/pip.zip\nimport sys\nfrom pip._internal.cli.main import main\nsys.exit(main())\n";
            for name in ["/usr/bin/pip", "/usr/bin/pip3", "/usr/bin/pip3.12"] {
                entries.insert(name.to_string(), file(0o755, script.to_vec()));
            }
            // 설치 기록(pip-24.0.dist-info): pip list에 pip가 보이고, pip install -U pip가 옛 것을 지울 수 있어요.
            if let Ok(dir) = fs::read_dir(&ports) {
                for d in dir.flatten().filter(|d| d.file_name().to_string_lossy().ends_with(".dist-info")) {
                    let di = d.file_name().to_string_lossy().into_owned();
                    for f in fs::read_dir(d.path()).into_iter().flatten().flatten() {
                        entries.insert(format!("/usr/lib/python3.12/site-packages/{}/{}", di, f.file_name().to_string_lossy()),
                                       file(0o644, fs::read(f.path()).unwrap()));
                    }
                    entries.insert(format!("/usr/lib/python3.12/site-packages/{}", di),
                                   Entry { mode: S_IFDIR | 0o755, uid: 0, gid: 0, data: Vec::new() });
                }
            }
        }
        _ => println!("cargo:warning=c/ports/bin/pip.zip is missing: pip is left out (run sh c/ports/build.sh python)"),
    }
    // (28단계) GNU coreutils: 프로그램 하나(/usr/bin/coreutils)가 부른 이름대로 ls, sort, date ...가 돼요.
    // busybox와 이름이 겹치면 GNU가 이겨요(에이전트와 스크립트는 GNU의 옵션과 출력을 기대해요).
    // 링크는 busybox가 쓰던 자리(/bin/ls, /usr/bin/sort ...)에 두고, 없던 이름은 /usr/bin에 둬요.
    let mut gnu: Vec<&str> = Vec::new();
    match fs::read(ports.join("coreutils")) {
        Ok(data) => {
            entries.insert("/usr/bin/coreutils".to_string(), file(0o755, data));
            let applets = fs::read_to_string(root.join("c/busybox/applets.txt")).unwrap_or_default();
            for name in GNU_COREUTILS {
                let at = applets.lines().map(str::trim).find(|l| l.rsplit('/').next() == Some(*name));
                let path = match at {
                    Some(l) => format!("/{}", l.trim_start_matches('/')),
                    None => format!("/usr/bin/{}", name),
                };
                if entries.contains_key(&path) {
                    continue; // 같은 자리에 진짜 프로그램이 이미 있어요.
                }
                entries.insert(path, Entry { mode: S_IFLNK | 0o777, uid: 0, gid: 0, data: b"/usr/bin/coreutils".to_vec() });
                gnu.push(name);
            }
        }
        Err(_) => println!("cargo:warning=c/ports/bin/coreutils is missing: busybox gives ls, sort, date ... (run sh c/ports/build.sh coreutils)"),
    }
    match fs::read(ports.join("ca-certificates.crt")) {
        Ok(data) => {
            entries.insert("/etc/ssl/certs/ca-certificates.crt".to_string(), file(0o644, data));
            entries.insert("/etc/ssl/cert.pem".to_string(),
                           Entry { mode: S_IFLNK | 0o777, uid: 0, gid: 0, data: b"certs/ca-certificates.crt".to_vec() });
        }
        Err(_) => println!("cargo:warning=c/ports/bin/ca-certificates.crt is missing (run sh c/ports/build.sh certs)"),
    }
    // (41단계) 시간대 자료(IANA tzdata): c/zoneinfo/zoneinfo.bin(tools/mkzoneinfo.py로 만들어요)을 풀어
    // /usr/share/zoneinfo에 넣어요. /etc/localtime은 UTC를 가리키고, 명령줄 ferrox.tz=가 있으면 svd가 바꿔요.
    match fs::read(root.join("c/zoneinfo/zoneinfo.bin")) {
        Ok(data) => {
            for (path, entry) in zoneinfo_entries(&data) {
                entries.insert(format!("/usr/share/zoneinfo/{}", path), entry);
            }
        }
        Err(_) => println!("cargo:warning=c/zoneinfo/zoneinfo.bin is missing (run python3 tools/mkzoneinfo.py)"),
    }
    entries.insert("/etc/localtime".to_string(), link("/usr/share/zoneinfo/UTC"));
    // (42단계) 커널 안에는 한글·라틴 글꼴만 있어요. 전체 Unifont(c/fonts/unifont.bin)는 여기 두고 커널이 켤 때 읽어요.
    println!("cargo:rerun-if-changed={}", root.join("c/fonts/unifont.bin").display());
    match fs::read(root.join("c/fonts/unifont.bin")) {
        Ok(data) => {
            entries.insert("/usr/share/consolefonts".to_string(), Entry { mode: S_IFDIR | 0o755, uid: 0, gid: 0, data: Vec::new() });
            entries.insert("/usr/share/consolefonts/unifont.bin".to_string(), file(0o644, data));
        }
        Err(_) => println!("cargo:warning=c/fonts/unifont.bin is missing: the console shows only Korean and Latin glyphs"),
    }
    if entries.contains_key("/bin/bash") {
        entries.insert("/usr/bin/bash".to_string(), Entry { mode: S_IFLNK | 0o777, uid: 0, gid: 0, data: b"/bin/bash".to_vec() });
    }
    // 설명서: c/ports/man의 페이지(bash.1, sudo.8, ...)와 rootfs의 Ferrox 설명서를 /usr/share/man/manN에 넣어요.
    if let Ok(dir) = fs::read_dir(root.join("c/ports/man")) {
        for entry in dir.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(sec) = name.rsplit('.').next().filter(|s| s.len() == 1) {
                entries.insert(format!("/usr/share/man/man{}/{}", sec, name), file(0o644, fs::read(entry.path()).unwrap()));
            }
        }
    }
    let _ = have_ports;
    // man이 찾는 목록(mandoc.db)을 미리 만들어 둬요. 없으면 apropos가 비고 man이 "makewhatis를 돌리라"고 해요.
    if let Some(db) = make_mandoc_db(&ports.join("mandoc"), &out_dir, &entries) {
        entries.insert("/usr/share/man/mandoc.db".to_string(), file(0o644, db));
    }
    // sudoers는 root만 읽을 수 있어야 sudo가 받아들여요.
    if let Some(e) = entries.get_mut("/etc/sudoers") {
        e.mode = S_IFREG | 0o440;
    }
    // (12단계, 19단계) busybox: 고치지 않은 리눅스 명령 모음. c/busybox/build.sh로 만든 파일을 그대로 넣어요.
    match fs::read(root.join("c/busybox/busybox")) {
        Ok(data) => {
            // (20단계) setuid root: su, passwd, login만 root 권한을 쓰고, 나머지 명령은 busybox가 스스로 권한을 내려놓아요.
            entries.insert("/bin/busybox".to_string(), file(0o4755, data));
            let list = fs::read_to_string(root.join("c/busybox/applets.txt")).unwrap_or_default();
            // 같은 이름의 진짜 프로그램(예: 우리 /bin/svc)이 있으면 그쪽이 이기도록 링크를 만들지 않아요.
            let real: Vec<String> = entries.iter()
                .filter(|(p, e)| e.mode & 0o170000 == S_IFREG && ["/bin/", "/sbin/", "/usr/bin/", "/usr/sbin/"].iter().any(|d| p.starts_with(d)))
                .map(|(p, _)| p.rsplit('/').next().unwrap().to_string())
                .collect();
            for line in list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
                let path = format!("/{}", line.trim_start_matches('/'));
                let name = path.rsplit('/').next().unwrap();
                if real.iter().any(|r| r == name) || FSH_COMMANDS.contains(&name) || gnu.contains(&name) || entries.contains_key(&path) {
                    continue;
                }
                entries.insert(path, Entry { mode: S_IFLNK | 0o777, uid: 0, gid: 0, data: b"/bin/busybox".to_vec() });
            }
        }
        Err(_) => println!("cargo:warning=c/busybox/busybox is missing: /bin/busybox is left out, the old shell fsh is used (run sh c/busybox/build.sh)"),
    }
    for name in FSH_COMMANDS {
        let script = format!("#!/bin/sh\n# Ferrox 전용 명령: 예전 셸(fsh)의 내장 명령으로 넘겨요.\nexec /bin/fsh -c \"{} $*\"\n", name);
        entries.insert(format!("/bin/{}", name), file(0o755, script.into_bytes()));
    }
    // 폴더: 일반 사용자 user(1000)의 집, 그 밖의 표준 폴더
    for (dir, mode, uid) in [("/home/user", 0o755, 1000), ("/usr/local/bin", 0o755, 0), ("/var/run", 0o755, 0),
                             ("/run", 0o755, 0), ("/etc/profile.d", 0o755, 0), ("/opt", 0o755, 0), ("/srv", 0o755, 0),
                             ("/var/db/sudo", 0o700, 0), ("/var/db/sudo/lectured", 0o700, 0), ("/usr/share/man", 0o755, 0),
                             // (27단계) python3는 lib-dynload가 있어야 exec_prefix를 찾았다고 봐요(빈 폴더). git init은 templates를 봐요.
                             ("/usr/lib/python3.12", 0o755, 0), ("/usr/lib/python3.12/lib-dynload", 0o755, 0), ("/run/shm", 0o1777, 0),
                             ("/usr/lib/python3.12/site-packages", 0o755, 0), ("/usr/libexec/git-core", 0o755, 0),
                             ("/usr/share/git-core", 0o755, 0), ("/usr/share/git-core/templates", 0o755, 0)] {
        entries.insert(dir.to_string(), Entry { mode: S_IFDIR | mode, uid, gid: uid, data: Vec::new() });
    }
    // (10단계) 패키지 서명을 확인할 공개 키. 공개 키(.pub)만 넣어요. 비밀 키(.secret)는 절대 넣지 않아요.
    let mut keys = 0;
    if let Ok(dir) = fs::read_dir(&keys_dir) {
        for entry in dir.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".secret") {
                println!("cargo:warning={} is a SECRET key inside {}. it is NOT put into the OS image, but move it out (pkgtool.py keeps secret keys in ~/.config/my_os/keys)", name, keys_dir.display());
                continue;
            }
            if !name.ends_with(".pub") || name.len() > 30 {
                continue;
            }
            let data = fs::read(entry.path()).unwrap();
            if !data.starts_with(b"my_os public key 1") {
                panic!("{} is not a my_os public key file", entry.path().display());
            }
            entries.insert(format!("/etc/pkg/keys/{}", name), file(0o644, data));
            keys += 1;
        }
    }
    if keys == 0 {
        println!("cargo:warning=no package signing keys in {}: pkg will refuse every repository. make one: python3 tools/pkgtool.py keygen NAME", keys_dir.display());
    }
    // --- (39단계) 세 가지 램디스크 ------------------------------------------------
    // 지금까지 모은 entries는 "모든 것"이에요(배포 프로그램 + 시험 프로그램).
    //   전체판(full)  = 모든 것 - 시험 프로그램.            배포하는 큰 이미지(Python, git, OpenSSL ...)
    //   핵심판(core)  = busybox + Ferrox 도구 + 설정만.     큰 프로그램은 서명된 pkg 패키지로 받아요(ports/).
    //   시험판        = 모든 것.                              MYOS_TEST_IMAGE=1일 때 전체판 자리에 들어가요(tools/run_tests.py).
    println!("cargo:rerun-if-env-changed=MYOS_TEST_IMAGE");
    let test_image = env::var("MYOS_TEST_IMAGE").map(|v| v == "1").unwrap_or(false);
    let applets = fs::read_to_string(root.join("c/busybox/applets.txt")).unwrap_or_default();
    entries.insert("/etc/ferrox/edition".to_string(), file(0o644, b"full\n".to_vec()));
    let full = without_test_programs(&entries);
    let core = core_profile(&full, &applets);
    let initrd_full = out_dir.join("initrd-full.img");
    let initrd_core = out_dir.join("initrd-core.img");
    fs::write(&initrd_full, initrd_image(&full)).expect("could not write initrd-full.img");
    fs::write(&initrd_core, initrd_image(&core)).expect("could not write initrd-core.img");
    let initrd = if test_image {
        let path = out_dir.join("initrd-test.img");
        fs::write(&path, initrd_image(&entries)).expect("could not write initrd-test.img");
        path
    } else {
        initrd_full.clone()
    };

    // --- (42단계) xz로 압축한 램디스크 ---------------------------------------------
    // 커널은 첫 바이트가 xz 표시(FD 37 7A 58 5A 00)면 램디스크를 풀어서 써요(kernel/xz/src/xz.rs, LZMA2만).
    // 핵심판은 언제나 만들어요(약 1.4초). 전체판(약 36초)은 release 빌드나 MYOS_INITRD_XZ=1일 때만 만들어요.
    // 내용(FNV-1a)이 같으면 전에 만든 파일을 그대로 써요(옆의 .src 파일에 적어 둬요).
    // MYOS_INITRD_XZ=1이면 부팅 디스크 이미지(bios, uefi)와 실행기(-initrd)도 압축한 램디스크를 써요.
    println!("cargo:rerun-if-env-changed=MYOS_INITRD_XZ");
    let use_xz = env::var("MYOS_INITRD_XZ").map(|v| v == "1").unwrap_or(false);
    let release_build = env::var("PROFILE").map(|p| p == "release").unwrap_or(false);
    let initrd_core_xz = out_dir.join("initrd-core.img.xz");
    let initrd_full_xz = out_dir.join("initrd-full.img.xz");
    xz_file(&initrd_core, &initrd_core_xz);
    if release_build || use_xz {
        xz_file(&initrd_full, &initrd_full_xz);
    }
    let initrd_xz = if test_image {
        let path = out_dir.join("initrd-test.img.xz");
        if use_xz {
            xz_file(&initrd, &path);
        }
        path
    } else {
        initrd_full_xz.clone()
    };
    let (boot_initrd, boot_initrd_core) = if use_xz {
        (initrd_xz.clone(), initrd_core_xz.clone())
    } else {
        (initrd.clone(), initrd_core.clone())
    };

    // --- 3. 커널 -------------------------------------------------------------
    // 바깥 빌드가 release(`cargo run --release`)면 커널도 release로 빌드해요.
    let release = env::var("PROFILE").map(|p| p == "release").unwrap_or(false);
    let mut args = vec!["build"];
    if release {
        args.push("--release");
    }
    run_cargo(&root.join("kernel"), &args, "the kernel in kernel/");
    let kernel = root
        .join("kernel/target/x86_64-my_os")
        .join(if release { "release" } else { "debug" })
        .join("kernel");

    // --- 4. 부팅 디스크 이미지 --------------------------------------------------
    // (39단계) 전체판(또는 시험판)과 핵심판, 두 벌을 만들어요. 커널은 같은 파일이에요.
    // (42단계) MYOS_INITRD_XZ=1이면 압축한 램디스크를 넣어요.
    // release 빌드는 심볼을 뺀 커널을 넣어요(배포 이미지·ISO가 작아져요). debug는 지금까지처럼 그대로예요.
    let image_kernel = if release {
        let path = out_dir.join("kernel.strip");
        strip_elf(&kernel, &path);
        path
    } else {
        kernel.clone()
    };
    for (suffix, ramdisk, key) in [("", &boot_initrd, ""), ("-core", &boot_initrd_core, "_CORE")] {
        let uefi_image = out_dir.join(format!("my_os{}-uefi.img", suffix));
        let bios_image = out_dir.join(format!("my_os{}-bios.img", suffix));
        let mut builder = bootloader::DiskImageBuilder::new(image_kernel.clone());
        builder.set_ramdisk(ramdisk.clone());
        builder.create_uefi_image(&uefi_image).expect("could not create the UEFI disk image");
        builder.create_bios_image(&bios_image).expect("could not create the BIOS disk image");
        println!("cargo:rustc-env=UEFI_IMAGE{}={}", key, uefi_image.display());
        println!("cargo:rustc-env=BIOS_IMAGE{}={}", key, bios_image.display());
    }
    println!("cargo:rustc-env=KERNEL_ELF={}", kernel.display());

    // --- 5. (22단계) VM 관리자가 바로 켜는 커널 파일(PVH) ------------------------------------
    // 같은 커널 ELF를 복사하고, LOAD 구역의 물리 주소(p_paddr)만 "가상 주소 - 0xffffffff80000000 + 2 MiB"로 고쳐요.
    // QEMU의 -kernel과 Firecracker는 이 물리 주소에 커널을 올리고, 커널 안의 "Xen" ELF 노트(kernel/src/pvh.rs)를 보고
    // 32비트 진입 코드로 켜요. 램디스크(initrd.img)는 따로 넘겨요. 펌웨어도 부트로더도 거치지 않아요.
    let vmlinux = out_dir.join("ferrox-vmlinux");
    let mut elf = fs::read(&kernel).expect("could not read the kernel ELF");
    set_pvh_physical_addresses(&mut elf);
    fs::write(&vmlinux, &elf).expect("could not write ferrox-vmlinux");
    println!("cargo:rustc-env=VMLINUX={}", vmlinux.display());
    // (42단계) 배포용 커널: 디버그 정보와 심볼을 뺀 PVH 커널(프로그램 헤더와 PVH 노트는 그대로예요).
    let vmlinux_strip = out_dir.join("ferrox-vmlinux.strip");
    strip_elf(&vmlinux, &vmlinux_strip);
    println!("cargo:rustc-env=VMLINUX_STRIP={}", vmlinux_strip.display());
    println!("cargo:rustc-env=INITRD_CORE_XZ={}", initrd_core_xz.display());
    println!("cargo:rustc-env=INITRD_FULL_XZ={}", initrd_full_xz.display());
    println!("cargo:rustc-env=INITRD_XZ={}", initrd_xz.display());
    println!("cargo:rustc-env=MYOS_INITRD_XZ={}", if use_xz { "1" } else { "0" });
    println!("cargo:rustc-env=INITRD={}", initrd.display());
    println!("cargo:rustc-env=INITRD_CORE={}", initrd_core.display());
    println!("cargo:rustc-env=C_BUILD_DIR={}", out_dir.join("c-build").display());
    println!("cargo:rustc-env=INITRD_FULL={}", initrd_full.display());
    println!("cargo:rustc-env=MYOS_TEST_IMAGE={}", if test_image { "1" } else { "0" });
}

/// (39단계) 시험에만 쓰는 프로그램. 배포 이미지(전체판, 핵심판)에는 넣지 않고 시험판(MYOS_TEST_IMAGE=1)에만 넣어요.
/// /bin/<이름>이에요. libgreet.so는 cdynlib이 쓰는 시험용 공유 라이브러리예요.
pub const TEST_PROGRAMS: &[&str] = &[
    // Rust 사용자 프로그램
    "hello", "counter", "bad", "udpsend", "udpecho", "forktest",
    // c/programs의 시험 프로그램
    "cconn", "ccrash", "cdlopen", "cdynamic", "cdynlib", "ceventfd", "cfile", "chello", "chttpget", "cinfo", "clinux",
    "cmem", "cnettest", "cproc", "cpty", "csched", "csecure", "cshm", "csignal", "csmp", "cstress", "ctcpserve",
    "cthread", "ctime", "cudpecho", "cunix", "cvsock",
    // (48단계) 리눅스 호환
    "cptrace", "ctrap", "cseccomp", "cposixtimer", "cpidfd", "cxattr", "cfsmisc", "cnamespace", "csysmisc", "strace",
    "csecfix", "capk", "cchroot", "cflock", "cshare",
    // (54단계) 디스크에 크게 쓰는 빠르기와 그동안 다른 프로그램이 도는 정도
    "cdiskload",
];
const TEST_FILES: &[&str] = &["/lib/libgreet.so"];

/// (39단계) 핵심판에서 빼는 것: 큰 리눅스 프로그램(c/ports)과 그 설정·설명서. 핵심판에서는 `pkg install`로 받아요
/// (ports/ 폴더의 조리법, tools/pkgtool.py ports). 이 이름을 가리키던 링크(/usr/bin/man, /bin/ls -> coreutils ...)는
/// core_profile이 따라서 지우거나 busybox로 바꿔요.
const FULL_ONLY: &[&str] = &[
    "/bin/bash", "/bin/lua", "/bin/pigz",
    "/usr/bin/nano", "/usr/bin/mandoc", "/usr/bin/sudo", "/usr/sbin/visudo", "/usr/sbin/dropbearmulti",
    "/usr/bin/curl", "/usr/sbin/tlsd", "/usr/bin/openssl", "/usr/bin/git", "/usr/bin/python3", "/usr/bin/coreutils",
    "/usr/bin/pip", "/usr/bin/pip3", "/usr/bin/pip3.12",
    // (45단계) 같이 쓰는 라이브러리. 핵심판에서는 libs 패키지가 /disk/lib에 깔아요.
    "/usr/lib/libcrypto.so.3", "/usr/lib/libssl.so.3", "/usr/lib/libcurl.so.4", "/usr/lib/libz.so.1", "/usr/lib/git-remote-curl.so",
    // 그 프로그램들만 쓰는 설정과 시작 스크립트
    "/etc/sudoers", "/etc/pip.conf", "/etc/gitconfig", "/sbin/sshd-start", "/sbin/https-start",
    "/etc/ferrox/policy/https.policy",
];
/// 이 폴더 아래는 통째로 빼요.
const FULL_ONLY_DIRS: &[&str] = &[
    "/usr/lib/python3.12", "/usr/lib/python312.zip", "/usr/libexec", "/usr/share/man", "/usr/share/git-core",
    "/etc/ssl", "/var/db/sudo",
];

/// 램디스크 파일 하나로 묶어요(형식은 맨 위 설명).
fn initrd_image(entries: &BTreeMap<String, Entry>) -> Vec<u8> {
    // 폴더 항목이 그 안의 파일보다 먼저 오도록 경로 순서(BTreeMap)대로 써요.
    let mut image = Vec::new();
    image.extend_from_slice(b"MYOSINI2");
    image.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for (path, e) in entries {
        image.extend_from_slice(&(path.len() as u16).to_le_bytes());
        image.extend_from_slice(path.as_bytes());
        for n in [e.mode, e.uid, e.gid, e.data.len() as u32] {
            image.extend_from_slice(&n.to_le_bytes());
        }
        image.extend_from_slice(&e.data);
    }
    // (30단계) 끝에 0을 붙여 크기를 4 KiB의 배수보다 조금 크게(남는 자리 2 KiB 이상) 맞춰요. QEMU microvm(PVH, acpi=on)은
    // initrd를 RAM 맨 위 4 KiB 경계에 붙여 올리는데, 펌웨어가 그 맨 위 몇백 바이트에 ACPI 표를 먼저 써 둬요.
    // 크기에 따라 initrd 끝이 MADT를 덮어서 CPU를 하나만 찾았어요. 항목 수를 앞에 적으니 끝의 0은 읽지 않아요.
    while image.len() % 4096 == 0 || image.len() % 4096 > 2048 {
        image.push(0);
    }
    image
}

/// (41단계) tools/mkzoneinfo.py가 만든 묶음을 (경로, 항목)으로 풀어요.
fn zoneinfo_entries(data: &[u8]) -> Vec<(String, Entry)> {
    assert!(data.starts_with(b"FXZONE1\n"), "c/zoneinfo/zoneinfo.bin: wrong format");
    let u16_at = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]) as usize;
    let u32_at = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize;
    let count = u32_at(8);
    let mut at = 12;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let plen = u16_at(at);
        let path = String::from_utf8(data[at + 2..at + 2 + plen].to_vec()).unwrap();
        at += 2 + plen;
        let kind = data[at];
        let len = u32_at(at + 1);
        let body = data[at + 5..at + 5 + len].to_vec();
        at += 5 + len;
        out.push((path, if kind == 1 { Entry { mode: S_IFLNK | 0o777, uid: 0, gid: 0, data: body } } else { file(0o644, body) }));
    }
    out
}

fn clone_entry(e: &Entry) -> Entry {
    Entry { mode: e.mode, uid: e.uid, gid: e.gid, data: e.data.clone() }
}

fn link(target: &str) -> Entry {
    Entry { mode: S_IFLNK | 0o777, uid: 0, gid: 0, data: target.as_bytes().to_vec() }
}

/// (39단계) 전체판: 시험 프로그램만 뺀 것.
fn without_test_programs(all: &BTreeMap<String, Entry>) -> BTreeMap<String, Entry> {
    all.iter()
        .filter(|(p, _)| !TEST_FILES.contains(&p.as_str()) && !p.strip_prefix("/bin/").map(|n| TEST_PROGRAMS.contains(&n)).unwrap_or(false))
        .map(|(p, e)| (p.clone(), clone_entry(e)))
        .collect()
}

/// 링크가 가리키는 경로(상대 경로면 링크가 있는 폴더 기준). 끝까지 따라가 진짜 항목이 있는지 봐요.
fn link_target_exists(map: &BTreeMap<String, Entry>, path: &str) -> bool {
    let mut at = path.to_string();
    for _ in 0..16 {
        let Some(e) = map.get(&at) else { return false };
        if e.mode & 0o170000 != S_IFLNK {
            return true;
        }
        let t = String::from_utf8_lossy(&e.data).into_owned();
        at = if t.starts_with('/') { t } else { format!("{}/{}", &at[..at.rfind('/').unwrap_or(0)], t) };
    }
    false
}

/// (39단계) 핵심판: busybox, Ferrox 도구(pkg, svd, svc, sandbox, undo, sntp, cepoll, fsh, http), musl 동적 로더, 설정.
fn core_profile(full: &BTreeMap<String, Entry>, applets: &str) -> BTreeMap<String, Entry> {
    let mut core: BTreeMap<String, Entry> = full.iter()
        .filter(|(p, _)| !FULL_ONLY.contains(&p.as_str()))
        .filter(|(p, _)| !FULL_ONLY_DIRS.iter().any(|d| p.as_str() == *d || p.starts_with(&format!("{}/", d))))
        .map(|(p, e)| (p.clone(), clone_entry(e)))
        .collect();
    // 빠진 프로그램을 가리키던 링크를 지워요(/usr/bin/man, /usr/bin/bash, /bin/ls -> /usr/bin/coreutils ...).
    let dangling: Vec<String> = core.iter()
        .filter(|(p, e)| e.mode & 0o170000 == S_IFLNK && !link_target_exists(&core, p))
        .map(|(p, _)| p.clone())
        .collect();
    for p in dangling {
        core.remove(&p);
    }
    // GNU coreutils가 맡던 이름(ls, sort, date ...)은 다시 busybox가 맡아요. build.rs 위쪽 busybox 단계와 같은 규칙이에요.
    if core.contains_key("/bin/busybox") {
        let real: Vec<String> = core.iter()
            .filter(|(p, e)| e.mode & 0o170000 == S_IFREG && ["/bin/", "/sbin/", "/usr/bin/", "/usr/sbin/"].iter().any(|d| p.starts_with(d)))
            .map(|(p, _)| p.rsplit('/').next().unwrap().to_string())
            .collect();
        for line in applets.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let path = format!("/{}", line.trim_start_matches('/'));
            let name = path.rsplit('/').next().unwrap();
            // bash는 busybox의 ash 별명이에요. 핵심판에서는 그 이름을 bash 패키지(/disk/bin/bash)에 남겨 둬요.
            if real.iter().any(|r| r == name) || FSH_COMMANDS.contains(&name) || core.contains_key(&path) || name == "bash" {
                continue;
            }
            core.insert(path, link("/bin/busybox"));
        }
    }
    // 로그인 셸은 bash 대신 busybox ash(/bin/sh)예요.
    for name in ["/etc/passwd", "/etc/shells"] {
        if let Some(e) = core.get_mut(name) {
            let text = String::from_utf8_lossy(&e.data).into_owned();
            let text = if name == "/etc/passwd" {
                text.replace(":/bin/bash\n", ":/bin/sh\n")
            } else {
                text.lines().filter(|l| *l != "/bin/bash").map(|l| format!("{}\n", l)).collect()
            };
            e.data = text.into_bytes();
        }
    }
    // 서비스 목록에서 핵심판에 없는 프로그램의 줄(ssh, https)을 빼요. 패키지로 받은 뒤 /disk/etc/services에 적으면 돼요.
    if let Some(e) = core.get_mut("/etc/services") {
        let text = String::from_utf8_lossy(&e.data).into_owned();
        let kept: String = text.lines()
            .filter(|l| !(l.starts_with("ssh ") || l.starts_with("https ")) || l.ends_with("/tcp") || l.ends_with("/udp"))
            .map(|l| format!("{}\n", l))
            .collect();
        e.data = kept.into_bytes();
    }
    if let Some(e) = core.get_mut("/etc/motd") {
        e.data = CORE_MOTD.as_bytes().to_vec();
    }
    // 인증서는 ca-certs 패키지가 /disk/etc/ssl에 깔아요. curl, git, Python이 찾는 자리에서 거기로 이어 둬요.
    core.insert("/etc/ssl".to_string(), Entry { mode: S_IFDIR | 0o755, uid: 0, gid: 0, data: Vec::new() });
    core.insert("/etc/ssl/certs".to_string(), Entry { mode: S_IFDIR | 0o755, uid: 0, gid: 0, data: Vec::new() });
    core.insert("/etc/ssl/certs/ca-certificates.crt".to_string(), link("/disk/etc/ssl/certs/ca-certificates.crt"));
    core.insert("/etc/ssl/cert.pem".to_string(), link("certs/ca-certificates.crt"));
    // openssl 패키지의 설정, git 패키지의 /etc/gitconfig(기본 가지 이름 main)도 같은 방식이에요.
    core.insert("/etc/ssl/openssl.cnf".to_string(), link("/disk/etc/ssl/openssl.cnf"));
    core.insert("/etc/gitconfig".to_string(), link("/disk/etc/gitconfig"));
    // git이 git init 때 보는 빈 서식 폴더(없으면 "templates not found" 경고를 찍어요)
    for dir in ["/usr/share/git-core", "/usr/share/git-core/templates"] {
        core.insert(dir.to_string(), Entry { mode: S_IFDIR | 0o755, uid: 0, gid: 0, data: Vec::new() });
    }
    // (41단계) 시간대 자료는 UTC만 남겨요(전체판에는 다 있어요). TZ="KST-9" 같은 POSIX 모양은 자료 없이도 돼요.
    core.retain(|p, _| !p.starts_with("/usr/share/zoneinfo/") || p == "/usr/share/zoneinfo/UTC" || p == "/usr/share/zoneinfo/Etc/UTC");
    // (42단계) 전체 글꼴(2 MB)은 빼요. 핵심판 화면은 커널 안의 한글·라틴 글꼴만 써요.
    core.retain(|p, _| !p.starts_with("/usr/share/consolefonts"));
    core.insert("/etc/ferrox/edition".to_string(), file(0o644, b"core\n".to_vec()));
    core
}

const CORE_MOTD: &str = "
  Ferrox 54 core - a hobby OS written in Rust, made to host AI agents. (small edition)
  Linux commands: busybox (ash, ls -al, vi, less, top, tar, wget, ...). More: pkg search
  Big programs come as signed packages: pkg install python git curl bash nano lua
  Sandbox a job: sandbox -f agent -- sh   Ferrox notes: cat /README.txt
  Undo the last command: undo   (history: undo list, see it work: undo demo)
";

/// (22단계) kernel/src/pvh.rs의 KERNEL_VIRT, KERNEL_PHYS와 같아야 해요.
const PVH_KERNEL_VIRT: u64 = 0xffff_ffff_8000_0000;
const PVH_KERNEL_PHYS: u64 = 0x20_0000;

/// ELF64 프로그램 헤더 중 LOAD(1)의 p_paddr을 고쳐 써요.
fn set_pvh_physical_addresses(elf: &mut [u8]) {
    assert!(&elf[..4] == b"\x7fELF" && elf[4] == 2, "kernel is not an ELF64 file");
    let u64_at = |b: &[u8], at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
    let u16_at = |b: &[u8], at: usize| u16::from_le_bytes(b[at..at + 2].try_into().unwrap()) as usize;
    let phoff = u64_at(elf, 0x20) as usize;
    let phentsize = u16_at(elf, 0x36);
    let phnum = u16_at(elf, 0x38);
    let mut notes = 0;
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        let kind = u32::from_le_bytes(elf[ph..ph + 4].try_into().unwrap());
        if kind == 4 {
            notes += 1;
        }
        if kind != 1 {
            continue;
        }
        let vaddr = u64_at(elf, ph + 0x10);
        assert!(vaddr >= PVH_KERNEL_VIRT, "kernel segment below {:#x}", PVH_KERNEL_VIRT);
        let paddr = vaddr - PVH_KERNEL_VIRT + PVH_KERNEL_PHYS;
        elf[ph + 0x18..ph + 0x20].copy_from_slice(&paddr.to_le_bytes());
    }
    assert!(notes > 0, "the kernel has no PT_NOTE segment, so the PVH entry note is missing");
}

/// (42단계) 램디스크를 xz로 압축해요: `xz -9e --check=crc32 -T1`(LZMA2 하나, 블록 하나).
/// 호스트에 xz가 없으면 python3의 lzma로 같은 설정을 써요. 입력 내용(FNV-1a)이 전과 같으면 다시 만들지 않아요.
fn xz_file(input: &Path, output: &Path) {
    let data = fs::read(input).expect("could not read an initrd to compress");
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in &data {
        h = (h ^ *b as u64).wrapping_mul(0x100_0000_01b3);
    }
    let stamp = format!("{} {:016x}\n", data.len(), h);
    let stamp_path = output.with_extension("xz.src");
    if output.exists() && fs::read_to_string(&stamp_path).ok().as_deref() == Some(stamp.as_str()) {
        return;
    }
    let _ = fs::remove_file(&stamp_path);
    let file = fs::File::create(output).expect("could not create an .xz file");
    let ok = Command::new("xz")
        .args(["-9e", "--check=crc32", "-T1", "-c"])
        .arg(input)
        .stdout(file)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        let script = "import lzma,sys; d=open(sys.argv[1],'rb').read(); \
            open(sys.argv[2],'wb').write(lzma.compress(d, format=lzma.FORMAT_XZ, check=lzma.CHECK_CRC32, \
            filters=[{'id': lzma.FILTER_LZMA2, 'preset': 9 | lzma.PRESET_EXTREME}]))";
        let ok = Command::new("python3").args(["-c", script]).arg(input).arg(output).status().map(|s| s.success()).unwrap_or(false);
        assert!(ok, "could not compress {} (install xz-utils or python3)", input.display());
    }
    fs::write(&stamp_path, stamp).expect("could not write the .xz.src stamp");
}

/// (42단계) ELF에서 심볼과 디버그 정보를 빼요(llvm-objcopy, objcopy, strip 중 있는 것). 없으면 그대로 복사해요.
fn strip_elf(input: &Path, output: &Path) {
    for tool in ["llvm-objcopy", "objcopy"] {
        let ok = Command::new(tool).arg("--strip-all").arg(input).arg(output).status().map(|s| s.success()).unwrap_or(false);
        if ok {
            return;
        }
    }
    let ok = Command::new("strip").arg("-o").arg(output).arg(input).status().map(|s| s.success()).unwrap_or(false);
    if !ok {
        println!("cargo:warning=no objcopy/strip: the distributed kernel keeps its symbols");
        fs::copy(input, output).expect("could not copy the kernel");
    }
}

/// 폴더 `dir`에서 cargo를 한 번 더 실행해요.
/// 바깥 cargo가 넘겨준 환경 변수(CARGO_..., RUSTFLAGS 등)가 안쪽 cargo에 섞이면 설정이 꼬여요.
/// 그래서 그런 변수를 지운 깨끗한 환경에서 실행해요. 안쪽 cargo는 그 폴더의 .cargo/config.toml을 읽어요.
fn run_cargo(dir: &Path, args: &[&str], what: &str) {
    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut command = Command::new(cargo);
    command.current_dir(dir).args(args);
    for (key, _) in env::vars() {
        let inherited_by_cargo = (key.starts_with("CARGO_") && key != "CARGO_HOME")
            || key.starts_with("RUSTC")
            || key == "RUSTFLAGS"
            || key == "RUSTDOC"
            || key == "OUT_DIR"
            || key == "TARGET"
            || key == "HOST"
            || key == "PROFILE"
            || key == "OPT_LEVEL"
            || key == "DEBUG";
        if inherited_by_cargo {
            command.env_remove(&key);
        }
    }
    let status = command.status().unwrap_or_else(|e| panic!("could not run cargo for {}: {}", what, e));
    if !status.success() {
        panic!("building {} failed (see the errors above)", what);
    }
}

/// rootfs/ 아래 파일을 모두 모아요. 경로는 "/docs/fs.txt" 처럼 램디스크 안의 경로로 바꿔요.
fn collect_dir(dir: &Path, prefix: &str, files: &mut Vec<(String, Vec<u8>)>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = format!("{}/{}", prefix, name);
        if entry.path().is_dir() {
            collect_dir(&entry.path(), &path, files);
        } else {
            files.push((path, fs::read(entry.path()).unwrap()));
        }
    }
}

/// (11단계) 리눅스용 C 프로그램을 빌드해요.
///
/// 이 OS는 리눅스 x86_64와 같은 방식(syscall 명령, 같은 번호)으로 시스템 호출을 받아요.
/// 그래서 리눅스용 C 컴파일러로 "정적 링크(-static)"해서 만든 프로그램이 그대로 돌아요.
/// C 라이브러리는 musl을 써요. glibc는 정적 링크를 해도 동적 로더 흉내를 많이 내서 안 맞아요.
///
/// 컴파일러 찾는 순서: 환경 변수 MYOS_CC → musl-gcc → x86_64-linux-musl-gcc.
/// 하나도 없으면 c/prebuilt/에 미리 빌드해 둔 파일을 써요(그것도 없으면 경고만 하고 건너뛰어요).
fn build_c_programs(root: &Path, out_dir: &Path, files: &mut Vec<(String, Vec<u8>)>) {
    let c_dir = root.join("c");
    let prebuilt = c_dir.join("prebuilt");
    let build_dir = out_dir.join("c-build");
    fs::create_dir_all(&build_dir).unwrap();

    // 만들 프로그램: (이름, 소스 파일들, 추가 옵션)
    let mut jobs: Vec<(String, Vec<PathBuf>, Vec<String>)> = Vec::new();
    let mut tests: Vec<PathBuf> = fs::read_dir(c_dir.join("programs"))
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().map(|x| x == "c").unwrap_or(false)).collect())
        .unwrap_or_default();
    tests.sort();
    for path in tests {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        // (50단계) 핵심판에 들어가는 프로그램은 하나에 4~8 KiB를 아껴요: 코드와 상수를 한 구역에 담아 4 KiB 맞춤 빈자리를 없애요.
        let extra = if ["undo", "svd", "svc", "sntp", "cepoll", "sandbox"].contains(&name.as_str()) { vec!["-Wl,-z,noseparate-code".to_string()] } else { vec![] };
        jobs.push((name, vec![path], extra));
    }
    let lua_src = c_dir.join("lua/src");
    if lua_src.is_dir() {
        let mut sources: Vec<PathBuf> = fs::read_dir(&lua_src).unwrap().flatten().map(|e| e.path())
            .filter(|p| p.extension().map(|x| x == "c").unwrap_or(false))
            .filter(|p| p.file_name().unwrap() != "luac.c")
            .collect();
        sources.sort();
        // LUA_USE_POSIX: 리눅스에서 쓰는 POSIX 함수(popen, mkstemp 등)를 써요.
        // LUA_USE_LINUX와 달리 동적 라이브러리 읽기(dlopen)는 빼요. lua는 정적 링크라 dlopen을 못 써요.
        jobs.push(("lua".to_string(), sources, vec!["-DLUA_USE_POSIX".to_string(), "-lm".to_string()]));
    }
    if jobs.is_empty() {
        return;
    }

    let compiler = find_c_compiler();
    // (26단계) 동적 링크: musl의 동적 로더(= musl의 libc.so)와 c/lib/*.c로 만든 공유 라이브러리를 /lib에 넣어요.
    build_shared_libraries(&c_dir, &build_dir, compiler.as_deref(), files);
    for (name, sources, mut extra) in jobs {
        let output = build_dir.join(&name);
        let data = match &compiler {
            Some(cc) => {
                let mut cmd = Command::new(cc);
                // (26단계) DYNAMIC_PROGRAMS만 동적 링크로 만들어요(/lib/ld-musl-x86_64.so.1이 공유 라이브러리를 불러요).
                // 나머지는 예전처럼 정적 링크예요.
                if !DYNAMIC_PROGRAMS.contains(&name.as_str()) {
                    cmd.arg("-static");
                } else if name == "cdynlib" {
                    extra.push(format!("-L{}", build_dir.display()));
                    extra.push("-lgreet".to_string());
                }
                cmd.args(["-O2", "-s", "-std=gnu99", "-Wall", "-o"]).arg(&output);
                cmd.args(&sources);
                // -lm 같은 라이브러리 옵션은 소스 뒤에 와야 해요.
                cmd.args(&extra);
                let result = cmd.output().unwrap_or_else(|e| panic!("could not run the C compiler {}: {}", cc, e));
                if !result.status.success() {
                    panic!("building the C program {} with {} failed:\n{}", name, cc, String::from_utf8_lossy(&result.stderr));
                }
                fs::read(&output).unwrap()
            }
            None => match fs::read(prebuilt.join(&name)) {
                Ok(data) => data,
                Err(_) => {
                    println!("cargo:warning=no C compiler for Linux programs (install musl-tools, or set MYOS_CC) and no c/prebuilt/{}: /bin/{} is left out", name, name);
                    continue;
                }
            },
        };
        files.push((format!("/bin/{}", name), data));
    }
    if compiler.is_none() {
        println!("cargo:warning=no musl C compiler found: using the prebuilt C programs in c/prebuilt/ (install musl-tools to build them from c/)");
    }
}

/// (26단계) 동적 링크로 만드는 C 프로그램들
const DYNAMIC_PROGRAMS: [&str; 3] = ["cdynamic", "cdynlib", "cdlopen"];

/// (26단계) /lib/ld-musl-x86_64.so.1(musl의 동적 로더이자 C 라이브러리)과 c/lib/이름.c → /lib/lib이름.so.
/// 로더는 컴파일러와 같은 musl의 libc.so여야 해요. 컴파일러가 없으면 c/prebuilt/의 것을 써요.
fn build_shared_libraries(c_dir: &Path, build_dir: &Path, compiler: Option<&str>, files: &mut Vec<(String, Vec<u8>)>) {
    const LOADER: &str = "ld-musl-x86_64.so.1";
    let prebuilt = c_dir.join("prebuilt");
    let loader = match compiler {
        Some(_) => {
            let mut candidates: Vec<PathBuf> = Vec::new();
            if let Ok(p) = env::var("MYOS_MUSL_LDSO") {
                candidates.push(PathBuf::from(p));
            }
            for p in ["/lib/ld-musl-x86_64.so.1", "/usr/lib/musl/lib/libc.so", "/lib/x86_64-linux-musl/libc.so", "/usr/local/musl/lib/libc.so"] {
                candidates.push(PathBuf::from(p));
            }
            candidates.iter().find_map(|p| fs::read(p).ok())
        }
        None => None,
    };
    match loader.or_else(|| fs::read(prebuilt.join(LOADER)).ok()) {
        Some(data) => files.push((format!("/lib/{}", LOADER), data)),
        None => println!("cargo:warning=no musl dynamic loader (libc.so) found: /lib/{} is left out, dynamically linked programs will not run", LOADER),
    }
    let mut libs: Vec<PathBuf> = fs::read_dir(c_dir.join("lib"))
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().map(|x| x == "c").unwrap_or(false)).collect())
        .unwrap_or_default();
    libs.sort();
    for path in libs {
        let name = format!("lib{}.so", path.file_stem().unwrap().to_string_lossy());
        let output = build_dir.join(&name);
        let data = match compiler {
            Some(cc) => {
                let result = Command::new(cc).args(["-shared", "-fPIC", "-O2", "-s", "-std=gnu99", "-Wall", "-o"]).arg(&output).arg(&path)
                    .output().unwrap_or_else(|e| panic!("could not run the C compiler {}: {}", cc, e));
                if !result.status.success() {
                    panic!("building the shared library {} with {} failed:\n{}", name, cc, String::from_utf8_lossy(&result.stderr));
                }
                fs::read(&output).unwrap()
            }
            None => match fs::read(prebuilt.join(&name)) {
                Ok(data) => data,
                Err(_) => continue,
            },
        };
        files.push((format!("/lib/{}", name), data));
    }
}

/// musl C 컴파일러를 찾아요. 실행해 봐서 되는 첫 번째 것.
fn find_c_compiler() -> Option<String> {
    let mut candidates = Vec::new();
    if let Ok(cc) = env::var("MYOS_CC") {
        candidates.push(cc);
    }
    candidates.push("musl-gcc".to_string());
    candidates.push("x86_64-linux-musl-gcc".to_string());
    candidates.into_iter().find(|cc| Command::new(cc).arg("--version").output().map(|o| o.status.success()).unwrap_or(false))
}

/// (20단계) 빌드하는 컴퓨터에서 mandoc을 makewhatis라는 이름으로 돌려 mandoc.db를 만들어요.
/// mandoc은 정적 리눅스 프로그램이라 리눅스에서만 돌아요. 안 되면 None(OS 안에서 makewhatis를 치면 돼요).
#[cfg(unix)]
fn make_mandoc_db(mandoc: &std::path::Path, out_dir: &std::path::Path, entries: &BTreeMap<String, Entry>) -> Option<Vec<u8>> {
    use std::os::unix::process::CommandExt;
    let dir = out_dir.join("man");
    let _ = fs::remove_dir_all(&dir);
    for (path, e) in entries.iter().filter(|(p, _)| p.starts_with("/usr/share/man/man")) {
        let dst = dir.join(path.trim_start_matches("/usr/share/man/"));
        fs::create_dir_all(dst.parent()?).ok()?;
        fs::write(&dst, &e.data).ok()?;
    }
    let ok = std::process::Command::new(mandoc).arg0("makewhatis").arg(&dir).status().ok()?.success();
    if !ok {
        println!("cargo:warning=makewhatis failed: /usr/share/man/mandoc.db is left out");
        return None;
    }
    fs::read(dir.join("mandoc.db")).ok()
}

#[cfg(not(unix))]
fn make_mandoc_db(_: &std::path::Path, _: &std::path::Path, _: &BTreeMap<String, Entry>) -> Option<Vec<u8>> {
    None
}
