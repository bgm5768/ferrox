[← 단계 목록](README.md) · [← 10단계](stage-10.md) · [8단계 →](stage-08.md)

# 9단계: 패키지 관리자

> 아래부터는 9단계 README예요. 9단계 기능은 10단계에서도 모두 돼요. 다만 이제 `pkgtool.py all` 전에 **키를 먼저 만들고 `cargo build`를 해야** 하고(위 "처음 한 번"), 파일에서 깔 때는 `.sig`도 함께 있어야 해요.

8단계까지는 OS에 들어가는 프로그램을 빌드할 때 램디스크에 다 구워 넣었어요. 9단계에서는 **패키지 관리자**를 만들었어요. 프로그램과 데이터를 묶은 패키지를 내 컴퓨터의 작은 서버에 올려 두면, OS 안의 `pkg`가 **우리 OS의 TCP로** 받아서 확인하고 `/disk`에 풀어요. 디스크에 들어가니 껐다 켜도 남아요.

```
my_os:/$ pkg update
fetching http://10.0.2.2:8080/INDEX ... 7 packages available
my_os:/$ pkg install motd
will install 4 package(s), 56 KiB: sayings 1.0.0 fortune 1.0.0 banner 1.0.0 motd 1.0.0
[1/4] sayings 1.0.0: downloading 907 bytes ... sha256 ok, installed (2 files)
[2/4] fortune 1.0.0: downloading 21604 bytes ... sha256 ok, installed (1 file)
[3/4] banner 1.0.0: downloading 17122 bytes ... sha256 ok, installed (1 file)
[4/4] motd 1.0.0: downloading 17166 bytes ... sha256 ok, installed (1 file)
done.
my_os:/$ motd
my_os:/$ pkg remove fortune
pkg: cannot remove fortune: motd needs it (remove that first)
```

- **패키지 형식 `.mpk`**: 머리(마법 글자, 버전, 항목 수, 몸통 길이, 몸통 CRC-32) 뒤에 파일들을 차례로 붙인 묶음이에요. 첫 파일은 언제나 `MANIFEST`(이름, 버전, 설명, 의존성)예요.
- **저장소 색인 `INDEX`**: 패키지마다 한 줄. 버전, 파일 이름, 크기, **SHA-256**, 의존성, 설명이 들어 있어요. 받은 파일이 색인과 다르면 깔지 않아요.
- **`pkg`** (OS 안): `update`, `search`, `info`, `install`, `remove`, `list`, `upgrade`, `repo`, `help`. 의존성을 따라가서 필요한 순서대로 깔고, 다른 패키지가 필요로 하는 패키지는 지우지 않아요. 순환 의존성, 저장소에 없는 의존성, 깨진 파일, 남의 파일 덮어쓰기는 거절해요.
- **`tools/pkgtool.py`** (내 컴퓨터): 조리법(`packages/<이름>/package.txt`)으로 패키지를 만들고, 색인을 만들고, 패키지 안을 보여 주고, 저장소를 HTTP로 내놓아요. 파이썬 표준 라이브러리만 써요.
- **셸이 `/disk/bin`에서도 프로그램을 찾아요.** `/bin`에 없으면 `/disk/bin`을 봐요. 그래서 설치한 프로그램을 이름만 쳐서 돌려요.
- **사용자 힙 (`sbrk`, 43번 시스템 호출)**: `pkg`는 패키지를 통째로 메모리에 받아 SHA-256을 계산해야 해서, 사용자 프로그램도 메모리를 늘릴 수 있게 했어요. 덕분에 사용자 프로그램에서 `Vec`, `String`을 써요.
- **보기 패키지 7개** (모두 이 단계에서 새로 썼어요): `sayings`(글 모음), `fortune`(한마디, sayings 필요), `banner`(큰 글자), `motd`(오늘의 인사, fortune과 banner 필요), `calc`(계산기), `view`(쪽 넘기며 읽기), `games`(숫자 맞히기, banner 필요).
- **`http ... -o 파일`**: 6단계의 `http` 명령이 받은 내용을 파일로 저장할 수 있어요.

8단계까지의 모든 기능은 그대로예요. 예전 21개 테스트를 포함해 자동 테스트 46개가 BIOS와 UEFI에서 모두 통과했어요.

![9단계: pkg update, search, 의존성까지 깔기, motd 실행](../../screenshots/09-stage9-pkg-install.png)

## 9단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| `sbrk` 시스템 호출(43번), 프로세스마다 힙 끝 기억 | `kernel/src/syscall.rs`, `process.rs`, `task.rs` | `pkg`가 돌아가는 것 자체 |
| 사용자 힙(GlobalAlloc), 파일 도우미, HTTP 받기 | `user/src/heap.rs`, `files.rs`, `httpget.rs` (새 파일) | |
| 패키지 관리자 | `user/src/bin/pkg/` (`main.rs`, `format.rs`, `sha256.rs`, 새 파일) | `pkg help` |
| `/disk/bin`에서 프로그램 찾기 | `user/src/bin/shell.rs` | `pkg install calc` 다음 `calc 1+2` |
| `http -o 파일` | `user/src/bin/http.rs` | `http 10.0.2.2 8080 /INDEX -o /disk/i.txt` |
| 보기 프로그램 6개 | `user/src/bin/fortune.rs`, `banner.rs`, `motd.rs`, `calc.rs`, `view.rs`, `guess.rs` | 패키지로만 깔려요 |
| 패키지 조리법과 데이터 | `packages/` (새 폴더) | |
| 패키지 만들기, 색인, 서버 | `tools/pkgtool.py` (새 파일) | `python3 tools/pkgtool.py all` |
| 패키지 테스트 25개 추가 | `tools/run_tests.py` | `python3 tools/run_tests.py` |

## 패키지 파일 `.mpk`는 이렇게 생겼어요

숫자는 모두 리틀 엔디언이에요.

```
 0        8      10     12          16          20          24
 ┌────────┬──────┬──────┬───────────┬───────────┬───────────┐
 │MYOSPKG1│ 버전 │항목수│ 몸통 길이 │몸통 CRC-32│ 예비 (0)  │   머리 24바이트
 └────────┴──────┴──────┴───────────┴───────────┴───────────┘
 ┌───┬──────────┬─────────┬────────────────────────────┐
 │ 8 │ MANIFEST │ 내용길이│ name: motd                 │   항목 1 (언제나 MANIFEST)
 │   │          │  (u32)  │ version: 1.0.0             │
 │   │          │         │ description: ...           │
 │   │          │         │ depends: fortune, banner   │
 ├───┼──────────┼─────────┼────────────────────────────┤
 │ 8 │ bin/motd │ 17008   │ (ELF 프로그램)              │   항목 2
 ├───┼──────────┼─────────┼────────────────────────────┤
 │...│          │         │                            │   ...
 └───┴──────────┴─────────┴────────────────────────────┘
  경로 길이(u8) | 경로 | 내용 길이(u32) | 내용
```

- **경로는 `/disk` 기준**이에요(`bin/motd` → `/disk/bin/motd`). 풀기 전에 경로를 검사해요. `..`, `/`로 시작, `var/`(패키지 관리자 자리), 28글자 넘는 부분, 영문자·숫자·`.`·`_`·`-` 밖의 글자는 거절해요. 이상한 패키지가 `/disk` 밖이나 설치 기록을 건드리지 못하게 하려는 거예요.
- **CRC-32**는 파일 자체가 깨졌는지 봐요. 저장소 없이 파일 하나를 깔 때(`pkg install /disk/x.mpk`)도 확인할 수 있어요.
- **SHA-256**은 색인에 있어요. 받은 파일의 SHA-256이 색인과 다르면 "다운로드가 깨졌다"고 보고 하나도 깔지 않아요. CRC-32는 우연히 깨진 것만 잘 잡고, SHA-256은 일부러 바꾼 것도 색인과 다르면 잡아요.

의존성은 `depends: fortune, banner`처럼 쉼표로 쓰고, `sayings>=1.0`처럼 **최소 버전**을 붙일 수 있어요. 버전은 숫자를 점으로 이은 것(최대 4칸)이고 칸마다 숫자로 비교해요(`1.10.0`이 `1.9.0`보다 커요).

## 저장소 색인 `INDEX`

`pkgtool.py`가 `repo/` 안의 `.mpk`를 모두 읽어 만들어요. 한 줄에 패키지 하나이고, `#`로 시작하는 줄은 설명이에요.

```
# 이름|버전|파일|크기|sha256|의존성|설명
fortune|1.0.0|fortune-1.0.0.mpk|21604|e84e4341...|sayings>=1.0|prints a random saying
motd|1.0.0|motd-1.0.0.mpk|17166|861cc6f5...|fortune,banner|message of the day: a big title and a saying
```

`pkg update`는 이 파일을 `GET /INDEX`로 받아 `/disk/var/pkg/index`에 저장해요. `search`, `info`, `install`은 모두 이 사본을 봐요. 저장소 주소는 `/disk/var/pkg/repo`에 있고 기본은 `10.0.2.2 8080`이에요(`pkg repo IP PORT`로 바꿔요).

## 설치는 이렇게 해요

`pkg install motd`를 치면:

1. **계획 세우기 (의존성 풀기)**: 색인에서 motd를 찾고, 의존성을 깊이 우선으로 따라가요. 의존성을 먼저 목록에 넣고 자기를 나중에 넣어서(후위 순서) **필요한 것이 언제나 먼저** 깔려요.
   ```
   motd ──┬── fortune ── sayings>=1.0
          └── banner
   깔 순서: sayings, fortune, banner, motd
   ```
   - 지금 따라가는 길(스택)에 같은 이름이 또 나오면 **순환**이에요: `dependency cycle: loop-a -> loop-b -> loop-a`.
   - 색인에 없는 의존성은 거절해요: `lonely needs 'ghost', which is not in the repository`.
   - 이미 깔려 있고 최소 버전을 만족하는 의존성은 건너뛰어요. 버전이 모자라면 색인의 새 버전을 계획에 넣어요.
   - 내가 고른 패키지가 이미 최신이면 `already installed (newest)`예요.
2. **받기와 확인**: 계획 순서대로 `GET /파일이름.mpk`를 해요. 1 MiB까지 메모리에 받고, **크기와 SHA-256을 색인과 비교**해요.
3. **풀기와 검사**: 머리, CRC-32, 항목 구조, 경로를 검사하고, MANIFEST의 이름과 버전이 색인과 같은지 봐요. 의존성이 정말 깔려 있는지도 다시 봐요.
4. **충돌 검사**: 깔 파일이 **다른 패키지 것**이면 거절해요. 어느 패키지 것도 아닌 파일(내가 직접 만든 `/disk/bin/calc` 같은 것)이 있어도 덮어쓰지 않고 거절해요: `already exists and is not from any package. move it away first`.
5. **쓰기**: 필요한 디렉터리를 만들고 파일을 써요. 업그레이드면 새 버전에 없는 옛 파일을 지워요.
6. **기록 남기기**: 마지막에 `/disk/var/pkg/installed/<이름>`에 매니페스트와 깐 파일 목록(`file: bin/motd`)을 쓰고 디스크를 `sync`해요. 기록을 맨 끝에 쓰니까, 기록이 있으면 파일도 다 있다는 뜻이에요.

**지우기** (`pkg remove`)는 설치 기록을 모두 읽어 이 패키지를 필요로 하는 패키지가 있으면 거절해요. 없으면 기록에 있는 파일을 지우고, 비게 된 디렉터리(맨 위 `bin`, `share` 같은 것은 빼고)를 지우고, 기록을 지워요.

**올리기** (`pkg upgrade`)는 색인보다 버전이 낮은 설치된 패키지를 모두 모아 같은 계획 세우기에 넣어요. 그래서 `sayings`와 `fortune`을 함께 올리면 `sayings`가 먼저 올라가요.

![9단계: 깨진 패키지 거절, 내 파일을 덮어쓰지 않기, upgrade, 순환 의존성](../../screenshots/10-stage9-upgrade.png)

## 사용자 힙: `sbrk`

```
사용자 주소 공간 (9단계)
0x0000_0080_0000_0000  프로그램 (ELF)
0x0000_0090_0000_0000  힙 시작 ── sbrk로 위로 늘어나요 (최대 16 MiB)
            ...
            스택 (위에서 아래로)
```

`sbrk(n)`은 힙 끝을 n바이트 늘리고 **예전 끝**을 돌려줘요(`sbrk(0)`은 지금 끝 보기). 커널은 새 페이지에 0으로 채운 프레임을 붙여요(사용자, 쓰기 가능, 실행 금지). 메모리가 모자라면 붙인 것을 되돌리고 실패를 돌려줘요. `fork`하면 자식은 부모의 힙 끝을 물려받고, 페이지는 다른 메모리처럼 copy-on-write로 나눠 써요.

사용자 쪽 `ulib::heap`은 `GlobalAlloc`을 구현한 작은 할당기예요. 빈 덩어리를 주소 순 목록으로 두고 처음 맞는 것을 쓰고(first fit), 돌려받으면 이웃과 합쳐요. 모자라면 `sbrk`로 64 KiB 이상씩 늘려요.

## 해 보기: 패키지 서버 띄우고 깔기

**이 폴더(맨 위 Cargo.toml이 있는 곳)에서** 터미널 두 개를 써요.

```
# 터미널 1: 빌드하고 패키지와 색인을 만든 다음 서버 띄우기
cargo build
python3 tools/pkgtool.py all            # packages/ → repo/*.mpk, repo/INDEX
python3 tools/pkgtool.py serve repo     # 127.0.0.1:8080. Ctrl+C로 멈춰요

# 터미널 2: OS 켜기
cargo run                               # 또는 cargo run -- bios
```

QEMU의 사용자 네트워크에서는 OS가 `10.0.2.2`로 보내면 내 컴퓨터의 `127.0.0.1`로 가요. 그래서 서버는 `127.0.0.1`에만 열려 있어도 되고, 바깥 인터넷이나 다른 컴퓨터에는 보이지 않아요. OS 안에서:

```
pkg update                    # 색인 받기
pkg search                    # 전부 보기 (pkg search game 처럼 거르기)
pkg info motd                 # 자세히
pkg install motd              # 의존성까지 4개
motd                          # 큰 제목과 오늘의 한마디
fortune -c                    # 글이 몇 개인지 (13)
pkg install calc view games
calc (1+2)^10 % 7             # 4. 그냥 calc 치면 대화식
view /disk/share/doc/calc.txt # q로 끝, /단어로 찾기
guess                         # 숫자 맞히기
pkg list
pkg remove fortune            # 거절: motd가 필요로 해요
pkg remove motd
shutdown                      # 다시 켜도 pkg list가 그대로예요
```

8080번이 이미 쓰이고 있으면 `serve repo --port 8099`로 띄우고 OS에서 `pkg repo 10.0.2.2 8099`를 치세요.

## 내 패키지 만들기

1. 프로그램이 필요하면 `user/src/bin/<이름>.rs`를 만들어요(보기: `user/src/bin/fortune.rs`). `user/` 아래 `bin`은 저절로 빌드돼요. `/bin`(램디스크)에도 넣고 싶을 때만 `build.rs`의 `PROGRAMS`에 이름을 넣으세요. 패키지 전용이면 넣지 마세요.
2. `packages/<이름>/package.txt` 조리법을 써요.
   ```
   # hello2: 내가 만든 첫 패키지
   name: hello2
   version: 1.0.0
   description: says hello from a package
   depends: banner, sayings>=1.0
   file: bin/hello2 <- @hello2                 # @이름 = 빌드한 사용자 프로그램
   file: share/doc/hello2.txt <- hello2.txt    # 그 밖은 조리법 폴더 기준 파일
   ```
   이름은 영어 소문자·숫자·`-`로 20글자까지예요. 데이터 파일은 프로그램 없이 패키지가 될 수 있어요(`packages/sayings`).
3. 만들고 확인하고 색인을 다시 만들어요.
   ```
   cargo build
   python3 tools/pkgtool.py build packages/hello2     # repo/hello2-1.0.0.mpk
   python3 tools/pkgtool.py inspect repo/hello2-1.0.0.mpk
   python3 tools/pkgtool.py index repo
   ```
   `all`을 치면 `packages/`의 모든 조리법을 다시 만들고 색인까지 만들어요. 새 버전을 내려면 `version:`을 올리거나 `build ... --version 1.1.0`을 쓰고, 색인을 만든 다음 OS에서 `pkg update`, `pkg upgrade`를 치세요.

서버 없이 파일 하나로도 깔 수 있어요: `http 10.0.2.2 8080 /hello2-1.0.0.mpk -o /disk/h.mpk` 다음 `pkg install /disk/h.mpk`. 이때는 색인의 SHA-256이 없어서 CRC-32와 구조만 확인해요.

## 자동 테스트 (46개)

```
python3 tools/run_tests.py            # BIOS
python3 tools/run_tests.py uefi       # UEFI
python3 tools/run_tests.py --shots 사진폴더
```

8단계의 21개에 패키지 테스트 25개를 더했어요. 스크립트가 직접 패키지를 만들고 내 컴퓨터의 빈 포트에 서버 세 개를 띄워요(정상 저장소, 새 버전과 순환·없는 의존성이 든 저장소, 한 바이트를 바꾼 깨진 저장소). 확인하는 것: `pkg update`, `search`, 의존성까지 4개 설치와 순서, 설치한 프로그램 실행(`motd`, `fortune`, `calc`), `list`, 다른 패키지가 필요로 할 때 지우기 거절, 깨진 다운로드 거절(SHA-256), 깨진 파일 거절(CRC-32), 어느 패키지 것도 아닌 파일 덮어쓰지 않기, `upgrade`(의존성 먼저), 순환 의존성과 없는 의존성 거절, 그리고 **재부팅한 뒤에도 설치 기록과 프로그램이 남는지**, 재부팅 뒤 `remove`와 "command not found". 이 단계를 만들면서 BIOS와 UEFI에서 모두 46개 통과를 확인했어요.

![재부팅한 뒤: pkg list가 그대로, motd 실행, 지우고 나면 command not found](../../screenshots/11-stage9-after-reboot.png)

## 시스템 호출 (9단계에서 늘어난 것)

| 번호 | 이름 | 인자 | 돌려주는 것 |
|---|---|---|---|
| 43 | `sbrk` | 늘릴 바이트 수(0이면 보기만) | 예전 힙 끝, 실패하면 음수 |

## 지금의 한계 (9단계)

- **서명이 없어요.** SHA-256은 "받은 파일이 색인과 같다"만 보여 줘요. 색인과 패키지를 둘 다 바꿀 수 있는 사람(서버를 차지하거나 중간에서 가로챈 사람)은 막지 못해요. 진짜 패키지 관리자는 색인에 서명하고 OS에 공개 키를 넣어 둬요.
- **HTTPS가 아니라 그냥 HTTP예요.** 우리 TCP 위에 TLS가 없어요. 그래서 QEMU 안 네트워크(10.0.2.2)에서만 쓰도록 만들었어요.
- **설치가 한 번에 되거나 안 되거나(원자적)가 아니에요.** 파일을 쓰는 도중 꺼지면 기록 없는 파일이 남을 수 있어요. 다음 설치 때 "어느 패키지 것도 아닌 파일"로 거절되니 손으로 지워야 해요. 저널이 없어요.
- **버전 조건은 `>=`뿐이에요.** 고정(`=`), 상한(`<`), 내리기(downgrade), 같은 기능을 하는 다른 패키지(provides) 같은 건 없어요. 색인에는 패키지마다 버전 하나만 있어요.
- **패키지는 통째로 메모리에 받아요.** 한 패키지 최대 1 MiB, 파일 하나 최대 268 KiB(MyFS 한계), 디스크 전체 4 MiB예요.
- **공유 라이브러리가 없어요.** 프로그램마다 ulib를 품고 있어요(17~22 KiB). 의존성은 "다른 프로그램을 불러 쓰거나 데이터를 읽는다"는 뜻이에요(motd가 banner와 fortune을 실행).
- **쓰지 않게 된 의존성을 저절로 지우지 않아요**(autoremove 없음). `pkg remove motd` 뒤에도 fortune, banner는 남아요.
- **사용자 힙은 커널에 돌려주지 않아요.** 늘리기만 하고, 프로그램이 끝날 때 한꺼번에 돌아가요. 최대 16 MiB.
- 서버는 파이썬 `http.server`로 만든 시험용이에요. 내 컴퓨터 안(`127.0.0.1`)에서만 쓰세요.
- 이어진 한계(8단계까지): 시그널은 끝내기뿐, 따옴표와 변수 없는 셸, 8259 PIC, 글자만 그리는 화면, 저널링 없는 디스크, CPU 하나.

## 다음에 해 볼 만한 것

- **서명:** 색인에 Ed25519 서명을 붙이고 OS에 공개 키를 넣어 두기. SHA-256은 이미 있으니 서명 확인만 더하면 돼요.
- **셸 다듬기:** 따옴표, `2>`, `$?`, `&&`, 명령 기록. 이제 사용자 힙이 있어서 훨씬 쉬워요.
- **설치 저널:** "이 패키지를 깔기 시작함"을 먼저 적어 두고, 켤 때 끝나지 않은 설치를 치우기.
- **그래픽:** 픽셀 그리기, 마우스, 창.

## 파일 설명 (9단계에서 바뀐 것)

| 파일 | 하는 일 |
|---|---|
| `kernel/src/syscall.rs` | `sbrk`(43번), fork할 때 힙 끝 물려주기 |
| `kernel/src/process.rs` | 힙 자리(`HEAP_START`, `HEAP_MAX`), 새 프로세스의 힙 끝 |
| `kernel/src/task.rs` | `UserInfo.heap_end` |
| `user/src/heap.rs` | **사용자 힙 할당기** (새 파일) |
| `user/src/files.rs` | 파일 통째로 읽고 쓰기, 디렉터리 만들기, 이름 목록 (새 파일) |
| `user/src/httpget.rs` | HTTP/1.0 GET으로 받기, 크기 검사 (새 파일) |
| `user/src/bin/pkg/main.rs` | **패키지 관리자**: 명령, 의존성 풀기, 설치, 지우기, 설치 기록 |
| `user/src/bin/pkg/format.rs` | `.mpk`, MANIFEST, INDEX 읽기, 버전 비교, 경로 검사, CRC-32 |
| `user/src/bin/pkg/sha256.rs` | SHA-256 (직접 구현) |
| `user/src/bin/fortune.rs`, `banner.rs`, `motd.rs`, `calc.rs`, `view.rs`, `guess.rs` | 패키지로 나눠 주는 보기 프로그램 |
| `user/src/bin/shell.rs` | `/disk/bin`에서도 프로그램 찾기, 도움말 |
| `user/src/bin/http.rs` | `-o 파일`로 저장 |
| `packages/*/package.txt` | 보기 패키지 7개의 조리법, `packages/sayings`의 글 모음 |
| `tools/pkgtool.py` | **패키지 만들기, 색인, 살펴보기, 서버** (새 파일) |
| `tools/run_tests.py` | 패키지 테스트 25개 추가 |
| `build.rs` | `pkg`를 `/bin`에 넣기 |
| `rootfs/README.txt`, `rootfs/docs/syscalls.txt` | 9단계 안내, 시스템 호출 목록 |

`repo/`는 `pkgtool.py all`이 만드는 폴더라서 zip에는 넣지 않았어요. 위 "해 보기"처럼 한 번 만들면 돼요.

---

[← 단계 목록](README.md) · [← 10단계](stage-10.md) · [8단계 →](stage-08.md)
