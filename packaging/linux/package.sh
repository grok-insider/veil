#!/usr/bin/env bash
# package.sh PROGRAM OUT : pack a built `veil` as .tar.gz, .deb and .rpm, and write the PKGBUILD that
# makes the package for Arch out of the first. Needs nfpm and objdump.
set -euo pipefail

program=$(realpath "$1")
mkdir -p "$2"
out=$(realpath "$2")
here=$(realpath "$(dirname "$0")")
repo=$(realpath "$here/../..")

VEIL_VERSION=$("$program" --version | cut -d' ' -f2)
# The newest glibc it asks for is the oldest it runs with.
VEIL_GLIBC=$(objdump -T "$program" | grep -o 'GLIBC_[0-9.]*' | sort -V | tail -1 | cut -d_ -f2)
export VEIL_VERSION VEIL_GLIBC

name=veil-v$VEIL_VERSION-linux-x86_64
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
put() { install -Dm"$1" "$2" "$work/$name/usr/$3"; }
put 755 "$program" bin/veil
put 644 "$here/dev.fabrials.veil.desktop" share/applications/dev.fabrials.veil.desktop
put 644 "$here/veil.service" lib/systemd/user/veil.service
put 644 "$repo/packaging/windows/msix/Assets/Square44x44Logo.targetsize-256.png" \
  share/icons/hicolor/256x256/apps/dev.fabrials.veil.png
put 644 "$repo/packaging/windows/assets/veil-icon.svg" \
  share/icons/hicolor/scalable/apps/dev.fabrials.veil.svg
put 644 "$repo/config.example.toml" share/doc/veil/config.example.toml
put 644 "$repo/LICENSE" share/licenses/veil/LICENSE

tar -C "$work" --owner=0 --group=0 --sort=name -czf "$out/$name.tar.gz" "$name"
for format in deb rpm; do
  (cd "$work/$name" && nfpm package -f "$here/nfpm.yaml" -p "$format" -t "$out/$name.$format")
done
checksum=$(sha256sum "$out/$name.tar.gz" | cut -d' ' -f1)
sed "s/@VERSION@/$VEIL_VERSION/; s/@SHA256@/$checksum/" "$here/PKGBUILD.in" >"$out/PKGBUILD"
