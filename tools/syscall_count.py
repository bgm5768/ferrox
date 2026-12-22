#!/usr/bin/env python3
"""(48단계) Ferrox가 가진 리눅스 시스템 호출을 세요.

  python3 tools/syscall_count.py              소스에서 세기(커널을 켜지 않아요)
  python3 tools/syscall_count.py --list       없는 번호의 이름도 모두
  python3 tools/syscall_count.py --probe 파일 게스트에서 돌린 `csysmisc probe`의 출력과 맞춰 보기

소스에서 세는 법: 디스패치 표(linux.rs의 call, linuxext.rs의 handles, compat.rs가 부르는 모듈들의 call)에서
`match` 갈래의 맨 앞에 나온 번호(글자 그대로의 수 또는 nr::이름)만 모아요. 갈래의 몸이 ENOSYS뿐이면 빼고,
무엇을 부탁해도 오류만 주는 것(예: PKU가 없는 pkey_alloc)도 "always fails"로 따로 적고 세지 않아요.
같은 번호는 한 번만 세고, x86_64 표(0~462)에 없는 번호는 세지 않아요. 그래서 실제보다 많이 셀 수 없어요:
부르는 길이 없는 상수나, 주석·문자열 속의 수, 다른 match의 수는 들어가지 않아요.
"""
import re
import sys
import os

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(ROOT, "kernel", "src")

NAMES = """read write open close stat fstat lstat poll lseek mmap mprotect munmap brk rt_sigaction rt_sigprocmask rt_sigreturn
ioctl pread64 pwrite64 readv writev access pipe select sched_yield mremap msync mincore madvise shmget shmat shmctl dup dup2 pause
nanosleep getitimer alarm setitimer getpid sendfile socket connect accept sendto recvfrom sendmsg recvmsg shutdown bind listen
getsockname getpeername socketpair setsockopt getsockopt clone fork vfork execve exit wait4 kill uname semget semop semctl shmdt
msgget msgsnd msgrcv msgctl fcntl flock fsync fdatasync truncate ftruncate getdents getcwd chdir fchdir rename mkdir rmdir creat
link unlink symlink readlink chmod fchmod chown fchown lchown umask gettimeofday getrlimit getrusage sysinfo times ptrace getuid
syslog getgid setuid setgid geteuid getegid setpgid getppid getpgrp setsid setreuid setregid getgroups setgroups setresuid
getresuid setresgid getresgid getpgid setfsuid setfsgid getsid capget capset rt_sigpending rt_sigtimedwait rt_sigqueueinfo
rt_sigsuspend sigaltstack utime mknod uselib personality ustat statfs fstatfs sysfs getpriority setpriority sched_setparam
sched_getparam sched_setscheduler sched_getscheduler sched_get_priority_max sched_get_priority_min sched_rr_get_interval mlock
munlock mlockall munlockall vhangup modify_ldt pivot_root _sysctl prctl arch_prctl adjtimex setrlimit chroot sync acct settimeofday
mount umount2 swapon swapoff reboot sethostname setdomainname iopl ioperm create_module init_module delete_module get_kernel_syms
query_module quotactl nfsservctl getpmsg putpmsg afs_syscall tuxcall security gettid readahead setxattr lsetxattr fsetxattr getxattr
lgetxattr fgetxattr listxattr llistxattr flistxattr removexattr lremovexattr fremovexattr tkill time futex sched_setaffinity
sched_getaffinity set_thread_area io_setup io_destroy io_getevents io_submit io_cancel get_thread_area lookup_dcookie epoll_create
epoll_ctl_old epoll_wait_old remap_file_pages getdents64 set_tid_address restart_syscall semtimedop fadvise64 timer_create
timer_settime timer_gettime timer_getoverrun timer_delete clock_settime clock_gettime clock_getres clock_nanosleep exit_group
epoll_wait epoll_ctl tgkill utimes vserver mbind set_mempolicy get_mempolicy mq_open mq_unlink mq_timedsend mq_timedreceive
mq_notify mq_getsetattr kexec_load waitid add_key request_key keyctl ioprio_set ioprio_get inotify_init inotify_add_watch
inotify_rm_watch migrate_pages openat mkdirat mknodat fchownat futimesat newfstatat unlinkat renameat linkat symlinkat readlinkat
fchmodat faccessat pselect6 ppoll unshare set_robust_list get_robust_list splice tee sync_file_range vmsplice move_pages utimensat
epoll_pwait signalfd timerfd_create eventfd fallocate timerfd_settime timerfd_gettime accept4 signalfd4 eventfd2 epoll_create1 dup3
pipe2 inotify_init1 preadv pwritev rt_tgsigqueueinfo perf_event_open recvmmsg fanotify_init fanotify_mark prlimit64
name_to_handle_at open_by_handle_at clock_adjtime syncfs sendmmsg setns getcpu process_vm_readv process_vm_writev kcmp finit_module
sched_setattr sched_getattr renameat2 seccomp getrandom memfd_create kexec_file_load bpf execveat userfaultfd membarrier mlock2
copy_file_range preadv2 pwritev2 pkey_mprotect pkey_alloc pkey_free statx io_pgetevents rseq""".split()
NAMES = dict(enumerate(NAMES))
for i, n in enumerate("""pidfd_send_signal io_uring_setup io_uring_enter io_uring_register open_tree move_mount fsopen fsconfig fsmount
fspick pidfd_open clone3 close_range openat2 pidfd_getfd faccessat2 process_madvise epoll_pwait2 mount_setattr quotactl_fd
landlock_create_ruleset landlock_add_rule landlock_restrict_self memfd_secret process_mrelease futex_waitv set_mempolicy_home_node
cachestat fchmodat2 map_shadow_stack futex_wake futex_wait futex_requeue statmount listmount lsm_get_self_attr lsm_set_self_attr
lsm_list_modules mseal""".split()):
    NAMES[424 + i] = n
assert NAMES[334] == "rseq" and NAMES[462] == "mseal" and NAMES[231] == "exit_group" and NAMES[302] == "prlimit64"

NOT_THERE = re.compile(r"^(Some\()?(Err\((crate::syscall::)?(SysError|E)::NoSys\)|None)\)?,?$")


def strip(text):
    """주석과 문자열·글자를 같은 길이의 빈칸으로(괄호 짝을 셀 수 있게)."""
    out, i, n = [], 0, len(text)
    while i < n:
        two = text[i:i + 2]
        if two == "//":
            j = text.find("\n", i)
            j = n if j < 0 else j
        elif two == "/*":
            j = text.find("*/", i) + 2
        elif text[i] == '"':
            j = i + 1
            while text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            j += 1
        elif text[i] == "'" and re.match(r"'(\\.[^']*|[^\\'])'", text[i:]):
            j = i + re.match(r"'(\\.[^']*|[^\\'])'", text[i:]).end()
        else:
            out.append(text[i])
            i += 1
            continue
        out.append(re.sub(r"[^\n]", " ", text[i:j]))
        i = j
    return "".join(out)


def block(text, at):
    """at 뒤의 첫 { 부터 짝이 맞는 } 까지의 안쪽"""
    i = text.index("{", at)
    depth = 0
    for j in range(i, len(text)):
        if text[j] == "{":
            depth += 1
        elif text[j] == "}":
            depth -= 1
            if depth == 0:
                return text[i + 1:j]
    raise ValueError("unbalanced braces")


def arms(body):
    """match 몸통을 (무늬, 몸) 목록으로"""
    out, i, n = [], 0, len(body)
    while True:
        # 무늬: 깊이 0의 => 까지
        depth, j = 0, i
        while j < n - 1 and not (depth == 0 and body[j:j + 2] == "=>"):
            depth += body[j] in "([{"
            depth -= body[j] in ")]}"
            j += 1
        if j >= n - 1:
            return out
        pattern = body[i:j].strip()
        j += 2
        while j < n and body[j].isspace():
            j += 1
        start, depth = j, 0
        braced = body[j] == "{"
        while j < n:
            ch = body[j]
            depth += ch in "([{"
            depth -= ch in ")]}"
            j += 1
            if depth == 0 and (ch == "," or (braced and ch == "}")):
                break
        out.append((pattern, body[start:j].strip()))
        while j < n and body[j] in ", \n\t":
            j += 1
        i = j


def consts(text):
    return {m[1]: int(m[2].replace("_", ""), 0) for m in re.finditer(r"const ([A-Z][A-Z0-9_]*): u64 = (0x[0-9a-fA-F_]+|[0-9_]+);", text)}


def numbers(pattern, names):
    """무늬 `nr::A | nr::B`, `222`, `188..=199`, `n @ (1 | 2)`, `329 if ...` 의 번호들"""
    pattern = re.split(r"\bif\b", pattern)[0]
    pattern = re.sub(r"^\s*\w+\s*@", "", pattern).replace("(", " ").replace(")", " ")
    got = set()
    for part in pattern.split("|"):
        part = part.strip()
        m = re.fullmatch(r"(.+?)\.\.=(.+)", part)
        ends = [part] if not m else [m[1].strip(), m[2].strip()]
        vals = []
        for e in ends:
            e = e.split("::")[-1]
            if re.fullmatch(r"0x[0-9a-fA-F_]+|[0-9][0-9_]*", e):
                vals.append(int(e.replace("_", ""), 0))
            elif e in names:
                vals.append(names[e])
        if len(vals) == len(ends):
            got.update(range(vals[0], vals[-1] + 1))
    return got


def call_arms(path, fn):
    """함수 fn의 첫 match(번호로 나누는 것) 갈래들"""
    text = strip(open(path, encoding="utf-8").read())
    m = re.search(r"\bfn %s\b[^;{]*\{" % fn, text)
    if not m:
        return []
    body = block(text, m.start())
    names = consts(text)
    k = re.search(r"\bmatch (number|n|nr|regs\.rax|regs\.orig_rax)\b[^{]*\{", body)
    if not k:
        return []
    return [(numbers(p, names), b) for p, b in arms(block(body, k.start()))]


def only_fails(body):
    """몸이 오류 상수뿐인가요(Ok도, 다른 함수 부르기도 없어요)"""
    rest = re.sub(r"\b(\w+::)*SysError::\w+", "", body)
    rest = re.sub(r"\b(Err|Some)\s*\(", "(", rest)
    return "Err" in body and not re.search(r"\bOk\b|\w+\s*\(|\?", rest)


def implemented():
    have, fails = {}, set()
    tables = [("linux.rs", "call"), ("linuxext.rs", "call")]
    # compat.rs가 부르는 모듈들, 그리고 그 모듈이 모르는 번호를 넘기는 모듈들
    queue = ["compat"]
    for mod in queue:
        text = open(os.path.join(SRC, mod + ".rs"), encoding="utf-8").read()
        for sub in re.findall(r"crate::(\w+)::call\(number, regs\)", text):
            if sub not in queue:
                queue.append(sub)
                tables.append((sub + ".rs", "call"))
    for name, fn in tables:
        path = os.path.join(SRC, name)
        for nums, body in call_arms(path, fn):
            one = re.sub(r"\s+", " ", body.strip().strip("{}").strip())
            if NOT_THERE.match(one):
                continue
            for n in nums:
                if n not in NAMES:
                    continue
                if only_fails(one):
                    fails.add(n)
                else:
                    have.setdefault(n, name)
    # linuxext는 handles에도 있어야 불려요.
    ext = strip(open(os.path.join(SRC, "linuxext.rs"), encoding="utf-8").read())
    listed = set()
    body = block(ext, ext.index("fn handles"))
    names = consts(ext)
    for w in re.findall(r"\b[A-Z][A-Z0-9_]+\b", body):
        if w in names:
            listed.add(names[w])
    have = {n: f for n, f in have.items() if f != "linuxext.rs" or n in listed}
    return have, sorted(n for n in fails if n not in have)


def main():
    have, fails = implemented()
    missing = [n for n in sorted(NAMES) if n not in have and n not in fails]
    per = {}
    for f in have.values():
        per[f] = per.get(f, 0) + 1
    print("implemented: %d of %d (x86_64, 0-462)" % (len(have), len(NAMES)))
    print("by file: " + ", ".join("%s %d" % (f, c) for f, c in sorted(per.items(), key=lambda x: -x[1])))
    print("always fails (not counted): " + (" ".join("%d:%s" % (n, NAMES[n]) for n in fails) or "none"))
    if "--list" in sys.argv:
        print("missing: " + " ".join("%d:%s" % (n, NAMES[n]) for n in missing))
    if "--probe" in sys.argv:
        text = open(sys.argv[sys.argv.index("--probe") + 1], encoding="utf-8", errors="replace").read()
        m = re.search(r"probe-missing:([0-9 ]*)", text)
        if not m:
            print("no probe-missing line in the file")
            return 1
        said = {int(x) for x in m[1].split()}
        k = re.search(r"probe-skipped:([0-9 ]*)", text)
        skipped = {int(x) for x in k[1].split()} if k else set()
        wrong = sorted(n for n in have if n in said)
        extra = sorted(n for n in missing if n not in said and n not in skipped)
        print("runtime ENOSYS but counted: %s" % (" ".join("%d:%s" % (n, NAMES[n]) for n in wrong) or "none"))
        print("answered at run time but not counted: %s" % (" ".join("%d:%s" % (n, NAMES[n]) for n in extra) or "none"))
        return 1 if wrong else 0
    return 0


if __name__ == "__main__":
    sys.exit(main())
