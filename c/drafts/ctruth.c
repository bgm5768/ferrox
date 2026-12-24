/* ctruth: "성공"이라고 답하던 시스템 호출이 정말 그 일을 하는지 보는 시험 (46단계)
 *
 *   ctruth             모두
 *   ctruth 이름 ...    그 묶음만: io mount umount exec mem sync fd pgrp fsid sock cpu clock wait futex
 *
 * (WIP) 아직 초안이에요. 빌드에도 시험에도 이어지지 않았고, 커널 쪽은 고치지 않아서 지금 커널에서는 많이 떨어져요.
 * root로 실행해요. 진짜 리눅스에서도 돌아요(마운트 묶음은 자기 마운트 이름 공간에서 해요). */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/fsuid.h>
#include <sys/mman.h>
#include <sys/mount.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/statfs.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/uio.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#ifndef MS_NOSYMFOLLOW
#define MS_NOSYMFOLLOW 256
#endif
#define RWF_HIPRI_ 1
#define RWF_DSYNC_ 2
#define RWF_SYNC_ 4
#define RWF_NOWAIT_ 8
#define RWF_APPEND_ 0x10
#define MNT_EXPIRE_ 4
#define UMOUNT_NOFOLLOW_ 8
#define CLOSE_RANGE_UNSHARE_ 2

#define FAILS(call, e) ((call) == -1 && errno == (e))
#define DIR_ "/tmp/ct46"
static int good, bad;
static char self[256];

static void ok(const char *name, int yes, const char *fmt, ...) {
    int e = errno;
    if (yes) {
        good++;
        printf("ok %s\n", name);
    } else {
        bad++;
        printf("FAIL %s ", name);
        va_list ap;
        va_start(ap, fmt);
        vprintf(fmt, ap);
        va_end(ap);
        printf(" (errno %d %s)\n", e, strerror(e));
    }
    fflush(stdout);
    errno = 0;
}
#define T(name, cond) (errno = 0, ok(name, (cond), "%s", #cond))

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

/* f를 자식에서(uid가 0이 아니면 그 사용자로) 돌리고 끝난 코드를 줘요. 시그널로 끝나면 128 + 번호, 안 끝나면 -1 */
static int child(int uid, int (*f)(void)) {
    int st;
    fflush(stdout);
    pid_t c = fork();
    if (c == 0) {
        if (uid && (setgid(uid) || setuid(uid))) _exit(99);
        _exit(f());
    }
    for (int i = 0; i < 1000; i++) {
        if (waitpid(c, &st, WNOHANG) == c) return WIFEXITED(st) ? WEXITSTATUS(st) : 128 + WTERMSIG(st);
        usleep(10000);
    }
    kill(c, SIGKILL);
    waitpid(c, &st, 0);
    return -1;
}

static void put(const char *path, const char *text) {
    int fd = open(path, O_CREAT | O_TRUNC | O_WRONLY, 0644);
    if (fd < 0) return;
    if (write(fd, text, strlen(text)) < 0) perror(path);
    close(fd);
}

static const char *get(const char *path) {
    static char b[256];
    int fd = open(path, O_RDONLY);
    ssize_t n = fd < 0 ? -1 : read(fd, b, sizeof b - 1);
    if (fd >= 0) close(fd);
    b[n < 0 ? 0 : n] = 0;
    return b;
}

static int copy(const char *from, const char *to, int mode) {
    static char b[65536];
    int in = open(from, O_RDONLY), out = open(to, O_CREAT | O_TRUNC | O_WRONLY, 0755);
    ssize_t n;
    while (in >= 0 && out >= 0 && (n = read(in, b, sizeof b)) > 0)
        if (write(out, b, n) != n) break;
    close(in);
    close(out);
    return chmod(to, mode);
}

/* ---- io: preadv2/pwritev2 깃발 ---- */

static ssize_t pwv2(int fd, const void *p, size_t n, off_t at, int flags) {
    struct iovec v = {(void *)p, n};
    return syscall(SYS_pwritev2, fd, &v, 1, (long)at, 0L, flags);
}
static ssize_t prv2(int fd, void *p, size_t n, off_t at, int flags) {
    struct iovec v = {p, n};
    return syscall(SYS_preadv2, fd, &v, 1, (long)at, 0L, flags);
}

static void t_io(void) {
    char b[16];
    const char *f = DIR_ "/io";
    put(f, "hello");
    int fd = open(f, O_RDWR);
    ssize_t n = pwv2(fd, "XY", 2, 0, RWF_APPEND_);
    ok("pwritev2_append_goes_to_end", n == 2 && !strcmp(get(f), "helloXY"), "%zd, file is %s", n, get(f));
    ok("pwritev2_append_keeps_position", lseek(fd, 0, SEEK_CUR) == 0, "position %ld", (long)lseek(fd, 0, SEEK_CUR));
    lseek(fd, 1, SEEK_SET);
    n = pwv2(fd, "Z", 1, -1, RWF_APPEND_);
    ok("pwritev2_append_at_position", n == 1 && !strcmp(get(f), "helloXYZ") && lseek(fd, 0, SEEK_CUR) == 8, "%zd, file is %s, position %ld", n, get(f),
       (long)lseek(fd, 0, SEEK_CUR));
    T("pwritev2_sync_flags", pwv2(fd, "h", 1, 0, RWF_DSYNC_) == 1 && pwv2(fd, "h", 1, 0, RWF_SYNC_) == 1);
    T("pwritev2_unknown_flag", FAILS(pwv2(fd, "h", 1, 0, 0x4000), EOPNOTSUPP));
    close(fd);
    /* O_APPEND로 연 파일은 pwrite도 끝에 써요(리눅스가 이래요). */
    put(f, "abc");
    fd = open(f, O_WRONLY | O_APPEND);
    n = pwrite(fd, "D", 1, 0);
    ok("pwrite_on_append_file", n == 1 && !strcmp(get(f), "abcD"), "%zd, file is %s", n, get(f));
    close(fd);
    /* 기다려야 하는 자리에서 RWF_NOWAIT는 멈추지 않아요: EAGAIN이거나, 못 한다고(EOPNOTSUPP) 해요. */
    int p[2];
    if (pipe(p)) return;
    alarm(5);
    n = prv2(p[0], b, 1, -1, RWF_NOWAIT_);
    alarm(0);
    ok("preadv2_nowait_does_not_wait", n == -1 && (errno == EAGAIN || errno == EOPNOTSUPP), "%zd", n);
    close(p[0]);
    close(p[1]);
}

/* ---- mount: 옵션을 지키나요? ---- */

static int has_opt(const char *at, const char *want) {
    char line[512], src[128], dir[128], type[64], opts[256];
    int hit = 0;
    FILE *f = fopen("/proc/self/mounts", "r");
    while (f && fgets(line, sizeof line, f)) {
        if (sscanf(line, "%127s %127s %63s %255s", src, dir, type, opts) != 4 || strcmp(dir, at)) continue;
        char *save, *o = strtok_r(opts, ",", &save);
        for (hit = 0; o; o = strtok_r(NULL, ",", &save))
            if (!strcmp(o, want)) hit = 1;
    }
    if (f) fclose(f);
    return hit;
}

static const char *prog;
static int run_prog(void) {
    execl(prog, prog, "--euid", NULL);
    return errno == EACCES ? 77 : 78;
}

static long fsflags(const char *at) {
    struct statfs s;
    return statfs(at, &s) ? -1 : (long)s.f_flags;
}

static int fill(const char *path, int kib) {
    static char k[1024];
    int fd = open(path, O_CREAT | O_TRUNC | O_WRONLY, 0644), n = 0;
    while (n < kib && write(fd, k, sizeof k) == sizeof k) n++;
    int e = errno;
    close(fd);
    errno = e;
    return n;
}

static void t_mount(void) {
    const char *a = DIR_ "/a", *b = DIR_ "/b", *c = DIR_ "/c";
    mkdir(a, 0755);
    mkdir(b, 0755);
    mkdir(c, 0755);
    int fd;

    /* nosuid */
    T("mount_nosuid", mount("t46", a, "tmpfs", MS_NOSUID, "mode=755") == 0);
    copy(self, DIR_ "/a/prog", 04755);
    prog = DIR_ "/a/prog";
    int r = child(1000, run_prog);
    ok("nosuid_ignores_the_setuid_bit", r == 1, "exit %d (0 = became root, 1 = stayed)", r);
    ok("nosuid_shown", has_opt(a, "nosuid") && (fsflags(a) & 2), "f_flags %lx", fsflags(a));
    T("remount_suid", mount(NULL, a, NULL, MS_REMOUNT | MS_BIND, NULL) == 0);
    r = child(1000, run_prog);
    ok("remount_brings_setuid_back", r == 0 && !has_opt(a, "nosuid"), "exit %d", r);

    /* noexec */
    T("remount_noexec", mount(NULL, a, NULL, MS_REMOUNT | MS_BIND | MS_NOEXEC, NULL) == 0);
    r = child(0, run_prog);
    ok("noexec_execve", r == 77, "exit %d", r);
    ok("noexec_shown", has_opt(a, "noexec") && (fsflags(a) & 8), "f_flags %lx", fsflags(a));
    fd = open(prog, O_RDONLY);
    T("noexec_mmap_exec", mmap(NULL, 4096, PROT_READ | PROT_EXEC, MAP_PRIVATE, fd, 0) == MAP_FAILED && errno == EPERM);
    void *m = mmap(NULL, 4096, PROT_READ, MAP_PRIVATE, fd, 0);
    T("noexec_mprotect_exec", m != MAP_FAILED && FAILS(mprotect(m, 4096, PROT_READ | PROT_EXEC), EACCES));
    munmap(m, 4096);
    close(fd);
    T("remount_exec", mount(NULL, a, NULL, MS_REMOUNT | MS_BIND, NULL) == 0);
    r = child(0, run_prog);
    ok("remount_brings_exec_back", r == 0, "exit %d", r);

    /* nodev: /dev를 다른 자리에 붙여서 봐요. */
    T("bind_dev", mount("/dev", b, NULL, MS_BIND, NULL) == 0);
    T("remount_nodev", mount(NULL, b, NULL, MS_REMOUNT | MS_BIND | MS_NODEV, NULL) == 0);
    T("nodev_open", FAILS(open(DIR_ "/b/null", O_RDWR), EACCES));
    ok("nodev_shown", has_opt(b, "nodev") && (fsflags(b) & 4), "f_flags %lx", fsflags(b));
    T("nodev_other_mount_still_opens", (fd = open("/dev/null", O_RDWR)) >= 0);
    close(fd);
    T("umount_dev", umount(b) == 0);

    /* 마운트 하나만 읽기 전용: 원래 자리는 그대로 쓸 수 있어요. */
    put(DIR_ "/a/f", "x");
    T("bind", mount(a, b, NULL, MS_BIND, NULL) == 0);
    fd = open(DIR_ "/b/f", O_WRONLY);
    T("bind_ro_with_a_writer_is_busy", FAILS(mount(NULL, b, NULL, MS_REMOUNT | MS_BIND | MS_RDONLY, NULL), EBUSY));
    close(fd);
    T("bind_ro", mount(NULL, b, NULL, MS_REMOUNT | MS_BIND | MS_RDONLY, NULL) == 0);
    T("bind_ro_create", FAILS(open(DIR_ "/b/new", O_CREAT | O_WRONLY, 0644), EROFS));
    T("bind_ro_open_write", FAILS(open(DIR_ "/b/f", O_WRONLY), EROFS));
    T("bind_ro_mkdir", FAILS(mkdir(DIR_ "/b/d", 0755), EROFS));
    T("bind_ro_unlink", FAILS(unlink(DIR_ "/b/f"), EROFS));
    T("bind_ro_rename", FAILS(rename(DIR_ "/b/f", DIR_ "/b/g"), EROFS));
    T("bind_ro_link", FAILS(link(DIR_ "/b/f", DIR_ "/b/g"), EROFS));
    T("bind_ro_symlink", FAILS(symlink("f", DIR_ "/b/g"), EROFS));
    T("bind_ro_truncate", FAILS(truncate(DIR_ "/b/f", 0), EROFS));
    T("bind_ro_chmod", FAILS(chmod(DIR_ "/b/f", 0600), EROFS));
    T("bind_ro_chown", FAILS(chown(DIR_ "/b/f", 1, 1), EROFS));
    T("bind_ro_utimes", FAILS(utimensat(AT_FDCWD, DIR_ "/b/f", NULL, 0), EROFS));
    T("bind_ro_access", FAILS(access(DIR_ "/b/f", W_OK), EROFS));
    fd = open(DIR_ "/b/f", O_RDONLY);
    T("bind_ro_fchmod", FAILS(fchmod(fd, 0600), EROFS));
    close(fd);
    T("bind_ro_mkdir_existing", FAILS(mkdir(DIR_ "/b/.", 0755), EEXIST));
    ok("bind_ro_shown", has_opt(b, "ro") && !has_opt(a, "ro") && (fsflags(b) & 1) && !(fsflags(a) & 1), "b %lx a %lx", fsflags(b), fsflags(a));
    T("bind_ro_original_writes", (fd = open(DIR_ "/a/f", O_WRONLY)) >= 0);
    close(fd);
    T("rename_across_mounts", FAILS(rename(DIR_ "/a/f", DIR_ "/c/f"), EXDEV));
    T("umount_bind", umount(b) == 0 && umount(a) == 0);

    /* tmpfs size=, nr_inodes=, 읽기 전용 */
    T("tmpfs_size", mount("t46", a, "tmpfs", 0, "size=1m,mode=755") == 0);
    int k = fill(DIR_ "/a/big", 2048);
    ok("tmpfs_size_enforced", k == 1024 && errno == ENOSPC, "wrote %d KiB", k);
    struct statfs s;
    ok("tmpfs_size_in_statfs", statfs(a, &s) == 0 && s.f_blocks * s.f_bsize == 1 << 20 && s.f_bfree == 0, "%ld blocks of %ld, %ld free",
       (long)s.f_blocks, (long)s.f_bsize, (long)s.f_bfree);
    T("tmpfs_remount_too_small", FAILS(mount(NULL, a, NULL, MS_REMOUNT, "size=512k"), EINVAL));
    T("tmpfs_remount_bigger", mount(NULL, a, NULL, MS_REMOUNT, "size=3m") == 0);
    k = fill(DIR_ "/a/big", 2048);
    ok("tmpfs_bigger_enforced", k == 2048, "wrote %d KiB", k);
    unlink(DIR_ "/a/big");
    k = fill(DIR_ "/a/big", 4096);
    ok("tmpfs_space_comes_back", k == 3072, "wrote %d KiB", k);
    T("tmpfs_unknown_option", FAILS(mount("t46", b, "tmpfs", 0, "nosuchoption46=1"), EINVAL));
    T("tmpfs_bad_size", FAILS(mount("t46", b, "tmpfs", 0, "size=abc"), EINVAL));
    T("tmpfs_inodes", mount("t46", b, "tmpfs", 0, "nr_inodes=4") == 0);
    k = 0;
    for (char p[64]; k < 10; k++) {
        snprintf(p, sizeof p, DIR_ "/b/%d", k);
        if ((fd = open(p, O_CREAT | O_WRONLY, 0644)) < 0) break;
        close(fd);
    }
    ok("tmpfs_inodes_enforced", k == 3 && errno == ENOSPC, "made %d files", k);
    umount(b);
    T("tmpfs_ro", mount("t46", b, "tmpfs", MS_RDONLY, NULL) == 0);
    T("tmpfs_ro_create", FAILS(open(DIR_ "/b/x", O_CREAT | O_WRONLY, 0644), EROFS) && has_opt(b, "ro"));
    T("tmpfs_remount_rw", mount(NULL, b, NULL, MS_REMOUNT, NULL) == 0 && (fd = open(DIR_ "/b/x", O_CREAT | O_WRONLY, 0644)) >= 0);
    T("tmpfs_remount_ro_busy", FAILS(mount(NULL, b, NULL, MS_REMOUNT | MS_RDONLY, NULL), EBUSY));
    close(fd);
    T("tmpfs_remount_ro", mount(NULL, b, NULL, MS_REMOUNT | MS_RDONLY, NULL) == 0 && FAILS(unlink(DIR_ "/b/x"), EROFS));
    umount(b);

    /* proc, sysfs, devtmpfs의 ro */
    T("proc_ro", mount("p46", b, "proc", MS_RDONLY, NULL) == 0 && has_opt(b, "ro"));
    T("proc_ro_open_write", FAILS(open(DIR_ "/b/self/oom_score_adj", O_WRONLY), EROFS));
    T("proc_ro_other_mount_writes", (fd = open("/proc/self/oom_score_adj", O_WRONLY)) >= 0);
    close(fd);
    umount(b);
    T("dev_ro", mount("/dev", b, NULL, MS_BIND, NULL) == 0 && mount(NULL, b, NULL, MS_REMOUNT | MS_BIND | MS_RDONLY, NULL) == 0);
    T("dev_ro_create", FAILS(open(DIR_ "/b/x46", O_CREAT | O_WRONLY, 0644), EROFS));
    T("dev_ro_devices_still_write", (fd = open(DIR_ "/b/null", O_WRONLY)) >= 0 && write(fd, "x", 1) == 1);
    close(fd);
    umount(b);

    /* bind는 그 마운트만, rbind는 하위 마운트까지 */
    mkdir(DIR_ "/a/sub", 0755);
    T("sub_mount", mount("t46s", DIR_ "/a/sub", "tmpfs", 0, NULL) == 0);
    put(DIR_ "/a/sub/deep", "deep");
    T("bind_leaves_submounts_out", mount(a, b, NULL, MS_BIND, NULL) == 0 && access(DIR_ "/b/sub", F_OK) == 0 && access(DIR_ "/b/sub/deep", F_OK));
    T("rbind_takes_submounts", mount(a, c, NULL, MS_BIND | MS_REC, NULL) == 0 && !strcmp(get(DIR_ "/c/sub/deep"), "deep"));
    T("rbind_listed", has_opt(DIR_ "/c/sub", "rw"));
    T("rbind_umount_busy_then_detach", FAILS(umount(c), EBUSY) && umount2(c, MNT_DETACH) == 0 && !has_opt(DIR_ "/c/sub", "rw"));
    T("rbind_original_stays", !strcmp(get(DIR_ "/a/sub/deep"), "deep"));
    umount(b);
    umount(DIR_ "/a/sub");

    /* nosymfollow */
    symlink("big", DIR_ "/a/ln");
    T("nosymfollow", mount(NULL, a, NULL, MS_REMOUNT | MS_BIND | MS_NOSYMFOLLOW, NULL) == 0 && FAILS(open(DIR_ "/a/ln", O_RDONLY), ELOOP));
    umount(a);
}

/* ---- umount2 ---- */

static void t_umount(void) {
    const char *a = DIR_ "/a", *l = DIR_ "/link";
    mkdir(a, 0755);
    symlink(a, l);
    mount("t46", a, "tmpfs", 0, NULL);
    put(DIR_ "/a/f", "x");
    T("umount_nofollow_link", FAILS(umount2(l, UMOUNT_NOFOLLOW_), EINVAL) && access(DIR_ "/a/f", F_OK) == 0);
    T("umount_expire_with_detach", FAILS(umount2(a, MNT_EXPIRE_ | MNT_DETACH), EINVAL));
    T("umount_expire_first", FAILS(umount2(a, MNT_EXPIRE_), EAGAIN) && has_opt(a, "rw"));
    T("umount_expire_used_between", access(DIR_ "/a/f", F_OK) == 0 && FAILS(umount2(a, MNT_EXPIRE_), EAGAIN));
    T("umount_expire_second", umount2(a, MNT_EXPIRE_) == 0 && access(DIR_ "/a/f", F_OK));
    mount("t46", a, "tmpfs", 0, NULL);
    T("umount_through_link", umount2(l, 0) == 0);
    unlink(l);
}

/* ---- exec: execveat ---- */

static int execveat_flags;
static int run_link(void) {
    char *argv[] = {"ctruth", "--euid", NULL}, *envp[] = {NULL};
    syscall(SYS_execveat, AT_FDCWD, DIR_ "/exe", argv, envp, execveat_flags);
    return errno == ELOOP ? 71 : errno == EINVAL ? 72 : 73;
}

static void t_exec(void) {
    symlink(self, DIR_ "/exe");
    execveat_flags = 0;
    int r = child(0, run_link);
    ok("execveat_follows_link", r == 0, "exit %d", r);
    execveat_flags = AT_SYMLINK_NOFOLLOW;
    r = child(0, run_link);
    ok("execveat_nofollow_link", r == 71, "exit %d (71 ELOOP)", r);
    execveat_flags = 0x4000;
    r = child(0, run_link);
    ok("execveat_unknown_flag", r == 72, "exit %d (72 EINVAL)", r);
    unlink(DIR_ "/exe");
}

/* ---- mem ---- */

static int perms_of(void *p) {
    char line[256], w = 0;
    unsigned long s, e;
    FILE *f = fopen("/proc/self/maps", "r");
    while (f && fgets(line, sizeof line, f))
        if (sscanf(line, "%lx-%lx %*c%c", &s, &e, &w) == 3 && s <= (unsigned long)p && (unsigned long)p < e) break;
        else w = 0;
    if (f) fclose(f);
    return w;
}

static void t_mem(void) {
    char *m = mmap(NULL, 3 * 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    m[0] = m[8192] = 1;
    munmap(m + 4096, 4096);
    T("mprotect_hole", FAILS(mprotect(m, 3 * 4096, PROT_READ), ENOMEM));
    ok("mprotect_hole_changes_the_front_only", perms_of(m) == '-' && perms_of(m + 8192) == 'w', "front %c, back %c", perms_of(m), perms_of(m + 8192));
    T("mprotect_unmapped_start", FAILS(mprotect(m + 4096, 4096, PROT_READ), ENOMEM));
    T("mprotect_whole", mprotect(m, 4096, PROT_READ | PROT_WRITE) == 0);
    T("mlock_mapped", mlock(m, 4096) == 0 && munlock(m, 4096) == 0);
    T("mlock_hole", FAILS(mlock(m, 3 * 4096), ENOMEM));
    T("munlock_hole", FAILS(munlock(m + 4096, 4096), ENOMEM));
    T("mlock2_hole", FAILS(syscall(SYS_mlock2, m, 3 * 4096, 1), ENOMEM));
    T("mlock2_unknown_flag", FAILS(syscall(SYS_mlock2, m, 4096, 2), EINVAL));
    T("mlockall_flags", FAILS(mlockall(0), EINVAL) && FAILS(mlockall(8), EINVAL) && FAILS(mlockall(4), EINVAL));
}

/* ---- sync ---- */

static void t_sync(void) {
    int p[2], sv[2];
    if (pipe(p) || socketpair(AF_UNIX, SOCK_STREAM, 0, sv)) return;
    T("fsync_bad_fd", FAILS(fsync(-1), EBADF) && FAILS(fsync(60), EBADF) && FAILS(fdatasync(60), EBADF));
    T("fsync_pipe", FAILS(fsync(p[0]), EINVAL) && FAILS(fdatasync(p[1]), EINVAL));
    T("fsync_socket", FAILS(fsync(sv[0]), EINVAL));
    T("syncfs_bad_fd", FAILS(syncfs(60), EBADF));
    T("syncfs_pipe", syncfs(p[0]) == 0);
    int fd = open(DIR_ "/s", O_CREAT | O_WRONLY, 0644), d = open(DIR_, O_RDONLY | O_DIRECTORY);
    T("fsync_file_and_dir", fsync(fd) == 0 && fdatasync(fd) == 0 && fsync(d) == 0 && syncfs(fd) == 0);
    int o = open(DIR_ "/s", O_PATH);
    T("fsync_o_path", FAILS(fsync(o), EBADF));
    T("fadvise_bad_fd", posix_fadvise(60, 0, 0, POSIX_FADV_NORMAL) == EBADF);
    T("fadvise_pipe", posix_fadvise(p[0], 0, 0, POSIX_FADV_NORMAL) == ESPIPE);
    T("fadvise_bad_advice", posix_fadvise(fd, 0, 0, 99) == EINVAL);
    T("fadvise_file", posix_fadvise(fd, 0, 0, POSIX_FADV_SEQUENTIAL) == 0);
    int all[] = {p[0], p[1], sv[0], sv[1], fd, d, o};
    for (int i = 0; i < 7; i++) close(all[i]);
}

/* ---- fd: close_range(CLOSE_RANGE_UNSHARE) ---- */

static int shared_fd;
static int unshare_child(void *arg) {
    (void)arg;
    if (syscall(SYS_close_range, shared_fd, shared_fd, CLOSE_RANGE_UNSHARE_)) _exit(1);
    _exit(fcntl(shared_fd, F_GETFD) == -1 ? 0 : 2);
}

static void t_fd(void) {
    static char stack[65536] __attribute__((aligned(16)));
    int st = -1;
    shared_fd = open("/dev/null", O_RDONLY);
    pid_t c = clone(unshare_child, stack + sizeof stack, CLONE_FILES | SIGCHLD, NULL);
    waitpid(c, &st, 0);
    ok("close_range_unshare_closes_in_the_child", st == 0, "status %x", st);
    ok("close_range_unshare_leaves_the_parent", fcntl(shared_fd, F_GETFD) != -1, "the fd was closed here too");
    close(shared_fd);
}

/* ---- pgrp: setpgid ---- */

static pid_t spawn(int session, int exec) {
    int p[2];
    char b;
    if (pipe2(p, O_CLOEXEC)) return -1;
    pid_t c = fork();
    if (c == 0) {
        if (session) setsid();
        if (exec) execl(self, self, "--sleep", NULL);
        close(p[0]);
        close(p[1]);
        pause();
        _exit(0);
    }
    close(p[1]);
    if (read(p[0], &b, 1) < 0) perror("spawn"); /* exec했거나 준비되면 닫혀요. */
    close(p[0]);
    return c;
}

static void done_with(pid_t c) {
    kill(c, SIGKILL);
    waitpid(c, NULL, 0);
}

static void t_pgrp(void) {
    pid_t plain = spawn(0, 0), execed = spawn(0, 1), other = spawn(1, 0);
    T("setpgid_child_after_exec", FAILS(setpgid(execed, execed), EACCES));
    T("setpgid_child_in_other_session", FAILS(setpgid(other, getpgrp()), EPERM));
    T("setpgid_into_other_session_group", FAILS(setpgid(plain, other), EPERM));
    T("setpgid_into_missing_group", FAILS(setpgid(plain, 0x3ffffff), EPERM));
    T("setpgid_negative", FAILS(setpgid(plain, -5), EINVAL));
    T("setpgid_stranger", FAILS(setpgid(1, 0), ESRCH));
    T("setpgid_child_own_group", setpgid(plain, 0) == 0 && getpgid(plain) == plain);
    T("setpgid_back", setpgid(plain, getpgrp()) == 0 && getpgid(plain) == getpgrp());
    int st;
    pid_t c = fork();
    if (c == 0) {
        setsid();
        _exit(FAILS(setpgid(0, 0), EPERM) ? 0 : 1);
    }
    waitpid(c, &st, 0);
    ok("setpgid_session_leader", st == 0, "status %x", st);
    done_with(plain);
    done_with(execed);
    done_with(other);
}

/* ---- fsid: setfsuid, setfsgid ---- */

static int fsid_child(void) {
    const char *f = DIR_ "/secret";
    put(f, "s");
    chmod(f, 0600);
    int fd;
    if (setfsuid(1000) != 0) return 1;
    if (setfsuid(-1) != 1000) return 2;
    if (geteuid() != 0 || getuid() != 0) return 3; /* 유효 사용자는 그대로예요. */
    if (!FAILS(open(f, O_RDONLY), EACCES)) return 4;
    if (setfsgid(1000) != 0 || setfsgid(-1) != 1000 || getegid() != 0) return 5;
    fd = open(DIR_ "/pub/mine", O_CREAT | O_WRONLY, 0644);
    struct stat st;
    if (fd < 0 || fstat(fd, &st) || st.st_uid != 1000 || st.st_gid != 1000) return 6;
    if (setfsuid(0) != 1000) return 7;
    if ((fd = open(f, O_RDONLY)) < 0) return 8;
    /* seteuid는 fsuid도 맞춰요. */
    if (seteuid(1000) || setfsuid(-1) != 1000 || !FAILS(open(f, O_RDONLY), EACCES)) return 9;
    /* root가 아니면 자기 uid 셋과 fsuid로만 바꿀 수 있어요(실패해도 오류는 없어요). */
    if (setfsuid(1234) != 1000 || setfsuid(-1) != 1000) return 10;
    if (seteuid(0) || setfsuid(-1) != 0) return 11;
    return 0;
}

static void t_fsid(void) {
    mkdir(DIR_ "/pub", 0777);
    chmod(DIR_ "/pub", 0777);
    int r = child(0, fsid_child);
    ok("setfsuid_changes_file_checks_only", r == 0, "step %d", r);
}

/* ---- sock ---- */

static double took;
#define TIMED(expr) ({ double t0_ = now(); alarm(5); long r_ = (expr); int e_ = errno; alarm(0); took = now() - t0_; errno = e_; r_; })
static void on_alarm(int s) { (void)s; }

static void t_sock(void) {
    char b[4096];
    int sv[2];
    struct sigaction sa = {.sa_handler = on_alarm};
    sigaction(SIGALRM, &sa, NULL);
    struct timeval tv = {0, 200000};

    int u = socket(AF_INET, SOCK_DGRAM, 0);
    struct sockaddr_in me = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    socklen_t len = sizeof me;
    bind(u, (void *)&me, sizeof me);
    getsockname(u, (void *)&me, &len);
    long r = TIMED(recv(u, b, 1, MSG_ERRQUEUE));
    ok("udp_errqueue_is_empty", r == -1 && errno == EAGAIN, "%ld after %.1f s", r, took);
    T("udp_oob", FAILS(sendto(u, "x", 1, MSG_OOB, (void *)&me, sizeof me), EOPNOTSUPP));
    close(u);

    int l = socket(AF_INET, SOCK_STREAM, 0), c = socket(AF_INET, SOCK_STREAM, 0);
    me.sin_port = 0;
    bind(l, (void *)&me, sizeof me);
    listen(l, 1);
    len = sizeof me;
    getsockname(l, (void *)&me, &len);
    connect(c, (void *)&me, sizeof me);
    int s = accept(l, NULL, NULL);
    r = TIMED(recv(s, b, 1, MSG_ERRQUEUE));
    ok("tcp_errqueue_is_empty", r == -1 && errno == EAGAIN, "%ld after %.1f s", r, took);
    /* 급한 자료(OOB): 정말 급한 자료로 가거나, 못 한다고 해야 해요. */
    r = send(c, "u", 1, MSG_OOB);
    int e = errno;
    usleep(50000);
    int urgent = r == 1 && recv(s, b, 1, MSG_OOB) == 1 && b[0] == 'u';
    ok("tcp_oob_is_urgent_or_refused", urgent || (r == -1 && e == EOPNOTSUPP), "send %ld, errno %d, urgent %d", r, e, urgent);
    close(l);
    close(c);
    close(s);

    if (socketpair(AF_UNIX, SOCK_STREAM, 0, sv)) return;
    setsockopt(sv[0], SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof tv);
    setsockopt(sv[0], SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof tv);
    r = TIMED(recv(sv[0], b, 1, 0));
    ok("unix_stream_rcvtimeo", r == -1 && errno == EAGAIN && took > 0.15 && took < 2, "%ld after %.2f s", r, took);
    r = TIMED(read(sv[0], b, 1));
    ok("unix_stream_rcvtimeo_read", r == -1 && errno == EAGAIN && took > 0.15 && took < 2, "%ld after %.2f s", r, took);
    memset(b, 'x', sizeof b);
    r = TIMED(({ long n; while ((n = send(sv[0], b, sizeof b, 0)) > 0) {} n; }));
    ok("unix_stream_sndtimeo", r == -1 && errno == EAGAIN && took > 0.15 && took < 3, "%ld after %.2f s", r, took);
    close(sv[0]);
    close(sv[1]);
    if (socketpair(AF_UNIX, SOCK_DGRAM, 0, sv)) return;
    setsockopt(sv[0], SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof tv);
    r = TIMED(recv(sv[0], b, 1, 0));
    ok("unix_dgram_rcvtimeo", r == -1 && errno == EAGAIN && took > 0.15 && took < 2, "%ld after %.2f s", r, took);
    close(sv[0]);
    close(sv[1]);
    struct sockaddr_un un = {.sun_family = AF_UNIX, .sun_path = DIR_ "/sock"};
    unlink(un.sun_path);
    l = socket(AF_UNIX, SOCK_STREAM, 0);
    bind(l, (void *)&un, sizeof un);
    listen(l, 1);
    setsockopt(l, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof tv);
    r = TIMED(accept(l, NULL, NULL));
    ok("unix_accept_rcvtimeo", r == -1 && errno == EAGAIN && took > 0.15 && took < 2, "%ld after %.2f s", r, took);
    close(l);
    unlink(un.sun_path);
}

/* ---- cpu: 이 태스크가 돌 CPU ---- */

static int only(int cpu) {
    cpu_set_t s;
    CPU_ZERO(&s);
    CPU_SET(cpu, &s);
    return sched_setaffinity(0, sizeof s, &s);
}

/* secs초 동안 바쁘게 돌면서 cpu가 아닌 곳에서 돈 횟수 */
static long strays(int cpu, double secs) {
    long n = 0;
    for (double end = now() + secs; now() < end;)
        if (sched_getcpu() != cpu) n++;
    return n;
}

static int user_affinity(void) {
    cpu_set_t s;
    CPU_ZERO(&s);
    CPU_SET(0, &s);
    return FAILS(sched_setaffinity(getppid(), sizeof s, &s), EPERM) ? 0 : 1;
}

static int inherited(void) {
    cpu_set_t s;
    return sched_getaffinity(0, sizeof s, &s) == 0 && CPU_COUNT(&s) == 1 && CPU_ISSET(1, &s) && strays(1, 0.1) == 0 ? 0 : 1;
}

static void *thread_inherits(void *arg) {
    *(int *)arg = inherited();
    return NULL;
}

static void allowed_text(char *out) {
    char line[256];
    FILE *f = fopen("/proc/self/status", "r");
    *out = 0;
    while (f && fgets(line, sizeof line, f))
        if (sscanf(line, "Cpus_allowed_list: %63s", out) == 1) break;
    if (f) fclose(f);
}

static void t_cpu(void) {
    cpu_set_t all, s;
    char list[64];
    sched_getaffinity(0, sizeof all, &all);
    if (!CPU_ISSET(0, &all) || !CPU_ISSET(1, &all)) {
        printf("ok cpu_skipped_one_cpu\n");
        good++;
        return;
    }
    /* CPU를 두고 다투게: 바쁜 자식을 CPU 수보다 많이 */
    pid_t busy[8];
    int nbusy = CPU_COUNT(&all) + 1 < 8 ? CPU_COUNT(&all) + 1 : 8;
    for (int i = 0; i < nbusy; i++)
        if ((busy[i] = fork()) == 0)
            for (;;) {}
    int moved = 1;
    long wrong = 0;
    for (int i = 0; i < 6; i++) {
        if (only(i & 1) || sched_getcpu() != (i & 1)) moved = 0;
        wrong += strays(i & 1, 0.1);
        usleep(20000); /* 잤다가 깨어나도 그 CPU */
        wrong += strays(i & 1, 0.05);
    }
    ok("affinity_moves_right_away", moved, "still on the old cpu after sched_setaffinity");
    ok("affinity_is_kept", wrong == 0, "%ld times on another cpu", wrong);
    CPU_ZERO(&s);
    int r = sched_getaffinity(0, sizeof s, &s);
    ok("affinity_reads_back", r == 0 && CPU_COUNT(&s) == 1 && CPU_ISSET(1, &s), "%d, %d cpus", r, CPU_COUNT(&s));
    allowed_text(list);
    ok("affinity_in_proc_status", !strcmp(list, "1"), "Cpus_allowed_list %s", list);
    r = child(0, inherited);
    ok("affinity_inherited_by_fork", r == 0, "exit %d", r);
    pthread_t t;
    int tr = 1;
    pthread_create(&t, NULL, thread_inherits, &tr);
    pthread_join(t, NULL);
    ok("affinity_inherited_by_threads", tr == 0, "a new thread does not have the mask");
    sched_setaffinity(0, sizeof all, &all);

    /* 다른 프로세스: 도는 중인 것도 옮겨요. */
    CPU_ZERO(&s);
    CPU_SET(1, &s);
    T("affinity_of_another_pid", sched_setaffinity(busy[0], sizeof s, &s) == 0);
    CPU_ZERO(&s);
    sched_getaffinity(busy[0], sizeof s, &s);
    ok("affinity_of_another_pid_reads_back", CPU_COUNT(&s) == 1 && CPU_ISSET(1, &s), "%d cpus", CPU_COUNT(&s));
    CPU_ZERO(&s);
    T("affinity_empty", FAILS(sched_setaffinity(0, sizeof s, &s), EINVAL));
    CPU_SET(60, &s);
    T("affinity_no_such_cpu", FAILS(sched_setaffinity(0, sizeof s, &s), EINVAL));
    T("affinity_no_such_pid", FAILS(sched_setaffinity(0x3ffffff, sizeof all, &all), ESRCH) && FAILS(sched_getaffinity(0x3ffffff, sizeof s, &s), ESRCH));
    T("affinity_small_buffer", FAILS(syscall(SYS_sched_getaffinity, 0, 4, &s), EINVAL));
    ok("affinity_needs_permission", child(1000, user_affinity) == 0, "uid 1000 moved a root process");
    for (int i = 0; i < nbusy; i++) done_with(busy[i]);
}

/* ---- clock ---- */

static void t_clock(void) {
    struct timespec t = {0, 0}, tiny = {0, 1000}, c = {0, 0};
    T("getres_unknown_clock", FAILS(clock_getres(99, &t), EINVAL) && FAILS(clock_getres(99, NULL), EINVAL));
    T("getres_real", clock_getres(CLOCK_REALTIME, &t) == 0 && t.tv_sec == 0 && t.tv_nsec == 1);
    T("getres_coarse", clock_getres(CLOCK_MONOTONIC_COARSE, &c) == 0 && c.tv_sec == 0 && c.tv_nsec >= 1000000);
    T("getres_cpu", clock_getres(CLOCK_PROCESS_CPUTIME_ID, &t) == 0 && clock_getres(CLOCK_THREAD_CPUTIME_ID, &t) == 0);
    T("nanosleep_unknown_clock", FAILS(syscall(SYS_clock_nanosleep, 99, 0, &tiny, NULL), EINVAL));
    T("nanosleep_clock_that_cannot_sleep", FAILS(syscall(SYS_clock_nanosleep, CLOCK_MONOTONIC_RAW, 0, &tiny, NULL), EOPNOTSUPP));
    T("nanosleep_thread_cpu", syscall(SYS_clock_nanosleep, CLOCK_THREAD_CPUTIME_ID, 0, &tiny, NULL) == -1);
    T("nanosleep_known_clocks", clock_nanosleep(CLOCK_REALTIME, 0, &tiny, NULL) == 0 && clock_nanosleep(CLOCK_MONOTONIC, 0, &tiny, NULL) == 0 &&
      clock_nanosleep(CLOCK_BOOTTIME, 0, &tiny, NULL) == 0);
    T("gettime_tai", clock_gettime(CLOCK_TAI, &t) == 0 && t.tv_sec > 1000000000);
    struct timespec q = {0, 0};
    T("rr_interval", syscall(SYS_sched_rr_get_interval, 0, &q) == 0 && q.tv_sec == 0 && q.tv_nsec > 0 && q.tv_nsec < 50000000);
    T("rr_interval_bad_pid", FAILS(syscall(SYS_sched_rr_get_interval, -1, &q), EINVAL) && FAILS(syscall(SYS_sched_rr_get_interval, 0x3ffffff, &q), ESRCH));
}

/* ---- wait ---- */

static void t_wait(void) {
    T("wait4_unknown_option", FAILS(wait4(-1, NULL, 0x10, NULL), EINVAL));
    pid_t c = fork();
    if (c == 0) {
        for (double end = now() + 0.3; now() < end;) {}
        _exit(0);
    }
    siginfo_t si;
    struct rusage ru;
    memset(&ru, 0x55, sizeof ru);
    int r = syscall(SYS_waitid, P_PID, c, &si, WEXITED | WNOWAIT, &ru);
    ok("waitid_rusage_nowait", r == 0 && ru.ru_utime.tv_sec == 0 && ru.ru_utime.tv_usec + ru.ru_stime.tv_usec > 50000, "%d, %ld.%06ld s", r,
       (long)ru.ru_utime.tv_sec, (long)ru.ru_utime.tv_usec);
    memset(&ru, 0x55, sizeof ru);
    r = syscall(SYS_waitid, P_PID, c, &si, WEXITED, &ru);
    ok("waitid_rusage", r == 0 && ru.ru_utime.tv_sec == 0 && ru.ru_utime.tv_usec + ru.ru_stime.tv_usec > 50000, "%d, %ld.%06ld s", r,
       (long)ru.ru_utime.tv_sec, (long)ru.ru_utime.tv_usec);
    T("waitid_gone", FAILS(syscall(SYS_waitid, P_PID, c, &si, WEXITED, &ru), ECHILD));
}

/* ---- futex 비트 ---- */

static int word;
static long fut(int op, long val, struct timespec *t, unsigned bits) { return syscall(SYS_futex, &word, op, val, t, NULL, bits); }

static void *waiter(void *arg) {
    unsigned bits = (unsigned)(uintptr_t)arg;
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    t.tv_sec += 3;
    return (void *)(uintptr_t)(fut(9, 0, &t, bits) == 0 ? 1 : 0);
}

static void t_futex(void) {
    pthread_t a, b;
    void *ra, *rb;
    pthread_create(&a, NULL, waiter, (void *)1);
    pthread_create(&b, NULL, waiter, (void *)6);
    usleep(200000);
    long none = fut(10, 100, NULL, 8), two = fut(10, 100, NULL, 2);
    long one = fut(10, 100, NULL, 1);
    pthread_join(a, &ra);
    pthread_join(b, &rb);
    ok("futex_bitset_picks_waiters", none == 0 && two == 1 && one == 1 && ra && rb, "%ld %ld %ld", none, two, one);
    pthread_create(&a, NULL, waiter, (void *)4);
    usleep(200000);
    long any = fut(1, 100, NULL, 0);
    pthread_join(a, &ra);
    ok("futex_plain_wake_matches_any", any == 1 && ra, "%ld", any);
    T("futex_zero_bits", FAILS(fut(10, 1, NULL, 0), EINVAL) && FAILS(fut(9, 0, NULL, 0), EINVAL));
}

int main(int argc, char **argv) {
    if (argc > 1 && !strcmp(argv[1], "--euid")) return geteuid() == 0 ? 0 : 1;
    if (argc > 1 && !strcmp(argv[1], "--sleep")) return pause(), 0;
    static const struct { const char *name; void (*f)(void); } groups[] = {{"io", t_io}, {"mount", t_mount}, {"umount", t_umount}, {"exec", t_exec}, {"mem", t_mem}, {"sync", t_sync}, {"fd", t_fd},
        {"pgrp", t_pgrp}, {"fsid", t_fsid}, {"sock", t_sock}, {"cpu", t_cpu}, {"clock", t_clock}, {"wait", t_wait}, {"futex", t_futex},
    };
    ssize_t n = readlink("/proc/self/exe", self, sizeof self - 1);
    if (n < 0) return perror("/proc/self/exe"), 1;
    self[n] = 0;
    umask(022);
    if (unshare(CLONE_NEWNS) || mount("none", "/", NULL, MS_REC | MS_PRIVATE, NULL)) perror("unshare");
    mkdir(DIR_, 0755);
    for (unsigned g = 0; g < sizeof groups / sizeof *groups; g++) {
        int want = argc == 1;
        for (int i = 1; i < argc; i++)
            if (!strcmp(argv[i], groups[g].name)) want = 1;
        if (want) groups[g].f();
    }
    if (chdir("/") == 0 && fork() == 0) execl("/bin/rm", "rm", "-rf", DIR_, NULL);
    wait(NULL);
    printf("ctruth: %d ok, %d fail\n", good, bad);
    return bad != 0;
}
