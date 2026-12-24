[← 단계 목록](README.md) · [42단계 →](stage-42.md)

# 43단계: chroot, flock, 알파인 apk가 쓰는 시스템 호출

[로드맵](../ROADMAP.md)에서 패키지는 알파인 리눅스의 `apk`를 빌려 쓰기로 했어요. 알파인은 Ferrox처럼 musl을 써서 패키지를 그대로 깔 가능성이 가장 커요. 그런데 `apk`는 설치 스크립트를 `chroot` 안에서 돌리고 패키지 목록을 `flock`으로 잠그는데, 42단계까지 `chroot`는 늘 `EPERM`이었고 `flock`은 아무것도 안 하고 0만 돌려줬어요. 이제 둘 다 진짜로 돼요. `apk`가 패키지를 깔 때 쓴다고 알고 있는 나머지 호출(`mkdirat`, `renameat`, `linkat` …)은 그 순서대로 불러 보는 시험 프로그램 `capk`로 확인했어요.

**진짜 `apk`로는 아직 시험하지 못했어요.** 작업 컴퓨터의 네트워크 설정이 알파인 저장소(`dl-cdn.alpinelinux.org`)를 막아요. 그래서 `apk add`로 알파인 패키지가 깔린다는 로드맵의 기준은 아직 채우지 못했고, 이 단계는 그 준비예요.

```
root@ferrox:~# capk | tail -n 1        # 시험판(MYOS_TEST_IMAGE=1)에만 있어요
capk: 43 ok, 0 failed
```

## 43단계에서 한 것

### chroot(2) (`kernel/src/linuxfs.rs`, `kernel/src/vfs.rs`)

- 프로세스마다 루트가 있어요(`Cred.root`). `chroot`는 이 프로세스의 스레드 모두에 적용되고, fork·스레드·exec가 그대로 물려받아요.
- 경로 풀기(`vfs::walk_as`)가 새 루트에서 시작해요. `..`은 새 루트에서 멈추고, 절대 경로를 가리키는 심볼릭 링크도 새 루트부터 풀어요. 안에서 한 번 더 `chroot`하면 그 밑으로 좁아져요.
- root만 할 수 있어요. 보통 사용자는 `EPERM`이에요.
- 리눅스와 일부러 다르게 한 것이 있어요.
  - `chroot`하면 지금 디렉터리도 새 루트(`/`)로 옮겨요. 리눅스는 그대로 둬요.
  - 루트 밖을 가리키는 디렉터리 번호(`chroot` 전에 열었거나 밖에서 받은 것)로 `openat`·`fchdir`를 하면 `EACCES`예요.
  - `chroot` 안에서는 `mount`·`umount`가 `EPERM`이에요. `/proc`이 필요하면 밖에서 먼저 붙여 줘요.
- 38단계의 정책과는 함께 쓰지 않아요. 정책의 규칙은 진짜 경로로 적혀 있어서, 정책 안에서는 `chroot`가, `chroot` 안에서는 정책 붙이기가 `EPERM`이에요.

### 진짜 경로로 기억하기 (`kernel/src/vfs.rs`, `kernel/src/procfs.rs`)

- 커널은 지금 디렉터리, 열린 파일과 디렉터리, 실행 파일의 경로를 모두 진짜 루트에서 본 경로로 기억해요. `chroot`한 프로세스에게 보여 줄 때만 그 루트 안 경로로 바꿔요(`real_path`, `view_path`).
- 그래서 밖에서 `/proc/PID/root`, `cwd`, `exe`, `fd/N`을 읽으면 진짜 경로가 나오고, 같은 루트 안에서 읽으면 `/`부터 나와요. `chroot` 안에서 연 번호를 소켓(`SCM_RIGHTS`)으로 밖에 보내도 받은 쪽에는 진짜 그 디렉터리예요.
- 34단계의 inotify 알림(쓰기, 닫기)도 진짜 경로로 디렉터리를 찾아요.
- 30단계의 감사 기록에 `"ev":"chroot"` 줄이 생겼고, `chroot`한 프로세스의 줄에는 `"root"` 칸이 붙어요. 그 줄의 경로는 그 루트 안 기준이에요.

### flock(2) (`kernel/src/flock.rs`)

- 파일 하나를 통째로 잠그는 BSD 잠금이에요. 공유(`LOCK_SH`), 독점(`LOCK_EX`), 풀기(`LOCK_UN`), 기다리지 않기(`LOCK_NB`, 막히면 `EWOULDBLOCK`)가 돼요.
- 리눅스처럼 잠금의 주인은 열린 파일이에요. dup·fork로 나눈 번호는 같은 잠금을 함께 갖고, 같은 파일을 두 번 열어 얻은 번호끼리는 서로 막아요. 마지막 번호가 닫히면 풀려요.
- 기다리는 쪽은 0.02초마다 다시 봐요. 기다리다 시그널이 오면 `EINTR`이에요.
- 파이프·소켓처럼 잠글 파일이 없는 것은 전처럼 0을 돌려줘요.
- 잠금 표의 락 순위는 29예요([LOCKING.md](../LOCKING.md)).

### apk가 하는 일을 흉내 낸 시험 `capk` (`c/programs/capk.c`)

가짜 루트 `/tmp/capk-r`에서 `apk`가 패키지를 까는 일을 흉내 내요.

1. `mkdirat`로 `lib/apk/db`, `etc/apk`, `var/cache/misc` 같은 폴더를 만들고, `lib/apk/db/lock`을 `flock`으로 잠가요.
2. 파일을 임시 이름으로 쓰고 권한·주인·시각을 맞춘 뒤 `renameat`으로 제자리에 놓아요. 심볼릭 링크, 하드 링크, FIFO도 만들어요.
3. 패키지 목록을 쓰고 `mmap`으로 읽어요.
4. 새 루트의 musl 로더로 동적 링크 프로그램을 돌려요. 알파인 패키지는 동적 링크라서 꼭 필요해요.
5. `fchdir(root_fd)`, `chroot(".")`, `execve`로 설치 스크립트를 새 루트의 `/bin/sh`로 돌려요.

새로 넣은 호출은 `chroot`와 `flock`이에요. 나머지는 이미 있던 것이고, `apk`가 쓰는 대로 불러도 되는지 확인했어요.

### 점검에서 고친 것

구현이 끝난 뒤 따로 점검해서 나온 것이에요.

- **열린 디렉터리의 뜻이 `chroot` 앞뒤로 달라짐(고침)**: 경로를 루트 안 기준으로 기억해서, `chroot` 전에 연 번호의 `openat`과 `fstat`이 서로 다른 디렉터리를 볼 수 있었어요. 이제 진짜 경로로 기억해요(위).
- **공유 잠금을 쥔 둘이 함께 독점을 청하면 서로 기다림(고침)**: 리눅스처럼, 바꾸다 막히면 쥔 잠금을 먼저 내려놓아요. 그래서 `LOCK_NB`로 바꾸다 막혀도 원래 잠금은 없어져요.
- **잘못된 `flock` 인자(고침)**: 파일이든 파이프든 `EINVAL`이에요.
- **`chroot` 안에서 정책을 붙이면 규칙의 뜻이 어긋남(고침)**: 이제 `EPERM`이에요.

합친 뒤 한 번 더 점검해서 고친 것이에요.

- **`/proc` 링크를 글자 그대로 따라감**: `chroot` 안에서 `/proc/PID/cwd`나 `root`를 따라가면, 그 글자와 이름이 같은 루트 안의 엉뚱한 파일에 닿을 수 있었어요. 이제 링크가 가리키는 진짜 자리를 보고, 루트 밖이면 `EACCES`예요.
- **`/proc/mounts`**: `chroot`한 프로세스에게는 그 루트 안의 마운트만, 루트 안 경로로 보여 줘요.
- **지운 루트 디렉터리**: 루트로 쓰는 디렉터리를 커널이 붙잡고 있어요. 밖에서 지워도 같은 번호로 만든 다른 디렉터리가 루트가 되지 않아요. 지워진 루트에는 파일을 만들 수 없어요(`ENOENT`).
- **AF_UNIX의 상대 경로**: 늘 `/`에서 풀던 것을 지금 디렉터리에서 풀어요. 소켓 파일을 지우고 같은 이름으로 다시 `bind`하는 것도 언제나 돼요.
- **진짜 루트에서 `chroot("/")`**: 바꾸는 것이 없으니 그 뒤에도 `mount`와 정책을 쓸 수 있어요.
- **감사 기록**: 루트 밖 파일의 경로 앞에 `(unreachable)`을 붙여요. 막힌 접근도 적어요.
- **`flock`**: `O_PATH` 번호는 `EBADF`예요. 기다리는 동안 열린 파일을 쥐지 않아서, 기다리던 스레드가 다른 스레드의 `exec`로 없어져도 잠금이 남지 않아요. 기다리는 사이에 번호가 닫히거나 다른 파일로 바뀌면 `EBADF`예요.
- **inotify**: 쓰기·닫기 알림은 그 이름에 지금도 그 파일이 있을 때만 보내요. 정책 안에서는 읽을 수 있는 디렉터리만 지켜볼 수 있어요.

## 43단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| `chroot(2)` | `kernel/src/linuxfs.rs`, `kernel/src/vfs.rs`, `kernel/src/linux.rs` | `chroot 폴더 /bin/sh` |
| 진짜 경로로 기억하기, `/proc/PID/root`·`cwd`·`exe`·`fd` | `kernel/src/vfs.rs`, `kernel/src/procfs.rs`, `kernel/src/process.rs`, `kernel/src/inotify.rs` | 밖에서 `readlink /proc/PID/root` |
| 감사 기록의 `chroot`, `"root"` | `kernel/src/audit.rs`, `kernel/src/linux.rs` | `grep chroot /proc/audit` |
| `chroot`와 정책을 함께 못 쓰게 | `kernel/src/policy.rs`, `kernel/src/linuxfs.rs` | `sandbox -r / -x / -- chroot 폴더 /bin/sh`가 거절됨 |
| `flock(2)` | `kernel/src/flock.rs`, `kernel/src/task.rs`, `kernel/src/lock.rs` | `flock 파일 명령` |
| 시험 | `c/programs/capk.c`, `c/programs/cchroot.c`, `c/programs/cflock.c`, `tools/run_tests.py` (`stage43_main`) | `python3 tools/run_tests.py` |

## 시험

- `capk`: 43개 통과, 실패 0이에요. 43개 가운데 하나(새 루트 안의 동적 프로그램)는 시험판의 `cdynamic`을 써요.
- `stage43_main`(3개): `capk`가 실패 없이 끝남, `chroot` 안의 셸은 새 루트만 봄(`cd ../../..` 해도 `/`이고 바깥의 `/etc/ferrox`가 안 보임), 보통 사용자와 정책 안 프로세스의 `chroot`는 거절되고 감사 기록에 `"root"`가 붙은 줄이 남음.

- `cchroot`(7개, `stage43_corners_main`): 위의 `/proc` 링크, 마운트 표, 소켓 이름, 지운 루트를 봐요.
- `cflock`(46개, `stage43_flock_main`): 주인, 공유와 독점 바꾸기, 기다리다 받은 시그널, 스레드와 `exec`, inotify 알림이 가는 곳을 봐요. 정책 안의 inotify 시험이 하나 더 있어요.

43~45단계는 한꺼번에 합쳐서 전체 시험을 돌렸어요. 결과는 [45단계 기록](stage-45.md#시험)에 있어요.

## 아직 안 되는 것

- 진짜 `apk`와 알파인 저장소로 시험하지 못했어요(위). 저장소에 닿을 수 있는 컴퓨터에서 `apk add`, 저장소 서명 확인, 진짜 패키지의 설치 스크립트를 봐야 해요.
- `chroot`와 정책(`sandbox`)을 한 프로세스에 함께 쓸 수 없어요.
- `fcntl`의 줄 단위 잠금(`F_SETLK`)은 아직 늘 성공이라고만 해요.
- `flock` 명령은 BusyBox의 것이라 `-w`(기다릴 시간)가 없어요. `-n`, `-s`, `-x`, `-u`, `-c`는 돼요.
- `flock`이 풀릴 때 기다리는 쪽을 바로 깨우지 않아요. 최대 0.02초 늦게 알아요.
