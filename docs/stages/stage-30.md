[← 단계 목록](README.md) · [29단계 →](stage-29.md)

# 30단계: 커널이 남기는 기록

[로드맵](../ROADMAP.md) C8을 했어요. 에이전트에게 VM을 맡기면, 나중에 "무엇을 실행했고, 어떤 파일을 바꿨고, 어디에 접속했나"를 확인할 수 있어야 해요. 이제 커널이 그 셋을 JSON 한 줄씩 직접 적어요. 끄는 방법은 만들지 않았어요. root여도 못 꺼요. VM에 두 번째 시리얼 포트(COM2)가 있으면 같은 줄이 그때그때 VM 바깥으로 나가요.

```
$ cd /tmp && echo x > a30.txt && mv a30.txt b30.txt
$ tail -n 3 /proc/audit
{"seq":71,"t":1797458268.263093,"pid":7,"ppid":0,"uid":0,"comm":"sh","ev":"open","path":"/tmp/a30.txt","flags":"wct","ret":3}
{"seq":72,"t":1797458268.279999,"pid":43,"ppid":7,"uid":0,"comm":"sh","ev":"exec","path":"/bin/mv","argv":["mv","a30.txt","b30.txt"],"ret":0}
{"seq":73,"t":1797458268.283412,"pid":43,"ppid":7,"uid":0,"comm":"mv","ev":"rename","path":"/tmp/a30.txt","to":"/tmp/b30.txt","ret":0}
```

호스트에서는 이렇게 받아요(QEMU 실행기).

```
$ MYOS_AUDIT=audit.jsonl cargo run -- microvm
$ head -n 2 audit.jsonl
{"seq":0,"t":1797458185.000000,"ev":"boot","release":"30.0-ferrox","com2":true}
{"seq":1,"t":1797458185.199781,"pid":0,"ppid":0,"uid":0,"comm":"kernel","ev":"spawn","child":6,"path":"/bin/svd","argv":["/bin/svd"],"ret":0}
```

## 30단계에서 한 것

### 기록 한 줄 (`kernel/src/audit.rs`)

- 모든 줄에 `seq`(0부터 빠짐없이 1씩), `t`(벽시계, 마이크로초), `pid`, `ppid`, `uid`(다르면 `euid`도), `comm`(프로그램 이름), `ev`(무슨 일), `ret`(결과)가 있어요. 문자열은 JSON 규칙대로 바꿔 넣어요(`"`, `\`, 제어 문자).
- 적는 일(`ev`)

| 묶음 | `ev` | 더 적는 것 |
|---|---|---|
| 실행 | `exec`, `spawn`(새 프로세스를 만들어 실행, `child`에 새 pid) | `path`(절대 경로), `argv`(인자 하나 512바이트, 모두 2 KiB까지. 넘으면 `"cut":true`) |
| 파일 | `open`(쓰기·만들기·비우기로 열 때만), `mkdir`, `mknod`, `unlink`, `rmdir`, `rename`, `link`, `symlink`, `chmod`, `chown`, `truncate`, `format`(디스크 지우기) | `path`, 그리고 `flags`(`w` `c` `t` `a`), `to`, `target`, `mode`, `owner`·`group`, `size` |
| 네트워크 | `connect`, `bind`, `listen`, `accept`, `sendto` | `proto`(`tcp` `udp` `icmp` `unix`), `addr`(`1.2.3.4:80`, `unix:/경로`), listen은 `port` |

- 성공한 호출과, 권한 때문에 거절된 호출(`EACCES`, `EPERM`, 논블로킹 connect의 `EINPROGRESS`)만 적어요. "그런 파일 없음" 같은 실패는 너무 많아서 적지 않아요.
- `/dev`, `/proc`, `/sys` 아래 파일은 적지 않아요. 터미널 열기와 `/dev/null`로 버리기가 명령마다 나와서요.
- `sendto`는 그 소켓에서 상대 주소가 바뀔 때만 적어요. DNS 질문이나 `ntpd`의 패킷을 하나하나 적지 않으려고요. 넷링크(`ip`, `ifconfig`가 커널에 묻는 통로)와 같은 VM 안의 AF_UNIX `accept`는 적지 않아요.

### 어디서 적나요

- 실행: `process::exec`와 `process::spawn` 한 곳. 리눅스 `execve`·`execveat`, Ferrox 자체 호출(`exec`, `spawn`), 커널이 띄우는 `svd`와 로그인이 모두 여기를 지나요.
- 파일과 네트워크: 시스템 호출 입구 두 곳(`linux.rs`의 `linux_dispatch`, `syscall.rs`의 `dispatch`). 호출 전에 경로와 주소를 풀어 두고(지우기·이름 바꾸기는 뒤에 경로가 사라져요), 호출이 끝나면 결과와 함께 적어요. Ferrox 자체 호출(파일 열기, `mkdir`, `remove`, `format`, `tcp_connect`, `udp_bind`, `udp_send`, `ping`)도 같이 적어서, 리눅스 호출 대신 그쪽으로 돌아가도 빠지지 않아요.
- 사용자 프로그램은 커널 안을 건너뛸 수 없으니 기록도 못 건너뛰어요.

### 어디로 가나요

- 커널 안 고리 버퍼(256 KiB). `/proc/audit`(root만 읽기, `-r--------`)로 읽어요. 넘치면 오래된 줄부터 버리고 그 수를 세요. `/proc/audit_status`에 적은 줄, 남은 줄, 버린 줄, COM2로 보낸 바이트가 있어요.
- 두 번째 시리얼 포트(COM2, `0x2f8`). 커널이 켜질 때 있는지 보고(스크래치 레지스터), 있으면 줄마다 바로 보내요. 보낼 자리가 날 때까지 기다려서 보내니 버리는 줄이 없어요. 줄 순서는 `seq` 순서와 같아요.
- QEMU 실행기는 `MYOS_AUDIT=파일`이면 COM2를 붙여(`-device isa-serial,iobase=0x2f8`) 그 파일로 받아요. 어디로 보낼지는 VM을 켜는 쪽(호스트)이 정해요.

### 끌 수 없어요

- 끄는 시스템 호출, 설정 파일, 명령줄 옵션이 없어요. `/proc/audit`에 쓰기와 `chmod`는 root도 실패해요(시험으로 확인).
- 사용자 프로그램은 COM2 포트에 닿을 수 없어서(`/dev/ttyS1`도, `iopl`도 없어요) 가짜 줄을 섞을 수도 없어요.

### 덤으로 고친 것: GNU `mv`

- 28단계에 넣은 GNU `mv`가 `Bad file descriptor`로 실패하고 있었어요. `mv`는 `renameat2`를 `syscall()`로 부르는데, 이때 `AT_FDCWD`(-100)가 위쪽 32비트가 0인 채로 와서 커널이 없는 파일 번호로 봤어요. 리눅스처럼 `*at` 호출의 디렉터리 번호를 32비트 정수로 읽게 고쳤어요(`openat`, `renameat2`, `linkat`, `fchmodat` 등 26곳).

### 덤으로 고친 것: ACPI 켠 microvm에서 CPU 하나만 찾기

- 이번 단계에서 initrd가 1,432바이트 커지자, ACPI 표를 준 QEMU microvm(`MYOS_LEGACY=off MYOS_ACPI=on`, Cloud Hypervisor 흉내)에서 커널이 MADT를 못 읽고 CPU 하나로 돌았어요. 시험 키로 빌드한 이미지에서는 매번 그랬어요.
- 원인: 펌웨어가 ACPI 표를 RAM 맨 위(이번에는 `0x1ffffe50`부터)에 쓰고, QEMU가 initrd를 RAM 맨 위 4 KiB 경계에 붙여 올려요. initrd 끝이 맨 위에서 432바이트 안으로 들어오면 FADT·MADT를 덮어요. 29단계 initrd는 맨 위에서 1,680바이트 앞에서 끝나서 괜찮았어요.
- 고침: `build.rs`가 initrd 끝에 0을 붙여 맨 위에 2 KiB 넘게 남도록 크기를 맞춰요(붙는 0은 4 KiB보다 적어요). 커널은 항목 수만큼만 읽어서 끝의 0을 보지 않아요. 진짜 Firecracker·Cloud Hypervisor는 initrd를 다른 곳에 올리지만, KVM이 없어 확인하지 못했어요.

### 그 밖에

- `uname -r`은 `30.0-ferrox`, 상태 줄은 `Ferrox stage 30`이에요. `man ferrox`에 AUDIT LOG 절을 더했어요.

## 30단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 기록 버퍼, JSON, COM2 | `kernel/src/audit.rs` | `tail /proc/audit`, `cat /proc/audit_status` |
| 실행 기록 | `kernel/src/process.rs` | `grep '"ev":"exec"' /proc/audit` |
| 파일·네트워크 기록 | `kernel/src/linux.rs`, `kernel/src/syscall.rs`, `kernel/src/socket.rs` | `tail /proc/audit` |
| `/proc/audit`, `/proc/audit_status` | `kernel/src/procfs.rs` | `ls -l /proc/audit` |
| `*at` 호출의 디렉터리 번호 | `kernel/src/linux.rs` | `mv a b` |
| initrd 끝 맞춤 | `build.rs` | ACPI 켠 microvm에서 `nproc` |
| QEMU에 COM2 붙이기 | `src/main.rs` (`MYOS_AUDIT`) | `MYOS_AUDIT=a.jsonl cargo run -- microvm` |
| 시험 | `tools/run_tests.py` (`stage30_main`, `stage30_tests`) | `python3 tools/run_tests.py` |

## 잰 숫자

QEMU TCG(KVM 없음), CPU 2개.

부팅해서 로그인 화면까지 커널이 적은 줄은 69줄(10,089바이트)이었어요. 부팅 시간은 29단계와 차이가 잡히지 않았어요(`tools/boot_time.py microvm pvh -n 2`, 29단계·30단계·30단계+COM2를 번갈아 2번).

| | 29단계 | 30단계 | 30단계 + COM2 |
|---|---|---|---|
| microvm 로그인까지 | 0.608 / 0.618초 | 0.637 / 0.610초 | 0.623 / 0.647초 |
| microvm 커널 시간 | 548.3 / 541.5 ms | 567.7 / 552.6 ms | 556.6 / 558.2 ms |
| pvh 로그인까지 | 0.880 / 0.850초 | 0.868 / 0.856초 | 0.841 / 0.864초 |
| 메모리 | 193.7 MiB | 193.7 MiB | 193.7 MiB |

기록이 많은 일에는 값이 있어요. microvm에서 셸이 파일을 2000번 쓰기로 연 시간(`: > /tmp/a`를 2000번, 한 번에 한 줄)이에요.

| | 걸린 시간(여러 번) |
|---|---|
| 29단계 | 0.18, 0.22, 0.25, 0.19, 0.19, 0.19, 0.18, 0.19, 0.18, 0.19초 |
| 30단계(버퍼만) | 0.27, 0.24, 0.25, 0.25, 0.23, 0.25초 |
| 30단계 + COM2를 호스트 파일로 | 1.24, 1.39, 1.27, 1.09, 1.18, 1.21초 |

줄 하나에 버퍼만이면 약 0.03 ms, COM2로 내보내면 약 0.5 ms가 더 들어요. TCG에서는 시리얼에 1바이트 쓸 때마다 QEMU가 일을 해서 그래요. 상태를 16바이트마다 한 번만 읽게 바꿔 봤지만 거의 그대로였어요(바꾸기 전 0.99~1.60초). 프로그램 200번 실행(`/bin/true`)은 29단계 2.34~2.59초, 30단계 2.40~3.24초, COM2를 붙여 2.40~3.05초로 섞여 있어서 차이를 말할 수 없어요.

initrd는 30,923,119 → 30,924,551바이트(README와 man 문서), 끝 맞춤 0을 붙여 30,924,801바이트예요(시험 키로 빌드).

## 시험

시험 9개를 더해서 308개가 됐어요.

- `/proc/audit_status`가 줄을 세고, `/proc/audit`는 root만 읽어요(COM2 없는 기계).
- `/bin/true audit-probe-30 'two words'`가 경로와 인자 그대로 `exec` 한 줄로 남아요.
- 파일 쓰기로 열기, `mv`, `chmod 600`, `rm`, `mkdir`, `rmdir`이 `open`, `rename`, `chmod`, `unlink`, `mkdir`, `rmdir`으로 남아요.
- `wget http://127.0.0.1:8081/`이 `wget`의 `connect`와 `httpd`의 `accept`(상대 주소)로 남아요.
- 일반 사용자가 `/etc`에 쓰려다 거절된 것도 `uid 1000`, `ret -13`으로 남고, 일반 사용자는 `/proc/audit`를 못 읽어요.
- root가 `/proc/audit`에 쓰거나 `chmod`해도 실패하고, 기록은 계속 늘어요.
- 마지막 150줄이 모두 JSON으로 읽히고 `seq`가 빠짐없이 이어져요.
- `MYOS_AUDIT`로 켠 microvm: 호스트 파일이 `boot` 줄로 시작하고, `seq`가 0부터 빠짐없고, 방금 친 명령이 있어요.
- 파일 열기 2500번으로 버퍼를 넘치게 하면: 버린 줄 수를 세고, 버퍼의 첫 줄 번호가 버린 수와 같고, 호스트 파일에는 한 줄도 빠지지 않았어요.

전체 시험(한 번에 267개를 돌려요): pvh 267/267, uefi 267/267, bios 266/267 → 다시 267/267. bios 첫 실패는 예전부터 TCG에서 가끔 실패하는 스케줄러 공평성(`csched`) 시험이었어요. initrd 끝 맞춤 전에는 세 방식 모두 ACPI 시험 2개가 실패해서 265/267이었어요.

## 아직 안 되는 것

- 이미 열린 파일에 쓰는 것(`write`)은 하나하나 적지 않아요. 쓰려고 연 것(`open`)만 적어요. `utimensat`(`touch`로 시각만 바꾸기)도 적지 않아요.
- `sendmsg`로 주소를 붙여 보내는 UDP는 적지 않아요.
- Firecracker에는 시리얼 포트가 하나뿐이라 COM2가 없어요. 그때는 VM 안 버퍼에만 남아요. VM 바깥으로 빠르게 보내는 길은 D단계의 vsock에서 만들어요.
- 기록은 VM 안에서 서명하지 않아요. 바깥으로 나간 줄은 호스트가 지켜야 해요.
