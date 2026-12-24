/* 14단계: 보안 장치 시험. W^X, NX, ASLR, UMIP가 정말 켜져 있는지 봐요.
 *   csecure        모든 검사를 하고 "csecure: all N checks passed"를 찍어요.
 *   csecure addr   스택, brk 힙, mmap 주소를 한 줄로 찍어요(ASLR 확인용).
 *   csecure policy (38단계) 정책 안에서 돌려요: 실행할 메모리를 새로 만들 수 없고, exec 규칙 밖 파일은
 *                  PROT_EXEC로 올릴 수 없고, 우리 OS 자체 시스템 호출(int 0x80)도 몇 개만 돼요.
 *   csecure signed (51단계) 서명된 프로그램만 도는 곳(sandbox -S, 또는 ferrox.signed=enforce)에서 돌려요.
 *                  새 코드를 만들거나 들여오는 길(익명 메모리, mprotect, 공유 매핑, memfd, /tmp의 복사본)이
 *                  모두 EACCES여야 해요. /tmp에 쓸 수 있어야 하고, 경로 규칙 때문에 막힌 것과 헷갈리지 않게
 *                  exec 규칙은 /tmp까지 넓게 주세요: sandbox -S -r / -x / -w /tmp -- csecure signed
 *   csecure sharedro [파일]  (51단계) 읽기 전용으로 연 파일의 MAP_SHARED 매핑은 mprotect로 쓰기를 켤 수 없어요.
 *                  보통 사용자로, root의 파일(기본 /etc/hostname)에 돌려요. 파일 내용은 바꾸지 않아요: mprotect가
 *                  잘못 성공해도 이미 있던 바이트를 그대로 다시 쓸 뿐이에요. 리눅스에서도 모두 통과해요.
 *   csecure numbers (51단계) 넘칠 만큼 큰 크기·위치와 엉터리 ELF 헤더. 모두 오류로 끝나야 해요. 보통 사용자로 돌려요.
 * 리눅스와 다른 점: 리눅스는 W^X를 기본으로 강제하지 않고(검사 두 개가 FAIL),
 * UMIP가 막은 sgdt를 가짜 값으로 흉내 내 줘서 SIGSEGV가 안 나요(검사 하나가 FAIL). */
#define _GNU_SOURCE
#include <elf.h>
#include <errno.h>
#include <fcntl.h>
#include <setjmp.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/syscall.h>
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

/* (38단계) 우리 OS 자체 시스템 호출(int 0x80): rax = 번호, 돌려받은 값이 음수면 오류 번호 */
static long native(long nr, long a, long b) {
    long ret;
    __asm__ volatile("int $0x80" : "=a"(ret) : "a"(nr), "D"(a), "S"(b) : "memory", "rcx", "r11");
    return ret;
}

/* (38단계) 정책 안에서 하는 검사. 정책에 exec /bin/csecure가 있고 /tmp는 쓰기만 돼야 해요. */
static int policy_checks(const char *self) {
    void *rx = mmap(NULL, 4096, PROT_READ | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    check(rx == MAP_FAILED && errno == EACCES, "policy: anonymous memory cannot be mapped executable (EACCES)");
    unsigned char *jit = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    memcpy(jit, ret_code, sizeof ret_code);
    check(mprotect(jit, 4096, PROT_READ | PROT_EXEC) < 0 && errno == EACCES,
          "policy: written memory cannot be switched to executable (no JIT inside a policy)");
    int fd = open(self, O_RDONLY);
    void *ok = fd >= 0 ? mmap(NULL, 4096, PROT_READ | PROT_EXEC, MAP_PRIVATE, fd, 0) : MAP_FAILED;
    check(ok != MAP_FAILED, "policy: a file under an exec rule can be mapped executable");
    if (fd >= 0) close(fd);
    /* 같은 내용을 /tmp에 복사하면 exec 규칙 밖이라 실행할 수 있게 올릴 수 없어요(동적 로더로 돌리는 길). */
    int in = open(self, O_RDONLY), out = open("/tmp/csecure-copy", O_WRONLY | O_CREAT | O_TRUNC, 0755);
    char buf[4096];
    ssize_t n;
    while (in >= 0 && out >= 0 && (n = read(in, buf, sizeof buf)) > 0) write(out, buf, (size_t)n);
    if (in >= 0) close(in);
    if (out >= 0) close(out);
    fd = open("/tmp/csecure-copy", O_RDONLY);
    void *bad = fd >= 0 ? mmap(NULL, 4096, PROT_READ | PROT_EXEC, MAP_PRIVATE, fd, 0) : (void *)1;
    check(bad == MAP_FAILED && errno == EACCES, "policy: a copy in /tmp (outside exec rules) cannot be mapped executable");
    if (fd >= 0) close(fd);
    unlink("/tmp/csecure-copy");
    check(native(8, 0, 0) == getpid(), "policy: the Ferrox native getpid (int 0x80) still works");
    check(native(21, 0, 0) == -EACCES, "policy: the Ferrox native disk format call (int 0x80) is refused (EACCES)");
    check(native(5, (long)"/root", 5) == -EACCES, "policy: the Ferrox native directory list (int 0x80) is refused");
    printf("csecure policy: %d of %d checks passed\n", checks - failed, checks);
    return failed ? 1 : 0;
}

/* (51단계) 파일을 통째로 복사해요. 다 됐으면 1 */
static int copy_all(int in, int out) {
    char buf[4096];
    ssize_t n;
    while ((n = read(in, buf, sizeof buf)) > 0)
        if (write(out, buf, (size_t)n) != n) return 0;
    return n == 0;
}

/* (51단계) 자식에서 실행해 보고 왜 안 됐는지(errno) 돌려줘요. 0이면 실행됐어요("addr"은 0으로 끝나요).
 * path가 있으면 execve, 없으면 fd를 fexecve(execveat + AT_EMPTY_PATH)로. */
static int exec_errno(const char *path, int fd) {
    char *argv[] = {(char *)"csecure", (char *)"addr", NULL}, *envp[] = {NULL};
    pid_t pid = fork();
    if (pid == 0) {
        int null = open("/dev/null", O_WRONLY);
        if (null >= 0) dup2(null, 1);
        if (path) {
            /* 38단계: 정책 안에서는 argv[0]의 이름이 파일 이름과 같아야 해요. */
            argv[0] = (char *)path;
            execve(path, argv, envp);
        } else {
            fexecve(fd, argv, envp);
        }
        _exit(errno ? errno : 255);
    }
    int st = 0;
    waitpid(pid, &st, 0);
    return WIFEXITED(st) ? WEXITSTATUS(st) : 256 + WTERMSIG(st);
}

static int refused(void *p) {
    int e = errno;
    if (p != MAP_FAILED) munmap(p, 4096);
    return p == MAP_FAILED && e == EACCES;
}

/* (51단계) 서명된 프로그램만 도는 곳에서: 서명되지 않은 코드가 들어오는 길이 모두 막혔나요? */
static int signed_checks(const char *self) {
    const int RX = PROT_READ | PROT_EXEC, RW = PROT_READ | PROT_WRITE;
    const char *copy = "/tmp/csecure-signed";
    check(refused(mmap(NULL, 4096, RX, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0)), "signed: anonymous memory cannot be mapped executable (EACCES)");
    check(refused(mmap(NULL, 4096, RX, MAP_SHARED | MAP_ANONYMOUS, -1, 0)), "signed: anonymous shared memory cannot be mapped executable");
    unsigned char *jit = mmap(NULL, 4096, RW, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    memcpy(jit, ret_code, sizeof ret_code);
    check(mprotect(jit, 4096, RX) < 0 && errno == EACCES, "signed: written memory cannot be switched to executable (no JIT)");

    int fd = open(self, O_RDONLY);
    unsigned char *own = fd >= 0 ? mmap(NULL, 4096, RX, MAP_PRIVATE, fd, 0) : MAP_FAILED;
    check(own != MAP_FAILED && memcmp(own, "\177ELF", 4) == 0, "signed: the program's own (trusted) file can be mapped executable");
    /* 믿는 파일에서 올린 실행 코드도, 고친 다음 다시 실행하게 할 수는 없어요. */
    int back = -1;
    if (own != MAP_FAILED && mprotect(own, 4096, RW) == 0) {
        memcpy(own, ret_code, sizeof ret_code);
        back = mprotect(own, 4096, RX) < 0 ? errno : 0;
    }
    check(back == EACCES, "signed: trusted code that was made writable cannot become executable again");
    void *ro = fd >= 0 ? mmap(NULL, 4096, PROT_READ, MAP_PRIVATE, fd, 0) : MAP_FAILED;
    check(ro != MAP_FAILED && mprotect(ro, 4096, RX) < 0 && errno == EACCES, "signed: a read-only file mapping cannot be switched to executable");
    check(fd >= 0 && refused(mmap(NULL, 4096, RX, MAP_SHARED, fd, 0)), "signed: a shared mapping (MAP_SHARED) cannot be executable, even of a trusted file");
    check(exec_errno(self, -1) == 0, "signed: the trusted program itself still runs");

    /* 같은 내용의 복사본: 이미지에서 온 파일이 아니고 어느 목록에도 없으니 실행하면 안 돼요. */
    int out = open(copy, O_RDWR | O_CREAT | O_TRUNC, 0755);
    int copied = fd >= 0 && out >= 0 && lseek(fd, 0, SEEK_SET) == 0 && copy_all(fd, out);
    if (out >= 0) close(out);
    int e = copied ? exec_errno(copy, -1) : -1;
    printf("  (execve of the copy in /tmp: %s)\n", e < 0 ? "no copy" : e == 0 ? "IT RAN" : strerror(e));
    check(e == EACCES, "signed: a copy of a trusted program in /tmp cannot be run (EACCES)");
    int cfd = copied ? open(copy, O_RDONLY) : -1;
    check(cfd >= 0 && refused(mmap(NULL, 4096, RX, MAP_PRIVATE, cfd, 0)), "signed: that copy cannot be mapped executable (the dynamic loader trick)");
    if (cfd >= 0) close(cfd);
    unlink(copy);

    /* memfd: 디스크에 아무것도 남기지 않고 프로그램을 들여오는 흔한 길 */
    int mfd = (int)syscall(SYS_memfd_create, "csecure", 0);
    copied = mfd >= 0 && fd >= 0 && lseek(fd, 0, SEEK_SET) == 0 && copy_all(fd, mfd);
    check(copied && refused(mmap(NULL, 4096, RX, MAP_PRIVATE, mfd, 0)), "signed: a memfd cannot be mapped executable");
    char link[64];
    snprintf(link, sizeof link, "/proc/self/fd/%d", mfd);
    int e1 = copied ? exec_errno(NULL, mfd) : -1, e2 = copied ? exec_errno(link, -1) : -1;
    printf("  (fexecve of the memfd: %s; execve of %s: %s)\n", e1 == 0 ? "IT RAN" : strerror(e1), link, e2 == 0 ? "IT RAN" : strerror(e2));
    /* 까닭은 두 가지가 될 수 있어요: 서명이 없어서(EACCES), 또는 커널이 이름 없는 파일을 경로로 못 찾아서(ENOENT). */
    check((e1 == EACCES || e1 == ENOENT) && (e2 == EACCES || e2 == ENOENT), "signed: a program in a memfd cannot be run (fexecve, /proc/self/fd)");
    if (mfd >= 0) close(mfd);
    if (fd >= 0) close(fd);
    printf("csecure signed: %d of %d checks passed\n", checks - failed, checks);
    return failed ? 1 : 0;
}

/* (51단계) mprotect로 쓰기를 켜 봐요. 막혔으면(EACCES) 1. 잘못 성공하면 첫 바이트를 그대로 다시 써 보고(내용은 그대로예요)
 * 0을 돌려줘요. */
static int stays_readonly(volatile unsigned char *p, size_t n, const char *what) {
    if (mprotect((void *)p, n, PROT_READ | PROT_WRITE) < 0) return errno == EACCES;
    p[0] = p[0];
    printf("  (%s: mprotect made it WRITABLE and a write went through)\n", what);
    mprotect((void *)p, n, PROT_READ);
    return 0;
}

static int sharedro_checks(const char *path) {
    const int RW = PROT_READ | PROT_WRITE;
    const size_t PAGE = 4096;
    struct stat st;
    int fd = open(path, O_RDONLY);
    if (fd < 0 || fstat(fd, &st) < 0 || st.st_size == 0) {
        printf("csecure: cannot read %s (or it is empty): %s\n", path, strerror(errno));
        return 1;
    }
    printf("  (%s: owner %d, mode %o; running as uid %d)\n", path, (int)st.st_uid, (unsigned)st.st_mode & 07777, (int)geteuid());
    if (geteuid() != 0) { /* root는 언제나 열 수 있어요. */
        int wr = open(path, O_RDWR);
        check(wr < 0 && errno == EACCES, "shared: this user cannot open the file for writing");
        if (wr >= 0) close(wr);
    }
    unsigned char first = 0;
    check(pread(fd, &first, 1, 0) == 1, "shared: this user can read the file");
    /* 두 쪽을 붙여요. 파일이 짧으면 둘째 쪽은 건드리지 않아요(파일 끝 뒤는 붙어 있지 않아요). */
    unsigned char *p = mmap(NULL, 2 * PAGE, PROT_READ, MAP_SHARED, fd, 0);
    check(p != MAP_FAILED && p[0] == first, "shared: a read-only MAP_SHARED mapping of it works");
    check(mmap(NULL, PAGE, RW, MAP_SHARED, fd, 0) == MAP_FAILED && errno == EACCES, "shared: a writable MAP_SHARED mapping is refused (EACCES)");
    if (p == MAP_FAILED) goto done;
    check(stays_readonly(p, 2 * PAGE, "whole mapping"), "shared: mprotect cannot make the read-only mapping writable (EACCES)");
    check(stays_readonly(p, PAGE, "first page"), "shared: nor a part of it");
    pid_t pid = fork();
    if (pid == 0) _exit(stays_readonly(p, PAGE, "after fork") ? 0 : 1);
    int s = 0;
    waitpid(pid, &s, 0);
    check(WIFEXITED(s) && WEXITSTATUS(s) == 0, "shared: nor in a child after fork");
    munmap(p + PAGE, PAGE);
    check(stays_readonly(p, PAGE, "after munmap"), "shared: nor after a part was unmapped");
    unsigned char *none = mmap(NULL, PAGE, PROT_NONE, MAP_SHARED, fd, 0);
    int ok = none != MAP_FAILED && mprotect(none, PAGE, RW) < 0 && errno == EACCES;
    check(ok && mprotect(none, PAGE, PROT_READ) == 0 && none[0] == first, "shared: a PROT_NONE mapping can become readable, not writable");
    /* 막지 말아야 할 것: MAP_PRIVATE는 내 사본이라 써도 되고, 파일은 그대로예요. */
    unsigned char *mine = mmap(NULL, PAGE, PROT_READ, MAP_PRIVATE, fd, 0), now = 0;
    ok = mine != MAP_FAILED && mprotect(mine, PAGE, RW) == 0;
    if (ok) mine[0] = (unsigned char)(first ^ 0xff);
    check(ok && mine[0] != first && pread(fd, &now, 1, 0) == 1 && now == first, "private: a MAP_PRIVATE mapping can become writable, and the file does not change");
    /* 쓰기로 연 내 파일은 읽기로 붙였다가 쓰기로 바꿔도 돼요(리눅스와 같아요). */
    char name[] = "/tmp/csecure-shared-XXXXXX";
    int my = mkstemp(name);
    unsigned char *q = my >= 0 && write(my, "abc", 3) == 3 ? mmap(NULL, PAGE, PROT_READ, MAP_SHARED, my, 0) : MAP_FAILED;
    ok = q != MAP_FAILED && mprotect(q, PAGE, RW) == 0;
    if (ok) q[0] = 'X';
    check(ok && pread(my, &now, 1, 0) == 1 && now == 'X', "shared: a file opened read-write can still be switched to writable, and the write reaches it");
    if (my >= 0) {
        close(my);
        unlink(name);
    }
done:
    close(fd);
    printf("csecure sharedro: %d of %d checks passed\n", checks - failed, checks);
    return failed ? 1 : 0;
}

/* (51단계) 이상한 숫자: 아주 큰 크기와 위치, 헤더 숫자가 엉터리인 실행 파일. 모두 오류로 끝나고 커널은 멀쩡해야 해요. */
static int bad_elf(const char *what, uint64_t phoff, uint32_t type, uint64_t offset, uint64_t vaddr, uint64_t filesz, uint64_t memsz) {
    static unsigned char file[4096];
    const char *path = "/tmp/csecure-elf";
    memset(file, 0, sizeof file);
    Elf64_Ehdr *e = (Elf64_Ehdr *)file;
    memcpy(e->e_ident, ELFMAG, SELFMAG);
    e->e_ident[EI_CLASS] = ELFCLASS64;
    e->e_ident[EI_DATA] = ELFDATA2LSB;
    e->e_ident[EI_VERSION] = EV_CURRENT;
    e->e_type = type == PT_PHDR ? ET_DYN : ET_EXEC; /* 위치 독립이면 커널이 주소에 더하기를 해요. */
    e->e_machine = EM_X86_64;
    e->e_version = EV_CURRENT;
    e->e_entry = 0x401000;
    e->e_phoff = phoff;
    e->e_ehsize = sizeof *e;
    e->e_phentsize = sizeof(Elf64_Phdr);
    e->e_phnum = 1;
    Elf64_Phdr *p = (Elf64_Phdr *)(file + sizeof *e);
    p->p_type = type;
    p->p_flags = PF_R | PF_X;
    p->p_offset = offset;
    p->p_vaddr = vaddr;
    p->p_filesz = filesz;
    p->p_memsz = memsz;
    p->p_align = 4096;
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0755);
    int ok = fd >= 0 && write(fd, file, sizeof file) == (ssize_t)sizeof file;
    if (fd >= 0) close(fd);
    int got = ok ? exec_errno(path, -1) : -1;
    unlink(path);
    printf("  (%s: %s)\n", what, got <= 0 ? "IT RAN, or no file" : got > 255 ? "killed" : strerror(got));
    return got > 0;
}

static int number_checks(void) {
    const uint64_t TOP = ~0ull, PAGE = 4096;
    int fd = open("/etc/hostname", O_RDONLY), fails = 0;
    void *p = mmap(NULL, PAGE, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    const uint64_t sizes[] = {TOP, TOP - PAGE + 1, TOP / 2, 1ull << 47};
    for (int i = 0; i < 4; i++) {
        fails += syscall(SYS_mmap, NULL, sizes[i], PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0) == -1;
        fails += syscall(SYS_mmap, NULL, sizes[i], PROT_READ, MAP_SHARED, fd, 0) == -1;
        fails += syscall(SYS_mmap, p, sizes[i], PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0) == -1;
        fails += syscall(SYS_munmap, p, sizes[i]) == -1;
        fails += syscall(SYS_mprotect, p, sizes[i], PROT_READ) == -1;
    }
    check(fd >= 0 && fails == 20, "numbers: mmap, munmap and mprotect with a size near 2^64 fail (20 calls)");
    fails = 0;
    const uint64_t offsets[] = {TOP - PAGE + 1, TOP - 2 * PAGE + 1, 1ull << 63, (1ull << 63) - PAGE};
    for (int i = 0; i < 4; i++) {
        fails += syscall(SYS_mmap, NULL, 2 * PAGE, PROT_READ, MAP_PRIVATE, fd, offsets[i]) == -1;
        fails += syscall(SYS_mmap, NULL, 2 * PAGE, PROT_READ, MAP_SHARED, fd, offsets[i]) == -1;
        fails += syscall(SYS_mmap, NULL, 2 * PAGE, PROT_READ | PROT_EXEC, MAP_PRIVATE, fd, offsets[i]) == -1;
    }
    check(fails == 12, "numbers: mmap of a file at an offset near 2^63 or 2^64 fails (12 calls)");
    const uint64_t H = sizeof(Elf64_Ehdr);
    int bad = 0;
    bad += bad_elf("program headers at 2^64-1", TOP, PT_LOAD, 0, 0x400000, PAGE, PAGE);
    bad += bad_elf("program headers at 2^64-57", TOP - 56, PT_LOAD, 0, 0x400000, PAGE, PAGE);
    bad += bad_elf("segment at file offset 2^64-1", H, PT_LOAD, TOP, 0x400000, PAGE, PAGE);
    bad += bad_elf("segment of 2^64-1 bytes", H, PT_LOAD, 1, 0x400000, TOP, TOP);
    bad += bad_elf("segment ending at 2^64", H, PT_LOAD, 0, TOP - PAGE + 1, PAGE, PAGE);
    bad += bad_elf("loader path at file offset 2^64-1", H, PT_INTERP, TOP, 0, 16, 16);
    bad += bad_elf("header table at address 2^64-1", H, PT_PHDR, 0, TOP, 0, 0);
    check(bad == 7, "numbers: 7 programs with nonsense in their ELF headers are refused");
    if (fd >= 0) close(fd);
    printf("csecure numbers: %d of %d checks passed\n", checks - failed, checks);
    return failed ? 1 : 0;
}

int main(int argc, char **argv) {
    setvbuf(stdout, NULL, _IONBF, 0);
    if (argc >= 2 && strcmp(argv[1], "addr") == 0) {
        print_addrs();
        return 0;
    }
    if (argc >= 2 && strcmp(argv[1], "policy") == 0) return policy_checks("/bin/csecure");
    if (argc >= 2 && strcmp(argv[1], "signed") == 0) return signed_checks(argc >= 3 ? argv[2] : "/bin/csecure");
    if (argc >= 2 && strcmp(argv[1], "numbers") == 0) return number_checks();
    if (argc >= 2 && strcmp(argv[1], "sharedro") == 0) return sharedro_checks(argc >= 3 ? argv[2] : "/etc/hostname");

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
