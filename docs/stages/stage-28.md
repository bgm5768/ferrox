[← 단계 목록](README.md) · [27단계 →](stage-27.md)

# 28단계: GNU coreutils와 eventfd

27단계의 git·Python에 이어 [로드맵](../ROADMAP.md) B6의 나머지를 했어요. 에이전트가 쉴 새 없이 부르는 `ls`, `cp`, `sort`, `date`, `df`, `stat`, `timeout` 같은 명령을 **GNU coreutils 9.7**로 바꿨어요. 리눅스에서 배운 옵션이 그대로 돌아요. 그리고 이벤트 루프를 쓰는 프로그램이 찾는 시스템 호출 **eventfd**를 커널에 넣었어요.

```
$ ls --version | head -1
ls (GNU coreutils) 9.7

$ df -h
Filesystem      Size  Used Avail Use% Mounted on
rootfs           96M   30M   67M  31% /
/dev/hdb         64M  656K   64M   2% /disk

$ date -u -d '2026-01-01 + 3 days' +%F
2026-01-04

$ python3 -c 'import os; fd = os.eventfd(3); os.eventfd_write(fd, 4); print(os.eventfd_read(fd))'
7
```

## 28단계에서 한 것

### GNU coreutils 9.7 (`c/ports/build.sh coreutils`)

- 우분투 보관소의 원본 소스를 musl로 정적 링크했어요. `--enable-single-binary=symlinks`라서 명령 전부가 **프로그램 하나**(`/usr/bin/coreutils`, 1,446,480바이트)에 들어 있고, 각 이름은 이 파일을 가리키는 심볼릭 링크예요. 프로그램은 불린 이름(`argv[0]`)을 보고 그 명령이 돼요.
- `build.rs`가 98개 이름의 링크를 만들어요. BusyBox가 그 이름을 쓰던 자리(`/bin/ls`, `/usr/bin/sort` ...)는 그대로 두고 링크만 GNU로 바꿔요. 그래서 `PATH`나 스크립트를 고칠 필요가 없어요.
- 빼 놓은 것: `stdbuf`(공유 라이브러리를 끼워 넣는 방식이라 정적 프로그램과 안 맞아요), `kill`, `uptime`, `hostname`(BusyBox 것을 써요), SELinux 명령 `chcon`·`runcon`, 로그인 기록을 읽는 `who`·`users`·`pinky`. ACL, 확장 속성, 번역도 빼요.
- 셸(`/bin/sh`), `grep`, `sed`, `awk`, `find`, `tar`, `vi`, 네트워크 도구는 여전히 BusyBox예요.

### df가 읽는 `/proc/self/mountinfo` (`kernel/src/procfs.rs`)

GNU `df`는 처음에 "cannot read table of mounted file systems"로 멈췄어요. 마운트 목록을 `/proc/self/mountinfo`에서 읽는데 Ferrox에는 `/proc/mounts`만 있었어요. 이제 같은 목록을 mountinfo 꼴(번호, 부모, 장치, 뿌리, 자리, 옵션, `-`, 종류, 원본, 옵션)로도 보여 줘요. 용량은 원래 있던 `statfs`로 읽어요.

### eventfd (`kernel/src/eventfd.rs`, `linux.rs`, `syscall.rs`)

- `eventfd`(284)와 `eventfd2`(290). 파일 하나가 64비트 숫자 하나예요. `write`는 숫자를 더하고, `read`는 숫자를 가져가고 0으로 돌려요. `EFD_SEMAPHORE`이면 1씩 가져가요.
- 숫자가 0이면 `read`가, 넘치면(최대 2^64−2) `write`가 기다려요. `EFD_NONBLOCK`이면 `EAGAIN`, 시그널이 오면 `EINTR`예요. 기다리는 곳은 파이프의 대기열을 같이 써요.
- `poll`, `select`, `epoll`이 읽기(숫자 > 0)와 쓰기(숫자 < 최대)를 알아요.
- `/proc/self/fd`에는 `anon_inode:[eventfd]`로 보여요. 잠금 순위는 파이프와 같은 25예요([LOCKING.md](../LOCKING.md)).
- BKL 없이 돌아요(파이프처럼 자기 잠금을 써요).
- **시험 프로그램 `ceventfd`**: 13가지를 확인해요. 더하기, 빈 상태의 `EAGAIN`, 짧은 읽기와 2^64−1 쓰기의 `EINVAL`, 넘침 한계, `poll`, 세마포어 모드, 다른 스레드나 자식 프로세스가 깨우기, `epoll_wait`, 꽉 찬 숫자에 쓰기가 기다리기, `/proc/self/fd`, 모르는 플래그. 호스트 리눅스와 Ferrox에서 모두 통과해요.
- 21단계의 curl은 eventfd가 없을 때 만들어서 그대로 파이프를 써요. 다시 빌드하지 않았어요.

### 그 밖에

- `uname -r`은 `28.0-ferrox`, 상태 줄은 `Ferrox stage 28`이에요. `man ferrox`에 COREUTILS 절을 더하고 LIMITS에서 "no eventfd"를 뺐어요.
- GNU `timeout`은 시간이 다 되면 종료 코드 124를 줘요(BusyBox는 143). 원래 시험 하나를 여기에 맞췄어요.
- 시험 도구(`run_tests.py`)가 줄 한가운데에 낀 커널 메시지(`[sched] #42 sh 정리...`)도 빼요.

## 28단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| GNU coreutils 빌드 | `c/ports/build.sh`, `c/ports/bin/coreutils` | `ls --version` |
| 램디스크에 링크 98개 | `build.rs` (`GNU_COREUTILS`) | `readlink /bin/ls` |
| `/proc/self/mountinfo` | `kernel/src/procfs.rs` | `df -h` |
| eventfd | `kernel/src/eventfd.rs`, `linux.rs`, `syscall.rs`, `task.rs`, `linuxfs.rs`, `lock.rs` | `ceventfd` |
| 시험 | `tools/run_tests.py` (`stage28_tests`), `c/programs/ceventfd.c` | `python3 tools/run_tests.py` |

## 28단계 돌려 보기

```
cargo run              # 그다음 OS 안에서
ls -al --color
df -h
date -d 'next friday'
sort -V
ceventfd
```

## 잰 숫자

이 컴퓨터에는 KVM이 없어서 QEMU TCG(소프트웨어 CPU)로 잰 숫자예요.

부팅(`tools/boot_time.py`, 2번씩 3묶음을 27단계와 번갈아 재고 묶음 평균의 가운데 값, 같은 컴퓨터에서 27단계 커밋 665d420을 다시 빌드해서 견줬어요):

| | 27단계 | 28단계 |
|---|---|---|
| 램디스크(initrd) | 29,362,384바이트 | 30,853,422바이트 |
| microvm 로그인까지 | 0.602초 (0.634, 0.602, 0.590) | 0.603초 (0.860, 0.598, 0.603) |
| microvm 커널 시간 | 534.1 ms | 541.0 ms |
| pvh 로그인까지 | 0.898초 (0.895, 1.028, 0.898) | 0.902초 (0.914, 0.902, 0.882) |
| pvh 커널 시간 | 743.9 ms | 718.7 ms |
| 메모리 | 193.7 MiB | 193.7 MiB |

- 램디스크는 1.49 MB 커졌고, 부팅 시간 차이는 잴 때마다 흔들리는 폭보다 작았어요.
- 27단계 기록의 0.722초와 다른 건 그날 이 컴퓨터가 느렸기 때문이에요. 같은 날 같은 컴퓨터에서 번갈아 잰 숫자끼리만 견줘요.

OS 안에서 GNU와 BusyBox 견주기(`microvm -smp 2`, `time`, 3번):

| 명령 | GNU coreutils | BusyBox |
|---|---|---|
| `sort -n` (숫자 20만 줄, `shuf`로 섞음) | 0.53, 0.49, 0.49초 | 8.86, 9.21, 9.27초 |
| `ls -lR /usr` | 0.04, 0.06, 0.05초 | 0.07, 0.05, 0.06초 |
| `sha256sum` (8 MiB) | 0.13, 0.13, 0.13초 | 0.14, 0.14, 0.16초 |

## 자동 테스트 (292개)

모두 292개예요(28단계에서 6개 더했어요). ssh 클라이언트가 없어서 ssh·TLS 시험 40개는 건너뛰어요(통과로 셈).

| 방식 | 결과 |
|---|---|
| pvh | 252/252 |
| bios | 252/252 |
| uefi | 252/252 |

처음 pvh에서는 `timeout`의 종료 코드 시험이 실패했어요(GNU는 124, 예전 시험은 BusyBox의 143을 기대). 두 번째 pvh에서는 원래도 TCG에서 가끔 실패하는 `csched`와, 커널 메시지가 출력 줄 한가운데에 낀 셸 시험이 실패했어요. `timeout` 시험을 고친 뒤 bios·uefi가, 시험 도구까지 고친 뒤 세 번째 pvh가 252/252로 통과했어요.

28단계 새 시험(`stage28_tests`, 모든 방식에서 돌아요):

1. `ceventfd`: 13가지 모두 통과.
2. Python `os.eventfd`.
3. `ls`와 `sort`가 `/usr/bin/coreutils`를 가리키고 GNU coreutils 9.7이라고 말해요.
4. `sort -V`, `numfmt`, `date -d`, `factor`, `stat -c`.
5. `timeout`이 124로 끝내고, `/disk`에서 `cp -a`, `mv`, `du`, `rm -r`.
6. `df`가 `/proc/self/mountinfo`와 `statfs`로 표를 보여 줘요.

## 지금의 한계 (28단계)

- `grep`, `sed`, `awk`, `find`, `tar`와 셸은 아직 BusyBox예요. GNU판은 필요해지면 같은 방식으로 옮길 수 있어요.
- `stdbuf`는 없어요. 정적 프로그램에는 끼워 넣을 수 없어요.
- `/proc/self/mountinfo`의 장치 번호는 실제 장치가 아니라 차례 번호예요.
- gcc는 뒤로 미뤘어요.
- git과 Python은 여전히 https가 안 돼요(OpenSSL 없음).

## 다음에 해 볼 만한 것

- B7: 호스트 시계에 맞추기.
- 그다음 C: 커널이 남기는 명령 기록(JSON), 프로세스별 권한, 명령 단위 되돌리기.

---

[← 단계 목록](README.md) · [27단계 →](stage-27.md)
