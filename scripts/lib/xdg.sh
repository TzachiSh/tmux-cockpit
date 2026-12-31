#!/usr/bin/env bash
# state_home: the state folder in REPLY, by the rule tui/src/store.rs's xdg_dir holds (#1508,
# #1588). XDG_STATE_HOME when it is an absolute path, else $HOME/.local/state when HOME is one.
# A relative or empty value is ignored, as the XDG spec says. With neither there is no state
# folder: 1, and each caller says NO_STATE_HOME. Sourced, never run. Builtins only, but for
# log_dir's mkdir and log_line's date, bash 3.2 safe.
# shellcheck disable=SC2034  # each caller says it
NO_STATE_HOME='it has no folder for its data. Set HOME to a full path, then restart tmux'
state_home() {                # -> REPLY
    REPLY=
    case ${XDG_STATE_HOME:-} in
        /*) REPLY=$XDG_STATE_HOME ;;
        *) case ${HOME:-} in /*) REPLY=$HOME/.local/state ;; *) return 1 ;; esac ;;
    esac
}

# cockpit-tui's log in REPLY (#1588, #2004): COCKPIT_LOG when it is set, else tui.log in the
# state folder. It spells the path alone, by expansion, and touches no file: a hook runs it before
# every verb, and a drive that does not answer must not hold a hook that writes nothing there
# (#2699). cockpit-tui makes the log's folder when it has a line to write (data::log), and a shell
# that appends to the log itself makes it first, with log_dir. With neither, 1 and REPLY empty:
# each caller says NO_STATE_HOME. The one rule for cockpit-board, cockpit-panel, tm's accounts
# picker (#2017), agent-state's account-auto (#1604), the poller's start, cockpit-tui's start_cmd
# (#2544), and lib/hook.sh's hook_log, which lib/tui.sh's hook_run calls (#2699).
tui_log() {                   # -> REPLY
    if [ -n "${COCKPIT_LOG:-}" ]; then
        REPLY=$COCKPIT_LOG
    else
        state_home || return 1
        REPLY=$REPLY/tmux-cockpit/tui.log
    fi
}

# log_dir <log>: the folder of the log tui_log named, made, for a script whose shell appends to
# the log itself: cockpit-board and cockpit-panel, whose 2>> fails on a missing folder (#2017,
# #2699). The folder is the path's head, by expansion: a path with no / before its name has none
# to make. A failure is ignored, as the log's writers ignore one.
log_dir() {
    case $1 in ?*/*) mkdir -p -- "${1%/*}" 2>/dev/null ;; esac
    return 0
}

# log_line <log> <text>: a script's own line in the log, after the time in microseconds, as cockpit-tui's
# data::log writes it. $EPOCHREALTIME needs bash 5, and no portable `date` flag gives microseconds.
log_line() {
    local ts=${EPOCHREALTIME:-}; ts=${ts/[.,]/}; [ -n "$ts" ] || ts="$(date +%s)000000"
    printf '%s %s\n' "$ts" "$2" >> "$1"
}
