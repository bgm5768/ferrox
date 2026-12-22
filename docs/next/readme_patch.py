"""Apply stage-39 edits to the five READMEs. Numbers come from a JSON file (argv[1]).
usage: python3 readme_patch.py numbers.json COMMIT_SHORT COMMIT_FULL
COMMIT may be "" for the first commit (row added later)."""
import json, sys, re
import os
ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..") + "/"
n = json.load(open(sys.argv[1]))
short, full = (sys.argv[2], sys.argv[3]) if len(sys.argv) > 3 else ("", "")
T = n["tests_total"]

def sub(text, old, new, count=1):
    if old not in text:
        raise SystemExit("not found: %r" % old[:80])
    return text.replace(old, new, count)

def fix_common(text):
    text = text.replace("tests-395%20automated", "tests-%d%%20automated" % T)
    return text

EN = {
 "intro_old": " The whole kernel is about 30,000 lines, small enough for one person to read.",
 "intro_new": (" Since stage 39 there are two editions. The core image holds only BusyBox, the Ferrox tools and the musl loader: its root file system is {core_raw} MB, and kernel plus root file system come to {core_dl} MB compressed, about a ninth of Tiny Core's 19.5 MiB Core ISO. "
               "The full image keeps everything above ({full_dl} MB compressed, still under the 24.7 MiB CorePure64). On the core image the big programs (Python with pip, git, curl, OpenSSL, bash, nano, Lua, pigz) install as signed packages with `pkg install python`. "
               "The whole kernel is about 30,000 lines, small enough for one person to read."),
 "glance_old": "| Boot image | about 11.6 MB (UEFI), 12 MB (BIOS) |",
 "glance_new": "| Two editions | core: root file system {core_raw} MB, {core_dl} MB compressed with the kernel; full: {full_raw} MB, {full_dl} MB compressed ([how they compare with Tiny Core](docs/stages/stage-39.md)) |",
 "tests_old": "| ✅ **Tested at every step** | 395 automated tests",
 "tests_new": "| ✅ **Tested at every step** | {T} automated tests",
 "boot_old": "cargo run -- images          # print the disk image paths, e.g. to write to a USB stick\n```\n",
 "boot_new": ("cargo run -- images          # print the disk image paths, e.g. to write to a USB stick\n"
              "MYOS_PROFILE=core cargo run  # the small core edition (Windows: set MYOS_PROFILE=core)\n"
              "python3 tools/size_report.py # what each edition holds and how big it is\n```\n\n"
              "On the core edition, big programs come as signed packages. Make a signing key once, build, then serve the ports:\n\n"
              "```sh\npython3 tools/pkgtool.py keygen me     # keys/me.pub goes into the image at the next build\n"
              "cargo build\npython3 tools/pkgtool.py ports         # Python, git, curl, OpenSSL, bash, nano, Lua, pigz -> repo-ports/\n"
              "python3 tools/pkgtool.py serve repo-ports\n"
              "MYOS_PROFILE=core cargo run           # in another terminal; inside: pkg update; pkg install python git\n```\n"),
 "head_old": "## Built in 38 stages",
 "head_new": "## Built in 39 stages",
 "row": "| 39 | {commit} | Two editions: a core image (BusyBox and the Ferrox tools, root file system {core_raw} MB) and the full image; the big programs as signed `pkg` packages for the core image; test programs only in the test image; `tools/size_report.py` | [stage 39](docs/stages/stage-39.md) |\n",
}
KO = {
 "intro_old": " 커널 전체가 약 3만 줄이라 한 사람이 다 읽을 수 있어요.",
 "intro_new": (" 39단계부터는 이미지가 두 가지예요. 핵심판은 BusyBox, Ferrox 도구, musl 로더만 담아서 루트 파일이 {core_raw} MB이고, 커널과 합쳐 압축하면 {core_dl} MB로 Tiny Core의 Core ISO(19.5 MiB)의 9분의 1쯤이에요. "
               "전체판은 지금까지의 것을 모두 담고 압축하면 {full_dl} MB라 CorePure64(24.7 MiB)보다 작아요. 핵심판에서는 큰 프로그램(Python과 pip, git, curl, OpenSSL, bash, nano, Lua, pigz)을 `pkg install python`처럼 서명된 패키지로 깔아요. "
               "커널 전체가 약 3만 줄이라 한 사람이 다 읽을 수 있어요."),
 "glance_old": "| 부팅 이미지 | 약 11.6 MB(UEFI), 12 MB(BIOS) |",
 "glance_new": "| 두 가지 이미지 | 핵심판: 루트 파일 {core_raw} MB, 커널과 합쳐 압축하면 {core_dl} MB. 전체판: {full_raw} MB, 압축하면 {full_dl} MB([Tiny Core와 비교](docs/stages/stage-39.md)) |",
 "tests_old": "| ✅ **단계마다 자동 시험** | 자동 테스트 395개",
 "tests_new": "| ✅ **단계마다 자동 시험** | 자동 테스트 {T}개",
 "boot_old": "cargo run -- images          # 디스크 이미지 경로 보기(USB에 쓸 때)\n```\n",
 "boot_new": ("cargo run -- images          # 디스크 이미지 경로 보기(USB에 쓸 때)\n"
              "MYOS_PROFILE=core cargo run  # 작은 핵심판으로 켜기(윈도우: set MYOS_PROFILE=core)\n"
              "python3 tools/size_report.py # 두 이미지에 무엇이 얼마나 들었는지\n```\n\n"
              "핵심판에서는 큰 프로그램을 서명된 패키지로 받아요. 서명 키를 한 번 만들고 빌드한 뒤 패키지를 내주세요.\n\n"
              "```sh\npython3 tools/pkgtool.py keygen me     # 다음 빌드 때 keys/me.pub가 이미지에 들어가요\n"
              "cargo build\npython3 tools/pkgtool.py ports         # Python, git, curl, OpenSSL, bash, nano, Lua, pigz -> repo-ports/\n"
              "python3 tools/pkgtool.py serve repo-ports\n"
              "MYOS_PROFILE=core cargo run           # 다른 터미널에서. 안에서: pkg update; pkg install python git\n```\n"),
 "head_old": "## 38단계로 만든 OS",
 "head_new": "## 39단계로 만든 OS",
 "row": "| 39 | {commit} | 두 가지 이미지: 핵심판(BusyBox와 Ferrox 도구, 루트 파일 {core_raw} MB)과 전체판, 핵심판용 큰 프로그램 서명 패키지(`pkg`), 시험 프로그램은 시험판에만, `tools/size_report.py` | [39단계](docs/stages/stage-39.md) |\n",
}
JA = {
 "intro_old": "カーネル全体は約 3 万行で、一人で読み切れる大きさです。",
 "intro_new": ("段階 39 からはイメージが 2 種類あります。コア版は BusyBox、Ferrox のツール、musl ローダーだけを収め、ルートファイルシステムは {core_raw} MB、カーネルと合わせて圧縮すると {core_dl} MB で、Tiny Core の Core ISO (19.5 MiB) の約 9 分の 1 です。"
               "フル版はこれまでのものをすべて収め、圧縮して {full_dl} MB で CorePure64 (24.7 MiB) より小さくなります。コア版では大きなプログラム (Python と pip、git、curl、OpenSSL、bash、nano、Lua、pigz) を `pkg install python` のように署名付きパッケージで入れます。"
               "カーネル全体は約 3 万行で、一人で読み切れる大きさです。"),
 "glance_old": "| ブートイメージ | 約 11.6 MB (UEFI)、12 MB (BIOS) |",
 "glance_new": "| 2 つのエディション | コア版: ルートファイルシステム {core_raw} MB、カーネルと合わせて圧縮 {core_dl} MB。フル版: {full_raw} MB、圧縮 {full_dl} MB ([Tiny Core との比較](docs/stages/stage-39.md)) |",
 "tests_old": "| ✅ **段階ごとに自動テスト** | 395 件の自動テスト",
 "tests_new": "| ✅ **段階ごとに自動テスト** | {T} 件の自動テスト",
 "boot_old": "cargo run -- images          # ディスクイメージのパスを表示 (USB に書き込むとき)\n```\n",
 "boot_new": ("cargo run -- images          # ディスクイメージのパスを表示 (USB に書き込むとき)\n"
              "MYOS_PROFILE=core cargo run  # 小さなコア版で起動 (Windows: set MYOS_PROFILE=core)\n"
              "python3 tools/size_report.py # 各エディションの中身と大きさ\n```\n\n"
              "コア版では大きなプログラムを署名付きパッケージで受け取ります。署名鍵を一度作ってビルドし、パッケージを配信します。\n\n"
              "```sh\npython3 tools/pkgtool.py keygen me     # 次のビルドで keys/me.pub がイメージに入ります\n"
              "cargo build\npython3 tools/pkgtool.py ports         # Python, git, curl, OpenSSL, bash, nano, Lua, pigz -> repo-ports/\n"
              "python3 tools/pkgtool.py serve repo-ports\n"
              "MYOS_PROFILE=core cargo run           # 別のターミナルで。中で: pkg update; pkg install python git\n```\n"),
 "head_old": "## 38 段階で作った OS",
 "head_new": "## 39 段階で作った OS",
 "row": "| 39 | {commit} | 2 つのエディション: コア版 (BusyBox と Ferrox のツール、ルートファイルシステム {core_raw} MB) とフル版、コア版向けの大きなプログラムの署名付き `pkg` パッケージ、テスト用プログラムはテスト用イメージだけに、`tools/size_report.py` | [段階 39](docs/stages/stage-39.md) |\n",
}
ZH = {
 "intro_old": "整个内核约 3.0 万行，一个人就能读完。",
 "intro_new": ("阶段 39 开始有两种镜像。核心版只包含 BusyBox、Ferrox 工具和 musl 加载器，根文件系统 {core_raw} MB，连同内核压缩后 {core_dl} MB，约为 Tiny Core 的 Core ISO（19.5 MiB）的九分之一。"
               "完整版包含以上全部内容，压缩后 {full_dl} MB，仍小于 CorePure64（24.7 MiB）。在核心版上，大型程序（Python 与 pip、git、curl、OpenSSL、bash、nano、Lua、pigz）用 `pkg install python` 这样的签名软件包安装。"
               "整个内核约 3.0 万行，一个人就能读完。"),
 "glance_old": "| 启动镜像 | 约 11.6 MB（UEFI）、12 MB（BIOS） |",
 "glance_new": "| 两种版本 | 核心版：根文件系统 {core_raw} MB，连同内核压缩后 {core_dl} MB；完整版：{full_raw} MB，压缩后 {full_dl} MB（[与 Tiny Core 的比较](docs/stages/stage-39.md)） |",
 "tests_old": "| ✅ **每个阶段都有自动化测试** | 395 项自动化测试",
 "tests_new": "| ✅ **每个阶段都有自动化测试** | {T} 项自动化测试",
 "boot_old": "cargo run -- images          # 显示磁盘镜像路径（写入 U 盘时使用）\n```\n",
 "boot_new": ("cargo run -- images          # 显示磁盘镜像路径（写入 U 盘时使用）\n"
              "MYOS_PROFILE=core cargo run  # 启动小巧的核心版（Windows：set MYOS_PROFILE=core）\n"
              "python3 tools/size_report.py # 每个版本包含什么、有多大\n```\n\n"
              "在核心版上，大型程序以签名软件包的形式获取。先生成一次签名密钥并构建，然后提供软件包：\n\n"
              "```sh\npython3 tools/pkgtool.py keygen me     # 下次构建时 keys/me.pub 会放进镜像\n"
              "cargo build\npython3 tools/pkgtool.py ports         # Python, git, curl, OpenSSL, bash, nano, Lua, pigz -> repo-ports/\n"
              "python3 tools/pkgtool.py serve repo-ports\n"
              "MYOS_PROFILE=core cargo run           # 在另一个终端；在系统里：pkg update; pkg install python git\n```\n"),
 "head_old": "## 分 38 个阶段构建",
 "head_new": "## 分 39 个阶段构建",
 "row": "| 39 | {commit} | 两种版本：核心版（BusyBox 和 Ferrox 工具，根文件系统 {core_raw} MB）和完整版；为核心版提供大型程序的签名 `pkg` 软件包；测试程序只放在测试镜像里；`tools/size_report.py` | [第 39 阶段](docs/stages/stage-39.md) |\n",
}
ES = {
 "intro_old": " El núcleo completo tiene unas 30.000 líneas: una sola persona puede leerlo entero.",
 "intro_new": (" Desde la etapa 39 hay dos ediciones. La imagen core solo lleva BusyBox, las herramientas de Ferrox y el cargador de musl: su sistema de archivos raíz ocupa {core_raw_es} MB, y núcleo y raíz comprimidos suman {core_dl_es} MB, alrededor de una novena parte de la ISO Core de Tiny Core (19,5 MiB). "
               "La imagen completa conserva todo lo anterior ({full_dl_es} MB comprimida, todavía menos que los 24,7 MiB de CorePure64). En la imagen core, los programas grandes (Python con pip, git, curl, OpenSSL, bash, nano, Lua, pigz) se instalan como paquetes firmados con `pkg install python`. "
               "El núcleo completo tiene unas 30.000 líneas: una sola persona puede leerlo entero."),
 "glance_old": "| Imagen de arranque | unos 11,6 MB (UEFI), 12 MB (BIOS) |",
 "glance_new": "| Dos ediciones | core: raíz de {core_raw_es} MB, {core_dl_es} MB comprimida con el núcleo; completa: {full_raw_es} MB, {full_dl_es} MB comprimida ([comparación con Tiny Core](docs/stages/stage-39.md)) |",
 "tests_old": "| ✅ **Probado en cada etapa** | 395 pruebas automáticas",
 "tests_new": "| ✅ **Probado en cada etapa** | {T} pruebas automáticas",
 "boot_old": "cargo run -- images          # muestra las rutas de las imágenes (para grabarlas en un USB)\n```\n",
 "boot_new": ("cargo run -- images          # muestra las rutas de las imágenes (para grabarlas en un USB)\n"
              "MYOS_PROFILE=core cargo run  # la pequeña edición core (Windows: set MYOS_PROFILE=core)\n"
              "python3 tools/size_report.py # qué lleva cada edición y cuánto ocupa\n```\n\n"
              "En la edición core, los programas grandes llegan como paquetes firmados. Crea una clave de firma una vez, compila y sirve los paquetes:\n\n"
              "```sh\npython3 tools/pkgtool.py keygen me     # keys/me.pub entra en la imagen en la siguiente compilación\n"
              "cargo build\npython3 tools/pkgtool.py ports         # Python, git, curl, OpenSSL, bash, nano, Lua, pigz -> repo-ports/\n"
              "python3 tools/pkgtool.py serve repo-ports\n"
              "MYOS_PROFILE=core cargo run           # en otra terminal; dentro: pkg update; pkg install python git\n```\n"),
 "head_old": "## Construido en 38 etapas",
 "head_new": "## Construido en 39 etapas",
 "row": "| 39 | {commit} | Dos ediciones: una imagen core (BusyBox y las herramientas de Ferrox, raíz de {core_raw_es} MB) y la completa; los programas grandes como paquetes `pkg` firmados para la core; los programas de prueba solo en la imagen de pruebas; `tools/size_report.py` | [etapa 39](docs/stages/stage-39.md) |\n",
}
vals = dict(n)
for k in ("core_raw", "core_dl", "full_raw", "full_dl"):
    vals[k + "_es"] = vals[k].replace(".", ",")
vals["T"] = T
vals["commit"] = ("[`%s`](https://github.com/bgm5768/ferrox/tree/%s)" % (short, full)) if short else "—"
for fname, L in (("README.md", EN), ("README.ko.md", KO), ("README.ja.md", JA), ("README.zh-CN.md", ZH), ("README.es.md", ES)):
    p = ROOT + fname
    t = open(p, encoding="utf-8").read()
    if short:
        # second commit: only fill the row's commit link
        t = re.sub(r"^\| 39 \| — \|", "| 39 | %s |" % vals["commit"], t, flags=re.M)
        open(p, "w", encoding="utf-8").write(t)
        continue
    t = fix_common(t)
    for key in ("intro", "glance", "tests", "boot", "head"):
        t = sub(t, L[key + "_old"], L[key + "_new"].format(**vals))
    # add the row after the stage-38 row
    m = re.search(r"^\| 38 \| \[`4dd65a9`\].*\n", t, flags=re.M)
    if not m:
        raise SystemExit("no stage 38 row in " + fname)
    t = t[:m.end()] + L["row"].format(**vals) + t[m.end():]
    open(p, "w", encoding="utf-8").write(t)
    print("patched", fname)
