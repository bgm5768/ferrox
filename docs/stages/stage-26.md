[← 단계 목록](README.md) · [25단계 →](stage-25.md)

# 26단계: 동적 링크 (musl 로더와 공유 라이브러리)

25단계까지 Ferrox에서 도는 리눅스 프로그램은 모두 **정적 링크**(`-static`)였어요. C 라이브러리까지 프로그램 파일 하나에 다 들어 있는 모양이에요. 하지만 배포판 프로그램(Python, git 등)은 거의 다 **동적 링크**예요. 프로그램 파일에는 자기 코드만 있고, C 라이브러리와 다른 라이브러리는 `/lib`의 `.so` 파일에서 실행할 때 불러와요. 26단계는 그런 프로그램을 돌리는 단계예요. [로드맵](../ROADMAP.md)의 B5예요.

```
$ cdynamic
if you can read this, dynamic linking works
loader at 0x7f00f41000, main at 0x5555601060, printf at 0x7f00fa1610
secure=0 uid=0 euid=0

$ cdynlib Ferrox
hello, Ferrox, from libgreet.so (ready=42, call 1)
hello, again, from libgreet.so (ready=42, call 2)
greet_calls seen from the program: 2

$ ldd /bin/cdynlib
	/lib/ld-musl-x86_64.so.1 (0x5555600000)
	libgreet.so => /lib/libgreet.so (0xa881b88000)
	libc.so => /lib/ld-musl-x86_64.so.1 (0x5555600000)

$ cdlopen
dlopen(libnothere.so): Error loading shared library libnothere.so: No such file or directory
hello, dlopen, from libgreet.so (ready=42, call 1)
dlsym(greet_calls) = 1
dlclose: 0
```

## 동적 링크 프로그램이 켜지는 순서

1. 셸이 `execve("/bin/cdynlib")`를 불러요.
2. 커널이 프로그램 파일을 읽다가 **PT_INTERP** 항목을 만나요. 거기에 "이 프로그램은 `/lib/ld-musl-x86_64.so.1`이 불러 줘야 해요"라고 적혀 있어요.
3. 커널은 프로그램을 PIE_BASE(0x55_5560_0000)에, **로더**를 INTERP_BASE(0x7f_0000_0000) + 0~32 MiB 무작위 위치에 같이 올려요.
4. 스택의 보조 벡터에 `AT_BASE` = 로더를 올린 곳, `AT_ENTRY` = 프로그램의 진입점, `AT_PHDR` = 프로그램의 헤더 표를 적고, **로더의 진입점**에서 시작해요.
5. 로더(musl의 `libc.so`)는 자기 주소부터 고치고, 프로그램의 `DT_NEEDED`(필요한 라이브러리 목록)를 보고 `/lib`에서 `libgreet.so`를 찾아요. `open`, `read`, `mmap`, `mprotect`로 올리고, 주소를 고치고(재배치), 초기화 함수를 부른 다음 `AT_ENTRY`로 뛰어요.

커널이 하는 일은 3~4번뿐이에요. 5번은 고치지 않은 musl 로더가 리눅스와 같은 시스템 호출로 해요. musl은 로더와 C 라이브러리가 한 파일(`libc.so`)이라, C 라이브러리만 쓰는 프로그램은 파일을 더 열지 않아요.

## 26단계에서 한 것

- **커널 ELF 로더** (`kernel/src/process.rs`): PT_INTERP를 만나면 거절하던 것(11단계부터)을 바꿔서, 로더 경로를 읽고 로더를 함께 올려요(`load_interp`). 로더는 위치 독립(ET_DYN)이어야 하고, 로더가 또 로더를 부르면 거절해요. 로더 파일이 없으면 화면에 `dynamically linked, but its loader ... is missing`을 찍고, 리눅스처럼 "없음"(ENOENT)을 돌려줘요.
- **보조 벡터**: `AT_BASE`에 로더 주소를 넣어요(전에는 늘 0). 로더를 바로 실행하면(`/lib/ld-musl-x86_64.so.1 프로그램`) `AT_BASE`가 0이라 로더가 스스로 프로그램을 올려요.
- **ASLR**: 로더 위치도 켤 때마다 0~32 MiB 안에서 바뀌어요(14단계의 brk·스택·mmap과 같은 방식).
- **AT_SECURE**: setuid/setgid로 권한이 바뀐 프로그램이면 1을 줘요(전에는 늘 0). 그러면 musl 로더가 `LD_LIBRARY_PATH`, `LD_PRELOAD`를 무시해요. 사용자가 root 프로그램에 자기 라이브러리를 끼워 넣지 못하게 하는 리눅스의 약속이에요. `AT_UID`, `AT_EUID`, `AT_GID`, `AT_EGID`도 이제 진짜 값이에요(전에는 늘 0).
- **램디스크** (`build.rs`):
  - `/lib/ld-musl-x86_64.so.1`: 빌드하는 컴퓨터의 musl `libc.so`를 그대로 넣어요(없으면 `c/prebuilt/`의 musl 1.2.4).
  - `/lib/libgreet.so`: `c/lib/greet.c`를 `-shared -fPIC`로 만든 시험용 공유 라이브러리예요.
  - `/usr/bin/ldd`: 로더를 가리키는 심볼릭 링크. musl 로더는 `ldd`라는 이름으로 불리면 필요한 라이브러리를 보여 줘요.
- **시험용 C 프로그램**: `cdynamic`(C 라이브러리만), `cdynlib`(`libgreet.so`를 링크), `cdlopen`(`dlopen`·`dlsym`·`dlclose`). 셋 다 동적 링크로 빌드해요(`build.rs`의 `DYNAMIC_PROGRAMS`).
- 시스템 호출은 하나도 더하지 않았어요. 11단계의 파일 `mmap`(MAP_PRIVATE, 복사)과 `mprotect`로 충분했어요.
- `uname -r`은 `26.0-ferrox`, 상태 줄은 `Ferrox stage 26`이에요.

## 26단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| PT_INTERP 로더 올리기, AT_BASE, AT_SECURE | `kernel/src/process.rs` | `cdynamic` |
| 로더·공유 라이브러리·ldd를 램디스크에 | `build.rs`, `c/lib/greet.c`, `c/prebuilt/` | `ls -l /lib`, `ldd /bin/cdynlib` |
| 시험 프로그램 | `c/programs/cdynamic.c`, `cdynlib.c`, `cdlopen.c` | `cdynlib`, `cdlopen` |
| 시험 | `tools/run_tests.py` (`stage26_tests`) | `python3 tools/run_tests.py` |

## 26단계 돌려 보기

```
cargo run              # 그다음 OS 안에서
cdynlib
ldd /bin/cdynlib
/lib/ld-musl-x86_64.so.1 /bin/cdynlib direct
```

내 컴퓨터(리눅스, musl-tools)에서 만든 동적 링크 프로그램도 그대로 돌아요.

```
musl-gcc -O2 -o myprog myprog.c      # -static 없이
```

## 잰 숫자

이 컴퓨터에는 KVM이 없어서 QEMU TCG(소프트웨어 CPU)로 잰 숫자예요. `microvm -smp 2`, OS 안에서 `time sh -c 'for i in $(seq 100); do 프로그램 >/dev/null; done'`을 세 번 돌린 평균이에요.

| 프로그램 | 100번 실행 | 한 번에 |
|---|---|---|
| `chello` (정적 링크) | 0.83초 | 약 8.3 ms |
| `cdynamic` (동적, C 라이브러리만) | 1.89초 | 약 18.9 ms |
| `cdynlib` (동적, `libgreet.so`도) | 2.41초 | 약 24.1 ms |

- 동적 링크 프로그램은 켤 때마다 로더 파일(731,616바이트)을 읽어 페이지에 복사해서, 정적 프로그램보다 한 번에 약 10 ms 더 걸렸어요. 라이브러리가 하나 늘면 약 5 ms 더 걸렸어요.
- 램디스크에 더한 것: `/lib/ld-musl-x86_64.so.1` 731,616바이트, `/lib/libgreet.so` 13,992바이트.

## 자동 테스트 (277개)

모두 277개예요(26단계에서 7개 더하고, `cdynamic`을 거절하던 시험 1개를 "돌아요"로 바꿨어요). ssh 클라이언트가 없어서 ssh·TLS 시험 40개는 건너뛰어요(통과로 셈).

| 방식 | 결과 |
|---|---|
| pvh | 237/237 (한 번은 236/237: 셸 시험 출력에 커널 로그 한 줄이 섞였어요. 다시 돌리니 237/237) |
| bios | 236/236 |
| uefi | 236/236 |

bios와 uefi는 아래 7번(AT_SECURE) 시험을 더하기 전에 돌린 결과예요. 그래서 하나 적어요.

26단계 새 시험(`stage26_tests`, 모든 방식에서 돌아요):

1. 커널이 로더를 함께 올리고 `AT_BASE`를 알려 줘요. 로더는 0x7f_0000_0000 근처, 두 번 켜면 위치가 달라요(ASLR).
2. `cdynlib`: `DT_NEEDED`로 `/lib/libgreet.so`를 찾고, 초기화 함수가 돌고, 라이브러리의 변수를 프로그램도 같이 봐요.
3. `cdlopen`: `dlopen`·`dlsym`·`dlclose`, 없는 라이브러리는 `dlerror`로 알려 줘요.
4. `ldd /bin/cdynlib`가 `libgreet.so`와 `libc.so`를 보여 줘요.
5. 로더를 바로 실행해도 프로그램이 돌아요.
6. 로더가 없으면 알기 쉬운 말과 "not found"(127)로 끝나요.
7. setuid 프로그램은 `AT_SECURE=1`을 받아서, 로더가 사용자의 `LD_LIBRARY_PATH`를 무시해요(보통 프로그램은 써요).

## 지금의 한계 (26단계)

- **glibc 프로그램은 아직 안 돼요.** 대부분의 리눅스 배포판(Debian, Ubuntu 등)은 glibc로 만들어서 로더가 `/lib64/ld-linux-x86-64.so.2`예요. 그 로더와 라이브러리가 없어서 "loader ... is missing"으로 끝나요. musl 배포판(Alpine)의 프로그램은 같은 로더를 쓰지만, 이 작업 컴퓨터에서는 Alpine 저장소에 접속할 수 없어서 시험하지 못했어요.
- **공유 라이브러리를 프로세스끼리 나눠 쓰지 않아요.** 파일 `mmap`이 페이지를 복사하는 방식(11단계)이라, 동적 링크 프로그램을 켤 때마다 로더(약 714 KiB)를 다시 읽고 복사해요. 그래서 정적 프로그램보다 켜는 데 오래 걸려요(위 숫자). 페이지 캐시와 같이 고칠 일이에요.
- `LD_LIBRARY_PATH`는 시험했고, `LD_PRELOAD`는 시험하지 않았어요.
- Lua는 여전히 정적 링크라 `require`로 C 모듈(`.so`)을 부르지 못해요.

## 다음에 해 볼 만한 것

- 공유 라이브러리 페이지를 나눠 쓰기(페이지 캐시와 함께).
- B6: Python, git 같은 큰 프로그램 옮겨 오기. 모자란 시스템 호출(eventfd 등) 채우기.
- glibc 로더로 배포판 프로그램 돌리기.

---

[← 단계 목록](README.md) · [25단계 →](stage-25.md)
