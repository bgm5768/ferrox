# ports: bash, nano, man, sudo (20단계), ssh, sftp, curl, TLS (21단계)

리눅스에서 쓰는 프로그램들을 **고치지 않고** musl로 정적 링크한 파일이에요(`bin/`).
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
| `bin/curl` | `/usr/bin/curl` | curl 8.23.0 + mbedTLS 3.6.7 + zlib (21단계) | 1.5 MB |
| `bin/tlsd` | `/usr/sbin/tlsd` | Ferrox의 HTTPS 앞단 서버(`src/tlsd.c`, 이 저장소에서 새로 씀) + mbedTLS 3.6.7 (21단계) | 0.7 MB |
| `bin/ca-certificates.crt` | `/etc/ssl/certs/ca-certificates.crt` | 모질라 루트 인증서 112개 (우분투 ca-certificates 20261130의 certdata.txt를 변환) | 0.2 MB |

`man/`에는 각 프로그램이 함께 내는 설명서 원본(`bash.1`, `nano.1`, `man.1`, `sudo.8`, `sudoers.5`, `visudo.8` ...)이 있어요.
`build.rs`가 `/usr/share/man/manN/`에 넣고, 빌드하는 컴퓨터에서 `makewhatis`를 돌려 `mandoc.db`(apropos 목록)도 만들어요.

## 만든 방법

```
sh c/ports/build.sh          # 모두
sh c/ports/build.sh sudo     # 하나만
```

musl-gcc, make, xz, wget(또는 curl), 리눅스 커널 헤더가 필요해요. 소스는 아래 표의 주소에서 받아 SHA-256을 확인해요.
설정에서 고른 것:

- **bash**: `--enable-static-link --without-bash-malloc` (musl의 malloc을 써요), 번역 없음.
- **nano**: ncurses를 정적으로(`--with-fallbacks=linux,vt100,xterm,...`라서 `/usr/share/terminfo` 없이도 화면을 그려요).
- **mandoc**: `HAVE_LESS_T=0`(busybox `less`에 `-T`가 없어요). `/etc/profile`이 `MANPAGER='less -R'`로 정해요.
- **sudo**: `--without-pam --enable-static-sudoers --disable-shared`. 비밀번호는 `/etc/shadow`를 직접 봐요. libtool이 `-static`을 빼 버려서 `make LDFLAGS=-all-static`으로 링크해요.
- **dropbear**: `MULTI=1 STATIC=1`로 프로그램 다섯 개를 파일 하나에. `localoptions.h`로 명령 경로, `sftp-server` 위치, `ssh` 클라이언트 이름만 바꿨어요. 기록 파일(utmp, wtmp, lastlog)은 꺼요.
- **sftp-server**: OpenSSH를 `--without-openssl`로 설정하고 `make sftp-server`만 해요. 요즘 `scp`(OpenSSH 9.0부터), WinSCP, 윈도우의 `scp`가 SFTP로 파일을 옮겨서 필요해요.
- **mbedTLS**: `make -C library`로 라이브러리 세 개(`libmbedtls.a`, `libmbedx509.a`, `libmbedcrypto.a`)만. 설정은 기본값(TLS 1.2와 1.3).
- **curl**: mbedTLS와 zlib으로, http(s), ftp(s), ws(s), file만 켜요. Ferrox에 아직 eventfd가 없어서 `ac_cv_func_eventfd=no`로 파이프를 쓰게 해요. 믿는 인증서는 `/etc/ssl/certs/ca-certificates.crt`.
- **ca-certificates.crt**: 이 컴퓨터의 인증서 목록은 쓰지 않아요. 우분투 `ca-certificates` 원본의 `mozilla/certdata.txt`를 함께 들어 있는 `certdata2pem.py`로 바꿔서(`blacklist.txt`도 따라요) 하나로 이어 붙여요.
- **tlsd**: `src/tlsd.c` 하나. 처음 켤 때 ECDSA P-256 키와 자체 서명 인증서(10년+, 이름 localhost, ferrox, 127.0.0.1)를 만들고, 연결마다 fork해서 TLS를 풀어 127.0.0.1:8081로 넘겨요.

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
| musl (모든 파일 안에) | MIT | 빌드하는 컴퓨터의 musl-tools |

각 소스 압축 파일 안의 `COPYING`, `LICENSE` 파일에 라이선스 전문이 있어요. 설명서(`man/`)도 각 프로그램의 라이선스를 따라요.
