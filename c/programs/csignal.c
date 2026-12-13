/* 12단계: 시그널 처리 함수. sigaction, SA_SIGINFO, sigprocmask, sigpending, alarm, setitimer,
 * pause, sigsuspend, SA_RESTART와 EINTR, SIGCHLD, SIGPIPE, sigaltstack, kill로 다른 프로세스에 보내기.
 *   csignal         모든 검사를 하고 "csignal: all N checks passed"를 찍어요.
 *   csignal ctrlc   Ctrl+C를 세 번 받을 때까지 기다려요(끝나지 않고 처리 함수가 불려요).
 * 리눅스(내 컴퓨터)에서 돌려도 똑같이 나와요. */
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <unistd.h>

static int checks, failed;
static void check(int ok, const char *what) {
    checks++;
    if (!ok) failed++;
    printf("  [%s] %s\n", ok ? "ok" : "FAIL", what);
}

static volatile sig_atomic_t usr1_count, usr1_pid, alrm_count, chld_count, pipe_count, usr2_count, int_count;
static volatile double handler_math;
static volatile int was_on_alt;
static char altstack[16384];

static void on_usr1(int sig, siginfo_t *info, void *uc) {
    (void)uc;
    usr1_count++;
    usr1_pid = info->si_pid;
    handler_math = 1.5 * sig; /* 처리 함수 안에서 부동소수점을 써도 main의 값이 안 망가져야 해요 */
}
static void on_alrm(int sig) { (void)sig; alrm_count++; }
static void on_chld(int sig) { (void)sig; chld_count++; }
static void on_pipe(int sig) { (void)sig; pipe_count++; }
static void on_usr2(int sig) { (void)sig; usr2_count++; }
static void on_altsig(int sig) {
    (void)sig;
    char here;
    was_on_alt = (&here >= altstack && &here < altstack + sizeof altstack);
}
static void on_int(int sig) { (void)sig; int_count++; }
static void on_term(int sig) { (void)sig; _exit(3); }

static void set(int sig, void (*fn)(int), int flags) {
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_handler = fn;
    sa.sa_flags = flags;
    sigemptyset(&sa.sa_mask);
    sigaction(sig, &sa, NULL);
}

static int ctrlc(void) {
    set(SIGINT, on_int, 0);
    printf("csignal: press Ctrl+C three times (the program keeps running)\n");
    fflush(stdout);
    /* 1번째: 시스템 호출 없이 계속 도는 중 (타이머/키보드 인터럽트에서 처리 함수로 가요) */
    while (int_count < 1) { }
    printf("csignal: caught SIGINT 1 while busy, continuing\n");
    fflush(stdout);
    /* 2번째: pause()로 자는 중 */
    while (int_count < 2) pause();
    printf("csignal: caught SIGINT 2 in pause, continuing\n");
    fflush(stdout);
    /* 3번째: 키보드 read()를 기다리는 중 -> EINTR */
    char buf[16];
    ssize_t r = read(0, buf, sizeof buf);
    printf("csignal: caught SIGINT 3 in read (read returned %d, %s)\n", (int)r, r < 0 && errno == EINTR ? "EINTR" : "?");
    printf("csignal: done after %d Ctrl+C\n", (int)int_count);
    return 0;
}

int main(int argc, char **argv) {
    if (argc > 1 && strcmp(argv[1], "ctrlc") == 0) return ctrlc();

    printf("csignal: signal handlers\n");

    /* 1. SA_SIGINFO 처리 함수와 raise */
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = on_usr1;
    sa.sa_flags = SA_SIGINFO;
    sigemptyset(&sa.sa_mask);
    check(sigaction(SIGUSR1, &sa, NULL) == 0, "sigaction(SIGUSR1, SA_SIGINFO)");
    volatile double x = 3.25;
    raise(SIGUSR1);
    check(usr1_count == 1 && usr1_pid == getpid(), "raise(SIGUSR1) ran the handler with si_pid = getpid()");
    check(x * 2 == 6.5 && handler_math == 15.0, "floating point survives the handler");

    /* 2. 막아 둔 시그널은 기다리다가, 풀면 그때 불려요 */
    set(SIGUSR2, on_usr2, 0);
    sigset_t block, old, pend;
    sigemptyset(&block);
    sigaddset(&block, SIGUSR2);
    sigprocmask(SIG_BLOCK, &block, &old);
    kill(getpid(), SIGUSR2);
    sigpending(&pend);
    check(usr2_count == 0 && sigismember(&pend, SIGUSR2), "blocked SIGUSR2 waits in sigpending");
    sigprocmask(SIG_SETMASK, &old, NULL);
    check(usr2_count == 1, "unblocking SIGUSR2 runs the handler");

    /* 3. alarm + pause: pause는 처리 함수가 끝나면 -1(EINTR) */
    set(SIGALRM, on_alrm, 0);
    alarm(1);
    int r = pause();
    check(r == -1 && errno == EINTR && alrm_count == 1, "alarm(1) + pause() -> SIGALRM, pause returns EINTR");

    /* 4. setitimer(ITIMER_REAL) 반복 + SA_RESTART: 파이프 read가 끊기지 않고 다시 기다려요 */
    int fds[2];
    pipe(fds);
    pid_t pid = fork();
    if (pid == 0) {
        usleep(400000);
        write(fds[1], "late", 4);
        _exit(0);
    }
    set(SIGALRM, on_alrm, SA_RESTART);
    alrm_count = 0;
    struct itimerval it = {{0, 50000}, {0, 50000}};
    setitimer(ITIMER_REAL, &it, NULL);
    char buf[16] = {0};
    r = read(fds[0], buf, sizeof buf - 1);
    struct itimerval off = {{0, 0}, {0, 0}};
    setitimer(ITIMER_REAL, &off, NULL);
    check(r == 4 && strcmp(buf, "late") == 0 && alrm_count >= 3, "SA_RESTART: read() kept waiting through repeated SIGALRM");
    waitpid(pid, NULL, 0);
    close(fds[0]);
    close(fds[1]);

    /* 5. SA_RESTART 없이: 같은 read가 EINTR로 돌아와요 */
    pipe(fds);
    set(SIGALRM, on_alrm, 0);
    struct itimerval once = {{0, 0}, {0, 100000}};
    setitimer(ITIMER_REAL, &once, NULL);
    r = read(fds[0], buf, sizeof buf);
    check(r == -1 && errno == EINTR, "without SA_RESTART: read() returns EINTR");
    close(fds[0]);
    close(fds[1]);

    /* 6. SIGCHLD: 자식이 끝나면 부모의 처리 함수가 불려요 */
    set(SIGCHLD, on_chld, SA_RESTART);
    pid = fork();
    if (pid == 0) _exit(7);
    int status = 0;
    waitpid(pid, &status, 0);
    check(chld_count == 1 && WIFEXITED(status) && WEXITSTATUS(status) == 7, "SIGCHLD handler ran, child exit status 7");
    set(SIGCHLD, SIG_DFL, 0);

    /* 7. SIGPIPE: 읽는 쪽이 없는 파이프에 쓰면 처리 함수 + EPIPE */
    set(SIGPIPE, on_pipe, 0);
    pipe(fds);
    close(fds[0]);
    r = write(fds[1], "x", 1);
    check(r == -1 && errno == EPIPE && pipe_count == 1, "SIGPIPE handler ran and write() got EPIPE");
    close(fds[1]);

    /* 8. sigaltstack + SA_ONSTACK */
    stack_t ss = {.ss_sp = altstack, .ss_size = sizeof altstack, .ss_flags = 0};
    check(sigaltstack(&ss, NULL) == 0, "sigaltstack");
    set(SIGUSR2, on_altsig, SA_ONSTACK);
    raise(SIGUSR2);
    check(was_on_alt == 1, "SA_ONSTACK handler ran on the alternate stack");

    /* 9. sigsuspend: 막아 둔 시그널을 잠깐 풀고 기다리기 */
    set(SIGUSR1, on_alrm, 0);
    alrm_count = 0;
    sigemptyset(&block);
    sigaddset(&block, SIGUSR1);
    sigprocmask(SIG_BLOCK, &block, &old);
    pid = fork();
    if (pid == 0) {
        usleep(100000);
        kill(getppid(), SIGUSR1);
        _exit(0);
    }
    sigset_t wait_mask;
    sigemptyset(&wait_mask);
    r = sigsuspend(&wait_mask);
    sigset_t now;
    sigprocmask(SIG_SETMASK, NULL, &now);
    check(r == -1 && errno == EINTR && alrm_count == 1 && sigismember(&now, SIGUSR1), "sigsuspend woke on SIGUSR1 and restored the mask");
    sigprocmask(SIG_SETMASK, &old, NULL);
    waitpid(pid, NULL, 0);

    /* 10. 다른 프로세스에 kill: 처리 함수로 끝내기(3)와 SIGKILL */
    pid = fork();
    if (pid == 0) {
        set(SIGTERM, on_term, 0);
        for (;;) pause();
    }
    usleep(50000);
    kill(pid, SIGTERM);
    waitpid(pid, &status, 0);
    check(WIFEXITED(status) && WEXITSTATUS(status) == 3, "kill(child, SIGTERM) ran the child's handler (exit 3)");
    pid = fork();
    if (pid == 0) {
        set(SIGTERM, SIG_IGN, 0);
        for (;;) pause();
    }
    usleep(50000);
    kill(pid, SIGTERM);
    kill(pid, SIGKILL);
    waitpid(pid, &status, 0);
    check(WIFSIGNALED(status) && WTERMSIG(status) == SIGKILL, "SIG_IGN keeps SIGTERM away, SIGKILL still works");

    /* 11. 기본 동작: SIGUSR1을 처리 함수 없이 받으면 끝나요 */
    pid = fork();
    if (pid == 0) {
        signal(SIGUSR1, SIG_DFL);
        sigprocmask(SIG_SETMASK, &old, NULL);
        raise(SIGUSR1);
        _exit(0);
    }
    waitpid(pid, &status, 0);
    check(WIFSIGNALED(status) && WTERMSIG(status) == SIGUSR1, "default action of SIGUSR1 terminates");

    if (failed == 0)
        printf("csignal: all %d checks passed\n", checks);
    else
        printf("csignal: %d of %d checks FAILED\n", failed, checks);
    return failed != 0;
}
