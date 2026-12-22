#!/usr/bin/env python3
"""(39단계) Ferrox 이미지 크기 보고서: 핵심판과 전체판이 어디에 얼마를 쓰는지, 압축하면 얼마인지, Tiny Core와 견주면 어떤지.

    python3 tools/size_report.py              빌드하고(cargo build) 표로 보여 줘요
    python3 tools/size_report.py --release    release 커널로 빌드해서 재요(배포 크기는 이 숫자가 맞아요)
    python3 tools/size_report.py --json       같은 내용을 JSON으로 (시험이 읽어요)
    python3 tools/size_report.py --no-build   빌드하지 않고 지금 있는 파일을 재요
    python3 tools/size_report.py --files core 핵심판 램디스크의 파일 목록(크기순)

(42단계) 실제 배포 파일 크기도 적어요: 빌드가 만든 xz 램디스크(build.rs, xz -9e --check=crc32), 심볼을 뺀 PVH 커널,
target/dist/(tools/mkdist.py)가 있으면 그 파일들(ISO 포함). JSON에서는 "dist" 아래, 판마다 "initrd_xz_file"이에요.

숫자는 바이트예요. MB는 1,000,000바이트, MiB는 1,048,576바이트예요. Tiny Core 숫자는 17.0(2026년 2월 10일)의
공식 미러 목록에 적힌 MiB 그대로예요(아래 TINY_CORE). 압축은 이 컴퓨터의 파이썬 lzma(xz -9e)와 gzip -9로 해요.
램디스크 형식은 build.rs 맨 위 설명을 보세요("MYOSINI2").
"""

import gzip
import json
import lzma
import os
import struct
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MIB = 1024 * 1024

# Tiny Core 17.0 공식 미러 목록의 크기(MiB). 2026-12-22에 본 값이에요.
TINY_CORE = {
    "Core-17.0.iso (x86)": 19.5,
    "CorePure64-17.0.iso (x86_64)": 24.7,
    "TinyCore-17.0.iso (x86, 그래픽)": 25.0,
    "TinyCorePure64-17.0.iso (x86_64, 그래픽)": 41.0,
    "vmlinuz64 + rootfs64.gz (드라이버 모듈 빼고)": 7.1 + 3.5,
}

# 램디스크 안의 경로 -> 묶음 이름. 위에서부터 처음 맞는 것.
GROUPS = [
    ("python", ("/usr/bin/python3", "/usr/lib/python312.zip", "/usr/lib/python3.12", "/usr/bin/pip", "/usr/bin/pip3", "/usr/bin/pip3.12")),
    ("git", ("/usr/bin/git", "/usr/lib/git-remote-curl.so", "/usr/libexec/git-core", "/usr/share/git-core")),
    # (45단계) 같이 쓰는 라이브러리: python3, openssl, curl, git이 한 벌을 나눠 써요.
    ("shared libs", ("/usr/lib/libcrypto.so.3", "/usr/lib/libssl.so.3", "/usr/lib/libcurl.so.4", "/usr/lib/libz.so.1")),
    ("openssl", ("/usr/bin/openssl", "/etc/ssl/openssl.cnf")),
    ("curl", ("/usr/bin/curl",)),
    ("coreutils", ("/usr/bin/coreutils",)),
    ("bash", ("/bin/bash",)),
    ("sudo", ("/usr/bin/sudo", "/usr/sbin/visudo", "/etc/sudoers", "/var/db/sudo")),
    ("man", ("/usr/bin/mandoc", "/usr/share/man")),
    ("nano", ("/usr/bin/nano",)),
    ("ssh", ("/usr/sbin/dropbearmulti", "/usr/libexec/sftp-server", "/sbin/sshd-start")),
    ("tlsd", ("/usr/sbin/tlsd", "/sbin/https-start")),
    ("ca-certs", ("/etc/ssl/certs",)),
    ("lua", ("/bin/lua",)),
    ("pigz", ("/bin/pigz",)),
    ("busybox", ("/bin/busybox",)),
    ("musl loader", ("/lib/ld-musl-x86_64.so.1",)),
]


def parse_initrd(path):
    """램디스크 파일 -> [(경로, 모드, 내용 길이)]"""
    data = open(path, "rb").read()
    if data[:8] != b"MYOSINI2":
        raise SystemExit("%s is not a Ferrox initrd (MYOSINI2)" % path)
    (count,) = struct.unpack_from("<I", data, 8)
    at = 12
    items = []
    for _ in range(count):
        (plen,) = struct.unpack_from("<H", data, at)
        at += 2
        name = data[at:at + plen].decode("utf-8", "replace")
        at += plen
        mode, _uid, _gid, size = struct.unpack_from("<IIII", data, at)
        at += 16 + size
        items.append((name, mode, size))
    return items


def test_programs():
    """build.rs의 TEST_PROGRAMS (시험판에만 드는 /bin/<이름>)"""
    text = open(os.path.join(ROOT, "build.rs"), encoding="utf-8").read()
    start = text.index("pub const TEST_PROGRAMS")
    body = text[start:text.index("];", start)]
    names = []
    for line in body.split("\n")[1:]:
        line = line.split("//")[0]
        names += [w.strip().strip('"') for w in line.split(",") if w.strip().startswith('"')]
    return set(names)


def group_of(path, tests):
    if path.startswith("/bin/") and path[5:] in tests or path == "/lib/libgreet.so":
        return "test programs"
    for name, prefixes in GROUPS:
        if any(path == p or path.startswith(p + "/") or (p.endswith("/") and path.startswith(p)) for p in prefixes):
            return name
    if path.startswith(("/bin/", "/sbin/", "/usr/bin/", "/usr/sbin/")):
        return "ferrox tools"
    return "config and docs"


def compressed(path):
    data = open(path, "rb").read()
    return {
        "raw": len(data),
        "gzip": len(gzip.compress(data, 9, mtime=0)),
        "xz": len(lzma.compress(data, preset=9 | lzma.PRESET_EXTREME)),
    }


def stripped_size(path):
    """커널 ELF에서 디버그 정보를 뺀 크기(llvm-objcopy나 objcopy가 있을 때)"""
    out = os.path.join(ROOT, "target", "size-report-kernel.strip")
    for tool in ("llvm-objcopy", "objcopy", "rust-objcopy"):
        try:
            subprocess.run([tool, "--strip-all", path, out], check=True, capture_output=True)
            return out
        except (OSError, subprocess.CalledProcessError):
            continue
    return None


def images(build=True, release=False):
    """cargo run -- images list 로 파일 경로를 받아요."""
    args = ["cargo", "run", "-q"] + (["--release"] if release else []) + ["--", "images", "list"]
    if build:
        subprocess.run(["cargo", "build", "-q"] + (["--release"] if release else []), cwd=ROOT, check=True)
    out = subprocess.run(args, cwd=ROOT, check=True, capture_output=True, text=True).stdout
    return dict(line.split("=", 1) for line in out.splitlines() if "=" in line)


def report(build=True, release=False):
    paths = images(build, release)
    tests = test_programs()
    result = {"release": release, "kernel": {}, "profiles": {}, "tiny_core_mib": TINY_CORE}
    kernel = paths["kernel"]
    result["kernel"]["elf"] = os.path.getsize(kernel)
    strip = stripped_size(kernel)
    if strip:
        result["kernel"].update({"strip_" + k: v for k, v in compressed(strip).items()})
    for profile, key, uefi, bios in (("core", "initrd_core", "uefi_core", "bios_core"),
                                     ("full", "initrd_full", "uefi", "bios")):
        items = parse_initrd(paths[key])
        groups = {}
        for name, mode, size in items:
            if mode & 0o170000 != 0o100000:
                continue
            g = group_of(name, tests)
            groups[g] = groups.get(g, 0) + size
        entry = {"initrd_file": paths[key], "entries": len(items), "groups": groups,
                 "files": sorted(((n, s) for n, m, s in items if m & 0o170000 == 0o100000), key=lambda x: -x[1]),
                 "test_programs": sorted(n for n, _, _ in items if group_of(n, tests) == "test programs")}
        entry.update({"initrd_" + k: v for k, v in compressed(paths[key]).items()})
        entry["uefi_image"] = os.path.getsize(paths[uefi])
        entry["bios_image"] = os.path.getsize(paths[bios])
        if strip:
            # 내려받는 크기: 커널(strip, xz) + 램디스크(xz). 41단계에서 실제 파일 두 개(microVM용)로 만들 크기예요.
            entry["download_xz"] = result["kernel"]["strip_xz"] + entry["initrd_xz"]
        # (42단계) 빌드가 실제로 만든 xz 램디스크(있을 때)
        xz_path = paths.get(key + "_xz")
        if xz_path and os.path.exists(xz_path):
            entry["initrd_xz_file"] = os.path.getsize(xz_path)
        result["profiles"][profile] = entry
    # (42단계) 배포용 커널(심볼 뺀 PVH 커널)과 target/dist/의 파일
    if paths.get("vmlinux_strip") and os.path.exists(paths["vmlinux_strip"]):
        result["kernel"]["vmlinux_strip"] = os.path.getsize(paths["vmlinux_strip"])
    dist = os.path.join(ROOT, "target", "dist")
    if os.path.isdir(dist):
        result["dist"] = {n: os.path.getsize(os.path.join(dist, n)) for n in sorted(os.listdir(dist))}
    return result


def mb(n):
    return "%.2f MB" % (n / 1e6)


def show(r):
    k = r["kernel"]
    print("Ferrox 크기 보고서 (%s 커널)" % ("release" if r["release"] else "debug"))
    print()
    print("커널 ELF %s" % mb(k["elf"]) + ("" if "strip_raw" not in k else
          ", strip %s, xz %s, gzip %s" % (mb(k["strip_raw"]), mb(k["strip_xz"]), mb(k["strip_gzip"]))))
    print()
    print("%-8s %12s %12s %12s %12s %14s" % ("", "램디스크", "xz", "gzip", "BIOS 이미지", "받는 크기(xz)"))
    for name in ("core", "full"):
        p = r["profiles"][name]
        print("%-8s %12s %12s %12s %12s %14s" % (
            "핵심판" if name == "core" else "전체판", mb(p["initrd_raw"]), mb(p["initrd_xz"]), mb(p["initrd_gzip"]),
            mb(p["bios_image"]), mb(p["download_xz"]) if "download_xz" in p else "-"))
    print()
    for name in ("core", "full"):
        p = r["profiles"][name]
        print("%s 램디스크 안 (%d 항목):" % ("핵심판" if name == "core" else "전체판", p["entries"]))
        for g, size in sorted(p["groups"].items(), key=lambda x: -x[1]):
            print("  %-16s %10s" % (g, mb(size)))
        if p["test_programs"]:
            print("  (시험 프로그램이 들어 있어요: %s)" % ", ".join(p["test_programs"][:8]))
        print()
    if "vmlinux_strip" in k:
        print("배포용 PVH 커널(심볼 뺌) %s" % mb(k["vmlinux_strip"]))
    for name in ("core", "full"):
        p = r["profiles"][name]
        if "initrd_xz_file" in p:
            print("%s 램디스크 xz 파일 %s" % ("핵심판" if name == "core" else "전체판", mb(p["initrd_xz_file"])))
    if r.get("dist"):
        print("target/dist/ (tools/mkdist.py):")
        for n, size in r["dist"].items():
            print("  %-32s %10s" % (n, mb(size)))
    print()
    print("Tiny Core 17.0 (공식 미러 목록):")
    for name, mib in r["tiny_core_mib"].items():
        print("  %-44s %6.1f MiB = %s" % (name, mib, mb(mib * MIB)))
    core = r["profiles"]["core"]
    if "download_xz" in core:
        print()
        print("핵심판 받는 크기(커널 xz + 램디스크 xz) %s: Core ISO의 %.1f분의 1" % (
            mb(core["download_xz"]), 19.5 * MIB / core["download_xz"]))


def main():
    argv = sys.argv[1:]
    release = "--release" in argv
    build = "--no-build" not in argv
    if "--files" in argv:
        which = argv[argv.index("--files") + 1] if argv.index("--files") + 1 < len(argv) else "core"
        r = report(build, release)
        for name, size in r["profiles"][which]["files"]:
            print("%10d  %s" % (size, name))
        return
    r = report(build, release)
    if "--json" in argv:
        for p in r["profiles"].values():
            p.pop("files")
        print(json.dumps(r, indent=1, ensure_ascii=False))
    else:
        show(r)


if __name__ == "__main__":
    main()
