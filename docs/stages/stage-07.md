[← 단계 목록](README.md) · [← 8단계](stage-08.md) · [6단계 →](stage-06.md)

# 7단계: UEFI와 프레임버퍼

> 아래부터는 7단계 README예요. 7단계 기능은 8단계에서도 모두 그대로 돼요. 셸만 바뀌어서, 예전 `echo 글 > 파일`은 이제 어떤 명령에나 쓸 수 있는 `>`가 해 줘요.

6단계까지의 OS는 옛 BIOS 방식으로 부팅하고, 화면은 VGA 텍스트 모드(80x25 글자칸)였어요. 7단계에서는 **부트로더를 UEFI용으로 바꾸고**, 화면을 **픽셀 단위 프레임버퍼**로 바꿨어요. 다음 단계에서 그림, 마우스, 창을 그리려면 픽셀을 직접 칠할 수 있어야 하거든요.

- 부트로더를 `bootloader` 0.9에서 **0.11**로 바꿨어요. 같은 커널로 **UEFI 이미지와 BIOS 이미지**가 둘 다 만들어지고, 둘 다 부팅돼요.
- UEFI 펌웨어(GOP)가 준 **선형 프레임버퍼**(QEMU에서 1280x800, 한 픽셀 4바이트)에 글자를 직접 그려요. 8x16 비트맵 폰트(Spleen, BSD-2 라이선스)를 커널에 넣었어요. 1280x800이면 160x50 글자칸이에요.
- 색 16개, 스크롤, 깜박이는 커서, 위쪽 상태 줄과 패널, 셸의 색 글씨가 6단계와 똑같이 보여요. 시리얼 출력도 그대로예요.
- 부트로더가 주는 **부팅 정보**(메모리 지도, 물리 메모리 위치, 램디스크, 프레임버퍼)에 맞춰 커널을 고쳤어요. 램디스크(initrd)는 이제 커널에 품지 않고 **부트로더가 따로 읽어 와요**.
- `cargo run` 한 줄이면 이미지를 만들고 QEMU를 **OVMF**(QEMU용 UEFI 펌웨어)로 켜요. `cargo run -- bios`는 옛 BIOS로 켜요.
- 6단계의 모든 기능(셸, ps/kill, 사용자 프로그램, 잘못한 프로그램 막기, 디스크, 네트워크)이 UEFI에서 그대로 돼요. 아래 "UEFI에서 다시 확인한 것"에 적었어요.

커널 쪽 외부 크레이트는 여전히 하나뿐이에요(`bootloader_api`, 부팅 정보의 모양만 정의한 작은 크레이트). 디스크 이미지를 만드는 `bootloader` 크레이트는 **내 컴퓨터에서 도는 빌드 도구** 쪽에만 들어가요.

![UEFI로 부팅한 my_os: 상태 줄, 카운터 패널, ps, ping, 디스크 파일](../../screenshots/01-uefi-shell.png)

## 7단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 폴더 구조: 맨 위는 실행 도우미, 커널은 `kernel/`로 | `Cargo.toml`, `build.rs`, `src/main.rs`, `kernel/` | `cargo run` |
| 부트로더 0.11, 부팅 설정(주소 배치) | `kernel/src/main.rs`의 `BOOTLOADER_CONFIG` | 부팅 첫 줄 `booted by UEFI through bootloader 0.11` |
| UEFI와 BIOS 디스크 이미지 만들기, 램디스크 붙이기 | `build.rs` | `cargo run -- images` |
| QEMU와 OVMF 찾아서 켜기 | `src/main.rs` | `[run] UEFI 펌웨어: ...` |
| 프레임버퍼 글자 콘솔 (VGA 텍스트 모드를 대신해요) | `kernel/src/console.rs` (새 파일, `vga.rs`는 지웠어요) | 화면 전체 |
| 8x16 비트맵 폰트와 라이선스 | `kernel/src/font.rs`, `kernel/src/FONT-LICENSE.txt`, `tools/bdf2rs.py` | 화면 글자 |
| 새 메모리 지도 형식, 1 MiB 아래는 쓰지 않기 | `kernel/src/memory.rs` | `[ok] paging ready, ... regions in the UEFI memory map` |
| 램디스크를 부트로더가 읽어 온 곳에서 풀기 | `kernel/src/main.rs`, `kernel/src/fs.rs` | `[ok] RAM disk: 16 files ... the bootloader loaded at 0x688000000000` |
| 커서 깜박임 | `kernel/src/interrupts.rs` (타이머) | 프롬프트 뒤 밑줄 |

## 왜 UEFI인가

BIOS는 1981년 IBM PC 때부터 이어진 방식이에요. 전원을 켜면 CPU가 16비트 리얼 모드로 시작하고, 디스크 첫 섹터(512바이트)를 읽어 실행해요. 부트로더는 거기서 32비트, 64비트 모드로 차례로 넘어가야 해요. 화면도 BIOS 호출로 정하는데, 고해상도 픽셀 모드(VESA)는 기계마다 잘 되기도 하고 안 되기도 해요.

UEFI는 2000년대부터 PC가 쓰는 새 방식이에요.

- **요즘 PC는 대부분 UEFI만 켜요.** 2020년 무렵부터 인텔은 BIOS 호환 모드(CSM)를 빼기 시작했어요. 진짜 PC에서 내 OS를 켜려면 UEFI가 사실상 필요해요.
- **펌웨어가 64비트로 실행해 주고 FAT 파티션의 파일을 읽어요.** 부트로더는 `EFI/BOOT/BOOTX64.EFI`라는 보통 실행 파일이에요. 512바이트 섹터에 욱여넣을 필요가 없어요.
- **GOP(Graphics Output Protocol)가 선형 프레임버퍼를 줘요.** 화면 픽셀이 메모리에 한 줄로 늘어선 영역의 주소, 가로세로, 한 줄의 길이, 색 순서를 알려 줘요. 이번 단계의 목표가 바로 이거예요.
- **메모리 지도도 더 자세해요.** 펌웨어가 쓰는 곳, ACPI 표, 비어 있는 곳을 종류별로 알려 줘요.

VGA 텍스트 모드는 UEFI에서는 쓸 수 없어요(펌웨어가 켜 주지 않아요). 그래서 부트로더 교체와 프레임버퍼 콘솔은 같이 해야 하는 일이었어요.

## 왜 bootloader 0.11인가 (Limine과 비교)

후보는 둘이었어요.

| | bootloader 0.11 | Limine |
|---|---|---|
| 지금까지와의 연결 | 1단계부터 쓴 0.9의 다음 버전이라 개념이 같아요 | 새로 배워야 해요 (Limine 부팅 규약) |
| 커널에 들어가는 것 | `bootloader_api` 하나 (부팅 정보 구조체 정의) | `limine` 크레이트, 또는 요청 구조체를 직접 정의 |
| 이미지 만들기 | Rust 크레이트(`bootloader`)가 `build.rs` 안에서 FAT과 GPT 디스크 이미지를 만들어 줘요. 다른 프로그램이 필요 없어요 | Limine 바이너리를 내려받고 `xorriso` 같은 도구로 ISO를 만들어야 해요 |
| UEFI와 BIOS | 둘 다, 같은 커널로 | 둘 다 |
| 메모리 지도, 물리 메모리 매핑, 램디스크, 스택 크기 | 커널 안의 설정 하나(`BootloaderConfig`)로 정해요 | 비슷하게 돼요 |
| 해상도 고르기, 여러 커널 고르는 메뉴 | 최소 크기만 정할 수 있어요 | 설정 파일로 자세히 돼요 |

`cargo run` 한 줄이 Windows, macOS, Linux에서 똑같이 돌게 하는 게 중요해서 bootloader 0.11을 골랐어요. Limine은 여러 커널을 고르는 메뉴나 정교한 설정이 필요해질 때 다시 볼 만해요.

## 바뀐 것과 그 이유

### 폴더 구조

0.11부터는 디스크 이미지를 만드는 일이 커널 빌드와 분리됐어요. 그래서 폴더가 이렇게 바뀌었어요.

```
os-stage7/
├── Cargo.toml       실행 도우미 크레이트 (내 컴퓨터에서 돌아요)
├── build.rs         사용자 프로그램 빌드 → 램디스크 묶기 → 커널 빌드 → UEFI/BIOS 이미지 만들기
├── src/main.rs      QEMU와 OVMF를 찾아서 켜요 (cargo run 하면 이게 실행돼요)
├── kernel/          커널 (6단계의 src/가 kernel/src/로 왔어요)
│   ├── Cargo.toml
│   ├── x86_64-my_os.json
│   └── src/
├── user/            사용자 프로그램 (6단계와 같아요)
├── rootfs/          램디스크에 들어갈 파일
└── tools/           도우미 도구 (bdf2rs.py가 새로 생겼어요)
```

`bootimage` 도구는 더는 쓰지 않아요. `cargo install bootimage`도 필요 없어요.

### 부팅 설정 (`BOOTLOADER_CONFIG`)

0.9에서는 부트로더가 정해 둔 주소를 그대로 받았어요. 0.11에서는 커널이 원하는 주소를 설정으로 알려 줄 수 있어요. 앞 단계의 배치(물리 메모리 0x4000_0000_0000, 부팅 스택 0x7000_0000_0000)를 그대로 지키도록 정했어요.

```rust
pub static BOOTLOADER_CONFIG: BootloaderConfig = {
    let mut config = BootloaderConfig::new_default();
    config.mappings.physical_memory = Some(Mapping::FixedAddress(0x0000_4000_0000_0000));
    config.mappings.kernel_stack = Mapping::FixedAddress(0x0000_7000_0000_0000);
    config.kernel_stack_size = 128 * 1024;
    config.mappings.dynamic_range_start = Some(0x0000_6800_0000_0000);
    config.mappings.dynamic_range_end = Some(0x0000_6fff_ffff_f000);
    config
};
```

- **물리 메모리 매핑:** 앞 단계처럼 물리 주소 X를 가상 주소 0x4000_0000_0000 + X에서 읽어요. 0.11은 설치된 메모리가 작아도 **적어도 4 GiB까지** 매핑해 줘서, e1000 레지스터처럼 높은 주소의 장치도 이 창으로 보여요(그래도 장치는 캐시를 끄고 따로 매핑해요).
- **부팅 스택:** 0.11은 스택 주소 바로 아래 한 페이지(0x7000_0000_0000)를 **비워 두고**(가드 페이지) 그 위에 128 KiB 스택을 놓아요. 부팅 중 스택이 넘쳐도 조용히 망가지지 않고 폴트가 나요. 태스크마다의 커널 스택(0x6000_0000_0000, 가드 페이지 포함)은 4단계부터 커널이 직접 만들어서 그대로예요.
- **"알아서 정하는" 주소 범위:** 부팅 정보, 프레임버퍼, 램디스크처럼 주소를 정해 주지 않은 것은 부트로더가 이 범위 안에 놓아요. 정해 주지 않으면 0 근처부터 놓아서 **사용자 프로그램 자리(L4 칸 1번)를 차지할 수 있었어요.** 그래서 칸 208~223으로 밀어 뒀어요.

7단계의 가상 주소 배치는 이래요(L4 칸 하나가 512 GiB).

| L4 칸 | 주소 | 쓰는 곳 |
|---|---|---|
| 0 | 0 ~ | 커널 코드와 데이터(0x200000), 부트로더가 남긴 GDT 등 |
| **1** | **0x80_0000_0000 ~** | **사용자 프로그램 전용 (프로세스마다 달라요)** |
| 128, 129 | 0x4000_0000_0000 ~ | 물리 메모리 전체 매핑 (최소 4 GiB라서 칸 둘을 써요) |
| 160 | 0x5000_0000_0000 ~ | 커널 힙 |
| 176 | 0x5800_0000_0000 ~ | 장치 레지스터(MMIO, 캐시 끔) |
| 192 | 0x6000_0000_0000 ~ | 태스크별 커널 스택 (가드 페이지 포함) |
| 208 ~ 223 | 0x6800_0000_0000 ~ | 부트로더가 고른 곳: 부팅 정보, 프레임버퍼, 램디스크(0x688000000000) |
| 224 | 0x7000_0000_0000 ~ | 부팅 스택 128 KiB (그 아래 한 페이지는 가드) |

### 메모리 지도

부트로더가 주는 메모리 지도의 모양이 바뀌었어요(`MemoryRegion { start, end, kind }`). 커널은 `kind == Usable`인 곳만 프레임으로 나눠 줘요. 두 가지를 조심했어요.

- **1 MiB 아래는 나눠 주지 않아요.** UEFI 지도에서는 물리 주소 0번 페이지도 "비어 있음"으로 나와요. 0번 프레임을 받으면 "없음"과 헷갈리기 쉽고, 나중에 CPU 코어를 더 깨울 때 이 영역이 필요해서 비워 뒀어요.
- **영역이 주소 순서대로 오지 않을 수 있어서**, 영역을 넘어갈 때 위치를 처음부터 다시 셉니다.

UEFI 지도는 BIOS 지도보다 훨씬 잘게 나뉘어요(QEMU에서 BIOS는 11개, UEFI는 130개쯤). 부팅할 때 시리얼에 지도 전체를 찍어 두었으니 비교해 보세요. 펌웨어가 부팅 때만 쓰던 메모리(부트 서비스 영역)는 부트로더가 "비어 있음"으로 바꿔 줘서, UEFI에서도 쓸 수 있는 메모리가 BIOS와 거의 같아요(256 MiB 중 BIOS 247 MiB, UEFI 약 242 MiB).

### 램디스크

6단계까지는 램디스크 이미지를 `include_bytes!`로 커널 파일 안에 품었어요. 이제는 `build.rs`가 이미지를 따로 만들고, 부트로더가 디스크 이미지에 같이 넣었다가 메모리에 올린 뒤 그 주소와 길이를 부팅 정보로 알려 줘요(`ramdisk_addr`, `ramdisk_len`). 커널 파일이 작아지고, 사용자 프로그램만 바꿨을 때 커널을 다시 링크하지 않아도 돼요. 형식(`MYOSINIT`)은 그대로예요.

### 인터럽트: 8259 PIC는 그대로

UEFI 펌웨어(OVMF)는 APIC를 켜 두지만, 로컬 APIC를 **"가상 선(virtual wire)" 모드**로 두기 때문에 옛 8259 PIC의 인터럽트가 그대로 CPU에 들어와요. 그래서 PIC를 다시 설정(32~47번으로 옮기기)하는 4단계 코드가 손대지 않고 돌아요. 타이머(PIT 100 Hz), 키보드(IRQ 1), e1000(IRQ 11), 디스크 모두 확인했어요. APIC와 IOAPIC로 바꾸는 일은 CPU 코어를 여러 개 쓰는 단계에서 할게요(코어마다 타이머가 필요해지니까요).

장치 쪽에서 달라진 점 하나: UEFI 펌웨어는 PCI 장치의 주소(BAR)를 BIOS와 다른 곳에 배정해요(QEMU의 e1000이 0x81080000). 6단계의 PCI 코드는 BAR를 읽어서 쓰기 때문에 바뀐 게 없었어요.

## 프레임버퍼 콘솔은 이렇게 동작해요 (`kernel/src/console.rs`)

### 프레임버퍼란

GOP가 알려 주는 건 이런 정보예요.

```
주소       픽셀 영역이 시작하는 곳 (우리 커널에서는 칸 208 근처의 가상 주소)
가로 x 세로 1280 x 800 픽셀
stride     한 줄이 몇 픽셀만큼 떨어져 있는지 (가로보다 클 수 있어요!)
한 픽셀    3바이트 또는 4바이트
색 순서    RGB, BGR(QEMU OVMF), 회색조, 또는 알 수 없음
```

(x, y) 픽셀의 위치는 `주소 + (y × stride + x) × 한 픽셀 바이트`예요. **가로 대신 stride를 써야** 하는 게 중요해요. 진짜 그래픽 카드는 줄 길이를 맞추느라 가로보다 큰 stride를 주는 일이 흔해요. 값이 서로 맞지 않으면(예: stride × 세로 × 바이트가 영역 크기보다 크면) 화면을 쓰지 않고 시리얼만 써요.

QEMU OVMF에서는 1280x800 BGR 4바이트, QEMU BIOS(같은 커널)에서는 1280x720 BGR 3바이트를 받았어요. 둘 다 같은 코드로 그려요.

### 글자 그리기

- **폰트:** [Spleen](https://github.com/fcambus/spleen) 2.1.0의 8x16 글꼴을 CP437(옛 IBM PC 문자표) 배치로 넣었어요. 글자 하나는 16바이트이고, 1바이트가 한 줄 8픽셀이에요(비트 1이면 글자색, 0이면 배경색). `tools/bdf2rs.py`가 BDF 글꼴 파일을 `font.rs`로 바꿔 줘요. 라이선스는 BSD-2-Clause이고 전문이 `kernel/src/FONT-LICENSE.txt`에 있어요(저작권 표시를 같이 배포하면 자유롭게 써도 돼요). CP437이라 VGA 때 쓰던 테두리 문자(─ │ ■)가 같은 번호로 그대로 나와요.
- **글자칸 배열:** 화면을 VGA 때처럼 "글자 + 색" 2바이트짜리 칸의 배열(최대 240x100)로 생각해요. 셸, 상태 줄, 패널 코드는 이 칸에 글자를 넣을 뿐이라 6단계 코드를 거의 그대로 썼어요.
- **바뀐 칸만 다시 그리기:** 콘솔은 화면에 그려 둔 칸을 따로 기억해 두고(`cells`), 새 글자가 같으면 그리지 않아요. 프레임버퍼 메모리는 **읽으면 아주 느려서**(캐시가 안 되는 영역이에요) 절대 읽지 않아요.
- **색:** VGA의 16색을 부팅 때 그 화면의 색 순서(RGB/BGR/회색조)에 맞는 픽셀 값으로 한 번 바꿔 둬요. 그리는 중에는 계산하지 않아요.
- **빠른 길:** 한 픽셀 4바이트인 가장 흔한 경우에는 한 줄 8픽셀을 32비트 쓰기 8번으로 그려요. 처음에는 한 줄 스크롤에 20 ms가 걸려서 스크롤 중간 화면이 찍히곤 했는데, 이걸로 3 ms쯤이 됐어요(QEMU에서).
- **스크롤:** 픽셀을 위로 복사하지 않고, 글자칸 배열을 한 줄 올린 다음 **바뀐 칸만** 다시 그려요. 대부분의 칸은 공백이라 생각보다 빨라요.
- **커서:** 글자칸 맨 아래 두 줄에 밑줄을 그려요. 타이머가 0.5초마다 켜고 꺼요. 글자를 쓰기 전에 지우고 쓴 뒤 다시 그려요.
- **아주 큰 화면:** 가로가 2400픽셀 이상이면 글자를 2배로 키워 그려요(4K 모니터에서 글자가 너무 작지 않게).
- **한글 등:** 폰트에 없는 글자(UTF-8로 여러 바이트인 글자)는 글자 하나당 ■ 하나로 보여요. 시리얼에는 그대로 나가요.

상태 줄은 타이머 인터럽트 안에서 그리기 때문에 잠금을 기다리지 않는 방식으로 그대로 두었어요(6단계와 같아요).

## 빌드하고 실행하기

준비물은 아래 "준비물"을 보세요(Rust, QEMU, OVMF). **이 폴더(맨 위 Cargo.toml이 있는 곳)에서** 실행하세요.

```
cargo run                 # UEFI로 부팅 (OVMF 필요)
cargo run -- bios         # 같은 커널을 옛 BIOS로 부팅 (QEMU에 들어 있는 SeaBIOS, 따로 설치할 것 없어요)
cargo run -- images       # QEMU는 켜지 않고 만들어진 이미지 경로만 알려 줘요 (USB에 쓸 때)
cargo run --release       # 최적화 빌드
cargo run -- uefi -display none   # 모드 뒤에 쓴 것은 QEMU에 그대로 넘겨요
```

처음 빌드는 몇 분 걸려요(부트로더도 같이 빌드해요). 실행 도우미는 이런 일을 해요.

1. `build.rs`가 만든 `my_os-uefi.img`(또는 `my_os-bios.img`)를 부팅 디스크로 붙여요. 이 이미지는 **GPT 디스크 + FAT 파티션** 안에 `EFI/BOOT/BOOTX64.EFI`(부트로더), 커널, 램디스크가 든 모양이에요.
2. 데이터 디스크 `disk.img`(4 MiB)가 없으면 만들어서 두 번째 디스크로 붙여요. 6단계에서 쓰던 `disk.img`를 이 폴더에 복사해 오면 그 파일들이 그대로 보여요.
3. OVMF를 흔히 설치되는 곳에서 찾아요(찾는 곳은 `src/main.rs` 맨 위의 목록). 다른 곳에 있으면 환경 변수로 알려 주세요.
   ```
   OVMF_CODE=/경로/OVMF_CODE.fd OVMF_VARS=/경로/OVMF_VARS.fd cargo run
   ```
   OVMF는 펌웨어 프로그램(CODE)과 설정 저장소(VARS) 두 파일이에요. VARS는 펌웨어가 쓰기도 해서 원본 대신 `target/` 안에 복사해 써요.
4. 6단계와 같이 e1000 카드, QEMU 사용자 네트워크, UDP 5555 → OS의 7번 전달, 시리얼을 이 터미널로 붙여요.

부팅하면 OVMF 로고가 잠깐 보이고 이런 줄들이 나와요.

```
Hello from my_os! Stage 8: booted by UEFI through bootloader 0.11, now with fork, exec and pipes.
[ok] framebuffer 1280x800, 4 bytes/pixel, Bgr, stride 1280 -> 160x50 text cells (8x16 font)
[ok] paging ready, 242 MiB usable RAM (131 regions in the UEFI memory map, highest 0x10000000000), user space = L4 slot 1
[ok] RAM disk: 16 files (275 KiB) unpacked from the initrd the bootloader loaded at 0x688000000000
```

맨 위 상태 줄에 `my_os stage 8 (UEFI 1280x800)`이 보이면 UEFI로 켜진 거예요. `cargo run -- bios`로 켜면 `BIOS 1280x720`이 보여요.

![같은 커널을 BIOS로 켠 화면](../../screenshots/02-bios-boot.png)

## UEFI에서 다시 확인한 것

2026년 12월 11일, QEMU 8.2.2와 OVMF(Ubuntu `ovmf` 패키지)로 디버그와 릴리스 빌드 모두 아래를 확인했어요. 화면은 직접 찍어서 봤어요.

| 기능 | 해 본 것 | 결과 |
|---|---|---|
| 부팅 | UEFI, BIOS 둘 다 | 둘 다 셸까지 와요 |
| 키보드와 셸 | `help`, `ls /bin`, 화면이 넘치게 출력해서 스크롤 | 정상 |
| 프로세스 | `counter &` 두 개, `ps`, `kill`, 앞에서 도는 `counter`에 Ctrl+C | 패널에 숫자가 오르고, 끝나요 |
| 사용자 프로그램 | `hello world` 두 개 | 같은 주소에 서로 다른 값 (주소 공간이 따로) |
| 잘못한 프로그램 | `bad kernel/null/vga/cli/hlt/stack/code/syscall` 8가지 | 7개는 그 프로그램만 끝나고, `syscall`은 EFAULT를 받고 살아요 |
| 커널 스택 가드 | 부팅 때 일부러 넘치게 하는 시험 | 그 태스크만 끝나고 커널은 살아요 |
| 디스크 | `echo ... > /disk/uefi.txt`, `cp /bin/hello /disk/`, 끄고 다시 켜기 | 다시 켠 뒤에도 파일이 있고 `/disk/hello`가 돌아요. **UEFI에서 쓴 파일을 BIOS로 켜서도 읽었어요** |
| 비정상 종료 | QEMU를 그냥 닫고 다시 켜기 | `[!!] disk was not shut down cleanly` 경고 |
| 네트워크 | `ifconfig`, `ping 10.0.2.2`, 내 컴퓨터에서 `udpecho`로 UDP 보내기 | DHCP 10.0.2.15, ping 손실 0%, UDP가 돌아와요 |
| OS 두 대 | 아래 "OS 두 대끼리 ping" | ping `ttl=64`, UDP 에코 |
| 끄기 | `shutdown` | 디스크를 정리하고 QEMU가 꺼져요 |

![잘못한 프로그램: vga, cli, hlt, stack, code는 그 프로그램만 끝나고, syscall은 거절당하고 살아요](../../screenshots/03-bad-programs.png)

![릴리스 빌드: 비정상 종료 경고, 앞에서 도는 counter를 Ctrl+C로 끝내기](../../screenshots/06-release-ctrl-c.png)

## 내 컴퓨터에서 실행하기: 준비물

1. **Rust:** [rustup](https://rustup.rs)으로 설치해요. `rust-toolchain.toml` 덕분에 정해진 nightly와 구성 요소(`rust-src`, `llvm-tools-preview`)는 처음 빌드할 때 자동으로 설치돼요. (6단계까지 쓰던 `bootimage`는 이제 필요 없어요.)
2. **QEMU와 OVMF:**
   - **macOS:** `brew install qemu`. Homebrew의 QEMU에는 UEFI 펌웨어가 같이 들어 있어서(`edk2-x86_64-code.fd`) 따로 설치할 게 없어요. 애플 실리콘(M1 등)에서도 x86_64를 흉내 내서 돌아요(조금 느려요).
   - **Linux (Ubuntu/Debian):** `sudo apt install qemu-system-x86 ovmf`
   - **Linux (Fedora):** `sudo dnf install qemu-system-x86 edk2-ovmf`
   - **Linux (Arch):** `sudo pacman -S qemu-full edk2-ovmf`
   - **Windows:** [qemu.org](https://www.qemu.org/download/#windows)의 Windows용 설치 프로그램으로 설치하면 `C:\Program Files\qemu\share\edk2-x86_64-code.fd`가 같이 들어와요. 설치 폴더를 PATH에 넣거나, `set QEMU=C:\Program Files\qemu\qemu-system-x86_64.exe`처럼 알려 주세요. WSL2라면 Linux 방법을 따라도 돼요.
   - OVMF가 다른 곳에 있으면 `OVMF_CODE`, `OVMF_VARS` 환경 변수로 알려 주세요. OVMF가 없어도 `cargo run -- bios`는 돼요.
3. (선택) `tools/`의 도구, UDP 보내기, 웹 서버에는 Python 3. 패킷을 보려면 Wireshark.

## 진짜 PC에서 USB로 켜 보기

> **⚠️ 경고: USB에 이미지를 쓰면 그 USB에 있던 모든 파일이 지워져요.** 파티션까지 통째로 덮어써요. 꼭 비워도 되는 USB를 쓰고, 쓰기 전에 **장치 이름을 두 번 확인하세요.** 장치를 잘못 고르면 내 컴퓨터의 디스크가 지워질 수 있어요.

1. `cargo run --release -- images`로 UEFI 이미지 경로를 알아내요(`.../out/my_os-uefi.img`).
2. 이미지를 USB에 써요.
   - **가장 안전한 방법 (모든 운영체제):** [balenaEtcher](https://etcher.balena.io)에서 이미지 파일과 USB를 고르고 쓰기. 내장 디스크는 목록에서 숨겨 줘요.
   - **Windows:** [Rufus](https://rufus.ie)에서 장치를 고르고, 이미지를 고르면 "DD 이미지 모드"로 쓰라고 물어요. DD 모드를 고르세요.
   - **Linux:** `lsblk`로 USB 이름(예: `/dev/sdb`, 파티션 번호 없는 이름)을 확인한 뒤
     `sudo dd if=my_os-uefi.img of=/dev/sdX bs=4M status=progress conv=fsync`
   - **macOS:** `diskutil list`로 USB(예: `/dev/disk4`, "external"이라고 나와요)를 확인하고 `diskutil unmountDisk /dev/disk4`, 그다음
     `sudo dd if=my_os-uefi.img of=/dev/rdisk4 bs=4m`
3. PC를 켜면서 부팅 메뉴 키(F12, F11, F8, Esc 등 제조사마다 달라요)를 눌러 USB를 고르세요. 대부분 **Secure Boot를 꺼야** 해요. 우리 부트로더는 마이크로소프트 서명이 없어서, 켜져 있으면 펌웨어가 실행을 거부해요(BIOS 설정에서 끄고, 다 해 본 뒤 다시 켜 두세요).

진짜 PC에서 기대할 수 있는 것과 없는 것:

- **화면과 부팅까지는 될 가능성이 커요.** UEFI와 GOP는 표준이라 프레임버퍼 콘솔이 그대로 동작할 거예요. 상태 줄에 실제 해상도가 나와요.
- **키보드는 PS/2 드라이버뿐이에요.** USB 키보드는 펌웨어의 "USB 레거시 지원(PS/2 흉내)"이 켜져 있어야 돼요. 없으면 셸이 키를 못 받아요. USB 드라이버(xHCI)는 아직 없어요.
- **디스크는 옛 IDE(ATA PIO)만, 네트워크는 인텔 e1000 계열만 알아요.** 요즘 PC의 NVMe/SATA(AHCI) 디스크와 다른 랜카드는 못 찾아서 `/disk`와 네트워크 없이 램디스크만으로 돌아요(`[!!]` 줄이 나와요). 이건 정상이에요.
- 시리얼 포트가 있는 PC라면 시리얼로 부팅 기록을 받아 볼 수 있어요.
- 진짜 하드웨어에서는 시험해 보지 않았어요. QEMU에서만 확인했어요.

## 지금의 한계 (7단계 때)

- **APIC 대신 아직 8259 PIC예요.** OVMF와 대부분의 PC에서 되지만, PIC가 아예 없는 아주 새 기계에서는 타이머가 안 올 수 있어요.
- **해상도는 펌웨어가 정한 대로예요.** 부트로더 0.11은 "최소 크기"만 정할 수 있고, 정하면 그보다 큰 것 중 **가장 큰** 모드를 골라 버려서 일부러 정하지 않았어요.
- **글자만 그려요.** 픽셀을 직접 그리는 함수(선, 사각형)는 다음 단계에서 열어요. 화면을 다 그린 뒤 한 번에 보여 주는 이중 버퍼도 없어서, 아주 빠르게 바뀌면 그리는 중간이 보일 수 있어요.
- **한글과 다른 언어는 ■로 보여요.** 폰트가 CP437 256자뿐이에요.
- **UEFI 런타임 서비스(시계, 변수, 재부팅)는 쓰지 않아요.** 끄기는 6단계처럼 QEMU의 전원 포트로 해요. ACPI가 없어서 진짜 PC에서는 `shutdown`이 전원을 끄지 못할 수 있어요.
- 이어진 한계(6단계까지): IPv4와 작은 TCP 클라이언트만, 디스크 저널링과 캐시가 없고, 사용자 힙이 없고(`fork`/`exec`와 파이프는 8단계에서 생겼어요), CPU 하나만 써요.

## 다음 단계: 그래픽 (7단계 때 적어 둔 계획)

이제 화면이 픽셀이라서 이런 걸 할 수 있어요.

- **그리기:** 점, 선, 사각형, 이미지(BMP) 그리기. 시스템 호출로 사용자 프로그램이 그릴 수 있게 하기.
- **이중 버퍼:** 메모리의 뒤쪽 버퍼에 다 그린 다음 바뀐 부분만 프레임버퍼로 복사해서 깜박임 없애기.
- **마우스 드라이버:** PS/2 마우스(IRQ 12, 3바이트 패킷)를 읽어서 화면에 포인터 그리기.
- **창:** 겹치는 창, 창 옮기기, 맨 앞으로 가져오기, 창마다 따로 그린 뒤 합쳐 그리는 작은 컴포지터. 셸을 창 하나 안에서 돌리기.

## 문제가 생기면

- **`[run] OVMF(UEFI 펌웨어)를 찾지 못했어요`:** 위 "준비물"의 OVMF를 설치하거나 `OVMF_CODE`/`OVMF_VARS`로 경로를 알려 주세요. 급하면 `cargo run -- bios`로 먼저 해 보세요.
- **UEFI 셸(`Shell>`)이나 부팅 메뉴가 뜨고 멈추면:** 펌웨어가 부팅 디스크를 못 찾은 거예요. `target/ovmf-vars-disk.fd`를 지우고 다시 `cargo run` 해 보세요(예전 부팅 순서가 저장돼 있을 수 있어요).
- **화면이 검고 시리얼에 `[console] 프레임버퍼 정보가 이상해요`가 찍히면:** 펌웨어가 준 화면 정보가 맞지 않는 거예요. 그 줄을 보내 주시면 같이 볼게요.
- **`qemu-system-x86_64를 실행할 수 없어요`:** QEMU를 설치하고 PATH에 넣었는지, 아니면 `QEMU` 환경 변수로 경로를 줬는지 확인해요.
- **QEMU가 `Failed to get "write" lock`으로 멈추면:** 다른 QEMU가 같은 `disk.img`를 쓰고 있어요. 두 대를 켤 때는 `MYOS_DISK`로 디스크를 따로 주세요.
- **빌드가 낯선 오류로 실패하면:** `rust-toolchain.toml`의 nightly 날짜(2026-12-11)를 바꾸지 않았는지 확인해요. 폴더를 옮겼다면 `cargo clean` 후 다시 빌드해 보세요.
- **키를 쳐도 아무것도 안 나오면:** QEMU 창을 한 번 클릭해요. 한국어 자판이면 영문 입력 상태로 쳐 보세요.
- **직접 고친 커널이 `PAGE FAULT at 0x6000...`로 멈추면:** 태스크의 커널 스택(16 KiB)이 넘친 거예요. 함수 안에 큰 배열을 지역 변수로 만들지 않았는지 확인해요.
- **`[!!] no network card`가 뜨면:** `MYOS_NET`으로 네트워크를 바꿨다면 `-device e1000,...`이 들어 있는지 확인해요. 다른 카드(`rtl8139`, `virtio-net`)로는 동작하지 않아요.
- **`no DHCP answer yet`이 뜨면:** `socket` 네트워크로 켠 거예요. 8초쯤 지나면 대비용 주소가 붙고, 직접 정하려면 `ifconfig IP MASK GW`를 쳐요.
- **내 컴퓨터에서 보낸 UDP가 안 오면:** OS 안에서 `udpecho`가 도는지(`ps`), 보낸 곳이 `127.0.0.1:5555`인지 확인해요. 다른 프로그램이 UDP 5555를 쓰고 있으면 QEMU가 `Could not set up host forwarding rule`로 멈춰요. 그때는 `src/main.rs`의 5555를 바꿔요.

## 파일 설명 (7단계에서 바뀐 것)

| 파일 | 하는 일 |
|---|---|
| `Cargo.toml`, `src/main.rs` | **실행 도우미**: OVMF 찾기, QEMU 인자 조립, 데이터 디스크 만들기 (새 파일) |
| `build.rs` | **사용자 프로그램 → 램디스크 → 커널 → UEFI/BIOS 이미지** (새로 썼어요) |
| `kernel/Cargo.toml` | 커널 크레이트. 의존성은 `bootloader_api`뿐 |
| `kernel/.cargo/config.toml`, `user/.cargo/config.toml` | `build-std` 설정 (폴더가 나뉘어서 각자 가져요) |
| `kernel/src/main.rs` | 부팅 설정, 부팅 정보 받기(프레임버퍼, 메모리 지도, 램디스크), UEFI/BIOS 알아내기 |
| `kernel/src/console.rs` | **프레임버퍼 글자 콘솔** (새 파일, `vga.rs`를 대신해요) |
| `kernel/src/font.rs`, `kernel/src/FONT-LICENSE.txt` | **8x16 폰트와 라이선스** (새 파일) |
| `kernel/src/memory.rs` | 새 메모리 지도 형식, 1 MiB 아래 건너뛰기 |
| `kernel/src/interrupts.rs` | 타이머에서 커서 깜박이기 |
| `tools/bdf2rs.py` | **BDF 글꼴을 `font.rs`로 바꾸는 도구** (새 파일) |
| 나머지 `kernel/src/*.rs`, `user/`, `rootfs/` | 6단계와 같아요 (`vga::` 대신 `console::`를 불러요) |

---

[← 단계 목록](README.md) · [← 8단계](stage-08.md) · [6단계 →](stage-06.md)
