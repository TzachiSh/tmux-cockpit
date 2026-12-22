#!/usr/bin/env bash
# Each session's Edit and Write targets (#1658), so that in a checkout two agents share, a
# pane's ◆ leaves out the files only the other one wrote. Sourced, never run.
#
#   <the state folder, lib/xdg.sh>/tmux-cockpit/writes/<session_id>
#   one line per write: <microseconds since the epoch>\t<the absolute path the tool was given>
#
# cockpit-tui's hook appends the line on PostToolUse, its writes plugin under `agent-state
# post-tool` (tui/src/hook/plugins/writes.rs, #1936), so a denied or failed call names nothing.
# Another session's line counts while the file is older than it: a later write by anything else,
# a Bash command or a person, makes the file nobody's. A pane's own session's
# line counts whatever its time, since its edit may still be in the file. A file a Bash command
# wrote is in no list, and a file in no list flags every pane on the tree, as it did before.
# Append-only, one short write per line, so hooks writing side by side lose nothing.
# SessionEnd's agent-state sub-end drops the session's list in cockpit-tui's hook
# (tui/src/hook/plugins/subagent_log.rs, #1621), and every list nobody has written in 7 days:
# a session that never ended.

# shellcheck source=xdg.sh
. "${BASH_SOURCE[0]%/*}/xdg.sh" || return 1
# COCKPIT_TUI_BIN, whose pane listing writes_elsewhere reads (#2718).
# shellcheck source=tui.sh
. "${BASH_SOURCE[0]%/*}/tui.sh" || return 1

writes_dir() {                # -> REPLY; 1 with no state folder (lib/xdg.sh)
    state_home || return 1
    REPLY=$REPLY/tmux-cockpit/writes
}

# writes_elsewhere <pane> <root> <numstat>: 0 when every file in the numstat, git diff --numstat
# at <root>, is another live session's and not the pane's own session's. Then the change is
# the other pane's to review. 1 when one file is the pane's session's or nobody's. 2 when the
# panes cannot be read: cockpit-tui's pane listing, which gives tmux's list whole or fails
# (#2718), failed, and stderr has "the pane list cannot be read: <its words>", or stale_fix's fix
# for a board older than the plugin. A row tmux cut
# would have made a live session's files nobody's, or the pane's own another session's. A
# session is live while a pane of this server holds its id in @cockpit_session and runs an agent
# by the board's rule, the listing's agent field. A file is another session's while
# that session's newest line for it is newer than the file. Whatever else cannot be read, a path
# git quotes, a file stat cannot see, a missing list, leaves the file nobody's.
writes_elsewhere() {
    local pane=$1 root=$2 dir own="" id p t m line g out rc us=$'\037'
    local -A live=() other=() mine=() mtime=()
    local -a want=()
    writes_dir || return 1; dir=$REPLY
    [ -d "$dir" ] || return 1
    # One call, its stderr with its rows: a listing that fails prints no row, and a line it says
    # beside its rows holds no \037, so it reads as no pane's. A board older than the plugin has no
    # listing and says so (tui_stale): the line then has stale_fix's fix.
    out=$("$COCKPIT_TUI_BIN" panes id,session,agent 2>&1); rc=$?
    if [ "$rc" != 0 ]; then
        if tui_stale "$rc" /dev/stdin <<< "$out"; then stale_fix; else REPLY=${out%%$'\n'*}; fi
        printf 'the pane list cannot be read: %s\n' "${REPLY#cockpit-tui: panes: }" >&2
        return 2
    fi
    while IFS=$us read -r p id g; do
        case $id in ''|*[!A-Za-z0-9_-]*) continue ;; esac
        if [ "$p" = "$pane" ]; then own=$id
        elif [ "$g" = 1 ]; then live[$id]=1; fi
    done <<< "$out"
    [ -z "$own" ] || unset 'live[$own]'
    for id in "${!live[@]}"; do
        [ -f "$dir/$id" ] && [ ! -L "$dir/$id" ] || continue
        while IFS=$'\t' read -r t p; do
            case $t in ''|*[!0-9]*) continue ;; esac
            [ -n "$p" ] && [ "${other[$p]:-0}" -lt "$t" ] && other[$p]=$t
        done < "$dir/$id"
    done
    [ "${#other[@]}" -gt 0 ] || return 1
    if [ -n "$own" ] && [ -f "$dir/$own" ] && [ ! -L "$dir/$own" ]; then
        while IFS=$'\t' read -r t p; do
            [ -n "$p" ] && mine[$p]=1
        done < "$dir/$own"
    fi
    while IFS=$'\t' read -r _ _ p; do
        p=$root/$p
        [ -n "${mine[$p]:-}" ] && return 1
        [ -n "${other[$p]:-}" ] || return 1
        want+=("$p")
    done <<< "$3"
    # One stat for them all. A file it cannot see prints no line, and stays nobody's.
    while IFS= read -r line; do
        mtime[${line#* }]=${line%% *}
    done < <(stat -c '%.6Y %n' -- "${want[@]}" 2>/dev/null)
    for p in "${want[@]}"; do
        m=${mtime[$p]:-}; m=${m/./}
        case $m in ''|*[!0-9]*) return 1 ;; esac
        [ "${other[$p]}" -gt "$m" ] || return 1
    done
    return 0
}
