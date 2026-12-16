[← 단계 목록](README.md) · [24단계 →](stage-24.md)

# 25단계: PIT·PIC 없는 기계에서 켜기 (Cloud Hypervisor 준비)

24단계까지 Ferrox의 시계는 **PIT**(1980년대 PC부터 있던 타이머 칩)이 100 Hz로 울려서 돌았고, 키보드·시리얼·네트워크 카드 인터럽트는 **PIC**(8259 인터럽트 칩)로 받았어요. Firecracker는 KVM이 둘을 흉내 내 줘서 괜찮지만, **Cloud Hypervisor에는 둘 다 없어요.** 있는 것은 I/O APIC, CPU마다 붙은 로컬 APIC, CMOS 시계, 그리고 축소 하드웨어 ACPI 표예요. 25단계는 그런 기계에서도 켜지게 하는 단계예요. [로드맵](../ROADMAP.md)의 A4예요.

```
$ MYOS_LEGACY=off cargo run -- microvm        # QEMU microvm에서 PIT과 PIC을 빼요
[ioapic] PIT이 돌지 않아요. 메모리가 준비되면 I/O APIC과 로컬 APIC 타이머로 켜요
[ioapic] no PIT: TSC 2349 MHz from RTC 1024 Hz, local APIC timer 641959 counts per 10 ms, I/O APIC at 0xfec00000 with 24 pins
[ok] no PIT/PIC: I/O APIC at 0xfec00000 (24 pins), local APIC timer at 100 Hz (TSC 2349 MHz from RTC 1024 Hz), serial input on
...
[ok] DHCP: 10.0.2.15/255.255.255.0 gateway 10.0.2.2 dns 10.0.2.3 (interrupts)
[ok] SMP: 2 CPU(s) online (local APIC at 0xfee00000, AP timer 641959 counts per 10 ms tick)

$ MYOS_LEGACY=off MYOS_ACPI=on MYOS_DISK= MYOS_NET="-nic none" cargo run -- microvm
[smp] ACPI MADT: 로컬 APIC [0, 1], 나는 0
...
# poweroff
[acpi] FADT 0x1ffffe50 (길이 268), 축소 하드웨어 true, _S5_ SLP_TYP Some(5)
[my_os] ACPI sleep control register로 끄기를 보내요(공간 0, 주소 0xfea00200, 값 0x34)
$                                  <- QEMU가 끝나요
```

## 진행 상황

| 할 것 | 상태 |
|---|---|
| PIT이 있는지 보기(카운터가 움직이나) | 끝 |
| PIT 없이 TSC 빠르기 재기: kvmclock, 하이퍼바이저 CPUID, CMOS RTC 1024 Hz, CPUID 0x15/0x16, RTC 초 | 끝. QEMU TCG에서는 RTC 1024 Hz로 시험했어요. kvmclock과 하이퍼바이저 CPUID는 KVM이 있어야 해서 아직 못 돌려 봤어요 |
| 0번 CPU도 로컬 APIC 타이머로 100 Hz | 끝 |
| 장치 인터럽트를 I/O APIC으로(ACPI MADT나 MP 표에서 주소, ISA 바꿔 끼우기 칸) | 끝 |
| ACPI FADT로 전원 끄기: 축소 하드웨어면 잠자기 제어 레지스터, 아니면 PM1a | 끝 |
| 진짜 Cloud Hypervisor와 Kata에서 켜기 | 아직. KVM이 있어야 해요 |

## 25단계에서 한 것

- **PIT이 도는지 보기** (`kernel/src/ioapic.rs`의 `pit_works`): PIT 채널 0을 100 Hz로 맞춘 뒤 카운터를 여러 번 읽어요. 진짜 PIT이면 1 µs 안에 값이 바뀌어요. 없는 포트는 늘 같은 값(QEMU는 0xFFFF)을 돌려줘서, TSC 2억 사이클 동안 안 바뀌면 PIT이 없다고 봐요. PIT이 있으면 24단계와 똑같이 PIC과 PIT으로 돌아요.
- **TSC 빠르기를 다른 데서 알아내기**: PIT이 없으면 50 ms를 잴 기준이 없어요. 그래서 이 순서로 봐요.
  1. **kvmclock**: KVM이면 CPUID 0x40000001의 시계 기능을 보고, 페이지 하나를 KVM에 알려 줘요. KVM이 거기에 적어 주는 배율(`tsc_to_system_mul`, `tsc_shift`)로 TSC 빠르기를 셈해요. 하이퍼바이저 CPUID 0x40000010에 TSC kHz가 있으면 그것을 먼저 써요.
  2. **CMOS RTC 1024 Hz**: RTC의 주기 신호를 켜고 레지스터 C의 표시를 50번(약 49 ms) 세어요. 인터럽트는 쓰지 않아요.
  3. **CPUID 0x15/0x16**: CPU가 알려 주는 TSC와 수정 발진기의 비, 또는 기본 MHz.
  4. **RTC 초**: 초가 두 번 바뀌는 동안을 재요(최대 2초 걸려요).
- **로컬 APIC 타이머로 시계 돌리기** (`kernel/src/apic.rs`): TSC로 10 ms를 기다리며 로컬 APIC 타이머가 몇을 세는지 재고, 0번 CPU에서도 100 Hz로 울려요. 인터럽트 번호는 PIT과 같은 32번이라 시계·스케줄러 코드는 그대로예요. 다른 CPU들(AP)은 14단계부터 원래 로컬 APIC 타이머였어요.
- **I/O APIC** (`kernel/src/ioapic.rs`): 주소는 ACPI MADT(종류 1), ACPI가 없으면 MP 표(종류 2), 둘 다 없으면 0xFEC00000이에요. MADT의 ISA 바꿔 끼우기 칸(종류 2)으로 IRQ 번호와 극성·트리거를 바꿔요. 처음에는 모든 입력을 막고, 쓰는 IRQ만 0번 CPU의 `32 + IRQ`번으로 보내요(PIC과 같은 번호). `pic::unmask`와 `pic::end_of_interrupt`가 I/O APIC 모드면 I/O APIC과 로컬 APIC EOI로 바꿔 불러요. 그래서 시리얼(IRQ 4), virtio-mmio 카드(IRQ 12) 처리 함수는 고치지 않았어요.
- **켜는 순서**: I/O APIC 주소를 매핑하려면 페이지 테이블과 힙이 있어야 해요. 그래서 PIT이 없으면 힙이 준비될 때까지 타이머 없이 가다가, 그 자리에서 I/O APIC과 로컬 APIC 타이머를 켜요.
- **ACPI로 전원 끄기** (`kernel/src/apic.rs`의 `acpi_power_off`): FADT를 찾아서
  - **축소 하드웨어 ACPI**(Cloud Hypervisor, QEMU `microvm` acpi=on)면 FADT의 잠자기 제어 레지스터(I/O 포트 또는 메모리 주소)에 `SLP_TYP << 2 | SLP_EN`을 써요.
  - 아니면 PM1a 제어 블록에 `SLP_TYP << 10 | SLP_EN`을 써요(보통 PC).
  - `SLP_TYP`은 DSDT의 `_S5_` 패키지에서 흔한 모양만 읽어요(AML 해석기는 없어요). 1초 뒤에도 켜져 있으면 예전 방법(QEMU 포트, i8042 리셋)으로 가요.
- **실행기**: `MYOS_LEGACY=off`면 `microvm`에서 PIT과 PIC을 빼요. `MYOS_ACPI=on`이면 ACPI 표를 줘요. 이때 QEMU는 ACPI 표를 펌웨어(qboot)로 메모리에 놓아서 옵션 ROM을 켜요.
- `uname -r`은 `25.0-ferrox`, 상태 줄은 `Ferrox stage 25`예요.

## 25단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| PIT 확인, TSC 재기, I/O APIC | `kernel/src/ioapic.rs` (새 파일), `kernel/src/pic.rs` | `dmesg \| grep ioapic` |
| 로컬 APIC 타이머를 TSC로 재기, MADT·MP 표의 I/O APIC, FADT 전원 끄기 | `kernel/src/apic.rs`, `kernel/src/syscall.rs` | `poweroff` |
| 켜는 순서 | `kernel/src/main.rs` | 부팅 줄 `no PIT/PIC` |
| 실행기 | `src/main.rs` | `MYOS_LEGACY=off cargo run -- microvm` |
| 시험 | `tools/run_tests.py` | `python3 tools/run_tests.py` |

## 25단계 돌려 보기

```
MYOS_LEGACY=off cargo run -- microvm                                   # PIT·PIC 없이
MYOS_LEGACY=off MYOS_ACPI=on MYOS_DISK= MYOS_NET="-nic none" cargo run -- microvm   # + 축소 하드웨어 ACPI
```

Cloud Hypervisor에서는 `--kernel`에 `ferrox-vmlinux`(PVH)를 주면 돼요. 이 조합은 아직 진짜 Cloud Hypervisor로 시험하지 못했어요(KVM이 없어서요).

## 잰 숫자

이 컴퓨터에는 KVM이 없어서 모두 QEMU TCG(소프트웨어 CPU)로 잰 숫자예요. `tools/boot_time.py -n 3`, 3번 평균이에요.

| 방식 | 로그인까지 | 커널 시작부터 로그인까지 | 메모리 |
|---|---|---|---|
| microvm (PIT·PIC 있음) | 0.564초 | 496.9 ms | 193.7 MiB |
| microvm, `MYOS_LEGACY=off` (PIT·PIC 없음) | 0.644초 | 568.5 ms | 193.7 MiB |
| pvh | 0.866초 | 687.5 ms | 193.6 MiB |

- PIT이 없으면 로그인까지 0.080초 늦었어요. 켤 때 TSC를 RTC로 약 49 ms, 로컬 APIC 타이머를 10 ms 재는 시간이 더 들어요.
- RTC 1024 Hz로 잰 TSC: 2344, 2349 MHz(두 번 켠 값).
- ACPI 끄기: QEMU `microvm` acpi=on에서 FADT의 잠자기 제어 레지스터(메모리 0xFEA00200)에 0x34를 쓰면 QEMU가 끝나요.

## 자동 테스트 (270개)

모두 270개예요(25단계에서 8개 더함). ssh 클라이언트가 없어서 ssh·TLS 시험 40개는 건너뛰어요(통과로 셈).

| 방식 | 결과 |
|---|---|
| pvh | 230/230 |
| bios | 230/230 |
| uefi | 229/230 (csched 공정성 1개. 24단계 전부터 TCG에서 가끔 실패해요) |

25단계 새 시험(8개, `microvm -smp 2`):

1. PIT이 없는 것을 알아채고 I/O APIC과 로컬 APIC 타이머로 켜요(TSC는 RTC 1024 Hz로).
2. 시리얼 콘솔 로그인(시리얼 IRQ 4가 I/O APIC으로).
3. DHCP가 인터럽트로 되고 CPU 2개가 켜져요.
4. `sleep 3`이 호스트 시계로 2.5~5초예요(타이머 빠르기 확인).
5. `/disk`에 쓰기, `nproc`이 2예요.
6. `poweroff`로 VM이 끝나고 디스크가 깨끗하게 닫혀요.
7. ACPI를 켜면 CPU와 I/O APIC을 MADT에서 찾고 로그인돼요.
8. ACPI `poweroff`는 잠자기 제어 레지스터로 끝나요(i8042로 가지 않아요).

## 지금의 한계 (25단계)

- **진짜 Cloud Hypervisor·Kata·KVM에서는 아직 안 켜 봤어요.** QEMU `microvm`에서 PIT·PIC을 빼고 흉내만 냈어요. kvmclock과 하이퍼바이저 CPUID로 재는 길은 KVM이 있어야 돌아가서 시험하지 못했어요.
- **Cloud Hypervisor의 장치는 virtio-pci예요.** Ferrox는 PCI를 0xCF8 포트로 읽어요. Cloud Hypervisor도 이 포트를 주는 것으로 알지만 확인하지 못했어요. PCI 장치의 옛 인터럽트 선(INTx)을 I/O APIC으로 받는 길은 없어요(virtio-net은 MSI-X, virtio-blk는 폴링이라 지금은 쓰지 않아요).
- **ACPI는 표만 읽어요.** AML 해석기가 없어서 DSDT에만 적힌 장치(QEMU `microvm` acpi=on의 virtio-mmio 장치 등)는 못 찾아요. 그래서 ACPI 시험은 디스크와 네트워크 카드 없이 켜요.
- PIT이 있는 기계(지금까지의 모든 방식)는 예전처럼 PIC으로 돌아요. 장치 인터럽트를 여러 CPU에 나누는 일은 남았어요.

## 다음에 해 볼 만한 것

- **KVM이 있는 컴퓨터에서 Firecracker, Cloud Hypervisor, Kata로 켜고 부팅 시간 재기.**
- 루트 파일 시스템을 디스크 이미지로 받기(A3의 나머지).
- B단계: 동적 링크(ld.so), Python, git.

---

[← 단계 목록](README.md) · [24단계 →](stage-24.md)
