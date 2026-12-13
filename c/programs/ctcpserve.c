/* ctcpserve: 작은 TCP 서버. 손님 여럿을 poll() 하나로 함께 돌봐요. (12단계)
 *
 *   ctcpserve [포트] [손님 수]     기본: 포트 7777, 끝없이
 *
 * 손님이 오면 인사를 보내고, 손님이 보낸 줄을 대문자로 바꿔 돌려줘요. 손님이 끊으면 다음 손님.
 * QEMU는 호스트의 TCP 5577번을 이 OS의 7777번으로 이어 줘요(src/main.rs). 호스트에서
 *   nc 127.0.0.1 5577
 * 으로 접속해 보세요.
 */
#include <arpa/inet.h>
#include <ctype.h>
#include <netinet/in.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#define MAX_CLIENTS 8

int main(int argc, char **argv) {
    int port = argc > 1 ? atoi(argv[1]) : 7777;
    long limit = argc > 2 ? atol(argv[2]) : -1;
    int ls = socket(AF_INET, SOCK_STREAM, 0);
    int one = 1;
    setsockopt(ls, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
    struct sockaddr_in me;
    memset(&me, 0, sizeof me);
    me.sin_family = AF_INET;
    me.sin_port = htons(port);
    me.sin_addr.s_addr = htonl(INADDR_ANY);
    if (ls < 0 || bind(ls, (struct sockaddr *)&me, sizeof me) < 0 || listen(ls, 4) < 0) {
        perror("ctcpserve: listen");
        return 1;
    }
    printf("ctcpserve: listening on TCP port %d\n", port);
    fflush(stdout);

    struct pollfd fds[1 + MAX_CLIENTS];
    int clients = 0;
    long accepted = 0, finished = 0;
    while (limit < 0 || finished < limit) {
        fds[0].fd = (limit < 0 || accepted < limit) ? ls : -1;
        fds[0].events = POLLIN;
        if (poll(fds, 1 + clients, -1) < 0) {
            perror("ctcpserve: poll");
            return 1;
        }
        if (fds[0].revents & POLLIN && clients < MAX_CLIENTS) {
            struct sockaddr_in from;
            socklen_t fl = sizeof from;
            int c = accept(ls, (struct sockaddr *)&from, &fl);
            if (c >= 0) {
                char ip[32];
                inet_ntop(AF_INET, &from.sin_addr, ip, sizeof ip);
                printf("ctcpserve: client %s:%d connected\n", ip, ntohs(from.sin_port));
                fflush(stdout);
                const char *hello = "hello from my_os (ctcpserve). Type a line and I will shout it back.\n";
                write(c, hello, strlen(hello));
                fds[1 + clients].fd = c;
                fds[1 + clients].events = POLLIN;
                fds[1 + clients].revents = 0;
                clients++;
                accepted++;
            }
        }
        for (int i = 1; i <= clients; i++) {
            if (!(fds[i].revents & (POLLIN | POLLHUP | POLLERR)))
                continue;
            char buf[512];
            int n = read(fds[i].fd, buf, sizeof buf);
            if (n <= 0) {
                printf("ctcpserve: client left\n");
                fflush(stdout);
                close(fds[i].fd);
                fds[i] = fds[clients];
                clients--;
                finished++;
                i--;
                continue;
            }
            for (int k = 0; k < n; k++)
                buf[k] = toupper((unsigned char)buf[k]);
            write(fds[i].fd, buf, n);
        }
    }
    close(ls);
    printf("ctcpserve: served %ld clients, bye\n", finished);
    return 0;
}
