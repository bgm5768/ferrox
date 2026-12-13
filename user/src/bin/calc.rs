//! calc: 계산기. (9단계 패키지 "calc")
//!
//!   calc 2+3*4          -> 14
//!   calc (1+2)^10 % 7   -> 4
//!   calc 7/2            -> 3.5
//!   calc                -> 한 줄씩 묻는 모드(빈 줄이나 q로 끝). 바로 앞 답은 'ans'로 써요.
//!
//! 수는 고정 소수점이에요: i64 안에 "진짜 값 x 10000"을 넣어요. 그래서 소수점 아래 4자리까지 정확하고,
//! 부동 소수점(f64)의 0.1+0.2 = 0.30000000000000004 같은 일이 없어요. 대신 아주 큰 수는 넘칠 수 있어요(넘치면 알려 줘요).
//!
//! 식 읽기는 "재귀 하강" 방식이에요. 문법(위가 우선순위 낮음):
//!   expr   = term   { ("+" | "-") term }
//!   term   = power  { ("*" | "/" | "%") power }
//!   power  = unary  [ "^" power ]            <- 오른쪽부터: 2^3^2 = 2^9
//!   unary  = "-" unary | atom
//!   atom   = 수 | "ans" | "(" expr ")"
//! 규칙 하나가 함수 하나예요. expr이 term을 부르고 term이 power를 부르는 식으로 내려가요.

#![no_std]
#![no_main]

use ulib::{color, print, println, LineReader};

ulib::entry!(main);

const SCALE: i64 = 10_000;

struct Parser<'a> {
    s: &'a [u8],
    at: usize,
    ans: i64,
}

type R = Result<i64, &'static str>;

impl<'a> Parser<'a> {
    fn peek(&mut self) -> Option<u8> {
        while self.at < self.s.len() && self.s[self.at] == b' ' {
            self.at += 1;
        }
        self.s.get(self.at).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn expr(&mut self) -> R {
        let mut v = self.term()?;
        loop {
            if self.eat(b'+') {
                v = v.checked_add(self.term()?).ok_or("number too big")?;
            } else if self.eat(b'-') {
                v = v.checked_sub(self.term()?).ok_or("number too big")?;
            } else {
                return Ok(v);
            }
        }
    }

    fn term(&mut self) -> R {
        let mut v = self.power()?;
        loop {
            if self.eat(b'*') {
                v = mul(v, self.power()?)?;
            } else if self.eat(b'/') {
                v = div(v, self.power()?)?;
            } else if self.eat(b'%') {
                let r = self.power()?;
                if r == 0 {
                    return Err("division by zero");
                }
                v %= r;
            } else {
                return Ok(v);
            }
        }
    }

    fn power(&mut self) -> R {
        let base = self.unary()?;
        if !self.eat(b'^') {
            return Ok(base);
        }
        let exp = self.power()?;
        if exp % SCALE != 0 || exp < 0 {
            return Err("powers must be whole numbers >= 0");
        }
        let mut v = SCALE;
        for _ in 0..exp / SCALE {
            v = mul(v, base)?;
        }
        Ok(v)
    }

    fn unary(&mut self) -> R {
        if self.eat(b'-') {
            return self.unary().map(|v| -v);
        }
        self.atom()
    }

    fn atom(&mut self) -> R {
        if self.eat(b'(') {
            let v = self.expr()?;
            return if self.eat(b')') { Ok(v) } else { Err("missing )") };
        }
        if self.s[self.at..].starts_with(b"ans") {
            self.at += 3;
            return Ok(self.ans);
        }
        // 수: 정수 부분과 소수 부분(최대 4자리)
        let mut whole: i64 = 0;
        let mut digits = 0;
        while let Some(c @ b'0'..=b'9') = self.s.get(self.at).copied() {
            whole = whole.checked_mul(10).and_then(|w| w.checked_add((c - b'0') as i64)).ok_or("number too big")?;
            self.at += 1;
            digits += 1;
        }
        let mut frac = 0;
        if self.s.get(self.at) == Some(&b'.') {
            self.at += 1;
            let mut place = SCALE / 10;
            while let Some(c @ b'0'..=b'9') = self.s.get(self.at).copied() {
                frac += (c - b'0') as i64 * place;
                place /= 10;
                self.at += 1;
                digits += 1;
            }
        }
        if digits == 0 {
            return Err("expected a number");
        }
        whole.checked_mul(SCALE).map(|w| w + frac).ok_or("number too big")
    }
}

fn mul(a: i64, b: i64) -> R {
    let v = (a as i128) * (b as i128) / SCALE as i128;
    i64::try_from(v).map_err(|_| "number too big")
}

fn div(a: i64, b: i64) -> R {
    if b == 0 {
        return Err("division by zero");
    }
    let v = (a as i128) * SCALE as i128 / b as i128;
    i64::try_from(v).map_err(|_| "number too big")
}

fn eval(line: &str, ans: i64) -> R {
    let mut p = Parser { s: line.as_bytes(), at: 0, ans };
    let v = p.expr()?;
    if p.peek().is_some() {
        return Err("unexpected character");
    }
    Ok(v)
}

fn show(v: i64) {
    let sign = if v < 0 { "-" } else { "" };
    let a = v.unsigned_abs();
    let (whole, frac) = (a / SCALE as u64, a % SCALE as u64);
    if frac == 0 {
        println!("{}{}", sign, whole);
    } else {
        let mut f = frac;
        let mut width = 4;
        while f % 10 == 0 {
            f /= 10;
            width -= 1;
        }
        println!("{}{}.{:0w$}", sign, whole, f, w = width);
    }
}

fn main(args: &str) -> i64 {
    if !args.trim().is_empty() {
        return match eval(args, 0) {
            Ok(v) => {
                show(v);
                0
            }
            Err(e) => {
                println!("{}calc: {}{}", color::RED, e, color::RESET);
                1
            }
        };
    }
    println!("calc: type an expression, empty line or q to quit. 'ans' is the last answer.");
    let mut reader = LineReader::new(0);
    let mut ans = 0;
    loop {
        print!("> ");
        ulib::flush();
        let Some(line) = reader.next_line() else { break };
        let line = line.trim();
        if line.is_empty() || line == "q" {
            break;
        }
        match eval(line, ans) {
            Ok(v) => {
                ans = v;
                show(v);
            }
            Err(e) => println!("{}{}{}", color::RED, e, color::RESET),
        }
    }
    0
}
