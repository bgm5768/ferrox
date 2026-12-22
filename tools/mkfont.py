#!/usr/bin/env python3
"""(37단계) 한글 화면용 글꼴과 글자 폭 표를 만들어요.

    python3 tools/mkfont.py UNIFONT.hex [UNIFONT_ALL.hex] [--musl MUSL_SRC_DIR]

만드는 것
  kernel/src/unifont.bin       GNU Unifont 15.1.01의 글자 모양(평면 0 전부 + 평면 1의 그림 글자 일부)
  kernel/src/wcwidth_table.rs  musl 1.2.4의 wcwidth 표(--musl을 줄 때만). 리눅스 프로그램(bash, readline,
                               coreutils)이 글자 폭을 musl로 재니까, 콘솔도 똑같은 표로 칸을 세야 커서가 안 어긋나요.

UNIFONT.hex는 Ubuntu의 unifont 패키지(1:15.1.01) 안의 /usr/share/unifont/unifont.hex예요.
UNIFONT_ALL.hex(같은 패키지의 unifont_all.hex)를 주면 평면 1의 그림 글자(U+1F000~1FAFF)도 넣어요.
musl 소스는 Ubuntu의 musl_1.2.4.orig.tar.gz를 풀어서 그 폴더를 줘요(src/ctype/nonspacing.h, wide.h를 읽어요).

unifont.bin 모양(모든 수는 리틀 엔디언)
  0   8바이트  b"FXFONT01"
  8   u32     쪽 수 P
  12  u16 x 512  쪽 번호표: 글자 번호 >> 8 (U+0000~1FFFF)마다 쪽 번호, 0xffff면 글자가 하나도 없는 쪽
  ..  u32 x 256 x P  쪽마다 글자 256개의 자리: 0이면 글자 없음, 아니면 (모양 위치 << 1) | 넓은 글자(16픽셀)
  ..  모양들: 좁은 글자 16바이트(한 줄 1바이트), 넓은 글자 32바이트(한 줄 2바이트, 왼쪽 바이트 먼저)
모양 위치는 모양들이 시작하는 곳부터 센 바이트 수예요(0번 자리는 비워 두려고 첫 2바이트를 건너뛰어요).
"""

import os
import re
import struct
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PAGES = 0x200          # U+0000 ~ U+1FFFF
PLANE1 = (0x1F000, 0x1FAFF)


def read_hex(path, keep):
    glyphs = {}
    with open(path) as f:
        for line in f:
            line = line.strip()
            if not line or line.startswith("#"):
                continue
            cp, bits = line.split(":")
            cp = int(cp, 16)
            if not keep(cp):
                continue
            if len(bits) not in (32, 64):
                continue
            glyphs[cp] = bytes.fromhex(bits)
    return glyphs


def make_font(bmp_hex, all_hex):
    # 평면 0: 사용자 영역(U+E000~F8FF)은 빼요(Unifont의 hex에는 원래 없지만 혹시 몰라서).
    glyphs = read_hex(bmp_hex, lambda c: c < 0x10000 and not (0xE000 <= c <= 0xF8FF))
    if all_hex:
        glyphs.update(read_hex(all_hex, lambda c: PLANE1[0] <= c <= PLANE1[1]))
    page_of = [0xFFFF] * PAGES
    pages = []
    data = bytearray(b"\0\0")
    for page in range(PAGES):
        cps = [c for c in range(page << 8, (page + 1) << 8) if c in glyphs]
        if not cps:
            continue
        slots = [0] * 256
        for c in cps:
            g = glyphs[c]
            slots[c & 0xFF] = (len(data) << 1) | (1 if len(g) == 32 else 0)
            data += g
        page_of[page] = len(pages)
        pages.append(slots)
    out = bytearray(b"FXFONT01")
    out += struct.pack("<I", len(pages))
    out += struct.pack("<%dH" % PAGES, *page_of)
    for slots in pages:
        out += struct.pack("<256I", *slots)
    out += data
    path = os.path.join(ROOT, "kernel", "src", "unifont.bin")
    with open(path, "wb") as f:
        f.write(out)
    wide = sum(1 for g in glyphs.values() if len(g) == 32)
    print("%s: %d glyphs (%d wide), %d pages, %d bytes" % (path, len(glyphs), wide, len(pages), len(out)))


def read_table(path):
    text = open(path).read()
    return [int(x) for x in re.findall(r"\d+", text)]


def make_width(musl):
    ctype = os.path.join(musl, "src", "ctype")
    nonspacing = read_table(os.path.join(ctype, "nonspacing.h"))
    wide = read_table(os.path.join(ctype, "wide.h"))
    path = os.path.join(ROOT, "kernel", "src", "wcwidth_table.rs")

    def arr(name, values):
        lines = []
        for i in range(0, len(values), 24):
            lines.append("    " + ", ".join(str(v) for v in values[i:i + 24]) + ",")
        return "pub static %s: [u8; %d] = [\n%s\n];\n" % (name, len(values), "\n".join(lines))

    with open(path, "w") as f:
        f.write("//! (37단계) musl 1.2.4의 wcwidth 표(src/ctype/nonspacing.h, wide.h)를 그대로 옮긴 것.\n")
        f.write("//! tools/mkfont.py가 만들었어요. 손으로 고치지 마세요. musl은 MIT 라이선스예요(kernel/src/WCWIDTH-LICENSE.txt).\n\n")
        f.write(arr("NONSPACING", nonspacing))
        f.write("\n")
        f.write(arr("WIDE", wide))
    print("%s: nonspacing %d, wide %d bytes" % (path, len(nonspacing), len(wide)))


def main():
    args = sys.argv[1:]
    musl = None
    if "--musl" in args:
        i = args.index("--musl")
        musl = args[i + 1]
        del args[i:i + 2]
    if not args:
        print(__doc__)
        sys.exit(2)
    make_font(args[0], args[1] if len(args) > 1 else None)
    if musl:
        make_width(musl)


if __name__ == "__main__":
    main()
