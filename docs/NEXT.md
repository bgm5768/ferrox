# 다음에 할 일 (이어서 시키는 곳)

이 파일만 읽고 다른 컴퓨터(집 PC의 Claude Code 등)에서 이어서 할 수 있게 적었어요. 2026-12-22 기준, main은 42단계까지 끝나 있어요.

Claude Code에게 이렇게 시키면 돼요:

> `docs/NEXT.md`를 읽고 "1. 43단계"를 해 줘. 단계 관례대로 시험하고 커밋·푸시해.

## 지금 어디까지 했나

42단계(압축한 램디스크·release 커널·ISO)가 끝났어요. 기록은 [stages/stage-42.md](stages/stage-42.md)에 있어요. 커널이 xz로 압축한 램디스크를 스스로 풀고(`kernel/src/xz.rs`), 커널 안 글꼴은 한글·라틴만 남겼어요(전체판은 `/usr/share/consolefonts/unifont.bin`을 켤 때 읽어요). `python3 tools/mkdist.py`가 `target/dist/`에 release 커널(1.49 MB), xz 램디스크 두 가지, 핵심판·전체판 ISO(BIOS·UEFI), `SHA256SUMS`를 만들어요. microVM 핵심판은 커널과 램디스크를 합쳐 2.55 MB, 핵심판 ISO는 3.60 MB예요. `cargo run`과 시험은 기본이 압축하지 않은 램디스크와 debug 커널이고, `MYOS_INITRD_XZ=1`이면 xz 램디스크를 써요. ISO는 `cargo run -- iso`, `cargo run -- iso-uefi`로 켜요.

41단계(리눅스 기본: syslogd·klogd·crond·zoneinfo)까지의 기록은 [stages/stage-41.md](stages/stage-41.md)에 있어요.

## 1. 43단계: 알파인 apk로 패키지 깔기 (다음)

- 2026-12-22에 정했어요. 패키지는 기존 생태계를 빌려 와요. 알파인은 Ferrox처럼 musl을 써서 패키지를 그대로 깔 가능성이 가장 커요(apt·yum은 glibc용이라 지금은 안 돼요). 지금 있는 서명된 `pkg`는 핵심 도구용으로 남겨요.
- 먼저 커널에 `chroot`를 넣어요(`kernel/src/linux.rs`에서 161번은 지금 늘 `EPERM`). apk는 설치 스크립트를 chroot 안에서 돌리는 것으로 알고 있어요(확인할 것).
- 그다음 apk가 부르는 시스템 호출을 채우고, 알파인 저장소의 서명 확인과 설치 스크립트가 돌게 해요. 끝났다고 보는 기준: `apk add`로 알파인 패키지(예: `curl`, `python3`)가 깔리고 돎.
- 주의: Claude Duet의 클라우드 작업 컴퓨터에서는 `dl-cdn.alpinelinux.org`가 네트워크 설정으로 막혀 있어요(403). 알파인 패키지를 받을 수 있는 컴퓨터에서 해야 해요.

## 2. 그다음 (44~55단계)

순서는 `docs/ROADMAP.md`에 있어요.

- 44 빠른 부팅(xz 램디스크를 더 빨리 푸는 방법도: zstd·lz4, 필요한 파일만), 45 중복 없애기, 46 호환 재기, 47 Tiny Core 그대로 켜기, 48 모자란 시스템 호출, 49 KVM에서 Tiny Core와 나란히 재기.
- 50 명령 단위 되돌리기, 51 서명된 프로그램만 실행, 52 비밀키는 VM 밖에, 53 호스트 SDK·CLI(vsock), 54 이미지 배포 준비, 55 성능 숫자 공개.

## 빌드와 시험

- 준비물: rustup(`rust-toolchain.toml`이 nightly-2026-12-11을 깔아요), QEMU, OVMF(UEFI), musl-tools(`musl-gcc`), Python 3. 우분투: `sudo apt install qemu-system-x86 ovmf musl-tools`.
- 빌드: `cargo build`(debug, 시험이 쓰는 것), `cargo build --release`. 빌드 결과는 `/mnt` 같은 공유 폴더 밖에 두세요.
- 배포 파일: `python3 tools/mkdist.py`(release 빌드, xz -9e라 전체판은 처음에 수십 초 걸려요). xz 디코더 호스트 시험: `python3 tools/test_xz.py`.
- 켜기: `cargo run -- bios`, `MYOS_PROFILE=core cargo run -- bios`, `cargo run -- microvm`. root 비밀번호 ferrox, user는 user.
- 핵심판 패키지 손으로 써 보기: `python3 tools/pkgtool.py keygen me` → `cargo build` → `python3 tools/pkgtool.py ports` → `python3 tools/pkgtool.py serve repo-ports` → 다른 터미널에서 `MYOS_PROFILE=core cargo run -- bios`, 안에서 `pkg update; pkg install python`.
- 시험: `python3 tools/run_tests.py bios|uefi|pvh`(전체, 한 번에 약 25분, `MYOS_SMP=1`로 CPU 하나), `python3 tools/run_tests.py core bios|uefi|pvh`(핵심판, 약 3분). 한 번에 하나씩만 돌려요(5581, 5582 등 포트를 같이 써요). 시험 중에 다른 cargo 빌드를 돌리면 잠금 때문에 시험이 기다리다 실패할 수 있어요.
- 알려진 흔들림: 시계 맞추기·부팅 시간·`clinux` 타이머·`csched` 나눠 쓰기(KVM 없는 느린 컴퓨터에서).

## 작업 노트

- 이 작업의 자세한 기록(Claude Duet 쪽, 저장소 밖): `.task-notes/cmsg_015SFvpyQHEoPqQNkBkeNNvhLLmT1FkdKFecxW1CxZRteG/working-notes.md`
- 계획 문서: Claude Doc "Ferrox를 Tiny Core보다 작고 빠르게: 계획"(39~47단계의 목표 숫자와 Tiny Core 17.0 공식 숫자. 41단계에 리눅스 기본을, 43단계에 알파인 apk를 끼워 넣어서 번호가 두 칸 밀렸어요. 지금 번호는 `docs/ROADMAP.md`를 보세요).
- 계획을 세운 작업의 기록: `.task-notes/cmsg_015SFvpyQHEoPqQNkBkeNNvhMGQfM5CYxBq1fB2nQjcd45/working-notes.md`
