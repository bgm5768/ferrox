# Ferrox 로드맵

**Ferrox는 AI 에이전트가 쓰는 OS예요.** 사람이 로그인해서 쓰는 기능은 그대로 두지만, 앞으로는 에이전트가 일하는 데 필요한 것부터 만들어요.

목표는 두 가지예요.

1. **에이전트용 게스트 OS**: Firecracker·Kata 같은 가벼운 VM(microVM) 안에서 빨리 켜지고, 에이전트가 bash·git·Python으로 평소처럼 일할 수 있게.
2. **커널이 지키는 안전**: 모든 명령과 파일 변경을 기록하고, 프로세스마다 권한을 나누고, 잘못한 명령을 되돌리는 일을 커널 안에서 해요. 에이전트가 끄거나 피해 갈 수 없게.

E2B, Daytona, Vercel, Docker, Google 같은 에이전트 샌드박스는 VM 안에 보통 리눅스를 그대로 넣고, 권한과 기록은 VM 바깥에서 처리해요. Ferrox는 그 VM 안에 들어가는 OS 자리를 노려요. 리눅스 프로그램을 그대로 돌리면서 더 작고 믿을 수 있는 러스트 커널이라는 방향은 그대로예요.

지금은 **42단계**까지 왔어요. 커널은 약 40,800줄, 리눅스 시스템 호출은 약 229개이고, 자동 테스트 {{TESTS_TOTAL}}개가 BIOS·UEFI·PVH·microvm에서 돌아요. 이미지는 39단계부터 두 가지예요. 핵심판(BusyBox와 Ferrox 도구, 램디스크 2.53 MB)과 전체판(Python, git, OpenSSL ...)이에요. 40단계부터 커널 힙이 필요할 때만 늘어서 핵심판은 48 MB, 전체판은 128 MB 메모리에서 켜져요(켤 때 약 5.5 MB를 써요). 41단계부터 부팅 때 syslogd·klogd·crond가 뜨고, 전체판에 IANA 시간대 자료가 있어요. 42단계부터 배포 파일이 있어요. microVM용 핵심판은 release 커널(1.49 MB)과 xz 램디스크 두 파일로 2.55 MB, BIOS·UEFI로 켜지는 핵심판 ISO는 3.60 MB예요.
단계마다 자세한 설명은 [단계별 기록](stages/README.md)에 있어요.

- [0. 지금 상태 (2026-12-23)](#0-지금-상태-2026-12-23)
- [1. 지금까지 한 것](#1-지금까지-한-것)
- [2. 다음에 할 것 (순서대로)](#2-다음에-할-것-순서대로)
- [3. 뒤로 미룬 것](#3-뒤로-미룬-것)
- [4. 영역별 상태표](#4-영역별-상태표)
- [5. 이 프로젝트의 강점 (살릴 것)](#5-이-프로젝트의-강점-살릴-것)

---

## 0. 지금 상태 (2026-12-23)

2026-12-23에 사용자 요청으로 작업을 멈췄어요. 이 절은 멈춘 자리를 적은 거예요. 숫자는 작업 기록에 남은 것만 적었고, 확인 못 한 것은 그렇다고 적었어요.

### 한 것: main에 있는 것

- **1~41단계**: main(`e54ad51`)에 있어요. 41단계 시험 447개(BIOS 378/378, UEFI 377/378, PVH 368/369, 핵심판 40/40). 단계마다 기록은 [단계별 기록](stages/README.md)에 있어요.

### 한 것: 만들었지만 아직 main에 없는 것

전부 41단계(`e54ad51`)에서 갈라진 브랜치예요. 브랜치를 합친 뒤 BIOS·UEFI·PVH·핵심판 전체 시험을 다시 돌려야 main에 올려요.

| 단계 | 브랜치 | 커밋 | 지금까지 통과한 시험 | 남은 시험·일 |
|---|---|---|---|---|
| 42 압축 램디스크·release 커널·ISO | `claude/stage42-wip` | `01643a9` | 42만: PVH 374/377, BIOS 384/386, UEFI 384/386, 핵심판 46/46(PVH·BIOS·UEFI). 실패 2개는 시험 쪽 문제라 고쳤고, 1개는 원래 흔들리는 시계 시험. 보안 수정 9개를 붙인 뒤: PVH 387/387 | 보안 수정을 붙인 판으로 BIOS·UEFI·핵심판. 문서의 시험 숫자 칸 채우기 |
| 42 위의 보안 수정 9개 | `stage48-base-fixes`(`claude/stage42-wip`에도 들어 있음) | `66161ee` | 묶음 시험 csecfix 10묶음 통과(42 위에서) | 위와 같이 42와 함께 올려요 |
| 43 chroot·flock (알파인 apk 준비) | `claude/stage43-prep` | `1e39cce` | 시험 프로그램 capk 43/43(시험판) | apk 자체는 못 함(아래 "막힌 것") |
| 44 빠른 부팅 | `claude/stage44-prep` | `3843f20` | 직접 잰 것: release 핵심판 microvm 로그인 0.18초 → 0.12초, 커널 107 ms → 35 ms, xz 램디스크 핵심판 0.43초 → 0.36초(KVM 없음) | 전체 시험 |
| 45 중복 없애기 | `claude/stage45-prep` | `2e36952` | 직접 잰 것: 전체판 램디스크 50.6 MB → 42.7 MB, xz 17.96 MB → 17.49 MB. Python ssl·git·curl·openssl이 공유 OpenSSL로 돎 | 전체 시험, 목표 크기(아래) |
| 43~45 합친 것 | `claude/stage43-45-int` | `fb9e10b` | capk 43/43, csecfix 10묶음 통과, 호스트 xz 시험 1161/0 | 해커 점검, 비평가가 찾은 것 고치기, 전체 시험 |
| 46 호환 재기 | `stage46-compat-measure` | `a53a37d`(작업 중) | 배포판 프로그램 50개 중 33개를 돌려 29개 통과. 실패 4개: find는 시험 명령 탓, java는 일부러 막은 메모리 방식 탓, cmake·gdb는 원인 모름. 시스템 호출 284개 중 100개는 일부만 지원 | 나머지 17개, LTP 점수(없음), 점검 둘, 전체 시험 |
| 48 모자란 호환 | `stage48-compat` | `80a13df` | 전체판 PVH 437/437, 핵심판 PVH 41/41. 시스템 호출 284개 | BIOS·UEFI |
| 50 명령 단위 되돌리기 | `stage50-undo` | `1d4cb1f` | 50단계 시험 디스크 79/81, 램디스크 82/84, 핵심판 2/3. 전체 PVH는 258개까지 실패 없이 돌다 끊김. 점검에서 나온 16가지를 고쳤고 그중 하나는 고친 뒤 확인 못 함 | 고친 판으로 전체 시험, 부팅 시간 재기 |
| 51·52 서명된 프로그램만 실행, 비밀키는 VM 밖에 | `stage51-52` | `ac9ab48` | 전체판 PVH 451/451, 핵심판 PVH 40/40 | BIOS·UEFI, KVM, 진짜 알파인 패키지로 시험 |
| 53 호스트 SDK·CLI(vsock) | `stage53-host-sdk` | `a8b2c66`(작업 중) | VM 시험 125/125, 합치기 전 규약 시험 227/227, SDK 호스트 시험 103개, vsock만 든 판 PVH 369/369 | 합친 판 PVH는 219개까지 돌아 1개 실패(36단계 RTC 시험, 까닭 안 봄). 비평가 점검 못 끝냄 |
| 48+51·52 합친 것 | `stage48-53-merge` | `a97ecb6`(작업 중) | 서명 시험 27개 통과. 전체 PVH는 239개까지 실패 없이 돌다 끊김 | 핵심판, 42·50·53과 main 더 합치기, 전체 시험 |

### 해결 안 된 것

- **안 돌린 시험**: 위 표의 "남은 시험". 특히 어떤 브랜치도 합친 뒤의 BIOS·UEFI·PVH·핵심판 전체 시험을 하지 않았어요.
- **보안**: 아직 main에 안 들어간 보안 수정이 있어요(`stage48-base-fixes`). 단계 점검에서 나왔는데 아직 안 고친 권한·보안 문제가 3개 있어요(46에 1개, 53에 2개). 저장소가 공개라 자세한 내용은 여기 적지 않아요.
- **점검에서 나왔고 안 고친 것(공개해도 되는 것)**
  - 42: 압축 램디스크를 푼 뒤 압축본 메모리를 돌려주지 않아요. release 커널은 자동 시험이 없어요(손으로 microvm·BIOS·UEFI·ISO만 켜 봄). ISO는 USB에 dd로 써서 켜지 않아요(isohybrid 없음). 디스크 루트로 켜면 전체 글꼴이 없어요.
  - 43~45: 부팅 자가 시험이 이제 기본으로 꺼져서 그것을 보는 시험이 없어요. DHCP를 뒤에서 하면서 로그인 직후 네트워크를 쓰는 일과 경쟁할 수 있어요. 램디스크 파일 페이지를 나눠 쓰는 표가 메모리 한도에 안 들어가고, 파일을 줄여도 표가 안 줄어요. git 도우미 라이브러리를 이름만으로 불러요. curl이 OpenSSL로 바뀌어 한 번에 약 83 ms 느려졌어요.
  - 48: `sched_setaffinity`가 되는 척만 해요, 첫 스레드가 아닌 스레드가 exec할 때의 번호.
  - fcntl 줄 단위 잠금(F_SETLK)은 아직 늘 성공이라고만 해요.
  - 50: 껐다 켜면 되돌리기 기록이 사라져요. 48단계의 새 기능(확장 속성 등)과 아직 맞추지 않았어요.
  - 드물게 부팅이 멈추는 문제가 1건 있어요. 한 번 봤고 원인은 몰라요. main에도 있어요.
- **못 채운 목표**
  - 43: `apk add`로 알파인 패키지 깔기(진짜 apk와 저장소로 시험 못 함).
  - 44: xz 램디스크 핵심판 로그인 0.30초 이하(0.36초). KVM 없는 microvm 로그인 0.4초 이하는 채웠어요(0.12초, 압축 안 한 램디스크).
  - 45: 전체판 램디스크 30 MB 이하(42.7 MB), 압축 16 MB 이하(17.49 MB).
  - 46: LTP 고른 시험 70%(LTP를 아직 못 빌드함).
- **막힌 것(사용자만 풀 수 있음)**
  - 알파인 저장소 `dl-cdn.alpinelinux.org`: 작업 컴퓨터의 네트워크 설정이 막아요(43). 허용해 주면 apk를 시험해요.
  - KVM 되는 컴퓨터: 작업 컴퓨터에 KVM이 없어요(49, 진짜 Firecracker·Cloud Hypervisor·Kata, KVM 부팅 숫자).
  - LTP 빌드: 소스는 받았고, 풀고 빌드해도 되는지 답을 기다려요(46).
- **아직 시작 안 한 단계**: 47 Tiny Core 그대로 켜기, 49 KVM에서 Tiny Core와 나란히 재기, 54 이미지 배포 준비, 55 성능 숫자.

### 다시 할 때 이을 순서

1. `claude/stage42-wip`(42 + 보안 수정)의 BIOS·UEFI·핵심판 시험 → 숫자 채우고 main에 올리기.
2. `claude/stage43-45-int`: 해커 점검, 위 "안 고친 것" 가운데 43~45 몫 고치기, 전체 시험 → main.
3. `stage48-53-merge`에 50·53을 더하고 main(42~45) 위로 맞추기(압축을 푼 initrd 파일에도 51단계의 "이미지에서 온 파일" 표시), 전체 시험 → main.
4. 46 마무리(프로그램 50개, LTP는 허락이 오면).
5. 47 Tiny Core 그대로 켜기.
6. 49(KVM 컴퓨터가 생기면), 54(공개하기 전에 사용자에게 물어요), 55.

---

## 1. 지금까지 한 것

| 단계 | 한 것 |
|---|---|
| 1~3 | 부팅해서 화면에 글자 찍기, CPU 예외·타이머·키보드 인터럽트, 페이지 테이블과 힙, 여러 태스크 동시에 돌리기와 첫 셸 |
| [4](stages/stage-04.md) | 사용자 모드, 시스템 호출, ELF 프로그램 실행 |
| [5](stages/stage-05.md) | 디스크와 MyFS 파일 시스템 |
| [6](stages/stage-06.md) | 네트워크 (e1000 카드, TCP/IP) |
| [7](stages/stage-07.md) | UEFI 부팅과 프레임버퍼 화면, USB로 PC에 켜는 방법 |
| [8](stages/stage-08.md) | fork(쓸 때 복사), exec, waitpid, 파이프, 리다이렉트, 자동 테스트 |
| [9](stages/stage-09.md) | 패키지 관리자 `pkg` (의존성, 설치·삭제·업그레이드) |
| [10](stages/stage-10.md) | 패키지 서명 (Ed25519, 되돌리기 공격 막기, 키 교체) |
| [11](stages/stage-11.md) | 리눅스 프로그램 호환: 리눅스 시스템 호출 ABI, musl 정적 프로그램, Lua, 실시간 시계(RTC) |
| [12](stages/stage-12.md) | 시그널(핸들러, Ctrl+C, SIGCHLD)과 TCP/UDP 소켓, poll/select, busybox 네트워크 도구 |
| [13](stages/stage-13.md) | 스레드(clone, futex, TLS), musl pthreads, pigz |
| [14](stages/stage-14.md) | CPU 여러 개(SMP), epoll, 서비스 관리자 `svd`/`svc`, W^X·ASLR·SMEP·UMIP |
| [15](stages/stage-15.md) | 큰 커널 잠금(BKL) 쪼개기, 락 순위표와 순서 검사기, `lockstat` |
| [16](stages/stage-16.md) | CPU별 실행 대기열, 일 훔치기, 깨울 CPU 고르기 |
| [17](stages/stage-17.md) | TCP 연결별 락, 그 소켓을 기다리는 태스크만 깨우기 |
| [18](stages/stage-18.md) | virtio-net(여러 대기열, MSI-X, EVENT_IDX), CPU별 힙 바구니 |
| [19](stages/stage-19.md) | 리눅스 기본 명령어 전부: busybox 약 400개 명령, ash 로그인 셸(기록, 화살표, Tab, 작업 제어), termios, 진짜 stat, 사용자와 권한, 심볼릭·하드 링크, /proc, /dev, MyFS 버전 2(파일 하나 4 GiB), `dmesg`, `poweroff` |
| [20](stages/stage-20.md) | 로그인 화면과 root 계정, SHA-512 비밀번호, setuid, `su`, `sudo`, 진짜 bash 5.3, nano, man(mandoc), 가상 터미널(pty), AF_UNIX 소켓 |
| [21](stages/stage-21.md) | SSH 서버와 클라이언트(dropbear), scp와 SFTP, 처음 켤 때 만들어 디스크에 두는 호스트 키, mbedTLS로 만든 HTTPS 서버 `tlsd`(자체 서명 인증서), 인증서를 확인하는 curl 8.23과 모질라 루트 인증서, `execveat` |
| [22](stages/stage-22.md) | 펌웨어·부트로더 없이 켜기(PVH, QEMU `-kernel`과 `microvm`), 커널이 재는 부팅 시간과 메모리(`[boot]` 줄), `tools/boot_time.py`, KVM 켜는 옵션 |
| [23](stages/stage-23.md) | Firecracker 같은 microVM 준비: virtio-mmio 네트워크, 명령줄 `virtio_mmio.device=`·`ip=`·`ferrox.time=`, ACPI 없이 MP 표로 CPU 찾기, RTC 없이 켜기, 시리얼 콘솔 입력, 카드 없이 127.0.0.1 |
| [24](stages/stage-24.md) | virtio-blk 디스크(PCI와 virtio-mmio), ATA·virtio-blk를 같이 보는 `Disk`, ACPI 없는 기계의 `poweroff`(Firecracker 방식) |
| [25](stages/stage-25.md) | PIT·PIC 없는 기계(Cloud Hypervisor 방식): I/O APIC으로 장치 인터럽트, 0번 CPU도 로컬 APIC 타이머, kvmclock·RTC·CPUID로 TSC 재기, ACPI FADT로 전원 끄기(축소 하드웨어 ACPI의 잠자기 레지스터) |
| [26](stages/stage-26.md) | 동적 링크: 커널이 PT_INTERP의 musl 로더(`/lib/ld-musl-x86_64.so.1`)를 함께 올리고 AT_BASE를 알려 줌, 공유 라이브러리(`/lib/libgreet.so`), `dlopen`, `ldd` |

---

## 2. 다음에 할 것 (순서대로)

다섯 묶음으로 나눠요. 앞 묶음이 끝나야 뒤 묶음이 쓸모 있어요. E(더 작고 빠르게)는 39단계부터 A~D와 나란히 해요.

### A. microVM에서 켜기

지금까지는 QEMU(KVM 없이)에서만 시험했어요. 에이전트 샌드박스는 KVM 위의 microVM에서 돌아요.

**22단계에서 1번의 앞부분을 했어요.** PVH로 펌웨어 없이 켜지고, QEMU `microvm`(PCI·ACPI 없음)에서 로그인 화면까지 가고, 부팅 시간을 재서 자동 테스트에 넣었어요. KVM에서 재는 것은 KVM이 있는 컴퓨터가 필요해서 남았어요([22단계 기록](stages/stage-22.md)).

**23단계에서 2번을 QEMU `microvm`으로 할 수 있는 만큼 했어요.** virtio-mmio 네트워크, 명령줄로 장치·주소·시각 받기, MP 표로 CPU 찾기, RTC 없이 켜기, 시리얼 콘솔 로그인이 돼요. 진짜 Firecracker는 KVM이 있어야 해서 아직 못 켜 봤어요([23단계 기록](stages/stage-23.md)).

**24단계에서 3번의 앞부분을 했어요.** virtio-blk(PCI와 virtio-mmio)로 `/disk`를 쓰고, 전체 시험을 virtio-blk 디스크로도 돌려요. 루트 파일 시스템을 디스크 이미지로 받는 일과 페이지 캐시는 남았어요([24단계 기록](stages/stage-24.md)).

**25단계에서 4번을 QEMU로 흉내 낼 수 있는 만큼 했어요.** Cloud Hypervisor에는 옛 PC의 타이머 칩(PIT)과 인터럽트 칩(PIC)이 없어요. QEMU `microvm`에서 둘을 빼고(`MYOS_LEGACY=off`), 축소 하드웨어 ACPI도 켜서(`MYOS_ACPI=on`) 로그인, 네트워크, 디스크, 전원 끄기까지 돼요. 진짜 Cloud Hypervisor와 Kata는 KVM이 있어야 해서 아직 못 켜 봤어요([25단계 기록](stages/stage-25.md)).

**32단계에서 3번의 나머지를 했어요.** 커널 명령줄 `root=/dev/vda`면 initrd 없이 디스크 이미지를 `/`로 켜고, 그 안에 쓴 것이 껐다 켜도 남아요. 실행기는 `MYOS_ROOT=disk`로 램디스크 내용에서 이미지를 만들어요. `mount`·`umount`(tmpfs, bind, remount ro, MyFS 디스크)가 되고, 블록 캐시가 메모리에 맞춰 커지고 이어진 블록을 미리 읽어요. microvm TCG 커널 시간이 690 ms에서 444 ms로 줄었어요. 파일 단위 페이지 캐시(디스크 파일 `mmap` 공유)는 아직이에요([32단계 기록](stages/stage-32.md)).

1. **KVM에서 켜고 부팅 시간 재기**
   - QEMU + KVM에서 켜고, 전원을 넣은 때부터 첫 프로그램이 뜰 때까지 시간을 재요. 목표는 Firecracker가 약속하는 125ms 안쪽이에요.
   - 부팅 시간과 메모리 사용량을 자동 테스트에 넣어서 느려지면 바로 알게 해요.
2. **Firecracker에서 켜기**
   - Firecracker가 받는 커널 진입 방식(PVH 또는 리눅스 부트 프로토콜)에 맞추기.
   - Firecracker는 장치가 아주 적어요(virtio-net, virtio-blk, 시리얼). 그 장치만으로 켜지게.
3. **virtio-blk와 페이지 캐시**
   - 18단계의 `virtio.rs`(공통 전송 계층)로 디스크를 붙여요. 루트 파일 시스템을 이미지 하나로 넘겨받게. **[24][32]**
4. **Cloud Hypervisor·Kata 게스트로도 시험**
   - 다른 microVM에서도 켜지는지 확인해요.

### B. 에이전트 도구 돌리기

에이전트가 가장 많이 부르는 도구는 bash, git, Python이에요.

**26단계에서 5번을 했어요.** 동적 링크한 musl 프로그램이 고치지 않고 돌아요. 커널은 로더만 함께 올리고, 공유 라이브러리를 찾아 mmap으로 올리고 이어 붙이는 일은 musl의 로더가 해요. `dlopen`과 `ldd`도 돼요. glibc로 만든 프로그램(대부분의 배포판)은 아직이고, 공유 라이브러리를 프로세스끼리 나눠 쓰지 않아서 실행이 정적 프로그램보다 느려요([26단계 기록](stages/stage-26.md)).

**27단계에서 6번의 앞부분을 했어요.** git 2.43과 Python 3.12(sqlite3, ctypes, asyncio, multiprocessing)가 고치지 않고 돌아요. Python의 `multiprocessing` 때문에 커널에 진짜 공유 메모리(`MAP_SHARED`)와 프로세스 사이 futex를 넣었어요. 둘 다 OpenSSL 없이 만들어서 https는 아직이고, 램디스크가 커져서 부팅이 microvm TCG에서 0.19초 늦어졌어요([27단계 기록](stages/stage-27.md)).

**28단계에서 6번의 나머지를 했어요.** `ls`, `cp`, `sort`, `date`, `df`, `stat`, `timeout` 등 98개 명령이 GNU coreutils 9.7(프로그램 하나에 이름마다 링크)로 바뀌었고, 커널에 `eventfd`를 넣었어요. GNU `df`가 읽는 `/proc/self/mountinfo`도 생겼어요. `grep`, `sed`, `awk`, `find`, `tar`와 셸은 아직 BusyBox예요([28단계 기록](stages/stage-28.md)). gcc는 뒤로 미뤄요.

**29단계에서 7번을 했어요.** 커널 명령줄에 `ferrox.ntp=서버[:포트]`를 주면 time 서비스가 부팅 때 `sntp -s`로 시계를 한 번에 맞추고 그 뒤로 `ntpd`가 지켜요. 커널에 `adjtimex`·`clock_adjtime`이 생겼고 시계를 나노초 단위로 맞출 수 있어요. KVM에서는 kvmclock으로 호스트 시각을 나노초까지 읽는데, 이건 KVM이 없어서 아직 시험하지 못했어요. 커널은 시계를 천천히 밀지(slew) 않고 바로 옮겨요([29단계 기록](stages/stage-29.md)).

5. **동적 링크(ld.so)**: musl 동적 로더부터. 배포판 프로그램 대부분이 동적 링크예요.
6. **프로그램 더 옮겨 오기**: Python, git, GNU coreutils, 나중에 gcc. 옮기다 모자란 시스템 호출(eventfd 등)을 채워요.
7. **시계 맞추기**: git과 TLS는 정확한 시각이 필요해요. 호스트 시계(kvmclock)나 NTP로 맞춰요.

### C. 에이전트 기능

여기가 Ferrox만의 차별점이에요.

8. **커널이 남기는 기록**
   - 모든 프로그램 실행, 파일 변경, 네트워크 접속을 JSON 한 줄씩 남겨요.
   - 커널이 직접 남기니 에이전트가 끌 수 없어요. 기록은 vsock이나 시리얼로 VM 바깥에 흘려보내요.
9. **프로세스별 권한**
   - 세션(에이전트 작업)마다 읽고 쓸 경로, 접속할 도메인·포트, 실행할 프로그램을 정책 파일 하나로 정해요.
   - 원래 계획이던 "서비스마다 다른 UID"를 넓힌 것이에요.
10. **명령 단위 되돌리기** (50단계)
    - 명령 하나가 바꾼 파일을 모아 두었다가 한 번에 취소해요(MyFS에 쓸 때 복사 또는 트랜잭션).
    - VM 통째 스냅샷은 VM 관리자에 맡기고, Ferrox는 더 가볍고 잘게 되돌려요.
11. **서명된 도구만 실행** (51단계)
    - 10단계 패키지 서명 확인을 실행까지 넓혀요. 서명된 패키지로 깐 프로그램만 돌리는 모드.
12. **비밀키는 VM 밖에** (52단계)
    - API 키 같은 비밀은 VM 바깥 프록시가 넣고, Ferrox 안에는 두지 않는 구조를 기본으로 해요.

**30단계에서 8번을 했어요.** 커널이 프로그램 실행(`exec`, `spawn`), 파일 바꾸기(쓰기로 열기, 만들기, 지우기, 이름 바꾸기, 권한·주인 바꾸기), 네트워크(`connect`, `bind`, `listen`, `accept`, 새 상대에게 `sendto`)를 JSON 한 줄씩 적어요. 줄마다 번호(`seq`), 시각, pid, uid, 프로그램 이름, 결과가 있어요. `/proc/audit`(root만)로 읽고, VM에 두 번째 시리얼 포트가 있으면 같은 줄이 그때그때 바깥으로 나가요(QEMU 실행기 `MYOS_AUDIT=파일`). 끄는 방법은 없어요. 부팅 시간은 그대로였고, 바깥으로 내보내면 TCG에서 줄 하나에 약 0.5 ms가 더 들어요. Firecracker에는 시리얼이 하나뿐이라 바깥으로 보내는 길은 D단계 vsock에서 만들어요([30단계 기록](stages/stage-30.md)).

**38단계에서 9번을 했어요.** 정책 파일 하나로 읽을 곳(`read`), 쓸 곳(`write`), 실행할 프로그램(`exec`), 접속할 곳(`connect`, `listen`, `dns`)을 정하고 `sandbox -f 정책 -- 명령`으로 붙이면, 그 프로세스와 자식 모두를 커널이 지켜요. 정책은 프로세스 자격에 들어 있어서 fork·exec가 물려받고, 뗄 수 없고, 쌓으면 좁아지기만 해요. 정책 안에서는 setuid가 꺼지고(sudo·su로 root가 될 수 없어요), root도 mount·시계·이름·reboot·네트워크 설정을 못 하고, 시그널과 `/proc/<pid>/fd`는 같은 세션에만 닿고, 쓴 메모리를 실행할 수 없어요. `*.github.com` 같은 이름 규칙은 믿는 DNS 서버의 답과 `/etc/hosts`에서 주소를 배워요. 막은 일은 커널 기록에 `deny`로 남고, 세션의 모든 줄에 정책 이름과 세션 번호가 붙어요. 원래 계획이던 "서비스마다 다른 UID"도 했어요. web·www·https가 `www-data`로, 저마다 자기 정책 안에서 돌아요(svd의 `user=`·`policy=`). 덤으로 `kill`과 `/proc/<pid>/fd`에 없던 사용자 검사를 넣었어요([38단계 기록](stages/stage-38.md)).

**31단계에서 TLS를 채웠어요.** Alpine과 비교해 꼭 필요한데 빠진 것 가운데 하나였어요. OpenSSL 3.5.5를 넣어 Python `ssl`, git https(libcurl), pip 24.0이 돼요. initrd가 30.9MB에서 49.0MB로 커져 microvm TCG 로그인이 0.606초에서 0.705초가 됐어요([31단계 기록](stages/stage-31.md)).

### D. 쓰게 만들기

13. **호스트 SDK와 CLI**(53단계): VM 켜기, 명령 보내기, 결과와 기록을 JSON으로 받기. vsock으로 주고받아요.
14. **이미지 공개**(54단계, 배포 준비): Firecracker에 바로 넣는 커널과 루트 이미지, Kata 게스트 설정.
15. **숫자 공개**(55단계): 부팅 시간, VM 하나당 메모리, 서버 한 대에 띄우는 개수를 재서 리눅스 게스트와 비교해요.

### E. 더 작고 빠르게 (Tiny Core보다)

에이전트 샌드박스는 VM을 아주 많이, 아주 자주 켜요. 그래서 받는 크기, VM 하나의 메모리, 켜지는 시간이 곧 비용이에요. 비교 대상은 가장 작은 리눅스 배포판으로 꼽히는 Tiny Core 17.0이에요(Core ISO 19.5 MiB, CorePure64 ISO 24.7 MiB, 최소 메모리 28~46 MB). "리눅스 상위호환"은 "Tiny Core에서 도는 리눅스 프로그램은 Ferrox에서도 고치지 않고 돌고, 그 위에 리눅스에 없는 정책·감사·서명 실행이 있다"로 잡고 숫자로 재요.

**39단계에서 1번을 했어요.** 이미지가 핵심판과 전체판 두 가지예요. 핵심판은 BusyBox, Ferrox 도구, musl 로더만 담아 램디스크가 2.53 MB이고, 커널과 함께 압축하면 2.12 MB예요(Core ISO의 약 9분의 1). 전체판은 압축하면 18.37 MB로 CorePure64보다 작아요. 핵심판에서는 Python·git·curl·OpenSSL·bash·nano·Lua·pigz를 서명된 패키지(`ports/`, `pkgtool.py ports`)로 `/disk`에 깔아요. 시험 프로그램은 시험판에만 들어가고, `tools/size_report.py`가 단계마다 크기를 재요. 덤으로 IDE 디스크에서 큰 파일을 다시 켠 뒤 읽지 못하던 32단계 버그를 고쳤어요([39단계 기록](stages/stage-39.md)).

**40단계에서 2번을 했어요.** 커널 힙은 4 MiB로 시작해서 필요할 때만 늘고, 64 KiB가 넘는 조각은 돌려받으면 프레임을 프레임 할당기에 돌려줘요. 램디스크 파일은 복사하지 않고 부트로더가 올린 initrd를 그 자리에서 읽어요. `/tmp`는 RAM의 절반까지 쓰고 넘으면 `ENOSPC`예요. 메모리를 다 써도 커널이 멈추지 않게 커널 몫 4 MiB를 남겨 둬요. 그래서 핵심판은 48 MB, 전체판은 128 MB에서 켜지고, 첫 프로그램을 띄울 때 쓰는 메모리가 193.7 MiB에서 약 5.5 MiB로 줄었어요([40단계 기록](stages/stage-40.md)).

**41단계에서 3번을 했어요.** 부팅 때 서비스 관리자 `svd`가 busybox `syslogd`(`/var/log/messages`에 적어요), `klogd`, `crond`를 띄워요. `klogd`는 `syslog(2)`의 읽기(2번)로 커널 기록의 새 줄만 가져가고, `crond`는 `/var/spool/cron/crontabs`의 crontab대로 명령을 돌려요(`crontab -e`). 전체판에는 IANA tzdata 2026f의 시간대 자료(파일 451개와 링크 152개)가 `/usr/share/zoneinfo`에 있고, 핵심판은 UTC만 담아요. `/etc/localtime`은 UTC이고, 커널 명령줄 `ferrox.tz=Asia/Seoul`로 바꿔요. 덤으로 연결 안 된 AF_UNIX 데이터그램 소켓의 보내기가 리눅스처럼 `ENOTCONN`을 돌려줘요. 전에는 `EDESTADDRREQ`라서 musl의 `syslog()`가 다시 잇지 않았고, `syslogd`보다 먼저 뜬 `klogd`가 기록을 모두 버렸어요([41단계 기록](stages/stage-41.md)).

**42단계에서 4번을 했어요.** 커널이 xz로 압축한 램디스크를 스스로 풀어요(외부 크레이트 없는 디코더, LZMA2와 CRC32·CRC64만). release 커널은 `opt-level = "s"`와 LTO로 코드가 1.40 MB에서 0.74 MB로 줄었고, 커널 안 글꼴을 한글·라틴만 남겨(2.04 MB → 0.51 MB) strip한 커널이 3.67 MB에서 1.49 MB가 됐어요. 전체판은 전체 글꼴을 램디스크에서 읽어요. `tools/mkdist.py`가 microVM용 두 파일(커널, xz 램디스크)과 BIOS·UEFI로 켜지는 ISO를 만들어요. 핵심판은 두 파일 합쳐 2.55 MB(목표 3 MB 이하), ISO는 3.60 MB예요. KVM 없는 QEMU에서는 xz 풀기가 느려서(핵심판 0.25초, 전체판 3.2초) `cargo run`과 자동 시험의 기본은 압축하지 않은 램디스크예요(`MYOS_INITRD_XZ=1`로 바꿔요). 이 단계부터 구현이 끝나면 비평가·해커 에이전트가 따로 점검해요. 블록이 아주 많은 xz로 부팅이 몇 분 멈추던 것, 검사값 없는 xz를 받던 것, ISO 부트 프로그램의 범위 검사를 고쳤어요([42단계 기록](stages/stage-42.md)).

**43단계는 알파인 `apk`예요(2026-12-22에 정했어요).** 패키지는 기존 생태계를 빌려 와요. 알파인 리눅스는 Ferrox처럼 musl을 써서 패키지를 그대로 깔 가능성이 가장 커요. apt·yum은 glibc용이라 지금은 안 돼요. 지금 있는 서명된 `pkg`는 핵심 도구용으로 남겨요. apk는 설치 스크립트를 chroot 안에서 돌려서 커널의 `chroot`(지금은 늘 `EPERM`)부터 넣어요.

| 단계 | 할 일 | 끝났다고 보는 숫자 |
|---|---|---|
| **39** | 크기 재는 도구, 핵심판·전체판, 큰 프로그램은 서명된 패키지로, 시험 프로그램은 시험판에만, 핵심판 로그인 셸은 ash | **했어요**: 핵심판 램디스크 2.53 MB(목표 2.6 MB 이하), 두 이미지 모두 자동 시험 |
| **40** | 메모리: 힙을 필요할 때 늘리기, 램디스크를 복사하지 않고 제자리에서 쓰기 | **했어요**: 핵심판 48 MB·전체판 128 MB에서 켜짐, 켤 때 쓰는 메모리 193.7 MiB → 약 5.5 MiB, 부팅 시간은 microvm(KVM 없음) 로그인 전체판 0.72~0.78초 → 0.32~0.33초, 핵심판 0.43~0.57초 → 0.34초 |
| **41** | 리눅스 기본: 부팅 때 syslogd·klogd·crond, `/var/log/messages`, crontab, 시간대 자료(zoneinfo), 명령줄 `ferrox.tz=` | **했어요**: 셋이 서비스로 돎, `TZ=Asia/Seoul`이 KST, 명령줄 `ferrox.tz=`, 부팅 시간은 40단계와 같음(microvm 로그인 0.34~0.39초) |
| **42** | 압축한 램디스크(zstd 또는 xz), release 커널 기본, 커널 크기 줄이기, 한글·라틴만 남긴 글꼴, microVM용 두 파일(커널, 램디스크)과 PC용 ISO | **했어요**: xz 램디스크, release 커널 1.49 MB, microVM 핵심판 받는 크기 2.55 MB, 핵심판 ISO 3.60 MB(BIOS·UEFI). release 커널은 배포 파일의 기본이고 자동 시험은 아직 debug 커널 |
| 43 | 알파인 `apk`로 패키지 깔기: 커널 `chroot`, apk가 쓰는 시스템 호출, 알파인 저장소의 서명 확인, 설치 스크립트 | `apk add`로 알파인 패키지(예: `curl`, `python3`)가 깔리고 돎 |
| 44 | 빠른 부팅: 부팅 때 자가 시험 끄기, DHCP를 뒤에서, 타이머 재기 줄이기, 시리얼 메시지 줄이기 | KVM 없는 microvm 로그인 0.4초 이하 |
| 45 | 중복 없애기: OpenSSL 하나로, git 파일 합치기, Python 표준 라이브러리와 pip를 따로, 파일 페이지 캐시 나눠 쓰기 | 전체판 램디스크 30 MB 이하, 압축 16 MB 이하 |
| 46 | 호환 재기: 시스템 호출 표 자동으로, LTP `syscalls` 일부, 배포판 프로그램 50개 묶음 | 숫자를 README에 공개, LTP 고른 시험 70% |
| 47 | Tiny Core 그대로 켜기: 리눅스 부트 방식, cpio initramfs, `devtmpfs`, Tiny Core 시작 스크립트가 묻는 `/proc`·`/sys` | Tiny Core `rootfs64.gz`로 그 셸까지 켜짐 |
| 48 | 모자란 호환 채우기: 확장 속성, POSIX 타이머, `pidfd`, `clone3`, `ptrace`(strace), `seccomp`, 네임스페이스 기초 | 시스템 호출 260개 이상, strace 동작 |
| 49 | KVM이 있는 PC에서 Tiny Core와 나란히 재기: 크기, 메모리, 로그인까지 시간 | 셋 모두 Tiny Core보다 앞선 표, 커널 안 시간 125 ms 이하 |

그다음 50~55단계는 C·D 묶음이에요: 50 명령 단위 되돌리기, 51 서명된 프로그램만 실행, 52 비밀키는 VM 밖에, 53 호스트 SDK·CLI(vsock), 54 이미지 배포 준비, 55 성능 숫자 공개. 44단계 빠른 부팅에서 xz 램디스크를 더 빨리 푸는 방법(zstd·lz4, 필요한 파일만 풀기)도 봐요.

---

## 3. 뒤로 미룬 것

사람이 직접 쓰거나 큰 서버로 쓸 때 필요한 것들이에요. 위 묶음이 끝난 뒤에 해요.

- **사람용 화면과 로그인**: 한글 입력기(한영 키, 두벌식 조합. 한글 화면은 37단계에서 했어요), 결합 문자 그리기, 시리얼 콘솔 따로 로그인, Alt+F2 같은 터미널 여러 개, `who`·`last`, 그래픽 모드, 마우스, USB 키보드
- **CPU 여러 개에서 더 빠르게**: 페이지 폴트·fork/exec·파일 시스템을 BKL 밖으로, EPOLLEXCLUSIVE, RFS/aRFS, fork 뒤 `MAP_SHARED` 익명 메모리 나눠 쓰기. 작은 VM에서 먼저 잘 돌게 한 뒤에 해요.
- **IOAPIC**: 나머지 장치 인터럽트를 여러 CPU로
- **진짜 PC에서 켜기**: NVMe, ACPI 전체(AML 해석기)
- **네트워크**: TCP 강화(혼잡 제어, 순서가 바뀐 조각 다시 맞추기, TIME_WAIT), 이름 풀이 다듬기(`nslookup localhost`가 아직 안 돼요)
- **파일 시스템**: 저널, ext2 읽기
- **메모리**: 스왑, 메모리 cgroup
- **보안**: SMAP(먼저 copy_from_user 같은 통로 만들기)
- **업데이트**: 커널 업데이트(패키지는 10단계부터 서명된 업데이트가 돼요)

---

## 4. 영역별 상태표

표시: **[숫자]** = 그 단계에서 한 것, **[일부]** = 시작은 했지만 남은 게 있음, 표시 없음 = 앞으로 할 것.

### 에이전트 기능
| 항목 | 왜 필요한가 | 상태 |
|---|---|---|
| KVM·Firecracker 부팅 | 에이전트 샌드박스는 microVM에서 돌아요 | **[22][23][24][25][일부]** PVH 진입, virtio-mmio, MP 표, RTC 없이, 시리얼 콘솔, virtio-blk, ACPI 없는 poweroff(Firecracker와 같은 방식), PIT·PIC 없이(Cloud Hypervisor와 같은 방식). QEMU `microvm`에서 네트워크와 디스크까지 됨. KVM과 진짜 Firecracker·Cloud Hypervisor에서는 아직 안 켜 봄 |
| 부팅 시간 측정 | 샌드박스는 빨리 켜져야 해요 | **[22]** 커널이 TSC로 재서 `[boot]` 줄로 알림, `tools/boot_time.py`, 자동 테스트의 예산 검사. KVM 숫자는 앞으로 |
| 커널 기록(JSON) | 에이전트가 무엇을 했는지 나중에 확인 | **[30]** 실행·파일 바꾸기·네트워크를 JSON 한 줄씩, `/proc/audit`와 두 번째 시리얼 포트로. 끌 수 없음. 이미 열린 파일에 쓰는 내용과 vsock으로 내보내기는 앞으로 |
| 프로세스별 권한 정책 | 에이전트가 건드릴 범위 제한 | **[19][20][38]** 사용자와 파일 권한. **[38]** 정책 파일(`read`·`write`·`exec` 경로, `connect`·`listen`·`dns`), 커널이 지키고 뗄 수 없음, 쌓으면 좁아짐, setuid 끄기, 관리 일 막기, 세션 밖 시그널 막기, 새 실행 메모리 막기, DNS 답으로 이름 규칙 지키기, `sandbox` 명령, 막은 일은 감사 기록에. 경로 대신 아이노드로 지키기, 정책마다 자원 한도는 앞으로 |
| 명령 단위 되돌리기 | 잘못한 명령 취소 | 앞으로(50단계, 브랜치 `stage50-undo`에 있음) |
| 서명된 프로그램만 실행 | 에이전트가 이상한 도구를 깔지 못하게 | **[10][38][일부]** 설치는 서명 확인. **[38]** 정책의 `exec` 규칙으로 실행할 곳을 정할 수 있음. 서명으로 실행 제한은 앞으로(51단계) |
| 호스트 SDK(vsock) | 바깥에서 명령 주고 결과 받기 | 앞으로(53단계, 브랜치 `stage53-host-sdk`에 있음) |

### 하드웨어와 가상 머신
| 항목 | 왜 필요한가 | 상태 |
|---|---|---|
| CPU 여러 개(SMP) | 서버 CPU는 여러 개예요 | **[14][23]** ACPI MADT로 CPU 찾기(23단계부터 ACPI가 없으면 MP 표), AP 깨우기, CPU별 스케줄링, TLB 맞추기 |
| 로컬 APIC 타이머, IPI | CPU마다 시간 나누기, CPU끼리 부르기 | **[14][25]** 25단계부터 PIT이 없으면 0번 CPU의 100 Hz 시계도 로컬 APIC 타이머. 빠르기는 kvmclock, 하이퍼바이저 CPUID, RTC 1024 Hz, CPUID 0x15 순으로 재요 |
| IOAPIC, MSI-X | 장치 인터럽트를 여러 CPU로 | **[18][25][일부]** virtio-net은 MSI-X. 25단계부터 PIT이 없는 기계에서는 I/O APIC(ISA 바꿔 끼우기 칸 읽음). PIT이 있는 PC는 아직 PIC, 장치 인터럽트는 0번 CPU만 |
| virtio-net | 클라우드 VM의 기본 네트워크 | **[18][23]** 1.0 modern PCI, 여러 대기열, MSI-X, EVENT_IDX, 기본 카드. 23단계부터 virtio-mmio(버전 2, 대기열 한 짝, IRQ 선 하나)도 |
| virtio-blk | 클라우드 VM의 빠른 디스크 | **[24][일부]** PCI와 virtio-mmio, 읽기·쓰기·FLUSH. 한 번에 요청 하나, 폴링. 루트 파일 시스템은 아직 램디스크 |
| NVMe | 요즘 클라우드 디스크 | 앞으로 |
| 전원 끄기, 재부팅 | 서버를 원격으로 끄고 켜기 | **[19][24][25][일부]** `poweroff`, `reboot`, `shutdown -h now`. 24단계부터 ACPI 없는 microVM은 i8042 리셋, 25단계부터 FADT를 읽어 S5(PM1a 또는 축소 하드웨어의 잠자기 레지스터, `_S5_` 값은 DSDT에서). AML은 해석하지 않아요 |
| 시리얼 콘솔 | 화면 없는 서버 관리 | **[23][일부]** 23단계부터 시리얼 입력(IRQ 4)이 키보드와 같은 tty로 들어가서, 화면과 같은 로그인 화면을 써요. 따로 된 로그인은 앞으로 |

### 커널
| 항목 | 왜 필요한가 | 상태 |
|---|---|---|
| 잠금 나누기 | 여러 CPU가 같은 데이터를 고칠 때 깨지지 않고 빠르게 | **[15][16][17][18][일부]** 네트워크, 파이프, epoll, poll/select, 타이머, 스케줄러가 BKL 밖에서 돌아요. CPU별 실행 대기열, 연결별 TCP 락, 대기열별 받기([LOCKING.md](LOCKING.md)). 페이지 폴트, fork/exec, 파일 시스템, 화면은 아직 BKL 아래 |
| 터미널(termios) | vi, less, top 같은 화면 프로그램 | **[19]** raw/cooked 모드, 창 크기(TIOCGWINSZ), 작업 제어 |
| 가상 터미널(pty) | SSH, screen, script, sudo | **[20]** `/dev/ptmx`, `/dev/pts/N`(64개), 제어 터미널과 세션, 행업(SIGHUP, EIO). **[21]** SSH 로그인마다 하나씩 |
| 파일 시스템 | 크고 많은 파일, 정전에도 안전 | **[5][19][32][일부]** MyFS 버전 2: 4 KiB 블록, 파일 하나 4 GiB, 255바이트 이름, 권한과 시각, 링크, 블록 캐시. **[32]** 디스크 루트(`root=/dev/vda`), `mount`·`umount`(tmpfs, bind, remount ro, 디스크 여러 개), `/proc/mounts`·`mountinfo`. 저널, ext4, 마운트 네임스페이스는 앞으로 |
| 페이지 캐시 | 디스크 읽기를 메모리에 기억 | **[32][일부]** 블록 캐시가 메모리에 맞춰 커지고(최대 64 MiB) 이어진 블록 32개를 미리 읽어요. 파일 단위 페이지 캐시와 디스크 파일 `mmap` 공유는 앞으로 |
| 사용자와 권한 | 서비스마다 다른 사용자로 돌려 피해를 줄여요 | **[19][일부]** `/etc/passwd`, `/etc/group`, 파일 주인과 권한 검사, `chmod`, `chown` **[20]** 로그인 화면, SHA-512 비밀번호, setuid, `su`, `sudo`, wheel 그룹. **[38]** 서비스마다 다른 사용자(web·www·https는 `www-data`, svd의 `user=`), `kill`과 `/proc/<pid>/fd`의 사용자 검사 |
| /proc, /dev, /sys | `ps`, `top`, `free` 같은 도구, CPU·장치를 찾는 프로그램 | **[19]** `/proc`, `/dev` **[36]** `/sys`(CPU, 네트워크 카드와 통계, 디스크, 시계 칩, 읽기 전용), `/dev/rtc0`과 `hwclock`. `/sys/devices` 장치 나무·`/sys/bus`·cgroup·uevent는 앞으로 |
| epoll | nginx 같은 서버 프로그램 | **[14]** |
| AF_UNIX 소켓 | 프로그램끼리 통신 | **[20]** stream/dgram/seqpacket, `socketpair`, 경로·추상 이름, `SCM_RIGHTS`, `SO_PEERCRED`, `/dev/log` |
| 동적 링크(ld.so) | 배포판 프로그램 대부분 | **[26][일부]** musl 로더(`/lib/ld-musl-x86_64.so.1`), 공유 라이브러리, `dlopen`, `ldd`. glibc 로더와 라이브러리 페이지 나눠 쓰기는 앞으로 |
| 공유 메모리 | Python `multiprocessing`, 세마포어, `shm_open` | **[27][34][일부]** 익명·램디스크 파일 `MAP_SHARED`, fork 뒤에도 같은 페이지, 물리 주소로 찾는 futex, `/dev/shm`. **[34]** `memfd_create`, System V IPC(`shmget`·`semop`·`msgsnd` 무리, `ipcs`·`ipcrm`, `/proc/sysvipc`). `/disk` 파일은 페이지 캐시와 함께 앞으로 |
| eventfd | 이벤트 루프를 쓰는 프로그램 | **[28]** 숫자 세기·세마포어 모드, `EFD_NONBLOCK`, `poll`·`epoll`, `/proc/self/fd`에 `anon_inode:[eventfd]`. 21단계에 만든 curl은 아직 파이프를 써요 |
| timerfd, signalfd, inotify | Node.js(libuv), 파일 감시, 데몬 | **[34][일부]** `timerfd`(5가지 시계, 절대 시각, 반복), `signalfd`, `inotify`(만들기·바꾸기·닫기·옮기기·지우기, 같은 쿠키, `IN_IGNORED`). `IN_ACCESS`·`IN_OPEN`·`fanotify`는 앞으로 |
| 그 밖의 시스템 호출 | 프로그램을 고치지 않고 옮기기 | **[34]** `waitid`, `preadv`·`pwritev`(2), `copy_file_range`, `close_range`, `sched_*`(실시간 정책은 `EPERM`), `mlock` 무리 |
| TCP 강화 | 느린 회선과 많은 접속 | 앞으로 |
| IPv6 | 요즘 클라우드 | **[35][일부]** 링크 로컬·SLAAC 주소(명령줄 `ipv6=`로 고정도), 이웃 찾기, ICMPv6(`ping6`), TCP·UDP `AF_INET6`, `::`에 묶으면 IPv4도(매핑 주소), `IPV6_V6ONLY`, `/proc/net/if_inet6`·`tcp6`, `ip -6`. DAD·MLD·조각·DHCPv6는 앞으로 |
| OOM, 스왑 | 오래 돌아도 멈추지 않게 | **[33][일부]** 메모리가 모자라면 가장 많이 쓰는 프로세스를 끝내요(`oom_score_adj`, `dmesg`·감사 기록). `setrlimit`·`prlimit64`로 주소 공간·파일 수·파일 크기·CPU 시간·프로세스 수 한도, `/proc/<pid>/limits`. **[40]** 커널 몫 4 MiB를 남겨 두고, 램디스크(`/tmp`)는 RAM 절반까지. 스왑과 메모리 cgroup은 앞으로 |
| 시계 + NTP | 로그 시각, TLS 인증서 확인 | **[11][23][29][36][41]** RTC, 23단계부터 RTC가 없으면 명령줄 `ferrox.time=`. 21단계부터 curl이 인증서 날짜를 이 시계로 확인해요. 29단계부터 `ferrox.ntp=`로 부팅 때 `sntp -s`와 `ntpd`, `adjtimex`·`clock_adjtime`, KVM이면 kvmclock 벽시계(시험 못 함). 36단계부터 `/dev/rtc0`으로 `hwclock`이 시계 칩을 읽고 써요. 41단계부터 시간대 자료(`/usr/share/zoneinfo`, 전체판)와 `/etc/localtime`, 명령줄 `ferrox.tz=`. 천천히 밀기(slew)는 없어요 |

### 사용자 공간과 운영
| 항목 | 왜 필요한가 | 상태 |
|---|---|---|
| 셸과 기본 명령어 | 리눅스처럼 쓰기 | **[19]** busybox ash(기록, 화살표, Tab, 작업 제어, 따옴표, `2>`, `&&`)와 약 400개 명령 **[20]** 진짜 bash 5.3, nano, man, sudo **[28]** GNU coreutils 9.7(98개 명령). GNU grep·sed·findutils·tar는 앞으로 |
| init와 서비스 관리 | 서비스를 켜고, 죽으면 다시 살리기 | **[14]** `svd`와 `svc` **[41]** 부팅 때 `syslogd`·`klogd`·`crond`, crontab(`/var/spool/cron/crontabs`) |
| 로그 | 문제를 나중에 찾기 | **[14][19][41]** `/var/log/이름.log`(크면 돌려 쓰기), 커널 기록 `dmesg`. **[41]** `syslogd`가 `logger`·`crond`·커널 기록(`klogd`)을 `/var/log/messages`에(1 MiB에서 돌려 써요). 램디스크라 재부팅하면 사라져요 |
| 패키지와 업데이트 | 보안 수정 받기 | **[9][10][39][일부]** 서명된 패키지(39단계부터 핵심판의 큰 프로그램 9개). 알파인 `apk`로 알파인 패키지 깔기는 43단계, 커널 업데이트는 앞으로 |
| 이미지 크기 | VM을 많이 켤 때의 비용 | **[39]** 핵심판(램디스크 2.53 MB, 커널과 압축 2.12 MB)과 전체판(압축 18.37 MB), 핵심판용 큰 프로그램 패키지 9개, `tools/size_report.py`. **[40]** 켤 때 쓰는 메모리 약 5.5 MiB, 핵심판 48 MB·전체판 128 MB에서 켜짐. **[42]** 배포 파일(`tools/mkdist.py`): release 커널 1.49 MB, xz 램디스크(핵심판 1.07 MB, 전체판 17.96 MB), 핵심판 ISO 3.60 MB·전체판 20.62 MB |
| 원격 접속(SSH) | 서버 관리의 기본 | **[21]** dropbear 2026.95 서버(22번 포트, 호스트에서는 5522)와 `ssh`/`dbclient`, `scp`, SFTP(OpenSSH sftp-server), 비밀번호와 공개 키 로그인, 호스트 키는 처음 켤 때 `/disk/etc/dropbear`에 |
| TLS | HTTPS 서버, 인증서 확인 | **[21]** mbedTLS 3.6.7로 만든 `tlsd`(443번 포트, 호스트에서는 5543, 자체 서명 인증서는 `/disk/etc/ssl`), curl 8.23과 모질라 루트 인증서 112개. **[31]** OpenSSL 3.5.5로 Python `ssl`, git https, pip 24.0, `openssl` 명령 |
| 한글 화면 | 한국어 파일 이름과 글 보기 | **[37][일부]** UTF-8 콘솔, GNU Unifont 15.1.01(약 6만 자), 넓은 글자 두 칸(musl `wcwidth`와 같은 표), 첫가끝 자모 합치기, `iutf8`, `LANG=C.UTF-8`, `/proc/console`. **[42]** 커널 안에는 한글·라틴 글꼴(15,249자)만, 전체판은 켤 때 램디스크의 전체 글꼴을 읽어요(핵심판·디스크 루트는 한자·가나가 U+FFFD). 키보드 한글 입력(IME)과 다른 결합 문자는 앞으로 |

---

## 5. 이 프로젝트의 강점 (살릴 것)

1. **러스트로 만든 커널**: 버퍼 넘침, 해제한 메모리 쓰기 같은 C 커널의 흔한 보안 구멍이 언어 차원에서 대부분 막혀요.
   `unsafe`는 하드웨어를 직접 만지는 곳에만 있어요.
2. **작고 다 읽을 수 있는 코드**: 커널 전체가 약 28,700줄이에요. 리눅스는 수천만 줄이에요. 서버에 무엇이 도는지 한 사람이 다 확인할 수 있어요.
3. **서명된 패키지**(10단계): Ed25519 서명, 되돌리기 공격 막기. 서버에 깔리는 것은 모두 서명을 확인해요.
4. **리눅스 프로그램 그대로**(11~13, 19~21단계): musl로 정적 링크한 리눅스 프로그램(busybox, bash, nano, sudo, dropbear, curl, Lua, pigz)이 고치지 않고 돌아요.
   새 OS가 흔히 겪는 "쓸 프로그램이 없다" 문제를 피해요.
5. **보안 하드닝**(14단계): W^X 강제(쓰기와 실행을 함께 달라고 하면 거절해요. 리눅스는 기본으로 허락해요), NX, SMEP, UMIP, ASLR.
6. **자동 시험**: 부팅부터 패키지, 네트워크, 스레드, 명령어까지 BIOS와 UEFI, CPU 4개와 1개에서 매번 자동으로 시험해요.
7. **에이전트 OS에 맞는 이유**: 작은 커널은 빨리 켜지고 검토하기 쉬워요. W^X와 서명된 패키지는 에이전트가 이상한 코드를 돌리기 어렵게 해요. 리눅스 프로그램 호환 덕분에 에이전트가 평소 쓰는 도구를 그대로 써요.
