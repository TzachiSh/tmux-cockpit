#!/usr/bin/env bash
# Sourced, never run. Bash 4+. How a message names a pane (#1407): its label,
# `session:window · title`, as the board's kill confirm and the panel's header spell it.
# cockpit-tui owns it (`cockpit-tui label %N`, data::Label): the shell asks the binary and
# never builds a label of its own.

# shellcheck source=pane.sh
. "${BASH_SOURCE[0]%/*}/pane.sh" || return 1
# shellcheck source=tui.sh
. "${BASH_SOURCE[0]%/*}/tui.sh" || return 1
# shellcheck source=bound.sh
. "${BASH_SOURCE[0]%/*}/bound.sh" || return 1

# The shell's one call of `cockpit-tui label` (#2136): the binary's line on stdout and its
# exit, 0 for a pane that answered for itself, 1 when the pane is gone or tmux is not
# reachable, 2 for a usage error, 3 when tmux did not answer the read of the agent list, which
# says nothing about the pane (#2116), or 124 when it gave no answer within the bound (GNU
# timeout's code). Any other exit is the call itself failing. label takes about 12 ms; the
# bound is a hang guard, as workdir_ask's (#746).
label_run() {                 # <pane> -> its label, and the binary's exit
    bound 3 "$COCKPIT_TUI_BIN" label "$1" </dev/null 2>/dev/null
}

# The pane's label on one line, or "the pane" when the binary cannot say: a gone pane
# (exit 1), an unread agent list (exit 3), a missing binary, an older one with no `label`
# (exit 2), or a hang past the bound. A pane that is gone has no label, and its id tells a
# person nothing.
label_ask() {                 # <pane> -> its label
    local out=''
    if is_pane "${1-}" && [ -x "$COCKPIT_TUI_BIN" ]; then
        out=$(label_run "$1") || out=''
    fi
    printf '%s\n' "${out:-the pane}"
}
