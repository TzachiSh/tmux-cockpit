#!/usr/bin/env bash
# The hooks' stdin payload. Sourced, never run; only read_stop forks to read, and bash 3.2 safe:
# agent-state has no bash-4 floor.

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

# The same read, capped at <cap> bytes (#308, #315): bash reads a pipe a byte at a time, and
# a payload can carry a whole prompt or final message. A key past the cap is not seen.
# Bytes, not characters: a UTF-8 locale would count `read -n` in characters. The locale is
# put back on return; <stop-cmd> runs under C too. A cap that is no number reads nothing.
read_capped() {               # <cap> <stop-cmd...>
    payload="" chunk=""
    case "${1:-}" in ''|*[!0-9]*) return 1 ;; esac
    local LC_ALL=C cap=$1 deadline=$(( SECONDS + 2 )) left
    shift
    while left=$(( deadline - SECONDS )); [ "$left" -gt 0 ] && [ ${#payload} -lt "$cap" ]; do
        IFS= read -r -n $(( cap - ${#payload} )) -t "$left" chunk ||
            { payload="$payload$chunk"; break; }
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
# match. No array: 0 and 0.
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

# Is <pid> a live poller? A pid published in a tmux option outlives its process and the
# kernel reuses the number, so the name is checked before anything trusts it (AGENTS.md).
# `cockpit-tui poll` names itself cockpit-poll (PR_SET_NAME), as a board is a cockpit-tui too.
# tui/src/poll.rs's alive is the Rust twin, for the claim: keep the two in step.
poll_alive() {                # <pid>
    local comm=""
    case "$1" in ''|*[!0-9]*) return 1 ;; esac
    read -r comm 2>/dev/null < "/proc/$1/comm"
    [ "$comm" = cockpit-poll ]
}

# One poller per Claude config dir (#194): a pane's hooks run with the CLAUDE_CONFIG_DIR its
# claude uses, so a pane on another dir is polled against that dir's agents. The dir as claude
# got it, never normalised: two spellings of one dir are two pollers, which is harmless.
# Unset is the default dir and the slot @cockpit_poll_pid, as before; a dir's slot is
# @cockpit_poll_pid_<cksum>, beside @cockpit_poll_dir_<cksum> naming the dir it is for.
poll_key() {                  # <dir> -> "" for the default dir, else its cksum
    [ -n "$1" ] || return 0
    local k; k=$(printf '%s' "$1" | cksum 2>/dev/null) || return 1
    printf '%s' "${k%% *}"
}
poll_slot() { printf '@cockpit_poll_pid%s' "${1:+_$1}"; }    # <key>
# <dir> holds a control character, so it is neither recorded on a pane (cfg_arg) nor polled
# (start_poller). The class is the C locale's, bytes 0x00-0x1F and 0x7F, whatever the user's
# locale: a UTF-8 one adds C1 and U+2028/9. cockpit-tui's own part reads the same bytes
# (panestate's Own::from_env, #2112).
cfg_unrecordable() {          # <dir>
    local LC_ALL=C
    case $1 in *[[:cntrl:]]*) return 0 ;; esac
    return 1
}

# The config dir as a tmux argument to record on a pane, or 1 when it cannot be one. A control
# character would split the sweep's list-panes rows and PANE_FMT's tab-separated ones, so such
# a dir is not recorded (start_poller refuses it too): its pane is left on none, the default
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
# A config dir refused a poller, as its key's slot holds another dir (#194): "$KEY_CLASH <key>".
KEY_CLASH="config dirs share a poller key:"
# The words of start_poller's message when no poller can start, and those before each poller
# message: the shell's one copy of tui/src/poll.rs's E_CLAIM and E_SAY. A run.sh row pins them to
# poll.rs, as it pins KEY_CLASH, poll_slot's names and POLL_ERR_EMPTY.
E_CLAIM="cockpit-tui could not claim the slot for the poller"
E_SAY="tmux-cockpit: the agent view cannot poll:"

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
# the option holds exactly <message>, and poll_err_back unsets the option only then: a writer takes
# back its own message and never another's. The server compares, so a message written since the
# caller looked stays. <guard>, a format, must read 1 as well. Each message is one of ours, with no
# , # or }, which a format would read.
POLL_ERR_UNSET='set-option -gu @cockpit_poll_err'
poll_err_is() { REPLY="#{==:#{@cockpit_poll_err},$1}"; }    # <message>
poll_err_back() {             # <message> [<guard>]
    poll_err_is "$1"
    [ -z "${2:-}" ] || REPLY="#{?$2,$REPLY,0}"
    tmux if-shell -F "$REPLY" "$POLL_ERR_UNSET" 2>/dev/null
}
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

# Start a poller, detached (run-shell -b), so the caller never waits for it. Two starts at once
# are fine: the slot is a compare-and-set in the server and the loser exits. With a dir, the
# poller runs with CLAUDE_CONFIG_DIR set to it; without, with none, so the server's own value
# does not choose the dir for panes whose claude used the default. Every automatic start comes
# here, the sweeps' and a relayed notification's, so COCKPIT_NO_AUTOSTART in the caller's
# environment stops each of them (#1111). run-shell runs the command with /bin/sh, which sets
# the variables and then execs `cockpit-tui poll` (lib/tui.sh's COCKPIT_TUI_BIN) by its path,
# which writes each state in process (tui/src/panestate.rs, #2112). Never env: env reads a word that
# holds = before its command as a setting, and the install path may hold one (#1762). The export is
# written out, as POSIX leaves it unspecified whether an assignment before exec is exported.
start_poller() {              # [<config dir>]
    local cmd poll key have err is say rc=1 dir=${1:-}
    [ -z "${COCKPIT_NO_AUTOSTART:-}" ] || return 0
    # shellcheck source=tui.sh
    . "${BASH_SOURCE[0]%/*}/tui.sh" 2>/dev/null || return 0
    # A cockpit-tui that is missing (tui_state) or has no poll verb starts nothing: run-shell -b
    # would show its exit as "returned" on a pane in view mode, on each sweep with no live poller.
    # "poll" with three words, under bound as tui_check asks, is a usage exit 2 that starts nothing,
    # from this board and from one that still took a scripts folder (#2112).
    # A 124 (no answer), a 125 (tui_state caught it) or tui_stale's "unknown screen poll" refuses.
    # It writes E_CLAIM only while the option holds another text, a compare-and-set in the server.
    # It says it through dmsg only when a read just before found another text, so two sweeps one
    # after the other say it once; two at the same moment may both say it. The next poller
    # takes it back.
    if tui_state; then
        err=$(bound "$TUI_BOUND" "$COCKPIT_TUI_BIN" poll - - - 2>&1 >/dev/null)
        rc=$?
        case $rc in 124|125) ;; *) tui_stale "$rc" /dev/stdin <<< "$err" || rc=0 ;; esac
    fi
    if [ "$rc" != 0 ]; then
        poll_err_is "$E_CLAIM"; is="#{?$REPLY,0,1}"
        say=$(tmux display-message -p "$is" 2>/dev/null)
        poll_err_write "$E_CLAIM"
        tmux if-shell -F "$is" "$REPLY" 2>/dev/null
        [ "$say" != 1 ] || dmsg "$E_SAY $E_CLAIM" 2>/dev/null
        return 0
    fi
    poll="$(shq "$COCKPIT_TUI_BIN") poll"
    if [ -z "$dir" ]; then
        cmd="unset CLAUDE_CONFIG_DIR; exec $poll"
    else
        ! cfg_unrecordable "$dir" || return 0
        key=$(poll_key "$dir") && [ -n "$key" ] || return 0
        # Two dirs on one cksum share no slot: the second is refused, and said (#194).
        have=$(tmux show-option -gqv "@cockpit_poll_dir_$key" 2>/dev/null)
        if [ -n "$have" ] && [ "$have" != "$dir" ]; then
            tmux set-option -g @cockpit_poll_err "$KEY_CLASH $key" 2>/dev/null
            return 0
        fi
        # A dir that ends in ; keeps it through cockpit_key_arg: tmux reads an argument that ends
        # in ; as the end of its command, and the dir's own poller then found another dir in its
        # slot and refused it (#1908).
        [ -n "$have" ] ||
            tmux set-option -g "@cockpit_poll_dir_$key" "$(cockpit_key_arg "$dir")" 2>/dev/null
        cmd="export CLAUDE_CONFIG_DIR=$(shq "$dir") COCKPIT_POLL_KEY=$(shq "$key")"
        cmd="$cmd; exec $poll"
    fi
    # run-shell expands formats: a # in the install path or the dir must stay a #.
    tmux run-shell -b "$(fesc "$cmd")" 2>/dev/null
    return 0
}

# One poller runs on this server for each config dir in use (#448, #194). It binds a pane
# that shows a background job to that job, and a background job's hooks never touch tmux
# (#174), so nothing from a job can start it later: the sweeps (the load, and every window or
# pane change) do. Costs one tmux read and, with the poller alive, one /proc read; a server
# where a hook has seen a config dir (@cockpit_cfg_any) pays a list-panes for the dirs.
# The same read gives @cockpit_poll_err. A hook's message for a pane whose dir is not known, the
# control character's or the scrub's, is taken back once no pane holds its cause's mark (#1996):
# the pane that caused it has gone, and this sweep runs when a pane or window goes (#1978). The
# take-back's own if-shell reads every pane's mark, #{S:#{W:#{P:...}}} (tmux(1) FORMATS), so a
# hook that marks a pane meanwhile keeps its message. One more call, only while one is set.
ensure_poller() {
    local info pid every any err mark=""
    # COCKPIT_NO_AUTOSTART: start_poller refuses it (#1111); this return also skips the reads.
    [ -z "${COCKPIT_NO_AUTOSTART:-}" ] || return 0
    info='#{@cockpit_poll_pid}|#{@cockpit_bg_poll}|#{@cockpit_cfg_any}|#{@cockpit_poll_err}'
    info=$(tmux display-message -p "$info" 2>/dev/null) || return 0
    pid=${info%%|*}; info=${info#*|}; every=${info%%|*}; info=${info#*|}
    any=${info%%|*}; err=${info#*|}
    case "$err" in
        "$CFG_BAD") mark=$CFG_BAD_MARK ;;
        "$SCRUB_MSG") mark=$SCRUB_MARK ;;
    esac
    [ -z "$mark" ] ||
        poll_err_back "$err" "#{==:#{S:#{W:#{P:#{?#{==:#{@cockpit_cfg_unseen},$mark},x,}}}},}"
    [ "$every" = off ] && return 0
    poll_alive "$pid" || start_poller
    [ -n "$any" ] && ensure_dir_pollers
    return 0
}

# A poller for each config dir a pane's hook recorded, and the slot of a dir no pane holds
# any more taken back when its poller is gone: a compare-and-set, never a signal.
ensure_dir_pollers() {
    local dirs d key pid keys=" " line k
    dirs=$(tmux list-panes -a -F '#{@cockpit_cfg}' 2>/dev/null | sort -u)
    while IFS= read -r d; do
        [ -n "$d" ] || continue
        key=$(poll_key "$d") && [ -n "$key" ] || continue
        keys="$keys$key "
        pid=$(tmux show-option -gqv "$(poll_slot "$key")" 2>/dev/null)
        poll_alive "$pid" || start_poller "$d"
    done <<EOT
$dirs
EOT
    tmux show-options -g 2>/dev/null | while read -r line; do
        case "$line" in @cockpit_poll_pid_*) ;; *) continue ;; esac
        k=${line%% *}; k=${k#@cockpit_poll_pid_}; pid=${line#* }
        case "$keys" in *" $k "*) continue ;; esac
        poll_alive "$pid" && continue
        tmux if-shell -F "#{==:#{@cockpit_poll_pid_$k},$pid}" \
            "set-option -gu @cockpit_poll_pid_$k ; set-option -gu @cockpit_poll_dir_$k" 2>/dev/null
    done
    return 0
}

# <pane> shows an agent view (#174): its turn runs in a background worker that reports no
# state of its own, so the poller owns the pane's @panestate from here on. Marks the
# pane and makes sure one poller runs on this server. Costs one tmux read and, with the
# poller alive, one /proc read; the start is detached (run-shell -b) so the hook never waits.
mark_agentview() {            # <pane>
    local info view fg pid every scrub unseen cfg key arg="" bad="" dir=${CLAUDE_CONFIG_DIR:-}
    # A dir cfg_arg refuses is not used: the pane is the default dir's, and that poller starts.
    [ -z "$dir" ] || arg=$(cfg_arg "$dir") || { bad=1; dir=""; }
    key=$(poll_key "$dir") || return 0
    scrub_note
    info="#{@cockpit_agentview}|#{@cockpit_fg}|#{$(poll_slot "$key")}|#{@cockpit_bg_poll}"
    info="$info|$SCRUB_IF|#{@cockpit_cfg_unseen}|#{@cockpit_cfg}"
    info=$(tmux display-message -p -t "$1" "$info" 2>/dev/null) || return 0
    view=${info%%|*}; info=${info#*|}; fg=${info%%|*}; info=${info#*|}
    pid=${info%%|*}; info=${info#*|}; every=${info%%|*}; info=${info#*|}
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
    poll_alive "$pid" && return 0
    start_poller "$dir"
}
