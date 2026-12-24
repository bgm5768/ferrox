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
/// (48단계) #DB가 쓰는 IST 번호
pub const DEBUG_IST: u8 = 2;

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

impl TaskStateSegment {
    const EMPTY: TaskStateSegment = TaskStateSegment {
        _reserved1: 0,
        privilege_stacks: [0; 3],
        _reserved2: 0,
        ist: [0; 7],
        _reserved3: 0,
        _reserved4: 0,
        io_map_base: size_of::<TaskStateSegment>() as u16,
    };
}

use crate::smp::MAX_CPUS;

/// (14단계) CPU마다 TSS가 하나씩 있어요. 커널 스택(rsp0)과 비상 스택이 CPU마다 달라야 하니까요.
static mut TSS: [TaskStateSegment; MAX_CPUS] = [TaskStateSegment::EMPTY; MAX_CPUS];

/// 더블 폴트 때 쓸 비상 스택 크기(CPU마다 하나)
const EMERGENCY_STACK_SIZE: usize = 20 * 1024;

#[repr(align(16))]
#[allow(dead_code)] // 직접 읽지는 않고 주소만 써요.
struct Stack([u8; EMERGENCY_STACK_SIZE]);

static mut EMERGENCY_STACKS: [Stack; MAX_CPUS] = [const { Stack([0; EMERGENCY_STACK_SIZE]) }; MAX_CPUS];

/// (48단계) #DB(디버그 예외)가 처음 밟는 스택(CPU마다 하나). 사용자 모드에서 온 것은 바로 커널 스택으로 옮기고,
/// 커널에서 온 것은 디버그 레지스터만 끄고 돌아가서 작아도 돼요(trap.rs).
const DEBUG_STACK_SIZE: usize = 1024;

#[repr(align(16))]
#[allow(dead_code)]
struct DebugStack([u8; DEBUG_STACK_SIZE]);

static mut DEBUG_STACKS: [DebugStack; MAX_CPUS] = [const { DebugStack([0; DEBUG_STACK_SIZE]) }; MAX_CPUS];

const GDT_ENTRIES: usize = 7;
const GDT_TEMPLATE: [u64; GDT_ENTRIES] = [
    0,
    0x00af_9a00_0000_ffff, // 0x08 커널 코드: 64비트, 링 0
    0x00cf_9200_0000_ffff, // 0x10 커널 데이터
    0x00cf_f200_0000_ffff, // 0x18 사용자 데이터: 링 3
    0x00af_fa00_0000_ffff, // 0x20 사용자 코드: 64비트, 링 3
    0, // TSS 아랫부분 (init에서 채워요)
    0, // TSS 윗부분
];

/// (14단계) CPU마다 GDT가 하나씩. TSS 칸이 CPU마다 다르고, GDT 주소로 "지금 몇 번 CPU인지"도 알아내요.
#[repr(C, align(64))]
struct CpuGdt([u64; GDT_ENTRIES], [u64; 1]); // 64바이트 크기로 맞춰요

static mut GDTS: [CpuGdt; MAX_CPUS] = [const { CpuGdt(GDT_TEMPLATE, [0]) }; MAX_CPUS];

/// (14단계) syscall 명령 입구가 쓰는 CPU별 칸. KERNEL_GS_BASE MSR이 여기를 가리키고,
/// 입구에서 swapgs로 잠깐 GS를 바꿔 [gs:8], [gs:16]으로 읽고 써요.
#[repr(C, align(64))]
pub struct CpuLocal {
    pub self_ptr: u64,       // gs:0
    pub user_rsp: u64,       // gs:8  사용자 rsp를 잠깐 적어 두는 칸
    pub kernel_stack: u64,   // gs:16 이 CPU에서 도는 태스크의 커널 스택 꼭대기
    pub index: u64,          // gs:24
}

pub static mut CPU_LOCAL: [CpuLocal; MAX_CPUS] = [const { CpuLocal { self_ptr: 0, user_rsp: 0, kernel_stack: 0, index: 0 } }; MAX_CPUS];

/// lgdt/lidt 명령이 읽는 "테이블 주소 + 크기" 구조
#[repr(C, packed)]
pub struct TablePointer {
    pub limit: u16,
    pub base: u64,
}

/// TSS 디스크립터 만들기. 64비트 TSS 디스크립터는 16바이트라 GDT 칸 두 개를 차지해요.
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

/// 0번 CPU(부팅한 CPU)의 GDT와 TSS를 올려요.
pub fn init() {
    init_cpu(0);
}

/// `cpu`번 CPU의 GDT와 TSS를 올리고, 세그먼트 레지스터를 새로 채워요.
pub fn init_cpu(cpu: usize) {
    unsafe {
        let stack_start = (&raw const EMERGENCY_STACKS[cpu]) as u64;
        let stack_end = stack_start + EMERGENCY_STACK_SIZE as u64;
        let tss = &raw mut TSS[cpu];
        (*tss).ist[(DOUBLE_FAULT_IST - 1) as usize] = stack_end;
        (*tss).ist[(DEBUG_IST - 1) as usize] = (&raw const DEBUG_STACKS[cpu]) as u64 + DEBUG_STACK_SIZE as u64;

        let (low, high) = tss_descriptor(tss as u64, size_of::<TaskStateSegment>() as u64 - 1);
        let gdt = &mut (*(&raw mut GDTS[cpu])).0;
        gdt[5] = low;
        gdt[6] = high;

        let local = &raw mut CPU_LOCAL[cpu];
        (*local).self_ptr = local as u64;
        (*local).index = cpu as u64;

        let pointer = TablePointer {
            limit: (size_of::<[u64; GDT_ENTRIES]>() - 1) as u16,
            base: gdt.as_ptr() as u64,
        };
        asm!("lgdt [{}]", in(reg) &pointer, options(readonly, nostack, preserves_flags));

        // cs는 mov로 못 바꿔서, "먼 복귀"(retfq)로 선택자와 주소를 함께 바꿔요.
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

        asm!(
            "mov ds, {0:x}",
            "mov es, {0:x}",
            "mov ss, {0:x}",
            in(reg) KERNEL_DATA,
            options(nostack, preserves_flags),
        );

        // TSS를 CPU에 알려요.
        asm!("ltr {0:x}", in(reg) TSS_SELECTOR, options(nostack, preserves_flags));

        // syscall 입구가 swapgs로 찾아갈 CPU별 칸
        wrmsr(0xc000_0102, local as u64); // KERNEL_GS_BASE
    }
}

/// 지금 CPU의 번호. sgdt로 GDT 주소를 읽어서 GDTS 배열의 몇 번째인지 계산해요.
/// (GDT를 올리기 전이면 0을 돌려줘요.)
#[inline]
pub fn cpu_index() -> usize {
    let mut pointer = TablePointer { limit: 0, base: 0 };
    unsafe { asm!("sgdt [{}]", in(reg) &mut pointer, options(nostack, preserves_flags)) };
    let first = (&raw const GDTS) as u64;
    let base = pointer.base;
    if base < first {
        return 0;
    }
    let index = ((base - first) / size_of::<CpuGdt>() as u64) as usize;
    if index < MAX_CPUS { index } else { 0 }
}

/// 사용자 모드에서 커널로 들어올 때 쓸 스택(TSS의 rsp0)을 바꿔요. 지금 CPU의 것만 바꿔요.
/// syscall 명령은 TSS를 보지 않으니, syscall 입구용 칸도 함께 바꿔요.
pub fn set_kernel_stack(top: u64) {
    let cpu = cpu_index();
    unsafe {
        (*(&raw mut TSS[cpu])).privilege_stacks[0] = top;
        (*(&raw mut CPU_LOCAL[cpu])).kernel_stack = top;
    }
}

fn wrmsr(msr: u32, value: u64) {
    unsafe { asm!("wrmsr", in("ecx") msr, in("eax") value as u32, in("edx") (value >> 32) as u32, options(nostack, preserves_flags)) };
}

fn rdmsr(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    unsafe { asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nostack, preserves_flags)) };
    ((hi as u64) << 32) | lo as u64
}

/// (11단계) syscall 명령을 켜요. CPU마다 불러야 해요(MSR은 CPU마다 따로 있어요).
///   - EFER(0xC0000080)의 SCE 비트: syscall/sysret 사용 허락
///   - STAR(0xC0000081): syscall 때 쓸 커널 cs/ss 선택자
///   - LSTAR(0xC0000082): syscall 때 뛰어갈 주소(입구)
///   - FMASK(0xC0000084): syscall 때 끌 플래그. 인터럽트(IF), 방향(DF), 트랩(TF), AC 등을 꺼요.
pub fn init_syscall(entry: u64) {
    wrmsr(0xc000_0080, rdmsr(0xc000_0080) | 1);
    wrmsr(0xc000_0081, (0x13u64 << 48) /* sysret용: 0x13+8 = 사용자 데이터, 0x13+16 = 사용자 코드 */ | ((KERNEL_CODE as u64) << 32));
    wrmsr(0xc000_0082, entry);
    wrmsr(0xc000_0084, 0x4_7700);
}
