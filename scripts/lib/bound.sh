#!/usr/bin/env bash
# bound <secs> <cmd> [args...]: cmd under coreutils' timeout (#746). With no timeout on PATH it
# runs nothing and returns 125, and a caller that says why says BOUND_MISS, with BOUND_FIX where it
# gives a fix (#2154). 125 means only that: timeout passes on its command's own exit and gives 125
# when it fails itself, so a 125 from it comes back as 1, a call that failed. timeout is looked up
# at each call. Sourced, never run, and loads on builtins only.
# shellcheck disable=SC2034  # read by the callers
BOUND_MISS="no timeout on PATH"
# shellcheck disable=SC2034  # read by tui_refusal
BOUND_FIX="install coreutils, or put its timeout on PATH"
bound() {                     # <secs> <cmd> [args...]
    local rc
    command -v timeout >/dev/null 2>&1 || return 125
    timeout "$@"; rc=$?
    [ "$rc" != 125 ] || rc=1
    return "$rc"
}
# bound_tmux <secs> <tmux args...>: one tmux read under bound. REPLY is the answer, its last
# newlines dropped as $(...) drops them, and the return is tmux's exit, 124 for no answer in
# <secs>, 125 for no timeout on PATH. bound inside a $(...) is no bound for tmux: a tmux client
# hands the server a copy of its stdout, so the $(...) waits for a stopped server to close that
# copy, long after the client is killed (#2901, #2905). So the answer is read line by line and ends
# at a line written after tmux is gone, which holds a word made for this call and tmux's exit. A
# read that never gets that line ends 2 s past the bound, as no answer. For reads only: a write
# that got no answer may still land.
bound_tmux() {                # <secs> <tmux args...>
    local l out='' rc=124 end="end-$RANDOM$RANDOM$RANDOM" deadline=$((SECONDS + $1 + 2)) left
    while left=$((deadline - SECONDS)); [ "$left" -gt 0 ] && IFS= read -r -t "$left" l; do
        case $l in "$end "*) rc=${l#"$end "}; break ;; esac
        out+=$l$'\n'
    done < <(bound -k 1 "$1" tmux "${@:2}" 2>/dev/null
             printf '\n%s %s\n' "$end" "$?")
    while case $out in *$'\n') true ;; *) false ;; esac; do out=${out%$'\n'}; done
    REPLY=$out
    [ "$rc" != 137 ] || rc=124     # bound's KILL
    return "$rc"
}
# tmux_unread <exit>: why a read under RUNNING_BOUND got no answer, from bound_tmux's exit, in
# UNREAD_WHY. UNREAD_FIX is the fix, "" when only asking again helps. 1 for any other exit.
RUNNING_BOUND=2
# shellcheck disable=SC2034  # UNREAD_FIX is read by the callers
tmux_unread() {
    case $1 in
        124) UNREAD_WHY="the tmux server gave no answer in $RUNNING_BOUND s" UNREAD_FIX='' ;;
        125) UNREAD_WHY="the tmux server was not asked: $BOUND_MISS" UNREAD_FIX=$BOUND_FIX ;;
        *) return 1 ;;
    esac
}
# running_tmux: REPLY is the version of the tmux server that runs. After an upgrade the old server
# runs on, and it is the one that has the old faults (#2995). 2 when no server runs. 1 when one did
# not say, with tmux_unread's why and fix: it was not asked or did not answer, or it gave three
# empty answers, as a busy server cuts one to "" (docs/troubleshooting.md).
running_tmux() {
    local i rc
    for i in 1 2 3; do
        bound_tmux "$RUNNING_BOUND" display-message -p '#{version}'; rc=$?
        if [ "$rc" != 0 ]; then
            tmux_unread "$rc" || return 2
            return 1
        fi
        [ -z "$REPLY" ] || return 0
    done
    UNREAD_WHY="the tmux server's answers were empty" UNREAD_FIX=''
    return 1
}
