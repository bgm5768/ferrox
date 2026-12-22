"""(53단계) 정책 글(38단계)을 코드로 만드는 작은 도우미.

    Policy("agent").read("/etc", "/home").write("/tmp").exec("/bin", "/usr/bin", "/lib").connect("example.com:443")

정책 글은 한 줄에 규칙 하나이고 빈칸으로 나눠요. 그래서 값 안에 줄바꿈·빈칸·#이 있으면 다른 규칙이 끼어들 수 있어요.
여기서는 그런 값을 고쳐 쓰지 않고 거절해요(ValueError). 마지막 검사는 언제나 게스트 커널이 해요.
"""

import os

_PROTO = ("tcp", "udp", "icmp")
MAX_TEXT = 16 * 1024


def _word(v, what):
    v = os.fspath(v) if isinstance(v, os.PathLike) else v
    if not isinstance(v, str) or not v:
        raise ValueError("%s must be a non-empty string: %r" % (what, v))
    if "#" in v or any(c.isspace() or not c.isprintable() for c in v):
        raise ValueError("%s must not contain spaces, newlines, control characters or '#': %r" % (what, v))
    return v


def _path(v):
    v = _word(v, "path")
    if v == "*":
        raise ValueError("write \"/\" to allow every path")
    if not v.startswith("/") or ".." in v.split("/"):
        raise ValueError("path must be absolute and without '..': %r" % v)
    return v


class Policy:
    """권한 정책. 적지 않은 것은 모두 막혀요. 메서드는 자기 자신을 돌려줘서 이어 쓸 수 있어요."""

    def __init__(self, name=None):
        self._lines = []
        if name is not None:
            self._lines.append("name " + _word(name, "name"))

    def _add(self, key, words):
        if not words:
            raise ValueError("%s needs at least one value" % key)
        self._lines.append(" ".join((key,) + tuple(words)))
        return self

    def read(self, *paths):
        """그 아래 파일 읽기"""
        return self._add("read", [_path(p) for p in paths])

    def write(self, *paths):
        """읽기 + 쓰기·만들기·지우기"""
        return self._add("write", [_path(p) for p in paths])

    def exec(self, *paths):
        """읽기 + 프로그램 실행"""
        return self._add("exec", [_path(p) for p in paths])

    def connect(self, *addrs, proto="tcp"):
        """접속할 곳: "10.0.2.2:8080", "*.example.com:443", "10.0.0.0/8:*" """
        return self._net("connect", addrs, proto)

    def listen(self, *ports, proto="tcp"):
        """기다릴 포트"""
        return self._net("listen", [str(p) for p in ports], proto)

    def _net(self, key, words, proto):
        if proto is not None and proto not in _PROTO:
            raise ValueError("proto must be tcp, udp, icmp or None: %r" % (proto,))
        words = [_word(w, key) for w in words]
        if not words:
            raise ValueError("%s needs at least one value" % key)
        return self._add(key, ([proto] if proto else []) + words)

    def dns(self, *servers):
        """믿을 DNS 서버(이름으로 적은 connect 규칙의 주소를 이 서버의 답에서 배워요)"""
        return self._add("dns", [_word(s, "dns") for s in servers])

    def text(self):
        t = "".join(line + "\n" for line in self._lines)
        if len(t.encode()) > MAX_TEXT:
            raise ValueError("policy is longer than %d bytes" % MAX_TEXT)
        return t

    __str__ = text

    def __repr__(self):
        return "Policy(%r)" % self.text()


def policy_text(p):
    """run(policy=...)에 준 것을 정책 글로: Policy, 글(빈칸이나 줄바꿈이 있는 문자열), 호스트의 파일 경로."""
    if isinstance(p, Policy):
        return p.text()
    if isinstance(p, str) and any(c.isspace() for c in p):
        return p
    if isinstance(p, (str, os.PathLike)):
        with open(p, "rb") as f:
            data = f.read(MAX_TEXT + 1)
        if len(data) > MAX_TEXT:
            raise ValueError("policy file is longer than %d bytes: %s" % (MAX_TEXT, os.fspath(p)))
        return data.decode("utf-8")
    raise TypeError("policy must be a Policy, policy text or a file path, not %s" % type(p).__name__)
