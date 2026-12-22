/* (48단계) POSIX 타이머(timer_create), ITIMER_VIRTUAL·PROF, 값을 싣는 시그널(sigqueue), CPU 시간 시계 시험.
 * 하나마다 "ok 이름" 또는 "FAIL 이름: 까닭"을 찍고, 마지막에 "cposixtimer: N ok, M fail". */
#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/signalfd.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int oks, fails;
#define CHECK(name, cond, ...) do { if (cond) { oks++; printf("ok %s\n", name); } else { int e = errno; fails++; printf("FAIL %s: ", name); printf(__VA_ARGS__); printf(" (errno %d)\n", e); } fflush(stdout); } while (0)
#ifndef sigev_notify_thread_id
#define sigev_notify_thread_id __sev_fields.sigev_notify_thread_id
#endif

static long ms_now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000L + t.tv_nsec / 1000000;
}
static long cpu_ms(clockid_t c) {
    struct timespec t;
    if (clock_gettime(c, &t)) return -1;
    return t.tv_sec * 1000L + t.tv_nsec / 1000000;
}
static void ms_sleep(long ms) {
    struct timespec t = {ms / 1000, ms % 1000 * 1000000};
    while (nanosleep(&t, &t) && errno == EINTR) {}
}
static struct itimerspec its(long value_ms, long interval_ms) {
    struct itimerspec i = {{interval_ms / 1000, interval_ms % 1000 * 1000000}, {value_ms / 1000, value_ms % 1000 * 1000000}};
    return i;
}
static struct itimerspec off = {{0, 0}, {0, 0}};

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
/* 커널의 타이머 번호로 직접 불러요(musl은 SIGEV_THREAD에서 번호를 감싸요). */
static int kcreate(clockid_t c, struct sigevent *e, int *id) { return syscall(SYS_timer_create, c, e, id); }
static int kset(int id, int flags, struct itimerspec *n, struct itimerspec *o) { return syscall(SYS_timer_settime, id, flags, n, o); }
static int kget(int id, struct itimerspec *o) { return syscall(SYS_timer_gettime, id, o); }
static int kover(int id) { return syscall(SYS_timer_getoverrun, id); }
static int kdel(int id) { return syscall(SYS_timer_delete, id); }

static void t_basic(void) {
    int id = -1;
    handle(SIGALRM);
    hits = 0;
    CHECK("create_default", kcreate(CLOCK_MONOTONIC, NULL, &id) == 0 && id >= 0, "id %d", id);
    struct itimerspec n = its(60, 0), g;
    long t0 = ms_now();
    CHECK("settime", kset(id, 0, &n, NULL) == 0, "settime");
    CHECK("gettime", kget(id, &g) == 0 && g.it_value.tv_nsec > 0 && g.it_value.tv_nsec <= 60000000 && !g.it_interval.tv_nsec, "%ld", g.it_value.tv_nsec);
    int got = wait_hits(1, 2000);
    long dt = ms_now() - t0;
    CHECK("fires_once", got && dt >= 55 && dt < 1500, "got %d dt %ld", got, dt);
    CHECK("siginfo", last.si_signo == SIGALRM && last.si_code == SI_TIMER && last.si_timerid == id && last.si_value.sival_int == id && last.si_overrun == 0,
          "signo %d code %d id %d/%d val %d", last.si_signo, last.si_code, last.si_timerid, id, last.si_value.sival_int);
    ms_sleep(100);
    CHECK("oneshot", hits == 1 && kget(id, &g) == 0 && !g.it_value.tv_sec && !g.it_value.tv_nsec, "hits %d left %ld", hits, g.it_value.tv_nsec);
    CHECK("delete", kdel(id) == 0 && kget(id, &g) == -1 && errno == EINVAL && kdel(id) == -1 && errno == EINVAL && kover(id) == -1, "delete");

    /* 값, 다른 시그널, 반복 */
    struct sigevent ev;
    memset(&ev, 0, sizeof ev);
    ev.sigev_notify = SIGEV_SIGNAL;
    ev.sigev_signo = SIGRTMIN + 3;
    ev.sigev_value.sival_ptr = (void *)0x123456789abcUL;
    handle(SIGRTMIN + 3);
    hits = 0;
    kcreate(CLOCK_REALTIME, &ev, &id);
    n = its(30, 40);
    kset(id, 0, &n, NULL);
    got = wait_hits(4, 3000);
    CHECK("interval_value", got && last.si_value.sival_ptr == (void *)0x123456789abcUL, "hits %d val %p", hits, last.si_value.sival_ptr);
    struct itimerspec o;
    CHECK("settime_old", kset(id, 0, &off, &o) == 0 && o.it_interval.tv_nsec == 40000000 && o.it_value.tv_nsec > 0 && o.it_value.tv_nsec <= 40000000, "old %ld %ld", o.it_interval.tv_nsec, o.it_value.tv_nsec);
    int h = hits;
    ms_sleep(120);
    CHECK("disarm", hits == h, "%d -> %d", h, hits);
    kdel(id);

    /* 절대 시각 */
    struct timespec now;
    ev.sigev_signo = SIGALRM;
    hits = 0;
    kcreate(CLOCK_REALTIME, &ev, &id);
    clock_gettime(CLOCK_REALTIME, &now);
    struct itimerspec a = {{0, 0}, now};
    a.it_value.tv_nsec += 80000000;
    if (a.it_value.tv_nsec >= 1000000000) a.it_value.tv_nsec -= 1000000000, a.it_value.tv_sec++;
    t0 = ms_now();
    kset(id, TIMER_ABSTIME, &a, NULL);
    got = wait_hits(1, 2000);
    dt = ms_now() - t0;
    CHECK("abstime", got && dt >= 70 && dt < 1500, "got %d dt %ld", got, dt);
    hits = 0;
    a.it_value = now; /* 지난 시각이면 바로 */
    kset(id, TIMER_ABSTIME, &a, NULL);
    CHECK("abstime_past", wait_hits(1, 1000), "hits %d", hits);
    kdel(id);
}

static void t_errors(void) {
    int id;
    struct sigevent ev;
    memset(&ev, 0, sizeof ev);
    ev.sigev_signo = 65;
    CHECK("bad_signo", kcreate(CLOCK_MONOTONIC, &ev, &id) == -1 && errno == EINVAL, "65");
    ev.sigev_signo = 0;
    CHECK("zero_signo", kcreate(CLOCK_MONOTONIC, &ev, &id) == -1 && errno == EINVAL, "0");
    ev.sigev_signo = SIGALRM;
    ev.sigev_notify = 77;
    CHECK("bad_notify", kcreate(CLOCK_MONOTONIC, &ev, &id) == -1 && errno == EINVAL, "77");
    ev.sigev_notify = SIGEV_THREAD_ID;
    ev.sigev_notify_thread_id = 1; /* 다른 프로세스의 스레드 */
    CHECK("foreign_thread", kcreate(CLOCK_MONOTONIC, &ev, &id) == -1 && errno == EINVAL, "tid 1");
    CHECK("bad_clock", kcreate(12345, NULL, &id) == -1 && errno == EINVAL, "clock");
    CHECK("bad_pointer", kcreate(CLOCK_MONOTONIC, NULL, (int *)8) == -1 && errno == EFAULT, "ptr");
    kcreate(CLOCK_MONOTONIC, NULL, &id);
    struct itimerspec n = {{0, 0}, {0, 1000000000}};
    CHECK("bad_nsec", kset(id, 0, &n, NULL) == -1 && errno == EINVAL, "nsec");
    n.it_value.tv_nsec = 0, n.it_value.tv_sec = -1;
    CHECK("negative", kset(id, 0, &n, NULL) == -1 && errno == EINVAL, "sec");
    n.it_value.tv_sec = 0x7fffffffffffffffL; /* 넘치지 않고 영영 안 울려요 */
    CHECK("huge", kset(id, 0, &n, NULL) == 0, "huge");
    kdel(id);
    CHECK("bad_id", kset(999999, 0, &off, NULL) == -1 && errno == EINVAL && kget(-1, &n) == -1 && errno == EINVAL, "id");
}

static void t_overrun(void) {
    /* 막아 둔 동안 놓친 횟수: 시그널은 하나만 오고 si_overrun이 나머지를 세요. 간격이 아주 짧아도 빨리 끝나야 해요. */
    sigset_t set;
    siginfo_t si;
    int id;
    struct sigevent ev;
    memset(&ev, 0, sizeof ev);
    ev.sigev_notify = SIGEV_SIGNAL;
    sigemptyset(&set);
    int sigs[2] = {SIGRTMIN + 4, SIGUSR1};
    for (int k = 0; k < 2; k++) {
        ev.sigev_signo = sigs[k];
        sigaddset(&set, sigs[k]);
        sigprocmask(SIG_BLOCK, &set, NULL);
        kcreate(CLOCK_MONOTONIC, &ev, &id);
        struct itimerspec n = its(20, 20);
        long t0 = ms_now();
        kset(id, 0, &n, NULL);
        ms_sleep(300);
        struct timespec zero = {0, 0};
        sigset_t one;
        sigemptyset(&one);
        sigaddset(&one, sigs[k]);
        int r = sigtimedwait(&one, &si, &zero);
        int over = kover(id);
        long dt = ms_now() - t0;
        CHECK(k ? "overrun_std" : "overrun_rt", r == sigs[k] && si.si_code == SI_TIMER && si.si_overrun >= 12 && si.si_overrun <= dt / 20 + 1 && over == si.si_overrun, "r %d over %d/%d dt %ld", r, si.si_overrun, over, dt);
        CHECK(k ? "one_queued_std" : "one_queued_rt", sigtimedwait(&one, &si, &zero) == -1 && errno == EAGAIN, "second");
        r = sigtimedwait(&one, &si, &(struct timespec){1, 0});
        CHECK(k ? "rearmed_std" : "rearmed_rt", r == sigs[k] && si.si_overrun <= 3, "r %d over %d", r, si.si_overrun);
        /* 줄에 선 시그널도 지우기와 함께 사라져요 */
        ms_sleep(60);
        kdel(id);
        CHECK(k ? "delete_drops_std" : "delete_drops_rt", sigtimedwait(&one, &si, &zero) == -1 && errno == EAGAIN, "still queued");
        /* 1나노초 간격 */
        kcreate(CLOCK_MONOTONIC, &ev, &id);
        struct itimerspec tiny = {{0, 1}, {0, 1}};
        kset(id, 0, &tiny, NULL);
        ms_sleep(200);
        r = sigtimedwait(&one, &si, &zero);
        CHECK(k ? "tiny_std" : "tiny_rt", r == sigs[k] && si.si_overrun >= 100000000, "r %d over %d", r, si.si_overrun);
        kdel(id);
        sigtimedwait(&one, &si, &zero);
    }
    /* 같은 보통 시그널을 쓰는 타이머 둘: 하나가 다른 하나를 덮지 않아요. kill이 끼어도요. */
    int ids[2];
    sigset_t u;
    sigemptyset(&u);
    sigaddset(&u, SIGUSR1);
    ev.sigev_signo = SIGUSR1;
    for (int k = 0; k < 2; k++) {
        ev.sigev_value.sival_int = 100 + k;
        kcreate(CLOCK_MONOTONIC, &ev, &ids[k]);
        struct itimerspec n = its(20, 30);
        kset(ids[k], 0, &n, NULL);
    }
    ms_sleep(100);
    kill(getpid(), SIGUSR1);
    int seen[2] = {0, 0};
    long end = ms_now() + 1500;
    while (ms_now() < end && (seen[0] < 5 || seen[1] < 5)) {
        if (sigtimedwait(&u, &si, &(struct timespec){0, 200000000}) == SIGUSR1 && si.si_code == SI_TIMER)
            seen[si.si_value.sival_int - 100 & 1]++;
    }
    CHECK("two_timers_one_signal", seen[0] >= 5 && seen[1] >= 5, "%d %d", seen[0], seen[1]);
    kdel(ids[0]);
    kdel(ids[1]);
    while (sigtimedwait(&u, &si, &(struct timespec){0, 0}) > 0) {}
    /* 무시하는 시그널: 줄에 안 서도 타이머는 계속 가요 */
    signal(SIGUSR2, SIG_IGN);
    ev.sigev_signo = SIGUSR2;
    kcreate(CLOCK_MONOTONIC, &ev, &id);
    struct itimerspec n = its(20, 20);
    kset(id, 0, &n, NULL);
    ms_sleep(100);
    hits = 0;
    handle(SIGUSR2);
    CHECK("ignored_then_handled", wait_hits(2, 1000), "hits %d", hits);
    kdel(id);
    /* signalfd로 받기 */
    int fd = signalfd(-1, &u, SFD_CLOEXEC);
    ev.sigev_signo = SIGUSR1;
    ev.sigev_value.sival_int = 4321;
    kcreate(CLOCK_MONOTONIC, &ev, &id);
    n = its(20, 0);
    kset(id, 0, &n, NULL);
    struct signalfd_siginfo ssi;
    memset(&ssi, 0, sizeof ssi);
    int r = read(fd, &ssi, sizeof ssi);
    CHECK("signalfd", r == sizeof ssi && ssi.ssi_code == SI_TIMER && ssi.ssi_int == 4321 && (int)ssi.ssi_tid == id, "r %d code %d int %d tid %d", r, ssi.ssi_code, ssi.ssi_int, ssi.ssi_tid);
    close(fd);
    kdel(id);
    sigprocmask(SIG_UNBLOCK, &set, NULL);
}

static volatile int thread_hits, thread_value;
static void on_thread(union sigval v) { thread_value = v.sival_int; __sync_fetch_and_add(&thread_hits, 1); }

static volatile int target_tid, hit_tid, go_on = 1;
static void on_aim(int s, siginfo_t *si, void *u) { hit_tid = syscall(SYS_gettid); }
static void *spin(void *p) {
    target_tid = syscall(SYS_gettid);
    while (go_on) ms_sleep(10);
    return NULL;
}

static void t_none_thread(void) {
    int id;
    struct sigevent ev;
    memset(&ev, 0, sizeof ev);
    ev.sigev_notify = SIGEV_NONE;
    kcreate(CLOCK_MONOTONIC, &ev, &id);
    struct itimerspec n = its(100, 100), g;
    kset(id, 0, &n, NULL);
    ms_sleep(350);
    kget(id, &g);
    CHECK("sigev_none", g.it_value.tv_nsec > 0 && g.it_value.tv_nsec <= 100000000, "left %ld", g.it_value.tv_nsec);
    n = its(30, 0);
    kset(id, 0, &n, NULL);
    ms_sleep(80);
    kget(id, &g);
    CHECK("sigev_none_done", !g.it_value.tv_nsec && !g.it_value.tv_sec, "left %ld", g.it_value.tv_nsec);
    kdel(id);

    /* C 라이브러리의 SIGEV_THREAD(커널에는 SIGEV_THREAD_ID로 와요) */
    timer_t t;
    memset(&ev, 0, sizeof ev);
    ev.sigev_notify = SIGEV_THREAD;
    ev.sigev_notify_function = on_thread;
    ev.sigev_value.sival_int = 77;
    int r = timer_create(CLOCK_MONOTONIC, &ev, &t);
    n = its(20, 20);
    if (r == 0) r = timer_settime(t, 0, &n, NULL);
    long end = ms_now() + 3000;
    while (thread_hits < 3 && ms_now() < end) ms_sleep(10);
    CHECK("sigev_thread", r == 0 && thread_hits >= 3 && thread_value == 77, "r %d hits %d value %d", r, thread_hits, thread_value);
    CHECK("sigev_thread_delete", timer_delete(t) == 0, "delete");

    /* 스레드 콕 집기 */
    pthread_t th;
    pthread_create(&th, NULL, spin, NULL);
    while (!target_tid) ms_sleep(5);
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = on_aim;
    sa.sa_flags = SA_SIGINFO | SA_RESTART;
    sigaction(SIGRTMIN + 5, &sa, NULL);
    memset(&ev, 0, sizeof ev);
    ev.sigev_notify = SIGEV_THREAD_ID;
    ev.sigev_signo = SIGRTMIN + 5;
    ev.sigev_notify_thread_id = target_tid;
    r = kcreate(CLOCK_MONOTONIC, &ev, &id);
    n = its(20, 20);
    kset(id, 0, &n, NULL);
    end = ms_now() + 2000;
    while (!hit_tid && ms_now() < end) ms_sleep(10);
    CHECK("sigev_thread_id", r == 0 && hit_tid == target_tid && hit_tid != getpid(), "r %d hit %d want %d", r, hit_tid, target_tid);
    go_on = 0;
    pthread_join(th, NULL);
    ms_sleep(60); /* 갈 곳이 사라진 타이머: 아무 일도 없어야 해요 */
    CHECK("dead_thread", kget(id, &g) == 0 && kdel(id) == 0, "after thread exit");
}

static void t_limits(void) {
    static int ids[1200];
    int n = 0;
    while (n < 1200 && kcreate(CLOCK_MONOTONIC, NULL, &ids[n]) == 0) n++;
    int e = errno;
    /* 리눅스는 RLIMIT_SIGPENDING까지, Ferrox는 1024개까지 */
    CHECK("many", n >= 1000 && (n == 1200 || e == EAGAIN), "n %d", n);
    /* 1ms마다 1000개: 시스템은 계속 돌아야 하고, 하나도 굶지 않아야 해요(모두 막은 채 줄에 서요) */
    sigset_t s, old;
    siginfo_t si;
    sigemptyset(&s);
    sigaddset(&s, SIGALRM);
    sigprocmask(SIG_BLOCK, &s, &old);
    struct itimerspec fast = its(1, 1);
    for (int i = 0; i < n; i++) kset(ids[i], 0, &fast, NULL);
    ms_sleep(700);
    static char seen[1200];
    int distinct = 0;
    for (int i = 0; i < 20000 && distinct < n; i++) {
        if (sigtimedwait(&s, &si, &(struct timespec){0, 0}) != SIGALRM) { ms_sleep(5); if (i > 5000) break; continue; }
        for (int k = 0; k < n; k++) if (ids[k] == si.si_timerid && !seen[k]) { seen[k] = 1; distinct++; }
    }
    CHECK("many_fire", distinct == n, "%d of %d", distinct, n);
    int bad = 0;
    for (int i = 0; i < n; i++) bad |= kdel(ids[i]);
    CHECK("many_deleted", bad == 0 && sigtimedwait(&s, &si, &(struct timespec){0, 0}) == -1, "delete");
    sigprocmask(SIG_SETMASK, &old, NULL);
}

static void burn(long ms) {
    long end = cpu_ms(CLOCK_PROCESS_CPUTIME_ID) + ms;
    volatile unsigned x = 0;
    while (cpu_ms(CLOCK_PROCESS_CPUTIME_ID) < end) for (int i = 0; i < 200000; i++) x += i;
}
static void *burner(void *p) { burn((long)p); return NULL; }

static void t_cpu(void) {
    long p0 = cpu_ms(CLOCK_PROCESS_CPUTIME_ID), t0 = cpu_ms(CLOCK_THREAD_CPUTIME_ID);
    pthread_t th;
    pthread_create(&th, NULL, burner, (void *)150L);
    pthread_join(th, NULL);
    long p1 = cpu_ms(CLOCK_PROCESS_CPUTIME_ID), t1 = cpu_ms(CLOCK_THREAD_CPUTIME_ID);
    CHECK("process_clock", p1 - p0 >= 120 && t1 - t0 <= 80, "process %ld thread %ld", p1 - p0, t1 - t0);
    clockid_t c;
    CHECK("getcpuclockid", pthread_getcpuclockid(pthread_self(), &c) == 0 && cpu_ms(c) >= 0, "clock %d", c);

    int id;
    handle(SIGALRM);
    hits = 0;
    CHECK("cpu_timer_create", kcreate(CLOCK_PROCESS_CPUTIME_ID, NULL, &id) == 0, "create");
    struct itimerspec n = its(100, 0);
    kset(id, 0, &n, NULL);
    ms_sleep(300);
    int asleep = hits;
    long c0 = cpu_ms(CLOCK_PROCESS_CPUTIME_ID);
    volatile unsigned x = 0;
    long end = ms_now() + 5000;
    while (!hits && ms_now() < end) for (int i = 0; i < 100000; i++) x += i;
    long used = cpu_ms(CLOCK_PROCESS_CPUTIME_ID) - c0;
    CHECK("cpu_timer", asleep == 0 && hits == 1 && used >= 50 && used < 1000, "asleep %d hits %d used %ld", asleep, hits, used);
    kdel(id);
    CHECK("thread_cpu_timer", kcreate(CLOCK_THREAD_CPUTIME_ID, NULL, &id) == 0 && kdel(id) == 0, "create");

    int which[2] = {ITIMER_VIRTUAL, ITIMER_PROF}, sig[2] = {SIGVTALRM, SIGPROF};
    const char *name[2] = {"itimer_virtual", "itimer_prof"};
    for (int k = 0; k < 2; k++) {
        handle(sig[k]);
        hits = 0;
        struct itimerval v = {{0, 30000}, {0, 50000}}, cur, zero = {{0, 0}, {0, 0}};
        int r = setitimer(which[k], &v, NULL);
        ms_sleep(200);
        asleep = hits;
        getitimer(which[k], &cur);
        end = ms_now() + 5000;
        while (hits < 3 && ms_now() < end) for (int i = 0; i < 100000; i++) x += i;
        int h = hits;
        setitimer(which[k], &zero, &v);
        CHECK(name[k], r == 0 && asleep == 0 && h >= 3 && last.si_signo == sig[k] && cur.it_value.tv_usec > 0 && v.it_interval.tv_usec == 30000, "r %d asleep %d hits %d left %ld int %ld", r, asleep, h, (long)cur.it_value.tv_usec, (long)v.it_interval.tv_usec);
    }
    struct itimerval v;
    CHECK("itimer_bad", getitimer(3, &v) == -1 && errno == EINVAL, "3");
    int refused = 0;
    for (int k = 0; k < 3; k++) {
        struct itimerval w = {{0, 0}, {0, 0x7fffffffffffffffL}}, x = {{-1, 0}, {1, 0}};
        refused += syscall(SYS_setitimer, k, &w, NULL) == -1 && errno == EINVAL;
        refused += syscall(SYS_setitimer, k, &x, NULL) == -1 && errno == EINVAL;
    }
    CHECK("itimer_bad_usec", refused == 6, "%d of 6", refused);
}

static void t_inherit(char *self) {
    int id;
    struct sigevent ev;
    memset(&ev, 0, sizeof ev);
    ev.sigev_signo = SIGALRM;
    handle(SIGALRM);
    kcreate(CLOCK_MONOTONIC, &ev, &id);
    struct itimerspec n = its(40, 40), g;
    kset(id, 0, &n, NULL);
    int st;
    pid_t p = fork();
    if (p == 0) _exit(kget(id, &g) == -1 && errno == EINVAL ? 0 : 1);
    while (waitpid(p, &st, 0) < 0 && errno == EINTR) {}
    CHECK("fork_no_timers", WIFEXITED(st) && WEXITSTATUS(st) == 0, "status %x", st);
    /* exec하면 타이머도, 막아 둔 채 줄에 선 그 시그널도 사라져요 */
    p = fork();
    if (p == 0) {
        sigset_t s;
        sigemptyset(&s);
        sigaddset(&s, SIGALRM);
        sigprocmask(SIG_BLOCK, &s, NULL);
        kcreate(CLOCK_MONOTONIC, &ev, &id);
        n = its(20, 20);
        kset(id, 0, &n, NULL);
        ms_sleep(80);
        char num[16];
        snprintf(num, sizeof num, "%d", id);
        execl(self, self, "exec-check", num, NULL);
        _exit(9);
    }
    while (waitpid(p, &st, 0) < 0 && errno == EINTR) {}
    CHECK("exec_no_timers", WIFEXITED(st) && WEXITSTATUS(st) == 0, "status %x", st);
    kdel(id);
}

static int exec_check(int id) {
    struct itimerspec g;
    sigset_t p;
    if (kget(id, &g) != -1 || errno != EINVAL) return 1;
    ms_sleep(60);
    sigpending(&p);
    return sigismember(&p, SIGALRM) ? 2 : 0;
}

static int kqueue(pid_t pid, int sig, siginfo_t *si) { return syscall(SYS_rt_sigqueueinfo, pid, sig, si); }

static void t_queue(void) {
    sigset_t s, old;
    siginfo_t si;
    struct timespec zero = {0, 0};
    int rt = SIGRTMIN + 6;
    sigemptyset(&s);
    sigaddset(&s, rt);
    sigprocmask(SIG_BLOCK, &s, &old);
    int bad = 0;
    for (int i = 0; i < 5; i++) bad |= sigqueue(getpid(), rt, (union sigval){.sival_int = 1000 + i});
    int order = 1;
    for (int i = 0; i < 5; i++) {
        memset(&si, 0, sizeof si);
        int r = sigtimedwait(&s, &si, &zero);
        order &= r == rt && si.si_code == SI_QUEUE && si.si_value.sival_int == 1000 + i && si.si_pid == getpid() && si.si_uid == getuid();
    }
    CHECK("sigqueue_order", !bad && order && sigtimedwait(&s, &si, &zero) == -1, "bad %d order %d", bad, order);
    /* 부모와 자식 사이 */
    pid_t me = getpid();
    pid_t p = fork();
    if (p == 0) _exit(sigqueue(me, rt, (union sigval){.sival_ptr = (void *)0xfeedfaceUL}) ? 1 : 0);
    int r = sigtimedwait(&s, &si, &(struct timespec){3, 0});
    int st;
    waitpid(p, &st, 0);
    CHECK("sigqueue_child", r == rt && si.si_value.sival_ptr == (void *)0xfeedfaceUL && si.si_pid == p, "r %d val %p pid %d/%d", r, si.si_value.sival_ptr, si.si_pid, p);
    /* 커널이나 kill, tgkill이 보낸 척은 남에게 못 해요 */
    p = fork();
    if (p == 0) { pause(); _exit(0); }
    memset(&si, 0, sizeof si);
    si.si_signo = rt;
    int codes[3] = {SI_USER, SI_TKILL, SI_KERNEL}, refused = 0;
    for (int i = 0; i < 3; i++) {
        si.si_code = codes[i];
        refused += kqueue(p, rt, &si) == -1 && errno == EPERM;
    }
    CHECK("forge_refused", refused == 3, "%d of 3", refused);
    si.si_code = SI_USER;
    CHECK("forge_self_ok", kqueue(getpid(), rt, &si) == 0 && sigtimedwait(&s, &si, &zero) == rt && si.si_code == SI_USER, "self");
    si.si_code = SI_QUEUE;
    CHECK("tgsigqueue", syscall(SYS_rt_tgsigqueueinfo, getpid(), syscall(SYS_gettid), rt, &si) == 0 && sigtimedwait(&s, &si, &zero) == rt, "tg");
    CHECK("tgsigqueue_wrong_group", syscall(SYS_rt_tgsigqueueinfo, getpid(), p, rt, &si) == -1 && errno == ESRCH, "wrong group");
    CHECK("sigqueue_bad", sigqueue(getpid(), 65, (union sigval){0}) == -1 && errno == EINVAL && sigqueue(999999, rt, (union sigval){0}) == -1 && errno == ESRCH, "bad");
    /* 흉내 낸 SI_TIMER는 보통 값처럼 지나가요 */
    int id;
    kcreate(CLOCK_MONOTONIC, NULL, &id);
    memset(&si, 0, sizeof si);
    si.si_code = SI_TIMER;
    si.si_timerid = id;
    si.si_overrun = 55;
    r = kqueue(getpid(), rt, &si);
    memset(&si, 0, sizeof si);
    int w = sigtimedwait(&s, &si, &zero);
    CHECK("fake_timer_info", r == 0 && w == rt && si.si_code == SI_TIMER && si.si_overrun == 55 && kover(id) == 0, "r %d w %d over %d", r, w, si.si_overrun);
    kdel(id);
    kill(p, SIGKILL);
    waitpid(p, &st, 0);
    if (getuid() == 0) {
        /* 다른 사용자에게는 안 돼요 */
        p = fork();
        if (p == 0) {
            if (setgid(1000) || setuid(1000)) _exit(3);
            _exit(sigqueue(me, rt, (union sigval){1}) == -1 && errno == EPERM ? 0 : 1);
        }
        waitpid(p, &st, 0);
        CHECK("sigqueue_other_user", WIFEXITED(st) && WEXITSTATUS(st) == 0 && sigtimedwait(&s, &si, &zero) == -1, "status %x", st);
    }
    /* 보통 시그널은 줄을 서지 않아요: 먼저 온 것의 설명이 남고 나중 것은 사라져요 */
    sigset_t one;
    sigemptyset(&one);
    sigaddset(&one, SIGUSR1);
    sigprocmask(SIG_BLOCK, &one, NULL);
    sigqueue(me, SIGUSR1, (union sigval){.sival_int = 1});
    sigqueue(me, SIGUSR1, (union sigval){.sival_int = 2});
    memset(&si, 0, sizeof si);
    w = sigtimedwait(&one, &si, &zero);
    CHECK("standard_signal_first_wins", w == SIGUSR1 && si.si_value.sival_int == 1 && sigtimedwait(&one, &si, &zero) == -1, "w %d value %d", w, si.si_value.sival_int);
    /* 줄은 끝이 있어요 */
    long n = 0;
    while (n < 200000 && sigqueue(getpid(), rt, (union sigval){.sival_int = n}) == 0) n++;
    int e = errno;
    long back = 0;
    while (sigtimedwait(&s, &si, &zero) == rt) back++;
    CHECK("queue_limit", e == EAGAIN && n >= 1000 && back == n, "n %ld back %ld errno %d", n, back, e);
    sigprocmask(SIG_SETMASK, &old, NULL);
}

static void *arms_and_ends(void *a) {
    struct itimerval v = {{0, 0}, {0, 150000}};
    setitimer(ITIMER_REAL, &v, NULL);
    return a;
}

/* setitimer(ITIMER_REAL)는 프로세스의 것이에요: 건 스레드가 끝나도 다른 스레드에서 보이고 울려요 */
static void t_real(void) {
    struct itimerval g;
    pthread_t t;
    handle(SIGALRM);
    hits = 0;
    pthread_create(&t, NULL, arms_and_ends, NULL);
    pthread_join(t, NULL);
    getitimer(ITIMER_REAL, &g);
    CHECK("itimer_real_is_per_process", (g.it_value.tv_usec || g.it_value.tv_sec) && wait_hits(1, 3000), "left %ld hits %d", (long)g.it_value.tv_usec, hits);
}

int main(int argc, char **argv) {
    if (argc == 3 && !strcmp(argv[1], "exec-check")) return exec_check(atoi(argv[2]));
    t_basic();
    t_errors();
    t_overrun();
    t_none_thread();
    t_limits();
    t_cpu();
    t_inherit("/proc/self/exe");
    t_queue();
    t_real();
    printf("cposixtimer: %d ok, %d fail\n", oks, fails);
    return fails ? 1 : 0;
}
