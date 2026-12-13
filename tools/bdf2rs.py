import sys
src, dst = sys.argv[1], sys.argv[2]
glyphs = {}
enc = None; bitmap = None; bbx = None
for line in open(src, encoding="latin-1"):
    p = line.split()
    if not p: continue
    if p[0] == "ENCODING": enc = int(p[1])
    elif p[0] == "BBX": bbx = list(map(int, p[1:]))
    elif p[0] == "BITMAP": bitmap = []
    elif p[0] == "ENDCHAR":
        w, h, xo, yo = bbx
        assert w == 8 and h == 16 and xo == 0 and yo == -4, (enc, bbx)
        glyphs[enc] = [int(x, 16) for x in bitmap]; bitmap = None
    elif bitmap is not None: bitmap.append(p[0])
assert len(glyphs) == 256 and all(len(g) == 16 for g in glyphs.values())
out = []
out.append("//! 8x16 비트맵 글꼴 (코드 페이지 437 배치, 글자 256개).\n//!\n")
out.append("//! 출처: Spleen 2.1.0 (spleen-8x16-ibm-437.bdf), Copyright (c) 2018-2024, Frederic Cambus.\n")
out.append("//! BSD 2-Clause 라이선스. 전문은 이 폴더의 FONT-LICENSE.txt에 있어요.\n//!\n")
out.append("//! 글자 하나는 16바이트예요. 1바이트가 한 줄(가로 8픽셀)이고, 맨 왼쪽 픽셀이 가장 높은 비트(0x80)예요.\n")
out.append("//! 코드 페이지 437은 옛 PC(VGA 글자 모드)의 글자 배치라서, 6단계까지 쓰던 0xc4(가로줄)와\n")
out.append("//! 0xfe(■) 같은 번호를 그대로 쓸 수 있어요. 이 파일은 tools/bdf2rs.py로 만들었어요.\n\n")
out.append("pub const WIDTH: usize = 8;\npub const HEIGHT: usize = 16;\n\n")
out.append("pub static FONT: [[u8; HEIGHT]; 256] = [\n")
for i in range(256):
    out.append("    [" + ", ".join("0x%02x" % b for b in glyphs[i]) + "], // 0x%02x\n" % i)
out.append("];\n")
open(dst, "w").write("".join(out))
