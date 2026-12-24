# (27단계) Python 표준 라이브러리 .py를 .pyc로 컴파일해서 zip 하나로 묶어요(c/ports/build.sh python).
# zipimport는 옛 자리(모듈 옆)의 .pyc를 읽어요. 소스와 견주지 않는 .pyc라 zip 안에 소스가 없어도 돼요.
# (31단계) pip.zip도 이걸로 만들어요:  pyzip.py SRC OUT [ZIP의 자리] [--data]
#   ZIP의 자리: 오류 메시지에 나오는 파일 이름의 앞부분(기본 /usr/lib/python3.12)
#   --data: .py가 아닌 파일(인증서 등)도 그대로 넣어요. 윈도우용 .exe는 빼요.
#   *.dist-info 폴더는 zip에 넣지 않아요. zip 안에 있으면 pip가 그 zip을 옛 egg로 보고 경고해요.
import sys, os, zipfile, importlib.util, marshal, time
args = [a for a in sys.argv[1:] if a != "--data"]
data_files = "--data" in sys.argv[1:]
src, out = args[0], args[1]
prefix = args[2] if len(args) > 2 else "/usr/lib/python3.12"
skip_dirs = {"test", "idlelib", "tkinter", "turtledemo", "ensurepip", "lib2to3", "__pycache__", "site-packages",
             "lib-dynload",
             # (46단계) venv는 옆의 scripts/ 폴더(activate)를 읽어서 zip이 아니라 rootfs/usr/lib/python3.12/venv에 있어요.
             "venv"}
skip_files = {"turtle.py"}
n = 0
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    for root, dirs, files in os.walk(src):
        rel = os.path.relpath(root, src)
        dirs[:] = sorted(d for d in dirs if d not in skip_dirs and not d.startswith("config-") and d != "tests"
                         and not d.endswith(".dist-info"))
        for f in sorted(files):
            path = os.path.join(root, f)
            if data_files and not f.endswith((".py", ".pyc", ".exe")):
                info = zipfile.ZipInfo(os.path.normpath(os.path.join(rel, f)), date_time=(2026, 1, 1, 0, 0, 0))
                info.compress_type = zipfile.ZIP_DEFLATED
                with open(path, "rb") as fh:
                    z.writestr(info, fh.read())
                continue
            if not f.endswith(".py") or f in skip_files:
                continue
            with open(path, "rb") as fh:
                data = fh.read()
            code = compile(data, os.path.join(prefix, rel, f).replace("/./", "/"), "exec", dont_inherit=True)
            # 소스와 크기·시간을 견주지 않는 .pyc(PEP 552 unchecked hash)라 zip 안에 소스가 없어도 돼요.
            header = importlib.util.MAGIC_NUMBER + (1).to_bytes(4, "little") + importlib.util.source_hash(data)
            name = os.path.normpath(os.path.join(rel, f[:-3] + ".pyc"))
            info = zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, header + marshal.dumps(code))
            n += 1
print(n, "modules")
