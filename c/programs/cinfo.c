/* 11단계: 환경 변수, uname, 시간, errno, 사용자 번호 같은 "프로세스 정보"를 살펴봐요. */
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/utsname.h>
#include <time.h>
#include <unistd.h>
#include <fcntl.h>
#include <sys/time.h>
#include <sys/syscall.h>

int main(int argc, char **argv) {
    struct utsname u;
    if (uname(&u) == 0)
        printf("uname: %s %s %s\n", u.sysname, u.release, u.machine);
    printf("PATH=%s\n", getenv("PATH") ? getenv("PATH") : "(none)");
    printf("HOME=%s\n", getenv("HOME") ? getenv("HOME") : "(none)");
    setenv("GREETING", "annyeong", 1);
    printf("setenv/getenv: GREETING=%s\n", getenv("GREETING"));
    printf("pid %d, parent %d, uid %d\n", (int)getpid(), (int)getppid(), (int)getuid());

    char cwd[256];
    if (getcwd(cwd, sizeof cwd))
        printf("cwd: %s\n", cwd);

    time_t now = time(NULL);
    struct tm tm;
    gmtime_r(&now, &tm);
    char buf[64];
    strftime(buf, sizeof buf, "%Y-%m-%d %H:%M:%S UTC", &tm);
    printf("time: %s (year looks %s)\n", buf, tm.tm_year + 1900 >= 2024 ? "right" : "WRONG");

    struct timespec a, b;
    clock_gettime(CLOCK_MONOTONIC, &a);
    struct timespec nap = {0, 50 * 1000 * 1000};
    nanosleep(&nap, NULL);
    clock_gettime(CLOCK_MONOTONIC, &b);
    long ms = (b.tv_sec - a.tv_sec) * 1000 + (b.tv_nsec - a.tv_nsec) / 1000000;
    printf("nanosleep 50 ms: slept %s\n", ms >= 40 && ms < 1000 ? "about right" : "WRONG");

    errno = 0;
    int fd = open("/no/such/file", O_RDONLY);
    printf("open missing file: fd %d, errno %d (%s)\n", fd, errno, strerror(errno));

    /* 커널이 모르는 시스템 호출 번호: 리눅스처럼 ENOSYS("Function not implemented")를 돌려줘야 해요 */
    errno = 0;
    long r = syscall(999);
    printf("unknown system call 999: %ld, errno %d (%s)\n", r, errno, strerror(errno));

    unsigned r1 = (unsigned)rand(), r2 = (unsigned)rand();
    printf("rand: %s\n", r1 != r2 ? "two different numbers" : "SAME");
    return 0;
}
