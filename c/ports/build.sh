#!/bin/sh
# (20단계) bash, nano, man(mandoc), sudo를 musl로 정적 링크해서 만들어요.
# 이 폴더의 bin/ 파일들은 이 스크립트로 만든 거예요. 그대로 써도 되고, 직접 다시 만들어도 돼요.
#
#   sh c/ports/build.sh            (musl-gcc, make, xz, wget 또는 curl, 리눅스 커널 헤더가 필요해요)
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

mkdir -p "$HERE/man"
for p in ${@:-bash nano mandoc sudo}; do
    echo "== $p"
    "build_$p"
done
ls -l "$HERE/bin"
