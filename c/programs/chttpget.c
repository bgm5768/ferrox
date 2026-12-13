/* chttpget: 아주 작은 HTTP 손님(클라이언트). 리눅스 소켓으로 웹 서버에서 페이지 하나를 가져와요. (12단계)
 *
 *   chttpget 주소 [포트] [경로]       예: chttpget 10.0.2.2 8000 /hello.txt
 *
 * 주소는 IP(10.0.2.2)나 이름(localhost, host)도 돼요. 이름은 getaddrinfo가 /etc/hosts에서,
 * 없으면 /etc/resolv.conf의 DNS 서버(UDP)에 물어서 찾아요.
 * 답의 첫 줄(상태)은 표준 오류로, 본문은 표준 출력으로 내보내요.
 */
#include <netdb.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc < 2) {
        fprintf(stderr, "usage: chttpget host [port] [path]\n");
        return 2;
    }
    const char *host = argv[1];
    const char *port = argc > 2 ? argv[2] : "80";
    const char *path = argc > 3 ? argv[3] : "/";

    struct addrinfo hints, *res;
    memset(&hints, 0, sizeof hints);
    hints.ai_family = AF_INET;
    hints.ai_socktype = SOCK_STREAM;
    int err = getaddrinfo(host, port, &hints, &res);
    if (err != 0) {
        fprintf(stderr, "chttpget: %s: %s\n", host, gai_strerror(err));
        return 1;
    }
    int s = socket(res->ai_family, res->ai_socktype, res->ai_protocol);
    if (s < 0 || connect(s, res->ai_addr, res->ai_addrlen) < 0) {
        perror("chttpget: connect");
        return 1;
    }
    freeaddrinfo(res);

    char req[512];
    int n = snprintf(req, sizeof req, "GET %s HTTP/1.0\r\nHost: %s\r\nUser-Agent: chttpget (my_os)\r\nConnection: close\r\n\r\n", path, host);
    if (write(s, req, n) != n) {
        perror("chttpget: write");
        return 1;
    }

    /* 머리(헤더)는 빈 줄까지. 그 뒤가 본문이에요. */
    static char buf[4096];
    char head[4096];
    int head_len = 0, in_body = 0;
    long body = 0;
    while ((n = read(s, buf, sizeof buf)) > 0) {
        int i = 0;
        while (!in_body && i < n) {
            if (head_len < (int)sizeof head - 1)
                head[head_len++] = buf[i];
            i++;
            if (head_len >= 4 && memcmp(head + head_len - 4, "\r\n\r\n", 4) == 0) {
                head[head_len] = 0;
                char *eol = strstr(head, "\r\n");
                if (eol)
                    *eol = 0;
                fprintf(stderr, "chttpget: %s\n", head);
                in_body = 1;
            }
        }
        if (in_body && i < n) {
            fwrite(buf + i, 1, n - i, stdout);
            body += n - i;
        }
    }
    fflush(stdout);
    if (n < 0) {
        perror("chttpget: read");
        return 1;
    }
    fprintf(stderr, "chttpget: %ld bytes\n", body);
    close(s);
    return in_body ? 0 : 1;
}
