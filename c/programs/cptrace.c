// (48단계) ptrace와 process_vm_readv/writev 시험. 진짜 리눅스에서도 같은 결과가 나와야 해요.
//   cptrace            모두
//   cptrace 이름 ...   고른 것만
// 도우미로 자기 자신을 다시 실행할 때: cptrace @exit N, cptrace @euid, cptrace @policy PID
// (51단계) cptrace @signed PID: 서명된 프로그램만 도는 곳에서는 남을 보기만 하고 고치지 못해요. PID 0이면 내 자식에게 해 봐요.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/ptrace.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <sys/user.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define PO_SYSGOOD 1
#define PO_FORK 2
#define PO_VFORK 4
#define PO_CLONE 8
#define PO_EXEC 0x10
#define PO_VFORKDONE 0x20
#define PO_EXIT 0x40
#define PO_EXITKILL 0x100000
#define PO_SUSPEND_SECCOMP 0x200000
#define EV(n) ((n) << 8 | SIGTRAP)
#define EV_STOP(sig) (128 << 8 | (sig))

static int *counts; // [0] ok, [1] fail
static const char *self_path;

static void ck(const char *name, int good, const char *fmt, ...) {
    if (good) {
        __sync_fetch_and_add(&counts[0], 1);
        printf("ok %s\n", name);
    } else {
        va_list ap;
        __sync_fetch_and_add(&counts[1], 1);
        printf("FAIL %s ", name);
        va_start(ap, fmt);
        vprintf(fmt, ap);
        va_end(ap);
        printf(" (errno %d)\n", errno);
    }
    fflush(stdout);
}

// 라이브러리의 ptrace()는 PEEK를 다르게 돌려줘서, 시스템 호출을 바로 불러요.
static long pt(long req, long pid, unsigned long addr, unsigned long data) {
    errno = 0;
    return syscall(SYS_ptrace, req, pid, addr, data);
}

static long peek(long pid, const void *addr, long *out) {
    return pt(PTRACE_PEEKDATA, pid, (unsigned long)addr, (unsigned long)out);
}

static int wstat(pid_t pid) {
    int st = -1;
    pid_t r;
    do r = waitpid(pid, &st, __WALL); while (r < 0 && errno == EINTR);
    return r == pid ? st : -1;
}

static int stopped_by(int st, int code) { return WIFSTOPPED(st) && st >> 8 == code; }

static long raw0(long n) {
    long r;
    __asm__ volatile("syscall" : "=a"(r) : "a"(n) : "rcx", "r11", "memory");
    return r;
}

static long raw1(long n, long a) {
    long r;
    __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a) : "rcx", "r11", "memory");
    return r;
}

static void nap(int ms) {
    struct timespec t = { ms / 1000, (ms % 1000) * 1000000L };
    nanosleep(&t, NULL);
}

// 자식을 만들어 TRACEME하고 SIGSTOP에서 멈춘 채로 돌려줘요.
static pid_t traced(void (*fn)(void *), void *arg) {
    pid_t p = fork();
    if (p == 0) {
        pt(PTRACE_TRACEME, 0, 0, 0);
        raise(SIGSTOP);
        fn(arg);
        _exit(0);
    }
    if (!stopped_by(wstat(p), SIGSTOP)) return -1;
    return p;
}

static void reap(pid_t p) {
    kill(p, SIGKILL);
    waitpid(p, NULL, __WALL);
}

static volatile long shared_word = 0x1122334455667788;
static volatile int hits1, hits2, seen_value;
static void on1(int s, siginfo_t *i, void *u) { hits1++; seen_value = i->si_value.sival_int; }
static void on2(int s) { hits2++; }

// ---- 기본: 멈춤, 메모리, 레지스터 -----------------------------------------------------------

static void c_word(void *a) { _exit(shared_word == 0x42 ? 7 : 8); }

static void t_basic(void) {
    pid_t p = traced(c_word, NULL);
    ck("traceme_stop", p > 0, "no SIGSTOP stop");
    long v = 0;
    ck("peekdata", peek(p, (void *)&shared_word, &v) == 0 && v == 0x1122334455667788, "%lx", v);
    long unaligned = 0;
    ck("peekdata_unaligned", peek(p, (char *)&shared_word + 3, &unaligned) == 0 && (unaligned & 0xffffffffff) == 0x1122334455, "%lx", unaligned);
    struct user_regs_struct r;
    memset(&r, 0, sizeof r);
    ck("getregs", pt(PTRACE_GETREGS, p, 0, (long)&r) == 0 && r.cs == 0x33 && r.ss == 0x2b && r.rip && r.rsp && (r.eflags & 0x200), "cs %llx ss %llx rip %llx fl %llx", (long long)r.cs, (long long)r.ss, (long long)r.rip, (long long)r.eflags);
    unsigned long rip = 0;
    ck("peekuser", pt(PTRACE_PEEKUSER, p, offsetof(struct user, regs.rip), (long)&rip) == 0 && rip == r.rip, "%lx", rip);
    struct user_regs_struct r2;
    struct iovec io = { &r2, sizeof r2 };
    ck("getregset", pt(PTRACE_GETREGSET, p, 1, (long)&io) == 0 && io.iov_len == sizeof r2 && !memcmp(&r, &r2, sizeof r), "len %zu", io.iov_len);
    unsigned long mask = 1;
    ck("getsigmask", pt(0x420a, p, 8, (long)&mask) == 0 && (mask & 1 << 14) && !(mask & 1 << 18), "%lx", mask); // musl의 raise는 시그널을 막고 불러요
    siginfo_t si;
    ck("getsiginfo", pt(PTRACE_GETSIGINFO, p, 0, (long)&si) == 0 && si.si_signo == SIGSTOP && si.si_code == -6 && si.si_pid == p, "sig %d code %d pid %d", si.si_signo, si.si_code, si.si_pid);
    char text[4096], path[64];
    snprintf(path, sizeof path, "/proc/%d/status", p);
    int fd = open(path, O_RDONLY), n = read(fd, text, sizeof text - 1), tp = -1;
    close(fd);
    text[n > 0 ? n : 0] = 0;
    char *at = strstr(text, "TracerPid:");
    if (at) tp = atoi(at + 10);
    ck("tracerpid", tp == getpid() && strstr(text, "State:\tt") != NULL, "TracerPid %d", tp);
    ck("pokedata", pt(PTRACE_POKEDATA, p, (long)&shared_word, 0x42) == 0 && shared_word == 0x1122334455667788, "parent changed");
    ck("wait_nohang_stopped_once", waitpid(p, NULL, WNOHANG | __WALL) == 0, "stop reported twice");
    pt(PTRACE_CONT, p, 0, 0);
    int st = wstat(p);
    ck("exit_after_poke", WIFEXITED(st) && WEXITSTATUS(st) == 7, "%x", st);
}

static void t_waitid(void) {
    pid_t p = fork();
    if (!p) { pt(PTRACE_TRACEME, 0, 0, 0); raise(SIGUSR1); _exit(0); }
    siginfo_t si;
    memset(&si, 0, sizeof si);
    int r = waitid(P_PID, p, &si, WSTOPPED | WEXITED);
    ck("waitid_trapped", r == 0 && si.si_pid == p && si.si_code == CLD_TRAPPED && si.si_status == SIGUSR1, "r %d code %d status %d", r, si.si_code, si.si_status);
    reap(p);
}

// ---- 시스템 호출마다 멈추기 ----------------------------------------------------------------

struct sci {
    uint8_t op, pad[3];
    uint32_t arch;
    uint64_t ip, sp;
    union {
        struct { uint64_t nr, args[6]; } entry;
        struct { int64_t rval; uint8_t is_error; } exit;
    } u;
};

static void c_calls(void *a) {
    int *out = a;
    raw1(SYS_close, 12345);
    out[0] = raw0(SYS_getppid) == getpid();       // 번호를 getpid로 바꿔 줄 거예요
    out[1] = raw0(SYS_getppid) == 4242;           // 건너뛰고 4242를 줄 거예요
    out[2] = raw0(SYS_getuid) == -13;             // 나올 때 결과를 -EACCES로 바꿔 줄 거예요
    _exit(0);
}

static int next_sys(pid_t p) {
    pt(PTRACE_SYSCALL, p, 0, 0);
    return wstat(p);
}

static void t_syscall(void) {
    int *out = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    pid_t p = traced(c_calls, out);
    ck("setoptions", pt(PTRACE_SETOPTIONS, p, 0, PO_SYSGOOD) == 0, "");
    struct user_regs_struct r;
    int st = 0, guard = 0;
    do { st = next_sys(p); pt(PTRACE_GETREGS, p, 0, (long)&r); } while (WIFSTOPPED(st) && r.orig_rax != SYS_close && guard++ < 50);
    ck("syscall_entry", stopped_by(st, SIGTRAP | 0x80) && r.orig_rax == SYS_close && (long)r.rax == -ENOSYS && r.rdi == 12345, "st %x orig %lld rax %lld", st, (long long)r.orig_rax, (long long)r.rax);
    struct sci s;
    memset(&s, 0, sizeof s);
    long n = pt(0x420e, p, sizeof s, (long)&s);
    ck("syscall_info_entry", n == 80 && s.op == 1 && s.arch == 0xc000003e && s.u.entry.nr == SYS_close && s.u.entry.args[0] == 12345 && s.ip == r.rip && s.sp == r.rsp, "n %ld op %d nr %ld", n, s.op, (long)s.u.entry.nr);
    unsigned long msg = 0;
    pt(PTRACE_GETEVENTMSG, p, 0, (long)&msg);
    ck("eventmsg_entry", msg == 1, "%lu", msg);
    st = next_sys(p);
    pt(PTRACE_GETREGS, p, 0, (long)&r);
    ck("syscall_exit", stopped_by(st, SIGTRAP | 0x80) && r.orig_rax == SYS_close && (long)r.rax == -EBADF, "st %x rax %lld", st, (long long)r.rax);
    n = pt(0x420e, p, sizeof s, (long)&s);
    ck("syscall_info_exit", n == 33 && s.op == 2 && s.u.exit.rval == -EBADF && s.u.exit.is_error, "n %ld op %d rval %ld", n, s.op, (long)s.u.exit.rval);
    siginfo_t si;
    pt(PTRACE_GETSIGINFO, p, 0, (long)&si);
    ck("syscall_siginfo", si.si_signo == SIGTRAP && si.si_code == (SIGTRAP | 0x80), "%d %d", si.si_signo, si.si_code);
    // getppid -> getpid
    next_sys(p);
    pt(PTRACE_GETREGS, p, 0, (long)&r);
    ck("next_entry", r.orig_rax == SYS_getppid, "%lld", (long long)r.orig_rax);
    pt(PTRACE_POKEUSER, p, offsetof(struct user, regs.orig_rax), SYS_getpid);
    next_sys(p); // 나옴
    next_sys(p); // out[0]의 진짜 getpid
    next_sys(p);
    next_sys(p); // 두 번째 getppid에 들어감
    pt(PTRACE_GETREGS, p, 0, (long)&r);
    r.orig_rax = -1;
    r.rax = 4242;
    pt(PTRACE_SETREGS, p, 0, (long)&r);
    st = next_sys(p);
    pt(PTRACE_GETREGS, p, 0, (long)&r);
    ck("skipped_still_exits", stopped_by(st, SIGTRAP | 0x80) && r.rax == 4242, "st %x rax %lld", st, (long long)r.rax);
    next_sys(p); // getuid 들어감
    next_sys(p); // 나옴
    pt(PTRACE_GETREGS, p, 0, (long)&r);
    r.rax = -13;
    struct iovec io = { &r, sizeof r };
    pt(PTRACE_SETREGSET, p, 1, (long)&io);
    pt(PTRACE_CONT, p, 0, 0);
    st = wstat(p);
    ck("syscall_changed", WIFEXITED(st) && out[0] && out[1] && out[2], "st %x number %d skip %d result %d", st, out[0], out[1], out[2]);
}

// ---- 코드 고치기(중단점 심기): 나눠 쓰는 페이지가 물들지 않아야 해요 ------------------------------

__attribute__((noinline, aligned(16))) static int answer(void) {
    int v;
    __asm__ volatile("movl $42, %0" : "=a"(v));
    return v;
}
static void c_answer(void *a) { _exit(answer()); }

static void t_text(void) {
    pid_t p = traced(c_answer, NULL);
    long w = 0;
    unsigned char *code = (unsigned char *)answer;
    int at = 0;
    while (at < 32 && !(code[at] == 0xb8 && code[at + 1] == 42)) at++;
    peek(p, code + at, &w);
    ck("text_found", at < 32 && (w & 0xffff) == 0x2ab8, "%lx", w);
    w = (w & ~0xff00L) | 43 << 8;
    ck("poketext", pt(PTRACE_POKETEXT, p, (long)(code + at), w) == 0, "");
    pid_t q = fork();
    if (!q) _exit(answer());
    int sq = wstat(q);
    ck("poketext_private", answer() == 42 && WEXITSTATUS(sq) == 42, "me %d other %d", answer(), WEXITSTATUS(sq));
    pt(PTRACE_CONT, p, 0, 0);
    int st = wstat(p);
    ck("poketext_runs", WIFEXITED(st) && WEXITSTATUS(st) == 43, "%x", st);
    // 디스크·램디스크의 파일도 그대로인지: 같은 파일을 새로 실행해 봐요.
    pid_t e = fork();
    if (!e) { execl(self_path, "cptrace", "@answer", (char *)0); _exit(99); }
    st = wstat(e);
    ck("poketext_file_clean", WIFEXITED(st) && WEXITSTATUS(st) == 42, "%x", st);
}

// ---- 시그널 --------------------------------------------------------------------------------

static void c_signals(void *a) {
    struct sigaction s1 = { .sa_sigaction = on1, .sa_flags = SA_SIGINFO };
    sigaction(SIGUSR1, &s1, NULL);
    signal(SIGUSR2, on2);
    raise(SIGUSR1);       // 없앰
    if (hits1 || hits2) _exit(1);
    raise(SIGUSR1);       // SIGUSR2로 바꿈
    if (hits1 || hits2 != 1) _exit(2);
    raise(SIGUSR1);       // 설명을 바꿈
    if (hits1 != 1 || seen_value != 777) _exit(3);
    raise(SIGWINCH);      // 무시할 시그널도 보여요
    raise(SIGTERM);       // 끝내는 시그널을 없앰
    _exit(20);
}

static void t_signals(void) {
    pid_t p = traced(c_signals, NULL);
    pt(PTRACE_CONT, p, 0, 0);
    int st = wstat(p);
    ck("signal_stop", stopped_by(st, SIGUSR1), "%x", st);
    pt(PTRACE_CONT, p, 0, 0);
    st = wstat(p);
    ck("signal_suppressed", stopped_by(st, SIGUSR1), "%x", st);
    pt(PTRACE_CONT, p, 0, SIGUSR2);
    st = wstat(p);
    ck("signal_replaced", stopped_by(st, SIGUSR1), "%x", st);
    siginfo_t si;
    pt(PTRACE_GETSIGINFO, p, 0, (long)&si);
    si.si_value.sival_int = 777;
    ck("setsiginfo", pt(PTRACE_SETSIGINFO, p, 0, (long)&si) == 0, "");
    pt(PTRACE_CONT, p, 0, SIGUSR1);
    st = wstat(p);
    ck("ignored_signal_shown", stopped_by(st, SIGWINCH), "%x", st);
    pt(PTRACE_CONT, p, 0, SIGWINCH);
    st = wstat(p);
    ck("fatal_signal_shown", stopped_by(st, SIGTERM), "%x", st);
    pt(PTRACE_CONT, p, 0, 0);
    st = wstat(p);
    ck("fatal_signal_suppressed", WIFEXITED(st) && WEXITSTATUS(st) == 20, "%x", st);
    p = traced(c_signals, NULL);
    pt(PTRACE_CONT, p, 0, SIGTERM); // SIGSTOP 자리에서 SIGTERM을 줘요
    st = wstat(p);
    // raise 안이라 막혀 있어요: 줄을 섰다가 풀리면 다시 보여 줘요.
    ck("signal_injected_blocked", stopped_by(st, SIGTERM), "%x", st);
    pt(PTRACE_CONT, p, 0, SIGTERM);
    st = wstat(p);
    ck("signal_injected", WIFSIGNALED(st) && WTERMSIG(st) == SIGTERM, "%x", st);
}

static void c_sleep(void *a) { nap(30000); }
static void t_kill(void) {
    pid_t p = traced(c_sleep, NULL);
    kill(p, SIGKILL);
    int st = wstat(p);
    ck("sigkill_stopped", WIFSIGNALED(st) && WTERMSIG(st) == SIGKILL, "%x", st);
    p = traced(c_sleep, NULL);
    ck("ptrace_kill", pt(PTRACE_KILL, p, 0, 0) == 0 && WIFSIGNALED(wstat(p)), "");
}

// ---- 자식 따라가기 --------------------------------------------------------------------------

static void c_forks(void *a) {
    pid_t g = fork();
    if (!g) _exit(5);
    int st;
    if (waitpid(g, &st, 0) != g || !WIFEXITED(st) || WEXITSTATUS(st) != 5) _exit(1);
    _exit(6);
}

static void t_fork(void) {
    pid_t p = traced(c_forks, NULL);
    pt(PTRACE_SETOPTIONS, p, 0, PO_FORK);
    pt(PTRACE_CONT, p, 0, 0);
    int st = wstat(p);
    unsigned long g = 0;
    pt(PTRACE_GETEVENTMSG, p, 0, (long)&g);
    ck("event_fork", stopped_by(st, EV(1)) && g > 0 && (pid_t)g != p, "st %x msg %lu", st, g);
    siginfo_t si;
    pt(PTRACE_GETSIGINFO, p, 0, (long)&si);
    ck("event_siginfo", si.si_signo == SIGTRAP && si.si_code == EV(1) && si.si_pid == p, "%d %x %d", si.si_signo, si.si_code, si.si_pid);
    st = wstat(g);
    ck("child_starts_stopped", stopped_by(st, SIGSTOP), "%x", st);
    struct user_regs_struct r;
    ck("child_regs", pt(PTRACE_GETREGS, g, 0, (long)&r) == 0 && r.rax == 0, "%lld", (long long)r.rax);
    pt(PTRACE_CONT, p, 0, 0);
    pt(PTRACE_CONT, g, 0, 0);
    st = wstat(g);
    ck("child_exit_to_tracer", WIFEXITED(st) && WEXITSTATUS(st) == 5, "%x", st);
    st = wstat(p);
    while (stopped_by(st, SIGCHLD)) { pt(PTRACE_CONT, p, 0, SIGCHLD); st = wstat(p); }
    ck("child_exit_to_parent", WIFEXITED(st) && WEXITSTATUS(st) == 6, "%x", st);
}

static void c_vforks(void *a) {
    pid_t g = vfork();
    if (!g) _exit(0);
    waitpid(g, NULL, 0);
}
static void t_vfork(void) {
    pid_t p = traced(c_vforks, NULL);
    pt(PTRACE_SETOPTIONS, p, 0, PO_VFORK | PO_VFORKDONE | PO_SYSGOOD);
    pt(PTRACE_CONT, p, 0, 0);
    int st = wstat(p);
    unsigned long g = 0, d = 0;
    pt(PTRACE_GETEVENTMSG, p, 0, (long)&g);
    ck("event_vfork", stopped_by(st, EV(2)) && g > 0, "%x", st);
    wstat(g);
    pt(PTRACE_CONT, g, 0, 0);
    pt(PTRACE_CONT, p, 0, 0);
    st = wstat(p);
    pt(PTRACE_GETEVENTMSG, p, 0, (long)&d);
    ck("event_vfork_done", stopped_by(st, EV(5)) && d == g, "%x %lu", st, d);
    reap(p);
    wstat(g);
}

static void *thread_body(void *a) { raw0(SYS_getppid); return (void *)1; }
static void c_threads(void *a) {
    pthread_t t[3];
    for (int i = 0; i < 3; i++) pthread_create(&t[i], NULL, thread_body, NULL);
    for (int i = 0; i < 3; i++) pthread_join(t[i], NULL);
    _exit(9);
}

static void t_clone(void) {
    pid_t p = traced(c_threads, NULL);
    pt(PTRACE_SETOPTIONS, p, 0, PO_CLONE);
    pt(PTRACE_CONT, p, 0, 0);
    int events = 0, starts = 0, exits = 0, last = -1, st;
    pid_t w;
    while ((w = waitpid(-1, &st, __WALL)) > 0) {
        if (WIFEXITED(st) || WIFSIGNALED(st)) {
            if (w == p) { last = st; break; }
            exits++;
            continue;
        }
        int sig = 0;
        if (stopped_by(st, EV(3))) events++;
        else if (w != p && stopped_by(st, SIGSTOP)) starts++;
        else sig = WSTOPSIG(st);
        pt(PTRACE_CONT, w, 0, sig);
    }
    ck("threads_followed", events == 3 && starts == 3 && exits == 3, "events %d starts %d exits %d", events, starts, exits);
    ck("leader_last", WIFEXITED(last) && WEXITSTATUS(last) == 9, "%x", last);
}

static void c_exec(void *a) { execl(self_path, "cptrace", "@exit", "11", (char *)0); _exit(99); }
static void t_exec(void) {
    pid_t p = traced(c_exec, NULL);
    pt(PTRACE_SETOPTIONS, p, 0, PO_EXEC | PO_EXIT);
    pt(PTRACE_CONT, p, 0, 0);
    int st = wstat(p);
    unsigned long msg = 0;
    pt(PTRACE_GETEVENTMSG, p, 0, (long)&msg);
    ck("event_exec", stopped_by(st, EV(4)) && (pid_t)msg == p, "%x %lu", st, msg);
    struct user_regs_struct r;
    long v = 0;
    ck("exec_new_image", pt(PTRACE_GETREGS, p, 0, (long)&r) == 0 && peek(p, (void *)r.rsp, &v) == 0 && v == 3, "argc %ld", v);
    pt(PTRACE_CONT, p, 0, 0);
    st = wstat(p);
    pt(PTRACE_GETEVENTMSG, p, 0, (long)&msg);
    ck("event_exit", stopped_by(st, EV(6)) && msg == 11 << 8, "%x %lx", st, msg);
    ck("exit_regs", pt(PTRACE_GETREGS, p, 0, (long)&r) == 0 && (r.orig_rax == SYS_exit_group || r.orig_rax == SYS_exit), "%lld", (long long)r.orig_rax);
    pt(PTRACE_CONT, p, 0, 0);
    st = wstat(p);
    ck("exec_exit", WIFEXITED(st) && WEXITSTATUS(st) == 11, "%x", st);
    p = traced(c_exec, NULL);
    pt(PTRACE_CONT, p, 0, 0);
    st = wstat(p);
    ck("exec_sigtrap", stopped_by(st, SIGTRAP), "%x", st);
    pt(PTRACE_CONT, p, 0, 0);
    st = wstat(p);
    ck("exec_plain_exit", WIFEXITED(st) && WEXITSTATUS(st) == 11, "%x", st);
}

// ---- SEIZE, INTERRUPT, LISTEN ----------------------------------------------------------------

static void t_seize(void) {
    pid_t p = fork();
    if (!p) { nap(300); signal(SIGCONT, on2); for (;;) { nap(50); if (hits2) _exit(12); } }
    ck("seize", pt(PTRACE_SEIZE, p, 0, PO_SYSGOOD) == 0, "");
    ck("seize_no_stop", waitpid(p, NULL, WNOHANG | __WALL) == 0, "");
    ck("getregs_running", pt(PTRACE_CONT, p, 0, 0) == -1 && errno == ESRCH, "");
    ck("interrupt", pt(PTRACE_INTERRUPT, p, 0, 0) == 0, "");
    int st = wstat(p);
    ck("interrupt_stop", stopped_by(st, EV_STOP(SIGTRAP)), "%x", st);
    siginfo_t si;
    pt(PTRACE_GETSIGINFO, p, 0, (long)&si);
    ck("interrupt_siginfo", si.si_signo == SIGTRAP && si.si_code == EV_STOP(SIGTRAP), "%d %x", si.si_signo, si.si_code);
    pt(PTRACE_CONT, p, 0, 0);
    nap(500); // 끊긴 nap이 조용히 다시 돼야 해요(SIGCONT 처리 함수까지 걸 시간)
    kill(p, SIGSTOP);
    st = wstat(p);
    ck("sigstop_delivery", stopped_by(st, SIGSTOP), "%x", st);
    pt(PTRACE_CONT, p, 0, SIGSTOP);
    st = wstat(p);
    ck("group_stop", stopped_by(st, EV_STOP(SIGSTOP)), "%x", st);
    ck("listen", pt(PTRACE_LISTEN, p, 0, 0) == 0, "");
    nap(100);
    ck("listen_quiet", waitpid(p, NULL, WNOHANG | __WALL) == 0 && pt(PTRACE_CONT, p, 0, 0) == -1 && errno == ESRCH, "");
    kill(p, SIGCONT);
    st = wstat(p);
    ck("listen_wakes", stopped_by(st, EV_STOP(SIGTRAP)), "%x", st);
    pt(PTRACE_CONT, p, 0, 0);
    st = wstat(p);
    ck("sigcont_delivery", stopped_by(st, SIGCONT), "%x", st);
    pt(PTRACE_CONT, p, 0, SIGCONT);
    st = wstat(p);
    ck("seize_exit", WIFEXITED(st) && WEXITSTATUS(st) == 12, "%x", st);
}

// strace가 명령을 띄우는 순서 그대로: 자식이 SIGSTOP으로 멈춤 -> SEIZE -> INTERRUPT -> SIGCONT -> exec까지 따라가기
static void t_strace(void) {
    pid_t p = fork();
    if (!p) { raise(SIGSTOP); execl(self_path, "cptrace", "@exit", "13", (char *)0); _exit(99); }
    int st;
    waitpid(p, &st, WUNTRACED);
    ck("job_stop", WIFSTOPPED(st) && WSTOPSIG(st) == SIGSTOP, "%x", st);
    ck("seize_stopped", pt(PTRACE_SEIZE, p, 0, PO_SYSGOOD | PO_EXEC | PO_EXIT) == 0 && pt(PTRACE_INTERRUPT, p, 0, 0) == 0, "");
    kill(p, SIGCONT);
    int execs = 0, calls = 0, exits = 0, groups = 0, conts = 0, n = 0;
    for (; n < 2000; n++) {
        st = wstat(p);
        if (!WIFSTOPPED(st)) break;
        int sig = WSTOPSIG(st), ev = st >> 16, give = 0;
        if (ev == 128) {
            groups++;
            if (sig == SIGSTOP) { pt(PTRACE_LISTEN, p, 0, 0); continue; }
        } else if (ev == 4) execs++;
        else if (ev == 6) exits++;
        else if (sig == (SIGTRAP | 0x80)) calls++;
        else { give = sig; conts += sig == SIGCONT; }
        pt(PTRACE_SYSCALL, p, 0, give);
    }
    ck("strace_order", WIFEXITED(st) && WEXITSTATUS(st) == 13 && execs == 1 && exits == 1 && conts == 1 && groups >= 1 && calls >= 6,
       "st %x exec %d exit %d cont %d group %d calls %d", st, execs, exits, conts, groups, calls);
}

static void t_attach(void) {
    volatile int *flag = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    pid_t p = fork();
    if (!p) { while (!flag[0]) flag[1]++; _exit(14); } // 시스템 호출 없이 계속 도는 프로그램
    ck("attach", pt(PTRACE_ATTACH, p, 0, 0) == 0, "");
    int st = wstat(p);
    ck("attach_stop", stopped_by(st, SIGSTOP), "%x", st);
    int a = flag[1];
    nap(50);
    ck("really_stopped", flag[1] == a, "%d %d", a, flag[1]);
    ck("attach_twice", pt(PTRACE_ATTACH, p, 0, 0) == -1 && errno == EPERM, "");
    ck("detach", pt(PTRACE_DETACH, p, 0, 0) == 0, "");
    nap(50);
    ck("detach_runs", flag[1] != a, "");
    long v;
    ck("detached_esrch", peek(p, &v, &v) == -1 && errno == ESRCH, "");
    pt(PTRACE_ATTACH, p, 0, 0);
    wstat(p);
    pt(PTRACE_DETACH, p, 0, SIGTERM);
    st = wstat(p);
    ck("detach_signal", WIFSIGNALED(st) && WTERMSIG(st) == SIGTERM, "%x", st);
    p = fork();
    if (!p) { nap(200); _exit(15); }
    nap(30);
    pt(PTRACE_ATTACH, p, 0, 0);
    wstat(p);
    pt(PTRACE_DETACH, p, 0, 0);
    st = wstat(p);
    ck("sleep_restarts", WIFEXITED(st) && WEXITSTATUS(st) == 15, "%x", st);
}

// ---- 한 걸음씩 ------------------------------------------------------------------------------

static void c_steps(void *a) {
    long n = 0, pid = 0;
    __asm__ volatile("movl $0, %%ecx\n1: addq $3, %0\n incl %%ecx\n cmpl $40, %%ecx\n jne 1b\n movl $39, %%eax\n syscall\n movq %%rax, %1\n" : "+r"(n), "=r"(pid) : : "rax", "rcx", "r11", "cc");
    if (fork() == 0) _exit(0); // TF가 아이에게 새면 SIGTRAP으로 죽어요
    int st;
    wait(&st);
    _exit(n == 120 && pid == getpid() && WIFEXITED(st) ? 16 : 17);
}

static void t_step(void) {
    pid_t p = traced(c_steps, NULL);
    struct user_regs_struct r;
    unsigned long last = 0;
    int moved = 0, bad = 0, tf = 0, code = 0, st = 0;
    siginfo_t si;
    for (int i = 0; i < 3000; i++) {
        pt(PTRACE_SINGLESTEP, p, 0, 0);
        st = wstat(p);
        if (!stopped_by(st, SIGTRAP)) { if (!stopped_by(st, SIGCHLD)) break; }
        pt(PTRACE_GETREGS, p, 0, (long)&r);
        if (r.rip != last) moved++;
        if (r.eflags & 0x100) tf++;
        last = r.rip;
        if (i == 5) { pt(PTRACE_GETSIGINFO, p, 0, (long)&si); code = si.si_code; }
        if (!r.rip) bad++;
    }
    ck("singlestep", moved > 200 && !bad, "moved %d st %x", moved, st);
    ck("singlestep_info", code == TRAP_TRACE, "%d", code);
    ck("singlestep_tf_hidden", tf == 0, "%d", tf);
    if (WIFSTOPPED(st)) {
        do { pt(PTRACE_CONT, p, 0, 0); st = wstat(p); } while (stopped_by(st, SIGCHLD));
    }
    ck("singlestep_result", WIFEXITED(st) && WEXITSTATUS(st) == 16, "%x", st);
}

static void c_steph(void *a) {
    signal(SIGUSR1, on2);
    raise(SIGUSR1);
    _exit(hits2 == 1 ? 18 : 19);
}
static void t_step_handler(void) {
    pid_t p = traced(c_steph, NULL);
    pt(PTRACE_CONT, p, 0, 0);
    int st = wstat(p);
    pt(PTRACE_SINGLESTEP, p, 0, SIGUSR1);
    st = wstat(p);
    struct user_regs_struct r;
    pt(PTRACE_GETREGS, p, 0, (long)&r);
    ck("step_into_handler", stopped_by(st, SIGTRAP) && r.rip == (unsigned long)on2, "st %x rip %llx want %p", st, (long long)r.rip, (void *)on2);
    pt(PTRACE_CONT, p, 0, 0);
    st = wstat(p);
    ck("handler_returns", WIFEXITED(st) && WEXITSTATUS(st) == 18, "%x", st);
}

// ---- 부동소수점 ------------------------------------------------------------------------------

static void c_fpu(void *a) {
    unsigned long v = 0x0123456789abcdef, out = 0;
    long pid = getpid();
    __asm__ volatile("movq %2, %%xmm5\n movl $62, %%eax\n syscall\n movq %%xmm5, %0\n"
                     : "=r"(out) : "D"(pid), "r"(v), "S"((long)SIGSTOP) : "rax", "rcx", "r11", "xmm5", "memory");
    _exit(out == 0xfeedface ? 21 : 22);
}
static void t_fpu(void) {
    pid_t p = traced(c_fpu, NULL);
    pt(PTRACE_CONT, p, 0, 0);
    wstat(p);
    struct user_fpregs_struct f;
    memset(&f, 0, sizeof f);
    pt(PTRACE_GETFPREGS, p, 0, (long)&f);
    unsigned long long *x = (void *)f.xmm_space;
    ck("getfpregs", x[10] == 0x0123456789abcdef && f.mxcsr == 0x1f80, "%llx mxcsr %x", x[10], f.mxcsr);
    struct user_fpregs_struct g = f;
    g.mxcsr = 0xffffffff;
    ck("setfpregs_bad_mxcsr", pt(PTRACE_SETFPREGS, p, 0, (long)&g) == -1 && errno == EINVAL, "");
    x[10] = 0xfeedface;
    ck("setfpregs", pt(PTRACE_SETFPREGS, p, 0, (long)&f) == 0, "");
    pt(PTRACE_CONT, p, 0, 0);
    int st = wstat(p);
    ck("fpregs_used", WIFEXITED(st) && WEXITSTATUS(st) == 21, "%x", st);
}

// ---- 거절해야 하는 것 --------------------------------------------------------------------------

static void t_refuse(void) {
    ck("self", pt(PTRACE_ATTACH, getpid(), 0, 0) == -1 && errno == EPERM, "");
    ck("no_such_pid", pt(PTRACE_ATTACH, 999999, 0, 0) == -1 && errno == ESRCH, "");
    pid_t q = fork();
    if (!q) { nap(20000); _exit(0); }
    long v;
    ck("not_traced", peek(q, (void *)&shared_word, &v) == -1 && errno == ESRCH, "");
    ck("seize_bad_addr", pt(PTRACE_SEIZE, q, 1, 0) == -1 && errno == EIO, "");
    ck("seize_bad_options", pt(PTRACE_SEIZE, q, 0, 0x40000000) == -1 && errno == EIO, "");
    reap(q);
    pid_t p = traced(c_word, NULL);
    ck("bad_option", pt(PTRACE_SETOPTIONS, p, 0, 0x40000000) == -1 && errno == EINVAL, "");
    unsigned long kern[] = { 0xffffffff80000000, 0xffff888000000000, 0x0000800000000000, 0x7ffffffffffffff8, 0xfffffffffffffff8, 0 };
    int leaks = 0, pokes = 0;
    for (int i = 0; i < 6; i++) {
        if (peek(p, (void *)kern[i], &v) != -1 || errno != EIO) leaks++;
        if (pt(PTRACE_POKEDATA, p, kern[i], 0x4141414141414141) != -1 || errno != EIO) pokes++;
    }
    ck("kernel_peek", leaks == 0, "%d of 6", leaks);
    ck("kernel_poke", pokes == 0, "%d of 6", pokes);
    struct user_regs_struct r, s;
    pt(PTRACE_GETREGS, p, 0, (long)&r);
    s = r; s.cs = 0x10;
    ck("ring0_cs", pt(PTRACE_SETREGS, p, 0, (long)&s) == -1 && errno == EIO, "");
    s = r; s.ss = 0x10;
    ck("ring0_ss", pt(PTRACE_SETREGS, p, 0, (long)&s) == -1 && errno == EIO, "");
    s = r; s.fs_base = 0xffffffff80000000;
    ck("kernel_fs_base", pt(PTRACE_SETREGS, p, 0, (long)&s) == -1 && errno == EIO, "");
    s = r; s.eflags = 0xffffffff & ~0x100;
    pt(PTRACE_SETREGS, p, 0, (long)&s);
    pt(PTRACE_GETREGS, p, 0, (long)&s);
    ck("eflags_iopl", (s.eflags & 0x3000) == 0 && (s.eflags & 0x200) && (s.eflags & 0x20000) == 0, "%llx", (long long)s.eflags);
    pt(PTRACE_SETREGS, p, 0, (long)&r);
    ck("peekuser_range", pt(PTRACE_PEEKUSER, p, 928, (long)&v) == -1 && errno == EIO && pt(PTRACE_PEEKUSER, p, 3, (long)&v) == -1 && errno == EIO, "");
    ck("bad_signal", pt(PTRACE_CONT, p, 0, 100) == -1 && errno == EIO, "");
    ck("bad_request", pt(9999, p, 0, 0) == -1 && errno == EIO, "");
    ck("bad_data_ptr", pt(PTRACE_GETREGS, p, 0, 0xffffffff80000000) == -1 && errno == EFAULT, "");
    ck("interrupt_not_seized", pt(PTRACE_INTERRUPT, p, 0, 0) == -1 && errno == EIO, "");
    ck("listen_not_seized", pt(PTRACE_LISTEN, p, 0, 0) == -1 && errno == EIO, "");
    // canonical이 아닌 rip: 거절하거나(Ferrox), 받아도 그 프로세스만 SIGSEGV로 죽어야 해요(리눅스).
    int survived = 1;
    unsigned long rips[] = { 0x8000000000000000, 0x0000800000000000, 0xffffffff80000000 };
    for (int i = 0; i < 3; i++) {
        pid_t k = traced(c_word, NULL);
        s = r; s.rip = rips[i]; s.orig_rax = -1;
        long rc = pt(PTRACE_SETREGS, k, 0, (long)&s);
        if (rc == -1 && errno == EIO) { reap(k); continue; }
        pt(PTRACE_CONT, k, 0, 0);
        int st = wstat(k);
        if (!stopped_by(st, SIGSEGV)) survived = 0;
        reap(k);
    }
    ck("bad_rip", survived, "");
    reap(p);
    // 다른 스레드(추적자가 아닌 프로세스)는 요청할 수 없어요.
    p = traced(c_word, NULL);
    pid_t o = fork();
    if (!o) _exit(peek(p, (void *)&shared_word, &v) == -1 && errno == ESRCH ? 0 : 1);
    int st = wstat(o);
    ck("not_my_tracee", WIFEXITED(st) && WEXITSTATUS(st) == 0, "%x", st);
    reap(p);
}

// 하는 쪽을 uid로 바꿔서 해 봐요. 결과는 종료 코드로.
static int as_user(uid_t uid, int (*fn)(long), long arg) {
    pid_t p = fork();
    if (!p) {
        if (setgid(uid) || setuid(uid)) _exit(90);
        prctl(PR_SET_DUMPABLE, 1);
        _exit(fn(arg));
    }
    int st = wstat(p);
    return WIFEXITED(st) ? WEXITSTATUS(st) : 100 + (st & 0x7f);
}
static int u_attach(long pid) {
    if (pt(PTRACE_ATTACH, pid, 0, 0) == 0) { pt(PTRACE_DETACH, pid, 0, 0); return 1; }
    int e1 = errno;
    int e2 = pt(PTRACE_SEIZE, pid, 0, 0) == 0 ? 0 : errno;
    char buf[8];
    struct iovec l = { buf, 8 }, r = { (void *)&shared_word, 8 };
    int e3 = process_vm_readv(pid, &l, 1, &r, 1, 0) >= 0 ? 0 : errno;
    int e4 = process_vm_writev(pid, &l, 1, &r, 1, 0) >= 0 ? 0 : errno;
    return e1 == EPERM && e2 == EPERM && e3 == EPERM && e4 == EPERM ? 0 : 2;
}
static int u_same(long unused) {
    pid_t p = fork();
    if (!p) { nap(5000); _exit(0); }
    int ok = pt(PTRACE_ATTACH, p, 0, 0) == 0 && stopped_by(wstat(p), SIGSTOP);
    int sus = pt(PTRACE_SETOPTIONS, p, 0, PO_SUSPEND_SECCOMP) == -1 && (errno == EPERM || errno == EINVAL);
    reap(p);
    return ok ? (sus ? 0 : 2) : 1;
}
// setuid 프로그램을 지켜보며 실행하면 권한이 오르지 않아야 해요. 결과: 그 프로그램이 본 euid(0이면 0, 아니면 1)
static int u_suid(long how) {
    pid_t p = fork();
    if (!p) {
        if (how) { pt(PTRACE_TRACEME, 0, 0, 0); raise(SIGSTOP); }
        execl("/tmp/cptrace-suid", "cptrace-suid", "@euid", (char *)0);
        _exit(98);
    }
    int st = wstat(p);
    while (WIFSTOPPED(st)) {
        pt(PTRACE_CONT, p, 0, WSTOPSIG(st) == SIGTRAP || WSTOPSIG(st) == SIGSTOP ? 0 : WSTOPSIG(st));
        st = wstat(p);
    }
    return WIFEXITED(st) ? WEXITSTATUS(st) : 97;
}
// setuid로 이미 권한을 얻은 자식이 TRACEME해도 부모(일반 사용자)는 추적자가 되지 못해요.
static int u_traceme(long unused) {
    pid_t p = fork();
    if (!p) { execl("/tmp/cptrace-suid", "cptrace-suid", "@traceme", (char *)0); _exit(98); }
    int st = wstat(p);
    if (WIFSTOPPED(st)) { reap(p); return 50; }
    return WEXITSTATUS(st);
}

static void t_users(void) {
    if (getuid() != 0) { printf("skip users (not root)\n"); return; }
    pid_t root = fork();
    if (!root) { nap(20000); _exit(0); }
    pid_t other = fork();
    if (!other) { if (setgid(1000) || setuid(1000)) _exit(1); prctl(PR_SET_DUMPABLE, 1); nap(20000); _exit(0); }
    nap(100);
    ck("user_vs_root", as_user(1000, u_attach, root) == 0, "%d", as_user(1000, u_attach, root));
    ck("user_vs_user", as_user(1001, u_attach, other) == 0, "%d", as_user(1001, u_attach, other));
    ck("user_vs_init", as_user(1000, u_attach, 1) == 0, "%d", as_user(1000, u_attach, 1));
    int same = as_user(1000, u_same, 0);
    ck("user_same", same == 0, "%d", same);
    ck("root_vs_user", pt(PTRACE_ATTACH, other, 0, 0) == 0 && stopped_by(wstat(other), SIGSTOP), "");
    reap(other);
    reap(root);
    // setuid 프로그램
    char cmd[300];
    snprintf(cmd, sizeof cmd, "cp %s /tmp/cptrace-suid && chown 0:0 /tmp/cptrace-suid && chmod 4755 /tmp/cptrace-suid", self_path);
    if (system(cmd) == 0 && as_user(1000, u_suid, 0) == 0) {
        int t = as_user(1000, u_suid, 1);
        ck("suid_exec_traced", t == 1, "euid result %d", t);
        t = as_user(1000, u_traceme, 0);
        ck("suid_traceme_refused", t == 0, "%d", t);
    } else {
        printf("skip suid (no setuid on /tmp)\n");
    }
    unlink("/tmp/cptrace-suid");
}

// ---- (46단계) /proc/PID/mem과 auxv ---------------------------------------------------------------
// 모두 이 시험이 fork한 자식만 봐요.

static volatile long mem_mark = 0x46466d656d;

static int proc_open(long pid, const char *file, int flags) {
    char path[64];
    snprintf(path, sizeof path, "/proc/%ld/%s", pid, file);
    return open(path, flags);
}
// 0 = 셋 다 거절, 아니면 열린 것의 비트(1 읽기, 2 쓰기, 4 auxv). 열리기만 하고 내용을 안 주는 것도 "열림"으로 세요.
static int u_mem(long pid) {
    int got = 0;
    if (proc_open(pid, "mem", O_RDONLY) >= 0 || errno != EACCES) got |= 1;
    if (proc_open(pid, "mem", O_RDWR) >= 0 || errno != EACCES) got |= 2;
    if (proc_open(pid, "auxv", O_RDONLY) >= 0 || errno != EACCES) got |= 4;
    return got;
}
static int reads_mark(int fd) {
    long v = 0;
    return pread(fd, &v, sizeof v, (off_t)&mem_mark) == sizeof v && v == mem_mark;
}
static pid_t sleeper(uid_t uid, int dumpable) {
    int fds[2];
    char c;
    if (pipe(fds)) return -1;
    pid_t p = fork();
    if (!p) {
        if (uid && (setgid(uid) || setuid(uid))) _exit(1);
        prctl(PR_SET_DUMPABLE, dumpable);
        if (write(fds[1], "r", 1) != 1) _exit(1);
        nap(20000);
        _exit(0);
    }
    close(fds[1]);
    if (read(fds[0], &c, 1) != 1) c = 0;
    close(fds[0]);
    return p;
}
// 자기 자식은 볼 수 있어요(막는 쪽만 보면 "늘 거절"과 구별이 안 돼요).
static int u_mem_own(long unused) {
    long aux[2] = { 0, 0 }, v = 0x4646;
    pid_t p = sleeper(0, 1);
    int m = proc_open(p, "mem", O_RDWR), a = proc_open(p, "auxv", O_RDONLY);
    int r = !reads_mark(m) ? 1 : read(a, aux, sizeof aux) != sizeof aux || !aux[0] ? 2
        : pwrite(m, &v, sizeof v, (off_t)&mem_mark) != sizeof v || pread(m, aux, sizeof v, (off_t)&mem_mark) != sizeof v || aux[0] != v ? 3 : 0;
    reap(p);
    return r;
}
// 열어 둔 번호: 그 자식이 setuid 프로그램으로 바뀐 뒤에는 새 내용을 보여 주지 않아요.
static int u_mem_exec(long unused) {
    int go[2], up[2];
    char c, b[256], was[256];
    if (pipe(go) || pipe(up)) return 80;
    pid_t p = fork();
    if (!p) {
        prctl(PR_SET_DUMPABLE, 1);
        if (write(up[1], "r", 1) != 1 || read(go[0], &c, 1) != 1) _exit(1);
        dup2(up[1], 1);
        execl("/tmp/cptrace-suid", "cptrace-suid", "@hold", (char *)0);
        _exit(98);
    }
    if (read(up[0], &c, 1) != 1) return 81;
    int m = proc_open(p, "mem", O_RDWR), a = proc_open(p, "auxv", O_RDONLY), r = 0;
    if (!reads_mark(m) || pread(a, was, sizeof was, 0) != sizeof was) r = 82;
    unsigned long at = 0;
    if (write(go[1], "g", 1) != 1 || read(up[0], &at, sizeof at) != sizeof at) r = 83;
    if (!r) {
        long v = 0;
        if (pread(m, &v, sizeof v, (off_t)at) > 0) r |= 1;
        v = 0x4646;
        if (pwrite(m, &v, sizeof v, (off_t)at) > 0) r |= 2;
        // 리눅스는 옛 프로그램의 auxv를 계속 줘요. 새 프로그램의 것(주소가 들어 있어요)만 아니면 돼요.
        ssize_t n = pread(a, b, sizeof b, 0);
        if (n > 0 && memcmp(b, was, n)) r |= 4;
        if (u_mem(p)) r |= 8;
    }
    if (write(go[1], "e", 1) != 1) r |= 16;
    int st = wstat(p);
    if (r < 80 && !(WIFEXITED(st) && WEXITSTATUS(st) == 0)) r |= 32; // @hold가 자기 표시가 바뀌지 않았다고 답해요.
    return r;
}
// 주소를 고정해 달라고 해도(personality) setuid 프로그램의 스택 자리는 매번 달라요. 결과: 서로 다른 자리 수
static int u_suid_random(long suid) {
    unsigned long seen[4];
    int kinds = 0;
    for (int i = 0; i < 4; i++) {
        int fds[2];
        if (pipe(fds)) return 80;
        pid_t p = fork();
        if (!p) {
            syscall(SYS_personality, 0x0040000);
            dup2(fds[1], 1);
            execl(suid ? "/tmp/cptrace-suid" : self_path, "cptrace-suid", "@stack", (char *)0);
            _exit(98);
        }
        close(fds[1]);
        if (read(fds[0], &seen[i], sizeof seen[i]) != sizeof seen[i]) return 81;
        close(fds[0]);
        wstat(p);
        int fresh = 1;
        for (int k = 0; k < i; k++) fresh &= seen[k] != seen[i];
        kinds += fresh;
    }
    return kinds;
}
static int hold(void) { // setuid로 도는 쪽: 표시의 주소를 알려 주고, 신호를 받으면 그대로인지 봐요.
    unsigned long at = (unsigned long)&mem_mark;
    if (geteuid() != 0 || write(1, &at, sizeof at) != sizeof at) return 1;
    for (int i = 3; i < 64; i++) {
        struct stat s;
        char c;
        if (!fstat(i, &s) && S_ISFIFO(s.st_mode) && (fcntl(i, F_GETFL) & O_ACCMODE) == O_RDONLY) {
            if (read(i, &c, 1) != 1 || c != 'e') return 2;
            return mem_mark == 0x46466d656d ? 0 : 3;
        }
    }
    return 4;
}

static void t_mem(void) {
    if (getuid() != 0) { printf("skip mem (not root)\n"); return; }
    int r = as_user(1000, u_mem_own, 0);
    ck("mem_own_child", r == 0, "%d", r);
    pid_t open_one = sleeper(1000, 1), shut = sleeper(1000, 0), root = sleeper(0, 1);
    r = as_user(1001, u_mem, open_one);
    ck("mem_other_user", r == 0, "opened %d", r);
    r = as_user(1000, u_mem, open_one);
    ck("mem_same_user", r == 7, "opened %d", r);
    r = as_user(1000, u_mem, shut);
    ck("mem_not_dumpable", r == 0, "opened %d", r);
    r = as_user(1000, u_mem, root);
    ck("mem_of_root", r == 0, "opened %d", r);
    int m = proc_open(shut, "mem", O_RDONLY);
    ck("mem_root_may", m >= 0 && reads_mark(m), "%d", m);
    reap(open_one);
    reap(shut);
    reap(root);
    char cmd[300];
    snprintf(cmd, sizeof cmd, "cp %s /tmp/cptrace-suid && chown 0:0 /tmp/cptrace-suid && chmod 4755 /tmp/cptrace-suid", self_path);
    if (system(cmd) == 0 && as_user(1000, u_suid, 0) == 0) {
        r = as_user(1000, u_mem_exec, 0);
        ck("mem_after_suid_exec", r == 0, "%d", r);
        r = as_user(1000, u_suid_random, 0);
        ck("personality_fixed", r == 1, "%d places", r);
        r = as_user(1000, u_suid_random, 1);
        ck("suid_still_random", r > 1 && r <= 4, "%d places", r);
    } else {
        printf("skip suid mem (no setuid on /tmp)\n");
    }
    unlink("/tmp/cptrace-suid");
}

// ---- 추적자가 끝남, 진짜 부모와 추적자가 다름 ------------------------------------------------------

static int tracer_dies(int options) {
    int fds[2];
    if (pipe(fds)) return -1;
    pid_t t = fork();
    if (!t) {
        pid_t c = fork();
        if (!c) {
            pt(PTRACE_TRACEME, 0, 0, 0);
            raise(SIGSTOP);
            nap(100);
            if (write(fds[1], "x", 1) != 1) _exit(1);
            _exit(0);
        }
        wstat(c);
        pt(PTRACE_SETOPTIONS, c, 0, options);
        raise(SIGKILL); // 대상을 멈춘 채로 두고 죽어요
    }
    wstat(t);
    close(fds[1]);
    char b;
    int n = read(fds[0], &b, 1);
    close(fds[0]);
    return n;
}

static void t_tracer(void) {
    ck("tracer_dies", tracer_dies(0) == 1, "tracee did not run on");
    ck("exitkill", tracer_dies(PO_EXITKILL) == 0, "tracee survived");
    pid_t c = fork();
    if (!c) { nap(400); _exit(33); }
    pid_t t = fork();
    if (!t) {
        if (pt(PTRACE_SEIZE, c, 0, 0)) _exit(1);
        int st = wstat(c);
        nap(200); // 부모는 이때까지 못 봐야 해요
        _exit(WIFEXITED(st) && WEXITSTATUS(st) == 33 ? 0 : 2);
    }
    nap(100);
    int st = -1;
    struct timespec a, b;
    clock_gettime(CLOCK_MONOTONIC, &a);
    pid_t w = waitpid(c, &st, 0);
    clock_gettime(CLOCK_MONOTONIC, &b);
    int s2 = wstat(t);
    ck("exit_to_tracer_first", WIFEXITED(s2) && WEXITSTATUS(s2) == 0, "%x", s2);
    ck("exit_to_parent_after", w == c && WIFEXITED(st) && WEXITSTATUS(st) == 33, "%d %x", w, st);
}

// ---- process_vm_readv / writev -------------------------------------------------------------

static char big_a[20000], big_b[20000];
static const char ro_text[] = "read only data";

static void t_vm(void) {
    for (int i = 0; i < 20000; i++) big_a[i] = i * 7;
    char *lazy = mmap(NULL, 8192, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    pid_t p = fork();
    if (!p) { nap(300); _exit(big_a[19000] == 'Z' && big_a[0] == 'Q' ? 0 : 1); }
    struct iovec l[2] = { { big_b, 5000 }, { big_b + 5000, 15000 } }, r[2] = { { big_a, 12000 }, { big_a + 12000, 8000 } };
    ssize_t n = process_vm_readv(p, l, 2, r, 2, 0);
    ck("vm_readv", n == 20000 && !memcmp(big_a, big_b, 20000), "%zd", n);
    struct iovec l1 = { big_b, 64 }, r1 = { lazy, 64 };
    memset(big_b, 1, 64);
    n = process_vm_readv(p, &l1, 1, &r1, 1, 0);
    ck("vm_readv_untouched", n == 64 && big_b[0] == 0 && big_b[63] == 0, "%zd", n);
    struct iovec lw = { "Z", 1 }, rw = { big_a + 19000, 1 }, lq = { "Q", 1 }, rq = { big_a, 1 };
    n = process_vm_writev(p, &lw, 1, &rw, 1, 0) + process_vm_writev(p, &lq, 1, &rq, 1, 0);
    ck("vm_writev", n == 2 && big_a[0] == 0, "%zd", n);
    struct iovec bad = { (void *)ro_text, 4 };
    ck("vm_writev_readonly", process_vm_writev(p, &lw, 1, &bad, 1, 0) == -1 && errno == EFAULT && ro_text[0] == 'r', "");
    struct iovec kern = { (void *)0xffffffff80000000, 64 };
    ck("vm_readv_kernel", process_vm_readv(p, &l1, 1, &kern, 1, 0) == -1 && errno == EFAULT, "");
    struct iovec mix[2] = { { big_a, 16 }, { (void *)8, 16 } };
    n = process_vm_readv(p, &l1, 1, mix, 2, 0);
    ck("vm_readv_partial", n == 16, "%zd", n);
    ck("vm_flags", process_vm_readv(p, &l1, 1, &r1, 1, 1) == -1 && errno == EINVAL, "");
    ck("vm_count", process_vm_readv(p, &l1, 1, &r1, 2000, 0) == -1 && errno == EINVAL, "");
    ck("vm_esrch", process_vm_readv(999999, &l1, 1, &r1, 1, 0) == -1 && errno == ESRCH, "");
    int st = wstat(p);
    ck("vm_child_saw", WIFEXITED(st) && WEXITSTATUS(st) == 0, "%x", st);
}

// ---- 여러 CPU에서 멈추기·죽이기가 겹쳐도 되나요 ------------------------------------------------------

static void c_spin(void *a) { for (;;) raw0(SYS_getppid); }
static void t_race(void) {
    int bad = 0;
    unsigned seed = 1;
    for (int i = 0; i < 40; i++) {
        pid_t p = traced(c_spin, NULL);
        pid_t k = fork();
        if (!k) { nap(rand_r(&seed) % 4 + i % 3); kill(p, SIGKILL); _exit(0); }
        int st, n = 0;
        do { pt(PTRACE_SYSCALL, p, 0, 0); st = wstat(p); n++; } while (WIFSTOPPED(st));
        if (!WIFSIGNALED(st) || WTERMSIG(st) != SIGKILL) bad++;
        wstat(k);
    }
    ck("race_kill", bad == 0, "%d of 40", bad);
    pid_t p = traced(c_spin, NULL);
    pt(PTRACE_SETOPTIONS, p, 0, PO_SYSGOOD);
    int good = 0;
    for (int i = 0; i < 1000; i++) good += stopped_by(next_sys(p), SIGTRAP | 0x80);
    ck("thousand_stops", good == 1000, "%d", good);
    reap(p);
    // 도는 프로세스에 붙었다 뗐다
    p = fork();
    if (!p) c_spin(NULL);
    good = 0;
    for (int i = 0; i < 100; i++) {
        if (pt(PTRACE_ATTACH, p, 0, 0)) break;
        if (!stopped_by(wstat(p), SIGSTOP)) break;
        if (pt(PTRACE_DETACH, p, 0, 0)) break;
        good++;
    }
    ck("attach_detach_100", good == 100, "%d", good);
    reap(p);
}

// 스레드를 만드는 중인 프로세스를 SIGKILL: 막 만들어진 스레드가 혼자 남으면 waitpid가 안 돌아와요(추적과 상관없이).
// (46단계) 멈춤 시그널을 넣고, 멈춘 사이에 또 보내기를 3000번: 추적자가 몇 번을 되풀이해도 커널이 버텨야 해요.
static void t_restop(void) {
    pid_t p = fork();
    if (!p) { pt(PTRACE_TRACEME, 0, 0, 0); raise(SIGSTOP); _exit(9); }
    int st = wstat(p), n = 0;
    for (; n < 3000; n++) {
        kill(p, SIGSTOP);
        if (pt(PTRACE_CONT, p, 0, 0) || !WIFSTOPPED(st = wstat(p))) break;       // 시그널 멈춤
        if (pt(PTRACE_CONT, p, 0, SIGSTOP) || !WIFSTOPPED(st = wstat(p))) break; // 단체 멈춤
    }
    ck("restop", n == 3000, "stopped after %d rounds, status %x", n, st);
    pt(PTRACE_CONT, p, 0, 0);
    st = wstat(p);
    ck("restop_exit", WIFEXITED(st) && WEXITSTATUS(st) == 9, "status %x", st);
    if (!WIFEXITED(st)) reap(p);
}

static void *spin_body(void *a) { c_spin(a); return NULL; }
static void c_spawns(void *a) {
    for (int i = 0; i < 20; i++) { pthread_t t; pthread_create(&t, NULL, spin_body, NULL); }
    c_spin(a);
}
static void t_killclone(void) {
    unsigned seed = getpid();
    int n = 0, good = 0;
    for (; n < 500; n++) {
        pid_t p = fork();
        if (!p) { c_spawns(NULL); _exit(0); }
        struct timespec d = { 0, rand_r(&seed) % 4000000 };
        nanosleep(&d, NULL);
        kill(p, SIGKILL);
        int st = 0;
        good += waitpid(p, &st, 0) == p && WIFSIGNALED(st) && WTERMSIG(st) == SIGKILL;
    }
    ck("kill_while_cloning", good == n, "%d of %d", good, n);
}

// ---- (38단계) 정책 안에서: tools/stage48_ptrace.py가 sandbox로 불러요. 인자는 정책 밖 프로세스 번호 ----------

static int denied(long rc) { return rc == -1 && errno == EACCES; }
static void c_loop(void *a) { for (;;) raw0(SYS_getppid); }

static void signed_main(int outside) {
    pid_t p = outside;
    if (!p) {
        p = traced(c_loop, NULL);
        ck("signed_traceme", p > 0, "");
    } else {
        ck("signed_attach", pt(PTRACE_ATTACH, p, 0, 0) == 0 && stopped_by(wstat(p), SIGSTOP), "errno %d", errno);
    }
    struct user_regs_struct r, now;
    memset(&r, 0, sizeof r);
    ck("signed_getregs", pt(PTRACE_GETREGS, p, 0, (long)&r) == 0 && r.rip && r.rsp, "errno %d", errno);
    long text = 0, data = 0, v = 0;
    ck("signed_peek", peek(p, (void *)r.rip, &text) == 0 && peek(p, (void *)r.rsp, &data) == 0, "errno %d", errno);
    ck("signed_poketext", denied(pt(PTRACE_POKETEXT, p, r.rip, 0xcccccccccccccccc)), "errno %d", errno);
    ck("signed_pokedata", denied(pt(PTRACE_POKEDATA, p, r.rsp, ~data)), "errno %d", errno);
    struct iovec io = { &r, sizeof r };
    ck("signed_setregs", denied(pt(PTRACE_SETREGS, p, 0, (long)&r)) && denied(pt(PTRACE_SETREGSET, p, 1, (long)&io)), "errno %d", errno);
    ck("signed_pokeuser", denied(pt(PTRACE_POKEUSER, p, offsetof(struct user, regs.rip), r.rip)), "errno %d", errno);
    char buf[8] = { 0 };
    struct iovec l = { buf, 8 }, far = { (void *)r.rsp, 8 };
    ck("signed_vm_readv", process_vm_readv(p, &l, 1, &far, 1, 0) == 8 && !memcmp(buf, &data, 8), "errno %d", errno);
    ck("signed_vm_writev", denied(process_vm_writev(p, &l, 1, &far, 1, 0)), "errno %d", errno);
    ck("signed_unchanged", peek(p, (void *)r.rip, &v) == 0 && v == text && peek(p, (void *)r.rsp, &v) == 0 && v == data
       && pt(PTRACE_GETREGS, p, 0, (long)&now) == 0 && !memcmp(&r, &now, sizeof r), "");
    // strace가 하는 일은 그대로 돼요.
    ck("signed_syscall_stop", pt(PTRACE_SETOPTIONS, p, 0, PO_SYSGOOD) == 0 && pt(PTRACE_SYSCALL, p, 0, 0) == 0 && (outside || stopped_by(wstat(p), SIGTRAP | 0x80)), "errno %d", errno);
    // 내 메모리에 쓰는 것은 남을 고치는 게 아니에요.
    long mine = 1, want = 51;
    struct iovec from = { &want, 8 }, to = { &mine, 8 };
    ck("signed_self", process_vm_writev(getpid(), &from, 1, &to, 1, 0) == 8 && mine == 51, "errno %d", errno);
    if (!outside) reap(p);
}

static int policy_main(int outside) {
    long v = 0;
    ck("policy_outside_attach", pt(PTRACE_ATTACH, outside, 0, 0) == -1 && errno == EPERM, "");
    ck("policy_outside_seize", pt(PTRACE_SEIZE, outside, 0, 0) == -1 && errno == EPERM, "");
    struct iovec l = { &v, 8 }, r = { (void *)&shared_word, 8 };
    ck("policy_outside_vm", process_vm_readv(outside, &l, 1, &r, 1, 0) == -1 && errno == EPERM, "");
    pid_t p = traced(c_word, NULL);
    ck("policy_inside_trace", p > 0 && peek(p, (void *)&shared_word, &v) == 0 && v == 0x1122334455667788, "%lx", v);
    struct user_regs_struct regs;
    ck("policy_inside_getregs", pt(PTRACE_GETREGS, p, 0, (long)&regs) == 0, "");
    ck("policy_no_poke", pt(PTRACE_POKEDATA, p, (long)&shared_word, 0x42) == -1 && errno == EPERM, "");
    ck("policy_no_setregs", pt(PTRACE_SETREGS, p, 0, (long)&regs) == -1 && errno == EPERM, "");
    ck("policy_no_pokeuser", pt(PTRACE_POKEUSER, p, 0, 0) == -1 && errno == EPERM, "");
    ck("policy_no_vm_write", process_vm_writev(p, &l, 1, &r, 1, 0) == -1 && errno == EPERM, "");
    pt(PTRACE_CONT, p, 0, 0);
    int st = wstat(p);
    ck("policy_child_untouched", WIFEXITED(st) && WEXITSTATUS(st) == 8, "%x", st);
    return 0;
}

struct test { const char *name; void (*fn)(void); };
static const struct test tests[] = {
    { "basic", t_basic }, { "waitid", t_waitid }, { "syscall", t_syscall }, { "text", t_text }, { "signals", t_signals },
    { "kill", t_kill }, { "fork", t_fork }, { "vfork", t_vfork }, { "clone", t_clone }, { "exec", t_exec }, { "seize", t_seize },
    { "strace", t_strace }, { "attach", t_attach }, { "step", t_step }, { "stephandler", t_step_handler }, { "fpu", t_fpu },
    { "refuse", t_refuse }, { "users", t_users }, { "mem", t_mem }, { "tracer", t_tracer }, { "vm", t_vm }, { "race", t_race },
    {"restop", t_restop}, { "killclone", t_killclone },
};

int main(int argc, char **argv) {
    if (argc > 1 && !strcmp(argv[1], "@exit")) return atoi(argv[2]);
    if (argc > 1 && !strcmp(argv[1], "@answer")) return answer();
    if (argc > 1 && !strcmp(argv[1], "@euid")) return geteuid() == 0 ? 0 : 1;
    if (argc > 1 && !strcmp(argv[1], "@hold")) return hold();
    if (argc > 1 && !strcmp(argv[1], "@stack")) {
        unsigned long at = (unsigned long)&argc;
        return write(1, &at, sizeof at) != sizeof at;
    }
    if (argc > 1 && !strcmp(argv[1], "@traceme")) {
        if (geteuid() != 0) return 40;
        return pt(PTRACE_TRACEME, 0, 0, 0) == -1 && errno == EPERM ? 0 : (raise(SIGSTOP), 41);
    }
    static char buf[256];
    int n = readlink("/proc/self/exe", buf, sizeof buf - 1);
    self_path = n > 0 ? buf : argv[0];
    counts = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    if (argc > 2 && !strcmp(argv[1], "@policy")) {
        policy_main(atoi(argv[2]));
    } else if (argc > 2 && !strcmp(argv[1], "@signed")) {
        signed_main(atoi(argv[2]));
    } else {
        for (unsigned i = 0; i < sizeof tests / sizeof *tests; i++) {
            int want = argc == 1;
            for (int a = 1; a < argc; a++) want |= !strcmp(argv[a], tests[i].name);
            if (!want) continue;
            // 시험마다 프로세스를 따로: 하나가 멈춰도 다음으로 넘어가요.
            pid_t p = fork();
            if (!p) { alarm(40); tests[i].fn(); _exit(0); }
            int st;
            waitpid(p, &st, 0);
            if (!WIFEXITED(st)) ck(tests[i].name, 0, "test process ended with %x", st);
        }
    }
    printf("cptrace: %d ok, %d fail\n", counts[0], counts[1]);
    return counts[1] != 0;
}
