# shellcheck shell=bash
# Rook integration: source in interactive Bash or Zsh.
[ -n "${BASH_VERSION:-}${ZSH_VERSION:-}" ] || return 0
case $- in *i*) ;; *) return 0 ;; esac
[ "${_ROOK_SOURCED:-0}" != 1 ] || return 0
_ROOK_SOURCED=1
unset ROOK_SESSION ROOK_CAPTURE_ACTIVE

_rook_bin() {
    "${ROOK_HOME:-$HOME/.rook}/rook" "$@"
}

_rook_record() {
    local line=$1 code=$2
    case "$line" in
        ''|' '*|rook|rook\ *|rask\ *|\?\?\ *) return 0 ;;
    esac
    if ! _rook_bin capture --session "$ROOK_SESSION" --exit-code "$code" --cwd="$PWD" -- "$line"; then
        unset ROOK_CAPTURE_ACTIVE
        printf '%s\n' 'Rook capture disabled: could not save command history.' >&2
    fi
}

_rook_bash_precmd() {
    local code=$? row number
    if [ "${ROOK_CAPTURE_ACTIVE:-0}" = 1 ]; then
        row=$(HISTTIMEFORMAT='' builtin history 1)
        if [[ "$row" =~ ^[[:space:]]*([0-9]+)[[:space:]][[:space:]]*(.*)$ ]]; then
            number=${BASH_REMATCH[1]}
            if [ "$number" != "${_ROOK_HISTORY_NUMBER:-}" ]; then
                _ROOK_HISTORY_NUMBER=$number
                _rook_record "${BASH_REMATCH[2]}" "$code"
            fi
        fi
    fi
    return "$code"
}

# Zsh calls these hooks itself in the foreground shell.
# shellcheck disable=SC2317,SC2329
_rook_zsh_preexec() {
    _ROOK_LAST_COMMAND=$1
}

# shellcheck disable=SC2317,SC2329
_rook_zsh_precmd() {
    local code=$?
    if [ "${ROOK_CAPTURE_ACTIVE:-0}" = 1 ]; then
        _rook_record "${_ROOK_LAST_COMMAND:-}" "$code"
    fi
    _ROOK_LAST_COMMAND=''
    return 0
}

_rook_on() {
    if [ "${ROOK_CAPTURE_ACTIVE:-0}" = 1 ]; then
        printf '%s\n' 'Rook capture is already on in this shell.'
        return
    fi
    if [ -n "${BASH_VERSION:-}" ] && ! shopt -qo history; then
        printf '%s\n' 'Enable Bash history with set -o history before running rook on.' >&2
        return 1
    fi
    if [ "${_ROOK_HOOKS_READY:-0}" != 1 ]; then
        if [ -n "${ZSH_VERSION:-}" ]; then
            autoload -Uz add-zsh-hook
            add-zsh-hook preexec _rook_zsh_preexec || return 1
            add-zsh-hook precmd _rook_zsh_precmd || return 1
        else
            # Accept existing scalar and indexed-array PROMPT_COMMAND forms.
            PROMPT_COMMAND=(_rook_bash_precmd "${PROMPT_COMMAND[@]}")
        fi
        _ROOK_HOOKS_READY=1
    fi
    ROOK_SESSION=${ROOK_SESSION:-"$$-${RANDOM}-${RANDOM}"}
    ROOK_CAPTURE_ACTIVE=1
    export ROOK_SESSION ROOK_CAPTURE_ACTIVE
    printf '%s\n' 'Rook capture is on: commands, exit codes and directories, not output. Use rook off before typing secrets.'
}

rook() {
    case "${1:-}" in
        on) _rook_on ;;
        off)
            unset ROOK_CAPTURE_ACTIVE
            printf '%s\n' 'Rook capture is off for this shell.'
            ;;
        "") _rook_bin ;;
        *) _rook_bin "$@" ;;
    esac
}

# A literal ? is a shell glob, so use this short function instead of overriding Enter.
rask() {
    _rook_bin query "$@"
}
