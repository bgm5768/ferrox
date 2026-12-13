#!/bin/sh
# pigz 2.8(병렬 gzip)을 zlib 1.3.1과 함께 musl로 정적 링크해서 다시 만들어요. (13단계)
# 이 폴더의 pigz 파일은 이 스크립트로 만든 거예요. 그대로 써도 되고, 직접 다시 만들어도 돼요.
#
#   sh c/pigz/build.sh            (musl-gcc, make, xz, wget 또는 curl이 필요해요)
#
# 소스는 고치지 않은 공식 배포 파일이에요. 받는 곳이 막혀 있으면 다음 곳을 써요. SHA-256이 아래 값과 같아야 해요.
#   pigz: zlib.net/pigz (2.8의 tar.gz) 대신 우분투 보관소의 pigz_2.8.orig.tar.xz (작성자가 낸 파일 그대로)
#   zlib: zlib.net 또는 작성자의 GitHub 배포 페이지
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
PIGZ_SHA=bec34f9d61e28b9b069da9efd53e73d22cd207a4798ed664832dc9b17aa486aa
ZLIB_SHA=9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23
WORK=${TMPDIR:-/tmp}/my_os-pigz
mkdir -p "$WORK"
cd "$WORK"
get() {
    out=$1; shift
    [ -f "$out" ] && return 0
    for url in "$@"; do
        (wget -O "$out" "$url" || curl -fL -o "$out" "$url") && return 0 || rm -f "$out"
    done
}
get pigz_2.8.orig.tar.xz http://archive.ubuntu.com/ubuntu/pool/universe/p/pigz/pigz_2.8.orig.tar.xz
get zlib-1.3.1.tar.gz https://zlib.net/zlib-1.3.1.tar.gz https://github.com/madler/zlib/releases/download/v1.3.1/zlib-1.3.1.tar.gz
echo "$PIGZ_SHA  pigz_2.8.orig.tar.xz" | sha256sum -c -
echo "$ZLIB_SHA  zlib-1.3.1.tar.gz" | sha256sum -c -
rm -rf pigz-2.8 zlib-1.3.1 zinst
tar xJf pigz_2.8.orig.tar.xz
tar xzf zlib-1.3.1.tar.gz
(cd zlib-1.3.1 && CC=musl-gcc ./configure --static --prefix="$WORK/zinst" > /dev/null && make -j"$(nproc)" > /dev/null && make install > /dev/null)
cd pigz-2.8
make CC=musl-gcc CFLAGS="-O2 -I$WORK/zinst/include" LDFLAGS="-static -s -L$WORK/zinst/lib" -j"$(nproc)" > /dev/null
cp pigz "$HERE/pigz"
echo "done: $HERE/pigz ($(wc -c < pigz) bytes)"
