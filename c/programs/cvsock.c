/* 53단계: AF_VSOCK 소켓 시험. VM 안에서 호스트(CID 2)와 네트워크 카드 없이 이야기하는 소켓이에요.
 *   cvsock cid                 이 VM의 CID(/dev/vsock)
 *   cvsock connect PORT        호스트의 에코 서버에 접속해 주고받기
 *   cvsock listen PORT [N]     N번(기본 1) 접속을 받아 에코
 *   cvsock reserved            막혀 있어야 하는 것들(예약 포트, 낮은 포트, 루프백 ...)의 errno를 모두 보기
 *   cvsock bulk PORT BYTES     BYTES만큼 보내면서 되돌아온 것을 받아 한 바이트씩 견주기
 *   cvsock nonblock PORT       논블로킹 connect, SO_ERROR, EAGAIN (PORT+1은 아무도 안 기다려야 해요)
 *   cvsock api PORT            PEEK, FIONREAD, sendmsg/recvmsg, 이름, 옵션, 시간 제한, 반만 닫기, SIGPIPE
 *   cvsock many PORT SEQ PAR   SEQ번 차례로, 그다음 PAR개를 한꺼번에
 *   cvsock hold PORT N [SECS]  연결을 N개까지 열어 보고 몇 개에서 어떤 errno가 났는지 찍기(SECS초 쥐고 있기)
 *   cvsock idle PORT SECS      접속을 받기만 하고 SECS초 동안 읽지 않다가, 그때까지 온 바이트 수를 찍기
 *   cvsock denied PORT         정책(sandbox) 안에서: connect, bind, listen이 모두 막히는지
 *   cvsock abuse PORT          엉터리 인자와 주소, 여러 스레드가 한 소켓을 동시에 쓰고 닫기(커널이 멈추면 안 돼요)
 * 끝에 "cvsock: NAME all N checks passed"를 찍어요. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#ifndef AF_VSOCK
#define AF_VSOCK 40
#endif
#define CID_ANY 0xffffffffu
#define PORT_ANY 0xffffffffu
#define CID_HOST 2
#define GET_LOCAL_CID 0x7b9

struct svm { /* struct sockaddr_vm */
    uint16_t family;
    uint16_t reserved1;
    uint32_t port;
    uint32_t cid;
    uint8_t flags;
    uint8_t zero[3];
};

static int checks, failed;
static void check(int ok, const char *what) {
    checks++;
    if (!ok) failed++;
    printf("  [%s] %s\n", ok ? "ok" : "FAIL", what);
    fflush(stdout);
}

/* r은 시스템 호출 결과, want는 바라는 errno(0이면 성공) */
static void expect(long r, int want, const char *what) {
    int e = r < 0 ? errno : 0;
    char line[160];
    snprintf(line, sizeof line, "%s -> %s%s%s", what, e ? strerror(e) : "ok", e == want ? "" : ", expected ", e == want ? "" : want ? strerror(want) : "ok");
    check(e == want, line);
}

static struct svm at(uint32_t cid, uint32_t port) {
    struct svm a;
    memset(&a, 0, sizeof a);
    a.family = AF_VSOCK;
    a.cid = cid;
    a.port = port;
    return a;
}

static int vsock(void) { return socket(AF_VSOCK, SOCK_STREAM | SOCK_CLOEXEC, 0); }
static int vbind(int s, uint32_t cid, uint32_t port) { struct svm a = at(cid, port); return bind(s, (void *)&a, sizeof a); }
static int vconnect(int s, uint32_t cid, uint32_t port) { struct svm a = at(cid, port); return connect(s, (void *)&a, sizeof a); }

static int dial(uint32_t port) {
    int s = vsock();
    if (s < 0) return -1;
    if (vconnect(s, CID_HOST, port) < 0) {
        int e = errno;
        close(s);
        errno = e;
        return -1;
    }
    return s;
}

static int write_all(int s, const void *p, size_t n) {
    const char *c = p;
    while (n) {
        ssize_t r = write(s, c, n);
        if (r <= 0) return -1;
        c += r;
        n -= r;
    }
    return 0;
}

static int read_all(int s, void *p, size_t n) {
    char *c = p;
    while (n) {
        ssize_t r = read(s, c, n);
        if (r <= 0) return -1;
        c += r;
        n -= r;
    }
    return 0;
}

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

static uint32_t local_cid(void) {
    uint32_t cid = 0;
    int f = open("/dev/vsock", O_RDONLY | O_CLOEXEC);
    if (f < 0) return 0;
    if (ioctl(f, GET_LOCAL_CID, &cid) < 0) cid = 0;
    close(f);
    return cid;
}

static void t_connect(uint32_t port) {
    int s = dial(port);
    check(s >= 0, "connect to the host");
    if (s < 0) { printf("  errno %d %s\n", errno, strerror(errno)); return; }
    char b[64] = {0};
    check(write_all(s, "hello over vsock", 16) == 0 && read_all(s, b, 16) == 0 && !memcmp(b, "hello over vsock", 16), "echo comes back");
    close(s);
}

static void t_listen(uint32_t port, int count) {
    int s = vsock();
    if (vbind(s, CID_ANY, port) < 0 || listen(s, 64) < 0) { expect(-1, 0, "bind and listen"); return; }
    printf("listening on %u\n", port);
    fflush(stdout);
    while (count-- > 0) {
        struct svm a;
        socklen_t n = sizeof a;
        int c = accept4(s, (void *)&a, &n, SOCK_CLOEXEC);
        if (c < 0) { expect(-1, 0, "accept"); return; }
        if (a.cid != CID_HOST || a.family != AF_VSOCK || n != 16) check(0, "peer address is the host");
        static char b[65536];
        ssize_t r;
        while ((r = read(c, b, sizeof b)) > 0) if (write_all(c, b, r) < 0) break;
        close(c);
    }
    check(1, "served every connection");
    close(s);
}

static void t_reserved(void) {
    uint32_t me = local_cid();
    int root = geteuid() == 0;
    char w[96];
    check(me > 2, "ioctl on /dev/vsock gives our CID");
    for (uint32_t p = 1000; p <= 1009; p++) {
        int s = vsock();
        snprintf(w, sizeof w, "bind any:%u", p);
        expect(vbind(s, CID_ANY, p), EACCES, w);
        snprintf(w, sizeof w, "bind own cid:%u", p);
        expect(vbind(s, me, p), EACCES, w);
        close(s);
    }
    int s = vsock();
    expect(vbind(s, 1, 1000), EACCES, "bind local cid:1000");
    expect(vbind(s, CID_HOST, 1001), EACCES, "bind host cid:1001");
    expect(vbind(s, CID_HOST, 5000), EADDRNOTAVAIL, "bind host cid:5000");
    expect(vbind(s, 1, 5000), EADDRNOTAVAIL, "bind local cid:5000");
    expect(listen(s, 5), EINVAL, "listen without bind");
    expect(vbind(s, CID_ANY, 999), root ? 0 : EACCES, "bind port 999");
    if (root) expect(vbind(s, CID_ANY, 1010), EINVAL, "bind again");
    close(s);
    s = vsock();
    expect(vbind(s, CID_ANY, 1023), root ? 0 : EACCES, "bind port 1023");
    close(s);
    s = vsock();
    expect(vbind(s, CID_ANY, 1010), root ? 0 : EACCES, "bind port 1010");
    close(s);
    s = vsock();
    expect(vbind(s, CID_ANY, 1024), 0, "bind port 1024");
    int s2 = vsock();
    expect(vbind(s2, CID_ANY, 1024), EADDRINUSE, "bind a used port");
    expect(listen(s, 4), 0, "listen on 1024");
    expect(vconnect(s, CID_HOST, 5000), EINVAL, "connect a listening socket");
    /* 루프백은 없어요: 내가 듣고 있는 포트에도, 커널 포트에도 안에서는 닿을 수 없어요. */
    expect(vconnect(s2, me, 1024), ENODEV, "connect own cid:1024");
    expect(vconnect(s2, me, 1000), ENODEV, "connect own cid:1000");
    expect(vconnect(s2, me, 1001), ENODEV, "connect own cid:1001");
    expect(vconnect(s2, 1, 1000), ENODEV, "connect local cid:1000");
    expect(vconnect(s2, 1, 1024), ENODEV, "connect local cid:1024");
    expect(vconnect(s2, 0, 1000), ENODEV, "connect cid 0:1000");
    expect(vconnect(s2, CID_ANY, 1000), ENODEV, "connect any:1000");
    expect(vconnect(s2, me + 1, 1000), ENODEV, "connect another VM:1000");
    close(s);
    close(s2);
    /* 자동 포트는 언제나 1024부터 */
    int low = 0;
    for (int i = 0; i < 2000; i++) {
        s = vsock();
        struct svm a;
        socklen_t n = sizeof a;
        if (vbind(s, CID_ANY, PORT_ANY) < 0 || getsockname(s, (void *)&a, &n) < 0 || a.port < 1024 || a.port == PORT_ANY) low++;
        close(s);
    }
    check(low == 0, "2000 automatic ports are all >= 1024");
    expect(socket(AF_VSOCK, SOCK_DGRAM, 0), ESOCKTNOSUPPORT, "SOCK_DGRAM");
    expect(socket(AF_VSOCK, SOCK_SEQPACKET, 0), ESOCKTNOSUPPORT, "SOCK_SEQPACKET");
    expect(socket(AF_VSOCK, SOCK_RAW, 0), ESOCKTNOSUPPORT, "SOCK_RAW");
    expect(socket(AF_VSOCK, SOCK_STREAM, 6), EPROTONOSUPPORT, "protocol 6");
}

static unsigned char pattern(uint64_t i) { return (unsigned char)(i * 131 + (i >> 9) * 7 + (i >> 17)); }

/* 보내기와 받기를 poll로 함께 해요. rx_only 조각마다 되돌아온 바이트를 견줘요. */
static int bulk(uint32_t port, uint64_t total, int quiet) {
    int s = dial(port);
    if (s < 0) return -1;
    fcntl(s, F_SETFL, O_NONBLOCK);
    static unsigned char out[65536], in[65536];
    uint64_t sent = 0, got = 0, bad = 0;
    size_t have = 0, off = 0;
    double t = now();
    while (got < total) {
        struct pollfd p = {s, POLLIN | (sent < total ? POLLOUT : 0), 0};
        if (poll(&p, 1, 20000) <= 0) { printf("  poll timed out: sent %llu got %llu\n", (unsigned long long)sent, (unsigned long long)got); close(s); return -1; }
        if (p.revents & POLLIN) {
            ssize_t r = read(s, in, sizeof in);
            if (r == 0 || (r < 0 && errno != EAGAIN)) { close(s); return -1; }
            for (ssize_t i = 0; i < r; i++) bad += in[i] != pattern(got + i);
            if (r > 0) got += r;
        }
        if (sent < total && (p.revents & POLLOUT)) {
            if (off == have) {
                have = total - sent < sizeof out ? total - sent : sizeof out;
                for (size_t i = 0; i < have; i++) out[i] = pattern(sent + i);
                off = 0;
            }
            ssize_t r = write(s, out + off, have - off);
            if (r < 0 && errno != EAGAIN) { close(s); return -1; }
            if (r > 0) { off += r; sent += r; }
        }
    }
    t = now() - t;
    if (!quiet) printf("  %llu bytes each way in %.2f s = %.1f MiB/s each way, %llu bad\n",
                       (unsigned long long)total, t, total / t / 1048576, (unsigned long long)bad);
    close(s);
    return bad ? -1 : 0;
}

static void t_nonblock(uint32_t port) {
    int s = socket(AF_VSOCK, SOCK_STREAM | SOCK_NONBLOCK, 0), e = -1;
    socklen_t n = sizeof e;
    char b[16];
    expect(vconnect(s, CID_HOST, port), EINPROGRESS, "nonblocking connect");
    struct pollfd p = {s, POLLIN | POLLOUT, 0};
    check(poll(&p, 1, 3000) == 1 && p.revents == POLLOUT, "poll says writable when connected");
    check(getsockopt(s, SOL_SOCKET, SO_ERROR, &e, &n) == 0 && e == 0, "SO_ERROR is 0");
    expect(vconnect(s, CID_HOST, port), EISCONN, "connect again");
    expect(read(s, b, sizeof b), EAGAIN, "read with nothing there");
    expect(recv(s, b, sizeof b, MSG_WAITALL), EAGAIN, "recv MSG_WAITALL with nothing there");
    /* epoll과 select도 같은 답을 줘요. */
    int ep = epoll_create1(0);
    struct epoll_event ev = {EPOLLIN | EPOLLRDHUP, {.fd = s}}, got;
    epoll_ctl(ep, EPOLL_CTL_ADD, s, &ev);
    check(epoll_wait(ep, &got, 1, 0) == 0, "epoll: nothing to read yet");
    check(write(s, "ping", 4) == 4, "write 4 bytes");
    check(epoll_wait(ep, &got, 1, 3000) == 1 && (got.events & EPOLLIN), "epoll: readable");
    fd_set r;
    FD_ZERO(&r);
    FD_SET(s, &r);
    struct timeval tv = {3, 0};
    check(select(s + 1, &r, NULL, NULL, &tv) == 1 && FD_ISSET(s, &r), "select: readable");
    check(read(s, b, sizeof b) == 4 && !memcmp(b, "ping", 4), "read the echo");
    close(ep);
    close(s);
    s = socket(AF_VSOCK, SOCK_STREAM | SOCK_NONBLOCK, 0);
    expect(vconnect(s, CID_HOST, port + 1), EINPROGRESS, "nonblocking connect to a closed port");
    p.fd = s;
    p.revents = 0;
    check(poll(&p, 1, 3000) == 1 && (p.revents & POLLERR), "poll says POLLERR");
    check(getsockopt(s, SOL_SOCKET, SO_ERROR, &e, &n) == 0 && e == ECONNRESET, "SO_ERROR is ECONNRESET");
    check(getsockopt(s, SOL_SOCKET, SO_ERROR, &e, &n) == 0 && e == 0, "SO_ERROR is cleared");
    fcntl(s, F_SETFL, 0);
    expect(vconnect(s, CID_HOST, port + 1), ECONNRESET, "blocking connect to a closed port");
    expect(vconnect(s, CID_HOST, port), 0, "the same socket can connect elsewhere");
    close(s);
}

static void on_pipe(int sig) { (void)sig; }
static void on_alarm(int sig) { (void)sig; }

static void t_api(uint32_t port) {
    int s = dial(port), v = 0;
    socklen_t n = sizeof v;
    char b[64];
    struct svm a;
    check(s >= 0, "connect");
    if (s < 0) return;
    n = sizeof a;
    check(getpeername(s, (void *)&a, &n) == 0 && n == 16 && a.family == AF_VSOCK && a.cid == CID_HOST && a.port == port, "getpeername");
    n = sizeof a;
    check(getsockname(s, (void *)&a, &n) == 0 && a.cid == local_cid() && a.port >= 1024, "getsockname");
    n = sizeof v;
    check(getsockopt(s, SOL_SOCKET, SO_TYPE, &v, &n) == 0 && v == SOCK_STREAM, "SO_TYPE");
    check(getsockopt(s, SOL_SOCKET, SO_DOMAIN, &v, &n) == 0 && v == AF_VSOCK, "SO_DOMAIN");
    /* 여러 조각으로 보내고 받기 */
    struct iovec io[3] = {{"abc", 3}, {"", 0}, {"defgh", 5}};
    struct msghdr m = {.msg_iov = io, .msg_iovlen = 3};
    check(sendmsg(s, &m, MSG_NOSIGNAL) == 8, "sendmsg of three pieces");
    check(recv(s, b, 8, MSG_PEEK | MSG_WAITALL) > 0, "MSG_PEEK");
    char x[3], y[5];
    struct iovec in[2] = {{x, 3}, {y, 5}};
    struct svm from;
    struct msghdr r = {.msg_name = &from, .msg_namelen = sizeof from, .msg_iov = in, .msg_iovlen = 2};
    check(recvmsg(s, &r, MSG_WAITALL) == 8 && !memcmp(x, "abc", 3) && !memcmp(y, "defgh", 5) && r.msg_namelen == 0, "recvmsg gives the same bytes again");
    check(writev(s, io, 3) == 8 && readv(s, in, 2) > 0, "writev and readv");
    while (recv(s, b, sizeof b, MSG_DONTWAIT) > 0) {}
    write_all(s, "0123456789", 10);
    struct pollfd p = {s, POLLIN, 0};
    int avail = 0;
    for (int i = 0; i < 100 && avail < 10; i++) { poll(&p, 1, 100); ioctl(s, FIONREAD, &avail); }
    check(avail == 10, "FIONREAD says 10");
    check(recv(s, b, 4, 0) == 4 && ioctl(s, FIONREAD, &avail) == 0 && avail == 6, "FIONREAD says 6 after reading 4");
    check(recv(s, b, 6, MSG_WAITALL) == 6 && !memcmp(b, "456789", 6), "the rest");
    expect(sendto(s, "x", 1, 0, (void *)&a, sizeof a), EISCONN, "sendto with an address");
    expect(recv(s, b, 1, MSG_DONTWAIT), EAGAIN, "MSG_DONTWAIT");
    struct timeval tv = {0, 300000}, back;
    setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof tv);
    double t = now();
    expect(recv(s, b, 1, 0), EAGAIN, "recv with SO_RCVTIMEO 0.3 s");
    t = now() - t;
    check(t > 0.25 && t < 2, "it waited about that long");
    n = sizeof back;
    check(getsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &back, &n) == 0 && back.tv_usec == 300000, "SO_RCVTIMEO reads back");
    struct sigaction sa = {.sa_handler = on_alarm};
    sigaction(SIGALRM, &sa, NULL);
    tv = (struct timeval){0, 0};
    setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof tv);
    setitimer(ITIMER_REAL, &(struct itimerval){{0, 0}, {0, 200000}}, NULL);
    expect(recv(s, b, 1, 0), EINTR, "recv interrupted by a signal");
    tv = (struct timeval){-1, 1};
    expect(setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof tv), 0, "SO_RCVTIMEO -1 s means forever");
    tv = (struct timeval){0x7fffffffffffffff, 999999};
    expect(setsockopt(s, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof tv), 0, "SO_SNDTIMEO huge");
    /* 반만 닫기: 보낸 것이 다 되돌아온 뒤 파일 끝 */
    check(write_all(s, "last words", 10) == 0 && shutdown(s, SHUT_WR) == 0, "shutdown(SHUT_WR)");
    check(read_all(s, b, 10) == 0 && !memcmp(b, "last words", 10), "still reads after SHUT_WR");
    check(read(s, b, 1) == 0, "then end of file");
    signal(SIGPIPE, SIG_IGN);
    expect(write(s, "x", 1), EPIPE, "write after SHUT_WR");
    signal(SIGPIPE, on_pipe);
    expect(send(s, "x", 1, MSG_NOSIGNAL), EPIPE, "send with MSG_NOSIGNAL");
    p.events = POLLIN | POLLOUT | POLLRDHUP;
    check(poll(&p, 1, 0) == 1 && (p.revents & POLLHUP) && (p.revents & POLLIN), "poll says POLLHUP when both ends are shut");
    close(s);
    /* 막아 두지 않은 SIGPIPE는 프로세스를 끝내요. */
    pid_t c = fork();
    if (c == 0) {
        signal(SIGPIPE, SIG_DFL);
        int k = dial(port);
        shutdown(k, SHUT_WR);
        if (write(k, "x", 1) < 0) _exit(1);
        _exit(2);
    }
    int st = 0;
    waitpid(c, &st, 0);
    check(WIFSIGNALED(st) && WTERMSIG(st) == SIGPIPE, "SIGPIPE ends a process that does not handle it");
    /* 읽기만 닫기 */
    s = dial(port);
    write_all(s, "ignored", 7);
    check(shutdown(s, SHUT_RD) == 0 && read(s, b, 1) == 0, "read after SHUT_RD is end of file");
    close(s);
    /* 이어지지 않은 소켓 */
    s = vsock();
    expect(read(s, b, 1), ENOTCONN, "read before connect");
    expect(send(s, "x", 1, MSG_NOSIGNAL), ENOTCONN, "send before connect");
    expect(shutdown(s, SHUT_RDWR), ENOTCONN, "shutdown before connect");
    expect(accept(s, NULL, NULL), EINVAL, "accept without listen");
    n = sizeof a;
    expect(getpeername(s, (void *)&a, &n), ENOTCONN, "getpeername before connect");
    close(s);
}

static void t_many(uint32_t port, int seq, int par) {
    int bad = 0;
    double t = now();
    for (int i = 0; i < seq; i++) {
        char b[8];
        int s = dial(port);
        if (s < 0 || write_all(s, "abcdefg", 8) || read_all(s, b, 8) || memcmp(b, "abcdefg", 8)) bad++;
        if (s >= 0) close(s);
    }
    printf("  %d connections one after another in %.2f s, %d failed\n", seq, now() - t, bad);
    check(bad == 0, "sequential connections");
    t = now();
    pid_t *kids = calloc(par, sizeof *kids);
    for (int i = 0; i < par; i++) {
        kids[i] = fork();
        if (kids[i] == 0) _exit(bulk(port, 100000 + i * 1000, 1) != 0);
        if (kids[i] < 0) bad++;
    }
    for (int i = 0; i < par; i++) {
        int st = 1;
        if (kids[i] > 0) waitpid(kids[i], &st, 0);
        if (st) bad++;
    }
    printf("  %d connections at once (100 kB each way) in %.2f s, %d failed\n", par, now() - t, bad);
    check(bad == 0, "parallel connections");
}

/* 연결을 할 수 있는 만큼 열어 봐요(프로세스마다 파일 번호 한도가 있어 여러 프로세스로 나눠요). */
static void t_hold(uint32_t port, int want, int secs) {
    int per = 40, total = 0, last = 0, up[2], go[2];
    if (pipe(up) || pipe(go)) return;
    int kids = (want + per - 1) / per;
    for (int k = 0; k < kids; k++) {
        if (fork() == 0) {
            close(go[1]);
            int res[2] = {0, 0};
            for (int i = 0; i < per && k * per + i < want; i++) {
                if (dial(port) < 0) { res[1] = errno; break; }
                res[0]++;
            }
            write_all(up[1], res, sizeof res);
            char c;
            read(go[0], &c, 1);
            _exit(0);
        }
        int res[2] = {0, 0};
        read_all(up[0], res, sizeof res);
        total += res[0];
        if (res[1]) last = res[1];
    }
    printf("  held %d connections, last error: %s\n", total, last ? strerror(last) : "none");
    fflush(stdout);
    sleep(secs);
    close(go[1]);
    while (wait(NULL) > 0) {}
    check(total == want || last == ENOMEM, "limit is an error, not a crash");
}

static void t_idle(uint32_t port, int secs) {
    int s = vsock();
    if (vbind(s, CID_ANY, port) < 0 || listen(s, 8) < 0) { expect(-1, 0, "bind and listen"); return; }
    printf("listening on %u\n", port);
    fflush(stdout);
    int c = accept(s, NULL, NULL);
    printf("accepted\n");
    fflush(stdout);
    sleep(secs);
    static char b[65536];
    long n = 0;
    ssize_t r;
    while ((r = recv(c, b, sizeof b, MSG_DONTWAIT)) > 0) n += r;
    printf("  got %ld bytes, then %s\n", n, r == 0 ? "end of file" : strerror(errno));
    check(1, "idle");
    close(c);
    close(s);
}

static void t_denied(uint32_t port) {
    int s = vsock();
    expect(vconnect(s, CID_HOST, port), EACCES, "connect to the host");
    expect(vbind(s, CID_ANY, 7000), EACCES, "bind port 7000");
    expect(vbind(s, CID_ANY, 1000), EACCES, "bind port 1000");
    expect(vbind(s, CID_ANY, PORT_ANY), 0, "bind any port");
    expect(listen(s, 1), EACCES, "listen");
    close(s);
}

struct race { uint32_t port; int fd; volatile int stop; void *map; };

static void *race_read(void *p) {
    struct race *r = p;
    while (!r->stop) {
        if (recv(r->fd, r->map, 65536, 0) <= 0 && errno == EBADF) usleep(100);
        ioctl(r->fd, FIONREAD, r->map);
    }
    return 0;
}
static void *race_write(void *p) {
    struct race *r = p;
    static char junk[65536];
    while (!r->stop) send(r->fd, junk, sizeof junk, MSG_NOSIGNAL | MSG_DONTWAIT);
    return 0;
}
static void *race_map(void *p) {
    struct race *r = p;
    while (!r->stop) {
        munmap(r->map, 65536);
        mmap(r->map, 65536, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
        sched_yield();
    }
    return 0;
}

static void *late_read(void *p) {
    struct race *r = p;
    r->stop = recv(r->fd, r->map, 4096, 0) < 0 ? errno : 0;
    return 0;
}

/* 읽으려고 자는 동안 다른 스레드가 그 버퍼를 떼어 내면: EFAULT여야 하고, 데이터는 남아 있어야 해요. */
static void t_unmapped(uint32_t port) {
    struct race r = {.fd = dial(port), .stop = -1};
    r.map = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    memset(r.map, 1, 4096);
    pthread_t th;
    pthread_create(&th, 0, late_read, &r);
    usleep(200000);
    munmap(r.map, 4096);
    char b[8] = {0};
    write_all(r.fd, "boom", 4);
    pthread_join(th, 0);
    check(r.stop == EFAULT, "recv into a buffer unmapped while it slept: EFAULT");
    check(read_all(r.fd, b, 4) == 0 && !memcmp(b, "boom", 4), "and the data is still there");
    close(r.fd);
}

static void t_abuse(uint32_t port) {
    struct svm a = at(CID_HOST, port);
    static char big[65536];
    void *bad[] = {NULL, (void *)8, (void *)0x7fffffffffffUL, (void *)0xffffffff80000000UL, (void *)0x400000000000UL, (void *)-1L, (void *)-16L, (void *)-4096L};
    int nbad = sizeof bad / sizeof *bad, i, k;
    signal(SIGPIPE, SIG_IGN);
    long lens[] = {0, 1, 2, 8, 15, 16, 17, 128, 129, 4096, 0x7fffffff, 0x80000000L, 0xffffffffL, -1L, 1L << 62};
    int nl = sizeof lens / sizeof *lens;
    int s = vsock(), l = vsock(), c = dial(port);
    vbind(l, CID_ANY, 6000);
    listen(l, 1);
    fcntl(l, F_SETFL, O_NONBLOCK);
    fcntl(c, F_SETFL, O_NONBLOCK);
    int fds[] = {s, l, c};
    for (k = 0; k < 3; k++) {
        for (i = 0; i < nbad; i++) {
            for (int j = 0; j < nl; j++) {
                syscall(SYS_bind, fds[k], bad[i], lens[j]);
                syscall(SYS_connect, fds[k], bad[i], lens[j]);
                syscall(SYS_sendto, fds[k], bad[i], lens[j], MSG_NOSIGNAL, 0, 0);
                syscall(SYS_sendto, fds[k], big, 1, MSG_NOSIGNAL, bad[i], lens[j]);
                syscall(SYS_recvfrom, fds[k], bad[i], lens[j], 0, 0, 0);
                syscall(SYS_recvfrom, fds[k], big, 1, 0, bad[i], bad[j % nbad]);
                syscall(SYS_accept4, fds[k], bad[i], bad[j % nbad], lens[j]);
                syscall(SYS_getsockname, fds[k], bad[i], bad[j % nbad]);
                syscall(SYS_getpeername, fds[k], bad[i], bad[j % nbad]);
                syscall(SYS_read, fds[k], bad[i], lens[j]);
                syscall(SYS_write, fds[k], bad[i], lens[j]);
                syscall(SYS_readv, fds[k], bad[i], lens[j]);
                syscall(SYS_writev, fds[k], bad[i], lens[j]);
                syscall(SYS_sendmsg, fds[k], bad[i], lens[j]);
                syscall(SYS_recvmsg, fds[k], bad[i], lens[j]);
                syscall(SYS_ioctl, fds[k], FIONREAD, bad[i]);
                syscall(SYS_shutdown, s, lens[j]);
                for (int lv = 0; lv <= 40; lv += 1) {
                    if (lv > 1 && lv < 40) continue;
                    for (int nm = 0; nm < 45; nm++) {
                        syscall(SYS_setsockopt, fds[k], lv, nm, bad[i], lens[j]);
                        syscall(SYS_getsockopt, fds[k], lv, nm, bad[i], bad[j % nbad]);
                    }
                }
            }
        }
        long wild[6][2] = {{-1, -1}, {-1, 1}, {0x7fffffffffffffffL, 999999}, {0, -1}, {1L << 62, 1}, {0, 1000000}};
        for (i = 0; i < 6; i++) {
            for (int nm = 0; nm < 45; nm++) {
                syscall(SYS_setsockopt, fds[k], 1, nm, wild[i], 16);
                syscall(SYS_setsockopt, fds[k], 40, nm, wild[i], 16);
            }
        }
        /* 길이를 다 더하면 64비트를 넘는 조각들 */
        struct iovec io[4] = {{big, -1UL}, {big, -1UL}, {big, 1UL << 63}, {big, 1UL << 63}};
        struct msghdr m = {.msg_iov = io, .msg_iovlen = 4};
        syscall(SYS_recvmsg, fds[k], &m, MSG_DONTWAIT);
        syscall(SYS_sendmsg, fds[k], &m, MSG_DONTWAIT | MSG_NOSIGNAL);
        ((uint64_t *)&m)[3] = -1UL; /* 커널이 보는 64비트 msg_iovlen */
        syscall(SYS_recvmsg, fds[k], &m, MSG_DONTWAIT);
        syscall(SYS_readv, fds[k], io, 4);
        for (i = 0; i < 32; i++) {
            syscall(SYS_recvfrom, fds[k], big, 100, 1L << i | MSG_DONTWAIT, 0, 0);
            syscall(SYS_sendto, fds[k], big, 100, 1L << i | MSG_DONTWAIT | MSG_NOSIGNAL, 0, 0);
        }
    }
    check(1, "malformed arguments on fresh, listening and connected sockets");
    struct svm w = a;
    w.reserved1 = 1;
    int t = vsock();
    expect(connect(t, (void *)&w, sizeof w), EINVAL, "reserved field set");
    w = a;
    w.flags = 0xfe;
    expect(connect(t, (void *)&w, sizeof w), EINVAL, "unknown flags");
    w = a;
    w.family = AF_INET;
    expect(connect(t, (void *)&w, sizeof w), EAFNOSUPPORT, "wrong family");
    expect(connect(t, (void *)&a, 15), EINVAL, "short address");
    close(t);
    close(s);
    close(l);
    close(c);
    t_unmapped(port);
    /* 여러 스레드가 한 번호를 두고 읽고, 쓰고, 버퍼를 떼어 내고, 닫고 다시 열어요. */
    struct race r = {.port = port, .stop = 0};
    r.map = mmap(NULL, 65536, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    r.fd = dial(port);
    pthread_t th[4];
    pthread_create(&th[0], 0, race_read, &r);
    pthread_create(&th[1], 0, race_read, &r);
    pthread_create(&th[2], 0, race_write, &r);
    pthread_create(&th[3], 0, race_map, &r);
    double end = now() + 6;
    int rounds = 0;
    while (now() < end) {
        int n = dial(port);
        if (n < 0) { usleep(1000); continue; }
        shutdown(r.fd, rounds % 3);
        if (rounds % 2) close(r.fd);
        dup2(n, r.fd);
        close(n);
        rounds++;
        usleep(2000);
    }
    r.stop = 1;
    shutdown(r.fd, SHUT_RDWR);
    close(r.fd);
    for (i = 0; i < 4; i++) pthread_join(th[i], 0);
    printf("  %d rounds of close and reopen under other threads\n", rounds);
    check(rounds > 5, "threads racing on one socket");
}

int main(int argc, char **argv) {
    const char *cmd = argc > 1 ? argv[1] : "";
    uint32_t port = argc > 2 ? strtoul(argv[2], 0, 0) : 0;
    if (!strcmp(cmd, "cid")) { printf("%u\n", local_cid()); return 0; }
    if (!strcmp(cmd, "connect")) t_connect(port);
    else if (!strcmp(cmd, "listen")) t_listen(port, argc > 3 ? atoi(argv[3]) : 1);
    else if (!strcmp(cmd, "reserved")) t_reserved();
    else if (!strcmp(cmd, "bulk")) check(bulk(port, argc > 3 ? strtoull(argv[3], 0, 0) : 1 << 20, 0) == 0, "every byte came back");
    else if (!strcmp(cmd, "nonblock")) t_nonblock(port);
    else if (!strcmp(cmd, "api")) t_api(port);
    else if (!strcmp(cmd, "many")) t_many(port, argc > 3 ? atoi(argv[3]) : 100, argc > 4 ? atoi(argv[4]) : 32);
    else if (!strcmp(cmd, "hold")) t_hold(port, argc > 3 ? atoi(argv[3]) : 600, argc > 4 ? atoi(argv[4]) : 0);
    else if (!strcmp(cmd, "idle")) t_idle(port, argc > 3 ? atoi(argv[3]) : 3);
    else if (!strcmp(cmd, "denied")) t_denied(port);
    else if (!strcmp(cmd, "abuse")) t_abuse(port);
    else { fprintf(stderr, "usage: cvsock cid|connect|listen|reserved|bulk|nonblock|api|many|hold|idle|denied|abuse PORT ...\n"); return 2; }
    if (failed) printf("cvsock: %s %d of %d checks FAILED\n", cmd, failed, checks);
    else printf("cvsock: %s all %d checks passed\n", cmd, checks);
    return failed != 0;
}
