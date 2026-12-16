[← 단계 목록](README.md) · [28단계 →](stage-28.md)

# 29단계: 호스트 시계에 맞추기

[로드맵](../ROADMAP.md) B7을 했어요. git의 커밋 시각, TLS 인증서의 유효 기간, 로그 시각은 모두 시계가 맞아야 믿을 수 있어요. 그런데 Ferrox는 부팅 때 RTC를 초 단위로만 읽어서, QEMU에서 재 보면 켜자마자 호스트보다 1초 안팎 늦었어요. 이제 커널 명령줄에 `ferrox.ntp=서버[:포트]`를 주면 부팅 때 NTP로 한 번에 맞추고, 그 뒤로는 `ntpd`가 계속 지켜요.

```
$ sntp 10.0.2.2:12300            # 맞추기 전: 호스트보다 1.44초 늦어요
10.0.2.2:12300 offset +1.436949 s delay 0.000405 s stratum 1 (4 of 4 answers)

$ sntp -s 10.0.2.2:12300         # 한 번에 맞춰요
10.0.2.2:12300 offset +1.436948 s delay 0.000753 s stratum 1 (4 of 4 answers)
clock stepped by +1.436948 s

$ sntp 10.0.2.2:12300            # 맞춘 뒤
10.0.2.2:12300 offset +0.000012 s delay 0.000410 s stratum 1 (4 of 4 answers)
```

## 29단계에서 한 것

### 시계를 나노초 단위로 (`kernel/src/clock.rs`)

- 예전에는 "틱 0일 때의 시각"을 초로만 들고 있었어요. 그래서 시계를 옮겨도 1초보다 작은 부분은 버려졌어요. 이제 나노초로 들고 있어요(`BOOT_EPOCH_NS`).
- `clock::step(차이)`로 시계를 앞뒤로 옮겨요. `CLOCK_MONOTONIC`과 `CLOCK_BOOTTIME`은 그대로라서 `sleep`이나 시간 제한은 흔들리지 않아요.

### `adjtimex`와 `clock_adjtime` (`kernel/src/linux.rs`)

- 시스템 호출 `adjtimex`(159)와 `clock_adjtime`(305, `CLOCK_REALTIME`만). 리눅스의 `struct timex`(208바이트)를 그대로 읽고 써요.
- `ADJ_SETOFFSET`: 시계를 주어진 만큼 바로 옮겨요(`ADJ_NANO`면 나노초, 아니면 마이크로초).
- `ADJ_OFFSET`: 리눅스는 이 차이를 천천히 밀어서(slew) 없애는데, Ferrox는 **바로 옮겨요**(한 번에 ±0.5초까지). 그래서 시계가 아주 조금 뒤로 갈 수 있어요.
- `ADJ_FREQUENCY`, `ADJ_MAXERROR`, `ADJ_ESTERROR`, `ADJ_STATUS`, `ADJ_TIMECONST`는 적어 두고 돌려주기만 해요. 시계 빠르기를 실제로 바꾸지는 않아요. `ADJ_TICK`은 `EINVAL`이에요.
- 값을 바꾸는 건 root만 해요(아니면 `EPERM`). `STA_UNSYNC`가 켜져 있으면 5(`TIME_ERROR`), 아니면 0을 돌려줘요.
- BusyBox의 `adjtimex` 명령과 `ntpd`가 이것으로 돌아요.

### `sntp` 프로그램 (`c/programs/sntp.c`)

- `sntp [-s] [-n 횟수] 서버[:포트]`. NTPv4 손님 패킷을 기본 4번 보내고, 오간 시간(delay)이 가장 짧은 답으로 차이(offset)를 계산해요.
- `-s`면 `clock_adjtime(CLOCK_REALTIME, ADJ_SETOFFSET | ADJ_NANO)`로 맞춰요. 맞춘 뒤에는 커널의 단위를 마이크로초로 되돌려요. 뒤에 도는 BusyBox `ntpd`가 마이크로초로 값을 주기 때문이에요.
- BusyBox `ntpd -q`는 차이가 1초보다 작으면 "충분히 정확하다"며 그냥 끝나요(소스의 `STEP_THRESHOLD`). QEMU에서 잰 차이가 0.47~1.44초라 이것만으로는 못 맞춰서 `sntp`를 따로 만들었어요.

### 부팅 때 맞추기: time 서비스 (`rootfs/sbin/timesync-start`, `rootfs/etc/services`)

- 서비스 관리자 `svd`가 부팅 때 `time` 서비스로 `/sbin/timesync-start`를 띄워요.
- `/proc/cmdline`에 `ferrox.ntp=서버[:포트]`가 있으면 `sntp -s`로 한 번 맞추고, `exec /usr/sbin/ntpd -n -p 서버`로 바뀌어 계속 지켜요. 네트워크가 아직 없어서 `sntp`가 실패하면 끝나고, `svd`가 1초, 2초, 4초 ... 뒤에 다시 띄워요.
- `ferrox.ntp=`이 없으면 시계를 건드리지 않고 잠만 자요(`svd`가 자꾸 다시 띄우지 않게).
- QEMU(slirp)에서 호스트는 `10.0.2.2`예요. 예: `ferrox.ntp=10.0.2.2:12300`. Firecracker라면 호스트나 바깥 NTP 서버 주소를 적으면 돼요.
- 기록은 `svc log time`(`/var/log/time.log`)에 남아요.

### kvmclock 벽시계 (`kernel/src/ioapic.rs`, `clock.rs`, `main.rs`)

- KVM 위라면 메모리가 준비된 직후 `MSR_KVM_WALL_CLOCK_NEW`(옛 KVM은 `0x11`)와 pvclock(`MSR_KVM_SYSTEM_TIME_NEW`)으로 호스트 시각을 나노초까지 읽어요. 벽시계 = (kvmclock이 0이던 때의 호스트 시각) + (그 뒤 지난 시간).
- 2020년 뒤이고, 그때까지의 시계(RTC)가 2020년 뒤라면 그것과 5초 안으로 맞을 때만 써요. 맞추면 `[clock] kvmclock: 호스트 시각에 맞췄어요 (+N µs)`를 찍어요.
- **아직 진짜 KVM에서 시험하지 못했어요.** 클라우드 작업 컴퓨터에 KVM이 없고, QEMU TCG는 KVM 신호(`KVMKVMKVM`)를 주지 않아서 이 코드가 돌지 않아요.

### 그 밖에

- `uname -r`은 `29.0-ferrox`, 상태 줄은 `Ferrox stage 29`예요. `man ferrox`에 CLOCK 절과 명령줄 `ferrox.ntp=`를 더했어요.

## 29단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 나노초 시계, `clock::step` | `kernel/src/clock.rs` | `date +%N` |
| `adjtimex`, `clock_adjtime` | `kernel/src/linux.rs` | `adjtimex` |
| SNTP 손님 | `c/programs/sntp.c`, `c/prebuilt/sntp` | `sntp 10.0.2.2:포트` |
| time 서비스 | `rootfs/sbin/timesync-start`, `rootfs/etc/services` | `svc status`, `svc log time` |
| kvmclock 벽시계 | `kernel/src/ioapic.rs`, `clock.rs`, `main.rs` | KVM에서 `dmesg \| grep kvmclock` |
| 시험 | `tools/run_tests.py` (`stage29_main`, `stage29_tests`) | `python3 tools/run_tests.py` |

## 잰 숫자

QEMU TCG(KVM 없음), microvm, CPU 2개. 호스트에서 작은 SNTP 서버(`127.0.0.1`)를 띄우고, 게스트에서 `sntp 10.0.2.2:포트`로 잰 차이예요(+는 게스트가 늦음).

| 잰 것 | 결과 |
|---|---|
| 맞추기 전(부팅 뒤 RTC만 쓴 시계), 여섯 번 켜서 | +0.47, +0.91, +0.95, +1.07, +1.34, +1.44초 |
| `sntp -s`로 맞춘 바로 뒤 | +0.000012초 |
| `sntp -s` 뒤 `ntpd` 없이 두면 | 20초 뒤 +0.0086초 / 다른 때 30초 뒤 −0.0020초, 60초 뒤 −0.0042초 |
| 부팅 때 time 서비스가 맞춘 바로 뒤, 세 번 켜서 | −0.0002, +0.030, +0.051초 |
| time 서비스(`ntpd`)가 붙은 채로 | 60초 뒤 −0.0018초, 120초 뒤 −0.0015초, 180초 뒤 −0.0008초 |
| `sntp -s` 뒤 `ntpd`를 150초 돌린 다음 | −0.0008초, `adjtimex` 상태 `PLL \| FREQHOLD`, 돌려준 값 0(맞춰짐) |

부팅 시간은 28단계와 같아요(`tools/boot_time.py microvm pvh`, 3번씩, 28단계와 번갈아 2번 돌린 중앙값).

| | 28단계 | 29단계 |
|---|---|---|
| initrd | 30,853,422바이트 | 30,923,119바이트 |
| microvm 로그인까지 | 0.574 / 0.597초 | 0.559 / 0.568초 |
| microvm 커널 시간 | 517.8 / 530.3 ms | 504.4 / 520.7 ms |
| pvh 로그인까지 | 0.861 / 0.844초 | 0.851 / 0.857초 |
| 메모리 | 193.7 MiB | 193.7 MiB |

## 시험

시험 7개를 더해서 299개가 됐어요.

- `ferrox.ntp=` 없이: time 서비스가 쉬고 있고, `date +%N`이 10 ms 틱보다 잘게 읽혀요.
- `ferrox.ntp=10.0.2.2:포트`로 켜기(시험 도구가 호스트에 SNTP 서버를 띄워요): 부팅 때 `sntp -s`가 시계를 옮겼고 `ntpd`가 돌아요. 그 뒤 차이가 0.2초 안이에요(TCG라 넉넉히 잡았어요).
- `adjtimex -o 300000`(`ADJ_OFFSET`)이 시계를 0.3초 옮겨요.
- `sntp -s`(`ADJ_SETOFFSET`)가 0.05초 안으로 되돌리고, 단위를 마이크로초로 남겨요.
- root가 아니면 `adjtimex`로 시계를 못 바꿔요(`Operation not permitted`).

전체 시험: pvh 258/258(첫 번은 257/258, 예전부터 TCG에서 가끔 실패하는 `csched` 공정성 하나, 다시 돌려 258/258), bios 258/258, uefi 258/258.

## 아직 안 되는 것

- 시계를 천천히 미는 것(slew)과 빠르기 고치기(`ADJ_FREQUENCY`)는 없어요. 차이를 바로 옮겨요.
- kvmclock 벽시계는 진짜 KVM에서 시험하지 못했어요.
- TCG에서 부팅 때 맞춘 직후 다시 재면 0.03~0.05초 늦은 때가 있었어요(위 숫자). 왜 그런지는 아직 안 봤어요.
- `ferrox.ntp=`에 IP 주소 대신 이름(`pool.ntp.org`)을 적는 것은 시험하지 않았어요.
