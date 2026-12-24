"""(53단계) `ferrox` 명령.

  ferrox run -- uname -a                    VM을 켜서 명령 하나를 돌리고 꺼요
  ferrox up box; ferrox exec box -- ls /; ferrox down box

끝낸 값은 docker와 같은 약속이에요: 명령의 값 그대로, 시그널이면 128+번호, 시간이 다 되면 124,
Ferrox 쪽 문제면 125, 실행할 수 없는 파일이면 126, 없는 명령이면 127, Ctrl-C면 130.

게스트가 쓴 글(기록, 콘솔, 오류 말)은 제어 글자를 눈에 보이게 바꿔서 찍어요. 명령의 stdout·stderr만 그대로 넘겨요
(--json이면 그것도 JSON 글이 돼요).
"""

import argparse
import os
import stat
import sys
import tempfile
import time

from . import proto, state
from .errors import CommandError, FerroxError, VMError
from .vm import MAX_OUTPUT, VM, read_log

TIMED_OUT, FAILED, CANNOT_RUN, NOT_FOUND, INTERRUPTED = 124, 125, 126, 127, 130


def say(msg):
    print("ferrox: " + proto.clean(msg), file=sys.stderr)


def number(low, high, kind=float):
    def parse(s):
        v = kind(s)
        if not low <= v <= high:
            raise argparse.ArgumentTypeError("must be between %s and %s" % (low, high))
        return v
    parse.__name__ = "number"
    return parse


def size(s):
    """ "16M" → 바이트"""
    mult = {"K": 1 << 10, "M": 1 << 20, "G": 1 << 30}.get(s[-1:].upper(), 1)
    digits = s[:-1] if mult > 1 else s
    if not digits.isdigit():
        raise argparse.ArgumentTypeError("bad size %r (use for example 500K or 16M)" % s)
    return int(digits) * mult


def env_pair(s):
    k, eq, v = s.partition("=")
    if not eq or not k:
        raise argparse.ArgumentTypeError("use NAME=VALUE")
    return k, v


def make_parser():
    ap = argparse.ArgumentParser(prog="ferrox", description="Run commands inside small Ferrox VMs. Every file, program and connection the command uses is written to a kernel log.",
                                 epilog="Exit code of run/exec: that of the command; 128+N if signal N killed it; 124 time is up; 125 Ferrox failed; 126 cannot run; 127 command not found.")
    sub = ap.add_subparsers(dest="cmd", metavar="COMMAND", required=True)

    vm = argparse.ArgumentParser(add_help=False)
    g = vm.add_argument_group("VM options")
    g.add_argument("--image", choices=("core", "full"), default="core", help="core: small (default); full: with Python, git, bash and more")
    g.add_argument("--memory", default=None, metavar="SIZE", help="memory of the VM (default 256M, full image 512M)")
    g.add_argument("--cpus", type=number(1, 64, int), default=1, metavar="N", help="number of CPUs (default 1)")
    g.add_argument("--network", action="store_true", help="give the VM a network card (default: no network at all)")
    g.add_argument("--kernel", metavar="FILE", help="kernel file (default: $FERROX_KERNEL, then the one built in this repository)")
    g.add_argument("--initrd", metavar="FILE", help="initrd file (default: $FERROX_INITRD, then the built one)")
    g.add_argument("--root-disk", metavar="FILE", help="use this disk image as / instead of the initrd")
    g.add_argument("--data-disk", metavar="FILE", help="attach this disk image (the VM mounts it on /disk)")
    g.add_argument("--read-only", action="store_true", help="attach the root disk read-only")
    g.add_argument("--audit-log", metavar="FILE", help="keep the whole kernel log in this new file (one JSON object per line)")
    g.add_argument("--accel", choices=("auto", "kvm", "tcg"), default="auto", help="auto uses KVM when /dev/kvm works")
    g.add_argument("--backend", choices=("qemu", "firecracker"), default="qemu", help="firecracker is not tested yet")

    ex = argparse.ArgumentParser(add_help=False)
    g = ex.add_argument_group("command options")
    g.add_argument("-u", "--user", metavar="USER", help="run as this user name or number (default root)")
    g.add_argument("-C", "--cwd", metavar="DIR", help="start in this directory (absolute path)")
    g.add_argument("-e", "--env", action="append", type=env_pair, default=[], metavar="NAME=VALUE", help="set an environment variable (repeat for more)")
    g.add_argument("-t", "--timeout", type=number(0.001, 1e9), metavar="SECONDS", help="kill the command and all its children after this time")
    g.add_argument("-p", "--policy", action="append", default=[], metavar="FILE", help="policy file on this computer (repeat to stack)")
    g.add_argument("-P", "--policy-name", action="append", default=[], metavar="NAME", help="policy inside the VM: /etc/ferrox/policy/NAME.policy")
    g.add_argument("-i", "--stdin", action="store_true", help="pass standard input to the command (default: empty input)")
    g.add_argument("-s", "--shell", action="store_true", help="the command is one string for /bin/sh")
    g.add_argument("--max-output", type=size, default=MAX_OUTPUT, metavar="SIZE", help="with --json: keep at most this much output (default 16M)")
    g.add_argument("--json", action="store_true", help="print one JSON object with the result, output and kernel log")
    g.add_argument("--audit", action="store_true", help="print what the command did (kernel log lines) to standard error")
    g.add_argument("--no-audit", action="store_true", help="with --json: leave the kernel log out")

    p = sub.add_parser("run", parents=[vm, ex], help="start a VM, run one command in it, stop the VM", usage="ferrox run [options] -- COMMAND [ARG...]")
    p.add_argument("command", nargs="*", metavar="COMMAND")
    p.set_defaults(func=do_run)

    p = sub.add_parser("up", parents=[vm], help="start a VM that keeps running until `ferrox down`")
    p.add_argument("name", metavar="NAME")
    p.add_argument("--json", action="store_true")
    p.set_defaults(func=do_up)

    p = sub.add_parser("exec", parents=[ex], help="run a command in a running VM", usage="ferrox exec NAME [options] -- COMMAND [ARG...]")
    p.add_argument("name", metavar="NAME")
    p.add_argument("command", nargs="*", metavar="COMMAND")
    p.set_defaults(func=do_exec)

    p = sub.add_parser("audit", help="print the kernel log of a VM (one JSON object per line)")
    p.add_argument("name", metavar="NAME")
    p.add_argument("-f", "--follow", action="store_true", help="wait for new lines")
    p.add_argument("--job", type=number(1, 2 ** 63, int), metavar="N", help="only lines of this job (exec --json shows the number)")
    p.add_argument("--since", type=number(0, 2 ** 63, int), default=0, metavar="SEQ", help="start at this line number")
    p.set_defaults(func=do_audit)

    p = sub.add_parser("ps", help="list VMs")
    p.add_argument("--json", action="store_true")
    p.set_defaults(func=do_ps)

    p = sub.add_parser("console", help="print what the VM wrote to its serial console")
    p.add_argument("name", metavar="NAME")
    p.add_argument("-f", "--follow", action="store_true", help="wait for more")
    p.set_defaults(func=do_console)

    p = sub.add_parser("put", help="copy one file into a VM")
    p.add_argument("name", metavar="NAME")
    p.add_argument("local", metavar="LOCAL", help="file on this computer, or - for standard input")
    p.add_argument("remote", metavar="REMOTE", help="absolute path in the VM; ending in / means that directory")
    p.set_defaults(func=do_put)

    p = sub.add_parser("get", help="copy one file out of a VM")
    p.add_argument("name", metavar="NAME")
    p.add_argument("remote", metavar="REMOTE", help="absolute path in the VM")
    p.add_argument("local", metavar="LOCAL", help="file or directory on this computer, or - for standard output")
    p.add_argument("--max-size", type=size, default=1 << 30, metavar="SIZE", help="stop when the file is larger (default 1G)")
    p.set_defaults(func=do_get)

    p = sub.add_parser("down", help="stop a VM and delete its files")
    p.add_argument("name", metavar="NAME")
    p.set_defaults(func=do_down)
    return ap


# ---------------------------------------------------------------- run, up, exec

def start_vm(a, name=None):
    return VM.start(image=a.image, kernel=a.kernel, initrd=a.initrd, root_disk=a.root_disk, data_disk=a.data_disk, root_readonly=a.read_only,
                    memory=a.memory or ("512M" if a.image == "full" else "256M"), cpus=a.cpus, network=a.network, backend=a.backend, accel=a.accel,
                    audit_log=a.audit_log, name=name)


def execute(vm, a):
    """명령을 돌리고 결과를 찍어요. 끝낸 값을 돌려줘요."""
    if a.shell:
        if len(a.command) != 1:
            raise FerroxError("--shell needs exactly one string, for example: --shell -- 'ls | wc -l'")
        argv = a.command[0]
    else:
        argv = a.command
    kw = dict(user=a.user, cwd=a.cwd, env=dict(a.env), timeout=a.timeout, policy=a.policy and [policy_file(p) for p in a.policy] or None,
              policy_name=a.policy_name or None, stdin=sys.stdin.fileno() if a.stdin else None)
    if a.json:
        r = vm.run(argv, max_output=a.max_output, audit=not a.no_audit, **kw)
        print(r.to_json(), flush=True)
    else:
        def to(stream):
            def write(data):
                stream.buffer.write(data)
                stream.buffer.flush()
            return write
        r = vm.run(argv, max_output=0, on_stdout=to(sys.stdout), on_stderr=to(sys.stderr), audit=a.audit, **kw)
        for d in r.audit:
            print(proto.dump_json(d), file=sys.stderr)
        if r.timed_out:
            say("time is up (%g s); the command was killed" % a.timeout)
    if r.timed_out:
        return TIMED_OUT
    if r.signal is not None:
        return 128 + r.signal
    return r.exit_code & 0xFF


def policy_file(path):
    import pathlib

    if "/" not in path and not os.path.exists(path):        # sandbox -f agent처럼 이름만 적었어요
        raise FerroxError("no policy file %s here; for a policy inside the VM use -P %s" % (path, path))
    return pathlib.Path(path)       # 언제나 파일 이름으로 봐요(빈칸이 있어도 정책 글이 아니에요)


def need_command(a):
    if not a.command:
        raise FerroxError("no command given; write it after --, for example: ferrox %s -- uname -a" % ("run" if a.cmd == "run" else "exec NAME"))


def do_run(a):
    need_command(a)
    with start_vm(a) as vm:
        return execute(vm, a)


def do_exec(a):
    need_command(a)
    return execute(VM.attach(a.name), a)


def do_up(a):
    state.check_name(a.name)
    vm = start_vm(a, name=a.name)
    try:
        vm.detach()
    except BaseException:
        vm.stop(sync=False)
        raise
    if a.json:
        print(proto.dump_json({"name": a.name, "pid": vm.pid, "vsock": vm.uds, "audit": vm.audit_path, "boot_seconds": round(vm.boot_time, 3)}))
    else:
        print("%s is running (ready in %.2f s). Try: ferrox exec %s -- uname -a" % (a.name, vm.boot_time, a.name))
    return 0


# ---------------------------------------------------------------- 보기

def known(name):
    d = state.vm_dir(name)
    if not os.path.isdir(d):
        raise FerroxError("no VM named '%s' (see: ferrox ps)" % name)
    return d


def do_audit(a):
    d = known(a.name)
    if state.running(d):
        lines = VM.attach(a.name).audit(follow=a.follow, since=a.since, job=a.job)
    else:
        lines = (v for _raw, v in read_log(state.info(d).get("audit_path") or os.path.join(d, "audit.jsonl"), a.since)
                 if (proto.as_int(v.get("seq")) is None or v["seq"] >= a.since) and (a.job is None or v.get("job") == a.job))
    for v in lines:
        print(proto.dump_json(v), flush=a.follow)
    return 0


def do_ps(a):
    rows = []
    for n in state.names():
        d = os.path.join(state.base_dir(), n)
        v = state.info(d)
        alive = state.running(d)
        last = None
        for line in state.tail(os.path.join(d, "audit.jsonl") if not v.get("audit_path") else v["audit_path"], 70000).split(b"\n"):
            m = proto.parse_json(line) if line else None
            if m is not None and proto.as_int(m.get("seq")) is not None:
                last = m["seq"]
        rows.append({"name": n, "state": "running" if alive else "starting" if alive is None else "stopped", "pid": v.get("pid"), "vm_pid": v.get("vm_pid"),
                     "image": v.get("image"), "memory_mib": v.get("memory"), "cpus": v.get("cpus"), "network": v.get("network"),
                     "uptime": round(time.time() - v["created"], 1) if alive and v.get("created") else None,
                     "audit_lines": None if last is None else last + 1, "vsock": os.path.join(d, "v.sock"), "reason": v.get("reason")})
    if a.json:
        print(proto.dump_json(rows))
        return 0
    fmt = "%-20s %-9s %8s %-5s %8s %4s %-3s %9s %8s"
    print(fmt % ("NAME", "STATE", "PID", "IMAGE", "MEMORY", "CPUS", "NET", "UPTIME", "LOG"))
    for r in rows:
        up = r["uptime"]
        print(proto.clean(fmt % (r["name"], r["state"], r["pid"] or "-", r["image"] or "-", "%sM" % r["memory_mib"] if r["memory_mib"] else "-", r["cpus"] or "-",
                                 "yes" if r["network"] else "no", "-" if up is None else "%d:%02d:%02d" % (up // 3600, up // 60 % 60, up % 60),
                                 "-" if r["audit_lines"] is None else r["audit_lines"])))
    return 0


def do_console(a):
    d = known(a.name)
    path = os.path.join(d, "console.log")
    try:
        f = open(path, "rb")
    except FileNotFoundError:
        raise FerroxError("%s has no console log yet" % a.name) from None
    import codecs

    dec = codecs.getincrementaldecoder("utf-8")("replace")
    with f:
        while True:
            data = f.read(65536)
            if data:
                sys.stdout.write(proto.clean(dec.decode(data)))
                sys.stdout.flush()
                continue
            if not a.follow or not state.running(d):
                return 0
            time.sleep(0.1)
            try:
                if os.stat(path).st_ino != os.fstat(f.fileno()).st_ino:     # 다 차서 새 파일로 넘어갔어요
                    f.close()
                    f = open(path, "rb")
            except FileNotFoundError:
                return 0


# ---------------------------------------------------------------- put, get

def do_put(a):
    remote = a.remote
    if not remote.startswith("/"):
        raise FerroxError("the path in the VM must be absolute: %s" % remote)
    if a.local == "-":
        if remote.endswith("/"):
            raise FerroxError("give a file name in the VM when the input is -")
        VM.attach(a.name).write_file(remote, sys.stdin.fileno())
        return 0
    if os.path.isdir(a.local):      # 폴더는 fdopen이 까닭 모를 오류를 내서 먼저 봐요
        raise FerroxError("%s is a directory; pack it: tar c DIR | ferrox exec NAME -i -- tar x -C /tmp" % a.local)
    fd = os.open(a.local, os.O_RDONLY | os.O_CLOEXEC)
    with os.fdopen(fd, "rb", 0) as f:
        st = os.fstat(f.fileno())
        if remote.endswith("/"):
            remote += os.path.basename(a.local)
        VM.attach(a.name).write_file(remote, f, mode=stat.S_IMODE(st.st_mode) & 0o777 if stat.S_ISREG(st.st_mode) else None)
    return 0


def do_get(a):
    """게스트가 정할 수 있는 것은 파일의 내용뿐이에요. 어디에 어떤 이름으로 쓸지는 이 명령줄이 정해요."""
    vm = VM.attach(a.name)
    remote = vm._guest_path(a.remote)
    argv = ["/bin/sh", "-c", 'exec cat < "$1"', "sh", remote]
    left = [a.max_size]

    def sink(f):
        def write(data):
            left[0] -= len(data)
            if left[0] < 0:
                raise FerroxError("%s is larger than %d bytes (see --max-size)" % (a.remote, a.max_size))
            f.write(data)
        return write

    errs = []
    if a.local == "-":
        r = vm.run(argv, audit=False, max_output=0, on_stdout=sink(sys.stdout.buffer), on_stderr=lambda d: len(errs) < 16 and errs.append(d[:500]))
        sys.stdout.buffer.flush()
        r.stderr = b"".join(errs)
        vm._file_error(r, a.remote)
        return 0
    local = a.local
    if os.path.isdir(local):
        name = os.path.basename(remote)
        if name in ("", ".", ".."):
            raise FerroxError("give a file name for the copy: %s has no file name" % a.remote)
        local = os.path.join(local, name)
    if os.path.isdir(local):
        raise FerroxError("%s is a directory" % local)
    # 새 임시 파일(0600)에 다 받은 뒤 이름을 바꿔요. 그 자리에 링크가 있어도 링크가 가리키는 파일에는 쓰지 않아요.
    parent = os.path.dirname(os.path.abspath(local))
    fd, tmp = tempfile.mkstemp(prefix=".ferrox-get-", dir=parent)
    try:
        with os.fdopen(fd, "wb") as f:
            r = vm.run(argv, audit=False, max_output=0, on_stdout=sink(f), on_stderr=lambda d: len(errs) < 16 and errs.append(d[:500]))
            r.stderr = b"".join(errs)
            vm._file_error(r, a.remote)
            mask = os.umask(0)
            os.umask(mask)
            os.fchmod(f.fileno(), 0o666 & ~mask)
        os.replace(tmp, local)
    except BaseException:
        os.unlink(tmp)
        raise
    return 0


def do_down(a):
    import signal

    d = known(a.name)
    v = state.info(d)
    if state.running(d):
        vm = VM.attach(a.name)
        if vm._disk:
            try:
                vm.run(["sync"], timeout=10, audit=False)
            except FerroxError:
                pass
        # pid가 다른 프로그램에게 다시 쓰였을 수 있어요. pidfd를 먼저 잡고, 그 뒤에도 자물쇠가 잡혀 있으면 우리 것이 맞아요.
        pid = proto.as_int(v.get("pid"), 2)
        if pid is None:
            raise FerroxError("%s has no process number yet; try again" % a.name)
        try:
            fd = os.pidfd_open(pid)
        except ProcessLookupError:
            fd = None
        if fd is not None and state.running(d):
            import select

            signal.pidfd_send_signal(fd, signal.SIGTERM)
            if not select.select([fd], [], [], 10)[0]:
                signal.pidfd_send_signal(fd, signal.SIGKILL)
                select.select([fd], [], [], 5)
        if fd is not None:
            os.close(fd)
    if os.path.isdir(d):
        state.remove(d)
    return 0


def main(argv=None):
    argv = list(sys.argv[1:] if argv is None else argv)
    command = None
    if "--" in argv and argv[0] in ("run", "exec"):     # -- 뒤는 무엇이든 명령이에요
        i = argv.index("--")
        argv, command = argv[:i], argv[i + 1:]
    a = make_parser().parse_args(argv)
    if command is not None:
        a.command = a.command + command
    as_json = getattr(a, "json", False)
    try:
        code = a.func(a)
        sys.stdout.flush()
        return code
    except KeyboardInterrupt:
        return INTERRUPTED
    except BrokenPipeError:
        # `ferrox audit x | head`처럼 읽던 쪽이 닫았어요. 파이썬이 끝날 때 또 쓰려다 불평하지 않게 해요.
        os.dup2(os.open(os.devnull, os.O_WRONLY), sys.stdout.fileno())
        return 128 + 13
    except (FerroxError, OSError, ValueError) as e:
        err = {"kind": e.kind, "errno": e.errno, "message": e.message} if isinstance(e, CommandError) else {"kind": "vm" if isinstance(e, VMError) else "ferrox", "message": str(e)}
        if as_json:
            print(proto.dump_json({"error": err}), flush=True)
        else:
            say(str(e))
            if isinstance(e, VMError) and e.console:
                print("--- last lines of the VM console ---\n" + "\n".join(e.console.splitlines()[-15:]), file=sys.stderr)
        if isinstance(e, CommandError):
            return {"not-found": NOT_FOUND, "denied": CANNOT_RUN, "exec": CANNOT_RUN}.get(e.kind, FAILED)
        return FAILED
