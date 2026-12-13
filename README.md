# my_os: 직접 만드는 OS 1단계

BIOS 부트로더가 우리 Rust 커널을 메모리에 올리고, 커널이 화면에 글자를 찍는 데까지 가는 아주 작은 운영체제예요.

![QEMU에서 부팅한 화면](boot-screenshot.png)

## 부팅 과정 한눈에 보기

1. **BIOS:** 컴퓨터(여기선 QEMU)가 켜지면 BIOS가 디스크 첫 섹터의 부트로더를 실행해요.
2. **부트로더 (`bootloader` 크레이트):** CPU를 16비트 모드에서 64비트 모드로 바꾸고, 페이지 테이블을 만들고, 커널 ELF 파일을 메모리에 올린 다음 커널로 점프해요.
3. **커널 (`kernel_main`):** 여기서부터 우리 코드예요. 시리얼 포트를 초기화하고, 화면을 지우고, 인사말을 출력한 뒤 `hlt`로 쉬어요.

## 준비물

모든 OS 공통으로 다음 두 가지가 필요해요.

1. **Rust:** [rustup](https://rustup.rs)으로 설치해요. 이 폴더의 `rust-toolchain.toml` 덕분에 알맞은 nightly 버전과 구성 요소는 처음 빌드할 때 자동으로 설치돼요.
2. **bootimage:** 커널과 부트로더를 합쳐 부팅 디스크 이미지를 만드는 도구예요.

```
cargo install bootimage
```

그리고 OS별로 QEMU(가상 컴퓨터)를 설치해요.

- **macOS:** `brew install qemu`
- **Linux (Ubuntu/Debian):** `sudo apt install qemu-system-x86`
- **Linux (Fedora):** `sudo dnf install qemu-system-x86`
- **Windows:** [qemu.org](https://www.qemu.org/download/#windows)에서 설치 프로그램을 받아 설치하고, 설치 폴더(보통 `C:\Program Files\qemu`)를 PATH 환경 변수에 추가해요. WSL2를 쓰고 있다면 Linux 방법을 그대로 따라도 돼요.

Apple Silicon Mac에서도 그대로 돼요. QEMU가 x86_64 CPU를 흉내 내기 때문이에요.

## 빌드하고 실행하기

이 폴더에서 아래 명령 하나면 빌드부터 실행까지 돼요.

```
cargo run
```

QEMU 창이 열리고 초록색 인사말이 보이면 성공이에요. 터미널에는 시리얼 포트로 보낸 한국어 메시지가 찍혀요. 끝내려면 QEMU 창을 닫거나 터미널에서 Ctrl+C를 눌러요.

창 없이 터미널에서만 확인하고 싶다면:

```
cargo run -- -display none
```

디스크 이미지만 만들려면 `cargo bootimage`를 써요. 결과물은 `target/x86_64-my_os/debug/bootimage-my_os.bin`이에요. 이 파일을 USB에 그대로 써서 BIOS(레거시 부팅)를 지원하는 실제 PC로 부팅할 수도 있지만, 디스크를 잘못 고르면 데이터가 지워지니 충분히 익숙해진 다음에 해 보세요.

## 파일 설명

| 파일 | 하는 일 |
|---|---|
| `Cargo.toml` | 프로젝트 정보와 의존성(`bootloader`), QEMU 실행 옵션 |
| `rust-toolchain.toml` | 부팅을 확인한 nightly Rust 버전 고정 |
| `.cargo/config.toml` | 우리 타깃으로 빌드하고, `core`를 직접 빌드하고, `cargo run`을 bootimage로 연결 |
| `x86_64-my_os.json` | 커널용 타깃 정의: OS 없음, 레드존 끔, SSE 끔, 패닉 시 중단 |
| `src/main.rs` | 진입점 `kernel_main`과 패닉 핸들러 |
| `src/vga.rs` | 0xb8000 화면 메모리에 글자를 쓰는 출력기, `print!`/`println!` 매크로 |
| `src/serial.rs` | COM1 시리얼 포트 출력, `serial_println!` 매크로 |
| `src/port.rs` | x86 I/O 포트를 읽고 쓰는 `inb`/`outb` |
| `src/lock.rs` | 전역 출력기를 보호하는 간단한 스핀락 |

타깃 정의에서 레드존과 SSE를 끄는 이유는 2단계와 관련이 있어요. 인터럽트가 들어오면 CPU가 현재 스택 바로 아래에 값을 쓰는데, 레드존(함수가 스택 아래 128바이트를 몰래 쓰는 최적화)이 켜져 있으면 그 값을 덮어써 버려요. SSE 레지스터도 인터럽트마다 저장해야 해서 커널에서는 보통 꺼요.

## 직접 해 보기

- `src/main.rs`의 `panic!("test panic");` 주석을 풀고 다시 실행해 보세요. 빨간 바탕의 패닉 메시지가 나와요.
- `println!`을 30번쯤 반복해서 화면이 위로 스크롤되는지 보세요.
- `vga.rs`의 색을 바꿔 보세요. 화면에는 ASCII만 나오고, 한글은 VGA 글꼴에 없어서 ■로 바뀌어요. 시리얼 출력에서는 한글이 그대로 보여요.

## 다음 단계 (2단계)에서 할 일

- **인터럽트:** CPU 예외(0으로 나누기, 잘못된 메모리 접근 등)를 받는 IDT를 만들고, 커널이 죽지 않고 원인을 출력하게 해요. 더블 폴트용 별도 스택(TSS)도 준비해요.
- **타이머와 키보드:** 인터럽트 컨트롤러(PIC)를 설정해서 타이머 틱과 키보드 입력을 받아요. 누른 키가 화면에 찍히게 만들어요.
- **페이징:** 부트로더가 넘겨준 메모리 지도(`boot_info.memory_map`)로 빈 물리 메모리를 관리하고, 페이지 테이블을 직접 다뤄서 가상 메모리를 매핑해요. 그 위에 힙을 만들면 `Vec`이나 `Box`도 쓸 수 있어요.

## 문제가 생기면

- **빌드가 낯선 오류로 실패하면:** `rust-toolchain.toml`의 nightly 날짜를 바꾸지 않았는지 확인해요. 고정된 날짜로는 2026년 12월 11일에 부팅을 확인했어요.
- **`bootimage`를 찾을 수 없다고 나오면:** `cargo install bootimage`를 실행하고, `~/.cargo/bin`이 PATH에 있는지 확인해요.
- **`qemu-system-x86_64`를 찾을 수 없다고 나오면:** QEMU 설치 폴더를 PATH에 추가했는지 확인해요(특히 Windows).
