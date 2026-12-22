# 다음에 할 일 (이어서 시키는 곳)

이 파일만 읽고 다른 컴퓨터(집 PC의 Claude Code 등)에서 이어서 할 수 있게 적었어요. 2026-12-22 기준, main은 39단계까지 끝나 있어요.

Claude Code에게 이렇게 시키면 돼요:

> `docs/NEXT.md`를 읽고 "1. 40단계: 메모리"를 해 줘. 단계 관례대로 시험하고 커밋·푸시해.

## 지금 어디까지 했나

39단계(핵심판·전체판 두 가지 이미지)가 끝났어요. 기록은 [stages/stage-39.md](stages/stage-39.md)에 있어요. 핵심판 받는 크기 2.12 MB(release 커널 xz + 램디스크 xz), 전체판 18.37 MB, microvm 로그인(KVM 없음, debug) 핵심판 0.40~0.43초 / 전체판 0.72~0.76초, 메모리 둘 다 193.7 MiB. 시험 431개.

## 1. 40단계: 메모리 (다음)

목표: 핵심판이 48 MB, 전체판이 128 MB 메모리에서 켜지기, 부팅 0.25초 이상 단축(계획 문서의 40단계).

- 지금은 켤 때 커널 힙 192 MiB를 한꺼번에 페이지마다 매핑해요(`kernel/src/allocator.rs`의 `HEAP_SIZE`, microvm release에서 약 225 ms). 필요할 때 늘리거나 2 MiB 큰 페이지로 매핑해요.
- `fs::init`이 부트로더가 올린 initrd를 힙으로 한 번 더 복사해요(약 71 ms, 전체판이면 48 MB를 더 써요). 제자리에서 쓰게 해요.
- 지금은 256 MB에서 켜지고 160 MB에서 멈춰요. `MYOS_MEM=48M MYOS_PROFILE=core cargo run -- microvm`처럼 재고, `tools/boot_time.py`의 `BUDGET` 메모리 칸과 시험(최소 메모리로 켜기)을 더해요.
- 블록 캐시(`diskfs.rs` `cache_limit`)와 CPU별 힙 바구니도 작은 메모리에서 맞는지 봐요.
- 그 뒤 41~47단계 순서는 `docs/ROADMAP.md`의 E 묶음(5번을 하면 들어가요)에 있어요: 41 압축 램디스크·release 커널·ISO, 42 빠른 부팅, 43 중복 없애기, 44 호환 재기, 45 Tiny Core 그대로 켜기, 46 모자란 시스템 호출, 47 KVM에서 Tiny Core와 나란히 재기.

## 빌드와 시험

- 준비물: rustup(`rust-toolchain.toml`이 nightly-2026-12-11을 깔아요), QEMU, OVMF(UEFI), musl-tools(`musl-gcc`), Python 3. 우분투: `sudo apt install qemu-system-x86 ovmf musl-tools`.
- 빌드: `cargo build`(debug, 시험이 쓰는 것), `cargo build --release`. 빌드 결과는 `/mnt` 같은 공유 폴더 밖에 두세요.
- 켜기: `cargo run -- bios`, `MYOS_PROFILE=core cargo run -- bios`, `cargo run -- microvm`. root 비밀번호 ferrox, user는 user.
- 핵심판 패키지 손으로 써 보기: `python3 tools/pkgtool.py keygen me` → `cargo build` → `python3 tools/pkgtool.py ports` → `python3 tools/pkgtool.py serve repo-ports` → 다른 터미널에서 `MYOS_PROFILE=core cargo run -- bios`, 안에서 `pkg update; pkg install python`.
- 시험: `python3 tools/run_tests.py bios|uefi|pvh`(전체, 한 번에 약 25분, `MYOS_SMP=1`로 CPU 하나), `python3 tools/run_tests.py core bios|uefi|pvh`(핵심판, 약 3분). 한 번에 하나씩만 돌려요(5581, 5582 등 포트를 같이 써요). 시험 중에 다른 cargo 빌드를 돌리면 잠금 때문에 시험이 기다리다 실패할 수 있어요.
- 알려진 흔들림: 시계 맞추기·부팅 시간·`clinux` 타이머·`csched` 나눠 쓰기(KVM 없는 느린 컴퓨터에서).

## 작업 노트

- 이 작업의 자세한 기록(Claude Duet 쪽, 저장소 밖): `.task-notes/cmsg_015SFvpyQHEoPqQNkBkeNNvhLLmT1FkdKFecxW1CxZRteG/working-notes.md`
- 계획 문서: Claude Doc "Ferrox를 Tiny Core보다 작고 빠르게: 계획"(39~47단계의 목표 숫자와 Tiny Core 17.0 공식 숫자).
- 계획을 세운 작업의 기록: `.task-notes/cmsg_015SFvpyQHEoPqQNkBkeNNvhMGQfM5CYxBq1fB2nQjcd45/working-notes.md`
