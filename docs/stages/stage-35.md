[← 단계 목록](README.md) · [34단계 →](stage-34.md)

# 35단계: IPv6

[Alpine 대비 점검](../ROADMAP.md)에서 꼭 필요한데 빠진 것 하나가 IPv6였어요. 지금까지는 `socket(AF_INET6, …)`이 `EAFNOSUPPORT`라서, IPv6를 먼저 해 보는 프로그램(Python `http.server --bind ::`, 많은 서버 프로그램)이 실패하거나 돌아가야 했어요. 이제 eth0이 IPv6 주소를 받고, TCP·UDP가 IPv6로 돌아요.

```
root@ferrox:~# ip -6 addr show dev eth0
2: eth0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc pfifo_fast state UP qlen 1000
    inet6 fec0::5054:ff:fe12:3456/64 scope global dynamic
    inet6 fe80::5054:ff:fe12:3456/64 scope link
root@ferrox:~# ping6 -c 1 fec0::2
PING fec0::2 (fec0::2): 56 data bytes
64 bytes from fec0::2: seq=0 ttl=255 time=1.044 ms
root@ferrox:~# python3 -c "import socket; s = socket.socket(socket.AF_INET6); s.bind(('', 0)); s.listen(); socket.create_connection(('127.0.0.1', s.getsockname()[1])); print(s.accept()[1])"
('::ffff:127.0.0.1', 50047, 0, 0)
```

## 35단계에서 한 것

### 주소와 이웃 찾기

- `kernel/src/net/ipv6.rs`(새 파일)가 IPv6 패킷을 받고 보내요.
  - 링크 로컬 주소: 카드의 MAC으로 `fe80::` + EUI-64를 만들어요.
  - 전역 주소(SLAAC): 켜질 때 라우터 요청(RS)을 1초 간격으로 3번까지 보내요. 라우터 알림(RA)의 접두사(/64, A 플래그)에 같은 64비트를 붙여 주소로 쓰고, 알림을 보낸 라우터를 기본 게이트웨이로, RDNSS 옵션을 DNS 서버로 기억해요. QEMU의 사용자 네트워크는 `fec0::/64`, 라우터 `fe80::2`(= `fec0::2`)를 줘요.
  - 명령줄 `ipv6=주소/길이[,게이트웨이]`로 고정할 수도 있어요. RA를 보내지 않는 Firecracker 같은 곳을 위해서예요.
  - 이웃 찾기(NDP): ARP 대신 이웃 요청(NS)을 요청 노드 멀티캐스트 `ff02::1:ffXX:XXXX`로 보내고, 이웃 알림(NA)으로 MAC을 배워요. 답을 기다리는 동안 패킷을 잡아 두고, 3번 다시 물어도 답이 없으면 버려요. 이웃 표는 따로 잠금(`ndp`, 순위 37)이 있어서 TCP가 네트워크 잠금 없이 보낼 수 있어요.
  - 다른 기계의 NS에 NA로 답하고, ICMPv6 에코 요청에 답해요. 닫힌 UDP 포트에는 "포트에 닿을 수 없음"(종류 1 코드 4)을 보내요.
  - 홉 바이 홉·라우팅·목적지 옵션 확장 헤더는 건너뛰고, 조각난 패킷은 버려요.
- e1000은 멀티캐스트를 받게 했어요(`RCTL_MPE`). IPv6 이웃 찾기가 `33:33:…` 주소로 와요.
- `::1`은 늘 있어요. 네트워크 카드가 없어도 돼요.

### 소켓

- `socket(AF_INET6, SOCK_STREAM | SOCK_DGRAM, …)`과 root만 여는 `socket(AF_INET6, SOCK_RAW, IPPROTO_ICMPV6)`.
- TCP·UDP는 안에서 주소를 모두 16바이트로 다뤄요. IPv4 주소는 `::ffff:a.b.c.d`(IPv4 매핑 주소)로 넣고, 보낼 때 그 모양이면 IPv4로, 아니면 IPv6로 내보내요. IPv6 TCP의 MSS는 1440이에요.
- 리눅스처럼 `::`에 묶은 IPv6 소켓은 IPv4 손님도 받아요(`::ffff:127.0.0.1`로 보여요). `IPV6_V6ONLY`를 켜면 IPv4는 안 받고, 같은 포트를 IPv4 소켓이 따로 쓸 수 있어요. 같은 포트를 IPv4 소켓과 이중 스택 소켓이 함께 받으면 IPv4 소켓이 먼저예요.
- `sockaddr_in6`(28바이트, 링크 로컬 주소면 `scope_id` 2), `getsockname`·`getpeername`·`recvfrom`·`accept`가 IPv6 주소를 돌려줘요.
- 옵션: `IPV6_V6ONLY`, `IPV6_RECVHOPLIMIT`와 옛 `IPV6_2292HOPLIMIT`(`recvmsg`에 홉 제한 제어 메시지를 붙여요; busybox `ping6`가 ttl로 찍어요), `IPV6_UNICAST_HOPS`, `ICMP6_FILTER`. `SO_DOMAIN`은 `AF_INET6`.
- 감사 기록(30단계)에 IPv6 상대가 `[주소]:포트`로 적혀요.

### 보기

- `/proc/net/if_inet6`, `/proc/net/ipv6_route`(새 파일), `/proc/net/tcp6`·`udp6`·`raw6`가 진짜 내용을 보여요. 그래서 `ifconfig`가 `inet6 addr:`를, `netstat`이 `:::22`를 보여요.
- netlink `RTM_GETADDR`·`RTM_GETROUTE`가 IPv6 주소와 경로도 줘요. `ip -6 addr`, `ip -6 route`, `ip addr`에 `inet6` 줄이 나와요.
- `/etc/hosts`에 `::1 ip6-localhost ip6-loopback`을 더했어요. `localhost`는 그대로 127.0.0.1만이에요(IPv4에만 듣는 프로그램이 많아서요).
- `uname -r`은 `35.0-ferrox`, 상태 줄은 `Ferrox stage 35`예요. `man ferrox`에 IPV6 절을, `/README.txt`에 35단계 설명을 더했어요.

## 35단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| IPv6 패킷, 주소, 이웃 찾기, ICMPv6 | `kernel/src/net/ipv6.rs`(새 파일), `kernel/src/net/mod.rs`, `kernel/src/lock.rs` | `ip -6 addr`, `ping6 fec0::2` |
| 16바이트 주소, 매핑 주소, 체크섬 | `kernel/src/net/wire.rs` | `cat /proc/net/tcp6` |
| TCP·UDP를 IPv6로, 이중 스택 | `kernel/src/net/tcp.rs`, `kernel/src/net/udp.rs`, `kernel/src/net/dhcp.rs` | 파이썬 `AF_INET6` |
| raw ICMPv6 소켓 | `kernel/src/net/icmp.rs` | `ping6 ::1` |
| `AF_INET6` 소켓, 옵션 | `kernel/src/socket.rs`, `kernel/src/syscall.rs` | `IPV6_V6ONLY` |
| `/proc/net/if_inet6`·`ipv6_route`, netlink IPv6 | `kernel/src/procfs.rs`, `kernel/src/netif.rs` | `ifconfig`, `ip -6 route` |
| e1000 멀티캐스트 | `kernel/src/e1000.rs` | `ping6 fec0::2`(e1000) |
| 시험 | `tools/run_tests.py` (`stage35_main`, `stage23_tests`) | `python3 tools/run_tests.py` |

## 잰 숫자

QEMU TCG(KVM 없음). IPv6는 켜질 때 라우터 요청 하나와, 알림이 오면 주소 하나를 정하는 일만 더해요. 기다리지 않아요.

| | 34단계 | 35단계 |
|---|---|---|
| 커널 줄 수(`kernel/src`) | 35,623 | 36,970 |
| initrd | 49,079,194바이트 | 49,082,369바이트 |
| `ping6 ::1` / `ping6 fec0::2` | (없음, `EAFNOSUPPORT`) | 됨(홉 제한 64 / 255) |

부팅 시간은 같은 작업 컴퓨터에서 34단계 커널과 번갈아 쟀어요(`tools/boot_time.py`).

| | 34단계 | 35단계 |
|---|---|---|
| microvm 로그인까지(5번 평균, 세 차례) | 0.696초, 0.685초, 0.712초 | 0.758초, 0.685초, 0.697초 |
| pvh 로그인까지(3번 평균, 두 차례) | 1.017초, 1.040초 | 0.986초, 1.034초 |
| 메모리 | 193.7 MiB | 193.7 MiB |

흔들림이 차이보다 커서, 부팅 시간은 그대로라고 봐요.

## 시험

시험 8개를 더해서 356개가 됐어요.

- e1000 카드(pvh·bios·uefi)에서: 링크 로컬·SLAAC 주소와 `/proc/net/if_inet6`, `ip -6 route`의 기본 경로, `ping6 ::1`(ttl 64)과 `ping6 fec0::2`(ttl 255).
- Python: `socket.has_ipv6`, `::1`로 TCP 3000바이트, `::`에 묶은 UDP가 IPv6와 IPv4(`::ffff:127.0.0.1`)에서 받기, 이중 스택 듣기, `IPV6_V6ONLY`면 IPv4가 `ECONNREFUSED`이고 같은 포트를 IPv4가 쓰기, `ip6-localhost` 찾기.
- busybox `nc`가 `::`에서 듣고(`netstat`에 `:::7035`, `/proc/net/tcp6`) `nc ::1`이 붙어요.
- microvm(virtio-net)에서 명령줄 `ipv6=fec0::35/64,fec0::2`로 고정 주소를 쓰고 `ping6 fec0::2`가 돼요.

전체 시험(한 번에 315개를 돌려요): bios 315/315, uefi 315/315, pvh 314/315. pvh의 실패 하나는 `csched`의 CPU 나누기 검사예요(TCG에서 원래 흔들리는 시험이고, 34단계 기록에 적은 것과 같아요).

시험 중에 알게 된 것: 키보드로 긴 여러 줄 명령을 치면 가끔 글자가 깨져서, 긴 Python 시험 코드는 `put_file`(31단계)로 넣고 돌려요.

## 아직 안 되는 것

- 중복 주소 확인(DAD), 멀티캐스트 가입 알리기(MLD), 경로 MTU 찾기, 조각 맞추기, 개인 정보 보호 주소(임시 주소), DHCPv6가 없어요.
- `ip -6 addr add`나 `ifconfig eth0 add`로 주소를 바꿀 수 없어요. 명령줄 `ipv6=`만 돼요.
- RA의 RDNSS로 받은 DNS 서버를 `/etc/resolv.conf`에 넣지 않아요. 이름 풀이는 IPv4 DNS 서버로 해요.
- 이웃 표에 시간 제한이 없어요(한 번 배운 MAC을 계속 써요).
- UDP의 `IPV6_PKTINFO`, 흐름 표시, 멀티캐스트 소켓 옵션(`IPV6_JOIN_GROUP`)이 없어요.
- 진짜 바깥 IPv6 인터넷은 시험하지 못했어요. 작업 컴퓨터에 IPv6가 없어요. QEMU 라우터(`fec0::2`)까지만 확인했어요.
