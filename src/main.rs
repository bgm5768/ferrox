//! 실행 도우미: `cargo run` 하면 이 프로그램이 QEMU로 OS를 띄워요. (내 컴퓨터에서 도는 보통 프로그램이에요.)
//!
//! 디스크 이미지는 build.rs가 이미 만들어 두었어요. 여기서는 QEMU 명령만 조립해요.
//!
//!   cargo run                      UEFI로 부팅 (OVMF 펌웨어 필요)
//!   cargo run -- bios              옛 BIOS로 부팅 (QEMU에 들어 있는 SeaBIOS)
//!   cargo run -- uefi -display none   맨 앞 낱말 뒤의 것은 QEMU에 그대로 넘겨요
//!   cargo run -- images            QEMU를 띄우지 않고 이미지 경로만 알려 줘요(USB에 쓸 때)
//!
//! (39단계) 이미지는 두 가지예요. 환경 변수 MYOS_PROFILE로 골라요(bios, uefi, pvh, microvm 모두).
//!   MYOS_PROFILE=full   전체판(기본): bash, coreutils, Python, git, OpenSSL, curl, ssh, sudo, man ...
//!   MYOS_PROFILE=core   핵심판: busybox와 Ferrox 도구만. 큰 프로그램은 서명된 패키지로 받아요(pkg install python ...).
//!   cargo run -- pvh               (22단계) 펌웨어·부트로더 없이 커널 파일을 바로 켜요(QEMU -kernel, PVH).
//!                                  장치는 bios/uefi와 같아요(ATA 데이터 디스크, virtio-net, CPU 4개).
//!   cargo run -- microvm           (22단계) Firecracker처럼 장치가 아주 적은 QEMU microvm 기계로 PVH 부팅.
//!                                  PCI도 디스크도 네트워크도 없고 시리얼만 있어요. 부팅 시간 재기용이에요.
//!   cargo run -- iso               (42단계) PC용 ISO(target/ferrox-<판>.iso)를 만들어 CD로 켜요(BIOS).
//!   cargo run -- iso-uefi          (42단계) 같은 ISO를 UEFI(OVMF)로 켜요. ISO는 tools/mkiso.py가 만들어요.
//!
//! (42단계) MYOS_INITRD_XZ=1이면 xz로 압축한 램디스크를 써요(빌드할 때와 켤 때 같은 값을 주세요).
//!   부팅 디스크 이미지, ISO, pvh·microvm의 -initrd 모두요. 커널이 켤 때 풀어요(kernel/xz/src/xz.rs).
//!
//! (22단계) MYOS_ACCEL=kvm이면 KVM(하드웨어 가상화)으로 켜요(-accel kvm -cpu host). 기본은 지금까지처럼 KVM 없이(TCG).
//!
//! OVMF(UEFI 펌웨어) 파일은 흔히 설치되는 곳에서 찾아요. 다른 곳에 있으면 환경 변수로 알려 주세요.
//!   OVMF_CODE=/경로/OVMF_CODE.fd  OVMF_VARS=/경로/OVMF_VARS.fd  cargo run
//!
//! OS 두 대를 동시에 켤 때 쓰는 환경 변수 (README의 "OS 두 대끼리 ping"):
//!   MYOS_DISK=a.img     데이터 디스크 파일 (기본 disk.img). 두 대가 같은 디스크를 열 수는 없어요.
//!   MYOS_NET="..."      QEMU 네트워크 인자를 통째로 바꿔요 (기본: 사용자 네트워크 + virtio-net)
//!
//! (18단계) 네트워크 카드 고르기:
//!   MYOS_NIC=virtio     virtio-net (기본). 가상 기계용 카드라 QEMU로 빠져나가는 일이 적어요.
//!   MYOS_NIC=e1000      17단계까지 쓰던 인텔 e1000 흉내 카드
//!
//! (24단계) 데이터 디스크 고르기:
//!   MYOS_BLK=virtio     virtio-blk-pci (bios, uefi, pvh). 기본은 IDE 디스크(ATA)예요. microvm은 언제나 virtio-blk.
//!   MYOS_DISK=""        microvm을 디스크 없이 켜기
//!   MYOS_LEGACY=off     (25단계) microvm을 PIT·PIC 없이(Cloud Hypervisor처럼). 커널은 I/O APIC과 로컬 APIC 타이머를 써요.
//!   MYOS_AUDIT=파일      (30단계) 두 번째 시리얼(COM2)을 붙여 커널 기록(JSON 줄)을 VM 바깥 파일로 받기
//!   MYOS_ACPI=on        (25단계) microvm에 ACPI 표를 줘요(축소 하드웨어 ACPI, 전원은 ACPI 잠자기 레지스터로 꺼요).
//!
//! (32단계) 루트(/)를 디스크 이미지로(microvm, pvh):
//!   MYOS_ROOT=disk      램디스크 대신 target/rootfs.img(MyFS)를 첫 virtio-blk(vda)로 붙이고 `root=/dev/vda`로 켜요.
//!                       이미지는 램디스크 내용이 바뀔 때만 다시 만들어요(그때 안에서 바꾼 것은 사라져요). 데이터 디스크는 /disk(vdb).
//!   MYOS_ROOT=이미지파일   그 이미지를 루트로(다시 만들지 않아요). 없으면 램디스크에서 만들어요.
//!   MYOS_ROOT_RO=1      루트를 읽기 전용으로(readonly=on, `ro`). 쓰기는 /tmp, /run(tmpfs)과 /disk에만.
//!   MYOS_ROOT_SIZE=MiB  새로 만들 이미지 크기(기본 256)
//!   MYOS_ROOT_FROM=파일 루트 이미지를 우리 initrd 대신 이 묶음(MYOSINI2)으로 만들기(tools/compat_programs.py)
//!   MYOS_ROOT_FRESH=1   initrd 내용이 같아도 target/rootfs.img를 새로 만들어요(보통은 내용이 바뀔 때만).
//!   MYOS_APPEND="..."   커널 명령줄에 덧붙일 글(microvm, pvh). (52단계)부터 램디스크로 켤 때도 돼요.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};

mod mkmyfs;

// (39단계) 이미지는 두 벌이에요: 전체판(기본)과 핵심판(MYOS_PROFILE=core). 커널 파일(VMLINUX)은 같아요.
const UEFI_FULL: &str = env!("UEFI_IMAGE");
const BIOS_FULL: &str = env!("BIOS_IMAGE");
const UEFI_CORE: &str = env!("UEFI_IMAGE_CORE");
const BIOS_CORE: &str = env!("BIOS_IMAGE_CORE");
const INITRD_FULL_BOOT: &str = env!("INITRD");
const INITRD_CORE: &str = env!("INITRD_CORE");
const INITRD_FULL: &str = env!("INITRD_FULL");
const VMLINUX: &str = env!("VMLINUX");
// (42단계) 배포용 파일: 심볼을 뺀 PVH 커널, xz 램디스크. MYOS_INITRD_XZ=1로 빌드하면 이미지와 -initrd가 xz를 써요.
const VMLINUX_STRIP: &str = env!("VMLINUX_STRIP");
const INITRD_CORE_XZ: &str = env!("INITRD_CORE_XZ");
const INITRD_FULL_XZ: &str = env!("INITRD_FULL_XZ");
const INITRD_XZ: &str = env!("INITRD_XZ");
const BUILT_XZ: &str = env!("MYOS_INITRD_XZ");

/// (42단계) 켤 때 넘길 램디스크: MYOS_INITRD_XZ=1로 빌드했으면 xz, 아니면 그대로.
fn boot_initrd() -> &'static str {
    if BUILT_XZ == "1" { pick(INITRD_CORE_XZ, INITRD_XZ) } else { pick(INITRD_CORE, INITRD_FULL_BOOT) }
}

/// (39단계) MYOS_PROFILE=core면 핵심판, 아니면 전체판(시험할 때는 시험 프로그램이 든 시험판).
fn core_profile() -> bool {
    match env::var("MYOS_PROFILE").as_deref() {
        Ok("core") => true,
        Ok("full") | Ok("") | Err(_) => false,
        Ok(other) => {
            eprintln!("[run] MYOS_PROFILE은 core 또는 full이에요(지금: {}). 전체판으로 켜요.", other);
            false
        }
    }
}

fn pick(core: &'static str, full: &'static str) -> &'static str {
    if core_profile() { core } else { full }
}

/// 데이터 디스크(5단계부터) 크기: 4 MiB
const DISK_IMAGE_SIZE: u64 = 64 * 1024 * 1024; // (19단계) 4 MiB → 64 MiB

/// OVMF 펌웨어가 흔히 설치되는 곳: (코드 파일, 변수 파일)
/// 코드 파일은 펌웨어 프로그램이고, 변수 파일은 부팅 순서 같은 설정을 저장하는 작은 저장소예요.
const OVMF_CANDIDATES: &[(&str, &str)] = &[
    // Ubuntu, Debian (apt install ovmf)
    ("/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"),
    ("/usr/share/OVMF/OVMF_CODE.fd", "/usr/share/OVMF/OVMF_VARS.fd"),
    // Fedora (dnf install edk2-ovmf)
    ("/usr/share/edk2/ovmf/OVMF_CODE.fd", "/usr/share/edk2/ovmf/OVMF_VARS.fd"),
    // Arch (pacman -S edk2-ovmf)
    ("/usr/share/edk2/x64/OVMF_CODE.4m.fd", "/usr/share/edk2/x64/OVMF_VARS.4m.fd"),
    // QEMU에 같이 들어 있는 것: macOS Homebrew(애플 실리콘, 인텔), Linux 직접 설치
    ("/opt/homebrew/share/qemu/edk2-x86_64-code.fd", "/opt/homebrew/share/qemu/edk2-i386-vars.fd"),
    ("/usr/local/share/qemu/edk2-x86_64-code.fd", "/usr/local/share/qemu/edk2-i386-vars.fd"),
    ("/usr/share/qemu/edk2-x86_64-code.fd", "/usr/share/qemu/edk2-i386-vars.fd"),
    // Windows용 QEMU 설치 프로그램 (qemu.weilnetz.de)
    ("C:\\Program Files\\qemu\\share\\edk2-x86_64-code.fd", "C:\\Program Files\\qemu\\share\\edk2-i386-vars.fd"),
];

fn main() {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let mode = match args.first().map(String::as_str) {
        Some("bios") | Some("uefi") | Some("images") | Some("pvh") | Some("microvm") | Some("iso") | Some("iso-uefi") => args.remove(0),
        _ => "uefi".to_string(),
    };
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));

    if mode == "images" {
        // (39단계) `cargo run -- images list`: 도구(tools/size_report.py)가 읽는 이름=경로 줄
        if args.first().map(String::as_str) == Some("list") {
            for (k, v) in [("uefi", UEFI_FULL), ("bios", BIOS_FULL), ("uefi_core", UEFI_CORE), ("bios_core", BIOS_CORE),
                           ("kernel", env!("KERNEL_ELF")), ("vmlinux", VMLINUX), ("initrd", INITRD_FULL_BOOT),
                           ("initrd_full", INITRD_FULL), ("initrd_core", INITRD_CORE), ("c_build", env!("C_BUILD_DIR")), ("test_image", env!("MYOS_TEST_IMAGE")),
                           ("vmlinux_strip", VMLINUX_STRIP), ("initrd_core_xz", INITRD_CORE_XZ), ("initrd_full_xz", INITRD_FULL_XZ),
                           ("initrd_xz", INITRD_XZ), ("initrd_xz_boot", BUILT_XZ)] {
                println!("{}={}", k, v);
            }
            return;
        }
        println!("전체판 UEFI 이미지: {}", UEFI_FULL);
        println!("전체판 BIOS 이미지: {}", BIOS_FULL);
        println!("핵심판 UEFI 이미지: {}", UEFI_CORE);
        println!("핵심판 BIOS 이미지: {}", BIOS_CORE);
        println!("커널 ELF:    {}", env!("KERNEL_ELF"));
        println!("PVH 커널:    {}", VMLINUX);
        println!("램디스크:    {} (전체판{})", INITRD_FULL_BOOT, if env!("MYOS_TEST_IMAGE") == "1" { ", 시험 프로그램 포함" } else { "" });
        println!("핵심판 램디스크: {}", INITRD_CORE);
        println!("배포용 커널(심볼 뺌): {}", VMLINUX_STRIP);
        println!("xz 램디스크: 핵심판 {}, 전체판 {}", INITRD_CORE_XZ, INITRD_FULL_XZ);
        println!("이미지 안 램디스크: {}", if BUILT_XZ == "1" { "xz (MYOS_INITRD_XZ=1)" } else { "압축 안 함" });
        return;
    }

    // 데이터 디스크가 없으면 빈 것을 만들어요. 있으면 절대 건드리지 않아요(저장한 파일이 있으니까요).
    let disk = env::var("MYOS_DISK").map(PathBuf::from).unwrap_or_else(|_| project.join("disk.img"));
    let disk_name = disk.file_stem().and_then(|n| n.to_str()).unwrap_or("disk").to_string();
    // (24단계) MYOS_DISK=""면 데이터 디스크 없이 켜요(지금은 microvm만).
    let no_disk = disk.as_os_str().is_empty();
    if no_disk {
    } else if !disk.exists() {
        let file = fs::File::create(&disk).expect("disk.img를 만들 수 없어요");
        file.set_len(DISK_IMAGE_SIZE).expect("disk.img 크기를 정할 수 없어요");
        eprintln!("[run] 빈 데이터 디스크를 만들었어요: {}", disk.display());
    } else if fs::metadata(&disk).map(|m| m.len() < DISK_IMAGE_SIZE).unwrap_or(false) {
        // (19단계) 옛 4 MiB 디스크는 64 MiB로 늘려요. 뒤에 0만 붙어서 안의 파일은 그대로예요.
        // OS가 옛 형식(버전 1)을 보면 처음 마운트할 때 새 형식으로 옮겨 담아요.
        if let Ok(file) = fs::OpenOptions::new().write(true).open(&disk) {
            if file.set_len(DISK_IMAGE_SIZE).is_ok() {
                eprintln!("[run] 데이터 디스크를 64 MiB로 늘렸어요: {}", disk.display());
            }
        }
    }

    let qemu = env::var("QEMU").unwrap_or_else(|_| "qemu-system-x86_64".into());
    let mut cmd = Command::new(&qemu);
    // (42단계) iso, iso-uefi: 지금 판의 BIOS·UEFI 이미지로 ISO를 만들어요.
    let iso = if mode == "iso" || mode == "iso-uefi" { Some(make_iso(&project)) } else { None };
    let image: String = match mode.as_str() {
        "bios" => pick(BIOS_CORE, BIOS_FULL).to_string(),
        "pvh" | "microvm" => VMLINUX.to_string(),
        "iso" | "iso-uefi" => iso.clone().unwrap().display().to_string(),
        _ => pick(UEFI_CORE, UEFI_FULL).to_string(),
    };
    let kvm = use_kvm();
    let root = root_image(&project, &mode);
    // (32단계) 루트 이미지로 켤 때 인자의 -append는 root=/dev/vda 뒤에 붙여요(QEMU는 마지막 -append만 써요).
    if root.is_some() {
        if let Some(i) = args.iter().position(|a| a == "-append") {
            if i + 1 < args.len() {
                let extra = args.remove(i + 1);
                args.remove(i);
                let prev = env::var("MYOS_APPEND").unwrap_or_default();
                env::set_var("MYOS_APPEND", format!("{} {}", prev, extra).trim().to_string());
            }
        }
    } else if mode == "pvh" || mode == "microvm" {
        // (52단계) 램디스크로 켤 때도 MYOS_APPEND를 커널 명령줄에 붙여요(예: ferrox.secrets=...). 인자에 -append가 있으면 그 뒤에.
        if let Some(extra) = env::var("MYOS_APPEND").ok().filter(|v| !v.is_empty()) {
            match args.iter().position(|a| a == "-append") {
                Some(i) if i + 1 < args.len() => args[i + 1] = format!("{} {}", args[i + 1], extra),
                _ => args.extend(["-append".to_string(), extra]),
            }
        }
    }

    if mode == "microvm" {
        // (22단계) Firecracker를 흉내 내는 작은 기계: PCI, ACPI, 펌웨어 옵션 ROM 없음. 시리얼, PIC, PIT, RTC만.
        // (25단계) MYOS_LEGACY=off: PIT·PIC 없이(Cloud Hypervisor처럼). MYOS_ACPI=on: ACPI 표를 줘요(축소 하드웨어 ACPI).
        let legacy = if env::var("MYOS_LEGACY").as_deref() == Ok("off") { "off" } else { "on" };
        let acpi = if env::var("MYOS_ACPI").as_deref() == Ok("on") { "on" } else { "off" };
        // ACPI 표는 펌웨어(qboot)의 옵션 ROM이 메모리에 놓아 줘서, acpi=on이면 옵션 ROM을 켜요.
        // 이때 virtio-mmio 장치는 명령줄이 아니라 ACPI(DSDT)에 적혀서 Ferrox는 아직 못 찾아요.
        let roms = if acpi == "on" { "on" } else { "off" };
        cmd.args(["-M", &format!("microvm,x-option-roms={roms},isa-serial=on,rtc=on,pit={legacy},pic={legacy},acpi={acpi},pcie=off"), "-nodefaults", "-no-user-config"]);
        cmd.args(["-kernel", VMLINUX]);
        if root.is_none() {
            cmd.args(["-initrd", boot_initrd()]);
        }
        cmd.args(["-m", &env::var("MYOS_MEM").unwrap_or_else(|_| "512M".into())]);
        cmd.args(["-serial", "stdio"]);
        add_audit(&mut cmd);
        // (24단계) Firecracker처럼 게스트가 리셋하면 VM이 끝나요(poweroff, reboot 모두).
        cmd.arg("-no-reboot");
        // (23단계) PCI가 없어서 장치는 virtio-mmio로 붙어요. QEMU가 커널 명령줄에 `virtio_mmio.device=...`를 적어 줘요.
        // QEMU는 기본이 옛(버전 1) virtio-mmio라서 Firecracker처럼 버전 2를 쓰게 해요.
        cmd.args(["-global", "virtio-mmio.force-legacy=false"]);
        add_net(&mut cmd, "virtio-net-device");
        // (24단계) 데이터 디스크도 virtio-mmio(virtio-blk)로 붙여요. Firecracker도 디스크는 virtio-blk뿐이에요.
        // MYOS_DISK=""이면 디스크 없이 켜요.
        // (32단계) 루트 이미지를 먼저 붙여요. QEMU microvm은 붙인 순서대로 virtio_mmio.device=를 명령줄에 적고,
        // 커널(리눅스도)은 그 순서로 vda, vdb ...를 매겨요. 그래서 루트가 vda, 데이터 디스크가 vdb예요.
        if let Some((img, ro)) = &root {
            add_root_drive(&mut cmd, img, *ro, "virtio-blk-device");
        }
        if !no_disk {
            cmd.arg("-drive").arg(format!("id=data,file={},format=raw,if=none", disk.display()));
            cmd.args(["-device", "virtio-blk-device,drive=data"]);
        }
        if !args.iter().any(|a| a == "-smp") {
            cmd.args(["-smp", &env::var("MYOS_SMP").unwrap_or_else(|_| "1".into())]);
        }
        add_cpu(&mut cmd, &args, kvm);
        cmd.args(&args);
        eprintln!("[run] microvm으로 바로 켜기(PVH){}{}: {}", if kvm { ", KVM" } else { "" }, if core_profile() { ", 핵심판" } else { "" }, VMLINUX);
        let status = cmd.status().unwrap_or_else(|e| {
            eprintln!("[run] {}를 실행할 수 없어요: {}", qemu, e);
            exit(1);
        });
        exit(status.code().unwrap_or(1));
    }

    if mode == "uefi" || mode == "iso-uefi" {
        let (code, vars) = find_ovmf().unwrap_or_else(|| {
            eprintln!("[run] OVMF(UEFI 펌웨어)를 찾지 못했어요.");
            eprintln!("      설치하거나(README의 \"준비물\"), OVMF_CODE와 OVMF_VARS 환경 변수로 경로를 알려 주세요.");
            eprintln!("      펌웨어 없이 해 보려면: cargo run -- bios");
            exit(1);
        });
        // 변수 파일은 펌웨어가 쓰기도 해서, 원본 대신 target/ 안의 복사본을 써요.
        // 데이터 디스크마다 따로 둬서 QEMU 두 대가 같은 파일을 잡지 않게 해요.
        let vars_copy = project.join(format!("target/ovmf-vars-{}.fd", disk_name));
        if !vars_copy.exists() {
            fs::create_dir_all(project.join("target")).ok();
            fs::copy(&vars, &vars_copy).expect("OVMF 변수 파일을 복사할 수 없어요");
        }
        eprintln!("[run] UEFI 펌웨어: {}", code.display());
        cmd.arg("-drive").arg(format!("if=pflash,format=raw,readonly=on,file={}", code.display()));
        cmd.arg("-drive").arg(format!("if=pflash,format=raw,file={}", vars_copy.display()));
    }

    if mode == "pvh" {
        // (22단계) 펌웨어(SeaBIOS)는 켜지지만 디스크에서 부트로더를 읽지 않아요. QEMU가 커널 파일의 "Xen" ELF 노트를 보고
        // 커널과 램디스크를 메모리에 바로 넣은 뒤 32비트 진입 코드로 뛰어요.
        cmd.args(["-kernel", VMLINUX]);
        match &root {
            Some((img, ro)) => add_root_drive(&mut cmd, img, *ro, "virtio-blk-pci"),
            None => {
                cmd.args(["-initrd", boot_initrd()]);
            }
        }
    } else if iso.is_some() {
        // (42단계) ISO를 CD 드라이브(IDE 1번 버스)에 넣고 CD로 켜요. 데이터 디스크는 그대로 IDE 0번 버스 슬레이브.
        cmd.args(["-drive", &format!("file={},media=cdrom,index=2,readonly=on", image), "-boot", "d"]);
    } else {
        // 부팅 디스크: IDE 0번 자리(주 버스 마스터)
        // snapshot=on: 부팅 이미지에 쓰는 것은 임시 파일로 가서 원본이 바뀌지 않고, QEMU 여러 대가 같이 열 수 있어요.
        cmd.arg("-drive").arg(format!("format=raw,file={},index=0,media=disk,snapshot=on", image));
    }
    // 데이터 디스크: IDE 1번 자리(주 버스 슬레이브). 커널의 ATA 드라이버가 여기서 찾아요.
    // (24단계) MYOS_BLK=virtio면 virtio-blk-pci로 붙여요(클라우드 VM처럼).
    if env::var("MYOS_BLK").map(|v| v == "virtio").unwrap_or(false) {
        cmd.arg("-drive").arg(format!("id=data,file={},format=raw,if=none", disk.display()));
        cmd.args(["-device", "virtio-blk-pci,drive=data"]);
    } else {
        cmd.arg("-drive").arg(format!("file={},format=raw,index=1,media=disk", disk.display()));
    }
    // (40단계) MYOS_MEM으로 메모리를 바꿀 수 있어요(기본 512M). 핵심판은 48M, 전체판은 128M에서도 켜져요.
    cmd.args(["-m", &env::var("MYOS_MEM").unwrap_or_else(|_| "512M".into())]);
    // 시리얼 포트를 이 터미널로 연결해요.
    cmd.args(["-serial", "stdio"]);
    add_audit(&mut cmd);
    // 네트워크 카드(18단계부터 기본 virtio-net, MYOS_NIC=e1000이면 e1000)와 QEMU의 사용자 모드 네트워크(10.0.2.0/24).
    // 호스트의 UDP 5555를 OS의 7번(에코)으로, TCP 5577/5580/5581/5582를 OS의 7777/80/8080/8081로 전달해요.
    add_net(&mut cmd, "virtio-net-pci");
    // (14단계) CPU 수: MYOS_SMP(기본 4). 인자에 -smp가 있으면 그것을 따라요.
    if !args.iter().any(|a| a == "-smp") {
        let cpus = env::var("MYOS_SMP").unwrap_or_else(|_| "4".into());
        cmd.args(["-smp", &cpus]);
    }
    add_cpu(&mut cmd, &args, kvm);
    // 나머지 인자는 QEMU에 그대로 넘겨요.
    cmd.args(&args);

    eprintln!("[run] {} 이미지로 부팅{}{}: {}", mode.to_uppercase(), if kvm { ", KVM" } else { "" }, if core_profile() { ", 핵심판" } else { "" }, image);
    let status = cmd.status().unwrap_or_else(|e| {
        eprintln!("[run] {}를 실행할 수 없어요: {}. QEMU를 설치했는지 확인하세요(README의 \"준비물\").", qemu, e);
        exit(1);
    });
    exit(status.code().unwrap_or(1));
}

/// (42단계) tools/mkiso.py로 target/ferrox-<판>.iso를 만들어요. BIOS·UEFI 이미지에서는 부트로더만 가져오고,
/// 커널은 심볼을 뺀 PVH 커널, 램디스크는 지금 판의 것(MYOS_INITRD_XZ=1이면 xz)을 넣어요.
fn make_iso(project: &Path) -> PathBuf {
    let edition = if core_profile() { "core" } else { "full" };
    let out = project.join(format!("target/ferrox-{}.iso", edition));
    let initrd = boot_initrd();
    let initrd_name = if BUILT_XZ == "1" { "initrd.xz" } else { "initrd.img" };
    let status = Command::new("python3")
        .arg(project.join("tools/mkiso.py"))
        .args(["--bios", pick(BIOS_CORE, BIOS_FULL), "--uefi", pick(UEFI_CORE, UEFI_FULL), "--out"])
        .arg(&out)
        // FAT 하나에 커널(PVH 커널: bootloader는 가상 주소만 봐요)과 램디스크를 한 벌만 넣고, ISO의 보통 파일도 그걸 가리켜요.
        .args(["--kernel", VMLINUX_STRIP, "--ramdisk", initrd])
        .arg("--file").arg(format!("vmlinux={}", VMLINUX_STRIP))
        .arg("--file").arg(format!("{}={}", initrd_name, initrd))
        .arg("--file").arg(format!("README.txt={}", project.join("rootfs/README.txt").display()))
        .status();
    if !status.map(|s| s.success()).unwrap_or(false) {
        eprintln!("[run] ISO를 만들 수 없어요(python3 tools/mkiso.py)");
        exit(1);
    }
    out
}

/// (32단계) MYOS_ROOT가 있으면 루트 이미지 (경로, 읽기 전용인지). microvm, pvh에서만 돼요.
fn root_image(project: &Path, mode: &str) -> Option<(PathBuf, bool)> {
    let want = env::var("MYOS_ROOT").ok().filter(|v| !v.is_empty())?;
    if mode != "microvm" && mode != "pvh" {
        eprintln!("[run] MYOS_ROOT는 microvm, pvh에서만 돼요(지금: {}). 램디스크로 켜요.", mode);
        return None;
    }
    let ro = env::var("MYOS_ROOT_RO").map(|v| v == "1").unwrap_or(false);
    let (img, regen) = if want == "disk" {
        (project.join("target/rootfs.img"), true)
    } else {
        (PathBuf::from(&want), false)
    };
    // initrd는 빌드할 때마다 다시 써지므로 시각이 아니라 내용(FNV-1a)으로 봐요. 내용이 같으면 이미지를 그대로 둬서
    // 디스크 루트에 쓴 파일이 다음 부팅에도 남아요. MYOS_ROOT_FRESH=1이면 새로 만들어요.
    let stamp_path = img.with_extension("img.src");
    let stamp = fs::read(pick(INITRD_CORE, INITRD_FULL_BOOT)).map(|d| {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in &d {
            h = (h ^ *b as u64).wrapping_mul(0x100_0000_01b3);
        }
        format!("{} {:016x}", d.len(), h)
    });
    let fresh = env::var("MYOS_ROOT_FRESH").map(|v| v == "1").unwrap_or(false);
    let stale = !img.exists()
        || (regen && (fresh || stamp.as_ref().ok() != fs::read_to_string(&stamp_path).ok().as_ref()));
    if stale {
        let mib: u64 = env::var("MYOS_ROOT_SIZE").ok().and_then(|v| v.parse().ok()).unwrap_or(256);
        let t = std::time::Instant::now();
        let from = env::var("MYOS_ROOT_FROM").ok().filter(|v| !v.is_empty());
        let from = from.as_deref().unwrap_or(pick(INITRD_CORE, INITRD_FULL_BOOT));
        match mkmyfs::build(Path::new(from), &img, mib * 1024 * 1024) {
            Ok((files, blocks)) => {
                if let Ok(st) = &stamp {
                    let _ = fs::write(&stamp_path, st);
                }
                eprintln!(
                    "[run] 루트 이미지를 만들었어요: {} ({} MiB, 파일 {}개, {} KiB 씀, {:.2}초)",
                    img.display(), mib, files, blocks as u64 * 4, t.elapsed().as_secs_f64()
                )
            }
            Err(e) => {
                eprintln!("[run] 루트 이미지를 만들 수 없어요: {}", e);
                exit(1);
            }
        }
    }
    Some((img, ro))
}

/// 루트 이미지 드라이브와 커널 명령줄(root=/dev/vda)
fn add_root_drive(cmd: &mut Command, img: &Path, ro: bool, device: &str) {
    cmd.arg("-drive").arg(format!("id=root,file={},format=raw,if=none{}", img.display(), if ro { ",readonly=on" } else { "" }));
    cmd.args(["-device", &format!("{},drive=root", device)]);
    let mut line = String::from("root=/dev/vda");
    if ro {
        line.push_str(" ro");
    }
    if let Ok(extra) = env::var("MYOS_APPEND") {
        line.push(' ');
        line.push_str(&extra);
    }
    cmd.args(["-append", &line]);
}

/// 네트워크 카드와 QEMU 사용자 모드 네트워크. MYOS_NET이 있으면 그것을 통째로 써요.
/// virtio는 PC에서는 virtio-net-pci, (23단계) microvm에서는 virtio-net-device(virtio-mmio)예요.
fn add_net(cmd: &mut Command, virtio: &str) {
    match env::var("MYOS_NET") {
        Ok(net) => {
            cmd.args(net.split_whitespace());
        }
        Err(_) => {
            let device = match env::var("MYOS_NIC").as_deref() {
                Ok("e1000") => "e1000,netdev=net0".to_string(),
                _ => format!("{},netdev=net0", virtio),
            };
            cmd.args(["-netdev", "user,id=net0,hostfwd=udp::5555-:7,hostfwd=tcp::5577-:7777,hostfwd=tcp::5580-:80,hostfwd=tcp::5581-:8080,hostfwd=tcp::5582-:8081,hostfwd=tcp::5522-:22,hostfwd=tcp::5543-:443", "-device"]);
            cmd.arg(device);
        }
    }
}

/// (22단계) KVM을 쓸까요? MYOS_ACCEL=kvm일 때만 써요. 자동 테스트는 아직 KVM에서 돌려 보지 않아서 기본은 끔이에요.
/// (tools/boot_time.py는 /dev/kvm이 있으면 이 값을 kvm으로 정해서 재요.)
fn use_kvm() -> bool {
    env::var("MYOS_ACCEL").as_deref() == Ok("kvm")
}

/// (14단계) CPU 종류: SMEP, UMIP 같은 보안 기능이 있는 모델. MYOS_CPU로 바꿀 수 있어요.
/// (22단계) KVM이면 호스트 CPU를 그대로 보여 줘요(-cpu host). 인자에 -cpu가 있으면 그것을 따라요.
/// (30단계) MYOS_AUDIT=파일: 두 번째 시리얼 포트(COM2, 0x2f8)를 붙여 커널 기록(JSON 줄)을 그 파일에 받아요.
/// 커널은 COM2가 있으면 기록을 저절로 내보내요. VM 안에서는 끌 수 없고, 호스트가 붙일지 정해요.
fn add_audit(cmd: &mut Command) {
    if let Ok(path) = env::var("MYOS_AUDIT") {
        if !path.is_empty() {
            cmd.arg("-chardev").arg(format!("file,id=audit,path={}", path));
            cmd.args(["-device", "isa-serial,chardev=audit,iobase=0x2f8,irq=3,index=1"]);
        }
    }
}

fn add_cpu(cmd: &mut Command, args: &[String], kvm: bool) {
    if kvm {
        cmd.args(["-accel", "kvm"]);
    }
    if !args.iter().any(|a| a == "-cpu") {
        let default = if kvm { "host" } else { "qemu64,+smep,+umip" };
        let cpu = env::var("MYOS_CPU").unwrap_or_else(|_| default.into());
        cmd.args(["-cpu", &cpu]);
    }
}

/// OVMF 파일을 찾아요. 환경 변수가 먼저, 그다음 흔한 설치 위치.
fn find_ovmf() -> Option<(PathBuf, PathBuf)> {
    if let Ok(code) = env::var("OVMF_CODE") {
        let vars = env::var("OVMF_VARS").ok().map(PathBuf::from).or_else(|| guess_vars(Path::new(&code)))?;
        return Some((PathBuf::from(code), vars));
    }
    OVMF_CANDIDATES
        .iter()
        .map(|(c, v)| (PathBuf::from(c), PathBuf::from(v)))
        .find(|(c, v)| c.exists() && v.exists())
}

/// 코드 파일 이름에서 변수 파일 이름을 짐작해요(OVMF_CODE.fd -> OVMF_VARS.fd).
fn guess_vars(code: &Path) -> Option<PathBuf> {
    let name = code.file_name()?.to_str()?;
    let guess = name.replace("CODE", "VARS").replace("x86_64-code", "i386-vars").replace("code", "vars");
    let path = code.with_file_name(guess);
    path.exists().then_some(path)
}
