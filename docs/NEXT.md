# 다음에 할 일 (이어서 시키는 곳)

이 파일만 읽고 다른 컴퓨터(집 PC의 Claude Code 등)에서 이어서 할 수 있게 적었어요. 2026-12-22 기준, main은 40단계까지 끝나 있어요.

Claude Code에게 이렇게 시키면 돼요:

> `docs/NEXT.md`를 읽고 "1. 41단계"를 해 줘. 단계 관례대로 시험하고 커밋·푸시해.

## 지금 어디까지 했나

40단계(메모리)가 끝났어요. 기록은 [stages/stage-40.md](stages/stage-40.md)에 있어요. 커널 힙이 4 MiB로 시작해서 필요할 때만 늘고, 램디스크 파일은 initrd를 그 자리에서 읽어요. 핵심판은 48 MB, 전체판은 128 MB 메모리에서 켜지고, 첫 프로그램을 띄울 때 쓰는 메모리는 약 5.5 MiB예요(39단계는 193.7 MiB). 부팅 시간은 microvm(KVM 없음) 로그인 전체판 0.72~0.78초 → 0.32~0.33초, 핵심판 0.43~0.57초 → 0.34초. 시험 439개.

## 1. 41단계: 리눅스 기본(syslogd·klogd·crond·zoneinfo) (다음)

코드는 이미 만들어 두었어요(40단계 전에 만들고 시험 7개가 통과했지만, 메모리를 먼저 하느라 커밋하지 않았어요).

- 패치: `/mnt/project-files/.task-notes/cmsg_01BoTweCXHGHXVHY6hP2mhqdYC3pFU5PXun286Ufmnj97x/syslog-cron-zoneinfo.patch`(`git apply --binary`로 넣어요). Claude Duet 작업 컴퓨터에는 git stash "syslogd-crond-zoneinfo (보류)"로도 있어요(그 컴퓨터에만 있어요).
- 담긴 것:
  - `kernel/src/klog.rs`, `kernel/src/linux.rs`: syslog(2) 2번(읽기)이 리눅스처럼 지난번 뒤의 새 줄만 주고, 없으면 기다려요(klogd용, root만). 9번은 아직 안 읽은 바이트 수.
  - `kernel/src/unix.rs`: 연결 안 된 AF_UNIX 데이터그램 소켓으로 주소 없이 보내면 `ENOTCONN`(전에는 `EDESTADDRREQ`). musl의 `syslog()`가 이 값을 봐야 `/dev/log`에 다시 이어요. 안 그러면 syslogd보다 먼저 뜬 klogd의 기록이 가끔 다 사라졌어요.
  - `rootfs/etc/services`: syslog(`busybox syslogd -n -O /var/log/messages -s 1024 -b 1`), klog(`busybox klogd -n`), cron(`busybox crond -f`) 서비스.
  - `rootfs/var/spool/cron/crontabs/root`, `rootfs/etc/timezone`(UTC), `rootfs/var/log/README` 한 줄.
  - `tools/mkzoneinfo.py` → `c/zoneinfo/zoneinfo.bin`(IANA tzdata 2026f, 파일 451개·링크 152개, 538 KB). `build.rs`의 `zoneinfo_entries`가 `/usr/share/zoneinfo`에 풀고 `/etc/localtime`은 UTC를 가리켜요. 핵심판은 UTC만 남겨요.
  - `c/programs/svd.c`(와 `c/prebuilt/svd`): 명령줄 `ferrox.tz=Asia/Seoul`이면 서비스를 띄우기 전에 `/etc/localtime`과 `/etc/timezone`을 바꿔요.
  - `tools/run_tests.py`: `stage40_main`(syslog·klogd·crontab·시간대 시험 7개, 41단계로 이름을 바꿔요)과 29단계 시험의 `ferrox.tz=` 확인 1개, 핵심판 서비스 확인에 syslog·klog·cron.
- 넣을 때 고칠 것: 패치의 버전 문자열(40.0 → 41.0)과 단계 번호, `stage40_main` 이름(40단계의 `stage40_memory`와 겹치지 않게). 그다음 전체 시험과 핵심판 시험, 문서(stage-41.md, README 5개, 로드맵, man ferrox, `/README.txt`).

## 2. 42단계: 압축 램디스크·release 커널·ISO (그다음)

- 압축한 램디스크(zstd 또는 xz), release 커널 기본, 커널 크기 줄이기, 한글·라틴만 남긴 글꼴, microVM용 두 파일(커널, 램디스크)과 PC용 ISO. 목표: 핵심판 받는 크기 3 MB 이하.
- 그 뒤 43~48단계 순서는 `docs/ROADMAP.md`의 E 묶음에 있어요: 43 빠른 부팅, 44 중복 없애기, 45 호환 재기, 46 Tiny Core 그대로 켜기, 47 모자란 시스템 호출, 48 KVM에서 Tiny Core와 나란히 재기.

## 빌드와 시험

- 준비물: rustup(`rust-toolchain.toml`이 nightly-2026-12-11을 깔아요), QEMU, OVMF(UEFI), musl-tools(`musl-gcc`), Python 3. 우분투: `sudo apt install qemu-system-x86 ovmf musl-tools`.
- 빌드: `cargo build`(debug, 시험이 쓰는 것), `cargo build --release`. 빌드 결과는 `/mnt` 같은 공유 폴더 밖에 두세요.
- 켜기: `cargo run -- bios`, `MYOS_PROFILE=core cargo run -- bios`, `cargo run -- microvm`. root 비밀번호 ferrox, user는 user.
- 핵심판 패키지 손으로 써 보기: `python3 tools/pkgtool.py keygen me` → `cargo build` → `python3 tools/pkgtool.py ports` → `python3 tools/pkgtool.py serve repo-ports` → 다른 터미널에서 `MYOS_PROFILE=core cargo run -- bios`, 안에서 `pkg update; pkg install python`.
- 시험: `python3 tools/run_tests.py bios|uefi|pvh`(전체, 한 번에 약 25분, `MYOS_SMP=1`로 CPU 하나), `python3 tools/run_tests.py core bios|uefi|pvh`(핵심판, 약 3분). 한 번에 하나씩만 돌려요(5581, 5582 등 포트를 같이 써요). 시험 중에 다른 cargo 빌드를 돌리면 잠금 때문에 시험이 기다리다 실패할 수 있어요.
- 알려진 흔들림: 시계 맞추기·부팅 시간·`clinux` 타이머·`csched` 나눠 쓰기(KVM 없는 느린 컴퓨터에서).

## 작업 노트

- 이 작업의 자세한 기록(Claude Duet 쪽, 저장소 밖): `.task-notes/cmsg_015SFvpyQHEoPqQNkBkeNNvhLLmT1FkdKFecxW1CxZRteG/working-notes.md`
- 계획 문서: Claude Doc "Ferrox를 Tiny Core보다 작고 빠르게: 계획"(39~47단계의 목표 숫자와 Tiny Core 17.0 공식 숫자. 41단계에 리눅스 기본을 끼워 넣어서 그 뒤 번호가 하나씩 밀렸어요).
- 계획을 세운 작업의 기록: `.task-notes/cmsg_015SFvpyQHEoPqQNkBkeNNvhMGQfM5CYxBq1fB2nQjcd45/working-notes.md`
