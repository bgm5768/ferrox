//! MyFS 버전 2: 디스크 위에 사는, 직접 설계한 파일 시스템. (19단계에서 새로 짰어요)
//!
//! 5단계의 버전 1은 이름 27바이트, 파일 하나 268 KiB, 권한과 시각이 없었어요. 리눅스 명령(ls -l, cp -a,
//! tar, vi ...)을 /disk에서 그대로 쓰려고, ext2를 닮은 모양으로 다시 짰어요.
//!
//! 블록 = 4 KiB = 섹터 8개.
//!
//!   블록 0           1 ~ B          다음 I개                  나머지 전부
//!  +------------+--------------+--------------------------+-----------------------------+
//!  | 슈퍼블록    | 블록 비트맵    | 아이노드 표               | 데이터 블록                   |
//!  +------------+--------------+--------------------------+-----------------------------+
//!
//! 아이노드(128바이트, 블록 하나에 32개):
//!     모드 u32 (리눅스 st_mode: 종류 + 권한, 0이면 빈칸) | uid u32 | gid u32 | 링크 수 u32 | 크기 u64 |
//!     atime 초 i64 | mtime 초 i64 | ctime 초 i64 | 세 시각의 나노초 u32 x 3 |
//!     직접 블록 u32 x 12 | 간접 블록 u32 | 이중 간접 블록 u32 | 확장 속성 블록 u32 (48단계, 0이면 없음) | 세대 u32 (55단계) |
//!     예비 4바이트
//!   직접 12개(48 KiB) + 간접 1024개(4 MiB) + 이중 간접 1024 x 1024개(4 GiB)까지 가리켜요.
//!   블록 번호 0은 "아직 없음"(구멍)이에요. 0번 아이노드는 안 쓰고 1번이 루트예요.
//! 디렉터리: 내용이 256바이트짜리 항목의 배열인 파일이에요.
//!     아이노드 번호 u32 | 이름 길이 u8 | 종류 u8 (리눅스 DT_*) | 이름 250바이트
//!   아이노드 번호가 0인 칸은 지운 자리라서 다음에 다시 써요. "."과 ".."은 적지 않아요(vfs가 만들어요).
//! 심볼릭 링크: 가리키는 경로를 파일 내용처럼 데이터 블록에 적어요.
//!
//! 블록 캐시: 최근 블록 1024개(4 MiB)를 메모리에 들고 있어요. put_block은 캐시와 디스크에 함께 바로 써요(write-through).
//! 이름, 디렉터리, 권한 같은 메타데이터는 모두 이렇게 써서, 시스템 호출이 끝나면 장치에 가 있어요.
//! (54단계) 보통 파일의 내용은 메모리에 모았다가 1초쯤 안에 한꺼번에 써요(diskfs/writeback.rs). 갑자기 꺼져도 남아야 하는 내용은
//! 프로그램이 fsync나 sync를 불러야 해요(리눅스와 같아요).
//!
//! 열어 둔 채로 지운 파일: 링크 수가 0이 돼도 열어 둔 사람이 있으면 닫을 때까지 아이노드를 남겨요.
//! 그 사이에 꺼지면 "이름 없는 아이노드"가 남는데, 다음 마운트 때 찾아서 비워요.
//!
//! 버전 1 디스크를 마운트하면 내용을 모두 읽어서 버전 2로 새로 포맷한 뒤 다시 써 넣어요(한 번만).

use crate::ata::{AtaError, SECTOR_SIZE};
use crate::blockdev::Disk;
use crate::syscall::SysError;
use crate::vfs::{DirEnt, Meta, SetAttr, Time, S_IFDIR, S_IFLNK, S_IFMT, S_IFREG};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

mod undo; // (50단계) 명령 단위 되돌리기
pub use undo::Saved as SavedDisk;
mod writeback; // (54단계) 파일 내용 쓰기 모으기
#[allow(unused_imports)] // 호스트 시험(tools/fs-host-test)은 안 써요.
pub use writeback::{Tries, BATCH};
mod notes; // (55단계) 되돌리기 기록을 디스크에
#[allow(unused_imports)]
pub use notes::{note_bytes, Note, NOTE_MAX};
mod journal; // (55단계) 꺼져도 구조가 안 어긋나게
#[allow(unused_imports)]
pub use journal::LogStats;

pub const BLOCK_SIZE: usize = 4096;
const SECTORS_PER_BLOCK: u32 = (BLOCK_SIZE / SECTOR_SIZE) as u32;
type Block = [u8; BLOCK_SIZE];

const MAGIC: &[u8; 8] = b"MYOSDISK";
const VERSION: u32 = 2;
/// (55단계) 저널이 켜진 채로 쓰는 중인 디스크. 저널을 모르는 옛 커널은 이 번호를 모르니 건드리지 않아요. 깔끔히 내리면 2로 돌아와요.
const VERSION_LOGGED: u32 = 3;

const INODE_SIZE: usize = 128;
const INODES_PER_BLOCK: u32 = (BLOCK_SIZE / INODE_SIZE) as u32;
const DIRECT: usize = 12;
const PTRS: usize = BLOCK_SIZE / 4;
/// 파일 하나의 최대 크기(이중 간접까지)
pub const MAX_FILE_SIZE: u64 = ((DIRECT + PTRS + PTRS * PTRS) * BLOCK_SIZE) as u64;

const ROOT: u32 = 1;

const DIRENT_SIZE: usize = 256;
/// 디스크에 적는 이름의 최대 길이
pub const MAX_NAME: usize = DIRENT_SIZE - 6;

const STATE_CLEAN: u32 = 1;
const STATE_MOUNTED: u32 = 2;

/// 캐시에 들고 있을 블록 수(가장 적게). (32단계) 마운트할 때 힙에 남은 자리를 보고 늘려요(cache_limit).
const CACHE_BLOCKS: usize = 1024;
/// (32단계) 캐시 최대 블록 수(64 MiB)
const CACHE_MAX: usize = 16384;
/// (32단계) 한 번에 미리 읽을 블록 수(128 KiB)
const READAHEAD: usize = 32;

impl From<AtaError> for SysError {
    fn from(e: AtaError) -> SysError {
        crate::serial_println!("[disk] 입출력 오류: {:?}", e);
        SysError::Io
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SuperBlock {
    pub total_blocks: u32,
    pub inode_count: u32,
    pub bitmap_start: u32,
    pub bitmap_blocks: u32,
    pub inode_start: u32,
    pub inode_blocks: u32,
    pub data_start: u32,
    pub state: u32,
    pub mount_count: u32,
    /// (55단계) 저널의 아이노드(0이면 없음). 54단계까지는 예비(0)였고, 옛 커널이 쓰면 0으로 돌아가요(그러면 표시를 보고 찾아요).
    pub journal: u32,
    /// (55단계) 되돌리기 쪽지의 아이노드(notes.rs, 0이면 없음)
    pub notes: u32,
    /// (55단계) 저널에 아직 제자리에 안 쓴 일이 있을 수 있어요(디스크의 버전이 3).
    pub logged: bool,
}

impl SuperBlock {
    fn to_block(&self) -> Box<Block> {
        let mut b = Box::new([0u8; BLOCK_SIZE]);
        b[..8].copy_from_slice(MAGIC);
        let fields = [
            if self.logged { VERSION_LOGGED } else { VERSION }, BLOCK_SIZE as u32, self.total_blocks, self.inode_count, self.bitmap_start, self.bitmap_blocks,
            self.inode_start, self.inode_blocks, self.data_start, self.state, self.mount_count, self.journal, self.notes,
        ];
        for (i, v) in fields.iter().enumerate() {
            put_u32(&mut b[..], 8 + i * 4, *v);
        }
        b
    }

    fn from_block(b: &[u8], disk_blocks: u32) -> Option<SuperBlock> {
        if &b[..8] != MAGIC || !matches!(get_u32(b, 8), VERSION | VERSION_LOGGED) || get_u32(b, 12) != BLOCK_SIZE as u32 {
            return None;
        }
        let f = |i: usize| get_u32(b, 16 + i * 4);
        let sb = SuperBlock {
            total_blocks: f(0), inode_count: f(1), bitmap_start: f(2), bitmap_blocks: f(3), inode_start: f(4),
            inode_blocks: f(5), data_start: f(6), state: f(7), mount_count: f(8), journal: f(9), notes: f(10),
            logged: get_u32(b, 8) == VERSION_LOGGED,
        };
        let sane = sb.total_blocks <= disk_blocks
            && sb.bitmap_start == 1
            && sb.bitmap_blocks as usize * BLOCK_SIZE * 8 >= sb.total_blocks as usize
            && sb.inode_start == sb.bitmap_start + sb.bitmap_blocks
            && sb.inode_blocks * INODES_PER_BLOCK == sb.inode_count
            && sb.data_start == sb.inode_start + sb.inode_blocks
            && sb.data_start < sb.total_blocks;
        sane.then_some(sb)
    }
}

/// 디스크 위 아이노드 하나를 메모리로 읽어 온 모양
#[derive(Clone, Copy)]
struct Inode {
    mode: u32,
    uid: u32,
    gid: u32,
    nlink: u32,
    size: u64,
    atime: Time,
    mtime: Time,
    ctime: Time,
    direct: [u32; DIRECT],
    indirect: u32,
    dindirect: u32,
    /// (48단계) 확장 속성을 적은 블록(모양은 xattr.rs). 47단계까지는 예비(0)여서 옛 디스크는 "없음"이에요.
    xattr: u32,
    /// (55단계) 세대: 아이노드를 새로 만들 때마다 달라요(되돌리기 쪽지가 번호가 다시 쓰인 것을 알아봐요). 54단계까지는 예비(0)예요.
    gen: u32,
}

impl Inode {
    fn new(mode: u32, uid: u32, gid: u32) -> Inode {
        let now = Time::now();
        let nlink = if mode & S_IFMT == S_IFDIR { 2 } else { 1 };
        Inode { mode, uid, gid, nlink, size: 0, atime: now, mtime: now, ctime: now, direct: [0; DIRECT], indirect: 0, dindirect: 0, xattr: 0, gen: 0 }
    }

    fn decode(b: &[u8]) -> Inode {
        let mut direct = [0u32; DIRECT];
        for (i, d) in direct.iter_mut().enumerate() {
            *d = get_u32(b, 60 + i * 4);
        }
        let t = |s: usize, ns: usize| Time { sec: get_u64(b, s) as i64, nsec: get_u32(b, ns) };
        Inode {
            mode: get_u32(b, 0),
            uid: get_u32(b, 4),
            gid: get_u32(b, 8),
            nlink: get_u32(b, 12),
            size: get_u64(b, 16),
            atime: t(24, 48),
            mtime: t(32, 52),
            ctime: t(40, 56),
            direct,
            indirect: get_u32(b, 108),
            dindirect: get_u32(b, 112),
            xattr: get_u32(b, 116),
            gen: get_u32(b, 120),
        }
    }

    fn encode(&self, b: &mut [u8]) {
        b[..INODE_SIZE].fill(0);
        put_u32(b, 0, self.mode);
        put_u32(b, 4, self.uid);
        put_u32(b, 8, self.gid);
        put_u32(b, 12, self.nlink);
        put_u64(b, 16, self.size);
        put_u64(b, 24, self.atime.sec as u64);
        put_u64(b, 32, self.mtime.sec as u64);
        put_u64(b, 40, self.ctime.sec as u64);
        put_u32(b, 48, self.atime.nsec);
        put_u32(b, 52, self.mtime.nsec);
        put_u32(b, 56, self.ctime.nsec);
        for (i, d) in self.direct.iter().enumerate() {
            put_u32(b, 60 + i * 4, *d);
        }
        put_u32(b, 108, self.indirect);
        put_u32(b, 112, self.dindirect);
        put_u32(b, 116, self.xattr);
        put_u32(b, 120, self.gen);
    }

    fn is_dir(&self) -> bool {
        self.mode & S_IFMT == S_IFDIR
    }
}

/// df에 보여 줄 숫자들
pub struct DiskStats {
    pub total_blocks: u32,
    pub free_blocks: u32,
    pub inode_count: u32,
    pub free_inodes: u32,
}

/// 마운트 결과
pub struct MountInfo {
    pub formatted: bool,
    pub was_unclean: bool,
    /// 버전 1 디스크를 옮겨 담았으면 (파일 수, 바이트 수)
    pub migrated: Option<(usize, usize)>,
    /// 지난번에 열어 둔 채 지운 파일이 남아 있어서 비운 수
    pub orphans: usize,
    /// (54단계) 지난번에 쓰다가 꺼져서 아무도 안 가리키던 블록을 되찾은 수
    pub leaked: usize,
    /// (55단계) 저널에서 다시 한 기록 수
    pub replayed: usize,
    /// (55단계) 저널이 있나요, 이번에 처음 만들었나요
    pub journal: bool,
    pub journal_made: bool,
}

struct CacheEntry {
    data: Box<Block>,
    used: u64,
    /// (55단계) 제자리에 아직 안 썼어요. 캐시에서 빼면 안 돼요.
    pin: bool,
}

/// 마운트된 디스크 파일 시스템
pub struct DiskFs {
    disk: Disk,
    sb: SuperBlock,
    /// 블록 비트맵의 메모리 사본. 바뀔 때마다 그 블록을 바로 디스크에 써요.
    bitmap: Vec<u8>,
    free_blocks: u32,
    free_inodes: u32,
    /// 다음 빈 블록/아이노드를 찾기 시작할 곳
    block_hint: u32,
    inode_hint: u32,
    cache: BTreeMap<u32, CacheEntry>,
    clock: u64,
    /// (46단계) 파일이 많은 폴더의 이름표. 폴더의 칸을 고치는 곳(write_dir_slot)에서 함께 고쳐요.
    names: BTreeMap<u32, DirIndex>,
    /// 열린 파일 수(아이노드마다). 링크 수가 0인데 열려 있으면 닫힐 때 지워요.
    opens: BTreeMap<u32, u32>,
    pub cache_hits: u64,
    pub cache_misses: u64,
    /// (32단계) 미리 읽은 블록 수
    pub readahead_blocks: u64,
    /// (32단계) 캐시에 들고 있을 수 있는 블록 수
    cache_limit: usize,
    /// (32단계) 읽기 전용 마운트: 디스크에 아무것도 쓰지 않아요.
    ro: bool,
    /// (54단계) 아직 디스크에 안 내보낸 파일 내용(아이노드마다), 그 페이지 수, 그 페이지들이 쓸 블록 수(맡아 둔 자리)
    dirty: BTreeMap<u32, writeback::Dirty>,
    dirty_pages: usize,
    reserved: u32,
    /// (54단계) 파일이 언제부터 더러웠는지 재는 때
    epoch: u64,
    /// (54단계) 내보내 본 횟수. 파일들이 돌아가며 나가게 해요.
    rounds: u64,
    /// (54단계) 비트맵에는 쓰는 중인데 아무도 안 가리키는 블록이 있을지 몰라요. 그러면 CLEAN이라고 안 적어서 다음 마운트 때 되찾아요.
    leaked: bool,
    /// (54단계) 비우고 다시 쓰는 중인 파일: 닫을 때 바로 내보내서, 꺼졌을 때 빈 파일로 남는 틈을 줄여요.
    rewritten: BTreeSet<u32>,
    /// (54단계) 최근에 지운, 내용이 있던 파일의 (폴더, 이름). 같은 이름으로 다시 만들면 비우고 다시 쓴 것과 똑같이 다뤄요.
    removed: VecDeque<(u32, String)>,
    /// (55단계) 저널(없으면 블록을 제자리에 바로 써요)
    log: Option<journal::Log>,
    log_stats: LogStats,
    /// 묶는 중인 일의 깊이. 0이 될 때 저널에 적어요.
    depth: u32,
    /// 묶은 일이 반만 된 때예요: 묶은 것을 풀 때까지 저널을 적으면 안 돼요.
    whole: bool,
    /// 돌려줬지만 아직 다시 쓰면 안 되는 블록(비트맵과 같은 모양), 아직 안 적은 일이 돌려준 것, 적었지만 flush 전인 것
    held: Vec<u8>,
    wait_txn: Vec<u32>,
    wait_flush: Vec<u32>,
    /// 마지막으로 적은 뒤에 파일에 이은 새 블록 수
    linked: usize,
    /// 되돌리기 기록으로 남긴 옛 내용이 아직 저널에 없어요 / 있지만 flush 전이에요. 그 자리를 덮어쓰기 전에 확실히 해야 해요.
    saves_new: bool,
    saves_loose: bool,
    /// 캐시가 이만큼 차면 오래된 것을 빼요.
    evict_at: usize,
    /// 되돌리기 쪽지 파일, 마운트할 때 읽은 쪽지들, 이름이 없는데 쪽지가 붙잡고 있을지 모르는 아이노드들
    notes: Option<notes::Notes>,
    found: Vec<Note>,
    unclaimed: Vec<u32>,
    doomed: Vec<u32>,
    /// 다음 아이노드의 세대
    next_gen: u32,
}

/// (32단계) 힙 가운데 비어 있는 곳의 1/4까지 캐시로 써요. 디스크 칸 여러 개가 나눠 써요.
/// (40단계) 힙이 필요할 때 늘어서, 힙을 더 늘려 얻을 수 있는 메모리(allocator::available)로 재요.
fn cache_limit() -> usize {
    let free = crate::allocator::available() as usize;
    (free / 4 / (BLOCK_SIZE + 64)).clamp(CACHE_BLOCKS, CACHE_MAX)
}

/// (46단계) 폴더 하나의 이름표: 이름으로 칸을 바로 찾아요. 없으면 칸을 처음부터 다 읽어야 해서, 파일 2,000개를 만드는 데 1분이 걸렸어요.
struct DirIndex {
    by_name: BTreeMap<Box<[u8]>, (u32, u32)>, // 이름 -> (칸, 아이노드)
    slots: Vec<Option<Box<[u8]>>>,            // 칸 -> 이름(빈칸은 None)
    free: usize,                              // 이보다 앞에는 빈칸이 없어요
    used: u64,
}

/// 이름표를 만드는 폴더의 가장 작은 칸 수, 이름표들이 담는 이름의 최대 수
const INDEX_FROM: usize = 32;
const INDEX_NAMES: usize = 32768;

impl DirIndex {
    fn set(&mut self, slot: usize, entry: &[u8]) {
        if self.slots.len() <= slot {
            self.slots.resize(slot + 1, None);
        }
        if let Some(old) = self.slots[slot].take() {
            // rename은 새 칸을 먼저 쓰고 옛 칸을 지워요. 그 이름이 아직 이 칸을 가리킬 때만 지워요.
            if self.by_name.get(&old).is_some_and(|e| e.0 as usize == slot) {
                self.by_name.remove(&old);
            }
        }
        let ino = get_u32(entry, 0);
        if ino != 0 {
            let name: Box<[u8]> = entry[6..6 + (entry[4] as usize).min(MAX_NAME)].into();
            self.by_name.insert(name.clone(), (slot as u32, ino));
            self.slots[slot] = Some(name);
        } else {
            self.free = self.free.min(slot);
        }
    }

    /// 가장 앞의 빈칸(없으면 맨 끝 다음)
    fn free_slot(&mut self) -> usize {
        while self.slots.get(self.free).is_some_and(|s| s.is_some()) {
            self.free += 1;
        }
        self.free
    }
}

impl DiskFs {
    /// 디스크를 마운트해요. 빈 디스크면 포맷하고, 버전 1이면 옮겨 담아요.
    /// 다른 것이 든 디스크는 건드리지 않고 거절해요(EINVAL). erase면(mount -o format) 그래도 지우고 포맷해요.
    /// (32단계) ro면 디스크에 아무것도 쓰지 않아요: 빈 디스크·옛 버전은 포맷하지 않고 거절해요(EINVAL).
    /// 안 되면 디스크를 돌려줘요(다시 마운트할 수 있게).
    pub fn mount(disk: Disk, ro: bool, erase: bool) -> Result<(DiskFs, MountInfo), (SysError, Option<Disk>)> {
        Self::mount_with(disk, ro, erase, true)
    }

    /// (55단계) journal이 false면 저널을 새로 만들지 않아요(시험용).
    pub fn mount_with(disk: Disk, ro: bool, erase: bool, journal: bool) -> Result<(DiskFs, MountInfo), (SysError, Option<Disk>)> {
        let disk_blocks = disk.sectors / SECTORS_PER_BLOCK;
        let mut info = MountInfo { formatted: false, was_unclean: false, migrated: None, orphans: 0, leaked: 0, replayed: 0, journal, journal_made: false };
        let mut first = vec![0u8; BLOCK_SIZE];
        if let Err(e) = disk.read_sectors(0, &mut first) {
            return Err((e.into(), Some(disk)));
        }
        let sb = match SuperBlock::from_block(&first, disk_blocks) {
            Some(sb) if !erase => sb,
            _ => {
                if ro {
                    return Err((SysError::Invalid, Some(disk)));
                }
                if !erase && &first[..8] == MAGIC && get_u32(&first, 8) == 1 {
                    // 버전 1: 먼저 모두 읽어 둬요.
                    let (files, disk_back) = read_v1(disk).map_err(|e| (e, None))?;
                    let sb = match format(&disk_back) {
                        Ok(sb) => sb,
                        Err(e) => return Err((e, Some(disk_back))),
                    };
                    return Self::finish_mount(disk_back, sb, info, Some(files), false);
                }
                match if erase { Ok(true) } else { blank(&disk) } {
                    Ok(true) => {}
                    Ok(false) => return Err((SysError::Invalid, Some(disk))),
                    Err(e) => return Err((e, Some(disk))),
                }
                info.formatted = true;
                match format(&disk) {
                    Ok(sb) => sb,
                    Err(e) => return Err((e, Some(disk))),
                }
            }
        };
        info.was_unclean = sb.state == STATE_MOUNTED;
        Self::finish_mount(disk, sb, info, None, ro)
    }

    fn finish_mount(disk: Disk, sb: SuperBlock, info: MountInfo, old: Option<Vec<V1File>>, ro: bool)
        -> Result<(DiskFs, MountInfo), (SysError, Option<Disk>)> {
        let mut fs = DiskFs {
            disk, sb, bitmap: Vec::new(), free_blocks: 0, free_inodes: 0, block_hint: sb.data_start, inode_hint: 2,
            cache: BTreeMap::new(), names: BTreeMap::new(), clock: 0, opens: BTreeMap::new(), cache_hits: 0, cache_misses: 0,
            readahead_blocks: 0, cache_limit: cache_limit(), ro,
            dirty: BTreeMap::new(), dirty_pages: 0, reserved: 0, epoch: 1, rounds: 0, leaked: false, rewritten: BTreeSet::new(), removed: VecDeque::new(),
            log: None, log_stats: LogStats::default(), depth: 0, whole: false, held: Vec::new(), wait_txn: Vec::new(), wait_flush: Vec::new(), linked: 0, saves_new: false, saves_loose: false,
            evict_at: 0, notes: None, found: Vec::new(), unclaimed: Vec::new(), doomed: Vec::new(), next_gen: { let t = Time::now(); (t.sec as u32).wrapping_mul(0x9E37_79B1) ^ t.nsec },
        };
        match fs.load(info, old) {
            Ok(info) => Ok((fs, info)),
            Err(e) => Err((e, Some(fs.disk))),
        }
    }

    fn load(&mut self, mut info: MountInfo, old: Option<Vec<V1File>>) -> Result<MountInfo, SysError> {
        let fs = self;
        fs.held = vec![0u8; fs.sb.bitmap_blocks as usize * BLOCK_SIZE];
        // (55단계) 저널에 남은 일부터 다시 해요. 그다음에야 디스크의 나머지를 믿을 수 있어요.
        if fs.sb.journal != 0 && !fs.open_log(fs.sb.journal)? {
            if fs.sb.logged && !fs.ro {
                crate::serial_println!("[disk] 저널이 망가졌어요. 읽기 전용(mount -o ro)으로만 붙일 수 있어요");
                return Err(SysError::Io);
            }
            fs.sb.journal = 0;
        }
        if fs.sb.logged && fs.log.is_some() {
            info.replayed = fs.replay()?;
            if !fs.ro {
                fs.close_log()?;
            }
        }
        if fs.sb.logged {
            fs.sb.notes = 0; // 쪽지 파일은 켠 뒤에 지워지고 새로 생겼을 수 있어요. 아래에서 표시를 보고 찾아요.
        }
        let sb = fs.sb;
        fs.bitmap = vec![0u8; sb.bitmap_blocks as usize * BLOCK_SIZE];
        for i in 0..sb.bitmap_blocks {
            let b = fs.get_block(sb.bitmap_start + i)?;
            let at = i as usize * BLOCK_SIZE;
            fs.bitmap[at..at + BLOCK_SIZE].copy_from_slice(&b[..]);
        }
        fs.free_blocks = (sb.data_start..sb.total_blocks).filter(|&b| !fs.bit(b)).count() as u32;
        // 아이노드 표를 한 번 훑어요: 빈칸 세기 + 이름 없는 아이노드(열어 둔 채 지운 파일) 비우기
        let (mut orphans, mut stale) = (Vec::new(), Vec::new());
        for ino in 2..sb.inode_count {
            let inode = fs.read_inode(ino)?;
            if inode.mode == 0 {
                fs.free_inodes += 1;
            } else if inode.nlink == 0 {
                orphans.push(ino);
            } else if Self::is_log(&inode) && ino != fs.sb.journal {
                // (55단계) 옛 커널이 쓴 디스크예요: 슈퍼블록의 저널 번호는 지워졌지만 저널은 그대로 있어요.
                if fs.log.is_none() && fs.open_log(ino)? {
                    fs.sb.journal = ino;
                } else {
                    stale.push(ino);
                }
            } else if Self::is_notes(&inode) && ino != fs.sb.notes {
                // 켠 뒤에 만든 쪽지 파일이면 슈퍼블록에 아직 없어요. 옛 커널이 다녀갔으면(버전 2) 믿을 수 없어요.
                if sb.logged && fs.sb.notes == 0 { fs.sb.notes = ino } else { stale.push(ino) }
            }
        }
        if fs.sb.notes != 0 && !(fs.ro || fs.log.is_some() && fs.load_notes(fs.sb.notes)?) {
            let ino = core::mem::take(&mut fs.sb.notes);
            if ino < sb.inode_count && Self::is_notes(&fs.read_inode(ino)?) {
                stale.push(ino);
            }
        }
        if fs.ro {
            // 읽기 전용: 고아 아이노드도 그대로 두고 슈퍼블록도 안 건드려요. (54단계) 나중에 rw로 바꿨다 내려도 정리할 것이 남았다고 적어요.
            fs.leaked = info.was_unclean || !orphans.is_empty();
            info.journal = fs.log.is_some();
            return Ok(info);
        }
        // (55단계) 되돌리기 쪽지가 붙잡은 파일은 남겨요. 쪽지를 챙긴 다음 sweep이 나머지를 비워요.
        let noted = fs.noted_inodes();
        fs.unclaimed = orphans.iter().copied().filter(|i| noted.contains(i)).collect();
        orphans.retain(|i| !noted.contains(i));
        for ino in orphans.iter().chain(&stale) {
            if *ino < sb.inode_count && fs.read_inode(*ino)?.mode != 0 {
                fs.op(|fs| fs.destroy(*ino))?;
            }
        }
        info.orphans = orphans.len();
        if info.was_unclean {
            if let Some(n) = fs.reclaim_leaked()? {
                info.leaked = n;
                fs.clean_tails()?;
            }
        }
        // (55단계) 저널이 없으면 만들어요(54단계까지의 디스크, 새로 포맷한 디스크).
        if fs.log.is_none() && info.journal {
            info.journal_made = fs.make_log()?;
        }
        info.journal = fs.log.is_some();
        fs.sb.state = STATE_MOUNTED;
        fs.sb.mount_count += 1;
        fs.start_writing()?;
        if let Some(files) = old {
            info.migrated = Some(fs.restore_v1(files)?);
        }
        Ok(info)
    }

    /// (54단계) 깔끔히 안 내린 디스크면: 비트맵에는 쓰는 중인데 아무도 안 가리키는 블록을 돌려받아요. 블록은 비트맵에 먼저 적고
    /// 파일에 나중에 이어서, 그 사이에 꺼지면 이런 블록이 남아요. 조금이라도 이상한 디스크(범위 밖, 두 번 가리킴, 빈 블록을
    /// 가리킴)면 아무것도 안 건드리고 None을 돌려줘요.
    fn reclaim_leaked(&mut self) -> Result<Option<usize>, SysError> {
        let mut owned = vec![0u8; self.bitmap.len()];
        for ino in 1..self.sb.inode_count {
            let n = self.read_inode(ino)?;
            if n.mode == 0 {
                continue;
            }
            // (블록, 표의 깊이)
            let mut todo: Vec<(u32, u8)> = n.direct.iter().map(|&b| (b, 0)).collect();
            todo.extend([(n.xattr, 0), (n.indirect, 1), (n.dindirect, 2)]);
            while let Some((b, depth)) = todo.pop() {
                if b == 0 {
                    continue;
                }
                let (byte, mask) = (b as usize / 8, 1u8 << (b % 8));
                if b < self.sb.data_start || b >= self.sb.total_blocks || !self.bit(b) || owned[byte] & mask != 0 {
                    crate::serial_println!("[disk] 아이노드 {}의 블록 {}이(가) 이상해서 잃어버린 블록 찾기를 그만둬요", ino, b);
                    return Ok(None);
                }
                owned[byte] |= mask;
                if depth > 0 {
                    let t = self.get_block(b)?;
                    todo.extend((0..PTRS).map(|i| (get_u32(&t[..], i * 4), depth - 1)).filter(|e| e.0 != 0));
                }
            }
        }
        let lost: Vec<u32> = (self.sb.data_start..self.sb.total_blocks).filter(|&b| self.bit(b) && owned[b as usize / 8] & (1 << (b % 8)) == 0).collect();
        self.op(|fs| fs.undo_free(&lost))?;
        Ok(Some(lost.len()))
    }

    /// (54단계) 이어 쓰다가 꺼진 파일은 끝 뒤에 쓰다 만 내용이 남을 수 있어요. 나중에 파일을 늘리면 0이 아니라 그게 보이니 치워요.
    fn clean_tails(&mut self) -> Result<(), SysError> {
        // (55단계) 되돌리기의 그림자는 크기가 0이고 블록만 쥐고 있어요. 끝 뒤가 아니라 옛 내용이에요.
        let shadows: BTreeSet<u32> = self.found.iter().map(|n| n.shadow).collect();
        for ino in 2..self.sb.inode_count {
            let n = self.read_inode(ino)?;
            if n.mode & S_IFMT == S_IFREG && !shadows.contains(&ino) {
                self.op(|fs| fs.clean_tail(ino, n))?;
            }
        }
        Ok(())
    }

    fn clean_tail(&mut self, ino: u32, mut n: Inode) -> Result<(), SysError> {
        let (size, mut gone) = (n.size, Vec::new());
        self.free_from(&mut n, size.div_ceil(BLOCK_SIZE as u64) as usize, &mut gone)?;
        if !gone.is_empty() {
            self.write_inode(ino, &n)?;
            self.undo_free(&gone)?;
        }
        let within = (size % BLOCK_SIZE as u64) as usize;
        if within > 0 {
            if let Some((b, _)) = self.block_of(&mut n, (size / BLOCK_SIZE as u64) as usize, false)? {
                let mut t = self.get_block(b)?;
                if t[within..].iter().any(|&x| x != 0) {
                    t[within..].fill(0);
                    self.put_block(b, &t)?;
                }
            }
        }
        Ok(())
    }

    /// (55단계) 이제부터 써요: 슈퍼블록에 "쓰는 중"과 저널이 켜졌음을 적어요.
    fn start_writing(&mut self) -> Result<(), SysError> {
        self.sb.logged = self.log.is_some();
        self.write_superblock()?;
        if self.log.is_some() {
            self.flush_device()?; // 저널에 첫 기록을 쓰기 전에 장치에 가 있어야 해요.
        }
        Ok(())
    }

    /// (32단계) 열린 파일이 있나요(umount가 EBUSY를 낼지)
    pub fn has_open_files(&self) -> bool {
        !self.opens.is_empty()
    }

    /// (54단계) 열린 수를 모두 더한 것(같은 파일을 두 번 열었으면 2)
    pub fn open_count(&self) -> usize {
        self.opens.values().map(|&n| n as usize).sum()
    }

    /// (32단계) 내린 뒤 장치를 돌려받아요.
    pub fn into_disk(self) -> Disk {
        self.disk
    }

    pub fn read_only(&self) -> bool {
        self.ro
    }

    /// (32단계) mount -o remount,ro / rw. ro로 바꿀 때는 깔끔하게(CLEAN) 적어 두고, rw로 돌아오면 다시 MOUNTED.
    pub fn remount(&mut self, ro: bool) -> Result<(), SysError> {
        if ro == self.ro {
            return Ok(());
        }
        if ro {
            self.unmount()?;
            self.ro = true;
        } else {
            self.ro = false;
            self.sb.state = STATE_MOUNTED;
            // (55단계) 읽기 전용으로 붙였던 디스크면 되돌리기 쪽지를 이제 읽어요(sb.logged가 아직 디스크에 적힌 그대로일 때).
            if self.notes.is_none() && self.sb.notes != 0 && !(self.log.is_some() && self.load_notes(self.sb.notes).unwrap_or(false)) {
                self.sb.notes = 0; // 못 믿을 쪽지예요. 다음 마운트가 치워요.
            }
            let r = self.close_log().and_then(|_| self.start_writing()); // 읽기 전용일 때 메모리에서만 다시 한 일을 제자리에 써요.
            if r.is_err() {
                self.ro = true;
                return r;
            }
            self.clear_doomed()?;
        }
        Ok(())
    }

    /// 버전 1에서 읽어 둔 파일들을 다시 만들어요.
    fn restore_v1(&mut self, files: Vec<V1File>) -> Result<(usize, usize), SysError> {
        let mut count = 0;
        let mut bytes = 0;
        // 경로 -> 아이노드 (디렉터리)
        let mut dirs: BTreeMap<String, u32> = BTreeMap::new();
        dirs.insert(String::from("/"), ROOT);
        for f in files {
            let (parent, name) = match f.path.rfind('/') {
                Some(0) => ("/", &f.path[1..]),
                Some(i) => (&f.path[..i], &f.path[i + 1..]),
                None => continue,
            };
            let Some(&dir) = dirs.get(parent) else { continue };
            if f.is_dir {
                let ino = self.mkdir(dir, name, 0o755, 0, 0)?;
                dirs.insert(f.path.clone(), ino);
            } else {
                let ino = self.create(dir, name, 0o644, 0, 0)?;
                self.write(ino, 0, &f.data)?;
                bytes += f.data.len();
            }
            count += 1;
        }
        self.settle_all()?;
        Ok((count, bytes))
    }

    /// 디스크 내용을 모두 지우고 새로 포맷한 뒤 다시 마운트해요(format 명령).
    pub fn reformat(self) -> Result<DiskFs, SysError> {
        let sb = format(&self.disk)?;
        let info = MountInfo { formatted: true, was_unclean: false, migrated: None, orphans: 0, leaked: 0, replayed: 0, journal: true, journal_made: false };
        DiskFs::finish_mount(self.disk, sb, info, None, false).map(|(fs, _)| fs).map_err(|(e, _)| e)
    }

    pub fn disk(&self) -> &Disk {
        &self.disk
    }

    pub fn superblock(&self) -> &SuperBlock {
        &self.sb
    }

    fn write_superblock(&mut self) -> Result<(), SysError> {
        let b = self.sb.to_block();
        self.put_through(0, &b)
    }

    /// 모은 내용을 모두 내보내고 장치의 쓰기 캐시도 비워요.
    pub fn sync(&mut self) -> Result<(), SysError> {
        self.settle_all()?;
        self.commit_now()?;
        self.flush_device()
    }

    /// (54단계) 파일 하나만: 내용을 내보내고 장치의 쓰기 캐시를 비워요.
    pub fn fsync(&mut self, ino: u32) -> Result<(), SysError> {
        self.settle(ino)?;
        self.commit_now()?; // 옆에서 하던 일도 함께 적어요.
        self.flush_device()
    }

    /// 깔끔하게 내리기: 상태를 CLEAN으로 적고 캐시를 비워요. shutdown 직전에 불러요.
    pub fn unmount(&mut self) -> Result<(), SysError> {
        self.settle_all()?; // (54단계) 내용이 다 나간 다음에야 CLEAN이라고 적어요.
        self.op(|fs| fs.sign_notes())?;
        self.close_log()?; // (55단계) 저널의 일도 다 제자리에 가야 해요.
        if !self.leaked {
            self.sb.state = STATE_CLEAN; // 아니면 다음 마운트가 잃어버린 블록을 찾게 MOUNTED로 둬요.
        }
        self.sb.logged = false;
        let r = self.write_superblock().and_then(|_| self.flush_device());
        if r.is_err() {
            // 못 내렸으면 계속 쓸 수 있어요. CLEAN이라고 적힌 채로 쓰다가 꺼지면 다음 마운트가 정리를 건너뛰어요.
            self.sb.state = STATE_MOUNTED;
            let _ = self.start_writing();
        }
        r
    }

    // -----------------------------------------------------------------------
    // 블록 캐시
    // -----------------------------------------------------------------------

    fn get_block(&mut self, block: u32) -> Result<Box<Block>, SysError> {
        self.clock += 1;
        if let Some(e) = self.cache.get_mut(&block) {
            e.used = self.clock;
            self.cache_hits += 1;
            return Ok(e.data.clone());
        }
        self.cache_misses += 1;
        let mut data = Box::new([0u8; BLOCK_SIZE]);
        self.disk.read_sectors(block * SECTORS_PER_BLOCK, &mut data[..])?;
        self.remember(block, data.clone());
        Ok(data)
    }

    fn remember(&mut self, block: u32, data: Box<Block>) {
        if self.cache.len() >= self.evict_at.max(self.cache_limit) {
            // (32단계) 가장 오래 안 쓴 블록 1/16을 한꺼번에 빼요(한 블록씩 빼면 넣을 때마다 다 훑어요).
            // (55단계) 제자리에 안 쓴 블록은 못 빼요. 그런 것이 많으면 캐시가 잠깐 더 커져요.
            let n = (self.cache_limit / 16).max(1);
            let mut ages: Vec<u64> = self.cache.values().filter(|e| !e.pin).map(|e| e.used).collect();
            ages.sort_unstable();
            if let Some(&cut) = ages.get(n.min(ages.len()).wrapping_sub(1)) {
                self.cache.retain(|_, e| e.pin || e.used > cut);
            }
            self.evict_at = self.cache.len() + n;
        }
        self.cache.insert(block, CacheEntry { data, used: self.clock, pin: false });
    }

    /// 블록 캐시 크기(KiB)
    pub fn cache_kib(&self) -> usize {
        self.cache.len() * BLOCK_SIZE / 1024
    }

    // -----------------------------------------------------------------------
    // 블록 할당 (비트맵)
    // -----------------------------------------------------------------------

    fn bit(&self, block: u32) -> bool {
        self.bitmap[block as usize / 8] & (1 << (block % 8)) != 0
    }

    fn set_bit(&mut self, block: u32, used: bool) -> Result<(), SysError> {
        let byte = block as usize / 8;
        if used {
            self.bitmap[byte] |= 1 << (block % 8);
        } else {
            self.bitmap[byte] &= !(1 << (block % 8));
        }
        let which = byte / BLOCK_SIZE;
        let mut b = [0u8; BLOCK_SIZE];
        b.copy_from_slice(&self.bitmap[which * BLOCK_SIZE..(which + 1) * BLOCK_SIZE]);
        self.put_block(self.sb.bitmap_start + which as u32, &b)
    }

    /// 빈 데이터 블록 하나를 찾아 "쓰는 중"으로 표시해요. zero면 0으로 지워 둬요(간접 블록용).
    fn alloc_block(&mut self, zero: bool) -> Result<u32, SysError> {
        if self.room() == 0 {
            return Err(SysError::NoSpace);
        }
        let (start, end) = (self.sb.data_start, self.sb.total_blocks);
        let hint = self.block_hint.clamp(start, end - 1);
        let found = (hint..end).chain(start..hint).find(|&b| self.takeable(b));
        let block = found.ok_or(SysError::NoSpace)?;
        self.set_bit(block, true)?;
        self.free_blocks -= 1;
        self.block_hint = block + 1;
        if zero {
            self.put_block(block, &[0u8; BLOCK_SIZE])?;
        }
        Ok(block)
    }

    // -----------------------------------------------------------------------
    // 아이노드
    // -----------------------------------------------------------------------

    fn inode_place(&self, ino: u32) -> Result<(u32, usize), SysError> {
        if ino == 0 || ino >= self.sb.inode_count {
            return Err(SysError::NotFound);
        }
        Ok((self.sb.inode_start + ino / INODES_PER_BLOCK, (ino % INODES_PER_BLOCK) as usize * INODE_SIZE))
    }

    fn read_inode(&mut self, ino: u32) -> Result<Inode, SysError> {
        let (block, at) = self.inode_place(ino)?;
        let b = self.get_block(block)?;
        Ok(Inode::decode(&b[at..at + INODE_SIZE]))
    }

    fn live(&mut self, ino: u32) -> Result<Inode, SysError> {
        let inode = self.read_inode(ino)?;
        if inode.mode == 0 {
            return Err(SysError::NotFound);
        }
        Ok(inode)
    }

    fn write_inode(&mut self, ino: u32, inode: &Inode) -> Result<(), SysError> {
        let (block, at) = self.inode_place(ino)?;
        let mut b = self.get_block(block)?;
        inode.encode(&mut b[at..at + INODE_SIZE]);
        self.put_block(block, &b)
    }

    fn alloc_inode(&mut self, inode: &Inode) -> Result<u32, SysError> {
        if self.free_inodes == 0 {
            return Err(SysError::NoSpace);
        }
        let count = self.sb.inode_count;
        let hint = self.inode_hint.clamp(2, count - 1);
        for ino in (hint..count).chain(2..hint) {
            if self.read_inode(ino)?.mode == 0 {
                self.next_gen = self.next_gen.wrapping_add(1).max(1);
                self.write_inode(ino, &Inode { gen: self.next_gen, ..*inode })?;
                self.free_inodes -= 1;
                self.inode_hint = ino + 1;
                return Ok(ino);
            }
        }
        Err(SysError::NoSpace)
    }

    /// 아이노드와 그 블록을 모두 돌려줘요.
    fn destroy(&mut self, ino: u32) -> Result<(), SysError> {
        self.names.remove(&ino);
        self.discard(ino); // (54단계) 지운 파일에 쓴 것은 내보낼 까닭이 없어요.
        self.rewritten.remove(&ino);
        let mut inode = self.read_inode(ino)?;
        if inode.is_dir() {
            self.removed.retain(|(d, _)| *d != ino); // 이 번호를 새 폴더가 다시 쓸 수 있어요.
        }
        // (50단계) 가리키는 것을 먼저 지우고 비트맵을 나중에 고쳐요. 거꾸로 하다 꺼지면 이미 빈 블록을 가리키는 고아가 남아서
        // 다음 마운트가 실패했어요(EIO).
        let mut gone = Vec::new();
        self.free_from(&mut inode, 0, &mut gone)?;
        let xattr = inode.xattr;
        self.write_inode(ino, &Inode { mode: 0, ..Inode::new(0, 0, 0) })?;
        self.free_inodes += 1;
        if ino < self.inode_hint {
            self.inode_hint = ino;
        }
        if xattr != 0 {
            let _ = self.undo_free(&[xattr]); // (48단계) 확장 속성 블록. 잘못된 번호면 undo_free가 거절해요.
        }
        self.undo_free(&gone)
    }

    // -----------------------------------------------------------------------
    // 파일 안의 블록 찾기
    // -----------------------------------------------------------------------

    /// 표 블록(간접 블록)의 i번째 칸. allocate면 없을 때 새로 받아 적어요.
    fn table_slot(&mut self, table: u32, i: usize, allocate: bool, zero_new: bool) -> Result<Option<(u32, bool)>, SysError> {
        let mut t = self.get_block(table)?;
        let b = get_u32(&t[..], i * 4);
        if b != 0 {
            return Ok(Some((b, false)));
        }
        if !allocate {
            return Ok(None);
        }
        let nb = self.alloc_block(zero_new)?;
        put_u32(&mut t[..], i * 4, nb);
        self.put_block(table, &t)?;
        Ok(Some((nb, true)))
    }

    /// 파일 안의 index번째 블록이 디스크의 몇 번 블록인지. (블록, 방금 받은 블록인지)
    fn block_of(&mut self, inode: &mut Inode, index: usize, allocate: bool) -> Result<Option<(u32, bool)>, SysError> {
        if index < DIRECT {
            if inode.direct[index] != 0 {
                return Ok(Some((inode.direct[index], false)));
            }
            if !allocate {
                return Ok(None);
            }
            inode.direct[index] = self.alloc_block(false)?;
            return Ok(Some((inode.direct[index], true)));
        }
        let index = index - DIRECT;
        if index < PTRS {
            if inode.indirect == 0 {
                if !allocate {
                    return Ok(None);
                }
                inode.indirect = self.alloc_block(true)?;
            }
            return self.table_slot(inode.indirect, index, allocate, false);
        }
        let index = index - PTRS;
        if index >= PTRS * PTRS {
            return Err(SysError::FileTooBig);
        }
        if inode.dindirect == 0 {
            if !allocate {
                return Ok(None);
            }
            inode.dindirect = self.alloc_block(true)?;
        }
        let Some((mid, _)) = self.table_slot(inode.dindirect, index / PTRS, allocate, true)? else {
            return Ok(None);
        };
        self.table_slot(mid, index % PTRS, allocate, false)
    }

    /// 파일의 from번째 블록부터 끝까지 표에서 빼서 gone에 모아요(줄이기, 지우기). 부른 쪽이 아이노드를 적은 다음 돌려줘요.
    fn free_from(&mut self, inode: &mut Inode, from: usize, gone: &mut Vec<u32>) -> Result<(), SysError> {
        for i in from.min(DIRECT)..DIRECT {
            if inode.direct[i] != 0 {
                gone.push(inode.direct[i]);
                inode.direct[i] = 0;
            }
        }
        if inode.indirect != 0 {
            let start = from.saturating_sub(DIRECT);
            if self.free_table(inode.indirect, start, gone)? {
                gone.push(inode.indirect);
                inode.indirect = 0;
            }
        }
        if inode.dindirect != 0 {
            let start = from.saturating_sub(DIRECT + PTRS);
            let t = self.get_block(inode.dindirect)?;
            let mut all_empty = true;
            let mut changed = false;
            let mut t2 = t.clone();
            for j in 0..PTRS {
                let mid = get_u32(&t[..], j * 4);
                if mid == 0 {
                    continue;
                }
                let sub_start = start.saturating_sub(j * PTRS);
                if sub_start >= PTRS {
                    all_empty = false;
                    continue;
                }
                if self.free_table(mid, sub_start, gone)? {
                    gone.push(mid);
                    put_u32(&mut t2[..], j * 4, 0);
                    changed = true;
                } else {
                    all_empty = false;
                }
            }
            if all_empty {
                gone.push(inode.dindirect);
                inode.dindirect = 0;
            } else if changed {
                self.put_block(inode.dindirect, &t2)?;
            }
        }
        Ok(())
    }

    /// 간접 블록 table의 start번째 칸부터 비워요. 표가 통째로 비었으면 true.
    fn free_table(&mut self, table: u32, start: usize, gone: &mut Vec<u32>) -> Result<bool, SysError> {
        let mut t = self.get_block(table)?;
        let mut changed = false;
        for i in start..PTRS {
            let b = get_u32(&t[..], i * 4);
            if b != 0 {
                gone.push(b);
                put_u32(&mut t[..], i * 4, 0);
                changed = true;
            }
        }
        let empty = (0..PTRS).all(|i| get_u32(&t[..], i * 4) == 0);
        if changed && !empty {
            self.put_block(table, &t)?;
        }
        Ok(empty)
    }

    // -----------------------------------------------------------------------
    // 내용 읽고 쓰기
    // -----------------------------------------------------------------------

    fn read_data(&mut self, inode: &mut Inode, offset: u64, buf: &mut [u8]) -> Result<usize, SysError> {
        if offset >= inode.size {
            return Ok(0);
        }
        let total = (buf.len() as u64).min(inode.size - offset) as usize;
        let mut done = 0;
        while done < total {
            let pos = offset as usize + done;
            let within = pos % BLOCK_SIZE;
            let n = (BLOCK_SIZE - within).min(total - done);
            match self.block_of(inode, pos / BLOCK_SIZE, false)? {
                Some((b, _)) => {
                    if !self.cache.contains_key(&b) {
                        self.read_ahead(inode, pos / BLOCK_SIZE, b)?;
                    }
                    let block = self.get_block(b)?;
                    buf[done..done + n].copy_from_slice(&block[within..within + n]);
                }
                None => buf[done..done + n].fill(0),
            }
            done += n;
        }
        Ok(total)
    }

    /// (32단계) 캐시에 없는 블록을 읽을 때, 그 뒤로 디스크에 붙어 있는 파일 블록을 한 요청으로 함께 읽어 둬요.
    fn read_ahead(&mut self, inode: &mut Inode, index: usize, first: u32) -> Result<(), SysError> {
        if inode.size == 0 {
            return Ok(());
        }
        let last = ((inode.size - 1) / BLOCK_SIZE as u64) as usize;
        let mut run = 1usize;
        while run < READAHEAD && index + run <= last {
            match self.block_of(inode, index + run, false)? {
                Some((b, _)) if b == first + run as u32 && !self.cache.contains_key(&b) => run += 1,
                _ => break,
            }
        }
        if run == 1 {
            return Ok(());
        }
        let mut buf = vec![0u8; run * BLOCK_SIZE];
        self.disk.read_sectors(first * SECTORS_PER_BLOCK, &mut buf)?;
        self.cache_misses += 1;
        self.readahead_blocks += run as u64 - 1;
        self.clock += 1;
        for i in 0..run {
            let mut data = Box::new([0u8; BLOCK_SIZE]);
            data.copy_from_slice(&buf[i * BLOCK_SIZE..(i + 1) * BLOCK_SIZE]);
            self.remember(first + i as u32, data);
        }
        // 첫 블록은 곧 get_block이 다시 세요.
        self.cache_misses -= 1;
        Ok(())
    }

    fn write_data(&mut self, ino: u32, inode: &mut Inode, offset: u64, bytes: &[u8]) -> Result<usize, SysError> {
        let end = offset.checked_add(bytes.len() as u64).ok_or(SysError::FileTooBig)?;
        if end > MAX_FILE_SIZE {
            return Err(SysError::FileTooBig);
        }
        let mut done = 0;
        let mut result = Ok(());
        while done < bytes.len() {
            let pos = offset as usize + done;
            let within = pos % BLOCK_SIZE;
            let n = (BLOCK_SIZE - within).min(bytes.len() - done);
            let (b, fresh) = match self.block_of(inode, pos / BLOCK_SIZE, true) {
                Ok(Some(found)) => found,
                Ok(None) => unreachable!(),
                Err(e) => {
                    result = Err(e);
                    break;
                }
            };
            let mut block = if n == BLOCK_SIZE {
                Box::new([0u8; BLOCK_SIZE])
            } else if fresh {
                Box::new([0u8; BLOCK_SIZE])
            } else {
                self.get_block(b)?
            };
            block[within..within + n].copy_from_slice(&bytes[done..done + n]);
            self.put_block(b, &block)?;
            done += n;
            // 큰 쓰기 중에도 키보드와 다른 프로세스가 멈추지 않게, 블록 몇 개마다 잠깐 인터럽트를 받아요.
            // (락을 쥔 채라서 여기서는 못 해요. vfs가 조각내서 불러요.)
        }
        if done > 0 && offset + done as u64 > inode.size {
            inode.size = offset + done as u64;
        }
        let now = Time::now();
        inode.mtime = now;
        inode.ctime = now;
        self.write_inode(ino, inode)?;
        match result {
            Err(e) if done == 0 => Err(e),
            _ => Ok(done),
        }
    }

    // -----------------------------------------------------------------------
    // 디렉터리
    // -----------------------------------------------------------------------

    /// 디렉터리의 모든 칸: (칸 번호, 아이노드 번호, 종류, 이름). 빈칸은 빼요.
    fn dir_entries(&mut self, dir: u32) -> Result<Vec<(usize, u32, u8, String)>, SysError> {
        let mut inode = self.live(dir)?;
        if !inode.is_dir() {
            return Err(SysError::NotDir);
        }
        let mut raw = vec![0u8; inode.size as usize];
        self.read_data(&mut inode, 0, &mut raw)?;
        let mut out = Vec::new();
        for (slot, e) in raw.chunks_exact(DIRENT_SIZE).enumerate() {
            let ino = get_u32(e, 0);
            let len = (e[4] as usize).min(MAX_NAME);
            if ino != 0 {
                out.push((slot, ino, e[5], String::from_utf8_lossy(&e[6..6 + len]).into_owned()));
            }
        }
        Ok(out)
    }

    fn find(&mut self, dir: u32, name: &str) -> Result<(usize, u32), SysError> {
        let mut inode = self.live(dir)?;
        if !inode.is_dir() {
            return Err(SysError::NotDir);
        }
        if inode.size as usize / DIRENT_SIZE >= INDEX_FROM {
            let found = self.index(dir, &mut inode)?.by_name.get(name.as_bytes());
            return found.map(|e| (e.0 as usize, e.1)).ok_or(SysError::NotFound);
        }
        let found = self.dir_scan(&mut inode, |raw| {
            let len = (raw[4] as usize).min(MAX_NAME);
            get_u32(raw, 0) != 0 && &raw[6..6 + len] == name.as_bytes()
        })?;
        found.ok_or(SysError::NotFound)
    }

    /// 디렉터리의 칸을 앞에서부터 보며 want가 고른 첫 칸을 찾아요: (칸 번호, 아이노드 번호).
    /// (50단계) 한 칸씩 읽던 것을 블록째 읽어요. 파일 천 개가 든 폴더에 하나 더 만드는 데 20 ms씩 걸렸어요.
    fn dir_scan(&mut self, inode: &mut Inode, want: impl Fn(&[u8]) -> bool) -> Result<Option<(usize, u32)>, SysError> {
        let size = inode.size as usize / DIRENT_SIZE * DIRENT_SIZE;
        let mut buf = alloc::vec![0u8; BLOCK_SIZE.min(size)];
        for at in (0..size).step_by(BLOCK_SIZE) {
            let n = BLOCK_SIZE.min(size - at);
            self.read_data(inode, at as u64, &mut buf[..n])?;
            if let Some(i) = buf[..n].chunks_exact(DIRENT_SIZE).position(&want) {
                return Ok(Some((at / DIRENT_SIZE + i, get_u32(&buf, i * DIRENT_SIZE))));
            }
        }
        Ok(None)
    }

    /// (46단계) 이 폴더의 이름표. 없으면 폴더를 한 번 읽어 만들어요.
    fn index(&mut self, dir: u32, inode: &mut Inode) -> Result<&mut DirIndex, SysError> {
        self.clock += 1;
        if !self.names.contains_key(&dir) {
            let mut raw = vec![0u8; inode.size as usize];
            self.read_data(inode, 0, &mut raw)?;
            let mut index = DirIndex { by_name: BTreeMap::new(), slots: Vec::with_capacity(raw.len() / DIRENT_SIZE), free: usize::MAX, used: 0 };
            for (slot, e) in raw.chunks_exact(DIRENT_SIZE).enumerate() {
                index.set(slot, e);
            }
            index.free = 0;
            // 너무 많이 모이면 오래 안 쓴 폴더의 것부터 버려요.
            while self.names.values().map(|i| i.slots.len()).sum::<usize>() + index.slots.len() > INDEX_NAMES {
                let Some(oldest) = self.names.iter().min_by_key(|(_, i)| i.used).map(|(d, _)| *d) else { break };
                self.names.remove(&oldest);
            }
            self.names.insert(dir, index);
        }
        let index = self.names.get_mut(&dir).unwrap();
        index.used = self.clock;
        Ok(index)
    }

    fn write_dir_slot(&mut self, dir: u32, slot: usize, entry: &[u8; DIRENT_SIZE]) -> Result<(), SysError> {
        let mut inode = self.live(dir)?;
        let mtime = Time::now();
        if let Err(e) = self.write_data(dir, &mut inode, (slot * DIRENT_SIZE) as u64, entry) {
            self.names.remove(&dir); // 어디까지 썼는지 몰라요. 다음에 디스크에서 다시 읽어요.
            return Err(e);
        }
        if let Some(index) = self.names.get_mut(&dir) {
            index.set(slot, entry);
        }
        inode.mtime = mtime;
        Ok(())
    }

    fn dir_add(&mut self, dir: u32, name: &str, ino: u32, mode: u32) -> Result<(), SysError> {
        let mut inode = self.live(dir)?;
        let end = inode.size as usize / DIRENT_SIZE;
        let slot = if end >= INDEX_FROM {
            self.index(dir, &mut inode)?.free_slot()
        } else {
            self.dir_scan(&mut inode, |raw| get_u32(raw, 0) == 0)?.map_or(end, |(slot, _)| slot)
        };
        self.write_dir_slot(dir, slot, &dirent(name, ino, mode))
    }

    fn check_name(name: &str) -> Result<(), SysError> {
        if name.is_empty() || name == "." || name == ".." || name.contains('/') {
            return Err(SysError::Invalid);
        }
        if name.len() > MAX_NAME {
            return Err(SysError::NameTooLong);
        }
        Ok(())
    }

    fn touch_dir(&mut self, dir: u32, nlink_delta: i32) -> Result<(), SysError> {
        let mut d = self.live(dir)?;
        let now = Time::now();
        d.mtime = now;
        d.ctime = now;
        d.nlink = (d.nlink as i32 + nlink_delta).max(0) as u32;
        self.write_inode(dir, &d)
    }

    // -----------------------------------------------------------------------
    // vfs.rs가 부르는 일들 (디렉터리 아이노드 + 이름)
    // -----------------------------------------------------------------------

    pub fn root(&self) -> u32 {
        ROOT
    }

    pub fn lookup(&mut self, dir: u32, name: &str) -> Result<u32, SysError> {
        Ok(self.find(dir, name)?.1)
    }

    fn make(&mut self, dir: u32, name: &str, inode: Inode) -> Result<u32, SysError> {
        Self::check_name(name)?;
        if self.find(dir, name).is_ok() {
            return Err(SysError::Exists);
        }
        Self::not_hidden(&inode)?;
        let ino = self.alloc_inode(&inode)?;
        if let Err(e) = self.dir_add(dir, name, ino, inode.mode) {
            let _ = self.destroy(ino);
            return Err(e);
        }
        self.touch_dir(dir, if inode.is_dir() { 1 } else { 0 })?;
        if let Some(at) = self.removed.iter().position(|(d, n)| *d == dir && n == name) {
            self.removed.remove(at);
            self.rewritten.insert(ino);
        }
        Ok(ino)
    }

    pub fn create(&mut self, dir: u32, name: &str, perm: u32, uid: u32, gid: u32) -> Result<u32, SysError> {
        self.op(|fs| fs.make(dir, name, Inode::new(S_IFREG | (perm & 0o7777), uid, gid)))
    }

    pub fn mknod(&mut self, dir: u32, name: &str, mode: u32, uid: u32, gid: u32) -> Result<u32, SysError> {
        self.op(|fs| fs.make(dir, name, Inode::new(mode, uid, gid)))
    }

    pub fn mkdir(&mut self, dir: u32, name: &str, perm: u32, uid: u32, gid: u32) -> Result<u32, SysError> {
        self.op(|fs| fs.make(dir, name, Inode::new(S_IFDIR | (perm & 0o7777), uid, gid)))
    }

    pub fn symlink(&mut self, dir: u32, name: &str, target: &str, uid: u32, gid: u32) -> Result<u32, SysError> {
        if target.is_empty() {
            return Err(SysError::NotFound);
        }
        self.op(|fs| {
            let ino = fs.make(dir, name, Inode::new(S_IFLNK | 0o777, uid, gid))?;
            let mut inode = fs.live(ino)?;
            if let Err(e) = fs.write_data(ino, &mut inode, 0, target.as_bytes()) {
                let _ = fs.detach(dir, name, false); // (55단계) 어디도 안 가리키는 링크를 남기지 않아요.
                return Err(e);
            }
            Ok(ino)
        })
    }

    pub fn link(&mut self, dir: u32, name: &str, ino: u32) -> Result<(), SysError> {
        self.op(|fs| fs.link_in(dir, name, ino))
    }

    fn link_in(&mut self, dir: u32, name: &str, ino: u32) -> Result<(), SysError> {
        Self::check_name(name)?;
        let mut inode = self.live(ino)?;
        if inode.is_dir() {
            return Err(SysError::Perm);
        }
        if self.find(dir, name).is_ok() {
            return Err(SysError::Exists);
        }
        self.dir_add(dir, name, ino, inode.mode)?;
        inode.nlink += 1;
        inode.ctime = Time::now();
        self.write_inode(ino, &inode)?;
        self.touch_dir(dir, 0)
    }

    /// 이름 하나를 지워요(이름을 먼저 지우고, 그다음 링크 수를 줄여요).
    fn detach(&mut self, dir: u32, name: &str, want_dir: bool) -> Result<(), SysError> {
        let (slot, ino) = self.find(dir, name)?;
        let mut inode = self.live(ino)?;
        match (inode.is_dir(), want_dir) {
            (true, false) => return Err(SysError::IsDir),
            (false, true) => return Err(SysError::NotDir),
            (true, true) => {
                if !self.dir_entries(ino)?.is_empty() {
                    return Err(SysError::NotEmpty);
                }
            }
            _ => {}
        }
        self.write_dir_slot(dir, slot, &[0u8; DIRENT_SIZE])?;
        self.touch_dir(dir, if want_dir { -1 } else { 0 })?;
        if inode.mode & S_IFMT == S_IFREG && self.read_inode(ino)?.size > 0 {
            if self.removed.len() >= 64 {
                self.removed.pop_front();
            }
            self.removed.push_back((dir, String::from(name)));
        }
        inode.nlink = if want_dir { 0 } else { inode.nlink.saturating_sub(1) };
        inode.ctime = Time::now();
        self.write_inode(ino, &inode)?;
        if inode.nlink == 0 && self.opens.get(&ino).copied().unwrap_or(0) == 0 {
            self.destroy(ino)?;
        }
        Ok(())
    }

    pub fn unlink(&mut self, dir: u32, name: &str) -> Result<(), SysError> {
        self.op(|fs| fs.detach(dir, name, false))
    }

    pub fn rmdir(&mut self, dir: u32, name: &str) -> Result<(), SysError> {
        self.op(|fs| fs.detach(dir, name, true))
    }

    pub fn rename(&mut self, odir: u32, oname: &str, ndir: u32, nname: &str) -> Result<(), SysError> {
        self.op(|fs| fs.rename_in(odir, oname, ndir, nname))
    }

    fn rename_in(&mut self, odir: u32, oname: &str, ndir: u32, nname: &str) -> Result<(), SysError> {
        Self::check_name(nname)?;
        let (oslot, ino) = self.find(odir, oname)?;
        if odir == ndir && oname == nname {
            return Ok(());
        }
        // (54단계) 새 파일에 다 쓰고 이름을 바꾸는 프로그램이 많아요. 이름보다 내용이 먼저 디스크에 가야, 꺼져도 빈 파일이 안 남아요.
        self.settle(ino)?;
        let mut inode = self.live(ino)?;
        if let Ok((_, existing)) = self.find(ndir, nname) {
            if existing == ino {
                return Ok(());
            }
            let target_dir = self.live(existing)?.is_dir();
            match (inode.is_dir(), target_dir) {
                (true, false) => return Err(SysError::NotDir),
                (false, true) => return Err(SysError::IsDir),
                (true, true) => self.rmdir(ndir, nname)?,
                (false, false) => self.unlink(ndir, nname)?,
            }
        }
        if odir == ndir {
            // 같은 폴더 안에서는 제자리에서 이름만 바꿔요. 다른 칸으로 옮기면, 폴더를 훑으며 이름을 바꾸는 프로그램이 같은 파일을 또 만나요.
            self.write_dir_slot(odir, oslot, &dirent(nname, ino, inode.mode))?;
        } else {
            // 새 이름을 먼저 넣고 옛 이름을 지워요(도중에 꺼지면 이름이 둘 남을 수는 있어도 잃지는 않아요).
            self.dir_add(ndir, nname, ino, inode.mode)?;
            self.write_dir_slot(odir, oslot, &[0u8; DIRENT_SIZE])?;
        }
        let moving_dir = inode.is_dir();
        if odir != ndir {
            self.touch_dir(odir, if moving_dir { -1 } else { 0 })?;
            self.touch_dir(ndir, if moving_dir { 1 } else { 0 })?;
        } else {
            self.touch_dir(odir, 0)?;
        }
        inode = self.live(ino)?;
        inode.ctime = Time::now();
        self.write_inode(ino, &inode)
    }

    /// (48단계) renameat2(RENAME_EXCHANGE): 두 이름이 가리키는 것을 맞바꿔요. 칸 두 개를 고쳐 써요
    /// (도중에 꺼지면 한 파일의 이름이 둘이 될 수는 있어도, 디렉터리 칸이 깨지지는 않아요).
    pub fn exchange(&mut self, a: u32, an: &str, b: u32, bn: &str) -> Result<(), SysError> {
        self.op(|fs| fs.exchange_in(a, an, b, bn))
    }

    fn exchange_in(&mut self, a: u32, an: &str, b: u32, bn: &str) -> Result<(), SysError> {
        let ((aslot, x), (bslot, y)) = (self.find(a, an)?, self.find(b, bn)?);
        if x == y {
            return Ok(());
        }
        self.settle(x)?;
        self.settle(y)?;
        let (mut xi, mut yi) = (self.live(x)?, self.live(y)?);
        for (dir, slot, name, ino, mode) in [(a, aslot, an, y, yi.mode), (b, bslot, bn, x, xi.mode)] {
            self.write_dir_slot(dir, slot, &dirent(name, ino, mode))?;
        }
        let d = if a != b { yi.is_dir() as i32 - xi.is_dir() as i32 } else { 0 };
        self.touch_dir(a, d)?;
        self.touch_dir(b, -d)?;
        let now = Time::now();
        // 디렉터리였다면 touch_dir가 방금 고쳤을 수도 있어서(부모이면서 대상일 수는 없어요) 그대로 다시 써도 돼요.
        xi.ctime = now;
        yi.ctime = now;
        self.write_inode(x, &xi)?;
        self.write_inode(y, &yi)
    }

    /// (48단계) 확장 속성 블록을 읽어요. 없으면 None.
    pub fn xattr_read(&mut self, ino: u32) -> Result<Option<Vec<u8>>, SysError> {
        let n = self.live(ino)?;
        if n.xattr == 0 {
            return Ok(None);
        }
        // 망가지거나 일부러 꾸민 이미지가 다른 블록을 가리켜도 데이터 블록 밖은 보지 않아요.
        if n.xattr < self.sb.data_start || n.xattr >= self.sb.total_blocks || !self.bit(n.xattr) {
            return Err(SysError::Io);
        }
        Ok(Some(self.get_block(n.xattr)?.to_vec()))
    }

    /// (48단계) 확장 속성을 통째로 바꿔요(None이면 지워요). 새 블록을 다 쓴 다음 아이노드가 가리키게 하고 옛 블록을
    /// 돌려줘요. 그래서 도중에 꺼져도 옛것이나 새것 가운데 하나가 그대로 있어요.
    pub fn xattr_write(&mut self, ino: u32, data: Option<&[u8]>) -> Result<(), SysError> {
        self.op(|fs| fs.xattr_write_in(ino, data))
    }

    fn xattr_write_in(&mut self, ino: u32, data: Option<&[u8]>) -> Result<(), SysError> {
        let mut n = self.live(ino)?;
        let old = n.xattr;
        n.xattr = match data {
            Some(d) => {
                let mut b = vec![0u8; BLOCK_SIZE]; // 커널 스택(32 KiB)을 아껴요.
                b.get_mut(..d.len()).ok_or(SysError::NoSpace)?.copy_from_slice(d);
                let new = self.alloc_block(false)?;
                self.put_block(new, b[..].try_into().unwrap())?;
                new
            }
            None => 0,
        };
        n.ctime = Time::now();
        self.write_inode(ino, &n)?;
        if old != 0 {
            let _ = self.undo_free(&[old]);
        }
        Ok(())
    }

    /// (48단계) 파일 길이 뒤로 받아 둔 블록을 돌려줘요(fallocate가 도중에 ENOSPC로 멈췄을 때).
    pub fn trim_tail(&mut self, ino: u32) -> Result<(), SysError> {
        self.op(|fs| fs.trim_tail_in(ino))
    }

    fn trim_tail_in(&mut self, ino: u32) -> Result<(), SysError> {
        self.settle(ino)?;
        let mut n = self.live(ino)?;
        let keep = n.size.div_ceil(BLOCK_SIZE as u64) as usize;
        let mut gone = Vec::new();
        self.free_from(&mut n, keep, &mut gone)?;
        self.write_inode(ino, &n)?;
        self.undo_free(&gone) // (50단계) 아이노드를 적은 다음에 비워요.
    }

    pub fn meta(&mut self, ino: u32) -> Result<Meta, SysError> {
        let mut n = self.live(ino)?;
        self.newest(ino, &mut n);
        let mut blocks = 0u64;
        let nblocks = n.size.div_ceil(BLOCK_SIZE as u64);
        // 블록 수는 크기로 어림해요(구멍은 세지 않아요).
        blocks += nblocks * (BLOCK_SIZE as u64 / 512);
        Ok(Meta {
            mode: n.mode,
            uid: n.uid,
            gid: n.gid,
            nlink: n.nlink,
            size: n.size,
            atime: n.atime,
            mtime: n.mtime,
            ctime: n.ctime,
            rdev: 0,
            blocks,
            blksize: BLOCK_SIZE as u32,
            ino: ino as u64,
            dev: crate::vfs::DEV_DISK,
        })
    }

    pub fn is_dir(&mut self, ino: u32) -> Result<bool, SysError> {
        Ok(self.live(ino)?.is_dir())
    }

    pub fn size(&mut self, ino: u32) -> Result<u64, SysError> {
        let mut n = self.live(ino)?;
        self.newest(ino, &mut n);
        Ok(n.size)
    }

    pub fn readlink(&mut self, ino: u32) -> Result<String, SysError> {
        let mut n = self.live(ino)?;
        if n.mode & S_IFMT != S_IFLNK {
            return Err(SysError::Invalid);
        }
        let mut buf = vec![0u8; n.size.min(4096) as usize];
        let len = self.read_data(&mut n, 0, &mut buf)?;
        buf.truncate(len);
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    pub fn setattr(&mut self, ino: u32, attr: &SetAttr) -> Result<(), SysError> {
        self.op(|fs| fs.setattr_in(ino, attr))
    }

    /// (55단계) 저널과 되돌리기 쪽지의 표시(uid와 gid)는 아무 파일도 못 가져요. 꾸민 쪽지로 남의 파일을 "되돌리게" 하면 안 돼요.
    fn not_hidden(n: &Inode) -> Result<(), SysError> {
        if (n.uid == journal::LOG_UID || n.uid == notes::NOTE_UID) && n.gid == journal::LOG_GID { Err(SysError::Invalid) } else { Ok(()) }
    }

    fn setattr_in(&mut self, ino: u32, attr: &SetAttr) -> Result<(), SysError> {
        if let Some(len) = attr.size {
            self.set_size(ino, len)?;
        }
        let mut n = self.live(ino)?;
        if let Some(m) = attr.mode {
            n.mode = (n.mode & S_IFMT) | (m & 0o7777);
        }
        if let Some(u) = attr.uid {
            n.uid = u;
        }
        if let Some(g) = attr.gid {
            n.gid = g;
        }
        Self::not_hidden(&n)?;
        if let Some(t) = attr.atime {
            n.atime = t;
        }
        if let Some(t) = attr.mtime {
            n.mtime = t;
        }
        self.dirty_times(ino, attr.mtime);
        n.ctime = Time::now();
        self.write_inode(ino, &n)
    }

    pub fn read(&mut self, ino: u32, offset: u64, buf: &mut [u8]) -> Result<usize, SysError> {
        let mut n = self.live(ino)?;
        if n.is_dir() {
            return Err(SysError::IsDir);
        }
        self.newest(ino, &mut n);
        self.read_dirty(ino, &mut n, offset, buf)
    }

    pub fn write(&mut self, ino: u32, offset: u64, bytes: &[u8]) -> Result<usize, SysError> {
        let mut n = self.live(ino)?;
        if n.is_dir() {
            return Err(SysError::IsDir);
        }
        if n.mode & S_IFMT == S_IFREG {
            return self.write_dirty(ino, n, offset, bytes); // (54단계)
        }
        self.op(|fs| fs.write_data(ino, &mut n, offset, bytes))
    }

    /// 파일 길이를 len으로. 줄이면 뒤 블록을 돌려주고, 마지막 블록의 남는 부분은 0으로 지워요.
    /// (54단계) 내용이 있던 파일을 비우려고 해요: 다시 쓰고 닫을 때 바로 내보내게 적어 둬요. 되돌리기 기록이 옛 내용을 먼저 옮겨
    /// 가면 비울 때는 이미 길이가 0이라서, 부르는 쪽이 그 전에 불러요.
    pub fn rewriting(&mut self, ino: u32) -> Result<(), SysError> {
        if self.size(ino)? > 0 {
            self.rewritten.insert(ino);
        }
        Ok(())
    }

    pub fn set_size(&mut self, ino: u32, len: u64) -> Result<(), SysError> {
        self.op(|fs| fs.set_size_in(ino, len))
    }

    fn set_size_in(&mut self, ino: u32, len: u64) -> Result<(), SysError> {
        if len == 0 {
            self.rewriting(ino)?;
            self.discard(ino); // (54단계) 버릴 내용은 내보내지 않아요.
        } else {
            self.settle(ino)?;
        }
        let mut n = self.live(ino)?;
        if n.is_dir() {
            return Err(SysError::IsDir);
        }
        if len > MAX_FILE_SIZE {
            return Err(SysError::FileTooBig);
        }
        let mut gone = Vec::new();
        if len < n.size {
            let keep_blocks = (len as usize).div_ceil(BLOCK_SIZE);
            self.free_from(&mut n, keep_blocks, &mut gone)?;
            // 남는 마지막 블록의 뒷부분을 0으로(나중에 늘리면 0이 보여야 해요).
            let within = len as usize % BLOCK_SIZE;
            if within != 0 {
                if let Some((b, _)) = self.block_of(&mut n, len as usize / BLOCK_SIZE, false)? {
                    let mut block = self.get_block(b)?;
                    block[within..].fill(0);
                    self.put_block(b, &block)?;
                }
            }
        }
        n.size = len;
        let now = Time::now();
        n.mtime = now;
        n.ctime = now;
        self.write_inode(ino, &n)?;
        self.undo_free(&gone)
    }

    pub fn readdir(&mut self, dir: u32) -> Result<Vec<DirEnt>, SysError> {
        Ok(self
            .dir_entries(dir)?
            .into_iter()
            .map(|(slot, ino, t, name)| DirEnt { name, ino: ino as u64, mode: (t as u32) << 12, at: slot as u64 + 1 })
            .collect())
    }

    pub fn opened(&mut self, ino: u32) {
        *self.opens.entry(ino).or_insert(0) += 1;
    }

    /// (54단계) 프로그램이 파일을 닫아요: 비우고 다시 쓴 파일이면 바로 내보내요. 마지막으로 닫을 때까지는 안 기다려요(되돌리기 기록과
    /// 쓰기 차례도 파일을 연 것으로 세서, 그때가 늦게 오거나 안 와요).
    pub fn closing(&mut self, ino: u32) {
        if self.dirty_of(ino) > 0 && self.rewritten.remove(&ino) {
            let _ = self.flush_some(ino); // 한 묶음까지만. 더 크면 writeback 태스크가 이어서 해요.
        }
        self.finished(ino);
    }

    pub fn closed(&mut self, ino: u32) {
        let left = match self.opens.get_mut(&ino) {
            Some(n) => {
                *n -= 1;
                *n
            }
            None => return,
        };
        if left == 0 {
            self.opens.remove(&ino);
            self.rewritten.remove(&ino);
            if matches!(self.read_inode(ino), Ok(n) if n.mode != 0 && n.nlink == 0) {
                if self.ro {
                    self.unclaimed.push(ino); // (55단계) 다시 rw가 되면 sweep이 비워요.
                    return;
                }
                let _ = self.op(|fs| fs.destroy(ino)); // 못 적어도 메모리에서는 지웠고, 다음 일과 함께 적혀요.
            }
        }
    }

    /// (54단계) 이름은 없어졌고 붙잡은 것도 하나뿐인가요(놓으면 사라져요)
    pub fn only_held(&mut self, ino: u32) -> bool {
        self.opens.get(&ino) == Some(&1) && !matches!(self.live(ino), Ok(n) if n.nlink > 0)
    }

    pub fn is_open(&self, ino: u32) -> bool {
        self.opens.contains_key(&ino)
    }

    pub fn stats(&self) -> Result<DiskStats, SysError> {
        Ok(DiskStats {
            total_blocks: self.sb.total_blocks,
            free_blocks: self.room(),
            inode_count: self.sb.inode_count - 2,
            free_inodes: self.free_inodes,
        })
    }
}

/// 폴더의 칸 하나
fn dirent(name: &str, ino: u32, mode: u32) -> [u8; DIRENT_SIZE] {
    let mut e = [0u8; DIRENT_SIZE];
    put_u32(&mut e, 0, ino);
    e[4] = name.len() as u8;
    e[5] = (mode >> 12) as u8; // DT_* = 종류 비트 >> 12
    e[6..6 + name.len()].copy_from_slice(name.as_bytes());
    e
}

/// MyFS가 있거나 빈 디스크인가요?
pub fn usable(disk: &Disk) -> bool {
    let mut first = vec![0u8; BLOCK_SIZE];
    disk.read_sectors(0, &mut first).is_ok() && (&first[..8] == MAGIC || blank(disk) == Ok(true))
}

/// 빈 디스크인가요? 파일 시스템, 파티션 표, 묶음 파일의 표시는 앞 132 KiB나 맨 끝 64 KiB에 있어요. 거기와, 고르게 떨어진 16곳이 모두 0일 때만
/// 비었다고 봐요.
fn blank(disk: &Disk) -> Result<bool, SysError> {
    let blocks = disk.sectors / SECTORS_PER_BLOCK;
    let mut b = vec![0u8; BLOCK_SIZE];
    for i in (0..blocks.min(33)).chain((1..17).map(|n| (blocks as u64 * n / 17) as u32)).chain(blocks.saturating_sub(16)..blocks) {
        disk.read_sectors(i * SECTORS_PER_BLOCK, &mut b)?;
        if b.iter().any(|&x| x != 0) {
            return Ok(false);
        }
    }
    let tail = disk.sectors % SECTORS_PER_BLOCK * 512;
    if tail > 0 {
        disk.read_sectors(blocks * SECTORS_PER_BLOCK, &mut b[..tail as usize])?;
    }
    Ok(b.iter().all(|&x| x == 0))
}

/// 빈 디스크에 MyFS 버전 2를 새로 만들어요.
/// 크기 정하기: 블록 4개(16 KiB)에 아이노드 하나, 32의 배수로 맞춰요.
fn format(disk: &Disk) -> Result<SuperBlock, SysError> {
    let total_blocks = disk.sectors / SECTORS_PER_BLOCK;
    if total_blocks < 32 {
        return Err(SysError::NoSpace); // 128 KiB보다 작은 디스크는 안 받아요.
    }
    let bitmap_blocks = (total_blocks as usize).div_ceil(BLOCK_SIZE * 8) as u32;
    let inode_count = ((total_blocks / 4).clamp(64, 65536) / INODES_PER_BLOCK) * INODES_PER_BLOCK;
    let inode_blocks = inode_count / INODES_PER_BLOCK;
    let sb = SuperBlock {
        total_blocks,
        inode_count,
        bitmap_start: 1,
        bitmap_blocks,
        inode_start: 1 + bitmap_blocks,
        inode_blocks,
        data_start: 1 + bitmap_blocks + inode_blocks,
        state: STATE_CLEAN,
        mount_count: 0,
        journal: 0,
        notes: 0,
        logged: false,
    };
    let zero = vec![0u8; BLOCK_SIZE];
    let wb = |block: u32, data: &[u8]| -> Result<(), SysError> { Ok(disk.write_sectors(block * SECTORS_PER_BLOCK, data)?) };
    wb(0, &zero)?;
    for i in 0..bitmap_blocks {
        let mut b = vec![0u8; BLOCK_SIZE];
        for bit in 0..(BLOCK_SIZE * 8) as u32 {
            let block = i * (BLOCK_SIZE * 8) as u32 + bit;
            // 메타데이터 블록과, 디스크 끝 너머(비트맵의 남는 비트)는 "쓰는 중"으로 둬요.
            if block < sb.data_start || block >= total_blocks {
                b[bit as usize / 8] |= 1 << (bit % 8);
            }
        }
        wb(sb.bitmap_start + i, &b)?;
    }
    for i in 0..inode_blocks {
        let mut b = vec![0u8; BLOCK_SIZE];
        if i == 0 {
            let root = Inode::new(S_IFDIR | 0o755, 0, 0);
            root.encode(&mut b[ROOT as usize * INODE_SIZE..]);
        }
        wb(sb.inode_start + i, &b)?;
    }
    wb(0, &sb.to_block()[..])?;
    disk.flush()?;
    crate::serial_println!("[disk] 버전 2로 포맷: {:?}", sb);
    Ok(sb)
}

/// 버전 1에서 읽어 온 파일 하나
struct V1File {
    path: String,
    is_dir: bool,
    data: Vec<u8>,
}

/// 버전 1 디스크를 모두 읽어요(디렉터리가 먼저 나오게 깊이 우선으로).
fn read_v1(disk: Disk) -> Result<(Vec<V1File>, Disk), SysError> {
    let (mut old, _) = crate::diskfs1::DiskFs::mount(disk)?;
    let mut out = Vec::new();
    let mut stack = vec![String::from("/")];
    while let Some(dir) = stack.pop() {
        let ino = old.lookup(&dir)?;
        for e in old.list(ino)? {
            let path = if dir == "/" { alloc::format!("/{}", e.name) } else { alloc::format!("{}/{}", dir, e.name) };
            if e.is_dir {
                out.push(V1File { path: path.clone(), is_dir: true, data: Vec::new() });
                stack.push(path);
            } else {
                let f = old.lookup(&path)?;
                let mut data = vec![0u8; old.size(f)?];
                let n = old.read(f, 0, &mut data)?;
                data.truncate(n);
                out.push(V1File { path, is_dir: false, data });
            }
        }
    }
    // 부모 디렉터리가 먼저 오게 경로 깊이로 정렬해요.
    out.sort_by_key(|f| f.path.matches('/').count());
    crate::serial_println!("[disk] 버전 1 디스크에서 {}개를 읽었어요. 버전 2로 옮겨요.", out.len());
    Ok((out, old.into_disk()))
}

fn get_u32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn put_u32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn get_u64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

fn put_u64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}
