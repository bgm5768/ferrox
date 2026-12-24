// (48단계) 확장 속성 시험. 쓰는 법: cxattr [폴더]  (root나 보통 사용자 어느 쪽으로 돌려도 돼요)
//   cxattr set 파일 이름 값 | cxattr get 파일 이름 | cxattr list 파일 | cxattr rm 파일 이름   (하나씩 해 보기)
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <sys/xattr.h>
#include <unistd.h>

static int good, bad;
static void ok(const char *name, int cond) {
    if (cond) { good++; printf("ok %s\n", name); }
    else { bad++; printf("FAIL %s errno=%d (%s)\n", name, errno, strerror(errno)); }
}
#define FAILS(call, want) (errno = 0, (call) == -1 && errno == (want))

static int has(const char *list, ssize_t n, const char *name) {
    for (ssize_t i = 0; i < n; i += strlen(list + i) + 1)
        if (!strcmp(list + i, name)) return 1;
    return 0;
}

/// 한 가지만 해 보기. 우리가 아는 말이 아니면 -1
static int one(int argc, char **argv) {
    char v[4096];
    ssize_t n;
    if (argc == 5 && !strcmp(argv[1], "set")) n = setxattr(argv[2], argv[3], argv[4], strlen(argv[4]), 0);
    else if (argc == 4 && !strcmp(argv[1], "get")) n = getxattr(argv[2], argv[3], v, sizeof v - 1);
    else if (argc == 3 && !strcmp(argv[1], "list")) n = listxattr(argv[2], v, sizeof v - 1);
    else if (argc == 4 && !strcmp(argv[1], "rm")) n = removexattr(argv[2], argv[3]);
    else return -1;
    if (n < 0) { printf("%s %s: %s\n", argv[1], argv[2], strerror(errno)); return 1; }
    for (ssize_t i = 0; i < n; i++) if (!v[i]) v[i] = ' ';
    printf("%s %.*s\n", argv[1], argv[1][0] == 'g' || argv[1][0] == 'l' ? (int)n : 0, v);
    return 0;
}

int main(int argc, char **argv) {
    int r1 = one(argc, argv);
    if (r1 >= 0) return r1;
    char dir[256], f[300], g[300], l[300], buf[70000];
    int root = geteuid() == 0;
    snprintf(dir, sizeof dir, "%s/cxattr.%d", argc > 1 ? argv[1] : "/tmp", getpid());
    snprintf(f, sizeof f, "%s/file", dir);
    snprintf(g, sizeof g, "%s/other", dir);
    snprintf(l, sizeof l, "%s/link", dir);
    if (mkdir(dir, 0755)) { perror(dir); return 1; }
    int fd = open(f, O_CREAT | O_RDWR, 0644);
    ok("create", fd >= 0);
    symlink("file", l);

    ok("list_empty", listxattr(f, NULL, 0) == 0);
    ok("get_missing_enodata", FAILS(getxattr(f, "user.a", buf, 10), ENODATA));
    ok("set", setxattr(f, "user.a", "hello", 5, 0) == 0);
    ok("get", getxattr(f, "user.a", buf, sizeof buf) == 5 && !memcmp(buf, "hello", 5));
    ok("get_size_probe", getxattr(f, "user.a", NULL, 0) == 5);
    ok("get_erange", FAILS(getxattr(f, "user.a", buf, 4), ERANGE));
    ok("create_eexist", FAILS(setxattr(f, "user.a", "x", 1, XATTR_CREATE), EEXIST));
    ok("replace_enodata", FAILS(setxattr(f, "user.b", "x", 1, XATTR_REPLACE), ENODATA));
    ok("bad_flags", FAILS(setxattr(f, "user.b", "x", 1, 4), EINVAL));
    ok("replace", setxattr(f, "user.a", "bye", 3, XATTR_REPLACE) == 0 && getxattr(f, "user.a", buf, 100) == 3);
    ok("empty_value", setxattr(f, "user.empty", "", 0, 0) == 0 && getxattr(f, "user.empty", buf, 100) == 0);
    char bin[4] = {0, 1, 0, 2};
    ok("binary_value", fsetxattr(fd, "user.bin", bin, 4, 0) == 0 && fgetxattr(fd, "user.bin", buf, 100) == 4 && !memcmp(buf, bin, 4));
    ssize_t n = flistxattr(fd, buf, sizeof buf);
    ok("list", n == 7 + 11 + 9 && has(buf, n, "user.a") && has(buf, n, "user.empty") && has(buf, n, "user.bin"));
    ok("list_erange", FAILS(listxattr(f, buf, 5), ERANGE));
    ok("through_symlink", getxattr(l, "user.a", buf, 100) == 3);
    ok("lget_on_link_enodata", FAILS(lgetxattr(l, "user.a", buf, 100), ENODATA));
    ok("lset_user_on_link_eperm", FAILS(lsetxattr(l, "user.a", "x", 1, 0), EPERM));
    ok("remove", removexattr(f, "user.empty") == 0 && FAILS(getxattr(f, "user.empty", buf, 9), ENODATA));
    ok("remove_missing", FAILS(fremovexattr(fd, "user.empty"), ENODATA));

    // 이름과 크기 규칙
    char name[400];
    memset(name, 'n', sizeof name); memcpy(name, "user.", 5); name[255] = 0;
    ok("name_255", setxattr(f, name, "v", 1, 0) == 0 && removexattr(f, name) == 0);
    name[255] = 'n'; name[256] = 0;
    ok("name_256_erange", FAILS(setxattr(f, name, "v", 1, 0), ERANGE));
    ok("name_empty_erange", FAILS(setxattr(f, "", "v", 1, 0), ERANGE));
    ok("name_no_suffix_einval", FAILS(setxattr(f, "user.", "v", 1, 0), EINVAL));
    ok("name_no_space_enotsup", FAILS(setxattr(f, "color", "v", 1, 0), ENOTSUP));
    ok("acl_get_enodata_or_enotsup", getxattr(f, "system.posix_acl_access", buf, 100) == -1 && (errno == ENOTSUP || errno == ENODATA));
    memset(buf, 'z', sizeof buf);
    ok("value_too_big", FAILS(setxattr(f, "user.big", buf, 65537, 0), E2BIG));
    errno = 0;
    int r = setxattr(f, "user.big", buf, 3000, 0);
    ok("value_3000", r == 0 && getxattr(f, "user.big", NULL, 0) == 3000);
    ok("value_3000_rm", removexattr(f, "user.big") == 0);

    // 디렉터리, 하드 링크, 이름 바꾸기, 지우기
    ok("dir_set", setxattr(dir, "user.d", "dir", 3, 0) == 0 && getxattr(dir, "user.d", buf, 9) == 3);
    ok("hardlink_shares", link(f, g) == 0 && getxattr(g, "user.a", buf, 9) == 3);
    ok("rename_keeps", rename(g, f) == 0 && unlink(g) == 0 && getxattr(f, "user.a", buf, 9) == 3);
    snprintf(g, sizeof g, "%s/moved", dir);
    ok("rename_new_name", rename(f, g) == 0 && getxattr(g, "user.a", buf, 9) == 3 && rename(g, f) == 0);
    struct stat a, b;
    stat(f, &a); usleep(20000); setxattr(f, "user.c", "1", 1, 0); stat(f, &b);
    ok("ctime_moves", (b.st_ctim.tv_sec > a.st_ctim.tv_sec || b.st_ctim.tv_nsec != a.st_ctim.tv_nsec) && b.st_mtim.tv_nsec == a.st_mtim.tv_nsec);
    snprintf(g, sizeof g, "%s/fresh", dir);
    int u = open(g, O_CREAT | O_RDWR, 0644);
    fsetxattr(u, "user.gone", "1", 1, 0);
    unlink(g);
    ok("unlinked_open_file", fgetxattr(u, "user.gone", buf, 9) == 1);
    close(u);
    u = open(g, O_CREAT | O_RDWR, 0644);
    ok("new_file_is_clean", flistxattr(u, buf, sizeof buf) == 0);
    close(u); unlink(g);

    // 권한
    int ro = open(f, O_RDONLY);
    ok("fset_on_readonly_fd", fsetxattr(ro, "user.ro", "1", 1, 0) == 0 && removexattr(f, "user.ro") == 0);
    close(ro);
    int op = open(f, O_PATH);
    ok("fget_on_opath_ebadf", FAILS(fgetxattr(op, "user.a", buf, 9), EBADF));
    close(op);
    int p[2]; pipe(p);
    ok("fset_on_pipe_fails", fsetxattr(p[0], "user.a", "1", 1, 0) == -1);
    if (root) {
        ok("trusted_root", setxattr(f, "trusted.t", "1", 1, 0) == 0 && getxattr(f, "trusted.t", buf, 9) == 1);
        ok("security_root", setxattr(f, "security.note", "1", 1, 0) == 0);
        ok("capability_refused", setxattr(f, "security.capability", "\1\0\0\2\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0", 20, 0) == -1 && (errno == ENOTSUP || errno == EPERM));
        chmod(f, 0600); chmod(dir, 0755);
        fflush(stdout);
        pid_t c = fork();
        if (!c) {
            setgid(1000); setuid(1000);
            int e = 0;
            e |= !FAILS(getxattr(f, "user.a", buf, 9), EACCES);
            e |= !FAILS(setxattr(f, "user.a", "1", 1, 0), EACCES) << 1;
            e |= !FAILS(getxattr(f, "trusted.t", buf, 9), ENODATA) << 2;
            e |= !FAILS(setxattr(f, "trusted.t", "1", 1, 0), EPERM) << 3;
            e |= !FAILS(setxattr(f, "security.note", "2", 1, 0), EPERM) << 4;
            ssize_t k = listxattr(f, buf, sizeof buf);
            e |= !(k > 0 && has(buf, k, "user.a") && !has(buf, k, "trusted.t") && has(buf, k, "security.note")) << 5;
            e |= !FAILS(removexattr(f, "user.a"), EACCES) << 6;
            _exit(e);
        }
        int st; waitpid(c, &st, 0);
        errno = 0;
        ok("other_user_rules", WIFEXITED(st) && WEXITSTATUS(st) == 0);
        if (WEXITSTATUS(st)) printf("  bits %#x\n", WEXITSTATUS(st));
        chmod(dir, 01777);
        c = fork();
        if (!c) { setgid(1000); setuid(1000); _exit(!FAILS(setxattr(dir, "user.d", "x", 1, 0), EPERM)); }
        waitpid(c, &st, 0);
        ok("sticky_dir_owner_only", st == 0);
    } else {
        ok("trusted_user_eperm", FAILS(setxattr(f, "trusted.t", "1", 1, 0), EPERM));
        ok("trusted_user_enodata", FAILS(getxattr(f, "trusted.t", buf, 9), ENODATA));
        ok("security_user_eperm", FAILS(setxattr(f, "security.note", "1", 1, 0), EPERM));
    }
    ok("missing_file", FAILS(setxattr("/nonexistent/x", "user.a", "1", 1, 0), ENOENT));
    ok("bad_fd", FAILS(fgetxattr(99, "user.a", buf, 9), EBADF));
    ok("bad_pointer", FAILS(getxattr(f, "user.a", (void *)8, 100), EFAULT));
    ok("proc_enotsup", setxattr("/proc/self/status", "user.a", "1", 1, 0) == -1);

    // 커널 메모리를 끝없이 채우지 못해요(파일 하나의 한도).
    int many = 0;
    memset(buf, 'q', 1000);
    for (; many < 4000; many++) {
        snprintf(name, sizeof name, "user.m%d", many);
        if (setxattr(f, name, buf, 1000, 0)) break;
    }
    ok("per_file_limit_enospc", many < 4000 && errno == ENOSPC);
    ok("still_readable", getxattr(f, "user.a", buf, 9) == 3);

    close(fd); unlink(l); unlink(f); rmdir(dir);
    printf("cxattr: %d ok, %d fail\n", good, bad);
    return bad != 0;
}
