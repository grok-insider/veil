#!/usr/bin/env bash
# try-install.sh DIR : install the package that DIR has for this distribution and see it work on a
# desktop that nobody sees. On Arch the package is made first and left in DIR. For a container.
set -euo pipefail

if [ "$(id -u)" = 0 ]; then
  dir=$(realpath "$1")
  # shellcheck source=/dev/null
  . /etc/os-release
  # With Sway as the desktop and Vulkan done by the processor.
  case $ID in
    debian | ubuntu)
      export DEBIAN_FRONTEND=noninteractive
      apt-get update
      apt-get install -y --no-install-recommends "$dir"/*.deb mesa-vulkan-drivers sway
      ;;
    fedora)
      dnf install -y --setopt=install_weak_deps=False "$dir"/*.rpm mesa-vulkan-drivers sway \
        util-linux
      ;;
    opensuse-tumbleweed)
      zypper --non-interactive refresh
      zypper --non-interactive install --no-recommends --allow-unsigned-rpm \
        "$dir"/*.rpm libvulkan_lvp sway util-linux
      ;;
    arch)
      pacman -Syu --noconfirm --needed sway vulkan-swrast
      build=$(mktemp -d)
      cp "$dir/PKGBUILD" "$dir"/*.tar.gz "$build"
      chown -R nobody "$build"
      (cd "$build" && runuser -u nobody -- env HOME="$build" PKGEXT=.pkg.tar.zst makepkg --nodeps)
      pacman -U --noconfirm "$build"/*.pkg.tar.zst
      cp "$build"/*.pkg.tar.zst "$dir/$(basename "$dir"/*.tar.gz .tar.gz).pkg.tar.zst"
      ;;
  esac
  # Sway does not start as root.
  exec runuser -u nobody -- "$0"
fi

HOME=$(mktemp -d)
XDG_RUNTIME_DIR=$(mktemp -d)
export HOME XDG_RUNTIME_DIR
# The driver for the graphics card of this PC, if it has one, is not in the container.
export VEIL_ALL_GPU_DRIVERS=1
veil --version
# As installed it may ask for a priority that a container does not give. A copy does not.
cp "$(command -v sway)" "$HOME/sway"
WLR_BACKENDS=headless WLR_RENDERER=pixman "$HOME/sway" --unsupported-gpu --config /dev/null &
trap 'kill %1' EXIT
export WAYLAND_DISPLAY=wayland-1

within_a_minute() {
  for _ in $(seq 300); do
    if "$@"; then return; fi
    sleep 0.2
  done
  echo "This did not happen: $*" >&2
  return 1
}
# The empty desktop makes a picture of a few kilobytes.
sees_its_window() { [ "$(veil capture --screen --output - | wc -c)" -gt 30000 ]; }

within_a_minute test -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY"
veil settings &
within_a_minute sees_its_window
echo "Veil opened its settings and took a picture of them."
