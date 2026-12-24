//! (42단계) xz로 압축한 램디스크(initrd)를 풀어요.
//!
//! 배포 파일을 작게 하려고 램디스크를 `xz -9e`(LZMA2)로 압축해서 받아요. 커널은 켤 때 이것을 한 번에 풀어요.
//! 외부 크레이트 없이 xz 파일 모양(.xz 컨테이너)과 LZMA2 압축 풀기를 여기서 다 해요.
//!
//! 할 수 있는 것
//!   - 스트림 머리·꼬리, 블록 여러 개, 스트림 여러 개를 이어 붙인 것, 스트림 사이의 0 채움
//!   - 필터는 LZMA2 하나만(BCJ, delta 같은 다른 필터가 있으면 오류)
//!   - 검사값: CRC32, CRC64(맞는지 확인해요). 없거나 SHA-256이면 확인할 수 없어서 거절해요.
//!
//! 풀린 크기는 파일 끝의 목차(index)에 적혀 있어요. 그래서 먼저 크기를 읽어 버퍼를 딱 그만큼 잡고,
//! 그 버퍼에 바로 풀어요. LZMA는 "앞에서 n바이트 전의 것을 m바이트 복사"로 압축하는데, 그 앞 내용(사전, 창)이
//! 곧 출력 버퍼라서 따로 사전을 잡을 필요가 없어요.
//!
//! 망가진 파일을 받아도 패닉하거나 버퍼 밖을 읽지 않고 Err를 돌려줘요.
//! 형식 설명: https://tukaani.org/xz/xz-file-format.txt, LZMA 풀기는 xz-embedded와 LZMA SDK와 같은 방법이에요.

const HEADER_MAGIC: [u8; 6] = [0xfd, b'7', b'z', b'X', b'Z', 0];
const FOOTER_MAGIC: [u8; 2] = [b'Y', b'Z'];

/// xz 파일인가요(앞 6바이트가 xz 표시)?
pub fn is_xz(data: &[u8]) -> bool {
    data.len() >= 6 && data[..6] == HEADER_MAGIC
}

// ---------------------------------------------------------------------------
// CRC32, CRC64 (표는 컴파일할 때 만들어요)
// ---------------------------------------------------------------------------

const fn crc32_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

const fn crc64_table() -> [u64; 256] {
    let mut t = [0u64; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u64;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xc96c_5795_d787_0f42 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

/// CRC32를 8바이트씩 한꺼번에 하려는 표 8개(slicing-by-8). 바이트 하나씩보다 서너 배 빨라요.
const fn crc32_tables() -> [[u32; 256]; 8] {
    let mut t = [[0u32; 256]; 8];
    t[0] = crc32_table();
    let mut k = 1;
    while k < 8 {
        let mut i = 0;
        while i < 256 {
            let prev = t[k - 1][i];
            t[k][i] = (prev >> 8) ^ t[0][(prev & 0xff) as usize];
            i += 1;
        }
        k += 1;
    }
    t
}

static CRC32: [[u32; 256]; 8] = crc32_tables();
static CRC64: [u64; 256] = crc64_table();

pub fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    let mut chunks = data.chunks_exact(8);
    for b in &mut chunks {
        let lo = c ^ u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let hi = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
        c = CRC32[7][(lo & 0xff) as usize]
            ^ CRC32[6][((lo >> 8) & 0xff) as usize]
            ^ CRC32[5][((lo >> 16) & 0xff) as usize]
            ^ CRC32[4][(lo >> 24) as usize]
            ^ CRC32[3][(hi & 0xff) as usize]
            ^ CRC32[2][((hi >> 8) & 0xff) as usize]
            ^ CRC32[1][((hi >> 16) & 0xff) as usize]
            ^ CRC32[0][(hi >> 24) as usize];
    }
    for &b in chunks.remainder() {
        c = CRC32[0][((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

fn crc64(data: &[u8]) -> u64 {
    let mut c = !0u64;
    for &b in data {
        c = CRC64[((c ^ b as u64) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

// ---------------------------------------------------------------------------
// 작은 도우미
// ---------------------------------------------------------------------------

fn le32(d: &[u8], at: usize) -> Result<u32, &'static str> {
    let b = d.get(at..at + 4).ok_or("xz: truncated")?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// 가변 길이 정수(VLI): 7비트씩, 맨 위 비트가 1이면 다음 바이트가 이어져요. 9바이트까지.
fn vli(d: &[u8], at: &mut usize) -> Result<u64, &'static str> {
    let mut v = 0u64;
    for i in 0..9 {
        let b = *d.get(*at).ok_or("xz: truncated")?;
        *at += 1;
        v |= ((b & 0x7f) as u64) << (i * 7);
        if b & 0x80 == 0 {
            if b == 0 && i > 0 {
                return Err("xz: bad number");
            }
            return Ok(v);
        }
    }
    Err("xz: bad number")
}

fn check_size(check: u8) -> usize {
    match check {
        0 => 0,
        1..=3 => 4,
        4..=6 => 8,
        7..=9 => 16,
        10..=12 => 32,
        _ => 64,
    }
}

/// 스트림 머리(12바이트)를 읽고 검사값 종류를 돌려줘요.
fn stream_header(d: &[u8]) -> Result<u8, &'static str> {
    let h = d.get(..12).ok_or("xz: truncated header")?;
    if h[..6] != HEADER_MAGIC {
        return Err("xz: not an xz stream");
    }
    if crc32(&h[6..8]) != le32(h, 8)? {
        return Err("xz: header checksum");
    }
    if h[6] != 0 || h[7] > 0x0f {
        return Err("xz: unsupported stream flags");
    }
    Ok(h[7])
}

/// 스트림 꼬리(12바이트)를 읽어요: (목차 크기, 검사값 종류)
fn stream_footer(f: &[u8]) -> Result<(usize, u8), &'static str> {
    if f.len() != 12 || f[10..12] != FOOTER_MAGIC {
        return Err("xz: bad stream footer");
    }
    if crc32(&f[4..10]) != le32(f, 0)? {
        return Err("xz: footer checksum");
    }
    if f[8] != 0 || f[9] > 0x0f {
        return Err("xz: unsupported stream flags");
    }
    let backward = (le32(f, 4)? as usize + 1) * 4;
    Ok((backward, f[9]))
}

/// 목차를 읽어요: (블록 수, 블록마다 (압축 크기(채움 전), 풀린 크기))를 차례로 f에 넘기고,
/// 블록 부분의 바이트 수(채움 포함)와 풀린 크기 합을 돌려줘요.
fn parse_index(ix: &[u8], mut f: impl FnMut(usize, u64, u64) -> Result<(), &'static str>) -> Result<(u64, u64), &'static str> {
    if ix.len() < 8 || ix[0] != 0 {
        return Err("xz: bad index");
    }
    let body = ix.len() - 4;
    if crc32(&ix[..body]) != le32(ix, body)? {
        return Err("xz: index checksum");
    }
    let mut at = 1;
    let count = vli(&ix[..body], &mut at)?;
    let (mut blocks_bytes, mut total) = (0u64, 0u64);
    for i in 0..count {
        let unpadded = vli(&ix[..body], &mut at)?;
        let size = vli(&ix[..body], &mut at)?;
        if unpadded == 0 {
            return Err("xz: bad index");
        }
        f(i as usize, unpadded, size)?;
        blocks_bytes = blocks_bytes.checked_add((unpadded + 3) & !3).ok_or("xz: bad index")?;
        total = total.checked_add(size).ok_or("xz: too big")?;
    }
    // 목차 뒤는 4바이트 단위까지 0으로 채워요.
    if at + (4 - at % 4) % 4 != body || ix[at..body].iter().any(|&b| b != 0) {
        return Err("xz: bad index padding");
    }
    Ok((blocks_bytes, total))
}

/// 파일 끝에서부터 스트림을 거꾸로 따라가며 각 스트림의 (시작, 끝)을 f에 넘겨요(끝 쪽 스트림부터).
/// 풀린 크기의 합을 돌려줘요.
fn walk_streams(d: &[u8], mut f: impl FnMut(usize, usize) -> Result<(), &'static str>) -> Result<usize, &'static str> {
    if d.len() % 4 != 0 {
        return Err("xz: size is not a multiple of 4");
    }
    let mut end = d.len();
    let mut total = 0u64;
    let mut streams = 0;
    loop {
        // 스트림 뒤의 0 채움(4바이트 단위)
        while end >= 4 && d[end - 4..end] == [0, 0, 0, 0] {
            end -= 4;
        }
        if end == 0 {
            break;
        }
        if end < 24 {
            return Err("xz: truncated");
        }
        let (index_size, check) = stream_footer(&d[end - 12..end])?;
        let index_end = end - 12;
        let index_start = index_end.checked_sub(index_size).ok_or("xz: truncated")?;
        let (blocks, size) = parse_index(&d[index_start..index_end], |_, _, _| Ok(()))?;
        let blocks_start = (index_start as u64).checked_sub(blocks).ok_or("xz: truncated")? as usize;
        let start = blocks_start.checked_sub(12).ok_or("xz: truncated")?;
        if stream_header(&d[start..])? != check {
            return Err("xz: header and footer disagree");
        }
        f(start, end)?;
        total = total.checked_add(size).ok_or("xz: too big")?;
        end = start;
        streams += 1;
    }
    if streams == 0 {
        return Err("xz: no stream");
    }
    usize::try_from(total).map_err(|_| "xz: too big")
}

/// 다 풀면 몇 바이트인가요? (파일 끝의 목차에서 읽어요. 풀어 보지는 않아요.)
pub fn uncompressed_size(data: &[u8]) -> Result<usize, &'static str> {
    walk_streams(data, |_, _| Ok(()))
}

/// data를 out에 풀어요. out은 uncompressed_size()와 같은 크기여야 해요. 푼 바이트 수를 돌려줘요.
pub fn decompress(data: &[u8], out: &mut [u8]) -> Result<usize, &'static str> {
    // 스트림 경계를 먼저 찾아요(끝에서부터 찾으니 뒤집어서 앞에서부터 풀어요).
    let mut bounds: [(usize, usize); 16] = [(0, 0); 16];
    let mut n = 0;
    let total = walk_streams(data, |s, e| {
        if n == bounds.len() {
            return Err("xz: too many streams");
        }
        bounds[n] = (s, e);
        n += 1;
        Ok(())
    })?;
    if total != out.len() {
        return Err("xz: output buffer has the wrong size");
    }
    let mut pos = 0;
    // (44단계 점검) 확률표와 입력 칸(150 KiB)은 한 번만 잡아 모든 블록이 같이 써요. 블록마다 잡으면 아주 작은
    // 블록이 많은 파일에서 푸는 시간보다 0으로 채우는 시간이 훨씬 길었어요. 블록은 언제나 새로 시작(reset)해요.
    let mut lz = Lzma::new();
    for i in (0..n).rev() {
        let (s, e) = bounds[i];
        pos = decode_stream(&data[s..e], out, pos, &mut lz)?;
    }
    if pos != out.len() {
        return Err("xz: size differs from the index");
    }
    Ok(pos)
}

/// 스트림 하나(머리부터 꼬리까지)를 out[pos..]에 풀어요. 새 pos를 돌려줘요.
fn decode_stream(d: &[u8], out: &mut [u8], mut pos: usize, lz: &mut Lzma) -> Result<usize, &'static str> {
    let check = stream_header(d)?;
    // (42단계 점검) 검사값이 없거나 확인할 수 없는 종류(SHA-256 등)는 받지 않아요. 망가진 내용을 그대로 받게 되니까요.
    if check != 1 && check != 4 {
        return Err("xz: only CRC32 and CRC64 checks are supported");
    }
    let csize = check_size(check);
    let (index_size, _) = stream_footer(&d[d.len() - 12..])?;
    let index_start = d.len() - 12 - index_size;
    let index = &d[index_start..d.len() - 12];
    let mut at = 12;
    let mut block = 0usize;
    // 블록마다 (채움 전 크기, 풀린 크기)를 모아 두었다가 끝에 목차와 한 번에 맞춰 봐요.
    // (42단계 점검) 블록마다 목차를 처음부터 다시 읽으면 블록이 수만 개인 파일에서 부팅이 몇 분씩 멈췄어요.
    let mut blocks: alloc::vec::Vec<(u64, u64)> = alloc::vec::Vec::new();
    while at < index_start {
        let header_len = (*d.get(at).ok_or("xz: truncated")? as usize + 1) * 4;
        if d[at] == 0 {
            return Err("xz: block where the index should be");
        }
        let h = d.get(at..at + header_len).ok_or("xz: truncated block header")?;
        if crc32(&h[..header_len - 4]) != le32(h, header_len - 4)? {
            return Err("xz: block header checksum");
        }
        let flags = h[1];
        if flags & 0x3c != 0 {
            return Err("xz: unsupported block flags");
        }
        let filters = (flags & 3) as usize + 1;
        let mut p = 2;
        let hb = &h[..header_len - 4];
        let csize_hdr = if flags & 0x40 != 0 { Some(vli(hb, &mut p)?) } else { None };
        let usize_hdr = if flags & 0x80 != 0 { Some(vli(hb, &mut p)?) } else { None };
        let mut dict_byte = None;
        for _ in 0..filters {
            let id = vli(hb, &mut p)?;
            let props = vli(hb, &mut p)? as usize;
            let pr = hb.get(p..p + props).ok_or("xz: truncated block header")?;
            p += props;
            if id != 0x21 || props != 1 || filters != 1 {
                return Err("xz: only the LZMA2 filter is supported");
            }
            dict_byte = Some(pr[0]);
        }
        if hb[p..].iter().any(|&b| b != 0) {
            return Err("xz: bad block header padding");
        }
        let dict_byte = dict_byte.ok_or("xz: no filter")?;
        if dict_byte > 40 {
            return Err("xz: bad dictionary size");
        }
        let data_start = at + header_len;
        let body = d.get(data_start..index_start).ok_or("xz: truncated")?;
        let block_start = pos;
        let used = lzma2(body, out, &mut pos, lz)?;
        if let Some(c) = csize_hdr {
            if c != used as u64 {
                return Err("xz: compressed size differs from the block header");
            }
        }
        if let Some(u) = usize_hdr {
            if u != (pos - block_start) as u64 {
                return Err("xz: size differs from the block header");
            }
        }
        // 블록 채움(4바이트 단위까지 0) 다음에 검사값
        let mut q = data_start + used;
        while (q - at) % 4 != 0 {
            if *d.get(q).ok_or("xz: truncated")? != 0 {
                return Err("xz: bad block padding");
            }
            q += 1;
        }
        let ck = d.get(q..q + csize).ok_or("xz: truncated check")?;
        let produced = &out[block_start..pos];
        match check {
            1 => {
                if crc32(produced) != le32(ck, 0)? {
                    return Err("xz: CRC32 mismatch");
                }
            }
            4 => {
                let want = le32(ck, 0)? as u64 | (le32(ck, 4)? as u64) << 32;
                if crc64(produced) != want {
                    return Err("xz: CRC64 mismatch");
                }
            }
            _ => {} // 위에서 이미 거절했어요
        }
        let unpadded = (header_len + used + csize) as u64;
        let size = (pos - block_start) as u64;
        blocks.try_reserve(1).map_err(|_| "xz: out of memory")?;
        blocks.push((unpadded, size));
        block += 1;
        at = q + csize;
    }
    if at != index_start {
        return Err("xz: garbage before the index");
    }
    let mut count = 0usize;
    parse_index(index, |i, u, s| {
        if blocks.get(i) != Some(&(u, s)) {
            return Err("xz: block differs from the index");
        }
        count += 1;
        Ok(())
    })?;
    if count != block {
        return Err("xz: block count differs from the index");
    }
    Ok(pos)
}

// ---------------------------------------------------------------------------
// LZMA2: 덩어리(chunk)들의 이어짐. 덩어리마다 "그냥 바이트" 또는 "LZMA로 압축한 것"이에요.
// ---------------------------------------------------------------------------

/// LZMA2 데이터를 out[*pos..]에 풀어요. 읽은 입력 바이트 수를 돌려줘요.
fn lzma2(d: &[u8], out: &mut [u8], pos: &mut usize, lz: &mut Lzma) -> Result<usize, &'static str> {
    let mut at = 0;
    let mut dict_start = *pos;
    let mut first = true;
    let mut need_props = true;
    loop {
        let control = *d.get(at).ok_or("xz: truncated LZMA2")?;
        at += 1;
        if control == 0 {
            return Ok(at);
        }
        if first && control != 1 && control < 0xe0 {
            return Err("xz: LZMA2 must start with a dictionary reset");
        }
        first = false;
        if control < 0x80 {
            // 압축하지 않은 덩어리. 1이면 사전을 새로 시작해요.
            if control > 2 {
                return Err("xz: bad LZMA2 control byte");
            }
            let size = be16(d, at)? + 1;
            at += 2;
            if control == 1 {
                dict_start = *pos;
            }
            let src = d.get(at..at + size).ok_or("xz: truncated LZMA2")?;
            let dst = out.get_mut(*pos..*pos + size).ok_or("xz: output is longer than the index says")?;
            dst.copy_from_slice(src);
            *pos += size;
            at += size;
            lz.pending = 0;
            continue;
        }
        let unpacked = (((control & 0x1f) as usize) << 16) + be16(d, at)? + 1;
        let packed = be16(d, at + 2)? + 1;
        at += 4;
        let reset = (control >> 5) & 3;
        if reset == 3 {
            dict_start = *pos;
        }
        if reset >= 2 {
            let props = *d.get(at).ok_or("xz: truncated LZMA2")?;
            at += 1;
            lz.set_props(props)?;
            need_props = false;
        } else if need_props {
            return Err("xz: LZMA2 chunk without properties");
        }
        if reset >= 1 {
            lz.reset();
        }
        let chunk = d.get(at..at + packed).ok_or("xz: truncated LZMA2")?;
        let end = pos.checked_add(unpacked).filter(|&e| e <= out.len()).ok_or("xz: output is longer than the index says")?;
        lz.decode(chunk, out, pos, end, dict_start)?;
        at += packed;
    }
}

fn be16(d: &[u8], at: usize) -> Result<usize, &'static str> {
    let b = d.get(at..at + 2).ok_or("xz: truncated LZMA2")?;
    Ok((b[0] as usize) << 8 | b[1] as usize)
}

// ---------------------------------------------------------------------------
// LZMA: 범위 부호(range coder)와 확률표
// ---------------------------------------------------------------------------

const PROB_INIT: u16 = 1024;
const STATES: usize = 12;
const POS_STATES_MAX: usize = 16;
const LITERAL_CODER_SIZE: usize = 0x300;
const LITERAL_CODERS_MAX: usize = 16; // lc + lp <= 4
const DIST_STATES: usize = 4;
const DIST_SLOTS: usize = 64;
const END_POS_MODEL_INDEX: usize = 14;
const FULL_DISTANCES: usize = 128;
const ALIGN_BITS: u32 = 4;
const MATCH_LEN_MIN: usize = 2;
/// 글자 하나 뒤의 상태(st < 4 → 0, st < 10 → st - 3, 그 밖 → st - 6)
const STATE_AFTER_LITERAL: [usize; STATES] = [0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 4, 5];

/// (44단계) 범위 복호기가 읽는 입력 칸. LZMA2 덩어리(최대 64 KiB)를 여기에 복사해 두고 `at & (RC_BUF - 1)`로 읽어요.
/// 그러면 범위 검사 갈림이 없어지고, normalize도 갈림 없이 쓸 수 있어요(TCG에서는 갈림마다 번역 묶음이 끊겨 느려요).
/// 덩어리 끝을 넘어 읽으면(망가진 입력) at이 len보다 커지고, 덩어리 끝에서 오류로 돌려줘요.
const RC_BUF: usize = 0x20000;

struct Rc<'a> {
    data: &'a [u8; RC_BUF],
    len: usize,
    at: usize,
    range: u32,
    code: u32,
}

impl<'a> Rc<'a> {
    #[inline(always)]
    fn overrun(&self) -> bool {
        self.at > self.len
    }

    #[inline(always)]
    fn normalize(&mut self) {
        // range < 2^24이면 한 바이트를 더 읽어요. 갈림 없이: n은 0 또는 1
        let n = (self.range < (1 << 24)) as u32;
        let sh = n * 8;
        let b = self.data[self.at & (RC_BUF - 1)] as u32;
        self.range <<= sh;
        self.code = (self.code << sh) | (b & n.wrapping_neg());
        self.at += n as usize;
    }

    #[inline(always)]
    fn bit(&mut self, prob: &mut u16) -> u32 {
        self.normalize();
        let p = *prob as u32;
        let bound = (self.range >> 11) * p;
        // (44단계) 갈림 없이: bit = code >= bound. TCG에서는 갈림마다 번역 묶음이 끊겨서 느려요.
        let bit = (self.code >= bound) as u32;
        let mask = bit.wrapping_neg(); // bit이 1이면 모두 1
        self.range = (bound & !mask) | (self.range.wrapping_sub(bound) & mask);
        self.code = self.code.wrapping_sub(bound & mask);
        // 0이면 p += (2048 - p) >> 5, 1이면 p -= p >> 5
        let up = (2048 - p) >> 5;
        let down = p >> 5;
        *prob = ((p + (up & !mask)).wrapping_sub(down & mask)) as u16;
        bit
    }

    /// 확률 없이 반반으로 읽는 비트들
    #[inline(always)]
    fn direct(&mut self, count: u32) -> u32 {
        let mut r = 0u32;
        for _ in 0..count {
            self.normalize();
            self.range >>= 1;
            self.code = self.code.wrapping_sub(self.range);
            let mask = 0u32.wrapping_sub(self.code >> 31);
            self.code = self.code.wrapping_add(self.range & mask);
            r = (r << 1).wrapping_add(mask.wrapping_add(1));
        }
        r
    }

    /// 비트 나무: 위에서부터 bits개를 읽어 0..2^bits 값을 만들어요.
    #[inline(always)]
    fn tree(&mut self, probs: &mut [u16], bits: u32) -> u32 {
        let mut s = 1usize;
        for _ in 0..bits {
            s = (s << 1) | self.bit(&mut probs[s]) as usize;
        }
        (s - (1 << bits)) as u32
    }

    /// 거꾸로 된 비트 나무(아래 비트부터). probs[off + symbol - 1]을 써요(symbol은 1부터).
    #[inline(always)]
    fn tree_reverse(&mut self, probs: &mut [u16], off: usize, bits: u32) -> u32 {
        let mut s = 1usize;
        let mut r = 0u32;
        for i in 0..bits {
            let b = self.bit(&mut probs[off + s - 1]);
            s = (s << 1) | b as usize;
            r |= b << i;
        }
        r
    }
}

struct LenDec {
    choice: u16,
    choice2: u16,
    low: [[u16; 8]; POS_STATES_MAX],
    mid: [[u16; 8]; POS_STATES_MAX],
    high: [u16; 256],
}

impl LenDec {
    const fn new() -> LenDec {
        LenDec {
            choice: PROB_INIT,
            choice2: PROB_INIT,
            low: [[PROB_INIT; 8]; POS_STATES_MAX],
            mid: [[PROB_INIT; 8]; POS_STATES_MAX],
            high: [PROB_INIT; 256],
        }
    }

    #[inline(always)]
    fn decode(&mut self, rc: &mut Rc, pos_state: usize) -> usize {
        if rc.bit(&mut self.choice) == 0 {
            MATCH_LEN_MIN + rc.tree(&mut self.low[pos_state], 3) as usize
        } else if rc.bit(&mut self.choice2) == 0 {
            MATCH_LEN_MIN + 8 + rc.tree(&mut self.mid[pos_state], 3) as usize
        } else {
            MATCH_LEN_MIN + 16 + rc.tree(&mut self.high, 8) as usize
        }
    }
}

/// LZMA 풀기의 상태(글자 확률표가 24 KiB라 그것은 힙에 둬요. 커널 스택은 32 KiB예요.)
struct Lzma {
    lc: u32,
    lp_mask: usize,
    pb_mask: usize,
    state: usize,
    reps: [usize; 4],
    /// 앞 덩어리 끝에서 다 못 복사한 일치 길이
    pending: usize,
    is_match: [[u16; POS_STATES_MAX]; STATES],
    is_rep: [u16; STATES],
    is_rep0: [u16; STATES],
    is_rep1: [u16; STATES],
    is_rep2: [u16; STATES],
    is_rep0_long: [[u16; POS_STATES_MAX]; STATES],
    dist_slot: [[u16; DIST_SLOTS]; DIST_STATES],
    dist_special: [u16; FULL_DISTANCES - END_POS_MODEL_INDEX],
    dist_align: [u16; 1 << ALIGN_BITS],
    match_len: LenDec,
    rep_len: LenDec,
    literal: alloc::vec::Vec<u16>,
    /// 덩어리 입력을 복사해 두는 칸(RC_BUF, 128 KiB라 힙에)
    input: Option<alloc::boxed::Box<[u8; RC_BUF]>>,
}

impl Lzma {
    fn new() -> alloc::boxed::Box<Lzma> {
        alloc::boxed::Box::new(Lzma {
            lc: 0,
            lp_mask: 0,
            pb_mask: 0,
            state: 0,
            reps: [0; 4],
            pending: 0,
            is_match: [[PROB_INIT; POS_STATES_MAX]; STATES],
            is_rep: [PROB_INIT; STATES],
            is_rep0: [PROB_INIT; STATES],
            is_rep1: [PROB_INIT; STATES],
            is_rep2: [PROB_INIT; STATES],
            is_rep0_long: [[PROB_INIT; POS_STATES_MAX]; STATES],
            dist_slot: [[PROB_INIT; DIST_SLOTS]; DIST_STATES],
            dist_special: [PROB_INIT; FULL_DISTANCES - END_POS_MODEL_INDEX],
            dist_align: [PROB_INIT; 1 << ALIGN_BITS],
            match_len: LenDec::new(),
            rep_len: LenDec::new(),
            literal: alloc::vec![PROB_INIT; LITERAL_CODER_SIZE * LITERAL_CODERS_MAX],
            input: alloc::vec![0u8; RC_BUF].into_boxed_slice().try_into().ok(),
        })
    }

    /// lc, lp, pb를 한 바이트에서 꺼내요(= (pb * 5 + lp) * 9 + lc).
    fn set_props(&mut self, props: u8) -> Result<(), &'static str> {
        if props > (4 * 5 + 4) * 9 + 8 {
            return Err("xz: bad LZMA properties");
        }
        let mut p = props as u32;
        let lc = p % 9;
        p /= 9;
        let lp = p % 5;
        let pb = p / 5;
        if lc + lp > 4 {
            return Err("xz: bad LZMA properties (lc + lp > 4)");
        }
        self.lc = lc;
        self.lp_mask = (1 << lp) - 1;
        self.pb_mask = (1 << pb) - 1;
        Ok(())
    }

    fn reset(&mut self) {
        self.state = 0;
        self.reps = [0; 4];
        self.pending = 0;
        for row in self.is_match.iter_mut().chain(self.is_rep0_long.iter_mut()) {
            row.fill(PROB_INIT);
        }
        for a in [&mut self.is_rep, &mut self.is_rep0, &mut self.is_rep1, &mut self.is_rep2] {
            a.fill(PROB_INIT);
        }
        for row in self.dist_slot.iter_mut() {
            row.fill(PROB_INIT);
        }
        self.dist_special.fill(PROB_INIT);
        self.dist_align.fill(PROB_INIT);
        self.match_len = LenDec::new();
        self.rep_len = LenDec::new();
        self.literal.fill(PROB_INIT);
    }

    /// 덩어리 하나를 풀어 out[*pos..end]를 채워요.
    fn decode(&mut self, chunk: &[u8], out: &mut [u8], pos: &mut usize, end: usize, dict_start: usize) -> Result<(), &'static str> {
        if chunk.len() < 5 || chunk[0] != 0 {
            return Err("xz: bad LZMA chunk start");
        }
        if chunk.len() > RC_BUF / 2 {
            return Err("xz: LZMA chunk too big");
        }
        let mut input = self.input.take().ok_or("xz: internal")?;
        input[..chunk.len()].copy_from_slice(chunk);
        let r = self.decode_in(&input, chunk, out, pos, end, dict_start);
        self.input = Some(input);
        r
    }

    #[inline(always)]
    fn decode_in(&mut self, input: &[u8; RC_BUF], chunk: &[u8], out: &mut [u8], pos: &mut usize, end: usize, dict_start: usize) -> Result<(), &'static str> {
        let mut rc = Rc {
            data: input,
            len: chunk.len(),
            at: 5,
            range: u32::MAX,
            code: u32::from_be_bytes([chunk[1], chunk[2], chunk[3], chunk[4]]),
        };
        let mut p = *pos;
        // 앞 덩어리에서 이어지는 복사
        if self.pending > 0 {
            p = self.copy(out, p, end, dict_start, self.pending)?;
        }
        while p < end {
            let pos_state = (p - dict_start) & self.pb_mask;
            let st = self.state;
            if rc.bit(&mut self.is_match[st][pos_state]) == 0 {
                // 글자 하나(literal)
                let prev = if p > dict_start { out[p - 1] } else { 0 };
                let lit = (((p - dict_start) & self.lp_mask) << self.lc) + ((prev as usize) >> (8 - self.lc));
                // (44단계) 크기가 정해진 배열로 받아서 아래 인덱스의 범위 검사를 컴파일러가 없애요.
                let probs: &mut [u16; LITERAL_CODER_SIZE] = match (&mut self.literal[lit * LITERAL_CODER_SIZE..(lit + 1) * LITERAL_CODER_SIZE]).try_into() {
                    Ok(a) => a,
                    Err(_) => return Err("xz: internal"),
                };
                let mut symbol = 1usize;
                if st < 7 {
                    // 글자 8비트: 늘 8번이라 펼쳐요.
                    for _ in 0..8 {
                        symbol = (symbol << 1) | rc.bit(&mut probs[symbol & 0xff]) as usize;
                    }
                } else {
                    let back = self.reps[0] + 1;
                    if back > p - dict_start {
                        return Err("xz: corrupt data (distance)");
                    }
                    let mut match_byte = out[p - back] as usize;
                    let mut offset = 0x100usize;
                    for _ in 0..8 {
                        match_byte <<= 1;
                        let match_bit = match_byte & offset;
                        let b = rc.bit(&mut probs[offset + match_bit + symbol]) as usize;
                        symbol = (symbol << 1) | b;
                        // b가 1이면 offset = match_bit(= offset & match_bit), 0이면 offset & !match_bit. 갈림 없이 써요.
                        offset &= match_bit ^ b.wrapping_sub(1);
                    }
                }
                out[p] = symbol as u8;
                p += 1;
                self.state = STATE_AFTER_LITERAL[st];
                continue;
            }
            let len;
            if rc.bit(&mut self.is_rep[st]) == 0 {
                // 새 거리의 일치
                self.reps[3] = self.reps[2];
                self.reps[2] = self.reps[1];
                self.reps[1] = self.reps[0];
                len = self.match_len.decode(&mut rc, pos_state);
                self.state = if st < 7 { 7 } else { 10 };
                let dist_state = core::cmp::min(len - MATCH_LEN_MIN, DIST_STATES - 1);
                let slot = rc.tree(&mut self.dist_slot[dist_state], 6) as usize;
                let dist = if slot < 4 {
                    slot as u32
                } else {
                    let bits = (slot as u32 >> 1) - 1;
                    let base = (2 | (slot as u32 & 1)) << bits;
                    if slot < END_POS_MODEL_INDEX {
                        base + rc.tree_reverse(&mut self.dist_special, base as usize - slot, bits)
                    } else {
                        let d = base.wrapping_add(rc.direct(bits - ALIGN_BITS) << ALIGN_BITS);
                        d.wrapping_add(rc.tree_reverse(&mut self.dist_align, 1, ALIGN_BITS))
                    }
                };
                if dist == u32::MAX {
                    return Err("xz: end marker inside LZMA2");
                }
                self.reps[0] = dist as usize;
            } else {
                if rc.bit(&mut self.is_rep0[st]) == 0 {
                    if rc.bit(&mut self.is_rep0_long[st][pos_state]) == 0 {
                        // 바로 앞 거리의 한 바이트(short rep)
                        self.state = if st < 7 { 9 } else { 11 };
                        p = self.copy(out, p, end, dict_start, 1)?;
                        continue;
                    }
                } else {
                    let dist;
                    if rc.bit(&mut self.is_rep1[st]) == 0 {
                        dist = self.reps[1];
                    } else {
                        if rc.bit(&mut self.is_rep2[st]) == 0 {
                            dist = self.reps[2];
                        } else {
                            dist = self.reps[3];
                            self.reps[3] = self.reps[2];
                        }
                        self.reps[2] = self.reps[1];
                    }
                    self.reps[1] = self.reps[0];
                    self.reps[0] = dist;
                }
                len = self.rep_len.decode(&mut rc, pos_state);
                self.state = if st < 7 { 8 } else { 11 };
            }
            p = self.copy(out, p, end, dict_start, len)?;
            if rc.overrun() {
                return Err("xz: truncated LZMA chunk");
            }
        }
        rc.normalize();
        if rc.overrun() || rc.at != chunk.len() || rc.code != 0 {
            return Err("xz: corrupt LZMA chunk");
        }
        *pos = p;
        Ok(())
    }

    /// reps[0] + 1바이트 앞에서 len바이트를 복사해요. 덩어리 끝(end)을 넘는 만큼은 pending으로 남겨요.
    #[inline(always)]
    fn copy(&mut self, out: &mut [u8], mut p: usize, end: usize, dict_start: usize, len: usize) -> Result<usize, &'static str> {
        let back = self.reps[0] + 1;
        if back > p - dict_start {
            return Err("xz: corrupt data (distance)");
        }
        let n = core::cmp::min(len, end - p);
        self.pending = len - n;
        if back >= n {
            out.copy_within(p - back..p - back + n, p);
            p += n;
        } else {
            for _ in 0..n {
                out[p] = out[p - back];
                p += 1;
            }
        }
        Ok(p)
    }
}
