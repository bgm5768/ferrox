#!/usr/bin/env python3
"""MyFS 디스크 이미지를 호스트(내 컴퓨터)에서 들여다보는 도구.

커널과 똑같은 디스크 배치(src/diskfs.rs의 설명)를 파이썬으로 다시 읽어요.
OS를 켜지 않고도 disk.img 안에 무엇이 저장됐는지 확인할 수 있어요. 읽기만 하고 절대 쓰지 않아요.

    python3 tools/myfs_inspect.py disk.img             # 슈퍼블록, 사용량, 전체 파일 목록
    python3 tools/myfs_inspect.py disk.img /note.txt   # 파일 하나의 내용 (경로는 /disk 를 뗀 것)
"""
import struct
import sys

BLOCK = 1024
INODE_SIZE = 64
DIRECT = 12
PTRS = BLOCK // 4
KINDS = {0: "free", 1: "file", 2: "dir"}


class Image:
    def __init__(self, path):
        with open(path, "rb") as f:
            self.data = f.read()
        sb = self.block(0)
        if sb[:8] != b"MYOSDISK":
            sys.exit("이 이미지에는 MyFS 슈퍼블록이 없어요 (아직 포맷 전인 빈 디스크일 수 있어요).")
        fields = struct.unpack_from("<11I", sb, 8)
        names = ["version", "block_size", "total_blocks", "inode_count", "bitmap_start", "bitmap_blocks",
                 "inode_start", "inode_blocks", "data_start", "state", "mount_count"]
        self.sb = dict(zip(names, fields))

    def block(self, n):
        return self.data[n * BLOCK:(n + 1) * BLOCK]

    def used(self, n):
        bitmap = b"".join(self.block(self.sb["bitmap_start"] + i) for i in range(self.sb["bitmap_blocks"]))
        return bitmap[n // 8] >> (n % 8) & 1

    def inode(self, ino):
        blk = self.block(self.sb["inode_start"] + ino // (BLOCK // INODE_SIZE))
        at = (ino % (BLOCK // INODE_SIZE)) * INODE_SIZE
        kind, _, size = struct.unpack_from("<HHI", blk, at)
        direct = struct.unpack_from(f"<{DIRECT}I", blk, at + 8)
        (indirect,) = struct.unpack_from("<I", blk, at + 8 + DIRECT * 4)
        return kind, size, list(direct), indirect

    def blocks_of(self, ino):
        kind, size, direct, indirect = self.inode(ino)
        out = list(direct)
        if indirect:
            out += list(struct.unpack_from(f"<{PTRS}I", self.block(indirect)))
        return out[: (size + BLOCK - 1) // BLOCK]

    def read(self, ino):
        kind, size, _, _ = self.inode(ino)
        content = b"".join(self.block(b) if b else bytes(BLOCK) for b in self.blocks_of(ino))
        return content[:size]

    def entries(self, ino):
        raw = self.read(ino)
        for i in range(0, len(raw), 32):
            child, length = struct.unpack_from("<IB", raw, i)
            if child:
                yield raw[i + 5:i + 5 + length].decode(errors="replace"), child

    def lookup(self, path):
        ino = 1
        for name in [p for p in path.split("/") if p]:
            ino = dict(self.entries(ino)).get(name)
            if ino is None:
                sys.exit(f"없는 경로예요: {path}")
        return ino

    def tree(self, ino=1, prefix="/"):
        for name, child in sorted(self.entries(ino)):
            kind, size, direct, indirect = self.inode(child)
            nblocks = len([b for b in self.blocks_of(child) if b]) + (1 if indirect else 0)
            if kind == 2:
                print(f"  {prefix}{name}/   (inode {child}, {nblocks} blocks)")
                self.tree(child, prefix + name + "/")
            else:
                print(f"  {prefix}{name}   {size} bytes (inode {child}, {nblocks} blocks"
                      f"{', indirect ' + str(indirect) if indirect else ''})")


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    img = Image(sys.argv[1])
    if len(sys.argv) >= 3:
        sys.stdout.buffer.write(img.read(img.lookup(sys.argv[2])))
        return
    sb = img.sb
    state = {1: "clean (shutdown 으로 깔끔하게 내려짐)", 2: "mounted (쓰는 중이었거나 그냥 꺼짐)"}.get(sb["state"], "?")
    print(f"슈퍼블록: 블록 {sb['total_blocks']}개 x {sb['block_size']}바이트, 아이노드 {sb['inode_count']}개")
    print(f"  비트맵 {sb['bitmap_start']}~{sb['bitmap_start'] + sb['bitmap_blocks'] - 1}, "
          f"아이노드 표 {sb['inode_start']}~{sb['data_start'] - 1}, 데이터 {sb['data_start']}~{sb['total_blocks'] - 1}")
    print(f"  상태: {state}, 마운트 횟수: {sb['mount_count']}")
    used = sum(img.used(b) for b in range(sb["total_blocks"]))
    print(f"사용 중인 블록: {used} / {sb['total_blocks']} ({used} KiB)")
    print("파일:")
    img.tree()


if __name__ == "__main__":
    main()
