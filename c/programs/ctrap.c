/* 48단계: CPU 예외가 진짜 시그널이 되는지 봐요.
 *   ctrap          모든 항목
 *   ctrap NAME     NAME 하나를 이 프로세스에서 그대로 터뜨려요(커널 메시지를 볼 때): segv fpe ill int3 stack ss tf
 * 같은 프로그램을 진짜 리눅스에서도 돌려서 기대값을 맞췄어요. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <setjmp.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <ucontext.h>
#include <unistd.h>

static int oks, fails;
#define CHECK(name, cond, ...) do { \
    if (cond) { oks++; printf("ok %s\n", name); } \
    else { fails++; printf("FAIL %s ", name); printf(__VA_ARGS__); printf("\n"); } \
    fflush(stdout); } while (0)

static sigjmp_buf env;
static volatile sig_atomic_t got_sig, got_code, hits;
static void *volatile got_addr;
static volatile long got_trapno, got_err, got_cr2, got_rip;

static void jump(int sig, siginfo_t *si, void *uc_) {
    ucontext_t *uc = uc_;
    got_sig = sig; got_code = si->si_code; got_addr = si->si_addr;
    got_trapno = uc->uc_mcontext.gregs[REG_TRAPNO]; got_err = uc->uc_mcontext.gregs[REG_ERR];
    got_cr2 = uc->uc_mcontext.gregs[REG_CR2]; got_rip = uc->uc_mcontext.gregs[REG_RIP];
    siglongjmp(env, 1);
}

static void on(int sig, void (*f)(int, siginfo_t *, void *), int flags) {
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = f; sa.sa_flags = SA_SIGINFO | flags;
    sigaction(sig, &sa, 0);
}

static void clear(void) { got_sig = got_code = 0; got_addr = 0; got_trapno = got_err = got_cr2 = got_rip = -1; }
#define TRY(code) do { clear(); if (!sigsetjmp(env, 1)) { code; } } while (0)

/* ---- 일부러 터뜨리는 것들 ---- */
#define NOINLINE __attribute__((noinline))
static NOINLINE void do_segv(void) { __asm__ volatile("movl $1,(%0)" :: "r"(8l) : "memory"); }
static NOINLINE void do_fpe(void) { __asm__ volatile("xor %%edx,%%edx; mov $1,%%eax; xor %%ecx,%%ecx; div %%ecx" ::: "eax", "ecx", "edx", "cc"); }
static NOINLINE void do_ill(void) { __asm__ volatile("ud2"); }
static NOINLINE void do_int3(void) { __asm__ volatile("int3"); }
static NOINLINE void do_icebp(void) { __asm__ volatile(".byte 0xf1"); }
static NOINLINE void do_gp(void) { __asm__ volatile("hlt"); }
/* 정규형이 아닌 스택 주소에 push. 진짜 CPU는 #SS(SIGBUS), QEMU TCG는 페이지 폴트(SIGSEGV)를 내요. */
static NOINLINE void do_ss(void) {
    __asm__ volatile("mov %%rsp,%%rbx; movabs $0x8000000000001000,%%rax; mov %%rax,%%rsp; push %%rax; mov %%rbx,%%rsp" ::: "rax", "rbx", "memory");
}
static NOINLINE void do_tf(void) { __asm__ volatile("pushfq; orq $0x100,(%%rsp); popfq; nop; nop; nop" ::: "cc", "memory"); }
static NOINLINE void do_x87(void) {
    unsigned short cw = 0x037f & ~4; /* 0으로 나누기(ZM)만 풀어요 */
    __asm__ volatile("fninit; fldcw %0; fld1; fldz; fdivrp; fwait" :: "m"(cw));
}
static int recurse(int n) { volatile char pad[4096]; pad[0] = n; return n < 0 ? 0 : recurse(n + 1) + pad[0]; }
static NOINLINE void do_stack(void) { recurse(0); }

/* 자식에서 f를 돌리고 wait 상태를 돌려줘요. */
static int in_child(void (*f)(void)) {
    fflush(stdout);
    pid_t p = fork();
    if (p == 0) {
        struct rlimit no = {0, 0};
        setrlimit(RLIMIT_CORE, &no);
        f();
        _exit(77);
    }
    int st = -1;
    waitpid(p, &st, 0);
    return st;
}
#define DIES(name, f, sig) do { int st = in_child(f); \
    CHECK(name, WIFSIGNALED(st) && WTERMSIG(st) == (sig), "status 0x%x want signal %d", st, sig); } while (0)

/* ---- 처리 함수를 달고 죽는 경우 ---- */
static void segv_blocked(void) {
    on(SIGSEGV, jump, 0);
    sigset_t s; sigemptyset(&s); sigaddset(&s, SIGSEGV); sigprocmask(SIG_BLOCK, &s, 0);
    if (!sigsetjmp(env, 0)) do_segv();
    _exit(1); /* 처리 함수가 불렸어요: 틀렸어요 */
}
static void segv_ignored(void) { signal(SIGSEGV, SIG_IGN); do_segv(); }
static void segv_in_handler_(int s, siginfo_t *i, void *u) { (void)s; (void)i; (void)u; do_segv(); }
static void segv_in_handler(void) { on(SIGSEGV, segv_in_handler_, 0); do_segv(); }
static void stack_no_alt(void) { on(SIGSEGV, jump, 0); do_stack(); }

/* 보호 페이지를 늘리며 이어 가기: 쓰레기 모으기, 커지는 배열이 쓰는 방법 */
static char *guard; static size_t opened;
static void grow(int sig, siginfo_t *si, void *uc) {
    (void)sig; (void)uc;
    char *a = si->si_addr;
    if (a < guard || a >= guard + 8 * 4096 || hits > 20) _exit(2);
    hits++;
    mprotect((char *)((uintptr_t)a & ~4095ul), 4096, PROT_READ | PROT_WRITE);
    opened++;
}

/* 명령을 건너뛰며 이어 가기 */
static void skip2(int sig, siginfo_t *si, void *uc_) {
    ucontext_t *uc = uc_;
    (void)si; got_sig = sig; hits++;
    uc->uc_mcontext.gregs[REG_RIP] += 2;
}
static volatile sig_atomic_t steps;
static void stepped(int sig, siginfo_t *si, void *uc_) {
    ucontext_t *uc = uc_;
    (void)sig; got_code = si->si_code;
    if (++steps == 5) uc->uc_mcontext.gregs[REG_EFL] &= ~0x100l;
}

static volatile int alt_ok;
static char altstack[65536] __attribute__((aligned(16)));
static void on_alt(int sig, siginfo_t *si, void *uc) {
    (void)uc; char here;
    got_sig = sig; got_code = si->si_code; got_addr = si->si_addr;
    alt_ok = &here >= altstack && &here < altstack + sizeof altstack;
    siglongjmp(env, 1);
}

static void *thread_segv(void *arg) {
    (void)arg;
    TRY(do_segv());
    return (void *)(intptr_t)got_sig;
}

int main(int argc, char **argv) {
    static const struct { const char *n; void (*f)(void); } one[] = {
        {"segv", do_segv}, {"fpe", do_fpe}, {"ill", do_ill}, {"int3", do_int3}, {"stack", do_stack}, {"ss", do_ss}, {"tf", do_tf}, {"gp", do_gp}};
    if (argc > 1) {
        for (unsigned i = 0; i < sizeof one / sizeof *one; i++)
            if (!strcmp(argv[1], one[i].n)) { one[i].f(); return 1; }
        return 2;
    }

    /* 1. 처리 함수가 까닭과 주소를 받아요 */
    on(SIGSEGV, jump, 0); on(SIGBUS, jump, 0); on(SIGFPE, jump, 0); on(SIGILL, jump, 0); on(SIGTRAP, jump, 0);
    TRY(do_segv());
    CHECK("segv_null", got_sig == SIGSEGV && got_code == SEGV_MAPERR && got_addr == (void *)8, "sig %d code %d addr %p", got_sig, got_code, got_addr);
    CHECK("segv_ucontext", got_trapno == 14 && (got_err & 6) == 6 && got_cr2 == 8, "trapno %ld err %ld cr2 %lx", got_trapno, got_err, got_cr2);
    char *ro = mmap(0, 8192, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    (void)*(volatile char *)ro;
    TRY(ro[100] = 1);
    CHECK("segv_accerr", got_sig == SIGSEGV && got_code == SEGV_ACCERR && got_addr == ro + 100, "sig %d code %d addr %p", got_sig, got_code, got_addr);
    TRY(ro[4096 + 5] = 1);
    CHECK("segv_accerr_untouched", got_sig == SIGSEGV && got_code == SEGV_ACCERR && got_addr == ro + 4101, "sig %d code %d addr %p", got_sig, got_code, got_addr);
    mprotect(ro, 8192, PROT_NONE);
    TRY((void)*(volatile char *)(ro + 7));
    CHECK("segv_prot_none", got_sig == SIGSEGV && got_code == SEGV_ACCERR && got_addr == ro + 7, "sig %d code %d addr %p", got_sig, got_code, got_addr);
    munmap(ro, 8192);
    TRY((void)*(volatile char *)(ro + 7));
    CHECK("segv_unmapped", got_sig == SIGSEGV && got_code == SEGV_MAPERR && got_addr == ro + 7, "sig %d code %d addr %p", got_sig, got_code, got_addr);
    TRY(((void (*)(void))(uintptr_t)altstack)());
    CHECK("segv_noexec", got_sig == SIGSEGV && got_code == SEGV_ACCERR && got_addr == altstack && (got_err & 16), "sig %d code %d addr %p err %ld", got_sig, got_code, got_addr, got_err);
    TRY((void)*(volatile char *)0xffffffff80000000ul);
    CHECK("segv_kernel_address", got_sig == SIGSEGV && got_code == SEGV_MAPERR && got_addr == (void *)0xffffffff80000000ul && (got_err & 1), "sig %d code %d addr %p err %ld", got_sig, got_code, got_addr, got_err);
    /* 진짜 CPU는 #GP(SI_KERNEL), QEMU TCG는 페이지 폴트(SEGV_MAPERR)로 알려요 */
    TRY((void)*(volatile char *)0x8000000000000000ul);
    CHECK("segv_noncanonical", got_sig == SIGSEGV && ((got_code == SI_KERNEL && got_trapno == 13) || (got_code == SEGV_MAPERR && got_trapno == 14)), "sig %d code %d trapno %ld", got_sig, got_code, got_trapno);
    TRY(do_gp());
    CHECK("segv_privileged", got_sig == SIGSEGV && got_code == SI_KERNEL && got_trapno == 13, "sig %d code %d trapno %ld", got_sig, got_code, got_trapno);
    TRY(do_fpe());
    CHECK("fpe_intdiv", got_sig == SIGFPE && got_code == FPE_INTDIV && got_addr == (void *)got_rip && got_trapno == 0, "sig %d code %d addr %p rip %lx", got_sig, got_code, got_addr, got_rip);
    TRY(do_x87());
    CHECK("fpe_x87_div", got_sig == SIGFPE && got_code == FPE_FLTDIV && got_trapno == 16, "sig %d code %d trapno %ld", got_sig, got_code, got_trapno);
    __asm__ volatile("fninit");
    TRY(do_ill());
    CHECK("ill_illopn", got_sig == SIGILL && got_code == ILL_ILLOPN && got_addr == (void *)got_rip && *(unsigned short *)got_rip == 0x0b0f, "sig %d code %d addr %p", got_sig, got_code, got_addr);
    TRY(do_int3());
    CHECK("trap_int3", got_sig == SIGTRAP && got_code == SI_KERNEL && got_trapno == 3 && ((unsigned char *)got_rip)[-1] == 0xcc, "sig %d code %d trapno %ld", got_sig, got_code, got_trapno);
    /* 0xf1: 진짜 CPU는 #DB. QEMU 8.2 TCG는 이 명령을 몰라서 #UD를 내요 */
    TRY(do_icebp());
    CHECK("trap_icebp", (got_sig == SIGTRAP && got_trapno == 1) || (got_sig == SIGILL && got_trapno == 6), "sig %d code %d trapno %ld", got_sig, got_code, got_trapno);

    /* 2. 처리 함수가 돌아가면 이어서 실행해요 */
    guard = mmap(0, 8 * 4096, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    on(SIGSEGV, grow, 0); hits = 0;
    for (int i = 0; i < 8 * 4096; i += 64) guard[i] = (char)(i >> 6);
    int good = 1;
    for (int i = 0; i < 8 * 4096; i += 64) good &= guard[i] == (char)(i >> 6);
    CHECK("grow_by_mprotect", good && hits == 8 && opened == 8, "hits %d", (int)hits);
    on(SIGILL, skip2, 0); hits = 0;
    for (int i = 0; i < 1000; i++) do_ill();
    CHECK("skip_ud2_1000", hits == 1000, "hits %d", (int)hits);
    on(SIGTRAP, stepped, 0); steps = 0;
    do_tf();
    for (volatile int i = 0; i < 50; i++);
    CHECK("single_step_self", steps == 5 && got_code == TRAP_TRACE, "steps %d code %d", (int)steps, got_code);
    on(SIGTRAP, jump, 0);

    /* 3. 스택이 넘쳐도 따로 둔 스택에서 처리해요 */
    stack_t ss = {.ss_sp = altstack, .ss_size = sizeof altstack};
    sigaltstack(&ss, 0);
    on(SIGSEGV, on_alt, SA_ONSTACK);
    for (int i = 0; i < 3; i++) {
        alt_ok = 0;
        TRY(do_stack());
        if (!alt_ok) break;
    }
    CHECK("stack_overflow_altstack", got_sig == SIGSEGV && alt_ok && labs((char *)got_addr - (char *)&argc) < 64l << 20, "sig %d alt %d addr %p", got_sig, alt_ok, got_addr);
    on(SIGBUS, jump, SA_ONSTACK);
    TRY(do_ss());
    CHECK("push_noncanonical_stack", (got_sig == SIGBUS && got_code == SI_KERNEL) || (got_sig == SIGSEGV && got_code == SEGV_MAPERR), "sig %d code %d trapno %ld", got_sig, got_code, got_trapno);
    ss.ss_flags = SS_DISABLE;
    sigaltstack(&ss, 0);
    on(SIGSEGV, jump, 0); on(SIGBUS, jump, 0);

    /* 4. 공유 파일 매핑에서 파일 끝 뒤는 SIGBUS */
    int fd = open("/tmp/ctrap.map", O_RDWR | O_CREAT | O_TRUNC, 0600);
    if (fd >= 0 && write(fd, "hi", 2) == 2) {
        char *m = mmap(0, 8192, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
        if (m != MAP_FAILED) {
            TRY((void)*(volatile char *)(m + 4096 + 3));
            CHECK("bus_past_eof", got_sig == SIGBUS && got_code == BUS_ADRERR && got_addr == m + 4099, "sig %d code %d addr %p", got_sig, got_code, got_addr);
            munmap(m, 8192);
        } else CHECK("bus_past_eof", 0, "mmap: %s", strerror(errno));
    }
    close(fd); unlink("/tmp/ctrap.map");

    /* 5. 다른 스레드에서 난 예외는 그 스레드가 처리해요 */
    pthread_t t; void *r = 0;
    pthread_create(&t, 0, thread_segv, 0); pthread_join(t, &r);
    CHECK("thread_segv_caught", (intptr_t)r == SIGSEGV, "%ld", (long)(intptr_t)r);

    /* 6. 처리 함수가 없으면 그 시그널로 끝나요 */
    signal(SIGSEGV, SIG_DFL); signal(SIGBUS, SIG_DFL); signal(SIGFPE, SIG_DFL); signal(SIGILL, SIG_DFL); signal(SIGTRAP, SIG_DFL);
    DIES("dies_segv", do_segv, SIGSEGV);
    DIES("dies_fpe", do_fpe, SIGFPE);
    DIES("dies_ill", do_ill, SIGILL);
    DIES("dies_int3", do_int3, SIGTRAP);
    DIES("dies_tf", do_tf, SIGTRAP);
    DIES("dies_gp", do_gp, SIGSEGV);
    DIES("dies_stack", do_stack, SIGSEGV);
    DIES("dies_stack_no_altstack", stack_no_alt, SIGSEGV);
    DIES("dies_segv_blocked", segv_blocked, SIGSEGV);
    DIES("dies_segv_ignored", segv_ignored, SIGSEGV);
    DIES("dies_segv_in_handler", segv_in_handler, SIGSEGV);
    int st = in_child(do_ss);
    CHECK("dies_noncanonical_stack", WIFSIGNALED(st) && (WTERMSIG(st) == SIGBUS || WTERMSIG(st) == SIGSEGV), "status 0x%x", st);

    printf("ctrap: %d ok, %d fail\n", oks, fails);
    return fails != 0;
}
