/* 11단계: 일부러 "동적 링크"로 빌드하는 프로그램(build.rs가 이 파일만 -static 없이 빌드해요).
 * 이 OS에는 동적 로더(ld.so)와 .so 파일이 없어서, 커널이 알기 쉬운 말로 거절해야 해요. */
#include <stdio.h>

int main(void) {
    printf("if you can read this, dynamic linking works\n");
    return 0;
}
