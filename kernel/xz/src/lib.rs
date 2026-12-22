//! (44단계) xz 풀기(xz.rs)를 커널에서 쓰는 작은 크레이트. 코드는 xz.rs 한 파일이에요.
//! tools/xztest/main.rs가 호스트에서 시험할 때도 xz.rs를 그대로 가져가요.
#![no_std]
extern crate alloc;

mod xz;
pub use crate::xz::*;
