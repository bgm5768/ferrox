"""(53단계) 시험용 가짜 QEMU와 가짜 게스트 드라이버.

vhost_vsock.py에게 QEMU처럼 말을 걸고(vhost-user), 공유 메모리 안에 virtio 고리를 만들어 게스트처럼 패킷을 주고받아요.
진짜 QEMU 없이 백엔드를 시험하고, 일부러 망가뜨린 고리도 만들어 봐요.
"""

import mmap
import os
import select
import socket
import struct
import time

HDR = struct.Struct("<QQIIIHHIII")
REQUEST, RESPONSE, RST, SHUTDOWN, RW, CREDIT_UPDATE, CREDIT_REQUEST = range(1, 8)
U0 = 0x7F0000000000          # QEMU 가상 주소인 척하는 값
HOLE = 0x100000              # 두 메모리 영역 사이의 빈 곳


class FakeQemu:
    """vhost-user 프런트엔드. 메모리는 영역 두 개: [0, 1 MiB), [2 MiB, 2 MiB + size)."""

    LOW = 1 << 20
    HIGH = 2 << 20

    def __init__(self, vhost, cid=3, size=8 << 20, num=64, sock=None):
        self.cid = cid
        self.num = num
        if sock is None:
            sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            sock.connect(vhost)
        self.s = sock
        self.s.settimeout(5)
        self.fd = os.memfd_create("guest")
        self.size = size
        os.ftruncate(self.fd, self.LOW + size)
        self.mm = mmap.mmap(self.fd, self.LOW + size)
        self.kicks = [os.eventfd(0, os.EFD_NONBLOCK) for _ in range(2)]
        self.calls = [os.eventfd(0, os.EFD_NONBLOCK) for _ in range(2)]

    # ---- vhost-user

    def msg(self, req, body=b"", fds=(), reply=False, ack=False):
        flags = 1 | (8 if ack else 0)
        data = struct.pack("<III", req, flags, len(body)) + body
        anc = [(socket.SOL_SOCKET, socket.SCM_RIGHTS, struct.pack("%di" % len(fds), *fds))] if fds else []
        self.s.sendmsg([data], anc)
        if not (reply or ack):
            return None
        h = self._read(12)
        r, fl, n = struct.unpack("<III", h)
        assert r == req and fl & 4, (r, fl)
        return self._read(n)

    def _read(self, n):
        out = b""
        while len(out) < n:
            d = self.s.recv(n - len(out))
            if not d:
                raise ConnectionError("backend closed the vhost-user socket")
            out += d
        return out

    def handshake(self):
        feats = struct.unpack("<Q", self.msg(1, reply=True))[0]
        assert feats >> 30 & 1 and feats >> 32 & 1
        proto = struct.unpack("<Q", self.msg(15, reply=True))[0]
        assert proto & (1 << 9) and proto & (1 << 3)
        self.msg(16, struct.pack("<Q", proto & 0x209))
        assert struct.unpack("<Q", self.msg(17, reply=True))[0] == 2
        self.msg(3)
        body = self.msg(24, struct.pack("<IIIQ", 0, 8, 0, 0), reply=True)
        assert struct.unpack("<IIIQ", body)[3] == self.cid, body
        self.feats = feats

    def gpa(self, off):
        """파일 안 자리 -> 게스트 물리 주소"""
        return off if off < self.LOW else off - self.LOW + self.HIGH

    def off(self, gpa):
        return gpa if gpa < self.LOW else gpa - self.HIGH + self.LOW

    def user(self, gpa):
        return U0 + gpa if gpa < self.LOW else U0 + 0x10000000 + gpa

    def mem_table(self, ack=True):
        regs = [(0, self.LOW, self.user(0), 0), (self.HIGH, self.size, self.user(self.HIGH), self.LOW)]
        body = struct.pack("<II", len(regs), 0) + b"".join(struct.pack("<QQQQ", *r) for r in regs)
        r = self.msg(5, body, [self.fd] * len(regs), ack=ack)
        assert not ack or struct.unpack("<Q", r)[0] == 0

    def start(self, base=0):
        """고리를 만들고 장치를 켜요(게스트 드라이버의 DRIVER_OK)."""
        self.msg(2, struct.pack("<Q", self.feats & (1 << 32 | 1 << 30 | 1 << 28)))
        self.mem_table()
        self.rx = GuestRing(self, 0, 0x1000, write=True)
        self.tx = GuestRing(self, 1, 0x3000, write=False)
        for r in (self.rx, self.tx):
            i = r.index
            self.msg(8, struct.pack("<II", i, self.num))
            self.msg(10, struct.pack("<II", i, base))
            self.msg(9, struct.pack("<IIQQQQ", i, 0, self.user(r.desc), self.user(r.used), self.user(r.avail), 0))
            self.msg(12, struct.pack("<Q", i), [self.kicks[i]])
            self.msg(13, struct.pack("<Q", i), [self.calls[i]])
        for i in range(2):
            self.msg(18, struct.pack("<II", i, 1), ack=True)

    def stop(self):
        out = []
        for i in range(2):
            out.append(struct.unpack("<II", self.msg(11, struct.pack("<II", i, 0), reply=True))[1])
        return out

    def close(self):
        self.s.close()
        for fd in self.kicks + self.calls + [self.fd]:
            os.close(fd)
        self.mm.close()

    # ---- 게스트 메모리

    def write(self, gpa, data):
        o = self.off(gpa)
        self.mm[o:o + len(data)] = data

    def read(self, gpa, n):
        o = self.off(gpa)
        return self.mm[o:o + n]


class GuestRing:
    def __init__(self, q, index, at, write):
        n = q.num
        self.q, self.index, self.write = q, index, write
        self.desc, self.avail, self.used = at, at + 16 * n, (at + 16 * n + 4 + 2 * n + 3) & ~3
        q.write(at, bytes(self.used + 4 + 8 * n - at))
        self.next = 0
        self.seen = 0
        self.free = list(range(n))

    def set_desc(self, i, addr, size, flags=0, nxt=0):
        self.q.write(self.desc + 16 * i, struct.pack("<QIHH", addr & (2 ** 64 - 1), size, flags, nxt))

    def push(self, head):
        q = self.q
        q.write(self.avail + 4 + 2 * (self.next % q.num), struct.pack("<H", head))
        self.next = (self.next + 1) & 0xFFFF
        q.write(self.avail + 2, struct.pack("<H", self.next))

    def kick(self):
        if not struct.unpack("<H", self.q.read(self.used, 2))[0] & 1:
            os.eventfd_write(self.q.kicks[self.index], 1)

    def force_kick(self):
        os.eventfd_write(self.q.kicks[self.index], 1)

    def pop_used(self):
        idx = struct.unpack("<H", self.q.read(self.used + 2, 2))[0]
        if idx == self.seen:
            return None
        e = struct.unpack("<II", self.q.read(self.used + 4 + 8 * (self.seen % self.q.num), 8))
        self.seen = (self.seen + 1) & 0xFFFF
        return e


class GuestDriver:
    """패킷 단위로 주고받는 게스트 vsock 드라이버(연결 관리는 부르는 쪽이 해요)."""

    BUF = 4096

    def __init__(self, q, split=False):
        self.q = q
        self.split = split                  # 머리와 데이터를 다른 조각에 둬요(옛 리눅스 드라이버처럼)
        self.base = q.HIGH + 0x10000        # 받기 버퍼
        self.tbase = q.HIGH + 0x400000      # 보내기 버퍼(번호마다 64 KiB)
        self.nbuf = q.num // 2 if split else q.num
        self.inbox = []
        self.idle = []
        for i in range(self.nbuf):
            self.post(i)
        q.rx.kick()

    def post(self, i):
        a = self.base + i * self.BUF
        if self.split:
            self.q.rx.set_desc(2 * i, a, 44, 2 | 1, 2 * i + 1)
            self.q.rx.set_desc(2 * i + 1, a + 64, self.BUF - 64, 2)
            self.q.rx.push(2 * i)
        else:
            self.q.rx.set_desc(i, a, self.BUF, 2)
            self.q.rx.push(i)

    def send(self, op, sport, dport, data=b"", flags=0, alloc=65536, fwd=0, src=None, dst=2, kind=1, size=None, kick=True):
        tx = self.q.tx
        while True:
            u = tx.pop_used()
            if u is None:
                break
            tx.free.append(u[0])
        end = time.monotonic() + 5
        while not tx.free:
            u = tx.pop_used()
            if u:
                tx.free.append(u[0])
            assert time.monotonic() < end, "backend does not take packets"
        i = tx.free.pop(0)
        a = self.tbase + i * 0x10000
        pkt = HDR.pack(self.q.cid if src is None else src, dst, sport, dport, len(data) if size is None else size,
                       kind, op, flags, alloc, fwd) + data
        assert len(pkt) <= 0x10000
        self.q.write(a, pkt)
        tx.set_desc(i, a, len(pkt))
        tx.push(i)
        if kick:
            tx.kick()

    def recv(self, timeout=5.0, repost=True):
        """다음 패킷 (머리 dict, 데이터). 시간이 다 되면 None."""
        end = time.monotonic() + timeout
        while True:
            u = self.q.rx.pop_used()
            if u:
                break
            left = end - time.monotonic()
            if left <= 0:
                return None
            select.select([self.q.calls[0]], [], [], min(left, 0.05))
            try:
                os.eventfd_read(self.q.calls[0])
            except BlockingIOError:
                pass
        head, n = u
        i = head // 2 if self.split else head
        a = self.base + i * self.BUF
        if self.split:
            raw = self.q.read(a, 44) + self.q.read(a + 64, n - 44)
        else:
            raw = self.q.read(a, n)
        f = HDR.unpack_from(raw)
        p = dict(zip(("src", "dst", "sport", "dport", "len", "type", "op", "flags", "alloc", "fwd"), f))
        assert n == 44 + p["len"], (n, p)
        if repost:
            self.post(i)
            self.q.rx.kick()
        else:
            self.idle.append(i)
        return p, raw[44:]

    def expect(self, op, timeout=5.0):
        r = self.recv(timeout)
        assert r is not None, "no packet (wanted op %d)" % op
        assert r[0]["op"] == op, "wanted op %d, got %r" % (op, r)
        return r
