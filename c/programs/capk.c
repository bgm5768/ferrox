/* (43단계) apk가 쓰는 시스템 호출을 가짜 루트(/tmp/capk-r)에서 시험해요.
 *
 *   capk            모든 시험. 줄마다 "ok 이름" 또는 "FAIL 이름: 이유", 끝에 "capk: N ok, M failed"
 *
 * apk는 --root로 받은 디렉터리를 연 번호(root_fd) 하나로 거의 모든 일을 *at 호출로 해요: 폴더 만들기, 임시 이름으로
 * 쓰고 권한·주인·시각을 맞춘 뒤 이름 바꾸기, 심볼릭·하드 링크, /lib/apk/db/lock을 flock으로 잠그기, 목록 파일 mmap.
 * 설치 스크립트는 자식에서 fchdir(root_fd); chroot("."); execve로 새 루트 안의 /bin/sh로 돌려요.
 * (이 목록은 apk-tools를 기억해서 적은 거예요. 진짜 apk로는 아직 시험하지 못했어요.)
 * 앞부분은 root여야 해요(chroot, chown). */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/mman.h>
#include <sys/mount.h>
#include <sys/random.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define R "/tmp/capk-r"

static int oks, fails;

static void result(const char *name, int ok, const char *why) {
    if (ok) {
        printf("ok %s\n", name);
        oks++;
    } else {
        printf("FAIL %s: %s (errno %d %s)\n", name, why, errno, strerror(errno));
        fails++;
    }
    fflush(stdout);
}

static int write_at(int dfd, const char *path, const char *text, int mode) {
    int fd = openat(dfd, path, O_CREAT | O_WRONLY | O_TRUNC | O_CLOEXEC, mode);
    if (fd < 0)
        return -1;
    ssize_t n = write(fd, text, strlen(text));
    close(fd);
    return n == (ssize_t)strlen(text) ? 0 : -1;
}

static int read_file(const char *path, char *buf, size_t len) {
    int fd = open(path, O_RDONLY);
    if (fd < 0)
        return -1;
    ssize_t n = read(fd, buf, len - 1);
    close(fd);
    if (n < 0)
        return -1;
    buf[n] = 0;
    return (int)n;
}

static int copy_file(const char *from, int dfd, const char *to) {
    int in = open(from, O_RDONLY);
    if (in < 0)
        return -1;
    int out = openat(dfd, to, O_CREAT | O_WRONLY | O_TRUNC, 0755);
    if (out < 0) {
        close(in);
        return -1;
    }
    char buf[65536];
    ssize_t n;
    int rc = 0;
    while ((n = read(in, buf, sizeof buf)) > 0)
        if (write(out, buf, n) != n) {
            rc = -1;
            break;
        }
    close(in);
    close(out);
    return n < 0 ? -1 : rc;
}

/* 이 자식은 chroot한 뒤 부모가 /proc/PID/root를 읽는 동안 기다리고, 안에서 탈출 시험을 해요.
 * 결과는 종료 코드의 비트로 돌려줘요(0이면 다 됨). */
static int chrooted_child(int root_fd, int outside_fd, int ready, int go) {
    int bad = 0;
    if (fchdir(root_fd) != 0 || chroot(".") != 0)
        _exit(200);
    char c = 'r';
    if (write(ready, &c, 1) != 1 || read(go, &c, 1) != 1)
        _exit(201);
    char cwd[256];
    if (!getcwd(cwd, sizeof cwd) || strcmp(cwd, "/") != 0)
        bad |= 1;                                  /* chroot 뒤 지금 디렉터리는 새 루트 */
    struct stat st;
    if (stat("/../../../etc/ferrox/edition", &st) == 0 || stat("/bin/busybox", &st) != 0)
        bad |= 2;                                  /* ".."은 새 루트에서 멈춰요 */
    if (stat("/esc/ferrox/edition", &st) == 0)
        bad |= 4;                                  /* 절대 경로 링크(/../../etc)도 */
    if (fchdir(outside_fd) == 0 && stat("ferrox/edition", &st) == 0)
        bad |= 8;                                  /* chroot 전에 연 디렉터리 번호로도 못 나가요 */
    /* (43단계 점검) 루트 밖을 가리키는 번호로는 openat·fchdir 모두 EACCES예요(리눅스는 여기서 빠져나가요). */
    errno = 0;
    int esc = openat(outside_fd, "ferrox/edition", O_RDONLY);
    int e1 = errno;
    errno = 0;
    int esc2 = fchdir(outside_fd);
    if (!(esc == -1 && e1 == EACCES && esc2 == -1 && errno == EACCES))
        bad |= 64;
    chdir("/");
    if (mkdir("/sub", 0755) != 0 || chroot("/sub") != 0 || chdir("/..") != 0 || stat("/bin/busybox", &st) == 0)
        bad |= 16;                                 /* 안에서 한 번 더 chroot하면 그 밑으로 좁아져요 */
    int fd = open("/", O_RDONLY | O_DIRECTORY);
    if (fd < 0 || fchdir(fd) != 0 || !getcwd(cwd, sizeof cwd) || strcmp(cwd, "/") != 0)
        bad |= 32;
    _exit(bad);
}

int main(void) {
    char buf[512];
    struct stat st;
    if (geteuid() != 0) {
        printf("capk: run me as root\n");
        return 2;
    }
    system("rm -rf " R);
    if (mkdir(R, 0755) != 0) {
        perror("mkdir " R);
        return 2;
    }
    int root_fd = open(R, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    result("open the root directory (O_DIRECTORY)", root_fd >= 0, "open");

    /* 폴더 만들기: apk는 /lib/apk/db, /var/cache/misc, /etc/apk ... 를 *at로 하나씩 만들어요. */
    const char *dirs[] = {"bin", "lib", "lib/apk", "lib/apk/db", "etc", "etc/apk", "var", "var/cache", "var/cache/misc", "tmp", "dev", "usr"};
    int ok = 1;
    for (size_t i = 0; i < sizeof dirs / sizeof *dirs; i++)
        if (mkdirat(root_fd, dirs[i], 0755) != 0)
            ok = 0;
    fchmodat(root_fd, "tmp", 01777, 0);
    result("mkdirat a tree under the root fd", ok, "mkdirat");
    result("fchmodat sets the sticky bit (tmp 1777)", fstatat(root_fd, "tmp", &st, 0) == 0 && (st.st_mode & 07777) == 01777, "fstatat");

    /* 잠금: 같은 파일을 두 번 열면 두 번째 독점 잠금은 막혀요(EWOULDBLOCK). 닫으면 풀려요. */
    int lk = openat(root_fd, "lib/apk/db/lock", O_CREAT | O_RDWR | O_CLOEXEC, 0600);
    int lk2 = openat(root_fd, "lib/apk/db/lock", O_RDWR | O_CLOEXEC);
    result("flock LOCK_EX|LOCK_NB on lib/apk/db/lock", lk >= 0 && flock(lk, LOCK_EX | LOCK_NB) == 0, "flock");
    errno = 0;
    result("a second open of the lock gets EWOULDBLOCK", lk2 >= 0 && flock(lk2, LOCK_EX | LOCK_NB) == -1 && errno == EWOULDBLOCK, "flock 2");
    pid_t p = fork();
    if (p == 0) {
        int c = open(R "/lib/apk/db/lock", O_RDWR);
        _exit(flock(c, LOCK_SH | LOCK_NB) == -1 && errno == EWOULDBLOCK ? 0 : 1);
    }
    int status = 0;
    waitpid(p, &status, 0);
    result("another process is blocked too (LOCK_SH|LOCK_NB)", WIFEXITED(status) && WEXITSTATUS(status) == 0, "child");
    close(lk);
    result("closing the holder releases the lock", flock(lk2, LOCK_EX | LOCK_NB) == 0, "flock after close");
    flock(lk2, LOCK_UN);
    close(lk2);
    p = fork();
    if (p == 0) {                          /* 막힌 잠금을 기다리다(LOCK_EX), 가진 쪽이 끝나면 받아요. */
        int a = open(R "/lib/apk/db/lock", O_RDWR);
        flock(a, LOCK_EX);
        usleep(300000);
        _exit(0);
    }
    usleep(100000);
    int w = open(R "/lib/apk/db/lock", O_RDWR);
    struct timespec t0, t1;
    clock_gettime(CLOCK_MONOTONIC, &t0);
    int got = flock(w, LOCK_EX);
    clock_gettime(CLOCK_MONOTONIC, &t1);
    double waited = (t1.tv_sec - t0.tv_sec) + (t1.tv_nsec - t0.tv_nsec) / 1e9;
    waitpid(p, &status, 0);
    result("a blocking flock waits until the holder exits", got == 0 && waited > 0.05, "waited too little");
    close(w);

    /* 임시 이름으로 쓰고 권한·주인·시각을 맞춘 뒤 이름을 바꾸기(apk가 파일 하나를 까는 방법) */
    unsigned char rnd[8];
    result("getrandom for temporary names", getrandom(rnd, sizeof rnd, 0) == sizeof rnd, "getrandom");
    int fd = openat(root_fd, "etc/.apk.1234", O_CREAT | O_EXCL | O_WRONLY | O_CLOEXEC, 0600);
    ok = fd >= 0 && write(fd, "hello\n", 6) == 6;
    ok = ok && fchmod(fd, 0640) == 0 && fchown(fd, 1000, 1000) == 0;
    struct timespec times[2] = {{1700000000, 0}, {1600000000, 123000000}};
    ok = ok && futimens(fd, times) == 0;
    close(fd);
    result("write a temporary file, fchmod, fchown, futimens", ok, "write");
    ok = renameat(root_fd, "etc/.apk.1234", root_fd, "etc/motd") == 0;
    result("renameat puts it in place", ok, "renameat");
    ok = fstatat(root_fd, "etc/motd", &st, 0) == 0 && (st.st_mode & 07777) == 0640 && st.st_uid == 1000 &&
         st.st_gid == 1000 && st.st_mtim.tv_sec == 1600000000;
    result("fstatat sees the mode, owner and mtime", ok, "fstatat");
    ok = fchownat(root_fd, "etc/motd", 0, 0, 0) == 0 && fstatat(root_fd, "etc/motd", &st, 0) == 0 && st.st_uid == 0;
    result("fchownat back to root", ok, "fchownat");

    /* 링크 */
    ok = copy_file("/bin/busybox", root_fd, "bin/busybox") == 0;
    result("copy /bin/busybox into the root", ok, "copy");
    ok = symlinkat("busybox", root_fd, "bin/sh") == 0 && readlinkat(root_fd, "bin/sh", buf, sizeof buf) == 7 &&
         memcmp(buf, "busybox", 7) == 0;
    result("symlinkat and readlinkat (bin/sh -> busybox)", ok, "symlink");
    ok = fchownat(root_fd, "bin/sh", 1000, 1000, AT_SYMLINK_NOFOLLOW) == 0 && fstatat(root_fd, "bin/sh", &st, AT_SYMLINK_NOFOLLOW) == 0 &&
         st.st_uid == 1000 && fstatat(root_fd, "bin/busybox", &st, 0) == 0 && st.st_uid == 0;
    result("fchownat AT_SYMLINK_NOFOLLOW changes the link, not the target", ok, "lchown");
    ok = utimensat(root_fd, "bin/sh", times, AT_SYMLINK_NOFOLLOW) == 0;
    result("utimensat AT_SYMLINK_NOFOLLOW on a link", ok, "utimensat");
    ok = linkat(root_fd, "bin/busybox", root_fd, "bin/ash", 0) == 0 && fstatat(root_fd, "bin/busybox", &st, 0) == 0 && st.st_nlink == 2;
    result("linkat makes a hard link (nlink 2)", ok, "linkat");
    ok = mknodat(root_fd, "dev/fifo", S_IFIFO | 0600, 0) == 0 && fstatat(root_fd, "dev/fifo", &st, 0) == 0 && S_ISFIFO(st.st_mode);
    result("mknodat a FIFO", ok, "mknodat");
    ok = symlinkat("/../../../etc", root_fd, "esc") == 0;
    result("symlinkat an absolute link pointing up (for the escape test)", ok, "symlink esc");

    /* 패키지 목록: 쓰고 mmap으로 읽어요. */
    ok = write_at(root_fd, "lib/apk/db/installed", "P:busybox\nV:1.36.1-r0\n\n", 0644) == 0;
    fd = openat(root_fd, "lib/apk/db/installed", O_RDONLY);
    char *m = fd >= 0 ? mmap(NULL, 4096, PROT_READ, MAP_SHARED, fd, 0) : MAP_FAILED;
    ok = ok && m != MAP_FAILED && memcmp(m, "P:busybox", 9) == 0;
    if (m != MAP_FAILED)
        munmap(m, 4096);
    if (fd >= 0)
        close(fd);
    result("write the package database and read it with mmap", ok, "mmap");
    mode_t old = umask(022);
    result("umask", umask(old) == 022, "umask");

    /* unlinkat, rmdir */
    ok = mkdirat(root_fd, "usr/gone", 0755) == 0 && write_at(root_fd, "usr/gone/f", "x", 0644) == 0 &&
         unlinkat(root_fd, "usr/gone/f", 0) == 0 && unlinkat(root_fd, "usr/gone", AT_REMOVEDIR) == 0 &&
         fstatat(root_fd, "usr/gone", &st, 0) != 0;
    result("unlinkat a file and AT_REMOVEDIR a directory", ok, "unlinkat");

    /* chroot: 루트만, 자식에서. 부모는 /proc/PID/root와 cwd를 봐요. */
    int outside = open("/etc", O_RDONLY | O_DIRECTORY);
    int r1[2], r2[2];
    pipe(r1);
    pipe(r2);
    p = fork();
    if (p == 0) {
        close(r1[0]);
        close(r2[1]);
        chrooted_child(root_fd, outside, r1[1], r2[0]);
    }
    close(r1[1]);
    close(r2[0]);
    char c;
    ok = read(r1[0], &c, 1) == 1;
    char path[64];
    snprintf(path, sizeof path, "/proc/%d/root", p);
    ssize_t n = readlink(path, buf, sizeof buf - 1);
    if (n >= 0)
        buf[n] = 0;
    result("/proc/PID/root shows the new root to a process outside", ok && n > 0 && strcmp(buf, R) == 0, n > 0 ? buf : "readlink");
    snprintf(path, sizeof path, "/proc/%d/cwd", p);
    n = readlink(path, buf, sizeof buf - 1);
    if (n >= 0)
        buf[n] = 0;
    result("/proc/PID/cwd is the new root after chroot", n > 0 && strcmp(buf, R) == 0, n > 0 ? buf : "readlink");
    write(r2[1], "g", 1);
    waitpid(p, &status, 0);
    int bits = WIFEXITED(status) ? WEXITSTATUS(status) : 255;
    if (bits >= 200)
        bits = 255;
    result("chroot: getcwd is / afterwards", bits != 255 && !(bits & 1), "getcwd");
    result("chroot: \"..\" stops at the new root", bits != 255 && !(bits & 2), "dotdot");
    result("chroot: an absolute symlink stays inside", bits != 255 && !(bits & 4), "symlink");
    result("chroot: a directory fd opened before chroot does not lead outside", bits != 255 && !(bits & 8), "old fd");
    result("chroot: a nested chroot narrows the root", bits != 255 && !(bits & 16), "nested");
    result("chroot: fchdir to / inside and getcwd", bits != 255 && !(bits & 32), "fchdir");
    result("chroot: openat and fchdir through a dir fd outside the root give EACCES", bits != 255 && !(bits & 64), "EACCES");

    /* (43단계 점검) chroot 전에 연 번호가 새 루트 안이면, fstat·openat·fchdir가 모두 같은 디렉터리를 봐요. */
    int inside = open(R "/lib/apk/db", O_RDONLY | O_DIRECTORY);
    p = fork();
    if (p == 0) {
        if (chroot(R) != 0 || chdir("/") != 0)
            _exit(2);
        struct stat a, b;
        int f = openat(inside, "installed", O_RDONLY);
        if (f < 0 || fstat(inside, &a) != 0 || stat("/lib/apk/db", &b) != 0 || a.st_ino != b.st_ino)
            _exit(3);
        if (fstat(f, &a) != 0 || stat("/lib/apk/db/installed", &b) != 0 || a.st_ino != b.st_ino)
            _exit(4);
        if (fchdir(inside) != 0 || !getcwd(buf, sizeof buf) || strcmp(buf, "/lib/apk/db") != 0)
            _exit(5);
        _exit(0);
    }
    waitpid(p, &status, 0);
    result("a dir fd opened before chroot inside the new root: fstat, openat and fchdir agree",
           WIFEXITED(status) && WEXITSTATUS(status) == 0, "child");
    close(inside);

    /* (43단계 점검) chroot 안에서 연 "/"를 밖으로 보내면(SCM_RIGHTS) 받은 쪽에는 진짜 그 디렉터리예요. */
    int sv[2];
    ok = socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0;
    p = fork();
    if (p == 0) {
        close(sv[0]);
        if (chroot(R) != 0)
            _exit(2);
        int d = open("/", O_RDONLY | O_DIRECTORY);
        char cbuf[CMSG_SPACE(sizeof(int))];
        memset(cbuf, 0, sizeof cbuf);
        char one = 'x';
        struct iovec io = {&one, 1};
        struct msghdr mh = {0};
        mh.msg_iov = &io;
        mh.msg_iovlen = 1;
        mh.msg_control = cbuf;
        mh.msg_controllen = sizeof cbuf;
        struct cmsghdr *cm = CMSG_FIRSTHDR(&mh);
        cm->cmsg_level = SOL_SOCKET;
        cm->cmsg_type = SCM_RIGHTS;
        cm->cmsg_len = CMSG_LEN(sizeof(int));
        memcpy(CMSG_DATA(cm), &d, sizeof(int));
        _exit(sendmsg(sv[1], &mh, 0) == 1 ? 0 : 3);
    }
    close(sv[1]);
    int passed = -1;
    {
        char cbuf[CMSG_SPACE(sizeof(int))];
        char one;
        struct iovec io = {&one, 1};
        struct msghdr mh = {0};
        mh.msg_iov = &io;
        mh.msg_iovlen = 1;
        mh.msg_control = cbuf;
        mh.msg_controllen = sizeof cbuf;
        if (recvmsg(sv[0], &mh, 0) == 1) {
            struct cmsghdr *cm = CMSG_FIRSTHDR(&mh);
            if (cm && cm->cmsg_type == SCM_RIGHTS)
                memcpy(&passed, CMSG_DATA(cm), sizeof(int));
        }
    }
    waitpid(p, &status, 0);
    struct stat rst;
    int via = passed >= 0 ? openat(passed, "lib/apk/db/installed", O_RDONLY) : -1;
    int out_of = passed >= 0 ? openat(passed, "etc/ferrox/edition", O_RDONLY) : 0;
    ok = ok && passed >= 0 && fstat(passed, &st) == 0 && stat(R, &rst) == 0 && st.st_ino == rst.st_ino && via >= 0 && out_of < 0;
    result("a \"/\" fd sent out of a chroot (SCM_RIGHTS) is the real chroot directory for the receiver", ok, "scm_rights");
    if (via >= 0)
        close(via);
    if (passed >= 0)
        close(passed);
    close(sv[0]);

    /* (43단계 점검) 공유 잠금을 쥔 둘이 함께 독점으로 바꿔도 서로 기다리지 않아요(바꾸다 막히면 쥔 것을 내려놓아요). */
    int ra[2], ga[2];
    pipe(ra);
    pipe(ga);
    pid_t kids[2];
    for (int i = 0; i < 2; i++) {
        kids[i] = fork();
        if (kids[i] == 0) {
            alarm(10);
            int f = open(R "/lib/apk/db/lock", O_RDWR);
            if (f < 0 || flock(f, LOCK_SH) != 0)
                _exit(2);
            char x = 'r';
            write(ra[1], &x, 1);
            read(ga[0], &x, 1);
            if (flock(f, LOCK_EX) != 0)
                _exit(3);
            usleep(100000);
            _exit(0);
        }
    }
    char two[2];
    ok = read(ra[0], two, 1) == 1 && read(ra[0], two + 1, 1) == 1;
    write(ga[1], "gg", 2);
    for (int i = 0; i < 2; i++) {
        waitpid(kids[i], &status, 0);
        ok = ok && WIFEXITED(status) && WEXITSTATUS(status) == 0;
    }
    result("two processes holding LOCK_SH both upgrade to LOCK_EX without a deadlock", ok, "upgrade");
    close(ra[0]); close(ra[1]); close(ga[0]); close(ga[1]);

    /* (43단계 점검) 잘못된 op는 파일이든 파이프든 EINVAL */
    int lkx = open(R "/lib/apk/db/lock", O_RDWR);
    int pp[2];
    pipe(pp);
    errno = 0;
    int r1e = flock(lkx, 99), e_1 = errno;
    errno = 0;
    int r2e = flock(pp[0], 99), e_2 = errno;
    result("flock with a bad op is EINVAL (file and pipe)", r1e == -1 && e_1 == EINVAL && r2e == -1 && e_2 == EINVAL, "op 99");
    close(lkx); close(pp[0]); close(pp[1]);

    /* (43단계 점검) chroot 안에서는 정책을 못 붙여요(EPERM). /proc는 밖에서 붙여 줘요(안에서는 mount가 막혀요). */
    mkdirat(root_fd, "proc", 0555);
    ok = mount("proc", R "/proc", "proc", 0, NULL) == 0;
    p = fork();
    if (p == 0) {
        if (chroot(R) != 0 || chdir("/") != 0)
            _exit(2);
        int f = open("/proc/self/policy", O_WRONLY);
        if (f < 0)
            _exit(3);
        const char *pol = "name capk\nread /\n";
        errno = 0;
        _exit(write(f, pol, strlen(pol)) == -1 && errno == EPERM ? 0 : 4);
    }
    waitpid(p, &status, 0);
    result("a process inside chroot cannot take a policy (EPERM)", ok && WIFEXITED(status) && WEXITSTATUS(status) == 0, "policy");

    /* (43단계 점검) 밖에서 본 /proc/PID/fd/N과 exe는 진짜 경로예요. */
    p = fork();
    if (p == 0) {
        if (chroot(R) != 0 || chdir("/") != 0)
            _exit(2);
        int f = open("/lib/apk/db/installed", O_RDONLY);
        if (f < 0 || dup2(f, 7) != 7)
            _exit(3);
        char *argv[] = {"busybox", "sleep", "3", NULL};
        char *envp[] = {NULL};
        execve("/bin/busybox", argv, envp);
        _exit(4);
    }
    char want_exe[128], fdl[160], exel[160];
    snprintf(want_exe, sizeof want_exe, "%s/bin/busybox", R);
    fdl[0] = exel[0] = 0;
    for (int i = 0; i < 50; i++) {
        usleep(50000);
        snprintf(path, sizeof path, "/proc/%d/exe", p);
        n = readlink(path, exel, sizeof exel - 1);
        exel[n > 0 ? n : 0] = 0;
        if (strcmp(exel, want_exe) == 0)
            break;
    }
    snprintf(path, sizeof path, "/proc/%d/fd/7", p);
    n = readlink(path, fdl, sizeof fdl - 1);
    fdl[n > 0 ? n : 0] = 0;
    result("from outside, /proc/PID/fd/N shows the real path of a chrooted process's file",
           strcmp(fdl, R "/lib/apk/db/installed") == 0, fdl);
    result("from outside, /proc/PID/exe shows the real path", strcmp(exel, want_exe) == 0, exel);
    kill(p, SIGKILL);
    waitpid(p, &status, 0);
    umount2(R "/proc", 0);

    /* (43단계 점검) 알파인 패키지는 모두 동적 링크예요. 새 루트 안의 musl 로더로 동적 프로그램이 돌아요. */
    if (access("/bin/cdynamic", X_OK) == 0 && access("/lib/ld-musl-x86_64.so.1", R_OK) == 0) {
        ok = copy_file("/lib/ld-musl-x86_64.so.1", root_fd, "lib/ld-musl-x86_64.so.1") == 0 &&
             copy_file("/bin/cdynamic", root_fd, "bin/cdynamic") == 0;
        p = fork();
        if (p == 0) {
            if (chroot(R) != 0 || chdir("/") != 0)
                _exit(120);
            int o = open("/tmp/dyn.out", O_CREAT | O_WRONLY | O_TRUNC, 0644);
            dup2(o, 1);
            char *argv[] = {"cdynamic", NULL};
            char *envp[] = {NULL};
            execve("/bin/cdynamic", argv, envp);
            _exit(121);
        }
        waitpid(p, &status, 0);
        buf[0] = 0;
        ok = ok && WIFEXITED(status) && WEXITSTATUS(status) == 0 && read_file(R "/tmp/dyn.out", buf, sizeof buf) > 0 &&
             strstr(buf, "dynamic linking works") != NULL;
        result("a dynamically linked program runs inside the chroot with the root's own /lib/ld-musl-x86_64.so.1", ok, buf);
    } else {
        printf("skip dynamic program inside chroot: /bin/cdynamic or the musl loader is not in this image\n");
    }

    /* 설치 스크립트: fchdir(root_fd); chroot("."); execve(스크립트) — 스크립트는 새 루트의 /bin/sh로 돌아요. */
    ok = write_at(root_fd, "var/cache/misc/busybox.post-install",
                  "#!/bin/sh\necho \"script $1 $(pwd) $(busybox ls /lib/apk/db | busybox head -n 1)\" > /tmp/script.out\n", 0755) == 0;
    p = fork();
    if (p == 0) {
        if (fchdir(root_fd) != 0 || chroot(".") != 0)
            _exit(120);
        char *argv[] = {"busybox.post-install", "1.36.1-r0", NULL};
        char *envp[] = {"PATH=/bin", NULL};
        execve("/var/cache/misc/busybox.post-install", argv, envp);
        _exit(121);
    }
    waitpid(p, &status, 0);
    ok = ok && WIFEXITED(status) && WEXITSTATUS(status) == 0 && read_file(R "/tmp/script.out", buf, sizeof buf) > 0 &&
         strcmp(buf, "script 1.36.1-r0 / installed\n") == 0;
    result("an install script runs inside the root with its /bin/sh", ok, buf);

    /* 일반 사용자는 chroot 못 해요. */
    p = fork();
    if (p == 0) {
        if (setgid(1000) != 0 || setuid(1000) != 0)
            _exit(2);
        _exit(chroot(R) == -1 && errno == EPERM ? 0 : 1);
    }
    waitpid(p, &status, 0);
    result("a normal user gets EPERM from chroot", WIFEXITED(status) && WEXITSTATUS(status) == 0, "child");

    /* chroot 안에서는 mount 못 해요. */
    p = fork();
    if (p == 0) {
        if (chroot(R) != 0)
            _exit(2);
        _exit(system("/bin/busybox mount -t tmpfs none /tmp 2>/dev/null") != 0 ? 0 : 1);
    }
    waitpid(p, &status, 0);
    result("mount is refused inside a chroot", WIFEXITED(status) && WEXITSTATUS(status) == 0, "child");

    printf("capk: %d ok, %d failed\n", oks, fails);
    return fails ? 1 : 0;
}
