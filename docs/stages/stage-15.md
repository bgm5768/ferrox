[← 단계 목록](README.md) · [← 16단계](stage-16.md) · [14단계 →](stage-14.md)

# 15단계: 커널 잠금 쪼개기


14단계에서 CPU 4개를 켰지만, 커널 안은 **큰 커널 잠금(BKL)** 하나로 지켜서 한 번에 CPU 하나만 들어갈 수 있었어요. 그래서 웹 서버처럼 커널을 자주 드나드는 일은 CPU를 늘려도 빨라지지 않았어요. 15단계에서는 자주 드나드는 길(네트워크, 파이프, epoll, poll/select, 타이머, 스케줄러)을 **BKL 밖으로** 꺼내고, 데이터마다 자기 락을 두었어요. 락끼리 잡는 순서를 정해 두고, 그 순서를 어기면 바로 세는 **순서 검사기**와 락 통계를 보는 **`lockstat`** 도 만들었어요. 자세한 규칙은 [docs/LOCKING.md](../LOCKING.md)에 있어요.

```
my_os:/$ cstress quick
cstress: 4 CPU(s) online, 4 workers, 1000 rounds
  [ok] pipe ping-pong in parallel (each pair checks every number)
    0.31 s, 12903 round trips/s
  [ok] pipe bulk transfer in parallel (every byte in order)
  [ok] TCP loopback: one epoll server, 6 clients echoing at once
  [ok] UDP loopback pairs in parallel
  [ok] poll fan-in: 4 writers per reader, nothing lost or reordered
  [ok] everything at once (pipes, bulk, UDP, poll)
  [ok] short system calls from every CPU at once
  [ok] the workers really ran on more than one CPU
    workers ran on 4 CPU(s)
cstress: all 8 checks passed

my_os:/$ lockstat
LOCK          ACQUIRED   CONTENDED  SPINS
BKL               1355        583        221377
scheduler       214636     105059       1229505
net              34085       5734        201300
pipe             50963        226          9421
...
BKL by place  TAKEN      WAITED     SPINS
linux#14           439        254         52750
pagefault          272        129         36298
...
lock order violations 0, wake kicks 2452 (on), TLB shootdowns 1, IPIs 2550
```

![15단계: CPU 4개에서 cstress 8개 검사 통과, lockstat의 락 통계와 순서 위반 0](../../screenshots/16-stage15-lock-split.png)

## 15단계에서 한 것

- **이름과 순위가 있는 락** (`kernel/src/lock.rs`): 락마다 이름과 순위(바깥쪽 10 → 안쪽 90)를 붙였어요. CPU마다 "지금 쥔 락" 목록을 두고, 순위가 더 낮은(바깥쪽) 락을 안쪽 락을 쥔 채로 잡으면 **순서 위반**으로 세요. BKL을 다른 락을 쥔 채로 기다려도 위반이에요. 락마다 잡은 횟수, 기다린 횟수, 기다리며 돈 횟수를 CPU별로 세요.
- **BKL 밖으로 뺀 길**: 타이머·IPI·네트워크 카드 인터럽트, 네트워크 태스크(패킷 처리, TCP 타이머), 그리고 리눅스 시스템 호출 중 read/write/send/recv(파이프, 소켓, 콘솔 쓰기), poll/ppoll/select/pselect6, epoll, 시간, pid, sched_yield, nanosleep 같은 것들이에요. 어떤 호출이 BKL을 쓰는지는 `kernel/src/linux.rs`의 `needs_bkl`에 모여 있어요.
- **깨우기를 놓치지 않기**: 락이 여럿이 되면 "데이터를 확인했는데 없음 → 잠들기" 사이에 다른 CPU가 데이터를 넣고 깨우는 틈이 생겨요. 잠들기 전에 번호표(`POLL_SEQ`)를 찍고, 잠들 때 번호가 바뀌었으면 바로 다시 확인하게 했어요. 파이프, 소켓, epoll, poll/select 모두 같은 방식이에요.
- **스케줄러 락을 쥔 채로 문맥 전환**: 태스크를 바꿀 때 스케줄러 락을 쥔 채 건너가고, 새 태스크가 첫 일로 풀어요(리눅스의 `finish_task_switch`와 같은 방식). 다 끝난 태스크 치우기는 락 밖에서 해요.
- **스케줄러 락 덜 잡기**: 파일 번호로 파일 찾기는 CPU별 "지금 태스크의 파일 표" 사본으로 해서 스케줄러 락이 필요 없어요. 시스템 호출 끝의 시그널 확인은 세대 번호(`ATTN`)가 그대로면 건너뛰어요. 그 덕에 `cstress`에서 스케줄러 락을 잡는 횟수가 1,100만 → 330만 번으로 줄었어요.
- **TLB shootdown 번호표**: CPU마다 부탁받은 번호와 처리한 번호를 따로 세서, 여러 CPU가 동시에 부탁해도 빠지지 않아요.
- **고친 버그**: 같은 프로세스의 스레드 둘이 서로 다른 CPU에서 동시에 치워질 때 주소 공간을 두 번 풀려던 문제(`Arc::into_inner`로 마지막 하나만), 커널 로그가 프로그램 출력 한가운데 끼어드는 문제(콘솔 쓰기는 시리얼 락을 처음부터 끝까지 쥐어요), `pipe2`가 `O_NONBLOCK`을 무시하던 문제.
- **새 시험**: `cstress`(파이프 핑퐁, 파이프 대량 전송, TCP 루프백 + epoll 서버와 클라이언트 6개, UDP, poll 여러 개, 섞어서, 시스템 호출 폭풍, 여러 CPU에서 돌았는지)와 "모든 시험이 끝났을 때 순서 위반 0" 확인.

## 측정한 숫자 (이 컴퓨터의 QEMU, KVM 없이 에뮬레이션, 호스트에서 동시 접속 32개, 8초씩 번갈아 여러 번)

| 일 | 14단계 | 15단계 | 차이 |
|---|---|---|---|
| CPU 4개, epoll 웹 서버(cepoll) | 약 1,110~1,180 요청/초 | 약 1,310~1,380 요청/초 | **+16~18%** |
| CPU 4개, busybox httpd(요청마다 fork) | 약 230~270 요청/초 | 약 320~340 요청/초 | **+16~47%** |
| CPU 1개, epoll 웹 서버 | 약 1,900~2,000 요청/초 | 약 1,580~1,650 요청/초 | **−15~20%** |
| CPU 1개, busybox httpd | 약 580~600 요청/초 | 약 460~530 요청/초 | −10~20% |
| CPU 4개, `pigz -9`, 스레드 1개 → 4개 | 1.20 s → 0.37 s | 1.21 s → 0.42 s | 비슷함 |
| `cstress` 파이프 핑퐁(CPU 4개) | 없음 | 약 10,500~12,900 왕복/초 (처음 만들었을 때 2,180) | |

숫자는 측정마다 10% 넘게 흔들려서, 14단계와 15단계를 번갈아 여러 번 돌려 범위로 적었어요.

**아직 잘 안 되는 것도 솔직하게 적어요.**
- CPU 4개의 웹 서버가 아직 **CPU 1개일 때보다 느려요**(약 1,380 대 1,650). cepoll은 프로세스 하나짜리 서버이고, 스케줄러 락과 네트워크 락이 각각 전체에 하나라서 CPU끼리 그 두 락을 기다려요. QEMU가 CPU 여러 개를 흉내 내는 비용도 있어요.
- CPU 1개만 쓰면 14단계보다 **약 15~20% 느려요**. 시스템 호출 한 번에 잡고 푸는 락이 많아졌기 때문이에요.
- 요청마다 fork하는 서버는 여전히 BKL에 막혀요. `lockstat`을 보면 BKL을 가장 많이 기다리는 곳이 **페이지 폴트**예요.

## 15단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 이름·순위 있는 락, 순서 검사기, 락 통계 | `kernel/src/lock.rs` | `lockstat` |
| BKL을 어디서 잡았는지 세기, BKL 없이 들어가기, 번호표 TLB shootdown | `kernel/src/smp.rs` | `lockstat`의 `BKL by place` |
| 락 쥔 채 문맥 전환, 깨우기 번호표, CPU별 파일 표 사본, 시그널 세대 번호 | `kernel/src/scheduler.rs`, `kernel/src/task.rs`, `kernel/src/signal.rs` | `cstress` |
| 인터럽트 처리에서 BKL 빼기 | `kernel/src/interrupts.rs` | 시험 전체 |
| 리눅스 시스템 호출마다 BKL이 필요한지(`needs_bkl`), `pipe2`의 `O_NONBLOCK` | `kernel/src/linux.rs` | `cstress`, `cepoll` |
| 데이터마다 자기 락 | `pipe.rs`, `socket.rs`, `epoll.rs`, `net/`, `e1000.rs`, `memory.rs`, `kstack.rs`, `allocator.rs`, `vfs.rs`, `fs.rs` | `lockstat` |
| 콘솔 출력이 섞이지 않게 | `kernel/src/console.rs`, `kernel/src/serial.rs` | 시험 전체 |
| `lockstat` 시스템 호출(44번)과 셸 명령 | `kernel/src/syscall.rs`, 셸 | `lockstat`, `lockstat reset` |
| 새 시험 프로그램 `cstress` | `c/programs/cstress.c` (`c/prebuilt/`에도) | `cstress`, `cstress quick` |
| 속도 재기 | `tools/bench.py`, `tools/httpbench.c` | 아래 |
| 잠금 규칙 문서 | `docs/LOCKING.md` (새 파일), `docs/ROADMAP.md` | |

## 15단계 돌려 보기

```
cargo run                              # CPU 4개로 부팅 (MYOS_SMP=1 이면 1개)
my_os:/$ cstress quick                 # 여러 CPU에서 파이프, 소켓, poll, epoll, fork를 한꺼번에
my_os:/$ lockstat                      # 락 통계와 순서 위반 수
my_os:/$ lockstat reset                # 숫자를 0으로
```

내 컴퓨터에서 속도 재기(OS를 켜고, 웹 서버에 부하를 주고, OS 안에서 pigz와 csmp bench까지 돌려요):

```
python3 tools/bench.py --rounds 3 --seconds 8
MYOS_SMP=1 python3 tools/bench.py --rounds 3 --seconds 8 --skip-pigz
```

## 자동 테스트 (122개)

```
python3 tools/run_tests.py bios
python3 tools/run_tests.py uefi
MYOS_SMP=1 python3 tools/run_tests.py bios
```

14단계의 120개에 `cstress`와 "순서 위반 0"이 더해졌어요. `uname`은 이제 `my_os 15.0`이에요. BIOS와 UEFI, CPU 4개와 1개 네 가지 모두 122/122예요.

## 다음에 해 볼 만한 것

- CPU별 실행 대기열(스케줄러 락 나누기)
- 페이지 폴트를 주소 공간마다 mm 락으로 지켜서 BKL 밖으로
- 연결별 네트워크 락
- 그다음 virtio-net/virtio-blk, 큰 저널 파일 시스템 ([docs/ROADMAP.md](../ROADMAP.md))

---

[← 단계 목록](README.md) · [← 16단계](stage-16.md) · [14단계 →](stage-14.md)
