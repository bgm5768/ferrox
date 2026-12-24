"""(48단계) POSIX 타이머, sigqueue, pidfd, clone3, vfork 시험. run_tests.py가 run(m, check)을 불러요(m은 root로 로그인한 Machine)."""
import re

PY = b"""import asyncio, ctypes, os, select, signal, subprocess, sys, time
libc = ctypes.CDLL(None, use_errno=True)
if not hasattr(os, "pidfd_open"):  # this python was built against older musl headers
    os.pidfd_open = lambda pid, flags=0: libc.syscall(434, pid, flags)

# 1. send through a pidfd and wait
pid = os.fork()
if pid == 0:
    signal.pause()
    os._exit(0)
fd = os.pidfd_open(pid)
before = bool(select.select([fd], [], [], 0)[0])
signal.pidfd_send_signal(fd, signal.SIGTERM)
after = bool(select.select([fd], [], [], 5)[0])
r = os.waitid(getattr(os, "P_PIDFD", 3), fd, os.WEXITED)
print("py-pidfd", before, after, r.si_pid == pid, r.si_status == signal.SIGTERM)
os.close(fd)

# 2. sigqueue (Python has none, so through libc): the value arrives
s = signal.SIGRTMIN + 2
signal.pthread_sigmask(signal.SIG_BLOCK, [s])
libc.sigqueue(os.getpid(), s, ctypes.c_void_p(7))
i = signal.sigwaitinfo([s])
print("py-sigqueue", i.si_signo == s, i.si_code, i.si_pid == os.getpid())

# 3. asyncio child watching: 3.12 uses PidfdChildWatcher when pidfds work
async def main():
    ps = [await asyncio.create_subprocess_exec("/bin/sh", "-c", "sleep 0.%d; exit %d" % (3 - k, k)) for k in range(3)]
    return [await asyncio.wait_for(p.wait(), 20) for p in ps]
import warnings
warnings.simplefilter("ignore")
print("py-asyncio", asyncio.run(main()), type(asyncio.get_child_watcher()).__name__)

# 4. subprocess uses vfork; a missing program must report its error
try:
    subprocess.run(["/no/such/program"])
    print("py-vfork none")
except FileNotFoundError as e:
    print("py-vfork", e.errno, subprocess.run(["/bin/echo", "child-ok"], capture_output=True).stdout.decode().strip())

# 5. setitimer VIRTUAL and PROF
hits = []
signal.signal(signal.SIGVTALRM, lambda *a: hits.append("v"))
signal.signal(signal.SIGPROF, lambda *a: hits.append("p"))
signal.setitimer(signal.ITIMER_VIRTUAL, 0.05)
signal.setitimer(signal.ITIMER_PROF, 0.05)
end = time.monotonic() + 10
while len(hits) < 2 and time.monotonic() < end:
    sum(range(1000))
print("py-itimer", sorted(hits))
"""


def run(m, check):
    from run_tests import put_file
    m.run("rm -f /tmp/w48*")
    out = m.run("cposixtimer > /tmp/w48a 2>&1; echo rc=$?; grep -v '^ok ' /tmp/w48a", 90) or ""
    check("POSIX timers, sigqueue, CPU-time timers and ITIMER_VIRTUAL/PROF behave like Linux (cposixtimer)",
          "rc=0" in out and bool(re.search(r"cposixtimer: [6-9]\d ok, 0 fail", out)), out)
    out = m.run("cpidfd > /tmp/w48b 2>&1; echo rc=$?; grep -v '^ok ' /tmp/w48b", 90) or ""
    check("pidfd, clone3, exit signals and a vfork that really waits behave like Linux (cpidfd)",
          "rc=0" in out and bool(re.search(r"cpidfd: [5-9]\d ok, 0 fail", out)), out)
    out = m.run("sleep 300 & sp=$!; cpidfd with $sp sandbox -n t48 -r / -x / -w /tmp -- cpidfd outside $sp;"
                " kill -0 $sp && echo outside-alive; kill $sp") or ""
    check("policy: a sandboxed process cannot open, signal or take files from a process outside, not even through an inherited pidfd",
          "cpidfd: 6 ok, 0 fail" in out and "outside-alive" in out, out)
    # 정책 전에 열어 둔 파일을 형제에게서 되가져오지 못해요: 안쪽 자식이 3번으로 물려받은 /etc/shadow
    out = m.run("sandbox -n g48 -x /bin -x /usr/bin -x /lib -w /tmp -- sh -c 'sleep 20 3< /tmp/w48b & cpidfd steal $! 3; kill $!';"
                " sandbox -n g48 -x /bin -x /usr/bin -x /lib -w /tmp -- sh -c 'sleep 20 & cpidfd steal $! 3; kill $!' 3< /etc/shadow;"
                " grep -c '\"ev\":\"pidfd_getfd\"' /proc/audit") or ""
    check("policy: pidfd_getfd only hands over files the caller's own policy lets it open, and the audit log records it",
          "steal ok" in out and "steal refused 13" in out and bool(re.search(r"^[1-9]\d*$", out, re.M)), out)
    out = (m.run("python3 /tmp/w48.py 2>&1", 90) or "") if put_file(m, "/tmp/w48.py", PY) else "put_file failed"
    check("Python: pidfd_open, signal.pidfd_send_signal, waitid(P_PIDFD), sigqueue values",
          "py-pidfd False True True True" in out and "py-sigqueue True -1 True" in out, out)
    check("Python: asyncio watches children through pidfds, subprocess reports a failed exec through vfork, setitimer VIRTUAL and PROF fire",
          "py-asyncio [0, 1, 2] PidfdChildWatcher" in out and "py-vfork 2 child-ok" in out and "py-itimer ['p', 'v']" in out, out)
    out = m.run("lockstat") or ""
    check("lock order: no violations after the timer and pidfd tests", "lock order violations 0" in out, out)
    m.run("rm -f /tmp/w48*")
