//! (9단계) 아주 작은 HTTP/1.0 GET. 우리 OS의 TCP(6단계)로 서버에 붙어서 파일 하나를 통째로 받아 와요.
//! `http` 프로그램의 -o(파일로 저장)와 패키지 관리자 `pkg`가 같이 써요.
//!
//! HTTP/1.0 + "Connection: close"라서 서버가 다 보내면 연결을 끊어요. 그래서 끊길 때까지 읽으면 끝이에요.
//! 답은 이렇게 생겼어요:
//!   HTTP/1.0 200 OK\r\n              <- 상태 줄 (200이면 성공, 404면 없음)
//!   Content-Length: 1234\r\n          <- 머리말들
//!   \r\n                              <- 빈 줄 = 머리말 끝
//!   (몸통 1234바이트)
//! Content-Length가 있으면 받은 몸통 길이와 맞는지 확인해요. 중간에 끊긴 다운로드를 알아채려고요.

use crate::{Error, Ipv4, TcpStream};
use alloc::format;
use alloc::vec::Vec;

pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// 내려받기가 실패한 이유
#[derive(Debug)]
pub enum GetError {
    /// 연결이나 주고받기에서 난 커널 오류 (연결 거절, 시간 초과 ...)
    Net(Error),
    /// 서버의 답이 HTTP 모양이 아니에요.
    BadResponse,
    /// Content-Length보다 적게 받고 끊겼어요.
    Truncated { expected: usize, got: usize },
    /// 너무 커요 (max_size를 넘었어요).
    TooBig,
}

impl core::fmt::Display for GetError {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self {
            GetError::Net(e) => write!(f, "{}", e),
            GetError::BadResponse => write!(f, "the server's answer is not HTTP"),
            GetError::Truncated { expected, got } => write!(f, "download cut short ({} of {} bytes)", got, expected),
            GetError::TooBig => write!(f, "file too big"),
        }
    }
}

/// ip:port에서 path를 받아 와요. max_size보다 크면 TooBig.
/// progress는 몸통을 받는 동안 (지금까지 받은 바이트, 전체 바이트(모르면 0))로 가끔 불려요.
pub fn get(ip: Ipv4, port: u16, path: &str, max_size: usize, mut progress: impl FnMut(usize, usize)) -> core::result::Result<Response, GetError> {
    let stream = TcpStream::connect(ip, port, 5000).map_err(GetError::Net)?;
    let request = format!("GET {} HTTP/1.0\r\nHost: {}:{}\r\nUser-Agent: my_os-pkg/0.9\r\nConnection: close\r\n\r\n", path, ip, port);
    stream.write_all(request.as_bytes()).map_err(GetError::Net)?;

    let mut raw: Vec<u8> = Vec::new();
    let mut buf = alloc::vec![0u8; 8192];
    let mut header_end: Option<usize> = None;
    let mut length: Option<usize> = None;
    let mut last_report = 0;
    loop {
        let n = match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => return Err(GetError::Net(e)),
        };
        raw.extend_from_slice(&buf[..n]);
        if header_end.is_none() {
            if let Some(i) = find(&raw, b"\r\n\r\n") {
                header_end = Some(i + 4);
                length = content_length(&raw[..i]);
                // (39단계) 크기를 알면 한 번에 잡아 둬요. 그러지 않으면 Vec이 두 배씩 자라며 옛 칸을 복사해서
                // 23 MB짜리 패키지에 잠깐 50 MB 넘게 써요.
                if let Some(len) = length.filter(|&l| l <= max_size) {
                    raw.reserve_exact((i + 4 + len).saturating_sub(raw.len()));
                }
            }
        }
        if let Some(h) = header_end {
            let got = raw.len() - h;
            if got > max_size {
                return Err(GetError::TooBig);
            }
            if got - last_report >= 16 * 1024 {
                last_report = got;
                progress(got, length.unwrap_or(0));
            }
        } else if raw.len() > 16 * 1024 {
            return Err(GetError::BadResponse); // 머리말이 이렇게 길 리 없어요.
        }
    }
    let h = header_end.ok_or(GetError::BadResponse)?;
    let status = parse_status(&raw[..h]).ok_or(GetError::BadResponse)?;
    // 머리말만 앞에서 지워요(split_off는 몸통을 새 칸에 통째로 복사해요).
    raw.drain(..h);
    let body = raw;
    if let Some(expected) = length {
        if body.len() < expected {
            return Err(GetError::Truncated { expected, got: body.len() });
        }
    }
    progress(body.len(), length.unwrap_or(0));
    Ok(Response { status, body })
}

/// 단순한 바이트 찾기
pub fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// "HTTP/1.0 200 OK" -> 200
fn parse_status(head: &[u8]) -> Option<u16> {
    let line = core::str::from_utf8(head).ok()?.lines().next()?;
    let mut words = line.split_whitespace();
    if !words.next()?.starts_with("HTTP/") {
        return None;
    }
    words.next()?.parse().ok()
}

/// 머리말에서 Content-Length (대소문자 구분 안 해요)
fn content_length(head: &[u8]) -> Option<usize> {
    let text = core::str::from_utf8(head).ok()?;
    for line in text.lines() {
        if let Some((key, value)) = line.split_once(':') {
            if key.trim().eq_ignore_ascii_case("content-length") {
                return value.trim().parse().ok();
            }
        }
    }
    None
}


