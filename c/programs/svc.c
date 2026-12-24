/* 14단계: 서비스 관리자(svd)에게 명령을 보내요.
 *   svc                 (= svc status, svc list) 서비스 목록과 상태
 *   svc start 이름  |  svc stop 이름  |  svc restart 이름  |  svc reload (설정 다시 읽기)
 *   svc log 이름        로그(/var/log/이름.log) 끝부분 보기
 *   svc help            쓰는 법
 * (46단계) svd와는 AF_UNIX 소켓 /run/svd.sock으로 이야기해요. 보기는 누구나, 바꾸기는 root만 돼요(sudo svc stop 이름).
 * 끝난 값: 0 됨, 1 안 됨(까닭은 표준 오류에), 2 잘못 씀. */
#define _GNU_SOURCE
#include <errno.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

static void usage(FILE *f) {
    fputs("usage: svc [COMMAND [NAME]]\n"
          "  svc, svc status, svc list   show the services\n"
          "  svc log NAME                the last lines of /var/log/NAME.log\n"
          "  svc start NAME              start a service (root: use sudo)\n"
          "  svc stop NAME               stop a service (root)\n"
          "  svc restart NAME            stop it and start it again (root)\n"
          "  svc reload                  read /etc/services and /disk/etc/services again (root)\n"
          "  svc help                    this text\n",
          f);
}

static int show_log(const char *name) {
    char path[128];
    snprintf(path, sizeof path, "/var/log/%s.log", name);
    FILE *f = fopen(path, "r");
    if (!f) {
        perror(path);
        return 1;
    }
    static char buf[64 * 1024 + 1];
    size_t n = fread(buf, 1, sizeof buf - 1, f);
    fclose(f);
    buf[n] = 0;
    /* 마지막 15줄 */
    int lines = 0;
    size_t i = n;
    while (i > 0) {
        if (buf[i - 1] == '\n' && i != n && ++lines == 15) break;
        i--;
    }
    fputs(buf + i, stdout);
    return 0;
}

int main(int argc, char **argv) {
    const char *cmd = argc >= 2 ? argv[1] : "status";
    if (strcmp(cmd, "help") == 0 || strcmp(cmd, "--help") == 0 || strcmp(cmd, "-h") == 0) {
        usage(stdout);
        return 0;
    }
    int one = !strcmp(cmd, "start") || !strcmp(cmd, "stop") || !strcmp(cmd, "restart") || !strcmp(cmd, "log");
    int none = !strcmp(cmd, "status") || !strcmp(cmd, "list") || !strcmp(cmd, "reload");
    if (!one && !none) {
        fprintf(stderr, "svc: unknown command %s\n", cmd);
        usage(stderr);
        return 2;
    }
    if (one && argc != 3) {
        fprintf(stderr, "usage: svc %s NAME   (svc shows the names)\n", cmd);
        return 2;
    }
    if (none && argc > 2) {
        fprintf(stderr, "usage: svc %s\n", cmd);
        return 2;
    }
    if (strcmp(cmd, "log") == 0) return show_log(argv[2]);

    char line[256];
    int len = snprintf(line, sizeof line, "%s%s%s\n", cmd, one ? " " : "", one ? argv[2] : "");
    if (len >= (int)sizeof line) {
        fprintf(stderr, "svc: name too long\n");
        return 2;
    }
    struct sockaddr_un a;
    memset(&a, 0, sizeof a);
    a.sun_family = AF_UNIX;
    const char *path = getenv("SVD_SOCKET"); /* 리눅스에서 시험할 때 */
    snprintf(a.sun_path, sizeof a.sun_path, "%s", path && *path ? path : "/run/svd.sock");
    signal(SIGPIPE, SIG_IGN);
    int s = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (s < 0 || connect(s, (struct sockaddr *)&a, sizeof a) < 0) {
        fprintf(stderr, "svc: cannot reach svd at %s: %s%s\n", a.sun_path, strerror(errno),
                errno == EACCES ? "" : " (is svd running?)");
        return 1;
    }
    /* 답을 먼저 보내고 끊었을 수도 있으니 보내기가 안 돼도 답은 읽어 봐요. */
    (void)!write(s, line, len);
    char reply[8192];
    int got = 0;
    while (got < (int)sizeof reply - 1) {
        struct pollfd p = {.fd = s, .events = POLLIN};
        if (poll(&p, 1, 3000) <= 0) break;
        ssize_t n = read(s, reply + got, sizeof reply - 1 - got);
        if (n <= 0) break;
        got += n;
    }
    reply[got] = 0;
    if (got == 0) {
        fprintf(stderr, "svc: no answer from svd (try again)\n");
        return 1;
    }
    if (strncmp(reply, "error: ", 7) == 0) {
        fprintf(stderr, "svc: %s", reply + 7);
        return 1;
    }
    fputs(reply, stdout);
    return 0;
}
