//! view: 글 파일 보기. 줄 번호를 붙여 한 화면씩 보여 줘요. (9단계 패키지 "view")
//!
//!   view FILE           한 화면(20줄)씩. 그다음은 Enter = 다음 화면, /단어 = 그 단어가 있는 다음 줄로, q = 끝
//!   view FILE | ...     출력이 화면이 아니면 멈추지 않고 전부 내보내요
//!
//! 우리 키보드 읽기는 한 줄 단위라서(Enter를 쳐야 들어와요) 명령 뒤에 Enter를 쳐요.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use ulib::{color, print, println, LineReader};

ulib::entry!(main);

const PAGE: usize = 20;

fn main(args: &str) -> i64 {
    let path = args.trim();
    if path.is_empty() {
        println!("usage: view FILE");
        return 2;
    }
    let bytes = match ulib::files::read_file(path) {
        Ok(b) => b,
        Err(e) => {
            println!("view: {}: {}", path, e);
            return 1;
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let width = lines.len().to_string_len();
    let interactive = ulib::stdout_is_terminal();
    let mut reader = LineReader::new(0);
    let mut top = 0;
    let mut highlight: Option<String> = None;
    while top < lines.len() {
        let end = if interactive { (top + PAGE).min(lines.len()) } else { lines.len() };
        for (i, line) in lines[top..end].iter().enumerate() {
            let hit = highlight.as_deref().map(|w| line.contains(w)).unwrap_or(false);
            let (on, off) = if hit { (color::YELLOW, color::RESET) } else { ("", "") };
            println!("{}{:>w$}{} {}{}{}", color::GRAY, top + i + 1, color::RESET, on, line, off, w = width);
        }
        if end == lines.len() {
            break;
        }
        print!("{}-- {}/{} lines. Enter: next page, /word: search, q: quit --{} ", color::CYAN, end, lines.len(), color::RESET);
        ulib::flush();
        let Some(cmd) = reader.next_line() else { break };
        let cmd = cmd.trim();
        if cmd == "q" {
            break;
        }
        if let Some(word) = cmd.strip_prefix('/') {
            match lines.iter().enumerate().skip(end).find(|(_, l)| l.contains(word)) {
                Some((n, _)) => {
                    top = n;
                    highlight = Some(String::from(word));
                }
                None => println!("'{}' not found below line {}", word, end),
            }
        } else {
            top = end;
        }
    }
    0
}

/// 줄 번호를 몇 칸에 찍을지(자리 수)
trait DigitCount {
    fn to_string_len(self) -> usize;
}

impl DigitCount for usize {
    fn to_string_len(self) -> usize {
        let (mut n, mut d) = (self, 1);
        while n >= 10 {
            n /= 10;
            d += 1;
        }
        d
    }
}
