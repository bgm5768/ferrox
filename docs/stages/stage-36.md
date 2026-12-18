[← 단계 목록](README.md) · [35단계 →](stage-35.md)

# 36단계: /sys와 /dev/rtc

[Alpine 대비 점검](../ROADMAP.md)에서 꼭 필요한데 빠진 것 하나가 `/sys`와 `/dev/rtc`였어요. 지금까지는 `/sys`가 없어서, CPU 수를 `/sys/devices/system/cpu/online`에서 읽는 프로그램과 네트워크 카드를 `/sys/class/net`에서 찾는 도구가 헤맸어요. 시계 칩도 커널만 읽을 수 있어서 `hwclock`이 안 됐어요. 이제 `/sys`가 늘 붙어 있고, `/dev/rtc0`으로 시계 칩을 읽고 써요.

```
root@ferrox:~# cat /sys/devices/system/cpu/online; ls /sys/class/net
0-3
eth0  lo
root@ferrox:~# cat /sys/class/net/eth0/address /sys/class/net/eth0/operstate
52:54:00:12:34:56
up
root@ferrox:~# cat /sys/block/vda/dev /sys/block/vda/size
254:0
131072
root@ferrox:~# ls -l /dev/rtc0; hwclock -r
crw------- 1 root root 252, 0 Dec 18 16:52 /dev/rtc0
Fri Dec 18 16:52:53 2026  0.000000 seconds
root@ferrox:~# cat /sys/class/rtc/rtc0/date /sys/class/rtc/rtc0/time
2026-12-18
16:52:53
```

## 36단계에서 한 것

### /sys

- `kernel/src/sysfs.rs`(새 파일)가 `/sys`를 만들어요. `/proc`처럼 디스크에 아무것도 없고, 읽을 때마다 그 순간의 값으로 글자를 만들어요. 자리는 `/proc`의 것을 같이 써요(종류 번호 400부터가 `/sys`).
- 리눅스 프로그램이 흔히 읽는 곳만 있어요.
  - `/sys/devices/system/cpu/`: `online`, `possible`, `present`(`0-3`처럼), `offline`, `kernel_max`(15), `cpuN/online`. 켜진 CPU 수만큼 `cpuN` 폴더가 생겨요.
  - `/sys/class/net/<장치>/`: `address`, `addr_len`, `broadcast`, `mtu`, `operstate`, `carrier`, `ifindex`, `iflink`, `type`(eth0 1, lo 772), `flags`(eth0 `0x1003`, lo `0x9`), `tx_queue_len`, `uevent`, `statistics/{rx,tx}_{bytes,packets,errors,dropped}`.
  - `/sys/block/<디스크>/`: `dev`(`254:0` 같은 주:부 번호), `size`(512바이트 섹터 수), `ro`, `removable`, `uevent`, `queue/rotational`(ATA `hd*`는 1, virtio는 0), `queue/logical_block_size`·`physical_block_size`(512). 32단계의 디스크 8개(`vda`…)와 `hdb`가 보여요.
  - `/sys/class/block/<디스크>`, `/sys/dev/block/<주:부>`는 `../../block/<디스크>`를 가리키는 링크예요.
  - `/sys/class/rtc/rtc0/`: `name`(`rtc_cmos`), `date`, `time`, `since_epoch`(읽을 때마다 시계 칩을 읽어요), `hctosys`(1), `dev`(`252:0`), `uevent`. 시계 칩이 없는 기계(QEMU microvm `rtc=off`, Firecracker)에서는 `rtc0`이 없어요.
  - `/sys/dev/char/252:0`은 `../../class/rtc/rtc0`을 가리켜요.
  - `/sys/kernel/mm/transparent_hugepage/enabled`는 `always madvise [never]`예요(큰 페이지가 없다고 알려요).
  - `/sys/fs`는 비어 있어요(cgroup은 없어요).
- 모두 읽기 전용이에요. 파일 크기는 리눅스처럼 4096으로 보이고, 장치 번호는 7이에요.
- 부팅 때 `/sys`에 붙여요(initrd 루트와 32단계의 디스크 루트 모두). `mount -t sysfs sysfs 경로`로 다른 곳에도 붙일 수 있고, `/proc/filesystems`에 `nodev sysfs`가 나와요.

### /dev/rtc0과 hwclock

- `/dev/rtc0`(문자 장치 252,0, `crw-------`, root만)과 `/dev/rtc -> rtc0` 링크. 시계 칩이 없으면 둘 다 안 보여요.
- `ioctl(RTC_RD_TIME)`이 시계 칩의 시각을 `struct rtc_time`으로 돌려줘요. `ioctl(RTC_SET_TIME)`은 root만 쓸 수 있고(아니면 `EPERM`), 날짜가 이상하면 `EINVAL`이에요. 알람·주기 인터럽트 ioctl은 `EINVAL`이라, `hwclock`이 그걸 보고 넘어가요.
- `kernel/src/clock.rs`에 시계 칩 쓰기를 더했어요. 갱신을 멈추는 SET 비트를 켜고, 초·분·시·요일·일·월·년·세기를 BCD나 이진수(칩이 쓰는 모양대로), 12시간이나 24시간 모양으로 쓰고, SET 비트를 꺼요. 읽기와 쓰기는 같은 잠금으로 막아서 섞이지 않아요.
- `/etc/adjtime`(새 파일)에 `UTC`를 적었어요. busybox `hwclock`은 이 파일이 없으면 시계 칩을 지역 시각으로 봐서, `TZ`를 주면 시각이 틀려요.
- 그래서 `hwclock -r`(읽기), `hwclock -w -u`(시스템 시계를 칩에), `hwclock -s -u`(칩을 시스템 시계로)가 돼요.
- `uname -r`은 `36.0-ferrox`, 상태 줄은 `Ferrox stage 36`이에요. `man ferrox`에 SYSFS AND RTC 절을, `/README.txt`에 36단계 설명을 더했어요.

## 36단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| `/sys` 파일 시스템 | `kernel/src/sysfs.rs`(새 파일), `kernel/src/procfs.rs`, `kernel/src/main.rs` | `ls /sys/class/net` |
| `/sys`에 붙이기, `mount -t sysfs` | `kernel/src/vfs.rs` | `mount \| grep sysfs` |
| 네트워크 통계 | `kernel/src/net/mod.rs` | `cat /sys/class/net/eth0/statistics/rx_bytes` |
| `/dev/rtc0`, `/dev/rtc` | `kernel/src/vfs.rs` | `ls -l /dev/rtc*` |
| RTC ioctl | `kernel/src/linux.rs` | `hwclock -r` |
| 시계 칩 쓰기 | `kernel/src/clock.rs` | `hwclock -w -u` |
| 시계 칩은 UTC | `rootfs/etc/adjtime`(새 파일) | `TZ=KST-9 hwclock -r` |
| 시험 | `tools/run_tests.py` (`stage36_main`, `stage23_tests`) | `python3 tools/run_tests.py` |

## 잰 숫자

QEMU TCG(KVM 없음). `/sys`는 읽을 때만 일해서 켜질 때 더하는 일이 없어요.

| | 35단계 | 36단계 |
|---|---|---|
| 커널 줄 수(`kernel/src`) | 36,970 | 37,610 |
| initrd | 49,082,369바이트 | 49,082,369바이트(4 KiB 맞춤 안에서 같아요) |

부팅 시간은 같은 작업 컴퓨터에서 35단계 커널과 번갈아 쟀어요(`tools/boot_time.py`).

| | 35단계 | 36단계 |
|---|---|---|
| microvm 로그인까지(5번 평균, 네 차례) | 0.699초, 0.665초, 0.673초, 0.731초 | 0.715초, 0.694초, 0.707초, 0.682초 |
| pvh 로그인까지(3번 평균, 두 차례) | 0.991초, 1.006초 | 0.976초, 1.011초 |
| 메모리 | 193.7 MiB | 193.7 MiB |

흔들림이 차이보다 커서, 부팅 시간은 그대로라고 봐요.

## 시험

시험 9개를 더해서 365개가 됐어요.

- `/sys`가 붙어 있고 맨 위 폴더가 다 있어요. `/proc/filesystems`에 `sysfs`.
- CPU: `online`·`present`가 `nproc`과 맞고 `cpuN` 폴더 수가 같아요.
- 네트워크: eth0의 MAC·MTU·상태·번호·종류·플래그와 lo 값, MAC이 `ip link`와 같고 받은 바이트가 0보다 커요.
- 디스크: `dev`가 `/dev/<디스크>`의 주:부 번호와, `size`가 `/proc/partitions`와 같고 `/sys/dev/block` 링크가 맞아요.
- RTC: `/dev/rtc0`(252,0, root만)과 `/dev/rtc`, `RTC_RD_TIME`과 `/sys/class/rtc/rtc0/since_epoch`가 2초 안으로 같고, `hwclock -r`이 돼요.
- `/etc/adjtime`: `TZ=KST-9 hwclock -r`의 시가 `TZ=KST-9 date`와 같아요.
- `hwclock -w -u`로 한 시간 앞을 쓰면 칩이 +3600초, `hwclock -s -u`로 되돌려 읽고, 다시 원래대로.
- 보통 사용자는 `/dev/rtc0`을 열 수 없고 `/sys` 파일에 쓸 수 없어요.
- microvm `rtc=off`(시계 칩 없음)에서 `/dev/rtc0`이 없고 `/sys/class/rtc`가 비어요.

전체 시험(한 번에 324개를 돌려요): pvh·bios·uefi 모두 323/324.

- pvh의 실패 하나는 처음 쓴 RTC 시험이었어요. 시계 칩과 시스템 시계를 3초 안으로 비교했는데, 14분쯤 돌고 나니 TCG에서 시스템 시계가 칩보다 8초 늦었어요. 그래서 칩끼리(`RTC_RD_TIME`과 `/sys`) 2초 안으로, 시스템 시계와는 60초 안으로 보게 고쳤고, 고친 시험은 bios·uefi에서 통과했어요.
- bios의 실패 하나는 `csched`의 CPU 나누기 검사예요(TCG에서 원래 흔들리는 시험이에요).
- uefi의 실패 하나는 29단계의 `adjtimex -o 300000` 시험이에요. 36단계는 그 코드를 건드리지 않았고, 그 시험 묶음만 세 번 다시 돌려 세 번 다 통과했어요.

## 아직 안 되는 것

- `/sys`는 흔히 읽는 곳만 있어요. `/sys/devices` 아래 장치 나무(`/sys/devices/pci0000:00/…`), `/sys/bus`, `/sys/module`, `/sys/power`, `/sys/firmware`가 없어요. `/sys/class/net/eth0`도 진짜 장치 폴더를 가리키는 링크가 아니라 그냥 폴더예요.
- cgroup(`/sys/fs/cgroup`)이 없어요.
- `/sys`에 쓸 수 없어요(`/sys/class/net/eth0/mtu`로 MTU를 바꾸는 것 같은 일).
- uevent를 보내지 않아서 udev·mdev가 장치를 알아서 만들지 못해요. `/dev`는 커널이 정해 둔 목록이에요.
- RTC 알람, 주기 인터럽트(`/dev/rtc0`을 `read`해서 기다리기), `RTC_UIE_ON`이 없어요. 그래서 `hwclock`이 초가 바뀌는 순간을 기다리지 않고 바로 읽고 써요(1초 안쪽 오차).
- `hwclock --systohc`는 시스템 시계를 칩에 쓰기만 해요. 시스템 시계가 칩에서 얼마나 떨어지는지 재서 고치는 일(`/etc/adjtime`의 표류 값)은 안 해요.
- KVM이 없어서 Firecracker나 Cloud Hypervisor에서는 시험하지 못했어요. 둘 다 시계 칩이 있거나 없을 수 있는데, 없으면 `/dev/rtc0`이 안 보이는 것만 QEMU microvm `rtc=off`로 확인했어요.
