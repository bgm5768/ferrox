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
//! 만든 이미지의 경로는 환경 변수(UEFI_IMAGE, BIOS_IMAGE)로 src/main.rs에 넘겨요.
//! src/main.rs는 그 이미지로 QEMU를 띄우는 작은 프로그램이에요. 데이터 디스크(disk.img)가 없으면
//! 그 프로그램이 만들어요(6단계까지는 이 빌드 스크립트가 만들었어요).
//!
//! 램디스크 이미지 형식(직접 정한 아주 단순한 형식, 숫자는 모두 리틀 엔디언, 6단계와 같아요):
//!   "MYOSINIT" (8바이트) | 파일 수 u32 |
//!   파일마다: 경로 길이 u16 | 경로 바이트 | 내용 길이 u32 | 내용 바이트

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// 사용자 프로그램 이름. user/src/bin/<이름>.rs 가 /bin/<이름> 이 돼요.
const PROGRAMS: &[&str] = &[
    "shell", "ls", "cat", "cp", "hello", "counter", "bad", "ping", "udpsend", "udpecho", "http", "nslookup",
    // 8단계: 파이프에 붙여 쓰는 작은 도구들과 fork 실험
    "grep", "wc", "head", "sort", "seq", "forktest",
    // 9단계: 패키지 관리자. (fortune, calc 같은 데모 프로그램은 램디스크에 넣지 않아요. 패키지로만 받아요.)
    "pkg",
];

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let target_json = root.join("kernel/x86_64-my_os.json");

    // 이 파일들이 바뀌었을 때만 다시 실행해요. (kernel/target, user/target은 빼야 해요.
    // 빌드할 때마다 바뀌는 폴더라, 넣으면 매번 처음부터 다시 빌드해요.)
    for path in [
        "user/src", "user/Cargo.toml", "user/link.ld", "user/build.rs", "user/.cargo",
        "kernel/src", "kernel/Cargo.toml", "kernel/x86_64-my_os.json", "kernel/.cargo",
        "rootfs",
    ] {
        println!("cargo:rerun-if-changed={}", path);
    }
    let keys_dir = env::var("MYOS_PKG_KEYS").map(PathBuf::from).unwrap_or_else(|_| root.join("keys"));
    println!("cargo:rerun-if-env-changed=MYOS_PKG_KEYS");
    println!("cargo:rerun-if-changed={}", keys_dir.display());

    // --- 1. 사용자 프로그램 ----------------------------------------------------
    // 사용자 프로그램은 크기가 작은 게 좋아서 언제나 release로 빌드해요.
    run_cargo(&root.join("user"), &["build", "--release", "--bins", "--target", target_json.to_str().unwrap()], "user programs in user/");

    // --- 2. 램디스크 이미지 ----------------------------------------------------
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    collect_dir(&root.join("rootfs"), "", &mut files);
    let bin_dir = root.join("user/target/x86_64-my_os/release");
    for name in PROGRAMS {
        let data = fs::read(bin_dir.join(name)).unwrap_or_else(|e| panic!("missing user program {}: {}", name, e));
        files.push((format!("/bin/{}", name), data));
    }
    // (10단계) 패키지 서명을 확인할 공개 키. 공개 키(.pub)만 넣어요. 비밀 키(.secret)는 절대 넣지 않아요.
    let mut keys = 0;
    if let Ok(entries) = fs::read_dir(&keys_dir) {
        for entry in entries.flatten() {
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
            files.push((format!("/etc/pkg/keys/{}", name), data));
            keys += 1;
        }
    }
    if keys == 0 {
        println!("cargo:warning=no package signing keys in {}: pkg will refuse every repository. make one: python3 tools/pkgtool.py keygen NAME", keys_dir.display());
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
    let initrd = out_dir.join("initrd.img");
    fs::write(&initrd, &image).expect("could not write initrd.img");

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
    let uefi_image = out_dir.join("my_os-uefi.img");
    let bios_image = out_dir.join("my_os-bios.img");
    let mut builder = bootloader::DiskImageBuilder::new(kernel.clone());
    builder.set_ramdisk(initrd.clone());
    builder.create_uefi_image(&uefi_image).expect("could not create the UEFI disk image");
    builder.create_bios_image(&bios_image).expect("could not create the BIOS disk image");
    println!("cargo:rustc-env=UEFI_IMAGE={}", uefi_image.display());
    println!("cargo:rustc-env=BIOS_IMAGE={}", bios_image.display());
    println!("cargo:rustc-env=KERNEL_ELF={}", kernel.display());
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
