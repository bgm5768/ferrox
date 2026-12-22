"""(46단계) 시스템 호출 표(docs/SYSCALLS.md)가 지금 소스와 같은가요? 커널은 안 봐도 돼서 m은 쓰지 않아요."""
import os
import re
import subprocess
import sys
import syscall_count


def run(m, check):
    tool = os.path.abspath(syscall_count.__file__)
    r = subprocess.run([sys.executable, tool, "--check"], capture_output=True, text=True, encoding="utf-8",
                       env={**os.environ, "PYTHONIOENCODING": "utf-8"})
    check("docs/SYSCALLS.md matches the kernel source (syscall_count.py --check)", r.returncode == 0, r.stdout + r.stderr)

    with open(syscall_count.DOC, encoding="utf-8") as f:
        rows = re.findall(r"^\| (\d+) \| (\w+) \| ([^|]+) \|", f.read(), re.M)
    state = {int(n): s for n, _, s in rows}
    have, fails = syscall_count.implemented()
    answered = sum(s in ("답함", "일부만") for s in state.values())
    check("the table has one row for every x86_64 number (%d), and answered + partial (%d) is what the source implements (%d)"
          % (len(syscall_count.NAMES), answered, len(have)),
          len(rows) == len(state) and state.keys() == syscall_count.NAMES.keys() and answered == len(have)
          and sum(s == "늘 거절" for s in state.values()) == len(fails), str(rows[:5]))
