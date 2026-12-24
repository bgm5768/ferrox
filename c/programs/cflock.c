/* cflock: (43단계) flock(2)의 자세한 뜻과, 닫기·쓰기 inotify 알림이 가는 곳 시험
 *
 *   cflock              모두
 *   cflock 이름 ...     그 묶음만: own conv fds wait thread watch
 *   cflock trywatch D   디렉터리 D를 inotify로 지켜볼 수 있나요? (정책 시험이 써요)
 *
 * root로 실행해요(일부는 uid 1000인 자식에서 봐요). 진짜 리눅스에서도 돌아요. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/inotify.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#ifndef O_PATH
#define O_PATH 010000000
#endif
#define D "/tmp/cflock"
#define F D "/lock"
#define FAILS(call, e) ((call) == -1 && errno == (e))

static int good, bad;
static volatile int *shared; /* 자식과 나누는 숫자들 */

static void ok(const char *name, int yes) {
    int e = errno;
    if (yes) good++; else bad++;
    printf("%s %s", yes ? "ok" : "FAIL", name);
    if (!yes) printf(" (errno %s)", strerror(e));
    printf("\n");
    fflush(stdout);
    errno = 0;
}

static void nap(int ms) {
    struct timespec t = {ms / 1000, ms % 1000 * 1000000L};
    while (nanosleep(&t, &t) == -1 && errno == EINTR) {}
}

/* 새로 열어서 기다리지 않고 잠가 볼 수 있나요? (열린 파일이 다르니 남의 잠금에 막혀요) */
static int can(int how) {
    int fd = open(F, O_RDONLY);
    int r = flock(fd, how | LOCK_NB);
    int e = errno;
    close(fd);
    errno = e;
    return r == 0;
}

/* 끝난 프로세스의 파일은 조금 뒤에 닫힐 수 있어서 잠깐 기다려 줘요. */
static int soon(int how) {
    for (int i = 0; i < 100; i++) {
        if (can(how)) return 1;
        nap(50);
    }
    return 0;
}

static int code_of(pid_t p) {
    int st = 0;
    while (waitpid(p, &st, 0) == -1 && errno == EINTR) {}
    return WIFEXITED(st) ? WEXITSTATUS(st) : 1000 + WTERMSIG(st);
}

/* 주인은 열린 파일: dup, fork, exec, close */
static void g_own(void) {
    int a = open(F, O_RDWR), b = open(F, O_RDWR);
    ok("LOCK_EX", flock(a, LOCK_EX) == 0);
    ok("a second open in the same process is refused with EWOULDBLOCK", FAILS(flock(b, LOCK_SH | LOCK_NB), EWOULDBLOCK));
    int d = dup(a);
    ok("a dup owns the same lock", flock(d, LOCK_EX | LOCK_NB) == 0);
    close(a);
    ok("closing one of two dups keeps the lock", !can(LOCK_SH));
    pid_t p = fork();
    if (p == 0) _exit(flock(d, LOCK_EX | LOCK_NB) == 0 && flock(b, LOCK_SH | LOCK_NB) == -1 ? 0 : 1);
    ok("a forked child shares the lock", code_of(p) == 0);
    ok("the child's exit does not release it", !can(LOCK_SH));
    p = fork();
    if (p == 0) _exit(flock(d, LOCK_UN) != 0);
    ok("LOCK_UN in the child releases it for both", code_of(p) == 0 && can(LOCK_EX));

    flock(d, LOCK_EX);
    p = fork();
    if (p == 0) {
        execl("/proc/self/exe", "cflock", "hold", (char *)0);
        _exit(9);
    }
    close(d); /* 이제 exec한 자식만 갖고 있어요. */
    ok("the lock survives exec and the parent's close", !can(LOCK_SH));
    kill(p, SIGKILL);
    code_of(p);
    ok("killing the last owner releases it", soon(LOCK_EX));

    p = fork();
    if (p == 0) {
        int c = open(F, O_RDWR | O_CLOEXEC);
        if (flock(c, LOCK_EX)) _exit(9);
        execl("/proc/self/exe", "cflock", "hold", (char *)0);
        _exit(9);
    }
    ok("exec closes an O_CLOEXEC owner and releases the lock", soon(LOCK_EX));
    kill(p, SIGKILL);
    code_of(p);

    /* 하드 링크는 같은 파일, 지우고 새로 만든 것은 다른 파일 */
    flock(b, LOCK_EX);
    link(F, D "/hard");
    int h = open(D "/hard", O_RDONLY);
    ok("a hard link is the same file", FAILS(flock(h, LOCK_SH | LOCK_NB), EWOULDBLOCK));
    close(h);
    unlink(D "/hard");
    unlink(F);
    close(open(F, O_CREAT | O_RDWR, 0644));
    ok("a new file with the same name is another file", can(LOCK_EX));
    close(b);
}

/* 공유 <-> 독점 */
static void g_conv(void) {
    int a = open(F, O_RDWR), b = open(F, O_RDWR);
    ok("LOCK_UN on an unlocked file is 0", flock(a, LOCK_UN) == 0 && flock(a, LOCK_UN | LOCK_NB) == 0);
    ok("two shared locks", flock(a, LOCK_SH) == 0 && flock(b, LOCK_SH) == 0);
    ok("upgrade while another shares: EWOULDBLOCK", FAILS(flock(a, LOCK_EX | LOCK_NB), EWOULDBLOCK));
    ok("the failed upgrade dropped the shared lock (as in Linux)", flock(b, LOCK_EX | LOCK_NB) == 0);
    ok("exclusive keeps shared out", FAILS(flock(a, LOCK_SH | LOCK_NB), EWOULDBLOCK));
    ok("downgrade lets another share", flock(b, LOCK_SH) == 0 && flock(a, LOCK_SH | LOCK_NB) == 0);
    ok("LOCK_UN of one leaves the other's", flock(a, LOCK_UN) == 0 && !can(LOCK_EX) && can(LOCK_SH));
    close(a);
    close(b);
    ok("all closed: free", can(LOCK_EX));
}

/* 어떤 번호를 잠글 수 있나요 */
static void g_fds(void) {
    ok("a closed fd is EBADF", FAILS(flock(77, LOCK_EX | LOCK_NB), EBADF));
    int p = open(F, O_PATH);
    ok("O_PATH: LOCK_SH and LOCK_EX are EBADF", FAILS(flock(p, LOCK_SH | LOCK_NB), EBADF) && FAILS(flock(p, LOCK_EX | LOCK_NB), EBADF));
    ok("O_PATH: LOCK_UN is EBADF too", FAILS(flock(p, LOCK_UN), EBADF));
    ok("a bad op is EINVAL", FAILS(flock(p, 0), EINVAL) && FAILS(flock(p, LOCK_SH | LOCK_EX), EINVAL) && FAILS(flock(p, LOCK_NB), EINVAL));
    close(p);
    int r = open(F, O_RDONLY), w = open(F, O_WRONLY);
    ok("a read-only fd may take LOCK_EX, a write-only fd LOCK_SH", flock(r, LOCK_EX | LOCK_NB) == 0 && flock(r, LOCK_UN) == 0 && flock(w, LOCK_SH | LOCK_NB) == 0);
    flock(w, LOCK_UN);
    ok("only the low 32 bits of op count", syscall(SYS_flock, r, 0x500000000L | LOCK_EX | LOCK_NB) == 0 && !can(LOCK_SH));
    close(r);
    close(w);
    int d1 = open(D, O_RDONLY | O_DIRECTORY), d2 = open(D, O_RDONLY | O_DIRECTORY);
    ok("a directory can be locked", flock(d1, LOCK_EX) == 0 && FAILS(flock(d2, LOCK_SH | LOCK_NB), EWOULDBLOCK));
    close(d1);
    ok("closing the directory releases it", flock(d2, LOCK_SH | LOCK_NB) == 0);
    close(d2);
}

static void tick(int s) { (void)s; shared[0]++; }

/* 0.1초마다 SIGALRM이 오는 자식에서 기다려요. */
static pid_t waiter(int flags) {
    shared[0] = shared[1] = 0;
    pid_t p = fork();
    if (p == 0) {
        struct sigaction sa = {.sa_handler = tick, .sa_flags = flags};
        struct itimerval it = {{0, 100000}, {0, 100000}};
        int fd = open(F, O_RDWR);
        sigaction(SIGALRM, &sa, 0);
        setitimer(ITIMER_REAL, &it, 0);
        shared[1] = 1;
        int r = flock(fd, LOCK_EX);
        _exit(r == 0 ? 0 : errno == EINTR ? 4 : 1);
    }
    return p;
}

/* 막혀서 기다릴 때의 시그널 */
static void g_wait(void) {
    int st, a = open(F, O_RDWR);
    flock(a, LOCK_EX);
    ok("a handler without SA_RESTART: EINTR", code_of(waiter(0)) == 4);

    pid_t p = waiter(SA_RESTART);
    for (int i = 0; i < 600 && shared[0] < 4; i++) nap(50);
    int still = waitpid(p, &st, WNOHANG) == 0;
    flock(a, LOCK_UN);
    ok("SA_RESTART: goes on waiting and gets the lock", still && code_of(p) == 0);

    flock(a, LOCK_EX);
    p = fork();
    if (p == 0) {
        int fd = open(F, O_RDWR);
        shared[1] = 2;
        _exit(flock(fd, LOCK_EX) ? 1 : 0);
    }
    while (shared[1] != 2) nap(10);
    nap(200);
    kill(p, SIGSTOP);
    waitpid(p, &st, WUNTRACED);
    int stopped = WIFSTOPPED(st);
    flock(a, LOCK_UN);
    nap(300);
    ok("a stopped waiter does not take the lock", stopped && can(LOCK_EX));
    kill(p, SIGCONT);
    ok("after SIGCONT it gets the lock", code_of(p) == 0);

    /* 같은 열린 파일을 나눠 가진 채 기다리던 자식이 죽어도, 나중에 잡은 잠금은 닫을 때 풀려야 해요. */
    int b = open(F, O_RDWR);
    flock(a, LOCK_EX);
    shared[1] = 0;
    p = fork();
    if (p == 0) {
        close(a);
        shared[1] = 1;
        _exit(flock(b, LOCK_EX) ? 1 : 0);
    }
    while (shared[1] != 1) nap(10);
    nap(200);
    kill(p, SIGKILL);
    ok("SIGKILL ends a waiter", code_of(p) == 1000 + SIGKILL);
    flock(a, LOCK_UN);
    int got = flock(b, LOCK_EX | LOCK_NB) == 0;
    close(b);
    ok("the killed waiter left nothing behind", got && soon(LOCK_EX));
    close(a);
}

static int tfd;
static void *t_flock(void *arg) {
    (void)arg;
    shared[2] = 1;
    long r = flock(tfd, LOCK_EX);
    shared[3] = r == 0 ? 1 : 2;
    return 0;
}

/* 다른 스레드가 기다리는 사이의 close와 exec */
static void g_thread(void) {
    pthread_t t;
    int a = open(F, O_RDWR);
    flock(a, LOCK_EX);
    shared[2] = shared[3] = 0;
    tfd = open(F, O_RDWR);
    pthread_create(&t, 0, t_flock, 0);
    while (!shared[2]) nap(10);
    nap(200);
    close(tfd); /* 리눅스에서는 계속 기다렸다가 0, Ferrox에서는 EBADF. 어느 쪽이든 잠금은 안 남아야 해요. */
    nap(100);
    flock(a, LOCK_UN);
    pthread_join(t, 0);
    ok("close during another thread's wait: the wait ends and no lock is left", shared[3] && soon(LOCK_EX));

    /* 기다리는 스레드가 있는 채로 exec: 새 프로그램이 같은 번호로 잠그고 끝나면 풀려야 해요. */
    flock(a, LOCK_EX);
    shared[2] = 0;
    pid_t p = fork();
    if (p == 0) {
        close(a);
        tfd = open(F, O_RDWR);
        pthread_create(&t, 0, t_flock, 0);
        while (!shared[2]) nap(10);
        nap(200);
        char num[16];
        snprintf(num, sizeof num, "%d", tfd);
        execl("/proc/self/exe", "cflock", "lockfd", num, (char *)0);
        _exit(9);
    }
    while (!shared[2]) nap(10);
    nap(600);
    flock(a, LOCK_UN);
    ok("exec while a thread waits: the new program can take the lock", code_of(p) == 0);
    ok("and its exit releases it", soon(LOCK_EX));
    close(a);
}

/* ino에 쌓인 사건을 "이름:종류" 꼴로 모아요(M 바꿈, W 닫음). want가 다 나오면 바로, 아니면 끝까지 기다려요. */
static char seen[512];
static int saw(int ino, const char *want, int tries) {
    char buf[4096] __attribute__((aligned(8)));
    seen[0] = 0;
    for (int i = 0; i < tries; i++) {
        ssize_t n;
        while ((n = read(ino, buf, sizeof buf)) > 0) {
            for (char *q = buf; q < buf + n;) {
                struct inotify_event *e = (struct inotify_event *)q;
                char one[64];
                snprintf(one, sizeof one, "%.40s:%s%s ", e->len ? e->name : "", e->mask & IN_MODIFY ? "M" : "", e->mask & IN_CLOSE_WRITE ? "W" : "");
                if (strlen(seen) + strlen(one) < sizeof seen) strcat(seen, one);
                q += sizeof *e + e->len;
            }
        }
        if (want && strstr(seen, want)) return 1;
        nap(50);
    }
    return want == 0 && seen[0] == 0;
}

static int watch(int ino, const char *dir) {
    return inotify_add_watch(ino, dir, IN_MODIFY | IN_CLOSE_WRITE);
}

/* 쓰기와 닫기 알림은 그 파일이 정말 든 디렉터리로만, 누가 닫든 가야 해요. */
static void g_watch(void) {
    int ino = inotify_init1(IN_NONBLOCK | IN_CLOEXEC);
    mkdir(D "/priv", 0700);
    ok("watch a 0700 directory", watch(ino, D "/priv") > 0);
    pid_t p = fork();
    if (p == 0) {
        int fd = open(D "/priv/log", O_CREAT | O_WRONLY, 0600);
        if (setgid(1000) || setuid(1000)) _exit(1);
        _exit(write(fd, "x", 1) != 1 || close(fd));
    }
    ok("a process that gave up root writes and closes: both events arrive", code_of(p) == 0 && saw(ino, "log:M log:W ", 60));
    p = fork();
    if (p == 0) {
        open(D "/priv/log2", O_CREAT | O_WRONLY, 0600);
        if (setgid(1000) || setuid(1000)) _exit(1);
        shared[4] = 1;
        for (;;) pause();
    }
    while (!shared[4]) nap(10);
    kill(p, SIGKILL);
    code_of(p);
    ok("a killed process: IN_CLOSE_WRITE arrives", saw(ino, "log2:W ", 100));

    /* 링크로 열어도 진짜 자리와 진짜 이름 */
    symlink("priv/log", D "/link");
    int fd = open(D "/link", O_WRONLY);
    write(fd, "y", 1);
    close(fd);
    ok("opened through a symlink: the event names the real file", saw(ino, "log:M log:W ", 60));
    close(ino);

    /* 연 뒤에 디렉터리 이름이 바뀌고 그 자리에 딴 디렉터리가 생겼어요. */
    fd = open(D "/priv/log", O_WRONLY);
    rename(D "/priv", D "/moved");
    mkdir(D "/priv", 0777);
    ino = inotify_init1(IN_NONBLOCK | IN_CLOEXEC);
    watch(ino, D "/priv");
    write(fd, "z", 1);
    close(fd);
    ok("another directory at the old path hears nothing", saw(ino, 0, 10));
    fd = open(D "/moved/log", O_WRONLY);
    int same = open(D "/priv/log", O_CREAT | O_WRONLY, 0600); /* 그 자리에 같은 이름의 딴 파일 */
    close(same);
    ok("its own file is reported", saw(ino, "log:W ", 60));
    close(fd);
    ok("a file elsewhere with the same name is not", saw(ino, 0, 10));
    close(ino);

    /* memfd의 이름(/memfd:x)은 "/"에 있는 파일이 아니에요. */
    ino = inotify_init1(IN_NONBLOCK | IN_CLOEXEC);
    watch(ino, "/");
    fd = syscall(SYS_memfd_create, "secret43", 1);
    ok("memfd", fd >= 0 && write(fd, "m", 1) == 1 && close(fd) == 0);
    saw(ino, "secret43", 10);
    ok("a memfd is not reported to a watcher of /", !strstr(seen, "secret43"));
    close(ino);
}

int main(int argc, char **argv) {
    if (argc > 1 && !strcmp(argv[1], "hold")) {
        for (;;) pause();
    }
    if (argc > 2 && !strcmp(argv[1], "lockfd")) {
        /* 부모가 곧 풀어요. 안 풀리면 alarm이 끝내요. */
        alarm(60);
        return flock(atoi(argv[2]), LOCK_EX) != 0;
    }
    if (argc > 2 && !strcmp(argv[1], "trywatch")) {
        int r = inotify_add_watch(inotify_init1(0), argv[2], IN_CREATE);
        printf("trywatch %s\n", r > 0 ? "yes" : strerror(errno));
        return r <= 0;
    }
    static const struct { const char *name; void (*f)(void); } groups[] = {
        {"own", g_own}, {"conv", g_conv}, {"fds", g_fds}, {"wait", g_wait}, {"thread", g_thread}, {"watch", g_watch},
    };
    shared = mmap(0, 4096, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    if (shared == MAP_FAILED) return 1;
    system("rm -rf " D);
    mkdir(D, 0755);
    close(open(F, O_CREAT | O_RDWR, 0644));
    for (unsigned g = 0; g < sizeof groups / sizeof *groups; g++) {
        int run = argc < 2;
        for (int i = 1; i < argc; i++) run |= !strcmp(argv[i], groups[g].name);
        if (run) groups[g].f();
    }
    system("rm -rf " D);
    printf("cflock: %d ok, %d failed\n", good, bad);
    return bad != 0;
}
