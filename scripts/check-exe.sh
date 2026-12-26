#!/usr/bin/env bash
# check-exe.sh FILE : is this veil.exe what a Windows program should be? No console window of its own,
# no runtime to install first, as much stack as on Linux, an icon, a manifest and a version. Works on
# Linux and on Windows.
set -euo pipefail

exe=$1
readobj=$(find "$(rustc --print sysroot)" -name 'llvm-readobj*' -print -quit)
[ -n "$readobj" ] || { echo "Run 'rustup component add llvm-tools' first" >&2; exit 1; }

headers=$("$readobj" --file-headers "$exe")
imports=$("$readobj" --coff-imports "$exe")
resources=$("$readobj" --coff-resources "$exe")

good=true
wrong() { echo "$exe $1" >&2; good=false; }
grep -q 'IMAGE_SUBSYSTEM_WINDOWS_GUI' <<<"$headers" || wrong 'opens a console window'
! grep -iE 'Name: (vcruntime|msvcp|ucrtbase|api-ms-win-crt)' <<<"$imports" || wrong 'needs the Visual C++ runtime'
grep -q 'SizeOfStackReserve: 8388608' <<<"$headers" || wrong 'has another stack than the 8 MB of Linux'
for kind in GROUP_ICON MANIFEST VERSIONINFO; do
  grep -q "Type: $kind" <<<"$resources" || wrong "has no $kind"
done
$good
