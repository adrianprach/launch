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
#   LAUNCH_NO_PATH=1    don't add the bin dir to PATH in your shell's startup file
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
PATH_MARKER="# Added by the Launch installer"
# What the printed binds run: plain `launch` when the bin dir was already on PATH, else
# its full path (Hyprland doesn't read shell startup files).
LAUNCH_CMD="launch"
PATH_NOTE=""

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

on_path() {
    case ":$PATH:" in
        *":$1:"* | *":$1/:"*) return 0 ;;
    esac
    return 1
}

# Puts $BIN_DIR on PATH in the login shell's startup file (once; marked so it is never
# added twice). New terminals pick it up; the current one needs the printed export.
ensure_on_path() {
    on_path "$BIN_DIR" && return 0
    LAUNCH_CMD="$BIN_DIR/launch"
    if [[ "${LAUNCH_NO_PATH:-0}" == "1" ]]; then
        PATH_NOTE="$BIN_DIR isn't on your PATH (LAUNCH_NO_PATH=1, left alone). Run $BIN_DIR/launch or add it yourself."
        return 0
    fi
    local shell_name rc line
    shell_name="$(basename "${SHELL:-bash}")"
    case "$shell_name" in
        zsh)
            rc="${ZDOTDIR:-$HOME}/.zshrc"
            line="export PATH=\"$BIN_DIR:\$PATH\""
            ;;
        fish)
            rc="${XDG_CONFIG_HOME:-$HOME/.config}/fish/conf.d/launch-path.fish"
            line="fish_add_path -g \"$BIN_DIR\""
            ;;
        bash)
            rc="$HOME/.bashrc"
            line="export PATH=\"$BIN_DIR:\$PATH\""
            ;;
        *)
            PATH_NOTE="$BIN_DIR isn't on your PATH and $shell_name isn't handled. Add it in your shell's startup file."
            return 0
            ;;
    esac
    if [[ -f "$rc" ]] && grep -qF "$PATH_MARKER" "$rc"; then
        PATH_NOTE="$rc already adds $BIN_DIR to PATH; open a new terminal (or: source $rc)."
        return 0
    fi
    mkdir -p "$(dirname "$rc")"
    printf '\n%s\n%s\n' "$PATH_MARKER" "$line" >>"$rc"
    log "Added $BIN_DIR to PATH in $rc"
    PATH_NOTE="Added $BIN_DIR to PATH in $rc. Open a new terminal, or in this one run:
  export PATH=\"$BIN_DIR:\$PATH\""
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

  hl.bind("ALT + SPACE", hl.dsp.exec_cmd("$LAUNCH_CMD --toggle"))
  hl.bind("ALT + SHIFT + V", hl.dsp.exec_cmd("$LAUNCH_CMD --clipboard"))
  hl.bind("ALT + SHIFT + S", hl.dsp.exec_cmd("$LAUNCH_CMD --snippets"))
  hl.bind("ALT + SHIFT + P", hl.dsp.exec_cmd("$LAUNCH_CMD --panel"))

Older Hyprland (hyprland.conf; window rules in the example file above):

  bind = ALT, SPACE, exec, $LAUNCH_CMD --toggle
  bind = ALT SHIFT, V, exec, $LAUNCH_CMD --clipboard
  bind = ALT SHIFT, S, exec, $LAUNCH_CMD --snippets
  bind = ALT SHIFT, P, exec, $LAUNCH_CMD --panel
  exec-once = $LAUNCH_CMD

Optional companions (install if you want the matching Launch features):
  hyprpolkitagent   password prompt for Shut Down / Restart while another session is open
                    (exec-once = systemctl --user start hyprpolkitagent)
  hyprsunset   night light + software brightness
  hyprpaper    wallpaper picker
  hyprlock / hypridle   lock screen

Start once (or on login):  $LAUNCH_CMD &
Then press Alt+Space.
EOF
    if [[ -n "$PATH_NOTE" ]]; then
        printf '\nPATH: %s\n' "$PATH_NOTE"
    fi
}

main() {
    is_arch || die "this installer targets Arch Linux (or Arch-based)"
    install_deps
    ensure_rust
    resolve_src
    build_and_install
    ensure_on_path
    print_hypr_hint
    log "Done"
}

main "$@"
