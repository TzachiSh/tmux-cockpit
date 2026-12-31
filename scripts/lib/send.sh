#!/usr/bin/env bash
# Sourced, never run, after pane.sh, tui.sh and workdir.sh. A person's text on its way into an agent's pane:
# the check that the pane still runs what the text was written for, the paste, and the Enter. The caller
# keeps the text, and says how it went.
# It gives a pane id that is_pane took and a buffer name of its own: both go into tmux command text as they are.

# true when tmux lists its panes and the pane given is not among them, false when tmux gives no
# answer in FAULT_BOUND or cannot be asked (#2905): silence is never told as gone
pane_gone() {
    bound_tmux "$FAULT_BOUND" list-panes -a -F '#{pane_id}' &&
        ! printf '%s\n' "$REPLY" | grep -qxF -- "$1"
}

# #2875: cockpit-tui panel-claude, bounded as workdir is: the claude the pane runs as the panel
# opens, or with that line, whether it still runs it at the send, its why on stdout when not.
PANEL_CLAUDE_BOUND=3
claude_ask() {                # <pane> [<seen>]
    bound "$PANEL_CLAUDE_BOUND" "$COCKPIT_TUI_BIN" panel-claude "$@" </dev/null 2>/dev/null
}
# Why claude_ask gave no answer, from its status: past its bound is a refusal, never a yes.
claude_no() {                 # <status>
    case $1 in
        4) printf 'that pane is closed' ;;
        3 | 124) printf "tmux didn't answer" ;;
        # as pane_no_dir's 5: a board at TUI_MIN built before panel-claude exits 2 for it
        *) stale_fix
           printf '%s' "$REPLY" ;;
    esac
}

# Whether <pane> is still where the text belongs: it runs the claude claude_ask named, or with none, the
# command and the work folder it had. Every check runs. It sets the caller's `reasons`, the words for a
# person, `logs`, the words for the log, `front`, the program in front, `paneless`, 1 for a pane that is
# gone, `how`, the check it made, and `key`, all it read, so that a yes holds only for what was asked.
# shellcheck disable=SC2034  # the caller reads them
send_check() {                # <pane> <claude, or ''> <command> <folder>
    local why rc now nwd='' nrc=0 ncid=''
    reasons=() logs=() front='' paneless=''
    if [ -n "$2" ]; then
        # #2875: the panel opened on a claude its hooks named and in front of its terminal, so it
        # pastes into that claude in the same session while it is still in front, whatever its
        # folder now: a working claude moves its folder with each cd.
        how='same claude'
        why=$(claude_ask "$1" "$2"); rc=$?
        [ "$rc" -eq 0 ] || [ "$rc" -eq 1 ] || why=$(claude_no "$rc")
        if [ "$rc" -ne 0 ]; then
            reasons+=("$why") logs+=("$why")
            [ "$rc" -ne 4 ] || paneless=1
            front=$(tmux display -p -t "$1" '#{pane_current_command}' 2>/dev/null)
            # the claude the pane runs now, so a pane on yet another session asks again
            ncid=$(claude_ask "$1")
        fi
        key="claude|$rc|$why|$front|$ncid"
        return
    fi
    how='old checks'
    # The answer was written for what the pane ran at capture time; a Claude Code
    # that exited since would take the prose as shell input.
    now=$(tmux display -p -t "$1" '#{pane_current_command}' 2>/dev/null)
    front=$now
    if [ -z "$now" ]; then
        # no command: a pane gone, when tmux lists its panes without it, or tmux silent
        if pane_gone "$1"; then
            why="the pane $1 is gone" paneless=1
        else
            why="tmux did not say what the pane $1 runs"
        fi
        reasons+=("$why") logs+=("$why")
    elif [ -z "$3" ] || [ "$now" != "$3" ]; then
        reasons+=("the pane now runs $now, not ${3:-?}") logs+=("it now runs [$now], not [$3]")
    fi
    # The same command in another folder is another session or repo (#1344). The folder is the
    # pane's work folder, the board's (pane_workdir, #2247). A pane gone since the check above
    # has none, and is named as gone; a cockpit-tui workdir that timed out or failed is named so
    # (#2640).
    if [ -z "$paneless" ]; then
        nwd=$(pane_workdir "$1"); nrc=$?
        if [ "$nrc" -ne 0 ]; then
            why=$(pane_no_dir "$nrc")
            reasons+=("$why") logs+=("$why")
            [ "$nrc" -ne 1 ] || paneless=1
        elif [ "$nwd" != "$4" ]; then
            reasons+=("the pane's folder is now ${nwd:-?}, not ${4:-?}")
            logs+=("its folder is now [$nwd], not [$4]")
        fi
    fi
    key="old|$now|$nrc|$nwd"
}

# Before a send with an Enter, after send_check: whether <pane> runs a claude whose box holds words that nobody sent, as
# the Enter would send them along. It adds to what send_check set, and sets the caller's `typed`.
# shellcheck disable=SC2034  # the caller reads them
send_typed() {                # <pane>
    local rc why
    [ -z "$paneless" ] || return 0
    bound "$PANEL_CLAUDE_BOUND" "$COCKPIT_TUI_BIN" panel-typed "$1" </dev/null 2>/dev/null; rc=$?
    case $rc in
        0) return 0 ;;
        1) typed=1 why="Claude's box already has text in it" ;;
        *) [ "$rc" -ne 4 ] || paneless=1
           why=$(claude_no "$rc") ;;
    esac
    key="$key|$rc"
    # with another reason the send is refused already, and what the box holds is asked again before a yes
    [ -z "$typed" ] && [ "${#reasons[@]}" -gt 0 ] || { reasons+=("$why") logs+=("$why"); }
    [ -n "$front" ] || front=$(tmux display -p -t "$1" '#{pane_current_command}' 2>/dev/null)
}

# Stripped again on the way: the binary already did, but this is what reaches the pane. The line ends
# after the text go too, with the blanks between them: a program that does not bracket a paste would
# run its last line (#3215).
send_text() {                 # <file>
    local s
    s=$(LC_ALL=C tr -d '\000-\010\013-\037\177' < "$1")
    while [[ $s =~ $'\n'[[:blank:]]*$ ]]; do s=${s%$'\n'*}; done
    printf '%s' "$s"
}

# Puts the text of <file> in the tmux buffer, for send_paste. False with tmux's error in REPLY.
send_load() {                 # <file> <buffer>
    REPLY=$(send_text "$1" | tmux load-buffer -b "$2" - 2>&1)
}

# Pastes the buffer into <pane>, with no Enter, and drops it. off_menu's statuses: 0 the text is in, 1 a
# menu, 2 tmux did not say, 3 tmux failed, its error in REPLY, and 4 the text is in while Claude asks
# something, so no Enter may follow. That is decided here for the Enter too: the text can move Claude off
# the menu's rows, to its text field. With `menu` the person wants the text on the menu there, and with `calm` none
# goes in while Claude asks something, which is 1 too.
send_paste() {                # <pane> <buffer> [menu | calm]
    # -p brackets the paste when the program asked for it; -d drops the buffer after. While Claude asks
    # something the text goes in too, with no Enter (#3218), but not with no brackets (#3198), unless
    # the person wants the text there.
    local x="paste-buffer -p -d -b $2 -t $1" rc
    case ${3:-} in
        menu) REPLY=$(tmux if-shell -F 1 "$(to_program "$1" "$x")" 2>&1) && rc=0 || rc=3 ;;
        calm) off_menu "$1" "$x"; rc=$? ;;
        *) off_menu "$1" "$x" "$x"; rc=$? ;;
    esac
    case $rc in 0 | 4) ;; *) tmux delete-buffer -b "$2" 2>/dev/null ;; esac
    return "$rc"
}

# Waits until <pane> shows another screen than <before>, its screen ahead of the paste: at most 20 x 50 ms.
# Ink apps (Claude Code) can drop an Enter that lands in the same read as the paste.
send_shown() {                # <pane> <before>
    local i=0
    while [ "$i" -lt 20 ] && [ "$(tmux capture-pane -p -t "$1" 2>/dev/null)" = "$2" ]; do
        sleep 0.05; i=$((i + 1))
    done
}

# The Enter, false when none went: a menu may have opened since the paste (#3198). It is a paste too, with
# no brackets: with synchronize-panes on, tmux gives a key to every pane of the window, and a paste to
# this one alone (#3236).
send_enter() {                # <pane> <buffer>
    off_menu "$1" "set-buffer -b $2 \"\\n\" ; paste-buffer -d -b $2 -t $1" && return
    # a paste that fails, as into a pane that stays after its agent ended, leaves its buffer
    tmux delete-buffer -b "$2" 2>/dev/null
    return 1
}
