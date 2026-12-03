#!/usr/bin/env bash
set -euo pipefail

rook_dir=${ROOK_HOME:-"$HOME/.rook"}
source_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
target_dir=${CARGO_TARGET_DIR:-"$source_dir/target"}
[[ "$target_dir" = /* ]] || target_dir="$PWD/$target_dir"
mode=${1:-}
case "$mode" in
    --help|-h) printf 'Usage: bash install.sh [--no-shell]\n'; exit 0 ;;
    --no-shell|"") ;;
    *) printf 'Unknown option: %s\n' "$mode" >&2; exit 2 ;;
esac

if [[ "$(uname -s)" != Linux ]]; then
    printf 'Rook currently supports Linux.\n' >&2
    exit 1
fi
if ! command -v cargo >/dev/null; then
    printf 'Rust and Cargo are required to build Rook. Install them from https://rustup.rs.\n' >&2
    exit 1
fi

cargo build --locked --release --manifest-path "$source_dir/Cargo.toml" --target-dir "$target_dir"
umask 077
mkdir -p -- "$rook_dir"
stage=$(mktemp -d "$rook_dir/.install.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
install -m 700 -- "$target_dir/release/rook" "$stage/rook"
install -m 600 -- "$source_dir/.rook/rook.sh" "$stage/rook.sh"
mv -fT -- "$stage/rook" "$rook_dir/rook"
mv -fT -- "$stage/rook.sh" "$rook_dir/rook.sh"

# Create a config only if one does not already exist, including during upgrades.
if [[ ! -e "$rook_dir/config.json" && ! -L "$rook_dir/config.json" ]]; then
    install -m 600 -- "$source_dir/.rook/config.json" "$stage/config.json"
    ln -- "$stage/config.json" "$rook_dir/config.json"
fi

if [[ "$mode" != --no-shell ]]; then
    for rc in "$HOME/.bashrc" "$HOME/.zshrc"; do
        if [[ -f "$rc" ]] && ! grep -Eq '^# >>> Rook >>>$|^[^#]*[.]rook/rook[.]sh' "$rc"; then
            # The shell variables are expanded when the user opens their shell.
            # shellcheck disable=SC2016
            printf '\n# >>> Rook >>>\n[ -r "${ROOK_HOME:-$HOME/.rook}/rook.sh" ] && . "${ROOK_HOME:-$HOME/.rook}/rook.sh"\n# <<< Rook <<<\n' >> "$rc"
        fi
    done
fi

printf 'Rook installed. Restart your shell or source the integration script.\n'
printf '  source "%s/rook.sh"\n  rook doctor\n' "$rook_dir"
printf 'Nothing has been scanned or captured. Use rook on to opt in.\n'
