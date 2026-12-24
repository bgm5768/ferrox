/* 14단계: epoll. 서버가 연결 여러 개를 한 스레드로 지켜보는 방법.
 *   cepoll              모든 검사를 하고 "cepoll: all N checks passed"를 찍어요.
 *   cepoll serve PORT [N]   epoll로 여러 연결을 받는 작은 HTTP 서버(Ctrl+C로 끝). (17단계) 일꾼 N개(기본 1,
 *                           -1이면 CPU 수만큼). 일꾼마다 epoll 하나, 듣는 소켓은 같이 써요
 * 리눅스(내 컴퓨터)에서 돌려도 똑같이 나와요. */
#define _GNU_SOURCE
#include <sched.h>
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int checks, failed;
static void check(int ok, const char *what) {
    checks++;
    if (!ok) failed++;
    printf("  [%s] %s\n", ok ? "ok" : "FAIL", what);
}

static long now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static int add(int ep, int fd, unsigned events, unsigned long data) {
    struct epoll_event e;
    memset(&e, 0, sizeof e);
    e.events = events;
    e.data.u64 = data;
    return epoll_ctl(ep, EPOLL_CTL_ADD, fd, &e);
}

static int listen_on(int port) {
    int s = socket(AF_INET, SOCK_STREAM, 0);
    int one = 1;
    setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
    struct sockaddr_in a;
    memset(&a, 0, sizeof a);
    a.sin_family = AF_INET;
    a.sin_port = htons(port);
    a.sin_addr.s_addr = htonl(INADDR_ANY);
    /* (18단계) 대기열 16 -> 128. 동시 연결이 32개면 16칸은 모자라서 SYN을 버리고 1초씩 기다리게 돼요. */
    if (bind(s, (struct sockaddr *)&a, sizeof a) < 0 || listen(s, 128) < 0) {
        perror("bind/listen");
        exit(1);
    }
    return s;
}

static int connect_local(int port) {
    int s = socket(AF_INET, SOCK_STREAM, 0);
    struct sockaddr_in a;
    memset(&a, 0, sizeof a);
    a.sin_family = AF_INET;
    a.sin_port = htons(port);
    a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    if (connect(s, (struct sockaddr *)&a, sizeof a) < 0) return -1;
    return s;
}

static volatile sig_atomic_t got_usr1;
static void on_usr1(int s) { (void)s; got_usr1 = 1; }

static int tests(void) {
    struct epoll_event ev[8];
    int ep = epoll_create1(EPOLL_CLOEXEC);
    check(ep >= 0, "epoll_create1 gives a file number");
    check(epoll_create(0) < 0 && errno == EINVAL, "epoll_create(0) is refused (EINVAL)");

    int p[2];
    pipe(p);
    check(add(ep, p[0], EPOLLIN, 111) == 0, "add the read end of a pipe");
    check(add(ep, p[0], EPOLLIN, 111) < 0 && errno == EEXIST, "adding it twice gives EEXIST");
    check(epoll_wait(ep, ev, 8, 0) == 0, "nothing ready yet (timeout 0)");
    long t0 = now_ms();
    int n = epoll_wait(ep, ev, 8, 200);
    long dt = now_ms() - t0;
    check(n == 0 && dt >= 150 && dt < 2000, "waiting 200 ms with nothing ready returns 0 after about 200 ms");

    write(p[1], "x", 1);
    n = epoll_wait(ep, ev, 8, 1000);
    check(n == 1 && ev[0].data.u64 == 111 && (ev[0].events & EPOLLIN), "after a write: one event, with our data value");
    n = epoll_wait(ep, ev, 8, 0);
    check(n == 1, "level-triggered: still ready until it is read");
    char c;
    read(p[0], &c, 1);
    check(epoll_wait(ep, ev, 8, 0) == 0, "after reading: not ready");

    /* 쓰기 끝: 언제나 쓸 수 있음 */
    check(add(ep, p[1], EPOLLOUT, 222) == 0, "add the write end for EPOLLOUT");
    n = epoll_wait(ep, ev, 8, 0);
    check(n == 1 && ev[0].data.u64 == 222 && (ev[0].events & EPOLLOUT), "the write end is ready for writing");
    struct epoll_event m = {.events = EPOLLIN, .data.u64 = 333};
    check(epoll_ctl(ep, EPOLL_CTL_MOD, p[1], &m) == 0, "EPOLL_CTL_MOD changes what we wait for");
    check(epoll_wait(ep, ev, 8, 0) == 0, "after MOD: the write end no longer reports");
    check(epoll_ctl(ep, EPOLL_CTL_DEL, p[1], NULL) == 0, "EPOLL_CTL_DEL removes it");
    check(epoll_ctl(ep, EPOLL_CTL_DEL, p[1], NULL) < 0 && errno == ENOENT, "removing it again gives ENOENT");

    /* 가장자리 트리거 */
    int q[2];
    pipe(q);
    add(ep, q[0], EPOLLIN | EPOLLET, 444);
    write(q[1], "ab", 2);
    n = epoll_wait(ep, ev, 8, 1000);
    check(n == 1 && ev[0].data.u64 == 444, "EPOLLET: reported once when data arrives");
    check(epoll_wait(ep, ev, 8, 0) == 0, "EPOLLET: not reported again while nothing new happens");
    read(q[0], &c, 1);
    read(q[0], &c, 1);
    write(q[1], "c", 1);
    check(epoll_wait(ep, ev, 8, 1000) == 1, "EPOLLET: reported again after new data");
    read(q[0], &c, 1);

    /* 한 번만 */
    int r[2];
    pipe(r);
    add(ep, r[0], EPOLLIN | EPOLLONESHOT, 555);
    write(r[1], "z", 1);
    check(epoll_wait(ep, ev, 8, 1000) == 1, "EPOLLONESHOT: first report");
    check(epoll_wait(ep, ev, 8, 0) == 0, "EPOLLONESHOT: quiet afterwards");
    struct epoll_event re = {.events = EPOLLIN | EPOLLONESHOT, .data.u64 = 556};
    epoll_ctl(ep, EPOLL_CTL_MOD, r[0], &re);
    n = epoll_wait(ep, ev, 8, 0);
    check(n == 1 && ev[0].data.u64 == 556, "EPOLLONESHOT: MOD turns it on again");

    /* 쓰는 쪽이 닫히면 HUP */
    close(r[1]);
    epoll_ctl(ep, EPOLL_CTL_MOD, r[0], &(struct epoll_event){.events = EPOLLIN, .data.u64 = 557});
    read(r[0], &c, 1);
    n = epoll_wait(ep, ev, 8, 1000);
    check(n == 1 && (ev[0].events & EPOLLHUP), "closing the other end reports EPOLLHUP");

    /* 닫힌 번호는 목록에서 빠짐 */
    close(r[0]);
    close(p[0]);
    check(epoll_wait(ep, ev, 8, 0) == 0, "closed files leave the list by themselves");

    /* 보통 파일은 못 넣음 */
    int f = open("/etc/hosts", O_RDONLY);
    check(f >= 0 && add(ep, f, EPOLLIN, 1) < 0 && errno == EPERM, "a regular file is refused (EPERM), like Linux");
    close(f);

    /* 다른 프로세스가 깨워 줌: 자식이 300 ms 뒤에 써요 */
    int s[2];
    pipe(s);
    add(ep, s[0], EPOLLIN, 777);
    pid_t pid = fork();
    if (pid == 0) {
        usleep(300 * 1000);
        write(s[1], "w", 1);
        _exit(0);
    }
    t0 = now_ms();
    n = epoll_wait(ep, ev, 8, 5000);
    dt = now_ms() - t0;
    check(n == 1 && ev[0].data.u64 == 777 && dt >= 200 && dt < 3000, "sleeps until another process writes (about 300 ms)");
    waitpid(pid, NULL, 0);
    read(s[0], &c, 1);

    /* 시그널이 오면 EINTR */
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_handler = on_usr1;
    sigaction(SIGUSR1, &sa, NULL);
    pid = fork();
    if (pid == 0) {
        usleep(200 * 1000);
        kill(getppid(), SIGUSR1);
        _exit(0);
    }
    n = epoll_wait(ep, ev, 8, 5000);
    check(n < 0 && errno == EINTR && got_usr1, "a signal interrupts the wait (EINTR)");
    waitpid(pid, NULL, 0);

    /* TCP: 듣는 소켓과 연결들을 한 epoll로 */
    int ls = listen_on(7001);
    int ep2 = epoll_create1(0);
    add(ep2, ls, EPOLLIN, 1000);
    int cl[3];
    for (int i = 0; i < 3; i++) cl[i] = connect_local(7001);
    check(cl[0] >= 0 && cl[1] >= 0 && cl[2] >= 0, "three loopback connections");
    int accepted = 0, conns[3];
    long deadline = now_ms() + 3000;
    while (accepted < 3 && now_ms() < deadline) {
        n = epoll_wait(ep2, ev, 8, 1000);
        if (n > 0 && ev[0].data.u64 == 1000) {
            int a = accept(ls, NULL, NULL);
            if (a >= 0) {
                conns[accepted] = a;
                add(ep2, a, EPOLLIN, 2000 + accepted);
                accepted++;
            }
        }
    }
    check(accepted == 3, "the listening socket reports each new connection");
    write(cl[1], "hello", 5);
    n = epoll_wait(ep2, ev, 8, 2000);
    check(n == 1 && ev[0].data.u64 == 2001, "data on one connection wakes us for exactly that one");
    char buf[16];
    check(read(conns[1], buf, sizeof buf) == 5, "and the data is there");
    close(cl[2]);
    deadline = now_ms() + 2000;
    int hup = 0;
    while (!hup && now_ms() < deadline) {
        n = epoll_wait(ep2, ev, 8, 500);
        for (int i = 0; i < n; i++)
            if (ev[i].data.u64 == 2002 && read(conns[2], buf, sizeof buf) == 0) hup = 1;
    }
    check(hup, "a closed connection reports readable, and read gives 0");
    for (int i = 0; i < 3; i++) close(conns[i]), close(cl[i]);
    close(ls);

    /* epoll 안의 epoll */
    int inner = epoll_create1(0), t[2];
    pipe(t);
    add(inner, t[0], EPOLLIN, 1);
    add(ep2, inner, EPOLLIN, 9999);
    check(epoll_wait(ep2, ev, 8, 0) == 0, "nested epoll: quiet when the inner one is quiet");
    write(t[1], "n", 1);
    n = epoll_wait(ep2, ev, 8, 1000);
    check(n == 1 && ev[0].data.u64 == 9999, "nested epoll: inner readiness shows on the outer one");

    if (failed) printf("cepoll: %d of %d checks FAILED\n", failed, checks);
    else printf("cepoll: all %d checks passed\n", checks);
    return failed != 0;
}

/* (17단계) 일꾼 하나: 자기 epoll 하나로 같은 듣는 소켓을 나눠 받아요(nginx의 worker처럼).
 * 듣는 소켓은 막히지 않게(O_NONBLOCK) 해서 다른 일꾼이 먼저 받아 가면 EAGAIN만 받고 넘어가요. */
static int serve_worker(int ls, int id, int life) {
    int ep = epoll_create1(0);
    add(ep, ls, EPOLLIN, (unsigned long)ls);
    /* (18단계) 첫 일꾼(부모)이 끝나면 파이프의 쓰는 끝이 닫혀서 여기로 HUP이 와요. 그러면 다른 일꾼도 끝나요.
     * 서비스 관리자가 web을 다시 띄울 때 옛 일꾼이 포트를 붙잡고 있지 않게요. */
    if (life >= 0) add(ep, life, EPOLLIN, (unsigned long)life);
    long served = 0;
    struct epoll_event ev[32];
    for (;;) {
        int n = epoll_wait(ep, ev, 32, -1);
        if (n < 0) {
            if (errno == EINTR) continue;
            perror("epoll_wait");
            return 1;
        }
        for (int i = 0; i < n; i++) {
            int fd = (int)ev[i].data.u64;
            if (fd == life) _exit(0);
            if (fd == ls) {
                /* 쌓인 연결을 한 번에 다 받아요 */
                for (;;) {
                    int a = accept(ls, NULL, NULL);
                    if (a < 0) break;
                    if (add(ep, a, EPOLLIN | EPOLLRDHUP, (unsigned long)a) < 0) close(a);
                }
                continue;
            }
            char req[2048];
            ssize_t got = read(fd, req, sizeof req);
            if (got <= 0) {
                close(fd);
                continue;
            }
            served++;
            char body[128];
            int bl = snprintf(body, sizeof body, "hello from Ferrox epoll server, request %ld (worker %d)\n", served, id);
            char resp[256];
            int rl = snprintf(resp, sizeof resp,
                              "HTTP/1.0 200 OK\r\nContent-Type: text/plain\r\nContent-Length: %d\r\nConnection: close\r\n\r\n%s",
                              bl, body);
            write(fd, resp, rl);
            close(fd);
        }
    }
}

/* epoll로 돌아가는 아주 작은 HTTP 서버. 일꾼 수를 안 주면 CPU 수만큼 띄워요. */
static int serve(int port, int workers) {
    signal(SIGPIPE, SIG_IGN);
    if (workers == 0) workers = 1;
    if (workers < 0) { /* -1: CPU 수만큼 */
        cpu_set_t set;
        workers = sched_getaffinity(0, sizeof set, &set) == 0 ? CPU_COUNT(&set) : 1;
    }
    if (workers > 16) workers = 16;
    int ls = listen_on(port);
    fcntl(ls, F_SETFL, fcntl(ls, F_GETFL) | O_NONBLOCK);
    if (workers == 1) printf("cepoll: serving HTTP on port %d with one epoll\n", port);
    else printf("cepoll: serving HTTP on port %d with %d workers, one epoll each\n", port, workers);
    fflush(stdout);
    int life[2] = {-1, -1};
    if (workers > 1 && pipe(life) < 0) life[0] = life[1] = -1;
    for (int w = 1; w < workers; w++) {
        pid_t pid = fork();
        if (pid == 0) {
            close(life[1]);
            _exit(serve_worker(ls, w, life[0]));
        }
    }
    if (life[0] >= 0) close(life[0]);
    return serve_worker(ls, 0, -1);
}

int main(int argc, char **argv) {
    setvbuf(stdout, NULL, _IONBF, 0);
    if (argc >= 3 && strcmp(argv[1], "serve") == 0) return serve(atoi(argv[2]), argc >= 4 ? atoi(argv[3]) : 0);
    return tests();
}
