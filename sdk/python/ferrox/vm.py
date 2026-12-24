"""(53단계) VM 켜기, 명령 돌리기, 기록 보기."""

import collections
import json
import os
import select
import signal as signals
import socket
import subprocess
import sys
import threading
import time

from . import firecracker, images, proto, qemu, state
from .errors import CommandError, FerroxError, ProtocolError, VMError
from .policy import policy_text

PIPE = object()             # popen(stdin=PIPE): 나중에 write()로 넣어요
MAX_OUTPUT = 16 << 20
MAX_AUDIT = 16 << 20
GRACE = 15.0                # timeout을 넘긴 명령의 EXIT를 더 기다려 주는 시간
MAX_LATE = 4 << 20          # 그 시간도 지난 뒤에 더 받아 주는 출력(죽인 명령이 남긴 것은 통로의 버퍼들에 든 만큼이라 이보다 적어요)


class _Busy(Exception):
    pass


class Result:
    """명령 하나의 결과.

    exit_code   끝낸 값(시그널로 죽었거나 시간이 다 됐으면 None)
    signal      죽인 시그널 번호(아니면 None)
    timed_out   timeout이 다 돼서 죽였나요
    stdout, stderr   bytes (max_output을 넘은 뒤는 버리고 truncated=True)
    duration    게스트가 잰 시간(초)
    job, pid    게스트의 작업 번호와 프로세스 번호
    audit       이 작업이 한 일의 커널 기록(dict 목록)
    """

    __slots__ = ("exit_code", "signal", "timed_out", "stdout", "stderr", "duration", "job", "pid", "audit", "truncated", "audit_from", "audit_to")

    def __init__(self):
        self.exit_code = self.signal = self.job = self.pid = self.audit_from = self.audit_to = None
        self.timed_out = self.truncated = False
        self.stdout = self.stderr = b""
        self.duration = 0.0
        self.audit = []

    @property
    def ok(self):
        return self.exit_code == 0

    @property
    def text(self):
        """stdout을 글로(깨진 UTF-8은 U+FFFD)"""
        return self.stdout.decode("utf-8", "replace")

    def to_dict(self):
        import base64

        d = {"exit_code": self.exit_code, "signal": self.signal, "timed_out": self.timed_out}
        for k in ("stdout", "stderr"):
            v = getattr(self, k)
            try:
                d[k] = v.decode("utf-8")
            except UnicodeDecodeError:
                d[k] = v.decode("utf-8", "replace")
                d[k + "_base64"] = base64.b64encode(v).decode()
        d.update(truncated=self.truncated, duration=self.duration, job=self.job, pid=self.pid, audit=self.audit)
        return d

    def to_json(self):
        return proto.dump_json(self.to_dict())

    def __repr__(self):
        how = "timed out" if self.timed_out else "signal %s" % self.signal if self.signal is not None else "exit %s" % self.exit_code
        return "<Result %s, %d bytes out, %d bytes err, %.3f s, job %s>" % (how, len(self.stdout), len(self.stderr), self.duration, self.job)


class Process:
    """도는 중인 명령. `for name, data in p:`로 나오는 대로 읽어요(name은 "stdout"/"stderr").

    닫거나(close) 버리면 게스트 커널이 그 작업의 프로세스를 모두 죽여요.
    """

    def __init__(self, vm, sock, request, stdin, timeout):
        self.vm = vm
        self.sock = sock
        self.result = Result()
        self.job = self.pid = None
        self.finished = False
        self.reader = proto.FrameReader()
        self.events = collections.deque()
        self.out = collections.deque([memoryview(request)])
        self.source = None              # stdin을 읽어 올 곳(파일 번호나 read()가 있는 것)
        self.stdin_open = stdin is not None
        self.error = None
        self.deadline = proto.Deadline(None if timeout is None else timeout + GRACE)
        self.late = 0                   # deadline이 지난 뒤에 받은 바이트
        if stdin is None or stdin is PIPE:
            pass
        elif isinstance(stdin, (bytes, bytearray, memoryview, str)):
            data = stdin.encode() if isinstance(stdin, str) else stdin
            self._queue_stdin(memoryview(data).cast("B"))
            self._queue_eof()
        else:
            self.source = getattr(stdin, "buffer", stdin)       # 글 파일(sys.stdin 등)이면 그 안의 바이트 파일
        sock.setblocking(False)

    # ---- 부르는 쪽이 쓰는 것

    def write(self, data):
        """stdin에 넣어요(popen(stdin=PIPE)일 때). 다 보낼 때까지 기다려요."""
        if not self.stdin_open or self.source is not None:
            raise FerroxError("stdin is not a pipe or already closed")
        self._queue_stdin(memoryview(data).cast("B"))
        self._drain_out()

    def close_stdin(self):
        if self.stdin_open and self.source is None:
            self._queue_eof()
            self._drain_out()

    def signal(self, sig):
        """작업의 모든 프로세스에 시그널을 보내요."""
        if self.finished:
            return
        self.out.append(memoryview(proto.frame(proto.SIGNAL, int(sig).to_bytes(4, "little"))))
        self._drain_out()

    def kill(self):
        self.signal(signals.SIGKILL)

    def __iter__(self):
        while True:
            while self.events:
                yield self.events.popleft()
            if self.finished:
                return
            self._step(None)

    def wait(self):
        """끝날 때까지 기다려요. 남은 출력은 버려요(보려면 먼저 읽으세요)."""
        while not self.finished:
            self._step(None)
            self.events.clear()
        return self.result

    def close(self):
        self.sock.close()
        self.finished = True

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def __del__(self):
        self.sock.close()

    # ---- 안쪽

    def _queue_stdin(self, data):
        for i in range(0, len(data), proto.STDIN_CHUNK):
            part = data[i:i + proto.STDIN_CHUNK]
            self.out.append(memoryview(proto.FRAME.pack(proto.STDIN, 0, 0, len(part))))
            self.out.append(part)

    def _queue_eof(self):
        self.stdin_open = False
        self.source = None
        self.out.append(memoryview(proto.frame(proto.STDIN_EOF)))

    def _drain_out(self):
        while self.out and not self.finished:
            if sum(len(d) for _, d in self.events) > MAX_OUTPUT:
                raise FerroxError("too much unread output; read from the process before writing more")
            self._step(None)

    def _read_source(self):
        src = self.source
        if isinstance(src, int):
            data = os.read(src, proto.STDIN_CHUNK)
        elif hasattr(src, "read1"):
            data = src.read1(proto.STDIN_CHUNK)
        else:
            data = src.read(proto.STDIN_CHUNK)
        if not data:
            return self._queue_eof()
        self._queue_stdin(memoryview(data.encode() if isinstance(data, str) else data))

    def _source_fd(self):
        """기다릴 수 있는 파일 번호(BytesIO처럼 없는 것이면 None). 파이썬 쪽 버퍼에 남은 것은 다음 읽기나 파일 끝에서 함께 나와요."""
        if isinstance(self.source, int):
            return self.source
        try:
            return self.source.fileno()
        except (AttributeError, OSError):
            return None

    def _step(self, timeout):
        """보낼 것을 보내고 온 것을 받아요(한 번)."""
        if self.finished:
            return
        fd = None
        if self.source is not None and not self.out:
            fd = self._source_fd()
            if fd is None:
                self._read_source()         # 기다릴 수 없는 것(BytesIO 등)은 그냥 읽어요
        p = select.poll()
        p.register(self.sock, select.POLLIN | (select.POLLOUT if self.out else 0))
        if fd is not None:
            p.register(fd, select.POLLIN)
        left = self.deadline.left()
        if timeout is not None:
            left = timeout if left is None else min(left, timeout)
        ready = dict(p.poll(None if left is None else left * 1000))
        if not ready:
            if self.deadline.over():
                self.close()
                raise self.vm._dead("the guest did not answer after the command's timeout")
            return
        if fd is not None and ready.get(fd):
            self._read_source()
        ev = ready.get(self.sock.fileno(), 0)
        if ev & select.POLLOUT:
            self._send()
        if ev & (select.POLLIN | select.POLLHUP | select.POLLERR):
            self._recv()

    def _send(self):
        try:
            for _ in range(8):
                if not self.out:
                    return
                batch = [self.out[i] for i in range(min(len(self.out), 16))]
                n = self.sock.sendmsg(batch, [], socket.MSG_NOSIGNAL)
                while n:
                    d = self.out[0]
                    if n >= len(d):
                        n -= len(d)
                        self.out.popleft()
                    else:
                        self.out[0] = d[n:]
                        return
        except BlockingIOError:
            return
        except OSError:
            # 명령이 stdin을 다 읽지 않고 끝났어요. 결과(EXIT)는 아직 읽을 수 있어요.
            self.out.clear()
            self.source = None
            self.stdin_open = False

    def _recv(self):
        try:
            data = self.sock.recv(1 << 18)
        except BlockingIOError:
            return
        except OSError:
            data = b""
        if not data:
            self.close()
            raise self.vm._dead("the connection to the VM was lost before the command finished")
        if self.deadline.over():
            # 부르는 쪽이 천천히 읽었을 수도 있으니 조금은 더 받아요. 끝없이 보내는 게스트에게 붙잡혀 있지는 않아요.
            self.late += len(data)
            if self.late > MAX_LATE:
                self.close()
                raise self.vm._dead("the guest kept sending output after the command's timeout")
        try:
            frames = self.reader.feed(data)
            for kind, body in frames:
                self._frame(kind, body)
        except ProtocolError:
            self.close()
            raise

    def _frame(self, kind, body):
        r = self.result
        if self.finished:
            return
        if kind == proto.STDOUT or kind == proto.STDERR:
            if self.job is None:
                raise ProtocolError("the guest sent output before STARTED")
            if body:
                self.events.append(("stdout" if kind == proto.STDOUT else "stderr", body))
        elif kind == proto.HELLO:
            hello = proto.need_json(body)
            if hello.get("ferrox") != "control" or hello.get("proto") != 1:
                raise ProtocolError("the guest speaks another control protocol: %s" % proto.clean(json.dumps(hello))[:200])
        elif kind == proto.STARTED:
            v = proto.need_json(body)
            self.job = r.job = proto.as_int(v.get("job"), 1)
            self.pid = r.pid = proto.as_int(v.get("pid"), 0)
            r.audit_from = proto.as_int(v.get("audit_from"), 0)
            if r.job is None or r.audit_from is None:
                raise ProtocolError("the guest sent a bad STARTED")
        elif kind == proto.EXIT:
            v = proto.need_json(body)
            r.exit_code = proto.as_int(v.get("code"))
            r.signal = proto.as_int(v.get("signal"), 1, 128)
            r.timed_out = v.get("timed_out") is True
            r.duration = (proto.as_int(v.get("duration_us"), 0) or 0) / 1e6
            r.audit_to = proto.as_int(v.get("audit_to"), 0)
            if self.job is None or (r.exit_code is None and r.signal is None and not r.timed_out):
                raise ProtocolError("the guest sent a bad EXIT")
            self.sock.close()
            self.finished = True
        elif kind == proto.ERROR:
            v = proto.need_json(body)
            self.close()
            raise CommandError(proto.as_text(v.get("error"), 64) or "exec", proto.as_int(v.get("errno")), proto.as_text(v.get("message")))


class VM:
    """켜져 있는 Ferrox VM 하나. VM.start()나 VM.connect()로 만들어요."""

    def __init__(self):
        self.name = None
        self.uds = None
        self.cid = None
        self.dir = None                 # SDK가 켠 VM의 상태 폴더
        self.audit_path = None          # 켜질 때부터의 기록 파일(audit.jsonl)
        self.pid = None                 # supervisor
        self.vm_pid = None              # QEMU
        self.boot_time = None           # 켜기 시작해서 명령을 받을 수 있을 때까지(초)
        self._chan = None
        self._proc = None
        self._chan_buf = b""
        self._exit = None               # VM이 꺼진 까닭
        self._active = False
        self._disk = False
        self._lock = threading.RLock()      # _events와 _dead가 서로 불러요
        self._readers = threading.Semaphore(2)

    # ---------------------------------------------------------------- 켜기와 끄기

    @classmethod
    def start(cls, image="core", kernel=None, initrd=None, root_disk=None, memory="256M", cpus=1, network=False, backend="qemu",
              accel="auto", cmdline="", *, name=None, data_disk=None, root_readonly=False, machine="microvm", audit_log=None,
              audit_limit=1 << 30, extra_args=(), wait=True, boot_timeout=60.0):
        """VM을 켜고 명령을 받을 수 있을 때까지 기다려요. `with VM.start() as vm:`으로 쓰면 끝날 때 꺼요.

        image        "core"(핵심판, 작아요) 또는 "full"(전체판: Python, git, bash ...)
        network      False면 네트워크 카드가 아예 없어요. True면 QEMU의 사용자 네트워크(바깥과 이 컴퓨터의 127.0.0.1에 닿아요!)
        root_disk    램디스크 대신 루트로 쓸 디스크 이미지, data_disk는 /disk
        audit_log    커널 기록을 남길 파일(없으면 VM을 끌 때 함께 지워요). audit_limit바이트를 넘으면 VM을 꺼요.
        부른 프로그램이 죽으면(kill -9여도) VM도 꺼져요.
        """
        t0 = time.monotonic()
        if backend not in ("qemu", "firecracker"):
            raise FerroxError("backend must be 'qemu' or 'firecracker', not %r" % (backend,))
        if machine not in ("microvm", "pc"):
            raise FerroxError("machine must be 'microvm' or 'pc', not %r" % (machine,))
        if not isinstance(cpus, int) or not 1 <= cpus <= 64:
            raise FerroxError("cpus must be between 1 and 64")
        if not isinstance(cmdline, str) or not cmdline.isprintable():
            raise FerroxError("cmdline must be one line of text")
        k, i = images.find(image, kernel, initrd, need_initrd=root_disk is None)
        conf = {"backend": backend, "kernel": k, "initrd": i, "memory": qemu.parse_memory(memory), "cpus": cpus, "network": bool(network),
                "accel": qemu.pick_accel(accel) if backend == "qemu" else "kvm", "cmdline": cmdline, "machine": machine, "cid": 3, "image": image,
                "root_disk": None, "data_disk": None, "root_readonly": bool(root_readonly), "audit_limit": int(audit_limit),
                "extra_args": [str(a) for a in extra_args]}
        for key, path in (("root_disk", root_disk), ("data_disk", data_disk)):
            if path is not None:
                conf[key] = os.path.abspath(os.fspath(path))
                if not os.path.isfile(conf[key]):
                    raise FerroxError("disk image not found: %s" % conf[key])
        conf[backend] = qemu.binary() if backend == "qemu" else firecracker.binary()
        if backend == "firecracker":
            firecracker.config(conf)        # 안 되는 조합이면 여기서 알려 줘요

        self = cls()
        self._disk = bool(root_disk or data_disk)
        d, lock = state.create(name)
        self.dir = d
        self.name = conf["name"] = os.path.basename(d)
        self.uds = os.path.join(d, "v.sock")
        self.audit_path = os.path.abspath(os.fspath(audit_log)) if audit_log else os.path.join(d, "audit.jsonl")
        conf["dir"], conf["audit_path"] = d, self.audit_path
        try:
            ours, theirs = socket.socketpair()
            with theirs:
                self._proc = subprocess.Popen(
                    [sys.executable, "-I", "-S", os.path.join(os.path.dirname(os.path.abspath(__file__)), "supervisor.py"), str(theirs.fileno()), str(lock)],
                    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, pass_fds=[theirs.fileno(), lock], start_new_session=True, cwd="/")
        except BaseException:
            state.remove(d)
            raise
        finally:
            os.close(lock)              # 이제 supervisor만 자물쇠를 잡고 있어요
        self._chan = ours
        try:
            ours.sendall(json.dumps(conf).encode() + b"\n")
            self._events(until="up", timeout=20)
            if wait:
                self.wait_ready(boot_timeout)
                self.boot_time = time.monotonic() - t0
        except BaseException:
            self.stop(sync=False)
            raise
        return self

    @classmethod
    def connect(cls, uds=None, cid=None, *, audit_path=None):
        """남이 켠 VM에 붙어요: uds는 하이브리드 vsock 소켓(Firecracker의 uds_path 등), cid는 호스트의 AF_VSOCK(vhost-vsock)."""
        if (uds is None) == (cid is None):
            raise FerroxError("give either uds or cid")
        self = cls()
        self.uds = os.path.abspath(os.fspath(uds)) if uds is not None else None
        self.cid = cid
        self.audit_path = audit_path
        return self

    @classmethod
    def attach(cls, name):
        """`ferrox up`으로 켜 둔 VM에 이름으로 붙어요."""
        d = state.vm_dir(name)
        if not os.path.isdir(d) or state.running(d) is not True:
            raise FerroxError("no running VM named '%s'" % name)
        v = state.info(d)
        self = cls.connect(os.path.join(d, "v.sock"), audit_path=v.get("audit_path"))
        self.name, self.dir, self.pid, self.vm_pid, self._disk = name, d, v.get("pid"), v.get("vm_pid"), bool(v.get("disk"))
        return self

    def detach(self):
        """이 프로그램이 끝나도 VM이 계속 돌게 떼어 놔요(이름을 주고 켠 VM만). 끄려면 `ferrox down 이름`."""
        if self._chan is None or self.name.startswith("run-"):
            raise FerroxError("only a named VM that this program started can be detached")
        self._chan.sendall(b'{"cmd":"detach"}\n')
        self._events(until="detached", timeout=10)
        self._chan.close()
        self._chan = None
        self._proc.returncode = 0       # 기다리지 않을 자식이에요(좀비 경고를 막아요)

    def wait_ready(self, timeout=60.0):
        """게스트 커널이 명령을 받을 수 있을 때까지 기다려요."""
        end = proto.Deadline(timeout)
        while True:
            try:
                left = end.left()
                s = self._open(proto.PORT_CONTROL, 5.0 if left is None else max(0.05, min(5.0, left)))
                with s:
                    if s.recv(1) == bytes([proto.HELLO]):       # HELLO의 첫 글자
                        return self
            except (proto.NotReady, socket.timeout, ConnectionError):
                pass
            self._check()
            if end.over():
                raise self._dead("the VM did not become ready in %g seconds" % timeout)
            if self._chan is not None and not self._active:
                self._events(until="active", timeout=min(1.0, end.left()), quiet=True)
            else:
                time.sleep(0.01)

    def stop(self, sync=True):
        """VM을 꺼요. 여러 번 불러도 돼요. SDK가 켠 VM의 상태 폴더도 지워요(audit_log로 준 파일은 남아요)."""
        if self._chan is None:
            return
        if sync and self._disk and self._exit is None:
            try:
                self.run(["sync"], timeout=10, audit=False)     # 디스크에 쓴 것이 이미지에 남게
            except FerroxError:
                pass
        chan, self._chan = self._chan, None
        try:
            chan.sendall(b'{"cmd":"stop"}\n')
        except OSError:
            pass
        try:
            self._proc.wait(10)
        except subprocess.TimeoutExpired:
            self._proc.kill()               # QEMU는 supervisor가 죽으면 커널이 함께 죽여요
            self._proc.wait()
        chan.close()
        if os.path.isdir(self.dir):         # supervisor가 스스로 치우지 못했어요
            state.remove(self.dir)
        self._exit = self._exit or "the VM was stopped"

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.stop()

    def __repr__(self):
        return "<VM %s>" % (self.name or self.uds or "cid %s" % self.cid)

    # ---------------------------------------------------------------- supervisor의 소식

    def _events(self, until=None, timeout=0.0, quiet=False):
        """supervisor가 보낸 소식을 읽어요. until이 오면 True, 시간이 다 되면 False(quiet) 또는 VMError."""
        end = proto.Deadline(timeout)
        with self._lock:
            chan = self._chan           # 다른 스레드가 stop()을 불러도 이 번호로 끝까지 봐요
            while True:
                while b"\n" in self._chan_buf:
                    line, _, self._chan_buf = self._chan_buf.partition(b"\n")
                    m = json.loads(line)
                    ev = m.get("ev")
                    if ev == "up":
                        self.pid, self.vm_pid = m["pid"], m["vm_pid"]
                    elif ev == "active":
                        self._active = True
                    elif ev == "error":
                        self._exit = m["message"]
                        raise VMError("cannot start the VM: %s" % m["message"], self.console_tail())
                    elif ev == "exit":
                        self._exit = m["reason"] + (": " + proto.clean(m["stderr"]).strip() if m["stderr"] and m["code"] else "")
                        if until and until != "exit":
                            raise self._dead("the VM stopped early")
                    if ev == until:
                        return True
                if chan is None or chan.fileno() < 0:
                    return False
                r, _, _ = select.select([chan], [], [], end.left())
                if not r:
                    if until and not quiet:
                        raise self._dead("the VM supervisor does not answer")
                    return False
                try:
                    data = chan.recv(65536)
                except OSError:
                    data = b""
                if not data:
                    self._exit = self._exit or "the VM supervisor died"
                    if until:
                        raise self._dead("the VM stopped")
                    return False
                self._chan_buf += data

    def _check(self):
        """VM이 이미 꺼졌으면 VMError"""
        if self._chan is not None and self._exit is None:
            self._events()
        if self._exit is not None:
            raise self._dead("the VM is not running")

    def _dead(self, message):
        """message에 VM이 꺼진 까닭과 콘솔 끝부분을 붙인 VMError를 만들어요."""
        # 연결이 끊긴 것이 VM이 꺼졌다는 소식보다 먼저 보일 수 있어서 잠깐 기다려 봐요
        if self._chan is not None and self._exit is None:
            self._events(until="exit", timeout=0.3, quiet=True)
        elif self._chan is None and self._exit is None and self.dir:
            end = proto.Deadline(0.3)
            while state.running(self.dir) and not end.over():
                time.sleep(0.02)
            if not state.running(self.dir):
                self._exit = state.info(self.dir).get("reason") or "the VM was stopped"
        if self._exit:
            message += " (%s)" % self._exit
        return VMError(message, self.console_tail())

    def console_tail(self, size=4096):
        """시리얼 콘솔의 끝부분(게스트가 쓴 글이에요. 제어 글자는 눈에 보이게 바꿨어요)"""
        if not self.dir:
            return ""
        return proto.clean(state.tail(os.path.join(self.dir, "console.log"), size).decode("utf-8", "replace"))

    def _open(self, port, timeout=10.0):
        if self.cid is not None:
            return proto.connect_vsock(self.cid, port, timeout)
        return proto.connect_uds(self.uds, port, timeout)

    # ---------------------------------------------------------------- 명령

    def popen(self, argv, *, user=None, cwd=None, env=None, stdin=None, timeout=None, policy=None, policy_name=None, kill_left=False):
        """명령을 시작하고 Process를 돌려줘요(시작하지 못하면 바로 CommandError). 인자는 run()과 같아요. stdin=PIPE면 p.write()로 넣어요."""
        texts = [] if policy is None else [policy_text(p) for p in (policy if isinstance(policy, (list, tuple)) else [policy])]
        names = [] if policy_name is None else list(policy_name) if isinstance(policy_name, (list, tuple)) else [policy_name]
        flags = (proto.FLAG_STDIN if stdin is not None else 0) | (proto.FLAG_KILL_LEFT if kill_left else 0)
        req = proto.pack_exec(argv, env, cwd, user, names, texts, timeout, flags)
        try:
            s = self._open(proto.PORT_CONTROL)
        except proto.NotReady as e:
            self._check()
            raise self._dead(str(e)) from None
        p = Process(self, s, req, stdin, timeout)
        try:
            while p.job is None:
                p._step(None)
        except BaseException:
            p.close()
            raise
        return p

    def run(self, argv, *, user=None, cwd=None, env=None, stdin=None, timeout=None, policy=None, policy_name=None, max_output=MAX_OUTPUT,
            audit=True, on_stdout=None, on_stderr=None, kill_left=False):
        """명령을 돌리고 끝날 때까지 기다려 Result를 돌려줘요.

        argv         ["ls", "-l"] 같은 목록, 또는 "ls -l | wc" 같은 글(게스트의 /bin/sh가 읽어요)
        user         이름이나 번호(기본 root)     cwd  절대 경로     env  {"이름": "값"} (기본 환경에 더해요)
        stdin        bytes, str, 파일, 파일 번호(없으면 /dev/null)
        timeout      초. 넘으면 게스트 커널이 그 작업의 프로세스를 모두 죽이고 timed_out=True
        policy       Policy, 정책 글, 호스트의 정책 파일 경로, 또는 그 목록(겹겹이 붙어요)
        policy_name  게스트의 /etc/ferrox/policy/<이름>.policy
        max_output   stdout+stderr를 이만큼까지만 모아요(나머지는 읽어서 버리고 truncated=True)
        on_stdout, on_stderr   나오는 대로 부를 함수(bytes 하나를 받아요)
        kill_left    명령이 끝날 때 남은 뒤 프로세스도 죽여요
        명령이 시작되지 못하면 CommandError, VM이 꺼지면 VMError예요. 끝낸 값이 0이 아닌 것은 예외가 아니에요.
        """
        out = {"stdout": bytearray(), "stderr": bytearray()}    # 한 글자씩 와도 max_output만큼만 자리를 써요
        calls = {"stdout": on_stdout, "stderr": on_stderr}
        room = max_output
        with self.popen(argv, user=user, cwd=cwd, env=env, stdin=stdin, timeout=timeout, policy=policy, policy_name=policy_name, kill_left=kill_left) as p:
            for name, data in p:
                if calls[name]:
                    calls[name](data)
                if len(data) > room:
                    p.result.truncated = True
                    data = data[:room]
                out[name] += data
                room -= len(data)
            r = p.result
        r.stdout, r.stderr = bytes(out["stdout"]), bytes(out["stderr"])
        if audit:
            r.audit = self._job_audit(r)
        return r

    def write_file(self, path, data, *, mode=None, user=None):
        """게스트의 파일에 써요(있으면 덮어써요). mode는 0o644 같은 권한이에요."""
        # 경로는 글로 이어 붙이지 않고 인자로 줘요. 그래서 빈칸, 따옴표, $가 있어도 경로일 뿐이에요.
        script = 'cat > "$1" || exit 1; [ -z "$2" ] || exec chmod "$2" "$1"'
        r = self.run(["/bin/sh", "-c", script, "sh", self._guest_path(path), "" if mode is None else "%o" % mode],
                     stdin=data if isinstance(data, (bytes, bytearray, memoryview, str)) or data is None else data, user=user, audit=False)
        self._file_error(r, path)

    def read_file(self, path, *, user=None, max_size=MAX_OUTPUT):
        """게스트의 파일을 읽어 bytes로 돌려줘요. max_size보다 크면 FerroxError예요."""
        r = self.run(["/bin/sh", "-c", 'exec cat < "$1"', "sh", self._guest_path(path)], user=user, max_output=max_size + 1, audit=False)
        if r.truncated or len(r.stdout) > max_size:
            raise FerroxError("%s is larger than %d bytes" % (path, max_size))
        self._file_error(r, path)
        return r.stdout

    @staticmethod
    def _guest_path(path):
        path = os.fspath(path)
        if not (path.startswith("/") if isinstance(path, str) else path.startswith(b"/")):
            raise ValueError("guest path must be absolute: %r" % (path,))
        return path

    @staticmethod
    def _file_error(r, path):
        if not r.ok:
            why = proto.clean(r.stderr[:500].decode("utf-8", "replace")).strip().rpartition("sh: ")[2]
            raise FerroxError("%s: %s" % (path, why or repr(r)))

    # ---------------------------------------------------------------- 커널 기록

    def _job_audit(self, r):
        """작업 하나의 기록 [audit_from, audit_to)"""
        if r.job is None or r.audit_to is None:
            return []
        out, size = [], 0
        for raw, d in self._audit_raw(r.audit_from, r.job, False):
            seq = proto.as_int(d.get("seq"), 0)
            if seq is not None and seq >= r.audit_to:
                break
            # 깨진 줄(raw가 없어요)과 빈 줄도 자리를 써요. 게스트가 그런 줄만 끝없이 보내도 여기서 멈춰요.
            size += 100 + len(d.get("raw", "") if raw is None else raw)
            if size > MAX_AUDIT:
                out.append({"ev": "cut", "src": "host"})
                break
            out.append(d)
        return out

    def audit(self, *, follow=False, since=0, job=None):
        """커널 기록을 하나씩(dict) 내줘요. follow=True면 새 기록을 계속 기다려요(멈추려면 for를 빠져나오세요).

        게스트의 버퍼(256 KiB)에서 이미 밀려난 줄은 supervisor가 적어 둔 파일에서 채워요. 그것도 없으면 {"ev":"lost"}가 나와요.
        """
        for _raw, d in self._audit_raw(since, job or 0, follow):
            yield d

    def _audit_raw(self, since, job, follow):
        """기록 읽기 자리는 VM에 4개뿐이에요(하나는 supervisor가 써요). 차 있으면 잠깐 기다렸다 다시 해요."""
        end = proto.Deadline(20.0)
        delay = 0.005
        while True:
            try:
                if follow:
                    yield from self._audit_once(since, job, True)
                else:
                    with self._readers:             # 여러 스레드가 한꺼번에 끝나도 자리를 다투지 않게
                        yield from self._audit_once(since, job, False)
                return
            except _Busy:
                if end.over():
                    raise FerroxError("too many programs are reading the audit log of this VM") from None
                time.sleep(delay)
                delay = min(delay * 2, 0.1)

    def _audit_once(self, since, job, follow):
        try:
            s = self._open(proto.PORT_AUDIT)
        except proto.NotReady as e:
            self._check()
            raise self._dead(str(e)) from None
        with s:
            s.settimeout(None if follow else 30.0)
            try:
                s.sendall(proto.audit_request(since, job, follow))
            except OSError:
                pass                                # 묻기도 전에 거절하고 끊었어요. 까닭은 아래에서 읽혀요.
            lines = proto.LineReader()
            while True:
                try:
                    data = s.recv(1 << 18)
                except socket.timeout:
                    raise self._dead("the guest stopped sending the audit log") from None
                except OSError:
                    data = b""
                if not data:
                    return
                for raw, d in lines.feed(data):
                    if d.get("ev") == "error" and "seq" not in d:
                        if d.get("error") == "busy":
                            raise _Busy
                        raise FerroxError("the guest refused to send the audit log: %s" % proto.as_text(d.get("message")))
                    if d.get("ev") == "lost" and "seq" not in d and self.audit_path:
                        a, b = proto.as_int(d.get("from"), 0), proto.as_int(d.get("to"), 0)
                        if a is not None and b is not None:
                            yield from self._from_file(a, b, job, (raw, d))
                            continue
                    yield raw, d

    def _from_file(self, a, b, job, lost):
        """게스트가 잃어버린 [a, b)를 우리가 적어 둔 파일에서 찾아요. 빠진 것이 있으면 lost 줄을 그대로 내줘요."""
        want = a
        found = []
        for raw, d in read_log(self.audit_path, a):
            seq = proto.as_int(d.get("seq"), 0)
            if seq is None or seq < a:
                continue
            if seq >= b or seq != want:
                break
            want += 1
            if not job or d.get("job") == job:
                found.append((raw, d))
        if want < b:
            yield lost
        yield from found


def _seek_log(f, seq):
    """번호가 seq인 줄보다 조금 앞으로 가요. 줄은 번호 순서라 반씩 좁혀 찾아요(기록이 1 GiB여도 다 읽지 않게)."""
    lo, hi = 0, f.seek(0, os.SEEK_END)
    while hi - lo > 4 * proto.MAX_LINE:
        mid = (lo + hi) // 2
        f.seek(mid)
        f.readline(2 * proto.MAX_LINE)          # 중간부터 읽힌 줄은 버려요
        at = None
        for _ in range(8):                      # 우리가 덧붙인, 번호 없는 줄은 건너뛰어요
            at = proto.as_int((proto.parse_json(f.readline(2 * proto.MAX_LINE)) or {}).get("seq"), 0)
            if at is not None:
                break
        if at is not None and at < seq:
            lo = mid
        else:
            hi = mid
    f.seek(lo)
    if lo:
        f.readline(2 * proto.MAX_LINE)


def read_log(path, since=0):
    """audit.jsonl을 한 줄씩 (줄, dict)로 읽어요. since를 주면 그 번호보다 조금 앞에서 시작해요."""
    try:
        f = open(path, "rb")
    except OSError:
        return
    with f:
        if since:
            _seek_log(f, since)
        lines = proto.LineReader()
        while True:
            data = f.read(1 << 18)
            if not data:
                return
            yield from lines.feed(data)
