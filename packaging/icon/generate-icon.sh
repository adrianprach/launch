#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEFAULT_SOURCE_DIR="$SCRIPT_DIR/source"

SOURCE_PATH=""
MENUBAR_SOURCE=""
OUTPUT_ICNS="$SCRIPT_DIR/Launch.icns"
OUTPUT_ICO="$SCRIPT_DIR/Launch.ico"
MENUBAR_DIR="$SCRIPT_DIR"
KEEP_ICONSET_DIR=""

usage() {
    cat <<EOF
Usage: $(basename "$0") [OPTIONS]

Generates Launch.icns, Launch.ico (Windows exe/MSI icon; needs python3 with Pillow) and
menu-bar template PNGs from source SVG or PNG assets.

Options:
  --source <path>          App icon source (.svg or .png). Defaults to
                           packaging/icon/source/icon.svg (or .png).
  --menubar-source <path>  Menu-bar template source (.svg or .png). Defaults to
                           packaging/icon/source/menubar-template.svg (or .png).
  --output <path>          Output .icns path (default: packaging/icon/Launch.icns).
  --menubar-dir <dir>      Output directory for menubar-template PNGs
                           (default: packaging/icon).
  --keep-iconset <dir>     Preserve generated Launch.iconset in <dir>.
  -h, --help               Show this help message.
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --source)
            SOURCE_PATH="${2:-}"
            shift 2
            ;;
        --menubar-source)
            MENUBAR_SOURCE="${2:-}"
            shift 2
            ;;
        --output)
            OUTPUT_ICNS="${2:-}"
            shift 2
            ;;
        --menubar-dir)
            MENUBAR_DIR="${2:-}"
            shift 2
            ;;
        --keep-iconset)
            KEEP_ICONSET_DIR="${2:-}"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "Unknown option: $1" >&2
            usage >&2
            exit 1
            ;;
    esac
done

if [[ -z "$SOURCE_PATH" ]]; then
    if [[ -f "$DEFAULT_SOURCE_DIR/icon.svg" ]]; then
        SOURCE_PATH="$DEFAULT_SOURCE_DIR/icon.svg"
    elif [[ -f "$DEFAULT_SOURCE_DIR/icon.png" ]]; then
        SOURCE_PATH="$DEFAULT_SOURCE_DIR/icon.png"
    else
        echo "Error: No icon source found in $DEFAULT_SOURCE_DIR (expected icon.svg or icon.png)" >&2
        exit 1
    fi
fi

if [[ ! -f "$SOURCE_PATH" ]]; then
    echo "Error: Icon source file not found: $SOURCE_PATH" >&2
    exit 1
fi

if [[ -z "$MENUBAR_SOURCE" ]]; then
    if [[ -f "$DEFAULT_SOURCE_DIR/menubar-template.svg" ]]; then
        MENUBAR_SOURCE="$DEFAULT_SOURCE_DIR/menubar-template.svg"
    elif [[ -f "$DEFAULT_SOURCE_DIR/menubar-template.png" ]]; then
        MENUBAR_SOURCE="$DEFAULT_SOURCE_DIR/menubar-template.png"
    fi
elif [[ ! -f "$MENUBAR_SOURCE" ]]; then
    echo "Error: Menu-bar source file not found: $MENUBAR_SOURCE" >&2
    exit 1
fi

TMP_DIR="$(mktemp -d)"
cleanup() {
    rm -rf "$TMP_DIR"
}
trap cleanup EXIT

render_svg() {
    local svg="$1"
    local size="$2"
    local out_png="$3"

    if command -v rsvg-convert >/dev/null 2>&1; then
        rsvg-convert -w "$size" -h "$size" --keep-aspect-ratio "$svg" -o "$out_png"
        return
    fi

    if command -v qlmanage >/dev/null 2>&1; then
        local ql_dir="$TMP_DIR/ql-${size}"
        mkdir -p "$ql_dir"
        if qlmanage -t -s "$size" -o "$ql_dir" "$svg" >/dev/null 2>&1; then
            local ql_out="$ql_dir/$(basename "$svg").png"
            if [[ ! -f "$ql_out" ]]; then
                ql_out="$(find "$ql_dir" -maxdepth 1 -name '*.png' -print -quit || true)"
            fi
            if [[ -n "$ql_out" && -f "$ql_out" ]]; then
                sips -s format png -z "$size" "$size" "$ql_out" --out "$out_png" >/dev/null
                return
            fi
        fi
    fi

    sips -s format png -z "$size" "$size" "$svg" --out "$out_png" >/dev/null
}

render_png() {
    local png="$1"
    local size="$2"
    local out_png="$3"
    sips -s format png -z "$size" "$size" "$png" --out "$out_png" >/dev/null
}

render_asset() {
    local src="$1"
    local size="$2"
    local out_png="$3"
    local ext="${src##*.}"
    ext="$(printf '%s' "$ext" | tr '[:upper:]' '[:lower:]')"
    case "$ext" in
        svg)
            render_svg "$src" "$size" "$out_png"
            ;;
        png)
            render_png "$src" "$size" "$out_png"
            ;;
        *)
            echo "Error: Unsupported source extension '.$ext' for $src (use .svg or .png)" >&2
            exit 1
            ;;
    esac
}

if [[ -n "$KEEP_ICONSET_DIR" ]]; then
    mkdir -p "$KEEP_ICONSET_DIR"
    ICONSET_DIR="$KEEP_ICONSET_DIR/Launch.iconset"
    rm -rf "$ICONSET_DIR"
else
    ICONSET_DIR="$TMP_DIR/Launch.iconset"
fi
mkdir -p "$ICONSET_DIR"

ICON_SPECS=(
    "icon_16x16.png:16"
    "icon_16x16@2x.png:32"
    "icon_32x32.png:32"
    "icon_32x32@2x.png:64"
    "icon_128x128.png:128"
    "icon_128x128@2x.png:256"
    "icon_256x256.png:256"
    "icon_256x256@2x.png:512"
    "icon_512x512.png:512"
    "icon_512x512@2x.png:1024"
)

for spec in "${ICON_SPECS[@]}"; do
    name="${spec%%:*}"
    size="${spec##*:}"
    render_asset "$SOURCE_PATH" "$size" "$ICONSET_DIR/$name"
done

mkdir -p "$(dirname "$OUTPUT_ICNS")"
iconutil -c icns "$ICONSET_DIR" -o "$OUTPUT_ICNS"
echo "Generated $OUTPUT_ICNS ($(wc -c < "$OUTPUT_ICNS" | tr -d ' ') bytes)"

# Windows icon (embedded in launch.exe by crates/app/build.rs and used by the MSI): one .ico
# with the sizes the shell asks for, made from the 256 px rendering.
if command -v python3 >/dev/null 2>&1 && python3 -I -c 'import PIL' >/dev/null 2>&1; then
    python3 -I -c '
import sys
from PIL import Image
Image.open(sys.argv[1]).convert("RGBA").save(
    sys.argv[2],
    sizes=[(s, s) for s in (16, 20, 24, 32, 40, 48, 64, 128, 256)],
)
' "$ICONSET_DIR/icon_256x256.png" "$OUTPUT_ICO"
    echo "Generated $OUTPUT_ICO ($(wc -c < "$OUTPUT_ICO" | tr -d ' ') bytes)"
else
    echo "Skipped $OUTPUT_ICO: needs python3 with Pillow (pip install pillow)" >&2
fi

if [[ -n "$MENUBAR_SOURCE" && -f "$MENUBAR_SOURCE" ]]; then
    mkdir -p "$MENUBAR_DIR"
    render_asset "$MENUBAR_SOURCE" 18 "$MENUBAR_DIR/menubar-template.png"
    render_asset "$MENUBAR_SOURCE" 36 "$MENUBAR_DIR/menubar-template@2x.png"
    echo "Generated $MENUBAR_DIR/menubar-template.png (18px) and menubar-template@2x.png (36px)"
fi
