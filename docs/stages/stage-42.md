[← 단계 목록](README.md) · [41단계 →](stage-41.md)

# 42단계: 압축한 램디스크, release 커널, PC용 ISO

[Tiny Core보다 작고 빠르게](../ROADMAP.md#e-더-작고-빠르게-tiny-core보다)의 4번이에요. 39단계의 "받는 크기 2.12 MB"는 커널과 램디스크를 각각 xz로 압축했을 때의 계산이었고, 실제로 내려받을 파일은 없었어요. 이제 커널이 xz로 압축한 램디스크를 스스로 풀고, release 커널이 1.50 MB로 줄었고, `tools/mkdist.py`가 microVM용 두 파일(커널, 램디스크)과 BIOS·UEFI로 켜지는 ISO를 만들어요. microVM 핵심판은 두 파일을 합쳐 **2.57 MB**로 로드맵의 목표(3 MB 이하)를 채웠어요. 핵심판 ISO는 3.61 MB로 Tiny Core의 Core ISO(19.5 MiB)의 약 5.7분의 1이에요.

```
$ python3 tools/mkdist.py
target/dist/ (release, 램디스크 xz)
  ferrox-42-vmlinux                 1498368 bytes     1.50 MB
  ferrox-42-core-initrd.xz          1067612 bytes     1.07 MB
  ferrox-42-full-initrd.xz         17952836 bytes    17.95 MB
  ferrox-42-core.iso                3610624 bytes     3.61 MB
  ferrox-42-full.iso               20625408 bytes    20.63 MB
  microVM 핵심판(커널 + 램디스크) 2.57 MB
```

## 42단계에서 한 것

### xz로 압축한 램디스크 (`kernel/src/xz.rs`, `kernel/src/main.rs`)

- 커널이 xz 파일을 직접 풀어요. 외부 크레이트 없이 새로 쓴 디코더예요(커널의 외부 크레이트는 여전히 `bootloader_api` 하나).
  - xz 겉모양: 스트림 머리·꼬리, 블록 여러 개, 스트림 이어 붙이기와 0 채움, 블록 머리의 크기와 목차(index) 대조.
  - 필터는 LZMA2만 받아요(BCJ·delta는 오류). 검사값은 CRC32나 CRC64여야 하고 꼭 확인해요. 검사값이 없거나(none) 확인하지 않는 종류(SHA-256 등)는 받지 않아요.
  - 풀린 크기를 목차에서 먼저 읽어서, 출력 버퍼 하나에 바로 풀어요. 출력 버퍼가 LZMA의 사전(window) 노릇을 해서 따로 사전 메모리를 잡지 않아요.
- 부트로더나 VM 관리자가 준 램디스크가 xz 머리(`FD 37 7A 58 5A 00`)로 시작하면, 커널이 힙에 풀린 크기만큼 버퍼를 잡아 풀고 그 버퍼로 램디스크를 만들어요. 40단계의 "제자리에서 읽기"는 그 버퍼에서 그대로 돼요. 압축하지 않은 램디스크는 전과 같아요.
- 풀린 크기 말고도 8 MiB가 남아야 풀어요. 모자라거나 파일이 망가졌으면 까닭을 적고 패닉해요(`not enough memory to unpack the xz initrd`, `the xz initrd is broken: xz: CRC32 mismatch` …).
- 시리얼에 `[ok] initrd: unpacked xz 1041 KiB -> 2476 KiB`, `[boot] xz initrd unpack: 250 ms`가 찍혀요.
- 호스트 시험 `tools/test_xz.py`: 같은 `xz.rs`를 호스트용으로 컴파일해서, 파이썬 `lzma`와 `xz` 명령이 만든 파일(9e·0, 블록 여러 개, lc/lp/pb 바꾸기, 스트림 두 개, 진짜 램디스크)을 풀어 원본과 견주고, 망가뜨린 파일 1,000여 개가 오류로 끝나는지 봐요. 1161개 통과, 실패 0이에요. 호스트에서 전체판 램디스크를 초당 55~65 MB로 풀어요.

### 스위치 `MYOS_INITRD_XZ=1` (`build.rs`, `src/main.rs`)

- `build.rs`가 `initrd-core.img`와 `initrd-full.img`의 xz판(`xz -9e --check=crc32`)을 만들어요. 내용이 같으면 다시 압축하지 않아요(전체판 xz -9e는 수십 초 걸려요).
- `MYOS_INITRD_XZ=1`이면 BIOS·UEFI 디스크 이미지, ISO, microvm·pvh의 `-initrd`가 xz 램디스크를 써요. `cargo run`과 자동 시험의 기본은 지금처럼 압축하지 않은 램디스크예요. KVM 없는 QEMU에서는 풀기가 느려서예요(아래 숫자).
- 배포 파일(`mkdist.py`)과 ISO는 늘 xz예요.

### release 커널을 작게 (`kernel/Cargo.toml`)

- release 설정: 커널 크레이트는 `opt-level = "s"`, `lto = "fat"`, `codegen-units = 1`, `strip = true`. core·alloc·compiler_builtins만 `opt-level = 3`이에요. 커널까지 통째로 `"s"`로 하면 `dd`의 시스템 호출 반복이 약 1.4배 느려졌는데, 표준 라이브러리만 3으로 두니 원래 빠르기로 돌아왔어요.
- 코드(.text)가 1.40 MB에서 0.74 MB로 줄었어요. debug 빌드는 그대로예요.
- 배포 파일은 언제나 release 커널이에요. 실행기(`cargo run`)와 자동 시험은 지금처럼 debug 커널을 써요.

### 한글·라틴만 남긴 커널 글꼴 (`kernel/src/unifont.rs`, `tools/mkfont.py`)

- 37단계에서 커널 안에 넣은 GNU Unifont 전체(2,040,638바이트, 59,902자)가 release 커널의 절반이 넘었어요.
- 이제 커널 안에는 한글(음절, 자모, 호환 자모)과 라틴(확장 A·B, IPA), 그리스, 키릴, 문장 부호, 화살표, 상자 선, 도형, CJK 문장 부호, 반각·전각 꼴만 남긴 `kernel/src/unifont-ko.bin`(510,494바이트, 15,249자)을 넣어요. `tools/mkfont.py --subset`이 전체 글꼴에서 골라 만들어요. 남긴 글자는 모양이 전체 글꼴과 바이트까지 같아요.
- 전체 글꼴은 `c/fonts/unifont.bin`으로 옮겼어요. 전체판 램디스크에 `/usr/share/consolefonts/unifont.bin`으로 들어가고, 커널이 켤 때 읽어서 바꿔 써요(`[ok] Console font: 59902 glyphs from /usr/share/consolefonts/unifont.bin`). 그래서 전체판은 37단계처럼 한자·가나·그림 글자가 다 보여요.
- 핵심판과 디스크 루트로 켠 경우(`root=`)는 커널 안 글꼴만 써서, 한자·가나·그림 글자는 U+FFFD로 보여요.
- 글꼴을 바꿀 때 머리, 쪽 번호표, 자리표를 먼저 검사해요. 바꾸기는 포인터 하나를 원자적으로 바꾸는 것이라, 다른 CPU가 그리는 중이어도 안전해요. 글꼴 파일은 켤 때 한 번만 읽어요.

### 배포 파일 (`tools/mkdist.py`)

- `python3 tools/mkdist.py`가 `MYOS_INITRD_XZ=1 cargo build --release`를 하고 `target/dist/`에 모아요: `ferrox-42-vmlinux`(strip한 PVH 커널, Firecracker·Cloud Hypervisor·QEMU microvm에 바로), `ferrox-42-core-initrd.xz`, `ferrox-42-full-initrd.xz`, `ferrox-42-core.iso`, `ferrox-42-full.iso`, `SHA256SUMS`.
- 버전은 `kernel/src/procfs.rs`의 `RELEASE`에서 읽어요. `--plain`(ISO에 압축 안 한 램디스크), `--no-build`, `--json`이 있어요.
- `tools/size_report.py`도 실제 배포 파일 크기를 함께 보여 줘요.

### PC용 ISO (`tools/mkiso.py`, `tools/isoboot.asm`)

- 파이썬 표준 라이브러리만으로 ISO 9660 파일을 써요. El Torito 부트 목록에 BIOS 항목과 UEFI 항목이 있어요. 같은 입력이면 같은 파일이 나와요.
- BIOS: 처음에는 부트로더의 BIOS 디스크 이미지를 "하드 디스크 흉내"로 넣었는데, SeaBIOS가 그 흉내 디스크에 int 13h 확장을 주지 않아서 부트로더 첫 단계가 멈췄어요(`!y`). 그래서 흉내 없는(no-emulation) 작은 부트 프로그램 `tools/isoboot.asm`(768바이트, nasm으로 만들어 `mkiso.py`에 넣음)을 썼어요. int 13h를 가로채서, ISO 안에 든 부트로더의 MBR·2단계·FAT를 512바이트 섹터의 하드 디스크처럼 보여 줘요.
- UEFI: BIOS와 같은 FAT 하나(`bootx64.efi`, 부트로더 3·4단계, 커널, 램디스크)를 UEFI 항목이 가리켜요. ISO 안의 보통 파일 `vmlinux`와 램디스크도 그 FAT 안의 같은 바이트를 가리켜서, 같은 내용이 두 번 들어가지 않아요. FAT가 32 MiB보다 크면 UEFI 항목의 개수 칸이 0이고 FAT는 ISO 끝에 있어요(OVMF에서만 확인).
- 실행기에 `cargo run -- iso`(BIOS, CD로), `cargo run -- iso-uefi`(OVMF)를 더했어요. 지금 판(`MYOS_PROFILE`)의 이미지로 ISO를 만들어 켜요.
- release 디스크 이미지도 작아졌어요: 핵심판 BIOS 8.88 → 4.69 MB, UEFI 8.45 → 4.26 MB.

### 비평가·해커 점검에서 고친 것

이 단계부터 구현과 시험이 끝나면, 만들지 않은 에이전트 둘이 따로 봐요. 비평가는 목표와 숫자와 시험의 빈틈을, 해커는 새로 생긴 공격 면을 시험용 VM 안에서만 시도해요.

- **블록이 아주 많은 xz 파일로 부팅이 멈춤(해커, 고침)**: 블록마다 목차를 처음부터 다시 읽어서 블록 수의 제곱만큼 걸렸어요. 16바이트마다 블록을 끊은 1.2 MB 파일 하나로 TCG 부팅이 92초 멈췄다가 패닉했어요. 이제 블록 크기를 모아 두었다가 목차는 한 번만 읽어요. 블록 32,768개짜리 파일이 3초 안에 풀리는지 시험해요.
- **검사값 없는 xz는 망가진 내용도 받음(해커, 고침)**: 퍼저로 15만 번 바꿨을 때 원본과 다른데 통과한 것이 모두 검사값 none 파일이었어요. 이제 CRC32·CRC64만 받아요.
- **메모리를 거의 다 써도 풀기 시작함(비평가, 고침)**: 풀고 나서 엉뚱한 곳에서 메모리가 모자라 멈췄어요(전체판 80 MB). 이제 풀린 크기 + 8 MiB가 남는지 먼저 봐요.
- **ISO 부트 프로그램(둘 다, 고침)**: 32비트 레지스터 지키기(`pushad`), 흉내 디스크 크기를 넘는 읽기와 64비트 섹터 번호의 위쪽 절반은 오류, 0섹터를 읽었다는 답은 오류(끝없이 돌지 않게), 64 KiB 경계를 넘는 읽기는 나눠서, 읽은 섹터 수를 DAP에 돌려주기. 범위를 줄인 ISO로 시험해 보니 부트로더가 오류를 받고 멈췄어요(엉뚱한 곳을 읽지 않음).
- **문제없음으로 확인한 것**: xz 디코더 퍼징 약 95만 번(산술 넘침 검사를 켠 채)에 패닉·범위 밖 접근·2초 넘는 지연 0개. 망가진 램디스크(풀린 크기 1 TiB라고 적은 것, 바이트 하나 뒤집은 것, 반만 남긴 것)는 모두 까닭을 적고 패닉. 이상한 글꼴 3,000개를 넣어 봐도 패닉 0(검사를 통과한 것도 모양은 범위 안에서만 꺼냄). 보통 사용자는 글꼴 파일을 못 고치고, root가 바꿔도 커널은 다시 읽지 않아요.
- **비평가가 짚은 정직하지 않을 뻔한 숫자**: "받는 크기"를 39단계처럼 계산값으로 적지 않고 실제 배포 파일로 쟀어요(2.57 MB). "release 커널 기본"은 배포 파일의 기본이라는 뜻이고, 자동 시험은 아직 debug 커널이에요(아래 남은 것).

### 드물게 부팅이 멈추던 것 (고침)

CPU가 여러 개일 때 드물게 켜는 도중 멈췄어요(`bkl_set_depth`의 검사에 걸린 패닉). 인터럽트를 켜고 도는 커널 태스크가 "내 CPU 번호 읽기"와 "그 번호의 칸 바꾸기" 사이에 다른 CPU로 옮겨 가면, 큰 커널 잠금의 주인을 잘못 적었어요. 이제 그 사이에는 인터럽트를 꺼요(`kernel/src/smp.rs`, `kernel/src/lock.rs`). 문제가 잘 나게 만든 판으로 재면 고치기 전에는 39번 중 7번 멈췄고, 고친 뒤에는 53번 중 0번이에요. 보통 판은 188번 켜서 188번 다 켜졌어요.

### 사용자처럼 써 보고 고친 것

시험과 별개로, 만들지 않은 에이전트 하나가 VM에 로그인해서 평소처럼 써 봤어요(로그인, 파일, 압축, git, Python, ssh, 서비스, 시간대, 글꼴, 핵심판, xz 램디스크). 대부분 예전 단계부터 있던 문제였어요. 고친 것은 `stage42_user`로 시험해요.

- **전체판에서 이미 있는 파일을 `cp`·`mv`·`ln -sf`·`install`로 덮어쓰지 못함**: `open(O_PATH|O_DIRECTORY)`가 보통 파일에도 성공해서 coreutils가 대상을 폴더로 알았어요. 이제 `ENOTDIR`이에요.
- **127.0.0.1에만 묶은 서버가 eth0 주소로도 응답함**: 이제 TCP도 UDP도 묶은 주소로 온 것만 받고, `netstat`에도 그 주소가 보여요.
- **`svc stop`을 아무나 할 수 있음**: 조종을 UDP에서 유닉스 소켓 `/run/svd.sock`으로 옮기고, 커널이 알려 주는 상대 사용자(`SO_PEERCRED`)를 봐요. 상태는 누구나 보고, 켜고 끄기는 root만 해요.
- **`/dev/stdin`, `/dev/fd/N`이 파이프면 없는 파일이라고 함**: `echo q | cat /dev/stdin`, bash의 `diff <(...) <(...)`가 돼요.
- **`/proc/self/fd/N`을 열면 원래 번호를 나눠 씀**: 보통 파일은 리눅스처럼 새로 열어요. 읽는 자리와 권한이 따로이고, `O_TRUNC`가 되고, 지운 파일도 열려요.
- **이름 끝의 `/`를 무시함**: `mv file new/`와 `touch new/`는 이제 오류예요.
- `/etc/os-release`가 생겼고, 로그인 화면에 "Ferrox 21"이라고 나오던 것은 지금 버전을 보여 주고, 프롬프트의 `#`과 `$`가 `su`를 따라가요.

## 42단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| xz 디코더, 램디스크 풀기 | `kernel/src/xz.rs`, `kernel/src/main.rs`, `tools/test_xz.py`, `tools/xztest/` | `python3 tools/test_xz.py`, `MYOS_INITRD_XZ=1 cargo run -- microvm` |
| xz 램디스크·strip한 커널 만들기, 스위치 | `build.rs`, `src/main.rs` | `cargo run -- images list` |
| release 설정 | `kernel/Cargo.toml` | `cargo build --release` |
| 한글·라틴 글꼴, 전체 글꼴은 램디스크에 | `kernel/src/unifont.rs`, `kernel/src/unifont-ko.bin`, `c/fonts/unifont.bin`, `tools/mkfont.py`, `kernel/src/fs.rs` | `dmesg \| grep 'Console font'` |
| 배포 파일 | `tools/mkdist.py`, `tools/size_report.py` | `python3 tools/mkdist.py` |
| ISO | `tools/mkiso.py`, `tools/isoboot.asm`, `src/main.rs` | `MYOS_PROFILE=core cargo run -- iso` |
| 부팅 멈춤 고침 | `kernel/src/smp.rs`, `kernel/src/lock.rs` | CPU 4개로 되풀이해 켜기 |
| 써 보고 고친 것 | `kernel/src/linuxfs.rs`, `kernel/src/vfs.rs`, `kernel/src/net/`, `c/programs/svd.c`, `svc.c` | `stage42_user` |
| 시험 | `tools/run_tests.py` (`stage42_main`, `stage42_user`, `stage42_tests`) | `python3 tools/run_tests.py` |

## 잰 숫자

### 크기

| | 41단계 | 42단계 |
|---|---|---|
| release 커널(strip) | 3,665,320바이트 | 1,498,368바이트 |
| 핵심판 램디스크 | 2,535,755바이트 | 2,535,755바이트(xz 1,067,612) |
| 전체판 램디스크 | 48,525,313바이트 | 50,565,121바이트(xz 17,952,836, 전체 글꼴이 들어감) |
| microVM 핵심판으로 받는 것 | (파일 없음, 계산값 2.12 MB) | 커널 + 램디스크 xz **2.57 MB** |
| 핵심판 ISO | 없음 | 3,610,624바이트(3.61 MB, Core ISO 19.5 MiB의 약 5.7분의 1) |
| 전체판 ISO | 없음 | 20,625,408바이트(20.63 MB) |
| release 디스크 이미지(핵심판) | BIOS 8.88 MB, UEFI 8.45 MB | BIOS 4.69 MB, UEFI 4.26 MB |

### 부팅 시간

QEMU microvm, KVM 없음, 디버그 커널, 압축하지 않은 램디스크. 41단계 커널과 번갈아 쟀어요(`tools/boot_time.py microvm -n 5`, 5번 중앙값, 두 차례).

| | 41단계 | 42단계 |
|---|---|---|
| 핵심판 로그인까지 | 0.341초, 0.371초 | 0.379초, 0.344초 |
| 전체판 로그인까지 | 0.379초, 0.427초 | 0.363초, 0.386초 |
| 첫 프로그램을 띄울 때 쓰는 메모리 | 5.4 / 5.6 MiB | 5.4 / 5.6 MiB |

흔들림 안이에요. 압축하지 않은 램디스크로 켜면 41단계와 같아요.

xz 램디스크로 켜면 푸는 시간만큼 늦어요. 배포 파일을 QEMU microvm에 바로 넣어 쟀어요(release 커널, 핵심판 5번·전체판 3번 중앙값, KVM 없음).

| | 로그인까지 | 커널 안 | 풀기 | 쓰는 메모리 |
|---|---|---|---|---|
| 핵심판, 압축 안 한 램디스크 | 0.170초 | 95 ms | - | 4 MiB |
| 핵심판, xz 램디스크 | 0.423초 | 343 ms | 250 ms | 6 MiB |
| 전체판, xz 램디스크 | 3.30초 | 3,328 ms | 3,219 ms | 52 MiB |

- 디버그 커널로 핵심판 xz는 로그인 0.771초, 커널 안 712 ms, 메모리 7.8 MiB였어요.
- 풀린 램디스크가 힙에 있어서, 전체판은 쓰는 메모리가 52 MiB예요. 가장 적은 메모리는 xz일 때 핵심판 24 MB(20 MB는 실패), 전체판 96 MB(80 MB는 실패)예요.
- KVM에서는 재지 못했어요(이 작업 컴퓨터에 KVM이 없어요). 호스트에서 초당 55~65 MB로 푸니, 진짜 하드웨어에서 전체판 풀기는 1초 안쪽(약 0.8초)일 거라고 어림해요. 잰 숫자는 아니에요.
- ISO로 로그인까지(TCG): 핵심판 BIOS 약 11초, UEFI 약 3초, 전체판 BIOS 약 40초, UEFI 약 5.5초.

## 시험

시험을 더했어요.

- `stage42_main`(1개, 핵심판·전체판 시험 모두): 전체판은 켤 때 전체 글꼴(59,902자)을 읽고, 핵심판은 글꼴 파일 없이 커널 안 글꼴을 써요.
- `stage42_tests`: 호스트에서 xz 디코더 시험(`tools/test_xz.py`), 핵심판 xz 램디스크로 48 MB microvm 켜기와 파일 읽고 쓰기, 전체판 xz 램디스크로 128 MB microvm 켜기와 파일 읽고 쓰기, 핵심판 ISO를 BIOS로, UEFI로 켜서 셸까지.
- `stage42_user`(전체판 9개, 핵심판 7개): 위의 "사용자처럼 써 보고 고친 것".
- 37단계의 글꼴 비교 시험은 `c/fonts/unifont.bin`을 읽게 바꿨어요.

시험은 모두 477개예요.

| 실행 | 결과 |
|---|---|
| 전체판 PVH, 4 CPU | 398/398 |
| 전체판 BIOS, 4 CPU | 397/407 |
| 전체판 UEFI, 4 CPU | 407/407 |
| 핵심판 BIOS, UEFI, PVH | 셋 다 53/53 |

BIOS에서 실패한 10개는 한 묶음(`clinux`)이에요. 타이머를 맞춘 뒤에 시작 시각을 재서, 그 사이 다른 프로그램이 돌면 50 ms 타이머가 26 ms 만에 울린 것처럼 보였어요. 시작 시각을 먼저 재게 시험을 고쳤고, 고친 뒤 그 묶음만 다시 돌려 통과했어요. 같은 커널의 앞선 BIOS 실행은 406/407이었고, 그때 실패한 하나는 화면 글자가 섞여 기록을 못 읽은 시험이라 읽는 방법을 고쳤어요. 이번 실행에서는 통과했어요. CPU를 여럿이 나눠 쓰는 시험(`csched`)은 여러 시험을 한 컴퓨터에서 함께 돌릴 때 가끔 실패해요.

## 아직 안 되는 것

- 압축본이 있던 메모리를 돌려주지 않아요(전체판이면 18 MB). PVH에서는 프레임 할당기 밖의 자리라서, 돌려주려면 메모리 지도 코드를 더 고쳐야 해요.
- KVM 없는 QEMU에서 전체판 xz 부팅은 3초가 넘어요. 더 빨리 푸는 형식(zstd, lz4)이나 필요한 파일만 푸는 방법은 44단계(빠른 부팅)에서 봐요.
- release 커널은 자동 시험을 거치지 않아요. microvm, BIOS, UEFI, ISO로 손으로 켜 봤어요.
- ISO에 isohybrid MBR이 없어서, USB에 `dd`로 써서는 켜지지 않아요. CD·VM용이에요.
- 디스크 루트로 켜면(`root=`) 램디스크가 없어서 전체 글꼴을 못 읽어요.
- KVM에서 잰 숫자가 없어요.
- 써 보고 찾았지만 아직 안 고친 것: 작업 폴더를 경로 글자로 기억해서, 들어가 있는 폴더의 이름을 바꾸면 길을 잃어요. `time`이 보여 주는 CPU 시간이 맞지 않아요. busybox `xz`는 풀기만 해서 `tar cJf`가 안 돼요. `netstat -p`에 프로그램 이름이 안 나와요. 핵심판에서 `df /`가 안 되고 시간대 자료가 UTC뿐이에요. 256색의 16번부터는 모두 회색이에요.
