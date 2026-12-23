#!/usr/bin/env bash
# Sourced, never run. It runs before every popup the wrappers open, so it forks
# nothing as it loads, and its tmux id tests (pane, session, window) are builtins only.

# A pane id is %<digits>, a session id $<digits> and a window id @<digits>, nothing else: the value
# reaches a tmux target, a command string or a path. The digits are spelled out: a range [0-9]
# matches ² in a UTF-8 locale such as en_US when globasciiranges is off (bash before 5), and a tmux
# id is ASCII digits only (#2530, #2536, as version_cmd in cmdname.sh).
is_pane() {
    case "${1-}" in %*) case "${1#%}" in ''|*[!0123456789]*) return 1 ;; esac ;; *) return 1 ;; esac
}
is_session() {
    case "${1-}" in \$*) case "${1#\$}" in ''|*[!0123456789]*) return 1 ;; esac ;; *) return 1 ;; esac
}
is_window() {
    case "${1-}" in @*) case "${1#@}" in ''|*[!0123456789]*) return 1 ;; esac ;; *) return 1 ;; esac
}

# The one line that refuses a value is_pane turns down (#2521): "<who>: <value> is no pane id, so
# <what was not done>", each control character of the value, a newline too, a space, so it stays
# one line: a parameter expansion, no fork. The caller sends it where its refusals go: stderr, or
# the hook's client. cockpit-tui's hook refuses its TMUX_PANE in the same shape (env::read in
# tui/src/hook/env.rs), and docs/reference/states.md (Hooks) writes the shape once.
pane_refusal() { printf '%s: %s is no pane id, so %s\n' "$1" "${2//[[:cntrl:]]/ }" "$3"; }   # <who> <value> <lost>

# Prints the client a popup for <pane> opens on: the most recently active client attached to the
# pane's session that is not in control mode (#2630). Nothing is stored, and no other session's
# client is taken. tmux 3.8's list-clients -t takes the pane's session (cmd-list-clients.c:47) and
# lists only that session's clients (:85). -O activity sorts them by activity time to the
# microsecond, the most recent first, and an exact tie by client name (sort.c:130-135, 144-145).
# A control-mode client draws no popup (cmd-display-menu.c:595-596), so it is skipped.
# 1 and nothing: no such client. 2: tmux failed, its error on stderr.
pane_client() {               # <pane>
    local out line
    out=$(tmux list-clients -t "$1" -O activity -F '#{client_control_mode} #{client_name}') ||
        return 2
    while IFS= read -r line; do
        case $line in "0 "?*) printf '%s\n' "${line#0 }"; return 0 ;; esac
    done <<< "$out"
    return 1
}

# Prints <format> as tmux expands it on <pane>, when tmux read that pane itself (#2290).
# display-message takes -t with CMD_FIND_CANFAIL (tmux's cmd-display-message.c, its entry's .target
# = { 't', CMD_FIND_PANE, CMD_FIND_CANFAIL }), so a pane that is gone is no error. Measured on tmux
# 3.8 (#2632): read from a shell, a pane that is gone answers every field empty and exits 0, with
# or without TMUX and TMUX_PANE set, and with no client or a control-mode client. Only a read in
# tmux's own command context (run-shell -C) answered for another pane. So the read asks for the
# pane's id too, and an answer whose id is not <pane>, empty or another's, is a read that failed.
# 1: <pane> is not %<digits>, and no tmux runs. 2: tmux failed, its error on stderr, or answered
# with no id or another pane's, with no word.
pane_read() {                 # <pane> <format>
    local out
    is_pane "${1-}" || return 1
    out=$(tmux display-message -p -t "$1" "#{pane_id} ${2-}") || return 2
    [ "${out%% *}" = "$1" ] || return 2
    printf '%s\n' "${out#* }"
}
