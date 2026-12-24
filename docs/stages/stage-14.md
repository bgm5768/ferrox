[← 단계 목록](README.md) · [← 15단계](stage-15.md) · [13단계 →](stage-13.md)

# 14단계: CPU 여러 개와 실서버 준비


13단계까지는 CPU를 하나만 썼어요. 14단계에서 **CPU 여러 개(SMP)** 를 켜고, 서버로 쓰는 데 필요한 것들을 붙였어요. **epoll**, 서버를 띄우고 죽으면 다시 살리는 **서비스 관리자(svd)**, 서비스마다 쌓이는 **로그**, 그리고 이 프로젝트의 강점인 보안을 키우는 **W^X, ASLR, SMEP, UMIP**예요. 리눅스 수준까지 남은 일과 순서는 [docs/ROADMAP.md](../ROADMAP.md)에 정리했어요.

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
- **서비스 관리자** (`c/programs/svd.c`, `svc.c`, `rootfs/etc/services`): 부팅이 끝나면 커널이 `/bin/svd`를 띄워요. svd는 `/etc/services`와 `/disk/etc/services`(재부팅해도 남는 내 서비스)에 적힌 서버를 띄우고, 끝나면 1초, 2초, 4초 … 최대 30초 뒤에 다시 띄워요(10초 넘게 잘 돌았으면 다시 1초부터). 서비스의 출력은 `/var/log/이름.log`에 쌓이고 64 KiB가 넘으면 `.1`로 돌려요. svd는 epoll 하나로 조종 소켓(처음에는 UDP 127.0.0.1:7999, 46단계부터는 `/run/svd.sock`)을 지켜봐요. (46단계) 상태 보기는 누구나, 켜고 끄기는 root만 돼요.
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

![14단계: CPU 4개 상태줄, 서비스 목록, csmp 3.8배, 실행할 때마다 바뀌는 주소(ASLR), 새 서비스 추가와 로그](../../screenshots/15-stage14-smp-services.png)

## 지금의 한계 (14단계, 리눅스와 비교해서)

- **커널 잠금이 하나예요.** 사용자 코드는 동시에 돌지만 커널 안은 한 번에 CPU 하나예요. 그래서 네트워크 서버는 CPU를 늘려도 빨라지지 않아요. 리눅스는 잠금이 수천 개로 잘게 나뉘어 있어요.
- **장치 인터럽트는 0번 CPU만** 받아요(IOAPIC 없이 옛 PIC). 네트워크 처리도 한 번에 한 CPU예요.
- **SMAP이 없어요.** 커널이 시스템 호출 인자를 사용자 주소에서 바로 읽어서, 먼저 copy_from_user 같은 통로를 만들어야 해요.
- **ASLR은 스택·힙·mmap만**이에요. 정적 링크 프로그램의 코드는 제자리(0x400000)예요(리눅스도 PIE가 아니면 같아요). 커널 주소 무작위화(KASLR)도 없어요. 난수는 rdtsc 기반이라 암호용으로는 약해요.
- **epoll은 확인할 때마다 등록 목록을 훑어요.** 수천 연결이면 느려져요. 리눅스는 장치가 준비되면 바로 대기열에 넣어요. `EPOLLET`는 가끔 한 번 더 알릴 수 있어요(놓치지는 않아요). `EPOLLEXCLUSIVE`, `signalfd`, `timerfd`, `eventfd`는 아직이에요.
- **서비스 관리자는 작아요.** 의존 순서, 사용자 바꾸기(사용자와 권한이 아직 없어요), 자원 제한, 로그 시각의 시간대가 없어요. 로그는 램디스크라 재부팅하면 사라져요.
- **아직 없는 큰 것들**: virtio 장치, 큰 저널 파일 시스템, 사용자와 권한, AF_UNIX, 동적 링크, SSH, TLS, IPv6. 순서는 [로드맵](../ROADMAP.md)에 있어요.

## 다음에 해 볼 만한 것

[docs/ROADMAP.md](../ROADMAP.md)의 "다음 단계 제안" 순서예요. 잠금 쪼개기(네트워크·파일 시스템부터), virtio-net/blk, 큰 저널 파일 시스템, 사용자와 권한, SSH와 TLS.

---

[← 단계 목록](README.md) · [← 15단계](stage-15.md) · [13단계 →](stage-13.md)
