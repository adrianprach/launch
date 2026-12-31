#!/usr/bin/env bash
# Install Launch on Linux from source: Arch (pacman; Hyprland first) and Debian/Ubuntu (apt;
# GNOME first).
#
# One-liner:
#   curl -fsSL https://raw.githubusercontent.com/adrianprach/launch/main/packaging/linux/install.sh | bash
#
# From a clone:
#   ./packaging/linux/install.sh
#
# From a release tarball (has a prebuilt `launch` at its top; nothing is compiled):
#   ./packaging/linux/install.sh
#
# Env:
#   LAUNCH_PREFIX   install root (default: ~/.local)
#   LAUNCH_REPO     git URL (default: https://github.com/adrianprach/launch.git)
#   LAUNCH_REF      branch/tag/commit (default: main)
#   LAUNCH_SRC      existing checkout to build (skips clone)
#   LAUNCH_SKIP_DEPS=1  skip package installs (pacman / apt)
#   LAUNCH_NO_UPGRADE=1 Arch: never run `pacman -Syu`, even when updates are pending (a partial
#                       upgrade, which Arch doesn't support)
#   LAUNCH_NO_PATH=1    don't add the bin dir to PATH in your shell's startup file
#   LAUNCH_NO_DESKTOP_SETUP=1  GNOME: don't add the autostart entry or keyboard shortcuts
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
# What the binds and shortcuts run: always the full path. Hyprland and GNOME don't read shell
# startup files, so the bin dir being on this shell's PATH says nothing about theirs.
LAUNCH_CMD="$BIN_DIR/launch"
PATH_NOTE=""
# Set when this script runs from a release tarball: its folder, with a prebuilt `launch`.
PREBUILT_DIR=""

log() { printf '==> %s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

need_cmd() {
    command -v "$1" >/dev/null 2>&1 || die "missing '$1'"
}

# Which package manager this distro uses: "pacman" (Arch and Arch-based) or "apt" (Debian,
# Ubuntu and their derivatives).
DISTRO=""
detect_distro() {
    [[ -f /etc/os-release ]] || return 1
    # shellcheck disable=SC1091
    . /etc/os-release
    local ids=" ${ID:-} ${ID_LIKE:-} "
    case "$ids" in
        *" arch "*) DISTRO=pacman ;;
        *" debian "* | *" ubuntu "*) DISTRO=apt ;;
        *) return 1 ;;
    esac
}

is_gnome() {
    [[ ":${XDG_CURRENT_DESKTOP:-}:" == *":GNOME:"* ]]
}

# Under `curl … | bash` stdin is this script, so prompts must read the terminal. Opens fd 3 on
# the terminal (or /dev/null) and sets HAVE_TTY.
HAVE_TTY=0
open_tty() {
    if [[ -r /dev/tty ]] && { : </dev/tty; } 2>/dev/null; then
        HAVE_TTY=1
        exec 3</dev/tty
    else
        HAVE_TTY=0
        exec 3</dev/null
    fi
}

# rustup.rs installs into ~/.cargo/bin, which only new login shells have on PATH. Without this
# the script would miss that toolchain and install a second one.
find_cargo() {
    local cargo_bin="${CARGO_HOME:-$HOME/.cargo}/bin"
    if ! command -v cargo >/dev/null 2>&1 && [[ -x "$cargo_bin/cargo" ]]; then
        export PATH="$cargo_bin:$PATH"
    fi
}

install_deps() {
    [[ "${LAUNCH_SKIP_DEPS:-0}" == "1" ]] && return 0
    case "$DISTRO" in
        pacman) install_deps_pacman ;;
        apt) install_deps_apt ;;
    esac
}

install_deps_pacman() {
    need_cmd pacman
    # clang/pkgconf/openssl/wayland-protocols (build): Rust + native-tls + wl-clipboard-rs.
    # wayland/libxkbcommon/mesa: Rune. xdg-desktop-portal-gtk: Settings → Data folder
    # (xdph has no file chooser). pipewire-pulse: notch volume over PulseAudio protocol.
    local wanted=(
        openssl wayland libxkbcommon mesa vulkan-icd-loader fontconfig
        dbus xdg-desktop-portal xdg-desktop-portal-gtk
        xdg-desktop-portal-hyprland
        pipewire pipewire-pulse
        hyprland
    )
    # A Rust toolchain from anywhere (rustup.rs, the `rust` package) is fine; only add
    # rustup when there's none, since it conflicts with the `rust` package.
    if [[ -z "$PREBUILT_DIR" ]]; then
        wanted+=(base-devel git curl clang pkgconf wayland-protocols)
        command -v cargo >/dev/null 2>&1 || command -v rustup >/dev/null 2>&1 || wanted+=(rustup)
    fi

    # Only what's missing: `pacman -T` prints the ones not installed.
    local missing=()
    mapfile -t missing < <(pacman -T "${wanted[@]}" || true)
    if [[ ${#missing[@]} -eq 0 ]]; then
        log "Build and runtime packages already installed"
        return 0
    fi

    need_cmd sudo
    open_tty
    local tty_args=(--noconfirm)
    [[ "$HAVE_TTY" == "1" ]] && tty_args=(--confirm)

    # Arch doesn't support partial upgrades. When everything installed matches the package list
    # (`pacman -Qu` prints nothing), adding packages from that same list isn't one, so the
    # system is only upgraded when updates are already pending.
    if [[ "${LAUNCH_NO_UPGRADE:-0}" == "1" || -z "$(pacman -Qu 2>/dev/null)" ]]; then
        log "Installing ${missing[*]} (pacman -S: no system upgrade)"
        if sudo pacman -S --needed "${tty_args[@]}" "${missing[@]}" <&3; then
            exec 3<&-
            return 0
        fi
        exec 3<&-
        die "pacman couldn't install: ${missing[*]}
If it reported 404, your package list is out of date: run
  sudo pacman -Syu
and run this installer again."
    fi
    log "Installing ${missing[*]} (pacman -Syu: upgrades the system first, updates are pending)"
    if ! sudo pacman -Syu --needed "${tty_args[@]}" "${missing[@]}" <&3; then
        exec 3<&-
        die "pacman couldn't install: ${missing[*]}
If it reported 404, refresh /etc/pacman.d/mirrorlist and run this installer again."
    fi
    exec 3<&-
}

# Launch draws with Vulkan; `mesa` and the loader don't include a driver on Arch, and which one
# is right depends on the GPU, so say so instead of guessing.
check_vulkan_driver() {
    [[ "$DISTRO" == "pacman" ]] || return 0
    pacman -T vulkan-driver >/dev/null 2>&1 && return 0
    log "Note: no Vulkan driver is installed. Install the one for your GPU:
    vulkan-radeon (AMD), vulkan-intel (Intel) or nvidia-utils (NVIDIA)"
}

apt_installed() {
    [[ "$(dpkg-query -W -f='${Status}' "$1" 2>/dev/null)" == "install ok installed" ]]
}

install_deps_apt() {
    need_cmd sudo
    need_cmd apt-get
    need_cmd dpkg-query
    # build-essential/clang/pkg-config/libssl-dev/wayland-protocols: Rust + native-tls +
    # wl-clipboard-rs. libwayland-dev/libxkbcommon-dev/mesa/libvulkan1/libfontconfig-dev:
    # Rune. xdg-desktop-portal-gnome/-gtk: shortcuts, file chooser, OpenURI (links).
    # pipewire-pulse: sound over the PulseAudio protocol.
    local wanted=(
        ca-certificates libssl3t64 libwayland-client0 libxkbcommon0 libfontconfig1 libdbus-1-3
        libvulkan1 mesa-vulkan-drivers libegl1
        xdg-desktop-portal xdg-desktop-portal-gtk
        pipewire-pulse
    )
    if is_gnome; then
        wanted+=(xdg-desktop-portal-gnome)
    fi
    # The pinned toolchain needs rustup; Debian's own rustc is too old to build it. Ubuntu
    # 24.04+ and Debian 13+ package rustup; on older releases it comes from rustup.rs.
    if [[ -z "$PREBUILT_DIR" ]]; then
        wanted+=(
            build-essential git curl clang pkg-config libssl-dev wayland-protocols
            libwayland-dev libxkbcommon-dev libfontconfig-dev libdbus-1-dev
        )
    fi
    if [[ -z "$PREBUILT_DIR" ]] && ! command -v rustup >/dev/null 2>&1; then
        if apt-cache show rustup >/dev/null 2>&1; then
            wanted+=(rustup)
        else
            die "this release has no rustup package. Install it from https://rustup.rs, then run
this installer again."
        fi
    fi

    local missing=() pkg
    for pkg in "${wanted[@]}"; do
        apt_installed "$pkg" || missing+=("$pkg")
    done
    if [[ ${#missing[@]} -eq 0 ]]; then
        log "Build and runtime packages already installed"
        return 0
    fi

    open_tty
    local yes=(-y)
    [[ "$HAVE_TTY" == "1" ]] && yes=()
    log "Installing ${missing[*]} (apt-get update, then install)"
    if ! sudo apt-get update <&3 \
        || ! sudo apt-get install "${yes[@]}" --no-install-recommends "${missing[@]}" <&3; then
        exec 3<&-
        die "apt-get failed; fix the error above and run this installer again."
    fi
    exec 3<&-
}

ensure_rust() {
    if ! command -v rustup >/dev/null 2>&1; then
        # Arch may use the `rust` package; only the pinned toolchain needs rustup.
        command -v cargo >/dev/null 2>&1 && return 0
        die "rustup not found after package install"
    fi
    if ! command -v cargo >/dev/null 2>&1; then
        log "Initialising rustup (stable)"
        rustup default stable
    fi
}

# A release tarball has the repo's layout with a prebuilt `launch` at the top.
detect_prebuilt() {
    [[ -z "${LAUNCH_SRC:-}" ]] || return 0
    local root
    root="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")/../.." 2>/dev/null && pwd || true)"
    if [[ -n "$root" && -f "$root/launch" && -x "$root/launch" && ! -f "$root/Cargo.toml" ]]; then
        PREBUILT_DIR="$root"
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

build() {
    need_cmd cargo
    log "Building launch (release)"
    (
        cd "$SRC"
        # Toolchain comes from rust-toolchain.toml.
        cargo build --release -p launch-app
    )
    BIN="${CARGO_TARGET_DIR:-$SRC/target}/release/launch"
    [[ -x "$BIN" ]] || die "build produced no binary at $BIN"
}

# Installs $BIN and the desktop files from $SRC.
install_files() {
    mkdir -p "$BIN_DIR" "$APP_DIR" "$ICON_512" "$ICON_SCALABLE" "$SHARE_LAUNCH"
    install -m 755 "$BIN" "$BIN_DIR/launch"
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
        # `launch` as a command (after `exec,` or `exec-once =`) becomes the full path.
        sed -i -E "s#(exec, |exec-once = )launch#\\1$LAUNCH_CMD#" \
            "$SHARE_LAUNCH/hyprland-binds.example.conf"
    fi
    if [[ -f "$SRC/packaging/linux/hyprland.example.lua" ]]; then
        install -m 644 "$SRC/packaging/linux/hyprland.example.lua" \
            "$SHARE_LAUNCH/hyprland.example.lua"
        sed -i "s|^local launch = .*|local launch = \"$LAUNCH_CMD\"|" \
            "$SHARE_LAUNCH/hyprland.example.lua"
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

# GNOME: start Launch on login (XDG autostart) and give it keyboard shortcuts. GNOME 48+ has
# the GlobalShortcuts portal, so Launch asks for its own shortcuts on first start; older GNOME
# gets custom shortcuts that run `launch --toggle` and friends.
DESKTOP_NOTES=()
setup_gnome() {
    [[ "${LAUNCH_NO_DESKTOP_SETUP:-0}" == "1" ]] && return 0

    local autostart="${XDG_CONFIG_HOME:-$HOME/.config}/autostart"
    mkdir -p "$autostart"
    install -m 644 "$APP_DIR/dev.launch.app.desktop" "$autostart/dev.launch.app.desktop"
    DESKTOP_NOTES+=("Starts on login: $autostart/dev.launch.app.desktop")

    command -v gsettings >/dev/null 2>&1 || return 0
    local major
    major="$(gnome-shell --version 2>/dev/null | grep -oE '[0-9]+' | head -1 || true)"
    major="${major:-0}"

    # Alt+Space opens GNOME's window menu, which takes the key before any app shortcut.
    local wm_schema=org.gnome.desktop.wm.keybindings
    if [[ "$(gsettings get "$wm_schema" activate-window-menu 2>/dev/null)" == *"<Alt>space"* ]]; then
        open_tty
        local answer="n"
        if [[ "$HAVE_TTY" == "1" ]]; then
            printf "Alt+Space opens GNOME's window menu. Free it for Launch? [Y/n] " >&2
            read -r answer <&3 || answer="n"
            [[ -z "$answer" ]] && answer="y"
        fi
        exec 3<&-
        if [[ "$answer" == [yY]* ]]; then
            gsettings set "$wm_schema" activate-window-menu "[]"
            DESKTOP_NOTES+=("Freed Alt+Space from GNOME's window menu (undo: gsettings reset $wm_schema activate-window-menu)")
        else
            DESKTOP_NOTES+=("Alt+Space still opens GNOME's window menu. To free it: gsettings set $wm_schema activate-window-menu \"[]\"")
        fi
    fi

    if (( major >= 48 )); then
        DESKTOP_NOTES+=("GNOME $major asks once to allow Launch's shortcuts (Alt+Space …) when it first starts.")
        return 0
    fi
    add_gnome_shortcut launch-toggle "Launch" "$LAUNCH_CMD --toggle" "<Alt>space"
    add_gnome_shortcut launch-clipboard "Launch clipboard" "$LAUNCH_CMD --clipboard" "<Alt><Shift>v"
    add_gnome_shortcut launch-snippets "Launch snippets" "$LAUNCH_CMD --snippets" "<Alt><Shift>s"
    DESKTOP_NOTES+=("Added GNOME shortcuts: Alt+Space, Alt+Shift+V, Alt+Shift+S (Settings → Keyboard → Custom Shortcuts)")
}

# Adds (or updates) one GNOME custom shortcut under a fixed path, so running the installer
# again doesn't duplicate it.
add_gnome_shortcut() {
    local id="$1" name="$2" command="$3" binding="$4"
    local schema=org.gnome.settings-daemon.plugins.media-keys
    local path="/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/$id/"
    local list
    list="$(gsettings get "$schema" custom-keybindings)"
    if [[ "$list" != *"'$path'"* ]]; then
        if [[ "$list" == "@as []" || "$list" == "[]" ]]; then
            list="['$path']"
        else
            list="${list%]}, '$path']"
        fi
        gsettings set "$schema" custom-keybindings "$list"
    fi
    gsettings set "$schema.custom-keybinding:$path" name "$name"
    gsettings set "$schema.custom-keybinding:$path" command "$command"
    gsettings set "$schema.custom-keybinding:$path" binding "$binding"
}

print_gnome_hint() {
    cat <<EOF

Installed:
  binary:  $BIN_DIR/launch
  desktop: $APP_DIR/dev.launch.app.desktop
  data:    \${XDG_DATA_HOME:-\$HOME/.local/share}/launch

EOF
    local note
    for note in "${DESKTOP_NOTES[@]}"; do
        printf '  • %s\n' "$note"
    done
    cat <<EOF

On GNOME, apps start through your session's systemd and links open through the desktop
portal. Clipboard history saves what's on the clipboard each time Launch opens (GNOME
doesn't share each copy), and pasting copies the item for you to paste with Ctrl+V.

Start it now:  $LAUNCH_CMD &
Then press Alt+Space.
EOF
    if [[ -n "$PATH_NOTE" ]]; then
        printf '\nPATH: %s\n' "$PATH_NOTE"
    fi
}

# The config to add, in the syntax this Hyprland reads (Lua from 0.57 on).
hypr_config_hint() {
    local hypr="${XDG_CONFIG_HOME:-$HOME/.config}/hypr"
    if [[ ! -f "$hypr/hyprland.lua" && -f "$hypr/hyprland.conf" ]]; then
        cat <<EOF
Add the key binds, autostart and window rules to $hypr/hyprland.conf:

$(sed 's/^/  /' "$SHARE_LAUNCH/hyprland-binds.example.conf")
EOF
        return 0
    fi
    cat <<EOF
Add this line to $hypr/hyprland.lua for the key binds, autostart and window rule:

  dofile("$SHARE_LAUNCH/hyprland.example.lua")

Or copy what you want from that file:

$(sed 's/^/  /' "$SHARE_LAUNCH/hyprland.example.lua")
EOF
}

print_hypr_hint() {
    cat <<EOF

Installed:
  binary:  $BIN_DIR/launch
  desktop: $APP_DIR/dev.launch.app.desktop
  config:  $SHARE_LAUNCH/hyprland.example.lua (Hyprland 0.57+)
           $SHARE_LAUNCH/hyprland-binds.example.conf (older)
  data:    \${XDG_DATA_HOME:-\$HOME/.local/share}/launch

$(hypr_config_hint)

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
    detect_distro || die "this installer supports Arch and Debian/Ubuntu (and their derivatives)"
    detect_prebuilt
    find_cargo
    install_deps
    check_vulkan_driver
    if [[ -n "$PREBUILT_DIR" ]]; then
        log "Using the prebuilt binary in $PREBUILT_DIR"
        SRC="$PREBUILT_DIR"
        BIN="$SRC/launch"
    else
        ensure_rust
        resolve_src
        build
    fi
    install_files
    ensure_on_path
    if is_gnome; then
        setup_gnome
        print_gnome_hint
    else
        print_hypr_hint
    fi
    log "Done"
}

main "$@"
