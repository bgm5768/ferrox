//! my_os: 직접 만드는 OS 11단계.
//!
//! 1단계: 부팅해서 화면에 글자 찍기.
//! 2단계: 인터럽트(예외, 타이머, 키보드)와 페이징, 그리고 힙 메모리.
//! 3단계: 멀티태스킹. 태스크, 문맥 전환, 타이머로 도는 선점형 스케줄러.
//! 4단계: 사용자 공간. 링 3에서 도는 프로그램, 프로세스마다 따로 있는 주소 공간,
//!        시스템 호출, 메모리 위의 파일 시스템, 사용자 공간 셸.
//! 5단계: 디스크. ATA 디스크 드라이버, 디스크 위의 파일 시스템(MyFS)을 /disk에 마운트,
//!        재부팅해도 남는 파일, df/sync/shutdown.
//! 6단계: 네트워크. PCI, e1000 네트워크 카드 드라이버, 직접 만든 TCP/IP 스택.
//! 7단계: UEFI 부팅. bootloader 0.11로 바꿔서 UEFI(와 BIOS) 둘 다로 부팅해요.
//!              부트로더가 넘겨주는 선형 프레임버퍼에 글자를 직접 그리는 콘솔(console.rs),
//!              부트로더가 메모리에 올려 주는 램디스크(initrd), 새 메모리 지도 형식.
//! 8단계: 유닉스식 프로세스. fork(copy-on-write), exec, waitpid와 좀비, 공유되는 파일 디스크립터와
//!              dup/dup2, 파이프(pipe.rs), 프로세스 그룹과 Ctrl+C(SIGINT). 셸이 이걸로 `ls | grep e`,
//!              `> 파일`, `&`를 만들어요.
//! 9단계: 패키지 관리자. 커널에는 사용자 힙용 sbrk 시스템 호출만 늘었어요. 나머지(pkg, 패키지 형식,
//!              의존성 풀기, HTTP로 받기)는 모두 사용자 프로그램(user/src/bin/pkg/)과 호스트 도구(tools/pkgtool.py)예요.
//! 10단계: 패키지 서명(Ed25519).
//! 11단계(지금): 리눅스 프로그램 호환. 리눅스 x86_64의 시스템 호출 방식(syscall 명령, 리눅스 번호)을
//!              linux.rs가 받아요. 리눅스용 C 프로그램을 musl로 정적 링크하면 그대로 돌아요.
//!              그러려고 커널을 가상 주소 맨 위(0xffffffff80000000)로 옮기고, 사용자 공간을 0x10000부터 열었어요.
//!              새 파일: linux.rs(시스템 호출), vm.rs(필요할 때 채우는 메모리 영역), clock.rs(RTC 시계), random.rs.
//!
//! 초기화 순서
//!   시리얼 -> 프레임버퍼 콘솔 -> GDT/TSS -> IDT -> PIC + 인터럽트 켜기 -> 물리 메모리와 페이징 -> 힙
//!   -> 커널 스택 영역 -> 파일 시스템(램디스크 풀기) -> 데이터 디스크를 /disk에 마운트
//!   -> PCI 훑기와 네트워크 카드 켜기 -> 스케줄러 -> 커널 스택 보호 페이지 시험
//!   -> 네트워크 스택과 net 태스크, DHCP -> 사용자 셸 띄우기
//!
//! 커널(태스크 0번)은 셸을 띄우고, 셸이 끝나면 다시 띄우는 일만 해요.
//! 셸은 user/src/bin/shell.rs에 있는 보통 프로그램이에요.

#![no_std] // std는 파일, 스레드 같은 OS 기능에 기대므로 쓸 수 없어요. core만 써요.
#![no_main] // 보통의 main 진입 과정(런타임 초기화)이 없어서 직접 _start를 만들어요.
#![feature(abi_x86_interrupt)] // extern "x86-interrupt" 함수는 아직 nightly 기능이에요.

extern crate alloc; // 힙이 있으니 Box, Vec, String을 쓸 수 있어요.

mod allocator;
mod apic;
mod audit;
mod ata;
mod blockdev;
mod ioapic;
mod console;
mod diskfs;
mod diskfs1;
mod klog;
mod procfs;
mod sysfs;
mod e1000;
mod nic;
mod virtio;
mod virtio_net;
mod virtio_blk;
mod epoll;
mod font;
mod unifont;
mod wcwidth;
mod fs;
mod gdt;
mod interrupts;
mod keyboard;
mod tty;
mod kstack;
mod linux;
mod linuxfs;
mod clock;
mod compat;
mod ptrace;
mod seccomp;
mod ns;
mod mqueue;
mod ptimer;
mod pidfd;
mod xattr;
mod fsmisc;
mod sysmisc;
mod trap;
mod lock;
mod memory;
mod net;
mod netif;
mod pci;
mod pic;
mod pitcal;
mod pipe;
mod policy;
mod undo;
mod eventfd;
mod anonfd;
mod inotify;
mod linuxext;
mod sysvipc;
mod pty;
mod unix;
mod port;
mod process;
mod random;
mod rlimit;
mod oom;
mod scheduler;
mod security;
mod signal;
mod smp;
mod socket;
mod serial;
mod shm;
mod signed;
mod syscall;
mod task;
mod vfs;
mod vm;
mod pvh;
mod vsock;
mod virtio_vsock;
mod hostctl;

use alloc::boxed::Box;
use alloc::vec::Vec;
use bootloader_api::config::{BootloaderConfig, Mapping};
use bootloader_api::info::{MemoryRegionKind, PixelFormat};
use bootloader_api::{entry_point, BootInfo};
use console::{Color, WRITER};
use core::arch::asm;
use core::panic::PanicInfo;

/// 부트로더에게 바라는 것. 이 값은 커널 파일 안의 ".bootloader-config" 구역에 들어가고,
/// 부트로더가 커널을 메모리에 올리기 전에 읽어 가요.
///
/// 4단계부터 가상 주소 공간은 "누가 어디를 쓰는지" 정해 두고 써요(README의 주소 지도 참고).
/// 사용자 프로그램은 L4 칸 1번(0x80_0000_0000부터 512 GiB)을 쓰니,
/// 부트로더가 만드는 매핑은 모두 그 칸을 피해 높은 곳에 두라고 직접 정해 줘요.
pub static BOOTLOADER_CONFIG: BootloaderConfig = {
    let mut config = BootloaderConfig::new_default();
    // 물리 메모리 전체를 이 주소부터 통째로 매핑해 달라고 해요(L4 칸 128번). 6단계와 같은 곳이에요.
    config.mappings.physical_memory = Some(Mapping::FixedAddress(0x0000_4000_0000_0000));
    // 부팅 스택(커널 태스크 0번이 써요): L4 칸 224번. 맨 아래 한 페이지는 부트로더가 비워 둬요(가드 페이지).
    config.mappings.kernel_stack = Mapping::FixedAddress(0x0000_7000_0000_0000);
    config.kernel_stack_size = 128 * 1024;
    // 부트로더가 알아서 자리를 고르는 것들(부트 정보, 프레임버퍼, 램디스크)은 이 범위 안에 두게 해요:
    // L4 칸 208~223번. 기본값은 0번지부터 찾아서, 사용자 공간인 1번 칸을 차지할 수 있거든요.
    config.mappings.dynamic_range_start = Some(0x0000_6800_0000_0000);
    config.mappings.dynamic_range_end = Some(0x0000_6fff_ffff_f000);
    // 화면 해상도는 펌웨어가 정해 둔 것을 그대로 써요(최소 크기를 정하면 부트로더가
    // 조건에 맞는 "가장 큰" 모드를 골라서, QEMU에서는 2560x1600 같은 아주 큰 화면이 돼요).
    config
};

entry_point!(kernel_main, config = &BOOTLOADER_CONFIG);

fn kernel_main(boot_info: &'static mut BootInfo) -> ! {
    // (22단계) 부팅 시간 재기: 커널에 들어온 순간의 TSC. PVH 길은 32비트 진입 코드가 이미 적어 뒀어요.
    if !pvh::BOOTED.load(core::sync::atomic::Ordering::Relaxed) {
        pvh::PVH_ENTRY_TSC.store(net::rdtsc(), core::sync::atomic::Ordering::Relaxed);
    }
    serial::init();
    serial_println!("[my_os] 커널 시작");

    // --- 0. 화면 ------------------------------------------------------------
    // 부트로더가 넘겨준 프레임버퍼를 콘솔에 알려 줘요. 이게 끝나야 println!이 화면에 보여요.
    let fb_info = boot_info.framebuffer.as_mut().map(|fb| {
        let info = fb.info();
        console::FrameBufferInfo {
            address: fb.buffer_mut().as_mut_ptr() as u64,
            byte_len: info.byte_len,
            width: info.width,
            height: info.height,
            stride: info.stride,
            bytes_per_pixel: info.bytes_per_pixel,
            format: match info.pixel_format {
                PixelFormat::Rgb => console::PixelFormat::Rgb,
                PixelFormat::Bgr => console::PixelFormat::Bgr,
                PixelFormat::U8 => console::PixelFormat::Gray,
                PixelFormat::Unknown { red_position, green_position, blue_position } => console::PixelFormat::Other {
                    red: red_position / 8,
                    green: green_position / 8,
                    blue: blue_position / 8,
                },
                _ => console::PixelFormat::Bgr,
            },
        }
    });
    // UEFI로 왔는지 BIOS로 왔는지는 메모리 지도의 구역 종류를 보면 알 수 있어요.
    // 펌웨어만 아는 구역은 UnknownUefi(UEFI 메모리 종류 번호) 또는 UnknownBios(E820 종류 번호)로 와요.
    let firmware = if pvh::BOOTED.load(core::sync::atomic::Ordering::Relaxed) {
        "PVH"
    } else if boot_info.memory_regions.iter().any(|r| matches!(r.kind, MemoryRegionKind::UnknownUefi(_))) {
        "UEFI"
    } else {
        "BIOS"
    };
    unsafe { console::init(fb_info, firmware) };
    {
        let mut writer = WRITER.lock();
        writer.clear_everything();
        writer.clear_screen();
    }
    console::draw_status(0);
    if firmware == "PVH" {
        println!("Hello from Ferrox! Booted directly by the VM manager (PVH), no firmware, no bootloader.");
    } else {
        println!("Hello from Ferrox! Booted by {} through bootloader 0.11.", firmware);
    }
    match fb_info {
        Some(fb) => {
            let (cols, rows) = console::size();
            ok_fmt(format_args!("framebuffer {}x{}, {} bytes/pixel, {:?}, stride {} -> {}x{} text cells (8x16 font)",
                fb.width, fb.height, fb.bytes_per_pixel, fb.format, fb.stride, cols, rows));
        }
        None => serial_println!("[!!] 프레임버퍼가 없어요. 화면 없이 시리얼로만 출력해요."),
    }

    // --- 1. 인터럽트 준비 ---------------------------------------------------
    gdt::init();
    ok("GDT with user segments (ring 3) + TSS loaded (one per CPU)");
    security::enable_cpu_features();
    task::enable_sse();
    linux::init();
    ok("syscall instruction open for Linux programs (SSE on)");
    interrupts::init();
    // (44단계) 부팅 때 자가 시험(int3, 커널 스택 넘침)은 명령줄 ferrox.selftest=1일 때만 해요.
    let selftest = pvh::cmdline_flag("ferrox.selftest");
    let verbose = pvh::cmdline_flag("ferrox.verbose");
    serial::QUIET.store(pvh::cmdline_flag("ferrox.quiet"), core::sync::atomic::Ordering::Relaxed);
    if selftest {
        unsafe { asm!("int3", options(nomem, nostack)) };
    }
    ok("IDT loaded, int 0x80 open for user programs");
    // (25단계) PIT이 없으면(Cloud Hypervisor 같은 기계) 힙이 준비된 뒤 I/O APIC과 로컬 APIC 타이머로 켜요.
    apic::set_rsdp(boot_info.rsdp_addr.into_option());
    let irq_mode = pic::init();
    interrupts::enable();
    if let pic::Mode::Pic = irq_mode {
        // (23단계) 시리얼 콘솔에서 치는 글자도 받아요(키보드가 없는 microVM의 유일한 입력).
        interrupts::enable_serial_input();
        ok("PIC remapped to 32-47, timer at 100 Hz, keyboard and serial input on");
    } else {
        serial_println!("[ioapic] PIT이 돌지 않아요. 메모리가 준비되면 I/O APIC과 로컬 APIC 타이머로 켜요");
    }
    let (now, source) = clock::init_any();
    random::seed(now ^ net::rdtsc());
    match source {
        clock::Source::Rtc => serial_println!("[clock] RTC: 유닉스 시간 {}초", now),
        clock::Source::Cmdline => serial_println!("[clock] RTC가 없어서 명령줄의 ferrox.time=을 썼어요: 유닉스 시간 {}초", now),
        clock::Source::None => serial_println!("[clock] RTC도 ferrox.time=도 없어요. 1970년 1월 1일부터 셈해요"),
    }

    // --- 2. 물리 메모리와 페이징 ---------------------------------------------
    let physical_memory_offset = boot_info.physical_memory_offset.into_option().expect("bootloader did not map physical memory");
    unsafe { memory::init(physical_memory_offset, &boot_info.memory_regions) };
    // (29단계) KVM이면 kvmclock으로 호스트 시각을 나노초까지 맞춰요(RTC는 초 단위).
    if let Some(delta) = clock::sync_from_kvmclock() {
        serial_println!("[clock] kvmclock: 호스트 시각에 맞췄어요 ({:+} µs)", delta / 1000);
    }
    // 사용자 공간으로 쓸 L4 칸 1번이 정말 비어 있는지 확인해요. 부트로더가 뭔가 넣어 뒀다면
    // 사용자 프로그램이 그걸 덮어쓸 테니 일찍 멈추는 게 나아요.
    // (11단계) 사용자 공간은 L4 칸 0번과 1번이에요. 0번 칸에는 부트로더가 남긴 제자리 매핑이 있어서 지워요.
    // 커널 자신은 맨 위(511번 칸, 0xffff_ffff_8000_0000)에 있어요(kernel/.cargo/config.toml).
    let cleared = memory::release_low_slot();
    assert!(memory::user_slots_are_free(), "L4 slots 0 and 1 are already used, cannot place user space there");
    // (7단계) 부트로더가 넘겨준 메모리 지도를 시리얼에 찍어요. UEFI와 BIOS의 지도가 어떻게 다른지 볼 수 있어요.
    // (44단계) 부팅 시리얼을 줄이려고 명령줄 ferrox.verbose=1일 때만 찍어요.
    if verbose {
        serial_println!("[memory] 부트로더가 남긴 L4 칸 {}개를 지웠어요(사용자 공간으로 써요)", cleared);
        for slot in memory::used_kernel_slots() {
            serial_println!("[memory] 커널이 쓰는 L4 칸: {}", slot);
        }
        for r in boot_info.memory_regions.iter() {
            serial_println!("[memory] {:#014x} - {:#014x} {:?}", r.start, r.end, r.kind);
        }
    }
    let highest = boot_info.memory_regions.iter().map(|r| r.end).max().unwrap_or(0);
    let (_, usable) = memory::frame_stats();
    boot_mark(0);
    ok_fmt(format_args!("paging ready, {} MiB usable RAM ({} regions in the {} memory map, highest {:#x}), user space = L4 slots 0 and 1",
        usable / 1024 / 1024, boot_info.memory_regions.len(), firmware, highest));

    // --- 3. 힙과 커널 스택 영역 ----------------------------------------------
    allocator::init().expect("heap init failed");
    // (30단계) 커널 기록(audit): 힙이 생기자마자 켜요. 사용자 프로그램이 뜨기 전이라 빠지는 일이 없어요.
    audit::init();
    let boxed = Box::new(41);
    let numbers: Vec<u64> = (1..=10).collect();
    ok_fmt(format_args!("heap {} KiB to start, grows as needed, Box={} Vec sum={}",
        allocator::HEAP_INITIAL / 1024, *boxed + 1, numbers.iter().sum::<u64>()));
    drop((boxed, numbers));
    if let pic::Mode::NoPit = irq_mode {
        match ioapic::start(boot_info.rsdp_addr.into_option()) {
            Ok(()) => {
                ioapic::enable(1, pic::KEYBOARD_VECTOR);
                interrupts::enable_serial_input();
                ok_fmt(format_args!("no PIT/PIC: I/O APIC at {:#x} ({} pins), local APIC timer at 100 Hz (TSC {} MHz from {}), serial input on",
                    ioapic::physical(), ioapic::pins(), net::tsc_per_us(), ioapic::tsc_source()));
            }
            Err(e) => {
                serial_println!("[!!] no PIT and no I/O APIC timer ({}). stopping.", e);
                panic!("no timer: {}", e);
            }
        }
    }
    kstack::init().expect("kernel stack area init failed");
    ok("kernel stacks: 32 KiB each with an unmapped guard page below");
    boot_mark(1);

    // --- 4. 파일 시스템 ------------------------------------------------------
    // (7단계) initrd는 커널 안에 넣지 않고 따로 된 파일(디스크 이미지 안의 "ramdisk")이에요.
    // 부트로더가 그 파일을 메모리에 올리고 주소와 길이를 알려 줘요. 6단계까지는 include_bytes!로
    // 커널 파일 안에 통째로 넣었어요. 이제 프로그램을 바꿔도 커널을 다시 컴파일할 필요가 없어요.
    // (32단계) 명령줄 root=/dev/vda면 루트(/)가 디스크예요. 그때는 램디스크가 없어도 돼요.
    let cmd = pvh::cmdline();
    let root_dev = cmd.split_whitespace().find_map(|w| w.strip_prefix("root=")).filter(|d| d.starts_with("/dev/vd") || d.starts_with("/dev/hd"));
    let root_ro = cmd.split_whitespace().any(|w| w == "ro");
    match boot_info.ramdisk_addr.into_option() {
        Some(addr) => {
            let mut ramdisk: &'static [u8] = unsafe { core::slice::from_raw_parts(addr as *const u8, boot_info.ramdisk_len as usize) };
            // (42단계) xz로 압축한 램디스크면 먼저 힙에 풀어요. 풀린 것은 끝까지 두고(fs의 파일이 그 자리를 가리켜요),
            // 압축본이 있던 메모리는 부트로더가 잡아 둔 곳이라 그대로 남아요.
            if xz::is_xz(ramdisk) {
                ramdisk = unpack_xz_initrd(ramdisk);
            }
            let (files, bytes) = fs::init(ramdisk).expect("initrd is broken");
            ok_fmt(format_args!("RAM disk: {} files ({} KiB) unpacked from the initrd at {:#x}",
                files, bytes / 1024, ramdisk.as_ptr() as u64));
            // (42단계) 커널 안 글꼴은 한글·라틴만이에요. 전체판 램디스크에 있는 전체 글꼴로 바꿔요.
            if let Some(n) = unifont::load_from_initrd() {
                ok_fmt(format_args!("Console font: {} glyphs from {}", n, unifont::FULL_PATH));
            }
        }
        None if root_dev.is_some() => fs::init_empty(),
        None => panic!("the bootloader did not load a ramdisk (initrd). build the image with `cargo run` in the project folder"),
    }
    vfs::mount_virtual();
    clock::mark_tsc();

    // --- 4-2. 디스크 --------------------------------------------------------
    // (32단계) 블록 장치를 모두 찾아요(virtio-blk → vda, vdb ..., ATA → hdb, hdc).
    // root=가 있으면 그 디스크를 루트로, 루트로 안 쓴 첫 디스크를 /disk에 붙여요. 빈 디스크면 먼저 포맷해요.
    // 디스크가 없어도 커널은 계속 돌아요. /disk만 없을 뿐이에요.
    boot_mark(2);
    let devices = pci::scan();
    let ndisks = vfs::probe_disks(&devices);
    serial_println!("[disk] {} block devices", ndisks);
    if let Some(dev) = root_dev {
        match vfs::mount_root(dev, root_ro) {
            Ok((source, info)) => {
                let sb = vfs::root_superblock();
                ok_fmt(format_args!("root filesystem: MyFS on {} ({}), {} blocks of 4 KiB, {} inodes, mount #{}",
                    source, if root_ro { "ro" } else { "rw" }, sb.map(|s| s.total_blocks).unwrap_or(0),
                    sb.map(|s| s.inode_count).unwrap_or(0), sb.map(|s| s.mount_count).unwrap_or(0)));
                serial_println!("[disk] root {} mounted", source);
                if info.as_ref().is_some_and(|i| i.was_unclean) {
                    println!("[!!] root disk was not shut down cleanly last time. files and folders are whole; the last second or two of writes may be missing.");
                }
                if let Some(i) = info {
                    disk_notes(&i);
                }
            }
            Err(e) => panic!("cannot mount root {}: {:?}", dev, e),
        }
    }
    let mut foreign = alloc::vec::Vec::new();
    let data_disk = vfs::mount_data_disk(&mut foreign);
    for name in &foreign {
        println!("[!!] /dev/{} holds something that is not MyFS, so it was left alone.", name);
        println!("     to erase it and use it: mount -o format /dev/{} /disk", name);
        serial_println!("[!!] /dev/{} holds something that is not MyFS, so it was left alone", name);
    }
    match data_disk {
        Ok((model, bytes, info)) => {
            ok_fmt(format_args!("disk found: {}, {} KiB", model, bytes / 1024));
            if info.formatted {
                ok("disk was blank, formatted it as MyFS");
            }
            if info.was_unclean {
                WRITER.lock().set_color(Color::Yellow, Color::Black);
                println!("[!!] disk was not shut down cleanly last time (no 'shutdown').");
                serial_println!("[!!] disk was not shut down cleanly last time; redid {} changes from the journal", info.replayed);
                println!("     what programs wrote in the last second may be missing. everything synced before is kept.");
                if info.replayed > 0 {
                    println!("     names and folders are whole: redid the last {} changes from the journal.", info.replayed);
                }
                WRITER.lock().set_color(Color::LightGray, Color::Black);
            }
            if let Some((files, dirs)) = info.migrated {
                ok_fmt(format_args!("old MyFS v1 disk converted to v2: {} files, {} folders kept", files, dirs));
            }
            if info.leaked > 0 {
                ok_fmt(format_args!("took back {} disk blocks lost when the power went off last time", info.leaked));
            }
            if info.orphans > 0 {
                ok_fmt(format_args!("freed {} deleted-but-open files left from last time", info.orphans));
            }
            disk_notes(&info);
            let n = undo::undoable();
            if n > 0 {
                ok_fmt(format_args!("{} command{} from before can still be undone (undo list)", n, if n == 1 { "" } else { "s" }));
                let cut = undo::cut_off();
                if cut > 0 {
                    ok_fmt(format_args!("{} of them {} running when the power went off (\"cut off\" in the list)", cut, if cut == 1 { "was" } else { "were" }));
                }
            }
            if let Some(sb) = vfs::data_superblock() {
                ok_fmt(format_args!("MyFS v2 mounted on {}: {} blocks of 4 KiB, {} inodes, mount #{}",
                    vfs::MOUNT_POINT, sb.total_blocks, sb.inode_count, sb.mount_count));
            }
        }
        Err(e) => {
            WRITER.lock().set_color(Color::Yellow, Color::Black);
            println!("[!!] no data disk ({:?}). files are kept in RAM only. see README.", e);
            // (24단계) 화면이 없는 microVM에서도 보이게 시리얼에도 적어요.
            serial_println!("[!!] no data disk ({:?}). files are kept in RAM only.", e);
            WRITER.lock().set_color(Color::LightGray, Color::Black);
        }
    }

    // --- 4-3. PCI와 네트워크 카드 (6단계) -------------------------------------
    // PCI 버스를 훑어 장치 목록을 만들고, 그중 e1000 네트워크 카드를 켜요.
    // 카드가 없어도 커널은 계속 돌아요. 네트워크 명령만 "장치 없음"이라고 답해요.
    boot_mark(3);
    ok_fmt(format_args!("PCI: {} devices found", devices.len()));
    // (18단계) virtio-net이 있으면 그것을, 없으면 e1000을 써요(nic.rs).
    let nic_result = nic::init(&devices);
    // (53단계) vsock 장치가 있으면 호스트가 이 통로로 명령을 보내고 기록을 받아요(vsock.rs, hostctl.rs).
    vsock::probe(&devices);
    *pci::DEVICES.lock() = devices;
    match nic_result {
        Ok(line) => {
            ok_fmt(format_args!("{}", line));
        }
        Err(e) => {
            WRITER.lock().set_color(Color::Yellow, Color::Black);
            println!("[!!] no network card ({:?}). networking is off. see README.", e);
            WRITER.lock().set_color(Color::LightGray, Color::Black);
        }
    }

    // --- 5. 멀티태스킹 -------------------------------------------------------
    boot_mark(4);
    scheduler::init();
    ok_fmt(format_args!("scheduler on: round robin, {} ms time slice",
        scheduler::TIME_SLICE_TICKS * 1000 / pic::TIMER_HZ as u64));

    // --- 6. 커널 스택 보호 페이지 시험 ----------------------------------------
    // 끝없이 재귀하는 커널 태스크를 띄워요. 스택이 넘쳐 보호 페이지에 닿으면 더블 폴트가
    // 나고, 처리 함수가 그 태스크만 끝내요. 커널(우리)은 계속 돌아야 성공이에요.
    // (44단계) 자가 시험이라 명령줄 ferrox.selftest=1일 때만 해요(TCG에서 약 17 ms).
    if selftest {
        let test = scheduler::spawn_kernel("kstack-test", stack_overflow_task, 0).expect("spawn failed");
        match scheduler::wait(test) {
            Some(scheduler::EXIT_FAULT) => ok("kernel stack overflow caught by guard page, kernel survived"),
            other => println!("[!!] kernel stack test ended strangely: {:?}", other),
        }
    }

    // (19단계) /proc/loadavg를 5초마다 셈하는 커널 태스크
    let _ = scheduler::spawn_kernel("loadavg", procfs::loadavg_task, 0);
    // (54단계) 모아 둔 디스크 쓰기를 1초마다 내보내는 커널 태스크
    if ndisks > 0 {
        let _ = scheduler::spawn_kernel("writeback", vfs::writeback_task, 0);
    }

    // (22단계) 로컬 APIC를 켜고 타이머와 TSC 빠르기를 한 번에 재요. 네트워크 스택도 이 TSC 값을 써요.
    // (44단계) 50 ms → 8 ms(PIT 카운터를 직접 읽어요, apic::calibrate).
    boot_mark(5);
    let apic_result = apic::init_bsp();
    if apic_result.is_ok() && !ioapic::ACTIVE.load(core::sync::atomic::Ordering::Relaxed) {
        apic::calibrate();
    }
    let xz_tsc = XZ_TSC.load(core::sync::atomic::Ordering::Relaxed);
    if xz_tsc != 0 && net::tsc_per_us() > 1 {
        serial_println!("[boot] xz initrd unpack: {} ms (memory {} ms)", net::tsc_to_us(xz_tsc) / 1000,
            net::tsc_to_us(XZ_ALLOC_TSC.load(core::sync::atomic::Ordering::Relaxed)) / 1000);
    }

    boot_mark(6);
    // --- 6-2. 네트워크 스택 (6단계) ------------------------------------------
    // 스택을 만들고 net 태스크를 띄워 DHCP를 시작해요.
    // (44단계) 예전에는 주소를 받을 때까지 최대 0.5초 기다렸어요. 이제 기다리지 않고 로그인 화면으로 가요.
    // 주소를 받으면 net 태스크가 "[ok] DHCP: ..." 줄을 시리얼에 찍어요(ifconfig로도 볼 수 있어요).
    if nic::present() {
        match net::init() {
            Ok(()) => {
                let config = net::with_stack(|s| s.config).unwrap();
                if config.configured() && config.how == net::How::Static {
                    // (23단계) 명령줄 ip=로 정한 고정 주소
                    ok_fmt(format_args!("static address (ip= on the command line): {}/{} gateway {} dns {} ({})",
                        net::wire::IpFmt(config.ip), net::wire::IpFmt(config.mask), net::wire::IpFmt(config.gateway),
                        net::wire::IpFmt(config.dns), if net::uses_irq() { "interrupts" } else { "polling" }));
                } else {
                    ok("network: DHCP started in the background (see 'ifconfig')");
                }
            }
            Err(e) => println!("[!!] network stack did not start: {}", e),
        }
    } else {
        // (23단계) 카드가 없어도 127.0.0.1은 써요(svd가 띄우는 서비스들이 루프백으로 이야기해요).
        match net::init() {
            Ok(()) => ok("network: no card, loopback 127.0.0.1 only"),
            Err(e) => println!("[!!] network stack did not start: {}", e),
        }
    }

    boot_mark(7);
    // (14단계) 나머지 CPU 깨우기
    let rsdp = boot_info.rsdp_addr.into_option();
    match apic_result {
        Ok(physical) => {
            let cpus = smp::start_aps(&boot_info.memory_regions, rsdp, smp::MAX_CPUS);
            // (18단계) 모든 CPU가 자기 GDT를 갖췄으니(CPU 번호를 믿을 수 있어요) CPU별 힙 바구니를 켜요.
            allocator::enable_cpu_caches();
            ok_fmt(format_args!("SMP: {} CPU(s) online (local APIC at {:#x}, AP timer {} counts per 10 ms tick)",
                cpus, physical, apic::count_per_tick()));
            // (18단계) 로컬 APIC가 켜졌으니 virtio-net 받기 줄 인터럽트(MSI-X)를 CPU들에게 나눠 줘요.
            if virtio_net::present() && virtio_net::MSIX.load(core::sync::atomic::Ordering::Relaxed) {
                net::start_msix();
                ok_fmt(format_args!("virtio-net: {} RX queue interrupt(s) via MSI-X, handled on CPU {}",
                    virtio_net::pairs(),
                    (0..virtio_net::pairs()).map(|q| alloc::format!("{}", virtio_net::RX_CPU[q].load(core::sync::atomic::Ordering::Relaxed))).collect::<alloc::vec::Vec<_>>().join(",")));
            }
        }
        Err(e) => {
            net::calibrate_tsc();
            println!("[!!] no local APIC ({}), running on one CPU", e);
            allocator::enable_cpu_caches();
        }
    }
    boot_mark(8);
    ok_fmt(format_args!("hardening: {}", security::summary()));
    // (51단계) 서명된 프로그램만 실행: 믿는 공개 키와 서명된 파일 목록을 읽고, 켜라고 했으면 첫 프로그램 전에 켜요.
    if let Some(line) = signed::init() {
        ok_fmt(format_args!("{}", line));
    }
    // (53단계) 호스트 통로는 서비스와 로그인보다 먼저 열어요. 장치가 없으면 아무 일도 안 해요.
    vsock::start();
    hostctl::start();

    serial_println!("[my_os] 21단계 초기화 완료. 로그인 화면을 띄워요.");
    // (22단계) 부팅 시간과 메모리. 자동 테스트(tools/boot_time.py)가 이 줄을 읽어요.
    pvh::report_boot();
    report_boot_phases();
    println!();

    // (14단계) 서비스 관리자: /etc/services에 적힌 서버들을 띄우고 지켜봐요(죽으면 다시 띄움).
    if vfs::lookup("/bin/svd").is_ok() && vfs::lookup("/etc/services").is_ok() {
        match process::spawn("/", "/bin/svd", "") {
            Ok(pid) => ok_fmt(format_args!("service manager svd started (pid {}); svc shows the services", pid)),
            Err(e) => println!("[!!] cannot start /bin/svd: {:?}", e),
        }
    }

    // --- 7. 사용자 셸 --------------------------------------------------------
    // (20단계) 먼저 로그인 화면(busybox의 login)을 띄워요. 이름과 비밀번호를 /etc/passwd, /etc/shadow와 맞춰 보고,
    // 맞으면 그 사람의 uid로 바꾼 뒤 로그인 셸(/etc/passwd에 적힌 bash)을 띄워요. 셸이 끝나면 다시 로그인 화면이에요.
    // (19단계) login이 없으면 busybox의 ash(/bin/sh -l)를 root로 바로 띄우고, 그것도 없으면 예전 셸(fsh)이에요.
    // 이 프로그램이 세션과 프로세스 그룹을 이끌고(setsid), 터미널의 앞쪽 그룹이 돼요. 그래야 작업 제어(Ctrl+Z, fg, bg)가 돼요.
    loop {
        let (path, args) = if vfs::lookup("/bin/login").is_ok() && vfs::lookup("/etc/passwd").is_ok() {
            ("/bin/login", "")
        } else if vfs::lookup("/bin/busybox").is_ok() && vfs::lookup("/bin/sh").is_ok() {
            ("/bin/sh", "-l")
        } else {
            ("/bin/fsh", "")
        };
        let home = if vfs::lookup("/root").and_then(vfs::is_dir).unwrap_or(false) { "/root" } else { "/" };
        match process::spawn(home, path, args) {
            Ok(pid) => {
                scheduler::with_each(|t| {
                    if t.id == pid {
                        t.cwd = alloc::string::String::from(home);
                    }
                });
                tty::CONSOLE_SID.store(pid, core::sync::atomic::Ordering::SeqCst);
                scheduler::set_foreground(pid);
                let code = scheduler::wait(pid).unwrap_or(0);
                scheduler::set_foreground(0);
                // 셸이 명령 줄에서 죽었으면 터미널이 글자를 되비치지 않는 상태로 남아 있어요. 로그인 화면은 언제나 처음 설정으로 시작해요.
                tty::CONSOLE.set_termios_raw(tty::Termios::default(), false);
                WRITER.lock().set_color(Color::Yellow, Color::Black);
                if path != "/bin/login" {
                    println!("[kernel] shell exited (code {}), starting a new one", code);
                }
                WRITER.lock().set_color(Color::LightGray, Color::Black);
            }
            // (46단계) 프로세스나 메모리가 잠깐 모자랄 수 있어요. 멈추지 않고 1초 뒤에 다시 해 봐요.
            Err(e) => {
                serial_println!("[kernel] cannot start {}: {:?}, trying again", path, e);
                scheduler::sleep(pic::TIMER_HZ as u64);
            }
        }
    }
}

/// 보호 페이지 시험용 커널 태스크: 스택을 넉넉히 쓰며 끝없이 재귀해요.
fn stack_overflow_task(_: usize) {
    let depth = stack_overflow(0);
    println!("unreachable: {}", depth);
}

#[allow(unconditional_recursion)] // 일부러 끝없이 재귀해요.
fn stack_overflow(depth: u64) -> u64 {
    let local = [depth; 32]; // 한 번 부를 때마다 스택을 256바이트 넘게 써요.
    core::hint::black_box(&local);
    stack_overflow(depth + 1) + local[0]
}

/// (42단계) xz 램디스크를 풀어 'static 슬라이스로 돌려줘요. 못 풀면 멈춰요(파일 시스템이 없으면 켤 수 없어요).
fn unpack_xz_initrd(packed: &'static [u8]) -> &'static [u8] {
    let start = unsafe { core::arch::x86_64::_rdtsc() };
    let size = xz::uncompressed_size(packed).unwrap_or_else(|e| panic!("the initrd is xz but cannot be read: {}", e));
    let mut buf: Vec<u8> = Vec::new();
    // (42단계 점검) 풀린 크기 말고도 부팅을 마칠 여유(8 MiB)가 남는지 먼저 봐요. 안 그러면 다 풀고 나서
    // 엉뚱한 곳(첫 프로그램 띄우기 등)에서 메모리가 모자라 멈춰요.
    if (size as u64).saturating_add(8 << 20) > allocator::available() || buf.try_reserve_exact(size).is_err() {
        panic!("not enough memory to unpack the xz initrd ({} KiB packed, {} KiB unpacked)", packed.len() / 1024, size / 1024);
    }
    buf.resize(size, 0);
    XZ_ALLOC_TSC.store(unsafe { core::arch::x86_64::_rdtsc() } - start, core::sync::atomic::Ordering::Relaxed);
    if let Err(e) = xz::decompress(packed, &mut buf) {
        panic!("the xz initrd is broken: {}", e);
    }
    // 이때는 아직 TSC 빠르기를 재기 전이라 걸린 시간은 TSC 값으로 적어 두고, 잰 뒤에 시리얼에 찍어요.
    XZ_TSC.store(unsafe { core::arch::x86_64::_rdtsc() } - start, core::sync::atomic::Ordering::Relaxed);
    ok_fmt(format_args!("initrd: unpacked xz {} KiB -> {} KiB", packed.len() / 1024, size / 1024));
    buf.leak()
}

/// (44단계) 부팅 단계마다 TSC 값. 다 끝난 뒤(TSC 빠르기를 잰 뒤) 한 줄로 찍어요.
const BOOT_PHASES: [&str; 9] = ["start+memory", "heap+stacks", "ramdisk", "disks", "nic", "scheduler+selftest", "timer", "network", "cpus"];
static BOOT_MARKS: [core::sync::atomic::AtomicU64; 9] = [const { core::sync::atomic::AtomicU64::new(0) }; 9];

fn boot_mark(i: usize) {
    BOOT_MARKS[i].store(unsafe { core::arch::x86_64::_rdtsc() }, core::sync::atomic::Ordering::Relaxed);
}

/// "[boot] phases (ms): start+memory 9.1, heap+stacks 0.4, ..." (커널에 들어온 때부터. 부트로더로 켜면 부트로더가 쓴 시간은 빠져요)
fn report_boot_phases() {
    use core::fmt::Write;
    let mut prev = pvh::PVH_ENTRY_TSC.load(core::sync::atomic::Ordering::Relaxed);
    if prev == 0 || net::tsc_per_us() <= 1 {
        return;
    }
    let mut line = alloc::string::String::from("[boot] phases (ms):");
    for (i, name) in BOOT_PHASES.iter().enumerate() {
        let t = BOOT_MARKS[i].load(core::sync::atomic::Ordering::Relaxed);
        if t == 0 {
            continue;
        }
        let us = net::tsc_to_us(t.saturating_sub(prev));
        let _ = write!(line, "{} {} {}.{}", if i == 0 { "" } else { "," }, name, us / 1000, us % 1000 / 100);
        prev = t;
    }
    serial_println!("{}", line);
}

/// (44단계) 그중 메모리를 잡고 0으로 채우는 데 걸린 TSC 값
static XZ_ALLOC_TSC: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// (42단계) xz 램디스크를 푸는 데 걸린 TSC 값(풀지 않았으면 0)
static XZ_TSC: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

fn ok(message: &str) {
    ok_fmt(format_args!("{}", message));
}

/// "[ok] ..." 한 줄을 화면에, 같은 내용을 시리얼에도 찍어요.
fn ok_fmt(args: core::fmt::Arguments) {
    WRITER.lock().set_color(Color::White, Color::Black);
    print!("[ok] ");
    WRITER.lock().set_color(Color::LightGreen, Color::Black);
    println!("{}", args);
    WRITER.lock().set_color(Color::LightGray, Color::Black);
    serial_println!("[ok] {}", args);
}

/// (14단계) 패닉 중인지. NMI를 받은 다른 CPU가 이것을 보고 멈춰요.
pub static PANICKING: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

fn halt_forever() -> ! {
    loop {
        unsafe { asm!("hlt", options(nomem, nostack)) };
    }
}

/// 패닉이 나면 여기로 와요. 커널 모드에서 복구할 수 없는 예외가 나도 패닉을 불러요.
/// (사용자 프로그램의 잘못은 패닉이 아니라 그 프로세스만 끝내요. interrupts.rs를 보세요.)
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    // 더 이상 인터럽트를 받지 않아요. 타이머가 다른 태스크로 바꾸지도 못해요.
    unsafe { asm!("cli", options(nomem, nostack)) };
    // (14단계) 다른 CPU도 모두 멈춰요(NMI). 두 CPU가 동시에 패닉이면 먼저 온 쪽만 찍어요.
    if PANICKING.swap(true, core::sync::atomic::Ordering::SeqCst) {
        halt_forever();
    }
    smp::halt_others();
    // 누가 화면/시리얼 락을 잡은 채로 여기 왔을 수 있으니 억지로 풀어요.
    unsafe {
        WRITER.force_unlock();
        serial::SERIAL.force_unlock();
    }
    WRITER.lock().set_color(Color::White, Color::Red);
    println!("KERNEL PANIC: {}", info);
    serial_println!("[my_os] 커널 패닉: {}", info);
    halt_forever()
}

/// (55단계) 붙인 디스크의 저널에 관해 알려 줄 것
fn disk_notes(info: &diskfs::MountInfo) {
    if info.journal_made && !info.formatted {
        ok_fmt(format_args!("made a journal on this disk: from now on a power cut cannot leave a change half done"));
    } else if !info.journal && !info.formatted {
        println!("[!!] this disk has no journal (it is too small or too full): a power cut can leave a change half done");
    }
}
