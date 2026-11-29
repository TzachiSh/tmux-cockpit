#!/usr/bin/env bash
# Sourced, never run. The required cockpit-tui (#199): where it is, how old it
# may be. Builtins only, like vnum.sh: install.sh's fail rows use it.

TUI_MIN=0.6.0
# shellcheck disable=SC2034  # read by tui-fetch: the release it installs is the floor
TUI_TAG=cockpit-tui-v$TUI_MIN
# Absolute or the plugin's own: a bare name is relative to whatever cwd the
# caller has, and tui-fetch would take it for its own directory (#243).
case ${COCKPIT_TUI_BIN:-} in
    /*) ;;
    *) COCKPIT_TUI_BIN=$(cd -P "${BASH_SOURCE[0]%/*}/../.." && pwd)/bin/cockpit-tui ;;
esac
# shellcheck source=vnum.sh
. "${BASH_SOURCE[0]%/*}/vnum.sh" || return 1

# Prints the version it found. 1: missing or will not run; 2: below TUI_MIN.
tui_check() {
    local v
    v=$("$COCKPIT_TUI_BIN" --version 2>/dev/null); v=${v##* }; v=${v#v}
    [ -n "$v" ] || return 1
    printf '%s\n' "$v"
    [ "$(vnum "$v")" -ge "$(vnum "$TUI_MIN")" ] || return 2
}

# The hook ABI the scripts call cockpit-tui's `hook` with (epic #1618). tui/src/hook.rs's ABI
# holds the same number, and a run.sh row pins the two. A binary with no `hook`, or with another
# number, refuses every hook verb the scripts move to it.
HOOK_ABI=1
# hook_abi_ok: 0 when the binary answers `hook --abi` with HOOK_ABI.
hook_abi_ok() {
    [ "$("$COCKPIT_TUI_BIN" hook --abi 2>/dev/null)" = "$HOOK_ABI" ]
}

# A cockpit-tui older than the plugin exits 2 and says "unknown screen <name>"
# on stderr (tui/src/main.rs), or "pick: unknown argument <flag>" when the screen
# is old but the flag is new (tui/src/pick.rs). Exit 2 alone is not enough: pick also exits 2
# when stdout is gone. Wrappers capture stderr to a file, replay it, then ask here.
# shellcheck disable=SC2034  # read by cockpit.tmux, cockpit-msg, tm, tmux-branch and tmux-open-path
TUI_STALE_MSG="cockpit-tui is older than the plugin: run make tui, or scripts/tui-fetch (prefix U does it only with @cockpit_tui_fetch on)"
# tui_stale RC ERRFILE: 0 when RC is 2 and ERRFILE has the unknown-screen line.
tui_stale() {
    local l
    [ "${1:-}" = 2 ] && [ -r "${2:-}" ] || return 1
    while IFS= read -r l || [ -n "$l" ]; do
        case $l in
            "cockpit-tui: unknown screen "*|"cockpit-tui: pick: unknown argument "*) return 0 ;;
        esac
    done < "$2"
    return 1
}
