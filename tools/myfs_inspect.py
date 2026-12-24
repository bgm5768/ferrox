#!/usr/bin/env python3
"""MyFS 디스크 이미지를 호스트(내 컴퓨터)에서 들여다보는 도구.

커널과 똑같은 디스크 배치(버전 2, kernel/src/diskfs.rs의 설명)를 파이썬으로 다시 읽어요.
OS를 켜지 않고도 disk.img 안에 무엇이 저장됐는지 확인할 수 있어요. 읽기만 하고 절대 쓰지 않아요.

    python3 tools/myfs_inspect.py disk.img             # 슈퍼블록, 사용량, 전체 파일 목록
    python3 tools/myfs_inspect.py disk.img /note.txt   # 파일 하나의 내용 (경로는 /disk 를 뗀 것)
    python3 tools/myfs_inspect.py --check disk.img     # (50단계) 앞뒤가 맞는지 검사. 틀린 곳이 있으면 종료 코드 1

--check가 보는 것: 쓰는 블록은 저마다 꼭 한 곳에서만 가리켜요(두 곳이면 두 파일이 서로 덮어써요), 가리키는 블록은
비트맵에 "쓰는 중"으로 있어요, 비트맵에만 있고 아무도 안 가리키는 블록(잃어버린 블록)이 없어요, 디렉터리 항목은
살아 있는 아이노드를 가리켜요, 링크 수가 이름 수와 같아요, 이름 없는 디렉터리·파일이 없어요.
링크 수가 0인 아이노드(열어 둔 채 지운 파일, 되돌리기 기록이 붙들고 있던 옛 블록)는 다음 마운트 때 커널이 비우니
틀린 게 아니라 "고아"로 따로 세요.
"""
import struct
import sys

BLOCK = 4096
INODE_SIZE = 128
DIRECT = 12
PTRS = BLOCK // 4
DIRENT = 256
S_IFMT, S_IFDIR, S_IFLNK, S_IFREG = 0o170000, 0o040000, 0o120000, 0o100000
KINDS = {S_IFREG: "file", S_IFDIR: "dir", S_IFLNK: "link", 0o010000: "fifo", 0o140000: "sock", 0o020000: "char", 0o060000: "block"}


class BadImage(Exception):
    pass


class Inode:
    def __init__(self, raw):
        self.mode, self.uid, self.gid, self.nlink, self.size = struct.unpack_from("<IIIIQ", raw, 0)
        self.direct = list(struct.unpack_from("<12I", raw, 60))
        self.indirect, self.dindirect = struct.unpack_from("<II", raw, 108)

    @property
    def kind(self):
        return KINDS.get(self.mode & S_IFMT, "?")


class Image:
    def __init__(self, path):
        with open(path, "rb") as f:
            self.data = f.read()
        sb = self.block(0)
        if sb[:8] != b"MYOSDISK":
            raise BadImage("이 이미지에는 MyFS 슈퍼블록이 없어요 (아직 포맷 전인 빈 디스크일 수 있어요).")
        fields = struct.unpack_from("<11I", sb, 8)
        names = ["version", "block_size", "total_blocks", "inode_count", "bitmap_start", "bitmap_blocks",
                 "inode_start", "inode_blocks", "data_start", "state", "mount_count"]
        self.sb = dict(zip(names, fields))
        if self.sb["version"] != 2 or self.sb["block_size"] != BLOCK:
            raise BadImage("버전 %d MyFS예요(이 도구는 버전 2만 읽어요). 한 번 부팅하면 커널이 새 버전으로 옮겨요." % self.sb["version"])
        self.bitmap = b"".join(self.block(self.sb["bitmap_start"] + i) for i in range(self.sb["bitmap_blocks"]))

    def block(self, n):
        return self.data[n * BLOCK:(n + 1) * BLOCK]

    def used(self, n):
        return self.bitmap[n // 8] >> (n % 8) & 1

    def inode(self, ino):
        at = self.sb["inode_start"] * BLOCK + ino * INODE_SIZE
        return Inode(self.data[at:at + INODE_SIZE])

    def table(self, block):
        """간접 블록 표: 블록 번호 1024개"""
        return struct.unpack("<%dI" % PTRS, self.block(block)) if self.sane(block) else (0,) * PTRS

    def sane(self, block):
        return self.sb["data_start"] <= block < self.sb["total_blocks"]

    def pointers(self, node):
        """이 아이노드가 가리키는 모든 블록: (파일 안의 번호, 블록). 표로 쓰는 블록은 번호가 None이에요."""
        for i, b in enumerate(node.direct):
            if b:
                yield i, b
        if node.indirect:
            yield None, node.indirect
            for i, b in enumerate(self.table(node.indirect)):
                if b:
                    yield DIRECT + i, b
        if node.dindirect:
            yield None, node.dindirect
            for j, mid in enumerate(self.table(node.dindirect)):
                if mid:
                    yield None, mid
                    for i, b in enumerate(self.table(mid)):
                        if b:
                            yield DIRECT + PTRS + j * PTRS + i, b

    def read(self, ino):
        node = self.inode(ino)
        out = bytearray(node.size)
        for i, b in self.pointers(node):
            if i is not None and i * BLOCK < node.size:
                piece = self.block(b)[:node.size - i * BLOCK]
                out[i * BLOCK:i * BLOCK + len(piece)] = piece
        return bytes(out)

    def entries(self, ino):
        raw = self.read(ino)
        for i in range(0, len(raw) - DIRENT + 1, DIRENT):
            child, length = struct.unpack_from("<IB", raw, i)
            if child:
                yield raw[i + 6:i + 6 + length].decode(errors="replace"), child

    def lookup(self, path):
        ino = 1
        for name in [p for p in path.split("/") if p]:
            ino = dict(self.entries(ino)).get(name)
            if ino is None:
                raise BadImage(f"없는 경로예요: {path}")
        return ino

    def tree(self, ino=1, prefix="/"):
        for name, child in sorted(self.entries(ino)):
            node = self.inode(child)
            nblocks = len(list(self.pointers(node)))
            if node.kind == "dir":
                print(f"  {prefix}{name}/   (inode {child}, {nblocks} blocks)")
                self.tree(child, prefix + name + "/")
            else:
                to = " -> " + self.read(child).decode(errors="replace") if node.kind == "link" else ""
                print(f"  {prefix}{name}{to}   {node.size} bytes ({node.kind}, inode {child}, {nblocks} blocks)")

    def check(self):
        """(틀린 곳 목록, 숫자들). 숫자: orphans(고아 아이노드 수), orphan_blocks, lost(잃어버린 블록 수), used, files."""
        sb, wrong = self.sb, []
        owner = {}                     # 블록 -> 처음 가리킨 아이노드
        live, orphans, orphan_blocks = {}, [], 0
        for ino in range(1, sb["inode_count"]):
            node = self.inode(ino)
            if node.mode == 0:
                continue
            if node.kind == "?":
                wrong.append("inode %d: 이상한 모드 %o" % (ino, node.mode))
            live[ino] = node
            if node.nlink == 0:
                orphans.append(ino)
            for index, b in self.pointers(node):
                orphan_blocks += node.nlink == 0
                if not self.sane(b):
                    wrong.append("inode %d: 데이터 자리 밖의 블록 %d" % (ino, b))
                    continue
                if b in owner:
                    wrong.append("블록 %d: inode %d와 inode %d가 함께 가리켜요" % (b, owner[b], ino))
                owner.setdefault(b, ino)
                if not self.used(b):
                    wrong.append("블록 %d: inode %d가 쓰는데 비트맵에는 비어 있어요" % (b, ino))
        lost = [b for b in range(sb["data_start"], sb["total_blocks"]) if self.used(b) and b not in owner]
        if lost:
            wrong.append("잃어버린 블록 %d개(비트맵에만 있어요): %s" % (len(lost), lost[:10]))
        # 이름: 루트에서 닿는 디렉터리를 모두 따라가요.
        links = {ino: 0 for ino in live}
        subdirs = {ino: 0 for ino in live}
        links[1] = links.get(1, 0) + 1
        todo, seen = [1], {1}
        while todo:
            d = todo.pop()
            names = set()
            for name, child in self.entries(d):
                if name in names or name in ("", ".", ".."):
                    wrong.append("디렉터리 inode %d: 이름 %r가 겹치거나 이상해요" % (d, name))
                names.add(name)
                if child not in live:
                    wrong.append("디렉터리 inode %d: %r가 빈 아이노드 %d를 가리켜요" % (d, name, child))
                    continue
                links[child] += 1
                if live[child].kind == "dir":
                    subdirs[d] += 1
                    if child in seen:
                        wrong.append("디렉터리 inode %d에 이름이 둘이에요(%r)" % (child, name))
                    else:
                        seen.add(child)
                        todo.append(child)
        for ino, node in live.items():
            if node.nlink == 0:
                if links[ino]:
                    wrong.append("inode %d: 링크 수가 0인데 이름이 %d개 있어요" % (ino, links[ino]))
                continue
            if links[ino] == 0:
                wrong.append("inode %d(%s): 링크 수 %d인데 이름이 없어요" % (ino, node.kind, node.nlink))
                continue
            want = 2 + subdirs[ino] if node.kind == "dir" else links[ino]
            if node.nlink != want:
                wrong.append("inode %d(%s): 링크 수가 %d인데 %d여야 해요" % (ino, node.kind, node.nlink, want))
        return wrong, {"orphans": len(orphans), "orphan_blocks": orphan_blocks, "lost": len(lost), "used": len(owner), "files": len(live),
                       "clean": sb["state"] == 1, "mounts": sb["mount_count"]}


def main():
    argv = sys.argv[1:]
    check = "--check" in argv
    argv = [a for a in argv if a != "--check"]
    if not argv:
        sys.exit(__doc__)
    try:
        img = Image(argv[0])
        if check:
            wrong, n = img.check()
            for w in wrong:
                print("틀림: " + w)
            print("아이노드 %(files)d개, 블록 %(used)d개, 고아 %(orphans)d개(블록 %(orphan_blocks)d개), 잃어버린 블록 %(lost)d개" % n)
            sys.exit(1 if wrong else 0)
        if len(argv) >= 2:
            sys.stdout.buffer.write(img.read(img.lookup(argv[1])))
            return
    except BadImage as e:
        sys.exit(str(e))
    sb = img.sb
    state = {1: "clean (shutdown 으로 깔끔하게 내려짐)", 2: "mounted (쓰는 중이었거나 그냥 꺼짐)"}.get(sb["state"], "?")
    print(f"슈퍼블록: 블록 {sb['total_blocks']}개 x {sb['block_size']}바이트, 아이노드 {sb['inode_count']}개")
    print(f"  비트맵 {sb['bitmap_start']}~{sb['bitmap_start'] + sb['bitmap_blocks'] - 1}, "
          f"아이노드 표 {sb['inode_start']}~{sb['data_start'] - 1}, 데이터 {sb['data_start']}~{sb['total_blocks'] - 1}")
    print(f"  상태: {state}, 마운트 횟수: {sb['mount_count']}")
    used = sum(bin(b).count("1") for b in img.bitmap[:(sb["total_blocks"] + 7) // 8])
    print(f"사용 중인 블록: {used} / {sb['total_blocks']} ({used * BLOCK // 1024} KiB)")
    print("파일:")
    img.tree()


if __name__ == "__main__":
    main()
