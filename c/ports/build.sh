#!/bin/sh
# (20단계) bash, nano, man(mandoc), sudo, (21단계) dropbear(ssh), sftp-server, mbedTLS, curl, tlsd(HTTPS),
# (27단계) git, Python(libffi, SQLite), (28단계) GNU coreutils, (31단계) OpenSSL, pip, (48단계) strace를
# musl로 정적 링크해서 만들어요. 인증서 묶음(ca-certificates.crt)도 모질라 원본 목록에서 직접 만들어요.
# 이 폴더의 bin/ 파일들은 이 스크립트로 만든 거예요. 그대로 써도 되고, 직접 다시 만들어도 돼요.
#
#   sh c/ports/build.sh            (musl-gcc, make, xz, wget 또는 curl, 리눅스 커널 헤더, python은 tclsh도 필요해요)
#   sh c/ports/build.sh bash       (하나만)
#
# 소스: 우분투 보관소의 원본 압축 파일(.orig.tar). 각 프로젝트가 낸 파일 그대로이고, SHA-256으로 확인해요.
# zlib은 GitHub의 공식 릴리스 파일이에요. 만든 프로그램은 모두 GPL/ISC/BSD 등 각자의 라이선스를 따라요(README.md).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
WORK=${TMPDIR:-/tmp}/my_os-ports
SYS=$WORK/sysroot
KH=$WORK/kh
UB=http://archive.ubuntu.com/ubuntu/pool
mkdir -p "$WORK" "$SYS" "$KH" "$HERE/bin"
cd "$WORK"

# musl-gcc는 리눅스 커널 헤더(linux/, asm/)를 모르니 시스템의 것을 맨 뒤에 보여 줘요.
for d in linux asm-generic mtd; do ln -sfn "/usr/include/$d" "$KH/$d"; done
ln -sfn /usr/include/x86_64-linux-gnu/asm "$KH/asm"

fetch() { # 파일 이름, 주소, sha256
    if [ ! -f "$1" ]; then
        (wget -O "$1" "$2" || curl -fL -o "$1" "$2") || { rm -f "$1"; exit 1; }
    fi
    echo "$3  $1" | sha256sum -c -
}

zlib() {
    [ -f "$SYS/usr/lib/libz.a" ] && return
    fetch zlib-1.3.1.tar.gz https://github.com/madler/zlib/releases/download/v1.3.1/zlib-1.3.1.tar.gz \
        9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23
    rm -rf zlib-1.3.1 && tar xzf zlib-1.3.1.tar.gz && cd zlib-1.3.1
    CC=musl-gcc CFLAGS=-Os ./configure --prefix=/usr --static > /dev/null
    make -j"$(nproc)" > /dev/null && make install DESTDIR="$SYS" > /dev/null
    cd "$WORK"
}

ncurses() {
    [ -f "$SYS/usr/lib/libncursesw.a" ] && return
    fetch ncurses_6.5+20250216.orig.tar.gz $UB/main/n/ncurses/ncurses_6.5+20250216.orig.tar.gz \
        b37baafa436e7133bb12a185cb8f60e1599b1947e9f0181c76f3190acf28b6eb
    rm -rf ncurses-6.5-20250216 && tar xzf ncurses_6.5+20250216.orig.tar.gz && cd ncurses-6.5-20250216
    # 터미널 정보(terminfo) 파일 없이 돌도록, 자주 쓰는 터미널 몇 개를 라이브러리 안에 넣어요.
    CC=musl-gcc CFLAGS=-Os ./configure --prefix=/usr --without-shared --without-cxx --without-cxx-binding \
        --without-ada --without-tests --without-progs --without-manpages --disable-database \
        --with-fallbacks=linux,vt100,vt220,xterm,xterm-256color,screen,dumb --enable-widec \
        --without-debug --disable-stripping > /dev/null
    make -j"$(nproc)" > /dev/null && make install DESTDIR="$SYS" > /dev/null
    cd "$WORK"
}

build_bash() {
    fetch bash_5.3.orig.tar.xz $UB/main/b/bash/bash_5.3.orig.tar.xz \
        a70de6bb41f5e192534a5a1836b1d7fad9a8d4818a6e1506d70f38441552c17a
    rm -rf bash-5.3 && tar xJf bash_5.3.orig.tar.xz && cd bash-5.3
    CC=musl-gcc CFLAGS=-Os ./configure --without-bash-malloc --enable-static-link --disable-nls --without-curses > /dev/null
    make -j"$(nproc)" > /dev/null
    strip -o "$HERE/bin/bash" bash
    cp doc/bash.1 "$HERE/man/bash.1"
    cd "$WORK"
}

build_nano() {
    ncurses
    fetch nano_9.3.orig.tar.xz $UB/main/n/nano/nano_9.3.orig.tar.xz \
        a9affc52c9596ee0682bcdd4ceb3c0b235eb221d83d733dfd9b0dff45897cb0d
    rm -rf nano-9.3 && tar xJf nano_9.3.orig.tar.xz && cd nano-9.3
    CC=musl-gcc CFLAGS="-Os -I$SYS/usr/include -I$SYS/usr/include/ncursesw" LDFLAGS="-static -L$SYS/usr/lib" \
        NCURSESW_LIBS=-lncursesw ./configure --prefix=/usr --sysconfdir=/etc --disable-nls --disable-libmagic \
        --disable-speller --enable-utf8 > /dev/null
    make -j"$(nproc)" CFLAGS="-Os -I$SYS/usr/include -I$SYS/usr/include/ncursesw -idirafter $KH" > /dev/null
    strip -o "$HERE/bin/nano" src/nano
    cp doc/nano.1 "$HERE/man/nano.1"
    cd "$WORK"
}

build_mandoc() {
    zlib
    fetch mdocml_1.14.6.orig.tar.gz $UB/universe/m/mdocml/mdocml_1.14.6.orig.tar.gz \
        8bf0d570f01e70a6e124884088870cbed7537f36328d512909eb10cd53179d9c
    rm -rf mandoc-1.14.6 && tar xzf mdocml_1.14.6.orig.tar.gz && cd mandoc-1.14.6
    cat > configure.local <<EOT
PREFIX=/usr
MANDIR=/usr/share/man
CC=musl-gcc
CFLAGS="-Os -I$SYS/usr/include"
LDFLAGS="-static -L$SYS/usr/lib"
STATIC=-static
HAVE_WCHAR=1
UTF8_LOCALE=C.UTF-8
MANPATH_DEFAULT=/usr/share/man:/usr/local/share/man
BINM_MAN=man
BINM_APROPOS=apropos
BINM_WHATIS=whatis
BINM_MAKEWHATIS=makewhatis
INSTALL_LIBMANDOC=0
HAVE_LESS_T=0
EOT
    ./configure > /dev/null
    make -j"$(nproc)" mandoc > /dev/null
    strip -o "$HERE/bin/mandoc" mandoc
    for p in man.1 mandoc.1 apropos.1 makewhatis.8 man.conf.5 mdoc.7 man.7; do cp "$p" "$HERE/man/$p"; done
    cd "$WORK"
}

build_sudo() {
    fetch sudo_1.9.17p2.orig.tar.gz $UB/main/s/sudo/sudo_1.9.17p2.orig.tar.gz \
        4a38a1ab3adb1199257edc2a7c4a2bd714665eb605b04368843b06dada2cfcfb
    rm -rf sudo-1.9.17p2 && tar xzf sudo_1.9.17p2.orig.tar.gz && cd sudo-1.9.17p2
    # PAM 없이(비밀번호는 /etc/shadow를 직접 봐요), sudoers 플러그인을 sudo 안에 넣어 정적으로 만들어요.
    CC=musl-gcc CFLAGS="-Os -idirafter $KH" LDFLAGS=-static ./configure --prefix=/usr --sysconfdir=/etc \
        --localstatedir=/var --runstatedir=/run --disable-shared --enable-static-sudoers --without-pam \
        --disable-pam-session --without-sendmail --disable-nls --without-lecture --with-editor=/usr/bin/vi \
        --with-env-editor --enable-tmpfiles.d=no --with-rundir=/run/sudo --with-vardir=/var/db/sudo \
        --with-logpath=/var/log/sudo.log --disable-log-server --disable-log-client --without-ldap \
        --disable-sasl --disable-openssl --with-secure-path=/bin:/sbin:/usr/bin:/usr/sbin \
        --disable-hardening --disable-pie > /dev/null
    # libtool은 -static을 링크 때 빼 버려요. -all-static이라야 정말 정적 파일이 나와요.
    make -j"$(nproc)" LDFLAGS=-all-static > /dev/null
    strip -o "$HERE/bin/sudo" src/sudo
    strip -o "$HERE/bin/visudo" plugins/sudoers/visudo
    cp docs/sudo.mdoc "$HERE/man/sudo.8"
    cp docs/sudoers.mdoc "$HERE/man/sudoers.5"
    cp docs/visudo.mdoc "$HERE/man/visudo.8"
    cd "$WORK"
}

build_dropbear() {
    zlib
    fetch dropbear_2026.95.orig.tar.bz2 $UB/universe/d/dropbear/dropbear_2026.95.orig.tar.bz2 \
        931b8ed5e8f5493951af656bf0e52164e7cc49a073f8942fabb580472680ad36
    rm -rf dropbear-2026.95 && tar xjf dropbear_2026.95.orig.tar.bz2 && cd dropbear-2026.95
    # (21단계) 바꾼 기본값: 명령을 찾는 경로(pkg로 깐 프로그램이 있는 /disk/bin도), sftp-server 위치. 호스트 키는 기본 /etc/dropbear/ 그대로예요
    # (Ferrox의 /etc/dropbear는 /disk/etc/dropbear를 가리키는 링크라 다시 켜도 남아요).
    cat > localoptions.h <<'EOT'
#define DEFAULT_PATH "/usr/local/bin:/usr/bin:/bin:/disk/bin"
#define DEFAULT_ROOT_PATH "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/disk/bin"
#define SFTPSERVER_PATH "/usr/libexec/sftp-server"
#define DROPBEAR_PATH_SSH_PROGRAM "/usr/bin/dbclient"
EOT
    CC=musl-gcc CFLAGS="-Os -I$SYS/usr/include" LDFLAGS="-static -L$SYS/usr/lib" ./configure --prefix=/usr \
        --enable-static --disable-lastlog --disable-utmp --disable-utmpx --disable-wtmp --disable-wtmpx \
        --disable-pututline --disable-pututxline --disable-harden > /dev/null
    make -j"$(nproc)" PROGRAMS="dropbear dbclient dropbearkey dropbearconvert scp" MULTI=1 STATIC=1 > /dev/null
    strip -o "$HERE/bin/dropbearmulti" dropbearmulti
    for p in dropbear.8 dbclient.1 dropbearkey.1 dropbearconvert.1; do cp "manpages/$p" "$HERE/man/$p"; done
    cd "$WORK"
}

build_sftp() {
    # (21단계) OpenSSH의 sftp-server만 만들어요. 요즘 scp(OpenSSH 9.0부터)와 WinSCP, 윈도우 탐색기 같은
    # 프로그램은 파일을 SFTP로 옮겨요. dropbear에는 SFTP 서버가 없어서 OpenSSH의 것을 빌려 와요(암호는 안 써요).
    zlib
    fetch openssh_10.2p1.orig.tar.gz $UB/main/o/openssh/openssh_10.2p1.orig.tar.gz \
        ccc42c0419937959263fa1dbd16dafc18c56b984c03562d2937ce56a60f798b2
    rm -rf openssh-10.2p1 && tar xzf openssh_10.2p1.orig.tar.gz && cd openssh-10.2p1
    CC=musl-gcc CFLAGS="-Os -idirafter $KH" LDFLAGS=-static ./configure --prefix=/usr --sysconfdir=/etc/ssh \
        --libexecdir=/usr/libexec --without-openssl --with-zlib="$SYS/usr" --without-pam --without-selinux \
        --disable-lastlog --disable-utmp --disable-wtmp --without-sandbox --without-pie > /dev/null
    make -j"$(nproc)" sftp-server > /dev/null
    strip -o "$HERE/bin/sftp-server" sftp-server
    cp sftp-server.8 "$HERE/man/sftp-server.8"
    cd "$WORK"
}

mbedtls() {
    [ -f "$SYS/usr/lib/libmbedtls.a" ] && return
    fetch mbedtls_3.6.7.orig.tar.bz2 $UB/universe/m/mbedtls/mbedtls_3.6.7.orig.tar.bz2 \
        a7e8bcbec0e6f761b4af24f25677626b35f762f68eef79c08677a363212d11f6
    rm -rf mbedtls-3.6.7 && tar xjf mbedtls_3.6.7.orig.tar.bz2 && cd mbedtls-3.6.7
    make -j"$(nproc)" -C library CC=musl-gcc CFLAGS=-Os > /dev/null
    mkdir -p "$SYS/usr/lib" "$SYS/usr/include"
    cp library/libmbedtls.a library/libmbedx509.a library/libmbedcrypto.a "$SYS/usr/lib/"
    cp -r include/mbedtls include/psa "$SYS/usr/include/"
    cd "$WORK"
}

libcurl() {
    # (21단계) curl: https, http, ftp(s), ws(s)만 켜요. 암호는 mbedTLS, 믿는 인증서는 /etc/ssl/certs/ca-certificates.crt.
    # (31단계) 라이브러리(libcurl.a)도 sysroot에 넣어서 git의 https(git-remote-http)가 같이 써요.
    [ -f "$SYS/usr/lib/libcurl.a" ] && [ -f curl-8.23.0/src/curl ] && return
    zlib; mbedtls
    fetch curl_8.23.0.orig.tar.gz $UB/main/c/curl/curl_8.23.0.orig.tar.gz \
        e3de77cfa6367083c776a26647fc9f633b538c06c3baa73d931a252ac8f72b49
    rm -rf curl-8.23.0 && tar xzf curl_8.23.0.orig.tar.gz && cd curl-8.23.0
    # Ferrox에는 아직 eventfd가 없어서, curl이 깨우기 신호로 eventfd 대신 소켓 짝(AF_UNIX)을 쓰게 해요.
    ac_cv_func_eventfd=no CC=musl-gcc CFLAGS=-Os ./configure --prefix=/usr --disable-shared --enable-static \
        --with-mbedtls="$SYS/usr" --with-zlib="$SYS/usr" --without-libpsl --without-brotli --without-zstd \
        --without-nghttp2 --without-libidn2 --without-librtmp --without-libssh2 --disable-ldap --disable-ldaps \
        --disable-rtsp --disable-dict --disable-telnet --disable-tftp --disable-pop3 --disable-imap --disable-smtp \
        --disable-gopher --disable-mqtt --disable-manual --disable-docs \
        --with-ca-bundle=/etc/ssl/certs/ca-certificates.crt --with-ca-path=no --disable-threaded-resolver > /dev/null
    make -j"$(nproc)" LDFLAGS="-all-static -L$SYS/usr/lib" > /dev/null
    make -C lib install DESTDIR="$SYS" > /dev/null && make -C include install DESTDIR="$SYS" > /dev/null
    cd "$WORK"
}

build_curl() {
    libcurl
    strip -o "$HERE/bin/curl" curl-8.23.0/src/curl
}

build_certs() {
    # (21단계) 모질라가 관리하는 루트 인증서 목록(certdata.txt)을 PEM 묶음 하나로 바꿔요.
    # 우분투 ca-certificates 패키지의 원본과 변환 스크립트를 그대로 써요. 이 컴퓨터의 인증서는 쓰지 않아요.
    fetch ca-certificates_20261130ubuntu1.tar.xz $UB/main/c/ca-certificates/ca-certificates_20261130ubuntu1.tar.xz \
        f849481d40175768f7bd0afc49c8e2af9850987d3617f255d06811e2abcfa7b1
    rm -rf cas cagen && mkdir cas cagen && tar xJf ca-certificates_20261130ubuntu1.tar.xz -C cas
    cp cas/*/mozilla/certdata.txt cas/*/mozilla/blacklist.txt cagen/
    (cd cagen && python3 -I "$(ls -d "$WORK"/cas/*/mozilla)/certdata2pem.py" > /dev/null)
    cat $(ls cagen/*.crt | LC_ALL=C sort) > "$HERE/bin/ca-certificates.crt"
    echo "$(grep -c BEGIN "$HERE/bin/ca-certificates.crt") certificates"
}

openssl() {
    # (31단계) OpenSSL 3.5(LTS). Python의 ssl·hashlib이 써요. 라이브러리는 정적(.a)이고 -fPIC로 만들어서
    # 동적 링크 python3 안에도 들어가요. 설정 폴더(OPENSSLDIR)는 /etc/ssl이라 cert.pem과 certs/를 봐요.
    [ -f "$SYS/usr/lib/libssl.a" ] && return
    fetch openssl_3.5.5.orig.tar.gz $UB/main/o/openssl/openssl_3.5.5.orig.tar.gz \
        b28c91532a8b65a1f983b4c28b7488174e4a01008e29ce8e69bd789f28bc2a89
    rm -rf openssl-3.5.5 && tar xzf openssl_3.5.5.orig.tar.gz && cd openssl-3.5.5
    # Configure에 -static을 주면 스레드와 PIC를 꺼 버려요(Python은 스레드 안전한 OpenSSL이 필요해요).
    # 그래서 라이브러리는 보통대로 만들고, openssl 명령만 make의 LDFLAGS로 정적 링크해요.
    CC=musl-gcc ./Configure linux-x86_64 --prefix=/usr --openssldir=/etc/ssl --libdir=lib threads no-shared \
        no-tests no-docs no-engine no-async no-afalgeng no-dso no-module -Os -fPIC -idirafter "$KH" > /dev/null
    make -j"$(nproc)" LDFLAGS=-static > /dev/null && make install_sw DESTDIR="$SYS" > /dev/null
    cd "$WORK"
}

build_openssl() {
    # (31단계) openssl 명령(인증서 만들기, s_client, 해시, 난수). 라이브러리를 만들 때 같이 나온 걸 정적으로 써요.
    [ -f openssl-3.5.5/apps/openssl ] || rm -f "$SYS/usr/lib/libssl.a"
    openssl
    strip -o "$HERE/bin/openssl" openssl-3.5.5/apps/openssl
    # openssl req 같은 명령은 설정 파일(/etc/ssl/openssl.cnf)이 없으면 멈춰요. OpenSSL에 든 기본 파일을 그대로 써요.
    cp openssl-3.5.5/apps/openssl.cnf "$HERE/bin/openssl.cnf"
}

build_tlsd() {
    # (21단계) Ferrox의 HTTPS 앞단 서버. 소스는 src/tlsd.c예요.
    mbedtls
    musl-gcc -Os -Wall -I"$SYS/usr/include" -o tlsd "$HERE/src/tlsd.c" -static -L"$SYS/usr/lib" \
        -lmbedtls -lmbedx509 -lmbedcrypto
    strip -o "$HERE/bin/tlsd" tlsd
}

build_git() {
    # (27단계) git. 로컬 저장소(init, add, commit, log, diff, branch, merge...)와 ssh를 위한 것이라
    # Perl·Python·Tcl 도구, 번역은 빼요. 하위 명령 대부분은 git 하나 안에 들어 있어요.
    # (31단계) http·https로 clone/fetch/push하는 git-remote-http도 만들어요. 암호는 libcurl(mbedTLS)이 해요.
    zlib; libcurl
    fetch git_2.43.0.orig.tar.xz $UB/main/g/git/git_2.43.0.orig.tar.xz \
        5446603e73d911781d259e565750dcd277a42836c8e392cac91cf137aa9b76ec
    rm -rf git-2.43.0 && tar xJf git_2.43.0.orig.tar.xz && cd git-2.43.0
    make -j"$(nproc)" CC=musl-gcc prefix=/usr CFLAGS="-Os -I$SYS/usr/include" LDFLAGS="-static -L$SYS/usr/lib" \
        NO_OPENSSL=1 CURLDIR="$SYS/usr" CURL_LDFLAGS="-lcurl -lmbedtls -lmbedx509 -lmbedcrypto -lz" \
        NO_EXPAT=1 NO_GETTEXT=1 NO_TCLTK=1 NO_PERL=1 NO_PYTHON=1 NO_ICONV=1 \
        NO_REGEX=NeedsStartEnd NO_INSTALL_HARDLINKS=1 git git-remote-http > /dev/null
    strip -o "$HERE/bin/git" git
    strip -o "$HERE/bin/git-remote-http" git-remote-http
    cd "$WORK"
}

libffi() {
    [ -f "$SYS/usr/lib/libffi.a" ] && return
    fetch libffi-3.4.6.tar.gz https://github.com/libffi/libffi/releases/download/v3.4.6/libffi-3.4.6.tar.gz \
        b0dea9df23c863a7a50e825440f3ebffabd65df1497108e5d437747843895a4e
    rm -rf libffi-3.4.6 && tar xzf libffi-3.4.6.tar.gz && cd libffi-3.4.6
    CC=musl-gcc CFLAGS="-Os -fPIC -idirafter $KH" ./configure --prefix=/usr --disable-shared --enable-static \
        --disable-docs --disable-multi-os-directory > /dev/null
    make -j"$(nproc)" > /dev/null && make install DESTDIR="$SYS" > /dev/null
    cd "$WORK"
}

sqlite() {
    # SQLite는 한 파일(sqlite3.c)로 합쳐서 써요. 합치는 데 tclsh가 필요해요.
    [ -f "$SYS/usr/lib/libsqlite3.a" ] && return
    fetch sqlite3_3.45.1.orig.tar.xz $UB/main/s/sqlite3/sqlite3_3.45.1.orig.tar.xz \
        e32e817f7b4166a301f60b14a711871bfab7d35c1d7e29b585dfc479ae150aa4
    rm -rf sqlite3-3.45.1 sqlite-build && tar xJf sqlite3_3.45.1.orig.tar.xz && mkdir sqlite-build && cd sqlite-build
    ../sqlite3-3.45.1/configure > /dev/null && make sqlite3.c > /dev/null
    musl-gcc -Os -fPIC -DSQLITE_OMIT_LOAD_EXTENSION -DSQLITE_THREADSAFE=1 -DSQLITE_ENABLE_FTS5 -DSQLITE_ENABLE_MATH_FUNCTIONS \
        -c sqlite3.c -o sqlite3.o
    ar rcs "$SYS/usr/lib/libsqlite3.a" sqlite3.o && cp sqlite3.h "$SYS/usr/include/"
    cd "$WORK"
}

build_python() {
    # (27단계) Python 3.12. 확장 모듈(ctypes, sqlite3, zlib, hashlib의 md5/sha, json, socket, select ...)을
    # 모두 python3 안에 넣고(*static*), C 라이브러리만 musl 동적 링크로 써요(26단계). 그래야 ctypes가
    # dlopen(NULL)로 자기 자신을 열 수 있어요. readline, lzma, bz2, curses, tkinter는 빼요.
    # (31단계) ssl과 hashlib을 OpenSSL로 켜요(OpenSSL도 python3 안에 정적으로 들어가요).
    zlib; libffi; sqlite; openssl
    fetch python3.12_3.12.3.orig.tar.xz $UB/main/p/python3.12/python3.12_3.12.3.orig.tar.xz \
        56bfef1fdfc1221ce6720e43a661e3eb41785dd914ce99698d8c7896af4bdaa1
    rm -rf Python-3.12.3 && tar xJf python3.12_3.12.3.orig.tar.xz && cd Python-3.12.3
    # musl-gcc가 우분투 gcc의 multiarch(x86_64-linux-gnu)를 알려 주면 configure가 멈춰서, 그 질문만 비워요.
    printf '#!/bin/sh\nfor a in "$@"; do [ "$a" = --print-multiarch ] && exit 0; done\nexec musl-gcc "$@"\n' > "$WORK/mcc"
    chmod +x "$WORK/mcc"
    CC="$WORK/mcc" CXX=false PKG_CONFIG=false CFLAGS=-Os CPPFLAGS="-I$SYS/usr/include" LDFLAGS="-L$SYS/usr/lib" \
        LIBFFI_CFLAGS="-I$SYS/usr/include" LIBFFI_LIBS=-lffi LIBSQLITE3_CFLAGS="-I$SYS/usr/include" LIBSQLITE3_LIBS="-lsqlite3 -lm" \
        py_cv_module_readline=n/a py_cv_module__uuid=n/a py_cv_module__lzma=n/a py_cv_module__bz2=n/a \
        py_cv_module__dbm=n/a py_cv_module__gdbm=n/a py_cv_module__crypt=n/a py_cv_module_nis=n/a \
        ./configure --prefix=/usr --disable-shared --without-ensurepip --disable-test-modules \
        --with-openssl="$SYS/usr" --with-ssl-default-suites=openssl > /dev/null
    sed -i 's/^\*shared\*/*static*/' Modules/Setup.stdlib
    make -j"$(nproc)" > /dev/null
    strip -o "$HERE/bin/python3" python
    rm -rf "$WORK/pyroot" && make install DESTDIR="$WORK/pyroot" > /dev/null
    ./python -I "$HERE/src/pyzip.py" "$WORK/pyroot/usr/lib/python3.12" "$HERE/bin/python312.zip"
    # (31단계) pip: Python 소스에 들어 있는 pip 휠을 ensurepip로 풀고, 같은 방식으로 zip 하나(pip.zip)로 묶어요.
    # 루트 파일 시스템에서는 site-packages/pip.pth가 이 zip을 sys.path에 넣어요.
    rm -rf "$WORK/piproot" && ./python -m ensurepip --root "$WORK/piproot" > /dev/null
    ./python -I "$HERE/src/pyzip.py" "$WORK/piproot/usr/lib/python3.12/site-packages" "$HERE/bin/pip.zip" \
        /usr/lib/python3.12/site-packages/pip.zip --data
    # 설치 기록(dist-info)은 zip 밖의 진짜 폴더로 둬요. RECORD에는 Ferrox에 실제로 있는 파일만 적어서
    # pip install -U pip가 옛 pip(pip.zip, pip.pth, /usr/bin/pip*)를 깨끗이 지우고 새 pip를 깔 수 있어요.
    di=pip-24.0.dist-info
    rm -rf "$HERE/bin/$di" && mkdir "$HERE/bin/$di"
    for f in METADATA WHEEL entry_points.txt top_level.txt LICENSE.txt; do
        cp "$WORK/piproot/usr/lib/python3.12/site-packages/$di/$f" "$HERE/bin/$di/"
    done
    echo pip > "$HERE/bin/$di/INSTALLER"
    (cd "$HERE/bin/$di" && for f in *; do echo "$di/$f,,"; done
     echo "$di/RECORD,,"; echo "pip.zip,,"; echo "pip.pth,,"
     for b in pip pip3 pip3.12; do echo "../../../bin/$b,,"; done) > "$WORK/RECORD" && mv "$WORK/RECORD" "$HERE/bin/$di/RECORD"
    cp Misc/python.man "$HERE/man/python3.1"
    cd "$WORK"
}

build_coreutils() {
    # (28단계) GNU coreutils. 프로그램 하나(coreutils)에 ls, sort, date, stat, timeout 같은 명령이 모두 들어 있고,
    # 루트 파일 시스템에서는 각 이름이 이 파일을 가리키는 심볼릭 링크예요. SELinux·ACL·번역은 빼요.
    fetch coreutils_9.7.orig.tar.xz $UB/main/c/coreutils/coreutils_9.7.orig.tar.xz \
        e8bb26ad0293f9b5a1fc43fb42ba970e312c66ce92c1b0b16713d7500db251bf
    rm -rf coreutils-9.7 && tar xJf coreutils_9.7.orig.tar.xz && cd coreutils-9.7
    FORCE_UNSAFE_CONFIGURE=1 CC=musl-gcc CFLAGS="-Os -idirafter $KH" LDFLAGS=-static ./configure --prefix=/usr \
        --enable-single-binary=symlinks --disable-nls --without-selinux --without-openssl --without-libgmp \
        --disable-acl --disable-xattr --enable-no-install-program=stdbuf,kill,uptime,hostname > /dev/null
    make -j"$(nproc)" > /dev/null
    strip -o "$HERE/bin/coreutils" src/coreutils
    cd "$WORK"
}

build_shared() {
    # (45단계) OpenSSL 하나로: libcrypto, libssl, libcurl(OpenSSL로), zlib을 같이 쓰는 라이브러리(.so)로 만들고
    # python3, openssl, curl, git을 그걸 쓰게 다시 링크해요. 전에는 저마다 OpenSSL이나 mbedTLS를 안에 넣었어요.
    # git-remote-http(https 도우미)는 git과 합쳐요(git-multicall.c: 부른 이름을 보고 git-remote-curl.so를 불러요).
    # 위의 openssl, python, git이 만든 빌드 폴더(.o, .a)를 그대로 다시 써요. 새로 받는 것은 없어요.
    # 실행 파일과 라이브러리의 RUNPATH는 $ORIGIN/../lib라서 /usr/bin -> /usr/lib, /disk/bin -> /disk/lib(핵심판 libs 패키지)를 찾아요.
    openssl; zlib; libffi; sqlite
    [ -f Python-3.12.3/python ] || build_python
    [ -f git-2.43.0/remote-curl.o ] || build_git
    SH=$WORK/shared
    rm -rf "$SH" && mkdir -p "$SH/lib" "$SH/out/lib"
    OS=$WORK/openssl-3.5.5
    # -Bsymbolic: 라이브러리 안의 함수 호출을 링크할 때 정해요. 그러면 프로그램을 켤 때마다 musl 로더가 찾아야 하는
    # 이름이 libcrypto는 9,619개에서 152개로 줄어요(KVM 없는 시험 VM에서 curl·openssl 켜는 시간이 눈에 띄게 줄어요).
    musl-gcc -shared -o "$SH/lib/libcrypto.so.3" -Wl,-soname,libcrypto.so.3 -Wl,-Bsymbolic -Wl,--whole-archive "$OS/libcrypto.a" \
        -Wl,--no-whole-archive -Wl,-z,noexecstack -pthread
    musl-gcc -shared -o "$SH/lib/libssl.so.3" -Wl,-soname,libssl.so.3 -Wl,-Bsymbolic -Wl,--whole-archive "$OS/libssl.a" \
        -Wl,--no-whole-archive -L"$SH/lib" -l:libcrypto.so.3 '-Wl,-rpath,$ORIGIN'
    ln -sf libcrypto.so.3 "$SH/lib/libcrypto.so" && ln -sf libssl.so.3 "$SH/lib/libssl.so"
    # zlib: sysroot의 libz.a는 -fPIC가 아니라서 .so용으로 따로 만들어요.
    rm -rf "$SH/zlib" && mkdir "$SH/zlib" && tar xzf zlib-1.3.1.tar.gz -C "$SH/zlib" --strip-components=1
    (cd "$SH/zlib" && CC=musl-gcc CFLAGS="-Os -fPIC" ./configure --prefix=/usr > /dev/null && make -j"$(nproc)" libz.so.1.3.1 > /dev/null)
    cp "$SH/zlib/libz.so.1.3.1" "$SH/lib/libz.so.1" && ln -sf libz.so.1 "$SH/lib/libz.so"
    # libcurl: OpenSSL로 다시 만들어요(정적 .a를 -fPIC로 만든 뒤 .so로 묶어요. 이 컴퓨터의 libtool은 musl의 nm을
    # 못 알아봐서 .so를 직접 못 만들어요). curl 명령은 libcurl.so를 쓰게 링크해요.
    rm -rf "$SH/curl" && mkdir "$SH/curl" && tar xzf curl_8.23.0.orig.tar.gz -C "$SH/curl" --strip-components=1
    (cd "$SH/curl" && ac_cv_func_eventfd=no CC=musl-gcc CFLAGS="-Os -fPIC" CPPFLAGS="-I$SYS/usr/include" \
        LDFLAGS="-L$SH/lib -Wl,-rpath,$SH/lib -L$SYS/usr/lib" ./configure --prefix=/usr --disable-shared --enable-static \
        --with-pic --disable-symbol-hiding --with-openssl --with-zlib="$SYS/usr" --without-libpsl --without-brotli \
        --without-zstd --without-nghttp2 --without-libidn2 --without-librtmp --without-libssh2 --disable-ldap \
        --disable-ldaps --disable-rtsp --disable-dict --disable-telnet --disable-tftp --disable-pop3 --disable-imap \
        --disable-smtp --disable-gopher --disable-mqtt --disable-manual --disable-docs \
        --with-ca-bundle=/etc/ssl/certs/ca-certificates.crt --with-ca-path=no --disable-threaded-resolver > /dev/null \
        && make -j"$(nproc)" > /dev/null)
    musl-gcc -shared -o "$SH/lib/libcurl.so.4" -Wl,-soname,libcurl.so.4 -Wl,-Bsymbolic -Wl,--whole-archive "$SH/curl/lib/.libs/libcurl.a" \
        -Wl,--no-whole-archive -L"$SH/lib" -l:libssl.so.3 -l:libcrypto.so.3 -l:libz.so.1 '-Wl,-rpath,$ORIGIN'
    ln -sf libcurl.so.4 "$SH/lib/libcurl.so"
    (cd "$SH/curl/src" && musl-gcc -Os -o "$SH/curl.bin" \
        $(make -n -W curl-tool_main.o curl 2>/dev/null | grep -- '-o curl ' | head -n 1 | tr ' ' '\n' | grep '\.o$' | tr '\n' ' ') -L"$SH/lib" -lcurl \
        '-Wl,-rpath,$ORIGIN/../lib' -Wl,-rpath-link,"$SH/lib")
    # python3: make가 쓰는 링크 명령 그대로, -L만 앞에 더해서(.so가 .a보다 먼저 보여요) 다시 링크해요.
    (cd Python-3.12.3 && make -n -W Programs/python.o python | grep -- '-o python ' | head -n 1 \
        | sed -e "s#-o python #-o $SH/python3.bin #" -e "s#^\([^ ]*\) #\1 -L$SH/lib '-Wl,-rpath,\$ORIGIN/../lib' #" > "$SH/pylink.sh" \
        && sh "$SH/pylink.sh")
    # openssl 명령: 정적 대신 libssl.so, libcrypto.so로
    (cd "$OS" && make -n -W apps/openssl-bin-openssl.o apps/openssl | awk '/^\$\{LDCMD/{f=1} f{print} f&&!/\\$/{exit}' \
        | sed -e 's#\${LDCMD:-musl-gcc}#musl-gcc#' -e "s#-L\.  #-L$SH/lib '-Wl,-rpath,\$ORIGIN/../lib' #" \
              -e "s#-o apps/openssl#-o $SH/openssl.bin#" > "$SH/osl.sh" && sh "$SH/osl.sh")
    # git: https 도우미(remote-curl.c, http.c, http-walker.c)를 -fPIC로 다시 컴파일해 git-remote-curl.so로 묶고,
    # git은 부른 이름을 보고 그걸 dlopen해요(git-multicall.c). 보통 git 명령은 libcurl·OpenSSL을 올리지 않아요.
    # git-remote-curl.so가 쓰는 git 안의 함수는 git이 내보내요(-u로 끌어오고 --dynamic-list로 내보내기).
    (cd git-2.43.0 && GM="CC=musl-gcc prefix=/usr NO_OPENSSL=1 CURLDIR=$SYS/usr NO_EXPAT=1 NO_GETTEXT=1 NO_TCLTK=1 NO_PERL=1 \
        NO_PYTHON=1 NO_ICONV=1 NO_REGEX=NeedsStartEnd NO_INSTALL_HARDLINKS=1" \
        && for o in remote-curl http http-walker; do
            eval "$(make -n $GM CFLAGS="-Os -fPIC -I$SYS/usr/include" -W $o.c $o.o 2>/dev/null | sed -e ':a' -e '/\\$/N; s/\\\n//; ta' \
                | grep -- "-o $o.o " | head -n 1 | sed -e 's/^echo[^;]*;//' -e "s#-o $o.o #-o $SH/$o.pic.o #" -e 's#-MF [^ ]* -MQ [^ ]* -MMD -MP##')"
        done \
        && objcopy --redefine-sym cmd_main=remote_curl_cmd_main "$SH/remote-curl.pic.o" \
        && musl-gcc -shared -o "$SH/git-remote-curl.so" "$SH/remote-curl.pic.o" "$SH/http.pic.o" "$SH/http-walker.pic.o" \
            -L"$SH/lib" -l:libcurl.so.4 -l:libz.so.1 '-Wl,-rpath,$ORIGIN' \
        && nm -D --undefined-only "$SH/git-remote-curl.so" | awk '{print $2}' | sort -u \
            | grep -v -E '^(curl_|_ITM_|__gmon_start__|__cxa_finalize|_Jv_)' > "$SH/plug.txt" \
        && { echo "{"; sed 's/$/;/' "$SH/plug.txt"; echo "};"; } > "$SH/dynlist.txt" \
        && objcopy --redefine-sym cmd_main=git_cmd_main git.o "$SH/git.o" \
        && musl-gcc -Os -c -o "$SH/multicall.o" "$HERE/src/git-multicall.c" \
        && musl-gcc -Os -no-pie $(sed 's/^/-Wl,-u,/' "$SH/plug.txt" | tr '\n' ' ') -o "$SH/git.bin" "$SH/git.o" "$SH/multicall.o" \
            $(make -n $GM -W git.o git 2>/dev/null | sed -e ':a' -e '/\\$/N; s/\\\n//; ta' | grep -- '-o git ' \
                | tr -s ' \t' '\n' | grep '^builtin/.*\.o$' | tr '\n' ' ') \
            common-main.o libgit.a xdiff/lib.a reftable/libreftable.a libgit.a -L"$SH/lib" -l:libz.so.1 -lpthread -lrt \
            -Wl,--dynamic-list="$SH/dynlist.txt" '-Wl,-rpath,$ORIGIN/../lib')
    for b in python3 openssl curl git; do strip -o "$HERE/bin/$b" "$SH/$b.bin"; done
    mkdir -p "$HERE/bin/lib"
    for l in libcrypto.so.3 libssl.so.3 libcurl.so.4 libz.so.1; do strip --strip-unneeded -o "$HERE/bin/lib/$l" "$SH/lib/$l"; done
    strip --strip-unneeded -o "$HERE/bin/lib/git-remote-curl.so" "$SH/git-remote-curl.so"
    rm -f "$HERE/bin/git-remote-http"
}

build_strace() {
    # (48단계) strace: 프로그램이 부르는 시스템 호출을 보여 줘요(ptrace). 시험 이미지와 pkg 패키지(ports/strace)에만 넣어요.
    # 커널 헤더는 소스에 함께 든 것(bundled)을 쓰고, 32비트 프로그램 해석(mpers)과 스택 추적은 빼요.
    fetch strace_6.8.orig.tar.xz $UB/main/s/strace/strace_6.8.orig.tar.xz \
        ba6950a96824cdf93a584fa04f0a733896d2a6bc5f0ad9ffe505d9b41e970149
    rm -rf strace-6.8 && tar xJf strace_6.8.orig.tar.xz && cd strace-6.8
    CC=musl-gcc CPPFLAGS="-idirafter $KH" CFLAGS="-Os -ffunction-sections -fdata-sections" LDFLAGS="-static -Wl,--gc-sections" \
        ./configure --prefix=/usr --enable-mpers=no --enable-bundled=yes --disable-gcc-Werror \
        --without-libunwind --without-libdw --without-libiberty --without-libselinux > /dev/null
    make -j"$(nproc)" > /dev/null
    strip -o "$HERE/bin/strace" src/strace
    cd "$WORK"
}

mkdir -p "$HERE/man"
for p in ${@:-bash nano mandoc sudo dropbear sftp curl certs tlsd git python coreutils openssl shared strace}; do
    echo "== $p"
    "build_$p"
done
ls -l "$HERE/bin"
