/* ceventfd: (28단계) eventfd 시험 13가지.
 * 맞으면 줄마다 "ok 이름"을 찍고, 끝에 "all ok"와 0을 돌려줘요. 틀리면 "FAIL 이름"과 1이에요.
 */
#include <errno.h>
#include <poll.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int failed;

static void check(const char *name, int ok) {
    printf("%s %s\n", ok ? "ok" : "FAIL", name);
    if (!ok) failed = 1;
}

static uint64_t rd(int fd, int *err) {
    uint64_t v = 0;
    *err = read(fd, &v, 8) == 8 ? 0 : errno;
    return v;
}

static int wr(int fd, uint64_t v) {
    return write(fd, &v, 8) == 8 ? 0 : errno;
}

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

static int thread_fd;
static void *later(void *arg) {
    (void)arg;
    usleep(100 * 1000);
    wr(thread_fd, 7);
    return 0;
}

int main(void) {
    int err;
    /* 1. 처음 값과 더하기: 3 + 4 + 5를 쓰고 한 번에 12를 읽어요. 읽고 나면 0이에요. */
    int fd = eventfd(3, EFD_NONBLOCK | EFD_CLOEXEC);
    check("create", fd >= 0);
    wr(fd, 4);
    wr(fd, 5);
    uint64_t v = rd(fd, &err);
    check("sum 3+4+5 = 12", v == 12 && err == 0);
    /* 2. 비었으면 EAGAIN (EFD_NONBLOCK) */
    rd(fd, &err);
    check("empty nonblocking read gives EAGAIN", err == EAGAIN);
    /* 3. 8바이트보다 짧게 읽기·쓰기, 0xffff...ffff 쓰기는 EINVAL */
    char small[4];
    int e1 = read(fd, small, 4) < 0 ? errno : 0;
    int e2 = wr(fd, UINT64_MAX);
    check("short read and writing 2^64-1 give EINVAL", e1 == EINVAL && e2 == EINVAL);
    /* 4. 넘치려 하면 EAGAIN: 0xffff_ffff_ffff_fffe까지만 */
    wr(fd, 0xfffffffffffffffeULL);
    int e3 = wr(fd, 1);
    v = rd(fd, &err);
    check("counter stops at 2^64-2, more gives EAGAIN", e3 == EAGAIN && v == 0xfffffffffffffffeULL);
    /* 5. poll: 0이면 POLLOUT만, 값이 있으면 POLLIN도 */
    struct pollfd p = {fd, POLLIN | POLLOUT, 0};
    poll(&p, 1, 0);
    int before = p.revents;
    wr(fd, 1);
    poll(&p, 1, 0);
    check("poll: POLLOUT when 0, POLLIN once written", before == POLLOUT && p.revents == (POLLIN | POLLOUT));
    rd(fd, &err);
    close(fd);

    /* 6. EFD_SEMAPHORE: 3을 써 두면 1씩 세 번, 그다음 EAGAIN */
    fd = eventfd(3, EFD_SEMAPHORE | EFD_NONBLOCK);
    uint64_t a = rd(fd, &err), b = rd(fd, &err), c = rd(fd, &err);
    rd(fd, &err);
    check("semaphore mode reads 1 at a time", a == 1 && b == 1 && c == 1 && err == EAGAIN);
    close(fd);

    /* 7. 막는(blocking) 읽기를 다른 스레드가 깨워요 */
    fd = eventfd(0, 0);
    thread_fd = fd;
    pthread_t th;
    double t0 = now();
    pthread_create(&th, 0, later, 0);
    v = rd(fd, &err);
    double waited = now() - t0;
    pthread_join(th, 0);
    check("blocking read woken by another thread", v == 7 && waited >= 0.09);

    /* 8. fork한 자식이 써서 부모를 깨워요 */
    pid_t pid = fork();
    if (pid == 0) {
        usleep(50 * 1000);
        wr(fd, 42);
        _exit(0);
    }
    v = rd(fd, &err);
    waitpid(pid, 0, 0);
    check("child process wakes the parent", v == 42);

    /* 9. epoll: 스레드가 쓰면 epoll_wait가 깨어나요 */
    int ep = epoll_create1(0);
    struct epoll_event ev = {.events = EPOLLIN, .data.u64 = 99}, out;
    epoll_ctl(ep, EPOLL_CTL_ADD, fd, &ev);
    int n0 = epoll_wait(ep, &out, 1, 0);
    pthread_create(&th, 0, later, 0);
    int n1 = epoll_wait(ep, &out, 1, 5000);
    pthread_join(th, 0);
    check("epoll_wait wakes when another thread writes", n0 == 0 && n1 == 1 && out.data.u64 == 99 && (out.events & EPOLLIN));
    v = rd(fd, &err);
    close(ep);

    /* 10. 꽉 찬 eventfd에 막는 쓰기: 누가 읽어 가면 깨어나요 */
    wr(fd, 0xfffffffffffffffeULL);
    pid = fork();
    if (pid == 0) {
        usleep(50 * 1000);
        int e;
        rd(fd, &e);
        _exit(0);
    }
    int ew = wr(fd, 5);
    waitpid(pid, 0, 0);
    v = rd(fd, &err);
    check("blocking write on a full counter waits for a reader", ew == 0 && v == 5);

    /* 11. /proc/self/fd 링크 */
    char path[64], link[64] = {0};
    snprintf(path, sizeof path, "/proc/self/fd/%d", fd);
    readlink(path, link, sizeof link - 1);
    check("/proc/self/fd shows anon_inode:[eventfd]", strcmp(link, "anon_inode:[eventfd]") == 0);

    /* 12. 깃발 확인: 모르는 깃발은 EINVAL */
    int bad = eventfd(0, 0x40);
    check("unknown flag gives EINVAL", bad < 0 && errno == EINVAL);
    close(fd);

    puts(failed ? "some failed" : "all ok");
    return failed;
}
