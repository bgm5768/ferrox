#!/usr/bin/env python3
"""my_os 패키지 도구 (9단계). 내 컴퓨터에서 돌아요(파이썬 3, 표준 라이브러리만).

    python3 tools/pkgtool.py all                  packages/의 모든 조리법으로 패키지를 만들고 repo/INDEX까지 만들기
    python3 tools/pkgtool.py build packages/calc  패키지 하나 만들기 (--out 폴더, --version 1.2.0 으로 버전 바꾸기)
    python3 tools/pkgtool.py index repo           repo 폴더의 .mpk들로 INDEX 다시 만들기
    python3 tools/pkgtool.py inspect repo/calc-1.0.0.mpk   패키지 안 보기 + CRC 검사
    python3 tools/pkgtool.py serve repo           패키지 서버 띄우기 (127.0.0.1:8080, QEMU 안에서는 10.0.2.2:8080)

먼저 맨 위 폴더에서 `cargo build`를 한 번 해 두세요. 패키지에 넣을 사용자 프로그램
(user/target/x86_64-my_os/release/의 fortune, calc ...)이 그때 만들어져요.

패키지 파일(.mpk) 형식은 OS 쪽 user/src/bin/pkg/format.rs와 똑같아야 해요. (숫자는 리틀 엔디언)
    "MYOSPKG1" | 형식 버전 u16=1 | 항목 수 u16 | 몸통 길이 u32 | 몸통 CRC-32 u32 | 예비 u32=0
    몸통 = 항목들: 경로 길이 u8 | 경로 | 내용 길이 u32 | 내용   (첫 항목은 언제나 MANIFEST)

조리법(packages/<이름>/package.txt) 모양:
    name: fortune
    version: 1.0.0
    description: prints a random saying
    depends: sayings>=1.0
    file: bin/fortune <- @fortune            @이름 = 빌드한 사용자 프로그램
    file: share/doc/fortune.txt <- doc.txt   그 밖 = 조리법 폴더 기준 파일
"""

import hashlib
import http.server
import os
import re
import struct
import sys
import zlib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
USER_BIN = os.path.join(ROOT, "user", "target", "x86_64-my_os", "release")
MAGIC = b"MYOSPKG1"
NAME_RE = re.compile(r"^[a-z0-9][a-z0-9-]{0,19}$")
PART_RE = re.compile(r"^[A-Za-z0-9._-]{1,27}$")
DEP_RE = re.compile(r"^[a-z0-9][a-z0-9-]{0,19}(>=\d+(\.\d+){0,3})?$")


def fail(msg):
    print("pkgtool: " + msg, file=sys.stderr)
    sys.exit(1)


def valid_path(path):
    """OS의 format::valid_path와 같은 규칙. 여기서 먼저 걸러야 OS에서 거절당하지 않아요."""
    if not path or path.startswith("/") or path == "var" or path.startswith("var/") or len(path) > 120:
        return False
    return all(p not in (".", "..") and PART_RE.match(p) for p in path.split("/"))


def read_recipe(folder):
    path = os.path.join(folder, "package.txt")
    if not os.path.exists(path):
        fail("%s: no package.txt" % folder)
    info = {"depends": "", "description": "", "files": []}
    for n, line in enumerate(open(path, encoding="utf-8"), 1):
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        key, _, value = line.partition(":")
        key, value = key.strip(), value.strip()
        if key == "file":
            dest, arrow, src = value.partition("<-")
            if not arrow:
                fail("%s:%d: write  file: DEST <- SOURCE" % (path, n))
            info["files"].append((dest.strip(), src.strip()))
        elif key in ("name", "version", "description", "depends"):
            info[key] = value
        else:
            fail("%s:%d: unknown key '%s'" % (path, n, key))
    for key in ("name", "version"):
        if key not in info:
            fail("%s: missing '%s:'" % (path, key))
    if not NAME_RE.match(info["name"]):
        fail("%s: bad name '%s' (lowercase letters, digits, '-', up to 20)" % (path, info["name"]))
    if not re.match(r"^\d+(\.\d+){0,3}$", info["version"]):
        fail("%s: bad version '%s' (like 1.0.0)" % (path, info["version"]))
    deps = [d.replace(" ", "") for d in info["depends"].split(",") if d.strip()]
    for d in deps:
        if not DEP_RE.match(d):
            fail("%s: bad dependency '%s' (like sayings or sayings>=1.0)" % (path, d))
    info["depends"] = ",".join(deps)
    if "|" in info["description"] or "\n" in info["description"]:
        fail("%s: the description may not contain '|'" % path)
    return info


def build(folder, out_dir, version=None):
    info = read_recipe(folder)
    if version:
        info["version"] = version
    manifest = "name: %s\nversion: %s\ndescription: %s\ndepends: %s\n" % (
        info["name"], info["version"], info["description"], info["depends"])
    entries = [("MANIFEST", manifest.encode())]
    for dest, src in info["files"]:
        if not valid_path(dest):
            fail("%s: unsafe or invalid install path '%s'" % (folder, dest))
        if src.startswith("@"):
            src_path = os.path.join(USER_BIN, src[1:])
            if not os.path.exists(src_path):
                fail("%s: user program '%s' is not built. run `cargo build` in %s first" % (folder, src[1:], ROOT))
        else:
            src_path = os.path.join(folder, src)
        entries.append((dest, open(src_path, "rb").read()))
    body = b""
    for path, data in entries:
        p = path.encode()
        body += struct.pack("<B", len(p)) + p + struct.pack("<I", len(data)) + data
    header = MAGIC + struct.pack("<HHIII", 1, len(entries), len(body), zlib.crc32(body), 0)
    os.makedirs(out_dir, exist_ok=True)
    out = os.path.join(out_dir, "%s-%s.mpk" % (info["name"], info["version"]))
    with open(out, "wb") as f:
        f.write(header + body)
    print("built %-24s %6d bytes, %d files" % (os.path.basename(out), len(header) + len(body), len(entries) - 1))
    return out


def unpack(data):
    """OS의 format::unpack과 같은 검사. (manifest dict, [(path, bytes)])"""
    if len(data) < 24 or data[:8] != MAGIC:
        raise ValueError("not a my_os package")
    version, count, body_len, crc, _ = struct.unpack("<HHIII", data[8:24])
    if version != 1:
        raise ValueError("format version %d" % version)
    body = data[24:]
    if len(body) != body_len:
        raise ValueError("body length %d, header says %d" % (len(body), body_len))
    if zlib.crc32(body) != crc:
        raise ValueError("CRC-32 mismatch (header %08x, body %08x)" % (crc, zlib.crc32(body)))
    at, entries = 0, []
    for _ in range(count):
        n = body[at]
        path = body[at + 1:at + 1 + n].decode()
        at += 1 + n
        (size,) = struct.unpack("<I", body[at:at + 4])
        entries.append((path, body[at + 4:at + 4 + size]))
        at += 4 + size
    if not entries or entries[0][0] != "MANIFEST":
        raise ValueError("first entry is not MANIFEST")
    manifest = {}
    for line in entries[0][1].decode().splitlines():
        k, _, v = line.partition(":")
        manifest[k.strip()] = v.strip()
    return manifest, entries[1:]


def version_key(v):
    return [int(x) for x in v.split(".")]


def index(repo):
    """repo 폴더의 .mpk를 모두 열어 INDEX를 만들어요. 이름이 같으면 가장 높은 버전만 적어요."""
    best = {}
    for name in sorted(os.listdir(repo)):
        if not name.endswith(".mpk"):
            continue
        data = open(os.path.join(repo, name), "rb").read()
        try:
            m, files = unpack(data)
        except ValueError as e:
            fail("%s: %s" % (name, e))
        row = (m["name"], m["version"], name, len(data), hashlib.sha256(data).hexdigest(), m.get("depends", ""),
               m.get("description", ""))
        old = best.get(m["name"])
        if old is None or version_key(row[1]) > version_key(old[1]):
            best[m["name"]] = row
    lines = ["# my_os package index, made by tools/pkgtool.py. one package per line:",
             "# name|version|file|size|sha256|depends|description"]
    lines += ["|".join(str(x) for x in best[k]) for k in sorted(best)]
    with open(os.path.join(repo, "INDEX"), "w") as f:
        f.write("\n".join(lines) + "\n")
    print("wrote %s with %d packages" % (os.path.join(repo, "INDEX"), len(best)))


def inspect(path):
    data = open(path, "rb").read()
    try:
        m, files = unpack(data)
    except ValueError as e:
        fail("%s: %s" % (path, e))
    print("%s: %d bytes, CRC-32 ok, sha256 %s" % (path, len(data), hashlib.sha256(data).hexdigest()))
    for k, v in m.items():
        print("  %-12s %s" % (k + ":", v))
    for p, d in files:
        print("  /disk/%-30s %7d bytes" % (p, len(d)))


def serve(repo, host, port):
    """패키지 서버: repo 폴더를 HTTP로 내보내는 것뿐이에요.
    127.0.0.1에만 붙어서 내 컴퓨터 밖에서는 안 보여요. QEMU 사용자 네트워크에서는 OS가
    10.0.2.2로 부르면 QEMU가 내 컴퓨터의 127.0.0.1로 이어 줘요."""
    repo = os.path.abspath(repo)
    if not os.path.exists(os.path.join(repo, "INDEX")):
        fail("%s has no INDEX. run: python3 tools/pkgtool.py all" % repo)

    class Handler(http.server.SimpleHTTPRequestHandler):
        protocol_version = "HTTP/1.0"  # 다 보내면 연결을 닫아요(OS의 pkg가 그걸 끝으로 봐요).

        def __init__(self, *a, **kw):
            super().__init__(*a, directory=repo, **kw)

        def log_message(self, fmt, *args):
            sys.stderr.write("[pkg-server] %s %s\n" % (self.address_string(), fmt % args))

    server = http.server.ThreadingHTTPServer((host, port), Handler)
    print("serving %s at http://%s:%d/  (inside QEMU: pkg repo 10.0.2.2 %d)" % (repo, host, port, port), flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


def main():
    args = sys.argv[1:]
    opts = {}
    for flag in ("--out", "--version", "--port", "--host"):
        if flag in args:
            i = args.index(flag)
            opts[flag] = args[i + 1]
            del args[i:i + 2]
    if not args:
        print(__doc__)
        sys.exit(2)
    cmd, rest = args[0], args[1:]
    out = opts.get("--out", os.path.join(ROOT, "repo"))
    if cmd == "build":
        for folder in rest:
            build(folder, out, opts.get("--version"))
    elif cmd == "index":
        index(rest[0] if rest else out)
    elif cmd == "all":
        pk = os.path.join(ROOT, "packages")
        for name in sorted(os.listdir(pk)):
            if os.path.isdir(os.path.join(pk, name)):
                build(os.path.join(pk, name), out)
        index(out)
    elif cmd == "inspect":
        for p in rest:
            inspect(p)
    elif cmd == "serve":
        serve(rest[0] if rest else out, opts.get("--host", "127.0.0.1"), int(opts.get("--port", "8080")))
    else:
        print(__doc__)
        sys.exit(2)


if __name__ == "__main__":
    main()
