#!/usr/bin/env python3
"""(53단계) 시험용 가짜 Ferrox 게스트: control(1000)·audit(1001) 약속을 파이썬으로 흉내 내요. 명령은 호스트에서 진짜로 돌려요.

두 가지로 써요.
  UdsGuest(경로)        하이브리드 UNIX 소켓에서 바로 답해요(VM.connect 시험)
  이 파일을 실행하면     QEMU인 척해요(FERROX_QEMU=이 파일): vhost-user와 고리까지 거쳐서 답해요(VM.start 시험)
"""

import json
import os
import queue
import select
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time

FRAME = struct.Struct("<BBHI")


def recv_exact(s, n):
    out = b""
    while len(out) < n:
        d = s.recv(n - len(out))
        if not d:
            raise EOFError
        out += d
    return out


class FakeKernel:
    RING = 400              # 기록 버퍼에 남는 줄 수

    def __init__(self):
        self.lock = threading.Condition()
        self.lines = []             # (seq, job, bytes)
        self.seq = 0
        self.jobs = 0
        self.readers = 0
        self.last = None            # 마지막 EXEC 요청(시험이 봐요)
        self.log("boot", release="fake")

    def log(self, ev, job=0, **kw):
        with self.lock:
            d = {"seq": self.seq, "t": time.time(), "pid": 1, "ev": ev, **kw}
            if job:
                d["job"] = job
            self.lines.append((self.seq, job, json.dumps(d, ensure_ascii=False).encode() + b"\n"))
            del self.lines[:-self.RING]
            self.seq += 1
            self.lock.notify_all()

    def handle(self, port, s):
        try:
            if port == 1000:
                self.control(s)
            elif port == 1001:
                self.audit(s)
        except (EOFError, OSError):
            pass
        finally:
            s.close()

    # ---- 기록

    def audit(self, s):
        with self.lock:
            self.readers += 1
        try:
            if self.readers > 4:
                s.sendall(b'{"ev":"error","error":"busy","message":"too many audit readers (at most 4)"}\n')
                return s.shutdown(socket.SHUT_WR)
            self.stream(s)
        finally:
            with self.lock:
                self.readers -= 1

    def stream(self, s):
        magic, flags, at, job = struct.unpack("<4sIQQ", recv_exact(s, 24))
        assert magic == b"FXA1"
        end = self.seq
        while True:
            with self.lock:
                if flags & 1:
                    while at >= self.seq:
                        self.lock.wait(0.05)
                        r, _, _ = select.select([s], [], [], 0)
                        if r:
                            return
                elif at >= end:
                    return
                first = self.lines[0][0] if self.lines else self.seq
                out = b""
                if at < first:
                    out += b'{"ev":"lost","from":%d,"to":%d}\n' % (at, first)
                    at = first
                for seq, j, line in self.lines:
                    if seq >= at and (flags & 1 or seq < end):
                        if not job or j == job:
                            out += line
                        at = seq + 1
            s.sendall(out)

    # ---- 명령

    def send(self, s, kind, body):
        if isinstance(body, dict):
            body = json.dumps(body).encode()
        s.sendall(FRAME.pack(kind, 0, 0, len(body)) + body)

    def control(self, s):
        self.send(s, 1, {"ferrox": "control", "proto": 1, "release": "fake"})
        kind, _, _, n = FRAME.unpack(recv_exact(s, 8))
        body = recv_exact(s, n)
        req = {k: [] for k in range(1, 9)}
        at = 0
        while at < len(body):
            tag, _, size = struct.unpack_from("<HHI", body, at)
            if tag not in req or kind != 0x10:
                return self.send(s, 6, {"error": "bad-request", "errno": 22, "message": "unknown tag"})
            req[tag].append(body[at + 8:at + 8 + size])
            at += 8 + size
        self.last = req
        argv = req[1]
        special = getattr(self, "do_" + argv[0].decode("ascii", "replace").replace("-", "_").replace("/", "_"), None)
        if special:
            return special(s, argv)
        if any(b"bad" in t for t in req[6]):
            return self.send(s, 6, {"error": "policy", "errno": 22, "message": "line 1: unknown rule 'bad'"})
        env = {"PATH": "/usr/bin:/bin"}
        env.update(e.decode("utf-8", "surrogateescape").split("=", 1) for e in req[2])
        flags = struct.unpack("<I", req[8][0])[0] if req[8] else 0
        timeout = struct.unpack("<Q", req[7][0])[0] / 1000 if req[7] else None
        try:
            p = subprocess.Popen(argv, stdin=subprocess.PIPE if flags & 1 else subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                 env=env, cwd=req[3][0] if req[3] else "/", start_new_session=True)
        except FileNotFoundError:
            return self.send(s, 6, {"error": "not-found", "errno": 2, "message": "no such program"})
        with self.lock:
            self.jobs += 1
            job = self.jobs
            first = self.seq
        t0 = time.monotonic()
        self.log("exec", job, argv=[a.decode("utf-8", "replace") for a in argv])
        self.send(s, 2, {"job": job, "pid": p.pid, "audit_from": first})
        timed = False
        streams = {p.stdout: 3, p.stderr: 4}
        buf = b""
        eof = False
        todo = queue.Queue()

        def feeder():
            # stdin 쓰기는 막힐 수 있어서 따로 해요(cat처럼 읽으면서 쓰는 명령과 서로 기다리지 않게)
            try:
                while True:
                    d = todo.get()
                    if d is None:
                        break
                    p.stdin.write(d)
                    p.stdin.flush()
            except OSError:
                pass
            finally:
                try:
                    p.stdin.close()
                except OSError:
                    pass

        if p.stdin:
            threading.Thread(target=feeder, daemon=True).start()
        while streams:
            left = None if timeout is None else timeout - (time.monotonic() - t0)
            if left is not None and left <= 0 and not timed:
                timed = True
                os.killpg(p.pid, signal.SIGKILL)
            r, _, _ = select.select(list(streams) + ([] if eof else [s]), [], [], None if left is None or timed else left)
            for f in r:
                if f is s:
                    d = s.recv(65536)
                    if not d:                       # 호스트가 가 버렸어요
                        os.killpg(p.pid, signal.SIGKILL)
                        p.wait()
                        p.stdout.close()
                        p.stderr.close()
                        todo.put(None)
                        self.log("killed", job)
                        return
                    buf += d
                    while len(buf) >= 8:
                        kind, _, _, n = FRAME.unpack_from(buf)
                        if len(buf) < 8 + n:
                            break
                        body, buf = buf[8:8 + n], buf[8 + n:]
                        try:
                            if kind == 0x11:
                                todo.put(body)
                            elif kind == 0x12:
                                todo.put(None)
                            elif kind == 0x13:
                                os.killpg(p.pid, struct.unpack("<I", body)[0])
                        except ProcessLookupError:
                            pass
                else:
                    d = os.read(f.fileno(), 65536)
                    if d:
                        self.send(s, streams[f], d)
                    else:
                        del streams[f]
        code = p.wait()
        todo.put(None)
        p.stdout.close()
        p.stderr.close()
        self.log("exit", job, code=code)
        self.send(s, 5, {"job": job, "pid": p.pid, "code": None if code < 0 else code, "signal": -code if code < 0 else None, "timed_out": timed,
                         "duration_us": int((time.monotonic() - t0) * 1e6), "audit_to": self.seq})
        s.shutdown(socket.SHUT_WR)

    # ---- 일부러 이상하게 답하기

    def _started(self, s):
        self.send(s, 2, {"job": 1, "pid": 5, "audit_from": 0})

    def do_x_huge_frame(self, s, _a):
        self._started(s)
        s.sendall(FRAME.pack(3, 0, 0, 0xFFFFFFFF) + b"x" * 1000)
        s.recv(1)

    def do_x_bad_type(self, s, _a):
        s.sendall(FRAME.pack(99, 0, 0, 0))
        s.recv(1)

    def do_x_bad_json(self, s, _a):
        self.send(s, 2, b"\xff\xfe{{{")
        s.recv(1)

    def do_x_deep_json(self, s, _a):
        self.send(s, 2, b"[" * 60000)
        s.recv(1)

    def do_x_bad_exit(self, s, _a):
        self._started(s)
        self.send(s, 5, {"code": "0", "signal": [], "timed_out": 1})
        s.recv(1)

    def do_x_output_first(self, s, _a):
        self.send(s, 3, b"hi")
        s.recv(1)

    def do_x_hangup(self, s, _a):
        self._started(s)
        self.send(s, 3, b"partial")

    def do_x_silent(self, s, _a):
        self._started(s)
        s.recv(1)

    def do_x_endless(self, s, _a):
        """시간이 다 돼도 끝내지 않고 끝없이 보내요."""
        self._started(s)
        while True:
            self.send(s, 3, b"x" * 60000)

    def do_x_error(self, s, _a):
        self.send(s, 6, {"error": "no-such-user", "errno": 2, "message": "no user \x1b[31mred"})

    def do_x_log(self, s, a):
        """기록을 많이 남겨요(x-log 수)."""
        self._started(s)
        first = self.seq
        for i in range(int(a[1])):
            self.log("spam", 1, i=i)
            if i % 100 == 0:
                time.sleep(0.002)
        self.send(s, 5, {"job": 1, "pid": 5, "code": 0, "signal": None, "timed_out": False, "duration_us": 1, "audit_to": self.seq})
        assert first >= 0
        s.shutdown(socket.SHUT_WR)

    def do_x_raw_log(self, s, a):
        with self.lock:
            self.lines.append((self.seq, 0, a[1] + b"\n"))
            self.seq += 1
            self.lock.notify_all()
        self._started(s)
        self.send(s, 5, {"job": 1, "pid": 5, "code": 0, "signal": None, "timed_out": False, "duration_us": 1, "audit_to": self.seq})

    def do_x_poweroff(self, s, _a):
        self._started(s)
        os.write(1, b"Power off \x1b]0;evil\x07 now.\n")
        os._exit(0)

    def do_x_console(self, s, a):
        os.write(1, b"y" * int(a[1]))
        self._started(s)
        self.send(s, 5, {"job": 1, "pid": 5, "code": 0, "signal": None, "timed_out": False, "duration_us": 1, "audit_to": self.seq})


class UdsGuest:
    """하이브리드 UNIX 소켓에서 바로 답하는 가짜 게스트"""

    def __init__(self, path):
        self.kernel = FakeKernel()
        self.path = path
        self.s = socket.socket(socket.AF_UNIX)
        self.s.bind(path)
        self.s.listen(64)
        threading.Thread(target=self._run, daemon=True).start()

    def _run(self):
        while True:
            try:
                c, _ = self.s.accept()
            except OSError:
                return
            threading.Thread(target=self._one, args=(c,), daemon=True).start()

    def _one(self, c):
        line = b""
        while not line.endswith(b"\n"):
            d = c.recv(1)
            if not d:
                return c.close()
            line += d
        port = int(line.split()[1])
        if port not in (1000, 1001):
            return c.close()
        c.sendall(b"OK 1073741824\n")
        self.kernel.handle(port, c)

    def close(self):
        self.s.close()
        os.unlink(self.path)


def fake_qemu(argv):
    """QEMU인 척하기: -chardev socket,...,fd=N으로 백엔드에 붙어 고리로 이야기해요."""
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import fakeqemu as F

    assert argv[argv.index("-sandbox") + 1].startswith("on,")
    fd = next(int(a.rpartition("fd=")[2]) for a in argv if a.startswith("socket,id=vs"))
    if "crash" in argv[argv.index("-append") + 1:] if "-append" in argv else False:
        print("qemu: something is wrong", file=sys.stderr)
        sys.exit(1)
    os.write(1, b"Ferrox fake boot\r\n")
    q = F.FakeQemu(None, 3, size=8 << 20, num=64, sock=socket.socket(fileno=fd))
    q.handshake()
    q.start()
    g = F.GuestDriver(q)
    k = FakeKernel()
    conns = {}
    if "-append" in argv and "silent" in argv[argv.index("-append") + 1]:
        time.sleep(1000)

    class C:
        pass

    def deliver(key, c):
        """받은 데이터를 안쪽 소켓에 넣을 수 있는 만큼만 넣고, 넣은 만큼만 credit을 돌려줘요."""
        try:
            n = c.s.send(c.pend) if c.pend else 0
        except BlockingIOError:
            n = 0
        except OSError:
            n = len(c.pend)
        c.pend = c.pend[n:]
        c.rx += n
        if c.rx - c.told >= 16384:
            c.told = c.rx
            g.send(F.CREDIT_UPDATE, key[1], key[0], fwd=c.rx)
        if c.eof and not c.pend:
            c.eof = False
            c.s.shutdown(socket.SHUT_WR)

    while True:
        rl = [q.calls[0], q.s.fileno()] + [c.s for c in conns.values() if c.open and c.alloc - (c.tx - c.fwd) > 0]
        r, w, _ = select.select(rl, [c.s for c in conns.values() if c.pend], [], 0.5)
        if q.s.fileno() in r:
            sys.exit(0)                     # 백엔드가 사라졌어요
        for key, c in list(conns.items()):
            if c.s in w:
                deliver(key, c)
            if c.s in r:
                n = min(4000, c.alloc - (c.tx - c.fwd))
                try:
                    d = c.s.recv(n)
                except OSError:
                    d = b""
                if d:
                    g.send(F.RW, key[1], key[0], d, fwd=c.rx)
                    c.tx += len(d)
                else:
                    c.open = False
                    g.send(F.SHUTDOWN, key[1], key[0], flags=3, fwd=c.rx)
        while True:
            m = g.recv(0)
            if m is None:
                break
            p, d = m
            key = (p["sport"], p["dport"])
            c = conns.get(key)
            if p["op"] == F.REQUEST:
                if p["dport"] not in (1000, 1001):
                    g.send(F.RST, key[1], key[0])
                    continue
                c = conns[key] = C()
                c.s, inner = socket.socketpair()
                c.s.setblocking(False)
                c.open, c.tx, c.rx, c.told, c.pend, c.eof = True, 0, 0, 0, b"", False
                threading.Thread(target=k.handle, args=(p["dport"], inner), daemon=True).start()
                g.send(F.RESPONSE, key[1], key[0])
            if c is None:
                continue
            c.alloc, c.fwd = p["alloc"], p["fwd"]
            if p["op"] == F.RW:
                assert len(c.pend) + len(d) <= 65536, "backend ignored credit"
                c.pend += d
                deliver(key, c)
            elif p["op"] == F.CREDIT_REQUEST:
                g.send(F.CREDIT_UPDATE, key[1], key[0], fwd=c.rx)
            elif p["op"] == F.SHUTDOWN and p["flags"] == 2:
                c.eof = True
                deliver(key, c)
            elif p["op"] in (F.SHUTDOWN, F.RST):
                c.s.close()
                del conns[key]
                if p["op"] == F.SHUTDOWN:
                    g.send(F.RST, key[1], key[0])


if __name__ == "__main__":
    if "-chardev" in sys.argv:
        fake_qemu(sys.argv)
    else:
        path = tempfile.mkdtemp() + "/v.sock"
        UdsGuest(path)
        print(path, flush=True)
        while True:
            time.sleep(1000)
