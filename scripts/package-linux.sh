#!/usr/bin/env bash
# Packs target/release/launch (built already) into Launch-<version>-linux-<arch>.tar.gz with the
# installer, desktop entry and icons, and writes SHA256SUMS-linux.txt.
set -euo pipefail
cd "$(dirname "$0")/.."

version="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' Cargo.toml)"
[[ -n "$version" ]] || { echo "error: no version in Cargo.toml" >&2; exit 1; }
out="target/release"
[[ -x "$out/launch" ]] || { echo "error: build first: cargo build --release -p launch-app" >&2; exit 1; }

name="Launch-$version-linux-$(uname -m)"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
root="$stage/$name"

# The repo's layout, so packaging/linux/install.sh finds its files; `launch` at the top tells it
# there is nothing to build.
install -Dm755 "$out/launch" "$root/launch"
install -Dm755 packaging/linux/install.sh "$root/packaging/linux/install.sh"
for file in README.md LICENSE packaging/linux/dev.launch.app.desktop \
    packaging/linux/hyprland.example.lua packaging/linux/hyprland-binds.example.conf \
    packaging/icon/Launch-512.png packaging/icon/source/icon.svg; do
    install -Dm644 "$file" "$root/$file"
done

tar -C "$stage" --owner=0 --group=0 --numeric-owner -czf "$out/$name.tar.gz" "$name"
(cd "$out" && sha256sum "$name.tar.gz" | tee SHA256SUMS-linux.txt)
