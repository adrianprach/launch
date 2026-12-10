#!/usr/bin/env bash
# Install Launch on Arch Linux (Hyprland first). Builds from source.
#
# One-liner:
#   curl -fsSL https://raw.githubusercontent.com/adrianprach/launch/main/packaging/linux/install-arch.sh | bash
#
# From a clone:
#   ./packaging/linux/install-arch.sh
#
# Env:
#   LAUNCH_PREFIX   install root (default: ~/.local)
#   LAUNCH_REPO     git URL (default: https://github.com/adrianprach/launch.git)
#   LAUNCH_REF      branch/tag/commit (default: main)
#   LAUNCH_SRC      existing checkout to build (skips clone)
#   LAUNCH_SKIP_DEPS=1  skip pacman installs
#   LAUNCH_NO_UPGRADE=1 install missing packages without `pacman -Syu` first (only safe when
#                       the system was upgraded recently; a stale package list gives 404s)
set -euo pipefail

PREFIX="${LAUNCH_PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
APP_DIR="$PREFIX/share/applications"
ICON_HICOLOR="$PREFIX/share/icons/hicolor"
ICON_512="$ICON_HICOLOR/512x512/apps"
ICON_SCALABLE="$ICON_HICOLOR/scalable/apps"
SHARE_LAUNCH="$PREFIX/share/launch"
REPO_URL="${LAUNCH_REPO:-https://github.com/adrianprach/launch.git}"
REPO_REF="${LAUNCH_REF:-main}"

log() { printf '==> %s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

need_cmd() {
    command -v "$1" >/dev/null 2>&1 || die "missing '$1'"
}

is_arch() {
    [[ -f /etc/os-release ]] || return 1
    # shellcheck disable=SC1091
    . /etc/os-release
    [[ "${ID:-}" == "arch" || "${ID_LIKE:-}" == *arch* ]]
}

install_deps() {
    [[ "${LAUNCH_SKIP_DEPS:-0}" == "1" ]] && return 0
    need_cmd pacman
    need_cmd sudo
    # clang/pkgconf/openssl/wayland-protocols: Rust + native-tls + wl-clipboard-rs.
    # wayland/libxkbcommon/mesa: Rune. xdg-desktop-portal-gtk: Settings → Data folder
    # (xdph has no file chooser). pipewire-pulse: notch volume over PulseAudio protocol.
    local wanted=(
        base-devel git curl clang pkgconf openssl wayland-protocols
        wayland libxkbcommon mesa vulkan-icd-loader fontconfig
        dbus xdg-desktop-portal xdg-desktop-portal-gtk
        xdg-desktop-portal-hyprland
        pipewire pipewire-pulse
        hyprland
    )
    # A Rust toolchain from anywhere (rustup.rs, the `rust` package) is fine; only add
    # rustup when there's none, since it conflicts with the `rust` package.
    command -v cargo >/dev/null 2>&1 || command -v rustup >/dev/null 2>&1 || wanted+=(rustup)

    # Only what's missing: `pacman -T` prints the ones not installed.
    local missing=()
    mapfile -t missing < <(pacman -T "${wanted[@]}" || true)
    if [[ ${#missing[@]} -eq 0 ]]; then
        log "Build and runtime packages already installed"
        return 0
    fi

    # Under `curl … | bash` stdin is this script, so prompts must read the terminal.
    local tty_args=()
    if [[ -r /dev/tty ]] && { : </dev/tty; } 2>/dev/null; then
        tty_args=(--confirm)
        exec 3</dev/tty
    else
        tty_args=(--noconfirm)
        exec 3</dev/null
    fi

    # Arch doesn't support partial upgrades: installing from a stale package list asks the
    # mirror for versions it has already deleted (404). Sync and upgrade first.
    local sync=(-Syu)
    local note="syncs and upgrades the system first"
    if [[ "${LAUNCH_NO_UPGRADE:-0}" == "1" ]]; then
        sync=(-S)
        note="no upgrade"
    fi
    log "Installing ${missing[*]} (pacman ${sync[*]}: $note)"
    if ! sudo pacman "${sync[@]}" --needed "${tty_args[@]}" "${missing[@]}" <&3; then
        exec 3<&-
        die "pacman failed. If packages 404, your mirrors may be out of date: run
  sudo pacman -Syu
(or refresh /etc/pacman.d/mirrorlist) and run this installer again."
    fi
    exec 3<&-
}

ensure_rust() {
    if ! command -v rustup >/dev/null 2>&1; then
        die "rustup not found after package install"
    fi
    if ! command -v cargo >/dev/null 2>&1; then
        log "Initialising rustup (stable)"
        rustup default stable
    fi
}

resolve_src() {
    if [[ -n "${LAUNCH_SRC:-}" ]]; then
        SRC="$(cd "$LAUNCH_SRC" && pwd)"
        [[ -f "$SRC/Cargo.toml" ]] || die "LAUNCH_SRC has no Cargo.toml: $SRC"
        return
    fi
    if [[ -f "$(dirname "$0")/../../Cargo.toml" ]]; then
        SRC="$(cd "$(dirname "$0")/../.." && pwd)"
        log "Using existing checkout: $SRC"
        return
    fi
    need_cmd git
    SRC="${XDG_CACHE_HOME:-$HOME/.cache}/launch-src"
    if [[ -d "$SRC/.git" ]]; then
        log "Updating $SRC ($REPO_REF)"
        git -C "$SRC" fetch --depth 1 origin "$REPO_REF"
        git -C "$SRC" checkout -q FETCH_HEAD
    else
        log "Cloning $REPO_URL ($REPO_REF) → $SRC"
        rm -rf "$SRC"
        git clone --depth 1 --branch "$REPO_REF" "$REPO_URL" "$SRC"
    fi
}

build_and_install() {
    need_cmd cargo
    log "Building launch (release)"
    (
        cd "$SRC"
        # Toolchain comes from rust-toolchain.toml.
        cargo build --release -p launch-app
    )
    local bin="$SRC/target/release/launch"
    [[ -x "$bin" ]] || die "build produced no binary at $bin"

    mkdir -p "$BIN_DIR" "$APP_DIR" "$ICON_512" "$ICON_SCALABLE" "$SHARE_LAUNCH"
    install -m 755 "$bin" "$BIN_DIR/launch"
    install -m 644 "$SRC/packaging/linux/dev.launch.app.desktop" \
        "$APP_DIR/dev.launch.app.desktop"
    # Desktop Entry Exec=launch — rewrite to the absolute path we installed.
    if grep -q '^Exec=launch' "$APP_DIR/dev.launch.app.desktop"; then
        sed -i "s|^Exec=launch|Exec=$BIN_DIR/launch|" "$APP_DIR/dev.launch.app.desktop"
    fi
    if [[ -f "$SRC/packaging/icon/Launch-512.png" ]]; then
        install -m 644 "$SRC/packaging/icon/Launch-512.png" \
            "$ICON_512/dev.launch.app.png"
    fi
    if [[ -f "$SRC/packaging/icon/source/icon.svg" ]]; then
        install -m 644 "$SRC/packaging/icon/source/icon.svg" \
            "$ICON_SCALABLE/dev.launch.app.svg"
    fi
    if [[ -f "$SRC/packaging/linux/hyprland-binds.example.conf" ]]; then
        install -m 644 "$SRC/packaging/linux/hyprland-binds.example.conf" \
            "$SHARE_LAUNCH/hyprland-binds.example.conf"
    fi
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -f -t "$ICON_HICOLOR" >/dev/null 2>&1 || true
    fi
}

print_hypr_hint() {
    cat <<EOF

Installed:
  binary:  $BIN_DIR/launch
  desktop: $APP_DIR/dev.launch.app.desktop
  binds:   $SHARE_LAUNCH/hyprland-binds.example.conf
  data:    \${XDG_DATA_HOME:-\$HOME/.local/share}/launch

Add the binds to your Hyprland config.

Hyprland 0.57+ (Lua, ~/.config/hypr/hyprland.lua):

  hl.bind("ALT + SPACE", hl.dsp.exec_cmd("launch --toggle"))
  hl.bind("ALT + SHIFT + V", hl.dsp.exec_cmd("launch --clipboard"))
  hl.bind("ALT + SHIFT + S", hl.dsp.exec_cmd("launch --snippets"))
  hl.bind("ALT + SHIFT + P", hl.dsp.exec_cmd("launch --panel"))

Older Hyprland (hyprland.conf; window rules in the example file above):

  bind = ALT, SPACE, exec, launch --toggle
  bind = ALT SHIFT, V, exec, launch --clipboard
  bind = ALT SHIFT, S, exec, launch --snippets
  bind = ALT SHIFT, P, exec, launch --panel
  exec-once = launch

Optional companions (install if you want the matching Launch features):
  hyprpolkitagent   password prompt for Shut Down / Restart while another session is open
                    (exec-once = systemctl --user start hyprpolkitagent)
  hyprsunset   night light + software brightness
  hyprpaper    wallpaper picker
  hyprlock / hypridle   lock screen

Start once (or on login):  launch &
Then press Alt+Space.

PATH: make sure $BIN_DIR is on your PATH (e.g. export PATH="\$HOME/.local/bin:\$PATH").
EOF
}

main() {
    is_arch || die "this installer targets Arch Linux (or Arch-based)"
    install_deps
    ensure_rust
    resolve_src
    build_and_install
    print_hypr_hint
    log "Done"
}

main "$@"
