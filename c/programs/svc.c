/* 14단계: 서비스 관리자(svd)에게 명령을 보내요.
 *   svc                 (= svc status) 서비스 목록과 상태
 *   svc start 이름  |  svc stop 이름  |  svc restart 이름  |  svc reload (설정 다시 읽기)
 *   svc log 이름        로그(/var/log/이름.log) 끝부분 보기 */
#include <arpa/inet.h>
#include <netinet/in.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

int main(int argc, char **argv) {
    char cmd[256] = "status";
    if (argc >= 2 && strcmp(argv[1], "log") == 0) {
        if (argc < 3) {
            fprintf(stderr, "usage: svc log NAME\n");
            return 2;
        }
        char path[128];
        snprintf(path, sizeof path, "/var/log/%s.log", argv[2]);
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
    if (argc >= 2) {
        int n = 0;
        cmd[0] = 0;
        for (int i = 1; i < argc; i++) n += snprintf(cmd + n, sizeof cmd - n, "%s%s", i > 1 ? " " : "", argv[i]);
    }
    int s = socket(AF_INET, SOCK_DGRAM, 0);
    struct sockaddr_in a;
    memset(&a, 0, sizeof a);
    a.sin_family = AF_INET;
    a.sin_port = htons(7999);
    a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    sendto(s, cmd, strlen(cmd), 0, (struct sockaddr *)&a, sizeof a);
    struct pollfd p = {.fd = s, .events = POLLIN};
    if (poll(&p, 1, 3000) <= 0) {
        fprintf(stderr, "svc: no answer from svd (is it running?)\n");
        return 1;
    }
    char reply[2048];
    ssize_t got = recv(s, reply, sizeof reply - 1, 0);
    if (got <= 0) return 1;
    reply[got] = 0;
    fputs(reply, stdout);
    return strncmp(reply, "error", 5) == 0;
}
