/* cchroot: (43단계 점검) chroot의 구석: 진짜 경로와 루트 안 경로가 섞이기 쉬운 자리를 봐요. root로 돌려요.
 * 한 줄에 하나씩 "ok 이름"/"FAIL 이름", 끝에 "cchroot: N ok, M failed". */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/mount.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

#define R "/tmp/cchroot"
static int oks, fails;

static void result(const char *name, int ok) {
    printf("%s %s\n", ok ? "ok" : "FAIL", name);
    ok ? oks++ : fails++;
}

/* 자식에서 fn을 돌려요. 0을 돌려주면 맞은 거예요. */
static void child(const char *name, int (*fn)(void)) {
    pid_t pid = fork();
    if (pid == 0) _exit(fn());
    int st = -1;
    waitpid(pid, &st, 0);
    if (st) printf("   (step %d)\n", WEXITSTATUS(st));
    result(name, st == 0);
}

static void put(const char *path, const char *text) {
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0644);
    write(fd, text, strlen(text));
    close(fd);
}

static int has(const char *path, const char *text) {
    char buf[4096];
    int fd = open(path, O_RDONLY);
    if (fd < 0) return 0;
    ssize_t n = read(fd, buf, sizeof buf - 1);
    close(fd);
    buf[n > 0 ? n : 0] = 0;
    return strstr(buf, text) != 0;
}

static int same_root(void) {
    if (chroot("/")) return 1;
    if (mkdir("/tmp/cchroot-m", 0755) && errno != EEXIST) return 2;
    if (mount("none", "/tmp/cchroot-m", "tmpfs", 0, 0)) return 3;
    if (umount("/tmp/cchroot-m")) return 4;
    return rmdir("/tmp/cchroot-m") ? 5 : 0;
}

static int links(void) {
    struct stat st;
    char p[64];
    pid_t out = getppid(); /* 루트가 "/"인 부모 */
    if (chroot(R)) return 1;
    snprintf(p, sizeof p, "/proc/%d/root/marker", out);
    if (stat(p, &st) != -1 || errno != EACCES) return 2; /* 글자로 따라가면 루트 안의 /marker에 닿아요 */
    snprintf(p, sizeof p, "/proc/%d/cwd/marker", out);
    if (stat(p, &st) != -1 || errno != EACCES) return 3;
    if (!has("/proc/self/root/marker", "inside") || !has("/proc/self/cwd/marker", "inside")) return 4;
    int fd = open("/marker", O_PATH);
    snprintf(p, sizeof p, "/proc/self/fd/%d", fd);
    if (!has(p, "inside")) return 5;
    return 0;
}

static int mounts(void) {
    if (chroot(R)) return 1;
    if (!has("/proc/mounts", " /proc proc")) return 2;
    if (has("/proc/mounts", R) || has("/proc/mounts", "/dev ")) return 3;
    return has("/proc/self/mountinfo", R) ? 4 : 0;
}

static int bind_at(const char *path) {
    struct sockaddr_un a = {.sun_family = AF_UNIX};
    strcpy(a.sun_path, path);
    int s = socket(AF_UNIX, SOCK_STREAM, 0);
    if (bind(s, (void *)&a, sizeof a) || listen(s, 1)) return -1;
    return s;
}

static int sockets(void) {
    struct stat st;
    if (chdir(R "/sub") || bind_at("s") < 0) return 1;
    if (stat(R "/sub/s", &st) || !S_ISSOCK(st.st_mode) || !stat("/s", &st)) return 2;
    struct sockaddr_un a = {.sun_family = AF_UNIX, .sun_path = "sub/s"};
    int c = socket(AF_UNIX, SOCK_STREAM, 0);
    if (chroot(R) || connect(c, (void *)&a, sizeof a)) return 3; /* 이제 지금 디렉터리는 새 루트예요 */
    /* 소켓은 연 채 파일만 지우고 새로 만들어도(번호가 다시 쓰여도) 묶여야 해요. */
    for (int i = 0; i < 20; i++) {
        if (bind_at("/sub/again") < 0) return 4;
        unlink("/sub/again");
    }
    return unlink("/sub/s") ? 5 : 0;
}

static int gone(void) {
    int to[2], from[2];
    char c;
    pipe(to);
    pipe(from);
    if (mkdir(R "-gone", 0755)) return 1;
    pid_t pid = fork();
    if (pid == 0) {
        struct stat st;
        if (chroot(R "-gone")) _exit(1);
        write(from[1], "x", 1);
        read(to[0], &c, 1);
        if (open("/new", O_CREAT | O_WRONLY, 0644) >= 0 || errno != ENOENT) _exit(2);
        if (!stat("/secret", &st)) _exit(3); /* 지운 번호로 만든 새 디렉터리가 내 루트가 되면 안 돼요 */
        _exit(0);
    }
    read(from[0], &c, 1);
    if (rmdir(R "-gone")) return 2;
    for (int i = 0; i < 8; i++) {
        char p[64];
        snprintf(p, sizeof p, R "-new%d", i);
        mkdir(p, 0755);
        strcat(p, "/secret");
        put(p, "x");
    }
    write(to[1], "x", 1);
    int st;
    waitpid(pid, &st, 0);
    for (int i = 0; i < 8; i++) {
        char p[64];
        snprintf(p, sizeof p, R "-new%d/secret", i);
        unlink(p);
        *strrchr(p, '/') = 0;
        rmdir(p);
    }
    return st == 0 ? 0 : 10 + WEXITSTATUS(st);
}

int main(void) {
    setvbuf(stdout, 0, _IOLBF, 0);
    mkdir(R, 0755);
    mkdir(R "/proc", 0755);
    mkdir(R "/sub", 0755);
    put(R "/marker", "inside\n");
    chdir("/");
    result("proc can be mounted for the chroot", mount("proc", R "/proc", "proc", 0, 0) == 0);
    child("chroot(\"/\") at the real root changes nothing: mount still works", same_root);
    child("/proc/PID/root and cwd of a process outside are not followed by name (EACCES); own links work", links);
    child("/proc/mounts and mountinfo inside show only the mounts below the root, by their inside names", mounts);
    child("AF_UNIX: relative names use the current directory, and a removed socket file's name can be bound again", sockets);
    child("a removed root directory stays empty and is not replaced by a new directory", gone);
    umount(R "/proc");
    unlink(R "/marker");
    rmdir(R "/proc");
    rmdir(R "/sub");
    result("nothing is left mounted or in use", rmdir(R) == 0);
    printf("cchroot: %d ok, %d failed\n", oks, fails);
    return fails != 0;
}
