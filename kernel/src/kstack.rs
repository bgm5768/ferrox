//! 가드 페이지가 있는 커널 스택 (3단계 한계 고치기).
//!
//! 3단계에서는 태스크 스택을 힙에서 받았어요. 스택은 아래로 자라는데, 바로 아래가
//! 다른 힙 데이터라서 스택이 넘치면 옆 데이터를 "조용히" 망가뜨렸어요.
//!
//! 4단계에서는 스택을 전용 영역에 따로 만들어요. 스택마다 칸(32 KiB)을 하나씩 주고,
//!   [ 가드 페이지 4 KiB (매핑 안 함) | 스택 16 KiB (매핑함) | 빈 공간 12 KiB (매핑 안 함) ]
//! 이렇게 배치해요. 스택 맨 아래 바로 밑이 매핑되지 않은 "가드 페이지"라서, 스택이 넘쳐
//! 한 바이트라도 내려가면 즉시 페이지 폴트가 나요. 조용히 망가지는 대신 시끄럽게 멈추는 거예요.
//!
//! 페이지 폴트를 처리하려면 CPU가 스택에 정보를 쌓아야 하는데, 스택이 넘친 상태라 그것도
//! 가드 페이지에 걸려요. 그래서 이 경우는 더블 폴트가 되고, 더블 폴트는 비상 스택(IST)에서
//! 처리돼요(2단계). 더블 폴트 처리 함수가 CR2(문제의 주소)가 가드 페이지인지 보고,
//! 맞으면 그 태스크만 멈추고 시스템은 계속 돌아요(interrupts.rs).
//!
//! 이 영역은 커널 주소 공간에 있어서 모든 프로세스 주소 공간이 공유해요. 사용자 프로세스도
//! 커널 모드로 들어오면(인터럽트, 시스템 호출) 자기 커널 스택을 여기서 써요.

use crate::lock::IrqLock;
use crate::memory::{self, NO_EXECUTE, PAGE_SIZE, WRITABLE};

/// 커널 스택 영역의 시작(L4 칸 192번).
const REGION_START: u64 = 0x0000_6000_0000_0000;
/// 스택 하나가 차지하는 칸의 크기
const SLOT_SIZE: u64 = 64 * 1024;
/// 실제로 매핑하는 스택 크기: 32 KiB.
/// (11단계) 16 KiB에서 늘렸어요. 리눅스 시스템 호출(긴 경로, stat 구조체, 프로그램 로더의 인자 표 등)이
/// 커널 스택을 더 많이 써서, 디버그 빌드에서 16 KiB를 넘기는 일이 생겼어요(더블 폴트가 나요).
pub const STACK_PAGES: u64 = 8;
/// 동시에 있을 수 있는 커널 스택(= 태스크) 수
/// (46단계) 64 -> 1024. 한 사용자가 프로세스 수십 개만 띄워도 아무도 새 프로그램을 못 켰어요. 칸은 1바이트라 쓰지 않으면 메모리가 안 들어요.
/// (53단계) 호스트 명령도 하나에 태스크가 둘(중계하는 커널 태스크와 프로그램)씩 들어요.
const MAX_STACKS: usize = 1024;
/// (53단계) 사용자 프로그램의 fork·스레드에는 주지 않고 남겨 두는 칸. VM 안의 프로그램이 태스크를 끝없이 만들어도
/// 호스트는 명령을 보내서(중계 32 + 프로그램 32 + 기록 4 + 여유) 그것들을 끝낼 수 있어요.
const RESERVED: usize = 72;
/// (46단계) root 몫으로 남겨 두는 칸: 다른 사용자가 다 써도 root는 들어와서 정리할 수 있어요.
const ROOT_STACKS: usize = 16;

/// (46단계) 사용자 프로그램이 태스크를 하나 더 만들 칸이 있나요? 호스트 몫은 언제나, root가 아니면 root 몫도 빼고 봐요.
pub fn has_room(root: bool) -> bool {
    let need = 1 + RESERVED + if root { 0 } else { ROOT_STACKS };
    SLOTS.lock().iter().filter(|s| **s != Slot::Used).take(need).count() == need
}

/// 칸마다 상태를 표시해요.
#[derive(Clone, Copy, PartialEq)]
enum Slot {
    Free,
    Used,
    /// (14단계) 돌려받았지만 다른 CPU의 TLB에 옛 매핑이 남아 있을 수 있는 칸.
    /// 끝난 태스크의 스택이라 아무도 그 주소를 쓰지 않아요. 빈 칸이 모자라면 모든 CPU의 TLB를
    /// 한 번에 비우고 Free로 바꿔요. 태스크가 끝날 때마다 CPU들을 8번씩 부르던 것을 없앴어요.
    Dirty,
}
pub static KSTACK_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("kstack", crate::lock::rank::KSTACK);
static SLOTS: IrqLock<[Slot; MAX_STACKS]> = IrqLock::named(&KSTACK_CLASS, [Slot::Free; MAX_STACKS]);

/// 부팅 때 한 번: 이 영역의 L4 칸을 미리 만들어 둬요(memory::prepare_kernel_slot 설명 참고).
pub fn init() -> Result<(), &'static str> {
    memory::prepare_kernel_slot(REGION_START)
}

pub struct KernelStack {
    slot: usize,
}

impl KernelStack {
    /// 빈 칸을 하나 골라 스택 페이지 4개를 매핑해요. 칸이 다 찼거나 메모리가 없으면 None.
    pub fn new() -> Option<KernelStack> {
        let slot = {
            let mut slots = SLOTS.lock();
            let slot = match slots.iter().position(|s| *s == Slot::Free) {
                Some(slot) => slot,
                None => {
                    if !slots.iter().any(|s| *s == Slot::Dirty) {
                        return None;
                    }
                    // 모든 CPU의 TLB를 한 번 비우고 Dirty 칸을 모두 되살려요.
                    crate::smp::shootdown(memory::kernel_l4(), None);
                    memory::flush_all();
                    for s in slots.iter_mut() {
                        if *s == Slot::Dirty {
                            *s = Slot::Free;
                        }
                    }
                    slots.iter().position(|s| *s == Slot::Free)?
                }
            };
            slots[slot] = Slot::Used;
            slot
        };
        let stack = KernelStack { slot };
        for i in 0..STACK_PAGES {
            let Some(frame) = memory::alloc_frame() else {
                return None; // 여기서 stack이 drop되며 매핑한 만큼 되돌려요.
            };
            // 스택은 데이터라 실행 금지(NO_EXECUTE)로 매핑해요.
            if memory::map(memory::kernel_l4(), stack.bottom() + i * PAGE_SIZE, frame, WRITABLE | NO_EXECUTE).is_err() {
                memory::free_frame(frame);
                return None;
            }
        }
        Some(stack)
    }

    fn slot_start(&self) -> u64 {
        REGION_START + self.slot as u64 * SLOT_SIZE
    }

    /// 스택의 가장 낮은 주소(가드 페이지 바로 위)
    pub fn bottom(&self) -> u64 {
        self.slot_start() + PAGE_SIZE
    }

    /// 스택의 꼭대기. 스택은 여기서부터 아래로 자라요.
    pub fn top(&self) -> u64 {
        self.bottom() + STACK_PAGES * PAGE_SIZE
    }

    pub fn size(&self) -> u64 {
        STACK_PAGES * PAGE_SIZE
    }
}

impl Drop for KernelStack {
    /// 스택을 돌려줄 때: 매핑을 지우고 프레임을 반납하고 칸을 비워요.
    fn drop(&mut self) {
        for i in 0..STACK_PAGES {
            if let Some(frame) = memory::unmap_local(memory::kernel_l4(), self.bottom() + i * PAGE_SIZE) {
                memory::free_frame(frame);
            }
        }
        SLOTS.lock()[self.slot] = if crate::smp::online() > 1 { Slot::Dirty } else { Slot::Free };
    }
}

/// 이 주소가 어떤 커널 스택의 가드 페이지 안인가요? 더블 폴트 처리 함수가 물어봐요.
pub fn is_guard_page(address: u64) -> bool {
    let end = REGION_START + MAX_STACKS as u64 * SLOT_SIZE;
    (REGION_START..end).contains(&address) && (address - REGION_START) % SLOT_SIZE < PAGE_SIZE
}
