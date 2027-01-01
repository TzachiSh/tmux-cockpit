#!/usr/bin/env bash
# Sourced, never run. Builtins only, bash 3.2 safe: hook.sh loads it too.
# shellcheck source=bound.sh
. "${BASH_SOURCE[0]%/*}/bound.sh" || return 1   # hook_fault's bound (#2395)

# tmux expands #{...} and #(...) in a session name, a start directory, a
# display-message text, a run-shell command and a -T title, and #(cmd) runs
# cmd. Every name, path, branch or error line that reaches one of those goes
# through here: ## is a literal #. A run of # before a [ goes as it is: tmux
# keeps #[ and ##[ verbatim, and doubling them would add a #. Then a trailing ;
# goes as \; through cockpit_key_arg: a folder or a name that ends in ; would end
# its tmux command there (#1795).
fesc() {
  local s=$1 out='' run='' c
  while [ -n "$s" ]; do
    c=${s:0:1}; s=${s:1}
    if [ "$c" = '#' ]; then run+='#'; continue; fi
    if [ "$c" = '[' ]; then out+=$run; else out+=${run//#/##}; fi
    out+=$c; run=''
  done
  cockpit_key_arg "$out${run//#/##}"
}

# Why tmux could not enter a folder (#1796): "is gone" (missing, or not a folder, after links
# are followed) or "can't be entered" (no permission to enter it, or to reach it through its
# parents), and 0. With no fault it prints nothing and returns 1. Read permission is not needed.
# [ -d ] is false both for a missing folder and for one whose parent can't be searched. The
# error of cd tells them apart, read in the C locale, where its words are known. Any other
# error, such as a link loop's, is "can't be entered". folder_fault in tui/src/branch.rs is the
# same rule.
folder_fault() {              # <dir>
  [ -d "$1" ] && [ -x "$1" ] && return 1
  case $(LC_ALL=C; cd -P -- "$1" 2>&1 || exit) in
    *': No such file or directory' | *': Not a directory') printf 'is gone' ;;
    *) printf "can't be entered" ;;
  esac
}

# A word for a shell (#1189): the value in single quotes, each ' and \ outside them as \'
# and \\. tmux runs a window's and a popup's command with the session's default-shell -c,
# and run-shell's with /bin/sh, so every path in one goes through here. dash, bash and zsh
# read every byte inside '...' as it is; fish reads only \' and \\ there, and neither is
# left inside. A tab, a control byte or a non-ASCII byte stays raw, where printf %q wrote
# $'...', which dash and fish do not read.
shq() {
  local s=$1 out="'" pre
  while [[ $s == *[\'\\]* ]]; do
    pre=${s%%[\'\\]*}; s=${s#"$pre"}
    out+="$pre'\\${s:0:1}'"; s=${s:1}
  done
  printf '%s' "$out$s'"
}

# home_path <path>: the path as a message shows it, in REPLY: HOME, or HOME at its start, is ~, so the
# end is not cut on a narrow terminal. A folder whose name only starts as HOME does stays whole.
# store::home_path in tui/src/store.rs is the same rule.
home_path() {                 # <path>
  local h=${HOME:-}
  while [ "$h" != "${h%/}" ]; do h=${h%/}; done
  REPLY=$1
  [ -n "$h" ] || return 0
  # shellcheck disable=SC2088  # a ~ for the user to read
  case $1 in "$h") REPLY='~' ;; "$h"/*) REPLY="~${1#"$h"}" ;; esac
}

# home_word <path>: home_path's, as a word of a command that is there to be pasted. A path that a shell would
# split or expand is quoted, but for its ~/, which a shell expands only outside the quotes.
home_word() {                 # <path>
  local lead=''
  home_path "$1"
  case $REPLY in '~') return 0 ;; '~/'*) lead='~/' REPLY=${REPLY#'~/'} ;; esac
  case $REPLY in *[!abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_./+,:@%-]*) REPLY=$(shq "$REPLY") ;; esac
  REPLY=$lead$REPLY
}

# plugin_word [</path>]: cockpit's own folder, and what is at the path in it, as home_word's.
plugin_word() {
  home_word "$(cd -P "${BASH_SOURCE[0]%/*}/../.." && pwd)${1:-}"
}

# source-file reads its path as a glob(7) pattern, where \ * ? [ are special: a
# folder named a\x was looked up as ax, and a* also loaded its siblings (#1050).
# Each of them goes in behind a \, which glob reads as "this character itself".
# Not stdin (source-file -): that leaves #{current_file} as -, so a file the
# sourced one loads by #{d:current_file} would be missed.
gesc() {
  local s=$1 out='' c
  while [ -n "$s" ]; do
    c=${s:0:1}; s=${s:1}
    case $c in \\ | \* | \? | \[) out+=\\ ;; esac
    out+=$c
  done
  printf '%s' "$out"
}

# Shows <text> on the status line as written: every display-message of a name, a path or
# an error line goes through here (#1096). tmux expands a message as a format, which runs a
# #( ), and then draws it, reading ## as # and #[ as a style, so fesc alone still lost a ##
# and a #[...]. -l (tmux 3.4) skips the expansion; every # doubled comes through the draw
# as one. The display-message flags (-c, -t, -d) go first, the text last. A text that
# starts with - gets a -- before it, or tmux reads it as a flag and shows nothing; any
# other text gets none, so the command stays as it was. A text that ends in ; goes through
# cockpit_key_arg: tmux reads an argument that ends in ; as the end of its command, and the
# text lost that ; (#1908). The text's trailing newlines are dropped, as $(...) drops them.
# --bound <secs> first runs the call under lib/bound.sh's bound, as hook_fault does (#2395).
# A KILL follows the TERM 1 s on, for a caller whose children ignore TERM (#2875).
# -e says that <text> is an error, what kept cockpit from doing what was asked: ERR_MARK goes before it.
dmsg() {                      # [-e] [--bound <secs>] [display-message flags...] <text>
  local b='' t e=''
  case ${1:-} in -e) e=$ERR_MARK; shift ;; esac
  case ${1:-} in --bound) b=$2; shift 2 ;; esac
  [ $# -ge 1 ] || { echo 'dmsg: no text to show' >&2; return 2; }
  t=$(cockpit_key_arg "${!#}")
  set -- "${@:1:$#-1}" -l
  case $e$t in -*) set -- "$@" -- ;; esac
  ${b:+bound} ${b:+-k} ${b:+1} ${b:+"$b"} tmux display-message "$@" "$e${t//#/##}"
}
# What a message starts with that is an error of cockpit's: a style that draws nothing. The message line's
# look in lib/statusbar.conf, @cockpit_look_error, is red for it. pick::ERR_MARK is the same for cockpit-tui.
ERR_MARK='#[nodim]'

# A script's outcome line, said to the client whose key ran it: on that client's status line,
# by name, since a bare display-message picks the most recently active client, which may be
# another device (#296, #2619). With no client named, as in a run by hand, the line goes to
# stderr and no client is guessed. A client gone since is not an error to display-message -c
# (tmux 3.8 cmd-display-message.c, CMD_CLIENT_CANFAIL) and the line posts nowhere. Any other
# failure, such as a server that is gone, puts the line on stderr, without tmux's error. -d N holds
# the line N ms on the status line, 0 until a key (display-message -d); on stderr it has no effect.
say_to() {                    # [-e] [-d <ms>] [-b <secs>] <client> <text>
  local ms='' b='' e=''
  [ "$1" != -e ] || { e=$1; shift; }      # an error, as dmsg's
  [ "$1" != -d ] || { ms=$2; shift 2; }
  [ "$1" != -b ] || { b=$2; shift 2; }
  if [ -z "$1" ] || ! dmsg $e ${b:+--bound "$b"} ${ms:+-d "$ms"} -c "$1" "$2" 2>/dev/null; then
    printf '%s\n' "$2" >&2
  fi
  return 0
}

# A hook's fault on the hook's client, held until a key, as "cockpit: <text>": hook_broke's below, and
# what agent-state's account-auto says of an account that did not change. A queued review that was not
# handed over and a ◆ that cannot be updated are cockpit-tui's own to say (tui/src/hook/dispatch.rs).
# Its output is dropped, so nothing reaches Claude Code.
# A hook with no TMUX runs outside tmux, and says nothing (#2069): a fault matters only to a pane
# cockpit tracks, and there is none, nor a client, while a bare tmux would show it on the default
# server's client. Claude Code shows no stderr of a hook that exits 0 ("Exit code 0" in
# https://code.claude.com/docs/en/hooks), and a second display would be a second path. Under the
# env scrub TMUX stays: lib/hook.sh's scrub_state reads the server through it (#1622).
# The call waits at most FAULT_BOUND seconds (#2395): on a server that does not answer, the
# hook's fault is one more call to it, after cockpit-tui's own calls gave up there.
hook_fault() {                # <text>
  [ -n "${TMUX:-}" ] || return 0
  dmsg -e --bound "$FAULT_BOUND" -d 0 "cockpit: $1" >/dev/null 2>&1
}

# fault_log <detail>: what a fault's message leaves out, as a line of cockpit-tui's log, whose path is in
# REPLY. 1 with no log to write, by lib/hook.sh's hook_log.
fault_log() {
  # shellcheck source=hook.sh
  . "${BASH_SOURCE[0]%/*}/hook.sh" 2>/dev/null && hook_log || return 1
  log_dir "$REPLY"
  { log_line "$REPLY" "$1"; } 2>/dev/null
}

# hook_broke <detail> [<what>]: the fault of a hook that nobody but cockpit can cause: the client is told
# <what> it may see, and where the detail is, or the detail itself when no log takes it.
hook_broke() {
  local what=${2:-"an agent's state may be old"}
  if fault_log "$1"; then home_path "$REPLY"; hook_fault "$what. Why: $REPLY"; else hook_fault "$what: $1"; fi
}

# state_old <detail>: hook_broke's for a state that a reload reads again.
state_old() { hook_broke "$1" "agents may show an old state. Press prefix R"; }

# hook_fault's bound in seconds: cockpit-tui's TMUX_WAIT (data::TMUX_WAIT in tui/src/data.rs,
# #2364), so a stuck server costs a hook's fault no more than it costs the hook's own calls. With
# no timeout on PATH, bound runs nothing and the fault is not shown: the load hint already names
# the missing timeout (#2154).
FAULT_BOUND=2

# A lib that cannot load, through hook_broke: "<who> could not load scripts/lib/<file>, so <what>".
# agent-state's verbs say it (#2046, #2053), and so does agent-context (#2055).
load_fault() {                # <who> <file> <what was not done> [<hook_broke's what>]
  hook_broke "$1 could not load scripts/lib/$2, so $3" "${4-}"
}

# rename_no <name> <tmux's words>: why tmux gave a session or a window no new name, in REPLY.
rename_no() {
  err_line "$2"
  case $REPLY in
    'duplicate session'*) REPLY="a session is called $1 already. Choose another name" ;;
    "can't find"*) REPLY="not renamed to $1, it is closed already" ;;
    *) REPLY="not renamed to $1: ${REPLY:-tmux gave no reason}. Try again" ;;
  esac
}

# err_line <text>: its first line, each control character a space, in REPLY: one line for a tmux
# message, as hook_run and agent-state's account arms show a cockpit-tui's stderr (#1986, #2087,
# #2123). Two parameter expansions, so no fork.
err_line() {                  # <text>
  REPLY=${1%%$'\n'*}
  REPLY=${REPLY//[[:cntrl:]]/ }
}

# The note every cockpit key is bound with, "cockpit: <name>": cockpit.tmux writes it and
# the review notice reads the jump key's back (#1102), so the text lives here once.
cockpit_key_note() { printf 'cockpit: %s' "$1"; }    # <name>

# A key, or any value, as one argument on a tmux command line. tmux cuts an argument that
# ends in ; there: a lone ; ends the command, and M-; or C-; loses its ;. A \ before that ;
# keeps it (#1152). One call per parse the argument passes through: a key inside a bound
# command takes two. fesc ends with it, as a folder or a name is cut the same way (#1795).
cockpit_key_arg() {           # <key>
  [ $# -eq 1 ] || { echo "cockpit_key_arg: one key, got $#" >&2; return 2; }
  case $1 in *';') printf '%s\\;' "${1%;}" ;; *) printf '%s' "$1" ;; esac
}

# A key option as tmux's own config spells a ; key: set -g @cockpit_jump_key '\;' holds the
# two characters \;, which a load bound as ; before #1152. A trailing \; reads as ; (#1209).
cockpit_key_plain() {         # <option value> -> the key
  [ $# -eq 1 ] || { echo "cockpit_key_plain: one value, got $#" >&2; return 2; }
  case $1 in *'\;') printf '%s;' "${1%??}" ;; *) printf '%s' "$1" ;; esac
}

# The prefix key bound with that note, read from the binding: a record names a key moved by
# hand (#1102, #1112). Two keys noted: the one the record option names, else the first tmux
# lists. tmux compares the note itself, since it prints a note's tab, \037 and newline raw,
# and no separator splits such a line safely (#1124). It prints no line for a key whose
# format comes out empty, so no empty key can match an unset record: measured on tmux 3.8,
# and relied on here. No noted key, or list-keys failing, prints nothing. -N: list-keys starts
# a server when none runs, which then binds the socket of one that is gone and leaves its file
# there (#2615); with -N a read with no server fails as a read.
cockpit_noted_key() {         # <name> <record option> -> the key
  # The name goes into a tmux format: [a-z0-9-] only, spelled out, since in a UTF-8 locale
  # a range can match more than ASCII (#842). Checked before tmux is asked anything.
  case ${1-} in
    ''|*[!abcdefghijklmnopqrstuvwxyz0123456789-]*)
      echo "cockpit_noted_key: bad name [${1-}]" >&2; return 2 ;;
  esac
  case ${2-} in
    @?*) ;;
    *) echo "cockpit_noted_key: bad record option [${2-}]" >&2; return 2 ;;
  esac
  local r k first=''
  r=$(tmux show-option -gqv "$2" 2>/dev/null)
  while IFS= read -r k; do
    [ "$k" = "$r" ] && { printf '%s' "$k"; return 0; }
    [ -n "$first" ] || first=$k
  done < <(tmux -N list-keys -T prefix \
      -F "#{?#{==:#{key_note},$(cockpit_key_note "$1")},#{key_string},}" 2>/dev/null)
  printf '%s' "$first"
}

# The cockpit table's key for the saves picker (#1691 task 5), the menu's Layouts… row, written
# only here (#1826): cockpit.tmux binds it and the row replays it, and cockpit_saves_key names it.
COCKPIT_SAVES_LETTER=l

# The way to the saves picker, as a line's last clause (#1691 task 5): the menu's
# COCKPIT_SAVES_LETTER row, behind the prefix key noted as the menu. No menu key bound (off, or
# one tmux refused) drops the clause, as the review notice drops its jump (#1102).
cockpit_saves_key() {
  local k
  k=$(cockpit_noted_key menu @cockpit_menu_bound)
  [ -z "$k" ] || printf ' · prefix %s %s' "$k" "$COCKPIT_SAVES_LETTER"
}

# Cockpit's own popups (#1248). tmux next-3.9 makes display-popup a modal floating pane, so a
# list-panes or a #{P:} walk sees it. Every cockpit popup's command starts with the mark, a
# shell assignment its program never reads, and the scans skip a pane started so: a
# user's own modal or floating pane still counts. tmux keeps the command whole as the pane's argv, and
# #{pane_start_command} prints it through args_escape, which double-quotes any string with a
# space: so the mark reads back as `"COCKPIT_POPUP=1 ` at the start, whatever follows. The
# test is @cockpit_own (lib/statusbar.conf). popup_cmd writes the mark.
COCKPIT_POPUP_MARK='COCKPIT_POPUP=1 '

# On tmux 3.9 a popup is a pane of a window, and no longer a layer on one client (#1248): every
# client of the window sees it, and it stays when its client leaves. So there the popup's command
# names its client's pid after the mark, and scripts/popup-left ends the popup once no client has
# that pid. A name would not do: the next client often gets the same terminal's name.
COCKPIT_POPUP_OF='COCKPIT_POPUP_OF='

# Whether a popup is a pane here: such a tmux has no popup-border-lines option. The list is read,
# since asking for an option that is not there writes a line into tmux's log. 2 when tmux gives no list.
popup_is_pane() {
  local all
  all=$(tmux show-options -gw 2>/dev/null) && [ -n "$all" ] || return 2
  case $'\n'$all in *$'\n''popup-border-lines '*) return 1 ;; esac
}

# Words for a shell (#1467): each through shq, joined by blanks. tmux runs a window's and a
# popup's one-string command with the session's default-shell -c, and fish refuses a whole line
# that holds sh syntax it lacks ($?, ${...}, a bare a=b). It reads shq'd words as sh does.
shq_words() {                 # <word>... -> the words
  local c='' a
  for a in "$@"; do c+="${c:+ }$(shq "$a")"; done
  printf '%s' "$c"
}

# Every cockpit popup's command (#1248, #1467): the mark, then shq_words. A value the program
# reads that is not one of its words goes in with display-popup -e, outside the command.
popup_cmd() {                 # <word>... -> the command
  printf '%s%s' "$COCKPIT_POPUP_MARK" "$(shq_words "$@")"
}

# Whether a key's '#{client_width}' and '#{client_height}' are a size (#2627). 1, with the clause
# in REPLY, when not. tmux 3.8 prints #{client_height} only for a client whose tty started
# (format.c:1616-1621), and a control-mode client never starts one (server-client.c:3028-3030),
# while its #{client_width} is still a number (format.c:1783-1788): so an empty height is that
# client, which tmux gives no popup anyway (cmd-display-menu.c:594).
popup_client_size() {         # <client width> <client height>
  [[ $1 =~ ^[0123456789]+$ && $2 =~ ^[0123456789]+$ ]] && return 0
  REPLY="the window didn't open: tmux gave no size for it. Try again"
  return 1
}

# The escapes that turn text to the colours of the @thm_* roles named, into the array SGR: #rrggbb, colour0 to
# colour255, and the 16 names from black to brightwhite. One is empty when its role holds anything else, and all
# are with NO_COLOR and when tmux does not answer.
thm_sgr() {                   # <role>...
    local role fmt='' got c n i
    local -a all names=(black red green yellow blue magenta cyan white)
    SGR=()
    for role; do
        SGR+=('') fmt+="#{?#{E:@cockpit_light},#{@thm_${role}_light},#{@thm_$role}}|"
    done
    [ -z "${NO_COLOR:-}" ] && got=$(tmux display-message -p "$fmt" 2>/dev/null) || return 0
    IFS='|' read -ra all <<< "$got"
    for i in "${!SGR[@]}"; do
        c=${all[i]:-}
        if [[ $c =~ ^#[0-9A-Fa-f]{6}$ ]]; then
            printf -v "SGR[$i]" '\033[38;2;%d;%d;%dm' "0x${c:1:2}" "0x${c:3:2}" "0x${c:5:2}"
        elif [[ $c =~ ^colou?r([0-9]{1,3})$ ]]; then
            SGR[i]=$'\033[38;5;'"${BASH_REMATCH[1]}m"
        else
            for n in "${!names[@]}"; do
                [ "$c" != "${names[n]}" ] || SGR[i]=$'\033['"$((30 + n))m"
                [ "$c" != "bright${names[n]}" ] || SGR[i]=$'\033['"$((90 + n))m"
            done
        fi
    done
}

# Says TEXT, if any, in the colour of what failed and wrapped at its words, and keeps a popup's lines on screen until esc, q
# or a tap: the popup closes when its script exits, and takes the lines with it. The shell draws it,
# as the text may say that cockpit-tui broke (#3238). A name in TEXT goes through plain_name, line by
# line, so it moves and colours nothing. It has the margin and the last row of
# cockpit-tui's screens, and what to do about it, after the first " · ", is a paragraph in the text's
# colour. No fold: it counts bytes, and cuts a Hebrew letter in two.
# What was typed before is dropped. An arrow is an esc with more behind it, and closes nothing.
esc_close() {                 # [text]
    local k rest line word out rows='' cols='' side=2 pad col=0 down='' e='é' SGR
    thm_sgr needs accent dim fg
    read -r rows cols < <(stty size 2>/dev/null)
    [ "${cols:-0}" -gt 0 ] || cols=80
    [ "$cols" -ge 50 ] || side=1
    printf -v pad '%*s' "$side" ''
    cols=$((cols - 2 * side))
    [ "$cols" -gt 0 ] || cols=1
    if [ -n "${1:-}" ]; then
        [ "${rows:-0}" -lt 30 ] || printf '\n'
        while IFS= read -r line; do
            case $line in 'cockpit: '*) line=${line#cockpit: } line=${line^} ;; esac
            case $line in
                $'\r'*) printf '\n%s' "${SGR[3]}"; line=${line#?} line=${line^} ;;
                *) printf '%s' "${SGR[0]}" ;;
            esac
            line="$(plain_name "$line") " out='' col=0
            while [ -n "$line" ]; do
                word=${line%% *} line=${line#* }
                if [ "$col" -gt 0 ] && [ $((col + 1 + ${#word})) -gt "$cols" ]; then
                    out+=$'\n'$pad col=0
                elif [ "$col" -gt 0 ]; then
                    out+=' ' col=$((col + 1))
                fi
                # a word wider than the line goes on in rows of its own. Where bash counts bytes the
                # terminal wraps it, from column 0, which cuts no letter
                while [ "${#e}" = 1 ] && [ "${#word}" -gt "$cols" ]; do
                    out+=${word:0:cols}$'\n'$pad word=${word:cols}
                done
                out+=$word col=$((col + ${#word}))
            done
            printf '%s%s\033[0m\n' "$pad" "$out"
        done <<< "${1/ · /$'\n\r'}"
    fi
    printf '\n\n\033[999;%dH%sesc\033[0m%s close\033[0m\033[?1000h\033[?1006h' $((side + 1)) "${SGR[1]}" "${SGR[2]}"
    read -rs -d '' -n 9999 -t 0.1 _
    while IFS= read -rsn1 k; do
        [ "$k" != q ] || break
        [ "$k" = $'\033' ] || continue
        rest=''
        IFS= read -rs -d '' -n 99 -t 0.05 rest
        # a click closes when its button is up again, as wait_up in tui/src/backend.rs has it
        case $rest in
            ''|'[<0;'*M*m*) break ;;
            '[<0;'*M*) down=1 ;;
            '[<0;'*m*) [ -z "$down" ] || break ;;
        esac
    done
    printf '\033[?1006l\033[?1000l'
}

# The flags that the load wrote into OPTION, a format, for CLIENT, in REPLY. They come from its own row, as a format
# read for a client can answer for another one. Empty for a client that is gone. More options come after a US
# (0x1f) each: read joins two tabs into one, and so would lose an empty value.
client_look() {               # <client> <option>...
  local who look f='' o
  REPLY=''
  for o in "${@:2}"; do f+=$'\x1f'"#{E:$o}"; done
  while IFS=$'\x1f' read -r who look; do
    [ "$who" != "$1" ] || REPLY=$look
  done <<< "$(tmux list-clients -F "#{client_name}$f")"
}

# Opens a popup on CLIENT over TARGET and judges it by tmux's words (#2552), as display-popup
# gives no status that tells a refusal: it waits until the popup closes (tmux 3.8
# cmd-display-menu.c: cmd_display_popup_exec returns CMD_RETURN_WAIT), and then popup.c's
# popup_free_cb sets this client's retval to the popup command's status, so a picker the person
# cancels exits 1 here. tmux's refusal is mostly a line on stderr (cmdq_error), while a popup
# that ran prints nothing here: its command's output goes to the popup. A size over the client
# is refused in words, as -w and -h are read with the client as their most (cmd-display-menu.c:
# 602, :612). Each display-popup option given before -- goes in as it is, after -T and before
# -E, as md_view's -x, -y and -d do. Each -e pair so goes in outside the command: tmux puts the
# value in the environment as it is, and no shell reads it (cmd-display-menu.c:647-654). tmux 3.8
# still says nothing, with exit 0, in three cases left to the caller (part of #2565):
# - A popup already up on the client, which display-popup only modifies (cmd-display-menu.c:
#   692-694). No format shows an open popup. A key press reaches it only in a race: while a
#   popup is up, its popup_key_cb takes every key and mouse event (popup.c:392-401, :430-456),
#   and server_client_handle_key0 returns before the key tables (server-client.c:1792-1799).
#   tmux-review --request is no key press: run from an agent while a popup is up on the
#   client, it gets 0 here and no popup, and request() tells that by the rc file its popup
#   never made (#2768).
# - Another overlay (cmd-display-menu.c:596). In 3.8 the popup is the only one: popup.c:658 is
#   the one caller of server_client_set_overlay.
# - A control-mode client (cmd-display-menu.c:594). #{client_control_mode} would show one, and
#   no cockpit key is known to come from one.
# COCKPIT_POPUP_CLIENT tells the program in it whose popup it is: cockpit-tui names each view in the border
# (name_border in tui/src/chrome.rs), and draws no title of its own (#3238). A script names
# its own with cockpit-tui border.
# NAME and FACT are tmux formats. The border shows them as `title` in chrome.rs does: the name bold, the fact
# dim. Its look is @cockpit_popup_frame, _name and _fact, formats of the client that the load writes. The title ends in a space,
# so the \; that fesc makes of a ; at the end of its text goes back to ;.
# tmux reads a ; at the end of an argument as the end of its command, so each option word goes as it is, and is
# escaped here unless fesc did it.
# 0 for silence, with the status of the popup's command in POPUP_STATUS. 1 for a refusal, with the line that says so in REPLY
# and tmux's own words in POPUP_WHY.
popup_open() {  # <client> <target> <width> <height> <name> <fact> [display-popup option]... -- <word>...
  local name=${5/%'\;'/;} fact=${6/%'\;'/;} said target=$2 pid='' win pane at='' cmd
  local -a frame=()
  # @cockpit_popup_client is set where a popup is a pane: the client's pid, the window it shows and its active pane.
  # A popup on a pane of another window would open there, out of the client's sight, so it goes on the pane the
  # client is on. The target's window is read at this moment. A target that is gone has none and stays the
  # target, so tmux refuses the popup as it always did.
  client_look "$1" @cockpit_popup_client @cockpit_popup_frame
  read -r pid win pane <<< "${REPLY%%$'\x1f'*}"
  case $REPLY in *$'\x1f'*) REPLY=${REPLY#*$'\x1f'} ;; *) REPLY='' ;; esac   # a row that tmux cut has no frame
  [ -z "$pane" ] || at=$(tmux display-message -p -t "$2" '#{?pane_id,#{window_id},}' 2>/dev/null) || at=''
  [ -z "$at" ] || [ "$at" = "$win" ] || target=$pane
  local -a args=(-c "$1" -t "$target" -w "$3" -h "$4" -e "COCKPIT_POPUP_CLIENT=$1"
    -T " #{E:@cockpit_popup_name}$name#[nobold]${fact:+  #{E:@cockpit_popup_fact\}$fact} ")
  read -ra frame <<< "$REPLY"
  args+=(${frame[@]+"${frame[@]}"})
  shift 6
  while [ $# -gt 0 ] && [ "$1" != -- ]; do
    case $1 in *'\;') args+=("$1") ;; *) args+=("$(cockpit_key_arg "$1")") ;; esac
    shift
  done
  shift
  cmd=$(popup_cmd "$@")
  [ -z "$pid" ] || cmd=$COCKPIT_POPUP_MARK$COCKPIT_POPUP_OF$pid\ ${cmd#"$COCKPIT_POPUP_MARK"}
  said=$(tmux display-popup "${args[@]}" -E "$cmd" 2>&1)
  # shellcheck disable=SC2034  # popup-ask reads it
  POPUP_STATUS=$?
  [ -z "$said" ] && return 0
  err_line "$said"
  # shellcheck disable=SC2034  # popup-ask reads it
  POPUP_WHY=$REPLY
  REPLY="the window didn't open: $REPLY. Try again"
  return 1
}

# A file name as a title: no control character (C0, DEL and C1, U+0080-U+009F), no bidi mark,
# which would reorder what the eye reads (U+061C, U+200E-F, U+202A-E, U+2066-9), and no line or
# paragraph separator (U+2028, U+2029): what pick::breaks_line names. The list holds each as
# UTF-8 bytes, as [[:cntrl:]] covers C1 and the two separators only in a UTF-8 locale and only
# in a name that is valid UTF-8 (#1872, #1887). A removal can join the bytes around it into one
# of them, so the pass repeats until nothing changes. tmux refuses a window name holding a
# control character (#366), and a popup border draws its title raw. The editor keeps the real
# path: this is for the title or the -n, and for tm's clean(), whose session name drops what
# pick::breaks_line drops from the board's clean_name (#1888).
plain_name() {
  local s=$1 t b h l
  local -a gone=($'\xd8\x9c' $'\xe2\x80\x8e' $'\xe2\x80\x8f' $'\xe2\x80\xaa' $'\xe2\x80\xab'
                 $'\xe2\x80\xac' $'\xe2\x80\xad' $'\xe2\x80\xae' $'\xe2\x81\xa6' $'\xe2\x81\xa7'
                 $'\xe2\x81\xa8' $'\xe2\x81\xa9' $'\xe2\x80\xa8' $'\xe2\x80\xa9')
  for h in 8 9; do
    for l in 0 1 2 3 4 5 6 7 8 9 a b c d e f; do printf -v b %b "\\xc2\\x$h$l"; gone+=("$b"); done
  done
  while :; do
    t=${s//[[:cntrl:]]/}
    for b in "${gone[@]}"; do t=${t//"$b"/}; done
    [ "$t" = "$s" ] && break
    s=$t
  done
  printf '%s' "$s"
}

# A folder as a popup title: the last part of its path, a trailing / dropped first, through
# plain_name (#1887). An empty last part, as the root's, is /. A name plain_name empties stays
# empty. tmux-open-path's files and click-picker titles and prefix b's branch title call it.
folder_title() {              # <dir>
  local t=${1%/}
  t=${t##*/}
  plain_name "${t:-/}"
}

# A Claude Code session id: a UUID in lower-case hex, the form claude writes. The hooks save only
# this one (cockpit-tui's hook, board::is_session_id, #1624) and the board's resume takes only this
# one, as it goes on a command line (#301, #308). One rule for both, or the board shows an id its
# resume refuses (#1589). Spelled out, not a range: in a UTF-8 locale such as en_US, bash's regex
# [0-9] also matches ² (#830).
is_session_id() {             # <id>
  local h='[0123456789abcdef]'
  [[ ${1:-} =~ ^$h{8}-$h{4}-$h{4}-$h{4}-$h{12}$ ]]
}
