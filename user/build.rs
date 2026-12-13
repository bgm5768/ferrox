//! 사용자 프로그램을 링크할 때 link.ld를 쓰라고 링커에게 알려요.
fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rustc-link-arg-bins=-T{}/link.ld", dir);
    println!("cargo:rerun-if-changed=link.ld");
}
