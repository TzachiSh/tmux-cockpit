#!/usr/bin/env bash
# Sourced, never run. Bash 4+. The tree a pane works in (#470): the dir the
# board's row shows, so prefix r, the board's r and the branch popup name the
# same one. cockpit-tui owns the rule for every pane (`cockpit-tui workdir %N`, data::pane_work,
# #2467): an agent's pane by the board's Pane.dir (data::workdir::choose: a declared
# @cockpit_dir, else the git tree the agent's tool calls reached in the last 600 s (#462), else
# the hooks' cwd or the transcript's), any other pane, or an agent's whose folder is gone, by its
# @cockpit_dir when that is a folder, else pane_current_path. pane_workdir asks it for every pane
# and keeps no rule of its own: its test of an agent pane, data.rs row_pane, walks the process
# tree (#2168). A board tui_state refuses is not asked and gives no folder (#2146). One that
# runs past WORKDIR_BOUND (#2640), or answers with an exit other than 0, 3 and 4, as a board older
# than the plugin exits 1 for a pane it does not count (#2467), gives no folder, and pane_no_dir
# says which. workdir's exit 4 alone is a gone pane.

# shellcheck source=pane.sh
. "${BASH_SOURCE[0]%/*}/pane.sh" || return 1
# shellcheck source=tui.sh
. "${BASH_SOURCE[0]%/*}/tui.sh" || return 1

# shellcheck source=bound.sh
. "${BASH_SOURCE[0]%/*}/bound.sh" || return 1
# The board is checked once, here, in the shell that loads this lib: workdir_ask runs in
# subshells, which could not keep the answer (#2146).
tui_state || true

# The seconds cockpit-tui workdir may take: workdir_ask's bound and pane_no_dir's line.
WORKDIR_BOUND=3

# The binary's answer, the pane's folder, or why it has none, as pane_workdir's status: 1 for a
# pane that is gone (its exit 4), 2 when tmux failed its read (its exit 3), 3 for a board tui_state
# refuses, which is not asked (#2146), and 4 when it runs past WORKDIR_BOUND (bound's 124). Any
# other exit is 5, a board that does not answer workdir as the plugin needs (#2467): exit 1 is an
# older board's answer for a pane it does not count, never a gone pane, and a crash or a usage
# error (2) is no answer either (#2640). An answer that starts with / is the folder whole, a tab or
# a newline in its name included (#1189). One that is neither that nor empty is no answer either:
# a relative one is read against the caller's cwd, and a walk up from it never ends (#474).
# 5, not 3: callers read 3 as a board tui_state refused, whose words pane_no_dir takes from
# tui_refusal, and every caller already says 5 and opens no folder.
workdir_ask() {               # <pane> -> its dir
    local out rc
    tui_state || return 3
    # workdir takes about 12 ms; the bound is a hang guard (#746). With no timeout on PATH
    # tui_state refused above, so bound is not reached (#2154).
    out=$(bound "$WORKDIR_BOUND" "$COCKPIT_TUI_BIN" workdir "$1" \
        </dev/null 2>/dev/null); rc=$?
    # bound gives timeout's own failure (125) as 1, so it reads as an older board's 1: status 5
    case $rc in
        0) ;;
        3) return 2 ;;
        # the board's exit 4, a gone pane, is status 1, not pane_workdir's 4 (past the bound)
        4) return 1 ;;
        124) return 4 ;;
        *) return 5 ;;
    esac
    case $out in
        ''|/*) printf '%s' "$out" ;;
        *) return 5 ;;
    esac
}

# Status 0 and the pane's folder, which is empty when nothing names one: tmux gives a dead pane
# no cwd, so one with no @cockpit_dir has none. 1 and nothing for a pane that is gone or an id
# that is no pane, 2 and nothing when tmux fails the read (#1810), 3 and nothing for any
# pane when tui_state refuses the board (#2146, #2168), and workdir_ask's 4 or 5 and nothing when
# cockpit-tui workdir ran past its bound (#2640) or did not answer as the plugin needs (#2467).
# tmux's own words stay out: callers run under run-shell, where any output shows.
pane_workdir() {              # <pane>
    local dir rc
    is_pane "${1-}" || return 1
    dir=$(workdir_ask "$1"); rc=$?
    [ "$rc" = 0 ] || return "$rc"
    printf '%s\n' "$dir"
}

# Why pane_workdir gave no folder, from its status: the reason tm and tmux-branch stop with
# (#1810). For status 3 it is tui_refusal's line, for 4 cockpit-tui workdir's bound (#2640), and for
# 5 stale_fix's fix for a board that meets TUI_MIN but answers as an older one (#1987, #2467).
pane_no_dir() {               # <status> <pane>
    case $1 in
        1) printf 'the pane %s is gone' "$2" ;;
        2) printf 'tmux could not read the pane %s' "$2" ;;
        3) tui_state; tui_refusal "$TUI_RC" "$TUI_VER"; printf '%s' "$REPLY" ;;
        4) printf 'cockpit-tui workdir took over %s s for the pane %s' "$WORKDIR_BOUND" "$2" ;;
        5) stale_fix; printf 'cockpit-tui workdir did not answer as the plugin needs for the pane %s: %s' \
               "$2" "$REPLY" ;;
        *) printf 'tmux gives no folder for the pane %s' "$2" ;;
    esac
}
