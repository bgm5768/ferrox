[← 단계 목록](README.md) · [← 11단계](stage-11.md) · [9단계 →](stage-09.md)

# 10단계: 패키지 서명

> 아래부터는 10단계 README예요. 10단계 기능은 11단계에서도 모두 돼요.

9단계의 패키지 관리자는 받은 파일이 색인(`INDEX`)에 적힌 SHA-256 지문과 같은지만 봤어요. 그런데 색인도 같은 서버에서 오니까, 서버를 차지하거나 중간에서 통신을 가로챈 사람이 **가짜 패키지와 그 지문을 적은 가짜 색인을 함께** 주면 막을 수 없었어요. 10단계에서는 **패키지 서명**을 넣었어요. 내 컴퓨터에서 비밀 키로 색인과 패키지에 Ed25519 서명을 하고, OS는 이미지에 구워 둔 공개 키로 확인해요. 서명이 맞지 않으면 아무것도 저장하거나 설치하지 않아요.

```
my_os:/$ pkg update
fetching http://10.0.2.2:8080/INDEX ...
signature ok: signed by mykey (687b08e1b97c71e4)
7 packages available (index serial 1797059950)

my_os:/$ pkg update                         # 누가 games를 바꾸고 색인의 지문도 고쳐 쓴 저장소
pkg: INDEX: the signature by key mykey (687b08e1b97c71e4) does NOT match. the file was changed after it was signed. refused

my_os:/$ pkg install /disk/e.mpk            # 남의 키로 서명한 패키지 파일
pkg: /disk/e.mpk is signed only by key(s) this OS does not trust: de95c13938251502. refused
```

- **Ed25519 서명**: 키 한 쌍(비밀 키 32바이트, 공개 키 32바이트), 서명 64바이트. 비밀 키가 있어야만 서명을 만들 수 있고, 공개 키로는 확인만 할 수 있어요. 내용이 한 바이트라도 바뀌면 서명이 맞지 않아요.
- **무엇에 서명하나**: 색인(`INDEX` → `INDEX.sig`)과 패키지마다(`calc-1.0.0.mpk` → `calc-1.0.0.mpk.sig`).
  - 저장소에서 설치할 때: **서명 → 색인 → 색인의 SHA-256 → 패키지** 순서로 믿음이 이어져요. 서명된 색인이 각 패키지의 지문을 보증하니, 패키지마다 서명을 또 받을 필요가 없어요(apt도 이렇게 해요).
  - 파일에서 설치할 때(`pkg install FILE.mpk`): 색인이 없으니 옆의 `FILE.mpk.sig`로 패키지 자체를 확인해요. `.sig`가 없으면 거절해요.
- **믿는 공개 키**: 프로젝트의 `keys/*.pub`를 `cargo build`가 OS 이미지의 `/etc/pkg/keys/`에 구워 넣어요. 그 밖에 `pkg key add FILE.pub`로 디스크(`/disk/var/pkg/keys/`)에 더할 수도 있어요. 이때 OS는 키의 지문(id)을 보여 주고 `y/N`을 물어요.
- **되돌리기 막기**: 색인에 일련번호(`serial:`)가 있고 서명이 그 줄까지 덮어요. 이미 받은 것보다 번호가 작은 색인은 거절해요. 누가 예전 색인(과 예전의 진짜 서명)을 다시 내밀어서, 구멍이 알려진 옛 버전을 깔게 하는 공격을 막아요.
- **키 바꾸기**: 서명 파일에 여러 키의 서명이 함께 들어갈 수 있고, OS는 믿는 키의 서명 하나만 맞으면 받아요. 그래서 옛 키와 새 키로 함께 서명하는 동안 키를 천천히 바꿀 수 있어요.
- **`tools/pkgtool.py`**: `keygen`(키 만들기), `sign`, `verify`, `keys`, `selftest`가 새로 생겼고, `build`, `index`, `all`이 저절로 서명해요. 여전히 파이썬 표준 라이브러리만 써요(Ed25519를 `tools/myos_ed25519.py`에 직접 구현).
- **`pkg`**: `pkg key list|add|remove`, `update`에서 서명·일련번호 확인, 저장해 둔 색인도 읽을 때마다 서명을 다시 확인, `info`에 "누가 서명한 색인인지" 표시.

8단계까지의 기능과 9단계의 패키지 관리자는 그대로예요. 예전 테스트를 포함해 자동 테스트 69개가 BIOS와 UEFI에서 모두 통과했어요.

![10단계: 서명 없는 저장소, 남의 키로 서명한 저장소와 파일은 거절하고, 바르게 서명한 파일은 설치](../../screenshots/10-stage10-signatures.png)

## 10단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 서명 확인, 믿는 키 읽기 | `user/src/bin/pkg/sign.rs` (새 파일) | `pkg update` |
| `update`의 서명·일련번호 확인, `pkg key`, 파일 설치의 `.sig` 확인 | `user/src/bin/pkg/main.rs` | `pkg key list` |
| 색인의 `serial:` 줄 | `user/src/bin/pkg/format.rs` | `pkg info calc` |
| Ed25519 확인 계산 | `user/Cargo.toml`에 `ed25519-compact` 크레이트 | |
| 공개 키를 이미지의 `/etc/pkg/keys/`에 굽기 | `build.rs` | `ls /etc/pkg/keys` |
| 키 만들기, 서명, 검사 | `tools/pkgtool.py`, `tools/myos_ed25519.py` (새 파일) | `python3 tools/pkgtool.py selftest` |
| 서명 테스트 23개 추가 | `tools/run_tests.py` | `python3 tools/run_tests.py` |
| 화면 윗줄 "stage 10", 램디스크 안내 | `kernel/src/console.rs`, `rootfs/README.txt` | |

## 처음 한 번: 내 서명 키 만들기

**이 폴더(맨 위 Cargo.toml이 있는 곳)에서** 해요. 키가 없으면 `pkg`는 모든 저장소를 거절해요(`cargo build`도 경고를 보여 줘요).

```
python3 tools/pkgtool.py keygen mykey
```

```
made key 'mykey'  id 687b08e1b97c71e4
  secret key: /home/나/.config/my_os/keys/mykey.secret   (keep it to yourself, back it up)
  public key: keys/mykey.pub
```

- **비밀 키** `~/.config/my_os/keys/mykey.secret`: 서명할 때만 써요. 일부러 **프로젝트 폴더 밖**에 만들어요. 프로젝트를 zip으로 묶거나 git에 올려도 따라가지 않게요. 나만 읽을 수 있게(권한 600) 만들어요. 잃어버리면 같은 키로 다시 서명할 수 없으니 따로 백업해 두세요. 누가 이 파일을 가져가면 내 OS가 믿는 패키지를 만들 수 있어요.
- **공개 키** `keys/mykey.pub`: 남에게 보여 줘도 돼요. 다음 `cargo build` 때 OS 이미지에 들어가요.
- **id**: 공개 키의 SHA-256 앞 8바이트예요. 사람이 키를 알아보는 이름표예요.

그다음은 9단계와 같아요. 다만 `cargo build`를 키를 만든 **뒤에** 해야 이미지가 그 키를 믿어요.

```
# 터미널 1
cargo build                             # keys/mykey.pub가 이미지의 /etc/pkg/keys/에 들어가요
python3 tools/pkgtool.py all            # 패키지와 색인을 만들고 mykey로 서명해요
python3 tools/pkgtool.py verify repo    # (선택) 서명과 지문이 모두 맞는지 내 컴퓨터에서 검사
python3 tools/pkgtool.py serve repo

# 터미널 2
cargo run
```

OS 안에서:

```
pkg key list                  # mykey  687b08e1b97c71e4  built into the OS image
pkg update                    # signature ok: signed by mykey (...)
pkg install motd
pkg info motd                 # checked by : index serial ..., signed by mykey (...)
```

9단계 때 디스크에 받아 둔 색인은 서명이 없어서 "run: pkg update"라고 나와요. `pkg update`를 한 번 하면 돼요. 이미 설치한 패키지는 그대로예요.

## 서명은 이렇게 생겼어요

공개 키 파일 `keys/mykey.pub`:

```
my_os public key 1
name: mykey
id: 687b08e1b97c71e4
key: 14c729daa306671c888f8ed6dab9848c2b1278176ba17fb9519487df61d0e39f
```

서명 파일 `repo/INDEX.sig` (키를 바꾸는 중이라 두 키로 서명한 예):

```
my_os signature 1
file: INDEX
# signed by mykey
key: 687b08e1b97c71e4
sig: 9a8677479df9919a549a15bd7ade2106576c59948d2c8deddd7af4279ecc64e7bf620e8474b4c1265ade911e3efd3fdcd92d41dfc4670e9427ed18e26cd5c206
# signed by newkey
key: 9edeefaf31b46b80
sig: 508adfa8f6c238dc3c1df7ad48b2408e33fd98a6b511ea681c4e4bf4532ed89aaa521dd9c983b16173adaf7bf7e018ef75ee2303368dbecaef757b66a5d7150e
```

서명하는 메시지는 파일 내용 그대로가 아니라 **문맥 + 내용**이에요. 색인은 `"my_os signed INDEX v1\0"`, 패키지는 `"my_os signed package v1\0"`을 앞에 붙여요. 이렇게 나눠 두면 패키지에 한 서명을 떼어다 색인의 서명인 척 쓸 수 없어요.

색인 맨 위에는 일련번호가 있어요. `pkgtool.py index`는 지금 시각(초)과 "예전 번호 + 1" 중 큰 값을 써서 언제나 커지게 해요.

```
# my_os package index, made by tools/pkgtool.py. one package per line:
# name|version|file|size|sha256|depends|description
serial: 1797059950
banner|1.0.0|banner-1.0.0.mpk|17122|de9427ff...|...
```

## OS는 이렇게 확인해요

`pkg update`:

1. `/INDEX`와 `/INDEX.sig`를 받아요. `.sig`가 없으면(404) "not signed. refused".
2. 믿는 키를 모아요: `/etc/pkg/keys/*.pub`(이미지) + `/disk/var/pkg/keys/*.pub`(`pkg key add`). 키 파일의 id가 키와 맞는지, 쓸 수 있는 Ed25519 점인지도 봐요.
3. `.sig`의 서명 중 **믿는 키의 것**을 확인해요. 하나라도 맞으면 통과. 믿는 키의 서명이 틀렸으면 "does NOT match", 믿는 키의 서명이 아예 없으면 "signed only by key(s) this OS does not trust".
4. 그다음에야 색인을 읽어요(서버가 준 내용을 하나라도 믿기 전에 서명부터).
5. 이미 받아 둔 색인보다 `serial`이 작으면 거절해요.
6. `/disk/var/pkg/index`와 `index.sig`를 함께 저장해요. `search`, `install` 같은 명령이 색인을 읽을 때마다 서명을 다시 확인해요. 디스크의 파일이 바뀌었을 수도 있으니까요.

![위조한 색인과 바뀐 패키지 파일은 서명이 맞지 않아 거절](../../screenshots/10-stage10-forged-index.png)

`pkg install NAME`은 9단계와 같아요. 받은 파일의 크기와 SHA-256이 (서명된) 색인과 맞아야 해요.

`pkg install FILE.mpk`는 `FILE.mpk.sig`를 읽어 패키지 자체의 서명을 확인한 뒤에 CRC-32와 구조를 검사해요.

`pkg repo IP PORT`로 저장소를 바꾸면 받아 둔 색인을 지워요. 일련번호는 저장소마다 따로라서, 다른 저장소의 색인과 비교하면 안 되니까요.

Ed25519 계산 자체는 [`ed25519-compact`](https://crates.io/crates/ed25519-compact) 크레이트(의존성 없음, `no_std`)가 해요. 암호 계산은 직접 짜면 아주 미묘하게 틀리기 쉬워서(작은 차수의 점, 정규화되지 않은 `s` 같은 함정), OS 안에서는 많이 쓰이고 검토된 구현을 빌려 왔어요. `default-features = false`로 `std`와 난수 없이 확인 기능만 쓰고, `opt_size`로 미리 계산한 표를 줄였어요(`pkg`가 298 KiB → 126 KiB. 램디스크 파일 하나의 한계가 256 KiB예요). 내 컴퓨터 쪽 `tools/myos_ed25519.py`는 RFC 8032의 참고 구현을 옮긴 거예요. `python3 tools/pkgtool.py selftest`가 RFC의 시험 값으로 검사하고, 이 단계를 만들면서 무작위 키·메시지 200개로 파이썬 `cryptography` 라이브러리와 공개 키와 서명이 바이트 단위로 같은 것도 확인했어요.

## 내 패키지에 서명하기

`build`, `index`, `all`이 저절로 서명해요. 어느 키로 할지는 이 순서로 정해요.

1. `--key NAME` (여러 번 줄 수 있어요: `--key oldkey --key newkey`)
2. 환경 변수 `MYOS_PKG_KEY` (쉼표로 여럿)
3. `~/.config/my_os/keys/`에 비밀 키가 하나뿐이면 그것

```
python3 tools/pkgtool.py build packages/hello2       # repo/hello2-1.0.0.mpk + .mpk.sig
python3 tools/pkgtool.py index repo                  # repo/INDEX + INDEX.sig (serial이 올라가요)
python3 tools/pkgtool.py inspect repo/hello2-1.0.0.mpk
python3 tools/pkgtool.py verify repo                 # 전부 검사. 문제가 있으면 BAD로 알려 줘요
python3 tools/pkgtool.py sign repo/old.mpk           # .sig만 다시 만들기
python3 tools/pkgtool.py keys                        # 내 공개 키, 비밀 키 목록
```

**패키지 파일을 따로 옮겨 깔 때는 `.sig`도 같이** 옮겨야 해요.

```
http 10.0.2.2 8080 /hello2-1.0.0.mpk -o /disk/h.mpk
http 10.0.2.2 8080 /hello2-1.0.0.mpk.sig -o /disk/h.mpk.sig
pkg install /disk/h.mpk
```

## 키 바꾸기와 다른 사람의 키

**키를 바꾸고 싶을 때** (예: 옛 키를 너무 오래 썼거나, 새 컴퓨터로 옮길 때):

1. `python3 tools/pkgtool.py keygen newkey`
2. 한동안 두 키로 서명해요: `python3 tools/pkgtool.py all --key mykey --key newkey`
3. `cargo build`로 새 이미지에 두 공개 키를 다 넣어요. 이미 쓰는 OS에는 `pkg key add`로 newkey를 더해요.
4. 모든 OS가 newkey를 믿게 되면 `keys/mykey.pub`를 지우고 다시 빌드, 서명도 `--key newkey`로만.

**비밀 키를 잃어버렸거나 남에게 넘어갔을 때**: 그 키의 `.pub`를 `keys/`에서 지우고 다시 빌드하세요. `pkg key add`로 더한 키라면 `pkg key remove ID`. 그 키로 서명한 것은 그 순간부터 모두 거절돼요.

**다른 사람의 저장소를 믿고 싶을 때**: 그 사람의 공개 키 파일을 받아서 `pkg key add FILE.pub`. OS가 id를 보여 주면, **그 사람이 따로(메신저, 직접 만나서) 알려 준 id와 같은지 눈으로 비교**한 다음에만 `y`를 누르세요. 공개 키를 저장소에서 같이 받으면 그 저장소를 가로챈 사람이 자기 키를 줄 수도 있어요. 지문 비교가 그걸 막는 유일한 단계예요.

## 자동 테스트 (69개)

```
python3 tools/run_tests.py            # BIOS
python3 tools/run_tests.py uefi       # UEFI
python3 tools/run_tests.py --shots 사진폴더
```

테스트는 `target/test-keys/`에 시험용 키 세 개를 새로 만들고, `MYOS_PKG_KEYS`로 그 중 `test-main`만 이미지에 구워 넣어요(내 `keys/`와 `~/.config/my_os/keys`는 건드리지 않아요). 저장소는 일곱 개를 띄워요.

| 저장소 | 무엇 | 기대하는 결과 |
|---|---|---|
| `test-repo` | test-main으로 서명 (serial 1000) | 받아요 |
| `test-repo2` | 새 버전들, test-main과 test-other **두 키**로 서명 (serial 2000) | 받아요 (믿는 키 하나만 맞으면 돼요) |
| `test-repobad` | games의 한 바이트를 바꿈, 색인과 서명은 그대로 | 색인은 받고 games는 SHA-256으로 거절 |
| `test-repoforged` | games를 가짜로 바꾸고 **색인의 크기와 지문도 고쳐 씀**, 서명은 옛것 | 색인부터 "does NOT match"로 거절 |
| `test-repounsigned` | `INDEX.sig` 없음 | "not signed"로 거절 |
| `test-repoevil` | 믿지 않는 test-evil 키로 서명 | "does not trust"로 거절 |
| `test-reponew` | test-other로만 서명 (serial 3000) | 처음엔 거절, `pkg key add` 뒤에 받아요 |

10단계에서 더한 시험: 이미지에 구운 키가 `pkg key list`에 보이는지, `update`가 서명자와 serial을 알려 주는지, `.sig` 없는 파일 거절, 바뀐 패키지 파일과 그 원래 서명 거절, 위조한 색인 거절과 아무것도 저장하지 않았는지, 서명 없는 저장소 거절, 남의 키로 서명한 저장소와 파일 거절, 바르게 서명한 파일은 설치, **되돌리기**(같은 저장소가 serial 1000짜리 진짜 옛 색인을 내밀면 거절, 같은 번호는 통과), `pkg key add`에서 `n`이면 안 더하고 `y`면 더하기, 더한 키로 새 저장소 받기, 이미지에 구운 키는 지울 수 없음, 재부팅 뒤에도 더한 키가 남는지, `pkg key remove` 뒤에는 저장해 둔 색인도 믿지 않는지.

9단계 테스트 가운데 바뀐 것이 두 가지 있어요. 깨진 로컬 파일(CRC-32) 시험은 이제 `.sig`가 있어야 CRC 검사까지 가서, `.sig`가 없을 때의 거절과 `.sig`가 있을 때의 CRC 거절 두 개로 나눴어요. "motd를 지운 뒤 banner를 필요로 하는 패키지가 없다"는 시험은, 10단계 시험에서 games(banner가 필요)를 설치하게 되어 "motd가 더는 필요로 하지 않는다"로 고쳤어요.

![키 바꾸기: 처음엔 거절, pkg key add로 id를 확인하고 y, 그다음 받아요](../../screenshots/10-stage10-key-add.png)

## 지금의 한계 (10단계)

- **사용자와 권한이 없어요.** 서명은 "네트워크로 온 것"을 지켜요. OS 안에서 도는 프로그램은 누구나 `/disk/var/pkg/keys/`에 키를 쓰거나 `/disk/bin`에 파일을 바로 쓸 수 있어요. 진짜 OS는 이런 곳을 관리자만 쓰게 막아요.
- **색인에 유효 기간이 없어요.** OS에 믿을 만한 시계(RTC)를 아직 안 읽어서, "이 색인은 7일 뒤 만료" 같은 걸 못 해요. 그래서 공격자가 **새 색인이 나온 걸 숨기고** 예전(하지만 내가 받은 것보다 새거나 같은) 색인을 계속 주는 "얼려 두기"는 막지 못해요. 되돌리기(더 옛것)는 막아요.
- **키를 거둬들이는 목록(revocation)이 없어요.** 키를 빼려면 이미지를 다시 빌드하거나 `pkg key remove`를 손으로 해야 해요.
- **키마다 할 수 있는 일을 나누지 않아요.** 믿는 키는 어떤 패키지든 서명할 수 있어요(Debian이나 TUF처럼 "이 키는 이 저장소만" 같은 제한이 없어요).
- **서명은 HTTPS를 대신하지 않아요.** 내용이 바뀌지 않았다는 건 보장하지만, 무엇을 받는지는 여전히 다른 사람이 볼 수 있어요.
- **`pkgtool.py`의 서명 계산은 실행 시간이 일정하지 않아요(상수 시간 아님).** 내 컴퓨터에서 내가 서명하는 데는 괜찮지만, 남의 요청을 받아 서명하는 서버로 쓰면 안 돼요. 또 비밀 키 파일은 암호로 잠그지 않았어요. 내 컴퓨터의 계정을 잘 지키세요.
- 진짜 하드웨어, `pkg upgrade` 도중 꺼짐(저널 없음) 같은 9단계까지의 한계는 그대로예요.

## 다음에 해 볼 만한 것

- **그래픽:** 픽셀 그리기, 이중 버퍼, PS/2 마우스, 창. 7단계에서 프레임버퍼를 이미 받아 뒀어요.
- **셸 다듬기:** 따옴표, `2>`, `$?`, `&&`, 명령 기록.
- **시계(RTC)와 색인 만료:** CMOS 시계를 읽고, 색인에 "유효 기간"을 넣어 얼려 두기 공격도 막기.
- **설치 저널:** 도중에 꺼져도 깨끗하게 되돌리기.

## 파일 설명 (10단계에서 바뀐 것)

| 파일 | 하는 일 |
|---|---|
| `user/src/bin/pkg/sign.rs` | **서명 확인** (새 파일): 키 파일·서명 파일 읽기, 믿는 키 모으기, Ed25519 확인 |
| `user/src/bin/pkg/main.rs` | `update`의 서명·serial 확인, 저장한 색인 다시 확인, `pkg key`, 파일 설치의 `.sig` |
| `user/src/bin/pkg/format.rs` | 색인의 `serial:` 줄 |
| `user/Cargo.toml`, `user/Cargo.lock` | `ed25519-compact` 2.6 (`default-features = false`, `opt_size`) |
| `build.rs` | `keys/*.pub`(또는 `MYOS_PKG_KEYS`)를 `/etc/pkg/keys/`에. `.secret`은 절대 넣지 않고 경고 |
| `tools/myos_ed25519.py` | **Ed25519** (RFC 8032 참고 구현, 새 파일) |
| `tools/pkgtool.py` | `keygen`, `sign`, `verify`, `keys`, `selftest`, 저절로 서명, `serial` |
| `tools/run_tests.py` | 시험용 키와 저장소, 서명 테스트 23개 |
| `kernel/src/console.rs` | 화면 윗줄 "stage 10" |
| `rootfs/README.txt` | 10단계 안내 |
| `.gitignore` | `*.secret` |

`keys/`는 비어 있는 채로 나눠 줘요. 키는 각자 `keygen`으로 만들어야 해요. `repo/`, `target/`도 zip에는 없어요.

---

[← 단계 목록](README.md) · [← 11단계](stage-11.md) · [9단계 →](stage-09.md)
