// (48단계) seccomp, prctl, 능력 묻기 시험. 진짜 리눅스에서도 돌아요(Ferrox에만 있는 항목은 건너뛰어요).
//   cseccomp            모두
//   cseccomp bench      시스템 호출 하나의 값(ns)
// 거르개는 한 번 붙이면 뗄 수 없어서, 시험마다 자식 프로세스를 만들어요.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/utsname.h>
#include <sys/wait.h>
#include <time.h>
#include <ucontext.h>
#include <unistd.h>

struct insn { uint16_t code; uint8_t jt, jf; uint32_t k; };
struct prog { unsigned short len; struct insn *f; };
struct sdata { int nr; uint32_t arch; uint64_t ip, args[6]; };

#define ST(c, k) { c, 0, 0, k }
#define JP(c, k, t, f) { c, t, f, k }
#define LDW(off) ST(0x20, off)
#define RETK(k) ST(0x06, k)
#define JEQ(k, t, f) JP(0x15, k, t, f)
#define NRTHEN(nr, act) LDW(0), JEQ(nr, 0, 1), RETK(act), RETK(ALLOW)
#define KILLP 0x80000000u
#define KILLT 0u
#define TRAP 0x00030000u
#define ERR 0x00050000u
#define NOTIF 0x7fc00000u
#define TRACE 0x7ff00000u
#define LOGIT 0x7ffc0000u
#define ALLOW 0x7fff0000u
#define N(a) (sizeof(a) / sizeof((a)[0]))

static int oks, fails, ferrox;
static void report(const char *name, int ok, const char *why) {
    if (ok) { oks++; printf("ok %s\n", name); }
    else { fails++; printf("FAIL %s %s\n", name, why); }
    fflush(stdout);
}
static long sec(unsigned op, unsigned flags, void *p) { return syscall(317, op, flags, p); }
static int install(struct insn *f, int n, unsigned flags) {
    struct prog p = { (unsigned short)n, f };
    return (int)sec(1, flags, &p);
}
static void nnp(void) { prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0); }

// 자식에서 fn을 돌려요. want: 0..255면 그 종료 코드, 음수면 그 번호의 시그널로 끝나야 해요.
static char why[256];
static int child(int (*fn)(void)) {
    fflush(stdout);
    pid_t p = fork();
    if (p == 0) _exit(fn());
    int st = 0;
    if (waitpid(p, &st, 0) != p) return -1000;
    return WIFSIGNALED(st) ? -WTERMSIG(st) : WEXITSTATUS(st);
}
static void expect(const char *name, int (*fn)(void), int want) {
    int got = child(fn);
    snprintf(why, sizeof why, "got %d, want %d", got, want);
    report(name, got == want, why);
}

// ---- 검사기 ----
static int bad_programs(void) {
    static struct insn
        nothing_ret[] = { LDW(0) },
        ret_not_last[] = { RETK(ALLOW), LDW(0) },
        abs_unaligned[] = { LDW(2), RETK(ALLOW) },
        abs_past_end[] = { LDW(64), RETK(ALLOW) },
        abs_huge[] = { LDW(0xfffff000), RETK(ALLOW) },
        ld_half[] = { ST(0x28, 0), RETK(ALLOW) },
        ld_byte[] = { ST(0x30, 0), RETK(ALLOW) },
        ld_ind[] = { ST(0x40, 0), RETK(ALLOW) },
        ldx_msh[] = { ST(0xb1, 0), RETK(ALLOW) },
        ja_past[] = { ST(0x05, 1), RETK(ALLOW) },
        ja_back[] = { LDW(0), ST(0x05, 0xfffffffe), RETK(ALLOW) },
        jt_past[] = { JEQ(0, 1, 0), RETK(ALLOW) },
        jf_past[] = { JEQ(0, 0, 1), RETK(ALLOW) },
        jx_past[] = { JP(0x1d, 0, 0, 200), RETK(ALLOW) },
        div_zero[] = { ST(0x34, 0), RETK(ALLOW) },
        mod_k[] = { ST(0x94, 3), RETK(ALLOW) },
        mod_x[] = { ST(0x9c, 0), RETK(ALLOW) },
        shl_32[] = { ST(0x64, 32), RETK(ALLOW) },
        shr_99[] = { ST(0x74, 99), RETK(ALLOW) },
        mem_16[] = { ST(0x02, 16), RETK(ALLOW) },
        mem_unset[] = { ST(0x60, 3), RETK(ALLOW) },
        memx_unset[] = { ST(0x61, 0), RETK(ALLOW) },
        mem_one_way[] = { LDW(0), JEQ(1, 0, 1), ST(0x02, 5), ST(0x60, 5), RETK(ALLOW) },
        ret_x[] = { ST(0x0e, 0) },
        bad_class[] = { ST(0xffff, 0), RETK(ALLOW) },
        ebpf_call[] = { ST(0x85, 1), RETK(ALLOW) };
    struct { const char *n; struct insn *f; int len; } t[] = {
#define T(x) { #x, x, N(x) }
        T(nothing_ret), T(ret_not_last), T(abs_unaligned), T(abs_past_end), T(abs_huge), T(ld_half), T(ld_byte), T(ld_ind),
        T(ldx_msh), T(ja_past), T(ja_back), T(jt_past), T(jf_past), T(jx_past), T(div_zero), T(mod_k), T(mod_x), T(shl_32),
        T(shr_99), T(mem_16), T(mem_unset), T(memx_unset), T(mem_one_way), T(ret_x), T(bad_class), T(ebpf_call),
    };
    nnp();
    int bad = 0;
    for (unsigned i = 0; i < N(t); i++) {
        errno = 0;
        int r = install(t[i].f, t[i].len, 0);
        if (r != -1 || errno != EINVAL) { printf("  %s: %d errno %d\n", t[i].n, r, errno); bad++; }
    }
    struct insn one[] = { RETK(ALLOW) };
    if (install(one, 0, 0) != -1 || errno != EINVAL) { printf("  len0\n"); bad++; }
    struct insn *big = calloc(4097, 8);
    for (int i = 0; i < 4097; i++) big[i] = one[0];
    if (install(big, 4097, 0) != -1 || errno != EINVAL) { printf("  len4097\n"); bad++; }
    struct prog wild = { 1, (struct insn *)8 };
    if (sec(1, 0, &wild) != -1 || errno != EFAULT) { printf("  wild insns %d\n", errno); bad++; }
    if (sec(1, 0, (void *)8) != -1 || errno != EFAULT) { printf("  wild prog %d\n", errno); bad++; }
    if (sec(1, 0, NULL) != -1 || errno != EFAULT) { printf("  null prog %d\n", errno); bad++; }
    if (sec(1, 0x8000, &wild) != -1 || errno != EINVAL) { printf("  flags %d\n", errno); bad++; }
    if (sec(99, 0, NULL) != -1 || errno != EINVAL) { printf("  op\n"); bad++; }
    if (sec(0, 1, NULL) != -1 || errno != EINVAL) { printf("  strict flags\n"); bad++; }
    if (prctl(PR_GET_SECCOMP) != 0) { printf("  mode after bad programs\n"); bad++; }
    fflush(stdout);
    return bad;
}
static int path_limit(void) {
    struct insn *big = calloc(4096, 8);
    for (int i = 0; i < 4096; i++) big[i] = (struct insn)RETK(ALLOW);
    nnp();
    int n = 0;
    while (n < 100 && install(big, 4096, 0) == 0) n++;
    if (errno != ENOMEM) return 200;
    // Ferrox는 고전 BPF 명령 수로 세요: 4096 + 4100 * (n - 1) <= 32768이면 7개. 리눅스는 eBPF로 바꾼 뒤의 수라 더 적어요.
    return ferrox ? n : n > 0 && n <= 7 ? 7 : 0;
}
static int many_small(void) { // 긴 사슬(버릴 때 커널 스택이 모자라면 안 돼요)
    struct insn f[] = { RETK(ALLOW) };
    nnp();
    int n = 0;
    while (install(f, 1, 0) == 0) n++;
    if (errno != ENOMEM) return 1;
    pid_t p = fork();
    if (p == 0) _exit(0);
    int st;
    waitpid(p, &st, 0);
    return n >= 1000 && n <= 6554 && st == 0 && getppid() > 0 ? 0 : (printf("  n=%d\n", n), fflush(stdout), 2);
}
// (Ferrox만) 사용자 한 명이 둘 수 있는 거르개는 4 MiB까지. 프로세스가 끝나면 돌려받아요.
static int fill(void) { // 1 = 모자라요
    struct insn *big = calloc(4096, 8);
    for (int i = 0; i < 4096; i++) big[i] = (struct insn)RETK(ALLOW);
    for (int i = 0; i < 7; i++) if (install(big, 4096, 0)) return errno == ENOMEM ? 1 : 2;
    return 0;
}
static int user_limit(void) {
    pid_t kids[40];
    int p[2], n = 0, full = 0;
    char c;
    if (pipe(p) || setgid(1000) || setuid(1000)) return 1;
    nnp();
    while (n < 40 && !full) {
        pid_t k = fork();
        if (k == 0) { c = (char)fill(); write(p[1], &c, 1); pause(); _exit(0); }
        kids[n++] = k;
        if (read(p[0], &c, 1) != 1 || c == 2) return 2;
        full = c;
    }
    for (int i = 0; i < n; i++) { kill(kids[i], SIGKILL); waitpid(kids[i], NULL, 0); }
    if (!full || n < 10 || n > 25) return 3;
    for (int i = 0; i < 30; i++) { // 태스크를 치우는 건 조금 뒤에 될 수도 있어요.
        pid_t k = fork();
        if (k == 0) _exit(fill());
        int st; waitpid(k, &st, 0);
        if (st == 0) return 0;
        usleep(100000);
    }
    return 4;
}
static int need_privs(void) {
    struct insn f[] = { NRTHEN(SYS_getppid, ERR | 7) };
    if (setgid(1000) || setuid(1000)) return 9;
    if (install(f, N(f), 0) != -1 || errno != EACCES) return 1;
    if (prctl(PR_SET_SECCOMP, 2, &(struct prog){ N(f), f }) != -1 || errno != EACCES) return 2;
    nnp();
    if (install(f, N(f), 0)) return 3;
    return syscall(SYS_getppid) == -1 && errno == 7 ? 0 : 4;
}

// ---- 답(action)들 ----
static int act(uint32_t a) {
    struct insn f[] = { NRTHEN(SYS_getppid, a) };
    nnp();
    if (install(f, N(f), 0)) _exit(99);
    errno = 0;
    return (int)syscall(SYS_getppid);
}
static int a_errno(void) { return act(ERR | 11) == -1 && errno == 11 ? 0 : 1; }
static int a_errno0(void) { return act(ERR) == 0 ? 0 : 1; }
static int a_errno_cap(void) { return act(ERR | 0xffff) == -1 && errno == 4095 ? 0 : 1; }
static int a_killp(void) { act(KILLP); return 1; }
static int a_killt(void) { act(KILLT); return 1; }
static int a_trap(void) { act(TRAP); return 1; }
static int a_unknown(void) { act(0x12340000); return 1; }
static int a_trace(void) { return act(TRACE | 5) == -1 && errno == ENOSYS ? 0 : 1; }
static int a_notif(void) { return act(NOTIF) == -1 && errno == ENOSYS ? 0 : 1; }
static int a_log(void) { return act(LOGIT) == getppid() && errno == 0 ? 0 : 1; }

static volatile int seen, sn, scode, serr, sarch, srax;
static void *scall;
static void on_sys(int s, siginfo_t *i, void *c) {
    ucontext_t *u = c;
    seen++; sn = i->si_syscall; scode = i->si_code; serr = i->si_errno; sarch = i->si_arch; scall = i->si_call_addr;
    srax = (int)u->uc_mcontext.gregs[REG_RAX];
    if ((void *)u->uc_mcontext.gregs[REG_RIP] != scall) seen = 100;
    u->uc_mcontext.gregs[REG_RAX] = 4242;
    (void)s;
}
static int trap_handler(void) {
    struct sigaction sa = { .sa_sigaction = on_sys, .sa_flags = SA_SIGINFO };
    sigaction(SIGSYS, &sa, NULL);
    struct insn f[] = { NRTHEN(SYS_getppid, TRAP | 77) };
    nnp();
    if (install(f, N(f), 0)) return 1;
    long r;
    __asm__ volatile("syscall" : "=a"(r) : "a"(SYS_getppid) : "rcx", "r11", "memory");
    if (seen != 1) return 2;
    if (sn != SYS_getppid || scode != 1 || serr != 77 || (uint32_t)sarch != 0xc000003e) return 3;
    if (srax != SYS_getppid) return 4;
    return r == 4242 ? 0 : 5; // 처리 함수가 결과를 흉내 냈어요.
}
static int trap_blocked(void) {
    struct sigaction sa = { .sa_sigaction = on_sys, .sa_flags = SA_SIGINFO };
    sigaction(SIGSYS, &sa, NULL);
    sigset_t s; sigemptyset(&s); sigaddset(&s, SIGSYS); sigprocmask(SIG_BLOCK, &s, NULL);
    act(TRAP);
    return 1;
}
static int trap_ignored(void) { signal(SIGSYS, SIG_IGN); act(TRAP); return 1; }

static void *t_getppid(void *arg) { syscall(SYS_getppid); *(int *)arg = 1; return NULL; }
static int killp_threads(void) { // 스레드 하나가 걸려도 프로세스 전체가 끝나요.
    struct insn f[] = { NRTHEN(SYS_getppid, KILLP) };
    signal(SIGSYS, SIG_IGN);
    nnp();
    if (install(f, N(f), 0)) return 1;
    pthread_t t; int x = 0;
    pthread_create(&t, NULL, t_getppid, &x);
    sleep(5);
    return 2;
}
static volatile int tid_seen;
static void *t_killed(void *arg) { tid_seen = (int)syscall(SYS_gettid); return t_getppid(arg); }
static int killt_threads(void) { // 그 스레드만 끝나고 나머지는 계속해요.
    struct insn f[] = { NRTHEN(SYS_getppid, KILLT) };
    nnp();
    if (install(f, N(f), 0)) return 1;
    pthread_t t; int x = 0;
    pthread_create(&t, NULL, t_killed, &x);
    // musl의 pthread_join은 스레드가 스스로 끝날 때만 깨어나서, 번호가 사라졌는지 봐요.
    for (int i = 0; i < 500; i++) {
        usleep(10000);
        if (tid_seen && syscall(SYS_tgkill, getpid(), tid_seen, 0) == -1 && errno == ESRCH) syscall(SYS_exit_group, x == 0 ? 0 : 2);
    }
    return 3;
}
static int two(uint32_t first, uint32_t second) {
    struct insn a[] = { NRTHEN(SYS_getppid, first) }, b[] = { NRTHEN(SYS_getppid, second) };
    nnp();
    if (install(a, N(a), 0) || install(b, N(b), 0)) _exit(99);
    return (int)syscall(SYS_getppid);
}
static int p_strict_old(void) { return two(ERR | 3, ALLOW) == -1 && errno == 3 ? 0 : 1; } // 새 거르개가 느슨해도 옛것이 이겨요.
static int p_strict_new(void) { return two(LOGIT, ERR | 4) == -1 && errno == 4 ? 0 : 1; }
static int p_same_newest(void) { return two(ERR | 5, ERR | 6) == -1 && errno == 6 ? 0 : 1; }
static int p_kill_errno(void) { two(ERR | 5, KILLT); return 1; }
static int p_killp_first(void) { two(KILLP, KILLT); return 1; }
static int p_trap_errno(void) { two(TRAP, ERR | 1); return 1; }

// ---- 자료와 셈 ----
static int data_fields(void) {
    // personality(0x1122334455667788이 아니라 아무 번호나): getpriority의 인자 여섯을 견줘요.
    struct insn f[] = {
        LDW(4), JEQ(0xc000003e, 1, 0), RETK(KILLP),
        LDW(0), JEQ(SYS_getppid, 1, 0), RETK(ALLOW),
        LDW(16), JEQ(0x55667788, 0, 15), LDW(20), JEQ(0x11223344, 0, 13),
        LDW(24), JEQ(2, 0, 11), LDW(32), JEQ(3, 0, 9), LDW(40), JEQ(4, 0, 7), LDW(48), JEQ(5, 0, 5), LDW(56), JEQ(6, 0, 3),
        LDW(12), JEQ(0xffffffff, 1, 0), RETK(ERR | 21), RETK(ERR | 22),
    };
    nnp();
    if (install(f, N(f), 0)) return 1;
    if (syscall(SYS_getppid, 0x1122334455667788L, 2, 3, 4, 5, 6) != -1 || errno != 21) return 2;
    if (syscall(SYS_getppid, 0x1122334455667788L, 2, 3, 4, 5, 7) != -1 || errno != 22) return 3;
    if (syscall(SYS_getppid, 0x0122334455667788L, 2, 3, 4, 5, 6) != -1 || errno != 22) return 4;
    return 0;
}
static int x32_seen(void) {
    struct insn f[] = { LDW(0), JP(0x35, 0x40000000, 0, 1), RETK(ERR | 33), RETK(ALLOW) };
    nnp();
    if (install(f, N(f), 0)) return 1;
    if (syscall(0x40000000 + SYS_getpid) != -1 || errno != 33) return 2;
    if (syscall(-1) != -1 || errno != 33) return 3; // 번호 -1도 부호 없는 큰 수로 보여요.
    return getpid() > 0 ? 0 : 4;
}
static uint32_t alu_want(int op, uint32_t a, uint32_t b) {
    switch (op) {
    case 0x00: return a + b; case 0x10: return a - b; case 0x20: return a * b; case 0x30: return b ? a / b : 0;
    case 0x40: return a | b; case 0x50: return a & b; case 0x60: return a << (b & 31); case 0x70: return a >> (b & 31);
    default: return a ^ b;
    }
}
static int alu(void) {
    // 결과의 아래 12비트를 errno로, 위 비트들은 비교로 확인해요.
    static const int ops[] = { 0x00, 0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0xa0 };
    static const uint32_t v[][2] = { { 7, 3 }, { 0xfffffff0, 0x21 }, { 0x80000001, 31 }, { 12345678, 1000 } };
    int bad = 0;
    for (unsigned o = 0; o < N(ops); o++)
        for (unsigned i = 0; i < N(v); i++)
            for (int x = 0; x < 2; x++) {
                uint32_t a = v[i][0], b = v[i][1], w = alu_want(ops[o], a, b);
                if (!x && (ops[o] == 0x60 || ops[o] == 0x70)) b &= 31;
                struct insn f[] = {
                    LDW(0), JEQ(SYS_getppid, 1, 0), RETK(ALLOW),
                    ST(0x00, b), ST(0x07, 0), ST(0x03, 2), ST(0x00, a), ST(0x01, 0), ST(0x61, 2), // X = M[2] = b
                    ST(0x04 | ops[o] | (x ? 8 : 0), x ? 0 : b),
                    ST(0x02, 1), ST(0x00, 0), ST(0x60, 1),
                    JEQ(w, 0, 1), RETK(ERR | 1), RETK(ERR | 2),
                };
                pid_t p = fork();
                if (p == 0) {
                    nnp();
                    if (install(f, N(f), 0)) _exit(9);
                    _exit(syscall(SYS_getppid) == -1 ? errno : 8);
                }
                int st;
                waitpid(p, &st, 0);
                if (st != 1 << 8) { printf("  op %x x %d a %x b %x: %x\n", ops[o], x, a, b, st); bad++; }
            }
    fflush(stdout);
    return bad;
}
static int misc_insns(void) {
    // len, neg, txa, 조건 뛰기(gt, ge, set)의 K와 X, RET A
    struct insn f[] = {
        LDW(0), JEQ(SYS_getppid, 1, 0), RETK(ALLOW),
        ST(0x80, 0), JEQ(64, 1, 0), RETK(ERR | 1),
        ST(0x81, 0), ST(0x87, 0), JEQ(64, 1, 0), RETK(ERR | 2),
        ST(0x84, 0), JEQ((uint32_t)-64, 1, 0), RETK(ERR | 3),
        JP(0x25, (uint32_t)-64, 0, 1), RETK(ERR | 4), JP(0x35, (uint32_t)-64, 1, 0), RETK(ERR | 5),
        JP(0x45, 0x3f, 0, 1), RETK(ERR | 6), JP(0x2d, 0, 1, 0), RETK(ERR | 7), JP(0x3d, 0, 1, 0), RETK(ERR | 8),
        JP(0x4d, 0, 1, 0), RETK(ERR | 9), JP(0x1d, 0, 0, 1), RETK(ERR | 10),
        ST(0x05, 1), RETK(ERR | 11), ST(0x00, ERR | 123), ST(0x16, 0),
    };
    nnp();
    if (install(f, N(f), 0)) return 200;
    return syscall(SYS_getppid) == -1 && errno == 123 ? 0 : errno;
}
static int div_x0(void) { // X = 0으로 나누면 답이 0(스레드 끝내기)
    struct insn f[] = { LDW(0), JEQ(SYS_getppid, 1, 0), RETK(ALLOW), ST(0x01, 0), ST(0x3c, 0), RETK(ALLOW) };
    nnp();
    if (install(f, N(f), 0)) return 1;
    syscall(SYS_getppid);
    return 2;
}

// ---- 물려받기, TSYNC ----
static char self[256];
static int inherit_fork(void) {
    act(ERR | 9);
    pid_t p = fork();
    if (p == 0) _exit(syscall(SYS_getppid) == -1 && errno == 9 ? 0 : 1);
    int st; waitpid(p, &st, 0);
    return WEXITSTATUS(st);
}
static void *t_errno(void *a) { (void)a; return (void *)(long)(syscall(SYS_getppid) == -1 ? errno : 0); }
static int inherit_thread(void) {
    act(ERR | 9);
    pthread_t t; void *r;
    pthread_create(&t, NULL, t_errno, NULL);
    pthread_join(t, &r);
    return (long)r == 9 ? 0 : 1;
}
static int inherit_exec(void) {
    act(ERR | 9);
    execl(self, self, "is-blocked", (char *)0);
    return 3;
}
static pthread_barrier_t b1, b2;
static void *t_sync(void *a) {
    if (a) { struct insn f[] = { RETK(ALLOW) }; nnp(); install(f, 1, 0); }
    long tid = syscall(SYS_gettid);
    __atomic_store_n(&seen, (int)tid, __ATOMIC_SEQ_CST);
    pthread_barrier_wait(&b1);
    pthread_barrier_wait(&b2);
    long e = syscall(SYS_getppid) == -1 ? errno : 0;
    if (prctl(PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) == 1) e |= 0x100;
    return (void *)e;
}
static int tsync(int diverge, unsigned flags, int *ret) {
    pthread_barrier_init(&b1, NULL, 2); pthread_barrier_init(&b2, NULL, 2);
    pthread_t t; void *r;
    pthread_create(&t, NULL, t_sync, diverge ? "" : NULL);
    pthread_barrier_wait(&b1);
    struct insn f[] = { NRTHEN(SYS_getppid, ERR | 44) };
    nnp();
    errno = 0;
    *ret = install(f, N(f), flags);
    pthread_barrier_wait(&b2);
    pthread_join(t, &r);
    return (int)(long)r;
}
static int tsync_ok(void) { int r, e = tsync(0, 1, &r); return r == 0 && e == (0x100 | 44) ? 0 : 1; }
static int tsync_off(void) { int r, e = tsync(0, 0, &r); return r == 0 && e == 0 ? 0 : 1; }
static int tsync_diverged(void) {
    int r, e = tsync(1, 1, &r);
    if (r != seen || r <= 0) return 1; // 맞추지 못한 스레드 번호
    if (e != 0x100) return 2;
    return syscall(SYS_getppid) == -1 ? 3 : 0; // 실패하면 나에게도 안 붙어요.
}
static int tsync_esrch(void) { int r; tsync(1, 1 | 16, &r); return r == -1 ? 0 : 1; }

// ---- strict, int 0x80 ----
static int strict_ok(void) {
    int p[2]; char c = 'x';
    if (pipe(p)) return 1;
    if (prctl(PR_SET_SECCOMP, 1)) return 2;
    if (syscall(SYS_write, p[1], &c, 1) != 1 || syscall(SYS_read, p[0], &c, 1) != 1) syscall(SYS_exit, 3);
    syscall(SYS_exit, 0);
    return 4;
}
static int strict_kill(void) { sec(0, 0, NULL); syscall(SYS_getpid); syscall(SYS_exit, 1); return 1; }
static int strict_after_filter(void) {
    act(ERR | 1);
    return sec(0, 0, NULL) == -1 && errno == EINVAL && prctl(PR_GET_SECCOMP) == 2 ? 0 : 1;
}
static long int80(long nr) { long r; __asm__ volatile("int $0x80" : "=a"(r) : "a"(nr), "D"(0), "S"(0), "d"(0) : "rcx", "r11", "memory"); return r; }
static int native_kill(void) {
    struct insn f[] = { RETK(ALLOW) };
    int80(9); // 거르개가 없을 때는 끝나지 않아요.
    nnp();
    install(f, 1, 0);
    signal(SIGSYS, SIG_IGN);
    int80(9);
    return 1;
}

// ---- no_new_privs, 사용자 바꾸기 ----
static int nnp_rules(void) {
    if (prctl(PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) != 0) return 1;
    if (prctl(PR_SET_NO_NEW_PRIVS, 0, 0, 0, 0) != -1 || errno != EINVAL) return 2;
    if (prctl(PR_SET_NO_NEW_PRIVS, 1, 1, 0, 0) != -1 || errno != EINVAL) return 3;
    nnp();
    if (prctl(PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) != 1) return 4;
    if (prctl(PR_SET_NO_NEW_PRIVS, 0, 0, 0, 0) != -1) return 5;
    pid_t p = fork();
    if (p == 0) { execl(self, self, "nnp", (char *)0); _exit(9); }
    int st; waitpid(p, &st, 0);
    return WEXITSTATUS(st) == 1 ? 0 : 6;
}
static char suid_path[64];
static int suid_plain(void) { setgid(1000); setuid(1000); execl(suid_path, suid_path, "euid", (char *)0); return 9; }
static int suid_nnp(void) { if (setgid(1000) || setuid(1000)) return 8; nnp(); execl(suid_path, suid_path, "euid", (char *)0); return 9; }

// ---- pdeathsig, subreaper ----
static int pdeath(void) {
    int p[2]; char c = 0;
    if (pipe(p)) return 1;
    pid_t mid = fork();
    if (mid == 0) {
        if (fork() == 0) {
            int v = -1;
            sigset_t s; sigemptyset(&s); sigaddset(&s, SIGUSR1); sigprocmask(SIG_BLOCK, &s, NULL);
            prctl(PR_SET_PDEATHSIG, SIGUSR1);
            prctl(PR_GET_PDEATHSIG, &v);
            pid_t k = fork();
            if (k == 0) { int w = -1; prctl(PR_GET_PDEATHSIG, &w); _exit(w); } // fork한 아이는 물려받지 않아요.
            int st; waitpid(k, &st, 0);
            write(p[1], "r", 1);
            struct timespec t = { 5, 0 };
            int got = sigtimedwait(&s, NULL, &t);
            write(p[1], v == SIGUSR1 && st == 0 && got == SIGUSR1 ? "y" : "n", 1);
            _exit(0);
        }
        read(p[0], &c, 1);
        _exit(0);
    }
    waitpid(mid, NULL, 0);
    read(p[0], &c, 1);
    if (prctl(PR_SET_PDEATHSIG, 65) != -1 || errno != EINVAL) return 3;
    return c == 'y' ? 0 : 2;
}
static int subreaper(void) {
    int v = -1, p[2], st;
    pid_t info[2];
    if (prctl(PR_SET_CHILD_SUBREAPER, 1) || prctl(PR_GET_CHILD_SUBREAPER, &v) || v != 1 || pipe(p)) return 1;
    pid_t mid = fork();
    if (mid == 0) {
        pid_t me = getpid();
        if (fork() == 0) {
            while (getppid() == me) usleep(10000);
            info[0] = getpid(); info[1] = getppid();
            write(p[1], info, sizeof info);
            _exit(7);
        }
        if (fork() == 0) _exit(5); // 아무도 안 데려간 좀비가 되어 넘어가요.
        usleep(200000);
        _exit(0);
    }
    if (waitpid(mid, &st, 0) != mid) return 2;
    if (read(p[0], info, sizeof info) != sizeof info || info[1] != getpid()) return 3;
    int codes = 0;
    for (int i = 0; i < 2; i++) { if (wait(&st) <= 0) return 4; codes += WEXITSTATUS(st); }
    if (codes != 12 || wait(&st) != -1 || errno != ECHILD) return 5;
    return 0;
}

// ---- 이름, dumpable, 그 밖의 prctl ----
static void *t_name(void *a) {
    char b[17] = "";
    prctl(PR_SET_NAME, "worker");
    prctl(PR_GET_NAME, b);
    return (void *)(long)(strcmp(b, "worker") == 0 && a);
}
static int names(void) {
    char b[17], c[32] = "";
    prctl(PR_SET_NAME, "0123456789abcdefXYZ");
    prctl(PR_GET_NAME, b);
    if (strcmp(b, "0123456789abcde")) return 1;
    pthread_t t; void *r;
    pthread_create(&t, NULL, t_name, "");
    pthread_join(t, &r);
    prctl(PR_GET_NAME, b);
    if (!r || strcmp(b, "0123456789abcde")) return 2;
    int fd = open("/proc/self/comm", O_RDONLY);
    int n = read(fd, c, 31);
    if (n != 16 || strncmp(c, "0123456789abcde\n", 16)) return 3;
    if (prctl(PR_SET_NAME, (char *)8) != -1 || errno != EFAULT) return 4;
    return 0;
}
static int dumpable(void) {
    if (prctl(PR_GET_DUMPABLE) != 1) return 1;
    if (prctl(PR_SET_DUMPABLE, 2) != -1 || errno != EINVAL) return 2;
    if (prctl(PR_SET_DUMPABLE, 0) || prctl(PR_GET_DUMPABLE) != 0 || prctl(PR_SET_DUMPABLE, 1)) return 3;
    if (setgid(1000) || setuid(1000)) return 4;
    if (prctl(PR_GET_DUMPABLE) != 0) return 5; // 권한을 버린 프로세스: 옛 비밀이 남아 있을 수 있어요.
    struct stat st;
    if (stat("/proc/self/environ", &st) || st.st_uid != 0) return 6;
    pid_t p = fork();
    if (p == 0) { execl(self, self, "dumpable", (char *)0); _exit(9); }
    int s; waitpid(p, &s, 0);
    return WEXITSTATUS(s) == 1 ? 0 : 7;
}
static int unreadable_exec(void) { // 실행만 되는(--x) 프로그램은 dumpable이 아니에요.
    setgid(1000); setuid(1000);
    execl("/tmp/cseccomp-x", "x", "dumpable", (char *)0);
    return 9;
}
static int prctl_misc(void) {
    if (prctl(PR_SET_TIMERSLACK, 1234) || prctl(PR_GET_TIMERSLACK) != 1234) return 1;
    if (prctl(PR_SET_TIMERSLACK, 0) || prctl(PR_GET_TIMERSLACK) != 50000) return 2;
    if (prctl(PR_CAPBSET_READ, 0) != 1 || prctl(PR_CAPBSET_READ, 99) != -1 || errno != EINVAL) return 3;
    if (prctl(PR_GET_KEEPCAPS) != 0 || prctl(PR_SET_KEEPCAPS, 5) != -1 || errno != EINVAL) return 4;
    int v = 0;
    if (prctl(PR_GET_TSC, &v) || v != 1) return 5;
    if (prctl(12345, 0, 0, 0, 0) != -1 || errno != EINVAL) return 6;
    if (prctl(PR_CAP_AMBIENT, 4, 0, 0, 0) || prctl(PR_CAP_AMBIENT, 1, 0, 0, 0)) return 7;
    if (syscall(SYS_personality, 0xffffffffUL) != 0 || syscall(SYS_personality, 0) != 0) return 8;
    return 0;
}
static int no_pretend(void) { // 못 하는 것을 했다고 하지 않아요(Ferrox만: 리눅스는 진짜로 해요).
    if (prctl(PR_CAPBSET_DROP, 21) != -1 || errno != EPERM) return 1;
    if (prctl(PR_SET_KEEPCAPS, 1) != -1 || errno != EPERM) return 2;
    if (prctl(PR_CAP_AMBIENT, 2, 0, 0, 0) != -1 || errno != EPERM) return 3;
    if (prctl(PR_SET_SECUREBITS, 1) != -1 || errno != EPERM) return 4;
    if (syscall(SYS_personality, 0x0400000) != -1 || errno != EINVAL) return 5; // READ_IMPLIES_EXEC
    uint32_t h[2] = { 0x20080522, 0 }, d[6];
    if (syscall(SYS_capget, h, d)) return 6;
    d[0] &= ~1u;
    if (syscall(SYS_capset, h, d) != -1 || errno != EPERM) return 7;
    if (sec(3, 0, d) != -1 || errno != EINVAL) return 8; // GET_NOTIF_SIZES
    uint32_t a = NOTIF;
    if (sec(2, 0, &a) != -1 || errno != EOPNOTSUPP) return 9;
    struct insn f[] = { RETK(ALLOW) };
    nnp();
    if (install(f, 1, 8) != -1 || errno != EINVAL) return 10; // NEW_LISTENER
    return 0;
}
static int caps(void) {
    uint32_t h[2] = { 0, 0 }, d[6];
    if (syscall(SYS_capget, h, NULL) != 0 || h[0] != 0x20080522) return 1;
    if (syscall(SYS_capget, h, d) || !(d[0] & 1) || !(d[1] & 1)) return 2;
    if (syscall(SYS_capset, h, d)) return 3;
    h[1] = 99999;
    if (syscall(SYS_capget, h, d) != -1 || errno != ESRCH) return 4;
    h[1] = 1;
    if (syscall(SYS_capset, h, d) != -1 || errno != EPERM) return 5;
    h[1] = 0;
    if (setgid(1000) || setuid(1000)) return 6;
    if (syscall(SYS_capget, h, d) || d[0] || d[1] || d[3] || d[4]) return 7;
    if (syscall(SYS_capset, h, d)) return 8;
    d[0] = d[1] = 1;
    return syscall(SYS_capset, h, d) == -1 && errno == EPERM ? 0 : 9;
}
static int status_has(const char *line) {
    char b[8192] = "\n";
    int fd = open("/proc/self/status", O_RDONLY), n = 1, r;
    while ((r = read(fd, b + n, sizeof b - 1 - n)) > 0) n += r;
    b[n] = 0; close(fd);
    return strstr(b, line) != NULL;
}
static int status_lines(void) {
    if (!status_has("\nNoNewPrivs:\t0\n") || !status_has("\nSeccomp:\t0\n") || !status_has("\nSeccomp_filters:\t0\n")) return 1;
    act(ERR | 1); act(ERR | 1);
    return status_has("\nNoNewPrivs:\t1\n") && status_has("\nSeccomp:\t2\n") && status_has("\nSeccomp_filters:\t2\n") ? 0 : 2;
}
static int avail(void) {
    uint32_t a[] = { KILLP, KILLT, TRAP, ERR, TRACE, LOGIT, ALLOW };
    for (unsigned i = 0; i < N(a); i++) if (sec(2, 0, &a[i])) return 1 + i;
    uint32_t bad = 0x12340000;
    return sec(2, 0, &bad) == -1 && errno == EOPNOTSUPP ? 0 : 20;
}
// 스레드 하나가 스레드를 계속 만드는 동안 TSYNC로 붙여요. 거르개를 피한 스레드가 있으면 안 돼요.
static volatile int stop_making, escaped, synced;
static void *t_probe(void *a) {
    (void)a;
    int before = synced;
    long r = syscall(SYS_getppid);
    if (before && r != -1) escaped++;
    return NULL;
}
static void *t_maker(void *a) {
    (void)a;
    while (!stop_making) { pthread_t t; if (pthread_create(&t, NULL, t_probe, NULL) == 0) pthread_join(t, NULL); }
    return NULL;
}
static int tsync_race(void) {
    pthread_t m[3];
    for (int i = 0; i < 3; i++) pthread_create(&m[i], NULL, t_maker, NULL);
    usleep(100000);
    struct insn f[] = { NRTHEN(SYS_getppid, ERR | 44) };
    nnp();
    int r = install(f, N(f), 1);
    synced = 1;
    usleep(300000);
    stop_making = 1;
    for (int i = 0; i < 3; i++) pthread_join(m[i], NULL);
    return r == 0 && escaped == 0 ? 0 : 1;
}

static double per_call(int n) {
    struct timespec a, b;
    double best = 1e9;
    for (int k = 0; k < 5; k++) {
        clock_gettime(CLOCK_MONOTONIC, &a);
        for (int i = 0; i < n; i++) syscall(SYS_getppid);
        clock_gettime(CLOCK_MONOTONIC, &b);
        double ns = ((b.tv_sec - a.tv_sec) * 1e9 + (b.tv_nsec - a.tv_nsec)) / n;
        if (ns < best) best = ns;
    }
    return best;
}
static void bench_filter(const char *name, int reads_args) {
    // 48번 견주고 통과시키는 거르개(명령 50개). reads_args면 인자를 봐서 "늘 통과" 표를 못 써요.
    struct insn f[50];
    f[0] = (struct insn)LDW(reads_args ? 16 : 0);
    for (int i = 1; i < 49; i++) f[i] = (struct insn)JEQ(0x7000 + i, 0, 0);
    f[49] = (struct insn)RETK(ALLOW);
    pid_t p = fork();
    if (p == 0) { nnp(); if (install(f, 50, 0)) _exit(1); printf("bench %s %.0f ns\n", name, per_call(20000)); fflush(stdout); _exit(0); }
    waitpid(p, NULL, 0);
}

// `sandbox` 정책 세션 안에서: 거르개는 정책 위에 겹치기만 하고, 정책을 느슨하게 하지 못해요.
static int policy_still_denies(void) {
    if (open("/etc/seccomp48", O_WRONLY | O_CREAT, 0600) != -1 || errno != EACCES) return 1;
    struct insn f[] = { NRTHEN(SYS_getppid, ERR | 9) }; // open은 통과시키는 거르개
    if (install(f, N(f), 0)) return 2; // root라 no_new_privs가 없어도 돼요.
    if (open("/etc/seccomp48", O_WRONLY | O_CREAT, 0600) != -1 || errno != EACCES) return 3;
    if (syscall(SYS_getppid) != -1 || errno != 9) return 4;
    if (kill(1, 0) != -1 || errno != EPERM) return 5;
    return 0;
}
static int in_policy(void) {
    expect("policy_still_denies", policy_still_denies, 0);
    expect("policy_kill_process", a_killp, -SIGSYS);
    expect("policy_trap_handler", trap_handler, 0);
    expect("policy_inherit_exec", inherit_exec, 0);
    expect("policy_tsync", tsync_ok, 0);
    expect("policy_native_killed", native_kill, -SIGSYS);
    expect("policy_subreaper", subreaper, 0);
    printf("cseccomp policy: %d ok, %d fail\n", oks, fails);
    return fails != 0;
}

int main(int argc, char **argv) {
    struct utsname u;
    uname(&u);
    ferrox = strstr(u.release, "ferrox") != NULL;
    int n = readlink("/proc/self/exe", self, sizeof self - 1);
    self[n > 0 ? n : 0] = 0;
    if (argc > 1 && !strcmp(argv[1], "is-blocked")) return syscall(SYS_getppid) == -1 && errno == 9 ? 0 : 1;
    if (argc > 1 && !strcmp(argv[1], "nnp")) return prctl(PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0);
    if (argc > 1 && !strcmp(argv[1], "euid")) return geteuid() == 0 ? 10 : 20;
    if (argc > 1 && !strcmp(argv[1], "dumpable")) return prctl(PR_GET_DUMPABLE);
    if (argc > 1 && !strcmp(argv[1], "act")) { act((uint32_t)strtoul(argv[2], NULL, 0)); return 0; } // 기록 시험용
    if (argc > 1 && !strcmp(argv[1], "native")) return native_kill();
    if (argc > 1 && !strcmp(argv[1], "flood")) { for (int i = 0; i < 5000; i++) if (i) syscall(SYS_getppid); else act(LOGIT); return 0; }
    if (argc > 2 && !strcmp(argv[1], "nnp-exec")) { nnp(); execv(argv[2], argv + 2); return 9; }
    if (argc > 1 && !strcmp(argv[1], "policy")) return in_policy();
    if (argc > 1 && !strcmp(argv[1], "bench")) {
        printf("bench none %.0f ns\n", per_call(20000));
        fflush(stdout);
        bench_filter("filter50-cached", 0);
        bench_filter("filter50-run", 1);
        return 0;
    }
    char cmd[1024];
    strcpy(suid_path, "/tmp/cseccomp-suid");
    snprintf(cmd, sizeof cmd, "cp %s %s && chown 0:0 %s && chmod 4755 %s && cp %s /tmp/cseccomp-x && chmod 711 /tmp/cseccomp-x",
             self, suid_path, suid_path, suid_path, self);
    system(cmd);

    expect("bpf_checker", bad_programs, 0);
    expect("path_limit", path_limit, 7);
    expect("many_small", many_small, 0);
    expect("need_privs", need_privs, 0);
    expect("errno", a_errno, 0);
    expect("errno_zero", a_errno0, 0);
    expect("errno_cap", a_errno_cap, 0);
    expect("kill_process", a_killp, -SIGSYS);
    expect("kill_thread_last", a_killt, -SIGSYS);
    expect("trap_default", a_trap, -SIGSYS);
    expect("unknown_action", a_unknown, -SIGSYS);
    expect("trace_no_tracer", a_trace, 0);
    expect("notif_no_listener", a_notif, 0);
    expect("log", a_log, 0);
    expect("trap_handler", trap_handler, 0);
    expect("trap_blocked", trap_blocked, -SIGSYS);
    expect("trap_ignored", trap_ignored, -SIGSYS);
    expect("kill_process_threads", killp_threads, -SIGSYS);
    expect("kill_one_thread", killt_threads, 0);
    expect("old_filter_wins", p_strict_old, 0);
    expect("new_filter_wins", p_strict_new, 0);
    expect("same_action_newest", p_same_newest, 0);
    expect("kill_beats_errno", p_kill_errno, -SIGSYS);
    expect("killp_beats_killt", p_killp_first, -SIGSYS);
    expect("trap_beats_errno", p_trap_errno, -SIGSYS);
    expect("data_fields", data_fields, 0);
    expect("x32_number_seen", x32_seen, 0);
    expect("alu", alu, 0);
    expect("misc_insns", misc_insns, 0);
    expect("div_by_x_zero", div_x0, -SIGSYS);
    expect("inherit_fork", inherit_fork, 0);
    expect("inherit_thread", inherit_thread, 0);
    expect("inherit_exec", inherit_exec, 0);
    expect("tsync", tsync_ok, 0);
    expect("no_tsync", tsync_off, 0);
    expect("tsync_diverged", tsync_diverged, 0);
    expect("tsync_esrch", tsync_esrch, 0);
    expect("tsync_race", tsync_race, 0);
    expect("strict_ok", strict_ok, 0);
    expect("strict_kill", strict_kill, -SIGKILL);
    expect("strict_after_filter", strict_after_filter, 0);
    expect("nnp_rules", nnp_rules, 0);
    expect("suid_plain", suid_plain, 10);
    expect("suid_no_new_privs", suid_nnp, 20);
    expect("pdeathsig", pdeath, 0);
    expect("subreaper", subreaper, 0);
    expect("names", names, 0);
    expect("dumpable", dumpable, 0);
    expect("dumpable_unreadable_exec", unreadable_exec, 0);
    expect("prctl_misc", prctl_misc, 0);
    expect("caps", caps, 0);
    expect("status_lines", status_lines, 0);
    expect("action_avail", avail, 0);
    if (ferrox) {
        expect("no_pretend", no_pretend, 0);
        expect("user_limit", user_limit, 0);
        expect("native_int80_killed", native_kill, -SIGSYS);
    }
    unlink(suid_path);
    unlink("/tmp/cseccomp-x");
    printf("cseccomp: %d ok, %d fail\n", oks, fails);
    return fails != 0;
}
