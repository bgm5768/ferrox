"""(46단계) Ferrox의 ensurepip: 인터넷 없이 pip를 깔아요. `python3 -m venv 폴더`가 불러요.

CPython의 ensurepip는 pip 휠을 따로 들고 있지만, 여기서는 이미 있는 pip.zip(31단계)을 같이 써요.
venv의 site-packages에 pip.zip 링크와 pip.pth, 설치 기록(dist-info)을 두고 bin/pip를 만들어요.
설치 기록이 있어서 venv 안에서 `pip install -U pip`를 하면 이것을 지우고 새 pip를 깔아요.
"""
import os
import shutil
import sys
import sysconfig

__all__ = ["version", "bootstrap"]

_PIP_VERSION = "24.0"
_INFO = "pip-%s.dist-info" % _PIP_VERSION


def version():
    """들어 있는 pip의 버전"""
    return _PIP_VERSION


def _base_site():
    return os.path.join(sys.base_prefix, "lib", "python%d.%d" % sys.version_info[:2], "site-packages")


def _script():
    """bin/pip의 글. 파이썬 경로가 길거나 공백이 있으면 #! 줄에 못 적어서 sh를 거쳐요(pip의 distlib과 같은 방법)."""
    exe = sys.executable
    if " " in exe or len(exe) > 120:
        first = "#!/bin/sh\n'''exec' \"%s\" \"$0\" \"$@\"\n' '''\n" % exe
    else:
        first = "#!%s\n" % exe
    return first + "import sys\nfrom pip._internal.cli.main import main\nsys.exit(main())\n"


def _write(path, text, mode):
    if os.path.lexists(path):
        os.unlink(path)
    with open(path, "w", encoding="utf-8") as f:
        f.write(text)
    os.chmod(path, mode)


def bootstrap(*, root=None, upgrade=False, user=False, altinstall=False, default_pip=False, verbosity=0):
    """지금 파이썬(venv)에 pip를 깔아요."""
    if altinstall and default_pip:
        raise ValueError("Cannot use altinstall and default_pip together")
    if root or user:
        raise ValueError("this ensurepip installs only into a virtual environment (no --root, no --user)")
    base = _base_site()
    if sys.prefix == sys.base_prefix:
        print("Requirement already satisfied: pip in %s (%s)" % (base, _PIP_VERSION))
        return
    site = sysconfig.get_path("purelib")
    bin_dir = sysconfig.get_path("scripts")
    if os.path.isdir(os.path.join(site, "pip")):
        print("Requirement already satisfied: pip in %s" % site)
        return
    zip_file = os.path.join(base, "pip.zip")
    if not os.path.exists(zip_file):
        raise SystemExit("ensurepip: %s is missing (pip install -U pip replaced it?); "
                         "use python3 -m venv --without-pip" % zip_file)
    os.makedirs(site, exist_ok=True)
    os.makedirs(bin_dir, exist_ok=True)
    link = os.path.join(site, "pip.zip")
    if os.path.lexists(link):
        os.unlink(link)
    os.symlink(zip_file, link)
    _write(os.path.join(site, "pip.pth"), "pip.zip\n", 0o644)
    names = ["pip%d.%d" % sys.version_info[:2]]
    if not altinstall:
        names.append("pip%d" % sys.version_info[0])
    if default_pip:
        names.append("pip")
    for name in names:
        _write(os.path.join(bin_dir, name), _script(), 0o755)
    info = os.path.join(site, _INFO)
    shutil.rmtree(info, ignore_errors=True)
    shutil.copytree(os.path.join(base, _INFO), info)
    with open(os.path.join(info, "RECORD"), "w", encoding="utf-8") as f:
        for name in sorted(os.listdir(info)):
            f.write("%s/%s,,\n" % (_INFO, name))
        f.write("pip.zip,,\npip.pth,,\n")
        for name in names:
            f.write("%s,,\n" % os.path.relpath(os.path.join(bin_dir, name), site))
    print("Successfully installed pip-%s" % _PIP_VERSION)


def _main(argv=None):
    import argparse
    parser = argparse.ArgumentParser(prog="python -m ensurepip")
    parser.add_argument("--version", action="version", version="pip " + _PIP_VERSION,
                        help="Show the version of pip that is bundled with this Python.")
    parser.add_argument("-v", "--verbose", action="count", default=0, dest="verbosity")
    parser.add_argument("-U", "--upgrade", action="store_true", default=False)
    parser.add_argument("--user", action="store_true", default=False)
    parser.add_argument("--root", default=None)
    parser.add_argument("--altinstall", action="store_true", default=False)
    parser.add_argument("--default-pip", action="store_true", default=False)
    args = parser.parse_args(argv)
    try:
        bootstrap(root=args.root, upgrade=args.upgrade, user=args.user, verbosity=args.verbosity,
                  altinstall=args.altinstall, default_pip=args.default_pip)
    except (ValueError, OSError) as e:
        print("ensurepip: %s" % e, file=sys.stderr)
        return 1
    return 0
