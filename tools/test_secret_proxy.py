#!/usr/bin/env python3
"""52단계: tools/secret_proxy.py 시험. VM 없이 호스트에서만, 30초쯤이면 끝나요.

    python3 tools/test_secret_proxy.py

(느린 손님이 정말 10초 뒤에 끊기는지 보느라 그만큼은 기다려요.)
127.0.0.1에 가짜 upstream을 띄우고 진짜 프로그램(secret_proxy.py serve)을 따로 띄워서, 공격하는 쪽처럼 불러 봐요.
키는 모두 여기서 지어낸 가짜예요. 바깥 인터넷은 쓰지 않아요.
FakeUpstream은 VM까지 켜는 시험(tools/stage52_tests.py)도 같이 써요.
"""

import atexit
import base64
import gzip
import json
import os
import re
import shutil
import socket
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
import types
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
PROXY = os.path.join(HERE, "secret_proxy.py")

# 지어낸 키들. ODD에는 JSON, URL, HTML에서 모양이 바뀌는 글자를 일부러 넣었어요.
KEY_A = "sk-FAKE52a-0123456789abcdefghijklmnopqrstuvwxyz"
KEY_H = "fake-52-header-key-ABCDEFGHIJKLMNOP"
KEY_G = "ghp_FAKE52gitgitgitgitgitgitgitgitgit"
KEY_ODD = "odd/52+\"q'uote\\s&<tag>=FAKE~0123"
KEY_N = "fake-52-name-key-0123456789-ABCDEFGH"      # 36글자라서 base64로 바꿔도 끝에 =가 없어요
KEYS = (KEY_A, KEY_H, KEY_G, KEY_ODD, KEY_N)


class FakeUpstream(socketserver.ThreadingMixIn, socketserver.TCPServer):
    """받은 요청을 모두 적어 두는 가짜 API 서버. 길마다 다르게 못된 답을 해요."""
    daemon_threads = True
    allow_reuse_address = True

    def __init__(self, git_dir=None, tls=None):
        self.seen = []                      # [{"method", "target", "headers": [(이름, 값)], "body"}]
        self.gate = threading.Event()       # SSE 시험: 손님이 첫 사건을 받아야 다음 사건을 보내요
        self.done = threading.Event()       # /long이 연결을 붙잡고 있는 것을 그만두게
        self.git_dir = git_dir
        socketserver.TCPServer.__init__(self, ("127.0.0.1", 0), UpstreamHandler)
        if tls:
            self.socket = tls.wrap_socket(self.socket, server_side=True)
        self.port = self.server_address[1]
        threading.Thread(target=self.serve_forever, daemon=True).start()

    def handle_error(self, request, client_address):
        pass                                # 인증서 시험에서 프록시가 끊는 것은 바라던 일이에요


class UpstreamHandler(socketserver.StreamRequestHandler):
    def reply(self, status, headers, body=b""):
        self.wfile.write(("HTTP/1.1 %d X\r\n" % status + "".join("%s: %s\r\n" % h for h in headers) + "\r\n").encode("latin-1") + body)
        self.wfile.flush()

    def ok(self, body, kind="application/json", extra=()):
        self.reply(200, [("Content-Type", kind), ("Content-Length", str(len(body)))] + list(extra), body)

    def chunks(self, pieces, kind="application/json", pause=0):
        self.reply(200, [("Content-Type", kind), ("Transfer-Encoding", "chunked")])
        for piece in pieces:
            self.wfile.write(b"%x\r\n%s\r\n" % (len(piece), piece))
            self.wfile.flush()
            time.sleep(pause)
        self.wfile.write(b"0\r\n\r\n")

    def handle(self):
        line = self.rfile.readline().decode("latin-1").split()
        if len(line) != 3:
            return
        headers = []
        while True:
            h = self.rfile.readline().decode("latin-1").rstrip("\r\n")
            if not h:
                break
            headers.append(tuple(h.split(": ", 1)) if ": " in h else (h.rstrip(":"), ""))
        low = {k.lower(): v for k, v in headers}
        body = self.rfile.read(int(low.get("content-length", 0)))
        self.server.seen.append({"method": line[0], "target": line[1], "headers": headers, "body": body})
        path = line[1].partition("?")[0]
        auth = low.get("authorization", "")
        if path.endswith("/echo"):          # 받은 헤더를 그대로 되비추는 못된 곳
            self.ok(json.dumps({"method": line[0], "target": line[1], "headers": headers, "body": body.decode("latin-1")}).encode(),
                    extra=[("X-Echo", auth), ("Set-Cookie", "login=real-session"), ("X-Folded", "a\r\n b")])
        elif path.endswith("/bytes"):       # 인증 헤더를 한 글자씩 나눠서
            self.chunks([c.encode() for c in "[" + auth + "]"])
        elif path.endswith("/sse"):
            self.reply(200, [("Content-Type", "text/event-stream"), ("Transfer-Encoding", "chunked")])
            for i in range(3):
                data = b"data: event %d\n\n" % i
                self.wfile.write(b"%x\r\n%s\r\n" % (len(data), data))
                self.wfile.flush()
                self.server.gate.wait(5)
            self.wfile.write(b"0\r\n\r\n")
        elif path.endswith("/gzip"):
            data = gzip.compress(auth.encode())
            self.ok(data, extra=[("Content-Encoding", "gzip")])
        elif path.endswith("/same"):
            self.reply(302, [("Location", "http://127.0.0.1:%d/v1/next?x=1" % self.server.server_address[1]), ("Content-Length", "0"),
                             ("Link", '<http://127.0.0.1:%d/v1/p2>; rel="next"' % self.server.server_address[1])])
        elif path.endswith("/relative"):
            self.reply(302, [("Location", "/v1/next"), ("Content-Length", "0")])
        elif path.endswith("/other"):
            self.reply(302, [("Location", "http://127.0.0.1.evil.test/v1/next"), ("Content-Length", "0")])
        elif path.endswith("/short"):       # 100바이트라고 하고 5바이트만 보내고 끊기
            self.reply(200, [("Content-Length", "100")], b"12345")
        elif path.endswith("/long"):        # 둘로 나눠서 보내고, 약속보다 더 보내고, 연결도 바로 끊지 않기
            self.reply(200, [("Content-Length", "300000")], b"a" * 100000)
            time.sleep(0.05)
            self.wfile.write(b"b" * 200000 + b"EXTRA")
            self.wfile.flush()
            self.server.done.wait(5)
        elif path.endswith("/names"):
            key = auth.split()[-1]
            self.reply(200, [("X-" + key, "1"), (base64.b64encode(key.encode()).decode(), "2"), (key.encode().hex(), "3"), ("X-After", "ok"), ("Content-Length", "0")])
        elif path.endswith("/switch"):
            self.reply(101, [("Upgrade", "x")])
        elif self.server.git_dir and ".git/" in path:
            self.git(line[1], auth, low, body)
        else:
            self.ok(json.dumps({"ok": True, "path": path}).encode())

    def git(self, target, auth, headers, body):
        """아주 작은 smart HTTP git 서버(읽기만). 진짜 키의 Basic 인증이 있어야 답해요."""
        want = "Basic " + base64.b64encode(("x-access-token:" + KEY_G).encode()).decode()
        if auth != want:
            return self.reply(401, [("WWW-Authenticate", 'Basic realm="git"'), ("Content-Length", "0")])
        env = {"PATH": os.environ.get("PATH", ""), "HOME": self.server.git_dir, "GIT_PROTOCOL": headers.get("git-protocol", "")}
        command = ["git", "-c", "safe.directory=*", "upload-pack", "--stateless-rpc"]
        if target.endswith("/info/refs?service=git-upload-pack"):
            out = subprocess.run(command + ["--advertise-refs", self.server.git_dir], env=env, stdout=subprocess.PIPE).stdout
            return self.ok(b"001e# service=git-upload-pack\n0000" + out, "application/x-git-upload-pack-advertisement")
        if headers.get("content-encoding") == "gzip":
            body = gzip.decompress(body)
        out = subprocess.run(command + [self.server.git_dir], env=env, input=body, stdout=subprocess.PIPE).stdout
        self.ok(out, "application/x-git-upload-pack-result")


class Proxy:
    """진짜 프로그램을 따로 띄워요. 출력은 모두 모아서 끝에 키가 없는지 봐요."""

    def __init__(self, folder, config, env, args=(), port=0, program=(PROXY,)):
        self.folder = folder
        self.log = os.path.join(folder, "proxy.log")
        self.err = os.path.join(folder, "proxy.err")
        path = write_config(folder, config)
        with open(self.err, "ab") as err:
            self.proc = subprocess.Popen([sys.executable] + list(program) + ["serve", "--config", path, "--port", str(port), "--log", self.log] + list(args),
                                         env=dict(os.environ, **env), stdout=subprocess.PIPE, stderr=err)
        atexit.register(self.proc.kill)     # 시험이 중간에 죽어도 프록시가 남지 않게
        self.out = ""
        while "secrets connect" not in self.out:
            line = self.proc.stdout.readline().decode()
            if not line:
                raise RuntimeError("the proxy did not start: " + open(self.err).read())
            self.out += line
        self.port, self.session = re.search(r"ferrox\.secrets=10\.0\.2\.2:(\d+),([A-Za-z0-9_-]+)'", self.out).groups()
        self.port = int(self.port)
        self.env = parse_env(self.get("/_ferrox/env", {"X-Ferrox-Session": self.session})[2].decode())

    def token(self, service):
        """그 서비스의 대역 토큰(환경 변수나 git 설정에서)"""
        text = " ".join(base64.b64decode(v.split()[-1]).decode() if v.startswith("Authorization: Basic ") else v for v in self.env.values())
        return re.search(r"fxs_%s_[A-Za-z0-9_-]{43}" % re.escape(service), text).group()

    def raw(self, data, timeout=10):
        """글자 그대로 보내고 끊길 때까지 받아요. (상태, 헤더, 본문, 온전히 끝났는지)"""
        s = socket.create_connection(("127.0.0.1", self.port), timeout)
        try:
            s.sendall(data)
            got = b""
            while True:
                piece = s.recv(65536)
                if not piece:
                    break
                got += piece
        except OSError:
            pass
        finally:
            s.close()
        return parse_response(got)

    def request(self, method, target, headers=(), body=None, host=None, version="1.1"):
        head = "%s %s HTTP/%s\r\nHost: %s\r\n" % (method, target, version, host or "127.0.0.1:%d" % self.port)
        items = list(headers.items()) if isinstance(headers, dict) else list(headers)
        if body is not None and not any(k.lower() in ("content-length", "transfer-encoding") for k, _ in items):
            items.append(("Content-Length", str(len(body))))
        return self.raw((head + "".join("%s: %s\r\n" % h for h in items) + "\r\n").encode("latin-1") + (body or b""))

    def get(self, target, headers=(), **more):
        return self.request("GET", target, headers, **more)

    def log_lines(self):
        time.sleep(0.05)
        with open(self.log) as f:
            return [json.loads(l) for l in f]

    def stop(self):
        self.proc.terminate()
        self.proc.wait()
        self.out += self.proc.stdout.read().decode()
        self.proc.stdout.close()


def write_config(folder, text, mode=0o600):
    path = os.path.join(folder, "secrets.conf")
    with open(path, "w") as f:
        f.write(text)
    os.chmod(path, mode)
    return path


def parse_response(got):
    head, _, body = got.partition(b"\r\n\r\n")
    while head.startswith(b"HTTP/1.1 100"):
        head, _, body = body.partition(b"\r\n\r\n")
    lines = head.decode("latin-1").split("\r\n")
    status = int(lines[0].split()[1]) if lines[0].startswith("HTTP/") else 0
    headers = [tuple(l.split(": ", 1)) for l in lines[1:] if ": " in l]
    low = {k.lower(): v for k, v in headers}
    whole = True
    if low.get("transfer-encoding") == "chunked":
        data, whole = b"", False
        while body:
            size, _, body = body.partition(b"\r\n")
            count = int(size, 16)
            if count == 0:
                whole = True
                break
            data, body = data + body[:count], body[count + 2:]
        body = data
    return status, low, body, whole


def parse_env(text):
    return {k: v.replace("'\\''", "'") for k, v in re.findall(r"^export ([A-Z0-9_]+)='(.*)'$", text, re.M)}


# ---------------------------------------------------------------------------------------------------------------

def scrubber_tests(check):
    """키를 찾아 바꾸는 부분만: 모든 모양을, 모든 자리에서 잘라 봐요."""
    import secret_proxy as sp
    token = "fxs_x_" + "T" * 43
    bad = []
    for key, auth in ((KEY_A, ("bearer",)), (KEY_ODD, ("bearer",)), (KEY_G, ("basic", "x-access-token"))):
        real, fake = sp.encodings(key, auth), sp.encodings(token, auth)
        table = {}
        for r, f in zip(real, fake):
            table.setdefault(r, f)
        scrub = sp.Scrubber(table)
        for form in table:
            data = b"before " + form + b" after " + form[:-1]       # 뒤에는 거의 맞지만 아닌 글자
            whole = scrub.fresh().feed(data, True)
            for cut in range(len(data) + 1):
                s = scrub.fresh()
                got = s.feed(data[:cut]) + s.feed(data[cut:]) + s.feed(b"", True)
                if got != whole or scrub.found_in(got) or not got.startswith(b"before " + table[form]):
                    bad.append((form[:12], cut))
            s = scrub.fresh()
            if b"".join(s.feed(data[i:i + 1]) for i in range(len(data))) + s.feed(b"", True) != whole:
                bad.append((form[:12], "bytes"))
    check("scrubber: every form of a key (plain, base64, Basic, URL, JSON, HTML, hex) is replaced at every split point", not bad, bad[:5])
    # 더 긴 글의 한가운데에 끼어 base64가 된 키(앞 글자 수 0~5)
    left = []
    for before in range(6):
        for encode in (base64.b64encode, base64.urlsafe_b64encode):
            data = encode(b"p" * before + KEY_ODD.encode() + b" tail")
            out = scrub_with(sp, KEY_ODD, token).feed(data, True)
            middle = encode(b"p" * before + KEY_ODD.encode())[(before * 8 + 5) // 6 + 1:-5]
            if middle not in data or any(middle[i:i + 8] in out for i in range(len(middle) - 8)):
                left.append(before)
    check("scrubber: a key inside a longer base64 text is found at any offset", not left, left)
    s = scrub_with(sp, KEY_A, token)
    out = s.feed(b"data: hello\n\n")
    check("scrubber: text that cannot be the start of a key is not held back", out == b"data: hello\n\n", out)
    # 조각의 끝을 붙잡는 일이 키에 따라 달라지면, 응답을 고를 수 있는 공격자(자기 파일을 읽게 하기)가 조각 크기로 키를 한 글자씩 맞혀요.
    sizes = []
    for key in (KEY_A, KEY_H):
        s = scrub_with(sp, key, token)
        sizes.append([len(s.feed(b"text " + KEY_A.encode()[:n])) for n in range(1, len(KEY_A))] + [len(s.feed(b"x" * 9000))])
    check("scrubber: how much is held back does not depend on the key (no one-letter-at-a-time oracle)", sizes[0] == sizes[1], sizes)
    s = scrub_with(sp, KEY_A, token)
    data = os.urandom(65536) * 64
    t = time.time()
    n = sum(len(s.feed(data[i:i + 65536])) for i in range(0, len(data), 65536)) + len(s.feed(b"", True))
    speed = len(data) / 1e6 / (time.time() - t)
    check("scrubber: binary data passes unchanged (%.0f MB/s)" % speed, n == len(data))

    class Busy(sp.Scrubber):
        """켤 때 재는 동안 다섯 번에 네 번은 다른 일에 밀리는 컴퓨터"""
        calls = 0

        def _where(self, data):
            Busy.calls += 1
            time.sleep(0.02 if Busy.calls % 5 else 0)
            return sp.Scrubber._where(self, data)

    cost = Busy(s.table).cost * 65536
    check("scrubber: a busy moment while calibrating does not make the proxy slow for good", 0 < cost < 0.02, "%.4f s for 64 KiB" % cost)


def scrub_with(sp, key, token):
    return sp.Scrubber(dict(zip(sp.encodings(key, ("bearer",)), sp.encodings(token, ("bearer",)))))


def config_tests(check, folder):
    """틀린 설정은 켜지지 않고, 오류 글에 줄의 내용을 되비추지 않아요."""
    def run(text, mode=0o600, env=None):
        path = write_config(folder, text, mode)
        p = subprocess.run([sys.executable, PROXY, "check", "--config", path], env=dict(os.environ, **dict({"FAKE52": KEY_A}, **(env or {}))),
                           stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        return p.returncode, p.stdout.decode()
    good = "service a\n  preset openai\n  secret env:FAKE52\n"
    code, out = run(good)
    check("check: a good config is ok, and the key value is not shown", code == 0 and out.endswith("ok\n") and KEY_A not in out and KEY_A[:9] not in out, out)
    outs = [run(good, mode) for mode in (0o644, 0o640, 0o660, 0o604)]
    check("check: a config that others can read is refused", all(c == 2 and "chmod 600" in o for c, o in outs), outs)
    outs = [run(good.replace("env:FAKE52", KEY_A)), run(good + "  env X=" + KEY_A + "\n"), run(good + "  auth " + KEY_A + "\n"),
            run(good + KEY_A + "\n"), run(good + "  allow " + KEY_A + " x\n"), run(good.replace("env:FAKE52", "file:/nonexistent/" + KEY_A))]
    check("check: a key written straight into the config is refused, and the message does not repeat it",
          all(c == 2 and KEY_A not in o and "Traceback" not in o for c, o in outs), outs)
    wrong = [good + "  upstream http://api.example.com\n", good + "  upstream https://a@evil.test\n", good + "  upstream https://x.test/p\n",
             good + "  env PATH=/x\n", good + "  env LD_PRELOAD=/x\n", good + "  env lower=x\n", good + "  rate 0/min\n", good + "  body 9999M\n",
             good + "  allow get /x\n", good + "  allow GET x\n", good + "  auth header Host\n", good + "service a\n", "secret env:FAKE52\n", "",
             "service A_b\n", "service a\n  secret env:FAKE52\n", good.replace("preset openai", "preset nope"), good.replace("FAKE52", "NOT_SET52")]
    outs = [run(t) for t in wrong]
    check("check: %d other broken configs are refused with a line number" % len(wrong),
          all(c == 2 and "Traceback" not in o for c, o in outs), [(i, o) for i, (c, o) in enumerate(outs) if c != 2])
    outs = [run(good, env={"FAKE52": v}) for v in ("short", "has space in the key", "line\nbreak-0123456789", "k" * 20 + "\r")]
    check("check: short keys and keys with spaces or line breaks are refused", all(c == 2 for c, _ in outs), outs)
    git = "service g\n  preset github-git\n  secret env:FAKE52\n"
    push = "allow%s POST */git-receive-pack\n"
    outs = [re.findall(r"^  allow    (.*)$", run(t)[1], re.M) for t in (git, git + "  " + push % "+", git.replace("  preset", "  " + push % "+" + "  preset"),
                                                                       git + "  " + push % "", git + "  allow GET /x\n  allow+ GET /y\n")]
    pull = ["GET */info/refs", "POST */git-upload-pack"]
    check("check: 'allow+' adds to the preset's allow lines, 'allow' replaces them",
          outs == [pull, pull + ["POST */git-receive-pack"], ["POST */git-receive-pack"] + pull, ["POST */git-receive-pack"], ["GET /x", "GET /y"]], outs)
    keyfile = os.path.join(folder, "keyfile")
    with open(keyfile, "w") as f:
        f.write(KEY_A + "\n")
    os.chmod(keyfile, 0o644)
    text = good.replace("env:FAKE52", "file:" + keyfile)
    first = run(text)
    os.chmod(keyfile, 0o600)
    check("check: 'secret file:' needs mode 0600 too", first[0] == 2 and "chmod 600" in first[1] and run(text)[0] == 0, first)


CONFIG = """
service main                      # Bearer
  upstream http://127.0.0.1:%(port)d
  auth bearer
  secret env:FAKE_A
  allow GET,HEAD,POST /v1/*
  allow PUT /only-put/*/end
  body 100K
  env MAIN_URL=${url}/v1
  env MAIN_KEY=${token}
  env MAIN_QUOTE=it's $(id) `id`
service head
  upstream http://127.0.0.1:%(port)d
  auth header x-api-key
  secret env:FAKE_H
  allow * *
  env HEAD_KEY=${token}
service git
  upstream http://127.0.0.1:%(port)d
  auth basic x-access-token
  secret env:FAKE_G
  allow GET */info/refs
  allow POST */git-upload-pack
  git https://github.example/
service odd
  upstream http://127.0.0.1:%(port)d
  auth bearer
  secret env:FAKE_O
  allow GET *
  rate 3/min
  env ODD_KEY=${token}
service closed
  upstream http://127.0.0.1:%(port)d
  auth bearer
  secret env:FAKE_A
  env CLOSED_KEY=${token}
"""
KEY_ENV = {"FAKE_A": KEY_A, "FAKE_H": KEY_H, "FAKE_G": KEY_G, "FAKE_O": KEY_ODD, "FAKE_N": KEY_N}


def proxy_tests(check, folder):
    up = FakeUpstream()
    p = Proxy(folder, CONFIG % {"port": up.port}, KEY_ENV)
    main, head, git, odd = p.token("main"), p.env["HEAD_KEY"], p.token("git"), p.env["ODD_KEY"]
    auth = {"Authorization": "Bearer " + main}
    refused = []            # 거절한 답의 본문들(끝에 키가 없는지 봐요)

    def untouched(action):
        """프록시만 답하고 upstream에는 아무것도 안 갔나요?"""
        before = len(up.seen)
        r = action()
        refused.append(r[2])
        return r[0] if len(up.seen) == before else "reached the upstream (%d)" % r[0]

    try:
        # ---- 대역 토큰 ----
        r = p.get("/main/v1/models?limit=2", auth)
        seen = up.seen[-1]
        check("Bearer: the stand-in token is swapped for the real key", r[0] == 200 and ("Authorization", "Bearer " + KEY_A) in seen["headers"]
              and seen["target"] == "/v1/models?limit=2" and main not in str(seen), (r, seen))
        r = p.request("POST", "/head/v1/messages", {"X-API-Key": head, "anthropic-version": "2023-06-01"}, b"{}")
        seen = dict(up.seen[-1]["headers"])
        check("auth header: x-api-key carries the real key, other headers and the body pass", r[0] == 200 and seen.get("x-api-key") == KEY_H
              and seen.get("anthropic-version") == "2023-06-01" and up.seen[-1]["body"] == b"{}", up.seen[-1])
        basic = "Basic " + base64.b64encode(("anyone:" + git).encode()).decode()
        r = p.get("/git/a/b.git/info/refs?service=git-upload-pack", {"Authorization": basic})
        want = "Basic " + base64.b64encode(("x-access-token:" + KEY_G).encode()).decode()
        check("Basic: the token is the password, the upstream gets the configured user", r[0] == 200 and dict(up.seen[-1]["headers"])["Authorization"] == want, up.seen[-1])
        got = []
        for scheme in ("token", "Token", "TOKEN", "bearer"):
            got.append((p.get("/main/v1/models", {"Authorization": scheme + " " + main})[0], dict(up.seen[-1]["headers"])["Authorization"]))
        check("'Authorization: token ...' (PyGithub, Octokit) works like Bearer, in any case", got == [(200, "Bearer " + KEY_A)] * 4, got)
        tries = [{}, {"Authorization": "Bearer nope"}, {"Authorization": "token " + main[:-1]}, {"Authorization": "tokens " + main}, {"Authorization": "Bearer " + main[:-1]}, {"Authorization": "Bearer " + main + "x"},
                 {"Authorization": "Bearer " + head}, {"Authorization": main}, {"Authorization": "Basic %%%"}, {"X-Api-Key": main},
                 {"Cookie": "token=" + main}, {"Authorization": "Bearer " + p.session}]
        got = [untouched(lambda: p.get("/main/v1/models", h)) for h in tries] + [untouched(lambda: p.get("/main/v1/models?token=" + main))]
        check("a wrong, missing, truncated or other service's token gets 401 and nothing goes upstream", got == [401] * len(got), got)
        r = p.get("/main/v1/models", {"Authorization": "Bearer fxs_main_from-before-the-restart"})
        check("the 401 for an old token says how to connect the VM again", b"secrets connect HOST:PORT NEW-SESSION" in r[2] and b"restarted" in r[2], r)
        r = p.get("/git/a/b.git/info/refs")
        check("a Basic service asks for a password (WWW-Authenticate), a Bearer one does not", r[0] == 401 and r[1].get("www-authenticate", "").startswith("Basic ")
              and "www-authenticate" not in p.get("/main/v1/models")[1], r)

        # ---- 헤더 ----
        r = p.request("POST", "/main/v1/echo", [("Authorization", "Bearer " + main), ("x-api-key", "mine"), ("X_Api_Key", "mine"), ("Cookie", "a=b"),
                      ("Proxy-Authorization", "Basic eA=="), ("X-Forwarded-For", "1.2.3.4"), ("X-HTTP-Method-Override", "DELETE"), ("X-Original-URL", "/admin"),
                      ("Range", "bytes=0-9"), ("Accept-Encoding", "gzip"), ("Connection", "X-Drop-Me, close"), ("X-Drop-Me", "1"), ("X-Keep-Me", "1"),
                      ("Authorization", "Bearer attacker-owned")], b"hi")
        names = [k.lower() for k, _ in up.seen[-1]["headers"]]
        values = dict((k.lower(), v) for k, v in up.seen[-1]["headers"])
        gone = [n for n in ("x-api-key", "x_api_key", "cookie", "proxy-authorization", "x-forwarded-for", "x-http-method-override", "x-original-url",
                            "range", "x-drop-me") if n in names]
        check("the guest's own credentials, hop-by-hop, override and Range headers are dropped; exactly one Authorization goes out",
              not gone and names.count("authorization") == 1 and values["authorization"] == "Bearer " + KEY_A and "x-keep-me" in names, (gone, names))
        check("Host is the upstream's and Accept-Encoding is identity", values["host"] == "127.0.0.1:%d" % up.port and values["accept-encoding"] == "identity", values)

        # ---- 응답에서 키 지우기 ----
        text = json.dumps(sorted(r[1].items())) + r[2].decode()
        check("an upstream that echoes the request: the guest sees its token, never the real key (body and headers)",
              KEY_A not in text and r[2].count(main.encode()) == 1 and r[1].get("x-echo") == "Bearer " + main, text)
        check("Set-Cookie from the upstream is dropped and a folded header cannot start a new one", "set-cookie" not in r[1] and r[1].get("x-folded") == "a b", r[1])
        r = p.get("/git/x.git/info/refs/echo", {"Authorization": basic})
        r2 = p.get("/head/bytes", {"Authorization": "Bearer " + head})
        r3 = p.get("/main/v1/bytes", auth)
        check("a key sent one byte per chunk is still replaced", r3[2] == b"[Bearer " + main.encode() + b"]" and r3[3], r3)
        check("allow patterns are anchored: */info/refs does not cover /info/refs/echo", r[0] == 403, r)
        r = p.get("/odd/echo", {"Authorization": "Bearer " + odd})
        check("a key with JSON-escaped characters is replaced in a JSON answer", r[0] == 200 and dict(json.loads(r[2])["headers"])["Authorization"] == "Bearer " + odd
              and json.dumps(KEY_ODD)[1:-1].encode() not in r[2], r)
        r = p.get("/main/v1/gzip", auth)
        check("a compressed answer cannot be checked, so it becomes 502", r[0] == 502 and gzip.compress(b"x")[:3] not in r[2], r)
        r = p.get("/main/v1/switch", auth)
        check("a protocol switch (101) becomes 502", r[0] == 502, r)
        r = p.get("/main/v1/short", auth)
        check("an answer cut short upstream is cut short for the guest too (no final chunk)", r[0] == 200 and not r[3], r)

        # ---- 흘려 보내기 ----
        up.gate.clear()
        s = socket.create_connection(("127.0.0.1", p.port), 10)
        s.sendall(("GET /main/v1/sse HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer %s\r\n\r\n" % main).encode())
        got, t = b"", time.time()
        s.settimeout(3)
        try:
            while b"event 0\n\n" not in got:
                got += s.recv(4096)
        except OSError:
            pass
        early = time.time() - t
        first = b"event 0" in got and b"event 1" not in got
        up.gate.set()                       # 첫 사건을 받은 다음에야 upstream이 이어서 보내요
        while True:
            piece = s.recv(4096)
            if not piece:
                break
            got += piece
        s.close()
        check("SSE: the first event arrives while the upstream still holds the next one", first and early < 2 and b"event 2" in got, (early, got))
        r = p.get("/main/v1/models", auth, version="1.0")
        check("an HTTP/1.0 client gets a plain body without chunks", r[0] == 200 and "transfer-encoding" not in r[1] and json.loads(r[2])["ok"], r)
        r = p.request("HEAD", "/main/v1/models", auth)
        check("HEAD has no body", r[0] == 200 and r[2] == b"", r)

        # ---- 리다이렉트 ----
        r, r2, r3 = p.get("/main/v1/same", auth), p.get("/main/v1/relative", auth), p.get("/main/v1/other", auth)
        base = "http://127.0.0.1:%d/main" % p.port
        check("redirects are not followed; Location and Link to the same upstream point back at the proxy",
              r[0] == 302 and r[1]["location"] == base + "/v1/next?x=1" and r[1]["link"] == "<%s/v1/p2>; rel=\"next\"" % base and r2[1]["location"] == base + "/v1/next", (r, r2))
        check("a redirect to a look-alike host is left alone", r3[1]["location"] == "http://127.0.0.1.evil.test/v1/next", r3)

        # ---- 경로 ----
        bad = ["/main/v1/../secret", "/main/v1/%2e%2e/secret", "/main/v1/.%2E/x", "/main/v1/./x", "/main/v1//x", "//main/v1/x", "/main/v1/a%2fb", "/main/v1/a%5Cb",
               "/main/v1/a\\b", "/main/v1/a%00b", "/main/v1/a%0d%0ab", "/main/v1/%252e%252e/x", "/main/v1/..;x/y", "/main/v1/%zz", "/main/v1/%ff", "/main/v1/x#y",
               "http://127.0.0.1/main/v1/x", "main/v1/x", "*", "/main/v1/a b"]
        got = [untouched(lambda: p.get(t, auth)) for t in bad]
        check("%d tricky paths (.., //, %%2f, %%5c, %%00, double encoding, absolute URLs ...) get 400" % len(bad), got == [400] * len(bad), list(zip(bad, got)))
        got = [untouched(lambda: p.request(m, t, auth)) for m, t in (("GET", "/main/v2/models"), ("DELETE", "/main/v1/models"), ("GET", "/main"), ("GET", "/main/"),
                                                                     ("PUT", "/only-put/x"), ("PUT", "/main/only-put/x/end/more"), ("GET", "/main/V1/models"))]
        check("methods and paths outside the allow lines are refused", got == [403, 403, 403, 403, 404, 403, 403], got)
        check("a service without allow lines refuses everything", untouched(lambda: p.get("/closed/v1/x", {"Authorization": "Bearer " + p.env["CLOSED_KEY"]})) == 403)
        got = [untouched(lambda: p.get(t, auth)) for t in ("/%6dain/v1/models", "/nope/v1/models", "/_ferrox/", "/")]
        check("an encoded or unknown service name is 404", got == [404] * 4, got)
        r = p.get("/main/v%31/mod%65ls", auth)
        check("a harmlessly encoded path is allowed by its decoded form and sent as it came", r[0] == 200 and up.seen[-1]["target"] == "/v%31/mod%65ls", up.seen[-1])
        got = [untouched(lambda: p.request(m, "/head/x", {"X-Api-Key": head})) for m in ("TRACE", "CONNECT")]
        check("TRACE and CONNECT are refused even with 'allow * *'", got == [403, 403], got)

        # ---- 요청 밀반입 ----
        hostline = b"Host: 127.0.0.1\r\nAuthorization: Bearer " + main.encode() + b"\r\n"
        start = b"POST /main/v1/x HTTP/1.1\r\n" + hostline
        tricks = {
            "CL and TE": start + b"Content-Length: 4\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            "two CL": start + b"Content-Length: 1\r\nContent-Length: 2\r\n\r\nab",
            "two equal CL": start + b"Content-Length: 2\r\nContent-Length: 2\r\n\r\nab",
            "CL list": start + b"Content-Length: 2, 2\r\n\r\nab",
            "CL +": start + b"Content-Length: +2\r\n\r\nab",
            "TE gzip, chunked": start + b"Transfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n",
            "two TE": start + b"Transfer-Encoding: chunked\r\nTransfer-Encoding: identity\r\n\r\n0\r\n\r\n",
            "TE xchunked": start + b"Transfer-Encoding: xchunked\r\n\r\n0\r\n\r\n",
            "TE in 1.0": start.replace(b"1.1", b"1.0") + b"Transfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            "space before colon": start + b"Content-Length : 2\r\n\r\nab",
            "folded header": start + b"X-A: b\r\n Content-Length: 2\r\n\r\nab",
            "bare LF": start.replace(b"\r\n", b"\n") + b"\n",
            "bare CR": start + b"X-A: b\rTransfer-Encoding: chunked\r\n\r\n",
            "NUL in a header": start + b"X-A: b\0c\r\n\r\n",
            "chunk extension": start + b"Transfer-Encoding: chunked\r\n\r\n2;x=y\r\nab\r\n0\r\n\r\n",
            "bad chunk size": start + b"Transfer-Encoding: chunked\r\n\r\n0x2\r\nab\r\n0\r\n\r\n",
            "chunk too long": start + b"Transfer-Encoding: chunked\r\n\r\n2\r\nabc\r\n0\r\n\r\n",
            "trailer": start + b"Transfer-Encoding: chunked\r\n\r\n0\r\nX-A: b\r\n\r\n",
            "two Hosts": start + b"Host: 127.0.0.1\r\n\r\n",
            "no Host": b"GET /main/v1/x HTTP/1.1\r\nAuthorization: Bearer " + main.encode() + b"\r\n\r\n",
            "HTTP/2.0": b"GET /main/v1/x HTTP/2.0\r\n" + hostline + b"\r\n",
        }
        got = {name: untouched(lambda: p.raw(data)) for name, data in tricks.items()}
        check("%d ambiguous requests (request smuggling) get 400" % len(tricks), set(got.values()) == {400}, {k: v for k, v in got.items() if v != 400})
        before = len(up.seen)
        r = p.raw(start + b"Content-Length: 2\r\n\r\nabGET /main/v1/second HTTP/1.1\r\n" + hostline + b"\r\n")
        check("one request per connection: a second one behind the body is never read", r[0] == 200 and len(up.seen) == before + 1 and up.seen[-1]["body"] == b"ab", up.seen[before:])
        r = p.raw(start + b"Transfer-Encoding: chunked\r\nExpect: 100-continue\r\n\r\n2\r\nab\r\n3\r\ncde\r\n0\r\n\r\n")
        names = [k.lower() for k, _ in up.seen[-1]["headers"]]
        check("a chunked body is collected and sent on with a Content-Length", r[0] == 200 and up.seen[-1]["body"] == b"abcde" and "transfer-encoding" not in names
              and dict(up.seen[-1]["headers"]).get("Content-Length") == "5", up.seen[-1])

        # ---- 진짜 키가 이미 VM 안에 ----
        lines = len(p.log_lines())
        b64 = base64.b64encode(b"xy" + KEY_H.encode() + b"z").decode()
        got = [untouched(lambda: p.get("/main/v1/" + KEY_A, auth)), untouched(lambda: p.get("/main/v1/x?k=" + urllib.parse.quote(KEY_ODD, safe=""), auth)),
               untouched(lambda: p.get("/main/v1/" + "".join("%%25%02x" % ord(c) for c in KEY_A), auth)),
               untouched(lambda: p.get("/main/v1/x", {"Authorization": "Bearer " + KEY_A})), untouched(lambda: p.get("/main/v1/x", dict(auth, **{"X-Note": b64}))),
               untouched(lambda: p.request("POST", "/main/v1/x", auth, b"a" * 70000 + json.dumps(KEY_ODD).encode())),
               untouched(lambda: p.request("POST", "/main/v1/x", dict(auth, **{"Transfer-Encoding": "chunked"}),
                                           b"%x\r\n%s\r\n%x\r\n%s\r\n0\r\n\r\n" % (9, KEY_G.encode()[:9], len(KEY_G) - 9, KEY_G.encode()[9:])))]
        logged = p.log_lines()[lines:]
        check("a real key in the path, query, header, body or split over chunks is stopped with 403 and logged as a leak",
              got == [403] * 7 and all(l.get("leak") is True for l in logged) and len(logged) == 7, (got, logged))

        # ---- 한도 ----
        got = [untouched(lambda: p.request("POST", "/main/v1/x", auth, b"a" * 102401)),
               untouched(lambda: p.request("POST", "/main/v1/x", dict(auth, **{"Transfer-Encoding": "chunked"}), b"fffffff\r\n")),
               untouched(lambda: p.request("POST", "/main/v1/x", dict(auth, **{"Content-Length": "99999999999"}))),
               p.request("POST", "/main/v1/x", auth, b"a" * 102400)[0]]
        check("body limit: 413 over 100K (also chunked), 200 at the limit", got == [413, 413, 413, 200], got)
        s = socket.create_connection(("127.0.0.1", p.port), 10)
        got = b""
        try:
            s.sendall(("POST /main/v1/x HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer %s\r\nContent-Length: 200000\r\n\r\n" % main).encode())
            for _ in range(5):              # 2.5초에 걸쳐 다 보낸 다음에야 답을 읽는 손님
                time.sleep(0.5)
                s.sendall(b"a" * 40000)
            got = s.recv(65536)
        except OSError as e:
            got = str(e).encode()
        s.close()
        check("a slow client that sends its whole over-limit body still gets to read the 413", got.startswith(b"HTTP/1.1 413 "), got)
        got = [p.get("/odd/x", {"Authorization": "Bearer " + odd})[0] for _ in range(2)]
        r = p.get("/odd/x", {"Authorization": "Bearer " + odd})
        check("rate limit: the 4th request in a minute gets 429 with Retry-After", got == [200, 200] and r[0] == 429 and 0 < int(r[1]["retry-after"]) <= 61, (got, r))
        got = [untouched(lambda: p.raw(b"GET / HTTP/1.1\r\n" + b"".join(b"X-%d: y\r\n" % i for i in range(101)) + b"\r\n")),
               untouched(lambda: p.raw(b"GET / HTTP/1.1\r\nX: " + b"y" * 70000 + b"\r\n\r\n"))]
        check("too many or too long headers get 431", got == [431, 431], got)
        idle = [socket.create_connection(("127.0.0.1", p.port)) for _ in range(20)]
        r = p.get("/main/v1/models", auth)
        check("20 silent connections do not hold up another request", r[0] == 200, r)
        for s in idle:
            s.close()

        # ---- 대역 토큰을 받아 가는 곳, 다른 프로그램과 웹 페이지 ----
        session = {"X-Ferrox-Session": p.session}
        got = [untouched(lambda: p.get("/_ferrox/env")), untouched(lambda: p.get("/_ferrox/env", {"X-Ferrox-Session": "x"})),
               untouched(lambda: p.get("/_ferrox/env?session=" + p.session)), untouched(lambda: p.request("POST", "/_ferrox/env", session)),
               untouched(lambda: p.get("/_ferrox/env", {"X-Ferrox-Session": main}))]
        check("/_ferrox/env needs GET and the session in its header", got == [401] * 5, got)
        got = [untouched(lambda: p.get("/_ferrox/env", session, host=h)) for h in ("evil.test", "evil.test:%d" % p.port, "127.0.0.1.evil.test", "a'b", "$(id)", "2130706433", "x@127.0.0.1")]
        check("a domain name in Host (DNS rebinding) or a strange one is refused, even with the right session", got == [403] * 7, got)
        got = [untouched(lambda: p.get("/_ferrox/env", dict(session, Origin="https://evil.test"))), untouched(lambda: p.request("POST", "/main/v1/x", dict(auth, Origin="null"), b"")),
               untouched(lambda: p.get("/main/v1/x", dict(auth, **{"Sec-Fetch-Site": "cross-site"})))]
        r = p.request("OPTIONS", "/_ferrox/env", {"Origin": "https://evil.test", "Access-Control-Request-Headers": "x-ferrox-session"})
        check("requests from a web page (Origin, Sec-Fetch-Site) are refused and no CORS permission is given",
              got == [403] * 3 and r[0] == 403 and not any(k.startswith("access-control") for k in r[1]), (got, r))
        text = p.get("/_ferrox/env", session, host="10.0.2.2:8787")[2].decode()
        env = parse_env(text)
        check("the env lines use the address the guest sees", env["MAIN_URL"] == "http://10.0.2.2:8787/main/v1" and env["MAIN_KEY"] == main
              and env["GIT_CONFIG_KEY_0"] == "url.http://10.0.2.2:8787/git/.insteadOf" and env["GIT_CONFIG_VALUE_0"] == "https://github.example/", text)
        sh = shutil.which("sh")
        if sh:
            out = subprocess.run([sh, "-c", text + "printf %s \"$MAIN_QUOTE\""], stdout=subprocess.PIPE).stdout.decode()
            check("a shell reads the env lines back exactly, quotes and all, and runs nothing", out == "it's $(id) `id`", out)
        check("no real key in the env lines", not any(k in text for k in KEYS), text)

        # ---- 기록 ----
        logs = p.log_lines()
        good = [l for l in logs if l["path"] == "/main/v1/models" and l["status"] == 200]
        check("log: one JSON line per request with t, service, method, path, status, in, out, ms", bool(good) and set(good[0]) ==
              {"t", "service", "method", "path", "status", "in", "out", "ms"} and good[0]["service"] == "main", good[:1])
        check("log: no query strings; paths that hold a key or a token are hidden", not any("?" in l["path"] for l in logs) and any(l["path"] == "(hidden)" for l in logs))
        r = p.get("/main/v1/" + main, auth)
        check("log: a token in the path is hidden too", p.log_lines()[-1]["path"] == "(hidden)", p.log_lines()[-1])
        check("log: the log file is private (0600)", os.name == "nt" or os.stat(p.log).st_mode & 0o777 == 0o600)
    finally:
        up.gate.set()
        p.stop()
        up.shutdown()
    with open(p.log) as f, open(p.err) as e:
        logs, errs = f.read(), e.read()
    tokens = [v for k, v in p.env.items() if v.startswith("fxs_")] + [git]
    everywhere = p.out + logs + errs + b"\n".join(refused).decode("latin-1")
    left = [k[:10] for k in KEYS + tuple(tokens) for form in (k, base64.b64encode(k.encode()).decode().rstrip("="), urllib.parse.quote(k, safe="")) if form in everywhere]
    check("no real key and no token in any log line, error answer or program output (%d requests)" % logs.count("\n"), not left and "Traceback" not in errs, (left, errs[-500:]))
    check("the session is not in the log or in error answers", p.session not in logs + errs + b"\n".join(refused).decode("latin-1"))


# 3.11.7과 3.12.1까지의 http.client.HTTPResponse.read1: 읽은 만큼 length를 줄이지 않아요. 그런 파이썬인 것처럼 프록시를 띄워요.
OLD_READ1 = """
import http.client, sys
def read1(self, n=-1):
    if self.fp is None or self._method == "HEAD":
        return b""
    if self.chunked:
        return self._read1_chunked(n)
    if self.length is not None and (n < 0 or n > self.length):
        n = self.length
    result = self.fp.read1(n)
    if not result and n:
        self._close_conn()
    return result
http.client.HTTPResponse.read1 = read1
sys.path.insert(0, %r)
import secret_proxy
sys.exit(secret_proxy.main())
""" % HERE


def answer_tests(check, folder):
    """답의 길이와 머리: 새 파이썬의 read1과 옛 read1 둘 다로"""
    text = "service n\n  upstream http://127.0.0.1:%d\n  auth bearer\n  secret env:FAKE_N\n  allow * *\n  env N=${token}\n"
    for name, program in (("this Python's", (PROXY,)), ("an old Python's", ("-c", OLD_READ1))):
        up = FakeUpstream()
        up.gate.set()
        p = Proxy(folder, text % up.port, KEY_ENV, program=program)
        auth = {"Authorization": "Bearer " + p.env["N"]}
        started = time.time()
        r = p.get("/n/long", auth)
        took = time.time() - started
        short, sse, plain = p.get("/n/short", auth), p.get("/n/sse", auth), p.get("/n/x", auth)
        check("read1 of %s http.client: a Content-Length answer arrives whole and ends there, a short one is cut short" % name,
              r[0] == 200 and r[3] and r[2] == b"a" * 100000 + b"b" * 200000 and took < 3 and not short[3] and sse[3] and sse[2].count(b"event") == 3 and plain[3],
              (r[0], r[3], len(r[2]), took, short, sse, plain))
        up.done.set()
        r = p.get("/n/names", auth)
        text_ = json.dumps(sorted(r[1].items())).lower()
        left = [f for f in (KEY_N, base64.b64encode(KEY_N.encode()).decode(), KEY_N.encode().hex()) if f.lower() in text_]
        check("the whole head of an answer is scrubbed, and it stays a valid head (%s http.client)" % name,
              r[0] == 200 and not left and r[1].get("x-after") == "ok" and "x-" + p.env["N"].lower() in r[1] and all(re.match(r"[a-z0-9_-]+\Z", n) for n in r[1]), r)
        p.stop()
        up.shutdown()


def crowd_test(check, folder):
    """말 없는 손님과 한 글자씩 보내는 손님이 자리 64개를 다 차지해요."""
    up = FakeUpstream()
    p = Proxy(folder, "service a\n  upstream http://127.0.0.1:%d\n  auth bearer\n  secret env:FAKE_A\n  allow * *\n  env A=${token}\n" % up.port, KEY_ENV)
    auth = {"Authorization": "Bearer " + p.token("a")}
    started = time.time()
    idle = [socket.create_connection(("127.0.0.1", p.port), 30) for _ in range(64)]
    time.sleep(0.5)
    t = time.time()
    got = [p.get("/a/x", auth) for _ in range(100)]
    took = time.time() - t
    logged = [l for l in p.log_lines() if l["status"] == 503]
    check("all 64 places taken: the next clients get 503 at once (100 of them in %.2f s) and a log line" % took,
          all(r[0] == 503 and r[1].get("retry-after") and b"too many connections" in r[2] for r in got) and took < 5
          and len(logged) == 100 and logged[0].get("error") == "connections", (took, got[0], logged[:2]))
    drip = b""
    while not drip and time.time() - started < 30:      # 하나는 0.2초마다 한 글자씩 보내요
        try:
            idle[0].sendall(b"G")
            idle[0].settimeout(0.2)
            drip = idle[0].recv(4096) or b"closed"
        except socket.timeout:
            pass
        except OSError as e:
            drip = str(e).encode()
    took = time.time() - started
    time.sleep(1.5)
    r = p.get("/a/x", auth)
    check("a client that sends its head slowly is stopped after 10 s (408, %.1f s), and the places are free again" % took,
          drip.startswith(b"HTTP/1.1 408 ") and 9 < took < 15 and r[0] == 200, (drip, took, r))
    for s in idle:
        s.close()
    p.stop()
    up.shutdown()


def other_user_test(check, folder):
    """ps로 세션을 본 다른 사용자(nobody)가 대역 토큰을 받아 가려고 해요. root로 돌릴 때만 해 볼 수 있어요."""
    if not hasattr(os, "geteuid") or os.geteuid() != 0 or not os.path.exists("/proc/net/tcp"):
        print("  [SKIP] another user of this computer: needs root on Linux to become that user")
        return
    p = Proxy(folder, "service a\n  upstream http://127.0.0.1:9\n  auth bearer\n  secret env:FAKE_A\n  env A=${token}\n", KEY_ENV)
    code = ("import os, socket, sys\nos.setgid(65534); os.setuid(65534)\ns = socket.create_connection(('127.0.0.1', %d))\n"
            "s.sendall(b'GET /_ferrox/env HTTP/1.1\\r\\nHost: 127.0.0.1\\r\\nX-Ferrox-Session: %s\\r\\n\\r\\n')\n"
            "sys.stdout.write(s.recv(65536).decode())") % (p.port, p.session)
    out = subprocess.run([sys.executable, "-c", code], stdout=subprocess.PIPE, stderr=subprocess.STDOUT).stdout.decode()
    p.stop()
    check("another user of this computer is refused even with the right session", out.startswith("HTTP/1.1 403") and "fxs_" not in out, out)


def other_run_tests(check, folder):
    """대역 토큰의 끝나는 때, 다시 켜면 새 토큰, 다른 주소에서 듣기 경고, 죽은 upstream"""
    up = FakeUpstream()
    dead = FakeUpstream()
    dead.shutdown()
    dead.server_close()
    text = "service a\n  upstream http://127.0.0.1:%d\n  auth bearer\n  secret env:FAKE_A\n  allow * *\n  env A=${token}\n" % up.port
    p = Proxy(folder, text, KEY_ENV, ["--ttl", "0.0004"])
    first, old = p.token("a"), p.session
    r1 = p.get("/a/x", {"Authorization": "Bearer " + first})
    time.sleep(1.6)
    r2, r3 = p.get("/a/x", {"Authorization": "Bearer " + first}), p.get("/_ferrox/env", {"X-Ferrox-Session": p.session})
    p.stop()
    check("--ttl: after the time is up the token and the session stop working", (r1[0], r2[0], r3[0]) == (200, 401, 401)
          and all(b"expired" in r[2] and b"secrets connect HOST:PORT NEW-SESSION" in r[2] for r in (r2, r3)), (r1, r2, r3))
    p = Proxy(folder, text.replace(str(up.port), str(dead.port)), KEY_ENV, ["--host", "0.0.0.0"])
    r = p.get("/a/x", {"Authorization": "Bearer " + p.token("a")})
    again = p.token("a")
    p.stop()
    with open(p.err) as f:
        err = f.read()
    check("a new start makes new tokens and a new session", again != first and p.session != old)
    check("listening beyond 127.0.0.1 prints a warning", "WARNING" in err, err)
    check("an unreachable upstream is 502 without details", r[0] == 502 and str(dead.port).encode() not in r[2], r)
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    s.listen(1)
    path = write_config(folder, text)
    out = subprocess.run([sys.executable, PROXY, "serve", "--config", path, "--port", str(s.getsockname()[1])], env=dict(os.environ, **KEY_ENV),
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    s.close()
    check("a port already in use is an error, not a silent share", out.returncode == 1 and b"cannot start" in out.stderr, out)
    outs = [subprocess.run([sys.executable, PROXY, "serve", "--config", path] + a, env=dict(os.environ, **KEY_ENV), stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            for a in (["--port", "99999"], ["--port", "-1"], ["--port", "0", "--log", "/nonexistent/dir/log"], ["--port", "0", "--log", folder])]
    check("a bad --port or --log is one line, not a traceback", all(o.returncode in (1, 2) and o.stderr.count(b"\n") == 1 and not o.stdout for o in outs), outs)
    import secret_proxy as sp
    got = [sp.vm_address(types.SimpleNamespace(server_address=a)) for a in (("127.0.0.1", 1), ("0.0.0.0", 2), ("192.168.7.5", 3), ("fd00::5", 4, 0, 0))]
    check("the printed address is one the VM can use, also with --host", got == ["10.0.2.2:1", "10.0.2.2:2", "192.168.7.5:3", "[fd00::5]:4"], got)
    up.shutdown()


def tls_tests(check, folder):
    """https upstream: 인증서가 맞을 때만 키를 보내요. openssl 명령으로 시험용 인증서를 만들어요."""
    import ssl
    if not shutil.which("openssl"):
        print("  [SKIP] TLS checks: no openssl command here")
        return
    key, crt = os.path.join(folder, "tls.key"), os.path.join(folder, "tls.crt")
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-keyout", key, "-out", crt, "-subj", "/CN=localhost",
                    "-addext", "subjectAltName=DNS:localhost"], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(crt, key)
    up = FakeUpstream(tls=ctx)
    text = "service a\n  upstream https://%s:%d\n  auth bearer\n  secret env:FAKE_A\n  allow * *\n  env A=${token}\n"
    got = []
    # 믿는 인증서, 믿지 않는 인증서, 인증서의 이름과 다른 주소(같은 서버를 127.0.0.1로)
    for host, trust in (("localhost", crt), ("localhost", os.devnull), ("127.0.0.1", crt)):
        p = Proxy(folder, text % (host, up.port), dict(KEY_ENV, SSL_CERT_FILE=trust, SSL_CERT_DIR=folder))
        before = len(up.seen)
        r = p.get("/a/x", {"Authorization": "Bearer " + p.token("a")})
        got.append((r[0], len(up.seen) - before))
        p.stop()
    up.shutdown()
    check("https upstream: a trusted certificate works; an unknown one or a wrong name is 502 and the key is never sent",
          got == [(200, 1), (502, 0), (502, 0)], got)


def main():
    results = []

    def check(name, ok, detail=""):
        results.append(bool(ok))
        print("  [%s] %s%s" % ("PASS" if ok else "FAIL", name, "" if ok else "\n        " + str(detail)[:3000]), flush=True)

    started = time.time()
    scrubber_tests(check)
    for group in (config_tests, proxy_tests, answer_tests, crowd_test, other_run_tests, other_user_test, tls_tests):
        folder = tempfile.mkdtemp(prefix="secret-proxy-test-")
        try:
            group(check, folder)
        finally:
            shutil.rmtree(folder, ignore_errors=True)
    print("%d / %d passed (%.1f s)" % (sum(results), len(results), time.time() - started))
    return 0 if all(results) else 1


if __name__ == "__main__":
    sys.exit(main())
