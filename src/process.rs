//! 사용자 프로세스 만들기: 파일 시스템에서 ELF 실행 파일을 읽어 새 주소 공간에 올려요.
//!
//! ELF는 리눅스 등에서 쓰는 실행 파일 형식이에요. 우리가 필요한 건 딱 두 가지예요.
//!   - 헤더의 진입점(entry): 프로그램이 시작할 주소
//!   - 프로그램 헤더 중 LOAD 항목들: "파일의 이 부분(offset, filesz)을 메모리의 이 주소(vaddr)에
//!     memsz만큼 올려라. 권한은 읽기/쓰기/실행 중 이것." memsz가 filesz보다 크면 남는 부분은
//!     0으로 채워요(.bss, 초기값이 0인 전역 변수들).
//!
//! 순서
//!   1. 새 주소 공간(L4 테이블)을 만들어요. 커널 칸은 공유, 사용자 칸은 비어 있어요.
//!   2. LOAD 항목마다 페이지를 할당해 매핑하고, 파일 내용을 복사해요.
//!      이때 새 주소 공간은 아직 CR3에 없으니, 물리 메모리 매핑(phys_to_virt)으로 프레임에 직접 써요.
//!   3. 사용자 스택(64 KiB)을 매핑하고, 인자 문자열을 스택 꼭대기에 복사해요.
//!      스택 아래 한 페이지는 일부러 비워 둬서 가드 페이지가 돼요.
//!   4. 태스크를 만들어 스케줄러에 넣어요. 처음 차례가 오면 enter_user_mode가 링 3으로 내려가요.

use crate::fs::{self, FS};
use crate::memory::{self, NO_EXECUTE, PAGE_SIZE, USER, USER_END, USER_START, WRITABLE};
use crate::scheduler;
use crate::syscall::SysError;
use crate::task::UserInfo;

/// 사용자 스택 꼭대기. 사용자 공간 맨 끝에서 한 페이지 아래예요.
pub const USER_STACK_TOP: u64 = USER_END - PAGE_SIZE;
/// 사용자 스택 크기: 16페이지 = 64 KiB
pub const USER_STACK_PAGES: u64 = 16;
/// 스택 바로 아래의 가드 페이지 (매핑하지 않아요)
pub const USER_STACK_GUARD: u64 = USER_STACK_TOP - (USER_STACK_PAGES + 1) * PAGE_SIZE;

/// 프로그램 파일을 실행해요. 새 프로세스의 pid를 돌려줘요.
/// cwd는 상대 경로를 풀 기준 디렉터리, args는 프로그램에게 넘길 인자 문자열이에요.
pub fn spawn(cwd: &str, path: &str, args: &str) -> Result<u64, SysError> {
    let path = fs::resolve(cwd, path);
    let name = path.rsplit('/').next().unwrap_or("?");

    let l4 = memory::new_address_space().ok_or(SysError::NoMemory)?;
    let loaded = {
        // ELF를 읽는 동안 파일 시스템 락을 잡아요(인터럽트가 꺼져요). 프로그램이 작아서 금방 끝나요.
        let guard = FS.lock();
        let fs = guard.as_ref().unwrap();
        fs.lookup(&path).and_then(|inode| fs.data(inode)).and_then(|elf| load_elf(l4, elf))
    };
    let (entry, mut pages) = match loaded {
        Ok(v) => v,
        Err(e) => {
            memory::free_address_space(l4);
            return Err(e);
        }
    };
    let (stack_pointer, arg_ptr) = match setup_stack(l4, args.as_bytes()) {
        Ok(v) => v,
        Err(e) => {
            memory::free_address_space(l4);
            return Err(e);
        }
    };
    pages += USER_STACK_PAGES as usize;

    let user = UserInfo { l4, entry, stack_pointer, arg_ptr, arg_len: args.len() as u64, pages };
    match scheduler::add_user(name, user) {
        Some(pid) => {
            crate::serial_println!("[proc] #{} {} 시작: 진입점 {:#x}, 사용자 페이지 {}개, L4 프레임 {:#x}", pid, path, entry, pages, l4);
            Ok(pid)
        }
        None => {
            memory::free_address_space(l4);
            Err(SysError::NoMemory)
        }
    }
}

// ---------------------------------------------------------------------------
// ELF 읽기
// ---------------------------------------------------------------------------

const PT_LOAD: u32 = 1;
const PF_X: u32 = 1; // 실행 가능
const PF_W: u32 = 2; // 쓰기 가능

fn read_u16(b: &[u8], at: usize) -> Result<u16, SysError> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes(s.try_into().unwrap())).ok_or(SysError::BadExec)
}
fn read_u32(b: &[u8], at: usize) -> Result<u32, SysError> {
    b.get(at..at + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap())).ok_or(SysError::BadExec)
}
fn read_u64(b: &[u8], at: usize) -> Result<u64, SysError> {
    b.get(at..at + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap())).ok_or(SysError::BadExec)
}

/// ELF 파일을 주소 공간 l4에 올려요. (진입점, 매핑한 페이지 수)를 돌려줘요.
/// 파일은 사용자가 만든 것일 수도 있으니 모든 숫자를 의심하고 확인해요.
fn load_elf(l4: u64, elf: &[u8]) -> Result<(u64, usize), SysError> {
    // ELF 헤더: 0x7f 'E' 'L' 'F', 64비트(2), 리틀 엔디언(1), 실행 파일(2), x86_64(0x3e)
    if elf.get(0..4) != Some(b"\x7fELF") || elf.get(4) != Some(&2) || elf.get(5) != Some(&1) {
        return Err(SysError::BadExec);
    }
    if read_u16(elf, 16)? != 2 || read_u16(elf, 18)? != 0x3e {
        return Err(SysError::BadExec);
    }
    let entry = read_u64(elf, 24)?;
    let ph_offset = read_u64(elf, 32)? as usize;
    let ph_size = read_u16(elf, 54)? as usize;
    let ph_count = read_u16(elf, 56)? as usize;
    if !(USER_START..USER_STACK_GUARD).contains(&entry) {
        return Err(SysError::BadExec);
    }

    let mut pages = 0;
    for i in 0..ph_count {
        let ph = ph_offset + i * ph_size;
        if read_u32(elf, ph)? != PT_LOAD {
            continue; // LOAD가 아닌 항목(스택 설정 정보 등)은 건너뛰어요.
        }
        let flags = read_u32(elf, ph + 4)?;
        let offset = read_u64(elf, ph + 8)? as usize;
        let vaddr = read_u64(elf, ph + 16)?;
        let filesz = read_u64(elf, ph + 32)?;
        let memsz = read_u64(elf, ph + 40)?;
        let end = vaddr.checked_add(memsz).ok_or(SysError::BadExec)?;
        // 사용자 공간 밖(특히 커널 쪽)에 올려 달라는 파일은 거절해요.
        if vaddr < USER_START || end > USER_STACK_GUARD || filesz > memsz {
            return Err(SysError::BadExec);
        }
        let file_bytes = elf.get(offset..offset + filesz as usize).ok_or(SysError::BadExec)?;

        // 페이지 권한: 항상 USER. 쓰기 가능한 구역만 WRITABLE, 실행할 구역이 아니면 NO_EXECUTE.
        let mut page_flags = USER;
        if flags & PF_W != 0 {
            page_flags |= WRITABLE;
        }
        if flags & PF_X == 0 {
            page_flags |= NO_EXECUTE;
        }

        let mut page = vaddr & !(PAGE_SIZE - 1);
        while page < end {
            // 이 페이지의 프레임: 이미 매핑돼 있으면(앞 구역과 한 페이지를 나눠 쓰면) 그걸 써요.
            let frame = match memory::translate(l4, page) {
                Some(t) => t.physical,
                None => {
                    let frame = memory::alloc_zeroed_frame().ok_or(SysError::NoMemory)?;
                    memory::map(l4, page, frame, page_flags).map_err(|_| SysError::NoMemory)?;
                    pages += 1;
                    frame
                }
            };
            // 파일 내용 중 이 페이지에 들어갈 부분을 복사해요. 나머지는 이미 0이에요.
            let copy_start = page.max(vaddr);
            let copy_end = (page + PAGE_SIZE).min(vaddr + filesz);
            if copy_start < copy_end {
                let src = &file_bytes[(copy_start - vaddr) as usize..(copy_end - vaddr) as usize];
                let dst = memory::phys_to_virt(frame) + (copy_start - page);
                unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), dst as *mut u8, src.len()) };
            }
            page += PAGE_SIZE;
        }
    }
    Ok((entry, pages))
}

/// 사용자 스택을 매핑하고 인자 문자열을 꼭대기에 놓아요. (처음 rsp, 인자 주소)를 돌려줘요.
///
/// 스택 모양 (높은 주소가 위)
///   USER_STACK_TOP      --------
///                       인자 문자열 ("hello.txt" 같은 것)
///   arg_ptr             --------
///                       (16바이트 정렬)
///   rsp = 정렬 - 8      --------   <- 함수가 call로 불렸을 때와 같은 모양(호출 규약)
///   ...
///   USER_STACK_GUARD    가드 페이지(매핑 안 함): 스택이 넘치면 여기서 페이지 폴트
fn setup_stack(l4: u64, args: &[u8]) -> Result<(u64, u64), SysError> {
    let bottom = USER_STACK_TOP - USER_STACK_PAGES * PAGE_SIZE;
    let mut top_frame = 0;
    for i in 0..USER_STACK_PAGES {
        let frame = memory::alloc_zeroed_frame().ok_or(SysError::NoMemory)?;
        memory::map(l4, bottom + i * PAGE_SIZE, frame, USER | WRITABLE | NO_EXECUTE).map_err(|_| SysError::NoMemory)?;
        top_frame = frame; // 마지막(가장 높은) 페이지
    }
    // 인자는 셸 한 줄(76글자)보다 짧아서 꼭대기 페이지 하나에 다 들어가요.
    if args.len() > 256 {
        return Err(SysError::Invalid);
    }
    let arg_ptr = (USER_STACK_TOP - args.len() as u64) & !0xf;
    let dst = memory::phys_to_virt(top_frame) + (arg_ptr - (USER_STACK_TOP - PAGE_SIZE));
    unsafe { core::ptr::copy_nonoverlapping(args.as_ptr(), dst as *mut u8, args.len()) };
    Ok((arg_ptr - 8, arg_ptr))
}
