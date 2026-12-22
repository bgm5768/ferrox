/* 14단계: 서비스 관리자(svd). 서버 프로그램을 띄우고, 죽으면 다시 띄우고, 출력은 로그 파일에 모아요.
 * 리눅스의 systemd나 runit이 하는 일의 아주 작은 판이에요.
 *
 *   설정: /etc/services (부팅 때 같이 들어옴)와 /disk/etc/services (재부팅해도 남음), 한 줄에 하나
 *           이름   [user=사용자] [policy=정책] 명령 [인자...]          # 뒤는 설명
 *         (38단계) user=는 그 사용자로, policy=는 그 정책(/etc/ferrox/policy/이름.policy) 안에서 띄워요.
 *         둘 다 /bin/sandbox가 해 줘요: sandbox -u 사용자 -f 정책 -- 명령
 *   로그: /var/log/이름.log (프로그램의 표준 출력과 표준 오류), svd 자신은 /var/log/svd.log
 *          64 KiB를 넘으면 이름.log.1로 옮기고 새로 시작해요.
 *   다시 띄우기: 1초, 2초, 4초 ... 최대 30초 기다렸다가. 10초 넘게 잘 돌았으면 다시 1초부터.
 *   조종: 127.0.0.1의 UDP 7999번으로 명령을 받아요(svc 프로그램이 보내요).
 *          status | start 이름 | stop 이름 | restart 이름 | reload
 *   epoll 하나로 조종 소켓을 지켜보고, 0.5초마다 끝난 자식이 있는지 봐요.
 *   (41단계) 커널 명령줄에 ferrox.tz=Asia/Seoul 같은 시간대가 있으면 서비스를 띄우기 전에
 *          /etc/localtime이 /usr/share/zoneinfo/그이름을 가리키게 하고 /etc/timezone에 적어요.
 *
 * 리눅스(내 컴퓨터)에서도 돌아가요: svd -c 설정파일 -l 로그폴더 */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define MAX_SVC 16
#define MAX_ARGS 16
#define CONTROL_PORT 7999
#define LOG_LIMIT (64 * 1024)

struct svc {
    char name[32];
    char line[256];
    char *argv[MAX_ARGS + 6];
    pid_t pid;
    int wanted;          /* 켜져 있어야 하나 */
    int restart_now;     /* svc restart: 끝나면 기다리지 않고 바로 다시 띄워요 */
    int restarts;
    int last_code;       /* 마지막 종료 코드 (시그널이면 128+번호) */
    double started;      /* 지금 실행이 시작된 때 */
    double next_start;   /* 이때 다시 띄워요 */
    double backoff;
};

static struct svc svcs[MAX_SVC];
static int nsvc;
static const char *log_dir = "/var/log";
static const char *configs[4] = {"/etc/services", "/disk/etc/services"};
static int nconfigs = 2;

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

static void logf_(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    time_t t = time(NULL);
    struct tm tm;
    gmtime_r(&t, &tm);
    fprintf(stderr, "%04d-%02d-%02d %02d:%02d:%02d svd: ", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour,
            tm.tm_min, tm.tm_sec);
    vfprintf(stderr, fmt, ap);
    fputc('\n', stderr);
    va_end(ap);
}

static void log_path(char *out, size_t n, const char *name, const char *suffix) {
    snprintf(out, n, "%s/%s.log%s", log_dir, name, suffix);
}

/* 로그가 너무 크면 .1로 옮겨요 */
static void rotate_if_big(const char *name) {
    char p[512], old[520];
    log_path(p, sizeof p, name, "");
    struct stat st;
    if (stat(p, &st) == 0 && st.st_size > LOG_LIMIT) {
        log_path(old, sizeof old, name, ".1");
        unlink(old);
        rename(p, old);
    }
}

static struct svc *find(const char *name) {
    for (int i = 0; i < nsvc; i++)
        if (strcmp(svcs[i].name, name) == 0) return &svcs[i];
    return NULL;
}

static void parse_line(char *line) {
    char *hash = strchr(line, '#');
    if (hash) *hash = 0;
    char *name = strtok(line, " \t\r\n");
    if (!name) return;
    char *rest = strtok(NULL, "\r\n");
    if (!rest) return;
    while (*rest == ' ' || *rest == '\t') rest++;
    struct svc *s = find(name);
    if (!s) {
        if (nsvc == MAX_SVC) return;
        s = &svcs[nsvc++];
        memset(s, 0, sizeof *s);
        snprintf(s->name, sizeof s->name, "%s", name);
        s->backoff = 1;
    } else if (strcmp(s->line, rest) == 0) {
        s->wanted = 1;
        return;
    }
    snprintf(s->line, sizeof s->line, "%s", rest);
    /* 공백으로 나누되, "..."나 '...' 안의 공백은 그대로 둬요 */
    int n = 0;
    static char storage[MAX_SVC][256];
    int idx = (int)(s - svcs);
    char *w = storage[idx];
    const char *r = rest;
    while (*r && n < MAX_ARGS) {
        while (*r == ' ' || *r == '\t') r++;
        if (!*r) break;
        s->argv[n++] = w;
        char quote = 0;
        while (*r && (quote || (*r != ' ' && *r != '\t'))) {
            if (!quote && (*r == '"' || *r == '\'')) quote = *r++;
            else if (quote && *r == quote) quote = 0, r++;
            else *w++ = *r++;
        }
        *w++ = 0;
    }
    s->argv[n] = NULL;
    /* (38단계) 앞쪽의 user=, policy= 옵션: /bin/sandbox로 감싸서 띄워요. */
    char *user = NULL, *policy = NULL;
    int skip = 0;
    while (skip < n) {
        if (strncmp(s->argv[skip], "user=", 5) == 0) user = s->argv[skip] + 5;
        else if (strncmp(s->argv[skip], "policy=", 7) == 0) policy = s->argv[skip] + 7;
        else break;
        skip++;
    }
    if (skip > 0 && skip < n) {
        char *cmd[MAX_ARGS + 1];
        int m = 0;
        for (int k = skip; k < n; k++) cmd[m++] = s->argv[k];
        int k = 0;
        s->argv[k++] = "/bin/sandbox";
        if (user && *user) s->argv[k++] = "-u", s->argv[k++] = user;
        if (policy && *policy) s->argv[k++] = "-f", s->argv[k++] = policy;
        s->argv[k++] = "--";
        for (int j = 0; j < m; j++) s->argv[k++] = cmd[j];
        s->argv[k] = NULL;
    }
    s->wanted = 1;
}

static void load_config(void) {
    for (int i = 0; i < nsvc; i++) svcs[i].wanted = 0;
    for (int c = 0; c < nconfigs; c++) {
        FILE *f = fopen(configs[c], "r");
        if (!f) continue;
        char line[256];
        while (fgets(line, sizeof line, f)) parse_line(line);
        fclose(f);
    }
}

static void start(struct svc *s) {
    rotate_if_big(s->name);
    char p[512];
    log_path(p, sizeof p, s->name, "");
    pid_t pid = fork();
    if (pid < 0) {
        logf_("%s: fork failed: %s", s->name, strerror(errno));
        s->next_start = now() + 5;
        return;
    }
    if (pid == 0) {
        setsid(); /* 셸의 Ctrl+C가 서비스까지 닿지 않게 따로 떨어져요 */
        int null = open("/dev/null", O_RDONLY);
        if (null >= 0) dup2(null, 0);
        int fd = open(p, O_WRONLY | O_CREAT | O_APPEND, 0644);
        if (fd >= 0) {
            dup2(fd, 1);
            dup2(fd, 2);
        }
        for (int i = 3; i < 64; i++) close(i);
        signal(SIGPIPE, SIG_DFL);
        execvp(s->argv[0], s->argv);
        fprintf(stderr, "svd: cannot start %s: %s\n", s->argv[0], strerror(errno));
        _exit(127);
    }
    s->pid = pid;
    s->started = now();
    logf_("%s: started (pid %d): %s", s->name, pid, s->line);
}

static void stop(struct svc *s) {
    s->wanted = 0;
    if (s->pid > 0) {
        kill(s->pid, SIGTERM);
        logf_("%s: stopping (pid %d)", s->name, s->pid);
    }
}

static void reap(void) {
    int st;
    pid_t pid;
    while ((pid = waitpid(-1, &st, WNOHANG)) > 0) {
        for (int i = 0; i < nsvc; i++) {
            struct svc *s = &svcs[i];
            if (s->pid != pid) continue;
            s->pid = 0;
            s->last_code = WIFEXITED(st) ? WEXITSTATUS(st) : 128 + WTERMSIG(st);
            double ran = now() - s->started;
            if (!s->wanted) {
                logf_("%s: stopped (code %d)", s->name, s->last_code);
                break;
            }
            if (s->restart_now) {
                s->restart_now = 0;
                s->next_start = 0;
                logf_("%s: restarted on request", s->name);
                break;
            }
            if (ran > 10) s->backoff = 1;
            s->next_start = now() + s->backoff;
            logf_("%s: exited with code %d after %.1f s, starting again in %.0f s", s->name, s->last_code, ran,
                  s->backoff);
            s->backoff = s->backoff * 2 > 30 ? 30 : s->backoff * 2;
            s->restarts++;
        }
    }
}

static void tick(void) {
    reap();
    double t = now();
    for (int i = 0; i < nsvc; i++) {
        struct svc *s = &svcs[i];
        if (s->wanted && s->pid == 0 && t >= s->next_start) start(s);
    }
}

static int status_text(char *out, int cap) {
    int n = snprintf(out, cap, "%-10s %-8s %6s %8s %5s  %s\n", "NAME", "STATE", "PID", "UPTIME", "RESTARTS", "COMMAND");
    double t = now();
    for (int i = 0; i < nsvc && n < cap; i++) {
        struct svc *s = &svcs[i];
        const char *state = s->pid > 0 ? "running" : (s->wanted ? "waiting" : "stopped");
        char up[16] = "-";
        if (s->pid > 0) snprintf(up, sizeof up, "%.0fs", t - s->started);
        n += snprintf(out + n, cap - n, "%-10s %-8s %6d %8s %5d  %s\n", s->name, state, s->pid > 0 ? s->pid : 0, up,
                      s->restarts, s->line);
    }
    return n < cap ? n : cap;
}

static void control(int sock) {
    char buf[256], reply[2048];
    struct sockaddr_in from;
    socklen_t fl = sizeof from;
    ssize_t got = recvfrom(sock, buf, sizeof buf - 1, 0, (struct sockaddr *)&from, &fl);
    if (got <= 0) return;
    buf[got] = 0;
    char *nl = strchr(buf, '\n');
    if (nl) *nl = 0;
    char *cmd = strtok(buf, " "), *arg = strtok(NULL, " ");
    int n;
    struct svc *s = arg ? find(arg) : NULL;
    if (!cmd) {
        n = snprintf(reply, sizeof reply, "error: empty command\n");
    } else if (strcmp(cmd, "status") == 0) {
        n = status_text(reply, sizeof reply);
    } else if (strcmp(cmd, "reload") == 0) {
        load_config();
        for (int i = 0; i < nsvc; i++)
            if (!svcs[i].wanted && svcs[i].pid > 0) kill(svcs[i].pid, SIGTERM);
        n = snprintf(reply, sizeof reply, "ok: reloaded, %d service(s)\n", nsvc);
    } else if (!s) {
        n = snprintf(reply, sizeof reply, "error: no service named %s\n", arg ? arg : "(none)");
    } else if (strcmp(cmd, "stop") == 0) {
        stop(s);
        n = snprintf(reply, sizeof reply, "ok: stopping %s\n", s->name);
    } else if (strcmp(cmd, "start") == 0) {
        s->wanted = 1;
        s->next_start = 0;
        s->backoff = 1;
        n = snprintf(reply, sizeof reply, s->pid > 0 ? "ok: %s is already running\n" : "ok: starting %s\n", s->name);
    } else if (strcmp(cmd, "restart") == 0) {
        s->wanted = 1;
        s->next_start = 0;
        s->backoff = 1;
        if (s->pid > 0) {
            s->restart_now = 1;
            kill(s->pid, SIGTERM);
        }
        n = snprintf(reply, sizeof reply, "ok: restarting %s\n", s->name);
    } else {
        n = snprintf(reply, sizeof reply, "error: unknown command %s\n", cmd);
    }
    sendto(sock, reply, n, 0, (struct sockaddr *)&from, fl);
    tick();
}

/* (41단계) 명령줄의 ferrox.tz=이름으로 시간대를 정해요. 이름은 zoneinfo 안의 파일이어야 해요. */
static void apply_timezone(void) {
    char cmd[1024];
    int fd = open("/proc/cmdline", O_RDONLY);
    if (fd < 0) return;
    ssize_t n = read(fd, cmd, sizeof cmd - 1);
    close(fd);
    if (n <= 0) return;
    cmd[n] = 0;
    char tz[128] = "";
    for (char *w = strtok(cmd, " \n"); w; w = strtok(NULL, " \n")) {
        if (strncmp(w, "ferrox.tz=", 10) == 0 && strlen(w + 10) < sizeof tz) strcpy(tz, w + 10);
    }
    if (!tz[0]) return;
    for (const char *c = tz; *c; c++) {
        int ok = (*c >= 'a' && *c <= 'z') || (*c >= 'A' && *c <= 'Z') || (*c >= '0' && *c <= '9') ||
                 *c == '/' || *c == '_' || *c == '-' || *c == '+';
        if (!ok || (c[0] == '/' && c[1] == '/')) {
            logf_("ferrox.tz=%s: not a time zone name", tz);
            return;
        }
    }
    char path[256];
    snprintf(path, sizeof path, "/usr/share/zoneinfo/%s", tz);
    struct stat st;
    if (tz[0] == '/' || strstr(tz, "..") || stat(path, &st) < 0 || !S_ISREG(st.st_mode)) {
        logf_("ferrox.tz=%s: no such time zone in /usr/share/zoneinfo", tz);
        return;
    }
    unlink("/etc/localtime");
    if (symlink(path, "/etc/localtime") < 0) {
        logf_("ferrox.tz=%s: cannot link /etc/localtime: %s", tz, strerror(errno));
        return;
    }
    int t = open("/etc/timezone", O_WRONLY | O_CREAT | O_TRUNC, 0644);
    if (t >= 0) {
        dprintf(t, "%s\n", tz);
        close(t);
    }
    logf_("time zone %s (from ferrox.tz=)", tz);
}

int main(int argc, char **argv) {
    int opt;
    while ((opt = getopt(argc, argv, "c:l:")) != -1) {
        if (opt == 'c') {
            configs[0] = optarg;
            nconfigs = 1;
        } else if (opt == 'l') {
            log_dir = optarg;
        } else {
            fprintf(stderr, "usage: svd [-c config] [-l logdir]\n");
            return 2;
        }
    }
    mkdir(log_dir, 0755);
    char own[512];
    log_path(own, sizeof own, "svd", "");
    rotate_if_big("svd");
    int lf = open(own, O_WRONLY | O_CREAT | O_APPEND, 0644);
    if (lf >= 0) {
        dup2(lf, 2);
        close(lf);
    }
    int null = open("/dev/null", O_RDWR);
    if (null >= 0) {
        dup2(null, 0);
        dup2(null, 1);
        close(null);
    }
    setvbuf(stderr, NULL, _IOLBF, 0);
    signal(SIGPIPE, SIG_IGN);
    signal(SIGINT, SIG_IGN);
    if (getuid() == 0) apply_timezone();

    int sock = socket(AF_INET, SOCK_DGRAM, 0);
    struct sockaddr_in a;
    memset(&a, 0, sizeof a);
    a.sin_family = AF_INET;
    a.sin_port = htons(CONTROL_PORT);
    a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    if (bind(sock, (struct sockaddr *)&a, sizeof a) < 0) {
        logf_("cannot listen on 127.0.0.1:%d: %s (is another svd running?)", CONTROL_PORT, strerror(errno));
        return 1;
    }
    int ep = epoll_create1(EPOLL_CLOEXEC);
    struct epoll_event ev = {.events = EPOLLIN, .data.fd = sock};
    epoll_ctl(ep, EPOLL_CTL_ADD, sock, &ev);

    load_config();
    logf_("started, %d service(s), control on udp 127.0.0.1:%d", nsvc, CONTROL_PORT);
    for (;;) {
        tick();
        struct epoll_event got[4];
        int n = epoll_wait(ep, got, 4, 500);
        for (int i = 0; i < n; i++) control(sock);
    }
}
