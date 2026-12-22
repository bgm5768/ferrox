#!/usr/bin/env python3
"""(42단계) PC용 ISO 파일 만들기: CD로 켜는 Ferrox(BIOS와 UEFI 둘 다).

    python3 tools/mkiso.py --bios BIOS.img --uefi UEFI.img --out ferrox.iso
                           [--kernel 커널ELF] [--ramdisk 램디스크] [--file 이름=경로 ...] [--volume FERROX]

파이썬 표준 라이브러리만 써요(xorriso, mtools가 필요 없어요). 같은 입력이면 같은 ISO가 나와요
(시각은 모두 2026-01-01 00:00:00 UTC로 고정).

ISO 안 모양 (2048바이트 CD 섹터)
  16~        ISO 9660 설명자, 경로 표, 맨 위 폴더, El Torito 부트 목록
  부트 프로그램  tools/isoboot.asm(아래 ISOBOOT, 768바이트). BIOS 항목("흉내 없음")이 이걸 0x7c00에 올려요.
  가짜 디스크    bootloader 0.11의 BIOS 이미지에서 가져온 MBR과 2단계(파티션 1), 그 뒤에 FAT 하나.
  FAT          BIOS와 UEFI가 같이 쓰는 FAT16 하나: /efi/boot/bootx64.efi(UEFI 부트로더), boot-stage-3, boot-stage-4
               (BIOS 부트로더의 3·4단계), kernel-x86_64, ramdisk. UEFI 항목(플랫폼 0xEF)이 이 FAT을 가리키고,
               가짜 디스크의 MBR 파티션 2도 같은 자리를 가리켜요(MBR 복사본만 고쳐요). 그래서 커널과 램디스크는 한 벌만 들어가요.
  보통 파일     --file 이름=경로. 내용이 FAT 안 파일과 같으면 그 바이트를 같이 가리켜요(복사하지 않아요).

BIOS: El Torito "하드 디스크 흉내"(매체 종류 4)는 SeaBIOS가 int 13h 확장(ah=41h, 42h)을 안 줘서 bootloader의
첫 섹터가 "!y"로 멈춰요(12-22, QEMU 8.2 + SeaBIOS 1.16.3). 그래서 "흉내 없음"으로 작은 부트 프로그램을 켜고, 그 프로그램이
int 13h를 가로채 가짜 하드 디스크(512바이트 섹터)를 CD(2048바이트 섹터) 위에 흉내 내요. 그다음은 디스크 이미지로
켤 때와 똑같아요(MBR → 2단계 → FAT에서 3·4단계, 커널, 램디스크).
UEFI: FAT이 32 MiB(512바이트 단위 0xffff개)를 넘으면 항목의 개수 칸에 0을 적고 FAT을 ISO 맨 끝에 둬요(OVMF는 그러면
"ISO 끝까지"로 봐요).
      개수 칸이 16비트라 더 큰 FAT은 적을 수 없어서예요. 전체판(램디스크가 커서 FAT이 32 MiB를 넘을 때)이 이 길로 가요.
      OVMF(QEMU)로만 켜 봤어요. 다른 UEFI 펌웨어가 0을 같은 뜻으로 읽는지는 확인하지 않았어요.

--kernel, --ramdisk를 주면 FAT의 kernel-x86_64, ramdisk를 그 파일로 바꿔요(안 주면 이미지 안의 것을 써요).
bootloader는 ELF의 가상 주소만 보니까 build.rs의 PVH 커널(물리 주소만 고친 같은 커널)을 넣어도 돼요. 그러면 ISO의
vmlinux 파일과 FAT의 커널이 같은 바이트가 돼서 한 벌로 줄어요.
"""

import argparse
import hashlib
import os
import struct
import sys

SECTOR = 2048

# tools/isoboot.asm을 nasm -f bin으로 만든 바이트. 맨 끝 "FXISOBT1" 뒤 u32 두 개에 디스크 이미지의 CD 섹터 번호와
# 가짜 디스크의 512바이트 섹터 수를 적어요(부트 프로그램이 그 밖을 읽으려 하면 오류로 돌려줘요).
ISOBOOT = bytes.fromhex(
    "fa31c08ed88ec08ed0bc007cea117c0000fbfc8816c87ea075040480a2c97ea1130483e804a31304c1e006a3e27ea3d2"
    "7ea14c00a3c07ea14e00a3c27e8e06e27ebed07c31ffb93002f3a4fac7064c001600a1e27ea34e00fb31c08ec0beb47c"
    "b4428a16c97ecd13720b8a16c97eff36e27e6a00cbbe887cac84c07408b40e31dbcd10ebf3f4ebfd466572726f782049"
    "534f3a2063616e6e6f7420726561642074686520626f6f7420696d6167650d0a00909090100001000006000000000000"
    "0000000090909090909090909090909031c08ed88ec0be0006bf007cb90001f3a5ea007c00002e3a16f90174052eff2e"
    "f00180fc41741180fc42741780fc000f84a601b401e9ac01bb55aab430b90100e9980166601e062e89360c022e8c1e0e"
    "02660fb74c022e890e10028b7c048b5c06668b440866837c0c000f8555016689c26601ca0f824b012e663b1620020f87"
    "410189fac1ea0401d383e70f0e1f85c90f844101a8030f85a60083f9040f829f00665051c1e90283f9107603b9100089"
    "dac1e20401faf7da7410c1ea0b7505596658eb7c39d1760289d16689c266c1ea026603161c02668916040266c7060802"
    "00000000890efe01893e0002891e0202befc018a16f801b442519cff1ef001598b16fe01c706fe010100c70600023002"
    "0e8f0602020f82920085d20f848c0039ca0f87860089d1c1e20701d35a6658c1e10229ca660fb7c96601c889d1e94eff"
    "6650516689c266c1ea026603161c02663b16f401742f668916040266c706080200000000befc018a16f801b4429cff1e"
    "f0017237833efe01017530668b160402668916f40159665866505183e003c1e009be300201c68ec357b90001f3a55f83"
    "c320596658664049e9e3fe5966588b16100229cac5360c02895402071f6661b404eb212ec5360c02c744020000071f66"
    "61b401eb0f071f666130e45589e5806606fe5dcf5589e5804e06015dcf90909000000000ffffffff0000909010000100"
    "3002000000000000000000000000000000000000465849534f4254310000000000000000909090909090909090909090"
)
FIXED_DATE = (2026, 1, 1, 0, 0, 0)


def both16(n):
    return struct.pack("<H", n) + struct.pack(">H", n)


def both32(n):
    return struct.pack("<I", n) + struct.pack(">I", n)


def pad(text, length, fill=b" "):
    data = text.encode("ascii") if isinstance(text, str) else text
    assert len(data) <= length, text
    return data + fill * (length - len(data))


def dir_date():
    y, mo, d, h, mi, s = FIXED_DATE
    return bytes([y - 1900, mo, d, h, mi, s, 0])


def vol_date():
    y, mo, d, h, mi, s = FIXED_DATE
    return ("%04d%02d%02d%02d%02d%02d00" % (y, mo, d, h, mi, s)).encode() + b"\x00"


def iso_name(name):
    """ISO 9660 2단계 이름: 대문자·숫자·_ 와 점 하나, 31자까지, 끝에 ;1"""
    base, dot, ext = name.upper().rpartition(".")
    if not dot:
        base, ext = ext, ""
    clean = lambda t: "".join(c if c.isalnum() and c.isascii() or c == "_" else "_" for c in t)
    base, ext = clean(base), clean(ext)
    full = base + "." + ext
    if len(full) > 30:
        base = base[:30 - len(ext) - 1]
        full = base + "." + ext
    return full + ";1"


def dir_record(ident, extent, size, is_dir):
    length = 33 + len(ident)
    if length % 2:
        length += 1
    rec = bytes([length, 0]) + both32(extent) + both32(size) + dir_date()
    rec += bytes([2 if is_dir else 0, 0, 0]) + both16(1) + bytes([len(ident)]) + ident
    return rec + b"\x00" * (length - len(rec))


def sectors(n):
    return (n + SECTOR - 1) // SECTOR



# ---------------------------------------------------------------- FAT 읽기 ----

class FatReader:
    """FAT12/16/32 읽기(긴 이름 포함). files()는 {"/efi/boot/bootx64.efi": 바이트, ...}"""

    def __init__(self, data):
        self.d = data
        bps, spc, rsvd, nfats, rootent, tot16 = struct.unpack_from("<HBHBHH", data, 11)
        fatsz16, = struct.unpack_from("<H", data, 22)
        tot32, fatsz32 = struct.unpack_from("<II", data, 32)
        self.root_cluster, = struct.unpack_from("<I", data, 44)
        fatsz = fatsz16 or fatsz32
        tot = tot16 or tot32
        rootsec = (rootent * 32 + bps - 1) // bps
        clusters = (tot - rsvd - nfats * fatsz - rootsec) // spc
        self.kind = 12 if clusters < 4085 else 16 if clusters < 65525 else 32
        self.cs = bps * spc
        self.fat_off = rsvd * bps
        self.root_off = (rsvd + nfats * fatsz) * bps
        self.root_len = rootent * 32
        self.data_off = self.root_off + rootsec * bps

    def next(self, c):
        if self.kind == 16:
            return struct.unpack_from("<H", self.d, self.fat_off + c * 2)[0]
        if self.kind == 32:
            return struct.unpack_from("<I", self.d, self.fat_off + c * 4)[0] & 0x0FFFFFFF
        v = struct.unpack_from("<H", self.d, self.fat_off + c + c // 2)[0]
        return v >> 4 if c & 1 else v & 0xFFF

    def chain(self, c, size=None):
        end = {12: 0xFF8, 16: 0xFFF8, 32: 0x0FFFFFF8}[self.kind]
        out = bytearray()
        while 2 <= c < end:
            at = self.data_off + (c - 2) * self.cs
            out += self.d[at:at + self.cs]
            c = self.next(c)
        return bytes(out if size is None else out[:size])

    def entries(self, raw):
        lfn = {}
        for i in range(0, len(raw), 32):
            e = raw[i:i + 32]
            if e[0] == 0:
                break
            if e[0] == 0xE5:
                lfn = {}
                continue
            if e[11] == 0x0F:
                part = e[1:11] + e[14:26] + e[28:32]
                lfn[e[0] & 0x1F] = part
                continue
            if e[11] & 0x08:
                lfn = {}
                continue
            if lfn:
                text = b"".join(lfn[k] for k in sorted(lfn)).decode("utf-16-le")
                name = text.split("\x00")[0]
            else:
                base, ext = e[0:8].decode("ascii").rstrip(), e[8:11].decode("ascii").rstrip()
                name = base + ("." + ext if ext else "")
                if e[12] & 0x08:
                    name = name.lower()
            lfn = {}
            if name in (".", ".."):
                continue
            hi, = struct.unpack_from("<H", e, 20)
            lo, size = struct.unpack_from("<HI", e, 26)
            yield name, e[11], (hi << 16) | lo, size

    def files(self):
        out = {}

        def walk(raw, prefix):
            for name, attr, cluster, size in self.entries(raw):
                path = prefix + "/" + name
                if attr & 0x10:
                    walk(self.chain(cluster), path)
                else:
                    out[path] = self.chain(cluster, size) if size else b""

        walk(self.chain(self.root_cluster) if self.kind == 32 else
             self.d[self.root_off:self.root_off + self.root_len], "")
        return out


# ---------------------------------------------------------------- FAT 쓰기 ----

def short_name(name, used):
    """긴 이름이 필요한가와 8.3 짧은 이름(11바이트)"""
    base, dot, ext = name.rpartition(".")
    if not dot:
        base, ext = name, ""
    ok = lambda t, n: 0 < len(t) <= n and all(c.isupper() or c.isdigit() or c in "_-~!#$%&'()@^`{}" for c in t)
    if ok(base, 8) and (ext == "" or ok(ext, 3)):
        sn = base.ljust(8).encode() + ext.ljust(3).encode()
        used.add(sn)
        return False, sn
    clean = lambda t: "".join(c for c in t.upper() if c.isalnum() or c == "_")
    b, x = clean(base) or "FILE", clean(ext)[:3]
    for i in range(1, 100):
        tail = "~%d" % i
        sn = (b[:8 - len(tail)] + tail).ljust(8).encode() + x.ljust(3).encode()
        if sn not in used:
            used.add(sn)
            return True, sn
    raise SystemExit("too many similar names: %s" % name)


def lfn_checksum(sn):
    s = 0
    for c in sn:
        s = (((s & 1) << 7) + (s >> 1) + c) & 0xFF
    return s


def dir_entries(children):
    """children: [(이름, 속성, 첫 클러스터, 크기)] -> 바이트(긴 이름 항목 포함)"""
    used = set()
    out = bytearray()
    for name, attr, cluster, size in children:
        if name in (".", ".."):
            sn, need_lfn = name.ljust(11).encode(), False
        else:
            need_lfn, sn = short_name(name, used)
        if need_lfn:
            text = name.encode("utf-16-le") + b"\x00\x00"
            chars = [text[i:i + 2] for i in range(0, len(text), 2)]
            parts = [chars[i:i + 13] for i in range(0, len(chars), 13)]
            ck = lfn_checksum(sn)
            for n in range(len(parts), 0, -1):
                ch = parts[n - 1] + [b"\xff\xff"] * (13 - len(parts[n - 1]))
                raw = b"".join(ch)
                e = bytearray(32)
                e[0] = n | (0x40 if n == len(parts) else 0)
                e[1:11], e[11], e[13], e[14:26], e[28:32] = raw[0:10], 0x0F, ck, raw[10:22], raw[22:26]
                out += e
        e = bytearray(32)
        e[0:11] = sn
        e[11] = attr
        e[14:16] = struct.pack("<H", 0)          # 만든 시각 00:00
        e[16:18] = e[18:20] = e[24:26] = struct.pack("<H", ((FIXED_DATE[0] - 1980) << 9) | (FIXED_DATE[1] << 5) | FIXED_DATE[2])
        e[20:22] = struct.pack("<H", cluster >> 16)
        e[26:28] = struct.pack("<H", cluster & 0xFFFF)
        e[28:32] = struct.pack("<I", size)
        out += e
    return bytes(out)


def make_fat16(files, align=SECTOR):
    """files: {"/kernel-x86_64": 바이트, "/efi/boot/bootx64.efi": ...} -> (FAT16 바이트, {경로: (자리, 크기)}).
    파일 내용은 클러스터를 이어서 쓰고, 시작 자리를 align(CD 섹터) 배수에 맞춰요. 데이터 영역도 align 배수에서 시작해요.
    bootloader의 2단계는 FAT12/16의 맨 위 폴더만 읽고 긴 이름 항목은 하나(13자)까지만 알아서 맨 위 이름은 13자 이하예요."""
    bps, rootent = 512, 512
    dirs = {""}
    for path in files:
        parts = path.strip("/").split("/")
        assert len(parts) > 1 or len(parts[0]) <= 13, "root names must be <= 13 chars: %s" % path
        for i in range(1, len(parts)):
            dirs.add("/" + "/".join(parts[:i]))
    total = sum(len(d) for d in files.values())
    for spc in (1, 2, 4, 8, 16, 32, 64):
        cs = bps * spc
        need = sum(-(-len(d) // cs) + max(0, align // cs - 1) for d in files.values()) + len(dirs) * 2 + 16
        if need <= 65524:
            break
    else:
        raise SystemExit("FAT16 too small for %d bytes" % total)
    clusters = max(need, 4085 + 16)
    fatsz = -(-(clusters + 2) * 2 // bps)
    rootsec = rootent * 32 // bps
    rsvd = 1
    while (rsvd + 2 * fatsz + rootsec) * bps % align:
        rsvd += 1
    data_off = (rsvd + 2 * fatsz + rootsec) * bps
    fat = [0] * (clusters + 2)
    fat[0], fat[1] = 0xFFF8, 0xFFFF
    data = bytearray(clusters * cs)
    nxt = 2
    where = {}

    def alloc(blob, aligned):
        nonlocal nxt
        if aligned:
            while ((nxt - 2) * cs) % align:
                nxt += 1
        n = max(1, -(-len(blob) // cs))
        first = nxt
        assert first + n <= clusters + 2, "FAT16 is full"
        for i in range(n):
            fat[first + i] = first + i + 1 if i + 1 < n else 0xFFFF
        data[(first - 2) * cs:(first - 2) * cs + len(blob)] = blob
        nxt += n
        return first

    # 파일 먼저(큰 것부터, 자리를 맞춰서), 폴더는 나중에 내용을 알 때 써요
    first_of = {}
    for path, blob in sorted(files.items(), key=lambda x: -len(x[1])):
        first_of[path] = alloc(blob, True) if blob else 0
        if blob:
            where[path] = (data_off + (first_of[path] - 2) * cs, len(blob))
    # 폴더: 깊은 것부터. 클러스터를 먼저 잡고(.. 때문에) 내용을 채워요
    for d in sorted(dirs - {""}, key=lambda x: -x.count("/")):
        first_of[d] = alloc(b"\x00" * cs, False)

    def children(d):
        out = []
        for p in sorted(set(files) | (dirs - {""})):
            parent, _, name = p.rpartition("/")
            if parent == d:
                is_dir = p in dirs
                out.append((name, 0x10 if is_dir else 0x20, first_of.get(p, 0), 0 if is_dir else len(files[p])))
        return out

    for d in sorted(dirs - {""}):
        parent = d.rpartition("/")[0]
        raw = dir_entries([(".", 0x10, first_of[d], 0), ("..", 0x10, first_of.get(parent, 0) if parent else 0, 0)] + children(d))
        assert len(raw) <= cs, "directory too big: %s" % d
        at = (first_of[d] - 2) * cs
        data[at:at + len(raw)] = raw
    root = dir_entries(children(""))
    assert len(root) <= rootent * 32
    total_sectors = rsvd + 2 * fatsz + rootsec + clusters * spc
    boot = bytearray(bps)
    boot[0:3] = b"\xeb\x3c\x90"
    boot[3:11] = b"FERROX  "
    struct.pack_into("<HBHBHHBHHHII", boot, 11, bps, spc, rsvd, 2, rootent,
                     total_sectors if total_sectors < 0x10000 else 0, 0xF8, fatsz, 32, 64, 0,
                     0 if total_sectors < 0x10000 else total_sectors)
    boot[36], boot[38] = 0x80, 0x29
    boot[39:43] = b"FX42"
    boot[43:54] = b"FERROX     "
    boot[54:62] = b"FAT16   "
    boot[510:512] = b"\x55\xaa"
    fat_bytes = struct.pack("<%dH" % len(fat), *fat)
    fat_bytes += b"\x00" * (fatsz * bps - len(fat_bytes))
    img = bytes(boot) + b"\x00" * ((rsvd - 1) * bps) + fat_bytes + fat_bytes + root.ljust(rootent * 32, b"\x00") + bytes(data)
    assert len(img) == total_sectors * bps and len(img) == data_off + len(data)
    return img, where


def gpt_partition(image):
    """GPT 디스크 이미지에서 EFI 시스템 파티션(없으면 첫 파티션)의 내용"""
    data = open(image, "rb").read()
    if data[512:520] != b"EFI PART":
        raise SystemExit("%s: no GPT header" % image)
    entries_lba, count, entry_size = struct.unpack_from("<QII", data, 512 + 72)
    esp = bytes.fromhex("28732ac11ff8d211ba4b00a0c93ec93b")
    found = None
    for i in range(count):
        at = entries_lba * 512 + i * entry_size
        kind = data[at:at + 16]
        if kind == b"\x00" * 16:
            continue
        first, last = struct.unpack_from("<QQ", data, at + 32)
        if kind == esp or found is None:
            found = data[first * 512:(last + 1) * 512]
            if kind == esp:
                break
    if found is None:
        raise SystemExit("%s: no partition in the GPT" % image)
    return found


def mbr_parts(image):
    """BIOS 디스크 이미지(bootloader 0.11): (MBR 512바이트, 2단계 바이트(파티션 1), FAT 바이트(파티션 2))"""
    data = open(image, "rb").read()
    if data[510:512] != b"\x55\xaa":
        raise SystemExit("%s: no MBR signature" % image)
    parts = []
    for i in range(2):
        lba, n = struct.unpack_from("<II", data, 446 + 16 * i + 8)
        parts.append(data[lba * 512:(lba + n) * 512])
        if i == 0 and lba != 1:
            raise SystemExit("%s: the second stage is not right after the MBR" % image)
    return data[:512], parts[0], parts[1]


def build(bios, uefi, files, volume="FERROX", kernel=None, ramdisk=None):
    """ISO 바이트를 돌려줘요. files: [(이름, 바이트)]"""
    fat_files = {}
    mbr = stage2 = None
    if uefi:
        fat_files.update(FatReader(gpt_partition(uefi)).files())
    if bios:
        mbr, stage2, bios_fat = mbr_parts(bios)
        fat_files.update(FatReader(bios_fat).files())
    if kernel is not None:
        fat_files["/kernel-x86_64"] = kernel
    if ramdisk is not None:
        fat_files["/ramdisk"] = ramdisk
    fat, where = make_fat16(fat_files)

    entries = sorted(((iso_name(n), d) for n, d in files), key=lambda x: x[0])
    names = [n for n, _ in entries]
    assert len(set(names)) == len(names), "two files get the same ISO name: %s" % names
    recs = [dir_record(b"\x00", 0, 0, True), dir_record(b"\x01", 0, 0, True)] + \
        [dir_record(n.encode(), 0, 0, False) for n in names]
    dir_size, used = 0, 0
    for r in recs:
        if used + len(r) > SECTOR:
            dir_size += SECTOR
            used = 0
        used += len(r)
    dir_size += SECTOR
    root_lba = 21
    catalog_lba = root_lba + dir_size // SECTOR
    at = catalog_lba + 1
    boot_lba = disk_lba = None
    if bios:
        boot_lba = at
        at += 1
        disk_lba = at                         # 가짜 디스크 = MBR + 2단계 + (CD 섹터에 맞춘 틈) + FAT
        head = 512 + len(stage2)
        at += sectors(head)
    fat_lba = at
    at += sectors(len(fat))
    # 보통 파일: 내용이 FAT 안 파일과 같으면 같은 자리를 가리켜요
    by_hash = {hashlib.sha256(fat_files[p]).digest(): fat_lba + off // SECTOR for p, (off, _) in where.items()}
    file_lbas = []
    tail = []
    for _, d in entries:
        lba = by_hash.get(hashlib.sha256(d).digest())
        if lba is None:
            tail.append(d)
            lba = -len(tail)                  # 나중에 FAT 앞에 끼워요
        file_lbas.append(lba)
    # 따로 넣는 파일은 FAT 앞에 두어요(FAT이 ISO 맨 끝이어야 해서)
    extra = sum(max(1, sectors(len(d))) for d in tail)
    if extra:
        fat_lba += extra
        at += extra
        by_hash = {k: v + extra for k, v in by_hash.items()}
        pos = fat_lba - extra
        placed = []
        for d in tail:
            placed.append(pos)
            pos += max(1, sectors(len(d)))
        file_lbas = [placed[-lba - 1] if lba < 0 else lba + extra for lba in file_lbas]
    total = at
    if bios:
        # 따로 넣은 파일이 가짜 디스크의 2단계와 FAT 사이에 들어가도 돼요: MBR 파티션 2의 시작만 고치면 돼요
        part2 = (fat_lba - disk_lba) * (SECTOR // 512)
        mbr = bytearray(mbr)
        struct.pack_into("<II", mbr, 446 + 16 + 8, part2, len(fat) // 512)

    iso = bytearray(total * SECTOR)

    def put(lba, data):
        iso[lba * SECTOR:lba * SECTOR + len(data)] = data

    root = bytearray(dir_size)
    recs = [dir_record(b"\x00", root_lba, dir_size, True), dir_record(b"\x01", root_lba, dir_size, True)] + \
        [dir_record(n.encode(), lba, len(d), False) for (n, d), lba in zip(entries, file_lbas)]
    off = 0
    for r in recs:
        if off % SECTOR + len(r) > SECTOR:
            off = (off // SECTOR + 1) * SECTOR
        root[off:off + len(r)] = r
        off += len(r)
    put(root_lba, root)
    for (_, d), lba in zip(entries, file_lbas):
        if lba < fat_lba:
            put(lba, d)
    if bios:
        assert len(ISOBOOT) <= SECTOR, "the boot program must fit in one CD sector"
        boot = bytearray(ISOBOOT)
        m = boot.index(b"FXISOBT1") + 8
        boot[m:m + 8] = struct.pack("<II", disk_lba, (total - disk_lba) * (SECTOR // 512))
        put(boot_lba, boot)
        put(disk_lba, bytes(mbr) + stage2)
    put(fat_lba, fat)

    put(19, bytes([1, 0]) + struct.pack("<I", root_lba) + struct.pack("<H", 1) + b"\x00\x00")
    put(20, bytes([1, 0]) + struct.pack(">I", root_lba) + struct.pack(">H", 1) + b"\x00\x00")

    pvd = bytearray(SECTOR)
    pvd[0:8] = b"\x01CD001\x01\x00"
    pvd[8:40] = pad("", 32)
    pvd[40:72] = pad(volume, 32)
    pvd[80:88] = both32(total)
    pvd[120:124] = both16(1)
    pvd[124:128] = both16(1)
    pvd[128:132] = both16(SECTOR)
    pvd[132:140] = both32(10)
    pvd[140:144] = struct.pack("<I", 19)
    pvd[148:152] = struct.pack(">I", 20)
    pvd[156:190] = dir_record(b"\x00", root_lba, dir_size, True)
    pvd[190:318] = pad("", 128)
    pvd[318:446] = pad("FERROX", 128)
    pvd[446:574] = pad("", 128)
    pvd[574:702] = pad("TOOLS/MKISO.PY", 128)
    pvd[702:813] = pad("", 111)
    pvd[813:830] = vol_date()
    pvd[830:847] = vol_date()
    pvd[847:864] = b"0" * 16 + b"\x00"
    pvd[864:881] = vol_date()
    pvd[881] = 1
    put(16, pvd)

    br = bytearray(SECTOR)
    br[0:7] = b"\x00CD001\x01"
    br[7:39] = pad("EL TORITO SPECIFICATION", 32, b"\x00")
    br[0x47:0x4b] = struct.pack("<I", catalog_lba)
    put(17, br)
    put(18, b"\xffCD001\x01")

    cat = bytearray(SECTOR)
    val = bytearray(32)
    val[0] = 1
    val[1] = 0 if bios else 0xEF
    val[4:28] = pad("FERROX", 24, b"\x00")
    val[30], val[31] = 0x55, 0xAA
    s = sum(struct.unpack("<16H", bytes(val))) & 0xFFFF
    val[28:30] = struct.pack("<H", (-s) & 0xFFFF)
    cat[0:32] = val

    def entry(count, lba):
        e = bytearray(32)
        e[0] = 0x88                           # 켤 수 있음, 흉내 없음, 0x7c0 세그먼트
        e[6:8] = struct.pack("<H", count)
        e[8:12] = struct.pack("<I", lba)
        return e

    count = len(fat) // 512
    efi_entry = entry(count if count <= 0xFFFF else 0, fat_lba)
    if bios:
        cat[32:64] = entry((len(ISOBOOT) + 511) // 512, boot_lba)
        if uefi:
            head = bytearray(32)
            head[0], head[1] = 0x91, 0xEF         # 마지막 구역 머리, UEFI
            head[2:4] = struct.pack("<H", 1)
            head[4:32] = pad("UEFI", 28, b"\x00")
            cat[64:96] = head
            cat[96:128] = efi_entry
    else:
        cat[32:64] = efi_entry
    put(catalog_lba, cat)
    return bytes(iso)


def main():
    ap = argparse.ArgumentParser(description="Ferrox ISO (BIOS + UEFI El Torito, one shared FAT)")
    ap.add_argument("--bios", help="BIOS disk image (MBR) from build.rs")
    ap.add_argument("--uefi", help="UEFI disk image (GPT) from build.rs")
    ap.add_argument("--kernel", help="put this kernel ELF in the FAT (kernel-x86_64)")
    ap.add_argument("--ramdisk", help="put this RAM disk in the FAT (ramdisk)")
    ap.add_argument("--file", action="append", default=[], metavar="NAME=PATH", help="plain file in the ISO root")
    ap.add_argument("--volume", default="FERROX")
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    if not a.bios and not a.uefi:
        ap.error("give --bios, --uefi or both")
    read = lambda p: open(p, "rb").read() if p else None
    files = []
    for spec in a.file:
        name, _, path = spec.partition("=")
        files.append((name, read(path)))
    data = build(a.bios, a.uefi, files, a.volume.upper(), read(a.kernel), read(a.ramdisk))
    tmp = a.out + ".tmp"
    with open(tmp, "wb") as f:
        f.write(data)
    os.replace(tmp, a.out)
    print("%s: %d bytes (%.2f MB), sha256 %s" % (a.out, len(data), len(data) / 1e6, hashlib.sha256(data).hexdigest()[:16]))


if __name__ == "__main__":
    sys.exit(main())
