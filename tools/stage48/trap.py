"""48단계 시험: CPU 예외가 진짜 시그널이 돼요(run), strace(run_strace: ptrace가 들어온 뒤)."""
import re


def run(m, check):
    out = m.run("ctrap; echo ctrap-rc=$?", 90) or ""
    check("traps (48): SIGSEGV/SIGBUS/SIGFPE/SIGILL/SIGTRAP reach handlers with the right si_code, si_addr and ucontext, "
          "the program goes on after the handler, and without a handler it dies by that signal (ctrap)",
          re.search(r"^ctrap: (\d+) ok, 0 fail", out, re.M) is not None and "ctrap-rc=0" in out, out)

    start = len(m.output())
    out = m.run("ctrap fpe; echo fpe=$?; ctrap ill; echo ill=$?; ctrap int3; echo int3=$?; ctrap segv; echo segv=$?", 30) or ""
    log = m.output()[start:]
    check("traps (48): no handler: the kernel log still says why, and the shell sees 128 + the signal (136, 132, 133, 139)",
          all(w in out for w in ("fpe=136", "ill=132", "int3=133", "segv=139"))
          and "ctrap killed: divide by zero" in log and "ctrap killed: invalid instruction" in log
          and "ctrap killed: null pointer write at 0x8" in log, out + "\n" + log[-1500:])

    # 한 명령씩(TF)과 스택 예외(#SS): 보통 사용자가 해도 그 프로그램만 끝나요.
    out = m.run("su user -c 'ctrap tf; echo tf=$?; ctrap ss; echo ss=$?'; echo alive48", 30) or ""
    check("traps (48): a user program that turns on TF or pushes to a non-canonical stack only stops itself",
          "tf=133" in out and re.search(r"^ss=(135|139)$", out, re.M) is not None and "alive48" in out, out)

    out = m.run("python3 -X faulthandler -c 'import ctypes; ctypes.string_at(0)' 2>&1; echo py=$?", 60) or ""
    check("traps (48): Python's faulthandler catches the SIGSEGV and prints the Python stack",
          "Fatal Python error: Segmentation fault" in out and 'File "<string>", line 1 in <module>' in out and "py=139" in out, out)


def run_strace(m, check):
    """ptrace(ptrace.rs)가 있어야 돼요."""
    out = m.run("strace -V | head -1; strace -o /tmp/s48 ls / > /dev/null; echo rc=$?; head -1 /tmp/s48; grep -cE '^open(at)?\\(' /tmp/s48; "
                "grep -m1 -E '^writev?\\(1' /tmp/s48; tail -1 /tmp/s48", 60) or ""
    check("strace (48): strace -o shows ls's execve, open, write and exit",
          "strace -- version 6.8" in out and "rc=0" in out and re.search(r'^execve\("(/usr)?/bin/ls", \["ls", "/"\], 0x[0-9a-f]+ /\* \d+ vars \*/\) = 0$', out, re.M) is not None
          and re.search(r"^[1-9]\d*$", out, re.M) is not None and re.search(r"^writev?\(1, .*= \d+$", out, re.M) is not None
          and "+++ exited with 0 +++" in out, out)

    out = m.run("strace -f -e trace=process,write -o /tmp/f48 sh -c '/bin/echo one48; /bin/echo two48 | cat'; echo rc=$?; "
                "cut -d' ' -f1 /tmp/f48 | sort -u | wc -l; grep -c 'execve(' /tmp/f48; grep -c 'one48' /tmp/f48; grep -c 'exited with 0' /tmp/f48", 60) or ""
    n = [int(x) for x in re.findall(r"^(\d+)$", out, re.M)]
    check("strace (48): strace -f follows fork and exec into the children",
          "one48" in out and "two48" in out and "rc=0" in out and len(n) >= 4 and n[0] >= 3 and n[1] >= 4 and n[2] >= 1 and n[3] == n[0], out)

    out = m.run("strace -c -o /tmp/c48 ls /etc > /dev/null; grep -E 'calls|open|total' /tmp/c48", 60) or ""
    check("strace (48): strace -c counts calls per system call", "calls" in out and re.search(r" open(at)?$", out, re.M) is not None and "total" in out, out)

    out = m.run("strace -o /tmp/x48 sh -c 'exit 7'; echo rc7=$?; strace -o /tmp/x48 sh -c 'kill -TERM $$'; echo rcterm=$?; tail -1 /tmp/x48; "
                "strace -o /tmp/x48 ctrap segv; echo rcsegv=$?; grep 'SIGSEGV' /tmp/x48", 60) or ""
    check("strace (48): the traced program's exit status passes through, and signals show with their siginfo",
          "rc7=7" in out and "rcterm=143" in out and "+++ killed by SIGTERM +++" in out and "rcsegv=139" in out
          and re.search(r"--- SIGSEGV \{si_signo=SIGSEGV, si_code=SEGV_MAPERR, si_addr=0x8\} ---", out) is not None, out)

    out = m.run("(while :; do sleep 0.2; echo t48 > /dev/null; done) & p=$!; sleep 0.5; timeout -s INT 2 strace -o /tmp/p48 -p $p; echo rc=$?; "
                "grep -cE 'clone|fork|wait4' /tmp/p48; grep TracerPid /proc/$p/status; kill -0 $p && echo still48; kill $p", 60) or ""
    check("strace (48): strace -p attaches to a running shell, sees its calls, and detaches leaving it running",
          re.search(r"^[1-9]\d*$", out, re.M) is not None and re.search(r"^TracerPid:\s+0$", out, re.M) is not None and "still48" in out, out)

    out = m.run("sleep 100 & p=$!; su user -c \"strace -p $p; echo rc=\\$?\" 2>&1; "
                "su user -c 'strace -o /tmp/u48 id -u; echo own=$?; strace -o /tmp/u48s sudo -n id -u; echo suid=$?' 2>&1; kill $p", 60) or ""
    check("strace (48): a user cannot attach to a root process, can trace their own, and a traced setuid program gets no root",
          "Operation not permitted" in out and "rc=1" in out and "own=0" in out and "suid=0" not in out, out)

    out = m.run("sleep 100 & p=$!; sandbox -n st48 -r / -x / -w /tmp -- /bin/sh -c \"strace -o /tmp/in48 /bin/echo inside48; echo in=\\$?; "
                "strace -p $p; echo out=\\$?\" 2>&1; grep -c execve /tmp/in48; kill $p", 60) or ""
    check("strace (48): inside a sandbox policy strace works on its own child, but not on a process outside the session",
          "inside48" in out and "in=0" in out and "Operation not permitted" in out and "out=1" in out
          and re.search(r"^1$", out, re.M) is not None, out)
    m.run("rm -f /tmp/[sfcxpu]48 /tmp/in48 /tmp/u48s")
