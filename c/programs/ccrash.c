/* 11단계: 일부러 NULL 포인터에 써서 죽어요. 커널이 이 프로그램만 끝내고 셸은 살아 있어야 해요. */
#include <stdio.h>

int main(void) {
    printf("about to write to address 0...\n");
    fflush(stdout);
    volatile int *p = 0;
    *p = 1;
    printf("still alive?!\n");
    return 0;
}
