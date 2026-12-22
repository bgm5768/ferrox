#!/usr/bin/env python3
"""my_os 패키지 도구 (9단계, 10단계에서 서명 추가). 내 컴퓨터에서 돌아요(파이썬 3, 표준 라이브러리만).

    python3 tools/pkgtool.py keygen NAME          서명 키 한 쌍 만들기 (10단계)
    python3 tools/pkgtool.py all                  packages/의 모든 조리법으로 패키지를 만들고 서명하고 repo/INDEX까지 만들기
    python3 tools/pkgtool.py build packages/calc  패키지 하나 만들고 서명 (--out 폴더, --version 1.2.0 으로 버전 바꾸기)
    python3 tools/pkgtool.py ports                (39단계) ports/의 큰 프로그램(python, git, curl ...)을 패키지로, repo-ports/에
                                                  핵심판에서 pkg install python 하려고 만들어요. 이름을 주면 그것만(ports python git)
    python3 tools/pkgtool.py index repo           repo 폴더의 .mpk들로 INDEX를 다시 만들고 서명
    python3 tools/pkgtool.py sign FILE...         파일 하나하나에 서명(FILE.sig)만 다시 하기
    python3 tools/pkgtool.py verify repo          INDEX, 패키지, 서명을 모두 검사 (FILE...을 줘도 돼요)
    python3 tools/pkgtool.py inspect repo/calc-1.0.0.mpk   패키지 안 보기 + CRC + 서명 검사
    python3 tools/pkgtool.py keys                 내 공개 키와 비밀 키 목록
    python3 tools/pkgtool.py selftest             Ed25519 구현을 RFC 8032 시험 값으로 검사
    python3 tools/pkgtool.py serve repo           패키지 서버 띄우기 (127.0.0.1:8080, QEMU 안에서는 10.0.2.2:8080)

먼저 맨 위 폴더에서 `cargo build`를 한 번 해 두세요. 패키지에 넣을 사용자 프로그램
(user/target/x86_64-my_os/release/의 fortune, calc ...)이 그때 만들어져요.

서명 키 (10단계, 자세한 건 README의 "패키지 서명")
    비밀 키  ~/.config/my_os/keys/NAME.secret   서명할 때만 써요. 남에게 주지 말고, 저장소나 zip에 넣지 마세요.
    공개 키  keys/NAME.pub (이 프로젝트 안)      `cargo build`가 OS 이미지의 /etc/pkg/keys/에 구워 넣어요.
    서명할 키 고르기: --key NAME(여러 번 줄 수 있어요) > 환경 변수 MYOS_PKG_KEY > 비밀 키가 하나뿐이면 그것.
    --unsigned 를 주면 서명하지 않아요(시험용. OS는 서명 없는 색인과 패키지를 거절해요).
    폴더를 바꾸려면 환경 변수 MYOS_SECRET_DIR(비밀 키), MYOS_PKG_KEYS(공개 키)를 쓰세요.

패키지 파일(.mpk) 형식은 OS 쪽 user/src/bin/pkg/format.rs와 똑같아야 해요. (숫자는 리틀 엔디언)
    "MYOSPKG1" | 형식 버전 u16=1 | 항목 수 u16 | 몸통 길이 u32 | 몸통 CRC-32 u32 | 예비 u32=0
    몸통 = 항목들: 경로 길이 u8 | 경로 | 내용 길이 u32 | 내용   (첫 항목은 언제나 MANIFEST)
서명 파일(FILE.sig) 형식은 OS 쪽 user/src/bin/pkg/sign.rs와 똑같아야 해요.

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
import time
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import myos_ed25519 as ed25519  # noqa: E402  (같은 tools/ 폴더)

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
USER_BIN = os.path.join(ROOT, "user", "target", "x86_64-my_os", "release")
MAGIC = b"MYOSPKG1"
NAME_RE = re.compile(r"^[a-z0-9][a-z0-9-]{0,19}$")
PART_RE = re.compile(r"^[A-Za-z0-9._-]{1,27}$")
DEP_RE = re.compile(r"^[a-z0-9][a-z0-9-]{0,19}(>=\d+(\.\d+){0,3})?$")

# --- 서명 (10단계) ---
PUBLIC_DIR = os.environ.get("MYOS_PKG_KEYS") or os.path.join(ROOT, "keys")
SECRET_DIR = os.environ.get("MYOS_SECRET_DIR") or os.path.join(os.path.expanduser("~"), ".config", "my_os", "keys")
# 서명하는 메시지 = 문맥 + 파일 내용. 문맥이 달라서, 패키지에 한 서명을 색인의 서명으로 돌려쓸 수 없어요.
# OS의 sign.rs와 한 글자도 다르면 안 돼요.
CONTEXT_INDEX = b"my_os signed INDEX v1\0"
CONTEXT_PACKAGE = b"my_os signed package v1\0"
KEY_NAME_RE = re.compile(r"^[a-z0-9][a-z0-9-]{0,19}$")

OPTS = {}  # main()이 채워요: 명령줄 선택 사항


def fail(msg):
    print("pkgtool: " + msg, file=sys.stderr)
    sys.exit(1)


# ---------------------------------------------------------------------------
# 키와 서명 (10단계)
# ---------------------------------------------------------------------------

def key_id(public):
    """공개 키의 이름표: SHA-256 지문의 앞 8바이트를 16진수 16글자로. OS도 똑같이 계산해요."""
    return hashlib.sha256(public).hexdigest()[:16]


def read_fields(path, first_line):
    """'키: 값' 줄들을 dict로. 첫 줄이 first_line으로 시작해야 해요."""
    lines = open(path, encoding="utf-8").read().splitlines()
    if not lines or not lines[0].startswith(first_line):
        fail("%s: not a %s file" % (path, first_line))
    out = {}
    for line in lines[1:]:
        k, _, v = line.partition(":")
        if k.strip() and not k.startswith("#"):
            out[k.strip()] = v.strip()
    return out


def keygen(name):
    if not KEY_NAME_RE.match(name):
        fail("bad key name '%s' (lowercase letters, digits, '-', up to 20)" % name)
    secret_path = os.path.join(SECRET_DIR, name + ".secret")
    public_path = os.path.join(PUBLIC_DIR, name + ".pub")
    for path in (secret_path, public_path):
        if os.path.exists(path):
            fail("%s already exists. pick another name (old keys are never overwritten)" % path)
    seed = os.urandom(32)  # 운영 체제의 암호용 난수
    public = ed25519.public_key(seed)
    kid = key_id(public)
    os.makedirs(SECRET_DIR, mode=0o700, exist_ok=True)
    os.makedirs(PUBLIC_DIR, exist_ok=True)
    # 비밀 키는 나만 읽을 수 있게(0600) 새로 만들어요. 이미 있으면 실패해요(O_EXCL).
    fd = os.open(secret_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w") as f:
        f.write("my_os secret key 1\n# KEEP THIS FILE TO YOURSELF. anyone who has it can sign packages your OS trusts.\n"
                "name: %s\nid: %s\nseed: %s\n" % (name, kid, seed.hex()))
    with open(public_path, "w") as f:
        f.write("my_os public key 1\nname: %s\nid: %s\nkey: %s\n" % (name, kid, public.hex()))
    print("made key '%s'  id %s" % (name, kid))
    print("  secret key: %s   (keep it to yourself, back it up)" % secret_path)
    print("  public key: %s" % public_path)
    print("next: cargo build (the OS image will trust this key), then python3 tools/pkgtool.py all")


def load_public(path):
    f = read_fields(path, "my_os public key 1")
    try:
        public = bytes.fromhex(f["key"])
    except (KeyError, ValueError):
        fail("%s: no valid 'key:' line" % path)
    if len(public) != 32 or f.get("id") != key_id(public):
        fail("%s: the id does not match the key" % path)
    return f.get("name", "?"), public


def public_keys():
    """keys/ 폴더의 공개 키들: {id: (이름, 공개 키)}"""
    out = {}
    if os.path.isdir(PUBLIC_DIR):
        for n in sorted(os.listdir(PUBLIC_DIR)):
            if n.endswith(".pub"):
                name, public = load_public(os.path.join(PUBLIC_DIR, n))
                out[key_id(public)] = (name, public)
    return out


def load_secret(spec):
    """--key 값(이름 또는 파일 경로) -> (이름, 비밀 키 seed, 공개 키)"""
    path = spec if os.path.exists(spec) else os.path.join(SECRET_DIR, spec + ".secret")
    if not os.path.exists(path):
        fail("no secret key '%s' (looked for %s). make one: python3 tools/pkgtool.py keygen NAME" % (spec, path))
    f = read_fields(path, "my_os secret key 1")
    try:
        seed = bytes.fromhex(f["seed"])
    except (KeyError, ValueError):
        fail("%s: no valid 'seed:' line" % path)
    if len(seed) != 32:
        fail("%s: the seed must be 32 bytes" % path)
    public = ed25519.public_key(seed)
    if f.get("id") != key_id(public):
        fail("%s: the id does not match the key (the file was edited?)" % path)
    return f.get("name", "?"), seed, public


def signing_keys():
    """서명에 쓸 비밀 키들. --unsigned면 빈 목록."""
    if OPTS.get("--unsigned"):
        return []
    specs = OPTS.get("--key") or [s for s in os.environ.get("MYOS_PKG_KEY", "").split(",") if s]
    if not specs:
        found = sorted(n[:-7] for n in os.listdir(SECRET_DIR) if n.endswith(".secret")) if os.path.isdir(SECRET_DIR) else []
        if len(found) == 1:
            specs = found
        elif not found:
            fail("no signing key yet. make one first:  python3 tools/pkgtool.py keygen mykey\n"
                 "         (or add --unsigned to build without signatures; the OS will refuse them)")
        else:
            fail("you have several secret keys (%s). pick with --key NAME" % ", ".join(found))
    keys = [load_secret(s) for s in specs]
    known = public_keys()
    for name, _, public in keys:
        if key_id(public) not in known:
            print("pkgtool: warning: key '%s' (%s) has no public key in %s, so your OS image will not trust it"
                  % (name, key_id(public), PUBLIC_DIR), file=sys.stderr)
    return keys


def sign_file(path, context, keys):
    """path에 대한 서명 파일 path.sig를 써요(키마다 한 쌍). 키가 없으면 예전 .sig를 지워요."""
    sig_path = path + ".sig"
    if not keys:
        if os.path.exists(sig_path):
            os.remove(sig_path)
        return
    data = open(path, "rb").read()
    lines = ["my_os signature 1", "file: %s" % os.path.basename(path)]
    for name, seed, public in keys:
        lines += ["# signed by %s" % name, "key: %s" % key_id(public), "sig: %s" % ed25519.sign(seed, context + data).hex()]
    with open(sig_path, "w") as f:
        f.write("\n".join(lines) + "\n")


def read_sig(path):
    """서명 파일 -> [(key id, 서명 64바이트)]"""
    lines = open(path, encoding="utf-8").read().splitlines()
    if not lines or lines[0] != "my_os signature 1":
        raise ValueError("not a my_os signature file")
    out, current = [], None
    for line in lines[1:]:
        k, _, v = line.partition(":")
        k, v = k.strip(), v.strip()
        if k == "key":
            current = v
        elif k == "sig":
            if current is None:
                raise ValueError("'sig:' without 'key:'")
            out.append((current, bytes.fromhex(v)))
            current = None
    return out


def check_sig(path, context):
    """서명 검사 결과를 한 줄로. (좋은지, 설명)"""
    sig_path = path + ".sig"
    if not os.path.exists(sig_path):
        return False, "NOT SIGNED (no %s)" % os.path.basename(sig_path)
    try:
        entries = read_sig(sig_path)
    except ValueError as e:
        return False, "%s: %s" % (os.path.basename(sig_path), e)
    known = public_keys()
    data = open(path, "rb").read()
    good, notes = [], []
    for kid, sig in entries:
        if kid not in known:
            notes.append("%s (unknown key)" % kid)
        elif ed25519.verify(known[kid][1], context + data, sig):
            good.append("%s %s" % (known[kid][0], kid))
        else:
            notes.append("%s %s: BAD SIGNATURE" % (known[kid][0], kid))
    if good:
        return True, "signed by " + ", ".join(good) + ("" if not notes else "; also " + ", ".join(notes))
    return False, "no valid signature from keys in %s: %s" % (PUBLIC_DIR, ", ".join(notes) or "empty")


def list_keys():
    print("public keys in %s (the OS image trusts these after cargo build):" % PUBLIC_DIR)
    for kid, (name, _) in public_keys().items():
        print("  %-20s %s" % (name, kid))
    print("secret keys in %s:" % SECRET_DIR)
    if os.path.isdir(SECRET_DIR):
        for n in sorted(os.listdir(SECRET_DIR)):
            if n.endswith(".secret"):
                name, _, public = load_secret(os.path.join(SECRET_DIR, n))
                print("  %-20s %s" % (name, key_id(public)))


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


_C_BUILD = []


def c_build_dir():
    """(39단계) cargo build가 C 프로그램을 만든 폴더(`cargo run -- images list`의 c_build)."""
    if not _C_BUILD:
        import subprocess
        try:
            out = subprocess.run(["cargo", "run", "-q", "--", "images", "list"], cwd=ROOT, capture_output=True, text=True).stdout
            paths = dict(l.split("=", 1) for l in out.splitlines() if "=" in l)
            _C_BUILD.append(paths.get("c_build", ""))
        except OSError:
            _C_BUILD.append("")
    return _C_BUILD[0]


def build(folder, out_dir, version=None, keys=None):
    info = read_recipe(folder)
    if version:
        info["version"] = version
    manifest = "name: %s\nversion: %s\ndescription: %s\ndepends: %s\n" % (
        info["name"], info["version"], info["description"], info["depends"])
    entries = [("MANIFEST", manifest.encode())]
    for dest, src in info["files"]:
        if not valid_path(dest):
            fail("%s: unsafe or invalid install path '%s'" % (folder, dest))
        if src.startswith("@c/"):
            # (39단계) @c/이름 = cargo build가 musl로 만든 C 프로그램(c-build 폴더). 없으면 c/prebuilt/이름.
            src_path = os.path.join(c_build_dir(), src[3:])
            if not os.path.exists(src_path):
                src_path = os.path.join(ROOT, "c", "prebuilt", src[3:])
            if not os.path.exists(src_path):
                fail("%s: C program '%s' is not built. run `cargo build` in %s first" % (folder, src[3:], ROOT))
        elif src.startswith("@"):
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
    keys = signing_keys() if keys is None else keys
    sign_file(out, CONTEXT_PACKAGE, keys)
    print("built %-24s %6d bytes, %d files, %s" % (os.path.basename(out), len(header) + len(body), len(entries) - 1,
                                                   "signed" if keys else "UNSIGNED"))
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


def version_key(v):
    return [int(x) for x in v.split(".")]


def read_serial(path):
    """INDEX의 'serial: N' 줄. 없으면 0."""
    if os.path.exists(path):
        for line in open(path, encoding="utf-8"):
            if line.startswith("serial:"):
                return int(line.split(":", 1)[1])
    return 0


def index(repo, keys=None):
    """repo 폴더의 .mpk를 모두 열어 INDEX를 만들고 서명해요. 이름이 같으면 가장 높은 버전만 적어요.

    serial: 색인의 일련번호. 새 색인은 언제나 예전 것보다 커요(기본은 지금 시각, 초 단위).
    OS는 이미 받은 것보다 작은 번호의 색인을 거절해요. 누가 옛 색인(과 옛 서명)을 다시 내밀어서
    보안 구멍이 있는 옛 버전을 깔게 하는 "되돌리기 공격"을 막으려고요."""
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
    path = os.path.join(repo, "INDEX")
    serial = int(OPTS["--serial"]) if "--serial" in OPTS else max(int(time.time()), read_serial(path) + 1)
    lines = ["# my_os package index, made by tools/pkgtool.py. one package per line:",
             "# name|version|file|size|sha256|depends|description",
             "serial: %d" % serial]
    lines += ["|".join(str(x) for x in best[k]) for k in sorted(best)]
    with open(path, "w") as f:
        f.write("\n".join(lines) + "\n")
    keys = signing_keys() if keys is None else keys
    sign_file(path, CONTEXT_INDEX, keys)
    print("wrote %s with %d packages, serial %d, %s" % (path, len(best), serial,
                                                        "signed by " + ", ".join(k[0] for k in keys) if keys else "UNSIGNED"))


def inspect(path):
    data = open(path, "rb").read()
    try:
        m, files = unpack(data)
    except ValueError as e:
        fail("%s: %s" % (path, e))
    print("%s: %d bytes, CRC-32 ok, sha256 %s" % (path, len(data), hashlib.sha256(data).hexdigest()))
    print("  signature   %s" % check_sig(path, CONTEXT_PACKAGE)[1])
    for k, v in m.items():
        print("  %-12s %s" % (k + ":", v))
    for p, d in files:
        print("  /disk/%-30s %7d bytes" % (p, len(d)))


def verify(targets):
    """저장소 폴더면 INDEX 서명 + 색인의 크기/SHA-256 + 패키지 서명을, 파일이면 그 파일의 서명을 검사해요."""
    bad = 0

    def report(what, ok, text):
        nonlocal bad
        bad += 0 if ok else 1
        print("  [%s] %s: %s" % ("ok" if ok else "BAD", what, text))

    for t in targets:
        if os.path.isdir(t):
            ipath = os.path.join(t, "INDEX")
            report("INDEX", *check_sig(ipath, CONTEXT_INDEX))
            for line in open(ipath, encoding="utf-8"):
                if line.startswith("#") or line.startswith("serial:") or not line.strip():
                    continue
                f = line.rstrip("\n").split("|")
                ppath = os.path.join(t, f[2])
                if not os.path.exists(ppath):
                    report(f[2], False, "missing")
                    continue
                data = open(ppath, "rb").read()
                if len(data) != int(f[3]) or hashlib.sha256(data).hexdigest() != f[4]:
                    report(f[2], False, "size or SHA-256 does not match INDEX")
                    continue
                report(f[2], *check_sig(ppath, CONTEXT_PACKAGE))
        else:
            ctx = CONTEXT_INDEX if os.path.basename(t) == "INDEX" else CONTEXT_PACKAGE
            report(t, *check_sig(t, ctx))
    if bad:
        fail("%d problem(s)" % bad)
    print("all good")


def serve(repo, host, port):
    """패키지 서버: repo 폴더를 HTTP로 내보내는 것뿐이에요.
    127.0.0.1에만 붙어서 내 컴퓨터 밖에서는 안 보여요. QEMU 사용자 네트워크에서는 OS가
    10.0.2.2로 부르면 QEMU가 내 컴퓨터의 127.0.0.1로 이어 줘요."""
    repo = os.path.abspath(repo)
    if not os.path.exists(os.path.join(repo, "INDEX")):
        fail("%s has no INDEX. run: python3 tools/pkgtool.py all" % repo)
    if not os.path.exists(os.path.join(repo, "INDEX.sig")):
        print("pkgtool: warning: %s/INDEX is not signed. the OS (stage 10) will refuse it" % repo, file=sys.stderr)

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
    for flag in ("--out", "--version", "--port", "--host", "--serial", "--key"):
        while flag in args:
            i = args.index(flag)
            if i + 1 >= len(args):
                fail("%s needs a value" % flag)
            if flag == "--key":
                OPTS.setdefault("--key", []).append(args[i + 1])
            else:
                OPTS[flag] = args[i + 1]
            del args[i:i + 2]
    if "--unsigned" in args:
        OPTS["--unsigned"] = True
        args.remove("--unsigned")
    if not args:
        print(__doc__)
        sys.exit(2)
    cmd, rest = args[0], args[1:]
    out = OPTS.get("--out", os.path.join(ROOT, "repo"))
    if cmd == "build":
        keys = signing_keys()
        for folder in rest:
            build(folder, out, OPTS.get("--version"), keys)
    elif cmd == "index":
        index(rest[0] if rest else out)
    elif cmd == "all":
        keys = signing_keys()
        pk = os.path.join(ROOT, "packages")
        for name in sorted(os.listdir(pk)):
            if os.path.isdir(os.path.join(pk, name)):
                build(os.path.join(pk, name), out, None, keys)
        index(out, keys)
    elif cmd == "ports":
        # (39단계) 핵심판용 큰 프로그램 패키지: ports/의 조리법(python, git, curl, openssl, bash, nano, lua, pigz, ca-certs)
        keys = signing_keys()
        pk = os.path.join(ROOT, "ports")
        out = OPTS.get("--out", os.path.join(ROOT, "repo-ports"))
        names = rest or sorted(n for n in os.listdir(pk) if os.path.isdir(os.path.join(pk, n)))
        for name in names:
            build(os.path.join(pk, name), out, None, keys)
        index(out, keys)
    elif cmd == "sign":
        keys = signing_keys()
        if not keys:
            fail("sign needs a key")
        for p in rest:
            sign_file(p, CONTEXT_INDEX if os.path.basename(p) == "INDEX" else CONTEXT_PACKAGE, keys)
            print("signed %s" % p)
    elif cmd == "verify":
        verify(rest or [out])
    elif cmd == "inspect":
        for p in rest:
            inspect(p)
    elif cmd == "keygen":
        if len(rest) != 1:
            fail("usage: pkgtool.py keygen NAME")
        keygen(rest[0])
    elif cmd == "keys":
        list_keys()
    elif cmd == "selftest":
        print("Ed25519: %d RFC 8032 test vectors ok" % ed25519.selftest())
    elif cmd == "serve":
        serve(rest[0] if rest else out, OPTS.get("--host", "127.0.0.1"), int(OPTS.get("--port", "8080")))
    else:
        print(__doc__)
        sys.exit(2)


if __name__ == "__main__":
    main()
