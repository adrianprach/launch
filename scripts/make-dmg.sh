#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT_DIR/target}"

APP_PATH="$TARGET_DIR/release/Launch.app"
OUT_DIR="$TARGET_DIR/release"
VERSION=""
ARCH_LABEL=""
MAKE_ZIP=1
SKIP_NOTARIZE=0

usage() {
    cat <<EOF
Usage: $(basename "$0") [OPTIONS]

Packages Launch.app into a compressed .dmg (with /Applications symlink), an optional
.zip archive, and a SHA256SUMS.txt file.

Options:
  --app <path>          Path to Launch.app (default: target/release/Launch.app).
  --output-dir <dir>    Directory for .dmg, .zip, and SHA256SUMS.txt (default: target/release).
  --version <ver>       Override version string (defaults to CFBundleShortVersionString).
  --arch-label <label>  Override filename arch label (defaults to universal/arm64/x86_64).
  --no-zip              Skip producing the .zip archive.
  --skip-notarize       Skip notarizing the .dmg even if credentials are set.
  -h, --help            Show this help message.
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --app)
            APP_PATH="${2:-}"
            shift 2
            ;;
        --output-dir)
            OUT_DIR="${2:-}"
            shift 2
            ;;
        --version)
            VERSION="${2:-}"
            shift 2
            ;;
        --arch-label)
            ARCH_LABEL="${2:-}"
            shift 2
            ;;
        --no-zip)
            MAKE_ZIP=0
            shift
            ;;
        --skip-notarize)
            SKIP_NOTARIZE=1
            shift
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

if [[ ! -d "$APP_PATH" ]]; then
    echo "Error: App bundle not found at $APP_PATH (run scripts/build-app.sh first)" >&2
    exit 1
fi

BIN_PATH="$APP_PATH/Contents/MacOS/Launch"
PLIST_PATH="$APP_PATH/Contents/Info.plist"
if [[ ! -x "$BIN_PATH" || ! -f "$PLIST_PATH" ]]; then
    echo "Error: Invalid Launch.app bundle at $APP_PATH" >&2
    exit 1
fi

if [[ -z "$VERSION" ]]; then
    VERSION="$(plutil -extract CFBundleShortVersionString raw -o - "$PLIST_PATH" 2>/dev/null || true)"
fi
if [[ -z "$VERSION" ]]; then
    VERSION="$(awk '
        /^\[workspace\.package\]/ { in_section = 1; next }
        /^\[/ && in_section { exit }
        in_section && $0 ~ /^[[:space:]]*version[[:space:]]*=/ {
            gsub(/^[^"]*"|".*$/, "", $0)
            print $0
            exit
        }
    ' "$ROOT_DIR/Cargo.toml")"
fi

if [[ -z "$ARCH_LABEL" ]]; then
    ARCHS="$(lipo -archs "$BIN_PATH")"
    if [[ "$ARCHS" == *"arm64"* && "$ARCHS" == *"x86_64"* ]]; then
        ARCH_LABEL="universal"
    else
        ARCH_LABEL="$(printf '%s' "$ARCHS" | tr ' ' '-')"
    fi
fi

mkdir -p "$OUT_DIR"

TMP_DIR="$(mktemp -d)"
STAGE_DIR="$TMP_DIR/stage"
RW_DMG="$TMP_DIR/Launch-rw.dmg"
mkdir -p "$STAGE_DIR"
cleanup() {
    rm -rf "$TMP_DIR"
}
trap cleanup EXIT

echo "==> Staging DMG contents"
ditto "$APP_PATH" "$STAGE_DIR/Launch.app"
ln -s /Applications "$STAGE_DIR/Applications"

DMG_NAME="Launch-${VERSION}-${ARCH_LABEL}.dmg"
DMG_PATH="$OUT_DIR/$DMG_NAME"
rm -f "$DMG_PATH"

STAGE_KB="$(du -sk "$STAGE_DIR" | awk '{print $1}')"
DMG_MB="$(( STAGE_KB / 1024 + 64 ))"

echo "==> Creating compressed DMG: $DMG_PATH (staged ${STAGE_KB} KiB, volume ${DMG_MB} MiB)"
hdiutil create \
    -volname "Launch" \
    -srcfolder "$STAGE_DIR" \
    -size "${DMG_MB}m" \
    -ov \
    -format UDRW \
    "$RW_DMG" >/dev/null
hdiutil convert \
    "$RW_DMG" \
    -format UDZO \
    -imagekey zlib-level=9 \
    -ov \
    -o "$DMG_PATH" >/dev/null
rm -f "$RW_DMG"

if [[ -n "${LAUNCH_SIGN_IDENTITY:-}" ]]; then
    echo "==> Signing DMG with Developer ID identity: $LAUNCH_SIGN_IDENTITY"
    codesign --force --timestamp --sign "$LAUNCH_SIGN_IDENTITY" "$DMG_PATH"
    codesign --verify --verbose=2 "$DMG_PATH"

    if [[ "$SKIP_NOTARIZE" -eq 0 ]]; then
        NOTARY_MODE=""
        if [[ -n "${LAUNCH_NOTARY_PROFILE:-}" ]]; then
            NOTARY_MODE="profile"
        elif [[ -n "${APPLE_ID:-}" && -n "${APPLE_TEAM_ID:-}" && -n "${APPLE_APP_PASSWORD:-}" ]]; then
            NOTARY_MODE="credentials"
        fi

        if [[ "$NOTARY_MODE" == "profile" ]]; then
            echo "==> Notarizing DMG"
            xcrun notarytool submit "$DMG_PATH" \
                --keychain-profile "$LAUNCH_NOTARY_PROFILE" \
                --wait
            xcrun stapler staple "$DMG_PATH"
            xcrun stapler validate "$DMG_PATH"
        elif [[ "$NOTARY_MODE" == "credentials" ]]; then
            echo "==> Notarizing DMG"
            xcrun notarytool submit "$DMG_PATH" \
                --apple-id "$APPLE_ID" \
                --team-id "$APPLE_TEAM_ID" \
                --password "$APPLE_APP_PASSWORD" \
                --wait
            xcrun stapler staple "$DMG_PATH"
            xcrun stapler validate "$DMG_PATH"
        fi
    fi
fi

HASH_FILES=("$DMG_NAME")

ZIP_NAME=""
ZIP_PATH=""
if [[ "$MAKE_ZIP" -eq 1 ]]; then
    ZIP_NAME="Launch-${VERSION}-${ARCH_LABEL}.zip"
    ZIP_PATH="$OUT_DIR/$ZIP_NAME"
    rm -f "$ZIP_PATH"
    echo "==> Creating ZIP archive: $ZIP_PATH"
    ditto -c -k --keepParent "$APP_PATH" "$ZIP_PATH"
    HASH_FILES+=("$ZIP_NAME")
fi

CHECKSUMS_PATH="$OUT_DIR/SHA256SUMS.txt"
(cd "$OUT_DIR" && shasum -a 256 "${HASH_FILES[@]}" > SHA256SUMS.txt)

format_size() {
    awk -v b="$1" 'BEGIN { printf "%d bytes (%.2f MiB / %.2f MB)", b, b / 1048576, b / 1000000 }'
}

DMG_BYTES="$(wc -c < "$DMG_PATH" | tr -d ' ')"
echo ""
echo "Packaging complete:"
echo "  DMG:       $DMG_PATH ($(format_size "$DMG_BYTES"))"
if [[ "$MAKE_ZIP" -eq 1 ]]; then
    ZIP_BYTES="$(wc -c < "$ZIP_PATH" | tr -d ' ')"
    echo "  ZIP:       $ZIP_PATH ($(format_size "$ZIP_BYTES"))"
fi
echo "  Checksums: $CHECKSUMS_PATH"
sed 's/^/    /' "$CHECKSUMS_PATH"
