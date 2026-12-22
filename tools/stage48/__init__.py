"""(48단계) 리눅스 호환 시험: 기능마다 파일 하나, 모두 `run(m, check)`. m은 root로 로그인한 Machine이에요."""
from . import ns, ptrace, seccomp, timer, trap, xattr


def run(m, report):
    def check(name, passed, out=""):
        report(name, bool(passed), out)

    trap.run(m, check)
    ptrace.run(m, check)
    trap.run_strace(m, check)
    seccomp.run(m, check)
    timer.run(m, check)
    ns.run(m, check)
    xattr.run(m, check)
