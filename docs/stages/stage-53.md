[← 단계 목록](README.md)

# 53단계(WIP, 작업 중): 호스트 SDK와 vsock

**아직 끝나지 않은 단계예요.** 코드는 `stage53-host-sdk` 브랜치에만 있고 main에는 없어요. 2026-12-23에 작업을 멈췄고, 이 문서는 그때까지 한 것과 남은 것을 적은 거예요.

목표는 [로드맵](../ROADMAP.md)의 D13이에요. 호스트에서 VM을 켜고, 명령을 보내고, 결과와 커널 기록을 JSON으로 받아요. 길은 네트워크가 아니라 vsock이에요.

## 한 것

- **커널 vsock**: virtio-vsock 드라이버(`virtio_vsock.rs`, PCI와 virtio-mmio)와 `AF_VSOCK` 소켓(`vsock.rs`).
- **명령 받기**: 커널 태스크(`hostctl.rs`)가 1000번 포트로 명령을 받아 띄우고, 표준 출력·에러와 종료 코드를 돌려줘요. VM 안에 따로 도는 에이전트 프로그램은 없어요.
- **기록 내보내기**: 1001번 포트로 30단계 기록을 JSON 줄 그대로 보내요. 호스트가 띄운 명령의 줄에는 `"job":N`이 붙어요.
- **권한**: 명령마다 38단계 정책을 이름이나 글로 붙일 수 있어요. 정책에 문제가 있으면 명령을 돌리지 않아요.
- **호스트 SDK와 CLI**: `sdk/python/ferrox`(파이썬 표준 라이브러리만)와 `tools/ferrox`. QEMU용 vhost-user vsock 백엔드도 들어 있어요.

## 돌린 시험

모두 KVM 없이 QEMU(TCG)로 돌렸어요.

| 시험 | 결과 | 어느 코드에서 |
|---|---|---|
| `tools/vsock_tests.py --image test`(microvm, pc) | 125/125 | 다 합친 코드(0eb7f48) |
| `tools/hostctl_test.py`(날것의 규약) | CPU 1개 227/227, 4개 227/227 | SDK를 합치기 전 |
| `sdk/python/tests`(QEMU 없이) | 103개 중 102 통과, 1개는 속도 재기용이라 건너뜀 | SDK 브랜치 |
| `tools/run_tests.py` pvh 전체 | 369/369 | vsock 소켓까지만 든 코드 |
| `tools/run_tests.py` pvh 전체 | 369/369 | 명령 받기까지 든 앞선 코드 |
| `tools/run_tests.py` pvh 전체 | 219개에서 끊김: 218 통과, 1 실패 | 다 합친 코드(0eb7f48) |

마지막 줄의 실패는 36단계 `/dev/rtc0` 시계 비교 시험이에요. 까닭은 아직 안 봤어요. SDK를 합치기 전 코드로 다시 돌리다 끊긴 pvh 시험에서도 30단계 기록 시험 하나("even root cannot turn it off")가 실패했고, 이것도 까닭을 안 봤어요.

## 안 돌린 시험

- 다 합친 코드로 pvh 전체 시험을 끝까지, 그리고 bios·uefi 전체 시험
- 진짜 Firecracker, KVM, 호스트 커널의 `AF_VSOCK`(`VM.connect(cid=)`)
- `tools/hostctl_test.py`: 저장소로 옮기며 경로를 바꾼 뒤에는 안 돌렸어요.

## 남은 것

1. 위 실패 두 개의 까닭 보기, 전체 시험 끝까지 돌리기
2. 비평가 점검(두 번 끊겨서 결과가 없어요)
3. 보안 점검에서 나온 것 마저 고치기(자세한 내용은 고친 뒤에 적어요)
4. 48~52단계를 합친 브랜치와 합치기. 부딪히는 파일: `build.rs`, `docs/LOCKING.md`, `kernel/src/`의 `linux`, `lock`, `main`, `process`, `scheduler`, `socket`, `syscall`, `task`, `vfs`
5. 이 문서 다듬기, README와 단계 목록에 넣기

## 규약(처음 정한 약속)

작업을 나누기 전에 정한 약속이에요. 만들면서 세부가 달라졌을 수 있으니, 다르면 코드가 맞아요.

### 0. Architecture
- Host side: Python 3 stdlib-only package `sdk/python/ferrox/` + CLI `ferrox`. All host<->guest traffic uses the **hybrid vsock UNIX socket** convention
  that Firecracker, Cloud Hypervisor and rust-vmm's vhost-device-vsock use: connect to `<uds>`, write `CONNECT <port>\n`, read `OK <hostport>\n`, then raw bytes.
  Guest-initiated connections to CID 2 port N go to UNIX socket `<uds>_N` if something listens there, else RST.
- QEMU here has only `vhost-user-vsock-device` (virtio-mmio, microvm) and `vhost-user-vsock-pci`. The development machine has no /dev/kvm and no /dev/vhost-vsock. So the SDK
  carries its own vhost-user vsock backend in Python (a process/thread that implements the vhost-user protocol + virtio-vsock device + the hybrid UDS).
  Guest RAM must be shared: `-object memory-backend-memfd,id=mem,size=512M,share=on -machine memory-backend=mem`. `virtio-mmio.force-legacy=false` as in src/main.rs.
- Guest side: ALL of it is in the kernel. There is no user-mode agent daemon, so nothing in the VM can be killed, replaced, ptraced or impersonated:
  * `virtio_vsock.rs` driver, `vsock.rs` protocol + AF_VSOCK sockets,
  * `hostctl.rs` kernel tasks that accept host connections on reserved ports, spawn the command and relay stdio; and stream the audit log.

### 1. Ports
- 1000 = control, 1001 = audit. Kernel reserves 1000..=1009: bind/listen by ANY user program (root too) -> EACCES, autobind never picks them.
- Other ports < 1024: bind needs euid 0 (like Linux). VMADDR_PORT_ANY (0xffffffff) autobinds from 1024 up.
- The kernel ports accept connections only from src_cid == 2 (host) that arrived through the virtio device. There is NO loopback: a guest program connecting
  to its own CID / CID 1 (local) / anything but CID 2 gets ENODEV. A guest must never be able to reach 1000/1001.
- Processes under a stage-38 policy: AF_VSOCK connect, bind (non-any) and listen are denied (audit `deny`, op "vsock", EACCES), same idea as abstract unix sockets.
- No virtio-vsock device: socket(AF_VSOCK) gives EAFNOSUPPORT, like Linux without the module.

### 2. In-kernel API (vsock.rs) that hostctl.rs uses
See kernel/src/vsock.rs. All state changes wake `scheduler::wake_pipe_waiters(conn.wait_id())` (which also bumps POLL_SEQ and wakes WaitingForPoll sleepers), so a
waiter does: seq = scheduler::poll_seq(); try everything; if nothing happened scheduler::wait_for_poll(until_tick, seq).

### 3. Control protocol v1 (port 1000), one command per connection
Frame = 8-byte header { u8 type, u8 0, u16 0, u32 len LE } + len bytes. len <= 65536 except EXEC (<= 262144). A malformed frame -> ERROR + close.
```text
Guest -> host
  0x01 HELLO   JSON {"ferrox":"control","proto":1,"release":"..."}   sent right after accept
  0x02 STARTED JSON {"job":7,"pid":33,"audit_from":SEQ}
  0x03 STDOUT  bytes      0x04 STDERR bytes
  0x05 EXIT    JSON {"job":7,"pid":33,"code":0|null,"signal":null|9,"timed_out":false,"duration_us":1234,"audit_to":SEQ}   (audit_to = next seq, exclusive). Then guest shuts down.
  0x06 ERROR   JSON {"error":"no-such-user|policy|not-found|denied|bad-request|busy|exec","errno":2,"message":"..."}   the command did not run. Then guest shuts down.
Host -> guest
  0x10 EXEC    list of TLVs { u16 tag, u16 0, u32 len, bytes } - must be the first frame
       1 ARG (repeated, >=1)  2 ENV "K=V" (repeated)  3 CWD (absolute; default = the user's home if it exists, else /)  4 USER (name or decimal uid; default root)
       5 POLICY_NAME (guest file /etc/ferrox/policy/<name>.policy, name has no '/')  6 POLICY_TEXT (policy file text sent by the host)   5 and 6 may repeat and stack in the order given (max 8 layers)
       7 TIMEOUT_MS u64 (0/absent = none)  8 FLAGS u32: bit0 = STDIN follows (else stdin is /dev/null), bit1 = kill what the command left behind when it exits
       Unknown tag -> ERROR bad-request (fail closed).
  0x11 STDIN bytes   0x12 STDIN_EOF   0x13 SIGNAL u32 (sent to every process of the job)
```

Rules:

- Any policy problem (bad text, missing file, too many layers) -> ERROR "policy", the command is NOT run.
- argv[0] without '/' is searched in the PATH of the final environment. Base env is fixed in the kernel (PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/disk/bin, HOME, USER, LOGNAME, SHELL, TERM=dumb), not read from guest-writable files; request ENV overrides.
- The command is its own session + process group (sid = pgid = pid), no controlling terminal input: it must not be able to read the console keyboard as its stdin.
- job: new field `job: u64` in `vfs::Cred` (0 = not from the host). fork/exec/setuid keep it. Every audit line of a process with job != 0 has `,"job":N`. Numbers start at 1.
- Timeout, or the host connection going away before EXIT: SIGKILL every process whose cred.job == job, repeatedly until none is left (fork race).
- After the main process exits: drain what is in the pipes (bounded), send EXIT, close. Leftover background processes keep running unless FLAGS bit1.
- Max 32 control connections at a time -> ERROR "busy".
- The uid/gid/groups/policy/job/fds/sid/pgid/cwd of the new process must be set BEFORE it becomes runnable (no window as root / without policy).

### 4. Audit stream (port 1001)
Host sends 24 bytes: magic "FXA1", u32 flags (bit0 = follow), u64 from_seq, u64 job (0 = every line). Guest answers with raw JSON lines (the same lines as /proc/audit), oldest first.
- If lines at/after from_seq were already dropped from the ring: first `{"ev":"lost","from":A,"to":B}` (B exclusive).
- Not follow: ends (shutdown) at the seq that was current when the request arrived. Follow: runs until the host closes.
- A program must not be able to hide by flooding: while a follow+job=0 reader is connected, a *user* task that just wrote an audit line sleeps while that reader is more than half a ring behind (bounded: at most 2 s per call, then
  carry on; the reader then sees "lost"). Kernel tasks never wait. Never sleep while holding any lock except the BKL.
- Max 4 audit readers.
