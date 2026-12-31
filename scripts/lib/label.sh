#!/usr/bin/env bash
# Sourced, never run. Bash 4+. How a message names a pane (#1407): its label,
# `session:window · title`, as the panel's header spells it.
# cockpit-tui owns it (`cockpit-tui label %N`, data::Label): the shell asks the binary and
# never builds a label of its own.

# shellcheck source=pane.sh
. "${BASH_SOURCE[0]%/*}/pane.sh" || return 1
# shellcheck source=tui.sh
. "${BASH_SOURCE[0]%/*}/tui.sh" || return 1
# shellcheck source=bound.sh
. "${BASH_SOURCE[0]%/*}/bound.sh" || return 1
# The board is checked once, here, in the shell that loads this lib: label_ask runs in
# subshells, which could not keep the answer (#2146).
tui_state || true

# The shell's one call of `cockpit-tui label` (#2136): the binary's line on stdout and its
# exit, 0 for a pane that answered for itself, 1 when the pane is gone or tmux is not
# reachable, 2 for a usage error, 3 when the agent list, or with --row the panes, could not be read, which
# says nothing about the pane (#2116), or 124 when it gave no answer within the bound (GNU
# timeout's code). Any other exit is the call itself failing. label takes about 12 ms; the
# bound is a hang guard, as workdir_ask's (#746).
label_run() {                 # <pane> [--row] -> its label, and the binary's exit
    bound 3 "$COCKPIT_TUI_BIN" label ${2:+"$2"} "$1" </dev/null 2>/dev/null
}

# The pane's label on one line, or "the pane" when the binary cannot say: a gone pane
# (exit 1), an unread agent list (exit 3), or a hang past the bound. A pane that is gone has
# no label, and its id tells a person nothing. A board tui_state refuses is not asked, and
# nothing is written about it here: a caller that says why gives tui_refusal's line from its
# own tui_state (#2146).
label_ask() {                 # <pane> [--row] -> its label, or the name its row has on the board
    local out=''
    if is_pane "${1-}" && tui_state; then
        # a name of the board has its signs, which the caller read with tui_glyphs
        out=$(TUI_GLYPHS=${TUI_GLYPHS:-}; tui_glyphs_export; label_run "$1" "${2:-}") || out=''
    fi
    printf '%s\n' "${out:-the pane}"
}
