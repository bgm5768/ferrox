/*
 * (45단계) git과 git-remote-http(https·ftp 전송)를 합쳤어요.
 * 부른 이름(argv[0])이 git-remote-http(s)·git-remote-ftp(s)이거나 "git remote-https ..."처럼 불리면
 * 전송 도우미로 돌아요. 도우미 코드(remote-curl.c, http.c)는 libcurl을 쓰므로 git-remote-curl.so로 따로 두고
 * 그때만 dlopen으로 불러요. 그래서 git status 같은 보통 명령은 libcurl·OpenSSL을 올리지 않아요.
 * git-remote-curl.so는 실행 파일의 RUNPATH($ORIGIN/../lib)에서 찾아요.
 */
#include <dlfcn.h>
#include <stdio.h>
#include <string.h>
int git_cmd_main(int argc, const char **argv);

static int is_remote(const char *name)
{
	return !strcmp(name, "git-remote-http") || !strcmp(name, "git-remote-https") ||
	       !strcmp(name, "git-remote-ftp") || !strcmp(name, "git-remote-ftps");
}

static int remote(int argc, const char **argv)
{
	void *h = dlopen("git-remote-curl.so", RTLD_NOW | RTLD_GLOBAL);
	int (*fn)(int, const char **);
	if (!h) {
		fprintf(stderr, "fatal: cannot load git-remote-curl.so: %s\n", dlerror());
		return 128;
	}
	fn = (int (*)(int, const char **))dlsym(h, "remote_curl_cmd_main");
	if (!fn) {
		fprintf(stderr, "fatal: git-remote-curl.so: %s\n", dlerror());
		return 128;
	}
	return fn(argc, argv);
}

int cmd_main(int argc, const char **argv)
{
	const char *b = strrchr(argv[0], '/');
	b = b ? b + 1 : argv[0];
	if (is_remote(b))
		return remote(argc, argv);
	if (argc > 1 && !strncmp(argv[1], "remote-", 7)) {
		static char name[32] = "git-";
		if (strlen(argv[1]) < sizeof(name) - 4) {
			strcpy(name + 4, argv[1]);
			if (is_remote(name)) {
				argv[1] = name;
				return remote(argc - 1, argv + 1);
			}
		}
	}
	return git_cmd_main(argc, argv);
}
