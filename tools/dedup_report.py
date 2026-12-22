#!/usr/bin/env python3
"""(45단계) 램디스크(initrd) 안의 겹치는 바이트를 찾아요.

    python3 tools/dedup_report.py [INITRD] [--top N]

INITRD를 안 주면 target/release(없으면 debug) 빌드의 initrd-full.img를 써요.
세 가지로 봐요.
  1. 파일 통째로 같은 것(sha256이 같음): 하나만 두고 나머지는 링크로 바꿀 수 있는 바이트
  2. 내용으로 자른 조각(content-defined chunking, 평균 약 4 KiB)이 여러 파일에 있는 것:
     같은 정적 라이브러리(OpenSSL, zlib, mbedTLS, musl)가 여러 프로그램에 들어 있으면 여기서 보여요.
     위치가 달라도 잡히지만, 링크할 때 주소가 바뀐 코드는 같은 조각이 되지 않아 실제보다 적게 나와요.
     (45단계 전에는 python3와 openssl 안의 OpenSSL이 여기서 0.26 MB로만 보였지만, 실제로 .so로 나누니
     5.9 MB가 줄었어요. 정적 라이브러리가 겹치는지는 다시 링크해 봐야 정확해요.)
  3. zip 파일(python312.zip, pip.zip) 안: 맨 위 패키지별 크기, 시험용(test) 모듈
"""
import collections, hashlib, glob, io, os, sys, zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
S_IFMT, S_IFREG = 0o170000, 0o100000


def find_initrd():
    for kind in ("release", "debug"):
        hits = sorted(glob.glob(os.path.join(ROOT, "target", kind, "build", "my_os*", "**", "initrd-full.img"), recursive=True),
                      key=os.path.getmtime)
        if hits:
            return hits[-1]
    sys.exit("initrd-full.img not found: run cargo build --release first")


def read_initrd(path):
    data = open(path, "rb").read()
    assert data[:8] == b"MYOSINI2", "not a Ferrox initrd"
    n = int.from_bytes(data[8:12], "little")
    at, files = 12, {}
    for _ in range(n):
        plen = int.from_bytes(data[at:at + 2], "little")
        p = data[at + 2:at + 2 + plen].decode()
        at += 2 + plen
        mode, uid, gid, size = (int.from_bytes(data[at + 4 * i:at + 4 * i + 4], "little") for i in range(4))
        at += 16
        if mode & S_IFMT == S_IFREG:
            files[p] = data[at:at + size]
        at += size
    return len(data), files


def chunks(data, mask=0xfff, lo=1024, hi=16384):
    """gear 해시로 내용에 따라 잘라요(평균 약 4 KiB)."""
    gear = GEAR
    h, start = 0, 0
    for i, b in enumerate(data):
        h = ((h << 1) + gear[b]) & 0xffffffff
        n = i - start + 1
        if (n >= lo and h & mask == 0) or n >= hi:
            yield data[start:i + 1]
            start, h = i + 1, 0
    if start < len(data):
        yield data[start:]


def _gear():
    out, x = [], 0x9e3779b9
    for _ in range(256):
        x = (x * 1103515245 + 12345) & 0xffffffff
        out.append(x)
    return out


GEAR = _gear()


def mb(n):
    return "%.2f MB" % (n / 1e6)


def main():
    argv = sys.argv[1:]
    top = 15
    if "--top" in argv:
        i = argv.index("--top")
        top = int(argv[i + 1])
        del argv[i:i + 2]
    args = argv
    path = args[0] if args else find_initrd()
    total, files = read_initrd(path)
    print("initrd %s: %s, %d regular files, %s of file data" % (path, mb(total), len(files), mb(sum(map(len, files.values())))))

    # 1. 파일 통째로 같은 것
    by_hash = collections.defaultdict(list)
    for p, d in files.items():
        if d:
            by_hash[hashlib.sha256(d).digest()].append(p)
    dups = sorted(((len(files[ps[0]]) * (len(ps) - 1), ps) for ps in by_hash.values() if len(ps) > 1), reverse=True)
    print("\n1. identical files: %s could be links" % mb(sum(s for s, _ in dups)))
    for saved, ps in dups[:top]:
        print("   %10s  %s" % (mb(saved), ", ".join(sorted(ps)[:4]) + (" ..." if len(ps) > 4 else "")))

    # 2. 여러 파일에 있는 조각
    owners = collections.defaultdict(set)
    sizes = {}
    for p, d in files.items():
        if len(d) < 4096:
            continue
        for c in chunks(d):
            k = hashlib.blake2b(c, digest_size=16).digest()
            owners[k].add(p)
            sizes[k] = len(c)
    shared = collections.Counter()
    pair = collections.Counter()
    for k, ps in owners.items():
        if len(ps) > 1:
            extra = sizes[k] * (len(ps) - 1)
            for p in ps:
                shared[p] += sizes[k]
            pair[tuple(sorted(ps)[:3])] += extra
    print("\n2. chunks found in more than one file: %s repeated (beyond the first copy)" % mb(sum(pair.values())))
    for group, saved in pair.most_common(top):
        print("   %10s  %s" % (mb(saved), " + ".join(group)))

    # 3. zip 안
    for p, d in files.items():
        if not p.endswith(".zip"):
            continue
        try:
            z = zipfile.ZipFile(io.BytesIO(d))
        except zipfile.BadZipFile:
            continue
        pk = collections.Counter()
        tests = 0
        for info in z.infolist():
            name = info.filename
            head = name.split("/")[0]
            pk[head] += info.compress_size
            parts = name.split("/")
            if any(x in ("test", "tests", "idle_test") for x in parts) or parts[-1].startswith("test_"):
                tests += info.compress_size
        print("\n3. %s (%s, %d members): test modules %s" % (p, mb(len(d)), len(z.infolist()), mb(tests)))
        for head, s in pk.most_common(top):
            print("   %10s  %s" % (mb(s), head))


if __name__ == "__main__":
    main()
