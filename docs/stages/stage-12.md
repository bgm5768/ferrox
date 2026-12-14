[← 단계 목록](README.md) · [← 13단계](stage-13.md) · [11단계 →](stage-11.md)

# 12단계: 시그널과 소켓

> 아래부터는 12단계 README예요. 12단계 기능은 13단계에서도 모두 돼요.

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

![12단계: OS 안의 C 프로그램과 busybox가 내 컴퓨터의 웹 서버에서 파일을 받고, 내 컴퓨터가 OS 안의 UDP·TCP 서버와 busybox httpd에 접속해요](../../screenshots/13-stage12-sockets-signals.png)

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

[← 단계 목록](README.md) · [← 13단계](stage-13.md) · [11단계 →](stage-11.md)
