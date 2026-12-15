#!/usr/bin/env bash
# Type-checks the workspace for Windows (x86_64-pc-windows-msvc by default) from macOS.
#
#   scripts/check-windows.sh                 # cargo check
#   scripts/check-windows.sh clippy          # cargo clippy ... -- -D warnings
#   TARGET=aarch64-pc-windows-msvc scripts/check-windows.sh
#
# Check only (nothing is linked). Two stand-ins that a real Windows build does not need:
# - blake3's SIMD build script wants the MSVC assembler, so blake3 uses its `pure` feature for
#   this run only (Cargo.toml and Cargo.lock are put back afterwards);
# - psm/stacker (via Rune's layout) compile C/asm, so Homebrew LLVM's clang-cl, llvm-ml64 and
#   llvm-lib plus a stub windows.h stand in for MSVC.
# Needs: `rustup target add x86_64-pc-windows-msvc`, `brew install llvm`.
set -euo pipefail
cd "$(dirname "$0")/.."

mode="${1:-check}"
target="${TARGET:-x86_64-pc-windows-msvc}"
llvm="${LLVM_BIN:-/opt/homebrew/opt/llvm/bin}"
cc_target="$(echo "$target" | tr '-' '_')"

tools="$(mktemp -d)"
cp Cargo.toml "$tools/Cargo.toml.bak"
cp Cargo.lock "$tools/Cargo.lock.bak"
restore() {
    cp "$tools/Cargo.toml.bak" Cargo.toml
    cp "$tools/Cargo.lock.bak" Cargo.lock
    rm -rf "$tools"
}
trap restore EXIT

sed -i '' 's/^blake3 = "1.8"/blake3 = { version = "1.8", features = ["pure"] }/' Cargo.toml
ln -s "$llvm/llvm-ml64" "$tools/ml64.exe"
ln -s "$llvm/llvm-ml" "$tools/armasm64.exe"
ln -s "$llvm/llvm-lib" "$tools/lib.exe"
mkdir -p "$tools/include"
printf 'typedef void *PVOID;\nstatic inline PVOID GetCurrentFiber(void) { return 0; }\n' \
    > "$tools/include/windows.h"

export PATH="$tools:$llvm:$PATH"
export "CC_${cc_target}=clang-cl"
export "AR_${cc_target}=llvm-lib"
export "CFLAGS_${cc_target}=/I$tools/include"
export LAUNCH_DATA_DIR="${LAUNCH_DATA_DIR:-$(mktemp -d)}"

args=(--workspace --all-targets --target "$target" --target-dir target/windows-check)
case "$mode" in
    check) cargo check "${args[@]}" ;;
    clippy)
        cargo clippy "${args[@]}" -- -D warnings
        cargo clippy "${args[@]}" --features launch-app/tooling -- -D warnings
        ;;
    *) echo "usage: $0 [check|clippy]" >&2; exit 2 ;;
esac
