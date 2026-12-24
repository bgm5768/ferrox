/* (48단계) pidfd(pidfd_open, pidfd_send_signal, pidfd_getfd, waitid P_PIDFD), clone3, vfork 기다리기 시험.
 * 하나마다 "ok 이름" 또는 "FAIL 이름: 까닭"을 찍고, 마지막에 "cpidfd: N ok, M fail".
 * cpidfd outside PID: 정책(sandbox) 안에서 불러요. 바깥 프로세스 PID를 건드리는 일이 모두 막히는지 봐요. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <sys/utsname.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#ifndef SYS_pidfd_send_signal
#define SYS_pidfd_send_signal 424
#endif
#ifndef SYS_pidfd_open
#define SYS_pidfd_open 434
#endif
#ifndef SYS_clone3
#define SYS_clone3 435
#endif
#ifndef SYS_pidfd_getfd
#define SYS_pidfd_getfd 438
#endif
#ifndef P_PIDFD
#define P_PIDFD 3
#endif
#ifndef __WALL
#define __WALL 0x40000000
#endif
#ifndef __WCLONE
#define __WCLONE 0x80000000
#endif
#define C_PIDFD 0x1000ULL
#define C_CLEAR_SIGHAND 0x100000000ULL

struct cargs { uint64_t flags, pidfd, child_tid, parent_tid, exit_signal, stack, stack_size, tls, set_tid, set_tid_size, cgroup, extra[2]; };

static int oks, fails;
#define CHECK(name, cond, ...) do { if (cond) { oks++; printf("ok %s\n", name); } else { int e = errno; fails++; printf("FAIL %s: ", name); printf(__VA_ARGS__); printf(" (errno %d)\n", e); } fflush(stdout); } while (0)

static long ms_now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000L + t.tv_nsec / 1000000;
}
static void ms_sleep(long ms) {
    struct timespec t = {ms / 1000, ms % 1000 * 1000000};
    while (nanosleep(&t, &t) && errno == EINTR) {}
}
static int popen_(pid_t p, unsigned f) { return syscall(SYS_pidfd_open, p, f); }
static int psend(int fd, int sig, siginfo_t *si, unsigned f) { return syscall(SYS_pidfd_send_signal, fd, sig, si, f); }
static int pgetfd(int fd, int t, unsigned f) { return syscall(SYS_pidfd_getfd, fd, t, f); }
static int ready(int fd, int ms) { struct pollfd p = {fd, POLLIN, 0}; int r = poll(&p, 1, ms); return r == 1 && (p.revents & POLLIN); }
static int info_pid(int fd) {
    char path[64], buf[512], *q;
    snprintf(path, sizeof path, "/proc/self/fdinfo/%d", fd);
    int f = open(path, O_RDONLY), n = f < 0 ? -1 : read(f, buf, sizeof buf - 1);
    if (f >= 0) close(f);
    if (n <= 0) return -100;
    buf[n] = 0;
    q = strstr(buf, "\nPid:\t");
    return q ? atoi(q + 6) : -101;
}
/* musl의 raw fork와 같은 것(번호 두 개로 돌아와요) */
static pid_t clone3_(struct cargs *a, size_t n) { return syscall(SYS_clone3, a, n); }

static volatile int tid_seen;
static void *thread_main(void *p) { tid_seen = syscall(SYS_gettid); while (tid_seen) ms_sleep(5); return NULL; }

static void t_open(void) {
    int fd = popen_(getpid(), 0);
    char b[8];
    CHECK("open_self", fd >= 0 && (fcntl(fd, F_GETFD) & FD_CLOEXEC), "fd %d", fd);
    CHECK("alive_not_ready", !ready(fd, 0), "ready");
    CHECK("no_read", read(fd, b, 8) == -1 && errno == EINVAL && write(fd, b, 8) == -1 && errno == EINVAL, "read");
    CHECK("fdinfo", info_pid(fd) == getpid(), "%d", info_pid(fd));
    close(fd);
    CHECK("open_bad", popen_(0, 0) == -1 && errno == EINVAL && popen_(-1, 0) == -1 && errno == EINVAL && popen_(getpid(), 1) == -1 && errno == EINVAL && popen_(3999999, 0) == -1 && errno == ESRCH, "bad");
    pthread_t th;
    pthread_create(&th, NULL, thread_main, NULL);
    while (!tid_seen) ms_sleep(5);
    /* 스레드 번호는 안 돼요(리눅스 6.15부터는 ENOENT) */
    CHECK("open_thread", popen_(tid_seen, 0) == -1 && (errno == EINVAL || errno == ENOENT), "thread");
    tid_seen = 0;
    pthread_join(th, NULL);
}

static void *late_exit(void *p) { ms_sleep(120); _exit(5); }

static void t_exit(void) {
    pid_t p = fork();
    if (p == 0) { ms_sleep(100); _exit(7); }
    int fd = popen_(p, 0);
    long t0 = ms_now();
    int r = ready(fd, 5000);
    long dt = ms_now() - t0;
    CHECK("poll_exit", r && dt >= 60 && dt < 2000, "r %d dt %ld", r, dt);
    CHECK("zombie_open", (r = popen_(p, 0)) >= 0 && ready(r, 0), "zombie");
    close(r);
    siginfo_t si;
    memset(&si, 0, sizeof si);
    r = waitid(P_PIDFD, fd, &si, WEXITED | WNOWAIT);
    CHECK("waitid_nowait", r == 0 && si.si_pid == p && si.si_code == CLD_EXITED && si.si_status == 7, "r %d pid %d status %d", r, si.si_pid, si.si_status);
    r = waitid(P_PIDFD, fd, &si, WEXITED);
    CHECK("waitid", r == 0 && si.si_pid == p, "r %d", r);
    CHECK("waitid_again", waitid(P_PIDFD, fd, &si, WEXITED) == -1 && errno == ECHILD, "again");
    CHECK("reaped", info_pid(fd) == -1 && ready(fd, 0) && psend(fd, 0, NULL, 0) == -1 && errno == ESRCH, "info %d", info_pid(fd));
    close(fd);
    /* epoll로 자식 여럿 */
    int ep = epoll_create1(EPOLL_CLOEXEC), fds[4], got = 0;
    pid_t ps[4];
    /* 자는 시간으로 순서를 정하면 바쁜 컴퓨터에서 흔들려요. 파이프로 하나씩 끝나게 해서, 끝난 그 자식만 알려 오는지 봐요. */
    int go[4][2];
    for (int i = 0; i < 4; i++) {
        char c;
        if (pipe(go[i]) != 0) _exit(99);
        ps[i] = fork();
        if (ps[i] == 0) { read(go[i][0], &c, 1); _exit(i); }
        fds[i] = popen_(ps[i], 0);
        struct epoll_event e = {EPOLLIN, {.u32 = i}};
        epoll_ctl(ep, EPOLL_CTL_ADD, fds[i], &e);
    }
    int order[4], n = 0;
    t0 = ms_now();
    int none = epoll_wait(ep, &(struct epoll_event){0}, 1, 30) == 0; /* 아직 아무도 안 끝났어요 */
    write(go[3][1], "x", 1);
    while (n < 4 && ms_now() - t0 < 20000) {
        struct epoll_event e;
        if (epoll_wait(ep, &e, 1, 1000) == 1) {
            int i = e.data.u32, st;
            got += waitpid(ps[i], &st, WNOHANG) == ps[i] && WEXITSTATUS(st) == i;
            order[n++] = i;
            epoll_ctl(ep, EPOLL_CTL_DEL, fds[i], NULL);
            close(fds[i]);
            if (n < 4) write(go[3 - n][1], "x", 1);
        }
    }
    for (int i = 0; i < 4; i++) { close(go[i][0]); close(go[i][1]); }
    CHECK("epoll_children", none && n == 4 && got == 4 && order[0] == 3 && order[1] == 2 && order[2] == 1 && order[3] == 0, "none %d n %d got %d", none, n, got);
    close(ep);
    /* 첫 스레드가 먼저 끝나도 다른 스레드가 살아 있으면 아직이에요 */
    p = fork();
    if (p == 0) {
        pthread_t th;
        pthread_create(&th, NULL, late_exit, NULL);
        syscall(SYS_exit, 0);
    }
    fd = popen_(p, 0);
    int early = ready(fd, 40);
    int late = ready(fd, 3000), st;
    waitpid(p, &st, 0);
    CHECK("whole_group", !early && late && WEXITSTATUS(st) == 5, "early %d late %d status %x", early, late, st);
    close(fd);
    /* NONBLOCK */
    p = fork();
    if (p == 0) { pause(); _exit(0); }
    fd = popen_(p, O_NONBLOCK);
    CHECK("nonblock_flag", fd >= 0 && (fcntl(fd, F_GETFL) & O_NONBLOCK), "fd %d", fd);
    CHECK("nonblock_waitid", waitid(P_PIDFD, fd, &si, WEXITED) == -1 && errno == EAGAIN, "waitid");
    memset(&si, 0xff, sizeof si);
    CHECK("wnohang", waitid(P_PIDFD, fd, &si, WEXITED | WNOHANG) == 0 && si.si_pid == 0, "pid %d", si.si_pid);
    kill(p, SIGKILL);
    CHECK("killed", ready(fd, 3000) && waitid(P_PIDFD, fd, &si, WEXITED) == 0 && si.si_code == CLD_KILLED && si.si_status == SIGKILL, "code %d", si.si_code);
    close(fd);
    CHECK("waitid_not_pidfd", waitid(P_PIDFD, 0, &si, WEXITED) == -1 && errno == EBADF, "fd 0");
}

static volatile sig_atomic_t hits;
static siginfo_t last;
static void on_sig(int s, siginfo_t *si, void *u) { hits++; last = *si; }
static void handle(int sig) {
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = on_sig;
    sa.sa_flags = SA_SIGINFO | SA_RESTART;
    sigaction(sig, &sa, NULL);
}
static int wait_hits(int want, long ms) {
    long end = ms_now() + ms;
    while (hits < want && ms_now() < end) ms_sleep(5);
    return hits >= want;
}

static void t_signal(void) {
    int fd = popen_(getpid(), 0), st;
    siginfo_t si;
    handle(SIGUSR1);
    hits = 0;
    CHECK("send_plain", psend(fd, SIGUSR1, NULL, 0) == 0 && wait_hits(1, 1000) && last.si_code == SI_USER && last.si_pid == getpid(), "code %d", last.si_code);
    memset(&si, 0, sizeof si);
    si.si_signo = SIGUSR1;
    si.si_code = SI_QUEUE;
    si.si_value.sival_int = 42;
    CHECK("send_info", psend(fd, SIGUSR1, &si, 0) == 0 && wait_hits(2, 1000) && last.si_value.sival_int == 42, "val %d", last.si_value.sival_int);
    CHECK("send_mismatch", psend(fd, SIGUSR2, &si, 0) == -1 && errno == EINVAL, "signo");
    CHECK("send_bad", psend(fd, SIGUSR1, NULL, 99) == -1 && errno == EINVAL && psend(0, SIGUSR1, NULL, 0) == -1 && errno == EBADF && psend(fd, 65, NULL, 0) == -1 && errno == EINVAL && psend(999, 0, NULL, 0) == -1 && errno == EBADF, "bad");
    close(fd);
    pid_t p = fork();
    if (p == 0) { pause(); _exit(0); }
    fd = popen_(p, 0);
    si.si_code = SI_USER;
    CHECK("send_forged", psend(fd, SIGUSR1, &si, 0) == -1 && errno == EPERM, "forge");
    if (getuid() == 0) {
        pid_t q = fork();
        if (q == 0) {
            if (setgid(1000) || setuid(1000)) _exit(3);
            int a = psend(fd, SIGTERM, NULL, 0) == -1 && errno == EPERM;
            int b = pgetfd(fd, 1, 0) == -1 && errno == EPERM;
            _exit(a && b ? 0 : 1);
        }
        waitpid(q, &st, 0);
        CHECK("other_user", WIFEXITED(st) && WEXITSTATUS(st) == 0, "status %x", st);
    }
    CHECK("send_term", psend(fd, SIGTERM, NULL, 0) == 0 && waitpid(p, &st, 0) == p && WIFSIGNALED(st) && WTERMSIG(st) == SIGTERM, "status %x", st);
    close(fd);
}

static void t_getfd(void) {
    char path[] = "/tmp/pidfdXXXXXX", b[8] = {0};
    int f = mkstemp(path), go[2], st;
    if (f < 0 || write(f, "abcdef", 6) != 6 || pipe(go)) { CHECK("getfd_setup", 0, "setup"); return; }
    close(f);
    pid_t p = fork();
    if (p == 0) {
        int g = open(path, O_RDONLY);
        dup2(g, 50);
        read(50, b, 2);
        write(go[1], "x", 1);
        pause();
        _exit(0);
    }
    read(go[0], b, 1);
    int fd = popen_(p, 0), mine = pgetfd(fd, 50, 0);
    int n = mine < 0 ? -1 : read(mine, b, 4);
    CHECK("getfd", mine >= 0 && n == 4 && !memcmp(b, "cdef", 4) && (fcntl(mine, F_GETFD) & FD_CLOEXEC), "fd %d n %d", mine, n);
    CHECK("getfd_bad", pgetfd(fd, 49, 0) == -1 && errno == EBADF && pgetfd(fd, -1, 0) == -1 && errno == EBADF && pgetfd(fd, 50, 1) == -1 && errno == EINVAL && pgetfd(0, 0, 0) == -1 && errno == EBADF, "bad");
    kill(p, SIGKILL);
    waitpid(p, &st, 0);
    CHECK("getfd_dead", pgetfd(fd, 50, 0) == -1 && errno == ESRCH, "dead");
    close(fd);
    close(mine);
    close(go[0]);
    close(go[1]);
    unlink(path);
}

/* 프로세스끼리 파일 표·cwd·메모리를 함께 쓰는 일은 Ferrox에 없어요: 되는 척하지 않고 EINVAL (진짜 리눅스에서는 돼요) */
static void t_no_sharing(void) {
    struct utsname u;
    if (uname(&u) || !strstr(u.release, "ferrox")) return;
    unsigned long long flags[] = {CLONE_FILES, CLONE_FS};
    int refused = 0;
    for (int i = 0; i < 2; i++) {
        struct cargs a;
        memset(&a, 0, sizeof a);
        a.flags = flags[i];
        a.exit_signal = SIGCHLD;
        errno = 0;
        pid_t p = clone3_(&a, 64);
        if (p == 0) _exit(0);
        if (p > 0) waitpid(p, NULL, 0);
        refused += p == -1 && errno == EINVAL;
    }
    CHECK("clone3_no_fake_sharing", refused == 2, "refused %d", refused);
}

static void t_clone3(char *self) {
    struct cargs a;
    int fd = -1, st, ptid = 0;
    static int ctid;
    siginfo_t si;
    memset(&a, 0, sizeof a);
    a.flags = C_PIDFD | CLONE_PARENT_SETTID | CLONE_CHILD_SETTID | CLONE_CHILD_CLEARTID;
    a.pidfd = (uintptr_t)&fd;
    a.parent_tid = (uintptr_t)&ptid;
    a.child_tid = (uintptr_t)&ctid;
    a.exit_signal = SIGCHLD;
    pid_t p = clone3_(&a, 64);
    if (p == 0) _exit(ctid == syscall(SYS_getpid) && fcntl(fd < 0 ? 3 : fd, F_GETFD) == -1 ? 11 : 12);
    CHECK("clone3", p > 0 && ptid == p && fd >= 0 && (fcntl(fd, F_GETFD) & FD_CLOEXEC) && info_pid(fd) == p, "p %d ptid %d fd %d", p, ptid, fd);
    memset(&si, 0, sizeof si);
    int r = waitid(P_PIDFD, fd, &si, WEXITED);
    CHECK("clone3_child", r == 0 && si.si_pid == p && si.si_status == 11, "r %d status %d", r, si.si_status);
    close(fd);
    /* 잘못된 부탁들 */
    struct { const char *name; struct cargs a; size_t n; int e; } bad[] = {
        {"clone3_small", {.exit_signal = SIGCHLD}, 63, EINVAL},
        {"clone3_huge", {.exit_signal = SIGCHLD}, 8192, E2BIG},
        {"clone3_tail", {.exit_signal = SIGCHLD, .extra = {0, 1}}, sizeof(struct cargs), E2BIG},
        {"clone3_flags", {.flags = 1ULL << 40, .exit_signal = SIGCHLD}, 88, EINVAL},
        {"clone3_exit_signal", {.exit_signal = 65}, 88, EINVAL},
        {"clone3_stack", {.exit_signal = SIGCHLD, .stack_size = 4096}, 88, EINVAL},
        {"clone3_thread_alone", {.flags = CLONE_THREAD}, 88, EINVAL},
        {"clone3_sighand_alone", {.flags = CLONE_SIGHAND, .exit_signal = SIGCHLD}, 88, EINVAL},
        {"clone3_thread_signal", {.flags = CLONE_THREAD | CLONE_SIGHAND | CLONE_VM, .exit_signal = SIGCHLD}, 88, EINVAL},
        {"clone3_set_tid", {.exit_signal = SIGCHLD, .set_tid_size = 1}, 88, EINVAL},
        {"clone3_pidfd_ptr", {.flags = C_PIDFD, .pidfd = 8, .exit_signal = SIGCHLD}, 88, EFAULT},
    };
    for (size_t i = 0; i < sizeof bad / sizeof *bad; i++) {
        errno = 0;
        p = clone3_(&bad[i].a, bad[i].n);
        if (p == 0) _exit(0);
        CHECK(bad[i].name, p == -1 && errno == bad[i].e, "p %d", p);
        if (p > 0) waitpid(p, &st, __WALL);
    }
    /* 0으로 채운 꼬리는 괜찮아요 */
    memset(&a, 0, sizeof a);
    a.exit_signal = SIGCHLD;
    p = clone3_(&a, sizeof a);
    if (p == 0) _exit(3);
    CHECK("clone3_zero_tail", p > 0 && waitpid(p, &st, 0) == p && WEXITSTATUS(st) == 3, "p %d", p);
    /* CLONE_CLEAR_SIGHAND: 처리 함수는 기본으로, 무시는 그대로 */
    handle(SIGUSR1);
    signal(SIGUSR2, SIG_IGN);
    memset(&a, 0, sizeof a);
    a.flags = C_CLEAR_SIGHAND;
    a.exit_signal = SIGCHLD;
    p = clone3_(&a, 88);
    if (p == 0) {
        struct sigaction x, y;
        sigaction(SIGUSR1, NULL, &x);
        sigaction(SIGUSR2, NULL, &y);
        _exit(x.sa_handler == SIG_DFL && y.sa_handler == SIG_IGN ? 0 : 1);
    }
    CHECK("clear_sighand", p > 0 && waitpid(p, &st, 0) == p && st == 0, "p %d status %x", p, st);

    /* 끝날 때 다른 시그널: 보통 wait에는 안 보이고 __WALL이나 __WCLONE이 있어야 해요 */
    hits = 0;
    memset(&a, 0, sizeof a);
    a.exit_signal = SIGUSR1;
    p = clone3_(&a, 88);
    if (p == 0) _exit(21);
    CHECK("exit_signal", wait_hits(1, 3000) && last.si_signo == SIGUSR1 && last.si_code == CLD_EXITED && last.si_pid == p && last.si_status == 21, "hits %d", hits);
    CHECK("exit_signal_hidden", waitpid(p, &st, WNOHANG) == -1 && errno == ECHILD, "plain wait");
    CHECK("exit_signal_wclone", waitpid(p, &st, __WCLONE) == p && WEXITSTATUS(st) == 21, "status %x", st);
    a.exit_signal = 0;
    p = clone3_(&a, 88);
    if (p == 0) _exit(22);
    CHECK("exit_signal_none", waitpid(p, &st, __WALL) == p && WEXITSTATUS(st) == 22, "status %x", st);
    /* exec하면 SIGCHLD로 돌아가요 */
    hits = 0;
    a.exit_signal = SIGUSR1;
    p = clone3_(&a, 88);
    if (p == 0) { execl(self, self, "exit", "23", NULL); _exit(9); }
    CHECK("exit_signal_exec", waitpid(p, &st, __WALL) == p && WEXITSTATUS(st) == 23 && hits == 0, "status %x hits %d", st, hits);

    /* 예전 clone도 CLONE_PIDFD */
    fd = -1;
    p = syscall(SYS_clone, C_PIDFD | SIGCHLD, 0, &fd, 0, 0);
    if (p == 0) _exit(31);
    CHECK("clone_pidfd", p > 0 && fd >= 0 && ready(fd, 3000) && waitpid(p, &st, 0) == p && WEXITSTATUS(st) == 31, "p %d fd %d", p, fd);
    close(fd);
    int both = syscall(SYS_clone, C_PIDFD | CLONE_PARENT_SETTID | SIGCHLD, 0, &fd, 0, 0);
    if (both == 0) _exit(0);
    CHECK("clone_pidfd_settid", both == -1 && errno == EINVAL, "r %d", both);
    /* CLONE_PARENT: 손자가 아니라 자식으로 */
    int pi[2];
    pipe(pi);
    p = fork();
    if (p == 0) {
        memset(&a, 0, sizeof a);
        a.flags = CLONE_PARENT;
        pid_t q = clone3_(&a, 88);
        if (q == 0) { ms_sleep(50); _exit(getppid() == p ? 0 : 41); }
        write(pi[1], &q, sizeof q);
        _exit(waitpid(q, &st, 0) == -1 && errno == ECHILD ? 0 : 1);
    }
    pid_t q = -1;
    read(pi[0], &q, sizeof q);
    waitpid(p, &st, 0);
    int st2 = 0;
    CHECK("clone_parent", st == 0 && q > 0 && waitpid(q, &st2, 0) == q && WEXITSTATUS(st2) == 41, "status %x q %d %x", st, q, st2);
    close(pi[0]);
    close(pi[1]);
    /* 번호가 모자라면 자식 없이 실패해야 해요 */
    int opened[2048], n = 0;
    while (n < 2048 && (opened[n] = dup(1)) >= 0) n++;
    fd = -1;
    memset(&a, 0, sizeof a);
    a.flags = C_PIDFD;
    a.pidfd = (uintptr_t)&fd;
    a.exit_signal = SIGCHLD;
    if (n < 2048) {
        p = clone3_(&a, 88);
        if (p == 0) _exit(0);
        int e = errno;
        CHECK("clone3_emfile", p == -1 && e == EMFILE && waitpid(-1, &st, WNOHANG) == -1 && errno == ECHILD, "p %d e %d", p, e);
    }
    while (n > 0) close(opened[--n]);
}

static void *shared;
static void t_vfork(char *self) {
    /* 부모는 자식이 끝나거나 exec할 때까지 멈춰 있어요 */
    int st;
    long t0 = ms_now();
    pid_t p = vfork();
    if (p == 0) {
        struct timespec t = {0, 150000000};
        nanosleep(&t, NULL);
        *(volatile int *)shared = 1;
        _exit(4);
    }
    long dt = ms_now() - t0;
    int saw = *(volatile int *)shared;
    CHECK("vfork_waits", saw == 1 && dt >= 140 && waitpid(p, &st, 0) == p && WEXITSTATUS(st) == 4, "saw %d dt %ld", saw, dt);
    t0 = ms_now();
    p = vfork();
    if (p == 0) { execl(self, self, "sleep", "400", NULL); _exit(9); }
    dt = ms_now() - t0;
    int alive = waitpid(p, &st, WNOHANG) == 0;
    CHECK("vfork_exec", alive && dt < 380 && waitpid(p, &st, 0) == p && st == 0, "alive %d dt %ld", alive, dt);
    /* 기다리는 부모도 SIGKILL로는 바로 끝나요 */
    p = fork();
    if (p == 0) {
        if (vfork() == 0) { struct timespec t = {3, 0}; nanosleep(&t, NULL); _exit(0); }
        _exit(1);
    }
    ms_sleep(100);
    t0 = ms_now();
    kill(p, SIGKILL);
    waitpid(p, &st, 0);
    dt = ms_now() - t0;
    CHECK("vfork_killed", WIFSIGNALED(st) && WTERMSIG(st) == SIGKILL && dt < 900, "status %x dt %ld", st, dt);
    /* 막지 않은 시그널은 풀려난 뒤에 와요 */
    handle(SIGUSR1);
    hits = 0;
    pid_t me = getpid();
    p = vfork();
    if (p == 0) {
        kill(me, SIGUSR1);
        struct timespec t = {0, 60000000};
        nanosleep(&t, NULL);
        *(volatile int *)shared = 2;
        _exit(0);
    }
    saw = *(volatile int *)shared;
    CHECK("vfork_signal", saw == 2 && wait_hits(1, 1000), "saw %d hits %d", saw, hits);
    waitpid(p, &st, 0);
}

static int outside(pid_t pid) {
    siginfo_t si;
    int fd = popen_(pid, 0);
    CHECK("policy_open", fd == -1 && errno == EPERM, "fd %d", fd);
    memset(&si, 0, sizeof si);
    si.si_code = SI_QUEUE;
    CHECK("policy_sigqueue", syscall(SYS_rt_sigqueueinfo, pid, SIGTERM, &si) == -1 && errno == EPERM, "sigqueue");
    CHECK("policy_tgsigqueue", syscall(SYS_rt_tgsigqueueinfo, pid, pid, SIGTERM, &si) == -1 && errno == EPERM, "tgsigqueue");
    /* 안에서 만든 자식은 돼요 */
    pid_t p = fork();
    if (p == 0) { pause(); _exit(0); }
    fd = popen_(p, 0);
    int st, r = psend(fd, SIGTERM, NULL, 0);
    CHECK("policy_inside", fd >= 0 && r == 0 && waitpid(p, &st, 0) == p && WTERMSIG(st) == SIGTERM, "fd %d r %d", fd, r);
    /* 물려받은 pidfd(9번)로도 바깥은 못 건드려요 */
    if (fcntl(9, F_GETFD) != -1) {
        CHECK("policy_inherited_signal", psend(9, SIGTERM, NULL, 0) == -1 && errno == EPERM, "inherited");
        CHECK("policy_inherited_getfd", pgetfd(9, 0, 0) == -1 && errno == EPERM, "inherited");
    }
    printf("cpidfd: %d ok, %d fail\n", oks, fails);
    return fails ? 1 : 0;
}

/* PID 프로세스의 파일 번호 n을 가져와 봐요: cpidfd steal PID n */
static int steal(pid_t pid, int n) {
    ms_sleep(300); /* sh가 자식을 exec할 때까지 */
    int fd = popen_(pid, 0), got = pgetfd(fd, n, 0);
    if (got >= 0) printf("steal ok\n");
    else printf("steal refused %d\n", errno);
    return got < 0;
}

/* 바깥 프로세스 PID의 pidfd를 9번에 열어 두고 명령을 실행해요: cpidfd with PID 명령 ... */
static int with(pid_t pid, char **argv) {
    int fd = popen_(pid, 0);
    if (fd < 0 || dup2(fd, 9) != 9) return 100;
    execvp(argv[0], argv);
    return 101;
}

int main(int argc, char **argv) {
    if (argc == 3 && !strcmp(argv[1], "exit")) return atoi(argv[2]);
    if (argc == 3 && !strcmp(argv[1], "sleep")) { ms_sleep(atoi(argv[2])); return 0; }
    if (argc == 3 && !strcmp(argv[1], "outside")) return outside(atoi(argv[2]));
    if (argc == 4 && !strcmp(argv[1], "steal")) return steal(atoi(argv[2]), atoi(argv[3]));
    if (argc > 3 && !strcmp(argv[1], "with")) return with(atoi(argv[2]), argv + 3);
    shared = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    t_open();
    t_exit();
    t_signal();
    t_getfd();
    t_clone3("/proc/self/exe");
    t_no_sharing();
    t_vfork("/proc/self/exe");
    printf("cpidfd: %d ok, %d fail\n", oks, fails);
    return fails ? 1 : 0;
}
