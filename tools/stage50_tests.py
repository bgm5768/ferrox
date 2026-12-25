#!/usr/bin/env python3
"""(50단계) 명령 단위 되돌리기(undo) 시험.

    python3 tools/stage50_tests.py [ram|disk|core]...     시험판을 빌드하고 그 microvm만 켜서 돌려요(기본: 셋 다)
        -k 이름     이름이 맞는 상황만(정규식. 예: -k conflict). 이때는 재부팅·fuzz는 빼요
        --fuzz 초   아무 일이나 하는 시험의 길이(기본 12초씩)      --seed 번호   그 씨앗으로 다시
        --no-build  빌드 건너뛰기       --fake  커널 대신 cp -a로(시험 자체를 시험할 때)

run_tests.py는 세 곳에서 불러요.
    stage50_main(m, check)   켜져 있는 큰 시험 기계(bios·uefi·pvh, 전체판)에서 1분 남짓
    stage50_tests(check)     microvm 두 대: 루트가 램디스크인 것, 루트가 디스크인 것. 재부팅과 디스크 검사까지
    core50(m, check)         핵심판(ash, busybox rm)에서 몇 가지

Ferrox 안에서 도는 쪽은 tools/stage50_guest.py예요(상황 목록도 거기 있어요). 콘솔로 글자를 넣는 건 느리고 가끔
깨져서, 파일은 이 컴퓨터의 작은 웹 서버에서 wget으로 받게 하고 결과는 crc로 맞춰 봐요.
"""

import functools
import hashlib
import json
import http.server
import os
import re
import subprocess
import sys
import threading
import time
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import myfs_inspect
import run_tests as rt
import stage50_guest as guest

TARGET = os.path.join(rt.ROOT, "target")
GUEST = "/tmp/g50.pyc"      # 넣은 뒤 한 번만 바이트코드로 바꿔 둬요(TCG에서는 부를 때마다 몇 초씩 아껴요)
RESULT = "/tmp/g50.out"


# ---------------------------------------------------------------------------------------------
# 파일 넣기, 게스트 쪽 돌리기
# ---------------------------------------------------------------------------------------------

class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


_port = None


def web_port():
    """이 컴퓨터의 작은 웹 서버(한 번만 띄워요). 게스트에서는 10.0.2.2:포트."""
    global _port
    if _port is None:
        folder = os.path.join(TARGET, "test-stage50")
        os.makedirs(folder, exist_ok=True)
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=folder))
        server.daemon_threads = True
        threading.Thread(target=server.serve_forever, daemon=True).start()
        _port = server.server_address[1]
    return _port


def send(m, path, data):
    port, name = web_port(), os.path.basename(path)
    with open(os.path.join(TARGET, "test-stage50", name), "wb") as f:
        f.write(data)
    want = hashlib.sha256(data).hexdigest()
    for _ in range(3):
        out = m.run("wget -q -O %s http://10.0.2.2:%d/%s; sha256sum %s" % (path, port, name, path), 60) or ""
        if want in out:
            return True
        time.sleep(1)
    return rt.put_file(m, path, data)


def send_guest(m):
    with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "stage50_guest.py"), "rb") as f:
        if not send(m, "/tmp/g50.py", f.read()):
            return False
    out = m.run("python3 -c 'import py_compile as c; print(c.compile(\"/tmp/g50.py\", \"%s\"))'; rm /tmp/g50.py" % GUEST, 60) or ""
    return GUEST in out


def guest_run(m, args, timeout, fake=False):
    """게스트 프로그램을 돌리고 결과 줄을 {이름: 결과}로 돌려줘요. 화면에서 깨지면(crc가 달라요) 다시 읽어요."""
    if m.run("python3 -I %s %s%s > %s 2>&1" % (GUEST, args, " --fake" if fake else "", RESULT), timeout) is None:
        control(m, "c")     # 멈췄어요: 그때까지의 줄이라도 봐요.
        time.sleep(1)
    out = ""
    for _ in range(4):
        out = (m.run("cat %s" % RESULT, 60) or "").replace("\r", "")
        lines = [l for l in out.split("\n") if re.match(r"[a-z0-9-]+=", l)]
        end = re.search(r"^end50 (\d+) ([0-9a-f]{8})", out, re.M)
        if end and len(lines) == int(end.group(1)) and zlib.crc32("".join(l + "\n" for l in lines).encode()) == int(end.group(2), 16):
            break
    return {l.split("=", 1)[0]: l.split("=", 1)[1] for l in lines}, out


def slowest(results):
    took = sorted(((float(v[3:-1]), n) for n, v in results.items() if re.fullmatch(r"ok [\d.]+s", v)), reverse=True)
    return "%.0f s; slowest: %s" % (sum(t for t, _ in took), ", ".join("%s %.1f" % (n, t) for t, n in took[:6]))


def report(check, where, tags, only, results, out):
    """상황마다 check 하나. 결과 줄이 없으면(커널이 멈췄거나 프로그램이 죽었으면) 실패예요."""
    print("        (undo scenarios, %s: %s)" % (where, slowest(results)))
    if not results:
        print("        (no results: %s)" % out[-800:])
    for name, title, _fn in guest.selected(tags, only):
        got = results.get(name, "no result: " + out[-400:])
        skipped = got.startswith("skip")
        check("undo (%s): %s%s" % (where, title, " (skipped: %s)" % got[5:] if skipped else ""), got.startswith("ok") or skipped, "%s: %s" % (name, got))


def fuzz(m, check, where, base, seconds, seed=None, fake=False):
    seed = seed if seed is not None else int(time.time()) % 1_000_000
    results, out = guest_run(m, "fuzz %s %d %g" % (base, seed, seconds), seconds * 3 + 90, fake)
    got = results.get("fuzz", "no result: " + out[-600:])
    print("        (fuzz, %s: %s)" % (where, got[:200]))
    check("undo (%s): %g s of random file changes split into commands: undo, redo and undo to always give the exact old tree back" % (where, seconds),
          got.startswith("ok"), "seed %d: %s" % (seed, got))


def texts(check):
    """run_tests.py의 check는 자세한 글이 str이어야 해요. 목록이나 튜플도 넘길 수 있게 감싸요."""
    return lambda name, ok, detail="": check(name, bool(ok), detail if isinstance(detail, str) else str(detail))


def words(text):
    """줄바꿈과 열 맞춤 칸을 없앤 글. 셸의 일 알림("[1]+ Done ...")은 빼요."""
    return " ".join(" ".join(l for l in (text or "").split("\n") if not l.startswith("[")).split())


def control(m, letter):
    """Ctrl+글자"""
    if m.proc.stdin:        # microvm: 시리얼
        m.type(chr(ord(letter) - 96))
    else:
        m.monitor("sendkey ctrl-" + letter)


# ---------------------------------------------------------------------------------------------
# 프롬프트에 직접 치는 시험: 한 줄 = 명령 하나
# ---------------------------------------------------------------------------------------------

def typed_ash(m, check, short=False):
    """short: 큰 시험에서는 글자 하나에 20 ms씩 걸려서(sendkey) 가장 중요한 것만 쳐요."""
    out = m.run("cat /proc/self/undo") or ""
    check("undo (typed): the login shell records (mode on), not sealed", "mode\ton" in out and "sealed\t0" in out, out)
    for line in ("undo forget all", "mkdir /tmp/t5", "cd /tmp/t5", "echo 1 > a", "echo 2 > b; /bin/echo 3 > c", "seq 9 | tee d > e", "rm a d"):
        m.run(line)
    outs = [words(m.run("undo > /dev/null; ls")) for _ in range(3)]
    check("undo (typed): one typed line is one command (rm; a | tee b > c; cmd1; cmd2), repeating undo goes back line by line",
          outs == ["a b c d e", "a b c", "a"], outs)
    outs = [words(m.run("undo > /dev/null; ls | wc -l")), words(m.run("undo redo > /dev/null; ls")), words(m.run("undo redo > /dev/null; ls"))]
    check("undo (typed): echo 1 > a, done by the shell itself, is undone too; undo redo brings lines back one by one", outs == ["0", "a", "a b c"], outs)

    if not short:
        typed_more(m, check)
    m.run("cd /; rm -rf /tmp/t5")
    m.run("undo forget all")
    out = m.run("undo; echo rc=$?") or ""
    check("undo (typed): with an empty history undo says so and exits with 1", "nothing to undo" in out and "rc=1" in out, out)


def typed_more(m, check):
    # cat이 읽는 줄은 셸이 읽는 줄이 아니에요: 여러 줄을 넣어도 명령 하나.
    start = len(m.output())
    m.type("cat > typed; echo after > typed2\n")
    time.sleep(1)
    m.type("one\n")
    m.type("two\n")
    time.sleep(0.3)
    control(m, "d")
    m.wait_for(rt.PROMPT, start, 15)
    time.sleep(0.3)
    outs = [words(m.run("cat typed typed2")), words(m.run("undo > /dev/null; ls"))]
    check("undo (typed): lines typed into a program (cat > file) belong to the same command", outs == ["one two after", "a b c"], outs)
    m.run("(sleep 1; echo x > late) &")
    m.run("echo y > early")
    time.sleep(2)
    outs = [words(m.run("undo > /dev/null; ls")), words(m.run("undo > /dev/null; ls"))]
    check("undo (typed): what a background job writes later belongs to the line that started it", outs == ["a b c late", "a b c"], outs)
    m.run("mkdir gone")
    m.run("cd gone")
    outs = [words(m.run("undo")), words(m.run("undo redo; pwd")), words(m.run("cd ..; undo"))]
    check("undo (typed): undoing the mkdir of the directory the shell is in says to cd somewhere else, and only then",
          "cd somewhere else" in outs[0] and "else" not in outs[1] + outs[2] and outs[1].endswith("/tmp/t5/gone"), outs)
    m.run("touch -d 2001-01-01 a")
    out = words(m.run("undo"))
    check("undo (typed): owner, times and xattrs are called attributes, not mode", "1 file's attributes restored attrs /tmp/t5/a" in out, out)


def typed_nested(m, check):
    """기록하는 셸 안에서 그냥 `bash`: 그 안에서도 친 줄 하나가 명령 하나여야 해요(통째로 "bash" 하나면 undo 한 번에 다 날아가요)."""
    for line in ("mkdir /tmp/n5; cd /tmp/n5", "echo 1 > a", "bash", "echo 2 > b", "rm a b"):
        m.run(line, 30)
    outs = [words(m.run("undo > /dev/null; ls")), words(m.run("undo > /dev/null; ls"))]
    m.run("exit")
    outs += [words(m.run("undo > /dev/null; ls | wc -l"))]
    check("undo (typed): in a plain bash started inside, one line is still one command; after exit undo goes on with the outer shell's",
          outs[0].endswith("a b") and outs[1].endswith("a") and outs[2].endswith("0"), outs)
    m.run("echo 1 > a")
    out = words(m.run("rm a; undo | head -n 1; ls"))
    check("undo (typed): rm x; undo | head on one line brings x back", "undid command" in out and out.endswith("a"), out)
    m.run("cd /; rm -rf /tmp/n5")


def typed_bash(m, check):
    """로그인 셸로 쓰는 bash(줄 편집기가 글자를 하나씩 읽어요)"""
    m.run("bash -l", 30)
    outs = [m.run("echo $0; cat /proc/self/undo") or ""]
    for line in ("mkdir /tmp/b5; cd /tmp/b5", "echo 1 > a", "echo 2 > b; rm a"):
        m.run(line)
    outs += [words(m.run("undo > /dev/null; ls")), words(m.run("undo > /dev/null; ls | wc -l"))]
    check("undo (typed): the same in bash (one line is one command although readline reads key by key)",
          "bash" in outs[0] and "mode\ton" in outs[0] and outs[1].endswith("a") and outs[2].endswith("0"), outs)
    m.run("cd /; rm -rf /tmp/b5")
    m.run("exit")


# ---------------------------------------------------------------------------------------------
# 큰 시험(run_tests.py)의 켜져 있는 기계에서
# ---------------------------------------------------------------------------------------------

def stage50_main(m, check, fake=False):
    began, check = time.time(), texts(check)
    if not send_guest(m):
        check("undo: the test program reaches the guest", False, "wget and put_file failed")
        return
    if not fake:
        typed_ash(m, check, short=True)
    try:
        tags = ["main", "!ondisk"]
        results, out = guest_run(m, "run /tmp/u50 --install " + " ".join("-t " + t for t in tags), 400, fake)
        report(check, "RAM", tags, None, results, out)
        # 디스크: 파일 시스템을 타는 것만 골라 한꺼번에(stage50_tests가 디스크에서도 하나하나 다 봐요).
        tags = ["main", "disk", "!ram"]
        want = guest.selected(tags)
        results, out = guest_run(m, "run /disk/u50 --remove " + " ".join("-t " + t for t in tags), 300, fake)
        bad = ["%s: %s" % (n, results.get(n, "no result")) for n, _t, _f in want if not results.get(n, "").startswith(("ok", "skip"))]
        print("        (undo scenarios, /disk: %s)" % slowest(results))
        check("undo (/disk): the same on the disk file system, and forget all gives every block back (%d scenarios)" % len(want), not bad,
              "\n".join(bad) + "\n" + out[-300:])
        fuzz(m, check, "RAM", "/tmp/u50", 3, fake=fake)
        fuzz(m, check, "/disk", "/disk/u50", 2, fake=fake)
    finally:
        m.run("cd /; rm -rf /tmp/u50 /disk/u50 /tmp/g50*", 60)
        m.run("undo forget all")
    print("        (undo tests: %.0f s)" % (time.time() - began))


# ---------------------------------------------------------------------------------------------
# 핵심판: 파이썬도 coreutils도 bash도 없어요
# ---------------------------------------------------------------------------------------------

CORE_SCRIPT = br"""# sh c50 make|snap DIR|each
case $1 in
make)
  rm -rf /tmp/c5; mkdir -p /tmp/c5/t/sub/empty "/tmp/c5/t/two words"; cd /tmp/c5/t
  echo one > one; seq 200000 > big; echo k > "two words/k"; ln -s one link; ln one hard; mkfifo pipe; chmod 600 one; chown 1000:1000 big
  touch -d '2020-01-02 03:04:05' one big sub/empty .;;
snap)
  cd $2 && find . | sort | while IFS= read -r p; do
    [ -d "$p" ] && s=dir || s=$(stat -c %s "$p")
    stat -c "%n %f %u %g %h %Y $s" "$p"
    [ -f "$p" ] && md5sum < "$p"
  done;;
each)
  cd /tmp/c5
  echo 1 > f
  undo run -v -- sh -c 'echo 2 > f; echo n > n; exit 3' 2> id; echo run=$?
  a=$(sed -n 's/^undo: command \([0-9]*\)$/\1/p' id)
  undo run -v -- sh -c 'echo 3 >> f' 2> id2
  b=$(sed -n 's/^undo: command \([0-9]*\)$/\1/p' id2)
  undo $a > out 2>&1; echo conflict=$? $(grep -c "command $b" out) $(cat f)
  undo to $a > out 2>&1; echo to=$? $(cat f) $(ls n 2>/dev/null)
  undo demo > out 2>&1; echo demo=$?
  undo each -- sh -c 'undo forget all; echo forget=$?; undo limit ram=1; echo limit=$?' 2> /dev/null
  echo r > rootfile; chmod 666 rootfile
  undo run -v -- sh -c 'echo changed > rootfile' 2> id3
  c=$(sed -n 's/^undo: command \([0-9]*\)$/\1/p' id3)
  su user -c "undo $c; echo user=\$?" 2> /dev/null; cat rootfile;;
esac
"""


def core50(m, check):
    """핵심판(ash, busybox)에서: rm -rf, 셸이 직접 하는 일, 부딪힘·봉하기·남의 명령."""
    check = texts(check)
    if not send(m, "/tmp/c50", CORE_SCRIPT):
        check("core undo: the test script reaches the guest", False, "wget and put_file failed")
        return
    m.run("sh /tmp/c50 make", 60)
    m.run("sh /tmp/c50 snap /tmp/c5 > /tmp/s1", 60)
    m.run("cd /tmp/c5")
    m.run("rm -rf t")
    out = m.run("ls | wc -l; undo; sh /tmp/c50 snap /tmp/c5 > /tmp/s2; cmp /tmp/s1 /tmp/s2 && echo same50; diff /tmp/s1 /tmp/s2 | head -n 8", 60) or ""
    check("core undo: busybox rm -rf of a tree comes back exactly (content, modes, owners, links, times)",
          out.lstrip().startswith("0") and "undid command" in out and "same50" in out, out)
    m.run("echo 1 > x; echo 1 > y")
    m.run("echo 2 > x; echo 2 >> y; mkdir z")
    outs = [words(m.run("undo > /dev/null; cat x y; ls -d z 2>&1 | grep -c '^z$'")), words(m.run("undo redo > /dev/null; cat x y; ls -d z")),
            words(m.run("undo > /dev/null; cat x y"))]
    check("core undo: a line of ash built-ins (echo > x; echo >> y) and mkdir is one command, undo and redo it", outs == ["1 1 0", "2 1 2 z", "1 1"], outs)
    out = m.run("sh /tmp/c50 each", 60) or ""
    check("core undo: undo run passes the exit code, a conflict is refused by name, undo to goes back over both, forget and limit are refused "
          "inside undo each, a user cannot undo root's command, undo demo works",
          all(x in words(out) for x in ("run=3", "conflict=1 1 2 3", "to=0 1", "forget=1 limit=1", "user=1 changed", "demo=0")), out)
    m.run("cd /; rm -rf /tmp/c5 /tmp/c50 /tmp/s1 /tmp/s2")
    m.run("undo forget all")


# ---------------------------------------------------------------------------------------------
# 혼자 켜는 microvm
# ---------------------------------------------------------------------------------------------

NO_FORWARD = "-netdev user,id=n0 -device virtio-net-device,netdev=n0"   # 다른 QEMU와 포트가 겹치지 않게


def start(kind, fresh=True):
    disk = os.path.join(TARGET, "test-disk50-%s.img" % kind)
    env = {"MYOS_DISK": disk, "MYOS_NET": NO_FORWARD}
    if fresh and os.path.exists(disk):
        os.remove(disk)
    if kind == "disk":
        env["MYOS_ROOT"] = "disk"
        if fresh:
            env["MYOS_ROOT_FRESH"] = "1"
    if kind == "core":
        env["MYOS_PROFILE"] = "core"
    m = rt.SerialMachine(["-smp", "2"], env)
    if not m.boot(180) or not m.wait_for(r"TCP 포트 8081", 0, 60):
        text = m.output()[-2000:]
        m.quit()
        raise RuntimeError("the %s microvm did not boot:\n%s" % (kind, text))
    return m


def power_off(m):
    m.type("poweroff\n")
    try:
        m.proc.wait(60)
        return "disk synced and marked clean" in m.output()
    except subprocess.TimeoutExpired:
        return False


def images(kind):
    out = [("/disk", os.path.join(TARGET, "test-disk50-%s.img" % kind))]
    if kind == "disk":
        out.append(("/", os.path.join(TARGET, "rootfs.img")))
    return out


def inspect(kind, orphans_ok):
    """디스크 이미지의 앞뒤가 맞나요? (틀린 곳 목록, 사람이 읽을 글)"""
    wrong, text = [], []
    for where, path in images(kind):
        bad, n = myfs_inspect.Image(path).check()
        if n["orphans"] and not orphans_ok:
            bad.append("%d orphan inodes left" % n["orphans"])
        wrong += ["%s: %s" % (where, b) for b in bad]
        text.append("%s: %d inodes, %d blocks used, %d orphans, %d lost blocks, %d commands in the history, %d kept files" % (where, n["files"], n["used"], n["orphans"], n["lost"], n["commands"], n["kept"]))
    return wrong, "; ".join(text)


def space(m, path):
    got = re.search(r"space50 (\d+) (\d+)", m.run("python3 -I %s space %s" % (GUEST, path), 30) or "")
    return (int(got.group(1)), int(got.group(2))) if got else (0, 0)


def settled_space(m, path):
    """서비스들이 첫 부팅 때 열쇠를 다 만들 때까지 기다려요(두 번 읽어 같을 때)."""
    before = space(m, path)
    for _ in range(20):
        time.sleep(1)
        now = space(m, path)
        if now == before:
            return now
        before = now
    return before


def last_id(out, what):
    """undo list -j에서 이런 명령의 번호(가장 나중 것)"""
    got = [int(c["cmd"]) for c in map(json.loads, re.findall(r"^{.*}$", out, re.M)) if what in c["what"]]
    return got[-1] if got else 0


def after_reboot(kind, check):
    """기록을 남긴 채 끄고 켜기. (55단계) 디스크의 기록은 남아서 다시 켠 뒤에도 되돌릴 수 있어야 해요. 메모리의 것은 사라져요."""
    wrong, text = inspect(kind, orphans_ok=False)
    check("undo (%s root): after poweroff with history, no block on disk is lost or owned twice, and no file without a name is left that the history does not hold" % kind,
          not wrong and "commands" in text, "\n".join(wrong[:12]) + "\n" + text)
    print("        (%s)" % text)
    m = start(kind, fresh=False)
    try:
        boot = m.output()
        out = m.run("cat /disk/h50/keep; ls /disk/h50; undo; echo rc=$?") or ""
        check("undo (%s root): after a reboot the disk mounts cleanly, the last state of the files is there, and undo in the new shell points at the old commands" % kind,
              "not shut down cleanly" not in boot and "commands of other shells can be undone" in out and "rc=1" in out
              and re.search(r"^changed$", out, re.M) is not None and "big" not in out.split("changed")[1], out + boot[-300:])
        listed = m.run("undo list -j") or ""
        a, b = last_id(listed, "keep"), last_id(listed, "rm /disk/h50/big")
        out = m.run("undo %d; undo %d; seq 300000 | cmp - /disk/h50/big && seq 9000 | cmp - /disk/h50/keep && echo same50; undo redo %d; cat /disk/h50/keep; undo %d" % (a, b, a, a), 60) or ""
        check("undo (%s root): a file deleted and a file overwritten before the reboot come back exactly, redo and undo again work" % kind,
              a and b and "same50" in out and re.search(r"^changed$", out, re.M) is not None, listed[-1500:] + out)
        out = m.run("cd /; D=$(awk '$2 == \"/disk\" { print $1 }' /proc/mounts); umount /disk; echo out=$?; ls /disk; mount $D /disk; echo in=$?; undo redo %d; cat /disk/h50/keep; undo %d; "
                    "seq 9000 | cmp - /disk/h50/keep && echo same50" % (a, a), 60) or ""
        check("undo (%s root): after a reboot, with old contents in the history, /disk can be unmounted, and the history is there again after mounting it" % kind,
              "out=0" in out and "in=0" in out and "same50" in out and re.search(r"^changed$", out, re.M) is not None, out)
        m.run("echo x | dd of=/disk/h50/big bs=1 seek=5000 conv=notrunc")
        m.run("rm /disk/h50/keep")
        m.run("sync; sleep 2")
        m.type("sh -c 'echo 1 > /disk/h50/half; sync; echo ha''lf; sleep 30'\n")
        m.wait_for("half", len(m.output()), 20)
        time.sleep(0.5)
        # 전원이 그냥 나간 것처럼 QEMU를 꺼요.
    finally:
        m.quit()
    wrong, text = inspect(kind, orphans_ok=True)
    check("undo (%s root): power lost while history holds old blocks: nothing on disk is lost or owned twice" % kind, not wrong, "\n".join(wrong[:12]) + "\n" + text)
    m = start(kind, fresh=False)
    try:
        listed = m.run("undo list -j") or ""
        states = {c["what"]: (c["state"], c["before_boot"]) for c in map(json.loads, re.findall(r"^{.*}$", listed, re.M))}
        half = [s for w, s in states.items() if "half" in w]
        shown = m.run("undo list; ls /disk/h50/half") or ""
        check("undo (%s root): the command that was running when the power went off is marked as cut off, the ones before it are not" % kind,
              half == [("cut", True)] and states.get("rm /disk/h50/keep") == ("done", True) and " cut off " in shown and "restarted here" in shown, listed[-1500:] + shown)
        a = last_id(listed, "dd of=")
        out = m.run("md5sum < /disk/h50/big; (seq 300000 | head -c 5000; echo x; seq 300000 | tail -c +5003) | md5sum; ls /disk/h50; undo to %d; "
                    "seq 300000 | cmp - /disk/h50/big && seq 9000 | cmp - /disk/h50/keep && [ ! -e /disk/h50/half ] && echo same50" % a, 60) or ""
        sums = re.findall(r"^([0-9a-f]{32})", out, re.M)
        check("undo (%s root): after the power loss the disk has the new content, and undo to takes back all commands from before it" % kind,
              len(sums) == 2 and sums[0] == sums[1] and "same50" in out, listed[-1500:] + out)
        m.run("undo forget all")
        time.sleep(2)
        check("undo (%s root): poweroff works from the unsealed login shell" % kind, power_off(m), m.output()[-400:])
    finally:
        m.quit()
    wrong, text = inspect(kind, orphans_ok=False)
    check("undo (%s root): undo forget all lets go of everything the history had held (no orphans, no lost blocks, nothing kept)" % kind,
          not wrong and " 0 commands" in text and " 0 kept" in text, "\n".join(wrong[:12]) + "\n" + text)


# 기계마다 어디서 어떤 상황을 볼지: ram은 RAM 파일 시스템에서, disk는 디스크 파일 시스템(루트)에서 모두 다.
# /disk에서는 디스크에서만 뜻이 있는 것(빈자리, 꽉 찬 디스크, 읽기 전용)과 아무 일이나 하기.
PLACES = {
    "ram": [("RAM", "/tmp/u50", ["all", "!ondisk"]), ("/disk", "/disk/u50", ["ondisk"])],
    "disk": [("disk root", "/var/u50", ["all", "!ram", "!fill"]), ("/disk, disk root", "/disk/u50", ["ondisk"])],
}


def machine_tests(kind, check, seconds=12, seed=None, only=None, fake=False):
    m = start(kind)
    try:
        if kind == "core":
            core50(m, check)
            return
        if not send_guest(m):
            check("undo: the test program reaches the guest", False, "wget and put_file failed")
            return
        if not fake and not only:
            typed_ash(m, check)
            typed_bash(m, check)
            typed_nested(m, check)
        m.run("mkdir -p /disk/u50 /disk/etc /var/u50; rm -rf /disk/u50 /var/u50")
        if not fake:
            m.run("undo forget all")
        measured = ["/disk"] + (["/"] if kind == "disk" else [])
        before = {p: settled_space(m, p) for p in measured}
        for where, base, tags in PLACES[kind]:
            args = "run %s --install --remove %s%s" % (base, " ".join("-t '%s'" % t for t in tags), " -k '%s'" % only if only else "")
            results, out = guest_run(m, args, 900, fake)
            report(check, where, tags, only, results, out)
        if only:
            return
        for where, base, _tags in PLACES[kind]:
            fuzz(m, check, where, base, seconds, seed, fake)
        m.run("rm -rf /tmp/u50 /disk/u50 /var/u50", 60)
        if fake:
            return
        m.run("undo forget all")
        after = {p: settled_space(m, p) for p in measured}
        # 루트 디스크에는 syslogd가 계속 적어서 몇 블록 차이는 봐줘요.
        good = all(abs(after[p][0] - before[p][0]) <= (8 if p == "/" else 0) and abs(after[p][1] - before[p][1]) <= (2 if p == "/" else 0) for p in measured)
        check("undo (%s root): after everything and undo forget all, df shows the same free blocks and inodes as before" % kind, good,
              "free blocks and inodes before %s, after %s" % (before, after))
        if kind == "ram":
            results, out = guest_run(m, "last /tmp/u50", 90)
            alive = "alive50" in (m.run("echo alive50") or "")
            check("undo (sealed): format, umount -l /disk, reboot, poweroff and halt from inside undo each do nothing, and the change is still undoable",
                  alive and results.get("last") == "ok", str(results) + out[-600:] + m.output()[-300:])
        m.run("rm -rf /tmp/g50*")
        m.run("mkdir -p /disk/h50; seq 300000 > /disk/h50/big; seq 9000 > /disk/h50/keep; seq 100000 > /root/h50")
        m.run("rm /disk/h50/big")
        m.run("echo changed > /disk/h50/keep")
        m.run("echo short > /root/h50")
        check("undo (%s root): poweroff with history kept shuts the disk down cleanly" % kind, power_off(m), m.output()[-600:])
    finally:
        m.quit()
    after_reboot(kind, check)


def stage50_tests(check, kinds=("ram", "disk"), **options):
    check = texts(check)
    for kind in kinds:
        try:
            machine_tests(kind, check, **options)
        except Exception as e:      # 한 대가 멈춰도 나머지 시험은 이어서 해요.
            check("undo (%s microvm): the tests run to the end" % kind, False, "%s: %s" % (type(e).__name__, e))


def main():
    argv = sys.argv[1:]
    options = {}

    def value(flag, kind):
        if flag in argv:
            i = argv.index(flag)
            v = kind(argv[i + 1])
            del argv[i:i + 2]
            return v
        return None
    for flag, name, kind in (("-k", "only", str), ("--fuzz", "seconds", float), ("--seed", "seed", int)):
        v = value(flag, kind)
        if v is not None:
            options[name] = v
    build = "--no-build" not in argv
    options["fake"] = "--fake" in argv
    kinds = [a for a in argv if not a.startswith("-")] or ["ram", "disk", "core"]
    if any(k not in ("ram", "disk", "core") for k in kinds):
        sys.exit(__doc__)
    # run_tests.py의 main()과 같은 시험판. 시험용 키는 있던 것을 써요(새로 만들면 매번 다시 빌드해야 해서).
    os.environ["MYOS_PKG_KEYS"] = os.path.join(rt.KEYS_DIR, "public")
    os.environ["MYOS_SECRET_DIR"] = os.path.join(rt.KEYS_DIR, "secret")
    os.environ["MYOS_TEST_IMAGE"] = "1"
    os.environ.pop("MYOS_PKG_KEY", None)
    os.environ.pop("MYOS_PROFILE", None)
    if not os.path.isdir(os.path.join(rt.KEYS_DIR, "public")):
        rt.make_test_keys()
    if build:
        print("building...")
        subprocess.run(["cargo", "build", "-q"], cwd=rt.ROOT, check=True)
    results = []

    def check(name, ok, detail=""):
        results.append(bool(ok))
        print("  [%s] %s%s" % ("PASS" if ok else "FAIL", name, "" if ok else "\n        " + str(detail).replace("\n", "\n        ")), flush=True)

    began = time.time()
    stage50_tests(check, kinds, **options)
    print("%d / %d passed (%.0f s)" % (sum(results), len(results), time.time() - began))
    sys.exit(0 if results and all(results) else 1)


if __name__ == "__main__":
    main()
