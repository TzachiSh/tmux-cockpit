#!/usr/bin/env bash
# Sourced, never run. The required cockpit-tui (#199): where it is, how old it
# may be. It loads on builtins only, like vnum.sh: install.sh's fail rows use it. tui_check and
# hook_abi_ok fork timeout, through lib/bound.sh, only when they ask the board (#2152, #2666).

TUI_MIN=0.8.4
# shellcheck disable=SC2034  # read by tui-fetch: the release it installs is the floor
TUI_TAG=cockpit-tui-v$TUI_MIN
# Absolute or the plugin's own: a bare name is relative to whatever cwd the
# caller has, and tui-fetch would take it for its own directory (#243).
case ${COCKPIT_TUI_BIN:-} in
    /*) ;;
    *) COCKPIT_TUI_BIN=$(cd -P "${BASH_SOURCE[0]%/*}/../.." && pwd)/bin/cockpit-tui ;;
esac
# tui_state's answer starts empty in each script: a TUI_RC or TUI_VER this shell did not set is
# dropped, with its export attribute, so no script takes a parent's answer for its own (#2146).
# TUI_SHELL names the shell the answer belongs to. A second load in that shell keeps the answer,
# and a subshell shares $$, as it is the same run. None of the three is exported.
[ "${TUI_SHELL-}" = "$$" ] || { unset TUI_RC TUI_VER; TUI_SHELL=$$; }
# shellcheck source=vnum.sh
. "${BASH_SOURCE[0]%/*}/vnum.sh" || return 1
# shellcheck source=fmt.sh
. "${BASH_SOURCE[0]%/*}/fmt.sh" || return 1
# shellcheck source=bound.sh
. "${BASH_SOURCE[0]%/*}/bound.sh" || return 1

# The seconds cockpit-tui has to answer --version: the board's in tui_check (#2152), and a release
# binary's in tui-fetch before it installs one (#2166). It prints a constant (tui/src/main.rs), so
# an answer takes as long as a process start. hook_abi_ok's hook --abi at the load has the same
# bound (#2666). COCKPIT_TUI_BOUND is a test seam: tests/run.sh raises it, so a stub board's start
# on a loaded runner never meets it, and the rows about the bound set their own (#2804). Set, it
# must be a whole number above 0: any other value, empty included, stops the load with a line that
# names it, as 0 would lift the bound and a word would read as a board that will not run.
TUI_BOUND=${COCKPIT_TUI_BOUND-2}
case $TUI_BOUND in
    '' | *[!0-9]*) false ;;
    *) [ "$((10#$TUI_BOUND))" -gt 0 ] ;;
esac || {
    printf 'cockpit: COCKPIT_TUI_BOUND is "%s", not a whole number of seconds above 0\n' \
        "$TUI_BOUND" >&2
    return 1
}
# The seconds a board call that takes the saves folder's lock has: LOCK_WAIT (2 s,
# tui/src/layout.rs), the board's own wait for a lock another layout command holds, plus
# TUI_BOUND's 2 s that any board call gets. So the board's "another layout command held" answer
# comes before the bound ends it. Only for calls that take that lock: the load's layout pinned
# (#2666) and tm's offer (scripts/tm, #2688).
# shellcheck disable=SC2034  # read by cockpit.tmux and scripts/tm
TUI_LOCK_BOUND=4
# The seconds install.sh --check's reconcile row gives cockpit-tui subs reconcile, which reads the
# tail of every log in the hooks' subs folder (#2705). Measured on a release board: medians of
# 16 ms for 200 logs, 154 ms for 2000 and 739 ms for 10000 in RAM, 749 ms on disk warm, and
# 2.5 s on disk cold with the inodes cached (max 2.6 s). 10 s is about four times that worst
# healthy run: a person typed the check and can press ^C, so a false alarm costs more than the
# wait.
# shellcheck disable=SC2034  # read by install.sh
RECONCILE_BOUND=10

# Prints the version it found. 1: missing or will not run; 2: below TUI_MIN; 3: no answer to
# --version within TUI_BOUND seconds, which timeout ends with 124; 4: no timeout on PATH, so the
# board was not asked, which bound gives as 125 (#2154). The one answer to whether the board is
# too old (#1899). tui_state keeps it for the run, and the scripts that ask before a verb,
# agent-state's arms, hook_run and stale_fix read it there (#2109, #2146, #2155). The load, the
# doctor and cockpit-msg ask here once a run, and tui-fetch asks again after it installs a
# binary. tui_refusal words its code.
tui_check() {
    local v
    v=$(bound "$TUI_BOUND" "$COCKPIT_TUI_BIN" --version 2>/dev/null)
    case $? in 124) return 3 ;; 125) return 4 ;; esac
    v=${v##* }; v=${v#v}
    [ -n "$v" ] || return 1
    printf '%s\n' "$v"
    semver_ge "$v" "$TUI_MIN" || return 2
}
# tui_state: tui_check's answer, kept for the life of the shell (#2146). The first call runs
# tui_check and keeps its code in TUI_RC and the version in TUI_VER. A later call forks nothing.
# It returns TUI_RC. Call it plainly: inside $( ) both variables are lost with the subshell.
# Neither is exported, and the lib drops an inherited one as it loads, so a child script runs
# its own check. tm, the board, the panel, tmux-branch, tui_panes, tmux-open-path and
# tmux-review ask it before a verb, and workdir.sh and label.sh as they load, so both and every
# subshell after them read the kept answer and fork nothing.
# agent-state's account arms and its dir ask it before their verb, and hook_run
# and stale_fix after a refusal, so a run asks the board's --version once (#2155).
tui_state() {
    # shellcheck disable=SC2034  # TUI_VER: its callers pass it to tui_refusal
    [ -n "${TUI_RC:-}" ] || { TUI_VER=$(tui_check); TUI_RC=$?; }
    return "$TUI_RC"
}

# The hook ABI the scripts call cockpit-tui's `hook` with (epic #1618). tui/src/hook.rs's ABI
# holds the same number, and no test compares the two: change both together. A binary with no
# `hook`, or with another
# number, refuses every hook verb the scripts move to it. 35 since the state verbs
# note an answer the person has not looked at (#3482), 34 before it since each ask in @panestate_ask has a mark of its call
# (#3477), 33 before it since tool-batch came and @panestate_ask
# is a list (#3477), 32 before it since a full @cockpit_behind
# keeps its newest tasks (#3478), 31 before it since msg back, which the
# mod calls, marks what it names as told, msg untold takes that back, and SessionEnd leaves no wakes (#3473), 30 before it since needs-input
# waits for the board's answer to a finished plan too (#3467), 29 before it since session
# reads @cockpit_numbers, what its claude named, and its reminder has words on them (#3439), 28 before it since session writes @cockpit_rl_from
# for a new session, so its limits count from the first answer (#3238), 27 before it since statusline
# writes @cockpit_pr, the branch's pull request (#3439), 26 before it since hook_run hands needs-input's
# stdout on too, the board's answer to an ask (#1507), 25 before it since the state verbs mark a claude
# with a key or token of its own (#3408), 24 before it since session keeps where its claude takes messages,
# sub-end sweeps the message store, and a start note names no message (#3406), 23 before it since session's words on the
# pane's name ask for no command, and a prompt asks only where Claude Code runs it without a question (#3404),
# 22 before it since session keeps @cockpit_desc_at and asks after a
# description 30 minutes old too (#3281), 21 before it since the state verbs write behind, @cockpit_turn
# and @cockpit_behind, and no count of held tasks (#3238), 20 before it since statusline writes @cockpit_rl_from, and the
# limits only for the login (#3254), 19 before it since post-tool and session keep the skills and
# MCP servers a session used, for the toolbar (#3238), 18 before it since session asks no claude for a name or a
# description at a prompt (#3230), 17 before it since session asks for a pane's name and description
# and sub-reconcile gives those left out (#3112), 16 before it since launch prints the test that agent-state's own
# writes start with (#3070), 15 before it since statusline draws agent-context's
# line and makes its writes, in place of acct-note, gone (#1627), 14 before it since the session verb keeps or
# takes off the pane's description too, and says a branch change since it (#3064), 13 before it since the session verb keeps
# or takes off the name an agent gave the pane, and says it in the start note (#3064), 12 before it
# since the session verb writes @cockpit_sandboxed on the pane (#3043), 11 before it since acct-note keeps an account's
# closing edge in accounts/<name>.due (#2952), 10 before it since hook_run hands session's stdout
# on too, the start note of a resume or a /clear (#2672), 9 before it since hook_run hands
# sub-reconcile's stdout on to its caller, the one line of hook JSON a plugin plans (#2112), 8
# before it since sub-idle writes TeammateIdle's wake through the pane-state plugin, in place of
# agent-state's wake, gone (#2112), 7 before it since Stop's session id moved from review-gate's
# session-id, gone, into the session plugin under sub-reconcile (#2112).
HOOK_ABI=35
# hook_abi_ok: 0 when the binary answers `hook --abi` with HOOK_ABI within TUI_BOUND seconds, 1
# for any other answer or a failed call, 3 for no answer within the bound, which timeout ends with
# 124, and 4 with no timeout on PATH, which bound gives as 125: tui_check's codes for those two.
# The load words 1 with tui_build and install.sh --check with TUI_ABI_MSG, and both word 3 with tui_silent and 4 with
# tui_refusal (#2666). They ask it after tui_check gave 0, so timeout was on PATH a moment before.
hook_abi_ok() {
    local a
    a=$(bound "$TUI_BOUND" "$COCKPIT_TUI_BIN" hook --abi 2>/dev/null)
    case $? in 124) return 3 ;; 125) return 4 ;; esac
    [ "$a" = "$HOOK_ABI" ]
}
# The fix for a binary that meets TUI_MIN and refuses HOOK_ABI (#1949), which the doctor gives. Unpinned, tui-fetch keeps a binary that meets TUI_MIN, whatever ABI
# it answers, so the fix is a build from this tree.
# shellcheck disable=SC2034  # read by install.sh
TUI_ABI_MSG="cockpit-tui is not on the plugin's hook ABI $HOOK_ABI: run make tui"

# tui_glyphs reads @cockpit_icons into TUI_GLYPHS, and tui_glyphs_export passes it on as the
# binary's COCKPIT_GLYPHS, quoted, one word with its spaces, and nothing when it is unset. The
# binary reads only its environment (#293). A caller that starts the binary in a loop reads once
# before it and exports in the subshell that execs the binary (#1969).
tui_glyphs() { TUI_GLYPHS=$(tmux show-option -gqv @cockpit_icons 2>/dev/null); }
tui_glyphs_export() { [ -z "$TUI_GLYPHS" ] || export COCKPIT_GLYPHS="$TUI_GLYPHS"; }

# pinned_fields <answer>: cockpit-tui layout pinned's answer, its save's layout list line, as
# $(...) leaves it (#1827): one line of four tab-separated fields, none empty. Sets PIN_SAVE,
# PIN_AGE and PIN_WHAT from the first, third and fourth. 1 for any other answer, with REPLY the
# words that name it, its control characters as spaces so the words stay one line: cockpit.tmux's
# first-start line is then those words, and tm's offer says them and offers nothing.
pinned_fields() {
    local r
    case $1 in
        *$'\n'*|*$'\t'*$'\t'*$'\t'*$'\t'*) ;;
        ?*$'\t'?*$'\t'?*$'\t'?*)
            r=${1#*$'\t'}; r=${r#*$'\t'}
            # shellcheck disable=SC2034  # read by cockpit.tmux and scripts/tm
            PIN_SAVE=${1%%$'\t'*} PIN_AGE=${r%%$'\t'*} PIN_WHAT=${r#*$'\t'}
            return 0 ;;
    esac
    REPLY="cockpit-tui layout pinned's answer is not a save line: ${1//[[:cntrl:]]/ }"
    return 1
}

# hook_run <verb>: the verb in cockpit-tui's hook, the hook's payload on stdin (#1621). The thin
# entry: never an exec of the caller's shell, which reads how the verb ended. The binary's stdout is
# dropped, but sub-reconcile's, session's and needs-input's, which go on to the caller's stdout
# through fd 3 as the one line of Claude Code's hook JSON a plugin planned
# (tui/src/hook/dispatch.rs, #2112, #2672, #1507), and statusline's, the status line (#1627). The $(...) execs the binary for those, so
# no second bash sleeps beside needs-input's wait. Its stderr is read into a variable. The rule of which
# verb's stdout passes lives here alone (#2112). Its return is the contract (#1992): 0 when the verb did its work,
# 4 when the claude above the hook is nested, a claude -p that the pane's claude runs, and 1 on any
# fault. Exit 4 is shown nowhere. Each caller exits 0 whatever it gets, since Claude Code reads a
# hook's exit 2 as a block. Any other exit but 0 is shown on the client on each call in tmux: until
# it is dealt with the verb writes nothing. From a binary that meets TUI_MIN, exit 3, another ABI or
# verb, gets stale_fix's line. An exit above 128 that kill -l names is a death by that signal, as the
# verb's exit set is closed (tui/src/hook.rs): the log gets it with the signal's number and name and
# the first line of its stderr, when there is one (#2120). kill -l runs in a subshell, on that
# path alone. An exit 2 that tui_stale reads as an older board's gets stale_fix's line, make tui
# (#1987). Any other exit, exit 1 the verb's own failure (Exit::Failed) among them, is logged with
# that line of stderr, and with none its words end at the exit (#1986, #2124). The client is then told
# that the state may be old, in hook_broke's words.
# err_line makes that line's control characters spaces, so it stays one line. Every exit from a
# binary tui_state refuses gets stale_fix's line (#1949, #2099): tui_refusal's line, for one below
# TUI_MIN (0.6.0 to 0.8.3 on ABI 12), which tui-fetch replaces, for one that is missing or whose
# --version fails, and for one not asked with no timeout on PATH (#2154). Each check reads
# tui_state, so a refusal asks --version once, whichever checks it reaches (#2155). No tmux call
# otherwise. The verb runs with COCKPIT_LOG set to the log lib/hook.sh's hook_log names, so its
# faults and cut reads go there (#2699). For this call alone: with no log named COCKPIT_LOG stays
# as it was.
hook_run() {
    local rc said err msg='' sig what
    if hook_log; then local -x COCKPIT_LOG=$REPLY; fi
    case $1 in
        sub-reconcile|session|needs-input|statusline) { said=$(exec "$COCKPIT_TUI_BIN" hook --abi "$HOOK_ABI" "$1" 2>&1 >&3 3>&-); } 3>&1 ;;
        *) said=$("$COCKPIT_TUI_BIN" hook --abi "$HOOK_ABI" "$1" 2>&1 >/dev/null) ;;
    esac && return 0
    rc=$?
    [ "$rc" != 4 ] || return 4
    err_line "$said"
    err=$REPLY
    if [ "$rc" = 3 ] && tui_state; then
        stale_fix
    elif [ "$rc" -gt 128 ] && sig=$(kill -l "$rc" 2>/dev/null) && [ -n "$sig" ] &&
        tui_state; then
        msg="exited $rc, signal $((rc - 128)) (SIG$sig)${err:+: $err}"
    elif ! tui_stale "$rc" /dev/stdin <<< "$said" && tui_state; then
        msg="exited $rc${err:+: $err}"
    else
        stale_fix
    fi
    # the status line's writes are the context, the limits and the title
    case $1 in statusline) what="an agent's numbers may be old" ;; *) what='' ;; esac
    if [ -n "$msg" ]; then hook_broke "cockpit-tui hook $1 $msg" "$what"; else hook_fault "$REPLY"; fi
    return 1
}

# The fix for a cockpit-tui that is missing, silent on --version or older than TUI_MIN (#1739,
# #2152). The load hint names it
# in the plugin's folder. tui_refusal gives it as TUI_HOW for those three, which its line and
# install.sh --check's cockpit-tui row print.
# Unpinned, tui-fetch keeps a binary that
# meets TUI_MIN, so one on another hook ABI gets TUI_ABI_MSG's fix instead (#1951), and a board
# that sends a verb the plugin does not know gets make tui (cockpit-board).
TUI_FIX="run make tui, or scripts/tui-fetch (prefix U does it only with @cockpit_tui_fetch on)"

# tui_build: the line for a board that meets TUI_MIN and still answers as one older than the plugin (#1987),
# or on another hook ABI, in REPLY.
# Unpinned, tui-fetch keeps a board that meets TUI_MIN, so the fix is a build from this tree.
tui_build() { plugin_word; REPLY="cockpit-tui is too old. Run make tui in $REPLY"; }
# tui_ended WHAT RC: a picker that ended with a status of no answer, after it said why on stderr. The
# line in REPLY says what to do about it.
tui_ended() { REPLY="cockpit: $1 exited $2, for the reason above. Open it again, and if that fails too, run ./install.sh --check"; }
# tui_silent VERB: a board that gave no answer to VERB within TUI_BOUND, which bound ends with 124:
# TUI_WHY names it by its path and the bound, TUI_HOW is TUI_FIX, and REPLY is the line. It words
# the silence of the verbs bound by TUI_BOUND: tui_refusal's 3 (--version), hook_abi_ok's 3 (hook
# --abi) at the load and in install.sh --check's cockpit-tui row (#2666), and the doctor's
# layout-save row (layout every, #2255). accounts_unread (lib/claudedir.sh) words accounts dirs'
# silence as a drive's, through folder_silent, and pane_no_dir words workdir's own bound,
# WORKDIR_BOUND, with no rebuild hint: a slow workdir is no sign of an old board (#2640).
tui_silent() {
    TUI_WHY="cockpit-tui at $COCKPIT_TUI_BIN did not answer $1 within $TUI_BOUND s"
    TUI_HOW=$TUI_FIX
    plugin_word
    REPLY="cockpit-tui didn't answer. Try again, or run make tui in $REPLY"
}
# folder_silent FOLDER SECS: a read of FOLDER, named in words, that gave no answer within SECS,
# which bound ends with 124. REPLY is the line and FOLDER_FIX the cause: the board answered
# --version first, so the drive is the likely cause, not the board (#2705). Each caller adds its
# own next step: install.sh --check's reconcile row after FOLDER_FIX, and after REPLY
# accounts_unread's no-answer words (lib/claudedir.sh) and tm's restore offer, which do not use FOLDER_FIX.
folder_silent() {
    REPLY="no answer from $1 in $2 s"
    # shellcheck disable=SC2034  # read by install.sh
    FOLDER_FIX="the drive under it may be slow or stuck"
}
# tui_refusal CODE [VERSION]: the one rule from tui_check's code to words (#2099, #2102). TUI_WHY
# says what is wrong and TUI_HOW is the fix, for the doctor, and REPLY is the line a message shows, with the
# command to paste. One below
# TUI_MIN (2), which tui-fetch replaces, is older than the plugin, with VERSION and TUI_MIN when
# the caller gives the version. One that is missing or will not run (1) is that no cockpit-tui
# runs at its path. One that gave no answer within TUI_BOUND (3) is named by its path and the
# bound (#2152). The fix for those three is TUI_FIX. With no timeout on PATH (4) the board was not
# asked, and the fix is BOUND_FIX, since a build leaves the box with no timeout (#2154). tm,
# cockpit-msg, cockpit-board, cockpit-panel, tmux-branch, tmux-open-path (#2109), tmux-review and
# its deliver, review-gate, tmux-rename and pane_no_dir (#2146), and stale_fix print REPLY.
# The load hint prints REPLY too. install.sh's doctor rows put TUI_WHY and TUI_HOW in their
# columns. tui-fetch's refused close puts TUI_WHY after the build it installed (#2205).
# shellcheck disable=SC2034  # TUI_WHY and TUI_HOW are read by install.sh and tui-fetch
tui_refusal() {
    TUI_HOW=$TUI_FIX
    plugin_word /scripts/tui-fetch
    case ${1:-} in
        2) TUI_WHY="cockpit-tui${2:+ $2} is older than the plugin${2:+, which needs $TUI_MIN}"
           REPLY="cockpit-tui is too old. Run $REPLY" ;;
        3) tui_silent --version ;;
        4) TUI_WHY="$BOUND_MISS, so cockpit-tui at $COCKPIT_TUI_BIN was not asked --version"
           TUI_HOW=$BOUND_FIX
           REPLY="the command timeout is missing. Install the package coreutils" ;;
        *) TUI_WHY="no cockpit-tui runs at $COCKPIT_TUI_BIN"
           REPLY="cockpit-tui is missing. Run $REPLY" ;;
    esac
}
# stale_fix: the fix for a board that answered as one older than the plugin, or that tui_state
# refused, in REPLY: tui_build's line for one that meets TUI_MIN, and tui_refusal's line for any
# other, so a board that has gone missing is not told it is older (#2099). It reads the answer
# tui_state keeps for the run, so after a check it forks nothing (#2155). tm, tmux-branch,
# tmux-open-path, hook_run, and agent-state's account arms and its dir print it.
stale_fix() {
    local c
    tui_state
    c=$?
    if [ "$c" = 0 ]; then tui_build; else tui_refusal "$c"; fi
}
# A cockpit-tui older than the plugin exits 2 and says "unknown screen <name>"
# on stderr (tui/src/main.rs), or "pick: unknown argument <flag>" when the screen
# is old but the flag is new (tui/src/pick.rs), or "accounts: usage: ..." when accounts is old but
# the verb a caller gives it is new (tui/src/fleet.rs, #2087), or "cockpit-tui: workdir [--source]
# needs one pane id like %3", the whole line, when workdir has no --set (#2118), or layout's usage
# when layout has no every (#2255), or "cockpit-tui: settings takes no argument", the whole line, when
# settings has no check (#3119), or state's usage, the whole line, when state has no request
# (#2112). Exit 2 alone is not enough: pick also exits 2 when stdout is gone. Wrappers capture
# stderr to a file, replay it, then ask here; hook_run, agent-state's account arms and dir,
# review-gate --concede and tui_failed hand what they read in on /dev/stdin, by a here-string.
# tui_stale RC ERRFILE: 0 when RC is 2 and ERRFILE has one of the lines above. The accounts usage
# counts only because its callers, agent-state's account arms, tm's accounts picker and
# accounts_unread (accounts dirs, #2062), give words a current board takes. So does
# workdir's: its caller, agent-state's dir, gives workdir --set, and a current board's usage line
# reads otherwise. So does layout's: its caller, install.sh's layout-save row, gives layout every
# one value, which a current board never answers with usage. So does state's: its caller,
# agent-state's request, gives state <verb> %N for a verb a current board takes, which it never
# answers with usage, and the current board's usage line names each verb, so the six lines
# match only an older board: one with recount and sweep alone, one with running alone, one from
# before turn-start, whose last verb is wake (#2799), one from before auto, whose last verb is
# turn-start (#2806), one from before retry, whose last verb is auto (#2673), and one from before typed (#3477). No release
# prints any: up to 0.8.5-rc.4 a board has no state verb and says unknown screen. A board below
# TUI_MIN runs no verb to answer: tui_check refuses it first (#1899).
tui_stale() {
    local l
    [ "${1:-}" = 2 ] && [ -r "${2:-}" ] || return 1
    while IFS= read -r l || [ -n "$l" ]; do
        case $l in
            "cockpit-tui: unknown screen "*|"cockpit-tui: pick: unknown argument "*) return 0 ;;
            "cockpit-tui: accounts: usage: "*) return 0 ;;
            "cockpit-tui: settings takes no argument") return 0 ;;
            "cockpit-tui: workdir [--source] needs one pane id like %3") return 0 ;;
            "usage: cockpit-tui layout save "*) return 0 ;;
            "usage: cockpit-tui state recount %N | state sweep [SEQ]") return 0 ;;
            "usage: cockpit-tui state recount %N | state sweep [SEQ] | state running %N") return 0 ;;
            "usage: cockpit-tui state recount %N | state sweep [SEQ] | state running|needs-input|error|done|off|interrupted|input-ended|wake %N") return 0 ;;
            "usage: cockpit-tui state recount %N | state sweep [SEQ] | state running|needs-input|error|done|off|interrupted|input-ended|turn-start %N") return 0 ;;
            "usage: cockpit-tui state recount %N | state sweep [SEQ] | state running|needs-input|error|done|off|interrupted|input-ended|turn-start|auto %N") return 0 ;;
            "usage: cockpit-tui state recount %N | state sweep [SEQ] | state running|needs-input|error|done|off|interrupted|input-ended|turn-start|auto|retry %N") return 0 ;;
        esac
    done < "$2"
    return 1
}
# tui_panes NAMES: cockpit-tui panes NAMES (#2718), the one pane listing by named fields, in
# PANE_ROWS: one row per pane, its fields joined by \x1f. A board tui_state refuses runs no verb,
# and REPLY is tui_refusal's line. A failed call gives tui_failed's line in REPLY: stale_fix's for a
# board older than the plugin, one with no panes, else the verb's own words, such as an empty agent
# list or a listing tmux cut at each read, from the verb's stderr. Either way it returns 1 and the
# caller says REPLY. stderr goes to a temp file of its own (own_tmpfile, which the caller loads
# with lib/tmpdir.sh), removed before it returns, so no line on it becomes a row. It arms no
# trap: each caller arms cleanup_traps before the call, with a function that runs tui_panes_rm,
# so a signal during the call leaves nothing (#2209). writes_elsewhere and
# agent-state's account-mod held arm it with tui_panes_rm, and the board with board_rm.
# Call it plainly: inside $( ) both variables are lost with the subshell. writes_elsewhere and
# account-mod held say REPLY on their stderr, the board's kill in its log
# and its resume in its note.
tui_panes_err=''
# tui_panes' one remover: the file tui_panes_err names, from tui_panes and from the EXIT trap.
tui_panes_rm() { [ -z "$tui_panes_err" ] || rm -f -- "$tui_panes_err"; tui_panes_err=''; }
tui_panes() {
    local out rc
    if ! tui_state; then
        tui_refusal "$TUI_RC" "$TUI_VER"
        return 1
    fi
    if ! own_tmpfile tui_panes_err; then
        tmp_refused
        return 1
    fi
    out=$("$COCKPIT_TUI_BIN" panes "$1" 2>"$tui_panes_err")
    rc=$?
    if [ "$rc" != 0 ]; then
        tui_failed "$rc" "panes $1" "$(<"$tui_panes_err")"
        tui_panes_rm
        return 1
    fi
    tui_panes_rm
    # shellcheck disable=SC2034  # read by writes_elsewhere, account-mod held and the board's kill and resume
    PANE_ROWS=$out
}
# tui_failed RC VERB ERR: the words for a board whose VERB (its words after the path) exited RC
# with ERR on its stderr, in REPLY, for hook_fault. stale_fix's line for an answer tui_stale reads
# as a board older than the plugin, and for a board tui_state refuses. Otherwise that cockpit-tui failed,
# with ERR's first line (err_line), or VERB and RC when there is none. agent-state's state
# verbs say it (#2112), and tui_panes (#2718).
tui_failed() {
    if ! tui_stale "$1" /dev/stdin <<< "$3" && tui_state; then
        err_line "$3"
        REPLY=${REPLY#cockpit-tui: }
        REPLY="cockpit-tui failed: ${REPLY:-$2 exited $1}. Try again, or press prefix R"
    else
        stale_fix
    fi
}

# popup_fit SCREEN TARGET CLIENT_WIDTH CLIENT_HEIGHT [SESSIONS]: the columns and rows of SCREEN's popup, its border
# counted, into w and h, and the client's free rows into free, by cockpit-tui popup-size, the one size rule
# (#3238). A popup keeps its size from the opening, so each launcher asks here before popup_open. The user's
# two options are read now, never at the load, so a new size counts at once (#3114). The rows of the status bar in TARGET's session are left out: tmux master
# refuses a popup higher than the window (cmd-display-menu.c:495 at a73616d7), so there a popup as high as
# a phone would not open. 1, with the reason in REPLY, when the client has no size, the
# board can't be asked, or an option is no size: then no popup opens, and the caller says REPLY.
# shellcheck disable=SC2034  # key-popup reads free
popup_fit() {
    local said rc v
    popup_client_size "$3" "$4" || return 1
    # The answer ends in the version, so the board's age is checked with no call of its own: each program
    # started here holds the popup back by 2 to 4 ms. One built before the free rows were there leaves v empty.
    said=$(bound "$TUI_BOUND" "$COCKPIT_TUI_BIN" popup-size "$1" "$2" "$3" "$4" ${5:+"$5"} 2>&1)
    rc=$?
    case $rc in
        0) read -r w h free v <<< "$said"
           semver_ge "$v" "$TUI_MIN" && return 0
           stale_fix ;;
        1) REPLY="the window didn't open: $said" ;;
        124) tui_silent popup-size ;;
        *) tui_failed "$rc" popup-size "$said" ;;
    esac
    return 1
}

# client_fit SCREEN CLIENT PANE: popup_fit for a launcher that no key gave the size of CLIENT, a client of
# PANE's session.
client_fit() {
    local size
    size=$(marked_read display-message -p -c "$2" -t "$3" '#{client_width} #{client_height}') ||
        { popup_client_size '' ''; return 1; }
    popup_fit "$1" "$3" "${size% *}" "${size#* }"
}

# The file of the saved settings (#3129), in the folder that `store::xdg_dir` of cockpit-tui takes: an
# XDG_CONFIG_HOME that is no full path does not count, and cockpit-tui says so at the load.
# shellcheck disable=SC2034 # cockpit.tmux reads cockpit_xdg_wrong
cockpit_saved_file() {        # -> REPLY, cockpit_xdg_wrong (1 or empty)
    cockpit_xdg_wrong=
    case "${XDG_CONFIG_HOME:-}" in
        /*) REPLY=$XDG_CONFIG_HOME ;;
        '') REPLY=${HOME:-}/.config ;;
        *)  REPLY=${HOME:-}/.config; cockpit_xdg_wrong=1 ;;
    esac
    REPLY+=/tmux-cockpit/settings.json
}
