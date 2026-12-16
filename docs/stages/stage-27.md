[← 단계 목록](README.md) · [26단계 →](stage-26.md)

# 27단계: git과 Python (그리고 진짜 공유 메모리)

에이전트가 가장 많이 부르는 도구는 bash, git, Python이에요. bash는 20단계부터 있었고, 27단계에서 **git 2.43**과 **Python 3.12**를 고치지 않고 옮겨 왔어요. [로드맵](../ROADMAP.md)의 B6이에요.

git은 정적 링크라 커널을 고칠 필요가 없었어요. Python은 `multiprocessing`이 멈춰서, 커널에 **진짜 공유 메모리**(`mmap`의 `MAP_SHARED`)를 넣었어요.

```
$ cd /disk/notes && git init -q && echo hi > a && git add a && git commit -qm first

$ python3 -c 'import sys, sqlite3; print(sys.version.split()[0], sqlite3.sqlite_version)'
3.12.3 3.45.1

$ cshm all
anon: child wrote this / second page
file: b=via a read=via a
file: a+100=via write
sem: count=8000
private: parent
ok
```

## 27단계에서 한 것

### git 2.43 (`c/ports/build.sh git`)

- 우분투 원본 소스를 musl로 정적 링크했어요. OpenSSL, curl, expat, Perl, Python, Tcl/Tk, gettext, iconv 없이(`NO_...`)요.
- 램디스크에 `/usr/bin/git`(3,028,888바이트)과 `git-upload-pack`, `git-receive-pack`, `git-upload-archive` 링크를 넣었어요. `/usr/share/git-core/templates`는 빈 폴더예요.
- `/etc/gitconfig`에서 기본 가지 이름을 `main`으로 정해요.
- OS 안에서 해 본 것: `init`, `add`, `commit`, `log --graph`, `status`, `branch`, `merge`, `diff --stat`, `stash`, `tag`, `blame`, `grep`, `archive | tar`, `gc`(팩 파일), `fsck`, 로컬 `clone`. 커널은 고치지 않았고, 모르는 시스템 호출도 나오지 않았어요.

### Python 3.12.3 (`c/ports/build.sh python`)

- 확장 모듈 86개를 모두 `python3` 실행 파일 안에 넣었어요. 실행 파일 자체는 26단계의 musl 로더로 동적 링크해요. 정적 링크하면 `ctypes`가 `dlopen(NULL)`로 자기 안의 C 함수를 찾지 못하기 때문이에요.
- `ctypes`에 필요한 libffi 3.4.6, `sqlite3`에 필요한 SQLite 3.45.1을 정적 라이브러리로 먼저 만들어 넣었어요.
- 표준 라이브러리(모듈 513개)는 `.pyc`로 컴파일해서 `/usr/lib/python312.zip` 하나로 묶었어요(`c/ports/src/pyzip.py`). 램디스크에 `.py` 수천 개를 푸는 것보다 작고 빨라요.
- 빠진 것: `ssl`(OpenSSL), `readline`, `lzma`, `bz2`, `curses`, `tkinter`, `uuid`의 C 부분. `hashlib`의 md5·sha1·sha2·sha3·blake2는 Python 안의 것을 써요.
- 램디스크에 `/usr/bin/python3`(10,213,024바이트), `python`·`python3.12` 링크, `/usr/lib/python312.zip`(4,223,916바이트)을 넣었어요.

### 공유 메모리 (`kernel/src/shm.rs`, `linux.rs`, `memory.rs`, `vfs.rs`, `fs.rs`)

Python의 `multiprocessing`은 프로세스끼리 잠금과 값을 **같은 메모리**로 나눠요. 26단계까지 Ferrox의 `mmap`은 늘 "내 몫의 복사본"이라, 자식이 바꾼 값을 부모가 못 봤어요.

- **MAP_SHARED**: 익명 메모리와 램디스크 파일을 `MAP_SHARED`로 붙이면, 이제 같은 물리 페이지를 가리켜요. 파일 페이지는 (inode, 페이지 번호)로 찾는 표에 두고(`shm.rs`), 같은 파일을 붙인 모든 프로세스가 그 페이지를 써요. `read`·`write`도 그 페이지를 거쳐서 `mmap`과 내용이 늘 같아요. 파일을 줄이면(`ftruncate`) 넘치는 페이지를 버려요.
- **fork**: 공유 페이지는 COW(쓸 때 복사)로 바꾸지 않고 부모와 자식이 계속 같이 써요. 페이지 표에 `SHARED_MAP` 표시를 둬요.
- **futex**: 공유 페이지 위의 futex는 (주소 공간, 가상 주소)가 아니라 **물리 주소**로 찾아요. 프로세스마다 같은 페이지를 다른 주소에 붙여도 서로 깨울 수 있어요. 그래야 `pthread_mutex`(PTHREAD_PROCESS_SHARED)와 세마포어가 프로세스 사이에서 돌아요.
- **inode 세대 번호**: 램디스크는 지운 파일의 번호를 곧바로 다시 써요. musl의 `sem_open`은 (장치, inode 번호)로 이미 연 세마포어를 기억해서, 지운 세마포어 자리에 새로 만든 것을 옛것으로 착각했어요(`mp.Queue`, `mp.Pool`이 멈춘 원인). 이제 `stat`의 inode 번호 위 32비트에 세대 번호를 넣어서, 다시 쓴 번호도 달라 보여요.
- **/dev/shm**: 이제 `/run/shm`(모두 쓸 수 있는 폴더, 1777)을 가리키는 링크예요. `sem_open`, `shm_open`, `multiprocessing.shared_memory`가 여기에 파일을 만들어요.
- `MAP_SHARED`로 쓰기를 하려는데 램디스크 파일이 아니면(`/disk`의 MyFS, 장치 파일) 아직 `ENODEV`로 거절해요. 읽기 전용으로 연 파일이면 `EACCES`예요.
- **시험 프로그램 `cshm`**: 익명 공유 메모리, 파일 공유와 `read`/`write`, 공유 세마포어 8000번, `MAP_PRIVATE`가 따로 노는지.

### 그 밖에

- `uname -r`은 `27.0-ferrox`, 상태 줄은 `Ferrox stage 27`이에요. `man ferrox`에 GIT AND PYTHON 절, `man python3`을 더했어요.

## 27단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| git, Python 빌드 | `c/ports/build.sh`, `c/ports/src/pyzip.py`, `c/ports/bin/` | `git --version`, `python3 -V` |
| 램디스크에 넣기, `/etc/gitconfig`, `/run/shm` | `build.rs`, `rootfs/etc/gitconfig` | `ls -l /usr/bin/git /usr/lib/python312.zip` |
| MAP_SHARED, 공유 페이지 표 | `kernel/src/shm.rs`, `linux.rs`, `memory.rs`, `vm.rs`, `vfs.rs` | `cshm all` |
| futex를 물리 주소로 | `kernel/src/linux.rs`, `scheduler.rs` | `cshm sem` |
| inode 세대 번호 | `kernel/src/fs.rs` | `python3 -c 'import multiprocessing ...'` |
| 시험 | `tools/run_tests.py` (`stage27_tests`), `c/programs/cshm.c` | `python3 tools/run_tests.py` |

## 27단계 돌려 보기

```
cargo run              # 그다음 OS 안에서
git init /disk/notes
python3
python3 -m http.server     # 호스트에서 열려면 포트 전달이 필요해요
cshm all
```

## 잰 숫자

이 컴퓨터에는 KVM이 없어서 QEMU TCG(소프트웨어 CPU)로 잰 숫자예요.

부팅(`tools/boot_time.py`, 3번 평균, 같은 컴퓨터에서 26단계 커밋 b166e2c를 다시 빌드해서 견줬어요):

| | 26단계 | 27단계 |
|---|---|---|
| 램디스크(initrd) | 11,836,297바이트 | 29,362,384바이트 |
| microvm 로그인까지 | 0.535초 | 0.722초 |
| microvm 커널 시간 | 453.1 ms | 624.0 ms |
| pvh 로그인까지 | 0.816초 | 1.069초 |
| pvh 커널 시간 | 657.2 ms | 873.5 ms |
| 메모리 | 193.7 MiB | 193.7 MiB |

- 램디스크가 17.5 MB 커져서 부팅이 microvm에서 0.19초, pvh에서 0.25초 늦어졌어요. 커널이 켜질 때 램디스크를 통째로 풀기 때문이에요. 메모리는 힙을 처음에 다 잡아 두는 방식(22단계)이라 그대로예요.

OS 안에서(`microvm -smp 2`, `time`):

| 명령 | 시간 |
|---|---|
| `python3 -c pass` | 0.36초 (3번: 0.36, 0.35, 0.37) |
| `python3 -c 'import json'` | 1.06초 |
| `python3 -c 'import sqlite3'` | 0.48초 |
| `python3 -c 'import asyncio'` | 1.96초 |
| `python3 -c 'import sqlite3, asyncio, json, multiprocessing, ctypes'` | 2.37초 (3번: 2.40, 2.33, 2.39) |
| `/disk`에 `git init` + `add` + `commit` | 0.41초 |
| `git log` (커밋 1개) | 0.13초 |
| `cshm all` | 0.03초 |
| `multiprocessing` 시험(`Value` 3프로세스×100, `Queue`, `Pool(2)`, `shared_memory`) | 자동 시험 안에서 통과 |

## 자동 테스트 (286개)

모두 286개예요(27단계에서 9개 더했어요). ssh 클라이언트가 없어서 ssh·TLS 시험 40개는 건너뛰어요(통과로 셈).

| 방식 | 결과 |
|---|---|
| pvh | 246/246 |
| bios | 246/246 |
| uefi | 246/246 |

27단계 새 시험(`stage27_tests`, 모든 방식에서 돌아요):

1. git: `/disk`에서 `init`, `commit`, 가지 만들기, `merge`, `gc`, `fsck`. 기본 가지가 `main`.
2. git: 로컬 `clone`, `diff --stat`, `stash`.
3. Python이 `python312.zip`에서 켜지고 `json`, `zlib`, `hashlib`이 돌아요.
4. `sqlite3`이 `/disk`에 데이터베이스 파일을 써요.
5. `ctypes`로 C 라이브러리 함수를 부르고, `/lib/libgreet.so`를 열어요.
6. `subprocess`, 스레드, `asyncio`.
7. `http.server`와 `urllib`이 127.0.0.1로 이야기해요.
8. `multiprocessing`: 세 프로세스가 `Value`를 잠그고 100번씩 더해 300, `Queue`, `Pool`, `shared_memory`.
9. `cshm all`.

## 지금의 한계 (27단계)

- **https가 없어요.** git과 Python 모두 OpenSSL 없이 만들어서 `git clone https://...`, `pip install`, `urllib`의 https가 안 돼요. curl은 21단계부터 mbedTLS로 https가 돼요. 로드맵 C의 "비밀키는 VM 밖"과 같이 정할 일이에요.
- `pip`(ensurepip)는 넣지 않았어요.
- **공유 메모리는 램디스크 파일만** 돼요. `/disk` 파일을 `MAP_SHARED`로 쓰기 붙이기는 페이지 캐시가 생겨야 해요.
- 공유 라이브러리 페이지는 여전히 프로세스마다 복사해요(`MAP_PRIVATE`). 그래서 Python처럼 큰 동적 프로그램은 켤 때 오래 걸려요.
- `mremap`은 여전히 없어요(`ENOMEM`). Python은 없어도 돌아요.
- GNU coreutils와 eventfd는 아직이에요(B6의 나머지).

## 다음에 해 볼 만한 것

- eventfd, GNU coreutils(B6의 나머지).
- B7: 호스트 시계에 맞추기.
- 페이지 캐시: `/disk` 파일 공유 메모리, 공유 라이브러리 나눠 쓰기.

---

[← 단계 목록](README.md) · [26단계 →](stage-26.md)
