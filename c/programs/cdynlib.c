/* 26단계: 공유 라이브러리 libgreet.so를 링크해서 쓰는 프로그램(DT_NEEDED: libgreet.so, libc.so).
 * 동적 로더가 /lib/libgreet.so를 찾아 mmap으로 올리고, 주소를 고치고, 초기화 함수를 불러요. */
#include <stdio.h>

const char *greet(const char *name);
extern int greet_calls;

int main(int argc, char **argv) {
    printf("%s\n", greet(argc > 1 ? argv[1] : "world"));
    printf("%s\n", greet("again"));
    printf("greet_calls seen from the program: %d\n", greet_calls);
    return greet_calls == 2 ? 0 : 1;
}
