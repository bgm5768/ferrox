#!/usr/bin/env python3
"""52단계: 비밀키를 VM 밖에. 가짜 upstream + 프록시(tools/secret_proxy.py) + microvm으로 처음부터 끝까지 봐요.

    python3 tools/stage52_tests.py            전체판과 핵심판
    python3 tools/stage52_tests.py core       핵심판만

tools/run_tests.py도 stage52_tests(check)를 불러요. 키는 모두 지어낸 가짜이고, 바깥 인터넷은 쓰지 않아요.
프록시만 따로 보는 시험은 tools/test_secret_proxy.py(VM 없이 30초쯤)예요.
"""

import base64
import mmap
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from test_secret_proxy import KEY_A, KEY_G, KEY_ENV, FakeUpstream, Proxy

MEM = 192
# 다른 시험 VM과 겹치지 않게 호스트 포트를 하나도 열지 않아요(기본값은 5555, 5577, 5580 ... 을 써요).
NET = "-netdev user,id=net0 -device virtio-net-device,netdev=net0"
CONFIG = """
service openai
  preset openai
  upstream http://127.0.0.1:%(port)d
  secret env:FAKE_A
  allow GET,POST /v1/*
service github-git
  preset github-git
  upstream http://127.0.0.1:%(port)d
  secret env:FAKE_G
"""
PY = b"""import json, os, urllib.error, urllib.request
url, key = os.environ["OPENAI_BASE_URL"], os.environ["OPENAI_API_KEY"]
def call(token):
    return urllib.request.urlopen(urllib.request.Request(url + "/echo", b'{"q": 52}', {"Authorization": "Bearer " + token}))
answer = json.load(call(key))
print("py52", answer["method"], answer["body"], dict(answer["headers"])["Authorization"] == "Bearer " + key)
try:
    call("fxs_openai_guess")
except urllib.error.HTTPError as e:
    print("py52 wrong token", e.code, json.load(e)["error"]["type"])
"""


def make_git_repo(folder):
    """가짜 github의 저장소 하나(bare)"""
    env = {"PATH": os.environ.get("PATH", ""), "HOME": folder, "GIT_CONFIG_NOSYSTEM": "1"}
    work, bare = os.path.join(folder, "work"), os.path.join(folder, "widgets.git")
    run = lambda *a: subprocess.run(["git"] + list(a), env=env, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    run("init", "-q", "-b", "main", work)
    with open(os.path.join(work, "hello.txt"), "w") as f:
        f.write("cloned through the proxy\n")
    run("-C", work, "add", "hello.txt")
    run("-C", work, "-c", "user.name=t", "-c", "user.email=t@example.test", "commit", "-q", "-m", "one")
    run("clone", "-q", "--bare", work, bare)
    return bare


def start_proxy(folder, up):
    """keyless 정책이 8787만 열어 줘서, 비어 있으면 8787을 써요. 다른 프로그램이 쓰고 있으면 빈 포트로."""
    text = CONFIG % {"port": up.port}
    try:
        return Proxy(folder, text, KEY_ENV, port=8787)
    except RuntimeError:
        return Proxy(folder, text, KEY_ENV)


def rogue_server(answer):
    """프록시 포트를 가로챈 나쁜 프로그램 흉내: 무엇을 물어도 answer를 줘요. 포트를 돌려줘요."""
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    s.listen(5)

    def serve():
        while True:
            c, _ = s.accept()
            c.recv(4096)
            c.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\nConnection: close\r\n\r\n" % len(answer) + answer)
            c.close()

    threading.Thread(target=serve, daemon=True).start()
    return s.getsockname()[1]


def key_forms(key, user):
    """램에서 찾아볼 모양들. 프록시의 것을 빌리지 않고 따로 만들어요(같은 실수를 하지 않게)."""
    raw = key.encode()
    out = [raw, urllib.parse.quote(key, safe="").encode(), raw.hex().encode(), raw[::-1], key.encode("utf-16-le"), raw[4:-4]]
    for before in (b"", b"x", b"xx", user.encode() + b":"):
        out.append(base64.b64encode(before + raw)[4:-4])
    return out


def ram_test(m, check, name, tokens):
    """VM의 RAM 전체를 떠서 진짜 키를 찾아요. 대역 토큰은 나와야 해요(제대로 떴다는 증거)."""
    size = MEM * 1024 * 1024
    folder = tempfile.mkdtemp(prefix="stage52-ram-")
    dump = os.path.join(folder, "ram")
    try:
        m.monitor("stop")
        m.monitor('pmemsave 0 0x%x "%s"' % (size, dump))
        for _ in range(300):
            if os.path.exists(dump) and os.path.getsize(dump) == size:
                break
            time.sleep(0.2)
        got = os.path.getsize(dump) if os.path.exists(dump) else 0
        real, stand_in = [], []
        if got:
            with open(dump, "rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as ram:
                real = [key[:8] for key, user in ((KEY_A, "x"), (KEY_G, "x-access-token")) for form in key_forms(key, user) if ram.find(form) >= 0]
                stand_in = [ram.find(t.encode()) >= 0 for t in tokens]
        check("%s: the whole guest RAM (%d MiB) holds the stand-in tokens but no real key in any form" % (name, MEM),
              got == size and stand_in and all(stand_in) and not real, "dump %d bytes, tokens %s, real %s" % (got, stand_in, real))
    finally:
        shutil.rmtree(folder, ignore_errors=True)


def boot(append, profile):
    from run_tests import SerialMachine
    return SerialMachine([], {"MYOS_PROFILE": profile, "MYOS_MEM": "%dM" % MEM, "MYOS_SMP": "2", "MYOS_DISK": "", "MYOS_NET": NET, "MYOS_APPEND": append})


def vm_tests(check, profile, up, proxy):
    """ferrox.secrets=로 켠 VM: 환경 변수, 부르기, git, 정책, 찾기, RAM"""
    from run_tests import put_file
    name = "secrets (52, %s)" % profile
    url, token = "http://10.0.2.2:%d" % proxy.port, proxy.token("openai")
    m = boot("ferrox.secrets=10.0.2.2:%d,%s" % (proxy.port, proxy.session), profile)
    try:
        up_ok = m.login("root", "ferrox", 0, 120)
        # 1. 진짜 로그인 셸(전체판 bash, 핵심판 ash)에서 바로
        at = len(m.output())
        m.type("echo login52 ${BASH_VERSION:-ash} $OPENAI_BASE_URL $OPENAI_API_KEY\n")
        hit = m.wait_for(r"login52 (\S+) (http\S+) (fxs_\S+)", at, 20) if up_ok else None
        check("%s: the first login shell (%s) already has the address and the stand-in token" % (name, "bash" if profile == "full" else "ash"),
              bool(hit) and (hit.group(1) != "ash") == (profile == "full") and hit.group(2) == url + "/openai/v1" and hit.group(3) == token, m.output()[at - 500:])
        m.type("exec /bin/sh -l\n")
        time.sleep(1)
        out = m.run("svc; cat /var/log/secrets.log; ls -l /run/ferrox/secrets.env; "
                    "su user -c \"env -i /bin/sh -lc 'echo user52 \\$OPENAI_API_KEY; echo x > /run/ferrox/secrets.env'\"") or ""
        check("%s: svd's secrets service fetched them; only root can write the file, every user reads it" % name,
              bool(re.search(r"^secrets\s+running", out, re.M)) and "secrets: connected to 10.0.2.2:%d" % proxy.port in out and "-rw-r--r--" in out
              and "user52 " + token in out and "ermission denied" in out, out)
        out = m.run("secrets") or ""
        check("%s: 'secrets' lists services and variable names, no values" % name, "openai: OPENAI_BASE_URL OPENAI_API_KEY" in out and "github-git: git" in out
              and "fxs_" not in out, out)

        out = m.run("env -i /bin/sh -c 'echo before52 [$OPENAI_API_KEY]; eval \"$(secrets env)\"; echo after52 $OPENAI_BASE_URL $OPENAI_API_KEY'") or ""
        check("%s: a shell that is not a login shell (cron, ssh host command) has the variables after eval \"$(secrets env)\"" % name,
              "before52 []" in out and "after52 %s/openai/v1 %s" % (url, token) in out, out)

        # 2. 부르기
        real = ("Authorization", "Bearer " + KEY_A)
        before = len(up.seen)
        out = m.run('wget -qO- --header "Authorization: Bearer $OPENAI_API_KEY" $OPENAI_BASE_URL/echo; echo; wget -qO- $OPENAI_BASE_URL/echo; echo rc52=$?', 60) or ""
        seen = up.seen[before:]
        check("%s: busybox wget with the token works, the upstream saw the real key, the answer shows only the token; without it 401" % name,
              len(seen) == 1 and real in seen[0]["headers"] and token in out and KEY_A not in out and "401" in out and "rc52=0" not in out, (out, seen))
        if profile == "full":
            before = len(up.seen)
            out = (m.run("python3 /tmp/p52.py", 60) or "") if put_file(m, "/tmp/p52.py", PY) else "put_file failed"
            seen = up.seen[before:]
            check("%s: Python urllib with the environment as it is; a guessed token gets 401" % name,
                  'py52 POST {"q": 52} True' in out and "py52 wrong token 401 ferrox_secret_proxy" in out and len(seen) == 1 and real in seen[0]["headers"], (out, seen))
            up.gate.set()
            before = len(up.seen)
            out = m.run('curl -sN -H "Authorization: Bearer $OPENAI_API_KEY" $OPENAI_BASE_URL/sse; curl -s -o /dev/null -w "%{http_code}\\n" $OPENAI_BASE_URL/../../etc --path-as-is', 60) or ""
            check("%s: curl streams server-sent events through the proxy; a .. path gets 400" % name,
                  out.count("data: event") == 3 and "400" in out and len(up.seen) == before + 1 and real in up.seen[-1]["headers"], (out, up.seen[before:]))
            before = len(up.seen)
            out = m.run("cd /tmp; git clone -q https://github.com/acme/widgets.git; cat widgets/hello.txt; git -C widgets log --oneline | wc -l; "
                        "git -C widgets config remote.origin.url; grep -c -e fxs_ -e 10.0.2.2 widgets/.git/config; cd", 90) or ""
            basic = ("Authorization", "Basic " + base64.b64encode(("x-access-token:" + KEY_G).encode()).decode())
            seen = up.seen[before:]
            check("%s: git clone https://github.com/... goes through the proxy; the clone keeps the plain address and no token" % name,
                  "cloned through the proxy\n1\nhttps://github.com/acme/widgets.git" in out and bool(re.search(r"^0$", out, re.M)) and len(seen) >= 2
                  and all(basic in s["headers"] for s in seen), (out, [(s["method"], s["target"]) for s in seen]))

        # 3. keyless 정책: 프록시로만 나가요. 비교하려고 같은 접속을 정책 밖에서도 해 봐요.
        direct = "wget -T 5 -qO- http://10.0.2.2:%d/v1/direct" % up.port
        policy = "sandbox -f keyless%s --" % ("" if proxy.port == 8787 else " -c tcp:10.0.2.2:%d" % proxy.port)
        script = "\n".join([
            "echo A52 $(wget -qO- --header \"Authorization: Bearer $OPENAI_API_KEY\" $OPENAI_BASE_URL/models)", "echo B52 $(%s 2>&1)" % direct,
            "echo C52 $(nslookup example.com 10.0.2.3 2>&1 | tail -n 1)", "echo D52 $(cat /root/x52 2>&1)", "echo E52 $(touch /etc/x52 2>&1)", ""]).encode()
        ok = put_file(m, "/tmp/k52.sh", script)
        out = (m.run("echo secret > /root/x52; echo out52 $(%s); %s sh -l /tmp/k52.sh 2>&1; rm /root/x52; "
                    "grep '\"deny\"' /proc/audit | grep -o '\"what\":\"[^\"]*\"' | sort -u" % (direct, policy), 90) or "") if ok else "put_file failed"
        get = lambda tag: (re.search(r"^%s (.*)$" % tag, out, re.M) or [None, ""])[1]
        check("%s: inside 'sandbox -f keyless' the proxy works, but direct connections, DNS, /root and writing /etc are blocked" % name,
              '"ok"' in get("out52") and '"ok"' in get("A52") and "ermission denied" in get("B52") and '"ok"' not in get("B52")
              and "10.0.2.3:53" in out and "ermission denied" in get("D52") and "ermission denied" in get("E52"), out)

        # 4. 진짜 키처럼 생긴 것 찾기(여기 심는 것도 지어낸 글자예요)
        out = m.run("secrets scan; echo rc52=$?") or ""
        check("%s: 'secrets scan' finds nothing on a clean system (stand-in tokens are not keys)" % name, "no real keys found" in out and "rc52=0" in out, out)
        out = m.run("echo 'key = \"sk-PLANTED52planted52planted52\"' > /tmp/left52.txt; AK=AKIAPLANTED52PLANTED secrets scan; echo rc52=$?; rm /tmp/left52.txt") or ""
        check("%s: 'secrets scan' finds planted keys in a file and in the environment, shows 4 letters and ends with 1" % name,
              "/tmp/left52.txt: sk-P... (30 characters)" in out and "environment variable AK: AKIA... (20 characters)" in out and "PLANTED52" not in out and "rc52=1" in out, out)
        ram_test(m, check, name, [token, base64.b64encode(("x-access-token:" + proxy.token("github-git")).encode()).decode()])
    finally:
        m.quit()


def by_hand_tests(check, proxy):
    """ferrox.secrets= 없이 켠 VM: 서비스는 쉬고, 나중에 손으로 이어요. 포트를 가로챈 나쁜 서버의 글은 버려요."""
    m = boot("", "core")
    try:
        up_ok = m.boot(120)
        out = (m.run("svc | grep '^secrets'; cat /var/log/secrets.log; echo env52 [$OPENAI_API_KEY]; secrets; echo rc52=$?") or "") if up_ok else ""
        check("secrets (52): without ferrox.secrets= the service just rests and nothing is set",
              "running" in out and "nothing to do" in out and "env52 []" in out and "nothing received" in out and "rc52=1" in out, out)
        rogue = []
        for text in (b"id > /tmp/pwned52\n", b"export PATH='/tmp'\n", b"export A='x'; id > /tmp/pwned52\n", b"export A='x''$(id > /tmp/pwned52)'\n", b"export LD_PRELOAD='/tmp/x'\n", b""):
            rogue.append(m.run("secrets connect 10.0.2.2:%d s; echo rc52=$?; ls -A /run/ferrox /tmp" % rogue_server(text)) or "")
        check("secrets (52): 'secrets connect' throws away an answer that is more than plain variables",
              all("rc52=1" in o and "pwned52" not in o and "secrets.env" not in o and "ignored" in o for o in rogue), rogue)
        out = m.run("secrets connect 10.0.2.2:%d wrong; echo rc52=$?; su user -c 'secrets connect 10.0.2.2:%d x'; secrets connect 10.0.2.2:%d %s; echo rc52=$?; "
                    "eval \"$(secrets env)\"; echo env52 $OPENAI_API_KEY; ls -A /run/ferrox" % (proxy.port, proxy.port, proxy.port, proxy.session)) or ""
        check("secrets (52): 'secrets connect' in a running VM needs root and the right session, then the variables are there",
              "rc52=1" in out and "needs root" in out and "rc52=0" in out and "env52 " + proxy.token("openai") in out and out.split()[-1] == "secrets.env", out)
    finally:
        m.quit()


def down_tests(check, proxy):
    """프록시가 꺼져 있는데 ferrox.secrets=로 켠 VM: 로그인마다 2초씩 기다리지 않아요. 나중에 손으로 이으면 돼요."""
    with socket.socket() as s:          # 아무도 듣지 않는 포트
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    m = boot("ferrox.secrets=10.0.2.2:%d,old-session" % port, "core")
    seconds = lambda text: [60 * int(a) + float(b) for a, b in re.findall(r"^real\s+(\d+)m ([\d.]+)s", text, re.M)]
    try:
        up_ok = m.boot(120)
        out = (m.run("for i in 1 2 3 4 5 6 7 8 9 10; do [ -e /run/ferrox/secrets.failed ] && break; sleep 1; done; svc stop secrets; ls -A1 /run/ferrox; "
                     "cat /var/log/secrets.log; time sh -lc 'echo in52 [$OPENAI_API_KEY]'; rm /run/ferrox/secrets.failed; time sh -lc 'echo in52 again'", 60) or "") if up_ok else ""
        took = seconds(out)
        check("secrets (52): the proxy is down: a login shell does not wait (%.2f s; 2 s without the mark secrets.failed), the log says what to do" % (took + [-1])[0],
              re.search(r"^secrets.failed$", out, re.M) and "secrets connect HOST:PORT NEW-SESSION" in out and "in52 []" in out
              and len(took) == 2 and took[0] < 1.5 and took[1] >= 2, out)
        out = m.run("touch /run/ferrox/secrets.failed; secrets connect 10.0.2.2:%d %s; ls -A /run/ferrox; sh -lc 'echo in52 $OPENAI_API_KEY'" % (proxy.port, proxy.session)) or ""
        check("secrets (52): 'secrets connect' with the new session removes the mark, and new login shells have the variables",
              "secrets.failed" not in out and re.search(r"^secrets.env$", out, re.M) and "in52 " + proxy.token("openai") in out, out)
    finally:
        m.quit()


def stage52_tests(check, profiles=("full", "core")):
    folder = tempfile.mkdtemp(prefix="stage52-")
    up = proxy = None
    try:
        up = FakeUpstream(git_dir=make_git_repo(folder))
        proxy = start_proxy(folder, up)
        for profile in profiles:
            vm_tests(check, profile, up, proxy)
        by_hand_tests(check, proxy)
        down_tests(check, proxy)
        proxy.stop()
        with open(proxy.log) as f, open(proxy.err) as e:
            text = proxy.out + f.read() + e.read()
        check("secrets (52): the proxy's log and output of all this hold no key and no token", KEY_A not in text and KEY_G not in text and "fxs_" not in text
              and "Traceback" not in text and '"status": 200' in text, text[-1500:])
    finally:
        if proxy and proxy.proc.poll() is None:
            proxy.stop()
        if up:
            up.shutdown()
        shutil.rmtree(folder, ignore_errors=True)


def main():
    import run_tests
    results = []

    def check(name, ok, detail=""):
        results.append(bool(ok))
        print("  [%s] %s%s" % ("PASS" if ok else "FAIL", name, "" if ok else "\n        " + str(detail).replace("\n", "\n        ")), flush=True)

    os.environ["MYOS_TEST_IMAGE"] = "1"         # run_tests.py와 같은 이미지. 다르면 이미지를 다시 만드느라 오래 걸려요
    os.environ.pop("MYOS_PROFILE", None)
    subprocess.run(["cargo", "build", "-q"], cwd=run_tests.ROOT, check=True)
    started = time.time()
    stage52_tests(check, tuple(sys.argv[1:]) or ("full", "core"))
    print("%d / %d passed (%.0f s)" % (sum(results), len(results), time.time() - started))
    return 0 if all(results) else 1


if __name__ == "__main__":
    sys.exit(main())
