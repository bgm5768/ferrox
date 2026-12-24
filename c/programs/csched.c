/* 16단계: CPU별 실행 대기열 시험. 바쁜 프로세스가 CPU마다 고르게 퍼지는지, 골고루 시간을 받는지,
 * 깨우기(파이프, futex, 잠)와 끝내기(SIGKILL)가 여러 CPU 사이에서도 잘 되는지 봐요.
 *   csched          모든 검사를 하고 "csched: all N checks passed"를 찍어요.
 *   csched bench    퍼지기(몇 배 빨라지나), 파이프 왕복, sched_yield 횟수를 찍어요.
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

/* 계산만 하는 일(시스템 호출 없음) */
static volatile uint64_t sink;
static void work(uint64_t n) {
    uint64_t x = 1;
    for (uint64_t i = 0; i < n; i++) x = x * 6364136223846793005ULL + 1442695040888963407ULL;
    sink = x;
}

/* 짧은 계산을 되풀이하며 "내가 정말 CPU를 받은 시간"을 재요. 한 번 계산하고 시계를 보는 데는 0.1 ms쯤이라,
 * 두 번 본 시각이 AWAY보다 벌어졌으면 그사이 다른 프로세스가 돌았다는 뜻이에요(시간 조각은 10 ms 단위).
 * 계산한 양으로 재면 안 돼요: 가상 머신에서는 CPU 하나가 한동안 절반이나 1/3 빠르기로 돌 때가 있어서,
 * 시간을 똑같이 받은 프로세스끼리도 계산한 양은 몇 배까지 차이 나요. */
#define STEP 20000
#define AWAY 0.004
struct share { double got; uint64_t rounds; };
static struct share busy_until(double end) {
    struct share s = {0, 0};
    double before = now_s();
    while (before < end) {
        work(STEP);
        double now = now_s();
        if (now - before < AWAY) s.got += now - before;
        before = now;
        s.rounds++;
    }
    return s;
}

/* 자식과 주고받기는 파이프로 해요(이 OS는 fork 뒤 MAP_SHARED 익명 메모리를 아직 나눠 쓰지 못해요).
 * "출발" 파이프에서 1바이트를 읽을 때까지 자식은 잠들어 있어요. 그래서 출발도 깨우기 시험이 돼요. */
static void pipes(int go[2], int res[2]) {
    if (pipe(go) < 0 || pipe(res) < 0) { perror("pipe"); exit(1); }
}
static void wait_go(int go[2]) {
    char c;
    if (read(go[0], &c, 1) != 1) _exit(2);
}
static void start_all(int go[2], int n) {
    char buf[64];
    memset(buf, 'g', sizeof buf);
    if (write(go[1], buf, n) != n) perror("write");
}
static void read_full(int fd, void *p, size_t len) {
    char *c = p;
    while (len > 0) {
        ssize_t r = read(fd, c, len);
        if (r <= 0) { memset(c, 0, len); return; }
        c += r; len -= r;
    }
}

/* ---- 1. 퍼지기: CPU 수만큼의 바쁜 프로세스가 동시에 돌면 하나만 돌 때와 비슷한 시간에 끝나야 해요 ---- */
static uint64_t calibrate(double secs) {
    uint64_t n = 1 << 20;
    for (;;) {
        double t0 = now_s();
        work(n);
        double t = now_s() - t0;
        if (t > 0.05) return (uint64_t)(n * secs / t);
        n *= 2;
    }
}

/* n개 프로세스가 각자 iters만큼 계산. 걸린 시간(초)을 돌려줘요. cpus에는 각자 끝날 때 있던 CPU. */
static double run_parallel(int n, uint64_t iters, int *cpus) {
    int go[2], res[2];
    pipes(go, res);
    pid_t pids[64];
    for (int i = 0; i < n; i++) {
        pids[i] = fork();
        if (pids[i] == 0) {
            wait_go(go);
            work(iters);
            int msg[2] = {i, sched_getcpu()};
            if (write(res[1], msg, sizeof msg) != sizeof msg) _exit(1);
            _exit(0);
        }
    }
    double t0 = now_s();
    start_all(go, n);
    for (int i = 0; i < n; i++) waitpid(pids[i], NULL, 0);
    double t = now_s() - t0;
    for (int i = 0; i < n; i++) {
        int msg[2];
        read_full(res[0], msg, sizeof msg);
        if (msg[0] >= 0 && msg[0] < 64) cpus[msg[0]] = msg[1];
    }
    close(go[0]); close(go[1]); close(res[0]); close(res[1]);
    return t;
}

/* CPU 수만큼의 바쁜 프로세스가 1.2초 도는 동안, 서로 다른 CPU 몇 개에 앉아 있나요? 1밀리초마다 어느 CPU에 있었는지 적어 두고 견줘요.
   노는 CPU를 두고 한 CPU에 몰리면 1에 가까워요. 걸린 시간이나 받은 시간으로 재면, 호스트가 가상 CPU를 잠깐 멈출 때도 안 퍼진 것처럼 보여요. */
#define SPREAD_MS 1200
static double used_cpus(int cpus) {
    static unsigned char at[64][SPREAD_MS];
    pid_t pids[64];
    int go[2], res[2], sum = 0, n = 0;
    if (cpus > 64) cpus = 64;
    pipes(go, res);
    double start = now_s() + 0.1;
    for (int i = 0; i < cpus; i++) {
        pids[i] = fork();
        if (pids[i] == 0) {
            wait_go(go);
            unsigned char me[1 + SPREAD_MS] = {i};   /* 0은 "아직 몰라요" */
            for (int done = 0; done < SPREAD_MS;) {
                work(STEP);
                int cpu = sched_getcpu() + 1, now = (now_s() - start) * 1000;
                while (done < SPREAD_MS && done <= now) me[1 + done++] = cpu;
            }
            if (write(res[1], me, sizeof me) != sizeof me) _exit(1);
            _exit(0);
        }
    }
    start_all(go, cpus);
    for (int i = 0; i < cpus; i++) {
        unsigned char me[1 + SPREAD_MS];
        read_full(res[0], me, sizeof me);
        memcpy(at[me[0] % 64], me + 1, SPREAD_MS);
    }
    for (int i = 0; i < cpus; i++) waitpid(pids[i], NULL, 0);
    close(go[0]); close(go[1]); close(res[0]); close(res[1]);
    for (int ms = 100; ms < SPREAD_MS; ms++, n++) {   /* 처음 0.1초는 자리를 찾는 때라 빼요 */
        char seen[256] = {0};
        for (int i = 0; i < cpus; i++) if (at[i][ms] && !seen[at[i][ms]]++) sum++;
    }
    printf("  (%d busy processes for 1.2 s: on %.2f different CPUs on average)\n", cpus, (double)sum / n);
    return (double)sum / n;
}

static void spread(int cpus, int bench) {
    int where[64];
    for (int i = 0; i < 64; i++) where[i] = -1;
    uint64_t iters = calibrate(0.4);
    double one = run_parallel(1, iters, where);
    double many = run_parallel(cpus, iters, where);
    int distinct = 0;
    for (int c = 0; c < 64; c++)
        for (int i = 0; i < cpus; i++)
            if (where[i] == c) { distinct++; break; }
    double speedup = one * cpus / many;
    if (bench) {
        printf("csched bench: %d CPU(s); %d busy processes took %.2f s, one took %.2f s: %.2fx the work per second\n",
               cpus, cpus, many, one, speedup);
        return;
    }
    printf("  (%d busy processes: %.2f s, one alone: %.2f s, %.2fx, finished on %d different CPU(s))\n",
           cpus, many, one, speedup, distinct);
    if (cpus >= 2)
        check(used_cpus(cpus) >= cpus * 0.6, "busy processes spread over the CPUs (they sit on different CPUs)");
    else
        check(many < one * 1.6, "one CPU: a busy process still finishes in about the same time");
}

/* ---- 2. 공평함: CPU 수의 2배만큼 바쁜 프로세스가 같은 시간 동안 CPU를 비슷하게 받아야 해요 ---- */
static void fairness(int cpus) {
    int n = cpus * 2;
    if (n > 16) n = 16;
    pid_t pids[64];
    int go[2], res[2];
    pipes(go, res);
    for (int i = 0; i < n; i++) {
        pids[i] = fork();
        if (pids[i] == 0) {
            wait_go(go);
            /* 모두 같은 1.5초 동안 계산해요(벽시계 기준). 공평하면 저마다 받은 시간이 비슷해요. */
            struct share s = busy_until(now_s() + 1.5);
            if (write(res[1], &s, sizeof s) != sizeof s) _exit(1);
            _exit(0);
        }
    }
    start_all(go, n);
    for (int i = 0; i < n; i++) waitpid(pids[i], NULL, 0);
    double lo = 1e9, hi = 0;
    uint64_t few = UINT64_MAX, many = 0;
    for (int i = 0; i < n; i++) {
        struct share s;
        read_full(res[0], &s, sizeof s);
        if (s.got < lo) lo = s.got;
        if (s.got > hi) hi = s.got;
        if (s.rounds < few) few = s.rounds;
        if (s.rounds > many) many = s.rounds;
    }
    close(go[0]); close(go[1]); close(res[0]); close(res[1]);
    printf("  (%d busy processes for 1.5 s: CPU time least %.2f s, most %.2f s; least %llu, most %llu rounds)\n", n, lo, hi,
           (unsigned long long)few, (unsigned long long)many);
    check(lo > 0 && lo * 3 >= hi, "fairness: twice as many busy processes as CPUs all get a fair share");
}

/* ---- 3. 파이프 왕복: 부모와 자식이 번갈아 깨워요(다른 CPU끼리일 수도 있어요) ---- */
static double pingpong(int rounds) {
    int a[2], b[2];
    if (pipe(a) < 0 || pipe(b) < 0) return -1;
    pid_t pid = fork();
    if (pid == 0) {
        char c;
        for (int i = 0; i < rounds; i++) {
            if (read(a[0], &c, 1) != 1) _exit(1);
            if (write(b[1], &c, 1) != 1) _exit(1);
        }
        _exit(0);
    }
    double t0 = now_s();
    char c = 'x';
    int ok = 1;
    for (int i = 0; i < rounds && ok; i++) {
        if (write(a[1], &c, 1) != 1 || read(b[0], &c, 1) != 1) ok = 0;
    }
    double t = now_s() - t0;
    int st = 0;
    waitpid(pid, &st, 0);
    close(a[0]); close(a[1]); close(b[0]); close(b[1]);
    return ok && WIFEXITED(st) && WEXITSTATUS(st) == 0 ? t : -1;
}

/* ---- 4. futex 깨우기 폭풍: 스레드 8개가 장벽(barrier)을 300번 함께 넘어요 ---- */
#define BT 8
#define BROUNDS 300
static pthread_barrier_t barrier;
static volatile long passed[BT];
static void *barrier_thread(void *arg) {
    int me = (int)(intptr_t)arg;
    for (int i = 0; i < BROUNDS; i++) {
        pthread_barrier_wait(&barrier);
        passed[me]++;
    }
    return NULL;
}

/* ---- 5. 바쁜 와중의 잠: CPU마다 바쁜 프로세스가 있어도 20 ms 잠이 너무 늦게 끝나면 안 돼요 ---- */
static void sleep_latency(int cpus) {
    pid_t pids[64];
    int n = cpus;
    for (int i = 0; i < n; i++) {
        pids[i] = fork();
        if (pids[i] == 0) {
            for (;;) work(10000);
        }
    }
    double worst = 0;
    for (int i = 0; i < 10; i++) {
        double t0 = now_s();
        struct timespec t = {0, 20000000};
        nanosleep(&t, NULL);
        double late = now_s() - t0 - 0.02;
        if (late > worst) worst = late;
    }
    for (int i = 0; i < n; i++) kill(pids[i], SIGKILL);
    for (int i = 0; i < n; i++) waitpid(pids[i], NULL, 0);
    printf("  (20 ms sleep with %d busy processes: at most %.0f ms late)\n", n, worst * 1000);
    check(worst < 0.15, "a sleeping process wakes on time even when every CPU is busy");
}

/* ---- 6. sched_yield: 두 스레드가 양보하며 번갈아 돌아요 ---- */
static volatile long yields[2];
static volatile int ystop;
static void *yielder(void *arg) {
    int me = (int)(intptr_t)arg;
    while (!ystop) {
        yields[me]++;
        sched_yield();
    }
    return NULL;
}

/* ---- 7. 줄 선 프로세스와 돌고 있는 프로세스를 SIGKILL로 끝내기 ---- */
static void kill_storm(int cpus) {
    int n = cpus * 3;
    if (n > 24) n = 24;
    pid_t pids[64];
    for (int i = 0; i < n; i++) {
        pids[i] = fork();
        if (pids[i] == 0) {
            for (;;) work(1000);
        }
    }
    struct timespec pause = {0, 200000000};
    nanosleep(&pause, NULL);
    double t0 = now_s();
    for (int i = 0; i < n; i++) kill(pids[i], SIGKILL);
    int killed = 0;
    for (int i = 0; i < n; i++) {
        int st = 0;
        if (waitpid(pids[i], &st, 0) == pids[i] && WIFSIGNALED(st) && WTERMSIG(st) == SIGKILL) killed++;
    }
    double t = now_s() - t0;
    printf("  (%d busy processes killed and reaped in %.2f s)\n", n, t);
    check(killed == n && t < 3.0, "SIGKILL stops running and waiting busy processes on every CPU");
}

/* ---- 8. fork/exit 폭풍: 짧게 사는 프로세스 300개 ---- */
static void exit_storm(void) {
    int ok = 0;
    for (int i = 0; i < 300; i++) {
        pid_t p = fork();
        if (p == 0) _exit(i & 0x7f);
        int st = 0;
        if (p > 0 && waitpid(p, &st, 0) == p && WIFEXITED(st) && WEXITSTATUS(st) == (i & 0x7f)) ok++;
    }
    check(ok == 300, "300 short-lived processes: fork, exit and waitpid all match");
}

int main(int argc, char **argv) {
    setvbuf(stdout, NULL, _IOLBF, 0);
    int cpus = ncpu();
    if (cpus > 16) cpus = 16;
    if (argc > 1 && strcmp(argv[1], "bench") == 0) {
        spread(cpus, 1);
        double t = pingpong(5000);
        printf("csched bench: pipe round trip %.1f us\n", t * 1e6 / 5000);
        ystop = 0;
        yields[0] = yields[1] = 0;
        pthread_t th[2];
        for (int i = 0; i < 2; i++) pthread_create(&th[i], NULL, yielder, (void *)(intptr_t)i);
        struct timespec ts = {1, 0};
        nanosleep(&ts, NULL);
        ystop = 1;
        for (int i = 0; i < 2; i++) pthread_join(th[i], NULL);
        printf("csched bench: sched_yield %ld per second\n", yields[0] + yields[1]);
        return 0;
    }
    printf("csched: %d CPU(s) online\n", cpus);

    spread(cpus, 0);
    fairness(cpus);

    double t = pingpong(2000);
    if (t >= 0) printf("  (2000 pipe round trips in %.2f s)\n", t);
    check(t >= 0, "pipe ping-pong between two processes: 2000 round trips");

    pthread_barrier_init(&barrier, NULL, BT);
    pthread_t th[BT];
    for (int i = 0; i < BT; i++) pthread_create(&th[i], NULL, barrier_thread, (void *)(intptr_t)i);
    for (int i = 0; i < BT; i++) pthread_join(th[i], NULL);
    int all = 1;
    for (int i = 0; i < BT; i++) all &= passed[i] == BROUNDS;
    check(all, "futex wake storm: 8 threads cross a barrier 300 times");

    sleep_latency(cpus);

    ystop = 0;
    pthread_t yt[2];
    for (int i = 0; i < 2; i++) pthread_create(&yt[i], NULL, yielder, (void *)(intptr_t)i);
    struct timespec ts = {0, 300000000};
    nanosleep(&ts, NULL);
    ystop = 1;
    for (int i = 0; i < 2; i++) pthread_join(yt[i], NULL);
    check(yields[0] > 10 && yields[1] > 10, "sched_yield: two yielding threads both make progress");

    kill_storm(cpus);
    exit_storm();

    if (failed) printf("csched: %d of %d checks FAILED\n", failed, checks);
    else printf("csched: all %d checks passed\n", checks);
    return failed != 0;
}
