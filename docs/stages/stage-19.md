[← 단계 목록](README.md) · [18단계 →](stage-18.md)

# 19단계: 리눅스 기본 명령어 전부

18단계까지 화면에서 돌던 셸은 직접 만든 작은 Rust 셸이었어요. 명령이 적었고, `ls -al`도 `vi`도 `history`도 화살표 키도 없었어요. 19단계에서는 **리눅스 사용자가 셸 앞에 앉았을 때 기대하는 것**을 목표로 했어요. 명령을 하나하나 새로 짜지 않고, 리눅스에서 쓰는 **busybox**(명령 400개쯤을 한 파일에 담은 프로그램)를 고치지 않고 그대로 기본 명령으로 넣었어요. 대신 busybox가 리눅스 커널에 기대하는 것을 커널에 채웠어요. 터미널(termios, raw 모드, 화면 제어 코드), 파일의 주인과 권한과 시각, 심볼릭·하드 링크, 새 디스크 파일 시스템, `/proc`, `/dev`, 사용자, 작업 제어, 커널 기록(dmesg)이에요.

```
root@ferrox:~# ls -al /etc
total 56
drwxr-xr-x    3 root     root           448 Dec 15 07:19 .
drwxr-xr-x   20 root     root           672 Dec 15 07:19 ..
-rw-r--r--    1 root     root           117 Dec 15 07:19 environment
-rw-r--r--    1 root     root            85 Dec 15 07:19 group
...
-rw-------    1 root     root           106 Dec 15 07:19 shadow
-rw-r--r--    1 root     root            26 Dec 15 07:19 shells
root@ferrox:~# uname -a
Linux ferrox 19.0-ferrox #19 SMP Ferrox stage 19 (hobby OS in Rust) x86_64 GNU/Linux
root@ferrox:~# id; uptime
uid=0(root) gid=0(root)
 07:20:53 up 1 min,  0 users,  load average: 0.00, 0.00, 0.00
root@ferrox:~# sleep 100
^Z[1]+  Stopped                    sleep 100
root@ferrox:~# pstree
init-+-sh-+-pstree
     |    `-sleep
     `-svd-+-busybox
           `-cepoll---3*[cepoll]
```

![19단계: 로그인 셸 ash에서 ls -al, uname -a, history](../../screenshots/20-stage19-shell.png)

![19단계: vi로 C 파일 쓰기](../../screenshots/20-stage19-vi.png)

![19단계: top을 끝낸 뒤 sleep을 Ctrl+Z로 멈추고 jobs, ps, pstree](../../screenshots/20-stage19-jobs.png)

## 19단계에서 한 것

- **busybox를 기본 명령으로** (`c/busybox/`, `build.rs`): busybox 1.36.1을 기본 설정(defconfig)으로 넓혀 musl 정적 링크로 만들었어요(1.2 MB). 명령 이름 400개쯤을 리눅스처럼 `/bin`, `/sbin`, `/usr/bin`, `/usr/sbin`에 심볼릭 링크로 만들어요. 로그인 셸은 busybox의 **ash**예요. 기록(`history`, 위아래 화살표, `~/.ash_history`에 남겨요. 다만 `/root`는 램디스크라 다시 켜면 사라져요), Tab 자동 완성, 줄 편집(좌우 화살표, Home/End, Ctrl+A/E/K/U/W, `set -o vi`), 작업 제어(`&`, Ctrl+Z, `jobs`, `fg`, `bg`), `$PATH`, 따옴표, `2>`, `&&`, `||`, `$( )`, `for`/`while`/`if`/함수, 셸 스크립트가 모두 리눅스와 같아요. `bash`라는 이름으로도 ash가 돌아요.
- **터미널 줄 규칙** (`kernel/src/tty.rs` 새로, `keyboard.rs`): 리눅스의 n_tty처럼 termios(`ICANON`, `ECHO`, `ISIG`, `VMIN`/`VTIME`, `ICRNL`, `OPOST|ONLCR`, 특수 문자)를 따라요. 키보드는 이제 바이트만 만들어요(화살표는 `ESC [ A`, F1~F12, Home/End/PgUp/PgDn/Insert/Delete). 그래서 키 하나하나를 받아야 하는 `vi`, `less`, `top`, ash의 줄 편집기가 돌아요. 창 크기(`TIOCGWINSZ`, `stty size`가 `39 160`), 앞쪽 프로세스 그룹(`TIOCSPGRP`), 뒤쪽 작업이 읽으려 하면 SIGTTIN으로 멈추기, Ctrl+C/Ctrl+\\/Ctrl+Z 시그널.
- **화면이 VT100 터미널로** (`kernel/src/console.rs`): 커서 이동, 줄·화면 지우기, 스크롤 영역, 줄 넣기·빼기, 글자 색과 반전, 대체 화면(`ESC[?1049h`), 커서 보이기·숨기기, 커서 위치 묻기(`ESC[6n`)를 알아들어요. `TERM=linux`.
- **파일 시스템을 리눅스답게** (`kernel/src/vfs.rs`, `fs.rs`): 아이노드마다 권한, 주인(uid/gid), 링크 수, 세 가지 시각(atime/mtime/ctime, 나노초까지)이 있어요. 심볼릭 링크(40번 넘게 따라가면 ELOOP), 하드 링크, 이름 있는 파이프(FIFO), 255바이트 이름, `rename`, 열어 둔 채 지운 파일. 경로를 걸을 때 디렉터리의 실행 권한을 보고, 마운트(`/disk`, `/proc`, `/dev`)와 `..`을 바르게 지나가요.
- **디스크 파일 시스템 MyFS 버전 2** (`kernel/src/diskfs.rs` 새로): 4 KiB 블록, 128바이트 아이노드(모드, 주인, 시각), 직접 12 + 간접 + 이중 간접 블록이라 **파일 하나 4 GiB까지**(5단계의 버전 1은 268 KiB, 이름 27바이트). 디렉터리 항목은 256바이트(이름 250바이트). 최근 블록 1024개(4 MiB) 캐시, 쓰기는 바로 디스크에도(write-through). **버전 1 디스크는 처음 마운트할 때 버전 2로 옮겨요**(옛 코드는 `diskfs1.rs`에 남겨서 읽기에만 써요). 새 `disk.img`는 64 MiB예요.
- **/proc** (`kernel/src/procfs.rs` 새로): `meminfo`, `uptime`, `loadavg`, `cpuinfo`, `stat`, `version`, `mounts`, `filesystems`, `self`, `<pid>/stat|status|statm|cmdline|comm|environ|exe|cwd|fd/|task/`, `net/dev|route|tcp|udp|arp|unix`, `sys/kernel/hostname`(쓰기 가능). 그래서 `ps`, `top`, `free`, `uptime`, `pstree`, `pidof`, `netstat`, `route`, `df`, `mount`가 그대로 돌아요. 진짜 init가 없어서 PID 1은 커널이 보여 주는 **가짜 init**이고, 부모가 없는 프로세스는 PID 1의 자식으로 보여요(`pstree`).
- **/dev** (`kernel/src/vfs.rs`): `null`, `zero`, `full`, `random`, `urandom`, `kmsg`, `tty`, `console`, `tty1`, `ttyS0`, `hdb`(데이터 디스크), `stdin`/`stdout`/`stderr`/`fd` 링크. `pts`와 `shm`은 빈 디렉터리예요(가상 터미널은 아직 없어요).
- **리눅스 시스템 호출 더** (`kernel/src/linuxfs.rs` 새로, `linux.rs`): `stat`/`lstat`/`fstatat`/`statx`의 진짜 값, `chmod`/`fchmodat`, `chown`/`lchown`/`fchownat`, `utimensat`(touch -d), `link`/`symlink`/`readlink`, `mknod`(FIFO), `rename`/`renameat2`, `umask`, `access`/`faccessat2`, `getdents64`의 종류, `statfs`(df), `sethostname`, `syslog`(dmesg), `reboot`, `setuid`/`setgid`/`setgroups`/`setresuid` 같은 사용자 바꾸기, `getrusage`, `sysinfo`, `times`, `prlimit64`, `sched_getaffinity` 등.
- **사용자와 권한**: `/etc/passwd`, `/etc/group`, `/etc/shadow`에 root(0)와 user(1000)가 있어요. 파일 권한을 진짜로 따져서 user는 root의 파일을 못 바꿔요. `su user`, `adduser`, `addgroup`, `passwd`, `chmod`, `chown`이 돼요. 로그인은 바로 root 셸이에요(로그인 화면 없음).
- **작업 제어**: 프로세스가 **멈춘 상태**(Stopped)를 새로 가져요. Ctrl+Z, SIGSTOP/SIGTSTP/SIGTTIN/SIGTTOU로 멈추고 SIGCONT로 다시 가요. `waitpid`의 `WUNTRACED`/`WCONTINUED`, 프로세스 그룹과 세션(`setpgid`, `setsid`, `getsid`).
- **네트워크 명령** (`kernel/src/netif.rs` 새로, `net/icmp.rs`, `socket.rs`): `ifconfig`와 `route`가 쓰는 소켓 ioctl(`SIOCGIFCONF`, `SIOCGIFADDR`, `SIOCSIFADDR`, `SIOCADDRT` ...), `ip addr`/`ip route`가 쓰는 넷링크 소켓(`NETLINK_ROUTE`), `ping`이 쓰는 ICMP 소켓(raw와 `SOCK_DGRAM`), `netstat`이 읽는 `/proc/net/tcp|udp`. musl의 `if_nametoindex`가 여는 `AF_UNIX` 소켓은 ioctl만 되는 자리표시예요(연결은 안 돼요).
- **커널 기록** (`kernel/src/klog.rs` 새로): 커널이 시리얼로 내보내는 메시지를 64 KiB 고리 버퍼에도 `[    1.234567]` 시각과 함께 남겨요. `dmesg`, `/dev/kmsg`.
- **끄기와 다시 켜기**: `poweroff`, `halt`, `reboot`, `shutdown -h now`(`/sbin/shutdown`은 작은 스크립트예요). busybox는 PID 1에 시그널을 보내서 끄는데, 커널이 가짜 init 대신 받아서 꺼요.
- **시계**: 부팅 뒤 시간을 TSC로 다시 맞춰서 `uptime`, `time`, `top`의 시간이 정확해졌어요. 날짜는 7단계부터 읽던 RTC예요.
- **예전 셸은 `fsh`로** 남겼어요. `lockstat`, `mem`, `format`, `dhcp`, `lspci`처럼 Ferrox에만 있는 명령은 같은 이름의 작은 스크립트가 `fsh -c`로 넘겨서 ash에서도 그대로 써요. `cinfo`, `cthread`, `pkg`, `svc` 같은 앞 단계 프로그램도 그대로예요.
- **고친 버그 둘**
  - 시그널로 죽인 프로세스가 커널 안에서 자고 있으면(예: `accept`에서 기다리는 웹 서버), 예전에는 그 자리에서 정리해서 커널 스택이 들고 있던 소켓을 놓지 못했어요. 그래서 `svc restart www`가 "Address in use"로 실패했어요. 이제 그 프로세스가 깨어나 스스로 끝나게 해요.
  - 화면 제어 코드에서 두 자리 숫자를 잘못 읽었어요(`ESC[39;1H`가 3번째 줄로 갔어요). 18단계까지는 쓰는 프로그램이 없어서 몰랐는데, `vi` 화면이 깨져서 찾았어요.

## 19단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| busybox 기본 설정, 명령 400개, ash 로그인 셸 | `c/busybox/` (busybox, busybox.config, applets.txt, build.sh), `build.rs`, `kernel/src/main.rs` | `busybox --list \| wc -l` |
| /etc 파일들(passwd, group, shadow, profile, hostname, motd ...) | `rootfs/etc/` | `cat /etc/passwd`, `id` |
| tty 줄 규칙, termios, 창 크기, 작업 제어 | `kernel/src/tty.rs` (새로), `kernel/src/keyboard.rs`, `kernel/src/linux.rs` | `stty -a`, `vi`, Ctrl+Z |
| VT100 화면 | `kernel/src/console.rs` | `vi`, `less`, `top`, `ls --color` |
| 권한, 주인, 시각, 링크가 있는 램디스크와 VFS | `kernel/src/fs.rs`, `kernel/src/vfs.rs` | `ls -al`, `ln -s`, `stat` |
| MyFS 버전 2(4 KiB 블록, 4 GiB 파일), 버전 1 옮기기 | `kernel/src/diskfs.rs` (새로), `kernel/src/diskfs1.rs` | `dd if=/dev/zero of=/disk/big bs=1M count=2`, `df -h` |
| /proc, /dev | `kernel/src/procfs.rs` (새로), `kernel/src/vfs.rs` | `ps`, `top`, `free`, `pstree`, `ls /dev` |
| 파일·사용자 시스템 호출 | `kernel/src/linuxfs.rs` (새로), `kernel/src/linux.rs`, `kernel/src/process.rs` | `chmod`, `chown`, `su user` |
| 멈춘 프로세스, SIGCONT, WUNTRACED | `kernel/src/task.rs`, `kernel/src/scheduler.rs`, `kernel/src/signal.rs` | `sleep 30`, Ctrl+Z, `fg` |
| ifconfig·route ioctl, 넷링크, ICMP 소켓, AF_UNIX 자리표시 | `kernel/src/netif.rs` (새로), `kernel/src/net/icmp.rs`, `kernel/src/socket.rs`, `kernel/src/net/mod.rs` | `ifconfig`, `ip addr`, `ping -c 3 10.0.2.2` |
| 커널 기록 | `kernel/src/klog.rs` (새로) | `dmesg \| tail` |
| 끄기: PID 1 시그널 | `kernel/src/linux.rs`, `rootfs/sbin/shutdown` | `poweroff` |
| Ferrox 전용 명령은 fsh로 | `build.rs` | `lockstat`, `mem` |
| 테스트를 ash 기준으로, 명령 종류별 시험 | `tools/run_tests.py` | |
| `uname`과 상태 줄 19 | `kernel/src/linux.rs`, `kernel/src/console.rs` | `uname -a` |

## 19단계 돌려 보기

```
cargo run                                   # 켜지면 바로 root@ferrox:~# (ash)
root@ferrox:~# cat /README.txt              # 해 볼 것들
root@ferrox:~# busybox --list               # 들어 있는 명령 모두
root@ferrox:~# ls -al /etc                  # 권한, 주인, 크기, 시각
root@ferrox:~# vi hello.txt                 # i로 쓰고, Esc, :wq
root@ferrox:~# top                          # q로 끝
root@ferrox:~# sleep 100                    # Ctrl+Z 다음 jobs, fg, Ctrl+C
root@ferrox:~# history                      # 위 화살표로 앞 명령, Tab으로 자동 완성
root@ferrox:~# ping -c 3 10.0.2.2           # 호스트(QEMU의 게이트웨이)
root@ferrox:~# su user                      # 보통 사용자로 (exit로 돌아와요)
root@ferrox:~# poweroff                     # 끄기
```

## 자동 테스트 (174개, 리눅스 root이고 tap을 쓸 수 있으면 176개)

```
python3 tools/run_tests.py bios
python3 tools/run_tests.py uefi
MYOS_SMP=1 python3 tools/run_tests.py bios
MYOS_SMP=1 python3 tools/run_tests.py uefi
```

셸이 ash로 바뀌어서 앞 단계의 시험도 모두 ash로 다시 썼어요(프롬프트, 오류 문구, `$?`로 끝 코드 보기). 새로 더한 19단계 시험은 명령 종류별이에요. 파일(`mkdir -p`, `ls -al`, `cp -r`, `mv`, `find`, `rm -r`, `ln -s`, 하드 링크, `chmod`, `chown`, `touch -d`, `du`, `df`, `tar czf`, `gzip`, `md5sum`, `sha256sum`, /disk에 2 MiB 파일), 글(`sort | uniq -c`, `cut`, `sed`, `awk`, `tr`, `grep -E`, `tail`, `wc`, `diff -u`, `xargs`, `tee`, `less`, `more`), 시스템(`uname -a`, `hostname`, `whoami`, `id`, `uptime`, `free`, `date`, `ps`, `pstree`, `/proc`, `/dev`, `mount`, `dmesg`, `env`, `which`, `kill -l`, `top -b`, `time`, `timeout`), 사용자(`su user`, `adduser`), 네트워크(`ifconfig`, `ip addr`, `ip route`, `route -n`, `ping`, `netstat -tln`), 셸(`$PATH`, 따옴표, `2>`, `||`, `&&`, `$( )`, `for`, 셸 스크립트, `bash -c`), 그리고 키를 정말 눌러 보는 시험(위 화살표 기록, `history`, Tab 완성, Ctrl+Z와 `jobs`, `fg`와 Ctrl+C, `vi`로 쓰고 `:wq`, `less`, `top`, `tail -f`, `ls --color`)이에요.

스레드 메모리 검사는 바꿨어요. 셸(ash)과 서비스가 쓰는 메모리가 위아래로 200 프레임쯤 흔들려서, 셸을 한 번 데운 뒤 스레드 프로그램들을 다시 돌린 앞뒤가 1 MiB(256 프레임) 안인지 봐요. 같은 일을 여섯 번 되풀이해도 쓰는 프레임이 늘지 않는 것을 따로 확인했어요.

BIOS와 UEFI, CPU 4개와 1개 네 가지 모두 174/174 통과했어요(이 컴퓨터에서는 tap을 쓸 수 없어서 tap 시험 2개는 건너뛰었어요). `uname -r`은 `19.0-ferrox`예요.

## 지금의 한계 (19단계)

- **진짜 bash가 아니에요.** busybox ash라서 bash에만 있는 것(배열, `[[ ]]`의 일부, `{1..10}` 같은 중괄호 펼치기, `shopt`)은 안 돼요. `bash`라는 이름은 ash로 가요.
- **busybox판 명령이에요.** GNU coreutils의 드문 옵션은 없을 수 있어요. `man`, `nano`, `sudo`, `ssh`, `curl`, `python`, `gcc`, `git`은 없어요(busybox에 없고, 우리가 아직 넣지 않았어요).
- **로그인 화면이 없어요.** 켜면 바로 root 셸이에요. `passwd`로 비밀번호를 바꿀 수는 있지만 쓰는 곳이 없어요. `who`, `last`, `w`는 기록(utmp/wtmp)이 없어서 비어 있어요.
- **setuid 프로그램이 없어요.** 그래서 user가 `su`로 root가 될 수 없어요(root에서 user로는 돼요). `sudo`도 없어요.
- **동적 링크가 없어요.** 정적으로 묶은 프로그램만 돌아요. 리눅스에서 가져온 보통 프로그램(glibc 동적 링크)은 안 돌아요.
- **`mount`로 새 파일 시스템을 붙일 수 없어요.** `/`, `/disk`, `/proc`, `/dev`는 커널이 정해 둔 대로예요. `mount`는 보여 주기만 해요. `/sys`, `tmpfs`, USB, CD도 없어요.
- **유닉스 도메인 소켓(AF_UNIX), IPv6, 가상 터미널(pty)이 없어요.** `syslogd`/`logger`의 소켓, `script`, `ssh` 같은 것이 안 돼요. 화면 터미널도 하나뿐이에요(Alt+F2 같은 전환 없음).
- **`nslookup localhost`는 실패해요.** busybox `nslookup`은 `/etc/hosts`를 보지 않고 DNS(QEMU의 10.0.2.3)에 바로 물어요. `ping`, `wget`의 이름 찾기는 `/etc/hosts`를 봐요.
- **글꼴은 8x16 비트맵 하나예요.** 한글처럼 ASCII 밖의 글자는 화면에 `■`로 나와요(파일에는 그대로 남아요).
- **QEMU에서만 시험했어요.** 진짜 PC의 키보드(USB 키보드를 PS/2로 흉내 내는 BIOS 기능 필요)와 화면에서는 아직 안 해 봤어요.

## 다음에 해 볼 만한 것

- **가상 터미널(pty)과 AF_UNIX 소켓**: `script`, `tmux` 같은 프로그램, `syslogd`, 그리고 나중의 SSH 서버.
- **setuid와 로그인**: `getty` + `login`으로 비밀번호를 묻고, `su`와 `sudo`가 되게.
- **동적 링크(ld.so)**: 리눅스에서 가져온 프로그램을 더 많이 그대로.
- **virtio-blk, 페이지 폴트를 BKL 밖으로, IOAPIC**: 18단계에서 미룬 것들. 자세한 순서는 [docs/ROADMAP.md](../ROADMAP.md)에 있어요.

---

[← 단계 목록](README.md) · [18단계 →](stage-18.md)
