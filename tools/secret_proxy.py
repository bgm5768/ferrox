#!/usr/bin/env python3
"""52단계: 비밀키를 VM 밖에 두는 프록시 (호스트에서 도는 프로그램, Python 표준 라이브러리만)

진짜 API 키는 이 프로그램만 알아요. VM은 이 프로그램이 켜질 때마다 새로 만드는 "대역 토큰"(fxs_...)과 이 프록시의 주소만 받아요.
VM 안 프로그램이 대역 토큰으로 부르면, 확인하고 진짜 키로 바꿔서 설정에 적힌 곳(upstream)에만 보내요.

    python3 tools/secret_proxy.py serve [--config FILE] [--port 8787] [--host 127.0.0.1] [--log FILE] [--ttl HOURS]
    python3 tools/secret_proxy.py check [--config FILE]     설정이 맞는지 보기(키 값은 안 보여 줘요)

설정은 ~/.config/my_os/secrets.conf (0600이어야 해요). 보기:

    service openai
      preset openai
      secret env:OPENAI_API_KEY
    service github-git
      preset github-git
      secret file:~/.config/my_os/github-token
      allow+ POST */git-receive-pack         # allow+는 preset에 더해요. 그냥 allow를 적으면 preset의 allow는 모두 빠져요
      rate 60/min

자세한 이야기: docs/stages/stage-52.md
"""

import argparse
import base64
import hmac
import html
import http.client
import io
import ipaddress
import json
import os
import re
import secrets
import select
import socket
import socketserver
import ssl
import stat
import sys
import threading
import time
import urllib.parse
from collections import deque

DEFAULT_CONFIG = "~/.config/my_os/secrets.conf"
MIN_SECRET = 16                     # 짧은 비밀은 응답에서 찾아 바꾸기 어렵고, 403(leak)으로 하나씩 맞혀 볼 수도 있어요
MAX_FORM = 4096                     # 키의 가장 긴 모양. 흘러가는 응답의 끝을 최대 이만큼 붙잡아 둬요
MAX_HEADERS, MAX_HEADER_BYTES = 100, 16 * 1024
MAX_BODY = 32 * 1024 * 1024         # body 줄이 없을 때의 요청 본문 한도
BODY_BUDGET = 256 * 1024 * 1024     # 지금 받고 있는 본문을 모두 더한 한도. VM이 호스트 메모리를 다 쓰지 못하게요
MAX_CONNECTIONS = 64
DEFAULT_PORT = {"https": 443, "http": 80}
CONNECT_TIMEOUT = 30
HEAD_TIMEOUT = 10                   # 요청의 머리는 처음부터 끝까지 이 안에 와야 해요. 말 없는 손님이 자리를 다 차지하지 못하게요
CLIENT_TIMEOUT = 60                 # 그 뒤로는 손님이 이만큼 아무것도 안 보내면 끊어요
UPSTREAM_TIMEOUT = 600              # 모델이 오래 생각하는 답을 기다려요
LOG_LIMIT = 16 * 1024 * 1024        # 넘으면 FILE.1로 옮겨요. VM이 요청을 쏟아부어 호스트 디스크를 채우지 못하게요

NOT_BLANK = bytes(range(0x21, 0x7f))    # 키의 모든 모양은 이 글자들로만 돼 있어요

# 자주 쓰는 곳. allow는 꼭 필요한 길만 적었어요.
# openai의 /v1/realtime/client_secrets처럼 "VM 밖에서도 통하는 진짜 키"를 새로 내주는 길은 일부러 뺐어요.
PRESETS = {
    "openai": """
        upstream https://api.openai.com
        auth bearer
        allow GET /v1/models
        allow GET /v1/models/*
        allow POST /v1/responses
        allow POST /v1/chat/completions
        allow POST /v1/completions
        allow POST /v1/embeddings
        allow POST /v1/moderations
        allow POST /v1/images/*
        allow POST /v1/audio/*
        env OPENAI_BASE_URL=${url}/v1
        env OPENAI_API_KEY=${token}
    """,
    "anthropic": """
        upstream https://api.anthropic.com
        auth header x-api-key
        allow GET /v1/models
        allow GET /v1/models/*
        allow POST /v1/messages
        allow POST /v1/messages/count_tokens
        env ANTHROPIC_BASE_URL=${url}
        env ANTHROPIC_API_KEY=${token}
    """,
    "github": """
        upstream https://api.github.com
        auth bearer
        allow GET /*
        env GITHUB_API_URL=${url}
        env GITHUB_TOKEN=${token}
    """,
    # 받기(clone, fetch)만 돼요. 올리기(push)는 allow+ POST */git-receive-pack 을 더해요.
    "github-git": """
        upstream https://github.com
        auth basic x-access-token
        allow GET */info/refs
        allow POST */git-upload-pack
        git https://github.com/
    """,
}

TOKEN_CHARS = r"[!#$%&'*+.^_`|~0-9A-Za-z-]+"
HEADER_NAME = re.compile(TOKEN_CHARS + r"\Z")
# 셸과 동적 로더가 특별하게 보는 이름은 VM에 넘기지 않아요. VM 쪽(/bin/secrets)도 같은 것을 다시 봐요.
BAD_ENV = re.compile(r"(PATH|IFS|ENV|HOME|SHELL|USER|LOGNAME|PS[0-9]|PROMPT_COMMAND|LD_.*|BASH.*)\Z")
# 진짜 키처럼 생긴 글자. env 줄에 진짜 키를 그대로 적는 실수를 막아요.
KEY_LIKE = re.compile(r"(?<![A-Za-z0-9_-])(sk-[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|"
                      r"AKIA[0-9A-Z]{16}|xox[a-z]-[A-Za-z0-9-]{10,})|-----BEGIN [A-Z ]*PRIVATE KEY")

# 손님이 보내도 upstream으로 넘기지 않는 헤더예요("_"는 "-"로 보고 견줘요).
DROP_REQUEST = {
    # 연결 하나에만 뜻이 있는 것(hop-by-hop)과 우리가 새로 쓰는 것
    "connection", "keep-alive", "te", "trailer", "transfer-encoding", "upgrade", "content-length", "host", "expect",
    "accept-encoding", "http2-settings",
    # 인증: 진짜 것 하나만 넣어요. 그래서 VM 안의 누군가가 자기 키로 바꿔치기해 자료를 자기 계정으로 빼낼 수도 없어요.
    "authorization", "cookie", "cookie2", "x-api-key", "api-key", "x-goog-api-key", "x-auth-token", "x-access-token",
    "private-token", "job-token", "x-github-token", "x-amz-security-token", "x-ferrox-session",
    # 응답을 조금씩 잘라 받으면(Range) 키가 조각나서 못 찾아요
    "range", "if-range",
    # allow를 지난 뒤 메서드나 경로를 바꿔치기하는 헤더
    "x-http-method-override", "x-http-method", "x-method-override", "x-original-url", "x-rewrite-url",
    "forwarded", "via", "x-real-ip",
}
DROP_REQUEST_PREFIX = ("proxy-", "x-forwarded-")
# 응답에서 손님에게 넘기지 않는 헤더. Set-Cookie는 VM 밖에서도 통하는 진짜 로그인일 수 있어요.
DROP_RESPONSE = {
    "connection", "keep-alive", "te", "trailer", "transfer-encoding", "upgrade", "content-length", "content-encoding",
    "set-cookie", "set-cookie2", "alt-svc", "strict-transport-security",
}


# 토큰이 안 맞을 때 VM 안의 사람이 할 일. 프록시를 다시 켜면 토큰과 세션이 모두 바뀌어요.
RECONNECT = "run 'secrets connect HOST:PORT NEW-SESSION' as root in the VM (the proxy prints this line when it starts)"


class ConfigError(Exception):
    """설정이 틀렸어요. 글에는 줄 번호만 적고 줄의 내용은 적지 않아요(실수로 키를 적었을 수 있어서요)."""


class Refuse(Exception):
    """요청을 거절해요: 상태 번호, 손님에게 보여 줄 글, 기록에 남길 짧은 낱말"""

    def __init__(self, status, message, kind, headers=()):
        Exception.__init__(self, message)
        self.status, self.message, self.kind, self.headers = status, message, kind, headers


# ---------------------------------------------------------------------------------------------------------------
# 설정
# ---------------------------------------------------------------------------------------------------------------

class Service:
    def __init__(self, name, line):
        self.name, self.line = name, line
        self.scheme = self.host = self.port = None
        self.secret_from = None         # ("env", 이름) 또는 ("file", 경로)
        self.secret_line = 0
        self.auth = None                # ("bearer",) | ("header", 이름) | ("basic", 사용자)
        self.allow = []                 # [(메서드 집합 또는 None(모두), 정규식, 보여 줄 글)]
        self.env = []                   # [(이름, 값 틀)]
        self.git = []
        self.rate, self.body = None, MAX_BODY
        self.secret = self.token = None
        self.recent = deque()           # 지난 1분에 upstream으로 보낸 때


def auth_value(auth, value):
    """인증 헤더의 (이름, 값)"""
    if auth[0] == "bearer":
        return "Authorization", "Bearer " + value
    if auth[0] == "basic":
        return "Authorization", "Basic " + base64.b64encode(("%s:%s" % (auth[1], value)).encode()).decode()
    return auth[1], value


def open_private(path, what):
    """나만 읽을 수 있는 보통 파일인지 연 다음에 확인하고(바꿔치기할 틈이 없게) 읽어요."""
    try:
        fd = os.open(path, os.O_RDONLY | getattr(os, "O_NONBLOCK", 0) | getattr(os, "O_BINARY", 0))
    except OSError as e:
        raise ConfigError("cannot open the %s: %s" % (what, e.strerror))
    with os.fdopen(fd, "rb") as f:
        st = os.fstat(f.fileno())
        if not stat.S_ISREG(st.st_mode):
            raise ConfigError("the %s is not a regular file" % what)
        if os.name != "nt":             # Windows의 권한은 모양이 달라서 보지 않아요
            if st.st_mode & 0o077:
                raise ConfigError("the %s can be read by others (mode %04o). run: chmod 600 on it" % (what, st.st_mode & 0o777))
            if st.st_uid != os.geteuid():
                raise ConfigError("the %s belongs to another user" % what)
        return f.read(1024 * 1024)


def parse_upstream(text, line):
    m = re.match(r"(https?)://([A-Za-z0-9.-]+|\[[0-9A-Fa-f:.]+\])(?::([0-9]{1,5}))?/?\Z", text)
    if not m:
        raise ConfigError("line %d: upstream must look like https://api.example.com (no path, user or query)" % line)
    scheme, host = m.group(1), m.group(2).strip("[]").lower()
    port = int(m.group(3) or DEFAULT_PORT[scheme])
    # http는 글자 그대로 흘러가서, 이 컴퓨터 안(예: 로컬 모델 서버)으로만 돼요.
    if scheme == "http" and host not in ("127.0.0.1", "::1", "localhost"):
        raise ConfigError("line %d: plain http is only allowed for 127.0.0.1, ::1 and localhost; use https" % line)
    if not 0 < port < 65536:
        raise ConfigError("line %d: bad port" % line)
    return scheme, host, port


def path_pattern(text):
    """*는 /를 포함해 무엇이나, 나머지는 글자 그대로"""
    return re.compile("".join(".*" if c == "*" else re.escape(c) for c in text) + r"\Z", re.S)


def apply_line(svc, word, rest, line):
    """service 묶음 안의 한 줄. 글자가 틀리면 줄 번호만 알려 줘요."""
    if word == "upstream":
        svc.scheme, svc.host, svc.port = parse_upstream(rest, line)
    elif word == "secret":
        svc.secret_line = line
        if rest.startswith("env:") and re.match(r"[A-Za-z_][A-Za-z0-9_]*\Z", rest[4:]):
            svc.secret_from = ("env", rest[4:])
        elif rest.startswith("file:") and len(rest) > 5:
            svc.secret_from = ("file", os.path.expanduser(rest[5:]))
        else:
            raise ConfigError("line %d: write 'secret env:NAME' or 'secret file:/path'. the key itself never goes in this file" % line)
    elif word == "auth":
        parts = rest.split()
        if parts == ["bearer"]:
            svc.auth = ("bearer",)
        elif len(parts) == 2 and parts[0] == "header" and HEADER_NAME.match(parts[1]):
            name = parts[1].lower()
            if name in ("host", "connection", "content-length", "transfer-encoding", "authorization"):
                raise ConfigError("line %d: that header cannot carry the key (use bearer or basic for Authorization)" % line)
            svc.auth = ("header", parts[1])
        elif len(parts) == 2 and parts[0] == "basic" and re.match(r"[!-9;-~]+\Z", parts[1]):    # ':'는 못 써요
            svc.auth = ("basic", parts[1])
        else:
            raise ConfigError("line %d: auth must be 'bearer', 'header NAME' or 'basic USER'" % line)
    elif word in ("allow", "allow+"):
        parts = rest.split()
        if len(parts) != 2 or not re.match(r"(\*|[A-Z]+(,[A-Z]+)*)\Z", parts[0]) or parts[1][0] not in "/*":
            raise ConfigError("line %d: allow must look like 'allow GET,POST /v1/*'" % line)
        methods = None if parts[0] == "*" else set(parts[0].split(","))
        svc.allow.append((methods, path_pattern(parts[1]), rest))
    elif word == "env":
        name, eq, value = rest.partition("=")
        if not eq or not re.match(r"[A-Z_][A-Z0-9_]*\Z", name) or not re.match(r"[ -~]*\Z", value):
            raise ConfigError("line %d: env must look like 'env NAME=value' (capital letters, digits and _)" % line)
        if BAD_ENV.match(name) or name.startswith("GIT_CONFIG_"):
            raise ConfigError("line %d: that variable name cannot be set from here" % line)
        if KEY_LIKE.search(value):
            raise ConfigError("line %d: this looks like a real key. the VM would see it; use ${token}" % line)
        svc.env.append((name, value))
    elif word == "git":
        if not re.match(r"https://[A-Za-z0-9.-]+(:[0-9]+)?/([A-Za-z0-9._/-]*/)?\Z", rest):
            raise ConfigError("line %d: git must look like 'git https://github.com/' (ending with /)" % line)
        svc.git.append(rest)
    elif word == "rate":
        m = re.match(r"([0-9]{1,6})/min\Z", rest)
        if not m or int(m.group(1)) == 0:
            raise ConfigError("line %d: rate must look like '60/min'" % line)
        svc.rate = int(m.group(1))
    elif word == "body":
        m = re.match(r"([0-9]{1,6})([KM])\Z", rest)
        size = int(m.group(1)) * (1024 if m.group(2) == "K" else 1024 * 1024) if m else 0
        if not 0 < size <= BODY_BUDGET:
            raise ConfigError("line %d: body must look like '32M' (at most %dM)" % (line, BODY_BUDGET >> 20))
        svc.body = size
    else:
        raise ConfigError("line %d: unknown word (use preset, upstream, secret, auth, allow, allow+, env, git, rate, body)" % line)


def config_lines(text, first=1):
    """(줄 번호, 첫 낱말, 나머지). #부터는 설명이에요."""
    for number, line in enumerate(text.split("\n"), first):
        line = re.sub(r"(^|\s)#.*", "", line.rstrip("\r")).strip()
        if line:
            word, rest = (line.split(None, 1) + [""])[:2]
            yield number, word, rest


def parse_config(text):
    services, blocks = [], []
    for number, word, rest in config_lines(text):
        if word == "service":
            if not re.match(r"[a-z0-9-]{1,20}\Z", rest):
                raise ConfigError("line %d: a service name is 1 to 20 of a-z, 0-9 and -" % number)
            if any(b[0] == rest for b in blocks):
                raise ConfigError("line %d: this service is already defined" % number)
            blocks.append((rest, number, []))
        elif not blocks:
            raise ConfigError("line %d: start with 'service NAME'" % number)
        else:
            blocks[-1][2].append((number, word, rest))
    if not blocks:
        raise ConfigError("no services")
    for name, first, lines in blocks:
        svc = Service(name, first)
        own = set(word for _, word, _ in lines)
        for number, word, rest in lines:
            if word == "preset":
                if rest not in PRESETS:
                    raise ConfigError("line %d: unknown preset (there are: %s)" % (number, ", ".join(sorted(PRESETS))))
                # 직접 적은 종류의 줄은 preset 것 대신 써요. 그래야 allow를 더 좁게도 적을 수 있어요. allow+는 대신하지 않고 더해요.
                for _, w, r in config_lines(PRESETS[rest]):
                    if w not in own:
                        apply_line(svc, w, r, number)
            else:
                apply_line(svc, word, rest, number)
        for value, what in ((svc.host, "upstream"), (svc.secret_from, "secret"), (svc.auth, "auth")):
            if not value:
                raise ConfigError("line %d: this service has no '%s' line" % (first, what))
        services.append(svc)
    names = [n for s in services for n, _ in s.env]
    for name in names:
        if names.count(name) > 1:
            raise ConfigError("two env lines set %s" % name)
    return services


def load_secret(svc):
    kind, where = svc.secret_from
    if kind == "env":
        value = os.environ.pop(where, None)     # 읽고 나면 지워요. 나중에 뜨는 자식이 물려받지 않게요
        if value is None:
            raise ConfigError("line %d: that environment variable is not set" % svc.secret_line)
    else:
        try:
            value = open_private(where, "secret file").decode("ascii", "replace")
        except ConfigError as e:
            raise ConfigError("line %d: %s" % (svc.secret_line, e))
        value = value.rstrip("\r\n")
    if not re.match(r"[!-~]+\Z", value):
        raise ConfigError("line %d: the secret is empty or has spaces, line breaks or non-ASCII letters" % svc.secret_line)
    if len(value) < MIN_SECRET:
        raise ConfigError("line %d: the secret is too short (at least %d characters)" % (svc.secret_line, MIN_SECRET))
    return value


def load_config(path):
    services = parse_config(open_private(os.path.expanduser(path), "config file").decode("utf-8", "replace"))
    # 같은 환경 변수를 두 서비스가 쓸 수 있어서, 읽은 값을 기억해 둬요(읽으면서 지우니까요).
    seen = {}
    for svc in services:
        if svc.secret_from not in seen:
            seen[svc.secret_from] = load_secret(svc)
        svc.secret = seen[svc.secret_from]
    leaks = [f for s in services for f in encodings(s.secret, s.auth)]
    if max(len(f) for f in leaks) > MAX_FORM:
        raise ConfigError("a secret is too long")
    for svc in services:
        if any(f in value.encode() for _, value in svc.env for f in leaks):
            raise ConfigError("service %s: an env line contains a real key" % svc.name)
    return services


# ---------------------------------------------------------------------------------------------------------------
# 진짜 키 찾아 바꾸기
# ---------------------------------------------------------------------------------------------------------------

def encodings(value, auth):
    """키가 응답이나 요청에 보일 수 있는 모양들. 같은 차례로 만들어서 진짜 키의 i번째 모양을 대역 토큰의 i번째 모양으로 바꿔요."""
    raw = value.encode()
    out = [raw]
    users = [raw]
    if auth[0] == "basic":
        users.append(("%s:%s" % (auth[1], value)).encode())
    for data in users:
        for enc in (base64.b64encode(data), base64.urlsafe_b64encode(data)):
            out += [enc, enc.rstrip(b"=")]
    # 더 긴 글의 한가운데에 끼어 base64가 된 키: 앞에 몇 글자가 있었느냐(3으로 나눈 나머지)에 따라 모양이 세 가지예요.
    # 앞뒤 글자와 섞이는 끝 글자는 빼고, 키만으로 정해지는 가운데만 봐요.
    for shift, start in ((0, 0), (1, 2), (2, 3)):
        end = 8 * (shift + len(raw)) // 6
        for encode in (base64.b64encode, base64.urlsafe_b64encode):
            out.append(encode(b"\0" * shift + raw)[start:end])
    quoted = urllib.parse.quote(value, safe="")
    js = json.dumps(value)[1:-1]
    for text in (quoted, re.sub("%..", lambda m: m.group().lower(), quoted), urllib.parse.quote(value), js,
                 js.replace("/", "\\/"), html.escape(value), html.escape(value, quote=False)):
        out.append(text.encode())
    out += [raw.hex().encode(), raw.hex().upper().encode()]
    return out


class Scrubber:
    """흘러가는 글에서 진짜 키를 대역 토큰으로 바꿔요. 조각 경계에 걸친 키도 잡아요.

    VM 안의 공격자가 여기를 "이 글자가 키의 앞부분이 맞나?"를 알려 주는 창구로 쓰지 못하게 두 가지를 지켜요.
    한 글자씩 맞혀 갈 수 있으면 긴 키도 금방 알아내요. 키 전체를 맞힌 때만 차이가 나야 해요.
      1. 조각의 끝을 얼마나 붙잡아 둘지는 키와 견주지 않고, 빈칸이 있는 자리만 보고 정해요(조각 크기로 새지 않게).
      2. 찾는 데 걸린 시간 대신 글 길이로 정한 시간을 채우고 답해요(시간으로 새지 않게)."""

    def __init__(self, table):
        self.table = table              # {진짜 키의 모양: 대역 토큰의 같은 모양}
        self.forms = sorted(table, key=len, reverse=True)       # 같은 자리에서 맞으면 긴 것이 먼저예요
        self.tail = b""
        self.cost = 0
        # 이 컴퓨터에서 가장 오래 걸리는 글(키의 첫 글자나 끝 글자만 가득한 글)로 재고, 그 두 배를 채워요.
        # 글마다 다섯 번 재서 가장 짧은 것을 봐요. 다른 일에 밀린 시간까지 세면 켜져 있는 내내 느려요.
        for byte in set(f[0] for f in self.forms) | set(f[-1] for f in self.forms):
            data = bytes([byte]) * 65536
            self.cost = max(self.cost, 2 * min(self._seconds(data) for _ in range(5)) / len(data))

    def fresh(self):
        copy = object.__new__(Scrubber)
        copy.__dict__.update(self.__dict__, tail=b"")
        return copy

    def _where(self, data):
        return dict((f, data.find(f)) for f in self.forms)

    def _seconds(self, data):
        started = time.perf_counter()
        self._where(data)
        return time.perf_counter() - started

    def _fill_time(self, started, size):
        left = started + 0.0001 + size * self.cost - time.perf_counter()
        if left > 0:
            time.sleep(left)

    def feed(self, data, final=False):
        """지금 내보내도 되는 만큼을 돌려줘요. 키에는 빈칸이 없어서, 빈칸이나 줄바꿈까지는 바로 내보내도 돼요.
        SSE의 사건은 줄바꿈으로 끝나니 기다리지 않아요."""
        started = time.perf_counter()
        data = self.tail + data
        end = data[-MAX_FORM:]
        keep = 0 if final else len(end) - len(end.rstrip(NOT_BLANK))
        where, out, at = self._where(data), [], 0
        while True:
            hold = max(at, len(data) - keep)
            found = [(i, -len(f), f) for f, i in where.items() if i >= 0]
            if not found or min(found)[0] >= hold:
                break
            start, _, form = min(found)
            out += [data[at:start], self.table[form]]
            at = start + len(form)
            for _, _, f in found:
                if where[f] < at:
                    where[f] = data.find(f, at)
        out.append(data[at:hold])
        self.tail = data[hold:]
        self._fill_time(started, len(data))
        return b"".join(out)

    def texts(self, values):
        """헤더 값들처럼 한 번에 다 있는 글(줄바꿈은 없어요)"""
        return self.fresh().feed("\n".join(values).encode("latin-1", "replace"), True).decode("latin-1").split("\n")

    def found_in(self, data):
        started = time.perf_counter()
        hit = max(self._where(data).values()) >= 0
        self._fill_time(started, len(data))
        return hit


# ---------------------------------------------------------------------------------------------------------------
# 요청 읽기: 애매한 것은 고쳐 읽지 않고 모두 거절해요(요청 밀반입은 애매한 데서 생겨요)
# ---------------------------------------------------------------------------------------------------------------

class Request:
    def __init__(self):
        self.method = self.target = self.path = self.query = ""
        self.http11 = False
        self.headers = []               # [(이름, 값)]
        self.length, self.chunked = 0, False
        self.service, self.received = None, 0

    def all(self, name):
        return [v for n, v in self.headers if n.lower() == name]


def read_line(f, limit):
    line = f.readline(limit + 1)
    if not line:
        raise ConnectionError("closed")
    if len(line) > limit:
        raise Refuse(431, "a header line is too long", "headers")
    if not line.endswith(b"\r\n") or b"\r" in line[:-2]:
        raise Refuse(400, "lines must end with CRLF", "syntax")
    return line[:-2].decode("latin-1")


def read_head(f):
    req = Request()
    line = read_line(f, MAX_HEADER_BYTES)
    m = re.match(r"([A-Z]{1,20}) (/[!-~]*) HTTP/1\.([01])\Z", line)
    if not m:
        raise Refuse(400, "bad request line (paths start with /)", "syntax")
    req.method, req.target, req.http11 = m.group(1), m.group(2), m.group(3) == "1"
    total = len(line)
    while True:
        line = read_line(f, MAX_HEADER_BYTES)
        if not line:
            break
        total += len(line)
        if total > MAX_HEADER_BYTES or len(req.headers) >= MAX_HEADERS:
            raise Refuse(431, "too many headers", "headers")
        # 이름과 : 사이의 빈칸, 접힌 줄(빈칸으로 시작), 제어 글자는 받지 않아요.
        m = re.match("(" + TOKEN_CHARS + r"):[ \t]*([\t -~\x80-\xff]*?)[ \t]*\Z", line)
        if not m:
            raise Refuse(400, "bad header line", "syntax")
        req.headers.append((m.group(1), m.group(2)))
    lengths, codings = req.all("content-length"), req.all("transfer-encoding")
    if codings:
        if lengths or not req.http11:
            raise Refuse(400, "Transfer-Encoding together with Content-Length", "smuggling")
        if len(codings) != 1 or codings[0].lower() != "chunked":
            raise Refuse(400, "only Transfer-Encoding: chunked is supported", "smuggling")
        req.chunked = True
    elif lengths:
        if len(lengths) != 1 or not re.match(r"[0-9]{1,15}\Z", lengths[0]):
            raise Refuse(400, "bad or repeated Content-Length", "smuggling")
        req.length = int(lengths[0])
    return req


def decoded(text):
    """퍼센트 부호를 풀 수 있을 때까지(다섯 번까지) 푼 글을 모두 이어 붙인 것. 두 번 감싼 키도 찾으려고요."""
    seen = [text]
    while len(seen) < 6:
        text = urllib.parse.unquote(text, "latin-1")
        if text == seen[-1]:
            break
        seen.append(text)
    return "\n".join(seen).encode("latin-1", "replace")


def check_path(target):
    """디코딩한 경로를 돌려줘요. upstream이 다르게 읽을 수 있는 모양은 모두 400이에요."""
    raw, _, query = target.partition("?")
    if "#" in target or re.search(r"%(?![0-9A-Fa-f]{2})", raw) or re.search(r"%(2f|5c|00)", raw, re.I):
        raise Refuse(400, "bad path", "path")
    try:
        path = urllib.parse.unquote(raw, errors="strict")
    except UnicodeDecodeError:
        raise Refuse(400, "bad path", "path")
    # 두 번 디코딩하는 서버에서 ..나 /가 될 수 있는 %252e 같은 것, "..;x"처럼 ; 뒤를 버리는 서버까지 봐요.
    if (re.search(r"[\x00-\x1f\x7f-\x9f\\]|//|%[0-9A-Fa-f]{2}", path)
            or any(part.split(";")[0] in (".", "..") for part in path.split("/"))):
        raise Refuse(400, "bad path", "path")
    return path, query


def check_host(req):
    """Host는 숫자 주소나 점 없는 이름(localhost, host)만 받아요. 웹 페이지가 자기 도메인을 127.0.0.1로 바꿔
    이 프록시를 부르는 공격(DNS rebinding)에서는 Host에 그 도메인이 적혀 있어요."""
    hosts = req.all("host")
    if len(hosts) != 1:
        raise Refuse(400, "exactly one Host header is needed", "host")
    m = re.match(r"(\[[0-9A-Fa-f:.]+\]|[0-9A-Za-z.-]+)(?::[0-9]{1,5})?\Z", hosts[0])
    if m:
        name = m.group(1)
        if re.match(r"[0-9A-Za-z-]+\Z", name) and not name.isdigit():
            return hosts[0]
        try:
            ipaddress.ip_address(name.strip("[]"))
            return hosts[0]
        except ValueError:
            pass
    raise Refuse(403, "use the proxy's IP address, not a domain name", "host")


# ---------------------------------------------------------------------------------------------------------------
# 서버
# ---------------------------------------------------------------------------------------------------------------

class Incoming(io.RawIOBase):
    """손님이 보내는 바이트. until이 있으면 그때까지만 기다려요(한 글자씩 천천히 보내도 늘어나지 않아요)."""

    def __init__(self, sock):
        self.sock, self.until = sock, time.monotonic() + HEAD_TIMEOUT

    def readable(self):
        return True

    def readinto(self, buffer):
        if self.until is None:
            return self.sock.recv_into(buffer)
        try:
            self.sock.settimeout(max(self.until - time.monotonic(), 0.001))
            return self.sock.recv_into(buffer)
        except socket.timeout:
            raise Refuse(408, "the request took too long to arrive", "slow")
        finally:
            self.sock.settimeout(CLIENT_TIMEOUT)


def error_body(message):
    """OpenAI, Anthropic SDK가 error.message를 보여 줘서 같은 모양으로 적어요."""
    return (json.dumps({"error": {"type": "ferrox_secret_proxy", "message": "secret proxy: " + message}}) + "\n").encode()


class Handler(socketserver.BaseRequestHandler):
    """연결 하나에 요청 하나만 받고 끊어요. 남은 바이트가 다음 요청으로 읽힐 일이 없어요."""

    def handle(self):
        self.started = time.time()
        self.sent = 0                   # 손님에게 보낸 본문 크기
        self.status = 0                 # 손님에게 보낸 상태 번호(아직이면 0)
        self.patience = 1               # 답한 뒤에 손님의 남은 바이트를 기다려 줄 시간(초)
        sock = self.request
        sock.settimeout(CLIENT_TIMEOUT)
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        incoming = Incoming(sock)
        self.reader = io.BufferedReader(incoming)
        self.req = Request()
        note = {}
        try:
            if another_user(sock):      # 머리를 읽기 전에 봐요. 남이 말 없는 연결로 자리를 차지하지 못하게요
                raise Refuse(403, "this connection comes from another user of this computer", "user")
            self.req = read_head(self.reader)
            incoming.until = None
            self.answer()
        except Refuse as e:
            note = {"leak": True} if e.kind == "leak" else {"error": e.kind}
            if e.kind == "body":
                self.patience = 10      # 너무 큰 본문을 천천히 보내던 손님은 다 보낸 다음에야 413을 읽어요
            self.refuse(e)
        except (OSError, http.client.HTTPException) as e:     # 손님이 끊었거나 너무 느려요
            note = {"error": type(e).__name__}
        except Exception as e:
            # 모르는 오류의 글에는 헤더나 키가 섞여 있을 수 있어요. 종류 이름만 남겨요.
            note = {"error": type(e).__name__}
            self.refuse(Refuse(500, "internal error", "internal"))
        finally:
            self.server.log(self.req, self.status, self.sent, self.started, note)
            self.linger()

    def linger(self):
        """읽지 않은 본문이 남은 채 닫으면 손님이 거절 글을 못 받을 수 있어서(RST), 잠깐만 읽어 버려요."""
        try:
            self.reader.close()
            self.request.shutdown(socket.SHUT_WR)
            deadline = time.time() + self.patience
            while time.time() < deadline and select.select([self.request], [], [], self.patience / 5)[0]:
                if not self.request.recv(65536):
                    break
        except (OSError, ValueError):
            pass

    def head(self, status, headers):
        lines = ["HTTP/1.1 %d %s" % (status, http.client.responses.get(status, "Status"))]
        lines += ["%s: %s" % h for h in headers] + ["Connection: close", "", ""]
        self.status = status
        self.request.sendall("\r\n".join(lines).encode("latin-1", "replace"))

    def simple(self, status, body, kind, headers=()):
        self.head(status, [("Content-Type", kind), ("Content-Length", str(len(body))), ("Cache-Control", "no-store")] + list(headers))
        if self.req.method != "HEAD":
            self.request.sendall(body)
            self.sent += len(body)

    def refuse(self, e):
        if self.status:
            return                      # 이미 답하던 중이에요. 마지막 조각 없이 끊어서 덜 온 것을 알게 해요
        try:
            self.simple(e.status, error_body(e.message), "application/json", e.headers)     # 요청의 글은 되비추지 않아요
        except OSError:
            pass

    # -- 요청 하나 ----------------------------------------------------------------------------------------------

    def answer(self):
        req, server = self.req, self.server
        host = check_host(req)
        # 브라우저가 붙이는 표시예요. 이 프록시를 부르는 브라우저는 없으니, 호스트의 웹 페이지가 몰래 부른 것이에요.
        if req.all("origin") or req.all("sec-fetch-site"):
            raise Refuse(403, "requests from web pages are not accepted", "browser")
        if server.scrubber.found_in(decoded(req.target)) \
                or server.scrubber.found_in("\n".join("%s: %s" % h for h in req.headers).encode("latin-1", "replace")):
            raise leak()
        path, query = check_path(req.target)
        if path == "/_ferrox/env":
            return self.give_env(host)
        # 서비스 이름은 디코딩하기 전의 글자로 봐요. 그래야 검사한 경로와 아래에서 잘라 보내는 경로가 꼭 같아요.
        raw = req.target.partition("?")[0]
        name = raw[1:].partition("/")[0]
        svc = server.services.get(name)
        if not svc:
            raise Refuse(404, "no such service", "service")
        req.service, req.path = svc, path[len(name) + 1:] or "/"
        self.check_token(svc)
        if not any((methods is None or req.method in methods) and pattern.match(req.path) for methods, pattern, _ in svc.allow) \
                or req.method in ("TRACE", "CONNECT"):      # TRACE는 진짜 키가 든 요청을 그대로 되돌려 줘요
            raise Refuse(403, "this method and path are not allowed for this service", "allow")
        self.check_rate(svc)
        try:
            body = self.read_body(svc)
            if server.scrubber.found_in(body):
                raise leak()
            conn, resp = self.send(svc, (raw[len(name) + 1:] or "/") + ("?" + query if query else ""), body)
        finally:
            server.spend(-req.received)     # 본문은 이제 필요 없어요. 답이 길어도 메모리 몫은 바로 돌려줘요
        try:
            self.pass_back(svc, host, resp)
        finally:
            conn.close()

    def give_env(self, host):
        """VM이 부팅 때 대역 토큰을 받아 가는 곳"""
        given = self.req.all("x-ferrox-session")
        if self.req.method != "GET" or len(given) != 1 or not same(given[0], self.server.session):
            raise Refuse(401, "wrong or missing session. every start of the proxy makes a new one; use the line it printed", "session")
        if self.server.expired():
            raise Refuse(401, "the session has expired. restart the proxy on the host, then " + RECONNECT, "expired")
        self.simple(200, self.server.env_text(host).encode(), "text/plain; charset=us-ascii")

    def check_token(self, svc):
        given = []
        for value in self.req.all("authorization"):
            kind, _, rest = value.partition(" ")
            if kind.lower() in ("bearer", "token"):         # PyGithub, Octokit은 "token ..."으로 보내요
                given.append(rest.strip())
            elif kind.lower() == "basic":
                try:
                    given.append(base64.b64decode(rest.strip(), validate=True).decode("latin-1").partition(":")[2])
                except ValueError:
                    pass
        if svc.auth[0] == "header":
            given += self.req.all(svc.auth[1].lower())
        if any([same(value, svc.token) for value in given]):
            if not self.server.expired():
                return
            raise Refuse(401, "the token has expired. restart the proxy on the host, then " + RECONNECT, "expired")
        ask = [("WWW-Authenticate", 'Basic realm="ferrox secret proxy"')] if svc.auth[0] == "basic" else []
        raise Refuse(401, "wrong or missing token for this service. if the proxy was restarted, " + RECONNECT, "token", ask)

    def check_rate(self, svc):
        if svc.rate is None:
            return
        now = time.monotonic()
        with self.server.lock:
            while svc.recent and svc.recent[0] <= now - 60:
                svc.recent.popleft()
            if len(svc.recent) >= svc.rate:
                wait = int(svc.recent[0] + 60 - now) + 1
                raise Refuse(429, "over the limit of %d requests a minute" % svc.rate, "rate", [("Retry-After", str(wait))])
            svc.recent.append(now)

    def read_body(self, svc):
        """본문을 다 받은 다음에 보내요. 그래야 키가 든 본문을 한 바이트도 내보내지 않고 막을 수 있어요."""
        req, body, size = self.req, bytearray(), 0      # 1바이트짜리 조각이 수없이 와도 메모리는 본문 크기만큼만 써요
        if req.length > svc.body:
            raise Refuse(413, "the body is larger than the limit", "body")
        if (req.length or req.chunked) and any(v.lower() == "100-continue" for v in req.all("expect")):
            self.request.sendall(b"HTTP/1.1 100 Continue\r\n\r\n")

        def take(count):
            while count:
                piece = min(count, 65536)
                if not self.server.spend(piece):
                    raise Refuse(503, "too many large requests at once", "busy")
                req.received += piece
                data = self.reader.read(piece)
                if len(data) < piece:
                    raise ConnectionError("closed")
                body.extend(data)
                count -= piece

        if not req.chunked:
            take(req.length)
            return body
        while True:
            line = read_line(self.reader, 1024)
            if not re.match(r"[0-9A-Fa-f]{1,8}\Z", line):       # 조각 뒤의 ;확장도 받지 않아요
                raise Refuse(400, "bad chunk", "smuggling")
            count = int(line, 16)
            size += count
            if size > svc.body:
                raise Refuse(413, "the body is larger than the limit", "body")
            take(count)
            if self.reader.read(2) != b"\r\n":                  # 마지막 조각 뒤의 trailer도 받지 않아요
                raise Refuse(400, "bad chunk", "smuggling")
            if count == 0:
                return body

    def send(self, svc, target, body):
        """진짜 키를 붙여 upstream에 보내고 (연결, 응답)을 돌려줘요."""
        req = self.req
        listed = set(t.strip().lower() for v in req.all("connection") for t in v.split(","))
        auth_name, auth = auth_value(svc.auth, svc.secret)
        if svc.scheme == "https":
            conn = http.client.HTTPSConnection(svc.host, svc.port, timeout=CONNECT_TIMEOUT, context=self.server.tls)
        else:
            conn = http.client.HTTPConnection(svc.host, svc.port, timeout=CONNECT_TIMEOUT)
        try:
            conn.connect()
            conn.sock.settimeout(UPSTREAM_TIMEOUT)
            conn.putrequest(req.method, target, skip_host=True, skip_accept_encoding=True)
            name = "[%s]" % svc.host if ":" in svc.host else svc.host
            conn.putheader("Host", name if svc.port == DEFAULT_PORT[svc.scheme] else "%s:%d" % (name, svc.port))
            for key, value in req.headers:
                low = key.lower().replace("_", "-")
                if not (low in DROP_REQUEST or low.startswith(DROP_REQUEST_PREFIX) or low in listed
                        or low == auth_name.lower().replace("_", "-")):
                    conn.putheader(key, value.encode("latin-1"))
            conn.putheader("Accept-Encoding", "identity")
            conn.putheader("Connection", "close")
            conn.putheader(auth_name, auth)
            if body or req.chunked or req.all("content-length"):
                conn.putheader("Content-Length", str(len(body)))
            conn.endheaders(body or None)
            return conn, conn.getresponse()
        except ssl.SSLCertVerificationError:
            conn.close()
            raise Refuse(502, "the upstream's certificate could not be verified", "certificate")
        except (OSError, http.client.HTTPException) as e:
            conn.close()
            raise Refuse(502, "could not reach the upstream", "upstream " + type(e).__name__)

    def pass_back(self, svc, host, resp):
        req, scrub = self.req, self.server.scrubber
        if resp.status < 200:
            raise Refuse(502, "the upstream wanted another protocol", "upstream 1xx")
        if resp.getheader("Content-Encoding", "identity").strip().lower() not in ("", "identity"):
            # 압축돼 있으면 안에 키가 있는지 볼 수 없어요. identity를 달라고 했으니 보통은 오지 않아요.
            raise Refuse(502, "the upstream sent a compressed answer", "upstream encoding")
        listed = set(t.strip().lower() for t in (resp.getheader("Connection") or "").split(","))
        headers = []
        for key, value in resp.getheaders():
            low = key.lower()
            if low in DROP_RESPONSE or low in listed or low.startswith("proxy-") or not HEADER_NAME.match(key):
                continue
            value = re.sub(r"[\x00-\x08\x0a-\x1f\x7f]+[ \t]*", " ", value)      # 접힌 줄이 새 헤더가 되지 않게
            if low in ("location", "link"):
                value = self.local_url(svc, host, low, value)
            headers.append((key, value))
        # 답 머리 전체를 걸러요.
        names, values = scrub.texts([k for k, _ in headers]), scrub.texts([v for _, v in headers])
        headers = [(k, v) for k, v in zip(names, values) if HEADER_NAME.match(k)]
        if req.method == "HEAD" or resp.status in (204, 304):
            return self.head(resp.status, headers)
        chunked = req.http11            # 1.0 손님은 조각을 몰라서, 끊기는 것이 끝이에요
        self.head(resp.status, headers + ([("Transfer-Encoding", "chunked")] if chunked else []))
        stream = scrub.fresh()
        # 받은 크기는 직접 세요. 3.11.8, 3.12.2보다 옛 파이썬의 read1()은 resp.length를 줄이지 않아요.
        want, got = resp.length, 0
        while True:
            data = resp.read1(65536 if want is None else min(65536, want - got))        # 온 만큼 바로 받아요(SSE)
            got += len(data)
            out = stream.feed(data, final=not data)
            if not data and want is not None and got < want:
                raise http.client.IncompleteRead(b"")       # 끝까지 오지 않았어요. 마지막 조각을 보내지 않고 끊어요
            if out:
                self.request.sendall(b"%x\r\n%s\r\n" % (len(out), out) if chunked else out)
                self.sent += len(out)
            if not data:
                break
        if chunked:
            self.request.sendall(b"0\r\n\r\n")

    def local_url(self, svc, host, header, value):
        """upstream 주소를 프록시 주소로. 다른 곳으로 가는 리다이렉트는 그대로 둬요(따라가지 않고, 진짜 키도 안 붙여요)."""
        mine = "http://%s/%s" % (host, svc.name)
        name = re.escape("[%s]" % svc.host if ":" in svc.host else svc.host)
        port = "(:%d)%s" % (svc.port, "?" if svc.port == DEFAULT_PORT[svc.scheme] else "")
        origin = re.compile(r"%s://%s%s(?=[/?#>]|\Z)" % (svc.scheme, name, port), re.I)
        if header == "link":
            return origin.sub(lambda m: mine, value)
        if value.startswith("/") and not value.startswith("//"):
            return mine + value
        m = origin.match(value)
        return mine + value[m.end():] if m else value


def another_user(sock):
    """같은 컴퓨터의 다른 사용자가 건 연결인가요? (리눅스에서만 알 수 있어요)
    세션은 QEMU의 명령줄에 있어서 ps로 남에게도 보여요. 그래서 이 프로그램과 같은 사용자(또는 root)의 연결만 받아요."""
    local, peer = sock.getsockname(), sock.getpeername()
    if not ipaddress.ip_address(peer[0].partition("%")[0]).is_loopback:
        return False                    # 다른 기계(--host로 열었을 때)는 여기서 알 수 없어요
    # 주소는 4바이트씩 이 CPU의 순서로 적혀 있어요. 손님 쪽 소켓은 (손님 주소, 우리 주소) 줄이에요.
    ends = []
    for host, port in (peer[:2], local[:2]):
        raw = socket.inet_pton(sock.family, host)
        ends.append("".join("%08X" % int.from_bytes(raw[i:i + 4], sys.byteorder) for i in range(0, len(raw), 4)) + ":%04X" % port)
    row = " ".join(ends)
    try:
        with open("/proc/net/tcp6" if sock.family == socket.AF_INET6 else "/proc/net/tcp") as f:
            owners = [int(line.split()[7]) for line in f if row in line]
    except OSError:
        return False
    return not owners or owners[0] not in (0, os.geteuid())


def same(given, want):
    return hmac.compare_digest(given.encode("latin-1", "replace"), want.encode())


def leak():
    return Refuse(403, "the request contains a real key, so the key is already inside the VM. replace that key", "leak")


class Server(socketserver.ThreadingMixIn, socketserver.TCPServer):
    daemon_threads = True
    request_queue_size = 64
    allow_reuse_address = os.name != "nt"      # Windows에서는 이 옵션이 남이 같은 포트를 가로채게 해요

    def __init__(self, address, services, log_path=None, ttl=0):
        if ":" in address[0]:
            self.address_family = socket.AF_INET6
        self.services = dict((s.name, s) for s in services)
        self.session = secrets.token_urlsafe(16)
        self.until = time.time() + ttl * 3600 if ttl else None
        self.lock = threading.Lock()
        self.log_lock = threading.Lock()
        self.slots = threading.BoundedSemaphore(MAX_CONNECTIONS)
        self.leaving = deque()          # 자리가 없어 돌려보내는 연결: (닫을 때, 소켓)
        self.buffered = 0
        self.tls = ssl.create_default_context()        # 인증서와 이름을 언제나 확인해요. 끄는 옵션은 없어요
        table = {}
        for s in services:
            s.token = "fxs_%s_%s" % (s.name, secrets.token_urlsafe(32))
            for real, stand_in in zip(encodings(s.secret, s.auth), encodings(s.token, s.auth)):
                table.setdefault(real, stand_in)
        self.scrubber = Scrubber(table)
        self.log_path, self.log_file = log_path, None
        if log_path:
            self.open_log()
        socketserver.TCPServer.__init__(self, address, Handler)

    def server_bind(self):
        if self.address_family == socket.AF_INET6:      # IPv4 손님이 IPv6 모양으로 오면 another_user가 못 찾아요
            self.socket.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
        socketserver.TCPServer.server_bind(self)

    def expired(self):
        return self.until is not None and time.time() > self.until

    def spend(self, size):
        with self.lock:
            if size > 0 and self.buffered + size > BODY_BUDGET:
                return False
            self.buffered += size
            return True

    def env_text(self, host):
        """셸이 읽을 수 있는 줄들. 값은 작은따옴표로 싸고, 값 안의 '는 '\\''로 바꿔요."""
        lines, git = [], []
        for s in self.services.values():
            url = "http://%s/%s" % (host, s.name)
            pairs = [(n, v.replace("${url}", url).replace("${token}", s.token)) for n, v in s.env]
            lines.append("# service %s: %s" % (s.name, " ".join([n for n, _ in pairs] + (["git"] if s.git else [])) or "-"))
            lines += [export(n, v) for n, v in pairs]
            for prefix in s.git:
                git.append(("url.%s/.insteadOf" % url, prefix))
            if s.git:
                # 주소에 토큰을 넣으면 git의 오류 글에 보여서, 헤더로 줘요. 이 주소로 갈 때만 붙어요.
                git.append(("http.%s/.extraHeader" % url, "Authorization: %s" % auth_value(("basic", "x-access-token"), s.token)[1]))
        if git:
            lines.append(export("GIT_CONFIG_COUNT", str(len(git))))
            for i, (key, value) in enumerate(git):
                lines += [export("GIT_CONFIG_KEY_%d" % i, key), export("GIT_CONFIG_VALUE_%d" % i, value)]
        return "\n".join(lines) + "\n"

    # -- 기록 ---------------------------------------------------------------------------------------------------

    def open_log(self):
        flags = os.O_WRONLY | os.O_CREAT | os.O_APPEND | getattr(os, "O_NOFOLLOW", 0)
        self.log_file = os.fdopen(os.open(self.log_path, flags, 0o600), "a", encoding="ascii")

    def log(self, req, status, sent, started, note):
        """JSON 한 줄. 쿼리와 헤더는 안 적고, 경로에 키나 토큰이 있으면 경로도 안 적어요."""
        seen = decoded(req.target)
        hide = self.scrubber.found_in(seen) or b"fxs_" in seen or self.session.encode() in seen
        line = {"t": round(started, 3), "service": req.service.name if req.service else None, "method": req.method,
                "path": "(hidden)" if hide else req.target.partition("?")[0][:300], "status": status, "in": req.received, "out": sent,
                "ms": int((time.time() - started) * 1000)}
        line.update(note)
        with self.log_lock:
            out = self.log_file or sys.stderr
            try:
                out.write(json.dumps(line) + "\n")
                out.flush()
                if self.log_file and self.log_file.tell() > LOG_LIMIT:
                    self.log_file.close()
                    os.replace(self.log_path, self.log_path + ".1")
                    self.open_log()
            except (OSError, ValueError):
                pass

    # -- 연결 수 한도 --------------------------------------------------------------------------------------------

    def process_request(self, request, client_address):
        if self.slots.acquire(blocking=False):
            socketserver.ThreadingMixIn.process_request(self, request, client_address)
        else:
            self.turn_away(request)

    def turn_away(self, request):
        """자리가 없다고 답해요. 손님을 맞는 고리 안이라 기다리면 안 돼요: 답은 커널에 맡기기만 하고 스레드도 안 띄워요.
        바로 닫으면 손님이 답을 못 받을 수 있어서(RST), 닫는 것은 1초 뒤에 service_actions가 해요."""
        started, body = time.time(), error_body("too many connections at once (at most %d). try again in a moment" % MAX_CONNECTIONS)
        try:
            request.setblocking(False)
            request.sendall(b"HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: %d\r\n"
                            b"Retry-After: 1\r\nConnection: close\r\n\r\n%s" % (len(body), body))
            request.shutdown(socket.SHUT_WR)
        except OSError:
            pass
        self.leaving.append((time.monotonic() + 1, request))
        self.log(Request(), 503, len(body), started, {"error": "connections"})

    def service_actions(self):
        """serve_forever가 연결마다, 그리고 0.5초마다 불러요."""
        while self.leaving and (self.leaving[0][0] < time.monotonic() or len(self.leaving) > MAX_CONNECTIONS):
            self.shutdown_request(self.leaving.popleft()[1])

    def process_request_thread(self, request, client_address):
        try:
            socketserver.ThreadingMixIn.process_request_thread(self, request, client_address)
        finally:
            self.slots.release()

    def handle_error(self, request, client_address):
        # 기본 동작은 traceback을 찍는데, 거기엔 무엇이 섞일지 몰라요.
        print("secret_proxy: a connection failed: %s" % getattr(sys.exc_info()[0], "__name__", "error"), file=sys.stderr)


def export(name, value):
    return "export %s='%s'" % (name, value.replace("'", "'\\''"))


# ---------------------------------------------------------------------------------------------------------------

def show(services):
    for s in services:
        print("service %s" % s.name)
        print("  upstream %s://%s:%d" % (s.scheme, s.host, s.port))
        print("  secret   found (from %s, not shown)" % ("an environment variable" if s.secret_from[0] == "env" else "a file"))
        print("  auth     %s" % " ".join(s.auth))
        for _, _, text in s.allow:
            print("  allow    %s" % text)
        if not s.allow:
            print("  allow    nothing (add 'allow' lines: every request is refused)")
        print("  limits   %s, body up to %d KiB" % ("%d requests a minute" % s.rate if s.rate else "no rate limit", s.body >> 10))
        names = [n for n, _ in s.env] + ["git (%s)" % g for g in s.git]
        print("  the VM gets: %s" % (", ".join(names) or "nothing"))


def vm_address(server):
    """VM이 부를 주소. 10.0.2.2는 QEMU 사용자 네트워크에서 본 이 컴퓨터(127.0.0.1)예요. 다른 주소에서 들으면 그 주소로 불러야 해요."""
    host, port = server.server_address[:2]
    ip = ipaddress.ip_address(host.partition("%")[0])
    if ip.is_loopback or ip.is_unspecified:
        ip = "10.0.2.2"
    return ("[%s]:%d" if ":" in str(ip) else "%s:%d") % (ip, port)


def main():
    parser = argparse.ArgumentParser(description="Keeps real API keys outside the Ferrox VM.")
    sub = parser.add_subparsers(dest="command")
    sub.required = True
    serve = sub.add_parser("serve", help="run the proxy")
    check = sub.add_parser("check", help="check the config file (never prints key values)")
    for p in (serve, check):
        p.add_argument("--config", default=DEFAULT_CONFIG)
    serve.add_argument("--port", type=int, default=8787)
    serve.add_argument("--host", default="127.0.0.1", help="address to listen on (default 127.0.0.1)")
    serve.add_argument("--log", help="append one JSON line per request to this file (default: stderr)")
    serve.add_argument("--ttl", type=float, default=24, help="hours until the stand-in tokens expire (default 24, 0 = never)")
    args = parser.parse_args()
    if args.command == "serve" and not 0 <= args.port <= 65535:
        print("secret_proxy: --port must be between 0 and 65535", file=sys.stderr)
        return 2
    try:
        services = load_config(args.config)
    except ConfigError as e:
        print("secret_proxy: %s: %s" % (args.config, e), file=sys.stderr)
        return 2
    if args.command == "check":
        show(services)
        print("ok")
        return 0
    if args.host not in ("127.0.0.1", "::1", "localhost"):
        print("secret_proxy: WARNING: listening on %s. other machines that reach this address can try to use the proxy" % args.host,
              file=sys.stderr)
    try:
        server = Server((args.host, args.port), services, args.log and os.path.expanduser(args.log), args.ttl)
    except OSError as e:
        print("secret_proxy: cannot start: %s%s" % (e.filename + ": " if e.filename else "", e.strerror), file=sys.stderr)
        return 1
    where = vm_address(server)
    print("secret proxy on %s port %d: %s" % (args.host, server.server_address[1], ", ".join(server.services)))
    print("start the VM with (microvm, pvh):")
    print("  MYOS_APPEND='ferrox.secrets=%s,%s'" % (where, server.session))
    print("or inside a running VM, as root:")
    print("  secrets connect %s %s" % (where, server.session), flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
