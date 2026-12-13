/* 11단계: 리눅스용으로 쓴 가장 작은 C 프로그램.
 * 이 파일은 이 OS를 전혀 몰라요. 리눅스에서 컴파일해도, 이 OS용으로 컴파일해도 똑같아요. */
#include <stdio.h>

int main(int argc, char **argv) {
    printf("Hello from C! (printf from musl libc)\n");
    printf("argc = %d\n", argc);
    for (int i = 0; i < argc; i++)
        printf("argv[%d] = \"%s\"\n", i, argv[i]);
    return 0;
}
