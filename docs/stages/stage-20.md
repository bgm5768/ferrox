[← 단계 목록](README.md) · [19단계 →](stage-19.md)

# 20단계: 로그인, root, su, sudo, bash, nano, man

19단계에서 리눅스 명령은 거의 다 들어왔지만, 켜면 비밀번호 없이 바로 root 셸이었고 `bash`, `nano`, `man`, `sudo`가 없었어요. 20단계의 목표는 **리눅스에 처음 앉은 사람이 기대하는 순서 그대로**예요. 로그인 화면에서 이름과 비밀번호를 넣고, 진짜 bash에서 일하다가, 필요할 때 `sudo`나 `su -`로 root가 되고, `nano`로 파일을 고치고, 모르면 `man`을 봐요.

이번에도 프로그램은 하나도 고치지 않았어요. GNU bash 5.3, GNU nano 9.3, mandoc 1.14.6(`man`), sudo 1.9.17p2를 musl로 정적 링크해서 그대로 넣었어요. 대신 이 프로그램들이 리눅스 커널에 기대는 것, 즉 **가상 터미널(pty)**, **유닉스 도메인 소켓(AF_UNIX)**, **setuid 프로그램과 비밀번호 확인**을 커널에 채웠어요. sudo는 명령마다 새 가상 터미널을 열고, 그 안과 밖을 `socketpair`로 이어서 지켜봐요. 그래서 sudo가 된다는 것은 둘 다 진짜로 된다는 뜻이에요.

```
Ferrox 20 (tty1)

  Default accounts: root (password ferrox), user (password user)
  Change a password with: passwd

ferrox login: user
Password:
user@ferrox:~$ echo $0 $BASH_VERSION
-bash 5.3.0(1)-release
user@ferrox:~$ sudo id
[sudo] password for user:
uid=0(root) gid=0(root) groups=0(root),10(wheel)
user@ferrox:~$ sudo tty
/dev/pts/0
user@ferrox:~$ su -
Password:
root@ferrox:~# nano /etc/motd
root@ferrox:~# man sudoers
```

![20단계: 로그인 화면에서 root로 로그인](../../screenshots/21-stage20-login.png)

![20단계: user로 로그인해서 sudo, su](../../screenshots/21-stage20-sudo.png)

![20단계: nano로 파일 쓰기](../../screenshots/21-stage20-nano.png)

![20단계: man bash](../../screenshots/21-stage20-man.png)

## 진행 상황

사용자가 "bash man nano sudo ssh root su가 먼저"라고 해서 20단계의 범위를 넓혔어요. 그중 ssh만 21단계로 넘겼어요(ssh 서버는 이번에 만든 pty와 AF_UNIX 위에 올라가고, 암호 라이브러리가 더 필요해요).

| 할 것 | 상태 |
|---|---|
| 가상 터미널 `/dev/ptmx`, `/dev/pts/N`, 제어 터미널, 세션, 행업 | 끝 |
| AF_UNIX 소켓 (`socketpair`, 경로·추상 이름, `SCM_RIGHTS`, `SO_PEERCRED`) | 끝 |
| root 계정과 로그인 화면(`login`), SHA-512 비밀번호 | 끝 |
| setuid 프로그램으로 `su`, `sudo`, `passwd` | 끝 |
| 진짜 bash를 로그인 셸로 | 끝 |
| nano | 끝 |
| man (mandoc + 설명서 + `apropos` 목록) | 끝 |
| ssh | 21단계 |

## 20단계에서 한 것

- **로그인 화면** (`kernel/src/main.rs`): 커널이 셸 대신 busybox의 `login`을 띄워요. 이름과 비밀번호를 `/etc/passwd`, `/etc/shadow`와 맞춰 보고, 맞으면 그 사람의 uid·gid·그룹으로 바꾼 뒤 `/etc/passwd`에 적힌 로그인 셸을 띄워요. 셸에서 `exit`하면 다시 로그인 화면이에요. `/etc/issue`가 기본 계정을 알려 줘요.
- **계정** (`rootfs/etc/`): `root`(비밀번호 `ferrox`, 집 `/root`)와 `user`(비밀번호 `user`, 집 `/home/user`). 비밀번호는 SHA-512(`$6$`)로 `/etc/shadow`(0600)에 있어요. `user`는 `wheel` 그룹이라 `sudo`를 쓸 수 있어요. `passwd`로 바꿀 수 있어요(busybox를 SHA-512 기본으로 다시 빌드했어요).
- **setuid** (`build.rs`): `/usr/bin/sudo`와 `/bin/busybox`가 **setuid root(4755)**예요. 커널은 19단계부터 exec할 때 setuid 비트를 따랐지만, 그 비트가 붙은 프로그램이 없었어요. busybox는 `su`, `passwd`, `login`처럼 root가 필요한 명령에서만 그 권한을 쓰고, 나머지 명령은 시작하자마자 권한을 내려놓아요. 그래서 user가 `su -`로 root가 될 수 있어요(19단계에서는 못 했어요).
- **sudo 1.9.17p2** (`c/ports/`): PAM 없이 `/etc/shadow`를 직접 봐요. `/etc/sudoers`(0440)는 "root와 wheel 그룹은 비밀번호를 넣고 무엇이든"이에요. 비밀번호를 한 번 넣으면 몇 분 동안 기억해요(`/run/sudo`). 모든 명령은 `/var/log/sudo.log`에 남아요. `visudo`로 문법을 확인하며 고쳐요. sudo 1.9.14부터 기본인 `use_pty`라서 명령마다 새 가상 터미널에서 돌려요.
- **GNU bash 5.3** (`c/ports/`): root와 user의 로그인 셸이에요. 배열, 연관 배열, `[[ ]]`, `{1..10}`, 프로세스 치환 `<( )`, `shopt`, readline(화살표, Ctrl+R 찾기, Tab 완성), `~/.bash_history`가 리눅스와 같아요. 19단계의 ash는 `/bin/sh`로 그대로 있어요.
- **GNU nano 9.3** (`c/ports/`): ncurses를 안에 넣고, 터미널 정보(`linux`, `vt100`, `xterm` ...)도 안에 넣어서 `/usr/share/terminfo` 없이 화면을 그려요. Ctrl+O 저장, Ctrl+X 끝, Ctrl+G 도움말.
- **man** (`c/ports/`, `build.rs`): mandoc 하나가 `man`, `apropos`, `whatis`, `makewhatis`를 다 해요. bash, nano, sudo, sudoers, visudo, man, mandoc의 설명서와 새로 쓴 **`man ferrox`**(`rootfs/usr/share/man/man7/ferrox.7`)가 들어 있어요. 화면으로는 busybox `less`가 보여 줘요(`MANPAGER='less -R'`). `apropos`가 쓰는 목록(`mandoc.db`)은 빌드할 때 만들어 둬요.
- **가상 터미널** (`kernel/src/pty.rs` 새로, `kernel/src/tty.rs`): 19단계의 터미널 줄 규칙을 `Terminal` 구조체로 바꿔서 화면 콘솔과 가상 터미널이 같은 코드를 써요. `/dev/ptmx`를 열면 새 짝이 생기고, 반대쪽은 `/dev/pts/N`이에요(64개까지). `grantpt`/`unlockpt`/`ptsname`(`TIOCSPTLCK`, `TIOCGPTN`), `TIOCGPTPEER`, 창 크기, 주인 쪽에 쓴 Ctrl+C가 하인 쪽 앞쪽 그룹에 `SIGINT`로 가요. **제어 터미널**: 세션 대장이 처음 연 터미널(또는 `TIOCSCTTY`)이 그 세션의 터미널이 되고, `/dev/tty`는 그 터미널을 가리켜요. 주인 쪽을 닫으면 세션 대장에게 `SIGHUP`, 읽으면 `EIO`(리눅스와 같아요). `/dev/pts/N`의 주인과 권한은 `chown`/`chmod`로 바꿀 수 있어요.
- **AF_UNIX 소켓** (`kernel/src/unix.rs` 새로, `kernel/src/socket.rs`): `SOCK_STREAM`, `SOCK_DGRAM`, `SOCK_SEQPACKET`. `socketpair`, 파일 시스템의 이름(`bind`가 `S_IFSOCK` 파일을 만들어요), 추상 이름(`\0`으로 시작), 이름 없는 자동 이름, `listen`/`accept`/`connect`, `sendmsg`/`recvmsg`의 **`SCM_RIGHTS`(열린 파일을 다른 프로세스로 넘기기)**와 `SCM_CREDENTIALS`, `SO_PEERCRED`(상대의 pid·uid·gid), `shutdown`, `MSG_PEEK`, 자르기(`MSG_TRUNC`), 막힘 없는 모드, `poll`/`epoll`. 19단계의 자리표시를 진짜로 바꿨어요. 새 잠금 두 개(`unix` 21, `unix-names` 22)를 잠금 순서 검사기에 넣었어요.
- **`/dev/log`** (`kernel/src/vfs.rs`): `/dev`에는 새 파일을 만들 수 없어서, systemd처럼 `/dev/log`를 `/run/log`를 가리키는 링크로 두었어요. 그래서 busybox `syslogd`와 `logger`가 AF_UNIX 데이터그램으로 이야기해요.
- **고친 버그**: musl의 `ioctl()`은 요청 번호를 `int`로 받아요. 그래서 `0x80000000`보다 큰 번호(`TIOCGPTN` 같은 "읽기" 요청)는 위 32비트가 1로 채워져서 커널에 와요. 리눅스는 요청 번호를 32비트로만 보는데 우리 커널은 64비트 전체를 견줘서 `ENOTTY`를 돌려줬어요. 그래서 `openpty()`가 실패하고 sudo가 "unable to allocate pty"로 멈췄어요. `ptsname()`은 같은 요청을 다른 길로 보내서 괜찮았기 때문에 앞의 시험으로는 못 찾았어요.
- **시험 프로그램**: `cpty`(가상 터미널 20가지), `cunix`(AF_UNIX 35가지). 리눅스에서도 같은 파일이 모두 통과해요.
- `uname -r`은 `20.0-ferrox`, 상태 줄은 `Ferrox stage 20`이에요.

## 20단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 로그인 화면 | `kernel/src/main.rs`, `rootfs/etc/issue` | 켜면 `ferrox login:` |
| 계정, 비밀번호, wheel, sudoers, profile | `rootfs/etc/` (passwd, shadow, group, shells, sudoers, profile, motd) | `id`, `sudo -l` |
| setuid sudo·busybox, sudoers 0440, 설명서, mandoc.db | `build.rs` | `ls -l /usr/bin/sudo` |
| bash, nano, mandoc, sudo, visudo | `c/ports/` (bin/, man/, build.sh, README.md) | `bash --version`, `nano`, `man bash` |
| busybox: SHA-512 비밀번호 | `c/busybox/busybox`, `c/busybox/busybox.config` | `passwd` |
| 가상 터미널, 제어 터미널 | `kernel/src/pty.rs` (새로), `kernel/src/tty.rs`, `kernel/src/task.rs`, `kernel/src/linux.rs`, `kernel/src/linuxfs.rs`, `kernel/src/vfs.rs` | `cpty`, `script -c tty` |
| AF_UNIX 소켓 | `kernel/src/unix.rs` (새로), `kernel/src/socket.rs`, `kernel/src/fs.rs`, `kernel/src/lock.rs` | `cunix`, `logger hi` |
| ioctl 요청 번호를 32비트로 | `kernel/src/linux.rs` | `cpty`의 openpty 시험 |
| Ferrox 설명서 | `rootfs/usr/share/man/man7/ferrox.7` | `man ferrox` |
| 시험: 로그인한 뒤 시작, 20단계 시험 25개 | `tools/run_tests.py` | |

## 20단계 돌려 보기

```
cargo run                                   # ferrox login: 이 나와요
ferrox login: user                          # 비밀번호 user
user@ferrox:~$ sudo id                      # 내 비밀번호(user)를 물어요
user@ferrox:~$ sudo -l                      # 내가 할 수 있는 것
user@ferrox:~$ su -                         # root의 비밀번호(ferrox)
root@ferrox:~# nano /tmp/hello.txt          # Ctrl+O, Enter, Ctrl+X
root@ferrox:~# man bash                     # q로 끝
root@ferrox:~# apropos editor               # 설명서 찾기
root@ferrox:~# passwd                       # 비밀번호 바꾸기
root@ferrox:~# exit                         # 다시 user, 한 번 더 exit하면 로그인 화면
```

## 자동 테스트 (199개)

```
python3 tools/run_tests.py bios
python3 tools/run_tests.py uefi
MYOS_SMP=1 python3 tools/run_tests.py bios
MYOS_SMP=1 python3 tools/run_tests.py uefi
```

이제 켜면 로그인 화면이라서, 시험은 먼저 root로 로그인한 뒤 `exec /bin/sh -l`로 ash로 바꿔서 앞 단계 시험을 그대로 돌려요. 새 20단계 시험 25개는 `cpty`, `cunix`, `script`가 `/dev/pts/N`에서 도는지, `syslogd`와 `logger`가 `/dev/log`로 이야기하는지, bash(배열, 연관 배열, `[[ ]]`, 함수, here-string, 프로세스 치환), 권한(setuid 비트, SHA-512, root에서 user로, user가 root 비밀번호로 `su`, 틀린 비밀번호 거절), sudo(내 비밀번호로 root, 가상 터미널 안에서 돌기, `sudo -l`, 기록 파일, 비밀번호 없으면 거절, wheel이 아니면 거절, `visudo -c`), nano(키를 정말 눌러서 쓰고 Ctrl+O로 저장, Ctrl+X), man(`man -w`, 설명서 모양, `apropos`), 그리고 마지막에 셸을 끝내고 로그인 화면에서 틀린 비밀번호가 거절되고 맞는 비밀번호로 bash에 들어가는지 봐요.

결과: BIOS와 UEFI, CPU 4개와 1개, 네 가지 모두 **199개 중 199개 통과**예요(19단계 174개 + 20단계 25개). tap으로 하는 virtio-net 여러 대기열 시험 하나는 리눅스에서 root로 돌려야 해서 이번에도 건너뛰었어요.

마무리로 인사말(motd)이 두 번 나오던 것을 고친 뒤 BIOS 4 CPU와 UEFI 1 CPU를 한 번 더 돌렸어요. UEFI 1 CPU는 199개 모두 통과했고, BIOS 4 CPU에서는 16단계의 스케줄러 공평성 검사(`csched`의 바쁜 프로세스 8개가 고르게 도는지) 하나가 한 번 떨어졌어요(가장 적게 돈 것 5,058번, 가장 많이 돈 것 34,757번). 같은 이미지로 `csched`만 6번 더 돌렸을 때는 모두 통과했어요. 20단계에서 스케줄러는 고치지 않았지만, 드물게 한 프로세스가 덜 도는 일이 있다는 뜻이라 다음에 볼 거리로 적어 둬요.

## 지금의 한계 (20단계)

- **ssh가 아직 없어요.** 21단계에서 할 거예요. 지금은 QEMU 화면에서만 로그인할 수 있어요.
- **화면 터미널은 하나예요.** Alt+F2 같은 전환이 없어서 로그인도 한 곳에서만 해요. `who`, `last`, `w`는 비어 있어요.
- **동적 링크가 없어요.** 넣은 프로그램은 모두 정적 링크예요. 리눅스에서 가져온 보통 프로그램(glibc)은 안 돌아요.
- **PAM이 없어요.** sudo와 login은 `/etc/shadow`를 직접 봐요. 비밀번호를 여러 번 틀려도 잠그지 않아요.
- **`/root`와 `/home`은 램디스크예요.** 비밀번호를 바꾸거나 `~/.bash_history`를 남겨도 다시 켜면 처음으로 돌아가요. 오래 남길 것은 `/disk`에 두세요.
- **man 화면에서 굵은 글씨가 안 보여요.** busybox `less`가 겹쳐 쓰기(굵은 글씨) 표시를 지우고 보여 줘요. 내용은 다 나와요.
- **글꼴은 8x16 비트맵 하나예요.** 한글은 `■`로 나와요.
- **QEMU에서만 시험했어요.**

## 다음에 해 볼 만한 것

- **ssh 서버와 클라이언트**: 이번에 만든 가상 터미널과 AF_UNIX 위에, 호스트에서 `ssh -p 5522 user@127.0.0.1`로 들어오게.
- **동적 링크(ld.so)**: 리눅스에서 가져온 프로그램을 더 많이 그대로.
- **한글 글꼴**, **curl·git·Python 옮기기**. 자세한 순서는 [docs/ROADMAP.md](../ROADMAP.md)에 있어요.

---

[← 단계 목록](README.md) · [19단계 →](stage-19.md)
