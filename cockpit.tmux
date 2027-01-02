#!/usr/bin/env bash
# tmux-cockpit. Load with:  run-shell '~/.tmux/plugins/tmux-cockpit/cockpit.tmux'
# Draws the status line and pane borders (scripts/lib/statusbar.conf; off with
# @cockpit_statusbar off), defaults the cockpit options, and binds every cockpit key.
# Keys and options are documented in KEYS.md, docs/reference/options.md, docs/accounts.md and
# docs/status-bar.md.
set -u

# A failed cd must stop here, not bind every key to /scripts/...
# The plugin root holds the REAL file: `me` follows any chain of links, a relative
# target read from its own link's folder (#1290).
me=${BASH_SOURCE[0]}; case $me in (*/*) ;; (*) me=./$me ;; esac
[ -L "$me" ] && me=$(n=0
    while [ -L "$me" ] && [ $((n += 1)) -le 40 ] && t=$(readlink "$me"); do
        case $t in (/*) me=$t ;; (*) me=${me%/*}/$t ;; esac; done; printf %s "$me")
DIR="$(cd -P "$(dirname "$me")" && pwd)" || exit 1

# COCKPIT_TUI_BIN, TUI_MIN and vnum, before anything reads them.
# shellcheck source=scripts/lib/tui.sh
. "$DIR/scripts/lib/tui.sh" || exit 1
# tpm hides plugin output, so an old tmux only hears this message. vnum_ge
# grades a master build (next-3.9) by its number and lets a bare word through.
# The server that loads this is the one asked, so the read waits for it, as the load's other calls
# do: with no version the floor and the 3.8 warning below would both be skipped. A busy server can
# cut the answer to "" (docs/troubleshooting.md), so it is asked three times.
for _ in 1 2 3; do
    tmux_version=$(tmux display-message -p '#{version}' 2>/dev/null)
    [ -z "$tmux_version" ] || break
done
if ! vnum_ge "$tmux_version" 3.8; then
    tmux display-message "tmux-cockpit needs tmux 3.8 or newer, and this server is $tmux_version: run bootstrap.sh, then restart tmux"
    exit 0
fi

# fesc: run-shell expands its command as a format, so a # in the install path
# must reach sh as a #.
# shellcheck source=scripts/lib/fmt.sh
. "$DIR/scripts/lib/fmt.sh" || exit 1
# marked_read, for the read of the agents list (#3114).
# shellcheck source=scripts/lib/pane.sh
. "$DIR/scripts/lib/pane.sh" || exit 1
# own_tmpdir, for give_back's probe dir (#947). A failed load must not stop the plugin's: the
# stand-in refuses every dir, so give_back leaves each key bound and pending, and says why.
# Keyed on the function, not on the source's status: an empty or cut file sources with 0.
# shellcheck source=scripts/lib/tmpdir.sh
. "$DIR/scripts/lib/tmpdir.sh" 2>/dev/null
declare -F own_tmpdir >/dev/null ||
    own_tmpdir() { own_tmpdir_why='tmpdir.sh did not load'; return 1; }
# claude_here and claude_hooks_read, for the hooks hint at the end of the load (#1740). A failed
# load must not stop the plugin's: that hint says it did not load. Keyed on the function, as above.
# shellcheck source=scripts/lib/claudedir.sh
. "$DIR/scripts/lib/claudedir.sh" 2>/dev/null

# A hint the user must act on (#1216). dmsg shows it to a client that is there now, but at a
# server's first start the config loads before any client has a session, and the message
# goes nowhere. So lhint also keeps it, and the end of the load puts it in
# @cockpit_load_hint: a one-shot hook shows it to the first client, and the reload key shows
# it in place of "config reloaded". A line about the saved settings and the agents list goes first
# (#3114), and one other may follow it on the same line, which a narrow client cuts. Of those one load gives at most one: a
# cockpit-tui that is missing, old or on another hook ABI, the save to restore, then Claude
# Code's hooks (#1740). Each # is doubled as dmsg sends it, so the draw shows the text as written
# (fesc keeps #[ and the draw read it as a style); the option is read as #{...}, which does
# not expand the value again. A fixed problem leaves nothing behind: each load starts clean.
tmux set-option -gu @cockpit_load_hint
# Cockpit's indexes, each for one purpose, as a second set-hook at an index drops the first: [8] the
# gauge, [9] the branch and the sweep, on hooks of their own, [10] the layout save, [11] the poller's
# wake, [12] the open panels, [13] a new session's number, [14] the pane that is opened, [15] the answer that is seen, and on client-detached the popups of a client that left. client-session-changed has [9], and [10] and [11] for lh_hook and tw_hook.
lh_hook='client-session-changed[10]'
# The one-shot shows the hint, then removes itself by the same $lh_hook it is armed under
# (#1299). The removal is added where the hook is set, on a line of its own, so no shell
# variable sits on a display-message line (#1096's scan reads the whole line).
lh_show="display-message -d 0 '#{@cockpit_load_hint}'"
tmux set-hook -gu "$lh_hook"
load_hint=
lhint() {                     # [-e] <text>, -e for an error, as dmsg's
    dmsg "$@"
    case $1 in -e) load_hint=$ERR_MARK${2//#/##} ;; *) load_hint=${1//#/##} ;; esac
}

# The agents cockpit knows, a|b|c, which cockpit-tui is built with too (data::KNOWN).
read -r known < "$DIR/scripts/lib/agent-names"
# A rename of an account that was cut off is ended before anything reads the account's name: its note is there then. It looks
# for agents on the folder, and a new server has no list of them yet. The list is made below, as a saved setting can change it.
rename_hint=''
# shellcheck source=scripts/lib/xdg.sh
if . "$DIR/scripts/lib/xdg.sh" && state_home && [ -e "$REPLY/tmux-cockpit/rename.json" ]; then
    tmux set-option -goq @cockpit_agents_glob "|$known|" ';' set-option -goq @cockpit_agents_made "|$known|"
    rename_hint=$(bound "$TUI_BOUND" "$COCKPIT_TUI_BIN" accounts settle 2>&1) || { err_line "$rename_hint"; rename_hint=$REPLY; }
    rename_hint=${rename_hint:+cockpit: ${rename_hint%%$'\n'*}}
fi

# The settings the user changed (#3129) are set before the first option is read, so they win over
# tmux.conf and each reader still asks tmux alone. The mark is there when an earlier load set some: with
# the file gone, they go back. The binary checks each value, and its line says what does not count.
fix_hint=''
if cockpit_saved_file; [ -e "$REPLY" ] || [ -n "$cockpit_xdg_wrong" ] ||
    [ -n "$(tmux show-options -gqv @cockpit_saved)" ]; then
    fix_hint=$(bound "$TUI_BOUND" "$COCKPIT_TUI_BIN" settings load 2>&1) ||
        { err_line "$fix_hint"; [ -n "$REPLY" ] || REPLY="cockpit-tui didn't answer"
          fix_hint="your saved settings don't count now: $REPLY. Press prefix R"; }
    fix_hint=${fix_hint:+cockpit: ${fix_hint%%$'\n'*}}
fi
[ -z "$rename_hint" ] || fix_hint=$rename_hint${fix_hint:+ · ${fix_hint#cockpit: }}

# The formats match a glob ("|a|b|c|"), since #{m/r:} recompiles its regex on every evaluation. Each
# load makes it from the list, so nobody sets it (#3114). It is never empty: tmux treats an empty
# pattern as matching every command.
# @cockpit_agents_made is the glob of the load before: any other one in its place is the user's, and
# the load says that it goes. A list that tmux did not give whole leaves the glob as it is.
agents_hint='' US=$'\037'
if ! ag=$(marked_read display-message -p "#{@cockpit_agents}$US#{@cockpit_agents_glob}$US#{@cockpit_agents_made}"); then
    agents_hint="cockpit: tmux didn't answer, so the agents stay as they were. Press prefix R"
    tmux set-option -goq @cockpit_agents_glob "|$known|"
else
    IFS=$US read -r agents glob made <<< "$ag"
    inner=${agents#'^('}; inner=${inner%')$'}
    case "$agents" in
        '') inner=$known ;;
        "^($inner)\$") case "$inner" in ''|*[!a-zA-Z0-9_.\|-]*) inner='' ;; esac ;;
        *) inner='' ;;
    esac
    if [ -z "$inner" ]; then
        inner=$known
        agents_hint="cockpit: @cockpit_agents is wrong, so it isn't used. Write it as ^(claude|codex)\$"
    elif [ -n "$glob" ] && [ "$glob" != "$made" ] && [ "$glob" != "|$inner|" ]; then
        agents_hint="cockpit: @cockpit_agents_glob isn't used. Write its names in @cockpit_agents, as ^(claude|codex)\$"
    fi
    tmux set-option -gq @cockpit_agents_glob "|$inner|" ';' set-option -gq @cockpit_agents_made "|$inner|"
fi
[ -z "$agents_hint" ] || fix_hint=${fix_hint:+$fix_hint · }${agents_hint#"${fix_hint:+cockpit: }"}
# #1248: where a popup is a pane of a window (tmux 3.9), a popup opens on the pane its client is on, names that
# client's pid in its command, and ends when that client has left. popup_open reads @cockpit_popup_client for the
# first two, from the client's own row, and scripts/popup-left does the third at each detach: tmux sends a client
# that loses its terminal the same hook. A tmux that did not say which kind it is gets none of it, and the load says so.
popup_pane='' popup_hint=''
popup_is_pane
case $? in
    0) popup_pane=1
       tmux set-option -g @cockpit_popup_client '#{client_pid} #{window_id} #{pane_id}' \; \
           set-hook -g 'client-detached[15]' "run-shell -b $(fesc "$(shq "$DIR/scripts/popup-left")")" ;;
    2) popup_hint="cockpit: tmux didn't answer, so a popup may open out of sight or stay after you leave. Press prefix R" ;;
esac
[ -z "$popup_hint" ] || fix_hint=${fix_hint:+$fix_hint · }${popup_hint#"${fix_hint:+cockpit: }"}
# Kept beside load_hint, not in it: the tests of a free load_hint below also decide the restore, and
# a list or a saved value to fix must not hold the automatic saves.
tmux set-option -gu @cockpit_fix_hint
[ -z "$fix_hint" ] || { lhint -e "$fix_hint"; fix_hint=$load_hint load_hint=''
    tmux set-option -g @cockpit_fix_hint "$fix_hint"; }

# The Claude Code hooks find agent-state through this, not a hardcoded path. A folder that ends
# in ; keeps it through cockpit_key_arg: tmux reads an argument that ends in ; as the end of its
# command (#1908).
tmux set-environment -g TMUX_COCKPIT_DIR "$(cockpit_key_arg "$DIR")"
tmux set-environment -gu TMUX_PANESTATE_DIR 2>/dev/null

# $HOME as a regex, held in an option so no character in it can break the format.
# Trailing slashes off: statusbar.conf matches it whole or followed by a / (#296). A HOME that
# ends in ; keeps it through cockpit_key_arg: tmux reads an argument that ends in ; as the end of
# its command (#1908). A % is doubled: the bar and display -p run strftime over the pattern
# after the HOME goes in, and a single % there is read as a time code (#2349).
home=${HOME:-/nonexistent}
while [ "$home" != / ] && [ "${home%/}" != "$home" ]; do home=${home%/}; done
home_re=$(printf '%s' "$home" | sed -e 's/[][\\.*^$+?(){}|]/\\&/g' -e 's/%/%%/g')
tmux set-option -gq @cockpit_home_re "$(cockpit_key_arg "$home_re")"

# Whether the tmux option $1 is as tmux ships it: its value is $2. What the user has set stays, so cockpit gives its
# own look only then. An empty value is the user's too, and a read that fails says nothing, so both leave it alone.
is_stock() {
    local v
    case $1 in popup-*) [ -z "$popup_pane" ] || return 0 ;; esac   # no such option there (#1248), so nothing of the user's
    v=$(tmux show-option -gv "$1" 2>/dev/null) && [ "$v" = "$2" ]
}
# --- status line and borders -----------------------------------------------------
# What this part sets, with the bar on, it can take back (#3114). For each tmux option that the load
# changes, @cockpit_bar_set_<option> keeps cockpit's value and @cockpit_bar_had_<option> the one
# before it. A load with the bar off puts the second back where the first still stands, so a value
# you set since stays, and drops both. tmux prints a value quoted as its config reads it, so the
# lines go back in as they came. Each set goes twice with -q, as NO_COLOR's below.
bar=$(tmux show-option -gqv @cockpit_statusbar)
bar_opts() { tmux show-options -s ';' show-options -g ';' show-options -gw; }
bar_keep() {                  # <bar_opts before the load>, the options now on stdin
    LC_ALL=C awk -v off="$([ "$bar" != off ] || echo 1)" '
        function put(n, v) { v = "set-option -gq " n " " v; print v; print v }
        { i = index($0, " "); if (!i) next
          n = substr($0, 1, i - 1); v = substr($0, i + 1); k = n; gsub(/[][]/, "_", k)
          set = "@cockpit_bar_set_" k; had = "@cockpit_bar_had_" k }
        NR == FNR { was[n] = v; next }
        off && n ~ /^@cockpit_bar_(set|had)_/ { print "set-option -gqu " n; next }
        n ~ /^@/ || !(n in was) { next }
        off { if ((had in was) && was[set] == v) put(n, was[had]); next }
        was[n] != v { if (was[n] != was[set]) put(had, was[n]); put(set, v) }
    ' <(printf '%s\n' "$1") - | tmux source-file -
}
bar_was=$(bar_opts)
# The script's path, shell-quoted, for the formats and hooks to expand: a format's
# value reaches sh as it is, where a tmux "..." string would eat shq()'s backslashes.
tmux set-option -g @cockpit_where_cmd "$(shq "$DIR/scripts/tmux-where")"
tmux source-file "$(gesc "$DIR/scripts/lib/statusbar.conf")"
# The lit row of cockpit's menus, in the accent colour. It goes with each menu, so tmux's own
# menu-selected-style stays as it is. The move menu reads it from an option, as its block is quoted.
menu_lit='bg=themeblue,fg=themeblack'

# NO_COLOR: every slot is the terminal's default colour (the slots are the bar's), and the current
# tab's fill is a slot. tmux expands
# each set's option name as a format, and a stall can cut it to "": a plain set then fails and
# drops the rest of the call, so the later slots kept their colour until the next load (#2774).
# Each set goes twice with -q: a cut name ends only its own copy, and the other one lands.
[ -z "${NO_COLOR:-}" ] || tmux set-option -gq @cockpit_no_color 1 ';' set-option -gq @cockpit_no_color 1
if [ -n "${NO_COLOR:-}" ] && [ "$bar" != off ]; then
    # its slots would show nothing, and tmux takes only colours for the lit row: a grey, and white on it
    menu_lit='bg=colour242,fg=colour231'
    set -- set-option -gq @cockpit_tab_bg themedarkgrey ';' set-option -gq @cockpit_tab_bg themedarkgrey ';'
    for slot in black white dark-grey light-grey blue red cyan yellow green magenta; do
        for th in dark light; do
            set -- "$@" set-option -sq "$th-theme-$slot" default ';' set-option -sq "$th-theme-$slot" default ';'
        done
    done
    tmux "$@"
fi
# The branch is a pane option these hooks push (a cockpit-tui bar-branch per event, never per
# redraw, #2467). Index 9 leaves a user's own hook at [0]; OSC 133 shells add a push per
# prompt, which catches a `git switch` typed in place. A missing or old board runs no push, and
# its output is dropped, so the load below says it once and clears every pane's branch.
for h in window-pane-changed session-window-changed client-session-changed \
         after-new-window after-split-window pane-shell-prompt pane-command-finished; do
    tmux set-hook -g "${h}[9]" 'run-shell -b "#{@cockpit_tui_cmd} bar-branch #{pane_id} >/dev/null 2>&1 || :"'
done
# When someone opens the pane of an agent that ended its turn with something still running: its circle stops blinking
# then (CALLS in tui/src/panestate.rs for the tab, `calls` in tui/src/board.rs for the board). A window that no client
# shows is not opened. go_to in scripts/lib/pane.sh runs the same, as no hook fires where that pane was in front
# already. run-shell's -t is only for its formats, so they name the pane. The recount writes the tab's sums. Index 14.
tmux set-option -g @cockpit_opened_mark "if-shell -F '#{&&:#{&&:#{pane_active},#{window_active}},#{&&:#{session_attached},#{==:#{@panestate},behind}}}' { \
    set-option -pqF -t #{pane_id} @cockpit_opened '##{T:@cockpit_now}' ; \
    run-shell -b \"exec ##{@cockpit_state_cmd} recount #{pane_id}\" }"
for h in window-pane-changed session-window-changed client-session-changed; do
    tmux set-hook -g "${h}[14]" "run-shell -C '#{E:@cockpit_opened_mark}'"
done
# When someone looks at a pane with an answer they have not seen (#3482, tui/src/hook/plugins/unseen.rs): the mark goes,
# so the board keeps that agent under its done line. They open it, or come back to a terminal that has it in front.
# go_to in scripts/lib/pane.sh runs the same, and scripts/cockpit-board where the board closes over the pane, as no hook
# fires then. A pane also comes in front when the one before it ends by itself, so the hooks ask for a key in the last 10 minutes too, AT_KEYS there:
# session_activity moves with keys and the focus, and not with what a pane prints. Index 15.
tmux set-option -g @cockpit_seen_mark "if-shell -F '#{&&:#{&&:#{pane_active},#{window_active}},#{&&:#{session_attached},#{!=:#{@cockpit_unseen},}}}' { \
    set-option -pqu -t #{pane_id} @cockpit_unseen }"
for h in window-pane-changed session-window-changed client-session-changed client-focus-in; do
    tmux set-hook -g "${h}[15]" "if-shell -F '#{e|<|:#{e|-|:#{T:@cockpit_now},#{session_activity}},600}' { run-shell -C '#{E:@cockpit_seen_mark}' }"
done
# Moving, also a pane into another window (pane-moved), killing or closing changes the summaries
# without a state transition, so these hooks recount every window and session (agent-state sweep). Debounced (#258):
# each event bumps @cockpit_sweep_seq in the server, no fork, and hands its sweep the
# new value; a sweep that finds a newer one after its pause leaves the work to it. The bump's
# set carries -q: a cut on its name (docs/troubleshooting.md) then ends only that set, and the
# sweep runs with the seq as it was, which its test still reads as its own (#2774).
tmux set-option -g @cockpit_state_cmd "$(shq "$DIR/scripts/agent-state")"
for h in window-linked window-unlinked pane-moved pane-exited after-kill-pane session-closed; do
    tmux set-hook -g "${h}[9]" 'set-option -gqF @cockpit_sweep_seq "#{e|+:#{@cockpit_sweep_seq},1}" ; run-shell -b "exec #{@cockpit_state_cmd} sweep #{@cockpit_sweep_seq}"'
done
# The poller's wake (#2255): a title that moves, a pane or window that comes or goes, a layout
# change or a resize can change what a background job's pane shows, so the poller reads now, not
# at its tick. `cockpit-tui poke` never waits, and says a fault itself; tmux would show its exit
# status in the pane, hence `|| :`. Index 11: the hooks above hold [8] to [10].
for h in pane-title-changed after-split-window after-new-window pane-exited \
         window-layout-changed after-resize-pane; do
    tmux set-hook -g "${h}[11]" 'run-shell -b "#{@cockpit_tui_cmd} poke >/dev/null 2>&1 || :"'
done
# The gauge follows the active pane, so a focus change can move the session's gauge
# cells (@cockpit_ctx_all, the tab budget). No shell: the state call's cells format, in the
# shape of put in tui/src/panestate.rs (#713): tmux 3.7+ cuts a format past 100 ms to "", so the
# test reads 1 only for an equal compare read whole, anything else writes, and the write is tested
# once more. The set carries -q: a cut on its name then ends only that set, and the retest still
# runs (#2479).
ct='#{?#{e|==:#{E:@cockpit_fmt_cells},#{@cockpit_ctx_all}},1,0}'
cs='set-option -qF @cockpit_ctx_all "#{E:@cockpit_fmt_cells}"'
tmux set-hook -g 'window-pane-changed[8]' "if -F '$ct' {} { $cs ; if -F '$ct' {} { $cs } }"
# Panes and windows that predate the hooks (a reload), in the background: run-shell
# waits on this script's output, so the job must not hold it open. The sweep also
# writes the formats the hooks above read (@cockpit_fmt_*).
{
    "$DIR/scripts/agent-state" sweep
    tmux list-panes -a -F '#{pane_id}' 2>/dev/null | while IFS= read -r p; do
        # bar-branch exits 0 for every pane id it takes, so a missing board, or one built before
        # bar-branch, fails it: then the pane's branch is cleared, as no push can keep it right
        # until the build (#2467). No label is made here.
        "$COCKPIT_TUI_BIN" bar-branch "$p" || tmux set-option -pu -t "$p" @cockpit_branch
    done
} >/dev/null 2>&1 &
# The overflow markers tmux draws where it cuts the tab row, set to cockpit's signs
# (@cockpit_sign_*, scripts/lib/statusbar.conf). Skipped when the markers in status-format[0] are
# neither stock's nor cockpit's, as they are yours. A format of yours that holds them and ends in ;
# keeps that ; through cockpit_key_arg: tmux reads an argument that ends in ; as the end of its
# command (#1908).
if [ "$bar" != off ]; then
    sf=$(tmux show-option -gv 'status-format[0]' 2>/dev/null)
    lm='#[list=left-marker]' rm='#[list=right-marker]'
    case "$sf" in *"$lm"*"$rm"*'#[list=on]'*)
        old=${sf#*"$lm"} old=${old%%'#[list=on]'*}
        case "$old" in "<$rm>"|*'@cockpit_'*)
            tmux set-option -g 'status-format[0]' \
                "$(cockpit_key_arg "${sf/"$lm$old"/"$lm#{E:@cockpit_sign_before}$rm#{E:@cockpit_sign_after}"}")" ;;
        esac ;;
    esac
fi

# --- the windows' names (#3064) -----------------------------------------------
# tmux names a window after its active pane's own name, by automatic-rename-format alone: one
# named by hand has automatic-rename off, so tmux leaves it. Cockpit's format is known by the
# option it reads, whatever that option holds. Any other but tmux's stock one is the user's and
# stays. The stock one may differ between tmux versions, so the first load on a server reads it, in
# the call that puts the old one back, and the next ones find it in @cockpit_rename_stock.
stock=''
wn=$(tmux show-options -gv automatic-rename-format 2>/dev/null)
if [ "$bar" != off ] && [ -n "$wn" ]; then       # an old one that was not read is never put back
    stock=$(tmux show-options -gqv @cockpit_rename_stock)
    # tmux's format time limit cuts one option name in a call at most, and that command then does
    # nothing: so each write goes twice with -q, and a read that came back empty is asked again.
    wo=$(cockpit_key_arg "$wn")
    for _ in 1 2; do
        [ -z "$stock" ] || break
        stock=$(tmux set-option -gqu automatic-rename-format ';' set-option -gqu automatic-rename-format ';' \
            show-options -gqv automatic-rename-format ';' \
            set-option -gq automatic-rename-format "$wo" ';' set-option -gq automatic-rename-format "$wo" 2>/dev/null)
        [ -z "$stock" ] || tmux set-option -g @cockpit_rename_stock "$(cockpit_key_arg "$stock")"
    done
fi
if [ -n "$stock" ]; then      # one that was not read is left to the next load, so nothing is touched
    # The active pane's own name, else tmux's stock format. With the panel in front, its agent's pane
    # is asked: @cockpit_at_name spells the loop that finds it, as a loop's inside cannot see
    # @cockpit_for. It finds none for a panel moved to a window of its own, which gets tmux's. A
    # border or a tab must not read it: it walks the window's panes.
    tmux set-option -g @cockpit_pane_name '#{?#{!=:#{@cockpit_role},},#{@cockpit_role},#{E:@cockpit_rename_stock}}' ';' \
        set-option -g @cockpit_at_name '##{P:##{?##{==:##{pane_id},#{@cockpit_for}},##{E:@cockpit_pane_name},}}' ';' \
        set-option -g @cockpit_window_name '#{?#{&&:#{@cockpit_for},#{!=:#{E:#{E:@cockpit_at_name}},}},#{E:#{E:@cockpit_at_name}},#{E:@cockpit_pane_name}}'
    ours='#{E:@cockpit_window_name}'
    case "$wn" in
        "$ours") ;;
        "$stock"|*@cockpit_window_name*) tmux set-option -g automatic-rename-format "$ours" ;;
    esac
fi
# tmux's messages, prompts, copy mode and lists are yellow, which is cockpit's colour for an agent that left something running. They
# take the looks of scripts/lib/statusbar.conf where they are as tmux ships them (#3238), or still as an earlier load
# set them, so an update's new look is there after a reload.
if [ "$bar" != off ]; then
    look() {                  # <option> <tmux's value> <cockpit's>
        local ours
        ours=$(tmux show-option -gqv "@cockpit_bar_set_$1" 2>/dev/null)
        if is_stock "$1" "$2" || { [ -n "$ours" ] && is_stock "$1" "$ours"; }; then tmux set-option -g "$1" "$3"; fi
    }
    marked='#{E:@cockpit_look_attr},bg=#{E:@cockpit_look_marked},fg=#{E:@cockpit_look_fg}'
    message='#{E:@cockpit_look_attr},#{?#{E:@cockpit_is_error},#{E:@cockpit_look_error},bg=#{E:@cockpit_look_message}#,fg=#{E:@cockpit_look_fg}}'
    lit='#{E:@cockpit_look_attr},bg=themeblue,fg=themeblack'
    # a prompt inside a pane fills no more than its own cells
    fill='#{?#{m/r:(^|#,)IS(PANE|MODE)($|#,),#{prompt_flags}},,fill='
    look message-style "bg=themeyellow,fg=themeblack,${fill}themeyellow}" "$message,$fill#{E:@cockpit_look_message}}"
    look message-command-style "bg=themeblack,fg=themeyellow,${fill}themeblack}" "$message,$fill#{E:@cockpit_look_message}}"
    look mode-style noattr,bg=themeyellow,fg=themeblack "noattr,$marked"
    look copy-mode-match-style bg=themecyan,fg=themeblack "$marked"
    look copy-mode-current-match-style bg=thememagenta,fg=themeblack "#{?#{E:@cockpit_look_plain},underscore#,,}$lit"
    look copy-mode-mark-style bg=themeyellow,fg=themeblack "$lit"
    look copy-mode-current-line-number-style fg=themeyellow fg=themeblue
fi
bar_opts | bar_keep "$bar_was"

# --- keys ---------------------------------------------------------------------
# A key the plugin lets go of gets its stock binding back, or is unbound if stock
# has none (#258). Stock is read from a throwaway server started with no config on
# a private socket, so every key works (Space, ?, digits, punctuation, not only the
# letters a table listed) and a reload cannot mistake an earlier load's binding for
# stock. The server has no session, so it exits after the one call. A fixed short
# base, not $TMPDIR: a socket path past about 104 bytes cannot be bound. Only
# tmux's "unknown key" (stock has none) unbinds. A lookup that fails any other way
# (no dir, no server, no answer) is not "binds nothing": the key stays as it is,
# a message says why, and the 1 sends it to the next load's retry (#290).
# stock_keys asks that server: list-keys' own words in out, or 1 with the reason in err.
stock_keys() {                # <list-keys argument>...
    local d
    out="" err=""
    # /tmp first for its short path; TMPDIR where /tmp is read-only (Termux). Each answer is
    # taken only when it is a fresh dir of the user's own, as the rm -rf below removes it (#947).
    if ! own_tmpdir d /tmp/cockpit-gb.XXXXXX 2>/dev/null &&
       ! own_tmpdir d "${TMPDIR:-/tmp}/cockpit-gb.XXXXXX" 2>/dev/null; then
        # :-unknown: an empty or cut tmpdir.sh leaves it unset, and set -u would end the load.
        err="no temp dir, own_tmpdir: ${own_tmpdir_why:-unknown}"
    elif out=$(env -u TMUX tmux -S "$d/s" -f /dev/null start-server \; \
            list-keys "$@" 2>"$d/err") && [ -n "$out" ]; then
        rm -rf -- "$d"
        return 0
    else
        read -r err < "$d/err"
        rm -rf -- "$d"
    fi
    return 1
}
# A key or a tap of tmux's own that could not be read stays as it is, and the next load tries again.
not_back() { dmsg -e "cockpit: one of tmux's own keys isn't back yet: $1. Press prefix R"; }    # <key>
give_back() {                 # <key> -> 1 when tmux's own binding could not be read
    local key=$1 k out err r note cmd
    # tmux reads an argument that ends in ; as a command separator: ;, M-; and C-; (#1151).
    k=$(cockpit_key_arg "$key")
    if stock_keys -T prefix -F "#{key_repeat}"$'\037'"#{key_note}"$'\037'"#{key_command}" -- "$k"; then
        IFS=$'\037' read -r r note cmd <<< "$out"
        [ "$r" = 1 ] && r=-r || r=""
        tmux bind-key ${r:+"$r"} -N "$note" -T prefix -- "$k" "$cmd"
        return 0
    fi
    case "$err" in "unknown key: "*) tmux unbind-key -T prefix -- "$k"; return 0 ;; esac
    not_back "$key"
    return 1
}
# Still cockpit's <name> binding: its note, and only its note (#1379). A key with no
# note, or another note, is the user's, whatever it runs. tmux compares the note itself.
# It prints a note's tab, \037 and newline raw, so no separator cuts a note from what
# follows it: a user's note that began with cockpit's and a \037 was read as cockpit's,
# and the key given back (#1135). The key goes in escaped: a bare ; ended list-keys, which
# then listed the whole table (#1151). -N, as cockpit_noted_key's: a load that outlives its
# server starts none here (#2615).
owned() {                     # <name> <key> -> 0 ours, 1 the user's
    local f
    f="#{?#{==:#{key_note},$(cockpit_key_note "$1")},noted,}"
    [ "$(tmux -N list-keys -T prefix -F "$f" -- "$(cockpit_key_arg "$2")" 2>/dev/null)" = noted ]
}
# A key with no option to move it, such as a click, is cockpit's to take only while it is free: it runs
# what tmux's own does, or it has the note of cockpit's <name>. read_keys reads a table once for all of
# its keys, and free_key says of one whether it is free, with the command of tmux's own in REPLY.
# tmux lists the ; between two commands as \;. Only bind-key reads that so: in an if-shell it is an
# argument, and the command fails. So both lists get a plain one.
read_keys() {                 # <name> <table> -> 1 when either could not be read, and why in err
    local out
    stock_keys -T "$2" -F "#{key_string}"$'\037'"#{key_command}" || return 1
    keys_stock=${out// \\; / ; }
    keys_live=$(tmux -N list-keys -T "$2" -F "#{key_string}"$'\037'"#{?#{==:#{key_note},$(cockpit_key_note "$1")},ours,}"$'\037'"#{key_command}" 2>/dev/null)
    keys_live=${keys_live// \\; / ; }
    [ -n "$keys_live" ]
}
free_key() {                  # <key, as list-keys writes it> -> 1 when it is the user's
    local k by cmd whose='' live=''
    REPLY=''
    while IFS=$'\037' read -r k cmd; do [ "$k" != "$1" ] || REPLY=$cmd; done <<< "$keys_stock"
    while IFS=$'\037' read -r k by cmd; do [ "$k" != "$1" ] || whose=$by live=$cmd; done <<< "$keys_live"
    [ "$whose" = ours ] || [ "$live" = "$REPLY" ]
}

# Lowercase keys: a Shift-letter chord dies under Caps Lock or a non-Latin layout.
# Each effective key stays in a variable (empty = off) for the agents menu.
# Every key option is read here: a value written '\;' is the key ; (#1209).
keyopt() { cockpit_key_plain "$(tmux show-option -gqv "$1")"; }    # <option>
key() {                       # <option> <default> -> the key, empty when off
    local k; k=$(keyopt "$1")
    case "$k" in off) ;; "") printf '%s' "$2" ;; *) printf '%s' "$k" ;; esac
}
# A key tmux refuses (unknown key: a b) binds nothing. The load says so, with the option
# as written and tmux's own words, and records nothing: a key it never bound is not one
# to give back. The caller drops the key, as off does, so no menu row replays it, and
# never falls back to the default, which may be a key the user bound to something else
# (#1210).
refused() {                   # <name> <tmux's error> -> 1
    local opt=@cockpit_${1}_key v e=${2%%$'\n'*} p
    v=$(tmux show-option -gqv "$opt")
    dmsg -e "cockpit: [$v] is no key, so $opt has none. Choose another in the settings"
    # The move loop gave back any key a record named that differs from this value (#1229). A
    # record left here is this very key: the last load bound it, and this load's bind failed
    # for a reason outside the key. It goes back, as off's would, so the message holds. One
    # that cannot be given back keeps its record, and the next load tries again (#1226).
    p=$(tmux show-option -gqv "@cockpit_${1}_bound")
    if [ -n "$p" ] && owned "$1" "$p"; then
        give_back "$p" || return 1
    fi
    tmux set-option -gu "@cockpit_${1}_bound"
    return 1
}
# Every cockpit key is bound with a "cockpit: <name>" note and recorded in
# @cockpit_<name>_bound, so the next load knows which keys were its own. A key that
# ends in ; goes in escaped, or tmux reads that ; as the end of the command (#1152).
ckey() {                      # <name> <key> <command...> -> 1 when tmux refused the key
    local n=$1 k err; k=$(cockpit_key_arg "$2"); shift 2
    if ! err=$(tmux bind-key -N "$(cockpit_key_note "$n")" -- "$k" "$@" 2>&1); then
        refused "$n" "$err"; return 1
    fi
    tmux set-option -g "@cockpit_${n}_bound" "$k"
}
# The reload, move and fullscreen bindings are blocks, so they go in on stdin
# (source-file -), and a key tmux refuses fails that as it fails bind-key (#1210).
skey() {                      # <name> <key>, its bind-key block on stdin -> 1 when refused
    local err
    if ! err=$(tmux source-file - 2>&1); then refused "$1" "$err"; return 1; fi
    tmux set-option -g "@cockpit_${1}_bound" "$(cockpit_key_arg "$2")"
}

# Every key is settled before any is bound or given back, so giving an old one
# back can never undo a binding this load makes.
menuk=$(keyopt @cockpit_menu_key)
case "$menuk" in off) menuk="" ;; "") menuk=a ;; esac
sk=$(key @cockpit_sessions_key s)
jk=$(key @cockpit_jump_key u)
ik=$(key @cockpit_info_key i)
pk=$(key @cockpit_panel_key f)
bk=$(key @cockpit_board_key w)
rk=$(key @cockpit_review_key r)
rlk=$(key @cockpit_reload_key R)
mk=$(key @cockpit_move_key M)
fsk=$(key @cockpit_fullscreen_key e)
ak=$(key @cockpit_start_key q)
brk=$(key @cockpit_branch_key b)
gk=$(key @cockpit_go_key 0)
# y: stock tmux 3.8 binds g (switch-client -T move), and the example config h j k l v.

# A reload that turns a key off or moves it gives the old key back, unless it is
# no longer ours: the user bound it since. A key another cockpit key takes this
# load is given back too, then bound again below. One that could not be given
# back waits in @cockpit_giveback for the next load, since the <name>'s own record
# moves on to its new key. Each name and key stays whole: a list split on spaces read
# a value's stray word ('q info:i') as a name's own key and kept the old key bound,
# and tmux binds a key holding a space (' ', 'M- '), whose record then split (#1229).
now=(menu "$menuk" sessions "$sk" jump "$jk" info "$ik" panel "$pk" board "$bk"
     review "$rk" reload "$rlk" move "$mk" fullscreen "$fsk" start "$ak"
     branch "$brk")
# 0 is tmux's window 0, so with no option set cockpit takes it only where no window has that number, no other key of
# cockpit's is on it, and it is free.
if [ -z "$(keyopt @cockpit_go_key)" ]; then
    gk=""
    for ((i = 1; i < ${#now[@]}; i += 2)); do [ "${now[i]}" != 0 ] || break; done
    if [ "$(tmux show-option -gv base-index)" = 0 ] || [ "$i" -lt "${#now[@]}" ]; then :
    elif err='' && read_keys go prefix; then ! free_key 0 || gk=0
    else not_back 0
    fi
fi
now+=(go "$gk")
takes() {                     # <name> <key> -> 0 when <name> binds <key> this load
    local i
    for ((i = 0; i < ${#now[@]}; i += 2)); do
        [ "${now[i]}" = "$1" ] && { [ "${now[i+1]}" = "$2" ]; return; }
    done
    return 1
}
# @cockpit_giveback is "<name>:<key>" entries joined by spaces. When a key holds a space
# (' ' is Space), each entry goes after a newline instead: tmux binds no key holding one.
todo=()
gb=$(tmux show-option -gqv @cockpit_giveback)
case $gb in
    $'\n'*) while IFS= read -r nk; do [ -z "$nk" ] || todo+=("$nk"); done <<< "${gb#?}" ;;
    *) set -f; for nk in $gb; do todo+=("$nk"); done; set +f ;;
esac
for ((i = 0; i < ${#now[@]}; i += 2)); do
    n=${now[i]}
    prev=$(tmux show-option -gqv "@cockpit_${n}_bound")
    [ -n "$prev" ] && [ "$prev" != "${now[i+1]}" ] || continue
    todo+=("$n:$prev")
    tmux set-option -gu "@cockpit_${n}_bound"
done
left=""
for nk in ${todo[@]+"${todo[@]}"}; do
    takes "${nk%%:*}" "${nk#*:}" && continue      # its own key again: bound below
    owned "${nk%%:*}" "${nk#*:}" || continue     # the user's now: nothing to give back
    give_back "${nk#*:}" || left="$left"$'\n'"$nk"
done
# Space-joined unless a key holds a space or a tab. The list's last pair may end in ;,
# which tmux would cut off it (#1151).
if [ -n "$left" ]; then
    case ${left#?} in *[$' \t']*) ;; *) left=${left//$'\n'/ }; left=${left# } ;; esac
    tmux set-option -g @cockpit_giveback "$(cockpit_key_arg "$left")"
else tmux set-option -gu @cockpit_giveback; fi
unset -f takes

Q_BRANCH=$(shq "$DIR/scripts/tmux-branch")
Q_OPEN=$(shq "$DIR/scripts/tmux-open-path")
# The board, review, branch and info keys run scripts/key-popup by run-shell
# -b, which expands '#{client_name}' and '#{E:@cockpit_at}' at the press. The launcher hands the
# popup's script its words: the pane to every script but cockpit-board and cockpit-settings, and
# the client to cockpit-board and tmux-branch (#2566).
Q_KEYPOP=$(fesc "$(shq "$DIR/scripts/key-popup")")

if [ "$(tmux show-option -gqv mouse)" != on ]; then
    tmux display-message "tmux-cockpit: taps need the mouse: 'set -g mouse on', or cockpit's settings"
fi

# Browse folder is the menu's o row. That row and the path tap both send o to
# the cockpit table, and this binding opens the pane's folder in the cockpit-tui
# file browser (#363). run-shell expands #{E:@cockpit_at}; the script's path goes
# through fesc as pick_on's does. The client goes first, so the popup and its notes open on the
# one that pressed, not the most recently active (#2630).
tmux bind-key -T cockpit o run-shell -b "$(fesc "$Q_OPEN") --folder '#{client_name}' '#{E:@cockpit_at}'"
# tmux keeps its drag flag when a popup eats the release and turns the next press
# into MouseDragEnd1<where>, losing a tab click (#21). Stock leaves this unbound.
# tmux hands a drag's end to what is under the mouse, so text selected in a floating pane and
# let go outside it was not copied (#3013). Then the active pane still holds the selection, and
# send-keys runs that pane's own MouseDragEnd1Pane from its copy mode table, yours if you bound it.
# A keyboard selection is copied too when its pane is moved by the border or scrolled by the bar:
# tmux says the same of both drags at their end.
# The places are all that tmux 3.8 names (KEYC_MOUSE_STRING in tmux.h). None has a stock binding
# outside copy mode. The SideStatus ones of tmux 3.9 are left out: 3.8 refuses a key it does not know.
# The panel takes the mouse itself, so it gets the release, as the terminal writes it. A tab press lost to
# #21 looks the same here, but its own release still comes, at the same column, and MouseUp1Status takes it.
# Any other tab click begins with a press, and MouseDown1Status below then ends what an earlier drag left.
# In copy mode the release would be keys, so the panel gets none there, and the window stays all the same.
drag_on="if-shell -F -t '{active}' '#{!:#{pane_in_mode}}' { send-keys -t '{active}' -H 1b 5b 3c 30 3b 31 3b 31 6d }"
drag_out=(set-option -gu @cockpit_press '\;' if-shell -F -t '{active}' '#{&&:#{E:@cockpit_floats},#{!=:#{selection_start_x},}}'
  "send-keys -t '{active}' MouseDragEnd1Pane")
drag_to='#{&&:#{@cockpit_for},#{mouse_sgr_flag}}'
drag_in="if-shell -F -t '{active}' '$drag_to' \"$drag_on\""
tmux bind-key -n MouseDragEnd1Status "${drag_out[@]}" "if-shell -F -t '{active}' '$drag_to' {
    $drag_on ; set-option -gF @cockpit_drag_end '#{mouse_x}' } 'switch-client -t ='"
# A press on a link of the Claude toolbar may come here too, as below, and its release then opens the link.
to_link='#{m/r:^cockpit:(used|accounts)$,#{mouse_hyperlink}}'
tmux bind-key -n MouseDragEnd1Pane if-shell -F "$to_link" 'set-option -g @cockpit_link_press late' '\;' "${drag_out[@]}" "if-shell -F -t = '#{pane_active}' 'send-keys -M' { $drag_in 'send-keys -M' }"
drag_out+=("$drag_in")
for at in Status{Left,Right,Default} Scrollbar{Up,Slider,Down} Empty Border Control{0..9}; do
  tmux bind-key -n "MouseDragEnd1$at" "${drag_out[@]}"
done
# [z] and [u] (8) and [x] (9) act at the release, and only at one whose press was on the same button of the same
# pane, by the same client: a press may change what is under the mouse, and its release is then for none of it
# (#3359). A drag's end elsewhere ends the press. One here is the release of a press that moved on the button,
# or else it may be a press that tmux took for a drag's end, which its own release then follows.
who='#{client_name} #{pane_id}'
border_tap() {                # <8 or 9> <what a tap does>
    local act="set-option -gu @cockpit_press ; $2"
    # without drag_out's first command, which ends the press
    tmux bind-key -n "MouseDragEnd1Control$1" if-shell -F "#{==:$1 $who,#{@cockpit_press}}" "$act" \
        "set-option -gF @cockpit_press 'lost $1 $who'" '\;' "${drag_out[@]:4}"
    tmux bind-key -N "$(cockpit_key_note clicks)" -n "MouseUp1Control$1" \
        if-shell -F "#{==:$1 $who,#{s/^lost //:@cockpit_press}}" "$act"
}
# The same lost press on a pane or a border (#53) is caught on its release. While the flag
# is set, tmux 3.8's server-client.c turns the press into a drag end, which stock forwards
# unbound, and its release then arrives as MouseUp1Pane or MouseUp1Border. A real drag's
# release is the drag end itself, so a drag that ends over another pane keeps focus. These
# do what stock's MouseDown1Pane and MouseDown1Border do, and send-keys -M hands the release
# on, as stock's unbound key did. A root MouseUp1Pane or MouseUp1Border of yours is replaced.
# A click on a link of the Claude toolbar (tui/src/hook/statusline.rs) opens what the menu's key does for
# that pane (#3238). It acts on the press, so a double click opens once, and the program in the pane gets
# none of it. The address is only compared, as any program can print one. @cockpit_links tells the toolbar
# that its links work, so it draws none while MouseDown1Pane is the user's.
# The rest of a click belongs to whoever took its press, which @cockpit_link_press says: taken, by
# cockpit, or late, for one that tmux made a drag end. That one went to the program, so its release does too.
pressed="#{?$to_link,#{@cockpit_link_press},}"
opens="set-option -g @cockpit_link_press taken ; select-pane -t= ; switch-client -T cockpit ;
    if-shell -F '#{==:#{mouse_hyperlink},cockpit:used}' 'send-keys -K u' 'send-keys -K y'"
tmux set-option -gu @cockpit_link_press
tmux bind-key -n MouseUp1Pane if-shell -F "#{==:$pressed,taken}" '' \
    "select-pane -t= ; send-keys -M ; if-shell -F '#{==:$pressed,late}' { $opens }"
tmux bind-key -n MouseUp1Border select-pane -t=
if err='' && read_keys clicks root; then
    links=off
    for k in MouseDown1Pane SecondClick1Pane DoubleClick1Pane TripleClick1Pane; do
        free_key "$k" || continue
        case "$k" in
            MouseDown1Pane) links=on; ours=("$to_link" "$opens") ;;
            *) ours=("#{==:$pressed,taken}" '') ;;
        esac
        tmux bind-key -N "$(cockpit_key_note clicks)" -n "$k" if-shell -F "${ours[@]}" "${REPLY:-send-keys -M}"
    done
    ! free_key MouseDown1Status ||
        tmux bind-key -N "$(cockpit_key_note clicks)" -n MouseDown1Status "set-option -gu @cockpit_drag_end${REPLY:+ ; $REPLY}"
    # with your own on the press or the release, [z] is all yours
    if free_key MouseUp1Control8; then
        if free_key MouseDown1Control8; then
            tmux bind-key -N "$(cockpit_key_note clicks)" -n MouseDown1Control8 set-option -gF @cockpit_press "8 $who"
            # tmux 3.8 has one pane in full screen at a time, and the first -Z only ends another pane's
            border_tap 8 "if-shell -F '#{pane_zoomed_flag}' 'resize-pane -Z' { resize-pane -Z ; if-shell -F '#{!:#{pane_zoomed_flag}}' 'resize-pane -Z' }"
        else tmux unbind-key -q -n MouseUp1Control8; fi
    fi
    tmux set-option -g @cockpit_links "$links"
else
    not_back "a tap on [z]"
fi
# A goto moves the pressing client, not the most recently active one (#360): key-popup passes
# it, with the pane. The title names the folder the popup opens, the pane's work folder
# (#1345): run-shell, without -b so the popup waits for it, keeps that folder's name on the
# pane. Its ## is run-shell's, so display-popup's -T gets the format and expands it on the pane.
# The tap on the branch and the menu's row press this b too, so they work with any prefix key or none.
tmux bind-key -T cockpit b run-shell "$(fesc "$Q_BRANCH") --title '#{E:@cockpit_at}'" '\;' \
    run-shell -b "$Q_KEYPOP '#{client_name}' '#{E:@cockpit_at}' '#{client_width}' '#{client_height}' \
Branches '##{@cockpit_branch_title}' $(fesc "$Q_BRANCH")"
[ -z "$brk" ] || ckey branch "$brk" switch-client -T cockpit '\;' send-keys -K b || brk=""

# Replaces stock choose-tree on s; tmux 3.8 took g for its floating-pane menu.
# tm --popup opens the popup itself: its height follows the session count,
# which a display-popup size cannot express. The pane goes in for a new session's
# folder: inside the popup the session's active pane may be the popup (#494).
Q_TM=$(shq "$DIR/scripts/tm")
Q_TM_POPUP="$(fesc "$Q_TM") --popup '#{client_name}' '#{session_id}' '#{client_width}' '#{client_height}' '#{E:@cockpit_at}'"
[ -z "$sk" ] || ckey sessions "$sk" run-shell -b "$Q_TM_POPUP" || sk=""
# The saves picker is the menu's COCKPIT_SAVES_LETTER row (#1691 task 5), in a popup tm opens as
# it does the sessions'. The row replays the letter in the cockpit table, as the t and o rows do,
# and cockpit_saves_key names it: fmt.sh writes it once (#1826).
tmux bind-key -T cockpit "$COCKPIT_SAVES_LETTER" run-shell -b "$Q_TM_POPUP --layouts"

# A key that leads to another pane, or into a menu, starts no program and waits for nothing: tmux 3.9 hands the keys
# typed during a run-shell to the pane that is being left, where 3.8 held them (#3447, #3457). A format writes the
# command into @cockpit_act, and $act, the next lines of each such key, runs it in the same turn of the server. So a name
# in such a text goes through #{qa:}, and the rest of it is ids that tmux gives.
#
# tmux reads a command alias when it parses a word, and if-shell parses its word as it runs. So the text goes into an
# alias, and that word runs it as the key's own commands. set-hook -R would run it with every after- hook off, cockpit's
# and yours. The text first removes the alias, and a load removes one that a press left. An alias of yours at that number
# stays, and the key says so. Each text ends in the comment "# end<pid>", which a text that tmux cut lacks.
act_at='command-alias[7741]'
tmux if-shell -F "#{m:cockpit-act=*,#{$act_at}}" "set-option -su $act_at"
act="if-shell -F '#{?#{$act_at},#{m:cockpit-act=*,#{$act_at}},1}' {
        set-option -sqF $act_at 'cockpit-act=set-option -su $act_at ; #{@cockpit_act}'
        set-option -gqu @cockpit_act
        if-shell -F '#{m:cockpit-act=*# end#{pid},#{$act_at}}' cockpit-act {
            set-option -squ $act_at
            display-message -d 0 '${ERR_MARK}cockpit: tmux took too long. Press the key again'
        }
    } {
        set-option -gqu @cockpit_act
        display-message -d 0 '${ERR_MARK}cockpit: this key needs $act_at, which has an alias of yours. Move yours to another number'
    }"

# The panes that wait for you, as the bar shows them: a blocked agent, then a review not sent, then one not read. Each in
# the order of the sessions' numbers, windows and panes, and a pane in two sessions is there twice.
waits() {                     # <the test of a pane>
    local n
    for n in 1 2 3 4 5 6 7 8 9 ''; do
        printf '%s' "#{S/i:#{?#{==:#{@cockpit_num},$n},#{W/i:#{P/i:#{?$1,#{pane_id} ,}}},}}"
    done
}
# tmux stops a format after 0.1 s and leaves the rest out, the pid at the end too. Then the key moves nothing.
# @cockpit_jump_once moves the list's first pane to @cockpit_jump_list, takes its other places out of @cockpit_jump_rest,
# and goes on until none is left. With a pane there twice, the key could skip the ones between its two places (#3046).
# The list then goes twice, so the one after the last is the first. @cockpit_jump_next is the one after the key's pane,
# or the first.
if [ -n "$jk" ]; then
    # the test that costs little goes first: tmux runs the next one only for the few panes that pass
    asks='#{?#{==:#{@panestate},needs-input},#{?#{E:@cockpit_own},,#{E:@cockpit_waiting}},}'
    review=",#{?$asks,,#{E:@cockpit_is_agent}},}"
    tmux set-option -g @cockpit_waits "$(waits "$asks"
        for w in sent pending; do waits "#{?#{==:#{@cockpit_review},$w}$review"; done)"
    tmux set-option -g @cockpit_jump_once "if-shell -F '#{@cockpit_jump_rest}' {
        set-option -gF @cockpit_jump_first '#{s| .*| |:@cockpit_jump_rest}'
        set-option -gF @cockpit_jump_rest '#{s|#{@cockpit_jump_first}||:@cockpit_jump_rest}'
        set-option -gaF @cockpit_jump_list '#{@cockpit_jump_first}'
        set-hook -R @cockpit_jump_once
    }"
    tmux set-option -g @cockpit_jump_next '#{s| .*||:#{s|^(.* )?#{E:@cockpit_at} (%[0-9]+) .*|\2 |:@cockpit_jump_list}}'
    skey jump "$jk" <<EOF || jk=""
bind-key -N $(shq "$(cockpit_key_note jump)") -- $(shq "$jk") {
    set-option -gF @cockpit_jump_rest '#{E:@cockpit_waits}end#{pid}'
    if-shell -F '#{m:*end#{pid},#{@cockpit_jump_rest}}' {
        set-option -gF @cockpit_jump_rest '#{s|end.*||:@cockpit_jump_rest}'
        set-option -g @cockpit_jump_list ''
        set-hook -R @cockpit_jump_once
        set-option -gF @cockpit_jump_list '#{@cockpit_jump_list}#{@cockpit_jump_list}'
        if-shell -F '#{@cockpit_jump_list}' {
            set-option -gqF @cockpit_act 'switch-client -t #{E:@cockpit_jump_next} ; select-window -t #{E:@cockpit_jump_next} # end#{pid}'
            $act
        } {
            display-message 'cockpit: no agent is waiting for you'
        }
    } {
        display-message -d 0 '${ERR_MARK}cockpit: tmux took too long to list the agents. Press the key again'
    }
}
EOF
fi
[ -n "$jk" ] || for o in waits jump_once jump_next; do tmux set-option -gu "@cockpit_$o"; done   # off or refused

# The info screen is cockpit-tui's own (#252); esc or q closes it, so no `read`.
# scripts/cockpit-info passes @cockpit_icons on, read at open, so setting the option needs no
# reload (#293, #2107).
[ -z "$ik" ] || ckey info "$ik" run-shell -b "$Q_KEYPOP '#{client_name}' '#{E:@cockpit_at}' \
'#{client_width}' '#{client_height}' Info '' \
$(fesc "$(shq "$DIR/scripts/cockpit-info")")" \
        || ik=""

# The menu's Skills and MCP servers… row (#3238).
tmux bind-key -T cockpit u run-shell -b "$Q_KEYPOP '#{client_name}' '#{E:@cockpit_at}' '#{client_width}' \
'#{client_height}' 'Skills and MCP servers' '' $(fesc "$(shq "$DIR/scripts/cockpit-used")")"
# The menu's Settings… row (#3130).
tmux bind-key -T cockpit s run-shell -b "$Q_KEYPOP '#{client_name}' '#{E:@cockpit_at}' '#{client_width}' \
'#{client_height}' Settings '' $(fesc "$(shq "$DIR/scripts/cockpit-settings")") 'COCKPIT_PANEL_MODE=#{E:@cockpit_panel_form}'"
if [ -n "$pk" ]; then
    ckey panel "$pk" run-shell -b "$(fesc "$(shq "$DIR/scripts/cockpit-panel")") --open -p '#{E:@cockpit_at}' -c '#{client_name}'" || pk=""
fi

# An open panel is in view only while it is the active pane, or a jump to an agent that waits would
# land under it (#3062): behind another pane it lies past the window's right edge, and runs on. tmux
# shrinks a floating pane with its window, as when a phone looks at it, and never grows it back.
for h in window-pane-changed window-resized; do
    tmux set-hook -g "${h}[12]" \
        "run-shell -C '#{P:#{?#{&&:#{@cockpit_for},#{E:@cockpit_floats}},#{E:@cockpit_panel_put} ;,}}'"
done

# A pane that closes wakes each open panel, which asks whether it was its own (push::watch_pane), and
# the sign of each open panel is written again (push::write_sign): one that was killed leaves none.
# The last brace is a format, so a text that tmux cut has none, does not parse, and runs nothing. The
# -q is for a panel whose own pane is gone.
for h in window-unlinked pane-exited after-kill-pane session-closed; do
    tmux set-hook -g "${h}[12]" "run-shell -C 'if-shell -F 1 { \
#{S:#{W:#{P:#{?#{@cockpit_panel},set-option -pu -t #{pane_id} @cockpit_panel ;,}}}}\
#{S:#{W:#{P:#{?#{@cockpit_for},wait-for -S cockpit-for-#{pane_id} ; \
set-option -pq -t #{@cockpit_for} @cockpit_panel \"#{@cockpit_panel_is}\" ;,}}}} #{?pid,#},}'"
done

# Session numbers (#3287). The hook gives a new session its number inside the server, with no program between the read
# and the write, so no two sessions get the same one. A load gives one to each session that has none, the oldest first.
free='' list=''
for d in 9 8 7 6 5 4 3 2 1; do
    free="#{?#{m:*<$d>*,#{S:<#{@cockpit_num}>}},$free,$d}"
    list="#{S:#{?#{==:#{@cockpit_num},$d},#{E:@cockpit_go_name},}}$list"
done
tmux set-option -g @cockpit_num_free "$free"
tmux set-hook -g 'session-created[13]' \
    'run-shell -C "set-option -F -t \"#{hook_session}\" @cockpit_num \"##{E:@cockpit_num_free}\""'
tmux run-shell -C "#{S/i:#{?#{@cockpit_num},,set-option -F -t '#{session_id}' @cockpit_num '##{E:@cockpit_num_free#}' ;}}"

# prefix 0, a session's number, a window's number. The session's opens it at once, and the window's may be left out.
# Each wait is a key table that ends by itself, so a digit typed later is text again. Any other key goes to the pane,
# and one of the root table, such as an Alt+arrow of yours, does what it is bound to. That takes send-keys -K, which
# loses the mouse and the start mark of a paste, so only the keys that are bound there when cockpit loads get it.
# go_wait goes into a binding. Each wait takes the next number and leaves it for its client, and its end asks for that
# number alone. The client's activity won't do: a focus event moves it and leaves the table as it is.
go_wait() {                   # <seconds>
    cat <<EOF
set-option -gF @cockpit_wait_n '#{e|+:#{@cockpit_wait_n},1}'
    set-option -gF '@cockpit_wait_#{client_pid}' '#{@cockpit_wait_n}'
    run-shell -b -d $1 -C "if-shell -F '##{==:##{@cockpit_wait_#{client_pid}},#{@cockpit_wait_n}}' {
        set-option -gu @cockpit_wait_#{client_pid}
        if-shell -F '##{m:cockpit-go*,##{client_key_table}}' 'switch-client -T root'
    }"
EOF
}
if [ -n "$gk" ]; then
    skey go "$gk" <<EOF || gk=""
bind-key -N "$(cockpit_key_note go)" -- $(shq "$gk") {
    switch-client -T cockpit-go
    display-message -C -d 5000 "#[fill=themeblack]$list"
    $(go_wait 5)
}
EOF
fi
for t in window none; do tmux unbind-key -a -q -T "cockpit-go-$t"; done   # a key you bind no more
no_num='display-message "cockpit: no session has that number"'
{
    for d in 1 2 3 4 5 6 7 8 9; do cat <<EOF
bind-key -T cockpit-go $d if-shell -F '#{S:#{?#{==:#{@cockpit_num},$d},1,}}' {
    set-option -gqF @cockpit_act 'switch-client -t #{S:#{?#{==:#{@cockpit_num},$d},#{session_id},}} ; switch-client -T cockpit-go-window # end#{pid}'
    switch-client -T cockpit-go-none
    $act
    $(go_wait 2)
} {
    switch-client -T cockpit-go-none
    $no_num
    $(go_wait 2)
}
bind-key -T cockpit-go-window $d if-shell -F '#{W:#{?#{==:#{window_index},$d},1,}}' {
    select-window -t :=$d
} {
    display-message "cockpit: no window $d in #{session_name}"
}
bind-key -T cockpit-go-none $d $no_num
EOF
    done
    roots=$(tmux -N list-keys -T root -F '#{key_string}' 2>/dev/null)
    for t in window none; do
        echo "bind-key -T cockpit-go-$t Any if-shell -F '#{!=:#{mouse_x},}' 'send-keys -M' 'send-keys'"
        while IFS= read -r k; do
            case $k in ''|Any|[1-9]|Mouse*|Wheel*|SecondClick*|DoubleClick*|TripleClick*) continue ;; esac
            echo "bind-key -T cockpit-go-$t -- $(shq "$k") send-keys -K"
        done <<< "$roots"
    done
} | tmux source-file -

Q_BOARD=$(shq "$DIR/scripts/cockpit-board")
# The board's jump moves the pressing client, not the most recently active one
# (#296). The window forms pass it with -c, and the popup forms through key-popup.
# A window's command is words of its own, so no shell reads the client's name.
# prefix w and prefix r both open the board (#253, #1477): the review queue is the grouped
# list, and `r` on a row opens the review. Each key's own option puts it in a window. The
# popup's title has no #{session_name}: it named the client's session, not the agent's.
bind_board() {                # <name> <key> <window option> -> 1 when tmux refused the key
    if [ "$(tmux show-option -gqv "$3")" = on ]; then
        skey "$1" "$2" <<EOF
bind-key -N $(shq "$(cockpit_key_note "$1")") -- $(shq "$2") {
    set-option -gqF @cockpit_act $(shq "new-window -n board -e COCKPIT_BOARD_FROM=#{E;qa:@cockpit_at} -- $(fesc "$Q_BOARD") -c #{qa:client_name} # end#{pid}")
    $act
}
EOF
    else
        ckey "$1" "$2" run-shell -b "$Q_KEYPOP '#{client_name}' '#{E:@cockpit_at}' '#{client_width}' \
'#{client_height}' Board '' $(fesc "$Q_BOARD")"
    fi
}
# Bound even without the binary, so the wrapper can say "not installed".
[ -z "$bk" ] || bind_board board "$bk" @cockpit_board_window || bk=""
[ -z "$rk" ] || bind_board review "$rk" @cockpit_review_window || rk=""

# The accounts picker (#1724) is the cockpit table's y: tm's popup, drawn when it opens, as each
# row is an account's newest reading. prefix q and the menu's Accounts… row press that y (#1814),
# as q closes a tmux menu. tm runs the row's `accounts start` on the pane, and says so when the board is older
# than the plugin. Add account's login window runs @cockpit_tui_cmd, after `exec` in its own
# shell (#1815), so the value stays one shell word, as shq makes it.
tmux set-option -g @cockpit_tui_cmd "$(shq "$COCKPIT_TUI_BIN")"
tmux bind-key -T cockpit y run-shell -b "$Q_TM_POPUP --accounts"
[ -z "$ak" ] || ckey start "$ak" switch-client -T cockpit '\;' send-keys -K y || ak=""

# Required (#199). Offline: one --version, never a fetch, on every load. A binary at the floor
# also answers the scripts' hook ABI, one `hook --abi` (#1620), within TUI_BOUND: a silence is
# tui_silent's line, as a silent --version's, not tui_build's
# (#2666). tui_rc keeps the answer for what
# the load runs on the board on its own, the bumps below (#1899). A refusal is tui_refusal's words,
# with the version, and the folder the fix runs in (#1739, #2102). With no timeout on PATH (4) it
# is tui_refusal's line, as its fix runs in no folder (#2154).
tv=$(tui_check); tui_rc=$?
# kill_ok: the board answers kill-menu, which the menu's kill rows (#2978) and the border's [x]
# (#3011) run
kill_ok=''
case $tui_rc in
    0) hook_abi_ok
       case $? in
           # The menu's kill rows need kill-menu (#2978), and the hooks run bar-branch with its
           # output dropped (#2467), so a board that meets TUI_MIN but was built before either is
           # said here, once a load. kill-menu's close (#3011) is the newest, so it alone is asked: a
           # bare call gives the usage, which names close, and an older board's answer does not. The
           # hint can go once TUI_MIN names a release that has it.
           0) km=$(bound "$TUI_BOUND" "$COCKPIT_TUI_BIN" kill-menu 2>&1 >/dev/null); km_rc=$?
              case $km_rc:$km in
                  2:*'close %N'*) kill_ok=1 ;;
                  2:*) tui_build; lhint -e "cockpit: $REPLY" ;;
              esac ;;
           3) tui_silent "hook --abi"; lhint -e "cockpit: $REPLY" ;;
           4) tui_refusal 4; lhint -e "cockpit: $REPLY" ;;
           *) tui_build; lhint -e "cockpit: $REPLY" ;;
       esac ;;
    *) tui_refusal "$tui_rc" "$tv"; lhint -e "cockpit: $REPLY" ;;
esac

# No client has a session (list-clients skips the rest): a server's first start, or a load on a
# server started detached. A reload has its client.
lh_clients=$(tmux list-clients 2>/dev/null)

# Opt-in: this runs on every config reload, which must not wait on curl.
if [ "$(tmux show-option -gqv @cockpit_tui_fetch)" = on ]; then
    tmux run-shell -b "$(fesc "$(shq "$DIR/scripts/tui-fetch")")"
fi

# Reload sources every file in #{config_files}, resolved once at bind time.
# From argv a bare ; argument ends bind-key itself, so pick_on below passes '\;'.
# The block bindings below go to tmux on stdin (source-file -), not via a file.
if [ -n "$rlk" ]; then
    {
        old_ifs=$IFS
        IFS=,
        set -f
        # shellcheck disable=SC2046 # splitting #{config_files} on comma is the point
        set -- $(tmux display-message -p '#{config_files}' 2>/dev/null)
        set +f
        IFS=$old_ifs
        [ "$#" -gt 0 ] || set -- "${HOME:-}/.tmux.conf"
        printf 'bind-key -N %s -- %s {\n' "$(shq 'cockpit: reload')" "$(shq "$rlk")"
        for f in "$@"; do
            # -q: a listed but missing /etc/tmux.conf would abort the whole chain.
            printf '    source-file -q %s\n' "$(shq "$f")"
        done
        printf '    display-message "#{?%s,#{%s},config reloaded}"\n' \
            @cockpit_load_hint @cockpit_load_hint
        printf '}\n'
    } | skey reload "$rlk" || rlk=""
fi

# The frame of cockpit's own popups and menus: blue, with round corners. Its flags go with each window, so a popup
# or a menu of the user's own keeps its look. With the bar off tmux's theme colours are its own or the user's, and the
# text that cockpit draws in a popup or in the panel can't be read on their background. So both get cockpit's background,
# text and blue by their values, for the light or the dark of the client that opens them (#3305). A menu can't: its style takes no format, and
# tmux draws its text in its own colour, so its line keeps its colour too. popup_open and the move menu read
# the flags from an option, the popup's as a format of the client, as cockpit-panel reads the panel's.
corners=$(tmux show-option -gqv @cockpit_popup_corners)
frame() {                     # <popup or menu>
    local look=""
    [ "$corners" = square ] || ! is_stock "$1-border-lines" single || look="-b rounded"
    [ "$bar" = off ] || ! is_stock "$1-border-style" bg=themedarkgrey,fg=themelightgrey || look="$look -S bg=themedarkgrey,fg=themeblue"
    printf '%s' "${look# }"
}
popup_frame=$(frame popup) panel_look='-s bg=themedarkgrey,fg=themewhite'
if [ "$bar" = off ]; then
    ground='bg=#{E:@cockpit_look_ground},fg=' line='#{E:@cockpit_look_line}'
    panel_look="-s $ground#{E:@cockpit_look_fg}"
    if is_stock popup-style bg=themedarkgrey,fg=themewhite; then
        popup_frame="$popup_frame $panel_look"
        ! is_stock popup-border-style bg=themedarkgrey,fg=themelightgrey || popup_frame="$popup_frame -S $ground$line"
    fi
    ! is_stock pane-border-style fg=themelightgrey || panel_look="$panel_look -R $ground#{E:@cockpit_look_dim}"
    # shellcheck disable=SC2016  # tmux's own format
    ! is_stock pane-active-border-style 'fg=#{?pane_modal_flag,themeblue,#{?pane_marked,thememagenta,#{?synchronize-panes,themered,#{?pane_in_mode,themeyellow,themegreen}}}}' ||
        panel_look="$panel_look -S $ground$line"
fi
tmux set-option -g @cockpit_popup_frame "$popup_frame" \; set-option -g @cockpit_panel_look "$panel_look"
# In the border the name is bold in the text's colour, and the fact dim. On a border colour that is not cockpit's
# both have that one.
title_style() {               # <the frame's flags>
    case $1 in
        *"-S bg=theme"*) name='#[fg=themewhite]#[bold]' fact='#[fg=themelightgrey]' ;;
        *-S*) name='#[fg=#{E:@cockpit_look_fg}]#[bold]' fact='#[fg=#{E:@cockpit_look_dim}]' ;;
        *) name='#[bold]' fact='' ;;
    esac
}
title_style "$popup_frame"
tmux set-option -g @cockpit_popup_name "$name"
tmux set-option -g @cockpit_popup_fact "$fact"
read -ra menu_frame <<< "$(frame menu)"
tmux set-option -g @cockpit_menu_frame "${menu_frame[*]-}"
title_style "${menu_frame[*]-}"
tmux set-option -g @cockpit_menu_name "$name"
tmux set-option -g @cockpit_menu_fact "$fact"

# switch-client first: moving the last window out of the client's session would
# destroy it and detach the client. The source is pinned by id (#{S:} shadows it).
# User text stays data: ##{window_name} expands in display-menu, and the typed name
# goes through %%% once into an option, so #( never runs. Four # for two expansions.
# A session name's # is doubled by backreference: on 3.8 an s/// pattern of a bare #
# matches nothing, and a ## replacement inserts nothing.
# A new session starts in the moved pane's work folder, the board's and tm's (#2247), which
# tmux-move writes into @cockpit_move_cwd once the name is typed. The pane is pinned by id, as
# the source is. run-shell without -b waits for it, and the key unsets the option first, so a
# failed or missing run leaves it empty and the if-shell creates nothing. The path waits in an
# option, as @cockpit_rename_cmd's does: the block below is quoted. The key is the option's one
# reader, so it is set with the key alone. @cockpit_move_tap is -M when the row of a tapped menu sent
# the key, so that this menu takes taps too.
if [ -n "$mk" ]; then
    tmux set-option -g @cockpit_menu_lit "$menu_lit"
    tmux set-option -g @cockpit_move_cmd "$(shq "$DIR/scripts/tmux-move")"
    {
        printf 'bind-key -N %s -- %s {\n' "$(shq 'cockpit: move')" "$(shq "$mk")"
        cat <<'EOF'
    set -gF @cockpit_move_src "#{window_id}"
    set -gF @cockpit_move_pane "#{E:@cockpit_at}"
    set -gF @cockpit_move_client "#{client_name}"
    set -gu @cockpit_move_cwd
    set -gqF @cockpit_act "display-menu #{@cockpit_move_tap} -H '#{@cockpit_menu_lit}' #{@cockpit_menu_frame} -T '#[align=centre] #{@cockpit_menu_name}Move#[nobold]  #{@cockpit_menu_fact}##{window_index}:##{window_name} to ' -x W -y W #{S/n:#{s|(#)|\\1\\1|:#{qa:session_name}} '' 'switch-client -t #{session_id} ; move-window -s #{@cockpit_move_src} -t #{session_id}: ; select-window -t #{@cockpit_move_src}' ,} '' 'New session…' n \"command-prompt -p 'Name of the new session:' 'set -g @cockpit_move_dst \\\"%%%\\\" ; if-shell -F \\\"####{@cockpit_move_dst}\\\" { run-shell \\\"####{@cockpit_move_cmd} ####{@cockpit_move_pane} ####{q:@cockpit_move_client}\\\" ; if-shell -F \\\"####{@cockpit_move_cwd}\\\" { new-session -s \\\"####{@cockpit_move_dst}\\\" -c \\\"####{@cockpit_move_cwd}\\\" ; move-window -k -s #{@cockpit_move_src} -t :^ } }'\" # end#{pid}"
EOF
        printf '    %s\n    set -gu @cockpit_move_tap\n}\n' "$act"
    } | skey move "$mk" || mk=""
fi

# The flag is the state, and unsetting inherits the config's value, so nothing is stashed.
# The status line is the session's and a border is a window's, so each switch sets the border
# of every window in the session, by id, in one text of @cockpit_act. Going in says how to get out, since the
# bar that would show it is gone. The text waits in an option, as the load hint does, so no
# shell variable sits on the display-message line. #{@...} does not expand the value again,
# so the key goes in as written, and a key of # draws as #. Each window's set goes twice with
# -q: tmux expands its option name as a format, and a cut name failed a plain set and dropped
# the later windows' sets, whose borders then stayed until two more presses (#2774).
if [ -n "$fsk" ]; then
    tmux set-option -g @cockpit_fs_hint \
        "tmux-cockpit: full screen · prefix $fsk brings the status line back"
    {
        printf 'bind-key -N %s -- %s {\n' "$(shq 'cockpit: fullscreen')" "$(shq "$fsk")"
        cat <<'EOF'
    if -F "#{@cockpit_fs}" {
        set -gqF @cockpit_act "#{W:set -quw -t #{window_id} pane-border-status ; set -quw -t #{window_id} pane-border-status ;} set -u @cockpit_fs ; set -u status # end#{pid}"
    } {
        set -gqF @cockpit_act "#{W:set -qw -t #{window_id} pane-border-status off ; set -qw -t #{window_id} pane-border-status off ;} set @cockpit_fs 1 ; set status off ; display-message '##{@cockpit_fs_hint}' # end#{pid}"
    }
EOF
        printf '    %s\n}\n' "$act"
    } | skey fullscreen "$fsk" || fsk=""
fi
[ -n "$fsk" ] || tmux set-option -gu @cockpit_fs_hint     # off or refused: nothing reads it

# --- the menu and the taps ---------------------------------------------------------
# One menu: prefix a (centred) and ≡ on the border (at the pointer). A row exists only if nothing
# on screen does that job: Browse folder and Switch branch show when the border has no room for
# the path or the branch. A row replays its action's key (send-keys -K), so a rebound key moves
# its row and an off key drops it. ##: display-menu expands an item's command once, so a quote in
# a path or name reaches the command as data. A key is quoted: a #, a quote or a $ means something
# else there, and a row ending in ; cut the menu's bind-key short, as an escape is spent before
# the row runs (#1152).
rows=()
row() {
    local k=$3
    case $k in *\'*) k="\"$k\"" ;; *) k="${k:+"'$k'"}" ;; esac
    [ -z "$k" ] || rows+=("$1" "$2" "switch-client -T prefix ; send-keys -K $k")
}
row 'Board of every agent'        w "$bk"
row 'Panel for this pane'         f "$pk"
rows+=('#{?#{E:@cockpit_path_shown},,Browse folder}' o 'switch-client -T cockpit ; send-keys -K o')
rows+=('#{?#{E:@cockpit_branch_shown},,#{?#{E:@cockpit_where_branch},Switch branch,}}' b 'switch-client -T cockpit ; send-keys -K b')
rows+=('')
rows+=('New window' c "new-window -c '##{pane_current_path}'")
# With both folder rows and the splits the menu is 25 rows high, and on a shorter client tmux 3.8 cuts its
# last rows off, as a try at 110 by 24 showed. So a short client has no splits here either.
no_split='#{||:#{E:@cockpit_is_touch},#{e|<:#{client_height},25}}'
rows+=("#{?$no_split,,Split right}" "\\" "split-window -h -t '#{E:@cockpit_at}' -c '##{pane_current_path}'")
rows+=("#{?$no_split,,Split down}" - "split-window -v -t '#{E:@cockpit_at}' -c '##{pane_current_path}'")
moves=$((${#rows[@]} + 2))      # its command's place
row 'Move window to a session…' M "$mk"
# The typed name is staged with %%% (quotes kept) and renamed by tmux-rename,
# which escapes it: rename-window and rename-session expand formats, and a bare
# %% let a " end the string (#289). The id is the one the menu was opened on
# (expanded once here). The path waits in an option, as @cockpit_where_cmd does:
# the item is a tmux "..." string, whose parser ate a \, a $ or a quote in it
# (#1071). ##{ is the menu's expansion, the second # run-shell's. Name this pane sets the
# pane's own @cockpit_role (#1408). Its id is never expanded here: tmux puts the typed text in
# place of a %1 in a command-prompt template, so run-shell expands ##{E:@cockpit_at} when Enter is
# pressed, and the client's current pane then is the one named.
tmux set-option -g @cockpit_rename_cmd "$(shq "$DIR/scripts/tmux-rename")"
Q_REN='##{@cockpit_rename_cmd}'
rows+=('Rename window' ',' "command-prompt -p 'New name for this window:' -I '##W' \"set -g @cockpit_rename_to \\\"%%%\\\" ; run-shell \\\"$Q_REN window '#{window_id}' '#{client_name}'\\\"\"")
Q_NAME="set -g @cockpit_rename_to \\\"%%%\\\" ; run-shell \\\"$Q_REN pane '##{E:@cockpit_at}' '#{client_name}'\\\""
rows+=('Name this pane' n "set -gF -t '#{E:@cockpit_at}' @cockpit_rename_to '##{@cockpit_role}' ; command-prompt -p 'Name of this pane:' -I '##{@cockpit_rename_to}' \"$Q_NAME\"")
# How many panes a window has but cockpit's own (#3062), read when the menu opens and by kill-menu. A
# border or a tab must not read it: it walks the window's panes.
tmux set-option -g @cockpit_panes '#{n:#{P:#{?#{E:@cockpit_own},,x}}}'
# #2978: a kill ends the agents stopped behind the one in front too, so kill-menu asks, and names
# each. The ids are the ones the menu was opened on. With no board to run it tmux asks, and says
# that it cannot tell.
if [ -n "$kill_ok" ]; then
    Q_KILL="run-shell -b \"##{@cockpit_tui_cmd} kill-menu"
    kill_pane="$Q_KILL pane '#{E:@cockpit_at}' '#{client_name}'\""
    kill_sess="$Q_KILL session '#{session_id}' '#{client_name}'\""
else
    # the (y/n) comes first, as a phone's line cuts the end
    cannot='(y/n) it may hold other agents, cockpit cannot tell'
    kill_pane="confirm-before -p '#{?#{e|>:#{E:@cockpit_panes},1},Kill pane #{?#{@cockpit_for},#{@cockpit_for},#{pane_index}}?,Kill window #{window_index}?} $cannot' \"kill-pane -t '#{E:@cockpit_at}'\""
    kill_sess="confirm-before -p 'kill session ##{=/20/…:session_name}? $cannot' \"kill-session -t '#{session_id}'\""
fi
rows+=('#{?#{e|>:#{E:@cockpit_panes},1},Kill pane…,Kill window…}' x "$kill_pane")
rows+=('')
row 'Full screen (hide the bar)'  e "$fsk"
row 'Pane info'                   i "$ik"
rows+=('Skills and MCP servers…' u 'switch-client -T cockpit ; send-keys -K u')
rows+=('Rename session' '$' "command-prompt -p 'New name for this session:' -I '##S' \"set -g @cockpit_rename_to \\\"%%%\\\" ; run-shell \\\"$Q_REN session '#{session_id}' '#{client_name}'\\\"\"")
rows+=('Layouts…' "$COCKPIT_SAVES_LETTER" \
       "switch-client -T cockpit ; send-keys -K $COCKPIT_SAVES_LETTER")
rows+=('Accounts…' y 'switch-client -T cockpit ; send-keys -K y')
rows+=('Detach' d detach-client)
rows+=('Settings…' s 'switch-client -T cockpit ; send-keys -K s')
row 'Reload config'               R "$rlk"
rows+=('Kill session…' Q "$kill_sess")
# tmux gives a menu either a lit first row or the mouse (3.8's menu.c, menu_display). $menuk's has the
# row, for Enter and the arrows. ≡ sends the key m, and its menu has the mouse, by -M (#3238).
taps=("${rows[@]}")
[ -z "$mk" ] || taps[moves]="set -g @cockpit_move_tap -M ; ${rows[moves]}"
tmux bind-key -T cockpit m display-menu -M -H "$menu_lit" ${menu_frame[@]+"${menu_frame[@]}"} -T '#[align=centre] #{@cockpit_menu_name}#{session_name} ' -x M -y M "${taps[@]}"
if [ -n "$menuk" ]; then
    ckey menu "$menuk" display-menu -H "$menu_lit" ${menu_frame[@]+"${menu_frame[@]}"} -T '#[align=centre] #{@cockpit_menu_name}#{session_name} ' -x C -y C "${rows[@]}"
fi

# The save to restore (#1691 task 4). tm offers it only on a server it starts itself, and tm <name>,
# a plain tmux or an attach to a server started detached never reach that offer. So with the binary
# sound and no client on a session yet, the hint names the save `layout pinned` answers, and the
# menu key whose COCKPIT_SAVES_LETTER row is the saves picker (#1691 task 5). It comes after the
# menu is bound: the key is the one this load bound, read from its binding, and none bound drops it.
# Its one-shot shows it only while @cockpit_restore_decided is unset: tm sets that once it has
# restored or its offer was declined, and the client it attaches is not told again. On the paths
# that skip the offer, the first client being shown this line is the restore decision: the one-shot
# sets the option once it has shown it. It sets it twice with -q: a cut on the name ends only that
# copy, and the other lands (docs/troubleshooting.md). One plain set failed on a cut and dropped
# the rest of the hook, so the restore stayed undecided and every automatic save skipped until the
# next session change (#2774). Every board that meets TUI_MIN has the verb (#1898): an older one
# set the stale line above, and does not get here.
# The line does not say the save is from before the start: on a server with no session
# `layout pinned` counts the server's own saves too (#1891), and the newest may be one of them.
# An answer that is not a save line is refused by pinned_fields' words, as a refused one is by
# the binary's (#1827). The read has TUI_LOCK_BOUND, as a stuck drive under the state folder would
# hold the load: it takes the saves folder's lock, so a held lock is the binary's own line. No
# answer in time names the saves folder, not the board and not TUI_FIX: this board just answered
# --version and hook --abi, so a rebuild changes nothing. The restore stays undecided, as for a
# refused one, so the automatic saves skip (#2666). The line names both ways out, within 120
# columns, as a client narrower than the line cuts its end: tm -r restores and decides (tm's
# restore()), and a reload with a client on a session decides without a restore (the lh_clients
# test of the restore decision below). tm -r waits on a drive that is still stuck (#2688). With
# no timeout on PATH it is tui_refusal's line, and nothing is read.
lh_none=
if [ -z "$load_hint" ] && [ -z "$lh_clients" ]; then
    lh_bad="cockpit: the last layout can't be read. Choose another one with tm -r"
    lh_pin=$(bound "$TUI_LOCK_BOUND" "$COCKPIT_TUI_BIN" layout pinned 2>&1)
    case $? in
        0) if [ -z "$lh_pin" ]; then
               lh_none=1
           elif pinned_fields "$lh_pin"; then
               lh_line="tmux-cockpit: $PIN_SAVE holds the layout to restore: $PIN_WHAT"
               lhint "$lh_line$(cockpit_saves_key)"
               lh_show="if-shell -F '#{?@cockpit_restore_decided,,1}' \"$lh_show\" ; \
set-option -gq @cockpit_restore_decided 1 ; set-option -gq @cockpit_restore_decided 1"
               [ -z "$fix_hint" ] || lh_show="if-shell -F '#{?@cockpit_restore_decided,1,}' \
\"display-message -d 0 '#{@cockpit_fix_hint}'\" ; $lh_show"
           else
               lhint -e "$lh_bad"
           fi ;;
        124) lhint -e "cockpit: layouts aren't saved now, their folder doesn't answer. Later: tm -r restores" ;;
        125) tui_refusal 4; lhint -e "cockpit: $REPLY" ;;
        *) lhint -e "$lh_bad" ;;
    esac
fi

# lh_hooks_said: the hooks hint for the settings.json claude_hooks_read has just read, from its
# ch_ globals, in REPLY: one text for an event with no hook and for a line a release retired that is
# still installed (#2112), as install.sh --check names them. Returns 1, REPLY empty, when it is wired with no retired line.
lh_hooks_said() {
    REPLY=''
    case $ch_rc in
        0) [ "${ch_n:-0}" = 0 ] || [ -n "$ch_lack$ch_old" ] || return 1
           plugin_word /install.sh; REPLY="Run $REPLY --hooks" ;;
        *) plugin_word /install.sh; REPLY="To see why: $REPLY --check" ;;
    esac
    REPLY="cockpit: agents won't show their state. $REPLY"
}
no_jq() {
    plugin_word /install.sh
    lhint -e "cockpit: jq is missing. Install it, then run $REPLY --hooks"
}
# lh_accounts: the account folders' hooks hint (#2062), once the config dir's own gives none. Each
# folder the board lists (cockpit-tui accounts dirs, through claude_accounts) other than that dir
# is read as it is, in the list's order, each read of its settings.json bounded by TUI_BOUND as
# the list is (ch_bound). The first that lacks a hook, holds a retired one or cannot be read is
# named by its account, with the one command that names each
# folder and its fix, install.sh --check: the hint fits a line of about 100 columns, the plugin's
# folder written from ~ when it is in HOME. A folder whose read gets no answer within the bound
# ends the walk with the hint that says so. A list with no answer within TUI_BOUND is a hint that names
# install.sh --check, whose hooks/accounts row says why. A board too old for
# accounts dirs never gets here: hook_abi_ok holds any board off the hook ABI with its own hint,
# and every board on it has accounts dirs, so that case is --check's alone. Any other list the
# board cannot give is the hint, in the board's words. A list with an account and no jq is the jq
# hint, as the list itself needs no jq. claude_cfg is this function's own, so the dir the server
# has is left as it was.
lh_accounts() {
    local claude_cfg=$claude_cfg ch_bound=$TUI_BOUND k
    if ! claude_accounts "$COCKPIT_TUI_BIN"; then
        plugin_word /install.sh
        lhint -e "cockpit: can't read your accounts. To see why: $REPLY --check"
        return
    fi
    [ "${#ca_dirs[@]}" -gt 0 ] || return 0
    if ! command -v jq >/dev/null 2>&1; then no_jq; return; fi
    for k in "${!ca_dirs[@]}"; do
        claude_cfg=${ca_dirs[$k]}
        claude_hooks_read "$DIR"
        if [ "$ch_rc" = 124 ]; then
            lhint -e "cockpit: the folder of account ${ca_names[$k]} doesn't answer. Is its drive connected?"
            return
        fi
        lh_hooks_said || continue
        plugin_word /install.sh
        lhint -e "cockpit: agents of ${ca_names[$k]} won't show their state: $REPLY --check"
        return
    done
}

# Claude Code's hooks, the last hint (#1740), only while no other holds the slot and only where
# Claude Code is in use: claude_here, with CLAUDE_CONFIG_DIR as this server has it, else
# ~/.claude. claude_hooks_read reads its settings.json against examples/claude-hooks.json as
# install.sh --check's hooks row does, and lh_hooks_said words the hint. When that dir gives none,
# lh_accounts reads the account folders (#2062). With no such dir, the account folders are read
# all the same, as install.sh --check reads them, since a box can hold accounts alone: the dir
# itself gives no hint, and with no jq lh_accounts gives its own jq hint. A board that is
# missing, old or off the hook ABI never gets here: its own hint above holds the slot. A
# claudedir.sh that did not load says so in the same place.
if [ -n "$load_hint" ]; then :
elif ! declare -F claude_hooks_read >/dev/null; then
    plugin_word
    lhint -e "cockpit: a file is missing. Run git status in $REPLY"
elif ! claude_here; then
    lh_accounts
elif ! command -v jq >/dev/null 2>&1; then
    no_jq
else
    claude_hooks_read "$DIR"
    if lh_hooks_said; then lhint -e "$REPLY"; else lh_accounts; fi
fi

[ -z "$fix_hint" ] || { load_hint=${load_hint#"$ERR_MARK"}
    load_hint=${load_hint#tmux-}
    load_hint=$fix_hint${load_hint:+ · ${load_hint#cockpit: }}; }

# Armed only when no client has a session: on a reload, the hook armed again would show the
# hint once more to the next client. client-session-changed fires for new-session and for an
# attach after new-session -d alike.
if [ -n "$load_hint" ]; then
    tmux set-option -g @cockpit_load_hint "$load_hint"
    if [ -z "$lh_clients" ]; then
        tmux set-hook -g "$lh_hook" "$lh_show ; set-hook -gu $lh_hook"
    fi
fi

# tmux 3.8 reads freed memory when a pane ends while a menu is open on it, and can crash (#2995).
# cockpit loads on it all the same, and says so once in a server's life. It is not a load hint:
# one load shows one of those, and the reload key shows it again each time. It waits 15 s, so
# "config reloaded" is read first, and stays 10 s or until a key, with -C, so the panes go on
# drawing. It covers the status line, so it is not shown while a window waits for you, nor after an
# attach that puts up a line which stays until a key: the load hint's one-shot, or tm's attach line.
# Whoever puts up such a line sets @cockpit_line_up, and the hook takes it back. Each time the hook
# stays, and the next session change or reload tries again. A cut test (docs/troubleshooting.md)
# reads "" and shows nothing either. The mark is set twice with -q, so a cut on its name ends one
# copy, and the hook goes last.
tw_hook='client-session-changed[11]'
tmux set-hook -gu "$tw_hook"
tmux set-option -gu @cockpit_tmux_warn
if ! vnum_ge "$tmux_version" 3.8a && [ -z "$(tmux show-option -gqv @cockpit_tmux_warned)" ]; then
    tw_ok='#{?#{@cockpit_tmux_warned},,#{?#{S:#{W:#{?#{==:#{@cockpit_win_state},needs-input},x,}}},,1}}'
    tw_text='tmux 3.8 can crash, and end every session, when a pane ends while its menu is open.'
    tmux set-option -g @cockpit_tmux_warn "if-shell -F '$tw_ok' { \
display-message -C -d 10000 '$tw_text 3.8a fixes it: run bootstrap.sh, then restart tmux' ; \
set-option -gq @cockpit_tmux_warned 1 ; set-option -gq @cockpit_tmux_warned 1 ; \
set-hook -gu '$tw_hook' }"
    tw_wait="run-shell -b -d 15 -C '#{@cockpit_tmux_warn}'"
    tmux set-hook -g "$tw_hook" "if-shell -F '#{?#{@cockpit_line_up},,1}' { $tw_wait } ; \
set-option -gqu @cockpit_line_up"
    if [ -n "$lh_clients" ]; then tmux run-shell -b -d 15 -C '#{@cockpit_tmux_warn}'
    elif [ -n "$load_hint" ]; then tmux set-option -g @cockpit_line_up 1
    fi
fi

# The restore decision (#1691 task 6), which the automatic saves are to wait for: a save made
# while the server is still empty must not become the newest one. A load makes it at once when
# `layout pinned` names no save, or when a client is on a session
# already, as when the plugin is added to, or reloaded into, a running server. A binary that
# cannot say (missing, stale, refused, or silent past its bound) leaves it to a later load: the
# saves cannot run with it either, and once it is fixed, a load with no client on a session
# offers the save again.
if [ -n "$lh_none" ] || [ -n "$lh_clients" ]; then
    tmux set-option -g @cockpit_restore_decided 1
fi

# The automatic saves on window and pane changes and on a new Claude session (#1691 task 6).
# Two bumps, ls_bump's, alike but for their save's trigger. @cockpit_layout_bump_exit is for a
# pane or window that went away: the [10] hooks on pane-exited, after-kill-pane and window-unlinked
# run it with `run-shell -C`. @cockpit_layout_bump is for the rest: the window-linked, pane-moved
# and after-split-window hooks run it, and so does cockpit-tui's hook with a new session id or a launch
# of claude under the id the pane holds (tui/src/hook/session.rs, #2077). A bump is no fork:
# it adds one to @cockpit_layout_seq, which both share. The save waits 1 s in the server, and runs
# `layout save --auto <trigger>` only when no later bump moved the seq since, so a burst makes
# one save, of the layout it left, by the trigger of its last bump: a closing session's run of
# exits saves as exit. So does a moved window: tmux links it into its new place first and
# unlinks it from the old one after. That save holds every pane still, so the offer and the
# pinned save keep it (layout pinned passes over an exit save that lost panes). tmux puts an
# option's value into a format as it is, unexpanded, so the levels are the ones the bump had
# inline: the delayed run-shell's command is expanded as the bump runs, which puts in the seq it
# set, and ## keeps the rest for after the second. The seq's set carries -q: a cut on its name
# ends only that set, and the delayed test still matches the seq as it was, so the save runs
# (#2774). -b, so no client's command waits on it. The
# last run-shell alone expands @cockpit_tui_cmd, the binary's path shq'd, as one shell word. A
# board that is missing or older than TUI_MIN gets no bumps (#1899): the load unsets both
# options, and the hooks' `run-shell -C ''` runs nothing, where an old one would print its usage
# and exit 2 in a client on every exit.
ls_bump() {                   # <trigger> -> the bump whose save is `layout save --auto <trigger>`
    local i="if -F '##{==:##{@cockpit_layout_seq},#{@cockpit_layout_seq}}' \
'run-shell -b \\\"exec ##{@cockpit_tui_cmd} layout save --auto $1\\\"'"
    printf '%s' "set-option -gqF @cockpit_layout_seq \"#{e|+:#{@cockpit_layout_seq},1}\" ; \
run-shell -b -d 1 -C \"$i\""
}
if [ "$tui_rc" = 0 ]; then
    tmux set-option -g @cockpit_layout_bump "$(ls_bump event)"
    tmux set-option -g @cockpit_layout_bump_exit "$(ls_bump exit)"
else
    tmux set-option -gu @cockpit_layout_bump
    tmux set-option -gu @cockpit_layout_bump_exit
fi
for h in window-linked pane-moved after-split-window; do
    tmux set-hook -g "${h}[10]" "run-shell -C '#{@cockpit_layout_bump}'"
done
for h in pane-exited after-kill-pane window-unlinked; do
    tmux set-hook -g "${h}[10]" "run-shell -C '#{@cockpit_layout_bump_exit}'"
done

# Taps act on release: a menu opened on the press is closed by its own release.
# The border's corner, path and branch are control ranges 0-3 (4-6 stay yours);
# stock binds 7 ([f]), and 8 is [z], bound above. The window line's ‹ › are user ranges.
# 9 is [x] (#3011). Stock asks in a menu that names nothing of what the kill ends, so kill-menu takes
# it, for the pane under the mouse, whichever is active. run-shell's -t = gives that pane's id, and an
# id that tmux cut to "" is a bad argument to kill-menu, which then kills nothing.
tmux unbind-key -q -n MouseDown1Control1 \; unbind-key -q -n MouseDown1Control2 \; \
    bind-key -n MouseDown1Control9 set-option -gF @cockpit_press "9 $who"
if [ -n "$kill_ok" ]; then
    border_tap 9 "run-shell -b -t = \"#{@cockpit_tui_cmd} kill-menu close '#{pane_id}' '#{client_name}'\""
else
    # from an option, as the load hint is: the text holds a path
    plugin_word
    tmux set-option -g @cockpit_close_hint \
        "$ERR_MARK$(t="cockpit: [x] can't close. Run make tui in $REPLY, then prefix R"; printf '%s' "${t//#/##}")"
    tmux bind-key -n MouseUp1Control9 display-message -d 4000 '#{@cockpit_close_hint}'
fi
# From argv a bare ; would end bind-key itself, so a two-command binding passes '\;'.
# The key is parsed twice, once here and once as bind-key's command, so a key ending in ;
# is escaped twice: a bare send-keys -K resends the key that ran it (#1152, #1203).
if [ -n "$sk" ]; then
    tmux bind-key -n MouseUp1Control0 switch-client -T prefix '\;' \
        send-keys -K "$(cockpit_key_arg "$(cockpit_key_arg "$sk")")"
else
    tmux unbind-key -q -n MouseUp1Control0
fi
tmux bind-key -n MouseUp1Control1 switch-client -T cockpit '\;' send-keys -K m
tmux bind-key -n MouseUp1Control2 switch-client -T cockpit '\;' send-keys -K o
tmux bind-key -n MouseUp1Control3 switch-client -T cockpit '\;' send-keys -K b
tmux bind-key -n MouseUp1Status if-shell -F '#{==:#{mouse_status_range},cp-prev}' previous-window \
    "if-shell -F '#{==:#{mouse_status_range},cp-next}' next-window {
        if-shell -F '#{==:#{mouse_x},#{@cockpit_drag_end}}' 'set-option -gu @cockpit_drag_end ; switch-client -t =' }"

# Click a line of output to pick a path off it. The line travels in a pane option
# (-F), since pane output is full of quotes that would tear a shell string apart.
# No mouse-mode guard: agent TUIs keep mouse reporting on, so a guard would hand
# these chorded clicks to the agent. Plain gestures are never bound.
# Bound from argv, not a sourced file: in a tmux "..." string shq()'s '\'' loses its \.
# The line is read from the pane that was clicked, and all else is for the pane it is for (#3062).
pick_on() {
    tmux bind-key -n "$1" select-pane -t= '\;' set -pF -t= @cockpit_click_line '#{mouse_line}' \
        '\;' run-shell -b "$(fesc "$Q_OPEN") '#{client_name}' '#{E:@cockpit_at}' '#{pane_id}'"
}
pick_on C-DoubleClick1Pane
# Ctrl+right-click: no terminal link handler claims it, unlike Ctrl+left on an OSC 8 link.
pick_on C-MouseDown3Pane
# Alt+click, for terminals that forward it (Ghostty strips Alt).
pick_on M-MouseDown1Pane
