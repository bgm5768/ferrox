//! GDT(전역 디스크립터 테이블)와 TSS(태스크 상태 세그먼트).
//!
//! 64비트 모드에서는 세그먼트가 거의 쓰이지 않지만, CPU는 여전히 GDT를 요구해요.
//! 우리가 GDT를 직접 만드는 진짜 이유는 두 가지예요.
//!   1. 권한 수준: 코드 세그먼트의 DPL(0 또는 3)이 곧 CPU의 "지금 권한"(CPL)이 돼요.
//!      4단계에서 사용자 모드(링 3)용 코드/데이터 세그먼트를 새로 넣었어요.
//!   2. TSS: 아래 설명처럼 비상 스택과, 사용자 모드에서 커널로 들어올 때 쓸 스택을 알려 줘요.
//! TSS 안의 IST(인터럽트 스택 테이블)에 "비상용 스택" 주소를 적어 두면,
//! 더블 폴트가 났을 때 CPU가 망가진 스택 대신 그 비상 스택으로 갈아타요.
//! 이게 없으면 스택이 넘쳐서(스택 오버플로) 생긴 예외를 처리하다가
//! 또 스택을 못 써서 트리플 폴트가 나고, 컴퓨터가 그냥 재부팅돼 버려요.

use core::arch::asm;
use core::mem::size_of;

/// 더블 폴트 처리에 쓸 IST 번호. CPU는 1~7번을 쓰고, 0은 "IST 안 씀"이에요.
pub const DOUBLE_FAULT_IST: u8 = 1;

/// 세그먼트 선택자: GDT 안의 위치(바이트 단위)예요. 항목 하나가 8바이트라서 8의 배수예요.
/// 사용자용 선택자는 아래 2비트(RPL, 요청 권한)를 3으로 채워서 "링 3에서 쓰는 선택자"로 만들어요.
pub const KERNEL_CODE: u16 = 0x08;
pub const KERNEL_DATA: u16 = 0x10;
pub const USER_DATA: u16 = 0x18 | 3;
pub const USER_CODE: u16 = 0x20 | 3;
pub const TSS_SELECTOR: u16 = 0x28;

/// 64비트 TSS. 하드웨어가 정한 모양 그대로 배치해야 해서 packed로 만들어요.
#[repr(C, packed)]
struct TaskStateSegment {
    _reserved1: u32,
    /// 권한이 낮은 코드(사용자 프로그램)에서 커널로 넘어올 때 쓸 스택.
    /// privilege_stacks[0]이 "링 0으로 들어올 때의 스택"(흔히 rsp0)이에요.
    /// 사용자 모드에서 인터럽트나 시스템 호출이 오면 CPU가 자동으로 이 스택으로 갈아타요.
    /// 사용자 스택은 믿을 수 없으니까요(망가졌거나 일부러 이상한 주소일 수 있어요).
    /// 스케줄러가 사용자 프로세스로 전환할 때마다 그 프로세스의 커널 스택 꼭대기로 바꿔 줘요.
    privilege_stacks: [u64; 3],
    _reserved2: u64,
    /// 인터럽트 스택 테이블 7칸. 여기서 IST 1번은 ist[0]에 있어요.
    ist: [u64; 7],
    _reserved3: u64,
    _reserved4: u16,
    io_map_base: u16,
}

static mut TSS: TaskStateSegment = TaskStateSegment {
    _reserved1: 0,
    privilege_stacks: [0; 3],
    _reserved2: 0,
    ist: [0; 7],
    _reserved3: 0,
    _reserved4: 0,
    // I/O 권한 비트맵이 없다는 뜻으로 TSS 크기 이상의 값을 넣어요.
    io_map_base: size_of::<TaskStateSegment>() as u16,
};

/// 더블 폴트 전용 비상 스택(20 KiB). 스택은 높은 주소에서 낮은 주소로 자라요.
const EMERGENCY_STACK_SIZE: usize = 20 * 1024;

#[repr(align(16))]
#[allow(dead_code)] // 직접 읽지는 않고 주소만 써요.
struct Stack([u8; EMERGENCY_STACK_SIZE]);

static mut EMERGENCY_STACK: Stack = Stack([0; EMERGENCY_STACK_SIZE]);

/// GDT 항목 7칸: 빈 칸, 커널 코드, 커널 데이터, 사용자 데이터, 사용자 코드,
/// TSS(TSS 디스크립터는 16바이트라 2칸을 써요).
/// 사용자 데이터가 사용자 코드보다 앞에 있는 건 syscall/sysret 명령이 요구하는 순서라서예요.
/// 지금은 int 0x80을 쓰지만, 나중에 syscall로 바꾸기 쉽게 이 순서로 뒀어요.
const GDT_ENTRIES: usize = 7;
static mut GDT: [u64; GDT_ENTRIES] = [
    0,
    // 커널 코드 세그먼트: 존재함(P), 권한 0, 코드, 64비트(L 비트).
    0x00af_9a00_0000_ffff,
    // 커널 데이터 세그먼트: 존재함, 권한 0, 읽기/쓰기.
    0x00cf_9200_0000_ffff,
    // 사용자 데이터 세그먼트: 커널 데이터와 같고 권한(DPL)만 3. (0x92 -> 0xf2)
    0x00cf_f200_0000_ffff,
    // 사용자 코드 세그먼트: 커널 코드와 같고 권한(DPL)만 3. (0x9a -> 0xfa)
    0x00af_fa00_0000_ffff,
    0, // TSS 아랫부분 (init에서 채워요)
    0, // TSS 윗부분
];

/// lgdt, lidt 명령에 넘기는 "테이블 크기 + 시작 주소" 묶음.
#[repr(C, packed)]
pub struct TablePointer {
    pub limit: u16,
    pub base: u64,
}

/// TSS의 주소와 크기로 16바이트짜리 TSS 디스크립터를 만들어요.
fn tss_descriptor(base: u64, limit: u64) -> (u64, u64) {
    let mut low = limit & 0xffff; // 크기 0~15비트
    low |= (base & 0xff_ffff) << 16; // 주소 0~23비트
    low |= 0x9 << 40; // 종류: 사용 가능한 64비트 TSS
    low |= 1 << 47; // 존재함(P)
    low |= ((limit >> 16) & 0xf) << 48; // 크기 16~19비트
    low |= ((base >> 24) & 0xff) << 56; // 주소 24~31비트
    let high = base >> 32; // 주소 32~63비트
    (low, high)
}

/// GDT와 TSS를 만들고 CPU에 등록해요. 인터럽트를 켜기 전에 한 번만 불러요.
pub fn init() {
    unsafe {
        // 1. TSS의 IST 1번 칸에 비상 스택의 "끝" 주소를 적어요.
        let stack_start = (&raw const EMERGENCY_STACK) as u64;
        let stack_end = stack_start + EMERGENCY_STACK_SIZE as u64;
        (*(&raw mut TSS)).ist[(DOUBLE_FAULT_IST - 1) as usize] = stack_end;

        // 2. TSS 디스크립터를 GDT에 채워 넣어요.
        let tss_addr = (&raw const TSS) as u64;
        let (low, high) = tss_descriptor(tss_addr, size_of::<TaskStateSegment>() as u64 - 1);
        let gdt = &mut *(&raw mut GDT);
        gdt[5] = low;
        gdt[6] = high;

        // 3. lgdt로 새 GDT를 CPU에 알려요.
        let pointer = TablePointer {
            limit: (size_of::<[u64; GDT_ENTRIES]>() - 1) as u16,
            base: gdt.as_ptr() as u64,
        };
        asm!("lgdt [{}]", in(reg) &pointer, options(readonly, nostack, preserves_flags));

        // 4. CS는 mov로 바꿀 수 없어서, 스택에 (새 CS, 돌아갈 주소)를 쌓고
        //    "먼 곳으로 돌아가기"(retfq)로 바꿔요.
        asm!(
            "push {sel}",
            "lea {tmp}, [rip + 2f]",
            "push {tmp}",
            "retfq",
            "2:",
            sel = in(reg) KERNEL_CODE as u64,
            tmp = lateout(reg) _,
            options(preserves_flags),
        );

        // 5. 나머지 세그먼트 레지스터는 새 데이터 세그먼트로 맞춰요.
        //    옛 GDT를 가리키는 값이 남아 있으면, 인터럽트에서 돌아올 때(iretq) 오류가 나요.
        asm!(
            "mov ds, {0:x}",
            "mov es, {0:x}",
            "mov ss, {0:x}",
            in(reg) KERNEL_DATA,
            options(nostack, preserves_flags),
        );

        // 6. ltr로 TSS를 등록해요.
        asm!("ltr {0:x}", in(reg) TSS_SELECTOR, options(nostack, preserves_flags));
    }
}

/// 사용자 모드에서 커널로 들어올 때 쓸 스택(rsp0)을 바꿔요. 스케줄러가 사용자 프로세스로
/// 전환하기 직전에 불러요. 프로세스마다 커널 스택이 따로 있어서, 한 프로세스가 시스템 호출
/// 안에서 잠들어 있어도 다른 프로세스의 시스템 호출이 그 스택을 덮어쓰지 않아요.
pub fn set_kernel_stack(top: u64) {
    unsafe { (*(&raw mut TSS)).privilege_stacks[0] = top };
    // (11단계) syscall 명령으로 들어올 때는 CPU가 스택을 바꿔 주지 않아요. 입구 어셈블리가 여기서 읽어요.
    SYSCALL_KERNEL_STACK.store(top, core::sync::atomic::Ordering::Relaxed);
}

/// (11단계) syscall 입구가 쓸 커널 스택 꼭대기(지금 태스크의 것)
pub static SYSCALL_KERNEL_STACK: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

fn wrmsr(msr: u32, value: u64) {
    unsafe { asm!("wrmsr", in("ecx") msr, in("eax") value as u32, in("edx") (value >> 32) as u32, options(nostack, preserves_flags)) };
}

fn rdmsr(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    unsafe { asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nostack, preserves_flags)) };
    ((hi as u64) << 32) | lo as u64
}

/// (11단계) syscall 명령을 켜요. 리눅스 프로그램은 int 0x80이 아니라 syscall 명령으로 커널을 불러요.
///   EFER(0xC000_0080)의 SCE 비트: syscall/sysret 명령 허락
///   STAR(0xC000_0081): 들어올 때 쓸 커널 코드 세그먼트(0x08, 스택은 +8 = 0x10)
///   LSTAR(0xC000_0082): 들어올 곳(linux.rs의 입구 어셈블리)
///   FMASK(0xC000_0084): 들어올 때 꺼 둘 플래그. 인터럽트(IF), 방향(DF), 한 단계 실행(TF) 등.
///                       그래서 int 0x80처럼 시스템 호출 도중에는 인터럽트가 꺼져 있어요.
/// 돌아갈 때는 sysret 대신 iretq를 써요(int 0x80 길과 같은 모양이라 fork, exec가 그대로 통해요).
pub fn init_syscall(entry: u64) {
    wrmsr(0xc000_0080, rdmsr(0xc000_0080) | 1);
    wrmsr(0xc000_0081, (0x13u64 << 48) /* sysret용: 0x13+8 = 사용자 데이터, 0x13+16 = 사용자 코드 */ | ((KERNEL_CODE as u64) << 32));
    wrmsr(0xc000_0082, entry);
    wrmsr(0xc000_0084, 0x4_7700);
}
