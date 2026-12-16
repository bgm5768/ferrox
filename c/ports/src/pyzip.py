# (27단계) Python 표준 라이브러리 .py를 .pyc로 컴파일해서 zip 하나로 묶어요(c/ports/build.sh python).
# zipimport는 옛 자리(모듈 옆)의 .pyc를 읽어요. 소스와 견주지 않는 .pyc라 zip 안에 소스가 없어도 돼요.
import sys, os, zipfile, importlib.util, marshal, time
src, out = sys.argv[1], sys.argv[2]
skip_dirs = {"test", "idlelib", "tkinter", "turtledemo", "ensurepip", "lib2to3", "__pycache__", "site-packages",
             "lib-dynload"}
skip_files = {"turtle.py"}
n = 0
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    for root, dirs, files in os.walk(src):
        rel = os.path.relpath(root, src)
        dirs[:] = sorted(d for d in dirs if d not in skip_dirs and not d.startswith("config-") and d != "tests")
        for f in sorted(files):
            if not f.endswith(".py") or f in skip_files:
                continue
            path = os.path.join(root, f)
            with open(path, "rb") as fh:
                data = fh.read()
            code = compile(data, os.path.join("/usr/lib/python3.12", rel, f).replace("/./", "/"), "exec", dont_inherit=True)
            # 소스와 크기·시간을 견주지 않는 .pyc(PEP 552 unchecked hash)라 zip 안에 소스가 없어도 돼요.
            header = importlib.util.MAGIC_NUMBER + (1).to_bytes(4, "little") + importlib.util.source_hash(data)
            name = os.path.normpath(os.path.join(rel, f[:-3] + ".pyc"))
            info = zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, header + marshal.dumps(code))
            n += 1
print(n, "modules")
