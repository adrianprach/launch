#!/usr/bin/env bash
# Records the real Launch UI for the README demos, headless and deterministic, into
# demos/video/footage/ and media/ (the fframes project then frames them and exports the GIFs).
#
#   ./demos/record.sh            # needs: cargo build --release -p launch-app --features launch-app/tooling
#
# Each demo = a starting scene + an input script from demos/scripts/. Nothing touches your
# real Launch data: LAUNCH_DATA_DIR points at a throwaway folder.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="$ROOT/target/release/launch"
OUT="$ROOT/demos/video/footage"
MEDIA="$ROOT/demos/video/media"
SCRIPTS="$ROOT/demos/scripts"
mkdir -p "$OUT" "$MEDIA"

LAUNCH_DATA_DIR="$(mktemp -d)"
export LAUNCH_DATA_DIR
trap 'rm -rf "$LAUNCH_DATA_DIR"' EXIT

record() { # name scene
    local name="$1" scene="$2"
    echo "==> $name (scene $scene)"
    "$BIN" --window launcher --scene "$scene" --script "$SCRIPTS/$name.json" \
        --fps 30 --start 0.1 --video "$OUT/$name.mp4" >/dev/null 2>&1
}

record answers currency
record clipboard clipboard
record snippets snippets
record define define
record emoji emoji
record system system-monitor
record ports open-ports

# Still frames of the same launcher in each bundled theme, for the theme tour.
for theme in root night-city light graphite adventure; do
    echo "==> theme $theme"
    "$BIN" --window launcher --scene "$theme" --snap "$MEDIA/theme-$theme.png" >/dev/null 2>&1
done
