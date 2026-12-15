//! (9단계) 파일을 통째로 읽고 쓰는 도우미. 힙(Vec)이 생겨서 크기를 미리 몰라도 돼요.

use crate::{close, list, mkdir, open, read, write, DirEntry, Error, Result, O_CREATE, O_TRUNCATE, O_WRITE, O_READ};
use alloc::string::String;
use alloc::vec::Vec;

/// 커널이 한 번의 read/write로 옮겨 주는 최대 크기(커널의 MAX_IO와 같아요)
const CHUNK: usize = 32 * 1024;

/// 파일 전체를 읽어요.
pub fn read_file(path: &str) -> Result<Vec<u8>> {
    let fd = open(path, O_READ)?;
    let mut data = Vec::new();
    let mut buf = alloc::vec![0u8; CHUNK];
    let result = loop {
        match read(fd, &mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => data.extend_from_slice(&buf[..n]),
            Err(e) => break Err(e),
        }
    };
    let _ = close(fd);
    result.map(|_| data)
}

/// 파일을 (없으면 만들고) 내용 전체를 바꿔 써요. 디스크가 차서 일부만 써지면 "no space left"예요.
pub fn write_file(path: &str, data: &[u8]) -> Result<()> {
    write_file_flags(path, data, 0)
}

/// (19단계) 실행 파일로 만들어요(rwxr-xr-x).
pub fn write_exec_file(path: &str, data: &[u8]) -> Result<()> {
    write_file_flags(path, data, crate::O_EXEC)
}

fn write_file_flags(path: &str, data: &[u8], extra: u64) -> Result<()> {
    let fd = open(path, O_WRITE | O_CREATE | O_TRUNCATE | extra)?;
    let mut done = 0;
    let result = loop {
        if done == data.len() {
            break Ok(());
        }
        let end = (done + CHUNK).min(data.len());
        match write(fd, &data[done..end]) {
            Ok(0) => break Err(Error(28)),
            Ok(n) => done += n,
            Err(e) => break Err(e),
        }
    };
    let _ = close(fd);
    result
}

/// 파일이나 디렉터리가 있나요?
pub fn exists(path: &str) -> bool {
    match open(path, O_READ) {
        Ok(fd) => {
            let _ = close(fd);
            true
        }
        Err(Error(21)) => true, // 디렉터리예요(열 수는 없지만 있긴 해요).
        Err(_) => false,
    }
}

/// "a/b/c"를 앞에서부터 하나씩 만들어요(이미 있으면 그냥 지나가요). mkdir -p와 같아요.
pub fn mkdir_all(path: &str) -> Result<()> {
    let mut sofar = String::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        sofar.push('/');
        sofar.push_str(part);
        match mkdir(&sofar) {
            Ok(()) | Err(Error(17)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// 디렉터리 안의 이름들(최대 64개)
pub fn list_names(path: &str) -> Result<Vec<String>> {
    let mut entries = [DirEntry::EMPTY; 64];
    let n = list(path, &mut entries)?;
    Ok(entries[..n.min(64)].iter().map(|e| String::from(e.name())).collect())
}
