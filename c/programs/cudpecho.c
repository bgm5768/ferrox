/* cudpecho: UDP 메아리 서버. 받은 데이터그램을 보낸 곳에 그대로 돌려줘요. (12단계)
 *
 *   cudpecho [포트] [개수]      기본: 포트 7, 끝없이. 개수를 주면 그만큼 답하고 끝나요.
 *
 * QEMU는 바깥(호스트)의 UDP 5555번을 이 OS의 7번으로 이어 줘요(src/main.rs). 그래서 호스트에서
 *   echo hi | nc -u -w1 127.0.0.1 5555
 * 하면 "hi"가 돌아와요.
 */
#include <arpa/inet.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>

int main(int argc, char **argv) {
    int port = argc > 1 ? atoi(argv[1]) : 7;
    long count = argc > 2 ? atol(argv[2]) : -1;
    int s = socket(AF_INET, SOCK_DGRAM, 0);
    struct sockaddr_in me;
    memset(&me, 0, sizeof me);
    me.sin_family = AF_INET;
    me.sin_port = htons(port);
    me.sin_addr.s_addr = htonl(INADDR_ANY);
    if (s < 0 || bind(s, (struct sockaddr *)&me, sizeof me) < 0) {
        perror("cudpecho: bind");
        return 1;
    }
    printf("cudpecho: listening on UDP port %d\n", port);
    fflush(stdout);
    char buf[1500];
    for (long done = 0; count < 0 || done < count; done++) {
        struct sockaddr_in from;
        socklen_t fl = sizeof from;
        int n = recvfrom(s, buf, sizeof buf, 0, (struct sockaddr *)&from, &fl);
        if (n < 0) {
            perror("cudpecho: recvfrom");
            return 1;
        }
        char ip[32];
        inet_ntop(AF_INET, &from.sin_addr, ip, sizeof ip);
        printf("cudpecho: %d bytes from %s:%d\n", n, ip, ntohs(from.sin_port));
        fflush(stdout);
        if (sendto(s, buf, n, 0, (struct sockaddr *)&from, fl) != n) {
            perror("cudpecho: sendto");
            return 1;
        }
    }
    return 0;
}
