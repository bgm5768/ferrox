# 다음에 할 일 (이어서 시키는 곳)

이 파일만 읽고 다른 컴퓨터(집 PC의 Claude Code 등)에서 이어서 할 수 있게 적었어요. 2026-12-22 기준, main은 41단계까지 끝나 있어요.

Claude Code에게 이렇게 시키면 돼요:

> `docs/NEXT.md`를 읽고 "1. 42단계"를 해 줘. 단계 관례대로 시험하고 커밋·푸시해.

## 지금 어디까지 했나

41단계(리눅스 기본: syslogd·klogd·crond·zoneinfo)가 끝났어요. 기록은 [stages/stage-41.md](stages/stage-41.md)에 있어요. 부팅 때 `svd`가 busybox `syslogd`(`/var/log/messages`), `klogd`(커널 기록의 새 줄), `crond`(`/var/spool/cron/crontabs`)를 띄워요. 전체판에는 IANA 시간대 자료(`/usr/share/zoneinfo`)가 있고 핵심판은 UTC만 담아요. 커널 명령줄 `ferrox.tz=Asia/Seoul`로 시간대를 정해요. 시험 447개. 부팅 시간은 40단계와 같음(microvm 로그인 0.34~0.39초).

40단계(메모리)까지의 기록은 [stages/stage-40.md](stages/stage-40.md)에 있어요. 핵심판은 48 MB, 전체판은 128 MB 메모리에서 켜지고, 첫 프로그램을 띄울 때 쓰는 메모리는 약 5.5 MiB예요.

## 1. 42단계: 압축 램디스크·release 커널·ISO (다음)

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
