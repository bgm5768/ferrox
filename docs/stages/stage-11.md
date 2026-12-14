[← 단계 목록](README.md) · [← 12단계](stage-12.md) · [10단계 →](stage-10.md)

# 11단계: 리눅스 프로그램 호환

> 아래부터는 11단계 README예요. 11단계 기능은 12단계에서도 모두 돼요.

10단계까지 이 OS에서 도는 프로그램은 모두 이 OS만을 위해 Rust로 쓴 것이었어요. 11단계에서는 **리눅스용 프로그램을 옮겨올 수 있게** 했어요. 커널이 리눅스 x86_64와 똑같은 방식으로 시스템 호출을 받으니, 리눅스용 C 프로그램을 **musl C 라이브러리로 정적 링크(`-static`)** 해서 빌드하면 소스를 한 줄도 고치지 않고 그대로 돌아요. 증거로 진짜 프로그램인 **Lua 5.4 인터프리터**를 원래 소스 그대로 빌드해 넣었어요.

```
my_os:/$ lua /home/hello.lua
Hello from Lua 5.4 on my_os!
fibonacci: 1 1 2 3 5 8 13 21 34 55 89 144 233 377 610
wrote and read 3 lines
sum from seq 1 4 = 10

my_os:/$ seq 1 3 | lua -e "for l in io.lines() do print(l * 2) end"
2
4
6

my_os:/$ cproc
fork: child exited with 42
pipe: parent read "hello through a pipe"
system says hi
popen: sum of seq 1 5 = 15, exit 0

my_os:/$ cdynamic
/bin/cdynamic: dynamically linked (needs a shared-library loader /lib/ld-*.so, which my_os does not have). rebuild it with -static
```

- **리눅스 시스템 호출 약 120개** (`kernel/src/linux.rs`, 새 파일): 파일(`open`, `read`, `stat`, `getdents64`, `rename` ...), 메모리(`brk`, `mmap`, `munmap`, `mprotect`), 프로세스(`fork`, `clone`, `execve`, `wait4`, `kill`), 파이프와 `dup`, 시간(`clock_gettime`, `nanosleep`), `uname`, `getrandom`, `arch_prctl`(스레드 저장소) 같은 것들이에요. 번호와 인자, 오류 번호(`errno`)가 모두 리눅스와 같아요.
- **두 가지 시스템 호출 문**: 이 OS의 Rust 프로그램은 예전처럼 `int 0x80`(우리 번호), 리눅스 프로그램은 `syscall` 명령(리눅스 번호)으로 들어와요. 두 길이 같은 커널 함수(fork, exec, 파일, 파이프)를 함께 써요. 그래서 셸(Rust)과 C 프로그램이 파이프로 이어져요.
- **리눅스식 프로그램 시작**: ELF를 읽고, 스택에 `argc`, `argv`, `envp`, 보조 정보(`auxv`: 프로그램 헤더 위치, 페이지 크기, 난수 16바이트 등)를 리눅스와 똑같이 쌓아요. 환경 변수는 `/etc/environment`에서 와요. `#!`로 시작하는 스크립트도 돌려요.
- **필요할 때 채우는 메모리**: 스택(8 MiB), `brk` 힙, `mmap`은 처음엔 자리만 잡고, 실제로 건드린 페이지만 페이지 폴트 때 0으로 채워 붙여요(`kernel/src/vm.rs`, 새 파일).
- **이 일을 하려고 바꾼 것들**
  - 리눅스 프로그램은 주소 0x400000에 올라가야 해서, **커널을 가상 주소 맨 위(0xffffffff80000000)로 옮기고** 사용자 공간을 0x10000부터 1 TiB까지로 넓혔어요.
  - C 프로그램은 부동소수점(SSE)을 써요. 그래서 SSE를 켜고, 프로세스를 바꿀 때마다 그 레지스터들도 저장하고 되돌려요. 스레드 저장소용 FS 레지스터도요.
  - CMOS **실시간 시계(RTC)** 를 읽어요(`kernel/src/clock.rs`). 이제 `date`처럼 진짜 날짜를 알아요.
  - 셸이 `sh -c 명령`을 알아들어요. C의 `system()`과 `popen()`이 `/bin/sh -c`를 부르거든요. `/bin/sh`는 셸과 같은 프로그램이에요.
  - 커널 힙 4 → 32 MiB, 램디스크 2 → 16 MiB(파일 하나 256 KiB → 4 MiB), 커널 스택 16 → 32 KiB.

8단계까지의 기능, 9단계 패키지 관리자, 10단계 서명은 그대로예요. 예전 69개에 새 시험 19개를 더한 자동 테스트 **88개가 BIOS와 UEFI에서 모두 통과**했어요.

![11단계: musl로 빌드한 C 프로그램과 Lua 5.4. 동적 링크 프로그램은 알기 쉽게 거절하고, NULL 포인터에 쓴 프로그램만 끝나요](../../screenshots/12-stage11-linux-c-programs.png)

## 11단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 리눅스 시스템 호출 입구(`syscall` 명령)와 약 120개 구현 | `kernel/src/linux.rs` (새 파일), `kernel/src/gdt.rs`(MSR 설정) | `cinfo` |
| 리눅스식 ELF 읽기와 시작 스택, `PT_INTERP` 거절, `#!` 스크립트 | `kernel/src/process.rs` | `chello a "b c"`, `cdynamic` |
| 필요할 때 채우는 메모리 영역(스택, brk, mmap) | `kernel/src/vm.rs` (새 파일), `kernel/src/interrupts.rs` | `cmem` |
| 커널을 위쪽 절반으로, 사용자 공간 넓히기 | `kernel/.cargo/config.toml`, `kernel/src/memory.rs` | 부팅 메시지 `user space = L4 slots 0 and 1` |
| SSE 켜기, 프로세스마다 FPU·FS 레지스터 저장 | `kernel/src/task.rs`, `kernel/src/scheduler.rs` | `lua -e "print(math.pi)"` |
| 시계, 난수 | `kernel/src/clock.rs`, `kernel/src/random.rs` (새 파일) | `cinfo`, `lua -e "print(os.date())"` |
| 시그널 일부(`SIG_IGN`, 기본 동작으로 끝내기, `SIGPIPE`→`EPIPE`) | `kernel/src/scheduler.rs`, `kernel/src/syscall.rs` | Ctrl+C로 `lua -e "while true do end"` 멈추기 |
| 힙·램디스크·커널 스택 크기 | `kernel/src/allocator.rs`, `kernel/src/fs.rs`, `kernel/src/kstack.rs` | `mem`, `df` |
| `sh -c`, `/bin/sh` | `user/src/bin/shell.rs`, `build.rs` | `sh -c echo hi` |
| C 프로그램을 musl로 빌드해서 `/bin`에 넣기 | `build.rs`, `c/` (새 폴더) | `ls /bin` |
| `/tmp`, `/etc/environment`, Lua 예제 | `rootfs/` | `cat /etc/environment` |
| 시험 19개 추가 | `tools/run_tests.py` | `python3 tools/run_tests.py` |

## 시스템 호출은 이렇게 들어와요

```
리눅스 프로그램 (musl)            이 OS의 Rust 프로그램 (ulib)
  rax = 리눅스 번호                 rax = 우리 번호 (0..43)
  syscall 명령                      int 0x80
        │                                  │
        ▼                                  ▼
  linux_syscall_entry (linux.rs)    syscall 인터럽트 (syscall.rs)
  커널 스택으로 바꾸고 레지스터를      레지스터를 같은 모양(Registers)으로 저장
  int 0x80과 똑같은 모양으로 저장
        │                                  │
        └──────────► 같은 커널 함수 ◄─────────┘
            (fork, exec, 파일, 파이프, 프로세스 그룹 ...)
```

`syscall` 명령은 CPU가 MSR 레지스터(STAR, LSTAR, FMASK)에 적어 둔 곳으로 바로 뛰어요. 이때 스택을 바꿔 주지 않아서, 입구에서 먼저 커널 스택으로 바꿔요. 돌아갈 때는 `sysret` 대신 `iretq`를 써요. 저장한 모양이 `int 0x80`과 똑같으니 fork와 exec 코드를 고치지 않고 함께 쓸 수 있어요(fork한 자식은 어느 길로 들어왔든 `iretq`로 처음 돌아가요).

리눅스 시스템 호출 가운데 아직 없는 번호가 오면 `ENOSYS`를 돌려주고, 시리얼 로그에 한 번 적어요(`[linux] #8 lua: 아직 없는 리눅스 시스템 호출 N번 -> ENOSYS`). 새 프로그램을 옮겨왔는데 안 되면 이 줄부터 보세요.

## 내 C 프로그램 넣기

```
sudo apt install musl-tools                  # 처음 한 번 (musl-gcc)
# c/programs/myprog.c 를 만들고
musl-gcc -static -O2 -o /tmp/myprog c/programs/myprog.c && /tmp/myprog    # 리눅스에서 먼저 확인 (선택)
cargo build && cargo run                     # OS에서: myprog
```

`c/programs/이름.c`는 저절로 `/bin/이름`이 돼요. 자세한 것은 `c/README.md`에 있어요. musl-gcc가 없으면 `c/prebuilt/`에 미리 빌드한 것을 써요.

**왜 musl이고, 왜 `-static`인가요?** 보통 리눅스 프로그램은 실행할 때 `ld.so`가 `libc.so` 같은 공유 라이브러리를 찾아 붙여요(동적 링크). 이 OS에는 그 로더도, `.so` 파일도 없어요. 정적 링크하면 C 라이브러리가 프로그램 파일 안에 들어가서, 커널은 그 파일 하나만 메모리에 올리면 돼요. glibc는 정적 링크를 해도 동적 로딩 흉내를 많이 내서 맞추기 어렵고, musl은 작고 단순해서 첫 번째로 붙이기 좋아요.

## 자동 테스트 (88개)

```
python3 tools/run_tests.py            # BIOS
python3 tools/run_tests.py uefi       # UEFI
```

11단계에서 더한 시험 19개: `printf`와 따옴표로 묶은 인자, `uname`과 `/etc/environment`, 시계와 `nanosleep`, `errno`와 `ENOSYS`, `malloc`(brk·mmap)·`realloc`·`qsort`·깊은 스택, 파일 다루기(`/tmp`와 `/disk` 각각), `fork`·`pipe`, `dup2`·`execve`, `system()`·`popen()`, 파이프가 든 `system()`, `sh -c`, 동적 링크 프로그램 거절, NULL 포인터로 죽는 프로그램과 살아 있는 셸, Lua 스크립트, 파이프로 Lua에 입력 넣기, Ctrl+C로 리눅스 프로그램 멈추기, 그리고 **같은 실행 파일을 리눅스(테스트를 돌리는 컴퓨터)와 이 OS에서 각각 돌려 출력이 똑같은지** 비교(`cmem`, `cfile`).

## 지금의 한계 (11단계)

- **동적 링크가 없어요.** `-static`으로 다시 빌드해야 해요. 그래서 이미 빌드된 리눅스 배포판의 프로그램(`/usr/bin/...`)은 그대로 못 돌려요. 소스에서 다시 빌드해야 해요.
- **스레드가 없어요.** `clone`으로 스레드를 만들려 하면 `ENOSYS`예요(`pthread_create`가 실패해요). 프로세스(`fork`)는 돼요.
- **시그널 처리 함수를 불러 주지 않아요.** `sigaction`은 저장만 하고, "무시(`SIG_IGN`)"와 "기본 동작(끝내기)"만 해요. `SIGCHLD`처럼 기본이 무시인 것은 무시해요.
- **터미널이 늘 줄 단위예요.** 줄 편집은 커널이 해요. raw 모드(`TCSETS`)는 받기만 하고 바꾸지 않아서 vim, less 같은 화면 프로그램은 안 돼요. `poll`도 기다리지 않고 지금 상태만 알려 줘요.
- **사용자와 권한이 없어요.** 모두 uid 0이고, `chmod`, `chown`은 성공한 척만 해요. 심볼릭 링크, 하드 링크도 없어요.
- **공유 메모리가 없어요.** 파일 `mmap`은 내용을 복사해 와요(`MAP_PRIVATE`). 파일에 다시 쓰는 `MAP_SHARED`는 `ENODEV`예요.
- **리눅스 프로그램용 소켓이 없어요.** 네트워크는 여전히 이 OS의 Rust 프로그램(`ping`, `http`)만 써요.
- **크기 한도**: 파일 이름 30글자, 램디스크 파일 4 MiB, `/disk` 파일 268 KiB(Lua는 `/disk`에 못 들어가요), 시계 해상도 10 ms, 시간대는 UTC뿐이에요.
- 10단계까지의 한계(권한 없음, 설치 저널 없음, 진짜 하드웨어 시험 안 함)는 그대로예요.

## 다음에 해 볼 만한 것

- **시그널 처리 함수:** 사용자 스택에 신호 틀을 쌓고 `rt_sigreturn`으로 돌아오기. 그러면 Ctrl+C를 잡는 프로그램도 돌아요.
- **터미널 raw 모드와 `poll` 기다리기:** 화면 편집기 같은 프로그램을 옮겨오는 길이에요.
- **소켓:** 리눅스의 `socket`/`connect`를 6단계 TCP/IP 스택에 이어 주기. 그러면 C로 쓴 네트워크 프로그램도 돌아요.
- **스레드:** 주소 공간을 함께 쓰는 `clone`과 `futex` 기다리기.
- **그래픽, 셸 다듬기, 색인 만료(이제 시계가 있어요), 설치 저널.**

## 파일 설명 (11단계에서 바뀐 것)

| 파일 | 하는 일 |
|---|---|
| `kernel/src/linux.rs` | **리눅스 시스템 호출** (새 파일): `syscall` 입구(어셈블리), 번호표, 약 120개 구현 |
| `kernel/src/vm.rs` | **메모리 영역** (새 파일): 스택·brk·mmap 영역 목록, 페이지 폴트 때 채우기, `mprotect`, `munmap` |
| `kernel/src/clock.rs` | CMOS 실시간 시계 읽기, 부팅 뒤 흐른 시간 (새 파일) |
| `kernel/src/random.rs` | `getrandom`과 `AT_RANDOM`용 난수 (새 파일) |
| `kernel/src/process.rs` | 리눅스식 ELF 읽기(ET_EXEC, ET_DYN), 시작 스택, 환경 변수, `#!`, 동적 링크 거절 |
| `kernel/src/memory.rs` | 사용자 공간 두 칸(L4 0번, 1번), `unmap_user`, `protect_user`, `page_flags` |
| `kernel/src/task.rs` | 프로세스마다 FPU 상태, FS 레지스터, 메모리 영역, 시그널 동작, close-on-exec |
| `kernel/src/scheduler.rs` | 바꿀 때 FPU·FS 저장/복원, 시그널 1~31의 기본 동작 |
| `kernel/src/syscall.rs` | 두 길이 함께 쓰는 함수 공개, 오류 번호 추가, `fork_with`(clone용), 넘치는 메모리 채우기 |
| `kernel/src/gdt.rs`, `kernel/src/kstack.rs` | `syscall`용 MSR과 커널 스택, 커널 스택 32 KiB |
| `kernel/src/allocator.rs`, `kernel/src/fs.rs` | 힙 32 MiB, 램디스크 16 MiB |
| `kernel/.cargo/config.toml` | 커널을 0xffffffff80000000에 링크 |
| `user/src/lib.rs` | 프로그램 입구(`_start`)에서 스택을 16바이트로 맞추기 |
| `user/src/bin/shell.rs` | `sh -c`, 도움말 |
| `build.rs` | `/bin/sh`, `c/programs/*.c`와 Lua를 musl로 빌드 |
| `c/` | C 프로그램 7개, Lua 5.4.6 소스, 미리 빌드한 파일, 설명(`c/README.md`) |
| `rootfs/` | `/tmp`, `/etc/environment`, `/home/hello.lua`, 안내 |
| `tools/run_tests.py` | 11단계 시험 19개, 같은 파일을 리눅스와 비교 |

Lua 5.4.6 소스는 lua.org 배포판과 같은 파일이에요(SHA-256 `7d5ea1b9cb6aa0b59ca3dde1c6adcb57ef83a1ba8e5432c0ecd06bf439b3ad88`, Ubuntu 소스 저장소에서 받아 lua.org가 밝힌 값과 맞춰 봤어요).

---

[← 단계 목록](README.md) · [← 12단계](stage-12.md) · [10단계 →](stage-10.md)
