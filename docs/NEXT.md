# 다음에 할 일 (이어서 시키는 곳)

이 파일만 읽고 다른 컴퓨터(집 PC의 Claude Code 등)에서 이어서 할 수 있게 적었어요. 2026-12-22 기준, main은 39단계 작업 중 커밋까지 올라가 있어요.

Claude Code에게 이렇게 시키면 돼요:

> `docs/NEXT.md`를 읽고 "1. 39단계 마무리"를 순서대로 해 줘. 끝나면 커밋·푸시해.

## 지금 어디까지 했나

39단계(핵심판·전체판 두 가지 이미지)의 코드와 시험은 끝났고 main에 올라가 있어요. 커밋 `8821a21`, `b0ffb2e`("39단계 작업 중: ...")예요.

- `build.rs`: 램디스크 셋. `initrd-full.img`(전체판 = 모든 것 - 시험 프로그램), `initrd-core.img`(핵심판), `MYOS_TEST_IMAGE=1`이면 `initrd-test.img`(시험 프로그램 포함)가 전체판 자리에. 디스크 이미지 두 벌(`my_os-*.img`, `my_os-core-*.img`). 목록은 `TEST_PROGRAMS`, `FULL_ONLY`, `FULL_ONLY_DIRS`, 핵심판 고치기는 `core_profile()`.
- `src/main.rs`: `MYOS_PROFILE=core`면 핵심판으로 켜요(bios, uefi, pvh, microvm). `cargo run -- images list`는 `이름=경로` 줄.
- `ports/*/package.txt`: 핵심판용 패키지 9개(ca-certs, python, git, curl, openssl, bash, nano, lua, pigz). `python3 tools/pkgtool.py ports`가 `repo-ports/`에 만들고 서명해요. `@c/이름`은 cargo가 musl로 만든 C 프로그램.
- 같이 고친 것: `pkg`가 64 MiB까지 받음(`user/src/bin/pkg/main.rs`, `user/src/httpget.rs`), 우리 OS 프로그램 힙 한도 256 MiB(`kernel/src/process.rs` `HEAP_MAX`), IDE 디스크 읽기·쓰기를 128섹터씩(`kernel/src/blockdev.rs`, 32단계부터 있던 큰 파일 I/O error 버그).
- `tools/size_report.py`: 크기 보고서(`--release`, `--json`, `--files core`).
- `tools/run_tests.py`: `stage39_images`(이미지 시험 8개, 전체 시험에도 들어감), `core_main`(`python3 tools/run_tests.py core [bios|uefi|pvh]`, 36개). 전체 시험은 이제 시험판(`MYOS_TEST_IMAGE=1`)으로 켜요.
- uname `39.0-ferrox`, `/etc/motd`, OS 안 `/README.txt`에 39단계 설명.

시험 결과(이 작업 컴퓨터: CPU 4개, KVM 없음, debug 커널):

| 실행 | 결과 |
|---|---|
| 핵심판 BIOS, UEFI, PVH | 36/36 셋 다 |
| 전체판 UEFI, 4 CPU | 362/362 |
| 전체판 UEFI, 1 CPU | 362/362 |
| 전체판 PVH, 4 CPU | 353/353(화면 확인 9개는 PVH에서 건너뜀) |
| 전체판 BIOS, 1 CPU | 360/362(시계 맞추기 2개: 알려진 흔들림) |
| 전체판 BIOS, 4 CPU | 351/362(`clinux`의 30 ms 타이머가 27 ms에 울려 같은 프로그램 묶음 10개가 함께 실패, `csched` CPU 나눠 쓰기 2.28배. 시간 쪽 흔들림으로 보여요. 다시 돌려 확인할 것) |

잰 숫자(debug 커널, 한 번씩): 핵심판 램디스크 2,524,411바이트(xz 1.06 MB), 전체판 47.96 MB(xz 17.31 MB), 커널 strip xz 1.10 MB → 핵심판 받는 크기 약 2.17 MB. microvm 로그인 핵심판 0.54초 / 전체판 0.91초, 메모리 둘 다 193.7 MiB.

## 1. 39단계 마무리 (이 순서로)

1. **BIOS 4 CPU 전체 시험 다시 돌리기**: `MYOS_SMP=4 python3 tools/run_tests.py bios`. `clinux`, `csched`가 또 실패하면 38단계(`1e751c5`)에서도 같은지 비교해서, 흔들림인지 39단계가 망가뜨린 것인지 가려요.
2. **release 숫자 재기**: `python3 tools/size_report.py --release --json > target/size39.json`. 사람이 볼 표는 `--json` 없이.
3. **부팅 시간 재기**(5번 중앙값): `MYOS_PROFILE=core python3 tools/boot_time.py microvm -n 5`, 그다음 `MYOS_PROFILE=full`로 같은 것. KVM이 있으면 `MYOS_ACCEL=kvm`으로도 재서 따로 적어요.
4. **39단계 기록**: `docs/next/stage-39-draft.md`의 `{...}` 자리를 위 숫자로 채워 `docs/stages/stage-39.md`로 옮기고 `docs/next/stage-39-draft.md`는 지워요. `{ports_table}`은 `ls -l repo-ports/*.mpk`로, `{results_table}`은 위 시험 결과 표(1번 결과로 고친 것)로.
5. **README 5개와 로드맵**: 아래 모양의 숫자 파일을 만들고 스크립트를 돌려요(숫자는 2번의 release 값, MB는 소수 둘째 자리 문자열).
   ```sh
   cat > target/numbers39.json <<'EOF'
   {"core_raw": "2.52", "core_dl": "2.17", "full_raw": "47.96", "full_dl": "18.41", "core_ratio": "9", "tests_total": 431}
   EOF
   python3 docs/next/readme_patch.py target/numbers39.json     # 5개 README: 소개, 한눈에, 시험 수, 켜기 방법, 제목, 39단계 줄(커밋 칸은 —)
   python3 docs/next/roadmap_patch.py target/numbers39.json    # ROADMAP: 맨 위 숫자, E 묶음(39~47단계 표), 상태표 한 줄
   ```
   시험 수 431 = 38단계 395 + 이미지 시험 8 + 핵심판 시험 28. 바뀌면 고쳐요.
6. **단계 목록**: `docs/stages/README.md` 표 맨 위에 `| 39 | [핵심판·전체판 두 가지 이미지](stage-39.md) | (커밋) |`, 위쪽 링크 `#built-in-38-stages`를 `#built-in-39-stages`로.
7. **커밋 두 개**(저장소 규칙): `39단계: 핵심판·전체판 두 가지 이미지` (문서·README·로드맵, `docs/next/` 지우기, 이 파일의 1번을 지우고 2번을 앞으로) → 그 커밋 해시로 `python3 docs/next/readme_patch.py target/numbers39.json 짧은해시 긴해시`(커밋 칸만 채워요. 스크립트를 지우기 전에 돌리거나 `git show HEAD~1:docs/next/readme_patch.py`로 꺼내 써요)와 `docs/stages/README.md`의 커밋 칸 → `README 단계 목록에 39단계 링크 추가`. 작성자는 `Claude <noreply@anthropic.com>`, 끝에 `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. main에 푸시. 태그는 쓰지 않아요.

## 2. 40단계: 메모리 (그다음)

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
