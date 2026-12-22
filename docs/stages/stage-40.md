[← 단계 목록](README.md) · [39단계 →](stage-39.md)

# 40단계: 메모리 (힙은 필요할 때 늘리기, 램디스크는 제자리에서)

[Tiny Core보다 작고 빠르게](../ROADMAP.md) 계획의 둘째 단계예요. 39단계까지는 커널이 켤 때 힙 192 MiB를 한꺼번에 매핑하고, 부트로더가 올린 램디스크(initrd)를 그 힙으로 한 번 더 복사했어요. 그래서 핵심판도 켜자마자 193.7 MiB를 썼고, 256 MB보다 작은 VM에서는 켜지지 않았어요. 이제 힙은 4 MiB로 시작해서 필요할 때 늘고, 램디스크 파일은 initrd를 그 자리에서 읽어요.

```
$ MYOS_PROFILE=core MYOS_MEM=48M cargo run -- microvm
...
[boot] kernel entry -> first program: 236.712 ms, memory in use 5440 KiB of 41176 KiB, path pvh
root@ferrox:~# free -k
              total        used        free      shared  buff/cache   available
Mem:          41176       14184       26992           0           0       30301
```

## 40단계에서 한 것

### 힙은 필요할 때 늘려요 (`kernel/src/allocator.rs`)

- 켤 때는 힙 4 MiB(`HEAP_INITIAL`)만 매핑해요. 빈 조각이 모자라면 힙 끝에 2 MiB씩(더 큰 요청은 그만큼) 페이지를 더 매핑해서 늘려요. 가상 주소 자리는 4 GiB까지 비워 뒀어요.
- 힙 락을 쥔 채 프레임을 받아 늘려야 해서, 락 순서에서 프레임 락을 힙 락보다 안쪽(64 → 95)으로 옮겼어요. 프레임 락 안에서는 아무 락도, 힙도 잡지 않아요.
- 처음 매핑하는 주소라 다른 CPU의 TLB를 비울 필요가 없어요. 프로세스 주소 공간은 힙의 L4 칸을 같이 써서 늘어난 힙이 바로 보여요.
- **커널 몫 4 MiB**(`memory::RESERVE_FRAMES`): 사용자 페이지, 페이지 테이블, 커널 스택 같은 보통 할당은 빈 프레임이 4 MiB 남으면 실패해요(사용자 페이지면 33단계의 OOM이 프로세스를 끝내요). 그 몫은 커널 힙의 작은 할당만 써요. 힙을 켤 때 다 잡던 때와 달리, 이 몫이 없으면 메모리를 다 쓴 순간 커널이 멈춰요.
- 프레임이 모자라면 힙을 늘리기 시작하지 않아요. 반쯤 늘다 실패하면 그 프레임이 힙에 묶여 돌아오지 않거든요.

### 큰 조각은 따로, 돌려받으면 메모리도 돌려줘요

- 힙은 늘기만 하고 줄지 않아요. 그래서 `/tmp`에 큰 파일을 썼다 지우면 그 메모리가 힙에 묶여, 48 MB VM에서는 다음 명령이 `Out of memory`로 못 떴어요.
- 64 KiB 이상 조각은 힙 목록 대신 따로 된 영역(L4 칸 161번)에 페이지를 바로 매핑해 줘요. 돌려받으면 페이지를 풀고 프레임을 프레임 할당기에 돌려줘요. 리눅스의 vmalloc과 같은 생각이에요.
- 푼 가상 주소는 "더러운" 목록에 모았다가 128개가 차면 모든 CPU의 TLB를 한 번 비우고 다시 써요(커널 스택 `kstack.rs`와 같은 방식). 돌려받을 때마다 다른 CPU를 부르지 않아요.

### 램디스크는 제자리에서 (`kernel/src/fs.rs`)

- 파일 내용이 `FileData::Static`(initrd 안을 가리킴)이나 `FileData::Owned`(힙)예요. 켤 때 initrd의 파일은 모두 Static이라 복사하지 않아요. initrd는 부트로더(또는 PVH 메모리 지도의 구멍)가 지켜서 다른 데 쓰이지 않아요.
- 처음 고칠 때(쓰기, 늘리기) 그 파일만 힙으로 옮겨요. 줄이기만 하면(`O_TRUNC` 포함) 옮기지 않아요.
- `/proc/meminfo`의 `Cached`는 힙에 있는 파일 내용만 세요. initrd는 RAM(`MemTotal`) 밖이라, 세면 `free`의 used가 음수가 됐어요.

### 램디스크 크기 한도는 RAM의 절반

- 19단계부터 고친 파일 전체를 96 MiB로 막았는데, 이제 힙이 RAM을 따라 늘어서 한도도 RAM을 따라가요. 고쳐 쓴 내용은 RAM의 절반까지예요(리눅스 tmpfs의 기본값과 같아요). initrd를 그대로 가리키는 파일은 안 세요.
- 커널 몫과 2 MiB 여유를 남기지 못하면 쓰기가 `ENOSPC`예요. 파일 내용은 두 배씩 늘려 자리를 잡는데, 두 배를 잡을 메모리가 없으면 꼭 필요한 만큼만 잡아요.
- 디스크 블록 캐시 한도(32단계)는 힙의 빈 곳 대신 힙을 늘려 얻을 수 있는 메모리(`allocator::available`)의 1/4로 재요.

### 그 밖에

- 실행기(`src/main.rs`): BIOS·UEFI에서도 `MYOS_MEM`으로 메모리를 바꿀 수 있어요(기본 512M).
- `tools/boot_time.py`의 메모리 예산을 256 MiB에서 32 MiB로 줄였어요.
- uname은 `40.0-ferrox`예요.

## 40단계에서 바뀐 것 한눈에

| 무엇 | 어디 | 써 보기 |
|---|---|---|
| 필요할 때 느는 힙, 커널 몫 | `kernel/src/allocator.rs`, `kernel/src/memory.rs`, `kernel/src/lock.rs` | `grep VmallocTotal /proc/meminfo` |
| 64 KiB 이상 조각 따로 | `kernel/src/allocator.rs`(`big_alloc`, `big_free`) | `/tmp`에 쓰고 지운 뒤 `free` |
| initrd 제자리, RAM 절반 한도 | `kernel/src/fs.rs`(`FileData`), `kernel/src/procfs.rs` | `df /`, `grep Cached /proc/meminfo` |
| 디스크 캐시 한도 | `kernel/src/diskfs.rs` | |
| 작은 메모리로 켜기 | `src/main.rs`(`MYOS_MEM`) | `MYOS_PROFILE=core MYOS_MEM=48M cargo run -- microvm` |
| 시험 | `tools/run_tests.py`(`stage40_memory`), `tools/boot_time.py`(`BUDGET`) | `python3 tools/run_tests.py core bios` |

## 잰 숫자

QEMU microvm, KVM 없음, 디버그 커널. 같은 작업 컴퓨터에서 39단계 커널과 번갈아 쟀어요(`tools/boot_time.py microvm -n 5`, 5번 중앙값, 두 차례).

| | 39단계 | 40단계 |
|---|---|---|
| 핵심판 로그인까지 | 0.426초, 0.567초 | 0.343초, 0.345초 |
| 전체판 로그인까지 | 0.779초, 0.723초 | 0.329초, 0.323초 |
| 커널 시간(핵심판 / 전체판) | 373·462 ms / 686·662 ms | 251·266 ms / 250·248 ms |
| 첫 프로그램을 띄울 때 쓰는 메모리 | 193.7 MiB | 5.4 MiB(핵심판), 5.5 MiB(전체판) |
| 켜지는 가장 작은 메모리(확인한 것) | 256 MB | 핵심판 32 MB, 전체판 96 MB |

- 전체판은 로그인까지 0.4초 남짓 빨라졌어요. 48 MB짜리 initrd를 힙으로 복사하지 않고, 힙 192 MiB를 매핑하지 않아서예요. 이제 전체판과 핵심판이 거의 같은 시간에 켜져요.
- 핵심판은 0.08~0.22초 빨라졌어요(39단계 쪽 숫자가 많이 흔들렸어요). 계획의 "0.25초 이상 단축"은 전체판만 채웠어요.
- 크기(`tools/size_report.py --release`)는 거의 그대로예요: release 커널 strip xz 1.06 MB, 핵심판 받는 크기 2.12 MB, 전체판 18.38 MB.

작은 메모리(`MYOS_MEM`)로 켠 microvm에서 `free -k`(KiB):

| | 전체(total) | 켠 뒤 쓰는 것(used) | `/tmp`에 쓸 수 있던 것 |
|---|---|---|---|
| 핵심판 48 MB | 41,176 | 14,184 | 약 9.5 MB(그 뒤 ENOSPC) |
| 전체판 128 MB | 78,732 | 17,180 | 32 MiB(그 뒤 ENOSPC) |

QEMU의 PVH 메모리 지도에서 initrd 자리와 커널 자리가 빠져서 total이 `-m`보다 작아요. `/tmp` 파일은 두 배씩 자리를 잡아서 RAM 절반보다 먼저 멈춰요.

## 시험

시험 8개를 더해서 439개가 됐어요. 새 시험은 `stage40_memory`예요. 전체 시험에서 핵심판(48 MB)과 전체판(128 MB)을 하나씩 켜고, 핵심판 시험(`run_tests.py core`)에서 핵심판만 한 번 더 켜요. 이미지마다 4개예요.

- 그 메모리에서 로그인 화면까지 켜지고, 첫 프로그램을 띄울 때 쓰는 메모리가 16 MiB 이하.
- initrd의 파일을 그 자리에서 읽고(`Cached`가 1 MiB 미만), 고칠 수도 있어요(`/etc/motd`에 한 줄 더하기).
- `/tmp`에 400 MiB를 쓰면 RAM 절반보다 먼저 `No space left on device`로 멈추고, 지우면 `MemFree`가 2 MiB 안으로 돌아와요.
- 그 뒤에도 50 MiB를 gzip으로 흘리는 파이프와 10만 줄 정렬이 돌아요.

`tools/boot_time.py`의 메모리 예산은 32 MiB예요(22단계 시험이 봐요).

| 실행 | 결과 |
|---|---|
| 전체판 PVH, 4 CPU | 361/361(화면 확인 9개는 PVH에서 건너뜀) |
| 전체판 BIOS, 4 CPU | 369/370(29단계 `adjtimex -o` 시험: 알려진 흔들림) |
| 전체판 UEFI, 4 CPU | 369/370(`csched` CPU 나눠 쓰기 2.28배: 알려진 흔들림) |
| 핵심판 BIOS, UEFI, PVH | 40/40 셋 다 |

락 순서 검사기(lockstat)는 위반 0이에요. 프레임 락을 힙 락 안쪽으로 옮긴 것이 맞다는 뜻이에요.

## 아직 안 되는 것

- 힙의 작은 조각(64 KiB 미만) 쪽은 여전히 늘기만 해요. 작은 조각이 많이 쌓였다 풀리면 그 메모리는 힙에 남아요(다음 작은 할당과 램디스크 파일이 다시 써요).
- 큰 조각은 페이지마다 따로 매핑해서, 64 KiB 바로 위 크기에서는 힙보다 느려요. 큰 페이지(2 MiB)는 아직 안 써요.
- initrd의 파일을 고치면 그 파일 전체를 힙으로 옮겨요(조각 단위 복사가 아니에요). 지운 initrd 파일의 자리는 돌아오지 않아요(initrd는 통째로 남아요).
- 스왑, 메모리 cgroup, 페이지 캐시 회수가 없어요. RAM을 다 쓰면 33단계의 OOM이 프로세스를 끝내요.
- KVM이 없어서 Firecracker에서 작은 메모리로 켜 보지는 못했어요. QEMU microvm(TCG)으로만 확인했어요.
