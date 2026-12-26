#!/usr/bin/env bash
# check-windows.sh : what can be checked of Windows from Linux. Clippy, the tests in Wine, and what
# kind of program veil.exe is. Overlays, toasts and pins cannot be seen in Wine.
#
# It downloads Microsoft's headers and libraries, whose licence you accept by running it:
# https://go.microsoft.com/fwlink/?LinkId=2086102
set -euo pipefail

cd "$(dirname "$0")/.."
command -v cargo-xwin >/dev/null || exec nix develop .#windows --command scripts/check-windows.sh

target=x86_64-pc-windows-msvc
# Not the compiler of the other shell, so not its folder either.
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$PWD/target}/windows
export XWIN_ACCEPT_LICENSE=1 XWIN_CACHE_DIR=${XWIN_CACHE_DIR:-$HOME/.cache/cargo-xwin}
rustup toolchain install
rustup target add "$target"
rustup component add llvm-tools

cargo xwin clippy --locked --workspace --all-targets --target "$target" -- -D warnings
# The linker would go on about the debug files that Microsoft's libraries come without.
export CARGO_BUILD_WARNINGS=allow
cargo xwin build --locked -p veil --target "$target"
scripts/check-exe.sh "$CARGO_TARGET_DIR/$target/debug/veil.exe"

# Wine gets a home, a screen and a clipboard of its own, so that no test reaches yours. All new,
# since it gives the same process numbers again, which the tests have in the names of their files.
wine=$CARGO_TARGET_DIR/wine
rm -rf "$wine"
mkdir -p "$wine/home" "$wine/run"
chmod 700 "$wine/run"
export CARGO_HOME=${CARGO_HOME:-$HOME/.cargo} RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}
export HOME=$wine/home XDG_RUNTIME_DIR=$wine/run WINEPREFIX=$wine/prefix WINEDEBUG=-all
export WINEDLLOVERRIDES='winemenubuilder.exe=d;mscoree=d;mshtml=d'
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER=wine
unset WAYLAND_DISPLAY
trap 'wineserver -k || true' EXIT
# A test that lacks a program fails instead of passing by. Wine has no curl, though.
export VEIL_REQUIRE_TOOLS=1
# One at a time, since Wine's DirectWrite does not bear several. The long one is as good on Linux.
xvfb-run --auto-servernum cargo xwin test --locked --workspace --target "$target" -- \
  --include-ignored --test-threads=1 --skip curl_does_what_it_is_told --skip for_long
