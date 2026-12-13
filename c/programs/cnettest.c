/* cnettest: 리눅스 소켓 시스템 호출을 이 컴퓨터 안(127.0.0.1)에서 하나씩 확인해요. (12단계)
 *
 * 리눅스에서 그대로 컴파일해서 돌려도 똑같이 "all N checks passed"가 나와야 해요.
 *   musl-gcc -static -O2 -o cnettest cnettest.c && ./cnettest
 *
 * 확인하는 것: socket/bind/listen/accept/connect, getsockname/getpeername, 논블로킹 connect와 poll,
 * select, MSG_PEEK, FIONREAD, shutdown, fork한 자식과 큰 데이터 주고받기, ECONNREFUSED,
 * 닫힌 연결에 쓰면 SIGPIPE/EPIPE, MSG_NOSIGNAL, UDP sendto/recvfrom/connect, SO_RCVTIMEO,
 * 시그널에 끊기는 poll(EINTR), EADDRINUSE.
 */
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int checks, failed;

static void check(const char *what, int ok) {
    checks++;
    if (ok) {
        printf("  ok   %s\n", what);
    } else {
        failed++;
        printf("  FAIL %s (errno %d: %s)\n", what, errno, strerror(errno));
    }
    fflush(stdout);
}

static struct sockaddr_in addr_of(const char *ip, int port) {
    struct sockaddr_in a;
    memset(&a, 0, sizeof a);
    a.sin_family = AF_INET;
    a.sin_port = htons(port);
    inet_pton(AF_INET, ip, &a.sin_addr);
    return a;
}

/* 127.0.0.1의 빈 포트에서 listen하는 소켓을 만들고 포트를 알려 줘요. */
static int listener(int *port) {
    int s = socket(AF_INET, SOCK_STREAM, 0);
    int one = 1;
    setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
    struct sockaddr_in a = addr_of("127.0.0.1", 0);
    if (bind(s, (struct sockaddr *)&a, sizeof a) < 0 || listen(s, 4) < 0) {
        perror("listen");
        exit(1);
    }
    socklen_t len = sizeof a;
    getsockname(s, (struct sockaddr *)&a, &len);
    *port = ntohs(a.sin_port);
    return s;
}

static int read_all(int fd, char *buf, int want) {
    int got = 0;
    while (got < want) {
        int n = read(fd, buf + got, want - got);
        if (n <= 0)
            break;
        got += n;
    }
    return got;
}

static volatile int pipes_caught, alarms_caught;
static void on_pipe(int sig) { (void)sig; pipes_caught++; }
static void on_alarm(int sig) { (void)sig; alarms_caught++; }

static void test_basic_tcp(void) {
    printf("TCP: listen, nonblocking connect, accept, poll, select\n");
    int port;
    int ls = listener(&port);
    check("listen on 127.0.0.1 gets a port", port > 0);

    int type = 0;
    socklen_t tl = sizeof type;
    check("SO_TYPE is SOCK_STREAM", getsockopt(ls, SOL_SOCKET, SO_TYPE, &type, &tl) == 0 && type == SOCK_STREAM);
    int acc = 0;
    tl = sizeof acc;
    check("SO_ACCEPTCONN is 1", getsockopt(ls, SOL_SOCKET, SO_ACCEPTCONN, &acc, &tl) == 0 && acc == 1);

    /* 아무도 안 왔으면 논블로킹 accept는 EAGAIN */
    fcntl(ls, F_SETFL, fcntl(ls, F_GETFL) | O_NONBLOCK);
    errno = 0;
    check("nonblocking accept with nobody waiting: EAGAIN", accept(ls, NULL, NULL) < 0 && (errno == EAGAIN || errno == EWOULDBLOCK));
    fcntl(ls, F_SETFL, fcntl(ls, F_GETFL) & ~O_NONBLOCK);

    int c = socket(AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
    struct sockaddr_in to = addr_of("127.0.0.1", port);
    int r = connect(c, (struct sockaddr *)&to, sizeof to);
    check("nonblocking connect: 0 or EINPROGRESS", r == 0 || errno == EINPROGRESS);
    struct pollfd p = { .fd = c, .events = POLLOUT };
    check("poll says the connection is writable", poll(&p, 1, 3000) == 1 && (p.revents & POLLOUT));
    int err = -1;
    socklen_t el = sizeof err;
    check("SO_ERROR is 0 after connect", getsockopt(c, SOL_SOCKET, SO_ERROR, &err, &el) == 0 && err == 0);

    struct pollfd lp = { .fd = ls, .events = POLLIN };
    check("poll says the listener has a connection", poll(&lp, 1, 3000) == 1 && (lp.revents & POLLIN));
    struct sockaddr_in from;
    socklen_t fl = sizeof from;
    int s = accept(ls, (struct sockaddr *)&from, &fl);
    check("accept returns a new socket", s >= 0);
    char ip[32];
    inet_ntop(AF_INET, &from.sin_addr, ip, sizeof ip);
    check("accept tells who connected (127.0.0.1)", strcmp(ip, "127.0.0.1") == 0);

    struct sockaddr_in me, peer;
    socklen_t ml = sizeof me, pl = sizeof peer;
    getsockname(c, (struct sockaddr *)&me, &ml);
    getpeername(s, (struct sockaddr *)&peer, &pl);
    check("getsockname(client) == getpeername(server)", me.sin_port == peer.sin_port && me.sin_port != 0);
    pl = sizeof peer;
    getpeername(c, (struct sockaddr *)&peer, &pl);
    check("getpeername(client) is the server port", ntohs(peer.sin_port) == port);

    int one = 1;
    check("setsockopt TCP_NODELAY", setsockopt(c, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one) == 0);

    /* 서버 쪽은 아직 읽을 게 없어요: select가 시간 안에 0 */
    fd_set rs;
    FD_ZERO(&rs);
    FD_SET(s, &rs);
    struct timeval tv = { 0, 100000 };
    check("select with nothing to read times out (0)", select(s + 1, &rs, NULL, NULL, &tv) == 0);

    check("client sends 11 bytes", write(c, "hello world", 11) == 11);
    FD_ZERO(&rs);
    FD_SET(s, &rs);
    tv.tv_sec = 3;
    tv.tv_usec = 0;
    check("select says the server can read", select(s + 1, &rs, NULL, NULL, &tv) == 1 && FD_ISSET(s, &rs));
    int avail = 0;
    ioctl(s, FIONREAD, &avail);
    check("FIONREAD counts 11 bytes", avail == 11);
    char buf[64] = { 0 };
    check("MSG_PEEK looks without taking", recv(s, buf, 5, MSG_PEEK) == 5 && memcmp(buf, "hello", 5) == 0);
    memset(buf, 0, sizeof buf);
    check("recv gets all 11 bytes", recv(s, buf, sizeof buf, 0) == 11 && strcmp(buf, "hello world") == 0);
    errno = 0;
    check("MSG_DONTWAIT with nothing left: EAGAIN", recv(s, buf, sizeof buf, MSG_DONTWAIT) < 0 && errno == EAGAIN);

    check("server answers", send(s, "HELLO", 5, 0) == 5);
    p.events = POLLIN;
    check("client polls, then reads the answer", poll(&p, 1, 3000) == 1 && read(c, buf, sizeof buf) == 5 && memcmp(buf, "HELLO", 5) == 0);

    check("shutdown(SHUT_WR) on the client", shutdown(c, SHUT_WR) == 0);
    struct pollfd sp = { .fd = s, .events = POLLIN };
    check("server sees end of file after the client's shutdown", poll(&sp, 1, 3000) == 1 && read(s, buf, sizeof buf) == 0);
    check("server can still send after the client's shutdown", write(s, "bye", 3) == 3);
    fcntl(c, F_SETFL, fcntl(c, F_GETFL) & ~O_NONBLOCK);
    check("client still reads after its own shutdown", read_all(c, buf, 3) == 3 && memcmp(buf, "bye", 3) == 0);
    close(s);
    check("client reads end of file when the server closes", read(c, buf, sizeof buf) == 0);
    close(c);

    int dup_s = socket(AF_INET, SOCK_STREAM, 0);
    struct sockaddr_in same = addr_of("127.0.0.1", port);
    errno = 0;
    check("binding a port that is listening: EADDRINUSE", bind(dup_s, (struct sockaddr *)&same, sizeof same) < 0 && errno == EADDRINUSE);
    close(dup_s);
    close(ls);

    int r2 = socket(AF_INET, SOCK_STREAM, 0);
    errno = 0;
    check("connect to a closed port: ECONNREFUSED", connect(r2, (struct sockaddr *)&same, sizeof same) < 0 && errno == ECONNREFUSED);
    close(r2);
}

/* fork한 자식이 큰 데이터(200 KiB)를 보내고, 부모가 받아서 맞는지 봐요. 창 크기와 재전송을 지나가요. */
static void test_fork_bulk(void) {
    printf("TCP: 200 KiB from a forked child\n");
    enum { SIZE = 200 * 1024 };
    int port;
    int ls = listener(&port);
    pid_t pid = fork();
    if (pid == 0) {
        close(ls);
        int c = socket(AF_INET, SOCK_STREAM, 0);
        struct sockaddr_in to = addr_of("127.0.0.1", port);
        if (connect(c, (struct sockaddr *)&to, sizeof to) < 0)
            _exit(2);
        static char data[SIZE];
        for (int i = 0; i < SIZE; i++)
            data[i] = (char)(i * 7 + i / 1000);
        int sent = 0;
        while (sent < SIZE) {
            int n = write(c, data + sent, SIZE - sent);
            if (n <= 0)
                _exit(3);
            sent += n;
        }
        close(c);
        _exit(0);
    }
    int s = accept(ls, NULL, NULL);
    check("accept the child's connection", s >= 0);
    static char got[SIZE];
    int n = recv(s, got, SIZE, MSG_WAITALL);
    int ok = n == SIZE;
    for (int i = 0; ok && i < SIZE; i++)
        ok = got[i] == (char)(i * 7 + i / 1000);
    check("received all 204800 bytes in order (MSG_WAITALL)", ok);
    char extra;
    check("then end of file", read(s, &extra, 1) == 0);
    int status = 0;
    waitpid(pid, &status, 0);
    check("child finished with 0", WIFEXITED(status) && WEXITSTATUS(status) == 0);
    close(s);
    close(ls);
}

/* 상대가 닫은 연결에 계속 쓰면: 리눅스처럼 RST가 오고, 그다음 쓰기는 SIGPIPE + EPIPE */
static void test_sigpipe(void) {
    printf("TCP: writing to a closed connection\n");
    signal(SIGPIPE, on_pipe);
    for (int round = 0; round < 2; round++) {
        int nosignal = round == 1;
        int port;
        int ls = listener(&port);
        int c = socket(AF_INET, SOCK_STREAM, 0);
        struct sockaddr_in to = addr_of("127.0.0.1", port);
        connect(c, (struct sockaddr *)&to, sizeof to);
        int s = accept(ls, NULL, NULL);
        close(s);
        close(ls);
        usleep(100000);
        int before = pipes_caught;
        int result = 0;
        for (int i = 0; i < 50; i++) {
            result = send(c, "x", 1, nosignal ? MSG_NOSIGNAL : 0);
            if (result < 0)
                break;
            usleep(20000);
        }
        if (nosignal)
            check("with MSG_NOSIGNAL: EPIPE and no SIGPIPE", result < 0 && errno == EPIPE && pipes_caught == before);
        else
            check("SIGPIPE handler ran and write gave EPIPE", result < 0 && errno == EPIPE && pipes_caught > before);
        close(c);
    }
    signal(SIGPIPE, SIG_DFL);
}

static void test_udp(void) {
    printf("UDP: sendto, recvfrom, connect, timeouts\n");
    int a = socket(AF_INET, SOCK_DGRAM, 0);
    int b = socket(AF_INET, SOCK_DGRAM, 0);
    struct sockaddr_in any = addr_of("127.0.0.1", 0);
    check("bind UDP socket", bind(a, (struct sockaddr *)&any, sizeof any) == 0);
    struct sockaddr_in aa;
    socklen_t al = sizeof aa;
    getsockname(a, (struct sockaddr *)&aa, &al);
    check("getsockname gives the UDP port", ntohs(aa.sin_port) != 0);
    int type = 0;
    socklen_t tl = sizeof type;
    check("SO_TYPE is SOCK_DGRAM", getsockopt(b, SOL_SOCKET, SO_TYPE, &type, &tl) == 0 && type == SOCK_DGRAM);

    check("sendto without bind (picks a port)", sendto(b, "one", 3, 0, (struct sockaddr *)&aa, sizeof aa) == 3);
    char buf[64] = { 0 };
    struct sockaddr_in from;
    socklen_t fl = sizeof from;
    int n = recvfrom(a, buf, sizeof buf, 0, (struct sockaddr *)&from, &fl);
    struct sockaddr_in bb;
    socklen_t bl = sizeof bb;
    getsockname(b, (struct sockaddr *)&bb, &bl);
    check("recvfrom gets it and knows the sender", n == 3 && memcmp(buf, "one", 3) == 0 && from.sin_port == bb.sin_port);

    check("reply to the sender", sendto(a, "two!", 4, 0, (struct sockaddr *)&from, fl) == 4);
    struct pollfd p = { .fd = b, .events = POLLIN };
    check("poll sees the reply", poll(&p, 1, 3000) == 1);
    check("MSG_TRUNC tells the real size", recv(b, buf, 2, MSG_TRUNC) == 4);

    check("connect the UDP socket", connect(b, (struct sockaddr *)&aa, sizeof aa) == 0);
    check("send without an address after connect", send(b, "three", 5, 0) == 5);
    n = recv(a, buf, sizeof buf, 0);
    check("got it", n == 5 && memcmp(buf, "three", 5) == 0);

    struct timeval tv = { 0, 200000 };
    setsockopt(a, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof tv);
    struct timespec t0, t1;
    clock_gettime(CLOCK_MONOTONIC, &t0);
    errno = 0;
    n = recv(a, buf, sizeof buf, 0);
    clock_gettime(CLOCK_MONOTONIC, &t1);
    long ms = (t1.tv_sec - t0.tv_sec) * 1000 + (t1.tv_nsec - t0.tv_nsec) / 1000000;
    check("SO_RCVTIMEO 200 ms: EAGAIN after about 200 ms", n < 0 && errno == EAGAIN && ms >= 150 && ms < 2000);
    close(a);
    close(b);
}

static void test_poll_misc(void) {
    printf("poll: pipes, timeouts and signals\n");
    int fds[2];
    pipe(fds);
    struct pollfd p[2] = { { .fd = fds[0], .events = POLLIN }, { .fd = fds[1], .events = POLLOUT } };
    check("empty pipe: only the write end is ready", poll(p, 2, 0) == 1 && p[0].revents == 0 && (p[1].revents & POLLOUT));
    write(fds[1], "z", 1);
    check("after a write the read end is ready", poll(p, 1, 0) == 1 && (p[0].revents & POLLIN));
    char ch;
    read(fds[0], &ch, 1);
    struct timespec t0, t1;
    clock_gettime(CLOCK_MONOTONIC, &t0);
    int r = poll(p, 1, 150);
    clock_gettime(CLOCK_MONOTONIC, &t1);
    long ms = (t1.tv_sec - t0.tv_sec) * 1000 + (t1.tv_nsec - t0.tv_nsec) / 1000000;
    check("poll timeout 150 ms returns 0 after about 150 ms", r == 0 && ms >= 100 && ms < 2000);
    close(fds[1]);
    check("closed write end: POLLHUP", poll(p, 1, 0) == 1 && (p[0].revents & POLLHUP));
    close(fds[0]);

    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_handler = on_alarm;
    sigaction(SIGALRM, &sa, NULL);
    int ls_port;
    int ls = listener(&ls_port);
    struct pollfd lp = { .fd = ls, .events = POLLIN };
    alarm(1);
    errno = 0;
    r = poll(&lp, 1, 5000);
    check("SIGALRM interrupts poll: EINTR", r < 0 && errno == EINTR && alarms_caught == 1);
    close(ls);
}

int main(void) {
    printf("cnettest: Linux sockets on 127.0.0.1\n");
    test_basic_tcp();
    test_fork_bulk();
    test_sigpipe();
    test_udp();
    test_poll_misc();
    if (failed == 0)
        printf("cnettest: all %d checks passed\n", checks);
    else
        printf("cnettest: %d of %d checks FAILED\n", failed, checks);
    return failed != 0;
}
