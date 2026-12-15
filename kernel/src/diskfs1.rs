//! (19단계) 옛 디스크 형식(버전 1) 읽기용. 마운트할 때 버전 1 디스크를 찾으면 이 코드로 모두 읽어서
//! 새 형식(diskfs.rs, 버전 2)으로 옮겨요. 그 밖에는 쓰지 않아요.
#![allow(dead_code)]
//! MyFS: 디스크 위에 사는, 직접 설계한 작은 파일 시스템.
//!
//! 램디스크(fs.rs)는 Rust의 Vec과 String으로 파일을 들고 있어서 전원을 끄면 사라져요.
//! 디스크에는 "Vec"이 없어요. 번호가 붙은 칸(블록)만 잔뜩 있을 뿐이에요. 그래서 "어느 칸에 무엇이
//! 있는지"를 디스크 자신에 적어 두는 약속이 필요해요. 그 약속이 파일 시스템의 "디스크 배치"예요.
//! 유닉스의 ext2를 아주 작게 줄인 모양이에요.
//!
//! 블록 = 1 KiB = 섹터 2개. 4 MiB 디스크라면 블록 4096개예요.
//!
//!   블록 0           1 ~ B          다음 I개                 나머지 전부
//!  +------------+--------------+-------------------------+------------------------------+
//!  | 슈퍼블록    | 블록 비트맵    | 아이노드 표             | 데이터 블록                    |
//!  | 이름표,크기  | 블록마다 1비트  | 아이노드 64바이트 x N   | 파일 내용, 디렉터리 내용,        |
//!  | 각 영역 위치 | 1 = 쓰는 중    | (블록 하나에 16개)       | 간접 블록                       |
//!  +------------+--------------+-------------------------+------------------------------+
//!
//! 슈퍼블록: "MYOSDISK"라는 이름표, 버전, 전체 블록 수, 각 영역의 시작 위치. 마운트할 때 맨 먼저 읽어요.
//!           이름표가 없으면 빈 디스크로 보고 포맷해요.
//! 비트맵:   블록 하나에 1비트. 0이면 비어 있고 1이면 누가 쓰는 중이에요. 메타데이터 영역(0번부터
//!           데이터 시작 전까지)은 포맷할 때 1로 표시해 둬요. 메모리에도 사본을 들고 있다가,
//!           바뀔 때마다 그 부분을 바로 디스크에 써요.
//! 아이노드: 파일이나 디렉터리 하나의 정보. 이름은 없어요(이름은 디렉터리에 있어요).
//!             종류(0 빈칸, 1 파일, 2 디렉터리) u16 | 예비 u16 | 크기(바이트) u32 |
//!             직접 블록 번호 u32 x 12 | 간접 블록 번호 u32 | 예비 u32         = 64바이트
//!           직접 블록 12개로 12 KiB까지 가리키고, 더 크면 "간접 블록" 하나를 써요. 간접 블록은
//!           블록 번호 256개(1 KiB / 4바이트)를 담은 블록이라 256 KiB를 더 가리켜요.
//!           그래서 파일 하나는 최대 (12 + 256) KiB = 268 KiB예요.
//!           블록 번호 0은 "아직 없음"이라는 뜻이에요(0번 블록은 슈퍼블록이라 데이터로 쓸 일이 없어요).
//!           0번 아이노드는 쓰지 않고(디렉터리 항목에서 "빈칸" 표시로 써요), 1번이 루트 디렉터리예요.
//! 디렉터리: 내용이 32바이트짜리 항목의 배열인 파일이에요.
//!             아이노드 번호 u32 | 이름 길이 u8 | 이름 27바이트
//!           아이노드 번호가 0인 칸은 지운 자리라서 다음에 다시 써요.
//!
//! 캐시는 없어요(write-through). 쓰기는 그 자리에서 바로 디스크로 가고, 읽기도 매번 디스크에서 읽어요.
//! 느리지만, 쓰기 시스템 호출이 끝나면 데이터가 이미 디스크(정확히는 디스크의 캐시)에 있어서
//! 언제 꺼도 그때까지 쓴 내용은 남아요. 저널은 없어서 "쓰는 도중"에 꺼지면 어긋날 수 있어요.

use crate::ata::{AtaDisk, SECTOR_SIZE};
use crate::fs::ListEntry;
use crate::syscall::SysError;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

pub const BLOCK_SIZE: usize = 1024;
const SECTORS_PER_BLOCK: u32 = (BLOCK_SIZE / SECTOR_SIZE) as u32;
type Block = [u8; BLOCK_SIZE];

const MAGIC: &[u8; 8] = b"MYOSDISK";
const VERSION: u32 = 1;

const INODE_SIZE: usize = 64;
const INODES_PER_BLOCK: u32 = (BLOCK_SIZE / INODE_SIZE) as u32;
const DIRECT: usize = 12;
const PTRS_PER_BLOCK: usize = BLOCK_SIZE / 4;
/// 파일 하나의 최대 크기: 직접 블록 12개 + 간접 블록이 가리키는 256개
pub const MAX_FILE_SIZE: usize = (DIRECT + PTRS_PER_BLOCK) * BLOCK_SIZE;

const ROOT: u32 = 1;

const KIND_FREE: u16 = 0;
const KIND_FILE: u16 = 1;
const KIND_DIR: u16 = 2;

const DIRENT_SIZE: usize = 32;
/// 디스크에 적는 이름의 최대 길이
pub const MAX_NAME: usize = DIRENT_SIZE - 5;

/// 슈퍼블록의 상태 칸: 마운트하면 MOUNTED로 바꾸고, shutdown으로 깔끔하게 내리면 CLEAN으로 돌려놔요.
/// 다음 부팅에 MOUNTED로 남아 있으면 "지난번에 제대로 안 끄고 꺼졌구나"를 알 수 있어요.
const STATE_CLEAN: u32 = 1;
const STATE_MOUNTED: u32 = 2;


/// 슈퍼블록 (0번 블록 맨 앞). 숫자는 모두 리틀 엔디언 u32.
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
}

impl SuperBlock {
    /// 바이트 배치: 이름표 8 | 버전 | 블록 크기 | 이어서 위 필드들 순서대로
    fn to_block(&self) -> Block {
        let mut b = [0u8; BLOCK_SIZE];
        b[..8].copy_from_slice(MAGIC);
        let fields = [
            VERSION,
            BLOCK_SIZE as u32,
            self.total_blocks,
            self.inode_count,
            self.bitmap_start,
            self.bitmap_blocks,
            self.inode_start,
            self.inode_blocks,
            self.data_start,
            self.state,
            self.mount_count,
        ];
        for (i, v) in fields.iter().enumerate() {
            put_u32(&mut b, 8 + i * 4, *v);
        }
        b
    }

    /// 이름표나 숫자가 이상하면 None (빈 디스크이거나 다른 형식이에요).
    fn from_block(b: &Block, disk_blocks: u32) -> Option<SuperBlock> {
        if &b[..8] != MAGIC || get_u32(b, 8) != VERSION || get_u32(b, 12) != BLOCK_SIZE as u32 {
            return None;
        }
        let f = |i: usize| get_u32(b, 16 + i * 4);
        let sb = SuperBlock {
            total_blocks: f(0),
            inode_count: f(1),
            bitmap_start: f(2),
            bitmap_blocks: f(3),
            inode_start: f(4),
            inode_blocks: f(5),
            data_start: f(6),
            state: f(7),
            mount_count: f(8),
        };
        // 앞뒤가 맞는지 확인해요. 망가진 슈퍼블록을 믿으면 엉뚱한 블록을 덮어쓸 수 있어요.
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
    kind: u16,
    size: u32,
    direct: [u32; DIRECT],
    indirect: u32,
}

impl Inode {
    const EMPTY: Inode = Inode { kind: KIND_FREE, size: 0, direct: [0; DIRECT], indirect: 0 };

    fn decode(bytes: &[u8]) -> Inode {
        let mut direct = [0u32; DIRECT];
        for (i, d) in direct.iter_mut().enumerate() {
            *d = get_u32(bytes, 8 + i * 4);
        }
        Inode {
            kind: u16::from_le_bytes([bytes[0], bytes[1]]),
            size: get_u32(bytes, 4),
            direct,
            indirect: get_u32(bytes, 8 + DIRECT * 4),
        }
    }

    fn encode(&self, bytes: &mut [u8]) {
        bytes[..INODE_SIZE].fill(0);
        bytes[..2].copy_from_slice(&self.kind.to_le_bytes());
        put_u32(bytes, 4, self.size);
        for (i, d) in self.direct.iter().enumerate() {
            put_u32(bytes, 8 + i * 4, *d);
        }
        put_u32(bytes, 8 + DIRECT * 4, self.indirect);
    }
}

/// df에 보여 줄 숫자들
pub struct DiskStats {
    pub total_blocks: u32,
    pub free_blocks: u32,
    pub inode_count: u32,
    pub free_inodes: u32,
}

/// 마운트된 디스크 파일 시스템
pub struct DiskFs {
    disk: AtaDisk,
    sb: SuperBlock,
    /// 블록 비트맵의 메모리 사본. 바뀔 때마다 그 블록을 바로 디스크에 써요.
    bitmap: Vec<u8>,
}

/// 마운트 결과: 새로 포맷했는지, 지난번에 깔끔하게 내리지 않았는지
pub struct MountInfo {
    pub formatted: bool,
    pub was_unclean: bool,
}

impl DiskFs {
    /// 디스크를 마운트해요. 슈퍼블록이 없으면(빈 디스크) 먼저 포맷해요.
    pub fn mount(disk: AtaDisk) -> Result<(DiskFs, MountInfo), SysError> {
        let disk_blocks = disk.sectors / SECTORS_PER_BLOCK;
        let mut block = [0u8; BLOCK_SIZE];
        read_block(&disk, 0, &mut block)?;
        let mut info = MountInfo { formatted: false, was_unclean: false };
        let sb = match SuperBlock::from_block(&block, disk_blocks) {
            Some(sb) => sb,
            None => {
                info.formatted = true;
                format(&disk)?
            }
        };
        info.was_unclean = sb.state == STATE_MOUNTED;
        let mut fs = DiskFs { disk, sb, bitmap: Vec::new() };
        // 비트맵 전체를 메모리로 읽어요.
        fs.bitmap = vec![0u8; sb.bitmap_blocks as usize * BLOCK_SIZE];
        for i in 0..sb.bitmap_blocks {
            read_block(&fs.disk, sb.bitmap_start + i, &mut block)?;
            let at = i as usize * BLOCK_SIZE;
            fs.bitmap[at..at + BLOCK_SIZE].copy_from_slice(&block);
        }
        // "지금 쓰는 중" 표시를 남겨요.
        fs.sb.state = STATE_MOUNTED;
        fs.sb.mount_count += 1;
        fs.write_superblock()?;
        Ok((fs, info))
    }

    /// 디스크 내용을 모두 지우고 새로 포맷한 뒤 다시 마운트해요(셸의 format 명령).
    pub fn reformat(self) -> Result<DiskFs, SysError> {
        format(&self.disk)?;
        DiskFs::mount(self.disk).map(|(fs, _)| fs)
    }

    /// (19단계) 옮겨 담은 뒤 디스크를 돌려받아요.
    pub fn into_disk(self) -> AtaDisk {
        self.disk
    }

    pub fn disk(&self) -> &AtaDisk {
        &self.disk
    }

    pub fn superblock(&self) -> &SuperBlock {
        &self.sb
    }

    fn write_superblock(&self) -> Result<(), SysError> {
        write_block(&self.disk, 0, &self.sb.to_block())
    }

    /// 디스크 캐시를 비워요. 우리 쪽에는 캐시가 없으니 디스크에게 "갖고 있는 걸 다 적어"만 하면 돼요.
    pub fn sync(&self) -> Result<(), SysError> {
        self.disk.flush()?;
        Ok(())
    }

    /// 깔끔하게 내리기: 상태를 CLEAN으로 적고 캐시를 비워요. shutdown 직전에 불러요.
    pub fn unmount(&mut self) -> Result<(), SysError> {
        self.sb.state = STATE_CLEAN;
        self.write_superblock()?;
        self.sync()
    }

    // -----------------------------------------------------------------------
    // 블록 할당 (비트맵)
    // -----------------------------------------------------------------------

    fn bit(&self, block: u32) -> bool {
        self.bitmap[block as usize / 8] & (1 << (block % 8)) != 0
    }

    /// 비트 하나를 바꾸고, 그 비트가 든 비트맵 블록을 디스크에 바로 써요.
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
        write_block(&self.disk, self.sb.bitmap_start + which as u32, &b)
    }

    /// 빈 데이터 블록 하나를 찾아 "쓰는 중"으로 표시해요.
    /// zero가 true면 내용을 0으로 지워 둬요(간접 블록은 "모두 0 = 아직 없음"으로 시작해야 하니까요).
    /// 파일 내용 블록은 지우지 않아요. 대신 write_data가 새 블록을 항상 블록 전체로 써서,
    /// 예전 파일의 내용이 새 파일에 보이는 일이 없게 해요. 디스크 쓰기가 한 번 줄어요.
    fn alloc_block(&mut self, zero: bool) -> Result<u32, SysError> {
        let found = (self.sb.data_start..self.sb.total_blocks).find(|&b| !self.bit(b));
        let block = found.ok_or(SysError::NoSpace)?;
        self.set_bit(block, true)?;
        if zero {
            write_block(&self.disk, block, &[0u8; BLOCK_SIZE])?;
        }
        Ok(block)
    }

    fn free_block(&mut self, block: u32) -> Result<(), SysError> {
        // 데이터 영역 밖의 번호를 "비움"으로 표시하면 메타데이터를 덮어쓰게 돼요. 망가진 아이노드 대비.
        if block < self.sb.data_start || block >= self.sb.total_blocks {
            return Err(SysError::Io);
        }
        self.set_bit(block, false)
    }

    // -----------------------------------------------------------------------
    // 아이노드
    // -----------------------------------------------------------------------

    /// 아이노드 ino가 든 블록 번호와 그 블록 안의 위치
    fn inode_place(&self, ino: u32) -> Result<(u32, usize), SysError> {
        if ino == 0 || ino >= self.sb.inode_count {
            return Err(SysError::NotFound);
        }
        Ok((self.sb.inode_start + ino / INODES_PER_BLOCK, (ino % INODES_PER_BLOCK) as usize * INODE_SIZE))
    }

    fn read_inode(&self, ino: u32) -> Result<Inode, SysError> {
        let (block, at) = self.inode_place(ino)?;
        let mut b = [0u8; BLOCK_SIZE];
        read_block(&self.disk, block, &mut b)?;
        Ok(Inode::decode(&b[at..at + INODE_SIZE]))
    }

    /// 쓰고 있는(빈칸이 아닌) 아이노드만 돌려줘요. 지워진 파일 번호면 NotFound.
    fn live_inode(&self, ino: u32) -> Result<Inode, SysError> {
        let inode = self.read_inode(ino)?;
        if inode.kind == KIND_FREE {
            return Err(SysError::NotFound);
        }
        Ok(inode)
    }

    /// 아이노드 하나는 블록의 일부라서, 블록을 읽고 그 부분만 바꿔서 다시 써요.
    fn write_inode(&self, ino: u32, inode: &Inode) -> Result<(), SysError> {
        let (block, at) = self.inode_place(ino)?;
        let mut b = [0u8; BLOCK_SIZE];
        read_block(&self.disk, block, &mut b)?;
        inode.encode(&mut b[at..at + INODE_SIZE]);
        write_block(&self.disk, block, &b)
    }

    /// 빈 아이노드를 찾아 kind로 만들어요. 0번(안 씀), 1번(루트)은 건너뛰어요.
    fn alloc_inode(&mut self, kind: u16) -> Result<u32, SysError> {
        let mut b = [0u8; BLOCK_SIZE];
        for blk in 0..self.sb.inode_blocks {
            read_block(&self.disk, self.sb.inode_start + blk, &mut b)?;
            for slot in 0..INODES_PER_BLOCK {
                let ino = blk * INODES_PER_BLOCK + slot;
                let at = slot as usize * INODE_SIZE;
                if ino > ROOT && u16::from_le_bytes([b[at], b[at + 1]]) == KIND_FREE {
                    let inode = Inode { kind, ..Inode::EMPTY };
                    inode.encode(&mut b[at..at + INODE_SIZE]);
                    write_block(&self.disk, self.sb.inode_start + blk, &b)?;
                    return Ok(ino);
                }
            }
        }
        Err(SysError::NoSpace)
    }

    /// 파일 안의 index번째 블록이 디스크의 몇 번 블록인지 찾아요.
    /// allocate가 true면 없을 때 새로 받아서 연결해요(아이노드는 부른 쪽이 저장해요).
    /// 돌려주는 값: (블록 번호, 방금 새로 받은 블록인지). 새 블록의 내용은 아직 쓰레기예요.
    /// 아직 없는 블록(구멍)이고 allocate가 false면 None이에요.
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
        if index >= PTRS_PER_BLOCK {
            return Err(SysError::NoSpace); // 파일이 268 KiB를 넘어요.
        }
        if inode.indirect == 0 {
            if !allocate {
                return Ok(None);
            }
            inode.indirect = self.alloc_block(true)?;
        }
        // 간접 블록: 블록 번호 256개가 든 표
        let mut table = [0u8; BLOCK_SIZE];
        read_block(&self.disk, inode.indirect, &mut table)?;
        let block = get_u32(&table, index * 4);
        if block != 0 {
            return Ok(Some((block, false)));
        }
        if !allocate {
            return Ok(None);
        }
        let block = self.alloc_block(false)?;
        put_u32(&mut table, index * 4, block);
        write_block(&self.disk, inode.indirect, &table)?;
        Ok(Some((block, true)))
    }

    /// 아이노드가 쓰던 블록을 모두 돌려줘요(내용 비우기).
    fn free_blocks(&mut self, inode: &mut Inode) -> Result<(), SysError> {
        for i in 0..DIRECT {
            if inode.direct[i] != 0 {
                self.free_block(inode.direct[i])?;
                inode.direct[i] = 0;
            }
        }
        if inode.indirect != 0 {
            let mut table = [0u8; BLOCK_SIZE];
            read_block(&self.disk, inode.indirect, &mut table)?;
            for i in 0..PTRS_PER_BLOCK {
                let block = get_u32(&table, i * 4);
                if block != 0 {
                    self.free_block(block)?;
                }
            }
            self.free_block(inode.indirect)?;
            inode.indirect = 0;
        }
        inode.size = 0;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 내용 읽고 쓰기 (파일과 디렉터리 공통)
    // -----------------------------------------------------------------------

    fn read_data(&mut self, ino: u32, offset: usize, buf: &mut [u8]) -> Result<usize, SysError> {
        let mut inode = self.live_inode(ino)?;
        let size = inode.size as usize;
        if offset >= size {
            return Ok(0);
        }
        let total = buf.len().min(size - offset);
        let mut done = 0;
        let mut block = [0u8; BLOCK_SIZE];
        while done < total {
            let pos = offset + done;
            let within = pos % BLOCK_SIZE;
            let n = (BLOCK_SIZE - within).min(total - done);
            match self.block_of(&mut inode, pos / BLOCK_SIZE, false)? {
                Some((b, _)) => {
                    read_block(&self.disk, b, &mut block)?;
                    buf[done..done + n].copy_from_slice(&block[within..within + n]);
                }
                None => buf[done..done + n].fill(0), // 구멍은 0으로 읽혀요.
            }
            done += n;
        }
        Ok(total)
    }

    fn write_data(&mut self, ino: u32, offset: usize, bytes: &[u8]) -> Result<usize, SysError> {
        let mut inode = self.live_inode(ino)?;
        let end = offset.checked_add(bytes.len()).ok_or(SysError::NoSpace)?;
        if end > MAX_FILE_SIZE {
            return Err(SysError::NoSpace);
        }
        let mut done = 0;
        let mut result = Ok(());
        let mut block = [0u8; BLOCK_SIZE];
        while done < bytes.len() {
            let pos = offset + done;
            let within = pos % BLOCK_SIZE;
            let n = (BLOCK_SIZE - within).min(bytes.len() - done);
            let (b, fresh) = match self.block_of(&mut inode, pos / BLOCK_SIZE, true) {
                Ok(Some(found)) => found,
                Ok(None) => unreachable!(),
                Err(e) => {
                    result = Err(e); // 디스크가 꽉 찼어요. 여기까지 쓴 것은 남겨요.
                    break;
                }
            };
            if n < BLOCK_SIZE {
                if fresh {
                    // 새 블록: 디스크의 옛 내용은 쓰레기라 읽지 않고 0에서 시작해요.
                    block.fill(0);
                } else {
                    // 블록의 일부만 바꿀 때는 원래 내용을 읽고 그 부분만 고쳐 써요.
                    read_block(&self.disk, b, &mut block)?;
                }
            }
            block[within..within + n].copy_from_slice(&bytes[done..done + n]);
            write_block(&self.disk, b, &block)?;
            done += n;
        }
        if offset + done > inode.size as usize {
            inode.size = (offset + done) as u32;
        }
        // 블록 번호나 크기가 바뀌었을 수 있으니 아이노드를 저장해요.
        self.write_inode(ino, &inode)?;
        match result {
            Err(e) if done == 0 => Err(e),
            _ => Ok(done),
        }
    }

    // -----------------------------------------------------------------------
    // 디렉터리
    // -----------------------------------------------------------------------

    /// 디렉터리의 모든 칸을 읽어요: (칸 번호, 아이노드 번호, 이름). 빈칸은 빼요.
    fn dir_entries(&mut self, dir: u32) -> Result<Vec<(usize, u32, String)>, SysError> {
        let inode = self.live_inode(dir)?;
        if inode.kind != KIND_DIR {
            return Err(SysError::NotDir);
        }
        let mut raw = vec![0u8; inode.size as usize];
        self.read_data(dir, 0, &mut raw)?;
        let mut out = Vec::new();
        for (slot, e) in raw.chunks_exact(DIRENT_SIZE).enumerate() {
            let ino = get_u32(e, 0);
            let len = (e[4] as usize).min(MAX_NAME);
            if ino != 0 {
                out.push((slot, ino, String::from_utf8_lossy(&e[5..5 + len]).into_owned()));
            }
        }
        Ok(out)
    }

    fn find(&mut self, dir: u32, name: &str) -> Result<(usize, u32), SysError> {
        self.dir_entries(dir)?
            .into_iter()
            .find(|(_, _, n)| n == name)
            .map(|(slot, ino, _)| (slot, ino))
            .ok_or(SysError::NotFound)
    }

    /// 디렉터리에 (이름 -> 아이노드) 한 칸을 넣어요. 지운 자리가 있으면 거기에, 없으면 끝에.
    fn dir_add(&mut self, dir: u32, name: &str, ino: u32) -> Result<(), SysError> {
        let size = self.live_inode(dir)?.size as usize;
        let used: Vec<usize> = self.dir_entries(dir)?.iter().map(|e| e.0).collect();
        let slot = (0..size / DIRENT_SIZE).find(|s| !used.contains(s)).unwrap_or(size / DIRENT_SIZE);
        let mut entry = [0u8; DIRENT_SIZE];
        put_u32(&mut entry, 0, ino);
        entry[4] = name.len() as u8;
        entry[5..5 + name.len()].copy_from_slice(name.as_bytes());
        self.write_data(dir, slot * DIRENT_SIZE, &entry)?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 경로로 하는 일 (vfs.rs가 불러요). path는 "/disk"를 뗀 나머지예요: "/", "/notes/a.txt"
    // -----------------------------------------------------------------------

    pub fn lookup(&mut self, path: &str) -> Result<u32, SysError> {
        let mut ino = ROOT;
        for name in path.split('/').filter(|p| !p.is_empty()) {
            ino = self.find(ino, name)?.1;
        }
        Ok(ino)
    }

    /// "/a/b/c" -> (a/b의 아이노드, "c")
    fn parent_of<'p>(&mut self, path: &'p str) -> Result<(u32, &'p str), SysError> {
        let slash = path.rfind('/').ok_or(SysError::Invalid)?;
        let name = &path[slash + 1..];
        if name.is_empty() || name.len() > MAX_NAME {
            return Err(SysError::Invalid);
        }
        let parent = self.lookup(&path[..slash])?;
        if self.live_inode(parent)?.kind != KIND_DIR {
            return Err(SysError::NotDir);
        }
        Ok((parent, name))
    }

    fn make(&mut self, path: &str, kind: u16) -> Result<u32, SysError> {
        let (parent, name) = self.parent_of(path)?;
        let ino = self.alloc_inode(kind)?;
        if let Err(e) = self.dir_add(parent, name, ino) {
            // 디렉터리에 못 넣었으면 아이노드를 다시 비워요.
            let _ = self.write_inode(ino, &Inode::EMPTY);
            return Err(e);
        }
        Ok(ino)
    }

    /// 파일을 만들어요. 이미 있는 파일이면 그대로 돌려줘요.
    pub fn create(&mut self, path: &str) -> Result<u32, SysError> {
        match self.lookup(path) {
            Ok(ino) if self.is_dir(ino)? => Err(SysError::IsDir),
            Ok(ino) => Ok(ino),
            Err(SysError::NotFound) => self.make(path, KIND_FILE),
            Err(e) => Err(e),
        }
    }

    pub fn mkdir(&mut self, path: &str) -> Result<u32, SysError> {
        if self.lookup(path).is_ok() {
            return Err(SysError::Exists);
        }
        self.make(path, KIND_DIR)
    }

    /// 파일이나 빈 디렉터리를 지워요. 블록을 비트맵에 돌려주고, 아이노드를 비우고, 이름을 지워요.
    pub fn remove(&mut self, path: &str) -> Result<(), SysError> {
        let ino = self.lookup(path)?;
        if ino == ROOT {
            return Err(SysError::Invalid);
        }
        if self.is_dir(ino)? && !self.dir_entries(ino)?.is_empty() {
            return Err(SysError::NotEmpty);
        }
        let (parent, name) = self.parent_of(path)?;
        let (slot, _) = self.find(parent, name)?;
        // 순서: 먼저 이름을 지우고, 그다음 내용과 아이노드를 비워요. 도중에 꺼지면 "이름 없는
        // 아이노드"가 남을 수는 있어도(공간 낭비), 이름이 빈 아이노드를 가리키는 일은 없어요.
        self.write_data(parent, slot * DIRENT_SIZE, &[0u8; DIRENT_SIZE])?;
        let mut inode = self.read_inode(ino)?;
        self.free_blocks(&mut inode)?;
        self.write_inode(ino, &Inode::EMPTY)
    }

    pub fn is_dir(&mut self, ino: u32) -> Result<bool, SysError> {
        Ok(self.live_inode(ino)?.kind == KIND_DIR)
    }

    /// 파일이면 바이트 수, 디렉터리면 항목 수 (램디스크와 같은 약속)
    pub fn size(&mut self, ino: u32) -> Result<usize, SysError> {
        let inode = self.live_inode(ino)?;
        if inode.kind == KIND_DIR {
            Ok(self.dir_entries(ino)?.len())
        } else {
            Ok(inode.size as usize)
        }
    }

    pub fn read(&mut self, ino: u32, offset: usize, buf: &mut [u8]) -> Result<usize, SysError> {
        if self.is_dir(ino)? {
            return Err(SysError::IsDir);
        }
        self.read_data(ino, offset, buf)
    }

    pub fn write(&mut self, ino: u32, offset: usize, bytes: &[u8]) -> Result<usize, SysError> {
        if self.is_dir(ino)? {
            return Err(SysError::IsDir);
        }
        self.write_data(ino, offset, bytes)
    }

    pub fn truncate(&mut self, ino: u32) -> Result<(), SysError> {
        let mut inode = self.live_inode(ino)?;
        if inode.kind == KIND_DIR {
            return Err(SysError::IsDir);
        }
        self.free_blocks(&mut inode)?;
        self.write_inode(ino, &inode)
    }

    pub fn list(&mut self, ino: u32) -> Result<Vec<ListEntry>, SysError> {
        let mut out = Vec::new();
        for (_, child, name) in self.dir_entries(ino)? {
            let is_dir = self.is_dir(child)?;
            out.push(ListEntry { name, is_dir, size: self.size(child)? });
        }
        out.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// df용 숫자: 비트맵의 0 비트 수, 아이노드 표의 빈칸 수를 세요.
    pub fn stats(&self) -> Result<DiskStats, SysError> {
        let free_blocks = (self.sb.data_start..self.sb.total_blocks).filter(|&b| !self.bit(b)).count() as u32;
        let mut free_inodes = 0;
        let mut b = [0u8; BLOCK_SIZE];
        for blk in 0..self.sb.inode_blocks {
            read_block(&self.disk, self.sb.inode_start + blk, &mut b)?;
            for slot in 0..INODES_PER_BLOCK {
                let ino = blk * INODES_PER_BLOCK + slot;
                let at = slot as usize * INODE_SIZE;
                if ino > ROOT && u16::from_le_bytes([b[at], b[at + 1]]) == KIND_FREE {
                    free_inodes += 1;
                }
            }
        }
        Ok(DiskStats {
            total_blocks: self.sb.total_blocks,
            free_blocks,
            inode_count: self.sb.inode_count - 2, // 0번과 루트는 빼고 셌어요.
            free_inodes,
        })
    }
}

/// 빈 디스크에 MyFS를 새로 만들어요. 만든 슈퍼블록을 돌려줘요.
///
/// 크기 정하기: 블록 8개에 아이노드 하나(파일 평균 8 KiB 가정), 16의 배수로 맞춰요.
/// 순서가 중요해요: 비트맵과 아이노드 표를 다 쓴 뒤 맨 마지막에 슈퍼블록을 써요.
/// 도중에 꺼지면 슈퍼블록이 없으니 다음 부팅에 다시 포맷하게 돼요.
fn format(disk: &AtaDisk) -> Result<SuperBlock, SysError> {
    let total_blocks = disk.sectors / SECTORS_PER_BLOCK;
    if total_blocks < 64 {
        return Err(SysError::NoSpace); // 64 KiB보다 작은 디스크는 안 받아요.
    }
    let bitmap_blocks = (total_blocks as usize).div_ceil(BLOCK_SIZE * 8) as u32;
    let inode_count = ((total_blocks / 8).clamp(32, 8192) / INODES_PER_BLOCK) * INODES_PER_BLOCK;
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
    };
    // 먼저 옛 슈퍼블록을 지워요. 포맷 도중에 꺼졌을 때 옛 슈퍼블록이 새 비트맵을 가리키면 안 돼요.
    write_block(disk, 0, &[0u8; BLOCK_SIZE])?;
    // 비트맵: 메타데이터 블록(0 ~ data_start-1)만 "쓰는 중"
    for i in 0..bitmap_blocks {
        let mut b = [0u8; BLOCK_SIZE];
        for bit in 0..(BLOCK_SIZE * 8) as u32 {
            let block = i * (BLOCK_SIZE * 8) as u32 + bit;
            if block < sb.data_start {
                b[bit as usize / 8] |= 1 << (bit % 8);
            }
        }
        write_block(disk, sb.bitmap_start + i, &b)?;
    }
    // 아이노드 표: 모두 빈칸, 1번만 빈 루트 디렉터리
    for i in 0..inode_blocks {
        let mut b = [0u8; BLOCK_SIZE];
        if i == 0 {
            let root = Inode { kind: KIND_DIR, ..Inode::EMPTY };
            root.encode(&mut b[ROOT as usize * INODE_SIZE..]);
        }
        write_block(disk, sb.inode_start + i, &b)?;
    }
    write_block(disk, 0, &sb.to_block())?;
    disk.flush()?;
    crate::serial_println!("[disk] 포맷 완료: {:?}", sb);
    Ok(sb)
}

/// 블록 하나 = 섹터 2개를 명령 한 번으로 읽어요.
fn read_block(disk: &AtaDisk, block: u32, buf: &mut Block) -> Result<(), SysError> {
    Ok(disk.read_sectors(block * SECTORS_PER_BLOCK, buf)?)
}

fn write_block(disk: &AtaDisk, block: u32, buf: &Block) -> Result<(), SysError> {
    Ok(disk.write_sectors(block * SECTORS_PER_BLOCK, buf)?)
}

fn get_u32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn put_u32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
