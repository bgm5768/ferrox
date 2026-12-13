/* 14단계: CPU 여러 개(SMP) 시험. 스레드들이 정말 동시에 여러 CPU에서 도는지, 그래도 안 망가지는지 봐요.
 *   csmp          모든 검사를 하고 "csmp: all N checks passed"를 찍어요.
 *   csmp bench    같은 계산을 스레드 1개와 CPU 수만큼으로 해서 몇 배 빠른지 찍어요.
 * 리눅스(내 컴퓨터)에서 돌려도 똑같이 나와요. */
#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int checks, failed;
static void check(int ok, const char *what) {
    checks++;
    if (!ok) failed++;
    printf("  [%s] %s\n", ok ? "ok" : "FAIL", what);
}

static double now_s(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

static int ncpu(void) {
    cpu_set_t set;
    if (sched_getaffinity(0, sizeof set, &set) < 0) return 1;
    return CPU_COUNT(&set);
}

#define T 4

/* ---- 1. 어느 CPU에서 도나 ---- */
static volatile int go;
static int seen[T][64];
static void *spin_and_look(void *arg) {
    int me = (int)(intptr_t)arg;
    while (!go) ;
    double end = now_s() + 0.5;
    while (now_s() < end) {
        int c = sched_getcpu();
        if (c >= 0 && c < 64) seen[me][c] = 1;
    }
    return NULL;
}

/* ---- 2. 원자 연산과 뮤텍스 ---- */
static volatile long atomic_counter;
static long mutex_counter;
static pthread_mutex_t mu = PTHREAD_MUTEX_INITIALIZER;
#define N_ADD 200000
static void *adder(void *arg) {
    (void)arg;
    for (int i = 0; i < N_ADD; i++) {
        __atomic_fetch_add(&atomic_counter, 1, __ATOMIC_SEQ_CST);
        if (i % 4 == 0) {
            pthread_mutex_lock(&mu);
            mutex_counter++;
            pthread_mutex_unlock(&mu);
        }
    }
    return NULL;
}

/* ---- 3. 다른 CPU의 주소 기억(TLB)도 지워지나 ---- */
static volatile int *shared_page;
static volatile int reader_ready, reader_saw_new, stop_reader;
static void *reader(void *arg) {
    (void)arg;
    reader_ready = 1;
    double end = now_s() + 5;
    while (!stop_reader && now_s() < end) {
        if (shared_page[0] == 2) {
            reader_saw_new = 1;
            break;
        }
    }
    return NULL;
}

/* 쓰는 스레드: 계속 써요. 쓰기 금지가 되면 SIGSEGV로 프로세스가 끝나야 해요. */
static void *writer(void *a) {
    (void)a;
    for (;;) shared_page[0]++;
    return NULL;
}

/* ---- 4. 여러 스레드가 동시에 메모리를 받고 돌려줘요 ---- */
static int mmap_errors;
static void *mapper(void *arg) {
    int me = (int)(intptr_t)arg;
    for (int i = 0; i < 300; i++) {
        size_t len = 4096 * (1 + (i % 8));
        unsigned char *p = mmap(NULL, len, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (p == MAP_FAILED) {
            __atomic_fetch_add(&mmap_errors, 1, __ATOMIC_SEQ_CST);
            continue;
        }
        for (size_t o = 0; o < len; o += 4096) p[o] = (unsigned char)(me + i);
        for (size_t o = 0; o < len; o += 4096)
            if (p[o] != (unsigned char)(me + i)) __atomic_fetch_add(&mmap_errors, 1, __ATOMIC_SEQ_CST);
        munmap(p, len);
    }
    return NULL;
}

/* ---- 5. 여러 스레드가 동시에 fork ---- */
static int fork_errors;
static void *forker(void *arg) {
    int me = (int)(intptr_t)arg;
    for (int i = 0; i < 15; i++) {
        pid_t pid = fork();
        if (pid == 0) _exit((me * 16 + i) & 0x7f);
        int st = 0;
        if (pid < 0 || waitpid(pid, &st, 0) != pid || !WIFEXITED(st) || WEXITSTATUS(st) != ((me * 16 + i) & 0x7f))
            __atomic_fetch_add(&fork_errors, 1, __ATOMIC_SEQ_CST);
    }
    return NULL;
}

/* ---- 6. 파이프 주고받기(두 스레드, 다른 CPU) ---- */
static int ab[2], ba[2];
static void *ponger(void *arg) {
    (void)arg;
    char c;
    for (int i = 0; i < 2000; i++) {
        if (read(ab[0], &c, 1) != 1) return (void *)1;
        c++;
        if (write(ba[1], &c, 1) != 1) return (void *)1;
    }
    return NULL;
}

/* ---- 계산 (bench) ---- */
static volatile uint64_t sink;
static void *work(void *arg) {
    long n = (long)(intptr_t)arg;
    uint64_t x = 88172645463325252ull;
    for (long i = 0; i < n; i++) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
    }
    sink += x;
    return NULL;
}
static double run_work(int threads, long total) {
    pthread_t th[64];
    double t0 = now_s();
    for (int i = 0; i < threads; i++) pthread_create(&th[i], NULL, work, (void *)(intptr_t)(total / threads));
    for (int i = 0; i < threads; i++) pthread_join(th[i], NULL);
    return now_s() - t0;
}

static int bench(void) {
    int n = ncpu();
    long total = 400000000L;
    double one = run_work(1, total);
    double many = run_work(n, total);
    printf("csmp bench: %d CPU(s); 1 thread %.2f s, %d threads %.2f s, %.1fx faster\n", n, one, n, many, one / many);
    return 0;
}

int main(int argc, char **argv) {
    setvbuf(stdout, NULL, _IONBF, 0);
    if (argc >= 2 && strcmp(argv[1], "bench") == 0) return bench();
    int cpus = ncpu();
    printf("csmp: %d CPU(s) online\n", cpus);
    check(cpus >= 1, "sched_getaffinity reports the online CPUs");
    check(sched_getcpu() >= 0 && sched_getcpu() < cpus, "sched_getcpu gives a CPU number");

    pthread_t th[T];
    for (int i = 0; i < T; i++) pthread_create(&th[i], NULL, spin_and_look, (void *)(intptr_t)i);
    go = 1;
    for (int i = 0; i < T; i++) pthread_join(th[i], NULL);
    int distinct = 0;
    for (int c = 0; c < 64; c++) {
        int any = 0;
        for (int i = 0; i < T; i++) any |= seen[i][c];
        distinct += any;
    }
    printf("  (4 busy threads ran on %d different CPU(s))\n", distinct);
    check(cpus == 1 ? distinct == 1 : distinct >= 2, "busy threads spread over several CPUs");

    for (int i = 0; i < T; i++) pthread_create(&th[i], NULL, adder, NULL);
    for (int i = 0; i < T; i++) pthread_join(th[i], NULL);
    check(atomic_counter == (long)T * N_ADD, "atomic adds from 4 threads: none lost");
    check(mutex_counter == (long)T * N_ADD / 4, "mutex-protected adds from 4 threads: none lost");

    /* TLB: 읽는 스레드가 옛 페이지를 기억해도, 바꾼 뒤에는 새 내용을 봐야 해요. */
    shared_page = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    shared_page[0] = 1;
    pthread_t rd;
    pthread_create(&rd, NULL, reader, NULL);
    while (!reader_ready) ;
    usleep(50 * 1000);
    void *addr = (void *)shared_page;
    /* MAP_FIXED는 옛 페이지를 버리고 그 자리에 새 페이지를 한 번에 놓아요. */
    int *again = mmap(addr, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
    again[0] = 2;
    pthread_join(rd, NULL);
    check(again == addr && reader_saw_new, "after replacing a page (MAP_FIXED), a thread on another CPU sees the new page");

    /* mprotect: 다른 CPU의 스레드도 쓰기 금지를 바로 따라야 해요 → 자식 프로세스에서 시험 */
    pid_t pid = fork();
    if (pid == 0) {
        volatile int *p = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        p[0] = 0;
        shared_page = p;
        stop_reader = 0;
        pthread_t w;
        pthread_create(&w, NULL, writer, NULL);
        while (shared_page[0] < 1000) ;
        mprotect((void *)p, 4096, PROT_READ);
        usleep(500 * 1000);
        _exit(0); /* 여기까지 오면 쓰기 금지가 안 먹은 거예요 */
    }
    int st = 0;
    waitpid(pid, &st, 0);
    check(WIFSIGNALED(st) && WTERMSIG(st) == SIGSEGV, "mprotect read-only stops a writer running on another CPU (SIGSEGV)");

    for (int i = 0; i < T; i++) pthread_create(&th[i], NULL, mapper, (void *)(intptr_t)i);
    for (int i = 0; i < T; i++) pthread_join(th[i], NULL);
    check(mmap_errors == 0, "4 threads map, fill and unmap memory at once (1200 times) without mix-ups");

    for (int i = 0; i < T; i++) pthread_create(&th[i], NULL, forker, (void *)(intptr_t)i);
    for (int i = 0; i < T; i++) pthread_join(th[i], NULL);
    check(fork_errors == 0, "4 threads fork and wait at once (60 children), all exit codes right");

    pipe(ab);
    pipe(ba);
    pthread_t pp;
    pthread_create(&pp, NULL, ponger, NULL);
    int ok = 1;
    char c = 0;
    double t0 = now_s();
    for (int i = 0; i < 2000 && ok; i++) {
        char want = c + 1;
        if (write(ab[1], &c, 1) != 1 || read(ba[0], &c, 1) != 1 || c != want) ok = 0;
    }
    void *r;
    pthread_join(pp, &r);
    printf("  (2000 pipe round trips in %.2f s)\n", now_s() - t0);
    check(ok && r == NULL, "2000 pipe round trips between two threads");

    if (failed) printf("csmp: %d of %d checks FAILED\n", failed, checks);
    else printf("csmp: all %d checks passed\n", checks);
    return failed != 0;
}
