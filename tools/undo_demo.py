#!/usr/bin/env python3
"""(50단계) 되돌리기 시연: QEMU microvm을 켜고, 로그인해서, 폴더를 rm -rf로 지운 뒤 undo로 되살려요.

    python3 tools/undo_demo.py            핵심판(core)으로 켜요. 로그인 셸은 busybox ash예요
    python3 tools/undo_demo.py --full     전체판으로 켜요(bash)
    python3 tools/undo_demo.py --disk     루트를 디스크 이미지에 두고(MYOS_ROOT) 같은 일을 해요
    python3 tools/undo_demo.py --slow     사람이 치는 빠르기로 보여 줘요(화면 녹화용)
    python3 tools/undo_demo.py --script   손으로 치는 대신 OS 안의 `undo demo`를 돌려요

명령은 셸 프롬프트에 진짜로 쳐요. 나온 글에서 커널 메시지와 터미널 제어 글자만 빼고 그대로 보여 주니까, 붙여 넣거나
녹화해서 다른 사람에게 보여 줄 수 있어요. 앞뒤의 SHA-256이 같은지도 확인해서, 다르면 끝 코드가 1이에요.

target/rootfs.img와 내 disk.img는 건드리지 않아요. 네트워크 카드와 데이터 디스크 없이 켜요.
"""

import argparse
import os
import re
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from run_tests import ROOT, SerialMachine

PROMPT = r"root@ferrox:[^\n]*?# "
HASH = re.compile(r"^([0-9a-f]{64})  (\S+)$", re.M)


def clean(text):
    """커널이 시리얼에 섞어 찍는 줄([proc] ..., [sched] ...)을 빼요."""
    text = text.replace("\r", "")
    text = re.sub(r"(?<=[^\n])\[(?:sched|proc|pty)\] [^\n]*\n", "", text)
    return "\n".join(l for l in text.split("\n") if not re.match(r"^\[[a-z0-9 -]+\] ", l))


class Show:
    def __init__(self, machine, slow):
        self.m, self.slow = machine, slow

    def say(self, text):
        print("\n# " + text, flush=True)
        if self.slow:
            time.sleep(1.5)

    def typed(self, command, timeout=60):
        """프롬프트에 명령을 치고, 다음 프롬프트까지 나온 글을 보여 주고 돌려줘요."""
        print("root@ferrox:~# ", end="", flush=True)
        for ch in command:
            print(ch, end="", flush=True)
            if self.slow:
                time.sleep(0.05)
        print(flush=True)
        time.sleep(0.2)  # 앞 명령이 끝나며 나오는 커널 메시지가 다 나오게
        at = len(self.m.output())
        self.m.type(command + "\n")
        # 셸이 친 글자를 되돌려 찍어요. 그 줄 뒤부터가 명령이 낸 글이에요.
        # (80칸을 넘는 명령은 셸이 줄을 접어 찍으니 여기서는 짧은 명령만 쳐요.)
        echoed = self.m.wait_for(re.escape(command) + r"[^\n]*\n", at, 10)
        start = at + (echoed.end() if echoed else 0)
        end = self.m.wait_for(PROMPT, start, timeout)
        if not end:
            raise SystemExit("undo_demo: no prompt after %r:\n%s" % (command, self.m.output()[at:][-2000:]))
        out = clean(self.m.output()[start:start + end.start()]).strip("\n")
        if out:
            print(out, flush=True)
        if self.slow:
            time.sleep(1)
        return out


def scene(show):
    """rm -rf project; ls; undo; ls. 되살아났으면 True."""
    show.say("a small project, no backup")
    show.typed("mkdir -p project/docs")
    show.typed("seq 1 5000 > project/data.txt")
    show.typed("echo 'print(\"hello\")' > project/app.py")
    show.typed("echo 'remember the milk' > project/docs/notes.txt")
    show.typed("ls -R project")
    before = HASH.findall(show.typed("sha256sum project/*.* project/docs/*"))
    show.say("oops")
    show.typed("rm -rf project")
    gone = show.typed("ls project")
    show.say("take it back")
    undone = show.typed("undo")
    show.typed("ls -R project")
    after = HASH.findall(show.typed("sha256sum project/*.* project/docs/*"))
    show.typed("undo list")
    ok = len(before) == 3 and before == after and "No such file" in gone and "rm -rf project" in undone
    show.say("the same %d files, byte for byte" % len(after) if ok else "FAILED: the project did not come back as it was")
    return ok


def main():
    ap = argparse.ArgumentParser(description="Boot Ferrox in QEMU and show undo after rm -rf.")
    ap.add_argument("--full", action="store_true", help="the full image (bash) instead of the core image (ash)")
    ap.add_argument("--disk", action="store_true", help="root file system on a disk image")
    ap.add_argument("--slow", action="store_true", help="type at human speed, for a screen recording")
    ap.add_argument("--script", action="store_true", help="run `undo demo` inside instead of typing the commands")
    a = ap.parse_args()
    env = {"MYOS_PROFILE": "full" if a.full else "core", "MYOS_NET": "", "MYOS_DISK": ""}
    image = os.path.join(ROOT, "target", "undo-demo-root.img")

    def forget_image():
        for f in (image, image + ".src"):  # .src는 실행기가 옆에 남기는 표시예요
            if os.path.exists(f):
                os.remove(f)

    if a.disk:
        # 없으면 실행기가 램디스크 내용으로 새로 만들어요. 지난번 것은 지우고 시작해요.
        forget_image()
        env["MYOS_ROOT"] = image
    print("# booting Ferrox (%s image, files on %s) ..." % (env["MYOS_PROFILE"], "a disk" if a.disk else "the RAM disk"), flush=True)
    m = SerialMachine([], env)
    try:
        started = time.time()
        if not m.login("root", "ferrox", 0, 180) or not m.wait_for(PROMPT, 0, 30):
            raise SystemExit("undo_demo: Ferrox did not reach the shell:\n" + m.output()[-3000:])
        time.sleep(0.5)
        print("# logged in after %.1f s" % (time.time() - started), flush=True)
        show = Show(m, a.slow)
        if a.script:
            out = show.typed("undo demo -q", 180)
            ok = out.count("Everything is back: 5 files") == 2
        else:
            ok = scene(show)
    finally:
        m.quit()
        if a.disk:
            forget_image()
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
