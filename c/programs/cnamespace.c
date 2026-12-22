/* (48단계) 이름 공간 시험: unshare, setns, clone(CLONE_NEW*), /proc/<pid>/ns, UTS·마운트·IPC.
 * root로 돌려요. 하나마다 "ok 이름" 또는 "FAIL 이름: 까닭", 마지막에 "cnamespace: N ok, M fail".
 * "cnamespace host"면 이 커널에만 있는 성질(없는 이름 공간이 EINVAL 등)은 빼요(진짜 리눅스에서 견줄 때). */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ipc.h>
#include <sys/mount.h>
#include <sys/msg.h>
#include <sys/sem.h>
#include <sys/shm.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/utsname.h>
#include <sys/wait.h>
#include <unistd.h>

static int oks, fails, host;
#define CHECK(name, cond, ...) do { int c_ = !!(cond); int e_ = errno; if (c_) { oks++; printf("ok %s\n", name); } else { fails++; printf("FAIL %s: ", name); printf(__VA_ARGS__); printf(" (errno %d)\n", e_); } fflush(stdout); } while (0)

/* 자식에서 f를 돌리고 그 결과(0~255)를 받아요. */
static int in_child(int (*f)(void *), void *arg) {
    fflush(stdout);
    pid_t p = fork();
    if (p == 0) _exit(f(arg) & 255);
    int st = 0;
    if (p < 0 || waitpid(p, &st, 0) != p) return -1;
    return WIFEXITED(st) ? WEXITSTATUS(st) : 1000 + WTERMSIG(st);
}

static void ns_text(const char *pid, const char *name, char *out, int max) {
    char path[64];
    snprintf(path, sizeof path, "/proc/%s/ns/%s", pid, name);
    int n = readlink(path, out, max - 1);
    out[n < 0 ? 0 : n] = 0;
}

static int has_mount(const char *table, const char *at) {
    char line[512], want[128];
    snprintf(want, sizeof want, " %s ", at);
    FILE *f = fopen(table, "r");
    int hit = 0;
    while (f && fgets(line, sizeof line, f)) hit |= strstr(line, want) != NULL;
    if (f) fclose(f);
    return hit;
}

/* ---- /proc/<pid>/ns ---- */
static void t_proc(void) {
    const char *names[] = {"uts", "mnt", "ipc"};
    char text[64];
    int good = 1;
    for (int i = 0; i < 3; i++) {
        unsigned long n = 0;
        char fmt[32], path[64];
        ns_text("self", names[i], text, sizeof text);
        snprintf(fmt, sizeof fmt, "%s:[%%lu]", names[i]);
        good &= sscanf(text, fmt, &n) == 1 && n > 4000000000UL;
        struct stat st = {0}, l = {0};
        snprintf(path, sizeof path, "/proc/self/ns/%s", names[i]);
        good &= stat(path, &st) == 0 && st.st_ino == n && S_ISREG(st.st_mode);
        good &= lstat(path, &l) == 0 && S_ISLNK(l.st_mode);
        int fd = open(path, O_RDONLY | O_CLOEXEC);
        struct stat f = {0};
        good &= fd >= 0 && fstat(fd, &f) == 0 && f.st_ino == st.st_ino && f.st_dev == st.st_dev;
        char self[64], back[64] = "";
        snprintf(self, sizeof self, "/proc/self/fd/%d", fd);
        int k = readlink(self, back, 63);
        back[k < 0 ? 0 : k] = 0;
        good &= strcmp(back, text) == 0;
        close(fd);
    }
    CHECK("proc_ns_links", good, "%s", text);
    char a[64], b[64];
    ns_text("self", "uts", a, 64);
    snprintf(text, sizeof text, "%d", getppid());
    ns_text(text, "uts", b, 64);
    CHECK("proc_ns_same_as_parent", a[0] && strcmp(a, b) == 0, "%s %s", a, b);
    DIR *d = opendir("/proc/self/ns");
    int seen = 0;
    struct dirent *e;
    while (d && (e = readdir(d))) for (int i = 0; i < 3; i++) seen += strcmp(e->d_name, names[i]) == 0;
    if (d) closedir(d);
    CHECK("proc_ns_dir", seen == 3, "seen %d", seen);
    CHECK("proc_ns_nofollow", open("/proc/self/ns/uts", O_RDONLY | O_NOFOLLOW) == -1 && errno == ELOOP, "open");
}

/* ---- UTS ---- */
static int uts_child(void *arg) {
    int *p = arg;
    struct utsname u;
    char name[64] = "", before[64], after[64];
    ns_text("self", "uts", before, 64);
    if (unshare(CLONE_NEWUTS)) return 1;
    ns_text("self", "uts", after, 64);
    if (strcmp(before, after) == 0) return 2;
    if (sethostname("inner48", 7) || setdomainname("dom48", 5)) return 3;
    uname(&u);
    if (strcmp(u.nodename, "inner48") || strcmp(u.domainname, "dom48")) return 4;
    FILE *f = fopen("/proc/sys/kernel/hostname", "r");
    if (!f || !fgets(name, sizeof name, f) || strcmp(name, "inner48\n")) return 5;
    fclose(f);
    /* fork한 아이는 같은 이름 공간 */
    pid_t c = fork();
    if (c == 0) { uname(&u); _exit(strcmp(u.nodename, "inner48") != 0); }
    int st = 1;
    waitpid(c, &st, 0);
    if (st) return 6;
    char go = 0;
    write(p[1], "r", 1);     /* 부모가 setns로 들어와 볼 수 있게 기다려요 */
    read(p[2], &go, 1);
    return 0;
}

static int enter_uts(void *arg) {
    char path[64];
    snprintf(path, sizeof path, "/proc/%d/ns/uts", *(int *)arg);
    int fd = open(path, O_RDONLY);
    if (fd < 0) return 1;
    errno = 0;
    if (setns(fd, CLONE_NEWNS) != -1 || errno != EINVAL) return 2;  /* 종류가 달라요 */
    if (setns(fd, CLONE_NEWUTS)) return 3;
    struct utsname u;
    uname(&u);
    return strcmp(u.nodename, "inner48") ? 4 : 0;
}

static int g_keep;
static int enter_kept(void *arg) {
    (void)arg;
    struct utsname u;
    if (setns(g_keep, 0)) return 1;
    uname(&u);
    return strcmp(u.nodename, "inner48") ? 2 : 0;
}

static void t_uts(void) {
    struct utsname a, b;
    uname(&a);
    int up[2], down[2];
    pipe(up);
    pipe(down);
    int fds[3] = {up[0], up[1], down[0]};
    fflush(stdout);
    pid_t c = fork();
    if (c == 0) _exit(uts_child(fds));
    char r = 0;
    close(up[1]);
    read(up[0], &r, 1);
    uname(&b);
    CHECK("uts_private", r == 'r' && strcmp(a.nodename, b.nodename) == 0 && strcmp(a.domainname, b.domainname) == 0, "r %d %s %s", r, a.nodename, b.nodename);
    int pid = c, e = in_child(enter_uts, &pid);
    CHECK("uts_setns", e == 0, "step %d", e);
    char path[64];
    snprintf(path, sizeof path, "/proc/%d/ns/uts", c);
    g_keep = open(path, O_RDONLY | O_CLOEXEC);
    write(down[1], "x", 1);
    int st = -1;
    waitpid(c, &st, 0);
    CHECK("uts_unshare", WIFEXITED(st) && WEXITSTATUS(st) == 0, "step %d", st >> 8);
    /* 안에 아무도 없어도 열어 둔 번호가 살려 둬요. */
    e = in_child(enter_kept, NULL);
    CHECK("uts_fd_keeps_alive", e == 0, "step %d", e);
    close(g_keep);
    close(up[0]); close(down[0]); close(down[1]);
}

/* ---- 마운트 ---- */
static int mnt_child(void *arg) {
    int *p = arg;
    if (unshare(CLONE_NEWNS)) return 1;
    if (mount("none", "/", NULL, MS_REC | MS_PRIVATE, NULL)) return 2;
    if (mount("priv48", "/tmp/ns48/a", "tmpfs", 0, "mode=755")) return 3;
    int fd = open("/tmp/ns48/a/inside", O_CREAT | O_WRONLY, 0644);
    if (fd < 0 || write(fd, "in", 2) != 2) return 4;
    close(fd);
    if (!has_mount("/proc/self/mounts", "/tmp/ns48/a") || !has_mount("/proc/self/mountinfo", "/tmp/ns48/a")) return 5;
    /* 밖에서 만든 마운트의 사본: 여기서 내려도 밖에는 남아요. */
    if (access("/tmp/ns48/b/outside", F_OK)) return 6;
    if (umount("/tmp/ns48/b")) return 7;
    if (access("/tmp/ns48/b/outside", F_OK) == 0) return 8;
    if (mount("/tmp/ns48/a", "/tmp/ns48/c", NULL, MS_BIND, NULL)) return 9;
    if (access("/tmp/ns48/c/inside", F_OK)) return 10;
    /* bind가 남아 있으면 원래 tmpfs를 내려도 내용은 그대로예요. */
    if (umount("/tmp/ns48/a")) return 11;
    if (access("/tmp/ns48/c/inside", F_OK)) return 12;
    char go;
    write(p[1], "r", 1);
    read(p[2], &go, 1);
    return 0;
}

static int enter_mnt(void *arg) {
    char path[64], cwd[128];
    snprintf(path, sizeof path, "/proc/%d/ns/mnt", *(int *)arg);
    int fd = open(path, O_RDONLY);
    if (fd < 0) return 1;
    chdir("/tmp");
    if (setns(fd, CLONE_NEWNS)) return 2;
    if (!getcwd(cwd, sizeof cwd) || strcmp(cwd, "/")) return 3;
    return access("/tmp/ns48/c/inside", F_OK) ? 4 : 0;
}

static void *idle(void *a) { pause(); return a; }

static int threaded_unshare(void *arg) {
    (void)arg;
    pthread_t t;
    if (pthread_create(&t, NULL, idle, NULL)) return 1;
    errno = 0;
    if (unshare(CLONE_VM) != -1 || errno != EINVAL) return 2;
    if (unshare(CLONE_NEWUTS)) return 3;     /* 스레드 하나만도 돼요 */
    if (!host && (unshare(CLONE_NEWNS) != -1 || errno != EINVAL)) return 4;  /* cwd를 함께 써서 */
    int fd = dup(1);
    if (unshare(CLONE_FILES)) return 5;
    return fcntl(fd, F_GETFD) < 0 ? 6 : 0;
}

static void t_mnt(void) {
    mkdir("/tmp/ns48", 0755);
    mkdir("/tmp/ns48/a", 0755);
    mkdir("/tmp/ns48/b", 0755);
    mkdir("/tmp/ns48/c", 0755);
    int m = mount("out48", "/tmp/ns48/b", "tmpfs", 0, NULL);
    close(open("/tmp/ns48/b/outside", O_CREAT | O_WRONLY, 0644));
    int up[2], down[2];
    pipe(up);
    pipe(down);
    int fds[3] = {up[0], up[1], down[0]};
    fflush(stdout);
    pid_t c = fork();
    if (c == 0) _exit(mnt_child(fds));
    char r = 0, path[64];
    close(up[1]);
    read(up[0], &r, 1);
    CHECK("mnt_not_seen_outside", m == 0 && r == 'r' && access("/tmp/ns48/a/inside", F_OK) && !has_mount("/proc/self/mounts", "/tmp/ns48/a"), "r %d", r);
    CHECK("mnt_umount_stays_inside", access("/tmp/ns48/b/outside", F_OK) == 0 && has_mount("/proc/self/mounts", "/tmp/ns48/b"), "outside");
    snprintf(path, sizeof path, "/proc/%d/mounts", c);
    CHECK("mnt_proc_pid_mounts", has_mount(path, "/tmp/ns48/c") && !has_mount(path, "/tmp/ns48/b"), "%s", path);
    /* 남의 이름 공간에서 마운트 자리인 폴더는(이 커널에서는) 지우지 못해요. 지워지면 그 표가 없는 아이노드를 가리켜요. */
    if (!host) CHECK("mnt_busy_elsewhere", rmdir("/tmp/ns48/c") == -1 && errno == EBUSY, "rmdir");
    int pid = c, e = in_child(enter_mnt, &pid);
    CHECK("mnt_setns", e == 0, "step %d", e);
    write(down[1], "x", 1);
    int st = -1;
    waitpid(c, &st, 0);
    CHECK("mnt_unshare", WIFEXITED(st) && WEXITSTATUS(st) == 0, "step %d", st >> 8);
    if (!host) {
        errno = 0;
        CHECK("mnt_shared_refused", mount("none", "/", NULL, MS_REC | MS_SHARED, NULL) == -1 && errno == EINVAL, "MS_SHARED");
    }
    int gone = -1;
    for (int i = 0; i < 50 && gone; i++) { gone = rmdir("/tmp/ns48/c"); usleep(20000); }
    CHECK("mnt_gone_with_last", gone == 0, "rmdir after exit");
    umount("/tmp/ns48/b");
    rmdir("/tmp/ns48/a"); rmdir("/tmp/ns48/b"); rmdir("/tmp/ns48");
    e = in_child(threaded_unshare, NULL);
    CHECK("unshare_threads", e == 0, "step %d", e);
}

/* ---- IPC ---- */
static int ipc_child(void *arg) {
    int key = *(int *)arg;
    int old = shmget(key, 4096, 0);
    char *mem = shmat(old, NULL, 0);
    if (old < 0 || mem == (void *)-1) return 1;
    if (unshare(CLONE_NEWIPC)) return 2;
    errno = 0;
    if (shmget(key, 4096, 0) != -1 || errno != ENOENT) return 3;
    if (semget(key, 1, 0) != -1 || msgget(key, 0) != -1) return 4;
    /* 붙여 둔 것은 이름 공간을 옮겨도 그대로 붙어 있고, 뗄 수 있어요. */
    if (strcmp(mem, "outer") || shmdt(mem)) return 5;
    int id = shmget(key, 8192, IPC_CREAT | 0600);
    char *in = shmat(id, NULL, 0);
    if (id < 0 || in == (void *)-1) return 6;
    strcpy(in, "inner");
    int s = semget(key, 3, IPC_CREAT | 0600), q = msgget(key, IPC_CREAT | 0600);
    if (s < 0 || q < 0) return 7;
    return 0;
}

static void t_ipc(void) {
    int key = 0x480048;
    int id = shmget(key, 4096, IPC_CREAT | 0600), s = semget(key, 1, IPC_CREAT | 0600), q = msgget(key, IPC_CREAT | 0600);
    char *mem = shmat(id, NULL, 0);
    strcpy(mem, "outer");
    int e = in_child(ipc_child, &key);
    CHECK("ipc_unshare", e == 0, "step %d", e);
    struct shmid_ds ds;
    int again = shmget(key, 4096, 0);
    CHECK("ipc_private", again == id && strcmp(mem, "outer") == 0 && shmctl(id, IPC_STAT, &ds) == 0 && ds.shm_nattch == 1, "id %d %d nattch %d", id, again, (int)ds.shm_nattch);
    shmdt(mem);
    shmctl(id, IPC_RMID, NULL);
    semctl(s, 0, IPC_RMID);
    msgctl(q, IPC_RMID, NULL);
}

/* ---- clone ---- */
static char stack[65536] __attribute__((aligned(16)));
static int clone_child(void *arg) {
    char mine[64], theirs[64];
    ns_text("self", "uts", mine, 64);
    ns_text("self", "ipc", theirs, 64);
    sethostname("cloned48", 8);
    struct utsname u;
    uname(&u);
    return strcmp(u.nodename, "cloned48") || strcmp(mine, ((char **)arg)[0]) == 0 || strcmp(theirs, ((char **)arg)[1]) == 0;
}

static void t_clone(void) {
    char uts[64], ipc[64], *both[2] = {uts, ipc}, now[64];
    struct utsname a, b;
    uname(&a);
    ns_text("self", "uts", uts, 64);
    ns_text("self", "ipc", ipc, 64);
    int st = -1;
    pid_t p = clone(clone_child, stack + sizeof stack, CLONE_NEWUTS | CLONE_NEWIPC | SIGCHLD, both);
    waitpid(p, &st, 0);
    uname(&b);
    ns_text("self", "uts", now, 64);
    CHECK("clone_newuts_newipc", p > 0 && st == 0 && strcmp(a.nodename, b.nodename) == 0 && strcmp(now, uts) == 0, "pid %d st %x", p, st);
    /* 그 뒤의 보통 fork는 새 이름 공간을 받지 않아요. */
    fflush(stdout);
    p = fork();
    if (p == 0) { ns_text("self", "uts", now, 64); _exit(strcmp(now, uts) != 0); }
    waitpid(p, &st, 0);
    CHECK("fork_after_clone_inherits", st == 0, "st %x", st);
    errno = 0;
    CHECK("clone_newns_fs", clone(clone_child, stack + sizeof stack, CLONE_NEWNS | CLONE_FS | SIGCHLD, both) == -1 && errno == EINVAL, "clone");
}

/* ---- 자격과 없는 것 ---- */
static int as_user(void *arg) {
    (void)arg;
    int fd = open("/proc/self/ns/uts", O_RDONLY);
    if (setgid(1000) || setuid(1000)) return 1;
    int f[] = {CLONE_NEWUTS, CLONE_NEWNS, CLONE_NEWIPC};
    for (int i = 0; i < 3; i++) {
        errno = 0;
        if (unshare(f[i]) != -1 || errno != EPERM) return 10 + i;
        errno = 0;
        if (clone(clone_child, stack + sizeof stack, f[i] | SIGCHLD, NULL) != -1 || errno != EPERM) return 20 + i;
    }
    errno = 0;
    if (setns(fd, 0) != -1 || errno != EPERM) return 2;
    char t[64];
    errno = 0;
    if (readlink("/proc/1/ns/mnt", t, 64) != -1 || errno != EACCES) return 3;
    if (open("/proc/1/ns/mnt", O_RDONLY) != -1) return 4;
    if (unshare(CLONE_FILES | CLONE_FS)) return 5;
    return 0;
}

static void t_limits(void) {
    int e = in_child(as_user, NULL);
    CHECK("needs_root", e == 0, "step %d", e);
    errno = 0;
    CHECK("unshare_bad_flag", unshare(CLONE_VFORK) == -1 && errno == EINVAL, "unshare");
    errno = 0;
    CHECK("setns_not_ns", setns(1, 0) == -1 && errno == EINVAL && setns(999, 0) == -1 && errno == EBADF, "setns");
    if (host) return;
    int none[] = {CLONE_NEWPID, CLONE_NEWNET, CLONE_NEWUSER, CLONE_NEWCGROUP, 0x80 /* NEWTIME */};
    int good = 1;
    for (int i = 0; i < 5; i++) {
        errno = 0;
        good &= unshare(none[i]) == -1 && errno == EINVAL;
        if (none[i] == 0x80) continue;
        errno = 0;
        good &= clone(clone_child, stack + sizeof stack, none[i] | SIGCHLD, NULL) == -1 && errno == EINVAL;
    }
    CHECK("missing_kinds_einval", good, "PID/NET/USER/CGROUP/TIME");
    CHECK("missing_kinds_not_listed", access("/proc/self/ns/pid", F_OK) == -1 && access("/proc/self/ns/net", F_OK) == -1, "listed");
}

/* 만들었다 버리기를 많이: 새지 않나요(이름 공간 수, 마운트 자리) */
static int churn_child(void *arg) {
    (void)arg;
    if (unshare(CLONE_NEWNS | CLONE_NEWUTS | CLONE_NEWIPC)) return 1;
    if (mount("x", "/mnt", "tmpfs", 0, NULL)) return 2;
    close(open("/mnt/f", O_CREAT | O_WRONLY, 0644));
    shmget(IPC_PRIVATE, 65536, IPC_CREAT | 0600);
    return 0;
}

static void t_churn(int n) {
    int bad = 0;
    for (int i = 0; i < n; i++) bad += in_child(churn_child, NULL) != 0;
    CHECK("churn", bad == 0 && access("/mnt/f", F_OK), "%d of %d failed", bad, n);
}

/* 정책(38단계) 안에서 불러요: 모두 EPERM이어야 해요. */
static int policy_mode(void) {
    int f[] = {CLONE_NEWUTS, CLONE_NEWNS, CLONE_NEWIPC};
    for (int i = 0; i < 3; i++) {
        errno = 0;
        CHECK("policy_unshare", unshare(f[i]) == -1 && errno == EPERM, "unshare %x", f[i]);
        errno = 0;
        CHECK("policy_clone", clone(clone_child, stack + sizeof stack, f[i] | SIGCHLD, NULL) == -1 && errno == EPERM, "clone %x", f[i]);
    }
    int fd = open("/proc/self/ns/mnt", O_RDONLY);
    errno = 0;
    CHECK("policy_setns", fd >= 0 && setns(fd, 0) == -1 && errno == EPERM, "fd %d", fd);
    CHECK("policy_other_ns", open("/proc/1/ns/mnt", O_RDONLY) == -1, "opened pid 1's");
    char t[64];
    CHECK("policy_other_link", readlink("/proc/1/ns/mnt", t, 64) == -1, "read pid 1's");
    CHECK("policy_files", unshare(CLONE_FILES) == 0, "unshare(CLONE_FILES)");
    return 0;
}

int main(int argc, char **argv) {
    if (argc > 1 && strcmp(argv[1], "policy") == 0) {
        policy_mode();
    } else if (argc > 1 && strcmp(argv[1], "clone3") == 0) {
        unsigned long long a[8] = {CLONE_NEWUTS, 0, 0, 0, SIGCHLD};
        long p = syscall(435, a, 64);
        if (p == 0) _exit(sethostname("c3", 2) != 0);
        int st = -1;
        waitpid(p, &st, 0);
        char h[65] = "";
        gethostname(h, sizeof h);
        CHECK("clone3_newuts", p > 0 && st == 0 && strcmp(h, "c3"), "p %ld st %x", p, st);
    } else if (argc > 1 && strcmp(argv[1], "churn") == 0) {
        t_churn(argc > 2 ? atoi(argv[2]) : 200);
    } else {
        host = argc > 1 && strcmp(argv[1], "host") == 0;
        t_proc();
        t_uts();
        t_mnt();
        t_ipc();
        t_clone();
        t_limits();
        t_churn(20);
    }
    printf("cnamespace: %d ok, %d fail\n", oks, fails);
    return fails != 0;
}
