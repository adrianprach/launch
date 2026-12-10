# Arch Linux ARM + Hyprland dev box for the Linux port (issue #5).
# Hyprland runs headless with software rendering (llvmpipe / lavapipe); grim takes screenshots.
# See scripts/linux/README.md.
FROM menci/archlinuxarm:latest

# pacman's Landlock download sandbox can't be applied inside Docker.
RUN sed -i '/^\[options\]/a DisableSandbox' /etc/pacman.conf \
 && pacman-key --init && pacman-key --populate archlinuxarm \
 && pacman -Syu --noconfirm --needed \
      base-devel git clang openssl pkgconf \
      hyprland xdg-desktop-portal xdg-desktop-portal-hyprland \
      mesa vulkan-swrast vulkan-icd-loader libxkbcommon wayland \
      grim wl-clipboard wlr-randr foot dbus \
      fontconfig ttf-dejavu noto-fonts \
      rustup \
 && pacman -Scc --noconfirm

RUN useradd -m -G video,input -s /bin/bash dev \
 && echo 'dev ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/dev

USER dev
WORKDIR /home/dev
# Toolchain comes from the repo's rust-toolchain.toml on first cargo call; install stable now so
# rustup is ready.
RUN rustup default stable

ENV XDG_RUNTIME_DIR=/tmp/xdg \
    CARGO_TARGET_DIR=/home/dev/target \
    LAUNCH_DATA_DIR=/tmp/launch-data
COPY --chown=dev:dev hyprland.conf /home/dev/.config/hypr/hyprland.conf
COPY --chown=dev:dev start-hyprland.sh /usr/local/bin/start-hyprland
