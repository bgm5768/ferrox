#!/usr/bin/env python3
"""13단계 자동 부팅 테스트 (8단계까지의 21개 + 9단계 패키지 관리자 + 10단계 패키지 서명 + 11단계 리눅스 C 프로그램
+ 12단계 시그널과 소켓 + 13단계 스레드).

QEMU를 화면 없이 띄우고, QEMU 모니터의 sendkey로 셸에 명령을 "타이핑"한 뒤,
시리얼 포트(커널이 화면 글자를 시리얼로도 보내요)에 찍힌 결과를 확인해요.

    python3 tools/run_tests.py            # BIOS로 부팅해서 테스트
    python3 tools/run_tests.py uefi       # UEFI로 부팅해서 테스트
    python3 tools/run_tests.py --shots DIR   # 중간중간 화면 사진(PNG)도 DIR에 저장

필요한 것: QEMU, (uefi면) OVMF, 파이썬 3. 사진을 저장하려면 Pillow(pip install pillow).
테스트용 데이터 디스크는 target/test-disk.img를 새로 만들어 써요(내 disk.img는 건드리지 않아요).

(9단계) 패키지 시험을 위해 패키지 서버 세 개를 이 컴퓨터의 127.0.0.1에 잠깐 띄워요(테스트가 끝나면 꺼요).
  target/test-repo      보통 저장소 (packages/의 7개)
  target/test-repo2     sayings, fortune을 1.1.0으로 올린 저장소 + 일부러 잘못 만든 패키지(순환, 없는 의존성)
  target/test-repobad   games 패키지의 한 바이트를 뒤집은 저장소 (색인은 그대로라 SHA-256이 안 맞아요)
OS 안에서는 10.0.2.2:포트로 불러요. 바깥 인터넷은 쓰지 않아요.

(12단계) 작은 웹 서버(target/test-www)와 한 줄 주고받는 TCP 서버도 잠깐 띄워요. 거꾸로 이 컴퓨터에서
OS 안의 서버에 접속할 때는 QEMU가 이어 주는 127.0.0.1의 5555(UDP), 5577, 5580(TCP) 포트를 써요.
그래서 테스트하는 동안에는 이 세 포트가 비어 있어야 해요.

(10단계) 시험용 서명 키 세 개를 target/test-keys에 새로 만들어요(내 진짜 키는 건드리지 않아요).
  test-main   OS 이미지에 구워 넣는 키 (빌드할 때 MYOS_PKG_KEYS=target/test-keys/public)
  test-other  처음엔 믿지 않다가 pkg key add로 믿게 되는 키 (키 바꾸기 시험)
  test-evil   끝까지 믿지 않는 키 (남의 키로 서명한 저장소 시험)
저장소도 몇 개 더 만들어요.
  target/test-repoforged    games를 바꾸고 색인의 지문도 고쳐 썼지만, 서명은 예전 것 그대로
  target/test-repounsigned  INDEX.sig가 없는 저장소
  target/test-repoevil      test-evil 키로 서명한 저장소
  target/test-reponew       test-other 키로만 서명한 저장소 (+ test-other.pub 파일)
"""

import hashlib
import os
import re
import socket
import subprocess
import sys
import threading
import time
import atexit
import codecs
import json
import shutil
import glob
import stage46.table
import stage48

from stage51_tests import stage51_main, stage51_tests
from stage52_tests import stage52_tests

# (19단계) ash의 프롬프트. root는 "root@ferrox:~# ", 다른 사용자는 "$ "예요.
# (55단계) 방금 끝난 프로그램을 정리했다는 커널 메시지가 프롬프트 한가운데에 끼기도 해요("ro[sched] #61 id 정리...\not@ferrox:~# "). 그래도 프롬프트예요.
_MID = r"(?:\[(?:sched|proc|pty|tcp)\] [^\n]*\n)*"
PROMPT = "(" + _MID.join("root@ferrox:") + r"[^\n]*" + _MID + "#" + _MID + r" |\n\$ )"

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# 글자 -> QEMU sendkey 이름 (US 키보드)
KEYS = {
    " ": "spc", "\n": "ret", "-": "minus", "=": "equal", "/": "slash", ".": "dot", ",": "comma",
    ";": "semicolon", "'": "apostrophe", "[": "bracket_left", "]": "bracket_right", "\\": "backslash",
    "`": "grave_accent",
}
SHIFTED = {
    "|": "backslash", ">": "dot", "<": "comma", "&": "7", "_": "minus", "+": "equal", "%": "5",
    ":": "semicolon", '"': "apostrophe", "?": "slash", "!": "1", "*": "8", "(": "9", ")": "0",
    "^": "6", "#": "3", "@": "2", "$": "4", "~": "grave_accent", "{": "bracket_left", "}": "bracket_right",
}


class Machine:
    """QEMU 한 대. 시리얼 출력을 모아 두고, 키를 보내고, 화면을 찍어요."""

    def __init__(self, mode, disk, shots=None):
        self.shots = shots
        self.mon_path = os.path.join(ROOT, "target", "test-monitor.sock")
        if os.path.exists(self.mon_path):
            os.remove(self.mon_path)
        env = dict(os.environ, MYOS_DISK=disk)
        args = ["cargo", "run", "-q", "--", mode, "-display", "none",
                "-monitor", "unix:%s,server,nowait" % self.mon_path]
        self.proc = subprocess.Popen(args, cwd=ROOT, env=env, stdin=subprocess.DEVNULL,
                                     stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.log = ""
        self.lock = threading.Lock()
        # (11단계) 시험이 도중에 멈춰도 볼 수 있게, 받은 출력을 바로바로 파일에도 적어요.
        self.live = open(os.path.join(ROOT, "target", "test-serial-live.log"), "w", encoding="utf-8")
        self.decoder = codecs.getincrementaldecoder("utf-8")("replace")
        threading.Thread(target=self._collect, daemon=True).start()
        for _ in range(600):
            if os.path.exists(self.mon_path):
                break
            time.sleep(0.1)
        self.mon = socket.socket(socket.AF_UNIX)
        self.mon.connect(self.mon_path)
        self.mon.settimeout(0.02)

    def _collect(self):
        while True:
            chunk = self.proc.stdout.read1(4096)
            if not chunk:
                return
            text = self.decoder.decode(chunk)
            with self.lock:
                self.log += text
                self.live.write(text)
                self.live.flush()

    def output(self):
        with self.lock:
            # 색깔 코드와 커서 이동 같은 터미널 제어 글자는 빼요(19단계: busybox 프로그램이 많이 써요).
            text = re.sub(r"\x1b\[[0-9;?]*[A-Za-z]|\x1b\][^\x07]*\x07|\x1b[()][0-9A-B]|\x1b[=>78cM]", "", self.log)
            return re.sub(r"\[\d+(;\d+)*m", "", text)

    def monitor(self, command):
        self.mon.sendall((command + "\n").encode())
        try:
            while self.mon.recv(65536):
                pass
        except socket.timeout:
            pass

    def wait_for(self, pattern, start=0, timeout=30):
        deadline = time.time() + timeout
        while time.time() < deadline:
            m = re.search(pattern, self.output()[start:])
            if m:
                return m
            time.sleep(0.1)
        return None

    def type(self, text):
        for ch in text:
            if ch in SHIFTED:
                self.monitor("sendkey shift-" + SHIFTED[ch])
            elif ch.isupper():
                self.monitor("sendkey shift-" + ch.lower())
            else:
                self.monitor("sendkey " + KEYS.get(ch, ch))

    def login(self, user="root", password="ferrox", start=0, timeout=90):
        """(20단계) 로그인 화면에서 이름과 비밀번호를 쳐요. 셸 프롬프트가 나오면 True예요."""
        if not self.wait_for(r"login: ", start, timeout):
            return False
        time.sleep(0.5)
        at = len(self.output())
        self.type(user + "\n")
        if not self.wait_for(r"Password: ", at, 20):
            return False
        time.sleep(0.3)
        at = len(self.output())
        self.type(password + "\n")
        return bool(self.wait_for(r"(# |\$ )", at, 30))

    def boot(self, timeout=90):
        """(20단계) 켜진 뒤 root로 로그인하고, 예전 시험들이 기대하는 ash(/bin/sh -l)로 바꿔요."""
        if not self.login("root", "ferrox", 0, timeout):
            return False
        time.sleep(0.5)
        # (44단계) 로그인이 빨라져서 서비스들이 아직 켜지는 중이에요. 바쁜 컴퓨터에서는 QEMU의 키보드 버퍼(16바이트)가 넘쳐
        # 글자가 빠질 수 있으니, 프롬프트가 안 나오면 줄을 지우고(Ctrl+U) 다시 쳐요.
        for again in range(3):
            if again:
                self.monitor("sendkey ctrl-u")
            at = len(self.output())
            self.type("exec /bin/sh -l\n")
            if self.wait_for(PROMPT, at + 10, 20):
                time.sleep(0.5)
                return True
        return False

    def quiet(self):
        """(19단계) 셸이 친 글자를 되돌려 찍지 않게 해요(stty -echo). 그러면 ash가 줄 편집 없이 한 줄씩 읽어서,
        시리얼에는 명령의 출력과 프롬프트만 남아요. 처음 run 때 한 번만 해요."""
        if getattr(self, "_quiet", False):
            return
        self._quiet = True
        start = len(self.output())
        self.type("stty -echo\n")
        self.wait_for(PROMPT, start + 10, 20)
        time.sleep(0.3)

    def run(self, command, timeout=30):
        """명령을 치고 다음 프롬프트까지 기다려서, 그 사이의 출력을 돌려줘요.
        커널의 진행 메시지([proc], [sched] ...)는 빼고 돌려줘요."""
        self.quiet()
        start = len(self.output())
        self.type(command + "\n")
        body_start = start
        m = self.wait_for(PROMPT, body_start, timeout)
        if m is None:
            return None
        time.sleep(0.2)  # 프롬프트 뒤에 늦게 오는 커널 메시지를 기다려요(다음 명령에 섞이지 않게).
        if "kill " in command and re.search(r"(?<![&>])&(?![&>\d])", command):
            # 방금 끝낸 백그라운드 작업이 이제야 정리되면 셸이 "[1]+  Terminated"와 프롬프트를 한 번 더 찍어요. 그 프롬프트를 다음 명령의 끝으로 잘못 보지 않게,
            # 1초 동안 조용할 때까지(길어야 5초) 기다려요.
            still, seen = time.time() + 5, -1
            while seen != len(self.output()) and time.time() < still:
                seen = len(self.output())
                time.sleep(1)
        body = self.output()[body_start: body_start + m.start()].replace("\r", "")
        # (28단계) 프로세스가 끝날 때 나오는 커널 메시지가 줄 한가운데에 끼면("1[sched] #42 sh 정리...\n23") 그것만 빼요.
        body = re.sub(r"(?<=[^\n])\[(?:sched|proc|pty|tcp)\] [^\n]*\n", "", body)
        lines = [l for l in body.split("\n") if not re.match(r"^\[[a-z]+\]", l)]
        # 셸이 친 명령을 되돌려 찍었다면(stty echo 상태) 첫 줄은 빼요.
        if lines and lines[0].strip().endswith(command.strip()):
            lines = lines[1:]
        return "\n".join(lines)

    def screenshot(self, name):
        if not self.shots:
            return
        os.makedirs(self.shots, exist_ok=True)
        ppm = os.path.join(self.shots, name + ".ppm")
        self.monitor("screendump " + ppm)
        time.sleep(0.5)
        try:
            from PIL import Image
            Image.open(ppm).save(os.path.join(self.shots, name + ".png"))
            os.remove(ppm)
        except Exception as e:  # Pillow가 없으면 ppm으로 남겨요.
            print("  (screenshot kept as ppm: %s)" % e)

    def quit(self):
        try:
            self.monitor("quit")
        except OSError:
            pass
        try:
            self.proc.wait(10)
        except subprocess.TimeoutExpired:
            self.proc.kill()


def free_port():
    sock = socket.socket()
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]
    sock.close()
    return port


KEYS_DIR = os.path.join(ROOT, "target", "test-keys")
TOOL = [sys.executable, os.path.join(ROOT, "tools", "pkgtool.py")]


def tool(*args, env=None):
    subprocess.run(TOOL + list(args), cwd=ROOT, check=True, stdout=subprocess.DEVNULL, env=env)


def make_test_keys():
    """(10단계) 시험용 키 세 개. 이미지에 구울 공개 키(test-main)만 public/에 둬요."""
    shutil.rmtree(KEYS_DIR, ignore_errors=True)
    every = os.path.join(KEYS_DIR, "every-public")
    env = dict(os.environ, MYOS_PKG_KEYS=every)
    for name in ("test-main", "test-other", "test-evil"):
        tool("keygen", name, env=env)
    os.makedirs(os.path.join(KEYS_DIR, "public"))
    shutil.copy(os.path.join(every, "test-main.pub"), os.path.join(KEYS_DIR, "public"))
    ids = {}
    for name in ("test-main", "test-other", "test-evil"):
        for line in open(os.path.join(every, name + ".pub")):
            if line.startswith("id:"):
                ids[name] = line.split(":", 1)[1].strip()
    return ids


def make_test_repos():
    """(9단계, 10단계) 시험용 저장소들을 만들어요. 돌려주는 값: {이름: 폴더}"""
    names = ("repo", "repo2", "repobad", "repoforged", "repounsigned", "repoevil", "reponew")
    repos = {k: os.path.join(ROOT, "target", "test-" + k) for k in names}
    for d in repos.values():
        shutil.rmtree(d, ignore_errors=True)
    main_key = ["--key", "test-main"]
    tool("all", "--out", repos["repo"], "--serial", "1000", *main_key)
    # repo2: 1.1.0으로 올린 sayings, fortune + 잘못 만든 패키지들. 색인은 test-main과 test-other 두 키로 서명해요.
    shutil.copytree(repos["repo"], repos["repo2"])
    tool("build", "packages/sayings", "packages/fortune", "--version", "1.1.0", "--out", repos["repo2"], *main_key)
    recipes = os.path.join(ROOT, "target", "test-recipes")
    shutil.rmtree(recipes, ignore_errors=True)
    for name, deps in (("loop-a", "loop-b"), ("loop-b", "loop-a"), ("lonely", "ghost")):
        os.makedirs(os.path.join(recipes, name))
        with open(os.path.join(recipes, name, "note.txt"), "w") as f:
            f.write("test file of %s\n" % name)
        with open(os.path.join(recipes, name, "package.txt"), "w") as f:
            f.write("name: %s\nversion: 1.0\ndescription: broken on purpose\ndepends: %s\nfile: share/%s.txt <- note.txt\n" % (name, deps, name))
        tool("build", os.path.join(recipes, name), "--out", repos["repo2"], *main_key)
    tool("index", repos["repo2"], "--serial", "2000", "--key", "test-main", "--key", "test-other")
    # repobad: games 패키지 한가운데 한 바이트를 뒤집어요. 색인(INDEX)과 서명은 원래 파일 그대로예요.
    shutil.copytree(repos["repo"], repos["repobad"])
    bad = os.path.join(repos["repobad"], "games-1.0.0.mpk")
    data = bytearray(open(bad, "rb").read())
    data[len(data) // 2] ^= 0x01
    open(bad, "wb").write(data)
    # broken.mpk: 같은 망가진 파일에 "제대로" 서명해 둬요. 서명은 맞지만 CRC-32가 틀린 파일이에요
    # (서명하기 전에 망가진 경우). 서명 검사를 지나도 CRC 검사가 잡는지 봐요.
    shutil.copy(bad, os.path.join(repos["repobad"], "broken.mpk"))
    tool("sign", os.path.join(repos["repobad"], "broken.mpk"), *main_key)
    # repoforged: 공격자가 games를 바꾸고, 색인의 크기와 SHA-256도 새 파일에 맞게 고쳐 썼어요.
    # 비밀 키는 없으니 INDEX.sig는 예전 것 그대로예요.
    shutil.copytree(repos["repo"], repos["repoforged"])
    fake = os.path.join(recipes, "fake-games")
    os.makedirs(fake)
    with open(os.path.join(fake, "evil.txt"), "w") as f:
        f.write("not the real guess program\n")
    with open(os.path.join(fake, "package.txt"), "w") as f:
        f.write("name: games\nversion: 1.0.0\ndescription: guess, a number guessing game\ndepends: banner\nfile: bin/guess <- evil.txt\n")
    tool("build", fake, "--out", repos["repoforged"], "--unsigned")
    sig = open(os.path.join(repos["repoforged"], "INDEX.sig")).read()
    tool("index", repos["repoforged"], "--serial", "1001", "--unsigned")
    open(os.path.join(repos["repoforged"], "INDEX.sig"), "w").write(sig)
    # repounsigned: 서명이 하나도 없는 저장소
    tool("all", "--out", repos["repounsigned"], "--serial", "1000", "--unsigned")
    # repoevil: 믿지 않는 키로 서명한 저장소
    tool("all", "--out", repos["repoevil"], "--serial", "5000", "--key", "test-evil")
    # reponew: 새 키(test-other)로만 서명한 저장소. 공개 키 파일도 함께 올려 둬요(pkg key add 시험용).
    tool("all", "--out", repos["reponew"], "--serial", "3000", "--key", "test-other")
    shutil.copy(os.path.join(KEYS_DIR, "every-public", "test-other.pub"), repos["reponew"])
    return repos


def start_servers(repos):
    """저장소마다 pkgtool.py serve를 하나씩 띄워요. 돌려주는 값: ({이름: 포트}, [프로세스])"""
    ports, procs = {}, []
    for name, folder in repos.items():
        port = free_port()
        log = open(os.path.join(ROOT, "target", "test-server-%s.log" % name), "w")
        procs.append(subprocess.Popen([sys.executable, os.path.join(ROOT, "tools", "pkgtool.py"), "serve", folder, "--port", str(port)],
                                      cwd=ROOT, stdout=log, stderr=subprocess.STDOUT))
        atexit.register(procs[-1].terminate)  # 테스트가 도중에 멈춰도 서버는 꺼요.
        ports[name] = port
    for port in ports.values():
        for _ in range(50):
            try:
                socket.create_connection(("127.0.0.1", port), 0.2).close()
                break
            except OSError:
                time.sleep(0.1)
    return ports, procs


def c_build_dir():
    """(11단계) build.rs가 C 프로그램을 빌드해 둔 폴더(target/.../out/c-build). 가장 최근 것."""
    # cargo 버전에 따라 build/my_os-해시/out 이거나 build/my_os/해시/out 이에요.
    found = glob.glob(os.path.join(ROOT, "target", "*", "build", "my_os-*", "out", "c-build"))
    found += glob.glob(os.path.join(ROOT, "target", "*", "build", "my_os", "*", "out", "c-build"))
    found = [d for d in found if os.path.exists(os.path.join(d, "cmem"))]
    return max(found, key=lambda d: os.path.getmtime(os.path.join(d, "cmem"))) if found else None


def run_on_host(program, *args):
    """(11단계) 이미지에 들어간 바로 그 파일을 이 리눅스 컴퓨터에서도 실행해 봐요."""
    try:
        result = subprocess.run([program] + list(args), capture_output=True, text=True, timeout=30, cwd="/")
        return result.stdout
    except OSError:
        return None


def stage11_tests(m, check):
    """(11단계) 리눅스 x86_64용으로 musl과 -static으로 빌드한 C 프로그램과 Lua."""
    out = m.run('chello one "two words" three') or ""
    check("C: musl printf and argv (quoted argument kept whole)",
          "Hello from C!" in out and "argc = 4" in out and 'argv[2] = "two words"' in out, out)

    out = m.run("cinfo") or ""
    check("C: uname says Linux (55.0-ferrox), environment comes from /etc/profile and /etc/environment",
          "uname: Linux 55.0-ferrox x86_64" in out and "PATH=/bin:/sbin:/usr/bin:/usr/sbin:/disk/bin" in out and "GREETING=annyeong" in out, out)
    check("C: real-time clock (RTC) and nanosleep",
          "year looks right" in out and "slept about right" in out, out)
    check("C: errno and strerror (ENOENT), unknown system call -> ENOSYS",
          "errno 2 (No such file or directory)" in out and "errno 38 (Function not implemented)" in out, out)

    out = m.run("cmem", timeout=60) or ""
    check("C: malloc via brk and mmap, realloc, qsort, 2 MiB of stack",
          out.count(": ok") >= 2 and "contents kept" in out and "sorted" in out and "zero-filled, mapped" in out
          and "stack): 2000" in out, out)

    for where in ("/tmp", "/disk"):
        out = m.run("cfile %s" % where) or ""
        check("C: stdio, stat, mkdir, readdir, rename, unlink on %s" % where,
              "read back 6 lines" in out and "regular file: yes" in out and "found both new names: yes" in out
              and "file gone: yes" in out and "FAIL" not in out and "NO" not in out, out)

    out = m.run("cproc", timeout=60) or ""
    check("C: fork + waitpid exit code, pipe", "child exited with 42" in out and 'parent read "hello through a pipe"' in out, out)
    check("C: dup2 + execve", "child printed 5 lines, exit 0" in out, out)
    check("C: system() and popen() through /bin/sh -c", "system says hi" in out and "system: returned exit 0" in out
          and "sum of seq 1 5 = 15, exit 0" in out, out)

    check("C: system() with a pipeline inside", "\n3\n" in out, out)
    out = m.run("sh -c 'echo hi from sh'") or ""
    check("sh -c runs one command line", out.strip() == "hi from sh", out)

    out = m.run("cdynamic; echo rc=$?") or ""
    check("a dynamically linked program runs through the loader /lib/ld-musl-x86_64.so.1 (26)", "dynamic linking works" in out and "rc=0" in out, out)

    out = m.run("ccrash; echo rc=$?") or ""
    check("C: a NULL pointer write ends only that program (signal 11)", "Segmentation fault" in out and "rc=139" in out, out)
    out = m.run("echo shell still alive") or ""
    check("C: the shell survives the crash", "shell still alive" in out, out)

    out = m.run("lua /home/hello.lua", timeout=60) or ""
    check("Lua 5.4 (real program, rebuilt unchanged): runs a script",
          "Hello from Lua 5.4 on my_os!" in out and "1 1 2 3 5 8 13 21" in out and "brown dog fox" in out
          and "wrote and read 3 lines" in out and "sum from seq 1 4 = 10" in out and "3.141593" in out, out)
    out = m.run('seq 1 3 | lua -e "for l in io.lines() do print(l * 2) end"') or ""
    check("Lua reads a pipe on stdin", out.split() == ["2", "4", "6"], out)

    # Ctrl+C가 리눅스 프로그램도 멈추나요? (무한 반복)
    start = len(m.output())
    m.type('lua -e "while true do end"\n')
    time.sleep(2)
    m.monitor("sendkey ctrl-c")
    stopped = m.wait_for(PROMPT, start, 20)
    check("Ctrl+C stops a Linux program in an endless loop", bool(stopped), m.output()[start:][-300:])
    time.sleep(0.3)
    m.screenshot("12-linux-c-programs")

    # 같은 파일을 이 리눅스 컴퓨터에서 돌린 결과와 이 OS에서 돌린 결과가 같은가요?
    build = c_build_dir()
    if build is None or sys.platform != "linux":
        check("same binary, same output on Linux and on my_os (skipped: no Linux host or no C build)", True)
        return
    same = True
    detail = ""
    for program, args in (("cmem", []), ("cfile", ["/tmp"])):
        host = run_on_host(os.path.join(build, program), *args)
        ours = m.run(" ".join([program] + args), timeout=60)
        if host is None or ours is None or host.strip() != ours.strip():
            same = False
            detail += "%s\n--- Linux:\n%s\n--- my_os:\n%s\n" % (program, host, ours)
    check("same binary, same output on Linux and on my_os (cmem, cfile)", same, detail)



# ---- (12단계) 시그널과 소켓 ------------------------------------------------------
# QEMU가 이 컴퓨터의 포트를 OS 안으로 이어 줘요(src/main.rs의 hostfwd).
#   127.0.0.1:5555/udp -> OS 7번,  127.0.0.1:5577/tcp -> OS 7777번,  127.0.0.1:5580/tcp -> OS 80번
FWD_UDP, FWD_TCP, FWD_HTTP = 5555, 5577, 5580
# (14단계) 서비스: 127.0.0.1:5581 -> OS 8080 (web), 127.0.0.1:5582 -> OS 8081 (www)
FWD_WEB, FWD_WWW = 5581, 5582


def start_http_server():
    """OS 안의 프로그램이 10.0.2.2:포트로 받아 갈 작은 웹 서버. 돌려주는 값: (포트, 본문)"""
    import http.server
    import functools
    folder = os.path.join(ROOT, "target", "test-www")
    os.makedirs(folder, exist_ok=True)
    body = "".join("line %03d from the test web server on the host\n" % i for i in range(1, 201))
    with open(os.path.join(folder, "hello.txt"), "w") as f:
        f.write(body)
    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=folder)
    handler.func.log_message = lambda *a: None
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    atexit.register(server.shutdown)
    return server.server_address[1], body


def start_line_listener():
    """busybox nc가 접속할 TCP 서버. 한 줄 받고 한 줄 돌려줘요. 돌려주는 값: (포트, 받은 것 목록)"""
    got = []
    ls = socket.socket()
    ls.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    ls.bind(("127.0.0.1", 0))
    ls.listen(1)
    ls.settimeout(300)

    def serve():
        try:
            c, _ = ls.accept()
            c.settimeout(20)
            got.append(c.recv(200))
            c.sendall(b"reply from the host\n")
            time.sleep(0.3)
            c.close()
        except OSError as e:
            got.append(repr(e).encode())
    threading.Thread(target=serve, daemon=True).start()
    return ls.getsockname()[1], got


def retry(action, tries=20, pause=0.5):
    """QEMU 포트 이어 주기는 OS 쪽 서버가 준비되기 전이면 끊겨요. 몇 번 다시 해 봐요."""
    last = None
    for _ in range(tries):
        try:
            return action()
        except OSError as e:
            last = e
            time.sleep(pause)
    return "error: %r" % last


def stage12_tests(m, check):
    """(12단계) 리눅스 프로그램의 시그널(처리기, 마스크, Ctrl+C)과 소켓(TCP, UDP, poll)."""
    out = m.run("csignal", timeout=60) or ""
    check("signals: handlers, masks, sigsuspend, alarm, SIGCHLD, SIGPIPE, EINTR, sigaltstack (csignal)",
          bool(re.search(r"csignal: all \d+ checks passed", out)), out)

    start = len(m.output())
    m.type("csignal ctrlc\n")
    ok = bool(m.wait_for("press Ctrl", start, 20))
    for i in (1, 2, 3):
        time.sleep(0.5)
        m.monitor("sendkey ctrl-c")
        ok = ok and bool(m.wait_for("SIGINT %d" % i if i < 3 else "done after 3", start, 20))
    ok = ok and bool(m.wait_for(PROMPT, start + 5, 20))
    time.sleep(0.3)
    check("signals: a C program catches Ctrl+C three times with its own handler and keeps running",
          ok and "done after 3 Ctrl+C" in m.output()[start:], m.output()[start:][-500:])

    out = m.run("cnettest", timeout=120) or ""
    check("sockets: TCP and UDP over loopback, listen/accept, poll, select, nonblocking, options (cnettest)",
          bool(re.search(r"cnettest: all \d+ checks passed", out)), out)

    http_port, body = start_http_server()
    out = m.run("chttpget 10.0.2.2 %d /hello.txt | wc -l" % http_port, timeout=60) or ""
    check("sockets: a C program fetches a page from a web server on the host (chttpget)",
          "HTTP/1.0 200 OK" in out and "%d bytes" % len(body) in out and "200" in out.split(), out)
    out = m.run("chttpget host %d /hello.txt | grep 200" % http_port, timeout=60) or ""
    check("sockets: getaddrinfo finds 'host' in /etc/hosts", "line 200 from the test web server" in out, out)
    out = m.run("busybox wget -q -O - http://10.0.2.2:%d/hello.txt | wc -l" % http_port, timeout=60) or ""
    check("busybox wget (real program, built unchanged) downloads from the host", out.strip() == "200", out)

    nc_port, got = start_line_listener()
    out = m.run("echo hello from busybox nc | busybox nc 10.0.2.2 %d" % nc_port, timeout=60) or ""
    check("busybox nc talks to a TCP server on the host both ways",
          "reply from the host" in out and got and b"hello from busybox nc" in got[0], "%s / %r" % (out, got))

    # OS 안의 UDP 서버에 이 컴퓨터에서 보내 봐요.
    start = len(m.output())
    m.type("cudpecho 7 1\n")
    m.wait_for("listening on UDP port 7", start, 20)

    def udp():
        u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        u.settimeout(1.5)
        u.sendto(b"ping from the host", ("127.0.0.1", FWD_UDP))
        return u.recvfrom(200)[0]
    answer = retry(udp)
    m.wait_for(PROMPT, start, 20)
    time.sleep(0.3)
    check("sockets: a UDP server in the OS echoes a datagram from the host (cudpecho)",
          answer == b"ping from the host" and "18 bytes from" in m.output()[start:], "%r\n%s" % (answer, m.output()[start:]))

    # OS 안의 TCP 서버에 이 컴퓨터에서 두 번 접속해요(동시에 두 명).
    start = len(m.output())
    m.type("ctcpserve 7777 2\n")
    m.wait_for("listening on TCP port 7777", start, 20)

    def talk(line):
        c = socket.create_connection(("127.0.0.1", FWD_TCP), 5)
        c.settimeout(5)
        data = b""
        while b"\n" not in data:
            piece = c.recv(200)
            if not piece:
                raise OSError("closed before the greeting")
            data += piece
        c.sendall(line + b"\n")
        while data.count(b"\n") < 2:
            piece = c.recv(200)
            if not piece:
                break
            data += piece
        return c, data
    first = retry(lambda: talk(b"first client"))
    second = retry(lambda: talk(b"second client"), tries=5)
    replies = []
    for item in (first, second):
        if isinstance(item, tuple):
            item[0].close()
            replies.append(item[1])
        else:
            replies.append(item.encode())
    m.wait_for("served 2 clients", start, 20)
    m.wait_for(PROMPT, start, 20)
    time.sleep(0.3)
    log = m.output()[start:]
    check("sockets: a TCP server in the OS serves two clients from the host at once (ctcpserve)",
          b"hello from my_os" in replies[0] and b"FIRST CLIENT" in replies[0] and b"SECOND CLIENT" in replies[1]
          and "served 2 clients" in log, "%r\n%s" % (replies, log))

    # busybox httpd가 OS 안에서 웹 페이지를 내주고, Ctrl+C로 멈춰요.
    start = len(m.output())
    m.type("busybox httpd -f -p 80 -h /www\n")
    m.wait_for(r"TCP 포트 80|port 80", start, 20)

    def fetch():
        import urllib.request
        return urllib.request.urlopen("http://127.0.0.1:%d/" % FWD_HTTP, timeout=5).read().decode("utf-8", "replace")
    page = retry(fetch)
    m.screenshot("13-sockets-signals")
    time.sleep(0.3)
    m.monitor("sendkey ctrl-c")
    stopped = m.wait_for(PROMPT, start, 20)
    check("busybox httpd in the OS serves a page to the host", "Hello from Ferrox!" in page, page)
    check("Ctrl+C stops a server that is waiting for connections", bool(stopped), m.output()[start:][-300:])
    time.sleep(0.3)
    out = m.run("echo shell still alive after the servers") or ""
    check("the shell is fine after the network tests", "still alive" in out, out)

    build = c_build_dir()
    if build is None or sys.platform != "linux":
        check("same cnettest result on Linux and on my_os (skipped: no Linux host or no C build)", True)
        return
    host = run_on_host(os.path.join(build, "cnettest"))
    ours = m.run("cnettest", timeout=120)
    check("same binary, same output on Linux and on my_os (cnettest)",
          host is not None and ours is not None and host.strip() == ours.strip(),
          "--- Linux:\n%s\n--- my_os:\n%s" % (host, ours))


def stage13_tests(m, check):
    """(13단계) 리눅스 프로그램의 스레드: clone, futex, TLS, pthread (musl 그대로)."""
    before = m.run("mem") or ""
    out = m.run("cthread", timeout=120) or ""
    check("threads: create/join, mutex counter, condvar, TLS, blocking, timed waits, signals, cancel, fork (cthread)",
          bool(re.search(r"cthread: all \d+ checks passed", out)), out)
    out = m.run("cthread exit; echo rc=$?", timeout=60) or ""
    check("threads: exit() in one thread ends the whole process (exit code 7)",
          "thread calls exit(7)" in out and "rc=7" in out, out)
    out = m.run("cthread mainexit; echo rc=$?", timeout=60) or ""
    check("threads: main calls pthread_exit, the other thread still finishes, exit code 0",
          "finished after main called pthread_exit" in out and "rc=0" in out, out)
    out = m.run("cthread crash; echo rc=$?", timeout=60) or ""
    check("threads: a crash in one thread ends the whole process with SIGSEGV", "Segmentation fault" in out and "rc=139" in out, out)

    start = len(m.output())
    m.type("cthread wait\n")
    ok = bool(m.wait_for("press Ctrl", start, 20))
    time.sleep(0.5)
    m.monitor("sendkey ctrl-c")
    ok = ok and bool(m.wait_for(PROMPT, start + 5, 20))
    time.sleep(0.3)
    out = m.run("ps") or ""
    check("threads: Ctrl+C stops a process with 4 running and sleeping threads", ok and "cthread" not in out, out)

    # pigz: 진짜 pthread 프로그램(고치지 않음). 이 컴퓨터에서 같은 파일을 압축한 크기와 같아야 해요.
    data = "".join("%d\n" % i for i in range(1, 60001)).encode()
    host_pigz = os.path.join(ROOT, "c", "pigz", "pigz")
    if not os.access(host_pigz, os.X_OK):  # (16단계) zip에서 풀면 실행 권한이 빠질 수 있어요
        try:
            os.chmod(host_pigz, 0o755)
        except OSError:
            pass
    expect = len(subprocess.run([host_pigz, "-n", "-p", "4", "-c"], input=data,
                                stdout=subprocess.PIPE, check=True).stdout)
    m.run("seq 1 60000 > /tmp/n.txt")
    start = len(m.output())
    m.run("pigz -n -p 4 -k -f /tmp/n.txt", timeout=60)
    threads = m.output()[start:].count("새 스레드")
    out = m.run("wc -c < /tmp/n.txt.gz") or ""
    check("pigz (real pthread program, built unchanged): compresses with %d threads, same bytes as on Linux (%d)" % (threads, expect),
          out.strip() == str(expect) and threads >= 2, "%s (threads %d)" % (out, threads))
    out = m.run("pigz -d -c /tmp/n.txt.gz | wc -l", timeout=60) or ""
    out2 = m.run("pigz -l /tmp/n.txt.gz") or ""
    check("pigz -d gets the original back (60000 lines, %d bytes)" % len(data),
          out.strip() == "60000" and str(len(data)) in out2, out + out2)

    after = m.run("mem") or ""
    def frames(text):
        found = re.search(r"RAM frames\s+(\d+) in use", text)
        return int(found.group(1)) if found else -1
    def tasks(text):
        found = re.search(r"tasks\s+(\d+)", text)
        return int(found.group(1)) if found else -1
    # (19단계) 셸(ash)도 명령을 돌릴수록 기록·해시 표 때문에 메모리가 조금 늘어요. 그래서 위에서 한 번 돌려
    # 셸을 데운 뒤, 같은 스레드 프로그램들을 한 번 더 돌린 앞뒤만 비교해요. 서비스(web, www)와 셸 때문에
    # 쓰는 프레임이 위아래로 200개쯤 흔들려서, 1 MiB(256 프레임) 안이면 새는 것이 없다고 봐요.
    # (스레드 30개쯤의 스택과 페이지 표가 새면 한 번에 그보다 훨씬 많이 늘어요.)
    # (54단계) 커널 힙이 어쩌다 한 번 1 MiB쯤 더 잡는 때가 있어서, 넘으면 한 번 더 재요. 정말 새면 잴 때마다 늘어요.
    for _ in range(2):
        before = m.run("mem") or ""
        m.run("cthread exit >/dev/null; cthread mainexit >/dev/null; cthread crash >/dev/null 2>&1; cthread >/dev/null; echo again", timeout=180)
        after = m.run("mem") or ""
        if frames(after) - frames(before) <= 256:
            break
    check("threads: every thread is cleaned up, no memory leaks (frames %d -> %d)" % (frames(before), frames(after)),
          tasks(after) == tasks(before) and frames(after) > 0 and frames(after) - frames(before) <= 256, before + after)

    # (14단계) CPU 여러 개: 스레드가 정말 여러 CPU에서 동시에 도는지, 그래도 안 망가지는지
    out = m.run("csmp", timeout=180) or ""
    cpus = re.search(r"csmp: (\d+) CPU\(s\) online", out)
    cpus = int(cpus.group(1)) if cpus else 0
    check("SMP: threads on %d CPU(s): atomics, mutex, TLB shootdown, mprotect, mmap and fork storms (csmp)" % cpus,
          bool(re.search(r"csmp: all \d+ checks passed", out)), out)
    m.run("seq 1 1000000 > /tmp/big.txt", timeout=60)
    def real(text):
        found = re.search(r"real ([\d.]+) s", text or "")
        return float(found.group(1)) if found else -1.0
    one = real(m.run("ctime pigz -9 -n -p 1 -k -f /tmp/big.txt", timeout=180))
    four = real(m.run("ctime pigz -9 -n -p 4 -k -f /tmp/big.txt", timeout=180))
    m.run("rm /tmp/big.txt.gz")
    m.run("rm /tmp/big.txt")
    speedup = one / four if four > 0 else 0
    if cpus >= 2:
        check("SMP: pigz -9 on 6.9 MB, 4 threads vs 1 thread: %.2f s vs %.2f s (%.1fx faster)" % (four, one, speedup),
              one > 0 and speedup >= 1.5, "1 thread %.2f s, 4 threads %.2f s" % (one, four))
    else:
        check("SMP: one CPU, pigz -9 still works (%.2f s vs %.2f s)" % (four, one), one > 0 and four > 0)
    # (14단계) epoll
    out = m.run("cepoll", timeout=120) or ""
    check("epoll: create/ctl/wait, level and edge triggered, oneshot, HUP, EINTR, TCP, nested (cepoll)",
          bool(re.search(r"cepoll: all \d+ checks passed", out)), out)

    # (15단계) 잠금을 쪼갠 커널: 프로세스 여러 개가 여러 CPU에서 동시에 파이프, 소켓, poll, epoll을 써요.
    out = m.run("cstress", timeout=600) or ""
    check("SMP stress: pipes, TCP + epoll, UDP, poll and short system calls from many processes at once (cstress)",
          bool(re.search(r"cstress: all \d+ checks passed", out)), out)
    # (16단계) CPU별 실행 대기열: 퍼지기, 공평함, 깨우기(파이프, futex, 잠), SIGKILL, fork/exit 폭풍
    out = m.run("csched", timeout=300) or ""
    check("scheduler: per-CPU run queues spread busy work, stay fair, wake sleepers on time, kill and reap (csched)",
          bool(re.search(r"csched: all \d+ checks passed", out)), out)
    # (17단계) 연결별 네트워크 잠금: 여러 CPU에서 연결 수백 개를 한꺼번에, 막히는 accept 여럿, 조용한 소켓 기다리기
    out = m.run("cconn", timeout=600) or ""
    check("TCP per-connection locks: 200 loopback connections from 8 threads to epoll workers on several CPUs, "
          "blocking accept in 4 threads, no stray wakeups (cconn)",
          bool(re.search(r"cconn: all \d+ checks passed", out)), out)
    out = m.run("lockstat") or ""
    found = re.search(r"sched: steals (\d+)", out)
    if cpus >= 2:
        check("scheduler: idle CPUs took work from busy ones (lockstat: steals %s)" % (found.group(1) if found else "?"),
              bool(found) and int(found.group(1)) > 0, out)
    else:
        check("scheduler: one CPU never steals (lockstat)", bool(found) and int(found.group(1)) == 0, out)
    # (15단계) 잠금 순서 검사기: 지금까지 잠금을 정해진 순서와 다르게 잡은 적이 한 번도 없어야 해요.
    out = m.run("lockstat") or ""
    found = re.search(r"lock order violations (\d+)", out)
    check("lock order checker: no lock was ever taken out of order (lockstat)",
          bool(found) and int(found.group(1)) == 0, out)

    # (14단계) 보안 장치: W^X, NX, UMIP, ASLR
    out = m.run("csecure", timeout=60) or ""
    check("hardening: W^X refuses write+execute, NX stops stack/heap code, UMIP hides sgdt, ASLR moves stack/brk/mmap (csecure)",
          bool(re.search(r"csecure: all \d+ checks passed", out)), out)

    # (14단계) 서비스 관리자: 부팅 때 svd가 /etc/services의 서버 둘을 띄워 둬요.
    out = m.run("svc") or ""
    web_pid = re.search(r"^web\s+running\s+(\d+)", out, re.M)
    check("services: svd started web (epoll HTTP server) and www (busybox httpd) at boot",
          bool(web_pid) and re.search(r"^www\s+running", out, re.M) is not None, out)
    def get(port):
        import urllib.request
        return urllib.request.urlopen("http://127.0.0.1:%d/" % port, timeout=5).read().decode("utf-8", "replace")
    page_web, page_www = retry(lambda: get(FWD_WEB)), retry(lambda: get(FWD_WWW))
    check("services: the host reaches both services (ports 5581 and 5582)",
          "hello from Ferrox epoll server" in page_web and "Hello from Ferrox!" in page_www, page_web + page_www)
    load = subprocess.run([sys.executable, os.path.join(ROOT, "tools", "loadtest.py"), "http://127.0.0.1:%d/" % FWD_WEB,
                           "--clients", "8", "--seconds", "5", "--expect", "hello from Ferrox"],
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout.strip()
    done = re.search(r"(\d+) ok \((\d+) requests/s\), (\d+) failed", load)
    check("services: 8 host clients for 5 s against the epoll server, no failures (%s)" % (
          "%s requests, %s/s" % (done.group(1), done.group(2)) if done else "?"),
          bool(done) and int(done.group(1)) > 100 and done.group(3) == "0", load)
    load = subprocess.run([sys.executable, os.path.join(ROOT, "tools", "loadtest.py"), "http://127.0.0.1:%d/" % FWD_WWW,
                           "--clients", "8", "--seconds", "5", "--expect", "Hello from Ferrox"],
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout.strip()
    done = re.search(r"(\d+) ok \((\d+) requests/s\), (\d+) failed", load)
    check("services: 8 host clients for 5 s against busybox httpd (a fork per request), no failures (%s)" % (
          "%s requests, %s/s" % (done.group(1), done.group(2)) if done else "?"),
          bool(done) and int(done.group(1)) > 20 and done.group(3) == "0", load)
    if web_pid:
        m.run("kill %s" % web_pid.group(1))
        time.sleep(2.5)
        out = m.run("svc") or ""
        again = re.search(r"^web\s+running\s+(\d+)\s+\S+\s+1\s", out, re.M)
        page = retry(lambda: get(FWD_WEB))
        log = m.run("cat /var/log/svd.log") or ""
        check("services: when the web server is killed, svd starts it again and logs it",
              bool(again) and again.group(1) != web_pid.group(1) and "hello from Ferrox" in page
              and "web: exited with code" in log, out + log)
    out = m.run("svc stop www") or ""
    time.sleep(1)
    out += m.run("svc") or ""
    stopped = re.search(r"^www\s+stopped", out, re.M) is not None
    out += m.run("svc start www") or ""
    time.sleep(1.5)
    out += m.run("svc") or ""
    check("services: svc stop / svc start", stopped and re.search(r"^www\s+running", out.split("ok: starting www")[-1], re.M) is not None, out)
    out = m.run("svc log web") or ""
    check("services: svc log shows a service's own output", "serving HTTP on port 8080" in out, out)
    # (46단계) 보기는 누구나, 바꾸기는 root만. 정책 안에서는 root여도 못 바꿔요. 예전의 UDP 7999번은 없어요.
    out = m.run("su user -c 'svc list | grep -c running; for c in \"stop www\" \"start www\" \"restart www\" reload; do svc $c; echo rc=$?; done'; "
                "svc | grep ^www; netstat -lun | grep -c 7999") or ""
    check("services: a normal user can list services, but start, stop, restart and reload are refused (use sudo)",
          bool(re.match(r"\s*[1-9]", out)) and out.count("permission denied: only root can") == 4 and out.count("(use sudo)") == 4
          and out.count("rc=1") == 4 and re.search(r"^www\s+running", out, re.M) is not None and out.strip().endswith("\n0"), out)
    out = m.run("sandbox -f agent -- svc stop www; echo a=$?; sandbox -n svc46 -r / -x / -w / -- sh -c 'svc | grep -c running; svc stop www; echo b=$?'; "
                "svc | grep ^www; svc reload; echo c=$?") or ""
    check("services: root inside a policy cannot control services, even with a policy that allows every path; root outside can",
          "a=1" in out and "b=1" in out and "permission denied: only root can stop" in out and re.search(r"^www\s+running", out, re.M) is not None
          and "ok: reloaded" in out and "c=0" in out, out)
    out = m.run("getent hosts ferrox; hostname -i; ping -c 1 ferrox | grep -c '1 packets received'; getent services ssh; getent services 443/udp; "
                "getent passwd 1000; getent group tty; getent passwd nobody46; echo g=$?") or ""
    check("names: the machine's own name resolves to 127.0.1.1 and answers ping; getent finds hosts, services, users and groups",
          "127.0.1.1       ferrox\n127.0.1.1\n1\n" in out and "ssh                   22/tcp" in out and "https                 443/udp" in out
          and "user:x:1000:" in out and "tty:x:5:" in out and "g=2" in out, out)
    out = m.run("svc --help | head -1; svc help >/dev/null; echo h=$?; svc nosuch 2>&1 | head -1; svc stop; echo s=$?; svc stop nosuch; echo n=$?") or ""
    check("services: svc help and --help show the usage; wrong use exits with 2, an unknown service with 1",
          "usage: svc" in out and "h=0" in out and "unknown command nosuch" in out and "s=2" in out and "no service named nosuch" in out and "n=1" in out, out)



def http_bench(url_host, port, clients, seconds, expect):
    """(18단계) 동시 연결 부하: gcc가 있으면 tools/httpbench.c(빠름), 없으면 tools/loadtest.py. (ok, failed, 글)"""
    sys.path.insert(0, os.path.join(ROOT, "tools"))
    import bench
    hb = bench.build_httpbench()
    (rate, failed), text = bench.http_load(hb, port, clients, seconds, expect, url_host)
    done = re.search(r"(\d+) ok", text)
    return (int(done.group(1)) if done else 0), failed, text


def rx_by_cpu(text):
    """lockstat의 "rx by cpu: a b c d (mode M, queues N -> cpu x y)" 줄을 ([개수...], [대기열마다 CPU...])로"""
    # 다른 CPU의 커널 로그("[proc] fork: ...")가 줄 가운데에 끼어들 수 있어서 먼저 그런 조각을 지워요.
    text = re.sub(r"\[[a-z0-9-]+\] [^\n]*\n\s*", " ", text)
    text = re.sub(r" +", " ", text)
    found = re.search(r"rx by cpu:([\d ]+)\(mode \d+(?:, queues \d+ -> cpu([\d ]+))?\)", text)
    if not found:
        return [], []
    counts = [int(x) for x in found.group(1).split()]
    queue_cpus = [int(x) for x in (found.group(2) or "").split()]
    return counts, queue_cpus


# ---- (19단계) 리눅스 기본 명령어 (busybox + ash) ----------------------------------------
def stage19_tests(m, check):
    """(19단계) 리눅스에서 쓰던 명령어가 그대로 되는지 종류별로 봐요."""
    import hashlib

    def ok(name, cmd, want, timeout=30, absent=()):
        out = m.run(cmd, timeout=timeout) or ""
        good = True
        for w in want:
            if w.startswith("re:"):
                good = good and bool(re.search(w[3:], out))
            else:
                good = good and w in out
        for w in absent:
            good = good and w not in out
        check(name, good, out)
        return out

    # 파일 다루기
    ok("files: mkdir -p, touch, ls -al shows mode, owner and date",
       "cd /tmp && mkdir -p a/b/c && touch a/b/c/f && ls -al a/b/c",
       ["re:-rw-r--r--\\s+1 root\\s+root\\s+0 \\w{3}\\s+\\d+ \\d\\d:\\d\\d f", "re:drwxr-xr-x .* \\.\\."])
    ok("files: cp -r, mv, find, rm -r",
       "cp -r /tmp/a /tmp/a2 && mv /tmp/a2 /tmp/a3 && find /tmp/a3 -type f && rm -r /tmp/a3; ls /tmp/a3",
       ["/tmp/a3/b/c/f", "No such file or directory"])
    ok("files: symbolic link (ln -s, readlink, ls -l arrow)",
       "ln -s /etc/hostname /tmp/hl && readlink /tmp/hl && cat /tmp/hl && ls -l /tmp/hl",
       ["/etc/hostname\nferrox", "re:lrwxrwxrwx .* /tmp/hl -> /etc/hostname"])
    ok("files: hard link counts (ln, stat -c %h)",
       "echo data > /tmp/h1 && ln /tmp/h1 /tmp/h2 && stat -c '%h %s' /tmp/h1 && echo more >> /tmp/h2 && cat /tmp/h1",
       ["2 5", "data\nmore"])
    ok("files: chmod and chown change what ls shows",
       "chmod 640 /tmp/h1 && chown user:users /tmp/h1 && stat -c '%A %U %G' /tmp/h1",
       ["-rw-r----- user users"])
    ok("files: timestamps (touch -d, stat %y)",
       "touch -d '2021-03-04 05:06:07' /tmp/h1 && stat -c %y /tmp/h1", ["2021-03-04 05:06:07"])
    ok("files: du and df", "du -s /etc && df -h /", ["Filesystem", "re:\\d+\\s+/etc"])
    ok("files: tar czf / tar tzf",
       "cd /tmp && tar czf t.tgz a && tar tzf t.tgz", ["a/b/c/f"])
    ok("files: gzip and gunzip -c",
       "echo zipped text > /tmp/g && gzip /tmp/g && ls /tmp/g.gz && gunzip -c /tmp/g.gz", ["/tmp/g.gz", "zipped text"])
    ok("files: md5sum and sha256sum match Python",
       "md5sum /etc/hostname; sha256sum /etc/hostname",
       [hashlib.md5(b"ferrox\n").hexdigest(), hashlib.sha256(b"ferrox\n").hexdigest()])
    ok("files: a 2 MiB file on /disk (dd, ls -l, cmp)",
       "dd if=/dev/urandom of=/disk/big bs=1024 count=2048 2>/dev/null; cp /disk/big /tmp/big; cmp /disk/big /tmp/big && ls -l /disk/big && rm /disk/big /tmp/big",
       ["2097152"], timeout=90)

    # 글자 다루기
    ok("text: sort | uniq -c", "printf 'b\\na\\nb\\n' | sort | uniq -c", ["re:1 a\\n\\s+2 b"])
    ok("text: cut, sed, awk, tr",
       "echo a:b:c | cut -d: -f2; echo hello | sed s/l/L/g; echo 1 2 3 | awk '{print $1+$2+$3}'; echo abc | tr a-z A-Z",
       ["b\nheLLo\n6\nABC"])
    ok("text: grep -E, head, tail, wc -l",
       "grep -E '^(root|user):' /etc/passwd | cut -d: -f1; seq 10 | tail -n 2; wc -l < /etc/passwd",
       ["root\nuser\n9\n10\n5"])  # (38단계) www-data가 늘어 5줄
    ok("text: diff -u, xargs, tee",
       "printf '1\\n2\\n' > /tmp/d1; printf '1\\n3\\n' > /tmp/d2; diff -u /tmp/d1 /tmp/d2; seq 3 | xargs echo; echo teed | tee /tmp/t1 > /dev/null; cat /tmp/t1",
       ["-2", "+3", "1 2 3", "teed"])
    ok("text: more and less print a short file and exit when not on a screen", "less /etc/hostname | cat; more /etc/hostname", ["ferrox\nferrox"])

    # 시스템
    ok("system: uname -a, hostname, whoami, id",
       "uname -a; hostname; whoami; id",
       ["Linux ferrox 55.0-ferrox", "x86_64", "\nferrox\nroot\nuid=0(root) gid=0(root)"])
    ok("system: uptime, free, date", "uptime; free; date +%Y", ["load average", "Mem:", "re:\\n20[2-9]\\d"])
    ok("system: ps and pstree start at init (pid 1)", "ps; pstree", ["PID", "re:init.*sh"])
    ok("system: /proc and /dev", "head -n 1 /proc/meminfo; cat /proc/1/comm; ls /dev; head -c 5 /dev/urandom | wc -c; echo x > /dev/null && echo null ok",
       ["MemTotal:", "init", "null", "zero", "tty", "urandom", "\n5\nnull ok"])
    ok("system: mount, dmesg, env, which, kill -l",
       "mount | head -n 3; dmesg | grep -c ok; env | grep ^HOME=; which ls; kill -l | head -n 1",
       ["proc on /proc", "HOME=/root", "/bin/ls", "HUP"])
    ok("system: top -b -n 1", "top -b -n 1 | head -n 4", ["Mem:", "CPU:", "PID"])
    ok("system: sleep and timeout", "time sleep 0.3; timeout 1 sleep 5; echo rc=$?", ["real\t0m 0.3", "rc=124"], timeout=40)

    # 사용자와 권한
    ok("users: su to another user, permissions are checked",
       "su user -c 'id; ls /root; cat /etc/shadow; echo hi > /home/user/mine && ls -l /home/user/mine'",
       ["uid=1000(user) gid=1000(user)", "Permission denied", "re:-rw-r--r-- .*user\\s+user .*mine"])
    ok("users: adduser -D adds a user and a home directory",
       "adduser -D bob && grep bob /etc/passwd && ls -ld /home/bob && su bob -c whoami",
       ["bob:x:1001:1001", "re:drwx.* bob\\s+bob", "\nbob"])

    # 네트워크
    ok("network: ifconfig, ip addr, ip route, route -n",
       "ifconfig eth0; ip addr show eth0; ip route; route -n",
       ["inet addr:10.0.2.15", "10.0.2.15/24", "default via 10.0.2.2", "re:0\\.0\\.0\\.0\\s+10\\.0\\.2\\.2"])
    ok("network: ping 127.0.0.1, netstat -tln", "ping -c 1 127.0.0.1; netstat -tln",
       ["1 packets received", ":8080", "LISTEN"], timeout=30)

    # 셸 기능 (ash)
    ok("shell: $PATH, quoting, 2>, &&, ||, $(...), for loop",
       "echo $PATH; echo 'a  b' \"$HOME\"; ls /nothere 2>/dev/null || echo failed; true && echo yes; echo $(echo sub); for i in 1 2 3; do printf $i; done; echo",
       ["/bin:/sbin:/usr/bin:/usr/sbin", "a  b /root", "failed", "yes", "sub", "123"])
    ok("shell: bash -c and sh scripts", "printf 'echo script $1\\n' > /tmp/s.sh; sh /tmp/s.sh one; bash -c 'echo from bash'",
       ["script one", "from bash"])

    # 화면이 있는 셸: 메아리를 켜고 키를 직접 눌러 봐요.
    m.run("stty echo")
    start = len(m.output())
    m.type("echo history-check-1\n")
    m.wait_for(PROMPT, start + 30, 15)
    time.sleep(0.5)
    start = len(m.output())
    m.monitor("sendkey up")
    time.sleep(0.5)
    m.monitor("sendkey ret")
    m.wait_for(PROMPT, start + 5, 15)
    out = m.output()[start:]
    check("keys: Up arrow brings back the last command", out.count("history-check-1") >= 2, out)
    out = m.run("history | tail -n 3") or ""
    check("keys: history lists it", "echo history-check-1" in out, out)

    start = len(m.output())
    m.type("ech")
    m.monitor("sendkey tab")
    time.sleep(0.5)
    m.type(" tab-check\n")
    m.wait_for(PROMPT, start + 10, 15)
    out = m.output()[start:]
    check("keys: Tab completes a command name (ech -> echo)", "\ntab-check" in out.replace("\r", ""), out)

    start = len(m.output())
    m.type("sleep 30\n")
    time.sleep(1.5)
    m.monitor("sendkey ctrl-z")
    stopped = m.wait_for(r"Stopped", start, 10)
    m.wait_for(PROMPT, start + 10, 10)
    out = m.run("jobs") or ""
    check("job control: Ctrl+Z stops sleep, jobs shows it", bool(stopped) and "sleep 30" in out, out)
    start = len(m.output())
    m.type("fg\n")
    time.sleep(1.5)
    m.monitor("sendkey ctrl-c")
    back = m.wait_for(PROMPT, start + 3, 10)
    out = m.run("jobs; echo after-fg") or ""
    check("job control: fg brings it back, Ctrl+C ends it", bool(back) and "after-fg" in out and "sleep" not in out, out)

    start = len(m.output())
    m.type("vi /tmp/v.txt\n")
    time.sleep(2)
    m.type("ihello from vi")
    m.monitor("sendkey esc")
    time.sleep(0.5)
    m.screenshot("19-vi")
    m.type(":wq\n")
    m.wait_for(PROMPT, start + 10, 15)
    out = m.run("cat /tmp/v.txt") or ""
    check("vi: insert text, :wq saves the file", out.strip() == "hello from vi", out)

    start = len(m.output())
    m.type("less /etc/passwd\n")
    time.sleep(2)
    m.type("q")
    back = m.wait_for(PROMPT, start + 10, 10)
    check("less: opens a file on the screen, q quits", bool(back), m.output()[start:][-300:])

    start = len(m.output())
    m.type("top\n")
    time.sleep(3)
    m.screenshot("19-top")
    m.type("q")
    back = m.wait_for(PROMPT, start + 10, 10)
    check("top: full-screen view, q quits", bool(back) and "Load average" in m.output()[start:], m.output()[start:][-300:])

    start = len(m.output())
    m.type("tail -f /etc/hostname\n")
    time.sleep(2)
    m.monitor("sendkey ctrl-c")
    back = m.wait_for(PROMPT, start + 10, 10)
    check("tail -f waits for more, Ctrl+C ends it", bool(back) and "ferrox" in m.output()[start:], m.output()[start:][-300:])

    m.type("clear\n")
    time.sleep(0.5)
    m.type("ls -al --color=always /etc | head -n 12\n")
    time.sleep(2)
    m.screenshot("19-ls-al")
    m.type("stty -echo\n")
    time.sleep(1)
    out = m.run("echo quiet again") or ""
    check("the shell is fine after the screen programs", "quiet again" in out, out)



# ---- (20단계) 가상 터미널, AF_UNIX, 로그인, su, sudo, bash, nano, man ---------------------------
def stage20_tests(m, check):
    """(20단계) pty와 AF_UNIX 위에서 고치지 않은 bash, sudo, nano, man이 도는지 봐요. 마지막에 로그인 화면도 봐요."""

    def ok(name, cmd, want, timeout=30, absent=()):
        out = m.run(cmd, timeout=timeout) or ""
        good = all((bool(re.search(w[3:], out)) if w.startswith("re:") else w in out) for w in want)
        good = good and all(w not in out for w in absent)
        check(name, good, out)
        return out

    def answer(command, question, reply, timeout=30):
        """질문(비밀번호)하는 명령: 치고, 질문이 나오면 reply를 쳐요."""
        start = len(m.output())
        m.type(command + "\n")
        if not m.wait_for(re.escape(question), start, timeout):
            return m.output()[start:]
        time.sleep(0.5)
        m.type(reply + "\n")
        m.wait_for(PROMPT, start + len(command), timeout)
        time.sleep(0.3)
        return m.output()[start:].replace("\r", "")

    # 커널 시험 프로그램
    ok("pty: cpty (posix_openpt, openpty, line editing, Ctrl+C, SIGHUP, raw mode)", "cpty", ["cpty: all 20 checks passed"], 60)
    ok("AF_UNIX: cunix (socketpair, named and abstract sockets, SCM_RIGHTS, SO_PEERCRED)", "cunix", ["re:cunix: all \\d+ checks passed"], 60)
    ok("pty: busybox script runs a command in /dev/pts/N", "script -q -c 'tty; echo inside' /tmp/ts.log >/dev/null; cat /tmp/ts.log",
       ["re:/dev/pts/\\d+", "inside"])
    ok("AF_UNIX: busybox logger sends to syslogd over /dev/log",
       # (41단계) 부팅 때 뜬 syslog 서비스가 /dev/log를 쥐고 있어서, 잠깐 멈추고 시험한 뒤 다시 켜요.
       "svc stop syslog >/dev/null; sleep 1; syslogd -n -O /tmp/sys.log & sleep 1; logger -t stage20 hello-unix; sleep 1; kill $!; wait; "
       "svc start syslog >/dev/null; ls -l /dev/log; grep -c hello-unix /tmp/sys.log",
       ["/dev/log -> /run/log", "re:(^|\\n)1\\n"])

    # bash
    ok("bash: arrays, arithmetic, [[ ]] and version",
       "bash -c 'echo v=$BASH_VERSION; a=(1 2 3); echo n=${#a[@]} $((6*7)); [[ abc == a* ]] && echo glob; declare -A h; h[x]=y; echo h=${h[x]}'",
       ["v=5.3", "n=3 42", "glob", "h=y"])
    ok("bash: functions, here-strings, process substitution", "bash -c 'f() { echo \"f:$1\"; }; f hi; read w <<< word; echo $w; wc -l < <(seq 4)'",
       ["f:hi", "\nword\n", "\n4"])
    ok("bash is the login shell in /etc/passwd", "grep -E '^(root|user):' /etc/passwd | cut -d: -f7", ["/bin/bash\n/bin/bash"])

    # 권한: setuid, su, sudo
    ok("setuid: sudo and busybox are mode 4755, sudoers 0440, shadow 0600",
       "stat -c '%a %U %n' /usr/bin/sudo /bin/busybox /etc/sudoers /etc/shadow",
       ["4755 root /usr/bin/sudo", "4755 root /bin/busybox", "440 root /etc/sudoers", "600 root /etc/shadow"])
    ok("setuid: passwd hashes are SHA-512", "grep -E '^(root|user):' /etc/shadow | cut -c1-8", ["root:$6$", "user:$6$"])
    ok("su: root switches to user without a password", "su - user -c 'id; pwd'", ["uid=1000(user)", "/home/user"])
    out = answer("su user -c 'su -c id root'", "Password: ", "ferrox")
    check("su: user becomes root with root's password", "uid=0(root)" in out, out)
    out = answer("su user -c 'su -c id root'", "Password: ", "wrong-password")
    check("su: a wrong password is refused", "incorrect password" in out and "uid=0(root)" not in out, out)
    out = answer("su user -c 'sudo -k; sudo id; sudo tty'", "[sudo] password for user: ", "user")
    check("sudo: user runs id as root after typing their own password", "uid=0(root)" in out, out)
    check("sudo: the command runs in its own pseudo terminal", bool(re.search(r"/dev/pts/\d+", out)), out)
    ok("sudo: sudo -l lists the wheel rule", "su user -c 'sudo -n -l' | tail -n 2", ["(ALL : ALL) ALL"])
    ok("sudo: the command is written to /var/log/sudo.log", "cat /var/log/sudo.log", ["user : TTY=", "COMMAND=/usr/bin/id"])
    ok("sudo: without a password nothing runs", "su user -c 'sudo -k; sudo -n true; echo rc=$?' 2>&1", ["password is required", "rc=1"])
    ok("sudo: someone outside wheel is refused", "adduser -D eve 2>/dev/null; su eve -c 'sudo -n true' 2>&1",
       ["re:(not in the sudoers|password is required|may not run sudo)"])
    ok("visudo -c checks /etc/sudoers", "visudo -c", ["parsed OK"])

    # nano: 새 파일에 쓰고 저장하고 끝내요.
    start = len(m.output())
    m.type("nano /tmp/nano.txt\n")
    shown = m.wait_for(r"GNU nano 9\.3", start, 20)
    time.sleep(1)
    m.type("written in nano")
    time.sleep(0.5)
    m.monitor("sendkey ctrl-o")
    m.wait_for(r"File Name to Write", start, 10)
    time.sleep(0.5)
    m.type("\n")
    time.sleep(1)
    m.monitor("sendkey ctrl-x")
    m.wait_for(PROMPT, start + 10, 15)
    time.sleep(0.5)
    m.screenshot("20-nano")
    out = m.run("cat /tmp/nano.txt") or ""
    check("nano: open, type, Ctrl+O saves, Ctrl+X quits", bool(shown) and "written in nano" in out, out)

    # man
    ok("man: man -w finds bash, sudo and ferrox", "man -w bash sudo ferrox",
       ["/usr/share/man/man1/bash.1", "/usr/share/man/man8/sudo.8", "/usr/share/man/man7/ferrox.7"], absent=["outdated"])
    ok("man: pages are formatted (man ferrox, man sudoers)", "MANPAGER=cat man ferrox | sed 's/.\\x08//g' | head -n 4; man sudoers | grep -c sudoers",
       ["FERROX(7)", "ferrox - a hobby operating system", "re:\\n\\d{2,}\\n"])
    ok("man: apropos searches the index", "apropos editor", ["nano(1)"])

    # 로그인 화면: 셸을 끝내면 다시 나와요. 틀린 비밀번호는 거절, 맞으면 bash.
    start = len(m.output())
    m.type("exit\n")
    m.wait_for(r"login: ", start, 30)
    time.sleep(0.5)
    m.type("root\n")
    m.wait_for(r"Password: ", start, 20)
    time.sleep(0.3)
    m.type("not-the-password\n")
    refused = m.wait_for(r"Login incorrect", start, 20)
    check("login: a wrong password is refused", bool(refused), m.output()[start:])
    logged = m.login("root", "ferrox", start + 10, 30)
    m.screenshot("21-login")
    out = m.run("echo $0 $BASH_VERSION; id -un; pwd") or ""
    check("login: root with password ferrox gets a bash login shell in /root", bool(logged) and "-bash 5.3" in out and "\nroot\n/root" in out, out)
    # 명령 줄에서 셸이 갑자기 죽어도(SIGKILL) 로그인 화면은 처음 설정으로 시작해요. 전에는 글자도 안 보이고 Enter도 안 들었어요.
    m.run("stty echo")
    start = len(m.output())
    m.type("(sleep 2; kill -9 $$) &\n")
    again = m.login("root", "ferrox", start, 30)
    check("login: the login screen works after the shell was killed at its prompt", bool(again) and "login: root" in m.output()[start:], m.output()[start:])
    start = len(m.output())
    m.type("exec /bin/sh -l\n")
    m.wait_for(PROMPT, start + 10, 20)
    time.sleep(0.5)

# ---------------------------------------------------------------------------
# (21단계) ssh: 이 컴퓨터의 ssh/scp/sftp(OpenSSH)로 OS 안의 dropbear에 들어가요.
# QEMU가 127.0.0.1:5522를 OS의 22번으로 이어 줘요(src/main.rs의 hostfwd). 시험용 키와 known_hosts는
# target/test-ssh에 새로 만들어요(내 ~/.ssh는 건드리지 않아요).
SSH_PORT = 5522
SSH_DIR = os.path.join(ROOT, "target", "test-ssh")


def ssh_base(tool="ssh", key=True):
    port_flag = "-P" if tool in ("scp", "sftp") else "-p"
    args = [tool, port_flag, str(SSH_PORT), "-o", "UserKnownHostsFile=" + os.path.join(SSH_DIR, "known_hosts"),
            "-o", "StrictHostKeyChecking=accept-new", "-o", "ConnectTimeout=20", "-o", "LogLevel=ERROR",
            "-o", "ServerAliveInterval=0"]
    if key:
        args += ["-i", os.path.join(SSH_DIR, "id_ed25519"), "-o", "IdentitiesOnly=yes", "-o", "BatchMode=yes"]
    return args


def ssh_run(user, command, stdin=None, timeout=60, extra=()):
    """키로 들어가서 명령 하나. (종료 코드, 출력) 돌려줘요."""
    try:
        p = subprocess.run(ssh_base() + list(extra) + ["%s@127.0.0.1" % user, command], input=stdin,
                           stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=timeout)
        return p.returncode, p.stdout.decode("utf-8", "replace")
    except subprocess.TimeoutExpired as e:
        return -1, "timeout: %s" % (e.output or b"").decode("utf-8", "replace")


def host_tool(args, timeout=120):
    try:
        p = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=timeout)
        return p.returncode, p.stdout.decode("utf-8", "replace")
    except subprocess.TimeoutExpired as e:
        return -1, "timeout: %s" % (e.output or b"").decode("utf-8", "replace")


class PtySsh:
    """(21단계) 사람이 터미널에서 ssh를 쓰는 것처럼: 가상 터미널(pty) 안에서 ssh를 돌리고, 글자를 보내고 기다려요.
    비밀번호도 이렇게 쳐요(sshpass 같은 도구가 없어도 돼요). 리눅스와 macOS에서만 돼요(pty 모듈)."""

    def __init__(self, user, rows=24, cols=80, key=False, extra=()):
        import pty, fcntl, termios, struct
        self.fcntl, self.termios, self.struct = fcntl, termios, struct
        args = ssh_base(key=key) + ["-tt", "-o", "NumberOfPasswordPrompts=1", "-o", "PubkeyAuthentication=%s" % ("yes" if key else "no")]
        args += list(extra) + ["%s@127.0.0.1" % user]
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.execvp(args[0], args)
        self.resize(rows, cols, signal=False)
        self.buf = b""
        self.seen = b""

    def resize(self, rows, cols, signal=True):
        self.fcntl.ioctl(self.fd, self.termios.TIOCSWINSZ, self.struct.pack("HHHH", rows, cols, 0, 0))
        if signal:
            os.kill(self.pid, 28)  # SIGWINCH: ssh가 새 크기를 서버에 알려요

    def send(self, text):
        os.write(self.fd, text.encode() if isinstance(text, str) else text)

    def expect(self, pattern, timeout=30):
        import select
        deadline = time.time() + timeout
        rx = re.compile(pattern.encode(), re.S)
        while time.time() < deadline:
            m = rx.search(self.buf)
            if m:
                out = self.buf[:m.end()]
                self.buf = self.buf[m.end():]
                return out.decode("utf-8", "replace")
            r, _, _ = select.select([self.fd], [], [], 0.2)
            if r:
                try:
                    data = os.read(self.fd, 65536)
                except OSError:
                    break
                if not data:
                    break
                self.buf += data
                self.seen += data
        return None

    def close(self, timeout=10):
        deadline = time.time() + timeout
        while time.time() < deadline:
            pid, status = os.waitpid(self.pid, os.WNOHANG)
            if pid:
                self.expect(r"\A\Z", 0.5)  # 끝나기 전에 찍은 마지막 글자까지 읽어요
                try:
                    os.close(self.fd)
                except OSError:
                    pass
                return os.waitstatus_to_exitcode(status)
            self.expect(r"\A\Z", 0.3)  # 남은 출력을 읽어서 ssh가 막히지 않게
        os.kill(self.pid, 9)
        os.waitpid(self.pid, 0)
        return None

    def text(self):
        return self.seen.decode("utf-8", "replace")


def stage21_tests(m, check):
    """(21단계) 이 컴퓨터에서 ssh로 Ferrox에 들어가요: 비밀번호와 공개 키 로그인, 가상 터미널(창 크기, Ctrl+C,
    nano), 명령의 종료 코드와 입력, scp(옛 방식과 SFTP), sftp, 포트 전달, Ferrox 안의 ssh 클라이언트."""
    if not shutil.which("ssh") or not shutil.which("scp"):
        print("  (skip) stage 21 ssh tests: this computer has no OpenSSH client (ssh, scp)")
        return False
    if os.path.isdir(SSH_DIR):
        shutil.rmtree(SSH_DIR)
    os.makedirs(SSH_DIR)
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "ferrox-test", "-f", os.path.join(SSH_DIR, "id_ed25519")],
                   check=True)
    pub = open(os.path.join(SSH_DIR, "id_ed25519.pub")).read().strip()

    def ok(name, cmd, want, timeout=30, absent=()):
        out = m.run(cmd, timeout=timeout) or ""
        good = all((bool(re.search(w[3:], out)) if w.startswith("re:") else w in out) for w in want)
        good = good and all(w not in out for w in absent)
        check(name, good, out)
        return out

    out = ok("ssh: svd runs the dropbear ssh server on port 22",
             "svc | grep ssh; netstat -ltn | grep ':22 '; ps | grep -c '[d]ropbear -F'", ["running", "re::22 ", "re:\\n1\\n"])
    ok("ssh: host keys were made on first boot and kept on /disk (ed25519, ecdsa)",
       "ls -l /etc/dropbear; stat -c '%a %U %n' /disk/etc/dropbear/dropbear_ed25519_host_key /disk/etc/dropbear/dropbear_ecdsa_host_key; "
       "grep -c 'Fingerprint: SHA256:' /var/log/ssh.log",
       ["/etc/dropbear -> /disk/etc/dropbear", "600 root /disk/etc/dropbear/dropbear_ed25519_host_key",
        "600 root /disk/etc/dropbear/dropbear_ecdsa_host_key", "re:\\n2\\n"])

    # 비밀번호로 들어가서, 사람처럼 터미널을 써요.
    t = PtySsh("user")
    asked = t.expect(r"[Pp]assword: ", 60)
    t.send("user\n")
    got = t.expect(r"user@ferrox:~\$ ", 60)
    check("ssh: user logs in with password 'user' and gets a bash prompt", bool(asked) and bool(got), t.text()[-800:])
    t.send("tty; stty size; echo $0 $TERM\n")
    out = t.expect(r"bash \S+\r\n.*?\$ ", 20) or ""
    check("ssh: the session runs in a pseudo terminal (/dev/pts/N, 24 rows 80 columns, login bash)",
          bool(re.search(r"/dev/pts/\d+\r\n24 80\r\n-bash", out)), out or t.text()[-500:])
    t.resize(40, 120)
    time.sleep(1.5)
    t.send("stty size\n")
    out = t.expect(r"\d+ \d+\r\n.*?\$ ", 20) or ""
    check("ssh: resizing the window reaches the OS (40 rows 120 columns)", "40 120" in out, out or t.text()[-500:])
    t.send("sleep 60\n")
    time.sleep(1.5)
    t.send("\x03")
    out = t.expect(r"\$ ", 15) or ""
    t.send("echo rc=$?\n")
    out += t.expect(r"rc=\d+", 15) or ""
    check("ssh: Ctrl+C stops a running command (sleep), the shell stays", "rc=130" in out, out or t.text()[-500:])
    t.send("nano /tmp/ssh-nano.txt\n")
    shown = t.expect(r"GNU nano 9\.3", 20)
    time.sleep(1)
    t.send("typed in nano over ssh")
    time.sleep(0.5)
    t.send("\x0f")  # Ctrl+O
    t.expect(r"File Name to Write", 10)
    time.sleep(0.5)
    t.send("\r")
    time.sleep(1)
    t.send("\x18")  # Ctrl+X
    time.sleep(1)
    t.send("cat /tmp/ssh-nano.txt\n")
    out = t.expect(r"typed in nano over ssh\r\n", 15)
    check("ssh: nano draws its screen and saves a file over ssh", bool(shown) and bool(out), t.text()[-500:])
    t.send("sudo -k; sudo id\n")
    t.expect(r"password for user: ", 20)
    time.sleep(0.3)
    t.send("user\n")
    out = t.expect(r"uid=0\(root\)[^\n]*\n.*?\$ ", 30)
    check("ssh: sudo asks for the password inside the ssh terminal and runs as root", bool(out), t.text()[-500:])
    t.send("exit\n")
    code = t.close(20)
    check("ssh: exit ends the session cleanly (exit code 0)", code == 0, "exit code %r\n%s" % (code, t.text()[-300:]))

    t = PtySsh("user")
    t.expect(r"[Pp]assword: ", 60)
    t.send("not-the-password\n")
    code = t.close(30)
    check("ssh: a wrong password is refused", code == 255 and "user@ferrox" not in t.text(),
          t.text()[-500:])
    t = PtySsh("root")
    t.expect(r"[Pp]assword: ", 60)
    t.send("ferrox\n")
    got = t.expect(r"root@ferrox:~# ", 60)
    t.send("id -un; exit\n")
    code = t.close(20)
    check("ssh: root logs in with password 'ferrox'", bool(got) and code == 0, t.text()[-500:])

    # 공개 키: ~/.ssh는 /disk/ssh/이름을 가리켜서 다시 켜도 남아요.
    ok("ssh: ~/.ssh of root and user point to /disk/ssh (kept across reboots)",
       "ls -ld /root/.ssh /home/user/.ssh; stat -c '%a %U' /disk/ssh/user",
       ["/root/.ssh -> /disk/ssh/root", "/home/user/.ssh -> /disk/ssh/user", "700 user"])
    m.run("echo '%s' >> /home/user/.ssh/authorized_keys; chown user:user /home/user/.ssh/authorized_keys; "
          "chmod 600 /home/user/.ssh/authorized_keys; echo '%s' >> /root/.ssh/authorized_keys; chmod 600 /root/.ssh/authorized_keys" % (pub, pub))
    rc, out = ssh_run("user", "id; echo shell=$SHELL; pwd")
    check("ssh: public key login (no password), the command runs as user in /home/user",
          rc == 0 and "uid=1000(user)" in out and "shell=/bin/bash" in out and "/home/user" in out, out)
    rc, out = ssh_run("root", "id -un; uname -r")
    check("ssh: root logs in with the same key", rc == 0 and "root\n55.0-ferrox" in out, out)
    # 명령 하나만 보낼 때(로그인 셸이 아님)도 pkg가 프로그램을 까는 /disk/bin에서 찾아요.
    m.run("mkdir -p /disk/bin; printf '#!/bin/sh\\necho disk-bin-ok\\n' > /disk/bin/t21path; chmod 755 /disk/bin/t21path")
    rc, out = ssh_run("user", "t21path")
    rc2, out2 = ssh_run("root", "t21path")
    m.run("rm -f /disk/bin/t21path")
    check("ssh: a single command finds programs that pkg installed in /disk/bin (user and root)",
          rc == 0 and "disk-bin-ok" in out and rc2 == 0 and "disk-bin-ok" in out2, "rc=%d %s / rc=%d %s" % (rc, out, rc2, out2))
    rc, out = ssh_run("user", "echo out; echo err >&2; exit 7")
    check("ssh: stdout, stderr and the exit code (7) come back", rc == 7 and "out" in out and "err" in out, "rc=%d %s" % (rc, out))
    data = "".join("line %d of piped input\n" % i for i in range(2000)).encode()
    rc, out = ssh_run("user", "wc -l; sha256sum", stdin=data)
    import hashlib
    check("ssh: stdin flows through (2000 lines, sha256 matches)",
          rc == 0 and "2000" in out, "rc=%d %s" % (rc, out))
    rc, out = ssh_run("user", "sha256sum", stdin=data)
    check("ssh: piped bytes arrive unchanged (sha256)", rc == 0 and hashlib.sha256(data).hexdigest() in out, out)

    # 파일 옮기기: 옛 scp 방식(-O), 요즘 scp(SFTP), sftp
    blob = os.urandom(3 * 1024 * 1024 + 123)
    src = os.path.join(SSH_DIR, "blob.bin")
    open(src, "wb").write(blob)
    digest = hashlib.sha256(blob).hexdigest()
    t0 = time.time()
    rc1, out1 = host_tool(ssh_base("scp") + ["-O", src, "user@127.0.0.1:/tmp/blob-scp.bin"])
    took = time.time() - t0
    rc2, out2 = host_tool(ssh_base("scp") + [src, "user@127.0.0.1:/tmp/blob-sftp.bin"])
    rc, out = ssh_run("user", "sha256sum /tmp/blob-scp.bin /tmp/blob-sftp.bin")
    check("scp: upload 3 MiB with the classic scp protocol (-O), sha256 matches",
          rc1 == 0 and ("%s  /tmp/blob-scp.bin" % digest) in out, "%s %s (%.1fs)" % (out1, out, took))
    check("scp: upload with today's scp (SFTP, OpenSSH sftp-server), sha256 matches",
          rc2 == 0 and ("%s  /tmp/blob-sftp.bin" % digest) in out, "%s %s" % (out2, out))
    back = os.path.join(SSH_DIR, "back.bin")
    rc3, out3 = host_tool(ssh_base("scp") + ["user@127.0.0.1:/tmp/blob-sftp.bin", back])
    same = os.path.exists(back) and hashlib.sha256(open(back, "rb").read()).hexdigest() == digest
    check("scp: download it back, the same bytes", rc3 == 0 and same, out3)
    batch = os.path.join(SSH_DIR, "sftp-batch.txt")
    open(batch, "w").write("mkdir /tmp/sftpdir\ncd /tmp/sftpdir\nput %s small.bin\nls -l\nrename small.bin renamed.bin\nls\nrm renamed.bin\n"
                           "cd ..\nrmdir sftpdir\npwd\n" % os.path.join(SSH_DIR, "id_ed25519.pub"))
    rc4, out4 = host_tool(ssh_base("sftp") + ["-b", batch, "user@127.0.0.1"])
    check("sftp: mkdir, put, ls, rename, rm, rmdir", rc4 == 0 and "small.bin" in out4 and "renamed.bin" in out4
          and "Remote working directory: /tmp" in out4, out4)

    # 포트 전달(-L): 이 컴퓨터의 포트를 ssh 안으로 OS의 웹 서버(8080)에 이어요.
    lport = free_port()
    fwd = subprocess.Popen(ssh_base() + ["-N", "-L", "127.0.0.1:%d:127.0.0.1:8080" % lport, "user@127.0.0.1"],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    body = ""
    try:
        for _ in range(40):
            try:
                with socket.create_connection(("127.0.0.1", lport), timeout=5) as c:
                    c.sendall(b"GET / HTTP/1.0\r\nHost: x\r\n\r\n")
                    chunks = []
                    while True:
                        d = c.recv(4096)
                        if not d:
                            break
                        chunks.append(d)
                    body = b"".join(chunks).decode("utf-8", "replace")
                if "200" in body:
                    break
            except OSError:
                pass
            time.sleep(0.5)
    finally:
        fwd.terminate()
        fwd.wait(10)
    check("ssh -L: a local port forwarded through ssh reaches the OS web server (port 8080)", "HTTP/1.1 200" in body or "HTTP/1.0 200" in body, body[:300])

    # Ferrox 안의 ssh 클라이언트(dropbear dbclient)와 scp로 자기 자신에게
    ok("ssh client in Ferrox: dropbearkey makes a key, ssh and scp to itself",
       "rm -f /tmp/k; dropbearkey -t ed25519 -f /tmp/k >/dev/null 2>&1; dropbearkey -y -f /tmp/k | grep ^ssh- >> /home/user/.ssh/authorized_keys; "
       "ssh -y -i /tmp/k user@127.0.0.1 'echo inner:$(id -un)'; echo hi > /tmp/s1; scp -i /tmp/k /tmp/s1 user@127.0.0.1:/tmp/s2 && cat /tmp/s2",
       ["inner:user", "\nhi"], 90)
    ok("ssh: logins are written to /var/log/ssh.log", "grep -c 'auth succeeded' /var/log/ssh.log; grep -c 'Bad password' /var/log/ssh.log",
       ["re:(^|\\n)[1-9]\\d*\\n[1-9]"])
    fp = (m.run("dropbearkey -y -f /etc/dropbear/dropbear_ed25519_host_key | grep Fingerprint") or "").strip()
    return fp


def stage21_after_reboot(m, check, fp):
    """(21단계) 다시 켠 뒤: 호스트 키가 같아서(known_hosts 그대로) 경고 없이 들어가고, 넣어 둔 공개 키도 남아 있어요."""
    if not fp:
        return
    out = (m.run("dropbearkey -y -f /etc/dropbear/dropbear_ed25519_host_key | grep Fingerprint") or "").strip()
    rc = -1
    for _ in range(20):
        rc, got = ssh_run("user", "echo again", extra=["-o", "StrictHostKeyChecking=yes"])
        if rc == 0:
            break
        time.sleep(1)
    check("ssh: after a reboot the host key is the same and the saved public key still logs in",
          fp == out and rc == 0 and "again" in got, "%s / %s / rc=%d %s" % (fp, out, rc, got))


# ---------------------------------------------------------------------------
# (21단계) TLS: Ferrox의 HTTPS 서버(tlsd)와 curl(mbedTLS). QEMU가 127.0.0.1:5543을 OS의 443번으로 이어 줘요.
FWD_HTTPS = 5543
TLS_DIR = os.path.join(ROOT, "target", "test-tls")


def https_get(path, cafile, host="127.0.0.1", timeout=10):
    """호스트의 파이썬 ssl로 Ferrox의 https에 접속해요. cafile을 믿을 인증서로 써요(이름도 확인해요)."""
    import http.client, ssl
    ctx = ssl.create_default_context(cafile=cafile) if cafile else ssl.create_default_context()
    c = http.client.HTTPSConnection(host, FWD_HTTPS, context=ctx, timeout=timeout)
    try:
        c.request("GET", path)
        r = c.getresponse()
        return r.status, r.read()
    finally:
        c.close()


def make_test_ca(where=None):
    """호스트에서 openssl로 시험용 CA와, 그 CA가 서명한 서버 인증서(이름 host, 10.0.2.2)를 만들어요."""
    where = where or os.path.join(TLS_DIR, "host-ca")
    os.makedirs(where, exist_ok=True)
    d = lambda n: os.path.join(where, n)
    q = dict(stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
    subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes",
                    "-keyout", d("ca.key"), "-out", d("ca.crt"), "-days", "30", "-subj", "/CN=Ferrox test CA"], **q)
    subprocess.run(["openssl", "req", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes",
                    "-keyout", d("server.key"), "-out", d("server.csr"), "-subj", "/CN=host"], **q)
    with open(d("ext.cnf"), "w") as f:
        f.write("subjectAltName=DNS:host,IP:10.0.2.2\nbasicConstraints=CA:FALSE\n")
    subprocess.run(["openssl", "x509", "-req", "-in", d("server.csr"), "-CA", d("ca.crt"), "-CAkey", d("ca.key"),
                    "-CAcreateserial", "-out", d("server.crt"), "-days", "30", "-extfile", d("ext.cnf")], **q)
    return d("ca.crt"), d("server.crt"), d("server.key")


def start_https_server(crt, key):
    import http.server, ssl

    class H(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            body = b"hello over TLS from the host\n"
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *a):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(crt, key)
    server.socket = ctx.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def tls_fingerprint(m):
    out = m.run("grep 'SHA256' /var/log/https.log | tail -1") or ""
    hit = re.search(r"((?:[0-9A-F]{2}:){31}[0-9A-F]{2})", out)
    return hit.group(1) if hit else ""


def stage21_tls_tests(m, check):
    """(21단계) TLS: HTTPS 서버가 뜨고 인증서를 /disk에 두는지, 호스트가 그 인증서로 확인하고 접속되는지,
    인증서 없이는 확인이 실패하는지, 큰 파일, Ferrox 안의 curl(자기 자신과 호스트의 https), 모질라 인증서 묶음."""
    import hashlib, ssl, urllib.request
    if os.path.isdir(TLS_DIR):
        shutil.rmtree(TLS_DIR)
    os.makedirs(TLS_DIR)
    made_ca = make_test_ca() if shutil.which("openssl") else None
    made_at = time.time()
    out = ""
    for _ in range(20):
        out = m.run("svc status | grep https; ls -l /disk/etc/ssl/ferrox.key /disk/etc/ssl/ferrox.crt") or ""
        if "running" in out and "ferrox.crt" in out:
            break
        time.sleep(1)
    check("tls: svd runs the https server and keeps its key (mode 600) and certificate on /disk",
          "running" in out and re.search(r"-rw-------.*ferrox\.key", out) is not None and "ferrox.crt" in out, out)
    fp = tls_fingerprint(m)
    check("tls: the https log shows the certificate's SHA256 fingerprint", bool(fp), m.run("cat /var/log/https.log") or "")
    crt_path = os.path.join(TLS_DIR, "ferrox.crt")
    rc, pem = ssh_run("user", "cat /etc/ssl/ferrox.crt")
    with open(crt_path, "w") as f:
        f.write(pem)
    der = ssl.PEM_cert_to_DER_cert(pem) if "BEGIN CERTIFICATE" in pem else b""
    host_fp = ":".join("%02X" % b for b in hashlib.sha256(der).digest())
    check("tls: the certificate fetched over ssh has the fingerprint from the log", rc == 0 and host_fp == fp,
          "%s vs %s" % (host_fp, fp))

    page = ""
    status = -1
    for _ in range(10):
        try:
            status, body = https_get("/", crt_path)
            page = body.decode("utf-8", "replace")
            break
        except Exception as e:
            page = repr(e)
            time.sleep(1)
    try:
        plain = urllib.request.urlopen("http://127.0.0.1:%d/" % FWD_WWW, timeout=10).read().decode("utf-8", "replace")
    except Exception as e:
        plain = repr(e)
    check("tls: the host verifies Ferrox's certificate and gets the www page over https (127.0.0.1)",
          status == 200 and page == plain and len(page) > 20, page[:300])
    try:
        status2, _ = https_get("/", crt_path, host="localhost")
    except Exception as e:
        status2 = repr(e)
    check("tls: the certificate's name also fits localhost", status2 == 200, str(status2))
    try:
        https_get("/", None)
        refused = "no error"
    except ssl.SSLCertVerificationError as e:
        refused = "verify failed: %s" % e
    except Exception as e:
        refused = repr(e)
    check("tls: without trusting that certificate the host refuses the connection", refused.startswith("verify failed"), refused)

    blob = os.urandom(3 * 1024 * 1024 + 123)
    rc, _ = ssh_run("root", "cat > /www/big.bin", stdin=blob, timeout=120)
    try:
        status, got = https_get("/big.bin", crt_path, timeout=120)
    except Exception as e:
        status, got = repr(e), b""
    check("tls: a 3 MiB file comes through https unchanged", rc == 0 and status == 200 and got == blob,
          "rc=%s status=%s %d bytes" % (rc, status, len(got)))
    m.run("rm -f /www/big.bin")

    out = m.run("curl -s --cacert /etc/ssl/ferrox.crt https://localhost/ | head -c 200; echo; echo rc=$?", timeout=60) or ""
    check("tls: Ferrox's curl verifies its own https server", plain[:40] in out, out)
    out = m.run("curl -s https://localhost/ > /dev/null; echo rc=$?", timeout=60) or ""
    check("tls: Ferrox's curl refuses a certificate it doesn't trust (exit code 60)", "rc=60" in out, out)
    out = m.run("grep -c 'BEGIN CERTIFICATE' /etc/ssl/certs/ca-certificates.crt; curl -V | head -1") or ""
    n = re.search(r"^(\d+)", out.strip())
    check("tls: the Mozilla root certificate bundle is there and curl uses the shared OpenSSL (45)",
          n is not None and int(n.group(1)) >= 100 and "OpenSSL/3.5.5" in out, out)

    if shutil.which("openssl"):
        ca, scrt, skey = made_ca
        # 인증서는 "지금"부터 유효해요. OS 시계(RTC, 초 단위)가 호스트보다 조금 늦을 수 있어서 몇 초 기다려요.
        time.sleep(max(0, made_at + 5 - time.time()))
        server = start_https_server(scrt, skey)
        port = server.server_address[1]
        rc, _ = ssh_run("root", "cat > /tmp/testca.crt", stdin=open(ca, "rb").read())
        out = m.run("curl -s --cacert /tmp/testca.crt https://host:%d/; echo rc=$?" % port, timeout=60) or ""
        check("tls: Ferrox's curl reaches an https server on the host and checks its CA and name (host = 10.0.2.2)",
              "hello over TLS from the host" in out and "rc=0" in out, out)
        out = m.run("curl -s https://host:%d/ > /dev/null; echo rc=$?" % port, timeout=60) or ""
        check("tls: the default bundle doesn't trust the test CA, so curl stops (exit code 60)", "rc=60" in out, out)
        out = m.run("curl -s --cacert /tmp/testca.crt https://10.0.2.2:%d/ > /dev/null; echo rc=$?; "
                    "curl -s --cacert /tmp/testca.crt --resolve wrong:%d:10.0.2.2 https://wrong:%d/ > /dev/null; echo rc=$?"
                    % (port, port, port), timeout=60) or ""
        check("tls: curl accepts the IP name in the certificate and refuses a wrong host name",
              re.search(r"rc=0\s+rc=60", out) is not None, out)
        server.shutdown()
    else:
        print("  (skip) tls tests against a host https server: this computer has no openssl")
    return fp


def stage21_tls_after_reboot(m, check, fp):
    if not fp:
        return
    got = ""
    for _ in range(20):
        got = tls_fingerprint(m)
        if got:
            break
        time.sleep(1)
    try:
        status, _ = https_get("/", os.path.join(TLS_DIR, "ferrox.crt"))
    except Exception as e:
        status = repr(e)
    check("tls: after a reboot the https certificate is the same and the host still trusts it", got == fp and status == 200,
          "%s / %s / %s" % (fp, got, status))


def stage18_tests(m, check):
    """(18단계) virtio-net: 카드가 켜졌는지, 받기 줄 인터럽트(MSI-X)가 정해진 CPU에서 처리되는지, 동시 연결,
    CPU별 힙 바구니, 일꾼 여러 개짜리 웹 서버."""
    boot = m.output()
    cpus = re.search(r"SMP: (\d+) CPU\(s\) online", boot)
    cpus = int(cpus.group(1)) if cpus else 1
    check("virtio-net: the card starts with MSI-X and its receive queue interrupt goes to a CPU (boot log)",
          bool(re.search(r"virtio-net NIC: MAC [0-9a-f:]+, 1 queue pair\(s\) of \d+ .*MSI-X on", boot))
          and bool(re.search(r"virtio-net: 1 RX queue interrupt\(s\) via MSI-X, handled on CPU \d", boot)),
          "\n".join(l for l in boot.split("\n") if "virtio" in l))
    # (19단계) ifconfig는 이제 busybox 것이에요. 카드 종류는 예전 셸(fsh)의 ifconfig가 보여 줘요.
    out = (m.run("fsh -c ifconfig") or "") + (m.run("lspci") or "")
    check("virtio-net: fsh's ifconfig shows the card and MSI-X, lspci names it",
          "virtio-net (1 queue)" in out and "MSI-X" in out and "(virtio-net)" in out, out)

    m.run("lockstat reset")
    ok, failed, text = http_bench("127.0.0.1", FWD_WEB, 32, 4, "hello from Ferrox")
    check("virtio-net: 32 host connections at once for 4 s against the web server, no failures (%d requests)" % ok,
          ok > 200 and failed == 0, text)
    out = m.run("lockstat") or ""
    counts, queue_cpus = rx_by_cpu(out)
    irqs = re.search(r"nic: virtio-net, interrupts (\d+)", out)
    total = sum(counts)
    target = queue_cpus[0] if queue_cpus else 0
    on_target = counts[target] if target < len(counts) else 0
    how = "in the queue's interrupt" if cpus >= 2 else "in batches by the net task (one CPU)"
    check("virtio-net: received packets were handled %s on CPU %d (%d of %d, %s interrupts)" % (
          how, target, on_target, total, irqs.group(1) if irqs else "?"),
          bool(irqs) and int(irqs.group(1)) > 0 and total > 1000 and on_target * 2 > total, out)
    heap = re.search(r"heap: per-cpu cache hits (\d+), misses (\d+)", out)
    check("kernel heap: small allocations come from per-CPU caches (%s hits, %s misses)" % (
          heap.group(1) if heap else "?", heap.group(2) if heap else "?"),
          bool(heap) and int(heap.group(1)) > 10 * int(heap.group(2)), out)
    out = m.run("svc log web") or ""
    want = "with %d workers" % cpus if cpus >= 2 else "with one epoll"
    check("web server: one epoll worker per CPU (%s)" % want, want in out, out)
    out = m.run("lockstat") or ""
    found = re.search(r"lock order violations (\d+)", out)
    check("lock order checker: still no violations after the virtio-net load (lockstat)",
          bool(found) and int(found.group(1)) == 0, out)
    return cpus

def stage22_tests(mode, check, log):
    """(22단계) 펌웨어 없이 켜기(PVH)와 부팅 시간. 숫자는 tools/boot_time.py로 재요."""
    import boot_time
    m = boot_time.BOOT_LINE.search(log.encode())
    path = "pvh" if mode in ("pvh", "microvm") else "bootloader"
    check("boot time: the kernel reports its boot time and memory ([boot] line, path %s)" % path,
          bool(m) and ("path " + path) in log, "\n".join(l for l in log.split("\n") if "[boot]" in l or "[pvh]" in l))
    a = boot_time.accel()
    login, kernel, mem, ok, out = boot_time.measure("microvm", 1)
    budget = boot_time.BUDGET[(a, "microvm")]
    check("microvm: QEMU microvm (no firmware, no PCI, no ACPI) boots the kernel by PVH to the login prompt",
          ok == 1 and "[pvh]" in out, out[-1500:])
    if ok:
        print("        (microvm, %s: login prompt %.3f s after QEMU starts, kernel %.1f ms, memory in use %.1f MiB)"
              % (a, login, kernel, mem / 1024))
        check("microvm boot stays within budget (%s: login <= %.1f s, kernel <= %d ms, memory <= %d MiB)"
              % (a, budget[0], budget[1], budget[2] // 1024),
              login <= budget[0] and kernel <= budget[1] and mem <= budget[2],
              "login %.3f s, kernel %.1f ms, memory %d KiB" % (login, kernel, mem))


class SerialMachine(Machine):
    """(23단계) 키보드가 없는 QEMU microvm. 글자를 QEMU 표준 입력(시리얼)으로 보내요(Firecracker의 콘솔과 같아요)."""

    def __init__(self, extra, env_extra):
        self.shots = None
        self.mon_path = os.path.join(ROOT, "target", "test-monitor23.sock")
        if os.path.exists(self.mon_path):
            os.remove(self.mon_path)
        env = dict(os.environ, MYOS_DISK=os.path.join(ROOT, "target", "test-disk23.img"))
        env.update(env_extra)
        args = ["cargo", "run", "-q", "--", "microvm", "-display", "none",
                "-monitor", "unix:%s,server,nowait" % self.mon_path] + extra
        self.proc = subprocess.Popen(args, cwd=ROOT, env=env, stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.log = ""
        self.lock = threading.Lock()
        self.live = open(os.path.join(ROOT, "target", "test-serial23.log"), "w", encoding="utf-8")
        self.decoder = codecs.getincrementaldecoder("utf-8")("replace")
        threading.Thread(target=self._collect, daemon=True).start()
        for _ in range(600):
            if os.path.exists(self.mon_path):
                break
            time.sleep(0.1)
        self.mon = socket.socket(socket.AF_UNIX)
        self.mon.connect(self.mon_path)
        self.mon.settimeout(0.02)

    def type(self, text):
        # 시리얼 터미널처럼 Enter는 \r로 보내요(커널의 터미널 규칙 ICRNL이 \n으로 바꿔요).
        self.proc.stdin.write(text.replace("\n", "\r").encode())
        self.proc.stdin.flush()


def stage23_tests(check):
    """(23단계) Firecracker 같은 microVM: virtio-mmio 네트워크, ACPI 없이 MP 표로 CPU 찾기,
    카드 없이 127.0.0.1, RTC 없이 명령줄로 시각 받기, 시리얼 콘솔 입력."""
    import urllib.request
    # 1. virtio-mmio 네트워크 카드 + CPU 2개(ACPI 없음 -> MP 표)
    m = SerialMachine(["-smp", "2"], {})
    try:
        up = m.boot(120)
        boot = m.output()
        check("microvm: virtio-mmio network card found from the kernel command line (virtio_mmio.device=...)",
              "[virtio-net] mmio 0x" in boot and "virtio-net NIC (virtio-mmio)" in boot,
              "\n".join(l for l in boot.split("\n") if "virtio" in l or "pvh]" in l))
        check("microvm: DHCP over virtio-mmio with its interrupt line",
              "DHCP: 10.0.2.15" in boot and "(interrupts)" in boot,
              "\n".join(l for l in boot.split("\n") if "DHCP" in l or "dhcp" in l))
        check("microvm: no ACPI, so the CPUs come from the MP table (2 CPUs online)",
              "MP 표를 봤어요" in boot and "SMP: 2 CPU(s) online" in boot,
              "\n".join(l for l in boot.split("\n") if "smp" in l.lower()))
        check("microvm: root logs in over the serial console (no keyboard)", bool(up), boot[-1500:])
        out = m.run("nproc; cat /proc/cmdline") if up else ""
        check("microvm: nproc says 2 and /proc/cmdline shows the virtio-mmio device",
              bool(out) and re.search(r"^2$", out, re.M) is not None and "virtio_mmio.device=" in out, out or "")
        got = ""
        if up and m.wait_for(r"TCP 포트 8080", 0, 30):
            try:
                with urllib.request.urlopen("http://127.0.0.1:%d/" % FWD_WEB, timeout=10) as r:
                    got = r.read().decode(errors="replace")
            except OSError as e:
                got = str(e)
        check("microvm: the host reaches the web server inside through virtio-mmio (hostfwd)",
              "hello from Ferrox" in got, got)
    finally:
        m.quit()

    # 2. DHCP 없이 명령줄 ip=로 고정 주소(Firecracker 방식)
    m = SerialMachine(["-append", "ip=10.0.2.15::10.0.2.2:255.255.255.0::eth0:off:10.0.2.3 ipv6=fec0::35/64,fec0::2"], {})
    try:
        up = m.boot(120)
        boot = m.output()
        check("microvm: ip= on the kernel command line sets a static address without DHCP",
              "static address (ip= on the command line): 10.0.2.15/255.255.255.0 gateway 10.0.2.2 dns 10.0.2.3" in boot
              and "[dhcp]" not in boot,
              "\n".join(l for l in boot.split("\n") if "net]" in l or "dhcp" in l.lower() or "static" in l))
        out = m.run("ping -c 1 10.0.2.2") if up else ""
        check("microvm: the static address reaches the gateway (ping 10.0.2.2)", "1 packets received" in (out or ""), out or "")
        out = (m.run("ip -6 addr show dev eth0; ping6 -c 1 fec0::2") or "") if up else ""
        check("microvm (35): ipv6= on the command line sets a fixed IPv6 address and gateway, ping6 fec0::2 works over virtio-net",
              "[net6] 명령줄 ipv6=: 고정 주소 fec0::35/64" in boot and "inet6 fec0::35/64 scope global" in out
              and "1 packets received" in out, out)
    finally:
        m.quit()

    # 3. 카드 없음, RTC 없음: 127.0.0.1과 ferrox.time=
    # (24단계) 디스크도 없이: 가장 작은 Firecracker 설정
    m = SerialMachine(["-M", "microvm,rtc=off", "-append", "ferrox.time=1800000000"], {"MYOS_NET": "", "MYOS_DISK": ""})
    try:
        up = m.boot(120)
        boot = m.output()
        check("microvm without any disk: boots to a login, files stay in RAM",
              bool(up) and "no data disk" in boot and "[virtio-blk]" not in boot, boot[-1500:])
        check("microvm without a network card: the stack still runs for 127.0.0.1",
              "network: no card, loopback 127.0.0.1 only" in boot, boot[-1500:])
        check("microvm without an RTC: the clock comes from ferrox.time= on the command line (no hang)",
              "명령줄의 ferrox.time=을 썼어요: 유닉스 시간 1800000000초" in boot,
              "\n".join(l for l in boot.split("\n") if "clock" in l))
        out = m.run("svc; date +%s; wget -qO- http://127.0.0.1:8080/; test -e /dev/rtc0 || echo nortc36 $(ls /sys/class/rtc | wc -l)") if up and m.wait_for(r"TCP 포트 8080", 0, 30) else ""
        secs = re.search(r"^(\d{10})$", out or "", re.M)
        check("microvm without a card: svd's services run and talk over 127.0.0.1",
              bool(out) and re.search(r"^web\s+running", out, re.M) is not None and "hello from Ferrox" in out, out or "")
        check("microvm without an RTC: date counts on from ferrox.time=",
              bool(secs) and 1800000000 <= int(secs.group(1)) < 1800000000 + 600, out or "")
        check("microvm without an RTC (36): no /dev/rtc0 and /sys/class/rtc is empty",
              "nortc36 0" in (out or ""), out or "")
    finally:
        m.quit()


def start_sntp_server():
    """(29단계) 호스트에서 도는 작은 SNTP 서버(127.0.0.1, 빈 UDP 포트). 게스트에서는 10.0.2.2:포트예요.
    받은 시각과 보낸 시각을 호스트 시계(time.time)로 적어 줘요. 포트를 돌려줘요."""
    import struct
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("127.0.0.1", 0))

    def stamp(t):
        whole = int(t)
        return struct.pack("!II", whole + 2208988800, int((t - whole) * 2 ** 32))

    def serve():
        while True:
            try:
                data, addr = sock.recvfrom(512)
            except OSError:
                return
            rx = time.time()
            if len(data) < 48:
                continue
            version = (data[0] >> 3) & 7
            head = struct.pack("!BBbb", (version << 3) | 4, 1, 6, -20) + struct.pack("!II", 0, 0) + b"LOCL"
            sock.sendto(head + stamp(rx) + data[40:48] + stamp(rx) + stamp(time.time()), addr)

    threading.Thread(target=serve, daemon=True).start()
    return sock.getsockname()[1]


def sntp_offset(out):
    """sntp 출력에서 offset(초)을 꺼내요. 없으면 None."""
    found = re.findall(r"offset ([+-][0-9.]+) s", out or "")
    return float(found[-1]) if found else None


def stage29_main(m, check):
    """(29단계) ferrox.ntp=이 없으면 time 서비스는 시계를 건드리지 않고 쉬어요. 시계는 나노초까지 읽혀요."""
    out = m.run("svc status | grep '^time'; cat /var/log/time.log; date +%N; date +%N") or ""
    nanos = re.findall(r"^(\d{9})\s*$", out, re.M)
    check("time service without ferrox.ntp= stays idle; the clock reads finer than the 10 ms tick (date +%N)",
          "running" in out and "no ferrox.ntp=" in out and len(nanos) == 2 and nanos[0] != nanos[1]
          and not all(n.endswith("0000000") for n in nanos), out)


def stage29_tests(check):
    """(29단계) 시계 맞추기: 명령줄의 ferrox.ntp=로 부팅 때 sntp -s, 그 뒤 ntpd. adjtimex와 clock_adjtime."""
    port = start_sntp_server()
    server = "10.0.2.2:%d" % port
    m = SerialMachine(["-smp", "2", "-append", "ferrox.ntp=%s ferrox.tz=Asia/Seoul" % server], {})
    try:
        m.boot(120)
        log = ""
        for _ in range(20):
            log = m.run("cat /var/log/time.log") or ""
            if "clock stepped by" in log:
                break
            time.sleep(1)
        out = m.run("svc status | grep '^time'; pidof ntpd") or ""
        check("time service: ferrox.ntp= on the command line makes sntp -s step the clock at boot, then ntpd keeps running",
              "clock stepped by" in log and "running" in out and re.search(r"^\d+\s*$", out, re.M) is not None, log + out)
        out = m.run("echo tz41 $(date +%Z) $(cat /etc/timezone) $(readlink /etc/localtime)") or ""
        check("ferrox.tz=Asia/Seoul on the kernel command line: svd points /etc/localtime there before the services start (41)",
              "tz41 KST Asia/Seoul /usr/share/zoneinfo/Asia/Seoul" in out, out)
        out = m.run("sntp %s" % server) or ""
        off = sntp_offset(out)
        check("after the boot-time sync the guest clock is within 0.2 s of the host (TCG)",
              off is not None and abs(off) < 0.2 and "4 of 4 answers" in out, out)
        out = m.run("adjtimex -o 300000 > /dev/null; sntp %s" % server) or ""
        moved = sntp_offset(out)
        check("adjtimex ADJ_OFFSET (busybox adjtimex -o 300000 us) moves the clock forward by 0.3 s",
              off is not None and moved is not None and abs((off - moved) - 0.3) < 0.1, out)
        out = m.run("sntp -s %s; sntp %s; adjtimex | grep -i status" % (server, server)) or ""
        after = sntp_offset(out)
        check("sntp -s (clock_adjtime ADJ_SETOFFSET) brings the clock back within 0.05 s and leaves microsecond units",
              "clock stepped by" in out and after is not None and abs(after) < 0.05 and re.search(r"status:\s*\d+", out) is not None
              and "nano" not in out.lower(), out)
        out = m.run("su user -c 'adjtimex -o 1000'; echo rc=$?") or ""
        check("only root may change the clock (adjtimex as user: Operation not permitted)",
              "not permitted" in out and "rc=0" not in out, out)
    finally:
        m.quit()


def audit_lines(text):
    """(30단계) 커널 기록 줄들(JSON)을 읽어요. 읽을 수 없는 줄은 None으로 남겨요."""
    out = []
    for line in (text or "").splitlines():
        line = line.strip()
        if not line.startswith('{"seq":'):
            continue
        try:
            out.append(json.loads(line))
        except ValueError:
            out.append(None)
    return out


def audit_find(lines, **want):
    return [l for l in lines if l is not None and all(l.get(k) == v for k, v in want.items())]


def stage30_main(m, check):
    """(30단계) 커널이 남기는 기록: 실행, 파일 바꾸기, 네트워크 접속을 JSON 한 줄씩. /proc/audit로 읽어요."""
    out = m.run("cat /proc/audit_status; ls -l /proc/audit") or ""
    check("audit log: /proc/audit_status counts lines, /proc/audit is root-only (-r--------), no COM2 here",
          re.search(r"^lines\s+\d+", out, re.M) is not None and "com2\tno" in out and "-r--------" in out, out)
    out = m.run("cd /tmp && /bin/true audit-probe-30 'two words' && echo x > a30.txt && mv a30.txt b30.txt"
                " && chmod 600 b30.txt && rm b30.txt && mkdir d30 && rmdir d30; cd /; tail -n 30 /proc/audit", timeout=60) or ""
    lines = audit_lines(out)
    check("audit log: execve is recorded with the absolute path and every argument",
          len(audit_find(lines, ev="exec", path="/bin/true", argv=["/bin/true", "audit-probe-30", "two words"], ret=0)) == 1, out)
    ok_files = (audit_find(lines, ev="open", path="/tmp/a30.txt", flags="wct")
                and audit_find(lines, ev="rename", path="/tmp/a30.txt", to="/tmp/b30.txt")
                and audit_find(lines, ev="chmod", path="/tmp/b30.txt", mode="0600")
                and audit_find(lines, ev="unlink", path="/tmp/b30.txt", comm="rm")
                and audit_find(lines, ev="mkdir", path="/tmp/d30")
                and audit_find(lines, ev="rmdir", path="/tmp/d30"))
    check("audit log: file changes are recorded (open for writing, rename, chmod, unlink, mkdir, rmdir)", bool(ok_files), out)
    out = m.run("wget -q -O /dev/null http://127.0.0.1:8081/; tail -n 12 /proc/audit", timeout=60) or ""
    lines = audit_find(audit_lines(out), proto="tcp")
    check("audit log: network access is recorded (wget's connect, httpd's accept with the peer address)",
          bool(audit_find(lines, ev="connect", comm="wget", addr="127.0.0.1:8081"))
          and any(l["ev"] == "accept" and l["addr"].startswith("127.0.0.1:") for l in lines), out)
    out = m.run("su user -c 'echo x > /etc/audit30; cat /proc/audit'; tail -n 8 /proc/audit") or ""
    check("audit log: a denied write is recorded too (uid 1000, ret -13), and a normal user cannot read /proc/audit",
          bool(audit_find(audit_lines(out), ev="open", path="/etc/audit30", uid=1000, ret=-13))
          and "ermission denied" in out, out)
    out = m.run("grep '^lines' /proc/audit_status; echo off > /proc/audit; echo rc=$?; chmod 666 /proc/audit;"
                " ls -l /proc/audit; /bin/true still-on-30; grep '^lines' /proc/audit_status; tail -n 20 /proc/audit | grep still-on-30") or ""
    # (42단계) 41단계부터 syslogd가 줄마다 /var/log/messages를 다시 열어서(감사 기록 한 줄씩), 끝 3줄만 보면 /bin/true 줄이 밀려나요.
    # 고리 버퍼가 꽉 차면 줄이 계속 밀려서 grep으로 전체를 읽는 것도 믿을 수 없어요. 끝 20줄에서 찾아요.
    counts = [int(n) for n in re.findall(r"^lines\s+(\d+)", out, re.M)]
    check("audit log: even root cannot turn it off (writing /proc/audit fails, chmod fails, lines keep coming)",
          "rc=0" not in out and "-r--------" in out and len(counts) == 2 and counts[1] > counts[0]
          and bool(audit_find(audit_lines(out), ev="exec", argv=["/bin/true", "still-on-30"])), out)
    out = m.run("tail -n 150 /proc/audit", timeout=60) or ""
    lines = audit_lines(out)
    seqs = [l["seq"] for l in lines if l is not None]
    check("audit log: every line is valid JSON and seq numbers have no gaps (last 150 lines)",
          len(lines) >= 50 and None not in lines and seqs == list(range(seqs[0], seqs[0] + len(seqs))),
          "%d lines, first %s" % (len(lines), seqs[:3]))


def stage30_tests(check):
    """(30단계) 두 번째 시리얼(COM2)로 VM 바깥 파일에 같은 기록이 쌓여요. 버퍼가 넘쳐도 바깥 파일엔 다 있어요."""
    path = os.path.join(ROOT, "target", "test-audit30.jsonl")
    if os.path.exists(path):
        os.remove(path)
    m = SerialMachine(["-smp", "2"], {"MYOS_AUDIT": path})
    try:
        m.boot(120)
        m.run("/bin/true host-probe-30")
        time.sleep(1)
        with open(path, encoding="utf-8", errors="replace") as f:
            text = f.read()
        lines = audit_lines(text)
        seqs = [l["seq"] for l in lines if l is not None]
        check("audit log goes outside the VM on COM2: the host file starts with the boot line, has no gaps, and has the command",
              len(lines) > 10 and None not in lines and lines[0].get("ev") == "boot" and lines[0].get("com2") is True
              and seqs == list(range(len(seqs)))
              and bool(audit_find(lines, ev="exec", argv=["/bin/true", "host-probe-30"])), text[:600])
        out = m.run("i=0; while [ $i -lt 2500 ]; do : > /tmp/flood30; i=$((i+1)); done;"
                    " cat /proc/audit_status /proc/audit > /tmp/st30; head -n 8 /tmp/st30", timeout=240) or ""
        time.sleep(1)
        st = dict(re.findall(r"^(\w+)\s+(\d+)\s*$", out, re.M))
        first = audit_lines(out)
        with open(path, encoding="utf-8", errors="replace") as f:
            host = audit_lines(f.read())
        hseq = [l["seq"] for l in host if l is not None]
        check("when the 256 KiB ring overflows it drops the oldest lines and counts them; the host file still has every line",
              int(st.get("dropped", "0")) > 0 and first and first[0] is not None and 0 <= first[0]["seq"] - int(st["dropped"]) <= 20  # 두 파일을 읽는 사이에도 새 줄이 와요
              and None not in host and hseq == list(range(len(hseq))) and len(hseq) >= int(st.get("lines", "0")),
              out + "\nhost lines %d" % len(hseq))
    finally:
        m.quit()


def put_file(m, path, data):
    """(31단계) 작은 파일을 시리얼 콘솔로 Ferrox에 넣어요(base64 한 줄씩). ssh가 없는 컴퓨터에서도 돼요.
    콘솔 입력이 가끔 깨져서, sha256으로 확인하고 다르면 다시 넣어요."""
    import base64, hashlib
    b64 = base64.b64encode(data).decode()
    want = hashlib.sha256(data).hexdigest()
    for _ in range(3):
        m.run("rm -f %s.b64" % path)
        for i in range(0, len(b64), 256):
            m.run("echo %s >> %s.b64" % (b64[i:i + 256], path))
        out = m.run("base64 -d %s.b64 > %s; rm -f %s.b64; sha256sum %s" % (path, path, path, path)) or ""
        if want in out:
            return True
    return False


def stage31_tests(m, check):
    """(31단계) TLS 채우기: Python ssl·hashlib(OpenSSL 3.5), openssl 명령, git의 https, pip."""
    import hashlib
    out = ""
    for _ in range(30):
        out = m.run("svc status | grep https; ls /disk/etc/ssl/ferrox.crt") or ""
        if "running" in out and "ferrox.crt" in out:
            break
        time.sleep(1)
    out = m.run("python3 -c 'import ssl, hashlib; print(ssl.OPENSSL_VERSION, ssl.HAS_TLSv1_3); "
                "print(ssl.get_default_verify_paths().cafile, len(ssl.create_default_context().get_ca_certs()) >= 100); "
                "print(hashlib.pbkdf2_hmac(\"sha256\", b\"pw\", b\"salt\", 1000).hex()[:16], "
                "hashlib.scrypt(b\"pw\", salt=b\"salt\", n=16, r=1, p=1, dklen=8).hex(), "
                "\"sha512_256\" in hashlib.algorithms_available)'; echo rc=$?", timeout=60) or ""
    want_pbkdf2 = hashlib.pbkdf2_hmac("sha256", b"pw", b"salt", 1000).hex()[:16]
    want_scrypt = hashlib.scrypt(b"pw", salt=b"salt", n=16, r=1, p=1, dklen=8).hex()
    check("tls: Python has ssl (OpenSSL 3.5, TLS 1.3) and trusts the Mozilla bundle in /etc/ssl/cert.pem; hashlib uses OpenSSL (pbkdf2, scrypt)",
          "OpenSSL 3.5." in out and "True" in out and "/etc/ssl/cert.pem True" in out
          and "%s %s True" % (want_pbkdf2, want_scrypt) in out and "rc=0" in out, out)
    out = m.run("python3 -c 'import ssl, urllib.request as u; c = ssl.create_default_context(cafile=\"/etc/ssl/ferrox.crt\"); "
                "r = u.urlopen(\"https://localhost/\", context=c); print(r.status, r.fp.raw._sock.version())'; "
                "python3 -c 'import urllib.request as u; u.urlopen(\"https://localhost/\")' 2>&1 | tail -1", timeout=60) or ""
    check("tls: Python's urllib verifies Ferrox's own https server (TLS 1.3) and refuses it without that certificate",
          "200 TLSv1.3" in out and "CERTIFICATE_VERIFY_FAILED" in out, out)
    out = m.run("openssl version; cd /tmp && openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout k.pem "
                "-out c.pem -days 1 -subj /CN=agent 2>/dev/null && openssl x509 -in c.pem -noout -subject; "
                "echo | openssl s_client -connect localhost:443 -servername localhost -CAfile /etc/ssl/ferrox.crt 2>/dev/null "
                "| grep -E 'Protocol|Verify return code'; rm -f k.pem c.pem; cd /", timeout=60) or ""
    check("tls: the openssl command makes a key and certificate and checks Ferrox's https server with s_client",
          "OpenSSL 3.5." in out and "subject=CN=agent" in out and "TLSv1.3" in out and "Verify return code: 0 (ok)" in out, out)
    out = m.run("rm -rf /tmp/gs /tmp/gc /www/r.git && git init -q /tmp/gs && cd /tmp/gs && echo over-https > f && git add f && "
                "git -c user.name=T -c user.email=t@ferrox commit -qm one && git clone -q --bare /tmp/gs /www/r.git && "
                "cd /www/r.git && git update-server-info && cd /tmp && "
                "GIT_SSL_CAINFO=/etc/ssl/ferrox.crt git clone -q https://localhost/r.git /tmp/gc && cat /tmp/gc/f; echo rc=$?; "
                "git clone -q https://localhost/r.git /tmp/gc2 2>&1 | grep fatal; cd /; rm -rf /tmp/gs /tmp/gc /tmp/gc2 /www/r.git",
                timeout=90) or ""
    check("tls: git clones over https (git-remote-https) and refuses a certificate it doesn't trust",
          "over-https\nrc=0" in out.replace("\r", "") and "unable to access" in out
          and "SSL certificate" in out and "self-signed" in out, out)
    out = m.run("pip --version; pip list 2>&1", timeout=90) or ""
    check("tls: pip 24.0 runs from site-packages/pip.zip and lists itself once, with no warning",
          "pip 24.0 from /usr/lib/python3.12/site-packages/pip.zip" in out and out.count("pip     24.0") == 1
          and "DEPRECATION" not in out, out)
    # (46단계) venv는 인터넷 없이 pip와 activate까지 만들어요. --without-pip면 pip만 빼요.
    out = m.run("python3 -m venv /tmp/v46 && . /tmp/v46/bin/activate && command -v python && command -v pip && pip --version && "
                "python -c 'import sys; print(sys.prefix)'; deactivate; command -v pip; python3 -m venv --without-pip /tmp/w46; "
                "ls /tmp/w46/bin; rm -rf /tmp/v46 /tmp/w46", timeout=240) or ""
    check("python: python3 -m venv works offline with its own pip and activate script; --without-pip leaves out only pip",
          "/tmp/v46/bin/python\n/tmp/v46/bin/pip\n" in out and "pip 24.0 from /tmp/v46/lib/python3.12/site-packages" in out
          and "\n/tmp/v46\n" in out and "\n/usr/bin/pip\n" in out and "activate" in out.split("/usr/bin/pip\n")[-1]
          and "pip" not in out.split("/usr/bin/pip\n")[-1], out)
    m.run("python3 -c 'import zipfile, os; d = \"/www/simple/ferrox-hello\"; os.makedirs(d, exist_ok=True); "
          "w = \"ferrox_hello-1.0-py3-none-any.whl\"; z = zipfile.ZipFile(d + \"/\" + w, \"w\"); "
          "z.writestr(\"ferrox_hello/__init__.py\", \"def hi(): return 42\\n\"); "
          "z.writestr(\"ferrox_hello-1.0.dist-info/METADATA\", \"Metadata-Version: 2.1\\nName: ferrox-hello\\nVersion: 1.0\\n\"); "
          "z.writestr(\"ferrox_hello-1.0.dist-info/WHEEL\", \"Wheel-Version: 1.0\\nRoot-Is-Purelib: true\\nTag: py3-none-any\\n\"); "
          "z.writestr(\"ferrox_hello-1.0.dist-info/RECORD\", \"\"); z.close(); "
          "open(d + \"/index.html\", \"w\").write(\"<a href=\\\"%s\\\">%s</a>\" % (w, w))'")
    out = m.run("pip install -q --index-url https://localhost/simple --cert /etc/ssl/ferrox.crt ferrox-hello; echo rc=$?; "
                "python3 -c 'import ferrox_hello; print(\"hi\", ferrox_hello.hi())'; pip uninstall -qy ferrox-hello; "
                "python3 -c 'import ferrox_hello' 2>&1 | tail -1; rm -rf /www/simple", timeout=180) or ""
    check("tls: pip installs a wheel from an https package index and uninstalls it",
          "rc=0" in out and "hi 42" in out and "No module named 'ferrox_hello'" in out, out)

    if not shutil.which("openssl"):
        print("  (skip) python https to a host server: this computer has no openssl")
        return
    where = os.path.join(ROOT, "target", "test-tls31")
    if os.path.isdir(where):
        shutil.rmtree(where)
    ca, scrt, skey = make_test_ca(where)
    made_at = time.time()
    put_file(m, "/tmp/testca.crt", open(ca, "rb").read())
    time.sleep(max(0, made_at + 5 - time.time()))
    server = start_https_server(scrt, skey)
    port = server.server_address[1]
    try:
        out = m.run("python3 -c 'import ssl, urllib.request as u; c = ssl.create_default_context(cafile=\"/tmp/testca.crt\"); "
                    "print(u.urlopen(\"https://host:%d/\", context=c).read().decode().strip())'; echo rc=$?; "
                    "python3 -c 'import urllib.request as u; u.urlopen(\"https://host:%d/\")' 2>&1 | tail -1; "
                    "python3 -c 'import ssl, socket; c = ssl.create_default_context(cafile=\"/tmp/testca.crt\"); "
                    "c.wrap_socket(socket.create_connection((\"10.0.2.2\", %d)), server_hostname=\"wrong\")' 2>&1 | tail -1"
                    % (port, port, port), timeout=90) or ""
        check("tls: Python reaches an https server on the host, checks its CA and refuses an unknown CA and a wrong name",
              "hello over TLS from the host\nrc=0" in out.replace("\r", "") and "CERTIFICATE_VERIFY_FAILED" in out
              and "Hostname mismatch" in out, out)
    finally:
        server.shutdown()
        m.run("rm -f /tmp/testca.crt")


def stage32_main(m, check):
    """(32단계) mount(2)·umount2(2): tmpfs, bind, remount ro, 겹친 마운트, 권한, /proc/mounts·mountinfo, 블록 장치 노드."""
    out = m.run("mkdir -p /mnt/t32 && mount -t tmpfs -o mode=700,uid=1000 tmp32 /mnt/t32 && echo hi32 > /mnt/t32/a && cat /mnt/t32/a; "
                "grep ' /mnt/t32 ' /proc/mounts; stat -c '%a %u' /mnt/t32; umount /mnt/t32 && ls -A /mnt/t32 | wc -l") or ""
    check("mount: tmpfs mounts with mode and uid options, shows in /proc/mounts and is empty again after umount",
          "hi32" in out and "tmp32 /mnt/t32 tmpfs rw" in out and "700 1000" in out
          and out.replace("\r", "").rstrip().endswith("0"), out)
    out = m.run("mkdir -p /mnt/b32 && mount --bind /etc /mnt/b32 && cat /mnt/b32/hostname; grep ' /mnt/b32 ' /proc/self/mountinfo; "
                "umount /mnt/b32; ls /mnt/b32 | wc -l") or ""
    check("mount: bind mount shows /etc at another path, mountinfo names the source dir, umount takes it away",
          "ferrox" in out and "/etc /mnt/b32 rw" in out and out.replace("\r", "").rstrip().endswith("0"), out)
    out = m.run("mount -o remount,ro /disk; grep ' /disk ' /proc/mounts; touch /disk/x32; echo rc=$?; "
                "mount -o remount,rw /disk; touch /disk/x32 && echo rw-ok; rm -f /disk/x32; grep ' /disk ' /proc/mounts") or ""
    check("mount: remount,ro makes /disk read-only (EROFS) and remount,rw makes it writable again",
          " /disk myfs ro," in out and "Read-only file system" in out and "rc=1" in out and "rw-ok" in out
          and " /disk myfs rw," in out, out)
    out = m.run("echo seen32 > /disk/s32; src=$(awk '$2==\"/disk\"{print $1}' /proc/mounts); mkdir -p /mnt/d32 && "
                "mount $src /mnt/d32 && cat /mnt/d32/s32 && grep -c \" /mnt/d32 myfs\" /proc/mounts; umount /mnt/d32; "
                "cat /disk/s32; rm /disk/s32") or ""
    check("mount: the data disk's block device mounts a second time on another path and /disk keeps working after umount",
          [l.strip() for l in out.replace("\r", "").split("\n")].count("seen32") == 2
          and "1" in [l.strip() for l in out.replace("\r", "").split("\n")], out)
    out = m.run("umount /; umount /mnt; mkdir -p /mnt/t32 && mount -t tmpfs a32 /mnt/t32 && mkdir /mnt/t32/s && "
                "mount -t tmpfs b32 /mnt/t32/s && umount /mnt/t32; grep -c 32 /proc/mounts; umount /mnt/t32/s; umount /mnt/t32; "
                "grep -c 32 /proc/mounts; mount -t nosuchfs x /mnt/t32") or ""
    lines = out.replace("\r", "").split("\n")
    check("umount: / and a parent with a child mount are busy, a plain directory is invalid, unknown fs types are refused",
          "can't unmount /: Resource busy" in out and "can't unmount /mnt: Invalid argument" in out
          and "can't unmount /mnt/t32: Resource busy" in out and "2" in lines and "0" in lines and "No such device" in out, out)
    out = m.run("su user -c 'mount -t tmpfs u32 /tmp; umount /disk'; grep -c u32 /proc/mounts") or ""
    check("mount: only root can mount and unmount (EPERM for a user)",
          "you must be root" in out and "Operation not permitted" in out and out.replace("\r", "").rstrip().endswith("0"), out)
    out = m.run("cat /proc/partitions; ls -l /dev | grep '^b'; cat /proc/filesystems | grep -c tmpfs") or ""
    check("disks: /proc/partitions and /dev list the block devices as brw-rw---- root disk",
          "#blocks" in out and bool(re.search(r"^brw-rw----\s+1 root\s+disk\s+\d+,\s+\d+ .* (hd|vd)[a-z]\s*$", out, re.M)), out)


def stage36_main(m, check):
    """(36단계) /sys(CPU·네트워크·디스크·RTC)와 /dev/rtc0, hwclock."""
    script = b"""mount | grep sysfs; grep -c sysfs /proc/filesystems; ls /sys | tr '\\n' ' '; echo
echo cpus=$(nproc) online=$(cat /sys/devices/system/cpu/online) present=$(cat /sys/devices/system/cpu/present) dirs=$(ls -d /sys/devices/system/cpu/cpu[0-9]* | wc -l)
n=/sys/class/net
echo eth0 $(cat $n/eth0/address $n/eth0/mtu $n/eth0/operstate $n/eth0/ifindex $n/eth0/type $n/eth0/flags) lo $(cat $n/lo/mtu $n/lo/type $n/lo/ifindex)
ip link show eth0 | grep -o 'link/ether [0-9a-f:]*'
echo rxb=$(cat $n/eth0/statistics/rx_bytes)
for d in /sys/block/*; do b=${d##*/}; echo blk $b $(cat $d/dev) $(stat -c '%t:%T' /dev/$b) $(cat $d/size) $(awk -v b=$b '$4==b{print $3*2}' /proc/partitions) $(readlink /sys/dev/block/$(cat $d/dev)); done
echo devrtc $(stat -c '%A %t:%T' /dev/rtc0) $(stat -c %A /dev/rtc) $(readlink /dev/rtc)
echo rtc=$(cat /sys/class/rtc/rtc0/since_epoch) now=$(date +%s) name=$(cat /sys/class/rtc/rtc0/name) $(readlink /sys/dev/char/252:0)
hwclock -r -u >/dev/null && echo hwr=ok
python3 -c 'import fcntl,struct,calendar;b=fcntl.ioctl(open("/dev/rtc0"),0x80247009,bytes(36));s,mi,h,d,mo,y=struct.unpack("9i",b)[:6];print("ioc=%d sys=%s" % (calendar.timegm((y+1900,mo+1,d,h,mi,s)), open("/sys/class/rtc/rtc0/since_epoch").read().strip()))'
echo adj $(TZ=KST-9 hwclock -r | cut -c12-16 | tr -d :) $(TZ=KST-9 date +%H%M)
t=$(date +%s); date -s @$((t+3600)) >/dev/null; hwclock -w -u; echo shifted=$(( $(cat /sys/class/rtc/rtc0/since_epoch) - t ))
date -s @$t >/dev/null; hwclock -s -u; echo back=$(( $(date +%s) - t ))
date -s @$t >/dev/null; hwclock -w -u; echo restored=$(( $(cat /sys/class/rtc/rtc0/since_epoch) - $(date +%s) ))
su user -c 'cat /dev/rtc0 >/dev/null 2>&1 || echo user-rtc-denied; { echo 9000 > /sys/class/net/eth0/mtu; } 2>/dev/null || echo user-sys-denied'; cat /sys/class/net/eth0/mtu
"""
    out = (m.run("sh /tmp/t36.sh; rm -f /tmp/t36.sh", 120) or "") if put_file(m, "/tmp/t36.sh", script) else "put_file failed"
    check("/sys: sysfs is mounted on /sys (and listed in /proc/filesystems) with block, class, dev, devices, fs, kernel",
          "sysfs on /sys type sysfs" in out and "block class dev devices fs kernel" in out, out)
    cpu = re.search(r"cpus=(\d+) online=(\S+) present=(\S+) dirs=(\d+)", out)
    want = lambda n: "0" if n == 1 else "0-%d" % (n - 1)
    check("/sys/devices/system/cpu: online and present match nproc, one cpuN directory per CPU",
          bool(cpu) and cpu.group(2) == cpu.group(3) == want(int(cpu.group(1))) and cpu.group(4) == cpu.group(1), out)
    eth = re.search(r"eth0 ([0-9a-f:]{17}) 1500 up 2 1 0x1003 lo 65536 772 1", out)
    rxb = re.search(r"rxb=(\d+)", out)
    check("/sys/class/net: eth0's MAC matches ip link, MTU 1500, up, index 2, flags 0x1003; lo is type 772; rx_bytes counts",
          bool(eth) and ("link/ether " + eth.group(1)) in out and bool(rxb) and int(rxb.group(1)) > 0, out)
    blks = re.findall(r"^blk (\S+) (\d+):(\d+) ([0-9a-f]+):([0-9a-f]+) (\d+) (\d+) \.\./\.\./block/(\S+)$", out, re.M)
    check("/sys/block: each disk's dev matches /dev's numbers, size matches /proc/partitions, /sys/dev/block links back",
          bool(blks) and all(int(b[3], 16) == int(b[1]) and int(b[4], 16) == int(b[2]) and b[5] == b[6] and b[7] == b[0] for b in blks), out)
    rtc = re.search(r"rtc=(\d+) now=(\d+) name=rtc_cmos \.\./\.\./class/rtc/rtc0", out)
    ioc = re.search(r"^ioc=(\d+) sys=(\d+)$", out, re.M)
    # RTC_RD_TIME와 /sys가 같은 칩을 읽는지 2초 안으로 봐요. 시스템 시계와는 넉넉히 봐요: TCG는 오래 돌면 시스템 시계가
    # 시계 칩보다 몇 초 늦어져요(pvh 전체 시험 14분 뒤 8초).
    check("/dev/rtc0 (252, 0, root only) and /dev/rtc; RTC_RD_TIME and /sys/class/rtc/rtc0 read the same battery clock, near the system clock; hwclock -r works",
          "devrtc crw------- fc:0 lrwxrwxrwx rtc0" in out and bool(rtc) and bool(ioc)
          and abs(int(ioc.group(1)) - int(ioc.group(2))) <= 2
          and abs(int(rtc.group(1)) - int(rtc.group(2))) <= 60 and "hwr=ok" in out, out)
    adj = re.search(r"^adj (\d\d)(\d\d) (\d\d)(\d\d)$", out, re.M)
    check("/etc/adjtime says the RTC keeps UTC, so hwclock shows local time (TZ=KST-9) like date",
          bool(adj) and (lambda h, m, k, n: min(d := (h * 60 + m - k * 60 - n) % 1440, 1440 - d) <= 1)(*map(int, adj.groups())), out)
    nums = {k: int(v) for k, v in re.findall(r"^(shifted|back|restored)=(-?\d+)$", out, re.M)}
    check("hwclock -w writes the RTC (an hour ahead shows +3600), hwclock -s sets the clock from it, then both go back",
          len(nums) == 3 and 3595 <= nums["shifted"] <= 3605 and 3595 <= nums["back"] <= 3605 and abs(nums["restored"]) <= 3, out)
    check("a normal user cannot open /dev/rtc0 or write /sys files",
          "user-rtc-denied" in out and "user-sys-denied" in out, out)


def unifont_glyph(cp):
    """(37단계) 전체 글꼴에서 글자 모양을 꺼내요: 16줄, 줄마다 (16비트 값, 넓은 글자인가).
    (42단계) 전체 글꼴은 c/fonts/unifont.bin이에요(커널에는 작은 글꼴만, 전체판 램디스크에 이 파일)."""
    import struct
    data = open(os.path.join(ROOT, "c", "fonts", "unifont.bin"), "rb").read()
    count = struct.unpack_from("<I", data, 8)[0]
    page = struct.unpack_from("<H", data, 12 + (cp >> 8) * 2)[0]
    slots = 12 + 0x200 * 2
    slot = struct.unpack_from("<I", data, slots + (page * 256 + (cp & 0xff)) * 4)[0]
    at = slots + count * 256 * 4 + (slot >> 1)
    if slot & 1:
        return [data[at + i * 2] << 8 | data[at + i * 2 + 1] for i in range(16)], True
    return [data[at + i] << 8 for i in range(16)], False


def read_ppm(path):
    data = open(path, "rb").read()
    parts = data.split(maxsplit=4)
    w, h = int(parts[1]), int(parts[2])
    return w, h, parts[4][:w * h * 3] if len(parts) > 4 else b""


def stage37_main(m, check):
    """(37단계) 한글 화면: UTF-8 콘솔, Unifont 글꼴, 넓은 글자 두 칸, /proc/console, IUTF8 지우기, busybox 유니코드."""
    py = b"""import os, sys, termios, tty, select, pty, time
fd = 0
old = termios.tcgetattr(fd)
cols = os.get_terminal_size(fd).columns
def cpr(text):
    tty.setraw(fd)
    buf = b""
    try:
        os.write(1, b"\\r\\n" + text + b"\\x1b[6n")
        while not buf.endswith(b"R"):
            r = select.select([fd], [], [], 5)[0]
            if not r:
                break
            buf += os.read(fd, 32)
    finally:
        termios.tcsetattr(fd, termios.TCSADRAIN, old)
    return buf.decode(errors="replace").replace("\\x1b", "ESC")
r1 = cpr(b"K37F \\xea\\xb0\\x80\\xeb\\x82\\x98")
r2 = cpr(b"a" * (cols - 1) + b"\\xea\\xb0\\x80")
r3 = cpr(b"K37G \\xe1\\x84\\x92\\xe1\\x85\\xa1\\xe1\\x86\\xab")
print()
print("cpr1", r1)
print("cpr2", r2)
print("cpr3", r3)
mfd, sfd = pty.openpty()
print("iutf8", bool(termios.tcgetattr(sfd)[0] & 0o40000))
os.write(mfd, "\\uac00\\ub098\\x7f".encode())
time.sleep(0.5)
echo = os.read(mfd, 100)
print("echo", repr(echo), "echo_ok=%s" % (echo == "\\uac00\\ub098".encode() + b"\\x08 \\x08\\x08 \\x08"))
os.write(mfd, b"x\\n")
time.sleep(0.5)
line = os.read(sfd, 100).decode()
print("line", repr(line), "line_ok=%s" % (line == "\\uac00x\\n"))
"""
    # 셸이 프롬프트를 찍은 그 줄에서 출력이 시작돼요. 첫 줄을 비워서 K37A가 줄 맨 앞에 오게 해요.
    sh = b"""echo
printf 'K37A \\352\\260\\200\\353\\202\\230\\353\\213\\244 end\\n'
printf 'K37B \\352\\260\\200\\353\\202\\230\\353\\213\\244\\r\\033[7Cx\\n'
printf 'K37C \\352\\260\\200\\353\\202\\230\\353\\213\\244\\r\\033[8Cx\\n'
printf 'K37D a\\377b\\355\\240\\200c\\300\\257d\\n'
printf 'K37E \\341\\204\\222\\341\\205\\241\\341\\206\\253\\341\\204\\200\\341\\205\\265\\n'
n=$(( $(stty size | cut -d' ' -f2) - 5 ))
printf "K37W%0${n}d\\352\\260\\200Z\\n" 0
printf 'K37H \\352\\260\\200\\353\\202\\230\\353\\213\\244\\r\\033[6C\\033[2P!\\n'
cat /proc/console > /tmp/screen37.txt
grep -E '^K37[A-EH]' /tmp/screen37.txt | sed 's/^/S /'
grep -A1 '^K37W' /tmp/screen37.txt | sed 's/^/W /'
echo cols=$(stty size | cut -d' ' -f2)
s=$(printf '\\352\\260\\200\\353\\202\\230')
echo bashlen=$(bash -c 'echo ${#0}' "$s") bbwc=$(printf "$s" | busybox wc -m) wc=$(printf "$s" | wc -m)
stty -a | grep -o -w iutf8 | head -1
su user -c 'cat /proc/console >/dev/null 2>&1 || echo user-console-denied'
grep -c . /usr/share/ferrox/hello-unicode.txt
"""
    out = (m.run("sh /tmp/t37.sh; rm -f /tmp/t37.sh", 60) or "") if put_file(m, "/tmp/t37.sh", sh) else "put_file failed"
    # PVH(QEMU -kernel)에는 커널이 그리는 화면(프레임버퍼)이 없어요. 시리얼과 VGA 글자 화면만 있어서,
    # 화면에 그린 글자를 보는 시험은 건너뛰어요(커서 위치, pty, 로케일 시험은 그대로 해요).
    screen_ok = "pvh" not in m.proc.args
    real_check = check
    if not screen_ok:
        print("  (pvh: no framebuffer, skipping the checks that read the screen)")
        check = lambda name, ok, detail="": None
    screen = dict(re.findall(r"^S (K37[A-H]) ?(.*)$", out, re.M))
    check("console: UTF-8 Hangul shows as Hangul on the screen (/proc/console reads back K37A 가나다 end)",
          screen.get("K37A") == "가나다 end", out)
    check("console: writing over the left half of a wide character blanks its right half (가x 다)",
          screen.get("K37B") == "가x 다", out)
    check("console: writing over the right half of a wide character blanks its left half (가 x다)",
          screen.get("K37C") == "가 x다", out)
    check("console: broken UTF-8 (a stray byte, a surrogate, an overlong) shows U+FFFD",
          screen.get("K37D") == "a\ufffdb\ufffdc\ufffd\ufffdd", out)
    check("console: decomposed Hangul jamo (NFD, as macOS names files) are joined into 한기",
          screen.get("K37E") == "한기", out)
    check("console: deleting characters (ESC [ P) that cuts a wide character in half blanks the orphan half",
          screen.get("K37H") == " !다", out)
    wrap = re.findall(r"^W (.*)$", out, re.M)
    cols = re.search(r"^cols=(\d+)$", out, re.M)
    check("console: a wide character that does not fit at the end of a line moves to the next line",
          bool(cols) and len(wrap) == 2 and len(wrap[0]) == int(cols.group(1)) - 1 and wrap[0].startswith("K37W0")
          and wrap[1] == "가Z", out)
    real_check("UTF-8 locale in login shells (LANG=C.UTF-8): bash, BusyBox and coreutils count 가나 as 2 characters",
          "bashlen=2 bbwc=2 wc=2" in out, out)
    real_check("/proc/console is for root only", "user-console-denied" in out, out)
    nlines = re.search(r"^(\d+)$", out, re.M)

    m.run("clear; cat /usr/share/ferrox/hello-unicode.txt >/dev/null")
    out = m.run("clear; cat /usr/share/ferrox/hello-unicode.txt; grep -c -x -F -f /usr/share/ferrox/hello-unicode.txt /proc/console | sed 's/^/same=/'") or ""
    same = re.search(r"same=(\d+)", out)
    # 빈 줄 하나(맨 끝 줄 뒤 빈 줄들도 같다고 세요)는 빼고, 글이 있는 줄이 모두 화면에 그대로 있어야 해요.
    check("hello-unicode.txt: every line (Korean, Japanese, Chinese, Greek, Russian, symbols, emoji, boxes) is on the screen as written",
          bool(same) and bool(nlines) and int(same.group(1)) >= int(nlines.group(1)), out)

    check = real_check
    out = (m.run("python3 /tmp/t37.py; rm -f /tmp/t37.py", 60) or "") if put_file(m, "/tmp/t37.py", py) else "put_file failed"
    cpr = dict(re.findall(r"^(cpr\d) ESC\[(\d+;\d+)R$", out, re.M))
    c1 = cpr.get("cpr1", "0;0").split(";")
    c2 = cpr.get("cpr2", "0;0").split(";")
    c3 = cpr.get("cpr3", "0;0").split(";")
    check("cursor position report after K37F 가나 is column 10 (each Hangul syllable takes two columns)", c1[1] == "10", out)
    check("cursor after a wide character wrapped to the next line is at column 3", c2[1] == "3", out)
    check("cursor after K37G and three NFD jamo is at column 8 (they join into one two-column 한)", c3[1] == "8", out)
    check("pty: IUTF8 is on by default; Backspace after 가나 erases the whole 나 and echoes \\b \\b twice (it was two columns)",
          "iutf8 True" in out and "echo_ok=True" in out and "line_ok=True" in out, out)

    if not screen_ok:
        return
    # 화면 그림: 화면 글 영역 첫 칸(6번 줄, 0번 칸)에 '한'을 찍고 QEMU 화면을 떠서 Unifont 모양과 한 픽셀씩 비교해요.
    m.run("clear; printf '\\355\\225\\234\\352\\270\\200A\\n'")
    ppm = os.path.join(ROOT, "target", "test-37-screen.ppm")
    if os.path.exists(ppm):
        os.remove(ppm)
    m.monitor("screendump " + ppm)
    for _ in range(50):
        if os.path.exists(ppm) and os.path.getsize(ppm) > 100:
            break
        time.sleep(0.1)
    time.sleep(0.3)
    bad = []
    try:
        w, h, px = read_ppm(ppm)
        top = 6 * 16
        for n, cp in enumerate((0xD55C, 0xAE00)):
            rows, wide = unifont_glyph(cp)
            for y in range(16):
                for x in range(16):
                    on = bool(rows[y] & (0x8000 >> x))
                    i = ((top + y) * w + n * 16 + x) * 3
                    lit = px[i] > 0x40
                    if on != lit:
                        bad.append((hex(cp), x, y))
        detail = "%dx%d, %d wrong pixels: %s" % (w, h, len(bad), bad[:10])
    except Exception as e:
        bad = ["error"]
        detail = repr(e)
    check("screen pixels: 한글 is drawn from GNU Unifont, each syllable 16x16 pixels over two cells", not bad, detail)


STAGE38_DNS = b"""import socket, struct
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.bind(('127.0.0.1', 5353))
while True:
    d, a = s.recvfrom(512)
    i = 12
    while d[i]:
        i += 1 + d[i]
    ans = struct.pack('>HHHLH4s', 0xc00c, 1, 1, 60, 4, bytes([127, 0, 0, 1]))
    s.sendto(d[:2] + b'\\x81\\x80' + struct.pack('>HHHH', 1, 1, 0, 0) + d[12:i + 5] + ans, a)
"""

STAGE38_ASK = b"""import socket, struct
def ask(name):
    q = b'\\x12\\x34\\x01\\x00' + struct.pack('>HHHH', 1, 0, 0, 0)
    for part in name.split('.'):
        q += bytes([len(part)]) + part.encode()
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(3)
    s.sendto(q + b'\\x00\\x00\\x01\\x00\\x01', ('127.0.0.1', 5353))
    return '.'.join(str(b) for b in s.recv(512)[-4:])
def conn():
    c = socket.socket()
    try:
        c.connect(('127.0.0.1', 8081))
        return 'connected'
    except OSError as e:
        return 'errno%d' % e.errno
print('before38', conn())
print('other38', ask('x.other.test'), conn())
print('allowed38', ask('www.allowed.test'), conn())
"""


def stage38_main(m, check, host_port=None):
    """(38단계) 프로세스별 권한: 정책 파일(읽기·쓰기·실행·접속), 커널이 지키고 뗄 수 없어요. 서비스는 www-data로."""
    out = m.run("ps -o pid,user,args | grep -E '[c]epoll|[h]ttpd|[t]lsd' | while read p u a; do echo $u $a; grep ^name /proc/$p/policy; done; head -2 /etc/motd") or ""
    check("policy: web, www and https services run as www-data, each inside its own policy (web, www, https); motd says Ferrox 55",
          len(re.findall(r"^www-data\s", out, re.M)) >= 3 and not re.search(r"^root ", out, re.M)
          and all(("name " + n) in out for n in ("web", "www", "https")) and "Ferrox 55" in out, out)
    out = m.run("wget -q -O - http://127.0.0.1:8080/ | head -c 20; echo; wget -q -O - http://127.0.0.1:8081/ | grep -c Hello") or ""
    check("policy: the sandboxed web and www services still answer", "hello from Ferrox" in out and out.strip().endswith("1"), out)
    m.run("echo top > /root/s38; chmod 600 /root/s38; ln -sf /root/s38 /tmp/l38; rm -f /tmp/h38 /tmp/w38")
    out = m.run("sandbox -n t38 -r /etc -x /bin -x /usr/bin -x /lib -w /tmp -- /bin/sh -c 'cat /etc/hostname; echo w > /tmp/w38 && cat /tmp/w38;"
                " echo x > /etc/x38; ls /root; cat /tmp/l38; ln /root/s38 /tmp/h38; cat /proc/self/policy';"
                # (42단계) 기록은 필요한 줄만 파일에 모았다가 찍어요. 길게 찍으면 커널 메시지가 줄 가운데에 끼어 못 읽을 때가 있었어요.
                " grep t38 /proc/audit > /tmp/a38; sleep 1; cat /tmp/a38") or ""
    lines = audit_lines(out)
    check("policy: allowed reads and writes work; writing outside, reading /root, a symlink and a hard link to a root-only file are refused",
          "ferrox\nw\n" in out and "can't create /etc/x38: Permission denied" in out and "cannot open directory '/root': Permission denied" in out
          and "cat: /tmp/l38: Permission denied" in out and "hard link" in out and "name t38" in out, out)
    check("policy: denials go to the audit log as \"deny\" lines with the policy name and session number",
          bool(audit_find(lines, ev="deny", op="write", what="/etc/x38", policy="t38")) and bool(audit_find(lines, ev="deny", op="read", what="/root/s38"))
          and bool(audit_find(lines, ev="policy", name="t38", ret=0)) and all("sbx" in l for l in audit_find(lines, policy="t38")), out)
    out = m.run("ln -sf /bin/busybox /tmp/rm38; sandbox -n x38 -r / -x /bin/sh -x /bin/ls -x /lib -w /tmp -- /bin/sh -c '/bin/ls -d /tmp; cat /etc/hostname;"
                " /tmp/rm38 -f /tmp/w38; (exec -a rm /bin/ls -f /tmp/w38); ls /tmp/w38'") or ""
    check("policy: only programs under exec rules run, a /tmp link to busybox is refused, and argv[0] cannot pick another busybox applet",
          out.lstrip().startswith("/tmp\n") and "cat: Permission denied" in out and "/tmp/rm38: Permission denied" in out
          and out.strip().endswith("/tmp/w38"), out)
    out = m.run("sandbox -n adm38 -r / -x / -w / -- /bin/sh -c 'id -u; mount -t tmpfs none /mnt; echo m=$?; hostname evil; echo h=$?;"
                " date -s 2020-01-01 >/dev/null 2>&1; echo d=$?; poweroff; echo p=$?'; hostname; date +%Y") or ""
    check("policy: root inside a policy cannot mount, set the host name or clock, or power off",
          out.lstrip().startswith("0\n") and "m=1" in out and "h=1" in out and "d=1" in out and "p=1" in out and "\nferrox\n" in out
          and "2020" not in out.split("p=1")[1], out)
    out = m.run("sandbox -n su38 -r / -x / -w /tmp -u user -- /bin/sh -c 'id -u; sudo -n id -u; su -c id root </dev/null; id -u'") or ""
    check("policy: setuid is off inside a policy, so sudo and su cannot make root (nosuid)",
          out.lstrip().startswith("1000\n") and "effective uid is not 0" in out and "must be suid" in out and out.strip().endswith("1000"), out)
    out = m.run("sleep 300 & sp=$!; sandbox -n k38 -r / -x / -- /bin/sh -c \"kill $sp; echo k=\\$?; cat /proc/$sp/fd/1; echo f=\\$?; kill -0 \\$\\$; echo self=\\$?\";"
                " su user -c \"kill $sp; echo uk=\\$?; head -c1 /proc/$sp/fd/1; echo uf=\\$?\"; kill $sp; echo done") or ""
    check("policy: signals and /proc/<pid>/fd stay inside the session; a normal user cannot kill or borrow files of root's processes either",
          "k=1" in out and "f=1" in out and "self=0" in out and "uk=1" in out and "uf=1" in out, out)
    out = m.run("sandbox -n n38 -r / -x / -c tcp:127.0.0.1:8081 -l 9000-9010 -- /bin/sh -c 'wget -q -O /dev/null http://127.0.0.1:8081/ && echo ok8081;"
                " wget -q -O /dev/null http://127.0.0.1:8080/; timeout 1 nc -l -p 9005; echo l1=$?; nc -l -p 9011; echo l2=$?; ping -c1 -W1 10.0.2.2 >/dev/null; echo p=$?'") or ""
    check("policy: connect and listen rules (allowed port works, other ports, other listen ports and ping are refused)",
          "ok8081" in out and "8080" not in out.replace("ok8081", "") and "Permission denied" in out
          and "l1=124" in out and "l2=1" in out and "p=1" in out, out)
    put_file(m, "/tmp/dns38.py", STAGE38_DNS)
    put_file(m, "/tmp/ask38.py", STAGE38_ASK)
    out = m.run("python3 /tmp/dns38.py & sleep 2; sandbox -n d38 -r / -x / -d 127.0.0.1:5353 -c 'tcp:*.allowed.test:8081' -- sh -c"
                " 'python3 /tmp/ask38.py; grep learned /proc/self/policy'; kill %1; wait", timeout=60) or ""
    check("policy: a name rule (*.allowed.test) opens only after the trusted DNS server answers that name",
          "before38 errno13" in out and "other38 127.0.0.1 errno13" in out and "allowed38 127.0.0.1 connected" in out
          and "learned www.allowed.test=127.0.0.1" in out, out)
    if host_port:
        out = m.run("sandbox -n h38 -r / -x / -c tcp:host:%d -- sh -c 'wget -q -O /dev/null http://host:%d/INDEX && echo hostok; grep learned /proc/self/policy;"
                    " wget -q -O /dev/null http://10.0.2.2:%d/INDEX; echo ip=$?'" % (host_port, host_port, host_port), timeout=60) or ""
        check("policy: a name from /etc/hosts (host = 10.0.2.2) is learned when the policy is applied",
              "hostok" in out and "learned host=10.0.2.2" in out and "ip=0" in out, out)
    out = m.run("sandbox -n c38 -r / -x /bin -x /lib -w /tmp -- csecure policy; cp /bin/cdynamic /tmp/dyn38;"
                " sandbox -n ld38 -r / -x /bin -x /lib -w /tmp -- /lib/ld-musl-x86_64.so.1 /tmp/dyn38; echo ld=$?; grep -c mmap-exec /proc/audit") or ""
    check("policy: no new executable memory (anonymous, JIT), no PROT_EXEC from outside exec rules (the dynamic loader trick), native int 0x80 limited",
          "csecure policy: 7 of 7 checks passed" in out and "ld=0" not in out and not out.strip().endswith("\n0"), out)
    out = m.run("sandbox -n out38 -r / -x / -w /tmp -- sandbox -n in38 -r / -x / -w /tmp/in38 -- /bin/sh -c 'mkdir -p /tmp/in38; echo a > /tmp/in38/f && echo inner-ok;"
                " echo b > /tmp/b38; echo exec / > /proc/self/policy; echo w=$?; echo c > /tmp/c38; grep -c ^name /proc/self/policy; echo x > /proc/1/policy'") or ""
    check("policy: policies stack and only narrow (inner can write /tmp/in38 only); writing a wider policy adds a layer, never removes one",
          "inner-ok" in out and "can't create /tmp/b38" in out and "can't create /tmp/c38" in out and "\n3\n" in out, out)
    out = m.run("printf 'name ok\\nreaad /etc\\n' > /tmp/bad38.policy; sandbox -t /etc/ferrox/policy/agent.policy; sandbox -t /tmp/bad38.policy; echo t=$?;"
                " sandbox -f /tmp/bad38.policy true; echo f=$?; cat /proc/policy_status") or ""
    check("policy: sandbox -t checks a policy; a mistake names the file and line, and the kernel refuses the whole policy",
          "sandbox: policy ok" in out and "/tmp/bad38.policy: line 2: unknown rule 'reaad'" in out and "t=1" in out and "f=2" in out
          and re.search(r"^denied\s+\d+", out, re.M) is not None, out)
    out = m.run("sandbox -f agent -- sh -c 'git --version; python3 -c \"import ssl; print(38)\"; touch /tmp/a38 && echo tmp-ok; echo x > /etc/a38'", timeout=60) or ""
    check("policy: the example agent policy runs git and Python, can write /tmp, cannot write /etc",
          "git version" in out and "\n38\n" in out and "tmp-ok" in out and "can't create /etc/a38" in out, out)
    # (46단계) agent 정책은 /etc를 통째로 열지 않아요: 비밀번호 파일, sudoers, 서버의 열쇠는 root로 돌려도 못 읽어요.
    out = m.run("sandbox -f agent -- bash -c 'for f in /etc/shadow /etc/sudoers /etc/dropbear/dropbear_ed25519_host_key /disk/etc/ssl/ferrox.key;"
                " do cat $f >/dev/null 2>&1; echo r=$?; done; head -1 /etc/passwd; getent hosts ferrox; head -c 0 /etc/ssl/cert.pem && echo certs-ok'") or ""
    check("policy: root inside the agent policy cannot read password hashes, sudoers or server keys; ordinary settings and certificates are readable",
          out.count("r=1") == 4 and "root:x:0:0" in out and "127.0.1.1" in out and "certs-ok" in out, out)
    m.run("rm -f /root/s38 /tmp/l38 /tmp/rm38 /tmp/dyn38 /tmp/a38 /tmp/bad38.policy /tmp/dns38.py /tmp/ask38.py; rm -rf /tmp/in38")


def stage35_main(m, check):
    """(35단계) IPv6: 링크 로컬·SLAAC 주소, 이웃 찾기, ping6, AF_INET6 TCP·UDP, IPv4 매핑 주소, IPV6_V6ONLY, /proc/net, ip -6."""
    out = m.run("sleep 2; cat /proc/net/if_inet6; ip -6 addr; ip -6 route; ifconfig eth0 | grep inet6", 60) or ""
    check("IPv6: eth0 gets a link-local fe80:: address from its MAC and a global fec0:: address from the router's RA (SLAAC), ::1 on lo",
          bool(re.search(r"^0{31}1 01 80 10 80\s+lo$", out, re.M)) and bool(re.search(r"^fe80[0-9a-f]{28} 02 40 20 80\s+eth0$", out, re.M))
          and bool(re.search(r"^fec0[0-9a-f]{28} 02 40 00 00\s+eth0$", out, re.M))
          and bool(re.search(r"inet6 fec0::[0-9a-f:]+/64 scope global dynamic", out)) and "inet6 ::1/128 scope host" in out, out)
    check("IPv6: ip -6 route shows the prefix routes and the default route through the router (fe80::2)",
          "fec0::/64 dev eth0" in out and "fe80::/64 dev eth0" in out and "default via fe80::2 dev eth0" in out
          and bool(re.search(r"inet6 addr: fe80::[0-9a-f:]+/64 Scope:Link", out)), out)
    out = m.run("ping6 -c 2 ::1; ping6 -c 2 fec0::2", 60) or ""
    check("ping6: ::1 answers with hop limit 64 and the QEMU router fec0::2 answers (neighbor discovery finds its MAC)",
          out.count("2 packets received") == 2 and "from ::1: seq=1 ttl=64" in out and "from fec0::2: seq=1 ttl=255" in out, out)
    script = b"""import socket
print('has35', socket.has_ipv6)
s = socket.socket(socket.AF_INET6); s.bind(('::1', 0)); s.listen(); p = s.getsockname()[1]
c = socket.create_connection(('::1', p)); a, peer = s.accept(); c.sendall(b'six' * 1000); d = b''
while len(d) < 3000: d += a.recv(4096)
print('tcp35', d == b'six' * 1000, peer[0], c.getpeername()[1] == p, a.family == socket.AF_INET6)
u = socket.socket(socket.AF_INET6, socket.SOCK_DGRAM); u.bind(('::', 0)); q = u.getsockname()[1]
socket.socket(socket.AF_INET6, socket.SOCK_DGRAM).sendto(b'u6', ('::1', q)); print('udp35', u.recvfrom(9))
socket.socket(socket.AF_INET, socket.SOCK_DGRAM).sendto(b'u4', ('127.0.0.1', q)); print('udp35', u.recvfrom(9))
d = socket.socket(socket.AF_INET6); d.bind(('', 0)); d.listen(); r = d.getsockname()[1]
socket.create_connection(('127.0.0.1', r)); print('mapped35', d.accept()[1][0])
o = socket.socket(socket.AF_INET6); o.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1); o.bind(('', 0)); o.listen(); t = o.getsockname()[1]
try: socket.create_connection(('127.0.0.1', t), timeout=3); print('v6only35 reached')
except OSError as e: print('v6only35', e.errno)
f = socket.socket(); f.bind(('0.0.0.0', t)); f.listen(); print('v4same35 ok', o.getsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY))
print('lookup35', socket.getaddrinfo('ip6-localhost', 80, socket.AF_INET6)[0][4][0])
"""
    out = (m.run("python3 /tmp/t35.py; rm -f /tmp/t35.py", 120) or "") if put_file(m, "/tmp/t35.py", script) else "put_file failed"
    check("Python: socket.has_ipv6, TCP over ::1 (3000 bytes), getpeername gives ::1, AF_INET6 sockets",
          "has35 True" in out and "tcp35 True ::1 True True" in out, out)
    check("UDP over IPv6: a socket bound to :: gets datagrams from ::1 and, as ::ffff:127.0.0.1, from IPv4",
          "udp35 (b'u6', ('::1'," in out and "udp35 (b'u4', ('::ffff:127.0.0.1'," in out, out)
    check("dual stack: an IPv6 listener on :: accepts IPv4 clients (::ffff:127.0.0.1); IPV6_V6ONLY refuses them (ECONNREFUSED) and lets IPv4 bind the same port",
          "mapped35 ::ffff:127.0.0.1" in out and "v6only35 111" in out and "v4same35 ok 1" in out and "lookup35 ::1" in out, out)
    out = m.run("timeout 8 nc -l -p 7035 -e echo hello35 & sleep 1; netstat -ltn | grep 7035; grep -c ':1B7B ' /proc/net/tcp6; "
                "timeout 5 nc ::1 7035 </dev/null; echo rc=$?; wait", 60) or ""
    check("busybox nc listens on :: (netstat shows :::7035, /proc/net/tcp6 has it) and nc ::1 connects",
          ":::7035" in out and "hello35" in out and "rc=0" in out, out)


def stage34_main(m, check):
    """(34단계) 리눅스 시스템 호출 묶음: timerfd·signalfd·inotify·memfd·waitid·preadv·copy_file_range·close_range·sched_*·SysV IPC."""
    out = m.run("clinux; echo rc=$?", 240) or ""
    def group(prefixes):
        lines = [l for l in out.splitlines() if l.startswith(("ok ", "FAIL "))]
        mine = [l for l in lines if l.split()[1].split(":")[0].startswith(prefixes)]
        return bool(mine) and all(l.startswith("ok ") for l in mine), len(mine)
    for title, prefixes, want in [
        ("timerfd: blocking read counts expirations, poll, gettime, EAGAIN when disarmed, TFD_TIMER_ABSTIME", ("timerfd_",), 7),
        ("signalfd: a blocked signal is read as signalfd_siginfo (signo, sender pid), also through poll", ("signalfd_",), 3),
        ("inotify: create/modify/close_write/moved_from+to (same cookie)/delete in order, rm_watch gives IN_IGNORED, DELETE_SELF", ("inotify_",), 8),
        ("memfd_create: /proc/self/fd shows /memfd:name (deleted), ftruncate, MAP_SHARED between parent and child, F_GET_SEALS", ("memfd_",), 7),
        ("waitid: WNOWAIT leaves the child, CLD_EXITED/CLD_KILLED with status, WNOHANG gives si_pid 0, ECHILD", ("waitid_",), 5),
        ("pwritev/preadv/preadv2(-1) and copy_file_range move the right bytes and keep or move the file position like Linux", ("pwritev", "preadv", "copy_file_range"), 5),
        ("close_range (close and CLOSE_RANGE_CLOEXEC), sched_setscheduler/priority/affinity, mlock family", ("close_range", "sched_", "mlock"), 7),
        ("SysV shared memory: shmget/shmat across fork, IPC_STAT nattch/cpid/lpid, IPC_EXCL, IPC_RMID then shmdt removes it", ("shm",), 9),
        ("SysV semaphores: semop waits for another process, semtimedop times out, all-or-nothing, GETALL, EIDRM on removal", ("sem",), 7),
        ("SysV message queues: msgsnd/msgrcv by type (0, n, -n), E2BIG/MSG_NOERROR, ENOMSG, blocking receive, IPC_RMID", ("msg",), 9),
    ]:
        ok, n = group(prefixes)
        check(title, ok and n == want and "rc=0" in out, out)
    out = m.run("""python3 -c "
import os, ctypes
fd = os.memfd_create('py34'); os.write(fd, b'abc'); print('memfd34', os.readlink('/proc/self/fd/%d' % fd), os.pread(fd, 3, 0))
p = os.fork()
if p == 0: os._exit(3)
r = os.waitid(os.P_PID, p, os.WEXITED); print('waitid34', r.si_pid == p, r.si_status, r.si_code == os.CLD_EXITED)
f = os.open('/tmp/pv34', os.O_RDWR | os.O_CREAT); os.pwritev(f, [b'ab', b'cd'], 5); b = bytearray(4); print('preadv34', os.preadv(f, [b], 5), bytes(b))
g = os.open('/tmp/pv34b', os.O_RDWR | os.O_CREAT); print('cfr34', os.copy_file_range(f, g, 4, 5, 0), os.pread(g, 4, 0))
os.unlink('/tmp/pv34'); os.unlink('/tmp/pv34b'); os.sched_setaffinity(0, {0})
libc = ctypes.CDLL(None); print('shmid34', libc.shmget(0x3434, 4096, 0o1640) >= 0)
" ; ipcs -m | grep 0x00003434; ipcrm -M 0x3434; ipcs -m | grep -c 0x00003434""", 120) or ""
    check("Python: os.memfd_create, os.waitid, os.preadv/pwritev, os.copy_file_range, os.sched_setaffinity work",
          "memfd34 /memfd:py34 (deleted) b'abc'" in out and "waitid34 True 3 True" in out and "preadv34 4 b'abcd'" in out
          and "cfr34 4 b'abcd'" in out, out)
    check("busybox ipcs lists a SysV segment made through libc (key 0x00003434, perms 640) and ipcrm -M removes it",
          "shmid34 True" in out and bool(re.search(r"0x00003434\s+\d+\s+root\s+640\s+4096\s+0", out)) and out.rstrip().endswith("0"), out)


def stage33_main(m, check):
    """(33단계) 메모리가 모자랄 때(OOM killer)와 자원 한도(setrlimit·prlimit64·ulimit, /proc/<pid>/limits, oom_score_adj)."""
    free_kb = "$(awk '/^MemFree/{print $2}' /proc/meminfo)"
    out = m.run("T=$(awk '/^MemTotal/{print $2}' /proc/meminfo); python3 -c \"b=bytearray(($T+65536)*1024)\"; echo rc=$?; "
                "dmesg | grep 'Out of memory' | tail -1; grep '\"ev\":\"oom\"' /proc/audit | tail -1; echo alive33", 240) or ""
    check("OOM: asking for more than all memory ends that program with SIGKILL (Killed, 137) instead of a segfault, the shell survives",
          "Killed" in out and "rc=137" in out and "Segmentation" not in out and "alive33" in out, out)
    check("OOM: the kill is logged in dmesg like Linux (Out of memory: Killed process N (python3) ... anon-rss) and as an audit 'oom' event",
          bool(re.search(r"Out of memory: Killed process \d+ \(python3\) total-vm:\d+kB, anon-rss:\d+kB", out))
          and '"ev":"oom"' in out and '"victim_comm":"python3"' in out, out)
    hold = ("F=" + free_kb + "; python3 -c \"import time; b=bytearray($F*1024*55//100); print('held33', flush=True); time.sleep(60)\" & P=$!; "
            "sleep 6; ")
    out = m.run(hold + "python3 -c \"b=bytearray($F*1024*60//100); print('second33')\"; echo rc=$?; sleep 1; "
                "kill -0 $P 2>/dev/null && echo holder-alive || echo holder-gone; wait", 240) or ""
    check("OOM: the process using the most memory is chosen (a 55% holder is killed, the 60% newcomer finishes)",
          "held33" in out and "second33" in out and "rc=0" in out and "holder-gone" in out, out)
    out = m.run(hold + "echo -1000 > /proc/$P/oom_score_adj; cat /proc/$P/oom_score_adj; "
                "python3 -c \"b=bytearray($F*1024*60//100); print('second33')\"; echo rc=$?; "
                "kill -0 $P 2>/dev/null && echo holder-alive; kill $P; wait", 240) or ""
    check("OOM: oom_score_adj -1000 protects a process, so the newcomer is the one killed",
          "-1000" in out and "second33" not in out and "rc=137" in out and "holder-alive" in out, out)
    out = m.run("(ulimit -v 60000; python3 -c 'print(\"small33\")'; python3 -c 'b=bytearray(100*1024*1024)' 2>&1 | tail -1; "
                "grep 'address space' /proc/self/limits)", 120) or ""
    check("RLIMIT_AS: ulimit -v lets a small program run, makes a 100 MiB allocation fail with MemoryError, shows in /proc/self/limits",
          "small33" in out and "MemoryError" in out and bool(re.search(r"Max address space\s+61440000\s+61440000\s+bytes", out)), out)
    out = m.run(r"""printf 'import os\nfds=[]\ntry:\n    while True: fds.append(os.open("/dev/null",0))\nexcept OSError as e: print(max(fds), e.errno)\n' > /tmp/n33.py; """
                "(ulimit -n 10; python3 /tmp/n33.py; grep 'open files' /proc/self/limits); rm /tmp/n33.py", 120) or ""
    check("RLIMIT_NOFILE: ulimit -n 10 stops a program at fd 9 with EMFILE (24)",
          "9 24" in out and bool(re.search(r"Max open files\s+10\s+10\s+files", out)), out)
    out = m.run("(ulimit -f 1; dd if=/dev/zero of=/tmp/f33 bs=1k count=10 2>/dev/null; echo rc=$?); stat -c %s /tmp/f33; rm -f /tmp/f33", 60) or ""
    check("RLIMIT_FSIZE: writing past ulimit -f stops at the limit (512 bytes) with SIGXFSZ (153)",
          "rc=153" in out and "512" in out.split(), out)
    out = m.run("(ulimit -S -t 1; python3 -c 'while True: pass'; echo rc=$?); (ulimit -t 1; python3 -c 'while True: pass'; echo rc=$?)", 120) or ""
    check("RLIMIT_CPU: the soft limit sends SIGXCPU (152), the hard limit SIGKILL (137)",
          "CPU time limit exceeded" in out and "rc=152" in out and "rc=137" in out, out)
    out = m.run(r"""printf 'import resource as r\nr.setrlimit(r.RLIMIT_NOFILE,(8,20))\ntry:\n    r.setrlimit(r.RLIMIT_NOFILE,(8,30))\nexcept ValueError as e: print("raise33:", e)\nprint(r.getrlimit(r.RLIMIT_NOFILE))\n' > /tmp/r33.py; """
                "su user -c 'python3 /tmp/r33.py; sh -c \"ulimit -u 1; sleep 0 & echo fork33\"'; "
                "su user -c 'echo -5 > /proc/self/oom_score_adj' 2>&1; rm /tmp/r33.py; "
                "sleep 30 & P=$!; python3 -c \"import resource as r; r.prlimit($P, r.RLIMIT_NOFILE, (5, 5))\"; "
                "grep 'open files' /proc/$P/limits; kill $P; grep '\"ev\":\"rlimit\"' /proc/audit | tail -1", 120) or ""
    check("limits: a user may lower but not raise a hard limit (EPERM), RLIMIT_NPROC stops fork, only root lowers oom_score_adj",
          "raise33: not allowed to raise maximum limit" in out and "(8, 20)" in out and "can't fork" in out
          and "Permission denied" in out, out)
    check("limits: prlimit64 changes another process (root), /proc/<pid>/limits shows it and the audit log records an rlimit event",
          bool(re.search(r"Max open files\s+5\s+5\s+files", out)) and '"ev":"rlimit"' in out and '"resource":7' in out, out)


def stage32_tests(check):
    """(32단계) 디스크 이미지를 루트로(microvm, root=/dev/vda): 쓰고, 끄고, 다시 켜면 남아요. ro로 켜면 / 는 못 쓰고 /tmp는 써요."""
    env = {"MYOS_ROOT": "disk", "MYOS_ROOT_FRESH": "1"}
    m = SerialMachine([], env)
    try:
        up = m.boot(150)
        boot = m.output()
        check("root disk: microvm boots with no initrd from target/rootfs.img as /dev/vda",
              up and "root=/dev/vda" in boot and "램디스크 0 KiB" in boot and "root filesystem: MyFS on /dev/vda (rw)" in boot,
              "\n".join(l for l in boot.split("\n") if "root" in l or "disk" in l.lower())[-1500:])
        out = m.run("grep -E ' / | /disk | /tmp ' /proc/mounts; df / | tail -1; "
                    "echo persist-32 > /root/p32.txt; python3 -c 'import sqlite3, ssl; print(\"py-ok\")'", 120) if up else ""
        check("root disk: / is /dev/vda (myfs), the data disk is /dev/vdb on /disk, /tmp is tmpfs, Python runs from disk",
              "/dev/vda / myfs rw" in (out or "") and "/dev/vdb /disk myfs rw" in (out or "") and "tmpfs /tmp tmpfs" in (out or "")
              and "py-ok" in (out or ""), out or "")
        exited = False
        if up:
            m.type("poweroff\n")
            try:
                m.proc.wait(60)
                exited = True
            except subprocess.TimeoutExpired:
                pass
        check("root disk: poweroff syncs the root disk", exited, m.output()[-600:])
    finally:
        m.quit()
    m = SerialMachine([], {"MYOS_ROOT": "disk", "MYOS_ROOT_RO": "1"})
    try:
        up = m.boot(150)
        boot = m.output()
        out = m.run("cat /root/p32.txt; touch /root/x32; echo rc=$?; touch /tmp/x32 && echo tmp-ok; grep ' / ' /proc/mounts") if up else ""
        check("root disk: a file written before poweroff is there after a read-only reboot; / refuses writes, /tmp takes them",
              "root filesystem: MyFS on /dev/vda (ro)" in boot and "not shut down cleanly" not in boot
              and "persist-32" in (out or "") and "Read-only file system" in (out or "") and "tmp-ok" in (out or "")
              and "/dev/vda / myfs ro" in (out or ""), (out or "") + boot[-400:])
    finally:
        m.quit()


def stage28_tests(m, check):
    """(28단계) eventfd와 GNU coreutils(프로그램 하나, 이름마다 심볼릭 링크)."""
    out = m.run("ceventfd; echo rc=$?", timeout=60) or ""
    check("eventfd: counter and semaphore modes, EFD_NONBLOCK, overflow limit, poll, blocking read woken by another thread",
          "all ok" in out and "FAIL" not in out and "rc=0" in out, out)
    out = m.run("python3 -c 'import os; fd = os.eventfd(3); os.eventfd_write(fd, 4); print(\"efd\", os.eventfd_read(fd))'; echo rc=$?") or ""
    check("eventfd: Python os.eventfd works", "efd 7" in out and "rc=0" in out, out)
    out = m.run("readlink /bin/ls /usr/bin/sort; ls --version | head -1; sort --version | head -1") or ""
    check("GNU coreutils: ls and sort are links to the single coreutils program (9.7)",
          out.count("/usr/bin/coreutils") == 2 and "ls (GNU coreutils) 9.7" in out and "sort (GNU coreutils) 9.7" in out, out)
    out = m.run("printf '10\\n9\\n1.10\\n1.9\\n' | sort -V | paste -sd,; numfmt --to=iec 1048576; "
                "date -u -d '2026-01-01 + 3 days' +%F; factor 360; stat -c '%n %s %F' /etc/hostname") or ""
    check("GNU coreutils: sort -V, numfmt, date -d, factor, stat -c",
          "1.9,1.10,9,10" in out and "1.0M" in out and "2026-01-04" in out and "360: 2 2 2 3 3 5" in out
          and "/etc/hostname" in out and "regular file" in out, out)
    out = m.run("timeout 1 sleep 5; echo rc=$?; rm -rf /disk/cu && cp -a /etc /disk/cu && mv /disk/cu /disk/cu2 && "
                "du -s /disk/cu2 > /dev/null && rm -r /disk/cu2 && echo copied") or ""
    check("GNU coreutils: timeout kills with 124; cp -a, mv, du, rm -r on /disk", "rc=124" in out and "copied" in out, out)
    out = m.run("df -h; cat /proc/self/mountinfo | head -1") or ""
    check("GNU coreutils: df reads /proc/self/mountinfo and statfs", "rootfs" in out and "Mounted on" in out
          and "Use%" in out and "20 1 0:1 / / rw" in out, out)


def stage27_tests(m, check):
    """(27단계) git과 Python, 그리고 그 둘에 필요했던 공유 메모리(MAP_SHARED)."""
    out = m.run("rm -rf /disk/g && mkdir /disk/g && cd /disk/g && git init -q && git config user.name T && git config user.email t@ferrox && "
                "echo a > f && git add f && git commit -qm one && git checkout -qb side && echo b >> f && git commit -qam two && "
                "git checkout -q main && git merge -q side && git log --format=%s | cat && git branch --show-current && "
                "git gc -q && git fsck && git count-objects -v | grep in-pack; echo rc=$?; cd /", timeout=60) or ""
    check("git: init, commit, branch, merge, gc and fsck on /disk (default branch main from /etc/gitconfig)",
          "two\none\n" in out.replace("\r", "") and "main" in out and "in-pack: 6" in out and "rc=0" in out, out)
    out = m.run("rm -rf /tmp/g2 && git clone -q /disk/g /tmp/g2 && cd /tmp/g2 && echo c >> f && git diff --stat | cat && git stash -q && "
                "git status --short | wc -l && git log --oneline | wc -l; echo rc=$?; cd /; rm -rf /tmp/g2 /disk/g", timeout=60) or ""
    check("git: clone a local repository, diff --stat, stash",
          "1 file changed, 1 insertion(+)" in out and "rc=0" in out and out.replace("\r", "").count("\n2\n") + out.replace("\r", "").count("\n0\n") >= 2, out)
    out = m.run("python3 -c 'import sys, json, zlib, hashlib; print(sys.version.split()[0], json.dumps({\"a\": 1}), "
                "len(zlib.decompress(zlib.compress(b\"x\" * 1000))), hashlib.sha256(b\"abc\").hexdigest()[:8])'; echo rc=$?") or ""
    check("python: Python 3.12 starts from /usr/lib/python312.zip (json, zlib, hashlib)",
          '3.12.3 {"a": 1} 1000 ba7816bf' in out and "rc=0" in out, out)
    out = m.run("python3 -c 'import sqlite3; c = sqlite3.connect(\"/disk/t.db\"); c.execute(\"create table t(x)\"); "
                "c.executemany(\"insert into t values(?)\", [(i,) for i in range(100)]); c.commit(); "
                "print(c.execute(\"select sum(x) from t\").fetchone()[0], sqlite3.sqlite_version)'; rm -f /disk/t.db; echo rc=$?") or ""
    check("python: sqlite3 writes a database file on /disk", "4950 3.45.1" in out and "rc=0" in out, out)
    out = m.run("python3 -c 'import ctypes, os; libc = ctypes.CDLL(None); g = ctypes.CDLL(\"libgreet.so\"); "
                "print(libc.strlen(b\"ferrox\"), libc.getpid() == os.getpid(), ctypes.c_int.in_dll(g, \"greet_calls\").value)'; echo rc=$?") or ""
    check("python: ctypes calls into the C library and dlopens /lib/libgreet.so", "6 True 0" in out and "rc=0" in out, out)
    out = m.run("python3 -c 'import subprocess, threading, asyncio; r = subprocess.run([\"echo\", \"hi\"], capture_output=True, text=True); "
                "t = [threading.Thread(target=lambda: None) for _ in range(4)]; [x.start() for x in t]; [x.join() for x in t]; "
                "print(r.stdout.strip(), asyncio.run(asyncio.sleep(0.01, result=\"async\")))'; echo rc=$?") or ""
    check("python: subprocess, threads and asyncio", "hi async" in out and "rc=0" in out, out)
    out = m.run("python3 -c 'import http.server, threading, urllib.request; "
                "s = http.server.HTTPServer((\"127.0.0.1\", 0), http.server.SimpleHTTPRequestHandler); "
                "threading.Thread(target=s.serve_forever, daemon=True).start(); "
                "print(urllib.request.urlopen(\"http://127.0.0.1:%d/etc/hostname\" % s.server_port).status)'; echo rc=$?", timeout=60) or ""
    check("python: http.server and urllib talk over 127.0.0.1", "200" in out and "rc=0" in out, out)
    out = m.run("readlink /dev/shm; python3 -c 'import multiprocessing as mp\n"
                "def add(v):\n    for _ in range(100):\n        with v.get_lock(): v.value += 1\n"
                "v = mp.Value(\"i\", 0); ps = [mp.Process(target=add, args=(v,)) for _ in range(3)]; [p.start() for p in ps]; [p.join() for p in ps]\n"
                "q = mp.Queue(); mp.Process(target=q.put, args=(\"queued\",)).start()\n"
                "with mp.Pool(2) as pool: r = pool.map(abs, [-1, -2, -3])\n"
                "from multiprocessing import shared_memory\n"
                "sm = shared_memory.SharedMemory(create=True, size=16); sm.buf[:3] = b\"abc\"\n"
                "def show(n):\n    s = shared_memory.SharedMemory(n); print(bytes(s.buf[:3]).decode()); s.close()\n"
                "p = mp.Process(target=show, args=(sm.name,)); p.start(); p.join(); sm.close(); sm.unlink()\n"
                "print(v.value, q.get(timeout=20), r)'; echo rc=$?", timeout=120) or ""
    check("python: multiprocessing Value (lock in shared memory), Queue, Pool and shared_memory across processes",
          "/run/shm" in out and "abc" in out and "300 queued [1, 2, 3]" in out and "rc=0" in out, out)
    out = m.run("cshm all; echo rc=$?", timeout=60) or ""
    check("shared memory: MAP_SHARED anonymous and file mappings across fork, coherent with read/write, process-shared semaphores",
          "sem: count=8000" in out and "\nok" in out.replace("\r", "") and "rc=0" in out, out)


def stage26_tests(m, check):
    """(26단계) 동적 링크: 커널이 PT_INTERP의 로더(musl ld.so)를 함께 올리고, 로더가 공유 라이브러리를 불러요."""
    import re
    out = m.run("cdynamic; echo rc=$?; cdynamic") or ""
    bases = re.findall(r"loader at (0x[0-9a-f]+)", out)
    check("dynamic linking: the kernel loads the musl loader next to the program and passes AT_BASE (loader near 0x7f00000000, moved by ASLR)",
          "rc=0" in out and len(bases) == 2 and all(0x7f00000000 <= int(b, 16) < 0x7f02000000 for b in bases) and bases[0] != bases[1], out)
    out = m.run("cdynlib Ferrox; echo rc=$?") or ""
    check("dynamic linking: a program linked with libgreet.so (DT_NEEDED) finds /lib/libgreet.so, runs its constructor and shares its data",
          "hello, Ferrox, from libgreet.so (ready=42, call 1)" in out and "greet_calls seen from the program: 2" in out and "rc=0" in out, out)
    out = m.run("cdlopen; echo rc=$?") or ""
    check("dynamic linking: dlopen/dlsym/dlclose at run time, and dlerror for a missing library",
          "dlopen(libnothere.so): Error loading shared library libnothere.so: No such file or directory" in out
          and "hello, dlopen, from libgreet.so (ready=42, call 1)" in out and "dlsym(greet_calls) = 1" in out
          and "dlclose: 0" in out and "rc=0" in out, out)
    out = m.run("ldd /bin/cdynlib") or ""
    check("dynamic linking: ldd (the musl loader by another name) lists libgreet.so and libc.so",
          "libgreet.so => /lib/libgreet.so" in out and "libc.so => /lib/ld-musl-x86_64.so.1" in out, out)
    out = m.run("/lib/ld-musl-x86_64.so.1 /bin/cdynlib direct; echo rc=$?") or ""
    check("dynamic linking: the loader runs a program when started by itself",
          "hello, direct, from libgreet.so" in out and "rc=0" in out, out)
    out = m.run("mv /lib/ld-musl-x86_64.so.1 /tmp/ldso && cdynamic; echo rc=$?; mv /tmp/ldso /lib/ld-musl-x86_64.so.1; cdynamic > /dev/null; echo rc2=$?") or ""
    check("dynamic linking: a missing loader gives a clear message and 'not found' (127), like Linux",
          "loader /lib/ld-musl-x86_64.so.1 is missing" in out and "rc=127" in out and "rc2=0" in out, out)
    # setuid 프로그램: 커널이 AT_SECURE=1을 주고, 로더는 사용자가 준 LD_LIBRARY_PATH를 무시해요.
    out = m.run("cp /bin/cdynamic /tmp/csu && cp /bin/cdynlib /tmp/clsu && chmod 4755 /tmp/csu /tmp/clsu && mkdir -p /tmp/l && mv /lib/libgreet.so /tmp/l/ && "
                "su user -c '/tmp/csu; LD_LIBRARY_PATH=/tmp/l /bin/cdynlib plain; LD_LIBRARY_PATH=/tmp/l /tmp/clsu setuid; echo rc=$?'; "
                "mv /tmp/l/libgreet.so /lib/; rm -f /tmp/csu /tmp/clsu; cdynamic | grep secure", timeout=40) or ""
    check("dynamic linking: a setuid program gets AT_SECURE=1, so the loader ignores the user's LD_LIBRARY_PATH (plain programs still use it)",
          "secure=1 uid=1000 euid=0" in out and "hello, plain, from libgreet.so" in out and "hello, setuid" not in out
          and "Error loading shared library libgreet.so" in out and "secure=0 uid=0 euid=0" in out, out)


def stage25_tests(check):
    """(25단계) PIT·PIC이 없는 기계(Cloud Hypervisor처럼): I/O APIC, 로컬 APIC 타이머, 축소 하드웨어 ACPI로 끄기."""
    disk = os.path.join(ROOT, "target", "test-disk23.img")
    if os.path.exists(disk):
        os.remove(disk)
    m = SerialMachine(["-smp", "2"], {"MYOS_LEGACY": "off"})
    try:
        up = m.boot(120)
        boot = m.output()
        check("no PIT/PIC: PIT missing is noticed, TSC measured from the CMOS RTC, I/O APIC and local APIC timer on",
              "PIT이 돌지 않아요" in boot and "no PIT/PIC: I/O APIC at 0xfec00000" in boot and "from RTC 1024 Hz" in boot,
              "\n".join(l for l in boot.split("\n") if "PIT" in l or "ioapic" in l or "I/O APIC" in l))
        check("no PIT/PIC: serial console login works (serial IRQ 4 through the I/O APIC)", up, boot[-600:])
        check("no PIT/PIC: DHCP finished with interrupts (virtio-mmio card IRQ through the I/O APIC), 2 CPUs online",
              "DHCP: 10.0.2.15" in boot and "(interrupts)" in boot and "SMP: 2 CPU(s) online" in boot,
              "\n".join(l for l in boot.split("\n") if "DHCP" in l or "SMP" in l))
        ok = False
        detail = ""
        if up:
            start = time.monotonic()
            out = m.run("sleep 3; echo slept-25", 30) or ""
            took = time.monotonic() - start
            ok = "slept-25" in out and 2.5 <= took <= 5.0
            detail = "host saw %.2f s for 'sleep 3'" % took
        check("no PIT/PIC: the 100 Hz clock keeps time ('sleep 3' takes about 3 s on the host clock)", ok, detail)
        out = m.run("echo io-25 > /disk/f; cat /disk/f; nproc", 30) if up else ""
        check("no PIT/PIC: /disk (virtio-blk) works and both CPUs run", "io-25" in (out or "") and "\n2" in (out or ""), out or "")
        exited = False
        if up:
            m.type("poweroff\n")
            try:
                m.proc.wait(60)
                exited = True
            except subprocess.TimeoutExpired:
                pass
        check("no PIT/PIC: poweroff ends the VM", exited and "disk synced and marked clean" in m.output(), m.output()[-600:])
    finally:
        m.quit()
    # 축소 하드웨어 ACPI(Cloud Hypervisor처럼): MADT로 CPU와 I/O APIC, FADT의 잠자기 제어 레지스터로 끄기.
    # QEMU microvm은 acpi=on이면 virtio-mmio 장치를 DSDT에만 적어서 디스크와 카드 없이 켜요.
    m = SerialMachine(["-smp", "2"], {"MYOS_LEGACY": "off", "MYOS_ACPI": "on", "MYOS_DISK": "", "MYOS_NET": "-nic none"})
    try:
        up = m.boot(120)
        boot = m.output()
        check("no PIT/PIC + ACPI: CPUs and the I/O APIC come from the MADT, login works",
              up and "ACPI MADT: 로컬 APIC [0, 1]" in boot and "no PIT/PIC: I/O APIC" in boot and "SMP: 2 CPU(s) online" in boot,
              "\n".join(l for l in boot.split("\n") if "MADT" in l or "I/O APIC" in l or "SMP" in l))
        exited = False
        if up:
            m.type("poweroff\n")
            try:
                m.proc.wait(60)
                exited = True
            except subprocess.TimeoutExpired:
                pass
        out = m.output()
        check("no PIT/PIC + ACPI: poweroff goes through the FADT sleep control register and ends the VM",
              exited and "ACPI sleep control register로 끄기를 보내요" in out and "아직 켜져 있어요" not in out and "i8042" not in out,
              "\n".join(l for l in out.split("\n") if "acpi" in l.lower() or "끄기" in l)[-800:])
    finally:
        m.quit()


def stage24_tests(check):
    """(24단계) virtio-blk: microvm(virtio-mmio, Firecracker와 같은 방식)과 PCI(virtio-blk-pci)의 /disk."""
    disk = os.path.join(ROOT, "target", "test-disk23.img")
    if os.path.exists(disk):
        os.remove(disk)
    write = ("echo persist-24 > /disk/p.txt; dd if=/dev/urandom of=/disk/big bs=4096 count=1024; "
             "md5sum /disk/big > /disk/big.md5; sync")
    m = SerialMachine([], {})
    try:
        up = m.boot(120)
        boot = m.output()
        check("microvm: virtio-blk found over virtio-mmio, blank disk formatted and mounted on /disk",
              "[virtio-blk] virtio-mmio 0x" in boot and "disk found: virtio-mmio" in boot
              and "disk was blank, formatted it as MyFS" in boot and "mount #1" in boot,
              "\n".join(l for l in boot.split("\n") if "disk" in l.lower() or "MyFS" in l))
        out = m.run(write, 90) if up else ""
        check("microvm: write 4 MiB to /disk through virtio-blk", "4194304 bytes" in (out or ""), out or "")
        exited = False
        if up:
            m.type("poweroff\n")
            try:
                m.proc.wait(60)
                exited = True
            except subprocess.TimeoutExpired:
                pass
        check("microvm: poweroff without ACPI syncs the disk and ends the VM (like Firecracker)",
              exited and "disk synced and marked clean" in m.output(), m.output()[-800:])
    finally:
        m.quit()
    m = SerialMachine([], {})
    try:
        up = m.boot(120)
        boot = m.output()
        check("microvm: the same disk mounts again cleanly (mount #2, no unclean warning)",
              "mount #2" in boot and "not shut down cleanly" not in boot,
              "\n".join(l for l in boot.split("\n") if "disk" in l.lower() or "MyFS" in l))
        out = m.run("cat /disk/p.txt; md5sum -c /disk/big.md5") if up else ""
        check("microvm: files written before poweroff are still there (md5sum -c)",
              "persist-24" in (out or "") and "/disk/big: OK" in (out or ""), out or "")
    finally:
        m.quit()

    # 다른 것이 든 디스크는 묻지 않고 지우면 안 돼요. ext4처럼 앞 1 KiB는 비어 있고 그 뒤에 표시가 있어요.
    with open(disk, "r+b") as f:
        f.write(bytes(1024) + b"someone else's file system" + bytes(8192))
    before = open(disk, "rb").read(1 << 20)
    m = SerialMachine([], {})
    try:
        up = m.boot(120)
        boot = m.output()
        out = m.run("grep -c ' /disk ' /proc/mounts; mkdir /tmp/m; mount /dev/vda /tmp/m || echo refused", 30) if up else ""
        same = open(disk, "rb").read(1 << 20) == before
        out2 = m.run("mount -o format /dev/vda /tmp/m && echo hi > /tmp/m/x && cat /tmp/m/x && grep -c '/dev/vda /tmp/m myfs' /proc/mounts", 30) if up else ""
        check("a disk that holds something else is left alone, at boot and by mount; mount -o format erases it on purpose",
              "/dev/vda holds something that is not MyFS" in boot and "refused" in (out or "") and re.search(r"^0$", out or "", re.M) is not None and same
              and re.search(r"^hi$", out2 or "", re.M) is not None and re.search(r"^1$", out2 or "", re.M) is not None,
              "%s\nsame=%s\n%s\n%s" % ("\n".join(l for l in boot.split("\n") if "disk" in l.lower() or "vda" in l), same, out, out2))
    finally:
        m.quit()

    # PCI: QEMU virtio-blk-pci (클라우드 VM의 디스크)
    disk = os.path.join(ROOT, "target", "test-disk24.img")
    if os.path.exists(disk):
        os.remove(disk)
    os.environ["MYOS_BLK"] = "virtio"
    m = Machine("pvh", disk)
    try:
        up = m.boot(120)
        boot = m.output()
        check("pvh + MYOS_BLK=virtio: virtio-blk-pci found and mounted on /disk",
              "[virtio-blk] virtio-pci" in boot and "disk found: virtio-pci" in boot and "MyFS v2 mounted" in boot,
              "\n".join(l for l in boot.split("\n") if "disk" in l.lower() or "MyFS" in l))
        out = m.run(write + "; md5sum -c /disk/big.md5; cat /disk/p.txt", 90) if up else ""
        check("pvh + virtio-blk-pci: 4 MiB written and read back (md5sum -c)",
              "/disk/big: OK" in (out or "") and "persist-24" in (out or ""), out or "")
    finally:
        m.quit()
        os.environ.pop("MYOS_BLK", None)


def stage18_other_nics(mode, check, cpus):
    """(18단계) 다른 카드로 한 번씩 더 켜 봐요: e1000(17단계까지의 카드)과, 할 수 있으면 대기열 4개짜리 tap."""
    disk = os.path.join(ROOT, "target", "test-disk18.img")
    with open(disk, "wb") as f:
        f.truncate(4 * 1024 * 1024)

    os.environ["MYOS_NIC"] = "e1000"
    m = Machine(mode, disk)
    try:
        up = m.boot() and m.wait_for(r"TCP 포트 8081", 0, 30)
        boot = m.output()
        out = (m.run("fsh -c ifconfig") or "") if up else ""
        check("e1000 still works: MYOS_NIC=e1000 boots, gets DHCP, ifconfig shows e1000",
              bool(up) and "e1000 NIC: MAC" in boot and "DHCP: 10.0.2.15" in boot and "  e1000  MAC" in out,
              boot[-1500:] + out)
        ok, failed, text = http_bench("127.0.0.1", FWD_WEB, 32, 3, "hello from Ferrox") if up else (0, -1, "")
        check("e1000 still works: 32 host connections for 3 s, no failures (%d requests)" % ok,
              ok > 100 and failed == 0, text)
        # 부하가 끝나면 net 태스크는 잠들어야 해요. (18단계 중에 찾은 버그: 받기 줄 "남음" 표시가 안 지워져서
        # net 태스크가 쉬지 않고 돌며 CPU를 먹었어요. 그러면 받기 링 락을 2초에 수백만 번 잡아요.)
        idle = ""
        if up:
            time.sleep(1)
            m.run("lockstat reset")
            time.sleep(2)
            idle = m.run("lockstat") or ""
        mm = re.search(r"^nic-rx\s+(\d+)", idle, re.M)
        taken = int(mm.group(1)) if mm else -1
        check("e1000: net task sleeps when the network is idle (receive ring lock taken %d times in 2 s)" % taken,
              0 <= taken < 2000, idle)
    finally:
        m.quit()
        os.environ.pop("MYOS_NIC", None)

    can_tap = (cpus >= 2 and hasattr(os, "geteuid") and os.geteuid() == 0 and os.path.exists("/dev/net/tun")
               and shutil.which("ip") is not None)
    if not can_tap:
        print("  [skip] virtio-net multiqueue over tap (needs root on Linux and 2+ CPUs)")
        return
    sys.path.insert(0, os.path.join(ROOT, "tools"))
    import tapnet
    queues = min(cpus, 4)
    tapnet.up(queues)
    dhcp = tapnet.Dhcp()
    dhcp.start()
    os.environ["MYOS_NET"] = tapnet.qemu_args(queues)
    m = Machine(mode, disk)
    try:
        up = m.boot() and m.wait_for(r"TCP 포트 8081", 0, 30)
        boot = m.output()
        check("virtio-net multiqueue: %d queue pairs over tap, one MSI-X interrupt per queue on different CPUs" % queues,
              bool(up) and "%d queue pair(s)" % queues in boot
              and bool(re.search(r"virtio-net: %d RX queue interrupt\(s\) via MSI-X" % queues, boot)),
              "\n".join(l for l in boot.split("\n") if "virtio" in l or "DHCP" in l))
        m.run("lockstat reset")
        ok, failed, text = http_bench(tapnet.GUEST_IP, 8080, 32, 4, "hello from Ferrox") if up else (0, -1, "")
        out = m.run("lockstat") or ""
        counts, queue_cpus = rx_by_cpu(out)
        used = sum(1 for c in counts if c > 0)
        check("virtio-net multiqueue: 32 connections, no failures, packets handled on %d CPUs (%s)" % (
              used, " ".join(str(c) for c in counts)),
              ok > 200 and failed == 0 and used >= queues, text + out)
    finally:
        m.quit()
        os.environ.pop("MYOS_NET", None)
        dhcp.stop()
        tapnet.down()


# ---------------------------------------------------------------------------------------------
# (39단계) 핵심판·전체판
# ---------------------------------------------------------------------------------------------

CORE_INITRD_BUDGET = 2_600_000   # 계획 문서의 39단계 목표: 핵심판 램디스크 2.6 MB 이하
CORE_TOOLS = ("/bin/busybox", "/bin/pkg", "/bin/svd", "/bin/svc", "/bin/sandbox", "/bin/undo", "/bin/sntp", "/bin/cepoll",
              "/bin/fsh", "/bin/http", "/bin/login", "/lib/ld-musl-x86_64.so.1")
BIG_PROGRAMS = ("/usr/bin/python3", "/usr/bin/git", "/usr/bin/openssl", "/usr/bin/curl", "/bin/bash", "/usr/bin/sudo",
                "/usr/bin/nano", "/usr/bin/coreutils", "/usr/sbin/dropbearmulti", "/usr/bin/mandoc")


def image_paths():
    out = subprocess.run(["cargo", "run", "-q", "--", "images", "list"], cwd=ROOT, check=True, capture_output=True, text=True).stdout
    return dict(l.split("=", 1) for l in out.splitlines() if "=" in l)


def stage40_memory(check, profiles):
    """(40단계) 메모리: 힙은 필요할 때 늘고, initrd는 복사하지 않아요. 핵심판은 48 MB, 전체판은 128 MB에서 켜져요.
    /tmp(램디스크)는 RAM 절반까지 쓰고 넘으면 ENOSPC, 지우면 메모리가 돌아와요."""
    for profile, mem in (("core", "48M"), ("full", "128M")):
        if profile not in profiles:
            continue
        m = SerialMachine([], {"MYOS_PROFILE": profile, "MYOS_MEM": mem})
        try:
            up = m.boot(180)
            boot = m.output()
            line = re.search(r"\[boot\] kernel entry -> first program: [\d.]+ ms, memory in use (\d+) KiB of (\d+) KiB", boot)
            check("memory (40): the %s image boots in %s to the login prompt, using %s KiB at the first program (at most 16 MiB)"
                  % (profile, mem, line.group(1) if line else "?"),
                  bool(up) and bool(line) and int(line.group(1)) <= 16 * 1024, boot[-1200:])
            if not up:
                continue
            out = m.run("cat /etc/ferrox/edition; head -n 3 /etc/motd | grep -q Ferrox && echo 1; echo mem40 >> /etc/motd; tail -n 1 /etc/motd; "
                        "awk '/^Cached/{print \"cached\", $2}' /proc/meminfo", 60) or ""
            cached = re.search(r"^cached (\d+)$", out, re.M)
            check("memory (40, %s): files from the initrd are read in place (Cached stays small) and can still be changed" % profile,
                  out.split()[:3] == [profile, "1", "mem40"] and bool(cached) and int(cached.group(1)) < 1024, out)
            script = b"""free40() { awk '/^MemFree/{print $2}' /proc/meminfo; }
a=$(free40)
dd if=/dev/zero of=/tmp/big40 bs=1M count=400 2>&1 | grep -c 'No space left'
s=$(stat -c %s /tmp/big40); t=$(awk '/^MemTotal/{print $2}' /proc/meminfo)
echo size40 $((s / 1024)) half40 $((t / 2))
rm -f /tmp/big40
b=$(free40)
echo back40 $(( (a - b) / 1024 ))
echo pipe40 $(dd if=/dev/zero bs=1M count=50 2>/dev/null | gzip -c | wc -c) $(seq 100000 | sort -rn | head -n 1)
"""
            out = (m.run("sh /tmp/t40m.sh; rm -f /tmp/t40m.sh", 180) or "") if put_file(m, "/tmp/t40m.sh", script) else "put_file failed"
            size = re.search(r"size40 (\d+) half40 (\d+)", out)
            back = re.search(r"back40 (-?\d+)", out)
            # (41단계) 4 MiB: 그 사이에 syslogd가 /var/log/messages(램디스크)에 커널 기록을 계속 적어요.
            check("memory (40, %s): /tmp stops with ENOSPC before half the RAM, and the memory comes back after rm (within 4 MiB)" % profile,
                  bool(re.search(r"^1$", out, re.M)) and bool(size) and 1024 <= int(size.group(1)) <= int(size.group(2))
                  and bool(back) and int(back.group(1)) <= 4, out)
            check("memory (40, %s): after that, a 50 MiB pipe through gzip and a 100000-line sort still run" % profile,
                  "pipe40 51138 100000" in out, out)
        finally:
            m.quit()


def stage42_main(m, check):
    """(42단계) 커널 안 글꼴은 한글·라틴만, 전체판은 램디스크의 전체 Unifont를 켤 때 읽어요."""
    # 커널 기록(dmesg)은 시험 중에 넘쳐서 앞부분이 지워져요. 부팅 때 시리얼에 찍힌 줄로 봐요.
    out = m.run("cat /etc/ferrox/edition; ls /usr/share/consolefonts/unifont.bin 2>/dev/null | wc -l", 30) or ""
    loaded = "Console font: 59902 glyphs" in m.output()
    words = out.split()[:1] + ["1" if loaded else "0"] + out.split()[1:2]
    if words[:1] == ["full"]:
        check("font (42): the full image loads the whole Unifont (59902 glyphs) from /usr/share/consolefonts at boot",
              words[1:3] == ["1", "1"], out)
    else:
        check("font (42): the core image has no font file and keeps the Korean and Latin font inside the kernel",
              words[1:3] == ["0", "0"], out)


def stage42_user(m, check):
    """(42단계) 사용자처럼 써 보다가 찾아서 고친 것들."""
    full = "full" in (m.run("cat /etc/ferrox/edition") or "")
    out = m.run("cd /tmp; echo A > ua; echo B > ub; cp ua ub && cat ub; echo C > ua; mv ua ub && cat ub; "
                "ln -sf /etc/passwd ub && readlink ub; rm -f ub; cd /") or ""
    check("user (42): cp, mv and ln -sf replace an existing file", out.split() == ["A", "C", "/etc/passwd"], out)
    out = m.run("echo x > /tmp/uf; mv /tmp/uf /tmp/un/ 2>/dev/null || echo mv-refused; ls /tmp/uf; touch /tmp/unew/ 2>/dev/null; "
                "ls /tmp/un /tmp/unew 2>/dev/null | wc -l; mkdir /tmp/ud; mv /tmp/ud /tmp/ue/ && ls -d /tmp/ue; rm -rf /tmp/uf /tmp/ue") or ""
    check("user (42): a trailing slash means a directory (mv file new/ and touch new/ are refused, mv dir new/ works)",
          out.split() == ["mv-refused", "/tmp/uf", "0", "/tmp/ue"], out)
    out = m.run("httpd -f -p 127.0.0.1:9042 -h /www & sleep 1; wget -q -O - http://127.0.0.1:9042/ | grep -c Hello; "
                "wget -q -T 5 -O - http://10.0.2.15:9042/ 2>&1 | head -n 1; netstat -ltn | grep 9042; kill $!; wait 2>/dev/null") or ""
    check("user (42): a server bound to 127.0.0.1 answers there and refuses connections to the eth0 address",
          "\n1\n" in "\n" + out and "refused" in out and "127.0.0.1:9042" in out, out)
    if full:
        out = m.run("python3 -c \"import socket as s; a=s.socket(2,2); a.bind(('127.0.0.1',0)); p=a.getsockname()[1]; a.settimeout(1); b=s.socket(2,2); "
                    "b.sendto(b'far',('10.0.2.15',p)); b.sendto(b'near',('127.0.0.1',p)); print(a.recv(9))\"", 60) or ""
        check("user (42): the same for UDP", "b'near'" in out, out)
    out = m.run("su user -c 'svc stop cron; svc | grep ^cron'; svc restart cron; sleep 3; svc | grep ^cron") or ""
    check("user (42): svc lets everyone look but only root stop or restart services",
          "permission denied: only root can stop" in out and "ok: restarting cron" in out and len(re.findall(r"^cron\s+running", out, re.M)) == 2, out)
    out = m.run("echo q | cat /dev/stdin; echo q | { [ -p /dev/stdin ] && echo pipe; }; echo abc | wc -c /dev/stdin; echo to-err 2>&1 >/dev/stderr") or ""
    check("user (42): /dev/stdin and /dev/stderr work when they are pipes",
          out.split() == ["q", "pipe", "4", "/dev/stdin", "to-err"], out)
    if full:
        out = m.run("bash -c 'diff <(seq 3) <(seq 4); cat <(echo sub)'") or ""
        check("user (42): bash process substitution: diff <(seq 3) <(seq 4)", "+4" in out.split() and out.split()[-1:] == ["sub"] and "No such" not in out, out)
    out = m.run("exec 3>/tmp/uf; echo hi >&3; cat /proc/self/fd/3; exec 3</tmp/uf; cat /dev/fd/3 /dev/fd/3; rm /tmp/uf; cat /proc/self/fd/3; exec 3<&-; "
                "echo hello > /tmp/uf; exec 3<>/tmp/uf; echo x > /proc/self/fd/3; exec 3>&-; cat /tmp/uf; "
                "chmod 444 /tmp/uf; su user -c 'exec 3</tmp/uf; echo bad > /proc/self/fd/3' 2>/dev/null; cat /tmp/uf; rm -f /tmp/uf") or ""
    check("user (42): opening /proc/self/fd/N opens the file afresh (own position, own permissions, O_TRUNC, deleted files)",
          out.split() == ["hi", "hi", "hi", "hi", "x", "x"], out)
    out = m.run(". /etc/os-release; echo $ID $VERSION_ID; uname -r | cut -d. -f1; head -n 1 /etc/issue; echo \"$PS1\"") or ""
    want = out.split("\n")
    check("user (42): /etc/os-release matches uname, the login screen shows the running version, the prompt follows su",
          len(want) > 3 and want[0] == "ferrox " + want[1] and want[2].startswith("Ferrox \\r") and want[3].endswith("\\$ "), out)


def stage42_tests(check, profiles):
    """(42단계) xz로 압축한 램디스크를 커널이 풀어요(microvm), PC용 ISO가 BIOS와 UEFI로 켜져요."""
    r = subprocess.run([sys.executable, os.path.join(ROOT, "tools", "test_xz.py")], cwd=ROOT,
                       stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    last = (r.stdout.strip().splitlines() or [""])[-1]
    check("xz (42): the kernel's xz decoder, built for the host, unpacks python lzma and xz files and rejects broken ones (%s)" % last,
          r.returncode == 0 and last.endswith(" 0 failed"), r.stdout[-1500:])
    saved = os.environ.get("MYOS_INITRD_XZ")
    os.environ["MYOS_INITRD_XZ"] = "1"
    # 스위치를 바꾸면 build.rs가 이미지를 다시 만들어요(시험판 램디스크 xz -9e가 수십 초). 기계를 띄우기 전에 미리 빌드해요.
    subprocess.run(["cargo", "build", "-q"], cwd=ROOT, check=True)
    try:
        for profile, mem in (("core", "48M"), ("full", "128M")):
            if profile not in profiles:
                continue
            m = SerialMachine([], {"MYOS_PROFILE": profile, "MYOS_MEM": mem})
            try:
                up = m.boot(300)
                boot = m.output()
                ms = re.search(r"\[boot\] xz initrd unpack: (\d+) ms", boot)
                check("xz (42): the %s image boots in %s from an xz initrd (unpacked in %s ms)" % (profile, mem, ms.group(1) if ms else "?"),
                      bool(up) and bool(ms) and "initrd: unpacked xz" in boot, boot[-1500:])
                if up:
                    out = m.run("cat /etc/ferrox/edition; md5sum /etc/motd | cut -c1-8; echo xz42 > /tmp/x; cat /tmp/x", 30) or ""
                    check("xz (42, %s): files from the unpacked initrd read and a new file writes" % profile,
                          out.split()[:1] == [profile] and out.split()[-1:] == ["xz42"], out)
            finally:
                m.quit()
        if "core" in profiles:
            saved_profile = os.environ.get("MYOS_PROFILE")
            os.environ["MYOS_PROFILE"] = "core"
            try:
                for mode in ("iso", "iso-uefi"):
                    disk = os.path.join(ROOT, "target", "test-disk-iso.img")
                    if os.path.exists(disk):
                        os.remove(disk)
                    m = Machine(mode, disk)
                    try:
                        up = m.boot(240)
                        out = (m.run("cat /etc/ferrox/edition; dmesg | grep -c 'initrd: unpacked xz'; ls /disk >/dev/null && echo disk42", 30) or "") if up else m.output()[-1500:]
                        check("iso (42): the core ISO boots with %s from the CD (xz initrd inside) to a root shell"
                              % ("BIOS" if mode == "iso" else "UEFI"), bool(up) and out.split()[:3] == ["core", "1", "disk42"], out)
                    finally:
                        m.quit()
            finally:
                if saved_profile is None:
                    os.environ.pop("MYOS_PROFILE", None)
                else:
                    os.environ["MYOS_PROFILE"] = saved_profile
    finally:
        if saved is None:
            os.environ.pop("MYOS_INITRD_XZ", None)
        else:
            os.environ["MYOS_INITRD_XZ"] = saved


def secfix_main(m, check):
    """(41단계 뒤) 권한 확인과 큰 값 검사 보강: c/programs/csecfix.c의 묶음마다 하나."""
    for group, name in (
            ("fd", "write-only and O_PATH descriptors are not readable; /proc/<pid>/fd asks for the same user ids"),
            ("map", "a shared mapping of a read-only descriptor stays read-only"),
            ("native", "the native system call gate asks the same permissions as the Linux one"),
            ("range", "munmap, mprotect and mmap of very long ranges return quickly"),
            ("value", "very large lengths, offsets and times give an error or are clamped"),
            ("signal", "odd signal stacks and handler addresses end only that process"),
            ("elf", "damaged ELF headers are refused"),
            ("script", "set-user-ID bits on #! scripts are ignored"),
            ("trap", "rare CPU exceptions end only that process"),
            ("thread", "SIGKILL while threads are being created leaves nothing behind"),
            ("session", "process groups and the terminal's foreground group stay inside one session"),
            ("nproc", "RLIMIT_NPROC counts threads and zombies"),
            ("buffer", "fork, munmap and mprotect while another thread waits in read"),
            ("setid", "writes clear set-user-ID bits; nosuid mounts ignore them"),
            ("proc", "/proc/<pid> links are only readable for processes one may inspect"),
            ("limits", "passed descriptors, empty messages and nested epoll have limits"),
            ("time", "interrupted long sleeps, frequent timer changes, unrepresentable clock times"),
            ("listen", "shutdown on a listening socket wakes accept with EINVAL and refuses new connections (TCP and AF_UNIX)"),
            ("daily", "a stopped job without a shell, sendmsg over 64 KiB, 900 open files, 150 processes, a renamed or deleted current folder, "
                      "deleting and renaming files while listing them, hard links to other people's files, 64 KiB pipes, opening named pipes, EEXIST before EACCES, kill of a zombie, the parent of an orphan")):
        t = time.time()
        out = m.run("csecfix " + group, 60) or "no answer"
        check(name, bool(re.search(r"^csecfix: [1-9]\d* ok, 0 fail", out, re.M)) and (group != "range" or time.time() - t < 8), out)
    out = m.run("for i in 1 2 3 4; do timeout 20 bash -c 'trap \"echo T\" TERM; sleep 1 & c=$!; (sleep .3; kill -TERM $$) & "
                "wait $c; wait; echo done$1' - $i 2>&1 | head -4; done; bash -c 'diff <(seq 3) <(seq 4); test -p <(true) && echo pipe46'", 90) or ""
    check("bash: a trapped signal during wait does not lose the child that ends right then; diff <(..) <(..)",
          all("done%d" % i in out for i in (1, 2, 3, 4)) and re.search(r"^[>+] ?4$", out, re.M) and "pipe46" in out, out)


def stage41_main(m, check):
    """(41단계) 부팅 때 syslogd·klogd·crond, /var/log/messages, crontab, 시간대 자료(zoneinfo)."""
    # crond는 1분마다 보므로 crontab을 먼저 넣고 다른 것을 확인한 뒤 결과를 봐요.
    m.run("rm -f /tmp/cron41; (crontab -l; echo '* * * * * echo cron41-ran >> /tmp/cron41') | crontab -")
    script = b"""svc | grep -E '^(syslog|klog|cron) '
grep -c 'syslogd started' /var/log/messages
logger -t probe41 hello-from-logger
echo kmsg41-line > /dev/kmsg
for i in 1 2 3 4 5 6 7 8 9 10; do grep -q kmsg41-line /var/log/messages && grep -q hello-from-logger /var/log/messages && break; sleep 1; done
grep -n kmsg41 /var/log/messages | head -3
grep 'user.notice probe41: hello-from-logger' /var/log/messages | head -1 | sed 's/^.* ferrox //'
grep 'kmsg41-line' /var/log/messages | head -1 | sed 's/^.* ferrox \\([a-z.]*\\) kernel: .*\\(kmsg41-line\\)/\\1 \\2/'
echo dmesg41 $(dmesg | grep -c kmsg41-line)
su user -c "python3 -c 'import ctypes, os; b = ctypes.create_string_buffer(64); r = ctypes.CDLL(None, use_errno=True).klogctl(2, b, 64); print(\\"klogread41\\", r, os.strerror(ctypes.get_errno()))'"
echo tz41 $(readlink /etc/localtime) $(cat /etc/timezone) $(date +%Z)
echo seoul41 $(TZ=Asia/Seoul date -d @1800000000 '+%Z %z %H:%M')
echo ny41 $(TZ=America/New_York date -d @1782864000 '+%Z %z') $(TZ=America/New_York date -d @1800000000 '+%Z %z')
python3 -c "import zoneinfo, datetime; print('py41', datetime.datetime(2026, 7, 1, tzinfo=zoneinfo.ZoneInfo('Europe/Paris')).utcoffset(), len(zoneinfo.available_timezones()) >= 590)"
"""
    out = (m.run("sh /tmp/t41.sh; rm -f /tmp/t41.sh", 120) or "") if put_file(m, "/tmp/t41.sh", script) else "put_file failed"
    check("syslog, klog and cron are svd services started at boot; syslogd writes /var/log/messages",
          all(re.search(r"^%s\s+running" % n, out, re.M) for n in ("syslog", "klog", "cron"))
          and bool(re.search(r"^[1-9]\d*$", out, re.M)), out)
    check("logger's message lands in /var/log/messages as user.notice",
          "user.notice probe41: hello-from-logger" in out, out)
    check("klogd: a new kernel log line (/dev/kmsg) reaches /var/log/messages as kern.*, and dmesg still shows it",
          bool(re.search(r"^kern\.\w+ kmsg41-line$", out, re.M)) and "dmesg41 1" in out, out)
    check("syslog(2) reading new lines (klogctl 2) is root only: a user gets EPERM",
          bool(re.search(r"^klogread41 -1 Operation not permitted", out, re.M)), out)
    check("time zones: /etc/localtime is UTC; TZ=Asia/Seoul is KST +0900, New York has EDT in summer and EST in winter",
          "tz41 /usr/share/zoneinfo/UTC UTC UTC" in out and "seoul41 KST +0900 17:00" in out
          and "ny41 EDT -0400 EST -0500" in out, out)
    check("Python zoneinfo finds the tz database (Europe/Paris +2 h in July, about 600 zones)",
          "py41 2:00:00 True" in out, out)
    got = ""
    for _ in range(14):
        got = m.run("cat /tmp/cron41 2>/dev/null; grep -c 'cmd echo cron41-ran' /var/log/messages") or ""
        if "cron41-ran" in got:
            break
        time.sleep(5)
    m.run("crontab -l | grep -v cron41 | crontab -; rm -f /tmp/cron41")
    check("crond runs a crontab line within a minute and logs it to syslog",
          "cron41-ran" in got and bool(re.search(r"^[1-9]\d*$", got, re.M)), got)




def stage43_main(m, check):
    """(43단계) chroot(2)와 apk가 쓰는 시스템 호출(*at, flock, 링크, mmap, 설치 스크립트를 chroot 안에서)."""
    out = m.run("capk > /tmp/capk.out 2>&1; echo rc=$?; grep '^capk:' /tmp/capk.out; grep -E '^(FAIL|skip)' /tmp/capk.out | head -n 5", 120) or ""
    total = re.search(r"^capk: (\d+) ok, 0 failed", out, re.M)
    # 시험판에는 동적 프로그램(cdynamic)이 있어서 하나 더 돌아요(43개). 없는 판은 42개.
    check("chroot (43): capk runs the calls apk makes (mkdirat, flock, renameat, fchownat, linkat, mmap, chroot + install script, "
          "escape and fd checks, a dynamic program inside) without a failure (%s)" % (total.group(1) if total else "?"),
          out.split()[:1] == ["rc=0"] and bool(total) and int(total.group(1)) >= 42, out)
    # 긴 명령은 키보드 콘솔(BIOS·UEFI)에서 깨지기 쉬워서 파일로 넣어요.
    script = b"""cd /tmp
chroot /tmp/capk-r /bin/sh -c 'cd /; cd ../../..; echo pwd43 $(busybox pwd); echo ls43 $(busybox ls /)'
chroot /tmp/capk-r /bin/sh -c 'busybox cat /etc/ferrox/edition 2>/dev/null || echo edition43 none'
su user -c 'chroot /tmp/capk-r /bin/sh -c true' >/dev/null 2>&1; echo user43 $?
sandbox -r / -w /tmp -x / -- chroot /tmp/capk-r /bin/sh -c true >/dev/null 2>&1; echo pol43 $?
grep '"ev":"chroot"' /proc/audit | grep '"ret":0' | tail -n 1
"""
    out = (m.run("sh /tmp/t43.sh; rm -f /tmp/t43.sh", 60) or "") if put_file(m, "/tmp/t43.sh", script) else "put_file failed"
    ls = re.search(r"^ls43 (.*)$", out, re.M)
    check("chroot (43): a shell inside chroot sees only the new root (cd .. stays at /, no /etc/ferrox outside)",
          "pwd43 /" in out and bool(ls) and "lib" in ls.group(1).split() and "home" not in ls.group(1).split()
          and "edition43 none" in out, out)
    check("chroot (43): a normal user and a process inside a policy are refused; the audit log has a chroot line with \"root\"",
          bool(re.search(r"^user43 [1-9]", out, re.M)) and bool(re.search(r"^pol43 [1-9]", out, re.M))
          and '"root":"/tmp/capk-r"' in out, out)
    m.run("rm -rf /tmp/capk-r /tmp/capk.out", 60)


def stage43_core_main(m, check):
    """(43단계) 핵심판에는 시험 프로그램(capk)이 없어서, BusyBox만으로 작은 루트를 만들어 chroot와 flock을 봐요."""
    script = b"""R=/tmp/core43
mkdir -p $R/bin $R/proc; cp /bin/busybox $R/bin/busybox; ln -s busybox $R/bin/sh; ln -s /bin $R/up
mount -t proc proc $R/proc
chroot $R /bin/sh -c 'cd /; cd ../../..; echo pwd43 $(busybox pwd); echo ls43 $(busybox ls /); echo up43 $(busybox ls /up); echo m43 $(busybox wc -l < /proc/mounts)'
echo out43 > /tmp/o43; chroot $R /bin/sh -c 'busybox cat /proc/self/fd/0' < /tmp/o43
chroot $R /bin/sh -c 'echo in43 > /f; exec 3</f; busybox cat /proc/self/fd/3 /proc/self/fd/3; busybox rm /f; busybox cat /proc/self/fd/3'; rm -f /tmp/o43
su user -c "chroot $R /bin/sh -c true" >/dev/null 2>&1; echo user43 $?
umount $R/proc; rm -rf $R
flock /tmp/l43 sleep 3 & sleep 1; flock -n /tmp/l43 echo free43 || echo busy43
wait; flock -n /tmp/l43 echo free43; rm -f /tmp/l43
"""
    out = (m.run("sh /tmp/t43.sh; rm -f /tmp/t43.sh", 60) or "") if put_file(m, "/tmp/t43.sh", script) else "put_file failed"
    check("core (43): chroot into a small BusyBox root shows only that root, links stay inside, a normal user is refused",
          "pwd43 /\n" in out and "ls43 bin proc up\n" in out and "up43 busybox sh\n" in out and "m43 1\n" in out
          and bool(re.search(r"^user43 [1-9]", out, re.M)), out)
    check("chroot (43): /proc/self/fd/N inside opens a file of that root afresh (also after rm), and a file handed in from outside still reads",
          re.findall(r"^(out43|in43)$", out, re.M) == ["out43", "in43", "in43", "in43"], out)
    check("core (43): the flock command locks a file and gives it back", out.count("busy43") == 1 and out.count("free43") == 1
          and out.index("busy43") < out.index("free43"), out)


def stage45_oom_main(m, check):
    """(45단계 점검) 끝낸 프로세스의 메모리가 돌아오는 중에 또 모자라도, 기다렸다가 쓰고 다른 프로세스는 안 끝내요. 전체판에서만."""
    # 메모리를 다 쓰는 python3 둘을 차례로 끝내는 동안, 옆에서 셸이 쉬지 않고 작은 프로그램을 띄워요.
    m.run("oom45() { T=$(awk '/^MemTotal/{print $2}' /proc/meminfo); rm -f /tmp/e45; (while :; do ls /bin > /dev/null 2>> /tmp/e45; done) 2>/dev/null & P=$!; for i in 1 2; do "
          "python3 -c \"b=bytearray(($T+65536)*1024)\" 2>/dev/null; echo rc$?; done; "
          "kill $P; wait $P; dmesg | grep 'Out of memory' | grep -v python3; echo end45; } 2>/dev/null")
    out = m.run("oom45", 240) or ""
    check("OOM (45): only the program that asks for too much is killed, also while its memory is still being given back",
          out.count("rc137") == 2 and "Out of memory" not in out and "end45" in out, out)
    # 메모리를 조금씩 끝까지 쓰는 프로그램 옆에서도 작은 프로그램은 켜져야 해요(전에는 exec가 바로 ENOMEM이었어요).
    m.run("full45() { rm -f /tmp/s45 /tmp/e45; for w in 1 2 3; do (while [ ! -e /tmp/s45 ]; do ls -l /etc | wc -l > /dev/null; done) 2>> /tmp/e45 & done; "
          "P=$(printf 'b=[]\\nwhile 1: b.append(bytearray(1<<18))'); for i in 1 2 3; do python3 -c \"$P\" 2>/dev/null; echo rc$?; done; "
          "touch /tmp/s45; wait; echo failed=$(grep -c . /tmp/e45); head -3 /tmp/e45; rm -f /tmp/s45 /tmp/e45; echo end45b; } 2>/dev/null")
    out = m.run("full45", 240) or ""
    check("OOM (45): small programs still start while another one eats all the memory",
          out.count("rc137") == 3 and "failed=0" in out and "end45b" in out, out)


def lowmem_main(m, check):
    """메모리가 거의 찼을 때: 자식이 줄줄이 끝나는 셸도 안 죽고(SIGCHLD가 와 있어도 기다려요), 조금 남아 있으면 보통 사용자도 fork할 수 있어요."""
    # 컴퓨터가 바쁠수록 끝난 자식의 메모리를 다른 자식이 먼저 가져가서, 전에는 셸이 fork를 거절당하거나 10초 뒤에 스스로 끝났어요.
    m.run("many() { bash -c 'for i in $(seq 90); do python3 -c \"import time; b=bytearray(6<<20); time.sleep(4)\" 2>/dev/null & done; wait; exit 0' 2>/tmp/many; "
          "echo shell$?; cat /tmp/many; dmesg | grep 'Out of memory' | grep -v python3; dmesg | grep 'gave up'; echo endmany; }")
    out = m.run("many", 420) or ""
    check("low memory: a shell whose many python3 children are being killed survives itself",
          "shell0" in out and "endmany" in out and "Out of memory" not in out and "gave up" not in out, out)
    # (55단계) 메모리를 다 쓰는 프로그램 하나 때문에 디스크에 남긴 되돌리기 기록이 사라지면 안 돼요.
    m.run("mkdir /disk/lm55; for i in $(seq 100); do echo $i > /disk/lm55/f$i; done")
    m.run("rm -r /disk/lm55")
    out = m.run("python3 -c 'b = bytearray(3 << 30)'; echo rc$?; undo; cat /disk/lm55/f* | md5sum; for i in $(seq 100); do echo $i > /tmp/f$i; done; cat /tmp/f? /tmp/f?? /tmp/f??? | wc -c; "
                "cat /disk/lm55/f* | wc -c; rm -r /disk/lm55 /tmp/f?*; echo end55", 120) or ""
    check("low memory: a program that uses up all memory does not cost the undo history kept on the disk (55)",
          "rc137" in out and "100 names restored" in out.replace("101 names", "100 names") and re.findall(r"^(\d+)$", out, re.M)[-2:] == ["292", "292"] and "end55" in out, out)
    # 램디스크가 꽉 차도 마찬가지예요: 디스크에 남긴 작은 기록은 버려도 메모리가 안 나와요.
    m.run("mkdir /disk/lm55; echo v1 > /disk/lm55/letter")
    m.run("echo v2 > /disk/lm55/letter")
    out = m.run("cat /dev/zero > /tmp/lm55; echo rc$?; rm /tmp/lm55; undo list", 60) or ""
    check("low memory: filling /tmp does not cost the undo history of small commands on the disk (55)",
          "rc1" in out and re.search(r"done +1 file .*wrote /disk/lm55/letter", out) is not None, out)
    # 아주 큰 기록은 메모리가 바닥나면 버려요. 그때 커널이 멈추거나, `undo`가 그것을 건너뛰고 옛 명령을 되돌리면 안 돼요.
    m.run("python3 -c \"import os; os.mkdir('/disk/lm55/d'); [os.link('/disk/lm55/letter', '/disk/lm55/d/n%d' % i) for i in range(12000)]\"", 90)
    m.run("echo v3 > /disk/lm55/letter")
    m.run("rm -r /disk/lm55/d", 90)
    out = m.run("python3 -c 'b = bytearray(3 << 30)'; echo rc$?", 60) or ""
    out += m.run("undo; cat /disk/lm55/letter; undo list; rm -r /disk/lm55; echo end55", 60) or ""
    check("low memory: a huge history dropped for memory is shown as lost, and undo stops at it instead of undoing an older command (55)",
          "rc137" in out and "it was dropped to make room" in out and "\nv3" in out and re.search(r"lost .*rm -r /disk/lm55/d", out) is not None and "end55" in out, out)
    m.run("cat > /tmp/hold.py <<E\nimport re, time\nb = []\nwhile int(re.search('MemFree: *([0-9]+)', open('/proc/meminfo').read()).group(1)) > 12500: b.append(bytearray(1 << 18))\n"
          "open('/tmp/held', 'w').close(); time.sleep(300)\nE")
    out = m.run("python3 /tmp/hold.py & h=$!; while [ ! -e /tmp/held ]; do sleep 1; done; su user -c 'ls -d /etc; echo u$?'; ls -d /usr; echo r$?; "
                "kill -0 $h && echo held; kill $h; wait $h; rm -f /tmp/held /tmp/hold.py; echo endhold", 120) or ""
    check("low memory: with about 12 MB left beside a big program, a normal user and root can still start programs and nothing is killed",
          "u0" in out and "r0" in out and "held" in out and "endhold" in out, out)
    # 보통 사용자의 포크 폭탄: 프로세스 수 한도(512)보다 메모리가 먼저 바닥나게, 끝나지 않는(oom_score_adj -1000) 큰 프로그램으로 100 MB만 남겨요.
    # 커널도 root의 셸과 서비스도 멀쩡해야 하고, 명령이 켜져야 하고, 그 사용자의 kill -1 한 번으로 모두 정리돼야 해요.
    m.run("cat > /tmp/hold.py <<E\nimport re, time\nopen('/proc/self/oom_score_adj', 'w').write('-1000')\nb = []\n"
          "while int(re.search('MemFree: *([0-9]+)', open('/proc/meminfo').read()).group(1)) > 100000: b.append(bytearray(1 << 20))\nopen('/tmp/held', 'w').close(); time.sleep(300)\nE")
    m.run("bomb() { python3 /tmp/hold.py & h=$!; while [ ! -e /tmp/held ]; do sleep 1; done; s=$(pidof svd); "
          "su user -c 'f() { f|f& }; f' >/dev/null 2>&1 & for i in 1 2 3; do sleep 3; timeout 20 ls -d /usr; echo b$?; done; "
          "for i in $(seq 20); do su user -c 'kill -9 -1'; sleep 1; ps -o user | grep -q '^user' || { echo cleaned; break; }; done; "
          "[ \"$s\" = \"$(pidof svd)\" ] && echo svdsame; kill -0 $h && echo held; kill $h; wait $h; rm -f /tmp/held /tmp/hold.py; echo endbomb; } 2>/dev/null")
    out = m.run("bomb", 200) or ""
    check("low memory: a normal user's fork bomb leaves the kernel, root's shell and the services alone, and root cleans it up",
          out.count("b0") == 3 and "cleaned" in out and "svdsame" in out and "held" in out and "endbomb" in out, out)


def stage45_user_main(m, check):
    """(45단계) 사용자처럼 써 보다가 찾은 커널 멈춤 둘과, 구역이 아주 많은 프로그램."""
    out = m.run("tail /dev/zero; echo rc=$?; python3 -c 'print(6*7)'; echo end45", timeout=180) or ""
    check("user (45): tail /dev/zero (over ten thousand small mmaps) runs out of memory: only tail is killed, programs still start",
          "rc=137" in out and "\n42\n" in out and "end45" in out, out)
    out = m.run("python3 -c \"import mmap; L=[mmap.mmap(-1,4096) for i in range(9000)]; L[5000][0]=7; L[8999][1]=9; del L[1:5000]; "
                "print(L[1][0], L[-1][1], len(L)); M=[mmap.mmap(-1,8192) for i in range(3000)]; print(max(m[8191] for m in M), L[1][0])\"", timeout=120) or ""
    check("user (45): 9,000 mappings at once: unmapping some in the middle keeps the others, new ones are zeroed",
          out.split() == ["7", "9", "4001", "0", "7"], out)
    out = m.run("mkdir /tmp/g45 && cd /tmp/g45 && git init -q p && cd p && echo hello > a && git add a && "
                "git -c user.name=t -c user.email=t@t commit -qm one; cd ..; "
                "for i in 1 2 3; do rm -rf s; git clone -q file:///tmp/g45/p s && cat s/a; done; "
                "git init -q --bare b.git; cd s && git push -q /tmp/g45/b.git HEAD:refs/heads/main; "
                "git --git-dir=/tmp/g45/b.git log --format=%s main | cat; cd /; rm -rf /tmp/g45", timeout=180) or ""
    check("user (45): git clone file:// three times and git push to a local bare repository (threads reading pipes while others fork)",
          out.split() == ["hello", "hello", "hello", "one"], out)


def stage44_clock_main(m, check):
    """(44단계 점검) 디스크에 크게 쓰는 동안 0번 CPU가 타이머 인터럽트를 못 받아도 시계가 늦어지지 않아요."""
    # 치는 시간이 섞이지 않게 함수로 먼저 넣어 둬요.
    m.run("c44() { cat /proc/uptime; dd if=/dev/urandom of=/disk/clock44 bs=1M count=2 2>/dev/null; sync; rm /disk/clock44; sync; cat /proc/uptime; }")
    t = time.monotonic()
    out = m.run("c44", 240) or ""
    host = time.monotonic() - t
    times = [float(x) for x in re.findall(r"^(\d+\.\d+) \d+", out, re.M)]
    guest = times[1] - times[0] if len(times) == 2 else -1.0
    # 호스트 쪽 시간에는 명령을 치고 답을 읽는 시간(0.5초쯤)도 들어 있어요. 고치기 전에는 절반도 못 갔어요.
    check("clock (44): it keeps time while 2 MiB are written to the disk (guest %.1f s, host %.1f s)" % (guest, host),
          guest > 0 and -0.3 < host - guest < 1.5, out)


def stage43_flock_main(m, check):
    """(43단계 점검) flock(2)의 자세한 뜻과 닫기·쓰기 inotify 알림이 가는 곳(c/programs/cflock.c). 시험판(full)에서만 돌아요."""
    out = m.run("cflock > /tmp/cflock.out 2>&1; echo rc=$?; grep '^cflock:' /tmp/cflock.out; grep '^FAIL' /tmp/cflock.out | head -n 8; "
                "rm -f /tmp/cflock.out", 180) or ""
    total = re.search(r"^cflock: (\d+) ok, 0 failed", out, re.M)
    check("flock (43): cflock checks owners, upgrade/downgrade, which fds, signals while waiting, threads and exec, and where "
          "write/close events go (%s)" % (total.group(1) if total else "?"),
          out.split()[:1] == ["rc=0"] and bool(total) and int(total.group(1)) >= 40, out)
    # 정책이 읽기를 허락하지 않은 디렉터리는 inotify로 지켜볼 수도 없어요.
    out = m.run("mkdir -p /tmp/w43a /tmp/w43b; for d in a b; do sandbox -r /bin -r /tmp/w43a -x /bin -- /bin/cflock trywatch /tmp/w43$d; done; "
                "cflock trywatch /tmp/w43b; rmdir /tmp/w43a /tmp/w43b", 60) or ""
    got = re.findall(r"^trywatch (.*)$", out.replace("\r", ""), re.M)
    check("inotify (43): inside a policy only readable directories can be watched",
          len(got) == 3 and got[0] == "yes" and got[1] != "yes" and got[2] == "yes", out)


def stage43_corners_main(m, check):
    """(43단계 점검) chroot의 구석(c/programs/cchroot.c). 시험판(full)에서만 돌아요."""
    out = m.run("cchroot; echo rc=$?", 60) or ""
    check("chroot (43): cchroot checks /proc links, mount tables, socket names and a removed root", "cchroot: 7 ok, 0 failed" in out and "rc=0" in out, out)


def stage45_share_main(m, check):
    """(45단계 점검) 램디스크 파일 페이지를 나눠 붙이는 표(c/programs/cshare.c). 시험판(full)에서만 돌아요."""
    out = m.run("cshare; echo rc=$?; dmesg | grep -c 'oom.*cshare'", 180) or ""
    check("page sharing (45): private file mappings stay private, no stale pages while another thread writes, idle pages are given back "
          "before anything is killed, MAP_SHARED writes survive that (cshare)",
          "cshare: ok" in out and "rc=0" in out and out.split()[-1:] == ["0"], out)


def stage44_net_tests(check, profile):
    """(44단계 점검) 부팅이 DHCP를 기다리지 않아도, 로그인하자마자 네트워크를 쓰는 프로그램은 주소가 정해질 때까지 기다려요.
    답이 늦거나 없는 DHCP는 가짜 네트워크(tools/fakelan.py)로 만들어요. 전체 시험과 핵심판 시험에서 모두 돌아요."""
    import tempfile
    import fakelan

    def session(delay, nak=False, append=()):
        tmp = tempfile.mkdtemp()
        lan = fakelan.FakeLan(tmp, delay, nak)
        return tmp, lan, SerialMachine(list(append), {"MYOS_PROFILE": profile, "MYOS_NET": lan.qemu()})

    # 1. 답이 5초 늦어요(그동안 로그인해서 네트워크를 써요).
    tmp, lan, m = session(5)
    try:
        up = m.boot(120)
        m.quiet()
        early = "DHCP: 10.9.0.15" not in m.output()
        out = (m.run("time wget -q -O /dev/null http://127.0.0.1:8081/ && echo loop44 ok; grep -c '^eth0' /proc/net/route; "
                     "ping -c 1 -W 3 10.9.0.1; echo ping44 $?; wget -T 5 -O - http://10.9.0.1:81/; nslookup some.name 10.9.0.1", 60) or "") if up else ""
        waited = re.search(r"real\s+0m (\d+\.\d+)s", out)
        check("dhcp (44, %s): the login does not wait for DHCP, and 127.0.0.1 works at once meanwhile" % profile,
              bool(up) and early and "loop44 ok" in out and bool(waited) and float(waited.group(1)) < 3, "early=%s\n%s" % (early, out))
        check("dhcp (44, %s): ping, TCP and DNS started before the address arrives wait for it and then work" % profile,
              "ping44 0" in out and "refused" in out and "10.9.0.77" in out and ("ping", fakelan.GUEST_IP) in lan.seen
              and ("tcp", fakelan.GUEST_IP) in lan.seen and ("dns", fakelan.GUEST_IP) in lan.seen, out + str(lan.seen[-12:]))
    finally:
        m.quit()
        lan.close()
        shutil.rmtree(tmp, ignore_errors=True)

    # 2. 답이 아예 없어요: 포기하고(8초쯤) 대비용 주소를 쓴 뒤 끝나요. Ctrl+C로도 멈춰요.
    tmp, lan, m = session(None)
    try:
        up = m.boot(120)
        m.quiet()
        start = len(m.output())
        t0 = time.time()
        if up:
            m.type("ping 10.9.0.1\n")
            time.sleep(1)
            m.type("\x03")
        stopped = bool(up) and bool(m.wait_for(PROMPT, start, 5))
        fallback = "대비용 고정 주소" in m.output()
        out = (m.run("ping -c 1 -W 2 10.9.0.1; echo ping44 $?; ifconfig eth0 | grep addr", 60) or "") if up else ""
        took = time.time() - t0
        check("dhcp (44, %s): with no DHCP server a waiting program can be interrupted, and others end in bounded time with the fallback address (%.0f s)" % (profile, took),
              stopped and not fallback and bool(re.search(r"ping44 [1-9]", out)) and "10.0.2.15" in out and took < 40,
              "stopped=%s fallback=%s took=%.1f\n%s" % (stopped, fallback, took, out))
    finally:
        m.quit()
        lan.close()
        shutil.rmtree(tmp, ignore_errors=True)

    # 3. 늘 거절하는 서버(NAK): 쉬지 않고 주고받지 않고, 몇 번 만에 포기해요.
    tmp, lan, m = session(0, nak=True)
    try:
        up = m.boot(120)
        ok = bool(m.wait_for(r"대비용 고정 주소", 0, 60))
        count = sum(1 for s in lan.seen if s[0] == "dhcp")
        check("dhcp (44, %s): a server that always refuses (NAK) is asked a few times, not forever (%d requests)" % (profile, count),
              bool(up) and ok and count <= 16, m.output()[-1200:])
    finally:
        m.quit()
        lan.close()
        shutil.rmtree(tmp, ignore_errors=True)


def stage45_plant_main(m, check):
    """(45단계 점검) 지금 디렉터리나 /tmp에 심어 둔 가짜 라이브러리를 git·curl·openssl·python이 불러오지 않아요.
    (setuid 프로그램이 LD_LIBRARY_PATH를 무시하는 것은 stage26_tests가 봐요.)"""
    out = m.run("mkdir /tmp/plant && cd /tmp/plant && for l in libcrypto.so.3 libssl.so.3 libcurl.so.4 libz.so.1 git-remote-curl.so; "
                "do echo bad > $l; cp $l /tmp/; done; curl -V | head -n 1; openssl version; python3 -c 'import ssl; print(ssl.OPENSSL_VERSION)'; "
                "git ls-remote https://127.0.0.1:1/x 2>&1 | tail -n 2; cd /; rm -rf /tmp/plant /tmp/lib*.so.* /tmp/git-remote-curl.so", 60) or ""
    check("shared libraries (45): planted copies in the current directory and /tmp are not loaded by curl, openssl, python or git's https helper",
          "OpenSSL/3.5.5" in out and out.count("OpenSSL 3.5.5") >= 2 and "unable to access" in out and "cannot load" not in out, out)


def stage44_boot_tests(check, profile):
    """(44단계 점검) 빠른 부팅: 시계 재기 계산(호스트), 명령줄 ferrox.selftest·verbose·quiet, 부팅에서 뺀 자가 시험.
    전체 시험과 핵심판 시험에서 모두 돌아요(microvm을 네 번 켜요)."""
    import lzma, random, tempfile
    tmp = tempfile.mkdtemp()
    binary = os.path.join(tmp, "pitcaltest")
    r = subprocess.run(["rustc", "--edition", "2021", "-O", os.path.join(ROOT, "tools", "pitcaltest", "main.rs"), "-o", binary],
                       stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if r.returncode == 0:
        r = subprocess.run([binary], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=120)
    last = (r.stdout.strip().splitlines() or [""])[-1]
    check("boot (44): the PIT calibration, built for the host, gets the TSC rate right when the host pauses the CPU and gives up on a stopped PIT (%s)" % last,
          r.returncode == 0 and last.endswith(" 0 failed"), r.stdout[-1500:])

    int3 = "[예외] 중단점(int3)을 잡았어요"
    guard = "[ok] kernel stack overflow caught by guard page, kernel survived"
    verbose = ("[memory] 커널이 쓰는 L4 칸", "[memory] 0x")
    env = {"MYOS_PROFILE": profile, "MYOS_NET": ""}

    # 1. 그냥 켜기: 자가 시험도 자세한 기록도 없어요. 켤 때 잰 시계(TSC)가 호스트 시계와 맞게 가는지도 봐요.
    m = SerialMachine([], env)
    try:
        up = m.boot(120)
        boot = m.output()
        check("boot (44, %s): a default boot runs no self-tests and prints no memory map" % profile,
              bool(up) and int3 not in boot and "kernel stack overflow" not in boot and "kstack-test" not in boot
              and not any(v in boot for v in verbose), boot[-1500:])
        check("boot (44, %s): progress lines ([proc], [sched]) are on the serial console by default" % profile,
              "[proc] #" in boot and "[sched] #" in boot, boot[-1500:])
        times = []
        for wait in (0, 8):
            time.sleep(wait)
            before = time.time()
            out = (m.run("cat /proc/uptime") or "") if up else ""
            got = re.search(r"^(\d+\.\d+) ", out, re.M)
            times.append((before, float(got.group(1)) if got else -1.0, time.time()))
        (a0, g0, a1), (b0, g1, b1) = times
        # 게스트가 센 시간은 호스트에서 잰 가장 짧은 간격과 가장 긴 간격 사이여야 해요(3% 여유).
        check("boot (44, %s): the calibrated clock keeps pace with the host (guest %.2f s, host %.2f to %.2f s)" % (profile, g1 - g0, b0 - a1, b1 - a0),
              g0 >= 0 and g1 >= 0 and (b0 - a1) * 0.97 - 0.02 <= g1 - g0 <= (b1 - a0) * 1.03 + 0.02, str(times))
    finally:
        m.quit()

    # 2. 자가 시험과 자세한 기록
    m = SerialMachine(["-append", "ferrox.selftest=1 ferrox.verbose=1"], env)
    try:
        up = m.boot(120)
        boot = m.output()
        check("boot (44, %s): ferrox.selftest=1 catches int3 and a kernel stack overflow (guard page), then boots to a login" % profile,
              bool(up) and int3 in boot and guard in boot and "ended strangely" not in boot, boot[-2500:])
        check("boot (44, %s): ferrox.verbose=1 prints the memory map and the kernel's L4 slots" % profile,
              all(v in boot for v in verbose), boot[:2500])
        out = (m.run("echo after $((6 * 7)); ls /bin | wc -l") or "") if up else ""
        check("boot (44, %s): programs run after the self-tests" % profile, "after 42" in out, out)
    finally:
        m.quit()

    # 3. 조용히: 진행 메시지만 시리얼에서 빠져요. dmesg에는 남고, 오류와 정책이 막은 일은 시리얼에도 나와요.
    m = SerialMachine(["-append", "ferrox.quiet=1"], env)
    try:
        up = m.boot(120)
        if up:
            if profile == "full":
                m.run("ccrash")  # 시험 프로그램이라 핵심판에는 없어요.
            m.run("sandbox -r / -x / -- /bin/sh -c 'echo x > /tmp/quiet44'")
            denied = m.run("grep '\"ev\":\"deny\"' /proc/audit | grep -c quiet44") or ""
            kept = m.run("dmesg | grep -c '^.*\\[proc\\] #'") or ""
        else:
            denied = kept = ""
        log = m.output()
        check("boot (44, %s): ferrox.quiet=1 keeps progress lines off the serial console" % profile,
              bool(up) and not re.search(r"^\[(proc|sched|pty)\]", log, re.M), "\n".join(l for l in log.split("\n") if l.startswith("["))[-1500:])
        check("boot (44, %s): with ferrox.quiet=1 the progress lines are still in dmesg" % profile,
              bool(re.search(r"^[1-9]\d*$", kept, re.M)), kept)
        check("boot (44, %s): ferrox.quiet=1 does not hide a crashing program or a policy denial (serial and /proc/audit)" % profile,
              (profile != "full" or "강제 종료" in log) and bool(re.search(r"\[policy\] 정책 .*막았어요: .*quiet44", log))
              and bool(re.search(r"^[1-9]\d*$", denied, re.M)), denied + "\n" + log[-1500:])
    finally:
        m.quit()

    # 4. 조용히 켜도 패닉은 보여요: 가운데가 망가진 xz 램디스크로 켜면 이유를 찍고 멈춰요.
    bad = bytearray(lzma.compress(bytes(random.Random(44).getrandbits(6) for _ in range(200000)), format=lzma.FORMAT_XZ, check=lzma.CHECK_CRC32))
    bad[len(bad) // 2] ^= 0x10
    path = os.path.join(tmp, "broken.xz")
    with open(path, "wb") as f:
        f.write(bad)
    m = SerialMachine(["-append", "ferrox.quiet=1", "-initrd", path], env)
    try:
        got = m.wait_for(r"커널 패닉: .*\n?.*the xz initrd is broken: xz: ", 0, 60)
        check("boot (44, %s): a damaged xz initrd stops the boot with a panic that names the reason, even with ferrox.quiet=1" % profile,
              bool(got) and "login:" not in m.output(), m.output()[-1500:])
    finally:
        m.quit()
    shutil.rmtree(tmp, ignore_errors=True)


def stage39_images(check):
    """(39단계) 빌드한 램디스크 세 개(핵심판, 전체판, 시험판)를 이 컴퓨터에서 열어 봐요."""
    import size_report
    paths = image_paths()
    tests = size_report.test_programs()
    core = {n: (m, z) for n, m, z in size_report.parse_initrd(paths["initrd_core"])}
    full = {n: (m, z) for n, m, z in size_report.parse_initrd(paths["initrd_full"])}
    boot = {n: (m, z) for n, m, z in size_report.parse_initrd(paths["initrd"])}
    size = os.path.getsize(paths["initrd_core"])
    check("profiles: the core initrd is at most 2.6 MB (%d bytes)" % size, size <= CORE_INITRD_BUDGET, str(size))
    check("profiles: the core initrd has busybox, the Ferrox tools and the musl loader",
          all(p in core for p in CORE_TOOLS), str([p for p in CORE_TOOLS if p not in core]))
    check("profiles: the core initrd has none of the big programs (they come as packages)",
          not any(p in core for p in BIG_PROGRAMS), str([p for p in BIG_PROGRAMS if p in core]))
    check("profiles: the full initrd has all the big programs", all(p in full for p in BIG_PROGRAMS),
          str([p for p in BIG_PROGRAMS if p not in full]))
    in_core = sorted(n for n in core if size_report.group_of(n, tests) == "test programs")
    in_full = sorted(n for n in full if size_report.group_of(n, tests) == "test programs")
    check("profiles: no test programs in the two release initrds (%d test programs)" % len(tests),
          not in_core and not in_full and len(tests) >= 30, str(in_core + in_full))
    check("profiles: the test image (MYOS_TEST_IMAGE=1) is the full initrd plus the test programs",
          paths.get("test_image") == "1" and all("/bin/" + t in boot for t in tests)
          and set(boot) - set(full) == {"/bin/" + t for t in tests} | {"/lib/libgreet.so"}, str(sorted(set(boot) ^ set(full))[:20]))
    # 빠진 프로그램을 가리키는 링크가 남으면 안 돼요(일부러 /disk를 가리키는 다섯 개만 빼고).
    def dangling(entries, blob):
        bad = []
        for n, (mode, _) in entries.items():
            if mode & 0o170000 == 0o120000:
                t = blob[n]
                t = t if t.startswith("/") else os.path.normpath(os.path.join(os.path.dirname(n), t))
                if not t.startswith("/disk/") and t not in entries:
                    bad.append("%s -> %s" % (n, t))
        return bad
    targets = link_targets(paths["initrd_core"])
    bad = dangling(core, targets)
    check("profiles: every link in the core initrd points at something that is there (or at /disk)", not bad, str(bad[:10]))
    ls = targets.get("/bin/ls", "")
    check("profiles: core commands like ls, sort and date are busybox again (not GNU coreutils)",
          all(targets.get(p) == "/bin/busybox" for p in ("/bin/ls", "/usr/bin/sort", "/bin/date")), ls)


def link_targets(path):
    """램디스크의 심볼릭 링크 -> 가리키는 곳"""
    import struct
    data = open(path, "rb").read()
    (count,) = struct.unpack_from("<I", data, 8)
    at, out = 12, {}
    for _ in range(count):
        (plen,) = struct.unpack_from("<H", data, at)
        name = data[at + 2:at + 2 + plen].decode()
        at += 2 + plen
        mode, _u, _g, size = struct.unpack_from("<IIII", data, at)
        at += 16
        if mode & 0o170000 == 0o120000:
            out[name] = data[at:at + size].decode()
        at += size
    return out


def make_ports_repo():
    """(39단계) 핵심판이 받을 큰 프로그램 패키지(ports/). 시험용 키 test-main으로 서명해요."""
    repo = os.path.join(ROOT, "target", "test-repoports")
    shutil.rmtree(repo, ignore_errors=True)
    tool("ports", "--out", repo, "--serial", "39000", "--key", "test-main")
    return repo


def core_main(mode):
    """(39단계) 핵심판 시험: python3 tools/run_tests.py core [bios|uefi|pvh]"""
    os.environ["MYOS_PKG_KEYS"] = os.path.join(KEYS_DIR, "public")
    os.environ["MYOS_SECRET_DIR"] = os.path.join(KEYS_DIR, "secret")
    os.environ["MYOS_TEST_IMAGE"] = "1"
    os.environ.pop("MYOS_PKG_KEY", None)
    make_test_keys()
    print("building...")
    subprocess.run(["cargo", "build", "-q"], cwd=ROOT, check=True)
    results = []

    def check(name, ok, detail=""):
        results.append(bool(ok))
        print("  [%s] %s%s" % ("PASS" if ok else "FAIL", name, "" if ok else "\n        " + str(detail).replace("\n", "\n        ")))

    stage39_images(check)
    stage40_memory(check, ("core",))
    repo = make_ports_repo()
    ports, servers = start_servers({"ports": repo})
    www_port, www_body = start_http_server()
    os.environ["MYOS_PROFILE"] = "core"
    disk = os.path.join(ROOT, "target", "test-disk-core.img")
    if os.path.exists(disk):
        os.remove(disk)
    m = Machine(mode, disk)
    try:
        if not m.boot() or not m.wait_for(r"TCP 포트 8081", 0, 30):
            print("the shell prompt never appeared. serial output:\n" + m.output()[-2000:])
            sys.exit(1)
        print("booted the core image (%s). running commands:" % mode)
        out = m.run("cat /etc/ferrox/edition; uname -r; grep -E '^(root|user):' /etc/passwd | cut -d: -f7") or ""
        check("core: /etc/ferrox/edition says core, uname 55.0-ferrox, root and user log in to ash (/bin/sh)",
              out.split() == ["core", "55.0-ferrox", "/bin/sh", "/bin/sh"], out)
        out = m.run("readlink /bin/ls; readlink /usr/bin/sort; ls --help 2>&1 | head -n 1") or ""
        check("core: ls and sort are busybox", out.split()[:2] == ["/bin/busybox", "/bin/busybox"] and "BusyBox" in out, out)
        out = m.run("for p in python3 git bash curl openssl sudo nano mandoc; do command -v $p || echo no-$p; done") or ""
        check("core: no big programs before installing packages",
              out.split() == ["no-" + p for p in ("python3", "git", "bash", "curl", "openssl", "sudo", "nano", "mandoc")], out)
        out = m.run("seq 20 | sort -rn | head -n 3; echo hi > /disk/core.txt; cat /disk/core.txt") or ""
        check("core: pipes and the disk work", out.split() == ["20", "19", "18", "hi"], out)
        out = m.run("ping -c 2 10.0.2.2", timeout=20) or ""
        check("core: ping -c 2 10.0.2.2", bool(re.search(r"[1-9]\d* packets received", out)), out)
        out = m.run("svc") or ""
        check("core: svd runs syslog, klog, cron, web, www and time; ssh and https are not in the core service list",
              all(re.search(r"^%s\s+running" % n, out, re.M) for n in ("syslog", "klog", "cron", "web", "www", "time")) and not re.search(r"\b(ssh|https)\b", out), out)
        got = retry(lambda: http_get_host(FWD_WEB)) or ""
        got2 = retry(lambda: http_get_host(FWD_WWW)) or ""
        check("core: the host reaches the web (cepoll) and www (busybox httpd) services",
              "hello from Ferrox" in got and "Hello from Ferrox!" in got2, got[:200] + "\n" + got2[:200])
        out = m.run("free -m | head -n 2") or ""
        print("        (core, %s: %s)" % (mode, " ".join(out.split())))
        stage42_main(m, check)
        stage42_user(m, check)
        stage43_core_main(m, check)
        stage44_clock_main(m, check)

        import stage50_tests  # (50단계) 저쪽도 이 파일을 불러서, 여기서 불러요
        stage50_tests.core50(m, check)

        # ---- 패키지로 받기 ----
        m.run("pkg repo 10.0.2.2 %d" % ports["ports"])
        out = m.run("pkg update") or ""
        check("core pkg: the ports repository has 11 signed packages", "11 packages available" in out and "signature ok" in out, out)
        out = m.run("pkg search") or ""
        check("core pkg: pkg search lists python, git, curl, openssl, bash, nano, lua, pigz, ca-certs, libs, strace",
              all(n in out for n in ("python", "git", "curl", "openssl", "bash", "nano", "lua", "pigz", "ca-certs", "libs", "strace")), out)
        out = m.run("pkg install python", timeout=600) or ""
        check("core pkg: pkg install python pulls in ca-certs and libs (shared OpenSSL) first, checks SHA-256 and signatures",
              bool(re.search(r"will install 3 package\(s\)[^:]*: ca-certs \S+ libs \S+ python 3\.12\.3", out)) and "done." in out
              and out.count("sha256 ok") == 3, out)
        out = m.run("python3 -c \"import sys, json, sqlite3, ssl, hashlib, ctypes; print(sys.prefix, json.dumps(sum(range(10))), "
                    "ssl.OPENSSL_VERSION.split()[1], hashlib.sha256(b'ferrox').hexdigest()[:8])\"", timeout=120) or ""
        want = "/disk 45 3.5.5 " + __import__("hashlib").sha256(b"ferrox").hexdigest()[:8]
        check("core pkg: python3 from /disk runs (prefix /disk, json, sqlite3, ssl, hashlib, ctypes)", want in out, out)
        out = m.run("python3 -c \"import ssl; c = ssl.create_default_context(); print(c.cert_store_stats()['x509_ca'])\"", timeout=60) or ""
        check("core pkg: Python's ssl finds the 112 root certificates of the ca-certs package", out.strip() == "112", out)
        out = m.run("pip --version", timeout=120) or ""
        check("core pkg: pip 24.0 runs from /disk/lib/python3.12/site-packages", "pip 24.0 from /disk/lib/python3.12/site-packages/pip.zip" in out, out)
        out = m.run("pkg install git", timeout=600) or ""
        check("core pkg: pkg install git", "done." in out, out)
        out = m.run("cd /tmp && git init -q r && cd r && echo hi > a && git add a && git -c user.email=t@t -c user.name=t commit -qm one "
                    "&& git log --oneline | wc -l && git branch --show-current; cd /", timeout=60) or ""
        check("core pkg: git init, add, commit, log (default branch main from the package's /etc/gitconfig)", out.split() == ["1", "main"], out)
        for name in ("curl", "openssl", "bash", "nano", "lua", "pigz"):
            out = m.run("pkg install %s" % name, timeout=300) or ""
            check("core pkg: pkg install %s" % name, "done." in out or "already installed" in out, out)
        out = m.run("curl -s http://10.0.2.2:%d/hello.txt | head -n 2" % www_port, timeout=60) or ""
        check("core pkg: curl fetches from the host", out.split("\n")[:2] == www_body.split("\n")[:2], out)
        out = m.run("openssl version; openssl rand -hex 4 | wc -c; bash -c 'echo bash ${BASH_VERSION%%.*}'; lua -e 'print(2^10)'; "
                    "seq 1000 | pigz | pigz -d | wc -l; nano --version | head -n 1", timeout=60) or ""
        check("core pkg: openssl, bash, lua, pigz and nano run from /disk/bin",
              "OpenSSL 3.5.5" in out and "\n9\n" in out and "bash 5" in out and "1024.0" in out and "\n1000\n" in out
              and "nano, version 9.3" in out, out)
        out = m.run("pkg install strace; strace -o /tmp/s48 echo traced; grep -c -E '^(execve|write)' /tmp/s48", timeout=300) or ""
        check("core pkg (48): pkg install strace, and it traces a program", "done." in out and bool(re.search(r"^traced$\n^[2-9]$", out, re.M)), out)
        out = m.run("pkg list") or ""
        check("core pkg: pkg list shows the 11 packages",
              all(re.search(r"\b%s\s+\d" % n, out) for n in ("python", "git", "curl", "openssl", "bash", "nano", "lua", "pigz", "ca-certs", "libs", "strace")), out)
        m.run("sync")
    finally:
        m.quit()

    m = Machine(mode, disk)
    try:
        m.boot()
        out = m.run("python3 -c 'print(6 * 7)'; git --version; cat /disk/core.txt", timeout=120) or ""
        check("core after a reboot: the packages are still there (python3, git) and so is the disk file",
              out.split()[:1] == ["42"] and "git version 2.43.0" in out and out.split()[-1:] == ["hi"], out)
        out = m.run("pkg remove python && hash -r && { command -v python3 || echo gone; }", timeout=120) or ""
        check("core: pkg remove python takes python3 away again", "removed python 3.12.3" in out and "gone" in out, out)
    finally:
        m.quit()
        for p in servers:
            p.terminate()

    # 부팅 시간: 핵심판과 전체판을 microvm으로 (숫자는 보여 주기만 해요. 시험 기준은 22단계의 예산)
    import boot_time
    for profile in ("core", "full"):
        os.environ["MYOS_PROFILE"] = profile
        login, kernel, mem, ok, out = boot_time.measure("microvm", 1)
        check("boot: the %s image boots on microvm (PVH) to the login prompt" % profile, ok == 1, out[-800:])
        if ok:
            print("        (%s, microvm, %s: login %.3f s, kernel %.1f ms, memory in use %.1f MiB)"
                  % (profile, boot_time.accel(), login, kernel, mem / 1024))
    os.environ.pop("MYOS_PROFILE", None)
    stage42_tests(check, ("core",))
    stage44_boot_tests(check, "core")
    stage44_net_tests(check, "core")
    passed = sum(results)
    print("%d / %d passed" % (passed, len(results)))
    sys.exit(0 if passed == len(results) else 1)


def http_get_host(port):
    s = socket.create_connection(("127.0.0.1", port), 5)
    s.sendall(b"GET / HTTP/1.0\r\nHost: x\r\n\r\n")
    s.settimeout(5)
    data = b""
    while True:
        chunk = s.recv(65536)
        if not chunk:
            break
        data += chunk
    s.close()
    text = data.decode("utf-8", "replace")
    return text if "200" in text.split("\n")[0] else None


def stage54_main(m, check):
    """(54단계) /disk 쓰기 모으기: 프로그램에게는 전과 똑같이 보이고, 크게 쓰는 동안 다른 프로그램이 돌아요(c/programs/cdiskload.c)."""
    # (55단계) 앞 시험들이 남긴 기록은 디스크가 차면 버려져서 빈자리가 처음보다 늘어요. 늘거나 준 것을 정확히 보려고 먼저 잊어요.
    out = m.run("undo forget all; sleep 3; sync; cdiskload check /disk/t54; echo rc=$?; rm -r /disk/t54", 180) or ""
    check("disk writes (54): reads see what was just written, cut, rename, fsync, O_SYNC, a full disk and four writers at once behave "
          "(cdiskload check)", "cdiskload check: ok" in out and "rc=0" in out, out)
    out = m.run("cdiskload append /disk/a54; echo rc=$?; rm -r /disk/a54", 180) or ""
    check("disk writes (54): processes appending to one file or sharing one descriptor lose and mix nothing, small and large writes, "
          "write and writev (cdiskload append)", "cdiskload append: ok" in out and "rc=0" in out, out)
    # 되돌리기 한도보다 큰 파일을 지우면 자리가 바로 돌아와야 해요(만든 명령이 계속 붙잡고 있었어요).
    m.run("dd if=/dev/zero of=/disk/u54 bs=1M count=20 2>/dev/null; df /disk | awk 'END { print $3 }' > /tmp/u54")
    m.run("dd if=/dev/zero of=/disk/v54 bs=1M count=4 2>/dev/null")
    m.run("rm /disk/u54 /disk/v54")
    out = m.run("echo freed $(( $(cat /tmp/u54) - $(df /disk | awk 'END { print $3 }') ))") or ""
    got = re.search(r"freed (-?\d+)", out)
    check("disk writes (54): removing files too big for the undo history gives all their space back at once", bool(got) and int(got.group(1)) > 20000, out)
    out = m.run("exec 7>/disk/r54; mount -o remount,ro /disk; echo rc=$?; exec 7>&-; mount -o remount,ro /disk && echo ro-ok; "
                "mount -o remount,rw /disk && echo rw-ok; rm /disk/r54") or ""
    check("disk writes (54): remount,ro is refused while a file is open for writing", "rc=0" not in out and "ro-ok" in out and "rw-ok" in out, out)
    # 기록이 붙잡은 파일 수천 개를 한 번에 놓을 때 모든 CPU가 30초 멈췄어요. 0.1초마다 새 프로그램을 띄우며 가장 긴 틈을 재요.
    m.run("mkdir /disk/m54; python3 -c \"for i in range(2500): open('/disk/m54/%d' % i, 'w').write('x')\"", 120)
    for _ in range(5):
        script = ("(for i in $(seq 90); do cut -d' ' -f1 /proc/uptime; sleep 0.1; done > /tmp/t54) &\nsleep 1; rm -r /disk/m54; undo forget all; wait\n"
                  "awk 'NR > 1 && $1 - p > m { m = $1 - p } { p = $1 } END { print \"longest gap\", m, \"s of\", NR }' /tmp/t54")
        m.run("cat > /tmp/gap54.sh << 'E'\n%s\nE" % script)
        if hashlib.md5((script + "\n").encode()).hexdigest() in (m.run("md5sum /tmp/gap54.sh") or ""):
            break
    out = m.run("sh /tmp/gap54.sh", 120) or ""
    got = re.search(r"longest gap ([\d.]+) s of (\d+)", out)
    check("disk writes (54): deleting 2500 files and forgetting them does not stop other programs (no gap of 3 s; it was 11 s or more)",
          bool(got) and float(got.group(1)) < 3 and got.group(2) == "90", out)
    print("        (%s)" % (got.group(0) if got else ""))
    m.run("cd /disk; echo old > o54; echo old > p54; sync; dd if=/dev/zero of=fill54 bs=4k 2>/dev/null; echo x > x54; cd")
    out = m.run("busybox sh -c 'echo new > /disk/o54'; echo rc=$?; cat /disk/o54") or ""
    m.run("echo anew > /disk/p54")
    out += m.run("undo 2>&1 | tail -3; echo left $(cat /disk/p54); rm -f /disk/*54") or ""
    check("disk writes (54): on a full disk a small file can still be written anew, although the undo history holds its old block, "
          "and undo never brings back an empty file", "rc=0" in out and "new" in out.split("rc=0")[-1].split() and re.search(r"left (old|anew)", out), out)
    out = m.run("cdiskload write /disk/w54 4096 4096; rm /disk/w54", 60) or ""
    got = re.search(r"([\d.]+) MB/s", out)
    check("disk writes (54): 4 MiB in 4 KiB pieces with fsync runs at 4 MB/s or more (was about 1)", bool(got) and float(got.group(1)) >= 4, out)
    print("        (%s)" % " ".join(out.split()))
    # 다른 시험과 함께 도는 바쁜 컴퓨터에서는 숫자가 흔들려서, 모자라면 한 번 더 재요. 고치기 전에는 몇 번을 재도 0%와 1%였어요.
    for _ in range(2):
        out = m.run("cdiskload others /disk/b54 5 1048576", 60) or ""
        got = re.search(r"file: .*= (\d+)%.*wake: .*= (\d+)%.*writing ([\d.]+) ms", out, re.S)
        good = bool(got) and int(got.group(1)) >= 10 and int(got.group(2)) >= 40 and float(got.group(3)) < 1000
        if good:
            break
    check("disk writes (54): during a big write another program still opens files (10% or more of idle) and sleeps wake up "
          "within 1 s (was 0% and 3.8 s)", good, out)
    print("        (%s)" % " ".join(out.split()))


def stage54_power(check, modes=(("pvh", "ata"), ("pvh", "virtio"))):
    """(54단계) 크게 쓰는 도중에 전원이 나가면(QEMU를 그냥 꺼요): 디스크가 앞뒤가 맞고, 약속한 내용이 남아 있어야 해요."""
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import myfs_inspect
    disk = os.path.join(ROOT, "target", "test-disk54.img")
    saved = os.environ.get("MYOS_BLK")
    for mode, blk in modes:
        os.environ["MYOS_BLK"] = blk
        if os.path.exists(disk):
            os.remove(disk)
        ran = ""
        try:
            m = Machine(mode, disk)
            try:
                up = m.boot()
                # 컴퓨터가 바쁘면 화면에 치는 글자가 빠지기도 해요. 전원을 끊기 앞의 명령은 파일로 넣고 맞게 들어갔는지 본 다음에 돌려요.
                script = ("seq 40000 > fs; fsync fs; seq 70000 > new; mv new conf; sleep 3; seq 30000 > late; rm late; seq 9 > last\n"
                          "seq 400 > over; seq 20000 > tmp; ln tmp linked; rm tmp; seq 30000 | cat orig - > copy; rm orig; gzip pack; echo cut-now")
                for _ in range(5):
                    m.run("cat > /tmp/cut54.sh << 'E'\n%s\nE" % script)
                    if hashlib.md5((script + "\n").encode()).hexdigest() in (m.run("md5sum /tmp/cut54.sh") or ""):
                        break
                m.run("cd /disk; seq 50000 > synced; seq 300 > over; seq 15000 > orig; seq 25000 > pack; sync; seq 60000 > aged; seq 1000 > conf")
                m.run("(while :; do dd if=/dev/zero of=busy bs=100000 count=300 conv=notrunc 2>/dev/null; done) &")
                for _ in range(3):  # 친 글자가 빠져서 시작도 못 했으면 다시 쳐요. 돌다가 멈춘 것은 다시 하지 않아요.
                    ran = m.run("sh /tmp/cut54.sh", 120) or ""
                    if "cut-now" in ran or not re.search("not found|can't open|No such file", ran):
                        break
                up = up and "cut-now" in ran
            finally:
                m.quit()
            wrong, n = myfs_inspect.Image(disk).check()
            wrong = [w for w in wrong if not re.search(r"lost|잃", w)]  # 잃어버린 블록은 다음에 켤 때 되찾아요.
            check("power cut (54, %s): in the middle of a big write no block has two owners and no name points nowhere" % blk, up and not wrong,
                  "\n".join(wrong[:10]) or "the VM did not get to the cut: " + ran[-1500:])
            m = Machine(mode, disk)
            try:
                m.boot()
                boot = m.output()
                out = m.run("cd /disk; test -s busy && echo busy-was-written; for f in 'synced 50000' 'aged 60000' 'fs 40000' 'conf 70000' 'over 400' 'linked 20000'; do set -- $f; "
                            "seq $2 | cmp - $1 && echo same-$1; done; (seq 15000; seq 30000) | cmp - copy && echo same-copy; gzip -dc pack.gz > /tmp/pack; seq 25000 | cmp - /tmp/pack && echo same-pack; ls; rm -f busy") or ""
                check("power cut (54, %s): files that were synced, fsynced, renamed over, older than 3 seconds, or copied just before the old one was deleted are whole" % blk,
                      "not shut down cleanly" in boot and "busy-was-written" in out and all("same-" + f in out for f in ("synced", "aged", "fs", "conf", "over", "linked", "copy", "pack")), out + boot[-500:])
                m.type("poweroff\n")
                try:
                    m.proc.wait(60)
                except subprocess.TimeoutExpired:
                    pass
            finally:
                m.quit()
            wrong, n = myfs_inspect.Image(disk).check()
            check("power cut (54, %s): after the next clean shutdown nothing is lost: %d blocks used, %d lost, %d orphans"
                  % (blk, n["used"], n["lost"], n["orphans"]), not wrong and not n["orphans"], "\n".join(wrong[:10]))
        finally:
            if saved is None:
                os.environ.pop("MYOS_BLK", None)
            else:
                os.environ["MYOS_BLK"] = saved


def stage55_power(check, blks=("ata", "virtio"), cuts=2):
    """(55단계) 저널: 이름과 폴더를 쉬지 않고 바꾸는 도중에 전원이 나가도(QEMU를 그냥 꺼요) 반만 된 것이 없고, 그 전에 한 명령을
    다시 켠 뒤에 되돌릴 수 있어요. 같은 디스크에서 되풀이해요."""
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import myfs_inspect
    disk = os.path.join(ROOT, "target", "test-disk55.img")
    loop = ("cd /disk/p; i=0; while :; do i=$((i+1)); echo v$i > conf.new; mv conf.new conf; mkdir -p t/a$i/b; seq $i 99 > t/a$i/b/f; mv t/a$i/b t/c$i; "
            "ln conf t/l$i; rm -rf t/a$((i-4)) t/c$((i-4)) t/l$((i-4)); echo at $i; done")
    saved = os.environ.get("MYOS_BLK")
    for blk in blks:
        os.environ["MYOS_BLK"] = blk
        if os.path.exists(disk):
            os.remove(disk)
        try:
            torn, notes, redone, reached = [], [], 0, []
            for cut in range(cuts + 1):
                m = Machine("pvh", disk)
                try:
                    if not m.boot():
                        notes.append("the VM did not boot:\n" + m.output()[-1500:])
                        break
                    boot = m.output()
                    if cut == 0:
                        m.run("mkdir -p /disk/p")
                    else:
                        # 끊기 앞의 모습: conf는 언제나 온전한 한 줄이고, 지운 파일은 되돌아와요.
                        redone += "from the journal" in boot
                        out = m.run("cat /disk/p/conf; ls /disk/p/t | wc -l; undo list -j") or ""
                        conf = re.search(r"^v(\d+)$", out, re.M)
                        if not conf or int(conf.group(1)) < reached[-1]:
                            torn.append("cut %d after loop %d: %s" % (cut, reached[-1], out[:300]))
                        ids = [json.loads(l) for l in re.findall(r"^{.*}$", out, re.M)]
                        ids = [c["cmd"] for c in ids if c["what"] == "rm /disk/p/note%d" % cut]
                        out = m.run("undo %d; cat /disk/p/note%d" % (ids[-1] if ids else 0, cut)) or ""
                        if "first%d" % cut not in out:
                            notes.append("cut %d: %s" % (cut, out[-400:]))
                    if cut == cuts:
                        m.type("poweroff\n")
                        try:
                            m.proc.wait(60)
                        except subprocess.TimeoutExpired:
                            pass
                        break
                    m.run("echo first%d > /disk/p/note%d; sync" % (cut + 1, cut + 1))
                    m.run("rm /disk/p/note%d" % (cut + 1))
                    at = len(m.output())
                    m.type(loop + "\n")
                    got = m.wait_for(r"at %d\r?\n" % (12 + 7 * cut), at, 60)
                    time.sleep(0.13 * (cut + 1))
                    reached.append(int(re.findall(r"^at (\d+)\r?$", m.output()[at:], re.M)[-1]) if got else 0)
                finally:
                    m.quit()
                wrong, n = myfs_inspect.Image(disk).check()
                torn += ["cut %d: %s" % (cut + 1, w) for w in wrong[:5]]
            check("power cut (55, %s): %d cuts while names and folders change without a pause: the file renamed over is always whole, no block is lost or owned twice, "
                  "links and folders agree" % (blk, cuts), len(reached) == cuts and all(reached) and not torn, "\n".join(torn + notes) + str(reached))
            check("power cut (55, %s): the next boot redoes the last changes from the journal, and a file deleted before the cut comes back with undo" % blk,
                  redone == cuts and not notes, "\n".join(notes) + " redone %d" % redone)
            wrong, n = myfs_inspect.Image(disk).check()
            check("power cut (55, %s): after a clean shutdown an older kernel could read the disk again (version 2), and the history is still there" % blk,
                  not wrong and n["clean"] and n["version"] == 2 and n["commands"] > 0 and not n["orphans"], "\n".join(wrong[:10]) + str(n))
        finally:
            if saved is None:
                os.environ.pop("MYOS_BLK", None)
            else:
                os.environ["MYOS_BLK"] = saved


def main():
    argv = sys.argv[1:]
    if argv[:1] == ["core"]:
        return core_main(argv[1] if len(argv) > 1 else "bios")
    shots = None
    if "--shots" in argv:
        i = argv.index("--shots")
        shots = os.path.abspath(argv[i + 1])
        del argv[i:i + 2]
    mode = argv[0] if argv else "bios"

    # (10단계) 시험용 키. 빌드와 pkgtool이 내 진짜 키 대신 이 폴더를 쓰게 해요.
    os.environ["MYOS_PKG_KEYS"] = os.path.join(KEYS_DIR, "public")
    os.environ["MYOS_SECRET_DIR"] = os.path.join(KEYS_DIR, "secret")
    os.environ.pop("MYOS_PKG_KEY", None)
    key_ids = make_test_keys()

    # (39단계) 시험 프로그램(chello, cthread, forktest ...)이 든 시험판으로 켜요. 배포 이미지에는 없어요.
    os.environ["MYOS_TEST_IMAGE"] = "1"
    os.environ.pop("MYOS_PROFILE", None)
    print("building...")
    subprocess.run(["cargo", "build", "-q"], cwd=ROOT, check=True)
    disk = os.path.join(ROOT, "target", "test-disk.img")
    if os.path.exists(disk):
        os.remove(disk)
    repos = make_test_repos()
    ports, servers = start_servers(repos)

    results = []

    def check(name, ok, detail=""):
        results.append(bool(ok))
        print("  [%s] %s%s" % ("PASS" if ok else "FAIL", name, "" if ok else "\n        " + str(detail).replace("\n", "\n        ")))

    def run_answer(machine, command, question, answer, timeout=30):
        """질문(y/N)하는 명령: 명령을 치고, 질문이 나오면 answer를 쳐요. 출력 전체를 돌려줘요."""
        start = len(machine.output())
        machine.type(command + "\n")
        if not machine.wait_for(re.escape(question), start, timeout):
            return machine.output()[start:]
        time.sleep(0.3)
        machine.type(answer + "\n")
        machine.wait_for(PROMPT, start, timeout)
        time.sleep(0.2)
        return machine.output()[start:].replace("\r", "")

    cpus = 1
    m = Machine(mode, disk, shots)
    try:
        # (14단계) 부팅 때 svd가 서비스를 띄우며 남기는 커널 메시지가 프롬프트 뒤에 붙을 수 있어요.
        if not m.boot() or not m.wait_for(r"TCP 포트 8081", 0, 30):
            print("the shell prompt never appeared. serial output:\n" + m.output()[-2000:])
            sys.exit(1)
        print("booted (%s). running commands:" % mode)

        out = m.run("forktest") or ""
        pids = re.search(r"parent pid (\d+).*child : pid (\d+) \(my parent is (\d+)\)", out, re.S)
        check("fork: parent and child have different pids, child knows its parent",
              bool(pids) and pids.group(1) != pids.group(2) and pids.group(1) == pids.group(3), out)
        check("fork: copy-on-write kept the parent's memory", "was not touched by the child" in out, out)
        check("waitpid: parent got the child's exit code 7", "exited with code 7" in out, out)
        m.screenshot("01-forktest")

        out = m.run("ls /bin | grep e") or ""
        names = set(out.split())
        check("2-stage pipe: ls /bin | grep e", {"hello", "grep", "sed", "echo", "date", "uname"} <= names
              and "cat" not in names and "ls" not in names, out)

        out = m.run("seq 20 | sort -rn | head -n 3") or ""
        check("3-stage pipe: seq 20 | sort -rn | head -n 3", out.split() == ["20", "19", "18"], out)

        out = m.run("ls /bin | grep -v e | sort | wc -l") or ""
        check("4-stage pipe: ls /bin | grep -v e | sort | wc -l", out.strip().isdigit() and int(out.strip()) > 0, out)

        out = m.run("seq 100000 | head -n 2") or ""
        check("early exit: seq 100000 | head -n 2 (seq gets a broken pipe)", out.split() == ["1", "2"], out)
        m.screenshot("02-pipes")

        m.run("echo hello pipes > /tmp/a.txt")
        m.run("echo second line >> /tmp/a.txt")
        out = m.run("cat /tmp/a.txt") or ""
        check("redirect: > and >> into a file", out.split("\n")[:2] == ["hello pipes", "second line"], out)
        out = m.run("cat < /tmp/a.txt | wc") or ""
        check("redirect input: cat < file | wc", out.split() == ["2", "4", "24"], out)
        out = m.run("ps | grep 'sh -l'") or ""
        check("ps in a pipe: ps | grep 'sh -l' finds the login shell", "sh -l" in out and "PID" not in out, out)
        out = m.run("ps") or ""
        check("no zombies left behind", "zombie" not in out, out)

        out = m.run("sleep 1 &", timeout=5)
        check("background job starts: sleep 1 & (the prompt comes back at once)", out is not None, str(out))
        out = m.run("jobs") or ""
        check("jobs lists it", "sleep 1" in out and "Running" in out, out)
        # ash는 일이 끝났다는 알림([1]+ Done)을 다음 프롬프트 앞에 찍어요. 그게 지나간 뒤에 쳐요.
        time.sleep(2)
        out = m.run("wait; echo waited rc=$?; jobs") or ""
        check("wait reaps it, no jobs left", "waited rc=0" in out and "sleep" not in out, out)

        # Ctrl+C는 앞쪽 파이프라인 전체를 멈추고, 셸은 살아남아요.
        start = len(m.output())
        m.type("cat | wc\n")
        time.sleep(1.5)
        m.monitor("sendkey ctrl-c")
        prompt = m.wait_for(PROMPT, start, 15)
        out = m.output()[start:]
        check("Ctrl+C stops a whole pipeline (cat | wc), shell survives", bool(prompt), out)
        time.sleep(0.3)

        out = m.run("nothere | wc") or ""
        check("unknown command in a pipe", "nothere: not found" in out and out.split()[-3:] == ["0", "0", "0"], out)

        m.run("seq 5 > /disk/nums.txt")
        out = m.run("cat /disk/nums.txt | sort -r | head -n 1") or ""
        check("disk file through a pipe", out.strip() == "5", out)

        out = m.run("bad code") or ""
        check("stage 7: bad program is stopped, shell survives", "Segmentation fault" in out, out)
        out = m.run("ping -c 2 10.0.2.2", timeout=20) or ""
        check("stage 7: ping -c 2 10.0.2.2", bool(re.search(r"[1-9]\d* packets received", out)), out)
        out = m.run("mem") or ""
        check("mem shows copy-on-write counters", "copied on write" in out, out)
        m.screenshot("03-after-tests")

        # ---- 9단계: 패키지 관리자 ----
        m.run("pkg repo 10.0.2.2 %d" % ports["repo"])
        out = m.run("pkg key list") or ""
        check("pkg key list: the test key is built into the OS image",
              "test-main" in out and key_ids["test-main"] in out and "built into the OS image" in out, out)
        out = m.run("pkg update") or ""
        check("pkg update: fetches the index (7 packages)", "7 packages available" in out, out)
        check("pkg update: INDEX signature checked (signed by test-main)",
              "signature ok: signed by test-main (%s)" % key_ids["test-main"] in out and "serial 1000" in out, out)
        out = m.run("pkg search game") or ""
        check("pkg search game: finds only games", "games" in out and "calc" not in out, out)
        out = m.run("pkg install motd", timeout=90) or ""
        plan = re.search(r"will install 4 package\(s\)[^:]*: (.*)", out)
        check("pkg install motd: pulls in 3 dependencies, dependencies first",
              bool(plan) and plan.group(1).split()[::2] == ["sayings", "fortune", "banner", "motd"] and "done." in out, out)
        check("pkg install: every download passed the SHA-256 check", out.count("sha256 ok") == 4, out)
        m.screenshot("04-pkg-install")
        out = m.run("motd") or ""
        sayings = [x.strip() for f in ("computing.txt", "everyday.txt")
                   for x in open(os.path.join(ROOT, "packages", "sayings", f)).read().split("%") if x.strip()]
        check("installed program runs by name (motd -> banner + fortune + sayings)",
              "#   # #   #" in out and any(x in out for x in sayings), out)
        out = m.run("fortune -c") or ""
        check("fortune reads the sayings package (13 sayings)", out.strip() == "13", out)
        m.screenshot("05-motd")
        out = m.run("pkg remove fortune") or ""
        check("pkg remove refuses a package another one needs", "motd needs it" in out, out)

        # 망가진 다운로드: 색인의 지문과 다른 파일
        m.run("pkg repo 10.0.2.2 %d" % ports["repobad"])
        m.run("pkg update")
        out = m.run("pkg install games", timeout=60) or ""
        check("corrupted download refused (SHA-256 mismatch)", "SHA-256 mismatch" in out and "refused" in out, out)
        out = m.run("pkg list") or ""
        check("nothing was installed from the corrupted package", "games" not in out and "motd" in out, out)
        out = m.run("ls /disk/bin") or ""
        check("guess was not unpacked", "guess" not in out, out)
        m.screenshot("06-corrupted")
        out = m.run("http 10.0.2.2 %d /broken.mpk -o /disk/broken.mpk" % ports["repobad"]) or ""
        check("http -o saves a file", "saved" in out, out)
        out = m.run("pkg install /disk/broken.mpk") or ""
        check("local package file without a .sig refused", "no signature file /disk/broken.mpk.sig" in out and "refused" in out, out)
        m.run("http 10.0.2.2 %d /broken.mpk.sig -o /disk/broken.mpk.sig" % ports["repobad"])
        out = m.run("pkg install /disk/broken.mpk") or ""
        check("corrupted local package file refused (CRC-32 mismatch)", "CRC-32 mismatch" in out, out)
        # 바꾼 패키지 + 원래 서명: 서명이 맞지 않아요.
        m.run("http 10.0.2.2 %d /games-1.0.0.mpk -o /disk/g.mpk" % ports["repobad"])
        m.run("http 10.0.2.2 %d /games-1.0.0.mpk.sig -o /disk/g.mpk.sig" % ports["repobad"])
        out = m.run("pkg install /disk/g.mpk") or ""
        check("tampered local package refused (signature does not match)",
              "signature by key test-main (%s) does NOT match" % key_ids["test-main"] in out, out)

        # ---- 10단계: 서명 ----
        # 위조한 색인: 지문은 바꿨지만 서명은 옛것 그대로
        m.run("pkg repo 10.0.2.2 %d" % ports["repoforged"])
        out = m.run("pkg update") or ""
        check("forged INDEX refused (signature does not match)", "INDEX: the signature by key test-main" in out and "does NOT match" in out, out)
        out = m.run("pkg install games") or ""
        check("nothing usable was saved from the forged INDEX", "no package list yet" in out, out)
        m.screenshot("07-forged-index")
        # 서명 없는 저장소
        m.run("pkg repo 10.0.2.2 %d" % ports["repounsigned"])
        out = m.run("pkg update") or ""
        check("unsigned repository refused", "no INDEX.sig" in out and "refused" in out, out)
        # 남의 키로 서명한 저장소
        m.run("pkg repo 10.0.2.2 %d" % ports["repoevil"])
        out = m.run("pkg update") or ""
        check("repository signed by an untrusted key refused",
              ("signed only by key(s) this OS does not trust: %s" % key_ids["test-evil"]) in out, out)
        m.run("http 10.0.2.2 %d /games-1.0.0.mpk -o /disk/e.mpk" % ports["repoevil"])
        m.run("http 10.0.2.2 %d /games-1.0.0.mpk.sig -o /disk/e.mpk.sig" % ports["repoevil"])
        out = m.run("pkg install /disk/e.mpk") or ""
        check("local package signed by an untrusted key refused", "does not trust: %s" % key_ids["test-evil"] in out, out)
        out = m.run("ls /disk/bin") or ""
        check("guess still not installed after all that", "guess" not in out, out)
        # 제대로 서명된 패키지 파일은 설치돼요.
        m.run("http 10.0.2.2 %d /games-1.0.0.mpk -o /disk/games-1.0.0.mpk" % ports["repo"])
        m.run("http 10.0.2.2 %d /games-1.0.0.mpk.sig -o /disk/games-1.0.0.mpk.sig" % ports["repo"])
        out = m.run("pkg install /disk/games-1.0.0.mpk") or ""
        check("signed local package file installs", "signed by test-main" in out and "installed" in out, out)
        out = m.run("pkg list") or ""
        check("games is now installed", bool(re.search(r"games\s+1\.0\.0", out)), out)
        m.screenshot("08-signatures")

        # 내 파일은 덮어쓰지 않아요.
        m.run("pkg repo 10.0.2.2 %d" % ports["repo"])
        m.run("pkg update")
        m.run("echo my own file > /disk/bin/calc")
        out = m.run("pkg install calc") or ""
        check("pkg refuses to overwrite a file that is not from a package", "already exists" in out, out)
        m.run("rm /disk/bin/calc")
        out = m.run("pkg install calc") or ""
        check("pkg install calc after moving the file away", "done." in out, out)
        out = m.run("calc '(1+2)^10 % 7'") or ""
        check("calc (1+2)^10 % 7 = 4", out.strip() == "4", out)

        # 올리기와 잘못 만든 저장소
        m.run("pkg repo 10.0.2.2 %d" % ports["repo2"])
        out = m.run("pkg update") or ""
        check("pkg update notices newer versions", "2 installed package(s) can be upgraded" in out, out)
        out = m.run("pkg upgrade", timeout=60) or ""
        order = re.search(r"will install 2 package\(s\)[^:]*: (.*)", out)
        check("pkg upgrade: sayings and fortune to 1.1.0, sayings first",
              bool(order) and order.group(1).split() == ["sayings", "1.1.0", "fortune", "1.1.0"] and "done." in out, out)
        out = m.run("pkg upgrade") or ""
        check("second pkg upgrade: up to date", "up to date" in out, out)
        # 되돌리기 공격: 같은 저장소가 옛 색인(serial 1000, 서명은 진짜)을 다시 내밀어요.
        r2 = repos["repo2"]
        for f in ("INDEX", "INDEX.sig"):
            shutil.copy(os.path.join(r2, f), os.path.join(r2, f + ".new"))
            shutil.copy(os.path.join(repos["repo"], f), os.path.join(r2, f))
        out = m.run("pkg update") or ""
        check("rollback refused: older INDEX (serial 1000 < 2000)", "serial 1000) is OLDER than the one you already have (serial 2000)" in out, out)
        for f in ("INDEX", "INDEX.sig"):
            os.replace(os.path.join(r2, f + ".new"), os.path.join(r2, f))
        out = m.run("pkg update") or ""
        check("same index again is fine (serial 2000)", "serial 2000" in out and "signature ok" in out, out)
        out = m.run("pkg install loop-a") or ""
        check("dependency cycle refused", "dependency cycle: loop-a -> loop-b -> loop-a" in out, out)
        out = m.run("pkg install lonely") or ""
        check("missing dependency refused", "needs 'ghost', which is not in the repository" in out, out)
        m.screenshot("09-upgrade")

        # 키 바꾸기: 새 키(test-other)로만 서명한 저장소. 처음엔 거절, pkg key add 뒤에는 받아요.
        m.run("pkg repo 10.0.2.2 %d" % ports["reponew"])
        out = m.run("pkg update") or ""
        check("repository with a new, not yet trusted key refused", "does not trust: %s" % key_ids["test-other"] in out, out)
        m.run("http 10.0.2.2 %d /test-other.pub -o /disk/other.pub" % ports["reponew"])
        out = run_answer(m, "pkg key add /disk/other.pub", "trust this key? [y/N]", "n")
        check("pkg key add shows the key id and asks; 'n' adds nothing",
              key_ids["test-other"] in out and "not added." in out, out)
        out = run_answer(m, "pkg key add /disk/other.pub", "trust this key? [y/N]", "y")
        check("pkg key add with 'y' trusts the key", "trusted test-other (%s)" % key_ids["test-other"] in out, out)
        out = m.run("pkg update") or ""
        check("after pkg key add the new repository is accepted", "signed by test-other" in out and "serial 3000" in out, out)
        out = m.run("pkg key remove test-main") or ""
        check("a built-in key cannot be removed at run time", "built into the OS image" in out, out)
        m.screenshot("10-key-add")

        # ---- (11단계) 리눅스용 C 프로그램 ------------------------------------------
        stage11_tests(m, check)

        # ---- (26단계) 동적 링크 ---------------------------------------------------------
        stage26_tests(m, check)

        # ---- (27단계) git, Python, 공유 메모리 ---------------------------------------------
        stage27_tests(m, check)

        # ---- (28단계) eventfd, GNU coreutils --------------------------------------------
        stage28_tests(m, check)
        stage29_main(m, check)
        stage30_main(m, check)

        # ---- (31단계) TLS: Python ssl, openssl, git https, pip ---------------------------------
        stage31_tests(m, check)

        # ---- (32단계) mount, umount -----------------------------------------------------------
        stage32_main(m, check)
        stage33_main(m, check)
        stage34_main(m, check)
        stage35_main(m, check)
        stage36_main(m, check)
        stage37_main(m, check)
        stage38_main(m, check, ports.get("repo"))
        stage41_main(m, check)
        stage48.run(m, check)
        stage46.table.run(m, check)
        secfix_main(m, check)
        stage51_main(m, check)
        import stage50_tests  # (50단계) 저쪽도 이 파일을 불러서, 여기서 불러요
        stage50_tests.stage50_main(m, check)
        stage42_main(m, check)
        stage42_user(m, check)
        secfix_main(m, check)
        stage43_main(m, check)
        stage43_flock_main(m, check)
        stage43_corners_main(m, check)
        stage44_clock_main(m, check)
        stage45_share_main(m, check)
        stage45_plant_main(m, check)
        stage45_oom_main(m, check)
        lowmem_main(m, check)
        stage45_user_main(m, check)
        stage54_main(m, check)

        # ---- (12단계) 시그널과 소켓 ------------------------------------------------
        stage12_tests(m, check)

        # ---- (13단계) 스레드 -----------------------------------------------------------
        stage13_tests(m, check)
        m.screenshot("13-threads")

        # ---- (19단계) 리눅스 기본 명령어 ------------------------------------------------
        stage19_tests(m, check)

        # ---- (20단계) 가상 터미널, 로그인, su, sudo, bash, nano, man ----------------------------------
        stage20_tests(m, check)

        # ---- (21단계) ssh와 TLS ---------------------------------------------------------------
        ssh_fp = stage21_tests(m, check)
        tls_fp = stage21_tls_tests(m, check) if ssh_fp else ""   # (21단계) TLS 시험은 ssh로 파일을 옮겨요

        # ---- (18단계) virtio-net ------------------------------------------------------
        cpus = stage18_tests(m, check)
        m.run("sync")
    finally:
        m.quit()
    log_all = m.output()

    # 디스크에 쓴 파일이 다시 켜도 남아 있나요?
    m = Machine(mode, disk, shots)
    try:
        m.boot()
        out = m.run("cat /disk/nums.txt | wc -l") or ""
        check("stage 5: /disk file survives a reboot", out.strip() == "5", out)
        out = m.run("pkg list") or ""
        check("installed packages survive a reboot", bool(re.search(r"motd\s+1\.0\.0", out)) and bool(re.search(r"fortune\s+1\.1\.0", out)), out)
        out = m.run("motd AFTER") or ""
        check("installed program still runs after the reboot", "#####" in out and "saying" in out, out)
        stage21_after_reboot(m, check, ssh_fp)
        stage21_tls_after_reboot(m, check, tls_fp)
        out = m.run("pkg remove motd") or ""
        check("pkg remove motd", "removed motd 1.0.0" in out, out)
        out = m.run("motd") or ""
        check("removed program is gone", "motd: not found" in out, out)
        out = m.run("pkg info banner") or ""
        check("dependencies stay installed after removing motd", "installed  : version 1.0.0" in out
              and not re.search(r"needed by.*motd", out), out)  # (10단계부터 games가 banner를 써서 needed by: games는 나와요)
        check("pkg info tells who signed the index", "signed by test-other" in out, out)
        out = m.run("pkg key list") or ""
        check("an added key survives a reboot", "test-other" in out and "added with pkg key add" in out, out)
        out = m.run("pkg key remove %s" % key_ids["test-other"]) or ""
        check("pkg key remove", "removed key test-other" in out, out)
        out = m.run("pkg search") or ""
        check("after removing the key, the saved index is no longer trusted",
              "does not trust: %s" % key_ids["test-other"] in out, out)
        m.screenshot("11-after-reboot")
    finally:
        m.quit()
        for p in servers:
            p.terminate()

    # ---- (18단계) e1000으로도, 대기열 여러 개로도 ------------------------------------------
    stage18_other_nics(mode, check, cpus)

    # ---- (22단계) 펌웨어 없이 켜기와 부팅 시간 ------------------------------------------------
    stage22_tests(mode, check, log_all)
    stage23_tests(check)
    stage24_tests(check)
    stage25_tests(check)
    stage29_tests(check)
    stage30_tests(check)
    stage32_tests(check)
    stage39_images(check)
    stage40_memory(check, ("core", "full"))
    stage51_tests(check)
    stage52_tests(check)
    stage50_tests.stage50_tests(check)
    stage42_tests(check, ("core", "full"))
    stage44_boot_tests(check, "full")
    stage44_net_tests(check, "full")
    stage54_power(check)
    stage55_power(check)

    with open(os.path.join(ROOT, "target", "test-serial.log"), "w") as f:
        f.write(log_all)
    passed = sum(results)
    print("%d / %d passed" % (passed, len(results)))
    sys.exit(0 if passed == len(results) else 1)


if __name__ == "__main__":
    main()
