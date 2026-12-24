set -e
TC=$(ls -d ~/.rustup/toolchains/nightly-2026-12-11*); LL=$TC/lib/rustlib/x86_64-unknown-linux-gnu/bin
rm -rf /tmp/cov; mkdir -p /tmp/cov
RUSTFLAGS="-C instrument-coverage" cargo +nightly-2026-12-11 build --release --target-dir /tmp/cov/t 2>&1 | grep -E "^error" -A5 || true
B=/tmp/cov/t/release/fs-host-test
LLVM_PROFILE_FILE=/tmp/cov/a.profraw $B ram 1 30 4000 >/dev/null; LLVM_PROFILE_FILE=/tmp/cov/b.profraw $B disk 1 120 4000 >/dev/null
LLVM_PROFILE_FILE=/tmp/cov/c.profraw $B shm 1 10 4000 >/dev/null; LLVM_PROFILE_FILE=/tmp/cov/d.profraw $B crash 1 500 >/dev/null
$LL/llvm-profdata merge -o /tmp/cov/m.profdata /tmp/cov/*.profraw
$LL/llvm-cov show $B -instr-profile=/tmp/cov/m.profdata $PWD/src/fs/undo.rs $PWD/src/diskfs/undo.rs $PWD/src/shm.rs --show-line-counts-or-regions 2>/dev/null > /tmp/cov/show.txt || $LL/llvm-cov show $B -instr-profile=/tmp/cov/m.profdata > /tmp/cov/show.txt
