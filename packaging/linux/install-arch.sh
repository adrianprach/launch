#!/usr/bin/env bash
# Kept so the old one-liner keeps working: the installer is now `install.sh` (Arch and
# Debian/Ubuntu). From a clone it runs the sibling script; piped from curl it fetches it.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")" 2>/dev/null && pwd || true)"
if [[ -n "$here" && -f "$here/install.sh" ]]; then
    exec bash "$here/install.sh" "$@"
fi
ref="${LAUNCH_REF:-main}"
curl -fsSL "https://raw.githubusercontent.com/adrianprach/launch/$ref/packaging/linux/install.sh" | bash -s -- "$@"
