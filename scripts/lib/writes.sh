#!/usr/bin/env bash
# Each session's Edit and Write targets (#1658), so that in a checkout two agents share, a
# pane's ◆ leaves out the files only the other one wrote. Sourced, never run.
#
#   <the state folder, lib/xdg.sh>/tmux-cockpit/writes/<session_id>
#   one line per write: <microseconds since the epoch>\t<the absolute path the tool was given>
#
# agent-state running appends the line on PostToolUse, so a denied or failed call names
# nothing. Another session's line counts while the file is older than it: a later write by
# anything else, a Bash command or a person, makes the file nobody's. A pane's own session's
# line counts whatever its time, since its edit may still be in the file. A file a Bash command
# wrote is in no list, and a file in no list flags every pane on the tree, as it did before.
# Append-only, one short write per line, so hooks writing side by side lose nothing.

# shellcheck source=xdg.sh
. "${BASH_SOURCE[0]%/*}/xdg.sh" || return 1
# shellcheck source=cmdname.sh
. "${BASH_SOURCE[0]%/*}/cmdname.sh" || return 1

writes_dir() {                # -> REPLY; 1 with no state folder (lib/xdg.sh)
    state_home || return 1
    REPLY=$REPLY/tmux-cockpit/writes
}

# writes_record: the PostToolUse payload's file, from read_capped's first 4 KB, as a line in its
# session's list. The caller checks the event and has lib/subslog.sh for subs_id. The file
# tools put file_path or notebook_path first in tool_input. A path with a backslash or a quote
# is not recorded: its JSON escapes would need a decoder, and in no list it flags every pane.
# shellcheck disable=SC2154  # payload: the caller's read_capped
writes_record() {
    local LC_ALL=C sid f now dir
    local re_t='"tool_name": ?"(Edit|MultiEdit|Write|NotebookEdit)"'
    local re_p='"(file_path|notebook_path)": ?"(/[^"\\]*)"'
    [[ $payload =~ $re_t ]] || return 0
    [[ $payload =~ $re_p ]] || return 0
    f=${BASH_REMATCH[2]}
    subs_id session_id; sid=$REPLY
    [ -n "$sid" ] || return 0
    now=${EPOCHREALTIME:-}; now=${now/./}
    case $now in ''|*[!0-9]*) return 0 ;; esac
    writes_dir || return 0; dir=$REPLY
    # 0700 dir, 0600 list, whatever the caller's umask; no link is ever followed.
    umask 077
    [ -L "$dir" ] && return 0
    [ -d "$dir" ] || mkdir -p -- "$dir" 2>/dev/null || return 0
    [ -L "$dir/$sid" ] && return 0
    printf '%s\t%s\n' "$now" "$f" >> "$dir/$sid" 2>/dev/null
    return 0
}

# writes_end: SessionEnd, after subs_end read the payload. Drops the session's list, and the
# lists nobody has written in 7 days: a session that never ended.
writes_end() {
    local dir
    writes_dir || return 0; dir=$REPLY
    [ -d "$dir" ] && [ ! -L "$dir" ] || return 0
    subs_id session_id
    [ -z "$REPLY" ] || rm -f -- "$dir/$REPLY" 2>/dev/null
    find "$dir" -maxdepth 1 -type f -mmin +10080 -exec rm -f -- {} + 2>/dev/null
    return 0
}

# writes_elsewhere <pane> <root> <numstat>: 0 when every file in the numstat, git diff --numstat
# at <root>, is another live session's and not the pane's own session's. Then the change is
# the other pane's to review. 1 when one file is the pane's session's or nobody's. A session is
# live while a pane of this server holds its id in @cockpit_session and runs an agent, by the
# board's test: the agent glob, or a claude renamed to its version (cockpit-board's resume
# check). A file is another session's while that session's newest line for it is newer than
# the file. Whatever cannot be read, a path git quotes, a file stat cannot see, a missing list
# or tmux, leaves the file nobody's.
writes_elsewhere() {
    local pane=$1 root=$2 dir own="" id p t m line g cmd us=$'\037' fmt
    local -A live=() other=() mine=() mtime=()
    local -a want=()
    fmt="#{pane_id}$us#{@cockpit_session}"
    fmt+="$us#{?#{m/i:*|#{b:pane_current_command}|*,#{@cockpit_agents_glob}},1,0}"
    fmt+="$us#{pane_current_command}"
    writes_dir || return 1; dir=$REPLY
    [ -d "$dir" ] || return 1
    while IFS=$us read -r p id g cmd; do
        case $id in ''|*[!A-Za-z0-9_-]*) continue ;; esac
        if [ "$p" = "$pane" ]; then own=$id
        elif [ "$g" = 1 ] || version_cmd "$cmd"; then live[$id]=1; fi
    done < <(tmux list-panes -a -F "$fmt" 2>/dev/null)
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
