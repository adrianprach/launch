#!/usr/bin/env bash
# Builds an Arch Linux ARM + Hyprland disk image for UTM (QEMU, aarch64, UEFI).
# Runs pacstrap natively in a privileged arm64 Docker container; no Linux host needed.
#
#   scripts/linux/build-vm-image.sh            # -> target/linux-vm/arch-hypr.qcow2 + ssh key
#
# The image: GPT (512 MiB ESP with systemd-boot + kernel, ext4 root), user `dev` (password `dev`,
# passwordless sudo), sshd + qemu-guest-agent, DHCP on all ethernet, tty1 autologin that starts
# Hyprland. The repo's hyprland.lua is installed as dev's config.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
out="$repo/target/linux-vm"
mkdir -p "$out"
[ -f "$out/id_ed25519" ] || ssh-keygen -q -t ed25519 -N '' -C launch-vm -f "$out/id_ed25519"

docker run --rm --privileged \
    -v "$out:/out" -v "$here:/cfg:ro" \
    menci/archlinuxarm:latest bash -euo pipefail -c '
sed -i "/^\[options\]/a DisableSandbox" /etc/pacman.conf
pacman-key --init >/dev/null && pacman-key --populate archlinuxarm >/dev/null
pacman -Sy --noconfirm --needed arch-install-scripts dosfstools e2fsprogs qemu-img util-linux >/dev/null

img=/out/arch-hypr.raw
rm -f "$img"; truncate -s 24G "$img"
sfdisk -q "$img" <<EOF
label: gpt
size=512MiB, type=uefi, name=esp
type=linux, name=root
EOF
loop=$(losetup -fP --show "$img")
trap "umount -R /mnt/root 2>/dev/null; losetup -d $loop 2>/dev/null; true" EXIT
# Docker Desktop does not always create partition nodes; make them from sysfs if missing.
for p in 1 2; do
    [ -b "${loop}p$p" ] || mknod "${loop}p$p" b $(cat /sys/block/$(basename $loop)/$(basename $loop)p$p/dev | tr : " ")
done
mkfs.fat -F32 -n ESP "${loop}p1" >/dev/null
mkfs.ext4 -q -L root "${loop}p2"
mnt=/mnt/root
mkdir -p $mnt && mount "${loop}p2" $mnt
mkdir -p $mnt/boot && mount "${loop}p1" $mnt/boot

cp /etc/pacman.conf /tmp/pacman.conf
pacstrap -C /tmp/pacman.conf -K $mnt \
    base archlinuxarm-keyring linux-aarch64 sudo openssh qemu-guest-agent \
    hyprland xdg-desktop-portal xdg-desktop-portal-hyprland \
    mesa vulkan-swrast vulkan-icd-loader libxkbcommon \
    grim wl-clipboard foot dbus rsync adwaita-cursors xdg-desktop-portal-gtk fontconfig ttf-dejavu noto-fonts \
    base-devel git clang openssl pkgconf rustup >/dev/null
cp /tmp/pacman.conf $mnt/etc/pacman.conf

root_uuid=$(blkid -s PARTUUID -o value "${loop}p2")
cat > $mnt/etc/fstab <<EOF
PARTUUID=$root_uuid / ext4 rw,relatime 0 1
LABEL=ESP /boot vfat rw,relatime,fmask=0077,dmask=0077 0 2
EOF

arch-chroot $mnt bash -euo pipefail -c "
pacman-key --populate archlinuxarm >/dev/null 2>&1
echo launch-arch > /etc/hostname
ln -sf /usr/share/zoneinfo/UTC /etc/localtime
echo en_US.UTF-8 UTF-8 > /etc/locale.gen && locale-gen >/dev/null && echo LANG=en_US.UTF-8 > /etc/locale.conf
sed -i \"s/^MODULES=.*/MODULES=(virtio_pci virtio_blk virtio_net virtio_gpu)/\" /etc/mkinitcpio.conf
mkinitcpio -P >/dev/null 2>&1 || true
bootctl --esp-path=/boot install >/dev/null 2>&1 || bootctl --esp-path=/boot --no-variables install
mkdir -p /boot/loader/entries
printf \"default arch.conf\ntimeout 1\n\" > /boot/loader/loader.conf
printf \"title Arch Linux ARM\nlinux /Image\ninitrd /initramfs-linux.img\noptions root=PARTUUID=$root_uuid rw quiet\n\" > /boot/loader/entries/arch.conf
printf \"[Match]\nName=en* eth*\n[Network]\nDHCP=yes\n\" > /etc/systemd/network/20-wired.network
systemctl enable systemd-networkd systemd-resolved sshd qemu-guest-agent >/dev/null 2>&1
useradd -m -G wheel,video,input,render -s /bin/bash dev
echo dev:dev | chpasswd
echo \"dev ALL=(ALL) NOPASSWD: ALL\" > /etc/sudoers.d/dev
mkdir -p /etc/systemd/system/getty@tty1.service.d
printf \"[Service]\nExecStart=\nExecStart=-/sbin/agetty --autologin dev --noclear %%I \\\$TERM\n\" > /etc/systemd/system/getty@tty1.service.d/autologin.conf
"
ln -sf /run/systemd/resolve/stub-resolv.conf $mnt/etc/resolv.conf
install -d -o 1000 -g 1000 -m 700 $mnt/home/dev/.ssh $mnt/home/dev/.config $mnt/home/dev/.config/hypr
install -o 1000 -g 1000 -m 600 /out/id_ed25519.pub $mnt/home/dev/.ssh/authorized_keys
install -o 1000 -g 1000 -m 644 /cfg/hyprland.lua $mnt/home/dev/.config/hypr/hyprland.lua
cat > $mnt/home/dev/.bash_profile <<'"'"'EOF'"'"'
[[ -f ~/.bashrc ]] && . ~/.bashrc
export LAUNCH_DATA_DIR=/tmp/launch-data
if [ -z "${WAYLAND_DISPLAY:-}" ] && [ "$(tty)" = /dev/tty1 ]; then
    exec start-hyprland > /tmp/hyprland-session.log 2>&1
fi
EOF
chown 1000:1000 $mnt/home/dev/.bash_profile

gpgconf --homedir $mnt/etc/pacman.d/gnupg --kill all 2>/dev/null || true
for pid in $(ls /proc | grep -E "^[0-9]+$"); do
    [ "$(readlink /proc/$pid/root 2>/dev/null)" = "$mnt" ] && kill "$pid" 2>/dev/null || true
done
sync; sleep 1
umount -R $mnt
losetup -d "$loop"
trap - EXIT
qemu-img convert -O qcow2 "$img" /out/arch-hypr.qcow2
rm -f "$img"
echo built /out/arch-hypr.qcow2
'
ls -lh "$out"
