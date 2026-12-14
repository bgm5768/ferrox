# Ferrox

Rust로 바닥부터 직접 만든 x86_64 운영체제예요. 부트로더가 커널을 올리는 1단계부터, CPU 4개에서 리눅스용 프로그램(Lua, busybox, pigz)을 고치지 않고 돌리고 virtio-net으로 받은 패킷을 여러 CPU에 나누는 18단계까지 한 단계씩 쌓아 올렸어요.

- **커널:** Rust, BIOS와 UEFI 부팅, SMP(CPU 여러 개)와 CPU별 실행 대기열
- **리눅스 호환:** 리눅스 x86_64 시스템 호출, musl로 정적 링크한 C 프로그램이 그대로 돌아요(시그널, 소켓, 스레드, epoll 포함)
- **네트워크:** e1000 드라이버와 직접 만든 TCP/IP 스택
- **보안:** Ed25519로 서명한 패키지 관리자, W^X, ASLR, SMEP, UMIP
- **테스트:** `tools/run_tests.py` 자동 테스트(BIOS와 UEFI, CPU 4개와 1개)

## 단계별 기록

커밋 하나가 한 단계예요. 표의 커밋을 누르면 그 단계의 전체 코드를 볼 수 있어요(`git checkout 커밋번호`로도 돼요).

| 단계 | 커밋 | 내용 |
|---|---|---|
| 1 | [`070d605`](https://github.com/bgm5768/ferrox/tree/070d605558494e8026294f48614b875746fe04f0) | BIOS 부팅과 VGA 텍스트 출력, 시리얼 로그 |
| 2 | [`ad24319`](https://github.com/bgm5768/ferrox/tree/ad243192b1acb8302afa461e4d3301961add2bc2) | CPU 예외, 타이머·키보드 인터럽트, 페이징과 커널 힙 |
| 3 | [`46e374c`](https://github.com/bgm5768/ferrox/tree/46e374c7aba17f96ce01c13cff709d043c6a2a75) | 멀티태스킹: 태스크 스택, 문맥 전환, 타이머 스케줄러 |
| 4 | [`ec841c9`](https://github.com/bgm5768/ferrox/tree/ec841c9be1a510ac6d7e22cf729fdaf36c3dd932) | 사용자 모드(링 3) 프로그램과 시스템 호출 |
| 5 | [`839c57c`](https://github.com/bgm5768/ferrox/tree/839c57ca58895814082c97db28c5680f254f67b3) | ATA 디스크 드라이버와 재부팅해도 남는 파일 시스템 |
| 6 | [`e762793`](https://github.com/bgm5768/ferrox/tree/e762793de77b2fa6e7921220711d2f86f460ef72) | e1000 네트워크 카드와 직접 만든 TCP/IP 스택 |
| 7 | [`16ab210`](https://github.com/bgm5768/ferrox/tree/16ab210750a3b74ccb72f7e4f8543f0b419cfb4b) | UEFI 부팅과 픽셀 프레임버퍼 콘솔 |
| 8 | [`303f87f`](https://github.com/bgm5768/ferrox/tree/303f87f284436d87c69fa9c924e19728b129ffec) | fork(쓰기 시 복사), exec, waitpid, 파이프와 새 셸 |
| 9 | [`b37b418`](https://github.com/bgm5768/ferrox/tree/b37b418ea939a323bc69e08371bfddbf034b3753) | 패키지 관리자: sbrk와 사용자 힙, .mpk 형식, pkg 명령 |
| 10 | [`cc09763`](https://github.com/bgm5768/ferrox/tree/cc09763394d30778dd6aa032f59514e403d22f7e) | Ed25519 패키지 서명과 키 교체, 롤백 방지 |
| 11 | [`9005af3`](https://github.com/bgm5768/ferrox/tree/9005af3309fccfa972224e652f5e1253163188cd) | 리눅스 x86_64 시스템 호출 호환: musl 정적 C 프로그램과 Lua 5.4 |
| 12 | [`e174eae`](https://github.com/bgm5768/ferrox/tree/e174eae3d2f12f6987f8f91498b54a621194f7f9) | POSIX 시그널과 리눅스 TCP/UDP 소켓, busybox wget/nc/httpd |
| 13 | [`c1382a5`](https://github.com/bgm5768/ferrox/tree/c1382a57e47302894f0c5acf48279a25f080b9d1) | 리눅스 스레드(clone, futex)와 pigz 2.8 |
| 14 | [`11608ce`](https://github.com/bgm5768/ferrox/tree/11608ce52ff121c38f792fd460e8de0c71e6ca95) | SMP, epoll, 서비스 관리자 svd, W^X·ASLR·SMEP·UMIP |
| 15 | [`f45ea6b`](https://github.com/bgm5768/ferrox/tree/f45ea6b2d68c94a5e8460051ba19fb20a4fd06df) | 큰 커널 잠금(BKL) 쪼개기, 락 순서 검사기와 lockstat |
| 16 | [`2d021b3`](https://github.com/bgm5768/ferrox/tree/2d021b37544637f55aabef173c2f6f654246ccb7) | CPU별 실행 대기열과 작업 훔치기 |
| 17 | [`c2ecdf0`](https://github.com/bgm5768/ferrox/tree/c2ecdf0f7ceb4a655740663985f9fa870427162d) | TCP 연결별 네트워크 락과 소켓별 깨우기 |
| 18 | [`c77b666`](https://github.com/bgm5768/ferrox/tree/c77b666b0cb5306f0280e5cfa645bcd036961ad4) | virtio-net과 패킷 분산 |

## 라이선스

Ferrox의 코드는 [MIT 라이선스](LICENSE)예요. 아래에 적은 다른 사람의 코드는 여기에 들어가지 않고, 각자의 라이선스를 그대로 따라요.

## 함께 들어 있는 다른 사람의 코드

고치지 않은 원래 소스나 그 소스로 만든 파일이에요. 각자의 라이선스를 따라요.

- **BusyBox 1.36.1** (`c/busybox/busybox`): GNU GPL 버전 2. 소스 위치와 설정 파일, 만드는 방법은 `c/busybox/`에 있어요.
- **Lua 5.4.6** (`c/lua/`, `c/prebuilt/lua`): MIT 라이선스, Copyright © 1994–2023 Lua.org, PUC-Rio. 전문은 `c/lua/src/lua.h` 끝에 있어요.
- **pigz 2.8과 zlib 1.3.1** (`c/pigz/pigz`): zlib 라이선스. 자세한 내용은 `c/pigz/README.md`에 있어요.
- **글꼴** (`kernel/src/font.rs`): `kernel/src/FONT-LICENSE.txt`를 보세요.

아래부터는 18단계의 설명이에요.

---
# my_os: 직접 만드는 OS 18단계 (virtio-net과 패킷 나누기)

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

![18단계: tap 대기열 4개로 부하를 건 뒤 ifconfig와 lockstat. 받은 패킷이 CPU 4개에 고르게 나뉘었어요(rx by cpu)](screenshots/19-stage18-virtio-net.png)

## 18단계에서 한 것

- **virtio 공통 계층** (`kernel/src/virtio.rs`): virtio 1.0 "modern" PCI 장치 찾기(능력 목록의 common/notify/ISR/device 설정 칸), 기능 협상, split virtqueue(설명자 표, avail/used 고리), MSI-X 표 프로그래밍. 나중에 virtio-blk도 이 위에 얹을 수 있어요.
- **virtio-net 드라이버** (`kernel/src/virtio_net.rs`): MAC, 링크 상태, 여러 대기열(`VIRTIO_NET_F_MQ`, 제어 대기열로 쌍 수 정하기), EVENT_IDX(알림 줄이기)를 써요. 대기열마다 256칸, 받기 버퍼는 2 KiB씩 미리 넣어 둬요. 보낼 때는 지금 CPU 번호로 보내기 대기열을 골라서 CPU끼리 같은 락을 두고 다투지 않아요(`vnet-tx`, `vnet-rx` 락, 대기열마다 하나).
- **카드 고르기** (`kernel/src/nic.rs`): virtio-net이 있으면 그것을, 없으면 17단계의 e1000을 써요. 실행기(`cargo run`)는 기본으로 virtio-net을 꽂고, `MYOS_NIC=e1000`이면 e1000을 꽂아요.
- **받기 대기열마다 MSI-X 인터럽트** (`kernel/src/interrupts.rs`, `net/mod.rs`): 벡터 `0x60 + q`, 대기열 q는 CPU `(q+1) % CPU 수`로 가요. 인터럽트 처리기가 그 대기열을 비우고, TCP까지 처리하고, 응답을 내보내고, 기다리던 태스크를 깨워요(리눅스의 NAPI와 비슷). 너무 많으면 나머지는 net 태스크에게 넘겨요. CPU가 1개뿐이면 인터럽트는 net 태스크만 깨우고 net 태스크가 모아서 처리해요(그편이 두 배쯤 빨라요). `lockstat rx task`로 예전처럼 net 태스크가 모두 처리하게, `lockstat rxcpu Q CPU`로 대기열의 CPU를 바꿀 수 있어요(실험용).
- **고친 큰 버그 하나**: 부하를 걸면 가끔 네트워크가 영영 멈췄어요. "다음 패킷 오면 알려 줘(used_event 쓰기)"와 "그 사이 새로 온 것 있나(used idx 읽기)" 사이에 러스트의 `fence(SeqCst)`를 뒀는데, 컴파일러가 이 volatile 쓰기와 읽기의 순서를 바꿔서 알림을 놓쳤어요. `asm!("mfence")`로 바꿔서 고쳤어요([docs/LOCKING.md](docs/LOCKING.md) 8절).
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
- 자세한 순서는 [docs/ROADMAP.md](docs/ROADMAP.md)에 있어요.

---

# my_os: 직접 만드는 OS 17단계 (연결별 네트워크 락)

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

![17단계: CPU 4개에서 cconn 8개 검사 통과, lockstat의 TCP 락 줄(연결 락은 1만 번 넘게 잡혀도 기다림 76번)](screenshots/18-stage17-netlocks.png)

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
- 그다음 큰 저널 파일 시스템 ([docs/ROADMAP.md](docs/ROADMAP.md))

---

## 16단계: CPU별 실행 대기열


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

![16단계: CPU 4개에서 csched 8개 검사 통과, lockstat의 sched 줄(훔쳐 온 횟수, 깨우기 자리)](screenshots/17-stage16-runqueues.png)

## 16단계에서 한 것

- **CPU별 실행 대기열** (`kernel/src/scheduler.rs`): CPU마다 줄(`RQ[cpu]`, 락 순위 51)이 있어요. 그 안에 차례를 기다리는 태스크, 지금 도는 태스크, idle 태스크, 이번 차례에 쓴 틱 수가 있어요. 다음 태스크 고르기와 타이머 틱은 **자기 줄 락만** 잡아요. 스케줄러 락(순위 50)은 이제 잠들기·깨우기·시그널·태스크 목록에만 써요.
- **태스크마다 `on_rq`, `on_cpu`, `cpu`**: "돌 수 있음", "어느 CPU 스택 위에 있음", "어느 CPU 줄"을 따로 적어요. 잠들러 가던 태스크를 다른 CPU가 깨우면 줄에 다시 세우지 않고 그대로 계속 돌게 해요. 다른 CPU가 아직 레지스터를 다 저장하지 않은 태스크를 집어 가지 못하게, 줄 락을 쥔 채 건너가서 새 태스크 쪽이 `on_cpu`를 끄고 나서 풀어요. 규칙은 [docs/LOCKING.md](docs/LOCKING.md) 5절에 있어요.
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
- 그다음 virtio-net/virtio-blk, 큰 저널 파일 시스템 ([docs/ROADMAP.md](docs/ROADMAP.md))

---

## 15단계: 커널 잠금 쪼개기


14단계에서 CPU 4개를 켰지만, 커널 안은 **큰 커널 잠금(BKL)** 하나로 지켜서 한 번에 CPU 하나만 들어갈 수 있었어요. 그래서 웹 서버처럼 커널을 자주 드나드는 일은 CPU를 늘려도 빨라지지 않았어요. 15단계에서는 자주 드나드는 길(네트워크, 파이프, epoll, poll/select, 타이머, 스케줄러)을 **BKL 밖으로** 꺼내고, 데이터마다 자기 락을 두었어요. 락끼리 잡는 순서를 정해 두고, 그 순서를 어기면 바로 세는 **순서 검사기**와 락 통계를 보는 **`lockstat`** 도 만들었어요. 자세한 규칙은 [docs/LOCKING.md](docs/LOCKING.md)에 있어요.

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

![15단계: CPU 4개에서 cstress 8개 검사 통과, lockstat의 락 통계와 순서 위반 0](screenshots/16-stage15-lock-split.png)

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
- 그다음 virtio-net/virtio-blk, 큰 저널 파일 시스템 ([docs/ROADMAP.md](docs/ROADMAP.md))

---

## 14단계: CPU 여러 개와 실서버 준비


13단계까지는 CPU를 하나만 썼어요. 14단계에서 **CPU 여러 개(SMP)** 를 켜고, 서버로 쓰는 데 필요한 것들을 붙였어요. **epoll**, 서버를 띄우고 죽으면 다시 살리는 **서비스 관리자(svd)**, 서비스마다 쌓이는 **로그**, 그리고 이 프로젝트의 강점인 보안을 키우는 **W^X, ASLR, SMEP, UMIP**예요. 리눅스 수준까지 남은 일과 순서는 [docs/ROADMAP.md](docs/ROADMAP.md)에 정리했어요.

```
[ok] SMP: 4 CPU(s) online (local APIC at 0xfee00000, AP timer 625739 counts per 10 ms tick)
[ok] hardening: NX on, W^X on, SMEP on, UMIP on, ASLR on
[ok] service manager svd started (pid 7); svc shows the services

my_os:/$ svc
NAME       STATE       PID   UPTIME RESTARTS  COMMAND
web        running       9      12s     0  /bin/cepoll serve 8080
www        running      10      12s     0  /bin/busybox httpd -f -p 8081 -h /www

my_os:/$ csmp bench
csmp bench: 4 CPU(s); 1 thread 0.64 s, 4 threads 0.17 s, 3.8x faster

my_os:/$ seq 1 1000000 > /tmp/n.txt
my_os:/$ ctime pigz -9 -p 1 -k -f /tmp/n.txt
real 0.92 s
my_os:/$ ctime pigz -9 -p 4 -k -f /tmp/n.txt
real 0.36 s

my_os:/$ mem
...
cpus          4 online, kernel lock waited 8844 times, 0 TLB shootdowns, 3 IPIs
```

내 컴퓨터에서:

```
$ curl http://127.0.0.1:5581/
hello from my_os epoll server, request 1
$ python3 tools/loadtest.py http://127.0.0.1:5581/ --clients 16 --seconds 10
loadtest: http://127.0.0.1:5581/, 16 clients, 10.9 s: 15012 ok (1380 requests/s), 0 failed, slowest 2.06 s
```

## 14단계에서 한 것

- **CPU 여러 개(SMP)** (`kernel/src/smp.rs`, `kernel/src/apic.rs`): ACPI의 MADT 표에서 CPU 목록을 읽고, 0번 CPU가 INIT·SIPI 신호로 나머지 CPU를 깨워요. 깨어난 CPU는 16비트 → 32비트 → 64비트로 넘어가는 작은 시작 코드(trampoline)를 거쳐 커널로 들어와요. CPU마다 **자기 GDT, TSS, 비상 스택, 로컬 APIC 타이머(100 Hz)** 가 있어요. 기본은 CPU 4개(`MYOS_SMP=1`이면 하나)예요.
- **스케줄러가 CPU마다** (`kernel/src/scheduler.rs`): CPU마다 지금 도는 태스크와 쉬는(idle) 태스크가 따로 있고, 한 줄(Ready 목록)에서 일을 가져가요. 새 스레드나 fork한 자식이 생기면 놀고 있는 CPU를 **IPI**(CPU끼리 보내는 인터럽트)로 깨워 바로 데려가게 해요. 다른 CPU에서 도는 스레드를 죽이거나 시그널을 보낼 때도 IPI로 알려요.
- **잠금**: 커널 안은 **큰 커널 잠금(BKL)** 하나로 지켜요(리눅스 2.0이 처음 SMP를 넣을 때와 같은 방식). 사용자 코드는 CPU 여러 개에서 **진짜로 동시에** 돌고, 커널에 들어올 때(시스템 호출, 인터럽트, 예외)만 잠금을 잡아요. 같은 CPU가 여러 겹 잡을 수 있고, 태스크를 바꿀 때는 쥔 채로 넘겨요.
- **TLB 맞추기(shootdown)**: 한 CPU가 페이지 매핑을 지우거나 바꾸면(munmap, mprotect, copy-on-write, fork), 같은 주소 공간을 쓰는 다른 CPU에게 IPI로 "그 주소 기억을 지워"라고 하고 끝날 때까지 기다려요. 끝난 태스크의 커널 스택은 리눅스의 vmalloc처럼 모아서 한 번에 비워요.
- **epoll** (`kernel/src/epoll.rs`): `epoll_create1`, `epoll_ctl`(ADD/MOD/DEL), `epoll_wait`, `epoll_pwait`. 수준 트리거, `EPOLLET`, `EPOLLONESHOT`, `EPOLLHUP`/`EPOLLRDHUP`, 닫힌 파일은 저절로 빠지기, epoll 안의 epoll, 시그널이 오면 `EINTR`. 파이프, TCP/UDP 소켓, 키보드에 쓸 수 있어요.
- **서비스 관리자** (`c/programs/svd.c`, `svc.c`, `rootfs/etc/services`): 부팅이 끝나면 커널이 `/bin/svd`를 띄워요. svd는 `/etc/services`와 `/disk/etc/services`(재부팅해도 남는 내 서비스)에 적힌 서버를 띄우고, 끝나면 1초, 2초, 4초 … 최대 30초 뒤에 다시 띄워요(10초 넘게 잘 돌았으면 다시 1초부터). 서비스의 출력은 `/var/log/이름.log`에 쌓이고 64 KiB가 넘으면 `.1`로 돌려요. svd는 epoll 하나로 조종 소켓(UDP 127.0.0.1:7999)을 지켜봐요.
- **보안 하드닝** (`kernel/src/security.rs`):
  - **W^X**: `mmap`/`mprotect`가 쓰기와 실행을 한꺼번에 달라고 하면 `EACCES`로 거절해요. 쓰기와 실행이 함께 켜진 구역이 있는 프로그램 파일은 실행하지 않아요. 리눅스는 기본으로 허락하고 SELinux나 PaX를 켜야 이렇게 막아요. "먼저 쓰고, 그다음 읽기+실행으로 바꾸기"(JIT가 하는 방식)는 돼요.
  - **ASLR**: 프로그램마다 스택 꼭대기(0~1 MiB), brk 힙 시작(0~32 MiB), mmap 시작(0~64 GiB)을 무작위로 정해요.
  - **SMEP**: 커널이 사용자 페이지의 코드를 실행하면 CPU가 막아요(커널 버그로 사용자 코드에 뛰어드는 공격).
  - **UMIP**: 사용자 프로그램이 `sgdt`/`sidt`로 커널 주소를 엿보면 SIGSEGV예요.
  - NX(데이터 페이지 실행 금지)는 4단계부터 있었어요.
- **작은 것들**: `sched_getaffinity`가 켜진 CPU 수를 알려 줘요(pigz가 스레드 수를 정할 때 써요). `getcpu`(`sched_getcpu`). `mem`에 CPU 줄(잠금을 기다린 횟수, TLB shootdown, IPI). 걸린 시간을 재는 `ctime`. QEMU는 `-smp 4 -cpu qemu64,+smep,+umip`로 띄워요(`MYOS_SMP`, `MYOS_CPU`로 바꿀 수 있어요).

## 측정한 숫자 (이 컴퓨터의 QEMU, KVM 없이 에뮬레이션)

| 일 | CPU 1개 | CPU 4개 |
|---|---|---|
| `csmp bench` (순수 계산, 스레드 4개) | 기준 | **3.4~3.8배 빠름** |
| `pigz -9`로 6.9 MB 압축 (스레드 4개) | 0.82~0.92 s | **0.29~0.36 s (2.6~2.8배)** |
| epoll 웹 서버, 호스트에서 동시 16개 | 약 1,900 요청/초 | 약 1,400~1,600 요청/초 |
| busybox httpd(요청마다 fork), 동시 16개 | 약 440 요청/초 | 약 190 요청/초 |

계산이 많은 일은 CPU 수만큼 가까이 빨라져요. 커널을 자주 드나드는 일(네트워크 서버)은 커널 잠금이 하나라서 CPU가 늘어도 빨라지지 않고 조금 느려요. 처음에는 CPU 1개의 절반도 안 됐는데, 잠금을 기다리게 만드는 쓸데없는 IPI와 TLB 비우기를 줄여서 여기까지 왔어요. 다음은 잠금을 쪼개는 일이에요(로드맵 0번).

## 14단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| CPU 깨우기, 큰 커널 잠금, TLB shootdown, IPI | `kernel/src/smp.rs` (새 파일) | `csmp` |
| 로컬 APIC, 타이머 맞추기, MADT 읽기 | `kernel/src/apic.rs` (새 파일) | 부팅 메시지 `SMP: 4 CPU(s) online` |
| CPU별 GDT·TSS·비상 스택, `swapgs`로 CPU별 데이터 | `kernel/src/gdt.rs`, `kernel/src/linux.rs` | 시험 전체 |
| CPU별 스케줄링, idle CPU 깨우기 | `kernel/src/scheduler.rs`, `kernel/src/task.rs` | `csmp`, `pigz` |
| 인터럽트마다 잠금, IPI 처리 함수, 늦은 TLB 확인 | `kernel/src/interrupts.rs`, `kernel/src/memory.rs` | `csmp` |
| 커널 스택 모아서 비우기 | `kernel/src/kstack.rs` | `mem`의 TLB shootdown 수 |
| epoll | `kernel/src/epoll.rs` (새 파일) | `cepoll` |
| W^X, ASLR, SMEP, UMIP | `kernel/src/security.rs` (새 파일), `vm.rs`, `process.rs` | `csecure` |
| 부팅 때 svd 띄우기 | `kernel/src/main.rs` | `svc` |
| 새 C 프로그램 `csmp`, `cepoll`, `csecure`, `svd`, `svc`, `ctime` | `c/programs/` (`c/prebuilt/`에도) | 아래 |
| 서비스 목록, 로그 폴더 | `rootfs/etc/services`, `rootfs/var/log/` | `svc`, `svc log web` |
| QEMU: CPU 4개, SMEP/UMIP, 포트 5581·5582 | `src/main.rs` | `cargo run` |
| 호스트 부하 시험 도구 | `tools/loadtest.py` (새 파일) | 아래 |
| 로드맵 | `docs/ROADMAP.md` (새 파일) | |

## 새 프로그램

| 명령 | 하는 일 |
|---|---|
| `csmp` | SMP 시험 10개: 여러 CPU에 퍼지는지, 원자 연산·뮤텍스, 다른 CPU의 TLB, mprotect, 동시 mmap·fork, 파이프 왕복 |
| `csmp bench` | 같은 계산을 스레드 1개와 CPU 수만큼으로 해서 몇 배 빠른지 |
| `cepoll` | epoll 시험 33개 |
| `cepoll serve PORT` | epoll 하나로 여러 연결을 받는 작은 HTTP 서버 (`web` 서비스) |
| `csecure` | 보안 시험 9개: W^X, NX, UMIP, ASLR |
| `svc` | 서비스 목록. `svc start/stop/restart 이름`, `svc reload`, `svc log 이름` |
| `svd` | 서비스 관리자(부팅 때 자동으로 떠요) |
| `ctime 명령...` | 명령이 걸린 시간 |

## 서비스 쓰기

`/etc/services`는 램디스크라 재부팅하면 원래대로 돌아가요. 남길 서비스는 `/disk/etc/services`에 적고 `svc reload` 해요(이 OS의 셸은 따옴표를 아직 몰라서 따옴표 없이 써요).

```
my_os:/$ mkdir /disk/etc
my_os:/$ echo hello /bin/cepoll serve 9000 > /disk/etc/services
my_os:/$ svc reload
ok: reloaded, 3 service(s)
my_os:/$ svc log hello
cepoll: serving HTTP on port 9000 with one epoll
```

내 컴퓨터에서 접속하는 포트: `127.0.0.1:5581` → OS 8080(`web`), `127.0.0.1:5582` → OS 8081(`www`, `/www` 폴더). 12단계의 5555(UDP), 5577, 5580도 그대로예요.

부하 시험: `python3 tools/loadtest.py [URL] --clients 16 --seconds 10` (성공·실패 수, 초당 요청, 가장 느린 응답).

## 자동 테스트 (120개)

`python3 tools/run_tests.py` (BIOS), `python3 tools/run_tests.py uefi`. 기본은 CPU 4개이고 `MYOS_SMP=1 python3 tools/run_tests.py`로 CPU 하나에서도 돌려요. 14단계에서 SMP(`csmp`, pigz 4스레드가 1.5배 넘게 빠른지), epoll, 보안(`csecure`), 서비스(부팅 때 뜸, 호스트에서 두 서비스 접속, 부하 시험 두 개 무실패, 죽이면 다시 뜸, stop/start, 로그) 시험 11개를 더했어요.

결과: BIOS와 UEFI 모두, CPU 4개와 CPU 1개(`MYOS_SMP=1`) 네 가지 조합에서 **120/120** 통과했어요. 이번 측정에서 pigz -9는 1스레드 0.88초, 4스레드 0.25초(3.5배)였고, 부하 시험은 epoll 서버 10초에 8,767건(초당 약 1,490건), busybox httpd 1,455건(초당 약 240건)으로 실패 0건이었어요.

![14단계: CPU 4개 상태줄, 서비스 목록, csmp 3.8배, 실행할 때마다 바뀌는 주소(ASLR), 새 서비스 추가와 로그](screenshots/15-stage14-smp-services.png)

## 지금의 한계 (14단계, 리눅스와 비교해서)

- **커널 잠금이 하나예요.** 사용자 코드는 동시에 돌지만 커널 안은 한 번에 CPU 하나예요. 그래서 네트워크 서버는 CPU를 늘려도 빨라지지 않아요. 리눅스는 잠금이 수천 개로 잘게 나뉘어 있어요.
- **장치 인터럽트는 0번 CPU만** 받아요(IOAPIC 없이 옛 PIC). 네트워크 처리도 한 번에 한 CPU예요.
- **SMAP이 없어요.** 커널이 시스템 호출 인자를 사용자 주소에서 바로 읽어서, 먼저 copy_from_user 같은 통로를 만들어야 해요.
- **ASLR은 스택·힙·mmap만**이에요. 정적 링크 프로그램의 코드는 제자리(0x400000)예요(리눅스도 PIE가 아니면 같아요). 커널 주소 무작위화(KASLR)도 없어요. 난수는 rdtsc 기반이라 암호용으로는 약해요.
- **epoll은 확인할 때마다 등록 목록을 훑어요.** 수천 연결이면 느려져요. 리눅스는 장치가 준비되면 바로 대기열에 넣어요. `EPOLLET`는 가끔 한 번 더 알릴 수 있어요(놓치지는 않아요). `EPOLLEXCLUSIVE`, `signalfd`, `timerfd`, `eventfd`는 아직이에요.
- **서비스 관리자는 작아요.** 의존 순서, 사용자 바꾸기(사용자와 권한이 아직 없어요), 자원 제한, 로그 시각의 시간대가 없어요. 로그는 램디스크라 재부팅하면 사라져요.
- **아직 없는 큰 것들**: virtio 장치, 큰 저널 파일 시스템, 사용자와 권한, AF_UNIX, 동적 링크, SSH, TLS, IPv6. 순서는 [로드맵](docs/ROADMAP.md)에 있어요.

## 다음에 해 볼 만한 것

[docs/ROADMAP.md](docs/ROADMAP.md)의 "다음 단계 제안" 순서예요. 잠금 쪼개기(네트워크·파일 시스템부터), virtio-net/blk, 큰 저널 파일 시스템, 사용자와 권한, SSH와 TLS.

---

## 13단계: 스레드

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

![13단계: OS 안에서 cthread의 스레드 검사와 pigz 병렬 압축이 돌아요](screenshots/14-stage13-threads.png)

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

아래부터는 12단계 README예요. 12단계 기능은 13단계에서도 모두 돼요.

## 12단계: 시그널과 소켓

11단계에서 리눅스용 C 프로그램이 그대로 돌게 됐지만, 두 가지가 비어 있었어요. **시그널 처리 함수**(Ctrl+C를 잡는 프로그램)와 **소켓**(네트워크 프로그램)이에요. 12단계에서 둘 다 리눅스와 같은 모양으로 넣었어요. 이제 C로 쓴 네트워크 프로그램이 이 OS의 TCP/IP 스택 위에서 그대로 돌고, 증거로 진짜 프로그램인 **busybox 1.36.1**(wget, nc, httpd)을 원래 소스 그대로 musl로 빌드해 넣었어요.

```
my_os:/$ chttpget 10.0.2.2 8000 /hello.txt | wc -l      # 내 컴퓨터의 웹 서버에서 받기
chttpget: HTTP/1.0 200 OK
chttpget: 9200 bytes
200

my_os:/$ busybox wget -q -O - http://10.0.2.2:8000/hello.txt | wc -l
200

my_os:/$ ctcpserve 7777 2              # OS 안의 TCP 서버. 내 컴퓨터에서 127.0.0.1:5577로 접속해요
ctcpserve: listening on TCP port 7777
ctcpserve: client 10.0.2.2:34232 connected
ctcpserve: client 10.0.2.2:34248 connected
ctcpserve: served 2 clients, bye

my_os:/$ busybox httpd -f -p 80 -h /www  # 내 컴퓨터의 브라우저에서 http://127.0.0.1:5580/

my_os:/$ csignal ctrlc
csignal: press Ctrl+C three times (the program keeps running)
csignal: caught SIGINT 1 while busy, continuing
csignal: caught SIGINT 2 in pause, continuing
csignal: caught SIGINT 3 in read (read returned -1, EINTR)
csignal: done after 3 Ctrl+C
```

- **시그널 처리 함수** (`kernel/src/signal.rs`, 새 파일): `rt_sigaction`으로 정한 함수를 커널이 불러 줘요. 사용자 스택에 리눅스와 똑같은 모양의 시그널 프레임(레지스터 전부, 부동소수점 상태, 막아 둔 시그널)을 쌓고, 처리 함수가 끝나면 `rt_sigreturn`으로 하던 일을 그대로 이어요.
  - `rt_sigprocmask`(막기), `rt_sigpending`, `rt_sigsuspend`, `rt_sigtimedwait`, `sigaltstack`(따로 쓰는 스택), `pause`, `alarm`, `setitimer`/`getitimer`, `kill`/`tkill`/`tgkill`
  - `SA_RESTART`, `SA_NODEFER`, `SA_RESETHAND`, `SA_ONSTACK`, `SA_SIGINFO`(보낸 프로세스 번호 등)
  - 보내는 곳: **Ctrl+C → SIGINT**(앞에서 도는 프로세스 그룹 전체), 자식이 끝나면 **SIGCHLD**, 읽는 쪽이 닫힌 파이프·소켓에 쓰면 **SIGPIPE**, 시간이 되면 **SIGALRM**, 잘못된 메모리 접근은 SIGSEGV
  - 잠들어 있던 시스템 호출(`read`, `wait4`, `nanosleep`, `poll`, `accept` ...)은 시그널이 오면 **`EINTR`** 로 돌아와요(`SA_RESTART`면 다시 해요).
  - 처리 함수 없이 끝난 프로세스는 셸에 `code -2`(SIGINT)처럼 시그널 번호로 알려요.
- **리눅스식 소켓** (`kernel/src/socket.rs`, 새 파일): `socket`, `bind`, `listen`, `accept`/`accept4`, `connect`, `send`/`recv`, `sendto`/`recvfrom`, `sendmsg`/`recvmsg`, `shutdown`, `getsockname`/`getpeername`, `setsockopt`/`getsockopt`. `AF_INET`의 **TCP와 UDP**를 6단계 TCP/IP 스택에 이어요. 소켓은 파일 번호라서 `read`, `write`, `close`, `dup`, `fork`가 파일처럼 돼요.
  - `O_NONBLOCK`(`fcntl`, `SOCK_NONBLOCK`), `MSG_DONTWAIT`/`MSG_PEEK`/`MSG_WAITALL`/`MSG_NOSIGNAL`/`MSG_TRUNC`, `SO_RCVTIMEO`/`SO_SNDTIMEO`, `SO_ERROR`(기다리지 않는 connect 결과), `SO_REUSEADDR`, `ioctl(FIONREAD)` 등
  - **`poll`, `ppoll`, `select`, `pselect6`가 이제 진짜로 기다려요.** 파이프, 소켓, 키보드를 함께 지켜보다가 하나라도 준비되거나 시간이 다 되거나 시그널이 오면 깨어나요.
- **TCP 서버 쪽을 새로 만들었어요** (`kernel/src/net/tcp.rs`): `listen`하면 들어오는 SYN에 SYN+ACK로 답하고(`SYN_RECEIVED`), 연결이 맺어지면 `accept`를 기다리는 줄(backlog)에 넣어요. 상대가 RST를 보내면 `ECONNRESET`, 끊긴 뒤에 쓰면 `EPIPE`예요.
- **루프백(127.0.0.1)**: OS 안에서 서버와 손님 프로그램이 서로 이야기할 수 있어요(카드로 내보내지 않고 안에서 바로 돌려줘요).
- **이름 찾기**: `/etc/hosts`(`localhost`, `host`=10.0.2.2)와 `/etc/resolv.conf`(QEMU의 DNS 10.0.2.3)를 넣었어요. musl의 `getaddrinfo`가 그대로 써요.
- **QEMU가 이어 주는 포트**(`src/main.rs`): 내 컴퓨터의 127.0.0.1:**5555**(UDP) → OS의 7번, **5577** → OS의 7777번, **5580** → OS의 80번(TCP). 그래서 내 컴퓨터에서 OS 안의 서버에 접속할 수 있어요.

예전 기능은 모두 그대로예요. 예전 88개에 새 시험 13개를 더한 자동 테스트 **101개가 BIOS와 UEFI에서 모두 통과**했어요.

![12단계: OS 안의 C 프로그램과 busybox가 내 컴퓨터의 웹 서버에서 파일을 받고, 내 컴퓨터가 OS 안의 UDP·TCP 서버와 busybox httpd에 접속해요](screenshots/13-stage12-sockets-signals.png)

## 12단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 시그널 프레임 쌓기, `rt_sigreturn`, 처리 함수 부르기 | `kernel/src/signal.rs` (새 파일) | `csignal` |
| 시그널 보내기·막기·기다리기, SIGCHLD, alarm, Ctrl+C → SIGINT | `kernel/src/scheduler.rs`, `kernel/src/task.rs`, `kernel/src/interrupts.rs` | `csignal ctrlc` |
| 시그널 시스템 호출, `poll`/`select` 기다리기, `fcntl O_NONBLOCK`, `ioctl FIONREAD` | `kernel/src/linux.rs` | `cnettest` |
| 리눅스식 소켓 | `kernel/src/socket.rs` (새 파일) | `cnettest` |
| TCP 서버(listen/accept), 반쯤 닫기(shutdown), 루프백 | `kernel/src/net/tcp.rs`, `kernel/src/net/mod.rs`, `udp.rs`, `icmp.rs` | `ctcpserve`, `cnettest` |
| 잠든 시스템 호출을 시그널로 깨우기(EINTR), 파이프의 SIGPIPE | `kernel/src/syscall.rs`, `kernel/src/net/mod.rs`, `kernel/src/pipe.rs` | `csignal` |
| 새 C 프로그램 5개 | `c/programs/csignal.c`, `cnettest.c`, `chttpget.c`, `cudpecho.c`, `ctcpserve.c` | 아래 표 |
| busybox 1.36.1 (wget, nc, httpd 등) | `c/busybox/` (새 폴더), `build.rs` | `busybox` |
| `/etc/hosts`, `/etc/resolv.conf`, `/www/index.html` | `rootfs/` | `cat /etc/hosts` |
| 포트 이어 주기 5555, 5577, 5580 | `src/main.rs` | 아래 "내 컴퓨터에서 접속하기" |
| 시험 13개 추가 | `tools/run_tests.py` | `python3 tools/run_tests.py` |

## 새 프로그램

| 명령 | 하는 일 |
|---|---|
| `csignal` | 시그널 검사 16가지: 처리 함수, 막기와 풀기, `sigsuspend`, `alarm`, `SIGCHLD`, `SIGPIPE`, `EINTR`, `SA_RESTART`, `sigaltstack`, 처리 함수 안에서 부동소수점 지키기 |
| `csignal ctrlc` | Ctrl+C를 세 번 잡아요. 프로그램은 끝나지 않고 세 번째에 스스로 끝내요 |
| `cnettest` | 소켓 검사 52가지(루프백): TCP 접속과 accept, 큰 데이터, 반쯤 닫기, 거절된 접속, 기다리지 않는 connect, UDP, `poll`, `select`, 시간 제한, 옵션 |
| `chttpget 주소 [포트] [경로]` | HTTP/1.0으로 웹 페이지를 받아 내용을 출력해요. 상태 줄과 크기는 표준 오류로 보여 줘요 |
| `cudpecho [포트=7] [몇 번]` | UDP로 받은 것을 그대로 돌려줘요 |
| `ctcpserve [포트=7777] [몇 명]` | TCP 서버. 여러 손님을 `poll`로 한꺼번에 받고, 보낸 줄을 대문자로 돌려줘요 |
| `busybox wget`, `busybox nc`, `busybox httpd` ... | 진짜 프로그램 busybox. `busybox`만 치면 들어 있는 명령 목록이 나와요 |

## 내 컴퓨터에서 접속하기

`cargo run`으로 켠 OS 안에서 서버를 띄우고, 다른 터미널(내 컴퓨터)에서 접속해요.

```
# OS 안                                   # 내 컴퓨터
ctcpserve                                  nc 127.0.0.1 5577        (한 줄 치면 대문자로 돌아와요)
cudpecho                                   echo hi | nc -u -w1 127.0.0.1 5555
busybox httpd -f -p 80 -h /www             브라우저로 http://127.0.0.1:5580/
```

반대로 OS에서 내 컴퓨터로 갈 때는 10.0.2.2(또는 이름 `host`)를 써요.

```
# 내 컴퓨터: python3 -m http.server 8000
# OS 안:
chttpget host 8000 /
busybox wget -O /tmp/page.html http://10.0.2.2:8000/
echo hello | busybox nc 10.0.2.2 9000      # 내 컴퓨터에서 nc -l 9000 을 띄워 두고
```

서버는 Ctrl+C로 멈춰요. 포트를 바꾸고 싶으면 `src/main.rs`의 `hostfwd=` 부분을 고치면 돼요. 이 세 포트를 다른 프로그램이 쓰고 있으면 QEMU가 켜지지 않아요.

## 시그널은 이렇게 전달돼요

```
kill / Ctrl+C / 자식 끝남 / alarm
        │  받는 쪽의 pending 비트를 켜고, 자고 있으면 깨워요 (잠든 호출은 EINTR)
        ▼
사용자 모드로 돌아가기 직전 (시스템 호출 끝, 타이머·키보드 인터럽트 끝)
        │  deliver: 막지 않은 시그널이 있으면
        ▼
사용자 스택에 시그널 프레임 쌓기 ── 레지스터 전부, fxsave 512바이트, 막아 둔 목록, siginfo
        │  rip = 처리 함수, rdi = 시그널 번호, rsi = siginfo, rdx = ucontext
        ▼
처리 함수 실행 ── ret ──► restorer (musl) ── rt_sigreturn ──► 프레임에서 모두 되돌리고 이어서 실행
```

`rt_sigreturn`은 프레임에서 꺼낸 값을 그대로 믿지 않아요. 세그먼트는 늘 사용자용으로, 인터럽트 플래그는 켠 채로, 주소는 사용자 공간 안으로 고쳐서 되돌려요. 그래서 프로그램이 프레임을 망가뜨려도 그 프로그램만 죽어요.

## 자동 테스트 (101개)

```
python3 tools/run_tests.py            # BIOS
python3 tools/run_tests.py uefi       # UEFI
```

12단계에서 더한 시험 13개: `csignal` 16가지, Ctrl+C를 세 번 잡는 프로그램, `cnettest` 52가지, 내 컴퓨터의 웹 서버에서 받기(`chttpget`, 이름 `host`로도), `busybox wget`, `busybox nc`로 내 컴퓨터와 주고받기, 내 컴퓨터에서 OS 안의 UDP 서버(`cudpecho`)와 TCP 서버(`ctcpserve`, 손님 둘 동시에), `busybox httpd`에 내 컴퓨터에서 접속하기, Ctrl+C로 접속을 기다리는 서버 멈추기, 그 뒤 셸 확인, 그리고 **같은 `cnettest` 파일을 리눅스와 이 OS에서 돌려 출력이 똑같은지** 비교. 테스트하는 동안 내 컴퓨터의 5555, 5577, 5580 포트가 비어 있어야 해요.

## 지금의 한계 (12단계)

- **소켓은 IPv4의 TCP와 UDP뿐이에요.** 유닉스 도메인 소켓(`AF_UNIX`), `socketpair`(→ `EOPNOTSUPP`), IPv6, raw 소켓(그래서 C로 쓴 `ping`은 안 돼요. 우리 `ping`은 돼요)이 없어요. `epoll`도 없어서 `poll`/`select`를 쓰는 프로그램만 돼요.
- **TCP는 여전히 작아요.** 순서가 어긋나 온 조각은 버리고 다시 받고, 혼잡 제어와 TIME_WAIT가 없어요. IP 조각(fragment)도 다루지 않아요. 같은 컴퓨터 안(QEMU)에서는 충분하지만 먼 인터넷에서는 느릴 수 있어요.
- **시그널은 종류마다 하나씩만 쌓여요.** 처리하기 전에 같은 시그널이 두 번 오면 한 번으로 쳐요(실시간 시그널 32~64번도 줄을 세우지 않아요). `SIGSTOP`/`SIGTSTP`로 멈추기와 `SIGCONT`로 다시 하기(작업 제어)는 없어서 무시해요. Ctrl+Z도 없어요.
- **스레드가 없어서** 스레드별 시그널, `pthread`를 쓰는 서버는 안 돼요. 동적 링크도 여전히 없어요(`-static`으로 빌드해야 해요).
- **터미널은 여전히 줄 단위예요.** raw 모드가 없어서 vim, less 같은 화면 프로그램은 안 돼요. busybox의 `vi`, `top`도 그래요.
- **사용자와 권한이 없어요.** 모두 uid 0이라서 1024번 아래 포트(80번 등)도 그냥 열려요.
- **크기 한도**: 시계 해상도 10 ms(그래서 `alarm`, 시간 제한도 10 ms 단위), 프로그램 하나가 여는 파일+소켓 64개, `/disk` 파일 268 KiB.
- 11단계까지의 한계(공유 메모리 없음, 링크 없음, 설치 저널 없음, 진짜 하드웨어 시험 안 함)는 그대로예요.

## 다음에 해 볼 만한 것

- **터미널 raw 모드:** 키를 하나씩 받고 화면을 직접 그리는 프로그램(편집기, `top`)을 옮겨오는 길이에요. 이제 `poll`이 기다려 주니 반은 왔어요.
- **스레드:** 주소 공간을 함께 쓰는 `clone`과 `futex`. 많은 서버 프로그램이 스레드를 써요.
- **작업 제어:** Ctrl+Z, `SIGSTOP`/`SIGCONT`, `fg`/`bg`.
- **`AF_UNIX`와 `epoll`:** 큰 프로그램(예: 웹 서버 nginx, 데이터베이스)이 많이 써요.
- **그래픽, 색인 만료, 설치 저널.**

## 파일 설명 (12단계에서 바뀐 것)

| 파일 | 하는 일 |
|---|---|
| `kernel/src/signal.rs` | **시그널 전달** (새 파일): 프레임 쌓기(`deliver`), `rt_sigreturn`, `sigaltstack` |
| `kernel/src/socket.rs` | **리눅스식 소켓** (새 파일): 소켓 객체, 시스템 호출 15개, 옵션, `poll`용 준비 상태 |
| `kernel/src/net/tcp.rs` | TCP 서버 쪽(`Listener`, `SYN_RECEIVED`, `accept`), `shutdown`, 준비 상태, 오류 구분 |
| `kernel/src/net/mod.rs`, `udp.rs`, `icmp.rs` | 루프백 보내는 주소, UDP 들여다보기(peek), 시그널로 깨우기(EINTR) |
| `kernel/src/scheduler.rs` | 시그널 보내기(`post`), 기본 동작, SIGCHLD, alarm, Ctrl+C → 앞 프로세스 그룹, `poll` 기다리기 |
| `kernel/src/task.rs` | 프로세스마다 받은 시그널, siginfo, 따로 쓰는 스택, alarm, `O_NONBLOCK`, 소켓 핸들 |
| `kernel/src/interrupts.rs` | 타이머·키보드 인터럽트에서 돌아가기 전에 시그널 전달 |
| `kernel/src/linux.rs` | 시그널 시스템 호출, 소켓 시스템 호출 연결, 진짜 `poll`/`ppoll`/`select`/`pselect6`, `fcntl`, `ioctl` |
| `kernel/src/syscall.rs`, `kernel/src/pipe.rs` | 소켓을 read/write, 파이프의 EINTR·EAGAIN·SIGPIPE, 새 오류 번호 |
| `c/programs/` | `csignal`, `cnettest`, `chttpget`, `cudpecho`, `ctcpserve` (`c/prebuilt/`에도) |
| `c/busybox/` | busybox 1.36.1 실행 파일, 설정, 다시 빌드하는 `build.sh`, 설명 |
| `rootfs/etc/`, `rootfs/www/` | `hosts`, `resolv.conf`, httpd가 내줄 `index.html` |
| `src/main.rs` | QEMU 포트 이어 주기(`hostfwd`) 5555/udp, 5577, 5580 |
| `tools/run_tests.py` | 12단계 시험 13개, 시험용 웹 서버와 TCP 서버 |

busybox는 GPL 버전 2 프로그램이에요. 소스는 busybox.net의 `busybox-1.36.1.tar.bz2`(SHA-256 `b8cc24c9574d809e7279c3be349795c5d5ceb6fdf19ca709f80cde50e47de314`)를 고치지 않고 썼고, 설정과 빌드 방법은 `c/busybox/`에 있어요. 이 OS를 남에게 나눠 줄 때는 그 소스를 받을 수 있는 곳도 함께 알려 주세요.

---

아래부터는 11단계 README예요. 11단계 기능은 12단계에서도 모두 돼요.

## 11단계: 리눅스 프로그램 호환

10단계까지 이 OS에서 도는 프로그램은 모두 이 OS만을 위해 Rust로 쓴 것이었어요. 11단계에서는 **리눅스용 프로그램을 옮겨올 수 있게** 했어요. 커널이 리눅스 x86_64와 똑같은 방식으로 시스템 호출을 받으니, 리눅스용 C 프로그램을 **musl C 라이브러리로 정적 링크(`-static`)** 해서 빌드하면 소스를 한 줄도 고치지 않고 그대로 돌아요. 증거로 진짜 프로그램인 **Lua 5.4 인터프리터**를 원래 소스 그대로 빌드해 넣었어요.

```
my_os:/$ lua /home/hello.lua
Hello from Lua 5.4 on my_os!
fibonacci: 1 1 2 3 5 8 13 21 34 55 89 144 233 377 610
wrote and read 3 lines
sum from seq 1 4 = 10

my_os:/$ seq 1 3 | lua -e "for l in io.lines() do print(l * 2) end"
2
4
6

my_os:/$ cproc
fork: child exited with 42
pipe: parent read "hello through a pipe"
system says hi
popen: sum of seq 1 5 = 15, exit 0

my_os:/$ cdynamic
/bin/cdynamic: dynamically linked (needs a shared-library loader /lib/ld-*.so, which my_os does not have). rebuild it with -static
```

- **리눅스 시스템 호출 약 120개** (`kernel/src/linux.rs`, 새 파일): 파일(`open`, `read`, `stat`, `getdents64`, `rename` ...), 메모리(`brk`, `mmap`, `munmap`, `mprotect`), 프로세스(`fork`, `clone`, `execve`, `wait4`, `kill`), 파이프와 `dup`, 시간(`clock_gettime`, `nanosleep`), `uname`, `getrandom`, `arch_prctl`(스레드 저장소) 같은 것들이에요. 번호와 인자, 오류 번호(`errno`)가 모두 리눅스와 같아요.
- **두 가지 시스템 호출 문**: 이 OS의 Rust 프로그램은 예전처럼 `int 0x80`(우리 번호), 리눅스 프로그램은 `syscall` 명령(리눅스 번호)으로 들어와요. 두 길이 같은 커널 함수(fork, exec, 파일, 파이프)를 함께 써요. 그래서 셸(Rust)과 C 프로그램이 파이프로 이어져요.
- **리눅스식 프로그램 시작**: ELF를 읽고, 스택에 `argc`, `argv`, `envp`, 보조 정보(`auxv`: 프로그램 헤더 위치, 페이지 크기, 난수 16바이트 등)를 리눅스와 똑같이 쌓아요. 환경 변수는 `/etc/environment`에서 와요. `#!`로 시작하는 스크립트도 돌려요.
- **필요할 때 채우는 메모리**: 스택(8 MiB), `brk` 힙, `mmap`은 처음엔 자리만 잡고, 실제로 건드린 페이지만 페이지 폴트 때 0으로 채워 붙여요(`kernel/src/vm.rs`, 새 파일).
- **이 일을 하려고 바꾼 것들**
  - 리눅스 프로그램은 주소 0x400000에 올라가야 해서, **커널을 가상 주소 맨 위(0xffffffff80000000)로 옮기고** 사용자 공간을 0x10000부터 1 TiB까지로 넓혔어요.
  - C 프로그램은 부동소수점(SSE)을 써요. 그래서 SSE를 켜고, 프로세스를 바꿀 때마다 그 레지스터들도 저장하고 되돌려요. 스레드 저장소용 FS 레지스터도요.
  - CMOS **실시간 시계(RTC)** 를 읽어요(`kernel/src/clock.rs`). 이제 `date`처럼 진짜 날짜를 알아요.
  - 셸이 `sh -c 명령`을 알아들어요. C의 `system()`과 `popen()`이 `/bin/sh -c`를 부르거든요. `/bin/sh`는 셸과 같은 프로그램이에요.
  - 커널 힙 4 → 32 MiB, 램디스크 2 → 16 MiB(파일 하나 256 KiB → 4 MiB), 커널 스택 16 → 32 KiB.

8단계까지의 기능, 9단계 패키지 관리자, 10단계 서명은 그대로예요. 예전 69개에 새 시험 19개를 더한 자동 테스트 **88개가 BIOS와 UEFI에서 모두 통과**했어요.

![11단계: musl로 빌드한 C 프로그램과 Lua 5.4. 동적 링크 프로그램은 알기 쉽게 거절하고, NULL 포인터에 쓴 프로그램만 끝나요](screenshots/12-stage11-linux-c-programs.png)

## 11단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 리눅스 시스템 호출 입구(`syscall` 명령)와 약 120개 구현 | `kernel/src/linux.rs` (새 파일), `kernel/src/gdt.rs`(MSR 설정) | `cinfo` |
| 리눅스식 ELF 읽기와 시작 스택, `PT_INTERP` 거절, `#!` 스크립트 | `kernel/src/process.rs` | `chello a "b c"`, `cdynamic` |
| 필요할 때 채우는 메모리 영역(스택, brk, mmap) | `kernel/src/vm.rs` (새 파일), `kernel/src/interrupts.rs` | `cmem` |
| 커널을 위쪽 절반으로, 사용자 공간 넓히기 | `kernel/.cargo/config.toml`, `kernel/src/memory.rs` | 부팅 메시지 `user space = L4 slots 0 and 1` |
| SSE 켜기, 프로세스마다 FPU·FS 레지스터 저장 | `kernel/src/task.rs`, `kernel/src/scheduler.rs` | `lua -e "print(math.pi)"` |
| 시계, 난수 | `kernel/src/clock.rs`, `kernel/src/random.rs` (새 파일) | `cinfo`, `lua -e "print(os.date())"` |
| 시그널 일부(`SIG_IGN`, 기본 동작으로 끝내기, `SIGPIPE`→`EPIPE`) | `kernel/src/scheduler.rs`, `kernel/src/syscall.rs` | Ctrl+C로 `lua -e "while true do end"` 멈추기 |
| 힙·램디스크·커널 스택 크기 | `kernel/src/allocator.rs`, `kernel/src/fs.rs`, `kernel/src/kstack.rs` | `mem`, `df` |
| `sh -c`, `/bin/sh` | `user/src/bin/shell.rs`, `build.rs` | `sh -c echo hi` |
| C 프로그램을 musl로 빌드해서 `/bin`에 넣기 | `build.rs`, `c/` (새 폴더) | `ls /bin` |
| `/tmp`, `/etc/environment`, Lua 예제 | `rootfs/` | `cat /etc/environment` |
| 시험 19개 추가 | `tools/run_tests.py` | `python3 tools/run_tests.py` |

## 시스템 호출은 이렇게 들어와요

```
리눅스 프로그램 (musl)            이 OS의 Rust 프로그램 (ulib)
  rax = 리눅스 번호                 rax = 우리 번호 (0..43)
  syscall 명령                      int 0x80
        │                                  │
        ▼                                  ▼
  linux_syscall_entry (linux.rs)    syscall 인터럽트 (syscall.rs)
  커널 스택으로 바꾸고 레지스터를      레지스터를 같은 모양(Registers)으로 저장
  int 0x80과 똑같은 모양으로 저장
        │                                  │
        └──────────► 같은 커널 함수 ◄─────────┘
            (fork, exec, 파일, 파이프, 프로세스 그룹 ...)
```

`syscall` 명령은 CPU가 MSR 레지스터(STAR, LSTAR, FMASK)에 적어 둔 곳으로 바로 뛰어요. 이때 스택을 바꿔 주지 않아서, 입구에서 먼저 커널 스택으로 바꿔요. 돌아갈 때는 `sysret` 대신 `iretq`를 써요. 저장한 모양이 `int 0x80`과 똑같으니 fork와 exec 코드를 고치지 않고 함께 쓸 수 있어요(fork한 자식은 어느 길로 들어왔든 `iretq`로 처음 돌아가요).

리눅스 시스템 호출 가운데 아직 없는 번호가 오면 `ENOSYS`를 돌려주고, 시리얼 로그에 한 번 적어요(`[linux] #8 lua: 아직 없는 리눅스 시스템 호출 N번 -> ENOSYS`). 새 프로그램을 옮겨왔는데 안 되면 이 줄부터 보세요.

## 내 C 프로그램 넣기

```
sudo apt install musl-tools                  # 처음 한 번 (musl-gcc)
# c/programs/myprog.c 를 만들고
musl-gcc -static -O2 -o /tmp/myprog c/programs/myprog.c && /tmp/myprog    # 리눅스에서 먼저 확인 (선택)
cargo build && cargo run                     # OS에서: myprog
```

`c/programs/이름.c`는 저절로 `/bin/이름`이 돼요. 자세한 것은 `c/README.md`에 있어요. musl-gcc가 없으면 `c/prebuilt/`에 미리 빌드한 것을 써요.

**왜 musl이고, 왜 `-static`인가요?** 보통 리눅스 프로그램은 실행할 때 `ld.so`가 `libc.so` 같은 공유 라이브러리를 찾아 붙여요(동적 링크). 이 OS에는 그 로더도, `.so` 파일도 없어요. 정적 링크하면 C 라이브러리가 프로그램 파일 안에 들어가서, 커널은 그 파일 하나만 메모리에 올리면 돼요. glibc는 정적 링크를 해도 동적 로딩 흉내를 많이 내서 맞추기 어렵고, musl은 작고 단순해서 첫 번째로 붙이기 좋아요.

## 자동 테스트 (88개)

```
python3 tools/run_tests.py            # BIOS
python3 tools/run_tests.py uefi       # UEFI
```

11단계에서 더한 시험 19개: `printf`와 따옴표로 묶은 인자, `uname`과 `/etc/environment`, 시계와 `nanosleep`, `errno`와 `ENOSYS`, `malloc`(brk·mmap)·`realloc`·`qsort`·깊은 스택, 파일 다루기(`/tmp`와 `/disk` 각각), `fork`·`pipe`, `dup2`·`execve`, `system()`·`popen()`, 파이프가 든 `system()`, `sh -c`, 동적 링크 프로그램 거절, NULL 포인터로 죽는 프로그램과 살아 있는 셸, Lua 스크립트, 파이프로 Lua에 입력 넣기, Ctrl+C로 리눅스 프로그램 멈추기, 그리고 **같은 실행 파일을 리눅스(테스트를 돌리는 컴퓨터)와 이 OS에서 각각 돌려 출력이 똑같은지** 비교(`cmem`, `cfile`).

## 지금의 한계 (11단계)

- **동적 링크가 없어요.** `-static`으로 다시 빌드해야 해요. 그래서 이미 빌드된 리눅스 배포판의 프로그램(`/usr/bin/...`)은 그대로 못 돌려요. 소스에서 다시 빌드해야 해요.
- **스레드가 없어요.** `clone`으로 스레드를 만들려 하면 `ENOSYS`예요(`pthread_create`가 실패해요). 프로세스(`fork`)는 돼요.
- **시그널 처리 함수를 불러 주지 않아요.** `sigaction`은 저장만 하고, "무시(`SIG_IGN`)"와 "기본 동작(끝내기)"만 해요. `SIGCHLD`처럼 기본이 무시인 것은 무시해요.
- **터미널이 늘 줄 단위예요.** 줄 편집은 커널이 해요. raw 모드(`TCSETS`)는 받기만 하고 바꾸지 않아서 vim, less 같은 화면 프로그램은 안 돼요. `poll`도 기다리지 않고 지금 상태만 알려 줘요.
- **사용자와 권한이 없어요.** 모두 uid 0이고, `chmod`, `chown`은 성공한 척만 해요. 심볼릭 링크, 하드 링크도 없어요.
- **공유 메모리가 없어요.** 파일 `mmap`은 내용을 복사해 와요(`MAP_PRIVATE`). 파일에 다시 쓰는 `MAP_SHARED`는 `ENODEV`예요.
- **리눅스 프로그램용 소켓이 없어요.** 네트워크는 여전히 이 OS의 Rust 프로그램(`ping`, `http`)만 써요.
- **크기 한도**: 파일 이름 30글자, 램디스크 파일 4 MiB, `/disk` 파일 268 KiB(Lua는 `/disk`에 못 들어가요), 시계 해상도 10 ms, 시간대는 UTC뿐이에요.
- 10단계까지의 한계(권한 없음, 설치 저널 없음, 진짜 하드웨어 시험 안 함)는 그대로예요.

## 다음에 해 볼 만한 것

- **시그널 처리 함수:** 사용자 스택에 신호 틀을 쌓고 `rt_sigreturn`으로 돌아오기. 그러면 Ctrl+C를 잡는 프로그램도 돌아요.
- **터미널 raw 모드와 `poll` 기다리기:** 화면 편집기 같은 프로그램을 옮겨오는 길이에요.
- **소켓:** 리눅스의 `socket`/`connect`를 6단계 TCP/IP 스택에 이어 주기. 그러면 C로 쓴 네트워크 프로그램도 돌아요.
- **스레드:** 주소 공간을 함께 쓰는 `clone`과 `futex` 기다리기.
- **그래픽, 셸 다듬기, 색인 만료(이제 시계가 있어요), 설치 저널.**

## 파일 설명 (11단계에서 바뀐 것)

| 파일 | 하는 일 |
|---|---|
| `kernel/src/linux.rs` | **리눅스 시스템 호출** (새 파일): `syscall` 입구(어셈블리), 번호표, 약 120개 구현 |
| `kernel/src/vm.rs` | **메모리 영역** (새 파일): 스택·brk·mmap 영역 목록, 페이지 폴트 때 채우기, `mprotect`, `munmap` |
| `kernel/src/clock.rs` | CMOS 실시간 시계 읽기, 부팅 뒤 흐른 시간 (새 파일) |
| `kernel/src/random.rs` | `getrandom`과 `AT_RANDOM`용 난수 (새 파일) |
| `kernel/src/process.rs` | 리눅스식 ELF 읽기(ET_EXEC, ET_DYN), 시작 스택, 환경 변수, `#!`, 동적 링크 거절 |
| `kernel/src/memory.rs` | 사용자 공간 두 칸(L4 0번, 1번), `unmap_user`, `protect_user`, `page_flags` |
| `kernel/src/task.rs` | 프로세스마다 FPU 상태, FS 레지스터, 메모리 영역, 시그널 동작, close-on-exec |
| `kernel/src/scheduler.rs` | 바꿀 때 FPU·FS 저장/복원, 시그널 1~31의 기본 동작 |
| `kernel/src/syscall.rs` | 두 길이 함께 쓰는 함수 공개, 오류 번호 추가, `fork_with`(clone용), 넘치는 메모리 채우기 |
| `kernel/src/gdt.rs`, `kernel/src/kstack.rs` | `syscall`용 MSR과 커널 스택, 커널 스택 32 KiB |
| `kernel/src/allocator.rs`, `kernel/src/fs.rs` | 힙 32 MiB, 램디스크 16 MiB |
| `kernel/.cargo/config.toml` | 커널을 0xffffffff80000000에 링크 |
| `user/src/lib.rs` | 프로그램 입구(`_start`)에서 스택을 16바이트로 맞추기 |
| `user/src/bin/shell.rs` | `sh -c`, 도움말 |
| `build.rs` | `/bin/sh`, `c/programs/*.c`와 Lua를 musl로 빌드 |
| `c/` | C 프로그램 7개, Lua 5.4.6 소스, 미리 빌드한 파일, 설명(`c/README.md`) |
| `rootfs/` | `/tmp`, `/etc/environment`, `/home/hello.lua`, 안내 |
| `tools/run_tests.py` | 11단계 시험 19개, 같은 파일을 리눅스와 비교 |

Lua 5.4.6 소스는 lua.org 배포판과 같은 파일이에요(SHA-256 `7d5ea1b9cb6aa0b59ca3dde1c6adcb57ef83a1ba8e5432c0ecd06bf439b3ad88`, Ubuntu 소스 저장소에서 받아 lua.org가 밝힌 값과 맞춰 봤어요).

---

아래부터는 10단계 README예요. 10단계 기능은 11단계에서도 모두 돼요.

## 10단계: 패키지 서명

9단계의 패키지 관리자는 받은 파일이 색인(`INDEX`)에 적힌 SHA-256 지문과 같은지만 봤어요. 그런데 색인도 같은 서버에서 오니까, 서버를 차지하거나 중간에서 통신을 가로챈 사람이 **가짜 패키지와 그 지문을 적은 가짜 색인을 함께** 주면 막을 수 없었어요. 10단계에서는 **패키지 서명**을 넣었어요. 내 컴퓨터에서 비밀 키로 색인과 패키지에 Ed25519 서명을 하고, OS는 이미지에 구워 둔 공개 키로 확인해요. 서명이 맞지 않으면 아무것도 저장하거나 설치하지 않아요.

```
my_os:/$ pkg update
fetching http://10.0.2.2:8080/INDEX ...
signature ok: signed by mykey (687b08e1b97c71e4)
7 packages available (index serial 1797059950)

my_os:/$ pkg update                         # 누가 games를 바꾸고 색인의 지문도 고쳐 쓴 저장소
pkg: INDEX: the signature by key mykey (687b08e1b97c71e4) does NOT match. the file was changed after it was signed. refused

my_os:/$ pkg install /disk/e.mpk            # 남의 키로 서명한 패키지 파일
pkg: /disk/e.mpk is signed only by key(s) this OS does not trust: de95c13938251502. refused
```

- **Ed25519 서명**: 키 한 쌍(비밀 키 32바이트, 공개 키 32바이트), 서명 64바이트. 비밀 키가 있어야만 서명을 만들 수 있고, 공개 키로는 확인만 할 수 있어요. 내용이 한 바이트라도 바뀌면 서명이 맞지 않아요.
- **무엇에 서명하나**: 색인(`INDEX` → `INDEX.sig`)과 패키지마다(`calc-1.0.0.mpk` → `calc-1.0.0.mpk.sig`).
  - 저장소에서 설치할 때: **서명 → 색인 → 색인의 SHA-256 → 패키지** 순서로 믿음이 이어져요. 서명된 색인이 각 패키지의 지문을 보증하니, 패키지마다 서명을 또 받을 필요가 없어요(apt도 이렇게 해요).
  - 파일에서 설치할 때(`pkg install FILE.mpk`): 색인이 없으니 옆의 `FILE.mpk.sig`로 패키지 자체를 확인해요. `.sig`가 없으면 거절해요.
- **믿는 공개 키**: 프로젝트의 `keys/*.pub`를 `cargo build`가 OS 이미지의 `/etc/pkg/keys/`에 구워 넣어요. 그 밖에 `pkg key add FILE.pub`로 디스크(`/disk/var/pkg/keys/`)에 더할 수도 있어요. 이때 OS는 키의 지문(id)을 보여 주고 `y/N`을 물어요.
- **되돌리기 막기**: 색인에 일련번호(`serial:`)가 있고 서명이 그 줄까지 덮어요. 이미 받은 것보다 번호가 작은 색인은 거절해요. 누가 예전 색인(과 예전의 진짜 서명)을 다시 내밀어서, 구멍이 알려진 옛 버전을 깔게 하는 공격을 막아요.
- **키 바꾸기**: 서명 파일에 여러 키의 서명이 함께 들어갈 수 있고, OS는 믿는 키의 서명 하나만 맞으면 받아요. 그래서 옛 키와 새 키로 함께 서명하는 동안 키를 천천히 바꿀 수 있어요.
- **`tools/pkgtool.py`**: `keygen`(키 만들기), `sign`, `verify`, `keys`, `selftest`가 새로 생겼고, `build`, `index`, `all`이 저절로 서명해요. 여전히 파이썬 표준 라이브러리만 써요(Ed25519를 `tools/myos_ed25519.py`에 직접 구현).
- **`pkg`**: `pkg key list|add|remove`, `update`에서 서명·일련번호 확인, 저장해 둔 색인도 읽을 때마다 서명을 다시 확인, `info`에 "누가 서명한 색인인지" 표시.

8단계까지의 기능과 9단계의 패키지 관리자는 그대로예요. 예전 테스트를 포함해 자동 테스트 69개가 BIOS와 UEFI에서 모두 통과했어요.

![10단계: 서명 없는 저장소, 남의 키로 서명한 저장소와 파일은 거절하고, 바르게 서명한 파일은 설치](screenshots/10-stage10-signatures.png)

## 10단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 서명 확인, 믿는 키 읽기 | `user/src/bin/pkg/sign.rs` (새 파일) | `pkg update` |
| `update`의 서명·일련번호 확인, `pkg key`, 파일 설치의 `.sig` 확인 | `user/src/bin/pkg/main.rs` | `pkg key list` |
| 색인의 `serial:` 줄 | `user/src/bin/pkg/format.rs` | `pkg info calc` |
| Ed25519 확인 계산 | `user/Cargo.toml`에 `ed25519-compact` 크레이트 | |
| 공개 키를 이미지의 `/etc/pkg/keys/`에 굽기 | `build.rs` | `ls /etc/pkg/keys` |
| 키 만들기, 서명, 검사 | `tools/pkgtool.py`, `tools/myos_ed25519.py` (새 파일) | `python3 tools/pkgtool.py selftest` |
| 서명 테스트 23개 추가 | `tools/run_tests.py` | `python3 tools/run_tests.py` |
| 화면 윗줄 "stage 10", 램디스크 안내 | `kernel/src/console.rs`, `rootfs/README.txt` | |

## 처음 한 번: 내 서명 키 만들기

**이 폴더(맨 위 Cargo.toml이 있는 곳)에서** 해요. 키가 없으면 `pkg`는 모든 저장소를 거절해요(`cargo build`도 경고를 보여 줘요).

```
python3 tools/pkgtool.py keygen mykey
```

```
made key 'mykey'  id 687b08e1b97c71e4
  secret key: /home/나/.config/my_os/keys/mykey.secret   (keep it to yourself, back it up)
  public key: keys/mykey.pub
```

- **비밀 키** `~/.config/my_os/keys/mykey.secret`: 서명할 때만 써요. 일부러 **프로젝트 폴더 밖**에 만들어요. 프로젝트를 zip으로 묶거나 git에 올려도 따라가지 않게요. 나만 읽을 수 있게(권한 600) 만들어요. 잃어버리면 같은 키로 다시 서명할 수 없으니 따로 백업해 두세요. 누가 이 파일을 가져가면 내 OS가 믿는 패키지를 만들 수 있어요.
- **공개 키** `keys/mykey.pub`: 남에게 보여 줘도 돼요. 다음 `cargo build` 때 OS 이미지에 들어가요.
- **id**: 공개 키의 SHA-256 앞 8바이트예요. 사람이 키를 알아보는 이름표예요.

그다음은 9단계와 같아요. 다만 `cargo build`를 키를 만든 **뒤에** 해야 이미지가 그 키를 믿어요.

```
# 터미널 1
cargo build                             # keys/mykey.pub가 이미지의 /etc/pkg/keys/에 들어가요
python3 tools/pkgtool.py all            # 패키지와 색인을 만들고 mykey로 서명해요
python3 tools/pkgtool.py verify repo    # (선택) 서명과 지문이 모두 맞는지 내 컴퓨터에서 검사
python3 tools/pkgtool.py serve repo

# 터미널 2
cargo run
```

OS 안에서:

```
pkg key list                  # mykey  687b08e1b97c71e4  built into the OS image
pkg update                    # signature ok: signed by mykey (...)
pkg install motd
pkg info motd                 # checked by : index serial ..., signed by mykey (...)
```

9단계 때 디스크에 받아 둔 색인은 서명이 없어서 "run: pkg update"라고 나와요. `pkg update`를 한 번 하면 돼요. 이미 설치한 패키지는 그대로예요.

## 서명은 이렇게 생겼어요

공개 키 파일 `keys/mykey.pub`:

```
my_os public key 1
name: mykey
id: 687b08e1b97c71e4
key: 14c729daa306671c888f8ed6dab9848c2b1278176ba17fb9519487df61d0e39f
```

서명 파일 `repo/INDEX.sig` (키를 바꾸는 중이라 두 키로 서명한 예):

```
my_os signature 1
file: INDEX
# signed by mykey
key: 687b08e1b97c71e4
sig: 9a8677479df9919a549a15bd7ade2106576c59948d2c8deddd7af4279ecc64e7bf620e8474b4c1265ade911e3efd3fdcd92d41dfc4670e9427ed18e26cd5c206
# signed by newkey
key: 9edeefaf31b46b80
sig: 508adfa8f6c238dc3c1df7ad48b2408e33fd98a6b511ea681c4e4bf4532ed89aaa521dd9c983b16173adaf7bf7e018ef75ee2303368dbecaef757b66a5d7150e
```

서명하는 메시지는 파일 내용 그대로가 아니라 **문맥 + 내용**이에요. 색인은 `"my_os signed INDEX v1\0"`, 패키지는 `"my_os signed package v1\0"`을 앞에 붙여요. 이렇게 나눠 두면 패키지에 한 서명을 떼어다 색인의 서명인 척 쓸 수 없어요.

색인 맨 위에는 일련번호가 있어요. `pkgtool.py index`는 지금 시각(초)과 "예전 번호 + 1" 중 큰 값을 써서 언제나 커지게 해요.

```
# my_os package index, made by tools/pkgtool.py. one package per line:
# name|version|file|size|sha256|depends|description
serial: 1797059950
banner|1.0.0|banner-1.0.0.mpk|17122|de9427ff...|...
```

## OS는 이렇게 확인해요

`pkg update`:

1. `/INDEX`와 `/INDEX.sig`를 받아요. `.sig`가 없으면(404) "not signed. refused".
2. 믿는 키를 모아요: `/etc/pkg/keys/*.pub`(이미지) + `/disk/var/pkg/keys/*.pub`(`pkg key add`). 키 파일의 id가 키와 맞는지, 쓸 수 있는 Ed25519 점인지도 봐요.
3. `.sig`의 서명 중 **믿는 키의 것**을 확인해요. 하나라도 맞으면 통과. 믿는 키의 서명이 틀렸으면 "does NOT match", 믿는 키의 서명이 아예 없으면 "signed only by key(s) this OS does not trust".
4. 그다음에야 색인을 읽어요(서버가 준 내용을 하나라도 믿기 전에 서명부터).
5. 이미 받아 둔 색인보다 `serial`이 작으면 거절해요.
6. `/disk/var/pkg/index`와 `index.sig`를 함께 저장해요. `search`, `install` 같은 명령이 색인을 읽을 때마다 서명을 다시 확인해요. 디스크의 파일이 바뀌었을 수도 있으니까요.

![위조한 색인과 바뀐 패키지 파일은 서명이 맞지 않아 거절](screenshots/10-stage10-forged-index.png)

`pkg install NAME`은 9단계와 같아요. 받은 파일의 크기와 SHA-256이 (서명된) 색인과 맞아야 해요.

`pkg install FILE.mpk`는 `FILE.mpk.sig`를 읽어 패키지 자체의 서명을 확인한 뒤에 CRC-32와 구조를 검사해요.

`pkg repo IP PORT`로 저장소를 바꾸면 받아 둔 색인을 지워요. 일련번호는 저장소마다 따로라서, 다른 저장소의 색인과 비교하면 안 되니까요.

Ed25519 계산 자체는 [`ed25519-compact`](https://crates.io/crates/ed25519-compact) 크레이트(의존성 없음, `no_std`)가 해요. 암호 계산은 직접 짜면 아주 미묘하게 틀리기 쉬워서(작은 차수의 점, 정규화되지 않은 `s` 같은 함정), OS 안에서는 많이 쓰이고 검토된 구현을 빌려 왔어요. `default-features = false`로 `std`와 난수 없이 확인 기능만 쓰고, `opt_size`로 미리 계산한 표를 줄였어요(`pkg`가 298 KiB → 126 KiB. 램디스크 파일 하나의 한계가 256 KiB예요). 내 컴퓨터 쪽 `tools/myos_ed25519.py`는 RFC 8032의 참고 구현을 옮긴 거예요. `python3 tools/pkgtool.py selftest`가 RFC의 시험 값으로 검사하고, 이 단계를 만들면서 무작위 키·메시지 200개로 파이썬 `cryptography` 라이브러리와 공개 키와 서명이 바이트 단위로 같은 것도 확인했어요.

## 내 패키지에 서명하기

`build`, `index`, `all`이 저절로 서명해요. 어느 키로 할지는 이 순서로 정해요.

1. `--key NAME` (여러 번 줄 수 있어요: `--key oldkey --key newkey`)
2. 환경 변수 `MYOS_PKG_KEY` (쉼표로 여럿)
3. `~/.config/my_os/keys/`에 비밀 키가 하나뿐이면 그것

```
python3 tools/pkgtool.py build packages/hello2       # repo/hello2-1.0.0.mpk + .mpk.sig
python3 tools/pkgtool.py index repo                  # repo/INDEX + INDEX.sig (serial이 올라가요)
python3 tools/pkgtool.py inspect repo/hello2-1.0.0.mpk
python3 tools/pkgtool.py verify repo                 # 전부 검사. 문제가 있으면 BAD로 알려 줘요
python3 tools/pkgtool.py sign repo/old.mpk           # .sig만 다시 만들기
python3 tools/pkgtool.py keys                        # 내 공개 키, 비밀 키 목록
```

**패키지 파일을 따로 옮겨 깔 때는 `.sig`도 같이** 옮겨야 해요.

```
http 10.0.2.2 8080 /hello2-1.0.0.mpk -o /disk/h.mpk
http 10.0.2.2 8080 /hello2-1.0.0.mpk.sig -o /disk/h.mpk.sig
pkg install /disk/h.mpk
```

## 키 바꾸기와 다른 사람의 키

**키를 바꾸고 싶을 때** (예: 옛 키를 너무 오래 썼거나, 새 컴퓨터로 옮길 때):

1. `python3 tools/pkgtool.py keygen newkey`
2. 한동안 두 키로 서명해요: `python3 tools/pkgtool.py all --key mykey --key newkey`
3. `cargo build`로 새 이미지에 두 공개 키를 다 넣어요. 이미 쓰는 OS에는 `pkg key add`로 newkey를 더해요.
4. 모든 OS가 newkey를 믿게 되면 `keys/mykey.pub`를 지우고 다시 빌드, 서명도 `--key newkey`로만.

**비밀 키를 잃어버렸거나 남에게 넘어갔을 때**: 그 키의 `.pub`를 `keys/`에서 지우고 다시 빌드하세요. `pkg key add`로 더한 키라면 `pkg key remove ID`. 그 키로 서명한 것은 그 순간부터 모두 거절돼요.

**다른 사람의 저장소를 믿고 싶을 때**: 그 사람의 공개 키 파일을 받아서 `pkg key add FILE.pub`. OS가 id를 보여 주면, **그 사람이 따로(메신저, 직접 만나서) 알려 준 id와 같은지 눈으로 비교**한 다음에만 `y`를 누르세요. 공개 키를 저장소에서 같이 받으면 그 저장소를 가로챈 사람이 자기 키를 줄 수도 있어요. 지문 비교가 그걸 막는 유일한 단계예요.

## 자동 테스트 (69개)

```
python3 tools/run_tests.py            # BIOS
python3 tools/run_tests.py uefi       # UEFI
python3 tools/run_tests.py --shots 사진폴더
```

테스트는 `target/test-keys/`에 시험용 키 세 개를 새로 만들고, `MYOS_PKG_KEYS`로 그 중 `test-main`만 이미지에 구워 넣어요(내 `keys/`와 `~/.config/my_os/keys`는 건드리지 않아요). 저장소는 일곱 개를 띄워요.

| 저장소 | 무엇 | 기대하는 결과 |
|---|---|---|
| `test-repo` | test-main으로 서명 (serial 1000) | 받아요 |
| `test-repo2` | 새 버전들, test-main과 test-other **두 키**로 서명 (serial 2000) | 받아요 (믿는 키 하나만 맞으면 돼요) |
| `test-repobad` | games의 한 바이트를 바꿈, 색인과 서명은 그대로 | 색인은 받고 games는 SHA-256으로 거절 |
| `test-repoforged` | games를 가짜로 바꾸고 **색인의 크기와 지문도 고쳐 씀**, 서명은 옛것 | 색인부터 "does NOT match"로 거절 |
| `test-repounsigned` | `INDEX.sig` 없음 | "not signed"로 거절 |
| `test-repoevil` | 믿지 않는 test-evil 키로 서명 | "does not trust"로 거절 |
| `test-reponew` | test-other로만 서명 (serial 3000) | 처음엔 거절, `pkg key add` 뒤에 받아요 |

10단계에서 더한 시험: 이미지에 구운 키가 `pkg key list`에 보이는지, `update`가 서명자와 serial을 알려 주는지, `.sig` 없는 파일 거절, 바뀐 패키지 파일과 그 원래 서명 거절, 위조한 색인 거절과 아무것도 저장하지 않았는지, 서명 없는 저장소 거절, 남의 키로 서명한 저장소와 파일 거절, 바르게 서명한 파일은 설치, **되돌리기**(같은 저장소가 serial 1000짜리 진짜 옛 색인을 내밀면 거절, 같은 번호는 통과), `pkg key add`에서 `n`이면 안 더하고 `y`면 더하기, 더한 키로 새 저장소 받기, 이미지에 구운 키는 지울 수 없음, 재부팅 뒤에도 더한 키가 남는지, `pkg key remove` 뒤에는 저장해 둔 색인도 믿지 않는지.

9단계 테스트 가운데 바뀐 것이 두 가지 있어요. 깨진 로컬 파일(CRC-32) 시험은 이제 `.sig`가 있어야 CRC 검사까지 가서, `.sig`가 없을 때의 거절과 `.sig`가 있을 때의 CRC 거절 두 개로 나눴어요. "motd를 지운 뒤 banner를 필요로 하는 패키지가 없다"는 시험은, 10단계 시험에서 games(banner가 필요)를 설치하게 되어 "motd가 더는 필요로 하지 않는다"로 고쳤어요.

![키 바꾸기: 처음엔 거절, pkg key add로 id를 확인하고 y, 그다음 받아요](screenshots/10-stage10-key-add.png)

## 지금의 한계 (10단계)

- **사용자와 권한이 없어요.** 서명은 "네트워크로 온 것"을 지켜요. OS 안에서 도는 프로그램은 누구나 `/disk/var/pkg/keys/`에 키를 쓰거나 `/disk/bin`에 파일을 바로 쓸 수 있어요. 진짜 OS는 이런 곳을 관리자만 쓰게 막아요.
- **색인에 유효 기간이 없어요.** OS에 믿을 만한 시계(RTC)를 아직 안 읽어서, "이 색인은 7일 뒤 만료" 같은 걸 못 해요. 그래서 공격자가 **새 색인이 나온 걸 숨기고** 예전(하지만 내가 받은 것보다 새거나 같은) 색인을 계속 주는 "얼려 두기"는 막지 못해요. 되돌리기(더 옛것)는 막아요.
- **키를 거둬들이는 목록(revocation)이 없어요.** 키를 빼려면 이미지를 다시 빌드하거나 `pkg key remove`를 손으로 해야 해요.
- **키마다 할 수 있는 일을 나누지 않아요.** 믿는 키는 어떤 패키지든 서명할 수 있어요(Debian이나 TUF처럼 "이 키는 이 저장소만" 같은 제한이 없어요).
- **서명은 HTTPS를 대신하지 않아요.** 내용이 바뀌지 않았다는 건 보장하지만, 무엇을 받는지는 여전히 다른 사람이 볼 수 있어요.
- **`pkgtool.py`의 서명 계산은 실행 시간이 일정하지 않아요(상수 시간 아님).** 내 컴퓨터에서 내가 서명하는 데는 괜찮지만, 남의 요청을 받아 서명하는 서버로 쓰면 안 돼요. 또 비밀 키 파일은 암호로 잠그지 않았어요. 내 컴퓨터의 계정을 잘 지키세요.
- 진짜 하드웨어, `pkg upgrade` 도중 꺼짐(저널 없음) 같은 9단계까지의 한계는 그대로예요.

## 다음에 해 볼 만한 것

- **그래픽:** 픽셀 그리기, 이중 버퍼, PS/2 마우스, 창. 7단계에서 프레임버퍼를 이미 받아 뒀어요.
- **셸 다듬기:** 따옴표, `2>`, `$?`, `&&`, 명령 기록.
- **시계(RTC)와 색인 만료:** CMOS 시계를 읽고, 색인에 "유효 기간"을 넣어 얼려 두기 공격도 막기.
- **설치 저널:** 도중에 꺼져도 깨끗하게 되돌리기.

## 파일 설명 (10단계에서 바뀐 것)

| 파일 | 하는 일 |
|---|---|
| `user/src/bin/pkg/sign.rs` | **서명 확인** (새 파일): 키 파일·서명 파일 읽기, 믿는 키 모으기, Ed25519 확인 |
| `user/src/bin/pkg/main.rs` | `update`의 서명·serial 확인, 저장한 색인 다시 확인, `pkg key`, 파일 설치의 `.sig` |
| `user/src/bin/pkg/format.rs` | 색인의 `serial:` 줄 |
| `user/Cargo.toml`, `user/Cargo.lock` | `ed25519-compact` 2.6 (`default-features = false`, `opt_size`) |
| `build.rs` | `keys/*.pub`(또는 `MYOS_PKG_KEYS`)를 `/etc/pkg/keys/`에. `.secret`은 절대 넣지 않고 경고 |
| `tools/myos_ed25519.py` | **Ed25519** (RFC 8032 참고 구현, 새 파일) |
| `tools/pkgtool.py` | `keygen`, `sign`, `verify`, `keys`, `selftest`, 저절로 서명, `serial` |
| `tools/run_tests.py` | 시험용 키와 저장소, 서명 테스트 23개 |
| `kernel/src/console.rs` | 화면 윗줄 "stage 10" |
| `rootfs/README.txt` | 10단계 안내 |
| `.gitignore` | `*.secret` |

`keys/`는 비어 있는 채로 나눠 줘요. 키는 각자 `keygen`으로 만들어야 해요. `repo/`, `target/`도 zip에는 없어요.

---

아래부터는 9단계 README예요. 9단계 기능은 10단계에서도 모두 돼요. 다만 이제 `pkgtool.py all` 전에 **키를 먼저 만들고 `cargo build`를 해야** 하고(위 "처음 한 번"), 파일에서 깔 때는 `.sig`도 함께 있어야 해요.

## 9단계: 패키지 관리자

8단계까지는 OS에 들어가는 프로그램을 빌드할 때 램디스크에 다 구워 넣었어요. 9단계에서는 **패키지 관리자**를 만들었어요. 프로그램과 데이터를 묶은 패키지를 내 컴퓨터의 작은 서버에 올려 두면, OS 안의 `pkg`가 **우리 OS의 TCP로** 받아서 확인하고 `/disk`에 풀어요. 디스크에 들어가니 껐다 켜도 남아요.

```
my_os:/$ pkg update
fetching http://10.0.2.2:8080/INDEX ... 7 packages available
my_os:/$ pkg install motd
will install 4 package(s), 56 KiB: sayings 1.0.0 fortune 1.0.0 banner 1.0.0 motd 1.0.0
[1/4] sayings 1.0.0: downloading 907 bytes ... sha256 ok, installed (2 files)
[2/4] fortune 1.0.0: downloading 21604 bytes ... sha256 ok, installed (1 file)
[3/4] banner 1.0.0: downloading 17122 bytes ... sha256 ok, installed (1 file)
[4/4] motd 1.0.0: downloading 17166 bytes ... sha256 ok, installed (1 file)
done.
my_os:/$ motd
my_os:/$ pkg remove fortune
pkg: cannot remove fortune: motd needs it (remove that first)
```

- **패키지 형식 `.mpk`**: 머리(마법 글자, 버전, 항목 수, 몸통 길이, 몸통 CRC-32) 뒤에 파일들을 차례로 붙인 묶음이에요. 첫 파일은 언제나 `MANIFEST`(이름, 버전, 설명, 의존성)예요.
- **저장소 색인 `INDEX`**: 패키지마다 한 줄. 버전, 파일 이름, 크기, **SHA-256**, 의존성, 설명이 들어 있어요. 받은 파일이 색인과 다르면 깔지 않아요.
- **`pkg`** (OS 안): `update`, `search`, `info`, `install`, `remove`, `list`, `upgrade`, `repo`, `help`. 의존성을 따라가서 필요한 순서대로 깔고, 다른 패키지가 필요로 하는 패키지는 지우지 않아요. 순환 의존성, 저장소에 없는 의존성, 깨진 파일, 남의 파일 덮어쓰기는 거절해요.
- **`tools/pkgtool.py`** (내 컴퓨터): 조리법(`packages/<이름>/package.txt`)으로 패키지를 만들고, 색인을 만들고, 패키지 안을 보여 주고, 저장소를 HTTP로 내놓아요. 파이썬 표준 라이브러리만 써요.
- **셸이 `/disk/bin`에서도 프로그램을 찾아요.** `/bin`에 없으면 `/disk/bin`을 봐요. 그래서 설치한 프로그램을 이름만 쳐서 돌려요.
- **사용자 힙 (`sbrk`, 43번 시스템 호출)**: `pkg`는 패키지를 통째로 메모리에 받아 SHA-256을 계산해야 해서, 사용자 프로그램도 메모리를 늘릴 수 있게 했어요. 덕분에 사용자 프로그램에서 `Vec`, `String`을 써요.
- **보기 패키지 7개** (모두 이 단계에서 새로 썼어요): `sayings`(글 모음), `fortune`(한마디, sayings 필요), `banner`(큰 글자), `motd`(오늘의 인사, fortune과 banner 필요), `calc`(계산기), `view`(쪽 넘기며 읽기), `games`(숫자 맞히기, banner 필요).
- **`http ... -o 파일`**: 6단계의 `http` 명령이 받은 내용을 파일로 저장할 수 있어요.

8단계까지의 모든 기능은 그대로예요. 예전 21개 테스트를 포함해 자동 테스트 46개가 BIOS와 UEFI에서 모두 통과했어요.

![9단계: pkg update, search, 의존성까지 깔기, motd 실행](screenshots/09-stage9-pkg-install.png)

## 9단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| `sbrk` 시스템 호출(43번), 프로세스마다 힙 끝 기억 | `kernel/src/syscall.rs`, `process.rs`, `task.rs` | `pkg`가 돌아가는 것 자체 |
| 사용자 힙(GlobalAlloc), 파일 도우미, HTTP 받기 | `user/src/heap.rs`, `files.rs`, `httpget.rs` (새 파일) | |
| 패키지 관리자 | `user/src/bin/pkg/` (`main.rs`, `format.rs`, `sha256.rs`, 새 파일) | `pkg help` |
| `/disk/bin`에서 프로그램 찾기 | `user/src/bin/shell.rs` | `pkg install calc` 다음 `calc 1+2` |
| `http -o 파일` | `user/src/bin/http.rs` | `http 10.0.2.2 8080 /INDEX -o /disk/i.txt` |
| 보기 프로그램 6개 | `user/src/bin/fortune.rs`, `banner.rs`, `motd.rs`, `calc.rs`, `view.rs`, `guess.rs` | 패키지로만 깔려요 |
| 패키지 조리법과 데이터 | `packages/` (새 폴더) | |
| 패키지 만들기, 색인, 서버 | `tools/pkgtool.py` (새 파일) | `python3 tools/pkgtool.py all` |
| 패키지 테스트 25개 추가 | `tools/run_tests.py` | `python3 tools/run_tests.py` |

## 패키지 파일 `.mpk`는 이렇게 생겼어요

숫자는 모두 리틀 엔디언이에요.

```
 0        8      10     12          16          20          24
 ┌────────┬──────┬──────┬───────────┬───────────┬───────────┐
 │MYOSPKG1│ 버전 │항목수│ 몸통 길이 │몸통 CRC-32│ 예비 (0)  │   머리 24바이트
 └────────┴──────┴──────┴───────────┴───────────┴───────────┘
 ┌───┬──────────┬─────────┬────────────────────────────┐
 │ 8 │ MANIFEST │ 내용길이│ name: motd                 │   항목 1 (언제나 MANIFEST)
 │   │          │  (u32)  │ version: 1.0.0             │
 │   │          │         │ description: ...           │
 │   │          │         │ depends: fortune, banner   │
 ├───┼──────────┼─────────┼────────────────────────────┤
 │ 8 │ bin/motd │ 17008   │ (ELF 프로그램)              │   항목 2
 ├───┼──────────┼─────────┼────────────────────────────┤
 │...│          │         │                            │   ...
 └───┴──────────┴─────────┴────────────────────────────┘
  경로 길이(u8) | 경로 | 내용 길이(u32) | 내용
```

- **경로는 `/disk` 기준**이에요(`bin/motd` → `/disk/bin/motd`). 풀기 전에 경로를 검사해요. `..`, `/`로 시작, `var/`(패키지 관리자 자리), 28글자 넘는 부분, 영문자·숫자·`.`·`_`·`-` 밖의 글자는 거절해요. 이상한 패키지가 `/disk` 밖이나 설치 기록을 건드리지 못하게 하려는 거예요.
- **CRC-32**는 파일 자체가 깨졌는지 봐요. 저장소 없이 파일 하나를 깔 때(`pkg install /disk/x.mpk`)도 확인할 수 있어요.
- **SHA-256**은 색인에 있어요. 받은 파일의 SHA-256이 색인과 다르면 "다운로드가 깨졌다"고 보고 하나도 깔지 않아요. CRC-32는 우연히 깨진 것만 잘 잡고, SHA-256은 일부러 바꾼 것도 색인과 다르면 잡아요.

의존성은 `depends: fortune, banner`처럼 쉼표로 쓰고, `sayings>=1.0`처럼 **최소 버전**을 붙일 수 있어요. 버전은 숫자를 점으로 이은 것(최대 4칸)이고 칸마다 숫자로 비교해요(`1.10.0`이 `1.9.0`보다 커요).

## 저장소 색인 `INDEX`

`pkgtool.py`가 `repo/` 안의 `.mpk`를 모두 읽어 만들어요. 한 줄에 패키지 하나이고, `#`로 시작하는 줄은 설명이에요.

```
# 이름|버전|파일|크기|sha256|의존성|설명
fortune|1.0.0|fortune-1.0.0.mpk|21604|e84e4341...|sayings>=1.0|prints a random saying
motd|1.0.0|motd-1.0.0.mpk|17166|861cc6f5...|fortune,banner|message of the day: a big title and a saying
```

`pkg update`는 이 파일을 `GET /INDEX`로 받아 `/disk/var/pkg/index`에 저장해요. `search`, `info`, `install`은 모두 이 사본을 봐요. 저장소 주소는 `/disk/var/pkg/repo`에 있고 기본은 `10.0.2.2 8080`이에요(`pkg repo IP PORT`로 바꿔요).

## 설치는 이렇게 해요

`pkg install motd`를 치면:

1. **계획 세우기 (의존성 풀기)**: 색인에서 motd를 찾고, 의존성을 깊이 우선으로 따라가요. 의존성을 먼저 목록에 넣고 자기를 나중에 넣어서(후위 순서) **필요한 것이 언제나 먼저** 깔려요.
   ```
   motd ──┬── fortune ── sayings>=1.0
          └── banner
   깔 순서: sayings, fortune, banner, motd
   ```
   - 지금 따라가는 길(스택)에 같은 이름이 또 나오면 **순환**이에요: `dependency cycle: loop-a -> loop-b -> loop-a`.
   - 색인에 없는 의존성은 거절해요: `lonely needs 'ghost', which is not in the repository`.
   - 이미 깔려 있고 최소 버전을 만족하는 의존성은 건너뛰어요. 버전이 모자라면 색인의 새 버전을 계획에 넣어요.
   - 내가 고른 패키지가 이미 최신이면 `already installed (newest)`예요.
2. **받기와 확인**: 계획 순서대로 `GET /파일이름.mpk`를 해요. 1 MiB까지 메모리에 받고, **크기와 SHA-256을 색인과 비교**해요.
3. **풀기와 검사**: 머리, CRC-32, 항목 구조, 경로를 검사하고, MANIFEST의 이름과 버전이 색인과 같은지 봐요. 의존성이 정말 깔려 있는지도 다시 봐요.
4. **충돌 검사**: 깔 파일이 **다른 패키지 것**이면 거절해요. 어느 패키지 것도 아닌 파일(내가 직접 만든 `/disk/bin/calc` 같은 것)이 있어도 덮어쓰지 않고 거절해요: `already exists and is not from any package. move it away first`.
5. **쓰기**: 필요한 디렉터리를 만들고 파일을 써요. 업그레이드면 새 버전에 없는 옛 파일을 지워요.
6. **기록 남기기**: 마지막에 `/disk/var/pkg/installed/<이름>`에 매니페스트와 깐 파일 목록(`file: bin/motd`)을 쓰고 디스크를 `sync`해요. 기록을 맨 끝에 쓰니까, 기록이 있으면 파일도 다 있다는 뜻이에요.

**지우기** (`pkg remove`)는 설치 기록을 모두 읽어 이 패키지를 필요로 하는 패키지가 있으면 거절해요. 없으면 기록에 있는 파일을 지우고, 비게 된 디렉터리(맨 위 `bin`, `share` 같은 것은 빼고)를 지우고, 기록을 지워요.

**올리기** (`pkg upgrade`)는 색인보다 버전이 낮은 설치된 패키지를 모두 모아 같은 계획 세우기에 넣어요. 그래서 `sayings`와 `fortune`을 함께 올리면 `sayings`가 먼저 올라가요.

![9단계: 깨진 패키지 거절, 내 파일을 덮어쓰지 않기, upgrade, 순환 의존성](screenshots/10-stage9-upgrade.png)

## 사용자 힙: `sbrk`

```
사용자 주소 공간 (9단계)
0x0000_0080_0000_0000  프로그램 (ELF)
0x0000_0090_0000_0000  힙 시작 ── sbrk로 위로 늘어나요 (최대 16 MiB)
            ...
            스택 (위에서 아래로)
```

`sbrk(n)`은 힙 끝을 n바이트 늘리고 **예전 끝**을 돌려줘요(`sbrk(0)`은 지금 끝 보기). 커널은 새 페이지에 0으로 채운 프레임을 붙여요(사용자, 쓰기 가능, 실행 금지). 메모리가 모자라면 붙인 것을 되돌리고 실패를 돌려줘요. `fork`하면 자식은 부모의 힙 끝을 물려받고, 페이지는 다른 메모리처럼 copy-on-write로 나눠 써요.

사용자 쪽 `ulib::heap`은 `GlobalAlloc`을 구현한 작은 할당기예요. 빈 덩어리를 주소 순 목록으로 두고 처음 맞는 것을 쓰고(first fit), 돌려받으면 이웃과 합쳐요. 모자라면 `sbrk`로 64 KiB 이상씩 늘려요.

## 해 보기: 패키지 서버 띄우고 깔기

**이 폴더(맨 위 Cargo.toml이 있는 곳)에서** 터미널 두 개를 써요.

```
# 터미널 1: 빌드하고 패키지와 색인을 만든 다음 서버 띄우기
cargo build
python3 tools/pkgtool.py all            # packages/ → repo/*.mpk, repo/INDEX
python3 tools/pkgtool.py serve repo     # 127.0.0.1:8080. Ctrl+C로 멈춰요

# 터미널 2: OS 켜기
cargo run                               # 또는 cargo run -- bios
```

QEMU의 사용자 네트워크에서는 OS가 `10.0.2.2`로 보내면 내 컴퓨터의 `127.0.0.1`로 가요. 그래서 서버는 `127.0.0.1`에만 열려 있어도 되고, 바깥 인터넷이나 다른 컴퓨터에는 보이지 않아요. OS 안에서:

```
pkg update                    # 색인 받기
pkg search                    # 전부 보기 (pkg search game 처럼 거르기)
pkg info motd                 # 자세히
pkg install motd              # 의존성까지 4개
motd                          # 큰 제목과 오늘의 한마디
fortune -c                    # 글이 몇 개인지 (13)
pkg install calc view games
calc (1+2)^10 % 7             # 4. 그냥 calc 치면 대화식
view /disk/share/doc/calc.txt # q로 끝, /단어로 찾기
guess                         # 숫자 맞히기
pkg list
pkg remove fortune            # 거절: motd가 필요로 해요
pkg remove motd
shutdown                      # 다시 켜도 pkg list가 그대로예요
```

8080번이 이미 쓰이고 있으면 `serve repo --port 8099`로 띄우고 OS에서 `pkg repo 10.0.2.2 8099`를 치세요.

## 내 패키지 만들기

1. 프로그램이 필요하면 `user/src/bin/<이름>.rs`를 만들어요(보기: `user/src/bin/fortune.rs`). `user/` 아래 `bin`은 저절로 빌드돼요. `/bin`(램디스크)에도 넣고 싶을 때만 `build.rs`의 `PROGRAMS`에 이름을 넣으세요. 패키지 전용이면 넣지 마세요.
2. `packages/<이름>/package.txt` 조리법을 써요.
   ```
   # hello2: 내가 만든 첫 패키지
   name: hello2
   version: 1.0.0
   description: says hello from a package
   depends: banner, sayings>=1.0
   file: bin/hello2 <- @hello2                 # @이름 = 빌드한 사용자 프로그램
   file: share/doc/hello2.txt <- hello2.txt    # 그 밖은 조리법 폴더 기준 파일
   ```
   이름은 영어 소문자·숫자·`-`로 20글자까지예요. 데이터 파일은 프로그램 없이 패키지가 될 수 있어요(`packages/sayings`).
3. 만들고 확인하고 색인을 다시 만들어요.
   ```
   cargo build
   python3 tools/pkgtool.py build packages/hello2     # repo/hello2-1.0.0.mpk
   python3 tools/pkgtool.py inspect repo/hello2-1.0.0.mpk
   python3 tools/pkgtool.py index repo
   ```
   `all`을 치면 `packages/`의 모든 조리법을 다시 만들고 색인까지 만들어요. 새 버전을 내려면 `version:`을 올리거나 `build ... --version 1.1.0`을 쓰고, 색인을 만든 다음 OS에서 `pkg update`, `pkg upgrade`를 치세요.

서버 없이 파일 하나로도 깔 수 있어요: `http 10.0.2.2 8080 /hello2-1.0.0.mpk -o /disk/h.mpk` 다음 `pkg install /disk/h.mpk`. 이때는 색인의 SHA-256이 없어서 CRC-32와 구조만 확인해요.

## 자동 테스트 (46개)

```
python3 tools/run_tests.py            # BIOS
python3 tools/run_tests.py uefi       # UEFI
python3 tools/run_tests.py --shots 사진폴더
```

8단계의 21개에 패키지 테스트 25개를 더했어요. 스크립트가 직접 패키지를 만들고 내 컴퓨터의 빈 포트에 서버 세 개를 띄워요(정상 저장소, 새 버전과 순환·없는 의존성이 든 저장소, 한 바이트를 바꾼 깨진 저장소). 확인하는 것: `pkg update`, `search`, 의존성까지 4개 설치와 순서, 설치한 프로그램 실행(`motd`, `fortune`, `calc`), `list`, 다른 패키지가 필요로 할 때 지우기 거절, 깨진 다운로드 거절(SHA-256), 깨진 파일 거절(CRC-32), 어느 패키지 것도 아닌 파일 덮어쓰지 않기, `upgrade`(의존성 먼저), 순환 의존성과 없는 의존성 거절, 그리고 **재부팅한 뒤에도 설치 기록과 프로그램이 남는지**, 재부팅 뒤 `remove`와 "command not found". 이 단계를 만들면서 BIOS와 UEFI에서 모두 46개 통과를 확인했어요.

![재부팅한 뒤: pkg list가 그대로, motd 실행, 지우고 나면 command not found](screenshots/11-stage9-after-reboot.png)

## 시스템 호출 (9단계에서 늘어난 것)

| 번호 | 이름 | 인자 | 돌려주는 것 |
|---|---|---|---|
| 43 | `sbrk` | 늘릴 바이트 수(0이면 보기만) | 예전 힙 끝, 실패하면 음수 |

## 지금의 한계 (9단계)

- **서명이 없어요.** SHA-256은 "받은 파일이 색인과 같다"만 보여 줘요. 색인과 패키지를 둘 다 바꿀 수 있는 사람(서버를 차지하거나 중간에서 가로챈 사람)은 막지 못해요. 진짜 패키지 관리자는 색인에 서명하고 OS에 공개 키를 넣어 둬요.
- **HTTPS가 아니라 그냥 HTTP예요.** 우리 TCP 위에 TLS가 없어요. 그래서 QEMU 안 네트워크(10.0.2.2)에서만 쓰도록 만들었어요.
- **설치가 한 번에 되거나 안 되거나(원자적)가 아니에요.** 파일을 쓰는 도중 꺼지면 기록 없는 파일이 남을 수 있어요. 다음 설치 때 "어느 패키지 것도 아닌 파일"로 거절되니 손으로 지워야 해요. 저널이 없어요.
- **버전 조건은 `>=`뿐이에요.** 고정(`=`), 상한(`<`), 내리기(downgrade), 같은 기능을 하는 다른 패키지(provides) 같은 건 없어요. 색인에는 패키지마다 버전 하나만 있어요.
- **패키지는 통째로 메모리에 받아요.** 한 패키지 최대 1 MiB, 파일 하나 최대 268 KiB(MyFS 한계), 디스크 전체 4 MiB예요.
- **공유 라이브러리가 없어요.** 프로그램마다 ulib를 품고 있어요(17~22 KiB). 의존성은 "다른 프로그램을 불러 쓰거나 데이터를 읽는다"는 뜻이에요(motd가 banner와 fortune을 실행).
- **쓰지 않게 된 의존성을 저절로 지우지 않아요**(autoremove 없음). `pkg remove motd` 뒤에도 fortune, banner는 남아요.
- **사용자 힙은 커널에 돌려주지 않아요.** 늘리기만 하고, 프로그램이 끝날 때 한꺼번에 돌아가요. 최대 16 MiB.
- 서버는 파이썬 `http.server`로 만든 시험용이에요. 내 컴퓨터 안(`127.0.0.1`)에서만 쓰세요.
- 이어진 한계(8단계까지): 시그널은 끝내기뿐, 따옴표와 변수 없는 셸, 8259 PIC, 글자만 그리는 화면, 저널링 없는 디스크, CPU 하나.

## 다음에 해 볼 만한 것

- **서명:** 색인에 Ed25519 서명을 붙이고 OS에 공개 키를 넣어 두기. SHA-256은 이미 있으니 서명 확인만 더하면 돼요.
- **셸 다듬기:** 따옴표, `2>`, `$?`, `&&`, 명령 기록. 이제 사용자 힙이 있어서 훨씬 쉬워요.
- **설치 저널:** "이 패키지를 깔기 시작함"을 먼저 적어 두고, 켤 때 끝나지 않은 설치를 치우기.
- **그래픽:** 픽셀 그리기, 마우스, 창.

## 파일 설명 (9단계에서 바뀐 것)

| 파일 | 하는 일 |
|---|---|
| `kernel/src/syscall.rs` | `sbrk`(43번), fork할 때 힙 끝 물려주기 |
| `kernel/src/process.rs` | 힙 자리(`HEAP_START`, `HEAP_MAX`), 새 프로세스의 힙 끝 |
| `kernel/src/task.rs` | `UserInfo.heap_end` |
| `user/src/heap.rs` | **사용자 힙 할당기** (새 파일) |
| `user/src/files.rs` | 파일 통째로 읽고 쓰기, 디렉터리 만들기, 이름 목록 (새 파일) |
| `user/src/httpget.rs` | HTTP/1.0 GET으로 받기, 크기 검사 (새 파일) |
| `user/src/bin/pkg/main.rs` | **패키지 관리자**: 명령, 의존성 풀기, 설치, 지우기, 설치 기록 |
| `user/src/bin/pkg/format.rs` | `.mpk`, MANIFEST, INDEX 읽기, 버전 비교, 경로 검사, CRC-32 |
| `user/src/bin/pkg/sha256.rs` | SHA-256 (직접 구현) |
| `user/src/bin/fortune.rs`, `banner.rs`, `motd.rs`, `calc.rs`, `view.rs`, `guess.rs` | 패키지로 나눠 주는 보기 프로그램 |
| `user/src/bin/shell.rs` | `/disk/bin`에서도 프로그램 찾기, 도움말 |
| `user/src/bin/http.rs` | `-o 파일`로 저장 |
| `packages/*/package.txt` | 보기 패키지 7개의 조리법, `packages/sayings`의 글 모음 |
| `tools/pkgtool.py` | **패키지 만들기, 색인, 살펴보기, 서버** (새 파일) |
| `tools/run_tests.py` | 패키지 테스트 25개 추가 |
| `build.rs` | `pkg`를 `/bin`에 넣기 |
| `rootfs/README.txt`, `rootfs/docs/syscalls.txt` | 9단계 안내, 시스템 호출 목록 |

`repo/`는 `pkgtool.py all`이 만드는 폴더라서 zip에는 넣지 않았어요. 위 "해 보기"처럼 한 번 만들면 돼요.

---

아래부터는 8단계 README예요. 8단계 기능은 9단계에서도 모두 그대로 돼요.

## 8단계: fork, exec, 파이프

7단계까지의 셸은 프로그램을 `spawn` 한 번으로 띄우고 끝날 때까지 기다리는 게 전부였어요. 8단계에서는 유닉스가 50년 동안 써 온 방법을 그대로 만들었어요. **`fork`로 프로세스를 복제하고, `exec`로 다른 프로그램이 되고, `wait`로 끝나기를 기다리고, 파이프로 프로그램끼리 이어요.**

```
my_os:/$ ls /bin | grep e | wc -l
9
my_os:/$ seq 20 | sort -rn | head -n 3
20
19
18
my_os:/$ echo hello from stage 8 > /disk/note.txt
my_os:/$ sleep 2 &
[18] sleep 2
my_os:/$ wait
[18] done      sleep 2
```

- **`fork`**: 지금 프로세스를 통째로 복제해요. 메모리는 **copy-on-write**(쓸 때 복사)라서 fork 순간에는 한 페이지도 복사하지 않아요. 부모와 자식 중 누가 페이지에 쓰는 순간 그 페이지만 복사해요. 물리 프레임마다 "몇 명이 나눠 쓰는지" 세는 참조 수를 둬요.
- **`exec`**: 지금 프로세스의 주소 공간을 버리고 다른 프로그램을 올려요. 프로세스 번호와 열어 둔 파일(0, 1, 2번 포함)은 그대로예요. 셸이 출력 방향을 바꿔 놓고 exec하는 이유가 바로 이거예요.
- **`waitpid`**: 특정 자식이나 아무 자식(`-1`)이 끝나기를 기다리고 **종료 코드**를 받아요. `WNOHANG`이면 기다리지 않고 바로 돌아와요. 끝났지만 아직 아무도 거두지 않은 프로세스는 **좀비**로 남고(`ps`에 `zombie`), 부모가 먼저 끝나면 자식은 커널(0번)에게 입양돼요.
- **프로세스마다 파일 디스크립터 표**: 같은 열린 파일을 여러 번호와 여러 프로세스가 가리킬 수 있어요(파일 위치도 같이 써요). `dup`, `dup2`, 그리고 프로세스가 끝날 때 남은 번호를 모두 닫는 정리를 만들었어요.
- **파이프**: 커널 안의 4 KiB 고리 버퍼예요. 비어 있으면 읽는 쪽이, 꽉 차면 쓰는 쪽이 잠들어요. 쓰는 쪽이 모두 닫히면 읽는 쪽은 **EOF(0)**를 받고, 읽는 쪽이 모두 닫혔는데 쓰면 **깨진 파이프**(SIGPIPE)로 끝나요.
- **셸을 새로 썼어요**: `|`(몇 단계든, 최대 8개), `>`, `>>`, `<`, 끝의 `&`, `jobs`, `wait`. 프로그램은 모두 fork + exec로 띄워요. 내장 명령도 파이프에 넣을 수 있어요(`ps | grep shell`).
- **작은 도구 6개**: `grep`, `wc`, `head`, `sort`, `seq`, 그리고 fork와 copy-on-write를 눈으로 보여 주는 `forktest`. `cat`은 파일 이름이 없으면 표준 입력을 읽고, `ls`는 출력이 파이프로 가면 한 줄에 이름 하나만 찍어요.
- **간단한 시그널**: `kill [-INT|-TERM|-KILL] PID`, 작업 전체는 `kill %그룹번호`. **Ctrl+C는 앞쪽 파이프라인 전체**(프로세스 그룹)를 멈추고, 셸 자신은 무시해요. 사용자 시그널 처리 함수는 없어요(아래 "한계").
- **자동 부팅 테스트**: `python3 tools/run_tests.py`가 QEMU를 화면 없이 켜서 명령 21개를 쳐 보고 결과를 확인해요(재부팅 뒤 디스크 파일까지).

7단계의 모든 기능(UEFI와 BIOS 부팅, 프레임버퍼 콘솔, 디스크 저장, 네트워크, 잘못한 프로그램 막기)은 그대로 돼요. 테스트로 다시 확인했어요.

![8단계: forktest, 파이프, 리다이렉션, 뒤에서 도는 작업](screenshots/07-stage8-pipes.png)

## 8단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| copy-on-write 주소 공간 복제, 프레임 참조 수 | `kernel/src/memory.rs` (`fork_address_space`, `break_cow`) | `forktest`, `mem`의 `fork sharing` 줄 |
| 쓰기 폴트에서 COW 페이지 복사 | `kernel/src/interrupts.rs` (페이지 폴트 처리) | `forktest`의 `COW copies +1` |
| fork, exec, waitpid, dup, dup2, pipe, setpgid 시스템 호출 | `kernel/src/syscall.rs` | 아래 "시스템 호출" 표 |
| 지금 프로세스를 다른 프로그램으로 바꾸기 | `kernel/src/process.rs` (`exec`) | 셸이 띄우는 모든 프로그램 |
| 좀비, 입양, 프로세스 그룹, 시그널, 앞쪽 그룹 | `kernel/src/scheduler.rs` | `ps`, `kill %N`, Ctrl+C |
| 공유되는 열린 파일 (`Arc<OpenFile>`), 새 상태 | `kernel/src/task.rs` | `ps`의 `wait-pipe`, `wait-child`, `zombie` |
| 파이프 | `kernel/src/pipe.rs` (새 파일) | `ls /bin \| grep e` |
| 빈 줄에서 Ctrl+D = 입력 끝 | `kernel/src/keyboard.rs` | `cat \| wc` 치고 글 몇 줄, Ctrl+D |
| 새 시스템 호출 감싸기, 줄 읽기 도우미, 파이프로 갈 때 색 빼기 | `user/src/lib.rs` | |
| fork + exec + 파이프 셸 | `user/src/bin/shell.rs` | `help` |
| grep, wc, head, sort, seq, forktest | `user/src/bin/*.rs` (새 파일) | 아래 "써 볼 명령" |
| 자동 부팅 테스트 | `tools/run_tests.py` (새 파일) | `python3 tools/run_tests.py` |

## fork: 한 번 부르면 두 번 돌아와요

```rust
let pid = ulib::fork()?;
if pid == 0 {
    // 여기는 자식. fork가 0을 돌려줬어요.
} else {
    // 여기는 부모. fork가 자식의 번호를 돌려줬어요.
}
```

사용자 프로그램이 `int 0x80`을 하면 CPU와 커널 입구 코드가 사용자 레지스터를 모두 커널 스택에 쌓아요(`Registers`). fork는 이렇게 해요(`kernel/src/syscall.rs`의 `sys_fork`).

1. 부모의 주소 공간을 copy-on-write로 복제해요(아래).
2. 쌓여 있던 부모 레지스터를 통째로 복사하고, **복사본의 rax만 0으로** 바꿔요. rax가 시스템 호출의 결과 칸이에요.
3. 새 태스크를 만들어요. 이 태스크가 처음 CPU를 받으면 `fork_child_start`가 복사해 둔 레지스터를 꺼내 넣고 `iretq`로 사용자 모드에 돌아가요. 그러면 자식은 부모와 **똑같은 주소의 똑같은 명령 다음**에서, 똑같은 레지스터로 깨어나는데 rax만 0이에요. 그래서 "fork가 0을 돌려줬다"고 보는 거예요.
4. 파일 디스크립터 표, 현재 디렉터리, 프로세스 그룹을 복사해요.
5. 부모에게는 평소처럼 자식 번호를 돌려줘요.

## copy-on-write: 쓸 때만 복사해요

fork 직후 대부분의 자식은 곧바로 `exec`해서 그 메모리를 버려요. 그런데 fork 때 메모리를 다 복사하면 헛수고예요. 그래서 처음에는 **같은 물리 프레임을 둘이 나눠 쓰고**, 누가 쓰려고 할 때만 복사해요.

```
fork 직전                fork 직후                        자식이 페이지 B에 쓴 뒤

부모 ─┬─ A (쓰기 가능)    부모 ─┬─ A (읽기만, COW) ─┐       부모 ─┬─ A (읽기만, COW) ─┐
      └─ B (쓰기 가능)          └─ B (읽기만, COW) ─┼─┐           └─ B (읽기만, COW)  │  나눠 씀 2
                          자식 ─┬─ A (읽기만, COW) ─┘ │     자식 ─┬─ A (읽기만, COW) ─┘
                                └─ B (읽기만, COW) ───┘           └─ B' (쓰기 가능, 새 복사본)
                          참조 수: A=2, B=2               참조 수: A=2, B=1 (표에서 지움)
```

- fork할 때 사용자 영역의 페이지 표를 따라가면서, **쓰기 가능한 페이지는 부모와 자식 모두에서 읽기 전용으로 바꾸고 COW 표시**(페이지 표 칸의 9번 비트, CPU가 쓰지 않고 OS에게 남겨 둔 비트)를 붙여요. 원래 읽기 전용인 코드 페이지는 그냥 같이 써요.
- 프레임마다 "몇 개의 주소 공간이 쓰는지"를 `BTreeMap<프레임, 참조 수>`에 적어요. 2명 이상이 쓰는 프레임만 적어서, 보통 페이지는 표에 없어요(= 1명).
- 누가 COW 페이지에 쓰면 CPU가 **페이지 폴트**(에러 코드: 있는 페이지 + 쓰기)를 내요. 폴트 처리 함수가 COW 표시를 보고 `break_cow`를 불러요.
  - 아직 다른 쪽도 쓰고 있으면: 새 프레임에 4 KiB를 복사하고, 내 페이지 표 칸을 새 프레임(쓰기 가능)으로 바꾸고, 참조 수를 하나 줄여요.
  - 다른 쪽이 이미 복사해 갔거나 끝났으면: 복사 없이 그냥 쓰기 가능으로 바꿔요(`mem`의 "taken back without copying").
  - 그다음 폴트 난 명령을 다시 실행하면 이번에는 써져요. 프로그램은 아무것도 모르고 지나가요.
- 커널이 사용자 버퍼에 쓸 때(예: `read`가 받은 글자를 채울 때)는 폴트가 나기 전에 커널이 먼저 COW를 풀어요(`check_user`). 커널 코드 안에서 사용자 페이지 폴트가 나는 일을 만들지 않으려고요.
- 주소 공간을 버릴 때는 프레임마다 참조 수를 줄이고, 마지막 사용자일 때만 프레임을 돌려줘요.

`forktest`로 볼 수 있어요. 64 KiB 배열을 채운 뒤 fork하면 자식 쪽에서 `shared frames 34`(나눠 쓰는 프레임), 자식이 한 바이트와 변수 하나를 바꾸면 `COW copies +1`(두 값이 같은 페이지라 1번만 복사), 부모는 자기 배열과 변수가 그대로인 걸 확인해요.

## exec: 다른 프로그램이 돼요

`exec("/bin/grep", "e")`는 (`kernel/src/process.rs`의 `exec`)

1. 새 주소 공간을 만들어 ELF를 올리고 사용자 스택과 인자를 준비해요. 여기서 실패하면(파일 없음, ELF가 아님) 원래 프로그램은 그대로 있고 오류만 돌려줘요.
2. 성공하면 프로세스의 주소 공간을 새것으로 바꾸고 옛것을 버려요(COW로 나눠 쓰던 프레임은 참조 수만 줄어요).
3. 시스템 호출에서 돌아갈 레지스터를 고쳐 써요. rip = 새 프로그램의 시작 주소, rsp = 새 스택, rdi/rsi = 인자. 그래서 exec는 성공하면 **돌아오지 않아요**. 돌아가는 곳이 새 프로그램의 `_start`예요.

프로세스 번호, 부모, 그룹, **파일 디스크립터 표는 그대로**예요. Ctrl+C 무시 설정만 원래대로 돌려요.

## wait와 좀비

프로세스가 끝나면 커널은 그 프로세스의 **종료 기록**(번호, 부모, 종료 코드)을 남겨요. 이게 좀비예요. 부모가 `waitpid`로 종료 코드를 가져가면 기록이 지워져요.

- `waitpid(pid, false)`: 그 자식이 끝날 때까지 잠들어요(`ps`에 `wait-child`). 이미 좀비면 바로 가져와요.
- `waitpid(-1, false)`: 자식 아무나.
- `waitpid(-1, true)`: `WNOHANG`. 끝난 자식이 없으면 바로 `None`. 셸은 프롬프트를 찍기 전마다 이걸 돌려서 뒤쪽 작업을 거두고 `[18] done`을 찍어요.
- 기다릴 자식이 아예 없으면 `no child processes` 오류예요.
- 부모가 먼저 끝나면 자식들은 커널(0번)에게 입양되고, 그 자식들이 끝나면 커널이 바로 기록을 지워요. 그래서 좀비가 쌓이지 않아요.

종료 코드: 프로그램이 돌려준 값, 그리고 -2 Ctrl+C, -9 강제 종료, -11 잘못된 동작으로 멈춤, -13 깨진 파이프, -15 `kill`(TERM), 127 명령을 찾지 못함.

## 파일 디스크립터 표

7단계까지는 프로세스마다 "번호 → (파일, 위치)" 표를 따로 들고 있었어요. 8단계에서는 **열린 파일**을 독립된 물건(`OpenFile`)으로 만들고, 표에는 그것을 가리키는 `Arc`(참조 수 있는 포인터)를 넣어요.

```
   프로세스 A (셸)           열린 파일들 (커널 힙)            실제 대상
   0 ──────────────────┬──▶ [키보드]
   1 ──────────────────┼──▶ [화면]
   2 ──────────────────┼──▶ [화면]
                       │
   프로세스 B (fork한 자식, dup2 뒤)
   0 ──────────────────┘
   1 ─────────────────────▶ [파이프 쓰는 쪽] ───────────▶ 파이프 버퍼
   3 ─────────────────────▶ [/disk/a.txt, 위치 120] ────▶ MyFS
```

- `fork`는 표를 복사해요. 번호마다 같은 `OpenFile`을 가리키게 되고, **파일 위치도 같이 써요**(유닉스와 같아요).
- `dup(fd)`: 같은 것을 가리키는 가장 작은 빈 번호를 만들어요.
- `dup2(old, new)`: `new`가 `old`와 같은 것을 가리키게 해요. `new`가 열려 있었으면 닫혀요. 셸이 출력 방향을 바꿀 때 쓰는 것이 이거예요.
- `close`나 프로세스 종료로 마지막 `Arc`가 사라지면 `OpenFile`의 `Drop`이 진짜로 닫아요(소켓이면 연결을 끊고, 파이프면 그 끝을 닫아요). 그래서 "누가 마지막으로 닫았나"를 따로 셀 필요가 없어요.
- 프로세스가 끝날 때(정상이든 Ctrl+C든 잘못된 동작이든) 남은 번호를 모두 닫아요. 이게 파이프에 꼭 필요해요. 앞 단계가 죽었는데 쓰는 쪽이 안 닫히면 뒤 단계가 영원히 기다리거든요.
- 커널은 잠금을 잡은 채로 `Arc`를 버리지 않고, 잠들기 전에는 `Arc`를 놓아요. 잠든 사이에 강제로 끝난 프로세스의 스택은 다시 돌지 않아서, 들고 있던 참조가 영영 안 풀리기 때문이에요.

## 파이프

`pipe()`는 번호 두 개를 줘요. `(읽는 쪽, 쓰는 쪽)`.

```
            write(쓰는 쪽)                       read(읽는 쪽)
  ls ──────────────────▶ [ 4 KiB 고리 버퍼 ] ──────────────────▶ grep
       꽉 차면 ls가 잠들어요                 비어 있으면 grep이 잠들어요
       (wait-pipe)                          (wait-pipe)
```

- 쓰기: 빈 자리만큼 넣고 넣은 바이트 수를 돌려줘요. 하나도 못 넣으면 잠들어요. 읽는 쪽이 모두 닫혔으면 **깨진 파이프**로 프로세스가 -13으로 끝나요(유닉스의 SIGPIPE 기본 동작).
- 읽기: 있는 만큼 꺼내요. 비어 있는데 쓰는 쪽이 아직 열려 있으면 잠들고, 쓰는 쪽이 모두 닫혔으면 **0(EOF)**을 돌려줘요.
- 넣거나 꺼내거나 닫을 때마다 그 파이프를 기다리는 태스크를 깨워요.

`seq 100000 | head -n 2`에서 `head`는 두 줄만 읽고 끝나요. 그러면 읽는 쪽이 닫히고, 계속 쓰던 `seq`는 다음 쓰기에서 깨진 파이프로 끝나요. 그래서 십만 줄을 다 만들지 않고 바로 끝나요.

## 셸은 이렇게 파이프라인을 만들어요

`ls /bin | grep e | wc -l`을 치면 (`user/src/bin/shell.rs`)

```
셸 (pid 4)
 │ pipe() → p1        pipe() → p2
 ├─ fork → ls   : setpgid(그룹 7)  dup2(p1 쓰기, 1)                 exec /bin/ls
 ├─ fork → grep : setpgid(그룹 7)  dup2(p1 읽기, 0) dup2(p2 쓰기, 1) exec /bin/grep
 ├─ fork → wc   : setpgid(그룹 7)  dup2(p2 읽기, 0)                 exec /bin/wc
 │ 셸은 자기 쪽 파이프 끝을 모두 닫아요
 │ set_foreground(7)  ← 키보드와 Ctrl+C를 이 그룹에게
 │ waitpid(ls) waitpid(grep) waitpid(wc)
 └ set_foreground(4)  ← 다시 셸에게
```

1. 줄을 `|`로 자르고, 단계마다 `<`, `>`, `>>`와 파일 이름을 떼어 내요. 끝에 `&`가 있으면 뒤에서 돌려요.
2. 단계 사이마다 파이프를 하나씩 만들고, 단계마다 fork해요.
3. 자식은 `dup2`로 0번과 1번을 파이프에 붙이고, **원래 파이프 번호는 모두 닫아요**. 하나라도 남아 있으면 쓰는 쪽이 안 닫혀서 EOF가 오지 않거든요. 그다음 `>`나 `<` 파일을 열어 붙이고 `exec`해요. exec가 실패하면 `command not found`를 표준 오류(2번, 화면)에 찍고 127로 끝나요.
4. 셸도 자기가 들고 있던 파이프 끝을 닫아요(같은 이유예요).
5. 파이프라인 전체를 **프로세스 그룹** 하나로 묶어요. 첫 프로세스의 번호가 그룹 번호예요.
6. 앞에서 도는 작업이면 그 그룹을 앞쪽(foreground)으로 정하고 모두 기다려요. 뒤에서 도는 작업(`&`)이면 작업 목록에 적고 바로 프롬프트로 돌아와요.
7. 셸 자신은 Ctrl+C를 무시해요. 그래서 Ctrl+C는 앞쪽 그룹(지금 도는 파이프라인 전체)만 멈춰요.

`cd`, `exit`처럼 셸 자신을 바꿔야 하는 내장 명령은 fork하지 않고 셸 안에서 해요. `echo hi > 파일`처럼 내장 명령에 리다이렉션이 있으면 `dup`으로 원래 1번을 복사해 두었다가, 명령이 끝나면 `dup2`로 되돌려요. 내장 명령이 파이프 안에 있으면(`ps | grep shell`) fork한 자식 셸이 그 명령을 하고 끝나요. 그래서 `ps`에 `shell`이 하나 더 보여요.

키보드는 앞쪽 그룹만 읽을 수 있어요. 뒤에서 도는 작업이 키보드를 읽으면 바로 EOF(0)를 받아요. 빈 줄에서 Ctrl+D를 치면 앞쪽 프로그램이 EOF를 받아요(`cat | wc`를 끝낼 때).

## 시스템 호출 (8단계에서 늘어난 것)

| 번호 | 이름 | 인자 | 돌려주는 것 |
|---|---|---|---|
| 33 | `fork` | | 부모: 자식 번호, 자식: 0 |
| 34 | `exec` | 경로, 길이, 인자, 길이 | 성공하면 돌아오지 않아요 |
| 35 | `waitpid` | pid(-1 = 아무나), 종료 코드 넣을 곳, 1이면 WNOHANG | 끝난 자식 번호, WNOHANG이고 아직 없으면 0 |
| 36 | `dup` | fd | 새 번호 |
| 37 | `dup2` | old, new | new |
| 38 | `pipe` | 번호 두 개를 받을 곳 | 0 |
| 39 | `setpgid` | pid(0 = 나), 그룹(0 = pid와 같게) | 0 (자신이나 자기 자식만) |
| 40 | `set_foreground` | 그룹 | 키보드와 Ctrl+C를 받을 그룹을 정해요 |
| 41 | `fd_kind` | fd | 0 없음, 1 키보드, 2 화면, 3 파일, 4 파이프, 5 소켓 |
| 42 | `ignore_sigint` | 0 또는 1 | Ctrl+C(SIGINT)를 무시할지 |
| 11 | `kill` (바뀜) | 대상(음수면 그룹), 시그널 2/9/15 | 시그널을 받은 프로세스 수 |

`ulib`의 `print!`는 표준 출력이 화면이 아니면(`fd_kind`로 알아봐요) 색깔 코드를 빼고 보내요. 그래서 `ps | grep shell`이나 `ls > 파일`에 이상한 글자가 섞이지 않아요. 오류 메시지는 `eprintln!`으로 2번에 써서 파이프로 흘러가지 않아요.

## 8단계 써 볼 명령

```
help
forktest                              # fork, copy-on-write, waitpid를 눈으로
ls /bin | grep e                      # 2단계 파이프
seq 20 | sort -rn | head -n 3         # 3단계 파이프
ls /bin | grep -v e | sort | wc -l    # 4단계 파이프
seq 100000 | head -n 2                # head가 먼저 끝나면 seq는 깨진 파이프로 끝나요
echo hello > /disk/note.txt           # 파일로 출력 (/disk는 껐다 켜도 남아요)
ps >> /disk/note.txt                  # 이어 쓰기
cat < /disk/note.txt | grep -c shell  # 파일에서 입력
cat | wc                              # 키보드로 몇 줄 치고 빈 줄에서 Ctrl+D. 아니면 Ctrl+C로 둘 다 멈추기
sleep 5 &                             # 뒤에서 돌리기
jobs                                  # 뒤에서 도는 작업 보기
wait                                  # 뒤의 작업이 다 끝날 때까지 기다리기
seq 1000000 | wc &                    # 파이프라인도 뒤에서 돌 수 있어요
kill %그룹번호                         # jobs에 보이는 번호로 작업 전체 멈추기
ps                                    # wait-pipe, wait-child, zombie 상태 보기
mem                                   # fork sharing 줄: 나눠 쓰는 프레임, COW 복사 수
nothere | wc                          # 없는 명령: 오류는 화면에, wc는 0 0 0
```

![자동 테스트가 끝난 화면: 뒤쪽 작업과 wait, Ctrl+C로 cat | wc 멈추기, 없는 명령, 디스크 파일, bad code, ping, mem](screenshots/08-stage8-ctrl-c-and-stage7.png)

## 자동 부팅 테스트

```
python3 tools/run_tests.py            # BIOS로 부팅해서 테스트
python3 tools/run_tests.py uefi       # UEFI로 (OVMF 필요)
python3 tools/run_tests.py --shots 사진폴더   # 중간 화면을 PNG로 저장 (Pillow 필요)
```

스크립트는 `cargo build` 후 QEMU를 `-display none`으로 켜고, **QEMU 모니터의 `sendkey`**로 셸에 글자를 한 자씩 쳐요. 결과는 시리얼 출력(화면 글자가 시리얼로도 나가요)에서 읽어요. fork, 파이프 2·3·4단계, 깨진 파이프, `>`, `>>`, `<`, 내장 명령 파이프, 좀비가 남지 않는지, 뒤쪽 작업과 `wait`, Ctrl+C로 파이프라인 멈추기, 없는 명령, 디스크 파일, 7단계의 잘못한 프로그램 막기, ping, 그리고 **재부팅한 뒤에도 `/disk` 파일이 남는지**까지 21가지를 확인해요. 테스트용 디스크는 `target/test-disk.img`를 새로 만들어 써서 내 `disk.img`는 건드리지 않아요. 이 단계를 만들면서 BIOS와 UEFI에서 모두 21개 통과를 확인했어요.

## 지금의 한계 (8단계)

- **시그널은 "끝내기"뿐이에요.** 사용자 프로그램이 시그널 처리 함수를 등록할 수 없어요. SIGINT(Ctrl+C), SIGTERM, SIGKILL 모두 받으면 끝나요(SIGINT만 무시할 수 있어요). 멈춤(Ctrl+Z, SIGSTOP)과 `fg`/`bg`도 없어요.
- **뒤쪽 작업이 키보드를 읽으면 EOF를 받아요.** 진짜 유닉스는 그 작업을 멈추게 해요(SIGTTIN).
- **`wait`는 Ctrl+C로 멈출 수 없어요.** 셸이 Ctrl+C를 무시하기 때문이에요. 끝나지 않는 작업(`counter &`)을 기다리지 마세요.
- **따옴표와 변수는 없어요.** `grep "a b"`처럼 띄어쓰기가 있는 글자를 찾을 수 없고, `$?`, `*` 같은 것도 없어요. `2>`(표준 오류 바꾸기)도 없어요.
- **파이프는 4 KiB, 파이프라인은 최대 8단계, 프로세스당 파일 번호는 16개**예요.
- **fork한 자식이 소켓을 물려받으면** 처음 만든 프로세스가 끝날 때 네트워크 쪽 정리가 그 소켓을 닫을 수 있어요(소켓 주인을 아직 한 프로세스로 기억해요).
- 옛 `spawn` 시스템 호출은 그대로 있어요(새 프로세스는 0, 1, 2번만 받아요). 셸은 더 이상 쓰지 않아요.
- `sort`는 힙 없이 고정 버퍼라서 16 KiB, 512줄까지만 정렬해요. `grep`은 정규식 없이 글자 조각만 찾아요.
- 이어진 한계(7단계까지): 8259 PIC, 펌웨어가 정한 해상도, 글자만 그리는 화면, IPv4와 작은 TCP 클라이언트, 저널링 없는 디스크, 사용자 힙 없음, CPU 하나.

## 다음에 해 볼 만한 것

- **셸 다듬기:** 따옴표, `2>`와 `2>&1`, `$?`, `;`와 `&&`, 명령 기록(위 화살표).
- **진짜 시그널:** 사용자 처리 함수(커널이 사용자 스택에 신호 프레임을 쌓고 돌아오게 하기), Ctrl+Z와 `fg`/`bg`.
- **사용자 힙:** `brk`나 `mmap`으로 사용자 프로그램이 메모리를 늘리게 하기. 그러면 `sort`도 크기 제한이 없어져요.
- **그래픽:** 7단계에서 말한 픽셀 그리기, 마우스, 창(아래 "다음 단계: 그래픽"을 보세요).

## 파일 설명 (8단계에서 바뀐 것)

| 파일 | 하는 일 |
|---|---|
| `kernel/src/pipe.rs` | **파이프** (새 파일): 고리 버퍼, 막힘 없이 해 보기(`try_read`/`try_write`), 끝 닫기 |
| `kernel/src/memory.rs` | **copy-on-write**: 프레임 참조 수, `fork_address_space`, `break_cow` |
| `kernel/src/syscall.rs` | fork, exec, waitpid, dup, dup2, pipe, setpgid 등 새 시스템 호출. 열린 파일 공유, 파이프 읽기/쓰기 |
| `kernel/src/scheduler.rs` | 좀비 기록과 `waitpid`, 입양, 프로세스 그룹, 시그널, 앞쪽 그룹, 파이프 기다리기 |
| `kernel/src/task.rs` | `OpenFile`(Arc로 나눠 쓰는 열린 파일), 새 상태, 그룹 번호 |
| `kernel/src/process.rs` | `exec`: 지금 프로세스를 새 프로그램으로 바꾸기 |
| `kernel/src/interrupts.rs` | 쓰기 폴트에서 COW 풀기, Ctrl+C를 앞쪽 그룹 전체에 |
| `kernel/src/keyboard.rs` | 빈 줄에서 Ctrl+D = 입력 끝 |
| `user/src/lib.rs` | 새 시스템 호출, `LineReader`, `eprintln!`, 파이프로 갈 때 색깔 빼기 |
| `user/src/bin/shell.rs` | **fork + exec + 파이프 셸** (새로 썼어요) |
| `user/src/bin/grep.rs`, `wc.rs`, `head.rs`, `sort.rs`, `seq.rs`, `forktest.rs` | 새 프로그램 |
| `user/src/bin/cat.rs`, `ls.rs` | 표준 입력 읽기, 파이프로 갈 때 이름만 찍기 |
| `build.rs` | 새 프로그램을 `/bin`에 넣기 |
| `tools/run_tests.py` | **자동 부팅 테스트** (새 파일) |

---

아래부터는 7단계 README예요. 7단계 기능은 8단계에서도 모두 그대로 돼요. 셸만 바뀌어서, 예전 `echo 글 > 파일`은 이제 어떤 명령에나 쓸 수 있는 `>`가 해 줘요.

## 7단계: UEFI와 프레임버퍼

6단계까지의 OS는 옛 BIOS 방식으로 부팅하고, 화면은 VGA 텍스트 모드(80x25 글자칸)였어요. 7단계에서는 **부트로더를 UEFI용으로 바꾸고**, 화면을 **픽셀 단위 프레임버퍼**로 바꿨어요. 다음 단계에서 그림, 마우스, 창을 그리려면 픽셀을 직접 칠할 수 있어야 하거든요.

- 부트로더를 `bootloader` 0.9에서 **0.11**로 바꿨어요. 같은 커널로 **UEFI 이미지와 BIOS 이미지**가 둘 다 만들어지고, 둘 다 부팅돼요.
- UEFI 펌웨어(GOP)가 준 **선형 프레임버퍼**(QEMU에서 1280x800, 한 픽셀 4바이트)에 글자를 직접 그려요. 8x16 비트맵 폰트(Spleen, BSD-2 라이선스)를 커널에 넣었어요. 1280x800이면 160x50 글자칸이에요.
- 색 16개, 스크롤, 깜박이는 커서, 위쪽 상태 줄과 패널, 셸의 색 글씨가 6단계와 똑같이 보여요. 시리얼 출력도 그대로예요.
- 부트로더가 주는 **부팅 정보**(메모리 지도, 물리 메모리 위치, 램디스크, 프레임버퍼)에 맞춰 커널을 고쳤어요. 램디스크(initrd)는 이제 커널에 품지 않고 **부트로더가 따로 읽어 와요**.
- `cargo run` 한 줄이면 이미지를 만들고 QEMU를 **OVMF**(QEMU용 UEFI 펌웨어)로 켜요. `cargo run -- bios`는 옛 BIOS로 켜요.
- 6단계의 모든 기능(셸, ps/kill, 사용자 프로그램, 잘못한 프로그램 막기, 디스크, 네트워크)이 UEFI에서 그대로 돼요. 아래 "UEFI에서 다시 확인한 것"에 적었어요.

커널 쪽 외부 크레이트는 여전히 하나뿐이에요(`bootloader_api`, 부팅 정보의 모양만 정의한 작은 크레이트). 디스크 이미지를 만드는 `bootloader` 크레이트는 **내 컴퓨터에서 도는 빌드 도구** 쪽에만 들어가요.

![UEFI로 부팅한 my_os: 상태 줄, 카운터 패널, ps, ping, 디스크 파일](screenshots/01-uefi-shell.png)

## 7단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 폴더 구조: 맨 위는 실행 도우미, 커널은 `kernel/`로 | `Cargo.toml`, `build.rs`, `src/main.rs`, `kernel/` | `cargo run` |
| 부트로더 0.11, 부팅 설정(주소 배치) | `kernel/src/main.rs`의 `BOOTLOADER_CONFIG` | 부팅 첫 줄 `booted by UEFI through bootloader 0.11` |
| UEFI와 BIOS 디스크 이미지 만들기, 램디스크 붙이기 | `build.rs` | `cargo run -- images` |
| QEMU와 OVMF 찾아서 켜기 | `src/main.rs` | `[run] UEFI 펌웨어: ...` |
| 프레임버퍼 글자 콘솔 (VGA 텍스트 모드를 대신해요) | `kernel/src/console.rs` (새 파일, `vga.rs`는 지웠어요) | 화면 전체 |
| 8x16 비트맵 폰트와 라이선스 | `kernel/src/font.rs`, `kernel/src/FONT-LICENSE.txt`, `tools/bdf2rs.py` | 화면 글자 |
| 새 메모리 지도 형식, 1 MiB 아래는 쓰지 않기 | `kernel/src/memory.rs` | `[ok] paging ready, ... regions in the UEFI memory map` |
| 램디스크를 부트로더가 읽어 온 곳에서 풀기 | `kernel/src/main.rs`, `kernel/src/fs.rs` | `[ok] RAM disk: 16 files ... the bootloader loaded at 0x688000000000` |
| 커서 깜박임 | `kernel/src/interrupts.rs` (타이머) | 프롬프트 뒤 밑줄 |

## 왜 UEFI인가

BIOS는 1981년 IBM PC 때부터 이어진 방식이에요. 전원을 켜면 CPU가 16비트 리얼 모드로 시작하고, 디스크 첫 섹터(512바이트)를 읽어 실행해요. 부트로더는 거기서 32비트, 64비트 모드로 차례로 넘어가야 해요. 화면도 BIOS 호출로 정하는데, 고해상도 픽셀 모드(VESA)는 기계마다 잘 되기도 하고 안 되기도 해요.

UEFI는 2000년대부터 PC가 쓰는 새 방식이에요.

- **요즘 PC는 대부분 UEFI만 켜요.** 2020년 무렵부터 인텔은 BIOS 호환 모드(CSM)를 빼기 시작했어요. 진짜 PC에서 내 OS를 켜려면 UEFI가 사실상 필요해요.
- **펌웨어가 64비트로 실행해 주고 FAT 파티션의 파일을 읽어요.** 부트로더는 `EFI/BOOT/BOOTX64.EFI`라는 보통 실행 파일이에요. 512바이트 섹터에 욱여넣을 필요가 없어요.
- **GOP(Graphics Output Protocol)가 선형 프레임버퍼를 줘요.** 화면 픽셀이 메모리에 한 줄로 늘어선 영역의 주소, 가로세로, 한 줄의 길이, 색 순서를 알려 줘요. 이번 단계의 목표가 바로 이거예요.
- **메모리 지도도 더 자세해요.** 펌웨어가 쓰는 곳, ACPI 표, 비어 있는 곳을 종류별로 알려 줘요.

VGA 텍스트 모드는 UEFI에서는 쓸 수 없어요(펌웨어가 켜 주지 않아요). 그래서 부트로더 교체와 프레임버퍼 콘솔은 같이 해야 하는 일이었어요.

## 왜 bootloader 0.11인가 (Limine과 비교)

후보는 둘이었어요.

| | bootloader 0.11 | Limine |
|---|---|---|
| 지금까지와의 연결 | 1단계부터 쓴 0.9의 다음 버전이라 개념이 같아요 | 새로 배워야 해요 (Limine 부팅 규약) |
| 커널에 들어가는 것 | `bootloader_api` 하나 (부팅 정보 구조체 정의) | `limine` 크레이트, 또는 요청 구조체를 직접 정의 |
| 이미지 만들기 | Rust 크레이트(`bootloader`)가 `build.rs` 안에서 FAT과 GPT 디스크 이미지를 만들어 줘요. 다른 프로그램이 필요 없어요 | Limine 바이너리를 내려받고 `xorriso` 같은 도구로 ISO를 만들어야 해요 |
| UEFI와 BIOS | 둘 다, 같은 커널로 | 둘 다 |
| 메모리 지도, 물리 메모리 매핑, 램디스크, 스택 크기 | 커널 안의 설정 하나(`BootloaderConfig`)로 정해요 | 비슷하게 돼요 |
| 해상도 고르기, 여러 커널 고르는 메뉴 | 최소 크기만 정할 수 있어요 | 설정 파일로 자세히 돼요 |

`cargo run` 한 줄이 Windows, macOS, Linux에서 똑같이 돌게 하는 게 중요해서 bootloader 0.11을 골랐어요. Limine은 여러 커널을 고르는 메뉴나 정교한 설정이 필요해질 때 다시 볼 만해요.

## 바뀐 것과 그 이유

### 폴더 구조

0.11부터는 디스크 이미지를 만드는 일이 커널 빌드와 분리됐어요. 그래서 폴더가 이렇게 바뀌었어요.

```
os-stage7/
├── Cargo.toml       실행 도우미 크레이트 (내 컴퓨터에서 돌아요)
├── build.rs         사용자 프로그램 빌드 → 램디스크 묶기 → 커널 빌드 → UEFI/BIOS 이미지 만들기
├── src/main.rs      QEMU와 OVMF를 찾아서 켜요 (cargo run 하면 이게 실행돼요)
├── kernel/          커널 (6단계의 src/가 kernel/src/로 왔어요)
│   ├── Cargo.toml
│   ├── x86_64-my_os.json
│   └── src/
├── user/            사용자 프로그램 (6단계와 같아요)
├── rootfs/          램디스크에 들어갈 파일
└── tools/           도우미 도구 (bdf2rs.py가 새로 생겼어요)
```

`bootimage` 도구는 더는 쓰지 않아요. `cargo install bootimage`도 필요 없어요.

### 부팅 설정 (`BOOTLOADER_CONFIG`)

0.9에서는 부트로더가 정해 둔 주소를 그대로 받았어요. 0.11에서는 커널이 원하는 주소를 설정으로 알려 줄 수 있어요. 앞 단계의 배치(물리 메모리 0x4000_0000_0000, 부팅 스택 0x7000_0000_0000)를 그대로 지키도록 정했어요.

```rust
pub static BOOTLOADER_CONFIG: BootloaderConfig = {
    let mut config = BootloaderConfig::new_default();
    config.mappings.physical_memory = Some(Mapping::FixedAddress(0x0000_4000_0000_0000));
    config.mappings.kernel_stack = Mapping::FixedAddress(0x0000_7000_0000_0000);
    config.kernel_stack_size = 128 * 1024;
    config.mappings.dynamic_range_start = Some(0x0000_6800_0000_0000);
    config.mappings.dynamic_range_end = Some(0x0000_6fff_ffff_f000);
    config
};
```

- **물리 메모리 매핑:** 앞 단계처럼 물리 주소 X를 가상 주소 0x4000_0000_0000 + X에서 읽어요. 0.11은 설치된 메모리가 작아도 **적어도 4 GiB까지** 매핑해 줘서, e1000 레지스터처럼 높은 주소의 장치도 이 창으로 보여요(그래도 장치는 캐시를 끄고 따로 매핑해요).
- **부팅 스택:** 0.11은 스택 주소 바로 아래 한 페이지(0x7000_0000_0000)를 **비워 두고**(가드 페이지) 그 위에 128 KiB 스택을 놓아요. 부팅 중 스택이 넘쳐도 조용히 망가지지 않고 폴트가 나요. 태스크마다의 커널 스택(0x6000_0000_0000, 가드 페이지 포함)은 4단계부터 커널이 직접 만들어서 그대로예요.
- **"알아서 정하는" 주소 범위:** 부팅 정보, 프레임버퍼, 램디스크처럼 주소를 정해 주지 않은 것은 부트로더가 이 범위 안에 놓아요. 정해 주지 않으면 0 근처부터 놓아서 **사용자 프로그램 자리(L4 칸 1번)를 차지할 수 있었어요.** 그래서 칸 208~223으로 밀어 뒀어요.

7단계의 가상 주소 배치는 이래요(L4 칸 하나가 512 GiB).

| L4 칸 | 주소 | 쓰는 곳 |
|---|---|---|
| 0 | 0 ~ | 커널 코드와 데이터(0x200000), 부트로더가 남긴 GDT 등 |
| **1** | **0x80_0000_0000 ~** | **사용자 프로그램 전용 (프로세스마다 달라요)** |
| 128, 129 | 0x4000_0000_0000 ~ | 물리 메모리 전체 매핑 (최소 4 GiB라서 칸 둘을 써요) |
| 160 | 0x5000_0000_0000 ~ | 커널 힙 |
| 176 | 0x5800_0000_0000 ~ | 장치 레지스터(MMIO, 캐시 끔) |
| 192 | 0x6000_0000_0000 ~ | 태스크별 커널 스택 (가드 페이지 포함) |
| 208 ~ 223 | 0x6800_0000_0000 ~ | 부트로더가 고른 곳: 부팅 정보, 프레임버퍼, 램디스크(0x688000000000) |
| 224 | 0x7000_0000_0000 ~ | 부팅 스택 128 KiB (그 아래 한 페이지는 가드) |

### 메모리 지도

부트로더가 주는 메모리 지도의 모양이 바뀌었어요(`MemoryRegion { start, end, kind }`). 커널은 `kind == Usable`인 곳만 프레임으로 나눠 줘요. 두 가지를 조심했어요.

- **1 MiB 아래는 나눠 주지 않아요.** UEFI 지도에서는 물리 주소 0번 페이지도 "비어 있음"으로 나와요. 0번 프레임을 받으면 "없음"과 헷갈리기 쉽고, 나중에 CPU 코어를 더 깨울 때 이 영역이 필요해서 비워 뒀어요.
- **영역이 주소 순서대로 오지 않을 수 있어서**, 영역을 넘어갈 때 위치를 처음부터 다시 셉니다.

UEFI 지도는 BIOS 지도보다 훨씬 잘게 나뉘어요(QEMU에서 BIOS는 11개, UEFI는 130개쯤). 부팅할 때 시리얼에 지도 전체를 찍어 두었으니 비교해 보세요. 펌웨어가 부팅 때만 쓰던 메모리(부트 서비스 영역)는 부트로더가 "비어 있음"으로 바꿔 줘서, UEFI에서도 쓸 수 있는 메모리가 BIOS와 거의 같아요(256 MiB 중 BIOS 247 MiB, UEFI 약 242 MiB).

### 램디스크

6단계까지는 램디스크 이미지를 `include_bytes!`로 커널 파일 안에 품었어요. 이제는 `build.rs`가 이미지를 따로 만들고, 부트로더가 디스크 이미지에 같이 넣었다가 메모리에 올린 뒤 그 주소와 길이를 부팅 정보로 알려 줘요(`ramdisk_addr`, `ramdisk_len`). 커널 파일이 작아지고, 사용자 프로그램만 바꿨을 때 커널을 다시 링크하지 않아도 돼요. 형식(`MYOSINIT`)은 그대로예요.

### 인터럽트: 8259 PIC는 그대로

UEFI 펌웨어(OVMF)는 APIC를 켜 두지만, 로컬 APIC를 **"가상 선(virtual wire)" 모드**로 두기 때문에 옛 8259 PIC의 인터럽트가 그대로 CPU에 들어와요. 그래서 PIC를 다시 설정(32~47번으로 옮기기)하는 4단계 코드가 손대지 않고 돌아요. 타이머(PIT 100 Hz), 키보드(IRQ 1), e1000(IRQ 11), 디스크 모두 확인했어요. APIC와 IOAPIC로 바꾸는 일은 CPU 코어를 여러 개 쓰는 단계에서 할게요(코어마다 타이머가 필요해지니까요).

장치 쪽에서 달라진 점 하나: UEFI 펌웨어는 PCI 장치의 주소(BAR)를 BIOS와 다른 곳에 배정해요(QEMU의 e1000이 0x81080000). 6단계의 PCI 코드는 BAR를 읽어서 쓰기 때문에 바뀐 게 없었어요.

## 프레임버퍼 콘솔은 이렇게 동작해요 (`kernel/src/console.rs`)

### 프레임버퍼란

GOP가 알려 주는 건 이런 정보예요.

```
주소       픽셀 영역이 시작하는 곳 (우리 커널에서는 칸 208 근처의 가상 주소)
가로 x 세로 1280 x 800 픽셀
stride     한 줄이 몇 픽셀만큼 떨어져 있는지 (가로보다 클 수 있어요!)
한 픽셀    3바이트 또는 4바이트
색 순서    RGB, BGR(QEMU OVMF), 회색조, 또는 알 수 없음
```

(x, y) 픽셀의 위치는 `주소 + (y × stride + x) × 한 픽셀 바이트`예요. **가로 대신 stride를 써야** 하는 게 중요해요. 진짜 그래픽 카드는 줄 길이를 맞추느라 가로보다 큰 stride를 주는 일이 흔해요. 값이 서로 맞지 않으면(예: stride × 세로 × 바이트가 영역 크기보다 크면) 화면을 쓰지 않고 시리얼만 써요.

QEMU OVMF에서는 1280x800 BGR 4바이트, QEMU BIOS(같은 커널)에서는 1280x720 BGR 3바이트를 받았어요. 둘 다 같은 코드로 그려요.

### 글자 그리기

- **폰트:** [Spleen](https://github.com/fcambus/spleen) 2.1.0의 8x16 글꼴을 CP437(옛 IBM PC 문자표) 배치로 넣었어요. 글자 하나는 16바이트이고, 1바이트가 한 줄 8픽셀이에요(비트 1이면 글자색, 0이면 배경색). `tools/bdf2rs.py`가 BDF 글꼴 파일을 `font.rs`로 바꿔 줘요. 라이선스는 BSD-2-Clause이고 전문이 `kernel/src/FONT-LICENSE.txt`에 있어요(저작권 표시를 같이 배포하면 자유롭게 써도 돼요). CP437이라 VGA 때 쓰던 테두리 문자(─ │ ■)가 같은 번호로 그대로 나와요.
- **글자칸 배열:** 화면을 VGA 때처럼 "글자 + 색" 2바이트짜리 칸의 배열(최대 240x100)로 생각해요. 셸, 상태 줄, 패널 코드는 이 칸에 글자를 넣을 뿐이라 6단계 코드를 거의 그대로 썼어요.
- **바뀐 칸만 다시 그리기:** 콘솔은 화면에 그려 둔 칸을 따로 기억해 두고(`cells`), 새 글자가 같으면 그리지 않아요. 프레임버퍼 메모리는 **읽으면 아주 느려서**(캐시가 안 되는 영역이에요) 절대 읽지 않아요.
- **색:** VGA의 16색을 부팅 때 그 화면의 색 순서(RGB/BGR/회색조)에 맞는 픽셀 값으로 한 번 바꿔 둬요. 그리는 중에는 계산하지 않아요.
- **빠른 길:** 한 픽셀 4바이트인 가장 흔한 경우에는 한 줄 8픽셀을 32비트 쓰기 8번으로 그려요. 처음에는 한 줄 스크롤에 20 ms가 걸려서 스크롤 중간 화면이 찍히곤 했는데, 이걸로 3 ms쯤이 됐어요(QEMU에서).
- **스크롤:** 픽셀을 위로 복사하지 않고, 글자칸 배열을 한 줄 올린 다음 **바뀐 칸만** 다시 그려요. 대부분의 칸은 공백이라 생각보다 빨라요.
- **커서:** 글자칸 맨 아래 두 줄에 밑줄을 그려요. 타이머가 0.5초마다 켜고 꺼요. 글자를 쓰기 전에 지우고 쓴 뒤 다시 그려요.
- **아주 큰 화면:** 가로가 2400픽셀 이상이면 글자를 2배로 키워 그려요(4K 모니터에서 글자가 너무 작지 않게).
- **한글 등:** 폰트에 없는 글자(UTF-8로 여러 바이트인 글자)는 글자 하나당 ■ 하나로 보여요. 시리얼에는 그대로 나가요.

상태 줄은 타이머 인터럽트 안에서 그리기 때문에 잠금을 기다리지 않는 방식으로 그대로 두었어요(6단계와 같아요).

## 빌드하고 실행하기

준비물은 아래 "준비물"을 보세요(Rust, QEMU, OVMF). **이 폴더(맨 위 Cargo.toml이 있는 곳)에서** 실행하세요.

```
cargo run                 # UEFI로 부팅 (OVMF 필요)
cargo run -- bios         # 같은 커널을 옛 BIOS로 부팅 (QEMU에 들어 있는 SeaBIOS, 따로 설치할 것 없어요)
cargo run -- images       # QEMU는 켜지 않고 만들어진 이미지 경로만 알려 줘요 (USB에 쓸 때)
cargo run --release       # 최적화 빌드
cargo run -- uefi -display none   # 모드 뒤에 쓴 것은 QEMU에 그대로 넘겨요
```

처음 빌드는 몇 분 걸려요(부트로더도 같이 빌드해요). 실행 도우미는 이런 일을 해요.

1. `build.rs`가 만든 `my_os-uefi.img`(또는 `my_os-bios.img`)를 부팅 디스크로 붙여요. 이 이미지는 **GPT 디스크 + FAT 파티션** 안에 `EFI/BOOT/BOOTX64.EFI`(부트로더), 커널, 램디스크가 든 모양이에요.
2. 데이터 디스크 `disk.img`(4 MiB)가 없으면 만들어서 두 번째 디스크로 붙여요. 6단계에서 쓰던 `disk.img`를 이 폴더에 복사해 오면 그 파일들이 그대로 보여요.
3. OVMF를 흔히 설치되는 곳에서 찾아요(찾는 곳은 `src/main.rs` 맨 위의 목록). 다른 곳에 있으면 환경 변수로 알려 주세요.
   ```
   OVMF_CODE=/경로/OVMF_CODE.fd OVMF_VARS=/경로/OVMF_VARS.fd cargo run
   ```
   OVMF는 펌웨어 프로그램(CODE)과 설정 저장소(VARS) 두 파일이에요. VARS는 펌웨어가 쓰기도 해서 원본 대신 `target/` 안에 복사해 써요.
4. 6단계와 같이 e1000 카드, QEMU 사용자 네트워크, UDP 5555 → OS의 7번 전달, 시리얼을 이 터미널로 붙여요.

부팅하면 OVMF 로고가 잠깐 보이고 이런 줄들이 나와요.

```
Hello from my_os! Stage 8: booted by UEFI through bootloader 0.11, now with fork, exec and pipes.
[ok] framebuffer 1280x800, 4 bytes/pixel, Bgr, stride 1280 -> 160x50 text cells (8x16 font)
[ok] paging ready, 242 MiB usable RAM (131 regions in the UEFI memory map, highest 0x10000000000), user space = L4 slot 1
[ok] RAM disk: 16 files (275 KiB) unpacked from the initrd the bootloader loaded at 0x688000000000
```

맨 위 상태 줄에 `my_os stage 8 (UEFI 1280x800)`이 보이면 UEFI로 켜진 거예요. `cargo run -- bios`로 켜면 `BIOS 1280x720`이 보여요.

![같은 커널을 BIOS로 켠 화면](screenshots/02-bios-boot.png)

## UEFI에서 다시 확인한 것

2026년 12월 11일, QEMU 8.2.2와 OVMF(Ubuntu `ovmf` 패키지)로 디버그와 릴리스 빌드 모두 아래를 확인했어요. 화면은 직접 찍어서 봤어요.

| 기능 | 해 본 것 | 결과 |
|---|---|---|
| 부팅 | UEFI, BIOS 둘 다 | 둘 다 셸까지 와요 |
| 키보드와 셸 | `help`, `ls /bin`, 화면이 넘치게 출력해서 스크롤 | 정상 |
| 프로세스 | `counter &` 두 개, `ps`, `kill`, 앞에서 도는 `counter`에 Ctrl+C | 패널에 숫자가 오르고, 끝나요 |
| 사용자 프로그램 | `hello world` 두 개 | 같은 주소에 서로 다른 값 (주소 공간이 따로) |
| 잘못한 프로그램 | `bad kernel/null/vga/cli/hlt/stack/code/syscall` 8가지 | 7개는 그 프로그램만 끝나고, `syscall`은 EFAULT를 받고 살아요 |
| 커널 스택 가드 | 부팅 때 일부러 넘치게 하는 시험 | 그 태스크만 끝나고 커널은 살아요 |
| 디스크 | `echo ... > /disk/uefi.txt`, `cp /bin/hello /disk/`, 끄고 다시 켜기 | 다시 켠 뒤에도 파일이 있고 `/disk/hello`가 돌아요. **UEFI에서 쓴 파일을 BIOS로 켜서도 읽었어요** |
| 비정상 종료 | QEMU를 그냥 닫고 다시 켜기 | `[!!] disk was not shut down cleanly` 경고 |
| 네트워크 | `ifconfig`, `ping 10.0.2.2`, 내 컴퓨터에서 `udpecho`로 UDP 보내기 | DHCP 10.0.2.15, ping 손실 0%, UDP가 돌아와요 |
| OS 두 대 | 아래 "OS 두 대끼리 ping" | ping `ttl=64`, UDP 에코 |
| 끄기 | `shutdown` | 디스크를 정리하고 QEMU가 꺼져요 |

![잘못한 프로그램: vga, cli, hlt, stack, code는 그 프로그램만 끝나고, syscall은 거절당하고 살아요](screenshots/03-bad-programs.png)

![릴리스 빌드: 비정상 종료 경고, 앞에서 도는 counter를 Ctrl+C로 끝내기](screenshots/06-release-ctrl-c.png)

## 내 컴퓨터에서 실행하기: 준비물

1. **Rust:** [rustup](https://rustup.rs)으로 설치해요. `rust-toolchain.toml` 덕분에 정해진 nightly와 구성 요소(`rust-src`, `llvm-tools-preview`)는 처음 빌드할 때 자동으로 설치돼요. (6단계까지 쓰던 `bootimage`는 이제 필요 없어요.)
2. **QEMU와 OVMF:**
   - **macOS:** `brew install qemu`. Homebrew의 QEMU에는 UEFI 펌웨어가 같이 들어 있어서(`edk2-x86_64-code.fd`) 따로 설치할 게 없어요. 애플 실리콘(M1 등)에서도 x86_64를 흉내 내서 돌아요(조금 느려요).
   - **Linux (Ubuntu/Debian):** `sudo apt install qemu-system-x86 ovmf`
   - **Linux (Fedora):** `sudo dnf install qemu-system-x86 edk2-ovmf`
   - **Linux (Arch):** `sudo pacman -S qemu-full edk2-ovmf`
   - **Windows:** [qemu.org](https://www.qemu.org/download/#windows)의 Windows용 설치 프로그램으로 설치하면 `C:\Program Files\qemu\share\edk2-x86_64-code.fd`가 같이 들어와요. 설치 폴더를 PATH에 넣거나, `set QEMU=C:\Program Files\qemu\qemu-system-x86_64.exe`처럼 알려 주세요. WSL2라면 Linux 방법을 따라도 돼요.
   - OVMF가 다른 곳에 있으면 `OVMF_CODE`, `OVMF_VARS` 환경 변수로 알려 주세요. OVMF가 없어도 `cargo run -- bios`는 돼요.
3. (선택) `tools/`의 도구, UDP 보내기, 웹 서버에는 Python 3. 패킷을 보려면 Wireshark.

## 진짜 PC에서 USB로 켜 보기

> **⚠️ 경고: USB에 이미지를 쓰면 그 USB에 있던 모든 파일이 지워져요.** 파티션까지 통째로 덮어써요. 꼭 비워도 되는 USB를 쓰고, 쓰기 전에 **장치 이름을 두 번 확인하세요.** 장치를 잘못 고르면 내 컴퓨터의 디스크가 지워질 수 있어요.

1. `cargo run --release -- images`로 UEFI 이미지 경로를 알아내요(`.../out/my_os-uefi.img`).
2. 이미지를 USB에 써요.
   - **가장 안전한 방법 (모든 운영체제):** [balenaEtcher](https://etcher.balena.io)에서 이미지 파일과 USB를 고르고 쓰기. 내장 디스크는 목록에서 숨겨 줘요.
   - **Windows:** [Rufus](https://rufus.ie)에서 장치를 고르고, 이미지를 고르면 "DD 이미지 모드"로 쓰라고 물어요. DD 모드를 고르세요.
   - **Linux:** `lsblk`로 USB 이름(예: `/dev/sdb`, 파티션 번호 없는 이름)을 확인한 뒤
     `sudo dd if=my_os-uefi.img of=/dev/sdX bs=4M status=progress conv=fsync`
   - **macOS:** `diskutil list`로 USB(예: `/dev/disk4`, "external"이라고 나와요)를 확인하고 `diskutil unmountDisk /dev/disk4`, 그다음
     `sudo dd if=my_os-uefi.img of=/dev/rdisk4 bs=4m`
3. PC를 켜면서 부팅 메뉴 키(F12, F11, F8, Esc 등 제조사마다 달라요)를 눌러 USB를 고르세요. 대부분 **Secure Boot를 꺼야** 해요. 우리 부트로더는 마이크로소프트 서명이 없어서, 켜져 있으면 펌웨어가 실행을 거부해요(BIOS 설정에서 끄고, 다 해 본 뒤 다시 켜 두세요).

진짜 PC에서 기대할 수 있는 것과 없는 것:

- **화면과 부팅까지는 될 가능성이 커요.** UEFI와 GOP는 표준이라 프레임버퍼 콘솔이 그대로 동작할 거예요. 상태 줄에 실제 해상도가 나와요.
- **키보드는 PS/2 드라이버뿐이에요.** USB 키보드는 펌웨어의 "USB 레거시 지원(PS/2 흉내)"이 켜져 있어야 돼요. 없으면 셸이 키를 못 받아요. USB 드라이버(xHCI)는 아직 없어요.
- **디스크는 옛 IDE(ATA PIO)만, 네트워크는 인텔 e1000 계열만 알아요.** 요즘 PC의 NVMe/SATA(AHCI) 디스크와 다른 랜카드는 못 찾아서 `/disk`와 네트워크 없이 램디스크만으로 돌아요(`[!!]` 줄이 나와요). 이건 정상이에요.
- 시리얼 포트가 있는 PC라면 시리얼로 부팅 기록을 받아 볼 수 있어요.
- 진짜 하드웨어에서는 시험해 보지 않았어요. QEMU에서만 확인했어요.

## 지금의 한계 (7단계 때)

- **APIC 대신 아직 8259 PIC예요.** OVMF와 대부분의 PC에서 되지만, PIC가 아예 없는 아주 새 기계에서는 타이머가 안 올 수 있어요.
- **해상도는 펌웨어가 정한 대로예요.** 부트로더 0.11은 "최소 크기"만 정할 수 있고, 정하면 그보다 큰 것 중 **가장 큰** 모드를 골라 버려서 일부러 정하지 않았어요.
- **글자만 그려요.** 픽셀을 직접 그리는 함수(선, 사각형)는 다음 단계에서 열어요. 화면을 다 그린 뒤 한 번에 보여 주는 이중 버퍼도 없어서, 아주 빠르게 바뀌면 그리는 중간이 보일 수 있어요.
- **한글과 다른 언어는 ■로 보여요.** 폰트가 CP437 256자뿐이에요.
- **UEFI 런타임 서비스(시계, 변수, 재부팅)는 쓰지 않아요.** 끄기는 6단계처럼 QEMU의 전원 포트로 해요. ACPI가 없어서 진짜 PC에서는 `shutdown`이 전원을 끄지 못할 수 있어요.
- 이어진 한계(6단계까지): IPv4와 작은 TCP 클라이언트만, 디스크 저널링과 캐시가 없고, 사용자 힙이 없고(`fork`/`exec`와 파이프는 8단계에서 생겼어요), CPU 하나만 써요.

## 다음 단계: 그래픽 (7단계 때 적어 둔 계획)

이제 화면이 픽셀이라서 이런 걸 할 수 있어요.

- **그리기:** 점, 선, 사각형, 이미지(BMP) 그리기. 시스템 호출로 사용자 프로그램이 그릴 수 있게 하기.
- **이중 버퍼:** 메모리의 뒤쪽 버퍼에 다 그린 다음 바뀐 부분만 프레임버퍼로 복사해서 깜박임 없애기.
- **마우스 드라이버:** PS/2 마우스(IRQ 12, 3바이트 패킷)를 읽어서 화면에 포인터 그리기.
- **창:** 겹치는 창, 창 옮기기, 맨 앞으로 가져오기, 창마다 따로 그린 뒤 합쳐 그리는 작은 컴포지터. 셸을 창 하나 안에서 돌리기.

## 문제가 생기면

- **`[run] OVMF(UEFI 펌웨어)를 찾지 못했어요`:** 위 "준비물"의 OVMF를 설치하거나 `OVMF_CODE`/`OVMF_VARS`로 경로를 알려 주세요. 급하면 `cargo run -- bios`로 먼저 해 보세요.
- **UEFI 셸(`Shell>`)이나 부팅 메뉴가 뜨고 멈추면:** 펌웨어가 부팅 디스크를 못 찾은 거예요. `target/ovmf-vars-disk.fd`를 지우고 다시 `cargo run` 해 보세요(예전 부팅 순서가 저장돼 있을 수 있어요).
- **화면이 검고 시리얼에 `[console] 프레임버퍼 정보가 이상해요`가 찍히면:** 펌웨어가 준 화면 정보가 맞지 않는 거예요. 그 줄을 보내 주시면 같이 볼게요.
- **`qemu-system-x86_64를 실행할 수 없어요`:** QEMU를 설치하고 PATH에 넣었는지, 아니면 `QEMU` 환경 변수로 경로를 줬는지 확인해요.
- **QEMU가 `Failed to get "write" lock`으로 멈추면:** 다른 QEMU가 같은 `disk.img`를 쓰고 있어요. 두 대를 켤 때는 `MYOS_DISK`로 디스크를 따로 주세요.
- **빌드가 낯선 오류로 실패하면:** `rust-toolchain.toml`의 nightly 날짜(2026-12-11)를 바꾸지 않았는지 확인해요. 폴더를 옮겼다면 `cargo clean` 후 다시 빌드해 보세요.
- **키를 쳐도 아무것도 안 나오면:** QEMU 창을 한 번 클릭해요. 한국어 자판이면 영문 입력 상태로 쳐 보세요.
- **직접 고친 커널이 `PAGE FAULT at 0x6000...`로 멈추면:** 태스크의 커널 스택(16 KiB)이 넘친 거예요. 함수 안에 큰 배열을 지역 변수로 만들지 않았는지 확인해요.
- **`[!!] no network card`가 뜨면:** `MYOS_NET`으로 네트워크를 바꿨다면 `-device e1000,...`이 들어 있는지 확인해요. 다른 카드(`rtl8139`, `virtio-net`)로는 동작하지 않아요.
- **`no DHCP answer yet`이 뜨면:** `socket` 네트워크로 켠 거예요. 8초쯤 지나면 대비용 주소가 붙고, 직접 정하려면 `ifconfig IP MASK GW`를 쳐요.
- **내 컴퓨터에서 보낸 UDP가 안 오면:** OS 안에서 `udpecho`가 도는지(`ps`), 보낸 곳이 `127.0.0.1:5555`인지 확인해요. 다른 프로그램이 UDP 5555를 쓰고 있으면 QEMU가 `Could not set up host forwarding rule`로 멈춰요. 그때는 `src/main.rs`의 5555를 바꿔요.

## 파일 설명 (7단계에서 바뀐 것)

| 파일 | 하는 일 |
|---|---|
| `Cargo.toml`, `src/main.rs` | **실행 도우미**: OVMF 찾기, QEMU 인자 조립, 데이터 디스크 만들기 (새 파일) |
| `build.rs` | **사용자 프로그램 → 램디스크 → 커널 → UEFI/BIOS 이미지** (새로 썼어요) |
| `kernel/Cargo.toml` | 커널 크레이트. 의존성은 `bootloader_api`뿐 |
| `kernel/.cargo/config.toml`, `user/.cargo/config.toml` | `build-std` 설정 (폴더가 나뉘어서 각자 가져요) |
| `kernel/src/main.rs` | 부팅 설정, 부팅 정보 받기(프레임버퍼, 메모리 지도, 램디스크), UEFI/BIOS 알아내기 |
| `kernel/src/console.rs` | **프레임버퍼 글자 콘솔** (새 파일, `vga.rs`를 대신해요) |
| `kernel/src/font.rs`, `kernel/src/FONT-LICENSE.txt` | **8x16 폰트와 라이선스** (새 파일) |
| `kernel/src/memory.rs` | 새 메모리 지도 형식, 1 MiB 아래 건너뛰기 |
| `kernel/src/interrupts.rs` | 타이머에서 커서 깜박이기 |
| `tools/bdf2rs.py` | **BDF 글꼴을 `font.rs`로 바꾸는 도구** (새 파일) |
| 나머지 `kernel/src/*.rs`, `user/`, `rootfs/` | 6단계와 같아요 (`vga::` 대신 `console::`를 불러요) |

---

아래부터는 앞 단계의 설명이에요. **7단계부터 커널 소스는 `kernel/src/`에 있어요.** 아래의 `src/...`는 `kernel/src/...`로, `src/vga.rs`는 `kernel/src/console.rs`로 읽어 주세요. 기능은 모두 그대로 돼요.

## 6단계 기능: 네트워크

6단계에서 붙인 네트워크 카드 드라이버와 TCP/IP 스택은 7단계에서도 그대로 돼요. 아래는 6단계 README의 설명이에요.

![6단계: ifconfig, ping, 내 컴퓨터가 보낸 UDP를 udpecho가 받아 돌려주는 화면](screenshots/stage6/01-ifconfig-ping-udp.png)

### 6단계에서 새로 생긴 것

| 기능 | 파일 | 확인하는 방법 |
|---|---|---|
| PCI 장치 찾기 (설정 공간 읽기, BAR, 버스 마스터 켜기) | `src/pci.rs` | `lspci` |
| e1000 네트워크 카드 드라이버 (MMIO, DMA 링, 인터럽트) | `src/e1000.rs` | 부팅 때 `[ok] e1000 NIC: MAC 52:54:00:12:34:56, IRQ 11, 32 RX + 16 TX ...` |
| 네트워크 태스크와 공통 부분 (받은 패킷 나누기, 타이머, 기다리기) | `src/net/mod.rs` | `ps`에 `net`이 `wait-nic` 상태로 보여요 |
| 바이트 다루기 도우미, Ethernet 머리, 체크섬 | `src/net/wire.rs` | 모든 패킷 |
| ARP (주소 묻기, 답하기, 캐시, 기다리는 패킷 줄) | `src/net/arp.rs` | `arp` |
| ICMP 에코 (ping 답하기, 보내기, "도달할 수 없음" 받기) | `src/net/icmp.rs` | `ping 10.0.2.2` |
| UDP 소켓 (bind, 보내기, 받기, 받는 줄) | `src/net/udp.rs` | `udpecho`, `udpsend` |
| DHCP 클라이언트 (DISCOVER, OFFER, REQUEST, ACK, 대비용 주소) | `src/net/dhcp.rs` | 부팅 때 `[ok] DHCP: 10.0.2.15/255.255.255.0 ...` |
| 작은 TCP 클라이언트 (연결, 재전송, 창 크기, 끊기) | `src/net/tcp.rs` | `http 10.0.2.2 8000 /` |
| 시스템 호출 10개 추가 (23~32번) | `src/syscall.rs`, `user/src/lib.rs` | 아래 "시스템 호출" 표 |
| 기다리는 상태 2개 (`wait-nic`, `wait-net`), 다섯 번째 인자(r8) | `src/task.rs`, `src/scheduler.rs` | `ps` |
| 원하는 IRQ에 처리 함수 걸기, PIC 마스크 풀기 | `src/interrupts.rs`, `src/pic.rs` | 부팅 줄의 `(interrupts)` |
| 셸 명령 `ifconfig`, `dhcp`, `arp`, `lspci`, `netstat` | `user/src/bin/shell.rs` | 아래 "써 볼 명령" |
| 새 프로그램 `ping`, `udpsend`, `udpecho`, `http`, `nslookup` | `user/src/bin/` | 아래 "이렇게 해 보세요" |
| 화면 맨 위 상태 줄에 내 IP | `src/vga.rs` (7단계: `kernel/src/console.rs`) | 오른쪽 위 `ip 10.0.2.15` |
| QEMU에 e1000을 붙이고 UDP 포트 전달 | 7단계: `src/main.rs` (6단계는 `Cargo.toml`의 `run-args`) | `cargo run`만 하면 돼요 |
| 시험용 가짜 DNS 서버 | `tools/fake_dns.py` | `nslookup myos.test 10.0.2.2 5353` |

### 네트워크 시험하기

`cargo run`의 실행 도우미(`src/main.rs`)가 QEMU에 아래를 붙여 줘서 따로 할 일은 없어요.

```
-netdev user,id=net0,hostfwd=udp::5555-:7   # QEMU 사용자 네트워크 + 내 컴퓨터 UDP 5555 -> OS의 UDP 7
-device e1000,netdev=net0                    # 그 네트워크에 e1000 카드를 꽂아요
```

QEMU의 사용자 네트워크(slirp)는 OS가 보기에 이렇게 생긴 작은 가짜 네트워크예요.

```
   my_os (10.0.2.15) ──── 10.0.2.2  게이트웨이 = 내 컴퓨터의 127.0.0.1
                     ├─── 10.0.2.3  DNS (내 컴퓨터의 DNS 설정으로 넘겨줘요 = 바깥 인터넷)
                     └─── DHCP 서버 (QEMU 안에 들어 있어서 늘 10.0.2.15를 줘요)
```

부팅하면 이런 줄들이 보여요. `(interrupts)`는 카드가 인터럽트로 깨워 준다는 뜻이에요.

```
[ok] e1000 NIC: MAC 52:54:00:12:34:56, IRQ 11, 32 RX + 16 TX DMA descriptors
[ok] DHCP: 10.0.2.15/255.255.255.0 gateway 10.0.2.2 dns 10.0.2.3 (interrupts)
```

![6단계 부팅: PCI 장치, e1000, DHCP](screenshots/stage6/02-boot-dhcp.png)

5단계의 디스크(`disk.img`)도 그대로 붙어요. 앞 단계에서 쓰던 `disk.img`를 이 폴더에 복사해 오면 그 파일들이 보여요. 없으면 처음 실행할 때 빈 디스크가 생겨요.

패킷을 파일로 떠 보고 싶으면 `filter-dump`를 붙여요. 모드(`uefi`) 뒤에 쓴 것은 QEMU에 그대로 넘어가요. 만들어진 `.pcap`은 Wireshark로 열어요.

```
cargo run -- uefi -object filter-dump,id=dump0,netdev=net0,file=capture.pcap
```

`screenshots/stage6/sample-capture.pcap`은 이렇게 떠 둔 예예요(DHCP, ARP, ping, UDP 에코, TCP 400 KB 받기, 602개 프레임). Wireshark로 체크섬을 검사해도 틀린 게 없어요.

### 써 볼 명령

셸 안에 들어 있는 명령 (굵은 것이 6단계에서 새로 생긴 것):

| 명령 | 하는 일 |
|---|---|
| **`ifconfig`** | 카드, MAC, IP, 마스크, 게이트웨이, DNS, 주소를 어떻게 얻었는지, 보내고 받은 패킷 수 |
| **`ifconfig IP [MASK [GW]]`** | 고정 주소로 바꿔요. 예: `ifconfig 10.0.2.20 255.255.255.0 10.0.2.2` |
| **`dhcp`** | DHCP로 주소를 다시 받아요(최대 10초) |
| **`arp`** | ARP 캐시(IP와 MAC 짝, 몇 초 전에 알았는지) |
| **`lspci`** | PCI 장치 목록(버스:장치.기능, 제조사, 종류) |
| **`netstat`** | 열려 있는 UDP, TCP 소켓과 TCP 상태 |
| `ls`, `cat`, `echo > 파일`, `cd`, `mkdir`, `rm`, `df`, `sync`, `shutdown`, `format yes`, `ps`, `kill`, `sleep`, `mem`, `clear`, `exit` | 5단계와 같아요 |

`/bin`의 새 프로그램:

| 프로그램 | 하는 일 |
|---|---|
| **`ping IP [횟수]`** | ICMP 에코를 1초마다 보내고(기본 4번) 왕복 시간과 통계를 보여요 |
| **`udpecho [포트]`** | 그 포트(기본 7)로 온 UDP를 그대로 돌려보내요. Ctrl+C로 멈춰요 |
| **`udpsend IP 포트 글`** | UDP 하나를 보내고 2초 동안 답을 기다려요 |
| **`http IP 포트 [경로]`** | TCP로 연결해서 HTTP/1.0 GET을 보내고 답을 보여요(앞 3 KiB, 나머지는 바이트 수만) |
| **`nslookup 이름 [서버 [포트]]`** | DNS로 이름의 IPv4 주소(A 레코드)를 찾아요 |
| `cp`, `hello`, `counter`, `bad` | 5단계와 같아요 |

### 이렇게 해 보세요

1. **주소 보기와 ping.**
   ```
   ifconfig
   ping 10.0.2.2
   arp
   ```
   `64 bytes from 10.0.2.2: icmp_seq=1 ttl=255 time=0.6 ms`처럼 답이 오고, `arp`에 10.0.2.2의 MAC(`52:55:0a:00:02:02`)이 보여요. 처음 한 번은 ARP로 MAC을 묻느라 조금 더 걸려요. 자기 주소(`ping 10.0.2.15`)도 돼요. 없는 주소(`ping 10.0.2.77`)는 `request timeout`이 나고, ARP 답이 끝내 없으면 `no route to host (nobody answered ARP)`가 나요.

2. **내 컴퓨터에서 OS로 UDP 보내기.** OS 안에서 `udpecho &`를 쳐서 뒤에서 돌려 두고, 내 컴퓨터의 다른 터미널에서 보내 보세요. QEMU가 내 컴퓨터의 UDP 5555를 OS의 UDP 7로 넘겨줘요.
   ```
   # macOS/Linux
   echo "hello my_os" | nc -u -w1 127.0.0.1 5555
   # 어디서나 (파이썬)
   python3 -c "import socket;s=socket.socket(2,2);s.settimeout(2);s.sendto(b'hello my_os',('127.0.0.1',5555));print(s.recv(100))"
   ```
   OS 화면에 `#1 10.0.2.2:포트 11 bytes: hello my_os`가 찍히고, 내 컴퓨터에는 보낸 글자가 그대로 돌아와요. (맨 위 그림)

3. **웹 페이지 받아 오기 (TCP).** 내 컴퓨터에서 작은 웹 서버를 켜요. `--bind 127.0.0.1`을 붙이면 내 컴퓨터 밖에서는 못 들어와요.
   ```
   python3 -m http.server 8000 --bind 127.0.0.1
   ```
   OS에서 `http 10.0.2.2 8000 /`를 치면 디렉터리 목록 HTML이 와요. 큰 파일도 받아져요(시험할 때 400 KB 파일이 3초쯤에 한 바이트도 안 틀리고 왔어요). 아무도 안 듣는 포트(`http 10.0.2.2 8001 /`)는 `connection refused`예요. 받는 도중에 다른 줄에서 `netstat`을 보면 `ESTABLISHED`가 보여요.

4. **이름 찾기 (DNS).** 기본 DNS 10.0.2.3은 내 컴퓨터의 DNS를 거쳐 **바깥 인터넷**에 물어요. 바깥에 닿지 않고 해 보려면 들어 있는 가짜 DNS 서버를 쓰세요.
   ```
   python3 tools/fake_dns.py            # 내 컴퓨터에서
   nslookup myos.test 10.0.2.2 5353     # OS에서 -> 10.0.2.2
   nslookup nope.test 10.0.2.2 5353     # -> no such name (NXDOMAIN)
   ```
   `nslookup example.com`처럼 서버를 안 주면 진짜 DNS에 물어요(인터넷이 되는 컴퓨터라면 답이 와요).

   ![http, nslookup, netstat, lspci](screenshots/stage6/03-http-dns-lspci.png)

5. **주소 바꾸기.** `ifconfig 10.0.2.20 255.255.255.0 10.0.2.2`로 바꾸고 `ping 10.0.2.2`를 해 보세요. 상태 줄의 IP도 바뀌어요. `dhcp`를 치면 다시 10.0.2.15를 받아요.

6. **DHCP 서버가 없을 때.** 아래 7번처럼 `socket` 네트워크로 켜면 DHCP 서버가 없어요. 2초 간격으로 네 번 물어보고(약 8초) 답이 없으면 대비용 주소 10.0.2.15/24(게이트웨이 10.0.2.2)를 써요. `ifconfig`에 `address from fallback`이라고 나와요.

   ![DHCP가 답하지 않아서 대비용 주소를 쓴 화면](screenshots/stage6/07-dhcp-fallback.png)

7. **OS 두 대끼리 ping.** QEMU의 사용자 네트워크에서는 내 컴퓨터가 OS로 ping을 보낼 수 없어요. 대신 QEMU 두 개를 가상 케이블(`-netdev socket`)로 이으면 서로 ping을 주고받을 수 있어요. 7단계에서는 실행 도우미의 환경 변수 두 개로 해요. `MYOS_DISK`는 데이터 디스크(같은 디스크를 두 QEMU가 열 수 없어서 따로 줘요), `MYOS_NET`은 네트워크 인자를 통째로 바꿔요. 두 터미널에서 각각(macOS/Linux 기준, Windows PowerShell은 `$env:MYOS_DISK="a.img"`처럼 먼저 정해요):
   ```
   cp disk.img a.img; cp disk.img b.img
   # 터미널 A
   MYOS_DISK=a.img MYOS_NET="-netdev socket,id=n0,listen=:12345 -device e1000,netdev=n0,mac=52:54:00:00:00:0a" cargo run
   # 터미널 B (A가 켜진 뒤에)
   MYOS_DISK=b.img MYOS_NET="-netdev socket,id=n0,connect=127.0.0.1:12345 -device e1000,netdev=n0,mac=52:54:00:00:00:0b" cargo run
   ```
   (7단계에서 UEFI로 다시 해 봤어요. B에서 A로 ping 3번 모두 `ttl=64`, `udpsend`의 답 `hi`가 왔어요.)
   DHCP가 없으니 각자 주소를 정해요. A에서 `ifconfig 192.168.50.1 255.255.255.0 192.168.50.1`, `udpecho &`. B에서 `ifconfig 192.168.50.2 255.255.255.0 192.168.50.1`, `ping 192.168.50.1`, `udpsend 192.168.50.1 7 hi`. 답의 `ttl=64`가 **우리 OS가 보낸 답**이라는 표시예요(QEMU 게이트웨이는 255로 답해요). MAC은 꼭 서로 다르게 줘야 해요.

   ![B: A로 ping과 UDP (7단계, UEFI)](screenshots/04-two-machines-B.png)
   ![A: B가 보낸 UDP를 돌려주는 화면 (7단계, UEFI)](screenshots/05-two-machines-A.png)

## 왜 e1000인가

QEMU가 흉내 내는 카드 중에 RTL8139, e1000, virtio-net을 놓고 골랐어요.

- **e1000을 고른 이유:** QEMU의 x86 기본 카드라서 옵션 없이도 늘 있어요. 그리고 요즘 카드들(인텔 igb, ixgbe, 그리고 virtio도)과 같은 **설명서 링 + DMA** 방식이에요. 여기서 익힌 구조가 그대로 이어져요. 인텔 8254x 매뉴얼이 공개돼 있어서 레지스터 하나하나를 확인하며 쓸 수 있어요.
- **RTL8139가 아닌 이유:** 구조는 더 단순하지만, 받기 버퍼가 **8 KiB가 넘는 연속된 물리 메모리 한 덩어리**여야 하고, 보내기 칸이 4개뿐이고, 패킷이 그 버퍼 안에 줄줄이 붙어 와서 감싸 도는 처리를 직접 해야 해요. 오래된 방식이라 다른 카드로 옮겨 갈 때 쓸모가 적어요.
- **virtio-net이 아닌 이유:** 빠르지만 "가상 장치" 전용 규약(virtqueue, 기능 협상)을 먼저 익혀야 해요. 진짜 하드웨어를 흉내 낸 카드부터 해 보는 게 공부에 낫다고 봤어요. 다음 단계 아이디어로 남겨 뒀어요.

## 네트워크는 이렇게 층층이 쌓여 있어요

```
 사용자 프로그램   ping   udpecho/udpsend   http        nslookup        셸: ifconfig arp netstat
 (링 3)             │          │              │             │
 ─────────────────┼──────────┼──────────────┼─────────────┼───── int 0x80 (시스템 호출 23~32)
 커널              │       UDP 소켓        TCP 연결        (UDP 소켓)
                   │          │              │
                 ICMP        UDP            TCP           DHCP(UDP 67/68 위)
                   └──────────┴──────┬───────┘
                                   IPv4  (체크섬, 내 주소인지, 게이트웨이로 보낼지)
                                     │
                                    ARP  (IP -> MAC, 캐시, 답 올 때까지 패킷 붙잡아 두기)
                                     │
                                  Ethernet (목적지 MAC, 보낸 MAC, 종류 0x0800/0x0806)
                                     │
                  net 태스크 ◄── 깨움 ── NIC 인터럽트 처리 (IRQ 11)
                                     │
                                e1000 드라이버  ── MMIO 레지스터 (BAR0)
                                     │
                       ┌─────────────┴─────────────┐
                    받기 링 32칸                  보내기 링 16칸   (메모리, 카드가 DMA로 읽고 써요)
                       └─────────── e1000 카드 ────┘
```

### PCI: 카드 찾기 (`src/pci.rs`)

PCI 장치마다 256바이트짜리 "설정 공간"이 있어요. I/O 포트 `0xCF8`에 "버스, 장치, 기능, 몇 번째 칸"을 쓰고 `0xCFC`에서 읽으면 그 칸이 나와요. 버스 0~255, 장치 0~31, 기능 0~7을 훑으며 제조사 번호가 `0xFFFF`(없음)가 아닌 것을 모아요. QEMU에서는 6개(호스트 브리지, ISA 브리지, IDE, ACPI, VGA, 이더넷)가 나와요.

카드를 찾으면 두 가지를 더 봐요. **BAR0**(레지스터가 보이는 물리 주소)와 **인터럽트 줄**(설정 공간 0x3C, QEMU에서는 11). 그리고 명령 레지스터의 **메모리 접근**과 **버스 마스터**(카드가 스스로 메모리를 읽고 쓰는 것, 즉 DMA) 비트를 켜요.

### e1000 드라이버 (`src/e1000.rs`)

1. **레지스터 연결.** BAR0의 물리 주소(128 KiB)를 커널 가상 주소 `0x5800_0000_0000`에 **캐시 끄고** 매핑해요. 캐시를 켜면 레지스터를 읽을 때 옛값이 나올 수 있어요. 레지스터는 늘 `read_volatile`/`write_volatile`로만 만져요.
2. **리셋과 MAC.** CTRL에 리셋 비트를 쓰고 기다린 뒤, 인터럽트를 모두 막고, MAC 주소를 EEPROM에서 읽어요(못 읽으면 리셋 뒤 RAL/RAH 레지스터에 있는 값을 써요). 링크를 올리고(SLU), 멀티캐스트 표를 비워요.
3. **링 만들기.** 받기 링 32칸, 보내기 링 16칸의 설명서(칸마다 16바이트: 버퍼 물리 주소, 길이, 상태)와 칸마다 2 KiB 버퍼를 만들어요. 링의 물리 주소와 길이를 RDBAL/RDLEN, TDBAL/TDLEN에 알려 주고, 받기 꼬리(RDT)를 끝 칸으로 둬서 "다 비어 있어요"라고 알려요.
4. **받기.** 카드는 패킷을 받으면 빈 칸의 버퍼에 DMA로 쓰고 그 칸의 상태에 DD(다 됐음)를 켜요. 드라이버는 다음 칸부터 DD가 켜진 칸을 꺼내 복사하고, 상태를 지우고, RDT를 그 칸으로 옮겨요.
5. **보내기.** 꼬리(TDT) 칸의 버퍼에 패킷을 복사하고, 명령에 EOP(패킷 끝), IFCS(체크섬 붙이기), RS(다 보내면 표시해 줘)를 켜고, TDT를 한 칸 밀어요. 쓰려는 칸이 아직 DD가 아니면(카드가 16칸을 다 못 보냈으면) 그 패킷은 버리고 `TX dropped`를 세요.
6. **인터럽트.** "받았음(RXT0)", "링크 바뀜", "받기 칸이 모자람" 원인만 켜요. 처리 함수는 ICR을 읽어(읽으면 지워져요) 원인을 지우고, EOI를 보내고, net 태스크를 깨우는 것만 해요. 인터럽트 안에서 오래 일하지 않기 위해서예요.

카드가 DMA로 쓰는 메모리는 **물리 주소가 연속**이어야 해서, 링과 버퍼는 프레임 할당기에서 한 페이지씩(4 KiB = 버퍼 2개) 받아 써요.

### net 태스크와 기다리기 (`src/net/mod.rs`)

네트워크 일은 커널 태스크 `net` 하나가 다 해요. 이 태스크는 이렇게 돌아요.

```
loop {
    받기 링에서 패킷을 모두 꺼내 Ethernet 종류별로 나눠 처리
    타이머 일: ARP 다시 묻기, DHCP 다시 보내기, TCP 재전송, 버려진 소켓 정리
    무언가 바뀌었으면 기다리는 사용자 프로세스들 깨우기
    다음 패킷이나 다음 타이머까지 잠자기 (wait-nic)
}
```

사용자 프로그램이 `ping`이나 `recv`를 부르면 그 프로세스는 `wait-net` 상태로 잠들어요. net 태스크가 답을 넣고 깨워 주거나, 시간이 다 되면 타이머가 깨워요. "조건 확인"과 "잠들기"는 인터럽트를 끈 채 한 번에 해서, 그 틈에 답이 와서 깨움을 놓치는 일이 없어요. 패킷이 오면 IRQ 처리 함수가 net 태스크를 바로 깨우고 다음 차례로 넘겨서, ping의 왕복 시간이 1 ms 아래로 나와요.

스택 전체(`Stack`: 설정, ARP 캐시, 소켓들)는 잠금 하나로 지켜요. CPU가 하나이고 시스템 호출은 인터럽트를 끈 채 돌아서, 이렇게 단순하게 해도 충분해요.

### 각 층이 하는 일

- **Ethernet** (`wire.rs`, `mod.rs`): 앞 14바이트 = 받는 MAC 6, 보낸 MAC 6, 종류 2(`0x0800` IPv4, `0x0806` ARP). 내 MAC이나 모두에게(`ff:ff:ff:ff:ff:ff`)가 아니면 버려요.
- **ARP** (`arp.rs`): "10.0.2.2는 누구예요?"를 모두에게 묻고 답에서 MAC을 배워 캐시에 넣어요(10분간 유효). 답을 기다리는 동안 보내려던 패킷은 줄에 붙잡아 두었다가 답이 오면 보내요. 1초마다 다시 묻고 세 번째도 답이 없으면 포기해요. 남이 나를 물으면 답해 주고, 묻는 쪽의 주소도 배워 둬요.
- **IPv4** (`mod.rs`): 머리 20바이트. 체크섬, 버전, 길이를 확인하고, 받는 주소가 나(또는 모두에게)인 것만 받아요. 보낼 때는 받는 주소가 같은 네트워크(마스크로 비교)면 그 주소로, 아니면 **게이트웨이**로 ARP를 해요. 내 주소로 보내는 건 카드로 안 보내고 바로 받은 것으로 처리해요(루프백).
- **ICMP** (`icmp.rs`): 에코 요청(종류 8)이 오면 같은 내용으로 에코 응답(종류 0)을 보내요. `ping`이 보낸 요청의 응답은 id(=프로세스 번호)와 순번으로 짝을 맞춰 왕복 시간을 재요. 시간은 CPU의 TSC로 마이크로초까지 재요. "목적지에 갈 수 없음"(종류 3)도 받아서 알려 줘요.
- **UDP** (`udp.rs`): 머리 8바이트(포트 2개, 길이, 체크섬). 체크섬은 가짜 머리(보낸/받는 IP 포함)까지 넣어 계산해요. 소켓마다 받은 데이터그램 줄(최대 16개, 넘치면 버려요)이 있어요. 아무도 안 쓰는 포트로 오면 ICMP "포트에 갈 수 없음"으로 답해요.
- **DHCP** (`dhcp.rs`): UDP 68→67로 DISCOVER, OFFER, REQUEST, ACK 네 번 주고받아 주소, 마스크, 게이트웨이, DNS를 받아요. 2초마다 다시 보내고 네 번째에도 답이 없으면 포기하고, 주소가 없으면 대비용 고정 주소를 써요.
- **TCP** (`tcp.rs`): 클라이언트만 돼요. SYN → SYN+ACK → ACK로 연결하고(MSS 옵션을 주고받아요), 보낸 바이트는 확인(ACK)받을 때까지 보내기 버퍼(16 KiB)에 들고 있다가 1초 안에 확인이 없으면 다시 보내요(기다리는 시간을 매번 두 배로, 여섯 번까지). 상대가 알려 준 창(window) 크기를 넘게 보내지 않아요. 받은 데이터는 순서대로 온 것만 받기 버퍼(32 KiB)에 쌓고, 버퍼에 남은 자리를 내 창 크기로 알려서 상대가 너무 빨리 보내지 않게 해요. 끊을 때는 FIN을 주고받고, RST를 받으면 `connection reset`, 연결할 때 RST가 오면 `connection refused`예요.
- **DNS** (`user/src/bin/nslookup.rs`): 커널이 아니라 사용자 프로그램이 UDP 소켓으로 해요. 질문 패킷을 만들어 53번(또는 준 포트)으로 보내고, 답의 압축된 이름을 건너뛰며 A 레코드를 찾아요. 1초씩 세 번 기다려요.

### 사용자 프로그램 쪽: 시스템 호출과 소켓

UDP와 TCP 소켓은 **파일 번호(fd)** 로 돌아와요. 그래서 `read`, `write`, `close`가 소켓에도 돼요(TCP는 `write`가 다 보낼 때까지 기다리고, `read`는 받은 만큼 돌려주고 끝이면 0). 프로그램이 소켓을 안 닫고 끝나도 커널이 정리해요(TCP는 RST를 보내요). 사용자 라이브러리(`user/src/lib.rs`)에는 `UdpSocket`, `TcpStream`, `ping`, `net_info` 같은 감싼 함수가 있어요. 주소는 `Ipv4::parse("10.0.2.2")`로 만들어요.

### 시스템 호출 (6단계에서 늘어난 것)

인자는 `rdi, rsi, rdx, r10, r8` 순서예요(r8은 이번에 늘어난 다섯 번째 인자). IP 주소는 32비트 숫자(10.0.2.2 = `0x0a000202`)로 넘겨요.

| 번호 | 이름 | 인자 | 돌려주는 것 |
|---|---|---|---|
| 23 | `net_info` | 구조체 주소 | 카드, 주소, 통계를 120바이트 구조체에 채워요 |
| 24 | `net_config` | 0=DHCP / 1=고정(ip, mask, gw) / 2=DNS(ip) | DHCP면 받은 IP, 아니면 0 |
| 25 | `arp_list` | 배열 주소, 최대 개수 | 채운 개수 (한 칸 16바이트) |
| 26 | `ping` | ip, 순번, 제한 시간(ms), 결과 주소 | 0 (결과: 왕복 마이크로초, TTL, 바이트) |
| 27 | `udp_bind` | 포트(0이면 아무거나) | fd |
| 28 | `udp_send` | fd, 버퍼, 길이, `ip<<16 \| port` | 보낸 바이트 (최대 1472) |
| 29 | `udp_recv` | fd, 버퍼, 길이, 제한 시간(ms, 0=무한), 보낸 이 주소를 적을 곳 | 받은 바이트 |
| 30 | `tcp_connect` | ip, 포트, 제한 시간(ms) | fd |
| 31 | `lspci` | 배열 주소, 최대 개수 | 채운 개수 (한 칸 16바이트) |
| 32 | `netstat` | 배열 주소, 최대 개수 | 채운 개수 (한 칸 24바이트) |

새 오류 번호(리눅스와 같은 번호): `no device`(19), `address in use`(98), `network unreachable`(101), `connection reset`(104), `not connected`(107), `timed out`(110), `connection refused`(111), `host unreachable`(113).

### 6단계 파일 설명

| 파일 | 하는 일 |
|---|---|
| `src/main.rs` | 초기화 순서(PCI 훑기, e1000 켜기, 네트워크 스택과 DHCP 추가), 셸 띄우기, 패닉 핸들러 |
| `src/pci.rs` | **PCI 설정 공간 읽기, 장치 목록, BAR, 버스 마스터** (6단계 새 파일) |
| `src/e1000.rs` | **e1000 드라이버: 리셋, MAC, DMA 링, 보내기, 받기, 인터럽트** (새 파일) |
| `src/net/mod.rs` | **스택 상태, net 태스크, Ethernet/IPv4 처리, 보내기 경로, 기다리기, 시간** (새 파일) |
| `src/net/wire.rs` | **빅 엔디언 읽고 쓰기, 주소 타입, 인터넷 체크섬** (새 파일) |
| `src/net/arp.rs`, `icmp.rs`, `udp.rs`, `dhcp.rs`, `tcp.rs` | **층마다 한 파일** (새 파일) |
| `src/syscall.rs` | 시스템 호출. 네트워크 호출 10개, 다섯 번째 인자, 소켓을 fd로 다루기가 늘었어요 |
| `src/task.rs`, `src/scheduler.rs` | `wait-nic`/`wait-net` 상태, net 태스크 깨우기, 소켓 핸들이 늘었어요 |
| `src/interrupts.rs`, `src/pic.rs` | 카드의 IRQ에 처리 함수를 걸고 그 줄의 마스크를 풀어요 |
| `src/memory.rs` | 카드 레지스터를 캐시 없이 매핑하는 `map_mmio` |
| `src/vga.rs` | 상태 줄에 내 IP |
| `src/ata.rs`, `src/diskfs.rs`, `src/vfs.rs` | 5단계의 디스크 드라이버와 MyFS (그대로) |
| `src/process.rs`, `src/fs.rs`, `src/kstack.rs`, `src/gdt.rs`, `src/keyboard.rs`, `src/allocator.rs`, `src/lock.rs`, `src/serial.rs`, `src/port.rs` | 5단계와 거의 같아요 |
| `user/src/lib.rs` | 사용자 라이브러리 `ulib`. `Ipv4`, `UdpSocket`, `TcpStream`, `ping`, `net_info` 등이 늘었어요 |
| `user/src/bin/*.rs` | shell, ls, cat, cp, hello, counter, bad, **ping, udpecho, udpsend, http, nslookup** |
| `tools/myfs_inspect.py` | 내 컴퓨터에서 `disk.img`를 읽어 보는 도구 |
| `tools/fake_dns.py` | **바깥 인터넷 없이 nslookup을 시험하는 가짜 DNS 서버** |
| `screenshots/` | 7단계 화면, 6단계 화면과 `sample-capture.pcap`(패킷 캡처 예)은 `stage6/`, 5단계 화면은 `stage5/` |

### 네트워크의 한계


- **IPv4만, 카드는 한 장만 돼요.** IPv6, 여러 카드, 라우팅 표(같은 네트워크가 아니면 모두 게이트웨이로)가 없어요. 멀티캐스트도 받지 않아요.
- **IP 조각(fragment)을 다루지 않아요.** 조각난 패킷은 버리고, 보낼 때도 한 패킷(1500바이트)에 맞는 것만 보내요. UDP는 한 번에 1472바이트까지예요.
- **TCP는 클라이언트만, 그리고 아주 작아요.** 서버(`listen`/`accept`)가 없어요. 순서가 어긋나 온 조각은 버리고 다시 받아요. 재전송은 확인 안 된 것을 처음부터 다시 보내는 방식(go-back-N)이라 손실이 많은 망에서는 느려요. 혼잡 제어(느린 시작 등)와 TIME_WAIT가 없어요. 같은 네트워크 안이라서 이걸로 충분했어요.
- **DHCP 주소를 갱신(renew)하지 않아요.** 받은 주소를 계속 써요. QEMU에서는 하루짜리라 문제없지만 진짜 네트워크라면 시간이 지나면 다시 `dhcp`를 쳐야 해요. 대비용 주소는 QEMU 기본값으로 정해져 있어요.
- **처음 가는 주소는 ARP를 먼저 해요.** 답이 없는 주소로 ping하면 1초씩 세 번 묻는 동안 `request timeout`이 먼저 나오고, 그 뒤에 `no route to host`가 나와요.
- **QEMU 사용자 네트워크의 성질:** 내 컴퓨터에서 OS로 ping을 보낼 수 없고(ICMP를 넘겨주지 않아요), 들어오는 연결은 `hostfwd`로 정한 포트만 돼요. OS끼리 ping은 "OS 두 대끼리 ping"처럼 하면 돼요.
- **DNS는 A 레코드만, 커널이 아니라 `nslookup`이 직접 해요.** 다른 프로그램이 이름을 쓰려면 먼저 `nslookup`으로 주소를 찾아야 해요. 기본 DNS(10.0.2.3)는 바깥 인터넷에 묻는다는 점도 기억하세요.
- **소켓도 파일 번호를 써서, 프로그램 하나가 파일과 소켓을 합쳐 16개까지 열 수 있어요.** 넘으면 `too many open files`예요. UDP 소켓의 받는 줄은 16개라서, 꺼내 가지 않으면 그 뒤로 온 것은 버려요.
- **진짜 하드웨어에서는 시험하지 않았어요.** QEMU 8.2.2의 e1000에서만 확인했어요.

## 5단계 기능: 디스크와 MyFS

5단계에서 만든 디스크 기능은 7단계에서도 그대로 돼요(UEFI에서 쓴 파일을 BIOS로 켜서 읽는 것까지 확인했어요). 아래는 5단계 README의 설명이에요.

### 5단계에서 새로 생긴 것

| 기능 | 파일 | 확인하는 방법 |
|---|---|---|
| ATA PIO 디스크 드라이버 (IDENTIFY, 섹터 읽기, 쓰기, 캐시 비우기) | `src/ata.rs` | 부팅 때 `[ok] ATA disk found: primary slave, QEMU HARDDISK, 4096 KiB` |
| 디스크 파일 시스템 MyFS (포맷, 마운트, 파일, 디렉터리, 지우기) | `src/diskfs.rs` | `[ok] MyFS mounted on /disk: ...`, `/disk` 아래의 모든 파일 명령 |
| 램디스크와 디스크를 한 경로 트리로 묶기 (`/disk` 마운트) | `src/vfs.rs` | `ls /`에 `disk/`가 보여요 |
| 빈 디스크 이미지 자동 생성 | `build.rs` | 처음 `cargo run`하면 프로젝트 폴더에 `disk.img`(4 MiB)가 생겨요 |
| 시스템 호출 4개 추가: sync, statfs, format, shutdown | `src/syscall.rs`, `user/src/lib.rs` | `sync`, `df`, `format yes`, `shutdown` |
| 셸 명령 `df`, `sync`, `shutdown`(`poweroff`), `format` | `user/src/bin/shell.rs` | 아래 "써 볼 명령" |
| 파일 복사 프로그램 `cp` | `user/src/bin/cp.rs` | `cp /bin/hello /disk/hello` |
| 깔끔하게 안 꺼졌을 때 경고 | `src/diskfs.rs`, `src/main.rs` | QEMU를 그냥 닫고 다시 켜면 노란 `[!!] disk was not shut down cleanly` |
| QEMU 전원 끄기 | `src/syscall.rs` | `shutdown`을 치면 QEMU 창이 닫혀요 |
| 내 컴퓨터에서 디스크 이미지 들여다보기 | `tools/myfs_inspect.py` | `python3 tools/myfs_inspect.py disk.img` |

### 재부팅해도 남는지 확인하기

1. **디스크에 쓰기.** 아래를 차례로 쳐 보세요.
   ```
   echo hello from stage 5 > /disk/note.txt
   echo this line survives a reboot >> /disk/note.txt
   mkdir /disk/projects
   cp /bin/hello /disk/projects/hello
   ls /disk
   df
   ```
   `df`에서 MyFS 줄의 SAVED가 `yes`예요. 램디스크(`/`)는 `no`예요.

   ![디스크에 쓰고 df로 보기](screenshots/stage5/02-write-df.png)

2. **끄기.** `shutdown`을 치면 `disk synced and marked clean. powering off...`가 뜨고 QEMU 창이 닫혀요.

3. **다시 켜기.** `cargo run`을 다시 하세요. 이번에는 포맷 메시지 없이 `mount #2`로 붙어요. 그리고:
   ```
   cat /disk/note.txt
   ls /disk/projects
   /disk/projects/hello
   ```
   두 줄이 그대로 나오고, 디스크에서 읽어 온 `hello`도 실행돼요.

   ![재부팅한 뒤에도 파일이 남아 있는 화면](screenshots/stage5/03-after-reboot.png)

4. **지우고 용량 보기.** `rm /disk/projects`는 `directory not empty`로 거절돼요. 안의 파일부터 지우고 디렉터리를 지운 뒤 `df`를 보면 USED가 줄어 있어요. 빈 디스크라도 34 KiB는 늘 쓰여 있는데, 슈퍼블록, 비트맵, 아이노드 표 자리예요.

   ![rm과 df](screenshots/stage5/04-rm-df.png)

5. **그냥 꺼 보기.** 파일을 하나 쓰고 `shutdown` 대신 QEMU 창을 닫아 보세요. 다시 켜면 노란 경고가 떠요. 그래도 파일은 남아 있어요. MyFS는 쓰는 즉시 디스크에 쓰기 때문이에요(아래 "지금의 한계"의 주의도 읽어 보세요).

   ![깔끔하게 안 꺼졌을 때의 경고](screenshots/stage5/05-unclean.png)

6. **디스크를 꽉 채워 보기.** 작은 디스크(`truncate -s 128K small.img`)로 켜고 `cp /bin/shell /disk/s1`을 s4까지 해 보면, 네 번째에서 `no space left`가 나요.

   ![꽉 찬 디스크](screenshots/stage5/06-disk-full.png)

7. **포맷하기.** `format yes`를 치면 `/disk`가 비어요. `rm /disk`는 `busy (in use)`로 거절돼요(마운트 지점이라서). 27자보다 긴 이름은 `invalid argument`예요.

   ![format과 예외 상황](screenshots/stage5/07-format.png)

OS를 켜지 않고 디스크 안을 보고 싶으면 내 컴퓨터에서:

```
python3 tools/myfs_inspect.py disk.img              # 슈퍼블록, 사용량, 전체 파일 트리
python3 tools/myfs_inspect.py disk.img /note.txt    # 파일 하나의 내용 (/disk를 뗀 경로)
```


## 디스크 드라이버는 디스크와 이렇게 이야기해요

### 왜 ATA PIO인가

QEMU가 흉내 내는 PC에는 옛날식 IDE(ATA) 하드디스크 컨트롤러가 있어요. 디스크와 이야기하는 방법은 여러 가지예요.

| 방법 | 장점 | 단점 |
|---|---|---|
| **ATA PIO** (이번에 고른 것) | I/O 포트 몇 개에 값을 쓰고 읽기만 하면 돼요. PCI도, 메모리 매핑도, 인터럽트도 필요 없어요 | CPU가 데이터를 2바이트씩 직접 옮겨서 느려요 |
| ATA DMA | 디스크가 메모리에 직접 써서 빨라요 | PCI 장치를 찾고, 물리 주소 표를 만들고, 인터럽트를 받아야 해요 |
| AHCI(SATA), virtio-blk, NVMe | 요즘 방식, 훨씬 빨라요 | PCI 설정과 메모리 속 명령 큐, 인터럽트까지 다 필요해요 |

처음 만드는 드라이버로는 동작 원리가 다 보이는 ATA PIO가 가장 좋다고 봤어요. 코드 전체가 `src/ata.rs` 한 파일이에요. PCI 열거나 DMA는 다음에 해 볼 거리로 남겼어요.

### 어디에 붙어 있나

PC에는 IDE 버스가 두 개 있고, 버스마다 디스크를 두 대(master, slave) 붙일 수 있어요. QEMU에서 OS 부팅 이미지는 1번 버스의 master(`index=0`)예요. 그래서 데이터 디스크는 **1번 버스의 slave(`index=1`)** 에 붙였어요. 거기 없으면 2번 버스의 master(`index=2`)도 찾아봐요. 1번 버스는 I/O 포트 0x1F0~0x1F7과 0x3F6을 써요.

| 포트 | 읽을 때 | 쓸 때 |
|---|---|---|
| 0x1F0 | 데이터 (16비트씩) | 데이터 (16비트씩) |
| 0x1F1 | 오류 내용 | (안 써요) |
| 0x1F2 | | 몇 섹터를 읽고 쓸지 |
| 0x1F3, 0x1F4, 0x1F5 | | 섹터 번호(LBA) 0~7, 8~15, 16~23비트 |
| 0x1F6 | | 어느 디스크(master/slave), LBA 방식, LBA 24~27비트 |
| 0x1F7 | 상태 | 명령 |
| 0x3F6 | 상태 (읽어도 아무 일 안 생기는 사본) | 제어: 인터럽트 끄기(nIEN), 리셋 |

상태 바이트에서 보는 비트는 넷이에요: **BSY**(바쁨, 다른 비트는 믿지 마세요), **DRQ**(데이터를 주고받을 준비 됨), **ERR**(오류, 0x1F1에 이유), **DF**(장치 고장).

### 한 섹터를 읽는 순서

1. 제어 포트에 nIEN을 써서 디스크 인터럽트를 꺼요. 인터럽트 대신 상태를 계속 물어보는 **폴링** 방식이라서요.
2. 0x1F6에 "slave, LBA 방식, LBA 위 4비트"를 쓰고, 상태를 네 번 읽어 **400 ns를 기다려요.** 디스크를 고른 직후의 상태 값은 아직 믿을 수 없어서 규격이 이렇게 정해 뒀어요.
3. BSY가 꺼질 때까지 기다려요.
4. 0x1F2에 섹터 수, 0x1F3~0x1F5에 LBA, 0x1F7에 명령 `0x20`(READ SECTORS)을 써요.
5. 섹터마다: BSY가 꺼지고 DRQ가 켜질 때까지 기다리고, 그때 ERR나 DF가 켜져 있으면 오류로 끝내요. 괜찮으면 0x1F0에서 16비트를 256번 읽어요(512바이트).

쓰기는 명령이 `0x30`(WRITE SECTORS)이고 5번에서 256번 쓰는 것만 달라요. 다 쓴 뒤 BSY가 꺼지길 기다려 오류를 한 번 더 확인해요. 디스크 안의 쓰기 캐시까지 비우려면 `0xE7`(CACHE FLUSH)을 보내요. `sync`와 `shutdown`이 이걸 해요.

부팅할 때는 `0xEC`(IDENTIFY)로 디스크에게 자기소개를 시켜요. 상태가 0이면 디스크가 없는 거고, 0x1F4/0x1F5에 특별한 값이 보이면 ATA가 아니라 CD-ROM(ATAPI) 같은 거예요. 제대로 된 디스크면 512바이트 정보에서 모델 이름과 전체 섹터 수(28비트 LBA라 최대 128 GiB)를 꺼내요.

**기다릴 때는 늘 상한이 있어요.** 상태를 천만 번 물어봐도 BSY가 안 꺼지면 `Timeout` 오류를 돌려줘요. 디스크가 고장 나도 커널이 영원히 멈추지 않아요. 오류는 `AtaError`(NoDevice, NotAta, Timeout, DeviceError, DeviceFault, OutOfRange)로 구분하고, 사용자 프로그램에는 -5(disk I/O error)로 전해져요.

**PIO 중에는 CPU가 데이터를 옮기느라 바빠요.** 시스템 호출은 인터럽트가 꺼진 채로 돌기 때문에, 큰 파일을 한 번에 쓰면 그동안 키보드와 타이머가 밀려요. 그래서 디스크 쪽 읽기와 쓰기는 **4 KiB씩 끊어서** 하고, 사이마다 `sti; nop; cli`로 아주 잠깐 인터럽트를 받아 줘요(`src/vfs.rs`의 `let_interrupts_in`). 처음에 이게 없을 때는 큰 파일을 복사하는 동안 친 글자가 사라졌어요.

## 디스크 위의 배치: MyFS

디스크는 512바이트 섹터의 줄이에요. MyFS는 섹터 두 개를 묶어 **1 KiB 블록** 단위로 써요. 4 MiB 디스크라면 블록이 4096개예요.

```
블록 번호:  0        1        2 ............ 33   34 .................... 4095
          +--------+--------+------------------+----------------------------+
          | 슈퍼   | 블록   | 아이노드 표       | 데이터 블록                  |
          | 블록   | 비트맵 | (512개 x 64바이트) | (파일 내용, 디렉터리 내용,    |
          |        |        |  = 32블록         |  간접 블록)                 |
          +--------+--------+------------------+----------------------------+
```

크기는 포맷할 때 디스크 크기에 맞춰 정해요. 아이노드 수는 블록 수의 1/8(32~8192개), 비트맵은 블록 하나가 8192블록을 맡아요. 4 MiB 디스크는 위 그림처럼 1 + 1 + 32 = 34블록이 늘 쓰여 있어요.

**슈퍼블록(블록 0)** 은 디스크 전체의 설명서예요. 모든 숫자는 리틀 엔디언 32비트예요.

| 위치 | 내용 |
|---|---|
| 0~7 | 표시 `MYOSDISK`. 이게 없으면 빈 디스크로 보고 포맷해요 |
| 8 | 형식 버전 (1) |
| 12 | 블록 크기 (1024) |
| 16, 20 | 전체 블록 수, 아이노드 수 |
| 24, 28 | 비트맵 시작 블록, 비트맵 블록 수 |
| 32, 36 | 아이노드 표 시작 블록, 블록 수 |
| 40 | 데이터 시작 블록 |
| 44 | 상태: 1 = 깔끔하게 내림, 2 = 붙어서 쓰는 중 |
| 48 | 지금까지 마운트한 횟수 |

**블록 비트맵**은 블록마다 1비트예요. 1이면 쓰는 중이에요. 커널은 비트맵을 메모리에도 들고 있어서 빈 블록을 빨리 찾고, 비트가 바뀔 때마다 그 비트맵 블록을 바로 디스크에 써요.

**아이노드**는 파일 하나의 정보예요. 64바이트이고 블록 하나에 16개 들어가요.

```
+------+-----+------+-------------------------------+--------+---------+
| 종류 | (빈)| 크기 | 직접 블록 번호 12개            | 간접   | (예약)   |
| 2B   | 2B  | 4B   | 12 x 4B = 48B                 | 4B     | 4B      |
+------+-----+------+-------------------------------+--------+---------+
 종류: 0 = 빈 칸, 1 = 파일, 2 = 디렉터리
```

- 처음 12 KiB는 **직접 블록**에 블록 번호가 바로 적혀 있어요.
- 그보다 크면 **간접 블록** 하나를 써요. 간접 블록은 블록 번호 256개가 담긴 블록이에요. 그래서 파일 하나는 최대 (12 + 256) x 1 KiB = **268 KiB**예요. `/bin/shell`(33 KiB)을 복사하면 간접 블록을 쓰게 돼요.
- 블록 번호 0은 "아직 없음"이에요(블록 0은 슈퍼블록이라 데이터로 쓸 일이 없어요). 그런 구멍을 읽으면 0이 나와요.

아이노드 0번은 비워 두고(0이 "없음" 표시라서), **1번이 루트 디렉터리**(`/disk`)예요.

**디렉터리**는 내용이 32바이트짜리 항목의 줄인 파일이에요.

```
+-----------------+--------+------------------------------+
| 아이노드 번호 4B | 길이 1B | 이름 27B (UTF-8, 남는 곳은 0) |
+-----------------+--------+------------------------------+
 아이노드 번호 0 = 빈 항목 (지운 자리는 다음에 다시 써요)
```

### 쓰는 순서와 안전

- **포맷**은 슈퍼블록을 먼저 0으로 지우고, 비트맵과 아이노드 표를 쓴 다음, **맨 마지막에** 표시가 든 슈퍼블록을 써요. 중간에 꺼지면 표시가 없으니 다음 부팅 때 다시 포맷해요. 반쯤 된 디스크를 믿고 쓰는 일이 없어요.
- **파일 만들기**는 아이노드를 먼저 쓰고 디렉터리에 이름을 넣어요. **지우기**는 거꾸로 이름부터 빼고 블록과 아이노드를 풀어요. 중간에 꺼지면 "이름 없는 아이노드"(공간 조금 낭비)가 남을 수는 있어도, 이름이 엉뚱한 파일을 가리키지는 않아요.
- **마운트**할 때 슈퍼블록 상태를 2(쓰는 중)로 바꾸고, `shutdown`이 1(깔끔)로 돌려놓아요. 부팅 때 2로 남아 있으면 "깔끔하게 안 꺼졌다"는 경고를 띄워요.
- **캐시가 없어요.** 모든 쓰기는 시스템 호출이 끝나기 전에 디스크로 가요. 그래서 `sync`는 사실상 디스크의 쓰기 캐시를 비우는 일만 해요.

### `/disk`에 붙이기 (`src/vfs.rs`)

경로 트리의 뿌리는 여전히 램디스크예요. 커널은 부팅 때 램디스크에 빈 `/disk` 디렉터리를 만들고, 디스크를 찾으면 `/disk`로 시작하는 경로를 모두 MyFS로 보내요. 열린 파일도 `Ram(번호)`인지 `Disk(아이노드 번호)`인지 기억해요. 그래서 셸, `ls`, `cat`, `cp`, 프로그램 실행(ELF 로더) 모두 어느 쪽인지 몰라도 돼요.

몇 가지는 막아 뒀어요. 어떤 프로세스가 열어 둔 디스크 파일은 지울 수 없어요(지운 아이노드 번호가 다른 파일에 다시 쓰이면, 열려 있던 파일 번호가 엉뚱한 파일을 가리키게 되니까요). 디스크 파일이 하나라도 열려 있으면 `format`도 거절해요.

디스크가 없으면 노란 `[!!] no data disk (...)` 메시지만 띄우고 4단계처럼 램디스크로만 돌아요. `df`의 MyFS 줄에는 `(no data disk attached)`가 보여요.

### 디버그 빌드 최적화

`Cargo.toml`의 `[profile.dev]`에 `opt-level = 1`을 넣었어요. 최적화를 전혀 안 하면 PIO 반복문과 메모리 복사가 너무 느려서(QEMU는 CPU를 소프트웨어로 흉내 내요) 30 KiB 복사에 몇 초씩 걸렸어요. 지금은 0.1초 남짓이에요. 디버깅 정보는 그대로라 gdb도 쓸 수 있어요.

## 4단계에서 만든 부분은 이렇게 동작해요

아래는 4단계 README의 설명을 그대로 옮긴 거예요. 5단계에서 바뀐 곳은 표시해 뒀어요.

### 사용자 모드(링 3)로 들어가기

x86 CPU는 지금 도는 코드의 권한을 **CS 레지스터의 아래 2비트(CPL)** 로 기억해요. 0이면 커널, 3이면 사용자예요. CPL이 3일 때는:

- 페이지 테이블 항목에 USER 표시가 없는 페이지를 읽거나 쓸 수 없어요. 커널 메모리에는 이 표시가 없어요.
- `cli`, `hlt`, `in`/`out` 같은 특권 명령을 쓰면 일반 보호 예외(#GP)가 나요.

그런데 CPU에게 "권한을 낮춰 줘"라는 명령은 따로 없어요. 대신 **인터럽트에서 돌아가는 `iretq` 명령**을 이용해요. `iretq`는 스택에서 다섯 값(RIP, CS, RFLAGS, RSP, SS)을 꺼내서 그대로 CPU에 넣는데, 꺼낸 CS의 CPL이 3이면 그때부터 사용자 모드예요. 그래서 커널은 새 프로세스를 처음 돌릴 때 스택에 "프로그램 시작 주소, 사용자 코드 세그먼트(0x23), 인터럽트 켜짐, 사용자 스택 주소, 사용자 데이터 세그먼트(0x1b)"를 쌓아 두고 `iretq`를 해요(`src/task.rs`).

이를 위해 GDT에 사용자용 코드와 데이터 세그먼트를 추가했어요(`src/gdt.rs`). 세그먼트 번호 끝의 3이 "링 3용"이라는 뜻이에요.

| 세그먼트 | 번호 |
|---|---|
| 커널 코드 | 0x08 |
| 커널 데이터 | 0x10 |
| 사용자 데이터 | 0x1b |
| 사용자 코드 | 0x23 |
| TSS | 0x28 |

### 사용자 모드에서 커널로 돌아오기: TSS의 rsp0

사용자 프로그램이 도는 중에 타이머 인터럽트나 시스템 호출이 오면 CPU는 커널 코드로 뛰어요. 이때 사용자 스택을 그대로 쓰면 위험해요. 프로그램이 스택 포인터를 엉뚱한 곳으로 바꿔 놓았을 수도 있으니까요. 그래서 CPU는 권한이 올라갈 때 **TSS에 적힌 rsp0** 으로 스택을 바꿔요. 3단계에서 비워 뒀던 그 칸이에요.

스케줄러는 사용자 프로세스로 전환할 때마다 rsp0을 그 프로세스의 커널 스택 꼭대기로 바꿔 둬요(`src/scheduler.rs`의 `schedule`). 프로세스마다 커널 스택이 따로 있어서, 시스템 호출 도중에 잠들어도(예: 키보드 기다리기) 다른 프로세스가 자기 커널 스택으로 돌 수 있어요.

### 시스템 호출: `int 0x80`

사용자 프로그램은 커널 함수를 직접 부를 수 없어요. 대신 레지스터에 번호와 인자를 넣고 `int 0x80` 명령으로 소프트웨어 인터럽트를 일으켜요.

- **RAX**: 시스템 호출 번호
- **RDI, RSI, RDX, R10**: 인자 1~4
- 돌아올 때 **RAX**: 결과. 0 이상이면 성공, 음수면 오류 번호(-2는 파일 없음, -14는 잘못된 주소 같은 식)

IDT의 0x80번 칸은 **DPL을 3**으로 열어 뒀어요. 다른 칸은 DPL이 0이라 사용자 프로그램이 `int 14` 같은 걸 치면 #GP로 죽지만, 0x80번만은 들어올 수 있어요. 어셈블리 입구(`src/interrupts.rs`)는 레지스터 15개를 커널 스택에 저장하고 `syscall::dispatch`를 부른 다음, 결과를 RAX 자리에 넣고 `iretq`로 돌아가요.

| 번호 | 이름 | 하는 일 |
|---|---|---|
| 0 | exit | 프로세스 끝내기 |
| 1 | write | 파일 번호에 쓰기 (1번은 화면) |
| 2 | read | 파일 번호에서 읽기 (0번은 키보드, 한 줄을 다 칠 때까지 잠들어요) |
| 3 | open | 파일 열기 (쓰기, 만들기, 비우기, 덧붙이기 옵션) |
| 4 | close | 파일 닫기 |
| 5 | list | 디렉터리 목록 |
| 6 | spawn | 프로그램 실행 (경로와 인자) |
| 7 | wait | 자식 프로세스가 끝나길 기다리고 종료 코드 받기 |
| 8 | getpid | 내 번호 |
| 9 | sleep | 밀리초만큼 자기 |
| 10 | ps | 프로세스 목록 |
| 11 | kill | 프로세스 끝내기 |
| 12 | mkdir | 디렉터리 만들기 |
| 13 | remove | 파일이나 빈 디렉터리 지우기 |
| 14 | chdir | 현재 디렉터리 바꾸기 |
| 15 | getcwd | 현재 디렉터리 경로 |
| 16 | panel | 위쪽 칸에 한 줄 쓰기 (counter가 써요) |
| 17 | uptime | 부팅 후 경과 시간 |
| 18 | sysinfo | 메모리 사용량 (`mem` 명령) |
| 19 | sync | 디스크에 다 썼는지 확인하고 디스크 캐시 비우기 (5단계) |
| 20 | statfs | 파일 시스템 크기와 사용량 (`df` 명령, 5단계) |
| 21 | format | `/disk`를 새로 포맷 (5단계) |
| 22 | shutdown | 디스크를 깔끔하게 내리고 전원 끄기 (5단계) |

5단계에서 오류 번호 두 개가 늘었어요: -5는 디스크 입출력 오류, -16은 "쓰는 중이라 안 돼요"(열려 있는 파일 지우기, 마운트 지점 지우기 등)예요.

**사용자가 넘긴 주소는 믿지 않아요.** 커널은 포인터를 쓰기 전에 그 범위가 사용자 영역 안인지, 페이지마다 실제로 매핑돼 있고 USER 표시가 있는지(쓸 때는 쓰기 가능한지까지) 확인해요(`syscall.rs`의 `check_user`). 그래서 `bad syscall`처럼 커널 주소를 넘기면 커널이 그 메모리를 대신 읽어 주는 대신 -14(EFAULT)를 돌려줘요.

요즘 x86_64 OS는 `int 0x80` 대신 더 빠른 `syscall`/`sysret` 명령을 써요. `int 0x80`은 이미 만들어 둔 인터럽트 장치를 그대로 쓰기 때문에 이해하기 쉬워서 골랐어요. 레지스터를 저장하고 돌아가는 방법이 다른 인터럽트와 똑같아요.

### 프로세스별 주소 공간

x86_64의 가상 주소는 4단계 페이지 테이블로 번역돼요. 맨 위 L4 테이블에는 칸이 512개 있고 한 칸이 512 GiB씩을 맡아요. 4단계에서는 이 칸들을 이렇게 나눠 썼어요.

| L4 칸 | 주소 | 쓰는 곳 |
|---|---|---|
| 0 | 0 ~ 512 GiB | 커널 코드와 데이터 (부트로더가 둔 곳), VGA 메모리 (7단계: VGA 대신 프레임버퍼, 위치는 위의 7단계 표를 보세요) |
| **1** | **0x80_0000_0000 ~** | **사용자 프로그램 전용** |
| 10 | 0x5000_0000_0000 근처 | 커널 힙 |
| 128 | 0x4000_0000_0000 ~ | 물리 메모리 전체 매핑 |
| 192 | 0x6000_0000_0000 ~ | 커널 스택들 (가드 페이지 포함) |
| 224 | 0x7000_0000_0000 ~ | 부팅 스택 |

새 프로세스를 만들 때 커널은 새 L4 테이블을 하나 만들고, **커널이 쓰는 칸은 지금 L4에서 그대로 복사**해요. 칸 하나를 복사하면 그 아래 512 GiB가 통째로 공유돼요. 그래서 모든 프로세스가 같은 커널을 보지만, 커널 페이지에는 USER 표시가 없어서 사용자 모드에서는 못 건드려요. **칸 1번만은 프로세스마다 새로** 채워요. 프로그램 코드, 데이터, 스택이 모두 여기 들어가요.

프로세스를 바꿀 때 스케줄러는 CR3 레지스터에 그 프로세스의 L4 주소를 넣어요. 그 순간부터 칸 1번이 다른 내용으로 보여요. `hello` 두 개가 같은 주소에 서로 다른 번호를 갖고 있는 이유예요.

프로세스가 끝나면 칸 1번 아래의 페이지 테이블과 페이지를 모두 프레임 할당기에 돌려줘요(`memory.rs`의 `free_table`). `ls`를 여러 번 돌려도 `mem`의 남은 프레임 수가 그대로인 걸로 확인했어요.

사용자 스택은 칸 1번 꼭대기 바로 아래 16페이지(64 KiB)이고, 그 아래 한 페이지는 비워 둔 가드 페이지예요. `bad stack`은 여기를 건드려서 `stack overflow (hit guard page ...)`로 잡혀요.

### 커널 스택 가드 페이지, 그리고 잡은 버그 하나

3단계에서는 태스크 스택을 힙에서 받아서, 넘치면 옆 힙 메모리를 조용히 망가뜨렸어요. 4단계에서는 커널 스택을 전용 영역(0x6000_0000_0000)에 두고, 한 칸을 32 KiB로 잡아 **[가드 4 KiB][스택 16 KiB][빈 곳 12 KiB]** 로 써요. 가드 페이지는 매핑하지 않아요. 스택이 넘쳐 가드 페이지를 건드리면 페이지 폴트가 나는데, 스택이 망가진 상태라 페이지 폴트 처리 함수도 못 돌고 더블 폴트가 돼요. 더블 폴트는 TSS의 비상 스택에서 돌기 때문에, 처리 함수가 CR2(폴트 주소)를 보고 "가드 페이지네" 하고 그 태스크만 끝낼 수 있어요. 부팅 때 일부러 커널 태스크 하나를 무한 재귀시켜서 이게 되는지 확인해요.

만드는 도중에 실제로 이 영역에서 버그가 났어요. 두 번째 프로그램을 실행하면 커널이 `PAGE FAULT at 0x60000000d000`로 멈췄어요. gdb로 따라가 보니, 페이지 테이블을 해제하는 함수가 4 KiB짜리 테이블 배열을 **값으로 복사해서 스택에 올리고** 있었어요. 함수 하나가 스택을 12 KiB 넘게 한 번에 잡으니, 스택 포인터가 가드 페이지(4 KiB)를 **건너뛰어** 옆 칸까지 내려가 버린 거예요. 가드 페이지를 한 번도 안 건드렸으니 잡히지도 않았죠. 이걸 "스택 충돌(stack clash)"이라고 불러요. 두 가지로 고쳤어요.

- 배열을 복사하지 않고 참조로 돌게 바꿨어요(`memory.rs`, `fs.rs`).
- 타깃 설정(`x86_64-my_os.json`)에 **스택 프로브**(`"stack-probes": {"kind": "inline"}`)를 켰어요. 이제 컴파일러가 큰 스택을 잡는 함수에 4 KiB마다 한 번씩 건드려 보는 코드를 넣어서, 가드 페이지를 건너뛸 수 없어요.

### ELF 로더

사용자 프로그램은 `user/` 폴더에서 커널과 따로 빌드돼요. `user/link.ld`가 프로그램을 칸 1번의 시작(0x80_0000_0000)에 놓도록 정하고, 결과물은 표준 **ELF** 실행 파일이에요. 커널의 로더(`process.rs`)는:

1. 파일 맨 앞이 `\x7fELF`이고 64비트 x86_64 실행 파일인지 확인해요.
2. 프로그램 헤더 중 `PT_LOAD` 조각마다, 주소가 사용자 영역 안인지 확인하고 페이지를 새로 받아 내용을 복사해요. 파일보다 메모리 크기가 크면 나머지는 0으로 채워요(전역 변수 영역).
3. 조각의 권한대로 페이지를 매핑해요. 코드는 읽기와 실행만, 데이터는 읽기와 쓰기만(실행 금지). 그래서 `bad code`가 자기 코드에 쓰려고 하면 잡혀요.
4. 사용자 스택을 매핑하고, 인자 문자열을 스택 꼭대기에 복사한 뒤 `iretq`로 ELF의 시작 주소(`_start`)에 들어가요.

사용자 프로그램 쪽에는 `ulib`(`user/src/lib.rs`)이 있어요. 시스템 호출을 감싼 함수, `print!`/`println!`, 오류 메시지, 패닉 처리, 그리고 `entry!` 매크로가 들어 있어요. 프로그램은 `entry!(main);` 한 줄과 `fn main(args: &str) -> i64`만 쓰면 돼요.

### 파일 시스템과 램디스크

(5단계: 이건 `/`와 `/tmp` 같은 램디스크 쪽 이야기예요. `/disk` 아래는 위의 "MyFS"를 보세요.) 파일 시스템(`src/fs.rs`)은 모두 커널 힙 안에 있어요. 노드마다 이름, 부모, 종류(파일 또는 디렉터리), 내용(`Vec<u8>`)이나 자식 목록을 가져요. 경로는 `/`로 나눠서 루트부터 찾아가고, `.`과 `..`, 현재 디렉터리 기준 경로도 돼요. 이름은 30바이트까지, 파일 하나는 256 KiB까지, 전체는 2 MiB까지예요.

부팅할 때 채워지는 파일은 빌드 때 만든 이미지에서 와요. `build.rs`가:

1. `user/`를 release로 빌드해서 나온 실행 파일들을 `/bin/이름`으로,
2. `rootfs/` 폴더 안의 파일들을 같은 경로로,
3. `MYOSINIT`라는 표시로 시작하는 간단한 형식(경로 길이, 경로, 내용 길이, 내용의 반복)으로 묶어요.

커널은 `include_bytes!`로 이 이미지를 품고 있다가 부팅 때 풀어서 파일 시스템에 넣어요. `/tmp`는 비어 있는 디렉터리로 만들어져요.

프로세스는 파일을 열면 **파일 번호**를 받아요. 0번은 키보드, 1번과 2번은 화면이고, 3번부터 연 파일이에요(0~2번을 포함해 프로세스당 16개까지). 파일 번호마다 "지금 읽는 위치"를 기억해서 `read`를 여러 번 하면 이어서 읽어요. 셸의 `echo 글 > 파일`은 `open`(쓰기+만들기+비우기), `write`, `close` 세 번의 시스템 호출이에요.

### 잘못한 프로그램 처리와 Ctrl+C

예외 처리 함수는 먼저 예외가 **어디서 났는지**를 봐요. CPU가 저장해 둔 CS의 아래 2비트가 3이면 사용자 프로그램 탓이에요. 그러면 커널은 이유를 알아내서(폴트 주소가 커널 영역인지, 가드 페이지인지, 0 근처인지, 어떤 명령이었는지) 빨간 `[kernel]` 메시지를 찍고, 그 프로세스를 -11로 끝낸 다음 다른 프로세스로 넘어가요. CS가 0이면 커널 버그라서 3단계처럼 패닉이에요.

Ctrl+C는 키보드 처리 함수가 알아채요. 셸이 앞에서 기다리고 있는 프로그램이 있으면 그 프로그램을 -2로 끝내고, 없으면 빈 줄을 셸에 넘겨 프롬프트를 다시 그려요.

