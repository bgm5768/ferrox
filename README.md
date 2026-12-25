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
  <img alt="Boots with UEFI, BIOS and PVH" src="https://img.shields.io/badge/boot-UEFI%20%7C%20BIOS%20%7C%20PVH-2f6fb0">
  <img alt="882 automated tests" src="https://img.shields.io/badge/tests-882%20automated-2ea44f">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-blue"></a>
  <img alt="Status: experimental" src="https://img.shields.io/badge/status-experimental-orange">
</p>

**Ferrox** is an x86_64 operating system written from scratch in Rust. It started as a bootloader printing one line of text and grew, one stage at a time, into a multi-core kernel that runs unmodified Linux programs, serves web pages, restarts crashed services and installs only signed packages. Since stage 20 it greets you like a Linux box: a login prompt, real GNU bash, `sudo` and `su`, `nano` and `man`, on top of BusyBox's 400 everyday commands such as `ls -al`, `vi`, `top`, `grep`, `tar` and `ping`. Since stage 21 you can also `ssh` in from your own computer, copy files with `scp` and `sftp`, and serve pages over HTTPS; `curl` checks certificates with OpenSSL. Since stage 22 a virtual machine manager can also start the kernel directly, with no firmware or bootloader (PVH, the way Firecracker starts a guest), and the kernel reports its own boot time. Since stage 23 it also runs on the bare devices of a Firecracker-style microVM: virtio-mmio networking, a serial console you can log in on, and the IP address, clock and devices taken from the kernel command line. Since stage 24 `/disk` can also live on a virtio-blk disk, the only kind of disk Firecracker offers. Since stage 25 it also boots on machines with no PC timer chip and no old interrupt controller (no PIT, no PIC), like Cloud Hypervisor: it runs on the I/O APIC and the local APIC timer and powers off through reduced-hardware ACPI. Since stage 26 dynamically linked programs run too: the kernel loads musl's loader `/lib/ld-musl-x86_64.so.1`, which links shared libraries from `/lib`, `dlopen` included. Since stage 27 the two tools agents call most after bash run as well: git 2.43 and Python 3.12 (with sqlite3, ctypes, asyncio and multiprocessing), on top of real shared memory (`mmap` with `MAP_SHARED`). Since stage 28 `ls`, `cp`, `sort`, `date`, `df` and about ninety more are GNU coreutils 9.7, so their options work like on Linux, and programs with an event loop get `eventfd`. Since stage 29 the clock follows the host: with `ferrox.ntp=` on the kernel command line it is set over NTP at boot to well under a second and kept there by `ntpd`, and under KVM the kernel reads the host time from kvmclock. Since stage 30 the kernel keeps an audit log that nobody inside the VM can turn off: every program started, every file changed and every network connection, one JSON line each with who did it and the result, readable in `/proc/audit` and streamed out of the VM on a second serial port as it happens. Since stage 31 TLS works beyond curl: Python has `ssl` on OpenSSL 3.5, git clones over https, `pip` installs pure-Python packages from an https index, and the `openssl` command makes keys and certificates. Since stage 32 the root file system can be a disk image, so what an agent installs or changes in `/` is still there after a reboot, and root can `mount` and `umount` tmpfs, bind mounts, read-only remounts and more disks (`vda`, `vdb`, … like Linux). Since stage 33 a program that asks for more memory than there is no longer crashes: like Linux, the kernel kills the process using the most memory (`oom_score_adj` moves it up or down the list) and logs it, and `ulimit` limits on address space, open files, file size, CPU time and processes are enforced. Since stage 34 the Linux system calls that event loops, file watchers and multi-process programs expect are there too: `timerfd`, `signalfd`, `inotify`, `memfd_create`, `waitid`, `preadv`/`pwritev`, `copy_file_range`, `close_range`, and System V shared memory, semaphores and message queues (`ipcs` and `ipcrm` work). Since stage 35 it speaks IPv6 as well: eth0 gets a link-local address and a global one from the router's advertisement (SLAAC), neighbor discovery finds other machines, `ping6` works, and TCP and UDP run over `AF_INET6` sockets, with a socket on `::` also taking IPv4 clients unless `IPV6_V6ONLY` is set (`ip -6 addr` and `/proc/net/tcp6` show it all). Since stage 36 there are `/sys` and `/dev/rtc0` too: CPUs, network cards, disks and the clock chip can be read from `/sys` like on Linux (`/sys/class/net/eth0/address`, `/sys/devices/system/cpu/online`), and `hwclock` reads and sets the clock chip. Since stage 37 the screen shows Korean, Japanese, Chinese and other scripts: the console reads UTF-8, draws them with GNU Unifont, and gives Hangul and CJK characters two columns, counted the same way as musl's `wcwidth`, so bash keeps the cursor in place (`cat /usr/share/ferrox/hello-unicode.txt`). Since stage 38 a job can be locked inside a policy file that the kernel enforces and nobody can take off, not even root: which paths it may read and write, which programs it may run and which hosts and ports it may reach (names like `*.github.com` are learned from the DNS answers it gets). `sandbox -f agent -- bash` starts an agent session that way; inside it `sudo` cannot make root and every refusal lands in the audit log. The web servers now run as `www-data`, each inside its own policy. Since stage 39 there are two editions. The core image holds only BusyBox, the Ferrox tools and the musl loader: its root file system is 2.53 MB, and kernel plus root file system come to 2.12 MB compressed, about a ninth of Tiny Core's 19.5 MiB Core ISO. The full image keeps everything above (18.37 MB compressed, still under the 24.7 MiB CorePure64). On the core image the big programs (Python with pip, git, curl, OpenSSL, bash, nano, Lua, pigz) install as signed packages with `pkg install python`. Since stage 40 the kernel heap starts at 4 MiB and grows only as needed, and files from the initrd are read where the bootloader put them instead of being copied, so the core image boots in 48 MB of RAM and the full image in 128 MB, with about 5.5 MB in use when the first program starts (193.7 MiB before). Since stage 41 syslogd, klogd and crond start at boot (logs go to /var/log/messages, `crontab -e` works), and the full image carries the IANA time zone database, so `TZ=Asia/Seoul date` and Python's `zoneinfo` work; `ferrox.tz=` on the kernel command line sets the zone. Since stage 42 there are release files to download: the kernel unpacks an xz-compressed initrd itself, keeps only a Hangul and Latin font inside (the full image loads the complete font from its initrd), and the release kernel is 1.50 MB. The core edition for a microVM is two files, kernel and initrd, 2.57 MB together, and a core ISO that boots with BIOS or UEFI is 3.61 MB (`python3 tools/mkdist.py`). The whole kernel is about 30,000 lines, small enough for one person to read.

```text
$ git clone https://github.com/bgm5768/ferrox && cd ferrox
$ cargo run          # builds the OS and boots it in QEMU with 4 CPUs
```

<p align="center">
  <img src="screenshots/21-stage20-sudo.png" alt="Ferrox: logging in as user, then sudo id, sudo tty and su - in bash" width="88%">
  <br>
  <sub>Log in as <code>user</code>, then <code>sudo</code> and <code>su -</code> become root, as on Linux. bash, sudo and BusyBox run unmodified on Ferrox's own kernel, sudo inside a pseudo-terminal.</sub>
</p>

## Why Ferrox

| | |
|---|---|
| 🦀 **Memory-safe kernel** | Written in Rust, so whole classes of C kernel bugs (buffer overflows, use-after-free) are ruled out by the language. `unsafe` stays where the hardware is touched. |
| 🛡️ **Hardened by default** | W^X is enforced: a program cannot map memory that is both writable and executable (Linux allows that by default). Plus ASLR for stack, heap and mmap, NX, SMEP and UMIP. |
| 🧱 **A fence around every job** | Since stage 38 a policy file decides what a process tree may read, write, run and connect to, and the kernel enforces it: symbolic and hard links, `argv[0]` tricks, setuid, the dynamic loader and JIT memory cannot get around it, and it cannot be removed. Services run as `www-data` inside their own policies. |
| 🐧 **Runs Linux programs unchanged** | About 180 Linux x86_64 system calls. Statically and dynamically linked musl programs run as they are: GNU bash 5.3, sudo, nano, mandoc, dropbear, curl and BusyBox with about 400 commands, plus Lua 5.4 and pigz on 4 threads with output identical to Linux. A real tty and pseudo-terminals, AF_UNIX sockets, setuid, file permissions and owners, `/proc` and `/dev` make `vi`, `top`, `ps` and friends feel at home. |
| 🔏 **Signed packages** | The `pkg` package manager accepts only repositories signed with Ed25519 keys the system trusts. Every package is pinned by SHA-256, old indexes are refused (rollback protection), and keys can be rotated. |
| 💾 **Your files stay** | `/disk` is a real on-disk file system. What you write there is still there after a reboot, with no backup lists to maintain. |
| 🔁 **Services that come back** | The service manager `svd` starts your servers at boot, restarts them if they crash (1, 2, 4 … 30 s backoff) and keeps their logs in `/var/log`. Control it with `svc`. |
| ⚡ **Built for many cores** | SMP with per-CPU run queues and work stealing, per-connection TCP locks, and virtio-net with one receive queue and MSI-X interrupt per CPU. A built-in lock-order checker reports 0 violations under load. |
| ↩️ **Undo the last command** | The kernel records what every command changes in files. `undo` brings back a deleted folder or an overwritten file, and `undo redo` repeats it (stage 50), also after a reboot or a power cut (stage 55). |
| 🔑 **Your keys stay outside** | The VM only ever holds stand-in tokens. A proxy on your computer adds the real API key, and only to the requests you allowed (stage 52). |
| ✅ **Tested at every step** | 882 automated tests boot the system and check everything from shell commands and key presses to packages, networking and threads, on BIOS, UEFI and PVH, with 4 CPUs and 1 CPU, and in a QEMU microvm. |

## At a glance

| | |
|---|---|
| Kernel | about 30,000 lines of Rust |
| Two editions | core: root file system 2.58 MB, 3.28 MB to download (kernel + xz initrd), ISO 4.33 MB; full: 42.80 MB, xz initrd 17.51 MB, ISO 20.88 MB ([how they compare with Tiny Core](docs/stages/stage-39.md), [stage 53](docs/stages/stage-53.md)) |
| Memory | runs in 256 MB |
| Programs included | bash, sudo, nano, man (mandoc), ssh, scp and sftp (dropbear), curl, OpenSSL, git, Python 3.12 with pip, GNU coreutils, BusyBox (about 400 commands), 25 native Rust tools, 30 C programs, Lua, pigz |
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
MYOS_PROFILE=core cargo run  # the small core edition (Windows: set MYOS_PROFILE=core)
python3 tools/size_report.py # what each edition holds and how big it is
```

On the core edition, big programs come as signed packages. Make a signing key once, build, then serve the ports:

```sh
python3 tools/pkgtool.py keygen me     # keys/me.pub goes into the image at the next build
cargo build
python3 tools/pkgtool.py ports         # Python, git, curl, OpenSSL, bash, nano, Lua, pigz -> repo-ports/
python3 tools/pkgtool.py serve repo-ports
MYOS_PROFILE=core cargo run           # in another terminal; inside: pkg update; pkg install python git
```

### Things to try

```text
ferrox login: root        password ferrox (or user / user)
sudo id                   as user: run one command as root
nano notes.txt            Ctrl+O saves, Ctrl+X quits
man bash                  manual pages, q to quit (man ferrox too)
ls -al /etc               the usual Linux commands (BusyBox)
vi hello.txt              i to type, Esc, then :wq to save
top                       live process list, q to quit
history                   Up arrow, Tab, Ctrl+Z, jobs and fg work too
ping -c 3 10.0.2.2        the host, through Ferrox's own TCP/IP
svc                       services started at boot (web, www, ssh, https)
lua /home/hello.lua       Lua 5.4, unmodified
cthread                   25 checks of Linux threads
echo hi > /disk/note.txt  still there after a reboot
lockstat                  Ferrox's lock and CPU statistics
poweroff                  power off
```

While it runs, open <http://127.0.0.1:5581/> (epoll web server) and <http://127.0.0.1:5582/> (BusyBox httpd) on your computer, or log in from a terminal with `ssh -p 5522 user@127.0.0.1` (password `user`; the OpenSSH client that comes with Windows 10 and 11 works too). <https://127.0.0.1:5543/> serves the same pages over HTTPS with a self-signed certificate.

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
    rust["Ferrox tools in Rust<br/>fsh · pkg · svd · svc"]
    linux["Static Linux programs<br/>bash · sudo · nano · man · BusyBox · Lua · pigz · your C code"]
  end
  subgraph kernel["Ferrox kernel (Rust)"]
    abi["Ferrox system calls · Linux x86_64 system calls"]
    core["Processes and threads · per-CPU scheduler · virtual memory (W^X, ASLR)"]
    io["VFS · MyFS v2 on /disk · /proc · tty and pty · TCP/IP · AF_UNIX · signals · epoll"]
    drv["virtio-net · e1000 · ATA · keyboard · framebuffer · APIC and MSI-X"]
  end
  rust --> abi
  linux --> abi
  abi --> core --> io --> drv
```

## Honest limits

Ferrox is a learning and hobby project, not a Linux replacement yet.

- **Tested in QEMU only.** USB boot on a real PC is documented but has not been checked on real hardware.
- **Text console only.** No graphics or mouse yet. Korean and other scripts show on the screen (stage 37), but there is no input method to type them on the keyboard yet.
- **Dynamic linking is musl only.** Programs built against glibc (most Linux distributions) do not run yet, and there is no IPv6 yet.
- **Part BusyBox.** bash, nano, man, sudo, git, Python and GNU coreutils (`ls`, `cp`, `sort` ...) are the real ones, but `grep`, `sed`, `awk`, `find`, `tar` and the shell `/bin/sh` are still BusyBox's, so some rarer GNU options are missing there.
- **A power cut can lose the last second.** The journal (stage 55) keeps names and folders on `/disk` whole and the undo history survives, but file contents written in about the last second and not synced can be missing. A file on `/disk` can hold up to 4 GiB.
- **One screen, public passwords.** You log in on the QEMU screen or over SSH (no second terminal yet), the default passwords are public (SSH is forwarded to 127.0.0.1 only), the HTTPS certificate is self-signed, and ssh and the clock service still run as root (the web services run as `www-data` since stage 38).
- **Page faults still take the big kernel lock,** so fork-heavy servers do not scale with CPUs yet.
- Benchmarks were measured in QEMU without KVM. Real hardware will differ.

Next on the [roadmap](docs/ROADMAP.md): trying a real Alpine `apk`, booting Tiny Core's own packages, a side-by-side race with Tiny Core under KVM, and performance.

## Built in 51 stages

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
| 19 | [`e1177a9`](https://github.com/bgm5768/ferrox/tree/e1177a91da892aaabf7a9913ff4a3ea95ab20040) | Linux userland: BusyBox commands, ash shell, tty, permissions, links, `/proc` | [stage 19](docs/stages/stage-19.md) |
| 20 | [`8a60121`](https://github.com/bgm5768/ferrox/tree/8a60121784d324b3f3427e9dc6722949d39e76fa) | Login, root, setuid, `su`, `sudo`, real bash, nano, `man`, pseudo-terminals, AF_UNIX sockets | [stage 20](docs/stages/stage-20.md) |
| 21 | [`a408edf`](https://github.com/bgm5768/ferrox/tree/a408edf2c2fc985c410b686e8852ad02d93f3063) | SSH server and client (dropbear), scp and SFTP, HTTPS server on mbedTLS, curl with the Mozilla root certificates | [stage 21](docs/stages/stage-21.md) |
| 22 | [`93e5368`](https://github.com/bgm5768/ferrox/tree/93e53687557288d0bbe00f8512d0738841f7ae65) | Booting with no firmware or bootloader (PVH, QEMU microvm), boot time and memory measured by the kernel | [stage 22](docs/stages/stage-22.md) |
| 23 | [`e284cbd`](https://github.com/bgm5768/ferrox/tree/e284cbd8488f97930baa220a0d5b01e6ab3e52a8) | Firecracker-style microVM: virtio-mmio networking, CPUs from the MP table without ACPI, no RTC needed, serial console login, `ip=` and `ferrox.time=` on the command line | [stage 23](docs/stages/stage-23.md) |
| 24 | [`e545181`](https://github.com/bgm5768/ferrox/tree/e5451818a6423678dfa91ac236328a3f838a3a60) | virtio-blk disks over PCI and virtio-mmio, so a microVM keeps files on `/disk`; one disk layer for ATA and virtio-blk; `poweroff` ends a VM without ACPI | [stage 24](docs/stages/stage-24.md) |
| 25 | [`dc16751`](https://github.com/bgm5768/ferrox/tree/dc16751e47efbee3bb86886ffba03d6e081db527) | Boots on machines with no PIT and no PIC (like Cloud Hypervisor): timer from the local APIC, device interrupts through the I/O APIC, TSC measured without the PIT; `poweroff` through the ACPI FADT | [stage 25](docs/stages/stage-25.md) |
| 26 | [`f987b64`](https://github.com/bgm5768/ferrox/tree/f987b641cda7d357606e657b85c704a68a30907d) | Dynamic linking: the kernel loads musl's loader `/lib/ld-musl-x86_64.so.1` for programs that ask for it, shared libraries in `/lib`, `dlopen`, `ldd`, and `AT_SECURE` for setuid programs | [stage 26](docs/stages/stage-26.md) |
| 27 | [`f8ce86a`](https://github.com/bgm5768/ferrox/tree/f8ce86a1a40a43d4b6ae4bcf88b86eafa7d81f50) | git 2.43 and Python 3.12 (sqlite3, ctypes, asyncio, multiprocessing) run unchanged; real shared memory: `mmap` with `MAP_SHARED`, futexes shared between processes, `/dev/shm` | [stage 27](docs/stages/stage-27.md) |
| 28 | [`163d197`](https://github.com/bgm5768/ferrox/tree/163d1978f10295b5a46ceb67fc293d33eee12e0d) | GNU coreutils 9.7 (`ls`, `cp`, `sort`, `date`, `df` and about ninety more) as one program with a link per name; `eventfd` in the kernel; `/proc/self/mountinfo` | [stage 28](docs/stages/stage-28.md) |
| 29 | [`256b398`](https://github.com/bgm5768/ferrox/tree/256b398488e1af67c91516765bd1d1241c11dc35) | Clock synced to the host: `sntp` and `ntpd` at boot with `ferrox.ntp=`, `adjtimex` and `clock_adjtime`, a nanosecond clock, the kvmclock wall clock under KVM | [stage 29](docs/stages/stage-29.md) |
| 30 | [`cf9f88e`](https://github.com/bgm5768/ferrox/tree/cf9f88e0d489f35e4cd6dc7eff44cbe982c7af56) | Kernel audit log: every program started, file changed and network connection as one JSON line, in `/proc/audit` and out of the VM on a second serial port, with no way to turn it off | [stage 30](docs/stages/stage-30.md) |
| 31 | [`79795b3`](https://github.com/bgm5768/ferrox/tree/79795b3a83e1c22f5d3886651544615aee4c2dd0) | TLS for Python, git and pip: OpenSSL 3.5 inside Python (`ssl`, https in `urllib`), git clones over https, pip 24.0, and the `openssl` command | [stage 31](docs/stages/stage-31.md) |
| 32 | [`c1f005a`](https://github.com/bgm5768/ferrox/tree/c1f005a0bfce84ae7da7ea6c153b6c658f00b470) | The root file system on a disk (`root=/dev/vda`, no initrd, changes survive a reboot), `mount`/`umount` (tmpfs, bind, read-only remount, more disks named `vda`, `vdb`, …), a larger block cache with read-ahead | [stage 32](docs/stages/stage-32.md) |
| 33 | [`d1e89ef`](https://github.com/bgm5768/ferrox/tree/d1e89ef94dbbd2872c935e0c040cd4474efa6f7a) | Running out of memory and resource limits: an OOM killer that ends the process using the most memory (`oom_score_adj`, logged in `dmesg` and the audit log), `setrlimit`/`prlimit64` limits on address space, open files, file size, CPU time and processes, `/proc/<pid>/limits` | [stage 33](docs/stages/stage-33.md) |
| 34 | [`3e58f09`](https://github.com/bgm5768/ferrox/tree/3e58f09147cfac4c021902d58e770bdaffa8324b) | Linux system calls for event loops and multi-process programs: `timerfd`, `signalfd`, `inotify`, `memfd_create`, `waitid`, `preadv`/`pwritev`, `copy_file_range`, `close_range`, and System V shared memory, semaphores and message queues (`ipcs`, `/proc/sysvipc`) | [stage 34](docs/stages/stage-34.md) |
| 35 | [`0fc908c`](https://github.com/bgm5768/ferrox/tree/0fc908cc3155ad3992847b8e6b586f7b0e7e364b) | IPv6: link-local and SLAAC addresses, neighbor discovery, `ping6`, `AF_INET6` TCP and UDP sockets with dual stack and `IPV6_V6ONLY`, `/proc/net/if_inet6` and `ip -6` | [stage 35](docs/stages/stage-35.md) |
| 36 | [`b963c93`](https://github.com/bgm5768/ferrox/tree/b963c93856ae92bfd8165abd4bca0a62aa06f4b9) | `/sys` (CPUs, network cards and statistics, disks, clock chip), `/dev/rtc0` and `hwclock` | [stage 36](docs/stages/stage-36.md) |
| 37 | [`83741c3`](https://github.com/bgm5768/ferrox/tree/83741c320a47a412172ccaecf31dd31f5a675afb) | Korean on the screen: UTF-8 console, GNU Unifont (about 60,000 glyphs), wide characters in two columns counted like musl's `wcwidth`, `/proc/console`, `iutf8` | [stage 37](docs/stages/stage-37.md) |
| 38 | [`4dd65a9`](https://github.com/bgm5768/ferrox/tree/4dd65a916140f488dc901e20b36a45589a8c79ae) | Per-process permissions: one policy file per session decides readable and writable paths, runnable programs, reachable hosts and ports; enforced by the kernel, cannot be removed even by root; `sandbox`, web servers run as `www-data` | [stage 38](docs/stages/stage-38.md) |
| 39 | [`69d7496`](https://github.com/bgm5768/ferrox/tree/69d749688b0fb99a848c42859df137b00fce841c) | Two editions: a core image (BusyBox and the Ferrox tools, root file system 2.53 MB) and the full image; the big programs as signed `pkg` packages for the core image; test programs only in the test image; `tools/size_report.py` | [stage 39](docs/stages/stage-39.md) |
| 40 | [`cba54eb`](https://github.com/bgm5768/ferrox/tree/cba54eb593b0d0e395efc271d9e45b9eea365bac) | Memory: the kernel heap grows as needed, large blocks give their memory back, initrd files are read in place, `/tmp` is limited to half the RAM; boots in 48 MB (core) and 128 MB (full) | [stage 40](docs/stages/stage-40.md) |
| 41 | [`7b7c324`](https://github.com/bgm5768/ferrox/tree/7b7c3241c2fb3bbddd2955c37ed9f2adced2f7ed) | Linux basics: syslogd, klogd and crond at boot (`/var/log/messages`, crontab), the IANA time zone database (`/usr/share/zoneinfo`), `ferrox.tz=` on the kernel command line | [stage 41](docs/stages/stage-41.md) |
| 42 | [`eced62f`](https://github.com/bgm5768/ferrox/tree/eced62fbed980110bbc297a1f66f705892fe5003) | Release files: an xz initrd the kernel unpacks, a 1.50 MB release kernel (only Hangul and Latin glyphs inside, the complete font in the full image's initrd), a kernel + initrd pair for microVMs (core 2.57 MB) and an ISO that boots with BIOS and UEFI (core 3.61 MB), `tools/mkdist.py` | [stage 42](docs/stages/stage-42.md) |
| 43 | [`d6440d7`](https://github.com/bgm5768/ferrox/tree/d6440d7769a9366a9b17e29abc2e92158d16a97d) | `chroot`, whole-file locks (`flock`), and the system calls Alpine's `apk` makes; the kernel remembers real paths. Not yet tried with a real `apk` | [stage 43](docs/stages/stage-43.md) |
| 44 | [`970010b`](https://github.com/bgm5768/ferrox/tree/970010b5a2ea53d317f17620cb8ac727689f4fc3) | Faster boot: self tests only on request, a shorter timer calibration, DHCP in the background, a faster xz decoder; the clock no longer falls behind during disk writes | [stage 44](docs/stages/stage-44.md) |
| 45 | [`ea0c7ea`](https://github.com/bgm5768/ferrox/tree/ea0c7ea65680e6010bcb32ca22568202a06d5fed) | Less duplication: one shared OpenSSL, libcurl and zlib; processes share the pages of the same library; full image 50.6 MB to 42.7 MB; running out of memory ends only the program that used it | [stage 45](docs/stages/stage-45.md) |
| 46 | [`4d8fddd`](https://github.com/bgm5768/ferrox/tree/4d8fdddd05c61eec617fb65aa951ea1cab9fc9d7) | Measuring Linux compatibility: 48 of 50 unmodified Ubuntu 24.04 programs give the same output as on Linux, a table of every system call ([SYSCALLS.md](docs/SYSCALLS.md)); fixes for threads in glibc programs, gdb, limits and permissions, big folders, 1,024 processes | [stage 46](docs/stages/stage-46.md) |
| 48 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | More of Linux: `seccomp`, mount and IPC namespaces, `ptrace` (strace, gdb), POSIX timers and message queues, `pidfd`, extended attributes | [stage 48](docs/stages/stage-48.md) |
| 50 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | Undo for the last command: the kernel records what each command changed in files, `undo` puts it back, `undo redo` does it again | [stage 50](docs/stages/stage-50.md) |
| 51 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | Run only signed programs: `off`, `log` or `enforce`, set for the whole VM or for one job (`sandbox -S`); unsigned machine code cannot run by any route | [stage 51](docs/stages/stage-51.md) |
| 52 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | Secrets stay on the host: a proxy on your computer puts the real API key into allowed requests, the VM only sees stand-in tokens | [stage 52](docs/stages/stage-52.md) |
| 53 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | Control the VM from the host over vsock: a Python SDK and the `ferrox` command run programs, copy files and undo, without a network | [stage 53](docs/stages/stage-53.md) |
| 54 | [`8069cab`](https://github.com/bgm5768/ferrox/tree/8069cabde5d1ef1dcf4b1b4f9c2ed06f149de859) | Faster disk writes: `/disk` collects file contents in memory and writes them out in large requests about a second later, IDE disks use DMA, and other programs keep running during a big write (a 4 MiB write went from 1.3 to about 22 MB/s); `fsync` and `O_SYNC` are honoured per file | [stage 54](docs/stages/stage-54.md) |
| 55 | [`314bc92`](https://github.com/bgm5768/ferrox/tree/314bc9204476e076c52c29cf418b79ff0233d550) | Files that survive a power cut: a journal makes every change of names and folders on `/disk` happen fully or not at all, and the undo history is kept on the disk, so `undo` still works after a reboot or a power cut; `undo list` marks the command that was cut off | [stage 55](docs/stages/stage-55.md) |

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
- **GNU bash 5.3 and GNU nano 9.3** (`c/ports/bin/`): GNU GPL version 3 or later. nano includes ncurses 6.5 (MIT/X11). Sources and how they are built are in `c/ports/`.
- **mandoc 1.14.6 and sudo 1.9.17p2** (`c/ports/bin/`): ISC License (parts BSD and zlib). mandoc includes zlib 1.3.1. See `c/ports/README.md`.
- **dropbear 2026.95, OpenSSH 10.2p1's sftp-server, mbedTLS 3.6.7 and curl 8.23.0** (`c/ports/bin/`): MIT-style (dropbear, curl), BSD (sftp-server) and Apache-2.0 (mbedTLS). The root certificate bundle is built from Mozilla's list (MPL 2.0). See `c/ports/README.md`.
- **Font** (`kernel/src/font.rs`): see `kernel/src/FONT-LICENSE.txt`.
- **Unifont** (`c/fonts/unifont.bin`, stage 37; the Hangul and Latin subset inside the kernel is `kernel/src/unifont-ko.bin`, stage 42): GNU Unifont 15.1.01 glyphs under the SIL Open Font License 1.1, see `c/fonts/UNIFONT-LICENSE.txt` (same as `kernel/src/UNIFONT-LICENSE.txt`). The character width table comes from musl (MIT), see `kernel/src/WCWIDTH-LICENSE.txt`.
