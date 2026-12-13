/* 15단계: 잠금을 쪼갠 커널을 여러 CPU에서 한꺼번에 두드려 보는 시험.
 * 프로세스 여러 개가 동시에 파이프, TCP(루프백), UDP, poll, epoll, fork를 써요.
 * 큰 커널 잠금 없이 도는 길(파이프, 소켓, poll/epoll)이 서로 엉키지 않는지,
 * 깨우기를 놓쳐서 멈추지 않는지, 데이터가 섞이거나 빠지지 않는지 봐요.
 *   cstress           모든 검사를 하고 "cstress: all N checks passed"를 찍어요.
 *   cstress quick     반복 횟수를 줄여서 빨리 돌려요.
 * 리눅스(내 컴퓨터)에서 돌려도 똑같이 나와요. */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <sched.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/mman.h>
#include <sys/socket.h>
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

/* 자식들이 어느 CPU에서 돌았는지 모아요. 프로세스마다 자기 표시를 파이프로 보내요
 * (파이프에 PIPE_BUF 이하로 쓰면 한 번에 들어가요). */
static int cpu_pipe[2];
static void mark_cpu(void) {
    int c = sched_getcpu();
    if (c >= 0 && c < 64) {
        unsigned long bit = 1UL << c;
        (void)!write(cpu_pipe[1], &bit, sizeof bit);
    }
}
static unsigned long collect_cpus(void) {
    unsigned long all = 0, bit;
    while (read(cpu_pipe[0], &bit, sizeof bit) == sizeof bit) all |= bit;
    return all;
}

static int full_read(int fd, void *buf, size_t n) {
    size_t got = 0;
    while (got < n) {
        ssize_t r = read(fd, (char *)buf + got, n - got);
        if (r < 0 && errno == EINTR) continue;
        if (r <= 0) return -1;
        got += r;
    }
    return 0;
}

static int full_write(int fd, const void *buf, size_t n) {
    size_t put = 0;
    while (put < n) {
        ssize_t r = write(fd, (const char *)buf + put, n - put);
        if (r < 0 && errno == EINTR) continue;
        if (r <= 0) return -1;
        put += r;
    }
    return 0;
}

/* 자식 n개를 띄워 fn(i)를 돌리고, 모두 0으로 끝났는지 봐요. */
static int run_children(int n, int (*fn)(int)) {
    pid_t pids[16];
    for (int i = 0; i < n; i++) {
        pids[i] = fork();
        if (pids[i] == 0) {
            mark_cpu();
            int r = fn(i);
            mark_cpu();
            _exit(r);
        }
        if (pids[i] < 0) return 0;
    }
    int ok = 1;
    for (int i = 0; i < n; i++) {
        int st;
        if (waitpid(pids[i], &st, 0) != pids[i] || !WIFEXITED(st) || WEXITSTATUS(st) != 0) {
            printf("    child %d: status 0x%x\n", i, st);
            ok = 0;
        }
    }
    return ok;
}

static int rounds = 4000;

/* ---- 1. 파이프 핑퐁: 짝마다 파이프 두 개로 번호를 주고받아요 ---- */
static int pipe_pair(int i) {
    int a[2], b[2];
    if (pipe(a) < 0 || pipe(b) < 0) return 2;
    pid_t p = fork();
    if (p == 0) {
        close(a[1]); close(b[0]);
        mark_cpu();
        for (int k = 0; k < rounds; k++) {
            unsigned v;
            if (full_read(a[0], &v, 4) < 0) _exit(3);
            v += 1;
            if (full_write(b[1], &v, 4) < 0) _exit(4);
        }
        _exit(0);
    }
    close(a[0]); close(b[1]);
    for (int k = 0; k < rounds; k++) {
        unsigned v = (unsigned)(i * 1000000 + k * 2), w;
        if (full_write(a[1], &v, 4) < 0) return 5;
        if (full_read(b[0], &w, 4) < 0) return 6;
        if (w != v + 1) return 7;
    }
    int st;
    waitpid(p, &st, 0);
    return WIFEXITED(st) ? WEXITSTATUS(st) : 8;
}

/* ---- 2. 큰 덩어리 파이프: 한 쪽이 쓰고 한 쪽이 읽으며 합을 맞춰 봐요 ---- */
static int pipe_bulk(int i) {
    int a[2];
    if (pipe(a) < 0) return 2;
    long total = (long)rounds * 64;
    pid_t p = fork();
    if (p == 0) {
        close(a[0]);
        unsigned char buf[1000];
        long sent = 0;
        unsigned seq = i;
        while (sent < total) {
            int n = (int)(total - sent < (long)sizeof buf ? total - sent : (long)sizeof buf);
            for (int k = 0; k < n; k++) buf[k] = (unsigned char)(seq++ * 7);
            if (full_write(a[1], buf, n) < 0) _exit(3);
            sent += n;
        }
        _exit(0);
    }
    close(a[1]);
    unsigned char buf[777];
    long got = 0;
    unsigned seq = i;
    for (;;) {
        ssize_t r = read(a[0], buf, sizeof buf);
        if (r < 0 && errno == EINTR) continue;
        if (r < 0) return 4;
        if (r == 0) break;
        for (int k = 0; k < r; k++)
            if (buf[k] != (unsigned char)(seq++ * 7)) return 5;
        got += r;
    }
    int st;
    waitpid(p, &st, 0);
    if (got != total) return 6;
    return WIFEXITED(st) ? WEXITSTATUS(st) : 7;
}

/* ---- 3. TCP 루프백: epoll 서버 하나, 클라이언트 여러 개가 동시에 메아리를 주고받아요 ---- */
static int tcp_port;
#define TCP_CLIENTS 6
static int tcp_msgs = 300;

static int tcp_client(int i) {
    int s = socket(AF_INET, SOCK_STREAM, 0);
    if (s < 0) return 2;
    struct sockaddr_in a = {.sin_family = AF_INET, .sin_port = htons(tcp_port)};
    a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    if (connect(s, (struct sockaddr *)&a, sizeof a) < 0) return 3;
    char out[64], in[64];
    for (int k = 0; k < tcp_msgs; k++) {
        int n = snprintf(out, sizeof out, "client %d message %d ............", i, k);
        if (full_write(s, out, n) < 0) return 4;
        if (full_read(s, in, n) < 0) return 5;
        if (memcmp(in, out, n) != 0) return 6;
    }
    close(s);
    return 0;
}

static int tcp_test(void) {
    int ls = socket(AF_INET, SOCK_STREAM, 0);
    int one = 1;
    setsockopt(ls, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
    struct sockaddr_in a = {.sin_family = AF_INET, .sin_port = 0};
    a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    if (bind(ls, (struct sockaddr *)&a, sizeof a) < 0 || listen(ls, 16) < 0) return 0;
    socklen_t al = sizeof a;
    getsockname(ls, (struct sockaddr *)&a, &al);
    tcp_port = ntohs(a.sin_port);

    pid_t server = fork();
    if (server == 0) {
        mark_cpu();
        int ep = epoll_create1(0);
        struct epoll_event ev = {.events = EPOLLIN, .data.fd = ls};
        epoll_ctl(ep, EPOLL_CTL_ADD, ls, &ev);
        int done = 0;
        while (done < TCP_CLIENTS) {
            struct epoll_event evs[16];
            int n = epoll_wait(ep, evs, 16, 20000);
            if (n < 0 && errno == EINTR) continue;
            if (n <= 0) _exit(10);
            for (int k = 0; k < n; k++) {
                int fd = evs[k].data.fd;
                if (fd == ls) {
                    int c = accept(ls, NULL, NULL);
                    if (c < 0) continue;
                    struct epoll_event e2 = {.events = EPOLLIN, .data.fd = c};
                    epoll_ctl(ep, EPOLL_CTL_ADD, c, &e2);
                } else {
                    char buf[512];
                    ssize_t r = read(fd, buf, sizeof buf);
                    if (r <= 0) {
                        epoll_ctl(ep, EPOLL_CTL_DEL, fd, NULL);
                        close(fd);
                        done++;
                    } else if (full_write(fd, buf, r) < 0) {
                        _exit(11);
                    }
                }
            }
        }
        _exit(0);
    }
    close(ls);
    int ok = run_children(TCP_CLIENTS, tcp_client);
    int st;
    waitpid(server, &st, 0);
    if (!WIFEXITED(st) || WEXITSTATUS(st) != 0) {
        printf("    server status 0x%x\n", st);
        ok = 0;
    }
    return ok;
}

/* ---- 4. UDP 루프백: 자식마다 자기 소켓 두 개로 주고받아요 ---- */
static int udp_pair(int i) {
    int s1 = socket(AF_INET, SOCK_DGRAM, 0), s2 = socket(AF_INET, SOCK_DGRAM, 0);
    struct sockaddr_in a = {.sin_family = AF_INET}, b = {.sin_family = AF_INET};
    a.sin_addr.s_addr = b.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    if (bind(s1, (struct sockaddr *)&a, sizeof a) < 0 || bind(s2, (struct sockaddr *)&b, sizeof b) < 0) return 2;
    socklen_t l = sizeof a;
    getsockname(s1, (struct sockaddr *)&a, &l);
    l = sizeof b;
    getsockname(s2, (struct sockaddr *)&b, &l);
    struct timeval tv = {.tv_sec = 5};
    setsockopt(s2, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof tv);
    setsockopt(s1, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof tv);
    for (int k = 0; k < rounds / 20; k++) {
        unsigned v = (unsigned)(i << 20 | k), w = 0;
        if (sendto(s1, &v, 4, 0, (struct sockaddr *)&b, sizeof b) != 4) return 3;
        if (recv(s2, &w, 4, 0) != 4 || w != v) return 4;
        if (sendto(s2, &w, 4, 0, (struct sockaddr *)&a, sizeof a) != 4) return 5;
        if (recv(s1, &w, 4, 0) != 4 || w != v) return 6;
    }
    return 0;
}

/* ---- 5. poll로 파이프 여러 개를 한꺼번에 지켜봐요 ---- */
#define POLL_PIPES 4
static int poll_fanin(int i) {
    (void)i;
    int p[POLL_PIPES][2];
    for (int k = 0; k < POLL_PIPES; k++)
        if (pipe(p[k]) < 0) return 2;
    int each = rounds / 10;
    for (int k = 0; k < POLL_PIPES; k++) {
        if (fork() == 0) {
            mark_cpu();
            for (int j = 0; j < POLL_PIPES; j++) {
                close(p[j][0]);
                if (j != k) close(p[j][1]);
            }
            for (int m = 0; m < each; m++) {
                unsigned v = (unsigned)(k << 16 | m);
                if (full_write(p[k][1], &v, 4) < 0) _exit(3);
            }
            _exit(0);
        }
    }
    for (int k = 0; k < POLL_PIPES; k++) close(p[k][1]);
    int next[POLL_PIPES] = {0}, open_pipes = POLL_PIPES;
    while (open_pipes > 0) {
        struct pollfd fds[POLL_PIPES];
        for (int k = 0; k < POLL_PIPES; k++) fds[k] = (struct pollfd){.fd = next[k] < 0 ? -1 : p[k][0], .events = POLLIN};
        int n = poll(fds, POLL_PIPES, 20000);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return 4;
        for (int k = 0; k < POLL_PIPES; k++) {
            if (!(fds[k].revents & (POLLIN | POLLHUP))) continue;
            unsigned v;
            ssize_t r = read(p[k][0], &v, 4);
            if (r == 0) {
                if (next[k] != each) return 5;
                next[k] = -1;
                open_pipes--;
                continue;
            }
            if (r != 4) {
                /* 4바이트가 쪼개져 올 수도 있어요(리눅스도 그래요). 나머지를 마저 읽어요. */
                if (r < 0 || full_read(p[k][0], (char *)&v + r, 4 - r) < 0) return 6;
            }
            if (v != (unsigned)(k << 16 | next[k])) return 7;
            next[k]++;
        }
    }
    for (int k = 0; k < POLL_PIPES; k++) wait(NULL);
    return 0;
}

/* ---- 6. 모든 걸 한꺼번에: 위 시험들을 동시에 돌려요 ---- */
static int mixed(int i) {
    switch (i % 4) {
    case 0: return pipe_pair(i);
    case 1: return pipe_bulk(i);
    case 2: return udp_pair(i);
    default: return poll_fanin(i);
    }
}

/* ---- 7. 시스템 호출 폭풍: getpid, clock_gettime 같은 짧은 호출이 큰 잠금 없이 동시에 돌아요 ---- */
static int syscall_storm(int i) {
    (void)i;
    pid_t me = getpid();
    for (int k = 0; k < rounds * 5; k++) {
        if (getpid() != me) return 2;
        struct timespec t;
        if (clock_gettime(CLOCK_MONOTONIC, &t) < 0) return 3;
    }
    return 0;
}

int main(int argc, char **argv) {
    int quick = argc > 1 && strcmp(argv[1], "quick") == 0;
    if (quick) {
        rounds = 1000;
        tcp_msgs = 80;
    }
    setvbuf(stdout, NULL, _IOLBF, 0);
    signal(SIGPIPE, SIG_IGN);
    if (pipe2(cpu_pipe, O_NONBLOCK) < 0) {
        printf("cstress: pipe failed\n");
        return 1;
    }
    int cpus = ncpu();
    int workers = cpus < 2 ? 2 : cpus;
    if (workers > 8) workers = 8;
    printf("cstress: %d CPU(s) online, %d workers, %d rounds\n", cpus, workers, rounds);
    double t0 = now_s(), t;

    t = now_s();
    check(run_children(workers, pipe_pair), "pipe ping-pong in parallel (each pair checks every number)");
    printf("    %.2f s, %.0f round trips/s\n", now_s() - t, workers * (double)rounds / (now_s() - t));
    t = now_s();
    check(run_children(workers, pipe_bulk), "pipe bulk transfer in parallel (every byte in order)");
    printf("    %.2f s\n", now_s() - t);
    t = now_s();
    check(tcp_test(), "TCP loopback: one epoll server, 6 clients echoing at once");
    printf("    %.2f s\n", now_s() - t);
    t = now_s();
    check(run_children(workers, udp_pair), "UDP loopback pairs in parallel");
    printf("    %.2f s\n", now_s() - t);
    t = now_s();
    check(run_children(workers, poll_fanin), "poll fan-in: 4 writers per reader, nothing lost or reordered");
    printf("    %.2f s\n", now_s() - t);
    t = now_s();
    check(run_children(workers * 2, mixed), "everything at once (pipes, bulk, UDP, poll)");
    printf("    %.2f s\n", now_s() - t);
    t = now_s();
    check(run_children(workers, syscall_storm), "short system calls from every CPU at once");
    printf("    %.2f s\n", now_s() - t);

    int used = __builtin_popcountl(collect_cpus());
    if (cpus >= 2)
        check(used >= 2, "the workers really ran on more than one CPU");
    printf("    workers ran on %d CPU(s)\n", used);

    printf("cstress: total %.2f s\n", now_s() - t0);
    if (failed == 0)
        printf("cstress: all %d checks passed\n", checks);
    else
        printf("cstress: %d of %d checks FAILED\n", failed, checks);
    return failed ? 1 : 0;
}
