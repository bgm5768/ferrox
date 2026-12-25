<p align="center">
  <img src="docs/assets/banner.svg" alt="Ferrox: Rust로 만든 작고 안전한 서버용 OS" width="100%">
</p>

<p align="center">
  <a href="README.md">English</a> ·
  <b>한국어</b> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="README.es.md">Español</a>
</p>

<p align="center">
  <img alt="Rust로 작성" src="https://img.shields.io/badge/written%20in-Rust-b7410e?logo=rust&logoColor=white">
  <img alt="x86_64" src="https://img.shields.io/badge/arch-x86__64-555">
  <img alt="UEFI와 BIOS 부팅" src="https://img.shields.io/badge/boot-UEFI%20%7C%20BIOS%20%7C%20PVH-2f6fb0">
  <img alt="자동 테스트 882개" src="https://img.shields.io/badge/tests-882%20automated-2ea44f">
  <a href="LICENSE"><img alt="MIT 라이선스" src="https://img.shields.io/badge/license-MIT-blue"></a>
  <img alt="상태: 실험 중" src="https://img.shields.io/badge/status-experimental-orange">
</p>

**Ferrox**는 Rust로 바닥부터 직접 만든 x86_64 운영체제예요. 글자 한 줄을 찍는 부트로더에서 시작해서, 한 단계씩 쌓아 올려 지금은 CPU 여러 개를 쓰는 커널이 리눅스 프로그램을 고치지 않고 돌리고, 웹 페이지를 내주고, 죽은 서비스를 다시 살리고, 서명된 패키지만 설치해요. 20단계부터는 켜면 리눅스처럼 로그인 화면이 맞아요. 진짜 GNU bash, `sudo`와 `su`, `nano`, `man`이 있고, BusyBox의 명령 400개(`ls -al`, `vi`, `top`, `grep`, `tar`, `ping` ...)가 그대로 돼요. 21단계부터는 내 컴퓨터에서 `ssh`로 들어오고, `scp`와 `sftp`로 파일을 옮기고, HTTPS로 웹 페이지를 내줘요. `curl`은 OpenSSL로 인증서를 확인해요. 22단계부터는 Firecracker처럼 VM 관리자가 펌웨어와 부트로더 없이 커널을 바로 켤 수 있고(PVH), 커널이 부팅 시간을 스스로 재서 알려 줘요. 23단계부터는 Firecracker 같은 microVM의 적은 장치로도 돌아요. virtio-mmio 네트워크, 로그인할 수 있는 시리얼 콘솔, 커널 명령줄로 받는 IP 주소·시각·장치예요. 24단계부터는 Firecracker가 주는 유일한 디스크인 virtio-blk에도 `/disk`를 둘 수 있어요. 25단계부터는 Cloud Hypervisor처럼 옛 PC 타이머 칩(PIT)과 인터럽트 칩(PIC)이 없는 기계에서도 켜져요. I/O APIC과 로컬 APIC 타이머로 돌고, 축소 하드웨어 ACPI로 전원을 꺼요. 26단계부터는 동적 링크 프로그램도 돌아요. 커널이 musl의 로더 `/lib/ld-musl-x86_64.so.1`을 함께 올리고, 로더가 `/lib`의 공유 라이브러리를 이어 붙여요(`dlopen`도 돼요). 27단계부터는 에이전트가 bash 다음으로 많이 부르는 git 2.43과 Python 3.12(sqlite3, ctypes, asyncio, multiprocessing)도 돌아요. 그 밑에는 진짜 공유 메모리(`mmap`의 `MAP_SHARED`)가 있어요. 28단계부터는 `ls`, `cp`, `sort`, `date`, `df` 등 90여 개 명령이 GNU coreutils 9.7이라 옵션이 리눅스와 같고, 이벤트 루프를 쓰는 프로그램을 위한 `eventfd`도 있어요. 29단계부터는 시계가 호스트를 따라가요. 커널 명령줄에 `ferrox.ntp=`를 주면 부팅 때 NTP로 1초보다 훨씬 작은 차이까지 맞추고 `ntpd`가 계속 지켜요. KVM에서는 커널이 kvmclock으로 호스트 시각을 읽어요. 30단계부터는 VM 안에서 아무도 끌 수 없는 커널 기록이 남아요. 실행한 프로그램, 바꾼 파일, 네트워크 접속을 누가 했고 결과가 어땠는지 JSON 한 줄씩 적고, `/proc/audit`로 읽거나 두 번째 시리얼 포트로 VM 바깥에 바로 내보내요. 31단계부터는 curl 말고도 TLS가 돼요. Python에 OpenSSL 3.5로 `ssl`이 생겼고, git이 https로 clone하고, `pip`가 https 패키지 목록에서 순수 Python 패키지를 깔고, `openssl` 명령으로 키와 인증서를 만들어요. 32단계부터는 루트 파일 시스템을 디스크 이미지로 켤 수 있어서, 에이전트가 `/`에 깔거나 고친 것이 껐다 켜도 남아요. root는 tmpfs, bind 마운트, 읽기 전용 다시 마운트, 다른 디스크(리눅스처럼 `vda`, `vdb`, …)를 `mount`·`umount`해요. 33단계부터는 메모리보다 많이 달라는 프로그램이 있어도 그냥 죽지 않아요. 리눅스처럼 커널이 메모리를 가장 많이 쓰는 프로세스를 끝내고(`oom_score_adj`로 순서를 바꿔요) 기록을 남기고, 주소 공간·열린 파일·파일 크기·CPU 시간·프로세스 수 `ulimit` 한도를 지켜요. 34단계부터는 이벤트 루프, 파일 감시, 여러 프로세스 프로그램이 기대하는 리눅스 시스템 호출도 있어요. `timerfd`, `signalfd`, `inotify`, `memfd_create`, `waitid`, `preadv`·`pwritev`, `copy_file_range`, `close_range`, System V 공유 메모리·세마포어·메시지 큐(`ipcs`·`ipcrm`도 돼요)예요. 35단계부터는 IPv6도 돼요. eth0이 링크 로컬 주소와, 라우터 알림으로 전역 주소(SLAAC)를 받고, 이웃 찾기로 다른 기계를 찾아요. `ping6`가 되고 TCP·UDP가 `AF_INET6` 소켓으로 돌아요. `::`에 묶은 소켓은 `IPV6_V6ONLY`가 아니면 IPv4 손님도 받아요(`ip -6 addr`, `/proc/net/tcp6`로 보여요). 36단계부터는 `/sys`와 `/dev/rtc0`도 있어요. CPU·네트워크 카드·디스크·시계 칩을 리눅스처럼 `/sys`에서 읽고(`/sys/class/net/eth0/address`, `/sys/devices/system/cpu/online`), `hwclock`으로 시계 칩을 읽고 써요. 37단계부터는 화면에 한글도 보여요. 콘솔이 UTF-8을 읽어 한글·한자·가나 같은 글자를 GNU Unifont로 그리고, 넓은 글자는 musl의 `wcwidth`와 똑같이 세어 두 칸을 차지하게 해서 bash의 커서가 어긋나지 않아요(`cat /usr/share/ferrox/hello-unicode.txt`). 38단계부터는 작업 하나를 정책 파일 안에 가둘 수 있어요. 읽고 쓸 경로, 실행할 프로그램, 접속할 주소와 포트를 정하면 커널이 지키고, root여도 뗄 수 없어요(`*.github.com` 같은 이름은 그 작업이 받은 DNS 답에서 주소를 배워요). `sandbox -f agent -- bash`가 그렇게 에이전트 세션을 열어요. 그 안에서는 `sudo`로도 root가 될 수 없고, 막힌 일은 모두 감사 기록에 남아요. 웹 서버들은 이제 `www-data`로, 저마다 자기 정책 안에서 돌아요. 39단계부터는 이미지가 두 가지예요. 핵심판은 BusyBox, Ferrox 도구, musl 로더만 담아서 루트 파일이 2.53 MB이고, 커널과 합쳐 압축하면 2.12 MB로 Tiny Core의 Core ISO(19.5 MiB)의 9분의 1쯤이에요. 전체판은 지금까지의 것을 모두 담고 압축하면 18.37 MB라 CorePure64(24.7 MiB)보다 작아요. 핵심판에서는 큰 프로그램(Python과 pip, git, curl, OpenSSL, bash, nano, Lua, pigz)을 `pkg install python`처럼 서명된 패키지로 깔아요. 40단계부터는 커널 힙이 4 MiB로 시작해서 필요할 때만 늘고, 램디스크 파일은 복사하지 않고 부트로더가 올린 자리에서 읽어요. 그래서 핵심판은 메모리 48 MB, 전체판은 128 MB에서 켜지고, 첫 프로그램을 띄울 때 쓰는 메모리가 약 5.5 MB예요(예전에는 193.7 MiB). 41단계부터는 부팅 때 syslogd·klogd·crond가 떠서 기록이 /var/log/messages에 남고 `crontab -e`가 돼요. 전체판에는 IANA 시간대 자료가 있어서 `TZ=Asia/Seoul date`와 Python `zoneinfo`가 되고, 커널 명령줄 `ferrox.tz=`로 시간대를 정해요. 42단계부터는 배포 파일이 있어요. 커널이 xz로 압축한 램디스크를 스스로 풀고, 커널 안 글꼴은 한글·라틴만 남겨(전체판은 전체 글꼴을 램디스크에서 읽어요) release 커널이 1.50 MB예요. microVM용 핵심판은 커널과 램디스크 두 파일을 합쳐 2.57 MB, BIOS·UEFI로 켜지는 핵심판 ISO는 3.61 MB예요(`python3 tools/mkdist.py`). 커널 전체가 약 3만 줄이라 한 사람이 다 읽을 수 있어요.

```text
$ git clone https://github.com/bgm5768/ferrox && cd ferrox
$ cargo run          # OS를 빌드해서 QEMU에서 CPU 4개로 켜요
```

<p align="center">
  <img src="screenshots/21-stage20-sudo.png" alt="Ferrox: user로 로그인한 뒤 bash에서 sudo id, sudo tty, su -" width="88%">
  <br>
  <sub>켜면 바로 root 셸이에요. <code>ls -al</code>, <code>uname -a</code>, <code>history</code>가 리눅스처럼 돼요. BusyBox를 고치지 않고 Ferrox의 커널 위에서 돌려요.</sub>
</p>

## 왜 Ferrox인가요

| | |
|---|---|
| 🦀 **메모리 안전한 커널** | 커널까지 Rust로 짜서, 버퍼 넘침이나 해제한 메모리 쓰기 같은 C 커널의 흔한 버그를 언어가 막아 줘요. `unsafe`는 하드웨어를 직접 만지는 곳에만 있어요. |
| 🛡️ **처음부터 단단하게** | W^X를 강제해요. 쓰기와 실행을 함께 달라는 메모리는 거절해요(리눅스는 기본으로 허락해요). 여기에 스택·힙·mmap 주소 무작위화(ASLR), NX, SMEP, UMIP까지 켜져 있어요. |
| 🧱 **작업마다 울타리** | 38단계부터 정책 파일 하나가 프로세스 묶음이 읽고 쓰고 실행하고 접속할 곳을 정하고, 커널이 지켜요. 심볼릭·하드 링크, `argv[0]` 바꾸기, setuid, 동적 로더, JIT 메모리로 돌아갈 수 없고, 뗄 수도 없어요. 서비스는 `www-data`로 자기 정책 안에서 돌아요. |
| 🐧 **리눅스 프로그램을 그대로** | 리눅스 x86_64 시스템 호출 약 180개를 받아요. musl로 정적 링크하거나 동적 링크한 프로그램은 고치지 않고 돌아요: 명령 400개쯤이 든 BusyBox가 기본 명령이고, Lua 5.4, 스레드 4개로 도는 pigz(출력이 리눅스와 똑같아요)도 있어요. 진짜 tty(termios, 작업 제어), 파일 주인과 권한, 심볼릭 링크, `/proc`, `/dev`가 있어서 `vi`, `top`, `ps`도 리눅스처럼 써요. |
| 🔏 **서명된 패키지** | 패키지 관리자 `pkg`는 시스템이 믿는 Ed25519 키로 서명한 저장소만 받아요. 패키지마다 SHA-256으로 확인하고, 옛 색인으로 되돌리는 공격을 막고, 키를 바꿀 수도 있어요. |
| 💾 **파일이 그대로 남아요** | `/disk`는 진짜 디스크 파일 시스템이에요. 거기 쓴 파일은 재부팅해도 그대로 있고, 백업 목록을 따로 챙길 필요가 없어요. |
| 🔁 **죽어도 다시 살아나는 서비스** | 서비스 관리자 `svd`가 부팅 때 서버를 띄우고, 죽으면 1, 2, 4 … 30초 간격으로 다시 띄우고, 로그를 `/var/log`에 남겨요. `svc`로 다뤄요. |
| ⚡ **여러 CPU에 맞게** | CPU별 실행 대기열과 작업 훔치기, TCP 연결마다 따로인 락, CPU마다 받기 대기열과 MSI-X 인터럽트를 나눠 주는 virtio-net. 락 순서 검사기가 부하 속에서도 위반 0개를 보여 줘요. |
| ↩️ **방금 한 명령을 되돌려요** | 명령마다 파일에서 바꾼 것을 커널이 적어 둬요. `undo`로 지운 폴더나 덮어쓴 파일이 돌아오고, `undo redo`로 다시 해요(50단계). 껐다 켜거나 전원이 나간 뒤에도 돼요(55단계). |
| 🔑 **비밀키는 VM 밖에** | VM에는 대역 토큰만 있어요. 진짜 API 키는 내 컴퓨터의 프록시가, 허락한 요청에만 넣어요(52단계). |
| ✅ **단계마다 자동 시험** | 자동 테스트 882개가 OS를 직접 켜서 셸 명령과 키 입력부터 패키지, 네트워크, 스레드까지 확인해요. BIOS·UEFI·PVH, CPU 4개와 1개, QEMU microvm에서 모두 돌려요. |

## 한눈에 보기

| | |
|---|---|
| 커널 | Rust 약 3만 줄 |
| 두 가지 이미지 | 핵심판: 루트 파일 2.58 MB, 내려받는 파일(커널 + xz 램디스크) 3.28 MB, ISO 4.33 MB. 전체판: 42.80 MB, xz 램디스크 17.51 MB, ISO 20.88 MB([Tiny Core와 비교](docs/stages/stage-39.md), [53단계](docs/stages/stage-53.md)) |
| 메모리 | 256 MB에서 돌아요 |
| 들어 있는 프로그램 | bash, sudo, nano, man(mandoc), OpenSSL, git, Python 3.12와 pip, GNU coreutils, BusyBox(명령 400개쯤), Rust로 만든 도구 25개, C 프로그램 30개, Lua, pigz |
| 네트워크 | 직접 만든 TCP/IP 스택, virtio-net(여러 대기열)과 e1000 드라이버 |
| 웹 서버 | CPU 4개에서 초당 약 9,200 요청(KVM 없는 QEMU, tap 네트워크, 동시 접속 32개) |

## 바로 써 보기

**Rust**([rustup](https://rustup.rs)으로 설치)와 **QEMU**만 있으면 돼요. 정확한 nightly 버전은 `rust-toolchain.toml`에 고정돼 있어서 처음 빌드할 때 저절로 설치돼요.

<details open>
<summary><b>Windows</b></summary>

1. [rustup.rs](https://rustup.rs)의 `rustup-init.exe`로 Rust를, [Git for Windows](https://git-scm.com/download/win)로 git을 설치해요.
2. [qemu.org/download](https://www.qemu.org/download/#windows)에 연결된 Windows용 설치 프로그램으로 QEMU를 설치해요. UEFI 펌웨어도 같이 들어와요.
3. `C:\Program Files\qemu`를 `PATH`에 넣거나, QEMU 위치를 알려 주세요.
   ```bat
   set QEMU=C:\Program Files\qemu\qemu-system-x86_64.exe
   ```
4. 터미널에서:
   ```bat
   git clone https://github.com/bgm5768/ferrox
   cd ferrox
   cargo run
   ```

Windows에서 바로 빌드하는 방법은 새로 더한 것이라 아직 진짜 Windows PC에서 시험해 보지 못했어요. 문제가 생기면 [이슈](https://github.com/bgm5768/ferrox/issues)로 알려 주세요.
</details>

<details>
<summary><b>macOS</b></summary>

```sh
brew install qemu          # UEFI 펌웨어가 같이 들어 있어요
git clone https://github.com/bgm5768/ferrox && cd ferrox
cargo run
```
애플 실리콘에서도 돼요. QEMU가 x86_64를 흉내 내서 조금 느려요.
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

다른 방법으로 켜기:

```sh
cargo run -- bios            # 옛 BIOS로 부팅(UEFI 펌웨어가 없어도 돼요)
MYOS_SMP=1 cargo run         # CPU 4개 대신 1개
cargo run -- images          # 디스크 이미지 경로 보기(USB에 쓸 때)
MYOS_PROFILE=core cargo run  # 작은 핵심판으로 켜기(윈도우: set MYOS_PROFILE=core)
python3 tools/size_report.py # 두 이미지에 무엇이 얼마나 들었는지
```

핵심판에서는 큰 프로그램을 서명된 패키지로 받아요. 서명 키를 한 번 만들고 빌드한 뒤 패키지를 내주세요.

```sh
python3 tools/pkgtool.py keygen me     # 다음 빌드 때 keys/me.pub가 이미지에 들어가요
cargo build
python3 tools/pkgtool.py ports         # Python, git, curl, OpenSSL, bash, nano, Lua, pigz -> repo-ports/
python3 tools/pkgtool.py serve repo-ports
MYOS_PROFILE=core cargo run           # 다른 터미널에서. 안에서: pkg update; pkg install python git
```

### 이것부터 쳐 보세요

```text
ferrox login: root        비밀번호 ferrox (또는 user / user)
sudo id                   user에서: 명령 하나를 root로
nano notes.txt            Ctrl+O 저장, Ctrl+X 끝
man bash                  설명서, q로 끝 (man ferrox도)
ls -al /etc               늘 쓰던 리눅스 명령(BusyBox)
vi hello.txt              i로 쓰고 Esc, :wq로 저장
top                       프로세스 목록, q로 끝
history                   위 화살표, Tab, Ctrl+Z, jobs, fg도 돼요
ping -c 3 10.0.2.2        Ferrox의 TCP/IP로 호스트까지
svc                       부팅 때 뜬 서비스(web, www, ssh, https)
lua /home/hello.lua       고치지 않은 Lua 5.4
cthread                   리눅스 스레드 시험 25개
echo hi > /disk/note.txt  재부팅해도 남아 있어요
lockstat                  Ferrox의 락과 CPU 통계
poweroff                  꺼요
```

켜 둔 동안 내 컴퓨터에서 <http://127.0.0.1:5581/>(epoll 웹 서버)과 <http://127.0.0.1:5582/>(BusyBox httpd)을 열어 보세요. 터미널에서 `ssh -p 5522 user@127.0.0.1`(비밀번호 `user`)로 들어올 수도 있어요. 윈도우 10과 11에 들어 있는 OpenSSH 클라이언트로도 돼요. <https://127.0.0.1:5543/>은 같은 페이지를 자체 서명 인증서의 HTTPS로 내줘요.

<details>
<summary><b>서명된 패키지 관리자 써 보기</b></summary>

내 서명 키를 한 번 만들고, 이미지가 그 키를 믿도록 다시 빌드한 다음, 예제 저장소를 띄워요(Windows에서는 `python3` 대신 `py`).

```sh
python3 tools/pkgtool.py keygen mykey     # 비밀 키는 프로젝트 폴더 밖에 만들어요
cargo build                               # keys/mykey.pub가 이미지에 들어가요
python3 tools/pkgtool.py all              # 예제 패키지를 만들고 색인을 붙이고 서명해요
python3 tools/pkgtool.py serve repo       # 127.0.0.1:8080에서 내줘요
```

다른 터미널에서 `cargo run`을 하고, Ferrox 안에서:

```text
pkg update                signature ok: signed by mykey
pkg install motd          motd와 필요한 패키지를 함께 설치
motd
```
</details>

## 화면 모음

<table>
  <tr>
    <td><img src="screenshots/12-stage11-linux-c-programs.png" alt="고치지 않고 돌아가는 C 프로그램과 Lua"></td>
    <td><img src="screenshots/10-stage10-signatures.png" alt="서명 없는 저장소와 위조된 저장소를 거절"></td>
  </tr>
  <tr>
    <td align="center"><sub>리눅스용으로 만든 C 프로그램과 Lua가 그대로 돌아요</sub></td>
    <td align="center"><sub>서명 없는 저장소나 위조된 저장소는 거절해요</sub></td>
  </tr>
  <tr>
    <td><img src="screenshots/19-stage18-virtio-net.png" alt="virtio-net으로 받은 패킷을 CPU 4개에 나누기"></td>
    <td><img src="screenshots/01-uefi-shell.png" alt="UEFI 부팅 기록, 프로세스, ping, 디스크"></td>
  </tr>
  <tr>
    <td align="center"><sub>virtio-net이 받은 패킷을 CPU 4개에 나눠요</sub></td>
    <td align="center"><sub>UEFI 부팅, 프로세스, ping, 재부팅해도 남는 디스크</sub></td>
  </tr>
</table>

## 이렇게 짜여 있어요

```mermaid
flowchart TB
  subgraph user["사용자 공간 (링 3)"]
    rust["Rust로 만든 Ferrox 도구<br/>fsh · pkg · svd · svc"]
    linux["리눅스 프로그램(musl, 정적·동적 링크)<br/>bash · sudo · nano · man · BusyBox · Lua · pigz · 내 C 코드"]
  end
  subgraph kernel["Ferrox 커널 (Rust)"]
    abi["Ferrox 시스템 호출 · 리눅스 x86_64 시스템 호출"]
    core["프로세스와 스레드 · CPU별 스케줄러 · 가상 메모리 (W^X, ASLR)"]
    io["VFS · /disk의 MyFS v2 · /proc · tty와 pty · TCP/IP · AF_UNIX · 시그널 · epoll"]
    drv["virtio-net · e1000 · ATA · 키보드 · 프레임버퍼 · APIC와 MSI-X"]
  end
  rust --> abi
  linux --> abi
  abi --> core --> io --> drv
```

## 솔직한 한계

Ferrox는 배우면서 만드는 취미 프로젝트예요. 아직 리눅스를 대신할 수는 없어요.

- **QEMU에서만 시험했어요.** 진짜 PC에서 USB로 켜는 방법은 적어 뒀지만, 진짜 하드웨어에서 확인하지는 못했어요.
- **글자 화면뿐이에요.** 그래픽과 마우스는 아직 없어요. 한글은 화면에 보이지만(37단계), 키보드로 한글을 치는 입력기는 아직 없어요.
- **동적 링크는 musl 것만 돼요.** glibc로 만든 프로그램(대부분의 리눅스 배포판)과 IPv6는 아직이에요.
- **아직 일부는 BusyBox예요.** bash, nano, man, sudo, git, Python, GNU coreutils(`ls`, `cp`, `sort` ...)는 진짜지만 `grep`, `sed`, `awk`, `find`, `tar`와 셸 `/bin/sh`는 BusyBox판이라 GNU의 드문 옵션은 없을 수 있어요.
- **전원이 나가면 마지막 1초쯤은 잃을 수 있어요.** 저널(55단계)이 있어서 `/disk`의 이름과 폴더는 온전하고 되돌리기 기록도 남지만, `sync`하지 않은 마지막 1초쯤의 파일 내용은 없을 수 있어요. `/disk`의 파일 하나는 4 GiB까지예요.
- **화면은 하나, 비밀번호는 공개돼 있어요.** QEMU 화면이나 SSH로 들어가요(두 번째 터미널은 아직). 기본 비밀번호는 공개돼 있고(SSH는 127.0.0.1에만 열려요), HTTPS 인증서는 자체 서명이고, ssh와 시계 서비스는 아직 root로 돌아요(웹 서비스는 38단계부터 `www-data`).
- **페이지 폴트는 아직 큰 커널 잠금 아래에서 처리해요.** 그래서 fork를 많이 하는 서버는 CPU를 늘려도 잘 빨라지지 않아요.
- 성능 숫자는 KVM 없는 QEMU에서 쟀어요. 진짜 하드웨어에서는 다를 거예요.

[로드맵](docs/ROADMAP.md)의 다음 차례: 진짜 알파인 `apk`로 해 보기, Tiny Core 그대로 켜기, KVM에서 Tiny Core와 나란히 재기, 성능.

## 51단계로 만든 OS

커밋 하나가 한 단계라서, 아무것도 없는 데서 OS가 자라는 과정을 그대로 볼 수 있어요. 커밋을 누르면 그때의 전체 코드가 보여요(`git checkout 커밋`으로도 돼요). 단계마다 자세한 설명은 [docs/stages](docs/stages/README.md)에 있어요.

| 단계 | 커밋 | 내용 | 설명 |
|---|---|---|---|
| 1 | [`070d605`](https://github.com/bgm5768/ferrox/tree/070d605558494e8026294f48614b875746fe04f0) | BIOS 부팅과 VGA 텍스트 출력, 시리얼 로그 | 커밋 안 |
| 2 | [`ad24319`](https://github.com/bgm5768/ferrox/tree/ad243192b1acb8302afa461e4d3301961add2bc2) | CPU 예외, 타이머·키보드 인터럽트, 페이징과 커널 힙 | 커밋 안 |
| 3 | [`46e374c`](https://github.com/bgm5768/ferrox/tree/46e374c7aba17f96ce01c13cff709d043c6a2a75) | 멀티태스킹: 태스크 스택, 문맥 전환, 타이머 스케줄러 | 커밋 안 |
| 4 | [`ec841c9`](https://github.com/bgm5768/ferrox/tree/ec841c9be1a510ac6d7e22cf729fdaf36c3dd932) | 사용자 모드(링 3) 프로그램과 시스템 호출 | [4단계](docs/stages/stage-04.md) |
| 5 | [`839c57c`](https://github.com/bgm5768/ferrox/tree/839c57ca58895814082c97db28c5680f254f67b3) | ATA 디스크 드라이버와 재부팅해도 남는 파일 시스템 | [5단계](docs/stages/stage-05.md) |
| 6 | [`e762793`](https://github.com/bgm5768/ferrox/tree/e762793de77b2fa6e7921220711d2f86f460ef72) | e1000 네트워크 카드와 직접 만든 TCP/IP 스택 | [6단계](docs/stages/stage-06.md) |
| 7 | [`16ab210`](https://github.com/bgm5768/ferrox/tree/16ab210750a3b74ccb72f7e4f8543f0b419cfb4b) | UEFI 부팅과 픽셀 프레임버퍼 콘솔 | [7단계](docs/stages/stage-07.md) |
| 8 | [`303f87f`](https://github.com/bgm5768/ferrox/tree/303f87f284436d87c69fa9c924e19728b129ffec) | fork(쓰기 시 복사), exec, waitpid, 파이프와 새 셸 | [8단계](docs/stages/stage-08.md) |
| 9 | [`b37b418`](https://github.com/bgm5768/ferrox/tree/b37b418ea939a323bc69e08371bfddbf034b3753) | 패키지 관리자: sbrk와 사용자 힙, .mpk 형식, pkg 명령 | [9단계](docs/stages/stage-09.md) |
| 10 | [`cc09763`](https://github.com/bgm5768/ferrox/tree/cc09763394d30778dd6aa032f59514e403d22f7e) | Ed25519 패키지 서명과 키 교체, 롤백 방지 | [10단계](docs/stages/stage-10.md) |
| 11 | [`9005af3`](https://github.com/bgm5768/ferrox/tree/9005af3309fccfa972224e652f5e1253163188cd) | 리눅스 x86_64 시스템 호출 호환: musl 정적 C 프로그램과 Lua 5.4 | [11단계](docs/stages/stage-11.md) |
| 12 | [`e174eae`](https://github.com/bgm5768/ferrox/tree/e174eae3d2f12f6987f8f91498b54a621194f7f9) | POSIX 시그널과 리눅스 TCP/UDP 소켓, busybox wget/nc/httpd | [12단계](docs/stages/stage-12.md) |
| 13 | [`c1382a5`](https://github.com/bgm5768/ferrox/tree/c1382a57e47302894f0c5acf48279a25f080b9d1) | 리눅스 스레드(clone, futex)와 pigz 2.8 | [13단계](docs/stages/stage-13.md) |
| 14 | [`11608ce`](https://github.com/bgm5768/ferrox/tree/11608ce52ff121c38f792fd460e8de0c71e6ca95) | SMP, epoll, 서비스 관리자 svd, W^X·ASLR·SMEP·UMIP | [14단계](docs/stages/stage-14.md) |
| 15 | [`f45ea6b`](https://github.com/bgm5768/ferrox/tree/f45ea6b2d68c94a5e8460051ba19fb20a4fd06df) | 큰 커널 잠금(BKL) 쪼개기, 락 순서 검사기와 lockstat | [15단계](docs/stages/stage-15.md) |
| 16 | [`2d021b3`](https://github.com/bgm5768/ferrox/tree/2d021b37544637f55aabef173c2f6f654246ccb7) | CPU별 실행 대기열과 작업 훔치기 | [16단계](docs/stages/stage-16.md) |
| 17 | [`c2ecdf0`](https://github.com/bgm5768/ferrox/tree/c2ecdf0f7ceb4a655740663985f9fa870427162d) | TCP 연결별 네트워크 락과 소켓별 깨우기 | [17단계](docs/stages/stage-17.md) |
| 18 | [`c77b666`](https://github.com/bgm5768/ferrox/tree/c77b666b0cb5306f0280e5cfa645bcd036961ad4) | virtio-net과 패킷 분산 | [18단계](docs/stages/stage-18.md) |
| 19 | [`e1177a9`](https://github.com/bgm5768/ferrox/tree/e1177a91da892aaabf7a9913ff4a3ea95ab20040) | 리눅스 기본 명령어: BusyBox와 ash, tty, 권한, 링크, /proc | [19단계](docs/stages/stage-19.md) |
| 20 | [`8a60121`](https://github.com/bgm5768/ferrox/tree/8a60121784d324b3f3427e9dc6722949d39e76fa) | 로그인, root, setuid, `su`, `sudo`, 진짜 bash, nano, `man`, 가상 터미널, AF_UNIX 소켓 | [20단계](docs/stages/stage-20.md) |
| 21 | [`a408edf`](https://github.com/bgm5768/ferrox/tree/a408edf2c2fc985c410b686e8852ad02d93f3063) | SSH 서버와 클라이언트(dropbear), scp와 SFTP, mbedTLS로 만든 HTTPS 서버, 모질라 루트 인증서를 쓰는 curl | [21단계](docs/stages/stage-21.md) |
| 22 | [`93e5368`](https://github.com/bgm5768/ferrox/tree/93e53687557288d0bbe00f8512d0738841f7ae65) | 펌웨어·부트로더 없이 켜기(PVH, QEMU microvm), 커널이 재는 부팅 시간과 메모리 | [22단계](docs/stages/stage-22.md) |
| 23 | [`e284cbd`](https://github.com/bgm5768/ferrox/tree/e284cbd8488f97930baa220a0d5b01e6ab3e52a8) | Firecracker 같은 microVM: virtio-mmio 네트워크, ACPI 없이 MP 표로 CPU 찾기, RTC 없이 켜기, 시리얼 콘솔 로그인, 명령줄 `ip=`·`ferrox.time=` | [23단계](docs/stages/stage-23.md) |
| 24 | [`e545181`](https://github.com/bgm5768/ferrox/tree/e5451818a6423678dfa91ac236328a3f838a3a60) | virtio-blk 디스크(PCI·virtio-mmio)로 microVM에서도 `/disk`에 파일 남기기, ATA와 virtio-blk를 한 디스크 층으로, ACPI 없이 `poweroff`로 VM 끝내기 | [24단계](docs/stages/stage-24.md) |
| 25 | [`dc16751`](https://github.com/bgm5768/ferrox/tree/dc16751e47efbee3bb86886ffba03d6e081db527) | PIT·PIC 없는 기계(Cloud Hypervisor 같은)에서 켜기: 로컬 APIC 타이머, I/O APIC 인터럽트, PIT 없이 TSC 재기, ACPI FADT로 `poweroff` | [25단계](docs/stages/stage-25.md) |
| 26 | [`f987b64`](https://github.com/bgm5768/ferrox/tree/f987b641cda7d357606e657b85c704a68a30907d) | 동적 링크: 커널이 musl 로더 `/lib/ld-musl-x86_64.so.1`을 함께 올리고, `/lib`의 공유 라이브러리, `dlopen`, `ldd`, setuid 프로그램의 `AT_SECURE` | [26단계](docs/stages/stage-26.md) |
| 27 | [`f8ce86a`](https://github.com/bgm5768/ferrox/tree/f8ce86a1a40a43d4b6ae4bcf88b86eafa7d81f50) | git 2.43과 Python 3.12(sqlite3, ctypes, asyncio, multiprocessing)를 고치지 않고 돌려요. 진짜 공유 메모리: `mmap`의 `MAP_SHARED`, 프로세스 사이 futex, `/dev/shm` | [27단계](docs/stages/stage-27.md) |
| 28 | [`163d197`](https://github.com/bgm5768/ferrox/tree/163d1978f10295b5a46ceb67fc293d33eee12e0d) | GNU coreutils 9.7(`ls`, `cp`, `sort`, `date`, `df` 등 90여 개)을 프로그램 하나와 이름마다 링크로, 커널에 `eventfd`, `/proc/self/mountinfo` | [28단계](docs/stages/stage-28.md) |
| 29 | [`256b398`](https://github.com/bgm5768/ferrox/tree/256b398488e1af67c91516765bd1d1241c11dc35) | 호스트 시계에 맞추기: `ferrox.ntp=`로 부팅 때 `sntp`와 `ntpd`, `adjtimex`·`clock_adjtime`, 나노초 시계, KVM에서 kvmclock 벽시계 | [29단계](docs/stages/stage-29.md) |
| 30 | [`cf9f88e`](https://github.com/bgm5768/ferrox/tree/cf9f88e0d489f35e4cd6dc7eff44cbe982c7af56) | 커널이 남기는 기록: 실행·파일 바꾸기·네트워크 접속을 JSON 한 줄씩, `/proc/audit`와 두 번째 시리얼 포트로 VM 바깥에, 끌 수 없음 | [30단계](docs/stages/stage-30.md) |
| 31 | [`79795b3`](https://github.com/bgm5768/ferrox/tree/79795b3a83e1c22f5d3886651544615aee4c2dd0) | Python·git·pip에 TLS: Python 안 OpenSSL 3.5(`ssl`, `urllib` https), git https clone, pip 24.0, `openssl` 명령 | [31단계](docs/stages/stage-31.md) |
| 32 | [`c1f005a`](https://github.com/bgm5768/ferrox/tree/c1f005a0bfce84ae7da7ea6c153b6c658f00b470) | 디스크를 루트로(`root=/dev/vda`, initrd 없이, 바꾼 것이 재부팅 뒤에도 남음), `mount`·`umount`(tmpfs, bind, 읽기 전용 다시 마운트, `vda`·`vdb`… 디스크 여러 개), 더 큰 블록 캐시와 미리 읽기 | [32단계](docs/stages/stage-32.md) |
| 33 | [`d1e89ef`](https://github.com/bgm5768/ferrox/tree/d1e89ef94dbbd2872c935e0c040cd4474efa6f7a) | 메모리가 모자랄 때와 자원 한도: 가장 많이 쓰는 프로세스를 끝내는 OOM killer(`oom_score_adj`, `dmesg`·감사 기록), 주소 공간·열린 파일·파일 크기·CPU 시간·프로세스 수 `setrlimit`·`prlimit64` 한도, `/proc/<pid>/limits` | [33단계](docs/stages/stage-33.md) |
| 34 | [`3e58f09`](https://github.com/bgm5768/ferrox/tree/3e58f09147cfac4c021902d58e770bdaffa8324b) | 이벤트 루프와 여러 프로세스 프로그램을 위한 리눅스 시스템 호출: `timerfd`, `signalfd`, `inotify`, `memfd_create`, `waitid`, `preadv`·`pwritev`, `copy_file_range`, `close_range`, System V 공유 메모리·세마포어·메시지 큐(`ipcs`, `/proc/sysvipc`) | [34단계](docs/stages/stage-34.md) |
| 35 | [`0fc908c`](https://github.com/bgm5768/ferrox/tree/0fc908cc3155ad3992847b8e6b586f7b0e7e364b) | IPv6: 링크 로컬·SLAAC 주소, 이웃 찾기, `ping6`, 이중 스택과 `IPV6_V6ONLY`를 지원하는 `AF_INET6` TCP·UDP 소켓, `/proc/net/if_inet6`, `ip -6` | [35단계](docs/stages/stage-35.md) |
| 36 | [`b963c93`](https://github.com/bgm5768/ferrox/tree/b963c93856ae92bfd8165abd4bca0a62aa06f4b9) | `/sys`(CPU, 네트워크 카드와 통계, 디스크, 시계 칩), `/dev/rtc0`과 `hwclock` | [36단계](docs/stages/stage-36.md) |
| 37 | [`83741c3`](https://github.com/bgm5768/ferrox/tree/83741c320a47a412172ccaecf31dd31f5a675afb) | 한글 화면: UTF-8 콘솔, GNU Unifont(약 6만 자), musl `wcwidth`와 같게 세는 두 칸 넓은 글자, `/proc/console`, `iutf8` | [37단계](docs/stages/stage-37.md) |
| 38 | [`4dd65a9`](https://github.com/bgm5768/ferrox/tree/4dd65a916140f488dc901e20b36a45589a8c79ae) | 프로세스별 권한: 세션마다 정책 파일 하나로 읽고 쓸 경로, 실행할 프로그램, 접속할 주소와 포트를 정하고 커널이 지킴(root도 못 뗌), `sandbox`, 웹 서버는 `www-data`로 | [38단계](docs/stages/stage-38.md) |
| 39 | [`69d7496`](https://github.com/bgm5768/ferrox/tree/69d749688b0fb99a848c42859df137b00fce841c) | 두 가지 이미지: 핵심판(BusyBox와 Ferrox 도구, 루트 파일 2.53 MB)과 전체판, 핵심판용 큰 프로그램 서명 패키지(`pkg`), 시험 프로그램은 시험판에만, `tools/size_report.py` | [39단계](docs/stages/stage-39.md) |
| 40 | [`cba54eb`](https://github.com/bgm5768/ferrox/tree/cba54eb593b0d0e395efc271d9e45b9eea365bac) | 메모리: 커널 힙은 필요할 때 늘고, 큰 조각은 메모리를 돌려주고, 램디스크 파일은 제자리에서 읽고, `/tmp`는 RAM 절반까지. 핵심판 48 MB, 전체판 128 MB에서 켜짐 | [40단계](docs/stages/stage-40.md) |
| 41 | [`7b7c324`](https://github.com/bgm5768/ferrox/tree/7b7c3241c2fb3bbddd2955c37ed9f2adced2f7ed) | 리눅스 기본: 부팅 때 syslogd·klogd·crond(`/var/log/messages`, crontab), IANA 시간대 자료(`/usr/share/zoneinfo`), 커널 명령줄 `ferrox.tz=` | [41단계](docs/stages/stage-41.md) |
| 42 | [`eced62f`](https://github.com/bgm5768/ferrox/tree/eced62fbed980110bbc297a1f66f705892fe5003) | 배포 파일: 커널이 푸는 xz 램디스크, release 커널 1.50 MB(한글·라틴만 남긴 글꼴, 전체 글꼴은 전체판 램디스크에), microVM용 커널·램디스크 두 파일(핵심판 2.57 MB)과 BIOS·UEFI로 켜지는 ISO(핵심판 3.61 MB), `tools/mkdist.py` | [42단계](docs/stages/stage-42.md) |
| 43 | [`d6440d7`](https://github.com/bgm5768/ferrox/tree/d6440d7769a9366a9b17e29abc2e92158d16a97d) | `chroot`, 파일 통째 잠금(`flock`), 알파인 `apk`가 쓰는 시스템 호출, 커널이 진짜 경로로 기억하기. 진짜 `apk`로는 아직 못 해 봤어요 | [43단계](docs/stages/stage-43.md) |
| 44 | [`970010b`](https://github.com/bgm5768/ferrox/tree/970010b5a2ea53d317f17620cb8ac727689f4fc3) | 빠른 부팅: 자가 시험은 달라고 할 때만, 짧아진 타이머 재기, 뒤에서 하는 DHCP, 빨라진 xz 풀기. 디스크에 쓰는 동안 시계가 느려지지 않아요 | [44단계](docs/stages/stage-44.md) |
| 45 | [`ea0c7ea`](https://github.com/bgm5768/ferrox/tree/ea0c7ea65680e6010bcb32ca22568202a06d5fed) | 중복 없애기: OpenSSL·libcurl·zlib을 한 벌로, 같은 라이브러리의 페이지를 프로세스끼리 나눠 쓰기, 전체판 50.6 MB → 42.7 MB, 메모리가 바닥나면 많이 쓴 프로그램만 끝내기 | [45단계](docs/stages/stage-45.md) |
| 46 | [`4d8fddd`](https://github.com/bgm5768/ferrox/tree/4d8fdddd05c61eec617fb65aa951ea1cab9fc9d7) | 리눅스 호환 재기: 우분투 24.04 프로그램 50개를 고치지 않고 돌려 48개가 리눅스와 같은 답, 시스템 호출 전체 표([SYSCALLS.md](docs/SYSCALLS.md)). glibc 프로그램의 스레드, gdb, 한도와 권한, 큰 폴더, 태스크 1,024개를 고쳤어요 | [46단계](docs/stages/stage-46.md) |
| 48 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | 리눅스 기능 더하기: `seccomp`, 마운트·IPC 이름 공간, `ptrace`(strace, gdb), POSIX 타이머와 메시지 큐, `pidfd`, 확장 속성 | [48단계](docs/stages/stage-48.md) |
| 50 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | 방금 한 명령 되돌리기: 명령마다 파일에서 바꾼 것을 커널이 적어 두고, `undo`로 되돌리고 `undo redo`로 다시 해요 | [50단계](docs/stages/stage-50.md) |
| 51 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | 서명된 프로그램만 실행: `off`·`log`·`enforce`를 VM 전체나 작업 하나(`sandbox -S`)에 걸어요. 서명 없는 기계어는 어느 길로도 못 돌아요 | [51단계](docs/stages/stage-51.md) |
| 52 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | 비밀키는 호스트에: 내 컴퓨터의 프록시가 허락한 요청에만 진짜 API 키를 넣고, VM은 대역 토큰만 봐요 | [52단계](docs/stages/stage-52.md) |
| 53 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | 호스트에서 vsock으로 VM 다루기: 파이썬 SDK와 `ferrox` 명령으로 프로그램 돌리기, 파일 옮기기, 되돌리기. 네트워크가 없어도 돼요 | [53단계](docs/stages/stage-53.md) |
| 54 | [`8069cab`](https://github.com/bgm5768/ferrox/tree/8069cabde5d1ef1dcf4b1b4f9c2ed06f149de859) | 디스크 쓰기 빠르게: `/disk`에 쓴 내용을 메모리에 모았다가 1초쯤 뒤에 큰 요청으로 내보내고, IDE 디스크는 DMA를 써요. 4 MiB 쓰기가 초당 1.3 MB에서 약 22 MB가 됐고, 크게 쓰는 동안에도 다른 프로그램이 돌아요. `fsync`와 `O_SYNC`를 파일마다 지켜요 | [54단계](docs/stages/stage-54.md) |
| 55 | [`314bc92`](https://github.com/bgm5768/ferrox/tree/314bc9204476e076c52c29cf418b79ff0233d550) | 전원이 나가도 안 깨지는 파일: 저널이 있어서 `/disk`의 이름과 폴더를 바꾸는 일은 다 되거나 하나도 안 돼요. 되돌리기 기록도 디스크에 남아서 껐다 켜거나 갑자기 꺼져도 `undo`가 되고, 도중에 끊긴 명령은 `undo list`에 표시돼요 | [55단계](docs/stages/stage-55.md) |

더 읽을거리: [락 설계](docs/LOCKING.md) · [로드맵](docs/ROADMAP.md)

## 의견 보내기

버그, 질문, 아이디어 모두 [이슈](https://github.com/bgm5768/ferrox/issues)에 남겨 주세요. 재미있게 보셨다면 ⭐ 하나가 다른 사람이 찾는 데 도움이 돼요.

## 라이선스

Ferrox의 코드는 [MIT 라이선스](LICENSE)예요. 아래에 적은 다른 사람의 코드는 여기에 들어가지 않고, 각자의 라이선스를 그대로 따라요.

### 함께 들어 있는 다른 사람의 코드

고치지 않은 원래 소스나 그 소스로 만든 파일이에요.

- **BusyBox 1.36.1** (`c/busybox/busybox`): GNU GPL 버전 2. 소스 위치와 설정 파일, 만드는 방법은 `c/busybox/`에 있어요.
- **Lua 5.4.6** (`c/lua/`, `c/prebuilt/lua`): MIT 라이선스, Copyright © 1994–2023 Lua.org, PUC-Rio. 전문은 `c/lua/src/lua.h` 끝에 있어요.
- **pigz 2.8과 zlib 1.3.1** (`c/pigz/pigz`): zlib 라이선스. 자세한 내용은 `c/pigz/README.md`에 있어요.
- **GNU bash 5.3과 GNU nano 9.3** (`c/ports/bin/`): GNU GPL 버전 3 이상. nano 안에 ncurses 6.5(MIT/X11)가 들어 있어요. 소스 위치와 만드는 방법은 `c/ports/`에 있어요.
- **mandoc 1.14.6과 sudo 1.9.17p2** (`c/ports/bin/`): ISC 라이선스(일부 BSD, zlib). mandoc 안에 zlib 1.3.1이 들어 있어요. `c/ports/README.md`를 보세요.
- **dropbear 2026.95, OpenSSH 10.2p1의 sftp-server, mbedTLS 3.6.7, curl 8.23.0** (`c/ports/bin/`): MIT 형식(dropbear, curl), BSD(sftp-server), Apache-2.0(mbedTLS). 루트 인증서 묶음은 모질라 목록(MPL 2.0)에서 만들어요. `c/ports/README.md`를 보세요.
- **글꼴** (`kernel/src/font.rs`): `kernel/src/FONT-LICENSE.txt`를 보세요.
- **Unifont** (`c/fonts/unifont.bin`, 37단계; 커널 안의 한글·라틴 부분은 `kernel/src/unifont-ko.bin`, 42단계): GNU Unifont 15.1.01 글자 모양, SIL Open Font License 1.1이에요. `c/fonts/UNIFONT-LICENSE.txt`(`kernel/src/UNIFONT-LICENSE.txt`와 같아요)를 보세요. 글자 폭 표는 musl(MIT)에서 왔어요. `kernel/src/WCWIDTH-LICENSE.txt`를 보세요.
