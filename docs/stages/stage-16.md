[← 단계 목록](README.md) · [← 17단계](stage-17.md) · [15단계 →](stage-15.md)

# 16단계: CPU별 실행 대기열


15단계까지는 "다음에 누가 돌까"를 정하는 스케줄러 락이 전체에 하나였어요. CPU 4개가 태스크를 바꿀 때마다, 타이머가 칠 때마다 이 락 하나를 두고 줄을 섰어요. 16단계에서는 **CPU마다 자기 실행 대기열(run queue)** 을 두었어요. 태스크를 바꾸고 시간을 세는 일은 자기 줄 락만 잡고, 깨어난 태스크는 놀고 있는 CPU로 보내거나 깨운 CPU 옆에 두고, 할 일이 없는 CPU는 바쁜 CPU의 줄에서 일을 **훔쳐 와요**. 재다 보니 더 큰 병목 두 개(커널 로그 폭주, 네트워크 카드 레지스터 쓰기)도 보여서 같이 고쳤어요.

```
my_os:/$ csched
csched: 4 CPU(s) online
  (4 busy processes: 0.48 s, one alone: 0.41 s, 3.42x, finished on 3 different CPU(s))
  [ok] busy processes spread over the CPUs (work per second grows with CPUs)
  (8 busy processes for 1.5 s: least 26265, most 30301 rounds)
  [ok] fairness: twice as many busy processes as CPUs all get a fair share
  (2000 pipe round trips in 0.33 s)
  [ok] pipe ping-pong between two processes: 2000 round trips
  [ok] futex wake storm: 8 threads cross a barrier 300 times
  (20 ms sleep with 4 busy processes: at most 0 ms late)
  [ok] a sleeping process wakes on time even when every CPU is busy
  [ok] sched_yield: two yielding threads both make progress
  (12 busy processes killed and reaped in 0.00 s)
  [ok] SIGKILL stops running and waiting busy processes on every CPU
  [ok] 300 short-lived processes: fork, exit and waitpid all match
csched: all 8 checks passed
my_os:/$ lockstat | grep sched
scheduler        60093       6667         81745
sched: steals 4148, pulls 5, wakes same-cpu 4542 moved 7796 still-running 9, kicks 5118
```

![16단계: CPU 4개에서 csched 8개 검사 통과, lockstat의 sched 줄(훔쳐 온 횟수, 깨우기 자리)](../../screenshots/17-stage16-runqueues.png)

## 16단계에서 한 것

- **CPU별 실행 대기열** (`kernel/src/scheduler.rs`): CPU마다 줄(`RQ[cpu]`, 락 순위 51)이 있어요. 그 안에 차례를 기다리는 태스크, 지금 도는 태스크, idle 태스크, 이번 차례에 쓴 틱 수가 있어요. 다음 태스크 고르기와 타이머 틱은 **자기 줄 락만** 잡아요. 스케줄러 락(순위 50)은 이제 잠들기·깨우기·시그널·태스크 목록에만 써요.
- **태스크마다 `on_rq`, `on_cpu`, `cpu`**: "돌 수 있음", "어느 CPU 스택 위에 있음", "어느 CPU 줄"을 따로 적어요. 잠들러 가던 태스크를 다른 CPU가 깨우면 줄에 다시 세우지 않고 그대로 계속 돌게 해요. 다른 CPU가 아직 레지스터를 다 저장하지 않은 태스크를 집어 가지 못하게, 줄 락을 쥔 채 건너가서 새 태스크 쪽이 `on_cpu`를 끄고 나서 풀어요. 규칙은 [docs/LOCKING.md](../LOCKING.md) 5절에 있어요.
- **깨울 CPU 고르기**: 깨운 CPU가 바쁘고 그 줄이 비었으면 깨운 CPU 줄에 세워요(곧 잠드는 경우가 많고, IPI가 필요 없어요). 아니면 놀고 있는 CPU(깨운 CPU, 전에 돌던 CPU, 아무 CPU 순)로 보내고 IPI로 깨워요. 다 바쁘면 줄이 짧은 쪽이에요. 이 "깨운 CPU 옆에 두기" 하나로 CPU 4개 웹 서버가 약 25% 빨라지고 IPI가 3분의 1로 줄었어요. `lockstat place 0|1|2`로 바꿔서 비교해 볼 수 있어요(기본 1).
- **일 훔치기**: 할 일이 없는 CPU는 가장 긴 줄의 끝에서 태스크를 데려와요. 다른 CPU 줄은 `try_lock`으로만 잡아서 서로 기다리다 멈추는 일이 없어요. 놀고 있는 CPU는 타이머 틱마다 남의 줄을 보고, 줄이 2개 이상이면 바쁜 CPU도 데려와요.
- **락 없는 "지금 태스크"**: CPU별 `CURRENT`/`CUR_PTR`로 지금 태스크를 찾아요. pid, 스레드 여부, 조용할 때의 시그널 확인이 락 없이 돼요. 잠 깨우기·alarm처럼 시각이 정해진 일은 가장 이른 시각이 됐을 때만 목록을 돌아요(15단계는 틱마다 돌았어요).
- **커널 로그 줄이기** (`kernel/src/serial.rs`): fork, 종료, TCP 연결처럼 요청마다 찍히는 로그가 같은 곳에서 1초에 10줄을 넘으면 `[klog] (같은 종류 메시지 N줄 생략)`으로 묶어요. QEMU의 시리얼 포트는 글자마다 VM에서 빠져나와서, 부하 시험 중에는 이 로그가 CPU 시간을 가장 많이 먹고 있었어요.
- **네트워크 카드 쓰기 모으기** (`kernel/src/e1000.rs`, `net/mod.rs`): 보낼 패킷마다, 받은 패킷마다 카드 레지스터(TDT/RDT)를 쓰던 것을 모아서 한 번에 써요. 보내기는 net 락을 푼 뒤에 해요.
- **키보드·net 태스크 깨우기 놓침 고치기**: 셸과 net 태스크가 CPU 0이 아닌 곳에서도 돌게 되면서, "인터럽트 끄고 확인 → 잠들기"만으로는 CPU 0에서 오는 깨우기를 놓칠 수 있었어요(부하 시험 뒤 셸이 가끔 대답하지 않았어요). 파이프처럼 `POLL_SEQ` 번호표를 쓰게 했어요.
- **F12로 태스크 목록 찍기**: 멈춘 것처럼 보이면 F12를 누르면 CPU별 줄과 태스크마다 상태를 시리얼에 찍어요(`[dump]` 줄). 위의 고장도 이걸로 찾았어요.
- **새 시험 `csched`** (`c/programs/csched.c`, `c/prebuilt/csched`): 바쁜 프로세스가 CPU에 퍼지는지, 공평한지, 파이프 핑퐁, futex 장벽, 바쁜 와중의 20 ms 잠, sched_yield, SIGKILL 폭풍, fork/exit 300번. `csched bench`도 있어요. 리눅스에서 돌려도 똑같이 나와요.

## 측정한 숫자 (이 컴퓨터의 QEMU, KVM 없이 에뮬레이션, 호스트에서 동시 접속 32개, 8초씩, 15단계와 번갈아 두 번)

| 일 | 15단계 | 16단계 | 차이 |
|---|---|---|---|
| CPU 4개, epoll 웹 서버(cepoll) | 약 1,030~1,170 요청/초 | 약 1,950~2,540 요청/초 | **약 2배** |
| CPU 4개, busybox httpd(요청마다 fork) | 약 270~330 요청/초 | 약 660~880 요청/초 | **약 2.5배** |
| CPU 1개, epoll 웹 서버 | 약 1,770~1,880 요청/초 | 약 2,770~2,980 요청/초 | **약 +55%** |
| CPU 1개, busybox httpd | 약 350~560 요청/초 | 약 580~710 요청/초 | 약 +25~40% |
| CPU 4개, `pigz -9`, 스레드 4개 | 0.38~0.40 s | 0.31~0.34 s | 약 −15% |
| CPU 4개, `csmp bench` | 2.7~3.5배 | 3.7~3.8배 | |

숫자는 측정마다 10~20% 흔들려요. `tools/bench.py --rounds 2 --seconds 8`을 15단계와 16단계에서 번갈아 두 번씩 돌린 범위예요.

**CPU 4개가 CPU 1개보다 빠른가?**
- **요청마다 fork하는 서버(busybox httpd)는 이제 CPU 4개가 더 빨라요**(약 660~880 대 580~710). 15단계에서는 CPU 4개가 1개보다 느렸어요(약 300 대 500).
- **epoll 웹 서버는 아직 CPU 4개가 더 느려요**(약 1,950~2,540 대 2,770~2,980). 15단계의 1,380 대 1,650보다 차이는 줄었지만 뒤집지는 못했어요. cepoll은 프로세스 하나짜리 서버라서 일이 CPU 하나에 몰리고, TCP/IP 스택 전체가 **net 락 하나**로 지켜져서 네트워크 처리끼리 줄을 서요. 네트워크 카드 인터럽트도 CPU 0으로만 와요. CPU 사이를 오가는 IPI와 락이 QEMU(KVM 없음)에서는 특히 비싸기도 해요.
- 솔직하게 적으면, 실행 대기열만 바꿨을 때는 숫자가 거의 그대로였어요(CPU 4개 웹 약 1,040, fork 서버 약 330). 큰 차이는 그 뒤에 찾은 **로그 줄이기**(4개에서 웹 약 1,850, fork 서버 약 740)와 **깨운 CPU 옆에 두기**(웹 약 2,400)에서 났어요. 로그 줄이기와 카드 쓰기 모으기는 CPU 1개도 빠르게 해서, 15단계에서 CPU 1개가 14단계보다 느려졌던 것(−15~20%)도 되찾고 더 빨라졌어요.

## 16단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| CPU별 실행 대기열, 훔치기, 깨울 CPU 고르기, 락 없는 지금 태스크, 시각이 정해진 일 | `kernel/src/scheduler.rs`, `kernel/src/task.rs` | `csched`, `lockstat`의 `sched:` 줄 |
| 실행 대기열 락 순위(51) | `kernel/src/lock.rs` | `lockstat`의 `runqueue` 줄, 순서 위반 0 |
| `lockstat place N`, `lockstat reset`이 스케줄러 통계도 비우기 | `kernel/src/syscall.rs`, 셸 | `lockstat place 0` |
| 로그 줄이기(`serial_println_limited!`) | `kernel/src/serial.rs`, `net/tcp.rs`, `process.rs` | 부하 중 시리얼의 `[klog]` 줄 |
| 네트워크 카드 쓰기 모으기 | `kernel/src/e1000.rs`, `kernel/src/net/mod.rs` | `tools/bench.py` |
| 키보드·net 태스크 깨우기 번호표, F12 덤프 | `kernel/src/scheduler.rs`, `kernel/src/interrupts.rs` | F12 |
| 새 시험 프로그램 `csched` | `c/programs/csched.c` (`c/prebuilt/`에도) | `csched`, `csched bench` |
| `uname`과 상태 줄 16 | `kernel/src/linux.rs`, `kernel/src/console.rs` | `cinfo`, `busybox uname -a` |
| 잠금 규칙 문서 | `docs/LOCKING.md`, `docs/ROADMAP.md` | |

## 16단계 돌려 보기

```
cargo run                              # CPU 4개로 부팅 (MYOS_SMP=1 이면 1개)
my_os:/$ csched                        # 새 스케줄러 시험 8개
my_os:/$ csched bench                  # 바쁜 프로세스가 CPU 수만큼 빨라지나, 파이프 왕복, sched_yield
my_os:/$ lockstat                      # 락 통계, 끝에 sched: 줄과 CPU별 전환 수
my_os:/$ lockstat place 0              # "깨운 CPU 옆에 두기"를 끄고 비교 (place 1이 기본)
```

속도 재기는 15단계와 같아요.

```
python3 tools/bench.py --rounds 2 --seconds 8
MYOS_SMP=1 python3 tools/bench.py --rounds 2 --seconds 8 --skip-pigz
```

## 자동 테스트 (124개)

```
python3 tools/run_tests.py bios
python3 tools/run_tests.py uefi
MYOS_SMP=1 python3 tools/run_tests.py bios
MYOS_SMP=1 python3 tools/run_tests.py uefi
```

15단계의 122개에 `csched`와 "놀던 CPU가 일을 훔쳐 왔나(CPU 1개면 한 번도 안 훔쳤나)"가 더해졌어요. `uname`은 이제 `my_os 16.0`이에요. BIOS와 UEFI, CPU 4개와 1개 네 가지 모두 124/124예요.

## 지금의 한계 (16단계)

- epoll 웹 서버는 CPU 4개가 아직 1개보다 느려요(위 참고).
- fork 뒤 `MAP_SHARED` 익명 메모리를 부모와 자식이 나눠 쓰지 못해요(각자 사본이 돼요). `csched`는 그래서 파이프로 주고받아요.
- 페이지 폴트, fork/exec/exit, 파일 시스템은 아직 BKL 아래예요. `lockstat`의 `BKL by place`에서 가장 많이 기다리는 곳이 페이지 폴트예요.
- 장치 인터럽트는 모두 CPU 0으로 와요(8259 PIC).

## 다음에 해 볼 만한 것

- **연결별 네트워크 락**: net 락 하나를 연결마다 나눠서 epoll 웹 서버도 CPU 4개가 앞서게
- **페이지 폴트를 BKL 밖으로**(주소 공간마다 mm 락): fork 서버와 프로그램 시작
- **IOAPIC**: 네트워크 카드 인터럽트를 여러 CPU로
- fork 뒤 `MAP_SHARED` 나눠 쓰기
- 그다음 virtio-net/virtio-blk, 큰 저널 파일 시스템 ([docs/ROADMAP.md](../ROADMAP.md))

---

[← 단계 목록](README.md) · [← 17단계](stage-17.md) · [15단계 →](stage-15.md)
