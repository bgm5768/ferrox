[← 단계 목록](README.md) · [22단계 →](stage-22.md)

# 23단계: Firecracker 같은 microVM에서 켜기

22단계에서 Ferrox는 펌웨어 없이(PVH) 켜졌지만, PCI도 ACPI도 없는 `microvm`에서는 CPU 1개로만 돌고 네트워크도 없었어요. 서비스 관리자 `svd`도 127.0.0.1을 못 열어 멈췄어요. Firecracker는 장치가 그보다도 적어요. 장치는 PCI 대신 **virtio-mmio**로 붙고, 어디 있는지는 **커널 명령줄**로 알려 줘요. 키보드가 없어서 **시리얼 포트가 유일한 콘솔**이고, RTC(시계 칩)도 DHCP 서버도 없어요. 23단계는 그런 기계에서 평소처럼 쓰이게 하는 단계예요. [로드맵](../ROADMAP.md)의 A2예요.

```
$ cargo run -- microvm -smp 2
[pvh] 펌웨어 없이 PVH로 켜졌어요: ... 명령줄 " virtio_mmio.device=512@0xfeb00e00:12"
[virtio-net] mmio 0xfeb00e00 irq 12 features 0x120030020, 1 of 1 queue pairs, MSI-X false (0 entries), event_idx true
[ok] virtio-net NIC (virtio-mmio): MAC 52:54:00:12:34:56, IRQ 12, 1 queue pair(s) (256 RX + 256 TX each)
[ok] DHCP: 10.0.2.15/255.255.255.0 gateway 10.0.2.2 dns 10.0.2.3 (interrupts)
[smp] ACPI가 없어서 MP 표를 봤어요: 로컬 APIC [0, 1], 나는 0
[ok] SMP: 2 CPU(s) online (...)
...
ferrox login: root          <- 시리얼(터미널)에서 바로 쳐요
```

## 진행 상황

| 할 것 | 상태 |
|---|---|
| virtio-mmio(버전 2) 통로, 명령줄 `virtio_mmio.device=` 읽기 | 끝 |
| virtio-net을 virtio-mmio로, 인터럽트 선 하나(PIC)로 받기 | 끝 |
| ACPI가 없으면 MP 표에서 CPU 찾기 | 끝 |
| 네트워크 카드가 없어도 127.0.0.1 쓰기 | 끝 |
| RTC가 없어도 멈추지 않기, 명령줄 `ferrox.time=`으로 시각 받기 | 끝 |
| 시리얼 포트로 입력 받기(키보드 없는 기계의 콘솔) | 끝 |
| 명령줄 `ip=`로 고정 주소(DHCP 없이) | 끝 |
| 진짜 Firecracker에서 켜기 | 못 함. Firecracker는 KVM이 꼭 있어야 하는데 이 단계를 만든 컴퓨터에 KVM이 없어요. 대신 Firecracker와 같은 방식(PVH, virtio-mmio 버전 2, 명령줄, MP 표, 시리얼 콘솔)을 QEMU `microvm`으로 시험했어요 |

## 23단계에서 한 것

- **virtio-mmio 통로** (`kernel/src/virtio.rs`): 18단계의 `Transport`는 PCI만 알았어요. 이제 레지스터 구역 하나(물리 주소, 크기 0x200)로도 만들어져요(`Transport::new_mmio`). 기능 고르기, 줄 만들기(줄 주소 세 개를 32비트 둘로 나눠 쓰기), 상태 바꾸기를 PCI와 MMIO가 같은 함수로 해요. 그래서 virtio-net 드라이버의 본체는 그대로예요. 장치 두드리기(notify)는 PCI가 16비트, MMIO가 32비트 쓰기라서 줄이 폭을 기억해요(`Kick`). 버전 2(현대식)만 받아요. QEMU는 기본이 옛 버전 1이라서 실행기가 `-global virtio-mmio.force-legacy=false`를 줘요. Firecracker는 처음부터 버전 2예요.
- **명령줄에서 장치 찾기**: Firecracker와 QEMU microvm은 리눅스처럼 `virtio_mmio.device=4K@0xd0000000:5`(크기@주소:IRQ)를 커널 명령줄에 적어 줘요. 이것을 읽어 장치 종류(1 = 네트워크)를 보고 켜요. 페이지 중간에서 시작하는 레지스터 구역(`0xfeb00e00`)도 매핑되게 `map_mmio`를 고쳤어요.
- **인터럽트 선 하나** (`kernel/src/nic.rs`, `kernel/src/net/mod.rs`): virtio-mmio에는 MSI-X가 없어요. e1000처럼 옛 IRQ 선(PIC)을 쓰고, 인터럽트가 오면 장치의 `InterruptStatus`를 읽어 `InterruptACK`에 써서 선을 내려요. 패킷 처리는 net 태스크가 해요.
- **MP 표** (`kernel/src/apic.rs`, `kernel/src/smp.rs`): ACPI가 없으면 인텔 MP 표에서 CPU의 로컬 APIC ID를 찾아요. `_MP_` 표시를 EBDA, 기본 메모리 끝 1 KiB, `0xF0000`~`0xFFFFF`에서 16바이트마다 찾아요. QEMU microvm은 표의 "칸 수"를 0으로 적어서, 칸 수 대신 표 길이 끝까지 읽어요.
- **카드 없는 네트워크 스택**: 카드가 없으면 스택을 켜지 않았어요. 그래서 `svd`처럼 127.0.0.1로 이야기하는 프로그램이 멈췄어요. 이제 카드가 없으면 주소 127.0.0.1만 가진 스택을 켜요. 소켓 시스템 호출은 "카드가 있나요" 대신 "스택이 켜졌나요"를 봐요.
- **RTC 없을 때** (`kernel/src/clock.rs`): RTC가 없으면 포트가 0xFF를 돌려줘서, "바꾸는 중" 비트를 기다리던 커널이 영원히 멈출 수 있었어요. 기다림에 한도를 두고, 읽은 값이 말이 안 되면(월 1~12, 일 1~31 같은 범위 밖) RTC가 없다고 봐요. 그때는 명령줄의 `ferrox.time=<유닉스 시간>`을 쓰고, 그것도 없으면 1970년부터 셈해요. 난수 씨앗에는 TSC도 섞어서 시각이 0이어도 부팅마다 달라요.
- **시리얼 입력** (`kernel/src/serial.rs`, `kernel/src/interrupts.rs`): 지금까지 시리얼은 내보내기만 했어요. 받기 인터럽트(IRQ 4)를 켜고, 들어온 글자를 키보드 글자처럼 터미널 줄 규칙(`tty`)에 넘겨요. Enter(`\r`), Ctrl+C도 그대로 돼요. QEMU `-serial stdio`면 실행한 터미널에서 바로 로그인해요.
- **`ip=`** (`kernel/src/net/mod.rs`): Firecracker에는 DHCP 서버가 없어요. 리눅스와 같은 `ip=주소::게이트웨이:마스크::eth0:off[:DNS]`가 명령줄에 있으면 DHCP를 건너뛰고 그 주소를 써요.
- `/proc/cmdline`은 VM 관리자가 준 진짜 명령줄을 보여 줘요(없으면 예전 그대로).
- **실행기** (`src/main.rs`): `cargo run -- microvm`에 virtio-net 카드(virtio-mmio)와 호스트 포트 전달을 붙였어요. `MYOS_NET=""`이면 카드 없이 켜져요.
- `uname -r`은 `23.0-ferrox`, 상태 줄은 `Ferrox stage 23`, `man ferrox`에 "KERNEL COMMAND LINE"을 넣었어요.

## 23단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| virtio-mmio 통로, 명령줄 장치 읽기 | `kernel/src/virtio.rs`, `kernel/src/memory.rs` | `dmesg \| grep virtio` |
| virtio-net을 MMIO로, IRQ 선으로 | `kernel/src/virtio_net.rs`, `kernel/src/nic.rs` | `ifconfig` |
| MP 표로 CPU 찾기 | `kernel/src/apic.rs`, `kernel/src/smp.rs` | `cargo run -- microvm -smp 2`, `nproc` |
| 카드 없는 127.0.0.1, `ip=` | `kernel/src/net/mod.rs`, `kernel/src/socket.rs` | `MYOS_NET= cargo run -- microvm`, `svc` |
| RTC 없을 때, `ferrox.time=` | `kernel/src/clock.rs` | `-M microvm,rtc=off -append ferrox.time=...` |
| 시리얼 입력 | `kernel/src/serial.rs`, `kernel/src/interrupts.rs` | 터미널에서 로그인 |
| 시험 | `tools/run_tests.py` | `python3 tools/run_tests.py` |

## 23단계 돌려 보기

```
cargo run -- microvm                       # virtio-mmio 네트워크, 시리얼 콘솔. 터미널에서 root / ferrox로 로그인
cargo run -- microvm -smp 2                # ACPI 없이 MP 표로 CPU 2개
MYOS_NET= cargo run -- microvm             # 카드 없이(127.0.0.1만)
cargo run -- microvm -append "ip=10.0.2.15::10.0.2.2:255.255.255.0::eth0:off:10.0.2.3"
cargo run -- microvm -M microvm,rtc=off -append "ferrox.time=$(date +%s)"
```

Firecracker에서는 `cargo run -- images`가 알려 주는 `ferrox-vmlinux`를 `kernel_image_path`로, 램디스크 `initrd.img`를 `initrd_path`로 주면 돼요. 이 조합은 아직 진짜 Firecracker로 시험하지 못했어요.

## 잰 숫자

이 컴퓨터에는 여전히 KVM이 없어요. 그래서 아래 숫자는 모두 **QEMU 8.2.2의 TCG(소프트웨어 흉내)** 값이에요. 클라우드 리눅스 VM(CPU 4개), QEMU 메모리 512 MiB, `tools/boot_time.py` 3번의 중앙값이에요.

| 켜는 방법 | 로그인 화면까지 | 커널 안 (`[boot]`) | 쓰는 메모리 |
|---|---|---|---|
| `microvm`, 네트워크 카드 없음 | **0.383초** | 319.0 ms | 192.5 MiB |
| `microvm`, virtio-mmio 카드 + `ip=` 고정 주소 | 0.459초 | 363.6 ms | 193.5 MiB |
| `microvm`, virtio-mmio 카드 + DHCP (기본) | 0.460초 | 404.4 ms | 193.5 MiB |
| `pvh` (보통 PC 장치, CPU 4개) | 0.846초 | 691.6 ms | 193.6 MiB |
| `uefi` | 6.236초 | 701.1 ms | 193.6 MiB |
| `bios` | 15.547초 | 796.4 ms | 193.6 MiB |

- 22단계의 `microvm`(0.37초)은 네트워크가 없었어요. 23단계 기본 `microvm`은 카드를 켜고 DHCP로 주소를 받아서 0.46초예요. 카드를 빼면 0.38초로 22단계와 거의 같아요.
- 커널 안 시간은 카드 없음 319 ms, `ip=` 364 ms, DHCP 404 ms 순이에요. DHCP를 건너뛰면 커널 안에서 약 40 ms 줄었어요.
- 카드 + DHCP를 따로 3번 다시 쟀을 때는 0.433초 / 383.9 ms였어요. TCG에서는 이 정도로 흔들려요.
- 처음 잴 때 `tools/boot_time.py`가 시간을 넘긴 QEMU를 다 끄지 못해서 남은 QEMU가 쌓였어요(48개). 프로세스 묶음째 끄도록 고쳤고, 위 숫자는 고친 뒤에 다시 잰 거예요.

## 자동 테스트 (254개)

- **virtio-mmio·Firecracker 준비 (12개)**: QEMU `microvm`으로 세 번 켜서 봐요.
  - CPU 2개, 카드 + DHCP: virtio-mmio 카드를 찾았다는 줄, DHCP가 인터럽트로 끝나는지, MP 표로 CPU 2개를 찾는지, 직렬 콘솔로 로그인되는지, `nproc`이 2이고 `/proc/cmdline`에 `virtio_mmio.device=`가 있는지, 호스트에서 포트 포워딩으로 웹 서버(`hello from my_os`)에 닿는지 (6개)
  - `ip=` 고정 주소: 고정 주소 줄이 나오고 DHCP를 안 하는지, `ping 10.0.2.2` (2개)
  - 카드 없음 + `rtc=off` + `ferrox.time=`: 127.0.0.1만 쓴다는 줄, 명령줄 시간을 썼다는 줄, `svc`의 web 서비스가 돌고 `wget 127.0.0.1:8080`이 되는지, `date`가 준 시간 근처인지 (4개)

결과: 242 + 12 = 254개 가운데 이 컴퓨터에 OpenSSH 클라이언트가 없어 ssh·TLS 40개는 건너뛰고 214개를 돌렸어요.

| 켜는 방법 | 결과 |
|---|---|
| UEFI | **214/214** |
| PVH | **214/214** |
| BIOS (2번) | 213/214, 213/214 (둘 다 `csched` 스케줄러 시험 하나) |

`csched` 시험만 BIOS로 8번씩 돌려 보니 23단계 코드도, 22단계 main 코드(`7431c54`)도 똑같이 **8번 중 6번** 통과했어요. KVM 없이 CPU 4개를 흉내 내서 생기는 흔들림으로 보고, 23단계가 만든 실패는 아니라고 판단했어요.

## 지금의 한계 (23단계)

- **진짜 Firecracker와 KVM에서는 아직 안 켜 봤어요.** 이 컴퓨터에 KVM이 없어요. Firecracker와 같은 방식들을 QEMU `microvm`으로 시험했지만, Firecracker만의 차이(장치 주소 `0xd0000000`대, IRQ 5번부터, ACPI 표를 줄 때와 안 줄 때)는 직접 켜 봐야 알아요.
- **microvm에는 아직 디스크가 없어요.** virtio-blk는 A3(다음 단계)예요. 그래서 `/disk`를 쓰는 시험(패키지, ssh 키 등)은 microvm으로 돌리지 않아요.
- **virtio-mmio 카드는 대기열 한 짝, 인터럽트 선 하나**예요. 여러 CPU에 받기를 나누지 않아요.
- **커널 힙을 처음에 192 MiB 다 잡는 것**은 그대로예요.

## 다음에 해 볼 만한 것

- **virtio-blk**(A3): virtio-mmio와 PCI 둘 다. microvm과 Firecracker에서 `/disk` 쓰기, 그다음 전체 시험을 microvm에서도 돌리기.
- **KVM이 있는 컴퓨터에서 Firecracker로 켜고 부팅 시간 재기.**

---

[← 단계 목록](README.md) · [22단계 →](stage-22.md)
