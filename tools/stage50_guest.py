#!/usr/bin/env python3
"""(50단계) 명령 단위 되돌리기 시험: Ferrox 안에서 도는 쪽이에요. tools/stage50_tests.py가 넣고 돌려요.

    python3 stage50_guest.py run BASE [-t TAG]... [-k NAME] [--fake]   상황 시험(BASE 밑에 폴더를 만들어요)
        --install, --remove: 시험 앞뒤로 기록되지 않는 일꾼(svd 서비스)을 켜고 꺼요
    python3 stage50_guest.py fuzz BASE SEED SECONDS [--fake]           아무 일이나 하고 되돌리며 비교하기
    python3 stage50_guest.py last BASE                                 디스크 포맷·끄기를 시켜 보는 시험(버릴 VM에서만)
    python3 stage50_guest.py space DIR                                 빈 블록 수와 빈 아이노드 수(/var/log 몫은 더해서)

결과는 한 줄에 하나: "이름=ok", "이름=skip 까닭", "이름=bad 자세히". 마지막 줄은 "end50 줄수 crc32"예요.
화면(시리얼)에서 글자가 깨져도 알 수 있게 부르는 쪽이 crc를 맞춰 봐요.

--fake는 보통 리눅스에서 시험 자체를 시험할 때 써요: 커널 대신 cp -a로 떠 둔 사본과 맞바꿔요(Fake).
Ferrox의 커널과 이야기하는 곳은 Ferrox 클래스 하나뿐이에요.
"""

import ctypes
import errno
import hashlib
import json
import os
import random
import re
import signal
import socket
import stat
import subprocess
import sys
import time
import traceback
import zlib

UNDO_FILE = "/proc/self/undo"
USER = 1000
libc = ctypes.CDLL(None, use_errno=True)


class Bad(Exception):
    """시험이 바란 것과 달라요."""


class Skip(Exception):
    """이 기계에서는 해 볼 수 없어요."""


def need(ok, *why):
    if not ok:
        raise Bad(" ".join(w if isinstance(w, str) else ascii(w) for w in why))


# ---------------------------------------------------------------------------------------------
# 폴더 사진: 되돌린 뒤 정말 그대로인지 비교해요.
# ---------------------------------------------------------------------------------------------

KINDS = {stat.S_IFREG: "file", stat.S_IFDIR: "dir", stat.S_IFLNK: "link", stat.S_IFIFO: "fifo", stat.S_IFSOCK: "sock"}


def digest(path):
    h = hashlib.sha256()
    with open(path, "rb", buffering=0) as f:
        while True:
            b = f.read(1 << 18)
            if not b:
                return h.hexdigest()[:16]
            h.update(b)


def snap(root):
    """경로 -> 종류, 모드, 주인, 크기, sha256, 링크가 가리키는 곳, mtime(ns), 링크 수, 같은 파일의 첫 이름."""
    out, first = {}, {}

    def visit(path, rel):
        st = os.lstat(path)
        kind = KINDS.get(stat.S_IFMT(st.st_mode), "other")
        e = {"type": kind, "mode": "%o" % stat.S_IMODE(st.st_mode), "uid": st.st_uid, "gid": st.st_gid,
             "mtime": st.st_mtime_ns, "nlink": st.st_nlink}
        if kind == "file":
            e["size"] = st.st_size
            e["sha"] = digest(path)
        elif kind == "link":
            e["to"] = os.readlink(path)
        if kind != "dir" and st.st_nlink > 1:
            e["same"] = first.setdefault((st.st_dev, st.st_ino), rel)
        out[rel] = e
        if kind == "dir":
            for name in sorted(os.listdir(path)):
                visit(path + "/" + name, name if rel == "." else rel + "/" + name)

    if os.path.lexists(root):
        visit(root, ".")
    return out


def diff(a, b):
    """두 사진에서 다른 곳(사람이 읽을 글). 같으면 빈 목록."""
    d = []
    for p in sorted(set(a) | set(b)):
        if p not in b:
            d.append("missing %s" % p)
        elif p not in a:
            d.append("extra %s (%s)" % (p, b[p]["type"]))
        else:
            for k in sorted(set(a[p]) | set(b[p])):
                if a[p].get(k) != b[p].get(k):
                    d.append("%s: %s %s -> %s" % (p, k, a[p].get(k), b[p].get(k)))
    return d


def same(root, want, when):
    d = diff(want, snap(root))
    need(not d, when, "%d differences:" % len(d), "; ".join(d[:6]))


def age(root):
    """모든 파일에 서로 다른 옛 mtime을 줘요. 되돌릴 때 시각을 안 돌려놓으면 바로 드러나게요."""
    n = 0
    for top, dirs, files in os.walk(root, topdown=False):
        for name in sorted(files) + ["."]:
            n += 1
            t = 1_600_000_000_000_000_000 + n * 86_400_000_000_007
            try:
                os.utime(os.path.join(top, name), ns=(t, t), follow_symlinks=False)
            except OSError:
                pass


# ---------------------------------------------------------------------------------------------
# 커널과 이야기하기
# ---------------------------------------------------------------------------------------------

class Cmd:
    """기록한 명령 하나."""

    def __init__(self, ident, pid, rc=None, out=""):
        self.id, self.pid, self.rc, self.out = ident, pid, rc, out

    def __repr__(self):
        return "command %s rc=%s out=%r" % (self.id, self.rc, self.out[-300:])


def become(uid):
    if uid:
        os.setgroups([uid])
        os.setgid(uid)
        os.setuid(uid)


def slurp(fd):
    parts = []
    while True:
        b = os.read(fd, 65536)
        if not b:
            return b"".join(parts)
        parts.append(b)


class Ferrox:
    """진짜 커널: /proc/self/undo, /proc/undo, /proc/undo_status."""

    fake = False

    def track(self, root):
        pass

    def request(self, text, path=UNDO_FILE):
        """부탁 하나. 돌려주는 값: (errno, [[칸, 칸...], ...])"""
        fd = os.open(path, os.O_RDWR)
        try:
            err = 0
            try:
                n = os.write(fd, text if isinstance(text, bytes) else text.encode())
                if isinstance(text, str) and n != len(text.encode()):
                    raise Bad("write() returned %d for %r" % (n, text))
            except OSError as e:
                err = e.errno
            reply = os.pread(fd, 1 << 20, 0).decode("utf-8", "surrogateescape")
        finally:
            os.close(fd)
        return err, [l.split("\t") for l in reply.split("\n") if l]

    def status(self):
        """이 기록의 상태. 이 프로세스가 받은 답과 섞이지 않게, 부탁한 적 없는 자식(cat)이 읽어요."""
        text = subprocess.run(["cat", UNDO_FILE], stdout=subprocess.PIPE, stderr=subprocess.STDOUT).stdout.decode()
        return dict(l.split("\t", 1) for l in text.splitlines() if "\t" in l)

    def counters(self):
        with open("/proc/undo_status") as f:
            pairs = [l.split() for l in f.read().splitlines()]
        return {p[0]: int(p[1]) for p in pairs if len(p) >= 2 and p[1].isdigit()}

    def history(self):
        with open("/proc/undo", encoding="utf-8") as f:   # 엄격하게: UTF-8이 아니면 예외
            return [json.loads(l) for l in f.read().split("\n") if l]

    def entry(self, ident):
        return next((h for h in self.history() if h["cmd"] == ident), None)

    def start(self, words):
        """이 프로세스부터 기록을 시작하고 명령 번호를 돌려줘요."""
        err, reply = self.request(words)
        if err:
            raise Bad("could not start recording (%s): %s %s" % (words, errno.errorcode.get(err, err), reply))
        if reply and reply[0][0] == "ok" and len(reply[0]) > 2 and reply[0][2].isdigit() and int(reply[0][2]):
            return int(reply[0][2])
        return int(self.status().get("command", "0"))

    def run(self, what, cwd=None, uid=0, words="run", wait=True):
        """what(sh 명령줄 또는 파이썬 함수)을 명령 하나로 기록하며 돌려요."""
        out_r, out_w = os.pipe()
        id_r, id_w = os.pipe()
        sys.stdout.flush()
        pid = os.fork()
        if pid == 0:
            code = 125
            try:
                os.close(out_r)
                os.close(id_r)
                become(uid)
                if not wait:
                    os.close(out_w)
                    out_w = os.open("/dev/null", os.O_WRONLY)
                os.dup2(out_w, 1)
                os.dup2(out_w, 2)
                os.write(id_w, b"%d" % self.start(words))
                os.close(id_w)
                if cwd:
                    os.chdir(cwd)
                if callable(what):
                    code = what() or 0
                    sys.stdout.flush()
                else:
                    os.execv("/bin/sh", ["sh", "-c", what])
            except BaseException:
                os.write(2, traceback.format_exc()[-1500:].encode("utf-8", "replace"))
            os._exit(code)
        os.close(out_w)
        os.close(id_w)
        ident = slurp(id_r) if wait else os.read(id_r, 20)
        os.close(id_r)
        out = slurp(out_r).decode("utf-8", "replace") if wait else ""
        os.close(out_r)
        rc = os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]) if wait else None
        need(ident.isdigit(), "recording did not start:", out[-600:])
        return Cmd(int(ident), pid, rc, out)

    def undo(self, ident, skip=False):
        return self.request("undo %s%s" % (ident, " skip" if skip else ""))

    def redo(self, ident, skip=False):
        return self.request("redo %s%s" % (ident, " skip" if skip else ""))


class Fake(Ferrox):
    """보통 리눅스에서 시험 자체를 시험할 때 쓰는 가짜 커널: 명령마다 폴더를 cp -a로 떠 두고, 되돌릴 때 맞바꿔요."""

    fake = True

    def __init__(self):
        self.count, self.cmds, self.root = 0, [], None

    def track(self, root):
        self.root, self.cmds = root, []

    def start(self, words):
        return self.count

    def counters(self):
        return {"dropped": 0}

    def entry(self, ident):
        return next(({"cmd": c[0], "state": c[2]} for c in self.cmds if c[0] == ident), None)

    def run(self, what, cwd=None, uid=0, words="run", wait=True):
        self.count += 1
        keep = "%s.keep%d" % (self.root, self.count)
        subprocess.run(["rm", "-rf", keep], check=True)
        subprocess.run(["cp", "-a", self.root, keep], check=True)
        before = snap(self.root)
        c = super().run(what, cwd, uid, words, wait)
        if diff(before, snap(self.root)):
            for old in self.cmds:
                old[2] = "dead" if old[2] == "undone" else old[2]    # 새 일이 생겨서 이제 다시 할 수 없어요.
            self.cmds.append([c.id, keep, "done"])
        else:
            subprocess.run(["rm", "-rf", keep], check=True)
        return c

    def swap(self, c, state):
        os.rename(self.root, self.root + ".swap")
        os.rename(c[1], self.root)
        os.rename(self.root + ".swap", c[1])
        c[2] = state

    def request(self, text, path=UNDO_FILE):
        verb, ident = text.split()[:2]
        at = next((i for i, c in enumerate(self.cmds) if str(c[0]) == ident), None)
        if at is None:
            return errno.ENOENT, [["error", "none", "no such command"]]
        later_done = any(c[2] == "done" for c in self.cmds[at + 1:])
        earlier_undone = any(c[2] == "undone" for c in self.cmds[:at])
        c = self.cmds[at]
        if verb in ("undo", "check") and (later_done or c[2] != "done") or verb == "redo" and (later_done or earlier_undone or c[2] != "undone"):
            return errno.EEXIST, [["error", "conflict", "later changes"]]
        if verb == "undo":
            self.swap(c, "undone")
        elif verb == "redo":
            self.swap(c, "done")
        elif verb == "to":
            done = [c for c in reversed(self.cmds[at:]) if c[2] == "done"]
            for c in done:
                self.swap(c, "undone")
            return 0, [["ok", "to"] + [str(c[0]) for c in done]]
        return 0, [["ok", verb, ident]]


K = Ferrox()


def answered(what, err, reply):
    need(err == 0 and reply and reply[0][0] == "ok", what, "failed:", errno.errorcode.get(err, err), reply[:6])
    return reply


def undo_ok(ident, what="undo"):
    return answered("%s %s" % (what, ident), *K.request("%s %s" % (what, ident)))


def refused(what, result, *codes):
    """거절해야 해요. codes는 받아들이는 errno 이름."""
    err, reply = result
    name = errno.errorcode.get(err, str(err))
    need(err != 0, what, "was not refused:", reply[:4])
    need(not codes or name in codes, what, "was refused with", name, "instead of", "/".join(codes), reply[:4])
    if name in ("ENOENT", "EBUSY", "EPERM", "EEXIST", "ERANGE", "EINVAL", "ENOSPC"):
        code = {"ENOENT": "none", "EBUSY": "running", "EPERM": "denied", "EEXIST": "conflict", "ERANGE": "lost",
                "EINVAL": "bad", "ENOSPC": "space"}[name]
        need(reply and reply[0][:2] == ["error", code], what, "replied", reply[:2], "for", name)
    return reply


# ---- 보통 프로세스 ----------------------------------------------------------------------------------

def sh(line, cwd=None, uid=0, env=None):
    """sh 명령줄을 자식으로 돌려요(이 프로세스가 each 기록이면 그게 명령 하나). (끝 코드, 출력)"""
    r = subprocess.run(["/bin/sh", "-c", line], cwd=cwd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                       preexec_fn=(lambda: become(uid)) if uid else None, env=env)
    return r.returncode, r.stdout.decode("utf-8", "replace")


def must(line, cwd=None, uid=0):
    rc, out = sh(line, cwd, uid)
    need(rc == 0, "setup failed (rc %d):" % rc, line[:200], out[-500:])
    return out


def prog(*args, cwd=None, uid=0):
    """undo 프로그램. (끝 코드, 출력)"""
    r = subprocess.run(["undo", *[str(a) for a in args]], cwd=cwd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                       stderr=subprocess.STDOUT, preexec_fn=(lambda: become(uid)) if uid else None)
    return r.returncode, r.stdout.decode("utf-8", "replace")


def recorded(*args, cwd=None):
    """undo run -v -- 명령. (명령 번호, 끝 코드, 출력)"""
    rc, out = prog("run", "-v", "--", *args, cwd=cwd)
    m = re.search(r"undo: command (\d+)", out)
    need(m, "undo run -v did not print the command number:", rc, out[-400:])
    return int(m.group(1)), rc, out


def inside(fn, words=None, cwd=None, uid=0):
    """자식 프로세스에서 fn()을 돌려요. words면 그 자식이 기록을 시작해요(each, run, ...). fn이 돌려준 값(JSON)을 돌려줘요."""
    r, w = os.pipe()
    sys.stdout.flush()
    pid = os.fork()
    if pid == 0:
        try:
            os.close(r)
            become(uid)
            if cwd:
                os.chdir(cwd)
            if words:
                K.start(words)
            result = {"value": fn()}
        except (Bad, Skip) as e:
            result = {type(e).__name__: str(e)}
        except BaseException:
            result = {"Bad": traceback.format_exc()[-1200:]}
        data = json.dumps(result).encode()
        while data:
            data = data[os.write(w, data):]
        os._exit(0)
    os.close(w)
    text = slurp(r)
    os.close(r)
    os.waitpid(pid, 0)
    need(text, "the child process died without an answer")
    result = json.loads(text)
    if "Skip" in result:
        raise Skip(result["Skip"])
    need("Bad" not in result, result.get("Bad"))
    return result["value"]


def wait_until(ready, seconds=20.0):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if ready():
            return True
        time.sleep(0.05)
    return False


def read(path):
    with open(path, encoding="utf-8", errors="surrogateescape") as f:
        return f.read()


def write(path, text):
    with open(path, "w", encoding="utf-8", errors="surrogateescape") as f:
        f.write(text)


def fresh(base, name):
    """시험마다 새 폴더(root만 쓸 수 있게 두지 않아요: 사용자 시험도 있어요)."""
    d = "%s/%s" % (base, name)
    subprocess.run(["rm", "-rf", d], check=True)
    os.makedirs(d)
    os.chmod(d, 0o755)
    K.track(d)
    return d


def mem_available():
    return int(re.search(r"^MemAvailable:\s+(\d+)", read("/proc/meminfo"), re.M).group(1)) * 1024


def meminfo():
    """실패했을 때 볼 숫자: 커널 힙(크기와 쓰는 양)과 돌려받을 수 있는 파일 페이지"""
    keep = ("MemFree:", "MemAvailable:", "Slab:", "SReclaimable:", "VmallocTotal:", "Mapped:")
    return " ".join(" ".join(l.split()[:2]) for l in open("/proc/meminfo") if l.startswith(keep))


def mem_free():
    return int(re.search(r"^MemFree:\s+(\d+)", read("/proc/meminfo"), re.M).group(1)) * 1024


# ---- 기록되지 않는 일꾼 ------------------------------------------------------------------------------
# svd가 띄운 서비스는 로그인 셸의 자손이 아니라서 되돌리기 기록 밖이에요. 폴더에 넣은 sh 파일을 하나씩 돌려요.

OUT_DIR = "/tmp/outside50"
OUT_LINE = "outside50 /bin/sh %s/loop\n" % OUT_DIR
OUT_CONF = "/disk/etc/services"
OUT_LOOP = """cd %s
while :; do
  for q in *.q; do
    [ -f "$q" ] || continue
    /bin/sh "$q" > "${q%%.q}.out" 2>&1
    echo $? > "${q%%.q}.part"
    rm -f "$q"
    mv "${q%%.q}.part" "${q%%.q}.rc"
  done
  sleep 0.1
done
""" % OUT_DIR
outside_count = 0


def outside_install():
    outside_remove()
    os.makedirs(OUT_DIR, exist_ok=True)
    write(OUT_DIR + "/loop", OUT_LOOP)
    os.makedirs(os.path.dirname(OUT_CONF), exist_ok=True)
    with open(OUT_CONF, "a") as f:
        f.write(OUT_LINE)
    must("svc reload")


def outside_remove():
    if os.path.exists(OUT_CONF) and OUT_LINE in read(OUT_CONF):
        rest = read(OUT_CONF).replace(OUT_LINE, "")
        sh("svc stop outside50")
        if rest:
            write(OUT_CONF, rest)
        else:
            os.remove(OUT_CONF)
        sh("svc reload")
    subprocess.run(["rm", "-rf", OUT_DIR])


def outside(line, cwd="/", seconds=30):
    """기록 밖의 프로세스로 명령을 돌려요."""
    global outside_count
    if not os.path.exists(OUT_DIR + "/loop"):
        raise Skip("the unrecorded svd service is not installed")
    outside_count += 1
    name = "%s/j%d-%d" % (OUT_DIR, os.getpid(), outside_count)
    write(name + ".new", "cd '%s' && { %s\n}\n" % (cwd, line))
    os.rename(name + ".new", name + ".q")
    need(wait_until(lambda: os.path.exists(name + ".rc"), seconds), "the unrecorded service did not answer")
    rc, out = int(read(name + ".rc") or 1), read(name + ".out")
    need(rc == 0, "outside command failed:", line, out[-300:])
    return out


# ---------------------------------------------------------------------------------------------
# 상황 목록
# ---------------------------------------------------------------------------------------------
# mv -T: Ferrox 41까지는 GNU mv가 있는 파일 위로 옮기지 못해요(O_PATH|O_DIRECTORY로 파일이 열려서 폴더로 알아요).
# tags: main 언제나(bios·uefi·pvh의 큰 시험에서도), full 혼자 도는 microvm에서만, disk 큰 시험이 /disk에서도 볼 것,
#       ram은 RAM 파일 시스템에서만, ondisk는 디스크 파일 시스템에서만 뜻이 있는 것.

SCENARIOS = []
PLAIN = {"git"}     # --fake로도 해 볼 수 있는 것(case는 모두)


def scenario(name, title, tags="main"):
    def add(fn):
        SCENARIOS.append((name, title, set(tags.split()), fn))
        return fn
    return add


def case(name, title, setup, command, tags="main"):
    """준비 → 기록하며 명령 → 되돌리기 → 다시 → 또 되돌리기. 그때마다 폴더 사진을 비교해요."""
    def fn(base):
        d = fresh(base, name)
        if callable(setup):
            here = os.getcwd()
            os.chdir(d)
            try:
                setup()
            finally:
                os.chdir(here)
        else:
            must("set -e\n" + setup, d)
        age(d)
        before = snap(d)
        c = K.run(command if callable(command) else "set -e\n" + command, cwd=d)
        need(c.rc == 0, "the command itself failed:", c.out[-600:])
        after = snap(d)
        need(diff(before, after), "the command changed nothing")
        undo_ok(c.id)
        same(d, before, "after undo:")
        undo_ok(c.id, "redo")
        same(d, after, "after redo:")
        undo_ok(c.id)
        same(d, before, "after redo and undo:")
    scenario(name, title, tags)(fn)
    PLAIN.add(name)


TREE = r"""
mkdir -p proj/src/deep/er proj/empty "proj/한글 폴더"
echo hello > proj/readme
seq 300 > proj/src/a.txt
echo spaces > "proj/src/with  two spaces.txt"
echo 가나다 > "proj/한글 폴더/파일 이름.txt"
seq 250000 > proj/src/deep/big
: > proj/src/deep/er/zero
ln -s ../readme proj/src/link
ln -s /nowhere/at/all proj/dangling
ln proj/readme proj/src/hard
ln proj/readme proj/src/deep/hard2
mkfifo proj/pipe
echo secret > proj/key
chmod 600 proj/key
chown 1000:1000 proj/src/a.txt
chmod 2775 proj/empty
"""

case("rm-tree", "rm -rf of a nested tree (empty dirs, links, a fifo, a 0600 file, Korean and spaced names, 1.6 MB) comes back exactly",
     TREE, "rm -rf proj", "main disk")
case("overwrite", "overwriting with > is undone (small, 60 KB and empty files)",
     "echo old > f; seq 12000 > g; : > h", "echo new > f; echo short > g; echo x > h", "main")
case("append", "appending with >> is undone", "echo old > f; seq 700 > g", "echo more >> f; seq 30000 >> g; : > new; echo a >> new", "main")
case("edit-middle", "editing in the middle of a file is undone (dd conv=notrunc)", "seq 60000 > f",
     "printf XXXX | dd of=f bs=1 seek=70000 conv=notrunc 2>/dev/null; dd if=/dev/zero of=f bs=5000 seek=30 count=3 conv=notrunc 2>/dev/null",
     "main disk")
case("truncate", "truncate shrinking, growing, and both in one command is undone", "seq 5000 > f; seq 5000 > g; seq 30000 > h; seq 30000 > i",
     "truncate -s 100 f; truncate -s 200000 g; truncate -s 0 h; truncate -s 9000 h; truncate -s 50001 i; seq 9 >> i", "main disk")
case("sparse", "writes into holes and past the end of a sparse file are undone",
     "truncate -s 3000000 s; printf middle | dd of=s bs=1 seek=1000000 conv=notrunc 2>/dev/null; seq 100 > t",
     "printf A | dd of=s bs=1 seek=5 conv=notrunc 2>/dev/null; printf B | dd of=s bs=1 seek=2500000 conv=notrunc 2>/dev/null; "
     "printf C | dd of=t bs=1 seek=900000 conv=notrunc 2>/dev/null; printf D | dd of=new bs=1 seek=400000 2>/dev/null", "main")
case("replace", "atomic replace (write a temporary file, rename it over) is undone",
     "echo v1 > conf; chmod 640 conf; ln conf other", "echo version 2 > conf.tmp; mv -T conf.tmp conf", "main disk")
case("mv-files", "mv within and across directories, over existing files, is undone",
     "mkdir a b; echo 1 > a/x; echo 2 > b/y; echo 3 > b/x; echo 4 > z", "mv a/x a/w; mv b/y a/y; mv -T b/x a/w; mv z b/", "main")
case("mv-dirs", "moving directories (into each other's old place) is undone",
     "mkdir -p a/deep/er b e1 e2; echo 1 > a/deep/f; echo 2 > b/g",
     "mv a/deep b/moved; mv b/moved/er .; mkdir b/empty; mv b c; mv a b; mv e1 b/; rmdir e2; mv c/g e2", "main disk")
case("swap-names", "swapping two names through a third is undone", "echo 1 > a; echo 2 > b; mkdir d; echo 3 > d/x",
     "mv a t; mv b a; mv t b; mv d t; mv a d; mv t a")
case("attributes", "chmod, chown and touch are undone (files, a directory, a symlink's owner)",
     "mkdir d; echo 1 > f; echo 2 > g; ln -s f l; chmod 4755 g",
     "chmod 600 f; chmod 1777 d; chown 1000:1000 d f; chown -h 1000 l; touch -d '2001-02-03 04:05:06' g; touch d", "main")
case("new-things", "new files, directories, links and a fifo are removed by undo",
     "echo keep > keep", "echo n > n; mkdir -p d/e/f; echo 1 > d/e/f/g; ln -s keep s; ln keep h; mkfifo p; chmod 700 d", "main")
case("mkdir-p", "mkdir -p twenty levels deep is undone", "mkdir top", "p=top; for i in $(seq 20); do p=$p/$i; done; mkdir -p $p; echo x > $p/x")
case("cp-a", "cp -a of a tree, also over itself, is undone", TREE + "cp -a proj old; echo changed > old/readme; rm old/pipe",
     "cp -a proj copy; rm proj/pipe; cp -a proj/. old/")
case("tar-over", "tar x over existing files is undone",
     "mkdir s d; for i in 1 2 3 4 5 6; do seq ${i}00 > s/$i; done; mkdir s/sub; echo t > s/sub/t; tar cf s.tar -C s .; "
     "echo mine > d/3; echo mine > d/4; mkdir d/sub; chmod 700 d/sub; echo mine > d/sub/t; echo other > d/other", "tar xf s.tar -C d")
case("sed-i", "sed -i on two files is undone", "seq 100 > f; seq 3000 > g; chmod 751 g", "sed -i s/5/five/ f g")
case("change-type", "a name that turns from file to directory (and back) is undone",
     "echo 1 > f; mkdir d; echo x > d/x; ln -s f l", "rm f; mkdir f; echo 2 > f/in; rm -r d; echo file > d; rm l; mkfifo l", "main disk")
case("hard-links", "hard links keep pointing at the same file after undo",
     "echo a > a; ln a b; ln a c; echo z > z; ln z y", "rm a; echo more >> b; mv c d; ln b e; rm z y", "main disk")
case("many-files", "deleting 300 files in one command is undone", "mkdir m; cd m; for i in $(seq 300); do echo $i > file-with-a-longer-name-$i; done",
     "rm -rf m; mkdir m; echo 1 > m/new", "main")


def odd_names():
    return ["\x1b[31mred", "tab\there", "new\nline", "quote\"back\\slash'", " lead and trail ", "-rf", "*", "가" * 80, "x" * 240, "\udcff\udcfe"]


def odd_setup():
    for n in odd_names():
        try:
            write("./" + n, "old " + ascii(n))
        except OSError:
            pass  # 디스크는 UTF-8이 아닌 이름을 안 받을 수 있어요.


def odd_change():
    for i, n in enumerate(sorted(os.listdir("."))):
        if i % 3 == 0:
            os.unlink("./" + n)
        elif i % 3 == 1:
            write("./" + n, "new")
        else:
            os.rename("./" + n, "./moved %d" % i)


case("odd-names", "names with escape codes, tabs, newlines, quotes, 240 bytes and broken UTF-8 are undone", odd_setup, odd_change, "main")


def calls_setup():
    for n in "abcdeft":
        write(n, n * 20000)
    os.mkdir("olddir")
    os.mkdir("over1")
    os.mkdir("over2")
    write("over1/in", "in")


def calls_change():
    fd = os.open("a", os.O_RDWR)
    os.pwrite(fd, b"PW", 5000)
    os.pwritev(fd, [b"v1", b"v2"], 100)
    os.ftruncate(fd, 6000)
    os.fchmod(fd, 0o604)
    os.fchown(fd, 7, 8)
    src = os.open("b", os.O_RDONLY)
    os.copy_file_range(src, fd, 3000, 10, 5500)
    os.lseek(fd, 0, os.SEEK_END)
    try:
        os.sendfile(fd, src, 0, 1000)
    except OSError:
        pass
    os.close(src)
    os.close(fd)
    os.truncate("b", 10)
    os.link("a", "a2")
    os.symlink("a", "s")
    os.replace("c", "d")
    os.rmdir("olddir")
    os.rename("over1", "over2")
    os.mkfifo("ff")
    s = socket.socket(socket.AF_UNIX)
    try:
        s.bind("sock")
    except OSError:
        pass
    os.utime("e", ns=(1_000_000_001, 2_000_000_002))
    os.chown("e", 5, 6)
    fd = os.open("e", os.O_WRONLY | os.O_APPEND)
    os.writev(fd, [b"1", b"22", b"333"])
    os.close(fd)
    fd = os.open("f", os.O_RDWR)           # 지운 뒤에도 열어 둔 파일에 계속 써요
    os.unlink("f")
    os.write(fd, b"written after unlink")
    os.ftruncate(fd, 3)
    os.close(fd)
    fd = os.open("t", os.O_RDWR | os.O_TRUNC)
    os.write(fd, b"again")
    os.close(fd)


case("system-calls", "pwrite, writev, ftruncate, copy_file_range, sendfile, O_APPEND, O_TRUNC, link, rename over a directory, "
     "writes to an unlinked open file are undone", calls_setup, calls_change, "main disk")


def mmap_setup():
    write("m", "0123456789abcdef" * 1000)
    write("grow", "short")


def mmap_change():
    import mmap
    fd = os.open("m", os.O_RDWR)
    m = mmap.mmap(fd, 0)
    m[10:14] = b"MMAP"
    m[9000:9003] = b"xyz"
    m.close()
    os.close(fd)
    fd = os.open("grow", os.O_RDWR)
    os.ftruncate(fd, 9000)
    m = mmap.mmap(fd, 0)
    m[2:4] = b"!!"
    m[8000:8004] = b"tail"
    m.flush()
    m.close()
    os.close(fd)


case("mmap", "writes through a shared mapping (mmap MAP_SHARED) are undone", mmap_setup, mmap_change, "main ram")


def db_setup():
    import sqlite3
    c = sqlite3.connect("db.sqlite")
    c.execute("create table t(id integer primary key, v text)")
    c.executemany("insert into t(v) values(?)", [("value %d" % i * 5,) for i in range(800)])
    c.commit()
    c.close()


def db_change(wal=False):
    import sqlite3
    c = sqlite3.connect("db.sqlite")
    if wal:
        need(c.execute("pragma journal_mode=wal").fetchone()[0] == "wal", "no WAL mode")
    c.execute("update t set v = v || '!' where id % 3 = 0")
    c.execute("delete from t where id % 5 = 0")
    c.commit()
    c.executemany("insert into t(v) values(?)", [("again %d" % i,) for i in range(300)])
    c.commit()
    c.execute("create index i on t(v)")
    c.commit()
    need(c.execute("pragma integrity_check").fetchone()[0] == "ok", "sqlite integrity")
    c.close()


case("sqlite", "a Python program changing a sqlite database (rollback journal files) is undone", db_setup, db_change, "main disk")
case("sqlite-wal", "a sqlite database switched to WAL mode (shared memory file) is undone", db_setup, lambda: db_change(True), "full ram")


@scenario("git", "git commit, git reset --hard and git clean -fdx are undone one by one, git fsck stays clean")
def git_flow(base):
    d = fresh(base, "git")
    env = "export HOME=%s GIT_CONFIG_NOSYSTEM=1; " % d
    must(env + "git init -q w && cd w && git config user.name T && git config user.email t@ferrox && git config gc.auto 0 && echo a > a && "
         "mkdir src && seq 500 > src/b && echo build/ > .gitignore && git add . && git commit -qm one && mkdir build && echo o > build/x.o && echo loose > loose", d)
    w = d + "/w"
    s0 = snap(w)
    c1 = K.run(env + "echo work >> a && rm src/b && git add -A && git commit -qm two && git tag v2", cwd=w)
    s1 = snap(w)
    c2 = K.run(env + "echo junk >> a && git reset -q --hard HEAD~1", cwd=w)
    s2 = snap(w)
    c3 = K.run(env + "git clean -qfdx", cwd=w)
    need(c1.rc == c2.rc == c3.rc == 0, "git failed:", c1, c2, c3)
    need(not os.path.exists(w + "/build") and not os.path.exists(w + "/loose"), "git clean left files")
    undo_ok(c3.id)
    same(w, s2, "git clean undone:")
    undo_ok(c2.id)
    same(w, s1, "git reset undone:")
    need(must(env + "git log --format=%s", w).split() == ["two", "one"], "git log after undoing the reset")
    undo_ok(c1.id)
    same(w, s0, "git commit undone:")
    must(env + "git fsck --strict 2>&1 && test -z \"$(git tag)\"", w)


# ---- 명령을 나누는 규칙 ---------------------------------------------------------------------------------

@scenario("step-back", "undo again and again goes further back, redo comes forward again", "main disk")
def step_back(base):
    d = fresh(base, "step-back")

    def go():
        for i in (1, 2, 3):
            must("echo %d > f; echo %d > only%d" % (i, i, i))
        seen, ids = [], []
        for verb in ("undo", "undo", "undo", "redo", "redo", "undo"):
            ids.append(answered(verb + " last", *K.request(verb + " last"))[0][2])
            seen.append(read("f").strip() if os.path.exists("f") else "-")
        need(seen == ["2", "1", "-", "1", "2", "1"], "f after undo undo undo redo redo undo:", seen)
        need(ids == [ids[0], ids[1], ids[2], ids[2], ids[1], ids[1]] and len(set(ids)) == 3, "command numbers:", ids)
        need(sorted(os.listdir(".")) == ["f", "only1"], os.listdir("."))
    inside(go, "each", d)


@scenario("undo-to", "undo to ID goes back over several commands at once and names them, newest first", "main")
def undo_to(base):
    d = fresh(base, "undo-to")
    snaps, ids = [], []
    for line in ("echo 1 > f; mkdir a", "echo 2 > f; echo x > a/x", "mv a b; echo y > b/y", "rm -r b; echo 4 >> f"):
        snaps.append(snap(d))
        ids.append(K.run(line, cwd=d).id)
    after = snap(d)
    reply = undo_ok(ids[1], "to")
    same(d, snaps[1], "after undo to the second command:")
    need([x for x in reply[0][2:] if x] == [str(i) for i in reversed(ids[1:])], "reply names", reply[0], "for", ids)
    for i in ids[1:]:
        undo_ok(i, "redo")
    same(d, after, "after redoing all three:")
    rc, out = prog("to", ids[0])
    need(rc == 0 and "undid 4 commands" in out, "undo to:", rc, out[-300:])
    same(d, snaps[0], "after the undo to command:")


@scenario("grouping", "a | tee b > c is one command, two lines of a script are two (undo each)")
def grouping(base):
    d = fresh(base, "grouping")
    write(d + "/script", "seq 5 | tee b > c\nseq 3 > d\nseq 7 | sort -r | tee e > /dev/null\n")
    top = max([h["cmd"] for h in K.history()] or [0])
    rc, out = prog("each", "--", "sh", d + "/script", cwd=d)
    need(rc == 0, "undo each -- sh script:", rc, out[-300:])
    new = [h for h in K.history() if h["cmd"] > top]
    need(len(new) == 3 and [h["names"] for h in new] == [2, 1, 1], "three commands with 2, 1 and 1 new names, got", new)
    need(len({h["session"] for h in new}) == 1, "one session:", new)
    undo_ok(new[0]["cmd"])
    need(sorted(os.listdir(d)) == ["d", "e", "script"], "after undoing the pipeline:", os.listdir(d))


@scenario("run-is-one", "undo run -- sh script is one command however many programs it starts; it passes the exit code on")
def run_is_one(base):
    d = fresh(base, "run-is-one")
    before = snap(d)
    ident, rc, out = recorded("sh", "-c", "seq 5 > a; (seq 6 > b) & wait; seq 7 | tee c > d; mkdir e; exit 7", cwd=d)
    need(rc == 7, "exit code", rc, out[-200:])
    need(sorted(os.listdir(d)) == list("abcde"), os.listdir(d))
    rc, out = prog(ident)
    need(rc == 0 and "undid command %d" % ident in out, "undo:", rc, out[-300:])
    same(d, before, "after undo:")


@scenario("temp-files", "files made and deleted again by the same command leave no history and hold no memory")
def temp_files(base):
    d = fresh(base, "temp-files")
    before = snap(d)
    held = K.counters()["held_ram"] + K.counters()["held_disk"]
    c = K.run("seq 400000 > big; mkdir t; for i in 1 2 3 4 5; do echo $i > t/$i; done; mv big t/; rm -r t", cwd=d)
    need(c.rc == 0, c)
    e = K.entry(c.id)
    need(not e or (e["names"] == 0 and e["files"] == 0), "history entry", e)
    grown = K.counters()["held_ram"] + K.counters()["held_disk"] - held
    need(grown < 64 * 1024, "%d bytes held for files that are gone" % grown)
    after = snap(d)
    need([p for p in diff(before, after) if "mtime" not in p] == [], diff(before, after))


@scenario("parallel", "two commands running at the same time in different directories are undone on their own, in either order")
def parallel(base):
    d = fresh(base, "parallel")
    must("mkdir a b; echo 0 > a/f; echo 0 > b/f", d)
    before = {n: snap(d + "/" + n) for n in "ab"}
    line = "for i in $(seq 25); do echo $i > n$i; echo $i >> f; mv n$i m$i; done"
    p = [K.run(line, cwd=d + "/" + n, wait=False) for n in "ab"]
    for c in p:
        need(os.waitpid(c.pid, 0)[1] == 0, "background command failed")
    after = {n: snap(d + "/" + n) for n in "ab"}
    undo_ok(p[0].id)
    same(d + "/a", before["a"], "a after its undo:")
    same(d + "/b", after["b"], "b must not change:")
    undo_ok(p[1].id)
    same(d + "/b", before["b"], "b after its undo:")


@scenario("mmap-live", "a program that keeps a file mapped sees the old content after undo", "main ram")
def mmap_live(base):
    import mmap
    d = fresh(base, "mmap-live")
    write(d + "/m", "old!" * 3000)
    fd = os.open(d + "/m", os.O_RDONLY)
    m = mmap.mmap(fd, 0, prot=mmap.PROT_READ)
    need(m[8000:8004] == b"old!", "mapping")
    c = K.run("printf NEW! | dd of=m bs=1 seek=8000 conv=notrunc 2>/dev/null", cwd=d)
    need(m[8000:8004] == b"NEW!", "the mapping does not follow write():", bytes(m[8000:8004]))
    undo_ok(c.id)
    need(m[8000:8004] == b"old!", "the mapping still shows", bytes(m[8000:8004]), "after undo")
    m.close()
    os.close(fd)


# ---- 부딪힘 -------------------------------------------------------------------------------------------

def conflict_lines(reply, word="conflict"):
    return {l[1].rsplit("/", 1)[-1]: l[2:] for l in reply if l[0] == word and len(l) >= 4}


@scenario("conflict", "undo is refused when a later command changed the same file: it names the file and the command, nothing changes", "main")
def conflict(base):
    d = fresh(base, "conflict")
    must("echo 1 > one; echo 2 > two; echo 3 > three; mkdir gone; echo x > gone/x", d)
    before = snap(d)
    a = K.run("echo A > one; echo A > two; echo A > three; rm -r gone; echo A > new", cwd=d)
    b = K.run("echo B >> two", cwd=d)
    now = snap(d)
    for verb in ("check", "undo"):
        reply = refused(verb, K.request("%s %d" % (verb, a.id)), "EEXIST")
        need(conflict_lines(reply).get("two") == ["command %d" % b.id, "content"], verb, "reply:", reply[:6])
        same(d, now, "after the refused %s:" % verb)
    was = K.entry(a.id)
    need(b.id in was["later"], "/proc/undo later:", was)
    rc, out = prog(a.id)
    need(K.entry(a.id) == was, "the refused undo changed the record:", was, K.entry(a.id))
    need(rc == 1 and "two" in out and "command %d" % b.id in out, "undo program:", rc, out[-400:])
    same(d, now, "after the refused undo program:")
    undo_ok(b.id)
    undo_ok(a.id)
    same(d, before, "after undoing the later command first:")


@scenario("inherited", "a file the command got already open (its log) is undone too; a refused undo does not lose it, a later writer only leaves it out", "main disk")
def inherited(base):
    d = fresh(base, "inherited")
    must("echo keep > log; echo 0 > f", d)
    before = snap(d)
    fd = os.open(d + "/log", os.O_WRONLY | os.O_APPEND)
    try:
        os.set_inheritable(fd, True)
        a = K.run("echo A >&%d; echo A > f" % fd, cwd=d)
        b = K.run("echo B > f", cwd=d)
        for skip in (False, False):    # 두 번 거절해도 기록이 그대로예요.
            was = K.entry(a.id)
            refused("undo", K.undo(a.id, skip), "EEXIST")
            need(K.entry(a.id) == was and was["files"] == 2, "the refused undo changed the record:", was, K.entry(a.id))
        undo_ok(b.id)
        undo_ok(a.id)
        same(d, before, "after undo:")
        c = K.run("echo C >&%d; echo C > f" % fd, cwd=d)
        os.write(fd, b"later\n")
        reply = undo_ok(c.id)
        need(any(l[0] == "skipped" for l in reply) and read(d + "/log") == "keep\nC\nlater\n" and read(d + "/f") == "0\n", reply[:6], read(d + "/log"))
    finally:
        os.close(fd)


@scenario("mounted", "undo does not take away a directory while a file system is mounted on it", "main")
def mounted(base):
    d = fresh(base, "mounted")
    before = snap(d)
    a = K.run("mkdir mp", cwd=d)
    must("mount -t tmpfs none %s/mp" % d)
    try:
        reply = refused("undo", K.undo(a.id), "EEXIST")
        need(any(l[0] == "conflict" and l[3] == "mounted" for l in reply), reply[:6])
        rc, out = prog(a.id)
        need(rc == 1 and "umount" in out, "undo program:", rc, out[-300:])
    finally:
        must("umount %s/mp" % d)
    undo_ok(a.id)
    same(d, before, "after umount and undo:")


@scenario("inside", "undo called by a program inside the command that changed files is refused, not guessed (undo from a script, from python)")
def inside_own(base):
    d = fresh(base, "inside")
    write(d + "/first", "1\n")

    def go():
        sh("rm first", d)
        rc, out = sh("echo 2 > second; undo; echo rc=$?", d)
        need("rc=1" in out and "inside command" in out, "undo in a script:", out)
        need(os.path.exists(d + "/second") and not os.path.exists(d + "/first"), "the refused undo changed something:", os.listdir(d))
        rc, out = sh("undo", d)          # 스크립트가 끝난 뒤에는 그 스크립트가 마지막 명령이에요.
        need(rc == 0 and os.listdir(d) == [], "undo after it:", rc, out, os.listdir(d))
        rc, out = sh("undo; echo rc=$?", d)
        need("rc=0" in out and os.listdir(d) == ["first"], "undo by a script that changed nothing itself:", out, os.listdir(d))
    inside(go, "on")
    rc, out = inside(lambda: list(prog()), "on")
    need(rc == 1 and "nothing to undo in this shell" in out and "undo list" in out, "a new shell does not hear of the others:", rc, out)


@scenario("lost-own", "rm of something too big, then undo on the same line: refused, and no older command is undone instead", "main ram")
def lost_own(base):
    d = fresh(base, "lost-own")
    must("echo 1 > first; head -c 3145728 /dev/zero > huge", d)

    def go():
        sh("rm first", d)
        rc, out = sh("rm huge; undo; echo rc=$?", d)
        need("rc=1" in out and "cannot be undone" in out and os.listdir(d) == [], "undo after a change that was too big:", out, os.listdir(d))
    with_ram_limit(1, lambda: inside(go, "on"))


@scenario("cwd-moved", "a process inside a folder follows it when undo or redo moves it", "main disk")
def cwd_moved(base):
    d = fresh(base, "cwd-moved")
    must("mkdir -p a/in b/in", d)
    os.chdir(d + "/a/in")
    try:
        c = K.run("mv a c; mv b a; mkdir a/x; mv a/in a/x/deep", cwd=d)
        where = [os.getcwd()]
        undo_ok(c.id)
        where.append(os.getcwd())
        write("made-here", "1\n")
        need(os.path.exists(d + "/a/in/made-here"), "the current folder after undo is another one:", os.listdir(d + "/a/in"))
        os.unlink("made-here")
        undo_ok(c.id, "redo")
        where.append(os.getcwd())
    finally:
        os.chdir("/")
    need(where == [d + "/c/in", d + "/a/in", d + "/c/in"], "the current folder after mv, undo, redo:", where)


@scenario("names", "undo list names what the shell itself did by the file it changed")
def names(base):
    d = fresh(base, "names")
    ids = [K.run("echo 1 > %s" % n, cwd=d).id for n in ("a", "b")]

    def go():
        with open(d + "/mine", "w"):
            pass
        return int(K.status()["command"]) or max(h["cmd"] for h in K.history())
    inside(go, "on")
    whats = [h["what"] for h in K.history() if h["cmd"] > ids[1]]
    need(any(w.startswith("(") and w.endswith(" created " + d + "/mine") for w in whats), whats)


@scenario("conflict-skip", "undo -s leaves the conflicting file alone and undoes the rest", "main disk")
def conflict_skip(base):
    d = fresh(base, "conflict-skip")
    must("echo 1 > one; echo 2 > two; mkdir gone; echo x > gone/x", d)
    a = K.run("echo A > one; echo A > two; rm -r gone; echo A > new; mkdir dir", cwd=d)
    b = K.run("echo B >> two; echo B > dir/b", cwd=d)
    now = snap(d)
    rc, out = prog("-p", a.id)
    need(rc == 1, "undo -p of a conflict:", rc, out[-400:])
    rc, out = prog("-p", "-s", a.id)
    need(rc == 0 and "two" in out and "left alone" in out, "undo -p -s:", rc, out[-400:])
    same(d, now, "after the previews:")
    rc, out = prog("-s", a.id)
    need(rc == 0 and "two" in out and "left alone" in out, "undo -s:", rc, out[-400:])
    got = {n: read(d + "/" + n) for n in ("one", "two", "gone/x", "dir/b")}
    need(got == {"one": "1\n", "two": "A\nB\n", "gone/x": "x\n", "dir/b": "B\n"}, got)
    need(not os.path.exists(d + "/new"), "new is still there")
    undo_ok(b.id)
    need(read(d + "/two") == "A\n" and not os.path.exists(d + "/dir/b"), "undoing the later command after undo -s")


@scenario("conflict-redo", "redo is refused when something new used the names in between")
def conflict_redo(base):
    d = fresh(base, "conflict-redo")
    write(d + "/f", "0\n")
    a = K.run("echo A > f; echo A > n", cwd=d)
    undo_ok(a.id)
    b = K.run("echo B > f; echo B > n", cwd=d)
    now = snap(d)
    refused("redo", K.redo(a.id), "EEXIST")
    same(d, now, "after the refused redo:")
    undo_ok(b.id)
    undo_ok(a.id, "redo")
    need(read(d + "/f") == "A\n", "redo after undoing the newer one")


@scenario("redo-times", "undo and redo in any order of ln, then a write, brings the file's own time back", "main disk")
def redo_times(base):
    d = fresh(base, "redo-times")
    write(d + "/f", "0\n")
    first = snap(d)
    a = K.run("ln f g", cwd=d)
    linked = snap(d)
    time.sleep(0.02)
    b = K.run("echo B >> f", cwd=d)
    last = snap(d)
    for turn in range(2):
        undo_ok(b.id)
        same(d, linked, "undo of the write, turn %d:" % turn)
        undo_ok(a.id)
        same(d, first, "undo of ln, turn %d:" % turn)
        undo_ok(a.id, "redo")
        same(d, linked, "redo of ln, turn %d:" % turn)
        undo_ok(b.id, "redo")
        same(d, last, "redo of the write, turn %d:" % turn)


@scenario("conflict-inside", "undo does not remove a new directory that got files from a later command", "main")
def conflict_inside(base):
    d = fresh(base, "conflict-inside")
    a = K.run("mkdir -p x/y", cwd=d)
    b = K.run("echo B > x/y/b", cwd=d)
    now = snap(d)
    reply = refused("undo", K.undo(a.id), "EEXIST")
    need(any(l[0] == "conflict" and l[2] == "command %d" % b.id for l in reply), reply[:6])
    same(d, now, "after the refused undo:")


@scenario("conflict-outside", "a change by a program that is not recorded (a service) is a conflict too, and undo keeps its files", "main disk")
def conflict_outside(base):
    d = fresh(base, "conflict-outside")
    need("mode\tnone" in outside("cat /proc/self/undo"), "a service is recorded:", outside("cat /proc/self/undo"))
    must("echo 1 > content; echo 1 > name; echo 1 > deleted; echo 1 > fine", d)
    a = K.run("echo A > content; rm name; echo A > deleted; mkdir dir; echo A > fine", cwd=d)
    outside("echo O >> content; echo O > name; rm deleted; echo O > dir/o", d)
    now = snap(d)
    reply = refused("undo", K.undo(a.id), "EEXIST")
    lines = conflict_lines(reply)
    need(lines.get("content", [""])[0] == "outside" and lines.get("name", [""])[0] == "outside", reply[:8])
    same(d, now, "after the refused undo:")
    need(K.entry(a.id)["later_outside"] is True, K.entry(a.id))
    answered("undo skip", *K.undo(a.id, skip=True))
    got = {n: read(d + "/" + n) for n in ("content", "name", "dir/o", "fine")}
    need(got == {"content": "A\nO\n", "name": "O\n", "dir/o": "O\n", "fine": "1\n"}, "after undo -s:", got)


@scenario("last-outside", "undo without a number from a program that is not recorded (ssh host undo) leaves the lines of a shell in use alone")
def last_outside(base):
    d = fresh(base, "last-outside")
    shell = subprocess.Popen(["undo", "on", "sh"], stdin=subprocess.PIPE, cwd=d, text=True)
    shell.stdin.write("echo 1 > typed\n")
    shell.stdin.flush()
    need(wait_until(lambda: os.path.exists(d + "/typed")), "the shell did nothing")
    out = outside("undo -p; true")
    need(d not in out, "it chose a line of a shell in use:", out)
    must("undo run -- sh -c 'echo 1 > job'", d)
    out = outside("undo -p")
    need(d + "/job" in out and "typed" not in out, "not the last undo run:", out)
    shell.stdin.close()
    shell.wait(20)


@scenario("undo-to-stops", "undo to ID stops at the first conflict and keeps the older commands")
def undo_to_stops(base):
    d = fresh(base, "undo-to-stops")
    must("echo 0 > a; echo 0 > b; echo 0 > c", d)
    ids = [K.run("echo 1 > %s" % n, cwd=d).id for n in "abc"]
    outside("echo O > b", d)
    refused("undo to", K.request("to %d" % ids[0]), "EEXIST")
    got = [read(d + "/" + n).strip() for n in "abc"]
    need(got == ["1", "O", "0"], "a, b, c are", got)


# ---- 도는 명령, 미리 보기, 끝 코드 -----------------------------------------------------------------------

@scenario("running", "a command that still runs cannot be undone (EBUSY); undo -k stops all its processes first", "main")
def running(base):
    d = fresh(base, "running")
    write(d + "/f", "old\n")
    before = snap(d)
    for how in ("request", "program"):
        c = K.run("echo new > f; sleep 300 & echo $! > pid; wait", cwd=d, wait=False)
        need(wait_until(lambda: os.path.exists(d + "/pid") and read(d + "/pid").strip()), "the background command did not start")
        child = int(read(d + "/pid"))
        now = snap(d)
        need(K.entry(c.id)["state"] == "running", K.entry(c.id))
        refused("undo", K.undo(c.id), "EBUSY")
        same(d, now, "after the refused undo:")
        if how == "request":
            answered("kill", *K.request("kill %d" % c.id))
            undo_ok(c.id)
        else:
            rc, out = prog(c.id)
            need(rc == 1 and "running" in out, "undo of a running command:", rc, out[-200:])
            rc, out = prog("-k", c.id)
            need(rc == 0, "undo -k:", rc, out[-300:])
        need(os.WIFSIGNALED(os.waitpid(c.pid, 0)[1]), "the command was not killed")
        need(wait_until(lambda: not os.path.exists("/proc/%d" % child), 5), "its child %d still runs" % child)
        same(d, before, "after %s:" % how)


@scenario("preview", "undo -p shows what would change and changes nothing")
def preview(base):
    d = fresh(base, "preview")
    must("echo 1 > edited; echo 1 > deleted; echo 1 > mode", d)
    before = snap(d)
    c = K.run("echo 2 > edited; rm deleted; echo 2 > created; chmod 600 mode", cwd=d)
    now = snap(d)
    reply = undo_ok(c.id, "check")
    lines = {(l[0], l[1]) for l in reply[1:]}
    need({("content", d + "/edited"), ("restored", d + "/deleted"), ("removed", d + "/created"), ("mode", d + "/mode")} <= lines, reply[:9])
    rc, out = prog("-p", c.id)
    need(rc == 0 and all(d + "/" + n in out for n in ("edited", "deleted", "created", "mode")), "undo -p:", rc, out[-500:])
    same(d, now, "after two previews:")
    need(K.entry(c.id)["state"] == "done", K.entry(c.id))
    reply = undo_ok(c.id)
    need(lines <= {(l[0], l[1]) for l in reply[1:]}, "undo did something else than the preview said:", reply[:9])
    same(d, before, "after undo:")


@scenario("show", "undo show and undo list say what a command changed")
def show(base):
    d = fresh(base, "show")
    must("echo 1 > edited; echo 1 > deleted; echo 1 > mode", d)
    ident, rc, out = recorded("sh", "-c", "echo 2 > edited; rm deleted; echo 2 > created; chmod 600 mode; : show-probe", cwd=d)
    reply = undo_ok(ident, "show")
    info = next((l for l in reply if l[0] == "info"), [])
    need(len(info) == 7 and info[1] == str(ident) and info[2] == "done" and "show-probe" in info[3] and info[4] == "0"
         and info[5].isdigit() and abs(float(info[6]) - time.time()) < 600, "info line:", info)
    lines = {(l[0], l[1]) for l in reply[1:] if len(l) == 2}
    need(lines == {("content", d + "/edited"), ("deleted", d + "/deleted"), ("created", d + "/created"), ("mode", d + "/mode")}, reply[:9])
    rc, out = prog("show", ident)
    need(rc == 0 and all(d + "/" + n in out for n in ("edited", "deleted", "created", "mode")), "undo show:", rc, out[-500:])
    rc, out = prog("list")
    row = [l for l in out.splitlines() if re.match(r"\s*%d\b" % ident, l)]
    need(rc == 0 and row and "done" in row[0] and "show-probe" in row[0], "undo list:", rc, row, out[-300:])
    undo_ok(ident)
    need(K.entry(ident)["state"] == "undone", K.entry(ident))


@scenario("exit-codes", "exit codes: 0 done, 1 nothing to undo or refused, 2 wrong usage; bad requests are refused by the kernel")
def exit_codes(base):
    d = fresh(base, "exit-codes")
    ident, rc, out = recorded("sh", "-c", "echo 1 > f", cwd=d)
    got = []
    for args, want in (((999999999,), 1), (("list",), 0), (("status",), 0), (("-p", ident), 0), ((ident,), 0), ((ident,), 1), (("redo", ident), 0),
                       (("redo", ident), 1), (("show", 999999999), 1), (("nonsense",), 2), (("to",), 2), (("-x",), 2), (("forget",), 2)):
        rc, out = prog(*args)
        if rc != want:
            got.append("undo %s: exit %d, not %d (%s)" % (" ".join(map(str, args)), rc, want, out.strip()[-120:]))
    for text, codes in (("undo 999999999", ("ENOENT",)), ("frobnicate", ("EINVAL",)), ("", ("EINVAL",)), ("   ", ("EINVAL",)), ("undo", ("EINVAL",)),
                        ("undo -1", ("EINVAL", "ENOENT")), ("undo 99999999999999999999999999", ("EINVAL", "ENOENT")), ("undo 0", ("EINVAL", "ENOENT")),
                        ("undo last please", ("EINVAL",)), ("limit ram=-5", ("EINVAL",)), ("limit ram=99999999999999999999", ("EINVAL",)),
                        ("limit disk=101", ("EINVAL",)), ("run loudly", ("EINVAL",)), (b"\xff\x00\x01\xfe", ("EINVAL",)), ("x" * 9000, ("EINVAL",))):
        if text == "":
            continue  # 0바이트 write는 리눅스에서도 그냥 0이에요.
        try:
            refused("%r" % text[:40], K.request(text), *codes)
        except Bad as e:
            got.append(str(e))
    need(not got, " | ".join(got))


@scenario("odd-output", "undo prints escape codes and newlines in file names and command lines as text, one line per change")
def odd_output(base):
    d = fresh(base, "odd-output")
    for n in odd_names():
        try:
            write(d + "/" + n, "x")
        except OSError:
            pass
    count = len(os.listdir(d))
    ident, rc, out = recorded("sh", "-c", "rm -f -- ./*; : '\x1b[2J\x1b]0;title\x07 가\n\"\\ \u202e'", cwd=d)
    need(rc == 0 and not os.listdir(d), "rm:", rc, out[-200:])
    for verb in ("check", "show", "undo"):
        reply = undo_ok(ident, verb)
        body = [l for l in reply[1:] if l[0] != "info"]
        need(len(body) == count and all(len(l) == 2 and l[0] in ("restored", "deleted") for l in body), verb, "lines:", reply[:14])
    for args in (("list",), ("show", ident), ("redo", ident), ("-p", ident), ("list", "-j"), (ident,)):
        rc, out = prog(*args)
        bad = sorted({hex(ord(c)) for c in out if ord(c) < 32 and c != "\n" or "-j" not in args and (0x7f <= ord(c) < 0xa0 or c == "\u202e")})
        need(rc == 0 and not bad, "undo", args, "printed control characters", bad, "rc", rc)


@scenario("demo", "undo demo deletes a folder, brings it back and ends with exit code 0, also for a normal user", "full")
def demo(base):
    for uid in (0, USER):
        rc, out = prog("demo", cwd="/", uid=uid)
        need(rc == 0 and "Everything is back" in out, "undo demo as uid %d:" % uid, rc, out[-500:])


# ---- 기록 --------------------------------------------------------------------------------------------

def audit(last=400):
    # 한 번의 read로 다 받아요. 꽉 찬 기록은 앞줄부터 버려서, 나눠 읽는 사이에 새 줄이 생기면 자리가 밀려 줄이 깨져요.
    fd = os.open("/proc/audit", os.O_RDONLY)
    try:
        text = os.read(fd, 1 << 20).decode("utf-8", "surrogateescape")
    finally:
        os.close(fd)
    out = []
    for line in text.splitlines()[-last:]:
        try:
            out.append(json.loads(line))
        except ValueError:
            raise Bad("not JSON in /proc/audit:", line[:300])
    return out


@scenario("audit", "/proc/audit: every line of a recorded command carries its number (\"cmd\"), undo writes an \"undo\" line")
def audit_lines(base):
    d = fresh(base, "audit")
    ident, rc, out = recorded("sh", "-c", "echo x > f; /bin/true probe-50; mkdir made; rm -f nothing", cwd=d)
    need(K.entry(ident), "command %d is not in /proc/undo" % ident)
    lines = audit()
    mine = [l for l in lines if l.get("cmd") == ident]
    need(any(l["ev"] == "exec" and "probe-50" in l.get("argv", []) for l in mine) and any(l["ev"] == "open" and l["path"] == d + "/f" for l in mine)
         and any(l["ev"] == "mkdir" for l in mine), "lines with cmd %d:" % ident, mine[:5])
    probe = [l for l in lines if l["ev"] == "exec" and "probe-50" in l.get("argv", []) and l["seq"] >= mine[0]["seq"]]
    need(all(l.get("cmd") == ident for l in probe), probe)
    undo_ok(ident)
    refused("a second undo", K.undo(ident))
    last = [l for l in audit() if l["ev"] == "undo" and ident in l.get("cmds", [])]
    need(any(l["op"] == "undo" and l["ret"] == 0 for l in last), "undo events:", last)


@scenario("history", "/proc/undo: every line is valid JSON with all its fields, undo list -j prints the same")
def history(base):
    d = fresh(base, "history")
    ident, rc, out = recorded("sh", "-c", "echo x > 'f \" \\ 한글'; : \"\t\\\" \x01 \udcff\"", cwd=d)
    rows = K.history()
    want = {"cmd", "session", "pid", "uid", "t", "what", "state", "names", "files", "held", "later", "later_outside", "outside", "lost"}
    need(rows and all(want <= set(r) for r in rows), "fields missing:", [sorted(want - set(r)) for r in rows if want - set(r)][:3])
    need([r["cmd"] for r in rows] == sorted(r["cmd"] for r in rows), "not oldest first")
    mine = K.entry(ident)
    need(mine and mine["uid"] == 0 and mine["state"] == "done" and mine["names"] == 1 and abs(mine["t"] - time.time()) < 600
         and mine["what"].startswith("sh -c"), mine)
    rc, out = prog("list", "-j")
    listed = [json.loads(l)["cmd"] for l in out.splitlines() if l]
    need(rc == 0 and ident in listed, "undo list -j:", rc, listed[-5:])
    c = K.run("true; ls / > /dev/null", cwd=d)
    need(K.entry(c.id) is None, "a command that changed nothing is listed:", K.entry(c.id))


@scenario("network", "a command that connected to 127.0.0.1:8081 is undone, and undo says that the connection cannot be")
def network(base):
    d = fresh(base, "network")
    before = snap(d)
    ident, rc, out = recorded("sh", "-c", "wget -q -O page http://127.0.0.1:8081/", cwd=d)
    need(rc == 0 and os.path.getsize(d + "/page") > 0, "wget:", rc, out[-300:])
    text = "connect tcp 127.0.0.1:8081"
    need(text in K.entry(ident)["outside"], K.entry(ident))
    need(["outside", text] in undo_ok(ident, "show"), undo_ok(ident, "show")[:6])
    rc, out = prog(ident)
    need(rc == 0 and "not undoable: " + text in out, "undo:", rc, out[-300:])
    same(d, before, "after undo:")
    last = [l for l in audit() if l["ev"] == "undo" and l.get("op") == "undo" and ident in l.get("cmds", [])]
    need(last and any(text in str(l.get("outside")) for l in last), "audit line:", last)


@scenario("forget", "undo forget ID drops one command, undo forget all drops the history; the files stay")
def forget(base):
    d = fresh(base, "forget")
    a, b = K.run("echo 1 > a", cwd=d), K.run("echo 1 > b", cwd=d)
    now = snap(d)
    rc, out = prog("forget", a.id)
    need(rc == 0 and K.entry(a.id) is None and K.entry(b.id), "undo forget ID:", rc, out[-200:])
    refused("undo of a forgotten command", K.undo(a.id), "ENOENT", "ERANGE")
    rc, out = prog("forget", "all")
    need(rc == 0 and K.entry(b.id) is None, "undo forget all:", rc, out[-200:])
    left = [h for h in K.history() if h["state"] != "running"]
    need(not left, "still there:", left[:3])
    same(d, now, "after forgetting:")


# ---- 보안 --------------------------------------------------------------------------------------------

@scenario("other-user", "a normal user cannot see, undo, redo, kill or forget root's commands, but can undo their own")
def other_user(base):
    d = fresh(base, "other-user")
    os.chmod(d, 0o777)
    write(d + "/root-file", "old\n")
    os.chmod(d + "/root-file", 0o666)      # 쓸 수 있는 파일이어도 남의 명령은 못 되돌려요.
    r = K.run("echo new > root-file", cwd=d)
    bg = K.run("echo b > bg; exec sleep 300", cwd=d, wait=False)
    wait_until(lambda: os.path.exists(d + "/bg"))

    def user():
        for text in ("undo %d", "undo %d skip", "show %d", "check %d", "to %d", "redo %d", "forget %d"):
            refused("user: " + text % r.id, K.request(text % r.id), "ENOENT", "EPERM")
        for text in ("kill %d" % bg.id, "undo %d" % bg.id):
            refused("user: " + text, K.request(text), "ENOENT", "EPERM")
        refused("user: undo last", K.request("undo last"), "ENOENT", "EPERM")
        for text in ("forget all", "limit ram=1"):
            refused("user: " + text, K.request(text), "EPERM")
        seen = [h for h in K.history() if h["uid"] != USER]
        need(not seen, "a user reads", seen[:2])
    try:
        inside(user, None, d, USER)
        need(os.waitpid(bg.pid, os.WNOHANG) == (0, 0), "the user killed root's command")
    finally:
        os.kill(bg.pid, signal.SIGKILL)
        os.waitpid(bg.pid, 0)
    undo_ok(bg.id)
    need(read(d + "/root-file") == "new\n", "root's file changed")
    must("mkdir home; echo 1 > home/f; chown -R 1000:1000 home", d)
    d += "/home"
    now = snap(d)
    u = K.run("echo mine > mine; echo user >> f; mkdir dir; chmod 700 f", cwd=d, uid=USER)
    need(u.rc == 0 and diff(now, snap(d)), u)

    def undo_mine():
        need(K.entry(u.id), "the user does not see their own command")
        undo_ok(u.id)
    inside(undo_mine, None, d, USER)
    same(d, now, "after the user undid their own command:")


@scenario("lost-directory", "a user cannot undo into a directory that root has taken away since")
def lost_directory(base):
    d = fresh(base, "lost-directory")
    must("mkdir share; chmod 777 share; echo 1 > share/f; echo 1 > share/g; chown 1000 share/f share/g", d)
    u = K.run("rm share/f; echo 2 > share/n; echo 2 > share/g", cwd=d, uid=USER)
    need(u.rc == 0, u)
    must("chmod 700 share; chown 0:0 share", d)
    now = snap(d)
    inside(lambda: refused("user undo", K.undo(u.id), "EPERM", "EEXIST") and None, None, "/", USER)
    same(d, now, "after the refused undo:")
    inside(lambda: K.undo(u.id, skip=True) and None, None, "/", USER)
    same(d, now, "after undo -s:")


@scenario("read-only-directory", "undo does not put a file into the user's own directory that is read-only now")
def read_only_directory(base):
    d = fresh(base, "read-only-directory")
    must("mkdir sub; echo x > sub/f; chown -R %d sub" % USER, d)
    a = K.run("rm sub/f", cwd=d, uid=USER)
    must("chmod 500 sub", d)
    refused("undo", inside(lambda: K.undo(a.id), uid=USER), "EPERM")
    need(os.listdir(d + "/sub") == [], os.listdir(d + "/sub"))
    must("chmod 700 sub", d)
    answered("undo", *inside(lambda: K.undo(a.id), uid=USER))
    need(os.listdir(d + "/sub") == ["f"], os.listdir(d + "/sub"))


@scenario("sparse", "a deleted sparse file costs only the blocks it has: it is kept, and older history too", "full ondisk")
def sparse(base):
    d = fresh(base, "sparse")
    must("mkdir old; echo 1 > old/f; truncate -s 3G sparse; echo tail >> sparse", d)
    before = snap_small(d)
    a = K.run("rm -r old", cwd=d)
    b = K.run("rm sparse", cwd=d)
    need(K.entry(b.id)["held"] < 100000, K.entry(b.id))
    undo_ok(b.id)
    undo_ok(a.id)
    need(snap_small(d) == before, "after undo:", snap_small(d), before)


def snap_small(d):
    """3 GiB를 다 읽지 않고 크기와 끝만 봐요."""
    with open(d + "/sparse", "rb") as f:
        f.seek(-5, 2)
        return [os.path.getsize(d + "/sparse"), f.read().decode(), read(d + "/old/f"), os.stat(d + "/sparse").st_mtime_ns]


@scenario("lost-file", "a user cannot use undo to write old text into a file that root owns now")
def lost_file(base):
    d = fresh(base, "lost-file")
    os.chmod(d, 0o777)
    must("echo evil > f; echo evil > m; chmod 4755 m; chown 1000 f m; chmod 4755 m", d)
    u = K.run("echo good > f; chmod 755 m", cwd=d, uid=USER)
    need(u.rc == 0, u)
    must("chown 0:0 f m; chmod 644 f", d)
    now = snap(d)
    for skip in (False, True):
        inside(lambda: K.undo(u.id, skip=skip) and None, None, "/", USER)
        same(d, now, "after the user's undo%s:" % (" -s" if skip else ""))


@scenario("reused-name", "root's file that took the same name in /tmp later is not removed by the user's undo")
def reused_name(base):
    d = fresh(base, "reused-name")
    os.chmod(d, 0o1777)
    u = K.run("echo user > job; mkdir work", cwd=d, uid=USER)
    need(u.rc == 0, u)
    must("rm job; rmdir work; echo root > job; mkdir work; echo root > work/x", d)
    now = snap(d)
    for skip in (False, True):
        def go():
            result = K.undo(u.id, skip=skip)
            if not skip:
                refused("user undo", result, "EEXIST", "EPERM")
        inside(go, None, "/", USER)
        same(d, now, "after the user's undo%s:" % (" -s" if skip else ""))


@scenario("foreign-proc", "writing to another process's /proc/<pid>/undo is refused, for root and for a user")
def foreign_proc(base):
    d = fresh(base, "foreign-proc")
    c = K.run("echo x > f", cwd=d)
    p = subprocess.Popen(["/bin/sleep", "300"])
    q = subprocess.Popen(["/bin/sleep", "300"], preexec_fn=lambda: become(USER))

    def attack():
        for pid in (p.pid, q.pid, os.getppid(), 1):
            for text in ("undo %d" % c.id, "run", "forget all"):
                try:
                    err, reply = K.request(text, "/proc/%d/undo" % pid)
                    need(err, "writing %r to /proc/%d/undo worked:" % (text, pid), reply[:2])
                except OSError:
                    pass
    try:
        inside(attack)
        inside(attack, None, None, USER)
    finally:
        for x in (p, q):
            x.kill()
            x.wait()
    need(read(d + "/f") == "x\n" and K.entry(c.id), "something was undone or forgotten")


def try_reboot(cmd):
    """reboot(2). 막혔으면 errno, 됐으면 0. cmd 0(Ctrl+Alt+Del 끄기)은 돼도 해가 없어요."""
    ctypes.set_errno(0)
    return 0 if libc.syscall(169, 0xfee1dead, 672274793, cmd, 0) == 0 else ctypes.get_errno()


@scenario("foreign-state", "a normal user cannot read which command of root's a process belongs to")
def foreign_state(base):
    path = "/proc/%d/undo" % os.getpid()

    def go():
        try:
            return read(path)
        except OSError as e:
            return errno.errorcode[e.errno]
    need(inside(go, uid=USER) == "EACCES", path, "for a user:", inside(go, uid=USER))
    need("mode" in inside(go), path, "for root")


@scenario("sealed", "inside undo run and undo each even root cannot forget history, change limits, restart recording, reboot or unmount /disk")
def sealed(base):
    d = fresh(base, "sealed")
    before = K.counters()

    def go():
        must("echo x > %s/f; echo x > /disk/sealed50" % d)
        got = []
        for text, codes in (("forget all", ("EPERM",)), ("limit ram=1", ("EPERM",)), ("limit disk=1", ("EPERM",)),
                            ("on", ("EBUSY", "EPERM")), ("each", ("EBUSY", "EPERM")), ("run", ("EBUSY", "EPERM"))):
            try:
                refused(text, K.request(text), *codes)
            except Bad as e:
                got.append(str(e))
        for args in (("forget", "all"), ("limit", "ram=1")):
            rc, out = prog(*args)
            if rc != 1:
                got.append("undo %s: exit %d %s" % (" ".join(args), rc, out[-100:]))
        if K.status().get("sealed") != "1":
            got.append("status says %s" % K.status())
        if try_reboot(0) != errno.EPERM:
            got.append("reboot(CAD_OFF) was not refused with EPERM")
        ctypes.set_errno(0)
        if libc.umount2(b"/disk", 0) == 0:
            got.append("umount /disk worked")
        elif ctypes.get_errno() not in (errno.EPERM, errno.EBUSY):
            got.append("umount /disk: errno %d" % ctypes.get_errno())
        need(not got, " | ".join(got))
    try:
        for words in ("each", "run"):
            inside(go, words)
    finally:
        if not os.path.ismount("/disk"):
            sh("mount $(ls /dev/vdb /dev/vda /dev/hda 2>/dev/null | head -n 1) /disk")
        sh("rm -f /disk/sealed50")
    after = K.counters()
    need((after["limit_ram"], after["limit_disk"]) == (before["limit_ram"], before["limit_disk"]), "limits changed:", after)


@scenario("sandbox", "an agent under undo each -- sandbox -f agent undoes its own change, but undo never writes outside its policy", "main ram")
def sandbox(base):
    d = fresh(base, "sandbox")
    must("mkdir in out; echo 1 > in/f; echo 1 > out/f", d)
    rc, out = prog("each", "--", "sandbox", "-f", "agent", "--", "/bin/sh", "-c",
                   "/bin/sh -c 'echo 2 > in/f; echo 2 > in/n'; /bin/cat in/f; undo; echo rc=$?; /bin/cat in/f; undo forget all; echo forget=$?", cwd=d)
    need("rc=0" in out and read(d + "/in/f") == "1\n" and not os.path.exists(d + "/in/n"), "the agent's own undo:", rc, out[-500:])
    need("forget=1" in out, "the agent could forget:", out[-200:])

    # 같은 기록 안의 명령이라 보이기는 해도, 정책이 못 쓰게 한 곳은 되돌리기로도 못 써요.
    def go():
        top = max([h["cmd"] for h in K.history()] or [0])
        must("echo 3 > in/f; echo 3 > in/new; rm out/f; echo 3 > out/new; chmod 700 out")
        mine = [h["cmd"] for h in K.history() if h["cmd"] > top]
        need(len(mine) == 1, "history:", mine)
        now = snap(d)
        for skip in ("", "-s "):
            rc, out = sh("sandbox -n t50 -r / -x / -w %s/in -- undo %s%d" % (d, skip, mine[0]))
            got = [x for x in diff(now, snap(d)) if x.split()[1 if x[:5] in ("extra", "missi") else 0].startswith("out")]
            need(not got, "undo %swrote outside the policy:" % skip, got[:4], out[-200:])
            if not skip:
                need(rc == 1, "sandboxed undo of a change outside its policy: rc", rc, out[-300:])
                same(d, now, "after the refused undo:")
    inside(go, "each", d)


@scenario("policy-run", "undo run inside a sandbox can be undone from the same sandbox, not from one in another shell", "main ram")
def policy_run(base):
    d = fresh(base, "policy-run")
    line = "sandbox -n %s -r / -x / -w %s -- /bin/sh -c '%s'"

    def go():
        rc, out = sh(line % ("t50a", d, "undo run -- /bin/touch %s/one; undo run -- /bin/touch %s/two; undo; echo rc=$?" % (d, d)))
        need("rc=0" in out and os.listdir(d) == ["one"], "undo inside the sandbox:", rc, out[-300:], os.listdir(d))

    def other():
        rc, out = sh(line % ("t50b", d, "undo; echo rc=$?"))
        need("rc=1" in out and os.listdir(d) == ["one"], "another sandbox undid it:", rc, out[-300:], os.listdir(d))
    inside(go, "on")
    inside(other, "on")


# ---- 자리(예산) ---------------------------------------------------------------------------------------
# 램에 붙드는 양을 보는 시험이라 언제나 /tmp에서 해요.

def with_ram_limit(mib, fn):
    old = K.counters()["limit_ram"]
    answered("forget all", *K.request("forget all"))
    answered("limit", *K.request("limit ram=%d" % mib))
    try:
        need(K.counters()["limit_ram"] == mib << 20, "limit_ram is", K.counters()["limit_ram"])
        fn()
    finally:
        K.request("limit ram=%d" % max(old >> 20, 1))


@scenario("strict", "strict mode with limit ram=1: deleting or overwriting a 3 MiB file fails with ENOSPC and the file is intact", "main ram")
def strict(base):
    d = fresh(base, "strict")
    must("head -c 3145728 /dev/urandom > big; echo small > small", d)
    now = snap(d)

    def go():
        for line in ("rm big", "echo x > big", "cp small big", "mv -T small big", "truncate -s 5 big"):
            c = K.run(line, cwd=d, words="run strict")
            need(c.rc != 0 and "No space left" in c.out, line, "should fail with ENOSPC:", c)
            d1 = [x for x in diff(now, snap(d)) if not x.startswith(".: mtime")]
            need(not d1, "after", line + ":", d1[:4])
        c = K.run("echo changed > small; rm small", cwd=d, words="run strict")
        need(c.rc == 0, "a small change must still work:", c)
        undo_ok(c.id)
        need(read(d + "/small") == "small\n", "undo in strict mode")
        rc, out = prog("run", "-s", "--", "rm", d + "/big")
        need(rc != 0 and os.path.getsize(d + "/big") == 3145728, "undo run -s -- rm:", rc, out[-200:])
    with_ram_limit(1, go)


@scenario("strict-share", "a normal user's strict history cannot fill the limit: root's commands are still kept", "main ram")
def strict_share(base):
    d = fresh(base, "strict-share")
    must("mkdir u r; for i in 1 2 3 4 5 6 7 8; do head -c 200000 /dev/zero > u/$i; head -c 100000 /dev/zero > r/$i; done; chown -R %d u" % USER, d)

    def go():
        c = K.run("n=0; for i in 1 2 3 4 5 6 7 8; do echo x > u/$i && n=$((n+1)); done; echo kept $n", cwd=d, uid=USER, words="run strict")
        kept = int(re.search(r"kept (\d+)", c.out).group(1))
        n = K.counters()
        need(kept < 8 and n["held_ram"] <= n["limit_ram"] // 4 + 65536, "the user's strict command could change", kept, "of 8 files:", n)
        need(os.path.getsize(d + "/u/8") == 200000, "the refused write changed the file")
        before = snap(d + "/r")
        a = K.run("rm r/1 r/2 r/3 r/4", cwd=d)
        undo_ok(a.id)
        same(d + "/r", before, "after root's undo:")
        undo_ok(c.id)
        need(all(os.path.getsize(d + "/u/%d" % i) == 200000 for i in range(1, 9)), "after the user's undo")
    with_ram_limit(1, go)


@scenario("fair-share", "big deletes by a normal user push out their own history, not root's", "main ram")
def fair_share(base):
    d = fresh(base, "fair-share")
    must("mkdir u; for i in 1 2 3 4 5 6 7 8 9; do head -c 200000 /dev/zero > u/$i; done; head -c 300000 /dev/zero > root; chown -R %d u" % USER, d)

    def go():
        r = K.run("rm root", cwd=d)
        ids = [K.run("rm u/%d" % i, cwd=d, uid=USER).id for i in range(1, 10)]
        n = K.counters()
        need(n["held_ram"] <= n["limit_ram"], n)
        undo_ok(r.id)
        undo_ok(ids[-1])
        need(sorted(os.listdir(d + "/u")) == ["9"], os.listdir(d + "/u"))
    with_ram_limit(1, go)


@scenario("many-user", "a normal user undoes 6000 new files in seconds, not minutes", "full ram")
def many_user(base):
    d = fresh(base, "many-user")
    os.chmod(d, 0o777)

    def make():
        for i in range(6000):
            if i % 300 == 0:
                os.mkdir("%d" % (i // 300))
            os.close(os.open("%d/f%d" % (i // 300, i), os.O_WRONLY | os.O_CREAT, 0o644))
    c = K.run(make, cwd=d, uid=USER)
    need(c.rc == 0, c)
    t = time.monotonic()
    inside(lambda: undo_ok(c.id) and None, None, d, USER)
    took = time.monotonic() - t
    need(os.listdir(d) == [], "left behind:", os.listdir(d)[:5])
    need(took < 40, "undo of 6000 files took %.0f s" % took)


@scenario("doors", "writes through a file passed over a socket, by a vfork child and through a mapping held by a child are undone", "main ram")
def doors(base):
    d = fresh(base, "doors")
    for n in ("passed", "vforked", "mapped"):
        write(d + "/" + n, n * 1000)
    before = snap(d)
    mine, theirs = socket.socketpair()
    fd = os.open(d + "/passed", os.O_WRONLY)
    socket.send_fds(mine, [b"x"], [fd])
    os.close(fd)

    def go():
        import mmap
        _, fds, _, _ = socket.recv_fds(theirs, 10, 1)
        os.write(fds[0], b"NEW")
        subprocess.run(["sh", "-c", "echo NEW > vforked"])
        fd = os.open("mapped", os.O_RDWR)
        m = mmap.mmap(fd, 0)
        os.close(fd)
        pid = os.fork()
        if pid == 0:
            m[0:3] = b"NEW"
            os._exit(0)
        os.waitpid(pid, 0)
    c = K.run(go, cwd=d)
    changed = [n for n in ("passed", "vforked", "mapped") if read(d + "/" + n).startswith("NEW")]
    need(c.rc == 0 and len(changed) == 3, c, changed)
    undo_ok(c.id)
    same(d, before, "after undo:")

    def held():
        import mmap
        fd = os.open("mapped", os.O_RDWR)
        m = mmap.mmap(fd, 0)
        return [K.request("run"), len(m)]
    err, reply = inside(held, cwd=d)[0]
    need(err == errno.EINVAL and "shared memory" in str(reply), "a process with a shared mapping could seal itself:", err, reply)


@scenario("other-programs", "undo says that it cannot take back what a service was asked to do, or a changed host name")
def other_programs(base):
    d = fresh(base, "other-programs")
    server = socket.socket(socket.AF_UNIX)
    server.bind(d + "/door")
    server.listen(4)
    name = socket.gethostname()

    def go():
        s = socket.socket(socket.AF_UNIX)
        s.connect(d + "/door")
        s.close()
        write(d + "/file", "x")
        socket.sethostname(name)
    c = K.run(go, cwd=d)
    need(c.rc == 0, c)
    e = K.entry(c.id)
    need(any(t.startswith("message to %s/door" % d) for t in e["outside"]) and "host name set" in e["outside"], e)
    rc, out = prog(c.id)
    need(rc == 0 and "message to" in out and not os.path.exists(d + "/file"), rc, out[-300:])
    server.close()


@scenario("budget", "without strict the oldest history is dropped to make room (a \"drop\" line in /proc/audit) and the newest can still be undone", "main ram")
def budget(base):
    d = fresh(base, "budget")
    must("for i in 1 2 3 4 5 6 7 8; do head -c 300000 /dev/urandom > f$i; done; head -c 3145728 /dev/urandom > huge", d)

    def go():
        dropped = K.counters()["dropped"]
        ids, snaps = [], []
        for i in range(1, 9):
            snaps.append(snap(d))
            c = K.run("rm f%d" % i, cwd=d)
            need(c.rc == 0, c)
            ids.append(c.id)
        n = K.counters()
        need(n["dropped"] > dropped and n["held_ram"] <= n["limit_ram"], n)
        need(any(l["ev"] == "undo" and l.get("op") == "drop" and ids[0] in l.get("cmds", []) for l in audit()), "no drop line for", ids[0])
        now = snap(d)
        refused("undo of the dropped command", K.undo(ids[0]), "ERANGE", "ENOENT")
        same(d, now, "after the refused undo:")
        for i in (7, 6):
            undo_ok(ids[i])
            same(d, snaps[i], "after undoing command %d of 8:" % (i + 1))
        # 혼자서도 자리를 넘는 명령: 그대로 되지만 통째로 못 되돌려요(반만 되돌리면 안 돼요).
        # 그래도 옛 기록은 밀어내지 않아요.
        want = snap(d)
        small = K.run("rm f7", cwd=d)
        c = K.run("echo 2 > note; rm huge; echo 3 > note2", cwd=d)
        need(c.rc == 0 and not os.path.exists(d + "/huge"), c)
        now = snap(d)
        refused("undo of a command that was too big", K.undo(c.id), "ERANGE")
        same(d, now, "after the refused undo:")
        e = K.entry(c.id)
        need(e and e["state"] == "lost" and e["lost"], "history:", e)
        undo_ok(small.id)
        need(snap(d).get("f7") == want["f7"], "the older command after a huge one:", snap(d).get("f7"), want["f7"])
    with_ram_limit(1, go)


@scenario("memory", "a deleted 12 MiB file is held for undo; undo forget all gives the memory back", "main ram")
def memory(base):
    d = fresh(base, "memory")
    answered("forget all", *K.request("forget all"))
    size = min(12 << 20, K.counters()["limit_ram"] // 2) >> 20 << 20
    must("head -c %d /dev/urandom > warm; rm warm" % size, d)
    start = mem_free()
    c = K.run("head -c %d /dev/zero > big" % size, cwd=d)
    c = K.run("rm big", cwd=d)
    need(c.rc == 0, c)
    held = K.counters()["held_ram"]
    need(held >= size and K.entry(c.id)["held"] >= size, "held_ram is %d for a %d byte file" % (held, size), K.entry(c.id))
    used = start - mem_free()
    need(used > size // 2, "MemFree went down by only", used)
    answered("forget all", *K.request("forget all"))
    need(wait_until(lambda: start - mem_free() < 3 << 20, 5), "after forget all %d KiB are still missing" % ((start - mem_free()) >> 10), meminfo())
    need(K.counters()["held_ram"] < 256 * 1024, "held_ram is still", K.counters()["held_ram"])


FLOOD = 20000


def flood_body(changes):
    """작은 바꿈 changes번: 파일 40개에 쓰기, 권한 바꾸기, 잠깐 쓰는 파일."""
    fds = [os.open("f%d" % i, os.O_RDWR) for i in range(40)]
    for i in range(changes // 4):
        fd = fds[i % 40]
        os.pwrite(fd, b"x" * 10, (i * 37) % 4000)
        os.fchmod(fd, 0o600 + i % 8)
        name = "t%d" % i
        os.close(os.open(name, os.O_WRONLY | os.O_CREAT, 0o600))
        os.unlink(name)


def flood(base, changes, commands):
    d = fresh(base, "flood")
    must("for i in $(seq 0 39); do head -c 4000 /dev/zero > f$i; done", d)
    answered("forget all", *K.request("forget all"))
    before = snap(d)
    K.run(lambda: flood_body(400), cwd=d)          # 한 번 돌려서 커널이 처음에 잡는 것들을 다 잡게 해요.
    answered("forget all", *K.request("forget all"))
    start, free = mem_free(), mem_available()
    first = snap(d)
    c = K.run(lambda: flood_body(changes), cwd=d)
    need(c.rc == 0, c)
    used = start - mem_free()
    need(used < 6 << 20, "%d small changes took %d KiB of kernel memory" % (changes, used >> 10))
    need(K.counters()["held_ram"] < 2 << 20, "held_ram", K.counters()["held_ram"])
    undo_ok(c.id)
    same(d, first, "after undoing the flood:")
    for i in range(commands):
        need(K.run(lambda: os.pwrite(os.open("f%d" % (i % 40), os.O_RDWR), b"c%d" % i, 100) and 0, cwd=d).rc == 0, "command %d failed" % i)
    used = start - mem_free()
    need(used < 8 << 20, "%d more commands took %d KiB" % (commands, used >> 10))
    answered("forget all", *K.request("forget all"))
    # 커널 힙은 한번 늘면 안 줄고, 빈 자리는 다음 것이 써요. 그래서 새는지는 "사용 가능"으로 보고(3 MiB: 파이썬 자신이 느는 몫),
    # MemFree는 가장 많이 썼을 때(위의 6 MiB)를 안 넘는지 봐요.
    need(wait_until(lambda: free - mem_available() < 3 << 20, 5), "after forget all %d KiB are not available again" % ((free - mem_available()) >> 10), meminfo())
    most = 3 if changes <= 3000 else 6
    need(wait_until(lambda: start - mem_free() < most << 20, 5), "after forget all %d KiB are still missing" % ((start - mem_free()) >> 10), meminfo())
    need(set(before) == set(snap(d)), "files are missing")


@scenario("flood", "thousands of small changes do not grow kernel memory without bound (3000 changes, 60 commands)", "main ram")
def flood_small(base):
    flood(base, 3000, 60)


@scenario("flood-20000", "20000 small changes in one command and 600 commands do not grow kernel memory without bound", "full ram")
def flood_big(base):
    flood(base, FLOOD, 600)


@scenario("flood-names", "5000 changed files in one command are counted: real memory use stays close to held_ram", "full ram")
def flood_names(base):
    d = fresh(base, "flood-names")
    def make():
        for i in range(5000):
            os.close(os.open("n%d" % i, os.O_WRONLY | os.O_CREAT, 0o644))
    K.run(make, cwd=d)
    answered("forget all", *K.request("forget all"))
    start = mem_free()
    def change():
        for i in range(5000):
            os.chmod("n%d" % i, 0o600)
    c = K.run(change, cwd=d)
    held, used = K.counters()["held_ram"], start - mem_free()
    need(c.rc == 0 and used < 2 * held + (4 << 20), "held_ram says %d KiB, but %d KiB of memory are gone" % (held >> 10, used >> 10))
    undo_ok(c.id)
    need(os.stat(d + "/n4999").st_mode & 0o777 == 0o644, "mode after undo")


# ---- 디스크 -------------------------------------------------------------------------------------------

def space(path):
    s = os.statvfs(path)
    return s.f_bfree, s.f_ffree


def attrs_of(path):
    return {n: os.getxattr(path, n).hex() for n in sorted(os.listxattr(path))}


@scenario("xattr", "extended attributes set, changed and removed by a command (setfattr) come back with undo and redo (stage 48)", "main disk")
def xattr_undo(base):
    d = fresh(base, "xattr")
    if not hasattr(os, "setxattr"):
        raise Skip("this python has no setxattr")
    for n in ("a", "b", "new"):
        write(d + "/" + n, n)
    os.setxattr(d + "/a", "user.keep", b"one")
    os.setxattr(d + "/a", "user.gone", b"x" * 300)
    before = {n: attrs_of(d + "/" + n) for n in ("a", "b")}

    def go():
        os.setxattr("a", "user.keep", b"two")
        os.removexattr("a", "user.gone")
        os.setxattr("a", "user.more", b"3")
        os.setxattr("b", "user.b", b"b" * 1000)
        write("made", "x")
        os.setxattr("made", "user.made", b"m")
        return int(K.status()["command"])
    ident = inside(go, "run", d)
    after = {n: attrs_of(d + "/" + n) for n in ("a", "b")}
    need(before != after, "nothing changed")
    for turn in range(2):
        undo_ok(ident)
        got = {n: attrs_of(d + "/" + n) for n in ("a", "b")}
        need(got == before and not os.path.exists(d + "/made"), "after undo:", got)
        undo_ok(ident, "redo")
        got = {n: attrs_of(d + "/" + n) for n in ("a", "b")}
        need(got == after and attrs_of(d + "/made") == {"user.made": b"m".hex()}, "after redo:", got)


def renameat2(a, b, flags):
    ctypes.set_errno(0)
    if libc.syscall(316, -100, a.encode(), -100, b.encode(), flags) != 0:
        raise OSError(ctypes.get_errno(), "renameat2")


def exchange_setup():
    must("mkdir -p dir/in other; echo in > dir/in/f; echo top > file; echo one > one; echo two > two; echo deep > other/deep")


def exchange_change():
    renameat2("one", "two", 2)
    renameat2("dir", "other/deep", 2)
    fd = os.open("file", os.O_RDWR)
    if libc.fallocate(fd, 0, ctypes.c_long(0), ctypes.c_long(20000)) != 0:
        raise OSError(ctypes.get_errno(), "fallocate")
    # 램디스크는 KEEP_SIZE를 못 해요(EOPNOTSUPP).
    if libc.fallocate(fd, 1, ctypes.c_long(20000), ctypes.c_long(40000)) != 0 and ctypes.get_errno() != errno.EOPNOTSUPP:
        raise OSError(ctypes.get_errno(), "fallocate KEEP_SIZE")
    os.close(fd)


case("exchange", "names swapped with renameat2(RENAME_EXCHANGE) and room taken with fallocate are undone and redone (stage 48)",
     exchange_setup, exchange_change, "main disk")


@scenario("control", "inside undo run even root cannot ptrace or write into a process outside the recording, inside it can; signals by pidfd and tgkill are noted (stage 48)")
def control(base):
    out = subprocess.Popen(["sleep", "600"])
    try:
        def attach(pid):
            ctypes.set_errno(0)
            if libc.ptrace(16, pid, None, None) != 0:
                return errno.errorcode.get(ctypes.get_errno(), "?")
            os.waitpid(pid, 0x40000000)
            libc.ptrace(17, pid, None, None)
            return "ok"

        def pidfd_getfd(pid):
            fd = libc.syscall(434, pid, 0)
            ctypes.set_errno(0)
            r = libc.syscall(438, fd, 0, 0)
            e = ctypes.get_errno()
            os.close(fd)
            return "ok" if r >= 0 else errno.errorcode.get(e, "?")

        def go():
            mine = subprocess.Popen(["sleep", "600"])
            got = [attach(out.pid), pidfd_getfd(out.pid), attach(mine.pid), pidfd_getfd(mine.pid)]
            fd = libc.syscall(434, out.pid, 0)
            need(libc.syscall(424, fd, signal.SIGCONT, None, 0) == 0, "pidfd_send_signal")
            need(libc.syscall(234, out.pid, out.pid, signal.SIGURG) == 0, "tgkill")
            mine.kill()
            mine.wait()
            with open("%s/control50" % base, "w") as f:
                f.write("x")
            return got + [int(K.status()["command"])]
        got = inside(go, "run")
        need(got[:4] == ["EPERM", "EPERM", "ok", "ok"], "outside ptrace, outside pidfd_getfd, inside ptrace, inside pidfd_getfd:", got)
        rows = [r for r in K.history() if r["cmd"] == got[4]]
        need(rows and all(("signal %d to pid %d" % (s, out.pid)) in str(rows[0]["outside"]) for s in (signal.SIGCONT, signal.SIGURG)), rows)
        need(attach(out.pid) == "ok", "without a sealed recording ptrace must still work")
    finally:
        out.kill()
        out.wait()


@scenario("space", "undo forget all gives back every block and inode that history held", "main disk ondisk")
def space_back(base):
    d = fresh(base, "space")
    K.run("mkdir sp; rmdir sp", cwd=d)
    answered("forget all", *K.request("forget all"))
    start = space(d)
    a = K.run("mkdir sp; cd sp; seq 200000 > big; for i in $(seq 40); do echo $i > $i; done; truncate -s 5000000 holes; echo x >> holes", cwd=d)
    b = K.run("printf Z | dd of=sp/big bs=1 seek=600000 conv=notrunc 2>/dev/null; echo short > sp/7", cwd=d)
    c = K.run("rm -rf sp", cwd=d)
    need(a.rc == b.rc == c.rc == 0, a, b, c)
    held = space(d)
    need(held[0] < start[0] - 300 and held[1] <= start[1] - 42, "history should hold blocks and inodes:", start, held)
    need(K.counters()["held_disk"] >= 1200000, "held_disk", K.counters()["held_disk"])
    for verb in ("undo", "redo", "undo"):
        undo_ok(c.id, verb)
    undo_ok(b.id)
    undo_ok(a.id, "to")
    answered("forget all", *K.request("forget all"))
    # 루트가 디스크면 그 사이 syslogd가 /var/log/messages에 몇 블록을 더 써요(잃어버린 블록은 myfs_inspect --check가 따로 봐요).
    slack = 16 if os.stat(d).st_dev == os.stat("/").st_dev else 0
    # 더 많은 것은 괜찮아요(시작할 때 끝나 가던 프로세스가 쥔 것이 풀렸어요). 모자라면 새는 거예요.
    ok = lambda now: now[0] >= start[0] - slack and now[1] >= start[1]
    need(wait_until(lambda: ok(space(d)), 3), "free blocks and inodes were", start, "and are now", space(d))


@scenario("disk-full", "undo works on a full disk, or is refused with ENOSPC and changes nothing", "full ondisk fill")
def disk_full(base):
    d = fresh(base, "disk-full")
    must("mkdir a; for i in $(seq 60); do echo $i > a/$i; done; seq 20000 > b", d)
    before = snap(d + "/a"), snap(d + "/b")
    # strict: 디스크가 꽉 차도 이 기록은 안 밀려나요(보통 기록은 새로 쓰는 일에 자리를 내줘요. budget 상황이 봐요).
    c = K.run("rm -rf a; printf X | dd of=b bs=1 seek=50000 conv=notrunc 2>/dev/null; truncate -s 70000 b", cwd=d, words="run strict")
    outside("dd if=/dev/zero of=fill bs=65536 2>/dev/null; dd if=/dev/zero of=fill2 bs=4096 2>/dev/null; true", d, 100)
    try:
        need(space(d)[0] == 0, "the disk is not full:", space(d))
        now = snap(d + "/b")
        err, reply = K.undo(c.id)
        if err:
            refused("undo on a full disk", (err, reply), "ENOSPC")
            same(d + "/b", now, "b after the refused undo:")
            need(not os.path.exists(d + "/a"), "a came back by half")
    finally:
        outside("rm -f fill fill2", d)
    if err:
        undo_ok(c.id)
    same(d + "/a", before[0], "a after undo:")
    same(d + "/b", before[1], "b after undo:")


@scenario("read-only", "undo on a disk that is mounted read-only now is refused and works again after remount,rw", "full ondisk")
def read_only(base):
    d = fresh(base, "read-only")
    at = d
    while not os.path.ismount(at):
        at = os.path.dirname(at)
    if at == "/":
        raise Skip("the root disk stays writable")
    write(d + "/f", "old\n")
    before = snap(d)
    c = K.run("echo new > f; echo n > n", cwd=d)
    now = snap(d)
    must("mount -o remount,ro %s" % at)
    try:
        refused("undo on a read-only disk", K.undo(c.id))
        same(d, now, "after the refused undo:")
    finally:
        must("mount -o remount,rw %s" % at)
    undo_ok(c.id)
    same(d, before, "after remount,rw and undo:")


@scenario("unmounted", "undo of a change on a file system that was unmounted since is refused, and the kernel keeps running", "main ram")
def unmounted(base):
    d = fresh(base, "unmounted")
    must("mkdir m && mount -t tmpfs t50 m && echo old > m/f", d)
    try:
        c = K.run("echo new > m/f; echo n > m/n; echo here > beside", cwd=d)
        need(c.rc == 0, c)
        rc, out = sh("umount m", d)
        if rc:      # 기록이 붙들고 있어서 못 내린다고 해도 돼요. 그 명령을 잊으면 내려가야 해요.
            need("usy" in out, "umount:", out)
            answered("forget", *K.request("forget %d" % c.id))
            must("umount m", d)
            return
        now = snap(d)
        refused("undo", K.undo(c.id))
        same(d, now, "after the refused undo:")
    finally:
        sh("umount -l m 2>/dev/null", d)
    need(must("echo alive").strip() == "alive", "sh")


# ---------------------------------------------------------------------------------------------
# 아무 일이나 하기(fuzz)
# ---------------------------------------------------------------------------------------------

NAMES = ["a", "b", "c", "d", "e", "f", "g", "h", "x y", "한글", "long-" + "n" * 60, ".hidden"]
SIZES = [0, 1, 7, 100, 4095, 4096, 4097, 9000, 20000, 49152, 50000, 70000, 200000]


class Ops:
    """씨앗이 정하는 아무 파일 일. 리눅스에서도 똑같이 돌아요."""

    def __init__(self, root, seed):
        self.root, self.rng, self.log = root, random.Random(seed), []

    def scan(self):
        self.dirs, self.files, self.rest, total = [self.root], [], [], 0
        for top, dirs, names in os.walk(self.root):
            for n in sorted(dirs):
                p = os.path.join(top, n)
                (self.rest if os.path.islink(p) else self.dirs).append(p)
            for n in sorted(names):
                p = os.path.join(top, n)
                try:
                    st = os.lstat(p)
                except OSError:
                    continue    # 옆 프로세스가 방금 지웠어요.
                if stat.S_ISREG(st.st_mode):
                    self.files.append(p)
                    total += st.st_size
                else:
                    self.rest.append(p)
        self.dirs.sort()
        self.files.sort()
        self.rest.sort()
        return total

    def new(self):
        return os.path.join(self.rng.choice(self.dirs), self.rng.choice(NAMES))

    def any_file(self):
        return self.rng.choice(self.files) if self.files else self.new()

    def any_thing(self):
        every = self.files + self.rest + self.dirs[1:]
        return self.rng.choice(every) if every else self.new()

    def data(self):
        n = self.rng.choice(SIZES)
        return self.rng.randbytes(n) if self.rng.random() < 0.7 else b"%d," % n * (n // 6)

    def put(self, p, b, how=os.O_TRUNC):
        fd = os.open(p, os.O_WRONLY | os.O_CREAT | os.O_NONBLOCK | how, 0o644)    # NONBLOCK: 이름이 fifo여도 멈추지 않게
        try:
            os.write(fd, b)
        finally:
            os.close(fd)

    def go(self, count):
        for _ in range(count):
            total = self.scan()
            names = [n for n in dir(self) if n.startswith("op_")]
            if total > 2_500_000 or len(self.files) > 60:
                names = ["op_unlink", "op_rmtree", "op_truncate"]
            name = self.rng.choice(names)
            try:
                what = getattr(self, name)()
            except (OSError, ValueError) as e:      # ValueError: 옆 프로세스가 방금 비운 파일의 mmap
                what = "errno %s" % getattr(e, "errno", e)
            self.log.append("%s %s" % (name[3:], str(what).replace(self.root + "/", "")))

    def op_create(self):
        p, b = self.new(), self.data()
        self.put(p, b)
        return p, len(b)

    def op_overwrite(self):
        p, b = self.any_file(), self.data()
        self.put(p, b)
        return p, len(b)

    def op_append(self):
        p, b = self.any_file(), self.data()
        self.put(p, b, os.O_APPEND)
        return p, len(b)

    def op_pwrite(self):
        p, b = self.any_file(), self.data() or b"z"
        fd = os.open(p, os.O_WRONLY | os.O_NONBLOCK)
        try:
            size = os.fstat(fd).st_size
            at = 4_300_000 if self.rng.random() < 0.03 else self.rng.randrange(0, size + 9000)
            os.pwrite(fd, b, at)
        finally:
            os.close(fd)
        return p, at, len(b)

    def op_small_writes(self):
        p = self.any_file()
        fd = os.open(p, os.O_WRONLY | os.O_NONBLOCK)
        try:
            for _ in range(20):
                os.pwrite(fd, b"%d" % self.rng.randrange(1000), self.rng.randrange(60000))
        finally:
            os.close(fd)
        return p

    def op_truncate(self):
        p = self.any_file()
        n = self.rng.choice(SIZES)
        os.truncate(p, n)
        return p, n

    def op_cut_and_grow(self):
        p = self.any_file()
        fd = os.open(p, os.O_RDWR | os.O_NONBLOCK)
        try:
            cut, grow, b = self.rng.choice(SIZES), self.rng.choice(SIZES), self.data()
            os.ftruncate(fd, cut)
            os.pwrite(fd, b, cut + self.rng.randrange(5000))
            os.ftruncate(fd, grow)
        finally:
            os.close(fd)
        return p, cut, len(b), grow

    def op_unlink(self):
        p = self.rng.choice(self.files + self.rest) if self.files + self.rest else self.new()
        os.unlink(p)
        return p

    def op_rename(self):
        a, b = self.any_thing(), self.new()
        os.rename(a, b)
        return a, b

    def op_rename_over(self):
        a, b = self.any_thing(), self.any_thing()
        os.rename(a, b)
        return a, b

    def op_swap(self):
        a, b = self.any_thing(), self.any_thing()
        t = self.root + "/swap.tmp"
        os.rename(a, t)
        try:
            os.rename(b, a)
        finally:
            os.rename(t, b if not os.path.lexists(b) else a if not os.path.lexists(a) else t + "2")
        return a, b

    def op_replace(self):
        p, b = self.any_file(), self.data()
        t = os.path.join(os.path.dirname(p), ".tmp%d" % self.rng.randrange(100))
        self.put(t, b)
        os.replace(t, p)
        return p, len(b)

    def op_mkdir(self):
        p = self.new()
        os.mkdir(p)
        return p

    def op_mkdirs(self):
        p = "/".join([self.new()] + [self.rng.choice(NAMES) for _ in range(self.rng.randrange(1, 4))])
        os.makedirs(p)
        return p

    def op_rmtree(self):
        import shutil
        p = self.rng.choice(self.dirs)
        if p == self.root:
            p = self.any_file()
            os.unlink(p)
        else:
            shutil.rmtree(p)
        return p

    def op_symlink(self):
        p, to = self.new(), self.rng.choice(NAMES)
        os.symlink(to, p)
        return p, to

    def op_link(self):
        a, b = self.any_file(), self.new()
        os.link(a, b)
        return a, b

    def op_chmod(self):
        p, m = self.any_thing(), self.rng.randrange(0o10000)
        if not os.path.islink(p):
            os.chmod(p, m)
        return p, oct(m)

    def op_chown(self):
        p, u = self.any_thing(), self.rng.randrange(3)
        os.chown(p, u, u + 5, follow_symlinks=False)
        return p, u

    def op_utime(self):
        p, t = self.any_thing(), self.rng.randrange(1 << 60)
        os.utime(p, ns=(t, t), follow_symlinks=False)
        return p

    def op_fifo(self):
        p = self.new()
        os.mkfifo(p)
        return p

    def op_temporary(self):
        p, b = self.new() + ".gone", self.data()
        self.put(p, b)
        os.unlink(p)
        return p

    def op_unlinked_write(self):
        p, b = self.any_file(), self.data()
        fd = os.open(p, os.O_RDWR | os.O_NONBLOCK)
        try:
            os.unlink(p)
            os.write(fd, b)
        finally:
            os.close(fd)
        return p

    def op_mmap(self):
        import mmap
        p = self.any_file()
        fd = os.open(p, os.O_RDWR | os.O_NONBLOCK)
        try:
            size = os.fstat(fd).st_size
            if size == 0:
                return p, "empty"
            m = mmap.mmap(fd, 0)
            at = self.rng.randrange(size)
            m[at:at + 1] = b"M"
            m[0:1] = b"m"
            m.close()
        finally:
            os.close(fd)
        return p, at

    def op_change_type(self):
        p = self.any_file()
        os.unlink(p)
        os.mkdir(p)
        self.put(os.path.join(p, "a"), b"was a file")
        return p


def fuzz(base, seed, seconds):
    """기록한 명령들을 만들고, 거꾸로 되돌리며 사진과 맞춰 보고, 다시 하고, 건너뛰어 되돌리고 ... 끝에는 처음으로."""
    d = fresh(base, "fuzz")
    root = d + "/root"
    os.mkdir(root)
    K.track(root)
    rng = random.Random(seed)
    Ops(root, seed).go(12)
    age(root)
    now = snap(root)
    done = []       # (번호, 하기 전 사진, 한 뒤 사진, 한 일)
    undone = []     # 되돌린 것(맨 뒤가 맨 나중에 되돌린 것)
    dead = []       # 되돌린 뒤 새 명령이 생겨서, 다시 하기가 부딪힐 수 있는 것
    n = {"commands": 0, "undo": 0, "redo": 0, "to": 0, "out of order": 0, "refused": 0, "trimmed": 0}
    trail = []

    def fail(why, ops=()):
        last = [int(t[1:]) for t in trail[-1:] if t[1:].isdigit()]
        raise Bad("seed %d, after %s: %s | ops of that command: %s | last steps: %s | %s"
                  % (seed, json.dumps(n), why, " / ".join(ops)[-700:], " ".join(trail[-12:]), json.dumps([K.entry(i) for i in last])))

    def check(want, why, ops):
        got = diff(want, snap(root))
        if loose:
            got = [x for x in got if not dir_time(x, want)]
        if got:
            fail("%s: %d differences: %s" % (why, len(got), "; ".join(got[:5])), ops)

    def dir_time(line, tree):
        """폴더의 mtime만 다른가요?"""
        path, _, what = line.partition(": ")
        return what.startswith("mtime ") and tree.get(path, {}).get("type") == "dir"

    def trim(ident, err):
        """자리가 모자라 커널이 옛 기록을 버렸으면 그 앞은 잊어요. 버린 적이 없는데 못 되돌리면 잘못이에요."""
        if err in (errno.ERANGE, errno.ENOENT) and K.counters()["dropped"] > dropped0:
            n["trimmed"] += 1
            return True
        return False

    def step(ident, verb, want, ops):
        err, reply = K.request("%s %d" % (verb, ident))
        trail.append("%s%d" % (verb[0], ident))
        if err:
            if verb == "undo" and trim(ident, err):
                return False
            fail("%s %d: %s %s" % (verb, ident, errno.errorcode.get(err, err), reply[:5]), ops)
        check(want, "%s %d" % (verb, ident), ops)
        n[verb] += 1
        return True

    # 잠깐 쓰고 지운 파일은 폴더의 mtime만 바꿔요. 커널이 그런 명령을 기록에 안 남기면(바꾼 것이 없으니) 처음으로
    # 돌아갈 때까지 폴더의 mtime은 비교하지 않아요.
    loose = False
    dropped0 = K.counters()["dropped"]
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        r = rng.random()
        if r < 0.55 or not done:
            sub, count = rng.randrange(1 << 40), rng.choice([1, 1, 2, 3, 5, 8, 15])
            pair = rng.random() < 0.1
            log = d + "/log"

            def body():
                if pair and os.fork() == 0:      # 한 명령 안에서 프로세스 둘이 같이
                    twin = Ops(root, sub + 1)
                    try:
                        twin.go(count)
                    finally:
                        write(log + "2", "\n".join(twin.log))
                        os._exit(0)
                o = Ops(root, sub)
                o.go(count)
                write(log, "\n".join(o.log))
                if pair:
                    os.wait()
            c = K.run(body)
            ops = read(log).split("\n") if os.path.exists(log) else []
            if pair and os.path.exists(log + "2"):
                ops += ["(twin)"] + read(log + "2").split("\n")
            if c.rc:
                fail("the command failed: %r" % c, ops)
            n["commands"] += 1
            trail.append("c%d" % c.id)
            after = snap(root)
            changed = diff(now, after)
            if K.entry(c.id):
                done.append((c.id, now, after, ops))
                dead, undone = (dead + undone)[-20:], []
            elif all(dir_time(x, after) for x in changed):
                loose = loose or bool(changed)
            else:
                fail("command %d is not in /proc/undo, but it changed %s" % (c.id, "; ".join(changed[:5])), ops)
            now = after
        elif r < 0.78:
            for _ in range(min(len(done), rng.randrange(1, 5))):
                item = done.pop()
                if not step(item[0], "undo", item[1], item[3]):
                    done = []
                    break
                now = item[1]
                undone.append(item)
        elif r < 0.88 and undone:
            for _ in range(rng.randrange(1, len(undone) + 1)):
                item = undone.pop()
                step(item[0], "redo", item[2], item[3])
                now = item[2]
                done.append(item)
        elif r < 0.94 and (len(done) > 1 or dead):
            # 차례를 어기고: 한가운데 명령만 되돌리거나, 새 명령 뒤에 옛것을 다시 해요. 부딪히면 거절하고 그대로,
            # 되면 거꾸로 했을 때 정확히 제자리로.
            if dead and (len(done) < 2 or rng.random() < 0.3):
                item, verb, back = rng.choice(dead), "redo", "undo"
            else:
                item, verb, back = done[rng.randrange(len(done) - 1)], "undo", "redo"
            said = K.request("check %d" % item[0])[0] if verb == "undo" else None
            check(now, "check %d changed something" % item[0], item[3])
            err, reply = K.request("%s %d" % (verb, item[0]))
            trail.append("x%s%d" % (verb[0], item[0]))
            n["out of order"] += 1
            if said is not None and (said == 0) != (err == 0):
                fail("check %d said %s but undo said %s" % (item[0], said, err), item[3])
            if err:
                n["refused"] += 1
                if err != errno.EEXIST and not trim(item[0], err):
                    fail("%s %d out of order: %s %s" % (verb, item[0], errno.errorcode.get(err, err), reply[:4]), item[3])
                check(now, "refused %s %d" % (verb, item[0]), item[3])
            else:
                # 폴더의 mtime은 봐줘요: 뒤 명령도 그 폴더를 건드렸다면 무엇이 맞는 시각인지 정해져 있지 않아요.
                exact, loose = loose, True
                step(item[0], back, now, item[3])
                loose = exact or bool(diff(now, snap(root)))
        elif len(done) > 1:
            at = rng.randrange(len(done))
            err, reply = K.request("to %d" % done[at][0])
            trail.append("t%d" % done[at][0])
            if err:
                if trim(done[at][0], err):
                    done, now = [], snap(root)
                    continue
                fail("undo to %d: %s %s" % (done[at][0], errno.errorcode.get(err, err), reply[:5]), done[at][3])
            check(done[at][1], "undo to %d" % done[at][0], done[at][3])
            now = done[at][1]
            undone += reversed(done[at:])
            done = done[:at]
            n["to"] += 1
        if loose and not done:
            now, loose = snap(root), False
            dead, undone = (dead + undone)[-20:], []
    while done:
        item = done.pop()
        if not step(item[0], "undo", item[1], item[3]):
            break
    return "ok seed %d: %s" % (seed, ", ".join("%d %s" % (v, k) for k, v in n.items()))


# ---------------------------------------------------------------------------------------------
# 버릴 VM에서만: 봉한 기록 안에서 포맷하고 끄기
# ---------------------------------------------------------------------------------------------

def last(base):
    """돼 버리면 VM이 꺼지거나 /disk가 지워지는 일들. 봉한 기록 안에서는 root도 못 해야 해요."""
    d = fresh(base, "last")
    write("/disk/last50", "old\n")

    def go():
        must("echo new > /disk/last50")
        got = []
        for line in ("fsh -c 'format yes'", "umount -l /disk", "reboot -f", "poweroff -f", "halt -f", "fsh -c poweroff", "poweroff"):
            rc, out = sh(line)
            time.sleep(0.3)
            if not os.path.exists("/disk/last50"):
                got.append("%s took /disk away (rc %d, %s)" % (line, rc, out[-100:]))
        need(not got, " | ".join(got))
        answered("undo", *K.request("undo last"))
        need(read("/disk/last50") == "old\n", "undo after the attacks")
    inside(go, "each", d)
    os.unlink("/disk/last50")
    return "ok"


# ---------------------------------------------------------------------------------------------

def selected(tags, only=None):
    """tags가 모두 있는 상황들(부르는 쪽도 이 목록으로 빠진 줄을 찾아요)."""
    unwanted = {t[1:] for t in tags if t.startswith("!")}
    wanted = {t for t in tags if t != "all" and not t.startswith("!")} if not only else set()
    return [(name, title, fn) for name, title, has, fn in SCENARIOS
            if wanted <= has and not unwanted & has and (not only or re.search(only, name))]


class Lines:
    def __init__(self):
        self.count, self.crc = 0, 0

    def put(self, line):
        line = line.replace("\n", " ~ ").encode("ascii", "backslashreplace").decode()[:1500]
        self.count += 1
        self.crc = zlib.crc32((line + "\n").encode(), self.crc)
        print(line, flush=True)

    def end(self):
        print("end50 %d %08x" % (self.count, self.crc), flush=True)


def alarm(_sig, _frame):
    raise Bad("took longer than two minutes")


def main():
    global K
    argv = sys.argv[1:]
    if "--fake" in argv:
        argv.remove("--fake")
        K = Fake()
    tags, only = [], None
    while "-t" in argv:
        i = argv.index("-t")
        tags.append(argv[i + 1])
        del argv[i:i + 2]
    if "-k" in argv:
        i = argv.index("-k")
        only = argv[i + 1]
        del argv[i:i + 2]
    install, remove = "--install" in argv, "--remove" in argv
    argv = [a for a in argv if a not in ("--install", "--remove")]
    out = Lines()
    signal.signal(signal.SIGALRM, alarm)
    if argv[0] == "space":
        blocks, inodes = space(argv[1])
        if os.stat("/var/log").st_dev == os.stat(argv[1]).st_dev:
            # syslogd와 klogd가 쉬지 않고 적는 기록은 빼고 세요.
            logs = [os.lstat(os.path.join("/var/log", n)) for n in os.listdir("/var/log")]
            blocks, inodes = blocks + sum(l.st_blocks for l in logs) // 8, inodes + len(logs)
        print("space50 %d %d" % (blocks, inodes))
        return
    os.umask(0o022)
    os.makedirs(argv[1], exist_ok=True)
    if argv[0] in ("fuzz", "last"):
        try:
            out.put("%s=%s" % (argv[0], fuzz(argv[1], int(argv[2]), float(argv[3])) if argv[0] == "fuzz" else last(argv[1])))
        except Exception as e:
            out.put("%s=bad %s" % (argv[0], e if isinstance(e, Bad) else traceback.format_exc()[-1200:]))
        out.end()
        return
    if install:
        outside_install()
    for name, _title, fn in selected(tags or ["main"], only):
        began = time.monotonic()
        signal.alarm(120)
        try:
            if K.fake and name not in PLAIN:
                raise Skip("needs the kernel")
            fn(argv[1])
            result = "ok"
        except Skip as e:
            result = "skip %s" % e
        except Bad as e:
            result = "bad %s" % e
        except Exception:
            result = "bad %s" % traceback.format_exc()[-900:]
        signal.alarm(0)
        out.put("%s=%s" % (name, result) if result != "ok" else "%s=ok %.1fs" % (name, time.monotonic() - began))
    if remove:
        outside_remove()
    out.end()


if __name__ == "__main__":
    main()
