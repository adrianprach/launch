#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT_DIR/target}"

ARCH="universal"
OUTPUT_APP="$TARGET_DIR/release/Launch.app"
SKIP_NOTARIZE=0

usage() {
    cat <<EOF
Usage: $(basename "$0") [OPTIONS]

Builds the Launch release binary and assembles a signed macOS Launch.app bundle.

Options:
  --host-only         Build only for the host architecture (arm64 or x86_64).
  --arch <target>     Target architecture: universal (default), arm64, or x86_64.
  --output <path>     Output .app bundle path (default: target/release/Launch.app).
  --skip-notarize     Skip notarization even if notarization credentials are set.
  -h, --help          Show this help message.

Environment variables:
  LAUNCH_SIGN_IDENTITY  Code signing identity (e.g. "Developer ID Application: ...").
                        If unset, uses "Launch Local Signing" when that identity exists
                        (see scripts/make-signing-cert.sh), else signs ad-hoc ("-").
  LAUNCH_NOTARY_PROFILE Keychain profile name for xcrun notarytool.
  APPLE_ID              Apple ID email (used with APPLE_TEAM_ID and APPLE_APP_PASSWORD).
  APPLE_TEAM_ID         Apple Developer Team ID.
  APPLE_APP_PASSWORD    App-specific password for notarization.
  LAUNCH_BUILD_VERSION  Override CFBundleVersion (defaults to Cargo.toml version).
  MACOSX_DEPLOYMENT_TARGET  Minimum macOS deployment target (default: 12.0).
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --host-only)
            HOST_ARCH="$(uname -m)"
            case "$HOST_ARCH" in
                arm64) ARCH="arm64" ;;
                x86_64) ARCH="x86_64" ;;
                *)
                    echo "Error: Unsupported host architecture: $HOST_ARCH" >&2
                    exit 1
                    ;;
            esac
            shift
            ;;
        --arch)
            ARCH="${2:-}"
            shift 2
            ;;
        --output)
            OUTPUT_APP="${2:-}"
            shift 2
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

case "$ARCH" in
    universal|arm64|x86_64) ;;
    *)
        echo "Error: Invalid --arch '$ARCH' (expected universal, arm64, or x86_64)" >&2
        exit 1
        ;;
esac

CARGO_VERSION="$(awk '
    /^\[workspace\.package\]/ { in_section = 1; next }
    /^\[/ && in_section { exit }
    in_section && $0 ~ /^[[:space:]]*version[[:space:]]*=/ {
        gsub(/^[^"]*"|".*$/, "", $0)
        print $0
        exit
    }
' "$ROOT_DIR/Cargo.toml")"

if [[ -z "$CARGO_VERSION" ]]; then
    echo "Error: Could not extract [workspace.package].version from $ROOT_DIR/Cargo.toml" >&2
    exit 1
fi

VERSION="${LAUNCH_VERSION:-$CARGO_VERSION}"
BUILD_VERSION="${LAUNCH_BUILD_VERSION:-$VERSION}"
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-12.0}"

TMP_DIR="$(mktemp -d)"
cleanup() {
    rm -rf "$TMP_DIR"
}
trap cleanup EXIT

ensure_target_installed() {
    local triple="$1"
    if ! rustup target list --installed | grep -qx "$triple"; then
        echo "Error: Missing Rust target '$triple'." >&2
        echo "Install universal targets with:" >&2
        echo "  rustup target add aarch64-apple-darwin x86_64-apple-darwin" >&2
        echo "Or pass --host-only to build only for the current machine." >&2
        exit 1
    fi
}

echo "==> Building Launch v${VERSION} (${BUILD_VERSION}), arch=${ARCH}, MACOSX_DEPLOYMENT_TARGET=${MACOSX_DEPLOYMENT_TARGET}"

cd "$ROOT_DIR"

case "$ARCH" in
    universal)
        ensure_target_installed "aarch64-apple-darwin"
        ensure_target_installed "x86_64-apple-darwin"
        cargo build --release -p launch-app --target aarch64-apple-darwin
        cargo build --release -p launch-app --target x86_64-apple-darwin
        ;;
    arm64)
        ensure_target_installed "aarch64-apple-darwin"
        cargo build --release -p launch-app --target aarch64-apple-darwin
        ;;
    x86_64)
        ensure_target_installed "x86_64-apple-darwin"
        cargo build --release -p launch-app --target x86_64-apple-darwin
        ;;
esac

echo "==> Assembling bundle at $OUTPUT_APP"
rm -rf "$OUTPUT_APP"
mkdir -p "$OUTPUT_APP/Contents/MacOS" "$OUTPUT_APP/Contents/Resources"

BIN_OUT="$OUTPUT_APP/Contents/MacOS/Launch"
case "$ARCH" in
    universal)
        lipo -create \
            "$TARGET_DIR/aarch64-apple-darwin/release/launch" \
            "$TARGET_DIR/x86_64-apple-darwin/release/launch" \
            -output "$BIN_OUT"
        ;;
    arm64)
        cp "$TARGET_DIR/aarch64-apple-darwin/release/launch" "$BIN_OUT"
        ;;
    x86_64)
        cp "$TARGET_DIR/x86_64-apple-darwin/release/launch" "$BIN_OUT"
        ;;
esac
chmod 755 "$BIN_OUT"

printf 'APPL????' > "$OUTPUT_APP/Contents/PkgInfo"

escape_sed_repl() {
    printf '%s' "$1" | sed -e 's/[\/&\\]/\\&/g'
}
VERSION_ESC="$(escape_sed_repl "$VERSION")"
BUILD_ESC="$(escape_sed_repl "$BUILD_VERSION")"

sed \
    -e "s/__VERSION__/${VERSION_ESC}/g" \
    -e "s/__BUILD_VERSION__/${BUILD_ESC}/g" \
    "$ROOT_DIR/packaging/Info.plist.template" > "$OUTPUT_APP/Contents/Info.plist"
plutil -lint "$OUTPUT_APP/Contents/Info.plist" >/dev/null

ICNS_PATH="$ROOT_DIR/packaging/icon/Launch.icns"
if [[ ! -f "$ICNS_PATH" ]]; then
    "$ROOT_DIR/packaging/icon/generate-icon.sh"
fi
cp "$ICNS_PATH" "$OUTPUT_APP/Contents/Resources/Launch.icns"

xattr -cr "$OUTPUT_APP"

LOCAL_SIGN_IDENTITY="${LAUNCH_LOCAL_CERT_NAME:-Launch Local Signing}"
if [[ -z "${LAUNCH_SIGN_IDENTITY:-}" ]] \
    && security find-identity -v -p codesigning 2>/dev/null | grep -q "\"$LOCAL_SIGN_IDENTITY\""; then
    # A stable local certificate keeps macOS privacy permissions across rebuilds.
    echo "==> Signing Launch.app with local identity: $LOCAL_SIGN_IDENTITY"
    codesign --force --deep --options runtime --timestamp=none \
        --entitlements "$ROOT_DIR/packaging/entitlements.plist" \
        --sign "$LOCAL_SIGN_IDENTITY" \
        "$OUTPUT_APP"
elif [[ -n "${LAUNCH_SIGN_IDENTITY:-}" ]]; then
    echo "==> Signing Launch.app with Developer ID identity: $LAUNCH_SIGN_IDENTITY"
    codesign --force --deep --options runtime --timestamp \
        --entitlements "$ROOT_DIR/packaging/entitlements.plist" \
        --sign "$LAUNCH_SIGN_IDENTITY" \
        "$OUTPUT_APP"
else
    echo "Warning: LAUNCH_SIGN_IDENTITY is not set; signing ad-hoc (-)." >&2
    echo "         macOS will drop Accessibility/Input Monitoring on every rebuild; run" >&2
    echo "         scripts/make-signing-cert.sh once to keep them." >&2
    codesign --force --deep --sign - "$OUTPUT_APP"
fi

codesign --verify --deep --strict --verbose=2 "$OUTPUT_APP"

if [[ "$SKIP_NOTARIZE" -eq 0 ]]; then
    NOTARY_MODE=""
    if [[ -n "${LAUNCH_NOTARY_PROFILE:-}" ]]; then
        NOTARY_MODE="profile"
    elif [[ -n "${APPLE_ID:-}" && -n "${APPLE_TEAM_ID:-}" && -n "${APPLE_APP_PASSWORD:-}" ]]; then
        NOTARY_MODE="credentials"
    fi

    if [[ -n "$NOTARY_MODE" ]]; then
        if [[ -z "${LAUNCH_SIGN_IDENTITY:-}" ]]; then
            echo "Warning: Notarization credentials are configured, but bundle is ad-hoc signed; skipping notarization." >&2
        else
            NOTARY_ZIP="$TMP_DIR/Launch-notary.zip"
            echo "==> Creating archive for notarization"
            ditto -c -k --keepParent "$OUTPUT_APP" "$NOTARY_ZIP"

            echo "==> Submitting Launch.app to Apple notary service"
            if [[ "$NOTARY_MODE" == "profile" ]]; then
                xcrun notarytool submit "$NOTARY_ZIP" \
                    --keychain-profile "$LAUNCH_NOTARY_PROFILE" \
                    --wait
            else
                xcrun notarytool submit "$NOTARY_ZIP" \
                    --apple-id "$APPLE_ID" \
                    --team-id "$APPLE_TEAM_ID" \
                    --password "$APPLE_APP_PASSWORD" \
                    --wait
            fi

            echo "==> Stapling notarization ticket"
            xcrun stapler staple "$OUTPUT_APP"
            xcrun stapler validate "$OUTPUT_APP"
        fi
    fi
fi

ARCHS_STR="$(lipo -archs "$BIN_OUT")"
BIN_BYTES="$(wc -c < "$BIN_OUT" | tr -d ' ')"
APP_BYTES="$(find "$OUTPUT_APP" -type f -exec stat -f '%z' {} + | awk '{s+=$1} END {print s+0}')"

format_size() {
    awk -v b="$1" 'BEGIN { printf "%d bytes (%.2f MiB / %.2f MB)", b, b / 1048576, b / 1000000 }'
}

echo ""
echo "Build complete:"
echo "  Bundle:        $OUTPUT_APP"
echo "  Architectures: $ARCHS_STR"
echo "  Binary size:   $(format_size "$BIN_BYTES")"
echo "  Bundle size:   $(format_size "$APP_BYTES")"

MAX_APP_BYTES=20971520
if (( APP_BYTES > MAX_APP_BYTES )); then
    echo "Warning: Launch.app bundle size (${APP_BYTES} bytes) exceeds the 20 MiB (${MAX_APP_BYTES} bytes) target!" >&2
fi
