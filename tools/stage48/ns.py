"""(48단계) 이름 공간(UTS·마운트·IPC), POSIX 메시지 큐, 그 밖의 시스템 호출 시험. run_tests.py가 불러요."""
import re
import syscall_count

# 48단계의 끝낸 기준: 답하는 시스템 호출 수
MIN_CALLS = 260


def result(out, name):
    m = re.search(r"%s: (\d+) ok, (\d+) fail" % name, out)
    return bool(m) and int(m[1]) > 0 and int(m[2]) == 0 and "FAIL" not in out


def run(m, check):
    out = m.run("cnamespace", 120) or ""
    check("namespaces: unshare/setns/clone for UTS, mount and IPC, /proc/<pid>/ns, missing kinds say EINVAL (cnamespace)",
          result(out, "cnamespace"), out)
    out = m.run("csysmisc", 180) or ""
    check("robust futex, sendmmsg/recvmmsg, epoll_pwait2, sched_setattr, kcmp, membarrier, ioprio, mremap, madvise, mqueue, rusage (csysmisc)",
          result(out, "csysmisc"), out)

    out = m.run("cnamespace clone3; grep '\"ev\":\"clone-ns\"' /proc/audit | tail -1") or ""
    check("clone3 with a namespace flag works and is in the audit log like clone", result(out, "cnamespace") and '"ns":"uts"' in out.lower(), out)

    # busybox의 unshare·nsenter. 밖에서는 아무것도 달라지지 않아야 해요.
    out = m.run("hostname > /tmp/h48; unshare -u sh -c 'hostname box48; hostname'; hostname | cmp - /tmp/h48 && echo host-same;"
                " unshare -m sh -c 'mount -t tmpfs t48 /mnt && echo hi > /mnt/in48 && cat /mnt/in48 && grep -c /mnt /proc/self/mounts';"
                " ls /mnt/in48 2>&1; grep -c ' /mnt ' /proc/mounts; rm -f /tmp/h48") or ""
    check("busybox unshare -u and -m: the new host name and mount stay inside",
          re.search(r"^box48$", out, re.M) and "host-same" in out and re.search(r"^hi$", out, re.M)
          and "No such file" in out and re.search(r"^0$", out, re.M), out)
    out = m.run("unshare -u -m -i sh -c 'hostname deep48; mount -t tmpfs t48 /mnt; echo inside > /mnt/x48; sleep 20' & sleep 1; p=$(pgrep -f 'sleep 20' | head -1);"
                " nsenter -t $p -u hostname; nsenter -t $p -m cat /mnt/x48; readlink /proc/$p/ns/uts | grep -vc \"$(readlink /proc/self/ns/uts)\";"
                " grep -c ' /mnt ' /proc/$p/mounts; kill $p; hostname") or ""
    check("busybox nsenter joins another process's namespaces through /proc/<pid>/ns",
          re.search(r"^deep48$", out, re.M) and re.search(r"^inside$", out, re.M) and len(re.findall(r"^1$", out, re.M)) >= 2
          and not out.strip().endswith("deep48"), out)

    # 38단계 정책은 이름 공간으로 돌아갈 수 없어요.
    out = m.run("csysmisc mkqueue; n0=$(grep -c '\"ev\":\"deny\"' /proc/audit);"
                " sandbox -n ns48 -r / -x / -w /tmp -- cnamespace policy; csysmisc policy; csysmisc rmqueue;"
                " n1=$(grep -c '\"ev\":\"deny\"' /proc/audit); echo denied=$((n1-n0)); grep -c 'admin.*unshare' /proc/audit; grep -c 'admin.*setns' /proc/audit", 60) or ""
    d = re.search(r"denied=(\d+)", out)
    check("policy (stage 38): inside a policy even root cannot unshare, setns or clone into a new namespace (EPERM and an audit line)",
          result(out, "cnamespace") and d and int(d[1]) >= 7 and len(re.findall(r"^[1-9]\d*$", out, re.M)) >= 2, out)
    check("policy (stage 38): no new executable memory by mremap, no reach to processes or queues outside the session", result(out, "csysmisc"), out)
    # 정책은 그 이름 공간의 진짜 경로로 지켜요: 새 이름 공간에서 가려진 자리도 허락한 경로만 열려요.
    out = m.run("mkdir -p /tmp/p48/ok /tmp/p48/no; echo secret48 > /tmp/p48/no/f;"
                " unshare -m sh -c 'mount -t tmpfs t /tmp/p48/ok; echo fine48 > /tmp/p48/ok/f;"
                " sandbox -n mnt48 -r /tmp/p48/ok -r /lib -x /bin -- sh -c \"cat /tmp/p48/ok/f; cat /tmp/p48/no/f; cat /proc/1/ns/mnt; umount /tmp/p48/ok; echo u=\\$?\"' 2>&1;"
                " ls /tmp/p48/ok | wc -l; rm -rf /tmp/p48") or ""
    check("policy inside a private mount namespace: allowed path opens, the rest does not, umount is refused",
          "fine48" in out and "secret48" not in out and "u=0" not in out and "u=" in out and re.search(r"^0$", out, re.M), out)

    # 만들고 버리기 200번 뒤에도 메모리와 마운트가 그대로
    out = m.run("cnamespace churn 100 | tail -1; a=$(awk '/MemFree/ {print $2}' /proc/meminfo); cnamespace churn 200 | tail -1;"
                " b=$(awk '/MemFree/ {print $2}' /proc/meminfo); echo leak=$((a-b)); mount | grep -c /mnt", 120) or ""
    d = re.search(r"leak=(-?\d+)", out)
    check("200 namespaces made and dropped leave no mounts and no memory behind (%s KiB)" % (d[1] if d else "?"),
          d and int(d[1]) < 2048 and "0 fail" in out and re.search(r"^0$", out, re.M), out)

    # 이름 공간의 마지막 프로세스가 끝나면 거기서만 붙인 디스크도 깔끔히 내려가요(쓴 것이 남아야 해요).
    dev = (m.run("awk '$2 == \"/disk\" {print $1}' /proc/mounts") or "").strip().split("\n")[-1]  # /dev/vda, pvh·bios·uefi에서는 /dev/hdb
    out = m.run("umount /disk; echo um=$?; mkdir -p /tmp/d48; unshare -m sh -c 'mount -t myfs %s /tmp/d48 && echo kept48 > /tmp/d48/k48'; sleep 1;"
                " ls /tmp/d48 | wc -l; mount -t myfs %s /disk; cat /disk/k48; rm /disk/k48; rmdir /tmp/d48; mount | grep -c '%s on /disk '" % (dev, dev, dev), 60) or ""
    check("a disk mounted only inside a namespace is written back and released when the last process leaves",
          "um=0" in out and re.search(r"^0$", out, re.M) and re.search(r"^kept48$", out, re.M) and re.search(r"^1$", out, re.M), out)

    # 아무 번호에 경계 값을 넣어도 커널이 살아 있어야 해요.
    out = m.run("csysmisc fuzz 40 48; killall -9 csysmisc 2>/dev/null; echo alive48", 150) or ""
    check("40 processes of an ordinary user throw boundary values at every system call; the kernel stays up",
          "the kernel is alive" in out and "alive48" in out, out[-1500:])

    # 시스템 호출 수: 소스에서 센 것과 켜 놓고 센 것이 맞나요
    out = m.run("csysmisc probe", 120) or ""
    have, fails = syscall_count.implemented()
    g = re.search(r"probe-missing:([0-9 ]*)", out)
    said = {int(x) for x in g[1].split()} if g else set(have)
    wrong = sorted(n for n in have if n in said)
    check("system calls: %d implemented, none of them answers ENOSYS (at least %d)" % (len(have), MIN_CALLS),
          bool(g) and not wrong and len(have) >= MIN_CALLS, "counted but ENOSYS: %s\n%s" % (wrong, out))
