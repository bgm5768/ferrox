/* csecfix: 권한 확인과 큰 값 검사 시험 (41단계 뒤의 보강)
 *
 *   csecfix            모두
 *   csecfix 이름 ...   그 묶음만: fd map native range value signal elf script trap thread
 *                      session nproc buffer setid proc limits time listen daily
 *
 * root로 실행해요. 권한 묶음은 uid 1000인 자식에서 봐요. 진짜 리눅스에서도 돌아요(native는 건너뛰어요). */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <poll.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/mount.h>
#include <sys/msg.h>
#include <sys/prctl.h>
#include <sys/resource.h>
#include <sys/select.h>
#include <sys/shm.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/timerfd.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define FAILS(call, e) ((call) == -1 && errno == (e))
static int good, bad;

static void ok(const char *name, int yes) {
    if (yes) good++; else bad++;
    printf("%s %s%s%s\n", yes ? "ok" : "FAIL", name, yes ? "" : " errno ", yes ? "" : strerror(errno));
    fflush(stdout);
    errno = 0;
}

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

/* f를 자식에서 돌려요. uid가 0이 아니면 그 사용자로. 맞은 수와 틀린 수는 파이프로 받아요. */
static void as_user(int uid, void (*f)(void)) {
    int p[2], n[2] = {0, 1};
    fflush(stdout);
    if (pipe(p)) return;
    pid_t c = fork();
    if (c == 0) {
        good = bad = 0;
        if (uid && (setgid(uid) || setuid(uid))) _exit(1);
        f();
        n[0] = good;
        n[1] = bad;
        write(p[1], n, sizeof n);
        _exit(0);
    }
    close(p[1]);
    if (read(p[0], n, sizeof n) != sizeof n) { n[0] = 0; n[1] = 1; printf("FAIL child ended early\n"); }
    close(p[0]);
    waitpid(c, NULL, 0);
    good += n[0];
    bad += n[1];
}

/* f를 자식에서 돌리고 기다린 상태를 줘요. secs초 안에 안 끝나면 -1. */
static int in_child(void (*f)(void), int secs) {
    int st;
    fflush(stdout);
    pid_t c = fork();
    if (c == 0) { f(); _exit(0); }
    for (int i = 0; i < secs * 100; i++) {
        if (waitpid(c, &st, WNOHANG) == c) return st;
        usleep(10000);
    }
    kill(c, SIGKILL);
    waitpid(c, &st, 0);
    return -1;
}
static int faulted(int st) { return st != -1 && (WIFSIGNALED(st) || WEXITSTATUS(st) >= 128); }

/* ---- 파일 번호 ---- */
/* (46단계) /proc/self/maps: 스택과 실행 파일의 코드가 맞는 권한으로 나오나요 */
static void maps_self(void) {
    FILE *f = fopen("/proc/self/maps", "r");
    char line[512], perm[8];
    unsigned long a, b, here = (unsigned long)&perm, code = (unsigned long)&maps_self;
    int stack = 0, text = 0, order = 1;
    unsigned long last = 0;
    while (f && fgets(line, sizeof line, f)) {
        if (sscanf(line, "%lx-%lx %7s", &a, &b, perm) != 3 || a >= b || a < last) order = 0;
        last = b;
        if (a <= here && here < b) stack = !strcmp(perm, "rw-p") && strstr(line, "[stack]");
        if (a <= code && code < b) text = !strcmp(perm, "r-xp") && strstr(line, "csecfix");
    }
    if (f) fclose(f);
    ok("maps_self", f && order && stack && text);
}

static void fd_user(void) {
    char b[16], link[64];
    struct iovec v = {b, 1};
    int w = open("/tmp/csecfix.w", O_WRONLY | O_CREAT | O_TRUNC, 0600);
    write(w, "hello", 5);
    lseek(w, 0, SEEK_SET);
    ok("wronly_read", FAILS(read(w, b, 1), EBADF) && FAILS(pread(w, b, 1, 0), EBADF) && FAILS(readv(w, &v, 1), EBADF));
    ok("wronly_map", mmap(NULL, 4096, PROT_READ, MAP_PRIVATE, w, 0) == MAP_FAILED && errno == EACCES);
    ok("wronly_getfl", (fcntl(w, F_GETFL) & O_ACCMODE) == O_WRONLY);
    int out = open("/tmp/csecfix.o", O_RDWR | O_CREAT | O_TRUNC, 0600);
    ok("wronly_copy_from", FAILS(copy_file_range(w, NULL, out, NULL, 5, 0), EBADF));
    ok("wronly_writes", pwrite(w, "J", 1, 0) == 1);
    int r = open("/tmp/csecfix.w", O_RDWR);
    ok("rdwr_reads", read(r, b, 5) == 5 && !memcmp(b, "Jello", 5));

    int p = open("/tmp/csecfix.w", O_PATH);
    ok("path_read", p >= 0 && FAILS(read(p, b, 1), EBADF) && FAILS(pread(p, b, 1, 0), EBADF));
    ok("path_map", mmap(NULL, 4096, PROT_READ, MAP_PRIVATE, p, 0) == MAP_FAILED && errno == EBADF);
    ok("path_getfl", (fcntl(p, F_GETFL) & O_PATH) != 0);
    snprintf(link, sizeof link, "/proc/self/fd/%d", p);
    int again = open(link, O_RDONLY);
    ok("path_reopen", again >= 0 && read(again, b, 5) == 5);
    ok("path_not_dir", open("/tmp/csecfix.w", O_PATH | O_DIRECTORY) == -1 && errno == ENOTDIR);
    maps_self();
    int d = open("/tmp", O_PATH | O_DIRECTORY);
    ok("path_getdents", FAILS(syscall(SYS_getdents64, d, b, sizeof b), EBADF));
    int s = open("/etc/shadow", O_PATH);
    snprintf(link, sizeof link, "/proc/self/fd/%d", s);
    ok("path_of_private_file", s >= 0 && FAILS(read(s, b, 1), EBADF) && FAILS(open(link, O_RDONLY), EACCES));
    unlink("/tmp/csecfix.o");
    unlink("/tmp/csecfix.w");
}

static pid_t peer[2];
static void peer_user(void) {
    char path[64];
    snprintf(path, sizeof path, "/proc/%d/fd/50", peer[0]);
    int fd = open(path, O_RDONLY);
    ok("peer_same_user", fd >= 0);
    snprintf(path, sizeof path, "/proc/%d/fd/50", peer[1]);
    ok("peer_other_ids", FAILS(open(path, O_RDONLY), EACCES));
}

static void t_fd(void) {
    as_user(1000, fd_user);
    int f = open("/etc/passwd", O_RDONLY);
    int p[2];
    pipe(p);
    for (int i = 0; i < 2; i++) {
        fflush(stdout);
        peer[i] = fork();
        if (peer[i] == 0) {
            dup2(f, 50);
            /* 하나는 모두 1000, 하나는 저장된 번호만 root */
            if (i == 0) { setgid(1000); setuid(1000); } else { setresgid(1000, 1000, 1000); setresuid(1000, 1000, 0); }
#ifdef __linux__
            syscall(SYS_prctl, 4, 1, 0, 0, 0); /* 리눅스: 다시 dumpable로 */
#endif
            write(p[1], "x", 1);
            pause();
            _exit(0);
        }
    }
    char b[2];
    for (int n = 0; n < 2;) n += read(p[0], b, 1);
    as_user(1000, peer_user);
    for (int i = 0; i < 2; i++) { kill(peer[i], SIGKILL); waitpid(peer[i], NULL, 0); }
    close(f);
}

/* ---- 공유 매핑 ---- */
static int shm_id;
static void map_user(void) {
    int fd = open("/tmp/csecfix.ro", O_RDONLY);
    char *m = mmap(NULL, 4096, PROT_READ, MAP_SHARED, fd, 0);
    ok("shared_ro_map", m != MAP_FAILED && m[0] == 'r');
    ok("shared_ro_stays_ro", FAILS(mprotect(m, 4096, PROT_READ | PROT_WRITE), EACCES));
    ok("shared_ro_other_changes", mprotect(m, 4096, PROT_NONE) == 0 && mprotect(m, 4096, PROT_READ) == 0 && m[0] == 'r');
    m = mmap(NULL, 4096, PROT_READ, MAP_PRIVATE, fd, 0);
    ok("private_becomes_rw", mprotect(m, 4096, PROT_READ | PROT_WRITE) == 0 && (m[0] = 'x'));
    char *s = shmat(shm_id, NULL, SHM_RDONLY);
    ok("shm_ro_stays_ro", s != (char *)-1 && FAILS(mprotect(s, 4096, PROT_READ | PROT_WRITE), EACCES));
}

static void t_map(void) {
    int fd = open("/tmp/csecfix.ro", O_RDWR | O_CREAT | O_TRUNC, 0644);
    write(fd, "root", 4);
    shm_id = shmget(IPC_PRIVATE, 4096, IPC_CREAT | 0644);
    as_user(1000, map_user);
    char *m = mmap(NULL, 4096, PROT_READ, MAP_SHARED, fd, 0);
    ok("shared_rw_fd_becomes_rw", mprotect(m, 4096, PROT_READ | PROT_WRITE) == 0 && (m[0] = 'R'));
    char b;
    ok("shared_rw_reaches_file", pread(fd, &b, 1, 0) == 1 && b == 'R');
    shmctl(shm_id, IPC_RMID, NULL);
    close(fd);
    unlink("/tmp/csecfix.ro");
}

/* ---- 우리 OS 방식 입구 ---- */
static long native(long n, long a, long b, long c) {
    long r;
    __asm__ volatile("mov $0, %%r10; int $0x80" : "=a"(r) : "a"(n), "D"(a), "S"(b), "d"(c) : "memory", "rcx", "r8", "r9", "r10", "r11");
    return r;
}
static void native_user(void) {
    static char buf[4096];
    ok("native_open", native(3, (long)"/etc/shadow", 11, 0) == -EACCES);
    ok("native_list", native(5, (long)"/tmp/csecfix.d", 14, (long)buf) == -EACCES);
    ok("native_format", native(21, 0, 0, 0) == -EPERM);
    ok("native_net_config", native(24, 99, 0, 0) == -EPERM);
    int fd = open("/tmp/csecfix.n", O_WRONLY | O_CREAT, 0600);
    write(fd, "abc", 3);
    lseek(fd, 0, SEEK_SET);
    ok("native_read_wronly", native(2, fd, (long)buf, 1) == -EBADF);
    unlink("/tmp/csecfix.n");
}
static void t_native(void) {
    if (access("/bin/svd", F_OK)) return;
    mkdir("/tmp/csecfix.d", 0700);
    as_user(1000, native_user);
    rmdir("/tmp/csecfix.d");
}

/* ---- 아주 긴 범위 ---- */
static void range_user(void) {
    double t = now();
    /* 프로그램(0x400000 근처)과 스택 사이의 빈 곳. Ferrox의 사용자 주소는 1 TiB까지예요. */
    char *at = (char *)(1ul << 33);
    int a = munmap(at, 1ul << 39);
    int b = mprotect(at, 1ul << 39, PROT_READ);
    int e = errno;
    double took = now() - t;
    printf("     long ranges: %.3f s\n", took);
    errno = e;
    ok("long_munmap", a == 0 && took < 3);
    ok("long_mprotect", (b == 0 || e == ENOMEM) && took < 3);
    int fd = open("/bin/csecfix", O_RDONLY);
    t = now();
    char *m = mmap(NULL, 1ul << 38, PROT_READ, MAP_PRIVATE, fd, 0);
    took = now() - t;
    printf("     long file map: %.3f s\n", took);
    ok("long_file_map", took < 3 && (m == MAP_FAILED || m[1] == 'E'));
    if (m != MAP_FAILED) munmap(m, 1ul << 38);
    char *p = mmap(NULL, 8192, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    p[0] = p[4096] = 1;
    ok("near_pages_still_work", munmap(p, 4096) == 0 && p[4096] == 1 && mprotect(p + 4096, 4096, PROT_READ) == 0 && p[4096] == 1);
}
static void t_range(void) { as_user(1000, range_user); }

/* ---- 큰 값 ---- */
static void value_user(void) {
    char *end = (char *)-1, b[64] = {0};
    long big = 0x7fffffffffffffffL;
    ok("string_at_end", FAILS(open(end, O_RDONLY), EFAULT) && FAILS(open((char *)-4096, O_RDONLY), EFAULT) && FAILS(stat(end, (void *)b), EFAULT));
    ok("map_len", mmap(NULL, -1ul, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0) == MAP_FAILED && mmap(NULL, -4096ul, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0) == MAP_FAILED);
    ok("map_other_len", munmap((void *)0x10000000, -1ul) == -1 && mprotect((void *)0x10000000, -1ul, PROT_READ) <= 0);
    int fd = open("/tmp/csecfix.v", O_RDWR | O_CREAT, 0600);
    ok("map_offset", syscall(SYS_mmap, 0L, 8192L, PROT_READ, MAP_PRIVATE, fd, -4096L) == -1);
    int far = lseek(fd, big, SEEK_SET) == big; /* 진짜 리눅스는 파일 시스템의 한도에서 막아요 */
    ok("offset_end", read(fd, b, 16) <= 0 && (!far || write(fd, b, 16) == -1) && pread(fd, b, 16, big) <= 0 && pwrite(fd, b, 16, big) == -1);
    int out = open("/tmp/csecfix.v2", O_RDWR | O_CREAT, 0600);
    lseek(fd, 100, SEEK_SET);
    ok("copy_len", syscall(SYS_copy_file_range, fd, 0L, fd, 0L, -1ul, 0) <= 0 && syscall(SYS_copy_file_range, fd, 0L, out, 0L, -1ul, 0) <= 0);
    struct itimerval it = {{big, big}, {big, big}}, off = {{0, 0}, {0, 0}};
    ok("itimer_usec", syscall(SYS_setitimer, 0, &it, 0L) == -1);
    it.it_value.tv_usec = it.it_interval.tv_usec = 999999;
    int r = syscall(SYS_setitimer, 0, &it, 0L);
    ok("itimer_sec", r == 0 && syscall(SYS_getitimer, 0, &it) == 0 && syscall(SYS_setitimer, 0, &off, 0L) == 0);
    struct timespec ts = {big, 999999999}, no = {big, big};
    sigset_t set;
    sigemptyset(&set);
    sigaddset(&set, SIGUSR1);
    sigprocmask(SIG_BLOCK, &set, NULL);
    raise(SIGUSR1);
    ok("sigtimedwait", syscall(SYS_rt_sigtimedwait, &set, 0L, &ts, 8L) == SIGUSR1);
    raise(SIGUSR1);
    long got = syscall(SYS_rt_sigtimedwait, &set, 0L, &no, 8L);
    ok("sigtimedwait_nsec", got == SIGUSR1 || got == -1);
    uint32_t word = 1;
    ok("futex_wait", FAILS(syscall(SYS_futex, &word, 0, 2, &ts, 0L, 0), EAGAIN) && FAILS(syscall(SYS_futex, &word, 9, 2, &ts, 0L, -1), EAGAIN));
    pid_t c = fork();
    if (c == 0) { nanosleep(&ts, NULL); _exit(0); }
    usleep(50000);
    kill(c, SIGKILL);
    waitpid(c, NULL, 0);
    c = fork();
    if (c == 0) { syscall(SYS_futex, &word, 0, 1, &ts, 0L, 0); _exit(0); }
    usleep(50000);
    kill(c, SIGKILL);
    ok("long_sleep", waitpid(c, NULL, 0) == c);
    int tfd = timerfd_create(CLOCK_MONOTONIC, TFD_NONBLOCK);
    struct itimerspec its = {{big, 1}, {big, 1}}, tiny = {{0, 1}, {0, 1}}, cur;
    uint64_t n = 0;
    int t1 = timerfd_settime(tfd, 0, &its, NULL) == 0 && timerfd_gettime(tfd, &cur) == 0 && read(tfd, &n, 8) == -1;
    int t2 = timerfd_settime(tfd, TFD_TIMER_ABSTIME, &its, NULL) == 0 && timerfd_settime(tfd, 0, &tiny, NULL) == 0;
    usleep(30000);
    ok("timerfd", t1 && t2 && read(tfd, &n, 8) == 8 && n > 0);
    struct timeval tv = {0, 0}, huge = {big, big};
    fd_set none;
    FD_ZERO(&none);
    ok("select_zero", select(0, &none, NULL, NULL, &tv) == 0);
    int pp[2];
    pipe(pp);
    write(pp[1], "x", 1);
    fd_set rd;
    FD_ZERO(&rd);
    FD_SET(pp[0], &rd);
    r = syscall(SYS_select, pp[0] + 1, &rd, 0L, 0L, &huge);
    ok("select_long", r == 1 || (r == -1 && errno == EINVAL));
    int s = socket(AF_INET, SOCK_DGRAM, 0);
    struct sockaddr_in any = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    bind(s, (void *)&any, sizeof any);
    socklen_t al = sizeof any;
    getsockname(s, (void *)&any, &al);
    huge.tv_usec = 999999;
    setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &huge, sizeof huge);
    sendto(s, "hi", 2, 0, (void *)&any, sizeof any);
    ok("socket_timeout", recv(s, b, 2, 0) == 2);
    struct timeval ut[2] = {{1, big}, {1, big}};
    ok("utimes_usec", FAILS(syscall(SYS_utimes, "/tmp/csecfix.v", ut), EINVAL));
    ok("clone_tls", FAILS(syscall(SYS_clone, 0x80000 | SIGCHLD, 0L, 0L, 0L, 1L << 47), EPERM));
    unlink("/tmp/csecfix.v");
    unlink("/tmp/csecfix.v2");
}
static void t_value(void) { as_user(1000, value_user); }

/* ---- 시그널 프레임 ---- */
static void nothing(int sig) { (void)sig; }
static void bad_sp(void) {
    signal(SIGUSR1, nothing);
    long pid = getpid();
    /* 스택이 거의 0인 채로 시그널을 받아요. */
    __asm__ volatile("mov $136, %%rsp; syscall" : : "a"((long)SYS_kill), "D"(pid), "S"((long)SIGUSR1) : "rcx", "r11", "memory");
    _exit(1);
}
static void bad_alt(void) {
    stack_t st = {.ss_sp = (void *)-4096, .ss_size = 1 << 20};
    struct sigaction sa = {.sa_handler = nothing, .sa_flags = SA_ONSTACK};
    sigaltstack(&st, NULL);
    sigaction(SIGUSR1, &sa, NULL);
    raise(SIGUSR1);
    _exit(0);
}
static void bad_handler(void) {
    struct sigaction sa = {.sa_handler = (void (*)(int))(1ul << 47)};
    sigaction(SIGUSR1, &sa, NULL);
    raise(SIGUSR1);
    _exit(0);
}
static void t_signal(void) {
    ok("frame_low_stack", faulted(in_child(bad_sp, 5)));
    int st = in_child(bad_alt, 5);
    ok("frame_alt_stack", st != -1 && (faulted(st) || WEXITSTATUS(st) == 0));
    ok("frame_handler_address", faulted(in_child(bad_handler, 5)));
}

/* ---- 실행 파일 ---- */
static int run_elf(const unsigned char *h, size_t n) {
    int fd = open("/tmp/csecfix.elf", O_WRONLY | O_CREAT | O_TRUNC, 0755);
    write(fd, h, n);
    close(fd);
    fflush(stdout);
    pid_t c = fork();
    if (c == 0) {
        execl("/tmp/csecfix.elf", "x", NULL);
        _exit(7);
    }
    int st;
    waitpid(c, &st, 0);
    return (WIFEXITED(st) && WEXITSTATUS(st) == 7) || WIFSIGNALED(st) || WEXITSTATUS(st) >= 128;
}
static void put(unsigned char *p, uint64_t v, int n) { memcpy(p, &v, n); }
static void elf_user(void) {
    static unsigned char h[512];
    static const struct { const char *name; int at; uint64_t v; } odd[] = {
        {"elf_table_offset", 32, -8ul}, {"elf_table_far", 32, 480},
        {"elf_file_offset", 64 + 8, -1ul}, {"elf_address", 64 + 16, -4096ul},
        {"elf_file_size", 64 + 32, -1ul}, {"elf_memory_size", 64 + 40, -1ul},
        {"elf_entry", 24, 1ul << 47},
    };
    for (unsigned i = 0; i < sizeof odd / sizeof *odd; i++) {
        for (int interp = 0; interp < 2; interp++) {
            memset(h, 0, sizeof h);
            memcpy(h, "\177ELF\2\1\1", 7);
            put(h + 16, 2, 2); put(h + 18, 62, 2); put(h + 20, 1, 4);
            put(h + 24, 0x400000, 8); put(h + 32, 64, 8);
            put(h + 52, 64, 2); put(h + 54, 56, 2); put(h + 56, 1, 2);
            unsigned char *p = h + 64;
            put(p, interp ? 3 : 1, 4); put(p + 4, 5, 4);
            put(p + 16, 0x400000, 8); put(p + 32, 128, 8); put(p + 40, 128, 8); put(p + 48, 4096, 8);
            put(h + odd[i].at, odd[i].v, 8);
            char name[64];
            snprintf(name, sizeof name, "%s%s", odd[i].name, interp ? "_interp" : "");
            ok(name, run_elf(h, sizeof h));
        }
    }
    unlink("/tmp/csecfix.elf");
}
static void t_elf(void) { as_user(1000, elf_user); }

/* ---- 스크립트의 setuid 비트 ---- */
static void script_user(void) {
    int st;
    fflush(stdout);
    pid_t c = fork();
    if (c == 0) { execl("/tmp/csecfix.sh", "/tmp/csecfix.sh", NULL); _exit(99); }
    waitpid(c, &st, 0);
    ok("script_ids", WIFEXITED(st) && WEXITSTATUS(st) == 42);
}
static void t_script(void) {
    char self[256], line[300];
    ssize_t n = readlink("/proc/self/exe", self, sizeof self - 1);
    self[n > 0 ? n : 0] = 0;
    int fd = open("/tmp/csecfix.sh", O_WRONLY | O_CREAT | O_TRUNC, 0755);
    snprintf(line, sizeof line, "#!%s script-ids\n", self);
    write(fd, line, strlen(line));
    close(fd);
    chmod("/tmp/csecfix.sh", 06755);
    as_user(1000, script_user);
    unlink("/tmp/csecfix.sh");
}

/* ---- 드문 CPU 예외 ---- */
static void sse_div(void) {
    unsigned csr = 0x1d80; /* 0으로 나누기만 알려 줘요 */
    volatile double a = 1, z = 0;
    __asm__ volatile("ldmxcsr %0" : : "m"(csr));
    a = a / z;
    _exit(a > 0 ? 0 : 1);
}
static void x87_div(void) {
    unsigned short cw = 0x37b;
    __asm__ volatile("fldcw %0; fld1; fldz; fdivrp; fwait" : : "m"(cw));
    _exit(0);
}
static void one_step(void) {
    __asm__ volatile("pushfq; orq $0x100, (%%rsp); popfq; nop; nop" : : : "memory", "cc");
    long r;
    __asm__ volatile("syscall" : "=a"(r) : "a"((long)SYS_getpid) : "rcx", "r11", "memory");
    _exit(0);
}
static void odd_stack(void) {
    __asm__ volatile("mov %0, %%rsp; push %%rax" : : "r"(1ul << 47));
    _exit(0);
}
static void t_trap(void) {
    ok("sse_divide", in_child(sse_div, 5) != -1); /* QEMU TCG는 이 예외를 안 내요 */
    ok("x87_divide", faulted(in_child(x87_div, 5)));
    ok("one_step", faulted(in_child(one_step, 5)));
    ok("odd_stack", faulted(in_child(odd_stack, 5)));
}

/* ---- 스레드를 만드는 중에 끝나기 ---- */
static void *idle(void *a) { return a; }
static void maker(void) {
    for (;;) {
        pthread_t t;
        if (!pthread_create(&t, NULL, idle, NULL)) pthread_detach(t);
    }
}
static void t_thread(void) {
    int stuck = 0, rounds = 0;
    double end = now() + 8;
    while (now() < end && !stuck) {
        fflush(stdout);
        pid_t c = fork();
        if (c == 0) {
            pthread_t t;
            pthread_create(&t, NULL, (void *(*)(void *))maker, NULL);
            maker();
        }
        usleep(3000 + rounds % 7 * 1500);
        kill(c, SIGKILL);
        int done = 0;
        for (int i = 0; i < 300 && !done; i++) {
            done = waitpid(c, NULL, WNOHANG) == c;
            if (!done) usleep(10000);
        }
        stuck = !done;
        rounds++;
    }
    printf("     %d rounds\n", rounds);
    ok("kill_while_making_threads", !stuck);
}

/* ---- (46단계) 세션, 그룹, 터미널 ---- */
static int code_of(pid_t c) {
    int st;
    return waitpid(c, &st, 0) == c && WIFEXITED(st) ? WEXITSTATUS(st) : -1;
}
static pid_t sleeper(int own_group) {
    pid_t c = fork();
    if (c == 0) {
        if (own_group) setpgid(0, 0);
        pause();
        _exit(0);
    }
    if (own_group) setpgid(c, c);
    return c;
}
static void drop_child(pid_t c) { kill(c, SIGKILL); waitpid(c, NULL, 0); }

static void session_body(void) {
    pid_t old = getpgrp(); /* 세션을 만들기 전의 그룹: 다른 세션의 것이에요 */
    pid_t c = fork();
    if (c) { good += code_of(c) == 0 ? 0 : 1000; return; }
    good = bad = 0;
    ok("setsid", setsid() == getpid());
    ok("leader_cannot_move", FAILS(setpgid(0, old), EPERM) && FAILS(setpgid(0, 0), EPERM) && FAILS(setsid(), EPERM));
    pid_t a = sleeper(1), b = sleeper(0);
    ok("join_group", setpgid(b, a) == 0 && getpgid(b) == a);
    ok("join_missing_group", FAILS(setpgid(b, 0x7ffffff0), EPERM));
    ok("join_other_session", FAILS(setpgid(b, old), EPERM));
    ok("setpgid_negative", FAILS(setpgid(b, -1), EINVAL));
    /* 그룹의 첫 프로세스가 끝나도 거두기 전에는 그 그룹에 들어갈 수 있어요(true | cat) */
    pid_t z = fork();
    if (z == 0) { setpgid(0, 0); _exit(0); }
    siginfo_t si;
    waitid(P_PID, z, &si, WEXITED | WNOWAIT);
    ok("join_zombie_group", setpgid(b, z) == 0 && getpgid(b) == z);
    /* exec한 자식은 못 옮겨요 */
    int p[2];
    pipe2(p, O_CLOEXEC);
    pid_t e = fork();
    if (e == 0) { execl("/proc/self/exe", "csecfix", "pause", NULL); _exit(9); }
    close(p[1]);
    char ch;
    read(p[0], &ch, 1);
    ok("execed_child", FAILS(setpgid(e, a), EACCES));
    /* 터미널의 앞쪽 그룹 */
    int m = posix_openpt(O_RDWR | O_NOCTTY);
    grantpt(m);
    unlockpt(m);
    int t = open(ptsname(m), O_RDWR | O_NOCTTY);
    ok("front_without_ctty", FAILS(tcsetpgrp(t, a), ENOTTY) && FAILS(tcsetpgrp(m, a), ENOTTY));
    signal(SIGTTOU, SIG_IGN); /* 뒤쪽에서 앞쪽 그룹을 바꿔도 멈추지 않게 */
    ok("take_ctty", ioctl(t, TIOCSCTTY, 0) == 0 && tcgetpgrp(t) == getpid());
    ok("front_own_session", tcsetpgrp(t, a) == 0 && tcgetpgrp(t) == a);
    ok("front_other_session", FAILS(tcsetpgrp(t, old), EPERM) && tcgetpgrp(t) == a);
    ok("front_missing", FAILS(tcsetpgrp(t, 0x7ffffff0), ESRCH));
    drop_child(a);
    drop_child(b);
    drop_child(z);
    drop_child(e);
    printf("     session: %d ok, %d fail\n", good, bad);
    fflush(stdout);
    signal(SIGHUP, SIG_IGN);
    _exit(bad ? 1 : 0);
}
static void t_session(void) {
    int before = good;
    session_body();
    if (good != before) { good = before; ok("session", 0); } else ok("session", 1);
    /* 거두지 않은 자식이 많아도 모두 제 종료 코드를 알려 줘요 */
    pid_t c[150];
    int right = 0;
    for (int i = 0; i < 150; i++) {
        c[i] = fork();
        if (c[i] == 0) _exit(i % 100);
    }
    usleep(100000);
    for (int i = 0; i < 150; i++) right += code_of(c[i]) == i % 100;
    ok("many_zombies", right == 150);
}

/* ---- (46단계) RLIMIT_NPROC ---- */
static void nproc_user(void) {
    struct rlimit r = {4, 4};
    ok("nproc_set", setrlimit(RLIMIT_NPROC, &r) == 0);
    pid_t c[8];
    int n = 0;
    while (n < 8 && (c[n] = fork()) >= 0) {
        if (c[n] == 0) _exit(0);
        n++;
    }
    ok("nproc_counts_zombies", n == 3 && errno == EAGAIN);
    pthread_t t;
    ok("nproc_counts_threads", pthread_create(&t, NULL, (void *(*)(void *))pause, NULL) == EAGAIN);
    while (n > 0) waitpid(c[--n], NULL, 0);
    ok("nproc_room_again", pthread_create(&t, NULL, (void *(*)(void *))pause, NULL) == 0);
}
static void t_nproc(void) { as_user(4321, nproc_user); }

/* ---- (46단계) 기다리는 동안 버퍼가 바뀌기 ---- */
static int bp[2];
static char *bbuf;
static volatile long bgot = -2;
static void *reader(void *a) {
    (void)a;
    bgot = read(bp[0], bbuf, 4096);
    return NULL;
}
static void start_reader(pthread_t *t) {
    pipe(bp);
    bbuf = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    bbuf[0] = 'p';
    pthread_create(t, NULL, reader, NULL);
    usleep(50000);
}
static void buffer_fork(void) {
    pthread_t t;
    int back[2];
    char seen;
    start_reader(&t);
    pipe(back);
    pid_t c = fork();
    if (c == 0) { /* 자식의 사본은 그대로여야 해요 */
        usleep(200000);
        write(back[1], bbuf, 1);
        _exit(0);
    }
    write(bp[1], "new", 3);
    pthread_join(t, NULL);
    read(back[0], &seen, 1);
    waitpid(c, NULL, 0);
    _exit(bgot == 3 && !memcmp(bbuf, "new", 3) && seen == 'p' ? 0 : 1);
}
static void buffer_unmap(void) {
    pthread_t t;
    start_reader(&t);
    munmap(bbuf, 4096);
    write(bp[1], "new", 3);
    pthread_join(t, NULL);
    _exit(0);
}
static void buffer_protect(void) {
    pthread_t t;
    start_reader(&t);
    mprotect(bbuf, 4096, PROT_READ);
    write(bp[1], "new", 3);
    pthread_join(t, NULL);
    _exit(0);
}
static void buffer_user(void) {
    int st = in_child(buffer_fork, 10);
    ok("read_across_fork", st != -1 && WIFEXITED(st) && WEXITSTATUS(st) == 0);
    /* 리눅스는 EFAULT, Ferrox는 그 프로세스를 끝내요. 어느 쪽이든 나머지는 그대로 돌아요. */
    ok("read_across_munmap", in_child(buffer_unmap, 10) != -1);
    ok("read_across_mprotect", in_child(buffer_protect, 10) != -1);
}
static void t_buffer(void) { as_user(1000, buffer_user); }

/* ---- (46단계) setuid 비트 ---- */
static int run_ids(const char *path) {
    fflush(stdout);
    pid_t c = fork();
    if (c == 0) { execl(path, path, "ids", NULL); _exit(99); }
    return code_of(c);
}
static mode_t mode_of(const char *p) {
    struct stat s;
    return stat(p, &s) ? 0 : s.st_mode & 07777;
}
static void setid_user(void) {
    int fd = open("/tmp/csecfix.s1", O_WRONLY);
    ok("write_clears_setid", mode_of("/tmp/csecfix.s1") == 06777 && write(fd, "x", 1) == 1 && mode_of("/tmp/csecfix.s1") == 0777);
    ok("truncate_clears_setid", truncate("/tmp/csecfix.s2", 0) == 0 && mode_of("/tmp/csecfix.s2") == 0777);
    fd = open("/tmp/csecfix.s4", O_WRONLY | O_CREAT, 0600);
    ok("owner_chmod_keeps", write(fd, "x", 1) == 1 && fchmod(fd, 04700) == 0 && mode_of("/tmp/csecfix.s4") == 04700);
    ok("chown_clears_setid", fchown(fd, -1, 1000) == 0 && mode_of("/tmp/csecfix.s4") == 0700);
    unlink("/tmp/csecfix.s4");
    ok("setuid_runs", run_ids("/tmp/csecfix.s3") == 40);
    if (!access("/tmp/csecfix.m/s", F_OK)) {
        ok("nosuid_mount", run_ids("/tmp/csecfix.m/s") == 43);
        ok("nosuid_shown", system("grep -q '/tmp/csecfix.m tmpfs rw,nosuid' /proc/mounts") == 0);
    } else printf("     nosuid mount: skipped\n");
}
static void copy_self(const char *to, mode_t mode) {
    static char b[65536];
    ssize_t n;
    int in = open("/proc/self/exe", O_RDONLY), out = open(to, O_WRONLY | O_CREAT | O_TRUNC, 0700);
    while ((n = read(in, b, sizeof b)) > 0) write(out, b, n);
    close(in);
    close(out);
    chmod(to, mode);
}
static void t_setid(void) {
    umask(022);
    copy_self("/tmp/csecfix.s1", 06777);
    copy_self("/tmp/csecfix.s2", 06777);
    copy_self("/tmp/csecfix.s3", 04755);
    mkdir("/tmp/csecfix.m", 0755);
    int on = mount("tmpfs", "/tmp/csecfix.m", "tmpfs", MS_NOSUID, "mode=755") == 0;
    if (on) copy_self("/tmp/csecfix.m/s", 04755);
    as_user(1000, setid_user);
    if (on) umount("/tmp/csecfix.m");
    rmdir("/tmp/csecfix.m");
    unlink("/tmp/csecfix.s1");
    unlink("/tmp/csecfix.s2");
    unlink("/tmp/csecfix.s3");
}

/* ---- (46단계) 다른 프로세스의 /proc ---- */
static pid_t proc_pid;
static void proc_user(void) {
    char p[64], b[256];
    static const char *const links[] = {"exe", "cwd", "root"}, *const names[] = {"proc_exe", "proc_cwd", "proc_root"};
    prctl(PR_SET_DUMPABLE, 1); /* 사용자를 바꾼 뒤라 자기 /proc 파일이 root 것이에요 */
    for (int i = 0; i < 3; i++) {
        snprintf(p, sizeof p, "/proc/%d/%s", proc_pid, links[i]);
        ok(names[i], FAILS(readlink(p, b, sizeof b), EACCES));
    }
    snprintf(p, sizeof p, "/proc/%d/fd", proc_pid);
    ok("proc_fd_list", FAILS(open(p, O_RDONLY | O_DIRECTORY), EACCES));
    ok("proc_own_exe", readlink("/proc/self/exe", b, sizeof b) > 0 && readlink("/proc/self/cwd", b, sizeof b) > 0);
    ok("proc_missing", FAILS(readlink("/proc/99999999/exe", b, sizeof b), ENOENT));
    pid_t c = sleeper(0);
    snprintf(p, sizeof p, "/proc/%d/comm", c);
    int fd = open(p, O_WRONLY);
    ok("proc_comm_other", fd >= 0 && FAILS(write(fd, "zz", 2), EINVAL));
    fd = open("/proc/self/comm", O_WRONLY);
    ok("proc_comm_own", write(fd, "mine", 4) == 4 && pread(open("/proc/self/comm", O_RDONLY), b, 5, 0) == 5 && !memcmp(b, "mine\n", 5));
    drop_child(c);
}
static void t_proc(void) {
    proc_pid = sleeper(0);
    as_user(1000, proc_user);
    drop_child(proc_pid);
}

/* ---- (46단계) 소켓, epoll, 줄의 한도 ---- */
static int send_fd(int s, int fd, int flags) {
    char c = 'x', ctl[CMSG_SPACE(sizeof(int))] = {0};
    struct iovec v = {&c, 1};
    struct msghdr m = {.msg_iov = &v, .msg_iovlen = 1, .msg_control = ctl, .msg_controllen = sizeof ctl};
    struct cmsghdr *h = CMSG_FIRSTHDR(&m);
    h->cmsg_level = SOL_SOCKET;
    h->cmsg_type = SCM_RIGHTS;
    h->cmsg_len = CMSG_LEN(sizeof(int));
    memcpy(CMSG_DATA(h), &fd, sizeof fd);
    return sendmsg(s, &m, flags);
}
static void limits_user(void) {
    char b[16];
    int s[2];
    socketpair(AF_UNIX, SOCK_STREAM, 0, s);
    ok("stream_empty_send", send(s[0], b, 0, 0) == 0 && FAILS(recv(s[1], b, 1, MSG_DONTWAIT), EAGAIN));
    /* 길이가 넘치는 제어 메시지와 조각 */
    struct { struct cmsghdr h; int fd; } bad_ctl = {{.cmsg_level = SOL_SOCKET, .cmsg_type = SCM_RIGHTS}, 0};
    memcpy(&bad_ctl, &(uint64_t){-8ul}, 8);
    struct iovec v[2] = {{b, 1}, {b, 0}};
    struct msghdr m = {.msg_iov = v, .msg_iovlen = 1, .msg_control = &bad_ctl, .msg_controllen = sizeof bad_ctl};
    ok("control_length", FAILS(sendmsg(s[0], &m, 0), EINVAL));
    v[0].iov_len = v[1].iov_len = 1ul << 63;
    m.msg_control = NULL;
    m.msg_controllen = 0;
    m.msg_iovlen = 2;
    ok("iov_length", FAILS(recvmsg(s[1], &m, MSG_DONTWAIT), EINVAL) && FAILS(sendmsg(s[0], &m, MSG_DONTWAIT), EINVAL));
    /* 건네는 중인 파일의 수에는 한도가 있어요 */
    struct rlimit r = {40, 40};
    setrlimit(RLIMIT_NOFILE, &r);
    int sent = 0;
    while (sent < 500 && send_fd(s[0], 1, MSG_DONTWAIT) == 1) sent++;
    ok("fds_in_flight", sent >= 40 && sent < 200 && (errno == ETOOMANYREFS || errno == EAGAIN));
    close(s[0]);
    close(s[1]);
    usleep(50000);
    socketpair(AF_UNIX, SOCK_STREAM, 0, s);
    ok("fds_in_flight_back", send_fd(s[0], 1, MSG_DONTWAIT) == 1);
    /* 빈 데이터그램도 끝없이 쌓이지 않아요 */
    int d[2], n = 0;
    socketpair(AF_UNIX, SOCK_DGRAM, 0, d);
    while (n < 5000 && send(d[0], b, 0, MSG_DONTWAIT) == 0) n++;
    ok("empty_datagrams", n > 0 && n < 5000 && errno == EAGAIN);
    struct pollfd pf = {d[0], POLLOUT, 0};
    ok("empty_datagrams_poll", poll(&pf, 1, 0) == 0 && recv(d[1], b, 1, 0) == 0);
    /* epoll 안의 epoll */
    int e[8], depth = 0;
    struct epoll_event ev = {.events = EPOLLIN};
    for (int i = 0; i < 8; i++) e[i] = epoll_create1(0);
    ok("epoll_itself", FAILS(epoll_ctl(e[0], EPOLL_CTL_ADD, dup(e[0]), &ev), EINVAL));
    ok("epoll_loop", epoll_ctl(e[0], EPOLL_CTL_ADD, e[1], &ev) == 0 && FAILS(epoll_ctl(e[1], EPOLL_CTL_ADD, e[0], &ev), ELOOP));
    epoll_ctl(e[0], EPOLL_CTL_DEL, e[1], &ev);
    int p[2];
    pipe(p);
    write(p[1], "x", 1);
    epoll_ctl(e[0], EPOLL_CTL_ADD, p[0], &ev);
    for (int i = 1; i < 8 && epoll_ctl(e[i], EPOLL_CTL_ADD, e[i - 1], &ev) == 0; i++) depth = i;
    int why = errno;
    struct pollfd top = {e[depth], POLLIN, 0};
    ok("epoll_nested_ready", depth >= 3 && poll(&top, 1, 0) == 1);
    errno = why;
    ok("epoll_depth", depth == 4 && errno == ELOOP);
    /* System V 메시지 줄: 빈 메시지도 세요 */
    struct { long type; char t[1]; } msg = {1, {0}};
    struct msqid_ds ds;
    int q = msgget(IPC_PRIVATE, 0600);
    if (q >= 0) {
        msgctl(q, IPC_STAT, &ds);
        ds.msg_qbytes = 10;
        msgctl(q, IPC_SET, &ds);
        for (n = 0; n < 50 && msgsnd(q, &msg, 0, IPC_NOWAIT) == 0;) n++;
        ok("empty_messages", n == 10 && errno == EAGAIN);
        msgctl(q, IPC_RMID, NULL);
    }
    /* 같은 이름으로 다시 만든 FIFO는 비어 있어요 */
    mkfifo("/tmp/csecfix.f", 0600);
    int r1 = open("/tmp/csecfix.f", O_RDONLY | O_NONBLOCK), w1 = open("/tmp/csecfix.f", O_WRONLY | O_NONBLOCK);
    write(w1, "old", 3);
    unlink("/tmp/csecfix.f");
    mkfifo("/tmp/csecfix.f", 0600);
    int r2 = open("/tmp/csecfix.f", O_RDONLY | O_NONBLOCK), w2 = open("/tmp/csecfix.f", O_WRONLY | O_NONBLOCK);
    ok("new_fifo_is_empty", w2 >= 0 && FAILS(read(r2, b, 3), EAGAIN) && read(r1, b, 3) == 3);
    unlink("/tmp/csecfix.f");
}
static void nested_sockets(void) {
    /* 소켓 안의 소켓 안의 소켓 ...: 마지막을 닫으면 모두 닫혀요 */
    int s[2], t[2];
    socketpair(AF_UNIX, SOCK_STREAM, 0, s);
    for (int i = 0; i < 2000; i++) {
        socketpair(AF_UNIX, SOCK_STREAM, 0, t);
        int r = send_fd(t[0], s[1], MSG_DONTWAIT);
        close(s[0]);
        close(s[1]);
        s[0] = t[0];
        s[1] = t[1];
        if (r != 1) break; /* 리눅스는 몇 겹까지만 받기도 해요 */
    }
    close(s[0]);
    close(s[1]);
    socketpair(AF_UNIX, SOCK_STREAM, 0, s);
    _exit(write(s[0], "x", 1) == 1 ? 0 : 1);
}
static void t_limits(void) {
    as_user(1000, limits_user);
    ok("nested_sockets", in_child(nested_sockets, 30) == 0);
}

/* ---- (46단계) 시간 ---- */
static void on_usr1(int s) { (void)s; }
static void time_user(void) {
    struct timespec ts = {0x7fffffffffffffffL, 999999999}, left;
    fflush(stdout);
    pid_t c = fork();
    if (c == 0) {
        struct sigaction a = {.sa_handler = on_usr1};
        sigaction(SIGUSR1, &a, NULL);
        for (;;) nanosleep(&ts, &left);
    }
    usleep(100000);
    double end = now() + 0.5;
    while (now() < end) kill(c, SIGUSR1);
    kill(c, SIGKILL);
    ok("long_sleep_interrupted", waitpid(c, NULL, 0) == c);
    /* 자주 다시 맞춰도 느려지지 않아요 */
    int t = timerfd_create(CLOCK_MONOTONIC, TFD_NONBLOCK);
    double first = 0, last = 0;
    for (int round = 0; round < 10; round++) {
        double at = now();
        for (int i = 0; i < 5000; i++) {
            struct itimerspec it = {{0, 0}, {1000 + (round * 5000 + i) * 7, 0}};
            timerfd_settime(t, 0, &it, NULL);
        }
        last = now() - at;
        if (round == 0) first = last;
    }
    printf("     50000 timer changes: first %.3f s, last %.3f s\n", first, last);
    struct itimerspec soon = {{0, 0}, {0, 20000000}};
    uint64_t n = 0;
    struct pollfd pf = {t, POLLIN, 0};
    timerfd_settime(t, 0, &soon, NULL);
    ok("timer_rearm", last < first * 5 + 0.2 && poll(&pf, 1, 2000) == 1 && read(t, &n, 8) == 8 && n == 1);
}
static void t_time(void) {
    as_user(1000, time_user);
    struct timespec far = {0x7fffffffffffffffL, 0}, odd = {1, 1000000000}, minus = {-1, 0};
    ok("clock_far", clock_settime(CLOCK_REALTIME, &far) == -1 && clock_settime(CLOCK_REALTIME, &odd) == -1 && clock_settime(CLOCK_REALTIME, &minus) == -1);
}

/* accept에서 자는 스레드는 다른 스레드의 shutdown으로 깨어나요. */
static void *accepter(void *p) {
    int fd = *(int *)p;
    return (void *)(long)(accept(fd, 0, 0) == -1 ? errno : 0);
}

static int stops(int fd, int bits) {
    pthread_t t;
    void *e = 0;
    if (pthread_create(&t, 0, accepter, &fd)) return 0;
    usleep(200000);
    if (shutdown(fd, SHUT_WR) || shutdown(fd, SHUT_RDWR)) return 0;
    pthread_join(t, &e);
    struct pollfd p = {fd, POLLIN, 0};
    return (long)e == EINVAL && poll(&p, 1, 0) == 1 && (p.revents & (POLLIN | POLLHUP)) == bits;
}

static void listeners(void) {
    struct sockaddr_in in = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    socklen_t n = sizeof in;
    int t = socket(AF_INET, SOCK_STREAM, 0), c = socket(AF_INET, SOCK_STREAM, 0);
    ok("tcp_listen", !bind(t, (void *)&in, n) && !listen(t, -1) && !getsockname(t, (void *)&in, &n));
    ok("tcp_shutdown_wakes_accept", stops(t, POLLHUP));
    ok("tcp_then_refused", FAILS(connect(c, (void *)&in, sizeof in), ECONNREFUSED));
    struct sockaddr_un un = {.sun_family = AF_UNIX, .sun_path = "/tmp/csecfix.s"};
    unlink(un.sun_path);
    int u = socket(AF_UNIX, SOCK_STREAM, 0), v = socket(AF_UNIX, SOCK_STREAM, 0), w = socket(AF_UNIX, SOCK_STREAM, 0);
    ok("unix_listen", !bind(u, (void *)&un, sizeof un) && !listen(u, 4));
    ok("unix_shutdown_wakes_accept", stops(u, POLLIN | POLLHUP));
    ok("unix_then_refused", FAILS(connect(v, (void *)&un, sizeof un), ECONNREFUSED));
    close(u);
    unlink(un.sun_path);
    u = socket(AF_UNIX, SOCK_STREAM, 0);
    ok("unix_waiting_first", !bind(u, (void *)&un, sizeof un) && !listen(u, 4) && !connect(v, (void *)&un, sizeof un)
        && !shutdown(u, SHUT_RD) && accept(u, 0, 0) >= 0 && FAILS(accept(u, 0, 0), EINVAL));
    ok("unix_unconnected", shutdown(w, SHUT_RDWR) == 0);
    unlink(un.sun_path);
    ok("udp_unconnected", FAILS(shutdown(socket(AF_INET, SOCK_DGRAM, 0), SHUT_RD), ENOTCONN));
    ok("tcp_unconnected", FAILS(shutdown(socket(AF_INET, SOCK_STREAM, 0), SHUT_RD), ENOTCONN));
    fflush(stdout);
    _exit(bad != 0);
}

static void t_listen(void) { ok("listeners", in_child(listeners, 10) == 0); }

/* 날마다 쓰는 것들: 셸 없는 그룹의 멈춤, 큰 sendmsg, 많은 파일 번호와 프로세스, 이름이 바뀐 지금 폴더 */
static void stop_alone(void) {
    setsid();
    raise(SIGTSTP);
    raise(SIGTTIN);
    _exit(7);
}

static int left_stopped(void) { /* 셸이 끝나면 멈춰 있던 작업은 SIGHUP을 받아 끝나요: 파이프가 닫혀요. */
    int p[2], st;
    if (pipe(p)) return 0;
    pid_t shell = fork();
    if (!shell) {
        close(p[0]);
        setsid();
        pid_t job = fork();
        if (!job) { setpgid(0, 0); raise(SIGSTOP); for (;;) pause(); }
        waitpid(job, &st, WUNTRACED);
        _exit(0);
    }
    close(p[1]);
    waitpid(shell, &st, 0);
    struct pollfd f = {p[0], POLLIN, 0};
    int r = poll(&f, 1, 5000);
    close(p[0]);
    return r == 1;
}

/* 목록을 조금씩 읽으며 지워요(find -delete, rm -r). 자리를 "몇 번째"로 세면 지운 만큼 건너뛰었어요. */
static int empties(const char *dir, int count) {
    char b[300];
    int n = 0;
    mkdir(dir, 0755);
    for (int i = 0; i < count; i++) { snprintf(b, sizeof b, "%s/%d", dir, i); close(creat(b, 0600)); }
    DIR *d = opendir(dir);
    for (struct dirent *e; d && (e = readdir(d));) {
        if (e->d_name[0] == '.') continue;
        snprintf(b, sizeof b, "%s/%.20s", dir, e->d_name);
        if (n % 2) n += !unlink(b);
        else { char to[320]; snprintf(to, sizeof to, "/%s/../csecfix.moved", dir); n += !rename(b, to); }
    }
    if (d) closedir(d);
    snprintf(b, sizeof b, "%s/../csecfix.moved", dir); unlink(b);
    return n == count && !rmdir(dir);
}

/* 목록을 읽으며 이름을 바꾸거나 새로 만들어요. 방금 만든 것을 또 받으면 끝나지 않아요(find -exec mv). */
static int renames_end(const char *dir, int count) {
    char b[300], to[320];
    int n = 0, right = 0;
    mkdir(dir, 0755);
    for (int i = 0; i < count; i++) { snprintf(b, sizeof b, "%s/%d", dir, i); close(creat(b, 0600)); }
    DIR *d = opendir(dir);
    for (struct dirent *e; d && n < 1000 && (e = readdir(d));) {
        if (e->d_name[0] == '.') continue;
        n++;
        snprintf(b, sizeof b, "%s/%.40s", dir, e->d_name);
        snprintf(to, sizeof to, "%s.b", b);
        rename(b, to);
        snprintf(to, sizeof to, "%s.new", b);
        close(creat(to, 0600));
    }
    if (d) rewinddir(d);
    for (struct dirent *e; d && (e = readdir(d));) {
        if (e->d_name[0] == '.') continue;
        char *dot = strchr(e->d_name, '.');
        right += dot && (!strcmp(dot, ".b") || !strcmp(dot, ".new"));
        snprintf(b, sizeof b, "%s/%.40s", dir, e->d_name);
        unlink(b);
    }
    if (d) closedir(d);
    if (n != count || right != 2 * count) printf("  %s: %d seen, %d right names\n", dir, n, right);
    return n == count && right == 2 * count && !rmdir(dir);
}

static int foreign_links(void) {
    int st;
    unlink("/tmp/csecfix.l"); unlink("/tmp/csecfix.m"); unlink("/tmp/csecfix.o");
    close(creat("/tmp/csecfix.o", 0600)); fchmodat(AT_FDCWD, "/tmp/csecfix.o", 0666, 0);
    pid_t c = fork();
    if (!c) {
        if (setgid(1000) || setuid(1000)) _exit(9);
        int r = FAILS(link("/etc/shadow", "/tmp/csecfix.l"), EPERM) && FAILS(link("/bin/su", "/tmp/csecfix.l"), EPERM);
        close(creat("/tmp/csecfix.m", 0600));
        r = r && !link("/tmp/csecfix.m", "/tmp/csecfix.l") && !unlink("/tmp/csecfix.l") && !link("/tmp/csecfix.o", "/tmp/csecfix.l");
        _exit(r ? 0 : 1);
    }
    waitpid(c, &st, 0);
    unlink("/tmp/csecfix.l"); unlink("/tmp/csecfix.m"); unlink("/tmp/csecfix.o");
    return !st;
}

/* 처음부터 고아인 그룹(호스트가 시킨 명령, 데몬)에서는 식구 하나가 끝나도, 멈춘 식구가 있다고 SIGHUP을 보내지 않아요. */
static int no_stray_hangup(void) {
    int st;
    pid_t c = fork();
    if (!c) {
        setsid();
        pid_t a = fork();
        if (!a) { raise(SIGSTOP); _exit(0); }
        waitpid(a, &st, WUNTRACED);
        pid_t b = fork();
        if (!b) _exit(0);
        waitpid(b, 0, 0);
        usleep(50000);
        int left = waitpid(a, &st, WUNTRACED | WNOHANG) == 0;   /* 아직 멈춰 있어요 */
        kill(a, SIGKILL);
        _exit(left ? 5 : 6);
    }
    waitpid(c, &st, 0);
    return WIFEXITED(st) && WEXITSTATUS(st) == 5;
}

/* 빈칸이 많은 폴더를 훑으며 이름만 바꿔요: 이름이 바뀐 파일을 빈칸에서 또 만나면 안 돼요(find -exec mv {} {}.x). */
static int renames_once(const char *dir) {
    char b[300], to[320];
    int n = 0;
    mkdir(dir, 0755);
    for (int i = 0; i < 120; i++) { snprintf(b, sizeof b, "%s/%d", dir, i); close(creat(b, 0600)); }
    for (int i = 1; i < 120; i += 2) { snprintf(b, sizeof b, "%s/%d", dir, i); unlink(b); }
    DIR *d = opendir(dir);
    for (struct dirent *e; d && n < 1000 && (e = readdir(d));) {
        if (e->d_name[0] == '.') continue;
        n++;
        snprintf(b, sizeof b, "%s/%.40s", dir, e->d_name);
        snprintf(to, sizeof to, "%s.x", b);
        rename(b, to);
    }
    if (d) closedir(d);
    for (int i = 0; i < 120; i += 2) { snprintf(b, sizeof b, "%s/%d.x", dir, i); unlink(b); }
    if (n != 60) printf("  %s: %d seen\n", dir, n);
    return n == 60 && !rmdir(dir);
}

/* 파이프는 64 KiB까지 받아요(bash의 긴 here-document). 4096바이트까지는 통째로 들어가거나 하나도 안 들어가요. */
static int pipe_sizes(void) {
    int p[2], q[2], r;
    char *b = calloc(1, 70000);
    if (pipe2(p, O_NONBLOCK) || pipe2(q, O_NONBLOCK)) return 0;
    r = fcntl(p[1], F_GETPIPE_SZ) == 65536 && write(p[1], b, 70000) == 65536 && FAILS(write(p[1], b, 1), EAGAIN)
        && FAILS(fcntl(p[0], F_SETPIPE_SZ, 4096), EBUSY) && read(p[0], b, 100) == 100 && FAILS(write(p[1], b, 101), EAGAIN)
        && write(p[1], b, 5000) == 100 && read(p[0], b, 70000) == 65536;
    struct pollfd f = {q[1], POLLOUT, 0};
    r = r && fcntl(q[1], F_SETPIPE_SZ, 5000) == 8192 && fcntl(q[0], F_GETPIPE_SZ) == 8192 && write(q[1], b, 4000) == 4000 && poll(&f, 1, 0) == 1
        && write(q[1], b, 200) == 200 && poll(&f, 1, 0) == 0 && write(q[1], b, 3992) == 3992 && FAILS(fcntl(1000, F_GETPIPE_SZ), EBADF);
    struct iovec v[2] = {{"ab", 2}, {"cd", 2}};
    r = r && read(q[0], b, 70000) == 8192 && writev(q[1], v, 2) == 4 && read(q[0], b, 9) == 4 && !memcmp(b, "abcd", 4);
    for (int i = 0; i < 2; i++) { close(p[i]); close(q[i]); }
    free(b);
    return r;
}

/* 만들 수 없는 폴더라도, 이미 있는 이름이면 EEXIST예요(busybox mkdir -p). */
static int exists_first(void) {
    int st;
    pid_t c = fork();
    if (!c) {
        if (setgid(1000) || setuid(1000)) _exit(9);
        close(creat("/tmp/csecfix.e", 0600));
        int r = FAILS(mkdir("/home", 0755), EEXIST) && FAILS(mkdir("/home/", 0755), EEXIST) && FAILS(symlink("x", "/etc/passwd"), EEXIST)
            && FAILS(mkfifo("/etc/passwd", 0600), EEXIST) && FAILS(link("/tmp/csecfix.e", "/etc/passwd"), EEXIST)
            && FAILS(mkdir("/csecfix.no", 0755), EACCES) && FAILS(mkdir("/root/.csecfix", 0755), EACCES);
        unlink("/tmp/csecfix.e");
        _exit(!r);
    }
    waitpid(c, &st, 0);
    return !st;
}

/* 이름 있는 파이프: 읽기와 쓰기로 함께 열면 안 기다리고(exec 5<>fifo), 한쪽만 열면 상대가 올 때까지 기다려요. */
static int fifo_opens(const char *at) {
    char b[8];
    int st, r;
    unlink(at);
    if (mkfifo(at, 0600)) return 0;
    r = FAILS(open(at, O_WRONLY | O_NONBLOCK), ENXIO);
    alarm(20);
    int both = open(at, O_RDWR), more;
    struct pollfd f = {both, POLLIN | POLLOUT, 0};
    r = r && poll(&f, 1, 0) == 1 && f.revents == POLLOUT && write(both, "hi", 2) == 2 && poll(&f, 1, 0) == 1 && f.revents == (POLLIN | POLLOUT)
        && read(both, b, 8) == 2 && (fcntl(both, F_GETFL) & O_ACCMODE) == O_RDWR && lseek(both, 0, SEEK_CUR) == -1;
    r = r && (more = open(at, O_WRONLY)) >= 0 && write(more, "x", 1) == 1 && read(both, b, 8) == 1;
    close(more); close(both);
    r = r && (both = open(at, O_RDONLY | O_NONBLOCK)) >= 0 && read(both, b, 1) == 0;   /* 쓰는 쪽이 없으면 파일 끝 */
    close(both);
    pid_t c = fork();   /* 쓰는 쪽은 열자마자 닫아요(: > fifo). 늦게 온 읽는 쪽은 파일 끝을 봐요 */
    if (!c) { close(open(at, O_WRONLY)); _exit(0); }
    usleep(100000);
    r = r && waitpid(c, &st, WNOHANG) == 0 && (both = open(at, O_RDONLY)) >= 0 && read(both, b, 1) == 0 && waitpid(c, &st, 0) == c;
    close(both);
    c = fork();         /* 기다리는 open은 시그널로 끝나고, 자리를 남기지 않아요 */
    if (!c) { open(at, O_RDONLY); _exit(0); }
    usleep(100000);
    kill(c, SIGKILL);
    r = r && waitpid(c, &st, 0) == c && WIFSIGNALED(st) && FAILS(open(at, O_WRONLY | O_NONBLOCK), ENXIO);
    alarm(0);
    unlink(at);
    return r;
}

static int orphan_parent(void) {
    int p[2], got = -1;
    if (pipe(p)) return 0;
    pid_t c = fork();
    if (!c) {
        if (!fork()) { usleep(200000); int pp = getppid(); if (write(p[1], &pp, sizeof pp)) {} _exit(0); }
        _exit(0);
    }
    waitpid(c, 0, 0);
    close(p[1]);
    if (read(p[0], &got, sizeof got) != sizeof got) got = -1;
    close(p[0]);
    return got == 1;
}

static void t_daily(void) {
    int st, s[2];
    char b[4200], *big = calloc(1, 1 << 20);
    pid_t c = fork();
    if (!c) stop_alone();
    ok("stop_without_shell", waitpid(c, &st, WUNTRACED) == c && WIFEXITED(st) && WEXITSTATUS(st) == 7);
    if (WIFSTOPPED(st)) kill(c, SIGKILL);
    ok("stopped_job_left_behind", left_stopped());

    struct iovec v[2] = {{big, 10}, {big, 1 << 20}};
    struct msghdr m = {.msg_iov = v, .msg_iovlen = 2};
    socketpair(AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK, 0, s);
    ok("big_sendmsg", sendmsg(s[0], &m, 0) > 10);
    close(s[0]); close(s[1]);
    socketpair(AF_UNIX, SOCK_DGRAM | SOCK_NONBLOCK, 0, s);
    ok("big_datagram", FAILS(sendmsg(s[0], &m, 0), EMSGSIZE));
    close(s[0]); close(s[1]);
    free(big);

    ok("fd_900", dup2(1, 900) == 900 && fcntl(900, F_SETFD, FD_CLOEXEC) == 0 && fcntl(900, F_GETFD) == FD_CLOEXEC
        && dup2(1, 836) == 836 && fcntl(836, F_GETFD) == 0 && !close(900) && dup2(1, 900) == 900 && fcntl(900, F_GETFD) == 0);
    close(900); close(836);

    static pid_t kid[150];
    int n = 0;
    while (n < 150 && (kid[n] = fork()) >= 0) { if (!kid[n]) { pause(); _exit(0); } n++; }
    ok("150_processes", n == 150);
    for (int i = 0; i < n; i++) { kill(kid[i], SIGKILL); waitpid(kid[i], 0, 0); }

    struct stat q;
    int p[2];
    ok("stat_pipe_fd", !pipe(p) && (snprintf(b, sizeof b, "/proc/self/fd/%d", p[0]), !stat(b, &q)) && S_ISFIFO(q.st_mode)
        && !access(b, R_OK) && !lstat(b, &q) && S_ISLNK(q.st_mode));
    close(p[0]); close(p[1]);

    long least = 1000000000;
    for (int i = 0; i < 30; i++) {
        struct timespec x, y, ms10 = {0, 10000000};
        clock_gettime(CLOCK_MONOTONIC, &x);
        if (i % 2) nanosleep(&ms10, 0); else poll(0, 0, 10);
        clock_gettime(CLOCK_MONOTONIC, &y);
        long took = (y.tv_sec - x.tv_sec) * 1000000000 + y.tv_nsec - x.tv_nsec;
        if (took < least) least = took;
    }
    ok("sleeps_long_enough", least >= 9999000);

    mkdir("/tmp/csecfix.d", 0755); mkdir("/tmp/csecfix.d/in", 0755);
    ok("renamed_cwd", !chdir("/tmp/csecfix.d/in") && !rename("/tmp/csecfix.d", "/tmp/csecfix.e") && getcwd(b, sizeof b)
        && !strcmp(b, "/tmp/csecfix.e/in") && !close(creat("f", 0600)) && !unlink("/tmp/csecfix.e/in/f"));
    ok("deleted_cwd", !rmdir("/tmp/csecfix.e/in") && !getcwd(b, sizeof b) && errno == ENOENT);
    chdir("/"); rmdir("/tmp/csecfix.e");
    ok("delete_while_listing", empties("/tmp/csecfix.d", 300));
    ok("delete_while_listing_disk", access("/disk", W_OK) || empties("/disk/csecfix.d", 100));
    ok("rename_while_listing", renames_end("/tmp/csecfix.d", 200));
    ok("rename_while_listing_disk", access("/disk", W_OK) || renames_end("/disk/csecfix.d", 80));
    ok("foreign_links", foreign_links());
    ok("orphan_parent", orphan_parent());
    ok("no_stray_hangup", no_stray_hangup());
    ok("renames_once", renames_once("/tmp/csecfix.r") && renames_once("/disk/csecfix.r"));
    ok("pipe_sizes", pipe_sizes());
    ok("exists_first", exists_first());
    ok("fifo_opens", fifo_opens("/tmp/csecfix.p") && fifo_opens("/disk/csecfix.p"));
    c = fork();
    if (!c) _exit(3);
    siginfo_t si;
    waitid(P_PID, c, &si, WEXITED | WNOWAIT);
    ok("kill_zombie", !kill(c, 0) && !kill(c, SIGTERM) && waitpid(c, &st, 0) == c && WIFEXITED(st) && WEXITSTATUS(st) == 3 && FAILS(kill(c, 0), ESRCH));
}

int main(int argc, char **argv) {
    static const struct { const char *name; void (*f)(void); } all[] = {
        {"fd", t_fd}, {"map", t_map}, {"native", t_native}, {"range", t_range}, {"value", t_value}, {"signal", t_signal},
        {"elf", t_elf}, {"script", t_script}, {"trap", t_trap}, {"thread", t_thread},
        {"session", t_session}, {"nproc", t_nproc}, {"buffer", t_buffer}, {"setid", t_setid}, {"proc", t_proc},
        {"limits", t_limits}, {"time", t_time}, {"listen", t_listen}, {"daily", t_daily},
    };
    if (argc > 1 && !strcmp(argv[1], "script-ids")) return getuid() == 1000 && geteuid() == 1000 && getegid() == 1000 ? 42 : 43;
    if (argc > 1 && !strcmp(argv[1], "pause")) { pause(); return 0; }
    /* ids: 40 = 실제 사용자는 그대로고 권한은 root, 43 = 모두 그대로 */
    if (argc > 1 && !strcmp(argv[1], "ids")) return getuid() == 1000 && geteuid() == 0 ? 40 : getuid() == geteuid() ? 43 : 44;
    for (unsigned i = 0; i < sizeof all / sizeof *all; i++) {
        int want = argc < 2;
        for (int k = 1; k < argc; k++) want |= !strcmp(argv[k], all[i].name);
        if (want) all[i].f();
    }
    printf("csecfix: %d ok, %d fail\n", good, bad);
    return bad != 0;
}
