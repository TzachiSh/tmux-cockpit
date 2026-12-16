#!/usr/bin/env bash
# The hooks' stdin payload. Sourced, never run; only read_stop forks to read, and bash 3.2 safe:
# agent-state and review-gate have no bash-4 floor.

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

# The Stop payload's first line, whole, into payload (#310). head, not read_payload: bash reads
# a pipe a byte per syscall, about 2.4 s a MB, and a 2 s deadline then cut the array off a long
# final message. The payload is compact JSON, one line: claude writes it with a newline and
# closes stdin (2.1.317), so head returns. Bounded all the same, by <secs> (#320): a writer that
# sends neither must not hold the Stop. 1 when the bound fires or the read cannot run, and 2 when
# there is no timeout on PATH, so no read ran (#2154). payload is then empty: no part of a cut
# line is read.
read_stop() {                 # <secs>
    local rc
    payload=""
    # shellcheck source=bound.sh
    . "${BASH_SOURCE[0]%/*}/bound.sh" 2>/dev/null || return 1
    payload=$(bound "$1" head -n 1 2>/dev/null) && return 0
    rc=$?
    payload=""
    [ "$rc" != 125 ] || return 2
    return 1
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
# as one user. 1 when no server answers: the hook keeps no state, and SCRUB_NO_STATE says why.
# With the scrub off the hook's own value stands. A hook calls it before lib/xdg.sh's
# state_home, and cockpit-tui's hook inherits what it exports.
scrub_state() {
    local out l
    scrub_on || return 0
    out=$(tmux show-environment -g 2>/dev/null) || return 1
    unset XDG_STATE_HOME
    while IFS= read -r l; do
        case $l in XDG_STATE_HOME=*) export XDG_STATE_HOME="${l#XDG_STATE_HOME=}"; return 0 ;; esac
    done <<EOF
$out
EOF
    return 0
}
# shellcheck disable=SC2034  # read by review-gate
SCRUB_NO_STATE="with CLAUDE_CODE_SUBPROCESS_ENV_SCRUB on the state folder is the tmux server's and"
SCRUB_NO_STATE="$SCRUB_NO_STATE no server answered"
