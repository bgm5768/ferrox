/* 20단계: AF_UNIX 소켓 시험. 같은 컴퓨터 안의 프로그램끼리 쓰는 소켓이에요.
 * socketpair, 경로 이름(bind/listen/connect/accept), 추상 이름, 데이터그램, 시퀀스 패킷,
 * 파일 번호 건네기(SCM_RIGHTS), 상대 신원(SO_PEERCRED), poll, 끊김(EOF/EPIPE)을 봐요.
 *   cunix     모든 검사를 하고 "cunix: all N checks passed"를 찍어요.
 * 리눅스(내 컴퓨터)에서 돌려도 똑같이 나와요. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

static int checks, failed;
static void check(int ok, const char *what) {
    checks++;
    if (!ok) failed++;
    printf("  [%s] %s\n", ok ? "ok" : "FAIL", what);
    fflush(stdout);
}

static socklen_t path_addr(struct sockaddr_un *a, const char *path) {
    memset(a, 0, sizeof *a);
    a->sun_family = AF_UNIX;
    strcpy(a->sun_path, path);
    return offsetof(struct sockaddr_un, sun_path) + strlen(path) + 1;
}

static socklen_t abstract_addr(struct sockaddr_un *a, const char *name) {
    memset(a, 0, sizeof *a);
    a->sun_family = AF_UNIX;
    a->sun_path[0] = 0;
    memcpy(a->sun_path + 1, name, strlen(name));
    return offsetof(struct sockaddr_un, sun_path) + 1 + strlen(name);
}

static int send_fd(int sock, int fd, const char *text) {
    char ctl[CMSG_SPACE(sizeof(int))];
    memset(ctl, 0, sizeof ctl);
    struct iovec iov = {(void *)text, strlen(text)};
    struct msghdr m = {0};
    m.msg_iov = &iov;
    m.msg_iovlen = 1;
    m.msg_control = ctl;
    m.msg_controllen = sizeof ctl;
    struct cmsghdr *c = CMSG_FIRSTHDR(&m);
    c->cmsg_level = SOL_SOCKET;
    c->cmsg_type = SCM_RIGHTS;
    c->cmsg_len = CMSG_LEN(sizeof(int));
    memcpy(CMSG_DATA(c), &fd, sizeof fd);
    return sendmsg(sock, &m, 0);
}

static int recv_fd(int sock, char *buf, size_t len, int *n) {
    char ctl[CMSG_SPACE(sizeof(int) * 4)];
    struct iovec iov = {buf, len};
    struct msghdr m = {0};
    m.msg_iov = &iov;
    m.msg_iovlen = 1;
    m.msg_control = ctl;
    m.msg_controllen = sizeof ctl;
    *n = recvmsg(sock, &m, 0);
    for (struct cmsghdr *c = CMSG_FIRSTHDR(&m); c; c = CMSG_NXTHDR(&m, c)) {
        if (c->cmsg_level == SOL_SOCKET && c->cmsg_type == SCM_RIGHTS) {
            int fd;
            memcpy(&fd, CMSG_DATA(c), sizeof fd);
            return fd;
        }
    }
    return -1;
}

static void test_pair(void) {
    int sv[2];
    check(socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0, "socketpair(AF_UNIX, SOCK_STREAM) makes two connected sockets");
    check(write(sv[0], "hello", 5) == 5, "write on one end");
    char buf[64] = {0};
    check(read(sv[1], buf, sizeof buf) == 5 && memcmp(buf, "hello", 5) == 0, "read the same bytes on the other end");
    check(write(sv[1], "back", 4) == 4 && read(sv[0], buf, sizeof buf) == 4 && memcmp(buf, "back", 4) == 0,
          "both directions work");
    struct pollfd p = {sv[1], POLLIN | POLLOUT, 0};
    check(poll(&p, 1, 0) == 1 && (p.revents & POLLOUT) && !(p.revents & POLLIN), "poll: writable, nothing to read");
    write(sv[0], "x", 1);
    p.revents = 0;
    check(poll(&p, 1, 0) == 1 && (p.revents & POLLIN), "poll: readable after a write");
    read(sv[1], buf, 1);
    struct ucred cr;
    socklen_t cl = sizeof cr;
    check(getsockopt(sv[0], SOL_SOCKET, SO_PEERCRED, &cr, &cl) == 0 && cr.pid == getpid() && cr.uid == geteuid(),
          "SO_PEERCRED gives my own pid and uid");
    int type = 0;
    socklen_t tl = sizeof type;
    check(getsockopt(sv[0], SOL_SOCKET, SO_TYPE, &type, &tl) == 0 && type == SOCK_STREAM, "SO_TYPE is SOCK_STREAM");
    shutdown(sv[0], SHUT_WR);
    check(read(sv[1], buf, sizeof buf) == 0, "shutdown(SHUT_WR): the other end reads end of file");
    close(sv[0]);
    signal(SIGPIPE, SIG_IGN);
    check(write(sv[1], "z", 1) < 0 && errno == EPIPE, "writing after the other end closed gives EPIPE");
    close(sv[1]);

    // 큰 데이터: 버퍼보다 많이 보내도 받는 쪽이 읽는 대로 이어서 가요.
    socketpair(AF_UNIX, SOCK_STREAM, 0, sv);
    pid_t pid = fork();
    if (pid == 0) {
        close(sv[0]);
        static char big[65536];
        for (int i = 0; i < (int)sizeof big; i++) big[i] = (char)(i * 7);
        for (int k = 0; k < 16; k++) {
            size_t done = 0;
            while (done < sizeof big) {
                ssize_t w = write(sv[1], big + done, sizeof big - done);
                if (w <= 0) _exit(1);
                done += w;
            }
        }
        _exit(0);
    }
    close(sv[1]);
    long total = 0, bad = 0;
    char chunk[4096];
    ssize_t r;
    while ((r = read(sv[0], chunk, sizeof chunk)) > 0) {
        for (ssize_t i = 0; i < r; i++)
            if (chunk[i] != (char)(((total + i) % 65536) * 7)) bad++;
        total += r;
    }
    int st;
    waitpid(pid, &st, 0);
    check(total == 16 * 65536 && bad == 0 && WIFEXITED(st) && WEXITSTATUS(st) == 0,
          "1 MiB through a socketpair between two processes, in order");
    close(sv[0]);
}

static void test_path(void) {
    const char *path = "/tmp/cunix.sock";
    unlink(path);
    struct sockaddr_un a;
    socklen_t al = path_addr(&a, path);
    int srv = socket(AF_UNIX, SOCK_STREAM, 0);
    check(bind(srv, (struct sockaddr *)&a, al) == 0, "bind to a path");
    struct stat sb;
    check(stat(path, &sb) == 0 && S_ISSOCK(sb.st_mode), "bind made a socket file (S_IFSOCK)");
    int again = socket(AF_UNIX, SOCK_STREAM, 0);
    check(bind(again, (struct sockaddr *)&a, al) < 0 && errno == EADDRINUSE, "a second bind to the same path: EADDRINUSE");
    close(again);
    check(open(path, O_RDONLY) < 0 && errno == ENXIO, "open() on a socket file: ENXIO");
    check(listen(srv, 4) == 0, "listen");

    pid_t pid = fork();
    if (pid == 0) {
        int c = socket(AF_UNIX, SOCK_STREAM, 0);
        if (connect(c, (struct sockaddr *)&a, al) < 0) _exit(2);
        char buf[32];
        int n = read(c, buf, sizeof buf);
        if (n != 4 || memcmp(buf, "ping", 4)) _exit(3);
        write(c, "pong", 4);
        // 받은 파일 번호로 읽어 봐요.
        char text[16];
        int got;
        int fd = recv_fd(c, text, sizeof text, &got);
        if (fd < 0 || got != 3) _exit(4);
        char line[64] = {0};
        lseek(fd, 0, SEEK_SET);
        if (read(fd, line, sizeof line - 1) <= 0 || strncmp(line, "passed by fd", 12)) _exit(5);
        _exit(0);
    }
    struct sockaddr_un peer;
    socklen_t pl = sizeof peer;
    int conn = accept(srv, (struct sockaddr *)&peer, &pl);
    check(conn >= 0, "accept a connection from another process");
    struct ucred cr;
    socklen_t cl = sizeof cr;
    check(getsockopt(conn, SOL_SOCKET, SO_PEERCRED, &cr, &cl) == 0 && cr.pid == pid, "SO_PEERCRED gives the client's pid");
    struct sockaddr_un me;
    socklen_t ml = sizeof me;
    check(getsockname(conn, (struct sockaddr *)&me, &ml) == 0 && strcmp(me.sun_path, path) == 0,
          "getsockname on the accepted socket gives the path");
    write(conn, "ping", 4);
    char buf[32] = {0};
    check(read(conn, buf, sizeof buf) == 4 && memcmp(buf, "pong", 4) == 0, "ping and pong");
    char tmpl[] = "/tmp/cunix-fd-XXXXXX";
    int file = mkstemp(tmpl);
    write(file, "passed by fd\n", 13);
    check(send_fd(conn, file, "fd!") == 3, "sendmsg with SCM_RIGHTS");
    close(file);
    unlink(tmpl);
    int st;
    waitpid(pid, &st, 0);
    check(WIFEXITED(st) && WEXITSTATUS(st) == 0, "the other process read the file through the passed fd");
    close(conn);
    close(srv);
    int c = socket(AF_UNIX, SOCK_STREAM, 0);
    check(connect(c, (struct sockaddr *)&a, al) < 0 && errno == ECONNREFUSED, "connect after the server closed: ECONNREFUSED");
    close(c);
    unlink(path);
    c = socket(AF_UNIX, SOCK_STREAM, 0);
    check(connect(c, (struct sockaddr *)&a, al) < 0 && errno == ENOENT, "connect to a missing path: ENOENT");
    close(c);
}

static void test_abstract_dgram(void) {
    struct sockaddr_un a, b;
    socklen_t al = abstract_addr(&a, "cunix-a");
    socklen_t bl = abstract_addr(&b, "cunix-b");
    int sa = socket(AF_UNIX, SOCK_DGRAM, 0);
    int sb = socket(AF_UNIX, SOCK_DGRAM, 0);
    check(bind(sa, (struct sockaddr *)&a, al) == 0 && bind(sb, (struct sockaddr *)&b, bl) == 0,
          "bind two datagram sockets to abstract names");
    check(sendto(sa, "one", 3, 0, (struct sockaddr *)&b, bl) == 3 && sendto(sa, "two!", 4, 0, (struct sockaddr *)&b, bl) == 4,
          "sendto two datagrams");
    char buf[16];
    struct sockaddr_un from;
    socklen_t fl = sizeof from;
    ssize_t n = recvfrom(sb, buf, sizeof buf, 0, (struct sockaddr *)&from, &fl);
    check(n == 3 && memcmp(buf, "one", 3) == 0 && fl == al && memcmp(from.sun_path, "\0cunix-a", 8) == 0,
          "recvfrom: first datagram, with the sender's abstract name");
    n = recv(sb, buf, 2, 0);
    check(n == 2 && memcmp(buf, "tw", 2) == 0, "a short buffer takes part of a datagram and drops the rest");
    struct pollfd p = {sb, POLLIN, 0};
    check(poll(&p, 1, 0) == 0, "nothing left after that");
    close(sa);
    close(sb);

    int sv[2];
    check(socketpair(AF_UNIX, SOCK_SEQPACKET, 0, sv) == 0, "socketpair(SOCK_SEQPACKET)");
    write(sv[0], "abc", 3);
    write(sv[0], "defg", 4);
    n = read(sv[1], buf, sizeof buf);
    ssize_t m = read(sv[1], buf + 3, sizeof buf - 3);
    check(n == 3 && m == 4 && memcmp(buf, "abcdefg", 7) == 0, "SOCK_SEQPACKET keeps message boundaries");
    close(sv[0]);
    check(read(sv[1], buf, sizeof buf) == 0, "SOCK_SEQPACKET: end of file after close");
    close(sv[1]);
}

static void test_nonblock(void) {
    int sv[2];
    socketpair(AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK, 0, sv);
    char buf[8];
    check(read(sv[0], buf, sizeof buf) < 0 && errno == EAGAIN, "SOCK_NONBLOCK: read with nothing there gives EAGAIN");
    static char fill[4096];
    long total = 0;
    ssize_t w;
    while ((w = write(sv[0], fill, sizeof fill)) > 0) total += w;
    check(w < 0 && errno == EAGAIN && total > 0, "SOCK_NONBLOCK: writing until full gives EAGAIN");
    struct pollfd p = {sv[0], POLLOUT, 0};
    check(poll(&p, 1, 0) == 0, "poll: not writable while the other end is full");
    close(sv[0]);
    close(sv[1]);
}

int main(void) {
    printf("cunix: AF_UNIX sockets\n");
    test_pair();
    test_path();
    test_abstract_dgram();
    test_nonblock();
    if (failed) {
        printf("cunix: %d of %d checks FAILED\n", failed, checks);
        return 1;
    }
    printf("cunix: all %d checks passed\n", checks);
    return 0;
}
