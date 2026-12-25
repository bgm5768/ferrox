#!/usr/bin/env python3
"""53단계 hostctl 시험(날것의 규약). 쓰기: hostctl_test.py [-smp N] [묶음 이름...]

시험판 이미지(MYOS_TEST_IMAGE=1 cargo build)가 있어야 해요.
"""
import hashlib, random, re, sys, threading, time, traceback
from hostctl_vm import *

PASS = FAIL = 0
NOTES = []
def check(name, ok, detail=""):
    global PASS, FAIL
    if ok: PASS += 1
    else: FAIL += 1
    print(("  ok   " if ok else "  FAIL ") + name + ("" if ok else "   " + repr(detail)[:1200]), flush=True)
def note(s): NOTES.append(s); print("  --   " + s, flush=True)

def alive(vm, mark):
    """명령줄에 mark가 있는 프로세스(시험용 명령 자신은 빼고)"""
    r = vm.run(["ps", "-o", "pid,args"]); assert r.code == 0, r
    rows = [x.split(None, 1) for x in r.out.decode(errors="replace").splitlines()[1:]]
    return [x[0] for x in rows if len(x) == 2 and re.search(mark, x[1])]
def wait_until(f, t=10):
    end = time.time() + t
    while time.time() < end:
        if f(): return True
        time.sleep(0.05)
    return False

GROUPS = {}
def group(f): GROUPS[f.__name__[2:]] = f; return f

@group
def t_basic(vm):
    r = vm.run(["true"]); check("hello", r.hello["ferrox"] == "control" and r.hello["proto"] == 1 and "release" in r.hello, r)
    check("exit 0", r.code == 0 and r.sig is None and r.exit["timed_out"] is False and r.eof, r)
    check("job and pid agree", r.started["job"] == r.exit["job"] and r.started["pid"] == r.exit["pid"], r)
    check("audit range", r.exit["audit_to"] > r.started["audit_from"], r)
    for n in (1, 42, 255): check("exit %d" % n, vm.run("exit %d" % n).code == n)
    for s, n in (("TERM", 15), ("KILL", 9), ("SEGV", 11), ("PIPE", 13)):
        r = vm.run("kill -%s $$; sleep 5" % s); check("signal %s" % s, r.code is None and r.sig == n, r)
    r = vm.run(["ccrash", "null"]); check("crash is a signal", r.sig in (11, 6) or r.code not in (0, None), r); note("ccrash null -> %r" % r.exit)
    r = vm.run("echo o; echo e >&2; echo o2"); check("stdout and stderr apart", r.out == b"o\no2\n" and r.err == b"e\n", r)
    prog = "import os\nfor i in range(300):\n os.write(1, bytes(range(256)))\n os.write(2, bytes(range(255,-1,-1)))"
    r = vm.run(["python3", "-c", prog]); check("binary both streams", r.out == bytes(range(256)) * 300 and r.err == bytes(range(255, -1, -1)) * 300, (len(r.out), len(r.err), r.exit))
    ids = [vm.run(["true"]).started["job"] for _ in range(3)]; check("job numbers go up by one", ids == [ids[0], ids[0] + 1, ids[0] + 2], ids)
    r = vm.run(["sh", "-c", "exec 1>&- 2>&-; exit 3"]); check("command that closes its outputs", r.code == 3 and not r.out, r)
    r = vm.run(["/bin/sh", "-c", "printf '%s|' \"$@\"", "sh", "a b", "", "'\"$x", "한글", "\n"]); check("arguments pass untouched", r.out.decode() == "a b||'\"$x|한글|\n|", r)
    r = vm.run([b"printf", b"%s", b"\xff\xfe\x01"]); check("non UTF-8 argument", r.out == b"\xff\xfe\x01", r)

@group
def t_stdin(vm):
    big = random.Random(1).randbytes(1 << 20)
    r = vm.run(["cat"], stdin=big); check("1 MiB through cat", r.code == 0 and r.out == big, (r.exit, len(r.out)))
    note("cat 1 MiB in and out: %.2f s" % (r.t_exit - r.t_exec))
    r = vm.run(["sha256sum"], stdin=big); check("1 MiB sha256sum", r.out.split()[:1] == [hashlib.sha256(big).hexdigest().encode()], r)
    note("sha256sum of 1 MiB stdin: %.2f s" % (r.t_exit - r.t_exec))
    r = vm.run("cat; echo done", stdin=b""); check("empty stdin", r.out == b"done\n" and r.code == 0, r)
    r = vm.run("readlink /proc/self/fd/0; wc -c"); check("no flag: /dev/null", r.out.split() == [b"/dev/null", b"0"], r)
    r = vm.run(["head", "-c", "5"], stdin=big); check("command stops reading early", r.out == big[:5] and r.code == 0, r)
    r = vm.run("exec 0<&-; sleep 0.5; echo hi", stdin=big); check("command closes stdin, host still sending", r.out == b"hi\n", r)
    r = vm.run(["python3", "-c", "import os,sys\nfor i in range(256): os.write(1,b'x'*4096)\nd=sys.stdin.buffer.read(); print(len(d))"], stdin=big)
    check("1 MiB out while 1 MiB in waits", r.out[:1 << 20] == b"x" * (1 << 20) and r.out[1 << 20:] == b"1048576\n", (r.exit, len(r.out)))
    c = Cmd(vm, ["cat"], flags=F_STDIN); c.send(frame(STDIN, b"one")); c.until(b"one"); time.sleep(0.1); c.send(frame(STDIN, b"") + frame(STDIN, b"two") + frame(STDIN_EOF)); r = c.finish()
    check("interactive cat, empty frame", r.out == b"onetwo" and r.code == 0, r)
    f = frame(STDIN, b"split" * 100) + frame(STDIN_EOF); c = Cmd(vm, ["cat"], flags=F_STDIN)
    for i in range(0, len(f), 7): c.send(f[i:i + 7])
    r = c.finish(); check("frames cut into 7 byte pieces", r.out == b"split" * 100, r)
    c = Cmd(vm, ["cat"], flags=F_STDIN); c.send(frame(STDIN, b"half")); c.s.shutdown(socket.SHUT_WR); r = c.finish()
    check("half close is end of stdin", r.out == b"half" and r.code == 0, r)
    c = Cmd(vm, "sleep 0.5; echo x".split(";") and ["sh", "-c", "sleep 0.5; echo late"]); c.s.shutdown(socket.SHUT_WR); r = c.finish()
    check("half close without stdin does not kill", r.out == b"late\n" and r.code == 0, r)

@group
def t_stdout(vm):
    r = vm.run(["head", "-c", "8388608", "/dev/zero"]); dt = r.exit["duration_us"] / 1e6
    check("8 MiB of stdout", len(r.out) == 8 << 20 and not any(r.out), len(r.out)); note("stdout: 8 MiB in %.2f s = %.1f MiB/s" % (dt, 8 / dt))
    r = vm.run(["dd", "if=/dev/zero", "bs=64k", "count=512"]); dt = r.exit["duration_us"] / 1e6; check("32 MiB by dd", len(r.out) == 32 << 20, r.exit); note("stdout: dd bs=64k 32 MiB in %.2f s = %.1f MiB/s" % (dt, 32 / dt))
    ts = []
    for _ in range(40):
        r = vm.run(["/bin/true"]); ts.append(r.t_exit - r.t_exec)
    ts.sort(); note("/bin/true EXEC->EXIT on the host: min %.1f median %.1f max %.1f ms" % (ts[0] * 1e3, ts[20] * 1e3, ts[-1] * 1e3))
    c = Cmd(vm, ["sh", "-c", "head -c 3000000 /dev/zero; echo end >&2"]); time.sleep(1.5); r = c.finish(); check("host reads late", len(r.out) == 3000000 and r.err == b"end\n" and r.code == 0, r.exit)
    # 안 읽는 호스트가 있어도 다른 명령은 돌아요
    c = Cmd(vm, ["yes"]); time.sleep(0.5); r = vm.run("echo other"); check("another command while one is blocked", r.out == b"other\n", r); c.close()
    check("blocked yes is gone", wait_until(lambda: not alive(vm, "^yes")), alive(vm, "^yes"))

@group
def t_timeout(vm):
    t = time.time(); r = vm.run(["sleep", "30"], timeout_ms=500); dt = time.time() - t
    check("timeout kills sleep", r.sig == 9 and r.exit["timed_out"] and r.code is None and 0.4 < dt < 3, (r, dt)); note("timeout 500 ms -> duration %.0f ms, host saw EXIT after %.0f ms" % (r.exit["duration_us"] / 1e3, dt * 1e3))
    r = vm.run("echo before; sleep 0.2; echo after", timeout_ms=20000); check("no timeout when it ends in time", r.code == 0 and not r.exit["timed_out"], r)
    r = vm.run("trap '' TERM INT HUP; echo x; while :; do :; done", timeout_ms=700); check("ignored signals and a busy loop", r.exit["timed_out"] and r.sig == 9 and r.out == b"x\n", r)
    r = vm.run("setsid sleep 7001 & (sleep 7001 & ) ; ( ( setsid nohup sleep 7001 >/dev/null 2>&1 & ) & ); sh -c 'sleep 7001 & sleep 7001' & wait", timeout_ms=1000)
    check("forked, setsid, double forked children die", r.exit["timed_out"] and not alive(vm, "7001"), (r, alive(vm, "7001")))
    r = vm.run("sh -c 'kill -STOP $$; sleep 7002' & sh -c 'sleep 7002' & sleep 0.3; kill -STOP $!; wait; sleep 7002", timeout_ms=1200)
    check("stopped children die", r.exit["timed_out"] and not alive(vm, "7002"), alive(vm, "7002"))
    prog = "import threading,time\nfor i in range(8): threading.Thread(target=time.sleep,args=(7003,)).start()\nprint('up',flush=True)"
    r = vm.run(["python3", "-c", prog], timeout_ms=2500); check("threads die", r.exit["timed_out"] and r.out == b"up\n" and not alive(vm, "7003"), (r, alive(vm, "7003")))
    r = vm.run(["python3", "-c", "import os,time\nwhile True:\n  if os.fork()==0:\n    os.setsid()\n    if os.fork()!=0: os._exit(0)\n  # 7004"], timeout_ms=1500, sock_timeout=60)
    check("running away by forking forever", r.exit["timed_out"] and not alive(vm, "7004"), (r, alive(vm, "7004")))
    r = vm.run(["sh", "-c", "b(){ b|b& }; b; sleep 7005"], timeout_ms=2000, sock_timeout=90); left = alive(vm, "7005")
    check("fork bomb", r.exit["timed_out"] and not left, (r, left)); note("fork bomb: timeout 2000 ms -> EXIT after %.0f ms" % (r.exit["duration_us"] / 1e3))
    # 시간 제한 없는 폭탄이 도는 중에도 호스트의 다른 명령과 끊기가 들어요
    c = Cmd(vm, ["sh", "-c", "b(){ b|b& }; b; sleep 7006"]); time.sleep(2); t = time.time()
    rs = [vm.run(["/bin/busybox", "echo", "alive"], sock_timeout=60) for _ in range(3)]; dt = (time.time() - t) / 3
    tasks = vm.run(["mem"]).out.decode().split("tasks")[1].split()[0]; note("tasks while the bomb runs: %s" % tasks); check("the bomb really runs", int(tasks) > 100, tasks)
    check("host command during a fork bomb", all(r.out == b"alive\n" for r in rs), rs); note("host command during a fork bomb: %.0f ms" % (dt * 1e3)); c.close()
    check("bomb is gone after hang-up", wait_until(lambda: not alive(vm, "7006"), 20), alive(vm, "7006"))
    r = vm.run(["true"], timeout_ms=(1 << 64) - 1); check("a huge timeout is no timeout", r.code == 0, r)

@group
def t_hangup(vm):
    c = Cmd(vm, ["sh", "-c", "echo go; setsid sleep 7101 & sleep 7101"]); c.until(b"go"); c.close()
    t = time.time(); check("host leaves: job killed", wait_until(lambda: not alive(vm, "7101")), alive(vm, "7101")); note("gone %.0f ms after the host closed" % ((time.time() - t) * 1e3))
    c = Cmd(vm, ["sh", "-c", "echo go; cat >/dev/null; sleep 7102"], flags=F_STDIN); c.until(b"go"); c.send(frame(STDIN, b"x" * 60000)); c.close()
    check("host leaves with stdin queued", wait_until(lambda: not alive(vm, "7102")), alive(vm, "7102"))
    c = Cmd(vm, ["sh", "-c", "echo go; sleep 7103"], flags=F_STDIN); c.until(b"go")
    c.s.settimeout(1)
    try:
        while True: c.send(frame(STDIN, b"y" * 65536))
    except OSError: pass
    c.close(); check("host leaves with stdin stuck", wait_until(lambda: not alive(vm, "7103")), alive(vm, "7103"))
    # 뒤에 남긴 것
    r = vm.run("sleep 7104 >/dev/null 2>&1 & echo main"); check("background process stays", r.out == b"main\n" and len(alive(vm, "7104")) == 1, alive(vm, "7104"))
    r = vm.run("(while echo chatter; do sleep 0.05; done; sleep 7105) & sleep 0.2; echo main"); a = alive(vm, "7105")
    check("a chattering background process does not hold EXIT back", b"main\n" in r.out and r.code == 0, r)
    check("it dies of the closed pipe or goes on", True); note("chatterer after EXIT: %r" % a)
    r = vm.run("setsid sleep 7106 & sleep 7106 & echo main", flags=F_KILL); check("flag: leftovers killed", r.code == 0 and not alive(vm, "7106"), alive(vm, "7106"))
    vm.run("pkill -9 sleep; true")

@group
def t_signal(vm):
    c = Cmd(vm, ["sh", "-c", "trap 'echo got; exit 5' USR1; echo up; while :; do sleep 0.05; done"]); c.until(b"up"); c.send(frame(SIGNAL, struct.pack("<I", 10))); r = c.finish()
    check("SIGUSR1 reaches the trap", b"got" in r.out and (r.code == 5 or r.sig == 10), r)
    c = Cmd(vm, ["sh", "-c", "echo up; setsid sleep 7201 & sleep 7201"]); c.until(b"up"); time.sleep(0.2); c.send(frame(SIGNAL, struct.pack("<I", 15))); r = c.finish()
    check("SIGTERM to the whole job", r.sig == 15 and wait_until(lambda: not alive(vm, "7201")), (r, alive(vm, "7201")))
    c = Cmd(vm, ["sleep", "60"]); c.step(); c.send(frame(SIGNAL, struct.pack("<I", 9))); r = c.finish(); check("SIGKILL", r.sig == 9, r)
    c = Cmd(vm, ["sleep", "7202"]); c.step(); c.send(frame(SIGNAL, struct.pack("<I", 19))); time.sleep(0.3)
    st = vm.run("cat /proc/$(pgrep -f 'sleep 7202' | head -1)/status | grep State"); c.send(frame(SIGNAL, struct.pack("<I", 18)) + frame(SIGNAL, struct.pack("<I", 2))); r = c.finish()
    check("STOP, CONT, INT", b"T" in st.out and r.sig == 2, (st, r))
    for bad in (0, 65, 0xffffffff):
        c = Cmd(vm, ["sleep", "7203"]); c.step(); c.send(frame(SIGNAL, struct.pack("<I", bad))); r = c.finish(); check("signal %d refused" % bad, r.error and r.error["error"] == "bad-request" and not alive(vm, "7203"), r)

@group
def t_user(vm):
    r = vm.run(["id"]); check("default root", r.out.startswith(b"uid=0(root) gid=0(root)") and b"wheel" in r.out, r)
    r = vm.run("id; echo $HOME $USER $LOGNAME $SHELL $TERM; pwd; umask; echo $PATH; touch /etc/x", user="user")
    check("user", b"uid=1000(user) gid=1000(user)" in r.out and b"100(users)" in r.out and b"/home/user user user /bin/bash dumb\n/home/user\n0022\n" in r.out and b"denied" in r.err, r)
    check("PATH has every directory", set("/bin /sbin /usr/bin /usr/sbin /disk/bin".split()) <= set(r.out.decode().splitlines()[-1].split(":")), r)
    r = vm.run(["id"], user="1000"); check("by number", b"uid=1000(user)" in r.out, r)
    r = vm.run(["sh", "-c", "id; pwd; echo $HOME; head -1 /etc/shadow"], user="4242"); check("unknown number: nogroup only", b"uid=4242 gid=65534" in r.out and b"groups=65534" in r.out and r.out.split()[-1] == b"/" and b"denied" in r.err, r)
    r = vm.run(["id"], user="6"); check("uid 6 does not get group disk", b"disk" not in r.out and b"gid=65534" in r.out, r)
    r = vm.run(["sh", "-c", "id -un; pwd"], user="nobody"); check("no home: /", r.out == b"nobody\n/\n", r)
    for who in ("ghost", "-1", "4294967295", "99999999999", "root:x", "+0", " root", "0x0"):
        r = vm.run(["id"], user=who); check("no such user %r" % who, r.error and r.error["error"] == "no-such-user" and r.started is None, r)
    r = vm.run(["sh", "-c", "sudo -S id -u; kill -9 $$"], user="user", stdin=b"user\n"); check("sudo works outside a policy", r.out == b"0\n", r)
    r = vm.run(["sh", "-c", "touch f1; stat -c %a:%U:%G f1; rm f1"], user="user"); check("files belong to the user", r.out == b"644:user:user\n", r)

@group
def t_exec(vm):
    r = vm.run(["pwd"], cwd="/usr/share"); check("cwd", r.out == b"/usr/share\n", r)
    for cwd, err in (("/nope", "not-found"), ("/etc/passwd", "not-found"), ("relative", "bad-request")):
        r = vm.run(["pwd"], cwd=cwd); check("cwd %s" % cwd, r.error and r.error["error"] == err and not r.started, r)
    r = vm.run(["pwd"], cwd="/root", user="user"); check("cwd the user cannot enter", r.error and r.error["error"] == "denied" and r.error["errno"] == 13, r)
    r = vm.run("echo $A $B $HOME", env=["A=1", "B=x y", "A=2", "HOME=/x"]); check("env, later wins, base overridden", r.out == b"2 x y /x\n", r)
    r = vm.run(["env"], env=["K=" + "v" * 5000]); check("long env", b"K=" + b"v" * 5000 in r.out, r)
    vm.run("mkdir -p /tmp/a /tmp/b; printf '#!/bin/sh\\necho A $0 $@\\n' > /tmp/a/tool; printf '#!/bin/sh\\necho B\\n' > /tmp/b/tool; chmod 755 /tmp/b/tool; chmod 644 /tmp/a/tool; printf 'junk' > /tmp/junk; chmod 755 /tmp/junk; mkdir -p /tmp/a/dirname; printf '#!/nope/x\\n' > /tmp/noint; chmod 755 /tmp/noint")
    r = vm.run(["tool"], env=["PATH=/tmp/a:/tmp/b"]); check("PATH skips what cannot run", r.out == b"B\n", r)
    r = vm.run(["tool"], env=["PATH=/tmp/a"]); check("only a non-executable: denied", r.error and r.error["error"] == "denied" and r.error["errno"] == 13, r)
    r = vm.run(["true"], env=["PATH="]); check("empty PATH: not found", r.error and r.error["error"] == "not-found", r)
    r = vm.run(["true"], env=["PATH=/nope:/bin"]); check("PATH order", r.code == 0, r)
    vm.run("chmod 755 /tmp/a/tool")
    r = vm.run(["/tmp/a/tool", "x", "y"]); check("#! script", r.out == b"A /tmp/a/tool x y\n", r)
    r = vm.run(["./tool", "z"], cwd="/tmp/a"); check("relative path from cwd", r.out == b"A /tmp/a/tool z\n", r)
    for argv, err, no in ((["nope"], "not-found", 2), (["/bin/nope"], "not-found", 2), (["/etc/passwd"], "denied", 13), (["/etc"], "denied", 13), (["/tmp/junk"], "exec", 8), ([""], "not-found", 2), ([b"\xff\xfe"], "not-found", 2), (["/tmp/noint"], "not-found", 2), (["dirname2"], "not-found", 2)):
        r = vm.run(argv); check("cannot run %r" % (argv[0],), r.error and r.error["error"] == err and r.error["errno"] == no and not r.started, r)
    r = vm.run(["true"] + ["x" * 1000] * 100); check("arguments too long: E2BIG", r.error and r.error["errno"] == 7, r)
    r = vm.run(["sh", "-c", "echo $#", "sh"] + ["a"] * 5000); check("5000 arguments", r.out == b"5000\n", r)

@group
def t_policy(vm):
    ro = "name ro\nread /\nexec /\n"
    r = vm.run("id -u; cat /etc/hostname; echo x > /tmp/p1; echo rc=$?", policies=[("text", ro)]); check("policy text", b"ferrox" in r.out and b"rc=1" in r.out and b"denied" in r.err, r)
    r = vm.run("cat /proc/self/policy", policies=[("text", ro)]); check("policy is on the process", b"layers 1" in r.out and b"name ro" in r.out, r)
    r = vm.run("echo hi > /tmp/p2 && echo ok; echo hi > /home/user/p2", user="user", policies=[("name", "agent")]); check("policy by name", b"ok" in r.out and b"denied" in r.err, r)
    r = vm.run("cat /proc/self/policy | grep -c ^name; echo x > /tmp/p3; echo x > /home/user/p3; true", user="user", policies=[("name", "agent"), ("text", "name mine\nread /\nexec /\nwrite /home/user\n")])
    check("two layers: both must allow", r.out == b"2\n" and r.err.count(b"denied") == 2, r)
    r = vm.run("cat /proc/self/policy | grep ^layers", policies=[("text", ro)] * 8); check("8 layers", r.out == b"layers 8\n", r)
    last = vm.audit_lines()[-1]["seq"]
    bads = [("name", "nope", "policy"), ("name", "a/b", "policy"), ("text", "reaad /", "policy"), ("text", b"\xff\xfe", "policy"), ("text", "read relative", "policy"), ("text", "x" * 20000, "policy"), ("name", "..", "policy"), ("text", "name a\nread /\nexec /\nconnect tcp 1.2.3.4:99999", "policy")]
    for kind, v, err in bads:
        r = vm.run(["touch", "/tmp/ran"], policies=[("text", ro), (kind, v)] if kind == "text" else [(kind, v)]); check("bad policy %r" % (v[:12],), r.error and r.error["error"] == err and not r.started, r)
    r = vm.run(["touch", "/tmp/ran"], policies=[("text", ro)] * 9); check("9 layers refused", r.error and r.error["error"] == "policy", r)
    lines = [x for x in vm.audit_lines(start=last + 1)]; check("audit: nothing ran", not [x for x in lines if x.get("job") and x["ev"] in ("spawn", "exec")], lines)
    check("audit: the refusal is there with its job", any(x["ev"] == "policy" and x.get("ret") == -22 and x.get("job") for x in lines), lines)
    r = vm.run("ls /tmp/ran"); check("file was not made", r.code != 0, r)
    r = vm.run(["ls", "/"], policies=[("text", "read /\nexec /usr/bin/id /lib")]); check("exec rule holds for argv[0]", r.error and r.error["error"] == "denied" and not r.started, r)
    r = vm.run(["id", "-u"], policies=[("text", "read /\nexec /usr/bin/id /usr/bin/coreutils /lib /usr/lib")]); check("exec rule allows", r.out == b"0\n", r)
    r = vm.run("sudo -S id -u; su -c id", user="user", stdin=b"user\n", policies=[("text", "name s\nread /\nexec /\nwrite /\n")]); check("setuid is off inside a policy", b"uid=0" not in r.out and r.out.strip() != b"0", r)
    r = vm.run("mount -t tmpfs x /mnt; hostname evil; hostname", policies=[("text", "read /\nexec /\nwrite /\n")]); check("root inside a policy cannot administrate", b"evil" not in r.out, r)
    r = vm.run("sleep 7301 & sleep 7301", policies=[("text", ro)], timeout_ms=600); check("timeout with a policy", r.exit["timed_out"] and not alive(vm, "7301"), r)

@group
def t_parallel(vm):
    cs = [Cmd(vm, ["sh", "-c", "echo up; read x; echo $x"], flags=F_STDIN) for i in range(32)]
    for c in cs: c.until(b"up\n")
    c33 = Cmd(vm, ["true"]); r = c33.finish(); check("33rd is busy", r.error and r.error["error"] == "busy" and r.error["errno"] == 16, r)
    for i, c in enumerate(cs): c.send(frame(STDIN, b"n%d\n" % i) + frame(STDIN_EOF))
    rs = [c.finish() for c in cs]; check("32 at once, each its own output", all(r.out == b"up\nn%d\n" % i and r.code == 0 for i, r in enumerate(rs)), [r for i, r in enumerate(rs) if r.out != b"up\nn%d\n" % i])
    check("33rd works again", vm.run(["true"]).code == 0)
    out = [None] * 32
    data = [random.Random(i).randbytes(200000) for i in range(32)]
    def go(i): out[i] = vm.run(["sh", "-c", "cat; exit %d" % i], stdin=data[i])
    t = time.time(); th = [threading.Thread(target=go, args=(i,)) for i in range(32)]; [x.start() for x in th]; [x.join() for x in th]
    check("32 parallel cats of 200 KB", all(r and r.out == data[i] and r.code == i for i, r in enumerate(out)), [(i, r and (r.exit, r.error, len(r.out))) for i, r in enumerate(out) if not r or r.code != i]); note("32 parallel 200 KB cats: %.1f s" % (time.time() - t))

def meminfo(vm):
    """(힙 KiB, 프레임, 태스크). 프레임 수는 mem을 띄운 프로세스 때문에 흔들려서 여러 번 재고 가장 작은 것을 봐요."""
    got = []
    for _ in range(8):
        t = vm.run("mem; cat /proc/meminfo").out.decode(); now = [int(re.search(x + r"\s+(\d+)", t)[1]) for x in ("kernel heap", "RAM frames", "tasks")]
        now[0] -= int(re.search(r"Shmem:\s+(\d+)", t)[1]); got.append(now)     # 램디스크 파일(커지는 /var/log)은 빼요
    return tuple(min(c) for c in zip(*got))
@group
def t_leak(vm):
    vm.run(["python3", "-c", FLOOD, "1500", "/tmp/lk"]); [vm.run("echo hi") for i in range(100)]   # 기록 고리(256 KiB)를 먼저 채워요
    a = meminfo(vm); t = time.time()
    def work():
        for i in range(200):
            r = vm.run(["sh", "-c", "cat; exit %d" % (i % 256)], stdin=b"z" * (i * 37 % 9000)) if i % 2 else vm.run(["true"]) if i % 4 else vm.run(["nope"])
            if i % 2: assert r.code == i % 256 and len(r.out) == i * 37 % 9000, r
    work(); dt = time.time() - t; b_ = meminfo(vm)
    # 기록을 담는 고리는 256 KiB쯤씩 늘었다 줄어요(54단계도 같아요). 마침 그 꼭대기에서 쟀으면 몇 번 더 해 봐요. 정말 새면 할수록 늘기만 해요.
    for _ in range(4):
        if b_[0] - a[0] < 200: break
        note("heap %d -> %d KiB, once more" % (a[0], b_[0])); work(); b_ = meminfo(vm)
    def hang_up():
        for i in range(200): c = Cmd(vm, ["sleep", "7401"]) if i % 2 else Conn(vm.uds, 1000); c.close()
        wait_until(lambda: not alive(vm, "7401")); return meminfo(vm)
    c_ = hang_up()
    for _ in range(4):
        if c_[0] - b_[0] < 200: break
        note("heap %d -> %d KiB, once more" % (b_[0], c_[0])); c_ = hang_up()
    note("(heap KiB, frames, tasks): before %s, after 200 commands %s (%.1f s), after 200 hang-ups %s" % (a, b_, dt, c_))
    check("no leak after 200 commands", b_[0] - a[0] < 200 and b_[1] - a[1] < 250 and b_[2] == a[2], (a, b_)); check("no leak after 200 hang-ups", c_[0] - b_[0] < 200 and c_[1] - max(a[1], b_[1]) < 250 and c_[2] == b_[2], (b_, c_))

@group
def t_bad(vm):
    E = exec_body(["true"])
    cases = {
        "unknown frame type": struct.pack("<BBHI", 0x99, 0, 0, 0), "type 0": bytes(8), "EXEC too long": struct.pack("<BBHI", EXEC, 0, 0, 262145), "EXEC 4 GiB": struct.pack("<BBHI", EXEC, 0, 0, 0xffffffff),
        "reserved byte": struct.pack("<BBHI", EXEC, 1, 0, len(E)) + E, "reserved word": struct.pack("<BBHI", EXEC, 0, 7, len(E)) + E, "STDIN first": frame(STDIN, b"x"), "EOF first": frame(STDIN_EOF), "SIGNAL first": frame(SIGNAL, bytes(4)),
        "STDOUT from the host": frame(STDOUT, b"x"), "empty EXEC": frame(EXEC), "unknown item": frame(EXEC, E + tlv(9, b"")), "item 0": frame(EXEC, E + tlv(0, b"")), "item reserved": frame(EXEC, E + struct.pack("<HHI", 1, 1, 0)),
        "item too long": frame(EXEC, E + struct.pack("<HHI", 1, 0, 100)), "item 4 GiB": frame(EXEC, E + struct.pack("<HHI", 1, 0, 0xffffffff)), "cut item": frame(EXEC, E + b"\1\0\0"), "NUL in ARG": frame(EXEC, tlv(1, b"tr\0ue")), "NUL in ENV": frame(EXEC, E + tlv(2, b"A=\0")),
        "ENV without =": frame(EXEC, E + tlv(2, b"AB")), "ENV without a name": frame(EXEC, E + tlv(2, b"=x")), "CWD not UTF-8": frame(EXEC, E + tlv(3, b"/\xff")), "CWD empty": frame(EXEC, E + tlv(3, b"")), "CWD long": frame(EXEC, E + tlv(3, b"/" + b"a" * 5000)), "USER with NUL": frame(EXEC, E + tlv(4, b"ro\0ot")),
        "two USERs": frame(EXEC, E + tlv(4, b"root") * 2), "short timeout": frame(EXEC, E + tlv(7, b"1234")), "short flags": frame(EXEC, E + tlv(8, b"1")), "unknown flag": frame(EXEC, E + tlv(8, struct.pack("<I", 4))), "policy name empty": frame(EXEC, E + tlv(5, b"")), "policy name NUL": frame(EXEC, E + tlv(5, b"a\0")),
    }
    for name, raw in cases.items():
        r = Cmd(vm, raw=raw).finish(); check("refused: " + name, r.error and r.error["error"] == "bad-request" and not r.started and r.eof, r)
    for name, raw in {"second EXEC": frame(EXEC, E), "STDIN without the flag": frame(STDIN, b"x"), "junk": b"\xee" * 40, "long STDIN": struct.pack("<BBHI", STDIN, 0, 0, 65537), "SIGNAL of 3": struct.pack("<BBHI", SIGNAL, 0, 0, 3) + b"abc", "EOF with a body": struct.pack("<BBHI", STDIN_EOF, 0, 0, 1) + b"a"}.items():
        c = Cmd(vm, ["sleep", "7501"]); c.step(); c.send(raw); r = c.finish(); check("while running: " + name, r.error and r.error["error"] == "bad-request" and r.exit is None and wait_until(lambda: not alive(vm, "7501"), 3), r)
    c = Cmd(vm, ["cat"], flags=F_STDIN); c.send(frame(STDIN_EOF) + frame(STDIN, b"x")); r = c.finish(); check("STDIN after EOF", r.error or r.exit, r)
    c = Cmd(vm, raw=frame(EXEC, E)[:20]); c.close(); check("cut EXEC then gone", vm.run(["true"]).code == 0)
    rnd = random.Random(5); n = 0
    for i in range(300):
        body = bytearray(exec_body(["true"], env=["A=b"], cwd="/", user="user", policies=[("text", "read /\nexec /\n")], timeout_ms=5000, flags=1))
        for _ in range(rnd.randint(1, 6)): body[rnd.randrange(len(body))] = rnd.randrange(256)
        raw = frame(EXEC, bytes(body)) if i % 3 else rnd.randbytes(rnd.randint(1, 200))
        c = Cmd(vm, raw=raw)
        try: c.s.shutdown(socket.SHUT_WR); c.finish()
        except (OSError, AssertionError) as e: print("   ", e)
        n += 1
    check("300 random requests, still alive", vm.run(["true"]).code == 0 and not vm.panicked())

@group
def t_audit(vm):
    l = vm.audit_lines(); first = 0
    if l[0]["ev"] == "lost": first = l.pop(0)["to"]; note("ring already past line 0 (first %d)" % first)
    s = [x["seq"] for x in l]; check("all lines, no holes", s == list(range(first, first + len(s))) and (first or l[0]["ev"] == "boot"), s[:5])
    r = vm.run("touch /tmp/aa; (sh -c 'rm /tmp/aa'; true)"); mine = vm.audit_lines(start=r.started["audit_from"], job=r.started["job"])
    check("job filter", mine and all(x["job"] == r.started["job"] for x in mine) and {"spawn", "exec", "open", "unlink"} <= {x["ev"] for x in mine}, mine)
    check("first line is the spawn by hostctl", mine[0]["ev"] == "spawn" and mine[0]["comm"] == "hostctl" and mine[0]["child"] == r.started["pid"], mine[0])
    check("range covers the job", r.started["audit_from"] <= mine[0]["seq"] and mine[-1]["seq"] < r.exit["audit_to"], (r, mine[-1]))
    r = vm.run("sudo -S sh -c 'touch /tmp/bysudo; id -u'", user="user", stdin=b"user\n"); m = vm.audit_lines(start=r.started["audit_from"], job=r.started["job"])
    check("sudo keeps the job number", r.out == b"0\n" and any(x["ev"] == "open" and x["path"] == "/tmp/bysudo" and x["uid"] == 0 for x in m), m)
    check("other lines have no job", any("job" not in x for x in vm.audit_lines()))
    check("proc shows the same", b'"job":%d' % r.started["job"] in vm.run(["cat", "/proc/audit"]).out)
    f = vm.audit(follow=True, start=1 << 40); time.sleep(0.2); f.s.settimeout(0.5)
    try: got = f.s.recv(10)
    except TimeoutError: got = "quiet"
    check("follow from the future waits", got == "quiet", got); f.close()
    start = vm.audit_lines()[-1]["seq"] + 1; f = vm.audit(follow=True, start=start); r = vm.run(["touch", "/tmp/live"])
    buf = b""
    while b"/tmp/live\",\"flags" not in buf: buf += f.s.recv(65536)
    check("follow sees it live", json.loads(buf.splitlines()[0])["seq"] == start, buf[:200]); f.close()
    f = vm.audit(follow=True, start=vm.audit_lines()[-1]["seq"], job=1 << 50); vm.run(["true"]); f.s.settimeout(0.5)
    try: got = f.s.recv(10)
    except TimeoutError: got = "quiet"
    check("follow one job: nothing else", got == "quiet", got); f.close()
    fs = [vm.audit(follow=True, start=1 << 40) for _ in range(4)]; time.sleep(0.3); x = vm.audit(); d = x.buf
    while True:
        y = x.s.recv(4096)
        if not y: break
        d += y
    check("5th reader is busy", b'"error":"busy"' in d, d); [q.close() for q in fs]; check("readers come back", wait_until(lambda: any("seq" in x for x in vm.audit_lines()), 5))
    for raw in (b"FXA2" + bytes(20), b"FXA1" + struct.pack("<IQQ", 2, 0, 0)):
        x = Conn(vm.uds, 1001); x.send(raw); d = x.s.recv(4096); check("bad audit request", b'"error":"bad-request"' in d, d); x.close()
    x = Conn(vm.uds, 1001); x.send(b"FXA1"); x.close(); check("cut request", any("seq" in x for x in vm.audit_lines()))
    esc = vm.run(["sh", "-c", 'mkdir "/tmp/$N"; rmdir "/tmp/$N"'], env=['N=a"},{"seq":0,"job":1\n\x01\\']); m = vm.audit_lines(start=esc.started["audit_from"]); check("names cannot forge lines", all(isinstance(x["seq"], int) for x in m) and any(x.get("path", "").startswith('/tmp/a"},{') for x in m), m[-3:])

FLOOD = """import os,sys
n=int(sys.argv[1]); p=sys.argv[2]
for i in range(n):
    try: os.mkdir(p+str(i))
    except OSError: pass
    try: os.rmdir(p+str(i))
    except OSError: pass
"""
class Follower(threading.Thread):
    """따라 읽으며 번호가 이어지는지 봐요."""
    def __init__(self, vm, start):
        super().__init__(daemon=True); self.c = vm.audit(follow=True, start=start); self.next = start; self.lost = []; self.lines = 0; self.stopped = False; self.bytes = 0; self.err = None; self.pause = threading.Event(); self.pause.set(); self.start()
    def run(self):
        rest = b""
        try:
            while True:
                self.pause.wait()
                d = self.c.s.recv(1 << 18)
                if not d: return
                self.bytes += len(d); parts = (rest + d).split(b"\n"); rest = parts.pop()
                for p in parts:
                    x = json.loads(p)
                    if x["ev"] == "lost" and "seq" not in x: self.lost.append((x["from"], x["to"])); assert x["from"] == self.next; self.next = x["to"]; continue
                    assert x["seq"] == self.next, (x, self.next); self.next += 1; self.lines += 1
        except (OSError, ValueError, AssertionError) as e: self.err = e
@group
def t_flood(vm):
    start = vm.audit_lines()[-1]["seq"] + 1; f = Follower(vm, start); t = time.time()
    r = vm.run(["python3", "-c", FLOOD, "20000", "/tmp/fl"], sock_timeout=600); dt = time.time() - t
    ok = wait_until(lambda: f.next >= r.exit["audit_to"], 30); check("one flooder, 40000 lines, nothing lost", ok and not f.lost and f.err is None and f.lines >= 40000, (f.lines, f.lost, f.err)); note("flood: %d lines, %.1f MiB in %.1f s" % (f.lines, f.bytes / 1e6, dt))
    # 여럿이 아주 긴 줄로, 시그널로 기다림을 끊으려 하면서
    prog = "import os,signal,sys\nsignal.signal(signal.SIGALRM,lambda *a:None); signal.setitimer(signal.ITIMER_REAL,0.01,0.01)\n" + FLOOD
    n0 = f.lines; r = vm.run(["sh", "-c", 'for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16; do python3 -c "$P" 400 "/tmp/$(printf \'%0200d\' $i)$C" & done; wait'], env=["P=" + prog, "C=" + "\x01" * 40], sock_timeout=600)
    ok = wait_until(lambda: f.next >= r.exit["audit_to"], 60); check("16 flooders with long lines and SIGALRM", ok and not f.lost and f.err is None, (f.lines - n0, f.lost[:5], f.err)); note("16 flooders: %d lines, total %.1f MiB" % (f.lines - n0, f.bytes / 1e6))
    # 읽기를 멈춘 호스트
    base = vm.run(["python3", "-c", FLOOD, "50", "/tmp/fb"]).exit["duration_us"]
    f.pause.clear(); time.sleep(0.2)
    prog = "import os,time\nworst=0;n=0;t0=time.time()\nwhile time.time()-t0<12:\n  t=time.time(); os.mkdir('/tmp/st%d'%n); worst=max(worst,time.time()-t); n+=1\nprint(n,worst)"
    r = vm.run(["python3", "-c", prog], sock_timeout=120); n, worst = r.out.split(); note("host stopped reading: %s mkdirs in 12 s, slowest %s s" % (n.decode(), worst.decode())); check("a stopped reader delays one call by at most about 2 s", 1.0 < float(worst) < 3.0, r)
    t = time.time(); r = vm.run(["sleep", "30"], timeout_ms=300); check("control still quick", r.exit["timed_out"] and time.time() - t < 3, r)
    c = Cmd(vm, ["sh", "-c", "mkdir /tmp/kk; mkdir /tmp/kk2; sleep 7601"]); time.sleep(0.6); t = time.time(); c.send(frame(SIGNAL, struct.pack("<I", 9))); r = c.finish(); check("a waiting program can be killed at once", r.sig == 9 and time.time() - t < 1.0, (r, time.time() - t))
    f.pause.set(); end = vm.run(["true"]).exit["audit_to"]; ok = wait_until(lambda: f.next >= end, 30); check("reading again: all there or counted as lost", ok and f.err is None, (f.next, end, f.err)); note("lost after the pause: %r" % (f.lost,))
    # 아주 긴 줄(이름 두 개 x 4 KiB, 글자 하나가 \\u0001 여섯 글자)을 100개 프로세스가 한꺼번에
    prog = "import os,sys\nd='/root/'+('\x01'*200+'/')*19\nfor i in range(40):\n  try: os.rename(d+sys.argv[1]+'a%d'%i,d+'b')\n  except PermissionError: pass"
    n0, b0, l0 = f.lines, f.bytes, len(f.lost); r = vm.run(["python3", "-c", "import os,sys\nps=[os.fork() for i in range(0)]\nfor i in range(100):\n  if os.fork()==0:\n    sys.argv=['x',str(i)]; exec(os.environ['P']); os._exit(0)\nfor i in range(100): os.wait()"], env=["P=" + prog], user="user", sock_timeout=600)
    ok = wait_until(lambda: f.next >= r.exit["audit_to"], 60); check("100 processes with 48 KB lines: nothing vanishes silently", ok and f.err is None, (f.err, f.lost[l0:])); note("  %d lines, %.1f MiB in %.1f s, lost %r" % (f.lines - n0, (f.bytes - b0) / 1e6, r.exit["duration_us"] / 1e6, f.lost[l0:])); check("  and nothing is lost", not f.lost[l0:])
    f.c.s.shutdown(socket.SHUT_RDWR); f.c.close(); base = 9e9
    r = vm.run(["python3", "-c", FLOOD, "3000", "/root/fb"]); r2 = vm.run(["python3", "-c", FLOOD, "3000", "/root/fb"]); note("6000 lines with nobody reading: %.2f s, again %.2f s (in /tmp with thousands of names: %.2f s)" % (r.exit["duration_us"] / 1e6, r2.exit["duration_us"] / 1e6, vm.run(["python3", "-c", FLOOD, "3000", "/tmp/fb"]).exit["duration_us"] / 1e6)); check("no waiting once the reader is gone", r.exit["duration_us"] < 3000000, r.exit); vm.run("rm -rf /tmp/st* /tmp/f*")
    f = vm.audit(follow=True, start=0); f.close()
    # 고리가 밀린 뒤 처음부터
    r = vm.run(["python3", "-c", FLOOD, "2500", "/tmp/fz"], sock_timeout=120); l = vm.audit_lines(); check("lost marker first", l[0]["ev"] == "lost" and l[0]["from"] == 0 and l[1]["seq"] == l[0]["to"] and [x["seq"] for x in l[1:]] == list(range(l[0]["to"], l[0]["to"] + len(l) - 1)), l[:2])

INNER = r"""
import ctypes, errno, os, struct, sys
libc = ctypes.CDLL(None, use_errno=True)
def sa(cid, port): return struct.pack('<HHIII', 40, 0, port, cid, 0)
def call(f, *a):
    r = f(*a); return 'ok' if r >= 0 else errno.errorcode.get(ctypes.get_errno(), '?')
for cid in (1, 2, int(sys.argv[1]), 0, 0xffffffff):
    for port in (1000, 1001):
        s = libc.socket(40, 1, 0); print('connect', cid, port, call(libc.connect, s, sa(cid, port), 16)); os.close(s)
for port in (1000, 1001, 1009):
    s = libc.socket(40, 1, 0); print('bind', port, call(libc.bind, s, sa(0xffffffff, port), 16)); os.close(s)
"""
@group
def t_attack(vm):
    for who in ("root", "user"):
        r = vm.run(["python3", "-c", INNER, "3"], user=who); t = r.out.decode(); check("%s cannot reach or take ports 1000/1001" % who, "ok" not in t and t.count("\n") == 13, t); note(who + ": " + "; ".join(sorted(set(re.sub(r" \d+ \d+", "", x) if x.startswith("connect") else x for x in t.splitlines()))))
    r = vm.run("for p in $(ls /proc | grep '^[0-9]'); do cat /proc/$p/comm; done | grep -c hostctl; for i in $(seq 1 60); do kill -9 $i 2>/dev/null; done; true"); check("root cannot see or kill the kernel tasks", r.sig == 9 or r.out == b"0\n", r); time.sleep(0.5)
    check("still serving after root killed everything", vm.run(["true"]).code == 0)
    # 스스로 job을 지우려고
    r = vm.run("echo 0 > /proc/self/job; grep -i job /proc/self/status; setpriv --help >/dev/null 2>&1; (setsid sh -c 'touch /tmp/esc1') ; true"); m = vm.audit_lines(start=r.started["audit_from"], job=r.started["job"]); check("setsid keeps the job", any(x.get("path") == "/tmp/esc1" for x in m), m)
    r = vm.run(["forktest"], timeout_ms=20000); note("forktest -> %r" % (r.exit,))
    # 파이프 엿보기
    c = Cmd(vm, ["sh", "-c", "echo up; exec sleep 7701"], user="user"); c.until(b"up"); pid = c.r.started["pid"]
    r = vm.run("ls -l /proc/%d/fd; echo steal > /proc/%d/fd/1; echo rc=$?" % (pid, pid), user="4242"); check("another user cannot open a job's pipes", b"rc=0" not in r.out, r)
    r = vm.run("echo steal > /proc/%d/fd/1; echo rc=$?" % pid, user="user", policies=[("text", "name x\nread /\nexec /\nwrite /\n")]); check("same user inside a policy cannot either", b"rc=0" not in r.out, r)
    r = vm.run("echo steal > /proc/%d/fd/1; echo rc=$?" % pid, user="user"); note("same user, no policy (as on Linux): %r" % bytes(r.out)); c.close()
    # 좀비를 쏟아 종료 코드를 밀어내기
    prog = "import os,time\nfor i in range(150):\n  p=os.fork()\n  if p==0: os._exit(0)\nos._exit(77)"
    rs = [vm.run(["python3", "-c", prog]) for _ in range(5)]; check("exit code survives a zombie flood", all(r.code == 77 for r in rs), rs)
    # /etc/passwd 망가뜨리기
    vm.run("cp -p /etc/passwd /tmp/pw; cp -p /etc/group /tmp/gr")
    for what in ("rm -f /etc/passwd", "rm -f /etc/passwd; mkfifo /etc/passwd", "rm -rf /etc/passwd; mkdir /etc/passwd", "rm -rf /etc/passwd; ln -s /dev/zero /etc/passwd", "rm -f /etc/passwd; ln -s /etc/passwd /etc/passwd", "rm -f /etc/passwd; head -c 3000000 /dev/urandom > /etc/passwd", "head -c 100000 /dev/urandom > /etc/passwd", "printf ':::::\\n::::::\\nuser:x:-1:0::/:/bin/sh\\nuser:x:99999999999:0::/:/bin/sh\\n' > /etc/passwd"):
        vm.run(what); r = vm.run(["true"]); q = vm.run(["true"], user="user"); check("root works, user fails closed: " + what[:60], r.code == 0 and q.error and q.error["error"] == "no-such-user", (r, q))
    r = vm.run("rm -rf /etc/passwd; cp -p /tmp/pw /etc/passwd; id -un"); check("restored", r.out == b"root\n", r)
    vm.run("ln -sf /dev/zero /etc/ferrox/policy/z.policy; mkfifo /etc/ferrox/policy/f.policy; head -c 100000000 /dev/zero > /etc/ferrox/policy/big.policy")
    for n in "z", "f", "big": r = vm.run(["true"], policies=[("name", n)]); check("policy file %s is refused" % n, r.error and r.error["error"] == "policy", r)
    vm.run("rm /etc/ferrox/policy/big.policy")
    # 태스크를 다 써 버리기
    c = Cmd(vm, ["python3", "-c", "import os,time\nn=0\ntry:\n  while True:\n    if os.fork()==0: time.sleep(7702)\n    n+=1\nexcept OSError: print('full',n,flush=True); time.sleep(7702)"]); c.until(b"full"); time.sleep(0.2)
    note("guest filled its tasks: %r" % bytes(c.r.out)); rs = [vm.run(["/bin/busybox", "echo", "in"]) for _ in range(3)]; check("host still gets in when the guest used every task", all(r.out == b"in\n" for r in rs), rs)
    cs = [Cmd(vm, ["sleep", "7703"]) for _ in range(31)]; ok = [x.step() and x.r.started for x in cs]; check("even 31 at once", all(ok), [x.r for x in cs if not x.r.started][:3]); [x.close() for x in cs]
    c.close(); time.sleep(1); check("and they all go", wait_until(lambda: not alive(vm, "7702"), 20), len(alive(vm, "7702")))
    # 메모리를 다 써 버리기
    c = Cmd(vm, ["python3", "-c", "x=[]\nwhile True: x.append(bytearray(1<<20))"], sock_timeout=120); r = c.finish(); check("memory hog ends", r.sig == 9 or r.code, r.exit); check("still serving", vm.run(["true"]).code == 0)

CONSOLE = r"""
import fcntl, os, struct, sys, termios
def t(name, f):
    try: r = f(); print(name, 'ok', r if isinstance(r,(bytes,int)) else '')
    except (OSError, termios.error) as e: print(name, e.args[0])
t('open /dev/tty', lambda: os.open('/dev/tty', os.O_RDWR))
def dev(p):
    fd = os.open(p, os.O_RDWR | os.O_NONBLOCK)
    t(p+' read', lambda: os.read(fd, 100)); t(p+' write', lambda: os.write(fd, b'')); 
    t(p+' TIOCSPGRP', lambda: fcntl.ioctl(fd, termios.TIOCSPGRP, struct.pack('i', os.getpgrp())))
    t(p+' TIOCSTI', lambda: fcntl.ioctl(fd, termios.TIOCSTI, b'X')); t(p+' TIOCSCTTY', lambda: fcntl.ioctl(fd, termios.TIOCSCTTY, 1)); t(p+' TCSETS', lambda: termios.tcsetattr(fd, termios.TCSANOW, termios.tcgetattr(fd)))
    t(p+' isatty', lambda: int(os.isatty(fd)))
for p in ('/dev/console','/dev/tty1','/dev/ttyS0'):
    t(p, lambda: dev(p))
t('after: /dev/tty', lambda: os.open('/dev/tty', os.O_RDWR))
for q in sys.argv[1:]: t('borrow', lambda: dev('/proc/'+q+'/fd/0'))
import pty
m, s = pty.openpty(); t('own pty', lambda: os.read(m, 10) if os.write(s, b'hi') else 0)
"""
@group
def t_console(vm):
    login = vm.run("pidof login || pidof bash").out.decode().split()[0]
    r = vm.run(["python3", "-c", CONSOLE, login], timeout_ms=20000); o = r.out.decode(); note(" | ".join(o.splitlines()))
    check("no console stealing", r.code == 0 and "open /dev/tty 6" in o and not re.search(r"(read|TIOCSPGRP|TIOCSTI|TIOCSCTTY|TCSETS|isatty) ok(?! 0)", o) and "own pty ok" in o, r)
    r = vm.run(["sh", "-c", "read x < /dev/console; echo rc=$?"], timeout_ms=5000); check("reading the console fails at once", b"rc=1" in r.out and not r.exit["timed_out"], r)
    # 우리 OS 자체 호출 SET_FOREGROUND (int 0x80)
    n = len(vm.serial); vm.tty.sendall(b"root\n"); vm.wait_serial(b"assword", start=n); vm.tty.sendall(b"ferrox\n"); vm.wait_serial(b"# ", start=n)
    c = Cmd(vm, ["sh", "-c", "echo up; cat /dev/console; cat; sleep 3"], timeout_ms=30000, flags=F_STDIN); c.until(b"up")
    n = len(vm.serial); vm.tty.sendall(b"echo con$((40+2))sole\n"); vm.wait_serial(b"con42sole", start=n, t=10); check("the login shell keeps its keyboard", True)
    vm.tty.sendall(b"\x03"); time.sleep(0.3); c.send(frame(STDIN_EOF)); r = c.finish(); check("Ctrl+C on the console does not reach a host command", r.code == 0, r)
    n = len(vm.serial); vm.tty.sendall(b"echo -n > /dev/tty && echo tt$((1+1))y; sleep 1000\n"); vm.wait_serial(b"tt2y", start=n, t=10); wait_until(lambda: alive(vm, "sleep 1000")); vm.tty.sendall(b"\x03"); time.sleep(0.3); vm.tty.sendall(b"echo aga$((1+1))in\n"); vm.wait_serial(b"aga2in", start=n, t=10); check("the login shell still has /dev/tty and Ctrl+C", True)
    r = vm.run(["script", "-qc", "tty; echo t > /dev/tty", "/dev/null"], timeout_ms=10000); check("a pty inside the job works", b"/dev/pts/" in r.out and b"t" in r.out.splitlines()[-1], r)

@group
def t_locks(vm):
    r = vm.run(["lockstat"]); line = [x for x in r.out.decode().splitlines() if "violations" in x]; note(line[0]); check("lock order violations 0", "violations 0" in line[0], r.out.decode())

def main():
    a = sys.argv[1:]; smp = 1; mem = "512M"
    if a[:1] == ["-smp"]: smp = int(a[1]); a = a[2:]
    if a[:1] == ["-m"]: mem = a[1]; a = a[2:]
    names = a or [g for g in GROUPS]
    if "locks" not in names: names.append("locks")
    names = [n for n in names if n != "locks"] + ["locks"]
    vm = VM(smp=smp, mem=mem)
    try:
        vm.ready(); print("ready after %.2f s, smp %d" % (vm.ready_s, smp))
        vm.wait_serial(b"login:", 60)
        for n in names:
            print("[%s]" % n, flush=True); t = time.time()
            try: GROUPS[n](vm)
            except Exception: traceback.print_exc(); check(n + " finished", False)
            if vm.panicked() or vm.qemu.poll() is not None: check("kernel alive after " + n, False, vm.serial[-2500:].decode(errors="replace")); break
            print("  (%.1f s)" % (time.time() - t))
    finally:
        open(HK + "/hostctl-serial.txt", "wb").write(vm.serial); vm.stop()
    print("\n%d ok, %d FAIL" % (PASS, FAIL)); sys.exit(FAIL > 0)
main()
