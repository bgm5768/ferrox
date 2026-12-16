[← 단계 목록](README.md) · [23단계 →](stage-23.md)

# 24단계: virtio-blk 디스크

23단계까지 `/disk`는 언제나 **IDE 디스크(ATA)** 였어요. PC가 처음 나왔을 때부터 있던 방식이라 QEMU가 흉내 내 주지만, Firecracker와 Cloud Hypervisor에는 IDE가 없어요. 그런 microVM이 주는 디스크는 **virtio-blk** 하나뿐이에요. 그래서 23단계의 `microvm`에는 디스크가 없었어요. 24단계는 virtio-blk 드라이버를 넣어서 microVM에서도 `/disk`에 파일을 남기는 단계예요. [로드맵](../ROADMAP.md)의 A3이에요.

```
$ cargo run -- microvm
[virtio-blk] virtio-mmio 0xfeb00c00 irq 11 features 0x100000200, 131072 sectors, queue 64, 128 KiB per request
[ok] disk found: virtio-mmio 0xfeb00c00 irq 11, 65536 KiB
[ok] MyFS v2 mounted on /disk: 16384 blocks of 4 KiB, 4096 inodes, mount #2
...
ferrox login: root
# poweroff
[kernel] disk synced and marked clean. powering off...
[my_os] ACPI가 없어요: i8042 리셋, 그다음 triple fault로 끝내요
$                                  <- QEMU가 끝나요(Firecracker도 이렇게 끝나요)
```

## 진행 상황

| 할 것 | 상태 |
|---|---|
| virtio-blk 드라이버: 읽기, 쓰기, 캐시 비우기(FLUSH) | 끝 |
| PCI(`virtio-blk-pci`)와 virtio-mmio(Firecracker, QEMU `microvm`) 둘 다 | 끝 |
| 파일 시스템이 ATA와 virtio-blk를 같은 방식으로 쓰기(`blockdev.rs`) | 끝 |
| ACPI가 없는 기계에서 `poweroff`로 VM 끝내기 | 끝 |
| `cargo run -- microvm`에 디스크, PC 방식은 `MYOS_BLK=virtio`로 고르기 | 끝 |
| 전체 시험을 virtio-blk 디스크로 돌리기 | 끝 (`MYOS_BLK=virtio`, PVH) |
| 루트 파일 시스템을 디스크 이미지로 넘겨받기, 페이지 캐시 | 아직. 지금 `/`는 여전히 램디스크예요 |

## 24단계에서 한 것

- **virtio-blk 드라이버** (`kernel/src/virtio_blk.rs`): 18단계와 23단계에서 만든 virtio 공통 부분(`virtio.rs`)을 그대로 써요. 그래서 PCI와 virtio-mmio를 같은 코드로 다뤄요. 요청 하나는 설명서 사슬 하나예요: **머리 16바이트(종류, 섹터 번호) → 데이터 페이지들 → 상태 1바이트**. 읽기면 데이터 칸에 "장치가 쓴다" 표시를 해요. 한 번에 최대 128 KiB(255섹터)까지 보내요.
- **폴링으로 기다리기**: 지금은 요청을 하나 보내고, 장치가 used 링에 돌려줄 때까지 들여다봐요. ATA 드라이버와 같은 방식이라 파일 시스템 쪽은 바뀌지 않아요. 인터럽트를 쓰지 않으니 MSI-X도 IRQ 선도 필요 없어요.
- **바운스 버퍼**: 데이터는 미리 잡아 둔 4 KiB 페이지 32개를 거쳐요. 장치는 물리 주소로 메모리를 읽고 쓰는데, 파일 시스템이 넘기는 버퍼는 물리 주소가 이어져 있다는 보장이 없어서요.
- **디스크 하나로 보기** (`kernel/src/blockdev.rs`): `Disk`가 ATA나 virtio-blk를 감싸요. MyFS(`diskfs.rs`, 옛 형식 `diskfs1.rs`)는 이제 `Disk`만 봐요. 디스크를 찾는 순서는 virtio-blk(명령줄의 virtio-mmio, 그다음 PCI) → ATA예요. PCI 장치 목록을 디스크보다 먼저 훑도록 순서를 바꿨어요.
- **ACPI 없는 `poweroff`** (`kernel/src/syscall.rs`): microVM에는 전원 끄기 장치가 없어요. 디스크를 내린 뒤 i8042 리셋(포트 0x64에 0xFE)을 보내요. Firecracker는 이것을 "게스트가 끝났다"로 받아요. 그래도 안 꺼지면 빈 인터럽트 표로 CPU를 일부러 리셋해요(triple fault). 실행기는 `microvm`에 `-no-reboot`를 줘서 QEMU가 리셋 대신 끝나게 해요. ACPI가 있는 PC에서는 예전 그대로예요.
- 디스크가 없을 때의 경고를 시리얼에도 적어요. 화면이 없는 microVM에서도 보여요.
- **실행기** (`src/main.rs`): `cargo run -- microvm`은 데이터 디스크를 `virtio-blk-device`로 붙여요(`MYOS_DISK=""`면 디스크 없이). `bios`, `uefi`, `pvh`는 기본이 지금처럼 IDE이고, `MYOS_BLK=virtio`면 `virtio-blk-pci`예요.
- `uname -r`은 `24.0-ferrox`, 상태 줄은 `Ferrox stage 24`예요.

## 24단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| virtio-blk 드라이버 | `kernel/src/virtio_blk.rs`, `kernel/src/virtio.rs` | `dmesg \| grep virtio-blk` |
| ATA·virtio-blk를 감싸는 `Disk` | `kernel/src/blockdev.rs`, `kernel/src/diskfs.rs`, `kernel/src/diskfs1.rs`, `kernel/src/vfs.rs` | `df /disk` |
| ACPI 없는 `poweroff` | `kernel/src/syscall.rs`, `kernel/src/smp.rs` | `cargo run -- microvm`에서 `poweroff` |
| 실행기 | `src/main.rs` | `MYOS_BLK=virtio cargo run -- pvh` |
| 시험 | `tools/run_tests.py` | `python3 tools/run_tests.py` |

## 24단계 돌려 보기

```
cargo run -- microvm                          # /disk가 virtio-blk(virtio-mmio)
MYOS_BLK=virtio cargo run -- pvh              # /disk가 virtio-blk-pci
MYOS_DISK= cargo run -- microvm               # 디스크 없이
```

Firecracker에서는 `drives`에 디스크 이미지 하나를 주면 돼요. Ferrox는 virtio-mmio의 첫 블록 장치를 `/disk`로 써요. 이 조합은 아직 진짜 Firecracker로 시험하지 못했어요(KVM이 없어서요).

## 잰 숫자

이 컴퓨터에는 여전히 KVM이 없어요. 그래서 아래 숫자는 모두 **QEMU 8.2.2의 TCG(소프트웨어 흉내)** 값이에요. 클라우드 리눅스 VM(CPU 4개), QEMU 메모리 512 MiB예요.

**디스크 속도**: Ferrox 안에서 `dd`로 16 MiB 파일을 64 KiB씩 쓰고 `sync`한 뒤 다시 읽었어요. 표의 값은 `dd`가 적은 속도이고, 세 번 켜서 잰 중앙값이에요. 파일(16 MiB)이 MyFS 블록 캐시(4 MiB)보다 커서 읽기는 대부분 디스크에서 와요.

| 켜는 방법 | 디스크 | 쓰기 | 읽기 |
|---|---|---|---|
| `pvh` | IDE(ATA) | 1.50 MiB/s | 3.67 MiB/s |
| `pvh`, `MYOS_BLK=virtio` | virtio-blk-pci | **9.43 MiB/s** | **16.91 MiB/s** |
| `microvm` | virtio-blk(virtio-mmio) | 8.97 MiB/s | 15.30 MiB/s |

- 같은 `pvh`에서 virtio-blk가 ATA보다 쓰기 약 6.3배, 읽기 약 4.6배 빨랐어요. ATA는 섹터마다 포트로 2바이트씩 옮기고, virtio-blk는 128 KiB를 한 번에 메모리로 주고받아서예요.
- TCG 숫자라서 KVM에서의 속도는 아니에요.

**부팅 시간**: `tools/boot_time.py` 3번의 중앙값이에요. 이제 `microvm`도 디스크를 붙이고 MyFS를 마운트한 뒤의 시간이에요.

| 켜는 방법 | 로그인 화면까지 | 커널 안 (`[boot]`) | 쓰는 메모리 |
|---|---|---|---|
| `microvm`, 카드 + DHCP + virtio-blk 디스크 (기본) | **0.572초** | 434.3 ms | 193.7 MiB |
| `pvh` (보통 PC 장치, IDE 디스크) | 0.787초 | 665.9 ms | 193.6 MiB |

- 23단계 기본 `microvm`(디스크 없음)은 0.460초 / 404.4 ms였어요. 디스크를 붙이고 마운트하면서 로그인까지 약 0.11초 늘었어요.
- `microvm`에서 `poweroff`를 하면 QEMU가 0.06초 만에 끝났어요(4 MiB를 쓴 뒤 한 번 잰 값).

## 자동 테스트 (262개)

- **virtio-blk (7개)**: QEMU `microvm`으로 두 번, `pvh` + `MYOS_BLK=virtio`로 한 번 켜서 봐요.
  - `microvm` 첫 부팅: virtio-mmio 블록 장치를 찾고 새 디스크를 포맷해서 `/disk`에 마운트(#1)하는지, 4 MiB 파일을 쓰는지, `poweroff`로 디스크를 정리하고 VM이 끝나는지 (3개)
  - `microvm` 두 번째 부팅: 깨끗하게 내려졌다는 경고 없이 마운트(#2)되는지, 파일이 남아 있고 `md5sum -c`가 맞는지 (2개)
  - `pvh` + `virtio-blk-pci`: PCI 블록 장치를 찾는지, 4 MiB 파일을 쓰고 `md5sum`이 맞는지 (2개)
- **디스크 없는 `microvm` (1개, 23단계 시험에 더함)**: 디스크 없이도 로그인까지 가고 파일은 램에만 둔다는 줄이 나오는지

결과: 254 + 8 = 262개 가운데 이 컴퓨터에 OpenSSH 클라이언트가 없어 ssh·TLS 40개는 건너뛰고 222개를 돌렸어요.

| 켜는 방법 | 결과 |
|---|---|
| BIOS | **222/222** |
| PVH | **222/222** |
| UEFI | 221/222 (`csched` 스케줄러 시험 하나) |
| PVH, 데이터 디스크를 virtio-blk로 (`MYOS_BLK=virtio`) | 221/222 (`csched` 스케줄러 시험 하나) |

`csched` 시험은 22·23단계 때처럼 TCG에서 가끔 실패해요(23단계에서 원래 코드도 8번 중 6번 통과). 이번에 실패한 것도 그 시험 하나뿐이었어요.

## 지금의 한계 (24단계)

- **한 번에 요청 하나, 폴링**이에요. 요청을 여러 개 띄워 두거나 인터럽트로 깨우지 않아요. 디스크 락을 쥔 채로 기다려서, 기다리는 동안 다른 디스크 일은 멈춰요.
- **`/`는 여전히 램디스크**예요. 루트 파일 시스템을 디스크 이미지로 받는 일, 파일 시스템과 따로 있는 페이지 캐시는 남았어요. MyFS의 블록 캐시(4 MiB)는 그대로예요.
- **진짜 Firecracker와 KVM에서는 아직 안 켜 봤어요.** QEMU `microvm`의 virtio-mmio로만 시험했어요.
- `/proc/partitions`와 `/proc/mounts`에서는 virtio-blk도 예전처럼 `hdb`라고 보여요.
- 읽기 전용 디스크(`VIRTIO_BLK_F_RO`)는 알아보지만, 그 위의 MyFS는 마운트할 때 써야 해서 아직 못 붙여요.

## 다음에 해 볼 만한 것

- **Cloud Hypervisor·Kata 게스트로도 시험**(A4).
- **KVM이 있는 컴퓨터에서 Firecracker로 켜고 부팅 시간과 디스크 속도 재기.**
- 요청 여러 개를 띄워 두고 인터럽트로 끝을 알기, 루트 파일 시스템을 디스크에서.

---

[← 단계 목록](README.md) · [23단계 →](stage-23.md)
