[← 단계 목록](README.md) · [37단계 →](stage-37.md)

# 38단계: 프로세스별 권한(정책)

[로드맵](../ROADMAP.md) C9를 했어요. 30단계부터 커널이 "무엇을 했나"를 적었다면, 이제 커널이 "무엇을 해도 되나"를 지켜요. 에이전트 작업(세션) 하나에 정책 파일을 하나 붙이면, 그 프로세스와 자식·손자 모두가 정책에 적힌 경로만 읽고 쓰고, 적힌 프로그램만 실행하고, 적힌 곳에만 접속해요. 붙인 정책은 뗄 수 없어요. 그 안에서 root가 되어도, `sudo`를 불러도 그대로예요. 정책에 없는 일은 모두 막고, 막은 일은 커널 기록에 남아요.

원래 계획이던 "서비스마다 다른 사용자"도 함께 했어요. 웹 서비스 셋(web, www, https)이 이제 root가 아니라 `www-data`로, 저마다 자기 정책 안에서 돌아요.

```
root@ferrox:~# sandbox -u user -f agent -- bash -c 'id -un; git --version; python3 -c "print(6*7)"; echo hi > ~/notes.txt; echo hi > /tmp/notes.txt && echo tmp ok; sudo -n true'
user
git version 2.43.0
42
bash: line 1: /home/user/notes.txt: Permission denied
tmp ok
sudo: effective uid is not 0, is /usr/bin/sudo on a file system with the 'nosuid' option set or an NFS file system without root privileges?
root@ferrox:~# grep '"deny"' /proc/audit | tail -n 1
{"seq":110,"t":1797925735.949550,"pid":48,"ppid":9,"uid":1000,"comm":"bash","policy":"agent","sbx":4,"ev":"deny","op":"write","what":"/home/user/notes.txt","ret":-13}
```

`agent` 정책은 `/home`을 읽기만 허락하고 쓰기는 `/tmp`만 허락해요. 정책 안에서는 setuid가 듣지 않아서 `sudo`도 root가 되지 못해요. root가 정책을 붙여도 `mount`, `hostname`, `date -s`, `poweroff` 같은 관리 일은 막혀요.

## 정책 파일

한 줄에 규칙 하나예요. `#`부터는 설명이에요. 예시는 `/etc/ferrox/policy/`에 있어요(`agent`, `web`, `www`, `https`).

```
name agent                                   # 이름(기록과 /proc에 보여요)
exec  /bin /sbin /usr/bin /usr/sbin /usr/libexec /lib /usr/lib
read  /etc /usr/share /usr/include /home
write /tmp
dns 10.0.2.3                                 # 이 DNS 서버의 답으로 이름 규칙의 주소를 배워요
connect tcp github.com:443 *.github.com:443
connect tcp 10.0.2.2:8000-8999
connect tcp 127.0.0.1:8081 127.0.0.1:443
```

| 규칙 | 뜻 |
|---|---|
| `read 경로...` | 그 아래 파일 열어 읽기, 디렉터리 목록 |
| `write 경로...` | 읽기 + 열어 쓰기, 만들기, 지우기, 이름 바꾸기, 링크, `chmod`·`chown`·`touch`·`truncate` |
| `exec 경로...` | 읽기 + 프로그램 실행, 동적 로더, `PROT_EXEC`로 파일 올리기 |
| `connect [tcp\|udp\|icmp] 주소[:포트]` | TCP 접속, UDP 보내기, ping. 주소는 `*`, `10.0.2.0/24`, `[::1]`, `example.com`, `*.example.com`. 포트는 `80`, `8000-8999`, `*`. 프로토콜을 빼면 TCP와 UDP |
| `listen [tcp\|udp] 포트` | 그 포트에 `bind`·`listen`(포트 0으로 묶는 것은 언제나 돼요) |
| `dns 주소[:포트]` | 그 DNS 서버에 묻기를 허락하고, 그 답에서 이름 규칙의 주소를 배워요 |

- 경로 규칙은 그 경로 자신과 그 아래 전부예요. 커널은 심볼릭 링크와 `..`을 모두 푼 진짜 경로로 비교해서, `/tmp/x -> /root/secret` 같은 링크로 돌아갈 수 없어요. 규칙의 경로도 붙일 때 진짜 경로로 바꿔요(아직 없는 경로는 있는 데까지만).
- 정책에 없는 것은 모두 막아요. 언제나 되는 것은 `/dev/null`·`zero`·`full`·`tty`·`ptmx`·`pts` 읽고 쓰기, `/dev/urandom`·`random` 읽기, `/sys` 읽기, `/proc` 읽기(다른 세션 프로세스의 `/proc/<pid>`와 `/proc/audit`는 빼고), 그리고 정책을 붙이기 전에 열어 둔 파일 번호예요.
- 틀린 줄이 있으면 정책 전체를 받지 않아요. `sandbox`가 파일 이름과 줄 번호로 알려 줘요.

```
$ printf 'name x\nreaad /etc\n' > /tmp/bad.policy; sandbox -t /tmp/bad.policy
sandbox: /tmp/bad.policy: line 2: unknown rule 'reaad' (use name, read, write, exec, connect, listen, dns)
```

## 붙이는 법: `sandbox`

```
sandbox [-f 정책]... [-n 이름] [-r 경로]... [-w 경로]... [-x 경로]... [-c 주소]... [-l 포트]... [-d DNS]... [-u 사용자] [-v] [--] [명령...]
sandbox -s [pid]      그 프로세스의 정책 보기(없으면 부른 셸)
sandbox -t 정책...     정책 파일이 맞는지만 보기
```

- `-f agent`처럼 `/`가 없으면 `/etc/ferrox/policy/agent.policy`예요. `-r -w -x -c -l -d`는 그 자리에서 규칙 한 줄을 더해요(`-c tcp:10.0.2.2:80`).
- `sandbox`가 하는 일은 셋뿐이에요. 정책 글을 모아 `/proc/self/policy`에 한 번에 쓰고(커널이 읽어 붙여요), `-u`면 사용자를 바꾸고, 명령을 실행해요. 지키는 일은 모두 커널이 해요.
- 정책이 붙은 프로세스에서 또 붙이면 안쪽에 한 겹 더 쌓여서, 두 겹이 모두 허락하는 것만 돼요. 넓은 정책을 써도 좁아지기만 해요(최대 8겹).
- `/proc/<pid>/policy`는 정리한 규칙과 막은 횟수, 배운 주소를 보여 줘요. 남의 프로세스에는 붙일 수 없어요(EPERM).
- 글이 틀리면 `write`가 `EINVAL`이고, 까닭은 `/proc/self/policy_error`에 있어요. `/proc/policy_status`는 붙인 수와 막은 수예요.

## 커널이 지키는 곳 (`kernel/src/policy.rs`)

정책은 프로세스 자격(`Cred`)에 들어 있어요(`Arc`로 겹 목록). 그래서 fork, 스레드, exec가 따로 하는 일 없이 물려받고, 뗄 방법이 없어요. 정책이 없는 프로세스는 검사마다 `Option` 하나만 봐요(스케줄러 락 없이).

| 막는 것 | 어디서 |
|---|---|
| 읽기·쓰기로 열기 | `linuxfs::sys_openat`. 진짜 경로를 열린 파일에 적어 둬요(아래 mmap 검사가 써요) |
| 만들기·지우기·이름 바꾸기·링크 | `vfs`의 `create`, `mkdir`, `mkfifo`, `mksock`, `symlink`, `link`, `unlink`, `rmdir`, `rename`(리눅스 호출과 우리 OS 호출이 모두 지나요) |
| 권한·주인·시각·크기 바꾸기 | `chmod`·`chown`·`utimensat`·`utimes`·`truncate`, 열린 번호로 하는 `fchmod`·`fchown`·`futimens`도 그 파일 경로로 |
| 실행 | `process::build` 한 곳(execve, execveat, spawn, `#!` 해석기, PT_INTERP 동적 로더) |
| 실행할 메모리 | `mmap(PROT_EXEC)`은 exec 규칙 안 파일에서만, 익명 메모리는 안 돼요. `mprotect`로 실행을 새로 켜는 것도 안 돼요 |
| 접속·기다리기 | `socket.rs`의 TCP `connect`, UDP·ICMP 보내기(데이터그램마다), `bind`(포트가 0이 아니면), `listen` |
| AF_UNIX | 경로 이름 소켓은 그 경로에 쓰기가 돼야 접속(리눅스도 소켓 파일의 w를 봐요), 추상 이름은 막아요 |

함께 막는 것들이에요. 하나라도 열려 있으면 정책을 벗어나는 길이 돼요.

- **setuid 끄기**: 정책 안에서는 setuid·setgid 비트를 보지 않아요(`nosuid`처럼). 그래서 user로 들어간 에이전트가 `sudo`·`su`로 root가 될 수 없어요. 정책은 사용자가 바뀌어도 남지만, `sudo` 같은 프로그램이 정책 때문에 반쯤 실패하면서 엉뚱한 일을 하지 않게 아예 바꾸지 않아요.
- **관리 일**: root여도 `mount`·`umount`, 시계(`settimeofday`, `clock_settime`, `adjtimex`, RTC), 호스트 이름, `reboot`·`poweroff`, 네트워크 설정(`ifconfig`), `TIOCSTI`(터미널에 키 넣기: 정책이 끝난 뒤 바깥 셸이 실행하게 하는 길), 커널 메시지 지우기가 `EPERM`이에요.
- **세션 밖 건드리기**: 시그널(`kill`, `tgkill`)과 `/proc/<pid>/fd/<n>` 열기(그 프로세스의 열린 파일을 가져가는 길)는 같은 세션이나 그 안쪽 세션의 프로세스에만 돼요. 다른 세션의 `/proc/<pid>`는 읽지도 못해요.
- **하드 링크**: 원본도 쓰기가 되는 파일이어야 해요. 아니면 읽기만 되는 `/etc/shadow`를 쓰기가 되는 `/tmp`에 하드 링크로 붙여 고칠 수 있어요.
- **argv[0]**: 실행하는 이름과 argv[0]의 이름이 같아야 해요. busybox·coreutils는 argv[0]로 어떤 명령이 될지 골라서, `/bin/ls`만 허락해도 `execve("/bin/ls", ["rm", ...])`로 `rm`이 돼요. exec 규칙의 파일 링크(`/bin/sh -> busybox`)는 링크 이름 그대로 비교해요.
- **동적 로더 우회**: `/lib/ld-musl-x86_64.so.1 /tmp/프로그램`으로 exec 규칙 밖 프로그램을 돌리는 길은, 로더가 그 파일을 `PROT_EXEC`로 올릴 때 막혀요.
- **우리 OS 자체 시스템 호출**(`int 0x80`): 읽고 쓰기, 끝내기, 기다리기, 시간 같은 16개만 돼요. 나머지(파일 열기, 실행, 디스크 지우기, 네트워크)는 리눅스 입구로만 가서 위의 검사를 지나요.

### 이름 규칙과 DNS

커널은 이름을 몰라요. 그래서 `connect tcp *.github.com:443` 같은 규칙은 주소를 배워서 지켜요.

- 정책을 붙일 때 `/etc/hosts`를 읽어 맞는 이름의 주소를 배워요(`host` = 10.0.2.2).
- 정책 안 프로세스가 받은 UDP 데이터그램이 `dns` 규칙의 서버(주소와 포트가 같아야 해요)에서 온 DNS 답이고, 물은 이름이 규칙에 맞으면 답의 A·AAAA 주소를 그 규칙의 주소로 배워요. 그 프로세스가 직접 물어서 받은 답만 봐요.
- 배운 주소는 그 세션 전체가 같이 써요(정책 하나에 256개까지). `/proc/self/policy`에 `# learned www.example.com=1.2.3.4`처럼 보여요.

```
$ sandbox -d 127.0.0.1:5353 -c 'tcp:*.allowed.test:8081' -- python3 ask.py
before38 errno13                      # 아직 모르는 주소: EACCES
other38 127.0.0.1 errno13             # 규칙에 없는 이름의 답은 배우지 않아요
allowed38 127.0.0.1 connected         # www.allowed.test의 답을 받은 뒤
```

## 서비스는 www-data로

- 새 사용자 `www-data`(uid 33, 로그인 못 함)를 만들었어요.
- `svd`의 설정 줄에 `user=`와 `policy=`를 쓸 수 있어요. svd는 `/bin/sandbox -u 사용자 -f 정책 -- 명령`으로 띄워요.

```
web     user=www-data policy=web /bin/cepoll serve 8080 -1
www     user=www-data policy=www /bin/busybox httpd -f -p 8081 -h /www
```

| 서비스 | 사용자 | 정책 |
|---|---|---|
| web (`cepoll`) | www-data | `exec /bin/cepoll`, `listen tcp 8080`. 파일은 하나도 못 열어요 |
| www (busybox `httpd`) | www-data | `/www`와 `/etc` 몇 개 읽기, `listen tcp 8081`. CGI 실행 못 해요 |
| https (`tlsd`) | www-data | 인증서 폴더(`/disk/etc/ssl` 또는 `/run/ssl`) 읽고 쓰기, `listen tcp 443`, `connect tcp 127.0.0.1:8081` |
| ssh, time | root | 그대로예요. ssh는 로그인한 사람으로 바꿔야 하고, time은 시계를 맞춰야 해요 |

- `https-start`는 root로 인증서 폴더를 만들고(예전에 root가 만든 키도) `www-data`에게 넘긴 뒤 `sandbox -u www-data -f https`로 `tlsd`를 띄워요.

## 덤으로 고친 것

- **`kill`에 권한 검사가 없었어요.** 보통 사용자가 root의 프로세스(서비스 포함)에 아무 시그널이나 보낼 수 있었어요. 이제 리눅스 규칙대로, 보내는 쪽의 진짜·유효 사용자가 받는 쪽의 진짜·저장된 사용자와 같거나 root여야 해요(SIGCONT는 같은 세션이면 돼요). 하나도 못 보내면 `EPERM`이에요.
- **`/proc/<pid>/fd/<n>`을 아무나 열 수 있었어요.** 열면 그 프로세스의 열린 파일을 그대로 나눠 가져서, 보통 사용자가 root가 연 파일을 읽을 수 있었어요. 이제 같은 사용자나 root만 돼요.
- 로그인 인사말(`/etc/motd`)이 아직 "Ferrox 21"이라고 하고 있었어요. "Ferrox 38"로 바꾸고 `sandbox` 줄을 더했어요.
- `uname -r`은 `38.0-ferrox`, 상태 줄은 `Ferrox stage 38`이에요. `man ferrox`에 POLICY 절을 더했어요. `csecure policy`가 정책 안의 메모리·자체 호출 검사를 해요.

## 38단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 정책 읽기, 검사, DNS로 주소 배우기 | `kernel/src/policy.rs` | `sandbox -s`, `cat /proc/policy_status` |
| 정책을 자격에, setuid 끄기 | `kernel/src/vfs.rs`, `kernel/src/linuxfs.rs` | `sandbox -u user -- sudo -n true` |
| 열기·바꾸기·실행 검사 | `kernel/src/linuxfs.rs`, `kernel/src/vfs.rs`, `kernel/src/process.rs` | `sandbox -r / -x / -- sh -c 'echo > /etc/x'` |
| mmap·mprotect 실행 검사 | `kernel/src/linux.rs` | `sandbox -r / -x /bin -x /lib -w /tmp -- csecure policy` |
| 접속·기다리기·DNS | `kernel/src/socket.rs`, `kernel/src/unix.rs` | `sandbox -c tcp:127.0.0.1:8081 -- wget ...` |
| 시그널 권한(같은 사용자, 같은 세션) | `kernel/src/scheduler.rs` | `su user -c 'kill <root의 pid>'` |
| 관리 일 막기 | `kernel/src/linux.rs`, `kernel/src/linuxfs.rs`, `kernel/src/netif.rs` | `sandbox -r / -x / -- hostname x` |
| `/proc/<pid>/policy`, `policy_error`, `/proc/policy_status` | `kernel/src/procfs.rs` | `cat /proc/self/policy` |
| 기록 줄의 `policy`·`sbx`, `deny`·`policy` 줄 | `kernel/src/audit.rs` | `grep deny /proc/audit` |
| `sandbox` 명령 | `c/programs/sandbox.c` | `sandbox -h` |
| svd의 `user=`·`policy=` | `c/programs/svd.c`, `rootfs/etc/services` | `svc`, `ps -o user,args` |
| www-data, 예시 정책, https-start | `rootfs/etc/passwd`·`group`·`shadow`, `rootfs/etc/ferrox/policy/`, `rootfs/sbin/https-start` | `ls /etc/ferrox/policy` |
| 시험 | `tools/run_tests.py` (`stage38_main`), `c/programs/csecure.c` | `python3 tools/run_tests.py` |

## 잰 숫자

QEMU TCG(KVM 없음).

| | 37단계 | 38단계 |
|---|---|---|
| 커널 줄 수(`kernel/src`) | 38,128 | 39,436(`policy.rs` 985줄) |
| 커널 파일(`ferrox-vmlinux`) | 10,703,168바이트 | 11,132,904바이트 |
| initrd | 49,094,657바이트 | 49,180,704바이트(`sandbox` 79,520바이트, 예시 정책, 설명서) |

부팅할 때는 정책을 보는 곳을 지나지 않아요. 37단계와 번갈아 잰 부팅 시간(`tools/boot_time.py`, 5번 평균)은 이 작업 컴퓨터의 흔들림 안이에요. `boot_time.py`로는 38단계가 조금 느리게 나왔지만, 시리얼 줄마다 시각을 찍어 따로 두 번씩 켰을 때는 38단계가 더 빨랐어요.

| | 37단계 | 38단계 |
|---|---|---|
| microvm 커널 시간(`boot_time.py`, 네 차례) | 620.2, 621.3, 608.0, 606.9 ms | 650.1, 651.9, 653.0, 618.9 ms |
| microvm 커널 시간(줄 시각, 두 번) | 630.7, 633.9 ms | 591.9, 580.8 ms |
| microvm 로그인까지(`boot_time.py`) | 0.689, 0.691초 | 0.706, 0.721초 |
| pvh 로그인까지(`boot_time.py`) | 0.948, 0.949초 | 0.945, 0.977초 |
| 메모리 | 193.7 MiB | 193.7 MiB |

정책 안에서 하는 일의 값이에요. microvm(CPU 2개)에서 같은 셸 스크립트를 정책 없이, 그리고 `sandbox -r / -x / -w /tmp -c tcp:127.0.0.1:8080` 안에서 세 번씩 돌렸어요.

| | 정책 없이 | 정책 안에서 |
|---|---|---|
| 파일을 쓰기로 2000번 열기(`: > /tmp/a`) | 0.25, 0.25, 0.23초 | 0.29, 0.31, 0.32초 |
| 프로그램 200번 실행(`/bin/true`) | 2.56, 2.56, 2.62초 | 2.49, 2.86, 2.47초 |
| `wget`으로 8080번에 300번 접속 | 7.77, 7.22, 7.42초 | 7.35, 7.89, 6.82초 |

열기 한 번에 약 0.03 ms가 더 들어요. 정책 안에서는 경로의 링크를 모두 풀어 진짜 경로를 만들어서 그래요. 실행과 접속은 흔들림보다 작아서 차이를 말할 수 없어요. 정책이 없는 프로세스는 검사마다 자기 자격의 `Option` 하나만 봐요.

## 시험

시험 15개를 더해서 395개가 됐어요.

- web·www·https가 www-data로, 저마다 자기 정책(web, www, https) 안에서 돌고, 여전히 답해요. 인사말이 Ferrox 38이에요.
- 허락한 읽기·쓰기는 되고, 밖에 쓰기, `/root` 읽기, root만 읽는 파일로 가는 `/tmp`의 심볼릭 링크와 하드 링크는 막혀요.
- 막은 일이 `deny` 줄로 남고(정책 이름, 세션 번호), 붙인 일이 `policy` 줄로 남아요. 세션의 모든 줄에 `sbx`가 있어요.
- exec 규칙 안의 프로그램만 돌고, `/tmp`에 만든 busybox 링크는 막히고, argv[0]로 다른 busybox 명령을 고를 수 없어요.
- 정책 안의 root는 `mount`, 호스트 이름, 시계, `poweroff`를 못 해요.
- 정책 안의 user는 `sudo`·`su`로 root가 될 수 없어요(setuid 꺼짐).
- 세션 밖 프로세스에 시그널을 못 보내고 `/proc/<pid>/fd`도 못 열어요. 보통 사용자도 root의 프로세스에 그 둘을 못 해요(덤으로 고친 것).
- `connect`·`listen` 규칙: 허락한 포트는 되고, 다른 포트, 범위 밖 listen, ping은 막혀요.
- 이름 규칙(`*.allowed.test`)은 믿는 DNS 서버가 그 이름에 답한 뒤에야 열려요. 다른 이름의 답으로는 배우지 않아요.
- `/etc/hosts`의 이름(`host`)은 정책을 붙일 때 배워요(호스트 컴퓨터의 시험 서버에 접속).
- `csecure policy` 7개: 익명 실행 메모리, JIT(쓴 뒤 실행으로), `/tmp` 복사본을 `PROT_EXEC`로 올리기가 막히고, exec 규칙 안 파일은 되고, 자체 호출은 getpid만 되고 디스크 지우기·목록은 막혀요. 동적 로더로 `/tmp`의 프로그램을 돌리는 길도 막혀요.
- 정책은 쌓이고 좁아지기만 해요. 넓은 정책을 써도 한 겹 더해질 뿐이고, 남의 정책 파일에는 쓸 수 없어요.
- `sandbox -t`가 정책을 확인하고, 틀린 곳은 파일 이름과 줄로 알려 주고, 커널은 틀린 정책 전체를 받지 않아요.
- 예시 `agent` 정책 안에서 git과 Python이 돌고, `/tmp`에 쓰고, `/etc`에는 못 써요.

## 테스트 결과

| 실행 | 결과 |
|---|---|
| BIOS, 4 CPU | 353/354 → 고친 뒤 통과(실패 1개는 `/etc/passwd` 줄 수 기대값이 4였는데 `www-data`가 늘어 5줄이 된 것. 기대값을 고쳤어요) |
| UEFI, 4 CPU | 354/354 |
| PVH, 4 CPU | 345/345(화면 확인 9개는 PVH에서 건너뜀) |
| BIOS, 1 CPU | 354/354 |
| UEFI, 1 CPU | 354/354 |

전체 테스트는 395개(37단계 380개 + 15개)이고, 한 번 돌 때 354개를 해요. 시계·부팅 시간 쪽의 가끔 실패하던 테스트도 이번에는 모두 통과했어요.

## 아직 안 되는 것

- 경로로 지켜요. root가 정책 밖에서 `mount --bind`로 같은 파일을 다른 경로에 보이게 하면, 정책은 그 경로대로 봐요(정책 안에서는 `mount`를 못 해요).
- `stat`, `access`, `readlink`, `chdir`은 막지 않아요(리눅스 Landlock도 그래요). 그래서 읽을 수 없는 곳에 무엇이 있는지는 알 수 있어요.
- 붙이기 전에 열어 둔 파일 번호와 AF_UNIX로 건네받은 파일 번호는 그대로 써요.
- `/proc/self/policy`에 쓰는 한 번의 `write`가 정책 하나(한 겹)예요. `printf`처럼 여러 번 나눠 쓰면 겹이 여러 개 생겨요. `sandbox`나 `cat 파일 > /proc/self/policy`(16 KiB까지)를 쓰세요.
- 이름 규칙은 그 세션이 UDP로 물어 받은 답에서만 배워요. TCP DNS, DNS over HTTPS는 보지 않고, 배운 주소는 TTL이 지나도 지우지 않아요. 다른 이름이 같은 주소를 쓰면(CDN) 그 주소로 가는 것은 모두 허락돼요.
- 정책 안에서는 실행할 메모리를 새로 만들 수 없어서 JIT를 쓰는 프로그램(Node.js, Java)은 돌지 않아요. Python ctypes의 콜백도 안 될 수 있어요.
- 예전 Rust 프로그램(`pkg`, `fsh`, `http`, `mem` 등 우리 OS 자체 호출을 쓰는 것)은 정책 안에서 거의 돌지 않아요.
- exec 규칙은 프로그램만 막아요. 허락한 해석기(`python3`, `sh`)로 읽을 수 있는 스크립트를 돌리는 것은 돼요.
- 스레드가 여럿인 프로세스는 정책을 붙일 수 없어요(`EBUSY`). 스레드를 만들기 전에 붙여요.
- 로그인할 때 사용자마다 정책을 저절로 붙이지는 않아요. 셸을 `sandbox`로 감싸요.
- 정책마다 CPU·메모리 한도는 없어요(33단계 `ulimit`을 따로 써요).
