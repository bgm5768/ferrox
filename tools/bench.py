#!/usr/bin/env python3
"""(15단계) 성능 재기: OS를 켜고, 호스트에서 웹 서버에 부하를 주고, OS 안에서 pigz와 csmp bench를 돌려요.

    python3 tools/bench.py                 # CPU 4개 (MYOS_SMP로 바꿔요)
    MYOS_SMP=1 python3 tools/bench.py      # CPU 1개
    python3 tools/bench.py --seconds 10 --clients 32 --rounds 3

호스트에서 tools/httpbench.c를 gcc로 빌드해서 써요(target/httpbench). gcc가 없으면 tools/loadtest.py를 써요.
결과는 한 줄씩 찍고, 마지막에 OS의 `mem`이 알려 주는 잠금 통계(locks 줄)도 찍어요.
"""
import argparse
import os
import re
import shutil
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import run_tests  # noqa: E402

ROOT = run_tests.ROOT


def build_httpbench():
    out = os.path.join(ROOT, "target", "httpbench")
    src = os.path.join(ROOT, "tools", "httpbench.c")
    if shutil.which("gcc") is None:
        return None
    if not os.path.exists(out) or os.path.getmtime(out) < os.path.getmtime(src):
        os.makedirs(os.path.dirname(out), exist_ok=True)
        subprocess.run(["gcc", "-O2", "-o", out, src], check=True)
    return out


def http_load(bench, port, clients, seconds, expect):
    if bench:
        r = subprocess.run([bench, "-p", str(port), "-c", str(clients), "-t", str(seconds), "-e", expect],
                           capture_output=True, text=True)
        text = r.stdout.strip()
    else:
        r = subprocess.run([sys.executable, os.path.join(ROOT, "tools", "loadtest.py"),
                            "http://127.0.0.1:%d/" % port, "--clients", str(clients),
                            "--seconds", str(seconds), "--expect", expect], capture_output=True, text=True)
        text = r.stdout.strip()
    m = re.search(r"\((\d+) requests/s\), (\d+) failed", text)
    return (int(m.group(1)), int(m.group(2))) if m else (0, -1), text


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--seconds", type=float, default=10)
    ap.add_argument("--clients", type=int, default=32)
    ap.add_argument("--rounds", type=int, default=3)
    ap.add_argument("--mode", default="bios")
    ap.add_argument("--skip-pigz", action="store_true")
    ap.add_argument("--extra", action="append", default=[], help="OS 안에서 더 돌릴 명령")
    args = ap.parse_args()

    cpus = os.environ.get("MYOS_SMP", "4")
    bench = build_httpbench()
    subprocess.run(["cargo", "build", "-q"], cwd=ROOT, check=True)
    disk = os.path.join(ROOT, "target", "bench-disk.img")
    with open(disk, "wb") as f:
        f.truncate(4 * 1024 * 1024)
    m = run_tests.Machine(args.mode, disk)
    try:
        if not m.wait_for(run_tests.PROMPT, 0, 120) or not m.wait_for(r"TCP 포트 8081", 0, 60):
            print("bench: OS가 켜지지 않았어요")
            return 1
        time.sleep(2)
        print("bench: CPU %s개, %s, 동시 연결 %d, %g초씩 %d번" % (cpus, args.mode, args.clients, args.seconds, args.rounds))
        results = {}
        for name, port, expect in (("web (cepoll, epoll 하나)", 5581, "hello from my_os"),
                                   ("www (busybox httpd, 요청마다 fork)", 5582, "")):
            rates = []
            for _ in range(args.rounds):
                (rate, failed), text = http_load(bench, port, args.clients, args.seconds, expect)
                print("  " + text)
                rates.append(rate if failed == 0 else -rate)
            results[name] = rates
        for cmd in args.extra:
            print("  $ " + cmd)
            print("    " + (m.run(cmd, 300) or "(시간 초과)").strip().replace("\n", "\n    "))
        if not args.skip_pigz:
            m.run("seq 1 1000000 > /tmp/n.txt", 60)
            for threads in ("1", cpus):
                best = None
                for _ in range(3):
                    out = m.run("ctime pigz -9 -p %s -k -f /tmp/n.txt" % threads, 120) or ""
                    mm = re.search(r"real ([\d.]+) s", out)
                    if mm:
                        best = min(best or 1e9, float(mm.group(1)))
                results["pigz -9 -p %s (best of 3, s)" % threads] = best
            out = m.run("csmp bench", 120) or ""
            print("  " + out.strip())
        out = m.run("mem", 30) or ""
        for line in out.split("\n"):
            if re.match(r"\s*(cpus|locks|lock )", line):
                print("  " + line.strip())
        print("bench 요약 (CPU %s개):" % cpus)
        for k, v in results.items():
            print("  %-40s %s" % (k, v))
        return 0
    finally:
        m.quit()


if __name__ == "__main__":
    raise SystemExit(main())
