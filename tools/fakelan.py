#!/usr/bin/env python3
"""(44단계 점검) 시험용 가짜 네트워크. QEMU의 `-netdev dgram`이 유닉스 소켓으로 이더넷 프레임을 하나씩 주고받아요.

QEMU의 사용자 네트워크는 DHCP에 바로 답해서, "로그인했는데 아직 주소가 없는" 때를 만들 수 없어요. 여기서는 답을
원하는 만큼 늦추거나(delay초) 아예 안 해요(None). 있는 것은 컴퓨터 하나(10.9.0.1)뿐이에요.
  - ARP와 ping에 답해요.
  - DHCP: 첫 DISCOVER에서 delay초가 지난 뒤부터 10.9.0.15를 줘요. nak이 참이면 REQUEST를 늘 거절해요.
  - DNS(UDP 53): 무엇을 물어도 10.9.0.77이라고 답해요.
  - TCP: 모든 포트가 닫혀 있어요(RST). "연결 거절"은 패킷이 정말 오갔다는 뜻이에요.
"""
import os, socket, struct, threading, time

HOST_IP, GUEST_IP = bytes([10, 9, 0, 1]), bytes([10, 9, 0, 15])
MAC = bytes.fromhex("525400090001")


def checksum(b):
    b += b"\0" * (len(b) % 2)
    s = sum(struct.unpack(">%dH" % (len(b) // 2), b))
    while s >> 16:
        s = (s & 0xffff) + (s >> 16)
    return ~s & 0xffff


class FakeLan:
    def __init__(self, folder, delay, nak=False):
        self.delay, self.nak, self.first, self.seen = delay, nak, None, []
        self.mine, self.theirs = os.path.join(folder, "lan-host"), os.path.join(folder, "lan-vm")
        for p in (self.mine, self.theirs):
            if os.path.exists(p):
                os.remove(p)
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
        self.sock.bind(self.mine)
        self.sock.settimeout(0.2)
        self.alive = True
        threading.Thread(target=self._loop, daemon=True).start()

    def qemu(self, device="virtio-net-device"):
        return ("-netdev dgram,id=net0,local.type=unix,local.path=%s,remote.type=unix,remote.path=%s -device %s,netdev=net0"
                % (self.theirs, self.mine, device))

    def close(self):
        self.alive = False

    def _loop(self):
        while self.alive:
            try:
                frame = self.sock.recv(65536)
            except socket.timeout:
                continue
            reply = self._answer(frame)
            if reply:
                try:
                    self.sock.sendto(reply, self.theirs)
                except OSError:
                    pass
        self.sock.close()

    def _ip(self, to_mac, dst, proto, body):
        head = struct.pack(">BBHHHBBH4s4s", 0x45, 0, 20 + len(body), 1, 0, 64, proto, 0, HOST_IP, dst)
        head = head[:10] + struct.pack(">H", checksum(head)) + head[12:]
        return to_mac + MAC + b"\x08\x00" + head + body

    def _udp(self, to_mac, dst, sport, dport, data):
        return self._ip(to_mac, dst, 17, struct.pack(">HHHH", sport, dport, 8 + len(data), 0) + data)

    def _answer(self, f):
        src_mac, kind = f[6:12], f[12:14]
        if kind == b"\x08\x06" and f[20:22] == b"\x00\x01" and f[38:42] == HOST_IP:
            return src_mac + MAC + b"\x08\x06" + f[14:20] + b"\x00\x02" + MAC + HOST_IP + f[22:32]
        if kind != b"\x08\x00":
            return None
        ip = f[14:]
        ip = ip[:struct.unpack(">H", ip[2:4])[0]]
        ihl, proto, src, dst = (ip[0] & 15) * 4, ip[9], ip[12:16], ip[16:20]
        body = ip[ihl:]
        if proto == 17:
            sport, dport = struct.unpack(">HH", body[:4])
            if dport == 67:
                return self._dhcp(src_mac, body[8:])
            if dport == 53 and dst == HOST_IP:
                q = body[8:]
                self.seen.append(("dns", src))
                return self._udp(src_mac, src, 53, sport, q[:2] + b"\x81\x80\x00\x01\x00\x01\0\0\0\0" + q[12:]
                                 + b"\xc0\x0c\x00\x01\x00\x01\0\0\0\x3c\x00\x04" + bytes([10, 9, 0, 77]))
        if dst != HOST_IP:
            return None
        if proto == 1 and body[0] == 8:
            self.seen.append(("ping", src))
            r = b"\0\0\0\0" + body[4:]
            return self._ip(src_mac, src, 1, r[:2] + struct.pack(">H", checksum(r)) + r[4:])
        if proto == 6 and body[13] & 2:
            self.seen.append(("tcp", src))
            sport, dport, seq = struct.unpack(">HHI", body[:8])
            t = struct.pack(">HHIIBBHHH", dport, sport, 0, (seq + 1) & 0xffffffff, 0x50, 0x14, 0, 0, 0)
            c = checksum(HOST_IP + src + struct.pack(">HH", 6, len(t)) + t)
            return self._ip(src_mac, src, 6, t[:16] + struct.pack(">H", c) + t[18:])
        return None

    def _dhcp(self, mac, m):
        i, kind = 240, 0
        while i < len(m) and m[i] != 255:
            if m[i] == 0:
                i += 1
                continue
            if m[i] == 53:
                kind = m[i + 2]
            i += 2 + m[i + 1]
        self.first = self.first or time.time()
        self.seen.append(("dhcp", kind))
        if self.delay is None or time.time() - self.first < self.delay or kind not in (1, 3):
            return None
        reply = {1: 2, 3: 6 if self.nak else 5}[kind]
        out = b"\x02\x01\x06\0" + m[4:8] + bytes(8) + GUEST_IP + HOST_IP + bytes(4) + m[28:44] + bytes(192) + b"\x63\x82\x53\x63"
        out += bytes([53, 1, reply, 54, 4]) + HOST_IP + bytes([51, 4, 0, 0, 14, 16])
        out += bytes([1, 4, 255, 255, 255, 0, 3, 4]) + HOST_IP + bytes([6, 4]) + HOST_IP + b"\xff"
        return self._udp(mac, b"\xff\xff\xff\xff", 67, 68, out)
