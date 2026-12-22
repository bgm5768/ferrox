#!/usr/bin/env python3
"""(22단계) 부팅 시간과 메모리 재기.

QEMU를 여러 번 켜서 두 가지 시간을 재요.
  login   QEMU 프로세스를 띄운 순간부터 시리얼에 로그인 화면("login:")이 뜰 때까지 (호스트 시계, 전원 넣기부터)
  kernel  커널에 들어온 순간부터 첫 사용자 프로그램을 띄우기 직전까지 (커널이 TSC로 재서 "[boot]" 줄로 알려 줘요)
그리고 그때 커널이 쓰고 있는 메모리(물리 프레임)도 읽어요.

    python3 tools/boot_time.py                  microvm, pvh, bios를 3번씩
    python3 tools/boot_time.py microvm -n 10    microvm만 10번
    python3 tools/boot_time.py --check          예산(BUDGET)을 넘으면 실패(종료 코드 1)

/dev/kvm을 쓸 수 있으면 KVM으로 켜요(MYOS_ACCEL=kvm을 러너에 넘겨요). MYOS_ACCEL=tcg로 끌 수 있어요.
KVM이 없으면 QEMU가 CPU를 소프트웨어로 흉내 내서(TCG) 훨씬 느려요. 결과 표에 어느 쪽인지 적어요.
"""

import os
import re
import select
import signal
import statistics
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RUNNER = os.path.join(ROOT, "target", "debug", "my_os")

# 예산: (가속, 모드) -> (로그인까지 초, 커널 시간 ms, 메모리 KiB). 이걸 넘으면 --check가 실패해요.
# TCG 숫자는 이 저장소의 자동 테스트 컴퓨터에서 잰 값의 약 3배로 넉넉하게 잡았어요.
# KVM 예산은 아직 KVM에서 재 본 적이 없어서 목표(Firecracker의 125 ms)보다 넉넉하게 둬요. 재 보면 줄여요.
# (40단계) 메모리 예산 256 MiB → 32 MiB: 힙을 켤 때 다 잡지 않아서 켤 때 쓰는 메모리가 약 5 MiB예요.
BUDGET = {
    ("tcg", "microvm"): (2.0, 1500, 32 * 1024),
    ("tcg", "pvh"): (4.0, 3000, 32 * 1024),
    ("tcg", "bios"): (60.0, 3000, 32 * 1024),
    ("kvm", "microvm"): (0.5, 300, 32 * 1024),
    ("kvm", "pvh"): (2.0, 1000, 32 * 1024),
    ("kvm", "bios"): (10.0, 1000, 32 * 1024),
}

BOOT_LINE = re.compile(rb"\[boot\] kernel entry -> first program: (\d+)\.(\d+) ms, memory in use (\d+) KiB of (\d+) KiB")


def accel():
    a = os.environ.get("MYOS_ACCEL")
    if a in ("kvm", "tcg"):
        return a
    try:
        fd = os.open("/dev/kvm", os.O_RDWR)
        os.close(fd)
        return "kvm"
    except OSError:
        return "tcg"


def boot_once(mode, timeout=120, extra=(), env_extra=None):
    """한 번 켜서 (login까지 초, 커널 ms, 메모리 KiB, 전체 시리얼 출력)을 돌려줘요. 실패하면 앞의 셋이 None."""
    disk = tempfile.NamedTemporaryFile(prefix="boottime-", suffix=".img", delete=False)
    disk.close()
    os.remove(disk.name)  # 러너가 빈 디스크를 새로 만들어요
    # 다른 QEMU(자동 테스트)와 포트가 겹치지 않게 포트 전달 없는 네트워크를 써요.
    # 포트 전달 없는 네트워크 카드(다른 QEMU와 호스트 포트가 겹치지 않게). (23단계) microvm은 PCI가 없어서 virtio-mmio 카드예요.
    nic = "virtio-net-device" if mode == "microvm" else "virtio-net-pci"
    env = dict(os.environ, MYOS_ACCEL=accel(), MYOS_DISK=disk.name, MYOS_NET="-netdev user,id=n0 -device %s,netdev=n0" % nic)
    env.update(env_extra or {})
    start = time.monotonic()
    # (23단계) 새 프로세스 묶음으로 띄워서 끝날 때 실행기와 QEMU를 같이 끝내요(실행기만 끝내면 QEMU가 남아 돌았어요).
    proc = subprocess.Popen([RUNNER, mode, "-display", "none", *extra], cwd=ROOT, env=env,
                            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                            start_new_session=True)
    out = b""
    login = kernel = mem = None
    try:
        fd = proc.stdout.fileno()
        while time.monotonic() - start < timeout:
            ready, _, _ = select.select([fd], [], [], 0.2)
            if not ready:
                if proc.poll() is not None:
                    break
                continue
            data = os.read(fd, 65536)
            if not data:
                break
            out += data
            if kernel is None:
                m = BOOT_LINE.search(out)
                if m:
                    kernel = int(m.group(1)) + int(m.group(2)) / 1000
                    mem = int(m.group(3))
            if b"login:" in out:
                login = time.monotonic() - start
                break
    finally:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        proc.wait()
        if os.path.exists(disk.name):
            os.remove(disk.name)
    return login, kernel, mem, out.decode(errors="replace")


def measure(mode, runs=3, extra=(), env_extra=None):
    """여러 번 켜서 중앙값을 돌려줘요: (login 초, 커널 ms, 메모리 KiB, 성공 횟수, 마지막 출력)."""
    logins, kernels, mems = [], [], []
    last = ""
    for _ in range(runs):
        login, kernel, mem, last = boot_once(mode, extra=extra, env_extra=env_extra)
        if login is None or kernel is None:
            continue
        logins.append(login)
        kernels.append(kernel)
        mems.append(mem)
    if not logins:
        return None, None, None, 0, last
    return statistics.median(logins), statistics.median(kernels), statistics.median(mems), len(logins), last


def main():
    argv = sys.argv[1:]
    check = "--check" in argv
    argv = [a for a in argv if a != "--check"]
    runs = 3
    if "-n" in argv:
        i = argv.index("-n")
        runs = int(argv[i + 1])
        del argv[i:i + 2]
    modes = argv or ["microvm", "pvh", "bios"]
    subprocess.run(["cargo", "build", "-q"], cwd=ROOT, check=True)
    a = accel()
    print("accelerator: %s (%s)" % (a, "hardware virtualization" if a == "kvm" else "software CPU emulation, much slower than KVM"))
    print("%-8s %6s %12s %13s %12s" % ("mode", "runs", "login (s)", "kernel (ms)", "memory (MiB)"))
    failed = False
    for mode in modes:
        login, kernel, mem, ok, last = measure(mode, runs)
        if login is None:
            print("%-8s %6s   did not reach the login prompt. last serial output:\n%s" % (mode, "0/%d" % runs, last[-1500:]))
            failed = True
            continue
        print("%-8s %6s %12.3f %13.1f %12.1f" % (mode, "%d/%d" % (ok, runs), login, kernel, mem / 1024))
        budget = BUDGET.get((a, mode))
        if budget and (login > budget[0] or kernel > budget[1] or mem > budget[2]):
            print("         over budget: login <= %.1f s, kernel <= %d ms, memory <= %d MiB" % (budget[0], budget[1], budget[2] // 1024))
            failed = True
    if check and failed:
        sys.exit(1)


if __name__ == "__main__":
    main()
