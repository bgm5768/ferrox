[← 단계 목록](README.md) · [← 7단계](stage-07.md) · [5단계 →](stage-05.md)

# 6단계: 네트워크 (e1000과 TCP/IP)

> 아래부터는 앞 단계의 설명이에요. **7단계부터 커널 소스는 `kernel/src/`에 있어요.** 아래의 `src/...`는 `kernel/src/...`로, `src/vga.rs`는 `kernel/src/console.rs`로 읽어 주세요. 기능은 모두 그대로 돼요.


6단계에서 붙인 네트워크 카드 드라이버와 TCP/IP 스택은 7단계에서도 그대로 돼요. 아래는 6단계 README의 설명이에요.

![6단계: ifconfig, ping, 내 컴퓨터가 보낸 UDP를 udpecho가 받아 돌려주는 화면](../../screenshots/stage6/01-ifconfig-ping-udp.png)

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

![6단계 부팅: PCI 장치, e1000, DHCP](../../screenshots/stage6/02-boot-dhcp.png)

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

   ![http, nslookup, netstat, lspci](../../screenshots/stage6/03-http-dns-lspci.png)

5. **주소 바꾸기.** `ifconfig 10.0.2.20 255.255.255.0 10.0.2.2`로 바꾸고 `ping 10.0.2.2`를 해 보세요. 상태 줄의 IP도 바뀌어요. `dhcp`를 치면 다시 10.0.2.15를 받아요.

6. **DHCP 서버가 없을 때.** 아래 7번처럼 `socket` 네트워크로 켜면 DHCP 서버가 없어요. 2초 간격으로 네 번 물어보고(약 8초) 답이 없으면 대비용 주소 10.0.2.15/24(게이트웨이 10.0.2.2)를 써요. `ifconfig`에 `address from fallback`이라고 나와요.

   ![DHCP가 답하지 않아서 대비용 주소를 쓴 화면](../../screenshots/stage6/07-dhcp-fallback.png)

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

   ![B: A로 ping과 UDP (7단계, UEFI)](../../screenshots/04-two-machines-B.png)
   ![A: B가 보낸 UDP를 돌려주는 화면 (7단계, UEFI)](../../screenshots/05-two-machines-A.png)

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

---

[← 단계 목록](README.md) · [← 7단계](stage-07.md) · [5단계 →](stage-05.md)
