#!/usr/bin/env bash
# The hooks' stdin payload. Sourced, never run, and bash 3.2 safe: agent-state and review-gate have
# no bash-4 floor.

# lib/xdg.sh's tui_log, through hook_log below, names the log lib/tui.sh's hook_run hands
# cockpit-tui's hook (#2699), and each script that runs hook_run loads this lib.
# shellcheck source=xdg.sh
. "${BASH_SOURCE[0]%/*}/xdg.sh" || return 1
# scrub_state's tmux call runs under bound.
# shellcheck source=bound.sh
. "${BASH_SOURCE[0]%/*}/bound.sh" || return 1

# Bounded read, not `cat`: a hook must never wait on its writer. Claude Code 2.1.317 ends
# the payload with a newline and closes stdin; nothing promises either.
# Newlines are put back so two lines cannot fuse into a match never sent.
read_payload() {              # <stop-cmd...>: ends the read early once it succeeds
    payload="" chunk=""
    local deadline=$(( SECONDS + 2 )) left
    while left=$(( deadline - SECONDS )); [ "$left" -gt 0 ]; do
        IFS= read -r -t "$left" chunk || { payload="$payload$chunk"; break; }
        payload="$payload$chunk
"; chunk=""
        "$@" && break
    done
}

# "key":"value" in $payload -> REPLY, raw. Not a JSON parser: an escaped quote
# inside the value truncates it.
json_str() {                  # <key>
    case "$payload" in
        *"\"$1\""*) REPLY=${payload#*\""$1"\"}; REPLY=${REPLY#*:}; REPLY=${REPLY#*\"}; REPLY=${REPLY%%\"*} ;;
        *) REPLY="" ;;
    esac
}

# Is this run an agent-view background worker's, a hook's or a status line's (#2255)? Claude Code
# sets CLAUDE_JOB_DIR in a background session's status line and hook runs, with no TMUX_PANE, and
# in no pane session's, none outside tmux and none under tmux with TMUX_PANE unset (#2255's
# spikes, 2.1.340). A pane on a tmux server started from a worker's shell inherits CLAUDE_JOB_DIR,
# so a run with a pane is a pane session's whatever CLAUDE_JOB_DIR says.
job_worker() { [ -n "${CLAUDE_JOB_DIR-}" ] && [ -z "${TMUX_PANE-}" ]; }

# Claude Code's subprocess env scrub takes CLAUDE_CONFIG_DIR and XDG_STATE_HOME out of its hooks'
# env (#1429, #1438), so the hook then reads its pane as the default dir's, and scrub_state below
# takes the state folder from the tmux server. On is what Claude Code 2.1.331 reads as on: 1,
# true, yes or on, in any case, spaces trimmed. Its own rule also turns the scrub on under GitHub
# Actions; that clause is left out, as our CI sets GITHUB_ACTIONS for every hook it runs.
scrub_on() {
    local v=${CLAUDE_CODE_SUBPROCESS_ENV_SCRUB:-}
    v=${v#"${v%%[![:space:]]*}"}; v=${v%"${v##*[![:space:]]}"}
    case $v in 1|[Tt][Rr][Uu][Ee]|[Yy][Ee][Ss]|[Oo][Nn]) return 0 ;; esac
    return 1
}

# The state folder under the scrub (#1622): the hook's own XDG_STATE_HOME is gone, so it takes
# the tmux server's global one, the folder a board started there reads (#1619's E4a). Only the
# global one: a board may start in any session, so a session's own value names no one folder.
# None there is HOME's, as for that board: the scrub leaves HOME, and the hook and the server run
# as one user. 1 when no server answers: the hook keeps no state, and SCRUB_NO_STATE, set then, says
# why: no server, one silent past the bound, or no timeout on PATH to run the call under.
# With the scrub off the hook's own value stands. A hook calls it before lib/xdg.sh's
# state_home, and cockpit-tui's hook inherits what it exports.
# The call has SCRUB_BOUND seconds, through bound, and a server that does not answer in them is
# one that does not answer (#2901). The bound alone is not enough. A tmux client hands the server
# a copy of its stdout, so a command substitution that reads it waits for a stopped server to
# close that copy, long after the bound killed the client (#2905). So the answer is read line by
# line and ends at a line written after tmux is gone, which holds a word made for this call and
# tmux's exit. A read that never gets that line ends 2 s past the bound, as no server.
SCRUB_BOUND=2                 # cockpit-tui's TMUX_WAIT, as lib/fmt.sh's FAULT_BOUND is
scrub_state() {
    local l end rc='' val='' has=0 deadline left
    scrub_on || return 0
    end="end-$RANDOM$RANDOM$RANDOM"
    deadline=$((SECONDS + SCRUB_BOUND + 2))
    while left=$((deadline - SECONDS)); [ "$left" -gt 0 ] && IFS= read -r -t "$left" l; do
        case $l in
            "$end "*) rc=${l#"$end "}; break ;;
            # the first one, as before
            XDG_STATE_HOME=*) [ "$has" = 1 ] || { val=${l#XDG_STATE_HOME=}; has=1; } ;;
        esac
    done < <(bound -k 1 "$SCRUB_BOUND" tmux show-environment -g 2>/dev/null
             printf '\n%s %s\n' "$end" "$?")
    SCRUB_NO_STATE="with CLAUDE_CODE_SUBPROCESS_ENV_SCRUB on the state folder is the tmux server's and"
    # 137 is bound's KILL, and no rc a read that never got the end line
    case $rc in
        0) ;;
        124 | 137 | '') SCRUB_NO_STATE="$SCRUB_NO_STATE it gave no answer in $SCRUB_BOUND s"; return 1 ;;
        125) SCRUB_NO_STATE="$SCRUB_NO_STATE it was not asked: $BOUND_MISS"; return 1 ;;
        *) SCRUB_NO_STATE="$SCRUB_NO_STATE no server answered"; return 1 ;;
    esac
    unset XDG_STATE_HOME
    SCRUB_TOOK=1
    [ "$has" = 0 ] || export XDG_STATE_HOME="$val"
    return 0
}
# hook_log -> REPLY: the log a hook's cockpit-tui writes in (#2699), lib/xdg.sh's tui_log. Under
# the scrub only once scrub_state took the server's folder: a hook that did not, agent-context's,
# has no folder of its own there, and names no log, as its acct-note keeps nothing (#1622). 1 with
# no log.
hook_log() {
    if scrub_on && [ -z "${SCRUB_TOOK:-}" ]; then return 1; fi
    tui_log
}
