#!/usr/bin/env bash
set -euo pipefail

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
sandbox=$(mktemp -d)
trap 'rm -rf -- "$sandbox"' EXIT
# Preserve the build tool's home before changing HOME for the installation.
export CARGO_HOME=${CARGO_HOME:-"$HOME/.cargo"} RUSTUP_HOME=${RUSTUP_HOME:-"$HOME/.rustup"}
export HOME="$sandbox"
unset ROOK_HOME
mkdir -p "$HOME/.rook"
printf 'export EXAMPLE=keep\n' > "$HOME/.bashrc"
: > "$HOME/.zshrc"
printf '{"model":"custom:latest"}\n' > "$HOME/.rook/config.json"
cp "$HOME/.rook/config.json" "$sandbox/original.json"

bash "$repo/install.sh" --no-shell
! grep -q '^# >>> Rook >>>$' "$HOME/.bashrc" || exit 1
bash "$repo/install.sh"
bash "$repo/install.sh"
[[ $(grep -c '^# >>> Rook >>>$' "$HOME/.bashrc") = 1 ]]
[[ $(grep -c '^# >>> Rook >>>$' "$HOME/.zshrc") = 1 ]]
[[ ! -e "$HOME/.rook/system.json" && ! -e "$HOME/.rook/sessions" ]]
cmp "$sandbox/original.json" "$HOME/.rook/config.json"
"$HOME/.rook/rook" status | grep 'custom:latest'

bash "$repo/uninstall.sh"
[[ ! -e "$HOME/.rook/rook" ]]
! grep -q '/rook.sh' "$HOME/.bashrc" || exit 1
! grep -q '/rook.sh' "$HOME/.zshrc" || exit 1
grep -qx 'export EXAMPLE=keep' "$HOME/.bashrc"
cmp "$sandbox/original.json" "$HOME/.rook/config.json"

bash "$repo/install.sh"
"$HOME/.rook/rook" scan
bash "$repo/uninstall.sh" --purge
[[ ! -e "$HOME/.rook/config.json" && ! -e "$HOME/.rook/system.json" ]]
printf 'Installer, upgrade, uninstall, and purge smoke test passed.\n'
