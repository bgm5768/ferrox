"""(53단계) 켤 커널과 램디스크 파일 찾기.

차례: 직접 준 경로 → 환경 변수 FERROX_KERNEL / FERROX_INITRD → 이 저장소에서 빌드한 것(`cargo run -- images list`).
"""

import os
import subprocess

from .errors import FerroxError

REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))))
_cache = {}


def _repo_images():
    if _cache:
        return _cache
    if not os.path.isfile(os.path.join(REPO, "Cargo.toml")):
        return {}
    # 이미 빌드한 실행 도우미가 있으면 그것에게 바로 물어요(cargo를 거치면 다시 빌드하느라 몇 분 걸릴 수 있어요).
    tool = os.path.join(REPO, "target", "debug", "my_os")
    cmd = [tool] if os.access(tool, os.X_OK) else ["cargo", "run", "-q", "--"]
    try:
        r = subprocess.run(cmd + ["images", "list"], cwd=REPO, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, text=True, check=True)
    except (OSError, subprocess.CalledProcessError) as e:
        raise FerroxError("cannot list the Ferrox images (run `cargo build` in %s): %s" % (REPO, e)) from None
    for line in r.stdout.splitlines():
        k, eq, v = line.partition("=")
        if eq:
            _cache[k] = v
    return _cache


def find(image="core", kernel=None, initrd=None, need_initrd=True):
    """(커널 경로, 램디스크 경로 또는 None)"""
    if image not in ("core", "full"):
        raise FerroxError("image must be 'core' or 'full', not %r" % (image,))
    kernel = kernel or os.environ.get("FERROX_KERNEL") or _repo_images().get("vmlinux")
    if need_initrd or initrd:
        initrd = initrd or os.environ.get("FERROX_INITRD") or _repo_images().get("initrd_" + image)
    out = []
    for what, p in (("kernel", kernel), ("initrd", initrd)):
        if p is None and what == "initrd" and not need_initrd:
            out.append(None)
            continue
        if not p:
            raise FerroxError("no %s image: build Ferrox with `cargo build`, or set FERROX_%s" % (what, what.upper()))
        p = os.path.abspath(os.fspath(p))
        if not os.path.isfile(p):
            raise FerroxError("%s image not found: %s" % (what, p))
        out.append(p)
    return tuple(out)
