#!/usr/bin/env bash
# Sourced, never run. It runs before every popup the wrappers open, so it forks
# nothing as it loads, and its tmux id tests (pane, session, window) are builtins only.

# A pane id is %<digits>, a session id $<digits> and a window id @<digits>, nothing else: the value
# reaches a tmux target, a command string or a path. The digits are spelled out: a range [0-9]
# matches ² in a UTF-8 locale such as en_US when globasciiranges is off (bash before 5), and a tmux
# id is ASCII digits only (#2530, #2536).
is_pane() {
    case "${1-}" in %*) case "${1#%}" in ''|*[!0123456789]*) return 1 ;; esac ;; *) return 1 ;; esac
}
is_session() {
    case "${1-}" in \$*) case "${1#\$}" in ''|*[!0123456789]*) return 1 ;; esac ;; *) return 1 ;; esac
}
is_window() {
    case "${1-}" in @*) case "${1#@}" in ''|*[!0123456789]*) return 1 ;; esac ;; *) return 1 ;; esac
}

# The one line that refuses a value is_pane turns down (#2521): "<who>: <value> is no pane id, so
# <what was not done>", each control character of the value, a newline too, a space, so it stays
# one line: a parameter expansion, no fork. The caller sends it where its refusals go: stderr, or
# the hook's client. cockpit-tui's hook refuses its TMUX_PANE in the same shape (env::read in
# tui/src/hook/env.rs), and docs/reference/states.md (Hooks) writes the shape once.
pane_refusal() { printf '%s: %s is no pane id, so %s\n' "$1" "${2//[[:cntrl:]]/ }" "$3"; }   # <who> <value> <lost>

# Takes <client> to <pane>, which counts as opened and as seen by the person then: no hook fires where that pane was in front
# already. Its caller has a client, as a bare switch-client would move the most recently active one (#296).
go_to() {                     # <client> <pane>
    tmux switch-client -c "$1" -t "$2" 2>/dev/null || true
    tmux select-window -t "$2" 2>/dev/null
    tmux select-pane   -t "$2" 2>/dev/null
    tmux run-shell -C -t "$2" '#{E:@cockpit_opened_mark}' 2>/dev/null
    tmux run-shell -C -t "$2" '#{E:@cockpit_seen_mark}' 2>/dev/null
}

# Prints the client a popup for <pane> opens on: the most recently active client attached to the
# pane's session that is not in control mode (#2630). Nothing is stored, and no other session's
# client is taken. tmux 3.8's list-clients -t takes the pane's session (cmd-list-clients.c:47) and
# lists only that session's clients (:85). -O activity sorts them by activity time to the
# microsecond, the most recent first, and an exact tie by client name (sort.c:130-135, 144-145).
# A control-mode client draws no popup (cmd-display-menu.c:595-596), so it is skipped.
# 1 and nothing: no such client. 2: tmux failed, its error on stderr.
pane_client() {               # <pane>
    local out line
    out=$(tmux list-clients -t "$1" -O activity -F '#{client_control_mode} #{client_name}') ||
        return 2
    while IFS= read -r line; do
        case $line in "0 "?*) printf '%s\n' "${line#0 }"; return 0 ;; esac
    done <<< "$out"
    return 1
}

# tmux for a read whose answer can hold a session name (#1701). A client in a locale that is not
# UTF-8 gets each non-ASCII character of an answer as _, and -u makes it write UTF-8 whatever the
# locale says (tmux(1)). Never for attach-session: that client draws the terminal, which in such a
# locale may take no UTF-8. switch-client prints no answer for -u to change.
name_tmux() { tmux -u "$@"; }

# One tmux read whose answer the caller can trust whole: ARGS are the read (list-sessions -F, or
# display-message -p), its format last. tmux's 100 ms format time limit cuts the rest of a row to
# "" (#2746), so each row ends in \037 and the server's pid, as lib/review-deliver.sh's check and
# cockpit-tui's READ_END do, and an answer with a row without that end is read again, up to three
# reads in all. Prints the rows without their end. 1: tmux failed, as with no server. 2: tmux cut
# each of three answers. Either prints nothing, and the caller says what it could not do.
# A pane that is gone is neither: display-message takes -t with CMD_FIND_CANFAIL (tmux's
# cmd-display-message.c), so read from a shell it answers each field empty, with 0 (measured on
# tmux 3.8, #2632).
marked_read() {  # marked_read ARGS... FORMAT
    local out l rows tries=0 US=$'\037'
    while [ $((tries += 1)) -le 3 ]; do
        # The . keeps a last row that the cut left empty, which $() would drop.
        out=$(name_tmux "${@:1:$#-1}" "${!#}$US#{pid}" 2>/dev/null; r=$?; printf .; exit "$r") ||
            return 1
        rows=''
        while IFS= read -r l; do
            [[ $l =~ ^(.*)${US}[0123456789]+$ ]] || continue 2
            rows+=${BASH_REMATCH[1]}$'\n'
        done < <(printf '%s' "${out%.}")
        printf '%s' "$rows"
        return 0
    done
    return 2
}

# Whether the claude in front of a pane is on a menu, where a text is an answer and Enter takes the lit
# row (#3198): 1 or empty. The one rule for all that types into a pane, asked in the tmux command
# that types, as a menu opens at any time. As a cut test reads "no menu", the caller ends its own in
# #{pid}, and takes a test without that end for no answer.
# Its hooks say so with needs-input. A question in the normal box ends the turn, so its state is done.
# The screen says so where they can not: a claude without them, a menu that a slash command opened, or
# one drawn before its hook has run. It is a lit numbered row, with the rows "1. Yes" and "2." or with
# the line of a menu's keys, which Claude Code 2.1.358 writes in small letters (#3202). An earlier
# prompt "1. Yes, ..." is a lit row too, but mostly has no "2." below it. One that has reads as a menu
# while it is on the screen, as the other mistake is worse. With another program in front
# (@cockpit_lent) the state is that of the claude behind it.
# shellcheck disable=SC2034  # read by the scripts that source this
AGENT_MENU='#{||:#{&&:#{!:#{E:@cockpit_lent}},#{==:#{@panestate},needs-input}},#{&&:#{C/r:^[ │]*[❯>] *[0-9]+[.] },#{||:#{&&:#{C/r:^[ │]*[❯>]? *1[.] +Yes},#{C/r:^[ │]*[❯>]? *2[.] }},#{C/ri:(esc to (cancel|exit|go back)|enter to (select|confirm))}}}}'
AGENT_MENU="#{&&:#{||:#{m/i:*|#{b:pane_current_command}|*,#{@cockpit_agents_glob}},#{&&:#{@cockpit_claude_pid},#{!:#{E:@cockpit_lent}}}},$AGENT_MENU}"

# tmux's <commands> that type into <pane>, as text, with the pane out of any mode first (#3229). In copy mode,
# or with a tree of windows over it, tmux 3.8 brackets no paste, so each line break is an Enter, and
# a key goes to the mode and not to the program. All that cockpit types goes through here.
to_program() {                # <pane> <commands>
    printf 'copy-mode -q -t %s ; %s' "$1" "$2"
}

# Runs tmux's <commands> on <pane> only while the claude in it is on no menu, tested in the same
# command. 1: a menu, nothing ran. 2: tmux cut each of three tests, nothing ran. 3: tmux failed, its
# error in REPLY. A paste gives its commands again for a menu (#3218): 4 says that they ran there. They
# run only while the program asked for brackets, as a line break is an Enter without them.
off_menu() {                  # <pane> <commands> [<commands on a menu>]
    local n=0 menu='display-message -p menu' run
    REPLY='' run=$(to_program "$1" "$2")
    [ -z "${3:-}" ] || menu=$(to_program "$1" \
        "if-shell -F -t $1 '#{bracket_paste_flag}' { $3 ; display-message -p pasted } { $menu }")
    while [ $((n += 1)) -le 3 ]; do
        REPLY=$(tmux if-shell -F -t "$1" "#{&&:#{!:$AGENT_MENU},#{pid}}" "$run" \
            "if-shell -F -t $1 '#{&&:$AGENT_MENU,#{pid}}' { $menu } { display-message -p again }" 2>&1) ||
            return 3
        case $REPLY in menu) return 1 ;; pasted) return 4 ;; again) ;; *) return 0 ;; esac
    done
    return 2
}
