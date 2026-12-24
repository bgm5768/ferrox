# ports: bash, nano, man, sudo (20단계), ssh, sftp, curl, TLS (21단계), git, Python (27단계), GNU coreutils (28단계), strace (48단계)

리눅스에서 쓰는 프로그램들을 **고치지 않고** musl로 정적 링크한 파일이에요(`bin/`). Python만 musl 동적 링크예요(26단계).
OS 이미지를 만들 때 `build.rs`가 이 파일들을 넣어요.

| 파일 | OS 안의 이름 | 프로그램 | 크기 |
|---|---|---|---|
| `bin/bash` | `/bin/bash` (root와 user의 로그인 셸) | GNU Bash 5.3 | 1.1 MB |
| `bin/nano` | `/usr/bin/nano` | GNU nano 9.3 (ncurses 6.5를 안에 넣음) | 0.7 MB |
| `bin/mandoc` | `/usr/bin/mandoc`, `man`, `apropos`, `whatis`, `makewhatis` | mandoc 1.14.6 (zlib 1.3.1을 안에 넣음) | 0.6 MB |
| `bin/sudo` | `/usr/bin/sudo` (setuid root, 4755) | sudo 1.9.17p2 (PAM 없이, sudoers 플러그인을 안에 넣음) | 0.9 MB |
| `bin/visudo` | `/usr/sbin/visudo` | sudo 1.9.17p2 | 0.4 MB |
| `bin/dropbearmulti` | `/usr/sbin/dropbear`, `/usr/bin/ssh`(= `dbclient`), `scp`, `dropbearkey`, `dropbearconvert` | dropbear 2026.95 (21단계, zlib을 안에 넣음) | 0.5 MB |
| `bin/sftp-server` | `/usr/libexec/sftp-server` | OpenSSH 10.2p1의 sftp-server만 (21단계, OpenSSL 없이) | 0.2 MB |
| `bin/curl` | `/usr/bin/curl` | curl 8.23.0 (21단계). 45단계부터 `lib/libcurl.so.4`(OpenSSL)를 써요 | 0.2 MB |
| `bin/tlsd` | `/usr/sbin/tlsd` | Ferrox의 HTTPS 앞단 서버(`src/tlsd.c`, 이 저장소에서 새로 씀) + mbedTLS 3.6.7 (21단계) | 0.7 MB |
| `bin/ca-certificates.crt` | `/etc/ssl/certs/ca-certificates.crt` | 모질라 루트 인증서 112개 (우분투 ca-certificates 20261130의 certdata.txt를 변환) | 0.2 MB |
| `bin/git` | `/usr/bin/git`, `git-upload-pack`, `git-receive-pack`, `git-upload-archive`, `git-remote-http(s)` | git 2.43.0 (27단계). 45단계부터 https 도우미와 합쳐서, 그 이름으로 불리면 `lib/git-remote-curl.so`를 불러요 | 2.9 MB |
| `bin/python3` | `/usr/bin/python3`, `python`, `python3.12` | CPython 3.12.3 (27단계, 확장 모듈 86개를 안에 넣음, libffi 3.4.6·SQLite 3.45.1·zlib 포함). 45단계부터 OpenSSL은 `lib/`의 것을 써요 | 10.4 MB |
| `bin/coreutils` | `/usr/bin/coreutils`, 그리고 `ls`, `cp`, `sort`, `date`, `df`, `stat`, `timeout` 등 98개 이름의 심볼릭 링크 | GNU coreutils 9.7 (28단계, 프로그램 하나에 모두) | 1.4 MB |
| `bin/python312.zip` | `/usr/lib/python312.zip` | CPython 3.12.3 표준 라이브러리 511개 모듈(.pyc, `src/pyzip.py`로 묶음. venv와 ensurepip는 (46단계) `rootfs/usr/lib/python3.12/`에 진짜 파일로 있어요. venv는 CPython 것 그대로, 보안 수정 gh-124651 포함) | 4.2 MB |
| `bin/openssl` | `/usr/bin/openssl` | OpenSSL 3.5.5의 `openssl` 명령 (31단계). 45단계부터 `lib/`의 libssl·libcrypto를 써요 | 1.0 MB |
| `bin/lib/libcrypto.so.3`, `libssl.so.3` | `/usr/lib/` (핵심판은 `libs` 패키지로 `/disk/lib/`) | (45단계) OpenSSL 3.5.5. python3, openssl, curl, git이 한 벌을 나눠 써요 | 5.7 MB, 1.0 MB |
| `bin/lib/libcurl.so.4`, `libz.so.1` | 같은 곳 | (45단계) libcurl 8.23.0(OpenSSL로), zlib 1.3.1 | 0.7 MB, 0.1 MB |
| `bin/lib/git-remote-curl.so` | `/usr/lib/` (핵심판은 `git` 패키지로 `/disk/lib/`) | (45단계) git의 https 도우미(remote-curl.c, http.c). git이 https 주소를 볼 때만 불러요 | 0.1 MB |
| `bin/strace` | `/bin/strace` (시험 이미지에만. 다른 판에서는 `pkg install strace`) | strace 6.8 (48단계, 함께 든 커널 헤더로 빌드) | 1.3 MB |

`man/`에는 각 프로그램이 함께 내는 설명서 원본(`bash.1`, `nano.1`, `man.1`, `sudo.8`, `sudoers.5`, `visudo.8` ...)이 있어요.
`build.rs`가 `/usr/share/man/manN/`에 넣고, 빌드하는 컴퓨터에서 `makewhatis`를 돌려 `mandoc.db`(apropos 목록)도 만들어요.

## 만든 방법

```
sh c/ports/build.sh          # 모두
sh c/ports/build.sh sudo     # 하나만
```

musl-gcc, make, xz, wget(또는 curl), 리눅스 커널 헤더가 필요해요. Python의 SQLite를 합치려면 tclsh도 필요해요. 소스는 아래 표의 주소에서 받아 SHA-256을 확인해요.
설정에서 고른 것:

- **bash**: `--enable-static-link --without-bash-malloc` (musl의 malloc을 써요), 번역 없음.
- **nano**: ncurses를 정적으로(`--with-fallbacks=linux,vt100,xterm,...`라서 `/usr/share/terminfo` 없이도 화면을 그려요).
- **mandoc**: `HAVE_LESS_T=0`(busybox `less`에 `-T`가 없어요). `/etc/profile`이 `MANPAGER='less -R'`로 정해요.
- **sudo**: `--without-pam --enable-static-sudoers --disable-shared`. 비밀번호는 `/etc/shadow`를 직접 봐요. libtool이 `-static`을 빼 버려서 `make LDFLAGS=-all-static`으로 링크해요.
- **dropbear**: `MULTI=1 STATIC=1`로 프로그램 다섯 개를 파일 하나에. `localoptions.h`로 명령 경로, `sftp-server` 위치, `ssh` 클라이언트 이름만 바꿨어요. 기록 파일(utmp, wtmp, lastlog)은 꺼요.
- **sftp-server**: OpenSSH를 `--without-openssl`로 설정하고 `make sftp-server`만 해요. 요즘 `scp`(OpenSSH 9.0부터), WinSCP, 윈도우의 `scp`가 SFTP로 파일을 옮겨서 필요해요.
- **mbedTLS**: `make -C library`로 라이브러리 세 개(`libmbedtls.a`, `libmbedx509.a`, `libmbedcrypto.a`)만. 설정은 기본값(TLS 1.2와 1.3).
- **같이 쓰는 라이브러리(45단계, `build.sh shared`)**: 위에서 만든 OpenSSL `.a`를 `.so`로 묶고(`-Bsymbolic`, 켤 때 찾는 이름이 적어요), curl을 OpenSSL로 다시 만들어 `libcurl.so`로 묶고, python3·openssl·curl·git을 그걸 쓰게 다시 링크해요. 새로 받는 소스는 없어요. 실행 파일과 라이브러리의 RUNPATH는 `$ORIGIN/../lib`(라이브러리는 `$ORIGIN`)라서 `/usr/bin` → `/usr/lib`, `/disk/bin` → `/disk/lib`를 찾아요. git은 `git.o`와 `remote-curl.o`의 `cmd_main` 이름을 바꾸고 `src/git-multicall.c`로 골라요. https 쪽(`remote-curl.c`, `http.c`, `http-walker.c`)은 `-fPIC`로 다시 컴파일해 `git-remote-curl.so`로 따로 두고 그때만 `dlopen`해요. 그래서 `git status` 같은 명령은 libcurl·OpenSSL을 올리지 않아요. tlsd는 아직 mbedTLS예요.
- **curl**: mbedTLS와 zlib으로, http(s), ftp(s), ws(s), file만 켜요. Ferrox에 아직 eventfd가 없어서 `ac_cv_func_eventfd=no`로 파이프를 쓰게 해요. 믿는 인증서는 `/etc/ssl/certs/ca-certificates.crt`.
- **ca-certificates.crt**: 이 컴퓨터의 인증서 목록은 쓰지 않아요. 우분투 `ca-certificates` 원본의 `mozilla/certdata.txt`를 함께 들어 있는 `certdata2pem.py`로 바꿔서(`blacklist.txt`도 따라요) 하나로 이어 붙여요.
- **tlsd**: `src/tlsd.c` 하나. 처음 켤 때 ECDSA P-256 키와 자체 서명 인증서(10년+, 이름 localhost, ferrox, 127.0.0.1)를 만들고, 연결마다 fork해서 TLS를 풀어 127.0.0.1:8081로 넘겨요.
- **git**: `NO_OPENSSL NO_CURL NO_EXPAT NO_PERL NO_PYTHON NO_TCLTK NO_GETTEXT NO_ICONV`. 그래서 `git clone https://...`은 아직 못 하고, 로컬 저장소와 `file://`, ssh(dropbear)로 옮겨요. SHA-1은 git 안의 것을 써요. `NO_REGEX=NeedsStartEnd`로 git 안의 정규식을 써요(musl에 `REG_STARTEND`가 없어요).
- **Python**: `--disable-shared --without-ensurepip`, `Modules/Setup.stdlib`의 `*shared*`를 `*static*`으로 바꿔 확장 모듈을 모두 `python3` 안에 넣어요. 그래도 실행 파일은 musl 동적 링크예요. ctypes가 `dlopen(NULL)`로 자기 안의 함수를 찾기 때문이에요. libffi(ctypes)와 SQLite(sqlite3)는 정적 라이브러리로 먼저 만들어요. 빠진 것: ssl·hashlib의 OpenSSL 부분(md5, sha1, sha2, sha3, blake2는 있어요), readline, lzma, bz2, curses, tkinter, uuid. 표준 라이브러리는 `.py`를 `.pyc`로 컴파일해서 zip 하나로 묶어요(시험·IDLE·tkinter 빼고). 소스와 견주지 않는 `.pyc`라 zip 안에 `.py`가 없어도 돼요. musl-gcc가 우분투의 multiarch 이름을 알려 주면 configure가 멈춰서, 그 질문에만 빈 답을 주는 작은 셸 스크립트를 CC로 써요.

- **GNU coreutils**: `--enable-single-binary=symlinks`로 명령 전부를 프로그램 하나에 넣어요. 프로그램은 자기가 불린 이름(`argv[0]`)을 보고 그 명령이 돼요. `--without-selinux --disable-acl --disable-xattr --without-openssl --without-libgmp --disable-nls`. `stdbuf`(공유 라이브러리를 끼워 넣는 방식이라 정적으로 못 써요), `kill`, `uptime`, `hostname`은 빼요(BusyBox 것을 써요). SELinux 명령(`chcon`, `runcon`)과 로그인 기록을 읽는 `who`, `users`, `pinky`도 `build.rs`가 링크를 만들지 않아요. root로 빌드하면 configure가 멈춰서 `FORCE_UNSAFE_CONFIGURE=1`을 줘요.
- **strace**: `--enable-bundled=yes`로 소스에 함께 든 커널 헤더를 쓰고, `--enable-mpers=no`(32비트 프로그램 해석), libunwind·libdw(스택 추적), SELinux는 빼요. 쓰지 않는 함수는 링크할 때 덜어 내요(`--gc-sections`). 전체판·핵심판 크기를 늘리지 않으려고 `ports/strace` 패키지와 시험 이미지에만 넣어요.

## 라이선스와 소스

이 파일들을 남에게 나눠 줄 때는 각 라이선스를 따라야 해요. GPL 프로그램은 소스를 얻을 수 있는 곳도 함께 알려 줘야 해요.

| 프로그램 | 라이선스 | 소스 (SHA-256) |
|---|---|---|
| GNU Bash 5.3 | GPL 버전 3 이상 | http://archive.ubuntu.com/ubuntu/pool/main/b/bash/bash_5.3.orig.tar.xz (`a70de6bb41f5e192534a5a1836b1d7fad9a8d4818a6e1506d70f38441552c17a`) |
| GNU nano 9.3 | GPL 버전 3 이상 | http://archive.ubuntu.com/ubuntu/pool/main/n/nano/nano_9.3.orig.tar.xz (`a9affc52c9596ee0682bcdd4ceb3c0b235eb221d83d733dfd9b0dff45897cb0d`) |
| ncurses 6.5 (nano 안에) | MIT/X11 | http://archive.ubuntu.com/ubuntu/pool/main/n/ncurses/ncurses_6.5+20250216.orig.tar.gz (`b37baafa436e7133bb12a185cb8f60e1599b1947e9f0181c76f3190acf28b6eb`) |
| mandoc 1.14.6 | ISC (일부 BSD) | http://archive.ubuntu.com/ubuntu/pool/universe/m/mdocml/mdocml_1.14.6.orig.tar.gz (`8bf0d570f01e70a6e124884088870cbed7537f36328d512909eb10cd53179d9c`) |
| zlib 1.3.1 (mandoc 안에) | zlib | https://github.com/madler/zlib/releases/download/v1.3.1/zlib-1.3.1.tar.gz (`9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23`) |
| sudo 1.9.17p2 | ISC (일부 BSD, zlib) | http://archive.ubuntu.com/ubuntu/pool/main/s/sudo/sudo_1.9.17p2.orig.tar.gz (`4a38a1ab3adb1199257edc2a7c4a2bd714665eb605b04368843b06dada2cfcfb`) |
| dropbear 2026.95 | MIT 형식 (안의 libtomcrypt, libtommath는 공개 도메인 또는 WTFPL 중 고르기, 자세히는 `LICENSE`) | http://archive.ubuntu.com/ubuntu/pool/universe/d/dropbear/dropbear_2026.95.orig.tar.bz2 (`931b8ed5e8f5493951af656bf0e52164e7cc49a073f8942fabb580472680ad36`) |
| OpenSSH 10.2p1 (sftp-server) | BSD | http://archive.ubuntu.com/ubuntu/pool/main/o/openssh/openssh_10.2p1.orig.tar.gz (`ccc42c0419937959263fa1dbd16dafc18c56b984c03562d2937ce56a60f798b2`) |
| mbedTLS 3.6.7 (curl, tlsd 안에) | Apache-2.0 또는 GPL 버전 2 이상 중 고르기 | http://archive.ubuntu.com/ubuntu/pool/universe/m/mbedtls/mbedtls_3.6.7.orig.tar.bz2 (`a7e8bcbec0e6f761b4af24f25677626b35f762f68eef79c08677a363212d11f6`) |
| curl 8.23.0 | curl (MIT 형식) | http://archive.ubuntu.com/ubuntu/pool/main/c/curl/curl_8.23.0.orig.tar.gz (`e3de77cfa6367083c776a26647fc9f633b538c06c3baa73d931a252ac8f72b49`) |
| 모질라 루트 인증서 (ca-certificates 20261130) | MPL 2.0 (인증서 목록), 변환 스크립트는 GPL 버전 2 이상 | http://archive.ubuntu.com/ubuntu/pool/main/c/ca-certificates/ca-certificates_20261130ubuntu1.tar.xz (`f849481d40175768f7bd0afc49c8e2af9850987d3617f255d06811e2abcfa7b1`) |
| tlsd | MIT (Ferrox와 같아요) | `src/tlsd.c` |
| git 2.43.0 | GPL 버전 2 | http://archive.ubuntu.com/ubuntu/pool/main/g/git/git_2.43.0.orig.tar.xz (`5446603e73d911781d259e565750dcd277a42836c8e392cac91cf137aa9b76ec`) |
| CPython 3.12.3 | PSF License 버전 2 (자세히는 소스의 `LICENSE`) | http://archive.ubuntu.com/ubuntu/pool/main/p/python3.12/python3.12_3.12.3.orig.tar.xz (`56bfef1fdfc1221ce6720e43a661e3eb41785dd914ce99698d8c7896af4bdaa1`) |
| libffi 3.4.6 (Python 안에) | MIT | https://github.com/libffi/libffi/releases/download/v3.4.6/libffi-3.4.6.tar.gz (`b0dea9df23c863a7a50e825440f3ebffabd65df1497108e5d437747843895a4e`) |
| SQLite 3.45.1 (Python 안에) | 공개 도메인 | http://archive.ubuntu.com/ubuntu/pool/main/s/sqlite3/sqlite3_3.45.1.orig.tar.xz (`e32e817f7b4166a301f60b14a711871bfab7d35c1d7e29b585dfc479ae150aa4`) |
| GNU coreutils 9.7 | GPL 버전 3 이상 | http://archive.ubuntu.com/ubuntu/pool/main/c/coreutils/coreutils_9.7.orig.tar.xz (`e8bb26ad0293f9b5a1fc43fb42ba970e312c66ce92c1b0b16713d7500db251bf`) |
| strace 6.8 | LGPL 버전 2.1 이상 (시험 묶음은 GPL 버전 2 이상, 여기서는 안 써요) | http://archive.ubuntu.com/ubuntu/pool/main/s/strace/strace_6.8.orig.tar.xz (`ba6950a96824cdf93a584fa04f0a733896d2a6bc5f0ad9ffe505d9b41e970149`) |
| musl (모든 파일 안에) | MIT | 빌드하는 컴퓨터의 musl-tools |

각 소스 압축 파일 안의 `COPYING`, `LICENSE` 파일에 라이선스 전문이 있어요. 설명서(`man/`)도 각 프로그램의 라이선스를 따라요.
