#!/usr/bin/env python3
"""
(18단계) 성능 재기용 "tap" 네트워크 도우미. 리눅스 호스트의 root 권한이 있어야 해요.

QEMU의 기본 사용자 모드 네트워크(slirp)는 호스트 포트를 대신 열어 주는데, 그 소켓의 대기열이
1칸뿐(libslirp의 listen(s, 1))이에요. 연결이 한꺼번에 몰리면 호스트 커널이 SYN을 버리고,
클라이언트는 1초, 3초, 7초 뒤에 다시 보내요. 그래서 성능을 재면 OS가 아니라 이 1칸이 병목이 돼요.
(호스트에서 `nstat -az TcpExtListenOverflows`가 늘어나는 것으로 확인할 수 있어요.)

tap을 쓰면 호스트와 OS가 진짜 이더넷 선으로 이어진 것처럼 통해요. 대기열이 여러 개인 tap
(multi_queue)이면 virtio-net도 큐를 여러 개 쓸 수 있어요.

    sudo python3 tools/tapnet.py up 4      # tap18(대기열 4개), 호스트 10.18.0.1, OS 10.18.0.2
    MYOS_NET="$(python3 tools/tapnet.py qemu 4)" cargo run --release
    sudo python3 tools/tapnet.py down

`up`은 DHCP 서버를 같이 돌리느라 끝나지 않아요(Ctrl+C로 끝내요). tools/bench.py --tap이 이걸 알아서 해요.
"""
import os
import socket
import struct
import subprocess
import sys
import threading

TAP = "tap18"
HOST_IP = "10.18.0.1"
GUEST_IP = "10.18.0.2"
MASK = "255.255.255.0"


def qemu_args(queues):
    """QEMU에 줄 네트워크 인자(MYOS_NET). 대기열 N개면 MSI-X 벡터는 2N+2개가 필요해요."""
    queues = max(1, int(queues))
    netdev = "tap,id=net0,ifname=%s,script=no,downscript=no" % TAP
    device = "virtio-net-pci,netdev=net0"
    if queues > 1:
        netdev += ",queues=%d" % queues
        device += ",mq=on,vectors=%d" % (2 * queues + 2)
    return "-netdev %s -device %s" % (netdev, device)


def sh(*cmd, check=True):
    return subprocess.run(cmd, check=check, capture_output=True, text=True)


def up(queues=1):
    """tap을 만들어요. QEMU는 대기열이 1개면 보통 tap, 여러 개면 multi_queue tap만 열 수 있어요."""
    down(quiet=True)
    sh("ip", "tuntap", "add", "dev", TAP, "mode", "tap", *(["multi_queue"] if int(queues) > 1 else []))
    sh("ip", "addr", "add", HOST_IP + "/24", "dev", TAP)
    sh("ip", "link", "set", TAP, "up")


def down(quiet=False):
    r = sh("ip", "link", "del", TAP, check=False)
    if r.returncode != 0 and not quiet:
        print(r.stderr.strip(), file=sys.stderr)


def _ip(s):
    return socket.inet_aton(s)


class Dhcp(threading.Thread):
    """OS 하나에게 GUEST_IP를 주는 아주 작은 DHCP 서버(OFFER, ACK만 해요)."""

    def __init__(self):
        super().__init__(daemon=True)
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, TAP.encode())
        self.sock.bind(("0.0.0.0", 67))
        self.leases = 0

    def run(self):
        while True:
            try:
                m, _ = self.sock.recvfrom(2048)
            except OSError:
                return
            if len(m) < 240 or m[0] != 1 or m[236:240] != b"\x63\x82\x53\x63":
                continue
            kind, i = 0, 240
            while i + 1 < len(m) and m[i] != 255:
                if m[i] == 0:
                    i += 1
                    continue
                if m[i] == 53:
                    kind = m[i + 2]
                i += 2 + m[i + 1]
            reply = {1: 2, 3: 5}.get(kind)  # DISCOVER -> OFFER, REQUEST -> ACK
            if reply is None:
                continue
            out = bytearray(m[:240])
            out[0] = 2
            out[16:20] = _ip(GUEST_IP)
            out[20:24] = _ip(HOST_IP)
            opts = bytes([53, 1, reply]) + bytes([54, 4]) + _ip(HOST_IP) + bytes([1, 4]) + _ip(MASK)
            opts += bytes([3, 4]) + _ip(HOST_IP) + bytes([6, 4]) + _ip(HOST_IP) + bytes([51, 4]) + struct.pack(">I", 86400)
            out += opts + bytes([255])
            out += bytes(max(0, 300 - len(out)))
            self.sock.sendto(bytes(out), ("255.255.255.255", 68))
            if reply == 5:
                self.leases += 1

    def stop(self):
        self.sock.close()


def main():
    if len(sys.argv) < 2 or sys.argv[1] not in ("up", "down", "qemu"):
        print(__doc__)
        return 2
    if sys.argv[1] == "qemu":
        print(qemu_args(sys.argv[2] if len(sys.argv) > 2 else 1))
        return 0
    if sys.argv[1] == "down":
        down()
        return 0
    queues = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    up(queues)
    d = Dhcp()
    d.start()
    print("%s 준비됐어요: 호스트 %s, OS %s. Ctrl+C로 끝내요." % (TAP, HOST_IP, GUEST_IP))
    try:
        d.join()
    except KeyboardInterrupt:
        pass
    finally:
        d.stop()
        down()
    return 0


if __name__ == "__main__":
    sys.exit(main())
