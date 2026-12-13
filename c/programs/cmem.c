/* 11단계: 메모리. malloc/free/realloc(작은 것은 brk, 큰 것은 mmap), qsort, 큰 스택 배열. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>

static int cmp(const void *a, const void *b) {
    int x = *(const int *)a, y = *(const int *)b;
    return (x > y) - (x < y);
}

static long deep(int n) {
    volatile char pad[1024];
    pad[0] = (char)n;
    return n == 0 ? pad[0] : deep(n - 1) + 1;
}

int main(void) {
    int ok = 1;
    /* 작은 조각 여러 개 */
    char *small[1000];
    for (int i = 0; i < 1000; i++) {
        small[i] = malloc(32 + i);
        if (!small[i]) { ok = 0; break; }
        memset(small[i], i & 0xff, 32 + i);
    }
    for (int i = 0; i < 1000; i++) {
        if (small[i][31 + i] != (char)(i & 0xff)) ok = 0;
        free(small[i]);
    }
    printf("1000 small mallocs: %s\n", ok ? "ok" : "FAIL");

    /* 큰 조각: musl은 이걸 mmap으로 받아요 */
    size_t big = 8u * 1024 * 1024;
    unsigned char *p = malloc(big);
    if (p) {
        for (size_t i = 0; i < big; i += 4096) p[i] = (unsigned char)(i >> 12);
        int good = 1;
        for (size_t i = 0; i < big; i += 4096) if (p[i] != (unsigned char)(i >> 12)) good = 0;
        printf("8 MiB malloc: %s\n", good ? "ok" : "FAIL");
        p = realloc(p, 2 * big);
        printf("realloc to 16 MiB: %s\n", p && p[4096] == 1 ? "ok, contents kept" : "FAIL");
        free(p);
    } else {
        printf("8 MiB malloc: FAIL (NULL)\n");
    }

    /* qsort */
    int n = 20000;
    int *a = malloc(n * sizeof *a);
    unsigned seed = 12345;
    for (int i = 0; i < n; i++) { seed = seed * 1103515245 + 12345; a[i] = (int)(seed >> 8) % 100000; }
    qsort(a, n, sizeof *a, cmp);
    int sorted = 1;
    for (int i = 1; i < n; i++) if (a[i - 1] > a[i]) sorted = 0;
    printf("qsort 20000 numbers: %s\n", sorted ? "sorted" : "FAIL");
    free(a);

    /* mmap 직접 */
    char *m = mmap(NULL, 1 << 20, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (m != MAP_FAILED) {
        int zero = 1;
        for (int i = 0; i < (1 << 20); i += 4096) if (m[i]) zero = 0;
        strcpy(m + 5000, "mapped");
        printf("mmap 1 MiB: %s, %s\n", zero ? "zero-filled" : "NOT ZERO", m + 5000);
        munmap(m, 1 << 20);
    } else {
        printf("mmap 1 MiB: FAIL\n");
    }

    /* 스택이 자라는지: 1 KiB씩 2000번 = 2 MiB */
    printf("deep recursion (2 MiB of stack): %ld\n", deep(2000));
    return 0;
}
