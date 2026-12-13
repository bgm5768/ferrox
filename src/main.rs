//! my_os: 직접 만드는 OS 1단계.
//!
//! 부트로더가 CPU를 64비트 모드로 준비해 놓고 `_start`로 점프하면
//! 여기서부터 우리 코드가 실행돼요. 운영체제가 없으니 표준 라이브러리도,
//! main 함수도 없어요.

#![no_std] // std는 파일, 스레드 같은 OS 기능에 기대므로 쓸 수 없어요. core만 써요.
#![no_main] // 보통의 main 진입 과정(런타임 초기화)이 없어서 직접 _start를 만들어요.

mod lock;
mod port;
mod serial;
mod vga;

use bootloader::{entry_point, BootInfo};
use core::panic::PanicInfo;
use vga::{Color, WRITER};

// 부트로더에게 "커널 시작 함수는 kernel_main이에요"라고 알려 줘요.
// 이 매크로가 진짜 진입점(_start)을 만들고, 함수 모양(인자 타입)이 맞는지도 검사해요.
entry_point!(kernel_main);

/// 커널의 시작점. 부트로더가 CPU를 64비트 모드로 바꾸고 여기로 점프해요.
/// boot_info에는 부트로더가 알아낸 정보(사용 가능한 메모리 지도 등)가 들어 있어요.
/// 2단계 페이징에서 이 정보를 쓸 거예요.
/// -> ! : 이 함수는 절대 돌아가지 않아요. 돌아갈 곳이 없으니까요.
fn kernel_main(boot_info: &'static BootInfo) -> ! {
    serial::init();
    WRITER.lock().clear_screen();

    println!("Hello from my_os!");
    println!("The kernel is running in 64-bit long mode.");
    println!();
    print_cpu_vendor();
    println!("Memory regions from the bootloader: {}", boot_info.memory_map.len());
    println!("1 + 2 = {}", 1 + 2);

    {
        let mut w = WRITER.lock();
        w.set_color(Color::Yellow, Color::Blue);
    }
    println!(" Stage 1 done: boot + text output ");
    WRITER.lock().set_color(Color::LightGreen, Color::Black);

    serial_println!("[my_os] 커널 부팅 성공! 화면에 인사말을 출력했어요.");

    // 패닉 처리를 시험해 보려면 아래 줄의 주석을 풀어 보세요.
    // panic!("test panic");

    halt_forever()
}

/// CPUID 명령으로 CPU 제조사 이름을 읽어서 출력해요. (예: "GenuineIntel")
fn print_cpu_vendor() {
    let r = core::arch::x86_64::__cpuid(0);
    let mut name = [0u8; 12];
    name[0..4].copy_from_slice(&r.ebx.to_le_bytes());
    name[4..8].copy_from_slice(&r.edx.to_le_bytes());
    name[8..12].copy_from_slice(&r.ecx.to_le_bytes());
    println!("CPU vendor: {}", core::str::from_utf8(&name).unwrap_or("?"));
}

/// 할 일이 없으면 hlt 명령으로 CPU를 쉬게 해요.
/// 빈 loop {}는 CPU를 100% 쓰지만, hlt는 다음 인터럽트까지 잠들어요.
fn halt_forever() -> ! {
    loop {
        unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
    }
}

/// 패닉이 나면 여기로 와요. std가 없으니 이 함수를 꼭 직접 만들어야 해요.
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    WRITER.lock().set_color(Color::White, Color::Red);
    println!("KERNEL PANIC: {}", info);
    serial_println!("[my_os] 커널 패닉: {}", info);
    halt_forever()
}
