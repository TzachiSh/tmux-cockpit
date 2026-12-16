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

# What the Stop payload lists in flight, by type: SUBS, the background subagents (#310, #313),
# and HELD, the tasks that hold the pane (#1561). A task holds when Claude Code wakes the session
# as it ends or speaks: a subagent's report-back, a shell's end and a monitor's event each arrive
# as a UserPromptSubmit, so that Stop ends the turn, not the work. A workflow holds by the same
# rule, though no payload of one is recorded yet. A teammate does not: an idle one stays
# "running" in claude's registry for the life of its team (#403). A cloud session, an MCP task
# and any type not named here do not either, until the owner rules on them (D2 on #1560).
# Matched structurally: inside a JSON string the quotes arrive escaped, so no message text can
# match. No array: 0 and 0. review-gate's alone: cockpit-tui's hook counts a Stop's own
# (tui/src/hook/subs.rs, held), by the same types, until S4 of #2112 moves review-gate there too.
subs_count() {
    local re arr m n t
    SUBS=0 HELD=0
    # Regexes, linear in the payload: a `${payload#*key}` cut rescans it once per byte, and
    # the final message, any size, comes before the key. After `[`, whole strings or single
    # bytes other than `]`, so the match ends with the array (its entries are flat objects,
    # no nested array) and a `]` inside a string does not end it. Bytes, not characters: in a
    # UTF-8 locale glibc's multibyte matcher is quadratic on a long array, and a byte that is
    # not UTF-8 ends the match. Restored on return; nothing below forks. Still quadratic, even
    # under C: a payload repeating an unclosed `"background_tasks":[`, which valid JSON with
    # the key once cannot be.
    local LC_ALL=C
    re='"background_tasks": ?\[(("([^"\\]|\\.)*"|[^]"])*)'
    [[ $payload =~ $re ]] || return 0
    arr=${BASH_REMATCH[1]}
    # Counted by length, in one pass per type and spelling: deleting every marker shortens the
    # array by the marker's length per hit (a regex per hit was quadratic, 24 s at 3000). A
    # marker inside a string cannot match: its quotes arrive as \", so a backslash follows `type`.
    for t in subagent shell monitor workflow; do
        for m in "\"type\":\"$t\"" "\"type\": \"$t\""; do
            n=${#arr} arr=${arr//"$m"/}
            n=$(( (n - ${#arr}) / ${#m} ))
            HELD=$((HELD + n))
            [ "$t" != subagent ] || SUBS=$((SUBS + n))
        done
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

# <dir> holds a control character, so it is neither recorded on a pane (cfg_arg) nor polled
# (tui/src/poll.rs's start).
# The class is the C locale's, bytes 0x00-0x1F and 0x7F, whatever the user's
# locale: a UTF-8 one adds C1 and U+2028/9. cockpit-tui's own part reads the same bytes
# (panestate's Own::from_env, #2112).
cfg_unrecordable() {          # <dir>
    local LC_ALL=C
    case $1 in *[[:cntrl:]]*) return 0 ;; esac
    return 1
}

# The config dir as a tmux argument to record on a pane, or 1 when it cannot be one. A control
# character would split the sweep's list-panes rows and PANE_FMT's tab-separated ones, so such
# a dir is not recorded (the poller's start refuses it too): its pane is left on none, the default
# dir's, which the default poller serves (#685). tmux reads an argument that ends in ; as a
# separator: a trailing ; goes as \;, which tmux reads back as ; (#194), by lib/fmt.sh's
# cockpit_key_arg (#1795). fmt.sh is loaded only when the caller has not: agent-state has, so a
# hook pays one builtin test and no second load, and hook.sh loaded alone still has it.
cfg_arg() {                   # <dir>
    ! cfg_unrecordable "$1" || return 1
    # shellcheck source=fmt.sh
    declare -F cockpit_key_arg >/dev/null || . "${BASH_SOURCE[0]%/*}/fmt.sh" 2>/dev/null || return 1
    cockpit_key_arg "$1"
}
CFG_BAD="a config dir with a control character is not used: its pane is polled on the default dir"
# The pane mark @cockpit_cfg_unseen names why the hooks could not record a pane's dir: CFG_BAD_MARK
# for such a dir, SCRUB_MARK when the scrub hid it (#1996). The board reads either as not known
# (#1601), and the sweep takes back each cause's message only once no pane holds its value.
CFG_BAD_MARK=bad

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
SCRUB_MSG="with CLAUDE_CODE_SUBPROCESS_ENV_SCRUB on the hooks see no CLAUDE_CONFIG_DIR so their"
SCRUB_MSG="$SCRUB_MSG panes are polled on the default dir"
SCRUB_MARK=1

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

# @cockpit_poll_err's one take-back (#1978). poll_err_is sets REPLY to a format that reads 1 while
# the option holds exactly <message>, and the take-back, POLL_ERR_UNSET under if-shell -F, unsets
# the option only then: a writer takes back its own message and never another's. The server
# compares, so a message written since the caller looked stays. Each message is one of ours, with
# no , # or }, which a format would read.
POLL_ERR_UNSET='set-option -gu @cockpit_poll_err'
poll_err_is() { REPLY="#{==:#{@cockpit_poll_err},$1}"; }    # <message>
# The empty slot: a format that reads 1 while @cockpit_poll_err holds nothing, so a write under it
# replaces no other writer's message. The scrub writes under it, and so does the poller's put-back
# of a read error (#1997). poll_err_write sets REPLY to that write, the tmux command that sets
# <message>, one of ours with no ' in it.
POLL_ERR_EMPTY='#{?#{@cockpit_poll_err},0,1}'
poll_err_write() { REPLY="set-option -g @cockpit_poll_err '$1'"; }    # <message>

# What this hook does to @cockpit_poll_err for the scrub: SCRUB_IF, a format that reads 1 when
# the write is due, and SCRUB_DO, the write, for if-shell -F. The scrub on and no dir seen: the
# message, only into an empty slot, so it replaces no other. Else that message is taken back, and
# only that one. The slot is global, so a hook in any pane may take it back. SCRUB_UNSEEN,
# SCRUB_MARK when the scrub hid this hook's dir and empty otherwise, is the pane's
# @cockpit_cfg_unseen, as CFG_BAD_MARK is for a dir cfg_arg refuses: the board then names no
# account for the pane, its dir not known to be the default (#1601).
scrub_note() {
    if [ -z "${CLAUDE_CONFIG_DIR:-}" ] && scrub_on; then
        SCRUB_UNSEEN=$SCRUB_MARK
        SCRUB_IF=$POLL_ERR_EMPTY
        poll_err_write "$SCRUB_MSG"; SCRUB_DO=$REPLY
    else
        SCRUB_UNSEEN=""
        poll_err_is "$SCRUB_MSG"; SCRUB_IF=$REPLY
        SCRUB_DO=$POLL_ERR_UNSET
    fi
}

# <pane> shows an agent view (#174): its turn runs in a background worker that reports no
# state of its own, so the poller owns the pane's @panestate from here on. Marks the
# pane and makes sure one poller runs on this server for its dir, by cockpit-tui poll --ensure
# (tui/src/poll.rs), whose start is detached (run-shell -b), so the hook never waits for the poller.
# A board that cannot start it is said on the hook's client, as agent-state's sweep says its
# board (tui_failed), and returns 1. agent-state goes on with the notification either way.
mark_agentview() {            # <pane>
    local info view fg every scrub unseen cfg err rc arg="" bad="" dir=${CLAUDE_CONFIG_DIR:-}
    # A dir cfg_arg refuses is not used: the pane is the default dir's, and that poller starts.
    [ -z "$dir" ] || arg=$(cfg_arg "$dir") || { bad=1; dir=""; }
    scrub_note
    info="#{@cockpit_agentview}|#{@cockpit_fg}|#{@cockpit_bg_poll}"
    info="$info|$SCRUB_IF|#{@cockpit_cfg_unseen}|#{@cockpit_cfg}"
    info=$(tmux display-message -p -t "$1" "$info" 2>/dev/null) || return 0
    view=${info%%|*}; info=${info#*|}; fg=${info%%|*}; info=${info#*|}
    every=${info%%|*}; info=${info#*|}
    scrub=${info%%|*}; info=${info#*|}; unseen=${info%%|*}; cfg=${info#*|}
    [ "$every" = off ] && return 0
    [ "$view" = 1 ] || tmux set-option -p -t "$1" @cockpit_agentview 1 2>/dev/null
    # The agent view relays for this pane: it shows jobs now, whatever session ran in it before.
    [ -z "$fg" ] || tmux set-option -pu -t "$1" @cockpit_fg 2>/dev/null
    # The config dir this pane's claude uses, and the mark that it is not known (#1601), written
    # only when either changed (#194). One that cannot be recorded leaves the pane on none, marks
    # it, and says so. The pane's dir goes last: a cut option name ends the list there (#1450),
    # and the next hook runs it again only while the pane's dir or mark differs.
    if [ -n "$bad" ]; then
        tmux set-option -p -t "$1" @cockpit_cfg_unseen "$CFG_BAD_MARK" \; \
            set-option -pu -t "$1" @cockpit_cfg \; \
            set-option -g @cockpit_poll_err "$CFG_BAD" 2>/dev/null
    elif [ "$cfg" != "$dir" ] || [ "$unseen" != "$SCRUB_UNSEEN" ]; then
        if [ -n "$SCRUB_UNSEEN" ]; then
            tmux set-option -p -t "$1" @cockpit_cfg_unseen "$SCRUB_UNSEEN" \; \
                set-option -pqu -t "$1" @cockpit_cfg 2>/dev/null
        elif [ -z "$dir" ]; then
            tmux set-option -pqu -t "$1" @cockpit_cfg_unseen \; \
                set-option -pqu -t "$1" @cockpit_cfg 2>/dev/null
        else
            tmux set-option -g @cockpit_cfg_any 1 \; \
                set-option -pqu -t "$1" @cockpit_cfg_unseen \; \
                set-option -p -t "$1" @cockpit_cfg "$arg" 2>/dev/null
        fi
    fi
    # The scrub's message (#1429): a call only when the read said the write is due, and the
    # server tests it again.
    [ "$scrub" != 1 ] || tmux if-shell -F -t "$1" "$SCRUB_IF" "$SCRUB_DO" 2>/dev/null
    # The start reads the dir's slot, and COCKPIT_NO_AUTOSTART in this hook's env stops it (#1111).
    # It runs the board by COCKPIT_TUI_BIN, lib/tui.sh's path, which lib/tui.sh does not export.
    # shellcheck source=tui.sh
    declare -F tui_state >/dev/null || . "${BASH_SOURCE[0]%/*}/tui.sh" 2>/dev/null ||
        { lib_fault tui.sh "the poller was not checked"; return 0; }
    export COCKPIT_TUI_BIN
    # A current board's --ensure exits 0, a fault too, which it says on stderr. Any other exit is a
    # board's that started nothing, such as one from before --ensure, which answers with its usage
    # and 2 (tui_stale). Its stderr goes on to the hook's either way, as before.
    err=$("$COCKPIT_TUI_BIN" poll --ensure "$dir" 2>&1 >/dev/null)
    rc=$?
    [ -z "$err" ] || printf '%s\n' "$err" >&2
    [ "$rc" = 0 ] && return 0
    tui_failed "$rc" "poll --ensure" "$err"
    hook_fault "agent-state notify: $REPLY"
    return 1
}
