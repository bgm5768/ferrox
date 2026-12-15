/* 20단계: 가상 터미널(pty) 시험.
 * /dev/ptmx로 새 터미널을 열고(posix_openpt, grantpt, unlockpt, ptsname), 자식 프로세스가 그 터미널을
 * 제어 터미널로 삼아 셸을 돌리게 해요. 줄 편집(에코, 지우기), 크기(TIOCGWINSZ), Ctrl+C(SIGINT),
 * 끊김(EIO, SIGHUP)을 봐요.
 *   cpty      모든 검사를 하고 "cpty: all N checks passed"를 찍어요.
 * 리눅스(내 컴퓨터)에서 돌려도 똑같이 나와요. */
#define _GNU_SOURCE
#include <errno.h>
#include <pty.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>

static int checks, failed;
static void check(int ok, const char *what) {
    checks++;
    if (!ok) failed++;
    printf("  [%s] %s\n", ok ? "ok" : "FAIL", what);
    fflush(stdout);
}

/* 마스터에서 want가 나올 때까지(또는 시간이 다 될 때까지) 읽어 모아요.
 * 읽은 것은 acc에 남겨 두고, 찾으면 찾은 곳까지 지워요(다음 검사가 그 뒤부터 봐요). out에는 찾은 곳까지를 담아요. */
static char acc[16384];
static size_t acc_len;

static int read_until(int m, char *out, size_t cap, const char *want, int ms) {
    struct timespec start, now;
    clock_gettime(CLOCK_MONOTONIC, &start);
    for (;;) {
        acc[acc_len] = 0;
        char *hit = strstr(acc, want);
        if (hit) {
            size_t upto = hit - acc + strlen(want);
            size_t k = upto < cap - 1 ? upto : cap - 1;
            memcpy(out, acc, k);
            out[k] = 0;
            memmove(acc, acc + upto, acc_len - upto);
            acc_len -= upto;
            return 1;
        }
        clock_gettime(CLOCK_MONOTONIC, &now);
        int left = ms - (int)((now.tv_sec - start.tv_sec) * 1000 + (now.tv_nsec - start.tv_nsec) / 1000000);
        if (left <= 0) return 0;
        struct pollfd p = {m, POLLIN, 0};
        if (poll(&p, 1, left) <= 0) return 0;
        if (acc_len + 1 >= sizeof acc) return 0;
        ssize_t n = read(m, acc + acc_len, sizeof acc - 1 - acc_len);
        if (n <= 0) return 0;
        acc_len += n;
    }
}

static int open_master(char *name, size_t cap) {
    int m = posix_openpt(O_RDWR | O_NOCTTY);
    if (m < 0) return -1;
    if (grantpt(m) < 0 || unlockpt(m) < 0) return -1;
    if (ptsname_r(m, name, cap) != 0) return -1;
    return m;
}

int main(void) {
    printf("cpty: pseudo terminals\n");
    char name[64];
    int m = open_master(name, sizeof name);
    check(m >= 0, "posix_openpt + grantpt + unlockpt");
    check(strncmp(name, "/dev/pts/", 9) == 0, "ptsname gives /dev/pts/N");
    struct stat sb;
    check(stat(name, &sb) == 0 && S_ISCHR(sb.st_mode), "the slave exists as a character device");
    check(isatty(m), "the master is a terminal (isatty)");

    // 자식: 새 세션을 만들고 slave를 제어 터미널로 열어 셸을 돌려요.
    pid_t pid = fork();
    if (pid == 0) {
        setsid();
        int s = open(name, O_RDWR);
        if (s < 0) _exit(10);
        dup2(s, 0);
        dup2(s, 1);
        dup2(s, 2);
        if (s > 2) close(s);
        close(m);
        execl("/bin/sh", "sh", "-c",
              "tty; echo pgrp-ok; stty size; read line; echo got:$line; "
              "trap 'echo caught-int' INT; echo waiting; sleep 5; echo after-sleep; exit 7",
              (char *)0);
        _exit(11);
    }
    struct winsize ws = {.ws_row = 30, .ws_col = 100};
    check(ioctl(m, TIOCSWINSZ, &ws) == 0, "TIOCSWINSZ on the master sets the size");
    char buf[4096];
    check(read_until(m, buf, sizeof buf, name, 5000), "tty in the child prints the slave's name");
    check(read_until(m, buf, sizeof buf, "30 100", 5000), "stty size in the child sees 30 rows and 100 columns");
    write(m, "hellx\x7fo\r", 8);
    check(read_until(m, buf, sizeof buf, "got:hello", 5000), "line editing on the pty: backspace, then Enter");
    check(strstr(buf, "hello") != NULL, "the typed line is echoed back to the master");
    check(read_until(m, buf, sizeof buf, "waiting", 5000), "the shell waits in sleep");
    usleep(500000); // sleep가 시작할 때까지 조금 기다려요.
    write(m, "\x03", 1);
    check(read_until(m, buf, sizeof buf, "caught-int", 4000), "Ctrl+C on the master sends SIGINT to the child's group");
    int st = 0;
    waitpid(pid, &st, 0);
    check(WIFEXITED(st) && WEXITSTATUS(st) == 7, "the child shell finished with its own exit code");
    // 모든 slave가 닫혔어요: 마스터 읽기는 EIO
    ssize_t n;
    while ((n = read(m, buf, sizeof buf)) > 0) {
    }
    check(n < 0 && errno == EIO, "after the child exits, reading the master gives EIO");
    close(m);

    // 마스터를 닫으면 slave 쪽 세션 리더가 SIGHUP을 받아요.
    m = open_master(name, sizeof name);
    int fds[2];
    pipe(fds);
    pid = fork();
    if (pid == 0) {
        setsid();
        int s = open(name, O_RDWR);
        close(m);
        close(fds[0]);
        signal(SIGHUP, SIG_DFL);
        write(fds[1], "r", 1);
        for (;;) pause();
        (void)s;
    }
    close(fds[1]);
    read(fds[0], buf, 1);
    close(m);
    waitpid(pid, &st, 0);
    check(WIFSIGNALED(st) && WTERMSIG(st) == SIGHUP, "closing the master sends SIGHUP to the session leader");

    // 원시 모드(raw): 한 글자씩, 에코 없이
    m = open_master(name, sizeof name);
    int s = open(name, O_RDWR | O_NOCTTY);
    struct termios t;
    tcgetattr(s, &t);
    cfmakeraw(&t);
    check(tcsetattr(s, TCSANOW, &t) == 0, "cfmakeraw + tcsetattr on the slave");
    write(m, "q", 1);
    char c = 0;
    check(read(s, &c, 1) == 1 && c == 'q', "raw mode: one byte arrives without Enter");
    struct pollfd p = {m, POLLIN, 0};
    check(poll(&p, 1, 100) == 0, "raw mode: no echo back to the master");
    write(s, "\n", 1);
    check(read(m, buf, sizeof buf) == 1 && buf[0] == '\n', "raw mode: no CR added on output");
    close(s);
    close(m);

    /* openpty(): sudo, script, ssh 서버가 쓰는 방법. 이름을 주인에게 넘기는 chown도 돼야 해요. */
    int om = -1, os = -1;
    char oname[64] = "";
    int r = openpty(&om, &os, oname, NULL, NULL);
    if (r != 0) printf("cpty: openpty errno %d\n", errno);
    check(r == 0 && isatty(os), "openpty gives a master and a slave terminal");
    r = chown(oname, getuid(), getgid());
    if (r != 0) printf("cpty: chown %s errno %d\n", oname, errno);
    check(r == 0, "chown on /dev/pts/N works");
    close(os);
    close(om);

    if (failed) {
        printf("cpty: %d of %d checks FAILED\n", failed, checks);
        return 1;
    }
    printf("cpty: all %d checks passed\n", checks);
    return 0;
}
