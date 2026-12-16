/* 26단계: 공유 라이브러리 시험용. build.rs가 -shared -fPIC로 빌드해서 /lib/libgreet.so로 넣어요.
 * cdynlib는 이걸 링크할 때 붙여 쓰고(DT_NEEDED), cdlopen은 실행 중에 dlopen으로 불러요. */
#include <stdio.h>

/* 라이브러리가 올라갈 때 동적 로더가 부르는 함수(초기화 배열)가 도는지 봐요. */
static int ready;
int greet_calls;

__attribute__((constructor)) static void greet_init(void) {
    ready = 42;
}

const char *greet(const char *name) {
    static char buf[128];
    greet_calls++;
    snprintf(buf, sizeof buf, "hello, %s, from libgreet.so (ready=%d, call %d)", name, ready, greet_calls);
    return buf;
}
