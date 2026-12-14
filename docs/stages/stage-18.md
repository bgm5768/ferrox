[← 단계 목록](README.md) · [17단계 →](stage-17.md)

# 18단계: virtio-net과 패킷 나누기

17단계까지 받은 패킷은 모두 **CPU 0의 net 태스크 하나**가 처리했어요. 네트워크 카드(e1000)는 받기 줄이 하나뿐이고, 인터럽트도 8259 PIC로 CPU 0에만 왔거든요. 그래서 CPU를 4개로 늘려도 epoll 웹 서버는 CPU 1개보다 느렸어요. 18단계에서는 가상 기계용 카드 **virtio-net** 드라이버를 새로 만들었어요. 받기·보내기 대기열을 **여러 쌍** 켜고, 받기 대기열마다 **MSI-X 인터럽트를 서로 다른 CPU로** 보내서, 받은 패킷을 그 CPU가 **인터럽트 안에서 바로** 처리해요. 받기가 나뉘자 다음 병목으로 드러난 **커널 힙 락**은 CPU별 바구니로 풀었어요.

```
my_os:/$ ifconfig                         (호스트에서 tap 대기열 4개로 5초 동안 동시 접속 32개를 건 뒤)
eth0  virtio-net (4 queues)  MAC 52:54:00:12:34:56  link up  MSI-X
      inet 10.18.0.2  mask 255.255.255.0  gateway 10.18.0.1  dns 10.18.0.1
      ...
my_os:/$ lockstat | grep :
nic: virtio-net, interrupts 18732, tx doorbells 47255, tx packets 239215, rx packets 237890
rx by cpu: 58153 58388 60200 61149 (mode 1, queues 4 -> cpu 1 2 3 0)
tcp: syn dropped (accept queue full) 0, retransmits 0
heap: per-cpu cache hits 1372668, misses 6879, cached 275 KiB
```

![18단계: tap 대기열 4개로 부하를 건 뒤 ifconfig와 lockstat. 받은 패킷이 CPU 4개에 고르게 나뉘었어요(rx by cpu)](../../screenshots/19-stage18-virtio-net.png)

## 18단계에서 한 것

- **virtio 공통 계층** (`kernel/src/virtio.rs`): virtio 1.0 "modern" PCI 장치 찾기(능력 목록의 common/notify/ISR/device 설정 칸), 기능 협상, split virtqueue(설명자 표, avail/used 고리), MSI-X 표 프로그래밍. 나중에 virtio-blk도 이 위에 얹을 수 있어요.
- **virtio-net 드라이버** (`kernel/src/virtio_net.rs`): MAC, 링크 상태, 여러 대기열(`VIRTIO_NET_F_MQ`, 제어 대기열로 쌍 수 정하기), EVENT_IDX(알림 줄이기)를 써요. 대기열마다 256칸, 받기 버퍼는 2 KiB씩 미리 넣어 둬요. 보낼 때는 지금 CPU 번호로 보내기 대기열을 골라서 CPU끼리 같은 락을 두고 다투지 않아요(`vnet-tx`, `vnet-rx` 락, 대기열마다 하나).
- **카드 고르기** (`kernel/src/nic.rs`): virtio-net이 있으면 그것을, 없으면 17단계의 e1000을 써요. 실행기(`cargo run`)는 기본으로 virtio-net을 꽂고, `MYOS_NIC=e1000`이면 e1000을 꽂아요.
- **받기 대기열마다 MSI-X 인터럽트** (`kernel/src/interrupts.rs`, `net/mod.rs`): 벡터 `0x60 + q`, 대기열 q는 CPU `(q+1) % CPU 수`로 가요. 인터럽트 처리기가 그 대기열을 비우고, TCP까지 처리하고, 응답을 내보내고, 기다리던 태스크를 깨워요(리눅스의 NAPI와 비슷). 너무 많으면 나머지는 net 태스크에게 넘겨요. CPU가 1개뿐이면 인터럽트는 net 태스크만 깨우고 net 태스크가 모아서 처리해요(그편이 두 배쯤 빨라요). `lockstat rx task`로 예전처럼 net 태스크가 모두 처리하게, `lockstat rxcpu Q CPU`로 대기열의 CPU를 바꿀 수 있어요(실험용).
- **고친 큰 버그 하나**: 부하를 걸면 가끔 네트워크가 영영 멈췄어요. "다음 패킷 오면 알려 줘(used_event 쓰기)"와 "그 사이 새로 온 것 있나(used idx 읽기)" 사이에 러스트의 `fence(SeqCst)`를 뒀는데, 컴파일러가 이 volatile 쓰기와 읽기의 순서를 바꿔서 알림을 놓쳤어요. `asm!("mfence")`로 바꿔서 고쳤어요([docs/LOCKING.md](../LOCKING.md) 8절).
- **e1000에서 찾은 버그 하나**: 대기열을 여러 개로 바꾸면서 "인터럽트 안에서 다 못 비운 줄" 표시(`RX_PENDING`)를 만들었는데, e1000처럼 net 태스크가 늘 받기 링을 보는 경우에는 이 표시를 지우지 않았어요. 한 번 64개 넘게 몰려오면 표시가 남아서 net 태스크가 잠들지 않고 계속 돌았고, CPU 1개에서 웹 서버가 3분의 1 속도로 떨어졌어요(가끔만 생겨서 늦게 찾았어요). 표시를 먼저 지우게 고쳤고, 부하 뒤 net 태스크가 잠드는지 보는 시험을 더했어요.
- **CPU별 힙 바구니** (`kernel/src/allocator.rs`): 2 KiB 이하 할당은 크기 반(16~2048바이트)마다 CPU별 바구니에서 락 없이 나가요. 받기를 CPU 넷이 나눠 하자 커널 힙 락 기다림이 6초에 약 200만 번이었는데, 수백 번으로 줄었어요. CPU 1개에서도 빨라졌어요(빈 조각 목록을 훑지 않아서).
- **웹 서비스는 CPU 수만큼 일꾼** (`rootfs/etc/services`: `cepoll serve 8080 -1`): 17단계에서는 일꾼 4개가 1개보다 느려서 1개로 두었는데, 이제는 4개가 훨씬 빨라요. 첫 일꾼(부모)이 죽으면 다른 일꾼도 따라 끝나요(파이프 HUP). 서비스 관리자가 다시 띄울 때 옛 일꾼이 포트를 붙잡고 있지 않게요. 듣기 대기열도 16 → 128칸.
- **`ifconfig`가 카드 이름과 대기열 수를 보여 줘요**, `lspci`가 virtio-net을 알아봐요. `lockstat`에 `rx by cpu:`(CPU마다 처리한 받은 패킷 수, 대기열 → CPU), `tcp:`(accept 대기열이 꽉 차서 버린 SYN, 재전송 수), `heap:`(바구니 적중) 줄이 생겼어요.
- **tap 네트워크 도우미** (`tools/tapnet.py`, `tools/bench.py --tap N`): 아래 "QEMU 기본 네트워크의 1칸 대기열" 때문에 만들었어요. 리눅스 root에서 tap 장치(대기열 N개)와 작은 DHCP 서버를 띄워, OS를 호스트와 진짜 이더넷처럼 이어요.
- **`httpbench`가 응답 시간 분포**(가운데, 99%, 1초 넘은 연결 수)도 보여 줘요.

## QEMU 기본 네트워크의 1칸 대기열 (찾은 것)

17단계 README에는 "가장 느린 연결이 7초"처럼 가끔 몇 초씩 멈추는 연결이 있었어요. 원인은 OS가 아니라 **QEMU의 사용자 모드 네트워크(slirp)**였어요. slirp가 호스트에 대신 열어 주는 포트(5581 등)는 듣기 대기열이 **1칸**(libslirp의 `listen(s, 1)`)이라서, 동시 접속 32개가 몰리면 호스트 리눅스가 SYN을 버려요(`nstat -az TcpExtListenOverflows`가 늘어요). 클라이언트는 1초, 3초, 7초 뒤에 다시 보내요. 6초 부하에서 연결 1만여 개 중 100~200개가 이렇게 1초 넘게 멈췄고, 32개 자리 중 상당 부분이 그동안 놀았어요. 17단계와 18단계 모두 똑같아요.

그래서 slirp로 잰 숫자는 OS보다 이 1칸이 더 크게 좌우해요. 18단계부터는 **tap**으로도 재요(`sudo python3 tools/bench.py --tap 4`). tap은 리눅스 root가 있어야 해서 자동 테스트의 기본은 여전히 slirp이고, 대기열 여러 개 시험만 root일 때 tap으로 더 해요.

QEMU는 slirp에서 virtio-net 대기열을 1쌍만 줘요. 그래서 대기열 여러 개는 tap에서만 볼 수 있어요.

## 측정한 숫자

모두 같은 날 같은 기계에서 17단계와 18단계를 번갈아 두 번씩 잰 평균이에요(`tools/bench.py`와 같은 `httpbench`, 동시 접속 32개, 8초, 초당 요청 수). QEMU 8.2 TCG(KVM 없음), 호스트 CPU 4개이고 부하를 거는 `httpbench`도 같은 호스트에서 돌아요. 17단계의 tap은 e1000(대기열 1개), 18단계의 tap은 virtio-net(대기열 CPU 수만큼)이에요.

| 무엇을 | 네트워크 | CPU | 17단계 | 18단계 | 변화 |
|---|---|---|---|---|---|
| 웹 서버(epoll, 포트 8080) | tap | 1 | 5,230 | **8,030** | +54% |
| 웹 서버(epoll, 포트 8080) | tap | 4 | 5,350 | **9,230** | +72% |
| 일꾼 CPU 수만큼 cepoll(포트 9000) | tap | 1 | 4,500 | 8,010 | +78% |
| 일꾼 CPU 수만큼 cepoll(포트 9000) | tap | 4 | 5,110 | 9,650 | +89% |
| 웹 서버(5581) | slirp | 1 | 3,710 | 5,200 | +40% |
| 웹 서버(5581) | slirp | 4 | 2,780 | 3,000 | +8% |
| fork 서버 www(busybox httpd) | tap | 1 | 780 | 1,100 | +41% |
| fork 서버 www(busybox httpd) | tap | 4 | 1,060 | 780~1,170 | 흔들림이 커요 |
| 웹 서버, 동시 접속 128개 | tap | 1 | 5,410 | 7,530 | +39% |
| 웹 서버, 동시 접속 128개 | tap | 4 | 4,880 | **10,840** | 2.2배 |

동시 접속 128개에서는 실패한 연결이 조금 있어요(18단계 CPU 4개 0.6%, CPU 1개 3%, 17단계 CPU 1개 2.4%). 호스트가 같은 포트 번호를 빨리 다시 쓸 때 OS 쪽이 아직 TIME_WAIT인 연결로 보는 것으로 보이는데, 끝까지 확인하지는 못했어요. 32개에서는 모두 0이에요.

### CPU 4개가 1개보다 빠른가요? (솔직한 답)

- **tap(대기열 4개)에서는 네, 하지만 조금이에요.** 동시 접속 32개에서 1.15배(9,230 대 8,030), 128개에서 1.44배(10,840 대 7,530)예요. 17단계에서는 CPU 4개가 1개와 비슷하거나 느렸어요.
- **기본 `cargo run`(slirp)에서는 아니에요.** CPU 1개가 5,200, 4개가 3,000이에요. slirp는 대기열 1쌍뿐이라 받기를 CPU 하나가 다 하고, 위에 쓴 호스트 쪽 1칸 대기열 때문에 연결이 자주 1초씩 멈춰요.
- **왜 더 안 빨라지나요**: vhost-net이 없는 QEMU는 tap 대기열 4개를 **QEMU 스레드 하나**가 모두 읽고 써요. 재 보니 CPU 4개 부하 때 가상 CPU 스레드는 각각 절반쯤만 바쁘고, 호스트 CPU 4개를 부하 프로그램과 나눠 써요. 그리고 이번에 **CPU 1개 길도 크게 빨라져서**(아래) 비교 기준이 올라갔어요. 18단계 중간에 CPU 1개를 인터럽트 방식으로 쟀을 때는 4개가 약 1.8배였어요.
- **CPU 1개에서는 받은 패킷을 모아서 처리해요.** 인터럽트 안에서 패킷마다 처리하면 CPU 하나가 인터럽트와 서버를 계속 오가서 오히려 느렸어요(tap 웹 서버 약 4,000). CPU가 하나뿐이면 인터럽트는 net 태스크만 깨우고, net 태스크가 모아서 한 번에 처리해요(약 8,000). CPU가 둘 이상이면 인터럽트 안에서 바로 처리해요. `lockstat rx task|irq`로 바꿔 볼 수 있어요.
- **fork 서버(www)**는 거의 그대로예요. 페이지 폴트가 아직 큰 커널 잠금(BKL) 아래에 있어서, CPU 4개에서는 BKL 기다림이 대부분이고 잴 때마다 숫자가 많이 흔들려요.

## 18단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| virtio 공통 계층(PCI 능력, 기능 협상, virtqueue, MSI-X) | `kernel/src/virtio.rs` (새로) | 부팅 줄 `[virtio-net] ... features` |
| virtio-net 드라이버(여러 대기열, EVENT_IDX) | `kernel/src/virtio_net.rs` (새로) | `ifconfig`, `lspci` |
| 카드 고르기(virtio-net → e1000) | `kernel/src/nic.rs` (새로), `kernel/src/net/mod.rs` | `MYOS_NIC=e1000 cargo run` |
| 받기 대기열마다 MSI-X, 인터럽트 안에서 받기 | `kernel/src/interrupts.rs`, `kernel/src/net/mod.rs`, `kernel/src/scheduler.rs` | `lockstat`의 `rx by cpu:` 줄 |
| 새 락 `vnet-tx`(70), `vnet-rx`(71) | `kernel/src/virtio_net.rs`, `kernel/src/lock.rs` | `lockstat`, 순서 위반 0 |
| CPU별 힙 바구니 | `kernel/src/allocator.rs`, `kernel/src/main.rs` | `lockstat`의 `heap` 줄 두 개 |
| SYN 버림·재전송 세기 | `kernel/src/net/tcp.rs` | `lockstat`의 `tcp:` 줄 |
| `ifconfig` 카드 이름, `lspci` virtio-net, `lockstat rx`/`rxcpu` | `user/src/bin/shell.rs`, `user/src/lib.rs`, `kernel/src/syscall.rs` | |
| 웹 서비스 일꾼 CPU 수만큼, 부모가 죽으면 일꾼도 끝, 대기열 128 | `rootfs/etc/services`, `c/programs/cepoll.c` (`c/prebuilt/`에도) | `svc log web` |
| 실행기의 `MYOS_NIC` | `src/main.rs` | |
| tap 도우미, `bench.py --tap N`, 응답 시간 분포 | `tools/tapnet.py` (새로), `tools/bench.py`, `tools/httpbench.c` | |
| `uname`과 상태 줄 18 | `kernel/src/linux.rs`, `kernel/src/console.rs` | `cinfo`, `busybox uname -a` |
| 문서 | `docs/LOCKING.md`(8·9절 새로), `docs/ROADMAP.md` | |

## 18단계 돌려 보기

```
cargo run                              # CPU 4개, virtio-net(대기열 1쌍, slirp)
MYOS_NIC=e1000 cargo run               # 17단계까지의 e1000 카드
my_os:/$ ifconfig                      # eth0  virtio-net (1 queue) ... MSI-X
my_os:/$ lockstat                      # rx by cpu:, heap:, tcp: 줄
```

대기열 여러 개를 보려면 리눅스에서 root로 tap을 써요.

```
sudo python3 tools/tapnet.py up 4 &                       # tap18, 호스트 10.18.0.1, OS 10.18.0.2
sudo MYOS_NET="$(python3 tools/tapnet.py qemu 4)" cargo run
my_os:/$ ifconfig                                          # virtio-net (4 queues)
(호스트) curl http://10.18.0.2:8080/
```

속도 재기:

```
python3 tools/bench.py --rounds 2 --seconds 8 --skip-pigz            # slirp
sudo python3 tools/bench.py --tap 4 --rounds 2 --seconds 8 --skip-pigz
sudo MYOS_SMP=1 python3 tools/bench.py --tap 1 --rounds 2 --seconds 8 --skip-pigz
```

## 자동 테스트 (137개, root가 아니거나 CPU 1개면 135개)

```
python3 tools/run_tests.py bios
python3 tools/run_tests.py uefi
MYOS_SMP=1 python3 tools/run_tests.py bios
MYOS_SMP=1 python3 tools/run_tests.py uefi
```

17단계의 125개에 10개가 더해졌어요: virtio-net이 MSI-X로 켜짐(부팅 줄), `ifconfig`·`lspci`, 호스트에서 동시 접속 32개 4초(실패 0), 받은 패킷을 대기열 인터럽트의 CPU에서 처리, 힙 바구니 적중, 웹 서비스 일꾼 수, 부하 뒤 락 순서 위반 0, 그리고 `MYOS_NIC=e1000`으로 다시 켜서 DHCP, 동시 접속 32개, 부하 뒤 net 태스크가 잠드는지. root이고 CPU가 2개 이상이면 tap 대기열 4개로 한 번 더 켜서 2개를 더 봐요(대기열 4쌍과 인터럽트 4개, 받은 패킷이 CPU 4개 모두에서 처리됨).

BIOS와 UEFI, CPU 4개(137/137)와 1개(135/135, tap 시험은 건너뜀) 네 가지 모두 통과했고, 락 순서 위반은 0이에요. `uname`은 `my_os 18.0`이에요.

## 지금의 한계 (18단계)

- **slirp에서는 대기열 1쌍뿐이에요.** QEMU 기본 네트워크로 켜면 받기가 CPU 하나(CPU 1)에 몰려요. 대기열 여러 개의 효과는 tap에서만 볼 수 있고, tap은 리눅스 root가 있어야 해요.
- **CPU 4개의 이득이 작아요.** tap에서도 1.15~1.44배예요. QEMU가 tap 대기열을 스레드 하나로 처리하고, 호스트 CPU를 부하 프로그램과 나눠 써서예요. 진짜 하드웨어나 KVM + vhost-net에서 재 봐야 OS의 한계를 알 수 있어요.
- **동시 접속이 아주 많으면(128개) 연결이 가끔 실패해요**(1~3%). 17단계도 그래요. TIME_WAIT 처리 쪽으로 보이지만 아직 확인하지 못했어요.
- **e1000과 다른 장치는 여전히 8259 PIC**예요(IOAPIC 없음). MSI-X는 virtio-net 받기 대기열만 써요. 보내기 완료는 인터럽트 없이 보낼 때 정리해요.
- **흐름 고정(RFS)이 없어요.** 패킷은 카드가 고른 대기열의 CPU에서 처리되고, 그 소켓을 읽는 프로그램은 다른 CPU에 있을 수 있어요.
- **QEMU TCG(KVM 없음)에서만 쟀어요.** 진짜 하드웨어나 KVM, vhost-net에서는 숫자가 많이 다를 거예요.
- **페이지 폴트는 아직 큰 커널 잠금(BKL)** 아래에서 처리해요. fork가 많은 서버(www)는 CPU 4개에서도 거의 빨라지지 않아요.
- 힙 바구니는 2 KiB 이하만이고, 바구니에 남은 조각은 다른 CPU가 못 써요(CPU마다 최대 64개 × 8 크기).

## 다음에 해 볼 만한 것

- **virtio-blk**: 같은 virtio 계층 위에 디스크 드라이버를 얹어서 /disk를 빠르게(지금은 ATA PIO).
- **페이지 폴트를 BKL 밖으로**(mm 락): fork 서버와 pigz가 CPU 수만큼 빨라지게.
- **IOAPIC**: e1000, 키보드, 디스크 인터럽트도 CPU에 나눠 주기.
- **흐름 고정(RFS)과 EPOLLEXCLUSIVE**: 패킷과 그 소켓을 읽는 일꾼을 같은 CPU에, 연결이 몰릴 때 일꾼 하나만 깨우기.
- 자세한 순서는 [docs/ROADMAP.md](../ROADMAP.md)에 있어요.

---

[← 단계 목록](README.md) · [17단계 →](stage-17.md)
