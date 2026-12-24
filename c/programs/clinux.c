/* (34단계) 리눅스 시스템 호출 묶음 시험: timerfd, signalfd, inotify, memfd, waitid, preadv/pwritev,
 * copy_file_range, close_range, sched_*, mlock, System V IPC(shm, sem, msg).
 * 하나마다 "ok 이름" 또는 "FAIL 이름: 까닭"을 찍고, 마지막에 "clinux: N ok, M fail".
 * 인자를 주면 그 이름의 시험만 해요(예: clinux shm sem). */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <sched.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/inotify.h>
#include <sys/ipc.h>
#include <sys/mman.h>
#include <sys/msg.h>
#include <sys/sem.h>
#include <sys/shm.h>
#include <sys/signalfd.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/timerfd.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int oks, fails;
#define CHECK(name, cond, ...) do { if (cond) { oks++; printf("ok %s\n", name); } else { fails++; printf("FAIL %s: ", name); printf(__VA_ARGS__); printf(" (errno %d)\n", errno); } } while (0)

static long ms_now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000L + t.tv_nsec / 1000000;
}

static void t_timerfd(void) {
    int fd = timerfd_create(CLOCK_MONOTONIC, TFD_CLOEXEC);
    CHECK("timerfd_create", fd >= 0, "fd %d", fd);
    if (fd < 0) return;
    struct itimerspec its = {{0, 50000000}, {0, 50000000}};
    long t0 = ms_now(); /* 맞추기 전에 재요. 맞춘 뒤에 재면 그 사이 다른 태스크가 돌았을 때 짧게 나와요. */
    CHECK("timerfd_settime", timerfd_settime(fd, 0, &its, NULL) == 0, "settime");
    uint64_t n = 0;
    ssize_t r = read(fd, &n, 8);
    long dt = ms_now() - t0;
    CHECK("timerfd_read", r == 8 && n >= 1 && dt >= 30 && dt < 1000, "r %zd n %llu dt %ld", r, (unsigned long long)n, dt);
    struct pollfd p = {fd, POLLIN, 0};
    int pr = poll(&p, 1, 1000);
    CHECK("timerfd_poll", pr == 1 && (p.revents & POLLIN), "poll %d revents %x", pr, p.revents);
    read(fd, &n, 8);
    struct itimerspec cur;
    CHECK("timerfd_gettime", timerfd_gettime(fd, &cur) == 0 && cur.it_interval.tv_nsec == 50000000 && cur.it_value.tv_sec == 0, "interval %ld", cur.it_interval.tv_nsec);
    /* 끄고, 기다리지 않는 읽기는 EAGAIN */
    struct itimerspec off = {{0, 0}, {0, 0}};
    timerfd_settime(fd, 0, &off, NULL);
    fcntl(fd, F_SETFL, O_NONBLOCK);
    errno = 0;
    r = read(fd, &n, 8);
    CHECK("timerfd_eagain", r < 0 && errno == EAGAIN, "r %zd", r);
    /* 절대 시각: 지금 + 30ms */
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    now.tv_nsec += 30000000;
    if (now.tv_nsec >= 1000000000) { now.tv_sec++; now.tv_nsec -= 1000000000; }
    struct itimerspec abs = {{0, 0}, now};
    fcntl(fd, F_SETFL, 0);
    timerfd_settime(fd, TFD_TIMER_ABSTIME, &abs, NULL);
    r = read(fd, &n, 8);
    CHECK("timerfd_abstime", r == 8 && n == 1, "r %zd n %llu", r, (unsigned long long)n);
    close(fd);
}

static void t_signalfd(void) {
    sigset_t m;
    sigemptyset(&m);
    sigaddset(&m, SIGUSR1);
    sigaddset(&m, SIGUSR2);
    sigprocmask(SIG_BLOCK, &m, NULL);
    int fd = signalfd(-1, &m, SFD_CLOEXEC);
    CHECK("signalfd_create", fd >= 0, "fd %d", fd);
    if (fd < 0) return;
    kill(getpid(), SIGUSR1);
    struct signalfd_siginfo si;
    ssize_t r = read(fd, &si, sizeof si);
    CHECK("signalfd_read", r == sizeof si && si.ssi_signo == SIGUSR1 && si.ssi_pid == (uint32_t)getpid(), "r %zd signo %u pid %u", r, si.ssi_signo, si.ssi_pid);
    /* 자식이 보내고, 부모는 poll로 기다려요. */
    pid_t c = fork();
    if (c == 0) { usleep(50000); kill(getppid(), SIGUSR2); _exit(0); }
    struct pollfd p = {fd, POLLIN, 0};
    int pr = poll(&p, 1, 2000);
    r = read(fd, &si, sizeof si);
    CHECK("signalfd_poll", pr == 1 && r == sizeof si && si.ssi_signo == SIGUSR2 && si.ssi_pid == (uint32_t)c, "poll %d signo %u pid %u", pr, si.ssi_signo, si.ssi_pid);
    waitpid(c, NULL, 0);
    close(fd);
    sigprocmask(SIG_UNBLOCK, &m, NULL);
}

static void t_inotify(void) {
    mkdir("/tmp/inw", 0755);
    unlink("/tmp/inw/a"); unlink("/tmp/inw/b");
    int fd = inotify_init1(IN_NONBLOCK | IN_CLOEXEC);
    CHECK("inotify_init", fd >= 0, "fd %d", fd);
    if (fd < 0) return;
    int wd = inotify_add_watch(fd, "/tmp/inw", IN_CREATE | IN_MODIFY | IN_CLOSE_WRITE | IN_MOVED_FROM | IN_MOVED_TO | IN_DELETE);
    CHECK("inotify_add_watch", wd >= 1, "wd %d", wd);
    int f = open("/tmp/inw/a", O_WRONLY | O_CREAT, 0644);
    write(f, "hi", 2);
    close(f);
    rename("/tmp/inw/a", "/tmp/inw/b");
    unlink("/tmp/inw/b");
    char buf[4096] __attribute__((aligned(8)));
    ssize_t n = read(fd, buf, sizeof buf);
    char seen[256] = "";
    uint32_t cookie_from = 0, cookie_to = 0;
    for (char *p = buf; n > 0 && p < buf + n;) {
        struct inotify_event *e = (struct inotify_event *)p;
        const char *k = e->mask & IN_CREATE ? "C" : e->mask & IN_MODIFY ? "M" : e->mask & IN_CLOSE_WRITE ? "W" : e->mask & IN_MOVED_FROM ? "F" : e->mask & IN_MOVED_TO ? "T" : e->mask & IN_DELETE ? "D" : "?";
        if (e->mask & IN_MOVED_FROM) cookie_from = e->cookie;
        if (e->mask & IN_MOVED_TO) cookie_to = e->cookie;
        strcat(seen, k);
        strcat(seen, e->len ? e->name : "-");
        strcat(seen, " ");
        p += sizeof *e + e->len;
    }
    CHECK("inotify_events", strcmp(seen, "Ca Ma Wa Fa Tb Db ") == 0 && cookie_from && cookie_from == cookie_to, "got '%s'", seen);
    errno = 0;
    n = read(fd, buf, sizeof buf);
    CHECK("inotify_empty", n < 0 && errno == EAGAIN, "n %zd", n);
    CHECK("inotify_rm_watch", inotify_rm_watch(fd, wd) == 0, "rm");
    n = read(fd, buf, sizeof buf);
    CHECK("inotify_ignored", n >= (ssize_t)sizeof(struct inotify_event) && (((struct inotify_event *)buf)->mask & IN_IGNORED), "n %zd", n);
    /* 파일 하나를 지켜보다 지우면 DELETE_SELF + IGNORED */
    f = open("/tmp/inw/c", O_WRONLY | O_CREAT, 0644);
    close(f);
    wd = inotify_add_watch(fd, "/tmp/inw/c", IN_DELETE_SELF | IN_ATTRIB);
    chmod("/tmp/inw/c", 0600);
    unlink("/tmp/inw/c");
    n = read(fd, buf, sizeof buf);
    uint32_t masks[4] = {0};
    int i = 0;
    for (char *p = buf; n > 0 && p < buf + n && i < 4; i++) {
        struct inotify_event *e = (struct inotify_event *)p;
        masks[i] = e->mask;
        p += sizeof *e + e->len;
    }
    /* chmod의 ATTRIB와 unlink의 ATTRIB는 같은 사건이 잇달아 와서 하나로 합쳐져요(리눅스와 같아요). */
    CHECK("inotify_self", masks[0] == IN_ATTRIB && masks[1] == IN_DELETE_SELF && masks[2] == IN_IGNORED && masks[3] == 0, "%x %x %x %x", masks[0], masks[1], masks[2], masks[3]);
    errno = 0;
    CHECK("inotify_enoent", inotify_add_watch(fd, "/tmp/inw/none", IN_ALL_EVENTS) < 0 && errno == ENOENT, "no");
    close(fd);
    rmdir("/tmp/inw");
}

static void t_memfd(void) {
    int fd = memfd_create("clinux", MFD_CLOEXEC);
    CHECK("memfd_create", fd >= 0, "fd %d", fd);
    if (fd < 0) return;
    char link[64], target[128] = "";
    snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
    ssize_t l = readlink(link, target, sizeof target - 1);
    if (l > 0) target[l] = 0;
    CHECK("memfd_name", strcmp(target, "/memfd:clinux (deleted)") == 0, "'%s'", target);
    CHECK("memfd_truncate", ftruncate(fd, 8192) == 0, "ftruncate");
    char *p = mmap(NULL, 8192, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    CHECK("memfd_mmap", p != MAP_FAILED, "mmap");
    if (p == MAP_FAILED) return;
    pid_t c = fork();
    if (c == 0) { strcpy(p + 4096, "from child"); _exit(0); }
    waitpid(c, NULL, 0);
    char buf[16] = "";
    pread(fd, buf, 10, 4096);
    CHECK("memfd_shared", strcmp(p + 4096, "from child") == 0 && strcmp(buf, "from child") == 0, "'%s' '%s'", p + 4096, buf);
    struct stat st;
    fstat(fd, &st);
    CHECK("memfd_stat", S_ISREG(st.st_mode) && st.st_size == 8192, "mode %o size %lld", st.st_mode, (long long)st.st_size);
    CHECK("memfd_seals", fcntl(fd, 1034 /*F_GET_SEALS*/) == 1, "seals");
    munmap(p, 8192);
    close(fd);
}

static void t_waitid(void) {
    siginfo_t si;
    pid_t c = fork();
    if (c == 0) _exit(7);
    memset(&si, 0, sizeof si);
    int r = waitid(P_PID, c, &si, WEXITED | WNOWAIT);
    CHECK("waitid_nowait", r == 0 && si.si_pid == c && si.si_code == CLD_EXITED && si.si_status == 7 && si.si_signo == SIGCHLD, "r %d pid %d code %d status %d", r, si.si_pid, si.si_code, si.si_status);
    memset(&si, 0, sizeof si);
    r = waitid(P_ALL, 0, &si, WEXITED);
    CHECK("waitid_exited", r == 0 && si.si_pid == c && si.si_status == 7, "r %d pid %d", r, si.si_pid);
    c = fork();
    if (c == 0) { pause(); _exit(0); }
    memset(&si, 0xff, sizeof si);
    r = waitid(P_PID, c, &si, WEXITED | WNOHANG);
    CHECK("waitid_nohang", r == 0 && si.si_pid == 0, "r %d pid %d", r, si.si_pid);
    kill(c, SIGKILL);
    r = waitid(P_PID, c, &si, WEXITED);
    CHECK("waitid_killed", r == 0 && si.si_code == CLD_KILLED && si.si_status == SIGKILL, "code %d status %d", si.si_code, si.si_status);
    errno = 0;
    r = waitid(P_ALL, 0, &si, WEXITED);
    CHECK("waitid_echild", r < 0 && errno == ECHILD, "r %d", r);
}

static void t_vec(void) {
    int fd = open("/tmp/clinux.vec", O_RDWR | O_CREAT | O_TRUNC, 0644);
    char a[] = "hello ", b[] = "world";
    struct iovec w[2] = {{a, 6}, {b, 5}};
    ssize_t n = pwritev(fd, w, 2, 10);
    CHECK("pwritev", n == 11, "n %zd", n);
    char x[6] = "", y[6] = "";
    struct iovec r[2] = {{x, 5}, {y, 5}};
    n = preadv(fd, r, 2, 11);
    CHECK("preadv", n == 10 && memcmp(x, "ello ", 5) == 0 && memcmp(y, "world", 5) == 0, "n %zd '%s' '%s'", n, x, y);
    off_t pos = lseek(fd, 0, SEEK_CUR);
    CHECK("preadv_keeps_pos", pos == 0, "pos %lld", (long long)pos);
    /* preadv2 offset -1 = 지금 위치 */
    lseek(fd, 16, SEEK_SET);
    char z[6] = "";
    struct iovec r2[1] = {{z, 5}};
    n = syscall(SYS_preadv2, fd, r2, 1, -1L, 0L, 0);
    CHECK("preadv2_cur", n == 5 && memcmp(z, "world", 5) == 0 && lseek(fd, 0, SEEK_CUR) == 21, "n %zd '%s'", n, z);
    int out = open("/tmp/clinux.copy", O_RDWR | O_CREAT | O_TRUNC, 0644);
    loff_t in_off = 10;
    n = copy_file_range(fd, &in_off, out, NULL, 11, 0);
    char c[16] = "";
    pread(out, c, 15, 0);
    CHECK("copy_file_range", n == 11 && in_off == 21 && strcmp(c, "hello world") == 0 && lseek(out, 0, SEEK_CUR) == 11, "n %zd off %lld '%s'", n, (long long)in_off, c);
    close(out);
    close(fd);
    unlink("/tmp/clinux.vec");
    unlink("/tmp/clinux.copy");
}

static void t_close_range(void) {
    int a = open("/dev/null", O_RDONLY), b = open("/dev/null", O_RDONLY), c = open("/dev/null", O_RDONLY);
    long r = syscall(436, b, ~0U, 4 /*CLOSE_RANGE_CLOEXEC*/);
    CHECK("close_range_cloexec", r == 0 && fcntl(a, F_GETFD) == 0 && fcntl(b, F_GETFD) == FD_CLOEXEC && fcntl(c, F_GETFD) == FD_CLOEXEC, "r %ld", r);
    r = syscall(436, b, ~0U, 0);
    CHECK("close_range", r == 0 && fcntl(a, F_GETFD) == 0 && fcntl(b, F_GETFD) < 0 && fcntl(c, F_GETFD) < 0, "r %ld", r);
    close(a);
}

static void t_sched(void) {
    /* musl의 sched_setscheduler()는 일부러 ENOSYS만 돌려줘요. 그래서 시스템 호출을 바로 불러요. */
    struct sched_param sp = {0};
    CHECK("sched_setscheduler", syscall(SYS_sched_setscheduler, 0, SCHED_OTHER, &sp) == 0 && syscall(SYS_sched_getscheduler, 0) == SCHED_OTHER, "other");
    CHECK("sched_prio", sched_get_priority_max(SCHED_FIFO) == 99 && sched_get_priority_min(SCHED_FIFO) == 1 && sched_get_priority_max(SCHED_OTHER) == 0, "prio");
    sp.sched_priority = 10;
    errno = 0;
    CHECK("sched_fifo_eperm", syscall(SYS_sched_setscheduler, 0, SCHED_FIFO, &sp) < 0 && errno == EPERM, "fifo");
    cpu_set_t set;
    CPU_ZERO(&set);
    CPU_SET(0, &set);
    CHECK("sched_setaffinity", sched_setaffinity(0, sizeof set, &set) == 0, "affinity");
    char page[4096];
    CHECK("mlock", mlock(page, sizeof page) == 0 && munlock(page, sizeof page) == 0 && mlockall(MCL_CURRENT) == 0 && munlockall() == 0, "mlock");
}

static void t_shm(void) {
    int id = shmget(IPC_PRIVATE, 10000, IPC_CREAT | 0600);
    CHECK("shmget", id >= 0, "id %d", id);
    if (id < 0) return;
    char *p = shmat(id, NULL, 0);
    CHECK("shmat", p != (void *)-1, "shmat");
    if (p == (void *)-1) return;
    struct shmid_ds ds;
    shmctl(id, IPC_STAT, &ds);
    CHECK("shm_stat", ds.shm_segsz == 10000 && ds.shm_nattch == 1 && ds.shm_cpid == getpid() && (ds.shm_perm.mode & 0777) == 0600, "segsz %zu nattch %lu", (size_t)ds.shm_segsz, (unsigned long)ds.shm_nattch);
    pid_t c = fork();
    if (c == 0) {
        /* 자식은 fork로 이미 붙어 있고, 한 번 더 붙여서 써요. */
        char *q = shmat(id, NULL, 0);
        strcpy(q + 9000, "shm child");
        shmdt(q);
        _exit(0);
    }
    waitpid(c, NULL, 0);
    CHECK("shm_shared", strcmp(p + 9000, "shm child") == 0, "'%s'", p + 9000);
    shmctl(id, IPC_STAT, &ds);
    CHECK("shm_nattch_after", ds.shm_nattch == 1 && ds.shm_lpid == c, "nattch %lu lpid %d", (unsigned long)ds.shm_nattch, ds.shm_lpid);
    /* 키로 다시 찾기, IPC_EXCL */
    int k = shmget(0x5ee0, 4096, IPC_CREAT | 0644);
    errno = 0;
    CHECK("shm_key_excl", k >= 0 && shmget(0x5ee0, 4096, IPC_CREAT | IPC_EXCL | 0644) < 0 && errno == EEXIST && shmget(0x5ee0, 0, 0) == k, "k %d", k);
    shmctl(k, IPC_RMID, NULL);
    CHECK("shm_rmid", shmctl(id, IPC_RMID, NULL) == 0, "rmid");
    /* 지운 뒤에도 붙인 동안은 쓸 수 있어요. */
    p[0] = 'x';
    CHECK("shmdt", shmdt(p) == 0, "shmdt");
    errno = 0;
    CHECK("shm_gone", shmctl(id, IPC_STAT, &ds) < 0 && errno == EINVAL, "still there");
}

static void t_sem(void) {
    int id = semget(IPC_PRIVATE, 2, IPC_CREAT | 0600);
    CHECK("semget", id >= 0, "id %d", id);
    if (id < 0) return;
    CHECK("semctl_setval", semctl(id, 0, SETVAL, 0) == 0 && semctl(id, 1, SETVAL, 5) == 0 && semctl(id, 1, GETVAL) == 5, "setval");
    pid_t c = fork();
    if (c == 0) {
        usleep(100000);
        struct sembuf up = {0, 1, 0};
        semop(id, &up, 1);
        _exit(0);
    }
    long t0 = ms_now();
    struct sembuf down = {0, -1, 0};
    int r = semop(id, &down, 1);
    long dt = ms_now() - t0;
    CHECK("semop_wait", r == 0 && dt >= 50 && semctl(id, 0, GETPID) == getpid(), "r %d dt %ld pid %d", r, dt, semctl(id, 0, GETPID));
    waitpid(c, NULL, 0);
    struct timespec to = {0, 50000000};
    t0 = ms_now();
    errno = 0;
    r = semtimedop(id, &down, 1, &to);
    dt = ms_now() - t0;
    CHECK("semtimedop", r < 0 && errno == EAGAIN && dt >= 40, "r %d dt %ld", r, dt);
    /* 모두 되거나 하나도 안 되거나: 둘째가 안 되면 첫째도 안 바뀌어요. */
    struct sembuf two[2] = {{1, -2, 0}, {0, -1, IPC_NOWAIT}};
    errno = 0;
    r = semop(id, two, 2);
    CHECK("semop_atomic", r < 0 && errno == EAGAIN && semctl(id, 1, GETVAL) == 5, "val %d", semctl(id, 1, GETVAL));
    unsigned short all[2];
    semctl(id, 0, GETALL, all);
    CHECK("semctl_getall", all[0] == 0 && all[1] == 5, "%u %u", all[0], all[1]);
    /* 기다리는 동안 지우면 EIDRM */
    c = fork();
    if (c == 0) {
        errno = 0;
        int rr = semop(id, &down, 1);
        _exit(rr < 0 && errno == EIDRM ? 0 : 1);
    }
    usleep(100000);
    semctl(id, 0, IPC_RMID);
    int st;
    waitpid(c, &st, 0);
    CHECK("sem_eidrm", WIFEXITED(st) && WEXITSTATUS(st) == 0, "status %x", st);
}

struct msgbuf_t { long mtype; char text[64]; };

static void t_msg(void) {
    int id = msgget(IPC_PRIVATE, IPC_CREAT | 0600);
    CHECK("msgget", id >= 0, "id %d", id);
    if (id < 0) return;
    struct msgbuf_t m;
    for (int t = 3; t >= 1; t--) {
        m.mtype = t;
        snprintf(m.text, sizeof m.text, "type%d", t);
        msgsnd(id, &m, strlen(m.text) + 1, 0);
    }
    struct msqid_ds ds;
    msgctl(id, IPC_STAT, &ds);
    CHECK("msg_stat", ds.msg_qnum == 3 && ds.msg_lspid == getpid(), "qnum %lu", (unsigned long)ds.msg_qnum);
    ssize_t n = msgrcv(id, &m, sizeof m.text, 2, 0);
    CHECK("msgrcv_type", n == 6 && m.mtype == 2 && strcmp(m.text, "type2") == 0, "n %zd type %ld", n, m.mtype);
    n = msgrcv(id, &m, sizeof m.text, -3, 0);
    CHECK("msgrcv_neg", n == 6 && m.mtype == 1, "type %ld", m.mtype);
    errno = 0;
    n = msgrcv(id, &m, 2, 0, 0);
    CHECK("msgrcv_e2big", n < 0 && errno == E2BIG, "n %zd", n);
    n = msgrcv(id, &m, 2, 0, MSG_NOERROR);
    CHECK("msgrcv_noerror", n == 2 && m.mtype == 3, "n %zd", n);
    errno = 0;
    n = msgrcv(id, &m, sizeof m.text, 0, IPC_NOWAIT);
    CHECK("msgrcv_enomsg", n < 0 && errno == ENOMSG, "n %zd", n);
    pid_t c = fork();
    if (c == 0) {
        usleep(50000);
        struct msgbuf_t k = {9, "late"};
        msgsnd(id, &k, 5, 0);
        _exit(0);
    }
    n = msgrcv(id, &m, sizeof m.text, 9, 0);
    CHECK("msgrcv_wait", n == 5 && strcmp(m.text, "late") == 0, "n %zd", n);
    waitpid(c, NULL, 0);
    CHECK("msg_rmid", msgctl(id, IPC_RMID, NULL) == 0, "rmid");
}

int main(int argc, char **argv) {
    setvbuf(stdout, NULL, _IONBF, 0);
    struct { const char *name; void (*fn)(void); } all[] = {
        {"timerfd", t_timerfd}, {"signalfd", t_signalfd}, {"inotify", t_inotify}, {"memfd", t_memfd},
        {"waitid", t_waitid}, {"vec", t_vec}, {"close_range", t_close_range}, {"sched", t_sched},
        {"shm", t_shm}, {"sem", t_sem}, {"msg", t_msg},
    };
    for (unsigned i = 0; i < sizeof all / sizeof all[0]; i++) {
        int run = argc < 2;
        for (int j = 1; j < argc; j++)
            if (strcmp(argv[j], all[i].name) == 0) run = 1;
        if (run) all[i].fn();
    }
    printf("clinux: %d ok, %d fail\n", oks, fails);
    return fails != 0;
}
