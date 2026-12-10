#!/usr/bin/env bash
# Drives the UTM "Launch Arch Hyprland" VM built by build-vm-image.sh.
#
#   scripts/linux/vm.sh start                 # boot the VM and wait for ssh
#   scripts/linux/vm.sh stop
#   scripts/linux/vm.sh ip
#   scripts/linux/vm.sh ssh [cmd...]          # runs inside the Hyprland session's env
#   scripts/linux/vm.sh sync                  # rsync the repo to ~/launch in the VM (no target/)
#   scripts/linux/vm.sh shot [out.png]        # grim screenshot of the Hyprland session
set -euo pipefail
repo="$(cd "$(dirname "$0")/../.." && pwd)"
vm_name="${LAUNCH_VM:-Launch Arch Hyprland}"
utmctl=/Applications/UTM.app/Contents/MacOS/utmctl
key="$repo/target/linux-vm/id_ed25519"
ssh_opts=(-i "$key" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=10)
# Environment of the tty1 Hyprland session (started by start-hyprland's watchdog), for commands
# that talk to the compositor; matched through its hyprland.lock (pid, then wayland socket).
session_env='export XDG_RUNTIME_DIR=/run/user/1000 LAUNCH_DATA_DIR=/tmp/launch-data;
hypr_pid=$(pgrep -o -f "Hyprland --watchdog-fd");
for d in $XDG_RUNTIME_DIR/hypr/*/; do
  if [ "$(head -1 $d/hyprland.lock 2>/dev/null)" = "$hypr_pid" ]; then
    export HYPRLAND_INSTANCE_SIGNATURE=$(basename $d) WAYLAND_DISPLAY=$(sed -n 2p $d/hyprland.lock);
  fi;
done;
export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus;
[ -f ~/.cargo/env ] && . ~/.cargo/env;'

vm_ip() { "$utmctl" ip-address "$vm_name" 2>/dev/null | grep -E '^[0-9]+\.' | head -1; }

cmd="${1:-ssh}"; shift || true
case "$cmd" in
    start)
        "$utmctl" start "$vm_name" 2>/dev/null || true
        for _ in $(seq 1 60); do
            ip=$(vm_ip) && [ -n "$ip" ] && ssh "${ssh_opts[@]}" "dev@$ip" true 2>/dev/null && { echo "$ip"; exit 0; }
            sleep 3
        done
        echo "VM did not come up" >&2; exit 1 ;;
    stop) "$utmctl" stop "$vm_name" ;;
    ip) vm_ip ;;
    ssh) exec ssh "${ssh_opts[@]}" "dev@$(vm_ip)" "$session_env ${*:-bash -l}" ;;
    sync)
        rsync -az --delete -e "ssh ${ssh_opts[*]}" \
            --exclude target/ --exclude .git/ "$repo/" "dev@$(vm_ip):launch/" ;;
    shot)
        out="${1:-$repo/target/linux-vm/shot.png}"
        ssh "${ssh_opts[@]}" "dev@$(vm_ip)" "$session_env grim -t png -" > "$out"
        echo "$out" ;;
    *) echo "usage: $0 start|stop|ip|ssh [cmd]|sync|shot [out.png]" >&2; exit 2 ;;
esac
