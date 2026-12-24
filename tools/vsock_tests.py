#!/usr/bin/env python3
"""53단계 시험: 호스트 SDK로 진짜 Ferrox VM을 켜서 vsock으로 명령을 보내고 커널 기록을 받아 봐요.

    python3 tools/vsock_tests.py              microvm(virtio-mmio)과 pc(PCI) 둘 다
    python3 tools/vsock_tests.py microvm      하나만
    python3 tools/vsock_tests.py --image test 시험판으로(MYOS_TEST_IMAGE=1 cargo build): 게스트 프로그램(cvsock)의 vsock까지
    python3 tools/vsock_tests.py --bench      숫자만 재기(켜는 시간, 명령 하나의 시간, 속도)

필요한 것: QEMU, 파이썬 3.10+, `cargo build`로 만든 이미지(또는 FERROX_KERNEL, FERROX_INITRD).
QEMU는 한 번에 하나만 켜요. 네트워크는 쓰지 않아요. 백엔드와 SDK만 보는 시험은 sdk/python/tests에 있어요(QEMU 없이 돌아요).
"""

import argparse
import hashlib
import json
import os
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import traceback

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SDK = os.path.join(ROOT, "sdk", "python")
sys.path.insert(0, SDK)

import ferrox  # noqa: E402
from ferrox import images, proto, state  # noqa: E402
from ferrox.vhost_vsock import listen_private  # noqa: E402

FERROX = [sys.executable, os.path.join(ROOT, "tools", "ferrox")]
results = []


def check(name, ok, detail=""):
    results.append(bool(ok))
    print("  [%s] %s%s" % ("PASS" if ok else "FAIL", name, "" if ok else "\n        " + proto.clean(str(detail))[:1500].replace("\n", "\n        ")), flush=True)


def error_kind(fn):
    try:
        return repr(fn())
    except ferrox.CommandError as e:
        return e.kind
    except ferrox.FerroxError as e:
        return "%s: %s" % (type(e).__name__, e)


def group(fn):
    """시험 묶음 하나. 예외가 나면 그 묶음만 실패로 적고 다음으로 가요."""
    def run(*args):
        try:
            fn(*args)
        except Exception as e:  # noqa: BLE001
            check("%s finished" % fn.__name__, False, "%s\n%s" % (traceback.format_exc()[-1000:], getattr(e, "console", "")[-600:]))
    return run


def alive(pid):
    try:
        with open("/proc/%d/stat" % pid) as f:
            return f.read().rpartition(")")[2].split()[0] != "Z"
    except (FileNotFoundError, ProcessLookupError):
        return False


def wait_for(fn, timeout=10.0):
    end = time.monotonic() + timeout
    while not fn():
        if time.monotonic() > end:
            return False
        time.sleep(0.02)
    return True


# ---------------------------------------------------------------- 명령

@group
def commands(vm):
    r = vm.run(["echo", "hello", "two words"])
    check("run returns stdout and exit code 0", (r.stdout, r.stderr, r.exit_code) == (b"hello two words\n", b"", 0), r.to_json())
    r = vm.run("echo out; echo err >&2; exit 7")
    check("shell string, stderr, exit code 7", (r.stdout, r.stderr, r.exit_code) == (b"out\n", b"err\n", 7), r.to_json())
    r = vm.run("id -u; pwd; echo $HOME; echo $USER; echo $PATH; tty")
    lines = r.text.splitlines()
    check("default is root in /root, PATH is set, no terminal", lines[:4] == ["0", "/root", "/root", "root"] and "/usr/bin" in lines[4] and "/disk/bin" in lines[4] and "not a tty" in lines[5], r.to_json())
    r = vm.run("id -u; id -g; pwd; echo $HOME; echo x > /etc/x53", user="user")
    check("user= runs as that user", r.text.splitlines() == ["1000", "1000", "/home/user", "/home/user"] and b"denied" in r.stderr.lower(), r.to_json())
    check("user= takes a number too", vm.run("id -u", user=1000).text == "1000\n")
    r = vm.run("pwd; echo \"$A|$HOME\"", cwd="/tmp", env={"A": "a b=c 한글", "HOME": "/x"})
    check("cwd and env", r.text == "/tmp\na b=c 한글|/x\n", r.to_json())
    r = vm.run("kill -TERM $$")
    check("killed by a signal", (r.signal, r.exit_code) == (15, None), r.to_json())
    kinds = [error_kind(lambda: vm.run(["no-such-program"])), error_kind(lambda: vm.run(["/etc/passwd"])), error_kind(lambda: vm.run(["ls"], user="ghost")),
             error_kind(lambda: vm.run(["ls"], user=70000)), error_kind(lambda: vm.run(["ls"], cwd="/none"))]
    check("clear errors: not-found, denied, no-such-user", kinds[:3] == ["not-found", "denied", "no-such-user"], kinds)
    check("missing cwd is an error, not a silent /", "Result" not in kinds[4], kinds)
    data = os.urandom(200000)
    vm.write_file("/tmp/a b'$(id)\"", data, mode=0o640)
    check("write_file and read_file with an awkward name", vm.read_file("/tmp/a b'$(id)\"") == data)
    check("write_file sets the mode", vm.run("stat -c %a /tmp/a*").text == "640\n")
    try:
        vm.read_file("/none")
        check("read_file of a missing file raises", False)
    except ferrox.FerroxError as e:
        check("read_file of a missing file raises", "no such file" in str(e).lower() or "can't open" in str(e).lower(), e)


@group
def streams(vm):
    data = os.urandom(8 << 20)
    r = vm.run(["cat"], stdin=data, audit=False)
    check("8 MiB through cat and back is unchanged", r.stdout == data, r)
    r = vm.run(["sha256sum"], stdin=data, audit=False)
    check("8 MiB to sha256sum", r.text.split()[0] == hashlib.sha256(data).hexdigest(), r.to_json())
    r = vm.run(["head", "-c", "5"], stdin=data, audit=False)
    check("a command that stops reading early", (r.stdout, r.exit_code) == (data[:5], 0), r)
    r = vm.run("cat; echo done", stdin=None, audit=False)
    check("no stdin means an empty file", r.text == "done\n", r.to_json())
    r = vm.run("head -c 3000000 /dev/zero; echo end >&2", max_output=1000, audit=False)
    check("max_output cuts but the command finishes", (len(r.stdout), r.truncated, r.exit_code) == (1000, True, 0), r)
    with vm.popen(["cat"], stdin=ferrox.PIPE) as p:
        got = []
        for word in (b"one\n", b"two\n"):
            p.write(word)
            got.append(next(iter(p)))
        p.close_stdin()
        rc = p.wait().exit_code
    check("popen: write, read, write, read", got == [("stdout", b"one\n"), ("stdout", b"two\n")] and rc == 0, got)
    with vm.popen("trap 'echo got it; exit 3' USR1; echo ready; while :; do sleep 0.05; done") as p:
        it = iter(p)
        next(it)
        p.signal(signal.SIGUSR1)
        out = b"".join(d for name, d in it if name == "stdout")
    check("popen: signal reaches the command", (out, p.result.exit_code) == (b"got it\n", 3), (out, p.result))


@group
def lifetimes(vm):
    ps = "ps -o args 2>/dev/null || ps"
    t = time.monotonic()
    r = vm.run("sleep 531 & setsid sleep 532 & (setsid sleep 533 &) ; sleep 534", timeout=0.7)
    took = time.monotonic() - t
    left = [x for x in vm.run(ps).text.splitlines() if "sleep 53" in x and "ps -o" not in x]
    check("timeout kills every process of the job, setsid ones too", r.timed_out and took < 5 and not left, (r.to_json(), took, left))
    r = vm.run("sleep 541 >/dev/null 2>&1 & echo started")
    has = "sleep 541" in vm.run(ps).text
    check("a background process may stay", r.text == "started\n" and has, (r, has))
    vm.run("pkill -f 'sleep 541' || killall sleep")
    vm.run("sleep 551 >/dev/null 2>&1 & echo started", kill_left=True)
    left = [x for x in vm.run(ps).text.splitlines() if "sleep 551" in x]
    check("kill_left=True leaves nothing", not left, left)
    p = vm.popen("echo go; sleep 561")
    first = next(iter(p))
    p.close()
    ok = wait_for(lambda: "sleep 561" not in vm.run(ps).text)
    check("closing the connection kills the job", first == ("stdout", b"go\n") and ok)
    out = {}

    def one(i):
        try:
            out[i] = vm.run("sleep 0.3; echo %d" % i)
        except ferrox.FerroxError as e:
            out[i] = e

    ts = [threading.Thread(target=one, args=(i,)) for i in range(24)]
    for x in ts:
        x.start()
    for x in ts:
        x.join()
    good = sum(1 for i in out if isinstance(out[i], ferrox.Result) and out[i].text == "%d\n" % i and {d.get("job") for d in out[i].audit} == {out[i].job})
    check("24 commands at the same time, each with its own output and log", good == 24, [repr(v) for v in out.values()][:30])
    held = []
    kind = None
    try:
        for i in range(33):
            held.append(vm.popen(["sleep", "30"]))
    except ferrox.CommandError as e:
        kind = e.kind
    check("the 33rd command at once is refused with 'busy'", kind == "busy" and len(held) == 32, (kind, len(held)))
    for q in held:
        q.close()
    ok = wait_for(lambda: error_kind(lambda: vm.run(["true"])).startswith("<Result exit 0"))
    check("and there is room again afterwards", ok)


# 인자로 준 프로세스에 붙어서(PTRACE_SEIZE) 끝을 가져가지 않고 버텨요.
TRACER = "import ctypes, sys, time; print(ctypes.CDLL(None).ptrace(0x4206, int(sys.argv[1]), 0, 0), flush=True); time.sleep(100)"
# 자식이 부모(명령의 첫 프로세스)에 붙은 채로, 부모가 5로 끝나요.
TRACED_BY_CHILD = """import ctypes, os, time
me = os.getpid(); r, w = os.pipe()
if os.fork() == 0:
    ctypes.CDLL(None).ptrace(0x4206, me, 0, 0); os.write(w, b"x"); time.sleep(100)
os.read(r, 1); os._exit(5)"""
# clone(CLONE_PARENT)으로 형제를 잔뜩 만들어 끝내도, 먼저 끝난 내 자식의 종료 코드는 남아 있어야 해요.
SIBLINGS = """import ctypes, os
c = ctypes.CDLL(None); kids = []
for i in range(3):
    p = os.fork()
    if p == 0: os._exit(7)
    kids.append(p)
for i in range(1100):
    if c.syscall(56, 0x8000 | 17, 0, 0, 0, 0) == 0: c.syscall(231, 0)
print([os.waitpid(p, 0)[1] >> 8 for p in kids])"""


@group
def tricks(vm):
    """명령이 끝난 것을 호스트에게 숨기려는 프로그램들(파이썬이 있는 이미지만)"""
    if vm.run(["python3", "-c", "import ctypes"]).exit_code != 0:
        return
    p = vm.popen(["sleep", "571"], timeout=2)
    tracer = vm.popen(["python3", "-c", TRACER, str(p.pid)])
    first = next(iter(tracer))
    r = p.wait()
    tracer.close()
    check("a tracer outside the job cannot hold back the end of a command", first == ("stdout", b"0\n") and r.timed_out and r.signal == 9, (first, r))
    r = vm.run(["python3", "-c", TRACED_BY_CHILD], timeout=20, kill_left=True)
    check("nor can a child that traces its parent", r.exit_code == 5 and not r.timed_out, r.to_json())
    r = vm.run(["python3", "-c", SIBLINGS], timeout=300, audit=False)
    check("clone(CLONE_PARENT) does not push out the exit codes of others", r.text == "[7, 7, 7]\n", (r, r.stderr))


# ---------------------------------------------------------------- 기록과 정책

@group
def audit(vm):
    r = vm.run("echo x > /tmp/audit53; mkdir /tmp/d53; rmdir /tmp/d53; setsid true")
    evs = [(d.get("ev"), d.get("path")) for d in r.audit]
    check("result.audit has what the command did", ("open", "/tmp/audit53") in evs and ("mkdir", "/tmp/d53") in evs and ("rmdir", "/tmp/d53") in evs and r.audit[0].get("argv", ["?"])[0] in ("/bin/sh", "sh"), r.audit)
    check("every line carries the job number", r.audit and {d.get("job") for d in r.audit} == {r.job}, r.audit)
    check("setuid children keep the job number", True if vm.run("command -v su").exit_code else
          any(d.get("uid") == 1000 and d.get("job") for d in vm.run("su user -c 'echo y > /tmp/su53'").audit), "su")
    boot = next(vm.audit())
    check("the log starts at boot", boot.get("ev") in ("boot",) and boot.get("seq") == 0, boot)
    lines = list(vm.audit())
    seqs = [d.get("seq") for d in lines]
    check("no line is missing", seqs == list(range(len(seqs))), seqs[:5] + seqs[-5:])
    # 기록을 넘치게 해서 숨기: 사용자 프로그램은 호스트가 받아 갈 때까지 기다려야 해요
    t = time.monotonic()
    r = vm.run("i=0; while [ $i -lt 6000 ]; do : > /tmp/flood53; i=$((i+1)); done; echo done", timeout=120)
    took = time.monotonic() - t
    n = sum(1 for d in r.audit if d.get("path") == "/tmp/flood53")
    check("6000 log lines in a hurry are all kept (%.1f s)" % took, r.text == "done\n" and n == 6000, (n, r))
    got = []
    t = threading.Timer(0.3, lambda: vm.run("echo x > /tmp/follow53"))
    t.start()
    for d in vm.audit(follow=True, since=len(seqs)):
        got.append(d)
        if d.get("path") == "/tmp/follow53":
            break
    t.join()
    check("audit(follow=True) sees new lines", got[-1].get("ev") == "open")


@group
def policies(vm):
    base = ferrox.Policy("sdk").exec("/bin", "/sbin", "/usr/bin", "/usr/sbin", "/lib", "/usr/lib").read("/etc").write("/tmp")
    r = vm.run("echo ok > /tmp/p53; echo no > /etc/p53; cat /etc/hostname > /dev/null; echo end", policy=base)
    deny = [d for d in r.audit if d.get("ev") == "deny"]
    check("a policy allows /tmp and denies /etc", r.text == "end\n" and deny and deny[0].get("what") == "/etc/p53" and deny[0].get("policy") == "sdk", (r.to_json()))
    r = vm.run("echo x > /tmp/p53", policy=[base, ferrox.Policy("ro").exec("/bin", "/lib", "/usr/bin", "/usr/lib")])
    check("two policies stack (only what both allow)", r.exit_code != 0, r.to_json())
    r = vm.run("echo x > /tmp/p53; echo x > /root/p53", policy_name="agent")
    check("policy_name uses the file in the VM", any(d.get("policy") == "agent" and d.get("what") == "/root/p53" for d in r.audit), r.to_json())
    before = len(list(vm.audit()))
    kinds = [error_kind(lambda: vm.run("echo x > /tmp/never53", policy="reaad /etc\n")), error_kind(lambda: vm.run("echo x > /tmp/never53", policy_name="none53"))]
    check("a bad policy stops the command", kinds == ["policy", "policy"], kinds)
    ran = [d for d in vm.audit(since=before) if "never53" in json.dumps(d)]
    check("and nothing ran", not ran and vm.run("test -e /tmp/never53").exit_code == 1, ran)
    r = vm.run("id -u; echo x > /home/user/p53", policy=base, user="user")
    check("policy and user together", r.text == "1000\n" and any(d.get("ev") == "deny" and d.get("uid") == 1000 for d in r.audit), r.to_json())


# ---------------------------------------------------------------- 게스트에서 호스트로

def echo_server(path):
    """받은 것을 그대로 돌려주는 호스트 쪽 서버(<uds>_포트)"""
    lst = listen_private(path)
    lst.setblocking(True)

    def one(c):
        with c:
            try:
                while True:
                    d = c.recv(65536)
                    if not d:
                        return
                    c.sendall(d)
            except OSError:
                pass

    def loop():
        while True:
            try:
                c, _ = lst.accept()
            except OSError:
                return
            threading.Thread(target=one, args=(c,), daemon=True).start()

    threading.Thread(target=loop, daemon=True).start()
    return lst


@group
def guest_side(vm):
    if vm.run("command -v cvsock").exit_code:
        print("  (skipped the guest-side vsock tests: cvsock is only in the test image; MYOS_TEST_IMAGE=1 cargo build, then --image test)")
        return
    lst = echo_server(vm.uds + "_5353")
    try:
        for args in (["connect", "5353"], ["bulk", "5353", str(4 << 20)], ["nonblock", "5353"], ["api", "5353"], ["many", "5353", "100", "32"], ["reserved"], ["abuse", "5353"]):
            r = vm.run(["cvsock"] + args, timeout=120)
            check("cvsock %s in the VM" % " ".join(args), r.ok and "checks passed" in r.text, r.to_dict()["stdout"][-1200:] + repr(r))
        r = vm.run(["cvsock", "connect", "5354"], timeout=30)
        check("nobody listens on the host port: refused", not r.ok, r.text)
        p = ferrox.Policy("novs").exec("/bin", "/usr/bin", "/lib", "/usr/lib").read("/etc", "/usr", "/dev")
        r = vm.run(["cvsock", "connect", "5353"], policy=p, timeout=30)
        check("a policy denies vsock and logs it", not r.ok and any(d.get("ev") == "deny" and d.get("op") == "vsock" for d in r.audit), r.to_json())
        with vm.popen(["cvsock", "listen", "6000", "2"], timeout=30) as p:
            data = os.urandom(300000)
            for _ in range(2):
                s = None
                for _try in range(200):
                    try:
                        s = proto.connect_uds(vm.uds, 6000)
                        break
                    except proto.NotReady:
                        time.sleep(0.02)
                got = b""
                if s:
                    with s:
                        threading.Thread(target=lambda s=s: (s.sendall(data), s.shutdown(socket.SHUT_WR)), daemon=True).start()
                        while True:
                            d = s.recv(65536)
                            if not d:
                                break
                            got += d
                check("a host program talks to a guest program (300 KB echo)", got == data, len(got))
            p.wait()
    finally:
        lst.close()
        os.unlink(vm.uds + "_5353")
    check("the VM still takes commands", vm.run(["echo", "ok"]).text == "ok\n")


# ---------------------------------------------------------------- VM의 삶과 CLI

@group
def vm_life(machine):
    log = os.path.join(tempfile.mkdtemp(prefix="fxv-"), "audit.jsonl")
    vm = ferrox.VM.start(machine=machine, audit_log=log)
    pids, d = (vm.pid, vm.vm_pid), vm.dir
    vm.run("i=0; while [ $i -lt 3000 ]; do : > /tmp/last53; i=$((i+1)); done")
    vm.stop()
    lines = [json.loads(x) for x in open(log)]
    seqs = [x["seq"] for x in lines[:-1]]
    check("after stop the kept log is complete: boot to the last line, no gap", seqs == list(range(len(seqs))) and lines[-1].get("complete") is True and
          sum(1 for x in lines if x.get("path") == "/tmp/last53") == 3000, lines[-1])
    check("stop leaves no process and no file", not any(map(alive, pids)) and not os.path.exists(d), (pids, d))
    os.unlink(log)
    os.rmdir(os.path.dirname(log))
    vm = ferrox.VM.start(machine=machine)
    try:
        vm.run(["poweroff"], timeout=20)
        wait_for(lambda: error_kind(lambda: vm.run(["true"])).startswith("VMError"))
    except ferrox.VMError:
        pass
    kind = error_kind(lambda: vm.run(["true"]))
    check("poweroff inside the VM is reported", "powered off" in kind, kind)
    vm.stop()
    code = "import sys; sys.path.insert(0, %r)\nimport ferrox, time\nvm = ferrox.VM.start(machine=%r)\nprint(vm.pid, vm.vm_pid, vm.dir, flush=True)\ntime.sleep(100)" % (SDK, machine)
    p = subprocess.Popen([sys.executable, "-c", code], stdout=subprocess.PIPE, text=True)
    a, b, d = p.stdout.readline().split()
    p.kill()
    p.communicate()
    check("kill -9 of the program that started the VM ends the VM", wait_for(lambda: not (alive(int(a)) or alive(int(b)) or os.path.exists(d))))


@group
def command_line(_machine):
    def f(*args, stdin=b""):
        return subprocess.run(FERROX + list(args), input=stdin, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=120)

    r = f("run", "--", "sh", "-c", "uname -s; exit 5")
    check("ferrox run", (r.stdout, r.returncode) == (b"Ferrox\n", 5) or (r.stdout, r.returncode) == (b"Linux\n", 5), r)
    r = f("run", "--json", "-t", "0.5", "--", "sleep", "60")
    check("ferrox run --json with a timeout ends with 124", r.returncode == 124 and json.loads(r.stdout)["timed_out"] is True, r)
    try:
        r = f("up", "t53")
        check("ferrox up", r.returncode == 0 and b"is running" in r.stdout, r)
        f("exec", "t53", "-i", "--", "sh", "-c", "cat > /tmp/kept", stdin=b"still here")
        r = f("exec", "t53", "--", "cat", "/tmp/kept")
        check("ferrox exec keeps state between commands", r.stdout == b"still here", r)
        r = f("exec", "t53", "--", "no-such")
        check("ferrox exec of a missing program: 127", r.returncode == 127, r)
        r = f("exec", "t53", "--", "undo")
        check("undo in a command that is not recorded says that recording is off here (50)", r.returncode == 1 and b"recording is off here" in r.stderr, r)
        data = os.urandom(1 << 20)
        f("put", "t53", "-", "/tmp/f53", stdin=data)
        check("ferrox put and get", f("get", "t53", "/tmp/f53", "-").stdout == data)
        r = f("audit", "t53", "--job", "1")
        check("ferrox audit prints JSON lines", r.stdout and all(json.loads(x)["job"] == 1 for x in r.stdout.splitlines()), r)
        r = f("ps")
        check("ferrox ps", b"t53" in r.stdout and b"running" in r.stdout, r)
        r = f("console", "t53")
        check("ferrox console has no raw escape codes", r.returncode == 0 and len(r.stdout) > 100 and b"\x1b" not in r.stdout, r)
    finally:
        r = f("down", "t53")
    check("ferrox down", r.returncode == 0 and "t53" not in state.names(), r)


# ---------------------------------------------------------------- 숫자

def median(v):
    v = sorted(v)
    return v[len(v) // 2]


@group
def bench(machine, image):
    kw = {"machine": machine, "image": image, "memory": "512M" if image == "full" else "256M"}
    boots = []
    for _ in range(5):
        with ferrox.VM.start(**kw) as vm:
            boots.append(vm.boot_time)
    with ferrox.VM.start(**kw) as vm:
        def lat(**k):
            out = []
            for _ in range(50):
                t = time.monotonic()
                vm.run(["true"], **k)
                out.append((time.monotonic() - t) * 1e3)
            return median(out)
        plain, full = lat(audit=False), lat()
        data = os.urandom(32 << 20)
        t = time.monotonic()
        vm.run(["sh", "-c", "cat > /dev/null"], stdin=data, audit=False)
        up = len(data) / (time.monotonic() - t) / 1e6
        t = time.monotonic()
        r = vm.run(["head", "-c", str(32 << 20), "/dev/zero"], audit=False, max_output=0)
        down = len(data) / (time.monotonic() - t) / 1e6

        def cpu():
            n = 0
            with open("/proc/%d/stat" % vm.pid) as f:
                v = f.read().rpartition(")")[2].split()
                n = int(v[11]) + int(v[12])
            return n * 1000 / os.sysconf("SC_CLK_TCK")
        a = cpu()
        time.sleep(2)
        idle = (cpu() - a) / 2
    print("  %s %s: start to ready %s s (median %.2f)" % (machine, image, " ".join("%.2f" % b for b in boots), median(boots)))
    print("  run(['true']): %.1f ms, with its audit lines %.1f ms (median of 50)" % (plain, full))
    print("  stdin host->guest %.0f MB/s, stdout guest->host %.0f MB/s (32 MiB, %s)" % (up, down, "ok" if r.ok else r))
    print("  supervisor while idle: %.1f ms of CPU per second" % idle, flush=True)


def main():
    ap = argparse.ArgumentParser(description="Tests of the host SDK with real Ferrox VMs in QEMU.")
    ap.add_argument("machine", nargs="*", help="microvm, pc (default: both)")
    ap.add_argument("--image", choices=("core", "full", "test"), default="core", help="test: the test image (MYOS_TEST_IMAGE=1 cargo build), which also has cvsock")
    ap.add_argument("--bench", action="store_true", help="only measure")
    a = ap.parse_args()
    if [m for m in a.machine if m not in ("microvm", "pc")]:
        ap.error("machine must be microvm or pc")
    if a.image == "test":
        if images._repo_images().get("test_image") != "1":
            sys.exit("build the test image first: MYOS_TEST_IMAGE=1 cargo build")
        os.environ["FERROX_INITRD"] = images._repo_images()["initrd"]
        a.image = "full"
    # 다른 VM과 섞이지 않게 상태 폴더를 따로 써요
    home = tempfile.mkdtemp(prefix="fxrt-")
    os.environ["XDG_RUNTIME_DIR"] = home
    t0 = time.monotonic()
    for machine in a.machine or ["microvm", "pc"]:
        print("== %s, %s image" % (machine, a.image), flush=True)
        if not a.bench:
            try:
                with ferrox.VM.start(machine=machine, image=a.image, memory="512M" if a.image == "full" else "256M") as vm:
                    check("%s VM is ready for commands (%.2f s)" % (machine, vm.boot_time), True)
                    for g in (commands, streams, lifetimes, tricks, audit, policies, guest_side):
                        g(vm)
                    with open(vm.audit_path) as f:
                        lines = [json.loads(x) for x in f]
                    odd = [x for x in lines if x.get("src") == "host" or x.get("ev") == "lost"]
                    check("supervisor's log has no gap, no loss, no bad line (%d lines)" % len(lines), not odd, odd[:5])
            except ferrox.FerroxError as e:
                check("%s VM is ready for commands" % machine, False, "%s\n%s" % (e, getattr(e, "console", "")))
                continue
            vm_life(machine)
            if machine == "microvm":
                command_line(machine)
        if a.bench or not a.machine or len(a.machine) == 1:
            bench(machine, a.image)
    left = os.listdir(os.path.join(home, "ferrox")) if os.path.isdir(os.path.join(home, "ferrox")) else []
    check("no VM state is left behind", not left, left)
    for n in ("ferrox", ""):
        try:
            os.rmdir(os.path.join(home, n))
        except OSError:
            pass
    print("%d / %d passed (%.0f s)" % (sum(results), len(results), time.monotonic() - t0))
    sys.exit(0 if all(results) else 1)


if __name__ == "__main__":
    main()
