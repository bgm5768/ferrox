# c/: 리눅스용 C 프로그램 (11단계)

이 폴더의 C 프로그램은 **이 OS를 전혀 모르는 평범한 리눅스 프로그램**이에요. `cargo build`를 하면
`build.rs`가 musl C 라이브러리로 정적 링크(`-static`)해서 빌드하고, 결과를 램디스크의 `/bin`에 넣어요.

| 폴더 | 무엇 |
|---|---|
| `programs/*.c` | 파일 하나가 프로그램 하나예요. `programs/이름.c` → `/bin/이름` |
| `lua/` | Lua 5.4.6 소스 그대로(lua.org 배포판과 같은 파일, 바꾼 곳 없음). `/bin/lua`가 돼요 |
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
| `cdynamic` | 일부러 **동적 링크**로 빌드해요. 커널이 "-static으로 다시 빌드하세요"라고 거절해요 |
| `lua` | 진짜 프로그램: Lua 5.4 인터프리터. `lua /home/hello.lua`, 그냥 `lua`는 대화형 |

## 라이선스

Lua는 MIT 라이선스예요(`lua/doc/readme.html` 끝). musl도 MIT 라이선스이고, `prebuilt/`의 파일에는 musl이 정적으로 들어 있어요.
