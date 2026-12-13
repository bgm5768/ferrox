/* 17단계: 연결별 네트워크 잠금 시험. 여러 CPU에서 TCP 연결 여러 개를 한꺼번에 열고, 주고받고, 닫아요.
 * 커널의 TCP는 이제 연결마다 따로 잠그고(연결 표는 64칸으로 나눠 잠가요), 기다리는 태스크는 자기 소켓에
 * 일이 생길 때만 깨요. 그게 맞게 돌아가는지 봐요: 데이터가 섞이거나 빠지지 않는지, 깨우기를 놓쳐서
 * 멈추지 않는지, 다른 소켓의 일로 엉뚱하게 깨지 않는지.
 *   cconn          모든 검사를 하고 "cconn: all N checks passed"를 찍어요.
 *   cconn quick    횟수를 줄여서 빨리 돌려요.
 * 리눅스(내 컴퓨터)에서 돌려도 똑같이 나와요. */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <poll.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/socket.h>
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

static int listen_on(int port, int backlog) {
    int s = socket(AF_INET, SOCK_STREAM, 0);
    int one = 1;
    setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
    struct sockaddr_in a = {0};
    a.sin_family = AF_INET;
    a.sin_port = htons(port);
    a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    if (bind(s, (struct sockaddr *)&a, sizeof a) < 0 || listen(s, backlog) < 0) {
        perror("listen");
        close(s);
        return -1;
    }
    return s;
}

static int connect_local(int port) {
    int s = socket(AF_INET, SOCK_STREAM, 0);
    struct sockaddr_in a = {0};
    a.sin_family = AF_INET;
    a.sin_port = htons(port);
    a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    for (int tries = 0; tries < 50; tries++) {
        if (connect(s, (struct sockaddr *)&a, sizeof a) == 0) return s;
        if (errno != ECONNREFUSED && errno != EAGAIN && errno != ETIMEDOUT) break;
        close(s);
        usleep(20000);
        s = socket(AF_INET, SOCK_STREAM, 0);
    }
    close(s);
    return -1;
}

static int write_all(int fd, const char *p, size_t n) {
    while (n > 0) {
        ssize_t w = write(fd, p, n);
        if (w < 0 && errno == EINTR) continue;
        if (w <= 0) return -1;
        p += w;
        n -= (size_t)w;
    }
    return 0;
}

static unsigned long cpu_bit(void) {
    int c = sched_getcpu();
    return (c >= 0 && c < 64) ? 1UL << c : 0;
}

/* ---- 1. 일꾼 여러 개(스레드마다 epoll 하나)가 같은 듣는 소켓을 나눠 받는 에코 서버 ---- */
#define PORT1 7101
#define MAXW 8
static int g_ls;
static atomic_int stop_servers;
static atomic_int served[MAXW];
static atomic_ulong server_cpus;

static void *echo_worker(void *arg) {
    int id = (int)(intptr_t)arg;
    int ep = epoll_create1(0);
    struct epoll_event e = {.events = EPOLLIN, .data.u64 = (uint64_t)g_ls};
    epoll_ctl(ep, EPOLL_CTL_ADD, g_ls, &e);
    struct epoll_event ev[16];
    char buf[4096];
    while (!atomic_load(&stop_servers)) {
        int n = epoll_wait(ep, ev, 16, 200);
        for (int i = 0; i < n; i++) {
            int fd = (int)ev[i].data.u64;
            if (fd == g_ls) {
                for (;;) {
                    int a = accept(g_ls, NULL, NULL);
                    if (a < 0) break;
                    struct epoll_event ce = {.events = EPOLLIN | EPOLLRDHUP, .data.u64 = (uint64_t)a};
                    if (epoll_ctl(ep, EPOLL_CTL_ADD, a, &ce) < 0) close(a);
                    atomic_fetch_add(&served[id], 1);
                    atomic_fetch_or(&server_cpus, cpu_bit());
                }
                continue;
            }
            ssize_t got = read(fd, buf, sizeof buf);
            if (got <= 0) {
                epoll_ctl(ep, EPOLL_CTL_DEL, fd, NULL);
                close(fd);
                continue;
            }
            if (write_all(fd, buf, (size_t)got) < 0) {
                epoll_ctl(ep, EPOLL_CTL_DEL, fd, NULL);
                close(fd);
            }
        }
    }
    close(ep);
    return NULL;
}

static int per_client = 25;
static atomic_int good_conns, bad_conns;
static atomic_ulong client_cpus;

/* 연결마다 다른 무늬를 3000바이트(세그먼트 여러 개) 보내고, 돌아온 것이 똑같은지 봐요. */
static void *echo_client(void *arg) {
    int me = (int)(intptr_t)arg;
    char out[3000], in[3000];
    for (int k = 0; k < per_client; k++) {
        for (int i = 0; i < (int)sizeof out; i++) out[i] = (char)('a' + (me * 7 + k * 3 + i) % 26);
        int s = connect_local(PORT1);
        atomic_fetch_or(&client_cpus, cpu_bit());
        if (s < 0) {
            atomic_fetch_add(&bad_conns, 1);
            continue;
        }
        int ok = write_all(s, out, sizeof out) == 0;
        size_t have = 0;
        while (ok && have < sizeof in) {
            ssize_t r = read(s, in + have, sizeof in - have);
            if (r <= 0) ok = 0;
            else have += (size_t)r;
        }
        ok = ok && memcmp(in, out, sizeof out) == 0;
        close(s);
        atomic_fetch_add(ok ? &good_conns : &bad_conns, 1);
    }
    return NULL;
}

static void test_workers(int cpus) {
    int workers = cpus < 2 ? 2 : (cpus > MAXW ? MAXW : cpus);
    int clients = 8;
    g_ls = listen_on(PORT1, 64);
    check(g_ls >= 0, "listening on 127.0.0.1:7101");
    if (g_ls < 0) return;
    fcntl(g_ls, F_SETFL, fcntl(g_ls, F_GETFL) | O_NONBLOCK);
    pthread_t w[MAXW], c[16];
    for (int i = 0; i < workers; i++) pthread_create(&w[i], NULL, echo_worker, (void *)(intptr_t)i);
    double t0 = now_s();
    for (int i = 0; i < clients; i++) pthread_create(&c[i], NULL, echo_client, (void *)(intptr_t)i);
    for (int i = 0; i < clients; i++) pthread_join(c[i], NULL);
    double dt = now_s() - t0;
    atomic_store(&stop_servers, 1);
    for (int i = 0; i < workers; i++) pthread_join(w[i], NULL);
    close(g_ls);

    int total = clients * per_client, busy_workers = 0, sum = 0;
    for (int i = 0; i < workers; i++) {
        sum += atomic_load(&served[i]);
        if (atomic_load(&served[i]) > 0) busy_workers++;
    }
    printf("cconn: %d connections x 3000 bytes echoed in %.2f s by %d epoll workers (%d took some), %d clients\n",
           total, dt, workers, busy_workers, clients);
    char what[160];
    snprintf(what, sizeof what, "%d clients x %d connections, every byte came back in order (%d good, %d bad)",
             clients, per_client, atomic_load(&good_conns), atomic_load(&bad_conns));
    check(atomic_load(&good_conns) == total && atomic_load(&bad_conns) == 0, what);
    check(sum == total, "every connection was accepted exactly once by one of the workers");
    check(cpus == 1 || busy_workers >= 2,
          cpus == 1 ? "one CPU: the workers share the listening socket" : "the shared listening socket handed connections to more than one worker");
    int sc = __builtin_popcountl(atomic_load(&server_cpus)), cc = __builtin_popcountl(atomic_load(&client_cpus));
    snprintf(what, sizeof what, "servers ran on %d CPU(s), clients on %d CPU(s)", sc, cc);
    check(cpus == 1 ? (sc == 1 && cc == 1) : (sc + cc >= 3), what);
}

/* ---- 2. 여러 스레드가 막히는 accept()로 같은 듣는 소켓을 기다려요: 아무도 멈춰 있으면 안 돼요 ---- */
#define PORT2 7102
static int g_ls2;
static atomic_int accepted2;
static void *blocking_acceptor(void *arg) {
    (void)arg;
    int a = accept(g_ls2, NULL, NULL);
    if (a >= 0) {
        atomic_fetch_add(&accepted2, 1);
        char b[8];
        ssize_t r = read(a, b, sizeof b);
        if (r > 0) write_all(a, b, (size_t)r);
        close(a);
    }
    return NULL;
}

static void test_blocking_accept(void) {
    g_ls2 = listen_on(PORT2, 16);
    if (g_ls2 < 0) {
        check(0, "listening on 127.0.0.1:7102");
        return;
    }
    pthread_t t[4];
    for (int i = 0; i < 4; i++) pthread_create(&t[i], NULL, blocking_acceptor, NULL);
    usleep(100000); /* 모두 accept()에서 잠들게 */
    int ok = 1;
    for (int i = 0; i < 4; i++) {
        int s = connect_local(PORT2);
        char b[2] = {'0' + i, 0}, back[2] = {0};
        if (s < 0 || write_all(s, b, 1) < 0 || read(s, back, 1) != 1 || back[0] != b[0]) ok = 0;
        if (s >= 0) close(s);
    }
    for (int i = 0; i < 4; i++) pthread_join(t[i], NULL);
    close(g_ls2);
    check(ok && atomic_load(&accepted2) == 4, "four threads asleep in accept() on one socket: four connections, each answered once");
}

/* ---- 3. 한 소켓을 기다리는 동안 다른 소켓들에 일이 많아도 엉뚱하게 깨지 않고, 제 일에는 바로 깨요 ---- */
#define PORT3 7103
static void *noisy_pair(void *arg) {
    int *fds = arg;
    char buf[256];
    memset(buf, 'n', sizeof buf);
    for (int i = 0; i < 200; i++) {
        if (write_all(fds[0], buf, sizeof buf) < 0) break;
        size_t have = 0;
        while (have < sizeof buf) {
            ssize_t r = read(fds[1], buf + have, sizeof buf - have);
            if (r <= 0) return NULL;
            have += (size_t)r;
        }
    }
    return NULL;
}

static void test_quiet_wait(void) {
    int ls = listen_on(PORT3, 16);
    if (ls < 0) {
        check(0, "listening on 127.0.0.1:7103");
        return;
    }
    /* 조용한 연결 하나와 시끄러운 연결 둘 */
    int quiet_c = connect_local(PORT3), quiet_s = accept(ls, NULL, NULL);
    int noisy[2][2];
    for (int i = 0; i < 2; i++) {
        noisy[i][0] = connect_local(PORT3);
        noisy[i][1] = accept(ls, NULL, NULL);
    }
    pthread_t t[2];
    for (int i = 0; i < 2; i++) pthread_create(&t[i], NULL, noisy_pair, noisy[i]);
    /* 조용한 소켓을 poll로 0.5초 기다려요: 다른 연결이 아무리 바빠도 시간이 다 될 때까지 아무것도 없어야 해요 */
    struct pollfd p = {.fd = quiet_s, .events = POLLIN};
    double t0 = now_s();
    int n = poll(&p, 1, 500);
    double dt = now_s() - t0;
    check(n == 0 && dt >= 0.4, "poll on a quiet socket times out while other connections are busy");
    for (int i = 0; i < 2; i++) pthread_join(t[i], NULL);
    /* 이제 조용한 소켓에 일이 생기면 바로 깨야 해요 */
    write_all(quiet_c, "q", 1);
    t0 = now_s();
    n = poll(&p, 1, 3000);
    dt = now_s() - t0;
    check(n == 1 && (p.revents & POLLIN) && dt < 1.0, "and wakes right away when its own data arrives");
    for (int i = 0; i < 2; i++) close(noisy[i][0]), close(noisy[i][1]);
    close(quiet_c);
    close(quiet_s);
    close(ls);
}

int main(int argc, char **argv) {
    setvbuf(stdout, NULL, _IONBF, 0);
    signal(SIGPIPE, SIG_IGN);
    if (argc > 1 && strcmp(argv[1], "quick") == 0) per_client = 8;
    int cpus = ncpu();
    printf("cconn: %d CPU(s) online\n", cpus);
    test_workers(cpus);
    test_blocking_accept();
    test_quiet_wait();
    if (failed) printf("cconn: %d of %d checks FAILED\n", failed, checks);
    else printf("cconn: all %d checks passed\n", checks);
    return failed != 0;
}
