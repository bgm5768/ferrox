[← 단계 목록](README.md) · [41단계 →](stage-41.md)

# 50단계: 명령 단위 되돌리기

[로드맵](../ROADMAP.md)의 C 묶음에서 에이전트 OS의 가장 큰 약속 하나를 먼저 만들었어요. **일을 맡겼다가 실수하면, 그 명령 하나만 취소해요.** 커널이 명령마다 "바뀌기 전에 어땠나"를 붙잡아 두고, `undo` 한 번에 모두 제자리로 돌려놓아요. 가상 머신 통째 스냅샷과 달리 그 사이에 다른 프로그램이 한 일은 그대로 남아요.

```
root@ferrox:~# rm -rf project
root@ferrox:~# ls project
ls: project: No such file or directory

# take it back
root@ferrox:~# undo
undid command 8: rm -rf project
  5 names restored
    restored  /root/project/docs/notes.txt
    restored  /root/project/docs
    restored  /root/project/data.txt
    restored  /root/project/app.py
    restored  /root/project
root@ferrox:~# ls -R project
project:
app.py    data.txt  docs

project/docs:
notes.txt
root@ferrox:~# sha256sum project/*.* project/docs/*
b80792336156c7b0f7fe02eeef24610d2d52a10d1810397744471d1dc5738180  project/app.py
23f90f8b2c3a4b5f3b5e156339994afd5c2718b378aca6f0e17111f80a70d4ec  project/data.txt
86bb148f5efa8cf0adcb109d9b33fcc64cac65c26dbddc910e655dee05ad3bde  project/docs/notes.txt
```

컴퓨터에 QEMU가 있으면 `python3 tools/undo_demo.py` 한 줄로 위 장면을 직접 볼 수 있어요. OS 안에서는 `undo demo`예요.

## 쓰는 법

| 명령 | 하는 일 |
|---|---|
| `undo` | 이 셸의 마지막 명령을 되돌려요. 또 치면 그 앞 명령 |
| `undo list`, `undo show 번호` | 기록한 명령들, 명령 하나가 바꾼 것 모두 |
| `undo -p 번호` | 무엇이 바뀔지 보기만 해요 |
| `undo 번호`, `undo to 번호` | 그 명령만, 또는 그 명령부터 뒤로 모두 |
| `undo -s 번호` | 나중에 다른 누가 바꾼 파일은 빼고 되돌려요 |
| `undo -k 번호` | 아직 도는 프로세스를 끝내고 되돌려요 |
| `undo redo` | 되돌린 것을 다시 해요 |
| `undo run -- 명령` | 명령과 그 자식 전부를 명령 하나로 기록해요(봉해요) |
| `undo each -- 에이전트` | 에이전트가 띄우는 프로그램마다 명령 하나(봉해요) |
| `undo status`, `undo limit`, `undo forget` | 쓰는 자리 보기, 한도 바꾸기, 기록 버리기(root만) |

로그인 셸은 스스로 기록해요. 프롬프트에 친 줄 하나가 명령 하나예요(파이프라인이든 `;`로 이었든). 끄려면 `/etc/ferrox/undo.conf`에 `login=off`를 적어요.

## 50단계에서 한 것

### 무엇을 적나: 한 일이 아니라 바뀌기 전 상태 (`kernel/src/undo.rs`)

- 명령이 무언가를 **처음** 건드릴 때만 적어요. 이름은 (디렉터리, 이름) → 전에 가리키던 아이노드, 내용은 덮이거나 잘려 나간 블록만, 그리고 권한·주인·시각이에요.
- 지운 파일은 복사하지 않아요. 리눅스의 "지웠지만 아직 열려 있는 파일"과 같은 방법으로 커널이 열어 둔 셈 쳐요. 그래서 큰 폴더의 `rm -rf`도 기록하는 값이 거의 없어요.
- 되돌리기는 적어 둔 것과 지금 것을 **맞바꾸는** 일이에요. 그래서 한 번 더 맞바꾸면 `redo`예요. 도중에 안 되면(자리 없음) 한 일을 거꾸로 돌려놓아서 반만 되돌아간 모습은 남지 않아요.
- 만들기, 고치기, 지우기, 이름 바꾸기, 옮기기, 하드 링크, 심볼릭 링크, 파이프, `chmod`·`chown`·`touch`, `mmap`으로 쓴 것까지 다뤄요. 램디스크 루트, 디스크 루트(32단계), `/disk`, `/tmp` 모두 돼요.

### 파일 시스템 부품 (`kernel/src/fs/undo.rs`, `kernel/src/diskfs/undo.rs`)

- 디스크(MyFS)에서는 옛 블록을 이름 없는 "그림자 아이노드"에 매달아요. 자르기와 맞바꾸기는 복사 없이 블록 번호만 옮겨요. `> 큰파일`은 크기와 상관없이 아이노드 쓰기 몇 번이에요.
- 갑자기 꺼지면 그림자는 링크 수 0인 고아라서 다음 마운트가 비워요. 디스크 모양(버전 2)은 그대로예요.

### 명령이란, 그리고 나갈 수 없는 기록

- 기록은 프로세스 자격에 붙어서 fork·exec·`setsid`·`su`·`sudo`가 물려받고, 뗄 수 없어요(38단계 정책과 같은 방식이에요).
- `undo run`과 `undo each`는 **봉해요**. 그 안에서는 root여도 기록을 버리거나, 한도를 바꾸거나, 끄거나, 다시 켜거나, 디스크를 내리거나 포맷하지 못해요(`EPERM`).
- 남의 `/proc/<pid>/undo`에는 root도 부탁을 못 써요. 보통 사용자는 자기 명령만 보고, 지금 그 자리에 쓸 수 있을 때만 되돌려요. 38단계 정책 안에서는 정책이 쓰기를 허락하는 경로만 되돌려요.
- 기록하는 셸 안에서 `bash`나 `su`를 띄워도 친 줄마다 명령 하나예요. 스크립트나 파이썬처럼 바꾼 명령 **안에서** 부른 `undo`는 거절해요. 무엇을 되돌릴지 짐작하지 않으려고요.
- 기록하지 않는 곳(`ssh 호스트 undo`)에서 번호 없이 부르면 `undo run`·`undo each`로 돌린 것이나 끝난 셸의 것 가운데 마지막이에요. 다른 터미널에서 지금 쓰는 셸의 명령은 번호를 대야 되돌려요.

### 남의 일을 지우지 않기

- 명령 A가 건드린 파일을 뒤에 다른 명령이나 기록 밖 프로그램이 또 바꾸면 그 칸에 표시가 남아요. 그러면 `undo A`는 어느 파일을 누가 바꿨는지 말하고 거절해요. 나중 명령을 먼저 되돌리면 표시가 지워져요.
- 지금 다른 파일 시스템이 붙어 있는 디렉터리는 떼지 않아요.

### 되돌릴 수 없는 것도 적기

- 네트워크 접속과 보내기, 명령 밖 프로세스에 보낸 시그널, 마운트, 시계·호스트 이름 바꾸기, 유닉스 소켓으로 서비스에 부탁한 일을 명령마다 적고, 되돌릴 때 "되돌릴 수 없어요"로 보여 줘요.

```
root@ferrox:~# undo run -- sh -c 'echo draft > /tmp/mail; wget -q -O /tmp/page http://10.0.2.2:9/ ; sleep 100 & kill $!; hostname ferrox'
wget: can't connect to remote host (10.0.2.2): Connection refused
root@ferrox:~# undo
undid command 5: sh -c echo draft > /tmp/mail; wget -q -O /tmp/page http://10.0.2.2:9/ ; sleep 100 & kill $!; hostname ferrox
  1 name removed
    removed   /tmp/mail
  not undoable: host name set
```

- 30단계 기록과 이어져요. 기록 중인 프로세스가 남긴 `/proc/audit` 줄마다 `"cmd":번호`가 붙고, 되돌리기 자체도 `"ev":"undo"` 줄로 남아요. 자리가 없어서 버린 기록도 `drop`, `lost`로 남아요.

### 자리

- 메모리는 전체의 8분의 1(4~256 MiB), 디스크는 4분의 1까지 써요. 넘치면 오래된 명령부터 버려요. 파일을 쓸 자리가 정말 없을 때도 옛 기록을 먼저 놓아요.
- 명령 하나가 혼자 한도의 8분의 7을 넘으면 그 명령만 포기하고 터미널에 바로 알려요. 옛 기록은 남아요.
- `strict`(`undo run -s`, `login=strict`)면 버리는 대신, 옛 내용을 없애는 일을 `ENOSPC`로 막아요. 보통 사용자의 strict는 모두 합쳐 한도의 4분의 1까지예요.

### 48·51단계와 맞춘 것

- 확장 속성(`setfattr`)을 바꾸거나 지운 것, 두 이름을 맞바꾼 것(`renameat2`의 `RENAME_EXCHANGE`)도 되돌려요.
- 봉한 기록 안에서는 root도 기록 밖의 프로세스를 `ptrace`, `process_vm_writev`, `pidfd_getfd`로 부리지 못해요(`EPERM`).
- 되돌리기와 다시 하기는 파일 내용이 바뀌는 일이라, 51단계의 "이미지 그대로" 표시와 커널이 기억하는 지문을 지워요. 그래서 다시 하기로 들어온 서명 없는 내용은 `enforce`에서 안 돌아요.

### 하다가 찾아 고친 것

- **MyFS 디렉터리 찾기가 느렸어요.** 이름 하나를 찾을 때마다 256바이트씩 따로 읽었어요. 블록째 읽게 고쳐서, 디스크의 한 폴더에 파일 1,000개를 만드는 데 21초 걸리던 것이 5초로 줄었어요.
- **MyFS 지우기 순서.** 비트맵을 먼저 비우고 아이노드를 나중에 고쳐서, 그 사이에 꺼지면 다음 마운트가 실패할 수 있었어요. 순서를 바꿨어요.
- **GNU `mv a b`가 있는 파일 위로 안 됐어요.** `O_PATH|O_DIRECTORY`가 파일에도 성공해서였어요. 리눅스처럼 `ENOTDIR`을 돌려줘요.

## 50단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 명령별 기록과 되돌리기 | `kernel/src/undo.rs` | `undo demo` |
| 옛 내용 붙잡기, 맞바꾸기 | `kernel/src/fs/undo.rs`, `kernel/src/diskfs/undo.rs`, `kernel/src/shm.rs` | `echo 1 > f; echo 2 > f; undo; cat f` |
| 바꾸기 앞뒤 고리 | `kernel/src/vfs.rs`, `linux.rs`, `linuxfs.rs`, `scheduler.rs`, `syscall.rs`, `process.rs`, `unix.rs`, `oom.rs` | |
| `/proc/self/undo`, `/proc/undo`, `/proc/undo_status` | `kernel/src/procfs.rs` | `cat /proc/undo` |
| 기록 줄의 명령 번호 | `kernel/src/audit.rs` | `grep '"cmd":' /proc/audit` |
| `undo` 프로그램, 설명서 | `c/programs/undo.c`, `rootfs/usr/share/man/man1/undo.1` | `man undo` |
| 로그인 셸이 스스로 기록 | `rootfs/etc/profile.d/undo.sh`, `rootfs/etc/ferrox/undo.conf` | `undo status` |
| 시연 | `tools/undo_demo.py`, `rootfs/usr/share/ferrox/undo-demo.sh` | `python3 tools/undo_demo.py` |
| MyFS 디렉터리 찾기, 지우기 순서 | `kernel/src/diskfs.rs` | |
| 시험, 디스크 검사 | `tools/stage50_tests.py`, `tools/stage50_guest.py`, `tools/myfs_inspect.py --check` | `python3 tools/stage50_tests.py` |

## 잰 숫자

QEMU microvm, KVM 없음, 디스크 루트, CPU 2개. 한 폴더에 빈 파일 1,000개예요. 한 번씩만 쟀어요.

| | 고치기 전, 기록 끔 | 고친 뒤, 기록 끔 | 고친 뒤, 기록 켬 |
|---|---|---|---|
| 만들기 | 21.5초 | 5.2초 | 4.5초 |
| `rm -rf` | 19.0초 | 1.7초 | 2.8초 |
| `undo` | | | 0.02초 |

- "고치기 전"을 잴 때는 다른 시험도 함께 돌고 있었어요.
- 램디스크 루트에서 파일 2,000개: 만들기 0.48 → 0.72초, `rm -rf` 0.36 → 0.41초, `undo` 0.05초(끔 → 켬, 디렉터리 찾기를 고치기 전 커널).
- `undo` 프로그램은 42,160바이트예요.
- **아직 안 잰 것:** 41단계와 견준 부팅 시간, 램디스크 크기, 기록이 쥐는 메모리.

## 시험

새 시험은 `tools/stage50_tests.py`예요. 램디스크 루트, 디스크 루트, 핵심판에서 microvm을 켜고 돌려요. 파일 시스템 부품은 `tools/fs-host-test`가 이 컴퓨터에서 따로 시험해요.

42·48·50·51·52·53단계를 모두 합친 판(커밋 3ae2601)으로 2026-12-24에 돌렸어요. QEMU, KVM 없음이에요.

| 실행 | 결과 |
|---|---|
| 전체 시험 `tools/run_tests.py bios` | 834/835 |
| 전체 시험 `tools/run_tests.py uefi` | 834/835 |
| 전체 시험 `tools/run_tests.py pvh` | 826/826 |
| 핵심판 `tools/run_tests.py core` pvh, bios, uefi | 57/57씩 |
| 50단계 시험, 램디스크 루트와 핵심판(커밋 26ff4ad) | 103/103 |
| 50단계 시험, 디스크 루트(60초 마구잡이 두 번 포함, 커밋 f4fed30) | 90/90 |
| 53단계 `tools/vsock_tests.py --image test` | 132/132 |
| 53단계 `tools/hostctl_test.py`(커밋 26ff4ad) | 227/227 |
| 53단계 `sdk/python/tests`(QEMU 없이, 커밋 26ff4ad) | 109개 중 108 통과, 1개는 건너뜀 |

- BIOS와 UEFI의 실패 하나씩은 `csched`의 "바쁜 프로세스가 CPU에 퍼지나요"예요. 걸린 시간을 재는 검사라 시험하는 컴퓨터가 바쁘면 흔들려요. 이 검사만 되풀이하니 42단계 main은 10번 중 2번, 이 판은 12번 중 1번 기준(2배)에 못 미쳐서, 합치며 생긴 것은 아니에요. 바로 앞 커널(26ff4ad)의 BIOS 시험은 835/835였어요. 43~46단계까지 합치면서, 걸린 시간 대신 프로세스들이 서로 다른 CPU 몇 개에 앉아 있는지를 재게 바꿨어요(기준은 그대로 CPU 수의 0.6배).
- 안 돌린 것: KVM, 진짜 Firecracker, 알파인 저장소에서 받기.

### 비평가와 해커 점검

만든 뒤 비평가 한 번, 해커 두 번(시험용 VM 안에서만)을 따로 불러 점검했어요. 찾은 것은 고치고 시험에 넣었어요.

- 거절된 `undo`가 기록 일부를 없애서, 다음 `undo`가 덜 되돌리고도 됐다고 했어요. 이제 정말 되돌릴 때만 기록을 바꿔요.
- 기록하는 셸 안의 `bash`에서 친 것이 모두 명령 하나였어요. 이제 줄마다예요.
- 큰 파일 하나를 지우면 옛 기록이 모두 밀려나고 그 명령도 못 남았어요. 이제 그 명령만 포기해요.
- 보통 사용자가 strict 기록으로 자리를 다 차지할 수 있었어요. 이제 몫이 정해져 있어요.
- 합친 뒤 찾은 것: 봉한 기록 안에서 예전 방식의 끄기(`fsh -c poweroff`)가 되던 것, root에서 내려온 프로그램이 자기 `/proc/self/undo`를 못 열던 것, FIFO에 `truncate`가 되어 되돌린 뒤 시각이 달라지던 것.
- 마구잡이 시험(씨앗 85534)이 찾은 것: `ln`으로 이름만 늘린 명령을 되돌렸다가 다시 하면, 그 뒤에 그 파일에 쓴 명령을 다시 할 때 내용은 돌아오는데 시각이 안 돌아왔어요. 되돌리는 길에 비로소 알게 된 파일의 표시를 바로잡고, 시험 `redo-times`를 넣었어요.
- 48~53단계를 합친 판의 UEFI 시험이 찾은 것(전부터 있던 문제예요): 스레드가 파이프를 기다리며 자는 동안 다른 스레드가 `fork`하면 커널이 멈출 수 있었어요(`git clone`에서 봤어요). 이제 깨어날 때마다 버퍼를 다시 확인해요. `cthread`에 검사 10개를 넣었어요.
- 마지막에 써 보며 찾은 것(전부터 있던 문제예요): 스레드가 `clock_gettime`으로 답을 받는 버퍼를 다른 스레드가 `munmap`하면 커널이 멈출 수 있었어요. 듣는 소켓을 `shutdown`해도 `accept`에서 자던 스레드가 안 깨어났어요. 둘 다 고치고 `cthread`에 검사 3개를 넣었어요.
- 그 밖에 마운트된 폴더 떼기, 읽기 전용 폴더에 되돌리기, 남의 명령 상태가 보이던 것 등을 고쳤어요.
- 버틴 것: 봉한 기록에서 빠져나가기(이중 fork, setsid, su), 기록 지우기, 감사 기록에 가짜 줄 넣기, setuid 파일 되살리기, 두 CPU에서 쓰기와 되돌리기를 동시에 돌리기.

## 아직 안 되는 것

- 기록은 커널 메모리에 있어서 **껐다 켜면 사라져요.** 파일은 마지막 모습으로 남아요. ([55단계](stage-55.md)부터 `/disk`의 파일 기록은 남아요.)
- 파일만 되돌려요. 보낸 메일, 한 접속, 준 시그널은 못 돌려요. 적어 두기만 해요.
- crond, svd, sshd 같은 바깥 프로그램이 **나중에** 대신 한 일은 그 명령의 기록에 없어요. 부탁했다는 것만 남아요.
- `mmap`으로 공유해 쓰는 파일은 쓴 곳만이 아니라 파일 전체를 붙잡아요.
- strict가 아닌 기록은 큰일을 많이 하면 밀려나요. `/proc/audit`에 `drop`으로 남아요.
- 되돌리기는 인터럽트를 끈 락 하나 안에서 한꺼번에 해요. 파일이 아주 많으면 그동안 다른 CPU의 파일 일이 기다려요.
- 리눅스의 btrfs·ZFS 스냅샷처럼 옛 모습을 폴더로 열어 볼 수는 없어요.
