[← 단계 목록](README.md) · [38단계 →](stage-38.md)

# 39단계: 핵심판·전체판 두 가지 이미지

Ferrox를 Tiny Core보다 작고 빠르게 만드는 계획(39~47단계)의 첫 단계예요. 이미지를 두 가지로 나눴어요. **핵심판**은 BusyBox, Ferrox 도구, musl 로더만 담아서 램디스크가 2.53 MB예요. **전체판**은 38단계까지의 것을 모두 담아요. 핵심판에서는 Python, git, OpenSSL 같은 큰 프로그램을 서명된 `pkg` 패키지로 받아 `/disk`에 깔아요. 시험에만 쓰는 프로그램 32개(`chello`, `cthread`, `csched`, `forktest` ...)는 두 배포 이미지에서 빼고 시험판에만 넣어요.

```
$ MYOS_PROFILE=core cargo run -- bios
...
root@ferrox:~# cat /etc/ferrox/edition; readlink /bin/ls; command -v python3 || echo "no python3 yet"
core
/bin/busybox
no python3 yet
root@ferrox:~# pkg repo 10.0.2.2 8080; pkg update; pkg install python
...
will install 2 package(s), 23210 KiB: ca-certs 2026.11.30 python 3.12.3
[1/2] ca-certs 2026.11.30: downloading 167621 bytes ... sha256 ok, installed (1 file)
[2/2] python 3.12.3: downloading 23598410 bytes ... 0%..10%..20%..(생략)..90%..sha256 ok, installed (16 files)
root@ferrox:~# python3 -c 'import sys, ssl; print(sys.prefix, ssl.OPENSSL_VERSION)'
/disk OpenSSL 3.5.5 27 Jan 2026
```

## 크기: Tiny Core 17.0과 견주기

`tools/size_report.py --release`로 쟀어요(release 커널, 압축은 xz -9e). Tiny Core는 17.0(2026년 2월 10일)의 공식 미러 목록에 적힌 크기 그대로예요(MiB). Ferrox는 MB(100만 바이트)로 적었어요.

| | Ferrox 핵심판 | Ferrox 전체판 | Tiny Core 17.0 |
|---|---|---|---|
| 램디스크(루트 파일) | 2.53 MB, xz 1.07 MB | 47.96 MB, xz 17.32 MB | rootfs64.gz 3.5 MiB(+ 드라이버 modules64.gz 13.7 MiB) |
| 커널 | strip 3.65 MB, xz 1.05 MB(둘이 같아요) | | vmlinuz64 7.1 MiB |
| 커널 + 램디스크, 압축 | **2.12 MB** | **18.37 MB** | Core ISO(x86) 19.5 MiB, CorePure64 ISO 24.7 MiB |
| 디스크 이미지(BIOS, 압축 안 함) | 8.88 MB | 53.97 MB | |

- 핵심판의 압축 크기 2.12 MB는 Core ISO의 9.7분의 1이에요. Tiny Core도 드라이버 모듈을 빼고 커널+rootfs64만 세면 약 10.6 MiB라, 공평하게 견줘도 5.2배 작아요.
- 전체판(Python, git, OpenSSL, bash, GNU coreutils, ssh, sudo, man 포함)도 압축하면 18.37 MB로 CorePure64 ISO보다 작아요.
- 지금 배포하는 파일은 압축하지 않은 디스크 이미지예요. 커널과 압축 램디스크 두 파일로 내보내는 일(microVM용)과 PC용 ISO는 41단계에서 해요. 위 "커널 + 램디스크, 압축"은 그때 받을 크기예요.

핵심판 램디스크 안(458 항목):

| 묶음 | 크기 |
|---|---|
| busybox | 1.22 MB |
| musl loader | 0.73 MB |
| ferrox tools | 0.52 MB |
| config and docs | 0.03 MB |

전체판 램디스크에서 큰 것(550 항목):

| 묶음 | 크기 |
|---|---|
| python | 23.60 MB |
| git | 6.07 MB |
| openssl | 5.89 MB |
| man | 1.53 MB |
| curl | 1.45 MB |
| coreutils | 1.45 MB |
| sudo | 1.32 MB |
| busybox | 1.22 MB |
| bash | 1.16 MB |
| ssh | 0.77 MB |
| musl loader | 0.73 MB |
| tlsd | 0.72 MB |
| nano | 0.70 MB |
| ferrox tools | 0.52 MB |

## 부팅 시간과 메모리

`tools/boot_time.py microvm`(QEMU microvm, KVM 없음, 5번 중앙값, 두 차례)으로 쟀어요. 커널은 디버그 빌드예요(`cargo run`의 기본값).

| | 핵심판 | 전체판 |
|---|---|---|
| 로그인 화면까지 | 0.43, 0.40초 | 0.72, 0.76초 |
| 커널 시간(커널에 들어와서 첫 프로그램까지) | 373, 355 ms | 650, 718 ms |
| 켤 때 쓰는 메모리 | 193.7 MiB | 193.7 MiB |

- 핵심판은 램디스크가 작아서 커널이 램디스크를 힙으로 복사하고 파일을 펴는 시간이 거의 사라져요. 그래서 로그인이 약 0.3초 빨라요.
- 메모리는 둘이 같아요. 커널이 켤 때 힙 192 MiB를 한꺼번에 잡기 때문이에요. 이건 40단계(힙을 필요할 때 늘리기, 램디스크를 복사하지 않기)에서 고쳐요. 목표는 핵심판 48 MB, 전체판 128 MB에서 켜지기예요.

## 39단계에서 한 것

### 이미지 셋: 핵심판, 전체판, 시험판 (`build.rs`)

`build.rs`는 예전처럼 모든 파일을 한 목록에 모은 다음, 거기서 세 가지 램디스크를 만들어요.

| 램디스크 | 무엇 | 언제 |
|---|---|---|
| `initrd-full.img` | 모든 것 - 시험 프로그램 | 언제나. 보통의 `cargo run`이 켜요 |
| `initrd-core.img` | BusyBox, Ferrox 도구(`pkg`, `svd`, `svc`, `sandbox`, `sntp`, `cepoll`, `fsh`, `http`, `login`), musl 로더, 설정 | 언제나. `MYOS_PROFILE=core`로 켜요 |
| `initrd-test.img` | 모든 것(시험 프로그램 포함) | `MYOS_TEST_IMAGE=1`일 때. 전체판 자리에 들어가요. `tools/run_tests.py`가 켜요 |

- 디스크 이미지도 두 벌이에요. `my_os-uefi.img`·`my_os-bios.img`(전체판)와 `my_os-core-uefi.img`·`my_os-core-bios.img`(핵심판). 커널 파일과 PVH용 `ferrox-vmlinux`는 하나예요.
- 실행기(`src/main.rs`)는 `MYOS_PROFILE=core`면 bios, uefi, pvh, microvm 어디서나 핵심판을 켜요. `cargo run -- images`는 두 벌의 경로를, `cargo run -- images list`는 도구가 읽는 `이름=경로` 줄을 보여 줘요.
- `TEST_PROGRAMS`(시험 프로그램 목록)와 `FULL_ONLY`(핵심판에서 뺄 큰 프로그램과 그 설정)는 `build.rs` 맨 아래에 있어요.
- 핵심판에서 고쳐 쓰는 것:
  - 빠진 프로그램을 가리키던 링크(`/usr/bin/man`, `/usr/bin/bash`, `/bin/ls -> /usr/bin/coreutils` ...)를 지우고, GNU coreutils가 맡던 이름(`ls`, `sort`, `date` ...)은 다시 BusyBox에 이어요. `bash`라는 이름만은 BusyBox에 주지 않고 bash 패키지 몫으로 남겨요.
  - `/etc/passwd`의 로그인 셸 `/bin/bash`를 `/bin/sh`(ash)로, `/etc/shells`에서 bash를 빼요.
  - 서비스 목록에서 ssh, https 줄을 빼요(dropbear, tlsd가 없어요). web(cepoll), www(busybox httpd), time(sntp)은 그대로예요.
  - `/etc/ssl/certs/ca-certificates.crt`, `/etc/ssl/cert.pem`, `/etc/ssl/openssl.cnf`, `/etc/gitconfig`는 `/disk/etc/...`를 가리키는 링크예요. 패키지가 `/disk`에 깔면 curl, git, Python, openssl이 늘 보던 자리에서 찾아요.
  - `/etc/ferrox/edition`에 `core`(전체판은 `full`)를 적고, 인사말(`/etc/motd`)이 핵심판에 맞게 바뀌어요.
- uname은 `39.0-ferrox`예요.

### 큰 프로그램은 패키지로 (`ports/`, `tools/pkgtool.py ports`)

`ports/`에 조리법 9개를 새로 만들었어요. `python3 tools/pkgtool.py ports`가 모두 만들어 서명하고 `repo-ports/`에 색인까지 만들어요(`--out`, `--key`는 다른 명령과 같아요).

| 패키지 | 버전 | 크기 | 들어 있는 것 |
|---|---|---|---|
| bash | 5.3 | 1.16 MB | GNU Bash shell |
| ca-certs | 2026.11.30 | 0.17 MB | Mozilla root certificates for curl, git and Python (TLS) |
| curl | 8.23.0 | 1.45 MB | curl, transfers files with http, https, ftp |
| git | 2.43.0 | 6.07 MB | git version control, with https (git-remote-http) |
| lua | 5.4.6 | 0.35 MB | Lua 5.4 interpreter |
| nano | 9.3 | 0.70 MB | GNU nano text editor |
| openssl | 3.5.5 | 5.89 MB | openssl command (keys, certificates, s_client) |
| pigz | 2.8 | 0.26 MB | parallel gzip (uses every CPU) |
| python | 3.12.3 | 23.60 MB | Python 3.12 with its standard library and pip |

- 패키지는 `/disk` 아래에만 깔 수 있고(9단계부터의 규칙), 링크를 담을 수 없어요. 그래서 `python`, `python3.12`, `git-remote-https`, `git-upload-pack` 같은 둘째 이름은 `exec`만 하는 작은 셸 스크립트예요.
- `python3`는 자기 자리(`/disk/bin`)의 한 단계 위에서 `lib/python312.zip`을 찾아서 `sys.prefix`가 `/disk`가 돼요. 따로 설정할 것이 없어요. pip도 `/disk/lib/python3.12/site-packages`에서 돌아요.
- git은 `PATH`(`/disk/bin`)에서 `git-remote-https`를 찾아 https로 clone해요.
- 인증서는 `ca-certs` 패키지 하나에 있고, curl·git·python·openssl 패키지가 이것을 의존성으로 함께 깔아요.

### 같이 고친 것

- **`pkg`가 큰 패키지를 받아요.** 받을 수 있는 크기를 1 MiB에서 64 MiB로 올렸어요. `Content-Length`를 보고 한 번에 자리를 잡고, 머리말만 앞에서 지워서(예전에는 몸통을 통째로 복사했어요) 23 MB짜리 Python 패키지를 받을 때 잠깐 쓰는 메모리가 두 배쯤 줄었어요. 4 MiB가 넘으면 진행률을 10% 단위로만 찍어요.
- **우리 OS 프로그램의 힙 한도** 16 MiB를 256 MiB로 올렸어요(리눅스식 `brk`와 같아요). 23 MB를 메모리에 받아 SHA-256과 서명을 확인한 뒤 푸는 `pkg`가 16 MiB에서 멈췄어요.
- **IDE 디스크에서 큰 파일 읽기**(32단계부터 있던 버그): 블록 캐시가 이어진 블록 32개(256섹터)를 한 번에 미리 읽는데, ATA 명령 하나는 255섹터까지라 `OutOfRange`(I/O error)가 났어요. 다시 켠 뒤 `/disk`의 48 KiB(직접 블록 12개)보다 큰 파일을 처음 읽으면 거기서 멈췄어요. 전체 시험은 `/disk`에 그렇게 큰 파일을 둔 적이 없어서 몰랐어요. `blockdev.rs`가 ATA 읽기·쓰기를 128섹터씩 나눠요. virtio-blk는 그대로예요.

### 크기 재는 도구 (`tools/size_report.py`)

```
python3 tools/size_report.py              # 빌드하고 표로
python3 tools/size_report.py --release    # release 커널로(배포 크기)
python3 tools/size_report.py --json       # 시험과 다른 도구가 읽는 모양
python3 tools/size_report.py --files core # 핵심판 램디스크의 파일, 큰 것부터
```

램디스크 파일을 직접 열어 파일마다 묶음(python, git, openssl, busybox, Ferrox 도구, 시험 프로그램 ...)으로 나누고, 램디스크와 strip한 커널을 xz·gzip으로 압축해 보고, Tiny Core 숫자와 나란히 보여 줘요. 다음 단계부터 단계마다 이 숫자를 남겨요.

## 39단계에서 바뀐 것 한눈에

| 무엇 | 어디 | 써 보기 |
|---|---|---|
| 세 가지 램디스크, 두 벌의 디스크 이미지 | `build.rs`(`without_test_programs`, `core_profile`, `TEST_PROGRAMS`, `FULL_ONLY`) | `cargo run -- images` |
| 핵심판으로 켜기 | `src/main.rs`(`MYOS_PROFILE`) | `MYOS_PROFILE=core cargo run` |
| 핵심판용 패키지 조리법 9개 | `ports/*/package.txt`, `tools/pkgtool.py`(`ports`, `@c/이름`) | `python3 tools/pkgtool.py ports` |
| 큰 패키지 받기 | `user/src/bin/pkg/main.rs`, `user/src/httpget.rs`, `kernel/src/process.rs`(`HEAP_MAX`) | `pkg install python` |
| IDE 디스크 큰 읽기 | `kernel/src/blockdev.rs` | 다시 켠 뒤 `wc -c /disk/bin/git` |
| 크기 보고서 | `tools/size_report.py` | `python3 tools/size_report.py --release` |
| 시험 | `tools/run_tests.py`(`stage39_images`, `core_main`) | `python3 tools/run_tests.py core bios` |

## 시험

시험 36개를 더해서 431개가 됐어요. 전체 시험(`python3 tools/run_tests.py`)은 이제 시험판으로 켜요(`MYOS_TEST_IMAGE=1`).

- 이미지 시험 8개(전체 시험과 핵심판 시험 둘 다에서 돌아요): 핵심판 램디스크가 2.6 MB 이하, 핵심판에 BusyBox·Ferrox 도구·musl 로더가 있고 큰 프로그램은 없음, 전체판에는 큰 프로그램이 다 있음, 두 배포 램디스크에 시험 프로그램이 없음, 시험판은 전체판에 시험 프로그램만 더한 것, 핵심판의 링크가 모두 있는 곳(또는 `/disk`)을 가리킴, 핵심판의 `ls`·`sort`·`date`가 BusyBox.
- 핵심판 시험 `python3 tools/run_tests.py core [bios|uefi|pvh]`(28개 더): 핵심판으로 켜서
  - `edition`이 core, uname 39.0, root와 user의 셸이 `/bin/sh`, `ls`가 BusyBox, 큰 프로그램이 없음, 파이프와 디스크, ping, 서비스 셋(web, www, time)이 돌고 호스트에서 web·www에 닿음.
  - 시험 키로 서명한 ports 저장소에서 `pkg install python`(ca-certs가 먼저), `/disk`의 python3로 json·sqlite3·ssl·hashlib·ctypes, ssl이 인증서 112개를 찾음, pip 24.0, `pkg install git`과 git init·commit·log(기본 가지 main), curl·openssl·bash·nano·lua·pigz를 깔고 돌리기, `pkg list`에 9개.
  - 다시 켠 뒤에도 python3·git이 돌고(위 IDE 디스크 버그를 이 시험이 찾았어요), `pkg remove python`이 python3를 지움.
  - 핵심판과 전체판이 microvm(PVH)에서 로그인까지 켜짐.

## 테스트 결과

| 실행 | 결과 |
|---|---|
| 핵심판 BIOS, UEFI, PVH | 36/36 셋 다(BIOS는 마무리하며 다시 돌려 36/36) |
| 전체판 UEFI, 4 CPU | 362/362 |
| 전체판 UEFI, 1 CPU | 362/362 |
| 전체판 PVH, 4 CPU | 353/353(화면 확인 9개는 PVH에서 건너뜀) |
| 전체판 BIOS, 1 CPU | 360/362(시계 맞추기 2개: 알려진 흔들림) |
| 전체판 BIOS, 4 CPU | 351/362 → 다시 돌려 361/362. 첫 실행은 `clinux`의 30 ms 타이머가 27 ms에 울려 같은 프로그램 묶음 10개가 함께 실패했고, 다시 돌리니 `clinux`는 모두 통과하고 `csched` CPU 나눠 쓰기 하나만 실패했어요(이 컴퓨터에서 30단계부터 흔들리던 시험) |

## 아직 안 되는 것

- 메모리는 줄지 않았어요. 핵심판도 켤 때 193.7 MiB를 써요(40단계).
- 배포 파일은 아직 압축하지 않은 디스크 이미지예요(핵심판 BIOS 이미지 8.88 MB 중 대부분은 디버그 커널과 빈 자리예요). 커널+압축 램디스크 두 파일과 ISO는 41단계예요.
- sudo, ssh(dropbear, sftp-server), tlsd, man(mandoc), GNU coreutils는 핵심판 패키지가 없어요. sudo는 setuid가, ssh·tlsd는 서비스 줄과 시작 스크립트가, man과 coreutils는 이름마다 링크가 필요한데, 패키지는 `/disk` 밖에 쓰지 못하고 링크와 setuid를 담지 못해요. 핵심판에서는 BusyBox의 `su`, `ls`, `man`(설명서 없음)을 써요.
- 패키지로 깐 bash를 로그인 셸로 쓰려면 `/etc/passwd`가 램디스크라 매번 `exec /disk/bin/bash -l`을 해야 해요.
- 패키지는 `/disk`에 깔려서, 디스크 없이 켠 핵심판(`MYOS_DISK=""`)에는 깔 수 없어요.
- `pkg`는 받은 패키지 전체를 메모리에 들고 SHA-256과 서명을 확인한 뒤 풀어요. 그래서 패키지 크기(Python은 23 MB)보다 메모리가 넉넉해야 해요.
- 패키지 저장소는 직접 띄워야 해요(`pkgtool.py serve repo-ports`). 공개 저장소와 공개 서명 키는 아직 없어요.
- 시험의 시계·CPU 나눠 쓰기 쪽 몇 개는 이 작업 컴퓨터(CPU 4개, KVM 없음)에서 가끔 흔들려요. 위 표를 보세요.
