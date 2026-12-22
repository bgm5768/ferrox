/* csecfix: 권한 확인과 큰 값 검사 시험 (41단계 뒤의 보강)
 *
 *   csecfix            모두
 *   csecfix 이름 ...   그 묶음만: fd map native range value signal elf script trap thread
 *
 * root로 실행해요. 권한 묶음은 uid 1000인 자식에서 봐요. 진짜 리눅스에서도 돌아요(native는 건너뛰어요). */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/select.h>
#include <sys/shm.h>
#include <sys/socket.h>
#include <sys/stat.h>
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

int main(int argc, char **argv) {
    static const struct { const char *name; void (*f)(void); } all[] = {
        {"fd", t_fd}, {"map", t_map}, {"native", t_native}, {"range", t_range}, {"value", t_value}, {"signal", t_signal},
        {"elf", t_elf}, {"script", t_script}, {"trap", t_trap}, {"thread", t_thread},
    };
    if (argc > 1 && !strcmp(argv[1], "script-ids")) return getuid() == 1000 && geteuid() == 1000 && getegid() == 1000 ? 42 : 43;
    for (unsigned i = 0; i < sizeof all / sizeof *all; i++) {
        int want = argc < 2;
        for (int k = 1; k < argc; k++) want |= !strcmp(argv[k], all[i].name);
        if (want) all[i].f();
    }
    printf("csecfix: %d ok, %d fail\n", good, bad);
    return bad != 0;
}
