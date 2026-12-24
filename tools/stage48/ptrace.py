"""(48단계) ptrace와 process_vm_readv/writev 시험. run_tests.py가 켜 둔 Machine으로 불러요."""
import re

# cptrace의 묶음(하나가 틀려도 나머지를 볼 수 있게 나눠서 돌려요)과 확인하는 것
GROUPS = [
    ("basic waitid kill", "ptrace: traceme, attach stops, peek/poke, registers, TracerPid, waitid CLD_TRAPPED, SIGKILL frees a stopped tracee"),
    ("syscall", "ptrace: syscall entry/exit stops, PTRACE_GET_SYSCALL_INFO, changing the number, the arguments and the result"),
    ("text", "ptrace: writing into read-only code changes only that process (shared text frames and the file stay clean)"),
    ("signals", "ptrace: signal stops can drop, replace and inject signals"),
    ("fork vfork clone exec", "ptrace: fork/vfork/clone/exec/exit events, new children start stopped, exits go to the tracer first"),
    ("seize strace attach", "ptrace: SEIZE, INTERRUPT, LISTEN and group stops, attach and detach (the order strace uses)"),
    ("step stephandler fpu", "ptrace: single-stepping (also over syscalls, fork and into handlers) and FPU registers"),
    ("refuse", "ptrace refuses: itself, strangers, kernel addresses, ring 0 segments, bad rip/fs_base/eflags/MXCSR"),
    ("users", "ptrace refuses other users' processes; setuid programs get no privilege while a user traces them"),
    ("mem", "/proc/PID/mem and auxv: refused for other users, non-dumpable and root processes; an old descriptor shows nothing after a setuid exec; setuid programs stay randomized"),
    ("tracer", "ptrace: a dying tracer lets its tracees run on (or kills them with EXITKILL)"),
    ("vm", "process_vm_readv/writev: many pieces, partial copies, read-only and kernel addresses refused"),
    ("race", "ptrace on 2+ CPUs: SIGKILL against 40 stopping tracees, 1000 syscall stops, 100 attach/detach"),
    ("restop", "ptrace: 3000 stop signals injected one after another into the same stop do not use up the kernel stack"),
    ("killclone", "kill -9 while a process is creating threads leaves no thread behind (500 times)"),
]


def run(m, check):
    for names, what in GROUPS:
        out = m.run("cptrace %s" % names, 120) or ""
        bad = [l for l in out.split("\n") if l.startswith("FAIL") or l.startswith("skip")]
        got = re.search(r"^cptrace: (\d+) ok, 0 fail", out, re.M)
        check("%s" % what, bool(got) and int(got.group(1)) > 0 and not bad, out)
    # (38단계) 정책 안: 같은 세션만 볼 수 있고 고치지는 못해요. 그리고 커널 기록.
    out = m.run("sleep 300 & sp=$!; sandbox -n t48 -r / -x / -- cptrace @policy $sp; kill $sp;"
                " grep -c '\"ev\":\"ptrace\",.*\"op\":\"attach\"' /proc/audit; grep '\"op\":\"admin\"' /proc/audit | grep -c 'ptrace-write'", 60) or ""
    nums = re.findall(r"^\d+$", out, re.M)
    check("ptrace inside a policy: nothing outside the session, look but do not touch inside it, and the audit log has both",
          "cptrace: 10 ok, 0 fail" in out and len(nums) >= 2 and int(nums[-2]) > 0 and int(nums[-1]) >= 3, out)
