/* 11단계, 26단계: 일부러 "동적 링크"로 빌드하는 프로그램(build.rs의 DYNAMIC_PROGRAMS).
 * 11단계에서는 커널이 알기 쉬운 말로 거절했어요. 26단계부터는 커널이 동적 로더
 * /lib/ld-musl-x86_64.so.1을 함께 올리고, 로더가 C 라이브러리를 이어 붙여서 돌아요. */
#include <stdio.h>
#include <sys/auxv.h>

int main(void) {
    unsigned long base = getauxval(AT_BASE);
    printf("if you can read this, dynamic linking works\n");
    printf("loader at %#lx, main at %p, printf at %p\n", base, (void *)main, (void *)printf);
    /* 26단계: setuid/setgid로 권한이 바뀌었으면 커널이 AT_SECURE=1을 줘요. 로더는 그때 LD_ 환경 변수를 무시해요. */
    printf("secure=%lu uid=%lu euid=%lu\n", getauxval(AT_SECURE), getauxval(AT_UID), getauxval(AT_EUID));
    return base != 0 ? 0 : 1;
}
