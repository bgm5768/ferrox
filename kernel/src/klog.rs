//! (19단계) 커널 기록(kernel log): dmesg가 읽는 곳.
//!
//! serial_println!으로 내보낸 커널 메시지를 64 KiB짜리 고리(ring) 버퍼에 남겨요. 꽉 차면 오래된 글자부터 밀려나요.
//! 리눅스처럼 줄마다 앞에 "[    1.234567] " 같은 부팅 뒤 시각을 붙여요.
//! syslog(2) 시스템 호출(busybox dmesg)과 /dev/kmsg가 이걸 써요.

use crate::lock::IrqLock;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

const SIZE: usize = 64 * 1024;

struct Ring {
    buf: Vec<u8>,
    /// 다음에 쓸 자리
    head: usize,
    /// 지금까지 쓴 바이트 수(SIZE보다 크면 앞부분은 밀려났어요)
    total: usize,
    /// 줄 처음인가요? (시각을 붙일 차례)
    at_line_start: bool,
}

static RING: IrqLock<Ring> = IrqLock::new(Ring { buf: Vec::new(), head: 0, total: 0, at_line_start: true });

impl Ring {
    fn put(&mut self, b: u8) {
        if self.buf.len() < SIZE {
            if self.buf.capacity() == 0 && crate::allocator::ready() {
                self.buf.reserve_exact(SIZE);
            }
            if self.buf.capacity() == 0 {
                return; // 힙이 생기기 전 메시지는 버려요.
            }
            self.buf.push(b);
            self.head = self.buf.len() % SIZE;
        } else {
            self.buf[self.head] = b;
            self.head = (self.head + 1) % SIZE;
        }
        self.total += 1;
    }

    fn put_text(&mut self, s: &str) {
        for &b in s.as_bytes() {
            if self.at_line_start {
                self.at_line_start = false;
                let ns = crate::clock::uptime_ns();
                let mut stamp = String::new();
                let _ = fmt::write(&mut stamp, format_args!("[{:5}.{:06}] ", ns / 1_000_000_000, (ns / 1000) % 1_000_000));
                for &c in stamp.as_bytes() {
                    self.put(c);
                }
            }
            self.put(b);
            if b == b'\n' {
                self.at_line_start = true;
            }
        }
    }
}

struct Sink<'a>(&'a mut Ring);

impl fmt::Write for Sink<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.put_text(s);
        Ok(())
    }
}

pub fn push_fmt(args: fmt::Arguments) {
    if !crate::allocator::ready() {
        return;
    }
    let mut r = RING.lock();
    let _ = fmt::write(&mut Sink(&mut r), args);
}

pub fn push(s: &str) {
    if !crate::allocator::ready() {
        return;
    }
    let mut r = RING.lock();
    r.put_text(s);
    if !s.ends_with('\n') {
        r.put_text("\n");
    }
}

/// 남아 있는 기록 전체(오래된 것부터)
pub fn read_all() -> Vec<u8> {
    let r = RING.lock();
    if r.buf.len() < SIZE {
        return r.buf.clone();
    }
    let mut out = Vec::with_capacity(SIZE);
    out.extend_from_slice(&r.buf[r.head..]);
    out.extend_from_slice(&r.buf[..r.head]);
    out
}

/// dmesg -c: 읽고 비우기
pub fn clear() {
    let mut r = RING.lock();
    r.buf.clear();
    r.head = 0;
}

pub fn len() -> usize {
    RING.lock().buf.len()
}
