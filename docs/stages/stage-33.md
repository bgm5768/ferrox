[← 단계 목록](README.md) · [32단계 →](stage-32.md)

# 33단계: 메모리가 모자랄 때(OOM)와 자원 한도

[Alpine 대비 점검](../ROADMAP.md)에서 꼭 필요한데 빠진 것 하나가 메모리 부족 처리와 `setrlimit`였어요. 지금까지 메모리가 모자라면 그 순간 페이지를 달라던 프로그램이 `Segmentation fault`로 죽었고, `ulimit -v`, `-f`, `-t` 같은 한도는 받기만 하고 지키지 않았어요. 에이전트가 메모리를 너무 많이 쓰거나 끝나지 않는 명령을 돌려도 VM 전체가 흔들리지 않게, 이제 커널이 리눅스처럼 가장 많이 쓰는 프로세스를 골라 끝내고 자원 한도를 지켜요.

```
root@ferrox:~# python3 -c 'b = bytearray(400*1024*1024)'
Killed
root@ferrox:~# dmesg | tail -1
[ ... ] [kernel] Out of memory: Killed process 38 (python3) total-vm:686388kB, anon-rss:265416kB, file-rss:0kB, shmem-rss:0kB, UID:0 oom_score_adj:0
root@ferrox:~# (ulimit -v 60000; python3 -c 'b = bytearray(100*1024*1024)')
...
MemoryError
```

## 33단계에서 한 것

### 메모리가 모자랄 때(OOM killer)

- 페이지 폴트나 쓸 때 복사(COW)에서 빈 프레임이 없으면 예전에는 그 프로그램에 SIGSEGV를 보냈어요. 이제 `kernel/src/oom.rs`가 리눅스처럼 끝낼 프로세스를 골라요.
  - 점수는 그 프로세스가 쥔 사용자 페이지 수에 `oom_score_adj`(-1000~1000, 전체 메모리의 천분율)를 더한 값이에요. 가장 높은 프로세스에 SIGKILL을 보내요.
  - `oom_score_adj`가 -1000이면 고르지 않아요. 고를 프로세스가 없으면 메모리를 달라던 프로세스를 끝내요.
  - 이미 끝내는 중이거나, 끝났지만 메모리를 아직 돌려주지 않은 프로세스가 있으면 고르지 않고 그 메모리가 돌아오기를 기다렸다가 다시 해 봐요.
- 끝낼 때 리눅스와 같은 모양으로 `dmesg`에 `Out of memory: Killed process N (이름) total-vm:…kB, anon-rss:…kB, …`를 남기고, 30단계 감사 기록에 `"ev":"oom"` 줄(끝낸 프로세스, 그 사용자, 쓰던 메모리)을 적어요.
- `fork`도 페이지 테이블을 만들 프레임이 모자라면 같은 처리를 불러요. 셸이 방금 끝난 프로세스의 메모리가 정리되기 전에 `fork`해도 실패하지 않아요.
- `/proc/<pid>/oom_score`(0~1000)와 `/proc/<pid>/oom_score_adj`(읽기·쓰기)가 생겼어요. 일반 사용자는 자기 프로세스의 값을 올리기만 할 수 있고, 내리는 것은 root만 돼요. `fork`한 자식은 값을 물려받아요.

### 자원 한도(`setrlimit`, `getrlimit`, `prlimit64`)

- 프로세스마다 리눅스와 같은 16개 한도(soft·hard)를 두고 `fork`·스레드가 물려받아요. 기본값은 리눅스와 같이 스택 8 MiB, core 0이고, 열린 파일은 커널 표 크기에 맞춰 64예요.
- `setrlimit`·`getrlimit`·`prlimit64`(다른 프로세스는 root나 같은 사용자만). soft가 hard보다 크면 `EINVAL`, hard를 올리는 것은 root만(`EPERM`). 새 한도를 정할 때마다 감사 기록에 `"ev":"rlimit"` 줄을 적어요.
- 지키는 한도:
  - `RLIMIT_AS`(`ulimit -v`): `mmap`·`brk`로 주소 공간이 넘으면 `ENOMEM`. Python은 `MemoryError`를 내요.
  - `RLIMIT_DATA`: `brk`와 쓰기 가능한 개인 `mmap`.
  - `RLIMIT_NOFILE`(`ulimit -n`): 그 번호 이상의 파일 디스크립터는 `EMFILE`, `dup2`는 `EBADF`.
  - `RLIMIT_FSIZE`(`ulimit -f`): 한도를 넘는 `write`·`pwrite`는 한도까지만 쓰고, 이미 한도면 SIGXFSZ와 `EFBIG`. `truncate`로 키우는 것도 막아요.
  - `RLIMIT_CPU`(`ulimit -t`): 1초마다 프로세스의 CPU 시간을 더해서 soft를 넘으면 SIGXCPU(넘을 때마다 1초에 한 번), hard를 넘으면 SIGKILL.
  - `RLIMIT_NPROC`(`ulimit -u`): root가 아니면 그 사용자의 프로세스 수를 넘는 `fork`가 `EAGAIN`.
- `/proc/<pid>/limits`가 리눅스와 같은 표로 보여 줘요.

### 그 밖에

- `/proc` 파일에 셸 `>`로 쓸 때 열면서 길이를 0으로 자르는 일을 받아 줘요(예전에는 `EPERM`이라 `echo 500 > /proc/self/oom_score_adj`가 안 됐어요).
- `uname -r`은 `33.0-ferrox`, 상태 줄은 `Ferrox stage 33`이에요. `man ferrox`에 MEMORY AND LIMITS 절, `/README.txt`에 33단계 설명을 더했어요.

## 33단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| OOM killer, 점수 | `kernel/src/oom.rs`(새 파일) | `dmesg \| grep 'Out of memory'` |
| 자원 한도 표, `prlimit64`, 파일 크기 한도 | `kernel/src/rlimit.rs`(새 파일), `kernel/src/linux.rs` | `ulimit -a` |
| 페이지 폴트·COW에서 OOM 부르기, 주소 공간 한도 | `kernel/src/vm.rs`, `kernel/src/memory.rs`, `kernel/src/interrupts.rs` | `(ulimit -v 60000; python3 …)` |
| `fork`에서 OOM·프로세스 수 한도, 파일 디스크립터 한도 | `kernel/src/syscall.rs` | `ulimit -n 10` |
| CPU 시간 한도 | `kernel/src/scheduler.rs` | `(ulimit -t 1; python3 -c 'while 1: pass')` |
| `limits`, `oom_score`, `oom_score_adj` | `kernel/src/procfs.rs`, `kernel/src/vfs.rs` | `cat /proc/self/limits` |
| 감사 기록 `oom`, `rlimit` | `kernel/src/audit.rs` | `grep oom /proc/audit` |
| 시험 | `tools/run_tests.py` (`stage33_main`) | `python3 tools/run_tests.py` |

## 잰 숫자

QEMU TCG(KVM 없음), microvm, 메모리 `MemTotal` 473,264 kB(빈 메모리 약 264 MB).

| 명령 | 32단계 | 33단계 |
|---|---|---|
| `python3 -c 'b=bytearray(400*1024*1024)'` | `Segmentation fault`(139) | `Killed`(137), 끝난 뒤 빈 메모리 다시 약 264 MB |
| 180 MB 쥔 프로세스 + 150 MB 새 프로세스 | (재지 않음) | 쥔 쪽이 끝나고 새 프로세스는 끝까지 돌아요 |
| 위에서 쥔 쪽 `oom_score_adj` -1000 | | 새 프로세스가 끝나요(137) |
| `ulimit -v 50000` 뒤 100 MiB 잡기 | 돼요(한도 무시) | `MemoryError` |
| `ulimit -f 1` 뒤 `dd` 10 KiB | 10,240바이트 씀 | 512바이트에서 멈추고 SIGXFSZ(153) |
| `ulimit -n 10` 뒤 파일 열기 | 64개까지 | fd 9까지, 다음은 `EMFILE`(24) |
| `ulimit -S -t 1` / `ulimit -t 1` 뒤 무한 루프 | 끝나지 않음 | SIGXCPU(152) / SIGKILL(137) |

부팅 시간은 같은 작업 컴퓨터에서 32단계 커널과 번갈아 쟀어요(`tools/boot_time.py`).

| | 32단계 | 33단계 |
|---|---|---|
| microvm 로그인까지(5번 평균, 두 차례) | 0.729초, 0.749초 | 0.770초, 0.716초 |
| pvh 로그인까지(3번 평균, 세 차례) | 0.948초, 0.973초, 0.939초 | 0.958초, 1.012초, 0.994초 |
| 메모리 | 193.7 MiB | 193.7 MiB |

microvm은 차이가 재는 흔들림 안이에요. pvh는 33단계가 평균 0.035초 늦게 나왔는데, 흔들림보다 크다고 말하기는 어렵고 원인은 보지 않았어요. 같은 날 앞서 잰 pvh 값은 두 커널 모두 0.97~1.29초로 더 크게 흔들렸어요.

## 시험

시험 10개를 더해서 336개가 됐어요.

- 메모리 전체보다 64 MiB 더 잡으면 그 프로그램만 `Killed`(137)로 끝나고 셸은 살아 있어요. `dmesg`에 리눅스 모양의 `Out of memory` 줄, 감사 기록에 `"ev":"oom"`이 남아요.
- 빈 메모리 55%를 쥔 프로세스가 있을 때 60%를 잡는 프로그램을 돌리면 쥔 쪽이 끝나고 새 프로그램은 끝까지 돌아요. 쥔 쪽의 `oom_score_adj`가 -1000이면 새 프로그램이 끝나요.
- `ulimit -v 60000`: 작은 프로그램은 돌고, 100 MiB는 `MemoryError`, `/proc/self/limits`에 `61440000`.
- `ulimit -n 10`: fd 9까지 열리고 다음은 `EMFILE`.
- `ulimit -f 1`: 512바이트에서 멈추고 153.
- `ulimit -S -t 1`이면 152, `ulimit -t 1`이면 137.
- 일반 사용자: hard 한도를 내릴 수는 있어도 올리지는 못하고(`not allowed to raise maximum limit`), `ulimit -u 1`이면 `fork`가 안 되고, `oom_score_adj`를 내리지 못해요.
- root가 `prlimit64`로 다른 프로세스의 한도를 바꾸면 `/proc/<pid>/limits`에 보이고 감사 기록에 `"ev":"rlimit"`가 남아요.

전체 시험(한 번에 295개를 돌려요): pvh 295/295, bios 295/295, uefi 295/295.

## 아직 안 되는 것

- 스왑이 없어요. 메모리가 모자라면 바로 프로세스를 끝내요.
- 파일 캐시를 비워 메모리를 마련하는 일(회수)이 없어요. 블록 캐시는 힙에 있어서 OOM과 상관없어요.
- 메모리 cgroup이 없어서 프로세스 묶음별 한도는 못 정해요. `RLIMIT_AS`와 `RLIMIT_DATA`는 프로세스마다예요.
- `RLIMIT_STACK`, `RLIMIT_MEMLOCK`, `RLIMIT_MSGQUEUE`, `RLIMIT_NICE`, `RLIMIT_RTPRIO`, `RLIMIT_RSS`, `RLIMIT_LOCKS`, `RLIMIT_SIGPENDING`, `RLIMIT_RTTIME`, `RLIMIT_CORE`는 받고 보여 주기만 해요(core 파일도 없어요).
- 열린 파일은 커널 표가 64칸이라 한도를 64보다 크게 못 해요.
- 커널 힙이 모자라는 경우는 OOM killer가 다루지 않아요.
