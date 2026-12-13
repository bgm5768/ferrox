"""Ed25519 전자 서명 (RFC 8032), 파이썬 표준 라이브러리만으로. (10단계)

pkgtool.py가 키를 만들고 서명할 때 써요. OS 쪽은 같은 알고리즘을 ed25519-compact 크레이트로 확인해요.
코드는 RFC 8032 6장의 참고 구현을 그대로 옮긴 거예요. 짧고 읽기 쉽지만 두 가지를 알아 두세요.

  - 느려요(서명 한 번에 몇 밀리초). 패키지 몇 개 서명하는 데는 충분해요.
  - 실행 시간이 비밀 키에 따라 조금씩 달라요(상수 시간이 아니에요). 남이 내 컴퓨터에서
    서명하는 시간을 아주 정밀하게 잴 수 있다면 문제가 될 수 있는데, 내 컴퓨터에서 내가 서명하는
    이 용도에서는 괜찮아요. 서버에서 남의 요청을 받아 서명하는 데 쓰면 안 돼요.

`python3 tools/myos_ed25519.py`로 실행하면 RFC 8032의 시험 값으로 스스로 검사해요.
"""

import hashlib

p = 2 ** 255 - 19                                        # 좌표 계산을 하는 소수
L = 2 ** 252 + 27742317777372353535851937790883648493    # 기준점 G가 만드는 무리의 크기(서명의 s는 이보다 작아요)


def _inv(x):
    return pow(x, p - 2, p)


d = -121665 * _inv(121666) % p                           # 곡선 -x^2 + y^2 = 1 + d x^2 y^2 의 d
SQRT_M1 = pow(2, (p - 1) // 4, p)


def _add(P, Q):
    """점 두 개 더하기 (확장 좌표 X, Y, Z, T, x = X/Z, y = Y/Z, xy = T/Z)"""
    A = (P[1] - P[0]) * (Q[1] - Q[0]) % p
    B = (P[1] + P[0]) * (Q[1] + Q[0]) % p
    C = 2 * P[3] * Q[3] * d % p
    D = 2 * P[2] * Q[2] % p
    E, F, G, H = B - A, D - C, D + C, B + A
    return (E * F % p, G * H % p, F * G % p, E * H % p)


def _mul(s, P):
    """점 P를 s번 더하기 (두 배 하고 더하기)"""
    Q = (0, 1, 1, 0)  # 0에 해당하는 점
    while s > 0:
        if s & 1:
            Q = _add(Q, P)
        P = _add(P, P)
        s >>= 1
    return Q


def _equal(P, Q):
    return (P[0] * Q[2] - Q[0] * P[2]) % p == 0 and (P[1] * Q[2] - Q[1] * P[2]) % p == 0


def _recover_x(y, sign):
    if y >= p:
        return None
    x2 = (y * y - 1) * _inv(d * y * y + 1)
    if x2 == 0:
        return None if sign else 0
    x = pow(x2, (p + 3) // 8, p)
    if (x * x - x2) % p != 0:
        x = x * SQRT_M1 % p
    if (x * x - x2) % p != 0:
        return None
    if (x & 1) != sign:
        x = p - x
    return x


_gy = 4 * _inv(5) % p
_gx = _recover_x(_gy, 0)
G = (_gx, _gy, 1, _gx * _gy % p)                         # 기준점


def _compress(P):
    zi = _inv(P[2])
    x, y = P[0] * zi % p, P[1] * zi % p
    return int.to_bytes(y | ((x & 1) << 255), 32, "little")


def _decompress(s):
    if len(s) != 32:
        return None
    y = int.from_bytes(s, "little")
    sign = y >> 255
    y &= (1 << 255) - 1
    x = _recover_x(y, sign)
    if x is None:
        return None
    return (x, y, 1, x * y % p)


def _hash_int(data):
    return int.from_bytes(hashlib.sha512(data).digest(), "little")


def _expand(seed):
    h = hashlib.sha512(seed).digest()
    a = int.from_bytes(h[:32], "little")
    a &= (1 << 254) - 8
    a |= 1 << 254
    return a, h[32:]


def public_key(seed):
    """비밀 키(무작위 32바이트) -> 공개 키 32바이트"""
    if len(seed) != 32:
        raise ValueError("an Ed25519 secret key is 32 bytes")
    a, _ = _expand(seed)
    return _compress(_mul(a, G))


def sign(seed, message):
    """서명 64바이트 = R(32) | s(32). 같은 키, 같은 메시지면 언제나 같은 서명이 나와요."""
    a, prefix = _expand(seed)
    A = _compress(_mul(a, G))
    r = _hash_int(prefix + message) % L
    R = _compress(_mul(r, G))
    h = _hash_int(R + A + message) % L
    s = (r + h * a) % L
    return R + int.to_bytes(s, 32, "little")


def verify(public, message, signature):
    """서명이 맞으면 True. (pkgtool의 verify, inspect에서 써요. OS는 자기 코드로 따로 확인해요.)"""
    if len(public) != 32 or len(signature) != 64:
        return False
    A = _decompress(public)
    R = _decompress(signature[:32])
    if A is None or R is None:
        return False
    s = int.from_bytes(signature[32:], "little")
    if s >= L:
        return False
    h = _hash_int(signature[:32] + public + message) % L
    return _equal(_mul(s, G), _add(R, _mul(h, A)))


# RFC 8032 7.1절의 시험 값: (비밀 키, 공개 키, 메시지, 서명)
RFC8032_TESTS = [
    ("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
     "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "",
     "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"),
    ("4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
     "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c", "72",
     "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00"),
    ("c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7",
     "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025", "af82",
     "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a"),
]


def selftest():
    for seed, pub, msg, sig in RFC8032_TESTS:
        seed, pub, msg, sig = (bytes.fromhex(x) for x in (seed, pub, msg, sig))
        assert public_key(seed) == pub, "public key"
        assert sign(seed, msg) == sig, "signature"
        assert verify(pub, msg, sig), "verify"
        assert not verify(pub, msg + b"x", sig), "verify must fail for another message"
        bad = bytearray(sig)
        bad[5] ^= 1
        assert not verify(pub, msg, bytes(bad)), "verify must fail for a changed signature"
    return len(RFC8032_TESTS)


if __name__ == "__main__":
    print("Ed25519 self-test: %d RFC 8032 vectors ok" % selftest())
