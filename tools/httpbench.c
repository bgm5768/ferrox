/*
 * (15단계) 호스트에서 OS 안의 웹 서버에 동시에 요청을 많이 보내는 작은 C 프로그램.
 *
 *     gcc -O2 -o target/httpbench tools/httpbench.c
 *     target/httpbench [-c 동시연결수] [-t 초] [-p 포트] [-h 주소] [-e 기대하는글자]
 *
 * tools/loadtest.py(14단계)와 하는 일은 같아요. 다만 파이썬은 스레드가 많아도 한 번에 하나만
 * 돌아서(GIL) 초당 2천 건 근처에서 파이썬이 먼저 지쳐요. 그러면 OS가 빨라졌는지 알 수 없어서,
 * epoll 하나로 연결 여러 개를 동시에 굴리는 C 프로그램을 따로 만들었어요.
 * 연결 하나 = 요청 하나(HTTP/1.0, Connection: close)예요. 응답을 끝까지(상대가 닫을 때까지) 읽고,
 * "200 OK"와 기대하는 글자가 있으면 성공으로 쳐요.
 */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#define MAXC 512

struct conn {
    int fd;
    int sent;
    size_t got;
    double start;
    char buf[1024];
};

static double now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec + ts.tv_nsec / 1e9;
}

static struct sockaddr_in addr;
static char request[256];
static size_t request_len;
static const char *expect = "";
static long ok, failed;
static double slowest;
/* (18단계) 응답 시간 분포: 1 ms 칸 10000개(10초까지). */
static long hist[10001];
static int ep;

static void start(struct conn *c) {
    c->fd = socket(AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
    c->sent = 0;
    c->got = 0;
    c->start = now();
    int r = connect(c->fd, (struct sockaddr *)&addr, sizeof addr);
    if (r < 0 && errno != EINPROGRESS) {
        close(c->fd);
        c->fd = -1;
        failed++;
        return;
    }
    struct epoll_event ev = {.events = EPOLLOUT | EPOLLIN, .data.ptr = c};
    epoll_ctl(ep, EPOLL_CTL_ADD, c->fd, &ev);
}

static void finish(struct conn *c, int good) {
    epoll_ctl(ep, EPOLL_CTL_DEL, c->fd, NULL);
    close(c->fd);
    c->fd = -1;
    if (good) {
        c->buf[c->got < sizeof c->buf ? c->got : sizeof c->buf - 1] = 0;
        good = strstr(c->buf, " 200 ") != NULL && strstr(c->buf, expect) != NULL;
    }
    if (good) {
        ok++;
        double dt = now() - c->start;
        if (dt > slowest) slowest = dt;
        int ms = (int)(dt * 1000);
        hist[ms > 10000 ? 10000 : ms]++;
    } else {
        failed++;
    }
}

int main(int argc, char **argv) {
    int clients = 16, port = 5581;
    double seconds = 10;
    const char *host = "127.0.0.1", *path = "/";
    for (int i = 1; i + 1 < argc; i += 2) {
        if (!strcmp(argv[i], "-c")) clients = atoi(argv[i + 1]);
        else if (!strcmp(argv[i], "-t")) seconds = atof(argv[i + 1]);
        else if (!strcmp(argv[i], "-p")) port = atoi(argv[i + 1]);
        else if (!strcmp(argv[i], "-h")) host = argv[i + 1];
        else if (!strcmp(argv[i], "-e")) expect = argv[i + 1];
        else if (!strcmp(argv[i], "-u")) path = argv[i + 1];
        else {
            fprintf(stderr, "usage: httpbench [-c clients] [-t seconds] [-p port] [-h host] [-u path] [-e text]\n");
            return 2;
        }
    }
    if (clients < 1) clients = 1;
    if (clients > MAXC) clients = MAXC;
    addr.sin_family = AF_INET;
    addr.sin_port = htons(port);
    inet_pton(AF_INET, host, &addr.sin_addr);
    request_len = snprintf(request, sizeof request, "GET %s HTTP/1.0\r\nHost: %s\r\n\r\n", path, host);

    ep = epoll_create1(0);
    static struct conn conns[MAXC];
    double t0 = now(), deadline = t0 + seconds;
    for (int i = 0; i < clients; i++) start(&conns[i]);
    struct epoll_event evs[MAXC];
    for (;;) {
        double t = now();
        if (t >= deadline) break;
        int n = epoll_wait(ep, evs, MAXC, 100);
        for (int i = 0; i < n; i++) {
            struct conn *c = evs[i].data.ptr;
            if (c->fd < 0) continue;
            if (!c->sent && (evs[i].events & (EPOLLOUT | EPOLLERR | EPOLLHUP))) {
                int err = 0;
                socklen_t el = sizeof err;
                getsockopt(c->fd, SOL_SOCKET, SO_ERROR, &err, &el);
                if (err || write(c->fd, request, request_len) != (ssize_t)request_len) {
                    finish(c, 0);
                } else {
                    c->sent = 1;
                    struct epoll_event ev = {.events = EPOLLIN, .data.ptr = c};
                    epoll_ctl(ep, EPOLL_CTL_MOD, c->fd, &ev);
                }
            } else if (c->sent && (evs[i].events & (EPOLLIN | EPOLLERR | EPOLLHUP))) {
                for (;;) {
                    ssize_t r = read(c->fd, c->buf + (c->got < sizeof c->buf - 1 ? c->got : 0),
                                     c->got < sizeof c->buf - 1 ? sizeof c->buf - 1 - c->got : sizeof c->buf - 1);
                    if (r > 0) {
                        if (c->got < sizeof c->buf - 1) c->got += r;
                        continue;
                    }
                    if (r == 0) finish(c, 1);
                    else if (errno != EAGAIN) finish(c, 0);
                    break;
                }
            }
            if (c->fd < 0 && now() < deadline) start(c);
        }
        /* 10초 넘게 답이 없는 연결은 실패로 치고 새로 시작해요. */
        t = now();
        for (int i = 0; i < clients; i++) {
            if (conns[i].fd >= 0 && t - conns[i].start > 10) {
                finish(&conns[i], 0);
                if (t < deadline) start(&conns[i]);
            } else if (conns[i].fd < 0 && t < deadline) {
                start(&conns[i]);
            }
        }
    }
    double took = now() - t0;
    printf("httpbench: %s:%d%s, %d connections, %.1f s: %ld ok (%.0f requests/s), %ld failed, slowest %.3f s\n",
           host, port, path, clients, took, ok, ok / took, failed, slowest);
    /* 반쯤(p50), 99%(p99) 연결이 끝난 시간과 1초 넘게 걸린 연결 수 */
    long seen = 0, over1s = 0;
    int p50 = -1, p99 = -1;
    for (int i = 0; i <= 10000; i++) {
        seen += hist[i];
        if (p50 < 0 && seen * 2 >= ok && ok) p50 = i;
        if (p99 < 0 && seen * 100 >= ok * 99 && ok) p99 = i;
        if (i >= 1000) over1s += hist[i];
    }
    printf("httpbench: latency p50 %d ms, p99 %d ms, over 1 s %ld\n", p50, p99, over1s);
    return failed == 0 && ok > 0 ? 0 : 1;
}
