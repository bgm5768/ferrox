"""(53단계) vhost-user vsock 백엔드 시험: 가짜 QEMU(fakeqemu.py)로 약속, 흐름 제어, 망가진 고리를 봐요."""

import os
import select
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from ferrox import vhost_vsock as V  # noqa: E402
import fakeqemu as F  # noqa: E402


class Base(unittest.TestCase):
    cid = 3
    split = False

    def setUp(self):
        self.dir = tempfile.mkdtemp(prefix="fxt-")
        self.uds = os.path.join(self.dir, "v.sock")
        self.logs = []
        self.b = V.VsockBackend(self.uds, self.cid, vhost_path=self.dir + "/vh.sock", log=self.logs.append)
        self.err = None
        self.wr, self.ww = os.pipe()
        self.b.loop.add_fd(self.wr, select.EPOLLIN, lambda ev: self.b.loop.stop())
        self.t = threading.Thread(target=self._run, daemon=True)
        self.t.start()
        self.q = F.FakeQemu(self.dir + "/vh.sock", self.cid)
        self.socks = []

    def _run(self):
        try:
            self.b.loop.run()
        except BaseException as e:  # noqa: BLE001 - 시험이 보게 적어 둬요
            self.err = e
            raise

    def tearDown(self):
        for s in self.socks:
            s.close()
        os.write(self.ww, b"x")
        self.t.join(5)
        alive = self.t.is_alive()
        self.b.close()
        self.q.close()
        os.close(self.wr)
        os.close(self.ww)
        left = os.listdir(self.dir)
        for f in left:
            os.unlink(os.path.join(self.dir, f))
        os.rmdir(self.dir)
        self.assertFalse(alive)
        self.assertIsNone(self.err)
        self.assertNotIn("v.sock", left)
        self.assertNotIn("vh.sock", left)

    def up(self):
        self.q.handshake()
        self.q.start()
        self.g = F.GuestDriver(self.q, split=self.split)
        return self.g

    def client(self, port=None):
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.settimeout(5)
        s.connect(self.uds)
        self.socks.append(s)
        if port is not None:
            s.sendall(b"CONNECT %d\n" % port)
        return s

    def open(self, port=1000, alloc=65536):
        """호스트가 거는 연결 하나를 끝까지 맺어요."""
        s = self.client(port)
        p, _ = self.g.expect(F.REQUEST)
        self.assertEqual((p["src"], p["dst"], p["dport"], p["type"]), (2, self.cid, port, 1))
        self.g.send(F.RESPONSE, port, p["sport"], alloc=alloc)
        line = b""
        while not line.endswith(b"\n"):
            line += s.recv(1)
        self.assertEqual(line, b"OK %d\n" % p["sport"])
        return s, p["sport"]

    def closed(self, s, timeout=5):
        s.settimeout(timeout)
        try:
            return s.recv(1) == b""
        except ConnectionResetError:
            return True


class Protocol(Base):
    def test_modes(self):
        self.assertEqual(stat.S_IMODE(os.stat(self.uds).st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(os.stat(self.dir + "/vh.sock").st_mode), 0o600)
        d = os.path.join(self.dir, "new")
        s = V.listen_private(d + "/s")
        self.assertEqual(stat.S_IMODE(os.stat(d).st_mode), 0o700)
        with self.assertRaises(OSError):            # 누가 쓰는 소켓은 빼앗지 않아요
            V.listen_private(d + "/s")
        s.close()
        V.listen_private(d + "/s").close()          # 주인 없는 옛 소켓은 새로 열어요
        os.unlink(d + "/s")
        with open(d + "/s", "w"):
            pass
        with self.assertRaises(OSError):            # 보통 파일은 지우지 않아요
            V.listen_private(d + "/s")
        os.unlink(d + "/s")
        os.rmdir(d)

    @unittest.skipUnless(os.geteuid() == 0, "needs root to become another user")
    def test_other_user(self):
        """다른 사용자는 파일 권한에서 막히고, 누가 권한을 풀어 놔도 접속한 사람을 보고 끊어요(양쪽 방향 모두)."""
        self.up()
        code = ("import os, socket, sys\nos.setgroups([]); os.setgid(65534); os.setuid(65534)\ns = socket.socket(socket.AF_UNIX); s.settimeout(3)\n"
                "try:\n    s.connect(sys.argv[1]); s.sendall(b'CONNECT 1000\\n'); print(s.recv(10))\nexcept OSError as e: print(type(e).__name__)")

        def other():
            return subprocess.run([sys.executable, "-c", code, self.uds], stdout=subprocess.PIPE, text=True).stdout.strip()

        self.assertEqual(other(), "PermissionError")
        os.chmod(self.dir, 0o755)
        os.chmod(self.uds, 0o666)
        self.assertIn(other(), ("b''", "BrokenPipeError", "ConnectionResetError"))
        self.assertIsNone(self.g.recv(0.1))         # 게스트에게는 아무것도 가지 않았어요
        # 게스트가 거는 쪽: 다른 사용자가 미리 만들어 둔 <uds>_N에는 이어 주지 않아요
        os.chmod(self.dir, 0o777)
        code2 = ("import os, socket, sys\nos.setgroups([]); os.setgid(65534); os.setuid(65534)\ns = socket.socket(socket.AF_UNIX); s.bind(sys.argv[1]); s.listen(5)\n"
                 "os.chmod(sys.argv[1], 0o777); print('up', flush=True); sys.stdin.read()")
        p = subprocess.Popen([sys.executable, "-c", code2, self.uds + "_90"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        p.stdout.readline()
        self.g.send(F.REQUEST, 5555, 90)
        self.g.expect(F.RST)
        p.communicate()

    def test_long_path(self):
        d = os.path.join(self.dir, "x" * 100)
        s = V.listen_private(d + "/sock")
        c = socket.socket(socket.AF_UNIX)
        with V.UnixPath(d + "/sock") as p:
            c.connect(p)
        c.close()
        s.close()
        os.unlink(d + "/sock")
        os.rmdir(d)

    def test_not_ready(self):
        self.assertTrue(self.closed(self.client(1000)))

    def test_host_connect(self):
        self.up()
        s, hp = self.open()
        s.sendall(b"hello")
        p, d = self.g.expect(F.RW)
        self.assertEqual((d, p["sport"], p["dport"]), (b"hello", hp, 1000))
        self.g.send(F.RW, 1000, hp, b"world", fwd=5)
        self.assertEqual(s.recv(100), b"world")
        # 게스트가 닫아요: 데이터 뒤에 파일 끝, 그리고 RST로 확인
        self.g.send(F.RW, 1000, hp, b"bye", fwd=5)
        self.g.send(F.SHUTDOWN, 1000, hp, flags=3, fwd=5)
        self.g.expect(F.RST)
        self.assertEqual(s.recv(100), b"bye")
        self.assertTrue(self.closed(s))

    def test_early_data(self):
        """OK를 기다리지 않고 바로 보낸 데이터도 잃지 않아요."""
        self.up()
        s = self.client()
        s.sendall(b"CONNECT 77\nearly bird")
        p, _ = self.g.expect(F.REQUEST)
        self.g.send(F.RESPONSE, 77, p["sport"])
        self.assertEqual(self.g.expect(F.RW)[1], b"early bird")

    def test_split_line(self):
        self.up()
        s = self.client()
        for c in b"CONNECT 5000":
            s.send(bytes([c]))
            time.sleep(0.002)
        s.send(b"\n")
        self.assertEqual(self.g.expect(F.REQUEST)[0]["dport"], 5000)

    def test_bad_lines(self):
        self.up()
        for line in (b"GET / HTTP/1.1\r\n", b"CONNECT\n", b"CONNECT x\n", b"CONNECT -1\n", b"CONNECT 4294967296\n",
                     b"CONNECT " + b"1" * 40, b"\n", b"CONNECT 1000 \n", b"connect 1\n"):
            s = self.client()
            s.sendall(line)
            self.assertTrue(self.closed(s), line)
        self.assertIsNone(self.g.recv(0.05))

    def test_refused(self):
        self.up()
        s = self.client(1234)
        p, _ = self.g.expect(F.REQUEST)
        self.g.send(F.RST, 1234, p["sport"])
        self.assertTrue(self.closed(s))

    def test_guest_connect(self):
        self.up()
        self.g.send(F.REQUEST, 5555, 80)
        p, _ = self.g.expect(F.RST)                 # 아무도 안 기다려요
        self.assertEqual((p["sport"], p["dport"]), (80, 5555))
        lst = V.listen_private(self.uds + "_80")
        lst.setblocking(True)
        self.socks.append(lst)
        self.g.send(F.REQUEST, 5555, 80)
        self.g.expect(F.RESPONSE)
        s, _ = lst.accept()
        self.socks.append(s)
        s.settimeout(5)
        self.g.send(F.RW, 5555, 80, b"from guest")
        self.assertEqual(s.recv(100), b"from guest")
        s.sendall(b"to guest")
        self.assertEqual(self.g.expect(F.RW)[1], b"to guest")

    def test_port_reused_while_lingering(self):
        """게스트가 끊은 연결의 남은 데이터를 넘기는 사이에 같은 포트로 다시 이어도, 새 연결은 그대로여야 해요."""
        self.up()
        lst = V.listen_private(self.uds + "_80")
        lst.setblocking(True)
        self.socks.append(lst)

        def connect():
            self.g.send(F.REQUEST, 5555, 80)
            while self.g.recv()[0]["op"] != F.RESPONSE:
                pass
            s, _ = lst.accept()
            self.socks.append(s)
            s.settimeout(5)
            return s

        old = connect()
        old_out = b"o" * 60000
        for _ in range(4):                          # 소켓 버퍼보다 많이 보내서 백엔드에 남게 해요
            self.g.send(F.RW, 5555, 80, old_out)
        self.g.send(F.RST, 5555, 80)
        new = connect()
        self.assertEqual(len(self.b.others), 1)
        got = 0
        while True:
            d = old.recv(1 << 16)
            if not d:
                break
            got += len(d)
        self.assertEqual(got, 4 * len(old_out))
        self.g.send(F.RW, 5555, 80, b"still here")
        self.assertEqual(new.recv(100), b"still here")

    def test_lingering_counts(self):
        """게스트가 끊고 새로 잇기를 되풀이해도, 읽지 않는 호스트 프로그램 앞에 남는 연결 수에는 끝이 있어요."""
        self.up()
        lst = V.listen_private(self.uds + "_80")
        self.socks.append(lst)
        lst.setblocking(True)
        old, V.MAX_CONNS = V.MAX_CONNS, 3
        try:
            refused = 0
            for i in range(5):
                self.g.send(F.REQUEST, 6000 + i, 80)
                while True:
                    op = self.g.recv()[0]["op"]
                    if op in (F.RESPONSE, F.RST):
                        break
                if op == F.RST:
                    refused += 1
                    continue
                self.socks.append(lst.accept()[0])
                for _ in range(4):
                    self.g.send(F.RW, 6000 + i, 80, b"o" * 60000)
                self.g.send(F.RST, 6000 + i, 80)
            self.assertEqual((refused, len(self.b.others)), (2, 3))
        finally:
            V.MAX_CONNS = old

    def test_tiny_packets_are_joined(self):
        """한 글자짜리 패킷이 많이 밀려도 조각을 하나씩 들고 있지 않아요."""
        self.up()
        s, hp = self.open()
        while not any(c.out_len for c in self.b.conns.values()):
            self.g.send(F.RW, 1000, hp, b"a" * 30000)
            time.sleep(0.01)
        c = next(iter(self.b.conns.values()))
        before = c.out_len
        for _ in range(500):
            self.g.send(F.RW, 1000, hp, b"b")
        end = time.monotonic() + 5
        while c.out_len < before + 500 and time.monotonic() < end:
            time.sleep(0.01)
        self.assertEqual(c.out_len, before + 500)
        self.assertLess(len(c.out), 10)
        s.settimeout(1)
        got = b""
        while not got.endswith(b"b" * 500):
            got += s.recv(1 << 16)
        self.assertEqual(got.strip(b"a"), b"b" * 500)

    def test_half_close(self):
        self.up()
        s, hp = self.open()
        s.sendall(b"last")
        s.shutdown(socket.SHUT_WR)
        self.assertEqual(self.g.expect(F.RW)[1], b"last")
        self.assertEqual(self.g.expect(F.SHUTDOWN)[0]["flags"], 2)
        self.g.send(F.RW, 1000, hp, b"answer", fwd=4)    # 보내기만 닫았으니 받기는 돼요
        self.assertEqual(s.recv(100), b"answer")
        self.g.send(F.SHUTDOWN, 1000, hp, flags=2, fwd=4)
        self.assertTrue(self.closed(s))

    def test_client_gone(self):
        """호스트 프로그램이 죽으면 게스트가 바로 알아요."""
        self.up()
        s, hp = self.open()
        s.sendall(b"x" * 10000)
        s.close()
        got = b""
        while True:
            p, d = self.g.recv()
            if p["op"] != F.RW:
                break
            got += d
        self.assertEqual(len(got), 10000)
        self.assertEqual((p["op"], p["flags"]), (F.SHUTDOWN, 3))
        self.g.send(F.RW, 1000, hp, b"late", fwd=10000)
        self.g.expect(F.RST)

    def test_reboot(self):
        self.up()
        s, _hp = self.open()
        self.assertEqual(self.q.stop(), [1, 1])          # 받기 하나(REQUEST), 보내기 하나(RESPONSE)
        self.assertTrue(self.closed(s))
        self.q.start()
        self.g = F.GuestDriver(self.q)
        s, hp = self.open()
        s.sendall(b"again")
        self.assertEqual(self.g.expect(F.RW)[1], b"again")

    def test_qemu_restart(self):
        self.up()
        s, _hp = self.open()
        self.q.close()
        self.assertTrue(self.closed(s))
        self.q = F.FakeQemu(self.dir + "/vh.sock", self.cid)
        self.up()
        self.open()


class Flow(Base):
    def test_credit_to_guest(self):
        """게스트가 준 자리보다 많이 보내지 않아요."""
        self.up()
        s, hp = self.open(alloc=10000)
        s.setblocking(False)
        sent = 0
        try:
            while True:
                sent += s.send(b"z" * 65536)
        except BlockingIOError:
            pass
        got, fwd = 0, 0
        asked = 0
        while True:
            r = self.g.recv(0.1)
            if r is None:
                break
            if r[0]["op"] == F.CREDIT_REQUEST:
                asked += 1
                continue
            self.assertEqual(r[0]["op"], F.RW)
            got += r[0]["len"]
        self.assertEqual(got, 10000)
        self.assertEqual(asked, 1)
        s.shutdown(socket.SHUT_WR)
        while got < sent:
            fwd = got
            self.g.send(F.CREDIT_UPDATE, 1000, hp, alloc=10000, fwd=fwd)
            while got < sent and got - fwd < 10000:
                p, _d = self.g.recv()
                if p["op"] == F.RW:
                    got += p["len"]
                    self.assertLessEqual(got - fwd, 10000)
        self.assertEqual(got, sent)

    def test_credit_from_guest(self):
        """호스트 프로그램이 읽지 않으면 credit이 줄고, 읽으면 다시 늘어요. 데이터는 그대로예요."""
        self.up()
        s, hp = self.open()
        alloc = V.BUF_ALLOC
        data = os.urandom(3 << 20)
        got = bytearray()
        go = threading.Event()

        def reader():
            go.wait(5)
            while True:
                d = s.recv(65536)
                if not d:
                    return
                got.extend(d)

        t = threading.Thread(target=reader)
        t.start()
        tx = fwd = 0
        blocked = False
        while tx < len(data):
            room = alloc - (tx - fwd)
            if room:
                n = min(room, 60000, len(data) - tx)
                self.g.send(F.RW, 1000, hp, data[tx:tx + n])
                tx += n
                r = self.g.recv(0)
            else:
                r = self.g.recv(0.2)
                if r is None:
                    self.assertFalse(go.is_set(), "credit never came back")
                    blocked = True
                    go.set()
            if r:
                self.assertEqual(r[0]["op"], F.CREDIT_UPDATE)
                fwd = r[0]["fwd"]
        self.assertTrue(blocked)
        self.g.send(F.SHUTDOWN, 1000, hp, flags=3)
        t.join(10)
        self.assertEqual(bytes(got), data)

    def test_overrun(self):
        """credit보다 많이 보내는 게스트는 끊어요(호스트 메모리를 끝없이 쓰게 하지 못해요)."""
        self.up()
        _s, hp = self.open()
        for _ in range(20):
            self.g.send(F.RW, 1000, hp, b"q" * 60000)
        while True:
            p, _ = self.g.recv()
            if p["op"] == F.RST:
                break
        self.assertGreaterEqual(self.b.stats["overrun"], 1)

    def test_no_rx_buffers(self):
        """받기 버퍼가 모자라도 잃는 것이 없고, 버퍼를 주면 이어져요."""
        self.up()
        s, hp = self.open(alloc=1 << 30)
        data = os.urandom(self.q.num * 4096 * 2)
        t = threading.Thread(target=s.sendall, args=(data,))
        t.start()
        got = b""
        while len(got) < len(data):
            batch = []
            while len(got) < len(data):
                r = self.g.recv(0.05, repost=False)
                if r is None:
                    break
                batch.append(r)
                got += r[1]
            for i in self.g.idle:
                self.g.post(i)
            self.g.idle.clear()
            self.q.rx.kick()
        t.join(5)
        self.assertEqual(got, data)

    def test_many(self):
        self.up()
        conns = [self.open(1000 + i) for i in range(100)]
        for i, (s, _hp) in enumerate(conns):
            s.sendall(b"%d" % i)
        seen = {}
        for _ in conns:
            p, d = self.g.expect(F.RW)
            seen[p["sport"]] = (p["dport"], d)
        for i, (_s, hp) in enumerate(conns):
            self.assertEqual(seen[hp], (1000 + i, b"%d" % i))
        for i, (s, hp) in enumerate(conns):
            self.g.send(F.RW, 1000 + i, hp, b"r%d" % i, fwd=len(b"%d" % i))
        for i, (s, hp) in enumerate(conns):
            self.g.send(F.SHUTDOWN, 1000 + i, hp, flags=3, fwd=len(b"%d" % i))
        for i, (s, _hp) in enumerate(conns):
            self.assertEqual(s.recv(10), b"r%d" % i)
            self.assertTrue(self.closed(s))

    def test_idle_cpu(self):
        """할 일이 없으면 깨어나지 않아요."""
        self.up()
        self.open()
        time.sleep(0.1)
        n = [0]
        self.b.loop.hooks.append(lambda: n.__setitem__(0, n[0] + 1))
        time.sleep(0.4)
        self.assertLessEqual(n[0], 1)


class SplitBuffers(Flow):
    split = True


class Hostile(Base):
    """게스트 커널이 나쁜 마음을 먹었을 때: 백엔드가 죽지 않고, 장치만 멈추고, 다시 켜면 돼요."""

    def broken(self, why):
        end = time.monotonic() + 5
        while not self.b.broken:
            self.assertTrue(self.t.is_alive())
            self.assertLess(time.monotonic(), end, "backend did not notice: %s" % why)
            time.sleep(0.002)
        self.assertIn(why, self.b.broken)
        self.assertTrue(self.closed(self.client(1000)))
        # 게스트가 다시 켜지면 장치도 다시 살아나요
        self.q.stop()
        self.q.start()
        self.g = F.GuestDriver(self.q)
        s, _hp = self.open()
        s.sendall(b"ok")
        self.assertEqual(self.g.expect(F.RW)[1], b"ok")

    def bad_tx(self, setup, why):
        self.up()
        self.open()
        setup(self.q.tx)
        self.q.tx.push(5)
        self.q.tx.force_kick()
        self.broken(why)

    def test_address_outside(self):
        self.bad_tx(lambda r: r.set_desc(5, 1 << 40, 100), "outside")

    def test_address_hole(self):
        self.bad_tx(lambda r: r.set_desc(5, F.HOLE - 20, 100), "outside")

    def test_address_wraps(self):
        self.bad_tx(lambda r: r.set_desc(5, 2 ** 64 - 10, 100), "outside")

    def test_huge_length(self):
        self.bad_tx(lambda r: r.set_desc(5, self.q.HIGH, 0xFFFFFFFF), "outside")

    def test_loop(self):
        def setup(r):
            r.set_desc(5, self.q.HIGH, 100, 1, 6)
            r.set_desc(6, self.q.HIGH, 100, 1, 5)
        self.bad_tx(setup, "loop")

    def test_next_out_of_range(self):
        self.bad_tx(lambda r: r.set_desc(5, self.q.HIGH, 100, 1, 64), "out of range")

    def test_direction(self):
        self.bad_tx(lambda r: r.set_desc(5, self.q.HIGH, 100, 2), "direction")

    def test_short(self):
        self.bad_tx(lambda r: r.set_desc(5, self.q.HIGH, 43), "shorter")

    def test_split_header_huge(self):
        """머리를 두 조각에 걸쳐 놓고 큰 조각을 잔뜩 이어도, 그것을 이어 붙이느라 호스트 메모리를 쓰지 않아요."""
        def setup(r):
            r.set_desc(5, self.q.HIGH, 10, 1, 6)
            for i in range(6, 60):
                r.set_desc(i, self.q.HIGH, self.q.size, 1 if i < 59 else 0, i + 1)
        self.bad_tx(setup, "larger")

    def test_empty(self):
        self.bad_tx(lambda r: r.set_desc(5, self.q.HIGH, 0), "shorter")

    def test_indirect_bad_size(self):
        self.bad_tx(lambda r: r.set_desc(5, self.q.HIGH, 17, 4), "indirect")

    def test_indirect_nested(self):
        def setup(r):
            self.q.write(self.q.HIGH, struct.pack("<QIHH", self.q.HIGH, 16, 4, 0))
            r.set_desc(5, self.q.HIGH, 16, 4)
        self.bad_tx(setup, "indirect")

    def test_indirect_outside(self):
        self.bad_tx(lambda r: r.set_desc(5, 1 << 50, 32, 4), "outside")

    def test_indirect_next(self):
        def setup(r):
            self.q.write(self.q.HIGH, struct.pack("<QIHH", self.q.HIGH, 16, 1, 9))
            r.set_desc(5, self.q.HIGH, 16, 4)
        self.bad_tx(setup, "out of range")

    def test_length_lie(self):
        self.up()
        _s, hp = self.open()
        self.g.send(F.RW, 1000, hp, b"abc", size=60000)
        self.broken("length")

    def test_avail_jump(self):
        self.up()
        self.open()
        self.q.write(self.q.tx.avail + 2, struct.pack("<H", 40000))
        self.q.tx.force_kick()
        self.broken("avail index")

    def test_head_out_of_range(self):
        self.up()
        self.open()
        self.q.tx.push(9999)
        self.q.tx.force_kick()
        self.broken("out of range")

    def test_rx_tiny_buffer(self):
        self.up()
        self.open()
        for i in range(self.q.num):
            self.q.rx.set_desc(i, self.q.HIGH, 20, 2)
        self.client(1000)
        self.broken("receive buffer")

    def test_rx_no_room(self):
        self.up()
        s, _hp = self.open()
        for i in range(self.q.num):
            self.q.rx.set_desc(i, self.q.HIGH, 44, 2)
        s.sendall(b"data")
        self.broken("no room")

    def test_rx_readonly(self):
        self.up()
        s, _hp = self.open()
        for i in range(self.q.num):
            self.q.rx.set_desc(i, self.q.HIGH, 4096, 0)
        s.sendall(b"data")
        self.broken("direction")

    def test_indirect_ok(self):
        """멀쩡한 간접 표는 돼요(머리와 데이터가 따로)."""
        self.up()
        s, hp = self.open()
        q, a = self.q, self.q.HIGH
        q.write(a + 0x100, F.HDR.pack(3, 2, 1000, hp, 6, 1, F.RW, 0, 65536, 0))
        q.write(a + 0x200, b"foobar")
        q.write(a, struct.pack("<QIHH", a + 0x100, 44, 1, 1) + struct.pack("<QIHH", a + 0x200, 6, 0, 0))
        q.tx.set_desc(5, a, 32, 4)
        q.tx.push(5)
        q.tx.kick()
        self.assertEqual(s.recv(100), b"foobar")

    def test_spoof(self):
        """남의 CID로 보낸 것, 호스트가 아닌 곳으로 보낸 것은 버려요."""
        self.up()
        s, hp = self.open()
        self.g.send(F.RW, 1000, hp, b"spoof", src=4)
        self.g.send(F.RW, 1000, hp, b"spoof", src=2)
        self.g.send(F.RW, 1000, hp, b"spoof", dst=3)
        self.g.send(F.RW, 1000, hp, b"real")
        self.assertEqual(s.recv(100), b"real")
        self.assertEqual(self.b.stats["dropped"], 3)

    def test_state_nonsense(self):
        self.up()
        for op in (F.RESPONSE, F.RW, F.SHUTDOWN, F.CREDIT_UPDATE, F.CREDIT_REQUEST, 0, 99):
            self.g.send(op, 1, 2)
            self.g.expect(F.RST)
        self.g.send(F.RST, 1, 2)
        self.g.send(F.REQUEST, 1, 2, kind=2)             # SEQPACKET은 몰라요
        self.assertEqual(self.g.expect(F.RST)[0]["type"], 2)
        for kw in ({"op": F.RESPONSE}, {"op": F.REQUEST}, {"op": 77}, {"op": F.CREDIT_UPDATE, "fwd": 1}):
            s, hp = self.open()
            self.g.send(kw.pop("op"), 1000, hp, **kw)
            self.g.expect(F.RST)
            self.assertTrue(self.closed(s))
        s = self.client(1000)                            # 답하기 전에 데이터부터 보내는 게스트
        p, _ = self.g.expect(F.REQUEST)
        self.g.send(F.RW, 1000, p["sport"], b"x")
        self.g.expect(F.RST)
        self.assertTrue(self.closed(s))

    def test_rst_flood(self):
        """받기 버퍼를 주지 않으면서 거절을 끝없이 부르면, 게스트 말을 그만 들어요(메모리가 늘지 않아요)."""
        self.up()
        tx = self.q.tx
        a = self.q.HIGH + 0x400000
        self.q.write(a, F.HDR.pack(3, 2, 9, 9, 0, 1, F.RW, 0, 0, 0))
        for i in range(self.q.num):
            tx.set_desc(i, a, 44)
        pushed = done = 0
        end = time.monotonic() + 1.0
        while time.monotonic() < end and done < 20000:
            while pushed - done < self.q.num:
                tx.push(pushed % self.q.num)
                pushed += 1
            tx.kick()
            if tx.pop_used():
                done += 1
        self.assertLess(done, V.MAX_REPLIES + 2 * self.q.num + V.TX_BUDGET)
        self.assertLessEqual(len(self.b.replies), V.MAX_REPLIES + 8)
        # 받기 버퍼를 다시 주면 풀려요
        got = 0
        while self.g.recv(0.3):
            got += 1
        self.assertGreaterEqual(got, V.MAX_REPLIES)

    def test_bad_messages(self):
        """QEMU가 아닌 것이 엉뚱한 메시지를 보내면 그 연결만 끊어요."""
        for req, body in ((99, b""), (8, struct.pack("<II", 0, 3)), (8, struct.pack("<II", 7, 64)), (5, struct.pack("<II", 9, 0)), (2, b"\1"), (12, struct.pack("<Q", 0))):
            self.q.msg(req, body)
            with self.assertRaises((ConnectionError, OSError)):
                self.q.msg(1, reply=True)
                self.q.msg(1, reply=True)
            self.q.close()
            self.q = F.FakeQemu(self.dir + "/vh.sock", self.cid)
        self.q.s.sendall(struct.pack("<III", 1, 1, 1 << 30))
        with self.assertRaises((ConnectionError, OSError)):
            self.q._read(1)
        self.q.close()
        self.q = F.FakeQemu(self.dir + "/vh.sock", self.cid)
        self.up()
        self.open()


class Fuzz(Base):
    """아무 숫자나 적힌 고리와 패킷: 백엔드가 예외로 죽거나, 게스트 메모리 밖을 건드리거나, 멈추지 않는 고리에 빠지면 안 돼요."""

    ROUNDS = int(os.environ.get("FERROX_FUZZ", "150"))

    def test_fuzz(self):
        import random

        self.q.handshake()
        for seed in range(self.ROUNDS):
            rnd = random.Random(seed)
            self.q.start()
            q = self.q
            g = F.GuestDriver(q, split=rnd.random() < 0.3)
            gentle = seed % 2
            lst = None
            if seed == 0:
                lst = V.listen_private(self.uds + "_80")
                self.socks.append(lst)
            hosts = [self.client(rnd.choice([1000, 80, 5])) for _ in range(rnd.randrange(3))]
            for s in hosts:
                s.setblocking(False)

            def addr():
                return rnd.choice([q.HIGH + rnd.randrange(q.size), rnd.randrange(q.LOW), rnd.getrandbits(64), q.HIGH + q.size - rnd.randrange(100),
                                   q.LOW - rnd.randrange(100), 0x1000 + rnd.randrange(0x3000)])

            def small():
                return rnd.choice([0, 1, 43, 44, 45, 100, 4096, 65536, 0xFFFFFFFF, rnd.getrandbits(32)])

            for _ in range(rnd.randrange(1, 40)):
                ring = rnd.choice([q.rx, q.tx, q.tx])
                act = rnd.random()
                if gentle:                  # 고리는 멀쩡하고 패킷의 뜻만 엉터리인 게스트(연결 상태를 깊이 봐요)
                    act = 0 if act < 0.7 else 1
                if act < 0.35:
                    near = self.b.next_port - rnd.randrange(2)      # 방금 호스트가 건 연결의 포트
                    ports = [1000, 1000, 80, 5, near, near, near, rnd.getrandbits(32)]
                    data = bytes(rnd.randrange(300))
                    if ring.free:
                        g.send(rnd.choice([0, 1, 2, 2, 2, 3, 4, 5, 5, 5, 6, 7, 8]), rnd.choice(ports), rnd.choice(ports), data, flags=rnd.randrange(5), alloc=rnd.choice([0, 100, 65536, 2 ** 32 - 1]),
                               fwd=rnd.choice([0, 0, rnd.getrandbits(32)]), size=rnd.choice([len(data)] * (99 if gentle else 9) + [small()]),
                               src=rnd.choice([3] * 9 + [rnd.getrandbits(64)]), dst=rnd.choice([2] * 9 + [rnd.getrandbits(64)]), kind=rnd.choice([1] * 9 + [2, 0]))
                elif act < 0.6:
                    ring.set_desc(rnd.randrange(q.num), addr(), small(), rnd.randrange(8), rnd.choice([rnd.randrange(q.num), rnd.getrandbits(16)]))
                elif act < 0.8:
                    ring.push(rnd.choice([rnd.randrange(q.num)] * 5 + [rnd.getrandbits(16)]))
                elif act < 0.85:
                    q.write(ring.avail + 2, struct.pack("<H", rnd.getrandbits(16)))
                elif act < 0.9:
                    q.write(rnd.choice([ring.desc, ring.avail, ring.used]) + rnd.randrange(64), rnd.randbytes(8))
                else:
                    for s in hosts:
                        try:
                            s.send(bytes(rnd.randrange(5000)))
                        except OSError:
                            pass
                if rnd.random() < 0.5:
                    ring.force_kick()
            for r in (q.rx, q.tx):
                r.force_kick()
            for _ in range(2):              # 두 번 묻고 답을 들으면, 앞의 알림은 모두 처리한 뒤예요
                q.msg(1, reply=True)
            q.stop()
            for s in hosts:
                s.close()
                self.socks.remove(s)
            self.assertTrue(self.t.is_alive(), "seed %d: %r" % (seed, self.err))
        self.q.start()                      # 다 끝난 뒤에도 멀쩡한 게스트와는 잘 돼요
        self.g = F.GuestDriver(self.q)
        s, _hp = self.open()
        s.sendall(b"fine")
        self.assertEqual(self.g.expect(F.RW)[1], b"fine")
        self.assertGreater(self.b.stats["broken"], self.ROUNDS // 4)
        if os.environ.get("FERROX_FUZZ"):
            print(dict(self.b.stats))
        os.unlink(self.uds + "_80")


class Speed(Base):
    """속도는 재기만 해요(기계마다 달라서 숫자로 떨어뜨리지 않아요). FERROX_BENCH=1이면 찍어요."""

    @unittest.skipUnless(os.environ.get("FERROX_BENCH"), "set FERROX_BENCH=1")
    def test_speed(self):
        self.up()
        s, hp = self.open(alloc=1 << 30)
        total = 64 << 20

        def reader():
            n = 0
            while n < total:
                n += len(s.recv(1 << 18))

        t = threading.Thread(target=reader)
        t0 = time.monotonic()
        t.start()
        tx = fwd = 0
        block = b"a" * 65000
        while tx < total:
            while tx - fwd + len(block) > V.BUF_ALLOC:
                fwd = self.g.recv()[0]["fwd"]
            n = min(len(block), total - tx)
            self.g.send(F.RW, 1000, hp, block[:n], alloc=1 << 30)
            tx += n
        t.join()
        up = total / (time.monotonic() - t0) / 1e6
        t = threading.Thread(target=s.sendall, args=(b"b" * total,))
        t0 = time.monotonic()
        t.start()
        got = 0
        while got < total:
            got += self.g.recv()[0]["len"]
        down = total / (time.monotonic() - t0) / 1e6
        t.join()
        t0 = time.monotonic()
        for i in range(2000):
            s.sendall(b"p")
            self.g.recv()
            self.g.send(F.RW, 1000, hp, b"q", fwd=0, alloc=1 << 30)
            s.recv(1)
        rtt = (time.monotonic() - t0) / 2000 * 1e6
        print("\nfake guest: guest->host %.0f MB/s, host->guest %.0f MB/s (4 KiB buffers), round trip %.0f us" % (up, down, rtt))


if __name__ == "__main__":
    unittest.main()
