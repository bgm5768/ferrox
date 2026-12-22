#!/usr/bin/env python3
"""(42단계) 커널의 xz 풀기(kernel/xz/src/xz.rs)를 호스트에서 시험해요.

    python3 tools/test_xz.py [INITRD ...]

tools/xztest/main.rs를 rustc로 컴파일해서, 파이썬 lzma와 xz 명령이 만든 파일을 풀어 보고 원본과 견줘요.
망가뜨린 파일은 오류(ERR)로 끝나야 해요(패닉이나 틀린 결과는 실패). 준 initrd 파일들은 풀기 속도(MB/s)도 재요.
"""
import lzma, os, random, shutil, subprocess, sys, tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
failures = 0
passed = 0


def check(name, ok, detail=""):
    global failures, passed
    if ok:
        passed += 1
    else:
        failures += 1
        print("FAIL", name, detail)


def run(binary, xzdata, tmp):
    src = os.path.join(tmp, "in.xz")
    dst = os.path.join(tmp, "out")
    open(src, "wb").write(xzdata)
    if os.path.exists(dst):
        os.remove(dst)
    p = subprocess.run([binary, src, dst], capture_output=True, text=True, timeout=600)
    if p.returncode == 0:
        return ("ok", open(dst, "rb").read())
    if p.returncode == 1 and p.stdout.startswith("ERR"):
        return ("err", p.stdout.strip())
    return ("crash", "code %d %s %s" % (p.returncode, p.stdout[-200:], p.stderr[-300:]))


def xz_cmd(data, *args):
    return subprocess.run(["xz", "-c"] + list(args), input=data, capture_output=True, check=True).stdout


def main():
    tmp = tempfile.mkdtemp()
    binary = os.path.join(tmp, "xztest")
    subprocess.run(["rustc", "--edition", "2021", "-O", os.path.join(ROOT, "tools/xztest/main.rs"), "-o", binary], check=True)
    rnd = random.Random(42)
    text = open(os.path.join(ROOT, "kernel/xz/src/xz.rs"), "rb").read() * 40
    samples = {
        "empty": b"",
        "one byte": b"A",
        "text": text,
        "random 1 MiB": bytes(rnd.getrandbits(8) for _ in range(1 << 20)),
        "zeros 3 MiB": bytes(3 << 20),
        "mixed": b"".join((bytes(rnd.getrandbits(8) for _ in range(rnd.randrange(1, 3000))) if rnd.random() < 0.3 else text[: rnd.randrange(1, 9000)]) for _ in range(400)),
    }
    for path in sys.argv[1:]:
        samples[os.path.basename(path)] = open(path, "rb").read()

    def same(name, xzdata, want):
        r = run(binary, xzdata, tmp)
        check(name, r[0] == "ok" and r[1] == want, r[0] if r[0] != "ok" else "wrong output")

    for name, data in samples.items():
        big = len(data) > (8 << 20)
        for chk, cname in [(lzma.CHECK_CRC32, "crc32"), (lzma.CHECK_CRC64, "crc64")]:
            if big and chk != lzma.CHECK_CRC32:
                continue
            same("%s python 9e %s" % (name, cname), lzma.compress(data, format=lzma.FORMAT_XZ, check=chk, preset=9 | lzma.PRESET_EXTREME), data)
        if not big:
            # 검사값이 없거나(none) 확인하지 않는 종류(SHA-256)는 거절해요. 망가진 내용을 그대로 받지 않으려고요.
            for chk, cname in [(lzma.CHECK_NONE, "none"), (lzma.CHECK_SHA256, "sha256")]:
                r = run(binary, lzma.compress(data, format=lzma.FORMAT_XZ, check=chk, preset=6), tmp)
                check("%s check %s is refused" % (name, cname), r[0] == "err", str(r)[:200])
        same("%s xz -9e" % name, xz_cmd(data, "-9e"), data)
        if big:
            continue
        same("%s xz -0" % name, xz_cmd(data, "-0"), data)
        same("%s xz blocks" % name, xz_cmd(data, "-6", "--block-size=100000"), data)
        for lc, lp, pb in [(0, 0, 0), (0, 4, 4), (4, 0, 2), (1, 3, 1), (8 // 2, 0, 0)]:
            f = [{"id": lzma.FILTER_LZMA2, "preset": 6, "lc": lc, "lp": lp, "pb": pb}]
            same("%s lc%d lp%d pb%d" % (name, lc, lp, pb), lzma.compress(data, format=lzma.FORMAT_XZ, check=lzma.CHECK_CRC32, filters=f), data)
        # 스트림 두 개를 0 채움과 함께 이어 붙이기
        a = lzma.compress(data[: len(data) // 2], format=lzma.FORMAT_XZ, check=lzma.CHECK_CRC32)
        b = lzma.compress(data[len(data) // 2:], format=lzma.FORMAT_XZ, check=lzma.CHECK_CRC64)
        same("%s two streams" % name, a + bytes(8) + b + bytes(4), data)

    # (42단계 점검) 블록이 아주 많은 파일(16바이트마다 블록)도 금방 풀어요. 예전에는 블록 수의 제곱만큼 걸렸어요.
    many = bytes(rnd.getrandbits(8) for _ in range(256 * 1024))
    t0 = __import__("time").time()
    same("32768 tiny blocks", xz_cmd(many, "-0", "--block-size=8"), many)
    took = __import__("time").time() - t0
    check("32768 tiny blocks unpack in under 3 s (%.2f s)" % took, took < 3.0)

    # 다른 필터는 거절해요.
    bcj = lzma.compress(text, format=lzma.FORMAT_XZ, filters=[{"id": lzma.FILTER_X86}, {"id": lzma.FILTER_LZMA2}])
    r = run(binary, bcj, tmp)
    check("BCJ filter is refused", r[0] == "err", str(r))

    # 망가뜨리기: 바이트 바꾸기, 자르기. 오류로 끝나거나 원본과 같아야 해요.
    for name in ["text", "mixed", "random 1 MiB"]:
        data = samples[name]
        good = lzma.compress(data, format=lzma.FORMAT_XZ, check=lzma.CHECK_CRC32, preset=6)
        for i in range(150):
            bad = bytearray(good)
            for _ in range(rnd.choice([1, 1, 2, 5])):
                at = rnd.randrange(len(bad))
                bad[at] ^= 1 << rnd.randrange(8)
            r = run(binary, bytes(bad), tmp)
            check("%s corrupt %d" % (name, i), r[0] == "err" or (r[0] == "ok" and r[1] == data), str(r)[:200])
        for i in range(60):
            cut = rnd.randrange(len(good))
            r = run(binary, good[:cut], tmp)
            check("%s cut %d" % (name, i), r[0] == "err", str(r)[:200])
        # LZMA 데이터 안쪽만 마구 바꾸기: 패닉 없이 오류로 끝나거나(대부분 CRC에서) 원본과 같아야 해요.
        for i in range(150):
            bad = bytearray(good)
            at = rnd.randrange(12, len(bad) - 40)
            for j in range(rnd.randrange(1, 20)):
                if at + j < len(bad) - 40:
                    bad[at + j] = rnd.getrandbits(8)
            r = run(binary, bytes(bad), tmp)
            check("%s garbage %d" % (name, i), r[0] == "err" or (r[0] == "ok" and r[1] == data), str(r)[:200])

    for path in sys.argv[1:]:
        f = os.path.join(tmp, "bench.xz")
        open(f, "wb").write(lzma.compress(open(path, "rb").read(), format=lzma.FORMAT_XZ, check=lzma.CHECK_CRC32, preset=9 | lzma.PRESET_EXTREME))
        out = subprocess.run([binary, "--bench", f], capture_output=True, text=True, check=True).stdout.strip()
        print("speed %s: %s" % (os.path.basename(path), out))
    shutil.rmtree(tmp)
    print("%d passed, %d failed" % (passed, failures))
    sys.exit(1 if failures else 0)


main()
