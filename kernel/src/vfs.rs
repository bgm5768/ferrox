//! VFS(가상 파일 시스템): 파일 시스템 두 개를 경로 하나로 이어 붙이는 층.
//!
//! 5단계에는 파일 시스템이 두 개 있어요.
//!   - 램디스크(fs.rs): 루트(/). /bin의 프로그램, /docs, /tmp. 부팅할 때마다 새로 만들어지고 꺼지면 사라져요.
//!   - 디스크(diskfs.rs): /disk 아래. 두 번째 QEMU 디스크(disk.img)에 저장돼서 재부팅해도 남아요.
//!
//! 유닉스의 "마운트"와 같은 생각이에요. 램디스크에 빈 디렉터리 /disk를 하나 만들어 두고,
//! 경로가 /disk로 시작하면 그 뒤 부분을 디스크 파일 시스템에게 넘겨요.
//!   "/disk/notes/a.txt" -> 디스크의 "/notes/a.txt"
//!   "/tmp/a.txt"        -> 램디스크의 "/tmp/a.txt"
//! 시스템 호출(syscall.rs)과 프로그램 실행(process.rs)은 이 파일의 함수만 불러요.
//! 그래서 셸의 ls, cat, echo, mkdir, rm이 두 파일 시스템에서 똑같이 동작해요.
//!
//! 열린 파일은 FileId로 기억해요: 어느 파일 시스템의 몇 번 아이노드인지.

use crate::ata::{AtaDisk, Bus};
use crate::diskfs::{DiskFs, MountInfo, BLOCK_SIZE};
use crate::fs::{self, ListEntry, FS};
use crate::lock::IrqLock;
use crate::syscall::SysError;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// 디스크 파일 시스템을 붙이는 자리
pub const MOUNT_POINT: &str = "/disk";

/// 마운트된 디스크 파일 시스템. 디스크가 없으면 None이고, 그때 /disk는 없어요.
pub static DISK_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("disk", crate::lock::rank::DISK);
pub static DISK: IrqLock<Option<DiskFs>> = IrqLock::named(&DISK_CLASS, None);

/// 열린 파일이 가리키는 것: 어느 파일 시스템의 몇 번 아이노드
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileId {
    Ram(usize),
    Disk(u32),
}

/// 경로가 어느 파일 시스템으로 가는지
enum Route<'a> {
    Ram(&'a str),
    /// 디스크 안의 경로 ("/disk" 자체는 "/")
    Disk(&'a str),
}

/// path는 fs::resolve로 정리된 절대 경로예요.
fn route(path: &str) -> Route<'_> {
    if let Some(rest) = path.strip_prefix(MOUNT_POINT) {
        if (rest.is_empty() || rest.starts_with('/')) && DISK.lock().is_some() {
            return Route::Disk(if rest.is_empty() { "/" } else { rest });
        }
    }
    Route::Ram(path)
}

/// 램디스크 쪽 일을 하는 도우미
fn ram<R>(f: impl FnOnce(&mut fs::FileSystem) -> Result<R, SysError>) -> Result<R, SysError> {
    f(FS.lock().as_mut().unwrap())
}

/// 디스크 쪽 일을 하는 도우미. 디스크가 없으면 NotFound.
fn disk<R>(f: impl FnOnce(&mut DiskFs) -> Result<R, SysError>) -> Result<R, SysError> {
    f(DISK.lock().as_mut().ok_or(SysError::NotFound)?)
}

// ---------------------------------------------------------------------------
// 부팅할 때: 디스크 찾기와 마운트
// ---------------------------------------------------------------------------

/// 부팅할 때 한 번: 데이터 디스크를 찾아 /disk에 붙여요.
/// 주 IDE 버스의 슬레이브(QEMU의 -drive index=1)를 먼저 보고, 없으면 보조 버스의 마스터(index=2)를 봐요.
/// 주 버스의 마스터(index=0)는 부팅 디스크라서 건드리지 않아요.
/// 돌려주는 값: (디스크 위치와 모델 이름, 크기(바이트), 마운트 결과)
pub fn mount_data_disk() -> Result<(String, u64, MountInfo), SysError> {
    let mut found = None;
    for (bus, slave, place) in [(Bus::Primary, true, "primary slave"), (Bus::Secondary, false, "secondary master")] {
        match AtaDisk::probe(bus, slave) {
            Ok(disk) => {
                found = Some((disk, place));
                break;
            }
            Err(e) => crate::serial_println!("[disk] {} 자리: {:?}", place, e),
        }
    }
    let (found, place) = found.ok_or(SysError::NotFound)?;
    let (fs, info) = DiskFs::mount(found)?;
    ram(|r| r.mkdir(MOUNT_POINT).map(|_| ()).or_else(|e| if e == SysError::Exists { Ok(()) } else { Err(e) }))?;
    // 화면에 보여 줄 정보만 꺼내 두고 DiskFs는 전역 자리에 넣어요.
    let model = alloc::format!("{}, {}", place, fs.disk().model);
    let bytes = fs.disk().size_bytes();
    *DISK.lock() = Some(fs);
    Ok((model, bytes, info))
}

// ---------------------------------------------------------------------------
// 경로로 하는 일
// ---------------------------------------------------------------------------

pub fn lookup(path: &str) -> Result<FileId, SysError> {
    match route(path) {
        Route::Ram(p) => ram(|r| r.lookup(p)).map(FileId::Ram),
        Route::Disk(p) => disk(|d| d.lookup(p)).map(FileId::Disk),
    }
}

pub fn create(path: &str) -> Result<FileId, SysError> {
    match route(path) {
        Route::Ram(p) => ram(|r| r.create(p)).map(FileId::Ram),
        Route::Disk(p) => disk(|d| d.create(p)).map(FileId::Disk),
    }
}

pub fn mkdir(path: &str) -> Result<(), SysError> {
    match route(path) {
        Route::Ram(p) => ram(|r| r.mkdir(p)).map(|_| ()),
        Route::Disk(p) => disk(|d| d.mkdir(p)).map(|_| ()),
    }
}

pub fn remove(path: &str) -> Result<(), SysError> {
    match route(path) {
        Route::Disk("/") => Err(SysError::Busy), // 마운트 자리는 못 지워요.
        Route::Ram(p) => ram(|r| r.remove(p)),
        Route::Disk(p) => {
            // 누가 열어 둔 파일을 지우면, 그 파일 번호가 나중에 다른 새 파일에 다시 쓰일 수 있어요.
            // 그러면 열어 둔 쪽이 엉뚱한 파일을 읽고 쓰게 돼요. 디스크에서는 그런 경우 지우지 않아요.
            let id = FileId::Disk(disk(|d| d.lookup(p))?);
            if crate::scheduler::any_task(|t| t.has_open(id)) {
                return Err(SysError::Busy);
            }
            disk(|d| d.remove(p))
        }
    }
}

pub fn list(path: &str) -> Result<Vec<ListEntry>, SysError> {
    match route(path) {
        Route::Ram(p) => ram(|r| r.list(r.lookup(p)?)),
        Route::Disk(p) => disk(|d| {
            let ino = d.lookup(p)?;
            d.list(ino)
        }),
    }
}

/// 파일 전체를 읽어 와요(프로그램을 실행할 때 ELF를 읽으려고).
pub fn read_all(path: &str) -> Result<Vec<u8>, SysError> {
    let id = lookup(path)?;
    if is_dir(id)? {
        return Err(SysError::IsDir);
    }
    let mut data = vec![0u8; size(id)?];
    let n = read(id, 0, &mut data)?;
    data.truncate(n);
    Ok(data)
}

// ---------------------------------------------------------------------------
// 열린 파일(FileId)로 하는 일
// ---------------------------------------------------------------------------

pub fn is_dir(id: FileId) -> Result<bool, SysError> {
    match id {
        FileId::Ram(i) => ram(|r| r.is_dir(i)),
        FileId::Disk(i) => disk(|d| d.is_dir(i)),
    }
}

pub fn size(id: FileId) -> Result<usize, SysError> {
    match id {
        FileId::Ram(i) => ram(|r| r.size(i)),
        FileId::Disk(i) => disk(|d| d.size(i)),
    }
}

/// 디스크는 4 KiB씩 나눠서 읽고 써요. 조각 사이마다 잠깐 인터럽트를 받아요(let_interrupts_in).
const DISK_CHUNK: usize = 4096;

pub fn read(id: FileId, offset: usize, buf: &mut [u8]) -> Result<usize, SysError> {
    match id {
        FileId::Ram(i) => ram(|r| r.read(i, offset, buf)),
        FileId::Disk(i) => {
            let mut done = 0;
            while done < buf.len() {
                let want = DISK_CHUNK.min(buf.len() - done);
                let n = disk(|d| d.read(i, offset + done, &mut buf[done..done + want]))?;
                done += n;
                if n < want {
                    break; // 파일 끝
                }
                let_interrupts_in();
            }
            Ok(done)
        }
    }
}

pub fn write(id: FileId, offset: usize, bytes: &[u8]) -> Result<usize, SysError> {
    match id {
        FileId::Ram(i) => ram(|r| r.write(i, offset, bytes)),
        FileId::Disk(i) => {
            let mut done = 0;
            while done < bytes.len() {
                let end = (done + DISK_CHUNK).min(bytes.len());
                let n = match disk(|d| d.write(i, offset + done, &bytes[done..end])) {
                    Ok(n) => n,
                    Err(e) if done == 0 => return Err(e),
                    Err(_) => break, // 앞부분은 썼어요. 쓴 만큼만 알려요.
                };
                done += n;
                if done < end {
                    break; // 디스크가 꽉 차서 일부만 써졌어요.
                }
                let_interrupts_in();
            }
            Ok(done)
        }
    }
}

/// 시스템 호출은 인터럽트가 꺼진 채로 돌아요. 그런데 ATA PIO는 CPU가 바이트를 직접 옮겨서 느려요.
/// 큰 파일을 읽고 쓰는 동안 인터럽트를 계속 꺼 두면 그사이 친 키(키보드 칩은 한 글자만 들고 있어요)가
/// 사라지고 다른 프로세스도 멈춰요. 그래서 조각 사이, 락을 하나도 잡지 않은 순간에 아주 잠깐 인터럽트를 켜요.
/// `sti` 바로 다음 명령까지는 인터럽트가 안 들어오는 규칙이 있어서, `sti; nop; cli`의 nop 자리에서
/// 밀린 인터럽트가 처리돼요. 타이머가 오면 여기서 다른 프로세스로 바뀌었다가 돌아올 수도 있어요.
/// (인터럽트가 이미 켜진 곳에서 불리면 아무것도 안 해요.)
fn let_interrupts_in() {
    if !crate::lock::interrupts_enabled() {
        unsafe { core::arch::asm!("sti", "nop", "cli", options(nomem, nostack)) };
    }
}

pub fn truncate(id: FileId) -> Result<(), SysError> {
    match id {
        FileId::Ram(i) => ram(|r| r.truncate(i)),
        FileId::Disk(i) => disk(|d| d.truncate(i)),
    }
}

// ---------------------------------------------------------------------------
// df, sync, format, shutdown
// ---------------------------------------------------------------------------

/// df 한 줄 (사용자 라이브러리의 FsStat과 모양이 같아요)
#[repr(C)]
pub struct FsStat {
    pub total_bytes: u64,
    pub used_bytes: u64,
    /// 만들 수 있는 파일 수 (램디스크는 제한이 없어서 0)
    pub total_files: u64,
    pub used_files: u64,
    pub block_size: u64,
    /// 1이면 디스크(재부팅해도 남음), 0이면 램디스크
    pub persistent: u64,
}

/// path가 속한 파일 시스템의 사용량
pub fn stat(path: &str) -> Result<FsStat, SysError> {
    match route(path) {
        Route::Ram(_) => ram(|r| {
            let (used, files, limit) = r.usage();
            Ok(FsStat {
                total_bytes: limit as u64,
                used_bytes: used as u64,
                total_files: 0,
                used_files: files as u64,
                block_size: 1,
                persistent: 0,
            })
        }),
        Route::Disk(_) => disk(|d| {
            let s = d.stats()?;
            let bs = BLOCK_SIZE as u64;
            Ok(FsStat {
                total_bytes: s.total_blocks as u64 * bs,
                used_bytes: (s.total_blocks - s.free_blocks) as u64 * bs,
                total_files: s.inode_count as u64,
                used_files: (s.inode_count - s.free_inodes) as u64,
                block_size: bs,
                persistent: 1,
            })
        }),
    }
}

/// 디스크 캐시를 비워요. 디스크가 없으면 할 일이 없어요.
pub fn sync() -> Result<(), SysError> {
    match DISK.lock().as_ref() {
        Some(d) => d.sync(),
        None => Ok(()),
    }
}

/// /disk를 모두 지우고 새로 포맷해요. 디스크 파일을 열어 둔 프로세스가 있으면 거절해요.
pub fn format_disk() -> Result<(), SysError> {
    if crate::scheduler::any_task(|t| t.files.lock().fds.iter().flatten().any(|h| h.is_disk_file())) {
        return Err(SysError::Busy);
    }
    let mut guard = DISK.lock();
    let old = guard.take().ok_or(SysError::NotFound)?;
    match old.reformat() {
        Ok(fresh) => {
            *guard = Some(fresh);
            Ok(())
        }
        Err(e) => Err(e), // 포맷하다 디스크 오류가 나면 /disk는 떨어진 채로 둬요.
    }
}

/// 전원을 끄기 전에: 디스크를 깔끔하게 내려요(상태를 CLEAN으로 적고 캐시 비우기).
pub fn unmount_all() -> Result<(), SysError> {
    match DISK.lock().as_mut() {
        Some(d) => d.unmount(),
        None => Ok(()),
    }
}
