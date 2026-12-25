# 다음에 할 일 (이어서 시키는 곳)

이 파일만 읽고 다른 컴퓨터(집 PC의 Claude Code 등)에서 이어서 할 수 있게 적었어요. 2026-12-25 기준, 55단계까지 했어요(47·49단계는 아직이에요).

Claude Code에게 이렇게 시키면 돼요:

> `docs/ROADMAP.md`의 "0. 지금 상태"를 읽고 "다시 할 때 이을 순서" 2번부터 해 줘. 단계 관례대로 시험하고 커밋·푸시해.

## 지금 어디까지 했나

55단계(저널, 껐다 켜도 남는 되돌리기)가 끝났어요. 기록과 시험 결과는 [stages/stage-55.md](stages/stage-55.md)에 있어요. 디스크 형식과 지키는 약속은 `kernel/src/diskfs/journal.rs`와 `diskfs/notes.rs`의 맨 위 글에, 잠금은 [LOCKING.md](LOCKING.md)에 있어요.

54단계(디스크 쓰기 빠르게)가 끝났어요. 기록과 시험 결과는 [stages/stage-54.md](stages/stage-54.md)에 있어요. 갑자기 꺼지면 무엇을 잃는지도 거기 표로 있어요.

46단계(호환 재기), 48단계(ptrace·seccomp·이름 공간), 50단계(`undo`), 51단계(서명된 프로그램만), 52단계(비밀키는 호스트에), 53단계(호스트 SDK, vsock)가 끝났어요. 기록은 [stages/README.md](stages/README.md)에 있어요. 모두 합친 판의 시험 결과는 [stage-53.md](stages/stage-53.md#시험)에 있어요.

43~45단계(chroot·flock, 빠른 부팅, 중복 없애기)가 끝났어요. 기록은 [stages/stage-43.md](stages/stage-43.md), [stage-44.md](stages/stage-44.md), [stage-45.md](stages/stage-45.md)에 있어요. 진짜 알파인 `apk`로는 아직 못 해 봤어요(작업 컴퓨터에서 알파인 저장소가 막혀 있어요).

42단계(압축한 램디스크·release 커널·ISO)가 끝났어요. 기록은 [stages/stage-42.md](stages/stage-42.md)에 있어요. 커널이 xz로 압축한 램디스크를 스스로 풀고(`kernel/src/xz.rs`), 커널 안 글꼴은 한글·라틴만 남겼어요(전체판은 `/usr/share/consolefonts/unifont.bin`을 켤 때 읽어요). `python3 tools/mkdist.py`가 `target/dist/`에 release 커널(1.54 MB), xz 램디스크 두 가지, 핵심판·전체판 ISO(BIOS·UEFI), `SHA256SUMS`를 만들어요. microVM 핵심판은 커널과 램디스크를 합쳐 2.61 MB, 핵심판 ISO는 3.65 MB예요. `cargo run`과 시험은 기본이 압축하지 않은 램디스크와 debug 커널이고, `MYOS_INITRD_XZ=1`이면 xz 램디스크를 써요. ISO는 `cargo run -- iso`, `cargo run -- iso-uefi`로 켜요.

41단계(리눅스 기본: syslogd·klogd·crond·zoneinfo)까지의 기록은 [stages/stage-41.md](stages/stage-41.md)에 있어요.

## 1. 다음에 할 것

다음은 56단계(CPU 여러 개에서 빠르게: 큰 커널 잠금 줄이기)예요. 그다음은 57 스왑, 그 뒤에 에이전트용 기능이에요. 안 고친 것, 막힌 것, 이을 순서는 [ROADMAP.md의 0. 지금 상태](ROADMAP.md#0-지금-상태-2026-12-25)에 모아 두었어요. 단계 번호는 그 문서의 E 묶음 표(42~49)와 그 아래 줄(50~57)을 따라요.

## 빌드와 시험

- 준비물: rustup(`rust-toolchain.toml`이 nightly-2026-12-11을 깔아요), QEMU, OVMF(UEFI), musl-tools(`musl-gcc`), Python 3. 우분투: `sudo apt install qemu-system-x86 ovmf musl-tools`.
- 빌드: `cargo build`(debug, 시험이 쓰는 것), `cargo build --release`. 빌드 결과는 `/mnt` 같은 공유 폴더 밖에 두세요.
- 배포 파일: `python3 tools/mkdist.py`(release 빌드, xz -9e라 전체판은 처음에 수십 초 걸려요). xz 디코더 호스트 시험: `python3 tools/test_xz.py`.
- 켜기: `cargo run -- bios`, `MYOS_PROFILE=core cargo run -- bios`, `cargo run -- microvm`. root 비밀번호 ferrox, user는 user.
- 핵심판 패키지 손으로 써 보기: `python3 tools/pkgtool.py keygen me` → `cargo build` → `python3 tools/pkgtool.py ports` → `python3 tools/pkgtool.py serve repo-ports` → 다른 터미널에서 `MYOS_PROFILE=core cargo run -- bios`, 안에서 `pkg update; pkg install python`.
- 시험: `python3 tools/run_tests.py bios|uefi|pvh`(전체, 한 번에 약 50분, `MYOS_SMP=1`로 CPU 하나), `python3 tools/run_tests.py core bios|uefi|pvh`(핵심판, 약 5분). 그 밖에 `tools/stage50_tests.py`(되돌리기), `tools/vsock_tests.py --image test`, `tools/hostctl_test.py`, `tools/test_secret_proxy.py`, `sdk/python/tests`. 파일 시스템 퍼징은 `tools/fs-host-test`에서 `cargo +stable run --release -- disk|crash|wbcrash|wberror|jcrash|jnotes SEED ROUNDS OPS`, `-- wbbad`, `-- journal`, `-- ram`, `-- shm`, `-- bigdir`. 한 번에 하나씩만 돌려요(5581, 5582 등 포트를 같이 써요). 시험 중에 다른 cargo 빌드를 돌리면 잠금 때문에 시험이 기다리다 실패할 수 있어요.
- 알려진 흔들림: 시계 맞추기·부팅 시간·`pigz`와 `csched`의 빨라짐(KVM 없는 컴퓨터에서 다른 일을 함께 시킬 때). 전체 시험은 다른 무거운 일 없이 돌려요.

## 작업 노트

- 이 작업의 자세한 기록(Claude Duet 쪽, 저장소 밖): `.task-notes/cmsg_015SFvpyQHEoPqQNkBkeNNvhLLmT1FkdKFecxW1CxZRteG/working-notes.md`
- 계획 문서: Claude Doc "Ferrox를 Tiny Core보다 작고 빠르게: 계획"(39~47단계의 목표 숫자와 Tiny Core 17.0 공식 숫자. 41단계에 리눅스 기본을, 43단계에 알파인 apk를 끼워 넣어서 번호가 두 칸 밀렸어요. 지금 번호는 `docs/ROADMAP.md`를 보세요).
- 계획을 세운 작업의 기록: `.task-notes/cmsg_015SFvpyQHEoPqQNkBkeNNvhMGQfM5CYxBq1fB2nQjcd45/working-notes.md`
