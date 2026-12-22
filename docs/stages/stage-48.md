[← 단계 목록](README.md)

# 48단계: 모자란 리눅스 호환 채우기

지금까지 Ferrox는 리눅스 시스템 호출 229개쯤에 답했어요. 그중 몇 개(`prctl`, `flock`, `fcntl` 잠금 …)는 아무 일도 하지 않고 "됐어요"라고만 답했고, 프로그램을 들여다보는 도구(`strace`)는 돌지 않았어요. 이 단계는 빠진 것을 채우고, 되는 척하던 것을 진짜로 만들었어요. 이제 284개에 답하고 `strace`가 돌아요.

```
root@ferrox:~# strace -e trace=execve,open,writev echo hi
execve("/bin/echo", ["echo", "hi"], 0xfffff51218 /* 15 vars */) = 0
writev(1, [{iov_base="hi", iov_len=2}, {iov_base="\n", iov_len=1}], 2hi
) = 3
+++ exited with 0 +++
root@ferrox:~# strace -c -w -o /tmp/c ls / > /dev/null; head -4 /tmp/c
% time     seconds  usecs/call     calls    errors syscall
------ ----------- ----------- --------- --------- ----------------
 67.10    0.007680        7680         1           execve
  9.80    0.001122         561         2           getdents64
root@ferrox:~# unshare -u sh -c 'hostname box; hostname'; hostname
box
ferrox
```

`strace`는 이미지에 넣지 않았어요(1.26 MB). `pkg install strace`로 받아요.

## 48단계에서 한 것

### ptrace와 strace (`kernel/src/ptrace.rs`, `kernel/src/sched_trace.rs`)

- 붙기(`TRACEME`, `ATTACH`, `SEIZE`), 멈추고 움직이기, 시스템 호출마다 멈추기, 한 명령씩, 레지스터와 메모리 보고 고치기, fork·vfork·clone·exec·exit·seccomp 이벤트, `GET_SYSCALL_INFO`까지 있어요. `process_vm_readv`·`process_vm_writev`도 돼요.
- 볼 수 있는 사이인지는 붙을 때 한 번이 아니라 요청마다 다시 물어요. 대상이 그사이 권한을 얻으면 더는 볼 수 없어요. root가 아닌 프로세스가 지켜보는 동안에는 setuid 프로그램이 권한을 얻지 못해요.
- 읽기 전용 코드에 쓰면(중단점) 그 프로세스만의 사본을 만들어 고쳐요. 다른 프로세스와 나눠 쓰는 페이지는 그대로예요.
- strace 6.8을 musl로 정적 빌드했어요(`c/ports/build.sh strace`). 우분투 보관소의 원본 소스예요.

### CPU 예외가 진짜 시그널로 (`kernel/src/trap.rs`)

- 0으로 나누기는 `SIGFPE`, 모르는 명령은 `SIGILL`, 잘못된 주소는 `SIGSEGV`(주소와 까닭 포함), `int3`은 `SIGTRAP`이에요. 전에는 처리 함수를 걸어 두어도 바로 끝났어요. 이제 처리 함수가 불리고, 고치고 돌아올 수도 있어요.
- 처리 함수가 없으면 전처럼 까닭을 적고 끝나요. 셸이 보는 종료 값이 맞아졌어요(0으로 나누기 136, 모르는 명령 132. 전에는 둘 다 139).

### seccomp와 prctl (`kernel/src/seccomp.rs`)

- `seccomp`의 strict와 filter(cBPF)가 돼요. 거르개는 fork·exec를 지나도 그대로이고 떼거나 느슨하게 할 수 없어요. 우리 OS 방식 입구(`int 0x80`)로 돌아가려 하면 `SIGSYS`로 끝나요. 거르개를 걸거나 거르개가 프로세스를 끝내면 커널 기록에 남아요.
- `prctl`이 진짜로 일해요: `no_new_privs`, 이름, 부모가 끝날 때 받을 시그널, `dumpable`, 고아를 맡기(subreaper). 못 하는 것은 오류를 줘요. `capget`·`capset`·`personality`도 있어요. 권한을 일부만 내려놓는 `capset`은 지킬 수 없어서 `EPERM`이에요.

### 타이머, pidfd, clone3 (`kernel/src/ptimer.rs`, `kernel/src/pidfd.rs`)

- `timer_create` 묶음(놓친 횟수, 값 싣기, 스레드 고르기, CPU 시간 시계), `sigqueue`가 값을 싣고, 32번부터의 시그널은 줄을 서요. `setitimer`의 VIRTUAL·PROF도 돼요.
- `pidfd_open`, `pidfd_send_signal`, `pidfd_getfd`, `waitid(P_PIDFD)`, `clone3`가 있어요. `vfork`는 이제 자식이 exec하거나 끝날 때까지 부모가 진짜로 기다려요.

### 확장 속성과 파일 (`kernel/src/xattr.rs`, `kernel/src/fsmisc.rs`)

- 확장 속성 12개 호출이 램디스크와 디스크(MyFS)에서 돼요. 디스크에서는 아이노드의 빈 칸(116~119바이트)에 블록 번호를 적어서 옛 이미지도 그대로 읽혀요.
- 파일 잠금(`flock`, `fcntl`, OFD)이 진짜예요. 서로 기다리면 `EDEADLK`를 줘요. `/proc/locks`에서 볼 수 있어요.
- `sendfile`, `splice`, `tee`, `vmsplice`, `fallocate`(미리 받기), `openat2`(경로 가두기), `fchmodat2`, `mincore`, memfd 봉인, `renameat2`의 맞바꾸기가 돼요.

### 이름 공간과 나머지 (`kernel/src/ns.rs`, `kernel/src/sysmisc.rs`, `kernel/src/mqueue.rs`)

- 호스트 이름(UTS), 마운트, IPC 이름 공간: `unshare`, `setns`, `clone(CLONE_NEW…)`, `/proc/<pid>/ns`. root만 만들 수 있어요. 마지막 프로세스가 끝나면 거기서 붙인 디스크를 저장하고 내려요.
- robust futex, `mremap`, 진짜 `madvise(DONTNEED)`, `membarrier`, `kcmp`, `sendmmsg`·`recvmmsg`, `epoll_pwait2`, `sched_setattr`, POSIX 메시지 큐, 끝난 스레드와 자식까지 세는 `getrusage`·`times`·`wait4`.

### 38단계 정책은 그대로 세요

- 정책 안에서는 같은 세션의 프로세스만 지켜볼 수 있고, 들여다보기만 돼요. 남의 메모리나 레지스터를 고치는 일은 막고 기록해요.
- 정책 안에서는 root여도 이름 공간을 새로 만들거나 들어갈 수 없어요. 새로 생긴 파일 호출도 모두 정책의 읽기·쓰기 규칙을 지나요. `mremap`으로 실행 메모리를 늘릴 수도 없어요.

### 비평가와 해커 점검

- 기능마다 따로 만든 뒤, 만들지 않은 쪽이 코드를 비평하고 공격해 봤어요. 정책이나 seccomp를 빠져나가는 길은 찾지 못했어요. 새 호출에 아무 값이나 넣는 시험을 보통 사용자와 root로 몇 분씩 돌렸고, 커널은 멈추지 않았어요.
- 찾아서 고친 것: 남이 끝낸 프로세스의 `fcntl` 잠금이 안 풀리던 것, 되는 척하던 `clone3` 깃발(파일 표·cwd 함께 쓰기는 이제 `EINVAL`), 시스템 호출마다 붙던 필요 없는 비용, exec 뒤에 줄어들던 CPU 시간, 닫아도 남던 `mq_notify`, 스레드마다 따로였던 `alarm`, 그룹 단위 `setpriority`. 모두 시험에 넣었어요.
- 메모리가 모자랄 때, 다른 CPU가 끝난 프로그램의 메모리를 아직 돌려주는 중이면 기다리게 했어요. 기다리지 않으면 상관없는 프로그램을 하나 더 끝낼 수 있어요.
- 전부터 있던 권한 확인과 큰 값 검사도 여러 곳 보강했어요(`c/programs/csecfix.c`).

## 48단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| ptrace, process_vm | `kernel/src/ptrace.rs`, `sched_trace.rs` | `cptrace`, `strace ls` |
| CPU 예외 → 시그널 | `kernel/src/trap.rs` | `ctrap` |
| seccomp, prctl, capget·capset | `kernel/src/seccomp.rs` | `cseccomp` |
| POSIX 타이머, sigqueue | `kernel/src/ptimer.rs`, `signal.rs` | `cposixtimer` |
| pidfd, clone3, vfork | `kernel/src/pidfd.rs` | `cpidfd` |
| 확장 속성 | `kernel/src/xattr.rs`, `diskfs.rs` | `cxattr`, `setfattr` |
| 파일 잠금, sendfile, splice, openat2 | `kernel/src/fsmisc.rs` | `cfsmisc`, `cat /proc/locks` |
| 이름 공간 | `kernel/src/ns.rs`, `vfs.rs` | `cnamespace`, `unshare`, `nsenter` |
| 나머지 호출, 메시지 큐 | `kernel/src/sysmisc.rs`, `mqueue.rs` | `csysmisc` |
| 새 모듈을 잇는 곳 | `kernel/src/compat.rs` | |
| 권한·큰 값 검사 | 여러 파일 | `csecfix` |
| strace 패키지 | `c/ports/build.sh`, `ports/strace` | `pkg install strace` |
| 시험, 시스템 호출 세기 | `tools/stage48/`, `tools/syscall_count.py` | `python3 tools/syscall_count.py` |

## 잰 숫자

QEMU microvm, KVM 없음, 디버그 커널. 같은 작업 컴퓨터에서 41단계(main)와 번갈아 쟀어요.

| | 41단계 | 48단계 |
|---|---|---|
| 답하는 시스템 호출(`tools/syscall_count.py`) | 약 229 | 284 |
| 로그인까지(`boot_time.py microvm -n 5` 중앙값, 두 차례) | 0.407초, 0.404초 | 0.433초, 0.398초 |
| 첫 프로그램을 띄울 때 쓰는 메모리 | 5.6 MiB | 5.6 MiB |
| `getpid` 한 번(세 차례, CPU 2개) | 0.46~0.51 µs | 0.49~0.56 µs |
| `/dev/null`에 1바이트 쓰기 | 1.49~1.98 µs | 1.60~1.68 µs |
| 파이프에 쓰고 읽기 | 7.2~8.9 µs | 9.7~11.5 µs |
| 핵심판 램디스크 | 2.54 MB | 2.54 MB |
| 핵심판 받는 크기(디버그 커널 xz + 램디스크 xz) | 2.18 MB | 2.32 MB |

- 부팅 시간과 메모리는 흔들림 안이에요. 시스템 호출 하나는 조금 느려졌어요. 파이프가 가장 크게 느려졌어요(약 2.5 µs).
- seccomp가 없는 프로그램은 들어올 때 깃발 하나만 더 봐요. 50줄짜리 거르개를 걸면, 늘 허락하는 번호는 표에서 바로 지나가고(명령 702개) 아니면 거르개를 돌려요(1,955개). 거르개가 없으면 580개, 뼈대만 있을 때는 556개였어요.
- strace(1.26 MB)는 두 판 모두에 넣지 않아서 램디스크 크기는 그대로예요. 커널은 45,214줄이에요.

## 시험

| 실행 | 결과 |
|---|---|
| 전체판 PVH, 4 CPU | 437/437 |
| 핵심판 PVH | 41/41 |
| 이 단계의 시험만(`tools/stage48`, 위 437개에 들어 있어요) | 58개 |

- BIOS와 UEFI 전체 시험은 이 브랜치에서 돌리지 않았어요. main에 합칠 때 돌려요.
- 시험 프로그램 9개 가운데 8개는 진짜 리눅스에서도 돌려서 기대값을 맞췄어요: `cptrace`, `ctrap`, `cseccomp`, `cposixtimer`, `cpidfd`, `cfsmisc`, `cnamespace`, `csysmisc`. `cxattr`은 이 컴퓨터의 권한과 tmpfs가 달라서 두 항목이 달랐어요.
- 처음 전체 시험에서는 넷이 실패했어요. 둘은 시험이 디스크 이름을 `/dev/vda`로 못 박은 탓, 하나는 앞 시험이 남긴 프로세스 탓이었어요. 나머지 하나(메모리가 모자랄 때)는 위에 적은 대로 기다리게 했고, 다시 돌린 시험은 통과했어요.

## 아직 안 되는 것

- PID·네트워크·사용자·cgroup 이름 공간은 없어요(`EINVAL`). 그래서 컨테이너 도구는 아직 못 돌아요.
- 프로세스끼리 파일 표나 메모리를 함께 쓰는 `clone`은 없어요(스레드는 돼요). `int 0x80` 호출은 `strace`에 안 보여요.
- `seccomp`의 사용자 알림(NEW_LISTENER), ptrace의 하드웨어 중단점은 없어요.
- `io_uring`, `bpf`, `perf_event_open`, `userfaultfd`, `landlock`, `pivot_root`, PI futex, AIO, keyctl은 없어요(`ENOSYS`).
- `sched_setaffinity`는 여전히 성공이라고 답하지만 CPU를 묶지 않아요(전부터 그랬어요).
- 첫 스레드가 아닌 스레드가 exec하면 스레드 번호가 바뀌지 않아요. `strace`에 새 프로그램이 옛 번호로 보여요.
- 우리 coreutils와 Python은 확장 속성을 끄고 빌드돼 있어서 `cp -a`와 `shutil.copy2`는 속성을 옮기지 않아요.
- 타이머는 커널 틱(10 ms)만큼만 정확해요.
- QEMU TCG는 드문 CPU 예외 몇 가지(#SS, #XM)를 일으키지 않아서 그 길은 시험하지 못했어요.
