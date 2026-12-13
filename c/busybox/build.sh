#!/bin/sh
# busybox 1.36.1을 musl로 정적 링크해서 다시 만들어요. (12단계)
# 이 폴더의 busybox 파일은 이 스크립트로 만든 거예요. 그대로 써도 되고, 직접 다시 만들어도 돼요.
#
#   sh c/busybox/build.sh            (musl-gcc, make, bzip2, wget 또는 curl이 필요해요)
#
# 소스: busybox 공식 1.36.1 압축 파일. busybox.net이 막혀 있으면 우분투 보관소의 같은 파일을 써요.
# 두 곳 모두 SHA-256이 아래 값과 같아야 해요.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
SHA=b8cc24c9574d809e7279c3be349795c5d5ceb6fdf19ca709f80cde50e47de314
WORK=${TMPDIR:-/tmp}/my_os-busybox
mkdir -p "$WORK"
cd "$WORK"
if [ ! -f busybox-1.36.1.tar.bz2 ]; then
    for url in https://busybox.net/downloads/busybox-1.36.1.tar.bz2 \
               http://archive.ubuntu.com/ubuntu/pool/main/b/busybox/busybox_1.36.1.orig.tar.bz2; do
        (wget -O busybox-1.36.1.tar.bz2 "$url" || curl -fL -o busybox-1.36.1.tar.bz2 "$url") && break || rm -f busybox-1.36.1.tar.bz2
    done
fi
echo "$SHA  busybox-1.36.1.tar.bz2" | sha256sum -c -
rm -rf busybox-1.36.1
tar xjf busybox-1.36.1.tar.bz2
cd busybox-1.36.1
cp "$HERE/busybox.config" .config
make CC=musl-gcc oldconfig < /dev/null > /dev/null
make CC=musl-gcc -j"$(nproc)"
cp busybox "$HERE/busybox"
echo "done: $HERE/busybox ($(wc -c < busybox) bytes)"
