/* (29단계) sntp: NTP 서버에 시각을 물어서 이 컴퓨터 시계가 얼마나 틀렸는지 보여 주고, -s면 맞춰요.
 *
 *   sntp 10.0.2.2              차이(offset)와 왕복 시간(delay)만 보여 줘요
 *   sntp -s 10.0.2.2:12300     시계를 그 차이만큼 옮겨요(root만)
 *   sntp -n 8 time.example     8번 물어서 왕복이 가장 짧았던 답을 써요(기본 4번)
 *
 * busybox ntpd -q는 1초보다 작은 차이는 그냥 둬요. 이건 1초 아래까지 한 번에 맞춰요(clock_adjtime의 ADJ_SETOFFSET).
 * 늘 맞춰 두려면 ntpd(-n -p 서버)를 서비스로 함께 돌려요. 그건 adjtimex로 조금씩 맞춰요.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <netdb.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/timex.h>
#include <time.h>
#include <unistd.h>

#define NTP_DELTA 2208988800ULL /* 1900-01-01부터 1970-01-01까지 초 */

static double now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return ts.tv_sec + ts.tv_nsec / 1e9;
}

static double from_ntp(const unsigned char *p) {
    uint32_t s = (uint32_t)p[0] << 24 | p[1] << 16 | p[2] << 8 | p[3];
    uint32_t f = (uint32_t)p[4] << 24 | p[5] << 16 | p[6] << 8 | p[7];
    return (double)s - NTP_DELTA + f / 4294967296.0;
}

static void to_ntp(unsigned char *p, double t) {
    uint64_t s = (uint64_t)t;
    uint32_t sec = (uint32_t)(s + NTP_DELTA);
    uint32_t frac = (uint32_t)((t - (double)s) * 4294967296.0);
    for (int i = 0; i < 4; i++) {
        p[i] = sec >> (24 - 8 * i);
        p[4 + i] = frac >> (24 - 8 * i);
    }
}

static int usage(void) {
    fprintf(stderr, "usage: sntp [-s] [-n count] server[:port]\n");
    return 2;
}

int main(int argc, char **argv) {
    int set = 0, count = 4, opt;
    while ((opt = getopt(argc, argv, "sn:")) != -1) {
        if (opt == 's') set = 1;
        else if (opt == 'n') count = atoi(optarg);
        else return usage();
    }
    if (optind + 1 != argc || count < 1 || count > 64) return usage();

    char host[256];
    snprintf(host, sizeof host, "%s", argv[optind]);
    const char *port = "123";
    char *colon = strrchr(host, ':');
    if (colon) {
        *colon = 0;
        port = colon + 1;
    }
    struct addrinfo hints = {.ai_family = AF_INET, .ai_socktype = SOCK_DGRAM}, *ai;
    int e = getaddrinfo(host, port, &hints, &ai);
    if (e) {
        fprintf(stderr, "sntp: %s: %s\n", host, gai_strerror(e));
        return 1;
    }
    int fd = socket(AF_INET, SOCK_DGRAM, 0);
    if (fd < 0 || connect(fd, ai->ai_addr, ai->ai_addrlen) < 0) {
        perror("sntp: socket");
        return 1;
    }

    double best_off = 0, best_delay = 1e9;
    int stratum = 0, got = 0;
    for (int i = 0; i < count; i++) {
        unsigned char q[48] = {0}, r[48];
        q[0] = (0 << 6) | (4 << 3) | 3; /* LI 0, 버전 4, 모드 3(클라이언트) */
        double t1 = now();
        to_ntp(q + 40, t1);
        if (send(fd, q, sizeof q, 0) != sizeof q) {
            perror("sntp: send");
            return 1;
        }
        struct pollfd p = {.fd = fd, .events = POLLIN};
        if (poll(&p, 1, 2000) <= 0) continue; /* 2초 안에 답이 없으면 다음 */
        ssize_t n = recv(fd, r, sizeof r, 0);
        double t4 = now();
        if (n < 48 || (r[0] & 7) != 4 || memcmp(r + 24, q + 40, 8) != 0 || r[1] == 0) continue; /* 서버 답, 내 질문, KoD 아님 */
        double t2 = from_ntp(r + 32), t3 = from_ntp(r + 40);
        double off = ((t2 - t1) + (t3 - t4)) / 2, delay = (t4 - t1) - (t3 - t2);
        got++;
        if (delay < best_delay) {
            best_delay = delay;
            best_off = off;
            stratum = r[1];
        }
    }
    if (!got) {
        fprintf(stderr, "sntp: no answer from %s:%s\n", host, port);
        return 1;
    }
    printf("%s:%s offset %+.6f s delay %.6f s stratum %d (%d of %d answers)\n", host, port, best_off, best_delay, stratum, got, count);
    if (set) {
        struct timex tx = {0};
        tx.modes = ADJ_SETOFFSET | ADJ_NANO;
        double whole = best_off < 0 ? -1.0 * (long)(-best_off) - 1 : (long)best_off;
        tx.time.tv_sec = (long)whole;
        tx.time.tv_usec = (long)((best_off - whole) * 1e9); /* ADJ_NANO라서 나노초. 0 <= 값 < 10^9 */
        if (tx.time.tv_usec >= 1000000000) {
            tx.time.tv_sec++;
            tx.time.tv_usec -= 1000000000;
        }
        /* ADJ_NANO는 커널에 남아요(STA_NANO). 원래 마이크로초였다면 되돌려요.
         * 그래야 뒤에 도는 ntpd가 마이크로초로 주는 값을 커널이 그대로 읽어요. */
        struct timex before = {0};
        int was_nano = clock_adjtime(CLOCK_REALTIME, &before) >= 0 && (before.status & STA_NANO);
        if (clock_adjtime(CLOCK_REALTIME, &tx) < 0) {
            perror("sntp: clock_adjtime");
            return 1;
        }
        if (!was_nano) {
            struct timex back = {0};
            back.modes = ADJ_MICRO;
            clock_adjtime(CLOCK_REALTIME, &back);
        }
        printf("clock stepped by %+.6f s\n", best_off);
    }
    return 0;
}
