/* 11단계: 프로세스. fork, waitpid, pipe, dup2, execve, system, popen. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

int main(void) {
    /* fork + 종료 코드 */
    pid_t pid = fork();
    if (pid == 0) _exit(42);
    int status = 0;
    waitpid(pid, &status, 0);
    printf("fork: child exited with %d\n", WIFEXITED(status) ? WEXITSTATUS(status) : -1);

    /* pipe: 자식이 쓰고 부모가 읽기 */
    int fds[2];
    pipe(fds);
    pid = fork();
    if (pid == 0) {
        close(fds[0]);
        const char *msg = "hello through a pipe";
        write(fds[1], msg, strlen(msg));
        _exit(0);
    }
    close(fds[1]);
    char buf[64] = {0};
    int n = 0, r;
    while ((r = read(fds[0], buf + n, sizeof buf - 1 - n)) > 0) n += r;
    close(fds[0]);
    waitpid(pid, NULL, 0);
    printf("pipe: parent read \"%s\"\n", buf);

    /* dup2 + execve: 자식의 출력을 파이프로 받아요 */
    pipe(fds);
    pid = fork();
    if (pid == 0) {
        dup2(fds[1], 1);
        close(fds[0]);
        close(fds[1]);
        char *args[] = {"chello", "from", "execve", NULL};
        char *env[] = {"PATH=/bin", NULL};
        execve("/bin/chello", args, env);
        _exit(127);
    }
    close(fds[1]);
    memset(buf, 0, sizeof buf);
    FILE *in = fdopen(fds[0], "r");
    int lines = 0;
    char line[128];
    while (fgets(line, sizeof line, in)) lines++;
    fclose(in);
    waitpid(pid, &status, 0);
    printf("execve: child printed %d lines, exit %d\n", lines, WEXITSTATUS(status));

    /* system(): /bin/sh -c 를 불러요 */
    fflush(stdout);
    int code = system("echo system says hi");
    printf("system: returned exit %d\n", WIFEXITED(code) ? WEXITSTATUS(code) : -1);

    /* system()에 파이프가 든 명령 */
    fflush(stdout);
    system("seq 1 3 | wc -l");

    /* popen(): 명령의 출력 읽기 */
    FILE *p = popen("seq 1 5", "r");
    int sum = 0, x;
    while (p && fscanf(p, "%d", &x) == 1) sum += x;
    int pc = p ? pclose(p) : -1;
    printf("popen: sum of seq 1 5 = %d, exit %d\n", sum, WIFEXITED(pc) ? WEXITSTATUS(pc) : -1);
    return 0;
}
