#!/usr/bin/env bash
# state_home: the state folder in REPLY, by the rule tui/src/store.rs's xdg_dir holds (#1508,
# #1588). XDG_STATE_HOME when it is an absolute path, else $HOME/.local/state when HOME is one.
# A relative or empty value is ignored, as the XDG spec says. With neither there is no state
# folder: 1, and each caller says NO_STATE_HOME. Sourced, never run. Builtins only, but for
# tui_log's mkdir, bash 3.2 safe.
# shellcheck disable=SC2034  # each caller says it
NO_STATE_HOME='no state folder: neither XDG_STATE_HOME nor HOME is an absolute path'
state_home() {                # -> REPLY
    REPLY=
    case ${XDG_STATE_HOME:-} in
        /*) REPLY=$XDG_STATE_HOME ;;
        *) case ${HOME:-} in /*) REPLY=$HOME/.local/state ;; *) return 1 ;; esac ;;
    esac
}

# cockpit-tui's log in REPLY (#1588, #2004): COCKPIT_LOG when it is set, else tui.log in the
# state folder. It makes the log's folder, and a failure is ignored, as the log's writers ignore
# one (#2017). With neither, 1 and REPLY empty, and nothing made: each caller says NO_STATE_HOME.
# The one rule for cockpit-board, cockpit-panel, tm's accounts picker (#2017), agent-state's
# state_log, for account-auto (#1604), recount, sweep and request, and the poller's start,
# cockpit-tui's start_cmd (#2544).
tui_log() {                   # -> REPLY
    if [ -n "${COCKPIT_LOG:-}" ]; then
        REPLY=$COCKPIT_LOG
    else
        state_home || return 1
        REPLY=$REPLY/tmux-cockpit/tui.log
    fi
    # the folder dirname gives, by expansion: a path with no / before its name has none to make
    case $REPLY in ?*/*) mkdir -p -- "${REPLY%/*}" 2>/dev/null ;; esac
    return 0
}
