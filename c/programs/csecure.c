/* 14단계: 보안 장치 시험. W^X, NX, ASLR, UMIP가 정말 켜져 있는지 봐요.
 *   csecure        모든 검사를 하고 "csecure: all N checks passed"를 찍어요.
 *   csecure addr   스택, brk 힙, mmap 주소를 한 줄로 찍어요(ASLR 확인용).
 * 리눅스와 다른 점: 리눅스는 W^X를 기본으로 강제하지 않고(검사 두 개가 FAIL),
 * UMIP가 막은 sgdt를 가짜 값으로 흉내 내 줘서 SIGSEGV가 안 나요(검사 하나가 FAIL). */
#define _GNU_SOURCE
#include <errno.h>
#include <setjmp.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>
#include <cpuid.h>

static int checks, failed;
static void check(int ok, const char *what) {
    checks++;
    if (!ok) failed++;
    printf("  [%s] %s\n", ok ? "ok" : "FAIL", what);
}

static void print_addrs(void) {
    int local;
    void *brk_now = sbrk(0);
    void *m = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    printf("stack=%p brk=%p mmap=%p\n", (void *)&local, brk_now, m);
}

/* 자식에게 fn을 시키고, 어떤 시그널로 끝났는지 돌려줘요(정상 종료면 0) */
static int in_child(void (*fn)(void)) {
    pid_t pid = fork();
    if (pid == 0) {
        fn();
        _exit(0);
    }
    int st = 0;
    waitpid(pid, &st, 0);
    return WIFSIGNALED(st) ? WTERMSIG(st) : 0;
}

static const unsigned char ret_code[] = {0xb8, 42, 0, 0, 0, 0xc3}; /* mov eax, 42; ret */

static void run_on_stack(void) {
    unsigned char code[16];
    memcpy(code, ret_code, sizeof ret_code);
    ((int (*)(void))(void *)code)();
}

static void run_on_heap(void) {
    unsigned char *code = malloc(64);
    memcpy(code, ret_code, sizeof ret_code);
    ((int (*)(void))(void *)code)();
}

static void read_gdt(void) {
    unsigned char gdtr[10];
    __asm__ volatile("sgdt %0" : "=m"(gdtr));
}

/* 다른 프로그램(자기 자신)을 "addr"로 돌려 주소 한 줄을 받아요 */
static void addrs_of_new_process(const char *self, char *out, size_t n) {
    int p[2];
    pipe(p);
    pid_t pid = fork();
    if (pid == 0) {
        dup2(p[1], 1);
        execl(self, self, "addr", (char *)NULL);
        execlp("csecure", "csecure", "addr", (char *)NULL);
        _exit(127);
    }
    close(p[1]);
    ssize_t got = read(p[0], out, n - 1);
    out[got > 0 ? got : 0] = 0;
    close(p[0]);
    waitpid(pid, NULL, 0);
}

int main(int argc, char **argv) {
    setvbuf(stdout, NULL, _IONBF, 0);
    if (argc >= 2 && strcmp(argv[1], "addr") == 0) {
        print_addrs();
        return 0;
    }

    void *rwx = mmap(NULL, 4096, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    check(rwx == MAP_FAILED && errno == EACCES, "W^X: mmap with write+execute is refused (EACCES)");
    unsigned char *jit = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    check(mprotect(jit, 4096, PROT_READ | PROT_WRITE | PROT_EXEC) < 0 && errno == EACCES,
          "W^X: mprotect to write+execute is refused (EACCES)");
    memcpy(jit, ret_code, sizeof ret_code);
    int r = -1;
    if (mprotect(jit, 4096, PROT_READ | PROT_EXEC) == 0) r = ((int (*)(void))(void *)jit)();
    check(r == 42, "write first, then switch to read+execute: allowed and runs (how a JIT works)");
    check(in_child(run_on_stack) == SIGSEGV, "NX: running code on the stack stops with SIGSEGV");
    check(in_child(run_on_heap) == SIGSEGV, "NX: running code on the heap stops with SIGSEGV");
    unsigned ea, eb, ec, ed;
    int has_umip = __get_cpuid_count(7, 0, &ea, &eb, &ec, &ed) && (ec & (1 << 2));
    if (!has_umip) printf("  (this CPU has no UMIP: the next check only shows that sgdt runs)\n");
    check(has_umip ? in_child(read_gdt) == SIGSEGV : in_child(read_gdt) == 0, "UMIP: sgdt in a user program stops with SIGSEGV (kernel addresses stay hidden)");

    char a[128], b[128], c[128];
    addrs_of_new_process(argv[0], a, sizeof a);
    addrs_of_new_process(argv[0], b, sizeof b);
    addrs_of_new_process(argv[0], c, sizeof c);
    printf("  (run 1: %s", a);
    printf("  (run 2: %s", b);
    printf("  (run 3: %s", c);
    void *s1, *h1, *m1, *s2, *h2, *m2, *s3, *h3, *m3;
    int ok = sscanf(a, "stack=%p brk=%p mmap=%p", &s1, &h1, &m1) == 3 && sscanf(b, "stack=%p brk=%p mmap=%p", &s2, &h2, &m2) == 3 &&
             sscanf(c, "stack=%p brk=%p mmap=%p", &s3, &h3, &m3) == 3;
    check(ok && !(s1 == s2 && s2 == s3), "ASLR: the stack is somewhere else in each new program");
    check(ok && !(h1 == h2 && h2 == h3), "ASLR: the brk heap starts somewhere else in each new program");
    check(ok && !(m1 == m2 && m2 == m3), "ASLR: mmap memory is somewhere else in each new program");

    if (failed) printf("csecure: %d of %d checks FAILED\n", failed, checks);
    else printf("csecure: all %d checks passed\n", checks);
    return failed != 0;
}
