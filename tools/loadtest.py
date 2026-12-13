#!/usr/bin/env python3
"""(14단계) 호스트에서 OS 안의 웹 서버에 동시에 요청을 많이 보내 봐요.

    python3 tools/loadtest.py [URL] [--clients 16] [--seconds 10]

기본 URL은 http://127.0.0.1:5581/ (OS 안의 web 서비스, cepoll serve 8080).
busybox httpd 서비스는 http://127.0.0.1:5582/ 예요.
끝나면 성공한 요청 수, 1초당 요청 수, 실패 수, 가장 느린 응답을 찍어요.
"""
import argparse
import threading
import time
import urllib.request


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("url", nargs="?", default="http://127.0.0.1:5581/")
    ap.add_argument("--clients", type=int, default=16)
    ap.add_argument("--seconds", type=float, default=10)
    ap.add_argument("--expect", default="", help="응답에 이 글자가 있어야 성공으로 쳐요")
    args = ap.parse_args()

    lock = threading.Lock()
    stats = {"ok": 0, "fail": 0, "slowest": 0.0, "errors": {}}
    deadline = time.time() + args.seconds

    def client():
        while time.time() < deadline:
            t0 = time.time()
            try:
                body = urllib.request.urlopen(args.url, timeout=10).read().decode("utf-8", "replace")
                ok = args.expect in body
                err = None if ok else "unexpected body"
            except Exception as e:  # 연결 실패, 시간 초과 ...
                ok, err = False, type(e).__name__
            dt = time.time() - t0
            with lock:
                if ok:
                    stats["ok"] += 1
                    stats["slowest"] = max(stats["slowest"], dt)
                else:
                    stats["fail"] += 1
                    stats["errors"][err] = stats["errors"].get(err, 0) + 1

    threads = [threading.Thread(target=client) for _ in range(args.clients)]
    start = time.time()
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    took = time.time() - start
    print("loadtest: %s, %d clients, %.1f s: %d ok (%.0f requests/s), %d failed, slowest %.2f s%s" % (
        args.url, args.clients, took, stats["ok"], stats["ok"] / took, stats["fail"], stats["slowest"],
        "" if not stats["errors"] else " " + repr(stats["errors"])))
    return 0 if stats["fail"] == 0 and stats["ok"] > 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
