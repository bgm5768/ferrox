"""53단계 hostctl 시험 도구: VM 켜기와 날것의 규약(SDK를 쓰지 않아요)."""
import json, os, re, select, signal, socket, struct, subprocess, sys, tempfile, threading, time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
HK = os.environ.get("HOSTCTL_TMP", "/tmp")   # 임시 빌드와 화면 기록을 두는 곳
# 진짜 빌드(MYOS_TEST_IMAGE=1 cargo build)의 결과. OUT을 비우면 hk의 임시 빌드를 써요.
import glob
OUT = os.environ.get("FERROX_OUT", (glob.glob(ROOT + "/target/debug/build/my_os/*/out/ferrox-vmlinux") or [""])[0].rsplit("/", 1)[0])
VMLINUX = OUT + "/ferrox-vmlinux" if OUT else HK + "/vmlinux"
INITRD = OUT + "/initrd-test.img" if OUT else HK + "/initrd-test.img"
HELLO, STARTED, STDOUT, STDERR, EXIT, ERROR = 1, 2, 3, 4, 5, 6
EXEC, STDIN, STDIN_EOF, SIGNAL = 0x10, 0x11, 0x12, 0x13
ARG, ENV, CWD, USER, PNAME, PTEXT, TIMEOUT, FLAGS = range(1, 9)
F_STDIN, F_KILL = 1, 2

def b(x):
    return x if isinstance(x, bytes) else x.encode()

def frame(kind, body=b""):
    return struct.pack("<BBHI", kind, 0, 0, len(body)) + body

def tlv(tag, v):
    return struct.pack("<HHI", tag, 0, len(v)) + v

def exec_body(argv, env=(), cwd=None, user=None, policies=(), timeout_ms=None, flags=0):
    out = b"".join(tlv(ARG, b(a)) for a in argv)
    out += b"".join(tlv(ENV, b(e)) for e in env)
    if cwd is not None: out += tlv(CWD, b(cwd))
    if user is not None: out += tlv(USER, b(user))
    for kind, v in policies: out += tlv(PNAME if kind == "name" else PTEXT, b(v))
    if timeout_ms: out += tlv(TIMEOUT, struct.pack("<Q", timeout_ms))
    if flags: out += tlv(FLAGS, struct.pack("<I", flags))
    return out

class Result:
    def __init__(self):
        self.hello = self.started = self.exit = self.error = None
        self.out, self.err = bytearray(), bytearray()
        self.t_exec = self.t_exit = 0
        self.eof = False
    @property
    def code(self): return self.exit and self.exit["code"]
    @property
    def sig(self): return self.exit and self.exit["signal"]
    def __repr__(self):
        return "Result(exit=%r error=%r started=%r out=%r err=%r)" % (self.exit, self.error, self.started, bytes(self.out[:300]), bytes(self.err[:300]))

class Conn:
    def __init__(self, uds, port, timeout=60):
        self.s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.s.settimeout(timeout)
        self.s.connect(uds)
        self.s.sendall(b"CONNECT %d\n" % port)
        line = b""
        while not line.endswith(b"\n"):
            c = self.s.recv(1)
            if not c: raise ConnectionError("closed during CONNECT: %r" % line)
            line += c
        if not line.startswith(b"OK "): raise ConnectionError(line)
        self.buf = b""
    def read(self, n):
        while len(self.buf) < n:
            c = self.s.recv(1 << 16)
            if not c: return None
            self.buf += c
        r, self.buf = self.buf[:n], self.buf[n:]
        return r
    def frame(self):
        h = self.read(8)
        if h is None: return None
        kind, z1, z2, n = struct.unpack("<BBHI", h)
        assert z1 == 0 and z2 == 0 and n <= 65536, h
        body = self.read(n)
        assert body is not None, "truncated frame"
        return kind, body
    def send(self, data): self.s.sendall(data)
    def close(self): self.s.close()

class Cmd(Conn):
    """명령 연결 하나"""
    def __init__(self, vm, *a, stdin=None, raw=None, **kw):
        super().__init__(vm.uds, 1000, kw.pop("sock_timeout", 60))
        self.r = Result()
        k, body = self.frame()
        assert k == HELLO, (k, body)
        self.r.hello = json.loads(body)
        if raw is None:
            if stdin is not None: kw["flags"] = kw.get("flags", 0) | F_STDIN
            raw = frame(EXEC, exec_body(*a, **kw))
        self.r.t_exec = time.perf_counter()
        self.writer = None
        try: self.send(raw)
        except OSError: pass
        if stdin is not None:
            def feed():
                try:
                    v = memoryview(stdin)
                    for i in range(0, len(v), 65536): self.send(frame(STDIN, bytes(v[i:i + 65536])))
                    self.send(frame(STDIN_EOF))
                except OSError: pass
            self.writer = threading.Thread(target=feed, daemon=True); self.writer.start()
    def step(self):
        """프레임 하나. 끝이면 False"""
        f = self.frame()
        r = self.r
        if f is None:
            r.eof = True
            return False
        k, body = f
        assert r.exit is None and r.error is None, "frame after the last one: %r" % (f,)
        if k == STARTED: assert r.started is None; r.started = json.loads(body)
        elif k == STDOUT: assert r.started and body; r.out += body
        elif k == STDERR: assert r.started and body; r.err += body
        elif k == EXIT: assert r.started; r.exit = json.loads(body); r.t_exit = time.perf_counter()
        elif k == ERROR: r.error = json.loads(body); r.t_exit = time.perf_counter()
        else: raise AssertionError("bad frame type %d" % k)
        return True
    def finish(self):
        while self.step(): pass
        self.close()
        if self.writer: self.writer.join(5)
        return self.r
    def until(self, what):
        while what not in self.r.out:
            assert self.step(), "ended before %r: %r" % (what, self.r)

class VM:
    def __init__(self, smp=1, mem="512M", initrd=None, net=True, append="", vmlinux=None, verbose=False):
        self.dir = tempfile.mkdtemp(prefix="hk-", dir="/tmp")
        self.uds = self.dir + "/vsock.sock"
        self.audit_file = self.dir + "/audit.jsonl"
        self.log = open(self.dir + "/backend.log", "wb")
        self.back = subprocess.Popen([sys.executable, "-I", ROOT + "/sdk/python/ferrox/vhost_vsock.py", "--vhost", self.dir + "/vhost.sock", "--uds", self.uds] + (["-v"] if verbose else []), stderr=self.log, stdout=self.log)
        self.wait_file(self.dir + "/vhost.sock")
        cmd = ["qemu-system-x86_64", "-M", "microvm,x-option-roms=off,isa-serial=on,rtc=on,pit=on,pic=on,acpi=off,pcie=off,memory-backend=mem",
               "-nodefaults", "-no-user-config", "-display", "none", "-no-reboot", "-kernel", vmlinux or VMLINUX, "-initrd", initrd or INITRD,
               "-m", mem, "-object", "memory-backend-memfd,id=mem,size=%s,share=on" % mem, "-smp", str(smp),
               "-serial", "unix:%s/tty.sock,server=on,wait=off" % self.dir, "-serial", "file:" + self.audit_file,
               "-global", "virtio-mmio.force-legacy=false", "-chardev", "socket,id=vs,path=%s/vhost.sock" % self.dir, "-device", "vhost-user-vsock-device,chardev=vs"]
        cmd += ["-monitor", "unix:%s/mon.sock,server=on,wait=off" % self.dir]
        if net: cmd += ["-netdev", "user,id=n0", "-device", "virtio-net-device,netdev=n0"]
        if append: cmd += ["-append", append]
        self.t0 = time.time()
        self.qemu = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stderr=self.log, stdout=self.log)
        self.wait_file(self.dir + "/tty.sock")
        self.tty = socket.socket(socket.AF_UNIX); self.tty.connect(self.dir + "/tty.sock")
        self.serial = b""
        threading.Thread(target=self._pump, daemon=True).start()
    def _pump(self):
        while True:
            try: d = self.tty.recv(65536)
            except OSError: return
            if not d: return
            self.serial = self.serial + d
    def wait_file(self, p, t=20):
        end = time.time() + t
        while not os.path.exists(p):
            assert time.time() < end, p
            time.sleep(0.01)
    def wait_serial(self, what, t=60, start=0):
        end = time.time() + t
        while what not in self.serial[start:]:
            if time.time() > end or self.qemu.poll() is not None:
                raise TimeoutError("%r not on serial; tail: %s" % (what, self.serial[-3000:].decode(errors="replace")))
            time.sleep(0.01)
    def ready(self, t=60):
        """1000번이 답할 때까지"""
        end = time.time() + t
        while True:
            try:
                c = Conn(self.uds, 1000, 10); f = c.frame(); c.close()
                if f and f[0] == HELLO: self.ready_s = time.time() - self.t0; return self
            except (OSError, ConnectionError): pass
            if time.time() > end or self.qemu.poll() is not None:
                raise TimeoutError("not ready: " + self.serial[-3000:].decode(errors="replace"))
            time.sleep(0.02)
    def run(self, *a, **kw):
        if a and isinstance(a[0], str): a = (["sh", "-c", a[0]],) + a[1:]
        return Cmd(self, *a, **kw).finish()
    def audit(self, follow=False, start=0, job=0, timeout=60):
        c = Conn(self.uds, 1001, timeout)
        try: c.send(b"FXA1" + struct.pack("<IQQ", 1 if follow else 0, start, job))
        except BrokenPipeError: pass   # 자리가 없으면 기록 쪽이 먼저 말하고 끊어요. 그 말은 읽을 수 있어요.
        return c
    def audit_lines(self, **kw):
        c = self.audit(**kw); data = c.buf
        while True:
            d = c.s.recv(65536)
            if not d: break
            data += d
        c.close()
        return [json.loads(x) for x in data.decode().splitlines()]
    def rips(self, n=20, gap=0.05, elf=ROOT + "/kernel/target/x86_64-my_os/debug/kernel"):
        """커널이 어디를 돌고 있나요? (QEMU 모니터로 RIP을 뽑아 함수 이름으로)"""
        m = socket.socket(socket.AF_UNIX); m.connect(self.dir + "/mon.sock"); m.settimeout(2); got = []
        def ask(q, want):
            m.sendall(q + b"\n"); d = b""
            while want not in d or not d.rstrip().endswith(b"(qemu)"): d += m.recv(65536)
            return d.decode(errors="replace")
        ask(b"info status", b"VM status")
        for _ in range(n):
            t = ask(b"info registers -a", b"XMM15" if False else b"RIP"); got += list(zip(re.findall(r"RIP=([0-9a-f]+)", t), re.findall(r"RSP=([0-9a-f]+)", t))); time.sleep(gap)
        stack = ask(b"x/160gx 0x" + got[-1][1].encode(), b"0x"); m.close()
        def names(a):
            o = subprocess.run(["addr2line", "-Cfe", elf] + ["0x" + x for x in a], capture_output=True, text=True).stdout.splitlines(); return [re.sub(r"::h[0-9a-f]{16}", "", x) for x in o[::2]]
        import collections
        rets = [x[2:] for x in re.findall(r"0xffffffff8[0-9a-f]+", stack)]
        return collections.Counter(names([g[0] for g in got])).most_common(), names(rets) if rets else []
    def panicked(self): return "커널 패닉".encode() in self.serial or b"KERNEL PANIC" in self.serial
    def stop(self):
        for p in (self.qemu, self.back):
            if p.poll() is None: p.kill(); p.wait()
