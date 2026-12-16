/* cshm: (27단계) 프로세스끼리 같이 쓰는 메모리(mmap MAP_SHARED)를 시험해요.
 *
 *   cshm anon     익명 MAP_SHARED를 fork한 자식이 쓰고, 부모가 읽어요.
 *   cshm file     /dev/shm의 파일을 두 번 붙여서(두 주소) 한쪽에 쓰면 다른 쪽과 read()에 보이는지,
 *                 write()로 쓰면 메모리에 보이는지 봐요.
 *   cshm sem      sem_open 세마포어 하나로 부모와 자식 4개가 번갈아 같은 수를 2000번씩 올려요
 *                 (futex가 프로세스를 넘어 깨워야 해요). 끝값이 8000이면 맞아요.
 *   cshm private  MAP_PRIVATE는 여전히 내 몫의 복사본인지 봐요.
 * 맞으면 "ok"를 찍고 0, 틀리면 이유를 찍고 1을 돌려줘요.
 */
#include <fcntl.h>
#include <sched.h>
#include <semaphore.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>

static int fail(const char *why) {
    printf("cshm: %s\n", why);
    return 1;
}

static int anon(void) {
    char *p = mmap(0, 8192, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    if (p == MAP_FAILED) return fail("mmap failed");
    strcpy(p, "parent");
    pid_t pid = fork();
    if (pid == 0) {
        strcpy(p, "child wrote this");
        strcpy(p + 4096, "second page");
        _exit(0);
    }
    waitpid(pid, 0, 0);
    printf("anon: %s / %s\n", p, p + 4096);
    if (strcmp(p, "child wrote this") || strcmp(p + 4096, "second page")) return fail("parent did not see the child's write");
    return 0;
}

static int file(void) {
    int fd = open("/dev/shm/cshm-test", O_RDWR | O_CREAT | O_TRUNC, 0600);
    if (fd < 0) return fail("open /dev/shm failed");
    if (ftruncate(fd, 4096) < 0) return fail("ftruncate failed");
    char *a = mmap(0, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    char *b = mmap(0, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (a == MAP_FAILED || b == MAP_FAILED) return fail("mmap failed");
    strcpy(a, "via a");
    char buf[16] = {0};
    pread(fd, buf, 5, 0);
    printf("file: b=%s read=%s\n", b, buf);
    if (strcmp(b, "via a") || strcmp(buf, "via a")) return fail("the two mappings or read() disagree");
    pwrite(fd, "via write", 10, 100);
    printf("file: a+100=%s\n", a + 100);
    if (strcmp(a + 100, "via write")) return fail("write() did not reach the mapping");
    munmap(a, 4096);
    munmap(b, 4096);
    close(fd);
    unlink("/dev/shm/cshm-test");
    return 0;
}

static int sem(void) {
    sem_t *s = sem_open("/cshm-sem", O_CREAT | O_EXCL, 0600, 1);
    if (s == SEM_FAILED) return fail("sem_open failed");
    sem_unlink("/cshm-sem");
    volatile long *count = mmap(0, 4096, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    if (count == MAP_FAILED) return fail("mmap failed");
    for (int i = 0; i < 4; i++) {
        if (fork() == 0) {
            for (int j = 0; j < 2000; j++) {
                sem_wait(s);
                long v = *count;
                if (j % 97 == 0) sched_yield(); /* 다른 프로세스가 끼어들 틈을 줘요(잠금이 없으면 수가 틀려요). */
                *count = v + 1;
                sem_post(s);
            }
            _exit(0);
        }
    }
    for (int i = 0; i < 4; i++) wait(0);
    printf("sem: count=%ld\n", *count);
    if (*count != 8000) return fail("the shared semaphore did not keep the count right");
    return 0;
}

static int private_map(void) {
    char *p = mmap(0, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    strcpy(p, "parent");
    pid_t pid = fork();
    if (pid == 0) {
        strcpy(p, "child");
        _exit(0);
    }
    waitpid(pid, 0, 0);
    printf("private: %s\n", p);
    if (strcmp(p, "parent")) return fail("MAP_PRIVATE leaked the child's write");
    return 0;
}

int main(int argc, char **argv) {
    const char *what = argc > 1 ? argv[1] : "all";
    int bad = 0;
    if (!strcmp(what, "anon") || !strcmp(what, "all")) bad |= anon();
    if (!strcmp(what, "file") || !strcmp(what, "all")) bad |= file();
    if (!strcmp(what, "sem") || !strcmp(what, "all")) bad |= sem();
    if (!strcmp(what, "private") || !strcmp(what, "all")) bad |= private_map();
    if (!bad) puts("ok");
    return bad;
}
