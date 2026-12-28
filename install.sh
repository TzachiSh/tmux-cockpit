#!/usr/bin/env bash
# tmux-cockpit installer.
#   ./install.sh            symlink the commands into ~/.local/bin, fetch cockpit-tui
#   ./install.sh --uninstall  remove only the symlinks that point back here
#   ./install.sh --check      the doctor: one row per thing that can be wrong
#   ./install.sh --hooks [--dry-run]  merge examples/claude-hooks.json into Claude Code's
#                                     settings.json ($CLAUDE_CONFIG_DIR, else ~/.claude),
#                                     set its statusLine where it has none, and install
#                                     the cockpit-events mod (docs/mod.md)
#   ./install.sh --hooks --wrap-statusline [--dry-run]  the same, and a statusLine of the user's own
#                                     runs after cockpit's agent-context, on its stdout (#2115)
#   ./install.sh --hooks --only=<hooks|statusline|mod> [--dry-run | --seen=<sum>]  that part alone:
#                                     no link, no download. --seen: stop when settings.json is not
#                                     the one whose sum the dry run printed (#3168)
#   ./install.sh --check --entries    the doctor's hooks, statusline and mod rows for the one Claude
#                                     folder, by tabs: level, row, found, fix, the part a repair takes.
#                                     With --only=hooks or --only=statusline claude is not asked, and
#                                     the mod has no row unless it waits for the hooks
#   ./install.sh --uninstall --hooks [--dry-run]  also remove exactly what --hooks added
#   ./install.sh --hooks --remove [--dry-run]     remove only what --hooks added, keep the links
set -uo pipefail

# Resolved (-P), so the uninstall guard matches links made through a symlinked checkout.
# The plugin root holds the REAL file: `me` follows any chain of links, a relative
# target read from its own link's folder (#1290).
me=${BASH_SOURCE[0]}; case $me in (*/*) ;; (*) me=./$me ;; esac
[ -L "$me" ] && me=$(n=0
    while [ -L "$me" ] && [ $((n += 1)) -le 40 ] && t=$(readlink "$me"); do
        case $t in (/*) me=$t ;; (*) me=${me%/*}/$t ;; esac; done; printf %s "$me")
DIR="$(cd -P "$(dirname "$me")" && pwd)"
BIN="${XDG_BIN_HOME:-${HOME:-}/.local/bin}"
if [ -z "${XDG_BIN_HOME:-}" ] && [ -z "${HOME:-}" ]; then
    printf 'HOME is not set and XDG_BIN_HOME is not set; cannot pick an install directory\n' >&2
    exit 1
fi
COMMANDS=(tm tmux-branch tmux-open-path)

USAGE='usage: install.sh [--check] [--uninstall] [--hooks [--dry-run]]
       install.sh --hooks --wrap-statusline [--dry-run]  also wrap your own statusLine
       install.sh --hooks --only=<hooks|statusline|mod> [--dry-run | --seen=<sum>]  that part alone
       install.sh --check --entries [--only=<part>] what --check says of these three, by tabs
       install.sh --uninstall --hooks [--dry-run]   also drop cockpit'"'"'s hooks, statusLine and mod
       install.sh --hooks --remove [--dry-run]      drop only what --hooks added, keep the links'
uninstall=0; hooks=0; dry=0; check=0; remove=0; wrap=0; links=1; only=''; seen=''; entries=0
for a in "$@"; do case "$a" in
    "") ;;
    -h|--help) printf '%s\n' "$USAGE"; exit 0 ;;
    --uninstall) uninstall=1 ;;
    --remove)    remove=1 ;;
    --check)     check=1 ;;
    --hooks)     hooks=1 ;;
    --wrap-statusline) wrap=1 ;;
    --dry-run)   dry=1 ;;
    --only=hooks|--only=statusline|--only=mod) only=${a#*=} ;;
    --seen=?*)   seen=${a#*=} ;;
    --entries)   entries=1 ;;
    *) printf 'unknown option: %s\n\n%s\n' "$a" "$USAGE" >&2; exit 2 ;;
esac; done
# Flag combinations that would silently ignore one half are refused.
[ "$check" -eq 1 ] && [ $((uninstall + hooks + dry + wrap)) -gt 0 ] && {
    printf -- '--check runs alone\n\n%s\n' "$USAGE" >&2; exit 2; }
[ "$remove" -eq 1 ] && [ "$hooks" -eq 0 ] && { printf -- '--remove needs --hooks\n' >&2; exit 2; }
[ "$remove" -eq 1 ] && [ "$uninstall" -eq 1 ] && { printf -- '--remove removes only what --hooks added; --uninstall --hooks removes the links too, use one\n' >&2; exit 2; }
[ "$wrap" -eq 1 ] && [ "$hooks" -eq 0 ] && {
    printf -- '--wrap-statusline needs --hooks\n' >&2; exit 2; }
[ "$wrap" -eq 1 ] && [ $((remove + uninstall)) -gt 0 ] && {
    printf -- '--wrap-statusline goes with a merge, and a removal takes the wrap off\n' >&2
    exit 2; }
# --hooks --remove: the hook removal below, with the links left alone.
[ "$remove" -eq 1 ] && { uninstall=1; links=0; }
# --only: the merge below for that part, with no link and no download.
[ -n "$only" ] && links=0
[ "$entries" -eq 1 ] && [ "$check" -eq 0 ] && { [ -z "$only" ] || [ "$dry" -eq 0 ]; } && {
    printf -- '--entries needs --check, or --only with --dry-run\n' >&2; exit 2; }
[ -n "$only" ] && [ "$hooks$uninstall$remove" != 100 ] && [ "$check$entries" != 11 ] && {
    printf -- '--only goes with a --hooks merge\n' >&2; exit 2; }
[ "$wrap" -eq 1 ] && [ -n "$only" ] && [ "$only" != statusline ] && {
    printf -- '--wrap-statusline changes the statusLine, not the %s\n' "$only" >&2; exit 2; }
[ -n "$seen" ] && { [ -z "$only" ] || [ "$dry" -eq 1 ]; } && {
    printf -- '--seen goes with --only and a write\n' >&2; exit 2; }
[ "$dry" -eq 1 ] && [ "$hooks" -eq 0 ] && { printf -- '--dry-run needs --hooks\n' >&2; exit 2; }


# ---------------------------------------------------------------- doctor ----
# shellcheck source=scripts/lib/vnum.sh
. "$DIR/scripts/lib/vnum.sh" || exit 1
# shellcheck source=scripts/lib/confline.sh
. "$DIR/scripts/lib/confline.sh" || exit 1
# shellcheck source=scripts/lib/tui.sh
. "$DIR/scripts/lib/tui.sh" || exit 1
# shellcheck source=scripts/lib/eol.sh
. "$DIR/scripts/lib/eol.sh" || exit 1
# shellcheck source=scripts/lib/claudedir.sh
. "$DIR/scripts/lib/claudedir.sh" || exit 1
# shellcheck source=scripts/lib/tmpdir.sh
. "$DIR/scripts/lib/tmpdir.sh" || exit 1
# shellcheck source=scripts/lib/hook.sh
. "$DIR/scripts/lib/hook.sh" || exit 1
# shellcheck source=scripts/lib/resurrect.sh
. "$DIR/scripts/lib/resurrect.sh" || exit 1

# The exit is the worst row: 0 ok or skip, 1 warn, 2 fail. skip is 0 because a
# bare shell cannot answer some rows.
worst=0
# Under --entries a row goes to a program, which also reads the last field: what --only takes to put
# the row right, wrap for --only=statusline --wrap-statusline, mod-off for --only=mod on a mod that
# the user turned off, wait for a mod that is looked at once there are hooks, or nothing when no run
# of this can.
row() {                       # row <ok|skip|warn|fail> <what> <found> [fix] [hooks|statusline|wrap|mod|mod-off|wait]
    local m
    if [ "$entries" -eq 1 ]; then
        m=$(printf '%s\n' "$2" "$3" "${4:-}" | tr '\t' ' ' | paste -s -d '\t' -)
        printf '%s\t%s\t%s\n' "$1" "$m" "${5:-}"
        return
    fi
    case "$1" in
        ok)   m='  ok  ' ;;
        skip) m=' skip ' ;;
        warn) m=' warn '; [ "$worst" -lt 1 ] && worst=1 ;;
        *)    m=' fail '; worst=2 ;;
    esac
    printf '[%s] %-14s %-24s %s\n' "$m" "$2" "$3" "${4:-}"
}

# ask_tmux <tmux args...>: the doctor's one way to read the running server, REPLY the answer. A
# server that hangs holds it RUNNING_BOUND seconds and is not asked again. On a failure NO_SRV is
# what the row says.
NO_SRV='no tmux server'
ask_tmux() {
    REPLY=''
    [ "$NO_SRV" = 'no tmux server' ] || return 1
    bound_tmux "$RUNNING_BOUND" "$@" && return 0
    ! tmux_unread "$?" || NO_SRV=$UNREAD_WHY
    REPLY=''
    return 1
}

# by_hand <install|claude|jq> <args>...: the line a user can paste in any folder, for the Claude folder
# this is about: CLAUDE_CONFIG_DIR is in it when it is set, as it is for an account's (#3168). Every
# line that a row or a message names for a Claude folder comes from here.
by_hand() {
    local a out=''
    [ -z "${CLAUDE_CONFIG_DIR:-}" ] || [ "$1" = jq ] || out="CLAUDE_CONFIG_DIR=$(shq "$CLAUDE_CONFIG_DIR") "
    if [ "$1" = install ]; then out+=$(shq "$DIR/install.sh"); else out+=$1; fi
    shift
    for a in "$@"; do case $a in *[!a-zA-Z0-9@._/=-]*) a=$(shq "$a") ;; esac; out+=" $a"; done
    printf '%s' "$out"
}

# hooks_row <row>: the row for the settings.json claude_hooks_read (lib/claudedir.sh)
# has just read, from its ch_ globals: <row> is hooks for Claude Code's config dir and
# hooks/<name> for an account's folder (#2062). jq exits 3 when it cannot
# compile a filter, which is cockpit's bug: counted as 0, that read as "not merged" (#481), so it
# gets a fail row of its own. A run that fails otherwise names the example when its
# first JSON value is not sound (ours_jq's example_ok), else settings.json. Exit 6 is one_value's:
# the file does not hold one JSON value, where "jq . <file>" would print each value (#2035).
hooks_row() {                 # hooks_row <row>
    local hkmsg
    case "$ch_rc:${ch_n:-0}" in
        3:*) row fail "$1" "$jqv rejected the filter" 'report it: tmux-cockpit issue' ;;
        6:*) row fail "$1" "$ch_set $one" 'keep one JSON object in it' ;;
        0:0) row warn "$1" "0 cockpit hooks merged${ch_old:+, retired: $ch_old}" "$(by_hand install --hooks)" hooks ;;
        0:*) hkmsg="$ch_n cockpit hooks merged${ch_lack:+, none for: $ch_lack}"
             hkmsg="$hkmsg${ch_old:+, retired: $ch_old}"
             if [ -z "$ch_lack$ch_old" ]; then row ok "$1" "$hkmsg"
             else row warn "$1" "$hkmsg" "re-run $(by_hand install --hooks)" hooks
             fi ;;
        *) if jq -n -e --arg dir "$DIR" --arg pre "$pre" --slurpfile ex "$ch_ex" \
                  "$ours_jq"' $ex[0] | example_ok' >/dev/null 2>&1; then
               row fail "$1" "cannot read $ch_set" "$(by_hand jq . "$ch_set") says why"
           else row fail "$1" "cannot read $ch_ex" 'restore the checkout from git'
           fi ;;
    esac
}

# The #1899 gate for a row that asks the board a verb, once the cockpit-tui row has set tui_rc:
# 0 when the row may ask it. A board tui_check refuses runs no verb: the row skips and says why
# in tui_refusal's words, with no fix, as the cockpit-tui row above fails with it (#2102). One on
# another hook ABI still runs it. A caller writes
# `if ! tui_gate <row>; then :` and goes on with its own elif.
tui_gate() {                  # tui_gate <row>
    case $tui_rc in
        0) return 0 ;;
        *) tui_refusal "$tui_rc"; row skip "$1" "$TUI_WHY" ;;
    esac
    return 1
}

# The cockpit-events mod (docs/mod.md), for --hooks and --check alike. mod_names sets mf, the
# checkout's marketplace file, and from it mk, the marketplace, and pl, the plugin; 1 when it
# cannot read them.
mod_names() {
    mf="$DIR/.claude-plugin/marketplace.json"
    mk=$(jq -er .name "$mf" 2>/dev/null) && pl=$(jq -er '.plugins[0].name' "$mf" 2>/dev/null)
}
# mod_ask <claude plugin's args>...: its stdout in mod_out, or 1 with why in mod_why. It has MOD_BOUND
# seconds, as a screen waits for it (#3168). It runs from /, since the folder it runs in decides which
# project's settings count and, where no scope is given, which file it writes. No TMUX and no
# TMUX_PANE: `claude plugin install` runs the user's SessionEnd hooks, with a session id of its own
# (measured on 2.1.358), and agent-state sub-end ends the state of the pane it is given, whatever the
# id. With none, cockpit-tui's hook finds no pane and writes no state. mod_cmd is the line to run by
# hand, for the same Claude folder.
MOD_BOUND=10
mod_ask() {
    local r at=/
    case ${CLAUDE_CONFIG_DIR:-/} in (/*) ;; (*) at=. ;; esac    # a relative one is read from here
    mod_out=$(cd "$at" && bound -k 1 "$MOD_BOUND" env -u TMUX -u TMUX_PANE claude plugin "$@" </dev/null)
    r=$?
    case $r in
        0) return 0 ;;
        124|137) mod_why="gave no answer within $MOD_BOUND s" ;;
        125) mod_why="was not run, $BOUND_MISS" ;;
        *) mod_why="failed (exit $r)" ;;
    esac
    mod_why="claude plugin $* $mod_why"
    mod_cmd="$(by_hand claude plugin "$@") says why"
    return 1
}
# mod_look: what claude says of the mod, for the row, the preview and the repair alike (#3168). mod_at
# is the marketplace named $mk: none, ours (a directory at this checkout), or its source and where it
# is. mod_on is none when the plugin is not installed for the user, else whether it is on: true or
# false. settings.json does not say it: `claude plugin enable` writes true there for a plugin that is
# not installed, and exits 0 (measured on 2.1.358). 1 with mod_why and mod_cmd. A marketplace's kind is a
# string: one with none may be this checkout or not (#2134).
mod_look() {
    mod_ask marketplace list --json 2>/dev/null || return 1
    mod_at=$(jq -er --arg n "$mk" --arg d "$DIR" '[.[] | select(.name == $n)]
        | if length == 0 then "none"
          elif (.[0].source | type) != "string" then error("no kind")
          elif .[0].source == "directory" and .[0].path == $d then "ours"
          else "\(.[0].source) \(.[0].path // .[0].repo // .[0].url // "")" end' \
        2>/dev/null <<< "$mod_out") || {
        mod_why='claude plugin marketplace list --json printed no list cockpit can read'
        mod_cmd="$(by_hand claude plugin marketplace list --json) shows it"; return 1; }
    mod_ask list --json 2>/dev/null || return 1
    mod_on=$(jq -er --arg p "$pl@$mk" '[.[] | select(.id == $p and .scope == "user")]
        | if length == 0 then "none" else .[0].enabled | tostring end' 2>/dev/null <<< "$mod_out") || {
        mod_why='claude plugin list --json printed no list cockpit can read'
        mod_cmd="$(by_hand claude plugin list --json) shows it"; return 1; }
}

# The line a merge or a removal prints names what it changed (#1813).
# A statusLine changed w is the wrap of the user's own, put on or taken off (#2115).
changed() {                   # <hooks changed: 0|1> <statusLine changed: 0|1|w>
    case $1$2 in
        11) printf 'cockpit hooks and statusLine' ;;
        01) printf "cockpit's statusLine" ;;
        1w) printf 'cockpit hooks and the wrap of your statusLine' ;;
        0w) printf 'the wrap of your statusLine' ;;
        *) printf 'cockpit hooks' ;;
    esac
}

# claude_rows <suffix>: what --check says of the Claude folder claude_cfg, its hooks, statusLine and
# mod. For an account's folder the rows end with <suffix>, /<name> (#2062).
one="does not hold one JSON value"
claude_rows() {               # <suffix>
    local slst jqv
    jqv=$(jq --version 2>/dev/null)
    # claude_hooks_read (lib/claudedir.sh) reads settings.json against the example, and
    # hooks_row says what it found. The statusline row reads the ch_set it sets, and the mod
    # row its ch_rc, ch_n and ch_set.
    claude_hooks_read "$DIR"
    hooks_row "hooks$1"
    # Cockpit's statusLine writes the usage reading an account is closed by (#1603) and the
    # session's title (#2091). --hooks sets it only where there is none, so the user's own is
    # kept (#1813). sl_state reads only its command, so the row cannot tell whether the user's
    # own runs agent-context itself (#2430): a skip, as it is no fault, that names the wrap, which
    # runs the user's own after agent-context, and a wrapped one is ok (#2115).
    # A missing file has none. One that jq cannot read says so: --hooks would stop on it.
    slst=$(ch_jq -r --arg dir "$DIR" --arg pre "$pre" "$ours_jq"' one_value | sl_state')
    case $?:$slst in
        3:*) row fail "statusline$1" "$jqv rejected the filter" 'report it: tmux-cockpit issue' ;;
        6:*) row fail "statusline$1" "$ch_set $one" 'keep one JSON object in it' ;;
        0:ours) row ok "statusline$1" "cockpit's agent-context" ;;
        0:wrapped) row ok "statusline$1" "your own, run after cockpit's agent-context" ;;
        0:theirs) row skip "statusline$1" \
                      "your own in $ch_set: cockpit cannot tell if it runs agent-context" \
                      "if not: $(by_hand install --hooks --wrap-statusline)" wrap ;;
        0:none) row warn "statusline$1" 'not set' "$(by_hand install --hooks)" statusline ;;
        *) row fail "statusline$1" "cannot read $ch_set" "$(by_hand jq . "$ch_set") says why" ;;
    esac
    # The mod waits for cockpit hooks, so the hooks row speaks first: a hooks count jq could not give,
    # from a filter it rejected or a file it could not read, leaves it a skip.
    if [ "$ch_rc" != 0 ]; then row skip "mod$1" 'hooks count unreadable'
    elif [ "${ch_n:-0}" = 0 ]; then row skip "mod$1" 'no cockpit hooks yet' '' wait
    elif [ "$entries" -eq 1 ] && [ "${only:-mod}" != mod ]; then :    # claude is not asked
    elif ! mod_names; then row fail "mod$1" "cannot read $mf" 'restore the checkout from git'
    elif ! command -v claude >/dev/null 2>&1; then row skip "mod$1" 'no claude on PATH'
    elif ! mod_look; then row warn "mod$1" "not checked: $mod_why" "$mod_cmd"
    else
        case $mod_at:$mod_on in
            ours:true) row ok "mod$1" "$pl from this checkout" ;;
            ours:false) row warn "mod$1" "$pl disabled" "$(by_hand install --hooks)" mod-off ;;
            ours:none|none:*) row warn "mod$1" "$pl not installed" "$(by_hand install --hooks)" mod ;;
            *) row warn "mod$1" "$mk is $mod_at" \
                   "not this checkout; $(by_hand claude plugin marketplace remove "$mk"), then $(by_hand install --hooks)" ;;
        esac
    fi
}

if [ "$check$entries" = 11 ]; then
    if ! claude_here; then row skip hooks 'no Claude Code'
    elif ! command -v jq >/dev/null 2>&1; then row fail hooks 'jq missing' 'install jq'
    else claude_rows ''
    fi
    exit 0
fi

if [ "$check" -eq 1 ]; then
    printf 'tmux-cockpit doctor\n\n'

    # Graded as cockpit.tmux grades it, the server that runs: next-3.9 is 3.9, a bare word
    # (master) is ok. With a good tmux installed, an old server needs only the restart.
    w=$(tmux -V 2>/dev/null); w=${w#tmux }
    running_tmux; tmux_rc=$?
    v=$REPLY; [ "$tmux_rc" != 2 ] || v=$w
    tmux_old=0
    vnum_ge "$v" 3.8 || tmux_old=1
    fix='bootstrap.sh builds tmux 3.8a'
    if [ "$v" != "$w" ] && vnum_ge "$w" 3.8a; then
        fix="the running server is $v and the installed tmux is $w: save the layout with tm --save, then restart tmux, which ends its sessions"
    fi
    if [ -z "$w" ]; then row fail tmux 'not found' "$fix"
    elif [ "$tmux_rc" = 1 ]; then
        row warn tmux "$UNREAD_WHY" \
            "its version is not known: ${UNREAD_FIX:-run install.sh --check again once it answers}"
    elif [ "$tmux_old" = 1 ]; then row fail tmux "$v" "$fix"
    elif ! vnum_ge "$v" 3.8a; then
        row warn tmux "$v" "a pane that ends while its menu is open can crash tmux 3.8, with every session; $fix"
    else row ok tmux "$v"
    fi

    # Required (#199): the board and the panel run on it. One at the floor answers the scripts'
    # hook ABI too, which the load asks as well (#1944). A refusal is tui_refusal's words, version
    # included, with its fix, TUI_HOW, in its own column (#2102, #2154). A hook --abi with no
    # answer within TUI_BOUND is tui_silent's, not TUI_ABI_MSG (#2666).
    v=$(tui_check); tui_rc=$?
    case $tui_rc in
        0) hook_abi_ok
           case $? in
               0) row ok cockpit-tui "$v" ;;
               3) tui_silent "hook --abi"; row fail cockpit-tui "$TUI_WHY" "$TUI_HOW" ;;
               4) tui_refusal 4; row fail cockpit-tui "$TUI_WHY" "$TUI_HOW" ;;
               *) row fail cockpit-tui "$v" "$TUI_ABI_MSG" ;;
           esac ;;
        *) tui_refusal "$tui_rc" "$v"; row fail cockpit-tui "$TUI_WHY" "$TUI_HOW" ;;
    esac

    # A warning, not a failure: the status bar and the pickers work without jq.
    v=$(jq --version 2>/dev/null)
    if [ -n "$v" ]; then row ok jq "$v"
    else row warn jq 'not found' 'needed by install.sh --hooks and the review gate'
    fi

    # revdiff runs under the server's PATH, not this shell's: a distro copy can
    # answer there while a fetched one wins here.
    fp=''; ask_tmux show-environment -g PATH && fp=${REPLY#PATH=}

    # Required: `r` on a board row spawns it. Same server-PATH rule. A go install
    # build prints "unknown": present, version unverifiable, so a warn.
    rv=$(PATH=${fp:-$PATH} command -v revdiff 2>/dev/null)
    v=''; [ -z "$rv" ] || v=$("$rv" --version 2>/dev/null)
    v=${v#version: }; v=${v%% *}
    revfix='bootstrap.sh, or brew install umputun/apps/revdiff, or'
    revfix="$revfix go install github.com/umputun/revdiff/app@v1.13.0 (rename app to revdiff);"
    revfix="$revfix see docs/install.md#requirements"
    if [ -z "$rv" ]; then row fail revdiff 'not found' "$revfix"
    elif [ -z "$v" ]; then                    # prints nothing: not a go install build
        row warn revdiff "no version @ $rv" "does not report a version; $revfix"
    elif [ "$(vnum "$v")" -eq 0 ]; then       # "unknown", "dev": no x.y.z to grade
        row warn revdiff "${v:-unknown} @ $rv" 'a go install build; tested with v1.13.0'
    elif [ "$(vnum "$v")" -lt "$(vnum 1.13.0)" ]; then
        row warn revdiff "$v @ $rv" "older than the tested v1.13.0; $revfix"
    else row ok revdiff "$v"
    fi

    # Order, not just presence: a fetched revdiff in $BIN is useless if a distro's answers first.
    case ":$PATH:" in
        *":$BIN:"*)
            shadow=''; sdir=''
            if [ -x "$BIN/revdiff" ]; then
                w=$(command -v revdiff 2>/dev/null) || w=''
                [ -n "$w" ] && [ "$w" != "$BIN/revdiff" ] && { shadow=revdiff; sdir=${w%/*}; }
            fi
            if [ -n "$shadow" ]; then
                row warn PATH "$BIN present" "put $BIN before $sdir in PATH"
            elif [ "${PATH%%:*}" = "$BIN" ]; then row ok PATH "$BIN first"
            else row ok PATH "$BIN present"
            fi ;;
        *) row fail PATH 'not on PATH' "add $BIN to PATH" ;;
    esac

    conf=''; wired=0; cfs=()
    # tmux loads each, so the run-shell line in any wires the box. A line that only
    # names cockpit.tmux, a comment or another folder's path, does not (#1067).
    cockpit_conf_files
    for c in "${cockpit_confs[@]}"; do
        [ -r "$c" ] || continue
        [ -n "$conf" ] || conf="$c"        # the first readable one names a fail row
        cfs+=("$c")
    done
    wire_fix="run bootstrap.sh, or add $(cockpit_conf_line "$DIR")"
    if [ "${#cfs[@]}" -gt 0 ]; then
        cockpit_conf_wired "$DIR" "${cfs[@]}"
        case $? in
            0) wired=1; conf=$cockpit_wired ;;
            2) conf=$cockpit_wired      # the fix names each check that failed (#1302)
               wire_fix="a tpm @plugin line names cockpit, not confirmed:"
               wire_fix="$wire_fix $(cockpit_conf_tpm_text "$DIR")" ;;
            *) # A line that names the plugin and loads no copy from here: say which, and
               # which folder it runs, since bootstrap.sh then appends nothing (#1067).
               if cockpit_conf_mention "$DIR" "${cfs[@]}"; then
                   conf="$cockpit_mention_file line $cockpit_mention_n"
                   wire_fix="names cockpit but loads none from $DIR"; self=0
                   if cockpit_conf_run_arg "$cockpit_mention_line" &&
                      cockpit_conf_arg_path "$cockpit_arg"; then
                       case $cockpit_path in
                           /*) if [ "$cockpit_path" -ef "$DIR/cockpit.tmux" ]; then self=1
                               else wire_fix="runs the copy in ${cockpit_path%/*}, not $DIR"; fi ;;
                       esac
                   fi
                   # This folder's line in a file the config sources, which --check does not
                   # follow: it loads, and a line added beside it would load it twice (#1304).
                   if [ "$self" -eq 1 ]; then
                       wire_fix="loads this folder from $cockpit_mention_file, a file the"
                       wire_fix="$wire_fix config sources, which --check does not follow;"
                       wire_fix="$wire_fix nothing needs adding"
                   else
                       wire_fix="$wire_fix: keep one copy; this one's line is"
                       wire_fix="$wire_fix $(cockpit_conf_line "$DIR")"
                   fi
               fi ;;
        esac
    fi
    # A line whose path sh reads unquoted might not load from this folder: the bare line
    # (#1046, #1060), and '<path>' or "<path>", which sh reads unquoted too (#1303).
    if [ "$wired" -eq 1 ] && cockpit_conf_unquoted_line "$conf" "$DIR"; then
        n=$cockpit_unquoted_n
        case "$DIR" in
            *[[:cntrl:]]*) wire_fix='the folder path holds a control character: move the folder' ;;
            *) wire_fix="replace line $n with $(cockpit_conf_line "$DIR")" ;;
        esac
        why=unquoted
        [ "$cockpit_unquoted_form" = bare ] || why='sh reads its path unquoted'
        row warn config "$conf line $n" "$why, might not load from this folder; $wire_fix"
    elif [ "$wired" -eq 1 ]; then row ok config "$conf loads cockpit"
    elif [ -n "$conf" ];    then row fail config "$conf" "$wire_fix"
    else row fail config 'no tmux config' "$wire_fix"
    fi

    # Files git stores with LF and the tree holds with CRLF: tmux reads each CR as text and a
    # plugin's config stops loading (#188). The command that restores them is named, never
    # run: it overwrites edits to tracked files, so it is the user's step.
    if ! command -v git >/dev/null 2>&1; then row skip crlf 'git not found'
    else
        eol_dirs "$DIR"; eol_read=0; eol_bad=0
        for eol_d in "${eol_list[@]}"; do
            eol_crlf "$eol_d" || continue
            eol_read=$((eol_read + 1))
            [ "$eol_n" -gt 0 ] || continue
            eol_bad=1
            eol_fix="$(eol_fix_cmd "$eol_d") (overwrites edits to tracked files)"
            eol_found="$(eol_files "$eol_n") in ${eol_d##*/}"
            if [ "$eol_d" = "$DIR" ]; then row fail crlf "$eol_found" "$eol_fix"
            else row warn crlf "$eol_found" "$eol_fix"
            fi
        done
        if [ "$eol_bad" -eq 1 ]; then :
        elif [ "$eol_read" -eq 0 ]; then row skip crlf 'no git checkout to read'
        else row ok crlf "no CRLF in $eol_read checkouts"
        fi
    fi

    # These formats re-expand per pane on every redraw, so a #{P:} walk in them freezes tmux.
    if [ "$wired" -eq 0 ]; then
        row skip formats 'no cockpit config to read'
        row skip tokens 'no cockpit config to read'
    else
        walk=0 tok=0
        for c in "${cfs[@]}"; do
            # A symlink of one onto one before it must not count twice.
            for pc in "${cfs[@]}"; do
                [ "$pc" != "$c" ] || break
                [ ! "$c" -ef "$pc" ] || continue 2
            done
            acc=''
            while read -r l || [ -n "$l" ]; do
                # tmux joins a trailing backslash before expanding.
                case "$l" in *\\) acc="$acc${l%\\}"; continue ;; esac
                l="$acc$l"; acc=''
                # Nothing rewrites #{agent_*}: it prints as text.
                case "${l#"${l%%[![:space:]]*}"}" in '#'*) ;; *'#{agent_'*) tok=$((tok + 1)) ;; esac
                case "$l" in
                    set*\ pane-border-format\ *|set*\ window-status-format\ *|\
set*\ window-status-current-format\ *|set*\ @catppuccin_window_text\ *|\
set*\ @catppuccin_window_current_text\ *)
                        case "$l" in *'#{P:'*) walk=$((walk + 1)) ;; esac ;;
                esac
            done < "$c"
        done
        if [ "$walk" -eq 0 ]; then row ok formats 'no pane walk on redraw'
        else
            if [ "$walk" -eq 1 ]; then nf='format walks'; else nf='formats walk'; fi
            row warn formats "$walk $nf panes" \
                "delete them: the plugin draws the bar (see $DIR/examples/tmux.conf)"
        fi
        if [ "$tok" -eq 0 ]; then row ok tokens 'no #{agent_*} token'
        else
            row warn tokens "$tok lines use #{agent_*}" \
                "see the migration table in $DIR/docs/status-bar.md"
        fi
    fi

    if ! claude_here; then
        row skip hooks 'no Claude Code'
        row skip mod 'no Claude Code'
    elif ! command -v jq >/dev/null 2>&1; then row skip hooks 'jq missing'
    else
        claude_rows ''
    fi
    # #2062: each account's folder but the one the hooks row read, as the board lists them
    # (cockpit-tui accounts dirs, the one rule for which ~/.claude-<name> is an account), with a
    # hooks/<name>, a statusline/<name> and a mod/<name> row each, whose fix names the folder
    # quoted (shq). They are read with no main folder too: a box can hold accounts alone, and the
    # hooks row's skip says nothing of them. A board tui_check refuses lists none. A board too old
    # for accounts dirs, or a list with no answer within TUI_BOUND, warns in accounts_unread's
    # words, the load hint's too. Any other list the board cannot give is a fail row in its words.
    # claude_cfg is left at the last account's folder: nothing after this reads it.
    if ! command -v jq >/dev/null 2>&1 || ! tui_gate hooks/accounts; then :
    elif ! claude_accounts "$COCKPIT_TUI_BIN"; then
        if accounts_unread; then
            row warn hooks/accounts 'account folders not read' "$REPLY"
        else
            row fail hooks/accounts "${ca_said:-cockpit-tui accounts dirs exited $ca_rc}" \
                "$COCKPIT_TUI_BIN accounts dirs says why"
        fi
    else
        for ca_k in "${!ca_dirs[@]}"; do
            claude_cfg=${ca_dirs[$ca_k]}
            CLAUDE_CONFIG_DIR=$claude_cfg claude_rows "/${ca_names[$ca_k]}"
        done
    fi

    # The Stop reconcile (#407). A Stop whose background_tasks sub-reconcile cannot take leaves
    # a bail row in the session's log, and the last set stands: a session whose newest bail is
    # newer than its .live set, or has none, has stopped agents that can read end-unknown.
    # `cockpit-tui subs reconcile` reads the hooks' subs/, held to the store's private-folder
    # rule, and prints the row as <level>\t<found>\t<folder read>, the level ok, warn or skip
    # (#1946). It reads the hooks' state folder: under Claude Code's env scrub the tmux server's
    # (lib/hook.sh's scrub_state, #1622), taken in a subshell so the rest of the check keeps its
    # own. The check sees only the scrub this shell sets. Exit 1 is the store's refusal or a read
    # error, with its line. Any other exit or level is a fail row that quotes the line. A board
    # missing or older than TUI_MIN runs no verb (tui_gate, #1899), as 0.8.3, the board without
    # the verb, is. One on another hook ABI still runs it. The read has RECONCILE_BOUND, as a slow
    # or stuck drive under the state folder would hold the check: no answer in time is a warn row
    # in folder_silent's words, which name the drive, not a rebuild, since the board just answered
    # --version, and the rows after it still come (#2705).
    rfix="the check sees CLAUDE_CODE_SUBPROCESS_ENV_SCRUB, which moves the hooks' dir to"
    rfix="$rfix the tmux server's XDG_STATE_HOME, only when this shell sets it"
    rwarn="their newest Stop's background_tasks did not parse, so stopped agents can read"
    rwarn="$rwarn end-unknown; report it with claude --version: tmux-cockpit issue"
    rbug='report it: tmux-cockpit issue'
    if ! tui_gate reconcile; then :
    elif ! rst=$(scrub_state && printf '%s' "${XDG_STATE_HOME-}"); then
        row skip reconcile 'no session logs' \
            "read nothing: the scrub is on and no tmux server answered; $rfix"
    else
        # A subshell exports it: env would read a board path that holds = as a setting (#1808).
        rout=$(export XDG_STATE_HOME="$rst"
               bound "$RECONCILE_BOUND" "$COCKPIT_TUI_BIN" subs reconcile 2>&1); rrc=$?
        IFS=$'\t' read -r rlv rfound rdir <<< "$rout"
        rone=${rout%%$'\n'*}
        case $rrc:$rlv in
            0:ok) row ok reconcile "$rfound" ;;
            0:warn) row warn reconcile "$rfound" "$rwarn" ;;
            0:skip) row skip reconcile "$rfound" "read ${rdir:-nothing: no state folder}; $rfix" ;;
            0:*) row fail reconcile "cockpit-tui subs reconcile printed: $rone" "$rbug" ;;
            1:*) row warn reconcile "$rone" ;;
            124:*) folder_silent "the hooks' subs folder" "$RECONCILE_BOUND"
                   row warn reconcile "$REPLY" "$FOLDER_FIX: run install.sh --check again once it answers" ;;
            *) row fail reconcile "cockpit-tui subs reconcile exited $rrc: $rone" "$rbug" ;;
        esac
    fi

    if [ -z "${TMUX:-}" ]; then row skip truecolor 'run inside tmux to check'
    elif ! ask_tmux display-message -p '#{client_termfeatures}'; then row skip truecolor "$NO_SRV"
    else
        case ",$REPLY," in
            *,RGB,*) row ok truecolor 'RGB advertised' ;;
            *) row warn truecolor 'no RGB' \
                   'set terminal-features ...:RGB, see examples/full.tmux.conf' ;;
        esac
    fi

    # -q: a server without the option, tmux master since 34cd5da4 (#1248), prints nothing and
    # exits 0; only a failed connection fails the call.
    if ! ask_tmux show -gqv popup-border-lines; then row skip popup-border "$NO_SRV"
    elif [ -z "$REPLY" ]; then row skip popup-border 'no popup-border-lines in this tmux'
    elif [ "$REPLY" = single ]; then
        row warn popup-border single 'set -g popup-border-lines rounded'
    else row ok popup-border "$REPLY"
    fi

    # Continuum restores resurrect's save as a server starts, before `tm -r` can restore
    # cockpit's own, which then finds those windows already there. Resurrect's own restore would
    # make the same windows. Cockpit saves and restores the layout itself, so the fix for both
    # drops the two plugins (#1691).
    if ! ask_tmux show-options -g; then row skip resurrect "$NO_SRV"
    elif rstate=$(resurrect_state "$REPLY"); [ "$rstate" = continuum ]; then row warn resurrect '@continuum-restore on' "$RESURRECT_FIX"
    elif [ "$rstate" = resurrect ]; then row warn resurrect 'tmux-resurrect loaded' "$RESURRECT_FIX"
    else row ok resurrect 'not loaded'
    fi

    # Why the agent view cannot poll (#1738): the poller and the hooks keep it in
    # @cockpit_poll_err. Only the poller's failed reads are said, once, in a message, so after that
    # a broken poller looks like a quiet one. While it is set the row warns with it: the board and
    # the hooks still work. One fix line for every message, the docs that say what each means and
    # what clears it, as a fix per message here would be a second copy of its writer's. -q as
    # popup-border's: only a failed connection fails.
    pfix='docs/reference/states.md, "Agent view and background jobs", says what it means'
    pfix="$pfix and what clears it"
    if ! ask_tmux show -gqv @cockpit_poll_err; then row skip poller "$NO_SRV"
    elif [ -n "$REPLY" ]; then row warn poller "$REPLY" "$pfix"
    else row ok poller 'no error'
    fi

    # The last layout save (#1691 task 6): `cockpit-tui layout last`'s line for the record each
    # save leaves on the server. A failed save warns. So does one tmux cut the pane listing of at
    # each read, which the timer tries again a minute later (#2718), and with no timed saves the
    # row says what saves instead, its own fix. A skipped one is ok, with its
    # line: an automatic save skips during a restore and before the restore is decided.
    # On a server whose `layout pinned` was refused as it started, or gave no answer within
    # TUI_LOCK_BOUND (#2666), that lasts past the first client, until a
    # reload with a client on a session, `tm -r` or the saves picker's restore decides it. A
    # board missing or older than TUI_MIN runs no verb: the row skips (#1899). One on another
    # hook ABI still answers `layout last`. The timed saves run in the default poller: with
    # @cockpit_bg_poll off, or @cockpit_layout_interval off, only the event and exit saves run,
    # and the row says so. An interval `cockpit-tui layout every` refuses runs no timed save, and
    # the row warns with its words: the board's rule, the one the poller runs. A board with no
    # layout every answers with layout's usage, which tui_stale reads as an older board's: the
    # row warns with stale_fix's line. One that gives no answer within TUI_BOUND, which bound ends
    # with 124, warns with tui_silent's line, as tui_refusal's for one silent on --version.
    if ! tui_gate layout-save; then :
    elif ! lsave=$("$COCKPIT_TUI_BIN" layout last 2>&1); then
        case $lsave in
            *': no tmux server running') row skip layout-save 'no tmux server' ;;
            *) row warn layout-save "${lsave#cockpit-tui: layout: }" 'tm --save writes a new record or says why' ;;
        esac
    else
        lrow=ok lfix=''
        if ! ask_tmux show -gqv @cockpit_layout_interval ||
            { lival=$REPLY; ! ask_tmux show -gqv @cockpit_bg_poll; }; then
            lrow=warn lfix="the timed saves were not checked: $NO_SRV"
        elif [ "$REPLY" = off ]; then
            lfix='only event and exit saves run: @cockpit_bg_poll is off'
        else
            lival=$(bound "$TUI_BOUND" "$COCKPIT_TUI_BIN" layout every "$lival" 2>&1)
            lrc=$?
            if tui_stale "$lrc" /dev/stdin <<< "$lival"; then
                stale_fix
                lrow=warn lfix=$REPLY
            elif [ "$lrc" = 124 ]; then
                tui_silent "layout every"
                lrow=warn lfix=$REPLY
            elif [ "$lrc" != 0 ]; then
                lrow=warn lfix=${lival#cockpit-tui: layout: }
            elif [ "$lival" = off ]; then
                lfix='only event and exit saves run: @cockpit_layout_interval is off'
            fi
        fi
        case $lsave in
            '') [ "$lrow" = warn ] || lrow=skip
                row "$lrow" layout-save 'no save on this server yet' "$lfix" ;;
            *'): cut: '*) row warn layout-save "$lsave" "${lfix:-tmux was too slow to list the panes; the timer tries again within a minute}" ;;
            *'): failed: '*) row warn layout-save "$lsave" 'tm --save shows why' ;;
            *) row "$lrow" layout-save "$lsave" "$lfix" ;;
        esac
    fi

    # Each wrong value, two keys on one letter and a misspelt name (#3119), by the board's own table
    # and rules. A board with no such verb gets stale_fix's line.
    if ! tui_gate settings; then :
    elif ! ask_tmux show -gqv @cockpit_agents; then row skip settings "$NO_SRV"
    else
        found=$(bound "$TUI_BOUND" "$COCKPIT_TUI_BIN" settings check 2>&1)
        frc=$?
        if tui_stale "$frc" /dev/stdin <<< "$found"; then stale_fix; row warn settings 'not checked' "$REPLY"
        elif [ "$frc" = 124 ]; then tui_silent "settings check"; row warn settings 'not checked' "$REPLY"
        elif [ "$frc" != 0 ]; then row warn settings 'not checked' "${found#cockpit-tui: }"
        elif [ -z "$found" ]; then row ok settings 'no wrong value'
        else
            while IFS=$'\t' read -r lvl opt why use; do row "$lvl" settings "$opt $why:" "$use"; done <<< "$found"
        fi
    fi

    printf '\n'
    case "$worst" in
        0) printf 'ok\n' ;;
        1) printf 'usable, with warnings above\n' ;;
        *) printf 'not working: fix the fail rows\n' ;;
    esac
    exit "$worst"
fi

# The temp file a write below puts beside settings.json, removed however the script ends
# (#1417, as #1411's). A signal sent to this pid alone waits for the command in the foreground:
# bash runs a trap only once that command ends. own_tmpfile sets tmp only once it has taken
# mktemp's answer as a new, empty file of the user's own (#1322), so a mktemp that fails, or
# answers a file that exists, never hands the rm what it printed.
tmp=''
install_rm() { rm -f -- ${tmp:+"$tmp"}; }
cleanup_traps install_rm

rc=0
if [ "$uninstall" -eq 0 ] && [ "$links" -eq 1 ] && [ "$dry" -eq 0 ]; then
    mkdir -p "$BIN" || { printf 'cannot create %s\n' "$BIN" >&2; exit 1; }
fi

# No -f: one level answers "did we make this".
link_target() { readlink "$1" 2>/dev/null; }

# Creates, or on --uninstall removes, one link, and only ever one that points here.
link_one() {                  # <link> <target>
    local link=$1 target=$2

    if [ "$uninstall" -eq 1 ]; then
        if [ -L "$link" ] && [ "$(link_target "$link")" = "$target" ]; then
            if [ "$dry" -eq 1 ]; then printf 'dry-run: would remove %s\n' "$link"
            elif rm -- "$link"; then
                printf 'removed  %s\n' "$link"
            else
                printf 'FAILED   %s (cannot remove the link)\n' "$link" >&2
                rc=1
            fi
        fi
        return 0
    fi

    if [ -e "$link" ] && [ ! -L "$link" ]; then
        printf 'SKIP     %s already exists and is not a symlink\n' "$link" >&2
        return 0
    fi
    # A same-named link pointing elsewhere belongs to another tool ("tm" is popular).
    if [ -L "$link" ] && [ "$(link_target "$link")" != "$target" ]; then
        printf 'SKIP     %s is a symlink to %s, not ours\n' "$link" "$(link_target "$link")" >&2
        return 0
    fi
    if [ "$dry" -eq 1 ]; then
        [ -L "$link" ] || printf 'dry-run: would link %s -> %s\n' "$link" "$target"
    elif ln -sfn "$target" "$link" 2>/dev/null; then
        printf 'linked   %-24s -> %s\n' "$link" "$target"
    else
        printf 'FAILED   %s (cannot create the link)\n' "$link" >&2
        rc=1
    fi
}

if [ "$links" -eq 1 ]; then
for c in "${COMMANDS[@]}"; do link_one "$BIN/$c" "$DIR/scripts/$c"; done
# Skills only where Claude Code is installed, so a plain shell box gets no stray dir.
if claude_here; then
    [ "$uninstall" -eq 0 ] && [ "$dry" -eq 0 ] && mkdir -p "$claude_cfg/skills" 2>/dev/null
    for s in "$DIR"/skills/*/; do    # [ -d ]: an empty skills/ leaves the glob unexpanded
        [ -d "$s" ] || continue
        s=${s%/}; link_one "$claude_cfg/skills/${s##*/}" "$s"
    done
fi
fi
cockpit_saved_file; kept=$REPLY
if [ "$uninstall" -eq 1 ] && [ "$links" -eq 1 ] && [ -e "$kept" ]; then
    printf 'kept     %s (your saved settings, yours to delete)\n' "$kept"
fi

# Required (#199): a release through the user's gh login, else a source build.
if [ "$uninstall" -eq 0 ] && [ "$links" -eq 1 ]; then
    fetch=(--required)
    [ "$dry" -eq 0 ] || fetch+=(--dry-run)
    "$DIR/scripts/tui-fetch" "${fetch[@]}" || rc=1
fi

# settings.json as the merged and removed lines name it: the path given, and when that is a link,
# the file the write went to after it (#1819).
settings_name() {             # <path given> <path written>
    if [ -L "$1" ]; then printf '%s (a link to %s)' "$1" "$2"; else printf '%s' "$1"; fi
}
cycle_msg() {                 # <link>
    printf 'refusing: %s is a symlink cycle (or a chain of more than 40 links)\n' "$1" >&2
}

# The settings.json text in orig holds one JSON value, or the run says what is wrong, exits 1 and
# leaves the file as it is. orig is judged, not the file: it is the text this run later compares
# the file against and writes from, and a second read of the file (ch_jq, lib/claudedir.sh) could
# see another text. The rule is ours_jq's one_value, its one home: exit 6 is a count other than
# one, an empty file among them, and 3 is a filter jq rejects, which is no fault of the file. Any
# other exit is text jq cannot parse. Exit 6 gets --check's advice for the same fault. A
# here-string feeds jq, so no writer is left to fail where SIGPIPE is ignored (#2079, #2086).
settings_one() {              # <settings.json, as named to the user>
    jq -n --arg dir "$DIR" --arg pre "$pre" "$ours_jq"' one_value | empty' >/dev/null 2>&1 \
        <<< "$orig"
    case $? in
        0) return 0 ;;
        3) printf '%s rejected the filter; %s untouched (report it: tmux-cockpit issue)\n' \
               "$(jq --version 2>/dev/null)" "$1" >&2 ;;
        6) printf '%s does not hold one JSON value; refusing to touch it: %s\n' \
               "$1" 'keep one JSON object in it' >&2 ;;
        *) printf '%s is not valid JSON; refusing to touch it\n' "$1" >&2 ;;
    esac
    exit 1
}

# What a run would change in settings.json: the diff of the two keys it writes, so that no other
# line of the file is printed. Every value of the user's stays, but jq prints the whole file, so
# one with other spacing is laid out anew, and the preview says so. Under --entries the two go to a
# program as they are, each on a line: it hides what is secret in them before it compares them.
show_change() {               # <settings.json after the change> <merged|... removed>
    local two='{hooks, statusLine} | with_entries(select(.value != null))' a b
    a=$(jq "$two" <<< "$orig") && b=$(jq "$two" <<< "$1") || {
        printf 'cannot preview %s; it is untouched\n' "$settings" >&2; exit 1; }
    if [ "$entries" -eq 1 ]; then
        printf 'before    %s\nafter     %s\n' "$(jq -c . <<< "$a")" "$(jq -c . <<< "$b")"
    elif ! command -v diff >/dev/null 2>&1; then
        printf 'diff not found; hooks and statusLine would be:\n%s\n' "$b"
    else
        diff -u -L "$settings" -L "$settings ($2)" <(printf '%s\n' "$a") <(printf '%s\n' "$b")
        [ $? -le 1 ] || printf 'diff failed; hooks and statusLine would be:\n%s\n' "$b"
    fi
    copy_said
    [ "$fresh" -eq 1 ] || printf 'dry-run: only hooks and statusLine are shown, and every other value stays%s\n' \
        "$([ "$(jq . <<< "$orig")" = "$orig" ] || printf ', in the spacing of jq')"
}

copy_said() {
    [ "$fresh" -eq 1 ] || printf 'dry-run: would first copy the file to %s.bak-<date>\n' "$settings"
}

# The sum of the text a run read, by which --seen knows the file the user saw.
settings_sum() { cksum <<< "$orig" | tr ' ' -; }

# Claude Code rewrites settings.json unlocked on every approval, so each write looks again first:
# the file still holds the text this run read, and one that was not there is still not there, nor a
# link, wherever it leads. Then it keeps a copy, whose name is bak, never over an older one.
bak='' bak_note=' (a new file, no backup)'
settings_copy() {
    local now same=1
    if [ "$fresh" -eq 1 ]; then
        [ ! -e "$real" ] && [ ! -L "$real" ] || same=0
    else
        now=$(cat "$real") || { printf 'cannot read %s\n' "$settings" >&2; exit 1; }
        [ "$now" = "$orig" ] || same=0
    fi
    [ "$same" -eq 1 ] || {
        printf '%s changed since this run started, so nothing is written: run it again\n' \
            "$settings" >&2
        exit 1; }
    [ "$fresh" -eq 0 ] || return 0
    bak="$settings.bak-$(date +%Y%m%d-%H%M%S)"
    while [ -e "$bak" ] || [ -L "$bak" ]; do bak=$bak.1; done
    cp -p -- "$real" "$bak" || {
        rm -f -- "$bak"
        printf 'cannot write the backup %s; %s untouched\n' "$bak" "$settings" >&2; exit 1; }
    bak_note=" (backup: $bak)"
}
# A write that failed changed nothing, so its copy, the same file once more, goes too.
settings_failed() {           # [why]
    [ -z "$bak" ] || rm -f -- "$bak"
    printf 'write failed; %s untouched%s\n' "$settings" "${1:+ ($1)}" >&2
    exit 1
}
# A sibling temp file renamed over $real, so an interrupted write never truncates it. cp -p keeps
# the mode mktemp would tighten to 0600, and a new file gets the mode the umask gives one. Its
# folder is made here, after the last check.
settings_write() {            # <the new text>
    settings_copy
    [ "$fresh" -eq 0 ] || mkdir -p "${settings%/*}" || exit 1
    own_tmpfile tmp "$real.XXXXXX" || settings_failed "own_tmpfile: $own_tmpfile_why"
    if [ "$fresh" -eq 1 ]; then
        chmod "$(printf '%o' "$((0666 & ~0$(umask)))")" "$tmp"
    else
        cp -p -- "$real" "$tmp"
    fi && printf '%s\n' "$1" > "$tmp" && mv -- "$tmp" "$real" \
        || settings_failed
    tmp=''
}

# The cockpit-events mod (docs/mod.md), through claude's own plugin CLI. The marketplace is this
# checkout, a local folder, so Claude Code loads the mod in place, beside the core it runs. A
# marketplace of that name is ours only when it is this folder: another one is named and left.
mod_call() {                  # <claude plugin's args>...: runs one that writes, else FAILED and rc=1
    if [ "$dry" -eq 1 ]; then printf 'dry-run: would run claude plugin %s\n' "$*"; return 0; fi
    mod_ask "$@" && return 0
    [ -z "$mod_out" ] || printf '%s\n' "$mod_out" >&2
    mod_failed "$mod_why: $mod_cmd"
    return 1
}
# The copy of this run stays only when the file is another by now, and is named.
mod_failed() {                # <what failed>
    if [ -n "$bak" ] && cmp -s -- "$bak" "$real"; then rm -f -- "$bak"; bak=''; fi
    printf 'FAILED   %s%s\n' "$1" "${bak:+ (backup: $bak)}" >&2
    rc=1
}
mod_step() {                  # install | remove
    local mf mk pl was
    mod_names || { printf 'FAILED   cannot read the mod marketplace %s\n' "$mf" >&2; rc=1; return; }
    if ! command -v claude >/dev/null 2>&1; then
        printf 'mod       no claude on PATH; %s@%s skipped (docs/mod.md)\n' "$pl" "$mk"
        [ -z "$only" ] || rc=1
        return
    fi
    mod_look || {
        mod_failed "$mod_why: $mod_cmd"
        [ "$1" = install ] || printf 'The mod stays, if it is there: %s takes it out\n' \
            "$(by_hand claude plugin marketplace remove "$mk")" >&2
        return; }
    case $1:$mod_at:$mod_on in
        install:ours:true) printf 'mod       already installed, nothing to do\n' ;;
        # install turns on a plugin that is installed and off, too
        install:ours:*|install:none:*)
            was=''; [ "$mod_on" != false ] || was=", which was off"
            [ "$dry" -eq 0 ] || {
                todo=1
                [ -z "$was" ] || printf 'dry-run: the mod %s was turned off in Claude Code, and would be on again\n' "$pl"; }
            [ -z "$only" ] || if [ "$dry" -eq 1 ]; then copy_said; else settings_copy; fi
            [ "$mod_at" = ours ] || mod_call marketplace add "$DIR" --scope user || return
            mod_call install "$pl@$mk" --scope user || return
            [ "$dry" -eq 0 ] || return 0
            # claude's exit is no proof, so look again
            mod_look || {
                mod_failed "claude said it installed $pl@$mk, and cockpit cannot see whether it is on: $mod_why: $mod_cmd"
                return; }
            [ "$mod_at:$mod_on" = ours:true ] || {
                mod_failed "claude said it installed $pl@$mk, but does not list it as on: look at enabledPlugins in $settings"
                return; }
            printf 'mod       %s@%s%s, from %s (run /reload-plugins in a session already open)%s\n' \
                "$pl" "$mk" "$was" "$DIR" "${bak:+ (backup: $bak)}" ;;
        install:*)
            printf 'SKIP     the %s marketplace is %s, not this checkout; %s@%s not installed\n' \
                "$mk" "$mod_at" "$pl" "$mk" >&2
            [ -z "$only" ] || rc=1 ;;
        remove:none:*) printf 'mod       no %s marketplace, nothing to remove\n' "$mk" ;;
        remove:ours:*)
            mod_call marketplace remove "$mk" --scope user && [ "$dry" -eq 0 ] &&
                printf 'removed   the %s marketplace and %s@%s\n' "$mk" "$pl" "$mk" ;;
        *)
            printf 'SKIP     the %s marketplace is %s, not this checkout; left alone\n' \
                "$mk" "$mod_at" >&2 ;;
    esac
}

# The last lines of a merge, after the mod's would-run lines. A run of one part ends here, and its
# preview gives the sum that --seen takes, when there is something to do.
todo=0
hooks_end() {
    [ "$dry" -eq 0 ] || printf 'dry-run: nothing written\n'
    [ -n "$only" ] || return 0
    [ "$todo" -eq 0 ] || printf 'seen      %s\n' "$(settings_sum)"
    exit "$rc"
}

if [ "$hooks" -eq 1 ] && [ "$uninstall" -eq 1 ]; then
    command -v jq >/dev/null 2>&1 || { printf 'jq is required for --hooks (the manual removal in docs/install.md still works)\n' >&2; exit 1; }
    claude_cfg_dir || { printf 'neither CLAUDE_CONFIG_DIR nor HOME is set; cannot locate settings.json\n' >&2; exit 1; }
    settings="$claude_cfg/settings.json"
    fresh=0
    if [ ! -e "$settings" ]; then
        # -e is false on a cycle too: that is no absent file, and it is said (#1288).
        if [ -L "$settings" ] && ! resolve_link "$settings" >/dev/null; then
            cycle_msg "$settings"; exit 1
        fi
        printf 'hooks     no %s, nothing to remove\n' "$settings"
        mod_step remove
        exit "$rc"
    fi
    real=$(resolve_link "$settings") || { cycle_msg "$settings"; exit 1; }
    orig=$(cat "$real") || { printf 'cannot read %s\n' "$settings" >&2; exit 1; }
    settings_one "$settings"
    # A hook is cockpit's when ours_jq's mine says so (lib/claudedir.sh): its command is one of
    # this plugin's scripts at the path the shipped examples use (or this checkout's), anchored at
    # both ends. So is the statusLine, which goes too (#1813), and a wrapped one gives back the
    # user's own command (#2115).
    stripped=$(printf '%s' "$orig" | jq --arg dir "$DIR" --arg pre "$pre" "$ours_jq"'
        if (.hooks | type) == "object" then
            .hooks |= (with_entries(
                .value |= (if type == "array" then
                    map(if (.hooks | type) == "array" then
                            (.hooks | length) as $n | .hooks |= map(select(mine | not))
                            | if $n > 0 and (.hooks | length) == 0 then empty else . end
                        else . end)
                  else . end)
                | select(((.value | type) != "array") or ((.value | length) > 0) or (($orig_hooks[.key] // []) | length) == 0)))
        else . end
        | if sl_state == "ours" then del(.statusLine)
          elif sl_state == "wrapped" then .statusLine.command |= wrap_inner else . end' --argjson orig_hooks "$(printf '%s' "$orig" | jq -c '.hooks // {} | if type == "object" then . else {} end')") \
        || { printf 'removal failed; %s untouched\n' "$settings" >&2; exit 1; }
    hkc=1
    [ "$(printf '%s' "$stripped" | jq -S -c '.hooks // {}')" = "$(printf '%s' "$orig" | jq -S -c '.hooks // {}')" ] &&
        hkc=0
    slc=1
    [ "$(printf '%s' "$stripped" | jq -c '.statusLine?')" = "$(printf '%s' "$orig" | jq -c '.statusLine?')" ] && slc=0
    # A statusLine that changed and is still there was unwrapped.
    [ "$slc" = 0 ] || [ "$(printf '%s' "$stripped" | jq -c '.statusLine?')" = null ] || slc=w
    what=$(changed "$hkc" "$slc")
    if [ "$(printf '%s' "$stripped" | jq -S -c .)" = "$(printf '%s' "$orig" | jq -S -c .)" ]; then
        printf 'hooks     no cockpit hooks or statusLine in %s, nothing to remove\n' "$settings"
    elif [ "$dry" -eq 1 ]; then
        show_change "$stripped" "$what removed"
        printf 'dry-run: nothing written\n'
    else
        settings_write "$stripped"
        printf 'removed   %s from %s%s\n' "$what" \
            "$(settings_name "$settings" "$real")" "$bak_note"
    fi
    mod_step remove
    exit "$rc"
fi

if [ "$hooks" -eq 1 ]; then
    command -v jq >/dev/null 2>&1 || { printf 'jq is required for --hooks (the manual merge in README still works)\n' >&2; exit 1; }
    claude_cfg_dir || { printf 'neither CLAUDE_CONFIG_DIR nor HOME is set; cannot locate settings.json\n' >&2; exit 1; }
    settings="$claude_cfg/settings.json"
    fresh=0

    if [ -e "$settings" ]; then
        # Write at the resolved target: replacing a dotfiles-managed symlink with
        # a plain file loses the merge on the manager's next apply.
        real=$(resolve_link "$settings") || { cycle_msg "$settings"; exit 1; }
        orig=$(cat "$real") || { printf 'cannot read %s\n' "$settings" >&2; exit 1; }
    elif [ -L "$settings" ]; then
        # -e is false on a cycle too: only a chain that ends is dangling (#1288).
        resolve_link "$settings" >/dev/null || { cycle_msg "$settings"; exit 1; }
        # The write would follow the link to wherever it points, outside the config dir.
        printf 'refusing to follow the dangling symlink %s\n' "$settings" >&2
        exit 1
    else
        # No settings.json: {} stands for it in memory. The run makes the file once, at its final
        # rename, so an exit before that leaves none and its "untouched" is true (#2104).
        orig='{}'
        real="$settings"
        fresh=1
    fi
    settings_one "$settings"

    [ -z "$seen" ] || [ "$seen" = "$(settings_sum)" ] || {
        printf '%s changed since it was shown, so nothing is written: look at it again\n' \
            "$settings" >&2
        exit 1; }

    [ "$only" != mod ] || { mod_step install; hooks_end; }

    # Additive: their hooks stay, ours are appended unless a deep-equal entry
    # exists. norm makes an absent matcher equal "" and drops each hook's timeout, so a line of
    # ours whose timeout the user raised is not appended a second time (#2711).
    # A line a release took out of the example, ours_jq's retired($e) under its own event, is
    # stripped, and the user's own hooks on that event stay (#2112).
    # The example's statusLine goes in only where there is none: Claude Code runs one (#1813).
    # Under --wrap-statusline the user's own is wrapped instead: agent-context --pass first, and
    # the user's command, byte for byte, on its stdout (#2115). It is refused, the file untouched,
    # when it is no command a shell runs, or when its last byte is a backslash, which would join
    # the wrap's closing } to the command's last word.
    sl=$(printf '%s' "$orig" | jq -r --arg dir "$DIR" --arg pre "$pre" "$ours_jq"' sl_state') ||
        { printf 'merge failed; %s untouched\n' "$settings" >&2; exit 1; }
    if [ "$wrap" -eq 1 ] && [ "$sl" = theirs ]; then
        why=$(printf '%s' "$orig" | jq -r '.statusLine
            | if type != "object" then "is no JSON object"
              elif (.command | type) != "string" or .command == "" then "has no command to run"
              elif .type != "command" then "has a type other than command"
              elif .command | endswith("\\") then "has a command that ends in a backslash"
              else "" end') || { printf 'merge failed; %s untouched\n' "$settings" >&2; exit 1; }
        [ -z "$why" ] || {
            printf 'cannot wrap the statusLine in %s: it %s, and the file is untouched\n' \
                "$settings" "$why" >&2
            exit 1; }
    fi
    merged=$(jq -s "$ours_jq"'
        def norm: if type == "object"
            then . + {matcher: (.matcher // "")}
                | .hooks |= (if type == "array"
                    then map(if type == "object" then del(.timeout) else . end) else . end)
            else . end;
        .[0].hooks as $mine | .[1] as $theirs
        | (.[0].statusLine // error("examples/claude-hooks.json holds no statusLine")) as $line
        | ($theirs.hooks // {} | with_entries(.key as $k | .value |=
            (map(.hooks |= map(select([retired($k)?] != [true])))
             | map(select((.hooks | length) > 0))))) as $h
        | $theirs + if $only == "statusline" then {} else { hooks: (
            $h + ($mine | with_entries(
                .key as $k
                | .value = (($h[$k] // []) + [ .value[]
                    | select(. as $e | (($h[$k] // []) | map(norm) | index($e | norm)) == null) ])
              ))
          ) } end
        + (($theirs | sl_state) as $s | if $only == "hooks" then {} elif $s == "none" then {statusLine: $line}
           elif $s == "theirs" and $wrap == "1"
           then {statusLine: ($theirs.statusLine | .command |= wrap($line.command))}
           else {} end)' \
          --arg dir "$DIR" --arg pre "$pre" --arg wrap "$wrap" --arg only "$only" "$DIR/examples/claude-hooks.json" \
          <(printf '%s' "$orig")) \
        || { printf 'merge failed; %s untouched\n' "$settings" >&2; exit 1; }

    # Only .hooks and .statusLine, structurally, so a formatting-only difference is not a change.
    hk_same=0
    [ "$(printf '%s' "$merged" | jq -S -c '.hooks // {}')" = "$(printf '%s' "$orig" | jq -S -c '.hooks // {}')" ] &&
        hk_same=1
    slc=0
    case $only:$wrap:$sl in
        hooks:*) ;;
        *:none) slc=1 ;;
        *:1:theirs) slc=w ;;
    esac
    if [ "$hk_same" -eq 1 ] && [ "$slc" = 0 ]; then
        already_merged=1
    else
        already_merged=0
    fi
    what=$(changed "$((1 - hk_same))" "$slc")

    if [ "$dry" -eq 1 ]; then
        if [ "$already_merged" -eq 1 ]; then
            printf '%-9s already merged, nothing to do\n' "${only:-hooks}"
        else show_change "$merged" merged; todo=1
        fi
    elif [ "$already_merged" -eq 1 ]; then
        printf '%-9s already merged, nothing to do\n' "${only:-hooks}"
    else
        settings_write "$merged"
        printf 'merged    %s into %s%s\n' "$what" \
            "$(settings_name "$settings" "$real")" "$bak_note"
    fi
    [ "$sl" != theirs ] || [ "$wrap" -eq 1 ] || [ "$only" = hooks ] ||
        printf 'status    your own statusLine in %s is kept, and cockpit cannot tell if it %s\n' \
            "$settings" \
            "runs agent-context: if not, $(by_hand install --hooks --wrap-statusline) runs it after cockpit's"
    [ -n "$only" ] || mod_step install
    hooks_end
fi

[ "$uninstall" -eq 1 ] && exit "$rc"

case ":$PATH:" in
    *":$BIN:"*) ;;
    *) printf '\nNOTE: %s is not on your $PATH.\n' "$BIN" >&2 ;;
esac

# HOME may be unset here, since only XDG_BIN_HOME was needed above.
if [ -z "${HOME:-}" ]; then
    printf '\nHOME is not set; add this to your tmux config by hand:\n  %s\n' \
        "$(cockpit_conf_line "$DIR")" >&2
else
    # tmux loads each, so the run-shell line in any wires it, as --check reads it.
    conf=""; wst=1; cfs=()
    cockpit_conf_files
    for c in "${cockpit_confs[@]}"; do
        [ -r "$c" ] || continue
        [ -n "$conf" ] || conf="$c"
        cfs+=("$c")
    done
    [ "${#cfs[@]}" -eq 0 ] || { cockpit_conf_wired "$DIR" "${cfs[@]}"; wst=$?; }
    if [ -z "$conf" ]; then
        printf '\nNo tmux config found. Create %s with:\n  %s\n' \
               "$HOME/.tmux.conf" "$(cockpit_conf_line "$DIR")" >&2
    elif [ "$wst" -eq 2 ]; then
        # --check fails this row; a run-shell line beside tpm's would load the plugin twice.
        printf '\ntpm seems to manage cockpit in %s, not confirmed: %s.\n%s\n' "$cockpit_wired" \
               "$(cockpit_conf_tpm_text "$DIR")" 'Run install.sh --check.' >&2
    elif [ "$wst" -ne 0 ] && cockpit_conf_mention "$DIR" "${cfs[@]}"; then
        # bootstrap.sh appends nothing here, and a line added by hand could load two copies.
        # One decision, one message: the line bootstrap.sh prints (#1067).
        printf '\n%s line %s names cockpit; run install.sh --check\n' \
               "$cockpit_mention_file" "$cockpit_mention_n" >&2
    elif [ "$wst" -ne 0 ]; then
        printf '\nAdd this to %s, after the @cockpit_* options you set:\n  %s\n' \
               "$conf" "$(cockpit_conf_line "$DIR")" >&2
    fi
fi

exit "$rc"
