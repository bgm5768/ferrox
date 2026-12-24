/* 13단계: 스레드(pthread). 고치지 않은 평범한 리눅스 C 프로그램이에요(musl의 pthread를 그대로 써요).
 *   cthread           모든 검사를 하고 "cthread: all N checks passed"를 찍어요.
 *   cthread exit      스레드 하나가 exit(7)을 불러요. 다른 스레드가 잠들어 있어도 프로세스 전체가 7로 끝나요.
 *   cthread mainexit  main이 pthread_exit로 먼저 끝나요. 남은 스레드가 일을 마치면 프로세스가 0으로 끝나요.
 *   cthread crash     스레드 하나가 NULL에 써요. 프로세스 전체가 SIGSEGV로 끝나요.
 *   cthread wait      스레드 4개가 잠들고 main이 기다려요. Ctrl+C를 누르면 프로세스 전체가 끝나요.
 *   cthread bench N   스레드 N개가 뮤텍스로 카운터를 올리는 데 걸린 시간을 찍어요.
 * 리눅스(내 컴퓨터)에서 돌려도 똑같이 나와요. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/eventfd.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int checks, failed;
static void check(int ok, const char *what) {
    checks++;
    if (!ok) failed++;
    printf("  [%s] %s\n", ok ? "ok" : "FAIL", what);
    fflush(stdout);
}

static pid_t gettid_(void) { return (pid_t)syscall(SYS_gettid); }

static double now_s(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec + ts.tv_nsec / 1e9;
}

/* ---- 1. 만들기와 기다리기 ---- */
struct basic { int index; pid_t tid; pid_t pid; };
static void *basic_fn(void *arg) {
    struct basic *b = arg;
    b->tid = gettid_();
    b->pid = getpid();
    return (void *)(intptr_t)(b->index * 10 + 1);
}

static void test_basic(void) {
    pthread_t th[4];
    struct basic b[4];
    int ok = 1, joined = 1, same_pid = 1, distinct = 1;
    for (int i = 0; i < 4; i++) {
        b[i].index = i;
        if (pthread_create(&th[i], NULL, basic_fn, &b[i]) != 0) ok = 0;
    }
    for (int i = 0; i < 4; i++) {
        void *ret;
        if (pthread_join(th[i], &ret) != 0 || (intptr_t)ret != i * 10 + 1) joined = 0;
        if (b[i].pid != getpid()) same_pid = 0;
        if (b[i].tid == getpid() || b[i].tid <= 0) distinct = 0;
        for (int j = 0; j < i; j++)
            if (b[j].tid == b[i].tid) distinct = 0;
    }
    check(ok, "pthread_create: 4 threads");
    check(joined, "pthread_join returns each thread's value");
    check(same_pid, "getpid() is the same in every thread");
    check(distinct, "gettid() is different in every thread (and not the pid in a new thread)");
    check(gettid_() == getpid(), "main thread: gettid() == getpid()");
}

/* ---- 2. 뮤텍스로 공유 카운터 ---- */
static pthread_mutex_t counter_lock = PTHREAD_MUTEX_INITIALIZER;
static long counter;
static atomic_long atomic_counter;
static long counter_rounds;
static void *counter_fn(void *arg) {
    (void)arg;
    for (long i = 0; i < counter_rounds; i++) {
        pthread_mutex_lock(&counter_lock);
        long v = counter;
        if ((i & 63) == 0) sched_yield(); /* 락을 잡은 채로 양보해서 다툼을 일부러 만들어요 */
        counter = v + 1;
        pthread_mutex_unlock(&counter_lock);
        atomic_fetch_add(&atomic_counter, 1);
    }
    return NULL;
}

static double run_counter(int nthreads, long rounds) {
    pthread_t th[64];
    counter = 0;
    atomic_counter = 0;
    counter_rounds = rounds;
    double t0 = now_s();
    for (int i = 0; i < nthreads; i++) pthread_create(&th[i], NULL, counter_fn, NULL);
    for (int i = 0; i < nthreads; i++) pthread_join(th[i], NULL);
    return now_s() - t0;
}

static void test_counter(void) {
    run_counter(16, 20000);
    char what[100];
    snprintf(what, sizeof what, "16 threads x 20000 increments with a mutex: counter = %ld", counter);
    check(counter == 16 * 20000, what);
    check(atomic_counter == 16 * 20000, "the same with atomic_fetch_add");
}

/* ---- 3. 조건 변수: 생산자와 소비자 ---- */
#define SLOTS 8
static int ring[SLOTS], ring_head, ring_count;
static pthread_mutex_t ring_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t not_full = PTHREAD_COND_INITIALIZER, not_empty = PTHREAD_COND_INITIALIZER;
static int producers_left;
#define ITEMS 3000

static void *producer(void *arg) {
    int base = (int)(intptr_t)arg;
    for (int i = 1; i <= ITEMS; i++) {
        pthread_mutex_lock(&ring_lock);
        while (ring_count == SLOTS) pthread_cond_wait(&not_full, &ring_lock);
        ring[(ring_head + ring_count) % SLOTS] = base + i;
        ring_count++;
        pthread_cond_signal(&not_empty);
        pthread_mutex_unlock(&ring_lock);
    }
    pthread_mutex_lock(&ring_lock);
    producers_left--;
    pthread_cond_broadcast(&not_empty);
    pthread_mutex_unlock(&ring_lock);
    return NULL;
}

static void *consumer(void *arg) {
    long long *sum = arg;
    for (;;) {
        pthread_mutex_lock(&ring_lock);
        while (ring_count == 0 && producers_left > 0) pthread_cond_wait(&not_empty, &ring_lock);
        if (ring_count == 0) {
            pthread_mutex_unlock(&ring_lock);
            return NULL;
        }
        int v = ring[ring_head];
        ring_head = (ring_head + 1) % SLOTS;
        ring_count--;
        pthread_cond_signal(&not_full);
        pthread_mutex_unlock(&ring_lock);
        *sum += v;
    }
}

static void test_prodcons(void) {
    pthread_t p[3], c[3];
    long long sums[3] = {0, 0, 0};
    producers_left = 3;
    for (int i = 0; i < 3; i++) pthread_create(&c[i], NULL, consumer, &sums[i]);
    for (int i = 0; i < 3; i++) pthread_create(&p[i], NULL, producer, (void *)(intptr_t)(i * 100000));
    for (int i = 0; i < 3; i++) pthread_join(p[i], NULL);
    for (int i = 0; i < 3; i++) pthread_join(c[i], NULL);
    long long total = sums[0] + sums[1] + sums[2];
    long long expect = 0;
    for (int i = 0; i < 3; i++) expect += (long long)ITEMS * i * 100000 + (long long)ITEMS * (ITEMS + 1) / 2;
    char what[120];
    snprintf(what, sizeof what, "condvar producer/consumer: 3+3 threads, 8 slots, sum %lld", total);
    check(total == expect, what);
}

/* ---- 4. 스레드 지역 변수 ---- */
static __thread int tls_value = 5;
static __thread char tls_name[16];
static pthread_key_t key;
static void *tls_fn(void *arg) {
    int n = (int)(intptr_t)arg;
    int ok = (tls_value == 5 && tls_name[0] == 0); /* 새 스레드는 처음 값으로 시작해요 */
    tls_value = n;
    snprintf(tls_name, sizeof tls_name, "thread-%d", n);
    pthread_setspecific(key, (void *)(intptr_t)(n * 3));
    for (int i = 0; i < 200; i++) sched_yield(); /* 다른 스레드가 자기 값을 쓰는 동안 기다려요 */
    char expect[16];
    snprintf(expect, sizeof expect, "thread-%d", n);
    ok = ok && tls_value == n && strcmp(tls_name, expect) == 0 && (intptr_t)pthread_getspecific(key) == n * 3;
    return (void *)(intptr_t)ok;
}

static void test_tls(void) {
    pthread_t th[6];
    pthread_key_create(&key, NULL);
    tls_value = 99;
    for (int i = 0; i < 6; i++) pthread_create(&th[i], NULL, tls_fn, (void *)(intptr_t)(i + 1));
    int ok = 1;
    for (int i = 0; i < 6; i++) {
        void *r;
        pthread_join(th[i], &r);
        if (!r) ok = 0;
    }
    check(ok, "__thread variables and pthread_setspecific are separate per thread");
    check(tls_value == 99, "the main thread's __thread value is untouched");
}

/* ---- 5. 한 스레드가 잠들거나 소켓에서 기다리는 동안 다른 스레드가 돌아요 ---- */
static volatile int sleeper_done;
static void *sleeper(void *arg) {
    (void)arg;
    struct timespec ts = {0, 300 * 1000 * 1000};
    nanosleep(&ts, NULL);
    sleeper_done = 1;
    return NULL;
}

static int server_fd;
static volatile int accepted_msg;
static void *acceptor(void *arg) {
    (void)arg;
    int c = accept(server_fd, NULL, NULL); /* 손님이 올 때까지 이 스레드만 기다려요 */
    if (c < 0) return NULL;
    char buf[16] = {0};
    ssize_t n = read(c, buf, sizeof buf - 1);
    if (n > 0 && strcmp(buf, "hello") == 0) accepted_msg = 1;
    write(c, "world", 5);
    close(c);
    return NULL;
}

static void test_blocking(void) {
    pthread_t th;
    sleeper_done = 0;
    pthread_create(&th, NULL, sleeper, NULL);
    long work = 0;
    while (!sleeper_done) {
        work++;
        if ((work & 0xffff) == 0) sched_yield();
    }
    pthread_join(th, NULL);
    check(work > 1000, "main keeps running while another thread is in nanosleep");

    server_fd = socket(AF_INET, SOCK_STREAM, 0);
    int one = 1;
    setsockopt(server_fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
    struct sockaddr_in a;
    memset(&a, 0, sizeof a);
    a.sin_family = AF_INET;
    a.sin_port = htons(7811);
    a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    int ok = bind(server_fd, (struct sockaddr *)&a, sizeof a) == 0 && listen(server_fd, 4) == 0;
    pthread_create(&th, NULL, acceptor, NULL);
    struct timespec ts = {0, 100 * 1000 * 1000};
    nanosleep(&ts, NULL); /* 그 사이 acceptor는 accept에서 잠들어 있어요 */
    int c = socket(AF_INET, SOCK_STREAM, 0);
    ok = ok && connect(c, (struct sockaddr *)&a, sizeof a) == 0;
    write(c, "hello", 5);
    char buf[16] = {0};
    ssize_t n = read(c, buf, sizeof buf - 1);
    close(c);
    pthread_join(th, NULL);
    close(server_fd);
    check(ok && accepted_msg && n == 5 && strcmp(buf, "world") == 0, "one thread blocks in accept() while main connects to it");
}

/* ---- 6. 시간 제한, 분리된 스레드, 많은 스레드 ---- */
static void test_timed(void) {
    pthread_mutex_t m = PTHREAD_MUTEX_INITIALIZER;
    pthread_cond_t cv = PTHREAD_COND_INITIALIZER;
    struct timespec until;
    clock_gettime(CLOCK_REALTIME, &until);
    until.tv_nsec += 200 * 1000 * 1000;
    if (until.tv_nsec >= 1000000000) { until.tv_sec++; until.tv_nsec -= 1000000000; }
    double t0 = now_s();
    pthread_mutex_lock(&m);
    int r = pthread_cond_timedwait(&cv, &m, &until);
    pthread_mutex_unlock(&m);
    double took = now_s() - t0;
    check(r == ETIMEDOUT && took > 0.15 && took < 1.5, "pthread_cond_timedwait times out after about 0.2 s");

    pthread_mutex_lock(&m);
    clock_gettime(CLOCK_REALTIME, &until);
    until.tv_sec += 1;
    r = pthread_mutex_timedlock(&m, &until); /* 이미 내가 잡았으니 기다리다 시간 초과 */
    check(r == ETIMEDOUT, "pthread_mutex_timedlock on a held mutex: ETIMEDOUT");
    pthread_mutex_unlock(&m);
}

static atomic_int detached_ran;
static void *detached_fn(void *arg) {
    (void)arg;
    atomic_fetch_add(&detached_ran, 1);
    return NULL;
}
static void *many_fn(void *arg) { return arg; }

static void test_many(void) {
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
    for (int i = 0; i < 20; i++) {
        pthread_t t;
        pthread_create(&t, &attr, detached_fn, NULL);
    }
    for (int i = 0; i < 100 && detached_ran < 20; i++) usleep(10000);
    check(detached_ran == 20, "20 detached threads ran and cleaned up by themselves");

    int ok = 1;
    for (int round = 0; round < 10; round++) {
        pthread_t th[30];
        for (int i = 0; i < 30; i++)
            if (pthread_create(&th[i], NULL, many_fn, (void *)(intptr_t)i) != 0) ok = 0;
        for (int i = 0; i < 30; i++) {
            void *r;
            if (pthread_join(th[i], &r) != 0 || (intptr_t)r != i) ok = 0;
        }
    }
    check(ok, "300 threads, 30 at a time (stacks are reused)");

    pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_JOINABLE);
    pthread_attr_setstacksize(&attr, 4 << 20);
    pthread_t big;
    ok = pthread_create(&big, &attr, many_fn, (void *)7) == 0;
    void *r;
    ok = ok && pthread_join(big, &r) == 0 && r == (void *)7;
    check(ok, "a thread with a 4 MiB stack");
}

/* ---- 7. 여러 스레드가 함께 malloc/free (mmap, brk) ---- */
static void *alloc_fn(void *arg) {
    unsigned seed = (unsigned)(intptr_t)arg;
    void *keep[32] = {0};
    for (int i = 0; i < 3000; i++) {
        seed = seed * 1103515245 + 12345;
        int slot = (seed >> 8) % 32;
        size_t size = (seed >> 16) % 3 == 0 ? 200000 : (seed >> 4) % 2000 + 1;
        free(keep[slot]);
        keep[slot] = malloc(size);
        if (!keep[slot]) return (void *)0;
        memset(keep[slot], (int)slot, size < 64 ? size : 64);
    }
    for (int i = 0; i < 32; i++) free(keep[i]);
    return (void *)1;
}

static void test_alloc(void) {
    pthread_t th[6];
    for (int i = 0; i < 6; i++) pthread_create(&th[i], NULL, alloc_fn, (void *)(intptr_t)(i + 1));
    int ok = 1;
    for (int i = 0; i < 6; i++) {
        void *r;
        pthread_join(th[i], &r);
        if (!r) ok = 0;
    }
    check(ok, "6 threads malloc/free at the same time (small: brk, big: mmap)");
}

/* ---- 8. 시그널과 스레드 ---- */
static volatile pid_t usr1_tid;
static volatile int usr2_count;
static void on_usr1(int sig) { (void)sig; usr1_tid = gettid_(); }
static void on_usr2(int sig) { (void)sig; usr2_count++; }
static volatile int stop_waiter;
static volatile pid_t waiter_tid;
static void *waiter_fn(void *arg) {
    (void)arg;
    waiter_tid = gettid_();
    while (!stop_waiter) {
        struct timespec ts = {0, 10 * 1000 * 1000};
        nanosleep(&ts, NULL);
    }
    return NULL;
}

static void *blocked_fn(void *arg) {
    (void)arg;
    sigset_t s;
    sigemptyset(&s);
    sigaddset(&s, SIGUSR2);
    pthread_sigmask(SIG_BLOCK, &s, NULL); /* 이 스레드만 SIGUSR2를 막아요 */
    while (!stop_waiter) {
        struct timespec ts = {0, 10 * 1000 * 1000};
        nanosleep(&ts, NULL);
    }
    sigset_t p;
    sigpending(&p);
    return (void *)(intptr_t)sigismember(&p, SIGUSR2);
}

static void test_signals(void) {
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_handler = on_usr1;
    sigaction(SIGUSR1, &sa, NULL);
    sa.sa_handler = on_usr2;
    sigaction(SIGUSR2, &sa, NULL);

    pthread_t w;
    stop_waiter = 0;
    waiter_tid = 0;
    pthread_create(&w, NULL, waiter_fn, NULL);
    while (!waiter_tid) sched_yield();
    pthread_kill(w, SIGUSR1);
    for (int i = 0; i < 100 && !usr1_tid; i++) usleep(10000);
    check(usr1_tid == waiter_tid, "pthread_kill: the handler runs in the target thread");

    /* main이 SIGUSR2를 막고, 다른 스레드 하나도 막으면, kill(getpid())는 막지 않은 스레드가 받아요 */
    sigset_t s, old;
    sigemptyset(&s);
    sigaddset(&s, SIGUSR2);
    pthread_sigmask(SIG_BLOCK, &s, &old);
    pthread_t b;
    pthread_create(&b, NULL, blocked_fn, NULL);
    usleep(50000);
    kill(getpid(), SIGUSR2);
    for (int i = 0; i < 100 && !usr2_count; i++) usleep(10000);
    check(usr2_count == 1, "kill(getpid()): delivered to the thread that doesn't block it");
    pthread_kill(b, SIGUSR2); /* 막은 스레드에 콕 집어 보내면 그 스레드에 쌓여요 */
    usleep(20000);
    stop_waiter = 1;
    void *pending;
    pthread_join(w, NULL);
    pthread_join(b, &pending);
    check((intptr_t)pending == 1 && usr2_count == 1, "pthread_kill to a thread that blocks it: stays pending there");
    sigset_t mine;
    sigpending(&mine);
    check(!sigismember(&mine, SIGUSR2), "the signal mask is per thread (main has nothing pending)");
    pthread_sigmask(SIG_SETMASK, &old, NULL);
}

/* ---- 9. 취소, 스레드에서 fork ---- */
static void *cancel_fn(void *arg) {
    (void)arg;
    for (;;) sleep(10); /* sleep은 취소 지점이에요 */
    return NULL;
}

static void *fork_fn(void *arg) {
    (void)arg;
    pid_t p = fork();
    if (p == 0) {
        /* 자식에는 fork를 부른 스레드 하나만 있어요 */
        printf("    child of a thread: pid %d is running alone\n", getpid() == gettid_() ? 1 : 0);
        fflush(stdout);
        _exit(42);
    }
    int st = 0;
    waitpid(p, &st, 0);
    return (void *)(intptr_t)(WIFEXITED(st) ? WEXITSTATUS(st) : -1);
}

static volatile int keep_spinning = 1;
static void *spinner(void *arg) {
    (void)arg;
    while (keep_spinning) sched_yield();
    return NULL;
}

static void test_cancel_fork(void) {
    pthread_t t;
    pthread_create(&t, NULL, cancel_fn, NULL);
    usleep(50000);
    pthread_cancel(t);
    void *r;
    pthread_join(t, &r);
    check(r == PTHREAD_CANCELED, "pthread_cancel stops a thread sleeping in sleep()");

    pthread_t s, f;
    pthread_create(&s, NULL, spinner, NULL);
    pthread_create(&f, NULL, fork_fn, NULL);
    pthread_join(f, &r);
    keep_spinning = 0;
    pthread_join(s, NULL);
    check((intptr_t)r == 42, "fork() from a thread while another thread runs; waitpid gets 42");

    pid_t p = fork();
    if (p == 0) {
        /* 스레드가 있던 프로세스의 자식도 새 스레드를 만들 수 있어요 */
        pthread_t t2;
        void *v = 0;
        pthread_create(&t2, NULL, many_fn, (void *)5);
        pthread_join(t2, &v);
        _exit((intptr_t)v);
    }
    int st;
    waitpid(p, &st, 0);
    check(WIFEXITED(st) && WEXITSTATUS(st) == 5, "the forked child can create threads too");
}

/* ---- 따로 부르는 것들 ---- */
/* ---- 기다리는 read의 버퍼를 다른 스레드가 건드리기 ----
 * 스레드가 read에서 자는 동안 다른 스레드가 fork하면 버퍼는 자식과 나눠 쓰는 페이지가 되고, munmap하면 없어져요.
 * 깨어난 read는 자기 것으로 복사해 받거나(자식 것은 그대로), EFAULT를 돌려줘야 해요. */
struct waiting { int fd; char *buf; ssize_t n; int err; atomic_int started; };
static void *read_fn(void *arg) {
    struct waiting *w = arg;
    w->started = 1;
    w->n = read(w->fd, w->buf, 8);
    w->err = errno;
    return NULL;
}

static int stream_pair(int kind, int fd[2]) { /* fd[0]에서 읽고 fd[1]에 써요 */
    if (kind == 0) return pipe(fd);
    if (kind == 1) return socketpair(AF_UNIX, SOCK_STREAM, 0, fd);
    if (kind == 2) return (fd[0] = fd[1] = eventfd(0, 0)) < 0 ? -1 : 0;
    if (kind == 3) {
        struct sockaddr_in a = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
        socklen_t len = sizeof a;
        int l = socket(AF_INET, SOCK_STREAM, 0);
        if (l < 0 || bind(l, (void *)&a, sizeof a) || listen(l, 1) || getsockname(l, (void *)&a, &len)) return -1;
        fd[1] = socket(AF_INET, SOCK_STREAM, 0);
        int r = connect(fd[1], (void *)&a, sizeof a);
        fd[0] = accept(l, NULL, NULL);
        close(l);
        return r < 0 || fd[0] < 0 ? -1 : 0;
    }
    /* 가상 터미널의 주인 쪽에서 읽고, 하인 쪽에 써요 */
    fd[0] = posix_openpt(O_RDWR | O_NOCTTY);
    if (fd[0] < 0 || grantpt(fd[0]) || unlockpt(fd[0])) return -1;
    fd[1] = open(ptsname(fd[0]), O_RDWR | O_NOCTTY);
    return fd[1] < 0 ? -1 : 0;
}

static void test_waiting_buffer(void) {
    static const char *name[] = {"pipe", "socketpair", "eventfd", "TCP socket", "terminal"};
    for (int kind = 0; kind < 5; kind++) {
        for (int unmap = 0; unmap < 2; unmap++) {
            int fd[2], st = 0;
            char what[128];
            const char *msg = kind == 2 ? "\1\0\0\0\0\0\0\0" : "wake up!";
            snprintf(what, sizeof what, unmap ? "%s: munmap of the buffer of a waiting read: EFAULT" : "%s: fork while a read waits: the parent gets the data, the child's copy stays", name[kind]);
            char *buf = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
            if (buf == MAP_FAILED || stream_pair(kind, fd)) { check(0, what); continue; }
            memset(buf, 'x', 8);
            struct waiting w = {.fd = fd[0], .buf = buf};
            pthread_t t;
            pthread_create(&t, NULL, read_fn, &w);
            while (!w.started) sched_yield();
            usleep(50000);
            pid_t child = 0;
            if (unmap) munmap(buf, 4096);
            else if ((child = fork()) == 0) {
                usleep(150000);
                _exit(memcmp(buf, "xxxxxxxx", 8) ? 1 : 0);
            }
            int wrote = write(fd[1], msg, 8) == 8;
            pthread_join(t, NULL);
            if (unmap) check(wrote && w.n == -1 && w.err == EFAULT, what);
            else {
                waitpid(child, &st, 0);
                check(wrote && w.n == 8 && memcmp(buf, msg, 8) == 0 && WIFEXITED(st) && WEXITSTATUS(st) == 0, what);
                munmap(buf, 4096);
            }
            close(fd[0]);
            if (fd[1] != fd[0]) close(fd[1]);
        }
    }
}

/* 잠금 없이 답을 적는 짧은 호출들과 munmap·mprotect를 겨뤄요. 답이거나 EFAULT여야 하고, 커널이 멈추면 안 돼요. */
static char *moving;
static atomic_int stop_racing;
static void *short_calls_fn(void *arg) {
    static const long nr[] = {SYS_clock_gettime, SYS_clock_getres, SYS_gettimeofday, SYS_time, SYS_getcpu};
    intptr_t bad = 0;
    (void)arg;
    for (unsigned i = 0; !stop_racing; i++) {
        long n = nr[i % 5], first = n == SYS_clock_gettime || n == SYS_clock_getres ? 0 : (long)moving;
        if (syscall(n, first, first ? 0 : (long)moving, 0) < 0 && errno != EFAULT) bad++;
    }
    return (void *)bad;
}

static void test_moving_buffer(void) {
    pthread_t t;
    void *bad;
    moving = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    pthread_create(&t, NULL, short_calls_fn, NULL);
    for (double end = now_s() + 1; now_s() < end;) {
        munmap(moving, 4096);
        mmap(moving, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
        moving[0] = 1;
        mprotect(moving, 4096, PROT_READ);
        mprotect(moving, 4096, PROT_READ | PROT_WRITE);
    }
    stop_racing = 1;
    pthread_join(t, &bad);
    munmap(moving, 4096);
    check(bad == NULL, "clock_gettime, getcpu ... while another thread unmaps the buffer: an answer or EFAULT");
}

/* accept에서 자는 스레드는 다른 스레드의 shutdown으로 깨어나 EINVAL을 받아요 */
static void *accept_fn(void *arg) { return (void *)(intptr_t)(accept(*(int *)arg, NULL, NULL) < 0 ? errno : 0); }

static void test_shutdown_listener(void) {
    for (int kind = 0; kind < 2; kind++) {
        struct sockaddr_in a = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
        struct sockaddr u = {.sa_family = AF_UNIX}; /* 이름을 안 주면 스스로 붙어요 */
        int s = socket(kind ? AF_UNIX : AF_INET, SOCK_STREAM, 0);
        int up = bind(s, kind ? &u : (void *)&a, kind ? sizeof u.sa_family : sizeof a) == 0 && listen(s, 1) == 0;
        pthread_t t;
        void *err = NULL;
        pthread_create(&t, NULL, accept_fn, &s);
        usleep(50000);
        int down = shutdown(s, SHUT_RDWR) == 0;
        if (down) pthread_join(t, &err);
        check(up && down && (intptr_t)err == EINVAL, kind ? "unix: shutdown of a listening socket wakes accept with EINVAL" : "TCP: shutdown of a listening socket wakes accept with EINVAL");
        close(s);
    }
}

static void *exit_fn(void *arg) {
    (void)arg;
    usleep(100000);
    printf("cthread: thread calls exit(7) while 3 others sleep\n");
    fflush(stdout);
    exit(7);
}
static void *sleep_forever(void *arg) {
    (void)arg;
    for (;;) pause();
    return NULL;
}

static void *late_fn(void *arg) {
    (void)arg;
    usleep(200000);
    printf("cthread: the other thread finished after main called pthread_exit\n");
    fflush(stdout);
    return NULL;
}

static void *crash_fn(void *arg) {
    (void)arg;
    usleep(50000);
    *(volatile int *)0 = 1;
    return NULL;
}

int main(int argc, char **argv) {
    if (argc > 1 && strcmp(argv[1], "exit") == 0) {
        pthread_t t;
        for (int i = 0; i < 3; i++) pthread_create(&t, NULL, sleep_forever, NULL);
        pthread_create(&t, NULL, exit_fn, NULL);
        pthread_join(t, NULL);
        return 1;
    }
    if (argc > 1 && strcmp(argv[1], "mainexit") == 0) {
        pthread_t t;
        pthread_create(&t, NULL, late_fn, NULL);
        printf("cthread: main calls pthread_exit\n");
        fflush(stdout);
        pthread_exit(NULL);
    }
    if (argc > 1 && strcmp(argv[1], "crash") == 0) {
        pthread_t t;
        pthread_create(&t, NULL, sleep_forever, NULL);
        pthread_create(&t, NULL, crash_fn, NULL);
        pthread_join(t, NULL);
        return 1;
    }
    if (argc > 1 && strcmp(argv[1], "wait") == 0) {
        pthread_t t[4];
        for (int i = 0; i < 4; i++) pthread_create(&t[i], NULL, i % 2 ? sleep_forever : spinner, NULL);
        printf("cthread: 4 threads running, press Ctrl+C to stop them all\n");
        fflush(stdout);
        pthread_join(t[0], NULL);
        return 1;
    }
    if (argc > 1 && strcmp(argv[1], "bench") == 0) {
        int n = argc > 2 ? atoi(argv[2]) : 4;
        if (n < 1 || n > 64) n = 4;
        double t = run_counter(n, 200000 / n);
        printf("cthread: %d threads, %ld increments: %.3f s (counter %ld)\n", n, (200000 / n) * (long)n, t, counter);
        return 0;
    }
    printf("cthread: testing threads (pthread)\n");
    test_basic();
    test_counter();
    test_prodcons();
    test_tls();
    test_blocking();
    test_timed();
    test_many();
    test_alloc();
    test_signals();
    test_cancel_fork();
    test_waiting_buffer();
    test_moving_buffer();
    test_shutdown_listener();
    if (failed)
        printf("cthread: %d of %d checks FAILED\n", failed, checks);
    else
        printf("cthread: all %d checks passed\n", checks);
    return failed ? 1 : 0;
}
