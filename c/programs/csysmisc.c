/* (48단계) 그 밖의 시스템 호출 시험: robust futex, sendmmsg/recvmmsg, epoll_pwait2, sched_setattr, kcmp, membarrier,
 * ioprio, pkey, mremap, madvise, msync, getrusage/times. 하나마다 "ok 이름" 또는 "FAIL 이름: 까닭",
 * 마지막에 "csysmisc: N ok, M fail".
 *   csysmisc host   이 커널에만 있는 성질은 빼요(진짜 리눅스에서 견줄 때)
 *   csysmisc probe  0~462번을 하나씩(위험한 것은 빼고) 불러 ENOSYS가 아닌 것을 세요
 *   csysmisc fuzz [바퀴] [씨앗]  uid 1000으로 아무 번호에 경계 값들을 넣어요. 커널이 살아 있으면 끝까지 와요. */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <mqueue.h>
#include <netinet/in.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/times.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int oks, fails, host;
#define CHECK(name, cond, ...) do { int c_ = !!(cond); int e_ = errno; if (c_) { oks++; printf("ok %s\n", name); } else { fails++; printf("FAIL %s: ", name); printf(__VA_ARGS__); printf(" (errno %d)\n", e_); } fflush(stdout); } while (0)
#define PG 4096UL

static long ms_now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000L + t.tv_nsec / 1000000;
}

static void burn(int ms) {
    struct timespec t;
    long until;
    clock_gettime(CLOCK_THREAD_CPUTIME_ID, &t);
    until = t.tv_sec * 1000L + t.tv_nsec / 1000000 + ms;
    volatile unsigned x = 0;
    do {
        for (int i = 0; i < 200000; i++) x += i;
        clock_gettime(CLOCK_THREAD_CPUTIME_ID, &t);
    } while (t.tv_sec * 1000L + t.tv_nsec / 1000000 < until);
}

/* ---- robust futex ---- */
static pthread_mutex_t rm;
static void *dies_holding(void *a) { pthread_mutex_lock(&rm); return a; }
static void *waits_owner(void *a) {
    int r = pthread_mutex_lock(&rm);
    *(int *)a = r;
    if (r == EOWNERDEAD) { pthread_mutex_consistent(&rm); pthread_mutex_unlock(&rm); }
    return NULL;
}
static void *dies_slowly(void *a) { pthread_mutex_lock(&rm); usleep(200000); return a; }

static void robust_init(pthread_mutex_t *m, int shared) {
    pthread_mutexattr_t at;
    pthread_mutexattr_init(&at);
    pthread_mutexattr_setrobust(&at, PTHREAD_MUTEX_ROBUST);
    if (shared) pthread_mutexattr_setpshared(&at, PTHREAD_PROCESS_SHARED);
    pthread_mutex_init(m, &at);
}

struct rnode { struct rnode *next; uint32_t futex; };
struct rhead { struct rnode *next; long offset; struct rnode *pending; };

static void t_robust(void) {
    pthread_t t, w;
    robust_init(&rm, 0);
    pthread_create(&t, NULL, dies_holding, NULL);
    pthread_join(t, NULL);
    int r = pthread_mutex_lock(&rm);
    CHECK("robust_thread_exit", r == EOWNERDEAD, "lock %d", r);
    if (r == EOWNERDEAD) pthread_mutex_consistent(&rm);
    pthread_mutex_unlock(&rm);
    int got = -1;
    pthread_create(&t, NULL, dies_slowly, NULL);
    usleep(50000);
    pthread_create(&w, NULL, waits_owner, &got);
    pthread_join(t, NULL);
    pthread_join(w, NULL);
    CHECK("robust_wakes_waiter", got == EOWNERDEAD, "lock %d", got);
    /* 프로세스 사이: 쥔 채로 SIGKILL, exec */
    pthread_mutex_t *sm = mmap(NULL, PG, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    robust_init(sm, 1);
    for (int how = 0; how < 2; how++) {
        int p[2];
        pipe(p);
        fflush(stdout);
        pid_t c = fork();
        if (c == 0) {
            pthread_mutex_lock(sm);
            write(p[1], "x", 1);
            if (how) { execl("/proc/self/exe", "csysmisc", "sleep", NULL); _exit(9); }
            pause();
        }
        char x;
        read(p[0], &x, 1);
        if (how == 0) kill(c, SIGKILL);
        r = pthread_mutex_lock(sm);
        CHECK(how ? "robust_exec" : "robust_sigkill", r == EOWNERDEAD, "lock %d", r);
        if (r == EOWNERDEAD) pthread_mutex_consistent(sm);
        pthread_mutex_unlock(sm);
        kill(c, SIGKILL);
        waitpid(c, NULL, 0);
        close(p[0]); close(p[1]);
    }
    /* 목록 주소를 돌려주나요, 길이 검사, 그리고 엉터리 목록이 커널을 해치지 않나요 */
    struct rhead *old = NULL;
    size_t len = 0;
    long g = syscall(SYS_get_robust_list, 0, &old, &len);
    CHECK("get_robust_list", g == 0 && len == 24, "r %ld len %zu", g, len);
    errno = 0;
    CHECK("set_robust_list_len", syscall(SYS_set_robust_list, old, 23) == -1 && errno == EINVAL, "len 23");
    int bad = 0;
    for (int i = 0; i < 6; i++) {
        fflush(stdout);
        pid_t c = fork();
        if (c == 0) {
            static struct rhead h;
            static struct rnode n[3];
            uint32_t me = syscall(SYS_gettid);
            h.offset = offsetof(struct rnode, futex);
            h.next = n;
            n[0].next = &n[1]; n[1].next = (struct rnode *)&h;
            n[0].futex = n[1].futex = me;
            if (i == 1) n[1].next = n;                                  /* 고리 */
            if (i == 2) n[0].next = (struct rnode *)0x10;               /* 없는 주소 */
            if (i == 3) h.next = (struct rnode *)0xffff800000000000UL;  /* 커널 주소 */
            if (i == 4) h.offset = 0x7fffffffffffffffL;                 /* 넘침 */
            if (i == 5) h.pending = (struct rnode *)0xffffffffffffff00UL;
            syscall(SYS_set_robust_list, i == 0 ? (void *)0xffffffff80000000UL : &h, 24);
            _exit(7);
        }
        int st;
        waitpid(c, &st, 0);
        bad += !(WIFEXITED(st) && WEXITSTATUS(st) == 7);
    }
    CHECK("robust_bad_lists", bad == 0, "%d", bad);
}

/* ---- sendmmsg / recvmmsg ---- */
static void t_mmsg(int family, const char *tag) {
    char name[64];
    int a, b;
    if (family == AF_UNIX) {
        int p[2];
        socketpair(AF_UNIX, SOCK_DGRAM, 0, p);
        a = p[0]; b = p[1];
    } else {
        a = socket(AF_INET, SOCK_DGRAM, 0);
        b = socket(AF_INET, SOCK_DGRAM, 0);
        struct sockaddr_in s = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
        socklen_t l = sizeof s;
        bind(b, (void *)&s, sizeof s);
        getsockname(b, (void *)&s, &l);
        connect(a, (void *)&s, sizeof s);
    }
    char *text[3] = {"one", "three", "seventeen"}, in[4][32] = {{0}};
    struct iovec so[3], ro[4];
    struct mmsghdr sm[3], rm_[4];
    memset(sm, 0, sizeof sm);
    memset(rm_, 0, sizeof rm_);
    for (int i = 0; i < 3; i++) { so[i] = (struct iovec){text[i], strlen(text[i])}; sm[i].msg_hdr.msg_iov = &so[i]; sm[i].msg_hdr.msg_iovlen = 1; }
    for (int i = 0; i < 4; i++) { ro[i] = (struct iovec){in[i], 31}; rm_[i].msg_hdr.msg_iov = &ro[i]; rm_[i].msg_hdr.msg_iovlen = 1; }
    int s = sendmmsg(a, sm, 3, 0);
    snprintf(name, sizeof name, "sendmmsg_%s", tag);
    CHECK(name, s == 3 && sm[2].msg_len == 9, "r %d len %u", s, sm[2].msg_len);
    usleep(20000);
    int r = recvmmsg(b, rm_, 4, MSG_WAITFORONE, NULL);
    snprintf(name, sizeof name, "recvmmsg_%s", tag);
    CHECK(name, r == 3 && rm_[1].msg_len == 5 && strcmp(in[2], "seventeen") == 0, "r %d %s", r, in[2]);
    errno = 0;
    r = recvmmsg(b, rm_, 4, MSG_DONTWAIT, NULL);
    snprintf(name, sizeof name, "recvmmsg_empty_%s", tag);
    CHECK(name, r == -1 && errno == EAGAIN, "r %d", r);
    if (family == AF_INET) {
        /* 시간 제한은 한 통 받을 때마다 봐요: 50 ms 간격으로 오면 120 ms 뒤에 멈춰요. */
        fflush(stdout);
        pid_t c = fork();
        if (c == 0) { for (int i = 0; i < 20; i++) { usleep(50000); send(a, "tick", 4, 0); } _exit(0); }
        struct timespec to = {0, 120000000};
        for (int i = 0; i < 4; i++) rm_[i].msg_hdr.msg_flags = 0;
        struct mmsghdr many[16];
        memset(many, 0, sizeof many);
        for (int i = 0; i < 16; i++) { many[i].msg_hdr.msg_iov = &ro[0]; many[i].msg_hdr.msg_iovlen = 1; }
        r = recvmmsg(b, many, 16, 0, &to);
        CHECK("recvmmsg_timeout", r >= 1 && r < 16, "r %d", r);
        kill(c, SIGKILL);
        waitpid(c, NULL, 0);
        errno = 0;
        CHECK("sendmmsg_badfd", sendmmsg(999, sm, 3, 0) == -1 && errno == EBADF, "fd 999");
    }
    close(a); close(b);
}

static void t_epoll(void) {
    int p[2], ep = epoll_create1(0);
    pipe(p);
    struct epoll_event e = {.events = EPOLLIN, .data.u32 = 77}, out[2];
    epoll_ctl(ep, EPOLL_CTL_ADD, p[0], &e);
    struct timespec t = {0, 60000000}, bad = {0, 1000000000}, zero = {0, 0};
    long t0 = ms_now();
    long r = syscall(441, ep, out, 2, &t, NULL, 8);
    long dt = ms_now() - t0;
    CHECK("epoll_pwait2_timeout", r == 0 && dt >= 50 && dt < 2000, "r %ld dt %ld", r, dt);
    errno = 0;
    CHECK("epoll_pwait2_einval", syscall(441, ep, out, 2, &bad, NULL, 8) == -1 && errno == EINVAL, "nsec");
    write(p[1], "x", 1);
    CHECK("epoll_pwait2_ready", syscall(441, ep, out, 2, NULL, NULL, 8) == 1 && out[0].data.u32 == 77 && syscall(441, ep, out, 2, &zero, NULL, 8) == 1, "ready");
    close(p[0]); close(p[1]); close(ep);
}

/* ---- 스케줄링, kcmp, membarrier, ioprio, pkey ---- */
struct attr { uint32_t size, policy; uint64_t flags; int32_t nice; uint32_t prio; uint64_t rt, dl, per; uint32_t umin, umax; };

static int sched_user(void) {
    struct attr a = {.size = 48, .policy = 0, .nice = 3};
    if (setuid(1000)) return 1;
    if (syscall(314, 0, &a, 0)) return 2;
    a.nice = -5;
    errno = 0;
    if (syscall(314, 0, &a, 0) != -1 || errno != EPERM) return 3;
    a.nice = 5; a.policy = 1; a.prio = 10;
    errno = 0;
    if (syscall(314, 0, &a, 0) != -1 || errno != EPERM) return 4;
    errno = 0;
    if (syscall(314, getppid(), &(struct attr){.size = 48, .nice = 5}, 0) != -1 || errno != EPERM) return 5;
    return 0;
}

static int run(int (*f)(void)) {
    fflush(stdout);
    pid_t c = fork();
    if (c == 0) _exit(f());
    int st = -1;
    waitpid(c, &st, 0);
    return WIFEXITED(st) ? WEXITSTATUS(st) : 1000;
}

static int sched_root(void) {
    struct attr a = {.size = sizeof a, .policy = 3, .nice = 7}, g;
    memset(&g, 0xff, sizeof g);
    if (syscall(314, 0, &a, 0)) return 1;
    if (syscall(315, 0, &g, sizeof g, 0)) return 2;
    if (g.policy != 3 || g.nice != 7 || g.size != sizeof g || g.prio != 0) return 3;
    if (sched_getscheduler(0) == 0 && syscall(SYS_sched_getscheduler, 0) != 3) return 4;
    if (getpriority(PRIO_PROCESS, 0) != 7) return 5;
    a.size = 200;
    char big[200] = {0};
    memcpy(big, &a, sizeof a);
    if (syscall(314, 0, big, 0)) return 6;          /* 뒤가 0이면 괜찮아요 */
    big[150] = 1;
    errno = 0;
    if (syscall(314, 0, big, 0) != -1 || errno != E2BIG) return 7;
    errno = 0;
    if (syscall(315, 0, &g, 20, 0) != -1 || errno != EINVAL) return 8;
    return 0;
}

static void *nothing(void *a) { usleep(100000); return a; }

static int kcmp_user(void) {
    pid_t p = getppid();
    if (setuid(1000)) return 1;
    errno = 0;
    return syscall(SYS_kcmp, getpid(), p, 1, 0, 0) == -1 && errno == EPERM ? 0 : 2;
}

static void t_sched(void) {
    int e = run(sched_root);
    CHECK("sched_attr", e == 0, "step %d", e);
    e = run(sched_user);
    CHECK("sched_attr_user", e == 0, "step %d", e);
    int me = getpid(), fd = dup(1), other = open("/dev/null", O_RDONLY);
    CHECK("kcmp_file", syscall(SYS_kcmp, me, me, 0, 1, fd) == 0 && syscall(SYS_kcmp, me, me, 0, 1, other) > 0, "dup");
    long x = syscall(SYS_kcmp, me, me, 0, 1, other), y = syscall(SYS_kcmp, me, me, 0, other, 1);
    CHECK("kcmp_order", x + y == 3, "%ld %ld", x, y);
    fflush(stdout);
    pid_t n = fork();
    if (n == 0) {
        setpgid(0, 0);
        pid_t k = fork();
        if (k == 0) { pause(); _exit(0); }
        setpgid(k, getpid());
        int bad = setpriority(PRIO_PGRP, 0, 7) || getpriority(PRIO_PROCESS, k) != 7 || getpriority(PRIO_PROCESS, 0) != 7 || getpriority(PRIO_PGRP, getpid()) != 7;
        errno = 0;
        bad |= (setpriority(3, 0, 1) != -1 || errno != EINVAL) << 1;
        kill(k, SIGKILL);
        _exit(bad);
    }
    int ps = -1;
    waitpid(n, &ps, 0);
    CHECK("setpriority_group", ps == 0, "st %x", ps);
    errno = 0;
    CHECK("kcmp_badfd", syscall(SYS_kcmp, me, me, 0, 1, 777) == -1 && errno == EBADF, "777");
    fflush(stdout);
    pid_t c = fork();
    if (c == 0) { pause(); _exit(0); }
    CHECK("kcmp_fork", syscall(SYS_kcmp, me, c, 0, 1, 1) == 0 && syscall(SYS_kcmp, me, c, 1, 0, 0) > 0 && syscall(SYS_kcmp, me, c, 2, 0, 0) > 0 && syscall(SYS_kcmp, me, me, 1, 0, 0) == 0, "fork");
    kill(c, SIGKILL);
    waitpid(c, NULL, 0);
    e = run(kcmp_user);
    CHECK("kcmp_needs_access", e == 0, "step %d", e);
    errno = 0;
    CHECK("kcmp_type", syscall(SYS_kcmp, me, me, 99, 0, 0) == -1 && errno == EINVAL, "99");
    close(fd); close(other);

    long q = syscall(SYS_membarrier, 0, 0);
    CHECK("membarrier_query", q > 0 && (q & 25) == 25, "%ld", q);
    fflush(stdout);
    c = fork();   /* 등록은 exec 때 사라지고 fork로는 이어져요. 새 프로세스에서 시험해요. */
    if (c == 0) {
        char *a[] = {"csysmisc", "membarrier", NULL};
        execv("/proc/self/exe", a);
        _exit(99);
    }
    int st = -1;
    waitpid(c, &st, 0);
    CHECK("membarrier", st == 0, "step %d", st >> 8);

    errno = 0;
    CHECK("ioprio", syscall(SYS_ioprio_set, 1, 0, (2 << 13) | 6) == 0 && syscall(SYS_ioprio_get, 1, 0) == ((2 << 13) | 6), "get %ld", syscall(SYS_ioprio_get, 1, 0));
    errno = 0;
    CHECK("ioprio_einval", syscall(SYS_ioprio_set, 1, 0, 5 << 13) == -1 && errno == EINVAL && syscall(SYS_ioprio_set, 9, 0, 2 << 13) == -1 && errno == EINVAL, "bad");
    errno = 0;
    CHECK("ioprio_esrch", syscall(SYS_ioprio_get, 1, 999999) == -1 && errno == ESRCH, "999999");
    syscall(SYS_ioprio_set, 1, 0, 0);

    if (!host) {
        errno = 0;
        CHECK("pkey_none", syscall(SYS_pkey_alloc, 0, 0) == -1 && errno == ENOSPC, "alloc");
        char *m = mmap(NULL, PG, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        int ok = syscall(SYS_pkey_mprotect, m, PG, PROT_READ | PROT_WRITE, -1) == 0;
        m[0] = 1;
        CHECK("pkey_mprotect_none", ok && syscall(SYS_pkey_mprotect, m, PG, PROT_READ, 1) == -1 && errno == EINVAL, "mprotect");
        munmap(m, PG);
    }
}

static int membarrier_child(void) {
    errno = 0;
    if (syscall(SYS_membarrier, 8, 0) != -1 || errno != EPERM) return 1;  /* 등록 전 */
    if (syscall(SYS_membarrier, 16, 0)) return 2;
    pthread_t t[3];
    for (int i = 0; i < 3; i++) pthread_create(&t[i], NULL, nothing, NULL);
    for (int i = 0; i < 200; i++) if (syscall(SYS_membarrier, 8, 0)) return 3;
    if (syscall(SYS_membarrier, 1, 0)) return 4;
    for (int i = 0; i < 3; i++) pthread_join(t[i], NULL);
    errno = 0;
    if (syscall(SYS_membarrier, 8, 5) != -1 || errno != EINVAL) return 5;
    errno = 0;
    if (syscall(SYS_membarrier, 1 << 20, 0) != -1 || errno != EINVAL) return 6;
    return 0;
}

/* ---- 메모리 ---- */
static int touch_dies(volatile char *p) {
    fflush(stdout);
    pid_t c = fork();
    if (c == 0) { signal(SIGSEGV, SIG_DFL); (void)*p; _exit(0); }
    int st;
    waitpid(c, &st, 0);
    return !(WIFEXITED(st) && WEXITSTATUS(st) == 0);
}

static int as_limit(void) {
    struct rlimit l = {64 << 20, 64 << 20};
    char *m = mmap(NULL, 4 << 20, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (setrlimit(RLIMIT_AS, &l)) return 1;
    errno = 0;
    if (mremap(m, 4 << 20, 200 << 20, MREMAP_MAYMOVE) != MAP_FAILED || errno != ENOMEM) return 2;
    m[0] = 1;
    return m[0] == 1 ? 0 : 3;
}

static void t_mem(void) {
    char *m = mmap(NULL, 8 * PG, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    for (int i = 0; i < 8; i++) m[i * PG] = 'a' + i;
    /* 뒤를 막아서 옮길 수밖에 없게 해요. */
    char *wall = mmap(m + 8 * PG, PG, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
    errno = 0;
    CHECK("mremap_nomove_enomem", mremap(m, 8 * PG, 16 * PG, 0) == MAP_FAILED && errno == ENOMEM, "in place");
    char *n = mremap(m, 8 * PG, 64 * PG, MREMAP_MAYMOVE);
    int same = n != MAP_FAILED;
    for (int i = 0; same && i < 8; i++) same = n[i * PG] == 'a' + i;
    for (int i = 8; same && i < 64; i++) same = n[i * PG] == 0;
    CHECK("mremap_grow_move", same && n != m && touch_dies(m), "n %p m %p", n, m);
    char *g = mremap(n, 64 * PG, 65 * PG, 0);
    CHECK("mremap_grow_in_place", g == n && g[64 * PG] == 0, "g %p", g);
    char *s = mremap(n, 65 * PG, 2 * PG, 0);
    CHECK("mremap_shrink", s == n && s[PG] == 'b' && touch_dies(s + 2 * PG), "s %p", s);
    /* 고정 자리: 있던 것은 사라져요 */
    char *t = mmap(NULL, 4 * PG, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    memset(t, 'z', 4 * PG);
    char *f = mremap(s, 2 * PG, 4 * PG, MREMAP_MAYMOVE | MREMAP_FIXED, t);
    CHECK("mremap_fixed", f == t && f[0] == 'a' && f[PG] == 'b' && f[2 * PG] == 0 && f[3 * PG] == 0, "f %p", f);
    errno = 0;
    CHECK("mremap_overlap", mremap(f, 2 * PG, 2 * PG, MREMAP_MAYMOVE | MREMAP_FIXED, f + PG) == MAP_FAILED && errno == EINVAL, "overlap");
    errno = 0;
    CHECK("mremap_kernel_target", mremap(f, PG, PG, MREMAP_MAYMOVE | MREMAP_FIXED, (void *)0xffff800000000000UL) == MAP_FAILED && (errno == EINVAL || errno == ENOMEM), "kernel");
    errno = 0;
    CHECK("mremap_unmapped", mremap(s, PG, 2 * PG, MREMAP_MAYMOVE) == MAP_FAILED && errno == EFAULT, "hole");
    errno = 0;
    CHECK("mremap_wrap", mremap(f, PG, ~0UL - 100, MREMAP_MAYMOVE) == MAP_FAILED && (errno == EINVAL || errno == ENOMEM), "huge");
    /* fork로 나눠 쓰는 페이지를 옮겨도 서로 안 보여야 해요(COW 표시가 따라와야 해요) */
    fflush(stdout);
    int p[2];
    pipe(p);
    pid_t c = fork();
    if (c == 0) {
        char x;
        read(p[0], &x, 1);
        _exit(f[0] == 'a' && f[PG] == 'b' ? 0 : 1);
    }
    char *w = mremap(f, 4 * PG, 8 * PG, MREMAP_MAYMOVE);
    w[0] = 'Q'; w[PG] = 'R';
    write(p[1], "x", 1);
    int st = -1;
    waitpid(c, &st, 0);
    CHECK("mremap_cow", w != MAP_FAILED && st == 0 && w[0] == 'Q' && w[2 * PG] == 0, "st %x", st);
    /* 공유 매핑은 같은 페이지로 옮겨요 */
    char *sh = mmap(NULL, 2 * PG, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    strcpy(sh, "shared");
    c = fork();
    if (c == 0) {
        char *to = mmap(NULL, 2 * PG, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        char *z = mremap(sh, 2 * PG, 2 * PG, MREMAP_MAYMOVE | MREMAP_FIXED, to);
        if (z != to || strcmp(z, "shared")) _exit(1);
        strcpy(z, "moved");
        _exit(0);
    }
    waitpid(c, &st, 0);
    CHECK("mremap_shared", st == 0 && strcmp(sh, "moved") == 0, "st %x %s", st, sh);
    /* 큰 realloc 여러 번: 내용이 그대로 */
    size_t size = 1 << 20;
    unsigned char *r = malloc(size);
    memset(r, 0x5a, size);
    int good = 1;
    for (int i = 0; i < 6; i++) {
        r = realloc(r, size * 2);
        good &= r && r[0] == 0x5a && r[size - 1] == 0x5a;
        if (!r) break;
        memset(r + size, 0x5a, size);
        size *= 2;
    }
    free(r);
    CHECK("realloc_big", good, "size %zu", size);
    int e = run(as_limit);
    CHECK("mremap_rlimit_as", e == 0, "step %d", e);
    munmap(wall, PG);

    /* madvise */
    char *d = mmap(NULL, 4 * PG, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    memset(d, 'x', 4 * PG);
    CHECK("madvise_dontneed_zero", madvise(d + PG, 2 * PG, MADV_DONTNEED) == 0 && d[0] == 'x' && d[PG] == 0 && d[2 * PG] == 0 && d[3 * PG] == 'x', "%d %d", d[PG], d[3 * PG]);
    strcpy(sh, "keep");
    CHECK("madvise_dontneed_shared", madvise(sh, PG, MADV_DONTNEED) == 0 && strcmp(sh, "keep") == 0, "%s", sh);
    CHECK("madvise_hints", madvise(d, 4 * PG, MADV_WILLNEED) == 0 && madvise(d, 4 * PG, MADV_RANDOM) == 0 && madvise(d, 4 * PG, MADV_FREE) == 0, "hints");
    errno = 0;
    CHECK("madvise_bad", madvise(d + 1, PG, MADV_NORMAL) == -1 && errno == EINVAL && madvise(d, PG, 12345) == -1 && errno == EINVAL, "bad");
    munmap(d + PG, PG);
    errno = 0;
    CHECK("madvise_hole", madvise(d, 4 * PG, MADV_DONTNEED) == -1 && errno == ENOMEM && d[0] == 0 && d[3 * PG] == 0, "hole");
    if (!host) {
        errno = 0;
        CHECK("madvise_wipeonfork_honest", madvise(d, PG, 18) == -1 && errno == EINVAL, "WIPEONFORK");
    }
    errno = 0;
    CHECK("msync", msync(sh, PG, MS_SYNC) == 0 && msync(sh, PG, MS_ASYNC | MS_SYNC) == -1 && errno == EINVAL && msync(d, 4 * PG, MS_SYNC) == -1 && errno == ENOMEM, "msync");
    /* 고칠 수 있는 파일 사본(MAP_PRIVATE)도 크기 줄이기와 옮기기는 돼요 */
    int fd = open("/proc/self/exe", O_RDONLY);
    char *fm = mmap(NULL, 3 * PG, PROT_READ | PROT_WRITE, MAP_PRIVATE, fd, 0);
    char *to = mmap(NULL, 3 * PG, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    char *fr = mremap(fm, 3 * PG, 2 * PG, MREMAP_MAYMOVE | MREMAP_FIXED, to);
    CHECK("mremap_file", fr == to && memcmp(fr, "\177ELF", 4) == 0, "fr %p", fr);
    close(fd);
}

/* ---- POSIX 메시지 큐, 옛 getdents ---- */
static volatile sig_atomic_t told, told_value, told_code;
static void on_told(int s, siginfo_t *i, void *u) { (void)s; (void)u; told = 1; told_value = i->si_value.sival_int; told_code = i->si_code; }

static int mq_user(void) {
    struct mq_attr a = {.mq_maxmsg = 11, .mq_msgsize = 64};
    if (setgid(1000) || setuid(1000)) return 1;
    errno = 0;
    if (mq_open("/t48", O_RDWR) != -1 || errno != EACCES) return 2;
    if (mq_unlink("/t48") != -1) return 3;
    errno = 0;
    if (mq_open("/u48", O_CREAT | O_RDWR, 0600, &a) != -1 || errno != EINVAL) return 4;
    /* RLIMIT_MSGQUEUE: 끝없이 만들 수 없어요 */
    int n = 0;
    char name[32];
    a.mq_maxmsg = 10; a.mq_msgsize = 8192;
    for (; n < 50; n++) { snprintf(name, sizeof name, "/u48-%d", n); if (mq_open(name, O_CREAT | O_RDWR, 0600, &a) == -1) break; }
    int e = errno;
    for (int i = 0; i < n; i++) { snprintf(name, sizeof name, "/u48-%d", i); mq_unlink(name); }
    return n >= 1 && n < 50 && e == EMFILE ? 0 : 5;
}

static void t_mq(void) {
    struct mq_attr a = {.mq_maxmsg = 3, .mq_msgsize = 32}, g;
    char buf[64];
    unsigned prio = 0;
    mq_unlink("/t48");
    mqd_t q = mq_open("/t48", O_CREAT | O_EXCL | O_RDWR, 0600, &a);
    CHECK("mq_open", q != (mqd_t)-1 && mq_open("/t48", O_CREAT | O_EXCL | O_RDWR, 0600, &a) == (mqd_t)-1 && errno == EEXIST, "q %d", (int)q);
    if (q == (mqd_t)-1) return;
    int ok = mq_send(q, "low", 3, 1) == 0 && mq_send(q, "high", 4, 9) == 0 && mq_send(q, "low2", 4, 1) == 0;
    ok &= mq_getattr(q, &g) == 0 && g.mq_curmsgs == 3 && g.mq_maxmsg == 3 && g.mq_msgsize == 32;
    CHECK("mq_send", ok, "cur %ld", g.mq_curmsgs);
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    t.tv_nsec += 60000000;
    if (t.tv_nsec >= 1000000000) { t.tv_nsec -= 1000000000; t.tv_sec++; }
    long t0 = ms_now();
    errno = 0;
    CHECK("mq_full_timeout", mq_timedsend(q, "x", 1, 0, &t) == -1 && errno == ETIMEDOUT && ms_now() - t0 >= 40, "%ld ms", ms_now() - t0);
    int n = mq_receive(q, buf, sizeof buf, &prio);
    ok = n == 4 && memcmp(buf, "high", 4) == 0 && prio == 9;
    n = mq_receive(q, buf, sizeof buf, &prio);
    ok &= n == 3 && memcmp(buf, "low", 3) == 0 && prio == 1;
    n = mq_receive(q, buf, sizeof buf, NULL);
    ok &= n == 4 && memcmp(buf, "low2", 4) == 0;
    CHECK("mq_priority_order", ok, "n %d", n);
    errno = 0;
    CHECK("mq_small_buffer", mq_receive(q, buf, 8, NULL) == -1 && errno == EMSGSIZE && mq_send(q, buf, 33, 0) == -1 && errno == EMSGSIZE, "size");
    struct mq_attr nb = {.mq_flags = O_NONBLOCK};
    mq_setattr(q, &nb, NULL);
    errno = 0;
    CHECK("mq_nonblock", mq_receive(q, buf, sizeof buf, NULL) == -1 && errno == EAGAIN, "empty");
    nb.mq_flags = 0;
    mq_setattr(q, &nb, NULL);
    /* 다른 프로세스가 보내면 자던 쪽이 깨요 */
    fflush(stdout);
    pid_t c = fork();
    if (c == 0) { usleep(50000); mqd_t w = mq_open("/t48", O_WRONLY); _exit(mq_send(w, "child", 5, 0) || mq_receive(w, buf, 64, NULL) != -1); }
    n = mq_receive(q, buf, sizeof buf, NULL);
    int st = -1;
    waitpid(c, &st, 0);
    CHECK("mq_blocking", n == 5 && memcmp(buf, "child", 5) == 0 && st == 0, "n %d st %x", n, st);
    struct sigaction sa = {.sa_sigaction = on_told, .sa_flags = SA_SIGINFO};
    sigaction(SIGUSR2, &sa, NULL);
    struct sigevent ev = {.sigev_notify = SIGEV_SIGNAL, .sigev_signo = SIGUSR2, .sigev_value.sival_int = 4848};
    ok = mq_notify(q, &ev) == 0;
    errno = 0;
    ok &= mq_notify(q, &ev) == -1 && errno == EBUSY;
    mq_send(q, "n", 1, 0);
    for (int i = 0; i < 50 && !told; i++) usleep(10000);
    CHECK("mq_notify", ok && told && told_value == 4848 && told_code == SI_MESGQ, "told %d value %d code %d", (int)told, (int)told_value, (int)told_code);
    /* 걸어 둔 프로세스가 그 큐의 번호를 닫으면 풀려서 다른 프로세스가 걸 수 있어요 */
    mqd_t q2 = mq_open("/t48", O_RDWR);
    ok = mq_notify(q2, &ev) == -1 && errno == EBUSY;
    mq_receive(q, buf, sizeof buf, NULL);
    mq_notify(q, NULL);
    ok = mq_notify(q2, &ev) == 0;
    for (int i = 0; i < 2; i++) {
        fflush(stdout);
        c = fork();
        if (c == 0) { errno = 0; int r = mq_notify(q, &ev); _exit(i == 0 ? !(r == -1 && errno == EBUSY) : r != 0); }
        waitpid(c, &st, 0);
        ok &= st == 0;
        if (i == 0) mq_close(q2);
    }
    CHECK("mq_notify_ends_with_close", ok, "st %x", st);
    mq_send(q, "e", 1, 0);
    struct epoll_event e = {.events = EPOLLIN}, out;
    int ep = epoll_create1(0);
    CHECK("mq_epoll", epoll_ctl(ep, EPOLL_CTL_ADD, q, &e) == 0 && epoll_wait(ep, &out, 1, 1000) == 1 && (out.events & EPOLLIN), "epoll");
    close(ep);
    int r = run(mq_user);
    CHECK("mq_user_limits", r == 0, "step %d", r);
    errno = 0;
    CHECK("mq_unlink", mq_unlink("/t48") == 0 && mq_open("/t48", O_RDWR) == (mqd_t)-1 && errno == ENOENT && mq_receive(q, buf, sizeof buf, NULL) == 1, "unlink");
    mq_close(q);

    struct old { unsigned long ino, off; unsigned short len; char name[]; };
    char d[4096];
    int fd = open("/", O_RDONLY | O_DIRECTORY), seen = 0, kinds = 0;
    long k;
    while ((k = syscall(SYS_getdents, fd, d, sizeof d)) > 0)
        for (long at = 0; at < k;) {
            struct old *o = (void *)(d + at);
            seen |= strcmp(o->name, "tmp") == 0;
            if (strcmp(o->name, "tmp") == 0) kinds = d[at + o->len - 1];
            at += o->len;
        }
    CHECK("getdents_old", k == 0 && seen && kinds == DT_DIR, "k %ld seen %d kind %d", k, seen, kinds);
    close(fd);
}

/* ---- CPU 시간 ---- */
static void *burner(void *a) { burn(150); return a; }
static volatile int burnt;
static void *burns_then_sleeps(void *a) { burn(200); burnt = 1; pause(); return a; }

static double secs(struct timeval t) { return t.tv_sec + t.tv_usec / 1e6; }

static void t_time(void) {
    struct rusage a, b, w;
    struct tms t0, t1;
    getrusage(RUSAGE_CHILDREN, &a);
    times(&t0);
    fflush(stdout);
    pid_t c = fork();
    if (c == 0) { burn(200); _exit(0); }
    int st;
    wait4(c, &st, 0, &w);
    getrusage(RUSAGE_CHILDREN, &b);
    times(&t1);
    double wu = secs(w.ru_utime) + secs(w.ru_stime), d = secs(b.ru_utime) + secs(b.ru_stime) - secs(a.ru_utime) - secs(a.ru_stime);
    CHECK("wait4_rusage", wu > 0.1 && wu < 2, "%f", wu);
    CHECK("rusage_children", d > 0.1 && d < 2, "%f", d);
    CHECK("times_children", t1.tms_cutime + t1.tms_cstime - t0.tms_cutime - t0.tms_cstime >= 10, "%ld", (long)(t1.tms_cutime - t0.tms_cutime));
    getrusage(RUSAGE_SELF, &a);
    pthread_t t;
    pthread_create(&t, NULL, burner, NULL);
    pthread_join(t, NULL);
    getrusage(RUSAGE_SELF, &b);
    d = secs(b.ru_utime) + secs(b.ru_stime) - secs(a.ru_utime) - secs(a.ru_stime);
    CHECK("rusage_dead_thread", d > 0.08 && d < 2, "%f", d);
    errno = 0;
    /* 다른 스레드가 쓴 시간은 exec 뒤에도 남아요 */
    fflush(stdout);
    c = fork();
    if (c == 0) {
        pthread_create(&t, NULL, burns_then_sleeps, NULL);
        while (!burnt) usleep(5000);
        execl("/proc/self/exe", "csysmisc", "used-cpu", NULL);
        _exit(9);
    }
    waitpid(c, &st, 0);
    CHECK("rusage_after_exec", WIFEXITED(st) && WEXITSTATUS(st) == 0, "st %x", st);
    errno = 0;
    CHECK("rusage_einval", getrusage(55, &a) == -1 && errno == EINVAL, "55");
}

/* 정책(38단계) 안에서: 실행할 수 있는 새 메모리는 mremap으로도 못 만들어요. */
static int policy_mode(void) {
    /* 정책 밖에서 받아 둔 실행 가능한 익명 메모리도 안에서 늘릴 수는 없어요(줄이기는 돼요). */
    char *x = mmap(NULL, 4 * PG, PROT_READ | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    char *rw = mmap(NULL, 2 * PG, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    int fd = open("/proc/self/policy", O_WRONLY);
    static const char rules[] = "name sys48\nread /\nexec /\nwrite /tmp\n";
    CHECK("policy_applied", x != MAP_FAILED && write(fd, rules, sizeof rules - 1) == sizeof rules - 1, "write");
    close(fd);
    errno = 0;
    CHECK("policy_mremap_exec", mremap(x, 4 * PG, 8 * PG, MREMAP_MAYMOVE) == MAP_FAILED && errno == EACCES, "grew");
    CHECK("policy_mremap_exec_shrink", mremap(x, 4 * PG, PG, 0) == x, "shrink");
    CHECK("policy_mremap_data", mremap(rw, 2 * PG, 64 * PG, MREMAP_MAYMOVE) != MAP_FAILED, "data");
    errno = 0;
    CHECK("policy_kcmp_other", syscall(SYS_kcmp, getpid(), 1, 1, 0, 0) == -1, "pid 1");
    void *h;
    size_t l;
    CHECK("policy_robust_other", syscall(SYS_get_robust_list, 1, &h, &l) == -1, "pid 1");
    CHECK("policy_ioprio_other", syscall(SYS_ioprio_set, 1, 1, (2 << 13) | 7) == -1, "pid 1");
    errno = 0;
    CHECK("policy_mq_other", mq_open("/out48", O_RDWR) == (mqd_t)-1 && errno == EACCES && mq_unlink("/out48") == -1, "outside queue");
    mqd_t own = mq_open("/in48", O_CREAT | O_RDWR, 0600, NULL);
    CHECK("policy_mq_own", own != (mqd_t)-1 && mq_unlink("/in48") == 0, "own queue");
    struct attr a = {.size = 48, .nice = 19};
    CHECK("policy_sched_other", syscall(314, 1, &a, 0) == -1, "pid 1");
    return 0;
}

/* ---- probe ---- */
static int skip(int n) {
    /* 부르면 프로세스가 끝나거나 멈추거나, 이 컴퓨터를 바꾸는 것 */
    static const int s[] = {15 /* rt_sigreturn */, 34 /* pause */, 56, 57, 58 /* clone, fork, vfork */, 60 /* exit */, 130 /* rt_sigsuspend */,
        153 /* vhangup */, 162 /* sync */, 169 /* reboot */, 231 /* exit_group */, 435 /* clone3 */};
    for (unsigned i = 0; i < sizeof s / sizeof *s; i++) if (s[i] == n) return 1;
    return 0;
}

static int probe(void) {
    int have = 0, none = 0, skipped = 0;
    char missing[4096] = "", left[256] = "";
    for (int n = 0; n <= 462; n++) {
        if (n == 335) n = 424;     /* 335~423은 없는 번호 */
        if (skip(n)) { skipped++; snprintf(left + strlen(left), sizeof left - strlen(left), " %d", n); continue; }
        fflush(stdout);
        pid_t c = fork();
        if (c == 0) {
            for (int fd = 0; fd < 64; fd++) close(fd);
            alarm(2);
            signal(SIGALRM, SIG_DFL);
            errno = 0;
            /* 어느 자리에 놓아도 틀린 값: 음수 번호이자 못 쓰는 주소 */
            long bad = -1000;
            /* futex는 모르는 일을 시키면 진짜 리눅스도 ENOSYS예요: 아는 일(WAKE)로 물어요. */
            long r = syscall(n, bad, n == SYS_futex ? 1 : bad, bad, bad, bad, bad);
            _exit(r == -1 && errno == ENOSYS ? 1 : 0);
        }
        int st = 0;
        waitpid(c, &st, 0);
        if (WIFEXITED(st) && WEXITSTATUS(st) == 1) { none++; snprintf(missing + strlen(missing), sizeof missing - strlen(missing), " %d", n); }
        else have++;
    }
    printf("probe: %d answered, %d ENOSYS, %d not called\n", have, none, skipped);
    printf("probe-missing:%s\n", missing);
    printf("probe-skipped:%s\n", left);
    return 0;
}

/* ---- fuzz ---- */
static uint64_t rs;
static uint64_t rnd(void) { rs ^= rs << 13; rs ^= rs >> 7; rs ^= rs << 17; return rs; }

static long odd_value(char *buf) {
    switch (rnd() % 16) {
    case 0: return 0;
    case 1: return 1;
    case 2: return -1;
    case 3: return -(long)(rnd() % 5000);
    case 4: return 0x7fffffffffffffffL - rnd() % 5000;
    case 5: return (long)(0x8000000000000000UL + rnd() % 5000);
    case 6: return 0xffff800000000000L + (rnd() % 64) * 4096;
    case 7: return 0xffffffff80000000L + rnd() % 0x400000;
    case 8: return 0x7fffffff - rnd() % 3;
    case 9: return 0x100000000L + rnd() % 3 - 1;
    case 10: return (long)buf + 8192 - rnd() % 64;             /* 페이지 끝(뒤는 못 읽어요) */
    case 11: case 12: return (long)buf + (rnd() % 1000) * 8;
    case 13: return 1L << (rnd() % 64);
    case 14: return rnd() % 64;
    default: return rnd() % 8192;
    }
}

static int fuzz(int rounds, uint64_t seed) {
    int died = 0, killed = 0;
    for (int r = 0; r < rounds; r++) {
        fflush(stdout);
        pid_t c = fork();
        if (c == 0) {
            char *m = mmap(NULL, 3 * PG, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
            mprotect(m + 2 * PG, PG, PROT_NONE);
            rs = seed * 1000003 + r + 1;
            setsid();
            chdir("/tmp");
            struct rlimit l = {64 << 20, 64 << 20}, np = {40, 40};
            setrlimit(RLIMIT_AS, &l);
            setrlimit(RLIMIT_NPROC, &np);
            if (setgid(1000) || setuid(1000)) _exit(9);
            for (int fd = 0; fd < 64; fd++) close(fd);
            alarm(2);
            for (int i = 0; i < 400; i++) {
                int n = rnd() % 463;
                if (n >= 335 && n < 424) n = 0;
                if (skip(n) || n == 62 || n == 200 || n == 234 || n == 129 || n == 297 || n == 37) continue;
                if (rnd() % 8 == 0) for (int k = 0; k < 1024; k++) ((uint64_t *)m)[k] = odd_value(m);
                long a[6];
                for (int k = 0; k < 6; k++) a[k] = odd_value(m);
                /* 자기 코드와 스택을 치워 버리면 거기서 끝나니, 주소를 바꾸는 것들은 m 안에서만 */
                if (n == 9 || n == 10 || n == 11 || n == 25 || n == 28) a[0] = (long)m + (rnd() % 3) * PG;
                if (n == 25 || n == 9) a[3] &= ~2L & ~0x10L;
                syscall(n, a[0], a[1], a[2], a[3], a[4], a[5]);
            }
            _exit(0);
        }
        int st = 0, done = 0;
        for (int i = 0; i < 300 && !done; i++) { done = waitpid(c, &st, WNOHANG) == c; if (!done) usleep(10000); }
        if (!done) { kill(c, SIGKILL); waitpid(c, &st, 0); killed++; }
        else if (!WIFEXITED(st)) died++;
    }
    printf("fuzz: %d rounds, seed %llu, %d ended by a signal, %d stuck and killed; the kernel is alive\n", rounds, (unsigned long long)seed, died, killed);
    return 0;
}

int main(int argc, char **argv) {
    if (argc > 1 && strcmp(argv[1], "sleep") == 0) { pause(); return 0; }
    if (argc > 1 && strcmp(argv[1], "used-cpu") == 0) { struct rusage r; getrusage(RUSAGE_SELF, &r); return r.ru_utime.tv_sec + r.ru_stime.tv_sec == 0 && r.ru_utime.tv_usec + r.ru_stime.tv_usec < 100000; }
    if (argc > 1 && strcmp(argv[1], "membarrier") == 0) return membarrier_child();
    if (argc > 1 && strcmp(argv[1], "probe") == 0) return probe();
    if (argc > 1 && strcmp(argv[1], "mkqueue") == 0) return mq_open("/out48", O_CREAT | O_RDWR, 0666, NULL) == (mqd_t)-1;
    if (argc > 1 && strcmp(argv[1], "rmqueue") == 0) return mq_unlink("/out48");
    if (argc > 1 && strcmp(argv[1], "fuzz") == 0) return fuzz(argc > 2 ? atoi(argv[2]) : 100, argc > 3 ? atoi(argv[3]) : 1);
    if (argc > 1 && strcmp(argv[1], "policy") == 0) {
        policy_mode();
    } else {
        host = argc > 1 && strcmp(argv[1], "host") == 0;
        t_robust();
        t_mmsg(AF_INET, "udp");
        t_mmsg(AF_UNIX, "unix");
        t_epoll();
        t_sched();
        t_mem();
        t_mq();
        t_time();
    }
    printf("csysmisc: %d ok, %d fail\n", oks, fails);
    return fails != 0;
}
