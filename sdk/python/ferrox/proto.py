"""(53단계) 게스트 커널과 주고받는 약속(control 포트 1000, audit 포트 1001).

게스트에서 온 것은 모두 믿지 않아요: 프레임 길이, JSON 모양, 숫자까지 검사하고 이상하면 ProtocolError예요.
"""

import json
import re
import socket
import struct
import time

from .errors import FerroxError, ProtocolError
from .vhost_vsock import UnixPath, peer_ok

PORT_CONTROL, PORT_AUDIT = 1000, 1001
HELLO, STARTED, STDOUT, STDERR, EXIT, ERROR = 1, 2, 3, 4, 5, 6
EXEC, STDIN, STDIN_EOF, SIGNAL = 0x10, 0x11, 0x12, 0x13
T_ARG, T_ENV, T_CWD, T_USER, T_POLICY_NAME, T_POLICY_TEXT, T_TIMEOUT_MS, T_FLAGS = range(1, 9)
FLAG_STDIN, FLAG_KILL_LEFT = 1, 2

MAX_FRAME = 65536
MAX_EXEC = 262144
MAX_LAYERS = 8
STDIN_CHUNK = 32768
MAX_LINE = 65536            # 기록 한 줄

FRAME = struct.Struct("<BBHI")
AUDIT_MAGIC = b"FXA1"


class NotReady(FerroxError):
    """그 포트를 아직 아무도 기다리지 않아요(VM이 켜지는 중이거나 꺼졌어요)."""


# ---------------------------------------------------------------- 접속

def connect_uds(uds, port, timeout=10.0):
    """하이브리드 vsock 소켓으로 게스트의 포트에 접속해요(Firecracker·Cloud Hypervisor와 같은 약속)."""
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    try:
        s.settimeout(timeout)
        with UnixPath(uds) as p:
            s.connect(p)
        if not peer_ok(s):
            raise FerroxError("%s belongs to another user" % uds)
        s.sendall(b"CONNECT %d\n" % port)
        # 줄 끝까지만 읽어요. 바로 뒤에 게스트의 첫 데이터가 붙어 있을 수 있어요.
        got = b""
        while not got.endswith(b"\n"):
            peek = s.recv(32 - len(got), socket.MSG_PEEK)
            if not peek:
                raise NotReady("nothing is listening on guest port %d" % port)
            nl = peek.find(b"\n")
            got += s.recv(len(peek) if nl < 0 else nl + 1)
            if len(got) >= 32 and not got.endswith(b"\n"):
                raise ProtocolError("bad answer to CONNECT")
        if not got.startswith(b"OK "):
            raise ProtocolError("bad answer to CONNECT")
        return s
    except socket.timeout:
        s.close()
        raise NotReady("no answer from guest port %d" % port) from None
    except (ConnectionError, FileNotFoundError, BrokenPipeError) as e:
        s.close()
        raise NotReady("cannot connect to %s: %s" % (uds, e.strerror or e)) from None
    except BaseException:
        s.close()
        raise


def connect_vsock(cid, port, timeout=10.0):
    """호스트 커널의 AF_VSOCK(vhost-vsock)으로 바로 접속해요. /dev/vhost-vsock이 있는 리눅스 호스트에서만 돼요."""
    if not hasattr(socket, "AF_VSOCK"):
        raise FerroxError("this Python has no AF_VSOCK support")
    s = socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM)
    try:
        s.settimeout(timeout)
        s.connect((cid, port))
        return s
    except OSError as e:
        s.close()
        raise NotReady("cannot connect to vsock %d:%d: %s" % (cid, port, e.strerror or e)) from None


# ---------------------------------------------------------------- 프레임

def frame(kind, data=b""):
    return FRAME.pack(kind, 0, 0, len(data)) + data


def _tlv(tag, data):
    return struct.pack("<HHI", tag, 0, len(data)) + data


def _bytes(v, what):
    if isinstance(v, str):
        v = v.encode("utf-8", "surrogateescape")
    elif hasattr(v, "__fspath__"):
        return _bytes(v.__fspath__(), what)
    elif not isinstance(v, (bytes, bytearray)):
        raise TypeError("%s must be str or bytes, not %s" % (what, type(v).__name__))
    if b"\0" in v:
        raise ValueError("%s contains a NUL byte" % what)
    return bytes(v)


def pack_exec(argv, env=None, cwd=None, user=None, policy_names=(), policy_texts=(), timeout=None, flags=0):
    """EXEC 프레임을 만들어요. 값에 이상한 것이 있으면 보내기 전에 ValueError예요."""
    if isinstance(argv, (str, bytes)):
        argv = ["/bin/sh", "-c", argv]          # 글 하나면 셸 명령이에요
    argv = [_bytes(a, "argument") for a in argv]
    if not argv or not argv[0]:
        raise ValueError("the command is empty")
    out = [_tlv(T_ARG, a) for a in argv]
    for k, v in (env or {}).items():
        k, v = _bytes(k, "environment name"), _bytes(v, "environment value")
        if not k or b"=" in k:
            raise ValueError("bad environment name: %r" % k)
        out.append(_tlv(T_ENV, k + b"=" + v))
    if cwd is not None:
        cwd = _bytes(cwd, "cwd")
        if not cwd.startswith(b"/"):
            raise ValueError("cwd must be an absolute path")
        out.append(_tlv(T_CWD, cwd))
    if user is not None:
        out.append(_tlv(T_USER, _bytes(str(user), "user")))
    if len(policy_names) + len(policy_texts) > MAX_LAYERS:
        raise ValueError("too many policies (at most %d)" % MAX_LAYERS)
    for n in policy_names:
        n = _bytes(n, "policy name")
        if not n or b"/" in n:
            raise ValueError("bad policy name: %r" % n)
        out.append(_tlv(T_POLICY_NAME, n))
    for t in policy_texts:
        out.append(_tlv(T_POLICY_TEXT, _bytes(t, "policy text")))
    if timeout is not None:
        if not timeout > 0:
            raise ValueError("timeout must be positive")
        out.append(_tlv(T_TIMEOUT_MS, struct.pack("<Q", max(1, min(int(timeout * 1000), 2 ** 63)))))
    if flags:
        out.append(_tlv(T_FLAGS, struct.pack("<I", flags)))
    body = b"".join(out)
    if len(body) > MAX_EXEC:
        raise ValueError("the command is too long (%d bytes, at most %d)" % (len(body), MAX_EXEC))
    return frame(EXEC, body)


class FrameReader:
    """받은 바이트를 모아 프레임으로 잘라요. 게스트가 큰 길이를 적어도 MAX_FRAME보다 많이 모으지 않아요."""

    def __init__(self):
        self.buf = bytearray()

    def feed(self, data):
        buf = self.buf
        buf += data
        at = 0
        out = []
        while len(buf) - at >= 8:
            kind, z1, z2, n = FRAME.unpack_from(buf, at)
            if z1 or z2 or n > MAX_FRAME or not HELLO <= kind <= ERROR:
                raise ProtocolError("the guest sent a bad frame")
            if len(buf) - at < 8 + n:
                break
            out.append((kind, bytes(buf[at + 8:at + 8 + n])))
            at += 8 + n
        del buf[:at]
        return out


def _no_constant(name):
    raise ValueError("%s is not JSON" % name)


def parse_json(data):
    """게스트의 JSON 객체. 객체가 아니거나 깨졌으면 None. 깨진 UTF-8은 U+FFFD로 바꿔 읽어요."""
    try:
        v = json.loads(data.decode("utf-8", "replace"), parse_constant=_no_constant)
    except (ValueError, RecursionError):
        return None
    return v if isinstance(v, dict) else None


def need_json(data):
    v = parse_json(data)
    if v is None:
        raise ProtocolError("the guest sent bad JSON")
    return v


def as_int(v, low=-(2 ** 63), high=2 ** 64):
    """JSON 값이 진짜 정수일 때만 돌려줘요(아니면 None)."""
    return v if isinstance(v, int) and not isinstance(v, bool) and low <= v < high else None


def as_text(v, limit=4096):
    return v[:limit] if isinstance(v, str) else ""


def bad_line(raw):
    """JSON이 아닌 기록 줄 대신 남기는 줄"""
    return {"ev": "bad-line", "src": "host", "len": len(raw), "raw": raw[:200].decode("ascii", "backslashreplace")}


class LineReader:
    """기록 줄을 잘라요. 한 줄이 MAX_LINE을 넘으면 버리고 표시만 남겨요."""

    def __init__(self):
        self.buf = b""
        self.skipping = 0

    def feed(self, data):
        """[(원래 줄, dict)] - dict는 언제나 있어요(깨진 줄이면 bad-line)."""
        out = []
        parts = data.split(b"\n")
        for i, part in enumerate(parts):
            last = i == len(parts) - 1
            if self.skipping:
                self.skipping += len(part)
                if not last:
                    out.append((None, {"ev": "bad-line", "src": "host", "len": self.skipping, "raw": ""}))
                    self.skipping = 0
                continue
            line = self.buf + part if self.buf else part
            if len(line) > MAX_LINE:
                self.buf = b""
                if last:
                    self.skipping = len(line)
                else:
                    out.append((None, bad_line(line)))
                continue
            if last:
                self.buf = line
                break
            self.buf = b""
            if line:
                d = parse_json(line)
                out.append((line, d) if d is not None else (None, bad_line(line)))
        return out


def audit_request(since=0, job=0, follow=False):
    return AUDIT_MAGIC + struct.pack("<IQQ", 1 if follow else 0, since, job)


# ---------------------------------------------------------------- 화면에 안전하게 찍기

# 터미널을 속일 수 있는 글자: 제어 문자(ESC 포함), C1, 글 방향 뒤집기, 보이지 않는 줄바꿈 글자
_UNSAFE = re.compile("[\x00-\x08\x0b-\x1f\x7f-\x9f\u061c\u200e\u200f\u2028\u2029\u202a-\u202e\u2066-\u2069\ud800-\udfff\ufeff]")


def clean(text):
    """게스트가 쓴 글을 터미널에 찍어도 되게 바꿔요: 제어 글자는 \\x1b처럼 눈에 보이게. 줄바꿈과 탭만 그대로예요."""
    text = text.replace("\r\n", "\n")
    return _UNSAFE.sub(lambda m: "\\x%02x" % ord(m[0]) if ord(m[0]) < 256 else "\\u%04x" % ord(m[0]), text)


def dump_json(v):
    """한 줄 JSON. 한글은 그대로 두고, 터미널을 속일 수 있는 글자만 \\uXXXX로 적어요(그래도 올바른 JSON이에요)."""
    return _UNSAFE.sub(lambda m: "\\u%04x" % ord(m[0]), json.dumps(v, ensure_ascii=False))


class Deadline:
    def __init__(self, seconds):
        self.at = None if seconds is None else time.monotonic() + seconds

    def left(self):
        return None if self.at is None else max(0.0, self.at - time.monotonic())

    def over(self):
        return self.at is not None and time.monotonic() >= self.at
