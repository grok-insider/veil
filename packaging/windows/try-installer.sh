#!/usr/bin/env bash
# try-installer.sh SETUP.exe : in Git Bash, install Veil, update it twice and remove it, all without
# questions. For a Windows that is nobody's, since it ends with no Veil.
set -euo pipefail

setup=$1
quietly=(/VERYSILENT /SUPPRESSMSGBOXES)
# Git Bash takes these for paths.
export MSYS_NO_PATHCONV=1
folder=$(cygpath -u "$LOCALAPPDATA")/Programs/Veil
menu=$(cygpath -u "$APPDATA")/Microsoft/Windows/Start\ Menu/Programs/Veil.lnk

runs() { "$folder/veil.exe" status >/dev/null 2>&1; }
starts_with_windows() {
  reg query 'HKCU\Software\Microsoft\Windows\CurrentVersion\Run' /v dev.fabrials.veil >/dev/null 2>&1
}
is_gone() { [ ! -e "$folder" ] && [ ! -e "$menu" ] && ! starts_with_windows; }
soon() {
  for _ in $(seq 50); do
    if "$@"; then return; fi
    sleep 0.2
  done
  echo "This did not happen: $*" >&2
  exit 1
}

if ! is_gone; then
  echo "There is a Veil here already" >&2
  exit 1
fi

echo "Installing it"
"$setup" "${quietly[@]}"
"$folder/veil.exe" --version
[ -e "$menu" ]
soon runs
soon starts_with_windows

echo "Updating it while it runs"
"$setup" "${quietly[@]}"
soon runs
soon starts_with_windows

echo "Updating it while it does not run and is not to start"
"$folder/veil.exe" setup --uninstall
"$setup" "${quietly[@]}"
sleep 2
if runs || starts_with_windows; then
  echo "The update started it" >&2
  exit 1
fi

echo "Removing it while it runs"
"$folder/veil.exe" setup
soon runs
"$folder/unins000.exe" "${quietly[@]}"
soon is_gone
echo "Veil came, stayed as it was told and left."
