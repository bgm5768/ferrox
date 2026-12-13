//! 빌드 스크립트: `cargo build`/`cargo run`을 하면 커널을 컴파일하기 "전에" 먼저 실행돼요.
//!
//! 하는 일 세 가지:
//!   1. user/ 폴더의 사용자 프로그램들(shell, ls, cat, ...)을 따로 빌드해요.
//!      결과물은 보통의 ELF 실행 파일이에요. 커널과 같은 타깃을 쓰지만,
//!      링커 스크립트(user/link.ld)로 사용자 공간 주소(0x80_0000_0000)에 배치해요.
//!   2. rootfs/ 폴더의 파일들과 사용자 프로그램을 묶어 "초기 램디스크 이미지"(initrd.img)를 만들어요.
//!      프로그램은 /bin/ 아래에 들어가요.
//!
//!   3. (5단계) 데이터 디스크 이미지 disk.img가 없으면, 4 MiB짜리 빈(0으로 채운) 파일을 만들어요.
//!      QEMU가 이걸 두 번째 디스크로 붙이고, 커널은 빈 디스크를 보면 직접 포맷해요.
//!      이미 있으면 절대 건드리지 않아요. 그 안에 저장한 파일이 있으니까요.
//!
//! 커널은 `include_bytes!`로 이 이미지를 통째로 품고 있다가, 부팅할 때 램디스크
//! 파일 시스템에 풀어 놓아요. 디스크 드라이버가 없어도 파일을 가질 수 있는 방법이에요.
//!
//! 이미지 형식(직접 정한 아주 단순한 형식, 숫자는 모두 리틀 엔디언):
//!   "MYOSINIT" (8바이트) | 파일 수 u32 |
//!   파일마다: 경로 길이 u16 | 경로 바이트 | 내용 길이 u32 | 내용 바이트

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// 사용자 프로그램 이름. user/src/bin/<이름>.rs 가 /bin/<이름> 이 돼요.
const PROGRAMS: &[&str] = &["shell", "ls", "cat", "cp", "hello", "counter", "bad", "ping", "udpsend", "udpecho", "http", "nslookup"];

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let user_dir = root.join("user");

    // 이 파일들이 바뀌었을 때만 다시 실행해요. (user/target은 빼야 해요. 빌드할 때마다
    // 바뀌는 폴더라, 넣으면 매번 처음부터 다시 빌드해요.)
    for path in ["user/src", "user/Cargo.toml", "user/link.ld", "user/build.rs", "rootfs", "x86_64-my_os.json"] {
        println!("cargo:rerun-if-changed={}", path);
    }

    // --- 1. 사용자 프로그램 빌드 ---------------------------------------------
    // 바깥 cargo가 넘겨준 환경 변수(CARGO_..., RUSTFLAGS 등)가 안쪽 cargo에 섞이면
    // 설정이 꼬여요. 그래서 그런 변수를 지운 깨끗한 환경에서 cargo를 하나 더 실행해요.
    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut command = Command::new(cargo);
    command
        .current_dir(&user_dir)
        .args(["build", "--release", "--bins", "--target"])
        .arg(root.join("x86_64-my_os.json"));
    for (key, _) in env::vars() {
        let inherited_by_cargo = (key.starts_with("CARGO_") && key != "CARGO_HOME")
            || key.starts_with("RUSTC")
            || key == "RUSTFLAGS"
            || key == "RUSTDOC";
        if inherited_by_cargo {
            command.env_remove(&key);
        }
    }
    let status = command.status().expect("could not run cargo for user programs");
    if !status.success() {
        panic!("building the user programs in user/ failed (see the errors above)");
    }

    // --- 2. 램디스크 이미지 만들기 --------------------------------------------
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    collect_dir(&root.join("rootfs"), "", &mut files);
    let bin_dir = user_dir.join("target/x86_64-my_os/release");
    for name in PROGRAMS {
        let data = fs::read(bin_dir.join(name)).unwrap_or_else(|e| panic!("missing user program {}: {}", name, e));
        files.push((format!("/bin/{}", name), data));
    }
    files.sort();

    let mut image = Vec::new();
    image.extend_from_slice(b"MYOSINIT");
    image.extend_from_slice(&(files.len() as u32).to_le_bytes());
    for (path, data) in &files {
        image.extend_from_slice(&(path.len() as u16).to_le_bytes());
        image.extend_from_slice(path.as_bytes());
        image.extend_from_slice(&(data.len() as u32).to_le_bytes());
        image.extend_from_slice(data);
    }
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("initrd.img");
    fs::write(&out, &image).expect("could not write initrd.img");

    // --- 3. 데이터 디스크 이미지 ---------------------------------------------
    // 주의: disk.img를 지운 뒤에는 이 스크립트가 다시 돌지 않을 수 있어요(위의 rerun-if-changed 목록에
    // 없으니까요). 그때는 README의 "디스크 이미지 다시 만들기"를 보세요.
    let disk = root.join("disk.img");
    if !disk.exists() {
        let file = fs::File::create(&disk).expect("could not create disk.img");
        file.set_len(DISK_IMAGE_SIZE).expect("could not size disk.img");
        println!("cargo:warning=created an empty data disk: {}", disk.display());
    }
}

/// 새로 만드는 데이터 디스크 크기: 4 MiB (블록 4096개)
const DISK_IMAGE_SIZE: u64 = 4 * 1024 * 1024;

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
