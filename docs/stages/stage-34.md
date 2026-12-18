[← 단계 목록](README.md) · [33단계 →](stage-33.md)

# 34단계: 리눅스 시스템 호출 묶음(timerfd·signalfd·inotify·memfd·SysV IPC 등)

[Alpine 대비 점검](../ROADMAP.md)에서 꼭 필요한데 빠진 것 하나가 시스템 호출 묶음이었어요. 이벤트 루프(Node.js의 libuv, Python asyncio), 파일 감시, 여러 프로세스 프로그램이 부르는 `timerfd`, `signalfd`, `inotify`, `memfd_create`, `waitid`, `preadv`, System V IPC 같은 호출이 모두 `ENOSYS`였어요. 이제 리눅스와 같은 번호, 같은 구조체로 받아요.

```
root@ferrox:~# python3 -c 'import os; fd = os.memfd_create("notes"); print(os.readlink("/proc/self/fd/%d" % fd))'
/memfd:notes (deleted)
root@ferrox:~# python3 -c 'import ctypes; c = ctypes.CDLL(None); print(c.shmget(0x3434, 4096, 0o1640))'
0
root@ferrox:~# ipcs -m

------ Shared Memory Segments --------
key        shmid      owner      perms      bytes      nattch     status
0x00003434 0          root       640        4096       0
root@ferrox:~# clinux | tail -1
clinux: 67 ok, 0 fail
```

## 34단계에서 한 것

### 파일 디스크립터로 받는 타이머·시그널·파일 감시

- `kernel/src/anonfd.rs`(새 파일)가 eventfd 같은 "이름 없는 파일"을 묶어요. `read`·`write`·`poll`·`epoll`·`FIONREAD`에 그대로 쓰이고, `/proc/self/fd`에는 `anon_inode:[timerfd]`처럼 보여요.
- `timerfd_create`·`timerfd_settime`·`timerfd_gettime`: `CLOCK_REALTIME`, `MONOTONIC`, `BOOTTIME`과 `_ALARM` 둘, 상대·절대 시각(`TFD_TIMER_ABSTIME`), 반복 간격. `read`는 그동안 몇 번 울렸는지 8바이트로 돌려줘요. 커널 틱마다 다음 울릴 시각을 확인해요.
- `signalfd`·`signalfd4`: 막아 둔 시그널을 `read`로 꺼내요(`signalfd_siginfo` 128바이트). 같은 fd에 다시 부르면 마스크만 바꿔요. 시그널이 오면 그 fd를 기다리던 `poll`·`epoll`을 깨워요.
- `inotify_init`·`inotify_init1`·`inotify_add_watch`·`inotify_rm_watch`(`kernel/src/inotify.rs`, 새 파일): `IN_CREATE`, `IN_DELETE`, `IN_MODIFY`, `IN_ATTRIB`, `IN_CLOSE_WRITE`, `IN_MOVED_FROM`/`IN_MOVED_TO`(같은 쿠키), `IN_DELETE_SELF`, `IN_MOVE_SELF`, `IN_IGNORED`, `IN_ONESHOT`, `IN_MASK_ADD`, `IN_ONLYDIR`, `IN_DONT_FOLLOW`. 리눅스처럼 바로 앞과 똑같은 이벤트는 하나로 합쳐요. 감시하려면 읽기 권한이 있어야 해요.

### 공유 메모리와 System V IPC

- `memfd_create`: 숨은 램 파일을 만들어요. `/proc/self/fd`에 `/memfd:이름 (deleted)`로 보이고, `ftruncate`·`mmap(MAP_SHARED)`·`fork` 뒤 공유가 돼요. `MFD_CLOEXEC`, `MFD_ALLOW_SEALING`을 받아요.
- System V IPC(`kernel/src/sysvipc.rs`, 새 파일), 리눅스와 같은 `ipc64_perm`과 id 모양(칸 번호 + 32768×세대):
  - 공유 메모리 `shmget`·`shmat`·`shmdt`·`shmctl`(`IPC_STAT`·`IPC_SET`·`IPC_RMID`·`IPC_INFO`·`SHM_INFO`·`SHM_STAT`·`SHM_LOCK`): 조각마다 숨은 램 파일 하나를 `MAP_SHARED`로 붙여요. `fork`한 자식도 붙어 있고, `exec`이나 끝날 때 떼요. `IPC_RMID` 뒤 마지막으로 떼면 없어져요.
  - 세마포어 `semget`·`semop`·`semtimedop`·`semctl`: 여러 개를 한꺼번에(전부 되거나 전부 안 되거나), `IPC_NOWAIT`, 기다리는 수(`GETNCNT`·`GETZCNT`), 지우면 기다리던 쪽이 `EIDRM`.
  - 메시지 큐 `msgget`·`msgsnd`·`msgrcv`·`msgctl`: 종류 0·양수·음수, `MSG_EXCEPT`, `MSG_NOERROR`, 큐가 차면 기다리기, `ENOMSG`.
  - 권한은 리눅스처럼 주인·그룹·나머지 비트로 확인해요. `/proc/sysvipc/shm`·`sem`·`msg`가 생겨서 busybox `ipcs`·`ipcrm`이 돼요.

### 그 밖의 시스템 호출

- `waitid`(`P_ALL`·`P_PID`·`P_PGID`, `WEXITED`·`WSTOPPED`·`WNOHANG`·`WNOWAIT`, `siginfo` 채우기).
- `preadv`·`pwritev`·`preadv2`·`pwritev2`(위치 -1이면 지금 위치), `copy_file_range`, `close_range`(`CLOSE_RANGE_CLOEXEC`).
- `sched_setaffinity`, `sched_getparam`·`sched_setparam`, `sched_getscheduler`·`sched_setscheduler`(보통 정책만, 실시간은 `EPERM`), `sched_get_priority_max`·`min`, `sched_rr_get_interval`.
- `mlock`·`munlock`·`mlockall`·`munlockall`·`mlock2`는 받기만 해요(스왑이 없어서 할 일이 없어요).
- `fcntl(F_GET_SEALS)`는 `F_SEAL_SEAL`, `F_ADD_SEALS`는 `EPERM`.
- 리눅스 시스템 호출 번호가 약 187개에서 약 229개로 늘었어요.
- `uname -r`은 `34.0-ferrox`, 상태 줄은 `Ferrox stage 34`예요. `man ferrox`와 `/README.txt`에 34단계 설명을 더했어요.

## 34단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| timerfd, signalfd, 이름 없는 파일 | `kernel/src/anonfd.rs`(새 파일), `kernel/src/scheduler.rs` | `clinux timerfd signalfd` |
| inotify | `kernel/src/inotify.rs`(새 파일), `kernel/src/vfs.rs`, `kernel/src/task.rs` | `clinux inotify` |
| System V IPC, `/proc/sysvipc` | `kernel/src/sysvipc.rs`(새 파일), `kernel/src/procfs.rs` | `ipcs` |
| memfd, waitid, preadv, sched, 번호 나누기 | `kernel/src/linuxext.rs`(새 파일), `kernel/src/linux.rs` | `clinux memfd waitid vec` |
| `EIDRM`·`ENOMSG`, fork·exec에서 공유 메모리 | `kernel/src/syscall.rs` | `clinux shm` |
| C 시험 프로그램 | `c/programs/clinux.c`(새 파일) | `clinux` |
| 시험 | `tools/run_tests.py` (`stage34_main`) | `python3 tools/run_tests.py` |

## 잰 숫자

QEMU TCG(KVM 없음). 새 호출은 프로그램이 부를 때만 일하고, 타이머 틱에서는 걸린 timerfd가 없으면 숫자 하나만 비교해요.

| | 33단계 | 34단계 |
|---|---|---|
| 커널 줄 수(`kernel/src`) | 33,192 | 35,623 |
| 리눅스 시스템 호출 번호 | 약 187개 | 약 229개 |
| initrd | 49,025,025바이트 | 49,079,194바이트 |
| `clinux` | (없음, 모두 `ENOSYS`) | 67개 통과 |

부팅 시간은 같은 작업 컴퓨터에서 33단계 커널과 번갈아 쟀어요(`tools/boot_time.py`).

| | 33단계 | 34단계 |
|---|---|---|
| microvm 로그인까지(5번 평균, 두 차례) | 0.958초, 0.776초 | 0.751초, 0.752초 |
| pvh 로그인까지(3번 평균, 두 차례) | 1.006초, 1.258초 | 1.144초, 1.016초 |
| 메모리 | 193.7 MiB | 193.7 MiB |

두 커널 모두 재는 흔들림이 차이보다 커서, 부팅 시간은 그대로라고 봐요.

## 시험

시험 12개를 더해서 348개가 됐어요.

- `c/programs/clinux.c`가 10묶음 67개를 확인해요: timerfd 7, signalfd 3, inotify 8, memfd 7, waitid 5, preadv·pwritev·copy_file_range 5, close_range·sched·mlock 7, 공유 메모리 9, 세마포어 7, 메시지 큐 9. 묶음마다 시험 하나예요.
- Python에서 `os.memfd_create`, `os.waitid`, `os.preadv`, `os.copy_file_range`가 리눅스처럼 돌아요.
- Python `ctypes`로 만든 공유 메모리 조각이 `ipcs -m`에 권한 640으로 보이고 `ipcrm`으로 지워져요.

전체 시험(한 번에 307개를 돌려요): uefi 307/307, pvh 306/307, bios 306/307. 두 실패는 모두 `csched`(TCG에서 원래 흔들리는 시험)예요. CPU 4개로 `csched`만 8번씩 돌려 보니 34단계는 공평성 검사가 2번 실패했고, 33단계 커널도 같은 검사가 2번 실패했어요.

## 아직 안 되는 것

- Node.js는 시험하지 못했어요. 작업 컴퓨터에서 musl용 Node.js를 내려받을 곳이 막혀 있었어요.
- 세마포어 `SEM_UNDO`는 받기만 하고 프로세스가 끝나도 되돌리지 않아요. `msgrcv`의 `MSG_COPY`는 `EINVAL`이에요.
- memfd 봉인(`F_ADD_SEALS`)이 없어요.
- memfd·공유 메모리 크기는 램 파일 하나의 최대 크기(48 MiB)까지예요.
- inotify에 `IN_ACCESS`, `IN_OPEN`, `IN_CLOSE_NOWRITE`가 없고, 디렉터리를 감시할 때 안 파일의 `IN_ATTRIB`는 오지 않아요. `fanotify`도 없어요.
- `sched_setaffinity`는 받기만 해요. CPU에 묶기와 실시간 스케줄링은 없어요.
- `/proc/<pid>/fdinfo`, `pidfd_*`가 없어요.
- `fork` 직후 자식이 붙은 공유 메모리를 부모가 표에 적기 전에 자식이 바로 `shmdt`하면 붙은 수가 잠깐 틀릴 수 있어요.
