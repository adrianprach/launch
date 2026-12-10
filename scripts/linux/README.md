# Linux dev box (Arch Linux ARM + Hyprland)

For the Linux port (issue #5). Everything runs natively on Apple Silicon.

| File | What it is |
|---|---|
| `build-vm-image.sh` | Builds `target/linux-vm/arch-hypr.qcow2` (Arch Linux ARM, Hyprland 0.57+, mesa, sshd, qemu-guest-agent, rustup) with `pacstrap` in a privileged arm64 Docker container, plus an SSH key `target/linux-vm/id_ed25519`. |
| `vm.sh` | Drives the UTM VM: `start`, `stop`, `ip`, `ssh [cmd]` (runs inside the Hyprland session's env), `sync` (rsyncs the repo to `~/launch`), `shot [out.png]` (grim screenshot). |
| `hyprland.lua` | The VM's Hyprland config. Hyprland 0.57 reads Lua, not `hyprland.conf`. |
| `Dockerfile`, `start-hyprland.sh` | Arch ARM container for fast builds and tests. Hyprland itself can't start there: its backend needs a DRM render node, which Docker Desktop doesn't expose. |
| `../check-linux.sh` | Type-checks the workspace for Linux from macOS, no VM needed. |

## One-time setup

```bash
scripts/linux/build-vm-image.sh   # ~5 min, needs Docker running
```

Then create the VM in UTM (QEMU backend, aarch64, UEFI, 6 GB, `virtio-gpu-gl-pci` display, shared
network) with the qcow2 as its disk. This AppleScript does it:

```applescript
tell application "UTM"
  make new virtual machine with properties {backend:qemu, configuration:{name:"Launch Arch Hyprland", ¬
    architecture:"aarch64", memory:6144, cpu cores:6, hypervisor:true, uefi:true, ¬
    drives:{{removable:false, source:POSIX file "<repo>/target/linux-vm/arch-hypr.qcow2"}}, ¬
    network interfaces:{{hardware:"virtio-net-pci", mode:shared}}, ¬
    displays:{{hardware:"virtio-gpu-gl-pci"}}}}
end tell
```

The VM autologs in user `dev` (password `dev`) on tty1 and starts Hyprland. `Super+Return` opens a
terminal, `Alt+Space` (Option+Space on a Mac keyboard) runs `launch --toggle`, `Alt+Shift+V` `--clipboard`, `Alt+Shift+S` `--snippets` (`/usr/local/bin/launch` links to the dev build).

## Everyday loop

```bash
scripts/linux/vm.sh start
scripts/linux/vm.sh sync
scripts/linux/vm.sh ssh 'cd ~/launch && cargo build --release --features launch-app/tooling -p launch-app'
scripts/linux/vm.sh ssh 'cd ~/launch && ~/launch/target/release/launch &'
scripts/linux/vm.sh shot
```

`LAUNCH_DATA_DIR` is set to `/tmp/launch-data` in the VM session (data isolation rule).
