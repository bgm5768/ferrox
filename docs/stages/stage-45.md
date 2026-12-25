[← 단계 목록](README.md) · [44단계 →](stage-44.md)

# 45단계: 중복 없애기 (공유 라이브러리, 페이지 나눠 쓰기)

[Tiny Core보다 작고 빠르게](../ROADMAP.md#e-더-작고-빠르게-tiny-core보다)의 중복 없애기예요. 44단계까지 Python, `openssl`, `curl`, git의 https 도우미가 저마다 OpenSSL이나 mbedTLS를 안에 넣고 있었어요. 이제 OpenSSL, libcurl, zlib을 공유 라이브러리로 한 벌만 두고 넷이 같이 써요. 커널도 그 라이브러리의 메모리를 프로세스마다 복사하지 않고 나눠 줘요. 전체판 램디스크가 50.6 MB에서 **42.7 MB**로, xz로 압축한 것은 17.96 MB에서 **17.49 MB**로 줄었어요.

로드맵의 목표(전체판 30 MB 이하, 압축 16 MB 이하)는 채우지 못했어요.

## 45단계에서 한 것

### 같이 쓰는 라이브러리 (`c/ports/build.sh`의 `shared`)

- OpenSSL 3.5.5(`libcrypto.so.3`, `libssl.so.3`), libcurl 8.23.0(`libcurl.so.4`), zlib 1.3.1(`libz.so.1`)을 `/usr/lib`에 한 벌 둬요. 새로 받은 소스는 없고, 전부터 쓰던 소스를 `.so`로 다시 묶었어요.
- 실행 파일은 `$ORIGIN/../lib`에서 라이브러리를 찾아요. 그래서 `/usr/bin`의 프로그램은 `/usr/lib`를, 핵심판에서 패키지로 깐 `/disk/bin`의 프로그램은 `/disk/lib`를 봐요.
- 라이브러리는 `-Bsymbolic`으로 묶었어요. 켤 때 로더가 찾아야 하는 이름이 `libcrypto` 하나에서만 9,619개에서 152개로 줄어요.
- `curl`과 git의 https가 mbedTLS 대신 OpenSSL을 써요. `curl -V`에 `OpenSSL/3.5.5`가 나와요. HTTPS 서버 `tlsd`는 그대로 mbedTLS예요.

### git과 https 도우미 합치기 (`c/ports/src/git-multicall.c`)

- `git-remote-http`는 git의 코드와 libcurl을 안에 담은 3.0 MB짜리 다른 프로그램이었어요. 이제 `git-remote-http`, `git-remote-https`, `git-remote-ftp`, `git-remote-ftps`는 git을 가리키는 링크이고, git이 불린 이름을 보고 도우미로 돌아요.
- https 쪽 코드만 `git-remote-curl.so`(78 KB)로 떼어 두고 필요할 때 불러요. 그래서 `git status` 같은 보통 명령은 libcurl과 OpenSSL을 올리지 않아요.

### 라이브러리 메모리 나눠 쓰기 (`kernel/src/linux.rs`, `kernel/src/shm.rs`)

- 전에는 램디스크 파일을 `mmap(MAP_PRIVATE)`로 붙이면 페이지마다 내용을 복사했어요. musl 로더가 라이브러리를 이렇게 붙이니, 공유 라이브러리를 써도 메모리에는 프로세스 수만큼 복사본이 생겨요.
- 이제 27단계에서 `MAP_SHARED`용으로 만든 페이지 표의 프레임을 `MAP_PRIVATE`에도 나눠 붙여요. 여러 프로그램이 같은 라이브러리를 붙여도 프레임은 한 벌이에요.
- 쓰기 가능한 매핑은 읽기 전용 + copy-on-write로 붙여요. 처음 쓸 때 그 페이지만 자기 복사본으로 갈라져서, 쓴 내용은 파일에도 다른 프로세스에도 보이지 않아요. fork와 같은 방식이에요.
- `/proc/meminfo`에 `Mapped` 줄이 생겼어요. 이 표에 든 프레임의 크기예요(`MAP_SHARED`로 붙인 것도 들어가요).

### 핵심판의 `libs` 패키지 (`ports/`)

- 핵심판에서 받는 패키지가 9개에서 10개가 됐어요. 새 패키지 `libs`가 위의 라이브러리 네 개를 `/disk/lib`에 깔아요.
- `python`, `git`, `curl`, `openssl` 패키지가 `libs`에 의존해요. `pkg install python`이면 `ca-certs`, `libs`, `python`이 차례로 깔려요. `git-remote-curl.so`는 `git` 패키지에 들어 있어요.
- 핵심판 이미지에는 이 프로그램들도 라이브러리도 없어요(전과 같아요).

### 겹치는 바이트 찾기 (`tools/dedup_report.py`)

- 램디스크를 열어 세 가지를 보여 줘요: 통째로 같은 파일, 여러 파일에 들어 있는 같은 조각(평균 약 4 KiB), zip 안의 패키지별 크기와 시험용 모듈.
- 조각 비교는 실제보다 적게 나와요. 같은 라이브러리도 링크하면서 주소가 바뀌면 다른 바이트가 되니까요. OpenSSL이 겹치는 것은 0.26 MB로만 보였는데, 공유 라이브러리로 나누니 5.9 MB가 줄었어요.
- `tools/size_report.py`에도 `shared libs` 묶음을 더했어요.

### 점검에서 고친 것

- **안 쓰는 페이지 돌려받기**: 붙였다 뗀 파일의 페이지가 표에 계속 남아서, 큰 파일을 붙였다 떼기만 해도 메모리를 두 배로 쓸 수 있었어요. 이제 아무도 안 붙인 페이지는 메모리가 모자랄 때(프로세스를 끝내기 전에), 그리고 표가 RAM의 1/8을 넘을 때 돌려받아요. `MAP_SHARED`로 쓴 내용은 파일에 옮겨 적은 뒤에 버려요. `/proc/meminfo`의 `MemAvailable`과 `SReclaimable`에 나와요.
- **붙이는 사이에 바뀌는 파일**: 파일 내용과 페이지 표를 한 락 안에서 같이 고쳐요. 붙이는 동안에는 열린 파일을 쥐고 있어서, 다른 스레드가 닫고 지워도 다른 파일의 내용이 붙지 않아요.
- **`mmap`이 도중에 실패할 때**: 붙인 만큼을 모두 떼고 프로세스의 페이지 수도 맞게 돌려놔요.
- **메모리가 바닥났을 때**: 끝낸 프로세스의 메모리가 다 돌아오기 전이거나 두 CPU가 함께 모자라면, 셸처럼 엉뚱한 프로세스까지 끝낼 수 있었어요. 이제 한 번에 한 CPU만 고르고, 돌아오는 중인 메모리를 기다려요. 메모리가 없을 때 프로그램을 띄우면 커널이 멈출 수 있던 것도 고쳐서, 이제 그 명령만 "Out of memory"로 실패해요.
- **패키지 판 번호**: `python`, `git`, `curl`, `openssl` 패키지의 내용이 바뀌었는데 판 번호가 같아서, 이미 깔아 둔 사람은 `pkg upgrade`로 새것을 못 받았어요. 끝에 `.1`을 붙였어요.

### 사용자처럼 써 보고 고친 것

- **`git clone file://`와 `git push`가 커널을 멈추던 것**: 스레드 하나가 파이프에서 읽기를 기다리는 동안 다른 스레드가 `fork`나 `munmap`을 하면, 깨어난 `read`가 자기 전에 확인한 버퍼에 그대로 썼어요. 이제 깨어날 때마다 다시 확인해요. `clock_gettime`처럼 큰 커널 잠금 없이 도는 짧은 호출도, 스레드가 여럿이면 잠금을 잡아요. 예전부터 있던 문제예요.
- **`tail /dev/zero`가 커널을 멈추던 것**: 작은 `mmap`을 만 번 넘게 한 프로그램이 메모리를 다 쓰면, 커널이 구역 목록을 정렬할 자리를 못 받았어요. 이제 목록을 제자리에서 고치고, 자리가 없거나 65,530개(리눅스의 기본값)를 넘으면 `ENOMEM`이에요.
- **메모리 96 MB에서 `python3`이 한 번만 켜지던 것**: 두 번째부터 `Out of memory`였어요. 프로그램을 올릴 프레임이 모자라면 노는 파일 페이지부터 돌려받아요.
- **`csched`의 공평함 시험**: 23단계부터 KVM 없이 돌리면 가끔 실패했어요. 실패한 순간을 잡아 보니 커널은 8개 프로세스에 시간을 고르게(1.5초에 0.73~0.80초) 줬는데, QEMU의 가상 CPU 하나가 한동안 느리게 돌아 계산한 양만 1/3까지 줄어 있었어요. 이제 계산한 양 대신 받은 CPU 시간을 견줘요. 합격 기준(3배 안)은 그대로예요.
- 듣는 소켓에 `shutdown`하면 `accept`에서 자던 스레드가 깨어나요. `/etc/hosts`에 `ferrox`가 있어요.

## 45단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 공유 라이브러리 | `c/ports/build.sh`, `c/ports/bin/lib/`, `build.rs` | `ldd /usr/bin/curl`, `curl -V` |
| git과 https 도우미 | `c/ports/src/git-multicall.c`, `build.rs` | `ls -l /usr/libexec/git-core` |
| 페이지 나눠 쓰기, `Mapped` | `kernel/src/linux.rs`, `kernel/src/procfs.rs` | `grep Mapped /proc/meminfo` |
| `libs` 패키지 | `ports/libs/package.txt`, `ports/{python,git,curl,openssl}/package.txt` | 핵심판에서 `pkg install python` |
| 겹치는 바이트 찾기 | `tools/dedup_report.py`, `tools/size_report.py` | `python3 tools/dedup_report.py` |
| 안 쓰는 페이지 돌려받기 | `kernel/src/shm.rs`, `kernel/src/oom.rs`, `kernel/src/fs.rs` | `grep SReclaimable /proc/meminfo` |
| 메모리가 바닥났을 때 | `kernel/src/oom.rs`, `kernel/src/scheduler.rs`, `kernel/src/vfs.rs`, `kernel/src/vm.rs` | `stage45_oom_main`, `stage45_user_main` |
| 자는 동안 바뀐 버퍼 | `kernel/src/syscall.rs`(`still_user`), `socket.rs`, `unix.rs`, `tty.rs` | `cthread` |
| 시험 | `c/programs/cshare.c`, `tools/run_tests.py` (`stage45_share_main`, `stage45_plant_main`, `stage21_tls_tests`, `core_main`) | `python3 tools/run_tests.py` |

## 잰 숫자

### 프로그램과 라이브러리(바이트)

| | 44단계 | 45단계 |
|---|---|---|
| `python3` | 16,395,968 | 10,403,064 |
| `openssl` | 5,875,800 | 967,976 |
| `git` | 3,028,920 | 2,883,296 |
| `git-remote-http` | 3,044,184 | (git을 가리키는 링크) |
| `curl` | 1,454,736 | 210,864 |
| `libcrypto.so.3` | | 5,682,872 |
| `libssl.so.3` | | 954,456 |
| `libcurl.so.4` | | 682,952 |
| `libz.so.1` | | 84,208 |
| `git-remote-curl.so` | | 78,032 |
| 합계 | 29,799,608 | 21,947,720 |

### 이미지

| | 44단계 | 45단계 | 목표 |
|---|---|---|---|
| 전체판 램디스크 | 50.6 MB | **42.7 MB** | 30 MB 이하 |
| 전체판 램디스크 xz | 17.96 MB | **17.49 MB** | 16 MB 이하 |

### 메모리와 빠르기

- Python 프로세스 10개를 한꺼번에 띄우면 쓰는 메모리가 22 MB에서 187 MB가 되고, 끝나면 22 MB로 돌아와요(전체판, `free -m`).

- `curl`은 한 번 켤 때 약 83 ms 느려졌어요(KVM 없음). mbedTLS가 안에 든 프로그램 하나에서 OpenSSL 공유 라이브러리로 바뀌어서예요.

## 시험

- 21단계의 TLS 시험은 `curl`이 mbedTLS 대신 공유 OpenSSL을 쓰는지 보게 바꿨어요.
- 핵심판의 패키지 시험은 10개 패키지와, `pkg install python`이 `ca-certs`와 `libs`를 먼저 까는지 보게 바꿨어요.
- Python `ssl`, git https, `curl`, `openssl` 명령이 공유 OpenSSL로 도는 것을 확인했어요.

- `cshare`(`stage45_share_main`): 나눠 붙여도 쓴 것이 파일과 다른 프로세스에 안 보이는지, 다른 스레드가 쓰는 동안 붙여도 옛 내용이 안 남는지, 노는 페이지를 돌려받아 아무도 안 끝내는지 봐요. 고치기 전 커널에서는 메모리 시험 네 가지가 실패해요.
- `stage45_plant_main`: 지금 디렉터리나 `/tmp`에 심어 둔 가짜 라이브러리를 `curl`, `openssl`, `python3`, git의 https 도우미가 불러오지 않아요.
- `stage45_oom_main`: 셸이 쉬지 않고 프로그램을 띄우는 옆에서 메모리를 다 쓰는 프로그램만 끝나는지 봐요. 고치기 전 커널은 여기서 멈췄어요.

- `stage45_user_main`: 위의 "사용자처럼 써 보고 고친 것".

43·44·45단계를 합친 판으로 돌린 전체 시험이에요. 부팅 방식마다 도는 시험이 조금 달라요. 시험은 모두 508개예요.

| 실행 | 결과 |
|---|---|
| 전체판 PVH, 4 CPU | 426 / 426 |
| 전체판 BIOS, 4 CPU | 435/435 |
| 전체판 UEFI, 4 CPU | 435 / 435 |
| 핵심판 BIOS, UEFI, PVH | 셋 다 72 / 72 |

## 아직 안 되는 것

- 크기 목표를 못 채웠어요(위). 로드맵에 적은 "Python 표준 라이브러리와 pip를 따로"는 아직 안 했어요. 둘은 전체판 램디스크에 그대로 있어요(4.2 MB, 3.0 MB).
- `tlsd`는 mbedTLS를 안에 넣은 채예요. TLS 라이브러리가 아직 두 가지예요.
- 페이지는 램디스크 파일을 `mmap`할 때만 나눠 써요. 실행 파일 자신과 musl 로더는 커널이 올릴 때 전처럼 복사해요.
- 디스크(`/disk`, 디스크를 루트로 켰을 때의 `/`)의 파일은 전처럼 복사해요. 그래서 핵심판에서 `libs` 패키지로 깐 라이브러리는 디스크 자리만 아끼고 메모리는 나눠 쓰지 못해요.
- 디스크(`/disk`)에 큰 파일을 쓰는 동안 다른 프로그램이 거의 못 돌아요. 블록마다 쓰기를 세 번 기다리고 그동안 큰 커널 잠금을 쥐어요(KVM 없는 QEMU에서 초당 약 0.8 MB). 시계는 맞아요. → [54단계](stage-54.md)에서 고쳤어요.
- KVM에서 잰 숫자가 없어요.
