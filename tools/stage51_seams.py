"""51단계와 48단계가 만나는 자리. VM 안에서(enforce) 이미지의 python3으로 돌려요. 호스트에서는 쓰지 않아요.

파일 내용을 바꾸는 새 길(sendfile, splice, fallocate, copy_file_range, 이름 맞바꾸기)로 고친 이미지 프로그램은
막혀야 하고, 실행 메모리를 얻는 새 길(mremap, madvise, memfd 봉인 ...)도 막혀야 해요.
인자로 파일을 주면 그 파일을 고치면서 붙여 보는 경주만(packages VM), raise면 모드를 올린 뒤의 mremap만(log VM) 해요.
한 줄에 하나씩 "이름 rc=0|1 자세한 것"을 찍어요(0 = 바라던 대로). tools/stage51_tests.py가 봐요.
"""
import ctypes, errno, os, shutil, subprocess, sys, threading

libc = ctypes.CDLL(None, use_errno=True)
libc.syscall.restype = libc.shmat.restype = ctypes.c_long
AT_FDCWD, EXCHANGE = -100, 2


def sc(n, *args):
    """시스템 호출. 오류는 -errno"""
    ctypes.set_errno(0)
    r = libc.syscall(ctypes.c_long(n), *[ctypes.c_long(a) if isinstance(a, int) else a for a in args])
    return r if r != -1 else -ctypes.get_errno()


def mm(size, prot, flags, fd=-1):
    return sc(9, 0, size, prot, flags, fd, 0)


def runs(path):
    try:
        p = subprocess.Popen([path], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        p.kill()  # 실행이 되는지만 봐요. 안 되면 Popen이 바로 알려 줘요.
        p.wait()
        return True
    except OSError as e:
        return False if e.errno == errno.EACCES else e


def show(name, good, *more):
    print(name, "rc=%d" % (not good), *more, flush=True)


def changed(name, prog, how):
    """이미지 프로그램을 한 번 돌리고, 끝의 4바이트(또는 길이)를 how로 바꾼 뒤 다시 돌려요."""
    path = "/bin/" + prog
    first, fd = runs(path), os.open(path, os.O_RDWR)
    r = how(fd, os.stat(path).st_size - 4)
    show(name, first is True and r in (0, 4) and runs(path) is False, first, r)


RX, RW, NO = 5, 3, -errno.EACCES
PRIVATE, ANON = 2, 0x20


def race(path):
    """목록에 있는 파일을 다른 스레드가 계속 고쳤다 되돌리는 동안 실행으로 붙여요. 붙은 것은 언제나 원래 바이트여야 해요."""
    good = open(path, "rb").read()
    fd, stop, got, refused, bad, tries = os.open(path, os.O_RDWR), [], 0, 0, 0, 0

    def spoil():
        while not stop:
            os.pwrite(fd, b"\1", 9)
            os.pwrite(fd, good[9:10], 9)

    t = threading.Thread(target=spoil)
    t.start()
    # 400번이 모두 고친 순간에 걸릴 때도 있어요(서른 번에 한 번쯤). 붙은 것이 있어야 볼 것이 있으니, 하나라도 붙을 때까지 더 해 봐요.
    while tries < 400 or not got and tries < 20000:
        tries += 1
        p = mm(8192, RX, PRIVATE, fd)
        if p > 0:
            got += 1
            bad += ctypes.string_at(p, 8192) != good[:8192]
            sc(11, p, 8192)
        else:
            refused += p == NO
    stop.append(1)
    t.join()
    os.close(fd)
    show("race", got and not bad and got + refused == tries, "mapped", got, "refused", refused, "wrong", bad)


def raise_mode():
    """log에서는 익명 실행 메모리를 받을 수 있어요. enforce로 올린 뒤에는 그걸 늘리는 것도 안 돼요."""
    p = mm(4096, RX, PRIVATE | ANON)
    with open("/proc/signed", "w") as f:
        f.write("enforce\n")
    show("raise", p > 0 and sc(25, p, 4096, 8192, 1, 0) == NO and mm(4096, RX, PRIVATE | ANON) == NO, p)


if len(sys.argv) > 1:
    raise_mode() if sys.argv[1] == "raise" else race(sys.argv[1])
    sys.exit()

long = ctypes.c_long
new = os.open("/tmp/new51", os.O_RDWR | os.O_CREAT | os.O_TRUNC, 0o755)
os.write(new, b"\x90" * 4096)
r, w = os.pipe()
os.write(w, b"\x90" * 4)
changed("sendfile", "ctime", lambda fd, at: (os.lseek(fd, at, 0), os.lseek(new, 0, 0), sc(40, fd, new, 0, 4))[2])
changed("splice", "cunix", lambda fd, at: sc(275, r, 0, fd, ctypes.byref(long(at)), 4, 0))
changed("fallocate", "ceventfd", lambda fd, at: sc(285, fd, 0, 0, at + 104))
changed("copy_file_range", "cfile", lambda fd, at: sc(326, new, ctypes.byref(long(0)), fd, ctypes.byref(long(at)), 4, 0))

# (여기서 고친 프로그램은 다시 못 써요. stage51_tests.py의 다른 시험이 쓰지 않는 것들이에요.)

# 이름 맞바꾸기: 믿음은 이름이 아니라 파일을 따라가요.
shutil.copyfile("/bin/cpidfd", "/tmp/copy51")
os.chmod("/tmp/copy51", 0o755)
x = sc(316, AT_FDCWD, b"/tmp/copy51", AT_FDCWD, b"/bin/cmem", EXCHANGE)
show("exchange", x == 0 and runs("/bin/cmem") is False and runs("/tmp/copy51") is True, x)
sc(316, AT_FDCWD, b"/tmp/copy51", AT_FDCWD, b"/bin/cmem", EXCHANGE)
x = sc(188, b"/bin/cepoll", b"user.a", b"1", 1, 0)
show("xattr", x == 0 and runs("/bin/cepoll") is True, x)

# 실행 메모리
lib = os.open("/lib/libgreet.so", os.O_RDONLY)
code, data = mm(8192, RX, PRIVATE, lib), mm(8192, RW, PRIVATE | ANON)
show("mremap-grow", code > 0 and sc(25, code, 8192, 16384, 1, 0) < 0)
show("mremap-over", sc(25, data, 4096, 4096, 3, code) == code and sc(10, code, 4096, RX) == NO)
code, data = mm(8192, RX, PRIVATE, lib), mm(8192, RW, PRIVATE | ANON)
show("madvise", all(sc(28, code, 8192, a) in (0, -errno.EINVAL) for a in (4, 8, 9)) and ctypes.string_at(code, 4) == b"\x7fELF")
show("pkey_mprotect", sc(329, data, 4096, RX, -1) == NO)
show("own-memory", sc(311, os.getpid(), ctypes.byref((long * 2)(data, 4)), 1, ctypes.byref((long * 2)(code, 4)), 1, 0) == -errno.EFAULT
     and ctypes.string_at(code, 4) == b"\x7fELF")
fd = os.memfd_create("m51", os.MFD_ALLOW_SEALING)
os.write(fd, open("/bin/busybox", "rb").read())
show("sealed-memfd", sc(72, fd, 1033, 0xF) == 0 and mm(4096, RX, PRIVATE, fd) == NO and mm(4096, RX, 1, fd) == NO)
at = libc.shmat(sc(29, 0, 4096, 0o1700), None, 0o100000)
show("shm", at > 0 and sc(10, at, 4096, RX) == NO)
