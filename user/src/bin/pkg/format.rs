//! 패키지 파일(.mpk), 매니페스트, 저장소 색인(INDEX), 버전 비교.
//! 호스트 쪽 tools/pkgtool.py가 똑같은 형식으로 만들어요. 둘 중 하나를 바꾸면 다른 쪽도 바꿔야 해요.
//!
//! 패키지 파일 모양 (숫자는 모두 리틀 엔디언)
//!
//!   0  +---------------------------+
//!      | 이름표 "MYOSPKG1" (8)      |
//!   8  | 형식 버전 u16 = 1          |
//!  10  | 항목 수 u16                |
//!  12  | 몸통 길이 u32              |
//!  16  | 몸통의 CRC-32 u32          |   <- 몸통이 한 바이트라도 바뀌면 안 맞아요
//!  20  | 예비 u32 = 0               |
//!  24  +---------------------------+
//!      | 몸통: 항목이 줄줄이        |
//!      |   경로 길이 u8 | 경로     |   예: "MANIFEST", "bin/fortune"
//!      |   내용 길이 u32 | 내용    |
//!      +---------------------------+
//!
//! 첫 항목은 언제나 "MANIFEST"(패키지 설명서, 글자)예요. 나머지는 설치할 파일이고, 경로는 /disk 기준이에요.
//! "bin/fortune"은 /disk/bin/fortune에 풀려요.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::fmt;

pub const MAGIC: &[u8; 8] = b"MYOSPKG1";
pub const HEADER_SIZE: usize = 24;
pub const MANIFEST: &str = "MANIFEST";

// ---------------------------------------------------------------------------
// CRC-32 (zlib, PNG, 이더넷과 같은 것. 파이썬의 zlib.crc32와 값이 같아요)
// ---------------------------------------------------------------------------

/// 체크섬: 우연히 생긴 망가짐(비트가 뒤집힘, 잘림)을 잡는 4바이트 값.
/// SHA-256보다 훨씬 약하지만 빠르고, 저장소 없이 파일 하나만 있어도 스스로 검사할 수 있어요.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            // 맨 아래 비트가 1이면 다항식(비트를 뒤집은 0x04C11DB7)과 XOR
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

// ---------------------------------------------------------------------------
// 버전: "1.2.10" 같은 점으로 나눈 숫자들
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq)]
pub struct Version(pub Vec<u32>);

impl Version {
    pub fn parse(s: &str) -> Option<Version> {
        let parts: Option<Vec<u32>> = s.trim().split('.').map(|p| p.parse().ok()).collect();
        parts.filter(|p| !p.is_empty() && p.len() <= 4).map(Version)
    }
}

/// 앞자리부터 숫자로 비교해요. 그래서 1.10은 1.9보다 커요(글자로 비교하면 반대가 돼요).
/// 자리 수가 다르면 없는 자리를 0으로 봐요(1.0 == 1.0.0).
impl Ord for Version {
    fn cmp(&self, other: &Version) -> Ordering {
        let n = self.0.len().max(other.0.len());
        for i in 0..n {
            let a = self.0.get(i).copied().unwrap_or(0);
            let b = other.0.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => {}
                o => return o,
            }
        }
        Ordering::Equal
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Version) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (i, p) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(".")?;
            }
            write!(f, "{}", p)?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 의존성: "sayings" 또는 "sayings>=1.1"
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct Dep {
    pub name: String,
    /// 이 버전 이상이어야 해요. None이면 아무 버전이나.
    pub min: Option<Version>,
}

impl Dep {
    pub fn parse(s: &str) -> Option<Dep> {
        let s = s.trim();
        match s.split_once(">=") {
            Some((name, ver)) => Some(Dep { name: valid_name(name.trim())?.to_string(), min: Some(Version::parse(ver)?) }),
            None => Some(Dep { name: valid_name(s)?.to_string(), min: None }),
        }
    }

    pub fn accepts(&self, v: &Version) -> bool {
        self.min.as_ref().map(|m| v >= m).unwrap_or(true)
    }
}

impl fmt::Display for Dep {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match &self.min {
            Some(m) => write!(f, "{}>={}", self.name, m),
            None => f.write_str(&self.name),
        }
    }
}

/// "a, b>=1.0" -> 의존성 목록. 하나라도 이상하면 None.
pub fn parse_deps(s: &str) -> Option<Vec<Dep>> {
    s.split(',').map(str::trim).filter(|p| !p.is_empty()).map(Dep::parse).collect()
}

pub fn deps_to_string(deps: &[Dep]) -> String {
    let mut s = String::new();
    for (i, d) in deps.iter().enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        s.push_str(&d.to_string());
    }
    s
}

/// 패키지 이름 규칙: 소문자, 숫자, '-'만, 1~20글자. 이름이 설치 기록의 파일 이름이 되니까 좁게 정했어요.
pub fn valid_name(name: &str) -> Option<&str> {
    let ok = !name.is_empty()
        && name.len() <= 20
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with('-');
    ok.then_some(name)
}

/// 패키지 안의 파일 경로 규칙. 이걸 안 보면 "../../bin/shell" 같은 경로로 아무 곳에나 쓸 수 있어요.
///   - /disk 기준 상대 경로, '/'로 시작하면 안 돼요
///   - ".", "..", 빈 칸이 끼면 안 돼요
///   - 각 이름은 디스크 이름 한계(27바이트) 이하, 글자는 영문, 숫자, '.', '-', '_'만
///   - var/로 시작하면 안 돼요(패키지 관리자 자신의 기록이 거기 있어요)
pub fn valid_path(path: &str) -> bool {
    if path.is_empty() || path.len() > 120 || path.starts_with('/') || path.starts_with("var/") || path == "var" {
        return false;
    }
    path.split('/').all(|part| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part.len() <= 27
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
    })
}

/// (51단계) 서명된 파일 목록의 자리. 커널이 켜질 때 여기의 *.signed를 읽어서, 패키지마다 자기 이름의 것 하나만 둘 수 있어요.
pub const SIGNED_DIR: &str = "share/signed/";

/// (51단계) 이 패키지의 서명된 파일 목록 경로(/disk 기준). 형식은 tools/pkgtool.py 맨 위와 커널의 signed.rs에 있어요.
pub fn signed_list(name: &str) -> String {
    alloc::format!("{}{}.signed", SIGNED_DIR, name)
}

/// (51단계) 실행될 수 있는 파일인가요? pkgtool.py의 can_run과 같은 규칙: bin/ 아래, ELF, #! 스크립트
pub fn can_run(path: &str, data: &[u8]) -> bool {
    path.starts_with("bin/") || data.starts_with(b"\x7fELF") || data.starts_with(b"#!")
}

// ---------------------------------------------------------------------------
// 매니페스트: "열쇠: 값" 줄들
// ---------------------------------------------------------------------------
//
//   name: fortune
//   version: 1.0.0
//   description: prints a random saying
//   depends: sayings>=1.0
//
// 설치 기록(/disk/var/pkg/installed/<이름>)도 같은 모양이고, 거기에 "file: bin/fortune" 줄이 더 붙어요.

#[derive(Clone)]
pub struct Manifest {
    pub name: String,
    pub version: Version,
    pub description: String,
    pub depends: Vec<Dep>,
    /// 설치 기록에서만 씀: 이 패키지가 깐 파일들
    pub files: Vec<String>,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let (mut name, mut version, mut description, mut depends, mut files) = (None, None, String::new(), Vec::new(), Vec::new());
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once(':') else {
                return Err(alloc::format!("bad line '{}'", line));
            };
            let value = value.trim();
            match key.trim() {
                "name" => name = Some(valid_name(value).ok_or("bad package name")?.to_string()),
                "version" => version = Some(Version::parse(value).ok_or("bad version")?),
                "description" => description = value.to_string(),
                "depends" => depends = parse_deps(value).ok_or("bad depends line")?,
                "file" => files.push(value.to_string()),
                _ => {} // 모르는 열쇠는 건너뛰어요(나중 버전과 어울리게).
            }
        }
        Ok(Manifest {
            name: name.ok_or("no name")?,
            version: version.ok_or("no version")?,
            description,
            depends,
            files,
        })
    }

    /// 설치 기록으로 쓸 글
    pub fn to_record(&self) -> String {
        let mut s = alloc::format!(
            "name: {}\nversion: {}\ndescription: {}\ndepends: {}\n",
            self.name,
            self.version,
            self.description,
            deps_to_string(&self.depends)
        );
        for f in &self.files {
            s.push_str("file: ");
            s.push_str(f);
            s.push('\n');
        }
        s
    }
}

// ---------------------------------------------------------------------------
// 패키지 파일 풀기
// ---------------------------------------------------------------------------

pub struct Package {
    pub manifest: Manifest,
    /// (경로, 내용). MANIFEST는 빼고 설치할 파일만.
    pub files: Vec<(String, Vec<u8>)>,
}

/// .mpk 바이트를 검사하고 풀어요. 이상한 곳이 하나라도 있으면 아무것도 풀지 않고 이유를 돌려줘요.
pub fn unpack(bytes: &[u8]) -> Result<Package, String> {
    if bytes.len() < HEADER_SIZE || &bytes[..8] != MAGIC {
        return Err("not a my_os package (no MYOSPKG1 label)".into());
    }
    let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    if u16_at(8) != 1 {
        return Err("package format version is not 1".into());
    }
    let count = u16_at(10) as usize;
    let body_len = u32_at(12) as usize;
    let body = bytes.get(HEADER_SIZE..HEADER_SIZE + body_len).ok_or("package is cut short")?;
    if bytes.len() != HEADER_SIZE + body_len {
        return Err("package has extra bytes at the end".into());
    }
    let want = u32_at(16);
    let got = crc32(body);
    if want != got {
        return Err(alloc::format!("CRC-32 mismatch: header says {:08x}, contents give {:08x}", want, got));
    }

    let mut at = 0;
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for _ in 0..count {
        let path_len = *body.get(at).ok_or("entry runs past the end")? as usize;
        let path = body.get(at + 1..at + 1 + path_len).ok_or("entry runs past the end")?;
        let path = core::str::from_utf8(path).map_err(|_| "entry path is not text")?;
        at += 1 + path_len;
        let len_bytes = body.get(at..at + 4).ok_or("entry runs past the end")?;
        let len = u32::from_le_bytes(len_bytes.try_into().unwrap()) as usize;
        let data = body.get(at + 4..at + 4 + len).ok_or("entry runs past the end")?;
        at += 4 + len;
        entries.push((path.to_string(), data.to_vec()));
    }
    if at != body.len() {
        return Err("bytes left over after the last entry".into());
    }
    if entries.first().map(|e| e.0.as_str()) != Some(MANIFEST) {
        return Err("first entry is not MANIFEST".into());
    }
    let (_, text) = entries.remove(0);
    let text = core::str::from_utf8(&text).map_err(|_| "MANIFEST is not text")?;
    let mut manifest = Manifest::parse(text).map_err(|e| alloc::format!("MANIFEST: {}", e))?;
    for (path, _) in &entries {
        if !valid_path(path) {
            return Err(alloc::format!("refusing unsafe file path '{}'", path));
        }
        // (51단계) 남의 이름으로 목록을 두면 그 패키지를 깔 때 "이미 있는 파일"이라 막혀 버려요.
        if path.starts_with(SIGNED_DIR) && *path != signed_list(&manifest.name) {
            return Err(alloc::format!("'{}' is not this package's signed file list", path));
        }
        if entries.iter().filter(|(p, _)| p == path).count() > 1 {
            return Err(alloc::format!("file '{}' appears twice", path));
        }
    }
    manifest.files = entries.iter().map(|(p, _)| p.clone()).collect();
    Ok(Package { manifest, files: entries })
}

// ---------------------------------------------------------------------------
// 저장소 색인 (INDEX)
// ---------------------------------------------------------------------------
//
//   # 주석
//   serial: 1797059950                      <- 10단계: 색인의 일련번호(새 색인일수록 커요)
//   이름|버전|파일 이름|크기|sha256|의존성|설명
//   fortune|1.0.0|fortune-1.0.0.mpk|17331|3a7f...|sayings>=1.0|prints a random saying
//
// 색인은 INDEX.sig로 서명돼요(sign.rs). 서명이 serial 줄까지 덮으니까, 누가 옛 색인을 다시 내밀면
// 번호가 작아서 알아챌 수 있어요.

#[derive(Clone)]
pub struct IndexEntry {
    pub name: String,
    pub version: Version,
    pub file: String,
    pub size: usize,
    pub sha256: String,
    pub depends: Vec<Dep>,
    pub description: String,
}

pub struct Index {
    pub serial: u64,
    pub entries: Vec<IndexEntry>,
}

pub fn parse_index(text: &str) -> Result<Index, String> {
    let mut out: Vec<IndexEntry> = Vec::new();
    let mut serial: Option<u64> = None;
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = || alloc::format!("INDEX line {} is malformed", n + 1);
        if let Some(value) = line.strip_prefix("serial:") {
            if serial.is_some() {
                return Err(alloc::format!("INDEX line {}: a second serial line", n + 1));
            }
            serial = Some(value.trim().parse().map_err(|_| bad())?);
            continue;
        }
        let f: Vec<&str> = line.splitn(7, '|').collect();
        if f.len() != 7 {
            return Err(bad());
        }
        let entry = IndexEntry {
            name: valid_name(f[0]).ok_or_else(bad)?.to_string(),
            version: Version::parse(f[1]).ok_or_else(bad)?,
            file: f[2].to_string(),
            size: f[3].parse().map_err(|_| bad())?,
            sha256: f[4].to_string(),
            depends: parse_deps(f[5]).ok_or_else(bad)?,
            description: f[6].to_string(),
        };
        // 파일 이름에 '/'나 이상한 글자가 있으면 저장소 밖 주소를 부를 수 있어서 거절해요.
        let file_ok = entry.file.ends_with(".mpk") && entry.file.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_');
        if !file_ok || entry.sha256.len() != 64 || !entry.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(bad());
        }
        // 같은 이름이 여러 줄이면 가장 높은 버전만 남겨요.
        match out.iter_mut().find(|e| e.name == entry.name) {
            Some(old) if old.version < entry.version => *old = entry,
            Some(_) => {}
            None => out.push(entry),
        }
    }
    let serial = serial.ok_or("INDEX has no serial line (made by the stage 9 pkgtool? rebuild it with tools/pkgtool.py)")?;
    Ok(Index { serial, entries: out })
}
