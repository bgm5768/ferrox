#!/usr/bin/env python3
"""my_os 패키지 도구 (9단계, 10단계에서 서명, 51단계에서 서명된 파일 목록 추가). 내 컴퓨터에서 돌아요(파이썬 3, 표준 라이브러리만).

    python3 tools/pkgtool.py keygen NAME          서명 키 한 쌍 만들기 (10단계)
    python3 tools/pkgtool.py all                  packages/의 모든 조리법으로 패키지를 만들고 서명하고 repo/INDEX까지 만들기
    python3 tools/pkgtool.py build packages/calc  패키지 하나 만들고 서명 (--out 폴더, --version 1.2.0 으로 버전 바꾸기)
    python3 tools/pkgtool.py ports                (39단계) ports/의 큰 프로그램(python, git, curl ...)을 패키지로, repo-ports/에
                                                  핵심판에서 pkg install python 하려고 만들어요. 이름을 주면 그것만(ports python git)
    python3 tools/pkgtool.py index repo           repo 폴더의 .mpk들로 INDEX를 다시 만들고 서명
    python3 tools/pkgtool.py sign FILE...         파일 하나하나에 서명(FILE.sig)만 다시 하기
    python3 tools/pkgtool.py verify repo          INDEX, 패키지, 서명을 모두 검사 (FILE...을 줘도 돼요)
    python3 tools/pkgtool.py inspect repo/calc-1.0.0.mpk   패키지 안 보기 + CRC + 서명 검사
    python3 tools/pkgtool.py signed-list -o OUT.signed FILE_OR_DIR_OR_APK...
                                                  (51단계) 우리가 만들지 않은 것(알파인 .apk, 폴더, 파일, 램디스크)의 서명된 파일 목록 만들기
                                                  (--name, --version, --serial, --key. .apk 하나면 이름은 apk.패키지이름, 버전은 .PKGINFO에서)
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

서명된 파일 목록 (51단계, 커널 쪽은 kernel/src/signed.rs)
    커널은 "이 내용의 프로그램을 실행해도 되나"를 이 목록의 SHA-256으로 정해요. 서명해서 만든 패키지에 실행할 수 있는
    파일(bin/ 아래, 또는 내용이 ELF나 #! 로 시작)이 있으면 share/signed/NAME.signed 로 저절로 들어가요.
        my_os signed files 1
        package: python
        version: 3.12.3
        serial: 1797059950                       만든 시각(초) 또는 --serial. 커널은 더 작은 번호를 거절해요.
        file: <sha256> <크기> bin/python3        경로는 사람이 보라고 적어요. 커널은 내용만 봐요.
        end: 1                                   file 줄 수. 여기까지가 서명하는 부분이에요.
        key: 687b08e1b97c71e4
        sig: <16진수 128글자>                    key/sig 쌍은 서명한 키마다 하나

조리법(packages/<이름>/package.txt) 모양:
    name: fortune
    version: 1.0.0
    description: prints a random saying
    depends: sayings>=1.0
    file: bin/fortune <- @fortune            @이름 = 빌드한 사용자 프로그램
    file: share/doc/fortune.txt <- doc.txt   그 밖 = 조리법 폴더 기준 파일
"""

import gzip
import hashlib
import http.server
import io
import os
import re
import stat
import struct
import sys
import tarfile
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

# --- 서명된 파일 목록 (51단계) ---
# 커널의 signed.rs와 한 글자도 다르면 안 돼요.
CONTEXT_FILES = b"my_os signed files v1\0"
LIST_DIR = "share/signed/"
MAX_LIST = 1024 * 1024
MAX_LIST_LINES = 65536
# 이름은 우리 패키지 이름(NAME_RE)보다 넓어요. 알파인에는 libstdc++, py3-foo 같은 이름이 있어서요.
LIST_NAME_RE = re.compile(r"package: ([A-Za-z0-9][A-Za-z0-9+._-]{0,63})")
LIST_VERSION_RE = re.compile(r"version: ([A-Za-z0-9+._~-]{1,64})")
LIST_SERIAL_RE = re.compile(r"serial: (0|[1-9][0-9]{0,19})")
LIST_FILE_RE = re.compile(r"file: ([0-9a-f]{64}) (0|[1-9][0-9]{0,19}) (.+)")
LIST_END_RE = re.compile(r"end: ([1-9][0-9]{0,4})")
LIST_KEY_RE = re.compile(r"key: ([0-9a-f]{16})")
LIST_SIG_RE = re.compile(r"sig: ([0-9a-f]{128})")
# 알파인 .apk로 만든 목록의 이름은 apk.이름이에요. 커널은 이름이 같은 목록을 새것으로 바꿔치워서, 우리 패키지 python의
# 목록이 알파인 python의 것으로 바뀌면 안 돼요. 우리 패키지 이름(NAME_RE)에는 점이 없어서 겹치지 않아요.
APK_PREFIX = "apk."
# apk가 설치·업그레이드·삭제할 때 직접 실행하는 스크립트들(파일로 깔리지는 않아요)
APK_SCRIPTS = {".pre-install", ".post-install", ".pre-upgrade", ".post-upgrade", ".pre-deinstall", ".post-deinstall", ".trigger"}
# signed-list가 읽는 것은 남이 만든 파일이라, 압축을 풀면 끝없이 커지는 파일에 메모리를 다 쓰지 않게 한도를 둬요.
MAX_INPUT = 512 * 1024 * 1024
MAX_MEMBERS = 200000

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
    return judge_sigs(entries, context + open(path, "rb").read())


def judge_sigs(entries, message):
    """[(key id, 서명)] 가운데 keys/의 공개 키로 맞는 것이 있나요? (좋은지, 설명)"""
    known = public_keys()
    good, notes = [], []
    for kid, sig in entries:
        if kid not in known:
            notes.append("%s (unknown key)" % kid)
        elif ed25519.verify(known[kid][1], message, sig):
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


# ---------------------------------------------------------------------------
# 서명된 파일 목록 (51단계)
# ---------------------------------------------------------------------------

def can_run(path, data):
    """실행될 수 있는 파일인가요? bin/ 아래이거나 ELF(프로그램, .so)나 #! 스크립트예요. data는 앞 4바이트만 있어도 돼요."""
    return path.startswith("bin/") or data[:4] == b"\x7fELF" or data[:2] == b"#!"


def run_entry(path, data):
    """실행될 수 있는 파일이면 [(경로, 크기, sha256)], 아니면 []. 글이나 그림까지 담으면 목록만 커져요."""
    return [(path, len(data), hashlib.sha256(data).hexdigest())] if can_run(path, data) else []


def parse_signed_list(data):
    """목록 바이트 -> dict(package, version, serial, files, signed=서명한 부분, sigs). 규칙에서 벗어나면 ValueError.
    커널만큼 깐깐하게 봐요: 줄 순서, 빈칸 하나, 소문자 16진수까지 정한 모양 그대로여야 해요."""
    if len(data) > MAX_LIST:
        raise ValueError("the list is larger than %d bytes" % MAX_LIST)
    if not data.endswith(b"\n"):
        raise ValueError("the last line does not end with a newline")
    # splitlines()는 \r, \x85, U+2028에서도 줄을 나눠서 커널과 다르게 읽어요. 꼭 \n으로만 나눠요.
    lines = data[:-1].decode("utf-8").split("\n")
    if len(lines) > MAX_LIST_LINES:
        raise ValueError("the list has more than %d lines" % MAX_LIST_LINES)
    at = 0

    def take(regex):
        nonlocal at
        m = regex.fullmatch(lines[at]) if at < len(lines) else None
        if not m:
            raise ValueError("line %d should look like '%s'" % (at + 1, regex.pattern))
        at += 1
        return m

    take(re.compile("my_os signed files 1"))
    out = {"package": take(LIST_NAME_RE)[1], "version": take(LIST_VERSION_RE)[1], "serial": int(take(LIST_SERIAL_RE)[1])}
    files = []
    while at < len(lines) and lines[at].startswith("file:"):
        m = take(LIST_FILE_RE)
        # 안 보이는 글자(제어 문자, 글자 방향 바꾸기)는 화면을 속일 수 있어서 경로에 못 써요.
        if m[3].startswith("/") or not m[3].isprintable() or ".." in m[3].split("/"):
            raise ValueError("line %d: bad path %a" % (at, m[3]))
        files.append((m[3], int(m[2]), m[1]))
    if int(take(LIST_END_RE)[1]) != len(files):
        raise ValueError("'end:' does not match the %d 'file:' lines" % len(files))
    if max([out["serial"]] + [f[1] for f in files]) >= 1 << 64:
        raise ValueError("a number does not fit in 64 bits")
    out["files"] = files
    out["signed"] = ("\n".join(lines[:at]) + "\n").encode()
    out["sigs"] = []
    while at < len(lines):
        kid = take(LIST_KEY_RE)[1]
        out["sigs"].append((kid, bytes.fromhex(take(LIST_SIG_RE)[1])))
    if not out["sigs"]:
        raise ValueError("the list is not signed")
    return out


def make_signed_list(name, version, serial, entries, keys):
    """[(경로, 크기, sha256)]에 서명해서 목록 바이트를 만들어요. 규칙에 안 맞는 이름이나 경로면 ValueError."""
    text = "my_os signed files 1\npackage: %s\nversion: %s\nserial: %d\n" % (name, version, serial)
    text += "".join("file: %s %d %s\n" % (sha, size, path) for path, size, sha in entries)
    text += "end: %d\n" % len(entries)
    signed = text.encode("utf-8", "surrogateescape")
    for _, seed, public in keys:
        text += "key: %s\nsig: %s\n" % (key_id(public), ed25519.sign(seed, CONTEXT_FILES + signed).hex())
    data = text.encode("utf-8", "surrogateescape")
    # 다시 읽어서 넣은 것과 같은지 봐요. 파일 이름에 줄바꿈을 숨겨 "file:" 줄을 끼워 넣는 장난도 여기서 걸려요.
    back = parse_signed_list(data)
    if (back["package"], back["version"], back["serial"], back["files"]) != (name, version, serial, entries):
        raise ValueError("a name or path does not fit the list format")
    return data


def check_signed_list(data, packaged=None):
    """목록의 모양과 서명을 검사해요. packaged([(경로, 내용)])를 주면 그 파일들과 맞는지도 봐요.
    돌려주는 값: (목록 dict, "signed by ..."). 하나라도 틀리면 ValueError."""
    info = parse_signed_list(data)
    ok, who = judge_sigs(info["sigs"], CONTEXT_FILES + info["signed"])
    if not ok:
        raise ValueError(who)
    if packaged is not None:
        real = {p: (p, len(d), hashlib.sha256(d).hexdigest()) for p, d in packaged}
        for f in info["files"]:
            if real.get(f[0]) != f:
                raise ValueError("%s in the list is not the file in the package" % f[0])
        listed = {f[0] for f in info["files"]}
        for path, d in packaged:
            if can_run(path, d) and path not in listed:
                raise ValueError("%s can be executed but is not in the list" % path)
    return info, who


def check_package_list(data):
    """패키지(.mpk) 안의 목록 검사. (좋은지, 설명). 실행할 파일도 목록도 없는 패키지면 None."""
    try:
        m, files = unpack(data)
        lists = [(p, d) for p, d in files if p.startswith(LIST_DIR)]
        if not lists:
            if not any(can_run(p, d) for p, d in files):
                return None
            return False, "no signed file list, so its programs will not run with ferrox.signed=enforce"
        if [p for p, _ in lists] != [LIST_DIR + m["name"] + ".signed"]:
            raise ValueError("unexpected files in %s" % LIST_DIR)
        info, who = check_signed_list(lists[0][1], [f for f in files if f not in lists])
        if (info["package"], info["version"]) != (m["name"], m["version"]):
            raise ValueError("the list is for %s %s" % (info["package"], info["version"]))
    except (ValueError, KeyError, IndexError, struct.error) as e:
        return False, "signed file list: %s" % e
    return True, describe_list(info, who)


def describe_list(info, who):
    return "signed file list: %s %s, serial %d, %d files, %s" % (info["package"], info["version"], info["serial"],
                                                                 len(info["files"]), who)


def list_serial():
    """목록의 일련번호: --serial 또는 지금 시각(초). 커널이 u64로 읽어요."""
    text = OPTS.get("--serial", str(int(time.time())))
    if not re.fullmatch(r"[0-9]{1,20}", text) or int(text) >= 1 << 64:
        fail("bad --serial '%s' (a number like 1797059950)" % text)
    return int(text)


def read_limited(path):
    with open(path, "rb") as f:
        data = f.read(MAX_INPUT + 1)
    if len(data) > MAX_INPUT:
        raise ValueError("larger than %d MiB" % (MAX_INPUT >> 20))
    return data


def read_apk(data):
    """알파인 .apk -> ("apk." + 이름, 버전, 항목들). 디스크에는 풀지 않고 메모리에서만 읽어요.

    .apk(v2)는 gzip 세 덩어리(서명, 설명 .PKGINFO, 파일들)를 이어 붙인 것이고, 풀면 tar도 이어 붙인 모양이에요.
    앞 덩어리의 tar는 끝 표시(0 블록)가 있을 수도 없을 수도 있어서 ignore_zeros로 끝까지 읽어요.
    설치 스크립트(APK_SCRIPTS)도 #! 로 시작하면 담아요. apk가 그것을 파일로 풀어 직접 실행하니까요.
    알파인의 서명은 여기서 확인하지 않아요(signed_list가 그렇다고 알려 줘요)."""
    if data[:2] != b"\x1f\x8b":
        raise ValueError("not an apk v2 package (gzip)")
    fields, entries = {}, []
    try:
        raw = gzip.GzipFile(fileobj=io.BytesIO(data)).read(MAX_INPUT + 1)
        if len(raw) > MAX_INPUT:
            raise ValueError("larger than %d MiB when unpacked" % (MAX_INPUT >> 20))
        with tarfile.open(fileobj=io.BytesIO(raw), mode="r:", ignore_zeros=True) as tar:
            for n, m in enumerate(tar):
                if n >= MAX_MEMBERS:
                    raise ValueError("more than %d files" % MAX_MEMBERS)
                # 듬성한(sparse) 파일은 몇 바이트로 몇 TB인 척할 수 있어요. 진짜 .apk에는 없으니 거절해요.
                if m.issparse():
                    raise ValueError("%a is a sparse file" % m.name)
                # 하드 링크는 건너뛰어요. 가리키는 파일이 같은 .apk에 있고, 커널은 내용만 보니까요.
                if not m.isreg():
                    continue
                if m.name == ".PKGINFO" and not fields:
                    for line in tar.extractfile(m).read().decode("utf-8", "replace").split("\n"):
                        k, eq, v = line.partition("=")
                        if eq and not k.startswith("#"):
                            fields.setdefault(k.strip(), v.strip())
                elif m.name in APK_SCRIPTS or not m.name.startswith("."):
                    entries += run_entry(m.name, tar.extractfile(m).read())
    except (OSError, EOFError, zlib.error, tarfile.TarError, RecursionError) as e:
        raise ValueError("broken apk: %s" % e)
    if not fields.get("pkgname") or not fields.get("pkgver"):
        raise ValueError("no .PKGINFO with pkgname and pkgver")
    return APK_PREFIX + fields["pkgname"], fields["pkgver"], entries


def read_initrd(data):
    """우리 램디스크 이미지("MYOSINI2", 형식은 build.rs 맨 위) -> 항목들"""
    entries, at = [], 12
    try:
        (count,) = struct.unpack_from("<I", data, 8)
        for _ in range(count):
            (n,) = struct.unpack_from("<H", data, at)
            path = data[at + 2:at + 2 + n].decode("utf-8")
            mode, _uid, _gid, size = struct.unpack_from("<IIII", data, at + 2 + n)
            at += 2 + n + 16
            if at + size > len(data):
                raise ValueError("%a runs past the end of the initrd" % path)
            if stat.S_ISREG(mode):
                entries += run_entry(path.lstrip("/"), data[at:at + size])
            at += size
    except struct.error:
        raise ValueError("the initrd is cut short")
    return entries


def read_dir(top):
    """폴더 안의 보통 파일들 -> 항목들. 심볼릭 링크는 따라가지 않아요(폴더 밖의 파일에 서명하지 않게)."""
    def stop(e):
        raise e  # os.walk는 못 읽는 폴더를 말없이 건너뛰어요. 빠진 채로 서명하느니 멈춰요.

    entries = []
    for folder, subdirs, names in os.walk(top, onerror=stop):
        subdirs.sort()
        for name in sorted(names):
            path = os.path.join(folder, name)
            inside = os.path.relpath(path, top).replace(os.sep, "/")
            if not stat.S_ISREG(os.lstat(path).st_mode):
                continue
            with open(path, "rb") as f:
                head = f.read(4)  # 큰 자료 파일을 통째로 읽지 않게 앞부분부터 봐요.
            if can_run(inside, head):
                entries += run_entry(inside, read_limited(path))
    return entries


def read_input(path):
    """signed-list에 준 것 하나 -> (이름, 버전, 항목들). 이름과 버전은 .apk만 스스로 알아요."""
    if os.path.isdir(path):
        return None, None, read_dir(path)
    data = read_limited(path)
    if path.endswith(".apk"):
        return read_apk(data)
    if data[:8] == b"MYOSINI2":
        return None, None, read_initrd(data)
    return None, None, run_entry(os.path.basename(path), data)


def signed_list(inputs):
    out = OPTS.get("-o")
    if not out or not inputs:
        fail("usage: pkgtool.py signed-list [--name NAME] [--version V] [--serial N] [--key K] -o OUT.signed FILE_OR_DIR_OR_APK...")
    keys = signing_keys()
    if not keys:
        fail("signed-list needs a key")
    if not out.endswith(".signed"):
        print("pkgtool: warning: %s does not end in .signed, so the OS will not load it by itself at boot" % out, file=sys.stderr)
    name = version = None
    entries = []
    for path in inputs:
        try:
            its_name, its_version, found = read_input(path)
        except (OSError, ValueError) as e:
            fail("%s: %s" % (path, e))
        if len(inputs) == 1:
            name, version = its_name, its_version
        if path.endswith(".apk"):
            print("pkgtool: note: %s: the Alpine signature inside this .apk was NOT checked. your key vouches for these files, so sign only\n"
                  "         an .apk you got from a place you trust ('apk verify' on Alpine checks its signature)" % path, file=sys.stderr)
        if not found:
            print("pkgtool: warning: nothing in %s can be executed" % path, file=sys.stderr)
        entries += found
    name, version = OPTS.get("--name", name), OPTS.get("--version", version)
    if not name or not version:
        fail("give --name and --version (only a single .apk knows its own)")
    entries = list(dict.fromkeys(entries))  # 여러 .apk에 똑같은 파일이 있으면 한 줄만
    if not entries:
        fail("nothing to sign: no file that can be executed")
    try:
        data = make_signed_list(name, version, list_serial(), entries, keys)
    except ValueError as e:
        fail(str(e))
    with open(out, "wb") as f:
        f.write(data)
    print("wrote %s: %s %s, %d files, signed by %s" % (out, name, version, len(entries), ", ".join(k[0] for k in keys)))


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
        if (dest + "/").startswith(LIST_DIR):
            fail("%s: '%s' is reserved. the signed file list goes there by itself" % (folder, dest))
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
    count = len(entries) - 1
    keys = signing_keys() if keys is None else keys
    # (51단계) 실행할 수 있는 파일의 목록에 서명해서 패키지의 보통 파일로 넣어요. pkg가 깐 뒤 커널에게 알려 줘요.
    programs = [e for path, data in entries[1:] for e in run_entry(path, data)]
    if keys and programs:
        try:
            listed = make_signed_list(info["name"], info["version"], list_serial(), programs, keys)
        except ValueError as e:
            fail("%s: %s" % (folder, e))
        entries.append((LIST_DIR + info["name"] + ".signed", listed))
    body = b""
    for path, data in entries:
        p = path.encode()
        body += struct.pack("<B", len(p)) + p + struct.pack("<I", len(data)) + data
    header = MAGIC + struct.pack("<HHIII", 1, len(entries), len(body), zlib.crc32(body), 0)
    os.makedirs(out_dir, exist_ok=True)
    out = os.path.join(out_dir, "%s-%s.mpk" % (info["name"], info["version"]))
    with open(out, "wb") as f:
        f.write(header + body)
    sign_file(out, CONTEXT_PACKAGE, keys)
    print("built %-24s %6d bytes, %d files, %s" % (os.path.basename(out), len(header) + len(body), count,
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
    if path.endswith(".signed"):
        try:
            info, who = check_signed_list(data)
        except ValueError as e:
            fail("%s: %s" % (path, e))
        print("%s: %s" % (path, describe_list(info, who)))
        for p, size, sha in info["files"]:
            print("  %s %9d %s" % (sha, size, p))
        return
    try:
        m, files = unpack(data)
    except ValueError as e:
        fail("%s: %s" % (path, e))
    print("%s: %d bytes, CRC-32 ok, sha256 %s" % (path, len(data), hashlib.sha256(data).hexdigest()))
    print("  signature   %s" % check_sig(path, CONTEXT_PACKAGE)[1])
    listed = check_package_list(data)
    if listed:
        print("  %s%s" % ("" if listed[0] else "BAD ", listed[1]))
    for k, v in m.items():
        print("  %-12s %s" % (k + ":", v))
    for p, d in files:
        print("  /disk/%-30s %7d bytes" % (p, len(d)))


def verify(targets):
    """저장소 폴더면 INDEX 서명 + 색인의 크기/SHA-256 + 패키지 서명을, 파일이면 그 파일의 서명을 검사해요.
    (51단계) 패키지는 안의 서명된 파일 목록까지 봐요."""
    bad = 0

    def report(what, ok, text):
        nonlocal bad
        bad += 0 if ok else 1
        print("  [%s] %s: %s" % ("ok" if ok else "BAD", what, text))

    def report_package(what, path):
        report(what, *check_sig(path, CONTEXT_PACKAGE))
        listed = check_package_list(open(path, "rb").read()) if path.endswith(".mpk") and os.path.exists(path) else None
        if listed:
            report(what, *listed)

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
                report_package(f[2], ppath)
        elif os.path.basename(t) == "INDEX":
            report(t, *check_sig(t, CONTEXT_INDEX))
        elif t.endswith(".signed"):
            try:
                report(t, True, describe_list(*check_signed_list(open(t, "rb").read())))
            except ValueError as e:
                report(t, False, str(e))
        else:
            report_package(t, t)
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
    for flag in ("--out", "--version", "--port", "--host", "--serial", "--key", "--name", "-o"):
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
    elif cmd == "signed-list":
        signed_list(rest)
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
