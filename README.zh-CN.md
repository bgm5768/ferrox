<p align="center">
  <img src="docs/assets/banner.svg" alt="Ferrox：用 Rust 编写的小巧、内存安全的服务器操作系统" width="100%">
</p>

<p align="center">
  <a href="README.md">English</a> ·
  <a href="README.ko.md">한국어</a> ·
  <a href="README.ja.md">日本語</a> ·
  <b>简体中文</b> ·
  <a href="README.es.md">Español</a>
</p>

<p align="center">
  <img alt="使用 Rust 编写" src="https://img.shields.io/badge/written%20in-Rust-b7410e?logo=rust&logoColor=white">
  <img alt="x86_64" src="https://img.shields.io/badge/arch-x86__64-555">
  <img alt="支持 UEFI 和 BIOS 启动" src="https://img.shields.io/badge/boot-UEFI%20%7C%20BIOS%20%7C%20PVH-2f6fb0">
  <img alt="882 项自动化测试" src="https://img.shields.io/badge/tests-882%20automated-2ea44f">
  <a href="LICENSE"><img alt="MIT 许可证" src="https://img.shields.io/badge/license-MIT-blue"></a>
  <img alt="状态：实验性" src="https://img.shields.io/badge/status-experimental-orange">
</p>

**Ferrox** 是一个用 Rust 从零编写的 x86_64 操作系统。它最初只是一个打印一行文字的引导程序，经过一个个阶段的积累，如今已是一个多核内核：可以不加修改地运行 Linux 程序、提供网页服务、自动重启崩溃的服务，并且只安装经过签名的软件包。从阶段 20 开始，开机会像 Linux 一样显示登录提示：有真正的 GNU bash、`sudo` 和 `su`、`nano`、`man`，BusyBox 的约 400 个常用命令（`ls -al`、`vi`、`top`、`grep`、`tar`、`ping` 等）也照常可用。从阶段 21 开始，还可以从自己的电脑用 `ssh` 登录、用 `scp` 和 `sftp` 传文件，并通过 HTTPS 提供网页；`curl` 用 OpenSSL 校验证书。从阶段 22 开始，虚拟机管理器还可以不经固件和引导程序直接启动内核（PVH，Firecracker 启动客户机的方式），内核会自己报告启动用时。从阶段 23 开始，它也能在 Firecracker 式 microVM 的少量设备上运行：virtio-mmio 网络、可以登录的串口控制台，以及从内核命令行获取的 IP 地址、时间和设备。从阶段 24 开始，`/disk` 也可以放在 virtio-blk 磁盘上，这是 Firecracker 提供的唯一一种磁盘。从阶段 25 开始，它也能在没有 PC 定时器芯片 (PIT) 和旧中断控制器 (PIC) 的机器上启动，例如 Cloud Hypervisor：使用 I/O APIC 和本地 APIC 定时器，并通过精简硬件 ACPI 关机。从阶段 26 开始，动态链接的程序也能运行：内核同时加载 musl 的加载器 `/lib/ld-musl-x86_64.so.1`，由它链接 `/lib` 中的共享库，也支持 `dlopen`。从阶段 27 开始，智能体在 bash 之后最常调用的 git 2.43 和 Python 3.12（含 sqlite3、ctypes、asyncio、multiprocessing）也能运行，底层是真正的共享内存（`mmap` 的 `MAP_SHARED`）。从阶段 28 开始，`ls`、`cp`、`sort`、`date`、`df` 等约 90 个命令换成了 GNU coreutils 9.7，选项与 Linux 相同；使用事件循环的程序也有了 `eventfd`。从阶段 29 开始，时钟跟随主机：在内核命令行加上 `ferrox.ntp=`，开机时就通过 NTP 校准到远小于一秒的误差，之后由 `ntpd` 保持；在 KVM 上，内核还会从 kvmclock 读取主机时间。从阶段 30 开始，内核会留下虚拟机内任何人都关不掉的审计记录：启动的每个程序、修改的每个文件和每个网络连接，连同操作者和结果，每条一行 JSON，可在 `/proc/audit` 读取，也会通过第二个串口实时送出虚拟机。从阶段 31 开始，TLS 不再只有 curl 能用：Python 有了基于 OpenSSL 3.5 的 `ssl`，git 能通过 https clone，`pip` 能从 https 软件包索引安装纯 Python 包，`openssl` 命令可以生成密钥和证书。从阶段 32 开始，根文件系统可以是一个磁盘镜像，代理在 `/` 里安装或修改的东西重启后依然存在；root 可以用 `mount`、`umount` 挂载 tmpfs、bind 挂载、只读重新挂载以及更多磁盘（和 Linux 一样叫 `vda`、`vdb`、…）。从阶段 33 开始，程序申请的内存超过实际容量时不会再直接崩溃：内核会像 Linux 一样结束占用内存最多的进程并记录下来（可用 `oom_score_adj` 调整顺序），并执行地址空间、打开文件数、文件大小、CPU 时间和进程数的 `ulimit` 限制。从阶段 34 开始，事件循环、文件监视和多进程程序需要的 Linux 系统调用也有了：`timerfd`、`signalfd`、`inotify`、`memfd_create`、`waitid`、`preadv`/`pwritev`、`copy_file_range`、`close_range`，以及 System V 共享内存、信号量和消息队列（`ipcs` 和 `ipcrm` 可用）。从阶段 35 开始也支持 IPv6：eth0 有链路本地地址，并根据路由器通告得到全局地址（SLAAC），邻居发现能找到其他机器，`ping6` 可用，TCP 和 UDP 可以走 `AF_INET6` 套接字；绑定在 `::` 上的套接字除非设置 `IPV6_V6ONLY`，也接受 IPv4 客户端（`ip -6 addr` 和 `/proc/net/tcp6` 可以看到）。阶段 36 开始也有 `/sys` 和 `/dev/rtc0`：可以像 Linux 一样从 `/sys` 读取 CPU、网卡、磁盘和时钟芯片（`/sys/class/net/eth0/address`、`/sys/devices/system/cpu/online`），`hwclock` 可以读写时钟芯片。阶段 37 开始屏幕也能显示韩文、日文和中文：控制台读取 UTF-8，用 GNU Unifont 绘制，宽字符按与 musl `wcwidth` 相同的方式占两列，所以 bash 的光标不会错位（`cat /usr/share/ferrox/hello-unicode.txt`）。阶段 38 开始，可以把一项工作关进一个策略文件：规定它能读写哪些路径、能运行哪些程序、能连接哪些主机和端口，由内核执行，连 root 也去不掉（`*.github.com` 这样的名字，从它收到的 DNS 应答中学到地址）。`sandbox -f agent -- bash` 就这样开启一个智能体会话，在里面 `sudo` 也拿不到 root，每一次拒绝都写进审计日志。Web 服务器现在以 `www-data` 身份运行，各自在自己的策略里。阶段 39 开始有两种镜像。核心版只包含 BusyBox、Ferrox 工具和 musl 加载器，根文件系统 2.53 MB，连同内核压缩后 2.12 MB，约为 Tiny Core 的 Core ISO（19.5 MiB）的九分之一。完整版包含以上全部内容，压缩后 18.37 MB，仍小于 CorePure64（24.7 MiB）。在核心版上，大型程序（Python 与 pip、git、curl、OpenSSL、bash、nano、Lua、pigz）用 `pkg install python` 这样的签名软件包安装。阶段 40 开始，内核堆从 4 MiB 起步，只在需要时增长，initrd 里的文件不再复制，而是直接在引导程序放置的位置读取，因此核心版在 48 MB 内存、完整版在 128 MB 内存中就能启动，启动第一个程序时只用约 5.5 MB 内存（以前是 193.7 MiB）。阶段 41 开始，启动时会运行 syslogd、klogd 和 crond，日志写入 /var/log/messages，`crontab -e` 可用；完整版带有 IANA 时区数据，所以 `TZ=Asia/Seoul date` 和 Python 的 `zoneinfo` 都能用，内核命令行的 `ferrox.tz=` 可以设定时区。阶段 42 开始有了可下载的发布文件：内核会自己解压用 xz 压缩的 initrd，内核里的字体只保留韩文和拉丁字母（完整版从 initrd 读取完整字体），release 内核为 1.50 MB。给 microVM 用的核心版是内核和 initrd 两个文件，合计 2.57 MB；能用 BIOS 和 UEFI 启动的核心版 ISO 为 3.61 MB（`python3 tools/mkdist.py`）。整个内核约 3.0 万行，一个人就能读完。

```text
$ git clone https://github.com/bgm5768/ferrox && cd ferrox
$ cargo run          # 构建系统并在 QEMU 中以 4 个 CPU 启动
```

<p align="center">
  <img src="screenshots/21-stage20-sudo.png" alt="Ferrox：以 user 登录后在 bash 中运行 sudo id、sudo tty 和 su -" width="88%">
  <br>
  <sub>开机直接进入 root 的 shell：<code>ls -al</code>、<code>uname -a</code> 和 <code>history</code> 的用法与 Linux 相同，未经修改的 BusyBox 运行在 Ferrox 自己的内核上。</sub>
</p>

## 为什么选择 Ferrox

| | |
|---|---|
| 🦀 **内存安全的内核** | 内核本身用 Rust 编写，缓冲区溢出、释放后使用等 C 内核常见漏洞由语言本身挡住。`unsafe` 只出现在直接操作硬件的地方。 |
| 🛡️ **默认加固** | 强制 W^X：程序不能映射同时可写又可执行的内存（Linux 默认允许）。另外还启用了栈、堆和 mmap 的 ASLR、NX、SMEP 和 UMIP。 |
| 🧱 **每项工作都有围栏** | 阶段 38 开始，一个策略文件决定一组进程能读、写、运行和连接什么，由内核执行：符号链接和硬链接、篡改 `argv[0]`、setuid、动态加载器和 JIT 内存都绕不过去，也去不掉。服务以 `www-data` 身份在各自的策略里运行。 |
| 🐧 **直接运行 Linux 程序** | 支持约 180 个 Linux x86_64 系统调用。用 musl 静态或动态链接的程序无需修改即可运行：包含约 400 个命令的 BusyBox 是默认的用户空间，另外还有 Lua 5.4 和 4 线程运行的 pigz（输出与 Linux 完全一致）。真正的 tty（termios、作业控制）、文件属主和权限、符号链接、`/proc` 和 `/dev`，让 `vi`、`top`、`ps` 等命令用起来和 Linux 一样。 |
| 🔏 **签名软件包** | 包管理器 `pkg` 只接受由系统信任的 Ed25519 密钥签名的软件源。每个软件包都用 SHA-256 校验，拒绝回滚到旧索引，并支持更换密钥。 |
| 💾 **文件不会丢** | `/disk` 是真正的磁盘文件系统。写在那里的文件重启后依然存在，无需维护备份清单。 |
| 🔁 **崩溃后自动恢复的服务** | 服务管理器 `svd` 在启动时拉起服务器，崩溃后按 1、2、4 … 30 秒的间隔重启，并把日志保存在 `/var/log`。用 `svc` 命令管理。 |
| ⚡ **为多核而设计** | 每个 CPU 独立的运行队列和工作窃取、按 TCP 连接划分的锁，以及为每个 CPU 分配接收队列和 MSI-X 中断的 virtio-net。内置的锁顺序检查器在负载下报告 0 次违规。 |
| ↩️ **撤销上一条命令** | 内核记录每条命令对文件的改动。`undo` 可以找回删除的文件夹或被覆盖的文件，`undo redo` 可以重做（阶段 50）。重启或断电之后也可以（阶段 55）。 |
| 🔑 **密钥留在虚拟机之外** | 虚拟机里只有替代令牌。真正的 API 密钥由你电脑上的代理加入，而且只加到你允许的请求里（阶段 52）。 |
| ✅ **每个阶段都有自动化测试** | 882 项自动化测试会真正启动系统，从 shell 命令和按键到软件包、网络和线程逐一检查，覆盖 BIOS、UEFI 和 PVH、4 个 CPU 和 1 个 CPU，以及 QEMU microvm。 |

## 一览

| | |
|---|---|
| 内核 | 约 3.0 万行 Rust |
| 两种版本 | 核心版：根文件系统 2.58 MB，下载文件（内核 + xz 压缩的 initrd）3.28 MB，ISO 4.33 MB；完整版：42.80 MB，xz 压缩的 initrd 17.51 MB，ISO 20.88 MB（[与 Tiny Core 的比较](docs/stages/stage-39.md)，[阶段 53](docs/stages/stage-53.md)） |
| 内存 | 256 MB 即可运行 |
| 自带程序 | bash、sudo、nano、man（mandoc）、OpenSSL、git、Python 3.12 及 pip、GNU coreutils、BusyBox（约 400 个命令）、25 个 Rust 原生工具、30 个 C 程序、Lua、pigz |
| 网络 | 自研 TCP/IP 协议栈，virtio-net（多队列）和 e1000 驱动 |
| Web 服务器 | 4 个 CPU 上约每秒 9,200 个请求（无 KVM 的 QEMU、tap 网络、32 个并发连接） |

## 快速开始

只需要 **Rust**（通过 [rustup](https://rustup.rs) 安装）和 **QEMU**。具体的 nightly 版本已在 `rust-toolchain.toml` 中固定，首次构建时会自动安装。

<details open>
<summary><b>Windows</b></summary>

1. 用 [rustup.rs](https://rustup.rs) 的 `rustup-init.exe` 安装 Rust，并安装 [Git for Windows](https://git-scm.com/download/win)。
2. 用 [qemu.org/download](https://www.qemu.org/download/#windows) 上链接的 Windows 安装程序安装 QEMU，UEFI 固件会一起装好。
3. 把 `C:\Program Files\qemu` 加入 `PATH`，或者告诉 Ferrox QEMU 的位置：
   ```bat
   set QEMU=C:\Program Files\qemu\qemu-system-x86_64.exe
   ```
4. 在终端中：
   ```bat
   git clone https://github.com/bgm5768/ferrox
   cd ferrox
   cargo run
   ```

在 Windows 上直接构建是新加入的方式，还没有在真实的 Windows 电脑上测试过。如果遇到问题，欢迎[提交 Issue](https://github.com/bgm5768/ferrox/issues)。
</details>

<details>
<summary><b>macOS</b></summary>

```sh
brew install qemu          # 已包含 UEFI 固件
git clone https://github.com/bgm5768/ferrox && cd ferrox
cargo run
```
Apple 芯片的 Mac 也可以运行，QEMU 会模拟 x86_64，速度稍慢。
</details>

<details>
<summary><b>Linux</b></summary>

```sh
sudo apt install qemu-system-x86 ovmf        # Ubuntu、Debian
sudo dnf install qemu-system-x86 edk2-ovmf   # Fedora
sudo pacman -S qemu-full edk2-ovmf           # Arch
git clone https://github.com/bgm5768/ferrox && cd ferrox
cargo run
```
</details>

其他启动方式：

```sh
cargo run -- bios            # 传统 BIOS 启动（不需要 UEFI 固件）
MYOS_SMP=1 cargo run         # 用 1 个 CPU 代替 4 个
cargo run -- images          # 显示磁盘镜像路径（写入 U 盘时使用）
MYOS_PROFILE=core cargo run  # 启动小巧的核心版（Windows：set MYOS_PROFILE=core）
python3 tools/size_report.py # 每个版本包含什么、有多大
```

在核心版上，大型程序以签名软件包的形式获取。先生成一次签名密钥并构建，然后提供软件包：

```sh
python3 tools/pkgtool.py keygen me     # 下次构建时 keys/me.pub 会放进镜像
cargo build
python3 tools/pkgtool.py ports         # Python, git, curl, OpenSSL, bash, nano, Lua, pigz -> repo-ports/
python3 tools/pkgtool.py serve repo-ports
MYOS_PROFILE=core cargo run           # 在另一个终端；在系统里：pkg update; pkg install python git
```

### 先试试这些

```text
ferrox login: root        密码 ferrox（或 user / user）
sudo id                   以 user 身份：用 root 运行一条命令
nano notes.txt            Ctrl+O 保存，Ctrl+X 退出
man bash                  手册页，q 退出（还有 man ferrox）
ls -al /etc               常用的 Linux 命令（BusyBox）
vi hello.txt              按 i 输入，Esc，:wq 保存
top                       进程列表，按 q 退出
history                   上箭头、Tab、Ctrl+Z、jobs、fg 也都能用
ping -c 3 10.0.2.2        经由 Ferrox 自己的 TCP/IP 到主机
svc                       开机启动的服务（web、www、ssh、https）
lua /home/hello.lua       未经修改的 Lua 5.4
cthread                   25 项 Linux 线程测试
echo hi > /disk/note.txt  重启后依然存在
lockstat                  Ferrox 的锁和 CPU 统计
poweroff                  关机
```

运行期间，在你的电脑上打开 <http://127.0.0.1:5581/>（epoll Web 服务器）和 <http://127.0.0.1:5582/>（BusyBox httpd）。也可以在终端里用 `ssh -p 5522 user@127.0.0.1`（密码 `user`）登录，Windows 10 和 11 自带的 OpenSSH 客户端也可以。<https://127.0.0.1:5543/> 用自签名证书通过 HTTPS 提供同样的页面。

<details>
<summary><b>试用签名包管理器</b></summary>

先生成一次自己的签名密钥，重新构建让镜像信任它，然后启动示例软件源（在 Windows 上用 `py` 代替 `python3`）：

```sh
python3 tools/pkgtool.py keygen mykey     # 私钥保存在项目文件夹之外
cargo build                               # 把 keys/mykey.pub 打进镜像
python3 tools/pkgtool.py all              # 构建示例软件包、生成索引并签名
python3 tools/pkgtool.py serve repo       # 在 127.0.0.1:8080 提供服务
```

在另一个终端运行 `cargo run`，然后在 Ferrox 中：

```text
pkg update                signature ok: signed by mykey
pkg install motd          安装 motd 及其依赖
motd
```
</details>

## 截图

<table>
  <tr>
    <td><img src="screenshots/12-stage11-linux-c-programs.png" alt="未经修改运行的 C 程序和 Lua"></td>
    <td><img src="screenshots/10-stage10-signatures.png" alt="拒绝未签名或伪造的软件源"></td>
  </tr>
  <tr>
    <td align="center"><sub>为 Linux 编译的 C 程序和 Lua 原样运行</sub></td>
    <td align="center"><sub>拒绝未签名或伪造的软件源</sub></td>
  </tr>
  <tr>
    <td><img src="screenshots/19-stage18-virtio-net.png" alt="virtio-net 把收到的数据包分配到 4 个 CPU"></td>
    <td><img src="screenshots/01-uefi-shell.png" alt="UEFI 启动日志、进程、ping 和磁盘"></td>
  </tr>
  <tr>
    <td align="center"><sub>virtio-net 把收到的数据包分配到 4 个 CPU</sub></td>
    <td align="center"><sub>UEFI 启动、进程、ping，以及重启后仍保留的磁盘</sub></td>
  </tr>
</table>

## 整体结构

```mermaid
flowchart TB
  subgraph user["用户空间（Ring 3）"]
    rust["Rust 编写的 Ferrox 工具<br/>fsh · pkg · svd · svc"]
    linux["Linux 程序（musl，静态和动态链接）<br/>bash · sudo · nano · man · BusyBox · Lua · pigz · 你的 C 代码"]
  end
  subgraph kernel["Ferrox 内核（Rust）"]
    abi["Ferrox 系统调用 · Linux x86_64 系统调用"]
    core["进程与线程 · 每 CPU 调度器 · 虚拟内存（W^X、ASLR）"]
    io["VFS · /disk 上的 MyFS v2 · /proc · tty 与 pty · TCP/IP · AF_UNIX · 信号 · epoll"]
    drv["virtio-net · e1000 · ATA · 键盘 · 帧缓冲 · APIC 与 MSI-X"]
  end
  rust --> abi
  linux --> abi
  abi --> core --> io --> drv
```

## 坦诚的局限

Ferrox 是一个边学边做的业余项目，目前还不能替代 Linux。

- **只在 QEMU 中测试过。** 文档里写了如何从 U 盘在真实电脑上启动，但还没有在真实硬件上验证。
- **只有文本界面。** 还没有图形界面和鼠标。韩文等文字已经能在屏幕上显示（阶段 37），但还没有用键盘输入它们的输入法。
- **动态链接只支持 musl。** 用 glibc 编译的程序（大多数 Linux 发行版）还不能运行，也还没有 IPv6。
- **部分仍是 BusyBox。** bash、nano、man、sudo、git、Python 和 GNU coreutils（`ls`、`cp`、`sort` ……）是真正的程序，但 `grep`、`sed`、`awk`、`find`、`tar` 和 shell `/bin/sh` 仍是 BusyBox 版本，GNU 的一些少见选项可能没有。
- **突然断电可能丢失最后约一秒的内容。** 日志（journal，阶段 55）让 `/disk` 的文件名和目录保持完整，撤销记录也会保留，但最后约一秒内未同步的文件内容可能丢失。`/disk` 上单个文件最大 4 GiB。
- **只有一个屏幕，默认密码是公开的。** 可以从 QEMU 窗口或通过 SSH 登录（还没有第二个终端），默认密码是公开的（SSH 只对 127.0.0.1 开放），HTTPS 证书是自签名的，ssh 和时钟服务仍以 root 运行（Web 服务从阶段 38 起以 `www-data` 运行）。
- **缺页异常仍在大内核锁下处理，** 所以大量 fork 的服务器增加 CPU 后提升不大。
- 性能数据是在无 KVM 的 QEMU 中测得的，真实硬件上会有所不同。

[路线图](docs/ROADMAP.md) 的下一步：用真正的 Alpine `apk` 试一试，直接启动 Tiny Core 的软件包，在 KVM 上与 Tiny Core 并排比较，以及性能。

## 分 51 个阶段构建

每个阶段对应一次提交，可以看到一个操作系统如何从零长大。点击提交即可查看当时的完整源码（也可以用 `git checkout <提交>`）。每个阶段的详细说明在 [docs/stages](docs/stages/README.md)（韩语）。

| 阶段 | 提交 | 新增内容 | 说明 |
|---|---|---|---|
| 1 | [`070d605`](https://github.com/bgm5768/ferrox/tree/070d605558494e8026294f48614b875746fe04f0) | BIOS 启动、VGA 文本输出、串口日志 | 见提交 |
| 2 | [`ad24319`](https://github.com/bgm5768/ferrox/tree/ad243192b1acb8302afa461e4d3301961add2bc2) | CPU 异常、定时器和键盘中断、分页与内核堆 | 见提交 |
| 3 | [`46e374c`](https://github.com/bgm5768/ferrox/tree/46e374c7aba17f96ce01c13cff709d043c6a2a75) | 多任务：任务栈、上下文切换、定时器调度 | 见提交 |
| 4 | [`ec841c9`](https://github.com/bgm5768/ferrox/tree/ec841c9be1a510ac6d7e22cf729fdaf36c3dd932) | 用户态（Ring 3）程序与系统调用 | [阶段 4](docs/stages/stage-04.md) |
| 5 | [`839c57c`](https://github.com/bgm5768/ferrox/tree/839c57ca58895814082c97db28c5680f254f67b3) | ATA 磁盘驱动和重启后仍保留数据的文件系统 | [阶段 5](docs/stages/stage-05.md) |
| 6 | [`e762793`](https://github.com/bgm5768/ferrox/tree/e762793de77b2fa6e7921220711d2f86f460ef72) | e1000 网卡和自研 TCP/IP 协议栈 | [阶段 6](docs/stages/stage-06.md) |
| 7 | [`16ab210`](https://github.com/bgm5768/ferrox/tree/16ab210750a3b74ccb72f7e4f8543f0b419cfb4b) | UEFI 启动和像素帧缓冲控制台 | [阶段 7](docs/stages/stage-07.md) |
| 8 | [`303f87f`](https://github.com/bgm5768/ferrox/tree/303f87f284436d87c69fa9c924e19728b129ffec) | fork（写时复制）、exec、waitpid、管道和新 shell | [阶段 8](docs/stages/stage-08.md) |
| 9 | [`b37b418`](https://github.com/bgm5768/ferrox/tree/b37b418ea939a323bc69e08371bfddbf034b3753) | 包管理器：sbrk 与用户堆、`.mpk` 格式、`pkg` | [阶段 9](docs/stages/stage-09.md) |
| 10 | [`cc09763`](https://github.com/bgm5768/ferrox/tree/cc09763394d30778dd6aa032f59514e403d22f7e) | Ed25519 软件包签名、密钥轮换、防回滚 | [阶段 10](docs/stages/stage-10.md) |
| 11 | [`9005af3`](https://github.com/bgm5768/ferrox/tree/9005af3309fccfa972224e652f5e1253163188cd) | Linux x86_64 系统调用兼容：musl 静态 C 程序和 Lua 5.4 | [阶段 11](docs/stages/stage-11.md) |
| 12 | [`e174eae`](https://github.com/bgm5768/ferrox/tree/e174eae3d2f12f6987f8f91498b54a621194f7f9) | POSIX 信号、Linux TCP/UDP 套接字、BusyBox wget/nc/httpd | [阶段 12](docs/stages/stage-12.md) |
| 13 | [`c1382a5`](https://github.com/bgm5768/ferrox/tree/c1382a57e47302894f0c5acf48279a25f080b9d1) | Linux 线程（clone、futex）和 pigz 2.8 | [阶段 13](docs/stages/stage-13.md) |
| 14 | [`11608ce`](https://github.com/bgm5768/ferrox/tree/11608ce52ff121c38f792fd460e8de0c71e6ca95) | SMP、epoll、服务管理器 `svd`、W^X、ASLR、SMEP、UMIP | [阶段 14](docs/stages/stage-14.md) |
| 15 | [`f45ea6b`](https://github.com/bgm5768/ferrox/tree/f45ea6b2d68c94a5e8460051ba19fb20a4fd06df) | 拆分大内核锁、锁顺序检查器和 `lockstat` | [阶段 15](docs/stages/stage-15.md) |
| 16 | [`2d021b3`](https://github.com/bgm5768/ferrox/tree/2d021b37544637f55aabef173c2f6f654246ccb7) | 每 CPU 运行队列与工作窃取 | [阶段 16](docs/stages/stage-16.md) |
| 17 | [`c2ecdf0`](https://github.com/bgm5768/ferrox/tree/c2ecdf0f7ceb4a655740663985f9fa870427162d) | 按 TCP 连接划分的锁和按套接字唤醒 | [阶段 17](docs/stages/stage-17.md) |
| 18 | [`c77b666`](https://github.com/bgm5768/ferrox/tree/c77b666b0cb5306f0280e5cfa645bcd036961ad4) | 多队列 virtio-net，把接收分散到多个 CPU | [阶段 18](docs/stages/stage-18.md) |
| 19 | [`e1177a9`](https://github.com/bgm5768/ferrox/tree/e1177a91da892aaabf7a9913ff4a3ea95ab20040) | Linux 基本命令：BusyBox 与 ash、tty、权限、链接、`/proc` | [阶段 19](docs/stages/stage-19.md) |
| 20 | [`8a60121`](https://github.com/bgm5768/ferrox/tree/8a60121784d324b3f3427e9dc6722949d39e76fa) | 登录、root、setuid、`su`、`sudo`、真正的 bash、nano、`man`、伪终端、AF_UNIX 套接字 | [阶段 20](docs/stages/stage-20.md) |
| 21 | [`a408edf`](https://github.com/bgm5768/ferrox/tree/a408edf2c2fc985c410b686e8852ad02d93f3063) | SSH 服务器和客户端（dropbear）、scp 和 SFTP、基于 mbedTLS 的 HTTPS 服务器、使用 Mozilla 根证书的 curl | [阶段 21](docs/stages/stage-21.md) |
| 22 | [`93e5368`](https://github.com/bgm5768/ferrox/tree/93e53687557288d0bbe00f8512d0738841f7ae65) | 不经固件和引导程序直接启动（PVH、QEMU microvm），内核自己测量的启动时间和内存 | [阶段 22](docs/stages/stage-22.md) |
| 23 | [`e284cbd`](https://github.com/bgm5768/ferrox/tree/e284cbd8488f97930baa220a0d5b01e6ab3e52a8) | Firecracker 式 microVM：virtio-mmio 网络、没有 ACPI 时从 MP 表找 CPU、没有 RTC 也能启动、串口控制台登录、命令行 `ip=` 和 `ferrox.time=` | [阶段 23](docs/stages/stage-23.md) |
| 24 | [`e545181`](https://github.com/bgm5768/ferrox/tree/e5451818a6423678dfa91ac236328a3f838a3a60) | 通过 PCI 和 virtio-mmio 的 virtio-blk 磁盘，让 microVM 也能在 `/disk` 保存文件；ATA 和 virtio-blk 共用一个磁盘层；没有 ACPI 时 `poweroff` 也能结束 VM | [阶段 24](docs/stages/stage-24.md) |
| 25 | [`dc16751`](https://github.com/bgm5768/ferrox/tree/dc16751e47efbee3bb86886ffba03d6e081db527) | 在没有 PIT 和 PIC 的机器（如 Cloud Hypervisor）上启动：本地 APIC 定时器、I/O APIC 中断、不用 PIT 测量 TSC，通过 ACPI FADT `poweroff` | [阶段 25](docs/stages/stage-25.md) |
| 26 | [`f987b64`](https://github.com/bgm5768/ferrox/tree/f987b641cda7d357606e657b85c704a68a30907d) | 动态链接：内核同时加载 musl 加载器 `/lib/ld-musl-x86_64.so.1`，`/lib` 中的共享库、`dlopen`、`ldd`，以及 setuid 程序的 `AT_SECURE` | [阶段 26](docs/stages/stage-26.md) |
| 27 | [`f8ce86a`](https://github.com/bgm5768/ferrox/tree/f8ce86a1a40a43d4b6ae4bcf88b86eafa7d81f50) | 原样运行 git 2.43 和 Python 3.12（sqlite3、ctypes、asyncio、multiprocessing）；真正的共享内存：`mmap` 的 `MAP_SHARED`、进程间 futex、`/dev/shm` | [阶段 27](docs/stages/stage-27.md) |
| 28 | [`163d197`](https://github.com/bgm5768/ferrox/tree/163d1978f10295b5a46ceb67fc293d33eee12e0d) | GNU coreutils 9.7（`ls`、`cp`、`sort`、`date`、`df` 等约 90 个命令）合为一个程序，每个名字一个链接；内核加入 `eventfd`；`/proc/self/mountinfo` | [阶段 28](docs/stages/stage-28.md) |
| 29 | [`256b398`](https://github.com/bgm5768/ferrox/tree/256b398488e1af67c91516765bd1d1241c11dc35) | 与主机同步时钟：用 `ferrox.ntp=` 在开机时运行 `sntp` 和 `ntpd`，`adjtimex` 和 `clock_adjtime`，纳秒级时钟，KVM 上的 kvmclock 墙上时钟 | [阶段 29](docs/stages/stage-29.md) |
| 30 | [`cf9f88e`](https://github.com/bgm5768/ferrox/tree/cf9f88e0d489f35e4cd6dc7eff44cbe982c7af56) | 内核审计记录：程序启动、文件修改和网络连接各记一行 JSON，写入 `/proc/audit` 并经第二个串口送出虚拟机，无法关闭 | [阶段 30](docs/stages/stage-30.md) |
| 31 | [`79795b3`](https://github.com/bgm5768/ferrox/tree/79795b3a83e1c22f5d3886651544615aee4c2dd0) | 为 Python、git 和 pip 加上 TLS：Python 内置 OpenSSL 3.5（`ssl`、`urllib` 的 https），git 通过 https clone，pip 24.0，`openssl` 命令 | [阶段 31](docs/stages/stage-31.md) |
| 32 | [`c1f005a`](https://github.com/bgm5768/ferrox/tree/c1f005a0bfce84ae7da7ea6c153b6c658f00b470) | 根文件系统放在磁盘上（`root=/dev/vda`，不用 initrd，改动重启后保留），`mount`/`umount`（tmpfs、bind、只读重新挂载、`vda`、`vdb`… 多块磁盘），更大的块缓存和预读 | [阶段 32](docs/stages/stage-32.md) |
| 33 | [`d1e89ef`](https://github.com/bgm5768/ferrox/tree/d1e89ef94dbbd2872c935e0c040cd4474efa6f7a) | 内存不足与资源限制：结束占用内存最多进程的 OOM killer（`oom_score_adj`，记入 `dmesg` 和审计记录），地址空间、打开文件数、文件大小、CPU 时间和进程数的 `setrlimit`/`prlimit64` 限制，`/proc/<pid>/limits` | [阶段 33](docs/stages/stage-33.md) |
| 34 | [`3e58f09`](https://github.com/bgm5768/ferrox/tree/3e58f09147cfac4c021902d58e770bdaffa8324b) | 面向事件循环和多进程程序的 Linux 系统调用：`timerfd`、`signalfd`、`inotify`、`memfd_create`、`waitid`、`preadv`/`pwritev`、`copy_file_range`、`close_range`，以及 System V 共享内存、信号量和消息队列（`ipcs`、`/proc/sysvipc`） | [阶段 34](docs/stages/stage-34.md) |
| 35 | [`0fc908c`](https://github.com/bgm5768/ferrox/tree/0fc908cc3155ad3992847b8e6b586f7b0e7e364b) | IPv6：链路本地和 SLAAC 地址、邻居发现、`ping6`、支持双栈和 `IPV6_V6ONLY` 的 `AF_INET6` TCP/UDP 套接字、`/proc/net/if_inet6` 和 `ip -6` | [阶段 35](docs/stages/stage-35.md) |
| 36 | [`b963c93`](https://github.com/bgm5768/ferrox/tree/b963c93856ae92bfd8165abd4bca0a62aa06f4b9) | `/sys`（CPU、网卡和统计、磁盘、时钟芯片）、`/dev/rtc0` 和 `hwclock` | [阶段 36](docs/stages/stage-36.md) |
| 37 | [`83741c3`](https://github.com/bgm5768/ferrox/tree/83741c320a47a412172ccaecf31dd31f5a675afb) | 屏幕显示韩文：UTF-8 控制台、GNU Unifont（约 6 万字）、按 musl `wcwidth` 计算的双列宽字符、`/proc/console`、`iutf8` | [阶段 37](docs/stages/stage-37.md) |
| 38 | [`4dd65a9`](https://github.com/bgm5768/ferrox/tree/4dd65a916140f488dc901e20b36a45589a8c79ae) | 按进程的权限：每个会话一个策略文件，规定可读写的路径、可运行的程序、可连接的地址和端口，由内核强制执行（root 也无法移除），`sandbox`，Web 服务器以 `www-data` 运行 | [阶段 38](docs/stages/stage-38.md) |
| 39 | [`69d7496`](https://github.com/bgm5768/ferrox/tree/69d749688b0fb99a848c42859df137b00fce841c) | 两种版本：核心版（BusyBox 和 Ferrox 工具，根文件系统 2.53 MB）和完整版；为核心版提供大型程序的签名 `pkg` 软件包；测试程序只放在测试镜像里；`tools/size_report.py` | [第 39 阶段](docs/stages/stage-39.md) |
| 40 | [`cba54eb`](https://github.com/bgm5768/ferrox/tree/cba54eb593b0d0e395efc271d9e45b9eea365bac) | 内存：内核堆按需增长，大块内存释放后归还，initrd 文件原地读取，`/tmp` 最多占一半内存；核心版 48 MB、完整版 128 MB 即可启动 | [阶段 40](docs/stages/stage-40.md) |
| 41 | [`7b7c324`](https://github.com/bgm5768/ferrox/tree/7b7c3241c2fb3bbddd2955c37ed9f2adced2f7ed) | Linux 基础：启动时运行 syslogd、klogd、crond（`/var/log/messages`、crontab），IANA 时区数据（`/usr/share/zoneinfo`），内核命令行 `ferrox.tz=` | [阶段 41](docs/stages/stage-41.md) |
| 42 | [`eced62f`](https://github.com/bgm5768/ferrox/tree/eced62fbed980110bbc297a1f66f705892fe5003) | 发布文件：内核自己解压的 xz initrd，1.50 MB 的 release 内核（内核里只有韩文和拉丁字母字体，完整字体放在完整版的 initrd 里），给 microVM 用的内核和 initrd 两个文件（核心版 2.57 MB），以及能用 BIOS 和 UEFI 启动的 ISO（核心版 3.61 MB），`tools/mkdist.py` | [阶段 42](docs/stages/stage-42.md) |
| 43 | [`d6440d7`](https://github.com/bgm5768/ferrox/tree/d6440d7769a9366a9b17e29abc2e92158d16a97d) | `chroot`、整文件锁（`flock`）、Alpine 的 `apk` 所用的系统调用，内核按真实路径记录。尚未用真正的 `apk` 试过 | [阶段 43](docs/stages/stage-43.md) |
| 44 | [`970010b`](https://github.com/bgm5768/ferrox/tree/970010b5a2ea53d317f17620cb8ac727689f4fc3) | 更快的启动：自检只在要求时运行，更短的定时器校准，后台 DHCP，更快的 xz 解压；写磁盘时时钟不再变慢 | [阶段 44](docs/stages/stage-44.md) |
| 45 | [`ea0c7ea`](https://github.com/bgm5768/ferrox/tree/ea0c7ea65680e6010bcb32ca22568202a06d5fed) | 去除重复：OpenSSL、libcurl、zlib 只保留一份，进程之间共享同一个库的内存页，完整版 50.6 MB → 42.7 MB；内存耗尽时只结束占用过多的程序 | [阶段 45](docs/stages/stage-45.md) |
| 46 | [`4d8fddd`](https://github.com/bgm5768/ferrox/tree/4d8fdddd05c61eec617fb65aa951ea1cab9fc9d7) | 测量 Linux 兼容性：不加修改地运行 50 个 Ubuntu 24.04 程序，48 个结果与 Linux 相同；全部系统调用一览表（[SYSCALLS.md](docs/SYSCALLS.md)）；修复 glibc 程序的线程、gdb、限制与权限、大目录，支持 1,024 个任务 | [阶段 46](docs/stages/stage-46.md) |
| 48 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | 更多 Linux 功能：`seccomp`、挂载与 IPC 命名空间、`ptrace`（strace、gdb）、POSIX 定时器与消息队列、`pidfd`、扩展属性 | [阶段 48](docs/stages/stage-48.md) |
| 50 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | 撤销上一条命令：内核记录每条命令对文件的改动，`undo` 恢复，`undo redo` 重做 | [阶段 50](docs/stages/stage-50.md) |
| 51 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | 只运行已签名的程序：`off`、`log` 或 `enforce`，可用于整个虚拟机或单个任务（`sandbox -S`）；未签名的机器码无论走哪条路都无法运行 | [阶段 51](docs/stages/stage-51.md) |
| 52 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | 密钥留在宿主机：你电脑上的代理只在允许的请求中放入真正的 API 密钥，虚拟机只看到替代令牌 | [阶段 52](docs/stages/stage-52.md) |
| 53 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | 通过 vsock 从宿主机控制虚拟机：Python SDK 和 `ferrox` 命令可运行程序、复制文件、撤销，不需要网络 | [阶段 53](docs/stages/stage-53.md) |
| 54 | [`8069cab`](https://github.com/bgm5768/ferrox/tree/8069cabde5d1ef1dcf4b1b4f9c2ed06f149de859) | 更快的磁盘写入：写到 `/disk` 的内容先攒在内存里，约一秒后以大请求一次写出，IDE 磁盘使用 DMA。写 4 MiB 从 1.3 MB/s 提高到约 22 MB/s，大文件写入期间其他程序仍能运行；`fsync` 和 `O_SYNC` 按文件生效 | [阶段 54](docs/stages/stage-54.md) |
| 55 | [`314bc92`](https://github.com/bgm5768/ferrox/tree/314bc9204476e076c52c29cf418b79ff0233d550) | 断电也不会损坏的文件：有了日志（journal），`/disk` 上对文件名和目录的修改要么全部完成，要么完全没有发生。撤销记录也保存在磁盘上，重启或断电之后仍可 `undo`，`undo list` 会标出被中断的命令 | [阶段 55](docs/stages/stage-55.md) |

延伸阅读（韩语）：[锁设计](docs/LOCKING.md) · [路线图](docs/ROADMAP.md)

## 反馈

欢迎在 [Issues](https://github.com/bgm5768/ferrox/issues) 提交 bug、问题和想法。如果你觉得 Ferrox 有意思，点个 ⭐ 能帮助更多人发现它。

## 许可证

Ferrox 自己的代码采用 [MIT 许可证](LICENSE)。下面列出的第三方代码不在此范围内，各自遵循原有许可证。

### 包含的第三方代码

未经修改的上游源码，或由其构建的文件：

- **BusyBox 1.36.1**（`c/busybox/busybox`）：GNU GPL 第 2 版。源码出处、配置文件和构建方法见 `c/busybox/`。
- **Lua 5.4.6**（`c/lua/`、`c/prebuilt/lua`）：MIT 许可证，Copyright © 1994–2023 Lua.org, PUC-Rio。全文见 `c/lua/src/lua.h` 末尾。
- **GNU bash 5.3 和 GNU nano 9.3**（`c/ports/bin/`）：GNU GPL 第 3 版或更高版本。nano 内含 ncurses 6.5（MIT/X11）。源码来源和构建方法见 `c/ports/`。
- **mandoc 1.14.6 和 sudo 1.9.17p2**（`c/ports/bin/`）：ISC 许可证（部分为 BSD 和 zlib）。mandoc 内含 zlib 1.3.1。见 `c/ports/README.md`。
- **dropbear 2026.95、OpenSSH 10.2p1 的 sftp-server、mbedTLS 3.6.7 和 curl 8.23.0**（`c/ports/bin/`）：MIT 风格（dropbear、curl）、BSD（sftp-server）和 Apache-2.0（mbedTLS）。根证书包由 Mozilla 的列表（MPL 2.0）生成。见 `c/ports/README.md`。
- **pigz 2.8 和 zlib 1.3.1**（`c/pigz/pigz`）：zlib 许可证。详见 `c/pigz/README.md`。
- **字体**（`kernel/src/font.rs`）：见 `kernel/src/FONT-LICENSE.txt`。
- **Unifont**（`c/fonts/unifont.bin`，阶段 37；内核里的韩文和拉丁字母部分是 `kernel/src/unifont-ko.bin`，阶段 42）：GNU Unifont 15.1.01 字形，SIL Open Font License 1.1，见 `c/fonts/UNIFONT-LICENSE.txt`（与 `kernel/src/UNIFONT-LICENSE.txt` 相同）。字符宽度表来自 musl（MIT），见 `kernel/src/WCWIDTH-LICENSE.txt`。
