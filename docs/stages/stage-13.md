[← 단계 목록](README.md) · [← 14단계](stage-14.md) · [12단계 →](stage-12.md)

# 13단계: 스레드

12단계까지 리눅스용 C 프로그램은 돌았지만 **스레드**가 없었어요. 그래서 `pthread_create`를 부르는 프로그램(병렬 압축기, 많은 서버)은 시작하자마자 멈췄어요. 13단계에서 리눅스와 같은 모양의 스레드를 넣었어요. musl의 pthread가 **고치지 않고 그대로** 돌고, 증거로 진짜 pthread 프로그램 **pigz 2.8**(gzip을 여러 스레드로 나눠서 압축하는 프로그램)을 원래 소스 그대로 빌드해 넣었어요.

```
my_os:/$ cthread
cthread: testing threads (pthread)
  [ok] pthread_create: 4 threads
  [ok] pthread_join returns each thread's value
  [ok] getpid() is the same in every thread
  [ok] gettid() is different in every thread (and not the pid in a new thread)
  [ok] 16 threads x 20000 increments with a mutex: counter = 320000
  [ok] condvar producer/consumer: 3+3 threads, 8 slots, sum 913504500
  [ok] __thread variables and pthread_setspecific are separate per thread
  [ok] one thread blocks in accept() while main connects to it
  [ok] pthread_cond_timedwait times out after about 0.2 s
  [ok] 300 threads, 30 at a time (stacks are reused)
  [ok] pthread_kill: the handler runs in the target thread
  [ok] pthread_cancel stops a thread sleeping in sleep()
  [ok] fork() from a thread while another thread runs; waitpid gets 42
  ...
cthread: all 25 checks passed

my_os:/$ seq 1 60000 > /tmp/n.txt
my_os:/$ pigz -p 4 -k /tmp/n.txt          # 스레드 4개로 압축해요
my_os:/$ pigz -l /tmp/n.txt.gz
compressed   original reduced  name
    128124     348894   63.3%  n.txt
my_os:/$ pigz -d -c /tmp/n.txt.gz | wc -l
60000
```

- **스레드 만들기** (`clone`에 `CLONE_THREAD`, `kernel/src/syscall.rs`의 `clone_thread`): 새 스레드는 만든 스레드와 **주소 공간, 파일 표, 시그널 처리 방법, 지금 디렉터리를 함께 써요.** 따로 가지는 것은 스레드 번호, 스택, FS 기준 주소(스레드 지역 변수 `__thread`), 시그널 마스크, 기다리는 시그널, 커널 스택, 부동소수점 상태예요. `CLONE_SETTLS`, `CLONE_PARENT_SETTID`, `CLONE_CHILD_SETTID`, `CLONE_CHILD_CLEARTID`(스레드가 끝나면 커널이 그 자리에 0을 쓰고 깨워 줘요. `pthread_join`이 이걸 기다려요), `set_tid_address`.
- **프로세스와 스레드 번호**: `getpid()`는 프로세스 번호(첫 스레드의 번호), `gettid()`는 스레드마다 달라요. 부모, 좀비, `waitpid`, `SIGCHLD`는 프로세스 단위예요. 프로세스는 **마지막 스레드가 끝날 때** 끝나요(그래서 `main`이 `pthread_exit`를 불러도 다른 스레드는 계속 돌아요).
- **futex** (`kernel/src/linux.rs`의 `sys_futex`, `kernel/src/scheduler.rs`): 뮤텍스, 조건 변수, `pthread_join`, 세마포어가 모두 이걸로 기다리고 깨워요. `FUTEX_WAIT`/`WAKE`, `WAIT_BITSET`/`WAKE_BITSET`(절대 시각), `REQUEUE`/`CMP_REQUEUE`, `WAKE_OP`, 시간 제한(`ETIMEDOUT`), 시그널(`EINTR`), 값이 바뀌었으면 `EAGAIN`. 값 확인과 잠들기를 인터럽트를 끈 채로 해서 깨우기를 놓치지 않아요.
- **끝내기 두 가지**: `exit`는 스레드 하나, `exit_group`(C의 `exit()`)은 프로세스 전체예요. 프로세스 전체가 끝날 때는 다른 스레드를 그 자리에서 지우지 않고 "끝나는 중"으로 표시하고 깨워요. 각 스레드가 커널 안에서 하던 일을 놓고 스스로 끝나야 커널 스택에 든 열린 파일과 소켓이 깨끗하게 정리되거든요. 한 스레드가 죽으면(SIGSEGV), Ctrl+C를 누르면, `kill`을 받으면 모두 같은 길로 프로세스 전체가 끝나요.
- **스레드와 시그널**: `tgkill`/`tkill`(`pthread_kill`, `raise`)은 스레드 하나에게, `kill`은 프로세스에게 보내요. 프로세스에게 온 시그널은 그것을 막지 않은 스레드가 받아요(리눅스와 같아요). 시그널 마스크(`pthread_sigmask`)는 스레드마다 따로, 처리 함수는 프로세스 전체가 함께예요.
- **함께 쓰는 주소 공간 장부** (`kernel/src/task.rs`의 `Mm`): 메모리 구역(`mmap`, `brk`, 스택), 쓴 페이지 수를 모든 스레드가 하나의 장부로 함께 봐요. 빈 자리 찾기와 차지하기를 한 번에 해서 두 스레드가 동시에 `malloc`/`mmap`해도 같은 자리를 받지 않아요. 한 스레드의 `munmap`, `mprotect`가 다른 스레드에게도 바로 보여요. 주소 공간은 마지막 스레드가 끝나야 돌려줘요.
- **스레드가 있는 프로세스의 `fork`와 `exec`**: `fork`한 자식에는 부른 스레드 하나만 있고(리눅스와 같아요), copy-on-write는 그대로 돼요. `exec`하면 다른 스레드는 모두 끝나요.

예전 기능은 모두 그대로예요. 예전 101개에 새 시험 8개를 더한 자동 테스트 **109개가 BIOS와 UEFI에서 모두 통과**했어요.

![13단계: OS 안에서 cthread의 스레드 검사와 pigz 병렬 압축이 돌아요](../../screenshots/14-stage13-threads.png)

## 13단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 스레드 = 같은 프로세스 번호(`tgid`)를 가진 태스크, 함께 쓰는 주소 공간 장부(`Mm`)와 파일 표(`FdTable`) | `kernel/src/task.rs` | `cthread` |
| 프로세스 단위 끝내기(마지막 스레드), 끝나는 중 표시(`kill_group`), futex 기다리는 줄, 스레드에게 시그널 | `kernel/src/scheduler.rs` | `cthread exit`, `cthread crash` |
| `clone` 스레드, `futex`, `exit`/`exit_group`, `gettid`, `tgkill`, `set_tid_address` | `kernel/src/linux.rs`, `kernel/src/syscall.rs` | `cthread` |
| 페이지 폴트·`mmap`·`brk`가 함께 쓰는 장부를 씀 | `kernel/src/vm.rs`, `kernel/src/linux.rs` | `cthread`(6개 스레드가 함께 malloc) |
| `exec`할 때 다른 스레드 끝내기, 주소 공간은 마지막에 돌려주기 | `kernel/src/process.rs` | `cthread` |
| 시그널 처리 방법을 모든 스레드에(`SA_RESETHAND`도) | `kernel/src/signal.rs` | `cthread` |
| 새 C 프로그램 `cthread` | `c/programs/cthread.c` (`c/prebuilt/`에도) | 아래 표 |
| pigz 2.8 + zlib 1.3.1 | `c/pigz/` (새 폴더), `build.rs` | `pigz` |
| 시험 8개 추가, `uname`은 13.0 | `tools/run_tests.py` | `python3 tools/run_tests.py` |

## 새 프로그램

| 명령 | 하는 일 |
|---|---|
| `cthread` | 스레드 검사 25가지: 만들기와 기다리기, 뮤텍스(16개 스레드가 32만 번), 조건 변수 생산자·소비자, `__thread`와 `pthread_setspecific`, 한 스레드가 `nanosleep`/`accept`에서 기다리는 동안 다른 스레드 돌기, 시간 제한 기다리기, 분리된 스레드, 300개 스레드, 4 MiB 스택, 함께 `malloc`, `pthread_kill`, 시그널 마스크, `pthread_cancel`, 스레드에서 `fork` |
| `cthread exit` | 다른 스레드 3개가 잠든 동안 한 스레드가 `exit(7)`: 프로세스 전체가 7로 끝나요 |
| `cthread mainexit` | `main`이 `pthread_exit`로 먼저 끝나도 남은 스레드가 일을 마쳐요 |
| `cthread crash` | 한 스레드가 NULL에 쓰면 프로세스 전체가 SIGSEGV(`code -11`)로 끝나요 |
| `cthread wait` | 스레드 4개(돌고, 자고)가 있는 프로세스. Ctrl+C로 한꺼번에 멈춰요 |
| `cthread bench N` | 스레드 N개가 뮤텍스로 카운터를 올리는 시간 |
| `pigz`, `pigz -d`, `pigz -l`, `pigz -p 스레드수` | 진짜 프로그램 pigz 2.8. 128 KiB 조각마다 스레드가 나눠 압축해요. 결과는 리눅스에서 만든 것과 바이트까지 같아요 |

## 스레드는 이렇게 생겼어요

```
프로세스 #7 (pigz)                     ← getpid() = 7, 부모·좀비·waitpid는 이 단위
 ├─ 스레드 #7  (main)   ┐
 ├─ 스레드 #8           │  함께: 주소 공간(L4 + Mm 장부), 파일 표, 시그널 처리 방법, 지금 디렉터리
 ├─ 스레드 #9           │  따로: 스레드 번호, 스택, FS 기준 주소(TLS), 시그널 마스크, 커널 스택, FPU
 └─ 스레드 #10          ┘

pthread_mutex_lock
  └─ 다툼이 없으면: lock cmpxchg 한 번 (커널에 오지 않아요)
  └─ 다투면: futex(&lock, WAIT, 2) ── 잠듦 (WaitingForFutex{L4, 주소})
pthread_mutex_unlock
  └─ 기다리는 이가 있으면: futex(&lock, WAKE, 1) ── 같은 L4, 같은 주소에서 자는 스레드 하나를 깨워요
```

스케줄러는 스레드를 따로따로 돌려요(CPU는 여전히 하나라서 정말 동시에 돌지는 않고, 10 ms마다 번갈아 돌아요). 그래서 한 스레드가 `accept`나 `nanosleep`, `read`에서 잠들어도 나머지는 계속 돌아요. `ps`에는 스레드마다 한 줄씩 나와요.

## 자동 테스트 (109개)

```
python3 tools/run_tests.py            # BIOS
python3 tools/run_tests.py uefi       # UEFI
```

13단계에서 더한 시험 8개: `cthread` 25가지, 한 스레드의 `exit(7)`, `main`의 `pthread_exit`, 한 스레드의 충돌, Ctrl+C로 스레드 4개짜리 프로세스 멈추기, **pigz로 압축한 결과가 이 컴퓨터(리눅스)에서 같은 파일을 압축한 크기와 같은지**와 스레드가 2개 넘게 생겼는지, `pigz -d`로 되돌리기, 그리고 모든 시험 뒤에 태스크 수와 쓰는 메모리 프레임이 처음과 같은지(스레드가 남거나 메모리가 새지 않는지).

## 지금의 한계 (13단계)

- **CPU는 하나만 써요(SMP 없음).** 스레드는 번갈아 돌 뿐이라 pigz가 더 빨라지지는 않아요. 여러 CPU를 쓰려면 CPU마다 스케줄러, APIC, 락 다시 만들기가 필요해요.
- **futex의 우선순위 상속(PI) 뮤텍스, robust 뮤텍스가 없어요.** `set_robust_list`는 받기만 하고, 뮤텍스를 잡은 채 죽은 스레드의 뮤텍스를 풀어 주지 않아요. 여러 프로세스가 공유 메모리로 futex를 쓰는 것도 안 돼요(공유 메모리가 없으니까요).
- **`CLONE_VFORK`는 진짜 vfork가 아니에요.** copy-on-write `fork`로 대신해요(결과는 같아요).
- **시그널은 여전히 종류마다 하나씩만 쌓이고**, 작업 제어(Ctrl+Z, `SIGSTOP`/`SIGCONT`)가 없어요.
- **스레드 이름, CPU 고르기**(`prctl(PR_SET_NAME)`, `sched_setaffinity`)는 받기만 하고 아무것도 안 해요. 스레드마다 CPU 시간도 따로 세지 않아요.
- **터미널은 여전히 줄 단위**(vim, less 안 됨), `AF_UNIX`·`epoll`·IPv6 없음, 동적 링크 없음(`-static`으로 빌드해야 해요).
- 12단계까지의 한계(사용자와 권한 없음, `/disk` 파일 268 KiB, 시계 해상도 10 ms, 진짜 하드웨어 시험 안 함)는 그대로예요.

## 다음에 해 볼 만한 것

- **터미널 raw 모드:** 키를 하나씩 받는 편집기, `top`, `less`.
- **여러 CPU(SMP):** 이제 스레드가 있으니 정말로 동시에 돌게 할 수 있어요. pigz가 빨라지는 걸 볼 수 있어요.
- **`AF_UNIX`와 `epoll`:** 스레드와 함께 큰 서버 프로그램(nginx, 데이터베이스)을 옮겨오는 길이에요.
- **작업 제어, 그래픽과 마우스.**

## 파일 설명 (13단계에서 바뀐 것)

| 파일 | 하는 일 |
|---|---|
| `kernel/src/task.rs` | `Mm`(함께 쓰는 주소 공간 장부), `FdTable`(함께 쓰는 파일 표), 스레드 필드 `tgid`, `clear_child_tid`, `exiting`, futex 기다리기 상태 |
| `kernel/src/scheduler.rs` | 프로세스 단위 끝내기와 좀비, `kill_group`, `exit_thread`, futex 줄(`futex_sleep`/`wake`/`requeue`), 프로세스·스레드에게 시그널 |
| `kernel/src/linux.rs` | `clone`, `futex`, `exit`/`exit_group`, `gettid`, `tkill`/`tgkill`, `set_tid_address`, 장부를 쓰는 `mmap`/`munmap`/`mprotect`/`brk` |
| `kernel/src/syscall.rs` | `clone_thread`, 파일 표 락, 프로세스 번호 |
| `kernel/src/vm.rs` | 페이지 폴트가 장부를 인터럽트를 끈 채로 읽어요 |
| `kernel/src/process.rs`, `kernel/src/signal.rs` | `exec`의 다른 스레드 끝내기, 시그널 처리 방법을 프로세스 전체에 |
| `kernel/src/lock.rs` | 그대로. 함께 쓰는 장부와 파일 표는 `IrqLock`(인터럽트를 끄고 잡는 락)을 써요. 보통 `SpinLock`을 쓰면, 락을 잡은 스레드가 쫓겨난 뒤 다른 스레드가 페이지 폴트에서 같은 락을 기다리며 영원히 멈출 수 있거든요 |
| `c/programs/cthread.c` | 스레드 검사 프로그램 (`c/prebuilt/`에도) |
| `c/pigz/` | pigz 2.8 실행 파일(zlib 1.3.1 포함, musl 정적 링크), 다시 빌드하는 `build.sh`, 설명 |
| `tools/run_tests.py` | 13단계 시험 8개 |

pigz와 zlib은 zlib 라이선스예요. 소스는 고치지 않고 썼어요: `pigz_2.8.orig.tar.xz`(SHA-256 `bec34f9d61e28b9b069da9efd53e73d22cd207a4798ed664832dc9b17aa486aa`), `zlib-1.3.1.tar.gz`(SHA-256 `9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23`).

---

[← 단계 목록](README.md) · [← 14단계](stage-14.md) · [12단계 →](stage-12.md)
