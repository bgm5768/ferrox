<p align="center">
  <img src="docs/assets/banner.svg" alt="Ferrox: a small, memory-safe server OS built in Rust" width="100%">
</p>

<p align="center">
  <b>English</b> ·
  <a href="README.ko.md">한국어</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="README.es.md">Español</a>
</p>

<p align="center">
  <img alt="Written in Rust" src="https://img.shields.io/badge/written%20in-Rust-b7410e?logo=rust&logoColor=white">
  <img alt="x86_64" src="https://img.shields.io/badge/arch-x86__64-555">
  <img alt="Boots with UEFI and BIOS" src="https://img.shields.io/badge/boot-UEFI%20%7C%20BIOS-2f6fb0">
  <img alt="137 automated tests" src="https://img.shields.io/badge/tests-137%20automated-2ea44f">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-blue"></a>
  <img alt="Status: experimental" src="https://img.shields.io/badge/status-experimental-orange">
</p>

**Ferrox** is an x86_64 operating system written from scratch in Rust. It started as a bootloader printing one line of text and grew, one stage at a time, into a multi-core kernel that runs unmodified Linux programs, serves web pages, restarts crashed services and installs only signed packages. The whole kernel is about 20,000 lines, small enough for one person to read.

```text
$ git clone https://github.com/bgm5768/ferrox && cd ferrox
$ cargo run          # builds the OS and boots it in QEMU with 4 CPUs
```

<p align="center">
  <img src="screenshots/15-stage14-smp-services.png" alt="Ferrox shell: the service manager running two web servers, a 4-CPU benchmark, randomized addresses and memory stats" width="88%">
  <br>
  <sub>The service manager runs two web servers, threads get 3.4× faster on 4 CPUs, and addresses change on every run (ASLR). Inside the OS the shell still uses its working name, <code>my_os</code>.</sub>
</p>

## Why Ferrox

| | |
|---|---|
| 🦀 **Memory-safe kernel** | Written in Rust, so whole classes of C kernel bugs (buffer overflows, use-after-free) are ruled out by the language. `unsafe` stays where the hardware is touched. |
| 🛡️ **Hardened by default** | W^X is enforced: a program cannot map memory that is both writable and executable (Linux allows that by default). Plus ASLR for stack, heap and mmap, NX, SMEP and UMIP. |
| 🐧 **Runs Linux programs unchanged** | About 150 Linux x86_64 system calls. Statically linked musl programs run as they are: BusyBox (`wget`, `nc`, `httpd`), Lua 5.4, and pigz on 4 threads with output identical to Linux. Signals, sockets, threads and epoll all work. |
| 🔏 **Signed packages** | The `pkg` package manager accepts only repositories signed with Ed25519 keys the system trusts. Every package is pinned by SHA-256, old indexes are refused (rollback protection), and keys can be rotated. |
| 💾 **Your files stay** | `/disk` is a real on-disk file system. What you write there is still there after a reboot, with no backup lists to maintain. |
| 🔁 **Services that come back** | The service manager `svd` starts your servers at boot, restarts them if they crash (1, 2, 4 … 30 s backoff) and keeps their logs in `/var/log`. Control it with `svc`. |
| ⚡ **Built for many cores** | SMP with per-CPU run queues and work stealing, per-connection TCP locks, and virtio-net with one receive queue and MSI-X interrupt per CPU. A built-in lock-order checker reports 0 violations under load. |
| ✅ **Tested at every step** | 137 automated tests boot the system and check everything from the shell to packages, networking and threads, on BIOS and UEFI, with 4 CPUs and 1 CPU. |

## At a glance

| | |
|---|---|
| Kernel | about 20,000 lines of Rust |
| Boot image | about 9.5 MB (UEFI), 9.9 MB (BIOS) |
| Memory | runs in 256 MB |
| Programs included | 25 native Rust tools, 22 C programs, BusyBox, Lua, pigz |
| Network | own TCP/IP stack, virtio-net (multi-queue) and e1000 drivers |
| Web server | about 9,200 requests/s on 4 CPUs (QEMU without KVM, tap network, 32 connections) |

## Quick start

You need **Rust** (through [rustup](https://rustup.rs)) and **QEMU**. The exact nightly toolchain is pinned in `rust-toolchain.toml` and installs itself on the first build.

<details open>
<summary><b>Windows</b></summary>

1. Install Rust with `rustup-init.exe` from [rustup.rs](https://rustup.rs) and [Git for Windows](https://git-scm.com/download/win).
2. Install QEMU with the Windows installer linked from [qemu.org/download](https://www.qemu.org/download/#windows). Its UEFI firmware comes with it.
3. Add `C:\Program Files\qemu` to your `PATH`, or tell Ferrox where QEMU is:
   ```bat
   set QEMU=C:\Program Files\qemu\qemu-system-x86_64.exe
   ```
4. In a terminal:
   ```bat
   git clone https://github.com/bgm5768/ferrox
   cd ferrox
   cargo run
   ```

Building natively on Windows is new and has not been tested on a real Windows PC yet. If something breaks, please [open an issue](https://github.com/bgm5768/ferrox/issues).
</details>

<details>
<summary><b>macOS</b></summary>

```sh
brew install qemu          # includes the UEFI firmware
git clone https://github.com/bgm5768/ferrox && cd ferrox
cargo run
```
Apple silicon works too: QEMU emulates x86_64, a little slower.
</details>

<details>
<summary><b>Linux</b></summary>

```sh
sudo apt install qemu-system-x86 ovmf        # Ubuntu, Debian
sudo dnf install qemu-system-x86 edk2-ovmf   # Fedora
sudo pacman -S qemu-full edk2-ovmf           # Arch
git clone https://github.com/bgm5768/ferrox && cd ferrox
cargo run
```
</details>

More ways to boot:

```sh
cargo run -- bios            # legacy BIOS boot (no UEFI firmware needed)
MYOS_SMP=1 cargo run         # one CPU instead of four
cargo run -- images          # print the disk image paths, e.g. to write to a USB stick
```

### Things to try

```text
help                      list the commands
svc                       services started at boot (web, www)
lua /home/hello.lua       Lua 5.4, unmodified
busybox uname -a          BusyBox, unmodified
cthread                   25 checks of Linux threads
csecure addr              run it twice: the addresses change (ASLR)
echo hi > /disk/note.txt  still there after a reboot
mem                       memory, CPUs and lock statistics
shutdown                  flush the disk and power off
```

While it runs, open <http://127.0.0.1:5581/> (epoll web server) and <http://127.0.0.1:5582/> (BusyBox httpd) on your computer.

<details>
<summary><b>Try the signed package manager</b></summary>

Create your own signing key once, rebuild so the image trusts it, then serve the demo repository (on Windows use `py` instead of `python3`):

```sh
python3 tools/pkgtool.py keygen mykey     # secret key stays outside the project folder
cargo build                               # bakes keys/mykey.pub into the image
python3 tools/pkgtool.py all              # builds, indexes and signs the demo packages
python3 tools/pkgtool.py serve repo       # serves them on 127.0.0.1:8080
```

In a second terminal run `cargo run`, then inside Ferrox:

```text
pkg update                signature ok: signed by mykey
pkg install motd          installs motd and its dependencies
motd
```
</details>

## Gallery

<table>
  <tr>
    <td><img src="screenshots/12-stage11-linux-c-programs.png" alt="C programs and Lua running unchanged"></td>
    <td><img src="screenshots/10-stage10-signatures.png" alt="Unsigned and forged package repositories are refused"></td>
  </tr>
  <tr>
    <td align="center"><sub>C programs and Lua built for Linux, running unchanged</sub></td>
    <td align="center"><sub>Unsigned or forged repositories are refused</sub></td>
  </tr>
  <tr>
    <td><img src="screenshots/19-stage18-virtio-net.png" alt="Received packets spread across 4 CPUs with virtio-net"></td>
    <td><img src="screenshots/01-uefi-shell.png" alt="UEFI boot log, processes, ping and the disk"></td>
  </tr>
  <tr>
    <td align="center"><sub>virtio-net spreads received packets across 4 CPUs</sub></td>
    <td align="center"><sub>UEFI boot, processes, ping and the persistent disk</sub></td>
  </tr>
</table>

## How it fits together

```mermaid
flowchart TB
  subgraph user["User space (ring 3)"]
    rust["Ferrox tools in Rust<br/>shell · pkg · svd · svc"]
    linux["Static Linux programs<br/>BusyBox · Lua · pigz · your C code"]
  end
  subgraph kernel["Ferrox kernel (Rust)"]
    abi["Ferrox system calls · Linux x86_64 system calls"]
    core["Processes and threads · per-CPU scheduler · virtual memory (W^X, ASLR)"]
    io["MyFS on /disk · TCP/IP · signals · epoll · pipes"]
    drv["virtio-net · e1000 · ATA · keyboard · framebuffer · APIC and MSI-X"]
  end
  rust --> abi
  linux --> abi
  abi --> core --> io --> drv
```

## Honest limits

Ferrox is a learning and hobby project, not a Linux replacement yet.

- **Tested in QEMU only.** USB boot on a real PC is documented but has not been checked on real hardware.
- **Text console only.** No graphics or mouse yet.
- **Linux programs must be statically linked.** No dynamic linking, AF_UNIX sockets, IPv6, TLS or SSH yet.
- **Small file system.** `/disk` is 4 MiB, files up to 268 KiB, no journal.
- **No users or permissions yet.** Everything runs as one user.
- **Page faults still take the big kernel lock,** so fork-heavy servers do not scale with CPUs yet.
- Benchmarks were measured in QEMU without KVM. Real hardware will differ.

Next on the [roadmap](docs/ROADMAP.md): virtio-blk, page faults outside the big lock, IOAPIC, a journaled file system, users and permissions, SSH and TLS.

## Built in 18 stages

Every stage is one commit, so you can watch an OS grow from nothing. Click a commit to see the full source at that point (or `git checkout <commit>`). Detailed notes for each stage are in Korean in [docs/stages](docs/stages/README.md).

| Stage | Commit | What was added | Notes |
|---|---|---|---|
| 1 | [`070d605`](https://github.com/bgm5768/ferrox/tree/070d605558494e8026294f48614b875746fe04f0) | BIOS boot, VGA text output, serial log | in commit |
| 2 | [`ad24319`](https://github.com/bgm5768/ferrox/tree/ad243192b1acb8302afa461e4d3301961add2bc2) | CPU exceptions, timer and keyboard interrupts, paging and kernel heap | in commit |
| 3 | [`46e374c`](https://github.com/bgm5768/ferrox/tree/46e374c7aba17f96ce01c13cff709d043c6a2a75) | Multitasking: task stacks, context switches, timer scheduler | in commit |
| 4 | [`ec841c9`](https://github.com/bgm5768/ferrox/tree/ec841c9be1a510ac6d7e22cf729fdaf36c3dd932) | User mode (ring 3) programs and system calls | [stage 4](docs/stages/stage-04.md) |
| 5 | [`839c57c`](https://github.com/bgm5768/ferrox/tree/839c57ca58895814082c97db28c5680f254f67b3) | ATA disk driver and a file system that survives reboots | [stage 5](docs/stages/stage-05.md) |
| 6 | [`e762793`](https://github.com/bgm5768/ferrox/tree/e762793de77b2fa6e7921220711d2f86f460ef72) | e1000 network card and a TCP/IP stack written from scratch | [stage 6](docs/stages/stage-06.md) |
| 7 | [`16ab210`](https://github.com/bgm5768/ferrox/tree/16ab210750a3b74ccb72f7e4f8543f0b419cfb4b) | UEFI boot and a pixel framebuffer console | [stage 7](docs/stages/stage-07.md) |
| 8 | [`303f87f`](https://github.com/bgm5768/ferrox/tree/303f87f284436d87c69fa9c924e19728b129ffec) | fork (copy-on-write), exec, waitpid, pipes and a new shell | [stage 8](docs/stages/stage-08.md) |
| 9 | [`b37b418`](https://github.com/bgm5768/ferrox/tree/b37b418ea939a323bc69e08371bfddbf034b3753) | Package manager: sbrk and user heap, `.mpk` format, `pkg` | [stage 9](docs/stages/stage-09.md) |
| 10 | [`cc09763`](https://github.com/bgm5768/ferrox/tree/cc09763394d30778dd6aa032f59514e403d22f7e) | Ed25519 package signing, key rotation, rollback protection | [stage 10](docs/stages/stage-10.md) |
| 11 | [`9005af3`](https://github.com/bgm5768/ferrox/tree/9005af3309fccfa972224e652f5e1253163188cd) | Linux x86_64 system calls: static musl C programs and Lua 5.4 | [stage 11](docs/stages/stage-11.md) |
| 12 | [`e174eae`](https://github.com/bgm5768/ferrox/tree/e174eae3d2f12f6987f8f91498b54a621194f7f9) | POSIX signals, Linux TCP/UDP sockets, BusyBox wget/nc/httpd | [stage 12](docs/stages/stage-12.md) |
| 13 | [`c1382a5`](https://github.com/bgm5768/ferrox/tree/c1382a57e47302894f0c5acf48279a25f080b9d1) | Linux threads (clone, futex) and pigz 2.8 | [stage 13](docs/stages/stage-13.md) |
| 14 | [`11608ce`](https://github.com/bgm5768/ferrox/tree/11608ce52ff121c38f792fd460e8de0c71e6ca95) | SMP, epoll, service manager `svd`, W^X, ASLR, SMEP, UMIP | [stage 14](docs/stages/stage-14.md) |
| 15 | [`f45ea6b`](https://github.com/bgm5768/ferrox/tree/f45ea6b2d68c94a5e8460051ba19fb20a4fd06df) | Splitting the big kernel lock, lock-order checker and `lockstat` | [stage 15](docs/stages/stage-15.md) |
| 16 | [`2d021b3`](https://github.com/bgm5768/ferrox/tree/2d021b37544637f55aabef173c2f6f654246ccb7) | Per-CPU run queues and work stealing | [stage 16](docs/stages/stage-16.md) |
| 17 | [`c2ecdf0`](https://github.com/bgm5768/ferrox/tree/c2ecdf0f7ceb4a655740663985f9fa870427162d) | Per-connection TCP locks and per-socket wakeups | [stage 17](docs/stages/stage-17.md) |
| 18 | [`c77b666`](https://github.com/bgm5768/ferrox/tree/c77b666b0cb5306f0280e5cfa645bcd036961ad4) | virtio-net with multiple queues spread across CPUs | [stage 18](docs/stages/stage-18.md) |

More reading (Korean): [locking design](docs/LOCKING.md) · [roadmap](docs/ROADMAP.md)

## Feedback

Bug reports, questions and ideas are welcome in [Issues](https://github.com/bgm5768/ferrox/issues). If Ferrox is interesting to you, a ⭐ helps others find it.

## License

Ferrox's own code is under the [MIT License](LICENSE). The third-party code below is not covered by it and keeps its own license.

### Third-party code included

Unmodified upstream sources, or files built from them:

- **BusyBox 1.36.1** (`c/busybox/busybox`): GNU GPL version 2. Where the source comes from, the config file and how it is built are in `c/busybox/`.
- **Lua 5.4.6** (`c/lua/`, `c/prebuilt/lua`): MIT License, Copyright © 1994–2023 Lua.org, PUC-Rio. The full text is at the end of `c/lua/src/lua.h`.
- **pigz 2.8 and zlib 1.3.1** (`c/pigz/pigz`): zlib License. See `c/pigz/README.md`.
- **Font** (`kernel/src/font.rs`): see `kernel/src/FONT-LICENSE.txt`.
