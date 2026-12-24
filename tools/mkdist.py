#!/usr/bin/env python3
"""(42단계) 배포 파일 모으기: target/dist/에 microVM용 파일 두 개(커널, 램디스크)와 PC용 ISO를 놓아요.

    python3 tools/mkdist.py              release로 빌드하고(MYOS_INITRD_XZ=1) target/dist/를 채워요
    python3 tools/mkdist.py --no-build   지금 있는 release 빌드 결과로만 채워요
    python3 tools/mkdist.py --plain      램디스크를 압축하지 않은 이미지로 ISO를 만들어요(xz를 못 푸는 커널 시험용)
    python3 tools/mkdist.py --json       만든 파일의 크기를 JSON으로도 찍어요

만드는 파일 (VER는 kernel/src/procfs.rs의 RELEASE 앞 숫자, 예: 42)
  ferrox-VER-vmlinux           심볼을 뺀 PVH 커널. Firecracker, Cloud Hypervisor, QEMU -kernel이 바로 켜요.
  ferrox-VER-core-initrd.xz    핵심판 램디스크(xz -9e, CRC32). 커널이 켤 때 풀어요.
  ferrox-VER-full-initrd.xz    전체판 램디스크
  ferrox-VER-core.iso          PC용 ISO(BIOS와 UEFI). CD나 VM의 CD 드라이브로 켜요. tools/mkiso.py가 만들어요.
                               안의 커널과 램디스크는 위 두 파일과 같은 바이트예요(ISO 안에 한 벌만 들어 있어요).
  ferrox-VER-full.iso
  SHA256SUMS

microVM에서 켜기: 커널 파일과 램디스크 파일을 그대로 넘겨요. 예) QEMU
  qemu-system-x86_64 -M microvm,acpi=off -m 48M -global virtio-mmio.force-legacy=false -nodefaults -no-user-config -display none \\
    -kernel ferrox-VER-vmlinux -initrd ferrox-VER-core-initrd.xz -append "console=ttyS0 ferrox.quiet=1" -serial stdio
acpi=off가 없으면 QEMU가 디스크와 네트워크 카드의 자리를 명령줄로 안 알려 줘서 둘 다 안 보여요. 전체판은 -m 128M부터예요.
ferrox.quiet=1은 커널 메시지가 로그인한 화면에 섞이지 않게 해요.
"""

import hashlib
import json
import os
import re
import shutil
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DIST = os.path.join(ROOT, "target", "dist")


def version():
    text = open(os.path.join(ROOT, "kernel", "src", "procfs.rs"), encoding="utf-8").read()
    m = re.search(r'pub const RELEASE: &str = "(\d+)\.', text)
    return m.group(1) if m else "dev"


def images(env, build):
    if build:
        subprocess.run(["cargo", "build", "-q", "--release"], cwd=ROOT, env=env, check=True)
    out = subprocess.run(["cargo", "run", "-q", "--release", "--", "images", "list"], cwd=ROOT, env=env,
                         check=True, capture_output=True, text=True).stdout
    return dict(line.split("=", 1) for line in out.splitlines() if "=" in line)


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def main():
    argv = sys.argv[1:]
    plain = "--plain" in argv
    env = dict(os.environ, MYOS_INITRD_XZ="0" if plain else "1")
    env.pop("MYOS_TEST_IMAGE", None)
    paths = images(env, "--no-build" not in argv)
    if paths.get("test_image") == "1":
        raise SystemExit("the build has test programs (MYOS_TEST_IMAGE=1): rebuild without it")
    ver = version()
    os.makedirs(DIST, exist_ok=True)
    for old in os.listdir(DIST):
        os.remove(os.path.join(DIST, old))
    name = lambda tail: os.path.join(DIST, "ferrox-%s-%s" % (ver, tail))
    files = []

    def copy(src, dst):
        shutil.copyfile(src, dst)
        files.append(dst)

    copy(paths["vmlinux_strip"], name("vmlinux"))
    copy(paths["initrd_core_xz"], name("core-initrd.xz"))
    copy(paths["initrd_full_xz"], name("full-initrd.xz"))
    readme = os.path.join(DIST, ".README.txt")
    with open(readme, "w", encoding="utf-8") as f:
        f.write(README.replace("VER", ver))
    for edition, bios, uefi, initrd in (("core", "bios_core", "uefi_core", "initrd_core"),
                                        ("full", "bios", "uefi", "initrd_full")):
        iso = name(edition + ".iso")
        initrd_file = paths[initrd + "_xz"] if not plain else paths[initrd]
        subprocess.run([sys.executable, os.path.join(ROOT, "tools", "mkiso.py"), "--bios", paths[bios],
                        "--uefi", paths[uefi], "--out", iso, "--volume", "FERROX_%s_%s" % (ver, edition.upper()),
                        "--kernel", paths["vmlinux_strip"], "--ramdisk", initrd_file,
                        "--file", "vmlinux=" + paths["vmlinux_strip"],
                        "--file", ("initrd.img=" if plain else "initrd.xz=") + initrd_file,
                        "--file", "README.txt=" + readme], check=True, stdout=subprocess.DEVNULL)
        files.append(iso)
    os.remove(readme)
    sums = os.path.join(DIST, "SHA256SUMS")
    with open(sums, "w") as f:
        for p in files:
            f.write("%s  %s\n" % (sha256(p), os.path.basename(p)))
    sizes = {os.path.basename(p): os.path.getsize(p) for p in files}
    print("target/dist/ (%s, 램디스크 %s)" % ("release", "압축 안 함" if plain else "xz"))
    for n, s in sizes.items():
        print("  %-30s %10d bytes  %7.2f MB" % (n, s, s / 1e6))
    core = sizes[os.path.basename(name("vmlinux"))] + sizes[os.path.basename(name("core-initrd.xz"))]
    print("  microVM 핵심판(커널 + 램디스크) %.2f MB" % (core / 1e6))
    if "--json" in argv:
        print(json.dumps({"version": ver, "xz": not plain, "files": sizes, "microvm_core": core}))


README = """Ferrox VER

Ferrox is a hobby x86_64 OS written in Rust, made to host AI agents in microVMs.
Ferrox는 Rust로 만든 x86_64 OS예요. AI 에이전트가 microVM 안에서 쓰게 만들었어요.

  vmlinux     the kernel (PVH ELF). microVM: qemu -M microvm -kernel vmlinux -initrd initrd.xz
  initrd.xz   the RAM disk (xz). the kernel unpacks it at boot.
  This CD boots with BIOS and UEFI. Log in as root (password ferrox) or user (password user).
  이 CD는 BIOS와 UEFI 둘 다로 켜져요. root(비밀번호 ferrox)나 user(비밀번호 user)로 들어가요.

https://github.com/bgm5768/ferrox
"""


if __name__ == "__main__":
    main()
