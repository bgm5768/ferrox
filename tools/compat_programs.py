#!/usr/bin/env python3
"""(46단계) 배포판 프로그램 50개를 고치지 않고 Ferrox에서 돌려, 진짜 리눅스에서 돌린 결과와 견줘요.

  python3 tools/compat_programs.py host     이 컴퓨터(우분투 24.04, glibc)에서 돌려 기대값을 만들고 쓰는 파일을 모아요
  python3 tools/compat_programs.py run      모은 것을 디스크 이미지에 넣고 Ferrox를 켜서 돌려 견줘요
  python3 tools/compat_programs.py run 이름 ...   고른 것만

프로그램마다 명령 하나를 돌려요. **표준 출력과 종료 값이 리눅스와 한 글자도 다르지 않아야** 통과예요.
프로그램은 저장소에 넣지 않아요. 이 컴퓨터에 깔린 우분투 패키지의 파일을 그대로 베껴 써요(strace로 어떤 파일을 여는지 봐요).
고른 규칙은 돌려 보기 전에 정했어요. 개발·에이전트 작업에 흔히 쓰는 명령줄 프로그램, 패키지마다 하나,
화면이나 systemd 없이 결과를 견줄 수 있는 것.
"""
import json
import os
import re
import shutil
import stat
import struct
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WORK = os.path.join(ROOT, "target", "compat")
BOX = "/tmp/c46"
ENV = "PATH=/usr/bin:/bin HOME=%s/home LC_ALL=C.UTF-8 TERM=xterm TZ=UTC USER=root" % BOX

SETUP = r"""
rm -rf /tmp/c46; mkdir -p /tmp/c46/home /tmp/c46/w/d/e; cd /tmp/c46/w
printf 'apple 3\nbanana 12\ncherry 7\nbanana 5\ndate 40\n' > a.txt
printf 'apple 3\nblueberry 12\ncherry 8\nbanana 5\n' > b.txt
i=0; while [ $i -lt 2000 ]; do echo "line $i the quick brown fox $((i * 7919 % 1009))"; i=$((i + 1)); done > big.txt
echo '{"name":"ferrox","list":[3,1,2],"nested":{"ok":true}}' > data.json
echo '<r><i n="1">one</i><i n="2">two</i></r>' > data.xml
echo one > d/1.txt; echo two > d/e/2.txt; ln -s 1.txt d/link
cat > hello.c <<'X'
#include <stdio.h>
#include <pthread.h>
#include <string.h>
int add(int a, int b) { return a + b; }
static void *t(void *p) { *(int *)p = add(40, 2); return p; }
int main(int c, char **v) { int x = 0; pthread_t h; pthread_create(&h, 0, t, &x); pthread_join(h, 0); printf("hello %d %s\n", x, c > 1 ? v[1] : "-"); return 0; }
X
cat > hello.cpp <<'X'
#include <algorithm>
#include <iostream>
#include <map>
#include <stdexcept>
#include <string>
#include <vector>
int main() { std::map<std::string, int> m{{"b", 2}, {"a", 1}}; std::vector<int> v{3, 1, 2}; std::sort(v.begin(), v.end());
  for (auto &k : m) std::cout << k.first << k.second << ' '; for (int i : v) std::cout << i; std::cout << std::endl;
  try { throw std::runtime_error("caught"); } catch (std::exception &e) { std::cout << e.what() << std::endl; } }
X
"""

# (이름, 패키지, 명령)
# (46단계) 처음 정한 명령에서 고친 셋: find와 coreutils는 폴더의 크기를 견주지 않아요(파일시스템마다 달라요).
# util-linux에서 hexdump와 cal을 뺐어요(우분투에서는 다른 패키지라 기대값을 만드는 컴퓨터에 없었어요).
PROGRAMS = [
    ("bash", "bash", r"""/usr/bin/bash -c 'declare -A m=([a]=1 [b]=2); for k in a b; do echo $k=${m[$k]}; done; echo {1..5} | tr " " "\n" | while read -r x; do echo "<$x>"; done; printf "%05.2f\n" 3.14159; wc -l < <(seq 10); x=$(cat <<<here); echo ${x^^}; trap "echo bye" EXIT; (exit 3); echo $?; sleep 0.1 & wait $!; echo done $?'"""),
    ("dash", "dash", r"""/usr/bin/dash -c 'n=0; for f in d/*; do n=$((n+1)); echo "$f"; done; echo $n; cat <<X | sed s/a/b/
aaa
X
f() { return 7; }; f; echo $?; kill -0 $$ && echo alive; ulimit -c >/dev/null; umask 022; umask'"""),
    ("perl", "perl-base", r"""perl -e 'open(F,"a.txt"); while(<F>){ if(/^(\w+) (\d+)$/){ $s{$1}+=$2 } } printf("%s %d\n",$_,$s{$_}) for sort keys %s; $p=fork(); if(!$p){ exit 5 } waitpid($p,0); print $?>>8,"\n"; print `echo from-shell`; print join(",",map{$_*2}grep{$_%2}1..9),"\n"; $_="x1y22"; s/(\d+)/<$1>/g; print "$_\n"'"""),
    ("python3", "python3.13", r"""python3.13 -c 'import json,subprocess,threading,tempfile,os,socket,hashlib,re,select
print(json.load(open("data.json"))["list"]); print(subprocess.run(["sh","-c","echo sub; exit 4"],capture_output=True))
r=[]; ts=[threading.Thread(target=lambda i=i:r.append(i*i)) for i in range(8)]; [t.start() for t in ts]; [t.join() for t in ts]; print(sorted(r))
a,b=socket.socketpair(); a.send(b"hey"); print(select.select([b],[],[],1)[0]==[b], b.recv(9)); print(hashlib.sha256(open("big.txt","rb").read()).hexdigest())
from concurrent.futures import ProcessPoolExecutor
import math
print(list(ProcessPoolExecutor(2).map(math.factorial, range(6))))'"""),
    ("gcc", "gcc-13", r"""gcc -O2 -g -o h hello.c && ./h world && gcc -O1 -S -o - hello.c | grep -c call"""),
    ("g++", "g++-13", r"""g++ -std=c++17 -O1 -o h hello.cpp && ./h"""),
    ("binutils", "binutils", r"""printf '.globl _start\n_start: mov $1,%%edi\n mov $m,%%rsi\n mov $3,%%edx\n mov $1,%%eax\n syscall\n mov $60,%%eax\n xor %%edi,%%edi\n syscall\nm: .ascii "asm"\n' > s.s; as -o s.o s.s && ld -o s s.o && ./s && echo && objdump -d s | tail -9 && readelf -h s | grep Entry && nm s | sort | head -3 && ar rc l.a s.o && ar t l.a"""),
    ("make", "make", r"""printf 'all: x y z\n\t@cat x y z\n%%: \n\t@echo made $@ > $@\n.PHONY: all\n' > Makefile; make -j4 -s && make -n -B | sort"""),
    ("jq", "jq", r"""jq -c '.list|=sort | .nested.ok as $k | {name,list,k:$k,n:(.list|add)}' data.json"""),
    ("ripgrep", "ripgrep", r"""rg --sort path -n 'one|two' . ; rg -c 'fox 1\d\d$' big.txt; rg --files d | sort"""),
    ("tar", "tar", r"""tar --sort=name --mtime=@0 --owner=0 --group=0 -czf d.tgz d && tar tvzf d.tgz && mkdir x && tar xzf d.tgz -C x && cat x/d/link x/d/e/2.txt"""),
    ("gzip", "gzip", r"""gzip -9 -k -n big.txt && sha256sum big.txt.gz && gzip -l big.txt.gz && gzip -dc big.txt.gz | cmp - big.txt && echo same"""),
    ("bzip2", "bzip2", r"""bzip2 -k big.txt && sha256sum big.txt.bz2 && bzip2 -dc big.txt.bz2 | cmp - big.txt && echo same"""),
    ("xz", "xz-utils", r"""xz -T2 -6 -k big.txt && xz -dc big.txt.xz | cmp - big.txt && echo same && xz -l big.txt.xz | tail -1 | awk '{print $1, $2}'"""),
    ("openssl", "openssl", r"""openssl dgst -sha3-256 big.txt; openssl enc -aes-256-cbc -pbkdf2 -k pw -S 0011223344556677 -in a.txt | openssl dgst -sha256; openssl genpkey -algorithm ed25519 -out k.pem && openssl pkey -in k.pem -pubout -out p.pem && openssl pkeyutl -sign -rawin -inkey k.pem -in a.txt -out s && openssl pkeyutl -verify -rawin -pubin -inkey p.pem -sigfile s -in a.txt"""),
    ("gpg", "gpg", r"""export GNUPGHOME=/tmp/c46/g; mkdir -m 700 $GNUPGHOME; gpg --batch -q --passphrase pw --pinentry-mode loopback -c -o a.gpg a.txt && gpg --batch -q --passphrase pw --pinentry-mode loopback -d a.gpg; gpgconf --kill gpg-agent; ls a.gpg"""),
    ("mawk", "mawk", r"""mawk '{s[$1]+=$2} END{for(k in s) print k, s[k] | "sort"; close("sort"); printf "%.3f %s\n", atan2(0,-1), toupper(substr("ferrox",2,3))}' a.txt"""),
    ("sed", "sed", r"""sed -E -n 's/^(b\w+) ([0-9]+)/\2-\1/p; $=' a.txt; cp a.txt c; sed -i.bak '2,3d;s/e$/E/' c; cat c; ls c*"""),
    ("grep", "grep", r"""grep -rn --include='*.txt' -E 'one|two' d | sort; grep -cP '(?<=fox )1\d\d$' big.txt; grep -o 'quick' big.txt | wc -l; echo no | grep -q yes; echo $?"""),
    ("find", "findutils", r"""find d -type d -printf '%P %y %m\n' | sort; find d ! -type d -printf '%P %y %m %s\n' | sort; find . -name '*.txt' -size +10k -exec basename {} \; ; find d -type f -print0 | xargs -0 -P 3 -n 1 cat | sort"""),
    ("diff", "diffutils", r"""diff -u --label a --label b a.txt b.txt; echo $?; diff -y -W 40 a.txt b.txt; cmp a.txt b.txt; diff -rq d d && echo same"""),
    ("patch", "patch", r"""diff -u a.txt b.txt > p; cp a.txt c; patch c p && cmp c b.txt && echo patched; patch -R c p; cmp c a.txt && echo back"""),
    ("file", "file", r"""gzip -kn a.txt; file a.txt data.json data.xml hello.c /usr/bin/file d d/link | sed 's/BuildID.*//' ; file -b --mime-type a.txt.gz"""),
    ("vim", "vim", r"""vim -u NONE -es -c '%s/banana/kiwi/g' -c 'g/date/d' -c 'normal Goend' -c 'wq! out' a.txt; cat out; vim --version | head -1"""),
    ("tmux", "tmux", r"""export TMUX_TMPDIR=/tmp/c46; tmux -L t -f /dev/null new-session -d -x 60 -y 10 'echo in-tmux; sleep 30'; sleep 2; tmux -L t capture-pane -p | head -1; tmux -L t list-windows -F '#{window_width}x#{window_height}'; tmux -L t kill-server; echo $?"""),
    ("java", "openjdk-21", r"""printf 'import java.util.*; import java.util.stream.*; class H { public static void main(String[] a) throws Exception { var t = new Thread(() -> System.out.println("thread")); t.start(); t.join(); System.out.println(IntStream.range(0, 10).boxed().map(i -> i * i).collect(Collectors.toList())); System.out.println(new String(new ProcessBuilder("echo", "child").start().getInputStream().readAllBytes()).trim()); } }' > H.java; java -Xshare:auto H.java"""),
    ("php", "php8.3-cli", r"""php -r 'echo json_encode(array_map(fn($x)=>$x**2,[1,2,3])),"\n"; echo md5_file("big.txt"),"\n"; preg_match("/b(\w+)/",file_get_contents("a.txt"),$m); print_r($m); echo shell_exec("echo sh"); usleep(1000); echo PHP_OS,"\n";'"""),
    ("redis", "redis-tools", r"""redis-server --port 6390 --unixsocket /tmp/c46/r.sock --save '' --daemonize yes --logfile /tmp/c46/r.log --dir /tmp/c46 > /dev/null; for i in 1 2 3 4 5 6 7 8 9 10; do redis-cli -s /tmp/c46/r.sock ping 2>/dev/null | grep -q PONG && break; sleep 1; done; redis-cli -p 6390 set k v; redis-cli -p 6390 incrby n 41; seq 100 | sed 's/^/rpush l /' | redis-cli -p 6390 > /dev/null; redis-cli -p 6390 llen l; redis-cli -p 6390 bgsave; sleep 3; redis-cli -p 6390 shutdown nosave; ls /tmp/c46/dump.rdb"""),
    ("cmake", "cmake", r"""printf 'cmake_minimum_required(VERSION 3.20)\nproject(h C)\nfind_package(Threads)\nadd_executable(h hello.c)\ntarget_link_libraries(h Threads::Threads)\n' > CMakeLists.txt; cmake -S . -B b > log 2>&1; tail -1 log; cmake --build b > log 2>&1; tail -1 log; b/h cm"""),
    ("ninja", "ninja-build", r"""printf 'rule c\n command = cat $in > $out\nbuild m: c a.txt b.txt\nbuild n: c m big.txt\n' > build.ninja; ninja; sha256sum n; ninja; ninja -t targets all"""),
    ("bison", "bison", r"""printf '%%token NUM\n%%%%\ne: e NUM | NUM;\n%%%%\n' > g.y; bison -o g.c g.y && wc -l < g.c && bison --version | head -1"""),
    ("autoconf", "autoconf", r"""printf 'AC_INIT([x],[1.2])\nAC_CONFIG_FILES([o])\nAC_OUTPUT\n' > configure.ac; echo 'v=@PACKAGE_VERSION@' > o.in; autoconf && ./configure > /dev/null && cat o"""),
    ("gdb", "gdb", r"""gcc -g -O0 -o h hello.c && gdb -nx -batch -ex 'set debuginfod enabled off' -ex 'break add' -ex 'run gdbarg' -ex 'info args' -ex 'print a+b' -ex 'finish' -ex 'continue' ./h 2>/dev/null | grep -E '^(a =|b =|\$|Value|hello|\[Inferior)' | sed 's/process [0-9]*/process N/'"""),
    ("strace", "strace", r"""strace -f -o t -e trace=execve,exit_group sh -c '/usr/bin/true; exit 3'; echo $?; grep -c execve t; sed 's/^[0-9]* *//' t | grep exited"""),
    ("procps", "procps", r"""sleep 77 & pgrep -x -P $$ sleep | wc -l; ps -o comm=,ppid= -p $! | awk -v p=$$ '{print $1, $2 == p}'; pkill -P $$ -x sleep; wait $!; echo $?; free | awk '/^Mem/ {print ($2 > 0)}'; ps -e -o pid= | head -1 | tr -d ' '"""),
    ("lsof", "lsof", r"""sleep 9 < a.txt & lsof -w -a -p $! -d 0,cwd -Fn | grep ^n; kill $!"""),
    ("zip", "zip", r"""zip -X -q -r d.zip d big.txt && zip -T d.zip && zip -sf d.zip | tail -1"""),
    ("unzip", "unzip", r"""python3.13 -m zipfile -c d.zip d big.txt; unzip -Z1 d.zip | sort; unzip -q d.zip -d x && cmp x/big.txt big.txt && echo same; unzip -t d.zip | tail -1"""),
    ("iconv", "libc-bin", r"""printf 'h\303\251llo \355\225\234\n' > u; iconv -f UTF-8 -t UTF-16LE u | od -An -tx1; iconv -f UTF-8 -t EUC-KR//TRANSLIT u | iconv -f EUC-KR -t UTF-8; getconf PAGESIZE; getent services ssh | tr -s ' '"""),
    ("coreutils", "coreutils", r"""sort -k2,2n -k1,1 a.txt; join <(sort a.txt) <(sort b.txt) 2>/dev/null | head -2; split -n 4 big.txt s.; ls s.*; cat s.* | sha256sum; stat -c '%s %a %h %F' a.txt; stat -c '%a %h %F' d; timeout 0.3 sleep 5; echo $?; truncate -s 1M sp; du --apparent-size -k sp | cut -f1; date -u -d @0 +%F; seq -s, 3 | tee x1 x2; nproc --all | grep -c .; dd if=big.txt bs=7 count=3 status=none; echo; mktemp -d -p . q.XXXX | cut -c1-4; shuf -i 1-9 --random-source=big.txt | tr '\n' ' '"""),
    ("util-linux", "util-linux", r"""flock lk sh -c 'flock -n lk true; echo $?'; getopt -o ab: --long cc -- -a -b x --cc y; setsid -w sh -c 'echo sid'; script -qec 'tty | cut -c1-8; echo in-pty' /dev/null | tr -d '\r'; rev a.txt | head -1; mountpoint -q /proc && echo proc"""),
    ("ffmpeg", "ffmpeg", r"""ffmpeg -v error -f lavfi -i testsrc=size=64x48:rate=5:duration=1 -f md5 - ; ffmpeg -v error -f lavfi -i sine=duration=0.2 -c:a pcm_s16le -y s.wav && ffprobe -v error -show_entries stream=codec_name,sample_rate -of csv=p=0 s.wav"""),
    ("imagemagick", "imagemagick", r"""convert -size 40x30 gradient:red-blue -rotate 90 g.png && identify -format '%wx%h %m %#\n' g.png; convert g.png -resize 50% g.gif && identify -format '%wx%h %m\n' g.gif"""),
    ("clang", "clang-18", r"""clang -O2 -o h hello.c && ./h clang && clang -fsyntax-only -Wall hello.c && echo clean"""),
    ("valgrind", "valgrind", r"""printf '#include <stdlib.h>\nint main(void){char *p=malloc(10); p[1]=2; return p[1]-2;}' > l.c; gcc -g -o l l.c; valgrind -q --leak-check=full --error-exitcode=9 ./l > o 2>&1; echo $?; grep -c 'definitely lost' o"""),
    ("qemu-img", "qemu-utils", r"""qemu-img create -q -f qcow2 q 10M && qemu-img convert -O raw q r && stat -c %s r && qemu-img info q | grep -E 'format|virtual' && qemu-img check q | head -1"""),
    ("xmllint", "libxml2-utils", r"""xmllint --xpath 'string(//i[@n="2"])' data.xml; echo; xmllint --format data.xml; echo '<a>' | xmllint --noout - 2> e; echo $?"""),
    ("git", "git", r"""export GIT_AUTHOR_DATE='2026-01-01T00:00:00Z' GIT_COMMITTER_DATE='2026-01-01T00:00:00Z'; git init -q -b main r && cd r && git config user.name t && git config user.email t@t && cp ../a.txt . && git add . && git commit -qm one && cp ../b.txt a.txt && git commit -qam two && git log --format='%H %s' && git diff --stat HEAD~1 && git gc -q && git fsck && git clone -q . ../r2 && git -C ../r2 rev-parse HEAD && git stash list | wc -l"""),
    ("curl", "curl", r"""python3.13 -m http.server 8461 --bind 127.0.0.1 > /dev/null 2>&1 & p=$!; for i in 1 2 3 4 5 6 7 8 9 10 11 12; do curl -s -o /dev/null http://127.0.0.1:8461/ && break; sleep 1; done; curl -s http://127.0.0.1:8461/a.txt; curl -s -o /dev/null -w '%{http_code} %{size_download}\n' http://127.0.0.1:8461/big.txt http://127.0.0.1:8461/none; kill $p; curl -s file:///tmp/c46/w/data.json; curl -s http://127.0.0.1:1/; echo $?"""),
    ("dpkg", "dpkg", r"""mkdir -p k/DEBIAN k/opt; echo x > k/opt/f; printf 'Package: k\nVersion: 1.0\nArchitecture: all\nMaintainer: t <t@t>\nDescription: t\n' > k/DEBIAN/control; dpkg-deb --root-owner-group -Zgzip -b k k.deb && dpkg-deb -f k.deb Package Version && dpkg-deb --fsys-tarfile k.deb | tar t; dpkg --compare-versions 1.2~rc1 lt 1.2 && echo older"""),
]
assert len(PROGRAMS) == 50 and len({p[1] for p in PROGRAMS}) == 50, len(PROGRAMS)

RUNNER = r"""#!/bin/sh
# 쓰는 법: one.sh 번호 -> /tmp/o46/번호.{out,err,rc}
mkdir -p /tmp/o46; sh /c46/setup.sh; cd /tmp/c46/w
env -i %s /usr/bin/bash /c46/cmd/$1.sh > /tmp/o46/$1.out 2> /tmp/o46/$1.err < /dev/null; echo $? > /tmp/o46/$1.rc
""" % ENV


def host_files(trace):
    """strace 기록에서 성공적으로 연(또는 본) 절대 경로들"""
    found = set()
    for line in open(trace, errors="replace"):
        if re.search(r"= -1 E", line):
            continue
        for fd, path in re.findall(r"(?:<([^<>]*)>, )?\"((?:[^\"\\]|\\.)*)\"", line)[:3]:
            if not path.startswith("/"):
                if not fd.startswith("/"):
                    continue
                path = os.path.join(fd, path)
            found.add(os.path.normpath(path))
    return found


def host(names):
    shutil.rmtree(WORK, ignore_errors=True)
    os.makedirs(WORK + "/c46/cmd")
    os.makedirs(WORK + "/want")
    open(WORK + "/c46/setup.sh", "w").write(SETUP)
    open(WORK + "/c46/one.sh", "w").write(RUNNER)
    files, versions = set(), {}
    env = dict(kv.split("=", 1) for kv in ENV.split())
    for i, (name, package, cmd) in enumerate(PROGRAMS):
        open(WORK + "/c46/cmd/%d.sh" % i, "w").write(cmd + "\n")
        if names and name not in names:
            continue
        real = subprocess.run("dpkg-query -W -f '${Version}' %s 2>/dev/null || dpkg-query -W -f '${Package} ${Version}\n' '%s*' 2>/dev/null | head -1" % (package, package),
                              shell=True, capture_output=True, text=True).stdout.strip()
        versions[name] = real
        got = []
        for turn in range(2):  # 두 번 돌려 결과가 늘 같은지 봐요. 두 번째에는 여는 파일을 적어요.
            subprocess.run(["sh", WORK + "/c46/setup.sh"], check=True)
            run = ["/usr/bin/bash", WORK + "/c46/cmd/%d.sh" % i]
            if turn:
                run = ["/usr/bin/strace", "-f", "-y", "-qq", "-s", "4096", "-o", WORK + "/trace", "-e", "trace=%file"] + run
            p = subprocess.run(run, cwd=BOX + "/w", env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=300)
            got.append((p.stdout, p.returncode))
            if not turn:
                open(WORK + "/want/%d.err" % i, "wb").write(p.stderr)
        traced = got[1] == got[0]
        # strace 안에서는 안 도는 것(gdb, strace)이 있어요: 결과는 첫 번째 것을 쓰고, 파일은 모인 만큼 써요.
        open(WORK + "/want/%d.out" % i, "wb").write(got[0][0])
        open(WORK + "/want/%d.rc" % i, "w").write("%d\n" % got[0][1])
        new = host_files(WORK + "/trace") | set(EXTRA_FILES.get(name, ()))
        files |= new
        print("%-12s rc=%d %5d bytes, %4d files%s" % (name, got[0][1], len(got[0][0]), len(new), "" if traced else "  (strace 아래에서는 다름)"), flush=True)
    json.dump({"files": sorted(files), "versions": versions}, open(WORK + "/host.json", "w"), indent=0)


SKIP = ("/proc", "/sys", "/dev", "/run", "/tmp", "/home", "/root", "/var/run", "/etc/passwd", "/etc/group", "/etc/shadow",
        "/etc/hostname", "/etc/hosts", "/etc/resolv.conf", "/etc/localtime", "/etc/mtab")
# 어떤 프로그램이든 쓰는데 목록에 안 잡히는 것(두 번째 실행이 달라진 gdb·strace·valgrind의 도우미)
EXTRA_FILES = {"strace": ["/usr/bin/true"]}
EXTRA_DIRS = ["/usr/share/gdb", "/usr/libexec/valgrind"]


def pack():
    """시험판 initrd + 모은 우분투 파일 + 시험 명령을 MYOSINI2 묶음 하나로"""
    env = dict(os.environ, MYOS_TEST_IMAGE="1")
    subprocess.run(["cargo", "build", "-q"], cwd=ROOT, env=env, check=True)
    base = max((os.path.join(r, f) for r, _, fs in os.walk(os.path.join(ROOT, "target", "debug", "build")) for f in fs if f == "initrd-test.img"),
               key=os.path.getmtime)
    data = open(base, "rb").read()
    entries, at = {}, 12
    for _ in range(struct.unpack("<I", data[8:12])[0]):
        n = struct.unpack_from("<H", data, at)[0]
        path = data[at + 2:at + 2 + n].decode()
        mode, uid, gid, size = struct.unpack_from("<4I", data, at + 2 + n)
        at += 18 + n
        entries[path] = (mode, uid, gid, data[at:at + size])
        at += size
    ours = set(entries)

    def add(path):
        """path와 거기까지 가는 길의 심볼릭 링크를 모두 넣어요. /bin·/lib·/lib64 링크는 Ferrox의 폴더와 섞이지 않게 풀어요."""
        seen = 0
        while seen < 20:
            seen += 1
            parts, cur = path.strip("/").split("/"), ""
            for k, part in enumerate(parts):
                cur += "/" + part
                if cur in ("/bin", "/lib", "/lib64", "/sbin"):
                    path = "/usr" + path
                    break
                try:
                    st = os.lstat(cur)
                except OSError:
                    return
                if stat.S_ISLNK(st.st_mode):
                    to = os.readlink(cur)
                    entries[cur] = (0o120777, 0, 0, to.encode())
                    path = os.path.normpath(os.path.join(os.path.dirname(cur), to, *parts[k + 1:]))
                    break
                if k == len(parts) - 1:
                    if stat.S_ISREG(st.st_mode) and not (cur in ours and cur.startswith("/etc/")):
                        entries[cur] = (st.st_mode, st.st_uid, st.st_gid, open(cur, "rb").read())
                    elif stat.S_ISDIR(st.st_mode) and cur not in entries:
                        entries[cur] = (st.st_mode, st.st_uid, st.st_gid, b"")
                    return
            else:
                return

    listed = json.load(open(WORK + "/host.json"))["files"]
    for d in EXTRA_DIRS:
        listed += [os.path.join(r, f) for r, _, fs in os.walk(d) for f in fs]
    for path in listed:
        if not path.startswith(SKIP):
            add(path)
    entries["/lib64/ld-linux-x86-64.so.2"] = (0o120777, 0, 0, b"/usr/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2")
    entries["/lib/x86_64-linux-gnu"] = (0o120777, 0, 0, b"/usr/lib/x86_64-linux-gnu")
    for r, _, fs in os.walk(WORK + "/c46"):
        for f in fs:
            full = os.path.join(r, f)
            entries[full[len(WORK):]] = (0o100755, 0, 0, open(full, "rb").read())
    for i in range(len(PROGRAMS)):
        for kind in ("out", "rc"):
            p = WORK + "/want/%d.%s" % (i, kind)
            if os.path.exists(p):
                entries["/c46/want/%d.%s" % (i, kind)] = (0o100644, 0, 0, open(p, "rb").read())
    out = bytearray(b"MYOSINI2" + struct.pack("<I", len(entries)))
    for path, (mode, uid, gid, body) in entries.items():
        p = path.encode()
        out += struct.pack("<H", len(p)) + p + struct.pack("<4I", mode, uid, gid, len(body)) + body
    open(WORK + "/root.pack", "wb").write(out)
    print("묶음: 항목 %d개(우분투에서 %d개), %.0f MB" % (len(entries), len(entries) - len(ours), len(out) / 1e6), flush=True)
    return len(out)


def run(names):
    import run_tests as rt
    size = pack()
    img = WORK + "/root.img"
    if os.path.exists(img):
        os.remove(img)
    mib = max(1024, size // (1 << 20) * 5 // 4 + 512)

    def start():
        m = rt.SerialMachine(["-smp", os.environ.get("MYOS_SMP", "4")],
                             {"MYOS_ROOT": img, "MYOS_ROOT_FROM": WORK + "/root.pack", "MYOS_ROOT_SIZE": str(mib), "MYOS_MEM": "3G", "MYOS_DISK": ""})
        if not m.boot(300):
            print(m.output()[-4000:])
            m.quit()
            sys.exit(1)
        return m

    m, logs, results = start(), [], {}
    try:
        for i, (name, _, _) in enumerate(PROGRAMS):
            if names and name not in names:
                continue
            t = time.time()
            out = m.run("sh /c46/one.sh %d; cd /; r=$(cat /tmp/o46/%d.rc); w=$(cat /c46/want/%d.rc); cmp -s /tmp/o46/%d.out /c46/want/%d.out && [ $r = $w ] && echo c46-pass || echo c46-fail rc $r want $w" % ((i,) * 5), 240)
            took = time.time() - t
            ok = out is not None and re.search(r"^c46-pass", out, re.M) is not None
            results[name] = ok
            print("%s %-12s %.0f초" % ("통과" if ok else "실패", name, took), flush=True)
            if not ok:
                more = "" if out is None else m.run("grep -o 'c46-fail.*' /dev/null; cat /tmp/o46/%d.rc /c46/want/%d.rc; busybox diff /c46/want/%d.out /tmp/o46/%d.out | head -30; echo '-- stderr'; tail -n 15 /tmp/o46/%d.err; pkill -9 -f c46 2>/dev/null; echo" % ((i,) * 5), 30) or "(대답 없음)"
                print("    | " + "\n    | ".join(((out or "시간 초과")[-600:] + "\n" + more[-3000:]).split("\n")), flush=True)
            if out is None:
                # 끝나지 않는 프로그램이 셸과 메모리를 쥐고 있을 수 있어요: 다음 프로그램은 새로 켠 VM에서 해요.
                logs.append(m.output())
                m.quit()
                m = start()
        log = "".join(logs) + m.output()
        json.dump(results, open(WORK + "/result.json", "w"), indent=0)
        open(WORK + "/serial.log", "w").write(log)
        bad = sorted(set(re.findall(r"\[linux\] [^\n]*", log)))
        if bad:
            print("커널이 모르는 호출:\n  " + "\n  ".join(bad[:40]))
        if "PANIC" in log or "panicked" in log:
            print("커널 패닉!\n" + log[-3000:])
    finally:
        m.quit()
    print("배포판 프로그램: %d / %d 통과" % (sum(results.values()), len(results)))
    return 0


if __name__ == "__main__":
    sys.path.insert(0, os.path.join(ROOT, "tools"))
    what = sys.argv[1] if len(sys.argv) > 1 else ""
    if what == "host":
        host(sys.argv[2:])
    elif what == "run":
        sys.exit(run(sys.argv[2:]))
    else:
        print(__doc__)
