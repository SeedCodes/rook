#!/usr/bin/env bash
set -euo pipefail

binary=$(realpath "${1:?pass the built rook binary}")
repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
sandbox=$(mktemp -d)
trap 'rm -rf -- "$sandbox"' EXIT

test_shell() {
    local shell=$1 log="$sandbox/$1.log" home="$sandbox/$1"
    shift
    mkdir -p "$home/.rook"
    ln -s "$binary" "$home/.rook/rook"
    cp "$repo/.rook/rook.sh" "$home/.rook/rook.sh"
    HOME="$home" TERM=dumb HISTFILE=/dev/null "$shell" "$@" -i >"$log" 2>&1 <<'INPUT'
source "$HOME/.rook/rook.sh"
rook status
echo not-captured-before-on
rook on
cd /tmp
false
printf '%s\n' 'quoted | command'
rook history
rook query "what i did previously"
rook off
echo not-captured-after-off
rook status
exit
INPUT
    grep -Eq 'Capture +on|Rook capture is on' "$log"
    grep -Eq 'exit 1 [|] false$' "$log"
    grep -Eq 'exit 0 [|] printf .*quoted [|] command' "$log"
    if grep -Eq 'exit 0 [|] echo not-captured' "$log"; then
        printf '%s\n' "$shell captured commands while disabled" >&2
        exit 1
    fi
    grep -Eq 'Capture +off' "$log"
    grep -Fq "Directory after: /tmp" "$log"
    grep -Fq "exit 0 | cd /tmp" "$log"
    grep -Fq "does not include command output" "$log"
    echo "$shell shell smoke test passed"
}

test_shell bash --noprofile --norc
if command -v zsh >/dev/null; then
    test_shell zsh -f
fi
