[← 단계 목록](README.md) · [50단계 →](stage-50.md)

# 51단계: 서명된 프로그램만 실행

[로드맵](../ROADMAP.md) C묶음의 "서명된 프로그램만 실행"을 했어요. 38단계의 정책은 "어느 경로의 프로그램을 실행해도 되나"를 지켜요. 하지만 그 경로에 쓸 수 있는 사람은 아무 프로그램이나 갖다 놓을 수 있어요. 에이전트가 인터넷에서 받아 온 실행 파일, 누군가 바꿔 놓은 `/bin/git`, 메모리에만 있는 프로그램이 그래요.

이제 커널이 "이 내용을 믿을 수 있나"를 봐요. 켜 두면 VM 이미지에 들어 있던 프로그램과, 믿는 키로 서명된 프로그램만 돌아요. 경로나 이름은 보지 않고 파일의 **내용**만 봐요. root도 예외가 아니에요.

막는 것은 서명 없는 **기계어**와 직접 실행하는 스크립트(`./run.sh`)예요. 믿는 해석기에게 읽히는 글(`python3 run.py`, `sh run.sh`)은 막지 않아요. 그런 글도 파일을 지우거나 네트워크를 쓸 수 있으니, 그쪽은 정책(38단계)으로 좁혀요. 기본은 꺼진 상태(`off`)예요.

```
$ MYOS_APPEND=ferrox.signed=enforce cargo run -- microvm

root@ferrox:~# cp /bin/busybox /tmp/ls; /tmp/ls
/bin/sh: /tmp/ls: Permission denied
root@ferrox:~# grep '"ev":"unsigned"' /proc/audit | tail -n 1
{"seq":689,"t":1797962439.743028,"pid":656,"ppid":7,"uid":0,"comm":"sh","ev":"unsigned","how":"exec","path":"/tmp/ls","sha256":"52e3c065fd6f5562076970acf4769c54623d12363b4cdb56e4ca1199244b9743","mode":"enforce","ret":-13}
```

## 무엇을 믿나요

둘 중 하나면 믿어요.

1. **부팅 이미지에서 온, 한 번도 고치지 않은 파일.** 램디스크(initrd)는 VM을 켜는 호스트가 준 것이라 그대로 믿어요. 커널이 파일마다 표시를 해 두고, 누가 한 바이트라도 쓰거나 자르거나 쓰기 가능한 `MAP_SHARED`로 붙이면 표시를 지워요. 같은 내용으로 덮어써도 지워요. 지운 표시는 다시 켜지지 않아요. 루트 디스크로 켤 때는(32단계) 호스트가 그 디스크를 **읽기 전용으로 붙였을 때만** 그 안의 파일을 믿어요.
2. **내용의 SHA-256이 서명된 파일 목록에 있는 파일.** 목록은 아래에서 설명해요.

그래서 이렇게 돼요.

| 해 본 일 | 결과 |
|---|---|
| `/bin/ls`를 실행 | 돼요 |
| `/bin`을 다른 곳에 `mount --bind`, 하드 링크로 다른 이름 붙이기 | 돼요. 같은 파일이에요 |
| `cp /bin/busybox /tmp/ls` 하고 실행 | 막혀요. 내용은 같아도 이미지에서 온 그 파일이 아니고, 목록에도 없어요 |
| `/bin/git` 끝에 한 바이트를 붙이고 실행 | 막혀요 |
| `/bin` 위에 tmpfs를 마운트하고 새 `sh`를 넣기 | 막혀요. 경로는 보지 않아요 |
| 서명된 패키지로 깐 `/disk/bin/python3` | 돼요. 재부팅한 뒤에도요 |
| 그 파일을 고치면 | 막혀요. 원래 내용으로 돌려놓으면 다시 돼요 |

### 믿는 키

- 부팅 이미지의 `/etc/pkg/keys/*.pub`(빌드할 때 `keys/`에서 구워 넣은 것). 켤 때 한 번만 읽어요.
- 커널 명령줄의 `ferrox.signkey=공개 키 16진수 64글자`.
- **`pkg key add`로 더한 키는 실행에는 쓰지 않아요.** 그 키는 VM 안의 root가 더할 수 있어서, 에이전트가 자기 키를 더하고 자기 프로그램에 서명할 수 있게 돼요. 그 키로 서명된 패키지는 깔 수는 있지만 프로그램이 돌지 않고, `pkg`가 노란 글씨로 알려 줘요.

## 켜는 법

세 단계가 있어요. `off`(기본), `log`(막지 않고 적기만), `enforce`(막기). **올리기만 되고, 내리려면 VM을 다시 켜야 해요.**

| 범위 | 방법 |
|---|---|
| VM 전체, 켤 때부터 | 커널 명령줄 `ferrox.signed=enforce`(또는 `log`). `MYOS_APPEND=ferrox.signed=enforce cargo run -- microvm` |
| VM 전체, 이미지에 구워서 | 램디스크의 `/etc/ferrox/signed.conf` 첫 낱말에 `enforce`(저장소의 `rootfs/etc/ferrox/signed.conf`에 적고 빌드). 명령줄이 없는 BIOS·UEFI 부팅에서도 돼요 |
| VM 전체, 도는 중에 | root가 정책 밖에서 `echo enforce > /proc/signed` |
| 세션 하나만 | `sandbox -S ...`, 또는 정책 파일에 `require signed` 줄(38단계) |

- 명령줄과 이미지에 둘 다 적으면 더 센 쪽이에요. `ferrox.signed=off`로는 이미지의 `enforce`를 못 내려요. 모르는 낱말(오타)은 `enforce`로 봐요. 꺼진 줄 모르고 쓰는 것보다 나아서요.
- **도는 중에 올리면 이미 돌고 있던 프로그램은 그대로 돌아요.** 새로 실행하는 것부터 막아요. 이미 올라온 코드와 그 `fork`한 자식도 그대로예요. 처음부터 막으려면 켤 때부터 `enforce`로 켜세요.
- **`echo enforce`는 재부팅하면 사라져요.** root 권한이 있는 에이전트는 VM을 다시 켜서 벗어날 수 있어요. 꼭 지켜야 하면 명령줄이나 이미지에 적으세요. 둘 다 VM 안에서는 바꿀 수 없어요.
- 처음에는 `log`로 켜서 하던 일을 그대로 해 보고, `/proc/audit`의 `unsigned` 줄을 보고 무엇에 서명해야 하는지 찾은 다음 `enforce`로 올리면 편해요.
- `sandbox -S`는 규칙 한 줄을 더할 뿐이라 경로 규칙도 함께 줘야 해요: `sandbox -S -f agent -- bash`, `sandbox -S -r / -x / -w /tmp -- ./run.sh`. 정책이 겹치면 한 겹에만 있어도 지켜요. 그 세션 밖은 그대로예요.

### 내가 하던 일은 어떻게 되나요

`enforce`에서 자주 만나는 것들이에요. 시험 VM에서 하나씩 해 봤어요.

| 하던 일 | 결과 | 대신 이렇게 |
|---|---|---|
| 새로 쓴 `./build.sh` | 막혀요 | `sh build.sh` |
| `python3 내것.py`, `python3 -c ...` | 돼요 | |
| `python3 -m venv`로 만든 환경 | 돼요. 그 안의 `python3`은 원래 파일을 가리키는 링크예요 | |
| `pip`로 깐 명령(`/usr/bin/이름`) | 막혀요. pip이 새로 쓴 스크립트예요. `import`는 돼요 | `python3 -m 이름` |
| git 훅(`.git/hooks/pre-commit`) | 막히고, 커밋도 실패해요 | 훅에 서명하거나 `git commit --no-verify` |
| 인터넷에서 받거나 컴파일한 실행 파일 | 막혀요 | 호스트에서 `signed-list`로 서명 |

**왜 안 돌지?** 셸에는 `Permission denied`만 보여요. 실행 권한(`x`)이 없을 때와 똑같아요. 서명 때문인지는 root로 `grep '"ev":"unsigned"' /proc/audit | tail`이나 `/proc/signed`의 `denied` 숫자를 보면 알 수 있어요.

## 커널이 확인하는 자리

실행할 코드가 메모리에 들어오는 길마다 확인해요. 하나라도 열려 있으면 나머지가 소용없어요. 막으면 언제나 `EACCES`("Permission denied")예요(정책 안에서 다른 프로세스를 고치려 하면 정책이 먼저 `EPERM`으로 막아요).

| 길 | 어떻게 하나요 | 기록의 `how` |
|---|---|---|
| 프로그램 실행(`execve`, `execveat`, 우리 OS의 `spawn`) | 파일 전체의 지문을 계산해서 봐요 | `exec` |
| `#!`로 시작하는 스크립트 실행 | 스크립트 파일도, 그 해석기도 믿는 것이어야 해요 | `script`, `interp` |
| 동적 로더(`/lib/ld-musl-x86_64.so.1`) | 프로그램과 함께 확인해요 | `interp` |
| 공유 라이브러리, `LD_PRELOAD`, `dlopen`, `ld-musl... 프로그램` | 모두 끝에는 파일을 `mmap(PROT_EXEC)`로 붙여야 해요. 그때 그 파일 전체를 봐요. 확인한 바로 그 바이트를 붙여서, 확인한 뒤에 파일을 바꿔도 소용없어요 | `mmap` |
| 익명 메모리를 실행 가능하게 | 언제나 막아요 | `memory` |
| `mprotect`로 실행을 새로 켜기(쓰고 나서 실행하는 JIT) | 언제나 막아요. 믿는 파일에서 온 코드도 한 번 쓰기로 바꾸면 다시 실행으로 못 돌려요 | `memory` |
| `mremap`으로 실행 메모리를 늘리기(48단계) | 막아요. 옮기기만 하는 것은 돼요 | `memory` |
| `MAP_SHARED`와 `PROT_EXEC`를 함께 | 언제나 막아요. 확인한 뒤에도 내용이 바뀔 수 있어요 | `shared` |
| 다른 프로세스를 고치기(48단계의 `ptrace` 쓰기, `process_vm_writev`) | 막아요. `ptrace`는 읽기만 되는 코드에도 쓸 수 있어서, 믿는 프로그램 안에 아무 코드나 넣는 길이 돼요. 보기만 하는 것(`strace`)은 돼요. 고치는 쪽이 밖에 있어도 대상이 `require signed` 정책 안이면 막아요 | `ptrace`, `process_vm_writev` |
| `memfd_create`로 만든 이름 없는 파일 | 보통 파일과 똑같이 봐요. 목록에 없으니 실행도 붙이기도 안 돼요 | `mmap` |

- **해석기에게 글로 주는 스크립트는 막지 않아요.** `./run.sh`는 막히지만 `sh run.sh`, `sh -c '...'`, `python3 run.py`는 돼요. 커널에게는 서명된 `sh`가 파일 하나를 읽는 것으로만 보여요. 아래 "아직 안 되는 것"에 더 적었어요.
- setuid 프로그램도, 서비스 관리자 `svd`가 띄우는 서비스도 같은 길을 지나요.

## 서명된 파일 목록

믿는 프로그램의 지문을 적고 서명한 글이에요. `tools/pkgtool.py`가 만들고, 커널(`kernel/src/signed.rs`)이 직접 확인해요. 사용자 프로그램인 `pkg`가 "확인했어요"라고 말하는 것은 믿지 않아요.

```
my_os signed files 1
package: python
version: 3.12.3
serial: 1797059950
file: <SHA-256, 16진수 소문자 64글자> <크기> bin/python3
file: ...
end: 2
key: 687b08e1b97c71e4
sig: <Ed25519 서명, 16진수 128글자>
```

- 서명하는 것은 `my_os signed files v1`과 0 한 바이트, 그 뒤에 첫 줄부터 `end:` 줄까지의 바이트 그대로예요. 앞머리가 달라서, 패키지나 색인에 한 서명(10단계)을 목록의 서명으로 돌려쓸 수 없어요.
- `key`와 `sig` 쌍은 여러 개여도 되고, 믿는 키의 맞는 서명이 하나 있으면 돼요.
- 모양이 한 글자라도 다르면(빈 줄, `\r`, 줄 순서, 대문자) 받지 않아요. 만드는 쪽과 읽는 쪽이 같은 글을 다르게 이해할 틈을 두지 않으려고요. 1 MiB까지예요.
- 파일은 **실행될 수 있는 것만** 적어요: `bin/` 아래이거나, ELF이거나, `#!`로 시작하는 것. 경로와 크기는 사람이 보라고 적은 것이고 커널은 지문만 써요.
- **되돌리기 막기**: 같은 `package`의 목록은 `serial`이 같거나 더 큰 것만 옛것을 바꿔치워요. 더 작으면 거절해요. 일부러 옛 버전으로 내리려면 목록을 더 큰 `serial`로 다시 서명하세요. 구멍이 있던 옛 버전의 (진짜로 서명된) 목록을 다시 들이미는 것을 막아요. 이 기억은 커널 메모리에 있어서 재부팅하면 다시 시작해요.

### 패키지에는 저절로 들어가요

`pkgtool.py build`, `all`, `ports`로 서명해서 만든 패키지에는 `share/signed/이름.signed`가 저절로 들어가요. `pkg install`이 파일을 풀고 나서 커널에 알리고, 재부팅하면 커널이 `/disk/share/signed/*.signed`를 스스로 읽어요. 그래서 쓰는 사람은 달라지는 것이 없어요.

```
root@ferrox:~# pkg install python && python3 -c 'print(6 * 7)'
```

51단계 전에 만든 저장소에는 목록이 없으니 다시 만들어야 해요(`python3 tools/pkgtool.py all`, `ports`).

### 우리가 만들지 않은 프로그램

호스트에서 목록을 만들고 서명해서 VM에 넣어요. 비밀 키는 호스트에만 있어요. 서명 키가 아직 없으면 먼저 하나 만들고 이미지를 다시 빌드해요. 그래야 공개 키(`keys/이름.pub`)가 이미지에 들어가서 커널이 그 키를 믿어요. 다시 빌드하는 대신 명령줄에 `ferrox.signkey=<keys/이름.pub의 key 줄>`을 줘도 돼요.

```
$ python3 tools/pkgtool.py keygen 내이름 && cargo build     # 처음 한 번만
$ python3 tools/pkgtool.py signed-list --name mytools --version 1 -o mytools.signed ./tool1 ./dir-of-tools
$ python3 tools/pkgtool.py verify mytools.signed
```

```
root@ferrox:~# mkdir -p /disk/share/signed; cp mytools.signed /disk/share/signed/; echo "load /disk/share/signed/mytools.signed" > /proc/signed
```

이미지를 직접 만든다면 `/etc/ferrox/signed/`에 넣어 두세요. 켤 때 그 폴더도 읽어요.

### 알파인 apk 패키지(43단계)

**알파인의 서명만으로는 이 모드에서 실행되지 않아요.** 일부러 그랬어요.

- 알파인의 서명은 "알파인 사람들이 만든 패키지가 맞다"는 뜻이에요. "이 VM에서 돌려도 된다"는 뜻이 아니에요. 알파인 저장소에는 컴파일러, 디버거, 네트워크 스캐너도 있고, 구멍이 있던 옛 버전에도 진짜 서명이 있어요. 모두 믿으면 에이전트가 원하는 것을 골라 깔 수 있어서 이 단계의 뜻이 없어져요.
- 서명을 확인하는 것은 사용자 프로그램인 `apk`예요. 커널은 그 결과를 믿을 까닭이 없어요. root는 `apk --allow-untrusted`도 쓸 수 있어요.
- 알파인의 서명은 RSA이고 압축된 덩어리에 걸려 있어서, 커널이 직접 확인하려면 gzip과 tar, RSA를 커널에 넣어야 해요. 공격할 곳만 늘어요.

그래서 고른 패키지의 목록을 호스트에서 만들고 서명해요.

```
$ python3 tools/pkgtool.py signed-list -o apk.jq.signed jq-1.7.1-r0.apk
pkgtool: note: jq-1.7.1-r0.apk: the Alpine signature inside this .apk was NOT checked. your key vouches for these files, so sign only
         an .apk you got from a place you trust ('apk verify' on Alpine checks its signature)
```

- 이름은 `apk.패키지이름`이 돼요. 우리 패키지 이름에는 점이 없어서, 알파인 `python3`의 목록이 우리 `python`의 목록을 바꿔치우는 일이 없어요.
- 설치 스크립트(`.pre-install`, `.post-install`, `.trigger` 등)도 `#!`로 시작하면 함께 담아요. `apk`가 그것을 파일로 풀어 직접 실행해요.
- 의존하는 패키지(`oniguruma`, `libstdc++` ...)도 저마다 목록이 있어야 해요. 여러 개를 한꺼번에 주고 `--name`, `--version`을 정해 목록 하나로 만들어도 돼요.
- `pkgtool.py`는 `.apk`의 서명을 확인하지 않아요. 확인한 것에만 쓰세요.

## 쓸 수 있는 디스크를 루트로 켤 때

`MYOS_ROOT=disk`(32단계)로 켜고 디스크에 쓸 수 있으면, 그 안의 파일은 VM 안에서 바꿀 수 있어요. 그래서 이미지에서 온 것이어도 믿지 않고, 그 디스크의 `/etc/pkg/keys`와 `/etc/ferrox/signed.conf`도 믿지 않아요. 키는 명령줄로 주고, 기본 프로그램의 목록을 디스크에 넣어 둬야 해요.

```
$ python3 tools/pkgtool.py signed-list --name base --version 1 -o base.signed \
      $(cargo run -q -- images list | sed -n 's/^initrd_core=//p')
   ... base.signed를 루트 디스크의 /etc/ferrox/signed/base.signed로 넣어요(서명 없이 한 번 켜서) ...
$ grep ^key: keys/이름.pub
$ MYOS_ROOT=disk MYOS_PROFILE=core MYOS_APPEND="ferrox.signed=enforce ferrox.signkey=<그 64글자>" cargo run -- microvm
```

- 목록은 지금 브랜치의 이미지로 핵심판이 파일 19개, 전체판이 40개이고 2 KB와 4 KB쯤이에요.
- 키를 주지 않거나 `base.signed`가 없으면 로그인 화면도 뜨지 않고 커널이 멈춰요. 말없이 열린 채로 켜지는 것보다 나아서 그렇게 뒀어요.
- 호스트가 디스크를 읽기 전용으로 붙이면(`MYOS_ROOT_RO=1`) 아무것도 준비하지 않아도 돼요. 그게 더 간단해요.

## `/proc/signed`와 기록

| 줄 | 뜻 |
|---|---|
| `mode: off` / `log` / `enforce` | VM 전체의 상태. 정책의 `require signed`는 여기 안 나와요 |
| `keys: N`, `key: 이름 ID` | 실행에 쓰는 믿는 키 |
| `lists: N`, `list: 이름 버전 serial=S files=N key=ID` | 읽은 목록 |
| `allowed: N`, `denied: N`, `would_deny: N` | 확인하고 허락한 수, 막은 수, `log`라서 막지 않은 수 |
| `last_error: ...` | 마지막으로 거절한 까닭 |

정책 밖의 root는 한 줄씩 쓸 수 있어요: `log`, `enforce`, `load 경로`, `unload 이름`. `unload`는 목록의 지문을 비우지만 `serial`은 기억해서, 지운 뒤에 옛 목록을 넣는 것도 막아요. 모양이 틀린 목록은 `EINVAL`, 서명이 틀리거나 옛 목록이면 `EACCES`예요.

막은 일(`log`에서는 막았을 일)은 모두 커널 기록(30단계)에 남아요. 목록을 읽은 일은 `signed-list` 줄이에요.

```
{"seq":689,...,"comm":"sh","ev":"unsigned","how":"exec","path":"/tmp/ls","sha256":"52e3c065...","mode":"enforce","ret":-13}
```

## 덤으로 고친 것

- **읽기만 되는 파일을 고칠 수 있는 길이 있었어요.** 읽기로만 연 램디스크 파일을 `MAP_SHARED`로 붙인 다음 `mprotect`로 쓰기를 켜면, 보통 사용자도 root의 파일 내용을 바꿀 수 있었어요. 이제 리눅스처럼 `EACCES`예요. 쓰기로 연 파일과 `MAP_PRIVATE`는 그대로 돼요. `csecure sharedro`가 확인해요. 디스크 파일은 원래 내 사본만 바뀌어서 괜찮았고, 지금도 그래요(리눅스는 이것도 `EACCES`예요).
- **넘치는 숫자.** `mmap`·`munmap`·`mprotect`의 크기나 위치, ELF 헤더의 숫자가 2^64에 가까우면 커널의 덧셈이 넘쳤어요. 이제 모두 오류예요. `csecure numbers`가 보통 사용자로 확인해요.
- **`cp a b`가 `b`가 이미 있으면 실패했어요.** GNU `cp`는 `b`를 `O_PATH|O_DIRECTORY`로 열어 폴더인지 알아보는데, 커널이 보통 파일도 열어 줬어요. 이제 `ENOTDIR`예요.

## 51단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 목록 읽기, 서명 확인, 지문 기억, `/proc/signed` | `kernel/src/signed.rs` | `cat /proc/signed` |
| 실행·스크립트·로더 확인 | `kernel/src/process.rs` | `cp /bin/busybox /tmp/ls; /tmp/ls` |
| `mmap`·`mprotect` 확인, 읽기 전용 공유 매핑 | `kernel/src/linux.rs`, `kernel/src/vm.rs` | `csecure signed`, `csecure sharedro` |
| 이미지에서 온 파일 표시, 바뀐 파일의 지문 지우기 | `kernel/src/fs.rs`, `kernel/src/vfs.rs`, `kernel/src/shm.rs` | `printf x >> /bin/chello; /bin/chello` |
| 넘치는 숫자와 엉터리 ELF | `kernel/src/linux.rs`, `kernel/src/process.rs` | `su user -c 'csecure numbers'` |
| `cp a b` | `kernel/src/linuxfs.rs` | `echo 1 > a; echo 2 > b; cp a b` |
| `require signed` 정책 줄 | `kernel/src/policy.rs` | `sandbox -S -f agent -- cat /proc/self/policy` |
| `sandbox -S` | `c/programs/sandbox.c` | `sandbox -h` |
| 패키지에 목록 넣기, `signed-list` | `tools/pkgtool.py` | `python3 tools/pkgtool.py inspect repo/calc-1.0.0.mpk` |
| 깐 뒤 커널에 알리기, 경고 | `user/src/bin/pkg/` | `pkg install calc` |
| 설명서 | `rootfs/usr/share/man/man7/ferrox.7` | `man ferrox`(SIGNED) |
| 시험 | `tools/stage51_tests.py`, `tools/test_signed_list.py`, `c/programs/csecure.c` | `python3 tools/stage51_tests.py` |

## 잰 숫자

QEMU TCG(KVM 없음).

| | 41단계(이 가지의 바탕) | 51·52단계, `off` | `enforce` |
|---|---|---|---|
| 커널 줄 수(`kernel/src`) | 39,869 | 40,785 | |
| 커널 파일(`ferrox-vmlinux`, 디버그) | 11,178,248바이트 | 11,686,376바이트 | |
| 그 가운데 메모리에 올라가는 코드와 자료 | 3,804,859바이트 | 3,915,659바이트(+108 KiB) | |
| microvm 로그인까지(전체판, 번갈아 9번씩, 중앙값) | 0.368초 | 0.362초 | 0.370초 |
| 커널 시간 | 277 ms | 252 ms | 276 ms |
| 첫 프로그램을 띄울 때 쓰는 메모리 | 5,724 KiB | 5,724 KiB | 5,724 KiB |

핵심판에 `python` 패키지를 깔고 다시 켠 다음(두 번씩 번갈아):

| 하는 일 | `off` | `enforce` |
|---|---|---|
| 이미지 프로그램 200번 실행(`/bin/true`) | 2.43~2.94초 | 2.17~3.25초 |
| 디스크의 `python3 -c pass`, 켠 뒤 처음 | 0.62, 0.82초 | 0.49, 0.82초 |
| 같은 것, 두 번째부터 | 0.45~0.69초 | 0.54~0.87초 |

- 켜 두어도 부팅과 실행 시간의 차이는 흔들림 안이에요. 이미지에서 온 파일은 표시만 보고, 나머지는 한 번 계산한 지문을 기억해요.
- 지문(SHA-256)은 1초에 50~58 MB를 계산해요. 아주 큰 실행 파일은 처음 한 번 그만큼 느려요. 서명 하나 확인은 0.7~0.9 ms예요.

## 시험

`tools/stage51_tests.py`가 microvm 여섯 가지를 나란히 켜고(시험 50개), 큰 시험 VM 안에서도 정책 세션으로 봐요(13개).

- **`enforce`(전체판)**: 로그인, `su`, ssh, 서비스 일곱 개가 하나도 막히지 않고 켜져요. 복사한 busybox와 동적 프로그램, 새 `#!` 스크립트, 동적 로더 손으로 부르기, `LD_PRELOAD`, Python의 `dlopen`과 `ctypes` 콜백, `/bin` 위의 tmpfs, 한 바이트 붙인 프로그램과 그 하드 링크, 잘라 낸 프로그램, 공유 매핑으로 쓴 프로그램, 해석기가 바뀐 스크립트가 모두 막혀요. 바인드 마운트, 하드 링크, 이미지의 스크립트(`pip`), `sh 스크립트`는 돼요. 막은 일마다 `unsigned` 기록이 있고 지문이 파일과 같아요. `off`나 `log`로 내릴 수 없어요.
- **`log`(전체판)**: 같은 스크립트를 그대로 돌리면 모두 돌아요. 그래서 위에서 막힌 까닭이 서명 때문이라고 말할 수 있어요. 기록에는 `ret` 0으로 남고, 그 자리에서 `enforce`로 올리면 막혀요. 그때 이미 돌던 프로그램은 계속 돌아요.
- **`packages`(핵심판)**: 서명된 저장소에서 `python`, `calc`, `banner`를 깔아 돌리고 재부팅한 뒤에도 돌려요. 깐 파일을 고치면 막히고 되돌리면 돼요. 한 번 돌려서 커널이 지문을 기억하는 파일을 **같은 크기로** 한 바이트만 바꿔도(디스크, `/tmp`, 공유 매핑, 같은 이름의 다른 파일) 막혀요. 기억을 지우지 않게 커널을 일부러 고장 내면 이 시험이 실패하는 것도 확인했어요. 알파인 모양의 `.apk`로 만든 목록, 모르는 키, 서명한 뒤 바꾼 목록, 모양이 틀린 목록, 옛 `serial`, `unload` 뒤의 옛 목록, `pkg key add`로 더한 키를 봐요.
- **`root-ro`, `root-rw`(핵심판)**: 읽기 전용 루트 디스크는 그대로 되고, 쓸 수 있는 루트 디스크는 명령줄의 키와 `base.signed`가 있어야 켜지고, 그 디스크의 `/etc/pkg/keys`는 믿지 않아요.
- **`conf`(핵심판)**: 이미지의 `signed.conf`만으로 켜지고, 명령줄의 `off`로 못 내리고, 모르는 낱말은 `enforce`가 돼요.
- **큰 시험 VM**: `sandbox -S` 안에서만 막히고 밖은 그대로예요. 바깥 정책에만, 또는 안쪽 정책에만 있어도 지켜요. 보통 사용자가 `csecure sharedro`와 `csecure numbers`를 통과해요. 꺼진 상태(`off`)에서는 `pkg`가 목록 경고를 하지 않아요.
- `tools/test_signed_list.py`(VM 없이 몇 초): 목록의 모양과 서명, 패키지와 `.apk`와 램디스크 읽기 24개.

## 테스트 결과

| 실행 | 결과 |
|---|---|
| `python3 tools/test_signed_list.py` | 24/24 |
| `python3 tools/stage51_tests.py`, 48단계와 합치기 전 | 43/43 |
| 전체 시험(`tools/run_tests.py pvh`), 48단계와 합치기 전 | 451/451 |
| 핵심판(`tools/run_tests.py core pvh`), 48단계와 합치기 전 | 40/40 |

**WIP, 48단계와 합친 뒤(`stage48-53-merge` 가지):** 전체 시험은 아직 끝까지 못 돌렸어요. 한 번 돌리다 끊겼는데 그때까지 239개가 통과했고 실패는 없었어요. 그 뒤 고친 것으로는 `stage51_tests.py enforce` 19개와 `log` 8개만 다시 돌려 모두 통과했어요. 핵심판은 합친 뒤에 안 돌렸어요.

`bios`와 `uefi` 전체 시험은 이 가지에서 돌리지 않았어요. KVM도 없어서 못 해 봤고, 알파인 패키지는 같은 모양으로 지어낸 `.apk`로만 해 봤어요.

## 아직 안 되는 것

- **해석기가 읽는 글은 막지 못해요.** 이미지의 `sh`, `python3`, `lua`로는 서명 없는 스크립트를 얼마든지 돌릴 수 있어요. 이 단계가 막는 것은 서명 없는 **기계어**와 직접 실행하는 스크립트예요. 스크립트까지 좁히려면 정책(38단계)으로 `python3` 자체를 빼거나 읽을 수 있는 곳을 줄여요.
- **도는 중에 모드를 올려도 이미 돌던 프로그램은 멈추지 않아요.**
- 파일에서 한 쪽만 실행으로 붙여도 파일 전체를 메모리에 읽어 지문을 계산해요. 메모리가 아주 작은 VM에서는 큰 라이브러리를 여는 순간 모자랄 수 있어요.
- **root는 여전히 root예요.** 파일을 지우고, 서비스를 끄고, 네트워크를 쓰고, 다시 켤 수 있어요. 못 하는 것은 서명 없는 기계어를 돌리는 것뿐이에요. 다른 것도 막으려면 정책 안에서 돌리세요.
- 도는 중에 `echo enforce`로 켠 것은 재부팅하면 사라져요. 옛 `serial`의 기억도 재부팅하면 다시 시작해요. 그래서 root는 옛 목록을 `/disk/share/signed`에 넣고 다시 켤 수 있어요(그래도 믿는 키로 서명된 것만이에요).
- 서명된 프로그램 자체의 구멍(메모리 오류)은 막지 못해요. 다만 뚫려도 새 실행 메모리를 만들 수 없어서 더 어려워요.
- **디버거(gdb)로 고치거나 멈춤점을 거는 것은 안 돼요.** `strace`처럼 보기만 하는 것은 돼요.
- **JIT를 쓰는 프로그램은 돌지 않아요**(Node.js, Java, PyPy). Python `ctypes`의 콜백도 안 돼요(`MemoryError`). libffi가 새 코드를 memfd나 임시 파일, 익명 메모리에 써서 돌리는 방식이라 바로 이 단계가 막으려는 길이에요.
- 키를 빼는 방법은 이미지를 다시 만들거나 명령줄을 바꾸는 것뿐이에요. 목록 하나만 거두는 방법(폐기 목록)은 없어요.
- 사용자마다, 폴더마다 다른 키를 믿게 할 수는 없어요.

## 다른 단계와 합칠 때

- **42단계(압축 램디스크)**: 압축을 풀어 만든 파일에도 "이미지에서 온 파일" 표시가 있어야 해요. 없으면 `enforce`에서 로그인 화면이 안 떠요.
- **43단계(apk)**: `apk` 자체와 깐 프로그램 모두 목록이 있어야 `enforce`에서 돌아요. `apk`를 패키지나 이미지에 넣으면 저절로 돼요. 깔 때 목록이 없으면 `pkg`처럼 알려 주면 좋아요.
- **48단계(ptrace 등)**: 합쳤어요. 다른 프로세스의 메모리와 레지스터에 쓰는 길을 막고, `mremap`으로 실행 메모리를 늘리는 것도 확인해요. `/proc/<pid>/mem`은 이 커널에 없어요.
- **50단계(되돌리기)**: 파일 내용을 되돌려 쓰는 것도 "내용이 바뀐 것"이에요. 이미지 표시를 지우고, 커널이 기억하는 지문도 지워야 해요. 안 그러면 확인한 내용과 실제 내용이 달라져요.
- 파일 내용을 바꾸는 새 시스템 호출을 넣는 단계는 모두 같은 일을 해야 해요. 실행할 메모리를 만드는 새 길(`mremap`, `userfaultfd` 같은 것)도 위 표에 넣고 확인해야 해요.
- **54단계(이미지)**: 배포 이미지의 `/etc/ferrox/signed.conf`에 무엇을 적을지 정해야 해요. 지금은 파일이 없어서 `off`예요.
