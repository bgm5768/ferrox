// (48단계) 파일 쪽 나머지 시험: sendfile, splice, tee, vmsplice, fallocate, mincore, openat2, fchmodat2,
// renameat2 맞바꾸기, flock, fcntl 잠금, memfd 봉인, 읽을 수 없는 번호. 쓰는 법: cfsmisc [폴더]
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/mman.h>
#include <sys/sendfile.h>
#include <sys/shm.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int good, bad;
static void ok(const char *name, int cond) {
    if (cond) { good++; printf("ok %s\n", name); }
    else { bad++; printf("FAIL %s errno=%d (%s)\n", name, errno, strerror(errno)); }
    fflush(stdout);
}
#define FAILS(call, want) (errno = 0, (call) == -1 && errno == (want))

struct how { uint64_t flags, mode, resolve; };
#define NO_XDEV 1
#define NO_MAGIC 2
#define NO_SYM 4
#define BENEATH 8
#define IN_ROOT 16
static int openat2_(int d, const char *p, uint64_t flags, uint64_t mode, uint64_t resolve) {
    struct how h = {flags, mode, resolve};
    return syscall(437, d, p, &h, sizeof h);
}
static char dir[256];
static char *at(const char *n) {
    static char b[8][300];
    static int i;
    char *p = b[i++ & 7];
    snprintf(p, 300, "%s/%s", dir, n);
    return p;
}
static int put(const char *n, const char *text) {
    int fd = open(at(n), O_CREAT | O_TRUNC | O_RDWR, 0644);
    write(fd, text, strlen(text));
    return fd;
}
static int is(int fd, const char *want) {
    if (fd < 0) return 0;
    char b[100] = {0};
    int n = read(fd, b, 99);
    close(fd);
    return n >= 0 && !strcmp(b, want);
}
static void nothing(int s) { (void)s; }

static void copying(void) {
    char *big = malloc(300000), *back = malloc(300000);
    for (int i = 0; i < 300000; i++) big[i] = i * 7 + (i >> 9);
    int in = open(at("big"), O_CREAT | O_TRUNC | O_RDWR, 0644), out = open(at("copy"), O_CREAT | O_TRUNC | O_RDWR, 0644);
    write(in, big, 300000);
    lseek(in, 0, SEEK_SET);
    ok("sendfile_file", sendfile(out, in, NULL, 1 << 20) == 300000 && lseek(in, 0, SEEK_CUR) == 300000);
    ok("sendfile_same_bytes", pread(out, back, 300000, 0) == 300000 && !memcmp(big, back, 300000));
    off_t o = 100;
    ok("sendfile_offset", sendfile(out, in, &o, 50) == 50 && o == 150 && lseek(in, 0, SEEK_CUR) == 300000 && lseek(out, 0, SEEK_CUR) == 300050);
    ok("sendfile_eof", sendfile(out, in, NULL, 10) == 0);
    int sv[2];
    socketpair(AF_UNIX, SOCK_STREAM, 0, sv);
    o = 0;
    pid_t c = fork();
    if (!c) {
        close(sv[0]);
        size_t n = 0; ssize_t r;
        while ((r = read(sv[1], back + n, 300000 - n)) > 0) n += r;
        _exit(!(n == 300000 && !memcmp(big, back, 300000)));
    }
    close(sv[1]);
    size_t sent = 0;
    while (sent < 300000) { ssize_t r = sendfile(sv[0], in, &o, 300000 - sent); if (r <= 0) break; sent += r; }
    close(sv[0]);
    int st; waitpid(c, &st, 0);
    ok("sendfile_socket", sent == 300000 && st == 0);
    socketpair(AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK, 0, sv);
    o = 0; ssize_t part = 0, r;
    while ((r = sendfile(sv[0], in, &o, 1 << 20)) > 0) { part += r; if (o >= 300000) o = 0; }
    ok("sendfile_nonblock_eagain", r == -1 && errno == EAGAIN && part > 0);
    close(sv[0]); close(sv[1]);
    int wo = open(at("copy"), O_WRONLY), ap = open(at("copy"), O_WRONLY | O_APPEND), ro = open(at("copy"), O_RDONLY);
    o = 0;
    ok("sendfile_from_wronly_ebadf", FAILS(sendfile(out, wo, &o, 5), EBADF));
    ok("sendfile_to_rdonly_ebadf", FAILS(sendfile(ro, in, &o, 5), EBADF));
    ok("sendfile_to_append_einval", FAILS(sendfile(ap, in, &o, 5), EINVAL));
    o = -1;
    ok("sendfile_negative_offset", FAILS(sendfile(out, in, &o, 5), EINVAL));
    ok("read_on_wronly_ebadf", FAILS(read(wo, back, 5), EBADF) && FAILS(pread(wo, back, 5, 0), EBADF));
    ok("getfl_wronly", (fcntl(wo, F_GETFL) & O_ACCMODE) == O_WRONLY && (fcntl(ro, F_GETFL) & O_ACCMODE) == O_RDONLY && (fcntl(in, F_GETFL) & O_ACCMODE) == O_RDWR);
    ok("mmap_wronly_eacces", mmap(0, 4096, PROT_READ, MAP_PRIVATE, wo, 0) == MAP_FAILED && errno == EACCES);
    int pa = open(at("copy"), O_PATH);
    ok("opath_no_read", FAILS(read(pa, back, 5), EBADF) && FAILS(pread(pa, back, 5, 0), EBADF) && (mmap(0, 4096, PROT_READ, MAP_PRIVATE, pa, 0) == MAP_FAILED && errno == EBADF));
    struct stat sb;
    char link[64]; snprintf(link, sizeof link, "/proc/self/fd/%d", pa);
    int again = open(link, O_RDONLY);
    ok("opath_fstat_and_reopen", fstat(pa, &sb) == 0 && S_ISREG(sb.st_mode) && again >= 0 && read(again, back, 5) == 5);
    close(again); close(pa); close(ap); close(ro); close(wo);

    // splice, tee, vmsplice
    int p[2], q[2];
    pipe(p); pipe(q);
    o = 10;
    ssize_t a = splice(in, &o, p[1], NULL, 1000, 0);
    ok("splice_file_to_pipe", a == 1000 && o == 1010);
    ok("splice_offset_on_pipe_espipe", FAILS(splice(in, NULL, p[1], &o, 10, 0), ESPIPE));
    ok("tee", tee(p[0], q[1], 400, 0) == 400 && read(q[0], back, 1000) == 400 && !memcmp(back, big + 10, 400));
    loff_t w = 5;
    int f2 = open(at("spliced"), O_CREAT | O_TRUNC | O_RDWR, 0644);
    ok("splice_pipe_to_file", splice(p[0], NULL, f2, &w, 4096, 0) == 1000 && w == 1005 && pread(f2, back, 1000, 5) == 1000 && !memcmp(back, big + 10, 1000));
    ok("splice_empty_nonblock", FAILS(splice(p[0], NULL, f2, NULL, 10, SPLICE_F_NONBLOCK), EAGAIN));
    ok("tee_empty_nonblock", FAILS(tee(p[0], q[1], 10, SPLICE_F_NONBLOCK), EAGAIN));
    ok("splice_no_pipe_einval", FAILS(splice(in, NULL, f2, NULL, 10, 0), EINVAL));
    ok("splice_same_pipe_einval", FAILS(splice(p[0], NULL, p[1], NULL, 10, 0), EINVAL));
    ok("splice_bad_flags", FAILS(splice(p[0], NULL, f2, NULL, 10, 64), EINVAL));
    write(p[1], "abcdef", 6);
    ok("splice_pipe_to_pipe", splice(p[0], NULL, q[1], NULL, 4, 0) == 4 && read(q[0], back, 9) == 4 && read(p[0], back + 4, 9) == 2 && !memcmp(back, "abcdef", 6));
    socketpair(AF_UNIX, SOCK_STREAM, 0, sv);
    write(p[1], "to-socket", 9);
    ok("splice_pipe_to_socket", splice(p[0], NULL, sv[0], NULL, 100, 0) == 9 && read(sv[1], back, 100) == 9 && !memcmp(back, "to-socket", 9));
    write(sv[1], "from-socket", 11);
    ok("splice_socket_to_pipe", splice(sv[0], NULL, p[1], NULL, 100, 0) == 11 && read(p[0], back, 100) == 11 && !memcmp(back, "from-socket", 11));
    close(sv[0]); close(sv[1]);
    // 보낼 수 없으면 파이프에 그대로 남아야 해요.
    socketpair(AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK, 0, sv);
    while (write(sv[0], big, 4096) > 0) {}
    write(p[1], "keep", 4);
    int e = FAILS(splice(p[0], NULL, sv[0], NULL, 4, 0), EAGAIN);
    ok("splice_failure_keeps_data", e && read(p[0], back, 9) == 4 && !memcmp(back, "keep", 4));
    close(sv[0]); close(sv[1]);
    struct iovec v[2] = {{"vm", 2}, {"splice", 6}};
    ok("vmsplice_write", vmsplice(p[1], v, 2, 0) == 8 && read(p[0], back, 99) == 8 && !memcmp(back, "vmsplice", 8));
    char x[3], y[9];
    struct iovec u[2] = {{x, 3}, {y, 9}};
    write(p[1], "12345", 5);
    ok("vmsplice_read", vmsplice(p[0], u, 2, 0) == 5 && !memcmp(x, "123", 3) && !memcmp(y, "45", 2));
    close(p[1]);
    ok("splice_eof", splice(p[0], NULL, f2, NULL, 10, 0) == 0);
    close(p[0]); close(q[0]);
    signal(SIGPIPE, SIG_IGN);
    ok("splice_epipe", FAILS(splice(in, &o, q[1], NULL, 10, 0), EPIPE));
    signal(SIGPIPE, SIG_DFL);
    close(q[1]); close(f2); close(in); close(out);
    free(big); free(back);
}

static void reserving(void) {
    int fd = put("res", "abc");
    struct stat st;
    ok("fallocate_grows", fallocate(fd, 0, 0, 100000) == 0 && fstat(fd, &st) == 0 && st.st_size == 100000);
    char b[8];
    ok("fallocate_zero_and_keeps", pread(fd, b, 5, 0) == 5 && !memcmp(b, "abc\0\0", 5) && pread(fd, b, 1, 99999) == 1 && b[0] == 0);
    ok("fallocate_inside", fallocate(fd, 0, 10, 10) == 0 && fstat(fd, &st) == 0 && st.st_size == 100000);
    int r = fallocate(fd, FALLOC_FL_KEEP_SIZE, 100000, 50000);
    ok("fallocate_keep_size", (r == 0 || errno == EOPNOTSUPP) && fstat(fd, &st) == 0 && st.st_size == 100000);
    ok("fallocate_bad_args", FAILS(fallocate(fd, 0, -1, 5), EINVAL) && FAILS(fallocate(fd, 0, 0, 0), EINVAL));
    ok("fallocate_huge_fails", fallocate(fd, 0, 0, 1LL << 60) == -1 && (errno == ENOSPC || errno == EFBIG) && fstat(fd, &st) == 0 && st.st_size == 100000);
    int ro = open(at("res"), O_RDONLY);
    ok("fallocate_readonly_ebadf", FAILS(fallocate(ro, 0, 0, 10), EBADF));
    ok("posix_fallocate", posix_fallocate(fd, 0, 200000) == 0 && fstat(fd, &st) == 0 && st.st_size == 200000);
    ok("readahead", readahead(ro, 0, 100000) == 0 && readahead(-1, 0, 1) == -1);
    ok("sync_file_range", sync_file_range(fd, 0, 0, 7) == 0 && FAILS(sync_file_range(fd, 0, 0, 64), EINVAL));
    close(ro); close(fd);
    unsigned char v[4];
    char *m = mmap(0, 4 * 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    m[4096] = 1;
    ok("mincore", mincore(m, 4 * 4096, v) == 0 && (v[1] & 1) == 1 && (v[3] & 1) == 0);
    munmap(m + 2 * 4096, 4096);
    ok("mincore_hole_enomem", FAILS(mincore(m, 4 * 4096, v), ENOMEM));
    ok("mincore_unaligned", FAILS(mincore(m + 1, 10, v), EINVAL));
}

static void opening(void) {
    mkdir(at("root"), 0755); mkdir(at("root/sub"), 0755);
    close(put("root/sub/f", "inside")); close(put("secret", "outside")); close(put("root/top", "top"));
    symlink("../secret", at("root/up")); symlink("/etc/hostname", at("root/abs")); symlink("sub/f", at("root/good"));
    symlink("/top", at("root/roottop")); symlink("loop", at("root/loop")); symlink("newfile", at("root/dangling"));
    int d = open(at("root"), O_RDONLY | O_DIRECTORY);
    ok("openat2_plain", is(openat2_(d, "sub/f", O_RDONLY, 0, 0), "inside"));
    ok("beneath_ok", is(openat2_(d, "sub/../sub/./f", O_RDONLY, 0, BENEATH), "inside") && is(openat2_(d, "good", O_RDONLY, 0, BENEATH), "inside"));
    ok("beneath_dotdot_exdev", FAILS(openat2_(d, "../secret", O_RDONLY, 0, BENEATH), EXDEV) && FAILS(openat2_(d, "sub/../../secret", O_RDONLY, 0, BENEATH), EXDEV));
    ok("beneath_symlink_exdev", FAILS(openat2_(d, "up", O_RDONLY, 0, BENEATH), EXDEV) && FAILS(openat2_(d, "abs", O_RDONLY, 0, BENEATH), EXDEV));
    ok("beneath_absolute_exdev", FAILS(openat2_(d, "/etc/hostname", O_RDONLY, 0, BENEATH), EXDEV));
    ok("in_root_clamps", is(openat2_(d, "/sub/f", O_RDONLY, 0, IN_ROOT), "inside") && is(openat2_(d, "../../../top", O_RDONLY, 0, IN_ROOT), "top") && is(openat2_(d, "roottop", O_RDONLY, 0, IN_ROOT), "top"));
    ok("in_root_escape_enoent", FAILS(openat2_(d, "up", O_RDONLY, 0, IN_ROOT), ENOENT) && FAILS(openat2_(d, "abs", O_RDONLY, 0, IN_ROOT), ENOENT));
    ok("no_symlinks_eloop", FAILS(openat2_(d, "good", O_RDONLY, 0, NO_SYM), ELOOP) && is(openat2_(d, "sub/f", O_RDONLY, 0, NO_SYM), "inside"));
    ok("symlink_loop_eloop", FAILS(openat2_(d, "loop", O_RDONLY, 0, BENEATH), ELOOP));
    char link[64]; snprintf(link, sizeof link, "/proc/self/fd/%d/sub/f", d);
    ok("no_magiclinks_eloop", FAILS(openat2_(AT_FDCWD, link, O_RDONLY, 0, NO_MAGIC), ELOOP));
    ok("no_xdev", FAILS(openat2_(AT_FDCWD, "/proc/uptime", O_RDONLY, 0, NO_XDEV), EXDEV) && is(openat2_(d, "sub/f", O_RDONLY, 0, NO_XDEV), "inside"));
    int c = openat2_(d, "made", O_CREAT | O_EXCL | O_RDWR, 0600, BENEATH);
    struct stat st;
    ok("beneath_create", c >= 0 && fstat(c, &st) == 0 && (st.st_mode & 07777) == 0600);
    close(c);
    ok("beneath_create_excl_eexist", FAILS(openat2_(d, "made", O_CREAT | O_EXCL | O_RDWR, 0600, BENEATH), EEXIST));
    c = openat2_(d, "dangling", O_CREAT | O_RDWR, 0600, BENEATH);
    ok("beneath_create_through_link", c >= 0 && access(at("root/newfile"), F_OK) == 0);
    close(c);
    ok("beneath_no_create_outside", openat2_(d, "../evil", O_CREAT | O_RDWR, 0600, BENEATH) == -1 && access(at("evil"), F_OK) == -1);
    ok("openat2_missing_enoent", FAILS(openat2_(d, "nope", O_RDONLY, 0, BENEATH), ENOENT));
    ok("openat2_unknown_flag", FAILS(openat2_(d, "sub/f", 1ULL << 40, 0, 0), EINVAL) && FAILS(openat2_(d, "sub/f", O_RDONLY, 0, 0x100), EINVAL));
    ok("openat2_mode_without_creat", FAILS(openat2_(d, "sub/f", O_RDONLY, 0644, 0), EINVAL));
    ok("openat2_beneath_and_in_root", FAILS(openat2_(d, "sub/f", O_RDONLY, 0, BENEATH | IN_ROOT), EINVAL));
    struct { struct how h; uint64_t more; } big = {{O_RDONLY, 0, 0}, 0};
    int e = syscall(437, d, "sub/f", &big, sizeof big); int fine = e >= 0; close(e);
    big.more = 1;
    ok("openat2_struct_size", fine && FAILS(syscall(437, d, "sub/f", &big, sizeof big), E2BIG) && FAILS(syscall(437, d, "sub/f", &big, 8), EINVAL));
    ok("openat2_dir", (c = openat2_(d, "sub", O_RDONLY | O_DIRECTORY, 0, BENEATH)) >= 0 && FAILS(openat2_(d, "sub/f/", O_RDONLY, 0, BENEATH), ENOTDIR));
    close(c); close(d);

    // fchmodat2
    ok("fchmodat2", syscall(452, AT_FDCWD, at("secret"), 0640, 0) == 0 && stat(at("secret"), &st) == 0 && (st.st_mode & 07777) == 0640);
    ok("fchmodat2_link_nofollow", FAILS(syscall(452, AT_FDCWD, at("root/up"), 0600, AT_SYMLINK_NOFOLLOW), EOPNOTSUPP));
    ok("fchmodat2_bad_flag", FAILS(syscall(452, AT_FDCWD, at("secret"), 0600, 0x8000), EINVAL));

    // renameat2
    close(put("one", "1")); close(put("two", "2")); mkdir(at("d1"), 0755); mkdir(at("d1/in"), 0755); close(put("d1/x", "x"));
    ok("noreplace_eexist", FAILS(syscall(316, AT_FDCWD, at("one"), AT_FDCWD, at("two"), 1), EEXIST));
    ok("exchange_files", syscall(316, AT_FDCWD, at("one"), AT_FDCWD, at("two"), 2) == 0 && is(open(at("one"), O_RDONLY), "2") && is(open(at("two"), O_RDONLY), "1"));
    ok("exchange_dir_and_file", syscall(316, AT_FDCWD, at("d1"), AT_FDCWD, at("root/top"), 2) == 0 && is(open(at("d1"), O_RDONLY), "top") && is(open(at("root/top/x"), O_RDONLY), "x"));
    struct stat r1, r2; stat(dir, &r1); stat(at("root"), &r2);
    ok("exchange_nlink", syscall(316, AT_FDCWD, at("d1"), AT_FDCWD, at("root/top"), 2) == 0 && stat(dir, &st) == 0 && st.st_nlink == r1.st_nlink + 1 && stat(at("root"), &st) == 0 && st.st_nlink == r2.st_nlink - 1);
    ok("truncate_fifo_einval", mkfifo(at("pipe"), 0600) == 0 && FAILS(truncate(at("pipe"), 70000), EINVAL) && stat(at("pipe"), &st) == 0 && st.st_size == 0 && unlink(at("pipe")) == 0);
    ok("exchange_missing_enoent", FAILS(syscall(316, AT_FDCWD, at("one"), AT_FDCWD, at("nope"), 2), ENOENT));
    ok("exchange_into_itself_einval", FAILS(syscall(316, AT_FDCWD, at("d1"), AT_FDCWD, at("d1/in"), 2), EINVAL));
    ok("exchange_noreplace_einval", FAILS(syscall(316, AT_FDCWD, at("one"), AT_FDCWD, at("two"), 3), EINVAL));
}

static struct flock fl(short type, off_t start, off_t len) {
    struct flock f = {.l_type = type, .l_whence = SEEK_SET, .l_start = start, .l_len = len};
    return f;
}
static int child(int (*f)(void)) {
    fflush(stdout);
    pid_t c = fork();
    if (!c) _exit(f());
    int st;
    waitpid(c, &st, 0);
    return WIFEXITED(st) ? WEXITSTATUS(st) : 255;
}
static int lfd;
static struct flock probe;
static int c_getlk(void) { struct flock f = probe; return fcntl(lfd, F_GETLK, &f) ? 99 : f.l_type == F_UNLCK ? 50 : f.l_type == F_WRLCK ? (f.l_pid == getppid() ? 1 : 2) : 3; }
static int c_setlk(void) { struct flock f = probe; int fd = open(at("lock"), O_RDWR); return fcntl(fd, F_SETLK, &f) ? errno : 0; }
static int c_flock_nb(void) { int fd = open(at("lock"), O_RDWR); return flock(fd, LOCK_EX | LOCK_NB) ? errno : 0; }
static int c_flock_sh(void) { int fd = open(at("lock"), O_RDWR); return flock(fd, LOCK_SH | LOCK_NB) ? errno : 0; }
static double now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec + t.tv_nsec / 1e9; }

static void locking(void) {
    lfd = put("lock", "0123456789");
    // flock: 열린 파일마다
    int fd2 = open(at("lock"), O_RDWR);
    ok("flock_ex", flock(lfd, LOCK_EX) == 0 && FAILS(flock(fd2, LOCK_EX | LOCK_NB), EAGAIN) && FAILS(flock(fd2, LOCK_SH | LOCK_NB), EAGAIN));
    ok("flock_other_process", child(c_flock_nb) == EAGAIN);
    int dupd = dup(lfd);
    close(dupd);
    ok("flock_survives_dup_close", child(c_flock_nb) == EAGAIN);
    ok("flock_shared", flock(lfd, LOCK_SH) == 0 && flock(fd2, LOCK_SH | LOCK_NB) == 0 && child(c_flock_sh) == 0 && child(c_flock_nb) == EAGAIN);
    ok("flock_independent_of_fcntl", (probe = fl(F_WRLCK, 0, 0), child(c_setlk)) == 0);
    ok("flock_unlock", flock(lfd, LOCK_UN) == 0 && flock(fd2, LOCK_UN) == 0 && child(c_flock_nb) == 0);
    flock(lfd, LOCK_EX);
    close(lfd);
    ok("flock_released_on_close", flock(fd2, LOCK_EX | LOCK_NB) == 0);
    flock(fd2, LOCK_UN);
    lfd = open(at("lock"), O_RDWR);
    ok("flock_bad_op", FAILS(flock(lfd, 0), EINVAL) && FAILS(flock(99, LOCK_EX), EBADF));
    // 기다리기: 자식이 0.3초 쥐고 있다가 놓아요.
    int p[2]; char b;
    pipe(p);
    pid_t c = fork();
    if (!c) { int f = open(at("lock"), O_RDWR); flock(f, LOCK_EX); write(p[1], "x", 1); usleep(300000); _exit(0); }
    read(p[0], &b, 1);
    double t = now();
    ok("flock_waits", flock(lfd, LOCK_EX) == 0 && now() - t > 0.15);
    flock(lfd, LOCK_UN); waitpid(c, 0, 0);

    // fcntl: 프로세스마다, 바이트 범위
    struct flock f = fl(F_WRLCK, 2, 4);
    ok("setlk", fcntl(lfd, F_SETLK, &f) == 0);
    probe = fl(F_WRLCK, 0, 0);
    ok("getlk_sees_owner", child(c_getlk) == 1);
    f = fl(F_WRLCK, 0, 0);
    ok("getlk_own_is_unlocked", fcntl(lfd, F_GETLK, &f) == 0 && f.l_type == F_UNLCK);
    probe = fl(F_RDLCK, 5, 1); int e1 = child(c_setlk);
    probe = fl(F_WRLCK, 6, 10); int e2 = child(c_setlk);
    probe = fl(F_WRLCK, 0, 2); int e3 = child(c_setlk);
    ok("ranges", e1 == EAGAIN && e2 == 0 && e3 == 0);
    f = fl(F_UNLCK, 3, 1); fcntl(lfd, F_SETLK, &f);
    probe = fl(F_WRLCK, 3, 1); e1 = child(c_setlk);
    probe = fl(F_WRLCK, 2, 1); e2 = child(c_setlk);
    probe = fl(F_WRLCK, 4, 2); e3 = child(c_setlk);
    ok("split_on_unlock", e1 == 0 && e2 == EAGAIN && e3 == EAGAIN);
    f = fl(F_RDLCK, 0, 0); fcntl(lfd, F_SETLK, &f);
    probe = fl(F_RDLCK, 0, 0); e1 = child(c_setlk);
    probe = fl(F_WRLCK, 100, 1); e2 = child(c_setlk);
    ok("downgrade_to_read", e1 == 0 && e2 == EAGAIN);
    int other = open(at("lock"), O_RDONLY);
    close(other);
    probe = fl(F_WRLCK, 0, 0);
    ok("any_close_drops_all", child(c_setlk) == 0);
    f = fl(F_WRLCK, 0, 0); fcntl(lfd, F_SETLK, &f);
    ok("not_inherited_by_fork", child(c_getlk) == 1);
    int ro = open(at("lock"), O_RDONLY), wo = open(at("lock"), O_WRONLY);
    f = fl(F_WRLCK, 0, 0); e1 = FAILS(fcntl(ro, F_SETLK, &f), EBADF);
    f = fl(F_RDLCK, 0, 0); e2 = FAILS(fcntl(wo, F_SETLK, &f), EBADF);
    ok("needs_matching_mode", e1 && e2);
    f = fl(F_WRLCK, -5, 1); e1 = FAILS(fcntl(lfd, F_SETLK, &f), EINVAL);
    f = fl(9, 0, 1); e2 = FAILS(fcntl(lfd, F_SETLK, &f), EINVAL);
    ok("bad_ranges", e1 && e2);
    close(ro); close(wo);
    f = (struct flock){.l_type = F_WRLCK, .l_whence = SEEK_END, .l_start = 0, .l_len = -3};
    fcntl(lfd, F_SETLK, &f);
    struct flock g = fl(F_WRLCK, 0, 0);
    probe = fl(F_WRLCK, 6, 1); e1 = child(c_setlk);
    probe = fl(F_WRLCK, 7, 3); e2 = child(c_setlk);
    ok("seek_end_negative_len", e1 == 0 && e2 == EAGAIN);
    f = fl(F_UNLCK, 0, 0); fcntl(lfd, F_SETLK, &f);

    // F_SETLKW와 시그널, 자식이 죽을 때 풀림
    c = fork();
    if (!c) { int h = open(at("lock"), O_RDWR); struct flock k = fl(F_WRLCK, 0, 0); fcntl(h, F_SETLK, &k); write(p[1], "x", 1); usleep(300000); kill(getpid(), SIGKILL); }
    read(p[0], &b, 1);
    t = now(); f = fl(F_WRLCK, 0, 0);
    ok("setlkw_waits_until_owner_dies", fcntl(lfd, F_SETLKW, &f) == 0 && now() - t > 0.15);
    waitpid(c, 0, 0);
    f = fl(F_UNLCK, 0, 0); fcntl(lfd, F_SETLK, &f);
    c = fork();
    if (!c) { int h = open(at("lock"), O_RDWR); struct flock k = fl(F_WRLCK, 0, 0); fcntl(h, F_SETLK, &k); write(p[1], "x", 1); pause(); }
    read(p[0], &b, 1);
    struct sigaction sa = {.sa_handler = nothing};
    sigaction(SIGALRM, &sa, 0);
    ualarm(200000, 0);
    f = fl(F_WRLCK, 0, 0);
    ok("setlkw_eintr", FAILS(fcntl(lfd, F_SETLKW, &f), EINTR));
    ualarm(200000, 0);
    kill(c, SIGKILL); waitpid(c, 0, 0);
    ualarm(0, 0);

    // 쥔 쪽을 남이 끝내도(kill -9) 기다리던 쪽이 바로 깨어나고, 잠금이 쌓이지 않아요.
    c = fork();
    if (!c) { int h = open(at("lock"), O_RDWR); struct flock k = fl(F_WRLCK, 0, 0); fcntl(h, F_SETLK, &k); write(p[1], "x", 1); pause(); _exit(1); }
    read(p[0], &b, 1);
    pid_t killer = fork();
    if (!killer) { usleep(200000); kill(c, SIGKILL); _exit(0); }
    alarm(20);
    t = now(); f = fl(F_WRLCK, 0, 0);
    ok("setlkw_owner_killed_by_other", fcntl(lfd, F_SETLKW, &f) == 0 && now() - t < 10);
    alarm(0);
    waitpid(c, 0, 0); waitpid(killer, 0, 0);
    f = fl(F_UNLCK, 0, 0); fcntl(lfd, F_SETLK, &f);
    for (int i = 0; i < 1100; i++) {
        c = fork();
        if (!c) { int h = open(at("lock"), O_RDWR); struct flock k = fl(F_RDLCK, i, 1); fcntl(h, F_SETLK, &k); write(p[1], "x", 1); pause(); _exit(1); }
        if (c < 0) break;
        read(p[0], &b, 1);
        kill(c, SIGKILL);
        waitpid(c, 0, 0);
    }
    f = fl(F_WRLCK, 0, 0);
    ok("killed_owners_leave_nothing", fcntl(lfd, F_SETLK, &f) == 0);
    f = fl(F_UNLCK, 0, 0); fcntl(lfd, F_SETLK, &f);

    // 서로 기다리기: 나는 0번, 자식은 1번을 쥐고, 자식이 0번을 기다릴 때 내가 1번을 기다리면 EDEADLK
    f = fl(F_WRLCK, 0, 1); fcntl(lfd, F_SETLK, &f);
    c = fork();
    if (!c) {
        int h = open(at("lock"), O_RDWR);
        struct flock k = fl(F_WRLCK, 1, 1); fcntl(h, F_SETLK, &k);
        write(p[1], "x", 1);
        k = fl(F_WRLCK, 0, 1);
        _exit(fcntl(h, F_SETLKW, &k) ? 1 : 0);
    }
    read(p[0], &b, 1); usleep(200000);
    f = fl(F_WRLCK, 1, 1);
    ok("deadlock_edeadlk", FAILS(fcntl(lfd, F_SETLKW, &f), EDEADLK));
    f = fl(F_UNLCK, 0, 0); fcntl(lfd, F_SETLK, &f);
    int st; waitpid(c, &st, 0);
    ok("deadlock_other_side_continues", st == 0);

    // OFD: 열린 파일의 것
    g = fl(F_WRLCK, 0, 5);
    int fd3 = open(at("lock"), O_RDWR);
    f = fl(F_WRLCK, 0, 0);
    ok("ofd_conflicts_in_one_process", fcntl(lfd, F_OFD_SETLK, &g) == 0 && FAILS(fcntl(fd3, F_OFD_SETLK, &f), EAGAIN));
    f = fl(F_WRLCK, 0, 0);
    ok("ofd_vs_posix", FAILS(fcntl(fd3, F_SETLK, &f), EAGAIN));
    f = fl(F_WRLCK, 0, 0);
    ok("ofd_getlk_pid", fcntl(fd3, F_OFD_GETLK, &f) == 0 && f.l_type == F_WRLCK && f.l_pid == -1 && f.l_len == 5);
    other = open(at("lock"), O_RDONLY); close(other);
    f = fl(F_WRLCK, 0, 0);
    ok("ofd_survives_other_close", FAILS(fcntl(fd3, F_OFD_SETLK, &f), EAGAIN));
    f = fl(F_WRLCK, 0, 0); f.l_pid = 5;
    ok("ofd_pid_must_be_zero", FAILS(fcntl(fd3, F_OFD_SETLK, &f), EINVAL));
    FILE *pl = fopen("/proc/locks", "r"); char line[200]; int seen = 0;
    while (pl && fgets(line, sizeof line, pl)) seen |= strstr(line, "OFDLCK") && strstr(line, "WRITE -1") && strstr(line, " 0 4\n");
    if (pl) fclose(pl);
    ok("proc_locks", seen);
    close(lfd);
    f = fl(F_WRLCK, 0, 0);
    ok("ofd_released_on_close", fcntl(fd3, F_OFD_SETLK, &f) == 0);
    close(fd3);

    // 한 사용자가 끝없이 잠그지 못해요.
    lfd = open(at("lock"), O_RDWR);
    long n = 0;
    if (geteuid() != 0)
        for (; n < 20000; n++) { f = fl(F_WRLCK, n * 2, 1); if (fcntl(lfd, F_SETLK, &f)) break; }
    ok("lock_limit_enolck", geteuid() == 0 || (n < 20000 && errno == ENOLCK));
    close(lfd); close(fd2); close(p[0]); close(p[1]);
}

static void sealing(void) {
    int m = syscall(319, "sealed", 2 | 1);
    ftruncate(m, 4096);
    write(m, "data", 4);
    ok("seals_start_empty", fcntl(m, F_GET_SEALS) == 0);
    char *w = mmap(0, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, m, 0);
    ok("seal_write_busy_while_mapped", FAILS(fcntl(m, F_ADD_SEALS, F_SEAL_WRITE), EBUSY));
    munmap(w, 4096);
    ok("seal_add", fcntl(m, F_ADD_SEALS, F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE) == 0 && fcntl(m, F_GET_SEALS) == 14);
    ok("sealed_write_eperm", FAILS(pwrite(m, "x", 1, 0), EPERM));
    ok("sealed_resize_eperm", FAILS(ftruncate(m, 10), EPERM) && FAILS(ftruncate(m, 9000), EPERM) && FAILS(fallocate(m, 0, 0, 9000), EPERM));
    ok("sealed_mmap_write_eperm", mmap(0, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, m, 0) == MAP_FAILED && errno == EPERM);
    char *r = mmap(0, 4096, PROT_READ, MAP_SHARED, m, 0);
    ok("sealed_mmap_read", r != MAP_FAILED && !memcmp(r, "data", 4) && FAILS(mprotect(r, 4096, PROT_READ | PROT_WRITE), EACCES));
    ok("seal_seal", fcntl(m, F_ADD_SEALS, F_SEAL_SEAL) == 0 && FAILS(fcntl(m, F_ADD_SEALS, F_SEAL_GROW), EPERM));
    close(m);
    m = syscall(319, "plain", 1);
    ok("no_sealing_flag", fcntl(m, F_GET_SEALS) == F_SEAL_SEAL && FAILS(fcntl(m, F_ADD_SEALS, F_SEAL_WRITE), EPERM));
    close(m);
    // 읽기 전용 번호로 붙인 MAP_SHARED는 나중에도 쓸 수 없어야 해요.
    close(put("romap", "readonly"));
    int ro = open(at("romap"), O_RDONLY);
    r = mmap(0, 4096, PROT_READ, MAP_SHARED, ro, 0);
    ok("shared_ro_map_stays_ro", r != MAP_FAILED && FAILS(mprotect(r, 4096, PROT_READ | PROT_WRITE), EACCES));
    ok("private_ro_map_can_write", (r = mmap(0, 4096, PROT_READ, MAP_PRIVATE, ro, 0)) != MAP_FAILED && mprotect(r, 4096, PROT_READ | PROT_WRITE) == 0 && (r[0] = 'X', is(open(at("romap"), O_RDONLY), "readonly")));
    close(ro);
    int id = shmget(IPC_PRIVATE, 4096, 0600);
    r = shmat(id, 0, SHM_RDONLY);
    ok("shm_rdonly_stays_ro", r != (void *)-1 && FAILS(mprotect(r, 4096, PROT_READ | PROT_WRITE), EACCES));
    shmdt(r);
    shmctl(id, IPC_RMID, 0);
}

// Ferrox의 옛 입구(int 0x80)로 열어도 파일 권한을 똑같이 물어야 해요. 진짜 리눅스에서는 다른 뜻이라 건너뛰어요.
static void native_open(void) {
#ifdef __x86_64__
    if (geteuid() == 0 || access("/bin/svd", F_OK)) return;
    const char *path = "/etc/shadow";
    long r;
    __asm__ volatile("int $0x80" : "=a"(r) : "a"(3L), "D"(path), "S"(strlen(path)), "d"(0L), "r"((long)0) : "memory", "rcx", "r8", "r9", "r10", "r11");
    errno = 0;
    ok("native_open_asks_permission", r == -EACCES);
    __asm__ volatile("int $0x80" : "=a"(r) : "a"(21L) : "memory", "rcx", "rdx", "rsi", "rdi", "r8", "r9", "r10", "r11");
    ok("native_format_is_root_only", r == -EPERM);
    int fd = open(path, O_PATH);
    char b;
    ok("opath_of_unreadable_file", fd >= 0 && FAILS(read(fd, &b, 1), EBADF) && FAILS(pread(fd, &b, 1, 0), EBADF));
    char link[64];
    snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
    ok("opath_reopen_asks_permission", FAILS(open(link, O_RDONLY), EACCES));
    close(fd);
#endif
}

int main(int argc, char **argv) {
    snprintf(dir, sizeof dir, "%s/cfsmisc.%d", argc > 1 ? argv[1] : "/tmp", getpid());
    if (mkdir(dir, 0755)) { perror(dir); return 1; }
    alarm(60);
    copying();
    reserving();
    opening();
    alarm(0);
    locking();
    sealing();
    native_open();
    char cmd[300];
    snprintf(cmd, sizeof cmd, "rm -rf '%s'", dir);
    system(cmd);
    printf("cfsmisc: %d ok, %d fail\n", good, bad);
    return bad != 0;
}
