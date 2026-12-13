//! 램디스크 파일 시스템: 메모리(커널 힙) 안에만 있는 아주 단순한 파일 시스템.
//!
//! 5단계부터는 루트(/)만 맡아요. /disk 아래는 디스크 파일 시스템(diskfs.rs)이 맡고, 둘을 잇는 건
//! vfs.rs예요. 램디스크의 파일은 모두 메모리에 있어서 전원을 끄면 사라져요.
//! 그래도 디렉터리, 파일 만들기, 읽기, 쓰기, 덧붙이기, 지우기는 진짜처럼 동작해요.
//!
//! 구조는 유닉스 파일 시스템의 축소판이에요.
//!   - 아이노드(inode): 파일이나 디렉터리 하나. `nodes` 목록의 위치(번호)로 불러요. 0번이 루트(/).
//!   - 파일 아이노드는 내용(Vec<u8>)을, 디렉터리 아이노드는 (이름, 아이노드 번호) 목록을 가져요.
//!   - 경로("/docs/fs.txt")는 루트에서 시작해 이름을 하나씩 따라가며 찾아요.
//! 열린 파일(파일 디스크립터)은 아이노드 번호와 "다음에 읽고 쓸 위치"만 기억해요(task.rs의 Handle).
//!
//! 부팅할 때 커널 안에 들어 있는 초기 램디스크 이미지(build.rs가 만든 initrd.img)를 풀어
//! 처음 파일들(/bin의 프로그램, 안내 문서)을 채워요.

use crate::lock::IrqLock;
use crate::syscall::SysError;
use alloc::string::String;
use alloc::vec::Vec;

/// 이름 한 개의 최대 길이 (시스템 호출의 DirEntry에 들어가는 크기)
pub const MAX_NAME: usize = 30;
/// 파일 하나의 최대 크기, 파일 시스템 전체의 최대 크기. 힙(4 MiB)을 다 써 버리지 않게 막아요.
const MAX_FILE_SIZE: usize = 4 * 1024 * 1024; // (11단계) 256 KiB → 4 MiB
const MAX_TOTAL_SIZE: usize = 16 * 1024 * 1024; // (11단계) 2 MiB → 16 MiB

pub enum Node {
    File { data: Vec<u8> },
    Dir { entries: Vec<(String, usize)> },
}

pub struct FileSystem {
    /// 아이노드 목록. 지운 아이노드는 None으로 비워 두고 나중에 다시 써요.
    nodes: Vec<Option<Node>>,
    /// 파일 내용의 총 바이트 수
    total: usize,
}

pub static FS_CLASS: crate::lock::LockClass = crate::lock::LockClass::new("ramfs", crate::lock::rank::DISK);
pub static FS: IrqLock<Option<FileSystem>> = IrqLock::named(&FS_CLASS, None);

const ROOT: usize = 0;

/// 디렉터리 목록 한 줄
pub struct ListEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: usize,
}

/// 부팅 때 한 번: 빈 파일 시스템을 만들고 초기 램디스크 이미지를 풀어요.
/// (파일 수, 총 바이트 수)를 돌려줘요.
pub fn init(image: &[u8]) -> Result<(usize, usize), &'static str> {
    let mut fs = FileSystem { nodes: alloc::vec![Some(Node::Dir { entries: Vec::new() })], total: 0 };
    let mut reader = Reader { bytes: image, pos: 0 };
    if reader.take(8)? != b"MYOSINIT" {
        return Err("initrd: wrong magic");
    }
    let count = u32::from_le_bytes(reader.take(4)?.try_into().unwrap());
    for _ in 0..count {
        let path_len = u16::from_le_bytes(reader.take(2)?.try_into().unwrap()) as usize;
        let path = core::str::from_utf8(reader.take(path_len)?).map_err(|_| "initrd: bad path")?;
        let data_len = u32::from_le_bytes(reader.take(4)?.try_into().unwrap()) as usize;
        let data = reader.take(data_len)?;
        // 경로의 디렉터리들(/bin 등)을 먼저 만들고 파일을 넣어요.
        if let Some(slash) = path.rfind('/') {
            if slash > 0 {
                fs.mkdir_all(&path[..slash]).map_err(|_| "initrd: cannot make directory")?;
            }
        }
        let inode = fs.create(path).map_err(|_| "initrd: cannot create file")?;
        fs.write(inode, 0, data).map_err(|_| "initrd: file too big")?;
    }
    // 프로그램이 마음껏 써 볼 빈 디렉터리 하나
    let _ = fs.mkdir_all("/tmp");
    let total = fs.total;
    *FS.lock() = Some(fs);
    Ok((count as usize, total))
}

/// 바이트 배열을 앞에서부터 잘라 읽는 도우미
struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], &'static str> {
        let end = self.pos.checked_add(n).filter(|&e| e <= self.bytes.len()).ok_or("initrd: truncated")?;
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }
}

/// 경로를 정리해요: cwd 기준 상대 경로를 절대 경로로 바꾸고 ".", "..", 빈 칸("//")을 없애요.
/// 예: cwd "/docs", path "../bin/./ls" -> "/bin/ls"
pub fn resolve(cwd: &str, path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let start = if path.starts_with('/') { "" } else { cwd };
    for part in start.split('/').chain(path.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            name => parts.push(name),
        }
    }
    let mut out = String::new();
    for part in &parts {
        out.push('/');
        out.push_str(part);
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

impl FileSystem {
    fn node(&self, inode: usize) -> Result<&Node, SysError> {
        self.nodes.get(inode).and_then(|n| n.as_ref()).ok_or(SysError::NotFound)
    }

    fn dir_entries(&self, inode: usize) -> Result<&Vec<(String, usize)>, SysError> {
        match self.node(inode)? {
            Node::Dir { entries } => Ok(entries),
            Node::File { .. } => Err(SysError::NotDir),
        }
    }

    /// 절대 경로(resolve로 정리된)로 아이노드를 찾아요.
    pub fn lookup(&self, path: &str) -> Result<usize, SysError> {
        let mut inode = ROOT;
        for name in path.split('/').filter(|p| !p.is_empty()) {
            let entries = self.dir_entries(inode)?;
            inode = entries.iter().find(|(n, _)| n == name).map(|(_, i)| *i).ok_or(SysError::NotFound)?;
        }
        Ok(inode)
    }

    /// "/a/b/c" -> (a/b의 아이노드, "c")
    fn parent_of<'p>(&self, path: &'p str) -> Result<(usize, &'p str), SysError> {
        let slash = path.rfind('/').ok_or(SysError::Invalid)?;
        let name = &path[slash + 1..];
        if name.is_empty() || name.len() > MAX_NAME {
            return Err(SysError::Invalid);
        }
        let parent = self.lookup(&path[..slash])?;
        self.dir_entries(parent)?; // 디렉터리인지 확인
        Ok((parent, name))
    }

    fn add_node(&mut self, node: Node) -> usize {
        match self.nodes.iter().position(|n| n.is_none()) {
            Some(free) => {
                self.nodes[free] = Some(node);
                free
            }
            None => {
                self.nodes.push(Some(node));
                self.nodes.len() - 1
            }
        }
    }

    fn link(&mut self, parent: usize, name: &str, inode: usize) {
        if let Some(Some(Node::Dir { entries })) = self.nodes.get_mut(parent) {
            entries.push((String::from(name), inode));
        }
    }

    /// 파일을 만들어요. 이미 있는 파일이면 그 파일을 그대로 돌려줘요(내용은 그대로).
    pub fn create(&mut self, path: &str) -> Result<usize, SysError> {
        match self.lookup(path) {
            Ok(inode) => match self.node(inode)? {
                Node::File { .. } => Ok(inode),
                Node::Dir { .. } => Err(SysError::IsDir),
            },
            Err(SysError::NotFound) => {
                let (parent, name) = self.parent_of(path)?;
                let inode = self.add_node(Node::File { data: Vec::new() });
                self.link(parent, name, inode);
                Ok(inode)
            }
            Err(e) => Err(e),
        }
    }

    pub fn mkdir(&mut self, path: &str) -> Result<usize, SysError> {
        if self.lookup(path).is_ok() {
            return Err(SysError::Exists);
        }
        let (parent, name) = self.parent_of(path)?;
        let inode = self.add_node(Node::Dir { entries: Vec::new() });
        self.link(parent, name, inode);
        Ok(inode)
    }

    /// 경로의 디렉터리를 모두 만들어요(이미 있으면 넘어가요). 초기 이미지를 풀 때 써요.
    fn mkdir_all(&mut self, path: &str) -> Result<(), SysError> {
        let mut sofar = String::new();
        for name in path.split('/').filter(|p| !p.is_empty()) {
            sofar.push('/');
            sofar.push_str(name);
            match self.mkdir(&sofar) {
                Ok(_) | Err(SysError::Exists) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// 파일이나 빈 디렉터리를 지워요.
    pub fn remove(&mut self, path: &str) -> Result<(), SysError> {
        let inode = self.lookup(path)?;
        if inode == ROOT {
            return Err(SysError::Invalid);
        }
        if let Node::Dir { entries } = self.node(inode)? {
            if !entries.is_empty() {
                return Err(SysError::NotEmpty);
            }
        }
        let (parent, name) = self.parent_of(path)?;
        if let Some(Some(Node::Dir { entries })) = self.nodes.get_mut(parent) {
            entries.retain(|(n, _)| n != name);
        }
        if let Some(Some(Node::File { data })) = self.nodes.get(inode) {
            self.total -= data.len();
        }
        // 주의: 이 파일을 열어 둔 프로세스가 있으면, 그 디스크립터는 이제 사라진 아이노드를 가리켜요.
        // 읽고 쓰면 NotFound가 나요. (진짜 유닉스는 마지막으로 닫힐 때까지 내용을 남겨 둬요.)
        self.nodes[inode] = None;
        Ok(())
    }

    pub fn is_dir(&self, inode: usize) -> Result<bool, SysError> {
        Ok(matches!(self.node(inode)?, Node::Dir { .. }))
    }

    pub fn size(&self, inode: usize) -> Result<usize, SysError> {
        match self.node(inode)? {
            Node::File { data } => Ok(data.len()),
            Node::Dir { entries } => Ok(entries.len()),
        }
    }

    /// 파일 내용 전체(프로그램을 실행할 때 ELF를 읽으려고 써요)
    pub fn data(&self, inode: usize) -> Result<&[u8], SysError> {
        match self.node(inode)? {
            Node::File { data } => Ok(data),
            Node::Dir { .. } => Err(SysError::IsDir),
        }
    }

    /// offset부터 buf 크기만큼 읽어요. 읽은 바이트 수를 돌려줘요(파일 끝이면 0).
    pub fn read(&self, inode: usize, offset: usize, buf: &mut [u8]) -> Result<usize, SysError> {
        let data = self.data(inode)?;
        if offset >= data.len() {
            return Ok(0);
        }
        let n = buf.len().min(data.len() - offset);
        buf[..n].copy_from_slice(&data[offset..offset + n]);
        Ok(n)
    }

    /// offset 위치에 써요. 파일보다 뒤에 쓰면 그 사이는 0으로 채워 늘려요.
    pub fn write(&mut self, inode: usize, offset: usize, bytes: &[u8]) -> Result<usize, SysError> {
        let total = self.total;
        let Some(Some(Node::File { data })) = self.nodes.get_mut(inode) else {
            return Err(SysError::NotFound);
        };
        let end = offset.checked_add(bytes.len()).ok_or(SysError::NoSpace)?;
        let grow = end.saturating_sub(data.len());
        if end > MAX_FILE_SIZE || total + grow > MAX_TOTAL_SIZE {
            return Err(SysError::NoSpace);
        }
        if end > data.len() {
            data.resize(end, 0);
        }
        data[offset..end].copy_from_slice(bytes);
        self.total += grow;
        Ok(bytes.len())
    }

    /// 파일 내용을 비워요(">"로 덮어쓸 때).
    pub fn truncate(&mut self, inode: usize) -> Result<(), SysError> {
        let Some(Some(Node::File { data })) = self.nodes.get_mut(inode) else {
            return Err(SysError::IsDir);
        };
        self.total -= data.len();
        data.clear();
        Ok(())
    }

    /// df용: (파일 내용 총 바이트, 쓰는 아이노드 수, 전체 크기 제한)
    pub fn usage(&self) -> (usize, usize, usize) {
        (self.total, self.nodes.iter().filter(|n| n.is_some()).count(), MAX_TOTAL_SIZE)
    }

    /// 디렉터리 안의 항목들. 이름 순으로 정렬해요.
    pub fn list(&self, inode: usize) -> Result<Vec<ListEntry>, SysError> {
        let mut out = Vec::new();
        for (name, child) in self.dir_entries(inode)? {
            out.push(ListEntry { name: name.clone(), is_dir: self.is_dir(*child)?, size: self.size(*child)? });
        }
        out.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }
}
