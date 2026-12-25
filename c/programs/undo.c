/* 50단계: undo - 명령 하나가 바꾼 파일을 되돌려요.
 *
 *   undo                      방금 명령을 되돌리기(또 치면 그 앞의 명령)
 *   undo [-k] [-s] 번호        그 명령을 되돌리기(-k 아직 도는 것을 끝내고, -s 뒤에 또 바뀐 것은 빼고)
 *   undo -p [번호]             되돌리면 무엇이 바뀔지 보기만
 *   undo to 번호               그 명령과 그 뒤의 명령을 모두
 *   undo redo [-s] [번호]      되돌린 것을 다시 되돌리기
 *   undo list [-j] / show [번호] / status
 *   undo run [-s] [-v] -- 명령...    명령 하나로 묶어서 기록하며 실행 (-s 자리가 없으면 지우기를 막기)
 *   undo each [-s] [-v] -- 명령...   그 명령이 띄우는 자식마다 따로 기록(에이전트 틀에 써요)
 *   undo on [-s] [명령...]           기록하는 셸 시작
 *   undo forget 번호|all / limit [ram=MiB] [disk=퍼센트] / demo
 *
 * 되돌리기는 커널이 해요. 이 프로그램은 부탁 한 줄을 /proc/self/undo에 쓰고, 같은 파일에서 읽은 답(탭으로 나눈 줄)을
 * 사람이 읽을 글로 바꿔 줄 뿐이에요. 지난 명령은 /proc/undo(한 줄에 JSON 하나), 쓴 자리는 /proc/undo_status에 있어요.
 *
 * 파일 이름과 명령줄은 남이 지은 글이라 그대로 찍지 않아요. 터미널을 움직이는 글자(ESC, C1, 글 방향 바꾸기)는
 * 커널이 빼먹었더라도 여기서 \xNN으로 바꿔 찍어요(safe).
 *
 * 작게 만들려고 stdio(printf)와 free·realloc·setenv(musl의 큰 malloc이 딸려 와요)를 쓰지 않아요.
 * 핵심판 이미지(램디스크 2.6 MB 한도)에도 들어가는 프로그램이에요.
 *
 * 끝 코드: 0 됐어요, 1 되돌릴 게 없거나 못 했어요, 2 잘못 불렀어요.
 * run, each, on은 명령의 끝 코드 그대로(기록을 못 켜면 125, 실행 못 하면 126, 없으면 127).
 *
 * 리눅스에는 /proc/self/undo가 없어서 이 프로그램은 Ferrox에서만 쓸모가 있어요. */
#define _GNU_SOURCE
#pragma GCC optimize("Os")
#include <errno.h>
#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

/* 리눅스에서 가짜 커널로 시험할 때 -D로 바꿔요. */
#ifndef UNDO_FILE
#define UNDO_FILE "/proc/self/undo"
#define SIGNED_FILE "/proc/signed"
#endif
#ifndef HISTORY_FILE
#define HISTORY_FILE "/proc/undo"
#endif
#ifndef STATUS_FILE
#define STATUS_FILE "/proc/undo_status"
#endif
#ifndef DEMO_FILE
#define DEMO_FILE "/usr/share/ferrox/undo-demo.sh"
#endif

#define FEW 12       /* 경로를 이만큼만 보여 줘요(나머지는 undo show) */
#define LABEL_COLS 160

/* ---- 찍기 --------------------------------------------------------------------------------------- */

static char obuf[4096];
static size_t olen;
static int ofd = 1;

static void flush(void) {
    size_t done = 0;
    while (done < olen) {
        ssize_t n = write(ofd, obuf + done, olen - done);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) break;
        done += (size_t)n;
    }
    olen = 0;
}

static void to(int fd) {
    if (fd != ofd) flush();
    ofd = fd;
}

static void raw(const char *s, size_t n) {
    while (n > 0) {
        size_t k = sizeof obuf - olen;
        if (k > n) k = n;
        memcpy(obuf + olen, s, k);
        olen += k;
        s += k;
        n -= k;
        if (olen == sizeof obuf) flush();
    }
}

static void p(const char *s) { raw(s, strlen(s)); }

static char *digits(unsigned long long v, char *end) {
    *--end = 0;
    do *--end = (char)('0' + v % 10); while (v /= 10);
    return end;
}

static void num(unsigned long long v) {
    char b[24];
    p(digits(v, b + sizeof b));
}

static void spaces(int n) {
    while (n-- > 0) raw(" ", 1);
}

/* 이 자리에서 그대로 찍어도 되는 글자 하나의 바이트 수. 0이면 첫 바이트를 \xNN으로 찍어요. *cols는 화면 칸 수. */
static size_t one_char(const unsigned char *s, size_t n, int *cols) {
    static const unsigned min[5] = {0, 0, 0x80, 0x800, 0x10000};
    unsigned c = s[0];
    size_t len = c < 0x80 ? 1 : c >= 0xf0 && c < 0xf5 ? 4 : c >= 0xe0 && c < 0xf0 ? 3 : c >= 0xc2 && c < 0xe0 ? 2 : 0;
    *cols = 1;
    if (len == 1) return c >= 0x20 && c != 0x7f;
    if (len == 0 || len > n) return 0;
    c &= 0x7fu >> len;
    for (size_t i = 1; i < len; i++) {
        if ((s[i] & 0xc0) != 0x80) return 0;
        c = c << 6 | (s[i] & 0x3f);
    }
    if (c < min[len] || c > 0x10ffff || (c >= 0xd800 && c < 0xe000)) return 0;
    /* C1 제어 글자, 줄 나누기, 글 방향 바꾸기(이름을 뒤집어 속이는 데 써요) */
    if (c < 0xa0 || (c >= 0x200e && c <= 0x200f) || (c >= 0x2028 && c <= 0x202e) || (c >= 0x2066 && c <= 0x2069)) return 0;
    if ((c >= 0x1100 && c < 0x1160) || (c >= 0x2e80 && c < 0xa4d0) || (c >= 0xac00 && c < 0xd7a4) || (c >= 0xf900 && c < 0xfb00)
        || (c >= 0xfe30 && c < 0xfe70) || (c >= 0xff00 && c < 0xff61) || (c >= 0x20000 && c < 0x40000))
        *cols = 2;
    return len;
}

/* 남이 지은 글. max칸(0이면 끝없이)을 넘으면 "..."으로 줄여요. */
static void safe(const char *text, size_t n, int max) {
    const unsigned char *s = (const unsigned char *)text;
    size_t cut = n;
    int at = 0, w;
    if (max > 0) {
        size_t room = 0;
        for (size_t i = 0; i < n;) {
            size_t k = one_char(s + i, n - i, &w);
            if (k == 0) k = 1, w = 4;
            if (at + w <= max - 3) room = i + k;
            at += w;
            i += k;
            if (at > max) {
                cut = room;
                break;
            }
        }
    }
    for (size_t i = 0; i < cut;) {
        size_t k = one_char(s + i, n - i, &w);
        if (k == 0) {
            char x[4] = {'\\', 'x', "0123456789abcdef"[s[i] >> 4], "0123456789abcdef"[s[i] & 15]};
            raw(x, 4);
            i++;
        } else {
            raw(text + i, k);
            i += k;
        }
    }
    if (cut < n) p("...");
}

static void leave(int code) __attribute__((noreturn));
static void leave(int code) {
    flush();
    _exit(code);
}

static void complain(const char *a, const char *b, const char *c) {
    to(2);
    p("undo: ");
    p(a);
    safe(b, strlen(b), 200);
    p(c);
    p("\n");
}

static void usage(int code) {
    if (code) {
        to(2);
        p("usage: undo [-k] [-p] [-s] [ID] | to ID | redo [-s] [ID] | list [-j] | show [ID] | status\n"
          "       undo run|each [-s] [-v] -- COMMAND... | on [-s] [COMMAND...] | forget ID|all | limit | demo\n"
          "undo -h explains them.\n");
        leave(code);
    }
    p("usage: undo [ID]                  undo the last command (again: the one before), or command ID\n"
      "       undo -p [ID]               show what would change, change nothing\n"
      "       undo -k [ID]               first kill what still runs in that command\n"
      "       undo -s [ID]               leave out what other commands changed later\n"
      "       undo to ID                 undo command ID and everything after it\n"
      "       undo redo [-s] [ID]        undo the undo\n"
      "       undo list [-j]             the recorded commands (-j: one JSON object per line)\n"
      "       undo show [ID]             what a command changed\n"
      "       undo status                is recording on here, and how much is kept\n"
      "       undo run [-s] [-v] -- COMMAND...   run COMMAND, recorded as one command\n"
      "       undo each [-s] [-v] -- COMMAND...  every program COMMAND starts is its own command\n"
      "       undo on [-s] [COMMAND...]          start a recorded shell (or COMMAND)\n"
      "       undo forget ID|all         drop history for good (root)\n"
      "       undo limit [ram=MiB] [disk=PERCENT]   how much history to keep (root)\n"
      "       undo demo                  a one minute demonstration\n"
      "  -s with run, each, on: strict, refuse to destroy data once the history is full\n"
      "See man undo.\n");
    leave(code);
}

/* ---- 커널과 이야기하기 ---------------------------------------------------------------------------- */

/* 끝까지 읽어요. Ferrox의 /proc은 읽을 때마다 글을 새로 만들어서, 나눠 읽으면 앞뒤가 안 맞을 수 있어요.
 * 그래서 넉넉한 자리에 한 번에 읽고, 자리가 모자랐을 때만(꽉 찼을 때만) 두 배로 늘려 처음부터 다시 읽어요. */
static char *slurp(int fd, size_t *len) {
    for (size_t cap = 256 * 1024;; cap *= 2) {
        char *buf = mmap(NULL, cap, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (buf == MAP_FAILED) return NULL;
        ssize_t n;
        do n = pread(fd, buf, cap - 1, 0); while (n < 0 && errno == EINTR);
        if (n >= 0 && ((size_t)n < cap - 1 || cap >= 64u * 1024 * 1024)) {
            *len = (size_t)n;
            return buf;
        }
        int e = errno;
        munmap(buf, cap);
        errno = e;
        if (n < 0) return NULL;
    }
}

static char *slurp_path(const char *path, size_t *len) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return NULL;
    char *t = slurp(fd, len);
    int e = errno;
    close(fd);
    errno = e;
    return t;
}

static char *answer;       /* 커널의 답 전체 */
static size_t answer_len;
static int not_recording;  /* 부탁하기 전에 봐 둔 것: 여기는 기록이 꺼져 있어요(부탁한 뒤에는 같은 파일이 답을 줘요) */
static int request_errno;  /* 쓰기가 실패한 까닭(0이면 됐어요) */

static void cannot_open(const char *what) {
    int e = errno;
    complain(what, strerror(e), e == ENOENT ? " (is this Ferrox 50 or later?)" : "");
}

/* 부탁 한 줄을 쓰고 답을 읽어요. 커널에 닿지도 못했으면 -1. 됐는지는 request_errno로 봐요. */
static int request(const char *a, const char *b, const char *c) {
    char line[256];
    size_t n = 0;
    const char *words[3] = {a, b, c};
    for (int i = 0; i < 3; i++) {
        if (!words[i]) continue;
        size_t k = strlen(words[i]);
        if (n + k + 2 > sizeof line) {
            complain("request too long", "", "");
            leave(2);
        }
        if (n) line[n++] = ' ';
        memcpy(line + n, words[i], k);
        n += k;
    }
    answer = NULL;
    answer_len = 0;
    int fd = open(UNDO_FILE, O_RDWR | O_CLOEXEC);
    if (fd < 0) {
        cannot_open("cannot open " UNDO_FILE ": ");
        return -1;
    }
    ssize_t w = write(fd, line, n);
    request_errno = w < 0 ? errno : 0;
    answer = slurp(fd, &answer_len);
    if (!answer) answer_len = 0;
    close(fd);
    return 0;
}

/* 한 줄을 탭으로 나눠요. 나눈 칸 수를 돌려줘요. */
#define FIELDS 8
struct line {
    const char *s[FIELDS];
    size_t n[FIELDS];
    int count;
};

/* *at에서 한 줄을 읽고 다음 줄로 넘어가요. 끝이면 0. 마지막 칸은 남은 탭까지 다 담아요. */
static int next_line(const char **at, const char *end, struct line *l) {
    const char *s = *at;
    if (!s || s >= end) return 0;
    const char *nl = memchr(s, '\n', (size_t)(end - s));
    const char *stop = nl ? nl : end;
    *at = nl ? nl + 1 : end;
    memset(l, 0, sizeof *l);
    while (l->count < FIELDS) {
        const char *tab = l->count + 1 < FIELDS ? memchr(s, '\t', (size_t)(stop - s)) : NULL;
        l->s[l->count] = s;
        l->n[l->count] = (size_t)((tab ? tab : stop) - s);
        l->count++;
        if (!tab) break;
        s = tab + 1;
    }
    return 1;
}

static int is(const struct line *l, int i, const char *word) {
    return i < l->count && l->n[i] == strlen(word) && memcmp(l->s[i], word, l->n[i]) == 0;
}

static unsigned long long to_num(const char *s, size_t n) {
    unsigned long long v = 0;
    for (size_t i = 0; i < n && s[i] >= '0' && s[i] <= '9'; i++) v = v * 10 + (unsigned)(s[i] - '0');
    return v;
}

static unsigned long long field_num(const struct line *l, int i) { return i < l->count ? to_num(l->s[i], l->n[i]) : 0; }

/* "이름\t값" 줄들에서 값 찾기 */
static int key_value(const char *text, size_t len, const char *key, struct line *l) {
    const char *at = text;
    while (next_line(&at, text + len, l))
        if (is(l, 0, key) && l->count > 1) return 1;
    return 0;
}

/* ---- /proc/undo: 한 줄에 JSON 하나 ----------------------------------------------------------------- */

static const char *skip_ws(const char *s, const char *end) {
    while (s < end && (*s == ' ' || *s == '\t')) s++;
    return s;
}

/* 값 하나(글자열, 숫자, 배열, 객체, true ...)의 끝. 모양이 이상하면 end. */
static const char *skip_value(const char *s, const char *end) {
    int depth = 0, quoted = 0;
    for (; s < end; s++) {
        if (quoted) {
            if (*s == '\\') s++;
            else if (*s == '"') quoted = 0;
            if (!quoted && depth == 0) return s + 1;
            continue;
        }
        if (*s == '"') quoted = 1;
        else if (*s == '[' || *s == '{') depth++;
        else if (*s == ']' || *s == '}') {
            if (depth == 0) return s;
            if (--depth == 0) return s + 1;
        } else if (*s == ',' && depth == 0) return s;
    }
    return end;
}

/* 맨 바깥 객체의 key 값 시작. 값의 끝은 *stop. 모르는 칸은 그냥 건너뛰어요. */
static const char *json(const char *s, const char *end, const char *key, const char **stop) {
    size_t klen = strlen(key);
    s = skip_ws(s, end);
    if (s >= end || *s != '{') return NULL;
    s++;
    for (;;) {
        s = skip_ws(s, end);
        if (s >= end || *s != '"') return NULL;
        const char *k = s + 1;
        s = skip_value(s, end);
        const char *kend = s - 1;
        s = skip_ws(s, end);
        if (s >= end || *s != ':') return NULL;
        const char *v = skip_ws(s + 1, end);
        s = skip_value(v, end);
        if (kend >= k && (size_t)(kend - k) == klen && memcmp(k, key, klen) == 0) {
            *stop = s;
            return v;
        }
        s = skip_ws(s, end);
        if (s >= end || *s != ',') return NULL;
        s++;
    }
}

static unsigned long long json_num(const char *s, const char *end, const char *key) {
    const char *stop, *v = json(s, end, key, &stop);
    return v ? to_num(v, (size_t)(stop - v)) : 0;
}

/* 배열에 든 것의 수 */
static int json_count(const char *s, const char *end, const char *key) {
    const char *stop, *v = json(s, end, key, &stop);
    int n = 0;
    if (!v || *v != '[') return 0;
    for (v = skip_ws(v + 1, stop); v < stop && *v != ']'; v = skip_ws(v, stop)) {
        n++;
        v = skip_ws(skip_value(v, stop), stop);
        if (v < stop && *v == ',') v++;
    }
    return n;
}

static int json_is(const char *s, const char *end, const char *key, const char *want) {
    const char *stop, *v = json(s, end, key, &stop);
    return v && (size_t)(stop - v) == strlen(want) && memcmp(v, want, strlen(want)) == 0;
}

static unsigned hex4(const char *s) {
    unsigned v = 0;
    for (int i = 0; i < 4; i++) {
        int c = s[i] | 0x20;
        v = v << 4 | (unsigned)(c >= 'a' && c <= 'f' ? c - 'a' + 10 : c >= '0' && c <= '9' ? c - '0' : 0);
    }
    return v;
}

/* JSON 글자열을 풀어요. 줄바꿈과 탭은 \n, \t 두 글자로 남겨 둬서 한 줄에 찍을 수 있어요. */
static size_t json_text(const char *s, const char *end, const char *key, char *out, size_t max) {
    const char *stop, *v = json(s, end, key, &stop);
    size_t n = 0;
    if (!v || *v != '"') return 0;
    v++;
    if (stop > v && stop[-1] == '"') stop--;
    while (v < stop && n + 4 < max) {
        if (*v != '\\' || v + 1 >= stop) {
            out[n++] = *v++;
            continue;
        }
        char c = v[1];
        v += 2;
        if (c == '"' || c == '\\' || c == '/') out[n++] = c;
        else if (c == 'u' && v + 4 <= stop) {
            unsigned u = hex4(v);
            v += 4;
            if (u >= 0xd800 && u < 0xdc00 && v + 6 <= stop && v[0] == '\\' && v[1] == 'u') {
                u = 0x10000 + ((u - 0xd800) << 10) + (hex4(v + 2) - 0xdc00);
                v += 6;
            }
            if (u < 0x80) out[n++] = (char)u;
            else if (u < 0x800) out[n++] = (char)(0xc0 | u >> 6), out[n++] = (char)(0x80 | (u & 63));
            else if (u < 0x10000) out[n++] = (char)(0xe0 | u >> 12), out[n++] = (char)(0x80 | (u >> 6 & 63)), out[n++] = (char)(0x80 | (u & 63));
            else out[n++] = (char)(0xf0 | u >> 18), out[n++] = (char)(0x80 | (u >> 12 & 63)), out[n++] = (char)(0x80 | (u >> 6 & 63)),
                 out[n++] = (char)(0x80 | (u & 63));
        } else out[n++] = '\\', out[n++] = c;
    }
    return n;
}

static char *history;
static size_t history_len;

static int load_history(void) {
    history = slurp_path(HISTORY_FILE, &history_len);
    if (!history) history_len = 0;
    return history != NULL;
}

/* 다음 JSON 줄 */
static int next_record(const char **at, const char **s, const char **e) {
    const char *end = history + history_len;
    while (history && *at < end) {
        const char *nl = memchr(*at, '\n', (size_t)(end - *at));
        *s = *at;
        *e = nl ? nl : end;
        *at = nl ? nl + 1 : end;
        if (**s == '{') return 1;
    }
    return 0;
}

static int find_record(unsigned long long id, const char **s, const char **e) {
    if (!history && !load_history()) return 0;
    const char *at = history;
    while (next_record(&at, s, e))
        if (json_num(*s, *e, "cmd") == id) return 1;
    return 0;
}

/* "12: rm -rf project" */
static void name_command(unsigned long long id, int cols) {
    static char what[1024];
    const char *s, *e;
    num(id);
    if (!find_record(id, &s, &e)) return;
    size_t n = json_text(s, e, "what", what, sizeof what);
    if (n == 0) return;
    p(": ");
    safe(what, n, cols);
}

/* ---- 답을 글로 ------------------------------------------------------------------------------------ */

enum { DONE, PLAN, SHOW };

/* 자세한 줄의 종류: 커널이 쓰는 이름, 할 일(PLAN)일 때 쓰는 이름, 세는 말(하나, 여럿),
 * 한 일(DONE), 할 일(PLAN), 명령이 했던 일(SHOW) */
static const struct {
    const char *key, *plan, *one, *many, *verb[3];
} kinds[] = {
    {"restored", "restore", "name", "names", {"restored", "to restore", "restored"}},
    {"deleted", "delete", "name", "names", {"deleted", "to delete", "deleted"}},
    {"created", "create", "name", "names", {"created", "to create", "created"}},
    {"removed", "remove", "name", "names", {"removed", "to remove", "removed"}},
    {"replaced", "replace", "name", "names", {"switched back", "to switch back", "replaced"}},
    {"content", "content", "file content", "file contents", {"restored", "to restore", "changed"}},
    {"mode", "attrs", "file's attributes", "files' attributes", {"restored", "to restore", "changed"}},  /* 모드, 주인, 시각, 확장 속성 */
};
#define KINDS ((int)(sizeof kinds / sizeof kinds[0]))

static int kind_of(const struct line *l) {
    for (int i = 0; i < KINDS; i++)
        if (is(l, 0, kinds[i].key)) return i;
    return -1;
}

static void more_line(const char *indent, unsigned long long n, unsigned long long id, const char *how) {
    p(indent);
    p("... and ");
    num(n);
    p(" more");
    if (how) {
        p(" (undo ");
        p(how);
        if (id) p(" "), num(id);
        p(")");
    }
    p("\n");
}

/* "command 14" -> "command 14 (vi a.txt)", "outside" -> 기록하지 않는 프로그램 */
static void who(const struct line *l, int i) {
    if (i < l->count && l->n[i] > 8 && memcmp(l->s[i], "command ", 8) == 0) {
        static char what[512];
        const char *s, *e;
        safe(l->s[i], l->n[i], 40);
        if (find_record(to_num(l->s[i] + 8, l->n[i] - 8), &s, &e)) {
            size_t n = json_text(s, e, "what", what, sizeof what);
            if (n) p(" ("), safe(what, n, 40), p(")");
        }
    } else p("something that is not in the history");
}

/* conflict/skipped 줄의 "PATH: 까닭" */
static void conflict_line(const struct line *l) {
    static const char *const why[][2] = {
        {"name", "this name was used again by "},
        {"content", "its content was changed later by "},
        {"mode", "its attributes were changed later by "},
        {"gone", "it was removed later by "},
        {"inside", "it has newer files inside, from "},
        {"moved", "it was moved later by "},
        {"mounted", "a file system is mounted on it; umount it first"},
    };
    p("  ");
    safe(l->s[1], l->n[1], 0);
    p(": ");
    size_t i;
    for (i = 0; i < sizeof why / sizeof why[0]; i++)
        if (is(l, 3, why[i][0])) break;
    p(i < sizeof why / sizeof why[0] ? why[i][1] : "it was changed later by ");
    if (!is(l, 3, "mounted")) who(l, 2);
    p("\n");
}

/* 답의 첫 줄 뒤에 오는 자세한 줄들: 몇 개인지 한 줄, 경로(limit개까지), 되돌릴 수 없는 일, 빼놓은 것. */
static void details(int mood, unsigned long long id, int limit, const char *outside) {
    const char *end = answer + answer_len, *at;
    struct line l;
    int count[KINDS] = {0}, total = 0, lost = 0, noutside = 0, nskipped = 0, shown = 0;
    unsigned long long unseen = 0;
    at = answer;
    next_line(&at, end, &l);
    const char *body = at;
    while (next_line(&at, end, &l)) {
        int k = kind_of(&l);
        if (k >= 0) count[k]++, total++;
        else if (is(&l, 0, "outside")) noutside++;
        else if (is(&l, 0, "skipped")) nskipped++;
        else if (is(&l, 0, "lost") && l.count > 1) lost = 1, p("  it can not be undone: "), safe(l.s[1], l.n[1], 0), p("\n");
        else if (is(&l, 0, "more")) unseen += field_num(&l, 1);
    }
    if (total || nskipped || unseen) {
        const char *sep = "  ";
        for (int k = 0; k < KINDS; k++) {
            if (!count[k]) continue;
            p(sep);
            num((unsigned)count[k]);
            p(" ");
            p(count[k] == 1 ? kinds[k].one : kinds[k].many);
            p(" ");
            p(kinds[k].verb[mood]);
            sep = ", ";
        }
        if (nskipped) p(sep), num((unsigned)nskipped), p(" left alone"), sep = ", ";
        /* 커널은 1000줄까지만 자세히 알려 줘요. */
        if (unseen) p(sep), num(unseen), p(" more changes");
        p("\n");
    } else if (!noutside && !lost) p(mood == SHOW ? "  it changed nothing\n" : "  nothing had to change\n");
    for (at = body; next_line(&at, end, &l);) {
        int k = kind_of(&l);
        if (k < 0 || l.count < 2) continue;
        if (limit && shown == limit) break;
        shown++;
        const char *word = mood == PLAN || is(&l, 0, "mode") ? kinds[k].plan : kinds[k].key;
        p("    ");
        p(word);
        spaces(10 - (int)strlen(word));
        safe(l.s[1], l.n[1], 0);
        if (is(&l, 2, "now")) p(is(&l, 0, "created") ? "  (removed again later)" : "  (put back later)");
        p("\n");
    }
    if ((unsigned long long)total + unseen > (unsigned)shown)
        more_line("    ", (unsigned long long)total + unseen - (unsigned)shown, id, mood == SHOW || !id ? NULL : "show");
    shown = 0;
    for (at = body; next_line(&at, end, &l);) {
        if (!is(&l, 0, "outside") || l.count < 2) continue;
        if (limit && shown == limit) {
            more_line("  ", (unsigned)(noutside - shown), id, id ? "show" : NULL);
            break;
        }
        shown++;
        p("  ");
        p(outside);
        safe(l.s[1], l.n[1], 0);
        p("\n");
    }
    shown = 0;
    for (at = body; nskipped && next_line(&at, end, &l);) {
        if (!is(&l, 0, "skipped") || l.count < 2) continue;
        if (!shown) p("  left alone:\n");
        if (limit && shown == limit) {
            more_line("  ", (unsigned)(nskipped - shown), 0, NULL);
            break;
        }
        shown++;
        p("  ");
        conflict_line(&l);
    }
    for (at = body; next_line(&at, end, &l);) {
        if (!is(&l, 0, "others") || l.count < 3) continue;
        p("  not touched: ");
        p(field_num(&l, 1) == 1 ? "command " : "commands ");
        safe(l.s[2], l.n[2], 0);
        p(" of other shells or users (undo each by its number)\n");
    }
}

/* 커널이 거절했을 때. id는 부탁한 번호(0이면 last). 돌려주는 값은 끝 코드. */
static int refused(const char *verb, unsigned long long id) {
    static const struct {
        int err;
        const char *code, *text;
    } codes[] = {
        {ENOENT, "none", "nothing to undo"},
        {EBUSY, "running", "that command is still running"},
        {EBUSY, "inside", "this undo runs inside the command it would undo; leave that first"},
        {EPERM, "denied", "not allowed"},
        {EEXIST, "conflict", "something changed the same files later"},
        {ERANGE, "lost", "the old data of that command was not kept"},
        {EINVAL, "bad", "the kernel did not understand the request"},
        {ENOSPC, "space", "no space left to undo this"},
        {0, "io", "input/output error"},
    };
    const char *at = answer, *end = answer + answer_len;
    struct line l = {.count = 0};
    int have = answer && next_line(&at, end, &l) && is(&l, 0, "error");
    size_t c;
    for (c = 0; c + 1 < sizeof codes / sizeof codes[0]; c++)
        if (have ? is(&l, 1, codes[c].code) : codes[c].err == request_errno || (request_errno == EACCES && codes[c].err == EPERM)) break;
    const char *code = codes[c].code;
    to(2);
    p("undo: ");
    if (have && l.count > 2 && l.n[2]) safe(l.s[2], l.n[2], 0);
    else p(strcmp(code, "none") == 0 && strcmp(verb, "redo") == 0 ? "nothing to redo" : codes[c].text);
    p("\n");
    /* 번호 없이 불렀으면 커널의 말에서 번호를 얻어요("command 12 is still running"). */
    if (!id && have && l.count > 2) {
        const char *m = memmem(l.s[2], l.n[2], "command ", 8);
        if (m) id = to_num(m + 8, (size_t)(l.s[2] + l.n[2] - m - 8));
    }
    int more = 0, conflicts = 0, by_command = 0;
    if (have) {
        struct line d;
        for (const char *q = at; next_line(&q, end, &d);) {
            if (is(&d, 0, "conflict") && d.count > 1) {
                if (++conflicts <= FEW) conflict_line(&d);
                by_command |= d.count > 2 && !is(&d, 2, "outside");
            } else if (kind_of(&d) >= 0) more++;
        }
        if (conflicts > FEW) more_line("  ", (unsigned)(conflicts - FEW), 0, NULL);
        if (more) {
            int check = strcmp(verb, "check") == 0;
            p(check ? "the rest could be undone:\n" : "already changed before it stopped:\n");
            details(check ? PLAN : DONE, 0, FEW, "cannot be undone: ");
        }
    }
    int redo = strcmp(verb, "redo") == 0, all = strcmp(verb, "to") == 0;
    if (strcmp(code, "conflict") == 0) {
        /* to는 순서대로 되돌리다 멈춘 거라, 그 명령만 -s로 되돌리고 다시 하면 돼요. */
        p("  ");
        if (by_command && !all) {
            p("undo the later commands first, ");
            if (id && !redo) p("go back to before this one with \"undo to "), num(id), p("\", ");
            p("or ");
        }
        p("leave these out with \"undo ");
        if (redo) p("redo ");
        p("-s");
        if (all) p(" ID\", then repeat this");
        else {
            if (id) p(" "), num(id);
            p("\"");
        }
        p("\n");
    } else if (strcmp(code, "running") == 0 && strcmp(verb, "kill") != 0) {
        /* `undo to`는 도는 명령 앞에서 멈춘 거라, 부탁한 번호가 아니라 도는 명령의 번호를 대요. */
        const char *m = all && have && l.count > 2 ? memmem(l.s[2], l.n[2], "command ", 8) : NULL;
        if (m) id = to_num(m + 8, (size_t)(l.s[2] + l.n[2] - m - 8));
        p("  wait for it, or stop it and undo it with \"undo -k");
        if (id) p(" "), num(id);
        p(all ? "\", then repeat this\n" : "\"\n");
    } else if (strcmp(code, "denied") == 0 && id && !all && !redo && memmem(l.s[2], l.n[2], "as another user", 15)) {
        /* sudo를 한 번 쓴 뒤의 undo: sudo가 자기 기록 파일을 고쳐서 그 명령에서 막혀요. */
        p("  root can do it with \"undo "), num(id), p("\"; your older commands can still be undone by number: see \"undo list\"\n");
    } else if (strcmp(code, "lost") == 0 && !all && !redo) {
        p("  older commands can still be undone by number: see \"undo list\"\n");
    } else if (strcmp(code, "none") == 0 && !id && !redo) {
        /* 기록이 꺼져 있어서 없는 걸 수도 있어요. */
        if (not_recording) p("  recording is off here; turn it on with \"undo on\", or use \"undo run -- COMMAND\"\n");
    }
    return strcmp(code, "bad") == 0 ? 2 : 1;
}

static int is_id(const char *s) {
    size_t n = strlen(s);
    return n > 0 && n < 19 && strspn(s, "0123456789") == n;
}

/* "last"나 번호. 다른 글이면 사용법을 보여 주고 끝나요. */
static const char *id_or_last(const char *s) {
    if (!s || strcmp(s, "last") == 0) return "last";
    if (!is_id(s)) {
        complain("not a command number: ", s, " (see undo list)");
        leave(2);
    }
    return s;
}

/* (51단계) pkg remove는 커널이 읽은 서명 목록도 내려요. 되돌린 목록 파일을 커널에 다시 알리지 않으면 enforce에서 돌아온 프로그램이
 * 안 돌아요. 믿을지는 커널이 서명을 보고 정하니 여기선 경로만 말해요(pkg와 같아요). */
static void load_signed_lists(void) {
    static const char dir[] = "/disk/share/signed/";
    const char *at = answer, *end = answer + answer_len;
    struct line l;
    while (at && next_line(&at, end, &l)) {
        if (kind_of(&l) < 0 || is(&l, 0, "removed") || is(&l, 0, "mode") || l.count < 2) continue;
        char b[300] = "load ";
        size_t n = l.n[1];
        if (n <= sizeof dir + 6 || n > sizeof b - 7 || memcmp(l.s[1], dir, sizeof dir - 1) != 0 || memcmp(l.s[1] + n - 7, ".signed", 7) != 0) continue;
        memcpy(b + 5, l.s[1], n);
        b[5 + n] = '\n';
        int fd = open(SIGNED_FILE, O_WRONLY | O_CLOEXEC);
        if (fd < 0) return;
        int refused = write(fd, b, n + 6) < 0;
        close(fd);
        size_t m = 0;
        char *mode = refused ? slurp_path(SIGNED_FILE, &m) : NULL;
        if (mode && !(m > 9 && memcmp(mode, "mode: off", 9) == 0))
            p("  the kernel refused "), safe(l.s[1], n, 0), p(" (see last_error in " SIGNED_FILE "): its programs may not run\n");
    }
}

/* undo, redo, check, to */
static int undo(const char *verb, const char *id, int skip) {
    size_t n = 0;
    const char *state = slurp_path(UNDO_FILE, &n);
    not_recording = state && n >= 9 && memcmp(state, "mode\tnone", 9) == 0;
    if (request(verb, id, skip ? "skip" : NULL) != 0) return 1;
    unsigned long long asked = is_id(id) ? to_num(id, strlen(id)) : 0;
    if (request_errno) return refused(verb, asked);
    const char *at = answer, *end = answer + answer_len;
    struct line l = {.count = 0};
    unsigned long long done = asked;
    if (answer && next_line(&at, end, &l) && is(&l, 0, "ok") && l.count > 2) done = field_num(&l, 2);
    const char *past = strcmp(verb, "redo") == 0 ? "redid" : strcmp(verb, "check") == 0 ? "would undo" : "undid";
    p(past);
    if (strcmp(verb, "to") == 0 && l.count > 3) {
        /* 번호가 여러 개: ok\tto\t14\t13\t12 */
        const char *stop = memchr(answer, '\n', answer_len), *s = l.s[2];
        if (!stop) stop = end;
        int n = 1;
        for (const char *q = s; q < stop; q++) n += *q == '\t';
        p(" ");
        num((unsigned)n);
        p(" commands\n");
        for (int i = 0; s && s < stop; i++) {
            const char *tab = memchr(s, '\t', (size_t)(stop - s));
            if (i == FEW) {
                more_line("  ", (unsigned)(n - i), 0, NULL);
                break;
            }
            p("  command ");
            name_command(to_num(s, (size_t)((tab ? tab : stop) - s)), LABEL_COLS);
            p("\n");
            s = tab ? tab + 1 : NULL;
        }
        done = 0;
    } else {
        p(" command ");
        if (done) name_command(done, LABEL_COLS);
        p("\n");
    }
    details(strcmp(verb, "check") == 0 ? PLAN : DONE, done, FEW, strcmp(verb, "redo") == 0 ? "not done again: " : "not undoable: ");
    if (strcmp(verb, "check") != 0) load_signed_lists();
    /* 지금 있는 폴더를 만든 명령을 되돌렸으면, 뒤에 치는 명령이 모두 까닭 모를 ENOENT로 실패해요. */
    if (strcmp(verb, "check") != 0 && access(".", F_OK) != 0 && errno == ENOENT)
        p("  the directory you are in is gone now: cd somewhere else\n");
    return 0;
}

/* -k: 아직 도는 명령이면 그 안의 프로세스를 끝내고 나서 */
static int kill_first(const char *id) {
    unsigned long long n = is_id(id) ? to_num(id, strlen(id)) : 0;
    if (!n) {
        /* 번호가 없으면 last가 무엇인지 커널에게 물어봐요(check는 아무것도 바꾸지 않아요). */
        if (request("check", id, NULL) != 0) return 1;
        const char *at = answer;
        struct line l = {.count = 0};
        if (answer) next_line(&at, answer + answer_len, &l);
        if (request_errno && !is(&l, 1, "running") && request_errno != EBUSY) return 0;  /* 다른 까닭: undo가 알려 줘요 */
        if (!request_errno) return 0;                                                    /* 도는 것이 없어요 */
        const char *m = l.count > 2 ? memmem(l.s[2], l.n[2], "command ", 8) : NULL;
        if (m) n = to_num(m + 8, (size_t)(l.s[2] + l.n[2] - m - 8));
        if (!n && load_history()) {
            const char *s, *e;
            for (at = history; next_record(&at, &s, &e);)
                if (json_is(s, e, "state", "\"running\"")) n = json_num(s, e, "cmd");
        }
        if (!n) return 0;
    }
    char b[24];
    if (request("kill", digits(n, b + sizeof b), NULL) != 0) return 1;
    /* 도는 것이 없다는 답은 괜찮아요. 못 끝냈으면(남의 명령 같은) 거기서 멈춰요. */
    if (request_errno && request_errno != ENOENT) return refused("kill", n);
    return 0;
}

/* ---- 보기 ---------------------------------------------------------------------------------------- */

/* 오늘이면 "23:59:00", 아니면 "12-20 23:59"(올해가 아니면 "2025-12-20"). 기록은 껐다 켜도 남아서 어제 것일 수 있어요. */
#define WHEN 12
static int same_day(unsigned long long t) {
    time_t when = (time_t)t, now = time(NULL);
    struct tm a, b;
    return localtime_r(&when, &a) && localtime_r(&now, &b) && a.tm_year == b.tm_year && a.tm_yday == b.tm_yday;
}

static void clock_time(unsigned long long t, char out[WHEN]) {
    time_t when = (time_t)t, now = time(NULL);
    struct tm tm, today;
    memcpy(out, "--:--:--", 9);
    if (!localtime_r(&when, &tm) || !localtime_r(&now, &today)) return;
    /* strftime은 정적 프로그램에 날짜 이름 표까지 끌고 와서 손으로 적어요(핵심판 크기). */
    int year = tm.tm_year + 1900, day = same_day(t), old = tm.tm_year != today.tm_year;
    int a[4] = {tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min}, b[3] = {tm.tm_hour, tm.tm_min, tm.tm_sec}, c[4] = {year / 100 % 100, year % 100, tm.tm_mon + 1, tm.tm_mday};
    const int *v = day ? b : old ? c : a;
    const char *gap = day ? "::" : old ? "\0--" : "- :";
    for (int i = 0; i < (day ? 3 : 4); i++) {
        *out++ = (char)('0' + v[i] / 10);
        *out++ = (char)('0' + v[i] % 10);
        if (i < (day ? 2 : 3) && gap[i]) *out++ = gap[i];
    }
    *out = 0;
}

/* "4 names, 1 file" */
static void change_text(const char *s, const char *e, char *out, size_t max) {
    static const char *const words[3][3] = {{"names", " name", " names"}, {"files", " file", " files"}, {"", " outside", " outside"}};
    size_t n = 0;
    out[0] = 0;
    for (int i = 0; i < 3; i++) {
        unsigned long long v = i < 2 ? json_num(s, e, words[i][0]) : (unsigned long long)json_count(s, e, "outside");
        char b[24], *d = digits(v, b + sizeof b);
        const char *w = words[i][v == 1 ? 1 : 2];
        if (v == 0 || n + strlen(d) + strlen(w) + 3 > max) continue;
        if (n) memcpy(out + n, ", ", 2), n += 2;
        strcpy(out + n, d);
        strcat(out + n, w);
        n += strlen(out + n);
    }
}

static int width_of_terminal(void) {
    struct winsize w;
    if (ioctl(1, TIOCGWINSZ, &w) == 0 && w.ws_col >= 40) return w.ws_col;
    return 0;
}

static int list(int as_json) {
    if (!load_history()) {
        cannot_open("cannot read " HISTORY_FILE ": ");
        return 1;
    }
    if (as_json) {
        raw(history, history_len);
        return 0;
    }
    const char *at, *s, *e;
    char b[24], change[64];
    int idw = 2, chw = 7, rows = 0, later = 0, whw = 8, cut = 0, old = 0;
    unsigned long long boot = 0;
    for (at = history; next_record(&at, &s, &e); rows++) {
        int w = (int)strlen(digits(json_num(s, e, "cmd"), b + sizeof b));
        if (w > idw) idw = w;
        change_text(s, e, change, sizeof change);
        if ((int)strlen(change) > chw) chw = (int)strlen(change);
        if (!same_day(json_num(s, e, "t"))) whw = 11;
    }
    if (rows == 0) {
        to(2);
        p("undo: no recorded command has changed a file yet\n");
        return 0;
    }
    int cols = width_of_terminal();
    int room = cols ? cols - (idw + 1 + 2 + 7 + 2 + chw + 2 + whw + 2) - 1 : LABEL_COLS;
    if (room < 16) room = 16;
    spaces(idw - 2);
    p("ID   STATE    CHANGES");
    spaces(chw - 7);
    p("  WHEN");
    spaces(whw - 2);
    p("COMMAND\n");
    for (at = history; next_record(&at, &s, &e);) {
        static char what[1024];
        char when[WHEN];
        /* 껐다 켤 때마다 그 앞의 명령과 뒤의 명령 사이에 금을 그어요. */
        unsigned long long b2 = json_num(s, e, "boot");
        if (boot && b2 != boot) p("--- the computer was restarted here ---\n");
        boot = b2;
        old = json_is(s, e, "before_boot", "true");
        char *id = digits(json_num(s, e, "cmd"), b + sizeof b);
        int star = json_count(s, e, "later") > 0 || json_is(s, e, "later_outside", "true");
        later |= star;
        spaces(idw - (int)strlen(id));
        p(id);
        p(star ? "*  " : "   ");
        size_t n = json_text(s, e, "state", what, sizeof what);
        if (n == 3 && memcmp(what, "cut", 3) == 0) memcpy(what, "cut off", n = 7), cut = 1;
        safe(what, n, 9);
        spaces(9 - (int)(n < 9 ? n : 9));
        change_text(s, e, change, sizeof change);
        p(change);
        spaces(chw + 2 - (int)strlen(change));
        clock_time(json_num(s, e, "t"), when);
        p(when);
        spaces(whw + 2 - (int)strlen(when));
        n = json_text(s, e, "what", what, sizeof what);
        safe(what, n, room);
        p("\n");
    }
    if (old) p("--- the computer was restarted here ---\n");
    if (later) p("* something changed the same files later (undo -p ID shows what)\n");
    if (cut) p("cut off: the power went off while it ran, or just after\n");
    return 0;
}

static int show(const char *id) {
    if (request("show", id, NULL) != 0) return 1;
    unsigned long long n = is_id(id) ? to_num(id, strlen(id)) : 0;
    if (request_errno) return refused("show", n);
    const char *at = answer, *end = answer + answer_len;
    struct line l = {.count = 0};
    if (answer && next_line(&at, end, &l) && l.count > 2) n = field_num(&l, 2);
    int have = 0;
    while (!have && next_line(&at, end, &l)) have = is(&l, 0, "info") && l.count >= 7;
    p("command ");
    if (have) {
        char when[WHEN];
        num(field_num(&l, 1));
        p(": ");
        safe(l.s[3], l.n[3], 0);
        p("\n  ");
        safe(l.s[2], l.n[2], 0);
        p(", started at ");
        clock_time(field_num(&l, 6), when);
        p(when);
        p(" by uid ");
        num(field_num(&l, 4));
        p(" (pid ");
        num(field_num(&l, 5));
        p(")\n");
    } else {
        name_command(n, 0);
        p("\n");
    }
    details(SHOW, n, 0, "not undoable: ");
    return 0;
}

static void size_text(unsigned long long v) {
    static const char *const unit[] = {" bytes", " KiB", " MiB", " GiB"};
    int u = 0;
    unsigned tenth = 0;
    while (v >= 1024 && u < 3) tenth = (unsigned)(v % 1024 * 10 / 1024), v /= 1024, u++;
    num(v);
    if (u && tenth) p("."), num(tenth);
    p(unit[u]);
}

static unsigned long long counter(const char *t, size_t n, const char *key) {
    struct line l;
    return key_value(t, n, key, &l) ? field_num(&l, 1) : 0;
}

static int status(void) {
    size_t n = 0, sn = 0;
    char *t = slurp_path(UNDO_FILE, &n);
    struct line l;
    if (!t) {
        cannot_open("cannot open " UNDO_FILE ": ");
        return 1;
    }
    p("recording  ");
    if (!key_value(t, n, "mode", &l) || is(&l, 1, "none")) p("off here (start it: undo on, undo run -- COMMAND)");
    else {
        p(is(&l, 1, "on") ? "on, each command by itself" : is(&l, 1, "each") ? "on, each program started here by itself"
                                                                              : "on, everything here is one command");
        if (counter(t, n, "strict")) p(", strict");
        if (counter(t, n, "sealed")) p(", sealed");
        p(" (session ");
        num(counter(t, n, "session"));
        p(", command ");
        num(counter(t, n, "command"));
        p(")");
    }
    p("\n");
    char *s = slurp_path(STATUS_FILE, &sn);
    if (!s) return 0;
    p("history    ");
    num(counter(s, sn, "commands"));
    p(" commands, ");
    num(counter(s, sn, "running"));
    p(" running, ");
    num(counter(s, sn, "undone"));
    p(" undone, ");
    num(counter(s, sn, "dropped"));
    p(" dropped to make room\nmemory     ");
    size_text(counter(s, sn, "held_ram"));
    p(" of ");
    size_text(counter(s, sn, "limit_ram"));
    p("\ndisk       ");
    size_text(counter(s, sn, "held_disk"));
    p(" of ");
    size_text(counter(s, sn, "limit_disk"));
    p("\nHistory of files on a disk survives a reboot (undo list, then undo ID); files\nin memory, such as /tmp, are gone after one.\n");
    return 0;
}

/* ---- 실행 ---------------------------------------------------------------------------------------- */

static void run(const char *mode, int strict, int verbose, char **cmd) __attribute__((noreturn));
static void run(const char *mode, int strict, int verbose, char **cmd) {
    if (request(mode, strict ? "strict" : NULL, NULL) != 0) leave(125);
    if (request_errno == EBUSY) {
        /* 이미 봉한 기록 안이에요(에이전트가 부른 것 같은). 바꾼 것은 바깥 기록에 남으니 그냥 실행해요. */
        complain("already inside a recorded session, running the command as part of it", "", "");
    } else if (request_errno) {
        refused(mode, 0);
        complain("recording did not start, so the command was not run", "", "");
        leave(125);
    } else if (verbose) {
        const char *at = answer;
        struct line l = {.count = 0};
        unsigned long long id = 0;
        if (answer && next_line(&at, answer + answer_len, &l) && is(&l, 0, "ok")) id = field_num(&l, 2);
        if (!id) {
            size_t n = 0;
            char *t = slurp_path(UNDO_FILE, &n);
            if (t) id = counter(t, n, "command");
        }
        char b[24];
        complain("command ", digits(id, b + sizeof b), "");
    }
    flush();
    const char *name = *cmd;
    if (name) execvp(name, cmd);
    else {
        /* 로그인 셸처럼: 이름 앞에 '-'를 붙여 /etc/profile을 읽게 해요. FERROX_UNDO=pid는 /etc/profile.d/undo.sh에게
         * "이 셸은 벌써 켰어요"라고 알려 줘요. 안 그러면 -s로 켠 것을 보통 기록으로 바꿔요. */
        name = getenv("SHELL");
        if (!name || name[0] != '/' || access(name, X_OK) != 0) name = "/bin/sh";
        const char *base = strrchr(name, '/') + 1;
        size_t vars = 0;
        while (environ[vars]) vars++;
        char dash[strlen(base) + 2], mark[40] = "FERROX_UNDO=", b[24], *env[vars + 2], *shell[2] = {dash, NULL};
        dash[0] = '-';
        strcpy(dash + 1, base);
        strcat(mark, digits((unsigned long long)getpid(), b + sizeof b));
        size_t n = 0;
        for (size_t i = 0; i < vars; i++)
            if (strncmp(environ[i], "FERROX_UNDO=", 12) != 0) env[n++] = environ[i];
        env[n++] = mark;
        env[n] = NULL;
        execve(name, shell, env);
    }
    int e = errno;
    to(2);
    p("undo: cannot run ");
    safe(name, strlen(name), 200);
    p(": ");
    p(strerror(e));
    p("\n");
    leave(e == ENOENT ? 127 : 126);
}

/* -s -v -k -p -j 같은 글자 하나짜리 옵션을 모아 비트로. 허락한 글자(allowed)가 아니면 사용법. */
static unsigned options(char ***argv, const char *allowed) {
    unsigned got = 0;
    while (**argv && (**argv)[0] == '-') {
        char *a = *(*argv)++;
        if (strcmp(a, "--") == 0) break;
        if (strcmp(a, "--help") == 0) usage(0);
        if (!a[1]) usage(2);
        for (a++; *a; a++) {
            const char *f = strchr(allowed, *a);
            if (*a == 'h') usage(0);
            if (!f) usage(2);
            got |= 1u << (f - allowed);
        }
    }
    return got;
}

static int change(const char *verb, const char *a, const char *b, const char *ok) {
    if (request(verb, a, b) != 0) return 1;
    if (request_errno) return refused(verb, is_id(a) ? to_num(a, strlen(a)) : 0);
    p(ok);
    p("\n");
    return 0;
}

int main(int argc, char **argv) {
    const char *verb = argc > 1 ? argv[1] : "";
    char **rest = argv + (argc > 1 ? 2 : 1);
    unsigned o;
    if (strcmp(verb, "to") == 0) {
        options(&rest, "");
        if (!rest[0] || rest[1] || !is_id(rest[0])) usage(2);
        leave(undo("to", rest[0], 0));
    }
    if (strcmp(verb, "redo") == 0) {
        o = options(&rest, "s");
        if (rest[0] && rest[1]) usage(2);
        leave(undo("redo", id_or_last(rest[0]), (int)o));
    }
    if (strcmp(verb, "list") == 0) {
        o = options(&rest, "j");
        if (rest[0]) usage(2);
        leave(list((int)o));
    }
    if (strcmp(verb, "show") == 0) {
        options(&rest, "");
        if (rest[0] && rest[1]) usage(2);
        leave(show(id_or_last(rest[0])));
    }
    if (strcmp(verb, "status") == 0) {
        if (rest[0]) usage(2);
        leave(status());
    }
    if (strcmp(verb, "run") == 0 || strcmp(verb, "each") == 0) {
        o = options(&rest, "sv");
        if (!rest[0]) usage(2);
        run(verb, o & 1, o & 2, rest);
    }
    if (strcmp(verb, "on") == 0) {
        o = options(&rest, "sv");
        run(verb, o & 1, o & 2, rest);
    }
    if (strcmp(verb, "forget") == 0) {
        if (!rest[0] || rest[1] || (strcmp(rest[0], "all") != 0 && !is_id(rest[0]))) usage(2);
        leave(change("forget", rest[0], NULL, "forgotten: this can no longer be undone"));
    }
    if (strcmp(verb, "limit") == 0) {
        if (!rest[0]) leave(status());
        for (int i = 0; rest[i]; i++) {
            const char *v = strchr(rest[i], '=');
            char *pct = strchr(rest[i], '%');
            if (pct && !pct[1]) *pct = 0;  /* disk=20% 도 받아요 */
            if (i > 1 || !v || !is_id(v + 1) || (strncmp(rest[i], "ram=", 4) != 0 && strncmp(rest[i], "disk=", 5) != 0)) usage(2);
        }
        leave(change("limit", rest[0], rest[1], "limit changed (see undo status)"));
    }
    if (strcmp(verb, "demo") == 0) {
        char *sh[8] = {"sh", DEMO_FILE};
        for (int i = 0; rest[i] && i < 5; i++) sh[i + 2] = rest[i];
        execv("/bin/sh", sh);
        complain("cannot run /bin/sh " DEMO_FILE ": ", strerror(errno), "");
        leave(1);
    }
    if (strcmp(verb, "help") == 0) usage(0);
    /* undo [-k] [-p] [-s] [번호] */
    rest = argv + 1;
    o = options(&rest, "kps");
    if (rest[0] && rest[1]) usage(2);
    const char *id = id_or_last(rest[0]);
    if (o & 2) leave(undo("check", id, (o & 4) != 0)); /* -p -s: -s가 할 일을 미리 보여 줘요 */
    if (o & 1) {
        int bad = kill_first(id);
        if (bad) leave(bad);
    }
    leave(undo("undo", id, (o & 4) != 0));
}
