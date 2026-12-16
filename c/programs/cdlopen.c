/* 26단계: 실행 중에 공유 라이브러리를 불러요(dlopen, dlsym, dlclose). 없는 라이브러리는 dlerror로 알려 줘요. */
#include <dlfcn.h>
#include <stdio.h>

int main(int argc, char **argv) {
    const char *lib = argc > 1 ? argv[1] : "libgreet.so";
    void *h = dlopen("libnothere.so", RTLD_NOW);
    printf("dlopen(libnothere.so): %s\n", h ? "loaded?!" : dlerror());
    h = dlopen(lib, RTLD_NOW);
    if (!h) {
        printf("dlopen(%s) failed: %s\n", lib, dlerror());
        return 1;
    }
    const char *(*greet)(const char *) = (const char *(*)(const char *))dlsym(h, "greet");
    int *calls = (int *)dlsym(h, "greet_calls");
    if (!greet || !calls) {
        printf("dlsym failed: %s\n", dlerror());
        return 1;
    }
    printf("%s\n", greet("dlopen"));
    printf("dlsym(greet_calls) = %d\n", *calls);
    printf("dlclose: %d\n", dlclose(h));
    return 0;
}
