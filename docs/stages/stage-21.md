[← 단계 목록](README.md) · [20단계 →](stage-20.md)

# 21단계: ssh, scp, sftp, HTTPS, curl

20단계까지 Ferrox에는 QEMU 화면에서만 로그인할 수 있었어요. 21단계의 목표는 **내 PC의 터미널에서 Ferrox에 들어가는 것**이에요. 리눅스 서버를 쓸 때처럼 `ssh`로 들어가 bash를 쓰고, `scp`나 `sftp`로 파일을 옮기고, 웹 서버를 `https`로 열어요. 윈도우 10과 11에 들어 있는 OpenSSH 클라이언트로도 그대로 돼요.

이번에도 프로그램은 고치지 않았어요. **dropbear 2026.95**(ssh 서버와 클라이언트), **OpenSSH 10.2p1의 sftp-server**, **mbedTLS 3.6.7**, **curl 8.23.0**을 musl로 정적 링크해서 넣었어요. ssh는 20단계에서 만든 가상 터미널(pty), 로그인, `/etc/shadow` 위에 올라가요. 그래서 ssh가 된다는 것은 그 밑의 것들도 진짜라는 뜻이에요. 커널에는 이 프로그램들이 기대던 것 세 가지(큰 파일 한 번에 쓰기, `execveat`, `..`가 들어간 경로)를 채웠어요.

```
PC$ ssh -p 5522 user@127.0.0.1
user@127.0.0.1's password:
user@ferrox:~$ uname -r; tty
21.0-ferrox
/dev/pts/0
user@ferrox:~$ sudo id
[sudo] password for user:
uid=0(root) gid=0(root) groups=0(root),10(wheel)
user@ferrox:~$ exit

PC$ scp -P 5522 photo.jpg user@127.0.0.1:
PC$ ssh -p 5522 user@127.0.0.1 cat /etc/ssl/ferrox.crt > ferrox.crt
PC$ curl --cacert ferrox.crt https://127.0.0.1:5543/
<!DOCTYPE html>
```

## 진행 상황

| 할 것 | 상태 |
|---|---|
| dropbear(ssh 서버) 옮기기, 서비스로 띄우기, 호스트 키를 처음 켤 때 만들어 `/disk`에 두기 | 끝 |
| PC에서 들어오기: QEMU가 `127.0.0.1:5522`를 OS의 22번으로 | 끝 |
| 비밀번호 로그인, 공개 키 로그인(`~/.ssh`를 `/disk`에 남기기) | 끝 |
| ssh 안의 가상 터미널: 창 크기, Ctrl+C, nano, sudo | 끝 |
| scp(옛 방식과 SFTP), sftp (OpenSSH sftp-server) | 끝 |
| 포트 전달(`ssh -L`), Ferrox 안의 ssh 클라이언트(`ssh`, `scp`, `dropbearkey`) | 끝 |
| TLS 라이브러리(mbedTLS), curl, 모질라 루트 인증서 묶음 | 끝 |
| HTTPS 서버(`tlsd`): 443번, PC에서 `https://127.0.0.1:5543/` | 끝 |
| 자동 테스트, 윈도우 zip | 끝 |

## 21단계에서 한 것

- **ssh 서버** (`c/ports/`, `rootfs/sbin/sshd-start`, `rootfs/etc/services`): dropbear 하나가 서버(`dropbear`), 클라이언트(`ssh` = `dbclient`), `scp`, 키 만들기(`dropbearkey`, `dropbearconvert`)를 다 해요(`/usr/sbin/dropbearmulti`와 링크들). 서비스 관리자 `svd`가 부팅 때 `sshd-start`를 띄우고, 그 스크립트가 처음 켤 때만 **ed25519와 ECDSA 호스트 키**를 `/disk/etc/dropbear`(0700)에 만들어요. `/etc/dropbear`는 거기를 가리키는 링크라서 다시 켜도 키가 같고, PC의 ssh가 "호스트 키가 바뀌었다"고 경고하지 않아요. 키의 지문은 `/var/log/ssh.log`(`svc log ssh`)에 나와요. 로그인과 틀린 비밀번호도 거기 남아요.
- **로그인**: 비밀번호는 20단계의 `/etc/shadow`(SHA-512)로 확인해요. `user`/`user`, `root`/`ferrox`. 공개 키 로그인은 `~/.ssh/authorized_keys`예요. `/root`와 `/home`은 램디스크라서, `sshd-start`가 root와 user의 `~/.ssh`를 `/disk/ssh/이름`을 가리키는 링크로 만들어요(0700, 그 사람 것). 그래서 넣어 둔 공개 키가 다시 켜도 남아요. `ssh user@... 명령`처럼 명령 하나만 보낼 때는 로그인 셸이 아니라서 `/etc/profile`을 읽지 않아요. 그래서 dropbear의 기본 PATH 끝에 `/disk/bin`을 붙여서, `pkg`로 깐 프로그램도 바로 찾게 했어요.
- **PC에서 들어오기** (`src/main.rs`): QEMU의 hostfwd에 `127.0.0.1:5522 → 22`와 `127.0.0.1:5543 → 443`을 더했어요. `ssh -p 5522 user@127.0.0.1`, `scp -P 5522 ...`, `sftp -P 5522 ...`.
- **SFTP** (`c/ports/`): 요즘 `scp`(OpenSSH 9.0부터, 윈도우의 scp도)와 WinSCP는 파일을 SFTP로 옮겨요. dropbear에는 SFTP 서버가 없어서 OpenSSH의 `sftp-server`만 OpenSSL 없이 빌드해서 `/usr/libexec/sftp-server`에 넣었어요. 옛 방식 `scp -O`도 돼요.
- **TLS** (`c/ports/`): mbedTLS 3.6.7(TLS 1.2와 1.3)을 라이브러리로 만들고, 그것으로 **curl 8.23.0**(https, http, ftp(s), ws(s))을 만들었어요. 믿을 인증서는 `/etc/ssl/certs/ca-certificates.crt`예요. 이 파일은 빌드하는 컴퓨터의 인증서를 복사하지 않고, 우분투 `ca-certificates` 원본에 들어 있는 **모질라의 `certdata.txt`에서 직접** 112개를 뽑아 만들어요(`build.sh certs`).
- **HTTPS 서버 `tlsd`** (`c/ports/src/tlsd.c`, 새로 씀, `rootfs/sbin/https-start`): mbedTLS로 쓴 작은 앞단 서버예요. 443번에서 TLS를 풀고, 안의 HTTP는 그대로 127.0.0.1:8081(busybox httpd, `www` 서비스)로 넘겨요. 연결마다 fork해요. 처음 켤 때 ECDSA P-256 키와 **자체 서명 인증서**(이름 `localhost`, `ferrox`, `127.0.0.1`, 2045년까지)를 만들어 `/disk/etc/ssl`에 둬요(키는 0600). 인증서는 `/etc/ssl/ferrox.crt`로도 보여요. 이 파일을 PC로 가져가서 믿게 하면 경고 없이 확인하며 접속해요.
- **커널: 큰 파일 한 번에 읽고 쓰기** (`kernel/src/linux.rs`): 일반 파일의 `read`/`write`/`pread`/`pwrite`가 한 번에 64 KiB까지만 하고 짧게 돌아왔어요. 리눅스는 일반 파일이면 다 해 줘서, sftp-server가 "아무것도 안 썼다"며 실패했어요. 이제 64 KiB씩 나눠서 끝까지 해요.
- **커널: `execveat`** (시스템 호출 322): dropbear는 연결마다 자기 자신을 `fexecve`(= `execveat`에 `AT_EMPTY_PATH`)로 다시 실행해요. 없어서 `ENOSYS`였어요. `execve`와 같은 코드를 쓰게 나눴어요.
- **커널: `..`가 들어간 경로** (`kernel/src/linuxfs.rs`): 지금까지는 `a/b/..`를 글자로만 줄였어요. `b`가 심볼릭 링크면 리눅스와 결과가 달라서, `ls -la ~/.ssh/`에서 `.`이 링크로, `..`이 `/root`로 보였어요. 이제 마지막 `..` 앞까지는 링크를 따라가서 풀어요.
- **Ferrox 안의 ssh 클라이언트**: `dropbearkey -t ed25519 -f ~/.ssh/id_dropbear`로 키를 만들고, `ssh -y user@127.0.0.1`, `scp`가 돼요(자기 자신이나 다른 서버로).
- `uname -r`은 `21.0-ferrox`, 상태 줄은 `Ferrox stage 21`, `man ferrox`에 ssh와 https가 들어갔어요.

## 21단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| dropbear, sftp-server, curl, tlsd, 인증서 묶음 | `c/ports/` (bin/, man/, src/tlsd.c, build.sh, README.md) | `ssh -V`, `curl -V` |
| 이미지에 넣기, 링크 | `build.rs` | `ls -l /usr/bin/ssh` |
| ssh와 https 서비스 | `rootfs/etc/services`, `rootfs/sbin/sshd-start`, `rootfs/sbin/https-start` | `svc` |
| hostfwd 5522, 5543 | `src/main.rs` | PC에서 `ssh -p 5522 user@127.0.0.1` |
| 큰 파일 읽기·쓰기, `execveat` | `kernel/src/linux.rs` | sftp로 3 MiB 올리기 |
| `..`가 들어간 경로 | `kernel/src/linuxfs.rs` | `ls -la ~/.ssh/` |
| 버전 21 | `kernel/src/console.rs`, `kernel/src/procfs.rs`, `kernel/src/main.rs`, `rootfs/etc/motd`, `rootfs/etc/issue` | `uname -r` |
| 설명 | `rootfs/README.txt`, `rootfs/usr/share/man/man7/ferrox.7` | `man ferrox` |
| 시험: ssh 26개, TLS 14개 | `tools/run_tests.py` | |

## 21단계 돌려 보기

```
cargo run                                        # Ferrox를 켜 두고, PC의 다른 터미널에서:
ssh -p 5522 user@127.0.0.1                       # 비밀번호 user. 처음에는 호스트 키 지문을 물어요(yes)
ssh -p 5522 root@127.0.0.1                       # 비밀번호 ferrox
scp -P 5522 내파일.txt user@127.0.0.1:           # 올리기 (/home/user에)
scp -P 5522 user@127.0.0.1:/etc/motd .           # 내려받기
sftp -P 5522 user@127.0.0.1                      # 대화형 파일 옮기기
ssh-copy-id -p 5522 user@127.0.0.1               # 공개 키 넣기(다음부터 비밀번호 없이)
ssh -p 5522 -L 8080:127.0.0.1:8080 user@127.0.0.1   # 포트 전달
```

호스트 키 지문은 Ferrox 안에서 `svc log ssh`로 볼 수 있어요. PC의 ssh가 처음에 보여 주는 지문과 같은지 견줘 보면 돼요.

HTTPS:

```
ssh -p 5522 user@127.0.0.1 cat /etc/ssl/ferrox.crt > ferrox.crt
curl --cacert ferrox.crt https://127.0.0.1:5543/    # 인증서를 확인하며 접속
# 브라우저로 https://127.0.0.1:5543/ 을 열면 자체 서명이라 처음에 경고가 나와요
```

Ferrox 안에서:

```
curl --cacert /etc/ssl/ferrox.crt https://localhost/
dropbearkey -t ed25519 -f ~/.ssh/id_dropbear
ssh -i ~/.ssh/id_dropbear user@다른서버
```

## 자동 테스트 (239개)

```
python3 tools/run_tests.py bios
python3 tools/run_tests.py uefi
MYOS_SMP=1 python3 tools/run_tests.py bios
MYOS_SMP=1 python3 tools/run_tests.py uefi
```

21단계 시험은 **이 컴퓨터의 OpenSSH 클라이언트(`ssh`, `scp`, `sftp`)와 파이썬 `ssl`**로 PC 쪽에서 Ferrox에 들어가요. 시험용 키와 known_hosts는 `target/test-ssh`에 새로 만들어서 내 `~/.ssh`는 건드리지 않아요. 비밀번호는 sshpass 없이 파이썬 `pty`로 진짜 터미널처럼 쳐요. ssh가 없는 컴퓨터에서는 21단계 시험을 건너뛰어요.

- **ssh (26개)**: 서비스가 22번에서 듣는지, 호스트 키 두 개가 `/disk`에 0600으로 생기는지, user와 root의 비밀번호 로그인, 가상 터미널(`/dev/pts/N`, 24×80, 창을 40×120으로 바꾸면 OS에 닿는지), Ctrl+C, nano로 저장, ssh 안에서 sudo, `exit`의 종료 코드, 틀린 비밀번호 거절, `~/.ssh`가 `/disk/ssh`로 이어졌는지, 공개 키 로그인(user와 root), 명령 하나만 보낼 때도 pkg가 깐 `/disk/bin`의 프로그램을 찾는지, 표준 출력·오류·종료 코드(7), 표준 입력 2000줄과 바이트 그대로, 3 MiB를 옛 scp와 SFTP scp로 올리고 내려받기(SHA-256), sftp의 mkdir·put·ls·rename·rm·rmdir, `ssh -L` 포트 전달, Ferrox 안의 `dropbearkey`·`ssh`·`scp`, 기록 파일, 그리고 다시 켠 뒤 호스트 키가 같아서(`StrictHostKeyChecking=yes`) 바로 들어가고 공개 키도 남아 있는지.
- **TLS (14개)**: `https` 서비스가 돌고 키(0600)와 인증서가 `/disk`에 있는지, 기록의 지문이 ssh로 가져온 인증서와 같은지, PC의 파이썬이 그 인증서로 확인하며 `127.0.0.1`과 `localhost`로 접속해서 www와 같은 페이지를 받는지, 믿지 않으면 거절하는지, 3 MiB 파일이 https로 그대로 오는지, Ferrox의 curl이 자기 https를 확인하는지와 모르는 인증서를 거절하는지(종료 코드 60), 모질라 묶음, PC에 띄운 https 서버(시험용 CA가 서명, 이름 `host`와 `10.0.2.2`)에 Ferrox의 curl이 그 CA로 접속하는지, 기본 묶음으로는 거절하는지, 틀린 이름은 거절하는지, 그리고 다시 켠 뒤 인증서가 같은지.

결과: BIOS와 UEFI, CPU 4개와 1개, 네 가지 모두 **239/239** 통과했어요(20단계의 199개 + ssh 26개 + TLS 14개). 탭 장치를 쓰는 virtio-net 시험까지 돌리려고 root로 돌렸어요.

시험 밖에서 `ssh-copy-id`로 root에 공개 키를 넣는 것과, 윈도우 설명서에 적은 `type ... | ssh ... "mkdir -p .ssh; cat >> .ssh/authorized_keys"` 방식(여기서는 `cat`으로)으로 user에 넣는 것도 직접 해 보고, 그 키로 비밀번호 없이 들어가는 것까지 확인했어요.

## 지금의 한계 (21단계)

- **인증서는 자체 서명이에요.** 브라우저는 처음에 경고해요. 진짜 도메인과 Let's Encrypt 같은 인증서는 Ferrox가 인터넷에 직접 이어진 서버가 돼야 해요.
- **HTTPS는 앞단 서버 방식이에요.** `tlsd`가 TLS를 풀어서 busybox httpd에 넘겨요. HTTP/2, 세션 재사용은 없어요.
- **eventfd가 없어요.** curl은 대신 파이프를 쓰게 빌드했어요. 다른 프로그램을 옮길 때 필요하면 넣을 거예요.
- **ssh 로그인 기록(`who`, `last`)이 없어요.** utmp/wtmp를 껐어요. 로그인은 `/var/log/ssh.log`에 남아요.
- **서비스는 모두 root로 돌아요.** dropbear는 원래 root가 필요하지만, tlsd와 httpd는 나중에 따로 된 사용자로 돌리면 좋아요.
- **`/root`와 `/home`은 여전히 램디스크예요.** `~/.ssh`만 `/disk`에 남겨요.
- **기본 비밀번호(`user`, `ferrox`)는 모두에게 공개된 값이에요.** QEMU의 포트 전달은 PC의 `127.0.0.1`에만 열려서 다른 컴퓨터에서는 못 들어오지만, 그래도 `passwd`로 바꾸고 공개 키를 쓰는 게 좋아요(바꾼 비밀번호는 다시 켜면 처음으로 돌아가요).
- **동적 링크가 없어요.** 넣은 프로그램은 모두 정적 링크예요.
- **QEMU에서만 시험했어요.**

## 다음에 해 볼 만한 것

- **서비스마다 다른 UID, 시리얼 콘솔 로그인, 터미널 여러 개**, 비밀번호와 `/home`을 `/disk`에 남기기.
- **한글 글꼴**, **동적 링크(ld.so)**, **git·Python 옮기기**. 자세한 순서는 [docs/ROADMAP.md](../ROADMAP.md)에 있어요.

---

[← 단계 목록](README.md) · [20단계 →](stage-20.md)
