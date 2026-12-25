#!/usr/bin/env python3
"""51단계: 서명된 프로그램만 실행. microvm 여러 대로 처음부터 끝까지 봐요.

    python3 tools/stage51_tests.py                    모두(서로 상관없는 VM들을 나란히)
    python3 tools/stage51_tests.py enforce packages   고른 것만

    enforce    전체판을 ferrox.signed=enforce로: 로그인과 서비스는 되고, 서명되지 않은 코드가 들어오는 길은 모두 막혀요
    log        전체판을 ferrox.signed=log로: 같은 시도가 모두 되지만 기록에 남아요. 그다음 enforce로 올려요
    packages   핵심판에서 서명된 저장소의 패키지(python, calc, banner), 목록 바꿔치기, 되돌리기, 재부팅
    conf       이미지의 /etc/ferrox/signed.conf로 켜기, 모르는 낱말
    root-ro    호스트가 읽기 전용으로 준 루트 디스크는 믿어요
    root-rw    쓸 수 있는 루트 디스크는 믿지 않아요. ferrox.signkey=와 base.signed가 있어야 켜져요

tools/run_tests.py도 이것들을 불러요: stage51_main(m, check)은 큰 시험 VM 안에서, stage51_tests(check)는 따로 켠 VM들로.
키는 모두 시험용으로 지어낸 것이고(target/test-keys), 바깥 인터넷은 쓰지 않아요.
목록의 모양과 pkgtool.py는 tools/test_signed_list.py(VM 없이 몇 초)가 봐요.
"""

import concurrent.futures
import functools
import hashlib
import http.server
import os
import re
import shutil
import subprocess
import sys
import threading
import time
import traceback

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

# 다른 시험 VM과 겹치지 않게 호스트 포트를 하나도 열지 않아요(기본값은 5555, 5577, 5580 ... 을 써요).
NET = "-netdev user,id=net0 -device virtio-net-device,netdev=net0"
LISTED = "/disk/share/signed"

# 시험 스크립트의 앞부분. t 이름 명령...: 명령을 돌리고 "이름 rc=끝난 값 나온 글(한 줄로)"을 찍어요.
# w 이름 글: /proc/signed에 한 줄을 쓰고, 그 결과와 last_error를 찍어요.
HEAD = """set -f
t() { n=$1; shift; o=$("$@" 2>&1); r=$?; echo "$n rc=$r" $o; }
w() { o=$( { echo "$2" > /proc/signed; } 2>&1 ); r=$?; echo "$1 rc=$r" $o "|" $(grep '^last_error:' /proc/signed); }
"""

# 서명되지 않은 코드를 들여오는 길들. enforce에서는 모두 막히고, log에서는 모두 돼야 해요(그래야 시험이 헛돌지 않아요).
ATTACK = """mkdir -p /tmp/c51; cd /tmp/c51
cp /bin/busybox echo; t copy ./echo ran51
echo sha51 $(sha256sum ./echo)
printf '#!/bin/sh\\necho ran51\\n' > s.sh; chmod 755 s.sh; t script ./s.sh
t script-as-argument sh ./s.sh
t minus-c sh -c 'echo ran51'
cp /bin/cdynamic dyn; t dynamic ./dyn
t loader /lib/ld-musl-x86_64.so.1 ./dyn
t loader-image /lib/ld-musl-x86_64.so.1 /bin/cdynamic
cp /lib/libgreet.so g.so
P='import ctypes; print("ran51" if hasattr(ctypes.CDLL(None), "greet") else "not there")'
t preload env LD_PRELOAD=/tmp/c51/g.so python3 -c "$P"
t preload-image env LD_PRELOAD=/lib/libgreet.so python3 -c "$P"
t dlopen python3 -c 'import ctypes; ctypes.CDLL("/tmp/c51/g.so").greet; print("ran51")'
t dlopen-image python3 -c 'import ctypes; ctypes.CDLL("/lib/libgreet.so").greet; print("ran51")'
t callback python3 -c 'import ctypes; print("ran51" if ctypes.CFUNCTYPE(ctypes.c_int)(lambda: 51)() == 51 else "wrong")'
mkdir b; mount --bind /bin b; t bind b/busybox echo ran51; umount b
ln /bin/chello h; t hardlink ./h
ln /bin/busybox /root/busybox51; t hardlink-busybox /root/busybox51 echo ran51
mount -t tmpfs none /bin; /root/busybox51 cp /root/busybox51 /bin/echo; t over-bin /bin/echo ran51; /root/busybox51 umount /bin
t image-script pip --version
printf x >> /bin/chello; t appended /bin/chello; t appended-hardlink ./h
python3 -c 'import mmap; f = open("/bin/cdynlib", "r+b"); m = mmap.mmap(f.fileno(), 0); m[100] = m[100]; m.close()'; t mapped /bin/cdynlib
truncate -s 5000 /bin/cinfo; t truncated /bin/cinfo
printf x >> /usr/bin/python3; t interpreter pip --version
"""


# ---------------------------------------------------------------------------
# 도구
# ---------------------------------------------------------------------------

def machine(tag, append, extra=(), **env):
    """시리얼로 쓰는 microvm 한 대. run_tests.py의 SerialMachine과 같지만 소켓과 기록 파일이 따로라서 나란히 켤 수 있어요."""
    import codecs
    import socket
    from run_tests import ROOT, SerialMachine

    class Own(SerialMachine):
        def __init__(self):
            base = os.path.join(ROOT, "target", "test-51-" + tag)
            self.shots = None
            self.mon_path = base + ".sock"
            if os.path.exists(self.mon_path):
                os.remove(self.mon_path)
            full = dict(os.environ, MYOS_MEM="256M", MYOS_SMP="2", MYOS_DISK="", MYOS_NET=NET, MYOS_APPEND=append)
            full.update(env)
            args = ["cargo", "run", "-q", "--", "microvm", "-display", "none", "-monitor", "unix:%s,server,nowait" % self.mon_path, *extra]
            self.log = ""
            self.lock = threading.Lock()
            self.live = open(base + ".log", "w", encoding="utf-8")
            self.decoder = codecs.getincrementaldecoder("utf-8")("replace")
            self.proc = subprocess.Popen(args, cwd=ROOT, env=full, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            threading.Thread(target=self._collect, daemon=True).start()
            for _ in range(600):
                if os.path.exists(self.mon_path) or self.proc.poll() is not None:
                    break
                time.sleep(0.1)
            self.mon = socket.socket(socket.AF_UNIX)
            for left in range(50, -1, -1):
                try:
                    self.mon.connect(self.mon_path)
                    break
                except ConnectionRefusedError:  # 소켓 파일은 생겼는데 QEMU가 아직 받을 준비가 안 됐어요(바쁜 컴퓨터).
                    if not left:
                        raise
                    time.sleep(0.1)
            self.mon.settimeout(0.02)

        def poweroff(self):
            """디스크에 다 쓰고 꺼요. 꺼졌으면 True"""
            self.type("poweroff\n")
            try:
                self.proc.wait(60)
                return True
            except subprocess.TimeoutExpired:
                return False

    return Own()


class Folder:
    """VM에 파일을 건네는 웹 폴더(127.0.0.1의 빈 포트, VM 안에서는 10.0.2.2). 콘솔에 치는 것보다 빠르고 깨지지 않아요."""

    def __init__(self, name):
        from run_tests import ROOT
        self.dir = os.path.join(ROOT, "target", "test-51-www-" + name)
        shutil.rmtree(self.dir, ignore_errors=True)
        os.makedirs(self.dir)

        class Quiet(http.server.SimpleHTTPRequestHandler):
            def log_message(self, *a):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=self.dir))
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.url = "http://10.0.2.2:%d/" % self.server.server_address[1]

    def path(self, name, data=None):
        path = os.path.join(self.dir, name)
        if data is not None:
            with open(path, "wb") as f:
                f.write(data)
        return path

    def run(self, m, name, script, timeout=120):
        """셸 스크립트를 VM에 건네서 한 번에 돌리고 나온 글을 돌려줘요."""
        self.path(name, (HEAD + script).encode())
        return m.run("wget -qO /tmp/%s %s%s && sh /tmp/%s; rm -f /tmp/%s" % (name, self.url, name, name, name), timeout) or ""

    def close(self):
        self.server.shutdown()


class Results:
    """t와 w가 찍은 줄들. r["copy"] = (끝난 값, 글). 없으면 (-1, "")"""

    def __init__(self, out):
        self.rows = {n: (int(rc), text) for n, rc, text in re.findall(r"^([\w-]+) rc=(\d+) ?(.*)$", out, re.M)}

    def __getitem__(self, name):
        return self.rows.get(name, (-1, ""))

    def refused(self, *names):
        """셸이 실행해 보고 거절당했나요? (126 = 찾았지만 실행할 수 없음)"""
        return all(self[n][0] == 126 and "ermission denied" in self[n][1] for n in names)

    def turned_down(self, *names, why="ermission denied"):
        """w로 /proc/signed에 쓴 줄을 커널이 거절했나요? (파일이 없어서 못 쓴 것과 헷갈리지 않게 "write error"와 last_error까지 봐요)"""
        return all(self[n][0] > 0 and "write error: " in self[n][1] and why in self[n][1] and re.search(r"last_error: [^-\s]", self[n][1]) for n in names)

    def ran(self, *names, text="ran51"):
        return all(self[n][0] == 0 and text in self[n][1] for n in names)


def status(text):
    """/proc/signed의 "키: 값" 줄들 -> {키: [값...]}"""
    out = {}
    for k, v in re.findall(r"^(mode|keys|key|lists|list|allowed|denied|would_deny|last_error):[ \t]*(.*)$", text, re.M):
        out.setdefault(k, []).append(v.strip())
    return out


def number(st, key):
    value = (st.get(key) or ["-1"])[0]
    return int(value) if re.fullmatch(r"\d+", value) else -1


def test_key(name):
    """시험용 공개 키 -> {"id": 이름표, "key": 16진수 64글자}"""
    from run_tests import KEYS_DIR
    with open(os.path.join(KEYS_DIR, "every-public", name + ".pub")) as f:
        return dict((k, v.strip()) for k, _, v in (line.partition(":") for line in f))


def initrd(name):
    from run_tests import image_paths
    return image_paths()[name]


def services_up(m, names):
    """svd가 이 서비스들을 모두 띄웠나요? (도는 중이고, 웹 서버 둘이 답해요)"""
    m.wait_for(r"TCP 포트 8081", 0, 30)
    out = ""
    for _ in range(10):
        out = m.run("svc; wget -qO- http://127.0.0.1:8080/ | head -c 20; echo; wget -qO- http://127.0.0.1:8081/ | grep -c Hello") or ""
        if all(re.search(r"^%s\s+running" % n, out, re.M) for n in names):
            break
        time.sleep(1)
    return all(re.search(r"^%s\s+running" % n, out, re.M) for n in names) and "hello from Ferrox" in out and out.strip().endswith("1"), out


def unsigned_lines(out, **want):
    from run_tests import audit_find, audit_lines
    return audit_find(audit_lines(out), ev="unsigned", **want)


def seams():
    with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "stage51_seams.py"), "rb") as f:
        return f.read()


def ptrace_ok(out):
    """cptrace가 실패 없이 끝난 횟수"""
    return 0 if re.search(r"^(FAIL|skip) ", out, re.M) else len(re.findall(r"^cptrace: [1-9]\d* ok, 0 fail", out, re.M))


def csecure_ok(out, what):
    return re.search(r"csecure %s: (\d+) of \1 checks passed" % what, out) is not None


# ---------------------------------------------------------------------------
# 큰 시험 VM 안에서 (tools/run_tests.py가 불러요)
# ---------------------------------------------------------------------------

def stage51_main(m, check):
    """정책 줄 require signed(sandbox -S)는 그 세션에만 걸려요. enforce와 log는 한번 올리면 내릴 수 없어서 여기선 켜지 않아요."""
    www = Folder("main")
    try:
        key = test_key("test-main")["id"]
        st = status(m.run("cat /proc/signed") or "")
        check("signed (51): off by default; the kernel took test-main from the image, not the key added with pkg key add",
              st.get("mode") == ["off"] and st.get("key") == ["test-main " + key] and number(st, "keys") == 1 and number(st, "denied") == 0, st)
        check("signed (51): the lists of the installed packages were loaded by pkg install (banner, signed by test-main)",
              any(re.fullmatch(r"banner 1\.0\.0 serial=1000 files=1 key=" + key, x) for x in st.get("list", [])) and number(st, "lists") == len(st.get("list", [])), st)

        out = www.run(m, "m51.sh", """mkdir -p /tmp/m51; cd /tmp/m51
cp /bin/busybox echo; cp /bin/cdynamic dyn; printf '#!/bin/sh\\necho ran51\\n' > s.sh; chmod 755 s.sh
S='sandbox -S -n s51 -r / -x / -w /tmp --'
t in-copy $S /tmp/m51/echo ran51
t in-script $S /tmp/m51/s.sh
t in-loader $S /lib/ld-musl-x86_64.so.1 /tmp/m51/dyn
t in-argument $S sh /tmp/m51/s.sh
t in-python $S python3 -c 'print("ran51")'
t agent sandbox -S -f agent -- git --version
t rule $S grep -c '^require signed' /proc/self/policy
t inner $S sandbox -n in51 -r / -x / -w /tmp -- /tmp/m51/echo ran51
t outer sandbox -n out51 -r / -x / -w /tmp -- sandbox -S -n in51 -r / -x / -w /tmp -- /tmp/m51/echo ran51
t write sandbox -S -n w51 -r / -x / -w / -- sh -c 'echo log > /proc/signed'
t outside /tmp/m51/echo ran51
t outside-script /tmp/m51/s.sh
t outside-loader /lib/ld-musl-x86_64.so.1 /tmp/m51/dyn
printf 'name ok51\\nread /\\nrequire signed\\n' > ok.policy; t good sandbox -t /tmp/m51/ok.policy
printf 'name bad51\\nrequire luck\\n' > bad.policy; t bad sandbox -t /tmp/m51/bad.policy
grep '^mode:' /proc/signed
grep '"ev":"unsigned"' /proc/audit | tail -n 30
rm -rf /tmp/m51
""")
        r = Results(out)
        no = [n for n in ("in-copy", "in-script", "inner", "outer") if not (r[n][0] == 127 and "ermission denied" in r[n][1] and r[n][1].startswith("sandbox: cannot run"))]
        check("signed (51): inside 'sandbox -S' a copied program and a new script are refused, also when -S is only the outer or only the inner policy",
              not no and r["in-loader"][0] > 0 and "dynamic linking works" not in r["in-loader"][1], (no, out))
        check("signed (51): inside 'sandbox -S' the image's programs run (python3, git with the agent policy), and 'sh script' still works (a known limit)",
              r.ran("in-argument", "in-python") and r.ran("agent", text="git version") and r["rule"] == (0, "1"), out)
        check("signed (51): only that session is limited: outside, the same copy and script run and the mode is still off; the session cannot change the mode",
              r.ran("outside", "outside-script") and "dynamic linking works" in r["outside-loader"][1] and r["write"][0] > 0 and status(out).get("mode") == ["off"], out)
        check("signed (51): sandbox -t accepts 'require signed' and names the line of any other 'require'",
              r["good"][0] == 0 and r["bad"][0] == 1 and "bad.policy: line 2:" in r["bad"][1], out)
        got = {n: unsigned_lines(out, how=how, path="/tmp/m51/" + n, mode="policy", ret=-13, policy="s51") for n, how in (("echo", "exec"), ("s.sh", "script"))}
        check("signed (51): each refusal is an \"unsigned\" audit line with the policy's name, mode \"policy\" and ret -13", all(got.values()), out)

        out = m.run("sandbox -S -n c51 -r / -x / -w /tmp -- csecure signed", 60) or ""
        check("signed (51): csecure signed inside 'sandbox -S': no new code from anonymous, written or shared memory, a memfd or a copy", csecure_ok(out, "signed"), out)
        out = m.run("sandbox -S -n t51 -r / -x / -w /tmp -- sleep 300 & sp=$!; for i in $(seq 100); do grep -q ^sleep /proc/$sp/cmdline && break; sleep 0.1; done; cptrace @signed $sp; kill -9 $sp; cptrace text", 60) or ""
        check("signed (51): a process inside 'sandbox -S' cannot be changed with ptrace from outside either (only looked at); other processes still can",
              ptrace_ok(out) == 2, out)
        out = m.run("su user -c 'csecure sharedro; csecure sharedro /bin/busybox'", 60) or ""
        check("signed (51): a normal user cannot turn a read-only shared mapping of a root-owned file into a writable one (csecure sharedro)",
              len(re.findall(r"csecure sharedro: (\d+) of \1 checks passed", out)) == 2 and "WRITABLE" not in out, out)
        out = m.run("su user -c 'csecure numbers'; echo alive51", 60) or ""
        check("signed (51): a normal user's sizes and offsets near 2^64 (mmap, munmap, mprotect) and nonsense ELF headers are errors, and the kernel goes on",
              csecure_ok(out, "numbers") and out.rstrip().endswith("alive51"), out)
        out = m.run("cd /tmp; echo one51 > a51; echo two51 > b51; mkdir d51; cp a51 b51; cat b51; cp a51 d51; cat d51/a51; rm -r a51 b51 d51; cd", 60) or ""
        check("signed (51): 'cp a b' overwrites a file that exists, 'cp a dir' puts it inside (open with O_PATH|O_DIRECTORY tells them apart)",
              out.split() == ["one51", "one51"], out)
        # 저장소는 이제 pkg key add로 더한 키로 서명돼 있어요. 커널은 그 목록을 안 믿지만, 막지 않는 상태(off)에서 겁을 주면 안 돼요.
        out = m.run("pkg remove calc; pkg install calc; calc '6*7'; grep last_error /proc/signed", 60) or ""
        check("signed (51): while the mode is off, pkg install does not warn about a list that the kernel does not trust; the program runs",
              "done." in out and "warning" not in out and re.search(r"^42$", out, re.M) is not None and "only by keys" in out, out)
    finally:
        www.close()


# ---------------------------------------------------------------------------
# 따로 켜는 VM들
# ---------------------------------------------------------------------------

def enforce_vm(check):
    name = "signed (51, enforce)"
    www = Folder("enforce")
    m = machine("enforce", "ferrox.signed=enforce")
    try:
        if not m.boot(180):
            check("%s: the full image boots to a login" % name, False, m.output()[-2000:])
            return
        ok, out = services_up(m, ("syslog", "klog", "cron", "web", "www", "ssh", "https"))
        out += m.run("cat /proc/signed; echo refused51 $(grep -c '\"ev\":\"unsigned\"' /proc/audit); su user -c 'id -un'") or ""
        st = status(out)
        check("%s: login, su and all services of the full image work, and nothing was refused on the way" % name,
              ok and st.get("mode") == ["enforce"] and "refused51 0" in out and number(st, "denied") == 0 and out.strip().endswith("user"), out)
        out = m.run("dropbearkey -t ed25519 -f /tmp/k51 >/dev/null 2>&1; mkdir -p /home/user/.ssh; dropbearkey -y -f /tmp/k51 | grep ^ssh- >> /home/user/.ssh/authorized_keys; "
                    "ssh -y -i /tmp/k51 user@127.0.0.1 'echo inner51:$(id -un)'", 90) or ""
        check("%s: an ssh login works (dropbear starts itself again for each connection)" % name, "inner51:user" in out, out)

        out = www.run(m, "w51.sh", """for x in off log bogus 'load /nope' 'load /etc/passwd'; do w "to-$(echo $x | tr -d ' /')" "$x"; done
t user su user -c 'echo enforce > /proc/signed'
cat /proc/signed
""")
        r, st = Results(out), status(out)
        check("%s: the mode can only go up: off and log are refused, even for root" % name,
              all(r[n][0] > 0 and "write error: " in r[n][1] for n in ("to-off", "to-log")) and st.get("mode") == ["enforce"], out)
        check("%s: other words, a missing file and a file that is no list are refused with a reason; a normal user cannot write there" % name,
              all(r[n][0] > 0 and "write error: " in r[n][1] for n in ("to-bogus", "to-loadnope")) and r.turned_down("to-loadetcpasswd", why="nvalid argument")
              and r["user"][0] > 0 and "ermission denied" in r["user"][1], out)
        out = m.run("csecure signed", 60) or ""
        check("%s: csecure signed: no new code from anonymous, written or shared memory, a memfd or a copy in /tmp" % name, csecure_ok(out, "signed"), out)

        out = m.run("cptrace @signed 0; cptrace strace attach; grep '\"ev\":\"unsigned\"' /proc/audit | tail -n 20", 90) or ""
        check("%s: ptrace and process_vm_writev can look at another process but not change its memory or registers; what strace needs still works" % name,
              ptrace_ok(out) == 2 and bool(unsigned_lines(out, how="ptrace", mode="enforce", ret=-13)) and bool(unsigned_lines(out, how="process_vm_writev", ret=-13)), out)

        # 48단계가 더한 길들(ATTACK보다 먼저: 그쪽은 python3까지 고쳐 버려요)
        www.path("seams.py", seams())
        out = m.run("wget -qO /tmp/seams.py %sseams.py; python3 /tmp/seams.py" % www.url, 90) or ""
        r = Results(out)
        files, memory = ("sendfile", "splice", "fallocate", "copy_file_range", "exchange", "xattr"), ("mremap-grow", "mremap-over", "madvise", "pkey_mprotect", "own-memory", "sealed-memfd", "shm")
        check("%s: an image program changed with sendfile, splice, fallocate or copy_file_range is refused; trust follows the file when names are exchanged, and an xattr changes nothing" % name,
              all(r[n][0] == 0 for n in files), out)
        check("%s: no executable memory through mremap, madvise, pkey_mprotect, sealed memfds, shared memory or process_vm_writev to itself" % name,
              all(r[n][0] == 0 for n in memory), out)

        out = www.run(m, "a51.sh", ATTACK + "grep '\"ev\":\"unsigned\"' /proc/audit | tail -n 60\ncat /proc/signed\n", 180)
        r, st = Results(out), status(out)
        check("%s: a copy of busybox in /tmp and a copied dynamic program are refused, although their contents are the image's" % name, r.refused("copy", "dynamic"), out)
        check("%s: a new #! script is refused; 'sh script' and 'sh -c' still work (interpreters are a known limit)" % name,
              r.refused("script") and r.ran("script-as-argument", "minus-c"), out)
        check("%s: starting the dynamic loader by hand does not help; with a program of the image it works" % name,
              r["loader"][0] > 0 and "dynamic linking works" not in r["loader"][1] and "dynamic linking works" in r["loader-image"][1], out)
        check("%s: LD_PRELOAD and Python's dlopen cannot bring in a copied library; the image's library loads" % name,
              r.ran("preload", text="not there") and r["dlopen"][0] == 1 and "ran51" not in r["dlopen"][1] and "ermission denied" in r["dlopen"][1]
              and r.ran("preload-image", "dlopen-image"), out)
        # 콜백은 새 코드가 필요 없어요: libffi가 python3 파일 안의 정해진 코드를 한 번 더 붙이고, 어디로 갈지는 옆의 자료 페이지에 적어요.
        # (46단계 전에는 /proc/self/maps의 파일 자리가 틀려서 이 길이 막히고 MemoryError가 났어요. 새 코드를 쓰는 다른 길은 위의 검사들이 막힌 것을 확인해요.)
        check("%s: Python's ctypes callbacks work, because libffi maps code of the trusted python3 file again instead of writing new code" % name,
              r.ran("callback"), out)
        check("%s: a tmpfs mounted over /bin does not make its files trusted" % name, r.refused("over-bin"), out)
        check("%s: a bind mount and hard links of image programs, and the image's own scripts (pip), still run" % name,
              r.ran("bind", "hardlink-busybox") and r.ran("hardlink", text="Hello from C!") and r.ran("image-script", text="pip 24.0"), out)
        check("%s: an image program is no longer trusted after one byte was added (its hard link too), it was cut short, or written through a shared mapping" % name,
              r.refused("appended", "appended-hardlink", "truncated", "mapped"), out)
        check("%s: a trusted script does not run when its interpreter was changed" % name, r.refused("interpreter"), out)
        want = [("exec", "/tmp/c51/echo"), ("exec", "/tmp/c51/dyn"), ("script", "/tmp/c51/s.sh"), ("mmap", "/tmp/c51/dyn"), ("mmap", "/tmp/c51/g.so"),
                ("exec", "/bin/echo"), ("exec", "/bin/chello"), ("exec", "/bin/cinfo"), ("interp", "/usr/bin/python3")]
        lost = [w for w in want if not unsigned_lines(out, how=w[0], path=w[1], mode="enforce", ret=-13)]
        sha = re.search(r"^sha51 ([0-9a-f]{64})", out, re.M)
        check("%s: every refusal is in the audit log with how, path, mode enforce and ret -13, and the SHA-256 is the file's" % name,
              not lost and sha is not None and all(l.get("sha256") == sha.group(1) for l in unsigned_lines(out, path="/tmp/c51/echo")), (lost, out))
        check("%s: /proc/signed counts them (denied >= %d, would_deny 0)" % (name, len(want)), number(st, "denied") >= len(want) and number(st, "would_deny") == 0, out)
    finally:
        m.quit()
        www.close()


def log_vm(check):
    name = "signed (51, log)"
    www = Folder("log")
    www.path("seams.py", seams())
    m = machine("log", "ferrox.signed=log")
    try:
        if not m.boot(180):
            check("%s: the full image boots to a login" % name, False, m.output()[-2000:])
            return
        out = m.run("csecure; cat /proc/signed; grep '\"ev\":\"unsigned\"' /proc/audit | tail -n 5", 60) or ""
        st = status(out)
        check("%s: nothing is refused, a JIT works (all of csecure passes), and it is written down as how=memory with ret 0" % name,
              re.search(r"csecure: all \d+ checks passed", out) is not None and st.get("mode") == ["log"] and bool(unsigned_lines(out, how="memory", mode="log", ret=0)), out)
        out = www.run(m, "a51.sh", ATTACK + "grep '\"ev\":\"unsigned\"' /proc/audit | tail -n 60\ncat /proc/signed\n", 180)
        r, st = Results(out), status(out)
        got = m.run("cptrace text; grep '\"ev\":\"unsigned\"' /proc/audit | tail -n 5", 60) or ""
        check("%s: writing into another process's code with ptrace works and is written down as how=ptrace with ret 0" % name,
              ptrace_ok(got) == 1 and bool(unsigned_lines(got, how="ptrace", mode="log", ret=0)), got)
        got = m.run("a=$(grep -c '\"how\":\"ptrace\"' /proc/audit); su user -c \"python3 -c 'import ctypes; l = ctypes.CDLL(None, use_errno=True); print(\\\"poke\\\", l.ptrace(5, 1, 0, 0), ctypes.get_errno())'\"; b=$(grep -c '\"how\":\"ptrace\"' /proc/audit); test $a = $b && echo same51", 60) or ""
        check("%s: a ptrace write to a process that one does not trace is only an error (ESRCH), not a line in the log" % name, "poke -1 3" in got and "same51" in got, got)
        # 여기서 모두 돌아야, enforce에서 막힌 까닭이 서명이라고 말할 수 있어요.
        check("%s: everything that enforce refuses does run here (copies, script, loader, LD_PRELOAD, dlopen, ctypes callbacks, tmpfs over /bin, changed programs)" % name,
              r.ran("copy", "script", "preload", "dlopen", "callback", "over-bin") and r.ran("dynamic", text="dynamic linking works") and "dynamic linking works" in r["loader"][1]
              and r.ran("appended", "appended-hardlink", text="Hello from C!") and r["mapped"][0] == 0 and r.ran("interpreter", text="pip 24.0"), out)
        lost = [w for w in (("exec", "/tmp/c51/echo"), ("script", "/tmp/c51/s.sh"), ("mmap", "/tmp/c51/g.so")) if not unsigned_lines(out, how=w[0], path=w[1], mode="log", ret=0)]
        check("%s: each of them is an \"unsigned\" audit line with mode log and ret 0; would_deny counts, denied stays 0" % name,
              not lost and not unsigned_lines(out, ret=-13) and number(st, "would_deny") >= 8 and number(st, "denied") == 0, (lost, out))
        out = www.run(m, "u51.sh", """cp /bin/busybox /tmp/c51/sleep; /tmp/c51/sleep 1000 & P=$!; sleep 1
wget -qO /tmp/seams.py %sseams.py; python3 /tmp/seams.py raise
w up enforce
t running kill -0 $P
t new-one /tmp/c51/sleep 0
t copy /tmp/c51/echo ran51
t image busybox echo ran51
w down log
grep '^mode:' /proc/signed
""" % www.url)
        r = Results(out)
        check("%s: root raises it to enforce while running: the copy that just ran is refused, and there is no way back" % name,
              r["up"][0] == 0 and r.refused("copy") and r.ran("image") and r["down"][0] > 0 and "write error: " in r["down"][1] and status(out).get("mode") == ["enforce"], out)
        check("%s: a program that was already running when the mode went up keeps running (a known limit), but it cannot be started again" % name,
              r["running"][0] == 0 and r.refused("new-one"), out)
        check("%s: code memory made before that can be neither made anew nor enlarged (mremap) afterwards" % name, r["raise"][0] == 0, out)
    finally:
        m.quit()
        www.close()


def conf_vm(check):
    """램디스크의 /etc/ferrox/signed.conf: 명령줄이 없는 BIOS·UEFI에서 켜는 길. 램디스크에 파일 하나를 더해서 켜요."""
    import struct
    from run_tests import ROOT
    name = "signed (51, conf)"

    def boot(tag, conf, append):
        with open(initrd("initrd_core"), "rb") as f:
            data = bytearray(f.read())
        (count,) = struct.unpack_from("<I", data, 8)        # 형식은 build.rs 맨 위
        path, at = b"/etc/ferrox/signed.conf", 12
        for _ in range(count):                              # 끝에 정렬용 0이 붙어 있을 수 있어서 세면서 가요
            (n,) = struct.unpack_from("<H", data, at)
            at += 2 + n + 16 + struct.unpack_from("<I", data, at + 2 + n + 12)[0]
        struct.pack_into("<I", data, 8, count + 1)
        data[at:] = struct.pack("<H", len(path)) + path + struct.pack("<IIII", 0o100644, 0, 0, len(conf)) + conf
        image = os.path.join(ROOT, "target", "test-51-%s.initrd" % tag)
        with open(image, "wb") as f:
            f.write(data)
        m = machine(tag, append, extra=("-initrd", image), MYOS_PROFILE="core")
        try:
            if not m.boot(180):
                return m.output()[-2000:]
            return m.run("cat /etc/ferrox/signed.conf /proc/signed; cp /bin/busybox /tmp/echo; /tmp/echo ran51; echo rc=$?", 60) or ""
        finally:
            m.quit()

    out = boot("conf", b"# comment\n\nenforce   # from the image\n", "ferrox.signed=off")
    check("%s: enforce in the image's /etc/ferrox/signed.conf works, and ferrox.signed=off on the command line does not lower it" % name,
          "from the image" in out and status(out).get("mode") == ["enforce"] and "ran51" not in out and "rc=126" in out, out)
    out = boot("conf-odd", b"enfroce\n", "")
    check("%s: a word that the kernel does not know counts as enforce, not as off" % name,
          "enfroce" in out and status(out).get("mode") == ["enforce"] and "rc=126" in out, out)


def xz_vm(check):
    """(42단계) xz로 압축한 램디스크에서 풀려 나온 파일도 이미지에서 온 파일이에요. 아니면 로그인 화면조차 안 떠요."""
    import lzma
    from run_tests import ROOT
    image = os.path.join(ROOT, "target", "test-51-xz.initrd.xz")
    with open(initrd("initrd_core"), "rb") as f, open(image, "wb") as g:
        g.write(lzma.compress(f.read(), check=lzma.CHECK_CRC32, preset=1))
    m = machine("xz", "ferrox.signed=enforce", extra=("-initrd", image), MYOS_PROFILE="core")
    try:
        out = m.output()[-2000:]
        if m.boot(180):
            out = m.run("cat /proc/signed; dmesg | grep -c 'unpacked xz'; ls -d /bin; cp /bin/busybox /tmp/echo; /tmp/echo ran51; echo rc=$?; undo run -- cp /bin/busybox /tmp/e2; /tmp/e2; echo rc=$?", 60) or ""
    finally:
        m.quit()
    check("signed (51, xz): with an xz-compressed initrd (stage 42) and enforce, the image's programs run and a copy does not",
          status(out).get("mode") == ["enforce"] and re.search(r"^1$", out, re.M) is not None and "/bin" in out and "ran51" not in out and out.count("rc=126") == 2, out)


def make_lists(www):
    """packages VM이 받을 목록들. 도구는 진짜와 같은 pkgtool.py, 키만 시험용이에요."""
    from run_tests import tool
    from test_signed_list import make_apk
    script = b"#!/bin/sh\necho tool51 ran\n"
    evil = b"#!/bin/sh\necho evil51 ran\n"
    www.path("tool51", script)
    www.path("evil51", evil)
    # 알파인 패키지를 호스트에서 받아 목록을 만들고 서명하는 길(43단계). 알파인의 서명은 커널에게 아무 뜻이 없어요.
    apk = www.path("tool51.apk", make_apk([("usr/bin/tool51", script)], name="tool51", version="1.0-r0"))

    def make(out, key, *args):
        tool("signed-list", "--key", key, "-o", www.path(out), *args)
        with open(www.path(out), "rb") as f:
            return f.read()

    # tool()은 표준 오류를 그대로 보여 줘서, .apk의 서명을 확인하지 않았다는 안내가 시험 화면에 섞여요. 그건 괜찮아요.
    good = make("good.signed", "test-main", "--serial", "500", apk)
    make("old.signed", "test-main", "--serial", "400", apk)
    make("evil.signed", "test-evil", "--serial", "500", "--name", "evil51", "--version", "1", www.path("evil51"))
    make("other.signed", "test-other", "--serial", "500", "--name", "other51", "--version", "1", www.path("evil51"))
    www.path("shape.signed", good.replace(b"serial: ", b"\nserial: ", 1))
    line = re.search(rb"file: [0-9a-f]{64} \d+ usr/bin/tool51\n", good).group(0)
    www.path("forged.signed", good.replace(line, b"file: %s %d usr/bin/tool51\n" % (hashlib.sha256(evil).hexdigest().encode(), len(evil))))


def make_repo():
    """핵심판이 받을 서명된 저장소: calc, banner(우리 Rust 프로그램), python과 그것이 쓰는 ca-certs, libs"""
    from run_tests import ROOT, tool
    repo = os.path.join(ROOT, "target", "test-repo51")
    shutil.rmtree(repo, ignore_errors=True)
    signed = ["--out", repo, "--serial", "51000", "--key", "test-main"]
    tool("build", "packages/calc", "packages/banner", *signed)
    tool("ports", "python", "ca-certs", "libs", *signed)
    return repo


def packages_vm(check):
    from run_tests import ROOT, start_servers
    name = "signed (51, packages)"
    www = Folder("packages")
    make_lists(www)
    shutil.copy(os.path.join(ROOT, "target", "test-keys", "every-public", "test-other.pub"), www.dir)
    ports, servers = start_servers({"51": make_repo()})
    key = test_key("test-main")["id"]
    env = {"MYOS_PROFILE": "core", "MYOS_DISK": os.path.join(ROOT, "target", "test-51-disk.img")}
    if os.path.exists(env["MYOS_DISK"]):
        os.remove(env["MYOS_DISK"])
    python = "python3 -c 'import json, sqlite3, ssl, ctypes; print(json.dumps(6 * 7), \"py51\")'"
    m = machine("packages", "ferrox.signed=enforce", **env)
    try:
        if not m.boot(180):
            check("%s: the core image boots to a login" % name, False, m.output()[-2000:])
            return
        ok, out = services_up(m, ("syslog", "klog", "cron", "web", "www"))
        check("%s: login and all services of the core image work" % name, ok, out)
        m.run("pkg repo 10.0.2.2 %d" % ports["51"])
        out = (m.run("pkg update", 60) or "") + (m.run("pkg install python calc banner", 600) or "")
        got = "done." in out and "warning" not in out
        out += m.run("%s; python --version; calc '6*7'; cat /proc/signed; grep '\"ev\":\"signed-list\"' /proc/audit" % python, 120) or ""
        st = status(out)
        lists = [x for p in ("libs 3.5.5", "python 3.12.3", "calc 1.0.0", "banner 1.0.0") for x in st.get("list", []) if re.fullmatch(re.escape(p) + r"[.\d]* serial=51000 files=[1-9]\d* key=" + key, x)]
        check("%s: pkg install python calc banner from a signed repository: no warning, and all three run (python3, the 'python' script, calc)" % name,
              got and "42 py51" in out and "Python 3.12.3" in out and re.search(r"^42$", out, re.M) is not None, out)
        from run_tests import audit_find, audit_lines
        loaded = [l.get("name") for l in audit_find(audit_lines(out), ev="signed-list", ret=0, serial=51000)]
        check("%s: /proc/signed shows their lists (and the one of libs, which python needs) and the audit log has a signed-list line for each" % name,
              len(lists) == 4 and {"libs", "python", "calc", "banner"} <= set(loaded), out)

        out = www.run(m, "p51.sh", """cp /disk/bin/calc /tmp/keep51
printf x >> /disk/bin/calc; t tampered /disk/bin/calc 6*7
cat /tmp/keep51 > /disk/bin/calc; t restored /disk/bin/calc 6*7
cp /disk/bin/calc /disk/calc51; t moved /disk/calc51 6*7; rm /disk/calc51
cp /bin/busybox /tmp/echo; t copy /tmp/echo ran51
# 크기는 그대로 두고 한 바이트만(ELF 머리의 안 쓰는 자리라 돌려 보면 돌아요). 방금 돌려서 커널이 지문을 기억하고 있어요.
poke() { printf "$2" | dd of=$1 bs=1 seek=9 conv=notrunc 2>/dev/null; }
cp /disk/bin/calc /tmp/calc51
for f in /disk/bin/calc /tmp/calc51; do
  d=$(echo $f | cut -d/ -f2); s=$(wc -c < $f)
  t $d-first $f 6*7; t $d-again $f 6*7
  poke $f '\\001'; t $d-poked $f 6*7
  poke $f '\\000'; t $d-back $f 6*7
  test $s = $(wc -c < $f) && echo $d same size
done
M='import mmap,sys; f = open("/tmp/calc51", "r+b"); m = mmap.mmap(f.fileno(), 0); m[9] = int(sys.argv[1])'
python3 -c "$M" 1; t mapped-poked /tmp/calc51 6*7
python3 -c "$M" 0; t mapped-back /tmp/calc51 6*7
python3 -c 'import os; os.rename("/tmp/calc51", "/tmp/c"); b = bytearray(open("/tmp/c", "rb").read()); b[9] = 1; open("/tmp/calc51", "wb").write(b); os.chmod("/tmp/calc51", 0o755)'
t replaced /tmp/calc51 6*7; t renamed /tmp/c 6*7
# (50단계) 되돌리기가 내용을 맞바꾸는 것도 내용이 바뀐 거예요: 서명된 내용일 때 기억한 지문이 다시 하기(redo) 뒤에 남으면 안 돼요.
cp /disk/bin/calc /tmp/undo51
for f in /disk/bin/calc /tmp/undo51; do
  d=$(echo $f | cut -d/ -f2); cp $f /tmp/u51; poke /tmp/u51 '\\001'; t $d-u-first $f 6*7
  cmd=$(undo run -v -- sh -c "cat /tmp/u51 > $f" 2>&1 | sed -n 's/.*undo: command //p'); t $d-u-bad $f 6*7
  undo $cmd > /dev/null; t $d-u-undone $f 6*7
  undo redo $cmd > /dev/null; t $d-u-redone $f 6*7
  undo $cmd > /dev/null; t $d-u-end $f 6*7
done
""")
        r = Results(out)
        check("%s: a package's file with one byte added is refused; with its old contents, or as a copy elsewhere, it runs (the contents count, not the path)" % name,
              r.refused("tampered", "copy") and r["restored"] == (0, "42") and r["moved"] == (0, "42"), out)
        check("%s: the kernel remembers a file's hash only until its contents change: after a write of the same size (on the disk and in /tmp) it is refused, with the old byte back it runs" % name,
              all(r[n] == (0, "42") for d in ("disk", "tmp") for n in (d + "-first", d + "-again", d + "-back"))
              and r.refused("disk-poked", "tmp-poked") and "disk same size" in out and "tmp same size" in out, out)
        check("%s: the same for a write through a shared mapping, and for another file under the same name" % name,
              r.refused("mapped-poked", "replaced") and r["mapped-back"] == (0, "42") and r["renamed"] == (0, "42"), out)

        check("%s: undo and redo of a write change the contents too: the signed program runs after undo and is refused again after redo" % name,
              all(r[d + "-u-" + n] == (0, "42") for d in ("disk", "tmp") for n in ("first", "undone", "end"))
              and r.refused("disk-u-bad", "tmp-u-bad", "disk-u-redone", "tmp-u-redone"), out)

        # (50단계) pkg remove는 목록도 내려요. 되돌리면 파일만이 아니라 목록도 돌아와야 다시 돌아요.
        out = m.run("undo run -- pkg remove calc; calc '6*7'; undo $(undo list | grep 'pkg remove calc' | cut -c1-5 | tr -d ' *'); calc '6*7'", 60) or ""
        check("%s: undo of pkg remove hands the package's signed list back to the kernel, so its program runs again" % name,
              "removed calc" in out and "undid command" in out and re.search(r"^42$", out, re.M) is not None and len(re.findall(r"^42$", out, re.M)) == 1, out)

        www.path("seams.py", seams())
        out = m.run("wget -qO /tmp/seams.py %sseams.py; cp /disk/bin/calc /tmp/race51; for f in /tmp/race51 /disk/bin/calc; do python3 /tmp/seams.py $f; done; calc '6*7'" % www.url, 90) or ""
        check("%s: while another thread keeps changing a listed file and putting it back, an executable mapping holds the signed bytes or is refused, never the changed ones" % name,
              len(re.findall(r"^race rc=0 ", out, re.M)) == 2 and re.search(r"^42$", out, re.M) is not None, out)

        out = www.run(m, "l51.sh", """cd /tmp
for f in tool51 evil51 good.signed old.signed evil.signed other.signed shape.signed forged.signed test-other.pub; do wget -q %s$f; done
chmod 755 tool51 evil51
t before ./tool51
w old-first 'load /tmp/old.signed'
w good 'load /tmp/good.signed'
t listed ./tool51
grep '^list: apk' /proc/signed
w again 'load /tmp/good.signed'
w older 'load /tmp/old.signed'
grep '^list: apk' /proc/signed
w unknown 'load /tmp/evil.signed'
w forged 'load /tmp/forged.signed'
w shape 'load /tmp/shape.signed'
echo y | pkg key add /tmp/test-other.pub | tail -n 1
w added-key 'load /tmp/other.signed'
t evil ./evil51
t still ./tool51
t policy sandbox -r / -x / -w / -- sh -c 'echo "unload apk.tool51" > /proc/signed'
w unload 'unload apk.tool51'
t unloaded ./tool51
w rollback 'load /tmp/old.signed'
t rolled ./tool51
w reload 'load /tmp/good.signed'
t reloaded ./tool51
w nothing 'unload nothing51'
""" % www.url)
        r = Results(out)
        check("%s: a program of someone else's package (an Alpine .apk) runs once a list made on the host and signed by a trusted key is loaded, not before" % name,
              r.refused("before") and r["good"][0] == 0 and r.ran("listed", text="tool51 ran")
              and re.search(r"^list: apk\.tool51 1\.0-r0 serial=500 files=2 key=" + key, out, re.M) is not None, out)
        check("%s: an older list (smaller serial) is refused and the newer one stays; the same serial again is fine" % name,
              r["old-first"][0] == 0 and r["again"][0] == 0 and r.turned_down("older") and r.ran("still", text="tool51 ran")
              and out.count("list: apk.tool51 1.0-r0 serial=500") == 2, out)
        check("%s: lists signed by an unknown key, or changed after signing, are refused (EACCES) and last_error says why" % name,
              r.turned_down("unknown", "forged") and r.refused("evil"), out)
        check("%s: a list with one blank line too many is refused as malformed (EINVAL)" % name, r.turned_down("shape", why="nvalid argument"), out)
        check("%s: a key added with 'pkg key add' is good for packages but not for running programs" % name,
              "trusted test-other" in out and r.turned_down("added-key"), out)
        check("%s: root inside a policy cannot unload a list; outside, 'unload' takes its programs away and still refuses an older list" % name,
              r["policy"][0] > 0 and r["unload"][0] == 0 and r.refused("unloaded", "rolled") and r.turned_down("rollback") and r["reload"][0] == 0
              and r.ran("reloaded", text="tool51 ran") and r["nothing"][0] > 0, out)
        m.run("sync")
        off = m.poweroff()
    finally:
        m.quit()

    m = machine("packages", "ferrox.signed=enforce", **env)
    try:
        up = m.boot(180)
        out = (m.run("%s; calc '6*7'; ls %s; cat /proc/signed" % (python, LISTED), 120) or "") if up else m.output()[-2000:]
        st = status(out)
        check("%s: after a reboot the kernel reads the lists on /disk by itself: python3 and calc run, a list loaded by hand is gone" % name,
              off and up and "42 py51" in out and re.search(r"^42$", out, re.M) is not None and number(st, "lists") == 4
              and not any(x.startswith("apk.") for x in st.get("list", [])), out)
    finally:
        m.quit()
        for p in servers:
            p.terminate()
        www.close()


def root_image(tag):
    """MYOS_ROOT에 줄 새 루트 이미지 자리. 없으면 cargo run이 램디스크로 만들어요(MYOS_ROOT=disk는 자리가 하나뿐이에요)."""
    from run_tests import ROOT
    path = os.path.join(ROOT, "target", "test-51-%s.img" % tag)
    if os.path.exists(path):
        os.remove(path)
    return path


def root_ro_vm(check):
    name = "signed (51, read-only root disk)"
    www = Folder("root-ro")
    m = machine("root-ro", "ferrox.signed=enforce", MYOS_PROFILE="core", MYOS_ROOT=root_image("root-ro"), MYOS_ROOT_RO="1")
    try:
        if not m.boot(180):
            check("%s: boots to a login" % name, False, m.output()[-2000:])
            return
        m.run("svc stop klog")  # 읽기 전용 루트에는 /var/log/messages를 못 만들어서, syslogd가 커널 기록을 콘솔에 섞어 찍어요.
        ok, out = services_up(m, ("syslog", "web", "www"))
        out += www.run(m, "r51.sh", """cat /proc/signed; grep ' / ' /proc/mounts
t image /bin/busybox echo ran51
cp /bin/busybox /tmp/echo; t copy /tmp/echo ran51
mount -o remount,rw /; touch /x51 2>/dev/null; ls /x51
""")
        r, st = Results(out), status(out)
        check("%s: files on a disk that the host attached read-only are trusted: login, services and programs work, no list needed" % name,
              ok and st.get("mode") == ["enforce"] and number(st, "lists") == 0 and "/dev/vda / myfs ro" in out and r.ran("image"), out)
        check("%s: a copy in /tmp is still refused, and the root cannot be made writable from inside" % name,
              r.refused("copy") and re.search(r"^/x51$", out, re.M) is None, out)
    finally:
        m.quit()
        www.close()


def root_rw_vm(check):
    from run_tests import KEYS_DIR, tool
    name = "signed (51, writable root disk)"
    www = Folder("root-rw")
    key = test_key("test-main")
    tool("signed-list", "--name", "base", "--version", "1", "--serial", "51000", "--key", "test-main", "-o", www.path("base.signed"), initrd("initrd_core"))
    tool("signed-list", "--name", "evil51", "--version", "1", "--serial", "51000", "--key", "test-evil", "-o", www.path("evil.signed"), www.path("evil51", b"#!/bin/sh\necho evil51\n"))
    shutil.copy(os.path.join(KEYS_DIR, "every-public", "test-evil.pub"), www.dir)
    env = {"MYOS_PROFILE": "core", "MYOS_ROOT": root_image("root-rw")}

    # 1. 서명 없이 켜서 목록을 넣어요. 공격자 흉내로 자기 공개 키도 /etc/pkg/keys에 넣어 둬요.
    m = machine("root-rw", "", **env)
    try:
        up = m.boot(180)
        out = (m.run("mkdir -p /etc/ferrox/signed && cd /etc/ferrox/signed && wget -q %sbase.signed && cd /etc/pkg/keys && wget -q %stest-evil.pub; ls /etc/ferrox/signed /etc/pkg/keys"
                     % (www.url, www.url), 60) or "") if up else ""
        ready = "base.signed" in out and "test-evil.pub" in out and m.poweroff()
        check("%s: (preparation) base.signed for the core image is on the disk" % name, ready, out + m.output()[-600:])
    finally:
        m.quit()
    if not ready:
        www.close()
        return

    # 2. 믿는 키를 명령줄로 주고 켜요.
    m = machine("root-rw", "ferrox.signed=enforce ferrox.signkey=" + key["key"], **env)
    try:
        up = m.boot(180)
        ok, out = services_up(m, ("syslog", "web", "www")) if up else (False, m.output()[-2000:])
        if up:
            out += www.run(m, "r51.sh", """cat /proc/signed
cp /bin/busybox /tmp/echo; t copy /tmp/echo ran51
printf '#!/bin/sh\\necho ran51\\n' > /root/s.sh; chmod 755 /root/s.sh; t script /root/s.sh
printf x >> /bin/sntp; t changed /bin/sntp -h
cd /tmp; wget -q %sevil.signed; w evil 'load /tmp/evil.signed'
""" % www.url)
        r, st = Results(out), status(out)
        ids = [x.split()[-1] for x in st.get("key", [])]
        check("%s: with ferrox.signkey= and /etc/ferrox/signed/base.signed (made on the host from the initrd) it boots and services run" % name,
              ok and st.get("mode") == ["enforce"] and any(re.fullmatch(r"base 1 serial=51000 files=[1-9]\d* key=" + key["id"], x) for x in st.get("list", [])), out)
        check("%s: a copy of a listed program runs (same contents), a new script and a changed program do not" % name,
              r.ran("copy") and r.refused("script", "changed"), out)
        check("%s: keys in /etc/pkg/keys on this disk are not trusted, only the one on the command line" % name,
              ids == [key["id"]] and r.turned_down("evil"), out)
    finally:
        m.quit()

    # 3. 키를 주지 않으면 아무것도 믿을 수 없으니 켜지지 않아요(열린 채로 켜지는 것보다 나아요).
    m = machine("root-rw", "ferrox.signed=enforce", **env)
    try:
        m.wait_for(r"cannot start /bin/login|ferrox login: ", 0, 60)
        out = m.output()
        check("%s: without ferrox.signkey= nothing on it is trusted, so not even login starts (closed, not open)" % name,
              "cannot start /bin/login" in out and "ferrox login: " not in out, out[-2000:])
    finally:
        m.quit()
        www.close()


PARTS = {"packages": packages_vm, "enforce": enforce_vm, "log": log_vm, "root-rw": root_rw_vm, "root-ro": root_ro_vm, "conf": conf_vm, "xz": xz_vm}


def stage51_tests(check, parts=tuple(PARTS)):
    """서로 상관없는 VM들을 나란히 돌려요. 동시에 켜는 수는 CPU 수보다 하나 적게(많아야 4대), MYOS_TEST_JOBS로 바꿔요.
    결과는 섞이지 않게 모아 두었다가 순서대로 찍어요."""
    jobs = int(os.environ.get("MYOS_TEST_JOBS") or max(1, min(4, (os.cpu_count() or 2) - 1)))

    def run(part):
        results = []
        try:
            PARTS[part](lambda name, ok, detail="": results.append((name, bool(ok), detail)))
        except Exception:
            results.append(("signed (51, %s): the test ran to its end" % part, False, traceback.format_exc()))
        return results

    with concurrent.futures.ThreadPoolExecutor(jobs) as pool:
        for part, future in [(p, pool.submit(run, p)) for p in parts]:
            for name, ok, detail in future.result():
                check(name, ok, detail if isinstance(detail, str) else str(detail).replace("\\n", "\n"))


def main():
    import run_tests
    results = []

    def check(name, ok, detail=""):
        results.append(bool(ok))
        print("  [%s] %s%s" % ("PASS" if ok else "FAIL", name, "" if ok else "\n        " + str(detail).replace("\n", "\n        ")), flush=True)

    parts = tuple(sys.argv[1:]) or tuple(PARTS)
    if any(p not in PARTS for p in parts):
        print("usage: stage51_tests.py [%s]..." % " | ".join(PARTS))
        return 2
    os.environ["MYOS_TEST_IMAGE"] = "1"         # run_tests.py와 같은 이미지. 다르면 이미지를 다시 만드느라 오래 걸려요
    os.environ["MYOS_PKG_KEYS"] = os.path.join(run_tests.KEYS_DIR, "public")
    os.environ["MYOS_SECRET_DIR"] = os.path.join(run_tests.KEYS_DIR, "secret")
    for unwanted in ("MYOS_PROFILE", "MYOS_PKG_KEY", "MYOS_ROOT", "MYOS_APPEND"):
        os.environ.pop(unwanted, None)
    if not os.path.isdir(os.path.join(run_tests.KEYS_DIR, "every-public")):
        run_tests.make_test_keys()              # 있으면 그대로 써요(새로 만들면 이미지도 새로 만들어야 해요)
    subprocess.run(["cargo", "build", "-q"], cwd=run_tests.ROOT, check=True)
    started = time.time()
    stage51_tests(check, parts)
    print("%d / %d passed (%.0f s)" % (sum(results), len(results), time.time() - started))
    return 0 if all(results) else 1


if __name__ == "__main__":
    sys.exit(main())
