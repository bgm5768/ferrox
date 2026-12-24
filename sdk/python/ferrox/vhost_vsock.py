#!/usr/bin/env python3
"""(53단계) vhost-user vsock 백엔드: QEMU 게스트와 호스트 프로그램 사이를 잇는 작은 장치예요.

QEMU는 vsock 장치를 직접 흉내 내지 않고, 다른 프로그램에게 맡겨요(vhost-user). 이 파일이 그 프로그램이에요.
호스트 쪽 모습은 Firecracker·Cloud Hypervisor·vhost-device-vsock과 같은 "하이브리드 vsock" UNIX 소켓이에요.

  호스트 → 게스트:  <uds>에 접속해 `CONNECT <포트>\\n`을 쓰면 `OK <호스트 포트>\\n`이 오고, 그 뒤는 그냥 바이트예요.
  게스트 → 호스트:  게스트가 CID 2의 포트 N에 접속하면 `<uds>_N` 소켓으로 이어 줘요(아무도 안 기다리면 거절).

혼자서도 돌아요:
  python3 vhost_vsock.py --vhost /tmp/x/vhost.sock --uds /tmp/x/vsock.sock --cid 3 -v
  qemu-system-x86_64 -M microvm ... -object memory-backend-memfd,id=mem,size=512M,share=on -machine memory-backend=mem \\
     -global virtio-mmio.force-legacy=false -chardev socket,id=vs,path=/tmp/x/vhost.sock -device vhost-user-vsock-device,chardev=vs

믿지 않는 것: 게스트(커널까지)가 쓴 모든 숫자. 고리 번호, 주소, 길이는 쓸 때마다 한 번만 읽어 검사하고,
말이 안 되면 장치를 멈춰요(GuestError). 게스트 메모리 밖은 읽지도 쓰지도 않아요.
소켓에는 같은 사용자(와 root)만 접속할 수 있어요(파일 권한 0600, 그리고 SO_PEERCRED로 한 번 더).

기다리는 일은 epoll 하나로 해요. 연결은 모서리 알림(EPOLLET)이라 할 일이 없으면 깨어나지 않아요.
"""

import collections
import errno
import heapq
import itertools
import mmap
import os
import select
import signal
import socket
import stat
import struct
import sys
import threading
import time

# ---------------------------------------------------------------- vhost-user 약속

GET_FEATURES, SET_FEATURES, SET_OWNER, RESET_OWNER, SET_MEM_TABLE = 1, 2, 3, 4, 5
SET_VRING_NUM, SET_VRING_ADDR, SET_VRING_BASE, GET_VRING_BASE = 8, 9, 10, 11
SET_VRING_KICK, SET_VRING_CALL, SET_VRING_ERR = 12, 13, 14
GET_PROTOCOL_FEATURES, SET_PROTOCOL_FEATURES, GET_QUEUE_NUM, SET_VRING_ENABLE = 15, 16, 17, 18
GET_CONFIG, SET_CONFIG, RESET_DEVICE = 24, 25, 34

F_VERSION, F_REPLY, F_NEED_REPLY = 0x1, 0x4, 0x8

VIRTIO_RING_F_INDIRECT_DESC = 1 << 28
VHOST_USER_F_PROTOCOL_FEATURES = 1 << 30
VIRTIO_F_VERSION_1 = 1 << 32
FEATURES = VIRTIO_F_VERSION_1 | VIRTIO_RING_F_INDIRECT_DESC | VHOST_USER_F_PROTOCOL_FEATURES

PROTO_MQ, PROTO_REPLY_ACK, PROTO_CONFIG, PROTO_RESET_DEVICE = 1 << 0, 1 << 3, 1 << 9, 1 << 13
PROTOCOL_FEATURES = PROTO_MQ | PROTO_REPLY_ACK | PROTO_CONFIG | PROTO_RESET_DEVICE

MAX_MSG = 4096
MAX_FDS = 8
VRING_NOFD = 0x100

# ---------------------------------------------------------------- virtio 고리와 vsock 약속

DESC = struct.Struct("<QIHH")
D_NEXT, D_WRITE, D_INDIRECT = 1, 2, 4
MAX_QUEUE = 1024
MAX_CHAIN = 1024            # 사슬 하나에 이어진 조각 수(간접 표까지)

HDR = struct.Struct("<QQIIIHHIII")   # src_cid dst_cid src_port dst_port len type op flags buf_alloc fwd_cnt
HDR_LEN = 44
TYPE_STREAM = 1
OP_REQUEST, OP_RESPONSE, OP_RST, OP_SHUTDOWN, OP_RW, OP_CREDIT_UPDATE, OP_CREDIT_REQUEST = 1, 2, 3, 4, 5, 6, 7
SHUT_RCV, SHUT_SEND = 1, 2
HOST_CID = 2
M32 = 0xFFFFFFFF

# ---------------------------------------------------------------- 한도

BUF_ALLOC = 256 * 1024      # 연결 하나가 게스트에게서 받아 둘 수 있는 양(게스트에게 알려 주는 credit)
MAX_PKT = 64 * 1024         # 게스트에게 보내는 패킷 하나의 데이터
MAX_CONNS = 1024
MAX_HANDSHAKES = 64
MAX_REPLIES = 1024          # 게스트가 받지 않는데 쌓이는 거절(RST) 수. 넘으면 게스트 말을 그만 들어요.
HANDSHAKE_TIME = 10.0       # CONNECT 줄을 기다리는 시간
CONNECT_TIME = 10.0         # 게스트의 RESPONSE를 기다리는 시간
CLOSE_TIME = 8.0            # 닫자고 한 뒤 게스트의 RST를 기다리는 시간(리눅스와 같아요)
TX_BUDGET = 256             # 한 번에 처리하는 게스트 패킷 수(다른 일도 돌아가게)
RX_BUDGET = 256


class GuestError(Exception):
    """게스트가 고리에 말이 안 되는 것을 적었어요. 장치를 멈춰요."""


class FrontendError(Exception):
    """QEMU 쪽(vhost-user 메시지)이 약속을 어겼어요."""


# ---------------------------------------------------------------- 소켓 파일

class UnixPath:
    """길이 제한(107바이트)보다 긴 소켓 경로도 쓸 수 있게 해요: 폴더를 열어 /proc/self/fd/N/이름으로 불러요."""

    def __init__(self, path):
        self.path = os.fspath(path)
        self.fd = -1

    def __enter__(self):
        if len(os.fsencode(self.path)) <= 107:
            return self.path
        d, name = os.path.split(os.path.abspath(self.path))
        self.fd = os.open(d, os.O_PATH | os.O_DIRECTORY | os.O_CLOEXEC)
        short = "/proc/self/fd/%d/%s" % (self.fd, name)
        if len(os.fsencode(short)) > 107:
            os.close(self.fd)
            self.fd = -1
            raise OSError(errno.ENAMETOOLONG, "socket path is too long", self.path)
        return short

    def __exit__(self, *_):
        if self.fd >= 0:
            os.close(self.fd)
            self.fd = -1


def listen_private(path, backlog=64):
    """나만 쓸 수 있는 UNIX 소켓을 열어요. 폴더가 없으면 0700으로 만들고, 소켓은 처음부터 0600이에요."""
    path = os.fspath(path)
    parent = os.path.dirname(os.path.abspath(path))
    if not os.path.isdir(parent):
        os.makedirs(parent, 0o700)
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM | socket.SOCK_NONBLOCK | socket.SOCK_CLOEXEC)
    try:
        try:
            st = os.lstat(path)
        except FileNotFoundError:
            st = None
        if st is not None:
            if not stat.S_ISSOCK(st.st_mode) or st.st_uid != os.geteuid():
                raise OSError(errno.EEXIST, "file exists and is not our socket", path)
            # 주인 없는 옛 소켓만 지워요. 누가 기다리고 있으면 건드리지 않아요.
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM | socket.SOCK_NONBLOCK) as probe, UnixPath(path) as p:
                r = probe.connect_ex(p)
            if r != errno.ECONNREFUSED:
                raise OSError(errno.EADDRINUSE, "another program is listening here", path)
            os.unlink(path)
        old = os.umask(0o177)
        try:
            with UnixPath(path) as p:
                s.bind(p)
        finally:
            os.umask(old)
        s.listen(backlog)
    except BaseException:
        s.close()
        raise
    return s


def peer_ok(sock):
    """접속한 쪽이 나와 같은 사용자(또는 root)인가요?"""
    try:
        cred = sock.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12)
        uid = struct.unpack("iII", cred)[1]
    except OSError:
        return False
    return uid == os.geteuid() or uid == 0


# ---------------------------------------------------------------- 게스트 메모리

class Region:
    __slots__ = ("gpa", "end", "size", "uaddr", "mem")

    def __init__(self, fd, gpa, size, uaddr, offset):
        st = os.fstat(fd)
        if size == 0 or offset + size > (1 << 62) or offset + size > st.st_size:
            raise FrontendError("memory region is larger than its file")
        gran = mmap.ALLOCATIONGRANULARITY
        base = offset & ~(gran - 1)
        skip = offset - base
        mm = mmap.mmap(fd, skip + size, mmap.MAP_SHARED, mmap.PROT_READ | mmap.PROT_WRITE, offset=base)
        self.gpa, self.size, self.end, self.uaddr = gpa, size, gpa + size, uaddr
        # 매핑은 이 보기(memoryview)를 쓰는 곳이 하나도 없어지면 저절로 풀려요.
        self.mem = memoryview(mm)[skip:skip + size]


class GuestMemory:
    def __init__(self, regions):
        self.regions = sorted(regions, key=lambda r: r.gpa)
        for a, b in zip(self.regions, self.regions[1:]):
            if a.end > b.gpa:
                raise FrontendError("memory regions overlap")
        self.last = self.regions[0] if self.regions else None

    def slices(self, gpa, size, out):
        """게스트 물리 주소 [gpa, gpa+size)의 보기를 out에 더해요. 맞닿은 영역은 이어서 봐요."""
        r = self.last
        if r is None or not (r.gpa <= gpa and gpa + size <= r.end):
            while True:
                for r in self.regions:
                    if r.gpa <= gpa < r.end:
                        break
                else:
                    raise GuestError("address 0x%x (+%d) is outside guest memory" % (gpa, size))
                self.last = r
                if gpa + size <= r.end:
                    break
                n = r.end - gpa
                out.append(r.mem[gpa - r.gpa:])
                gpa += n
                size -= n
        o = gpa - r.gpa
        out.append(r.mem[o:o + size])

    def user(self, uaddr, size, align):
        """QEMU의 가상 주소로 준 고리 자리(한 영역 안이어야 해요)."""
        for r in self.regions:
            if r.uaddr <= uaddr and uaddr + size <= r.uaddr + r.size:
                o = uaddr - r.uaddr
                if (r.gpa + o) % align:
                    raise GuestError("ring is not aligned")
                return r.mem[o:o + size]
        raise GuestError("ring is outside guest memory")


# ---------------------------------------------------------------- virtqueue 하나

_fence_lock = threading.Lock()


def fence():
    """모든 앞선 쓰기가 뒤의 읽기보다 먼저 보이게 해요(락을 잡는 원자 명령이 그 일을 해요)."""
    _fence_lock.acquire()
    _fence_lock.release()


class Ring:
    def __init__(self, index):
        self.index = index
        self.kick = self.call = self.err = -1
        self.num = 0
        self.addr = None
        self.base = 0
        self.enabled = False
        self.live = False
        self.desc = self.avail = self.used_h = self.used_e = None
        self.last = self.seen = self.used = self.shown = 0

    def start(self, mem):
        n = self.num
        desc, used, avail = self.addr
        self.desc = mem.user(desc, 16 * n, 16)
        self.avail = mem.user(avail, 4 + 2 * n, 2).cast("H")
        u = mem.user(used, 4 + 8 * n, 4)
        self.used_h = u[:4].cast("H")
        self.used_e = u[4:].cast("I")
        self.last = self.seen = self.base
        self.used = self.shown = self.used_h[1]
        self.used_h[0] = 0
        self.live = True

    def stop(self):
        self.live = False
        self.base = self.last
        self.desc = self.avail = self.used_h = self.used_e = None

    def head(self):
        """다음 사슬의 머리 번호. 없으면 -1. (꺼내지는 않아요)"""
        last = self.last
        if last == self.seen:
            idx = self.avail[1]
            if idx == last:
                return -1
            if (idx - last) & 0xFFFF > self.num:
                raise GuestError("avail index jumped (queue %d)" % self.index)
            self.seen = idx
        head = self.avail[2 + (last & (self.num - 1))]
        if head >= self.num:
            raise GuestError("descriptor index %d is out of range" % head)
        return head

    def chain(self, head, mem, write):
        """머리부터 이어진 조각들의 보기. 모두 읽기용(write=0)이거나 모두 쓰기용(write=2)이어야 해요."""
        out = []
        addr, size, flags, nxt = DESC.unpack_from(self.desc, head * 16)
        if flags & (D_NEXT | D_WRITE | D_INDIRECT) == write:   # 흔한 경우: 조각 하나
            mem.slices(addr, size, out)
            return out
        table, limit, left, indirect = self.desc, self.num, MAX_CHAIN, False
        while True:
            left -= 1
            if left < 0:
                raise GuestError("descriptor chain is too long (loop?)")
            if flags & D_INDIRECT:
                if indirect or flags & D_NEXT or size == 0 or size % 16 or size > MAX_CHAIN * 16:
                    raise GuestError("bad indirect descriptor")
                parts = []
                mem.slices(addr, size, parts)
                table = b"".join(parts)     # 표를 베껴서 한 번만 읽어요(보는 사이에 바꿀 수 없게)
                limit, indirect, nxt = size // 16, True, 0
            else:
                if flags & D_WRITE != write:
                    raise GuestError("descriptor direction is wrong (queue %d)" % self.index)
                if size:
                    mem.slices(addr, size, out)
                if not flags & D_NEXT:
                    return out
            if nxt >= limit:
                raise GuestError("descriptor index %d is out of range" % nxt)
            addr, size, flags, nxt = DESC.unpack_from(table, nxt * 16)

    def done(self, head, size):
        """사슬을 돌려줘요. 게스트에게는 publish()할 때 한꺼번에 보여요."""
        i = (self.used & (self.num - 1)) * 2
        self.used_e[i] = head
        self.used_e[i + 1] = size
        self.used = (self.used + 1) & 0xFFFF
        self.last = (self.last + 1) & 0xFFFF

    def publish(self):
        if self.used == self.shown:
            return
        fence()
        self.used_h[1] = self.used
        self.shown = self.used
        fence()
        if not self.avail[0] & 1 and self.call >= 0:
            try:
                os.eventfd_write(self.call, 1)
            except BlockingIOError:
                pass

    def quiet(self, on):
        """처리하는 동안은 알림(kick)을 보내지 말라고 적어 둬요."""
        self.used_h[0] = 1 if on else 0
        if not on:
            fence()

    def close_fds(self):
        for name in ("kick", "call", "err"):
            fd = getattr(self, name)
            if fd >= 0:
                os.close(fd)
            setattr(self, name, -1)


# ---------------------------------------------------------------- 연결 하나

ST_HANDSHAKE, ST_CONNECTING, ST_OPEN, ST_LINGER, ST_DEAD = range(5)


class Conn:
    __slots__ = ("sock", "fd", "state", "hport", "gport", "can_read", "can_write", "rdhup", "hup", "eof",
                 "out", "out_len", "tx_cnt", "peer_alloc", "peer_fwd", "fwd_cnt", "told_fwd", "guest_shut",
                 "sent_shut", "todo", "in_ready", "asked", "timer")

    def __init__(self, sock, state):
        self.sock, self.fd, self.state = sock, sock.fileno(), state
        self.hport = self.gport = 0
        self.can_read = False       # 읽을 것이 있을지도 몰라요(EAGAIN을 만나면 False)
        self.can_write = True
        self.rdhup = self.hup = self.eof = False
        self.out = collections.deque()   # 게스트가 보냈는데 소켓이 아직 못 받은 데이터(BUF_ALLOC까지)
        self.out_len = 0
        self.tx_cnt = 0             # 게스트에게 보낸 바이트
        self.peer_alloc = self.peer_fwd = 0
        self.fwd_cnt = 0            # 게스트에게서 받아 소켓에 넘긴 바이트
        self.told_fwd = 0           # 게스트에게 마지막으로 알려 준 fwd_cnt
        self.guest_shut = 0
        self.sent_shut = 0
        self.todo = 0               # 보낼 것이 남은 조종 패킷(op 번호의 비트)
        self.in_ready = False
        self.asked = False          # credit이 없어서 알려 달라고 했어요
        self.timer = None

    def credit(self):
        used = (self.tx_cnt - self.peer_fwd) & M32
        return self.peer_alloc - used if used < self.peer_alloc else 0


# ---------------------------------------------------------------- 기다리는 고리

class Loop:
    """epoll 하나로 파일 번호와 시계를 기다려요. 스레드 하나로 장치, 콘솔, 기록 받기를 함께 돌려요."""

    def __init__(self):
        self.ep = select.epoll()
        self.handlers = {}
        self.timers = []
        self.seq = itertools.count()
        self.hooks = []             # 알림을 모두 처리한 뒤 부를 함수. 할 일이 더 남았으면 True를 돌려줘요.
        self.again = False
        self.stopping = False
        self.graveyard = []         # 이번 바퀴가 끝나면 닫을 소켓(같은 바퀴에서 번호가 다시 쓰이지 않게)

    def add_fd(self, fd, mask, handler):
        self.handlers[fd] = handler
        self.ep.register(fd, mask)

    def del_fd(self, fd):
        if self.handlers.pop(fd, None) is not None:
            try:
                self.ep.unregister(fd)
            except OSError:
                pass

    def call_later(self, delay, fn, *args):
        t = [time.monotonic() + delay, next(self.seq), fn, args]
        heapq.heappush(self.timers, t)
        return t

    @staticmethod
    def cancel(timer):
        timer[2], timer[3] = None, ()   # 차례가 올 때까지 줄에 남지만, 붙잡고 있던 연결은 놓아줘요

    def bury(self, sock):
        self.graveyard.append(sock)

    def stop(self):
        self.stopping = True

    def run(self):
        while not self.stopping:
            self.step()

    def step(self, timeout=None):
        """일을 한 바퀴 해요. 할 일이 없으면 생길 때까지(또는 timeout초까지) 자요."""
        if self.again:
            timeout = 0
        else:
            while self.timers and self.timers[0][2] is None:
                heapq.heappop(self.timers)
            if self.timers:
                left = max(0.0, self.timers[0][0] - time.monotonic())
                timeout = left if timeout is None else min(left, timeout)
        for fd, ev in self.ep.poll(timeout, 64):
            h = self.handlers.get(fd)
            if h is not None:
                h(ev)
        if self.timers:
            now = time.monotonic()
            while self.timers and self.timers[0][0] <= now:
                _, _, fn, args = heapq.heappop(self.timers)
                if fn is not None:
                    fn(*args)
        again = False
        for hook in self.hooks:
            again |= bool(hook())
        self.again = again
        if self.graveyard:
            for s in self.graveyard:
                s.close()
            self.graveyard.clear()

    def close(self):
        for s in self.graveyard:
            s.close()
        self.graveyard.clear()
        if not self.ep.closed:
            self.ep.close()


# ---------------------------------------------------------------- 백엔드

class VsockBackend:
    """vhost-user 서버 + virtio-vsock 장치 + 하이브리드 UNIX 소켓. 스레드 하나, Loop 하나에서 돌아요.

    vhost_path면 QEMU가 붙을 소켓을 열고, vhost_sock이면 이미 이어진 소켓(socketpair)을 써요.
    """

    def __init__(self, uds_path, guest_cid=3, vhost_path=None, vhost_sock=None, log=None, loop=None):
        if sys.byteorder != "little":
            raise OSError(errno.ENOTSUP, "only little-endian hosts are supported")
        if not 3 <= guest_cid < M32:
            raise ValueError("guest cid must be between 3 and 4294967294")
        self.cid = guest_cid
        self.uds_path = os.path.abspath(os.fspath(uds_path))
        self.vhost_path = os.path.abspath(os.fspath(vhost_path)) if vhost_path else None
        self.log = log or (lambda msg: None)
        self.loop = loop or Loop()
        self.own_loop = loop is None
        self.loop.hooks.append(self._pump)

        self.front = None               # QEMU와의 연결
        self.front_buf = bytearray()
        self.front_fds = []
        self.features = 0
        self.proto = 0
        self.mem = None
        self.rx, self.tx = Ring(0), Ring(1)
        self.broken = None              # 게스트가 고리를 망가뜨린 까닭
        self.on_active = None           # 장치가 켜지거나(True) 꺼질 때(False) 부를 함수
        self.on_front_close = None
        self.active = False

        self.conns = {}                 # (호스트 포트, 게스트 포트) -> Conn
        self.others = set()             # CONNECT 줄을 기다리는 것, 남은 데이터만 넘기고 닫을 것
        self.handshakes = 0
        self.replies = collections.deque()   # 연결 없는 RST들
        self.todo = collections.deque()      # 조종 패킷을 보낼 연결
        self.ready = collections.deque()     # 읽을 것도 있고 credit도 있는 연결
        self.next_port = 1 << 30
        self.tx_more = self.rx_more = False
        self.tx_stalled = False         # 거절이 너무 쌓여서 게스트 말을 그만 듣는 중
        self.stats = collections.Counter()

        self.listener = listen_private(self.uds_path)
        self.vhost_listener = None
        try:
            if self.vhost_path:
                self.vhost_listener = listen_private(self.vhost_path, 1)
                self.loop.add_fd(self.vhost_listener.fileno(), select.EPOLLIN, self._accept_front)
            self.loop.add_fd(self.listener.fileno(), select.EPOLLIN, self._accept_host)
            if vhost_sock is not None:
                self._set_front(vhost_sock)
        except BaseException:
            self.close()
            raise

    def close(self):
        """모두 닫고 소켓 파일을 지워요."""
        self._drop_front("closing", quiet=True)
        for c in list(self.others):
            self._kill(c)
        for lst, path in ((self.listener, self.uds_path), (getattr(self, "vhost_listener", None), self.vhost_path)):
            if lst is not None:
                self.loop.del_fd(lst.fileno())
                lst.close()
                try:
                    os.unlink(path)
                except OSError:
                    pass
        self.listener = self.vhost_listener = None
        if self._pump in self.loop.hooks:
            self.loop.hooks.remove(self._pump)
        if self.own_loop:
            self.loop.close()

    # ---- QEMU와 이야기하기(vhost-user)

    def _accept_front(self, _ev):
        try:
            s, _ = self.vhost_listener.accept()
        except OSError:
            return
        if self.front is not None or not peer_ok(s):
            s.close()
            return
        self._set_front(s)

    def _set_front(self, s):
        s.setblocking(False)
        self.front = s
        self.front_buf.clear()
        self.loop.add_fd(s.fileno(), select.EPOLLIN, self._front_event)
        self.log("qemu connected")

    def _drop_front(self, why, quiet=False):
        if self.front is None:
            return
        if not quiet:
            self.log("qemu disconnected: %s" % why)
        self._deactivate()
        for r in (self.rx, self.tx):
            self._ring_off(r)
            r.close_fds()
        self.rx, self.tx = Ring(0), Ring(1)
        for fd in self.front_fds:
            os.close(fd)
        self.front_fds = []
        self.loop.del_fd(self.front.fileno())
        self.front.close()
        self.front = None
        self.mem = None
        self.features = self.proto = 0
        self.broken = None
        if self.on_front_close and not quiet:
            self.on_front_close()

    def _front_event(self, _ev):
        """메시지 하나씩 읽어요. 파일 번호는 머리(12바이트)와 함께 오니, 머리를 딱 그만큼만 읽어야
        이어서 온 다음 메시지의 파일 번호와 섞이지 않아요(QEMU는 답이 없는 메시지를 이어서 보내요)."""
        try:
            for _ in range(64):
                buf = self.front_buf
                size = 0
                if len(buf) >= 12:
                    req, fl, size = struct.unpack_from("<III", buf)
                    if size > MAX_MSG:
                        raise FrontendError("message is too large")
                need = 12 + size - len(buf)
                if need:
                    data, anc, _, _ = self.front.recvmsg(need, socket.CMSG_SPACE(4 * MAX_FDS), socket.MSG_CMSG_CLOEXEC)
                    for level, kind, payload in anc:
                        if level == socket.SOL_SOCKET and kind == socket.SCM_RIGHTS:
                            n = len(payload) // 4
                            self.front_fds += struct.unpack("%di" % n, payload[:4 * n])
                    if not data:
                        return self._drop_front("closed")
                    buf += data
                    if len(data) < need or len(buf) == 12:
                        continue
                body = bytes(buf[12:])
                buf.clear()
                fds, self.front_fds = self.front_fds, []
                try:
                    reply = self._message(req, body, fds)
                finally:
                    for fd in fds:
                        os.close(fd)
                if reply is not None:
                    self._reply(req, reply)
                elif fl & F_NEED_REPLY and self.proto & PROTO_REPLY_ACK:
                    self._reply(req, struct.pack("<Q", 0))
        except BlockingIOError:
            return
        except (FrontendError, struct.error, OSError, ValueError) as e:
            self._drop_front("bad vhost-user message: %s" % e)

    def _reply(self, req, body):
        msg = struct.pack("<III", req, F_VERSION | F_REPLY, len(body)) + body
        # 답은 몇백 바이트라 늘 한 번에 들어가요. 안 들어가면 QEMU가 이상한 거예요.
        if self.front.send(msg) != len(msg):
            raise FrontendError("qemu does not read replies")

    def _ring(self, i):
        if i == 0:
            return self.rx
        if i == 1:
            return self.tx
        raise FrontendError("no queue %d" % i)

    def _message(self, req, body, fds):
        u64 = struct.Struct("<Q")
        if req == GET_FEATURES:
            return u64.pack(FEATURES)
        if req == SET_FEATURES:
            f = u64.unpack(body)[0]
            if f & ~FEATURES:
                raise FrontendError("unknown features 0x%x" % (f & ~FEATURES))
            self.features = f
        elif req == GET_PROTOCOL_FEATURES:
            return u64.pack(PROTOCOL_FEATURES)
        elif req == SET_PROTOCOL_FEATURES:
            self.proto = u64.unpack(body)[0] & PROTOCOL_FEATURES
        elif req == GET_QUEUE_NUM:
            return u64.pack(2)
        elif req == SET_OWNER:
            pass
        elif req in (RESET_OWNER, RESET_DEVICE):
            self._deactivate()
            for r in (self.rx, self.tx):
                self._ring_off(r)
                r.enabled = False
                r.base = 0
            self.broken = None
        elif req == SET_MEM_TABLE:
            self._set_mem(body, fds)
        elif req == SET_VRING_NUM:
            i, n = struct.unpack("<II", body)
            if not 0 < n <= MAX_QUEUE or n & (n - 1):
                raise FrontendError("bad queue size %d" % n)
            self._ring(i).num = n
        elif req == SET_VRING_BASE:
            i, n = struct.unpack("<II", body)
            self._ring(i).base = n & 0xFFFF
        elif req == SET_VRING_ADDR:
            i, _flags, desc, used, avail, _log = struct.unpack("<IIQQQQ", body)
            r = self._ring(i)
            r.addr = (desc, used, avail)
            if r.live:                      # 켜진 채로 주소가 바뀌면 새 주소로 다시 열어요
                r.stop()
            self._try_start()
        elif req == GET_VRING_BASE:
            i, _ = struct.unpack("<II", body)
            r = self._ring(i)
            # 고리를 멈추라는 뜻이에요: 게스트가 다시 켜지거나 드라이버를 놓았어요. 연결은 모두 끊겨요.
            self._deactivate()
            self._ring_off(r)
            self.broken = None
            return struct.pack("<II", i, r.base)
        elif req in (SET_VRING_KICK, SET_VRING_CALL, SET_VRING_ERR):
            v = u64.unpack(body)[0]
            r = self._ring(v & 0xFF)
            fd = -1
            if not v & VRING_NOFD:
                if not fds:
                    raise FrontendError("missing file descriptor")
                fd = fds.pop(0)
                os.set_blocking(fd, False)
            if req == SET_VRING_KICK:
                if r.kick >= 0:
                    self.loop.del_fd(r.kick)
                    os.close(r.kick)
                r.kick = fd
                if fd >= 0:
                    self.loop.add_fd(fd, select.EPOLLIN, self._kick_tx if r is self.tx else self._kick_rx)
                self._try_start()
            else:
                name = "call" if req == SET_VRING_CALL else "err"
                old = getattr(r, name)
                if old >= 0:
                    os.close(old)
                setattr(r, name, fd)
        elif req == SET_VRING_ENABLE:
            i, on = struct.unpack("<II", body)
            r = self._ring(i)
            r.enabled = bool(on)
            self._try_start()
        elif req == GET_CONFIG:
            off, size, flags = struct.unpack_from("<III", body)
            if size > 256 or off > 256:
                raise FrontendError("bad config range")
            conf = (struct.pack("<Q", self.cid) + bytes(512))[off:off + size]
            return struct.pack("<III", off, size, flags) + conf
        elif req == SET_CONFIG:
            pass                            # 바꿀 수 있는 설정이 없어요
        else:
            raise FrontendError("unknown request %d" % req)
        return None

    def _set_mem(self, body, fds):
        n, _ = struct.unpack_from("<II", body)
        if n > MAX_FDS or n != len(fds) or len(body) < 8 + 32 * n:
            raise FrontendError("bad memory table")
        regions = []
        for i in range(n):
            gpa, size, uaddr, off = struct.unpack_from("<QQQQ", body, 8 + 32 * i)
            regions.append(Region(fds[i], gpa, size, uaddr, off))
        self.mem = GuestMemory(regions)
        self.log("guest memory: " + ", ".join("0x%x+%dM" % (r.gpa, r.size >> 20) for r in self.mem.regions))
        for r in (self.rx, self.tx):        # 켜진 채로 메모리 지도가 바뀌면 고리도 새 지도로 옮겨요
            if r.live:
                r.stop()
        self._try_start()

    def _ring_off(self, r):
        if r.live:
            r.stop()
        if r.kick >= 0:
            self.loop.del_fd(r.kick)
            os.close(r.kick)
            r.kick = -1

    def _try_start(self):
        if self.mem is None or self.broken:
            return
        # REPLY_ACK 같은 약속 기능을 고르지 않은 QEMU는 ENABLE을 보내지 않아요(그때는 kick이 곧 시작이에요).
        need_enable = self.features & VHOST_USER_F_PROTOCOL_FEATURES
        for r in (self.rx, self.tx):
            if not r.live and r.num and r.addr and r.kick >= 0 and (r.enabled or not need_enable):
                try:
                    r.start(self.mem)
                except GuestError as e:
                    return self._break(e)
        if self.rx.live and self.tx.live:
            self.tx_more = True
            if not self.active:
                self.active = True
                self.log("vsock device is active (cid %d)" % self.cid)
                if self.on_active:
                    self.on_active(True)

    def _deactivate(self):
        """게스트 쪽이 사라졌어요: 모든 연결을 끊어요."""
        for c in list(self.conns.values()):
            self._guest_gone(c)
        self.replies.clear()
        self.todo.clear()
        self.ready.clear()
        self.tx_more = self.rx_more = self.tx_stalled = False
        if self.active:
            self.active = False
            self.log("vsock device stopped")
            if self.on_active:
                self.on_active(False)

    def _break(self, why):
        """게스트가 고리를 망가뜨렸어요. 게스트 메모리를 더 보지 않고, 다시 켜질 때까지 쉬어요."""
        self.log("guest broke the vsock device: %s" % why)
        self.stats["broken"] += 1
        self.broken = str(why)
        self._deactivate()
        for r in (self.rx, self.tx):
            if r.live:
                r.stop()
            if r.kick >= 0:
                self.loop.del_fd(r.kick)     # 알림이 와도 할 일이 없으니 듣지 않아요(바쁘게 돌지 않게)
                os.close(r.kick)
                r.kick = -1

    # ---- 고리

    def _kick_tx(self, _ev):
        try:
            os.eventfd_read(self.tx.kick)
        except BlockingIOError:
            pass
        self.tx_more = True

    def _kick_rx(self, _ev):
        try:
            os.eventfd_read(self.rx.kick)
        except BlockingIOError:
            pass
        self.rx_more = True

    def _pump(self):
        """게스트가 보낸 것을 읽고, 게스트에게 보낼 것을 보내요. 할 일이 더 남았으면 True."""
        if not (self.rx.live and self.tx.live):
            self.tx_more = self.rx_more = False
            return False
        try:
            if self.tx_more:
                self._pump_tx()
            if self.replies or self.todo or self.ready:
                self._pump_rx()
            else:
                self.rx_more = False
        except GuestError as e:
            self._break(e)
        return self.tx_more or self.rx_more

    def _pump_tx(self):
        ring, mem = self.tx, self.mem
        ring.quiet(True)
        left = TX_BUDGET
        try:
            while True:
                if left <= 0 or len(self.replies) >= MAX_REPLIES:
                    # 거절이 너무 쌓였으면 게스트가 받기 고리를 비울 때까지 그만 들어요.
                    self.tx_more = left <= 0
                    self.tx_stalled = not self.tx_more
                    break
                head = ring.head()
                if head < 0:
                    ring.quiet(False)
                    head = ring.head()      # 알림을 켜는 사이에 온 것이 없는지 한 번 더 봐요
                    if head < 0:
                        self.tx_more = False
                        return
                    ring.quiet(True)
                left -= 1
                segs = ring.chain(head, mem, 0)
                self._guest_packet(segs)
                ring.done(head, 0)
        finally:
            if ring.live:
                ring.publish()

    def _guest_packet(self, segs):
        first = segs[0] if segs else b""
        if len(first) >= HDR_LEN:
            hdr = HDR.unpack_from(first)
            segs[0] = first[HDR_LEN:]
        else:
            # 머리가 여러 조각에 걸쳤어요. 이어 붙이기 전에 길이부터 봐요: 같은 큰 조각을 천 번 가리켜서 우리 메모리를
            # 다 쓰게 할 수 있어요.
            if sum(map(len, segs)) > HDR_LEN + BUF_ALLOC:
                raise GuestError("packet is larger than the credit")
            data = b"".join(segs)
            if len(data) < HDR_LEN:
                raise GuestError("packet is shorter than its header")
            hdr = HDR.unpack_from(data)
            segs = [memoryview(data)[HDR_LEN:]]
        src_cid, dst_cid, sport, dport, size, kind, op, flags, alloc, fwd = hdr
        self.stats["guest_packets"] += 1
        if src_cid != self.cid or dst_cid != HOST_CID:
            self.stats["dropped"] += 1      # 남의 이름으로 보냈거나 호스트에게 온 것이 아니에요
            return
        if kind != TYPE_STREAM:
            if op != OP_RST:
                self.replies.append((dport, sport, kind))
            return
        c = self.conns.get((dport, sport))
        if c is None:
            if op == OP_REQUEST:
                self._guest_connect(sport, dport, alloc, fwd)
            elif op != OP_RST:
                self.replies.append((dport, sport, TYPE_STREAM))
            return
        c.peer_alloc, c.peer_fwd = alloc, fwd
        if (c.tx_cnt - fwd) & M32 > (1 << 31):
            return self._reset(c)           # 보낸 것보다 많이 받았대요
        if op == OP_RW:
            if c.state != ST_OPEN or c.guest_shut & SHUT_SEND:
                return self._reset(c)
            self._guest_data(c, segs, size)
            if c.state != ST_OPEN:
                return
        elif op == OP_RESPONSE:
            if c.state != ST_CONNECTING:
                return self._reset(c)
            c.state = ST_OPEN
            self._expire(c, None)
            self._send_host(c, b"OK %d\n" % c.hport)
            if c.state != ST_OPEN:
                return
        elif op == OP_RST:
            return self._guest_gone(c)
        elif op == OP_SHUTDOWN:
            c.guest_shut |= flags & 3
            if flags & SHUT_RCV and not c.eof:
                # 게스트가 더 안 받겠대요. 호스트 프로그램의 쓰기는 EPIPE가 되게 하고 더 읽지 않아요.
                c.eof = True
                c.can_read = False
                try:
                    c.sock.shutdown(socket.SHUT_RD)
                except OSError:
                    pass
            self._after_flush(c)
            if c.state != ST_OPEN:
                return
        elif op == OP_CREDIT_REQUEST:
            self._want(c, OP_CREDIT_UPDATE)
        elif op != OP_CREDIT_UPDATE:
            return self._reset(c)
        if c.can_read and not c.in_ready:
            self._mark_ready(c)

    def _pump_rx(self):
        ring, mem = self.rx, self.mem
        left = RX_BUDGET
        self.rx_more = False
        ring.quiet(True)
        try:
            while True:
                if not (self.replies or self.todo or self.ready):
                    break
                if left <= 0:
                    self.rx_more = True
                    break
                left -= 1
                head = ring.head()
                if head < 0:
                    ring.quiet(False)
                    head = ring.head()
                    if head < 0:
                        break               # 게스트가 빈 버퍼를 줄 때(kick)까지 기다려요
                    ring.quiet(True)
                segs = ring.chain(head, mem, D_WRITE)
                n = self._fill(segs)
                if n:
                    ring.done(head, n)
        finally:
            if ring.live:
                ring.publish()
        if self.tx_stalled and len(self.replies) < MAX_REPLIES // 2:
            self.tx_stalled = False
            self.tx_more = True             # 게스트 말을 다시 들어요

    def _fill(self, segs):
        """버퍼 하나에 게스트에게 보낼 패킷 하나를 써요. 쓴 바이트 수(보낼 것이 없었으면 0)."""
        if self.replies:
            hport, gport, kind = self.replies.popleft()
            return self._put(segs, HDR.pack(HOST_CID, self.cid, hport, gport, 0, kind, OP_RST, 0, 0, 0))
        while self.todo:
            c = self.todo[0]
            if not c.todo or c.state == ST_DEAD:
                self.todo.popleft()
                continue
            for op in (OP_REQUEST, OP_RESPONSE, OP_CREDIT_UPDATE, OP_CREDIT_REQUEST, OP_SHUTDOWN):
                if c.todo & (1 << op):
                    break
            c.todo &= ~(1 << op)
            flags = 0
            if op == OP_SHUTDOWN:
                flags = c.sent_shut
            return self._put(segs, self._header(c, op, 0, flags))
        while self.ready:
            c = self.ready.popleft()
            c.in_ready = False
            if c.state != ST_OPEN or not c.can_read:
                continue
            room = c.credit()
            if room == 0 or c.eof:
                continue
            n = self._read_host(c, segs, min(room, MAX_PKT))
            if c.can_read:
                self._mark_ready(c)
            if n:
                self._put_hdr(segs, self._header(c, OP_RW, n, 0))
                return HDR_LEN + n
            if c.todo:
                return self._fill(segs)     # 파일 끝을 만났어요: SHUTDOWN을 이 버퍼로 보내요
        return 0

    def _header(self, c, op, size, flags):
        c.told_fwd = c.fwd_cnt
        self.stats["host_packets"] += 1
        return HDR.pack(HOST_CID, self.cid, c.hport, c.gport, size, TYPE_STREAM, op, flags, BUF_ALLOC, c.fwd_cnt)

    @staticmethod
    def _put_hdr(segs, data):
        if len(segs[0]) >= HDR_LEN:
            segs[0][:HDR_LEN] = data
            return
        for s in segs:
            n = min(len(s), len(data))
            s[:n] = data[:n]
            data = data[n:]
            if not data:
                return

    def _put(self, segs, data):
        if sum(map(len, segs)) < HDR_LEN:
            raise GuestError("receive buffer is smaller than a header")
        self._put_hdr(segs, data)
        return HDR_LEN

    def _read_host(self, c, segs, room):
        """소켓에서 게스트 버퍼로 바로 읽어요(머리 44바이트 뒤부터)."""
        views, skip = [], HDR_LEN
        for s in segs:
            if skip >= len(s):
                skip -= len(s)
                continue
            v = s[skip:skip + room] if skip or len(s) > room else s
            skip = 0
            views.append(v)
            room -= len(v)
            if room <= 0:
                break
        if skip or not views:
            raise GuestError("receive buffer has no room for data")
        want = sum(map(len, views))
        try:
            n = c.sock.recv_into(views[0]) if len(views) == 1 else c.sock.recvmsg_into(views)[0]
        except BlockingIOError:
            c.can_read = False
            return 0
        except OSError:
            n = 0
            c.hup = True
        if n == 0:
            c.eof = True
            c.can_read = False
            self._shut_guest(c)
            return 0
        if n < want and not c.rdhup:
            c.can_read = False              # 다 읽었어요. 새로 오면 epoll이 다시 알려 줘요.
        c.tx_cnt = (c.tx_cnt + n) & M32
        self.stats["to_guest"] += n
        return n

    # ---- 연결의 삶

    def _want(self, c, op):
        """이 연결로 조종 패킷을 보내 달라고 적어 둬요. 연결마다 비트라서 끝없이 쌓이지 않아요."""
        if not c.todo:
            self.todo.append(c)
        c.todo |= 1 << op

    def _mark_ready(self, c):
        if c.in_ready or c.state != ST_OPEN or c.eof:
            return
        if c.credit() > 0:
            c.in_ready = True
            c.asked = False
            self.ready.append(c)
        elif not c.asked:                   # 게스트의 받을 자리가 찼어요. 자리가 나면 알려 달라고 한 번 물어요.
            c.asked = True
            self._want(c, OP_CREDIT_REQUEST)

    def _register(self, c):
        self.loop.add_fd(c.fd, select.EPOLLIN | select.EPOLLOUT | select.EPOLLRDHUP | select.EPOLLET,
                    lambda ev, c=c: self._conn_event(c, ev))

    def _expire(self, c, delay, *args):
        """이 연결의 알람을 새로 맞춰요(delay가 None이면 끄기만). 연결마다 알람은 하나예요."""
        if c.timer is not None:
            self.loop.cancel(c.timer)
            c.timer = None
        if delay is not None:
            c.timer = self.loop.call_later(delay, *(args or (self._timeout, c)))

    def _timeout(self, c):
        c.timer = None
        self.stats["timeouts"] += 1
        if c.state in (ST_CONNECTING, ST_OPEN):
            self._reset(c)
        else:
            self._kill(c)

    def _stalled(self, c, before):
        """호스트 프로그램은 가 버렸는데 남긴 데이터를 게스트가 읽지 않아요. 한동안 그대로면 끊어요."""
        c.timer = None
        if c.tx_cnt == before:
            return self._reset(c)
        self._expire(c, CLOSE_TIME, self._stalled, c, c.tx_cnt)

    def _accept_host(self, _ev):
        for _ in range(64):
            try:
                s, _a = self.listener.accept()
            except BlockingIOError:
                return
            except OSError as e:
                self.log("accept: %s" % e)
                if e.errno in (errno.EMFILE, errno.ENFILE):
                    # 파일 번호가 모자라요. 잠깐 쉬었다가 다시 받아요(바쁘게 돌지 않게).
                    self.loop.del_fd(self.listener.fileno())
                    self.loop.call_later(0.5, self._resume_accept)
                return
            if not peer_ok(s) or self.handshakes >= MAX_HANDSHAKES or self._full():
                s.close()
                continue
            s.setblocking(False)
            c = Conn(s, ST_HANDSHAKE)
            self.others.add(c)
            self.handshakes += 1
            self._expire(c, HANDSHAKE_TIME)
            self._register(c)

    def _full(self):
        """연결 수가 한도에 닿았나요? 게스트는 끊었는데 데이터를 마저 넘기는 중인 것도 세요(CONNECT를 기다리는 것은 따로 세요)."""
        return len(self.conns) + len(self.others) - self.handshakes >= MAX_CONNS

    def _resume_accept(self):
        if self.listener is not None:
            self.loop.add_fd(self.listener.fileno(), select.EPOLLIN, self._accept_host)

    def _conn_event(self, c, ev):
        if ev & (select.EPOLLRDHUP | select.EPOLLHUP | select.EPOLLERR):
            c.rdhup = True
            c.can_read = True
            if ev & (select.EPOLLHUP | select.EPOLLERR):
                c.hup = True
        if ev & select.EPOLLIN:
            c.can_read = True
        if ev & select.EPOLLOUT:
            c.can_write = True
        st = c.state
        if st == ST_OPEN:
            if c.out_len and c.can_write:
                self._flush(c)
                if c.state != ST_OPEN:
                    return
            if c.eof:
                if c.hup:
                    self._shut_guest(c)
            elif c.can_read:
                self._mark_ready(c)
                if c.hup and c.timer is None:
                    self._expire(c, CLOSE_TIME, self._stalled, c, c.tx_cnt)
        elif st == ST_HANDSHAKE:
            self._handshake(c)
        elif st == ST_LINGER:
            if c.hup:
                self._kill(c)
            elif c.can_write:
                self._flush(c)
        elif st == ST_CONNECTING and c.hup:
            self._reset(c)                  # 기다리던 쪽이 가 버렸어요

    def _handshake(self, c):
        """`CONNECT <포트>\\n`을 읽어요. 줄 뒤의 바이트는 건드리지 않아요(연결된 뒤 게스트에게 가요)."""
        try:
            data = c.sock.recv(32, socket.MSG_PEEK)
        except BlockingIOError:
            c.can_read = False
            return
        except OSError:
            data = b""
        nl = data.find(b"\n")
        if nl < 0:
            # 한 줄이 여러 번에 나뉘어 오면 앞부분만 보이다가 새 알림이 와요.
            if not data or c.rdhup or len(data) >= 32 or not b"CONNECT ".startswith(data[:8]):
                self._kill(c)
            return
        c.sock.recv(nl + 1)
        word, _, num = data[:nl].partition(b" ")
        if word != b"CONNECT" or not num.isdigit() or len(num) > 10 or int(num) > M32:
            return self._kill(c)
        if not self.active or self._full():
            return self._kill(c)            # 게스트가 아직 준비되지 않았어요. 부른 쪽이 다시 해 봐요.
        self.others.discard(c)
        self.handshakes -= 1
        c.gport = int(num)
        while True:
            self.next_port = self.next_port + 1 if self.next_port < 0x7FFFFFFF else 1 << 30
            c.hport = self.next_port
            if (c.hport, c.gport) not in self.conns:
                break
        c.state = ST_CONNECTING
        self.conns[(c.hport, c.gport)] = c
        self.stats["connects"] += 1
        self._expire(c, CONNECT_TIME)
        self._want(c, OP_REQUEST)

    def _guest_connect(self, gport, hport, alloc, fwd):
        """게스트가 호스트의 포트에 접속하려고 해요: <uds>_<포트> 소켓이 있으면 이어 줘요."""
        s = None
        if not self._full():
            try:
                s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM | socket.SOCK_NONBLOCK | socket.SOCK_CLOEXEC)
                with UnixPath("%s_%d" % (self.uds_path, hport)) as p:
                    s.connect(p)
                if not peer_ok(s):
                    raise OSError(errno.EPERM, "listener belongs to another user")
            except OSError:                 # 아무도 없거나, 줄이 찼거나, 파일 번호가 모자라요: 모두 거절이에요
                if s is not None:
                    s.close()
                s = None
        if s is None:
            self.replies.append((hport, gport, TYPE_STREAM))
            return
        c = Conn(s, ST_OPEN)
        c.hport, c.gport, c.peer_alloc, c.peer_fwd = hport, gport, alloc, fwd
        self.conns[(hport, gport)] = c
        self.stats["accepts"] += 1
        self._want(c, OP_RESPONSE)
        self._register(c)

    def _guest_data(self, c, segs, size):
        total = 0
        parts = []
        for s in segs:                      # 머리에 적힌 길이까지만 써요
            n = min(len(s), size - total)
            if n > 0:
                parts.append(s[:n] if n < len(s) else s)
                total += n
        if total != size:
            raise GuestError("packet length does not match its buffer")
        if c.out_len + size > BUF_ALLOC + 32:     # 32: 아직 못 넘긴 "OK ..." 줄
            self.stats["overrun"] += 1
            return self._reset(c)           # 약속한 자리(credit)보다 많이 보냈어요
        self.stats["from_guest"] += size
        for p in parts:
            self._send_host(c, p, counted=True)
            if c.state != ST_OPEN:
                return

    def _send_host(self, c, data, counted=False):
        """데이터를 소켓에 넣어요. 못 넣은 나머지만 베껴 둬요."""
        n = 0
        if c.can_write and not c.out_len:
            try:
                n = c.sock.send(data, socket.MSG_NOSIGNAL)
            except BlockingIOError:
                c.can_write = False
            except OSError:
                return self._reset(c)       # 받을 프로그램이 가 버렸어요
            if counted:
                self._forwarded(c, n)
        if n < len(data):
            c.can_write = False
            rest = data[n:]
            if c.out and c.out[-1][1] == counted and len(c.out[-1][0]) < MAX_PKT:
                c.out[-1][0].extend(rest)   # 한 글자짜리 패킷이 수십만 개여도 자리를 많이 쓰지 않게 이어 붙여요
            else:
                c.out.append((bytearray(rest), counted))
            c.out_len += len(rest)

    def _forwarded(self, c, n):
        c.fwd_cnt = (c.fwd_cnt + n) & M32
        if (c.fwd_cnt - c.told_fwd) & M32 >= BUF_ALLOC // 4 and c.state == ST_OPEN:
            self._want(c, OP_CREDIT_UPDATE)

    def _flush(self, c):
        while c.out:
            data, counted = c.out[0]
            try:
                n = c.sock.send(data, socket.MSG_NOSIGNAL)
            except BlockingIOError:
                c.can_write = False
                return
            except OSError:
                return self._reset(c) if c.state == ST_OPEN else self._kill(c)
            c.out_len -= n
            if counted:
                self._forwarded(c, n)
            if n < len(data):
                c.out[0] = (data[n:], counted)
                c.can_write = False
                return
            c.out.popleft()
        self._after_flush(c)

    def _after_flush(self, c):
        """밀린 데이터를 다 넘긴 뒤: 게스트가 보내기를 닫았으면 소켓에도 파일 끝을 알려요."""
        if c.out_len:
            return
        if c.state == ST_LINGER:
            return self._kill(c)
        if c.guest_shut == SHUT_SEND | SHUT_RCV:
            # 게스트가 양쪽 다 닫았어요. 데이터는 모두 넘겼으니 RST로 끝을 확인해 줘요.
            return self._reset(c)
        if c.guest_shut & SHUT_SEND:
            try:
                c.sock.shutdown(socket.SHUT_WR)
            except OSError:
                pass

    def _shut_guest(self, c):
        """호스트 프로그램이 보내기를 닫았거나(SEND) 아주 가 버렸어요(둘 다)."""
        flags = SHUT_SEND | (SHUT_RCV if c.hup else 0)
        if flags != c.sent_shut:
            c.sent_shut = flags
            self._want(c, OP_SHUTDOWN)
            if c.hup:
                self._expire(c, CLOSE_TIME)

    def _reset(self, c):
        """연결을 끊고 게스트에게 RST를 보내요. 소켓은 RST를 보낼 자리를 기다리지 않고 바로 닫아요."""
        if c.state == ST_DEAD:
            return
        self._kill(c)
        self.replies.append((c.hport, c.gport, TYPE_STREAM))

    def _guest_gone(self, c):
        """게스트가 연결을 끊었어요. 이미 받은 데이터는 호스트 프로그램에게 마저 넘기고 닫아요."""
        self.conns.pop((c.hport, c.gport), None)
        c.todo = 0
        if c.out_len and not c.hup and c.state == ST_OPEN:
            c.state = ST_LINGER
            self._expire(c, None)
            self.others.add(c)
        else:
            self._kill(c)

    def _kill(self, c):
        if c.state == ST_DEAD:
            return
        if c.state == ST_HANDSHAKE:
            self.handshakes -= 1
        c.state = ST_DEAD
        self._expire(c, None)
        if self.conns.get((c.hport, c.gport)) is c:     # 남은 데이터를 넘기는 사이에 같은 포트로 새로 이었을 수 있어요
            del self.conns[(c.hport, c.gport)]
        self.others.discard(c)
        c.todo = 0
        c.out.clear()
        c.out_len = 0
        self.loop.del_fd(c.fd)
        self.loop.bury(c.sock)


def main(argv=None):
    import argparse

    ap = argparse.ArgumentParser(prog="vhost_vsock.py", description="vhost-user vsock backend with a hybrid UNIX socket (CONNECT <port>)")
    ap.add_argument("--vhost", required=True, metavar="SOCK", help="UNIX socket that QEMU connects to")
    ap.add_argument("--uds", required=True, metavar="PATH", help="UNIX socket for host programs; guest connections to port N go to PATH_N")
    ap.add_argument("--cid", type=int, default=3, help="CID of the guest (default 3)")
    ap.add_argument("-v", "--verbose", action="store_true", help="print what happens to stderr")
    a = ap.parse_args(argv)
    t0 = time.monotonic()

    def log(msg):
        if a.verbose:
            print("[vsock %8.3f] %s" % (time.monotonic() - t0, msg), file=sys.stderr, flush=True)

    try:
        b = VsockBackend(a.uds, a.cid, vhost_path=a.vhost, log=log)
    except (OSError, ValueError) as e:
        print("vhost_vsock: %s" % e, file=sys.stderr)
        return 1
    r, w = os.pipe2(os.O_NONBLOCK | os.O_CLOEXEC)
    signal.set_wakeup_fd(w)
    for sig in (signal.SIGINT, signal.SIGTERM):
        signal.signal(sig, lambda *_: b.loop.stop())
    b.loop.add_fd(r, select.EPOLLIN, lambda _ev: os.read(r, 64))
    try:
        b.loop.run()
    finally:
        log("stats: %s" % dict(b.stats))
        b.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
