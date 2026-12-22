#!/usr/bin/env python3
"""(41단계) 시간대 자료(IANA tzdata, 공개 영역)를 c/zoneinfo/zoneinfo.bin 한 파일로 묶어요.

build.rs가 이 파일을 풀어 램디스크의 /usr/share/zoneinfo에 넣어요. 저장소에 파일 수백 개와 심볼릭 링크를
두지 않으려고(윈도우에서 링크가 깨져요) 한 파일로 묶었어요.

    python3 tools/mkzoneinfo.py [/usr/share/zoneinfo]

모양: b"FXZONE1\\n", 항목 수(u32), 항목마다 경로 길이(u16) 경로 종류(u8: 0 파일, 1 링크) 길이(u32) 내용.
right/·posix/(윤초판·같은 것), 원본 tzdata.zi, 윤초 목록, localtime 링크는 뺐어요.
"""
import os, struct, sys

SKIP_DIRS = {"right", "posix"}
SKIP_FILES = {"tzdata.zi", "leap-seconds.list", "leapseconds", "localtime"}


def main():
    src = sys.argv[1] if len(sys.argv) > 1 else "/usr/share/zoneinfo"
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    out = os.path.join(root, "c", "zoneinfo", "zoneinfo.bin")
    items = []
    for dirpath, dirnames, filenames in os.walk(src):
        rel = os.path.relpath(dirpath, src)
        if rel == ".":
            dirnames[:] = sorted(d for d in dirnames if d not in SKIP_DIRS)
        else:
            dirnames.sort()
        for name in sorted(filenames):
            if rel == "." and name in SKIP_FILES:
                continue
            path = name if rel == "." else rel + "/" + name
            full = os.path.join(dirpath, name)
            if os.path.islink(full):
                target = os.readlink(full)
                if target.startswith("/"):
                    raise SystemExit("absolute link %s -> %s" % (path, target))
                items.append((path, 1, target.encode()))
            else:
                items.append((path, 0, open(full, "rb").read()))
    data = bytearray(b"FXZONE1\n" + struct.pack("<I", len(items)))
    for path, kind, body in items:
        p = path.encode()
        data += struct.pack("<H", len(p)) + p + struct.pack("<BI", kind, len(body)) + body
    os.makedirs(os.path.dirname(out), exist_ok=True)
    open(out, "wb").write(data)
    files = sum(1 for i in items if i[1] == 0)
    print("%s: %d files, %d links, %d bytes" % (out, files, len(items) - files, len(data)))


if __name__ == "__main__":
    main()
