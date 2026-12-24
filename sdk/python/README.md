# Ferrox 호스트 SDK (파이썬)

내 컴퓨터에서 작은 Ferrox VM을 켜고, 그 안에서 명령을 돌리고, 결과와 "그 명령이 무엇을 했는지"를 받아요. AI 에이전트가 만든 명령처럼 내 컴퓨터에서 바로 돌리기 겁나는 것을 맡기기 좋아요.

- VM에는 **네트워크가 없어요**(켜 달라고 할 때만 붙여요). 명령과 결과는 vsock이라는 VM 전용 통로로 오가요.
- 명령이 실행한 프로그램, 고친 파일, 접속한 곳을 **게스트 커널이 직접** 적어서 JSON으로 줘요. VM 안에서는 root여도 끄거나 지울 수 없어요.
- 파이썬 3.10 이상이면 돼요. 따로 깔 라이브러리는 없어요. 리눅스와 QEMU(`qemu-system-x86_64`)가 필요해요.

## 준비

저장소에서 이미지를 한 번 만들어요(몇 분 걸려요).

```sh
cargo build
```

## 명령줄로 써 보기

```sh
tools/ferrox run -- uname -a                       # VM을 켜서 명령 하나를 돌리고 꺼요
tools/ferrox run -t 5 --json -- sh -c 'echo hi > /tmp/a; cat /tmp/a'
```

켜 둔 채로 여러 번 쓰려면 이름을 붙여요.

```sh
tools/ferrox up box                                # 켜기
tools/ferrox exec box -- ls /                      # 명령 돌리기
echo hello | tools/ferrox exec box -i -- wc -c     # -i: 내 입력을 넘겨요
tools/ferrox put box ./script.sh /tmp/             # 파일 넣기 (꺼내기는 get)
tools/ferrox audit box --follow                    # 커널 기록 보기
tools/ferrox ps                                    # 켜 둔 VM 목록
tools/ferrox down box                              # 끄기(파일도 지워요)
```

끝낸 값은 명령의 값 그대로예요. 시그널로 죽으면 128+번호, 시간이 다 되면 124, Ferrox 쪽 문제면 125, 실행할 수 없는 파일이면 126, 없는 명령이면 127이에요.

## 파이썬에서 쓰기

`sdk/python` 폴더를 `PYTHONPATH`에 넣거나 `pip install ./sdk/python`으로 깔아요(PyPI에는 없어요).

```python
import ferrox

with ferrox.VM.start() as vm:                # with를 나가면 VM이 꺼지고 남는 것이 없어요
    r = vm.run(["echo", "hello"])            # 목록이면 그대로 실행해요
    print(r.text, r.exit_code)

    r = vm.run("ls /etc | wc -l", timeout=5) # 글이면 셸 명령이에요. 5초를 넘기면 작업 전체를 죽여요
    print(r.text, r.timed_out)

    for line in r.audit:                     # 이 명령이 한 일(커널 기록)
        print(line["ev"], line.get("path"))

    vm.write_file("/tmp/in.txt", b"data")
    print(vm.read_file("/tmp/in.txt"))
```

### 할 수 있는 일을 좁히기(정책)

적은 것만 되고 나머지는 모두 막혀요. 막힌 일은 기록에 `"ev":"deny"`로 남아요. 규칙은 [38단계](../../docs/stages/stage-38.md)와 같아요.

```python
from ferrox import VM, Policy

p = Policy("job").exec("/bin", "/usr/bin", "/lib", "/usr/lib").read("/etc").write("/tmp")
with VM.start() as vm:
    r = vm.run("echo ok > /tmp/a; echo no > /etc/a", user="user", policy=p)
    print([d["what"] for d in r.audit if d["ev"] == "deny"])     # ['/etc/a']
```

정책에 틀린 곳이 있으면 명령을 아예 돌리지 않고 `CommandError`를 내요.

### 나오는 대로 받기, 입력 넣기

```python
with vm.popen(["cat"], stdin=ferrox.PIPE) as p:
    p.write(b"one\n")
    print(next(iter(p)))                     # ('stdout', b'one\n')
    p.close_stdin()
    print(p.wait().exit_code)
```

`vm.run(..., on_stdout=print)`처럼 함수를 줄 수도 있어요. `with`를 나가거나 연결이 끊기면 게스트 커널이 그 작업의 프로세스를 모두 죽여요.

### 커널 기록 전체

`VM.start(audit_log="기록.jsonl")`이면 켜질 때부터 꺼질 때까지의 기록이 그 파일에 남아요. 번호(`seq`)가 0부터 빠짐없이 이어지고, 빠지면 빠졌다고 적혀요(`gap`, `lost`). SDK가 덧붙인 줄에는 `"src":"host"`가 있고, 마지막 줄 `end`의 `complete`가 `true`면 끝까지 받은 거예요. 파일이 1 GiB(`audit_limit`)를 넘으면 기록을 버리는 대신 VM을 꺼요.

## 알아 둘 것

- `VM.start(network=True)`는 QEMU의 사용자 네트워크를 붙여요. 그러면 VM이 바깥 인터넷뿐 아니라 **내 컴퓨터의 127.0.0.1에서 도는 서버에도**(VM에서는 `10.0.2.2`) 닿을 수 있어요. 정책의 `connect`로 좁히세요.
- `image="core"`(기본)는 busybox와 Ferrox 도구만, `image="full"`은 Python·git·bash까지 있어요.
- 이미지는 `kernel=`·`initrd=`, 환경 변수 `FERROX_KERNEL`·`FERROX_INITRD`, 저장소의 빌드 차례로 찾아요. `pip`으로 깔았으면 저장소를 모르니 두 환경 변수로 알려 주세요(경로는 저장소에서 `cargo run -- images list`의 `vmlinux`와 `initrd_core`).
- 상태 폴더는 `$XDG_RUNTIME_DIR/ferrox`(없으면 `~/.local/state/ferrox`)예요. 나만 읽을 수 있고(0700), 소켓에는 같은 사용자와 root만 붙을 수 있어요.
- `VM.start()`로 켠 VM은 내 프로그램이 `kill -9`로 죽어도 함께 꺼져요. `ferrox up`으로 켠 VM만 `ferrox down`까지 남아요.
- 게스트가 보낸 것(출력, 기록, 콘솔)은 믿지 마세요. CLI는 기록과 콘솔의 제어 글자를 눈에 보이게 바꿔 찍어요. 명령의 출력은 `--json`이 아니면 그대로 나와요.
- 명령 하나의 출력은 16 MiB까지 모아요(`max_output`). 넘은 것은 버리고 `truncated`가 `True`예요.
- 명령이 끝나도 그 명령이 `&`로 뒤에 남긴 프로세스는 VM이 꺼질 때까지 돌아요(시간이 다 되거나 연결이 끊겼을 때만 모두 죽여요).
- 한 VM에서 동시에 도는 명령은 32개까지예요. 넘으면 `CommandError`(`busy`)예요.

### 남이 켠 VM에 붙기

Firecracker나 Cloud Hypervisor의 vsock UNIX 소켓이면 `ferrox.VM.connect("/경로/v.sock")`, 호스트 커널의 vhost-vsock을 쓰는 QEMU면 `ferrox.VM.connect(cid=5)`예요. 소켓 약속(`CONNECT <포트>`)이 같아서 되도록 만들었지만, **KVM이 있는 컴퓨터가 없어서 진짜로는 켜 보지 못했어요.** `VM.start(backend="firecracker")`도 마찬가지로 설정 파일과 명령줄 모양만 확인했어요.

## 안에 무엇이 있나

| 파일 | 하는 일 |
|---|---|
| `ferrox/vm.py` | `VM`, `Process`, `Result` |
| `ferrox/policy.py` | 정책 글 만들기 |
| `ferrox/proto.py` | 게스트 커널과의 약속(포트 1000 명령, 1001 기록), 안전하게 찍기 |
| `ferrox/supervisor.py` | VM마다 하나 도는 프로세스: QEMU, vsock 장치, 기록과 콘솔 받기 |
| `ferrox/vhost_vsock.py` | vsock 장치(vhost-user). 혼자서도 돌아요: `python3 vhost_vsock.py --help` |
| `ferrox/qemu.py`, `ferrox/firecracker.py` | 명령줄과 설정 |
| `ferrox/state.py`, `ferrox/images.py` | 상태 폴더, 이미지 찾기 |
| `ferrox/cli.py` | `ferrox` 명령 |

시험은 두 가지예요.

```sh
python3 -m unittest discover -s sdk/python/tests   # QEMU 없이(가짜 게스트로), 20초쯤
python3 tools/vsock_tests.py                       # 진짜 Ferrox VM으로
```
