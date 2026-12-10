#!/usr/bin/env bash
# Starts a session D-Bus and headless Hyprland in the background, then waits for its socket.
set -euo pipefail
mkdir -p "$XDG_RUNTIME_DIR" "$LAUNCH_DATA_DIR"
chmod 700 "$XDG_RUNTIME_DIR"

if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
    eval "$(dbus-launch --sh-syntax)"
fi
echo "export DBUS_SESSION_BUS_ADDRESS='$DBUS_SESSION_BUS_ADDRESS'" > "$XDG_RUNTIME_DIR/env"

export AQ_BACKENDS=headless   # no DRM/GPU in the container
export LIBGL_ALWAYS_SOFTWARE=1
nohup Hyprland > "$XDG_RUNTIME_DIR/hyprland.log" 2>&1 &

for _ in $(seq 1 50); do
    sock=$(ls "$XDG_RUNTIME_DIR"/wayland-* 2>/dev/null | grep -v lock | head -1 || true)
    if [ -n "$sock" ]; then
        his=$(ls "$XDG_RUNTIME_DIR/hypr" 2>/dev/null | head -1)
        {
            echo "export WAYLAND_DISPLAY='$(basename "$sock")'"
            echo "export HYPRLAND_INSTANCE_SIGNATURE='$his'"
        } >> "$XDG_RUNTIME_DIR/env"
        echo "Hyprland up: $(basename "$sock") ($his). Source $XDG_RUNTIME_DIR/env"
        exit 0
    fi
    sleep 0.2
done
echo "Hyprland did not start; log:" >&2
cat "$XDG_RUNTIME_DIR/hyprland.log" >&2
exit 1
