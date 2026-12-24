"""48단계 시험: 확장 속성, sendfile·splice, fallocate, openat2, 파일 잠금, memfd 봉인.
run_tests.py가 run(m, check)를 불러요. m은 root로 로그인한 Machine, check(이름, 참거짓, 출력)."""
import base64
import hashlib
import re

SQLITE = b"""import os, sqlite3, subprocess, sys
d = sys.argv[1]
os.makedirs(d, exist_ok=True); os.chdir(d)
db = sqlite3.connect('t.db', timeout=0.2)
db.execute('create table if not exists t(x)'); db.commit()
db.execute('begin exclusive'); db.execute('insert into t values(1)')
other = "import sqlite3\\ndb=sqlite3.connect('t.db',timeout=0.3)\\ntry:\\n db.execute('insert into t values(2)'); db.commit(); print('wrote')\\nexcept Exception as e: print(e)"
print('locked48', subprocess.run([sys.executable, '-c', other], capture_output=True, text=True).stdout.strip())
db.commit()
loop = "import sqlite3\\ndb=sqlite3.connect('t.db',timeout=30)\\nfor i in range(10):\\n db.execute('insert into t values(3)'); db.commit()"
ps = [subprocess.Popen([sys.executable, '-c', loop]) for _ in range(3)]
print('writers48', [p.wait() for p in ps], db.execute('select count(*) from t').fetchone()[0])
db.close(); os.remove('t.db')
import shutil
open('big', 'wb').write(bytes(range(256)) * 1000)
shutil.copyfile('big', 'big2')
print('copy48', open('big', 'rb').read() == open('big2', 'rb').read())
os.remove('big'); os.remove('big2')
"""


def put(m, path, data):
    b64 = base64.b64encode(data).decode()
    for _ in range(3):
        m.run("rm -f %s.b64" % path)
        for i in range(0, len(b64), 256):
            m.run("echo %s >> %s.b64" % (b64[i:i + 256], path))
        out = m.run("base64 -d %s.b64 > %s; rm -f %s.b64; sha256sum %s" % (path, path, path, path)) or ""
        if hashlib.sha256(data).hexdigest() in out:
            return True
    return False


def all_ok(out, name, runs):
    """프로그램이 runs번 돌았고 실패가 하나도 없나요?"""
    return len(re.findall(r"^%s: \d+ ok, 0 fail$" % name, out, re.M)) == runs and "FAIL" not in out


def run(m, check):
    m.run("mkdir -p /disk/t48 && chmod 777 /disk/t48")
    disk = "/disk/t48" if "t48" in (m.run("ls -d /disk/t48") or "") else "/tmp"
    out = m.run("(cxattr /tmp; cxattr %s) | grep -v '^ok'" % disk, 90) or ""
    check("xattr: set/get/list/remove, flags, sizes, rename, hard link, unlink, permissions and limits (cxattr as root, RAM disk and /disk)",
          all_ok(out, "cxattr", 2), out)
    out = m.run("su user -c 'cxattr /tmp; cxattr %s' | grep -v '^ok'" % disk, 90) or ""
    check("xattr: the same as an ordinary user (trusted.* hidden, security.* read only)", all_ok(out, "cxattr", 2), out)
    out = m.run("(cfsmisc /tmp; cfsmisc %s) | grep -v '^ok'" % disk, 120) or ""
    check("files: sendfile, splice, tee, vmsplice, fallocate, mincore, openat2, fchmodat2, RENAME_EXCHANGE, flock, fcntl and OFD locks, "
          "memfd seals (cfsmisc as root, RAM disk and /disk)", all_ok(out, "cfsmisc", 2), out)
    out = m.run("su user -c 'cfsmisc /tmp; cfsmisc %s' | grep -v '^ok'" % disk, 120) or ""
    check("files: the same as an ordinary user (lock limit, no reading through O_PATH or O_WRONLY)", all_ok(out, "cfsmisc", 2), out)

    out = m.run("d=$(awk '$2 == \"/disk\" {print $1}' /proc/mounts); touch /disk/keep48; busybox setfattr -n user.k -v kept /disk/keep48; sync; umount /disk; echo u=$?;"
                " mount $d /disk; echo m=$?; cxattr get /disk/keep48 user.k; cxattr list /disk/keep48;"
                " cxattr rm /disk/keep48 user.k; cxattr get /disk/keep48 user.k; rm /disk/keep48;"
                " grep -c '\"ev\":\"xattr\",\"path\":\"/disk/keep48\"' /proc/audit") or ""
    if "u=0" in out:
        check("xattr: an attribute set with setfattr is still on the disk after umount and mount; changes are in the audit log",
              "get kept" in out and "list user.k" in out and "No data available" in out and out.strip().endswith("\n2"), out)
    else:  # 루트가 디스크이거나 누가 /disk를 쓰고 있으면 내릴 수 없어요.
        check("xattr: an attribute set with setfattr reads back (disk busy, not remounted)", "get kept" in out, out)

    m.run("mkdir -p /tmp/in48 /tmp/out48; echo a > /tmp/in48/f; echo b > /tmp/out48/f; echo top > /root/s48; chmod 644 /root/s48;"
          " cxattr set /tmp/in48/f user.a 1; cxattr set /tmp/out48/f user.a 2; cxattr set /root/s48 user.a 3")
    out = m.run("sandbox -n x48 -r /etc -r /tmp/out48 -x /bin -x /usr/bin -x /lib -w /tmp/in48 -- /bin/sh -c 'cxattr set /tmp/in48/f user.b 1;"
                " cxattr get /tmp/out48/f user.a; cxattr set /tmp/out48/f user.b 1; cxattr rm /tmp/out48/f user.a; cxattr get /root/s48 user.a;"
                " cfsmisc /tmp/in48 | grep -v ^ok'; cxattr list /tmp/out48/f; rm -r /tmp/in48 /tmp/out48 /root/s48", 60) or ""
    check("policy: extended attributes follow the read and write rules, and the file tests pass inside a policy",
          "set \n" in out and "get 2" in out and "set /tmp/out48/f: Permission denied" in out and "rm /tmp/out48/f: Permission denied" in out
          and "get /root/s48: Permission denied" in out and "list user.a" in out and all_ok(out, "cfsmisc", 1), out)

    out = m.run("cd /tmp; flock lk48 sh -c 'sleep 1; echo first48' & sleep 0.4; flock -n /tmp/lk48 echo no; echo n=$?;"
                " flock /tmp/lk48 echo second48; wait; rm -f /tmp/lk48; fallocate -l 50000 /tmp/fa48; stat -c %s /tmp/fa48; rm /tmp/fa48; cd /") or ""
    check("busybox flock waits for the other holder (-n gives up at once), fallocate -l makes a 50000 byte file",
          "n=1" in out and "no\n" not in out and 0 <= out.find("first48") < out.find("second48") and "50000" in out, out)
    if put(m, "/tmp/sq48.py", SQLITE):
        out = m.run("python3 /tmp/sq48.py /tmp/sq48; python3 /tmp/sq48.py %s/sq; rm -rf /tmp/sq48 /tmp/sq48.py" % disk, 120) or ""
        check("sqlite: a second process sees \"database is locked\", three writers at once lose nothing; shutil.copyfile (sendfile) copies exactly",
              out.count("locked48 database is locked") == 2 and len(re.findall(r"writers48 \[0, 0, 0\] 31$", out, re.M)) == 2
              and out.count("copy48 True") == 2, out)
    out = m.run("rm -rf /tmp/g48; git init -q /tmp/g48; cd /tmp/g48; git config user.email a@example.com; git config user.name n; echo hi > f;"
                " git add f; git commit -qm one48; git log --oneline | cat; cd /; rm -rf /tmp/g48", 60) or ""
    check("git add and commit still work with real file locks", "one48" in out, out)
    m.run("rm -rf /disk/t48")
