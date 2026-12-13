//! 전자 서명 확인 (10단계).
//!
//! 9단계까지 pkg는 "받은 파일이 색인(INDEX)에 적힌 SHA-256 지문과 같은가"만 봤어요. 그런데 색인도
//! 같은 서버에서 오니까, 서버(또는 중간에서 통신을 가로챈 누군가)가 가짜 패키지와 그 지문을 적은 가짜
//! 색인을 함께 주면 막을 수 없었어요.
//!
//! 이제 내 컴퓨터의 pkgtool.py가 비밀 키로 색인과 패키지에 Ed25519 서명을 하고, OS는 공개 키로 확인해요.
//!   - 서명은 비밀 키가 있어야만 만들 수 있어요. 비밀 키는 내 컴퓨터에만 있어요.
//!   - 확인은 공개 키로 해요. 공개 키는 OS 이미지(/etc/pkg/keys)에 구워져 있거나,
//!     내가 `pkg key add`로 직접 믿겠다고 한 것(/disk/var/pkg/keys)이에요.
//!   - 내용이 한 바이트라도 바뀌면 서명이 맞지 않아요. 그래서 서버를 믿지 않아도 돼요.
//!
//! 저장소에서 설치할 때: INDEX.sig로 색인을 확인 -> 색인의 SHA-256으로 패키지를 확인 (서명 -> 지문 -> 파일)
//! 파일에서 설치할 때(pkg install FILE.mpk): 옆의 FILE.mpk.sig로 패키지를 직접 확인
//!
//! 계산 자체(타원 곡선 Ed25519)는 ed25519-compact 크레이트가 해요. 암호는 직접 짜면 틀리기 쉬워서,
//! 많이 쓰이고 검토된 구현을 빌려 왔어요. 이 파일은 키와 서명 파일을 읽고 "누가 서명했나"를 정하는 일을 해요.
//!
//! 공개 키 파일 (pkgtool.py keygen이 만들어요)
//!   my_os public key 1
//!   name: mykey
//!   id: 687b08e1b97c71e4          <- 공개 키의 SHA-256 앞 8바이트. 사람이 키를 알아보는 이름표
//!   key: 14c729da...(64글자)       <- 공개 키 32바이트
//!
//! 서명 파일 (FILE.sig). key/sig 쌍이 여러 개일 수 있어요(키를 바꾸는 동안 옛 키, 새 키로 함께 서명)
//!   my_os signature 1
//!   file: INDEX
//!   key: 687b08e1b97c71e4
//!   sig: 9a867747...(128글자)      <- 서명 64바이트

use crate::sha256;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use ed25519_compact::{PublicKey, Signature};

/// 서명하는 메시지 = 문맥 + 내용. pkgtool.py의 CONTEXT_*와 한 글자도 다르면 안 돼요.
/// 문맥이 달라서, 패키지에 한 서명을 색인의 서명인 척 쓸 수 없어요.
pub const CONTEXT_INDEX: &[u8] = b"my_os signed INDEX v1\0";
pub const CONTEXT_PACKAGE: &[u8] = b"my_os signed package v1\0";

/// OS 이미지에 구워진 공개 키 (build.rs가 프로젝트의 keys/*.pub를 넣어요). 바꾸려면 다시 빌드.
pub const BUILTIN_DIR: &str = "/etc/pkg/keys";
/// `pkg key add`로 더한 공개 키 (데이터 디스크라 재부팅해도 남아요)
pub const DISK_DIR: &str = "/disk/var/pkg/keys";

#[derive(Clone)]
pub struct Key {
    pub name: String,
    pub id: String,
    pub key: [u8; 32],
    /// 이미지에 구운 키면 true (pkg key remove로 못 지워요)
    pub builtin: bool,
    /// 키 파일이 있는 곳
    pub path: String,
}

/// 공개 키의 이름표: SHA-256 지문의 앞 8바이트를 16진수로.
pub fn key_id(key: &[u8; 32]) -> String {
    let mut s = sha256::to_hex(&sha256::sha256(key));
    s.truncate(16);
    s
}

fn hex_decode<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.trim().as_bytes();
    if text.len() != N * 2 {
        return None;
    }
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = [0u8; N];
    for (i, pair) in text.chunks(2).enumerate() {
        out[i] = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(out)
}

/// "열쇠: 값" 줄들에서 열쇠 하나의 값
fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.trim() == key).map(|(_, v)| v.trim())
}

/// 공개 키 파일을 읽어요. 이름표(id)가 키와 맞는지, 키가 쓸 수 있는 점인지까지 봐요.
pub fn parse_public_key(text: &str, builtin: bool, path: &str) -> Result<Key, String> {
    if !text.starts_with("my_os public key 1") {
        return Err("not a my_os public key file (first line should be 'my_os public key 1')".into());
    }
    let key: [u8; 32] = field(text, "key").and_then(hex_decode).ok_or("no valid 'key:' line (64 hex digits)")?;
    let id = key_id(&key);
    if field(text, "id") != Some(id.as_str()) {
        return Err(format!("the 'id:' line does not match the key (the key's id is {})", id));
    }
    // 약한 키(작은 차수의 점)나 곡선 위에 없는 값은 받지 않아요.
    PublicKey::new(key).validate().map_err(|_| "this is not a usable Ed25519 public key")?;
    let name = field(text, "name").unwrap_or("?");
    let name: String = name.chars().filter(|c| c.is_ascii_graphic()).take(20).collect();
    Ok(Key { name, id, key, builtin, path: path.to_string() })
}

fn load_dir(dir: &str, builtin: bool, out: &mut Vec<Key>) {
    let Ok(names) = ulib::files::list_names(dir) else { return };
    for n in names.iter().filter(|n| n.ends_with(".pub")) {
        let path = format!("{}/{}", dir, n);
        let parsed = ulib::files::read_file(&path)
            .map_err(|e| e.message().to_string())
            .and_then(|b| String::from_utf8(b).map_err(|_| "not text".to_string()))
            .and_then(|t| parse_public_key(&t, builtin, &path));
        match parsed {
            Ok(k) if out.iter().any(|o| o.id == k.id) => {} // 같은 키가 두 곳에 있으면 한 번만
            Ok(k) => out.push(k),
            // 망가진 키 파일 하나 때문에 다른 키까지 못 쓰면 안 되니, 알리고 건너뛰어요.
            Err(e) => ulib::println!("pkg: warning: ignoring {}: {}", path, e),
        }
    }
}

/// 믿는 공개 키 전부: 이미지에 구운 것 먼저, 그다음 디스크에 더한 것.
pub fn trusted_keys() -> Vec<Key> {
    let mut keys = Vec::new();
    load_dir(BUILTIN_DIR, true, &mut keys);
    load_dir(DISK_DIR, false, &mut keys);
    keys
}

/// 서명 파일 -> [(key id, 서명)]
fn parse_sig_file(text: &str) -> Result<Vec<(String, [u8; 64])>, String> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("my_os signature 1") {
        return Err("not a my_os signature file".into());
    }
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    for line in lines {
        let Some((k, v)) = line.split_once(':') else { continue };
        match k.trim() {
            "key" => current = Some(v.trim().to_ascii_lowercase()),
            "sig" => {
                let id = current.take().ok_or("a 'sig:' line without a 'key:' line before it")?;
                let sig = hex_decode::<64>(v).ok_or("a 'sig:' line that is not 128 hex digits")?;
                out.push((id, sig));
            }
            _ => {}
        }
    }
    if out.is_empty() {
        return Err("the signature file has no signatures".into());
    }
    Ok(out)
}

/// 내용(data)이 믿는 키 하나로 바르게 서명됐는지 확인하고, 그 키를 돌려줘요.
///   what: 오류 메시지에 쓸 이름 ("INDEX", "calc-1.0.0.mpk")
/// 서명이 여러 개면 믿는 키의 것 중 하나만 맞아도 돼요. 믿는 키의 서명이 틀렸으면 그건 알려 줘요.
pub fn check<'k>(what: &str, data: &[u8], context: &[u8], sig_text: &[u8], trusted: &'k [Key]) -> Result<&'k Key, String> {
    if trusted.is_empty() {
        return Err(format!(
            "no trusted signing keys, so {} cannot be checked. refused\n  on your computer: python3 tools/pkgtool.py keygen NAME, then cargo build\n  (the public key goes into the OS image), or: pkg key add FILE.pub",
            what
        ));
    }
    let text = core::str::from_utf8(sig_text).map_err(|_| format!("{}.sig is not text. refused", what))?;
    let entries = parse_sig_file(text).map_err(|e| format!("{}.sig: {}. refused", what, e))?;
    let mut broken: Option<&Key> = None;
    for (id, sig) in &entries {
        let Some(key) = trusted.iter().find(|k| &k.id == id) else { continue };
        let ok = PublicKey::new(key.key).verify_incremental(&Signature::new(*sig)).map(|mut state| {
            // 메시지를 한 덩어리로 붙이지 않고 차례로 넣어요(1 MiB 패키지를 한 번 더 복사하지 않게).
            state.absorb(context);
            state.absorb(data);
            state.verify().is_ok()
        });
        if ok == Ok(true) {
            return Ok(key);
        }
        broken = Some(key);
    }
    if let Some(key) = broken {
        return Err(format!(
            "{}: the signature by key {} ({}) does NOT match. the file was changed after it was signed. refused",
            what, key.name, key.id
        ));
    }
    let ids: Vec<&str> = entries.iter().map(|(id, _)| id.as_str()).collect();
    Err(format!(
        "{} is signed only by key(s) this OS does not trust: {}. refused\n  (see pkg key list. if you really trust that key: pkg key add FILE.pub)",
        what,
        ids.join(", ")
    ))
}
