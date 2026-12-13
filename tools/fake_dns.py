#!/usr/bin/env python3
"""시험용 가짜 DNS 서버. 바깥 인터넷에 묻지 않고, 정해 둔 이름에만 답해요.

쓰는 법 (내 컴퓨터에서):  python3 tools/fake_dns.py
그다음 OS 안에서:          nslookup myos.test 10.0.2.2 5353

QEMU 안의 10.0.2.2는 내 컴퓨터의 127.0.0.1이라서, OS가 보낸 질문이 이 프로그램에 와요.
표에 없는 이름에는 "그런 이름 없음(NXDOMAIN)"으로 답해요. Ctrl+C로 끝내요.
"""
import socket
import struct

# 이름 -> IPv4 주소. 192.0.2.x는 문서/시험용으로 정해진 주소예요(실제로는 아무도 안 써요).
TABLE = {
    b'myos.test': bytes([10, 0, 2, 2]),
    b'gateway.myos.test': bytes([10, 0, 2, 2]),
    b'example.myos.test': bytes([192, 0, 2, 10]),
}

s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.bind(('127.0.0.1', 5353))
print('fake DNS on 127.0.0.1:5353 (names:', ', '.join(n.decode() for n in TABLE), ')')
while True:
    q, addr = s.recvfrom(512)
    if len(q) < 17:
        continue
    tid = q[:2]
    # 질문의 이름: "길이+글자"가 0이 나올 때까지 이어져요.
    i, labels = 12, []
    while i < len(q) and q[i]:
        labels.append(q[i + 1:i + 1 + q[i]])
        i += 1 + q[i]
    name = b'.'.join(labels).lower()
    qend = i + 5  # 끝의 0, 종류 2바이트, 클래스 2바이트
    question = q[12:qend]
    ip = TABLE.get(name)
    if ip is None:
        # 플래그 0x8183: 응답, 재귀 요청/가능, 오류 코드 3(NXDOMAIN)
        s.sendto(tid + struct.pack('>HHHHH', 0x8183, 1, 0, 0, 0) + question, addr)
        continue
    # 답 레코드: 이름은 압축 포인터(0xc00c = 12번째 바이트의 이름), 종류 A, 클래스 IN, TTL 300초, 길이 4
    answer = b'\xc0\x0c' + struct.pack('>HHIH', 1, 1, 300, 4) + ip
    s.sendto(tid + struct.pack('>HHHHH', 0x8180, 1, 1, 0, 0) + question + answer, addr)
