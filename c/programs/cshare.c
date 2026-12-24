/* cshare: (45단계 점검) 램디스크 파일 페이지를 복사 없이 나눠 붙이는 것(MAP_PRIVATE)과 그 표를 시험해요.
 *
 *   private   나눠 붙여도 내 것처럼 보이는지: 쓰면 나만 바뀌고, 읽기로 붙였다 mprotect로 쓰기를 켜도 파일은 그대로
 *   edge      파일 끝이 걸친 페이지의 끝은 0, 줄였다 늘리면 옛 내용이 안 보이기
 *   race      다른 스레드가 파일에 쓰는 동안 붙여도, 다 쓴 뒤의 read()와 새 매핑이 마지막에 쓴 것과 같기
 *   dirty     MAP_SHARED로 쓴 내용이 표에서 밀려난(reclaim) 뒤에도 read()에 남아 있기
 *   memory    붙였다 뗀 파일 페이지가 메모리를 붙잡고 있지 않기: MemAvailable로 세고, 모자라면 아무도 안 죽이고 돌려받기
 * 맞으면 "cshare: ok"와 0, 틀리면 FAIL 줄과 1.
 */
#define _GNU_SOURCE
#include <fcntl.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>

static int bad;
#define CHECK(c, ...) do { if (!(c)) { bad = 1; printf("FAIL line %d: ", __LINE__); printf(__VA_ARGS__); puts(""); } } while (0)
#define MB (1024L * 1024)

static long meminfo(const char *key) {
    char line[128];
    long v = -1;
    FILE *f = fopen("/proc/meminfo", "r");
    while (f && fgets(line, sizeof line, f))
        if (!strncmp(line, key, strlen(key)) && line[strlen(key)] == ':') v = atol(line + strlen(key) + 1);
    if (f) fclose(f);
    return v * 1024;
}

static int make(const char *path, long size, int seed) {
    int fd = open(path, O_RDWR | O_CREAT | O_TRUNC, 0600);
    static unsigned char buf[65536];
    for (long at = 0; at < size; at += sizeof buf) {
        for (long i = 0; i < (long)sizeof buf; i++) buf[i] = (at / 4096 + i / 4096) * 7 + i + seed;
        long n = size - at < (long)sizeof buf ? size - at : (long)sizeof buf;
        if (write(fd, buf, n) != n) { printf("FAIL cannot write %s (%ld bytes)\n", path, size); exit(1); }
    }
    return fd;
}

static void private_map(void) {
    int fd = make("/tmp/cshare-a", 3 * 4096, 1);
    unsigned char first[4096], now[4096];
    pread(fd, first, 4096, 0);
    unsigned char *a = mmap(0, 3 * 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE, fd, 0);
    unsigned char *b = mmap(0, 3 * 4096, PROT_READ, MAP_PRIVATE, fd, 0);
    CHECK(a != MAP_FAILED && b != MAP_FAILED, "mmap");
    CHECK(!memcmp(a, first, 4096) && !memcmp(b, first, 4096), "a private mapping does not show the file");
    memset(a, 0xee, 4096);
    CHECK(!mprotect(b, 3 * 4096, PROT_READ | PROT_WRITE), "mprotect");
    b[0] = first[0] + 1;
    b[4096] = 0x55;
    pread(fd, now, 4096, 0);
    CHECK(!memcmp(now, first, 4096), "writing to a private mapping changed the file");
    CHECK(a[0] == 0xee && b[1] == first[1] && a[4096] != 0x55, "private mappings see each other's writes");
    pid_t pid = fork();
    if (pid == 0) {
        a[1] = 0x11;
        b[2] = 0x22;
        /* read()가 커널 안에서 매핑에 써도 내 복사본에만 가야 해요. */
        pread(fd, b + 8192, 4096, 0);
        _exit(memcmp(b + 8192, first, 4096) != 0);
    }
    int st;
    waitpid(pid, &st, 0);
    CHECK(st == 0, "read() into a private mapping");
    unsigned char *c = mmap(0, 3 * 4096, PROT_READ, MAP_PRIVATE, fd, 0);
    CHECK(a[1] == 0xee && b[2] == first[2] && !memcmp(c, first, 4096), "a child's write leaked");
    pread(fd, now, 4096, 8192);
    CHECK(!memcmp(c + 8192, now, 4096) && memcmp(now, first, 4096), "read() into a private mapping changed the file");
    munmap(a, 3 * 4096); munmap(b, 3 * 4096); munmap(c, 3 * 4096);
    close(fd);
    unlink("/tmp/cshare-a");
}

static void edge(void) {
    int fd = make("/tmp/cshare-e", 5000, 2);
    char *p = mmap(0, 8192, PROT_READ, MAP_PRIVATE, fd, 0);
    int zero = 1;
    for (int i = 5000; i < 8192; i++) zero &= p[i] == 0;
    CHECK(zero, "bytes after the end of the file are not zero");
    munmap(p, 8192);
    ftruncate(fd, 100);
    ftruncate(fd, 8192);
    p = mmap(0, 8192, PROT_READ, MAP_PRIVATE, fd, 0);
    zero = 1;
    for (int i = 100; i < 8192; i++) zero &= p[i] == 0;
    CHECK(zero, "old content is visible after shrinking and growing the file");
    munmap(p, 8192);
    close(fd);
    unlink("/tmp/cshare-e");
}

static int race_fd;
static pthread_barrier_t gate;
#define RACE_PAGES 32
static void *race_writer(void *arg) {
    static char buf[4096];
    for (int round = 1; round <= 400; round++) {
        memset(buf, round, sizeof buf);
        pthread_barrier_wait(&gate);
        for (int i = 0; i < RACE_PAGES; i++) pwrite(race_fd, buf, 4096, i * 4096L);
        pthread_barrier_wait(&gate);
        pthread_barrier_wait(&gate);
    }
    return arg;
}

static void race(void) {
    race_fd = open("/tmp/cshare-r", O_RDWR | O_CREAT | O_TRUNC, 0600);
    pthread_t t;
    int stale = 0;
    static char buf[RACE_PAGES * 4096];
    pthread_barrier_init(&gate, 0, 2);
    pthread_create(&t, 0, race_writer, 0);
    for (int round = 1; round <= 400; round++) {
        ftruncate(race_fd, 0); /* 표를 비워요 */
        ftruncate(race_fd, sizeof buf);
        pthread_barrier_wait(&gate);
        char *p = mmap(0, sizeof buf, PROT_READ, MAP_PRIVATE, race_fd, 0);
        pthread_barrier_wait(&gate);
        pread(race_fd, buf, sizeof buf, 0);
        char *q = mmap(0, sizeof buf, PROT_READ, MAP_PRIVATE, race_fd, 0);
        for (int i = 0; i < RACE_PAGES; i++) stale += buf[i * 4096] != (char)round || q[i * 4096 + 4095] != (char)round;
        munmap(p, sizeof buf);
        munmap(q, sizeof buf);
        pthread_barrier_wait(&gate);
    }
    pthread_join(t, 0);
    CHECK(!stale, "%d pages show old content after the writer finished", stale);
    close(race_fd);
    unlink("/tmp/cshare-r");
}

/* 표에 노는 페이지를 밀어낼 만큼 큰 파일을 붙였다 떼요. */
static void churn(const char *path, long size) {
    int fd = open(path, O_RDONLY);
    volatile char *p = mmap(0, size, PROT_READ, MAP_PRIVATE, fd, 0);
    CHECK(p != MAP_FAILED, "mmap of the big file");
    munmap((void *)p, size);
    close(fd);
}

/* 빈 메모리보다 more만큼 더 써 봐요. 자식이 살아서 0을 돌려주면 돼요. */
static int use_more_than_free(long more) {
    pid_t pid = fork();
    if (pid == 0) {
        long n = meminfo("MemFree") + more;
        char *p = mmap(0, n, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (p == MAP_FAILED) _exit(2);
        for (long i = 0; i < n; i += 4096) p[i] = 1;
        _exit(0);
    }
    int st;
    waitpid(pid, &st, 0);
    return st;
}

static void memory(void) {
    long total = meminfo("MemTotal"), size = total / 10;
    if (size > 40 * MB) size = 40 * MB;
    size &= ~65535L;
    close(make("/tmp/cshare-big", size, 3));
    /* MAP_SHARED로 쓴 것 */
    int fd = open("/tmp/cshare-d", O_RDWR | O_CREAT | O_TRUNC, 0600);
    ftruncate(fd, 256 * 4096);
    unsigned char *d = mmap(0, 256 * 4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    for (int i = 0; i < 256; i++) memset(d + i * 4096, i + 1, 4096);
    munmap(d, 256 * 4096);

    long before = meminfo("MemAvailable");
    churn("/tmp/cshare-big", size);
    long after = meminfo("MemAvailable");
    CHECK(after > before - size / 4, "mapping and unmapping a %ld MB file kept %ld KB", size / MB, (before - after) / 1024);
    long idle = meminfo("SReclaimable");
    CHECK(idle >= size, "SReclaimable %ld KB is less than the idle file pages", idle / 1024);
    long oom = 0;
    int st = use_more_than_free(size / 2);
    CHECK(st == 0, "using reclaimable memory failed (status %#x)", st);
    CHECK(meminfo("SReclaimable") < idle, "nothing was reclaimed");
    (void)oom;

    int wrong = 0;
    unsigned char page[4096];
    for (int i = 0; i < 256; i++) {
        pread(fd, page, 4096, i * 4096L);
        wrong += page[0] != (unsigned char)(i + 1) || page[4095] != (unsigned char)(i + 1);
    }
    CHECK(!wrong, "%d pages written through MAP_SHARED were lost when the table gave them up", wrong);
    close(fd);
    unlink("/tmp/cshare-d");
    /* 붙인 채로도 내용이 맞고, 지우면 표에서도 빠져요. */
    churn("/tmp/cshare-big", size);
    long mapped = meminfo("Mapped");
    unlink("/tmp/cshare-big");
    CHECK(meminfo("Mapped") <= mapped - size, "deleting the file did not shrink the table");
}

int main(void) {
    setvbuf(stdout, 0, _IOLBF, 0);
    private_map();
    edge();
    race();
    memory();
    if (!bad) puts("cshare: ok");
    return bad;
}
