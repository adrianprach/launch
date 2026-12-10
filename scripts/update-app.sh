#!/usr/bin/env bash
# One command to update the installed Launch with a fresh build of this checkout:
#
#   ./scripts/update-app.sh
#
# Builds a release Launch.app for this Mac, quits the running Launch, replaces
# /Applications/Launch.app, and starts the new build. Your data
# (~/Library/Application Support/Launch) is never touched.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST_DIR="/Applications"
LAUNCH_AFTER=1
ARCH_FLAG="--host-only"

usage() {
    cat <<EOF
Usage: $(basename "$0") [OPTIONS]

Builds Launch.app from this checkout and installs it over the current one.

Options:
  --dest <dir>    Install into <dir> instead of /Applications.
  --no-launch     Install but don't start the new build.
  --universal     Build arm64 + x86_64 (needs both Rust targets installed).
  -h, --help      Show this help message.

Environment:
  LAUNCH_SIGN_IDENTITY  Signing identity. Default: "Launch Local Signing" if present (create it
                        once with scripts/make-signing-cert.sh), else ad-hoc. A stable identity
                        keeps macOS privacy grants (Accessibility, Input Monitoring) across
                        updates; with ad-hoc signing they're lost on every rebuild.
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dest) DEST_DIR="${2:?--dest needs a directory}"; shift 2 ;;
        --no-launch) LAUNCH_AFTER=0; shift ;;
        --universal) ARCH_FLAG=""; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Unknown option: $1" >&2; usage >&2; exit 1 ;;
    esac
done

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "Error: update-app.sh only works on macOS." >&2
    exit 1
fi

BUILT_APP="$ROOT_DIR/target/release/Launch.app"
INSTALLED_APP="$DEST_DIR/Launch.app"

# Without a stable signing identity the build is ad-hoc signed, and macOS drops Accessibility
# and the other privacy permissions on every update. Offer to create the local one first.
LOCAL_SIGN_IDENTITY="${LAUNCH_LOCAL_CERT_NAME:-Launch Local Signing}"
if [[ -z "${LAUNCH_SIGN_IDENTITY:-}" ]] \
    && ! security find-identity -v -p codesigning 2>/dev/null | grep -q "\"$LOCAL_SIGN_IDENTITY\""; then
    echo "==> No \"$LOCAL_SIGN_IDENTITY\" certificate in your keychain, so this build would be"
    echo "    ad-hoc signed and macOS would drop Launch's permissions again."
    if [[ -t 0 ]]; then
        read -r -p "    Create it now? It stays on this Mac; macOS asks for your password once. [Y/n] " reply
        if [[ ! "$reply" =~ ^[Nn] ]]; then
            "$ROOT_DIR/scripts/make-signing-cert.sh"
        fi
    else
        echo "    Run scripts/make-signing-cert.sh once to keep them." >&2
    fi
fi

echo "==> Building Launch from $(git -C "$ROOT_DIR" rev-parse --short HEAD 2>/dev/null || echo 'this checkout')"
# shellcheck disable=SC2086
"$ROOT_DIR/scripts/build-app.sh" $ARCH_FLAG --skip-notarize --output "$BUILT_APP"

mkdir -p "$DEST_DIR"
if [[ ! -w "$DEST_DIR" ]]; then
    echo "Error: $DEST_DIR is not writable. Re-run with --dest ~/Applications, or fix its permissions." >&2
    exit 1
fi

# Quit the running copy that lives at the install path (not any other Launch) and wait for it.
RUNNING_BIN="$INSTALLED_APP/Contents/MacOS/Launch"
WAS_RUNNING=0
if pgrep -f "$RUNNING_BIN" >/dev/null 2>&1; then
    WAS_RUNNING=1
    echo "==> Quitting the running Launch"
    osascript -e "tell application \"$INSTALLED_APP\" to quit" >/dev/null 2>&1 || true
    for _ in $(seq 1 25); do
        pgrep -f "$RUNNING_BIN" >/dev/null 2>&1 || break
        sleep 0.2
    done
    pgrep -f "$RUNNING_BIN" >/dev/null 2>&1 && pkill -f "$RUNNING_BIN" || true
fi

echo "==> Installing to $INSTALLED_APP"
rm -rf "$INSTALLED_APP"
ditto "$BUILT_APP" "$INSTALLED_APP"
xattr -cr "$INSTALLED_APP"
codesign --verify --deep --strict "$INSTALLED_APP"

VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$INSTALLED_APP/Contents/Info.plist")"
echo "==> Installed Launch v$VERSION"

if [[ "$LAUNCH_AFTER" -eq 1 ]]; then
    echo "==> Starting Launch"
    open "$INSTALLED_APP"
elif [[ "$WAS_RUNNING" -eq 1 ]]; then
    echo "Launch was running and is now stopped; start it with: open \"$INSTALLED_APP\""
fi
