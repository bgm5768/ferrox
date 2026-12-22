"""(53단계) QEMU 명령줄 만들기. vsock 장치는 vhost-user로 우리 백엔드(vhost_vsock.py)가 맡아요."""

import os
import re
import shutil

from .errors import FerroxError

# QEMU가 게스트에게 뚫려도 호스트에서 할 수 있는 일을 줄여요(seccomp): 새 프로그램 실행, 권한 올리기 같은 것을 막아요.
SANDBOX = "on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny"


def parse_memory(v):
    """ "256M", "1G", 256(MiB) → MiB"""
    if isinstance(v, int) and not isinstance(v, bool):
        n = v
    else:
        m = re.fullmatch(r"(\d{1,7})\s*([MmGg]?)(?:i?[Bb])?", str(v))
        if not m:
            raise FerroxError("bad memory size %r (use for example 256M or 1G)" % (v,))
        n = int(m[1]) * (1024 if m[2] in ("G", "g") else 1)
    if not 48 <= n <= 1024 * 1024:
        raise FerroxError("memory must be between 48M and 1024G")
    return n


def pick_accel(accel):
    if accel not in ("auto", "kvm", "tcg"):
        raise FerroxError("accel must be auto, kvm or tcg, not %r" % (accel,))
    if accel == "auto":
        return "kvm" if os.access("/dev/kvm", os.R_OK | os.W_OK) else "tcg"
    return accel


def _opt(path):
    """QEMU 옵션 안의 경로: 쉼표는 두 번 써야 다른 옵션으로 읽히지 않아요."""
    return path.replace(",", ",,")


def binary():
    q = os.environ.get("FERROX_QEMU") or "qemu-system-x86_64"
    path = shutil.which(q)
    if not path:
        raise FerroxError("%s not found (install QEMU, or set FERROX_QEMU)" % q)
    return path


def command(conf, vsock_fd):
    """conf(vm.py가 만들어요)로 QEMU 명령줄을 만들어요. vsock_fd는 백엔드와 이어진 소켓이에요."""
    mem = "%dM" % conf["memory"]
    kvm = conf["accel"] == "kvm"
    pc = conf["machine"] == "pc"
    append = [conf["cmdline"]] if conf["cmdline"] else []
    cmd = [conf["qemu"]]
    if pc:
        cmd += ["-M", "pc"]
    else:
        cmd += ["-M", "microvm,x-option-roms=off,isa-serial=on,rtc=on,pit=on,pic=on,acpi=off,pcie=off",
                "-global", "virtio-mmio.force-legacy=false"]
    kind = "pci" if pc else "device"
    cmd += ["-nodefaults", "-no-user-config", "-display", "none", "-no-reboot", "-sandbox", SANDBOX,
            "-kernel", conf["kernel"], "-m", mem, "-smp", str(conf["cpus"]),
            "-accel", "kvm" if kvm else "tcg", "-cpu", "host" if kvm else "qemu64,+smep,+umip",
            # vhost-user 백엔드가 게스트 메모리를 같이 봐야 해서 공유 메모리(memfd)로 줘요
            "-object", "memory-backend-memfd,id=mem,size=%s,share=on" % mem, "-machine", "memory-backend=mem",
            "-chardev", "stdio,id=con,signal=off", "-serial", "chardev:con",
            "-chardev", "socket,id=vs,fd=%d" % vsock_fd, "-device", "vhost-user-vsock-%s,chardev=vs" % kind]
    if conf["initrd"]:
        cmd += ["-initrd", conf["initrd"]]
    # 디스크는 붙인 순서대로 vda, vdb예요. 루트가 먼저예요.
    if conf["root_disk"]:
        ro = conf["root_readonly"]
        cmd += ["-drive", "id=root,file=%s,format=raw,if=none%s" % (_opt(conf["root_disk"]), ",readonly=on" if ro else ""),
                "-device", "virtio-blk-%s,drive=root" % kind]
        append.insert(0, "root=/dev/vda" + (" ro" if ro else ""))
    if conf["data_disk"]:
        cmd += ["-drive", "id=data,file=%s,format=raw,if=none" % _opt(conf["data_disk"]), "-device", "virtio-blk-%s,drive=data" % kind]
    if conf["network"]:
        cmd += ["-netdev", "user,id=net0", "-device", "virtio-net-%s,netdev=net0" % kind]
    if append:
        cmd += ["-append", " ".join(append)]
    return cmd + list(conf["extra_args"])
