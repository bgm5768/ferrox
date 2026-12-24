"""(53단계) VM 하나를 지키는 프로세스. SDK와 CLI가 띄워요(직접 부를 일은 없어요).

하는 일(스레드 하나, epoll 하나):
  - vsock 백엔드(vhost_vsock.py)와 QEMU를 함께 돌려요. Firecracker면 백엔드는 Firecracker가 해요.
  - 게스트가 켜지자마자 audit 포트(1001)에 붙어 커널 기록을 audit.jsonl에 계속 적어요. 번호(seq)가 빠지면 그것도 적어요.
  - 시리얼 콘솔을 console.log에 적어요(크기 한도가 있어서, 게스트가 쏟아 내도 호스트 디스크를 채우지 못해요).
  - 부른 프로그램이 죽으면(파이프가 닫히면) VM도 끄고 파일을 지워요. `ferrox up`은 떼어 놓은(detach) 뒤 down까지 살아 있어요.
  - 이 프로세스가 죽으면 커널이 QEMU도 죽여요(PR_SET_PDEATHSIG).

부른 쪽과는 소켓 하나(--chan)로 JSON 줄을 주고받아요:
  받는 것: 설정 한 줄, {"cmd":"detach"}, {"cmd":"stop"}, 닫힘
  보내는 것: {"ev":"up"}, {"ev":"active"}(게스트가 vsock 장치를 켰어요), {"ev":"error"}, {"ev":"exit"}
"""

import json
import os
import resource
import select
import signal
import socket
import subprocess
import sys
import time

if __package__ in (None, ""):       # python -I supervisor.py로 바로 실행했을 때
    sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    __package__ = "ferrox"

from . import proto, state  # noqa: E402
from .errors import FerroxError  # noqa: E402
from .vhost_vsock import Loop, UnixPath, VsockBackend, peer_ok  # noqa: E402

CONSOLE_MAX = 8 << 20
STDERR_MAX = 64 << 10
PR_SET_PDEATHSIG = 1


def die_with_parent():
    """fork와 exec 사이에서: 부모(supervisor)가 죽으면 나도 죽게 해요."""
    import ctypes

    libc = ctypes.CDLL(None, use_errno=True)
    me = os.getpid()

    def setup():
        libc.prctl(PR_SET_PDEATHSIG, signal.SIGKILL, 0, 0, 0)
        if os.getppid() != me:      # 부탁하기 전에 이미 죽었어요
            os._exit(1)

    return setup


def write_all(f, data):
    """디스크가 거의 찼을 때 일부만 쓰이는 일이 있어서, 다 쓰거나 오류가 날 때까지 써요."""
    data = memoryview(data)
    while data:
        data = data[f.write(data):]


class ConsoleLog:
    """콘솔 글을 적는 파일. 다 차면 .1로 넘기고 새로 시작해요(가장 많아야 한도의 두 배)."""

    def __init__(self, path, limit=CONSOLE_MAX):
        self.path, self.limit = path, limit
        self.size = 0
        self.f = self._open()

    def _open(self):
        fd = os.open(self.path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_CLOEXEC | os.O_NOFOLLOW, 0o600)
        return os.fdopen(fd, "wb", 0)

    def write(self, data):
        if self.size + len(data) > self.limit:
            self.f.close()
            os.replace(self.path, self.path + ".1")
            self.f = self._open()
            self.size = 0
        write_all(self.f, data)
        self.size += len(data)


class AuditLog:
    """audit 포트를 따라 읽어 파일에 적어요. 줄은 게스트 커널이 쓴 그대로, 우리가 덧붙이는 줄에는 "src":"host"가 있어요."""

    def __init__(self, loop, uds, path, limit, full):
        self.loop, self.uds, self.limit, self.full = loop, uds, limit, full
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_CLOEXEC | os.O_NOFOLLOW, 0o600)
        self.f = os.fdopen(fd, "wb", 0)
        self.size = 0
        self.next = 0               # 다음에 와야 하는 seq
        self.lost = 0
        self.gaps = 0
        self.sock = None
        self.lines = None
        self.head = None            # OK 줄을 기다리는 중이면 그 앞부분
        self.wanted = False
        self.delay = 0.01
        self.done = None            # 마지막으로 마저 받기(finish)가 끝나면 부를 함수
        self.closed = False
        self.refused = False        # 기록 읽기 자리가 차서 거절당했어요(다시 해 봐요)

    def want(self, on):
        self.wanted = on
        self.delay = 0.01
        if on and self.sock is None:
            self._connect()

    def _connect(self):
        if self.sock is not None or not self.wanted or self.closed:
            return
        s = None
        try:
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM | socket.SOCK_NONBLOCK | socket.SOCK_CLOEXEC)
            with UnixPath(self.uds) as p:
                s.connect(p)
            if not peer_ok(s):
                raise OSError("listener belongs to another user")
            s.send(b"CONNECT %d\n" % proto.PORT_AUDIT)
        except OSError:
            if s is not None:
                s.close()
            return self._retry()
        self.sock, self.head, self.lines = s, b"", proto.LineReader()
        self.loop.add_fd(s.fileno(), select.EPOLLIN, self._event)

    def _retry(self):
        if self.done:
            return self.done(False)
        if self.wanted and not self.closed:
            self.loop.call_later(self.delay, self._connect)
            self.delay = min(self.delay * 2, 0.2)

    def _drop(self):
        if self.sock is not None:
            self.loop.del_fd(self.sock.fileno())
            self.loop.bury(self.sock)
            self.sock = None

    def _event(self, _ev):
        try:
            data = self.sock.recv(1 << 18)
        except BlockingIOError:
            return
        except OSError:
            data = b""
        if not data:
            ok = self.head is None
            self._drop()
            if self.refused:
                self.refused = False
                self.loop.call_later(0.02, self._connect)
                return
            if self.done:
                return self.done(ok)
            return self._retry()
        if self.head is not None:
            self.head += data
            line, nl, data = self.head.partition(b"\n")
            if not nl:
                if len(self.head) > 32:
                    self._drop()
                    self._retry()
                return
            if not line.startswith(b"OK "):
                self._drop()
                return self._retry()
            self.head = None
            try:
                self.sock.send(proto.audit_request(self.next, 0, follow=self.done is None))
            except OSError:
                pass                        # 자리가 없어 벌써 끊었어요. 까닭은 다음 읽기에 있어요.
            if not data:
                return
        self.delay = 0.01
        out = []
        for raw, d in self.lines.feed(data):
            self._line(raw, d, out)
        self._write(b"".join(out))

    def _host(self, out, **kw):
        kw["src"] = "host"
        out.append(json.dumps(kw).encode() + b"\n")

    def _line(self, raw, d, out):
        seq = proto.as_int(d.get("seq"), 0)
        if seq is None:
            if d.get("ev") == "error":
                self.refused = True
                return
            if d.get("ev") == "lost":
                a, b = proto.as_int(d.get("from"), 0), proto.as_int(d.get("to"), 0)
                if a is not None and b is not None and b > self.next:
                    self.lost += b - self.next
                    self.next = b
        elif seq < self.next:
            return                          # 다시 붙었을 때 겹친 줄
        else:
            if seq != self.next:
                self.gaps += 1
                self._host(out, ev="gap", **{"from": self.next, "to": seq})
            self.next = seq + 1
        if raw is None:
            raw = json.dumps(d).encode()
        else:
            try:
                raw.decode()
            except UnicodeDecodeError:
                raw = json.dumps(d).encode()
        out.append(raw + b"\n")

    def _write(self, data):
        if not data or self.closed:
            return
        if self.size + len(data) > self.limit:
            # 기록을 버리느니 VM을 꺼요. 안 그러면 게스트가 기록을 넘치게 해서 숨을 수 있어요.
            out = []
            self._host(out, ev="log-full", limit=self.limit)
            try:
                write_all(self.f, out[0])
            except OSError:
                pass
            self.closed = True
            self._drop()
            return self.full("the audit log reached its limit (%d MiB)" % (self.limit >> 20))
        try:
            write_all(self.f, data)
        except OSError as e:                # 호스트 디스크가 찼어요. 기록 없이 도는 VM은 두지 않아요.
            self.closed = True
            self._drop()
            return self.full("cannot write the audit log: %s" % e.strerror)
        self.size += len(data)

    def finish(self, done):
        """끄기 전에: 지금까지의 기록을 마저 받아요(따라 읽기를 끊고, '지금까지'만 달라고 새로 물어요)."""
        self._drop()
        self.done = done
        self._connect()

    def end(self, complete):
        if not self.closed:
            out = []
            self._host(out, ev="end", complete=bool(complete), next=self.next, lost=self.lost, gaps=self.gaps)
            self._write(b"".join(out))
            self.closed = True
        self._drop()
        self.f.close()


class Supervisor:
    def __init__(self, chan, lock_fd):
        self.chan = chan
        self.lock_fd = lock_fd      # 살아 있는 동안 잡고 있어요(다른 프로그램이 이걸로 우리가 살아 있는지 봐요)
        self.buf = b""
        self.loop = Loop()
        self.backend = None
        self.vm = None              # QEMU 또는 Firecracker
        self.audit = None
        self.console = None
        self.stderr = b""
        self.reason = None
        self.persist = False
        self.stopping = False
        self.dir = None
        self.was_active = False

    # ---- 부른 쪽과의 통로

    def tell(self, **kw):
        if self.chan is None:
            return
        try:
            self.chan.sendall(json.dumps(kw).encode() + b"\n")
        except OSError:
            self._lost_owner()

    def _lost_owner(self):
        if self.chan is not None:
            self.loop.del_fd(self.chan.fileno())
            self.chan.close()
            self.chan = None
        if not self.persist:
            self.stop("owner is gone")

    def _chan_event(self, _ev):
        try:
            data = self.chan.recv(65536)
        except BlockingIOError:
            return
        except OSError:
            data = b""
        if not data:
            return self._lost_owner()
        self.buf += data
        while b"\n" in self.buf and self.chan is not None:
            line, _, self.buf = self.buf.partition(b"\n")
            cmd = json.loads(line).get("cmd")
            if cmd == "stop":
                self.stop("stopped")
            elif cmd == "detach":
                self.persist = True
                self._save()
                self.tell(ev="detached")

    def read_config(self):
        while b"\n" not in self.buf:
            data = self.chan.recv(65536)
            if not data:
                raise EOFError
            self.buf += data
        line, _, self.buf = self.buf.partition(b"\n")
        return json.loads(line)

    # ---- 켜기

    def start(self, conf):
        self.conf = conf
        self.dir = conf["dir"]
        self.uds = os.path.join(self.dir, "v.sock")
        self.console = ConsoleLog(os.path.join(self.dir, "console.log"))
        self.audit = AuditLog(self.loop, self.uds, conf["audit_path"], conf["audit_limit"], self._overflow)
        fds = []
        if conf["backend"] == "qemu":
            from . import qemu

            ours, theirs = socket.socketpair()
            self.backend = VsockBackend(self.uds, conf["cid"], vhost_sock=ours, loop=self.loop, log=self._log)
            self.backend.on_active = self._active
            cmd = qemu.command(conf, theirs.fileno())
            fds = [theirs]
        else:
            from . import firecracker

            firecracker.write_config(conf, os.path.join(self.dir, "fc.json"))
            cmd = firecracker.command(conf)
        self.vm = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=self.dir,
                                   pass_fds=[f.fileno() for f in fds], start_new_session=True, preexec_fn=die_with_parent())
        for f in fds:
            f.close()
        if conf["backend"] != "qemu":
            self._active(True)
        for f, h in ((self.vm.stdout, self._console_event), (self.vm.stderr, self._stderr_event)):
            os.set_blocking(f.fileno(), False)
            self.loop.add_fd(f.fileno(), select.EPOLLIN, h)
        self.pidfd = os.pidfd_open(self.vm.pid)
        self.loop.add_fd(self.pidfd, select.EPOLLIN, lambda _ev: self._vm_exit())
        self.chan.setblocking(False)
        self.loop.add_fd(self.chan.fileno(), select.EPOLLIN, self._chan_event)
        self.created = time.time()
        self._save()
        self.tell(ev="up", pid=os.getpid(), vm_pid=self.vm.pid)

    def _log(self, msg):
        self._console(b"[ferrox-sdk] " + msg.encode() + b"\n")

    def _save(self):
        c = self.conf
        v = {"pid": os.getpid(), "vm_pid": self.vm.pid, "name": c["name"], "persist": self.persist, "created": self.created, "backend": c["backend"],
             "memory": c["memory"], "cpus": c["cpus"], "image": c["image"], "network": c["network"], "disk": bool(c["root_disk"] or c["data_disk"]),
             "audit_path": c["audit_path"], "reason": self.reason}
        tmp = os.path.join(self.dir, "vm.json.new")
        with open(tmp, "w") as f:
            json.dump(v, f)
        os.replace(tmp, os.path.join(self.dir, "vm.json"))

    def _active(self, on):
        self.audit.want(on)
        if on and not self.was_active:
            self.was_active = True          # 게스트가 장치를 껐다 켰다 해도 소식은 한 번만
            self.tell(ev="active")

    # ---- 도는 동안

    def _console(self, data):
        try:
            self.console.write(data)
        except OSError:
            pass                    # 콘솔은 도움말일 뿐이라 디스크가 차도 VM은 계속 돌아요

    def _console_event(self, _ev):
        self._pipe(self.vm.stdout, self._console)

    def _stderr_event(self, _ev):
        def keep(data):
            self.stderr = (self.stderr + data)[-STDERR_MAX:]
        self._pipe(self.vm.stderr, keep)

    def _pipe(self, f, sink):
        try:
            data = os.read(f.fileno(), 65536)
        except BlockingIOError:
            return
        if data:
            return sink(data)
        self.loop.del_fd(f.fileno())

    def _vm_exit(self):
        """VM이 스스로 꺼졌거나(poweroff) 우리가 껐어요."""
        self.loop.del_fd(self.pidfd)
        code = self.vm.wait()
        for f, h in ((self.vm.stdout, self._console_event), (self.vm.stderr, self._stderr_event)):
            while f.fileno() in self.loop.handlers:     # 파이프에 남은 글까지 읽어요
                r, _, _ = select.select([f], [], [], 0)
                if not r:
                    break
                h(0)
        if self.reason is None:
            self.reason = "the VM powered off" if code == 0 else "the VM exited with status %d" % code
            self.audit.end(False)
        self.tell(ev="exit", code=code, reason=self.reason, stderr=self.stderr[-2000:].decode("utf-8", "replace"))
        self.vm = None
        if self.persist or self.chan is None or self.stopping:
            self.loop.stop()

    def stop(self, reason):
        """기록을 마저 받고 VM을 꺼요. 게스트가 답하지 않아도 1초 뒤에는 꺼요."""
        if self.stopping:
            return
        self.stopping = True
        if self.reason is None:
            self.reason = reason
        if self.vm is None:
            return self.loop.stop()

        def kill(complete):
            if self.audit.done is None:
                return
            self.audit.done = None
            self.audit.end(complete)
            self.vm.terminate()
            self.loop.call_later(2.0, self._kill)

        self.loop.call_later(1.0, kill, False)
        if self.audit.closed or not self.audit.wanted:
            self.audit.done = kill
            kill(False)
        else:
            self.audit.finish(kill)

    def _overflow(self, reason):
        """기록을 더 적을 수 없어요. VM을 끄되, 볼 수 있게 상태 폴더는 VM이 스스로 꺼졌을 때처럼 둬요."""
        if self.reason is None:
            self.reason = reason
        self._kill()

    def _kill(self):
        if self.vm is not None:
            self.vm.kill()

    def run(self):
        r, w = os.pipe2(os.O_NONBLOCK | os.O_CLOEXEC)
        signal.set_wakeup_fd(w)
        for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
            signal.signal(sig, lambda *_: None)

        def on_signal(_ev):
            os.read(r, 64)
            self.stop("stopped")

        self.loop.add_fd(r, select.EPOLLIN, on_signal)
        self.loop.run()
        # VM이 끝났어요. 떼어 놓은 VM이 스스로 꺼졌으면 기록을 남겨 두고, 아니면 모두 지워요.
        if self.backend:
            self.backend.close()
        if self.persist and not self.stopping:
            self._save_stopped()
        else:
            state.remove(self.dir)

    def _save_stopped(self):
        try:
            with open(os.path.join(self.dir, "vm.json")) as f:
                v = json.load(f)
            v["reason"] = self.reason
            v["stopped"] = time.time()
            tmp = os.path.join(self.dir, "vm.json.new")
            with open(tmp, "w") as f:
                json.dump(v, f)
            os.replace(tmp, os.path.join(self.dir, "vm.json"))
        except (OSError, ValueError):
            pass


def main():
    os.umask(0o077)
    try:                            # 연결마다 파일 번호가 하나씩 들어요. 허락된 만큼 늘려 둬요.
        hard = resource.getrlimit(resource.RLIMIT_NOFILE)[1]
        resource.setrlimit(resource.RLIMIT_NOFILE, (hard if hard != resource.RLIM_INFINITY else 65536, hard))
    except (OSError, ValueError):
        pass
    chan = socket.socket(fileno=int(sys.argv[1]))
    lock_fd = int(sys.argv[2])
    for fd in (chan.fileno(), lock_fd):
        os.set_inheritable(fd, False)
    s = Supervisor(chan, lock_fd)
    try:
        conf = s.read_config()
    except (EOFError, ValueError):
        return 1
    try:
        s.start(conf)
    except (OSError, FerroxError, ValueError) as e:
        s.tell(ev="error", message=str(e))
        if s.vm is not None:
            s.vm.kill()
            s.vm.wait()
        if s.backend:
            s.backend.close()
        state.remove(conf["dir"])
        return 1
    try:
        s.run()
    except BaseException as e:
        # 우리 잘못이에요. VM을 남기지 않고, 까닭을 콘솔 기록과 부른 쪽에 남겨요.
        s._log("supervisor failed: %r" % e)
        s.tell(ev="error", message="supervisor failed: %r" % e)
        if s.vm is not None:
            s.vm.kill()
            s.vm.wait()
        raise
    return 0


if __name__ == "__main__":
    sys.exit(main())
