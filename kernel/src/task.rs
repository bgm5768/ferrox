//! 태스크와 문맥 전환.
//!
//! 태스크 = "실행 중인 일 하나". 4단계에는 두 종류가 있어요.
//!   - 커널 태스크: 커널 안의 함수 하나를 커널 권한(링 0)으로 실행해요. idle 같은 것.
//!   - 사용자 프로세스: 파일에서 읽은 프로그램을 사용자 권한(링 3)으로, 자기만의 주소 공간에서
//!     실행해요. 셸, ls, cat 같은 프로그램이에요.
//! 둘 다 같은 스케줄러가 돌려요. 사용자 프로세스도 커널 스택이 하나씩 있어요.
//! 인터럽트나 시스템 호출로 커널에 들어오면 그 스택을 쓰거든요.
//!
//! 문맥 전환(`switch_context`)은 3단계와 같아요. 전환은 항상 함수 호출로 일어나니
//! 피호출자 저장 레지스터 6개(rbx, rbp, r12~r15)와 rsp만 지키면 돼요.
//! 사용자 프로세스로 바뀔 때는 스케줄러가 CR3(주소 공간)와 TSS의 rsp0도 같이 바꿔요.

use crate::kstack::KernelStack;
use crate::memory;
use alloc::string::String;
use alloc::vec::Vec;
use alloc::sync::Arc;
use core::sync::atomic::AtomicUsize;
use crate::pipe::Pipe;
use core::arch::global_asm;
use crate::lock::IrqLock as SpinLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// 실행할 수 있고 차례를 기다리는 중
    Ready,
    /// 지금 CPU에서 실행 중 (항상 딱 하나)
    Running,
    /// 정해진 시각(타이머 틱)까지 자는 중
    Sleeping { until: u64 },
    /// 키보드 입력이 올 때까지 기다리는 중
    WaitingForKey,
    /// 다른 태스크가 끝나기를 기다리는 중 (셸이 프로그램을 실행하고 기다릴 때)
    WaitingForExit { pid: u64 },
    /// (6단계) net 태스크 전용: 네트워크 카드에서 패킷이 오거나 until이 될 때까지 기다리는 중
    WaitingForNic { until: u64 },
    /// (6단계) 네트워크 일을 기다리는 중 (ping 응답, UDP 데이터그램, TCP 데이터 등). until이 0이면 시간 제한 없음
    WaitingForNet { until: u64 },
    /// (8단계) 자식 프로세스 아무나 끝나기를 기다리는 중 (waitpid(-1))
    WaitingForChild,
    /// (8단계) 파이프에 데이터가 들어오거나(읽는 쪽), 자리가 나기를(쓰는 쪽) 기다리는 중
    WaitingForPipe { id: u64 },
    /// (12단계) poll/select: 여러 파일 번호 중 하나가 준비되기를 기다리는 중. 파이프, 키보드, 네트워크에
    /// 무슨 일이 생기면 깨어나 다시 확인해요. until이 u64::MAX면 시간 제한 없음
    WaitingForPoll { until: u64 },
    /// (13단계) futex WAIT: 주소 공간 l4의 addr 주소를 누가 FUTEX_WAKE할 때까지(또는 until까지) 자는 중.
    /// until이 u64::MAX면 시간 제한 없음
    WaitingForFutex { l4: u64, addr: u64, until: u64 },
    /// (53단계) 커널 기록을 받아 가는 호스트가 따라잡기를 until까지 기다리는 중(audit::throttle). (54단계) 파일에 쓸 차례를 기다릴 때도 써요.
    /// 시그널로는 깨지 않아요(시그널을 자꾸 보내서 기다림을 건너뛰지 못하게). 끝내라는 부탁에는 깨요.
    WaitingForAudit { until: u64 },
    /// (19단계) 멈춤(SIGSTOP, SIGTSTP = Ctrl+Z). SIGCONT가 올 때까지 차례를 받지 않아요.
    Stopped,
    /// (48단계) ptrace로 지켜보는 프로세스가 다시 움직이라고 할 때까지 멈춤(SIGKILL만 깨워요).
    Traced,
    /// (48단계) vfork: 자식이 exec하거나 끝나기를 기다리는 중(끝내기만 깨워요).
    WaitingForVfork { id: u64 },
    /// 끝났음. 스케줄러가 다음 차례에 스택과 주소 공간을 돌려받고 목록에서 지워요.
    Finished,
}

/// 커널 태스크가 처음 실행할 함수. 인자 하나(usize)를 받아요.
pub type Entry = fn(usize);

/// (13단계) 주소 공간 하나의 "장부": 스레드들이 함께 써요.
/// 한 프로세스의 스레드들은 같은 L4 테이블(같은 페이지들)을 쓰니, 어디까지 매핑했는지(regions),
/// brk가 어디까지인지 같은 기록도 하나여야 해요. 그래서 Arc로 나눠 갖고, 고칠 때는 락을 잡아요.
/// 마지막 스레드가 정리될 때(Arc가 하나만 남았을 때) 비로소 주소 공간을 돌려받아요(scheduler.rs의 reap).
pub struct Mm {
    /// 이 주소 공간에 매핑한 사용자 페이지 수 (ps에 보여요)
    pub pages: usize,
    /// (9단계) 사용자 힙의 끝(break). HEAP_START에서 시작해서 sbrk로 늘어나요.
    pub heap_end: u64,
    /// (11단계) "쓸 때 비로소 프레임을 붙이는" 구역들: 스택, 리눅스식 brk 힙, mmap으로 받은 메모리.
    /// 페이지 폴트가 이 안에서 나면 잘못이 아니라 "이제 필요해졌다"는 뜻이라 0으로 채운 프레임을 붙여요(vm.rs).
    pub regions: Vec<crate::vm::Region>,
    /// (11단계) 리눅스 brk 시스템 호출의 힙: 프로그램 끝 바로 다음(brk_start)부터 brk_end까지
    pub brk_start: u64,
    pub brk_end: u64,
    /// (14단계) ASLR: mmap이 빈자리를 찾기 시작하는 주소. 프로그램마다 무작위예요.
    pub mmap_base: u64,
}

pub type SharedMm = Arc<SpinLock<Mm>>;
pub static MM_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("mm", crate::lock::rank::MM);
pub static FD_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("fd-table", crate::lock::rank::FD_TABLE);

/// (15단계) 파일 표 복사본으로 새 표를 만들어요(fork).
pub fn new_files_from(table: FdTable) -> Files {
    Arc::new(SpinLock::named(&FD_CLASS, table))
}

/// 사용자 프로세스(스레드)에만 있는 정보.
pub struct UserInfo {
    /// 이 프로세스 주소 공간의 L4 테이블(물리 주소). CR3에 넣는 값이에요. 같은 프로세스의 스레드는 모두 같아요.
    pub l4: u64,
    /// 프로그램 시작 주소(ELF의 진입점)
    pub entry: u64,
    /// 처음 사용자 모드로 들어갈 때의 스택 포인터
    pub stack_pointer: u64,
    /// 프로그램에게 넘길 인자 문자열의 주소와 길이 (사용자 스택 꼭대기에 복사해 둬요)
    pub arg_ptr: u64,
    pub arg_len: u64,
    /// (13단계) 주소 공간 장부(스레드끼리 함께 써요)
    pub mm: SharedMm,
    /// (11단계) FS 세그먼트의 바탕 주소. C 라이브러리가 "스레드마다 따로 있는 변수"(errno 등)를 찾을 때 써요.
    /// arch_prctl로 정하고, 스케줄러가 전환할 때마다 CPU(MSR)에 넣어 줘요.
    /// (13단계) 스레드마다 달라요(clone의 CLONE_SETTLS). 그래서 이것만은 Mm이 아니라 여기 있어요.
    pub fs_base: u64,
    /// (46단계) 주소 공간마다 다른 번호. 열어 둔 /proc/<pid>/mem이 exec 뒤의 새 프로그램을 보지 않게 이걸로 견줘요.
    pub mm_id: u32,
    /// (46단계) 스택에 적어 준 보조 벡터 그대로(/proc/<pid>/auxv)
    pub auxv: Arc<[u8]>,
}

fn new_mm_id() -> u32 {
    static NEXT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(1);
    NEXT.fetch_add(1, core::sync::atomic::Ordering::Relaxed)
}

impl UserInfo {
    /// 새 프로그램(spawn, exec)의 사용자 정보
    pub fn new(l4: u64, entry: u64, stack_pointer: u64, arg_ptr: u64, arg_len: u64, pages: usize) -> UserInfo {
        UserInfo {
            l4, entry, stack_pointer, arg_ptr, arg_len,
            mm: Arc::new(SpinLock::named(&MM_CLASS, Mm {
                pages,
                heap_end: crate::process::HEAP_START,
                regions: Vec::new(),
                brk_start: 0,
                brk_end: 0,
                mmap_base: crate::security::random_mmap_base(),
            })),
            fs_base: 0,
            mm_id: new_mm_id(),
            auxv: Arc::new([]),
        }
    }

    /// (8단계) fork한 자식의 사용자 정보: 주소 공간은 새것(장부도 복사본)이고 나머지는 부모와 같아요.
    pub fn forked(&self, l4: u64) -> UserInfo {
        let m = self.mm.lock();
        let copy = Mm { pages: m.pages, heap_end: m.heap_end, regions: m.regions.clone(), brk_start: m.brk_start, brk_end: m.brk_end, mmap_base: m.mmap_base };
        drop(m);
        UserInfo { l4, entry: 0, stack_pointer: 0, arg_ptr: 0, arg_len: 0, mm: Arc::new(SpinLock::named(&MM_CLASS, copy)), fs_base: self.fs_base, mm_id: new_mm_id(), auxv: self.auxv.clone() }
    }

    /// (13단계) 같은 프로세스의 새 스레드: 주소 공간과 장부를 그대로 함께 써요. FS 기준 주소만 따로예요.
    pub fn thread(&self, fs_base: u64) -> UserInfo {
        UserInfo { l4: self.l4, entry: 0, stack_pointer: 0, arg_ptr: 0, arg_len: 0, mm: self.mm.clone(), fs_base, mm_id: self.mm_id, auxv: self.auxv.clone() }
    }

    /// 장부를 잠깐 빌려요.
    pub fn mm(&self) -> crate::lock::IrqLockGuard<'_, Mm> {
        self.mm.lock()
    }
}

/// (11단계) 부동소수점(x87)과 SSE 레지스터를 저장해 두는 자리. fxsave/fxrstor 명령이 쓰는 512바이트예요.
/// C 프로그램은 printf("%f") 같은 데서 xmm 레지스터를 써요. 커널은 쓰지 않지만(soft-float), 태스크를
/// 바꿀 때 앞 태스크의 값을 저장하고 다음 태스크의 값을 꺼내야 서로 섞이지 않아요.
#[repr(C, align(16))]
#[derive(Clone)]
pub struct FpuState(pub [u8; 512]);

impl FpuState {
    /// 막 켜진 CPU와 같은 상태: x87 제어 워드 0x037F, SSE 제어(MXCSR) 0x1F80(예외는 모두 가림)
    pub fn initial() -> alloc::boxed::Box<FpuState> {
        let mut area = [0u8; 512];
        area[0..2].copy_from_slice(&0x037fu16.to_le_bytes());
        area[24..28].copy_from_slice(&0x1f80u32.to_le_bytes());
        alloc::boxed::Box::new(FpuState(area))
    }
}

/// (11단계) CPU가 SSE 명령(xmm 레지스터)을 실행하게 켜요. 부팅 때 한 번 불러요.
/// 커널 자신은 SSE를 쓰지 않게 빌드해요(soft-float). 켜는 건 C 프로그램을 위해서예요.
///   CR0: EM(비트 2, "부동소수점 장치 없음") 끄기, MP(비트 1) 켜기
///   CR4: OSFXSR(비트 9, fxsave/fxrstor와 SSE 허락), OSXMMEXCPT(비트 10, SSE 예외를 19번으로)
pub fn enable_sse() {
    unsafe {
        let mut cr0: u64;
        core::arch::asm!("mov {}, cr0", out(reg) cr0);
        cr0 = (cr0 & !(1 << 2)) | (1 << 1) | (1 << 5); // (48단계) NE: x87 예외를 옛 IRQ 13이 아니라 16번으로
        core::arch::asm!("mov cr0, {}", in(reg) cr0);
        let mut cr4: u64;
        core::arch::asm!("mov {}, cr4", out(reg) cr4);
        cr4 |= (1 << 9) | (1 << 10);
        core::arch::asm!("mov cr4, {}", in(reg) cr4);
        core::arch::asm!("fninit");
    }
}

/// (11단계) FS 기준 주소 레지스터(MSR 0xC000_0100). C 라이브러리는 여기에 "스레드 정보" 주소를 넣고
/// %fs:0 같은 주소로 읽어요(errno도 여기 있어요). 프로세스마다 다르니 태스크를 바꿀 때 바꿔 줘요.
pub fn write_fs_base(value: u64) {
    unsafe {
        core::arch::asm!("wrmsr", in("ecx") 0xc000_0100u32, in("eax") value as u32, in("edx") (value >> 32) as u32, options(nostack, preserves_flags));
    }
}

/// (11단계) 지금 CPU의 부동소수점/SSE 레지스터를 area에 저장해요.
pub fn save_fpu(area: &mut FpuState) {
    unsafe { core::arch::asm!("fxsave64 [{}]", in(reg) area.0.as_mut_ptr(), options(nostack, preserves_flags)) };
}

/// 저장해 둔 값을 CPU에 다시 넣어요.
pub fn load_fpu(area: &FpuState) {
    unsafe { core::arch::asm!("fxrstor64 [{}]", in(reg) area.0.as_ptr(), options(nostack, preserves_flags)) };
}

/// (11단계) exec 직후: CPU의 부동소수점/SSE 레지스터를 처음 상태로 돌려요(옛 프로그램 값이 안 남게).
pub fn reset_fpu() {
    let init = FpuState::initial();
    unsafe { core::arch::asm!("fxrstor64 [{}]", in(reg) init.0.as_ptr(), options(nostack, preserves_flags)) };
}

/// (11단계) 시그널마다 프로그램이 정해 둔 처리 방법(rt_sigaction으로 받은 그대로).
/// handler 0 = 기본 동작(SIG_DFL), 1 = 무시(SIG_IGN), 그 밖 = 프로그램의 함수 주소.
/// (12단계) 이제 프로그램 함수(시그널 처리 함수)를 정말로 불러 줘요(signal.rs).
#[derive(Clone, Copy, Default)]
pub struct SigAction {
    pub handler: u64,
    pub flags: u64,
    pub restorer: u64,
    pub mask: u64,
}

/// (12단계) 기다리고 있는 시그널 하나에 붙는 설명(처리 함수가 SA_SIGINFO로 받는 siginfo의 일부).
#[derive(Clone, Copy, Default)]
pub struct SigInfo {
    /// si_code: 0 = kill로 보냄(SI_USER), 0x80 = 커널이 보냄(SI_KERNEL), -6 = tkill, SIGCHLD면 CLD_EXITED(1) 등
    pub code: i32,
    /// 보낸 프로세스(SIGCHLD면 끝난 자식) 번호
    pub pid: u32,
    /// SIGCHLD: 자식의 종료 코드나 시그널 번호. SIGSYS: 시스템 호출 번호
    pub status: i32,
    /// (48단계) 보낸 사용자(si_uid). SI_TIMER면 놓친 횟수(si_overrun), SIGSYS면 si_arch
    pub uid: u32,
    /// (48단계) sigqueue와 POSIX 타이머가 함께 보내는 값(si_value)
    pub value: u64,
    /// (48단계) 잘못된 메모리·명령(SIGSEGV, SIGILL ...)의 주소(si_addr), SIGSYS의 si_call_addr
    pub addr: u64,
    /// (48단계) si_errno (seccomp RET_TRAP이 데이터로 채워요)
    pub errno: i32,
}

/// (12단계) sigaltstack으로 정한 "시그널 처리 함수 전용 스택"
#[derive(Clone, Copy, Default)]
pub struct AltStack {
    pub sp: u64,
    pub size: u64,
    /// 꺼져 있나요(SS_DISABLE)
    pub disabled: bool,
}

/// 열린 파일 하나가 가리키는 것.
#[derive(Clone)]
pub enum Handle {
    /// 0번(표준 입력): 키보드에서 한 줄씩
    Keyboard,
    /// 1, 2번(표준 출력, 표준 오류): 화면
    Console,
    /// 파일. file은 어느 파일 시스템(램디스크/디스크)의 몇 번 아이노드인지.
    /// (8단계) 읽고 쓸 위치(offset)는 OpenFile로 옮겼어요. dup이나 fork로 나눠 가진 번호들이
    /// 위치도 같이 쓰게 하려고요(유닉스와 같아요).
    File { file: crate::vfs::FileId, writable: bool },
    /// (6단계) UDP 소켓. id는 네트워크 스택 안의 소켓 번호예요.
    Udp { id: u32 },
    /// (6단계) TCP 연결. read/write로 바이트를 주고받아요.
    /// (17단계) 연결 번호 대신 연결 자체를 들고 있어요(읽고 쓸 때 NET 락이 필요 없어요).
    Tcp { conn: crate::net::tcp::ConnRef },
    /// (8단계) 파이프의 읽는 쪽과 쓰는 쪽
    PipeRead(Arc<Pipe>),
    PipeWrite(Arc<Pipe>),
    /// 읽기와 쓰기로 함께 연 이름 있는 파이프(`exec 5<>fifo`)
    PipeBoth(Arc<Pipe>),
    /// (11단계) 열어 둔 디렉터리. 리눅스 프로그램은 open(디렉터리) 뒤 getdents64로 목록을 읽어요(readdir).
    /// path는 정리된 절대 경로. 목록을 어디까지 읽었는지는 OpenFile의 offset(항목의 자리표)이에요.
    /// end는 처음부터 읽기 시작할 때 있던 마지막 자리표(0 = 아직 안 읽음). 그 뒤에 생긴 것은 이번에는 안 줘요.
    Dir { file: crate::vfs::FileId, path: String, end: Arc<core::sync::atomic::AtomicU64> },
    /// (11단계) /dev/null: 읽으면 언제나 파일 끝, 쓰면 다 버려요.
    Null,
    /// (12단계) 리눅스식 소켓(socket()으로 만든 것). TCP 연결, listen 소켓, UDP 소켓 모두 이거예요.
    Socket(Arc<crate::socket::Socket>),
    /// (14단계) epoll 등록 목록
    Epoll(Arc<crate::epoll::Epoll>),
    /// (20단계) 가상 터미널의 주인 쪽(/dev/ptmx)과 하인 쪽(/dev/pts/N)
    PtyMaster(Arc<crate::tty::Terminal>),
    PtySlave(Arc<crate::tty::Terminal>),
    /// (28단계) eventfd: 숫자 하나로 깨우는 알림 통로
    EventFd(Arc<crate::eventfd::EventFd>),
    /// (34단계) 이름 없는 파일 번호: timerfd, signalfd, inotify
    Anon(Arc<dyn crate::anonfd::AnonFile>),
}

/// (8단계) "열린 파일" 하나. 파일 디스크립터 표의 칸은 이걸 가리키는 Arc예요.
///
/// 유닉스처럼 세 층으로 나눠요.
///   프로세스의 파일 디스크립터 표 (번호 0, 1, 2, ...)  ──Arc──▶  열린 파일(OpenFile)  ──▶  실제 대상
/// dup, dup2, fork는 "번호"만 늘리고 같은 열린 파일을 가리켜요(Arc를 복제). 그래서
///   - 파일 위치(offset)를 같이 써요.
///   - 마지막 번호가 닫힐 때(Arc가 마지막으로 사라질 때) 비로소 진짜로 닫혀요(Drop).
///     파이프의 쓰는 쪽이 진짜로 닫혀야 읽는 쪽이 "파일 끝(EOF)"을 받을 수 있어서 이게 중요해요.
pub struct OpenFile {
    pub handle: Handle,
    /// (19단계) 열 때 쓴 경로(/proc/<pid>/fd/<n>이 보여 줘요). 파일이 아니면 비어 있어요.
    pub path: String,
    /// 파일이면 다음에 읽고 쓸 위치
    pub offset: AtomicUsize,
    /// (12단계) 열린 파일의 상태 플래그(fcntl F_GETFL/F_SETFL). 지금은 O_NONBLOCK(0x800)만 봐요.
    pub flags: core::sync::atomic::AtomicU32,
}

/// (12단계) "기다리지 말고 바로 EAGAIN을 줘요"
pub const O_NONBLOCK: u32 = 0x800;
/// (48단계) 열 때 적어 두는 것(F_SETFL로는 못 바꿔요)
pub const O_WRONLY: u32 = 1;
/// (54단계) O_DSYNC(0x1000)와 O_SYNC(0x101000): 쓰기 호출이 끝나기 전에 디스크까지 보내요. 둘을 똑같이 다뤄요.
pub const O_DSYNC: u32 = 0x1000;
pub const O_SYNC: u32 = 0x10_1000;
pub const O_PATH: u32 = 0x20_0000;

pub type Fd = Arc<OpenFile>;

/// (13단계) 파일 디스크립터 표. 스레드들은 이 표를 함께 써요(clone의 CLONE_FILES).
/// 한 스레드가 연 파일을 다른 스레드가 바로 읽을 수 있어야 하거든요. fork한 자식은 복사본을 받아요.
/// 주의: 칸을 비울 때 나온 Fd는 락(이 표의 락과 스케줄러 락) 밖에서 버려요(OpenFile::drop이 락을 잡을 수 있어서요).
#[derive(Clone, Default)]
pub struct FdTable {
    /// 번호가 곧 이 Vec의 위치예요. (8단계) 칸마다 열린 파일을 가리키는 Arc.
    pub fds: Vec<Option<Fd>>,
    /// (11단계) "exec 때 닫기"(FD_CLOEXEC) 표시. (46단계) 번호 n은 n / 64번째 칸의 비트 n % 64
    cloexec: Vec<u64>,
}

impl FdTable {
    pub fn cloexec(&self, fd: usize) -> bool {
        self.cloexec.get(fd / 64).is_some_and(|w| w >> (fd % 64) & 1 != 0)
    }

    pub fn set_cloexec(&mut self, fd: usize, on: bool) {
        let (word, bit) = (fd / 64, 1u64 << (fd % 64));
        if on && fd < MAX_FILES {
            if self.cloexec.len() <= word {
                self.cloexec.resize(word + 1, 0);
            }
            self.cloexec[word] |= bit;
        } else if let Some(w) = self.cloexec.get_mut(word) {
            *w &= !bit;
        }
    }
}

pub type Files = Arc<SpinLock<FdTable>>;

pub fn new_files(fds: Vec<Option<Fd>>) -> Files {
    Arc::new(SpinLock::named(&FD_CLASS, FdTable { fds, cloexec: Vec::new() }))
}

impl OpenFile {
    pub fn new(handle: Handle) -> Fd {
        Self::with_path(handle, 0, String::new())
    }

    pub fn with_offset(handle: Handle, offset: usize) -> Fd {
        Self::with_path(handle, offset, String::new())
    }

    /// (19단계) 경로를 기억하는 열린 파일. 파일이면 vfs에 "열렸어요"를 알려서, 열린 채 지운 파일이
    /// 닫힐 때까지 남게 해요.
    pub fn with_path(handle: Handle, offset: usize, path: String) -> Fd {
        if let Handle::File { file, .. } | Handle::Dir { file, .. } = &handle {
            crate::vfs::opened(*file);
        }
        Arc::new(OpenFile { handle, path, offset: AtomicUsize::new(offset), flags: core::sync::atomic::AtomicU32::new(0) })
    }

    /// (12단계) O_NONBLOCK이 켜져 있나요?
    pub fn nonblocking(&self) -> bool {
        self.flags.load(core::sync::atomic::Ordering::Relaxed) & O_NONBLOCK != 0
    }

    /// (48단계) 읽어도 되는 번호인가요? O_PATH나 O_WRONLY로 연 번호로는 내용을 읽을 수 없어요(EBADF).
    /// open이 O_PATH·O_WRONLY를 flags에 적어 둬요.
    pub fn readable(&self) -> bool {
        self.flags.load(core::sync::atomic::Ordering::Relaxed) & (O_PATH | O_WRONLY) == 0
    }

    /// (48단계) O_PATH: 자리만 가리키는 번호
    pub fn path_only(&self) -> bool {
        self.flags.load(core::sync::atomic::Ordering::Relaxed) & O_PATH != 0
    }

    /// 디스크(/disk) 위의 파일을 가리키나요? (format이 확인해요)
    pub fn is_disk_file(&self) -> bool {
        matches!(self.handle, Handle::File { file: crate::vfs::FileId::Disk(..), .. })
    }
}

/// 마지막 Arc가 사라질 때 = 이 열린 파일을 가리키는 번호가 어느 프로세스에도 남지 않았을 때.
/// 주의: 여기서 스케줄러 락이나 네트워크 락을 잡아요. 그래서 열린 파일은 절대 스케줄러 락을
/// 잡은 채로 버리면 안 돼요. 파일 표에서 꺼낸 뒤 락을 놓고 버려요(scheduler.rs의 reap, exit_current).
impl Drop for OpenFile {
    fn drop(&mut self) {
        crate::fsmisc::open_file_gone(self); // (48단계) flock·OFD 잠금
        match &self.handle {
            // (6단계) 소켓이면 네트워크 스택에도 알려요(UDP는 포트를 놓고, TCP는 FIN으로 끊어요).
            Handle::Udp { id } => {
                crate::net::with_stack(|stack| crate::net::udp::close(stack, *id));
            }
            Handle::Tcp { conn } => {
                crate::net::tcp::close(conn);
            }
            Handle::PipeRead(pipe) => pipe.close_reader(),
            Handle::PipeWrite(pipe) => pipe.close_writer(),
            Handle::PipeBoth(pipe) => {
                pipe.close_reader();
                pipe.close_writer();
            }
            Handle::File { file, writable } => {
                // (34단계) 쓰려고 연 파일을 닫으면 inotify에 IN_CLOSE_WRITE
                if *writable && crate::inotify::active() {
                    crate::inotify::target(*file, crate::inotify::IN_CLOSE_WRITE);
                    crate::inotify::in_parent_real(&self.path, *file, crate::inotify::IN_CLOSE_WRITE);
                }
                if *writable {
                    crate::vfs::closing(*file); // (54단계)
                }
                crate::vfs::closed(*file)
            }
            Handle::Dir { file, .. } => {
                crate::vfs::closed(*file)
            }
            Handle::PtyMaster(t) => crate::pty::master_closed(t),
            Handle::PtySlave(t) => crate::pty::slave_closed(t),
            _ => {}
        }
    }
}

/// 한 프로세스가 동시에 열 수 있는 파일 수
/// (11단계) 16 -> 64. C 프로그램은 파일을 더 많이 열기도 해요. 
/// (46단계) 64 -> 4096. 처음에는 1024까지만 줘요(RLIMIT_NOFILE).
pub const MAX_FILES: usize = 4096;

pub struct Task {
    pub id: u64,
    /// (17단계) 네트워크를 기다리며 잘 때, 어떤 소켓 일에 깨워 달라는지(소켓 번호 % 64 비트의 모음).
    /// !0이면 아무 네트워크 일에나 깨워요. 잠들 때 스케줄러 락을 쥐고 적어요.
    pub net_mask: u64,
    pub name: String,
    /// 이 태스크를 만든 태스크의 id
    pub parent: u64,
    pub state: State,
    /// 이 태스크가 쉬고 있을 때의 커널 스택 포인터. 레지스터들은 이 주소 위에 쌓여 있어요.
    pub rsp: u64,
    /// 커널 스택(가드 페이지가 있어요). 부팅 때부터 돌던 커널 태스크 0번은 부트로더 스택을 써서 None.
    pub kstack: Option<KernelStack>,
    /// 사용자 프로세스면 Some
    pub user: Option<UserInfo>,
    /// 파일 디스크립터 표. (13단계) 같은 프로세스의 스레드는 같은 표를 가리켜요.
    pub files: Files,
    /// (8단계) 프로세스 그룹 번호. 셸은 파이프라인 하나(`ls | grep e`)를 한 그룹으로 묶어요.
    /// Ctrl+C는 "앞쪽(foreground) 그룹" 전체에 SIGINT를 보내요.
    pub pgid: u64,
    /// (8단계) SIGINT(Ctrl+C)를 무시하나요? 셸이 자기 자신을 지키려고 켜요. exec하면 꺼져요.
    pub ignore_sigint: bool,
    /// 지금 디렉터리(상대 경로를 풀 때 써요). 새 프로세스는 부모의 것을 물려받아요.
    pub cwd: String,
    /// 화면 위쪽 칸 번호(panel 시스템 호출을 처음 부를 때 받아요)
    pub panel: Option<usize>,
    /// 이 태스크가 실행 중일 때 타이머가 몇 번 울렸는지 = 대략 쓴 CPU 시간
    /// (16단계) 타이머가 그 CPU의 실행 대기열 락만 쥐고 늘려요. 다른 CPU의 ps가 읽으니 원자적으로 둬요.
    pub cpu_ticks: core::sync::atomic::AtomicU64,
    /// (16단계) 지금 어느 CPU의 스택 위에 있나요? 그 CPU로 건너갈 때 켜지고, 다른 태스크로 완전히
    /// 건너간 뒤(finish_switch)에야 꺼져요. 켜져 있는 동안은 다른 CPU가 이 태스크를 돌리면 안 돼요.
    pub on_cpu: core::sync::atomic::AtomicBool,
    /// (16단계) 실행할 수 있나요(돌고 있거나 어느 CPU의 실행 대기열에 서 있음)? 잠들 때 꺼지고 깨울 때 켜져요.
    /// 스케줄러 락과 그 CPU의 실행 대기열 락을 둘 다 쥐고 바꿔요. 그래서 둘 중 하나만 쥐어도 읽을 수 있어요.
    pub on_rq: bool,
    /// (16단계) 이 태스크의 CPU: 돌고 있거나 줄 서 있는 CPU, 잠들었으면 마지막으로 돈 CPU
    pub cpu: core::sync::atomic::AtomicUsize,
    /// (11단계) 부동소수점/SSE 레지스터 저장 자리
    pub fpu: alloc::boxed::Box<FpuState>,
    /// (11단계) 시그널 처리 방법(1~64번)과 막아 둔 시그널(rt_sigprocmask)
    pub sigactions: [SigAction; 65],
    pub sigmask: u64,
    /// (12단계) 도착했지만 아직 처리하지 않은 시그널들(비트 n = n번)과 그 설명
    pub pending: u64,
    /// (48단계) 힙에 둬요: SigInfo가 커져서 Task 안에 두면 fork·spawn이 커널 스택(32 KiB)을 넘겨요.
    pub siginfo: alloc::boxed::Box<[SigInfo]>,
    /// (12단계) sigaltstack
    pub altstack: AltStack,
    /// (12단계) sigsuspend/ppoll/pselect가 잠깐 바꾼 마스크: 시그널을 처리한 뒤 이걸로 되돌려요.
    pub saved_mask: Option<u64>,
    /// (12단계) rt_sigtimedwait가 기다리는 시그널들. 막아 둔 시그널이라도 이 안이면 깨워요.
    pub sigwait: u64,
    /// (12단계) alarm/setitimer: SIGALRM을 보낼 틱(0이면 없음)과 반복 간격(틱)
    pub alarm_at: u64,
    pub alarm_interval: u64,
    /// (13단계) 스레드 그룹 번호 = 프로세스 번호(getpid). 보통 프로세스는 자기 id와 같고,
    /// clone(CLONE_THREAD)으로 만든 스레드는 만든 프로세스의 번호를 물려받아요. id는 스레드 번호(gettid)예요.
    pub tgid: u64,
    /// (13단계) set_tid_address / CLONE_CHILD_CLEARTID: 스레드가 끝날 때 이 주소의 u32를 0으로 쓰고
    /// 그 주소를 futex로 기다리던 스레드를 깨워요. pthread_join이 이걸 기다려요.
    pub clear_child_tid: u64,
    /// (13단계) 프로세스 전체가 끝나는 중(exit_group, 끝내는 시그널): 다른 스레드가 이 코드로 끝내 달라고 했어요.
    /// 잠들어 있던 시스템 호출은 시그널처럼 EINTR로 깨어나고, 사용자 모드로 돌아가기 직전에 끝나요.
    pub exiting: Option<i64>,
    /// exiting이 정해진 틱(너무 오래 안 끝나면 스케줄러가 대신 끝내요)
    pub exiting_since: u64,
    /// (13단계) futex WAKE가 깨웠으면 true (시간이 다 돼서 깬 것과 구별해요)
    pub futex_woken: bool,
    /// (19단계) 사용자와 그룹(uid, gid, 보조 그룹, umask). fork가 물려주고 exec의 setuid 비트가 바꿔요.
    pub cred: crate::vfs::Cred,
    /// (19단계) 세션 번호(setsid). 로그인 셸이 세션을 만들어요.
    pub sid: u64,
    /// (20단계) 제어 터미널. None이면 콘솔(제어 터미널을 따로 잡지 않은 프로세스는 모두 콘솔을 써요).
    pub ctty: Option<Arc<crate::tty::Terminal>>,
    /// (19단계) 실행할 때의 인자들(널 문자로 구분) = /proc/<pid>/cmdline. ps가 보여 줘요.
    pub cmdline: Vec<u8>,
    /// (19단계) 실행 파일 경로 = /proc/<pid>/exe
    pub exe: String,
    /// (19단계) 만들어진 시각(부팅 뒤 나노초)과 nice 값(-20 ~ 19)
    pub start_ns: u64,
    pub nice: i32,
    /// (19단계) 멈추거나(SIGSTOP) 다시 시작(SIGCONT)한 것을 부모가 waitpid(WUNTRACED/WCONTINUED)로 아직 못 받았어요.
    /// 0이면 없음, 시그널 번호면 그 시그널로 멈춤, 0xffff면 다시 시작함
    pub stop_report: u32,
    /// (19단계) 프로세스 전체를 멈추라는 시그널(SIGSTOP 등). 스레드마다 사용자 모드로 돌아가는 순간 멈춰요.
    pub stop_sig: u64,
    /// (33단계) 자원 한도(rlimit.rs). fork와 스레드가 물려받고 exec 뒤에도 남아요.
    pub rlimits: crate::rlimit::Limits,
    /// (33단계) 메모리가 모자랄 때 누구를 끝낼지 고르는 데 더하는 값(-1000 ~ 1000). -1000이면 고르지 않아요.
    pub oom_score_adj: i32,
    /// (33단계) RLIMIT_CPU: SIGXCPU를 마지막으로 보낸 CPU 시간(초)
    pub cpu_warned: u64,
    /// (48단계) ptrace, seccomp, 이름 공간 등(compat.rs)
    pub x: crate::compat::TaskExt,
    /// (53단계) 깨어나면 줄 맨 앞에 서는 태스크(hostctl의 커널 태스크). 프로그램 수백 개가 CPU를 다투는 중에도
    /// 호스트의 "그만"과 시간 제한이 제때 들어요.
    pub urgent: bool,
    /// (53단계) 지난번 audit::throttle 뒤로 커널 기록을 썼나요?
    pub audit_wrote: core::sync::atomic::AtomicBool,
}

impl Task {
    /// 부팅할 때부터 돌고 있던 흐름(kernel_main)을 태스크로 등록해요.
    pub fn from_boot(id: u64, name: &str) -> Task {
        Task::blank(id, name, 0, State::Running, None)
    }

    fn blank(id: u64, name: &str, parent: u64, state: State, kstack: Option<KernelStack>) -> Task {
        Task {
            id,
            net_mask: !0,
            name: String::from(name),
            parent,
            state,
            rsp: 0,
            kstack,
            user: None,
            files: new_files(Vec::new()),
            pgid: 0,
            ignore_sigint: false,
            cwd: String::from("/"),
            panel: None,
            cpu_ticks: core::sync::atomic::AtomicU64::new(0),
            on_cpu: core::sync::atomic::AtomicBool::new(false),
            on_rq: false,
            cpu: core::sync::atomic::AtomicUsize::new(0),
            fpu: FpuState::initial(),
            sigactions: [SigAction::default(); 65],
            sigmask: 0,
            pending: 0,
            siginfo: alloc::vec![SigInfo::default(); 65].into_boxed_slice(),
            altstack: AltStack { sp: 0, size: 0, disabled: true },
            saved_mask: None,
            sigwait: 0,
            alarm_at: 0,
            alarm_interval: 0,
            tgid: id,
            clear_child_tid: 0,
            exiting: None,
            exiting_since: 0,
            futex_woken: false,
            cred: crate::vfs::Cred::root(),
            sid: 0,
            ctty: None,
            cmdline: Vec::new(),
            exe: String::new(),
            start_ns: crate::clock::uptime_ns(),
            nice: 0,
            stop_report: 0,
            stop_sig: 0,
            rlimits: crate::rlimit::defaults(),
            oom_score_adj: 0,
            cpu_warned: 0,
            x: crate::compat::TaskExt::new(),
            urgent: false,
            audit_wrote: core::sync::atomic::AtomicBool::new(false),
        }
    }

    /// 새 커널 태스크. 커널 스택이 모자라면 None.
    pub fn new_kernel(id: u64, name: &str, parent: u64, entry: Entry, arg: usize) -> Option<Task> {
        let kstack = KernelStack::new()?;
        let rsp = prepare_stack(kstack.top(), entry, arg);
        let mut task = Task::blank(id, name, parent, State::Ready, Some(kstack));
        task.rsp = rsp;
        Some(task)
    }

    /// 새 사용자 프로세스. 주소 공간과 프로그램은 process.rs가 미리 만들어 와요.
    /// 처음 차례가 오면 커널 스택에서 `enter_user_mode`가 돌아서 링 3으로 내려가요.
    pub fn new_user(id: u64, name: &str, parent: u64, cwd: String, user: UserInfo) -> Option<Task> {
        let mut task = Task::new_kernel(id, name, parent, enter_user_mode, 0)?;
        task.user = Some(user);
        task.cwd = cwd;
        // 0, 1, 2번은 키보드와 화면으로 미리 열어 둬요(유닉스의 표준 입출력과 같아요).
        task.files = new_files(alloc::vec![
            Some(OpenFile::new(Handle::Keyboard)),
            Some(OpenFile::new(Handle::Console)),
            Some(OpenFile::new(Handle::Console)),
        ]);
        Some(task)
    }

    /// 이 태스크가 쓸 주소 공간(CR3 값). 커널 태스크는 커널 주소 공간을 써요.
    pub fn l4(&self) -> u64 {
        self.user.as_ref().map_or_else(memory::kernel_l4, |u| u.l4)
    }

    pub fn is_user(&self) -> bool {
        self.user.is_some()
    }

    /// 이 태스크가 그 파일을 열어 두고 있나요? (디스크 파일을 지우기 전에 확인해요)
    pub fn has_open(&self, id: crate::vfs::FileId) -> bool {
        self.files.lock().fds.iter().flatten().any(|f| matches!(f.handle, Handle::File { file, .. } if file == id))
    }
}

/// 새 스택을 "방금 switch_context가 레지스터를 저장한 모양"으로 미리 꾸며요(3단계와 같아요).
/// 처음 전환될 때 switch_context가 이걸 꺼내서 task_trampoline으로 `ret`해요.
///
/// 스택 꼭대기(높은 주소)부터 이렇게 쌓아요.
///   [top-8 ] task_trampoline 주소   <- ret이 여기로 점프
///   [top-16] rbp = 0
///   [top-24] rbx = 0
///   [top-32] r12 = entry 함수 주소  <- 트램펄린이 꺼내 써요
///   [top-40] r13 = arg
///   [top-48] r14 = 0
///   [top-56] r15 = 0               <- rsp가 여기를 가리켜요
fn prepare_stack(top: u64, entry: Entry, arg: usize) -> u64 {
    let top = top & !0xf; // 16바이트 경계
    let frame: [u64; 7] = [
        0,                                   // r15
        0,                                   // r14
        arg as u64,                          // r13
        entry as *const () as u64,           // r12
        0,                                   // rbx
        0,                                   // rbp
        task_trampoline as *const () as u64, // 돌아갈 주소
    ];
    let rsp = top - 8 * frame.len() as u64;
    unsafe { (rsp as *mut [u64; 7]).write(frame) };
    rsp
}

/// 사용자 프로세스가 처음 실행될 때 커널 스택 위에서 도는 함수: 링 3으로 "내려가요".
///
/// CPU에는 "권한을 낮추는 점프" 명령이 따로 없어요. 대신 인터럽트에서 돌아갈 때 쓰는
/// `iretq`를 이용해요. iretq는 스택에서 (rip, cs, rflags, rsp, ss) 다섯 값을 꺼내
/// 그대로 CPU에 넣는데, cs가 링 3 코드 세그먼트면 그 순간부터 링 3이 돼요.
/// 그래서 "사용자 모드에서 인터럽트가 걸렸던 것처럼" 다섯 값을 손으로 쌓고 iretq해요.
fn enter_user_mode(_: usize) {
    let (entry, stack, arg_ptr, arg_len) = crate::scheduler::with_current(|t| {
        let u = t.user.as_ref().expect("enter_user_mode on a kernel task");
        (u.entry, u.stack_pointer, u.arg_ptr, u.arg_len)
    });
    unsafe { core::arch::asm!("cli", options(nomem, nostack)) };
    // (14단계) 사용자 모드로 가니 큰 커널 잠금을 내놔요.
    crate::smp::bkl_release_all();
    unsafe {
        core::arch::asm!(
            "cli",                 // 쌓는 도중에 인터럽트가 끼어들지 않게 해요.
            "push {ss}",           // ss: 사용자 데이터 세그먼트
            "push {stack}",        // rsp: 사용자 스택
            "push 0x202",          // rflags: 인터럽트 켬(IF, 9번 비트) + 항상 1인 1번 비트
            "push {cs}",           // cs: 사용자 코드 세그먼트 -> 링 3
            "push {entry}",        // rip: 프로그램 시작 주소
            // 커널에서 쓰던 값이 사용자에게 새어 나가지 않게 레지스터를 비워요.
            // rdi, rsi는 프로그램의 _start(arg_ptr, arg_len) 인자라 남겨요.
            "xor eax, eax", "xor ebx, ebx", "xor ecx, ecx", "xor edx, edx", "xor ebp, ebp",
            "xor r8d, r8d", "xor r9d, r9d", "xor r10d, r10d", "xor r11d, r11d",
            "xor r12d, r12d", "xor r13d, r13d", "xor r14d, r14d", "xor r15d, r15d",
            "iretq",
            ss = const crate::gdt::USER_DATA as u64,
            cs = const crate::gdt::USER_CODE as u64,
            stack = in(reg) stack,
            entry = in(reg) entry,
            in("rdi") arg_ptr,
            in("rsi") arg_len,
            options(noreturn),
        );
    }
}

// ---------------------------------------------------------------------------
// 어셈블리 부분 (3단계와 같아요)
// ---------------------------------------------------------------------------

unsafe extern "C" {
    /// 지금 태스크의 레지스터를 스택에 저장하고 rsp를 *old_rsp에 적은 다음,
    /// new_rsp로 스택을 바꿔서 그 태스크의 레지스터를 꺼내고 돌아가요.
    pub fn switch_context(old_rsp: *mut u64, new_rsp: u64);
    fn task_trampoline();
}

global_asm!(
    ".global switch_context",
    "switch_context:", // rdi = old_rsp를 적을 곳, rsi = new_rsp
    "push rbp",
    "push rbx",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "mov [rdi], rsp",
    "mov rsp, rsi",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop rbx",
    "pop rbp",
    "ret",
    "",
    ".global task_trampoline",
    "task_trampoline:",
    // 새 태스크의 첫 출발점. r12 = entry, r13 = arg (prepare_stack이 넣어 둠)
    "mov rdi, r12",
    "mov rsi, r13",
    "call {start}",
    "ud2",
    start = sym task_start,
);

/// 모든 새 태스크가 처음 실행하는 Rust 함수.
extern "C" fn task_start(entry: usize, arg: usize) -> ! {
    let entry: Entry = unsafe { core::mem::transmute(entry) };
    // 스케줄러는 인터럽트를 끈 채로 전환해요. 새 태스크는 돌아갈 인터럽트 처리 함수가
    // 없으니 여기서 직접 켜야 타이머가 다시 와요.
    // (15단계) schedule()이 스케줄러 락을 쥔 채로 여기로 건너왔어요. 먼저 그 락을 풀어요.
    crate::scheduler::finish_switch();
    // 새 태스크는 큰 커널 잠금을 한 겹 쥐고 시작해요(커널 태스크는 대부분 잠금 아래에서 짠 코드예요).
    // 사용자 프로세스는 사용자 모드로 내려가면서 바로 내놓고, net 태스크는 처음에 스스로 내놔요.
    crate::smp::bkl_lock_at(crate::smp::SITE_KERNEL);
    unsafe { core::arch::asm!("sti", options(nomem, nostack)) };
    entry(arg);
    // 커널 태스크 함수가 끝나면 태스크도 끝. (사용자 프로세스는 여기까지 오지 않아요.)
    crate::scheduler::exit_current(0)
}
