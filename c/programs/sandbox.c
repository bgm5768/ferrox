/* 38단계: sandbox - 정책(프로세스별 권한)을 붙이고 명령을 실행해요.
 *
 *   sandbox [-f 정책]... [-n 이름] [-r 경로]... [-w 경로]... [-x 경로]... [-c 주소]... [-l 포트]...
 *           [-d DNS서버]... [-u 사용자] [-S] [-v] [--] [명령 [인자...]]
 *   sandbox -s [pid]       그 프로세스(없으면 이 sandbox를 부른 프로세스)의 정책 보기
 *   sandbox -t 정책...     정책 파일이 맞게 쓰였는지만 보기(아무것도 바꾸지 않아요)
 *
 * 정책은 커널이 지켜요. 이 프로그램은 정책 글을 모아 /proc/self/policy에 한 번에 쓰고(커널이 읽어서 이 프로세스에
 * 붙여요), 사용자를 바꾸고(-u), 명령을 실행할 뿐이에요. 정책은 실행한 명령과 그 자식들에게 그대로 남고 뗄 수 없어요.
 *
 * -f 이름에 /가 없으면 /etc/ferrox/policy/이름.policy 예요(-f agent). 명령을 주지 않으면 $SHELL(없으면 /bin/sh).
 * 정책이 이미 붙은 프로세스에서 또 쓰면 안쪽에 하나 더 쌓여서, 둘 다 허락하는 것만 돼요.
 * -S(51단계)는 정책에 "require signed" 줄을 더해요. 그 세션은 서명된 프로그램(이미지에 든 것, 서명된 파일 목록에
 * 있는 것)만 실행해요. 경로 규칙은 그대로라서 -r, -x도 함께 줘야 무엇이든 돌아요.
 *
 * 리눅스에는 /proc/self/policy가 없어서 이 프로그램은 Ferrox에서만 쓸모가 있어요. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <grp.h>
#include <pwd.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

#define MAX_TEXT (16 * 1024)
#define MAX_PARTS 16

static char text[MAX_TEXT + 1];
static size_t used;
/* 글의 몇 번째 줄부터가 어느 파일인지(틀린 줄을 파일 이름과 그 파일의 줄 번호로 알려 주려고요) */
static struct { const char *name; int first_line; } parts[MAX_PARTS + 1];
static int nparts;
static int lines;

static void die(const char *fmt, const char *a) {
    fprintf(stderr, "sandbox: ");
    fprintf(stderr, fmt, a);
    fputc('\n', stderr);
    exit(2);
}

static void add_text(const char *name, const char *s, size_t n) {
    if (used + n + 1 > MAX_TEXT) die("the policy is longer than 16 KiB (%s)", name);
    if (nparts < MAX_PARTS) {
        parts[nparts].name = name;
        parts[nparts].first_line = lines + 1;
        nparts++;
    }
    memcpy(text + used, s, n);
    used += n;
    if (n == 0 || s[n - 1] != '\n') text[used++] = '\n';
    text[used] = 0;
    for (size_t i = 0; i < n; i++)
        if (s[i] == '\n') lines++;
    if (n == 0 || s[n - 1] != '\n') lines++;
}

static void add_rule(const char *key, const char *value) {
    char line[600];
    int n = snprintf(line, sizeof line, "%s %s\n", key, value);
    if (n < 0 || (size_t)n >= sizeof line) die("rule too long: %s", value);
    add_text("(command line)", line, (size_t)n);
}

static char *policy_path(const char *arg) {
    static char buf[512];
    if (strchr(arg, '/')) return (char *)arg;
    snprintf(buf, sizeof buf, "/etc/ferrox/policy/%s.policy", arg);
    return strdup(buf);
}

static void add_file(const char *arg) {
    char *path = policy_path(arg);
    int fd = open(path, O_RDONLY);
    if (fd < 0) {
        fprintf(stderr, "sandbox: cannot read %s: %s\n", path, strerror(errno));
        exit(2);
    }
    static char buf[MAX_TEXT + 1];
    ssize_t n, total = 0;
    while ((n = read(fd, buf + total, MAX_TEXT - total)) > 0) total += n;
    close(fd);
    if (total >= MAX_TEXT) die("%s is longer than 16 KiB", path);
    add_text(path, buf, (size_t)total);
}

/* 커널이 "line N: ..."으로 알려 준 줄을 파일과 그 파일 안의 줄 번호로 바꿔요. */
static void report_error(void) {
    char msg[600] = "";
    int fd = open("/proc/self/policy_error", O_RDONLY);
    if (fd >= 0) {
        ssize_t n = read(fd, msg, sizeof msg - 1);
        if (n > 0) msg[n] = 0;
        close(fd);
    }
    char *nl = strchr(msg, '\n');
    if (nl) *nl = 0;
    int line = 0;
    char *rest = msg;
    if (sscanf(msg, "line %d: ", &line) == 1) {
        rest = strstr(msg, ": ");
        rest = rest ? rest + 2 : msg;
        for (int i = nparts - 1; i >= 0; i--) {
            if (line >= parts[i].first_line) {
                fprintf(stderr, "sandbox: %s: line %d: %s\n", parts[i].name, line - parts[i].first_line + 1, rest);
                return;
            }
        }
    }
    fprintf(stderr, "sandbox: the kernel refused the policy: %s\n", msg[0] ? msg : strerror(errno));
}

static int apply(void) {
    int fd = open("/proc/self/policy", O_WRONLY);
    if (fd < 0) {
        fprintf(stderr, "sandbox: cannot open /proc/self/policy: %s (is this Ferrox 38 or later?)\n", strerror(errno));
        return -1;
    }
    ssize_t n = write(fd, text, used);
    int err = errno;
    close(fd);
    if (n != (ssize_t)used) {
        errno = err;
        if (err == EINVAL) report_error();
        else fprintf(stderr, "sandbox: the kernel refused the policy: %s\n", strerror(err));
        return -1;
    }
    return 0;
}

static int show(const char *pid) {
    char path[64], buf[8192];
    snprintf(path, sizeof path, "/proc/%s/policy", pid);
    int fd = open(path, O_RDONLY);
    if (fd < 0) {
        fprintf(stderr, "sandbox: %s: %s\n", path, strerror(errno));
        return 1;
    }
    ssize_t n;
    while ((n = read(fd, buf, sizeof buf)) > 0) fwrite(buf, 1, (size_t)n, stdout);
    close(fd);
    return 0;
}

static void usage(void) {
    fprintf(stderr,
            "usage: sandbox [-f POLICY]... [-n NAME] [-r PATH]... [-w PATH]... [-x PATH]...\n"
            "               [-c ADDR]... [-l PORT]... [-d DNS]... [-u USER] [-S] [-v] [--] [COMMAND [ARG...]]\n"
            "       sandbox -s [PID]        show the policy of a process\n"
            "       sandbox -t POLICY...    check policy files without applying them\n"
            "  -f POLICY  a policy file; a bare name means /etc/ferrox/policy/NAME.policy\n"
            "  -r -w -x   allow reading, writing (and reading), running (and reading) a path\n"
            "  -c ADDR    allow connecting: [tcp|udp|icmp:]HOST[:PORTS], e.g. tcp:10.0.2.2:80, *.example.com:443\n"
            "  -l PORT    allow bind/listen on PORT (or A-B, *)\n"
            "  -d DNS     trust this DNS server's answers for name rules (e.g. 10.0.2.3)\n"
            "  -u USER    run the command as USER (needs root)\n"
            "  -S         run only signed programs (the OS image and signed packages); add it to -r and -x rules\n"
            "See man ferrox (POLICY, SIGNED) and /etc/ferrox/policy.\n");
    exit(2);
}

/* "tcp:10.0.2.2:80" -> "tcp 10.0.2.2:80" */
static void add_connect(const char *a) {
    char buf[300];
    const char *protos[] = {"tcp:", "udp:", "icmp:"};
    for (int i = 0; i < 3; i++) {
        size_t n = strlen(protos[i]);
        if (strncmp(a, protos[i], n) == 0) {
            snprintf(buf, sizeof buf, "%.*s %s", (int)(n - 1), protos[i], a + n);
            add_rule("connect", buf);
            return;
        }
    }
    add_rule("connect", a);
}

int main(int argc, char **argv) {
    const char *user = NULL;
    int verbose = 0, check = 0, i = 1;
    if (argc > 1 && strcmp(argv[1], "-s") == 0) {
        if (argc > 2) return show(argv[2]);
        char me[32];
        snprintf(me, sizeof me, "%d", (int)getppid());
        return show(me);
    }
    if (argc > 1 && strcmp(argv[1], "-t") == 0) check = 1, i = 2;
    for (; i < argc; i++) {
        const char *a = argv[i];
        if (check) {
            add_file(a);
            continue;
        }
        if (strcmp(a, "--") == 0) {
            i++;
            break;
        }
        if (a[0] != '-' || a[1] == 0) break;
        if (strcmp(a, "-v") == 0) {
            verbose = 1;
            continue;
        }
        if (strcmp(a, "-S") == 0) {
            add_rule("require", "signed");
            continue;
        }
        if (strcmp(a, "-h") == 0 || strcmp(a, "--help") == 0) usage();
        if (a[2] != 0 || i + 1 >= argc) usage();
        const char *v = argv[++i];
        switch (a[1]) {
        case 'f': add_file(v); break;
        case 'n': add_rule("name", v); break;
        case 'r': add_rule("read", v); break;
        case 'w': add_rule("write", v); break;
        case 'x': add_rule("exec", v); break;
        case 'c': add_connect(v); break;
        case 'l': add_rule("listen", v); break;
        case 'd': add_rule("dns", v); break;
        case 'u': user = v; break;
        default: usage();
        }
    }
    if (check) {
        /* 정책은 붙이면 뗄 수 없으니, 자식 프로세스에 붙여 보고 결과만 알려 줘요. */
        if (used == 0) usage();
        pid_t pid = fork();
        if (pid == 0) _exit(apply() == 0 ? 0 : 1);
        int st = 0;
        waitpid(pid, &st, 0);
        if (WIFEXITED(st) && WEXITSTATUS(st) == 0) {
            printf("sandbox: policy ok\n");
            return 0;
        }
        return 1;
    }
    if (used == 0 && !user) usage();

    /* 사용자 이름은 정책을 붙이기 전에 찾아요(/etc를 읽지 못하는 정책일 수도 있어요). */
    struct passwd pw = {0};
    gid_t groups[64];
    int ngroups = 64;
    if (user) {
        struct passwd *p = getpwnam(user);
        if (!p) die("no such user: %s", user);
        pw = *p;
        pw.pw_name = strdup(p->pw_name);
        pw.pw_dir = strdup(p->pw_dir);
        pw.pw_shell = strdup(p->pw_shell);
        if (getgrouplist(pw.pw_name, pw.pw_gid, groups, &ngroups) < 0) ngroups = 64;
    }
    if (used > 0 && apply() != 0) return 2;
    if (user) {
        if (setgroups((size_t)ngroups, groups) != 0 || setgid(pw.pw_gid) != 0 || setuid(pw.pw_uid) != 0) {
            fprintf(stderr, "sandbox: cannot become %s: %s\n", user, strerror(errno));
            return 2;
        }
        setenv("USER", pw.pw_name, 1);
        setenv("LOGNAME", pw.pw_name, 1);
        setenv("HOME", pw.pw_dir, 1);
    }
    if (verbose) {
        char line[256] = "";
        int fd = open("/proc/self/policy", O_RDONLY);
        if (fd >= 0) {
            ssize_t n = read(fd, line, sizeof line - 1);
            if (n > 0) line[n] = 0;
            close(fd);
        }
        char *name = strstr(line, "\nname ");
        if (name) {
            name += 6;
            char *e = strchr(name, '\n');
            if (e) *e = 0;
        }
        fprintf(stderr, "sandbox: policy %s applied%s%s\n", name ? name : "(none)", user ? ", running as " : "", user ? user : "");
    }
    char *shell_argv[2];
    char **cmd = argv + i;
    if (i >= argc) {
        const char *sh = getenv("SHELL");
        shell_argv[0] = (char *)(sh && *sh ? sh : "/bin/sh");
        shell_argv[1] = NULL;
        cmd = shell_argv;
    }
    execvp(cmd[0], cmd);
    fprintf(stderr, "sandbox: cannot run %s: %s\n", cmd[0], strerror(errno));
    return 127;
}
