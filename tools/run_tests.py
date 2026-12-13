#!/usr/bin/env python3
"""9단계 자동 부팅 테스트 (8단계까지의 21개 + 패키지 관리자).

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
"""

import os
import re
import socket
import subprocess
import sys
import threading
import time
import atexit
import codecs
import shutil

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

    def output(self):
        with self.lock:
            return re.sub(r"\x1b?\[\d+(;\d+)*m", "", self.log)  # 색깔 코드 빼기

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

    def run(self, command, timeout=30):
        """명령을 치고 다음 프롬프트까지 기다려서, 그 사이의 출력을 돌려줘요.
        커널의 진행 메시지([proc], [sched] ...)는 빼고 돌려줘요."""
        start = len(self.output())
        self.type(command + "\n")
        # 키보드 메아리는 화면에만 찍히고 시리얼에는 안 와요. 그래서 친 뒤의 출력은 곧바로 결과예요.
        body_start = start
        m = self.wait_for(r"my_os:[^\n]*\$ ", body_start, timeout)
        if m is None:
            return None
        time.sleep(0.2)  # 프롬프트 뒤에 늦게 오는 커널 메시지를 기다려요(다음 명령에 섞이지 않게).
        body = self.output()[body_start: body_start + m.start()].replace("\r", "")
        lines = [l for l in body.split("\n") if not re.match(r"^\[[a-z]+\]", l)]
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


def make_test_repos():
    """(9단계) 시험용 저장소 세 개를 만들어요. 돌려주는 값: {이름: 폴더}"""
    tool = [sys.executable, os.path.join(ROOT, "tools", "pkgtool.py")]
    quiet = dict(cwd=ROOT, check=True, stdout=subprocess.DEVNULL)
    repos = {k: os.path.join(ROOT, "target", "test-" + k) for k in ("repo", "repo2", "repobad")}
    for d in repos.values():
        shutil.rmtree(d, ignore_errors=True)
    subprocess.run(tool + ["all", "--out", repos["repo"]], **quiet)
    # repo2: 1.1.0으로 올린 sayings, fortune + 잘못 만든 패키지들
    shutil.copytree(repos["repo"], repos["repo2"])
    subprocess.run(tool + ["build", "packages/sayings", "packages/fortune", "--version", "1.1.0", "--out", repos["repo2"]], **quiet)
    recipes = os.path.join(ROOT, "target", "test-recipes")
    shutil.rmtree(recipes, ignore_errors=True)
    for name, deps in (("loop-a", "loop-b"), ("loop-b", "loop-a"), ("lonely", "ghost")):
        os.makedirs(os.path.join(recipes, name))
        with open(os.path.join(recipes, name, "note.txt"), "w") as f:
            f.write("test file of %s\n" % name)
        with open(os.path.join(recipes, name, "package.txt"), "w") as f:
            f.write("name: %s\nversion: 1.0\ndescription: broken on purpose\ndepends: %s\nfile: share/%s.txt <- note.txt\n" % (name, deps, name))
        subprocess.run(tool + ["build", os.path.join(recipes, name), "--out", repos["repo2"]], **quiet)
    subprocess.run(tool + ["index", repos["repo2"]], **quiet)
    # repobad: games 패키지 한가운데 한 바이트를 뒤집어요. 색인(INDEX)은 원래 파일의 지문 그대로예요.
    shutil.copytree(repos["repo"], repos["repobad"])
    bad = os.path.join(repos["repobad"], "games-1.0.0.mpk")
    data = bytearray(open(bad, "rb").read())
    data[len(data) // 2] ^= 0x01
    open(bad, "wb").write(data)
    shutil.copy(bad, os.path.join(repos["repobad"], "broken.mpk"))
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


def main():
    argv = sys.argv[1:]
    shots = None
    if "--shots" in argv:
        i = argv.index("--shots")
        shots = os.path.abspath(argv[i + 1])
        del argv[i:i + 2]
    mode = argv[0] if argv else "bios"

    print("building...")
    subprocess.run(["cargo", "build", "-q"], cwd=ROOT, check=True)
    disk = os.path.join(ROOT, "target", "test-disk.img")
    if os.path.exists(disk):
        os.remove(disk)
    repos = make_test_repos()
    ports, servers = start_servers(repos)

    results = []

    def check(name, ok, detail=""):
        results.append(ok)
        print("  [%s] %s%s" % ("PASS" if ok else "FAIL", name, "" if ok else "\n        " + detail.replace("\n", "\n        ")))

    m = Machine(mode, disk, shots)
    try:
        if not m.wait_for(r"my_os:[^\n]*\$ $", 0, 90):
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
        check("2-stage pipe: ls /bin | grep e", {"shell", "hello", "head", "grep", "seq"} <= names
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
        out = m.run("ps | grep shell") or ""
        check("built-in in a pipe: ps | grep shell", "shell" in out and "PID" not in out, out)
        out = m.run("ps") or ""
        check("no zombies left behind", "zombie" not in out, out)

        out = m.run("sleep 1 &") or ""
        job = re.search(r"\[(\d+)\] sleep 1", out)
        check("background job starts: sleep 1 &", bool(job), out)
        out = m.run("jobs") or ""
        check("jobs lists it", "sleep 1" in out, out)
        out = m.run("wait") or ""
        check("wait reaps it and reports done", bool(job) and ("[%s] done" % job.group(1)) in out, out)

        # Ctrl+C는 앞쪽 파이프라인 전체를 멈추고, 셸은 살아남아요.
        start = len(m.output())
        m.type("cat | wc\n")
        time.sleep(1.5)
        m.monitor("sendkey ctrl-c")
        prompt = m.wait_for(r"my_os:[^\n]*\$ ", start, 15)
        out = m.output()[start:]
        check("Ctrl+C stops a whole pipeline (cat | wc), shell survives", bool(prompt) and "Ctrl+C" in out, out)
        time.sleep(0.3)

        out = m.run("nothere | wc") or ""
        check("unknown command in a pipe", "nothere: command not found" in out and out.split()[-3:] == ["0", "0", "0"], out)

        m.run("seq 5 > /disk/nums.txt")
        out = m.run("cat /disk/nums.txt | sort -r | head -n 1") or ""
        check("disk file through a pipe", out.strip() == "5", out)

        out = m.run("bad code") or ""
        check("stage 7: bad program is stopped, shell survives", "exited with code" in out, out)
        out = m.run("ping 10.0.2.2 2", timeout=20) or ""
        check("stage 7: ping 10.0.2.2", bool(re.search(r"[1-9]\d* received", out)), out)
        out = m.run("mem") or ""
        check("mem shows copy-on-write counters", "copied on write" in out, out)
        m.screenshot("03-after-tests")

        # ---- 9단계: 패키지 관리자 ----
        m.run("pkg repo 10.0.2.2 %d" % ports["repo"])
        out = m.run("pkg update") or ""
        check("pkg update: fetches the index (7 packages)", "7 packages available" in out, out)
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
        check("corrupted local package file refused (CRC-32 mismatch)", "CRC-32 mismatch" in out, out)

        # 내 파일은 덮어쓰지 않아요.
        m.run("pkg repo 10.0.2.2 %d" % ports["repo"])
        m.run("pkg update")
        m.run("echo my own file > /disk/bin/calc")
        out = m.run("pkg install calc") or ""
        check("pkg refuses to overwrite a file that is not from a package", "already exists" in out, out)
        m.run("rm /disk/bin/calc")
        out = m.run("pkg install calc") or ""
        check("pkg install calc after moving the file away", "done." in out, out)
        out = m.run("calc (1+2)^10 % 7") or ""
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
        out = m.run("pkg install loop-a") or ""
        check("dependency cycle refused", "dependency cycle: loop-a -> loop-b -> loop-a" in out, out)
        out = m.run("pkg install lonely") or ""
        check("missing dependency refused", "needs 'ghost', which is not in the repository" in out, out)
        m.screenshot("07-upgrade")
        m.run("sync")
    finally:
        m.quit()
    log_all = m.output()

    # 디스크에 쓴 파일이 다시 켜도 남아 있나요?
    m = Machine(mode, disk, shots)
    try:
        m.wait_for(r"my_os:[^\n]*\$ $", 0, 90)
        out = m.run("cat /disk/nums.txt | wc -l") or ""
        check("stage 5: /disk file survives a reboot", out.strip() == "5", out)
        out = m.run("pkg list") or ""
        check("installed packages survive a reboot", bool(re.search(r"motd\s+1\.0\.0", out)) and bool(re.search(r"fortune\s+1\.1\.0", out)), out)
        out = m.run("motd AFTER") or ""
        check("installed program still runs after the reboot", "#####" in out and "saying" in out, out)
        out = m.run("pkg remove motd") or ""
        check("pkg remove motd", "removed motd 1.0.0" in out, out)
        out = m.run("motd") or ""
        check("removed program is gone", "command not found" in out, out)
        out = m.run("pkg info banner") or ""
        check("dependencies stay installed after removing motd", "installed  : version 1.0.0" in out and "needed by" not in out, out)
        m.screenshot("08-after-reboot")
    finally:
        m.quit()
        for p in servers:
            p.terminate()

    with open(os.path.join(ROOT, "target", "test-serial.log"), "w") as f:
        f.write(log_all)
    passed = sum(results)
    print("%d / %d passed" % (passed, len(results)))
    sys.exit(0 if passed == len(results) else 1)


if __name__ == "__main__":
    main()
