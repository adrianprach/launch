#!/usr/bin/env bash
# Type-checks the workspace for Linux (x86_64-unknown-linux-gnu by default) from macOS.
#
#   scripts/check-linux.sh                 # cargo check
#   scripts/check-linux.sh clippy          # cargo clippy ... -- -D warnings
#   TARGET=aarch64-unknown-linux-gnu scripts/check-linux.sh
#
# Check only (nothing is linked), so Homebrew LLVM's clang stands in for a Linux C compiler
# (psm/stacker, blake3) and Homebrew OpenSSL's headers satisfy openssl-sys.
# Needs: `rustup target add x86_64-unknown-linux-gnu`, `brew install llvm openssl`.
set -euo pipefail
cd "$(dirname "$0")/.."

mode="${1:-check}"
target="${TARGET:-x86_64-unknown-linux-gnu}"
llvm="${LLVM_BIN:-/opt/homebrew/opt/llvm/bin}"
openssl="${OPENSSL_PREFIX:-$(brew --prefix openssl 2>/dev/null || echo /opt/homebrew/opt/openssl)}"
env_target="$(echo "$target" | tr 'a-z-' 'A-Z_')"
cc_target="$(echo "$target" | tr '-' '_')"

export PATH="$llvm:$PATH"
export "CC_${cc_target}=clang --target=${target}"
export "AR_${cc_target}=llvm-ar"
export "${env_target}_OPENSSL_DIR=${openssl}"
export LAUNCH_DATA_DIR="${LAUNCH_DATA_DIR:-$(mktemp -d)}"

args=(--workspace --all-targets --target "$target" --target-dir target/linux-check)
case "$mode" in
    check) cargo check "${args[@]}" ;;
    clippy)
        cargo clippy "${args[@]}" -- -D warnings
        cargo clippy "${args[@]}" --features launch-app/tooling -- -D warnings
        ;;
    *) echo "usage: $0 [check|clippy]" >&2; exit 2 ;;
esac
