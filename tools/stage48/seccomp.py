"""(48단계) seccomp, prctl, 능력 묻기 시험. run_tests.py가 run(m, check)을 불러요."""
import json
import re


def run(m, check):
    out = m.run("cseccomp", 120) or ""
    found = re.search(r"cseccomp: (\d+) ok, (\d+) fail", out)
    check("seccomp (48): BPF checker, every action, fork/thread/exec inheritance, TSYNC, strict mode, no_new_privs, prctl, capget (cseccomp)",
          bool(found) and int(found.group(1)) >= 56 and found.group(2) == "0", out)

    out = m.run("cseccomp act 0x80000000; echo k=$?; cseccomp act 0x30007; echo t=$?; cseccomp act 0; echo th=$?; cseccomp native; echo n=$?;"
                " grep '\"ev\":\"seccomp\"' /proc/audit | tail -8", 60) or ""
    lines = []
    for l in out.split("\n"):
        if l.startswith("{"):
            try:
                lines.append(json.loads(l))
            except ValueError:
                pass
    acts = [l.get("action") for l in lines]
    check("seccomp (48): a killed program ends with SIGSYS (159) and /proc/audit says which action, syscall number and signal",
          all("%s=159" % k in out for k in ("k", "t", "th", "n"))
          and acts == ["install", "kill_process", "install", "trap", "install", "kill_thread", "install", "native"]
          and lines[1].get("syscall") == 110 and lines[1].get("sig") == 31 and lines[0].get("insns") == 4, out)

    out = m.run("a=$(grep -c '\"action\":\"log\"' /proc/audit); cseccomp flood; sleep 1; cseccomp act 0x7ffc0000;"
                " b=$(grep -c '\"action\":\"log\"' /proc/audit); echo lines=$((b-a)); grep '\"action\":\"log\"' /proc/audit | tail -1", 60) or ""
    n = re.search(r"lines=(\d+)", out)
    check("seccomp (48): 5000 logged syscalls in a row write a few audit lines and count the skipped ones",
          bool(n) and 2 <= int(n.group(1)) <= 200 and '"skipped":' in out, out)

    out = m.run("sandbox -n s48 -r / -x / -w /tmp -- cseccomp policy; grep '\"ev\":\"seccomp\"' /proc/audit | grep -c '\"policy\":\"s48\"'", 90) or ""
    check("seccomp (48): inside a sandbox policy a filter only adds limits: the policy still denies, int 0x80 still ends the process",
          "cseccomp policy: 7 ok, 0 fail" in out and bool(re.search(r"^[1-9]\d*$", out, re.M)), out)

    out = m.run("id -u user; su user -c 'cseccomp nnp-exec /usr/bin/sudo -n id -u'; echo s=$?; su user -c 'cseccomp nnp-exec /bin/busybox id -u';"
                " sudo -n id -u; echo r=$?; su user -c 'id -u; grep -E \"^(CapEff|NoNewPrivs|Seccomp):\" /proc/self/status'; grep CapEff /proc/self/status", 60) or ""
    check("no_new_privs (48): sudo gets no root under it, plain sudo and su still work, /proc/<pid>/status shows CapEff, NoNewPrivs, Seccomp",
          bool(re.search(r"s=[1-9]", out)) and "r=0" in out and out.count("1000") >= 3 and "CapEff:\t0000000000000000" in out
          and "CapEff:\t000001ffffffffff" in out and "NoNewPrivs:\t0" in out and "Seccomp:\t0" in out, out)
