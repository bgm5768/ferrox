"""(53단계) SDK와 CLI 시험. QEMU 없이 돌아요: fakeguest.py가 게스트 커널과 QEMU를 흉내 내요."""

import contextlib
import io
import json
import os
import shutil
import signal
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SDK = os.path.dirname(HERE)
sys.path[:0] = [SDK, HERE]

import ferrox  # noqa: E402
from ferrox import cli, firecracker, images, proto, qemu, state, supervisor  # noqa: E402
from ferrox.vhost_vsock import listen_private  # noqa: E402
import fakeguest  # noqa: E402

TOOL = [sys.executable, "-m", "ferrox"]


def wait_for(fn, what, timeout=8.0):
    end = time.monotonic() + timeout
    while not fn():
        if time.monotonic() > end:
            raise AssertionError("timed out: " + what)
        time.sleep(0.01)


def alive(pid):
    try:
        with open("/proc/%d/stat" % pid) as f:
            return f.read().rpartition(")")[2].split()[0] != "Z"
    except (FileNotFoundError, ProcessLookupError):
        return False


class PolicyText(unittest.TestCase):
    def test_build(self):
        p = ferrox.Policy("agent").read("/etc", "/home").write("/tmp").exec("/bin").connect("*.example.com:443", "10.0.0.0/8:*")
        p.connect("10.0.2.2", proto=None).listen(8080, "9000-9010").listen(53, proto="udp").dns("10.0.2.3")
        self.assertEqual(p.text(), "name agent\nread /etc /home\nwrite /tmp\nexec /bin\nconnect tcp *.example.com:443 10.0.0.0/8:*\n"
                                   "connect 10.0.2.2\nlisten tcp 8080 9000-9010\nlisten udp 53\ndns 10.0.2.3\n")

    def test_injection(self):
        p = ferrox.Policy()
        for bad in ("/tmp\nwrite /", "/tmp /etc", "/tmp#x", "/tmp\r", "/a\u2028b", "/a\u00a0b", "/a\x00", "/a\x85write", "", "tmp", "/a/../b", "*", None, 5, b"/x"):
            for add in (p.read, p.write, p.exec):
                with self.assertRaises((ValueError, TypeError), msg=repr(bad)):
                    add(bad)
        for bad in ("a b", "x\nwrite /", "#", "", None):
            with self.assertRaises((ValueError, TypeError)):
                p.connect(bad)
            with self.assertRaises((ValueError, TypeError)):
                p.dns(bad)
            if bad is not None:
                with self.assertRaises(ValueError):
                    ferrox.Policy(bad)
        for f in (p.read, p.connect, p.listen, p.dns):
            with self.assertRaises(ValueError):
                f()
        with self.assertRaises(ValueError):
            p.connect("a:1", proto="tcp\nwrite /")
        self.assertEqual(p.text(), "")


class Pieces(unittest.TestCase):
    def test_exec_frame(self):
        f = proto.pack_exec(["ls", "-l", ""], {"A": "b=c"}, "/tmp", 1000, ["agent"], ["read /\n"], 1.5, 3)
        kind, _, _, n = proto.FRAME.unpack_from(f)
        self.assertEqual((kind, n), (0x10, len(f) - 8))
        at, tags = 8, []
        while at < len(f):
            tag, zero, size = struct.unpack_from("<HHI", f, at)
            tags.append((tag, f[at + 8:at + 8 + size]))
            self.assertEqual(zero, 0)
            at += 8 + size
        self.assertEqual(tags, [(1, b"ls"), (1, b"-l"), (1, b""), (2, b"A=b=c"), (3, b"/tmp"), (4, b"1000"), (5, b"agent"), (6, b"read /\n"),
                                (7, struct.pack("<Q", 1500)), (8, struct.pack("<I", 3))])
        self.assertIn(struct.pack("<HHI", 1, 0, 7) + b"ls | wc", proto.pack_exec("ls | wc"))

    def test_exec_rejects(self):
        for kw in ({"argv": []}, {"argv": [""]}, {"argv": ["a\0b"]}, {"argv": ["a"], "env": {"A=B": "c"}}, {"argv": ["a"], "env": {"": "c"}},
                   {"argv": ["a"], "env": {"A": "x\0"}}, {"argv": ["a"], "cwd": "tmp"}, {"argv": ["a"], "policy_names": ["../x"]},
                   {"argv": ["a"], "policy_names": [""]}, {"argv": ["a"], "policy_names": ["x"] * 9}, {"argv": ["a"], "timeout": 0},
                   {"argv": ["a"], "timeout": -1}, {"argv": ["a"], "timeout": float("nan")}, {"argv": ["a" * 300000]}):
            with self.assertRaises(ValueError, msg=str(kw)[:80]):
                proto.pack_exec(**kw)
        with self.assertRaises(TypeError):
            proto.pack_exec([1])

    def test_frames(self):
        r = proto.FrameReader()
        data = proto.frame(3, b"abc") + proto.frame(4) + proto.frame(3, b"x" * 65536)
        got = []
        for i in range(0, len(data), 7):
            got += r.feed(data[i:i + 7])
        self.assertEqual([(k, len(b)) for k, b in got], [(3, 3), (4, 0), (3, 65536)])
        for bad in (struct.pack("<BBHI", 3, 0, 0, 65537), struct.pack("<BBHI", 0x10, 0, 0, 0), struct.pack("<BBHI", 3, 1, 0, 0), struct.pack("<BBHI", 3, 0, 1, 0)):
            with self.assertRaises(ferrox.ProtocolError):
                proto.FrameReader().feed(bad)

    def test_lines(self):
        r = proto.LineReader()
        got = r.feed(b'{"a":1}\n{"b"') + r.feed(b':2}\nnot json\n[1]\n\n{"c":NaN}\n' + b"z" * 70000) + r.feed(b"z" * 200000) + r.feed(b'z\n{"d":"\xff"}\n')
        self.assertEqual([d.get("ev") or d for _, d in got], [{"a": 1}, {"b": 2}, "bad-line", "bad-line", "bad-line", "bad-line", {"d": "\ufffd"}])
        self.assertLess(len(r.buf), 10)

    def test_clean(self):
        self.assertEqual(proto.clean("a\x1b[31m\x07\x9b\x7f\u202e가\tb\r\nc\rd\n"), "a\\x1b[31m\\x07\\x9b\\x7f\\u202e가\tb\nc\\x0dd\n")
        s = proto.dump_json({"k": "\x1b\x9b\u202e가\ud800"})
        self.assertEqual(s, '{"k": "\\u001b\\u009b\\u202e가\\ud800"}')
        self.assertEqual(json.loads(s), {"k": "\x1b\x9b\u202e가\ud800"})
        s.encode()

    def test_memory(self):
        self.assertEqual([qemu.parse_memory(v) for v in ("256M", "1G", 64, "512", "2GiB", "100MB")], [256, 1024, 64, 512, 2048, 100])
        for bad in ("", "x", "10", "-5M", "256M,share=off", 0, None, True, "9999999G"):
            with self.assertRaises(ferrox.FerroxError, msg=repr(bad)):
                qemu.parse_memory(bad)

    CONF = {"backend": "qemu", "kernel": "/k", "initrd": "/i", "memory": 256, "cpus": 2, "network": False, "accel": "tcg", "cmdline": "", "machine": "microvm",
            "cid": 3, "root_disk": None, "data_disk": None, "root_readonly": False, "extra_args": [], "qemu": "/usr/bin/qemu", "firecracker": "/usr/bin/fc"}

    def test_qemu_command(self):
        c = " ".join(qemu.command(self.CONF, 9))
        for want in ("-M microvm,", "share=on -machine memory-backend=mem", "socket,id=vs,fd=9 -device vhost-user-vsock-device,chardev=vs", "-nodefaults", "-no-reboot", "-sandbox on,"):
            self.assertIn(want, c)
        self.assertNotIn("netdev", c)
        self.assertNotIn("-append", c)
        c = qemu.command(dict(self.CONF, root_disk="/a,readonly=off", root_readonly=True, data_disk="/d", initrd=None, network=True, cmdline="quiet", machine="pc"), 9)
        self.assertIn("id=root,file=/a,,readonly=off,format=raw,if=none,readonly=on", c)
        self.assertEqual(c[c.index("-append") + 1], "root=/dev/vda ro quiet")
        self.assertLess(c.index("virtio-blk-pci,drive=root"), c.index("virtio-blk-pci,drive=data"))
        self.assertIn("virtio-net-pci,netdev=net0", c)
        self.assertNotIn("-initrd", c)

    def test_firecracker(self):
        conf = dict(self.CONF, backend="firecracker", root_disk="/r.img", root_readonly=True, cmdline="quiet")
        c = firecracker.config(conf)
        self.assertEqual(c["vsock"], {"guest_cid": 3, "uds_path": "v.sock"})
        self.assertEqual(c["machine-config"], {"vcpu_count": 2, "mem_size_mib": 256, "smt": False})
        self.assertEqual((c["boot-source"]["kernel_image_path"], c["boot-source"]["initrd_path"]), ("/k", "/i"))
        self.assertTrue(c["boot-source"]["boot_args"].endswith(" quiet"))
        self.assertEqual(c["drives"], [{"drive_id": "root", "path_on_host": "/r.img", "is_root_device": True, "is_read_only": True}])
        self.assertEqual(firecracker.command(conf), ["/usr/bin/fc", "--no-api", "--config-file", "fc.json"])
        for bad in ({"network": True}, {"machine": "pc"}, {"extra_args": ["x"]}):
            with self.assertRaises(ferrox.FerroxError):
                firecracker.config(dict(conf, **bad))

    def test_names(self):
        for bad in ("../x", "a/b", "", ".", "..", ".x", "-x", "a b", "a\n", "x" * 60, None, "é"):
            with self.assertRaises(ferrox.FerroxError, msg=repr(bad)):
                state.check_name(bad)
        self.assertEqual(state.check_name("Box-1.a_b"), "Box-1.a_b")


class WithDirs(unittest.TestCase):
    """상태 폴더와 이미지를 임시 폴더로 돌려놔요."""

    def setUp(self):
        self.dir = tempfile.mkdtemp(prefix="fxs-")
        self.env = {k: os.environ.get(k) for k in ("XDG_RUNTIME_DIR", "FERROX_KERNEL", "FERROX_INITRD", "FERROX_QEMU", "PYTHONPATH")}
        for n in ("kernel", "initrd"):
            with open(os.path.join(self.dir, n), "w") as f:
                f.write(n)
        os.environ.update(XDG_RUNTIME_DIR=self.dir, FERROX_KERNEL=self.dir + "/kernel", FERROX_INITRD=self.dir + "/initrd",
                          FERROX_QEMU=os.path.join(HERE, "fakeguest.py"), PYTHONPATH=SDK)

    def tearDown(self):
        base = os.path.join(self.dir, "ferrox")
        left = os.listdir(base) if os.path.isdir(base) else []
        for k, v in self.env.items():
            os.environ.pop(k, None) if v is None else os.environ.__setitem__(k, v)
        shutil.rmtree(self.dir)
        self.assertEqual(left, [], "state was left behind")


class Commands(WithDirs):
    """run과 친구들: 하이브리드 소켓에서 바로 답하는 가짜 게스트로"""

    def setUp(self):
        super().setUp()
        self.g = fakeguest.UdsGuest(self.dir + "/g.sock")
        self.vm = ferrox.VM.connect(self.dir + "/g.sock")

    def tearDown(self):
        self.g.close()
        super().tearDown()

    def test_basic(self):
        self.vm.wait_ready(5)
        r = self.vm.run(["sh", "-c", "echo out; echo err >&2; exit 3"])
        self.assertEqual((r.exit_code, r.stdout, r.stderr, r.ok, r.text, r.signal, r.timed_out), (3, b"out\n", b"err\n", False, "out\n", None, False))
        self.assertEqual([d["ev"] for d in r.audit], ["exec", "exit"])
        self.assertEqual({d["job"] for d in r.audit}, {r.job})
        self.assertTrue(self.vm.run("true && echo $HOME", env={"HOME": "/x y"}).text == "/x y\n")
        self.assertEqual(self.vm.run(["pwd"], cwd="/tmp").text, "/tmp\n")
        self.assertEqual(self.vm.run(["sh", "-c", "kill -TERM $$"]).signal, 15)

    def test_request(self):
        """부른 인자가 그대로 약속의 TLV로 가요."""
        with open(self.dir + "/p.policy", "w") as f:
            f.write("read /etc\n")
        import pathlib
        self.vm.run(["true"], user="user", policy=[ferrox.Policy("x"), "exec /bin", pathlib.Path(self.dir + "/p.policy")], policy_name="agent", timeout=9)
        q = self.g.kernel.last
        self.assertEqual((q[4], q[5], q[6], q[7]), ([b"user"], [b"agent"], [b"name x\n", b"exec /bin", b"read /etc\n"], [struct.pack("<Q", 9000)]))
        with self.assertRaises(FileNotFoundError):      # 없는 정책 파일은 조용히 넘어가지 않아요
            self.vm.run(["true"], policy="agent.policy")
        with self.assertRaises(TypeError):
            self.vm.run(["true"], policy=5)

    def test_errors(self):
        with self.assertRaises(ferrox.CommandError) as c:
            self.vm.run(["no-such-program-53"])
        self.assertEqual((c.exception.kind, c.exception.errno), ("not-found", 2))
        with self.assertRaises(ferrox.CommandError) as c:
            self.vm.run(["true"], policy="bad policy")
        self.assertEqual(c.exception.kind, "policy")

    def test_stdin(self):
        data = os.urandom(5 << 20)
        self.assertEqual(self.vm.run(["cat"], stdin=data).stdout, data)
        with open(self.dir + "/in", "wb") as f:
            f.write(data)
        with open(self.dir + "/in", "rb") as f:
            self.assertEqual(self.vm.run(["cat"], stdin=f).stdout, data)
        with open(self.dir + "/in", "rb", 0) as f:
            self.assertEqual(self.vm.run(["cat"], stdin=f).stdout, data)
        self.assertEqual(self.vm.run(["cat"], stdin=io.BytesIO(data)).stdout, data)
        self.assertEqual(self.vm.run(["cat"], stdin="한글").text, "한글")
        self.assertEqual(self.vm.run(["cat"], stdin=b"").stdout, b"")
        self.assertEqual(self.vm.run(["cat"]).stdout, b"")
        r = self.vm.run(["head", "-c", "3"], stdin=data)        # 다 읽지 않는 명령
        self.assertEqual((r.stdout, r.exit_code), (data[:3], 0))
        for wrap in (lambda fd: fd, lambda fd: os.fdopen(fd, "rb"), lambda fd: os.fdopen(fd, "r")):
            a, b = os.pipe()
            t = threading.Timer(0.1, lambda b=b: (os.write(b, b"late"), os.close(b)))
            t.start()
            f = wrap(a)
            self.assertEqual(self.vm.run(["cat"], stdin=f).stdout, b"late")
            os.close(a) if f is a else f.close()
        p = subprocess.Popen(["sleep", "30"], stdout=subprocess.PIPE)       # 아무것도 주지 않는 stdin이 있어도 끝난 명령은 끝나요
        self.assertEqual(self.vm.run(["echo", "x"], stdin=p.stdout).stdout, b"x\n")
        p.kill()
        p.communicate()

    def test_limits(self):
        r = self.vm.run(["sh", "-c", "head -c 3000000 /dev/zero; echo tail >&2; exit 5"], max_output=1000)
        self.assertEqual((len(r.stdout), r.truncated, r.exit_code), (1000, True, 5))
        n = [0]
        r = self.vm.run(["head", "-c", "3000000", "/dev/zero"], max_output=0, on_stdout=lambda d: n.__setitem__(0, n[0] + len(d)))
        self.assertEqual((n[0], r.stdout), (3000000, b""))
        r = self.vm.run(["sleep", "10"], timeout=0.1)
        self.assertTrue(r.timed_out)
        self.assertLess(r.duration, 3)

    def test_popen(self):
        with self.vm.popen(["cat"], stdin=ferrox.PIPE) as p:
            p.write(b"one")
            it = iter(p)
            self.assertEqual(next(it), ("stdout", b"one"))
            p.write(b"two")
            self.assertEqual(next(it), ("stdout", b"two"))
            p.close_stdin()
            self.assertEqual(list(it), [])
            self.assertEqual(p.wait().exit_code, 0)
        with self.vm.popen(["sleep", "20"]) as p:
            p.signal(15)
            self.assertEqual(p.wait().signal, 15)
        with self.vm.popen(["sleep", "20"]) as p:       # 버리면 게스트가 작업을 죽여요
            pid = p.pid
        wait_for(lambda: not alive(pid), "job was not killed")

    def test_files(self):
        path = self.dir + "/we ird'$(echo pwned)\"`id`\nname; echo pwned"
        self.vm.write_file(path, b"\x00\xff data", mode=0o640)
        self.assertEqual(self.vm.read_file(path), b"\x00\xff data")
        self.assertEqual(stat.S_IMODE(os.stat(path).st_mode), 0o640)
        self.assertEqual(len([n for n in os.listdir(self.dir) if "ird" in n]), 1)
        with self.assertRaises(ferrox.FerroxError):
            self.vm.read_file("/no/such")
        with self.assertRaises(ferrox.FerroxError):
            self.vm.write_file("/no/such/dir", b"")
        with self.assertRaises(ferrox.FerroxError):
            self.vm.read_file(path, max_size=3)
        with self.assertRaises(ValueError):
            self.vm.read_file("-rf")

    def test_audit(self):
        self.vm.run(["true"])
        r = self.vm.run(["true"])
        self.assertEqual([d["seq"] for d in self.vm.audit()], list(range(5)))
        self.assertEqual([d["seq"] for d in self.vm.audit(since=3)], [3, 4])
        self.assertEqual({d["job"] for d in self.vm.audit(job=r.job)}, {r.job})
        got = []
        t = threading.Timer(0.1, lambda: self.g.kernel.log("later"))
        t.start()
        for d in self.vm.audit(follow=True, since=4):
            got.append(d["ev"])
            if d["ev"] == "later":
                break
        self.assertEqual(got, ["exit", "later"])
        for i in range(500):
            self.g.kernel.log("x", i=i)
        first = next(self.vm.audit())
        self.assertEqual((first["ev"], first["from"]), ("lost", 0))

    def test_audit_busy(self):
        """기록 읽기 자리(4개)가 차 있으면 날 때까지 기다려요."""
        socks = [proto.connect_uds(self.vm.uds, 1001) for _ in range(4)]
        for s in socks:
            s.sendall(proto.audit_request(0, 0, True))
        wait_for(lambda: self.g.kernel.readers == 4, "readers")
        t = threading.Timer(0.2, lambda: [s.close() for s in socks])
        t.start()
        t0 = time.monotonic()
        self.assertEqual(len(self.vm.run(["true"]).audit), 2)
        self.assertGreater(time.monotonic() - t0, 0.15)
        t.join()

    def test_hostile_guest(self):
        for name in ("x-huge-frame", "x-bad-type", "x-bad-json", "x-deep-json", "x-bad-exit", "x-output-first"):
            with self.assertRaises(ferrox.ProtocolError, msg=name):
                self.vm.run([name])
        with self.assertRaises(ferrox.VMError):
            self.vm.run(["x-hangup"])
        old, ferrox.vm.GRACE = ferrox.vm.GRACE, 0.1
        try:
            with self.assertRaises(ferrox.VMError):
                self.vm.run(["x-silent"], timeout=0.1)
            with self.assertRaises(ferrox.VMError):      # 끝없이 보내는 게스트에게도 붙잡혀 있지 않아요
                self.vm.run(["x-endless"], timeout=0.1, max_output=1000)
        finally:
            ferrox.vm.GRACE = old
        self.vm.run(["x-raw-log", '{"ev":"\x1b[2J","seq":"x"}'], audit=False)
        self.vm.run(["x-raw-log", "\x1b[2J garbage"], audit=False)
        self.assertEqual([d["ev"] for d in self.vm.audit()][-2:], ["bad-line", "bad-line"])     # 제어 글자가 그대로 든 JSON도 깨진 줄이에요

    def test_endless_log(self):
        """깨진 줄이나 빈 줄만 끝없이 와도 명령의 기록 모으기는 멈춰요."""
        r = ferrox.Result()
        r.job, r.audit_from, r.audit_to = 1, 0, 10
        for line in ((None, {"ev": "bad-line", "src": "host", "raw": ""}), (b"{}", {})):
            def forever(*_a, line=line):
                for _ in range(ferrox.vm.MAX_AUDIT // 100 + 2):
                    yield line
                raise AssertionError("still reading")
            self.vm._audit_raw = forever
            self.assertEqual(self.vm._job_audit(r)[-1]["ev"], "cut")

    def test_json(self):
        r = self.vm.run(["printf", "\\377\\033[31m"])
        s = r.to_json()
        self.assertNotIn("\x1b", s)
        d = json.loads(s)
        self.assertEqual((d["stdout"], d["stdout_base64"], d["stderr"]), ("\ufffd\x1b[31m", "/xtbMzFt", ""))
        self.assertNotIn("stderr_base64", d)

    def test_not_there(self):
        with self.assertRaises(ferrox.FerroxError):
            ferrox.VM.connect(self.dir + "/none.sock").run(["true"])
        with self.assertRaises(ferrox.FerroxError):
            ferrox.VM.connect()
        with self.assertRaises(ferrox.VMError):
            ferrox.VM.connect(self.dir + "/none.sock").wait_ready(0.1)


class Supervised(WithDirs):
    """VM.start: supervisor와 백엔드까지. QEMU 대신 fakeguest.py가 고리로 이야기해요."""

    def test_start_stop(self):
        with ferrox.VM.start() as vm:
            r = vm.run(["echo", "hi"])
            self.assertEqual((r.text, len(r.audit)), ("hi\n", 2))
            data = os.urandom(2 << 20)
            self.assertEqual(vm.run(["cat"], stdin=data).stdout, data)
            d, pids = vm.dir, (vm.pid, vm.vm_pid)
            self.assertEqual(stat.S_IMODE(os.stat(d).st_mode), 0o700)
            for f in os.listdir(d):
                self.assertEqual(stat.S_IMODE(os.stat(os.path.join(d, f)).st_mode) & 0o77, 0, f)
            self.assertIn("fake boot", vm.console_tail())
        self.assertFalse(os.path.exists(d))
        self.assertFalse(any(alive(p) for p in pids))
        with self.assertRaises(ferrox.FerroxError):
            vm.run(["true"])
        vm.stop()

    def test_audit_log(self):
        log = self.dir + "/kept.jsonl"
        with ferrox.VM.start(audit_log=log) as vm:
            r = vm.run(["x-log", "1500"])           # 게스트 버퍼(400줄)보다 훨씬 많아요
            self.assertEqual(len(r.audit), 1500)    # 밀려난 줄은 supervisor가 적어 둔 파일에서 채워요
            self.assertEqual([d["seq"] for d in r.audit], list(range(1, r.audit_to)))
            vm.run(["true"])
        with open(log) as f:
            lines = [json.loads(x) for x in f]
        self.assertEqual([d["seq"] for d in lines[:-1]], list(range(len(lines) - 1)))
        self.assertEqual({k: lines[-1][k] for k in ("ev", "src", "complete", "lost", "gaps")}, {"ev": "end", "src": "host", "complete": True, "lost": 0, "gaps": 0})
        self.assertEqual(lines[-1]["next"], len(lines) - 1)
        with self.assertRaises(ferrox.VMError):     # 있는 파일은 덮어쓰지 않아요
            ferrox.VM.start(audit_log=log)

    def test_audit_log_when_busy(self):
        """끌 때 기록 읽기 자리가 차 있어도(4개) 자리가 나면 마저 받아요."""
        log = self.dir + "/busy.jsonl"
        with ferrox.VM.start(audit_log=log) as vm:
            socks = [proto.connect_uds(vm.uds, 1001) for _ in range(3)]
            for s in socks:
                s.sendall(proto.audit_request(0, 0, True))
                s.recv(10)
            vm.run(["true"], audit=False)
        with open(log) as f:
            lines = [json.loads(x) for x in f]
        self.assertEqual((lines[-1]["ev"], lines[-1]["complete"], lines[-1]["next"]), ("end", True, 3), lines)
        for s in socks:
            s.close()

    def test_disk_full(self):
        """기록을 적을 디스크가 차면 VM을 꺼요."""
        with ferrox.VM.start() as vm:
            import resource
            resource.prlimit(vm.pid, resource.RLIMIT_FSIZE, (3000, 3000))
            with self.assertRaises(ferrox.VMError):
                for _ in range(100):
                    vm.run(["true"], audit=False)
            self.assertIn("cannot write the audit log", str(vm._dead("")))

    def test_audit_limit(self):
        with ferrox.VM.start(audit_limit=20000) as vm:
            with self.assertRaises(ferrox.VMError) as c:
                vm.run(["x-log", "5000"])
                vm.run(["true"])
            wait_for(lambda: vm._exit or vm._events() or vm._exit, "vm did not stop")
            self.assertIn("audit log reached", vm._exit)
            with open(vm.audit_path) as f:
                self.assertIn("log-full", f.read())
            self.assertTrue(c.exception)

    def test_seek_log(self):
        path = self.dir + "/big.jsonl"
        with open(path, "w") as f:
            for i in range(40000):
                f.write(json.dumps({"seq": i, "pad": "x" * (i % 97)}) + "\n")
                if i % 1000 == 0:
                    f.write('{"ev":"gap","src":"host"}\n')
        for since in (0, 1, 999, 20000, 39999, 50000):
            got = [d["seq"] for _, d in ferrox.vm.read_log(path, since) if d.get("seq") is not None]
            self.assertEqual(got[-1], 39999)
            self.assertLessEqual(got[0], since)
            self.assertEqual(got, list(range(got[0], 40000)))
            if since >= 20000:
                self.assertGreater(got[0], min(since, 39999) - 12000)

    def test_console_limit(self):
        old = supervisor.CONSOLE_MAX
        log = supervisor.ConsoleLog(self.dir + "/c", 1000)
        for _ in range(100):
            log.write(b"x" * 100)
        self.assertLessEqual(os.path.getsize(self.dir + "/c") + os.path.getsize(self.dir + "/c.1"), 2000)
        log.f.close()
        self.assertEqual(old, 8 << 20)

    def test_poweroff(self):
        with ferrox.VM.start() as vm:
            with self.assertRaises(ferrox.VMError) as c:
                vm.run(["x-poweroff"])
            self.assertIn("powered off", str(c.exception))
            self.assertIn("Power off \\x1b]0;evil\\x07 now.", c.exception.console)      # 제어 글자는 그대로 나오지 않아요
            with self.assertRaises(ferrox.VMError):
                vm.run(["true"])

    def test_crash_at_start(self):
        with self.assertRaises(ferrox.VMError) as c:
            ferrox.VM.start(cmdline="crash")
        self.assertIn("something is wrong", str(c.exception))
        os.environ["FERROX_QEMU"] = self.dir + "/none"
        with self.assertRaises(ferrox.FerroxError):
            ferrox.VM.start()
        os.environ["FERROX_QEMU"] = self.dir + "/kernel"        # 실행할 수 없는 파일
        with self.assertRaises(ferrox.FerroxError):
            ferrox.VM.start()

    def test_not_ready(self):
        t = time.monotonic()
        with self.assertRaises(ferrox.VMError):
            ferrox.VM.start(cmdline="silent", boot_timeout=0.5)
        self.assertLess(time.monotonic() - t, 5)

    def test_bad_arguments(self):
        for kw in ({"image": "big"}, {"memory": "1"}, {"cpus": 0}, {"backend": "xen"}, {"cmdline": "a\nb"}, {"accel": "x"}, {"machine": "q35"},
                   {"root_disk": "/none"}, {"kernel": "/none"}, {"name": "../x"}, {"name": "run-1"}, {"backend": "firecracker"}):
            with self.assertRaises(ferrox.FerroxError, msg=str(kw)):
                ferrox.VM.start(**kw)

    def test_owner_killed(self):
        """부른 프로그램이 kill -9로 죽어도 VM과 파일이 남지 않아요."""
        code = "import ferrox, time\nvm = ferrox.VM.start()\nprint(vm.pid, vm.vm_pid, vm.dir, flush=True)\ntime.sleep(100)"
        p = subprocess.Popen([sys.executable, "-c", code], stdout=subprocess.PIPE, text=True)
        a, b, d = p.stdout.readline().split()
        p.kill()
        p.wait()
        p.stdout.close()
        wait_for(lambda: not (alive(int(a)) or alive(int(b)) or os.path.exists(d)), "VM outlived its owner")

    def test_supervisor_killed(self):
        vm = ferrox.VM.start()
        os.kill(vm.pid, signal.SIGKILL)
        wait_for(lambda: not alive(vm.vm_pid), "QEMU outlived the supervisor")
        with self.assertRaises(ferrox.VMError):
            vm.run(["true"])
        vm.stop()
        self.assertFalse(os.path.exists(vm.dir))

    def test_create_is_never_seen_dead(self):
        """새 폴더에 lock이 보이면 이미 잠겨 있어요. 안 그러면 같은 때 도는 다른 프로그램의 sweep()이 지워요."""
        real, seen = state.fcntl.flock, []

        def flock(fd, how):
            if how & state.fcntl.LOCK_EX:       # 만드는 쪽이 막 잠그려는 순간에 다른 프로그램이 봐요
                state.fcntl.flock = real
                seen.extend(state.running(os.path.join(state.base_dir(), n)) for n in state.names())
                state.sweep()
            return real(fd, how)

        state.fcntl.flock = flock
        try:
            d, fd = state.create()
        finally:
            state.fcntl.flock = real
        self.assertEqual(seen, [None])
        self.assertIs(state.running(d), True)
        self.assertEqual(os.listdir(d), ["lock"])
        os.close(fd)
        state.sweep()
        self.assertFalse(os.path.exists(d))

    def test_sweep(self):
        base = state.base_dir()
        stale = os.path.join(base, "run-1-abc")
        os.mkdir(stale)
        open(stale + "/lock", "w").close()
        fresh = os.path.join(base, "run-2-abc")         # 누가 막 만드는 중인 폴더는 두어요
        os.mkdir(fresh)
        with ferrox.VM.start():
            self.assertFalse(os.path.exists(stale))
            self.assertTrue(os.path.exists(fresh))
        os.rmdir(fresh)

    def test_long_state_path(self):
        os.environ["XDG_RUNTIME_DIR"] = self.dir + "/" + "d" * 120
        os.mkdir(os.environ["XDG_RUNTIME_DIR"])
        with ferrox.VM.start() as vm:
            self.assertGreater(len(vm.uds), 107)
            self.assertEqual(vm.run(["echo", "long"]).text, "long\n")

    def test_foreign_state_dir(self):
        os.symlink("/tmp", self.dir + "/ferrox")
        with self.assertRaises(ferrox.FerroxError):
            ferrox.VM.start()
        os.unlink(self.dir + "/ferrox")

    def test_supervisor_hangs(self):
        """supervisor가 멈춰도 부른 쪽은 멈추지 않아요(예외로 알려 주고, stop()은 끝까지 치워요)."""
        vm = ferrox.VM.start()
        os.kill(vm.pid, signal.SIGSTOP)
        t0 = time.monotonic()
        with self.assertRaises(ferrox.VMError):
            vm._events(until="nothing", timeout=0.1)
        self.assertLess(time.monotonic() - t0, 3)
        os.kill(vm.pid, signal.SIGCONT)
        vm.stop()

    def test_few_fds(self):
        """파일 번호가 모자라도 supervisor는 죽지 않아요. 여유가 생기면 다시 받아요."""
        with ferrox.VM.start() as vm:
            import resource
            old = resource.prlimit(vm.pid, resource.RLIMIT_NOFILE)
            n = max(map(int, os.listdir("/proc/%d/fd" % vm.pid))) + 4
            resource.prlimit(vm.pid, resource.RLIMIT_NOFILE, (n, old[1]))
            socks = []
            for _ in range(20):
                s = socket.socket(socket.AF_UNIX)
                s.connect(vm.uds)
                socks.append(s)
            time.sleep(0.2)
            self.assertTrue(alive(vm.pid))
            for s in socks:
                s.close()
            resource.prlimit(vm.pid, resource.RLIMIT_NOFILE, old)
            wait_for(lambda: self.echo_ok(vm), "supervisor did not recover")

    @staticmethod
    def echo_ok(vm):
        try:
            return vm.run(["echo", "ok"]).text == "ok\n"
        except ferrox.VMError:
            return False

    def test_parallel(self):
        with ferrox.VM.start() as vm:
            out = {}

            def one(i):
                out[i] = vm.run(["sh", "-c", "sleep 0.1; echo %d" % i])

            ts = [threading.Thread(target=one, args=(i,)) for i in range(16)]
            for t in ts:
                t.start()
            for t in ts:
                t.join()
            for i in range(16):
                self.assertEqual(out[i].text, "%d\n" % i)
                self.assertEqual({d["job"] for d in out[i].audit}, {out[i].job})


class Cli(WithDirs):
    def ferrox(self, *args, stdin=b"", code=0):
        r = subprocess.run(TOOL + list(args), input=stdin, stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=self.dir, timeout=30)
        self.assertEqual(r.returncode, code, r)
        return r

    def read(self, name):
        with open(os.path.join(self.dir, name)) as f:
            return f.read()

    def test_run(self):
        r = self.ferrox("run", "--", "sh", "-c", "echo hi; echo e >&2; exit 7", code=7)
        self.assertEqual((r.stdout, r.stderr), (b"hi\n", b"e\n"))
        self.assertEqual(self.ferrox("run", "-i", "-e", "A=1 2", "-s", "--", "cat; echo $A", stdin=b"in\n").stdout, b"in\n1 2\n")
        self.ferrox("run", "-s", "--", "kill -9 $$", code=137)
        self.ferrox("run", "-t", "0.1", "--", "sleep", "9", code=124)
        self.ferrox("run", "--", "none-53", code=127)
        self.ferrox("run", code=125)
        self.ferrox("run", "--memory", "1", "--", "true", code=125)
        self.ferrox("run", "--bad-option", code=2)

    def test_json(self):
        d = json.loads(self.ferrox("run", "--json", "--", "sh", "-c", "printf 'x\\033'; exit 2", code=2).stdout)
        self.assertEqual((d["exit_code"], d["stdout"], len(d["audit"])), (2, "x\x1b", 2))
        d = json.loads(self.ferrox("run", "--json", "--no-audit", "--max-output", "10", "--", "head", "-c", "100", "/dev/zero").stdout)
        self.assertEqual((d["audit"], len(d["stdout"]), d["truncated"]), ([], 10, True))
        r = self.ferrox("run", "--json", "--", "x-error", code=125)
        self.assertNotIn(b"\x1b", r.stdout)
        self.assertEqual(json.loads(r.stdout)["error"]["kind"], "no-such-user")
        r = self.ferrox("run", "--", "x-error", code=125)
        self.assertNotIn(b"\x1b", r.stderr)

    def test_life(self):
        self.ferrox("up", "box")
        try:
            self.assertIn(b"already running", self.ferrox("up", "box", code=125).stderr)
            self.assertEqual(self.ferrox("exec", "box", "--", "echo", "--", "-x").stdout, b"-- -x\n")
            r = self.ferrox("exec", "box", "--audit", "--", "true")
            self.assertEqual([json.loads(x)["ev"] for x in r.stderr.splitlines()], ["exec", "exit"])
            rows = json.loads(self.ferrox("ps", "--json").stdout)
            self.assertEqual([(v["name"], v["state"], v["network"]) for v in rows], [("box", "running", False)])
            self.assertIn(b"running", self.ferrox("ps").stdout)
            self.ferrox("exec", "box", "--", "x-raw-log", "\x1b[2Jbad")
            self.ferrox("exec", "box", "--", "x-raw-log", '{"ev":"\u202e\u009b"}')
            out = self.ferrox("audit", "box").stdout
            self.assertNotIn(b"\x1b", out)
            self.assertNotIn("\u202e".encode(), out)
            self.assertEqual([json.loads(x)["ev"] for x in out.splitlines()][-2:], ["bad-line", "\u202e\u009b"])
            self.assertEqual(len(self.ferrox("audit", "box", "--job", "1").stdout.splitlines()) > 0, True)
            p = subprocess.Popen(TOOL + ["audit", "box", "-f"], stdout=subprocess.PIPE)
            self.assertIn(b"boot", p.stdout.readline())
            p.terminate()
            p.communicate()
            # put, get
            with open(self.dir + "/f", "wb") as f:
                f.write(os.urandom(300000))
            os.chmod(self.dir + "/f", 0o751)
            os.mkdir(self.dir + "/guest")
            self.ferrox("put", "box", "f", self.dir + "/guest/")
            self.assertEqual(stat.S_IMODE(os.stat(self.dir + "/guest/f").st_mode), 0o751)
            os.mkdir(self.dir + "/out")
            self.ferrox("get", "box", self.dir + "/guest/f", "out")
            with open(self.dir + "/f", "rb") as a, open(self.dir + "/out/f", "rb") as b:
                self.assertEqual(a.read(), b.read())
            self.assertEqual(len(self.ferrox("get", "box", self.dir + "/f", "-").stdout), 300000)
            self.ferrox("put", "box", "-", self.dir + "/guest/s", stdin=b"typed")
            self.assertEqual(self.read("guest/s"), "typed")
            # 받는 자리에 링크가 있어도 링크 너머에 쓰지 않아요
            with open(self.dir + "/victim", "w") as f:
                f.write("safe")
            os.symlink(self.dir + "/victim", self.dir + "/out/s")
            self.ferrox("get", "box", self.dir + "/guest/s", "out/s")
            self.assertEqual(self.read("victim"), "safe")
            self.assertFalse(os.path.islink(self.dir + "/out/s"))
            for bad in ("/", "/tmp/..", "/tmp/."):
                self.ferrox("get", "box", bad, "out", code=125)
            self.ferrox("get", "box", "relative", "out", code=125)
            self.ferrox("get", "box", "/none", "out", code=125)
            self.ferrox("get", "box", self.dir + "/f", "out/big", "--max-size", "1000", code=125)
            self.assertIn(b"out is a directory; pack it: tar", self.ferrox("put", "box", "out", "/tmp/", code=125).stderr)
            self.assertIn(b"use -P agent", self.ferrox("exec", "box", "-p", "agent", "--", "true", code=125).stderr)
            self.assertEqual(sorted(os.listdir(self.dir + "/out")), ["f", "s"])         # 실패한 것은 조각도 남지 않아요
            # 스스로 꺼진 VM은 down할 때까지 기록을 볼 수 있어요
            self.assertIn(b"powered off", self.ferrox("exec", "box", "--", "x-poweroff", code=125).stderr)
            wait_for(lambda: state.running(state.vm_dir("box")) is False, "supervisor did not end")
            self.assertEqual(json.loads(self.ferrox("ps", "--json").stdout)[0]["state"], "stopped")
            self.assertIn(b"boot", self.ferrox("audit", "box").stdout)
            self.assertNotIn(b"\x1b", self.ferrox("console", "box").stdout)
            self.ferrox("exec", "box", "--", "true", code=125)
            self.assertIn(b"down", self.ferrox("up", "box", code=125).stderr)
        finally:
            self.ferrox("down", "box")
        self.ferrox("down", "box", code=125)
        for name in ("../x", "/etc", "a/../b", ".."):
            for cmd in (["up", name], ["down", name], ["exec", name, "--", "ls"], ["audit", name], ["console", name], ["get", name, "/x", "."]):
                self.assertIn(b"bad VM name", self.ferrox(*cmd, code=125).stderr)

    def test_down_running(self):
        self.ferrox("up", "a1")
        v = state.info(state.vm_dir("a1"))
        self.ferrox("down", "a1")
        wait_for(lambda: not alive(v["pid"]) and not alive(v["vm_pid"]), "down left processes")

    def test_interrupt(self):
        p = subprocess.Popen(TOOL + ["run", "-s", "--", "echo go; sleep 50"], stdout=subprocess.PIPE)
        self.assertEqual(p.stdout.readline(), b"go\n")
        p.send_signal(signal.SIGINT)
        p.communicate(timeout=10)
        self.assertEqual(p.returncode, 130)

    def test_broken_pipe(self):
        self.ferrox("up", "bp")
        try:
            p = subprocess.Popen(TOOL + ["exec", "bp", "--", "head", "-c", "50000000", "/dev/zero"], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            p.stdout.read(10)
            p.stdout.close()
            err = p.stderr.read()
            self.assertEqual((p.wait(10), err), (141, b""))
            p.stderr.close()
        finally:
            self.ferrox("down", "bp")

    def test_help(self):
        out = io.StringIO()
        for cmd in ([], ["run"], ["up"], ["exec"], ["audit"], ["ps"], ["console"], ["put"], ["get"], ["down"]):
            with contextlib.redirect_stdout(out), self.assertRaises(SystemExit) as c:
                cli.main(cmd + ["--help"])
            self.assertEqual(c.exception.code, 0)
        self.assertIn("--policy-name", out.getvalue())


class Images(WithDirs):
    def test_find(self):
        self.assertEqual(images.find(), (self.dir + "/kernel", self.dir + "/initrd"))
        self.assertEqual(images.find(initrd=__file__), (self.dir + "/kernel", os.path.abspath(__file__)))
        os.environ["FERROX_KERNEL"] = "/none"
        with self.assertRaises(ferrox.FerroxError):
            images.find()

    def test_peer(self):
        """내 소켓만 써요: listen_private 소켓에는 같은 사용자만 붙어요(권한 0600)."""
        s = listen_private(self.dir + "/p/s")
        c = socket.socket(socket.AF_UNIX)
        c.connect(self.dir + "/p/s")
        a, _ = s.accept()
        from ferrox.vhost_vsock import peer_ok
        self.assertTrue(peer_ok(a))
        for x in (a, c, s):
            x.close()


if __name__ == "__main__":
    unittest.main()
