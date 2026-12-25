// (54단계) /disk에 크게 쓰는 빠르기와, 그동안 다른 프로그램이 얼마나 도는지 재요.
//   cdiskload write FILE KIB BLOCK        KIB만큼 BLOCK바이트씩 쓰고 fsync (걸린 시간)
//   cdiskload others FILE SECONDS BLOCK   쉬는 동안과 쓰는 동안을 견줘요: 계산(cpu), 램디스크 파일 열기(file), 1 ms 잠의 가장 긴 늦음(wake)
//                                         FILE이 -면 쓰는 대신 계산만 해요(디스크 말고 CPU를 나눠 쓰는 몫을 볼 때)
//   cdiskload append DIR                  여럿이 한 파일에 이어 써도 하나도 안 사라지고 안 섞이는지(O_APPEND, 함께 쓰는 번호, writev, 큰 쓰기)
//   cdiskload check DIR                   모아 둔 쓰기가 프로그램에게 전과 똑같이 보이는지(다시 읽기, 자르기, 이름, fsync, 꽉 찬 디스크)
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <time.h>
#include <unistd.h>

static double now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec + t.tv_nsec / 1e9; }

struct shared { volatile int phase; volatile long n[3][2]; volatile double worst[2]; volatile long written; };

static void fill(char *b, size_t n, unsigned seed) { for (size_t i = 0; i < n; i++) b[i] = (char)(i * 31 + seed); }

static int do_write(const char *path, long kib, long block) {
    char *b = malloc(block);
    int fd = open(path, O_CREAT | O_TRUNC | O_WRONLY, 0644);
    if (fd < 0) { perror(path); return 1; }
    double t0 = now();
    for (long done = 0; done < kib * 1024; done += block) {
        fill(b, block, done / block);
        ssize_t r = write(fd, b, block);
        if (r != block) { perror("write"); return 1; }
    }
    double t1 = now();
    if (fsync(fd)) { perror("fsync"); return 1; }
    double t2 = now();
    close(fd);
    printf("write %ld KiB by %ld: %.3f s, fsync %.3f s, %.2f MB/s\n", kib, block, t1 - t0, t2 - t1, kib * 1024 / 1e6 / (t2 - t0));
    return 0;
}

static void worker(int kind, struct shared *s) {
    volatile unsigned x = 1;
    for (;;) {
        int p = s->phase;
        if (p > 1) _exit(0);
        if (kind == 0) { for (int i = 0; i < 20000; i++) x = x * 1103515245 + 12345; }
        else if (kind == 1) { char c; int fd = open("/etc/passwd", O_RDONLY); if (fd >= 0) { if (read(fd, &c, 1) != 1) x++; close(fd); } }
        else {
            struct timespec ts = {0, 1000000};
            double a = now();
            nanosleep(&ts, 0);
            double late = now() - a - 0.001;
            if (p == s->phase && late > s->worst[p]) s->worst[p] = late;
        }
        if (p == s->phase) s->n[kind][p]++;
    }
}

static int do_others(const char *path, double secs, long block) {
    struct shared *s = mmap(0, 4096, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    int pid[3];
    for (int k = 0; k < 3; k++) if (!(pid[k] = fork())) worker(k, s);
    usleep(secs * 1e6);
    int w = fork();
    if (!w) {
        if (!strcmp(path, "-")) for (volatile unsigned x = 1; s->phase < 2; x++) if (!(x & 0xfffff) && getppid() == 1) _exit(0);
        if (!strcmp(path, "-")) _exit(0);
        char *b = malloc(block);
        fill(b, block, 7);
        int fd = open(path, O_CREAT | O_TRUNC | O_WRONLY, 0644);
        while (s->phase < 2) {
            for (long done = 0; done < 40 << 20 && s->phase < 2; done += block) {
                if (write(fd, b, block) != block) { perror("write"); _exit(1); }
                s->written += block;
            }
            lseek(fd, 0, SEEK_SET);
        }
        _exit(0);
    }
    s->phase = 1;
    double t0 = now();
    usleep(secs * 1e6);
    double t1 = now();
    s->phase = 2;
    int st, bad = 0;
    waitpid(w, &st, 0);
    bad |= st;
    for (int k = 0; k < 3; k++) waitpid(pid[k], &st, 0);
    const char *name[] = {"cpu", "file", "wake"};
    for (int k = 0; k < 3; k++) printf("%s: idle %ld, writing %ld = %.0f%%\n", name[k], s->n[k][0], s->n[k][1], s->n[k][0] ? 100.0 * s->n[k][1] / s->n[k][0] : 0.0);
    printf("longest wait past 1 ms sleep: idle %.1f ms, writing %.1f ms\n", s->worst[0] * 1e3, s->worst[1] * 1e3);
    printf("written meanwhile: %.2f MB/s\n", s->written / 1e6 / (t1 - t0));
    if (strcmp(path, "-")) unlink(path);
    return bad != 0;
}

// ---- check: 모아 둔 쓰기가 프로그램에게는 전과 똑같이 보이는지 ----------------------------------------

static int bad;
static void ok(const char *name, int good) { if (!good) { printf("FAIL %s (errno %d %s)\n", name, errno, strerror(errno)); bad++; } }
#define FAILS(call, err) (errno = 0, (call) == -1 && errno == (err))

static long dirty_kb(void) {
    char b[4096], *p;
    int fd = open("/proc/meminfo", O_RDONLY);
    ssize_t n = read(fd, b, sizeof b - 1);
    close(fd);
    b[n > 0 ? n : 0] = 0;
    return (p = strstr(b, "Dirty:")) ? atol(p + 6) : -1;
}

// path의 [off, off+len)이 fill(seed)로 쓴 그대로인가요(블록 block마다 seed + 번호)
static int same(const char *path, long len, long block, unsigned seed) {
    char *a = malloc(block), *b = malloc(block);
    int fd = open(path, O_RDONLY), good = fd >= 0;
    for (long at = 0; good && at < len; at += block) {
        long n = len - at < block ? len - at : block;
        fill(b, block, seed + at / block);
        good = read(fd, a, n) == n && !memcmp(a, b, n);
        if (!good) printf("  %s differs near %ld\n", path, at);
    }
    good = good && read(fd, a, 1) == 0;
    close(fd); free(a); free(b);
    return good;
}

static int put(const char *path, long len, long block, unsigned seed) {
    char *b = malloc(block);
    int fd = open(path, O_CREAT | O_TRUNC | O_RDWR, 0644), good = fd >= 0;
    for (long at = 0; good && at < len; at += block) {
        long n = len - at < block ? len - at : block;
        fill(b, block, seed + at / block);
        good = write(fd, b, n) == n;
    }
    free(b);
    return good ? fd : -1;
}

static int do_check(const char *dir) {
    char a[64], b[64], z[70000], big[70000];
    struct stat st;
    struct statvfs v0, v1;
    if ((mkdir(dir, 0755) && errno != EEXIST) || chdir(dir)) { perror(dir); return 1; }
    snprintf(a, sizeof a, "a"); snprintf(b, sizeof b, "b");
    fill(big, sizeof big, 3);

    // 바로 다시 읽기, 크기, 가운데 고치기, 이어 쓰기
    sync();
    int fd = open(a, O_CREAT | O_TRUNC | O_RDWR, 0644);
    ok("write", write(fd, big, 70000) == 70000);
    ok("not on disk yet (Dirty)", dirty_kb() >= 68);
    ok("size", !fstat(fd, &st) && st.st_size == 70000);
    ok("read back", pread(fd, z, 70000, 0) == 70000 && !memcmp(z, big, 70000));
    ok("overwrite across pages", pwrite(fd, "HELLO", 5, 4094) == 5 && pread(fd, z, 9, 4092) == 9 && !memcmp(z + 2, "HELLO", 5) && z[0] == big[4092] && z[7] == big[4099]);
    ok("fsync", !fsync(fd));
    ok("same after fsync", pread(fd, z, 9, 4092) == 9 && !memcmp(z + 2, "HELLO", 5) && z[7] == big[4099]);
    ok("overwrite after fsync", pwrite(fd, "again", 5, 20000) == 5 && pread(fd, z, 70000, 0) == 70000 && !memcmp(z + 20000, "again", 5) && z[19999] == big[19999] && z[20005] == big[20005]);
    // 자르고 늘리기: 잘린 뒤는 0
    ok("cut", !ftruncate(fd, 20003) && !fstat(fd, &st) && st.st_size == 20003);
    ok("grow", !ftruncate(fd, 50000) && pread(fd, z, 30000, 20000) == 30000 && !memcmp(z, "aga", 3));
    int zero = 1;
    for (int i = 3; i < 30000; i++) zero &= !z[i];
    ok("zeros after cut and grow", zero);
    ok("write past the end leaves a hole", pwrite(fd, "x", 1, 5000000) == 1 && pread(fd, z, 4096, 3000000) == 4096 && !z[0] && !z[4095] && pread(fd, z, 9, 5000000) == 1 && z[0] == 'x');
    close(fd);

    // 이름 바꾸기, 지운 채 열어 둔 파일
    fd = put(a, 300000, 5000, 11);
    ok("rename right after writing", fd >= 0 && !rename(a, b) && same(b, 300000, 5000, 11) && access(a, F_OK));
    ok("unlink while open", !unlink(b) && pwrite(fd, "still", 5, 100) == 5 && pread(fd, z, 5, 100) == 5 && !memcmp(z, "still", 5));
    close(fd);

    // 시각과 권한
    struct timespec ts[2] = {{1000000000, 5}, {1100000000, 7}};
    fd = put(a, 9000, 9000, 1);
    ok("futimens after write sticks", !futimens(fd, ts) && !fchmod(fd, 0600) && !fsync(fd) && !fstat(fd, &st) && st.st_mtim.tv_sec == 1100000000 && st.st_mtim.tv_nsec == 7 && (st.st_mode & 0777) == 0600 && st.st_size == 9000);
    close(fd);

    // fsync의 오류, O_SYNC, RWF_DSYNC, syncfs
    int p[2];
    ok("fsync of a bad fd", FAILS(fsync(-1), EBADF) && FAILS(fdatasync(999), EBADF));
    ok("fsync of a pipe", !pipe(p) && FAILS(fsync(p[0]), EINVAL));
    fd = open(".", O_RDONLY | O_DIRECTORY);
    ok("fsync and syncfs of a directory", !fsync(fd) && !syncfs(fd));
    close(fd);
    // 지웠다가 같은 이름으로 다시 만든 파일은 닫을 때 바로 나가요. 그래서 여기서는 처음 쓰는 이름이어야 해요.
    ok("sync empties Dirty", (close(put("fresh", 200000, 4096, 5)), dirty_kb() >= 196) && (sync(), dirty_kb() == 0));
    sync(); unlink("fresh");
    close(put("fresh", 8192, 4096, 5));
    ok("a file made anew under a name just deleted goes out when closed", dirty_kb() == 0);
    close(put("copy", 8192, 4096, 5)); sync(); close(put("copy2", 8192, 4096, 5));
    ok("a new file waits, and goes out before an older one is deleted", dirty_kb() >= 8 && !unlink("copy") && dirty_kb() == 0);
    unlink("fresh"); unlink("copy2");
    fd = open(a, O_WRONLY | O_CREAT | O_TRUNC | O_SYNC, 0644);
    ok("O_SYNC writes are on disk", write(fd, big, 60000) == 60000 && dirty_kb() == 0 && (fcntl(fd, F_GETFL) & O_SYNC) == O_SYNC);
    close(fd);
    struct iovec iov = {big, 50000};
    fd = open(a, O_WRONLY);
    ok("RWF_DSYNC write is on disk", syscall(SYS_pwritev2, fd, &iov, 1, 0L, 0L, 2) == 50000 && dirty_kb() == 0);
    ok("a plain write is not", pwrite(fd, big, 50000, 0) == 50000 && dirty_kb() >= 48);
    double t = now();
    while (dirty_kb() > 0 && now() - t < 10) usleep(50000);
    ok("written back by itself within 3 seconds", now() - t < 3);
    close(fd);

    // 여럿이 한꺼번에
    int kid[4], st4 = 0, w;
    for (int k = 0; k < 4; k++) if (!(kid[k] = fork())) {
        char n[8] = {'k', (char)('0' + k)};
        long block = (long[]){512, 4096, 10007, 262144}[k];
        long len = k ? 3000001 : 400001;
        for (int r = 0; r < 2; r++) { int f = put(n, len, block, r * 7 + k); if (f < 0) _exit(1); if (k & 1) fsync(f); close(f); if (!same(n, len, block, r * 7 + k)) _exit(2); }
        _exit(0);
    }
    for (int k = 0; k < 4; k++) { waitpid(kid[k], &w, 0); st4 |= w; }
    ok("four writers at once", !st4);
    sync();
    for (int k = 0; k < 4; k++) { char n[8] = {'k', (char)('0' + k)}; ok("still the same after sync", same(n, k ? 3000001 : 400001, (long[]){512, 4096, 10007, 262144}[k], 7 + k)); unlink(n); }

    // 디스크가 차면 write가 바로 알리고, 그때까지 쓴 것은 온전해요.
    unlink(a); unlink(b); sync();
    statvfs(".", &v0);
    fd = open(a, O_CREAT | O_TRUNC | O_WRONLY, 0644);
    long total = 0;
    ssize_t r;
    char *m = malloc(65536);
    for (;; total += r) { fill(m, 65536, total / 65536); r = write(fd, m, 65536); if (r != 65536) break; }
    int e = errno;
    if (r > 0) { total += r; e = write(fd, m, 1) == -1 ? errno : 0; }
    ok("a full disk says ENOSPC at write", e == ENOSPC && total > 1 << 20);
    ok("fsync of the full disk works", !fsync(fd) && !fstat(fd, &st) && st.st_size == total);
    close(fd);
    ok("the big file is whole", same(a, total, 65536, 0));
    ok("nothing left", !statvfs(".", &v1) && v1.f_bfree < 4);
    fd = open(b, O_CREAT | O_WRONLY, 0644);
    ok("a small file does not fit either", fd < 0 || FAILS(write(fd, big, 70000), ENOSPC) || (lseek(fd, 0, SEEK_CUR) < 70000));
    close(fd);
    unlink(a); unlink(b);
    ok("all space comes back", !statvfs(".", &v1) && v1.f_bfree == v0.f_bfree);
    printf("cdiskload check: %s\n", bad ? "FAILED" : "ok");
    return bad != 0;
}

// 프로세스 PROCS개가 한 파일에 COUNT번씩 써요. 기록 하나는 LEN바이트: 머리("프로세스 번호 ") 뒤에 같은 글자, 끝에 줄바꿈.
// how: 0 = 저마다 O_APPEND로 열고 write, 1 = 물려받은 번호 하나를 함께, 2 = O_APPEND에 writev 두 조각, 3 = 함께 쓰는 번호에 writev
static int appenders(const char *path, int how, int procs, int count, int len) {
    unlink(path);
    int shared = open(path, O_CREAT | O_WRONLY, 0644);
    if (shared < 0) { perror(path); return 1; }
    for (int p = 0; p < procs; p++) {
        if (fork()) continue;
        int fd = how % 2 ? shared : open(path, O_WRONLY | O_APPEND);
        char *b = malloc(len);
        for (int i = 0; i < count; i++) {
            memset(b, 'a' + (p * 7 + i) % 26, len);
            char head[24];
            memcpy(b, head, sprintf(head, "%d %d ", p, i));
            b[len - 1] = '\n';
            struct iovec v[2] = {{b, len - 1}, {b + len - 1, 1}};
            ssize_t r = how >= 2 ? writev(fd, v, 2) : write(fd, b, len);
            if (r != len) { perror("append"); _exit(1); }
        }
        _exit(0);
    }
    int bad = 0, st;
    while (wait(&st) > 0) bad += st != 0;
    close(shared);
    char *seen = calloc(procs, count), *b = malloc(len);
    long whole = 0, torn = 0;
    int fd = open(path, O_RDONLY);
    for (ssize_t n; (n = read(fd, b, len)) > 0;) {
        int p = -1, i = -1, h = 0;
        int ok = n == len && b[len - 1] == '\n' && sscanf(b, "%d %d %n", &p, &i, &h) == 2 && p >= 0 && p < procs && i >= 0 && i < count;
        for (int k = h; ok && k < len - 1; k++) ok = b[k] == 'a' + (p * 7 + i) % 26;
        if (ok && !seen[p * count + i]) { seen[p * count + i] = 1; whole++; } else torn++;
    }
    close(fd);
    unlink(path);
    printf("append %d: %ld of %d whole, %ld torn\n", how, whole, procs * count, torn);
    return bad || torn || whole != (long)procs * count;
}

static int do_append(const char *dir) {
    char path[200];
    mkdir(dir, 0755);
    snprintf(path, sizeof path, "%s/log", dir);
    int bad = 0;
    fflush(stdout);
    for (int how = 0; how < 4; how++) { bad += appenders(path, how, 4, 400, 60); fflush(stdout); }
    bad += appenders(path, 0, 3, 6, 300000); // 조각(64 KiB)보다 큰 쓰기
    fflush(stdout);
    bad += appenders(path, 3, 3, 3, 1300000); // 시스템 호출 한 번이 나눠 쓰는 크기(1 MiB)보다 큰 쓰기
    printf("cdiskload append: %s\n", bad ? "FAILED" : "ok");
    return bad != 0;
}

int main(int c, char **v) {
    if (c == 3 && !strcmp(v[1], "append")) return do_append(v[2]);
    if (c == 3 && !strcmp(v[1], "check")) return do_check(v[2]);
    if (c == 5 && !strcmp(v[1], "write")) return do_write(v[2], atol(v[3]), atol(v[4]));
    if (c == 5 && !strcmp(v[1], "others")) return do_others(v[2], atof(v[3]), atol(v[4]));
    fprintf(stderr, "usage: cdiskload write FILE KIB BLOCK | others FILE SECONDS BLOCK | append DIR | check DIR\n");
    return 2;
}
