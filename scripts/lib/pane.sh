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
