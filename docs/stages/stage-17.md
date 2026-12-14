[← 단계 목록](README.md) · [← 18단계](stage-18.md) · [16단계 →](stage-16.md)

# 17단계: 연결별 네트워크 락

16단계까지 TCP/IP 스택 전체는 **net 락 하나**로 지켜졌어요. 받은 패킷 하나를 처리하는 동안 다른 CPU의 `send`, `recv`, `accept`, `poll`이 모두 그 락 앞에서 기다렸고, 패킷이 올 때마다 네트워크를 기다리는 태스크를 **모두** 깨웠어요. 17단계에서는 **TCP 연결마다 락**을 두고, 연결 표를 64칸 해시로, 듣는 소켓마다 받기 대기열을, 네트워크 카드의 보내기와 받기를 따로 잠그게 나눴어요. 깨우기도 **그 소켓을 기다리는 태스크만** 깨워요.

```
my_os:/$ cconn
cconn: 4 CPU(s) online
  [ok] listening on 127.0.0.1:7101
cconn: 200 connections x 3000 bytes echoed in 0.14 s by 4 epoll workers (4 took some), 8 clients
  [ok] 8 clients x 25 connections, every byte came back in order (200 good, 0 bad)
  [ok] every connection was accepted exactly once by one of the workers
  [ok] the shared listening socket handed connections to more than one worker
  [ok] servers ran on 4 CPU(s), clients on 4 CPU(s)
  [ok] four threads asleep in accept() on one socket: four connections, each answered once
  [ok] poll on a quiet socket times out while other connections are busy
  [ok] and wakes right away when its own data arrives
cconn: all 8 checks passed
my_os:/$ lockstat | grep tcp
tcp-listen         837          9          1134
tcp-hash          7223          0             0
tcp-conn         11010         76          2734
```

![17단계: CPU 4개에서 cconn 8개 검사 통과, lockstat의 TCP 락 줄(연결 락은 1만 번 넘게 잡혀도 기다림 76번)](../../screenshots/18-stage17-netlocks.png)

## 17단계에서 한 것

- **연결마다 락** (`kernel/src/net/tcp.rs`, 락 `tcp-conn` 34): 연결 하나(`ConnCell`) 안에 자기 락이 있어요. 소켓은 연결을 `Arc`로 쥐고, `send`/`recv`/`poll`은 그 연결 락만 잡아요. 주소·포트 4개와 번호는 처음 정해지면 바뀌지 않아서 락 밖에 있어요.
- **연결 표 64칸** (`tcp-hash` 32): 받은 세그먼트는 주소·포트로 칸을 골라 칸 락을 잠깐 잡고 연결을 찾은 뒤, 칸 락을 놓고 연결 락을 잡아요. 두 락을 함께 쥐는 일이 없어요.
- **듣는 소켓과 accept 대기열** (`tcp-listen` 31, `accept-queue` 35): 악수가 끝난 연결은 그 듣는 소켓의 대기열에 들어가고, `accept`는 대기열 락만 잡아요.
- **ARP, 루프백, 카드 보내기·받기 따로** (`arp` 36, `loopback` 38, `nic-tx` 70, `nic-rx` 71). 남은 `net` 락(30)은 UDP, ICMP, DHCP, 포트 고르기만 지켜요. MAC·IP 같은 설정과 통계는 원자 변수라 락 없이 읽어요.
- **카드 알리기(TDT 쓰기)는 락 밖에서 한 CPU만** (`kernel/src/e1000.rs`): 프레임을 링에 넣는 것만 `nic-tx` 락 안에서 하고, VM을 빠져나가는 비싼 레지스터 쓰기는 락 없이 해요. 다른 CPU가 쓰는 중이면 기다리지 않고 지나가요.
- **필요한 태스크만 깨우기** (`net::key_bit`, `Task.net_mask`, `scheduler::wake_net_waiters(mask)`): 연결과 듣는 소켓 번호마다 비트 하나를 정해서, net 태스크는 일이 생긴 소켓의 비트만 모아 깨워요. 잠드는 쪽은 자기가 기다리는 비트(`recv`면 그 연결, `accept`면 그 듣는 소켓, `poll`/`select`/`epoll`이면 지켜보는 소켓 전부)를 적어 둬요. 16단계의 번호표(`POLL_SEQ`) 규칙은 그대로라서 깨우기를 놓치지 않아요.
- **net 태스크가 꼭 필요할 때만 깨어나기**: 재전송·연결 정리 시각을 정확히 계산해서 그때까지만 자요. 처음에는 "정리할 연결이 하나라도 있으면 매 틱"이었는데, 그것 때문에 `csched`의 공평함 시험이 가끔 실패했어요.
- **`cepoll serve PORT N`**: epoll 일꾼 N개가 듣는 소켓 하나를 나눠 써요(`-1`이면 CPU 수만큼). 기본 웹 서비스는 일꾼 1개 그대로예요(아래 참고).
- **`lockstat`의 `nic:` 줄**: 인터럽트, 카드 알리기, 보낸·받은 패킷 수(`lockstat reset` 뒤로). 새 락 7개도 표에 나와요.
- **새 시험 `cconn`** (`c/programs/cconn.c`, `c/prebuilt/cconn`): 스레드 8개가 루프백으로 연결 200개를 열고 3000바이트씩 주고받아요. 받는 쪽은 epoll 일꾼 여럿이 듣는 소켓 하나를 나눠 써요. 모든 연결이 한 번씩만 받아졌는지, 일꾼 여럿이 나눠 받았는지, 여러 CPU에서 돌았는지, 스레드 4개가 `accept()`에서 함께 기다리는지, 다른 연결이 바쁠 때 조용한 소켓의 `poll`이 엉뚱하게 깨지 않고 제 시간에 끝나는지 봐요. 리눅스에서 돌려도 8/8이에요.

## 측정한 숫자 (이 컴퓨터의 QEMU, KVM 없이 에뮬레이션, 호스트에서 동시 접속 32개, 8초씩, 16단계와 번갈아 여러 번)

| 일 | 16단계 | 17단계 | 차이 |
|---|---|---|---|
| CPU 4개, epoll 웹 서버(cepoll) | 약 2,350~3,390 요청/초 (가운데 약 3,070) | 약 3,140~3,670 요청/초 (가운데 약 3,420) | **약 +10%** |
| CPU 4개, busybox httpd(요청마다 fork) | 약 890~1,100 요청/초 | 약 980~1,100 요청/초 | 비슷(약 +5%) |
| CPU 1개, epoll 웹 서버 | 약 3,750~3,980 요청/초 | 약 3,400~4,540 요청/초 | 비슷 |
| CPU 1개, busybox httpd | 약 780~940 요청/초 | 약 850~930 요청/초 | 비슷 |
| CPU 4개 웹 부하 중 `net` 락을 기다린 횟수 | 약 25만 번 | 0번 (`tcp-conn`은 약 1%) | |

숫자는 측정마다 10~20% 흔들려요. `tools/bench.py --rounds 1 --seconds 8 --skip-pigz`를 16단계와 17단계에서 번갈아 돌린 범위예요. 16단계 README의 숫자와 다른 것은 이 컴퓨터가 그때와 다른 기계라서예요(같은 날 같은 기계에서 잰 16단계 숫자를 다시 적었어요).

**CPU 4개 epoll 웹 서버가 CPU 1개를 앞섰나? 아니요, 아직이에요.**
- CPU 4개 약 3,140~3,670, CPU 1개 약 3,400~4,540으로 여전히 약 15% 느려요. 16단계(이 기계에서 약 3,070 대 3,870, 약 −20%)보다 차이가 조금 줄었을 뿐이에요.
- **락은 더 이상 병목이 아니에요.** `net` 락 기다림이 0이 되었고, 부하 중에도 손님 OS의 CPU가 60% 가까이 놀아요. 호스트의 QEMU 스레드도 어느 하나 꽉 차지 않았어요.
- 남은 비용은 **QEMU 밖으로 빠져나가는 일**이에요. 요청 하나에 CPU 4개는 카드 알리기 약 2.5번, 인터럽트 약 1.4번, CPU 사이 호출(IPI) 약 1.8번, CPU 1개는 카드 알리기 약 1.5번, 인터럽트 1.4번, IPI 0번이었어요. KVM 없는 QEMU는 이런 일을 전역 락 아래에서 하나씩 처리하는 것으로 보여요(직접 잰 것은 아니고 위 숫자로 미루어 본 거예요). 연결 하나만 열고 재면 요청 하나에 CPU 4개 0.68 ms, CPU 1개 0.5 ms예요.
- 받은 패킷은 여전히 **CPU 0의 net 태스크 하나**가 모두 처리하고, 카드 인터럽트도 CPU 0으로만 와요. 서버가 다른 CPU에 있으면 패킷마다 CPU를 건너가야 해요.
- **일꾼을 4개로 늘리면 더 느려요**(약 2,270~2,580). 새 연결마다 듣는 소켓을 기다리는 일꾼 넷이 모두 깨어나서(리눅스의 EPOLLEXCLUSIVE가 없어요) IPI가 늘어요. 그래서 기본 웹 서비스는 일꾼 1개로 두었어요.
- 솔직하게 적으면, 중간에 "보낼 패킷을 바로 카드에 알리지 않고 그 CPU가 잠들 때까지 모으기"를 해 봤는데 카드 알리기 횟수는 줄었지만, 서버가 쉬지 않고 바쁠 때 응답이 다음 틱까지 늦어져서 16단계보다 느려졌어요(CPU 4개 약 −20%, 1개 약 −10%). 그래서 되돌렸어요. 받은 패킷을 잠깐 기다렸다 모아 처리하기(busy poll), 깨울 CPU 고르기 바꾸기도 해 봤지만 나아지지 않아서 넣지 않았어요.

## 17단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 연결마다 락, 연결 해시 표, 듣는 소켓과 accept 대기열 | `kernel/src/net/tcp.rs` | `cconn`, `lockstat`의 `tcp-conn`, `tcp-hash` 줄 |
| 새 락 순위 7개(31, 32, 34, 35, 36, 38, 71) | `kernel/src/lock.rs` | `lockstat`, 순서 위반 0 |
| ARP·루프백 따로, 설정·통계는 원자 변수 | `kernel/src/net/mod.rs`, `net/arp.rs`, `net/udp.rs`, `net/icmp.rs`, `net/dhcp.rs` | |
| 카드 보내기·받기 락 나누기, 락 없는 카드 알리기, 통계 | `kernel/src/e1000.rs` | `lockstat`의 `nic:` 줄 |
| 그 소켓을 기다리는 태스크만 깨우기 | `kernel/src/scheduler.rs`, `task.rs`, `socket.rs`, `linux.rs`, `epoll.rs`, `syscall.rs` | `cconn`의 "no stray wakeups" 검사 |
| net 태스크의 정확한 잠 | `kernel/src/net/tcp.rs`, `net/mod.rs` | `csched` 공평함 시험 |
| `cepoll serve PORT N` (일꾼 여럿) | `c/programs/cepoll.c` (`c/prebuilt/`에도) | `cepoll serve 9000 4` |
| 새 시험 프로그램 `cconn` | `c/programs/cconn.c` (`c/prebuilt/`에도) | `cconn`, `cconn quick` |
| `uname`과 상태 줄 17 | `kernel/src/linux.rs`, `kernel/src/console.rs` | `cinfo`, `busybox uname -a` |
| 잠금 규칙 문서 | `docs/LOCKING.md`(7절 새로), `docs/ROADMAP.md` | |

## 17단계 돌려 보기

```
cargo run                              # CPU 4개로 부팅 (MYOS_SMP=1 이면 1개)
my_os:/$ cconn                         # 연결별 락 시험 8개
my_os:/$ lockstat                      # 새 네트워크 락 줄과 nic: 줄
my_os:/$ cepoll serve 9000 4 &         # epoll 일꾼 4개가 포트 9000을 나눠 써요
```

속도 재기는 16단계와 같아요.

```
python3 tools/bench.py --rounds 2 --seconds 8
MYOS_SMP=1 python3 tools/bench.py --rounds 2 --seconds 8 --skip-pigz
```

## 자동 테스트 (125개)

```
python3 tools/run_tests.py bios
python3 tools/run_tests.py uefi
MYOS_SMP=1 python3 tools/run_tests.py bios
MYOS_SMP=1 python3 tools/run_tests.py uefi
```

16단계의 124개에 `cconn`이 더해졌어요. `uname`은 이제 `my_os 17.0`이에요. BIOS와 UEFI, CPU 4개와 1개 네 가지 모두 125/125이고, 락 순서 위반은 0이에요.

## 지금의 한계 (17단계)

- epoll 웹 서버는 CPU 4개가 아직 1개보다 느려요(위 참고).
- 받은 패킷은 CPU 0의 net 태스크 하나가 처리하고, 장치 인터럽트도 모두 CPU 0으로 와요(8259 PIC, e1000 받기 큐 하나).
- 새 연결은 그 듣는 소켓을 기다리는 일꾼을 모두 깨워요(EPOLLEXCLUSIVE 없음).
- 스레드가 여럿인 프로세스는 시스템 호출마다 BKL을 잡아요(`cconn`에서 BKL을 가장 많이 기다리는 곳이 `read`/`write`).
- 페이지 폴트, fork/exec/exit, 파일 시스템은 아직 BKL 아래예요.

## 다음에 해 볼 만한 것

- **virtio-net 여러 줄(multiqueue) + MSI/IOAPIC**: 받은 패킷과 인터럽트를 CPU마다 나눠요. epoll 웹 서버가 CPU 4개에서 앞서려면 이게 먼저예요.
- **새 연결은 일꾼 하나만 깨우기**(EPOLLEXCLUSIVE 같은 것)
- **페이지 폴트를 BKL 밖으로**(주소 공간마다 mm 락): fork 서버와 프로그램 시작
- 스레드가 여럿인 프로세스의 read/write를 BKL 밖으로, CPU별 힙 캐시
- 그다음 큰 저널 파일 시스템 ([docs/ROADMAP.md](../ROADMAP.md))

---

[← 단계 목록](README.md) · [← 18단계](stage-18.md) · [16단계 →](stage-16.md)
