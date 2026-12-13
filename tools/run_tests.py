#!/usr/bin/env python3
"""8단계 자동 부팅 테스트.

QEMU를 화면 없이 띄우고, QEMU 모니터의 sendkey로 셸에 명령을 "타이핑"한 뒤,
시리얼 포트(커널이 화면 글자를 시리얼로도 보내요)에 찍힌 결과를 확인해요.

    python3 tools/run_tests.py            # BIOS로 부팅해서 테스트
    python3 tools/run_tests.py uefi       # UEFI로 부팅해서 테스트
    python3 tools/run_tests.py --shots DIR   # 중간중간 화면 사진(PNG)도 DIR에 저장

필요한 것: QEMU, (uefi면) OVMF, 파이썬 3. 사진을 저장하려면 Pillow(pip install pillow).
테스트용 데이터 디스크는 target/test-disk.img를 새로 만들어 써요(내 disk.img는 건드리지 않아요).
"""

import os
import re
import socket
import subprocess
import sys
import threading
import time
import codecs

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
    finally:
        m.quit()

    with open(os.path.join(ROOT, "target", "test-serial.log"), "w") as f:
        f.write(log_all)
    passed = sum(results)
    print("%d / %d passed" % (passed, len(results)))
    sys.exit(0 if passed == len(results) else 1)


if __name__ == "__main__":
    main()
