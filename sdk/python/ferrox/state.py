"""(53단계) VM마다 하나씩 있는 상태 폴더: 소켓, 기록, 콘솔, vm.json.

  $XDG_RUNTIME_DIR/ferrox/<이름>/   (없으면 ~/.local/state/ferrox/<이름>/)
    lock          supervisor가 살아 있는 동안 잡고 있는 자물쇠(flock)
    vm.json       supervisor의 pid 등
    v.sock        하이브리드 vsock 소켓 (v.sock_N은 게스트가 거는 접속을 받는 곳)
    audit.jsonl   커널 기록, 켜질 때부터 전부
    console.log   시리얼 콘솔

폴더는 0700이고 내 것이 아니면 쓰지 않아요. 이름에는 `/`도 `..`도 못 들어가요.
"""

import fcntl
import json
import os
import re
import secrets
import shutil
import stat
import time

from .errors import FerroxError

NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,40}\Z")
FRESH = 60.0        # 자물쇠가 아직 없는 새 폴더를 "만드는 중"으로 봐 주는 시간


def check_name(name):
    if not isinstance(name, str) or not NAME.match(name):
        raise FerroxError("bad VM name %r (use letters, digits, '_', '-', '.', at most 41, starting with a letter or digit)" % (name,))
    return name


def _private(path):
    """나만 쓰는 폴더인지 봐요. 링크거나 남의 것이면 거절하고, 권한이 넓으면 좁혀요."""
    st = os.lstat(path)
    if not stat.S_ISDIR(st.st_mode) or st.st_uid != os.geteuid():
        raise FerroxError("%s is not a directory of this user" % path)
    if stat.S_IMODE(st.st_mode) & 0o077:
        os.chmod(path, 0o700)
    return path


def base_dir():
    run = os.environ.get("XDG_RUNTIME_DIR")
    if run and os.path.isabs(run) and os.path.isdir(run) and os.stat(run).st_uid == os.geteuid():
        base = os.path.join(run, "ferrox")
    else:
        home = os.environ.get("HOME") or os.path.expanduser("~")
        parent = os.path.join(home, ".local", "state")
        os.makedirs(parent, 0o700, exist_ok=True)
        base = os.path.join(parent, "ferrox")
    try:
        os.mkdir(base, 0o700)
    except FileExistsError:
        pass
    return _private(base)


def vm_dir(name):
    return os.path.join(base_dir(), check_name(name))


def _lock_file(d):
    return os.path.join(d, "lock")


def running(d):
    """supervisor가 살아 있나요? True(켜져 있음), False(끝남), None(만드는 중)."""
    try:
        fd = os.open(_lock_file(d), os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW)
    except FileNotFoundError:
        try:
            return None if time.time() - os.lstat(d).st_mtime < FRESH else False
        except FileNotFoundError:
            return False
    try:
        fcntl.flock(fd, fcntl.LOCK_SH | fcntl.LOCK_NB)
        return False
    except BlockingIOError:
        return True
    finally:
        os.close(fd)


def info(d):
    try:
        with open(os.path.join(d, "vm.json"), "rb") as f:
            v = json.loads(f.read(65536))
        return v if isinstance(v, dict) else {}
    except (OSError, ValueError):
        return {}


def create(name=None):
    """새 상태 폴더를 만들고 자물쇠를 잡아요. (폴더, 자물쇠 번호)를 돌려줘요."""
    sweep()
    base = base_dir()
    if name is None:
        d = os.path.join(base, "run-%d-%s" % (os.getpid(), secrets.token_hex(3)))
        os.mkdir(d, 0o700)
    else:
        d = os.path.join(base, check_name(name))
        if name.startswith("run-"):
            raise FerroxError("names starting with 'run-' are used for unnamed VMs")
        try:
            os.mkdir(d, 0o700)
        except FileExistsError:
            if running(d) is not False:
                raise FerroxError("a VM named '%s' is already running" % name) from None
            raise FerroxError("a stopped VM named '%s' is still here (remove it with: ferrox down %s)" % (name, name)) from None
    # 다른 이름으로 만들어 잠근 다음에 lock이 돼요. 잠기지 않은 lock이 잠깐이라도 보이면, 같은 때 켜지는 다른 VM의 sweep()이
    # 이 폴더를 죽은 것으로 보고 지울 수 있어요.
    new = _lock_file(d) + ".new"
    fd = os.open(new, os.O_RDWR | os.O_CREAT | os.O_EXCL | os.O_CLOEXEC | os.O_NOFOLLOW, 0o600)
    fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    os.rename(new, _lock_file(d))
    return d, fd


def remove(d):
    """상태 폴더를 지워요. 이 모듈이 만든 자리에 있는 폴더만 지워요."""
    d = os.path.abspath(d)
    if os.path.dirname(d) != base_dir() or not NAME.match(os.path.basename(d)):
        raise FerroxError("refusing to remove %s" % d)
    shutil.rmtree(d, ignore_errors=True)


def names():
    base = base_dir()
    return sorted(n for n in os.listdir(base) if NAME.match(n) and os.path.isdir(os.path.join(base, n)))


def sweep():
    """supervisor가 갑자기 죽어서 남은 폴더를 치워요. `ferrox up`으로 켠 것은 기록을 볼 수 있게 `down`할 때까지 둬요."""
    base = base_dir()
    for n in names():
        d = os.path.join(base, n)
        if running(d) is False and not info(d).get("persist"):
            shutil.rmtree(d, ignore_errors=True)


def tail(path, size=4096):
    """파일 끝부분(없으면 빈 글)"""
    try:
        with open(path, "rb") as f:
            f.seek(0, os.SEEK_END)
            f.seek(max(0, f.tell() - size))
            return f.read(size)
    except OSError:
        return b""
