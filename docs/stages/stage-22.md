[← 단계 목록](README.md) · [21단계 →](stage-21.md)

# 22단계: 펌웨어 없이 켜기(PVH)와 부팅 시간 재기

21단계까지 Ferrox는 언제나 **펌웨어(BIOS나 UEFI) → 부트로더 → 커널** 순서로 켜졌어요. 에이전트 샌드박스가 쓰는 Firecracker 같은 microVM에는 펌웨어가 없어요. VM 관리자가 커널 파일을 메모리에 직접 넣고 커널 첫 줄로 바로 뛰어요. 22단계의 목표는 **그렇게 켜지는 것**과, **켜지는 데 얼마나 걸리는지 재는 것**이에요. [로드맵](../ROADMAP.md)의 A1이에요.

그 방법이 **PVH**예요. 커널 파일에 "Xen"이라는 ELF 노트 하나를 넣어 32비트 진입 주소를 알려 주면, QEMU(`-kernel`)와 Firecracker가 커널과 램디스크를 메모리에 올리고 그 주소로 뛰어요. 메모리 지도, 램디스크 위치, 커널 명령줄은 `hvm_start_info`라는 표 하나로 넘어와요.

```
$ cargo run -- microvm
[run] microvm으로 바로 켜기(PVH): .../ferrox-vmlinux
[pvh] 펌웨어 없이 PVH로 켜졌어요: hvm_start_info 0xf5a00, 메모리 지도 6칸, 물리 메모리 1 GiB 매핑, 램디스크 10800 KiB, 명령줄 ""
...
[boot] kernel entry -> first program: 422.638 ms, memory in use 197088 KiB of 510484 KiB, path pvh
...
ferrox login:
```

## 진행 상황

| 할 것 | 상태 |
|---|---|
| PVH 진입점: ELF 노트, 32비트 → 64비트 전환, 임시 페이지 테이블 | 끝 |
| `hvm_start_info`를 부트로더의 `BootInfo`로 바꿔서 나머지 커널은 그대로 쓰기 | 끝 |
| QEMU `pvh`(보통 PC 장치에 펌웨어만 건너뛰기), `microvm`(PCI·ACPI 없는 작은 기계) 실행 방식 | 끝 |
| 커널이 스스로 부팅 시간과 메모리를 재서 알리기(`[boot]` 줄) | 끝 |
| 부팅 시간 재는 도구(`tools/boot_time.py`), 자동 테스트에 넣기 | 끝 |
| KVM에서 켜기 | 실행 방식만 넣음. 이 단계를 만든 컴퓨터에 KVM이 없어서 아직 못 재 봤어요 |

## 22단계에서 한 것

- **PVH 진입점** (`kernel/src/pvh.rs`, 새로 씀): 커널 파일에 `.note.Xen` 노트(`XEN_ELFNOTE_PHYS32_ENTRY`)를 넣었어요. VM 관리자는 32비트 보호 모드, 페이징 꺼진 상태로 `pvh_start32`에 뛰어요. 여기서 임시 GDT를 올리고, 페이지 테이블 다섯 장으로 낮은 1 GiB를 그대로(물리 = 가상) 잇고 커널이 사는 `0xffffffff80000000`을 실제로 올라간 `0x200000`에 이은 뒤, 64비트 롱 모드로 넘어가요. 그다음은 러스트 코드예요.
- **부트로더 없이도 같은 커널**: 부트로더 0.11은 커널에 `BootInfo`(메모리 지도, 물리 메모리 창, 램디스크, RSDP)를 넘겨줘요. PVH 쪽은 `hvm_start_info`의 E820 메모리 지도로 그것을 직접 만들어요. 모든 RAM을 `0x4000_0000_0000`에 2 MiB 페이지로 잇고(부트로더와 같은 곳), 커널과 램디스크가 앉은 곳은 빼고 쓸 수 있는 메모리로 넘겨요. 그래서 `kernel_main` 아래는 하나도 바꾸지 않았어요. ACPI 표(RSDP)는 `hvm_start_info`에 있으면 그것을, 없으면 BIOS 영역을 뒤져서 찾아요.
- **커널 파일 하나 더 만들기** (`build.rs`): 지금 커널 ELF는 가상 주소만 적혀 있어서 `-kernel`로 줄 수 없어요. 빌드할 때 프로그램 헤더의 물리 주소(`p_paddr`)를 `0x200000`부터로 고친 사본 `ferrox-vmlinux`를 만들어요. 램디스크(`ferrox-initrd`)는 원래 것을 그대로 써요. `cargo run -- images`가 두 파일 위치를 알려 줘요.
- **실행 방식 두 개** (`src/main.rs`): `cargo run -- pvh`는 지금까지와 같은 장치(ATA 데이터 디스크, virtio-net, CPU 4개)에 펌웨어의 디스크 부팅만 건너뛰어요. `cargo run -- microvm`은 QEMU의 `microvm` 기계예요. PCI, ACPI, 옵션 ROM이 없고 시리얼, 인터럽트 컨트롤러, 타이머, RTC만 있어요. Firecracker에 가장 가까운 기계라서 부팅 시간을 여기서 재요. `MYOS_ACCEL=kvm`을 주면 KVM으로 켜요(`-accel kvm -cpu host`). 자동 테스트를 아직 KVM에서 돌려 보지 않아서 기본은 지금처럼 끔이에요. `tools/boot_time.py`는 `/dev/kvm`이 있으면 KVM으로 재요.
- **부팅 시간 재기** (`kernel/src/pvh.rs`): PVH 진입 첫 줄에서 CPU의 시간 도장(TSC)을 읽어 두고, 첫 사용자 프로그램을 띄우기 직전에 다시 읽어 차이를 `[boot]` 줄로 내보내요. 부트로더로 켰을 때는 `kernel_main` 첫 줄부터 재요. 그때 쓰고 있는 물리 메모리도 같이 적어요. `dmesg | grep boot`로 다시 볼 수 있어요.
- **TSC를 한 번만 재기** (`kernel/src/apic.rs`, `kernel/src/net/mod.rs`, `kernel/src/main.rs`): 지금까지는 네트워크를 켤 때 TSC를 PIT로 50 ms 재고, CPU를 깨우기 전에 TSC를 또 50 ms, APIC 타이머를 또 50 ms 쟀어요. 이제 로컬 APIC를 네트워크보다 먼저 켜고, APIC 타이머를 재는 50 ms 동안 TSC도 같이 재요. 기다리는 시간이 150 ms에서 50 ms로 줄었어요.
- **도구** (`tools/boot_time.py`): QEMU를 여러 번 켜서 "QEMU를 띄운 순간부터 로그인 화면까지"(호스트 시계)와 커널의 `[boot]` 시간, 메모리를 중앙값으로 보여 줘요. `--check`를 주면 예산을 넘을 때 실패해요.
- `uname -r`은 `22.0-ferrox`, 상태 줄은 `Ferrox stage 22`, `man ferrox`와 `/README.txt`에 PVH 부팅을 적었어요.

## 22단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| PVH 진입, `BootInfo` 만들기, 부팅 시간 알리기 | `kernel/src/pvh.rs`, `kernel/src/main.rs` | `cargo run -- microvm` |
| `-kernel`로 줄 커널 파일 | `build.rs` | `cargo run -- images` |
| `pvh`, `microvm` 실행 방식, KVM 켜기 | `src/main.rs` | `cargo run -- pvh` |
| TSC를 APIC 타이머와 같이 재기 | `kernel/src/apic.rs`, `kernel/src/net/mod.rs` | `[boot]` 줄 |
| 부팅 시간 도구와 테스트 | `tools/boot_time.py`, `tools/run_tests.py` | `python3 tools/boot_time.py` |

## 22단계 돌려 보기

```
cargo run -- microvm             # 펌웨어 없는 작은 기계로 켜기(시리얼만, 디스크·네트워크 없음)
cargo run -- pvh                 # 보통 장치 그대로, 펌웨어 없이 켜기
python3 tools/boot_time.py       # microvm, pvh, bios를 3번씩 켜서 시간 재기
MYOS_ACCEL=kvm cargo run -- microvm   # KVM이 있는 리눅스에서
```

## 잰 숫자

이 단계를 만든 컴퓨터에는 KVM이 없어요. 그래서 아래 숫자는 모두 **QEMU 8.2.2가 CPU를 소프트웨어로 흉내 낸(TCG)** 값이에요. KVM보다 몇 배에서 몇십 배 느려요. 클라우드 리눅스 VM(CPU 4개, 메모리 15 GiB), QEMU 메모리 512 MiB, `tools/boot_time.py` 3번의 중앙값이에요.

| 켜는 방법 | 로그인 화면까지 (QEMU를 띄운 때부터) | 커널 안 (`[boot]`) | 쓰는 메모리 |
|---|---|---|---|
| `microvm` (PVH, CPU 1개, 장치 없음) | **0.37초** | 297 ms | 192.5 MiB |
| `pvh` (PVH, 보통 PC 장치, CPU 4개) | 0.90초 | 735 ms | 193.6 MiB |
| `uefi` (OVMF → 부트로더) | 6.61초 | 782 ms | 193.6 MiB |
| `bios` (SeaBIOS → 부트로더) | 16.16초 | 864 ms | 193.6 MiB |
| 참고: 21단계 그대로 `uefi` / `bios` | 7.27초 / 17.29초 | (재는 줄 없음) | |

같은 장치에서 펌웨어만 건너뛰어도(`bios` → `pvh`) 로그인까지 16.16초가 0.90초가 돼요.

- **펌웨어를 건너뛴 효과가 가장 커요.** BIOS로 켜면 SeaBIOS가 부트로더를 읽고, 부트로더가 디스크에서 커널과 램디스크를 읽는 데 대부분의 시간을 써요. PVH는 QEMU가 파일을 메모리에 바로 넣어요.
- **커널 안에서 걸리는 시간**은 microvm이 가장 짧아요. PCI 장치를 찾고, 네트워크(DHCP)를 켜고, CPU 4개를 깨우는 일이 없기 때문이에요.
- **메모리**는 약 192 MiB를 쓰고 있어요. 거의 다 커널 힙이에요. 힙 192 MiB를 켤 때 한꺼번에 잡아서 그래요. 줄이는 일은 아래 "한계"에 적었어요.
- Firecracker의 목표(125 ms)와 비교하려면 KVM에서 재야 해요. 다음 단계에서 KVM이 있는 컴퓨터로 잴 거예요.

## 자동 테스트 (242개)

- **부팅 시간 (3개)**: 커널이 `[boot]` 줄을 내는지(BIOS·UEFI는 `path bootloader`, PVH는 `path pvh`), `microvm`이 로그인 화면까지 켜지는지, 그 시간과 메모리가 예산 안인지(TCG: 로그인 2초, 커널 1.5초, 메모리 256 MiB).
- 전체 테스트는 `python3 tools/run_tests.py pvh`로 **PVH로 켠 채로도** 돌릴 수 있어요.

결과: BIOS(CPU 4개), BIOS(CPU 1개), UEFI, PVH 네 가지 모두 **202/202** 통과했어요(21단계의 239개 + 부팅 시간 3개 = 242개 가운데, 이 컴퓨터에 OpenSSH 클라이언트가 없어서 ssh·TLS 시험 40개는 건너뛰었어요). 처음 돌렸을 때 BIOS와 UEFI에서 스케줄러 시험(`csched`)이 한 번씩 실패했어요. 그 시험만 따로 여러 번 돌려 보니 21단계 코드 그대로도 6번 중 1번 실패했어요. KVM 없이 CPU 4개를 흉내 내면 시간이 들쭉날쭉해서 생기는 일로 보고, 다시 돌린 결과를 적었어요.

## 지금의 한계 (22단계)

- **KVM과 Firecracker에서는 아직 안 켜 봤어요.** KVM이 없는 컴퓨터에서 만들었어요. Firecracker는 `microvm`보다 장치가 더 적어서(RTC, PIT, ACPI가 없을 수 있어요) 손볼 곳이 있을 거예요. 로드맵 A2에서 해요.
- **microvm에서는 CPU 1개, 디스크·네트워크 없음**이에요. ACPI가 없어서 다른 CPU를 못 찾고, virtio-mmio 드라이버가 아직 없어요. 그래서 서비스 관리자 `svd`가 127.0.0.1을 못 열어 시작하지 못해요(로그인과 셸은 돼요).
- **커널 힙을 처음에 192 MiB 다 잡아요.** 작은 VM(128 MiB)에서는 못 켜요. 필요할 때 늘리는 힙으로 바꿔야 해요.
- **부팅 시간에 PIT로 타이머를 50 ms 재는 시간이 들어 있어요.** KVM에서는 CPUID나 kvmclock으로 TSC 속도를 바로 알 수 있어요.

## 다음에 해 볼 만한 것

- **Firecracker에서 켜기**(A2): RTC가 없을 때, 명령줄로 넘어오는 virtio-mmio 장치, ACPI 대신 MP 표로 CPU 찾기.
- **virtio-blk**(A3): microvm과 Firecracker에서 디스크 쓰기.
- **필요할 때 늘리는 커널 힙**: VM 하나당 메모리 줄이기.

---

[← 단계 목록](README.md) · [21단계 →](stage-21.md)
