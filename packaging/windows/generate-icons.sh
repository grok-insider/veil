#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SRC_ICON="$ROOT/packaging/windows/assets/veil-icon.svg"
SRC_WIDE="$ROOT/packaging/windows/assets/veil-wide.svg"
MSIX_ASSETS="$ROOT/packaging/windows/msix/Assets"
WIN_RES="$ROOT/crates/veil/assets/windows"

mkdir -p "$MSIX_ASSETS" "$WIN_RES"

# Render high-res master PNG first (2x supersampled) for crisp downscaling.
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

magick -background none -density 384 "$SRC_ICON" -resize 512x512 PNG32:"$TMP_DIR/master-512.png"
magick -background none -density 384 "$SRC_WIDE" -resize 620x300 PNG32:"$TMP_DIR/wide-620.png"

# Multi-resolution Windows .ico embedded into veil.exe
magick "$TMP_DIR/master-512.png" \
  -define icon:auto-resize=256,128,64,48,32,24,16 \
  "$WIN_RES/veil.ico"

# Standard MSIX visual assets
magick "$TMP_DIR/master-512.png" -resize 50x50   PNG32:"$MSIX_ASSETS/StoreLogo.png"
magick "$TMP_DIR/master-512.png" -resize 44x44   PNG32:"$MSIX_ASSETS/Square44x44Logo.png"
magick "$TMP_DIR/master-512.png" -resize 150x150 PNG32:"$MSIX_ASSETS/Square150x150Logo.png"
magick "$TMP_DIR/wide-620.png"   -resize 310x150 PNG32:"$MSIX_ASSETS/Wide310x150Logo.png"

# Windows 11 taskbar / Start list targetsize + unplated variants
for sz in 16 24 32 48 256; do
  magick "$TMP_DIR/master-512.png" -resize "${sz}x${sz}" PNG32:"$MSIX_ASSETS/Square44x44Logo.targetsize-${sz}.png"
  cp "$MSIX_ASSETS/Square44x44Logo.targetsize-${sz}.png" \
     "$MSIX_ASSETS/Square44x44Logo.targetsize-${sz}_altform-unplated.png"
done

echo "Generated $WIN_RES/veil.ico and $(ls -1 "$MSIX_ASSETS" | wc -l) MSIX PNG assets in $MSIX_ASSETS"
