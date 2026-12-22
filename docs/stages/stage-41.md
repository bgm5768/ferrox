[← 단계 목록](README.md) · [40단계 →](stage-40.md)

# 41단계: syslogd·crond와 시간대 자료

[Alpine 대비 점검](../ROADMAP.md)에서 꼭 필요한데 빠진 마지막 묶음이에요. 지금까지는 busybox에 `syslogd`, `klogd`, `crond`가 들어 있어도 아무도 켜지 않아서, `logger`로 남긴 기록은 사라지고 `crontab`에 적은 일은 돌지 않았어요. 시간대 자료(`/usr/share/zoneinfo`)도 없어서 `TZ=Asia/Seoul`이 UTC로 나왔어요. 이제 셋이 부팅 때 서비스로 뜨고, 전체판에는 IANA 시간대 자료가 들어 있어요.

```
root@ferrox:~# svc | grep -E '^(syslog|klog|cron) '
syslog     running       7       3s     0  /bin/busybox syslogd -n -O /var/log/messages -s 1024 -b 1
klog       running       8       3s     0  /bin/busybox klogd -n
cron       running       9       3s     0  /bin/busybox crond -f
root@ferrox:~# logger -t probe40 hello-syslog; grep probe40 /var/log/messages
Dec 22 11:42:44 ferrox user.notice probe40: hello-syslog
root@ferrox:~# TZ=Asia/Seoul date +'%Z %z'; TZ=America/New_York date +'%Z %z'
KST +0900
EST -0500
```

## 41단계에서 한 것

### syslogd, klogd, crond를 부팅 때

- `/etc/services`(14단계의 svd 목록) 맨 앞에 세 줄을 더했어요. 모두 root로 돌아요.
  - `syslog`: `busybox syslogd -n -O /var/log/messages -s 1024 -b 1`. `/dev/log`로 오는 기록(logger, crond, sshd …)을 `/var/log/messages`에 적고, 1 MiB를 넘으면 `messages.0`으로 옮겨요.
  - `klog`: `busybox klogd -n`. 커널 기록(dmesg에 보이는 것)의 새 줄을 `kern.*`로 syslogd에 넘겨요.
  - `cron`: `busybox crond -f`. `/var/spool/cron/crontabs`의 crontab대로 1분마다 명령을 돌리고, 돌린 일을 syslog에 남겨요. `/var/spool/cron/crontabs/root`(설명만 든 빈 crontab)를 넣었어요. `crontab -e`, `crontab -l`이 돼요.
- 핵심판도 세 서비스가 같이 떠요(모두 busybox라 따로 패키지가 필요 없어요).

### klogd를 위한 syslog(2) 읽기 (`kernel/src/klog.rs`, `kernel/src/linux.rs`)

- 19단계의 `syslog(2)`는 읽기(2번)도 버퍼 전체를 늘 돌려줘서, klogd가 같은 줄을 끝없이 다시 보냈을 거예요. 이제 리눅스처럼 2번은 지난번에 읽은 뒤의 새 글자만 주고, 없으면 기다려요(시그널이 오면 `EINTR`). 9번은 아직 안 읽은 바이트 수예요. 3번(`dmesg`)은 그대로 전체를 줘서, klogd가 읽어 가도 `dmesg`에는 남아요.
- 기다리는 동안 0.1초마다 다시 봐요. 커널 메시지는 스케줄러 안에서도 찍혀서, 거기서 깨우기를 걸면 스케줄러 락을 다시 잡으려다 멈출 수 있어요.
- 리눅스처럼 2번은 root만 써요(보통 사용자는 `EPERM`). `dmesg -c`·5번(비우기)으로 지운 것은 klogd도 다시 읽지 않아요.

### 찾은 버그: klogd가 가끔 기록을 하나도 못 넘김 (`kernel/src/unix.rs`)

- 부팅마다 svd가 세 서비스를 거의 동시에 띄워서, klogd가 syslogd보다 먼저 `/dev/log`에 이으려다 실패할 때가 있어요. musl의 `syslog()`는 그 뒤 보내기가 실패하면 다시 잇는데, 오류가 `ECONNREFUSED`·`ECONNRESET`·`ENOTCONN`·`EPIPE`일 때만이에요.
- Ferrox는 이어지지 않은 AF_UNIX 데이터그램 소켓의 보내기에 `EDESTADDRREQ`를 돌려줘서, 그런 부팅에서는 klogd의 기록이 모두 사라졌어요. 리눅스처럼 `ENOTCONN`을 돌려주게 고쳤어요(UDP는 그대로 `EDESTADDRREQ`예요).

### 시간대 자료 (`tools/mkzoneinfo.py`, `c/zoneinfo/zoneinfo.bin`)

- IANA 시간대 자료(tzdata 2026f, 우분투 패키지에서, 공개 영역)를 `/usr/share/zoneinfo`에 넣어요. 파일 451개와 링크 152개예요. 윤초판(`right/`), 같은 것(`posix/`), 원본 `tzdata.zi`는 뺐어요.
- 저장소에는 파일 수백 개와 링크 대신 한 파일 `c/zoneinfo/zoneinfo.bin`(538,357바이트)로 넣었어요. 윈도우에서 링크가 깨지지 않게요. `tools/mkzoneinfo.py`가 만들고 `build.rs`가 풀어 램디스크에 넣어요.
- 핵심판에는 `UTC`(`Etc/UTC`)만 남겨요. `TZ=KST-9` 같은 POSIX 모양은 자료 없이도 돼요.
- `/etc/localtime`은 `/usr/share/zoneinfo/UTC`를 가리키고 `/etc/timezone`은 `UTC`예요. musl의 `localtime`, busybox `date`, Python의 `zoneinfo`가 이 자료를 써요.

### 명령줄 `ferrox.tz=`

- 커널 명령줄에 `ferrox.tz=Asia/Seoul`이 있으면 svd가 서비스를 띄우기 전에 `/etc/localtime`이 `/usr/share/zoneinfo/Asia/Seoul`을 가리키게 하고 `/etc/timezone`에 적어요. VM을 띄우는 쪽이 시간대를 정할 수 있어요.
- 이름은 글자, 숫자, `/`, `_`, `-`, `+`만 받고, zoneinfo 안의 진짜 파일이어야 해요. 아니면 `/var/log/svd.log`에 적고 UTC로 둬요.
- uname은 `41.0-ferrox`예요. `man ferrox`에 SYSLOG, CRON AND TIME ZONES 절을, `/README.txt`에 41단계 설명을 더했어요.

## 41단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| syslogd·klogd·crond 서비스, 빈 crontab | `rootfs/etc/services`, `rootfs/var/spool/cron/crontabs/root` | `svc`, `tail /var/log/messages` |
| syslog(2) 새 줄만 읽기 | `kernel/src/klog.rs`, `kernel/src/linux.rs` | `logger`, `echo x > /dev/kmsg` |
| AF_UNIX 데이터그램 `ENOTCONN` | `kernel/src/unix.rs` | 부팅 직후 커널 기록이 messages에 |
| 시간대 자료 | `tools/mkzoneinfo.py`, `c/zoneinfo/zoneinfo.bin`, `build.rs` | `TZ=Asia/Seoul date` |
| `/etc/localtime`, `/etc/timezone`, `ferrox.tz=` | `build.rs`, `rootfs/etc/timezone`, `c/programs/svd.c` | `readlink /etc/localtime` |
| 시험 | `tools/run_tests.py` (`stage41_main`, `stage29_tests`, `core_main`) | `python3 tools/run_tests.py` |

## 잰 숫자

QEMU microvm, KVM 없음, 디버그 커널. 같은 작업 컴퓨터에서 40단계 커널과 번갈아 쟀어요(`tools/boot_time.py microvm -n 5`, 5번 중앙값, 두 차례).

| | 40단계 | 41단계 |
|---|---|---|
| 핵심판 로그인까지 | 0.386초, 0.358초 | 0.358초, 0.351초 |
| 전체판 로그인까지 | 0.318초, 0.333초 | 0.386초, 0.341초 |
| 첫 프로그램을 띄울 때 쓰는 메모리 | 5.4 / 5.5 MiB | 5.4 / 5.6 MiB |
| 핵심판 램디스크(항목) | 2,531,329바이트(458) | 2,535,755바이트(463) |
| 전체판 램디스크(항목) | 47,960,065바이트(550) | 48,525,313바이트(1,156) |
| 받는 크기(release 커널 xz + 램디스크 xz) | 핵심판 2.12 MB, 전체판 18.38 MB | 핵심판 2.12 MB, 전체판 18.45 MB |

- 부팅 시간은 흔들림 안팎이에요. 전체판이 두 번 다 조금 늦게 나왔지만(0.01~0.07초), 차이가 흔들림보다 크지 않아요.
- 시간대 자료가 전체판 램디스크를 0.57 MB(xz로 0.08 MB) 키웠어요. 핵심판은 UTC만 넣어서 거의 그대로예요.
- 커널은 39,869줄이에요.

## 시험

시험 8개를 더했어요.

- `stage41_main`(7개): 세 서비스가 부팅 때 떠 있고 syslogd가 `/var/log/messages`를 씀, `logger`의 기록이 `user.notice`로 남음, `/dev/kmsg`에 쓴 커널 기록이 `kern.*`로 넘어가고 `dmesg`에도 남음, 보통 사용자의 `klogctl(2)`는 `EPERM`, `/etc/localtime`이 UTC이고 `TZ=Asia/Seoul`은 KST +0900·뉴욕은 여름 EDT·겨울 EST, Python `zoneinfo`(파리 7월 +2시간, 시간대 약 600개), crontab에 넣은 줄을 crond가 1분 안에 돌리고 syslog에 남김.
- `stage29_tests`(1개): microvm 명령줄의 `ferrox.tz=Asia/Seoul`로 `date +%Z`가 KST, `/etc/timezone`이 `Asia/Seoul`.
- 핵심판 시험의 서비스 목록 확인에 syslog·klog·cron을 더했어요.

| 실행 | 결과 |
|---|---|
| 전체판 PVH, 4 CPU | 368/369 |
| 전체판 BIOS, 4 CPU | 378/378 |
| 전체판 UEFI, 4 CPU | 377/378(`csched` CPU 나눠 쓰기: 알려진 흔들림) |
| 핵심판 BIOS, UEFI, PVH | 40/40 셋 다 |

PVH의 실패 하나는 20단계의 `logger` 시험이었어요. 그 시험이 `syslogd`를 따로 띄우는데, 부팅 때 뜬 syslog 서비스가 `/dev/log`를 쥐고 있어서 `bind: Address in use`가 났어요. 시험이 잠깐 `svc stop syslog` 하고 끝나면 `svc start syslog` 하게 고쳤고, 고친 시험은 BIOS·UEFI에서 통과했어요.

40단계 메모리 시험의 "/tmp를 지우면 메모리가 돌아옴"은 여유를 2 MiB에서 4 MiB로 넓혔어요. 그 사이에도 syslogd가 램디스크의 `/var/log/messages`에 커널 기록을 계속 적어요.

## 아직 안 되는 것

- `logread`가 없어요. busybox `logread`는 syslogd의 공유 메모리 버퍼(`-C`)를 읽는데, 그 버퍼를 쓰면 syslogd가 파일에 적지 않아서 파일 쪽을 골랐어요. `tail /var/log/messages`를 쓰세요.
- `/var`는 램디스크라 crontab과 기록이 껐다 켜면 사라져요. 루트를 디스크로 켜면(32단계) 남아요.
- 핵심판에는 시간대 자료가 UTC뿐이에요. 시간대 패키지는 아직 없어요.
- klogd가 Ferrox 커널의 `[proc]`·`[sched]` 디버그 줄도 넘겨서, 명령을 하나 돌릴 때마다 messages에 몇 줄씩 쌓여요.
- 기록 돌리기는 syslogd의 `-s 1024 -b 1`(1 MiB, 한 벌)뿐이에요. logrotate는 없어요.
- 원격 syslog, 시설·수준별로 다른 파일에 나누는 `/etc/syslog.conf`는 쓰지 않아요.
