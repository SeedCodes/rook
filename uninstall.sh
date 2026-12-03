#!/usr/bin/env bash
set -euo pipefail
rook_dir=${ROOK_HOME:-"$HOME/.rook"}
case "${1:-}" in
    ""|--purge) ;;
    --help|-h) printf 'Usage: bash uninstall.sh [--purge]\n'; exit 0 ;;
    *) printf 'Unknown option: %s\n' "$1" >&2; exit 2 ;;
esac

if [[ "${1:-}" = --purge ]]; then
    if [[ -x "$rook_dir/rook" ]]; then
        ROOK_HOME="$rook_dir" "$rook_dir/rook" clear --yes
    else
        printf 'Reinstall Rook before using --purge so it can safely clear saved data.\n' >&2
        exit 1
    fi
    rm -f -- "$rook_dir/config.json" "$rook_dir/providers.json"
fi
rm -f -- "$rook_dir/rook" "$rook_dir/rook.sh"

for rc in "$HOME/.bashrc" "$HOME/.zshrc"; do
    if [[ -f "$rc" ]]; then
        # Remove our exact lines only, preserving unrelated shell configuration.
        # Match literal shell variables in startup files.
        # shellcheck disable=SC2016
        sed -i --follow-symlinks \
            -e '/^# >>> Rook >>>$/d' \
            -e '/^# <<< Rook <<<$/d' \
            -e '/^\[ -r "${ROOK_HOME:-\$HOME\/\.rook}\/rook\.sh" \] \&\& \. "${ROOK_HOME:-\$HOME\/\.rook}\/rook\.sh"$/d' \
            -e '/^# Rook — AI terminal copilot$/d' \
            -e '/^\[ -f ~\/\.rook\/rook\.sh \] \&\& source ~\/\.rook\/rook\.sh$/d' "$rc"
    fi
done

printf 'Rook uninstalled. Restart your terminals to drop loaded shell hooks.\n'
if [[ "${1:-}" != --purge ]]; then
    printf 'Config and saved data were kept. Use rook clear --yes before uninstalling to erase history.\n'
fi
