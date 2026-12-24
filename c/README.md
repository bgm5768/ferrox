# c/: 리눅스용 C 프로그램 (11단계부터)

이 폴더의 C 프로그램은 **이 OS를 전혀 모르는 평범한 리눅스 프로그램**이에요. `cargo build`를 하면
`build.rs`가 musl C 라이브러리로 정적 링크(`-static`)해서 빌드하고, 결과를 램디스크의 `/bin`에 넣어요.

| 폴더 | 무엇 |
|---|---|
| `programs/*.c` | 파일 하나가 프로그램 하나예요. `programs/이름.c` → `/bin/이름` |
| `lua/` | Lua 5.4.6 소스 그대로(lua.org 배포판과 같은 파일, 바꾼 곳 없음). `/bin/lua`가 돼요 |
| `busybox/` | (12단계) busybox 1.36.1 실행 파일과 다시 만드는 `build.sh`. `/bin/busybox`가 돼요 (`busybox/README.md`) |
| `pigz/` | (13단계) pigz 2.8(스레드로 나눠 압축) 실행 파일과 다시 만드는 `build.sh`. `/bin/pigz`가 돼요 (`pigz/README.md`) |
| `ports/` | (20단계) bash 5.3, nano 9.3, mandoc 1.14.6(man), sudo 1.9.17p2 실행 파일, 설명서, 다시 만드는 `build.sh` (`ports/README.md`) |
| `lib/*.c` | (26단계) 공유 라이브러리. `lib/이름.c` → `/lib/lib이름.so` (`-shared -fPIC`) |
| `prebuilt/` | 미리 빌드해 둔 결과. musl C 컴파일러가 없는 컴퓨터에서 `cargo build`하면 이걸 써요 |

## 필요한 것

```
sudo apt install musl-tools      # musl-gcc (Debian, Ubuntu)
```

컴파일러는 `MYOS_CC` → `musl-gcc` → `x86_64-linux-musl-gcc` 순서로 찾아요. 다른 이름이면
`MYOS_CC=경로/x86_64-linux-musl-gcc cargo build`처럼 알려 주세요. 하나도 없으면 `prebuilt/`를 쓰고 경고를 띄워요.

## 내 C 프로그램 넣기

1. `c/programs/myprog.c`를 만들어요. 리눅스에서 쓰듯이 쓰면 돼요(`printf`, `fopen`, `malloc`, `fork` ...).
2. 먼저 리눅스(내 컴퓨터)에서 돌려 보면 좋아요. **같은 파일이 그대로 이 OS에서도 돌아요.**
   ```
   musl-gcc -static -O2 -o /tmp/myprog c/programs/myprog.c && /tmp/myprog
   ```
3. `cargo build` 다음 `cargo run`, OS에서 `myprog`.

이름은 영어 30글자까지(램디스크 파일 이름 한도)예요. 파일 하나는 4 MiB까지 넣을 수 있어요.

## 여기 있는 프로그램

| 프로그램 | 보여 주는 것 |
|---|---|
| `chello` | `printf`, `argc`/`argv` |
| `cinfo` | `getenv`/`setenv`, `uname`, 시계, `nanosleep`, `errno`, 모르는 시스템 호출 → `ENOSYS` |
| `cmem` | `malloc`(작은 것은 `brk`, 큰 것은 `mmap`), `realloc`, `qsort`, 스택 2 MiB |
| `cfile [폴더]` | `fopen`/`fgets`/`fseek`, `stat`, `mkdir`, `readdir`, `rename`, `unlink` (`/tmp`와 `/disk`) |
| `cproc` | `fork`, `waitpid`, `pipe`, `dup2`, `execve`, `system`, `popen` |
| `ccrash` | NULL 포인터에 써서 죽어요. 이 프로그램만 끝나고 셸은 살아 있어요 |
| `cdynamic` | 일부러 **동적 링크**로 빌드해요. 11단계에서는 커널이 거절했고, 26단계부터 동적 로더로 돌아요 |
| `cdynlib` | (26단계) 공유 라이브러리 `/lib/libgreet.so`를 링크해서 써요(`ldd /bin/cdynlib`) |
| `cdlopen` | (26단계) `dlopen`, `dlsym`, `dlclose`로 실행 중에 `libgreet.so`를 불러요 |
| `lua` | 진짜 프로그램: Lua 5.4 인터프리터. `lua /home/hello.lua`, 그냥 `lua`는 대화형 |
| `csignal` | (12단계) 시그널 처리 함수, 막기, `sigsuspend`, `alarm`, `SIGCHLD`, `SIGPIPE`, `EINTR`, `sigaltstack`. `csignal ctrlc`는 Ctrl+C를 세 번 잡아요 |
| `cnettest` | (12단계) 소켓 검사 52가지(127.0.0.1): TCP, UDP, `poll`, `select`, 기다리지 않는 소켓, 옵션 |
| `chttpget 주소 [포트] [경로]` | (12단계) `getaddrinfo`와 TCP로 웹 페이지 받기 |
| `cudpecho [포트] [몇 번]` | (12단계) UDP 메아리 서버 |
| `ctcpserve [포트] [몇 명]` | (12단계) `poll`로 여러 손님을 받는 TCP 서버 |
| `busybox` | (12단계) 진짜 프로그램: `busybox wget`, `busybox nc`, `busybox httpd` ... |
| `cthread` | (13단계) 스레드 검사 25가지: `pthread_create`/`join`, 뮤텍스, 조건 변수, `__thread`, 시간 제한, `pthread_kill`, `pthread_cancel`, 스레드에서 `fork`. `cthread exit`, `mainexit`, `crash`, `wait`, `bench N`도 있어요 |
| `pigz` | (13단계) 진짜 pthread 프로그램: 병렬 gzip. `pigz -p 4 -k 파일` |
| `cpty` | (20단계) 가상 터미널 검사 20가지: `posix_openpt`, `openpty`, 자식 셸의 `tty`와 창 크기, 줄 편집, 에코, Ctrl+C, 끝 코드, `EIO`, 주인 쪽을 닫으면 `SIGHUP`, raw 모드 |
| `cunix` | (20단계) AF_UNIX 소켓 검사 35가지: `socketpair`, 경로와 추상 이름, `listen`/`accept`, `SCM_RIGHTS`로 파일 넘기기, `SO_PEERCRED`, `SOCK_DGRAM`/`SOCK_SEQPACKET`, 1 MiB 보내기 |
| `cshm [anon\|file\|sem\|private\|all]` | (27단계) 공유 메모리 검사: `MAP_SHARED` 익명 메모리를 `fork`한 자식과 나누기, 파일을 두 번 `MAP_SHARED`로 열어 `read`/`write`와 맞는지, 공유 메모리 위 프로세스 공유 세마포어 8000번, `MAP_PRIVATE`는 따로 노는지 |
| `ceventfd` | (28단계) eventfd 검사: 숫자 세기와 세마포어 모드, `EFD_NONBLOCK`, 넘침 한계(`EAGAIN`), `poll`, 다른 스레드가 쓰면 막혀 있던 `read`가 깨는지 등 13가지 |
| `sntp` | (29단계) SNTP 손님: `sntp [-s] [-n 횟수] 서버[:포트]`. NTP 서버에 여러 번 물어 지연이 가장 작은 답으로 시계 차이를 보여 주고, `-s`면 `clock_adjtime(ADJ_SETOFFSET)`로 맞춰요 |
| `undo` | (50단계) 명령 하나가 바꾼 파일 되돌리기. `undo`(방금 명령), `undo list`, `undo -p 번호`(보기만), `undo redo`, `undo run -- 명령`(한 묶음으로 기록), `undo demo`. 일은 커널이 하고 이 프로그램은 `/proc/self/undo`에 부탁을 써요. 작게 하려고 `printf` 없이 만들었어요(약 42 KB) |

## 라이선스

Lua는 MIT 라이선스예요(`lua/doc/readme.html` 끝). busybox는 GPL 버전 2예요(`busybox/README.md`). pigz와 zlib은 zlib 라이선스예요(`pigz/README.md`). bash와 nano는 GPL 버전 3, mandoc과 sudo는 ISC 라이선스예요(`ports/README.md`). (27단계) git은 GPL 버전 2, Python은 PSF 라이선스예요(`ports/README.md`). musl도 MIT 라이선스이고, `prebuilt/`의 파일에는 musl이 정적으로 들어 있어요. (26단계) `/lib/ld-musl-x86_64.so.1`은 빌드하는 컴퓨터의 musl `libc.so`(동적 로더이자 C 라이브러리)를 그대로 넣은 거예요. 없으면 `prebuilt/ld-musl-x86_64.so.1`(musl 1.2.4)을 써요. 다른 곳에 있으면 `MYOS_MUSL_LDSO=경로`로 알려 주세요. 동적 링크 프로그램은 같은 musl 버전의 로더와 함께 써야 해요.
