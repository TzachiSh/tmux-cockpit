#!/usr/bin/env bash
# Sourced, never run. Bash 4+. The tree a pane works in (#470): the dir the
# board's row shows, so prefix r, the board's r and the branch popup name the
# same one. cockpit-tui owns the rule (`cockpit-tui workdir %N`, the board's
# Pane.dir, data::workdir::choose: a declared @cockpit_dir, else the git tree the
# agent's tool calls reached in the last 600 s (#462), else the hooks' cwd or the
# transcript's, else pane_current_path). pane_workdir asks it for every pane: its test of an
# agent pane, data.rs row_pane, walks the process tree, and the shell keeps no second one
# (#2168). A board tui_state refuses is not asked and gives no folder (#2146). One that runs
# and has no answer for the pane (exit 1) leaves the rule without the transcript. One that runs
# past WORKDIR_BOUND or fails with any other exit gives no folder, and pane_no_dir says which
# (#2640).

# shellcheck source=pane.sh
. "${BASH_SOURCE[0]%/*}/pane.sh" || return 1
# shellcheck source=tui.sh
. "${BASH_SOURCE[0]%/*}/tui.sh" || return 1

# shellcheck source=bound.sh
. "${BASH_SOURCE[0]%/*}/bound.sh" || return 1
# The board is checked once, here, in the shell that loads this lib: workdir_ask runs in
# subshells, which could not keep the answer (#2146).
tui_state || true

# Only an absolute path naming a directory counts: a relative one is read
# against the caller's cwd, and a walk up from it never ends (#474).
workdir_ok() { case ${1-} in /*) [ -d "$1" ] ;; *) return 1 ;; esac; }

# The binary's answer when it passes, else the rule without it: @cockpit_dir when
# it is a directory (a worktree made by hand leaves the cwd in the main
# checkout, #49), else the cwd. Sets WORKDIR: a loop over panes forks nothing.
workdir_pick() {              # <answer> <@cockpit_dir> <pane_current_path>
    if workdir_ok "$1"; then WORKDIR=$1; elif workdir_ok "$2"; then WORKDIR=$2; else WORKDIR=$3; fi
}

# The seconds cockpit-tui workdir may take: workdir_ask's bound and pane_no_dir's line.
WORKDIR_BOUND=3

# The binary's answer, or nothing for a pane it does not count as an agent's (exit 1), whatever
# it printed. workdir_pick checks what it prints. Status 3 and nothing for a board tui_state
# refuses, which is not asked (#2146). Status 4 and nothing when it runs past WORKDIR_BOUND
# (bound's 124), and 5 and nothing for any other exit: a crash, or a usage error (2) the plugin
# never asks for, is no answer to take the rule without (#2640).
workdir_ask() {               # <pane> -> its dir
    local out rc
    tui_state || return 3
    # workdir takes about 12 ms; the bound is a hang guard (#746). With no timeout on PATH
    # tui_state refused above, so bound is not reached (#2154).
    out=$(bound "$WORKDIR_BOUND" "$COCKPIT_TUI_BIN" workdir "$1" \
        </dev/null 2>/dev/null); rc=$?
    case $rc in
        0) ;;
        1) out='' ;;
        124) return 4 ;;
        *) return 5 ;;
    esac
    printf '%s' "$out"
}

# The pane's id, @cockpit_dir and cwd, read in one format.
_wd=$'\037'
WORKDIR_FMT="#{pane_id}$_wd#{@cockpit_dir}$_wd#{pane_current_path}"
unset _wd

# One WORKDIR_FMT row into WD_ID, WD_OPT and WD_CWD.
workdir_row() {               # <row>
    local r=$1 us=$'\037'
    WD_ID=${r%%"$us"*}; r=${r#*"$us"}
    WD_OPT=${r%%"$us"*}; WD_CWD=${r#*"$us"}
}

# Status 0 and the pane's folder, which is empty when nothing names one: tmux gives a dead pane
# no cwd, so one with no @cockpit_dir has none. 1 and nothing for a pane that is gone or an id
# that is no pane, 2 and nothing when tmux fails the read (#1810), 3 and nothing for any
# pane when tui_state refuses the board (#2146, #2168), and workdir_ask's 4 or 5 and nothing when
# cockpit-tui workdir ran past its bound or failed (#2640). tmux's own words stay out: callers
# run under run-shell, where any output shows.
pane_workdir() {              # <pane>
    local out dir='' rc
    is_pane "${1-}" || return 1
    # display-message exits 0 and expands every field to nothing for a pane that is gone: the id
    # tells
    out=$(tmux display-message -p -t "$1" "$WORKDIR_FMT" 2>/dev/null) || return 2
    workdir_row "$out"
    [ -n "$WD_ID" ] || return 1
    # Every pane asks, @cockpit_dir holding or not: a tree an agent's tool calls reached
    # outranks a hook-written one (#462). The binary tells an agent pane, its process tree
    # too, and answers none (exit 1) for any other (#2168).
    dir=$(workdir_ask "$1"); rc=$?
    [ "$rc" = 0 ] || return "$rc"
    workdir_pick "$dir" "$WD_OPT" "$WD_CWD"; printf '%s\n' "$WORKDIR"
}

# Why pane_workdir gave no folder, from its status: the reason tm and tmux-branch stop with
# (#1810). For status 3 it is tui_refusal's line, for 4 and 5 cockpit-tui workdir's (#2640).
pane_no_dir() {               # <status> <pane>
    case $1 in
        1) printf 'the pane %s is gone' "$2" ;;
        2) printf 'tmux could not read the pane %s' "$2" ;;
        3) tui_state; tui_refusal "$TUI_RC" "$TUI_VER"; printf '%s' "$REPLY" ;;
        4) printf 'cockpit-tui workdir took over %s s for the pane %s' "$WORKDIR_BOUND" "$2" ;;
        5) printf 'cockpit-tui workdir failed for the pane %s' "$2" ;;
        *) printf 'tmux gives no folder for the pane %s' "$2" ;;
    esac
}
