/* 11단계: 파일. stdio(fopen/fprintf/fgets/fseek), stat, 디렉터리 읽기, rename, unlink, mkdir.
 * 쓸 폴더를 인자로 받아요(없으면 /tmp). 램디스크(/tmp)와 디스크(/disk) 둘 다 시험해요. */
#include <dirent.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

int main(int argc, char **argv) {
    const char *dir = argc > 1 ? argv[1] : "/tmp";
    char path[256], path2[256], sub[256];
    snprintf(path, sizeof path, "%s/ctest.txt", dir);
    snprintf(path2, sizeof path2, "%s/ctest2.txt", dir);
    snprintf(sub, sizeof sub, "%s/cdir", dir);

    FILE *f = fopen(path, "w");
    if (!f) { printf("fopen %s: %s\n", path, strerror(errno)); return 1; }
    for (int i = 1; i <= 5; i++) fprintf(f, "line %d: %d squared is %d\n", i, i, i * i);
    fclose(f);

    f = fopen(path, "a");
    fputs("appended line\n", f);
    fclose(f);

    f = fopen(path, "r");
    char line[128];
    int lines = 0;
    while (fgets(line, sizeof line, f)) lines++;
    printf("wrote and read back %d lines\n", lines);
    fseek(f, 0, SEEK_END);
    long size = ftell(f);
    fseek(f, 7, SEEK_SET);
    int c = fgetc(f);
    printf("size %ld bytes, byte 7 is '%c'\n", size, c);
    fclose(f);

    struct stat st;
    if (stat(path, &st) == 0)
        printf("stat: %lld bytes, regular file: %s\n", (long long)st.st_size, S_ISREG(st.st_mode) ? "yes" : "no");

    if (rename(path, path2) == 0)
        printf("rename: %s, old name gone: %s\n", access(path2, F_OK) == 0 ? "ok" : "FAIL", access(path, F_OK) != 0 ? "yes" : "NO");
    else
        printf("rename: %s\n", strerror(errno));

    if (mkdir(sub, 0755) == 0 || errno == EEXIST) {
        stat(sub, &st);
        printf("mkdir: directory: %s\n", S_ISDIR(st.st_mode) ? "yes" : "no");
    } else {
        printf("mkdir: %s\n", strerror(errno));
    }

    DIR *d = opendir(dir);
    int found = 0, entries = 0;
    struct dirent *e;
    while (d && (e = readdir(d))) {
        entries++;
        if (strcmp(e->d_name, "ctest2.txt") == 0) found++;
        if (strcmp(e->d_name, "cdir") == 0) found++;
    }
    if (d) closedir(d);
    printf("readdir: found both new names: %s\n", found == 2 ? "yes" : "NO");

    errno = 0;
    printf("rmdir: %s\n", rmdir(sub) == 0 ? "ok" : strerror(errno));
    printf("unlink: %s\n", unlink(path2) == 0 ? "ok" : strerror(errno));
    printf("file gone: %s\n", access(path2, F_OK) != 0 && errno == ENOENT ? "yes" : "NO");
    return 0;
}
