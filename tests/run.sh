#!/usr/bin/env bash
# tmux-cockpit test rig.  Run:  tests/run.sh
# Uses a throwaway state dir, so your live agent state is never touched.
set -u
# A caller's BASH_ENV is sourced by this very shell before its first line, and by every bash
# it starts; ENV by an interactive sh, as a pane's shell can be. An unset would reach only
# the children, so this file starts once more without them (#1099, #1115): make test,
# only.sh and every par.sh shard all start here. "$BASH", the binary that was started.
[ -z "${BASH_ENV+x}${ENV+x}" ] || exec env -u BASH_ENV -u ENV "$BASH" "$0" "$@"

DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Required (#199), and make test builds it first. Exported, so a copy of the
# plugin under test still runs the binary this tree built.
export COCKPIT_TUI_BIN=${COCKPIT_TUI_BIN:-$DIR/bin/cockpit-tui}
# Never the network: any tui-fetch a block reaches (install.sh, bootstrap.sh)
# stops before gh, curl or cargo, whatever the pin and Cargo.toml say.
export COCKPIT_TUI_OFFLINE=1
# The scripts' bound on a board's --version, hook --abi and accounts dirs (lib/tui.sh's TUI_BOUND),
# which a stub board's start on a loaded runner can pass (#2804). A row about it sets its own.
export COCKPIT_TUI_BOUND=30
[ -x "$COCKPIT_TUI_BIN" ] || { echo "tests/run.sh: no $COCKPIT_TUI_BIN; run make tui-bin" >&2
    exit 1
}
STATE=$(mktemp -d)
# The caller's runtime dir, kept before the suite's own replaces it: a short place for a
# socket a long TMPDIR would push past 107 bytes (#766).
SUITE_XRD=${XDG_RUNTIME_DIR:-}
export XDG_RUNTIME_DIR="$STATE"
SUITE_TT=                     # the socket folder the prelude makes below, when it makes one
mkdir -p "$STATE/agent-state"

# Private HOME: the example configs load ~/.tmux/plugins/* by path.
export HOME="$STATE/home"
mkdir -p "$HOME/.tmux/plugins"
ln -s "$DIR" "$HOME/.tmux/plugins/tmux-cockpit"
# A login shell in a pane prints Ubuntu's motd once per HOME per day (profile.d/update-motd.sh), a
# banner that lands after a menu is up and overwrites its rows on the outer pane (#392).
: > "$HOME/.hushlogin"

pass=0; fail=0; skipped=0
ok()   { pass=$((pass+1)); printf '  \033[32mPASS\033[0m %s\n' "$1"; }
bad()  { fail=$((fail+1))
    # Each further line of a want or a got starts "     | ": par.sh then tells a red row's
    # own lines from a line some command printed beside it (#1153).
    local m=$'\n     | '
    printf '  \033[31mFAIL\033[0m %s\n     want [%s]\n     got  [%s]\n' "$1" \
        "${2//$'\n'/$m}" "${3//$'\n'/$m}"
}
is()   { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1" "$2" "$3"; fi; }
# A payload on a command's stdin as a file, never a pipe (#1861). A command that exits before it
# reads all of a piped payload leaves the writer an EPIPE, and with SIGPIPE ignored, as on
# GitHub's runners, printf then prints "write error: Broken pipe", a stray line to par.sh. A
# file has no writer; a here-string would add a newline. The group opens the file and unlinks
# it before the command runs with it open, so a killed or backgrounded call leaves none. Bash
# hands a prefix assignment (FOO=1 feed ...) to the function and what it runs.
# A feed that cannot hand over its payload removes FEED_OK, a marker the prelude makes, and says
# why on stderr. A caller may send that stderr away, so feed_left fails the run at its end when
# the marker is gone: a lost message cannot pass for green, and no child holds anything open.
# A payload file this shell just wrote that then cannot be opened for reading makes bash say so
# and skip the group, with the status the command's own failure would have; the two cannot be
# told apart by status, so that one case is left to bash's line.
FEED_OK=$STATE/feed-ok
: > "$FEED_OK"
feed() {                      # <payload> <cmd> [args...]: <cmd> with <payload> on stdin, its status
    local feed_f
    feed_f=$(mktemp) || { rm -f -- "$FEED_OK"
        echo "feed: no file for the payload in ${TMPDIR:-/tmp}" >&2; return 1; }
    printf '%s' "$1" > "$feed_f" || { rm -f -- "$feed_f" "$FEED_OK"
        echo "feed: the payload could not be written to $feed_f" >&2; return 1; }
    shift
    # shellcheck disable=SC2094 # the group reads the file; the rm unlinks it, nothing writes it
    { rm -f -- "$feed_f"; "$@"; } < "$feed_f"
}
feed_left() {                 # a FAIL row when a feed lost its payload; the run's end calls it
    [ -e "$FEED_OK" ] || bad "feed: a command never got its payload" "$FEED_OK" "gone"
}

plain() { sed 's/#\[[^]]*\]//g'; }

# The whole suite runs against a PRIVATE tmux server, never the user's.
#
# It used to put its scratch pane on the live session -- creating and killing
# windows in the middle of someone's work, and reading global options that
# belong to them. That was intrusive, and it was flaky: two runs at once fought
# over the same window names and one went red for reasons unrelated to the code.
# Reproduced by running the suite twice concurrently.
#
# A PATH shim redirects every bare `tmux`, including the calls inside the
# scripts under test (agent-state talks to tmux itself), so nothing had to be
# rewritten call by call. Blocks that already pass an explicit -L still work:
# tmux takes the LAST -L, and theirs comes after the shim's.
TMUX_REAL=$(command -v tmux) || TMUX_REAL=tmux
SUITE_SOCK="cockpit-suite-$$"
SHIM=$(mktemp -d)
# What the prelude itself makes: the suite's own server, its socket, $STATE and $SHIM. The
# socket path is SOCKDIR's, spelled out: SOCKDIR is set later.
SUITE_NB=                     # a folder outside TMPDIR for the tmux wrapper, when one is made
suite_clean() {
    trap '' HUP INT TERM          # nothing ends the cleanup once it runs (#1107)
    # With no socket folder there is no server of the suite's: the one run that has none is
    # the one whose folder could not be made, and a tmux call from it would go to tmux's
    # default folder, /tmp/tmux-<uid> (#1098).
    if [ -n "${TMUX_TMPDIR:-}" ] && [ -d "$TMUX_TMPDIR" ]; then
        "$TMUX_REAL" -L "$SUITE_SOCK" kill-server >/dev/null 2>&1
        rm -f "$TMUX_TMPDIR/tmux-$(id -u)/$SUITE_SOCK"
    fi
    # cleanup's wait, once the prelude defined it and the servers are gone (#2443)
    ! declare -F clean_wait > /dev/null || clean_wait
    rm -rf -- "$STATE" "$SHIM" ${SUITE_NB:+"$SUITE_NB"}
    [ -z "$SUITE_TT" ] || suite_tt_end
}
# The suite's own socket folder, at the end: rmdir and never rm -r, since a socket still in
# it may be a server's that is still up. What is left is named, and the folder stays.
suite_tt_end() {
    rmdir "$SUITE_TT/tmux-$(id -u)" 2>/dev/null
    rmdir "$SUITE_TT" 2>/dev/null || [ ! -e "$SUITE_TT" ] ||
        echo "tests/run.sh: left in its socket folder $SUITE_TT: $(
            cd "$SUITE_TT" && find . -mindepth 1 | sort | tr '\n' ' ')" >&2
}
# Armed here, before the server starts, and replaced by `trap cleanup EXIT` once cleanup's
# other halves (kill_socks, $TMPS) exist. The server leaves this process group, so a TERM or
# a HUP that ends the run in between never reaches it, and bash runs the EXIT trap on both:
# without this a run ended there left the server and its pane behind for an hour (#900). A
# prelude FATAL leaves through the same trap (#984).
# HUP, INT and TERM are trapped as well, by the run itself, for the whole run, and every exit
# trap of the run ignores all three as its first step (#1107). With no trap of its own on
# them, bash ends through its own handler, and that handler kills the shell at once when a
# second such signal arrives while the first is still being handled: before the EXIT trap
# starts or in the middle of it. One signal sent twice is common: `timeout` sends its signal to
# the run and then to the run's process group, and a run that took the first before the
# second arrived left its socket, its state and its shim behind. A signal the run traps only
# marks its trap to run. suite_sig ignores the three before it exits, for the step between its
# `exit` and the exit trap's first line, where no line of the script runs and so no row can
# hold. suite_clean, cleanup and every other exit trap of the run's own shell
# ignore them first as well, so once the exit trap has started any HUP, INT or TERM does
# nothing, whether the run was ended by a signal, by `fatal` or by coming to its end. A signal
# the run started with ignored (nohup) stays ignored.
# The costs: bash runs a trap once the command in the foreground is done, so a signal sent to
# the run's pid alone waits for that command (one sent to the group ends the command too). And
# every command the cleanup starts inherits the ignored signals: a Ctrl-C during the cleanup
# does nothing, and a command there that hangs can be ended only by KILL, or by a HUP or TERM
# if it handles them itself, as a tmux client does.
suite_sig() { trap '' HUP INT TERM; exit $((128 + $1)); }
suite_sigs() { trap 'suite_sig 1' HUP; trap 'suite_sig 2' INT; trap 'suite_sig 15' TERM; }
trap suite_clean EXIT; suite_sigs
fatal() { printf '  \033[31mFATAL\033[0m %s\n' "$1" >&2; exit 1; }
# A socket folder of the suite's own when its caller hands it none (#1098). With no
# TMUX_TMPDIR, or one naming a folder that is not there, tmux puts every socket in
# /tmp/tmux-<uid>, beside the user's own server. CI and the lanes set a private folder; a
# plain `make test` had none. The folder is in /tmp and short, for the 107 bytes a socket
# path can hold (#803). It holds sockets only, and suite_clean takes it away with rmdir, so
# what a block left in it is named and stays. A caller's own folder is kept as it is.
# Made here, with the trap above already armed, and by name first: mktemp only picks the
# name, and mkdir makes the folder once the shell holds that name, so a run ended at any
# point either has no folder yet or has one the trap removes. A plain mkdir, never -p: /tmp
# is anyone's to write in, and a name that is already there is someone else's, not a folder
# for the suite to take over. Three names are tried, then the run ends. Exported before
# the first tmux call: a run inside this run finds it set and keeps it.
# A relative one that names a folder is the caller's as well, and is kept, but as that
# folder's full path: tmux reads the variable in every call, and a call made after a cd
# would look for it from there, find nothing and fall back to /tmp.
case ${TMUX_TMPDIR:-} in
''|/*) ;;
*) TMUX_TMPDIR=$(cd "$TMUX_TMPDIR" 2>/dev/null && pwd -P) || TMUX_TMPDIR=
   export TMUX_TMPDIR ;;
esac
if [ -z "${TMUX_TMPDIR:-}" ] || [ ! -d "$TMUX_TMPDIR" ]; then
    for _ in 1 2 3; do
        SUITE_TT=$(mktemp -u /tmp/cs.XXXXXX) && mkdir -m 700 "$SUITE_TT" 2>/dev/null && break
        SUITE_TT=
    done
    [ -n "$SUITE_TT" ] || fatal "no socket folder: could not make /tmp/cs.XXXXXX, three tries"
    export TMUX_TMPDIR="$SUITE_TT"
fi
# Deferring when $TMUX is set is load-bearing: tmux exports it to everything it
# runs, so cockpit.tmux launched by a run-shell inside one of the per-block
# servers must talk to THAT server, not this one.
cat > "$SHIM/tmux" <<SHIMEOF
#!/bin/sh
[ -n "\${TMUX:-}" ] && exec "$TMUX_REAL" "\$@"
exec "$TMUX_REAL" -L "$SUITE_SOCK" "\$@"
SHIMEOF
chmod +x "$SHIM/tmux"
# The global flags a script puts before tmux's command word: -u (tm's names, cockpit-tui's argv)
# and -N (a read that starts no server, #2615). A stub tmux that dispatches on its command, or
# logs it, sources this file first, so a -N list-keys is the read it is. The stubs name it
# through TMUX_STUB_FLAGS, so a stub written with its heredoc quoted reads it too.
TMUX_STUB_FLAGS="$SHIM/tmux-flags.sh"; export TMUX_STUB_FLAGS
printf '%s\n' 'while :; do case ${1-} in -u|-N) shift ;; *) break ;; esac; done' > "$TMUX_STUB_FLAGS"
# The race of #573, made certain: a new-session that follows kill-server on the
# same server can reach the dying one and fail "server exited unexpectedly". So
# "$TMUX_REAL" refuses the first new-session after each kill-server on a server,
# keyed on the socket path that -L or -S before the command word names, and writes
# that call's argv to r.<key>. Only a later new-session with the same argv that
# succeeds clears it, and flop_left fails the run for each r.* left. A kill-server
# then a bare new-session goes red on every run, not one run in ten under load;
# fresh_server retries and clears it.
# A bare `tmux` goes through the shim above, which keeps the real binary. Anything
# handed "$TMUX_REAL" reaches the guard, scripts under test included: the
# COCKPIT_TMUX="$TMUX_REAL -L ..." settings and the per-block stubs that exec it.
# They pass through unchanged unless they kill a server and start one on it.
# TMUX_BIN is the real one, for a stub that counts its calls.
TMUX_BIN=$TMUX_REAL
flop_write() {                # <dir> <real tmux> -> <dir>/tmux, the guard in front of that tmux
    # Quoted: a $ or a ` in TMPDIR must not expand again when the guard runs (#849). The
    # dirs go in as single-quoted words, each ' written as '\''. Underscored names: sh keeps an
    # inherited variable exported, so a plain F or R would reach tmux in place of the caller's.
    local q="'\\''"
    { printf "#!/bin/sh\n_FD='%s' _FR='%s' _FU='%s'\n" "${1//\'/$q}" "${2//\'/$q}" "$(id -u)"
    cat <<'FLOPEOF'
n=L.default v= p=
for a do
    case $p in
    -L) n=L.$a; p=; continue ;;
    -S) n=S.$a; p=; continue ;;
    -c|-f|-T) p=; continue ;;
    esac
    case $a in
    -c|-f|-L|-S|-T) p=$a ;;
    -L?*) n=L.${a#-L} ;;
    -S?*) n=S.${a#-S} ;;
    -*) ;;
    *) v=$a; break ;;
    esac
done
case $v in kill-server|new-session) ;; *) exec "$_FR" "$@" ;; esac
# The key is the socket's path, the one tmux uses, so -L x and -S <dir>/x meet.
case $n in
L.*) n=${TMUX_TMPDIR:-/tmp}/tmux-$_FU/${n#L.} ;;
*) n=${n#S.} ;;
esac
n=$(printf '%s' "$n" | sed 's/_/__/g; s|/|_.|g')
case $v in
kill-server) : > "$_FD/k.$n" ;;
new-session)
    if [ -e "$_FD/k.$n" ]; then
        rm -f "$_FD/k.$n"; [ -e "$_FD/r.$n" ] || printf '%s.' "$*" > "$_FD/r.$n"
        echo "server exited unexpectedly (refused by tests/run.sh, #573)" >&2; exit 1
    fi
    if [ -e "$_FD/r.$n" ]; then
        "$_FR" "$@"; rc=$?
        [ $rc -ne 0 ] || [ "$(cat "$_FD/r.$n")" != "$*." ] || rm -f "$_FD/r.$n"
        exit $rc
    fi ;;
esac
exec "$_FR" "$@"
FLOPEOF
    } > "$1/tmux"
    chmod +x "$1/tmux"
}
# "$TMUX_REAL" is this wrapper's path from here on, and some forty pane commands paste it in
# unquoted ("exec $TMUX_REAL -L $X attach"). Under a TMPDIR holding a blank the path split
# there, the client ended 127 and its server with it (#992). So the wrapper's folder holds no
# blank: $STATE where that has none, else a folder made in the caller's runtime dir, as #766
# does for a socket. Every run exports the blank-free folder it settled on, its own $STATE
# when that has none: a prelude run inside a run (a block's sandbox) makes its folder in
# there first, so it needs no runtime dir of its own, and the outer run's cleanup takes it
# even when the inner one was ended by a KILL. With no such place the run ends here and
# says so.
FLOP="$STATE/flop"
case $FLOP in
*[[:space:]]*)
    for flop_d in "${COCKPIT_SUITE_NB:-}" "$SUITE_XRD"; do
        case $flop_d in ''|*[[:space:]]*) continue ;; esac
        [ -d "$flop_d" ] && [ -w "$flop_d" ] && SUITE_NB=$(mktemp -d "$flop_d/cnb.XXXXXX") && break
    done
    [ -n "$SUITE_NB" ] || fatal "TMPDIR holds a blank, and the tmux wrapper needs a folder $(
        )without one: set XDG_RUNTIME_DIR to a folder that exists, can be written to $(
        )and has no blank in its path (#992)"
    FLOP="$SUITE_NB/flop"; unset flop_d ;;
esac
export COCKPIT_SUITE_NB="${SUITE_NB:-$STATE}"
mkdir -p "$FLOP"
if [ -x "$TMUX_BIN" ]; then flop_write "$FLOP" "$TMUX_BIN"; TMUX_REAL="$FLOP/tmux"; fi
flop_left() {                 # a bad row for each r.* whose call was never retried, and for each
                              # socket refusal a subshell made (#195)
    local r a k
    for r in "$FLOP"/r.*; do
        [ -e "$r" ] || continue
        a=$(cat "$r") k=${r##*/r.}
        k=${k//__/$'\1'}; k=${k//_./\/}; k=${k//$'\1'/_}   # the key back to its socket path
        bad "new-session after kill-server on $k goes through fresh_server (#573)" \
            "a retry with the same argv" "${a%.}, refused and never retried"
    done
    # refusals a subshell made, whose count was lost (#195)
    sock_left; beside_left; tt_left
}
# A TMPDIR holding a space: an unquoted path in a script the suite writes splits at it, and the
# write lands on the part before the space, beside the run's scratch (#929). BESIDE is that
# name, and the tail fails the run if it is newer than a stamp made here: a name an earlier
# run left is still caught when this run writes to it again (#991). A directory that was there
# at the start is left out: anything may change it (a TMPDIR under "/home/a b" names /home/a).
# One the run made is not.
BESIDE=
case ${TMPDIR:-} in
    *' '*) [ -d "${TMPDIR%% *}" ] || BESIDE=${TMPDIR%% *}
           : > "$STATE/beside.stamp" ;;
esac
# A socket in the suite's own folder that cleanup does not know (#1098): not the suite's
# server's, and not a name a block put in SOCKS. cleanup kills by those names and removes
# their files, so a file of another name is a server nobody ends, or one a block killed and
# left: either way the folder cannot be removed. Looked for only where the suite made the
# folder. In a caller's own, other runs' sockets may sit beside this run's.
tt_left() {
    [ -n "$SUITE_TT" ] || return 0
    local f n
    for f in "$SUITE_TT/tmux-$(id -u)"/*; do
        [ -e "$f" ] || [ -L "$f" ] || continue
        n=${f##*/}
        case " $SUITE_SOCK $SOCKS " in *" $n "*) continue ;; esac
        bad "every socket in the suite's own folder is one cleanup knows (#1098)" \
            "the suite's and the names in SOCKS" "$n"
    done
    # Anything beside tmux's own folder keeps the suite's from being removed, too.
    for f in "$SUITE_TT"/* "$SUITE_TT"/.[!.]*; do
        [ -e "$f" ] || [ -L "$f" ] || continue
        [ "${f##*/}" != "tmux-$(id -u)" ] || continue
        bad "the suite's own socket folder holds tmux's folder and nothing else (#1098)" \
            "tmux-$(id -u) alone" "${f##*/}"
    done
}
beside_left() {
    [ -n "$BESIDE" ] && [ "$BESIDE" -nt "$STATE/beside.stamp" ] || return 0
    bad "nothing the suite wrote landed beside its TMPDIR (#929)" "$BESIDE untouched" \
        "$(ls -ld "$BESIDE" 2>&1)"
}
# The suite itself runs inside the user's tmux, so its own $TMUX would send
# every bare call straight back to the live server. Drop it.
unset TMUX TMUX_PANE
# The hooks and the transcript reader take the projects tree from it: the tests use $HOME's.
unset CLAUDE_CONFIG_DIR
# The hooks say when Claude Code's scrub hides that dir from them (#1429).
unset CLAUDE_CODE_SUBPROCESS_ENV_SCRUB
# Claude Code sets both in what its tools and hooks start (code.claude.com/docs/en/env-vars,
# "Variables"), so a run from an agent's shell has them and CI has neither. The session hook reads
# CLAUDE_CODE_CHILD_SESSION in the environment of the claude above it (#1750): every server and
# stand-in starts without them, as in CI.
unset CLAUDECODE CLAUDE_CODE_CHILD_SESSION
# The owner's live VS Code socket must not reach a block (#350).
unset VSCODE_IPC_HOOK_CLI
# A pane of a session that loaded the plugin has the live plugin's folder in this variable
# (cockpit.tmux sets it in the server's environment), and the hooks fall back on it. Every
# server a block starts would inherit it, and a script run there before the block loads its
# own copy would be the live one's (#1073).
unset TMUX_COCKPIT_DIR
# What else a caller's environment can hand to a script under test (#1078). The scripts read
# each folder as ${XDG_…:-$HOME/…}, so unset they stay under HOME, the suite's own or the
# one a block sets for its box. Left set, install.sh linked tm into the caller's
# XDG_BIN_HOME, the panel wrote its prompts under their XDG_CACHE_HOME, a dozen blocks
# wrote to their COCKPIT_LOG and tmux-open-path ran their VISUAL. A block that wants one
# sets it itself.
unset XDG_STATE_HOME XDG_CONFIG_HOME XDG_BIN_HOME XDG_CACHE_HOME XDG_DATA_HOME
unset COCKPIT_LOG VISUAL EDITOR
# Switches: each changes what a script does, and so a row's verdict.
unset COCKPIT_READONLY COCKPIT_REVIEW_BASE COCKPIT_PROC_DIR COCKPIT_MANAGED_DIR COCKPIT_POLL_KEY
unset REVDIFF_CONFIG REVDIFF_EXCLUDE CLAUDE_CODE_SESSION_KIND CLAUDE_JOB_DIR
# The tmux the board runs. A board a block starts without its own value would send its
# commands, set-option among them, to whatever the caller's names: "tmux -L work" is a
# documented use. Unset, the board runs the tmux on PATH, which is the suite's shim.
unset COCKPIT_TMUX
# The claude the panel runs, past PATH: the suite's stub is first on PATH (#982), and a
# caller's COCKPIT_CLAUDE would be run in its place, with a real model call if it is the
# real one. And the file a board writes its action to, which a board reads as "I was
# started by a wrapper": with a caller's, a row that starts a bare board reads otherwise.
unset COCKPIT_CLAUDE COCKPIT_ACTION
# git's own names (#1099). GIT_DIR and its kin send every fixture's git to another
# repository: with a caller's GIT_DIR the suite made a repository there, committed into it
# and failed 383 rows. GIT_CONFIG_GLOBAL, GIT_CONFIG_SYSTEM and the GIT_CONFIG_KEY_<n>
# family hand git a caller's settings, GIT_TEMPLATE_DIR its hooks for every git init,
# GIT_TRACE a file to append to, GIT_EDITOR a program to run. So every exported GIT_ name
# goes, by prefix: no list could spell the numbered ones. A block that needs one sets it
# itself, as the fixtures do for the author's and the committer's name.
for suite_v in $(compgen -e GIT_ 2>/dev/null); do unset "$suite_v"; done
unset suite_v
# The other names the scripts and the board read (#1100). None names a place to write; each
# changes what a script does, and so a row's verdict. COCKPIT_TEST_TMUX_GUARD is the tui
# tests' own guard, set by .cargo/config.toml for cargo: dropped here for the suite alone.
unset NO_COLOR COCKPIT_GLYPHS COCKPIT_PANEL_EFFORT
unset COCKPIT_PANEL_MODE COCKPIT_PANEL_DROPPED COCKPIT_PANEL_HIDE_TAKEN COCKPIT_VIEW_ASK
unset COCKPIT_VIEW_BACK COCKPIT_NAMED COCKPIT_POPUP_CLIENT COCKPIT_BOARD_ROWS COCKPIT_BOARD_FROM COCKPIT_BASKET_PANE COCKPIT_FILES_STATE COCKPIT_TEST_TMUX_GUARD
unset COCKPIT_GITHUB COCKPIT_TUI_RELEASES COCKPIT_TUI_REPO TM_SID TM_CLIENT TM_PANE TM_POPUP
unset TM_NEEDS MD_EDIT REVIEW_PANE_ID REVIEW_CLIENT
# The board's Termux test (#1115): a TERMUX_VERSION, or a PREFIX in Termux's own tree, opens
# the panel as a tablet's, and a panel row reads another screen.
unset TERMUX_VERSION PREFIX
# The suite never runs the real VS Code (#350). Under WSL the Windows PATH brings
# its code(1) in, and with the private HOME it installs a fresh ~/.vscode-server
# (639 MB) and can open the owner's editor. So: no /mnt/<drive> entry on PATH, and
# a stub code first that only records its argv.
# Every empty entry (it means the cwd) is dropped too, wherever it sits; a glob in
# an entry stays literal.
path_without_mnt() {          # <PATH value> -> the same without /mnt/<drive>/... entries
    local - IFS=: out='' e
    set -f
    for e in $1; do
        case $e in '') continue ;; /mnt/[a-z]|/mnt/[a-z]/*) continue ;; esac
        out=${out:+$out:}$e
    done
    printf '%s' "$out"
}
cat > "$SHIM/code" <<CODEEOF
#!/bin/sh
printf '%s\\n' "\$@" >> "$STATE/code.argv"
exit 0
CODEEOF
chmod +x "$SHIM/code"
# The suite's own claude, before the developer's (#982). cockpit-tui starts `claude agents
# --json` by PATH, as it should for a user, and under the suite that reached the
# developer's real one (#982 has the count). This one prints nothing, exits 127 and logs each
# start beside itself.
# A folder of its own, not $SHIM, so a PATH can hold the tmux shim without this claude. A block
# that puts its own stub first still wins.
SUITE_CLAUDE="$STATE/claude-stub"; mkdir -p "$SUITE_CLAUDE"
printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> "${0%%/*}/starts"\nexit 127\n' > "$SUITE_CLAUDE/claude"
chmod +x "$SUITE_CLAUDE/claude"
PATH="$SHIM:$SUITE_CLAUDE:$(path_without_mnt "$PATH")"; export PATH
# An edit of the line above must not quietly hand the developer's claude back.
[ "$(command -v claude)" = "$SUITE_CLAUDE/claude" ] \
    || fatal "claude is not the suite's stub: $(command -v claude || echo none)"

# The suite's pane lives exactly as long as this run: it watches this script's own pid ($$:
# the script `make test` runs, the one only.sh builds, or one par.sh shard, each with a server
# of its own) and ends within about a second of it. It used to be `sleep 3600`. A run longer
# than an hour then lost its server (#981), and a run ended where no cleanup could reach, a
# KILL or a signal while the server was still starting, left server and pane behind for the
# rest of that hour (#1006). argv0 stays claude: pane_current_command must read as an agent.
# tail --pid is GNU's and uutils's; the probe asks whether this tail accepts --pid under the
# pane's argv0, and where it is refused the pane is a four-hour sleep. The longest run
# measured took about 90 minutes, so four hours outlasts a run (#981) and a server left behind
# still ends by itself; on such a platform it can stay for those four hours, which is #1022.
# What the tail follows is an empty file in a folder of its own. uutils's tail follows by
# inotify. On /dev/null the watch sits on the node itself, so the pane woke on every open of
# /dev/null by any process on the box: 2% to 8% of a core for each pane beside the suite's
# own blocks (#1029). On a regular file the watch sits on the folder that holds it, so
# nothing else may be written into that folder. The path reaches the pane's shell in the
# server's environment, never in the command string: a TMPDIR may hold a space.
SUITE_IDLE="$STATE/pane/idle"; mkdir -p "$STATE/pane"; : > "$SUITE_IDLE"
if ( exec -a claude tail --pid="$$" -n 0 /dev/null ) >/dev/null 2>&1; then
    SUITE_PANE="exec -a claude tail --pid=$$ -f \"\$SUITE_IDLE\""
else SUITE_PANE='exec -a claude sleep 14400'
fi
SUITE_IDLE="$SUITE_IDLE" "$TMUX_REAL" -L "$SUITE_SOCK" -f /dev/null new-session -d -s suite \
    "$SUITE_PANE" >/dev/null 2>&1
# No agent-view poller on the suite's server: a relayed agent_needs_input would start one, and
# it runs the real `claude agents` (#174). The agent-view blocks use servers of their own.
"$TMUX_REAL" -L "$SUITE_SOCK" set -g @cockpit_bg_poll off >/dev/null 2>&1
# Nor on a block's server that loads cockpit.tmux: its load sweep starts the poller (#448), which
# would read the real `claude agents` of whoever runs the suite. The poller blocks unset this.
export COCKPIT_NO_AUTOSTART=1
# The repo's own config, so the rendering assertions below test what we ship.
"$TMUX_REAL" -L "$SUITE_SOCK" source-file "$DIR/examples/tmux.conf" >/dev/null 2>&1

# Scratch servers are registered here so an interrupted run does not leave them
# behind. Each block still kills its own; this is the backstop.
SOCKS=""
# Socket paths of servers a block made under its own TMUX_TMPDIR, one per line: SOCKS splits
# on spaces, and a TMPDIR may hold one (#818).
SOCKP=""
# kill-server does NOT unlink the socket file -- tmux never removes one, by any
# exit path (measured: kill-server, last kill-session and a natural exit all
# leave it). A suite that mints 17 unique -L names per run therefore left 17
# dead socket inodes in the tmux socket dir every time; ~850 had piled up.
SOCKDIR="${TMUX_TMPDIR:-/tmp}/tmux-$(id -u)"
# A -L name under SOCKDIR (SOCKS), or the full path of a socket a block made under its own
# TMUX_TMPDIR (SOCKP, #814): killed by that socket, never by pid.
kill_sock() {                 # <-L name | /socket/path>
    case $1 in
        /*) "$TMUX_REAL" -S "$1" kill-server >/dev/null 2>&1; [ ! -S "$1" ] || rm -f "$1" ;;
        *)  tmux -L "$1" kill-server >/dev/null 2>&1; rm -f "$SOCKDIR/$1" ;;
    esac
}
kill_socks() {
    local s
    for s in $SOCKS; do kill_sock "$s"; done
    while IFS= read -r s; do [ -z "$s" ] || kill_sock "$s"; done <<EOF_SOCKP
$SOCKP
EOF_SOCKP
}
# For a block that ends a process by signals. In the prelude, so every block has it: bash
# defines a function where it reads it (#1145).
# A background child starts with INT ignored, and a suite under nohup starts with HUP ignored
# (#524); bash cannot trap a signal it started with ignored. env hands the default back where
# it can, and where it cannot the row for that signal is skipped with the reason.
sig_dfl() { env --default-signal="$1" true 2>/dev/null; }

# Several checks need a live tmux server to set per-pane options against. Skip
# them cleanly rather than failing: a red suite should mean broken code, not
# "no tmux running".
if "$TMUX_REAL" -V >/dev/null 2>&1; then HAVE_TMUX=1; else HAVE_TMUX=0; fi
# A skip is NOT a pass. Counting them as passes made a tmux-less run read
# "26 passed, 0 failed" while ~30 state-machine assertions never executed.
skip_() { skipped=$((skipped+1)); printf '  \033[33mSKIP\033[0m %s\n' "$1"; }
need_tmux() { [ "$HAVE_TMUX" = 1 ] && return 1; skip_ "$1 (no tmux server)"; return 0; }
st()    { "$DIR/scripts/agent-state" "$@"; }
# Use a dedicated scratch pane, never a live one. It runs a process named
# "claude" so the stale-state guard in the formats believes its @panestate --
# a plain shell pane is correctly disbelieved and every colour assertion fails.
#
# Use a dedicated scratch pane, never a live one. The first live pane belongs to
# a running agent whose own hooks fire concurrently and race the assertions --
# that made the suite intermittently red for reasons unrelated to the code.
PANE=$(tmux list-panes -a -F '#{pane_id}' 2>/dev/null | head -1)
[ -n "$PANE" ] || fatal "private tmux server did not start"
# Every mktemp in the suite goes through these, so an interrupted run cleans up
# after itself. The per-block `rm -rf` calls stay -- they keep the footprint
# small DURING the run; this is the backstop for the blocks still in flight.
# Measured before: a SIGINT mid-run stranded ~3 dirs, and ~10 had accumulated.
# The registry is a FILE, not a variable. Every call site is `X=$(mktmpd)`, and
# a command substitution runs in a subshell -- a variable appended there is gone
# the moment it returns, so the first version of this registered nothing at all.
TMPS=$(mktemp)
# STATE too, the suite's HOME and runtime folder, so cleanup's wait may take it (#2443).
printf '%s\n' "$STATE" >> "$TMPS"
# A folder goes in twice when its cd -P form differs, for the blocks that keep that form: a
# second rm -rf of it is a no-op.
mktmpd() {
    local d p
    d=$(mktemp -d) || return 1
    p=$(cd -P "$d" && pwd) || return 1
    printf '%s\n' "$d" >> "$TMPS"
    [ "$p" = "$d" ] || printf '%s\n' "$p" >> "$TMPS"
    printf '%s' "$d"
}
# A block that ran servers for a folder of its own ends them and removes the folder with
# end_block (#2443). A job a server started can outlive the server and write under HOME or the
# state folder once its tmux calls fail, and an rm -rf that runs meanwhile says "Directory not
# empty", a stray line to par.sh. Nothing here sends a signal: what still holds the folder when
# the wait ends is named in a bad row, and the run goes on.
#
# A folder is only ever one mktmpd made, an exact line of $TMPS. An empty value, the checkout
# that a failed $(cd -P "$(mktmpd)" && pwd) leaves, or any other path is refused before any
# process is read or any file removed.
tmps_has() {                  # <folder> -> 0 when it is a line of $TMPS
    [ -n "$1" ] && grep -qxF -- "$1" "$TMPS"
}
# What holds a folder is found two ways, read from /proc:
# - a snapshot of each server's processes, taken before kill-server: a child left behind goes
#   to init once its server dies, where no walk down from the server finds it;
# - after the kill, each process whose HOME, XDG_STATE_HOME or COCKPIT_LOG is the folder or
#   under it: a job that left the server's tree before the snapshot, as cockpit.tmux's load
#   sweep does when its sh exits, carries the server's environment.
# The run itself and each process under it are left out, as the suite exports HOME=$STATE/home
# to every command it runs.
#
# tree_of <pid>...: "<pid> <start>" for those processes and every one under them, zombies left
# out.
tree_of() {
    local f st a p q
    local -A up=() at=() seen=()
    for f in /proc/[0-9]*/stat; do
        { read -r st < "$f"; } 2>/dev/null || continue
        p=${f#/proc/}; p=${p%/stat}
        read -ra a <<< "${st##*) }"
        [ "${a[0]-}" != Z ] || continue
        up[$p]=${a[1]-}; at[$p]=${a[19]-}
    done
    local -a todo=("$@")
    while [ ${#todo[@]} -gt 0 ]; do
        q=${todo[0]}; todo=("${todo[@]:1}")
        case $q in '' | *[!0-9]*) continue ;; esac
        [ -n "${at[$q]-}" ] && [ -z "${seen[$q]-}" ] || continue
        seen[$q]=1
        printf '%s %s\n' "$q" "${at[$q]}"
        for p in "${!up[@]}"; do [ "${up[$p]}" != "$q" ] || todo+=("$p"); done
    done
}
# held_by <folder>...: "<pid> <start> home" for each process whose HOME, XDG_STATE_HOME or
# COCKPIT_LOG is one of the folders or under one, the run's own left out. Nothing at all unless
# every folder passes tmps_has, so no pattern is ever built from an empty or a foreign path.
# grep runs under env -i, so its own environment names no folder.
held_by() {
    local f p s kv v d hit
    [ $# -gt 0 ] || return 0
    for d; do tmps_has "$d" || return 0; done
    local -A own=()
    while read -r p _; do own[$p]=1; done < <(tree_of "$$")
    while IFS= read -r f; do
        p=${f#/proc/}; p=${p%%/*}
        [ -z "${own[$p]-}" ] || continue
        hit=
        {
            while IFS= read -r -d '' kv; do
                case $kv in HOME=* | XDG_STATE_HOME=* | COCKPIT_LOG=*) ;; *) continue ;; esac
                v=${kv#*=}
                for d; do [ "$v" != "$d" ] && [ "${v#"$d"/}" = "$v" ] || hit=1; done
            done
        } 2>/dev/null < "$f"
        [ -n "$hit" ] || continue
        s=$(pid_start "$p")
        [ -z "$s" ] || printf '%s %s home\n' "$p" "$s"
    done < <(env -i grep -lzsF -f <(for d; do
                 printf 'HOME=%s\nXDG_STATE_HOME=%s\nCOCKPIT_LOG=%s\n' "$d" "$d" "$d"
             done) /proc/[0-9]*/environ)
}
# held_wait <seconds> <snapshot> <folder>...: waits, by the clock, until no process of the
# snapshot's "<pid> <start>" lines still runs at its start tick and held_by finds nothing, or
# that long, and prints what is left then, one "<pid> <start> <how> <command line>" line each,
# how being snap, home or both.
held_wait() {
    local end=$((SECONDS + $1)) snap=$2 left p s how c st
    shift 2
    while :; do
        left=$({
            while read -r p s _; do
                [ -n "$p" ] && [ "$(pid_start "$p")" = "$s" ] || continue
                { read -r st < "/proc/$p/stat"; } 2>/dev/null || continue
                st=${st##*) }
                [ "${st%% *}" = Z ] || printf '%s %s snap\n' "$p" "$s"
            done <<< "$snap"
            held_by "$@"
        } | awk '{ k = $1 " " $2; h[k] = (k in h) ? h[k] "," $3 : $3 }
                 END { for (k in h) print k, h[k] }' | sort -n)
        [ -n "$left" ] || return 0
        [ "$SECONDS" -lt "$end" ] || break
        sleep 0.1
    done
    while read -r p s how; do
        c=$(tr '\0' ' ' 2>/dev/null < "/proc/$p/cmdline")
        printf '%s %s %s %s\n' "$p" "$s" "$how" "$c"
    done <<< "$left"
}
# srv_pid -L|-S <socket>: the server's pid. tmux 3.7+ may cut '#{pid}' to an empty line, so a
# cut answer is read again, up to three times: 1 with no server, 2 when it stays cut.
srv_pid() {
    local i p
    for i in 1 2 3; do
        p=$("$TMUX_REAL" "$1" "$2" display -p '#{pid}' 2>/dev/null) || return 1
        case $p in '' | *[!0-9]*) ;; *) printf '%s' "$p"; return 0 ;; esac
    done
    printf '%s' "$p"
    return 2
}
END_WAIT=10                   # seconds end_block and cleanup wait for what holds a folder
# end_block <folder> [-L|-S <socket>]...: a folder tmps_has refuses is a bad row, and nothing
# is ended, waited on or removed. Else the snapshot of each server, each server ended, then
# END_WAIT for what holds the folder to leave, and only then the folder removed, once. One still
# there is a bad row naming it, and nothing is signalled. A removal that fails is a bad row
# naming what is left.
end_block() {
    local d=$1 left snap='' roots=() a=() p rc
    if ! tmps_has "$d"; then
        bad "end_block: [$d] is a folder the run's mktmpd made (#2443)" "a line of \$TMPS" \
            "none: nothing ended, waited on or removed"
        return 1
    fi
    shift
    a=("$@")
    while [ $# -ge 2 ]; do
        p=$(srv_pid "$1" "$2"); rc=$?
        if [ "$rc" = 0 ]; then
            roots+=("$p")
        elif [ "$rc" = 2 ]; then
            bad "end_block: the server on $1 $2 gives its pid (#2443)" "digits" "[$p]"
        fi
        shift 2
    done
    [ ${#roots[@]} -eq 0 ] || snap=$(tree_of "${roots[@]}")
    set -- "${a[@]}"
    while [ $# -ge 2 ]; do "$TMUX_REAL" "$1" "$2" kill-server >/dev/null 2>&1; shift 2; done
    left=$(held_wait "$END_WAIT" "$snap" "$d")
    [ -z "$left" ] ||
        bad "end_block: what holds $d leaves within $END_WAIT s of its servers (#2443)" \
            "nothing; nothing is signalled" "$left"
    rm -rf "$d" || bad "end_block: $d is removed (#2443)" "no folder" "$(find "$d" 2>&1 | head -5)"
}
# A file:// URL for a fixture dir under TMPDIR: curl rejects a raw space, and reads %xx as an
# escape, so % is encoded first, then the space (#818). Only those two: mktemp's own names
# hold neither, and the other characters curl rejects (# ? [ ] { }, a tab, a newline) can
# reach a path only from the caller's TMPDIR prefix, which is not supported.
file_url() { local p=${1//%/%25}; printf 'file://%s' "${p// /%20}"; }
# A word for a shell in scripts/lib/fmt.sh's shq form (#1189): single quotes, each ' and \
# outside them as \' and \\. The rows that read a command the scripts build expect it, and
# the scripts the suite writes take their paths in it: a TMPDIR holding a space split them,
# and a stub wrote beside the run's scratch (#929). Written out here, never sourced from
# fmt.sh, so this oracle stays apart from the code it checks.
tq() {
    local s=$1 out="'" c
    while [ -n "$s" ]; do
        c=${s:0:1}; s=${s:1}
        case $c in \'|\\) out+="'\\$c'" ;; *) out+=$c ;; esac
    done
    printf '%s' "$out'"
}
# <file> <mode-file> <binary>: a stand-in at <file> for cockpit-tui in front of <binary> (#2718).
# Every call goes to <binary>, its pane listing too, but for the mode <mode-file> holds. With cut
# panes fails as the verb does for a listing tmux cut three times, exit 1 and "cockpit-tui:
# panes: <why>" on stderr: those words hold a tab, which the reader's cleaning must blank. With
# stale panes answers as a board older than the plugin does, exit 2 and "cockpit-tui: unknown
# screen panes". With term panes sends TERM to the pid in <mode-file>.pid first, then goes on to
# <binary>, so the caller takes the signal while it waits on the call.
panes_stand() {
    { printf '#!/bin/sh\nif [ "$1" = panes ]; then\n    case "$(cat %s 2>/dev/null)" in\n' "$(tq "$2")"
      printf '        cut) printf "cockpit-tui: panes: tmux cut the pane listing\\tthree times\\n" >&2; exit 1 ;;\n'
      printf '        stale) echo "cockpit-tui: unknown screen panes" >&2; exit 2 ;;\n'
      printf '        term) kill -TERM "$(cat %s)" ;;\n    esac\nfi\n' "$(tq "$2.pid")"
      printf 'exec %s "$@"\n' "$(tq "$3")"
    } > "$1" && chmod +x "$1"
}
# cut_server <dir> <-L name> <new-session args...>: a private server on that socket, started
# with tests/cutclock.c (#736) built into <dir> and preloaded, so that tmux's 100 ms format
# time limit can be made to cut at a chosen call. The clock is inert until armed: `<dir>/cutarm
# J`, a script any shell runs, arms it at the J-th clock call from then on, and 0 disarms.
# Each counted call adds a line to <dir>/log. CUT_WHY says why when it returns non-zero.
# It renames no window: tmux's rename of a window whose pane printed reads the clock 13 times, at
# a moment of the server's own, and inside a call a block counts it made that count too high.
# 0: the server runs the clock.
# 2: no /proc or no cc, or a live server whose maps lack the .so (a static or setuid tmux).
#    The server runs without the clock, and the caller skips its cut rows.
# 1: cc failed (the server runs without the clock), or the preloaded server did not start or
#    died. Never a skip: the caller reports it as a failure.
cut_server() {
    local d=$1 s=$2 pid
    shift 2
    CUT_WHY=""
    if [ ! -d /proc/self ] || ! command -v cc >/dev/null 2>&1; then
        CUT_WHY="no /proc or no cc for tests/cutclock.c"
        "$TMUX_REAL" -L "$s" -f /dev/null new-session "$@" >/dev/null 2>&1
        return 2
    fi
    if ! cc -shared -fPIC -o "$d/cutclock.so" "$DIR/tests/cutclock.c" -ldl > "$d/cc.log" 2>&1
    then
        CUT_WHY="cc failed on tests/cutclock.c: $(tr '\n' ' ' < "$d/cc.log")"
        "$TMUX_REAL" -L "$s" -f /dev/null new-session "$@" >/dev/null 2>&1
        return 1
    fi
    printf '#!/bin/sh\nprintf "%%s\\n" "$1" > %s && mv -f %s %s\n' \
        "$(tq "$d/arm.new")" "$(tq "$d/arm.new")" "$(tq "$d/arm")" > "$d/cutarm"
    chmod +x "$d/cutarm"
    LD_PRELOAD="$d/cutclock.so" CUTCLOCK_ARM="$d/arm" CUTCLOCK_LOG="$d/log" \
        "$TMUX_REAL" -L "$s" -f /dev/null new-session "$@" >/dev/null 2>&1
    pid=$("$TMUX_REAL" -L "$s" display -p '#{pid}' 2>/dev/null)
    case $pid in
        ''|*[!0-9]*) CUT_WHY="the preloaded server did not start or died (pid [$pid])"; return 1 ;;
    esac
    "$TMUX_REAL" -L "$s" set -g automatic-rename off >/dev/null 2>&1
    if [ ! -r "/proc/$pid/maps" ]; then
        CUT_WHY="the preloaded server $pid died"; return 1
    fi
    grep -q cutclock "/proc/$pid/maps" && return 0
    CUT_WHY="the server $pid runs without cutclock.so in its maps"
    return 2
}
# <reset> <inv> <arm> <J> <run> <reset's args>: one J of a cut walk (cut_server's clock), from
# the walk's reset, by each block's own helpers, so every caller names all of them. Each run calls
# <reset> with the reset's args, which puts the pane back as the walk starts each run, empties
# <inv>, then calls <arm> <J> <run>, the run's function, which arms the clock at J and runs <run>,
# and leaves in <inv> what the run's tmux calls and its hook said. CQRUN holds the run's number,
# 1 to 3, so a run can tag what it makes as its own. A run whose hook says that it could not do its work (its log
# has the reason: tmux did not answer in 2 s, data::TMUX_WAIT, the bound the
# hook puts on each tmux call), met a stall of a busy machine and not the cut (#2755):
# tests/cutclock.c moves only the server's clock, only forward, so tmux's 100 ms format limit ends
# a format sooner and no answer comes later, while the hook times its 2 s by its own clock. A run
# that is no hook, workdir --set's (cqJ in the #1450 block), puts its own line in <inv>,
# cockpit-tui: workdir --set: and the same words. Such a run is made again from the reset, up to
# three runs in all. With exit 1 it prints the row's words for the third. It is defined here, above
# every block that walks, as the review delivery block runs before the #1450 block.
cqstep() {
    local reset=$1 inv=$2 arm=$3 j=$4 run=$5
    shift 5
    CQRUN=0
    while [ $((CQRUN += 1)) -le 3 ]; do
        "$reset" "$@"; : > "$inv"
        "$arm" "$j" "$run"
        grep -qE -e "cockpit: (an agent's state may be old|auto mode may not have started)" \
            -e 'cockpit: (your review waits until|look into) ' \
            -e '^cockpit-tui: workdir --set: tmux did not answer( [^ ]+)? in 2 s' "$inv" || return 0
    done
    echo "the walk's run of $run at J=$j: the hook failed or tmux did not answer in 2 s, 3 runs"
    return 1
}
# The bootstrap (#228), tui-fetch and revdiff release dirs have a space in their own name
# ("r el"), so a call site there reverted to a raw file:// fails at any TMPDIR. The #217
# block's clones fail raw only under a TMPDIR holding a %XX escape, which git decodes, and its
# loop's file:// remote is unpinned. The no-such-host URLs are meant to fail, and a raw one
# fails too: no row can tell them apart (#827).
mktmpf() { local f; f=$(mktemp)    || return 1; printf '%s\n' "$f" >> "$TMPS"; printf '%s' "$f"; }
# Polled, not slept for. A fixed sleep guesses how long a keystroke takes to
# land; these wait for the thing the next assertion reads and give up after
# $POLLS x 0.1 s. The cap is a hang guard only a red run pays for; 40 (4 s)
# lost the ^O-to-editor chain under five concurrent suites (#117).
# PATTERN is a case-pattern with NO embedded quotes -- a quote in an
# expanded pattern is a literal character: until_cap "$S" "$P" '*review>*'
POLLS=100
until_cap() {                 # <socket> <pane> <pattern>
    local i
    need_sock "$1" until_cap || return 1
    for i in $(seq 1 "$POLLS"); do
        # shellcheck disable=SC2254  # $3 is meant as a glob, not a literal
        case "$("$TMUX_REAL" -L "$1" capture-pane -p -J -t "$2" 2>/dev/null)" in $3) return 0 ;;
        esac
        sleep 0.1
    done
    return 1
}
# <file> <seconds> <comm...>: wait, at most <seconds>, until no pid listed in <file> (the first
# word of each line) is a live process whose comm is one of <comm...>: gone, a zombie, or a number
# another program now holds. Sends no signal. A stand-in started under a board or a --json read
# ends by that reader's own teardown (its group kill past a wait, PR_SET_PDEATHSIG at its death)
# or by its own end, and a kill after a comm check raced that teardown: kill found no such
# process and printed so into the block's output (#2456). Prints the pids still there,
# space-joined, and returns 1 then.
pids_gone() {
    local f=$1 secs=$2 i p c st left
    shift 2
    for i in $(seq 1 $((secs * 10))); do
        left=
        while IFS= read -r p; do
            case $p in ''|*[!0-9]*) continue ;; esac
            read -r c 2>/dev/null < "/proc/$p/comm" || continue
            case " $* " in *" $c "*) ;; *) continue ;; esac
            st=$(cat "/proc/$p/stat" 2>/dev/null) || continue
            st=${st##*) }
            [ "${st%% *}" = Z ] || left="$left${left:+ }$p"
        done < <(cut -d' ' -f1 "$f" 2>/dev/null)
        [ -z "$left" ] && return 0
        [ "$i" -lt $((secs * 10)) ] && sleep 0.1
    done
    printf '%s' "$left"
    return 1
}
# A cockpit-tui that answers a pick with PICK_KEY (default the first row) and
# draws nothing: the driver for tmux-open-path's tail when no pty is wanted.
# Sets OPTUI, not printed: a $(...) would lose the variable. Shell builtins only,
# since some callers' PATH holds a tmux stub and nothing else.
# <socket> <ctl-pane>  tmux-review -p opens the pane's review loop at once
review_enter() {
    need_sock "$1" review_enter || return 1
    until_cap "$1" "$2" '*What now*'
}
# <socket> <pane> <key>  answers the question that review_enter saw. The screen takes no key that
# comes too soon after it was drawn, so the key goes again until the question is gone.
review_key() {
    local i
    need_sock "$1" review_key || return 1
    for i in $(seq 1 20); do
        "$TMUX_REAL" -L "$1" send-keys -t "$2" "$3"
        sleep 1
        case "$("$TMUX_REAL" -L "$1" capture-pane -p -J -t "$2" 2>/dev/null)" in *'What now'*) ;; *) return 0 ;; esac
    done
    return 1
}
until_file() {                # <file> <pattern>
    local i
    for i in $(seq 1 "$POLLS"); do
        # shellcheck disable=SC2254  # $2 is meant as a glob, not a literal
        case "$(cat -- "$1" 2>/dev/null)" in $2) return 0 ;; esac
        sleep 0.1
    done
    return 1
}
# The same wait when the observable is a command's stdout rather than a pane or
# a file: a tmux format, a session list, a marker file's contents. PATTERN is a
# case-pattern with NO embedded quotes.
until_out() {                 # <pattern> <cmd...>
    local pat=$1 i; shift
    for i in $(seq 1 "$POLLS"); do
        # shellcheck disable=SC2254  # $pat is meant as a glob, not a literal
        case "$("$@" 2>/dev/null)" in $pat) return 0 ;; esac
        sleep 0.1
    done
    return 1
}
# A pid outlives its process (AGENTS.md, "Never signal a pid the hook has not verified"). bash
# reaps a background child the moment it exits, with no `wait`, and the kernel can then hand the
# number on: neither kill -0 nor `jobs -p`, which still lists the reaped job, says the pid is
# still that child (#1227). Its start time does: read just after the `&`, while the pid is known
# to be the child, and read again at the kill. A later process under the number starts later.
# In the prelude, so every block has it (#1145).
pid_start() {                 # <pid> -> its start time, or nothing when it is gone
    local s="" a
    case "${1:-}" in ''|*[!0-9]*) return 1 ;; esac
    if [ -r "/proc/$1/stat" ]; then
        read -r s 2>/dev/null < "/proc/$1/stat"; s=${s##*) }; read -ra a <<<"$s"; s=${a[19]:-}
    fi
    printf '%s' "$s"
}
pid_sig() {                   # <signal> <pid> <start>: signal it only if it started then
    # Prints nothing when the signal went, else "no signal: <why>", so a row can show a kill
    # that did not happen (#1208).
    local p=${2:-} s
    case "$p" in ''|*[!0-9]*) printf 'no signal: pid [%s]' "$p"; return 1 ;; esac
    [ -n "${3:-}" ] || { printf 'no signal: no start'; return 1; }
    s=$(pid_start "$p")
    [ "$s" = "$3" ] || { printf 'no signal: start [%s]' "$s"; return 1; }
    kill -"$1" "$p" 2>/dev/null || { printf 'no signal: kill %s' "$1"; return 1; }
}
# A pane's start, waited for on the pane's own process, never on #{pane_current_command}
# (#1079). tmux names a pane from its foreground group's /proc cmdline. Where that read
# fails or is empty, before the pane's process takes its tty and inside each exec, tmux
# names it by the first word of the pane's start command: a pane started 'sleep 30' reads
# sleep before sleep runs. And a pane started 'exec bash' reads bash already in the
# `<default-shell> -c 'exec bash'` that starts it. So the wait reads #{pane_pid}'s comm (cut
# to 15 bytes, as the kernel cuts it) and its whole argv, which that -c shell does not share.
# The last reads stay in PR_COMM and PR_ARGV for a row to check. Where there is no /proc it
# waits on the field, as before.
# Pass a pane id from -P, not session:index: an index whose window has ended names another
# window's pane, and the wait reads that pane's process. Anything else is refused.
# In the prelude, so every block has it: bash defines a function where it reads it (#1145).
pane_runs() {                 # <-L socket> <pane> <comm> <argv...> -> 0, or a bad row and 1
    local s=${1:-} p=${2:-} c=${3:-} pid i want n argv=()
    PR_COMM='' PR_ARGV=''
    need_sock "$s" pane_runs || return 1
    if [ $# -lt 4 ] || [ -z "$p" ] || [ -z "$c" ]; then
        sock_bad "pane_runs takes a socket, a pane, a comm and an argv" \
            "<socket> <pane> <comm> <argv...>" "$*"
        return 1
    fi
    if ! [[ $p =~ ^%[0-9]+$ ]]; then
        sock_bad "pane_runs takes a pane id from -P, not session:index" "%<digits>" "$p"
        return 1
    fi
    shift 3
    if [ ! -d /proc/self ]; then
        n=$1; case $n in /*) n=${n##*/} ;; esac
        until_out "$n" "$TMUX_REAL" -L "$s" display-message -p -t "$p" '#{pane_current_command}'
        return
    fi
    pid=$("$TMUX_REAL" -L "$s" display-message -p -t "$p" '#{pane_pid}' 2>/dev/null)
    case $pid in ''|*[!0-9]*)
        sock_bad "pane_runs: pane $p on $s has a pid (#1079)" "a pid" "${pid:-nothing}"
        return 1 ;;
    esac
    printf -v want '[%s]' "$@"
    for ((i = 1; i <= POLLS; i++)); do
        PR_COMM='' argv=()
        read -r PR_COMM 2>/dev/null < "/proc/$pid/comm"
        mapfile -d '' -t argv 2>/dev/null < "/proc/$pid/cmdline"
        printf -v PR_ARGV '[%s]' "${argv[@]}"
        [ "$PR_COMM" = "${c:0:15}" ] && [ "$PR_ARGV" = "$want" ] && return 0
        [ "$i" -lt "$POLLS" ] && sleep 0.1
    done
    sock_bad "pane $p never ran $want: its process $pid read comm [$PR_COMM], argv $PR_ARGV last" \
        "comm [${c:0:15}], argv $want" "comm [$PR_COMM], argv $PR_ARGV"
    return 1
}
# A shell's own prompt, waited for after an empty line (#1183). A paste into a bash whose
# readline is not up yet is echoed by the tty unbracketed, and bash then runs its lines (#215).
# The Enter runs nothing at a prompt, and before readline it is an empty line; a shell held in
# its rc file until a line is pending goes on with it. PATTERN is a case-pattern naming that
# shell's own prompt, with no embedded quotes: '*[$#]*' also matches a pasted line's echo.
# One prompt on screen is not enough: bash leaves readline when it reads the Enter, and a paste
# made before the next prompt runs (#1196). So the wait ends when the line at the cursor is a
# prompt AND the line above it is one too, the Enter's own. cursor_y and the screen come from
# one tmux call per poll. A PROMPT_COMMAND that clears the screen or redraws in place defeats
# it, and so does a call made while the line above the cursor is already a prompt.
# #195: an empty socket name never reaches tmux. `-L ''` itself errors, but TMUX=
# takes the socket path before its first comma, and an empty path there, ",0,0" or
# "", is the DEFAULT socket: the user's live server. A probe whose private server
# failed to start once left its socket empty and wrote there. So a helper handed a
# socket refuses an empty one with a bad row naming it, and a socket path the suite
# reads back for TMUX= comes through sock_path, never as an empty string.
# A refusal made inside $(...) runs in a subshell: its `bad` prints a row, but the count it
# bumps is the subshell's and the run never sees it. So that one is written to $SOCKBAD too,
# and the tail's flop_left turns each line into a bad row of the run's own.
SOCKBAD="$STATE/sock-refused"
sock_bad() {                  # <row> <want> <got>: bad, and counted from inside $(...) too
    bad "$@"
    [ "$BASHPID" = "$$" ] || printf '%s\n' "$1" >> "$SOCKBAD"
}
sock_left() {                 # a bad row for each refusal a subshell made
    local l
    [ -s "$SOCKBAD" ] || return 0
    while IFS= read -r l; do bad "$l, inside \$(...)" "no refusal" "refused"; done < "$SOCKBAD"
    : > "$SOCKBAD"
}
need_sock() {                 # <socket name> <who>: 0, or a bad row and 1 when it is empty
    [ -n "$1" ] && return 0
    sock_bad "$2: an empty socket name, which can reach the user's default server (#195)" \
        "a private socket name" "''"
    return 1
}
# A client on session <session> of server <socket>: a pane of a server of its own, <outer>, is its
# terminal. 1 with a red row when none comes, as a row that reads an absence then proves nothing
# (#2650).
attach_client() {             # <outer> <cols> <rows> <socket> <session>
    need_sock "$1" attach_client && need_sock "$4" attach_client || return 1
    "$TMUX_REAL" -L "$1" -f /dev/null new-session -d -s o -x "$2" -y "$3" \
        "TERM=xterm-256color exec $TMUX_REAL -L $4 attach -t $5" >/dev/null 2>&1
    until_out '?*' "$TMUX_REAL" -L "$4" list-clients -F '#{client_name}' && return 0
    bad "a client attaches to session $5 of $4" "a client" "none"
    return 1
}
# A fresh server on a name that may still be live. kill-server returns before the
# server is gone, and a new-session that reaches the dying one fails "server
# exited unexpectedly" with no session made (#547, #573). So it is retried, $POLLS
# tries 0.1 s apart. Out of tries is a bad row carrying the last stderr: a quiet
# return 1 reads like the race itself, in whichever row looks next.
fresh_server() {              # -L|-S <socket> [tmux flags...] -- <new-session args...>
    local g=() err='' i
    while [ $# -gt 0 ] && [ "$1" != -- ]; do g+=("$1"); shift; done
    case "${g[0]:-}" in -L|-S) [ -n "${g[1]:-}" ] ;; *) false ;; esac || {
        bad "fresh_server: -L or -S <socket> first, never the default server" \
            "-L|-S <socket> [flags] -- <new-session args>" "${g[*]:-no arguments}"
        return 1
    }
    [ "${1:-}" = -- ] || {
        bad "fresh_server: -- before the new-session args" \
            "${g[*]} -- <new-session args>" "${g[*]}"
        return 1
    }
    shift
    "$TMUX_REAL" "${g[@]}" kill-server >/dev/null 2>&1
    for ((i = 1; i <= POLLS; i++)); do
        err=$("$TMUX_REAL" "${g[@]}" new-session "$@" 2>&1 >/dev/null) && return 0
        [ "$i" -lt "$POLLS" ] && sleep 0.1
    done
    bad "fresh_server ${g[*]}: new-session failed $POLLS times" "a session" "${err:-no stderr}"
    return 1
}
# The worktree's tree_diff, sourced as tmux-review sources it: git.sh's guards first.
tdiff() {                     # <dir> [git diff args...]
    bash -c '. "$1/git.sh"; . "$1/review-diff.sh"; shift; tree_diff "$@"' _ "$DIR/scripts/lib" "$@"
}
# clean_wait: at the run's exit, end_block's wait on every folder of $TMPS at once, $STATE
# among them (#2443). suite_clean calls it once every server is gone, before its rm of $STATE.
# A row written now would count nowhere, so each process still there is a line on stderr,
# which par.sh reads as a stray line in the shard's log. Nothing is signalled.
clean_wait() {
    local tl=() t left
    while read -r t; do [ -z "$t" ] || tl+=("$t"); done < "$TMPS"
    [ ${#tl[@]} -gt 0 ] || return 0
    left=$(held_wait "$END_WAIT" "" "${tl[@]}")
    [ -z "$left" ] ||
        printf 'run.sh: still running under a folder of the run at its exit (#2443): %s\n' \
            "${left//$'\n'/ | }" >&2
}
cleanup() {
    trap '' HUP INT TERM          # nothing ends the cleanup once it runs (#1107)
    kill_socks
    suite_clean
    while read -r t; do
        [ -n "$t" ] || continue
        chmod -R u+w "$t" 2>/dev/null      # the read-only-dir test leaves one at 555
        rm -rf "$t"
    done < "$TMPS"
    rm -f "$TMPS"
}
trap cleanup EXIT
sv()    { tmux show-option -pqv -t "$PANE" @panestate 2>/dev/null; }
# How many of the given /proc/<pid> folders are poller processes of the private server on
# socket <name>. The folders are an argument, so a row can hand it one whose process is gone
# (#1137): the walk then counts it out and prints nothing, whichever read the exit beat.
polls_on() {                  # <socket name> <proc dir>... -> the count
    local s=$1 p n=0
    shift
    for p in "$@"; do
        [ "$(cat "$p/comm" 2>/dev/null)" = cockpit-poll ] || continue
        tr '\0' '\n' 2>/dev/null < "$p/environ" | grep -q "^TMUX=$SOCKDIR/$s," && n=$((n + 1))
    done
    echo "$n"
}

# bs_box <dir>: a faked box for bootstrap.sh (#947). HOME is <dir>/h: every plugin is cloned
# already and ~/.tmux.conf loads cockpit, so the plugins and config steps act on nothing.
# <dir>/bin holds stubs for sudo, every package manager bootstrap.sh knows, git, curl, wget, gh,
# cargo, make, cc and gcc. Each logs its argv to <dir>/calls. sudo and apt-get exit 0, the rest
# 1, and the apt-get stub makes every box an apt box, so the build is reached the same way
# everywhere. A row runs bootstrap.sh with HOME=<dir>/h and PATH=<dir>/bin:/usr/bin:/bin.
# bs_pinned <dir> <PIN> <tarball> [<PIN> <tarball>...]: <dir>/p/bootstrap.sh, a copy whose
# <PIN>= line holds that tarball's own sha256, beside install.sh and a link to the scripts. A
# row whose curl serves a stub tarball runs it, so the stub passes the pin and the build goes on.
echo "== the menu is not a way for a directory name to run tmux commands =="
# display-menu expands an item's command as a format and THEN parses it as
# tmux syntax, so a live #{pane_current_path} inside an item let a directory
# named x';run-shell ...;' run on selection. A bind parses once and is safe;
# the menu has to hand the command the FORMAT (##{...}) to expand itself.
if need_tmux "menu injection"; then :; else
MI="cockpit-mi-$$"; MO="cockpit-mo-$$"; SOCKS="$SOCKS $MI $MO"; MIDIR=$(mktmpd)
MIHOSTILE="$MIDIR/x';set-option -g @pwned INJECTED;display-popup -T '"
mkdir -p "$MIHOSTILE"
"$TMUX_REAL" -L "$MI" -f /dev/null new-session -d -s t -x 120 -y 30 -c "$MIHOSTILE" \
    'exec sleep 300' >/dev/null 2>&1
"$TMUX_REAL" -L "$MI" run-shell "$DIR/cockpit.tmux" >/dev/null 2>&1
attach_client "$MO" 120 32 "$MI" t
"$TMUX_REAL" -L "$MO" send-keys -t o C-b a
until_cap "$MO" o '*New window*'
"$TMUX_REAL" -L "$MO" send-keys -t o c
# ##{pane_current_path} still reaches new-window as the pane's path: the new
# window opens in the hostile directory itself.
until_out '2' "$TMUX_REAL" -L "$MI" display-message -p -t t: '#{session_windows}' >/dev/null
# tmux reads a new pane's folder only once it can read the pane's process: wait for it (#2690).
until_out "$(printf '%q' "$MIHOSTILE")" "$TMUX_REAL" -L "$MI" display-message -p -t t: \
    '#{pane_current_path}'
is "and New window still opens in the pane's own directory" "$MIHOSTILE" \
   "$("$TMUX_REAL" -L "$MI" display-message -p -t t: '#{pane_current_path}')"
# The sleep stays -- the assertion is that nothing ran, and an absence has no
# observable to poll; only elapsed time gives the injection its chance.
sleep 1
is "selecting New window from a hostile directory runs nothing" "" \
    "$("$TMUX_REAL" -L "$MI" show-option -gqv @pwned)"
# display-menu expands each item's name as a format, so the move menu (prefix M) doubles each #
# of a session name first. A session named #(touch $MIMK) would run the touch as the menu opens.
# new-session expands -s as a format itself: ## lands the literal #( name. The job would read
# MIMK from the server's global environment, as a status #() does.
"$TMUX_REAL" -L "$MI" set-environment -g MIMK "$MIDIR/menu-ran" >/dev/null 2>&1
"$TMUX_REAL" -L "$MI" new-session -d -s "##(touch \$MIMK)" 'exec sleep 300' >/dev/null 2>&1
"$TMUX_REAL" -L "$MO" send-keys -t o C-b M
until_cap "$MO" o '*#(touch $MIMK)*'; mimenu=$?
# An absence has no observable to poll: give the #() job time to run.
sleep 1
is "the move menu lists a session named #(touch ...) as written, and opening it runs nothing" "0|no" \
    "$mimenu|$([ -e "$MIDIR/menu-ran" ] && echo yes || echo no)"
# A shell of 20 hours runs on after the turn: the circle in the drawn tab, in the border and on the board empties with the
# time since the turn ended, in all three at once. That end is set back, as nobody waits 5 hours. Then a second agent in
# the window, which is quiet for longer.
"$TMUX_REAL" -L "$MO" send-keys -t o q
MIP=(); MIP[1]=$("$TMUX_REAL" -L "$MI" new-window -d -P -F '#{pane_id}' -t t: 'exec -a claude sleep 300')
mih() {                       # <pane> <verb> <payload>: one hook of that pane
    feed "$3" env HOME="$MIDIR" XDG_STATE_HOME="$MIDIR/state" CLAUDE_CONFIG_DIR="$MIDIR/claude" \
        TMUX="$SOCKDIR/$MI,0,0" TMUX_PANE="$1" "$DIR/scripts/agent-state" $2 >/dev/null 2>&1; }
mileft() {                    # <pane> <age>: a turn of it ended <age> seconds ago with the old shell left
    mih "$1" session '{"hook_event_name":"UserPromptSubmit","prompt":"go"}'
    "$TMUX_REAL" -L "$MI" set -p -t "$1" @cockpit_behind "shell $(($(date +%s) - 72000)) b1 "
    mih "$1" sub-reconcile '{"hook_event_name":"Stop","stop_hook_active":false,"background_tasks":[{"id":"b1","type":"shell","description":"server"}]}'
    miturn "$1" "- $(($(date +%s) - $2))"; }
miturn() { "$TMUX_REAL" -L "$MI" set -p -t "$1" @cockpit_turn "$2"; mih "$1" "recount $1" ''; }
# the one warning about tmux 3.8 would cover the tabs 15 seconds after the terminal came
"$TMUX_REAL" -L "$MI" set -g @cockpit_tmux_warned 1
MIB=$("$TMUX_REAL" -L "$MI" new-window -d -P -F '#{pane_id}' -t t: "exec $(tq "$COCKPIT_TUI_BIN") board")
midrawn() {                   # <word>: the circle of the first tab row that has it as the agent's name, else that whole row,
    local row who="left-$1"   # then those of the border of agent <min> and of its row on the board
    "$TMUX_REAL" -L "$MI" set -p -t "${MIP[1]}" @cockpit_role "$who"
    [ "$min" = 1 ] || { who="late-$1"; "$TMUX_REAL" -L "$MI" set -p -t "${MIP[min]}" @cockpit_role "$who"; }
    until_cap "$MO" o "*left-$1*"
    row=$("$TMUX_REAL" -L "$MO" capture-pane -p -t o | tail -1)
    case $row in
        *"left-$1"*[●◑○]*) migot+=$(grep -o '[●◑○]' <<< "$row" | tr -d '\n') ;;
        *) migot+="[$row]" ;;
    esac
    migot+=$("$TMUX_REAL" -L "$MI" display-message -p -t "${MIP[min]}" '#{E:@cockpit_s_since_pane}')
    until_cap "$MI" "$MIB" "*[●◑○] $who *"
    migot+="$("$TMUX_REAL" -L "$MI" capture-pane -p -t "$MIB" | grep -o "[●◑○] $who " | head -1 | cut -d' ' -f1) "; }
for min in 1 2; do
    [ "$min" = 1 ] || { MIP[2]=$("$TMUX_REAL" -L "$MI" split-window -d -P -F '#{pane_id}' -t "${MIP[1]}" 'exec -a claude sleep 300')
        mileft "${MIP[1]}" 5; }
    until_out claude "$TMUX_REAL" -L "$MI" display-message -p -t "${MIP[min]}" '#{pane_current_command}' >/dev/null
    migot=''
    for mistep in 0 10740 10800 17940 18000; do
        mileft "${MIP[min]}" "$mistep"
        midrawn "$mistep"
    done
    # its subagent ends, so nothing is left
    "$TMUX_REAL" -L "$MI" set -p -t "${MIP[min]}" @cockpit_behind "agent $(date +%s) a1 " \; \
        set -p -t "${MIP[min]}" @cockpit_turn "1 $(($(date +%s) - 18000))"
    mih "${MIP[min]}" sub-stop '{"hook_event_name":"SubagentStop","agent_id":"a1","agent_type":"x"}'
    midrawn none
    # an end that nobody saw: the newest of what runs counts
    "$TMUX_REAL" -L "$MI" set -p -t "${MIP[min]}" @cockpit_behind "shell 1 b1 |shell $(($(date +%s) - 10800)) b2 "
    miturn "${MIP[min]}" '1 -'
    midrawn unseen
    # 6 hours after the turn a job with no start changes nothing, and a teammate that the person wakes then has only just begun
    "$TMUX_REAL" -L "$MI" set -p -t "${MIP[min]}" @cockpit_behind "shell 1 b1 |monitor - m1 The log"
    miturn "${MIP[min]}" "1 $(($(date +%s) - 21600))"
    midrawn nostart
    mih "${MIP[min]}" sub-start '{"hook_event_name":"SubagentStart","agent_id":"scout","agent_type":"x"}'
    midrawn woken
    # 6 hours later that one still works, and a command that it starts in the background has only just begun
    "$TMUX_REAL" -L "$MI" set -p -t "${MIP[min]}" @cockpit_behind "shell 1 b1 |teammate 2 scout x"
    miturn "${MIP[min]}" "1 $(($(date +%s) - 21600))"
    midrawn works
    mih "${MIP[min]}" post-tool '{"hook_event_name":"PostToolUse","agent_id":"scout","agent_type":"x","tool_name":"Bash","tool_response":{"backgroundTaskId":"b3"}}'
    midrawn starts
    is "a circle is half 3 hours after the turn and empty after 5, in the tab, the border and on the board, agents in the window: $min" \
        '●●● ●●● ◑◑◑ ◑◑◑ ○○○ ○○○ ◑◑◑ ○○○ ●●● ○○○ ●●● ' "$migot"
done
# The first of the two asks, and then moves into a window that stays as its own does.
TMUX="$SOCKDIR/$MI,0,0" TMUX_PANE="${MIP[1]}" "$COCKPIT_TUI_BIN" state needs-input "${MIP[1]}" >/dev/null 2>&1
mimove() { "$TMUX_REAL" -L "$MI" display-message -p -t "${MIP[2]}" "$1,#{@cockpit_win_state}"; "$TMUX_REAL" -L "$MI" display-message -p -t 't:^' '#{@cockpit_win_state}'; }
until_out 'needs-input*' "$TMUX_REAL" -L "$MI" display-message -p -t "${MIP[2]}" '#{@cockpit_win_state}' >/dev/null
miasked=$(mimove asked); "$TMUX_REAL" -L "$MI" join-pane -d -s "${MIP[1]}" -t 't:^'
until_out $'moved,behind\nneeds-input' mimove moved >/dev/null
is "an agent that waits for you takes its sign along into another window" \
    $'asked,needs-input\n/moved,behind\nneeds-input' "$miasked"$'\n'"/$(mimove moved)"
"$TMUX_REAL" -L "$MI" kill-pane -t "${MIP[1]}" \; kill-window -t "${MIP[2]}" >/dev/null 2>&1; "$TMUX_REAL" -L "$MI" kill-pane -t "$MIB" >/dev/null 2>&1; unset -f mih mileft miturn midrawn mimove
# #3101: tabs of a width that the tab budget knows nothing of, so tmux cuts the row before the last
# one. The sign at the cut says that an agent waits past it, or that one failed.
"$TMUX_REAL" -L "$MI" set -g window-status-format ' #I a tab of any width at all ' >/dev/null 2>&1
for _ in 1 2 3 4; do "$TMUX_REAL" -L "$MI" new-window -d -t t: 'exec sleep 300' >/dev/null 2>&1; done
"$TMUX_REAL" -L "$MI" select-window -t 't:^' \; set -w -t 't:$' @cockpit_win_state needs-input >/dev/null 2>&1
until_cap "$MO" o '*!>*'; miwait=$?
"$TMUX_REAL" -L "$MI" set -w -t 't:$' @cockpit_win_state error >/dev/null 2>&1
until_cap "$MO" o '*✕>*'
is "#3101: where tmux cuts the tab row, its sign says that an agent past it waits, or failed" "0|0" "$miwait|$?"
"$TMUX_REAL" -L "$MO" kill-server >/dev/null 2>&1; "$TMUX_REAL" -L "$MI" kill-server >/dev/null 2>&1
fi
echo "== agent-state: a Stop whose payload never ends is done at the read's 10 s bound (#310) =="
# The main turn ends while background subagents work ("Waiting for 3 background agents to
# finish"). Claude Code wakes the session when each reports back, so that Stop is a pause:
# its payload's background_tasks lists them. The hook payloads below are the ones Claude Code
# pipes in, on a private server, with HOME and CLAUDE_CONFIG_DIR away from the owner's.
if need_tmux "background subagents"; then :; else
BG="cockpit-bg-$$"; SOCKS="$SOCKS $BG"
BGCFG="$(mktmpd)/claude"
bg_real=$(getent passwd "$(id -u)" 2>/dev/null | cut -d: -f6)
[ -n "$bg_real" ] || bg_real=$(eval "printf '%s' ~$(id -un)")
bg_iso=ok
case "$HOME/" in "$bg_real/"|"$bg_real/.claude/"*) bg_iso="HOME=$HOME" ;; esac
case "$BGCFG/" in "$bg_real/.claude/"*) bg_iso="CLAUDE_CONFIG_DIR=$BGCFG" ;; esac
[ -n "$bg_real" ] && [ -n "$HOME" ] || bg_iso="no home to compare"
if [ "$bg_iso" != ok ]; then skip_ "background subagents: the rest, not isolated"; else
"$TMUX_REAL" -L "$BG" -f /dev/null new-session -d -s t -x 80 -y 24 -c "$(mktmpd)" \
    'exec -a claude sleep 300' >/dev/null 2>&1
"$TMUX_REAL" -L "$BG" set -g @cockpit_agents_glob '|claude|' >/dev/null 2>&1
BGP=$("$TMUX_REAL" -L "$BG" list-panes -t t -F '#{pane_id}')
bgst() {                      # <verb> <payload>: one hook, its payload on stdin
    feed "$2"$'\n' env HOME="$HOME" CLAUDE_CONFIG_DIR="$BGCFG" TMUX="$SOCKDIR/$BG,0,0" \
        TMUX_PANE="$BGP" "$DIR/scripts/agent-state" "$1" >/dev/null 2>&1; }
bgo() { "$TMUX_REAL" -L "$BG" display-message -p -t "$BGP" "#{$1}"; }
BGU='{"session_id":"s1","hook_event_name":"UserPromptSubmit","prompt":"go"}'

# The pane is an agent only once it reads claude: a hook before that sets no window sum (#721).
until_out claude "$TMUX_REAL" -L "$BG" display-message -p -t "$BGP" '#{pane_current_command}' \
    >/dev/null
BGF="$(mktmpd)/hold"; mkfifo "$BGF"
# A writer that never finishes, 8 KB every 0.2 s and no newline, is cut at the Stop read's 10 s,
# and the Stop is done. Polled for 15 s.
# The fifo stays open on fd 3 for the whole loop, so a line written while the feeder is
# blocked in a write waits there instead of being dropped (#805). A failed write ends it:
# with SIGPIPE ignored, as on GitHub's runners, a reader that is gone is only an error.
# The opening brace is printf's octal 173: a top-level function's braces must balance, as
# tests/only.sh ends one where they do, and a lone one would carry the rest of run.sh with it.
bgfeed() {                    # <fifo>: 8 KB every 0.2 s, no newline, until a line on <fifo>
    printf '\173"last_assistant_message":"'
    { while ! read -r -t 0.2 -u 3 _; do printf '%08192d' 0 || break; done; } 3<> "$1"
}
bgst session "$BGU"
{ bgfeed "$BGF" 2>/dev/null \
    | TMUX="$SOCKDIR/$BG,0,0" TMUX_PANE="$BGP" "$DIR/scripts/agent-state" sub-reconcile \
    >/dev/null 2>&1; } &   # pipe kept: a writer that drips until told
bghold=$!
POLLS=150 until_out done bgo @panestate
is "a writer that never finishes is done within its bound" done "$(bgo @panestate)"
printf 'x\n' 1<> "$BGF"; wait "$bghold"
unset -f bgfeed
"$TMUX_REAL" -L "$BG" kill-server >/dev/null 2>&1
fi
fi
echo "== agent-state: recorded hook payloads walk the state by event table (#1566) =="
# One payload per file in tests/fixtures/hook-payloads, recorded from Claude Code 2.1.332 on a
# private server (#1562), with the home and project paths replaced. Each is fed here as Claude
# Code pipes it. A table row is one hook: its payload, the agent-state verb that
# examples/claude-hooks.json runs for it, and the state it leaves from idle, running,
# needs-input, error and done. A Stop that lists a shell, a monitor or a subagent leaves the pane
# behind (#1561), and the idle prompt that follows it 60 s later leaves it as it is.
# stop-watched-page is recorded from 2.1.358, its link replaced. pre-tool-of-subagent and those of a teammate and a subagent are made after recorded ones and transcripts.
if need_tmux "recorded hook payloads"; then :; else
SX="cockpit-sx-$$"; SOCKS="$SOCKS $SX"
SXH=$(mktmpd); SXF="$DIR/tests/fixtures/hook-payloads"
"$TMUX_REAL" -L "$SX" -f /dev/null new-session -d -s t -x 80 -y 24 -c "$SXH" \
    'exec -a claude sleep 300' >/dev/null 2>&1
"$TMUX_REAL" -L "$SX" set -g @cockpit_agents_glob '|claude|' \; set -g @cockpit_plugin_ask off >/dev/null 2>&1
SXP=$("$TMUX_REAL" -L "$SX" list-panes -t t -F '#{pane_id}')
until_out claude "$TMUX_REAL" -L "$SX" display-message -p -t "$SXP" '#{pane_current_command}' \
    >/dev/null
sxh() {                       # <verb>...: one hook from its pane, its payload on stdin
    HOME="$SXH" CLAUDE_CONFIG_DIR="$SXH/claude" XDG_STATE_HOME="$SXH/state" \
        TMUX="$SOCKDIR/$SX,0,0" TMUX_PANE="$SXP" "$DIR/scripts/agent-state" "$@" >/dev/null 2>&1; }
sxs() {                       # the pane's state, idle when it has none
    local s; s=$("$TMUX_REAL" -L "$SX" display-message -p -t "$SXP" '#{@panestate}')
    printf %s "${s:-idle}"; }
sxl() {                       # the open ask it shows and how many there are, none with no text
    "$TMUX_REAL" -L "$SX" display-message -p -t "$SXP" \
        '#{?#{@panestate_msg}#{@panestate_ask},#{@panestate_msg} #{n:#{s~[|]*[^|]+[|]*~x~:@panestate_ask}},none}'; }
# The recorded run of one background shell, in the order its hooks fired: the turn ends with
# the shell running, the idle prompt comes 60 s later, and the shell's end wakes the session
# with a UserPromptSubmit. Then a page that Claude Code watches is no work, and a subagent's call
# after the turn lifts no pane to running. Then an idle teammate, which Claude Code lists for the life of its
# team, holds no pane, and neither does a subagent that ended beside it or a teammate whose turn failed. Esc ends the agent the turn waits for and
# leaves a shell running. Then two asks at once (#3477), a question and a subagent's Write, from a run of 2.1.358: only the
# last one that ends takes the wait away, not another Write of that agent that needed no yes, also when it was refused, killed with its agent, or Esc ended it ahead of its batch.
# The notice that comes 6 s after an ask changes neither the name nor the count. A TaskStop ends the agent and its ask at once.
# Then whose ask is over with the turn: only the main thread's. One of an agent that another agent started, or that the turn waits
# for, which nothing tells apart, waits for a word of its own or a prompt typed in the terminal. Another session's message is none,
# and with cockpit's mod loaded only the mod's word says so. The asks-child payloads and asks-agent-killed are the real ones with another id.
sxh session < "$SXF/session-start.json"; sxn=0
while read -r sxv sxf sxw sxa <&3; do
    sxn=$((sxn + 1))
    case $sxv in
        interrupted|input-ended|typed) sxh request "$sxv" "$SXP" < /dev/null ;;    # as cockpit's mod sends them
        mod) sxi=$("$TMUX_REAL" -L "$SX" display-message -p -t "$SXP" '#{pane_pid}'); sxi=$sxi:$(pid_start "$sxi")
            "$TMUX_REAL" -L "$SX" set -p -t "$SXP" @cockpit_claude_pid "$sxi" \; set -p -t "$SXP" @cockpit_mail "$sxi open" ;;
        *) sxh "$sxv" < "$SXF/$sxf.json" ;;
    esac
    is "the background shell run, step $sxn $sxf" "$sxw $sxa" "$(sxs) $([ -z "$sxa" ] || sxl)"
done 3<<'EOT'
session user-prompt running
pre-tool pre-tool-bash-background running
post-tool post-tool-bash-background running
sub-reconcile stop-shell-running behind
notify notify-idle behind
session wake-shell-finished running
sub-reconcile stop-empty done
notify notify-idle done
session user-prompt running
sub-reconcile stop-watched-page done
session user-prompt running
sub-reconcile stop-subagent-running behind
pre-tool pre-tool-of-subagent behind
session user-prompt running
sub-start teammate-start running
post-tool teammate-spawned running
sub-stop teammate-stop running
sub-start subagent-start running
post-tool subagent-launched running
sub-reconcile stop-teammate-and-subagent behind
sub-stop subagent-stop behind
session wake-shell-finished running
sub-reconcile stop-teammate-listed done
session user-prompt running
sub-start teammate-start running
sub-reconcile stop-teammate-listed behind
sub-stop teammate-stop done
session user-prompt running
sub-start teammate-start running
sub-reconcile stop-teammate-listed behind
error teammate-failed done
sub-reconcile stop-teammate-listed done
sub-idle teammate-idle running
sub-reconcile stop-teammate-listed done
session user-prompt running
sub-start subagent-start running
interrupted - idle
session user-prompt running
sub-reconcile stop-teammate-listed done
session user-prompt running
post-tool post-tool-bash-background running
interrupted - behind
interrupted - behind
session session-start idle
session user-prompt running
sub-start asks-agent-start running
post-tool asks-agent-launched running
needs-input asks-agent-write needs-input Write 1
pre-tool pre-tool-bash-background needs-input Write 1
needs-input asks-question needs-input Write 2
notify asks-notice needs-input Write 2
post-tool asks-question-answered needs-input Write 1
tool-batch asks-question-batch needs-input Write 1
notify asks-notice needs-input Write 1
sub-reconcile asks-stop-agent-runs needs-input Write 1
session wake-shell-finished needs-input Write 1
interrupted - needs-input Write 1
pre-tool asks-agent-pre-tool needs-input Write 1
post-tool asks-agent-wrote-other needs-input Write 1
post-tool asks-agent-wrote behind none
tool-batch asks-agent-batch behind none
session user-prompt running
sub-start asks-agent-start running
post-tool asks-agent-launched running
needs-input asks-agent-write needs-input Write 1
post-tool asks-agent-killed running none
interrupted - idle
session user-prompt running
needs-input asks-question needs-input AskUserQuestion 1
needs-input asks-agent-write needs-input AskUserQuestion 2
tool-batch asks-agent-batch needs-input AskUserQuestion 1
post-tool asks-question-answered running none
needs-input asks-agent-write needs-input Write 1
needs-input asks-question needs-input Write 2
sub-stop asks-agent-stop needs-input AskUserQuestion 1
tool-batch asks-question-batch running none
input-ended - idle
session user-prompt running
needs-input asks-question needs-input AskUserQuestion 1
input-ended - idle
tool-batch asks-question-batch idle
session user-prompt running
sub-start asks-agent-start running
post-tool asks-agent-launched running
needs-input asks-agent-write needs-input Write 1
session wake-shell-finished needs-input Write 1
sub-reconcile asks-stop-agent-gone done none
session user-prompt running
needs-input asks-question needs-input AskUserQuestion 1
session wake-shell-finished needs-input AskUserQuestion 1
sub-reconcile stop-empty done none
session user-prompt running
sub-start asks-agent-start running
post-tool asks-agent-launched running
needs-input asks-question needs-input AskUserQuestion 1
needs-input asks-agent-write needs-input AskUserQuestion 2
tool-batch asks-question-batch needs-input Write 1
input-ended - needs-input Write 1
post-tool asks-agent-wrote behind none
sub-start asks-child-start behind
needs-input asks-child-write needs-input Write 1
session wake-shell-finished needs-input Write 1
sub-reconcile asks-stop-agent-runs needs-input Write 1
sub-reconcile asks-stop-agent-gone needs-input Write 1
tool-batch asks-child-batch done none
session user-prompt running
sub-start asks-agent-start running
post-tool asks-agent-launched running
sub-start asks-child-start running
post-tool asks-child-launched running
needs-input asks-child-write needs-input Write 1
interrupted - needs-input Write 1
sub-reconcile asks-stop-agent-runs needs-input Write 1
session user-prompt running none
sub-reconcile stop-empty done
session user-prompt running
post-tool post-tool-bash-background running
sub-start asks-child-start running
needs-input asks-child-write needs-input Write 1
input-ended - needs-input Write 1
sub-reconcile stop-empty needs-input Write 1
session wake-session-message needs-input Write 1
typed - running none
sub-reconcile stop-empty done
session user-prompt running
sub-start asks-child-start running
needs-input asks-question needs-input AskUserQuestion 1
needs-input asks-child-write needs-input AskUserQuestion 2
session wake-session-message needs-input AskUserQuestion 2
mod - needs-input AskUserQuestion 2
session user-prompt needs-input Write 1
sub-reconcile stop-empty needs-input Write 1
typed - done none
EOT
is "...and the session's log has the agent that a TaskStop ended as killed" "kill a133dfa393fba47be" \
    "$(cut -f2,3 "$SXH"/state/tmux-cockpit/subs/08313dd0-*.log 2>/dev/null | grep kill | tr '\t' ' ')"
# A pane says quiet by the transcript of its own claude, and by none once that claude ended and a job is in front.
mkdir -p "$SXH/claude/projects/-p"; SXT="$SXH/claude/projects/-p/s.jsonl"
echo '{"type":"user","timestamp":"2026-01-01T00:00:00.000Z"}' > "$SXT"
sxq() {                       # one tick of the poller, then the pane's quiet mark
    HOME="$SXH" CLAUDE_CONFIG_DIR="$SXH/claude" XDG_STATE_HOME="$SXH/state" TMUX="$SOCKDIR/$SX,0,0" \
        timeout 20 "$COCKPIT_TUI_BIN" poll --once </dev/null >/dev/null 2>&1
    "$TMUX_REAL" -L "$SX" display-message -p -t "$SXP" '#{@panestate}|#{@cockpit_quiet}'; }
sxi=$("$TMUX_REAL" -L "$SX" display-message -p -t "$SXP" '#{pane_pid}')
"$TMUX_REAL" -L "$SX" set -p -t "$SXP" @panestate running \; set -p -t "$SXP" @cockpit_transcript "$SXT" \; \
    set -p -t "$SXP" @cockpit_cfg "$SXH/claude" \; set -pu -t "$SXP" @cockpit_turn \; \
    set -p -t "$SXP" @cockpit_claude_pid "$sxi:$(pid_start "$sxi")"
is "a claude with nothing new in its transcript reads quiet" "running|1767225600" "$(sxq)"
sxh sub-end < "$SXF/session-end.json"
"$TMUX_REAL" -L "$SX" set -p -t "$SXP" @panestate running \; set -p -t "$SXP" @cockpit_transcript "$SXT" \; \
    set -p -t "$SXP" @cockpit_job j1
is "a job in front of an ended claude is not quiet by the old transcript" "running|" "$(sxq)"
"$TMUX_REAL" -L "$SX" kill-server >/dev/null 2>&1
unset -f sxh sxs sxl sxq
fi


echo "== needs-input outranks done =="
if need_tmux "needs-input outranks done"; then :; else
# A blocked turn still ends, so Stop fires with the permission prompt still up.
# Letting that write "done" turned a red "answer me" into a green "finished".
tmux set -p -t "$PANE" @panestate needs-input >/dev/null 2>&1
st request done "$PANE";     is "Stop cannot demote a blocked pane"  "needs-input" "$(sv)"
st request off "$PANE"

fi
echo "== a review delivery cut on the older review's queue mark delivers once, never handed over twice (#2774) =="
# deliver's paste arm unset a queued review's option with no -q, in the body of an if, then deleted
# its buffer: a cut on the option's name (3.8 cmd-set-option.c:252) dropped the delete, so the next
# Stop handed the older review over after the newer one was pasted. Its check read the buffers and
# the option in one call, each row cut on its own (cmd-list-buffers.c), so a cut row could hide a
# staged buffer and the delivery said pasted with nothing pasted, or hide the queued buffer and the
# option went with the buffer left. A cut turns what it lands on into "" and leaves the rest of
# the text (tmux 3.8 format.c:4750, 6717), so the stub makes each cut itself, in the one if-shell
# that tests the pane and runs an arm. The next Stop's hand-over runs after it, so a delivery
# handed over twice shows.
# The pane runs cat, so what is pasted lands in a file.
if need_tmux "review delivery cut"; then :; else
DQ="cockpit-delivcut-$$"; SOCKS="$SOCKS $DQ"; DQD=$(mktmpd); mkdir -p "$DQD/bin" "$DQD/w" "$DQD/state"
dqt() { "$TMUX_REAL" -L "$DQ" "$@" 2>/dev/null; }
: > "$DQD/got"
dqt -f /dev/null new-session -d -s t -x 120 -y 40 -c "$DQD/w" "exec -a claude cat >> $(tq "$DQD/got")"
DQP=$(dqt display -p -t t: '#{pane_id}'); DQQ="cockpit-review-${DQP#%}"
dqt set -g @cockpit_agents_glob '|claude|'
until_out claude dqt display -p -t "$DQP" '#{pane_current_command}' >/dev/null
# Each message the delivery shows (dmsg: display-message, -l right before its text) is kept in
# said, as the #1322 block's stub keeps it.
cat > "$DQD/bin/tmux" <<DQSHIM
#!/bin/sh
[ "\$1" = display-message ] && case " \$* " in *" -l "*)
    for a; do l=\$a; done; printf '%s\n' "\$l" >> "$DQD/said" ;; esac
# A file names the cut the next if-shell takes, and goes. name: the paste arm's first unset of the
# queue mark loses the option's name. old: the same, in an arm that unsets the mark once with no
# -q, as before #2774. word: the test loses its last state and all after it. test: it loses all.
# lent: the test that asks whose state the pane holds, before the paste or in its arm, loses that
# and all after it.
if [ "\$1" = if-shell ] && [ -e "$DQD/cut" ]; then
    t=\$5 p=\$6; u='set-option -pqu -t [^ ]*' m=@cockpit_review_queued
    case \$(cat "$DQD/cut") in
        name) p=\$(printf '%s' "\$p" | sed "s/\(\$u\) \$m/\1 ''/") ;;
        old) p=\$(printf '%s' "\$p" | sed "s/\$u \$m ; \$u \$m/set-option -pu -t $DQP ''/") ;;
        word) t=\$(printf '%s' "\$t" | sed 's/,needs-input}/,}/; s/#{pid}//') ;;
        test) t= ;;
        lent) q='/#{!:#{E:@cockpit_lent}}/{s//0/; s/#{pid}//;}'
            t=\$(printf '%s' "\$t" | sed "\$q") p=\$(printf '%s' "\$p" | sed "\$q") ;;
    esac
    rm -f "$DQD/cut"; set -- "\$1" "\$2" "\$3" "\$4" "\$t" "\$p" "\$7"
fi
# While a blank file is there, each check read's o: line keeps its end and loses what it
# expands, the other answer a cut may give.
if [ -e "$DQD/blank" ] && [ "\$1 \$2" = "-u list-buffers" ]; then
    u=\$(printf '\037')
    "$TMUX_REAL" -L "$DQ" "\$@" | sed "s/^o:[^\$u]*\$u/o:\$u/"; exit
fi
exec "$TMUX_REAL" -L "$DQ" "\$@"
DQSHIM
chmod +x "$DQD/bin/tmux"
printf '%s\n' '{"hook_event_name":"Stop","stop_hook_active":false,"background_tasks":[]}' \
    > "$DQD/stop.json"
dqreset() {                   # <@panestate> <tag>: the pane with an older review queued, no mark
    local b a=(set -p -t "$DQP" @panestate "$1" \; set -pu -t "$DQP" @cockpit_review
        \; set-buffer -b "$DQQ" "DQOLD-$2-Z" \; set -p -t "$DQP" @cockpit_review_queued "$DQQ")
    for b in $(dqt list-buffers -F '#{buffer_name}'); do
        case $b in "$DQQ"-*) a+=(\; delete-buffer -b "$b") ;; esac
    done
    dqt "${a[@]}"
}
dqgo() {                      # <tag>: one delivery of a review holding DQ-<tag>-Z
    printf '## src.go:1 (+)\n> foo\nDQ-%s-Z\nend\n' "$1" > "$DQD/store"
    : > "$DQD/said"
    env -u TMUX_PANE TMUX="$SOCKDIR/$DQ,0,0" PATH="$DQD/bin:$PATH" timeout 30 \
        "$DIR/scripts/tmux-review" --deliver dq-client "$DQP" "$DQD/store" </dev/null >/dev/null 2>&1
    dqrc=$?
}
# <tag>: what the delivery left and what the next Stop hands over. DQK: pasted, queued, cannot
# (a check that cannot tell) or refused. DQKEPT: the queued option and whether its buffer holds
# this review. DQV: empty, or the first thing wrong. Exit 0 delivers once, by the paste or the
# Stop; nothing delivers twice; the mark and the buffer go together; no staged buffer stays.
dqjudge() {
    local t=$1 said got=0 opt has staged out new old src i
    said=$(cat "$DQD/said")
    case $said in
        *'the review may be there'*) DQK=cannot ;;
        *'review not sent'*) DQK=refused ;;
        *'review pasted into'*) DQK=pasted ;;
        *'review queued for'*) DQK=queued ;;
        *) DQK="none [$said]" ;;
    esac
    # A paste reaches cat through the pane's tty: waited for when one was said
    for i in $(seq 1 20); do
        got=$(grep -cxF "DQ-$t-Z" "$DQD/got")
        [ "$DQK" = pasted ] && [ "$got" = 0 ] || break
        sleep 0.1
    done
    opt=$(dqt show-options -pqv -t "$DQP" @cockpit_review_queued)
    has=$(dqt list-buffers -F '#{buffer_name}' | grep -cxF "$DQQ")
    staged=$(dqt list-buffers -F '#{buffer_name}' | grep -c "^$DQQ-")
    env -u CLAUDE_CODE_SUBPROCESS_ENV_SCRUB -u CLAUDE_CONFIG_DIR TMUX="$SOCKDIR/$DQ,0,0" \
        TMUX_PANE="$DQP" PATH="$DQD/bin:$PATH" XDG_STATE_HOME="$DQD/state" timeout 30 \
        "$DIR/scripts/agent-state" sub-reconcile < "$DQD/stop.json" > "$DQD/out" 2>/dev/null
    src=$?
    out=$(cat "$DQD/out")
    new=0 old=0
    case $out in *"DQ-$t-Z"*) new=1 ;; esac
    case $out in *"DQOLD-$t-Z"*) old=1 ;; esac
    if [ "$dqrc" = 124 ] || [ "$src" = 124 ]; then DQV="timed out (delivery $dqrc, Stop $src)"
    elif [ "$DQK" = pasted ] && [ "$got" != 1 ]; then DQV="pasted said, $got pastes landed"
    elif { [ "$DQK" = pasted ] || [ "$DQK" = queued ]; } && [ "$dqrc" != 0 ]; then
        DQV="$DQK said, exit $dqrc"
    elif { [ "$DQK" = cannot ] || [ "$DQK" = refused ]; } && [ "$dqrc" != 1 ]; then
        DQV="$DQK said, exit $dqrc"
    elif [ "$DQK" = refused ] && [ "$got" != 0 ]; then DQV="refused with the paste landed"
    elif [ "$dqrc" = 0 ] && [ $((got + new)) != 1 ]; then DQV="exit 0, delivered $((got + new)) times"
    elif [ $((got + new + old)) -gt 1 ]; then
        DQV="handed over twice: $got pasted, $new new and $old older handed over"
    elif [ -z "$opt" ] && [ "$has" != 0 ]; then DQV="the mark unset with the buffer left"
    elif [ -n "$opt" ] && [ "$has" = 0 ]; then DQV="the mark [$opt] with no buffer"
    elif [ "$staged" != 0 ]; then DQV="$staged staged buffers left"
    else DQV=""; fi
    case $DQK in none*) DQV="exit $dqrc, $DQK" ;; esac
}
# <@panestate> <tag> [cut]: dqstep is one delivery and the next Stop through cqstep, from dqreset
# <@panestate> <tag>, so a run whose Stop says tmux did not answer in 2 s is made again from the
# reset (#2755): the hook gives up at 2 s and tmux may still run the call, so the queued review may
# go to no one. dqjudge reads the run's tag. A run made again has r and cqstep's CQRUN after its
# tag, so a paste of an earlier run is not counted as its own. dqsrun puts what the delivery and
# the Stop said in inv, where cqstep reads it: the Stop's fault is hook_fault's display-message,
# which the stub keeps in said. After three such runs cqstep's words are in DQV.
dqsreset() { DQT=$2; [ "$CQRUN" = 1 ] || DQT=$2r$CQRUN; dqreset "$1" "$DQT"; }
dqsrun() {                    # <cut>, or none
    [ "$1" = none ] || echo "$1" > "$DQD/cut"
    dqgo "$DQT"; rm -f "$DQD/cut"; dqjudge "$DQT"; cat "$DQD/said" >> "$DQD/inv"
}
dqstep() {
    cqstep dqsreset "$DQD/inv" dqsrun "${3:-none}" '' "$1" "$2" > "$DQD/step" ||
        DQV=$(cat "$DQD/step")
}
dqstep done u
is "an uncut delivery into an idle agent pane pastes the review once and drops the older one" \
    "pasted|" "$DQK|$DQV"
dqstep running v
is "an uncut delivery into a busy agent pane queues the review, and the Stop hands it over once" \
    "queued|" "$DQK|$DQV"
# A cut may keep the o: line's end and drop the mark it expands, at every check read of a
# delivery into a busy pane. Only an unset mark reads n, so the delivery says it cannot tell,
# exits 1 and keeps the queued review, its mark and its buffer, for the Stop to hand over once.
: > "$DQD/blank"; dqreset running xo; dqgo xo; rm -f "$DQD/blank"
dqkept="$(dqt show-options -pqv -t "$DQP" @cockpit_review_queued)|$(dqt show-buffer -b "$DQQ" |
    grep -cxF DQ-xo-Z)"
dqjudge xo
is "#2774: a check whose o: answer keeps its end but loses the mark at each read says it cannot tell, exits 1 and keeps the queued review" \
    "cannot|1|$DQQ|1|" "$DQK|$dqrc|$dqkept|$DQV"
# The control: the same cut on the arm as it was before #2774 hands the older review over twice.
dqstep done co old
case $DQV in *'handed over twice'*) DQV=twice ;; esac
is "#2774: control: a cut name in an arm with one plain unset hands the older review over twice" \
    "twice" "$DQV"
dqstep done cn name
is "#2774: a delivery into an idle agent pane cut on the older review's queue mark delivers once, never handed over twice" \
    "pasted|" "$DQK|$DQV"
dqstep done cl lent
is "#2774: a delivery cut on whose state the pane holds drops the older review too, never handed over twice" \
    "pasted|" "$DQK|$DQV"
dqstep needs-input cw word; dqw="$DQK|$DQV"
dqstep done ct test
is "#2948: a cut in the test never pastes into a pane that waits for an answer, nor queues for an idle one" \
    "queued||pasted|" "$dqw|$DQK|$DQV"
dqt kill-server
fi

echo "== worktree-create: EnterWorktree lands under ~/.cache/cockpit-wt/<name>, on a branch of that name =="
# issue #3: an agent that works on a branch has to LIVE in that worktree, or
# every cockpit read (review, ◆, fleet, status line) describes the wrong tree.
# The WorktreeCreate hook replaces claude's own .claude/worktrees/ placement;
# claude reads the last stdout line as the path, so anything else goes to stderr.
WCREPO=$(mktmpd); WCCACHE=$(mktmpd)
( cd "$WCREPO" || exit
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
  git init -q -b main .; printf 'a\n' > f; git add -A; git commit -q -m init
  git branch old ) >/dev/null 2>&1
wc_run() { ( cd "$WCREPO" && feed "$1" \
        env XDG_CACHE_HOME="$WCCACHE" "$DIR/scripts/worktree-create" 2>"$WCCACHE/err" )
}
is "an existing branch is checked out, not recreated" "old" \
   "$(wc_run '{"name": "old", "cwd": "'"$WCREPO"'"}' >/dev/null; \
       git -C "$WCCACHE/cockpit-wt/old" branch --show-current 2>/dev/null)"
# The cache is one namespace for every repo on the machine: another repo asking for old gets no
# hand-over of this repo's tree and its work.
WCREPO2=$(mktmpd); ( cd "$WCREPO2" && git init -q -b main . ) >/dev/null 2>&1
is "another repo asking for a taken name is refused, and told why" "1|not a worktree of this repo" \
   "$(cd "$WCREPO2" && feed '{"name":"old"}' \
       env XDG_CACHE_HOME="$WCCACHE" "$DIR/scripts/worktree-create" >/dev/null 2>"$WCCACHE/err2"
       printf '%s|' "$?"; grep -o 'not a worktree of this repo' "$WCCACHE/err2")"
# WorktreeRemove fires when claude means to remove (a subagent finished, the
# human chose remove on exit). Mirror its own rule for git-made trees: a clean
# tree and a merged branch go, anything with work in it stays.
wr_run() { ( cd "$WCREPO" &&
        feed "$(printf '{"session_id":"s","hook_event_name":"WorktreeRemove","worktree_path":"%s"}' "$1")" \
        env XDG_CACHE_HOME="$WCCACHE" "$DIR/scripts/worktree-remove" 2>"$WCCACHE/rerr" )
}
printf 'edit\n' >> "$WCCACHE/cockpit-wt/old/f"
wr_run "$WCCACHE/cockpit-wt/old"
[ -d "$WCCACHE/cockpit-wt/old" ] && ok "a dirty tree is kept" ||
    bad "a dirty tree is kept" "kept" "removed"
# An untracked file is work too, even in a repo that set status.showUntrackedFiles=no, a git
# setting that hides it from git's own clean check in worktree remove.
wc_run '{"session_id":"s","cwd":"'"$WCREPO"'","hook_event_name":"WorktreeCreate","name":"feat-x"}' >/dev/null
git -C "$WCREPO" config status.showUntrackedFiles no
printf 'new\n' > "$WCCACHE/cockpit-wt/feat-x/new"
wr_run "$WCCACHE/cockpit-wt/feat-x"
is "a tree holding only an untracked file is kept, file and all, whatever git's settings say" \
    "kept|new|untracked" \
    "$([ -d "$WCCACHE/cockpit-wt/feat-x" ] && echo kept)|$(cat "$WCCACHE/cockpit-wt/feat-x/new" \
        2>/dev/null)|$(grep -o untracked "$WCCACHE/rerr" | head -n 1)"
git -C "$WCREPO" config --unset status.showUntrackedFiles
git -C "$WCCACHE/cockpit-wt/old" -c user.name=t -c user.email=t@e commit -qam wip
wr_run "$WCCACHE/cockpit-wt/old"
is "a clean tree whose branch has unmerged commits keeps the branch" "old" \
    "$(git -C "$WCREPO" branch --list old | tr -d '*+ ')"
wr_run "$WCREPO"
[ -d "$WCREPO/.git" ] && ok "the main checkout is never removed" ||
    bad "the main checkout is never removed" "kept" "removed"
git -C "$WCREPO" worktree prune >/dev/null 2>&1

# A cockpit-tui that answers a pick with PICK_KEY (default the first row) and
# draws nothing: the driver for tmux-open-path's tail when no pty is wanted.
# Sets OPTUI, not printed: a $(...) would lose the variable. Shell builtins only,
# since some callers' PATH holds a tmux stub and nothing else.
optui_setup() {
    [ -n "${OPTUI:-}" ] && [ -x "$OPTUI" ] && return 0
    OPTUI=$(mktmpd)/cockpit-tui
    # `workdir` answers CLICK_DIR, the folder a caller's stub tmux names, else is the board's own
    # answer on a real tmux (#2467), whatever PICK_RC is (#2640)
    { printf '#!/bin/sh\n[ "$1" = --version ] && { echo "cockpit-tui 9.9.9"; exit 0; }\n'
      printf '%s\n' '[ "$1" != workdir ] || [ -z "${CLICK_DIR:-}" ] || { printf "%s\\n" "$CLICK_DIR"; exit 0; }'
      printf '[ "$1" != workdir ] || exec %s workdir "$2"\n' "$(tq "$COCKPIT_TUI_BIN")"
      printf 'while read -r _; do :; done\nprintf "%%s\\n" "${PICK_KEY-0}"\nexit "${PICK_RC:-0}"\n'
    } > "$OPTUI"
    chmod +x "$OPTUI"
}

# group: etmux
echo "== git.sh: a diff never asks a submodule for its status, so one that hangs holds nothing (#2887) =="
# A stand-in git first on PATH sleeps 30 s for the subcommand $GBD/mode names, after it logs its
# pid, and runs the real git for every other call. add and diff-index start a
# "git status --porcelain=2" in each dirty submodule from git's exec path, so the stand-in goes
# there too (GIT_EXEC_PATH=$GBD/bin), and that child is the one that sleeps. The add row is the
# control: the hang is reached, and the bound kills git with its child. git() gives diff
# --ignore-submodules=dirty (#2887), so a diff asks no submodule for its status: the hang never
# starts. The sleeps are waited for with pids_gone, and none is signalled here.
GBD=$(cd "$(mktmpd)" && pwd -P)
mkdir -p "$GBD/bin"
gb_git=$(command -v git)
cat > "$GBD/bin/git" <<GBEOF
#!/bin/sh
printf '%s\n' "\$*" >> "$GBD/calls"
read -r gb_m < "$GBD/mode"
case " \$* " in *" \$gb_m "*)
    printf '%s\n' "\$\$" >> "$GBD/pids"; exec sleep 30 ;;
esac
exec "$gb_git" "\$@"
GBEOF
chmod +x "$GBD/bin/git"
git -C "$GBD" init -q -b main s
git -C "$GBD/s" init -q -b main sub
printf 'a\n' > "$GBD/s/sub/f"
git -C "$GBD/s/sub" add f
git -C "$GBD/s/sub" -c user.name=t -c user.email=t@t -c commit.gpgsign=false commit -qm s
git -C "$GBD/s" add sub 2> /dev/null
git -C "$GBD/s" -c user.name=t -c user.email=t@t -c commit.gpgsign=false commit -qm s
printf 'b\n' > "$GBD/s/sub/f"
gb_sm() {                     # <git args...> -> rc|stderr|pids left, git() at a 1 s tree bound
    printf '%s\n' --porcelain=2 > "$GBD/mode"; rm -f "$GBD/pids"
    # shellcheck disable=SC2034  # GIT_BOUND and GIT_BOUND_TREE are read by git.sh's git_bound
    ( PATH="$GBD/bin:$PATH"; export GIT_EXEC_PATH="$GBD/bin"; . "$DIR/scripts/lib/git.sh"
      GIT_BOUND=1 GIT_BOUND_TREE=1
      git -C "$GBD/s" "$@" > /dev/null 2> "$GBD/err"; printf '%s|%s|' "$?" "$(cat "$GBD/err")" )
    pids_gone "$GBD/pids" 3 sleep
}
is "#2572: an add whose submodule status hangs is killed at its bound with that child" \
   "124|git.sh: git add timed out after 1 s|" "$(gb_sm add -A)"
is "#2572: a diff never asks a submodule for its status, so one that hangs holds nothing" \
   "0||started 0" "$(gb_sm diff)started $(grep -c . "$GBD/pids" 2> /dev/null || echo 0)"
rm -rf "$GBD"; unset GBD gb_git

echo "== tmux-open-path: the editor command survives odd filenames =="
optui_setup
# open_one built a shell string by wrapping the path in single quotes. A path
# containing a single quote closed that quote early and the rest of the name was
# read as shell syntax, so the editor opened the wrong file -- or ran a word of
# the filename as a command.
EQ=$(mktmpd); ETMUX=$(mktmpd)
: > "$EQ/it's.txt"
cat > "$ETMUX/tmux" <<'STUB'
#!/usr/bin/env bash
# Just enough tmux for tmux-open-path: answer its queries from the environment
# and record what it tried to run. No server, so this runs anywhere.
[ "$1" != -u ] || shift
case "$1" in
  show-options)
      case " $* " in
          *@cockpit_click_line*)  printf '%s\n' "${CLICK_LINE:-}" ;;
      esac ;;
  display-message)
      case " $* " in
          *pane_current_path*) printf '%s\n' "${CLICK_DIR:-}" ;;
          *window_id*)         printf '@0\0371\n' ;;
          *@cockpit_editor*)   printf '%s\0371\n' "${OPEN_EDITOR:-}" ;;
          *)                   printf 'MSG %s\n' "$*" >> "$TMUX_LOG" ;;
      esac ;;
  new-window)    printf 'NEWWIN %s\n' "${!#}" >> "$TMUX_LOG" ;;
  display-popup) printf 'POPUP %s\n'  "${!#}" >> "$TMUX_LOG" ;;
  run-shell)     printf 'RUNSHELL %s\n' "$*" >> "$TMUX_LOG" ;;
esac
exit 0
STUB
chmod +x "$ETMUX/tmux"
# env bash shebang: without bash on the stub PATH nothing runs at all and the
# assertions below would pass for the wrong reason. timeout bounds the board's --version (#2154).
for t in bash timeout; do ln -s "$(command -v $t)" "$ETMUX/$t"; done
LOG="$ETMUX/log"

: > "$LOG"
env COCKPIT_TUI_BIN="$OPTUI" PATH="$ETMUX" TMUX_LOG="$LOG" CLICK_DIR="$EQ" \
    CLICK_LINE="it's.txt:12" \
    OPEN_EDITOR=nvim "$DIR/scripts/tmux-open-path" --pick c1 %1 %1 </dev/null >/dev/null 2>&1
cmd=$(sed -n 's/^NEWWIN //p' "$LOG")
if eval "set -- $cmd" 2>/dev/null; then
    is "a quote in the name reaches the editor intact" "$EQ/it's.txt" "${*: -1}"
else
    bad "a quote in the name reaches the editor intact" "parseable command" "$cmd"
fi
rm -rf "$EQ" "$ETMUX"
echo "== tm: layout saves, the restore, the saves picker and the empty-server offer (#1691 tasks 4, 5) =="
# A stub tmux logs what tm asks of it: no server until TM_SERVER is set, then alpha, and an
# attached client when TM_ATTACHED is set. A new session logs whether CLAUDECODE reached the
# server it starts. show-options -g answers TM_OPTS once a server is up: TM_SERVER, or a new
# session logged. So does go's list-sessions read, each row with its end mark: alpha as $1, and
# each new session as $9. A stub cockpit-tui answers --version with TUI_MIN,
# or with CT_VER, and counts those calls in <log>.v (#1899). It logs its other words and whether
# COCKPIT_ACTION came, plays the restore CT_MODE names, and the saves picker CT_PICK names. It
# cancels the accounts picker. Both pickers write the COCKPIT_GLYPHS they got to CT_GLYPHS_OUT. The
# stub tmux answers @cockpit_icons with TM_GLYPHS, and fails show-options with TM_OPTS_FAIL.
# TM_MENU is the menu's key: bound with its note, and recorded. A new session also writes to
# <log>.env which of one Claude session's variables, and CLAUDE_CONFIG_DIR, reached it (#1791).
TMR=$(mktmpd)
cat > "$TMR/tmux" <<'STUB'
#!/usr/bin/env bash
. "$TMUX_STUB_FLAGS"
case "$1" in
  list-sessions)  case $3 in
                    '#{session_id}'*) { [ -n "${TM_SERVER:-}" ] || grep -q '^NEW' "$TM_LOG"; } || exit 1
                               [ -z "${TM_SERVER:-}" ] || printf '$1 alpha\0371\n'
                               awk '$1 == "NEW" { for (i = 2; i < NF; i++)
                                   if ($i == "-s") printf "$9 %s\0371\n", $(i + 1) }' "$TM_LOG" ;;
                    *)         [ -n "${TM_SERVER:-}" ] || exit 1; printf 'alpha\0371\n' ;;
                  esac ;;
  show-option)    case $* in
                    'show-option -gqv @cockpit_icons') printf '%s\n' "${TM_GLYPHS:-}" ;;
                    'show-option -gqv @cockpit_menu_bound') printf '%s\n' "${TM_MENU:-}" ;;
                  esac ;;
  list-keys)      case $* in *'cockpit: menu'*) [ -z "${TM_MENU:-}" ] || printf '%s\n' "$TM_MENU" ;; esac ;;
  show-options)   { [ -n "${TM_SERVER:-}" ] || grep -q '^NEW' "$TM_LOG"; } && [ -z "${TM_OPTS_FAIL:-}" ] || exit 1
                  [ "$2" = -g ] && printf '%b' "${TM_OPTS:-}" ;;
  display-message) [ "$2" = -p ] && [ -n "${TM_ATTACHED:-}" ] && printf '1\n' ;;
  new-session)    printf 'NEW %s claudecode=%s\n' "$*" "${CLAUDECODE-unset}" >> "$TM_LOG"
                  for v in CLAUDECODE CLAUDE_CODE_CHILD_SESSION CLAUDE_CODE_MESSAGING_SOCKET \
                      CLAUDE_CODE_MESSAGING_TOKEN CLAUDE_CODE_SESSION_ID CLAUDE_PID CLAUDE_EFFORT \
                      CLAUDE_CONFIG_DIR; do [ -z "${!v+x}" ] || printf '%s\n' "$v"
                  done > "$TM_LOG.env" ;;
  kill-session)   printf 'KILL %s\n' "${*: -1}" >> "$TM_LOG" ;;
  set-option)     printf 'SET %s\n' "$*" >> "$TM_LOG" ;;
  attach-session|switch-client) printf 'ATTACH %s\n' "$*" >> "$TM_LOG"
                  [ -z "${TM_ATTACH_FAILS:-}" ] || exit 1 ;;
esac
exit 0
STUB
{ printf '#!/usr/bin/env bash\nfloor=%s\n' \
      "$(. "$DIR/scripts/lib/tui.sh" && printf '%s' "$TUI_MIN")"
  cat <<'STUB'
if [ "$*" = --version ]; then
  printf 'v\n' >> "$TM_LOG.v"
  printf 'cockpit-tui %s\n' "${CT_VER:-$floor}"
  exit 0
fi
printf 'TUI %s action=%s\n' "$*" "${COCKPIT_ACTION:+set}" >> "$TM_LOG"
if [ "$1 $2" = 'accounts pick' ]; then
  [ -z "${CT_GLYPHS_OUT:-}" ] || printf '%s' "${COCKPIT_GLYPHS-unset}" > "$CT_GLYPHS_OUT"
  exit 1
fi
if [ "$1" = layouts ]; then
  [ -z "${CT_GLYPHS_OUT:-}" ] || printf '%s' "${COCKPIT_GLYPHS-unset}" > "$CT_GLYPHS_OUT"
  case ${CT_PICK:-restore} in
    restore) printf 'restore 1795951160000-manual.json\n' > "$COCKPIT_ACTION" ;;
    cancel)  exit 1 ;;
    stale)   printf 'cockpit-tui: unknown screen layouts\nusage: cockpit-tui <screen>\n' >&2; exit 2 ;;
    broken)  printf 'cockpit-tui: layouts: the saves cannot be listed\n' >&2; exit 2 ;;
    switch)  printf 'switch $1\n' > "$COCKPIT_ACTION" ;;
    nothing) ;;
  esac
  exit 0
fi
if [ "$1 $2" = 'layout pinned' ] && [ -n "${CT_PIN:-}" ]; then printf '%s\n' "$CT_PIN"; exit 0; fi
# a layout pinned that gives no answer, as on a stuck drive under the state folder (#2688)
if [ "$1 $2" = 'layout pinned' ] && [ -n "${CT_PIN_HANG:-}" ]; then exec sleep 15; fi
case "$1 $2" in
  'layout list'|'layout pinned') [ -n "${CT_NOSAVES:-}" ] ||
    printf '1795951160000-manual.json\tmanual\t2h\t2 sessions, 5 windows, 9 panes (3 claude, 1 ssh)\n' ;;
  'layout restore')
    case ${CT_MODE:-ok} in
      ok)  printf 's:0.0  restored: shell in /a\nrestored 2 of 3 panes, 1 failed\n'
           printf 'the save'"'"'s first session "g" is not there: the session to attach to is "s#1"\n'
           printf 'switch $7\n' > "$COCKPIT_ACTION"; exit 3 ;;
      none) printf 'restored 0 of 1 panes, 1 failed\n'; exit 4 ;;
      unnamed) printf 'restored 1 of 1 panes\n'; exit 0 ;;
      refused) printf 'cockpit-tui: layout: no save named x\n' >&2; exit 1 ;;
      name) printf 'restored 1 of 1 panes\n'
            printf 'switch alpha\n' > "$COCKPIT_ACTION"; exit 0 ;;
      words) printf 'restored 1 of 1 panes\n'
             printf 'switch $7 alpha\n' > "$COCKPIT_ACTION"; exit 0 ;;
      hash) printf 'restored 1 of 1 panes, 1 in your home folder #[x]\n'
            printf 'switch $7\n' > "$COCKPIT_ACTION"; exit 0 ;;
      term) kill -TERM "$PPID"; exit 0 ;;
      int)  kill -INT "$PPID"; exit 0 ;;
    esac ;;
esac
exit 0
STUB
} > "$TMR/ct"
chmod +x "$TMR/tmux" "$TMR/ct"
tmr() {  # tmr ARGS... -- tm with both stubs, no client, a fresh log; stdout and stderr together
    local tmr_sig=()
    # INT at its default where env can set it: a background shard starts with it ignored, and tm
    # could not trap it then (sig_dfl).
    ! sig_dfl INT || tmr_sig=(--default-signal=INT)
    : > "$TMR/log"
    env "${tmr_sig[@]}" -u TMUX -u TMUX_PANE HOME="$TMR" PATH="$TMR:/usr/bin:/bin" \
        COCKPIT_TUI_BIN="$TMR/ct" TM_LOG="$TMR/log" CLAUDECODE=1 "$DIR/scripts/tm" "$@" \
        </dev/null 2>&1
}
out=$(tmr --saves)
is "tm --saves is the binary's list" \
   "1795951160000-manual.json	manual	2h	2 sessions, 5 windows, 9 panes (3 claude, 1 ssh)|TUI layout list action=" \
   "$out|$(cat "$TMR/log")"
tmr --save >/dev/null
is "tm --save is the binary's save" "TUI layout save action=" "$(cat "$TMR/log")"
tmr -r --dry-run latest >/dev/null
is "tm -r --dry-run is the binary's plan" "TUI layout plan latest action=" "$(cat "$TMR/log")"

# The line waits in an option for a fixed format to show, each # doubled as dmsg sends it, so
# the draw shows it as written.
CT_MODE=hash TM_SERVER=1 tmr -r latest >/dev/null
is "a # in the line after attach is doubled, as dmsg sends it" \
   "SET set-option -g @cockpit_attach_line restored 1 of 1 panes, 1 in your home folder ##[x] ; set-option -gq @cockpit_line_up 1" \
   "$(grep '^SET .*@cockpit_attach_line' "$TMR/log")"
# The real binary's report, on a server of its own. The ssh word's second line starts as the
# counts do, and tm would take it for them (#1823). The pane's folder is gone, so no ssh runs.
if [ ! -x "$DIR/bin/cockpit-tui" ]; then
    skip_ "the counts with a newline in an ssh word (no bin/cockpit-tui; run make tui)"
elif need_tmux "the counts with a newline in an ssh word"; then :; else
    TMN="cockpit-tmn-$$"; SOCKS="$SOCKS $TMN"
    "$TMUX_REAL" -L "$TMN" -f /dev/null new-session -d -s s -c "$TMR" 'exec sleep 300' >/dev/null 2>&1
    # the agent list cockpit.tmux sets: a restore into a server with a session refuses with none
    # (#2066)
    "$TMUX_REAL" -L "$TMN" set -g @cockpit_agents_glob '|claude|'
    (umask 077; mkdir -p "$TMR/state/tmux-cockpit/layouts"
     cat > "$TMR/state/tmux-cockpit/layouts/1795951160000-manual.json" <<'SAVE'
{"schema_version":4,"sessions":[{"name":"s","windows":[
{"index":0,"name":"w","auto_name":true,"layout":"","panes":[{"index":0,"cwd":null,"role":"","run":null}]},
{"index":5,"name":"w","auto_name":true,"layout":"","panes":[{"index":0,"cwd":"/nonexistent","role":"",
"run":{"ssh":{"argv":["ssh","u@h","x\nrestored 9 of 9 panes, y"]}}}]}]}]}
SAVE
    )
    : > "$TMR/log"
    env -u TMUX -u TMUX_PANE HOME="$TMR" PATH="$TMR:/usr/bin:/bin" TM_LOG="$TMR/log" TM_SERVER=1 \
        COCKPIT_TUI_BIN="$DIR/bin/cockpit-tui" COCKPIT_TMUX="$TMUX_REAL -L $TMN" \
        XDG_STATE_HOME="$TMR/state" "$DIR/scripts/tm" -r latest </dev/null >/dev/null 2>&1
    is "a newline in an ssh word is no counts line: tm shows the restore's own" \
       "SET set-option -g @cockpit_attach_line restored 0 of 2 panes, 1 failed, 1 already there or running ; set-option -gq @cockpit_line_up 1" \
       "$(grep '^SET .*@cockpit_attach_line' "$TMR/log")"
    "$TMUX_REAL" -L "$TMN" kill-server >/dev/null 2>&1
fi

# Two saves under the XDG state folder <state> (#1691 task 6): 1795950000000-manual.json, 3
# panes in 2 windows, and a newer exit save, 1795950900000-exit.json, with 1, as a session
# that closed pane by pane leaves.
exit_saves() {                # <state>
    (umask 077; mkdir -p "$1/tmux-cockpit/layouts" && cd "$1/tmux-cockpit/layouts" || exit
     printf '%s\n' '{"schema_version":4,"sessions":[{"name":"s","windows":[
{"index":0,"name":"w","auto_name":true,"layout":"","panes":[{"index":0,"cwd":null,"role":"","run":null},
{"index":1,"cwd":null,"role":"","run":null}]},
{"index":1,"name":"w","auto_name":true,"layout":"","panes":[{"index":0,"cwd":null,"role":"","run":null}]}]}]}' \
         > 1795950000000-manual.json
     printf '%s\n' '{"schema_version":4,"sessions":[{"name":"s","windows":[
{"index":0,"name":"w","auto_name":true,"layout":"","panes":[{"index":0,"cwd":null,"role":"","run":null}]}]}]}' \
         > 1795950900000-exit.json)
}
if script -qec true /dev/null </dev/null >/dev/null 2>&1; then
    # The real binary's offer, with no server running (#1691 task 6): every save is then from
    # before the start, and the newest, an exit save with fewer panes than the save before it,
    # as a closing session leaves, is passed over to that full save.
    if [ ! -x "$DIR/bin/cockpit-tui" ]; then
        skip_ "tm's offer passes over an exit save that lost panes (no bin/cockpit-tui; run make tui)"
    elif need_tmux "tm's offer passes over an exit save that lost panes"; then :; else
        exit_saves "$TMR/xstate"
        : > "$TMR/log"
        out=$(feed 'n'$'\n' env -u TMUX -u TMUX_PANE HOME="$TMR" PATH="$TMR:/usr/bin:/bin" \
            COCKPIT_TUI_BIN="$DIR/bin/cockpit-tui" COCKPIT_TMUX="$TMUX_REAL -L cockpit-tmx-$$" \
            XDG_STATE_HOME="$TMR/xstate" TM_LOG="$TMR/log" SHELL=/bin/sh \
            script -qec "$DIR/scripts/tm" /dev/null 2>&1)
        case "$out" in
            *'Restore 1795950000000-manual.json ('*' ago: 1 session, 2 windows, 3 panes) [Y/n]'*)
                ok "with no server, tm's offer passes over a newer exit save that lost panes to the full save" ;;
            *) bad "with no server, tm's offer passes over a newer exit save that lost panes to the full save" \
                   "Restore 1795950000000-manual.json" "$out" ;;
        esac
        TMY="cockpit-tmy-$$"; SOCKS="$SOCKS $TMY"
        fresh_server -L "$TMY" -f /dev/null -- -d -s x -x 80 -y 24 -c "$TMR" 'exec sleep 300'
        "$TMUX_REAL" -L "$TMY" set-option -s exit-empty off ';' kill-session -t x
        tmy_save="$("$TMUX_REAL" -L "$TMY" display-message -p '#{start_time}')000-event.json"
        tmy_plan="${tmy_save%-event.json}-manual.json"
        printf '%s\n' '{"schema_version":4,"sessions":[{"name":"s","windows":[
{"index":0,"name":"w","auto_name":true,"layout":"",
"panes":[{"index":0,"cwd":"/","role":"","run":null}]}]}]}' \
            > "$TMR/xstate/tmux-cockpit/layouts/$tmy_plan"
        # layout restore there takes the plan's rule (#1957): it makes every saved pane, where it
        # refused with "tmux is not reachable". The report's first line and its count line; the
        # save's empty layout adds notes of its own between them. The one session there
        # afterwards, s, is one only new-session makes: a server with no session has no window
        # to add one to.
        out=$(env -u TMUX -u TMUX_PANE -u COCKPIT_READONLY HOME="$TMR" \
            XDG_STATE_HOME="$TMR/xstate" COCKPIT_TMUX="$TMUX_REAL -L $TMY" \
            "$DIR/bin/cockpit-tui" layout restore "$tmy_plan" 2>/dev/null); tmy_rc=$?
        tmy_live=$("$TMUX_REAL" -L "$TMY" list-sessions -F '#{session_name}' 2>&1)
        tmy_done='restored 1 of 1 panes'
        is "on a server with no session, layout restore makes every saved pane, from new-session" \
            "0|s:0.0  restored: shell in /|$tmy_done|s" \
            "$tmy_rc|${out%%$'\n'*}|${out##*$'\n'}|$tmy_live"
        "$TMUX_REAL" -L "$TMY" kill-server >/dev/null 2>&1
        unset TMY tmy_save tmy_plan tmy_rc tmy_live tmy_done
    fi
    # Bare tm -r: the saves picker, told what of tmux-resurrect's the server has. Enter on a save
    # writes `restore <save>`, and tm restores it as tm -r <save> does.
    tmrt() {  # tmrt -- bare tm -r at a terminal, nothing typed; stdout and stderr together
        : > "$TMR/log"; : > "$TMR/log.v"
        env -u TMUX -u TMUX_PANE HOME="$TMR" PATH="$TMR:/usr/bin:/bin" COCKPIT_TUI_BIN="$TMR/ct" \
            TM_LOG="$TMR/log" CLAUDECODE=1 SHELL=/bin/sh script -qec "$DIR/scripts/tm -r" /dev/null \
            </dev/null 2>&1
    }
    # Exit 0 once the restore has attached: the board's L reads that to end the board.
    out=$(TM_SERVER=1 tmrt); rc=$?
    is "bare tm -r at a terminal opens the saves picker, and the save it names is restored and attached" \
       "0|TUI layouts action=set
TUI layout restore 1795951160000-manual.json action=set
SET set-option -g @cockpit_restore_decided 1
SET set-option -g @cockpit_attach_line restored 2 of 3 panes, 1 failed ; set-option -gq @cockpit_line_up 1
ATTACH attach-session -d -t \$7 ; display-message -d 0 #{@cockpit_attach_line} ; set-option -gu @cockpit_attach_line" \
       "$rc|$(cat "$TMR/log")"
else
    skip_ "tm's offer and the saves picker at a terminal (no util-linux script)"
fi
rm -rf "$TMR"

echo "== a directory name can no longer run code through the status job =="
# The old #{agent_where_path} token embedded pane_current_path inside a #() job with
# hand-written single quotes -- tmux expands the token INSIDE the job before sh
# ever sees it, so a bare ' in the cwd closed that quote early and a trailing
# $(...) ran as a real command, on every status redraw, for anyone with the
# token in status. An outer tmux server provides the pty for a client attached
# to the inner one (the split-picker test above uses the same pattern) so the
# #() job -- which only runs for an attached client -- actually fires.
if need_tmux "RCE via directory name"; then :; else
SP=$(mktmpd)
MAL="$SP/x'\$(touch $SP/OWNED)'y"
mkdir -p "$MAL"
OUTER="cockpit-rce-outer-$$"; INNER="cockpit-rce-inner-$$"
SOCKS="$SOCKS $OUTER $INNER"
tmux -L "$INNER" -f /dev/null new-session -d -s s -x 100 -y 24 -c "$MAL" \
    'exec -a claude sleep 300' >/dev/null 2>&1
tmux -L "$INNER" set -g status-interval 1 >/dev/null 2>&1
tmux -L "$INNER" set -g @cockpit_statusbar off >/dev/null 2>&1
tmux -L "$INNER" run-shell "$DIR/cockpit.tmux" >/dev/null 2>&1
tmux -L "$INNER" set -g status-right \
    "#{E:@cockpit_where_path} #{E:@cockpit_where_branch}" >/dev/null 2>&1
if attach_client "$OUTER" 100 24 "$INNER" s; then
    tmux -L "$INNER" refresh-client >/dev/null 2>&1
    # The sleep stays: the assertion is that the #() job never ran, and an absence
    # has no observable to poll.
    sleep 1
    if [ -e "$SP/OWNED" ]; then
        bad "a hostile cwd's \$(...) never runs" "no OWNED file" "OWNED file created"
    else
        ok "a hostile cwd's \$(...) never runs"
    fi
fi
tmux -L "$OUTER" kill-server >/dev/null 2>&1
tmux -L "$INNER" kill-server >/dev/null 2>&1
fi

echo "== install.sh only ever touches its own links =="
IB=$(mktmpd); IL="$IB/link"; ln -s "$DIR" "$IL"; IBIN="$IB/bin"; mkdir -p "$IBIN"
# HOME="$IB" on every call below, and a ~/.claude to find: install.sh also links
# the cockpit-review skill into ~/.claude/skills wherever Claude Code lives, and
# the suite must never write into the real one.
mkdir -p "$IB/.claude"
HOME="$IB" XDG_BIN_HOME="$IBIN" "$IL/install.sh" >/dev/null 2>&1
is "installs through a symlinked plugin dir" "3" "$(ls "$IBIN" | wc -l)"
# DIR came from a LOGICAL pwd while the guard compared readlink -f of the link,
# so reaching the plugin through a symlink -- a dotfiles checkout linked into
# ~/.tmux/plugins is the usual way -- made --uninstall remove nothing, silently.
HOME="$IB" XDG_BIN_HOME="$IBIN" "$IL/install.sh" --uninstall >/dev/null 2>&1
is "and uninstalls through one too" "0" "$(ls "$IBIN" | wc -l)"
# A same-named symlink owned by another tool must be left alone: "tm" is a name
# plenty of things want, and --uninstall would later have deleted it as well.
HOME="$IB" XDG_BIN_HOME="$IBIN" "$DIR/install.sh" >/dev/null 2>&1
rm -f "$IBIN/tm"; ln -s /bin/echo "$IBIN/tm"
HOME="$IB" XDG_BIN_HOME="$IBIN" "$DIR/install.sh" >/dev/null 2>&1
is "leaves another tool's link alone" "/bin/echo" "$(readlink "$IBIN/tm")"
rm -rf "$IB"

echo "== cockpit never freezes the tmux server: the plugin's bar walks no panes on redraw =="
if ! command -v jq >/dev/null 2>&1; then skip_ "install.sh --check (no jq)"; else
# The plugin's own bar must pass the rule the doctor holds user configs to.
is "the plugin's bar walks no panes on redraw" "0" \
   "$(grep -c '#{P:' "$DIR/scripts/lib/statusbar.conf")"
fi

echo "== layout save: a claude that a wrapper started is saved by the first agent in its pane's tree (#2169) =="
# tmux names a pane by its foreground job, so a script that runs claude names its pane sh, its
# interpreter. The save takes the first agent in the pane's tree, and when that one is Claude Code
# it keeps its session and flags, with notes on what a direct resume goes without: the wrapper,
# and the names of the variables it set, never their values. A codex that runs a claude is no
# Claude pane. A claude its shell started, as an alias or env VAR=x does, is noted with the names
# of the variables the shell was not started with (#2512). The stand-in claude is python3 by a
# link named claude, so its comm is claude, as Claude Code's is. It sleeps, with a flag after its
# script. Each pane holds a session id, as its hooks would set it, and no @panestate, so only the
# tree makes it an agent's.
if need_tmux "layout save of a wrapped claude"; then :; else
WCD=$(mktmpd); WCS="cockpit-wc-$$"; SOCKS="$SOCKS $WCS"
mkdir -p "$WCD/bin" "$WCD/w" "$WCD/h" "$WCD/state"
ln -s "$(command -v python3)" "$WCD/bin/claude"
wc_stub="$(tq "$WCD/bin/claude") -c 'import time; time.sleep(300)' --add-dir $(tq "$WCD/w")"
for wc_w in wrap-sh codex; do printf '#!/bin/sh\n%s\n' "$wc_stub" > "$WCD/$wc_w"; done
printf '#!/bin/sh\nexport ZZ_WRAP_KEY=zz2169value ZZ_WRAP_MODEL=wrapper-model\n%s\n' "$wc_stub" > "$WCD/wrap-env"
printf '#!/bin/sh\nexport CLAUDE_CONFIG_DIR=%s\n%s\n' "$(tq "$WCD/h/.claude-alt")" "$wc_stub" > "$WCD/wrap-cfg"
chmod +x "$WCD/wrap-sh" "$WCD/codex" "$WCD/wrap-env" "$WCD/wrap-cfg"
# Panes 0 to 5: the sh wrapper, the env wrapper, the codex stub, a plain claude, a claude whose
# argv0 is another name, so tmux names its pane zzrun while the claude is the foreground job, and
# a wrapper that sets CLAUDE_CONFIG_DIR, whose dir the pane's hooks would record in @cockpit_cfg.
# Panes 6 to 9: an interactive bash each, where the claude is typed below.
wc_sh="exec bash --norc --noprofile -i"
fresh_server -L "$WCS" -f /dev/null -- -d -s s -x 200 -y 60 -c "$WCD/w" "exec $(tq "$WCD/wrap-sh")"
for wc_c in "exec $(tq "$WCD/wrap-env")" "exec $(tq "$WCD/codex")" "exec $wc_stub" \
    "exec bash -c 'exec -a zzrun \"\$0\" -c \"import time; time.sleep(300)\" --add-dir \"\$1\"' $(tq "$WCD/bin/claude") $(tq "$WCD/w")" \
    "exec $(tq "$WCD/wrap-cfg")" "$wc_sh" "$wc_sh" "$wc_sh" "$wc_sh"; do
    "$TMUX_REAL" -L "$WCS" split-window -t s: -c "$WCD/w" "$wc_c" \; select-layout -t s: tiled >/dev/null 2>&1
done
wc_n=0
for wc_p in $("$TMUX_REAL" -L "$WCS" list-panes -t s: -F '#{pane_id}'); do
    "$TMUX_REAL" -L "$WCS" set-option -p -t "$wc_p" @cockpit_session "21690000-0000-4000-8000-00000000000$wc_n" \; \
        set-option -p -t "$wc_p" @cockpit_cwd "$WCD/w" \; set-option -p -t "$wc_p" @panestate done
    wc_n=$((wc_n + 1))
done
# Pane 6 runs claude by an alias, pane 7 by env with CLAUDE_CONFIG_DIR among its variables, pane 8
# as typed, and pane 9 with another TERM, which a restore's tmux sets again. Each line is typed
# once its bash shows a prompt. No value here may reach the save.
wc_type() {
    local t="s:0.$1" l
    shift
    until_out '*bash-*' "$TMUX_REAL" -L "$WCS" capture-pane -p -t "$t"
    for l in "$@"; do "$TMUX_REAL" -L "$WCS" send-keys -t "$t" -l "$l" \; send-keys -t "$t" Enter; done
}
wc_type 6 "alias zc=\"ANTHROPIC_BASE_URL=http://zz2512.invalid ZZ2512_OTHER=zz2512v $wc_stub\"" zc
wc_type 7 "env ANTHROPIC_MODEL=zz2512-model CLAUDE_CONFIG_DIR=$(tq "$WCD/h/.claude-alt") $wc_stub"
wc_type 8 "$wc_stub"
wc_type 9 "TERM=zz2512term $wc_stub"
"$TMUX_REAL" -L "$WCS" set-option -g @cockpit_restore_decided 1 \; \
    set-option -g @cockpit_agents_glob '|claude|codex|' >/dev/null 2>&1
wc_ran() { pgrep -c -f "^$WCD/bin/claude -c |^zzrun -c " 2>/dev/null; }
until_out 10 wc_ran
# pane 1's hooks name its claude, the wrapper's child, as @cockpit_claude_pid
wc_c=$(pgrep -P "$("$TMUX_REAL" -L "$WCS" display-message -p -t s:0.1 '#{pane_pid}')")
"$TMUX_REAL" -L "$WCS" set-option -p -t s:0.1 @cockpit_claude_pid "$wc_c:$(cut -d' ' -f22 "/proc/$wc_c/stat")"
wc_out=$(env -u TMUX -u TMUX_PANE HOME="$WCD/h" XDG_STATE_HOME="$WCD/state" \
    COCKPIT_TMUX="$TMUX_REAL -L $WCS" "$COCKPIT_TUI_BIN" layout save 2>&1)
wc_f=$(ls "$WCD/state/tmux-cockpit/layouts/"*.json 2>/dev/null | tail -1)
# pane <n>'s run as session|args or args_fault|notes, or null
wc_run() {
    python3 -I -c 'import json, sys
r = json.load(open(sys.argv[1]))["sessions"][0]["windows"][0]["panes"][int(sys.argv[2])]["run"]
c = (r or {}).get("claude")
print("null" if c is None else "%s|%s|%s" % (c["session"], " ".join(c["args"]) if c["args"] is not None else c["args_fault"], ",".join(c["left_out"])))' "$wc_f" "$1" 2>&1
}
wc_id="21690000-0000-4000-8000-00000000000"
is "#2169: a claude whose wrapper set variables is saved with a note naming them, and no value in the save" \
   "${wc_id}1|--add-dir $WCD/w|its wrapper wrap-env,the env ZZ_WRAP_KEY, ZZ_WRAP_MODEL|0" \
   "$(wc_run 1)|$(grep -c zz2169value "$wc_f")"
is "#2169: a codex that runs a claude is saved as a shell, as its first agent is not Claude Code" \
   "null|saved" "$(wc_run 2)|${wc_out%% *}"
"$TMUX_REAL" -L "$WCS" kill-server >/dev/null 2>&1
fi

echo "== notify's deadline covers the whole read, not each line =="
# A per-line timeout is not a bound: a writer emitting a line a second keeps the
# hook alive forever, and the contract is that a hook never blocks its agent.
# Graded by the writer's progress, not a clock: once notify exits the pipe has
# no reader, so the next printf dies of SIGPIPE, or fails where that signal is
# ignored, and the drip stops short of 8 (#135).
DL=$(mktmpf)
# That failed printf is the row's mechanism: its own error goes, nothing else in the loop's
# does (#1137).
( for i in 1 2 3 4 5 6 7 8; do printf 'drip %s\n' "$i" 2>/dev/null || break
    echo "$i" >> "$DL"; sleep 1
done ) \
    | TMUX_PANE=%999999 "$DIR/scripts/agent-state" notify >/dev/null 2>&1   # pipe kept: a writer that drips
rc=${PIPESTATUS[1]}; n=$(wc -l < "$DL")
if [ "$rc" = 0 ] && [ "$n" -lt 8 ]; then ok "a slow drip does not hold the hook open"
else
    bad "a slow drip does not hold the hook open" "rc 0, fewer than 8 lines drained" \
        "rc $rc, $n lines"
fi

echo "== a sweep ends the state of a pane whose claude is gone (#2711) =="
# A claude that crashed, or whose SessionEnd hook was killed, left @panestate behind in a pane
# that runs a shell or another agent now. Its @cockpit_claude_pid, pid:start as SessionStart wrote it, names a pid
# whose process has another start time under the proc root, so the sweep deletes the queued
# review's buffer and sends off's call with the sums and the mark unset. A live mark, a mark whose
# stat cannot be read for another reason than a gone pid, and a pane with no mark, keep their
# state. The fleet count takes b and d, whose claudes wait behind a program that is no agent, and
# not c, which has no mark (#3036). An agent in front under a dead mark, as a `claude agents`, does not keep it (#3009).
# The proc root is a fake one, where 4343's stat is a folder (EISDIR). Panes a to d run sleep, no
# agent, and e a stand-in claude, a bash named claude by its argv[0]. Then b's own process, no claude
# above it, sends done over the needs-input of a gone claude, which ends with its question (#2976).
if need_tmux "gone sweep"; then :; else
GN="cockpit-gone-$$"; SOCKS="$SOCKS $GN"; GND=$(mktmpd)
mkdir -p "$GND/proc/4242" "$GND/proc/4343/stat" "$GND/s" "$GND/t"
echo '4242 (claude) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 777 0' > "$GND/proc/4242/stat"
gn() { "$TMUX_REAL" -L "$GN" "$@"; }
gn_sweep() {
    TMUX="$SOCKDIR/$GN,0,0" COCKPIT_PROC_DIR="$GND/proc" "$COCKPIT_TUI_BIN" state sweep </dev/null 2>&1
    echo "rc=$?"
}
gn -f /dev/null new-session -d -s a 'exec sleep 300' >/dev/null 2>&1
gn new-session -d -s b 'exec sleep 300' >/dev/null 2>&1
gn new-session -d -s c 'exec sleep 300' >/dev/null 2>&1
gn new-session -d -s d 'exec sleep 300' >/dev/null 2>&1
gn new-session -d -s e "exec bash -c 'exec -a claude bash -c \"sleep 300; :\"'" >/dev/null 2>&1
gn set -g @cockpit_agents_glob '|claude|' >/dev/null 2>&1
until_out 1 sh -c "'$TMUX_REAL' -L '$GN' list-panes -a -F '#{pane_current_command}' | grep -c claude" \
    >/dev/null
for s in a b c d e; do gn set -p -t "$s:" @panestate needs-input >/dev/null 2>&1; done
GNA=$(gn display -p -t a: '#{pane_id}')
GNQ="cockpit-review-${GNA#%}"
# The proc root shows each pane's own process under <pid>, the server as in its own /proc (#2711),
# or another, as a container's does for a process of its own by the same pid (#3009).
gn_under() {
    local s p
    for s in a b c d e; do
        p=$(gn display -p -t "$s:" '#{pane_pid}'); mkdir -p "$GND/proc/$p"
        echo "$p (sleep) S $1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 5 0" > "$GND/proc/$p/stat"
    done
}
gn set -p -t a: @cockpit_claude_pid 4242:9 \; set -p -t b: @cockpit_claude_pid 4242:777 \
    \; set -p -t d: @cockpit_claude_pid 4343:9 \; set -p -t e: @cockpit_claude_pid 4242:9 \
    \; set -p -t a: @cockpit_review_queued "$GNQ" \; set-buffer -b "$GNQ" review >/dev/null 2>&1
gn_done() {
    gn set -p -t b: @cockpit_claude_pid "$(gn display -p -t b: '#{pane_pid}'):1" \; \
        set -p -t b: @panestate_msg 'may I?' >/dev/null 2>&1
    gn run-shell -t b: "TMUX_PANE=#{pane_id} $(tq "$COCKPIT_TUI_BIN") state done #{pane_id}"
    gn display -p -t b: '#{@panestate},#{@panestate_msg},#{@cockpit_claude_pid}'
}
gn_under 1
is "#3009: a sweep whose /proc has another process by the pane's pid ends no state" "rc=0|needs-input|4242:9" \
    "$(gn_sweep)|$(gn display -p -t a: '#{@panestate}|#{@cockpit_claude_pid}')"
gn_under "$(gn display -p '#{pid}')"
is "#2711: a sweep ends the state of a pane whose mark names another start, and leaves a live one's" \
    "rc=0||||1|2|needs-input|done,," "$(gn_sweep)|$(gn display -p -t a: '#{@panestate}')|$(
        gn display -p -t a: '#{@cockpit_claude_pid}')|$(gn list-buffers -F '#{buffer_name}')|$(
        gn show -gv @cockpit_fleet_nb_in | grep -cxF "$(gn display -p '#{S:#{?#{m/r:^[bd]$,#{session_name}},#{session_id} ,}}')")|$(gn show -gqv @cockpit_fleet_nb)|$(gn display -p -t b: '#{@panestate}')|$(gn_done)"
# Two sessions of one group share a's window: its agent waits and goes on, then b's starts to wait.
gn_away() {
    gn run-shell -t "$1:" "$(tq "$COCKPIT_TUI_BIN") state $2 #{pane_id}"
    gn display -p -t a: '#{E:@cockpit_away}'; gn display -p -t a2: '#{E:@cockpit_away}'
}
for s in a c d e; do gn set -pu -t "$s:" @panestate; done
gn source-file "$DIR/scripts/lib/statusbar.conf" \; set -g @cockpit_agents_glob '|sleep|' \; \
    new-session -d -t a -s a2 >/dev/null 2>&1
gn_away a needs-input >/dev/null; gn_sweep >/dev/null
is "#3097: each session of a group says that an agent waits elsewhere, and not when none does" \
    "-w-w" "$(gn_away a running | tr -d '\n')-$(gn_away b needs-input | paste -sd-)"
gn kill-server >/dev/null 2>&1
fi

echo "== install.sh --hooks merges additively =="
# --hooks also installs the mod through claude's plugin CLI (#1420), and the suite's own claude
# fails every call. A row that reads the exit of a run about the hooks puts this claude first on
# PATH: it knows no marketplace until one is added, and lists the plugin once it is installed.
# Prints its folder.
hk_claude() {
    local d
    d=$(mktmpd) || return 1
    echo '[]' | tee "$d/at" > "$d/on"
    cat > "$d/claude" <<EOF
#!/bin/sh
case "\$*" in
    "plugin marketplace list --json") cat "$d/at" ;;
    "plugin list --json") cat "$d/on" ;;
    "plugin marketplace add "*) printf '[{"name":"tmux-cockpit","source":"directory","path":"%s"}]' "\$4" > "$d/at" ;;
    "plugin marketplace remove "*) echo '[]' | tee "$d/at" > "$d/on" ;;
    "plugin install "*) echo '[{"id":"cockpit-events@tmux-cockpit","scope":"user","enabled":true}]' > "$d/on" ;;
esac
EOF
    chmod +x "$d/claude" && printf '%s' "$d"
}
HK=$(mktmpd); mkdir -p "$HK/.claude"
cat > "$HK/.claude/settings.json" <<'EOF'
{ "model": "opus", "hooks": { "Stop": [ { "hooks": [ { "type": "command", "command": "my-own-tool" } ] } ] } }
EOF
if command -v jq >/dev/null 2>&1; then
HOME="$HK" PATH="$(hk_claude):$PATH" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "the installer exits clean" "0" "$?"
case "$(cat "$HK/.claude/settings.json")" in
    *my-own-tool*) ok "a foreign hook survives the merge" ;;
    *) bad "a foreign hook survives the merge" "my-own-tool still present" \
            "$(head -c200 "$HK/.claude/settings.json")" ;;
esac
case "$(cat "$HK/.claude/settings.json")" in
    *tmux-cockpit*agent-state*) ok "cockpit's hooks arrived" ;;
    *) bad "cockpit's hooks arrived" "an agent-state command" \
            "$(head -c200 "$HK/.claude/settings.json")" ;;
esac
is "the user's other settings are untouched" "opus" \
   "$(jq -r .model "$HK/.claude/settings.json")"
before=$(cat "$HK/.claude/settings.json")
HOME="$HK" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "a second run changes nothing (idempotent)" "$before" "$(cat "$HK/.claude/settings.json")"
# #3168: one part put right alone, from the file the preview read.
mkdir -p "$HK/no"
printf '#!/bin/sh\necho ran >> "%s/claude-ran"\n' "$HK" > "$HK/no/claude" && chmod +x "$HK/no/claude"
hko() {
    HOME="$HK" XDG_BIN_HOME="$HK/only" PATH="$HK/no:$PATH" \
        "$DIR/install.sh" --hooks --only=hooks "$@" 2>/dev/null
}
jq 'del(.hooks.SessionEnd, .statusLine)' "$HK/.claude/settings.json" > "$HK/cut"
cp "$HK/cut" "$HK/.claude/settings.json"
hk_seen=$(hko --dry-run | sed -n 's/^seen  *//p')
jq '.model = "sonnet"' "$HK/cut" > "$HK/.claude/settings.json"
hko --seen="$hk_seen" >/dev/null
is "--only=hooks --seen writes nothing in a file that changed since the preview" "1|sonnet false" \
   "$?|$(jq -r '"\(.model) \(.hooks | has("SessionEnd"))"' "$HK/.claude/settings.json")"
cp "$HK/cut" "$HK/.claude/settings.json"
hko --seen="$hk_seen" >/dev/null
is "--only=hooks puts back the missing hook alone, with no link, status line or mod" \
   "0|$(jq -S 'del(.statusLine)' <<< "$before")|" \
   "$?|$(jq -S . "$HK/.claude/settings.json")|$(ls -d "$HK/only" "$HK/claude-ran" 2>/dev/null)"
unset -f hko
unset hk_seen

# M5: a dangling settings.json symlink used to pass the file-exists guard,
# and the seed write followed it -- writing outside ~/.claude entirely, at
# whatever the link happened to point to.
HK11=$(mktmpd); mkdir -p "$HK11/.claude"
ln -s "$HK11/nowhere.json" "$HK11/.claude/settings.json"
HOME="$HK11" "$DIR/install.sh" --hooks >/dev/null 2>&1
if [ -e "$HK11/nowhere.json" ]; then
    bad "a dangling settings.json symlink is never written through" "no file at the link target" \
        "one was created"
else
    ok "a dangling settings.json symlink is never written through"
fi
rm -rf "$HK11"

# C1 (the actual regression pin): "no temp file after success" above also
# passes against the unfixed, non-atomic install.sh -- printf > "$settings"
# leaves no temp file either, because it never created one. Reproduce the
# real failure mode instead: a file-size limit low enough that the write
# itself dies mid-flight (SIGXFSZ), the same mechanism named in the PR's own
# ulimit -f 1 repro. The subshell scopes the limit to this one process tree.
HK15=$(mktmpd); mkdir -p "$HK15/.claude"
printf '{"model":"opus"}' > "$HK15/.claude/settings.json"
before=$(cat "$HK15/.claude/settings.json")
# The outer subshell waits for the killed one, so its "File size limit exceeded" job report
# goes to its own stderr, /dev/null, not the suite's. The exit after it keeps bash from
# exec'ing the inner one in its place; -c 0 attempts no core (#1137).
( (ulimit -f 1 -c 0; HOME="$HK15" "$DIR/install.sh" --hooks); exit ) >/dev/null 2>&1
rc=$?
if [ "$rc" -eq 0 ]; then
    bad "a write killed mid-flight (ulimit -f 1) does not exit 0" "a nonzero exit" "0"
else
    ok "a write killed mid-flight (ulimit -f 1) does not exit 0"
fi
is "and settings.json is left as the untouched original" "$before" \
    "$(cat "$HK15/.claude/settings.json")"
rm -rf "$HK15"
# I2: --hooks reads settings.json once, merges (real jq wall time), then
# writes -- an unlocked read-modify-write. Claude Code rewrites its own
# settings.json on every permission approval, so a --hooks run racing a live
# session can silently drop that write. A real race is ~54ms wide -- too
# narrow to hit reliably from a test -- so a slow-jq PATH shim widens it: it
# sleeps only when called with -s (the merge's own slurp call; the .hooks
# diff calls just above use -S, a different flag, and stay fast), giving a
# background writer time to land mid-merge.
REALJQ=$(command -v jq)
JQSHIM=$(mktmpd)
JQMARK="$STATE/jq-slurp-mark"
rm -f "$JQMARK"
cat > "$JQSHIM/jq" <<EOF
#!/bin/sh
for a in "\$@"; do
    [ "\$a" = "-s" ] && { printf 'slurping\n' > "$JQMARK"; sleep 1; }
done
exec "$REALJQ" "\$@"
EOF
chmod +x "$JQSHIM/jq"

HKR=$(mktmpd); mkdir -p "$HKR/.claude"
printf '{"model":"opus"}' > "$HKR/.claude/settings.json"
(PATH="$JQSHIM:$PATH" HOME="$HKR" "$DIR/install.sh" --hooks >/dev/null 2>&1) &
instpid=$!
# The shim's own marker, not a guessed head start: the concurrent write below
# has to land while the merge is inside the slurp, which is what widens the race.
until_file "$JQMARK" '*slurping*'
# The concurrent writer: a live Claude Code session rewriting settings.json
# mid-merge, e.g. after a permission approval.
printf '{"model":"opus","concurrent_marker":"added-by-race"}' > "$HKR/.claude/settings.json"
wait "$instpid"
instrc=$?
is "a concurrent settings.json write survives a racing --hooks merge" "added-by-race" \
   "$(jq -r '.concurrent_marker // empty' "$HKR/.claude/settings.json" 2>/dev/null)"
if [ "$instrc" -eq 0 ]; then
    bad "the raced run reports failure, not a false success" "a nonzero exit" "0"
else
    ok "the raced run reports failure, not a false success"
fi
rm -rf "$HKR" "$JQSHIM"
else
    skip_ "hooks merge (jq not installed)"
fi
rm -rf "$HK"

# --uninstall --hooks (#292): remove exactly the entries --hooks added. Every
# run points HOME and XDG_BIN_HOME at a temp dir, never the real settings.json.
echo "== install.sh --uninstall --hooks removes only cockpit's entries =="
if command -v jq >/dev/null 2>&1; then
UH=$(mktmpd); mkdir -p "$UH/.claude"
cat > "$UH/.claude/settings.json" <<'EOF'
{ "model": "opus",
  "hooks": {
    "Stop": [ { "hooks": [ { "type": "command", "command": "my-own-tool" } ] } ],
    "Other": [ { "matcher": "Bash", "hooks": [ { "type": "command", "command": "/usr/bin/scripts/agent-state done" } ] } ] },
  "zkey": { "keep": true } }
EOF
cp "$UH/.claude/settings.json" "$UH/orig.json"
UHC=$(hk_claude)
uhrun() { HOME="$UH" XDG_BIN_HOME="$UH/bin" PATH="$UHC:$PATH" "$DIR/install.sh" "$@"; }
uhrun --hooks >/dev/null 2>&1
uhrun --hooks --remove >/dev/null 2>&1
is "only the cockpit entries are gone" "$(jq -S . "$UH/orig.json")" \
    "$(jq -S . "$UH/.claude/settings.json")"

UB=$(mktmpd); mkdir -p "$UB/.claude"; printf '{ "hooks": [ broken' > "$UB/.claude/settings.json"
HOME="$UB" XDG_BIN_HOME="$UB/bin" "$DIR/install.sh" --uninstall --hooks >/dev/null 2>&1
is "and the file is unchanged" '{ "hooks": [ broken' "$(cat "$UB/.claude/settings.json")"
else
    skip_ "hooks removal (jq not installed)"
fi
echo "== install.sh --hooks sets cockpit's statusLine in a folder that has none, and keeps one there (#1813) =="
# A second account's folder (#1812) got cockpit's hooks from --hooks but no statusLine, so its
# panes wrote no usage reading. The command is spelled out here rather than read from the example:
# a merge that lost it would otherwise expect what it wrote.
if command -v jq >/dev/null 2>&1; then
SLX=$(mktmpd)
SLCMD='"${TMUX_COCKPIT_DIR:-$HOME/.tmux/plugins/tmux-cockpit}"/scripts/agent-context'
slx() {                       # <config dir> <install.sh args>...: its output, run on that dir
    local c=$1
    shift
    env -u TMUX -u TMUX_PANE HOME="$SLX" XDG_BIN_HOME="$SLX/bin" XDG_CONFIG_HOME="$SLX/cfg" \
        TMUX_TMPDIR="$SLX" CLAUDE_CONFIG_DIR="$c" "$DIR/install.sh" "$@" 2>&1
}
slseed() {                    # <config dir> <statusLine command>: a settings.json holding only it
    mkdir -p "$1" && jq -n --arg c "$2" '{statusLine: {type: "command", command: $c}}' \
        > "$1/settings.json"
}
# One of the user's own, and a lookalike that ends in the same path outside cockpit's root: both
# are theirs, as a hook's command is.
SLO="$SLX/.claude-3"
slseed "$SLO" my-line
SLF="$SLX/.claude-4"
slseed "$SLF" /opt/x/scripts/agent-context
out=$(slx "$SLO" --hooks)
slx "$SLF" --hooks >/dev/null
SLR="$SLX/.claude-6"
slseed "$SLR" "$SLCMD"
out=$(slx "$SLR" --hooks --remove)
slx "$SLO" --hooks --remove >/dev/null
slx "$SLF" --hooks --remove >/dev/null
is "--hooks --remove takes cockpit's statusLine out and keeps the user's own and a lookalike" \
   'false|"my-line"|"/opt/x/scripts/agent-context"' \
   "$(jq 'has("statusLine")' "$SLR/settings.json")|$(jq -c .statusLine.command "$SLO/settings.json")|$(jq -c .statusLine.command "$SLF/settings.json")"
# #2115: --wrap-statusline makes a statusLine of the user's own run after cockpit's
# agent-context --pass, byte for byte, and --uninstall --hooks gives it back as it was.
SLW="$SLX/.claude-w"
slw_own='printf "%s|" "$HOME" # a }'
slseed "$SLW" "$slw_own"
slx "$SLW" --hooks --wrap-statusline >/dev/null
slw_wrap=$(jq -j .statusLine.command "$SLW/settings.json")
slx "$SLW" --uninstall --hooks >/dev/null
is "#2115: --hooks --wrap-statusline runs the user's own statusLine after cockpit's, and --uninstall --hooks gives it back" \
   "$(printf '{ %s --pass 3>&4 | {\n%s\n}; } 4>&1' "$SLCMD" "$slw_own")|$slw_own" \
   "$slw_wrap|$(jq -j .statusLine.command "$SLW/settings.json")"
unset SLW slw_own slw_wrap
rm -rf "$SLX"
unset -f slseed slx
else
    skip_ "install.sh --hooks and the statusLine (jq not installed)"
fi

echo "== tree_diff never writes the agent's index =="
# Every diff runs against a COPY of the index (git add -N -A on the copy folds
# untracked files into the same diff). An `add -N` against the real index would
# rewrite the agent's own index under it mid-commit. Pinned by mtime and size.
RI=$(mktmpd); "$DIR/tests/fixtures/review/mkfix.sh" untracked "$RI" >/dev/null 2>&1
ri_stamp() { stat -c '%Y %s' "$RI/.git/index"; }
touch -d '2020-01-01 00:00:00' "$RI/.git/index" 2>/dev/null ||
    touch -t 202001010000 "$RI/.git/index"
ri_before=$(ri_stamp)
is "an untracked file is in the one diff" "1" "$(tdiff "$RI" --numstat | grep -cxF "2	0	new.txt")"
is "and the real index is byte- and mtime-identical afterwards" "$ri_before" "$(ri_stamp)"
unset -f ri_stamp
rm -rf "$RI"

fake_revdiff() {              # <bin-dir> -> <bin-dir>/revdiff
    mkdir -p "$1"
    cat > "$1/revdiff" <<'FAKERD'
#!/bin/sh
d=${FAKE_RD_DIR:?}
n=$(cat "$d/n" 2>/dev/null || echo 0); n=$((n + 1)); printf '%s\n' "$n" > "$d/n"
printf '%s\n' "$*" > "$d/argv.$n"
printf '%s\n' "$@" > "$d/args.$n"
out=; pre=; prev=
for a in "$@"; do
    case "$prev" in -o) out=$a ;; --annotations) pre=$a ;; esac
    prev=$a
done
if [ -n "$pre" ]; then
    cat "$pre" > "$d/pre.$n"
    stat -c %a "$pre" > "$d/premode.$n"
fi
[ -f "$d/out.$n" ] && [ -n "$out" ] && cat "$d/out.$n" > "$out"
[ -f "$d/err.$n" ] && cat "$d/err.$n" >&2
exit "$(cat "$d/rc.$n" 2>/dev/null || echo 0)"
FAKERD
    chmod +x "$1/revdiff"
}
echo "== tmux-review --loop: a approves — the ref is the tree, the dir is gone, the next review is the delta =="
if need_tmux "review ^A"; then :; else
RA="cockpit-ra-$$"; SOCKS="$SOCKS $RA"; RASTATE=$(mktmpd); RADIR=$(mktmpd)
RAB=$(mktmpd); RAW=$(mktmpd); fake_revdiff "$RAB"
# The first launch pins one comment; every later launch exits 0 with none.
printf '## src.go:3 (+)\nnot yet\n' > "$RAW/out.1"; echo 10 > "$RAW/rc.1"
RAENV="PATH=$(printf '%q' "$RAB"):\$PATH FAKE_RD_DIR=$(printf '%q' "$RAW")"
(
  cd "$RADIR" || exit
  export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
  git init -q -b main .; printf 'a\nb\n' > src.go; git add -A; git commit -q -m init
  printf 'a\nb\nCHANGED\n' > src.go; printf 'brand new\n' > new.txt
) >/dev/null 2>&1
# What a review must leave as it found it: the working files, the index (ls-files reads it
# without a refresh) and the branches; and every ref, of which approve adds only its own.
ra_snap() {
    ( cd "$RADIR" || exit
      find . -path ./.git -prune -o -type f -exec cksum {} + | sort
      git ls-files -s; git for-each-ref refs/heads; git symbolic-ref HEAD ) 2>/dev/null
}
ra_refs() { git -C "$RADIR" for-each-ref --format='%(refname) %(objectname)' 2>/dev/null; }
RASNAP=$(ra_snap); RAREFS=$(ra_refs)
"$TMUX_REAL" -L "$RA" -f /dev/null new-session -d -s t -x 100 -y 30 -c "$RADIR" \
    'exec -a claude bash' >/dev/null 2>&1
"$TMUX_REAL" -L "$RA" set -g @cockpit_agents_glob \
    '|claude|codex|aider|cursor|opencode|gemini|crush|' >/dev/null 2>&1
# #2116: an agent's name is the plugin's format, which the board reads: the shared formats, the
# real file, without the bar.
"$TMUX_REAL" -L "$RA" set -g @cockpit_statusbar off \; \
    source-file "$DIR/scripts/lib/statusbar.conf" >/dev/null 2>&1
RAAP=$("$TMUX_REAL" -L "$RA" list-panes -t t: -F '#{pane_id}')
"$TMUX_REAL" -L "$RA" set-option -p -t "$RAAP" @cockpit_review pending >/dev/null 2>&1
# a title of its own, so the prompt's label does not wait on the window's automatic-rename
"$TMUX_REAL" -L "$RA" set-option -p -t "$RAAP" @cockpit_title 'ra agent' >/dev/null 2>&1
# new-window, not split-window: each control shell gets its own full-height
# window; -p still targets RAAP explicitly, so which window the loop runs from
# is moot.
ra_shell() { local p       # waited for on its process: the name reads bash early (#1079)
    p=$("$TMUX_REAL" -L "$RA" new-window -d -t t: -P -F '#{pane_id}' 'exec bash')
    pane_runs "$RA" "$p" bash bash; printf '%s' "$p"
}
RACTL=$(ra_shell)
RASESS=$(TMUX="$SOCKDIR/$RA,0,0" XDG_STATE_HOME="$RASTATE" "$COCKPIT_TUI_BIN" review-name "$RAAP" "$RADIR")
"$TMUX_REAL" -L "$RA" send-keys -t "$RACTL" \
    "$RAENV XDG_STATE_HOME=$(printf '%q' "$RASTATE") '$DIR/scripts/tmux-review' -p $RAAP -c rac" Enter
review_enter "$RA" "$RACTL"
# Deliver it (the pane is idle: a paste), then re-open and approve.
review_key "$RA" "$RACTL" d
until_cap "$RA" "$RAAP" '*not yet*' && ok "the batch lands in the agent pane" ||
    bad "the batch lands in the agent pane" "not yet" \
    "$("$TMUX_REAL" -L "$RA" capture-pane -p -t "$RAAP")"
until_file "$RASESS/delivered.md" '*not yet*' &&
    ok "a delivered batch is archived as delivered.md" ||
    bad "a delivered batch is archived as delivered.md" \
    "not yet in delivered.md" "$(ls "$RASESS" 2>/dev/null)"
# done_store() appends to delivered.md and unlinks the store as two statements,
# so the poll above can land between them. Poll the store path itself.
for i in $(seq 1 40); do [ -e "$RASESS/comments.md" ] || break; sleep 0.1; done
RACTL2=$(ra_shell)
"$TMUX_REAL" -L "$RA" send-keys -t "$RACTL2" \
    "$RAENV XDG_STATE_HOME=$(printf '%q' "$RASTATE") '$DIR/scripts/tmux-review' -p $RAAP -c rac" Enter
review_enter "$RA" "$RACTL2"
# approve() works on a COPY of the index (scratch_index, shared with tree_diff) --
# the agent's real index must read back byte-unchanged mtime-wise.
RAIDXBEFORE=$(stat -c %Y "$RADIR/.git/index" 2>/dev/null)
review_key "$RA" "$RACTL2" a
for i in $(seq 1 40); do [ -e "$RASESS" ] || break; sleep 0.1; done
is "approve never writes the real index" "$RAIDXBEFORE" \
    "$(stat -c %Y "$RADIR/.git/index" 2>/dev/null)"
RAREF=$(git -C "$RADIR" rev-parse -q --verify refs/cockpit/reviewed/main 2>/dev/null)
is "a wrote the checkpoint ref to a tree" "tree" \
    "$(git -C "$RADIR" cat-file -t "$RAREF" 2>/dev/null)"
is "a review and its approve leave the working files, the index and the branches as they were" \
    "$RASNAP" "$(ra_snap)"
is "approve adds or moves no ref but refs/cockpit/reviewed/main" "refs/cockpit/reviewed/main" \
    "$({ printf '%s\n' "$RAREFS"; ra_refs; } | sort | uniq -u | cut -d' ' -f1 | sort -u)"
# --delta asks tmux about the pane, so it runs on THIS server (run-shell), not the suite's.
is "--delta says so (exit 1)" "D=1" \
    "$("$TMUX_REAL" -L "$RA" \
    run-shell "XDG_STATE_HOME=$(printf '%q' "$RASTATE") '$DIR/scripts/tmux-review' --delta $RAAP; echo D=\$?" \
    2>/dev/null | tail -1)"
unset RASNAP RAREFS; unset -f ra_shell ra_snap ra_refs
"$TMUX_REAL" -L "$RA" kill-server >/dev/null 2>&1
fi

echo "== tmux-review: a kept comment goes only by the human's own answer or a delivery (#3363) =="
if need_tmux "review keeps"; then :; else
KC="cockpit-kept-$$"; SOCKS="$SOCKS $KC"; KCT=$(mktmpd); mkdir "$KCT/r" "$KCT/w"; fake_revdiff "$KCT/b"
( cd "$KCT/r" && git init -q -b main . && for f in 'a "1].txt' b.txt; do printf 'a\nb\nc\n' > "$f"; done &&
  git add -A && git -c user.name=t -c user.email=t@e commit -qm i && printf 'a\nB2\nC3\n' > b.txt ) >/dev/null 2>&1
"$TMUX_REAL" -L "$KC" -f /dev/null new-session -d -s t -x 100 -y 40 -c "$KCT/r" 'exec -a claude bash' >/dev/null 2>&1
"$TMUX_REAL" -L "$KC" set -g @cockpit_agents_glob '|claude|' >/dev/null 2>&1
KCP=$("$TMUX_REAL" -L "$KC" list-panes -t t: -F '#{pane_id}')
KCS=$(TMUX="$SOCKDIR/$KC,0,0" XDG_STATE_HOME="$KCT/s" "$COCKPIT_TUI_BIN" review-name "$KCP" "$KCT/r")
mkdir -p "$KCS"
printf '## %s (+)\n> %s\n%s\n\n' 'a "1].txt:2' 'B quoted' 'on a file with no changes' b.txt:2 B2 'was so' \
    b.txt:3 C3 'the user deletes it' > "$KCS/comments.md"
# 1: one comment cannot be shown, one is edited, one deleted. 2: words of another version, and
# nothing comes back. Then no changes are left, so revdiff is not started a third time.
printf 'warning: --annotations: file "a \\"1].txt" not in diff, dropping annotation\n' > "$KCT/w/err.1"
printf '## b.txt:2 (+)\nis now so\n' > "$KCT/w/out.1"; echo 10 > "$KCT/w/rc.1"
echo 'some comments have no place here' > "$KCT/w/err.2"
# r until the pane shows <pattern>: the question takes no key that comes too soon after it is drawn
kc_again() {
    local i
    for i in 1 2 3 4 5 6 7 8 9 10; do
        "$TMUX_REAL" -L "$KC" send-keys -t "$KCW" r; sleep 1
        # shellcheck disable=SC2254  # $1 is meant as a glob
        case "$("$TMUX_REAL" -L "$KC" capture-pane -p -J -t "$KCW")" in $1) return 0 ;; esac
    done
    return 1
}
KCW=$("$TMUX_REAL" -L "$KC" new-window -d -t t: -P -F '#{pane_id}' 'exec bash'); pane_runs "$KC" "$KCW" bash bash
"$TMUX_REAL" -L "$KC" send-keys -t "$KCW" "PATH=$(printf '%q' "$KCT/b"):\$PATH FAKE_RD_DIR=$(printf '%q' "$KCT/w") \
XDG_STATE_HOME=$(printf '%q' "$KCT/s") '$DIR/scripts/tmux-review' -p $KCP -c kcc" Enter
until_cap "$KC" "$KCW" "*2 comments, not sent yet*1 of them wasn't shown*"
is "a comment that revdiff could not show stays with its quote, an edited one is there once, a deleted one goes" \
    '## b.txt:2 (+)|> B2|is now so||## a "1].txt:2 (+)|> B quoted|on a file with no changes||' \
    "$(tr '\n' '|' < "$KCS/comments.md")"
kc_again '*2 comments, not sent yet*did not come back*' &&
    ok "a line of revdiff's that is not known keeps every comment" ||
    bad "a line of revdiff's that is not known keeps every comment" "2 comments, said" \
        "$("$TMUX_REAL" -L "$KC" capture-pane -p -t "$KCW")"
git -C "$KCT/r" -c user.name=t -c user.email=t@e commit -qam all
kc_again '*2 comments, not sent yet*no changes now*' &&
    is "with no changes left the question comes at once, with the comments" "2 2" \
        "$(cat "$KCT/w/n") $(grep -c '^## ' "$KCS/comments.md")" ||
    bad "with no changes left the question comes at once, with the comments" "2 comments, no changes now" \
        "$("$TMUX_REAL" -L "$KC" capture-pane -p -t "$KCW")"
review_key "$KC" "$KCW" d
until_file "$KCS/delivered.md" '*is now so*B quoted*on a file with no changes*' &&
    until_cap "$KC" "$KCP" '*is now so*B quoted*on a file with no changes*' &&
    ok "a delivery hands over both, the one that was not shown with its quote" ||
    bad "a delivery hands over both, the one that was not shown with its quote" "both in the pane and in delivered.md" \
        "$("$TMUX_REAL" -L "$KC" capture-pane -p -t "$KCP"; cat "$KCS/delivered.md" 2>/dev/null)"
# #3367: the review's pane goes while revdiff runs. A stand-in that, as revdiff does, then writes
# its comments to its history only, and some time after the signal. The user deleted one before.
cat > "$KCT/b/revdiff" <<'CUTRD'
#!/usr/bin/env -S python3 -I
# python and no shell, which cannot catch a signal that it was started with ignored, as revdiff can
import os, signal, sys, time
def end(*_):
    time.sleep(1)
    h = sys.argv[sys.argv.index("--history-dir") + 1] + "/r"
    os.makedirs(h)
    open(h + "/1.md", "w").write("# Review: now\npath: r\n\n## Annotations\n\n## b.txt:3 (+)\ntyped\n\n---\n\n"
                                 " ## Diff\n\n---\n\n## Diff\n\n+D4\n")
    os._exit(0)
signal.signal(signal.SIGHUP, end); signal.signal(signal.SIGTERM, end)
signal.signal(signal.SIGINT, signal.SIG_IGN)
open(os.environ["FAKE_RD_DIR"] + "/up", "w").close()
time.sleep(120)
CUTRD
printf 'a\nB2\nD4\n' > "$KCT/r/b.txt"
kc_cut() {                    # <title> <command>
    rm -rf -- "$KCS" "$KCT/w/up"; mkdir -p "$KCS"
    printf '## b.txt:2 (+)\n> B2\nthe user deletes it\n\n' > "$KCS/comments.md"
    KCW=$("$TMUX_REAL" -L "$KC" new-window -d -t t: -P -F '#{pane_id}' 'exec bash'); pane_runs "$KC" "$KCW" bash bash
    local i sid; sid=$("$TMUX_REAL" -L "$KC" display -p -t "$KCW" '#{pane_pid}')
    "$TMUX_REAL" -L "$KC" send-keys -t "$KCW" "export PATH=$(printf '%q' "$KCT/b"):\$PATH FAKE_RD_DIR=$(printf '%q' "$KCT/w") \
XDG_STATE_HOME=$(printf '%q' "$KCT/s"); $2" Enter
    case $2 in *cockpit-board*)
        until_cap "$KC" "$KCW" '*Board  1 working*'; "$TMUX_REAL" -L "$KC" send-keys -t "$KCW" r ;;
    esac
    until_out 0 sh -c 'test -e "$1"; echo $?' sh "$KCT/w/up"
    "$TMUX_REAL" -L "$KC" send-keys -t "$KCW" C-c; sleep 0.5    # as in an editor opened from revdiff
    "$TMUX_REAL" -L "$KC" kill-pane -t "$KCW"
    until_file "$KCS/comments.md" '*typed*'
    for ((i = 0; i < POLLS; i++)); do pgrep -s "$sid" >/dev/null || break; sleep 0.1; done
    is "$1" '## b.txt:3 (+)|> D4|typed||---|| ## Diff|| left: 0' \
        "$(tr '\n' '|' < "$KCS/comments.md") left: $(pgrep -s "$sid" | grep -c .)"
}
kc_cut "a review whose terminal closes keeps what was typed in it, what the user deleted in it goes, and no process stays" \
    "'$DIR/scripts/tmux-review' -p $KCP -c kcc"
# exec: the board is the terminal's first process, as in a popup, and the kernel tells only that one
"$TMUX_REAL" -L "$KC" set -p -t "$KCP" @panestate running
kc_cut "#3370: and the same for a review opened from the board" "exec '$DIR/scripts/cockpit-board' -c kcc"
"$TMUX_REAL" -L "$KC" kill-server >/dev/null 2>&1; rm -rf "$KCT"; unset -f kc_again kc_cut
fi

echo "== repo git config cannot run commands through a review =="
GH=$(mktmpd); GHM="$GH/marker"
# The marker is the whole signal, so a plant never reads stdin (#214): git hands
# core.fsmonitor, textconv and the diff commands its caller's stdin, and a bare
# cat there blocked forever whenever that was an open terminal or socket.
for h in fsmon textconv dcmd extdiff clean proc gpg pager cfghook; do
    printf '#!/bin/sh\nm=${GH_MARK:-%s}\necho %s >> "$m"\ncat </dev/null\n' "$(tq "$GHM")" "$h" > "$GH/$h"
    chmod +x "$GH/$h"
done
( cd "$GH" && mkdir r && cd r && git init -q -b main . \
  && printf 'a\n' > f.txt && printf '* diff=evil filter=evil\n' > .gitattributes \
  && git add -A && git -c user.name=t -c user.email=t@t commit -qm i && printf 'b\n' >> f.txt \
  && mkdir -p hk && printf '#!/bin/sh\nm=${GH_MARK:-%s}\necho hook >> "$m"\n' "$(tq "$GHM")" > hk/post-checkout &&
      chmod +x hk/post-checkout \
  && git config core.fsmonitor "$GH/fsmon" && git config diff.evil.textconv "$GH/textconv" \
  && git config diff.evil.command "$GH/dcmd" && git config diff.external "$GH/extdiff" \
  && git config filter.evil.clean "$GH/clean" && git config log.showSignature true \
  && git config gpg.program "$GH/gpg" && git config core.hooksPath hk &&
      git config core.pager "$GH/pager" ) >/dev/null 2>&1
# Plain git on purpose: the control that proves the plants fire. Its </dev/null and
# the ones below are the second guard, should a plant ever read stdin again.
git -C "$GH/r" diff HEAD </dev/null >/dev/null 2>&1
case "$(cat "$GHM" 2>/dev/null)" in *fsmon*) ok "the planted config fires under plain git" ;;
    *) bad "the planted config fires under plain git" "fsmon in the marker" \
            "$(cat "$GHM" 2>/dev/null)" ;;
    esac
rm -f "$GHM"
tdiff "$GH/r" </dev/null >/dev/null 2>&1
is "and nothing it names runs under tree_diff" "" "$(cat "$GHM" 2>/dev/null)"
# #2895: from git 2.54 a repo's config can name a hook as well, which core.hooksPath does not
# cover. One on post-index-change, which a review's writes to its index copy fire. The control
# is plain git's add on an index copy, with core.hooksPath=/dev/null. An older git has no such
# hooks, so there the rows skip. The revdiff rows below run with this hook in the config too.
ghv=$(git version); ghv=${ghv#git version }; ghm=${ghv#*.}
if [ "${ghv%%.*}" -lt 2 ] || { [ "${ghv%%.*}" -eq 2 ] && [ "${ghm%%.*}" -lt 54 ]; }; then
    skip_ "#2895: a hook the repo's config names does not run under tree_diff (git $ghv has no such hooks)"
else
    git -C "$GH/r" config hook.evil.command "$(tq "$GH/cfghook")" &&
        git -C "$GH/r" config hook.evil.event post-index-change
    rm -f "$GHM"; cp "$GH/r/.git/index" "$GH/idx"
    GIT_INDEX_FILE="$GH/idx" git -C "$GH/r" -c core.hooksPath=/dev/null add -A </dev/null >/dev/null 2>&1
    case "$(cat "$GHM" 2>/dev/null)" in
        *cfghook*) ok "#2895: a hook the repo's config names fires under plain git, core.hooksPath=/dev/null or not" ;;
        *) bad "#2895: a hook the repo's config names fires under plain git, core.hooksPath=/dev/null or not" \
               "cfghook in the marker" "$(cat "$GHM" 2>/dev/null)" ;;
    esac
    rm -f "$GHM"
    tdiff "$GH/r" </dev/null >/dev/null 2>&1
    is "#2895: and it does not run under tree_diff" "" "$(cat "$GHM" 2>/dev/null)"
fi
unset ghv ghm
# #2887: revdiff runs its own git, so the review puts scripts/revdiff-git/git first on its PATH,
# which runs each through git(). The real revdiff in a private pane, on the repo above with a
# smudge filter and a post-index-change hook added, an embedded repo committed as a gitlink with a
# filter of its own, and f.txt's textconv driver named with a non-UTF-8 byte. The embedded file
# changes at its size under an old mtime, so a
# git status inside that repo hashes it through its filter. CI installs no revdiff: there these
# rows skip.
if ! command -v revdiff >/dev/null 2>&1; then
    skip_ "#2887: a review's revdiff runs nothing the repo's config names (no revdiff on PATH)"
elif need_tmux "#2887: a review's revdiff runs nothing the repo's config names"; then :; else
    GHS="cockpit-rgc-$$"; SOCKS="$SOCKS $GHS"; mkdir -p "$GH/s"; : > "$GH/s/comments.md"
    printf '#!/bin/sh\nm=${GH_MARK:-%s}\necho smudge >> "$m"\ncat </dev/null\n' "$(tq "$GHM")" > "$GH/smudge"
    printf '#!/bin/sh\nm=${GH_MARK:-%s}\necho hook >> "$m"\n' "$(tq "$GHM")" > "$GH/r/hk/post-index-change"
    printf '#!/bin/sh\nm=${GH_MARK:-%s}\necho embclean >> "$m"\ncat </dev/null\n' "$(tq "$GHM")" > "$GH/embclean"
    chmod +x "$GH/smudge" "$GH/r/hk/post-index-change" "$GH/embclean"
    git -C "$GH/r" config filter.evil.smudge "$GH/smudge"
    ghn=$(printf 'n\377')
    ( cd "$GH/r" && git init -q emb && cd emb && printf 'a\n' > e \
      && printf '* filter=embf\n' > .gitattributes \
      && git add -A && git -c user.name=t -c user.email=t@t commit -qm i \
      && git config filter.embf.clean "$GH/embclean" && printf 'b\n' > e && touch -d 2001-01-01 e \
      && cd .. && git add emb && printf 'f.txt diff=%s\n' "$ghn" >> .gitattributes \
      && git config "diff.$ghn.textconv" "$GH/textconv" \
      && git -c user.name=t -c user.email=t@t -c filter.evil.clean= -c filter.evil.required=false \
             commit -qm emb -- emb .gitattributes
    ) </dev/null >/dev/null 2>&1
    printf 'cockpit-shown-2887\n' >> "$GH/r/f.txt"
    "$TMUX_REAL" -L "$GHS" -f /dev/null new-session -d -s t -x 160 -y 40 -c "$GH/r" \
        'exec sleep 3600' >/dev/null 2>&1
    gh_run() {                # <command> <done file> -> the pane that runs it, then writes its status
        "$TMUX_REAL" -L "$GHS" new-window -P -F '#{pane_id}' -d -t t: -c "$GH/r" \
            "$1; echo \$? > $(tq "$2"); exec sleep 3600"
    }
    gh_key() { "$TMUX_REAL" -L "$GHS" send-keys -t "$1" "$2" >/dev/null 2>&1; }
    # The control: revdiff alone runs the repo's fsmonitor. Its plants write to a marker of its
    # own, GH_MARK, which only the control's command sets: revdiff ends on q without waiting for a
    # git it started, and such a git, still on its way to the clean filter, writes after it. The
    # review's rows read GHM, which nothing of the control's writes.
    rm -f "$GHM"; ghp=$(gh_run "GH_MARK=$(tq "$GH/ctl") revdiff" "$GH/rd.rc")
    POLLS=300 until_out '*fsmon*' cat "$GH/ctl"; gh_key "$ghp" q
    POLLS=300 until_out '[0-9]*' cat "$GH/rd.rc"
    is "#2887: the planted config fires under the real revdiff alone" "fsmon" \
       "$(grep -m1 -x fsmon "$GH/ctl" 2>/dev/null)"
    rm -f "$GHM"
    ghp=$(gh_run "$(tq "$DIR/scripts/tmux-review") --loop $(tq "$GH/r") $(tq "$GH/s/comments.md")" \
        "$GH/rv.rc")
    ghs=no
    POLLS=300 until_out '*cockpit-shown-2887*' "$TMUX_REAL" -L "$GHS" capture-pane -p -t "$ghp" &&
        ghs=yes
    gh_key "$ghp" q
    POLLS=300 review_enter "$GHS" "$ghp"
    review_key "$GHS" "$ghp" l
    POLLS=300 until_out '[0-9]*' cat "$GH/rv.rc"
    is "#2887: a review's revdiff still shows the text file's change" "yes" "$ghs"
    is "and the review leaves on l: exit 0" "0" "$(cat "$GH/rv.rc" 2>/dev/null)"
    # revdiff ends without waiting for the gits it started: a short wait lets a late one land
    # before the marker is read.
    sleep 1
    is "and nothing either repo's config names ran: fsmonitor, textconv, filters, hooks" "" \
       "$(sort -u "$GHM" 2>/dev/null | tr '\n' ' ')"
    # A filter driver whose name is not UTF-8 cannot be blanked the same way on every system (a
    # timeout with a UTF-8 argument parser refuses the argument), so git.sh refuses its repo: in a
    # repo of its own, the review exits 125, says why, and runs none of it.
    ( cd "$GH" && mkdir q && cd q && git init -q -b main . && printf 'a\n' > g.txt \
      && printf 'g.txt filter=%s\n' "$ghn" > .gitattributes \
      && git add -A && git -c user.name=t -c user.email=t@t commit -qm i && printf 'b\n' >> g.txt \
      && git config "filter.$ghn.clean" "$GH/embclean" ) </dev/null >/dev/null 2>&1
    rm -f "$GHM"; mkdir -p "$GH/sq"; : > "$GH/sq/comments.md"
    ghp=$(gh_run "$(tq "$DIR/scripts/tmux-review") --loop $(tq "$GH/q") $(tq "$GH/sq/comments.md") 2>&1" \
        "$GH/rq.rc")
    POLLS=300 until_out '[0-9]*' cat "$GH/rq.rc"
    is "#2887: a repo whose filter driver name is not UTF-8 is refused: exit 125" "125" \
       "$(cat "$GH/rq.rc" 2>/dev/null)"
    ghs=no
    POLLS=300 until_out '*filter has an unsafe name*' "$TMUX_REAL" -L "$GHS" capture-pane -p -t "$ghp" &&
        ghs=yes
    is "and it says why, in its own words" "yes" "$ghs"
    is "and nothing that repo's config names ran" "" "$(sort -u "$GHM" 2>/dev/null | tr '\n' ' ')"
    unset -f gh_run gh_key; unset ghp ghs ghn
    end_block "$GH" -L "$GHS"
fi

# bs_box <dir>: a faked box for bootstrap.sh (#947). HOME is <dir>/h: every plugin is cloned
# already and ~/.tmux.conf loads cockpit, so the plugins and config steps act on nothing.
# <dir>/bin holds stubs for sudo, every package manager bootstrap.sh knows, git, curl, wget, gh,
# cargo, make, cc and gcc. Each logs its argv to <dir>/calls. sudo and apt-get exit 0, the rest
# 1, and the apt-get stub makes every box an apt box, so the build is reached the same way
# everywhere. A row runs bootstrap.sh with HOME=<dir>/h and PATH=<dir>/bin:/usr/bin:/bin.
bs_box() {                    # <dir>
    local c
    mkdir -p "$1/bin" "$1/h/.tmux/plugins" && : > "$1/calls" || return 1
    for c in tpm tmux-sensible tmux-yank; do
        mkdir -p "$1/h/.tmux/plugins/$c/.git"
    done
    printf '# mine\nrun-shell %s/cockpit.tmux\n' "$DIR" > "$1/h/.tmux.conf"
    for c in sudo apt-get dnf pacman zypper brew git curl wget gh cargo make cc gcc; do
        printf '#!/bin/sh\necho "%s $*" >> %s\n' "$c" "$(tq "$1/calls")" > "$1/bin/$c"
        case $c in sudo|apt-get) echo 'exit 0' ;; *) echo 'exit 1' ;; esac >> "$1/bin/$c"
    done
    chmod +x "$1/bin/"*
}

# bs_pinned <dir> <PIN> <tarball> [<PIN> <tarball>...]: <dir>/p/bootstrap.sh, a copy whose
# <PIN>= line holds that tarball's own sha256, beside install.sh and a link to the scripts. A
# row whose curl serves a stub tarball runs it, so the stub passes the pin and the build goes on.
bs_pinned() {
    local o=$1 h se=()
    shift
    while [ $# -ge 2 ]; do
        h=$(sha256sum < "$2") || return 1
        se+=(-e "s/^$1=.*/$1=${h%% *}/")
        shift 2
    done
    mkdir -p "$o/p" && sed "${se[@]}" "$DIR/bootstrap.sh" > "$o/p/bootstrap.sh" &&
        chmod +x "$o/p/bootstrap.sh" && cp "$DIR/install.sh" "$o/p/" &&
        ln -s "$DIR/scripts" "$o/p/scripts"
}

echo "== a diff that cannot be read is said, not shown as a clean tree (#944) =="
# tree_diff returns 1 and prints nothing when it cannot make its scratch dir (#943 refuses
# one it did not make), and its readers took that for no changes. A mktemp that fails -d
# from its Nth call on, counted, plays it; every other mktemp is the real one. tmux goes
# through a shim onto a private socket, as in the #330 block: never the user's server.
if need_tmux "an unreadable diff in tmux-review"; then :; else
UD="cockpit-ud-$$"; SOCKS="$SOCKS $UD"; UDD=$(mktmpd); mkdir -p "$UDD/bin" "$UDD/st"
( export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
  git init -q -b main "$UDD/r" && cd "$UDD/r" && printf 'a\n' > f && git add f \
  && git commit -q -m one && git switch -q -c feat && printf 'b\n' >> f \
  && git commit -q -am two && printf 'c\n' >> f ) >/dev/null 2>&1
udf='#!/bin/sh\ncase "$1" in -d) n=$(cat %q 2>/dev/null || echo 0); n=$((n+1))\n'
udf+='    echo "$n" > %q; [ "$n" -lt "$(cat %q)" ] || exit 1 ;; esac\nexec %q "$@"\n'
# shellcheck disable=SC2059  # the format is built above, from literals only
printf "$udf" "$UDD/n" "$UDD/n" "$UDD/from" "$(command -v mktemp)" > "$UDD/bin/mktemp"
printf '#!/bin/sh\nexit 0\n' > "$UDD/bin/revdiff"
cat > "$UDD/bin/tmux" <<SHIMEOF
#!/bin/sh
case "\$*" in *'#{client_width} #{client_height}'*) printf '106 50\\0371\n'; exit 0 ;; esac   # marked_read's row
case "\$1" in
    display-popup) for a; do :; done; sh -c "\$a" >/dev/null 2>&1; exit 0 ;;
    list-clients) echo '0 c1'; exit 0 ;;
    display-message) for a; do :; done
        printf '%s\\n' "\$a" >> $(printf %q "$UDD/msgs") ;;
esac
exec $(printf %q "$TMUX_REAL") -L $(printf %q "$UD") "\$@"
SHIMEOF
chmod +x "$UDD/bin/mktemp" "$UDD/bin/revdiff" "$UDD/bin/tmux"
ud() {                        # <fail -d from this call> <stdin> -> the loop's status
    rm -f "$UDD/n"; echo "$1" > "$UDD/from"; : > "$UDD/msgs"
    feed "$2" env -u TMUX PATH="$UDD/bin:$PATH" XDG_STATE_HOME="$UDD/st" REVIEW_CLIENT=c1 \
        "$DIR/scripts/tmux-review" --loop "$UDD/r" "$UDD/store" >/dev/null 2>&1
}
# The popup: the first tree_diff fails. It says so, and opens no review.
ud 1 ""; udrc=$?
is "the review popup says the diff could not be read, status 124 (no review opened)" \
   "#[nodim]cockpit: no review, git failed in $UDD/r. Run git status there to see why|124" "$(head -1 "$UDD/msgs")|$udrc"
# --request, the agent's way in: the popup's loop cannot read the diff, and the agent is told
# so on stderr with status 1, not 0, which the skill reads as a review with no comments.
"$TMUX_REAL" -L "$UD" -f /dev/null new-session -d -s t -c "$UDD/r" 'exec sleep 300' \
    >/dev/null 2>&1
UDP=$("$TMUX_REAL" -L "$UD" display -p -t t '#{pane_id}')
rm -f "$UDD/n" "$UDD/store"; echo 1 > "$UDD/from"
udo=$(env -u TMUX PATH="$UDD/bin:$PATH" XDG_STATE_HOME="$UDD/st" \
    "$DIR/scripts/tmux-review" --request "$UDP" 2>&1 >/dev/null </dev/null); udrc=$?
is "--request, when the diff cannot be read, fails and says why" \
   "1|tmux-review: no review opened|could not read the diff in $UDD/r" \
   "$udrc|$(feed "$udo" head -2 | paste -sd'|')"
"$TMUX_REAL" -L "$UD" kill-server >/dev/null 2>&1
unset -f ud; unset UD UDD UDP udrc udo udf
fi

echo "== tmux-review: the rc 20 --deliver run-shell passes a # in the repo path through literally (#329) =="
# run-shell expands formats: without fesc a dir named x#S... reached --deliver
# as x<session>..., and without its shq'd dir the "Paths are relative" line went.
# #2954: the stub loses the first run-shell as tmux's format time limit can, with exit 0 and nothing
# started. The review still comes, by the second.
if need_tmux "tmux-review rc 20 run-shell"; then :; else
RD9="cockpit-rd9-$$"; SOCKS="$SOCKS $RD9"; RD9D=$(mktmpd); RD9S=$(mktmpd)
RD9R="$RD9D/x#S#(touch MARK)"
mkdir -p "$RD9R"
( cd "$RD9R" && git init -q -b main . && printf 'a\n' > f && git add f \
  && git -c user.name=t -c user.email=t@t commit -qm i && printf 'a\nb\n' > f ) >/dev/null 2>&1
RD9B=$(mktmpd); RD9W=$(mktmpd); fake_revdiff "$RD9B"
printf '## f:2 (+)\nRD9-MARKER\n' > "$RD9W/out.1"; echo 10 > "$RD9W/rc.1"
"$TMUX_REAL" -L "$RD9" -f /dev/null new-session -d -s t -x 400 -y 50 -c "${RD9R//#/##}" \
    'exec -a claude bash' >/dev/null 2>&1
"$TMUX_REAL" -L "$RD9" set -g @cockpit_agents_glob '|claude|' >/dev/null 2>&1
RD9P=$("$TMUX_REAL" -L "$RD9" list-panes -t t: -F '#{pane_id}')
until_out claude "$TMUX_REAL" -L "$RD9" display-message -p -t "$RD9P" '#{pane_current_command}'
RD9SHIM=$(mktmpd)
printf '#!/bin/sh\n[ "$1" != run-shell ] || { echo >> "%s"; [ -s "%s" ] || { echo > "%s"; exit 0; }; }\nexec "%s" -L "%s" "$@"\n' \
    "$RD9SHIM/starts" "$RD9SHIM/lost" "$RD9SHIM/lost" "$TMUX_REAL" "$RD9" > "$RD9SHIM/tmux"
chmod +x "$RD9SHIM/tmux"
RD9C=$("$TMUX_REAL" -L "$RD9" new-window -d -P -F '#{pane_id}' -t t: \
    "PATH=$(tq "$RD9SHIM:$RD9B:$PATH") FAKE_RD_DIR=$(tq "$RD9W") XDG_STATE_HOME=$(tq "$RD9S") \
$(tq "$DIR/scripts/tmux-review") -p '$RD9P' -c rd9c; exec sleep 60")
review_enter "$RD9" "$RD9C"
review_key "$RD9" "$RD9C" d
RD9ROOT=$(git -C "$RD9R" rev-parse --show-toplevel)
if until_cap "$RD9" "$RD9P" '*RD9-MARKER*'; then ok "the review is delivered through run-shell"
else
    bad "the review is delivered through run-shell" "RD9-MARKER in the pane" \
        "$("$TMUX_REAL" -L "$RD9" capture-pane -p -J -t "$RD9P")"
fi
case "$("$TMUX_REAL" -L "$RD9" capture-pane -p -J -t "$RD9P")" in
    *"Paths are relative to $RD9ROOT."*) ok "and --deliver got the repo path literally" ;;
    *) bad "and --deliver got the repo path literally" "Paths are relative to $RD9ROOT." \
         "$("$TMUX_REAL" -L "$RD9" capture-pane -p -J -t "$RD9P" | grep -a 'relative')" ;;
esac
is "#2954: a delivery whose first start tmux loses still comes, once" "2 starts, 1 review" \
    "$(grep -c '' "$RD9SHIM/starts") starts, $("$TMUX_REAL" -L "$RD9" capture-pane -p -J -S - -t "$RD9P" | grep -c RD9-MARKER) review"
is "and nothing ran" "no" \
    "$([ -e "$RD9D/MARK" ] || [ -e "$DIR/MARK" ] || [ -e MARK ] && echo yes || echo no)"
"$TMUX_REAL" -L "$RD9" kill-server >/dev/null 2>&1
rm -f "$DIR/MARK" MARK
fi

echo "== bootstrap.sh's tmux build refuses a tarball off its pin and configures nothing (#947) =="
# Each row runs on bs_box's faked box, and nothing leaves it. COCKPIT_GITHUB is an empty file://
# dir. The tmux stub prints version 3.7, so the build runs; a revdiff stub at the pin keeps it
# off fetch_tool. The curl stub serves a local tarball whose configure only leaves a mark and
# fails. The third field counts make, cc and gcc calls.
# pin: the real script. The tarball is off the pin, so the build says so
# and configures nothing, and no "TLS only" note is left (#1465).
bt_v=$(sed -n 's/.*TMUX_BUILD=\([0-9.]*[a-z]*\).*/\1/p' "$DIR/bootstrap.sh")
bt_run() {      # tmux pin <check> -> "<mark>,<FAIL>,<TLS only>|<FAIL>|<cc>"
    local o k c what='the tmux build' t b=$DIR/bootstrap.sh
    o=$(mktmpd); bs_box "$o"; mkdir -p "$o/cwd" "$o/rel"
    k=$o/configured t=$o/plain
    mkdir -p "$t" "$o/pack/tmux-$bt_v"
    printf '#!/bin/sh\nprintf "%%s\\n" "$@" > %s\nexit 1\n' "$(tq "$k")" \
        > "$o/pack/tmux-$bt_v/configure"
    chmod +x "$o/pack/tmux-$bt_v/configure"; (cd "$o/pack" && tar -czf ../t.tgz "tmux-$bt_v")
    { printf '#!/bin/sh\necho "curl $*" >> %s\n' "$(tq "$o/calls")"
      printf 'while [ $# -gt 0 ]; do [ "$1" = -o ] && exec cp %s "$2"; shift; done\nexit 1\n' \
          "$(tq "$o/t.tgz")"; } > "$o/bin/curl"
    printf '#!/bin/sh\necho "version: 1.13.0"\n' > "$o/bin/revdiff"
    printf '#!/bin/sh\ncase $1 in -V) echo "tmux %s" ;; esac\nexit 0\n' 3.7 > "$o/bin/tmux"
    chmod +x "$o/bin/"*
    (cd "$o/cwd" && env -u TMUX -u TMUX_PANE HOME="$o/h" PATH="$o/bin:/usr/bin:/bin" \
        TMPDIR="$t" COCKPIT_GITHUB="$(file_url "$o/rel")" timeout 60 \
        "$b" </dev/null >"$o/out" 2>&1)
    c="$([ -e "$k" ] && echo ran || echo not),$(
             grep -cxF "  FAIL:  tmux-$bt_v checksum mismatch -- NOT built" "$o/out"),$(
             grep -c 'TLS only' "$o/out")"
    printf '%s|%s|%s' "$c" \
        "$(grep -cxF "  FAIL:  no temp dir for $what (own_tmpdir: $3)" "$o/out")" \
        "$(grep -cE '^(make|cc|gcc) ' "$o/calls")"
}
is "the tmux build: a tarball off its pin is refused, says so, and configures nothing" \
   "not,1,0|0|0" "$(bt_run tmux pin none)"
unset -f bt_run; unset bt_v
echo "== bootstrap.sh --no-sudo builds tmux's libraries from source and calls no sudo (#189) =="
# --no-sudo is for a box where sudo cannot run: no tty for its password, or no rights. No step
# calls sudo, and the tmux build makes libevent and ncurses, static, in its temp dir for tmux
# to link in, so no -dev package is needed. Each row runs on bs_box's faked box with tmux 3.7,
# so the build runs. Its curl serves, by the url's last name, a local tarball whose configure
# logs its argv to <o>/conf-<name> and exits 0, and its make exits 0: every step runs and
# nothing compiles. A stub tarball never matches a pin, so a row that needs the build to go on
# runs a copy of bootstrap.sh whose pins are the stub tarballs' own sha256.
if ! command -v sha256sum >/dev/null 2>&1; then skip_ "bootstrap.sh --no-sudo (no sha256sum)"
else
ns_le=$(sed -n 's/^LIBEVENT_V=//p' "$DIR/bootstrap.sh")
ns_nc=$(sed -n 's/^NCURSES_V=//p' "$DIR/bootstrap.sh")
ns_tv=$(sed -n 's/.*TMUX_BUILD=\([0-9.]*[a-z]*\).*/\1/p' "$DIR/bootstrap.sh")
ns_box() {                    # <dir> <real|libevent>: the box, and which pins match
    local o=$1 d
    bs_box "$o" || return 1
    mkdir -p "$o/cwd" "$o/plain" "$o/rel" "$o/pack" "$o/srv"
    printf '#!/bin/sh\necho "make $*" >> %s\n' "$(tq "$o/calls")" > "$o/bin/make"
    printf '#!/bin/sh\ncase $1 in -V) echo "tmux 3.7" ;; esac\nexit 0\n' > "$o/bin/tmux"
    printf '#!/bin/sh\necho "version: 1.13.0"\n' > "$o/bin/revdiff"
    for d in "libevent-$ns_le" "ncurses-$ns_nc" "tmux-$ns_tv"; do
        mkdir -p "$o/pack/$d"
        printf '#!/bin/sh\nprintf "%%s\\n" "$@" > %s\n' "$(tq "$o/conf-${d%%-*}")" \
            > "$o/pack/$d/configure"
        chmod +x "$o/pack/$d/configure"
        ( cd "$o/pack" && tar -czf "$o/srv/$d.tar.gz" "$d" )
    done
    { printf '#!/bin/sh\necho "curl $*" >> %s\nf=\n' "$(tq "$o/calls")"
      printf 'while [ $# -gt 1 ]; do [ "$1" = -o ] && f=$2; shift; done\n'
      printf 's=%s/${1##*/}\n' "$(tq "$o/srv")"
      printf '[ -n "$f" ] && [ -f "$s" ] && exec cp "$s" "$f"\nexit 22\n'; } > "$o/bin/curl"
    chmod +x "$o/bin/"*
    case $2 in
        libevent) bs_pinned "$o" LIBEVENT_SHA256 "$o/srv/libevent-$ns_le.tar.gz" ;;
    esac
}
ns_run() {                    # <dir> <script> <TMPDIR> [args...]: the output in <dir>/out
    local o=$1 s=$2 t=$3
    shift 3
    ( cd "$o/cwd" && env -u TMUX -u TMUX_PANE HOME="$o/h" TMPDIR="$t" \
        PATH="$o/bin:/usr/bin:/bin" COCKPIT_GITHUB="$(file_url "$o/rel")" \
        timeout 60 "$s" "$@" </dev/null >"$o/out" 2>&1 )
}
ns_confs() { find "$1" -maxdepth 1 -name 'conf-*' | grep -c .; }   # <dir>: configures that ran

# The real pins: the stub libevent is refused before anything is built or ncurses fetched.
NSB=$(mktmpd); ns_box "$NSB" real; ns_run "$NSB" "$DIR/bootstrap.sh" "$NSB/plain" --no-sudo
is "--no-sudo: a libevent tarball off its pin is refused, says so, and nothing is configured" \
   "1|0|0" "$(grep -cxF "  FAIL:  libevent-$ns_le checksum mismatch -- NOT built" "$NSB/out")|$(
   ns_confs "$NSB")|$(grep -c "ncurses-$ns_nc\.tar\.gz" "$NSB/calls")"
NSC=$(mktmpd); ns_box "$NSC" libevent; ns_run "$NSC" "$NSC/p/bootstrap.sh" "$NSC/plain" --no-sudo
is "--no-sudo: an ncurses tarball off its pin is refused, says so, and nothing is configured" \
   "1|0" "$(grep -cxF "  FAIL:  ncurses-$ns_nc checksum mismatch -- NOT built" "$NSC/out")|$(
   ns_confs "$NSC")"
unset -f ns_box ns_run ns_confs
unset ns_le ns_nc ns_tv NSB NSC
fi
# group: deliver
echo "== tmux-review --deliver: guards refuse before anything is pasted =="
if need_tmux "tmux-review --deliver"; then :; else
RDS="cockpit-rd-$$"; SOCKS="$SOCKS $RDS"
# -y 60: split-window below halves it, and the composed review's header grew
# to 13 lines (ai lens §7.F) -- AP's half needs to clear ~20 pasted lines
# without scrolling, or bash's readline garbles the unexecuted multi-line
# buffer redraw (reproduced: a 15-row pane truncates and interleaves lines).
# AP's shell binds C-x C-r to write readline's line as it stands to RDLINE, so 200 can read
# whether a paste is still typed in the line, unsent.
RDD=$(mktmpd); RDRC="$RDD/rc"; RDLINE="$RDD/line"
{ printf 'RD_LINE=%s\n' "$(tq "$RDLINE")"
  cat <<'RDRCEOF'
  rd_line() { printf '%s' "$READLINE_LINE" > "$RD_LINE.t" && mv -f "$RD_LINE.t" "$RD_LINE"; }
  bind -x '"\C-x\C-r": rd_line'
RDRCEOF
} > "$RDRC"
AP=$("$TMUX_REAL" -L "$RDS" -f /dev/null new-session -d -s t -x 100 -y 60 \
    -P -F '#{pane_id}' "exec -a claude bash --rcfile $(tq "$RDRC")" 2>/dev/null)
NP=$("$TMUX_REAL" -L "$RDS" split-window -t t -P -F '#{pane_id}' 'exec bash' 2>/dev/null)
# Each pane by its id, and each waited for on its process: picked by pane_current_command, a
# pane read its start's first word (bash) before it ran, then tmux before its exec (#1079).
pane_runs "$RDS" "$AP" bash claude --rcfile "$RDRC"
pane_runs "$RDS" "$NP" bash bash
# The suite's private socket has no cockpit.tmux run-shell to default this --
# set it exactly as cockpit.tmux itself would (cockpit.tmux:136).
"$TMUX_REAL" -L "$RDS" set -g @cockpit_agents_glob \
    '|claude|codex|aider|cursor|opencode|gemini|crush|' >/dev/null 2>&1

# Both shells' prompts, before anything is typed or pasted into them: see pane B below.
until_cap "$RDS" "$AP" '*[$#]*'
until_cap "$RDS" "$NP" '*[$#]*'

RDSTORE="$STATE/deliver-store-$$"
printf '## src.go:1 (+)\n> foo\nfix this\n\n' > "$RDSTORE"

# Driven from NP, a plain shell pane already inside the session -- exactly the
# way a real popup's `tmux run-shell` lands inside the session it targets,
# so a bare `tmux` call in the script resolves $TMUX to this socket with no
# -L threaded through by hand.
rundeliver() {
    # The typed command line itself contains "RC=$?", so count only markers
    # followed by a digit or "-" -- the ones a finished command printed.
    local n0 i; n0=$(npcap | grep -c 'RC=[0-9-]')
    "$TMUX_REAL" -L "$RDS" send-keys -t "$NP" \
        "$(shq_test "$DIR/scripts/tmux-review") --deliver rd-client $(shq_test "$1") $(shq_test "$2"); echo RC=\$?" Enter
    for i in $(seq 1 "$POLLS"); do
        [ "$(npcap | grep -c 'RC=[0-9-]')" -gt "$n0" ] && return 0
        sleep 0.1
    done
    return 1
}
shq_test() { printf '%q' "$1"; }
# -J joins soft-wrapped terminal lines back into one logical line -- without
# it, the long spillover-file path in the pointer sentence below wraps mid-
# path at the pane's column width and an exact-substring match on the whole
# sentence breaks on nothing but that cosmetic wrap.
apcap() { "$TMUX_REAL" -L "$RDS" capture-pane -p -J -t "$AP"; }
npcap() { "$TMUX_REAL" -L "$RDS" capture-pane -p -J -t "$NP"; }


rundeliver "not-a-pane-id" "$RDSTORE"
case "$(apcap)" in
    *"fix this"*) bad "a bogus pane id is refused, nothing pastes anywhere" \
         "no review text in the agent pane" "$(apcap)" ;;
    *) ok "a bogus pane id is refused, nothing pastes anywhere" ;;
esac

rundeliver "$NP" "$RDSTORE"
case "$(npcap)" in
    *"fix this"*) bad "a non-agent pane is refused (would EXECUTE as shell input)" \
         "no review text in the shell pane" "$(npcap)" ;;
    *) ok "a non-agent pane is refused (would EXECUTE as shell input)" ;;
esac


# group: deliver
echo "== tmux-review --deliver: the composed review lands typed-but-unsent =="
# in copy mode, where tmux brackets no paste, so each line of the review would run (#3229)
"$TMUX_REAL" -L "$RDS" copy-mode -t "$AP"
rundeliver "$AP" "$RDSTORE"
# The paste reaches the pane's tty after the delivery returns: wait for its last line to show.
until_cap "$RDS" "$AP" '*fix this*'
apafter=$(apcap)
case "$apafter" in
    *"## src.go:1 (+)"*"> foo"*"fix this"*) \
        ok "the composed review appears verbatim in the agent pane" ;;
    *) bad "the composed review appears verbatim in the agent pane" \
         "## src.go:1 (+) / > foo / fix this" "$apafter" ;;
esac
# Unexecuted: readline still holds the paste as typed. C-x C-r writes the line as it stands,
# and keys reach the pane in order, so what it writes is the line after the delivery: the
# review when it is unsent, an empty line when an Enter ran it.
rm -f "$RDLINE"
"$TMUX_REAL" -L "$RDS" send-keys -t "$AP" C-x C-r
for i in $(seq 1 "$POLLS"); do [ -e "$RDLINE" ] && break; sleep 0.1; done
case $(cat "$RDLINE" 2>/dev/null) in
    *"## src.go:1 (+)"*"fix this"*) ok "the paste never executes: readline still holds the whole review" ;;
    *) bad "the paste never executes: readline still holds the whole review" \
         "the review in the line, unsent" "[$(cat "$RDLINE" 2>/dev/null)]" ;;
esac

# #2976: codex in front of a claude stopped mid-turn, whose state and queued review the pane holds.
RDX=$("$TMUX_REAL" -L "$RDS" new-window -d -P -F '#{pane_id}' -t t: "exec bash -c 'exec -a codex bash --norc'")
until_out codex "$TMUX_REAL" -L "$RDS" display -p -t "$RDX" '#{pane_current_command}' >/dev/null
RDXC=$(mktmpd)/lent.conf; grep '^set -g @cockpit_lent ' "$DIR/scripts/lib/statusbar.conf" > "$RDXC"
"$TMUX_REAL" -L "$RDS" source-file "$RDXC" \; set -p -t "$RDX" @panestate running \; \
    set -p -t "$RDX" @cockpit_agent_cmd claude \; \
    set -p -t "$RDX" @cockpit_review_queued "cockpit-review-${RDX#%}" \; \
    set-buffer -b "cockpit-review-${RDX#%}" 'of the claude' >/dev/null 2>&1
rundeliver "$RDX" "$RDSTORE"
until_cap "$RDS" "$RDX" '*fix this*' && rdx=pasted || rdx=none
is "#2976: codex in front of a claude stopped mid-turn gets the review, and the claude's own stays queued" \
    "pasted|of the claude" "$rdx|$("$TMUX_REAL" -L "$RDS" show-buffer -b "cockpit-review-${RDX#%}" 2>/dev/null)"
"$TMUX_REAL" -L "$RDS" kill-pane -t "$RDX" >/dev/null 2>&1

# group: deliver
echo "== tmux-review --deliver: concurrent deliveries do not cross-wire panes =="
# Two deliveries into two agent panes, each held by a stub tmux at its gate (deliver's if-shell)
# until the test lets it go. Both payloads are staged before either paste, the order the old
# fixed -b cockpit-review buffer name lost (buffers are server-global: B's load-buffer
# overwrote A's payload before A's paste-buffer -d ran), now in every run.
AP2=$("$TMUX_REAL" -L "$RDS" split-window -t t -P -F '#{pane_id}' 'exec -a claude bash')
until_out claude "$TMUX_REAL" -L "$RDS" display-message -p -t "$AP2" '#{pane_current_command}'
# A paste that lands before readline is up is echoed unbracketed, and bash runs it (#215).
until_cap "$RDS" "$AP2" '*[$#]*'
RH=$(mktmpd); mkdir -p "$RH/bin" "$RH/hold"
# The stub: the first if-shell of a delivery whose HOLD_TAG names it writes held.<tag>, then
# waits for go.<tag>, polled and bounded at 20 s; past the bound it writes expired.<tag> and
# goes on. Every other call goes straight to the block's server.
cat > "$RH/bin/tmux" <<RHEOF
#!/bin/sh
if [ "\$1" = if-shell ] && [ -n "\${HOLD_TAG:-}" ] && [ ! -e "$RH/hold/held.\$HOLD_TAG" ]; then
    : > "$RH/hold/held.\$HOLD_TAG"
    i=0
    while [ ! -e "$RH/hold/go.\$HOLD_TAG" ] && [ "\$i" -lt 400 ]; do sleep 0.05; i=\$((i + 1)); done
    [ -e "$RH/hold/go.\$HOLD_TAG" ] || : > "$RH/hold/expired.\$HOLD_TAG"
fi
exec "$TMUX_REAL" -L "$RDS" "\$@"
RHEOF
chmod +x "$RH/bin/tmux"
ASTORE="$STATE/deliver-race-a-$$"
BSTORE="$STATE/deliver-race-b-$$"
printf '## a.go:1 (+)\n> a\nALPHA-MARKER-CONTENT\n\n' > "$ASTORE"
printf '## b.go:2 (+)\n> b\nBETA-MARKER-CONTENT\n\n' > "$BSTORE"
rh_go() {                     # <tag> <pane> <store>: one delivery in the background, held at its gate
    env -u TMUX_PANE TMUX="$SOCKDIR/$RDS,0,0" HOLD_TAG="$1" PATH="$RH/bin:$PATH" timeout 30 \
        "$DIR/scripts/tmux-review" --deliver rd-client "$2" "$3" </dev/null >/dev/null 2>&1 &
}
rh_seen() {                   # <file>: 0 once it exists, polled
    local i; for i in $(seq 1 "$POLLS"); do [ -e "$1" ] && return 0; sleep 0.1; done; return 1
}
rh_go A "$AP" "$ASTORE"; rhA=$!; rh_seen "$RH/hold/held.A"
rh_go B "$AP2" "$BSTORE"; rhB=$!; rh_seen "$RH/hold/held.B"
: > "$RH/hold/go.A"; wait "$rhA"
: > "$RH/hold/go.B"; wait "$rhB"
rh_list() {                   # <held|expired>: those files of the hold folder, by name
    local f o=''; for f in "$RH/hold/$1".*; do [ -e "$f" ] && o="$o${o:+ }${f##*/}"; done; printf '%s' "$o"
}
is "both deliveries were held at their gate, and neither hold ran out" "held.A held.B|" \
    "$(rh_list held)|$(rh_list expired)"
# Each paste reaches its pane's tty before its delivery returns; its echo is polled for.
until_cap "$RDS" "$AP" '*ALPHA-MARKER-CONTENT*'
until_cap "$RDS" "$AP2" '*BETA-MARKER-CONTENT*'
raceA=$("$TMUX_REAL" -L "$RDS" capture-pane -p -J -t "$AP")
raceB=$("$TMUX_REAL" -L "$RDS" capture-pane -p -J -t "$AP2")
case "$raceA|$raceB" in
    *ALPHA-MARKER-CONTENT*"|"*BETA-MARKER-CONTENT*) ok "each pane gets its own review" ;;
    *) bad "each pane gets its own review" "ALPHA in pane A, BETA in pane B" "[$raceA] [$raceB]" ;;
esac
case "$raceA" in
    *"BETA-MARKER-CONTENT"*) bad "pane A's review is not pane B's" \
         "no BETA-MARKER-CONTENT in pane A" "$raceA" ;;
    *) ok "pane A's review is not pane B's" ;;
esac
case "$raceB" in
    *"ALPHA-MARKER-CONTENT"*) bad "pane B's review is not pane A's" \
         "no ALPHA-MARKER-CONTENT in pane B" "$raceB" ;;
    *) ok "pane B's review is not pane A's" ;;
esac
unset -f rh_go rh_seen rh_list
# The notice names the pane by its label, which holds the agent's name (#2116), user data, and a
# status line draws formats: #{...} would show another option's value and #(...) would run. The
# board reads the plugin's name format: statusbar.conf, without the bar. An outer server's client
# draws this server's status line, so a capture of it reads the notice back.
RDO="cockpit-rdo-$$"; SOCKS="$SOCKS $RDO"
"$TMUX_REAL" -L "$RDS" set -g @cockpit_statusbar off \; \
    source-file "$DIR/scripts/lib/statusbar.conf" >/dev/null 2>&1
"$TMUX_REAL" -L "$RDS" set -g @cockpit_secret LEAKED-SECRET \; \
    set-option -p -t "$AP" @cockpit_title "w#{@cockpit_secret}#(touch $RDD/notice-ran)z" >/dev/null 2>&1
attach_client "$RDO" 250 62 "$RDS" t
rdc=$("$TMUX_REAL" -L "$RDS" list-clients -F '#{client_name}' 2>/dev/null | head -1)
printf '## n.go:1 (+)\n> n\nNOTICE-MARKER\n\n' > "$RDD/nstore"
env -u TMUX_PANE TMUX="$SOCKDIR/$RDS,0,0" "$DIR/scripts/tmux-review" --deliver "$rdc" "$AP" \
    "$RDD/nstore" </dev/null >/dev/null 2>&1
until_cap "$RDO" o '*review pasted into*'
rdn=$("$TMUX_REAL" -L "$RDO" capture-pane -p -t o 2>/dev/null | grep 'review pasted into')
case $rdn in *'w#{@cockpit_secret}#(touch '*) rdn=as-written ;; esac
# An absence has no observable to poll: give the #() job time to run.
sleep 0.3
is "tmux-review --deliver: the notice shows a hostile agent name as written, and nothing in it runs" \
   "as-written|no" "$rdn|$([ -e "$RDD/notice-ran" ] && echo yes || echo no)"

# Over 2048 bytes the review goes whole to a file mktemp makes, 0600, under XDG_RUNTIME_DIR,
# and the pane gets a pointer that names it.
mkdir -m 700 "$RDD/rt"
for i in $(seq 1 40); do
    printf '## src.go:%d (+)\n> line %d\nthis comment pads the payload past 2048 bytes\n\n' "$i" "$i"
done > "$RDD/bstore"
env -u TMUX_PANE TMUX="$SOCKDIR/$RDS,0,0" XDG_RUNTIME_DIR="$RDD/rt" "$DIR/scripts/tmux-review" \
    --deliver rd-client "$AP" "$RDD/bstore" </dev/null >/dev/null 2>&1
rdf=""
for f in "$RDD/rt/tmux-cockpit-review-"*"-${AP#%}-"*; do [ -f "$f" ] && rdf=$f; done
rdp="no pointer"
[ -z "$rdf" ] || ! until_cap "$RDS" "$AP" "*Read and address every comment in $rdf*" || rdp=pointer
is "tmux-review --deliver: a review over 2048 bytes goes whole into a 0600 file, and the pane gets a pointer naming it" \
    "600|whole|pointer" "$(stat -c %a "$rdf" 2>/dev/null)|$(
        [ -n "$rdf" ] && [ "$(cat "$rdf")" = "$("$DIR/scripts/tmux-review" --compose "$RDD/bstore")" ] &&
        echo whole)|$rdp"
"$TMUX_REAL" -L "$RDO" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$RDS" kill-server >/dev/null 2>&1
fi

# group: deliver
echo "== tmux-review: two servers with a pane of one number keep their reviews apart (#3357) =="
if need_tmux "reviews of two servers"; then :; else
TSA="cockpit-tsa-$$" TSB="cockpit-tsb-$$"; SOCKS="$SOCKS $TSA $TSB"; TSD=$(mktmpd)
mkdir -m 700 "$TSD/rt" "$TSD/repo"; git init -q "$TSD/repo"; TSR=$(cd -P "$TSD/repo" && pwd)
ts() { local s=$1; shift; env -u TMUX_PANE TMUX="$SOCKDIR/$s,0,0" XDG_STATE_HOME="$TSD/s" XDG_RUNTIME_DIR="$TSD/rt" "$@" </dev/null; }
ts_unsent() { ts "$1" "$COCKPIT_TUI_BIN" info --text "$TSP" 2>&1 | grep -o '[0-9]* not sent' || echo none; }
for s in "$TSA" "$TSB"; do
    TSP=$("$TMUX_REAL" -L "$s" -f /dev/null new-session -d -s t -x 100 -y 30 -c "$TSR" -P -F '#{pane_id}' 'exec -a claude cat')
    "$TMUX_REAL" -L "$s" set -g @cockpit_agents_glob '|claude|' >/dev/null 2>&1
    until_out claude "$TMUX_REAL" -L "$s" display -p '#{pane_current_command}' >/dev/null 2>&1
done
tsdir=$(ts "$TSA" "$COCKPIT_TUI_BIN" review-name "$TSP" "$TSR" 2>&1)
mkdir -p "${tsdir:-$TSD/none}"; printf '## a:1 (+)\n> x\nfirst\n\n' > "${tsdir:-$TSD/none}/comments.md"
is "a comment kept on one server shows there alone" "1 not sent|none" "$(ts_unsent "$TSA")|$(ts_unsent "$TSB")"
{ printf '## a:1 (+)\n> x\n'; printf '%2100s\n\n' long; } > "$TSD/store"
ts_send() { ts "$1" "$DIR/scripts/tmux-review" --deliver '' "$TSP" "$TSD/store" >/dev/null 2>&1; }
ts_send "$TSA"; tsf=$(ls "$TSD/rt"); ts_send "$TSB"; ts_send "$TSB"; ts_send "$TSB"; ts_send "$TSB"
is "long reviews on one server delete none of the other's review files, and only the oldest of their own" \
    "there|4" "$([ -n "$tsf" ] && [ -f "$TSD/rt/$tsf" ] && echo there)|$(ls "$TSD/rt" | wc -l | tr -d ' ')"
# #3428: a pane id starts again at %0 with each server. A new server on the socket has a pane of
# the old number, and that pane gets none of the old pane's comments, which stay on disk.
tsbefore=$TSP
fresh_server -L "$TSA" -f /dev/null -- -d -s t -x 100 -y 30 -c "$TSR" 'exec -a claude cat'
TSP=$("$TMUX_REAL" -L "$TSA" display -p -t t '#{pane_id}' 2>/dev/null)
"$TMUX_REAL" -L "$TSA" set -g @cockpit_agents_glob '|claude|' >/dev/null 2>&1
until_out claude "$TMUX_REAL" -L "$TSA" display -p '#{pane_current_command}' >/dev/null 2>&1
is "after a restart of the server a pane of the old number gets none of the old pane's comments, and they stay on disk" \
    "$tsbefore|none|there" "$TSP|$(ts_unsent "$TSA")|$([ -s "$tsdir/comments.md" ] && echo there)"
unset -f ts ts_unsent ts_send
"$TMUX_REAL" -L "$TSA" kill-server >/dev/null 2>&1; "$TMUX_REAL" -L "$TSB" kill-server >/dev/null 2>&1
fi


# A shell's own prompt, waited for after an empty line (#1183). A paste into a bash whose
# readline is not up yet is echoed by the tty unbracketed, and bash then runs its lines (#215).
# The Enter runs nothing at a prompt, and before readline it is an empty line; a shell held in
# its rc file until a line is pending goes on with it. PATTERN is a case-pattern naming that
# shell's own prompt, with no embedded quotes: '*[$#]*' also matches a pasted line's echo.
# One prompt on screen is not enough: bash leaves readline when it reads the Enter, and a paste
# made before the next prompt runs (#1196). So the wait ends when the line at the cursor is a
# prompt AND the line above it is one too, the Enter's own. cursor_y and the screen come from
# one tmux call per poll. A PROMPT_COMMAND that clears the screen or redraws in place defeats
# it, and so does a call made while the line above the cursor is already a prompt.
shell_prompt() {              # <-L socket> <pane> <pattern> -> 0, or a bad row and 1
    local s=${1:-} p=${2:-} pat=${3:-} i y l=()
    need_sock "$s" shell_prompt || return 1
    if [ $# -ne 3 ] || [ -z "$p" ] || [ -z "$pat" ]; then
        sock_bad "shell_prompt takes a socket, a pane and a prompt pattern" \
            "<socket> <pane> <pattern>" "$*"
        return 1
    fi
    "$TMUX_REAL" -L "$s" send-keys -t "$p" Enter >/dev/null 2>&1
    for ((i = 1; i <= POLLS; i++)); do
        # l[0] is cursor_y, and screen line n is l[n+1].
        mapfile -t l < <("$TMUX_REAL" -L "$s" display-message -p -t "$p" '#{cursor_y}' \; \
            capture-pane -p -t "$p" 2>/dev/null)
        y=${l[0]:-}
        if [[ $y =~ ^[0-9]+$ ]] && [ "$y" -ge 1 ]; then
            # shellcheck disable=SC2254  # $pat is meant as a glob, not a literal
            case ${l[y+1]-} in $pat) case ${l[y]-} in $pat) return 0 ;; esac ;; esac
        fi
        [ "$i" -lt "$POLLS" ] && sleep 0.1
    done
    sock_bad "pane $p on $s never drew its prompt $pat twice at the cursor (#1183)" \
        "two prompts" "cursor_y [$y], lines [${l[y]-}] [${l[y+1]-}]"
    return 1
}
echo "== tmux-review --deliver: the paste is gated atomically, so a pane that stopped being an agent never gets it =="
# deliver()'s shell-side is-agent check is a snapshot: a compose, a wc, an mktemp and a
# load-buffer sit between it and the paste. A killed claude hands the pane back to its shell,
# and an unconditional paste-buffer landed the review there, one Enter from running. So tmux
# re-tests the pane in the same call as the paste (the if-shell gate). The real delivery runs
# here, and a stub tmux changes the pane at a fixed point, just before that gate: run A turns the
# agent pane into a plain shell, run B sets it to needs-input, run C changes nothing.
if need_tmux "tmux-review --deliver atomic gate"; then :; else
RG="cockpit-rgz-$$"; SOCKS="$SOCKS $RG"
# The shells start on RGRC (#1183). It records each line bash runs as an unknown command in
# RGD/ran, then holds before readline until a line is pending on the tty: read -t 0 reads
# nothing. A paste made before the prompt is therefore made before readline, and runs. The hold
# is bounded at 400 x 0.05 s, 20 s, and decides no row. rg_end, sent as keys after a delivery,
# writes end<pane>: keys reach a pane in order, so once it is there any pasted line has run.
RGD=$(mktmpd); RGRC="$RGD/rc"; : > "$RGD/ran"
{ printf 'RG_D=%s\n' "$(tq "$RGD")"
  printf '%s\n' \
    'command_not_found_handle() { printf "%s\n" "$1" >> "$RG_D/ran"; return 127; }' \
    'rg_end() { printf "end\n" > "$RG_D/end$TMUX_PANE"; }' \
    'i=0; until read -t 0 || [ "$i" -ge 400 ]; do sleep 0.05; i=$((i+1)); done' \
    '[ "$i" -lt 400 ] || echo expired >> "$RG_D/ran"' \
    "PS1='rg-ready\\$ '"
} > "$RGRC"
APG=$("$TMUX_REAL" -L "$RG" -f /dev/null new-session -d -s t -x 100 -y 30 -c "$RGD" \
    -P -F '#{pane_id}' "exec -a claude bash --rcfile $(tq "$RGRC")" 2>/dev/null)
"$TMUX_REAL" -L "$RG" set -g @cockpit_agents_glob \
    '|claude|codex|aider|cursor|opencode|gemini|crush|' >/dev/null 2>&1
RGQ="cockpit-review-${APG#%}"
mkdir -p "$RGD/bin"
# The stub keeps each message the delivery shows (display-message, -l right before its text) in
# said. On a delivery's first if-shell, the gate, the action file its HOLD_TAG names runs once.
# Every call then goes to the block's server.
cat > "$RGD/bin/tmux" <<RGEOF
#!/bin/sh
[ "\$1" = display-message ] && case " \$* " in *" -l "*)
    for a; do l=\$a; done; printf '%s\n' "\$l" >> "$RGD/said" ;; esac
if [ "\$1" = if-shell ] && [ -n "\${HOLD_TAG:-}" ] && [ ! -e "$RGD/did.\$HOLD_TAG" ]; then
    : > "$RGD/did.\$HOLD_TAG"
    [ ! -e "$RGD/act.\$HOLD_TAG" ] || sh "$RGD/act.\$HOLD_TAG"
fi
exec "$TMUX_REAL" -L "$RG" "\$@"
RGEOF
chmod +x "$RGD/bin/tmux"
# A: the agent leaves, its pane a plain shell on RGRC by the time the gate reads it
{ printf 'T=%s S=%s P=%s RCQ=%s\n' "$(tq "$TMUX_REAL")" "$(tq "$RG")" "$APG" "$(tq "$(tq "$RGRC")")"
  cat <<'RGAEOF'
"$T" -L "$S" respawn-pane -k -t "$P" "exec bash --rcfile $RCQ"
i=0
until [ "$("$T" -L "$S" display-message -p -t "$P" '#{pane_current_command}')" = bash ] || [ "$i" -ge 100 ]; do
    sleep 0.1; i=$((i + 1))
done
RGAEOF
} > "$RGD/act.A"
# B: the agent asks
printf '%s -L %s set-option -p -t %s @panestate needs-input\n' "$(tq "$TMUX_REAL")" "$(tq "$RG")" "$APG" \
    > "$RGD/act.B"
printf '## a.go:1 (+)\n> a\nRACE-MARKER\n\n' > "$RGD/store"
# <tag>: the pane a live agent at its prompt with nothing queued, then one delivery into it.
# RGRCODE is its exit and RGSAID what it showed. It ends once rg_end ran in the pane after it.
rg_run() {
    local i
    "$TMUX_REAL" -L "$RG" respawn-pane -k -t "$APG" "exec -a claude bash --rcfile $(tq "$RGRC")" \
        \; set-option -pu -t "$APG" @panestate \; set-option -pu -t "$APG" @cockpit_review_queued \
        >/dev/null 2>&1
    "$TMUX_REAL" -L "$RG" delete-buffer -b "$RGQ" >/dev/null 2>&1
    pane_runs "$RG" "$APG" bash claude --rcfile "$RGRC"
    shell_prompt "$RG" "$APG" '*rg-ready$*'
    : > "$RGD/ran"; : > "$RGD/said"; rm -f "$RGD/end$APG"
    env -u TMUX_PANE TMUX="$SOCKDIR/$RG,0,0" HOLD_TAG="$1" PATH="$RGD/bin:$PATH" timeout 30 \
        "$DIR/scripts/tmux-review" --deliver rg-client "$APG" "$RGD/store" </dev/null >/dev/null 2>&1
    RGRCODE=$?
    RGSAID=$(cat "$RGD/said")
    "$TMUX_REAL" -L "$RG" send-keys -t "$APG" Enter rg_end Enter
    for i in $(seq 1 "$POLLS"); do [ -e "$RGD/end$APG" ] && break; sleep 0.1; done
}
# <the marker in the pane>|<marker lines run>|<queue mark>|<queued buffer holds it>|<staged left>
rg_state() {
    printf '%s|%s|%s|%s|%s' \
        "$("$TMUX_REAL" -L "$RG" capture-pane -p -J -t "$APG" | grep -c RACE-MARKER)" \
        "$(grep -c RACE-MARKER "$RGD/ran")" \
        "$("$TMUX_REAL" -L "$RG" show-options -pqv -t "$APG" @cockpit_review_queued)" \
        "$("$TMUX_REAL" -L "$RG" show-buffer -b "$RGQ" 2>/dev/null | grep -c RACE-MARKER)" \
        "$("$TMUX_REAL" -L "$RG" list-buffers -F '#{buffer_name}' | grep -c "^$RGQ-")"
}
rg_said() { case $RGSAID in *'review queued for'*) echo queued ;; *'review pasted into'*) echo pasted ;; *) echo "[$RGSAID]" ;; esac; }
rg_run A; rga=$(rg_state)
is "a pane that stopped being an agent before the paste gets nothing: no line ran in its shell" \
    "0|0" "$(printf '%s' "$rga" | cut -d'|' -f1-2)"
is "...and its review stays queued for the pane, said as queued, with no staged buffer left" \
    "$RGQ|1|0|queued|0" "$(printf '%s' "$rga" | cut -d'|' -f3-5)|$(rg_said)|$RGRCODE"
rg_run B; rgb=$(rg_state)
is "a live agent that reached needs-input before the paste gets nothing pasted, and its review is queued" \
    "0|0|$RGQ|1|0|queued" "$rgb|$(rg_said)"
rg_run C
is "control: with the pane left as it is, the same delivery pastes into the live agent" \
    "pasted|0" "$(rg_said)|$RGRCODE"
"$TMUX_REAL" -L "$RG" kill-server >/dev/null 2>&1
unset -f rg_run rg_state rg_said
unset RGD RGRC RGQ rga rgb RGSAID RGRCODE
fi


echo "== tmux-review: a delivery into a busy pane still archives the comment store =="
# The mirror of the block above, now for a busy target. start_deliver chains
# the store cleanup after --deliver in one `tmux run-shell` job, and --deliver
# runs AFTER the popup is torn down -- but deliver() no longer refuses a busy
# pane (needs-input, running): it queues the composed review in the pane's tmux
# buffer and arms @cockpit_review_queued, and the review-gate plugin drains that buffer
# at the agent's next Stop. Because deliver() now reports success (rc=0) even though
# nothing was pasted, start_deliver's job still runs --done: the store is
# archived into delivered.md like any other successful delivery, and only the
# buffer -- not the store -- carries the review onward from here.
if need_tmux "tmux-review busy-delivery queue"; then :; else
RK="cockpit-rk-$$"; SOCKS="$SOCKS $RK"
RKTMPDIR=$(mktmpd)
RKB=$(mktmpd); RKW=$(mktmpd); fake_revdiff "$RKB"
printf '## src.go:3 (+)\nkeep me\n' > "$RKW/out.1"; echo 10 > "$RKW/rc.1"
"$TMUX_REAL" -L "$RK" -f /dev/null new-session -d -s t -x 100 -y 30 'exec bash' >/dev/null 2>&1
"$TMUX_REAL" -L "$RK" set -g @cockpit_agents_glob \
    '|claude|codex|aider|cursor|opencode|gemini|crush|' >/dev/null 2>&1
RKCTL=$("$TMUX_REAL" -L "$RK" list-panes -t t:0 -F '#{pane_id}')
# Same XDG_STATE_HOME redirect as the block above: review_pane()'s session
# dir lands under it. The echoed marker is the poll's condition -- `export`
# is a builtin, so the pane's own process never changes and there is nothing
# else to watch for. The typed line carries the literal "RKTMP=%s", not the
# expanded path, so a match on the path is the shell's OUTPUT, not the
# command echo.
"$TMUX_REAL" -L "$RK" send-keys -t "$RKCTL" \
    "export XDG_STATE_HOME=$(shq_test "$RKTMPDIR") PATH=$(shq_test "$RKB"):\$PATH FAKE_RD_DIR=$(shq_test "$RKW"); printf 'RKTMP=%s\\n' \"\$XDG_STATE_HOME\"" Enter
for i in $(seq 1 20); do
    "$TMUX_REAL" -L "$RK" capture-pane -p -J -t "$RKCTL" | grep -qF "RKTMP=$RKTMPDIR" && break
    sleep 0.1
done

RK_DIRTY=$(mktmpd)
(
  cd "$RK_DIRTY" || exit
  export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
  git init -q -b main .
  printf 'a\nb\n' > src.go
  git add -A; git commit -q -m init
  printf 'a\nb\nCHANGED\n' > src.go
) >/dev/null 2>&1

"$TMUX_REAL" -L "$RK" new-window -d -t t: -c "$RK_DIRTY" 'exec -a claude bash' >/dev/null 2>&1
RK_AGENT=$("$TMUX_REAL" -L "$RK" list-panes -t t:1 -F '#{pane_id}')
# The target is sitting on a permission prompt -- deliver()'s busy path, the
# state a human is most likely to leave a pane in right after finishing a
# review.
"$TMUX_REAL" -L "$RK" set-option -p -t "$RK_AGENT" @panestate needs-input >/dev/null 2>&1
# Both preconditions, polled rather than slept for: the agent pane's own shell
# has to be up before the review runs, and deliver()'s
# if-shell reads @panestate back off the pane at paste time.
for i in $(seq 1 20); do
    [ "$("$TMUX_REAL" -L "$RK" display-message -p -t "$RK_AGENT" \
        '#{pane_current_command}')" = claude ] &&
    [ "$("$TMUX_REAL" -L "$RK" show-option -pqv -t "$RK_AGENT" @panestate)" = needs-input ] && break
    sleep 0.1
done

"$TMUX_REAL" -L "$RK" send-keys -t "$RKCTL" "'$DIR/scripts/tmux-review' -p $RK_AGENT -c rkc" Enter
review_enter "$RK" "$RKCTL"

rkstore=""
# The glob names comments.md itself, so head -1 is just belt-and-suspenders
# against a second session dir.
rksf=$(ls -d "$RKTMPDIR"/tmux-cockpit/review/*/comments.md 2>/dev/null | head -1)
[ -n "$rksf" ] && rkstore="$rksf"
# With no store there is nothing that a delivery could archive, or paste.
if ! until_file "$rkstore" '*keep me*'; then
    bad "a queued delivery still archives the comment store" "a store with the comment before the d" \
        "[$rkstore]; the review's pane:
$("$TMUX_REAL" -L "$RK" capture-pane -p -J -t "$RKCTL" | grep .)"
else

# d: the loop exits 20, start_deliver runs --deliver through run-shell, and
# deliver() queues instead of pasting. Wait for the picker's own process to go
# away first, so the run-shell chain has actually been reached.
review_key "$RK" "$RKCTL" d
# Bounded poll, not a fixed wait: unlike a real refusal, a queued delivery
# still reports success (rc=0), so start_deliver's job still archives the
# store -- its removal runs in the background of the same job as the
# delivery itself.
rk_gone() { [ -e "$rkstore" ] || echo gone; }
if ! until_out gone rk_gone; then
    # A refusal's words go to the client, and this block has none. tmux's own log, newest first,
    # says how far it came: the d, the run-shell, and what --deliver asked after it.
    bad "a queued delivery still archives the comment store" "$rkstore gone" \
        "$rkstore still exists; the review's pane, then tmux's log:
$("$TMUX_REAL" -L "$RK" capture-pane -p -J -t "$RKCTL" | grep .)
$("$TMUX_REAL" -L "$RK" show-messages | head -n 40 | cut -c1-300)"
else
    ok "a queued delivery still archives the comment store"
fi
case "$("$TMUX_REAL" -L "$RK" capture-pane -p -J -t "$RK_AGENT")" in
    *"keep me"*) bad "and nothing was pasted into the needs-input pane" \
         "no review text in the agent pane" \
         "$("$TMUX_REAL" -L "$RK" capture-pane -p -J -t "$RK_AGENT")" ;;
    *) ok "and nothing was pasted into the needs-input pane" ;;
esac

fi
unset -f rk_gone
end_block "$RKTMPDIR" -L "$RK"
rm -rf "$RK_DIRTY"
fi

echo "== review-gate plugin: a queued review is the Stop's whole additionalContext =="
if need_tmux "review-gate plugin queued review"; then :; else
RH="cockpit-rh-$$"; SOCKS="$SOCKS $RH"; RHSTATE=$(mktmpd); RHDIR=$(mktmpd)
( cd "$RHDIR" || exit
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
git init -q -b main .; printf 'a\n' > f; git add -A; git commit -q -m init ) >/dev/null 2>&1
"$TMUX_REAL" -L "$RH" -f /dev/null new-session -d -s t -x 100 -y 30 -c "$RHDIR" \
    'exec -a claude bash' >/dev/null 2>&1
"$TMUX_REAL" -L "$RH" set -g @cockpit_agents_glob '|claude|' >/dev/null 2>&1
RHAP=$("$TMUX_REAL" -L "$RH" list-panes -t t: -F '#{pane_id}')
RHCTL=$("$TMUX_REAL" -L "$RH" split-window -t t -P -F '#{pane_id}' 'exec bash')
until_cap "$RH" "$RHCTL" '*$*'
RHPAY=$(mktmpf)
printf '{"session_id":"s","transcript_path":"/nonexistent","cwd":"%s","hook_event_name":"Stop","stop_hook_active":false}\n' \
    "$RHDIR" > "$RHPAY"
# -S -: the full scrollback, not just the visible screen -- several rh_run calls
# of a long wrapped send-keys command overflow the split pane's own height,
# and a visible-only capture can lose an OLD marker off the top for every NEW
# one that scrolls in, so the count never climbs past n0 and rh_wait spins to
# its ceiling on a command that actually finished at once.
rh_n() { "$TMUX_REAL" -L "$RH" capture-pane -p -S - -J -t "$RHCTL" | grep -c 'HRC=[0-9]'; }
rh_start() { "$TMUX_REAL" -L "$RH" send-keys \
        -t "$RHCTL" "TMUX_PANE=$RHAP XDG_STATE_HOME=$(printf '%q' "$RHSTATE") '$DIR/scripts/agent-state' sub-reconcile < $(printf '%q' "$1") > $(printf '%q' "$RHSTATE/out") 2>/dev/null; echo HRC=\$?" Enter
}
rh_wait() { local i; for i in $(seq 1 100); do [ "$(rh_n)" -gt "$1" ] && return 0; sleep 0.1; done
    return 1
}
rh_run() { local n0; n0=$(rh_n); rh_start "$1"; rh_wait "$n0"; }
rh_queue() {                  # the buffer tmux-review --deliver leaves when the agent is busy
    printf 'Code review from the human\n\n## f:1 (+)\n> a\nREVIEW-MARKER\n\n' |
        "$TMUX_REAL" -L "$RH" load-buffer -b "cockpit-review-${RHAP#%}" - \; \
        set-option -p -t "$RHAP" @cockpit_review_queued "cockpit-review-${RHAP#%}" >/dev/null 2>&1
}
# the turn before is another agent's, and the review makes the next one the person's (#3482)
"$TMUX_REAL" -L "$RH" set -p -t "$RHAP" @cockpit_asked agent
rh_queue; rh_run "$RHPAY"
is "a queued review is the additionalContext, verbatim and alone" \
   '{"hookSpecificOutput":{"hookEventName":"Stop","additionalContext":"Code review from the human\n\n## f:1 (+)\n> a\nREVIEW-MARKER"}}' \
   "$(cat "$RHSTATE/out")"
rh_run "$RHPAY"; is "the next Stop hands over nothing (no replay)" "" "$(cat "$RHSTATE/out")"
is "and the answer to the review is marked as not seen" 1 \
   "$("$TMUX_REAL" -L "$RH" display-message -p -t "$RHAP" '#{?#{@cockpit_unseen},1,0}')"
# a plan, or any ask: its answer is the person's word however it comes, so the ask itself makes the turn theirs
"$TMUX_REAL" -L "$RH" set -p -t "$RHAP" @panestate running \; set -p -t "$RHAP" @cockpit_asked agent
"$TMUX_REAL" -L "$RH" run-shell "TMUX_PANE=$RHAP $(tq "$COCKPIT_TUI_BIN") state needs-input $RHAP"
is "an agent that waits for the person works for them from then on" "needs-input," \
   "$("$TMUX_REAL" -L "$RH" display-message -p -t "$RHAP" '#{@panestate},#{@cockpit_asked}')"
unset -f rh_n rh_start rh_wait rh_run rh_queue
"$TMUX_REAL" -L "$RH" kill-server >/dev/null 2>&1
fi

echo "== cockpit-tui: tui-fetch verifies before it installs, and never breaks a working binary =="
# No network: the release host is a file:// tree the block builds itself. The
# binary is a stand-in shell script -- tui-fetch only ever asks it --version,
# which is exactly the check a checksum cannot make. env -u: this block alone
# lifts the suite's offline switch, against a local host and stub gh and curl;
# COCKPIT_TUI_BIN is the copy's own, never the suite's real binary.
if ! command -v curl >/dev/null 2>&1; then skip_ "tui-fetch (no curl)"
elif ! command -v sha256sum >/dev/null 2>&1; then skip_ "tui-fetch (no sha256sum)"; else
TF=$(mktmpd); mkdir -p "$TF/plugin/scripts/lib" "$TF/build" "$TF/curlshim" "$TF/shim"
cp "$DIR/scripts/tui-fetch" "$TF/plugin/scripts/"
cp "$DIR/scripts/lib/vnum.sh" "$DIR/scripts/lib/tui.sh" "$DIR/scripts/lib/cargo-build.sh" \
    "$DIR/scripts/lib/git-env.sh" "$DIR/scripts/lib/tmpdir.sh" "$DIR/scripts/lib/sha256.sh" \
    "$DIR/scripts/lib/fmt.sh" "$DIR/scripts/lib/download.sh" "$DIR/scripts/lib/bound.sh" \
    "$TF/plugin/scripts/lib/"
TFB="$TF/plugin/bin/cockpit-tui"; TFR=$(file_url "$TF/r el")
# Every target name gets the same bytes, so the block runs on whatever box the
# suite is on without re-deriving the uname mapping the script under test owns.
tf_release() {                # <tag> <version-it-reports> [flip|flat|broken|noasset|hang]
    local d="$TF/r el/$1" t
    mkdir -p "$d"; rm -rf "$TF/build"; mkdir -p "$TF/build"
    if [ "${3:-}" = noasset ]; then
        # A manifest that lists only somebody else's platform: settled, not transient.
        printf '%s  cockpit-tui-mips-unknown-linux.tar.gz\n' 0000 > "$d/sha256.sum"
        return 0
    fi
    # Measured on dist 0.32.0: the archive is a cockpit-tui-<target>/ directory
    # holding the binary beside LICENSE and README. `flat` pins that an archive
    # without that wrapper still installs; `broken` is a binary that cannot run
    # here at all, which is a different answer from one that names another version.
    # `hang` answers --version and then sleeps past every bound (#2166). exec makes the sleep the
    # process timeout signals, and the answer first is what the order of tui-fetch's checks is for.
    if [ "${3:-}" = broken ]; then
        printf '#!/nonexistent-interpreter\n' > "$TF/build/cockpit-tui"
        chmod +x "$TF/build/cockpit-tui"
        ( cd "$TF/build" && tar -czf "$d/a.tgz" cockpit-tui )
    elif [ "${3:-}" = flat ]; then
        printf '#!/bin/sh\necho "cockpit-tui %s"\n' "$2" > "$TF/build/cockpit-tui"
        chmod +x "$TF/build/cockpit-tui"
        ( cd "$TF/build" && tar -czf "$d/a.tgz" cockpit-tui )
    else
        mkdir -p "$TF/build/wrap"
        printf '#!/bin/sh\necho "cockpit-tui %s"\n' "$2" > "$TF/build/wrap/cockpit-tui"
        [ "${3:-}" != hang ] || printf 'exec sleep 20\n' >> "$TF/build/wrap/cockpit-tui"
        chmod +x "$TF/build/wrap/cockpit-tui"; : > "$TF/build/wrap/LICENSE"
        ( cd "$TF/build" && tar -czf "$d/a.tgz" wrap )
    fi
    for t in x86_64-unknown-linux-musl aarch64-unknown-linux-musl; do
        cp "$d/a.tgz" "$d/cockpit-tui-$t.tar.gz"
    done
    rm -f "$d/a.tgz"
    ( cd "$d" && sha256sum cockpit-tui-*.tar.gz > sha256.sum )
    if [ "${3:-}" = flip ]; then
        awk '{ c=substr($0,1,1); print (c=="0" ? "1" : "0") substr($0,2) }' \
            "$d/sha256.sum" > "$d/s2" && mv "$d/s2" "$d/sha256.sum"
    fi
}
tf() {                        # <release-base-url> <args...>
    local u=$1; shift
    COCKPIT_TUI_RELEASES="$u" env -u COCKPIT_TUI_OFFLINE COCKPIT_TUI_BIN="$TFB" \
        "$TF/plugin/scripts/tui-fetch" "$@" 2>&1
}
tf_ver() { "$TFB" --version 2>/dev/null; }

tf_release cockpit-tui-v0.1.0 0.1.0
tfout=$(tf "$TFR" --version cockpit-tui-v0.1.0); tfrc=$?
is "tui-fetch installs a tarball that matches its published checksum" "0" "$tfrc"

tf_release cockpit-tui-v0.2.0 0.2.0 flip
tfout=$(tf "$TFR" --version cockpit-tui-v0.2.0); tfrc=$?
is "a flipped checksum exits non-zero" "1" "$tfrc"
case "$tfout" in
    *REFUSED*"does not match its published checksum"*) ok "and says so instead of installing" ;;
    *) bad "and says so instead of installing" \
            "REFUSED ... does not match its published checksum" "$tfout" ;;
esac
is "and the working binary is untouched" "cockpit-tui 0.1.0" "$(tf_ver)"

# A checksum says the bytes arrived intact, not that they are the version the
# tag claims -- fzf's installer runs the same behavioural check.
tf_release cockpit-tui-v0.3.0 9.9.9
tfout=$(tf "$TFR" --version cockpit-tui-v0.3.0); tfrc=$?
is "a tarball whose binary reports another version installs nothing" "1" "$tfrc"
is "and the working binary is still the old one" "cockpit-tui 0.1.0" "$(tf_ver)"
unset -f tf tf_release tf_ver
fi

echo "== cockpit-tui versions: an rc sorts below its release (semver_ge, #1747) =="
# vnum drops a pre-release, so 0.8.2-rc.1 graded as 0.8.2: an rc board met the floor of the
# release it precedes, and stayed "already current" when that release was due. semver_ge
# orders cockpit-tui versions by SemVer (https://semver.org/#spec-item-11). tmux keeps vnum_ge.
sv_ge() { ( . "$DIR/scripts/lib/vnum.sh" && semver_ge "$1" "$2" ) && echo yes || echo no; }
for sv_r in "0.8.2-rc.1 0.8.2 no:an rc is below its release" \
            "0.8.2 0.8.2-rc.1 yes:a release meets its own rc"; do
    read -r sv_h sv_w sv_want <<< "${sv_r%%:*}"
    is "semver_ge $sv_h $sv_w: ${sv_r#*:}" "$sv_want" "$(sv_ge "$sv_h" "$sv_w")"
done
# The floor's own rc, against the real TUI_MIN, so a later floor keeps these rows. The board is
# a stand-in that prints its version; tmux a stub answering @cockpit_tui_version.
SV=$(mktmpd); mkdir -p "$SV/bin" "$SV/none"
SV_MIN=$(. "$DIR/scripts/lib/tui.sh" && printf '%s' "$TUI_MIN")
sv_board() { printf '#!/bin/sh\necho "cockpit-tui %s"\n' "$1" > "$SV/bin/cockpit-tui"
             chmod +x "$SV/bin/cockpit-tui"; }
printf '#!/bin/sh\nexit 0\n' > "$SV/none/tmux"
chmod +x "$SV/none/tmux"
sv_fetch() {                  # <tmux stub folder> -> "<exit>|<what tui-fetch said>"
    local out rc
    out=$(PATH="$SV/$1:$PATH" COCKPIT_TUI_BIN="$SV/bin/cockpit-tui" COCKPIT_TUI_OFFLINE=1 \
        "$DIR/scripts/tui-fetch" 2>&1); rc=$?
    printf '%s|%s' "$rc" "$out"
}
sv_board "$SV_MIN-rc.1"
is "tui-fetch, unpinned: a board at the floor's rc is not current, so the release is due" \
    "0|tui-fetch: skip: COCKPIT_TUI_OFFLINE is set, nothing fetched or built" "$(sv_fetch none)"
unset -f sv_ge sv_board sv_fetch
unset SV SV_MIN sv_r sv_h sv_w sv_want

echo "== cockpit-tui --json: a tmux call that does not answer in 2 s ends the read (#2364) =="
if need_tmux "cockpit-tui --json tmux wait"; then :; else
# A server with one agent pane, and a COCKPIT_TMUX stand-in that sleeps 10 s for list-panes and
# runs the real tmux for any other call. The read waits 2 s for tmux (TMUX_WAIT), kills the
# stand-in with its group, and fails as for a server that is gone. The stand-in logs its own pid
# and its sleep's, so the row checks that neither is left, each by its /proc name.
XW="cockpit-xw-$$"; SOCKS="$SOCKS $XW"; XWD=$(mktmpd)
cat > "$XWD/tmux" <<XWEOF
#!/bin/sh
case " \$* " in *" list-panes "*)
    printf '%s\n' "\$\$" >> "$XWD/pids"; sleep 10 & printf '%s\n' "\$!" >> "$XWD/pids"; wait; exit 0 ;;
esac
exec "$TMUX_REAL" "\$@"
XWEOF
chmod +x "$XWD/tmux"
"$TMUX_REAL" -L "$XW" -f /dev/null new-session -d -s x -c "$XWD" 'exec -a claude sleep 3600' \
    >/dev/null 2>&1
xw_t0=$(date +%s%N)
COCKPIT_TMUX="$XWD/tmux -L $XW" COCKPIT_LOG="$XWD/tui.log" timeout 20 \
    "$COCKPIT_TUI_BIN" --json 2>"$XWD/err"
xw_ms=$(( ($(date +%s%N) - xw_t0) / 1000000 ))
is "#2364: a read whose tmux sleeps 10 s on list-panes ends in under 3 s" "under 3 s" \
   "$([ "$xw_ms" -lt 3000 ] && echo "under 3 s" || echo "$xw_ms ms")"
# Up to 2 s for the two to go: the read's group kill takes the stand-in and its sleep, and the
# sleep is reaped by whoever adopted it. A pid counts as left only while its /proc comm is the
# stand-in's or sleep's and it is no zombie. Nothing here signals them (#2456).
xw_left=$(pids_gone "$XWD/pids" 2 tmux sleep)
is "#2364: the stand-in ran, and neither it nor its sleep is left" "2|" \
   "$(grep -c . "$XWD/pids" 2>/dev/null)|$xw_left"
"$TMUX_REAL" -L "$XW" kill-server >/dev/null 2>&1
fi

echo "== cockpit-board: r reviews a tile's pane, the return trip lands on the same pane, and jump ends the loop =="
# The real binary in a real window: the loop, --select and board.state end to
# end. tmux-review is a stub that records its argv; the panel is the real one.
if need_tmux "the board's return trip"; then :; else
RB="cockpit-rbz-$$"; SOCKS="$SOCKS $RB"; RBD=$(mktmpd)
mkdir -p "$RBD/p" "$RBD/state"
cp -r "$DIR"/scripts "$RBD/p/"
printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> %s\n' "$(tq "$RBD/rv")" > "$RBD/p/scripts/tmux-review"
chmod +x "$RBD/p/scripts/tmux-review"
"$TMUX_REAL" -L "$RB" -f /dev/null new-session -d -s t -x 120 -y 40 \
    'exec sleep 3600' >/dev/null 2>&1
RBP=()
for i in 1 2 3; do
    RBP+=("$("$TMUX_REAL" -L "$RB" new-window -d -P -F '#{pane_id}' -t t: \
        'exec -a claude sleep 3600')")
done
for p in "${RBP[@]}"; do
    "$TMUX_REAL" -L "$RB" set -p -t "$p" @panestate running >/dev/null 2>&1
done
# Tiles sort by state, then pane id: all running, so tile 2 is the second pane.
RBX=${RBP[1]}
RBENV="env COCKPIT_TUI_BIN=$(tq "$COCKPIT_TUI_BIN") XDG_STATE_HOME=$(tq "$RBD/state") \
COCKPIT_LOG=$(tq "$RBD/tui.log")"
rb_open() {                   # -> RBW, the wrapper's pane, with tiles drawn
    RBW=$("$TMUX_REAL" -L "$RB" new-window -d -P -F '#{pane_id}' -t t: \
        "$RBENV $(tq "$RBD/p/scripts/cockpit-board") -c rb-client")
    until_cap "$RB" "$RBW" '*Board  3 working*'
}
rb_gone() {                   # <pane>
    local i
    for i in $(seq 1 "$POLLS"); do
        "$TMUX_REAL" -L "$RB" list-panes -a -F '#{pane_id}' 2>/dev/null | grep -qx "$1" || return 0
        sleep 0.1
    done
    return 1
}
rb_rv() { tr '\n' ';' < "$RBD/rv" 2>/dev/null; }

rb_open ||
    bad "the board opens in a window" "Board  3 working" \
    "$("$TMUX_REAL" -L "$RB" capture-pane -p -t "$RBW")"
"$TMUX_REAL" -L "$RB" send-keys -t "$RBW" 2 r
until_file "$RBD/rv" '*-p*'
is "r on tile 2 reviews its pane, its lines said to the board's client" "-p $RBX -c rb-client;" \
   "$(rb_rv)"
# the stub returns at once: the board must come back, on that same pane
until_cap "$RB" "$RBW" '*Board  3 working*' ||
    bad "r returns to the board" "Board  3 working" \
    "$("$TMUX_REAL" -L "$RB" capture-pane -p -t "$RBW")"
"$TMUX_REAL" -L "$RB" send-keys -t "$RBW" r
until_file "$RBD/rv" '*-p*-p*'
is "r, then the return, lands on the same pane" "-p $RBX -c rb-client;-p $RBX -c rb-client;" \
   "$(rb_rv)"

until_cap "$RB" "$RBW" '*Board  3 working*'
sleep 1.5   # an Enter right after the board opens again is one still held
"$TMUX_REAL" -L "$RB" send-keys -t "$RBW" Enter
rb_gone "$RBW" ||
    bad "jump ends the loop" "the window closes" \
    "$("$TMUX_REAL" -L "$RB" capture-pane -p -t "$RBW")"
# =t: and not t: a bare t is tried as a window name prefix before a session, and
# automatic-rename can name an agent window "tmux" (the fork before its exec).
is "jump ends the loop, on the pane it jumped to" "$RBX" \
    "$("$TMUX_REAL" -L "$RB" display -p -t =t: '#{pane_id}')"
"$TMUX_REAL" -L "$RB" kill-server >/dev/null 2>&1
fi

echo "== prefix u goes to each waiting pane in turn, in a session group too (#3046) =="
# The key pressed in a real client, whose terminal is a pane of an outer server.
if need_tmux "prefix u's turns"; then :; else
JI="cockpit-jui-$$"; JO="cockpit-juo-$$"; SOCKS="$SOCKS $JI $JO"
ji() { "$TMUX_REAL" -L "$JI" "$@" 2>/dev/null; }
ji -f /dev/null new-session -d -s one -x 100 -y 30 'exec sleep 3600'
ji set -g @cockpit_go_key 0
ji run-shell "$DIR/cockpit.tmux"
JP=()
for i in 1 2; do JP+=("$(ji new-window -d -P -F '#{pane_id}' -t =one: 'exec -a claude sleep 3600')"); done
ji new-session -d -s two 'exec sleep 3600'
JP+=("$(ji new-window -d -P -F '#{pane_id}' -t =two: 'exec -a claude sleep 3600')")
for p in "${JP[@]}"; do ji set -p -t "$p" @panestate needs-input; done
"$TMUX_REAL" -L "$JO" -f /dev/null new-session -d -s o -x 100 -y 30 \
    "exec env -u TMUX $(tq "$TMUX_REAL") -L $JI attach -t =one" >/dev/null 2>&1
ju_at() { ji list-clients -F '#{pane_id}'; }
ju_x() { ji capture-pane -p -t "$1" | tr -cd x; }
ju_turns() {                  # <session>: where four presses go, from its first window, with an x typed right after each
    local i j was got=''
    for i in $(seq 1 "$POLLS"); do [ -z "$(ju_at)" ] || break; sleep 0.1; done
    ji switch-client -c "$(ji list-clients -F '#{client_name}')" -t "=$1:0"
    for i in 1 2 3 4; do
        was=$(ju_at)
        "$TMUX_REAL" -L "$JO" send-keys -t =o: C-b u x
        for j in $(seq 1 "$POLLS"); do [ "$(ju_at)" = "$was" ] || break; sleep 0.1; done
        got="$got $(ju_at)"
    done
    printf '%s' "$got"
}
JN=$(ju_turns one)
ji new-session -d -t =one -s view
# an agent that waits after the view: the list has the group's panes on both sides of two's
ji new-session -d -s four 'exec sleep 3600'
JP+=("$(ji new-window -d -P -F '#{pane_id}' -t =four: 'exec -a claude sleep 3600')")
ji set -p -t "${JP[3]}" @panestate needs-input
JW=" ${JP[*]}"
is "prefix u: with no group, from a group's first session and from its second, each waiting pane in turn" \
   " ${JP[0]} ${JP[1]} ${JP[2]} ${JP[0]}|$JW|$JW" "$JN|$(ju_turns one)|$(ju_turns view)"
until_cap "$JI" "${JP[3]}" '*xx*'
is "prefix u: a letter typed right after it goes to the agent it opens, not to the pane that is left (#3457)" \
   "|xxxx|xxx|xxx|xx" "$(ju_x "=one:0")|$(ju_x "${JP[0]}")|$(ju_x "${JP[1]}")|$(ju_x "${JP[2]}")|$(ju_x "${JP[3]}")"
# #3287: the keys in one burst, with two letters after them, and then a session number that is not there
JC=$(ji new-window -d -P -F '#{pane_id}' -t =two:5 'exec cat')
ji switch-client -c "$(ji list-clients -F '#{client_name}')" -t =one
ji kill-session -t =view; ji new-session -d -s new 'exec sleep 3600'
"$TMUX_REAL" -L "$JO" send-keys -t =o: C-b 0 2 5 a b C-b 0 9 5 c
until_cap "$JI" "$JC" '*abc*'
# a 1 after the wait has ended, with the terminal's focus lost in between
"$TMUX_REAL" -L "$JO" send-keys -t =o: C-b 0 2; sleep 1.1; "$TMUX_REAL" -L "$JO" send-keys -t =o: -l $'\033[O'; sleep 1.5
"$TMUX_REAL" -L "$JO" send-keys -t =o: 1; until_cap "$JI" "$JC" '*abc1*'
is "prefix 0, a session's number, a window's number go there, no digit reaches a pane before the wait ends and each does after it, and a number stays its session's" \
   "$JC|abc1|one 1,two 2,four 4,new 3," \
   "$(ju_at)|$(ji capture-pane -p -t "$JC" | head -1)|$(ji list-sessions -O creation -F '#{session_name} #{@cockpit_num}' | tr '\n' ',')"
ji kill-server; "$TMUX_REAL" -L "$JO" kill-server >/dev/null 2>&1
unset -f ji ju_at ju_x ju_turns
fi

echo "== cockpit-board: a message goes from the agent's screen to the agent it names, and is never lost =="
# The stand-in is a python named claude, as its hooks named it. It asks for brackets, shows what it got, and on an Enter
# writes the row that Claude Code 2.1.358 writes for a message that it takes at rest. As there, the transcript starts with
# the first message, so no hook named it on the pane, and a folded paste is wrapped, as this one always is.
if need_tmux "a message from the board"; then :; else
MB="cockpit-mb-$$"; SOCKS="$SOCKS $MB"; MBD=$(mktmpd); mkdir -p "$MBD/.claude/projects/p" "$MBD/state"
ln -s "$(command -v python3)" "$MBD/claude"
cat > "$MBD/agent.py" <<'AGENT'
import datetime, json, os, sys, tty
tty.setraw(0)
text, wrap = b'', '\n\n<pasted_content id="0b21">\n%s\n</pasted_content id="0b21">\n'
os.write(1, b'\x1b[?2004hready\r\n')
while True:
    text += os.read(0, 65536)
    os.write(1, b'\x1b[2J\x1b[H' + text.replace(b'\x1b', b'^'))
    if text.endswith(b'\r') and b'\x1b[201~' in text:
        said = text.split(b'\x1b[200~')[1].split(b'\x1b[201~')[0].decode().replace('\r', '\n')
        now = datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m-%dT%H:%M:%S.000Z')
        with open(sys.argv[1], 'a') as f:
            f.write(json.dumps({'type': 'user', 'timestamp': now, 'message': {'content': wrap % said}}) + '\n')
        text = b''
AGENT
mb() { "$TMUX_REAL" -L "$MB" "$@"; }
HOME=$MBD mb -f /dev/null new-session -d -s t -x 160 -y 40 -c "$MBD" 'exec sleep 3600' >/dev/null 2>&1
mb set-environment -g TMUX_COCKPIT_DIR "$DIR" \; set-environment -g XDG_STATE_HOME "$MBD/state" >/dev/null 2>&1
MBP=() MBS=0b5e7c1a-1e4b-4a67-8c9d-0e1f2a3b4c5
mb_agent() {                  # <i>: agent<i> with the conversation of that number, its pane added to MBP
    local p q
    p=$(mb new-window -d -P -F '#{pane_id}' -t t: -c "$MBD" "exec $(tq "$MBD/claude") $(tq "$MBD/agent.py") $(tq "$MBD/.claude/projects/p/$MBS$1.jsonl")")
    MBP+=("$p")
    until_cap "$MB" "$p" 'ready*'
    q=$(mb display -p -t "$p" '#{pane_pid}')
    mb set -p -t "$p" @cockpit_role "agent$1" \; set -p -t "$p" @panestate running \; set -p -t "$p" @cockpit_dir "$MBD" \; \
        set -p -t "$p" @cockpit_session "$MBS$1" \; \
        set -p -t "$p" @cockpit_claude_pid "$q:$(cut -d' ' -f22 "/proc/$q/stat")" >/dev/null 2>&1
}
for i in 1 2; do mb_agent "$i"; done
# As the key opens it: no COCKPIT_TUI_BIN is set then, and each part of cockpit finds the board by itself.
mb_open() {                   # -> MBW, the board with the box of the first agent
    MBW=$(mb new-window -d -P -F '#{pane_id}' -t t: -c "$MBD" \
        "env -u COCKPIT_TUI_BIN $(tq "$DIR/scripts/cockpit-board")")
    until_cap "$MB" "$MBW" '*Board  2 working*'
    [ -n "${1:-}" ] || mb send-keys -t "$MBW" w
    until_cap "$MB" "$MBW" '*Message to agent1*'
}
mb_got() { cat "$MBD/.claude/projects/p/$MBS$1.jsonl" 2>/dev/null | grep -cF "$2"; }
mb_open
mb send-keys -t "$MBW" Tab
mb send-keys -t "$MBW" -l 'qxsRdwn/?1'
until_cap "$MB" "$MBW" '*qxsRdwn/[?]1*' || bad "the board's keys are text in the box" "qxsRdwn/?1" "$(mb capture-pane -p -t "$MBW")"
mb send-keys -t "$MBW" Enter C-c
until_out 1 mb_got 1 'qxsRdwn/?1'
mb_open again
until_cap "$MB" "$MBW" '*to write*'
MBC="$(mb_got 1 'qxsRdwn/?1')-$(mb_got 2 'qxsRdwn/?1')"
is "a message goes once, to the agent the box names, also when the board closes right after the Enter, and its keys are text" \
    "1-0" "$MBC"
mb send-keys -t "$MBW" Tab
mb send-keys -t "$MBW" -l 'words for a closed one'
until_cap "$MB" "$MBW" '*words for a closed one*'
mb kill-pane -t "${MBP[0]}"
until_cap "$MB" "$MBW" '*agent1 is gone*'
mb send-keys -t "$MBW" Enter
mb send-keys -t "$MBW" Escape
until_out 'words for a closed one' mb list-buffers -F '#{buffer_sample}'   # the box names the paste list before they are in it
is "a message to an agent whose pane closed goes to no other, and tmux keeps the words" "0|words for a closed one" \
    "$(mb_got 2 closed)|$(mb list-buffers -F '#{buffer_sample}' 2>/dev/null)"
# #3428: tmux restarts. A pane's number comes again, so the words belong to the conversation: the pane that runs it
# gets them back, not sent, and the pane that has the old number gets none. Until it runs, the board names it.
mb kill-pane -t "$MBW"
mb_open again
mb send-keys -t "$MBW" Tab
mb send-keys -t "$MBW" -l 'words across a restart'
mbf() { grep -l 'words across a restart' "$MBD"/state/tmux-cockpit/panel/*.message 2>/dev/null | sed 's|.*-||' | tr '\n' ' '; }
until_out '2.message ' mbf >/dev/null
HOME=$MBD fresh_server -L "$MB" -f /dev/null -- -d -s t -x 160 -y 40 -c "$MBD" 'exec sleep 3600'
mb set-environment -g TMUX_COCKPIT_DIR "$DIR" \; set-environment -g XDG_STATE_HOME "$MBD/state" >/dev/null 2>&1
MBP=(); mb_agent 3
MBW=$(mb new-window -d -P -F '#{pane_id}' -t t: -c "$MBD" "env -u COCKPIT_TUI_BIN $(tq "$DIR/scripts/cockpit-board")")
MBL=none; until_cap "$MB" "$MBW" "*Words wait for 1 agent that doesn't run: agent2*" >/dev/null && MBL=named
mb kill-pane -t "$MBW"
mb kill-pane -t "${MBP[0]}"
MBP=(); mb_agent 2; mb_agent 3
MBW=$(mb new-window -d -P -F '#{pane_id}' -t t: -c "$MBD" "env -u COCKPIT_TUI_BIN $(tq "$DIR/scripts/cockpit-board")")
until_cap "$MB" "$MBW" '*words across a restart*' >/dev/null
is "after tmux restarts, words typed and not sent wait for their conversation, which the board names, and come back into the box of the pane that runs it, and nowhere else" \
    "named|%3 %4|3.message |0-0" "$MBL|${MBP[*]}|$(mbf)|$(mb_got 2 restart)-$(mb_got 3 restart)"
mb kill-server >/dev/null 2>&1
unset -f mb mb_open mb_got mb_agent mbf
fi

echo "== cockpit-board: an Enter right after an answer opens no pane (#3484) =="
# The board opened with its key in a real client, and the hook of each ask waits for its answer. The agents are stand-ins:
# their rows, the plan's window and the end of an ask are written here.
if need_tmux "an Enter after an answer"; then :; else
EI="cockpit-ei-$$"; EO="cockpit-eo-$$"; SOCKS="$SOCKS $EI $EO"; EID=$(mktmpd); mkdir -p "$EID/.claude/projects/p" "$EID/state"
ei() { "$TMUX_REAL" -L "$EI" "$@" 2>/dev/null; }
printf ' Would you like to proceed?\n\n ❯ 1. Yes, and use auto mode\n   2. Yes, manually approve edits\n   3. Tell Claude what to change\n\n ctrl+g to edit in Vim · p.md · esc to cancel\n' > "$EID/plan"
HOME="$EID" XDG_STATE_HOME="$EID/state" ei -f /dev/null new-session -d -s one -x 100 -y 40 'exec sleep 3600'
ei set-environment -g COCKPIT_TUI_BIN "$COCKPIT_TUI_BIN"
ei run-shell "$DIR/cockpit.tmux"
"$TMUX_REAL" -L "$EO" -f /dev/null new-session -d -s o -x 100 -y 40 \
    "exec env -u TMUX $(tq "$TMUX_REAL") -L $EI attach -t =one" >/dev/null 2>&1
until_out '?*' ei list-clients -F x >/dev/null
ei_at() { ei list-clients -F '#{window_index}'; }
ei_hook() { feed "$2"$'\n' env HOME="$EID" XDG_STATE_HOME="$EID/state" TMUX="$SOCKDIR/$EI,0,0" TMUX_PANE="$EIP" \
    CLAUDE_PID="$EIC" "$DIR/scripts/agent-state" "$1" 2>/dev/null; }
ei_answer() {                 # <tool> <its input> <n>: where the client is after an answer and four Enters, and then after one more
    local id="1111111$3-2222-4333-8444-555555555555" f got pay
    f="$EID/.claude/projects/p/$id.jsonl"
    EIP=$(ei new-window -d -P -F '#{pane_id}' -t "=one:$3" "cat $(tq "$EID/plan"); exec -a claude sleep 3600")
    EIC=$(ei display-message -p -t "$EIP" '#{pane_pid}')
    until_cap "$EI" "$EIP" '*esc to cancel*'
    printf '{"type":"assistant","timestamp":"%s","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_%s","name":"%s","input":%s}]}}\n' \
        "$(date -u +%Y-%m-%dT%H:%M:%S.000Z)" "$3" "$1" "$2" > "$f"
    pay="\"session_id\":\"$id\",\"transcript_path\":\"$f\",\"cwd\":\"$EID\""
    ei_hook session "{$pay,\"hook_event_name\":\"UserPromptSubmit\",\"prompt\":\"go\"}"
    ei_hook needs-input "{$pay,\"hook_event_name\":\"PermissionRequest\",\"tool_name\":\"$1\",\"tool_input\":$2}" > "$EID/out$3" &
    "$TMUX_REAL" -L "$EO" send-keys -t =o: C-b w; until_cap "$EO" =o: '*Board*1 waits for you*'
    "$TMUX_REAL" -L "$EO" send-keys -t =o: a; until_cap "$EO" =o: '*1-2 pick*'
    sleep 1                   # an Enter right after the window opened is one still held
    "$TMUX_REAL" -L "$EO" send-keys -t =o: 1 Enter; until_file "$EID/out$3" '*"allow"*' && got=answered
    printf '{"type":"user","timestamp":"%s","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_%s","content":"ok"}]}}\n' \
        "$(date -u +%Y-%m-%dT%H:%M:%S.000Z)" "$3" >> "$f"
    ei_hook post-tool "{$pay,\"hook_event_name\":\"PostToolUse\",\"tool_name\":\"$1\"}"
    until_cap "$EO" =o: '*Board  1 working*' || got+=" not closed"
    sleep 0.9                 # past the wait that every new screen has
    "$TMUX_REAL" -L "$EO" send-keys -t =o: Enter Enter Enter Enter; sleep 0.3
    got+=", at $(ei_at)"; sleep 1.5
    "$TMUX_REAL" -L "$EO" send-keys -t =o: Enter; until_out "$3" ei_at >/dev/null
    printf '%s' "$got, then at $(ei_at)"; ei select-window -t =one:0; ei kill-pane -t "$EIP"; }
is "four Enters after an answer to a question or a plan leave the pane closed, and one 2 seconds later opens it" \
    "answered, at 0, then at 1|answered, at 0, then at 2" \
    "$(ei_answer AskUserQuestion '{"questions":[{"question":"Which colour?","header":"Colour","multiSelect":false,"options":[{"label":"Red","description":""},{"label":"Blue","description":""}]}]}' 1)|$(ei_answer ExitPlanMode '{"plan":"Paint it","planFilePath":"/p.md"}' 2)"
ei kill-server; "$TMUX_REAL" -L "$EO" kill-server >/dev/null 2>&1
unset -f ei ei_at ei_hook ei_answer
fi

echo "== cockpit-board: one call to GitHub for two boards, and no wait for it (#3439) =="
# Two real boards on one server, and a gh that logs its call and hangs, then one that answers. One agent's branch was pushed
# and ended as 14, the other's was never pushed, and the first agent named 12.
if need_tmux "the board's call to GitHub"; then :; else
GB="cockpit-gb-$$"; SOCKS="$SOCKS $GB"; GBD=$(mktmpd); mkdir -p "$GBD/state" "$GBD/bin" "$GBD/shop"
gb() { "$TMUX_REAL" -L "$GB" "$@"; }
( cd "$GBD/shop" && git init -q . && git -c user.name=t -c user.email=t@t commit -q --allow-empty -m one &&
    git branch -M pay && git remote add origin https://github.com/acme/shop.git && git update-ref refs/remotes/origin/pay HEAD && git branch -q -u origin/pay &&
    git worktree add -q -b secret-plan ../other ) >/dev/null 2>&1
GBH=$(git -C "$GBD/shop" rev-parse HEAD)
printf '#!/bin/sh\necho "$*" >> %s/calls\nsleep 300\n' "$(tq "$GBD")" > "$GBD/bin/gh"; chmod +x "$GBD/bin/gh"
HOME=$GBD gb -f /dev/null new-session -d -s t -x 160 -y 40 -c "$GBD" 'exec sleep 3600' >/dev/null 2>&1
gb set-environment -g XDG_STATE_HOME "$GBD/state" \; set-environment -g XDG_CACHE_HOME "$GBD/cache" >/dev/null 2>&1
GBS=0b5e7c1a-1e4b-4a67-8c9d-0e1f2a3b4c51
gb_agent() { gb new-window -d -P -F '#{pane_id}' -t t: -c "$1" 'exec -a claude sleep 3600'; }
GBA=$(gb_agent "$GBD/shop"); GBO=$(gb_agent "$GBD/other")
gb set -p -t "$GBA" @panestate running \; set -p -t "$GBA" @cockpit_role Payer \; set -p -t "$GBA" @cockpit_session "$GBS" \; \
    set -p -t "$GBA" @cockpit_numbers "$GBS acme/shop 12" \; set -p -t "$GBO" @panestate running \; \
    set -p -t "$GBO" @cockpit_role Planner >/dev/null 2>&1
gb_open() { gb new-window -d -P -F '#{pane_id}' -t t: "PATH=$(tq "$GBD/bin"):\$PATH exec $(tq "$COCKPIT_TUI_BIN") board"; }
gb_calls() { grep -c graphql "$GBD/calls" 2>/dev/null; }
GB1=$(gb_open); GB2=$(gb_open)
until_out 1 gb_calls
GBK=
for p in "$GB1" "$GB2"; do
    until_cap "$GB" "$p" '*Board  2 working*' && gb send-keys -t "$p" / Payer Enter
    until_cap "$GB" "$p" '*Find: Payer*' && pgrep -f "$GBD/bin/gh" >/dev/null && GBK="$GBK answered"
done
gb send-keys -t "$GB1" i
until_cap "$GB" "$GB1" '*GitHub *not reached*' && GBK="$GBK, then not reached"
is "two boards make one call, both answer keys while gh hangs, and a branch that was never pushed is not named to GitHub" \
    " answered answered, then not reached|1|b0=pay|0" \
    "$GBK|$(gb_calls)|$(grep -o 'b[0-9]=.*' "$GBD/calls")|$(grep -c secret-plan "$GBD/calls")"
# the next call answers, and both boards show it
cat > "$GBD/bin/gh" <<GH
#!/bin/sh
cat <<'R'
{"data":{"r0":{"isFork":false,"i12":{"number":12,"state":"OPEN"},"o0":{"totalCount":0,"nodes":[]},
"e0":{"totalCount":1,"nodes":[{"number":14,"state":"MERGED","isCrossRepository":false,"headRefName":"pay","headRefOid":"$GBH"}]}}}}
R
GH
rm -f "$GBD/cache/tmux-cockpit/github/state.json"
gb send-keys -t "$GB1" Escape
GBK=
for p in "$GB1" "$GB2"; do until_cap "$GB" "$p" '*pay #14 merged*#12 open*' && GBK="$GBK shown"; done
gb set -g @cockpit_board_github off
until_out '' eval "gb capture-pane -p -t $GB1 | grep -e merged -e open | grep -v Enter" && GBK="$GBK, off"
is "a branch gets its pull request and its state from GitHub on both boards, and off takes them away" " shown shown, off" "$GBK"
gb kill-server >/dev/null 2>&1
unset -f gb gb_agent gb_open gb_calls
fi

echo "== cockpit-board: x asks first, y writes kill %N and its pane and window ids as .expect =="
# The real binary in a real window, with COCKPIT_ACTION as the wrapper sets it.
if need_tmux "the board's confirm"; then :; else
KB="cockpit-kb-$$"; SOCKS="$SOCKS $KB"; KBD=$(mktmpd)
mkdir -p "$KBD/state"
"$TMUX_REAL" -L "$KB" -f /dev/null new-session -d -s t -x 100 -y 30 \
    'exec sleep 3600' >/dev/null 2>&1
# #2116: an agent's name is the plugin's format, which the board reads: the shared formats, the
# real file, without the bar.
"$TMUX_REAL" -L "$KB" set -g @cockpit_statusbar off \; \
    source-file "$DIR/scripts/lib/statusbar.conf" >/dev/null 2>&1
KBP=()
# Both agents are named claude, their session name, in windows named claude too: the name
# cannot tell them apart, so .expect is the window id.
for n in claude claude; do
    KBP+=("$("$TMUX_REAL" -L "$KB" new-window -d -n "$n" -P -F '#{pane_id}' -t t: \
        'exec -a claude sleep 3600')")
done
for p in "${KBP[@]}"; do
    "$TMUX_REAL" -L "$KB" set -p -t "$p" @panestate running \; \
        set -p -t "$p" @cockpit_title claude >/dev/null 2>&1
done
kb_open() {                   # <pane> <action-dir> -> KBW, a board on that pane
    KBW=$("$TMUX_REAL" -L "$KB" new-window -d -P -F '#{pane_id}' -t t: \
        "env COCKPIT_READONLY=1 XDG_STATE_HOME=$(tq "$KBD/state") COCKPIT_ACTION=$(tq "$2/act") \
$(tq "$COCKPIT_TUI_BIN") board --select $1")
    until_cap "$KB" "$KBW" '*Board  [23] working*'
}
kb_cap() { "$TMUX_REAL" -L "$KB" capture-pane -p -J -t "$KBW" 2>/dev/null; }
kb_gone() {                   # <pane>
    local i
    for i in $(seq 1 "$POLLS"); do
        "$TMUX_REAL" -L "$KB" list-panes -a -F '#{pane_id}' 2>/dev/null | grep -qx "$1" || return 0
        sleep 0.1
    done
    return 1
}
KA=$(mktmpd)
kb_open "${KBP[0]}" "$KA" || bad "the board opens on the first" "Board  2 working" "$(kb_cap)"
"$TMUX_REAL" -L "$KB" send-keys -t "$KBW" x
until_cap "$KB" "$KBW" "*Kill claude?*No, go back*"
"$TMUX_REAL" -L "$KB" send-keys -t "$KBW" y
kb_gone "$KBW"
is "y writes kill %N" "kill ${KBP[0]}" "$(cat "$KA/act" 2>/dev/null)"
KBW0=$("$TMUX_REAL" -L "$KB" display -p -t "${KBP[0]}" '#{window_id}')
is "and the pane and its window id, not the shared name, as .expect, 0600" "${KBP[0]} $KBW0 600" \
    "$(cat "$KA/act.expect" 2>/dev/null) $(stat -c %a "$KA/act.expect" 2>/dev/null)"
# #2978: a kill ends the agents stopped behind the one in front too, so the question names them,
# reads them again at the yes, and the sessions popup counts them. Each agent is a copy of bash.
cp /bin/bash "$KBD/claude"; cp /bin/bash "$KBD/codex"; echo 'sleep 3600; :' > "$KBD/hold"
"$TMUX_REAL" -L "$KB" set -g @cockpit_agents_glob '|claude|codex|'
KBS=$("$TMUX_REAL" -L "$KB" new-session -d -P -F '#{pane_id}' -s two -x 100 -y 30 -c "$KBD" \
    "PS1='P> ' exec bash --norc -i")
kbs_run() {                   # <name>: starts it in KBS's shell and waits until it is in front
    "$TMUX_REAL" -L "$KB" send-keys -t "$KBS" "./$1 hold" Enter
    until_out "$1" "$TMUX_REAL" -L "$KB" display -p -t "$KBS" '#{pane_current_command}'
}
kbs_stop() {                  # ^Z, and waits for the shell
    "$TMUX_REAL" -L "$KB" send-keys -t "$KBS" C-z
    until_out bash "$TMUX_REAL" -L "$KB" display -p -t "$KBS" '#{pane_current_command}'
}
until_cap "$KB" "$KBS" '*P>*'; kbs_run codex; kbs_stop; kbs_run claude
"$TMUX_REAL" -L "$KB" set -p -t "$KBS" @panestate running \; \
    set -p -t "$KBS" @cockpit_title w
KA=$(mktmpd)
KBW=$("$TMUX_REAL" -L "$KB" new-window -d -P -F '#{pane_id}' -t t: \
    "COCKPIT_ACTION=$(tq "$KA/act") $(tq "$COCKPIT_TUI_BIN") sessions")
until_cap "$KB" "$KBW" '*Find: *'; "$TMUX_REAL" -L "$KB" send-keys -t "$KBW" -l two
until_cap "$KB" "$KBW" '*Find: two*'; "$TMUX_REAL" -L "$KB" send-keys -t "$KBW" C-x
is "the sessions popup counts the agent stopped behind another one" 0 \
    "$(until_cap "$KB" "$KBW" '*Kill session two?*2 agents close, *1 is stopped*'; echo $?)"
"$TMUX_REAL" -L "$KB" kill-pane -t "$KBW"
KA=$(mktmpd); kb_open "$KBS" "$KA"; "$TMUX_REAL" -L "$KB" send-keys -t "$KBW" x
is "x names the agent stopped behind the one in front" 0 \
    "$(until_cap "$KB" "$KBW" '*codex is stopped behind it.*'; echo $?)"
kbs_stop
"$TMUX_REAL" -L "$KB" send-keys -t "$KBW" y
is "a yes to a question that is no longer true asks again and kills nothing" "0 no" \
    "$(until_cap "$KB" "$KBW" '*This changed meanwhile:*in its shell.*'; echo $?) \
$([ -e "$KA/act" ] && echo yes || echo no)"
# The menu's Kill pane, asked on a client, by a binary under a folder holding = and a quote.
KBO="cockpit-kbo-$$"; SOCKS="$SOCKS $KBO"; mkdir "$KBD/p=q 'r'"
ln -s "$COCKPIT_TUI_BIN" "$KBD/p=q 'r'/cockpit-tui"
"$TMUX_REAL" -L "$KB" set -g @cockpit_tui_cmd "$(tq "$KBD/p=q 'r'/cockpit-tui")"
"$TMUX_REAL" -L "$KB" set-environment -g TMUX_COCKPIT_DIR "$DIR"   # where the menu finds scripts/popup-ask
KBX=$("$TMUX_REAL" -L "$KB" split-window -d -P -F '#{pane_id}' -t "$KBS" 'exec sleep 3600')
attach_client "$KBO" 100 30 "$KB" two
"$TMUX_REAL" -L "$KB" run-shell -b "#{@cockpit_tui_cmd} kill-menu pane '$KBS' \
'$("$TMUX_REAL" -L "$KB" list-clients -F '#{client_name}')'"
until_cap "$KBO" o '*2 agents close*in its shell.*No, go back*' ||
    bad "the menu's question names the stopped agents" "2 agents close" \
        "$("$TMUX_REAL" -L "$KBO" capture-pane -p -t o)"
"$TMUX_REAL" -L "$KB" send-keys -t "$KBS" fg Enter
until_out claude "$TMUX_REAL" -L "$KB" display -p -t "$KBS" '#{pane_current_command}'
"$TMUX_REAL" -L "$KBO" send-keys -t o y
is "the menu asks again when another agent is in front by its y" 0 \
    "$(until_cap "$KBO" o '*This changed meanwhile: *codex is stopped behind it.*No, go back*'; echo $?)"
"$TMUX_REAL" -L "$KB" select-pane -t "$KBX"
sleep 0.9   # a new question takes no key for 750 ms
"$TMUX_REAL" -L "$KBO" send-keys -t o y
is "and a second y kills the pane it was opened on, not the current one" "0 $KBX" \
    "$(kb_gone "$KBS"; echo $?) $("$TMUX_REAL" -L "$KB" list-panes -t two -F '#{pane_id}')"
# #3011: a click on the [x] of a floating pane, sent as the terminal's own mouse bytes. The active
# pane is KBX, and codex is stopped in the upper pane's shell.
"$TMUX_REAL" -L "$KB" set -g mouse on \; set -g @cockpit_statusbar on \; \
    run-shell "$DIR/cockpit.tmux" >/dev/null 2>&1
kb_float() {                  # <row> -> the id of a floating shell, 60 columns wide
    "$TMUX_REAL" -L "$KB" new-pane -d -P -F '#{pane_id}' -t "$KBX" -x 60 -y 6 -X 5 -Y "$1" -c "$KBD" \
        "PS1='P> ' exec bash --norc -i"
}
kb_close() {                  # <row>: clicks the [x] of the pane that kb_float made there
    "$TMUX_REAL" -L "$KBO" send-keys -t o -l "$(printf '\033[<0;62;%sM\033[<0;62;%sm' $(($1 + 1)) $(($1 + 1)))"
}
KBF=$(kb_float 3); KBS=$(kb_float 14)
until_cap "$KB" "$KBS" '*P>*'
until_cap "$KBO" o '*[[]x]*[[]x]*'; kb_close 14
is "the [x] of a floating pane closes that idle shell at once, and no other pane" "0 $KBX $KBF" \
    "$(kb_gone "$KBS"; echo $?) $("$TMUX_REAL" -L "$KB" list-panes -t two -F '#{pane_id}' | xargs)"
KBS=$KBF; until_cap "$KB" "$KBS" '*P>*'; kbs_run codex; kbs_stop; kb_close 3
is "and asks first about a shell with a stopped agent in it, which it names" "0 $KBX $KBF" \
    "$(until_cap "$KBO" o '*codex is stopped in its shell.*No, go back*'; echo $?) \
$("$TMUX_REAL" -L "$KB" list-panes -t two -f '#{!:#{E:@cockpit_own}}' -F '#{pane_id}' | xargs)"
sleep 0.9; "$TMUX_REAL" -L "$KBO" send-keys -t o n   # tmux next-3.9 has the question in a pane, the active one
kb_asked() { "$TMUX_REAL" -L "$KBO" capture-pane -p -t o | grep -c 'No, go back'; }
until_out 0 kb_asked; unset -f kb_asked
# #3359: [u] is over the right pane once the window is no longer zoomed, and what is typed next shows who is active.
KBU=$("$TMUX_REAL" -L "$KB" split-window -h -d -P -F '#{pane_id}' -t "$KBX" 'exec sleep 3600')
"$TMUX_REAL" -L "$KB" select-pane -t "$KBX" \; resize-pane -Z -t "$KBX"
until_cap "$KBO" o '*[[]u]*'
"$TMUX_REAL" -L "$KBO" send-keys -t o -l "$(printf '\033[<0;98;1M\033[<0;98;1m')"
until_out 0 "$TMUX_REAL" -L "$KB" display -p -t two '#{window_zoomed_flag}'
"$TMUX_REAL" -L "$KBO" send-keys -t o -l typed
is "a tap on [u] leaves full screen, and the same pane gets what is typed next" "0 0" \
    "$("$TMUX_REAL" -L "$KB" display -p -t two '#{window_zoomed_flag}') $(until_cap "$KB" "$KBX" '*typed*'; echo $?)"
"$TMUX_REAL" -L "$KB" kill-pane -t "$KBU"
# #3062: a jump to an agent that waits must not land under its open panel, which is KBF here.
kb_side() { "$TMUX_REAL" -L "$KB" display -p -t "$KBF" '#{?#{e|<:#{pane_left},#{window_width}},shown,out}'; }
"$TMUX_REAL" -L "$KB" set -p -t "$KBF" @cockpit_for "$KBX" \; select-pane -t "$KBF"
until_out shown kb_side; kbs=$(kb_side); "$TMUX_REAL" -L "$KB" select-pane -t "$KBX"
until_out out kb_side; kbs="$kbs $(kb_side)"; "$TMUX_REAL" -L "$KB" select-pane -t "$KBF"
until_out shown kb_side
is "#3062: an open panel is in view only while it is the active pane" "shown out shown" "$kbs $(kb_side)"
unset -f kb_side
# #3064: the panel is still in front of KBX, and none of these panes prints anything.
kb_wins() { "$TMUX_REAL" -L "$KB" list-windows -a -F '#{window_name}' | grep -cx "$1"; }
kbs=$(kb_wins claude); "$TMUX_REAL" -L "$KB" set -wu -t "$KBX" automatic-rename
for p in "$KBX Builder" "${KBP[0]} Third"; do
    TMUX=$("$TMUX_REAL" -L "$KB" display -p '#{socket_path},#{pid},0') "$COCKPIT_TUI_BIN" name ${p% *} "${p#* }" >/dev/null 2>&1
done
until_out 1 kb_wins Builder; kbs="$(kb_wins Builder) $((kbs - $(kb_wins claude))) $(kb_wins Third)"
"$TMUX_REAL" -L "$KB" set -g automatic-rename-format mine \; run-shell "$DIR/cockpit.tmux" >/dev/null 2>&1
is "a window has its agent's name, one named by hand keeps its own, and so does the user's own format" "1 0 0 mine" \
    "$kbs $("$TMUX_REAL" -L "$KB" show -gv automatic-rename-format)"
unset -f kb_wins
# #3238: the panel takes the mouse itself, and tmux tells a pane nothing of a drag that left it.
"$TMUX_REAL" -L "$KB" kill-pane -t "$KBF"
"$TMUX_REAL" -L "$KB" run-shell "XDG_STATE_HOME=$(tq "$KBD/state") XDG_CONFIG_HOME=$(tq "$KBD") \
    XDG_CACHE_HOME=$(tq "$KBD") $(tq "$DIR/scripts/cockpit-panel") --open -p $KBX -c x >/dev/null 2>&1"
until_cap "$KBO" o '*Write it*'
"$TMUX_REAL" -L "$KBO" send-keys -t o -l 'words to copy'
until_cap "$KBO" o '*words to copy*'
kby=$("$TMUX_REAL" -L "$KBO" capture-pane -p -t o | grep -n 'words to copy' | cut -d: -f1)
kbs=$("$TMUX_REAL" -L "$KB" display -p -t two '#{window_id}')
kbl=$("$TMUX_REAL" -L "$KBO" capture-pane -p -t o | sed -n "${kby}p"); kbl=${kbl%%words*}
"$TMUX_REAL" -L "$KBO" send-keys -t o -l \
    "$(printf '\033[<0;%s;%sM\033[<32;30;%sM' "$((${#kbl} + 1))" "$kby" "$kby")"
until_out '*48*' eval '"$TMUX_REAL" -L "$KBO" capture-pane -pe -t o | sed -n "${kby}p"' >/dev/null
"$TMUX_REAL" -L "$KBO" send-keys -t o -l "$(printf '\033[<32;30;30M\033[<0;30;30m')"
until_out 'words to copy' "$TMUX_REAL" -L "$KB" show-buffer
is "a drag over the panel's text copies it, also when let go on the bar, and the window stays" "words to copy $kbs" \
    "$("$TMUX_REAL" -L "$KB" show-buffer 2>/dev/null) \
$("$TMUX_REAL" -L "$KB" display -p -t two '#{window_id}')"
"$TMUX_REAL" -L "$KBO" send-keys -t o BSpace
is "Backspace deletes what a drag marked in the panel's box" 0 "$(until_cap "$KBO" o '*type what you want*'; echo $?)"
sleep 0.4   # a new screen takes no click for 300 ms
kby=$("$TMUX_REAL" -L "$KBO" capture-pane -p -t o | grep -n 'More')
kbs=${kby#*:}; kbs=${kbs%%More*}; kby="$((${#kbs} + 1));${kby%%:*}"
"$TMUX_REAL" -L "$KBO" send-keys -t o -l "$(printf '\033[<0;%sM\033[<0;%sm' "$kby" "$kby")"
until_cap "$KBO" o '*More for what you write*'
is "a click on a button of the panel presses it, with no touch mode" "More for what you write" \
    "$("$TMUX_REAL" -L "$KBO" capture-pane -p -t o | grep -o 'More for what you write')"
# #3238: a link of the Claude toolbar, drawn by a stand-in that takes the mouse as Claude Code does.
"$TMUX_REAL" -L "$KB" new-window -t two: "stty raw -echo; printf '\\033[?1000h\\033[?1006h\\033]8;;cockpit:used\\033\\\\skills 3\\033]8;;\\033\\\\ plain'; exec cat > $(tq "$KBD/clicks")"
until_cap "$KBO" o '*skills 3 plain*'
kby=$("$TMUX_REAL" -L "$KBO" capture-pane -p -t o | grep -n 'skills 3 plain' | cut -d: -f1)
kb_click() { "$TMUX_REAL" -L "$KBO" send-keys -t o -l "$(printf '\033[<0;%s;%sM\033[<0;%s;%sm' "$1" "$kby" "$1" "$kby")"; }
kb_click 3; until_cap "$KBO" o '*Find: *'; kbs="$? $(wc -c < "$KBD/clicks" | tr -d ' ')"
"$TMUX_REAL" -L "$KBO" send-keys -t o Escape; until_cap "$KBO" o '*skills 3 plain*'; kb_click 12
kb_got() { tr -cd 'Mm' < "$KBD/clicks"; }
until_out Mm kb_got; kbs="$kbs $(kb_got)"
for p in '≡' 'Skills and MCP'; do
    until_cap "$KBO" o "*$p*"
    kbl=$("$TMUX_REAL" -L "$KBO" capture-pane -p -t o | grep -n "$p" | head -1)
    kby=${kbl%%:*}; kbl=${kbl#*:}; kbl=${kbl%%"$p"*}; kb_click $((${#kbl} + 1))
done
until_cap "$KBO" o '*Find: *'; kbs="$kbs $?"
# the menu of a key has a lit row instead: Down and Enter take its second one, the panel
"$TMUX_REAL" -L "$KBO" send-keys -t o Escape; until_cap "$KBO" o '*skills 3 plain*'
"$TMUX_REAL" -L "$KBO" send-keys -t o C-b a; until_cap "$KBO" o '*Panel for this pane*'
"$TMUX_REAL" -L "$KBO" send-keys -t o Down Enter; until_cap "$KBO" o '*Write it*'; kbs="$kbs $?"
"$TMUX_REAL" -L "$KB" bind-key -n MouseDown1Pane display-message mine \; run-shell "$DIR/cockpit.tmux" >/dev/null 2>&1
is "a click on a link of the toolbar, or on a row of the menu that a tap opened, opens its list, and any other is the program's or the user's" \
    "0 0 Mm 0 0 display-message mine off" "$kbs $("$TMUX_REAL" -L "$KB" list-keys -T root -F '#{key_command}' MouseDown1Pane) \
$("$TMUX_REAL" -L "$KB" show -gv @cockpit_links)"
unset -f kb_click kb_got
# #1248: where a popup is a pane of a window (tmux 3.9), it stays when its client leaves. The hook ends it then,
# and only it: the popup of the client that is still there stays, and so does a pane of the person's own that
# was started with cockpit's mark for the pid that left.
if "$TMUX_REAL" -L "$KB" show-options -gw | grep -q '^popup-border-lines '; then
    skip_ "the popup of a client that left ends, and no other pane: on this tmux a popup ends with its client"
else
    KBO2="cockpit-kbo2-$$"; SOCKS="$SOCKS $KBO2"; attach_client "$KBO2" 100 30 "$KB" t
    kb_of() { "$TMUX_REAL" -L "$KB" list-clients -t "$1" -F "#{$2}"; }   # <session> <client field>
    kb_pops() { "$TMUX_REAL" -L "$KB" list-panes -a -f '#{pane_modal_flag}' -F '#{pane_start_command}'; }
    until_out '*?*' kb_of t client_pid
    for s in two t; do
        "$TMUX_REAL" -L "$KB" run-shell -b "$(tq "$DIR/scripts/popup-ask") $(tq "$(kb_of "$s" client_name)") $s: 30 5 N F -- sleep 3600"
    done
    kbl=$(kb_of two client_pid); kbh=$(kb_of t client_pid)
    until_out "*COCKPIT_POPUP_OF=$kbl *COCKPIT_POPUP_OF=*" kb_pops; until_out "*COCKPIT_POPUP_OF=$kbh *COCKPIT_POPUP_OF=*" kb_pops
    KBM=$("$TMUX_REAL" -L "$KB" new-window -d -P -F '#{pane_id}' -t t: "COCKPIT_POPUP=1 COCKPIT_POPUP_OF=$kbl exec sleep 3600")
    "$TMUX_REAL" -L "$KBO" kill-server >/dev/null 2>&1
    kb_left() { kb_pops | grep -c "COCKPIT_POPUP_OF=$kbl "; }
    until_out 0 kb_left
    is "the popup of a client that left ends, and no other pane" "0 1 $KBM" \
        "$(kb_left) $(kb_pops | grep -c "COCKPIT_POPUP_OF=$kbh ") $("$TMUX_REAL" -L "$KB" list-panes -a -f "#{==:#{pane_id},$KBM}" -F '#{pane_id}')"
    unset -f kb_of kb_pops kb_left
    "$TMUX_REAL" -L "$KBO2" kill-server >/dev/null 2>&1
fi
"$TMUX_REAL" -L "$KBO" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$KB" kill-server >/dev/null 2>&1
fi
echo "== R for a session restarts its idle claudes, and leaves a busy one and one with typed text (#2671) =="
# The real wrapper and binary on a private server, from the key: R on h:2, the row for
# all of session h in its question, y on the session's question, and cockpit-board's resume restart of each pane it names. Each claude is a copy of
# bash named claude holding a session of its own, its transcript under the account .claude-2 in the
# block's HOME, and its hooks' marks: h:1 and h:2 are done, h:1 with a draft mark of 0 and h:2 with
# none, so a yes to its unsent text goes with it; h:3 runs a turn, and h:4 is done with a mark of 1,
# typed text. The claude a restart starts, COCKPIT_CLAUDE, writes its arguments and the new
# claude's mark, as its SessionStart would, and waits. The board opens in a session of its own.
if need_tmux "R for a session"; then :; else
# A socket name of its own: the review-gate block above ends a server on cockpit-rh-<pid>, and
# run.sh alone runs every block in one shell, so a new server there is a second one (#573).
RH="cockpit-rhr-$$"; SOCKS="$SOCKS $RH"; RHD=$(cd -P "$(mktmpd)" && pwd)
mkdir -p "$RHD/state" "$RHD/managed" "$RHD/w" "$RHD/.claude-2"
cp /bin/bash "$RHD/claude"
printf '%s\n' 'sleep 3600; :' > "$RHD/hold.sh"
printf '%s\n' '#!/bin/sh' "printf '%s\\n' \"\$*\" > $(tq "$RHD")/resumed-\"\${TMUX_PANE#%}\"" \
    "$(tq "$TMUX_REAL") -S \"\${TMUX%%,*}\" set-option -p -t \"\$TMUX_PANE\" @cockpit_claude_pid 0:9" \
    'exec sleep 3600' > "$RHD/zzclaude"
chmod +x "$RHD/zzclaude"
rhslug=$(printf '%s' "$RHD/w" | sed 's/[^A-Za-z0-9-]/-/g')
mkdir -p "$RHD/.claude-2/projects/$rhslug"
"$TMUX_REAL" -L "$RH" -f /dev/null new-session -d -s h -x 120 -y 40 'exec sleep 3600' >/dev/null 2>&1
"$TMUX_REAL" -L "$RH" new-session -d -s b -x 120 -y 40 'exec sleep 3600' >/dev/null 2>&1
"$TMUX_REAL" -L "$RH" set -g @cockpit_statusbar off \; \
    source-file "$DIR/scripts/lib/statusbar.conf" \; set -g @cockpit_agents_glob '|claude|' >/dev/null 2>&1
rh_mark() {                   # <pane>: its claude as @cockpit_claude_pid names it, <pid>:<start>
    local pid s rhf
    pid=$("$TMUX_REAL" -L "$RH" display -p -t "$1" '#{pane_pid}' 2>/dev/null)
    s=$(cat "/proc/$pid/stat" 2>/dev/null); s=${s##*) }
    read -ra rhf <<< "$s"
    printf '%s:%s' "$pid" "${rhf[19]:-}"
}
RHP=() RHS=()
for n in 1 2 3 4; do
    p=$("$TMUX_REAL" -L "$RH" new-window -d -P -F '#{pane_id}' -t h: -c "$RHD/w" \
        "exec $(tq "$RHD/claude") $(tq "$RHD/hold.sh")")
    until_out claude "$TMUX_REAL" -L "$RH" display -p -t "$p" '#{pane_current_command}' >/dev/null
    s="0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6$n"
    : > "$RHD/.claude-2/projects/$rhslug/$s.jsonl"
    "$TMUX_REAL" -L "$RH" set -p -t "$p" @cockpit_session "$s" \; set -p -t "$p" @panestate done \; \
        set -p -t "$p" @cockpit_cfg "$RHD/.claude-2" \; set -p -t "$p" @cockpit_resume_dir "$RHD/w" \; \
        set -p -t "$p" @cockpit_claude_pid "$(rh_mark "$p")" >/dev/null 2>&1
    RHP+=("$p") RHS+=("$s")
done
"$TMUX_REAL" -L "$RH" set -p -t "${RHP[0]}" @cockpit_draft "0 $(rh_mark "${RHP[0]}")" \; \
    set -p -t "${RHP[2]}" @panestate running \; \
    set -p -t "${RHP[3]}" @cockpit_draft "1 $(rh_mark "${RHP[3]}")" >/dev/null 2>&1
rhpid() { "$TMUX_REAL" -L "$RH" display -p -t "$1" '#{pane_pid}' 2>/dev/null; }
rhran() { [ -e "$RHD/resumed-${1#%}" ] && echo yes || echo no; }
RHWAS=("$(rhpid "${RHP[0]}")" "$(rhpid "${RHP[1]}")" "$(rhpid "${RHP[2]}")" "$(rhpid "${RHP[3]}")")
RHENV="env HOME=$(tq "$RHD") XDG_STATE_HOME=$(tq "$RHD/state") COCKPIT_MANAGED_DIR=$(tq "$RHD/managed") \
COCKPIT_CLAUDE=$(tq "$RHD/zzclaude") COCKPIT_TUI_BIN=$(tq "$COCKPIT_TUI_BIN") COCKPIT_LOG=$(tq "$RHD/tui.log")"
RHW=$("$TMUX_REAL" -L "$RH" new-window -d -P -F '#{pane_id}' -t b: \
    "$RHENV $(tq "$DIR/scripts/cockpit-board") -c rh-client")
rh_cap() { "$TMUX_REAL" -L "$RH" capture-pane -p -J -t "$RHW" 2>/dev/null; }
until_cap "$RH" "$RHW" '*Board  1 working*' || bad "the board opens on four claudes" "Board  1 working" "$(rh_cap)"
"$TMUX_REAL" -L "$RH" send-keys -t "$RHW" d 3 R
until_cap "$RH" "$RHW" '*Restart both idle agents in h*' ||
    bad "R on a row of h offers all of its session" "Restart both idle agents in h" "$(rh_cap)"
"$TMUX_REAL" -L "$RH" send-keys -t "$RHW" Down Down
sleep 0.85                    # a new question takes no Enter for 0.75 s
"$TMUX_REAL" -L "$RH" send-keys -t "$RHW" Enter
rhask="R for the session asks about its two idle claudes and counts the busy one"
if until_cap "$RH" "$RHW" '*Restart both idle agents in h\?*'; then
    case "$(rh_cap)" in
        *'1 busy agent'*) ok "$rhask" ;;
        *) bad "$rhask" "1 busy agent and ..." "$(rh_cap)" ;;
    esac
else
    bad "$rhask" "Restart both idle agents in h? ..." "$(rh_cap)"
fi
"$TMUX_REAL" -L "$RH" send-keys -t "$RHW" y
POLLS=300 until_cap "$RH" "$RHW" '*2 of 2 restarted*' ||
    bad "y restarts both, and the board comes back with the note" "✓ cockpit: 2 of 2 restarted" "$(rh_cap)"
rhnew() { [ "$(rhpid "$1")" != "$2" ] && echo new || echo same; }
is "the two idle claudes each run a new process, resumed on their own sessions" \
    "new new|--resume ${RHS[0]}|--resume ${RHS[1]}" \
    "$(rhnew "${RHP[0]}" "${RHWAS[0]}") $(rhnew "${RHP[1]}" "${RHWAS[1]}")|$(cat "$RHD/resumed-${RHP[0]#%}" 2>/dev/null)|$(cat "$RHD/resumed-${RHP[1]#%}" 2>/dev/null)"
is "the busy one and the one with typed text run as they ran" "${RHWAS[2]} ${RHWAS[3]}|no no" \
    "$(rhpid "${RHP[2]}") $(rhpid "${RHP[3]}")|$(rhran "${RHP[2]}") $(rhran "${RHP[3]}")"
# the note of an action on the last agent shows on the board that is empty then (#3379)
for k in 0 1 3; do "$TMUX_REAL" -L "$RH" kill-pane -t "${RHP[k]}"; done
for k in $(seq 1 "$POLLS"); do case "$(rh_cap)" in *' ended'*) sleep 0.1 ;; *) break ;; esac; done
"$TMUX_REAL" -L "$RH" send-keys -t "$RHW" x
until_cap "$RH" "$RHW" '*Kill*?*' >/dev/null
"$TMUX_REAL" -L "$RH" send-keys -t "$RHW" y
if until_cap "$RH" "$RHW" '*No agents yet*cockpit: killed*'; then ok "x on the last agent says so on the empty board"
else bad "x on the last agent says so on the empty board" "No agents yet ... cockpit: killed ..." "$(rh_cap)"; fi
"$TMUX_REAL" -L "$RH" send-keys -t "$RHW" q
"$TMUX_REAL" -L "$RH" kill-server >/dev/null 2>&1
unset RHW RHENV
fi

echo "== cockpit-panel: insert pastes without Enter, send adds it, and the text arrives clean =="
# The panel is the one wrapper that writes into a pane, so it is driven for real:
# a fake claude, a target running cat, the panel in a second window, send-keys.
if need_tmux "cockpit-panel end to end"; then :; else
# The folder's own name holds a blank, so that the paths this block pastes into a pane's
# command string are odd whatever TMPDIR is: bare, sh split them (#990, C2c).
PN="cockpit-pn-$$"; SOCKS="$SOCKS $PN"; PND="$(mktmpd)/p n"
mkdir -p "$PND/bin" "$PND/cache" "$PND/cfg"
cat > "$PND/bin/claude" <<PNFAKE
#!/bin/sh
cat >/dev/null
cat "$PND/reply"
PNFAKE
chmod +x "$PND/bin/claude"
"$TMUX_REAL" -L "$PN" -f /dev/null new-session -d -s t -x 120 -y 40 'exec sleep 300' >/dev/null 2>&1
# #2875: a process counts as a claude only by the agents glob the plugin sets at load
"$TMUX_REAL" -L "$PN" set -g @cockpit_agents_glob '|claude|'
# The fake is found on PATH, as the real one would be; COCKPIT_CLAUDE would beat it.
PNENV="env -u COCKPIT_CLAUDE $(tq "PATH=$PND/bin:$SHIM:/usr/bin:/bin")"
PNENV="$PNENV XDG_CACHE_HOME=$(tq "$PND/cache") XDG_CONFIG_HOME=$(tq "$PND/cfg")"
PNENV="$PNENV COCKPIT_LOG=$(tq "$PND/tui.log")"
pn_gone() {                   # <pane>  the wrapper has exited and its window with it
    local i
    for i in $(seq 1 "$POLLS"); do
        "$TMUX_REAL" -L "$PN" list-panes -a -F '#{pane_id}' 2>/dev/null | grep -qx "$1" || return 0
        sleep 0.1
    done
    return 1
}
pn_go() {                     # <target-cmd> <draft> [<wait>]  -> PNA target, PNB panel, result view
    PNA=$("$TMUX_REAL" -L "$PN" new-window -d -P -F '#{pane_id}' -t t: "$1")
    # the panel records what the target runs as it starts, so a target that sets itself up first
    # is waited for
    [ -z "${3:-}" ] || "$3" || return 1
    PNB=$("$TMUX_REAL" -L "$PN" new-window -d -P -F '#{pane_id}' -t t: \
        "$PNENV $(tq "$DIR/scripts/cockpit-panel") -p $PNA -c pn-client")
    until_cap "$PN" "$PNB" '*type what you want*' || return 1
    "$TMUX_REAL" -L "$PN" send-keys -t "$PNB" -l "$2"
    # an Enter that comes with other keys is a paste's line end
    until_cap "$PN" "$PNB" "*$2*" >/dev/null; sleep 0.2
    "$TMUX_REAL" -L "$PN" send-keys -t "$PNB" Enter
    until_cap "$PN" "$PNB" '*Put in pane*'
}
pn_enter() {                  # <keys before it>  Enter in PNB, pressed again if the screen stays as it is
    local i j was
    [ $# -eq 0 ] || "$TMUX_REAL" -L "$PN" send-keys -t "$PNB" "$@"
    for i in 1 2 3 4 5 6 7 8; do
        # a new screen takes no Enter for 0.75 s, by the panel's clock
        sleep 0.85
        was=$(pn_cap)
        "$TMUX_REAL" -L "$PN" send-keys -t "$PNB" Enter
        for j in 1 2 3 4 5; do
            sleep 0.1
            [ "$(pn_cap)" = "$was" ] || return 0
        done
    done
}
pn_count() { "$TMUX_REAL" -L "$PN" capture-pane -p -t "$1" | grep -cxF "$2"; }
pn_cap() { "$TMUX_REAL" -L "$PN" capture-pane -p -t "$PNB" 2>/dev/null; }

printf '<text>panel says hi</text>' > "$PND/reply"
pn_go 'exec cat' 'say hi' ||
    bad "the panel reaches its result view" "Put in pane" \
    "$("$TMUX_REAL" -L "$PN" capture-pane -p -t "$PNB")"
# #3012: Copy says "copied" only of a text tmux has, under set-clipboard's default
pn_enter Tab Tab Tab Tab
until_cap "$PN" "$PNB" '*Edit it here*'
pn_enter
until_cap "$PN" "$PNB" '*copied 13 chars to tmux only*'
is "Copy copies the answer into a tmux buffer, and says that the panel's client is gone" "panel says hi" \
    "$("$TMUX_REAL" -L "$PN" show-buffer 2>/dev/null)"
pn_enter
# more of them, as from a double press or a held key, go to whichever pane is in front by then
front=$PNB
for _ in 1 2 3; do
    sleep 0.2
    "$TMUX_REAL" -L "$PN" list-panes -a -F '#{pane_id}' | grep -qx "$PNB" || front=$PNA
    "$TMUX_REAL" -L "$PN" send-keys -t "$front" Enter
done
pn_gone "$PNB"
until_cap "$PN" "$PNA" '*panel says hi*'
# cat echoes a pasted line once and prints it again only after Enter.
is "Put in pane puts the answer into the target pane without Enter, though Enter comes again" "1" \
    "$(pn_count "$PNA" 'panel says hi')"

pn_go 'exec cat' 'say hi' || bad "the panel reaches its result view (send)" "Put in pane" "$(pn_cap)"
pn_enter Tab
pn_gone "$PNB"
until_cap "$PN" "$PNA" '*panel says hi*panel says hi*'
is "Send now sends the answer and presses Enter" "2" \
    "$(pn_count "$PNA" 'panel says hi')"

# #3215: a pasted line end is an Enter to a shell that does not bracket a paste, as dash. What is typed
# after the paste joins the line only while that has not run.
PNA=$("$TMUX_REAL" -L "$PN" new-window -d -P -F '#{pane_id}' -t t: 'exec sh')
PNB=$("$TMUX_REAL" -L "$PN" new-window -d -P -F '#{pane_id}' -t t: \
    "$PNENV $(tq "$DIR/scripts/cockpit-panel") -p $PNA -c pn-client")
until_cap "$PN" "$PNB" '*type what you want*' ||
    bad "#3215: the panel opens" "type what you want" "$(pn_cap)"
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" -l 'echo a line'
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" C-j C-j
sleep 0.1                     # a Tab right after them is one more key of a paste
pn_enter Tab
until_cap "$PN" "$PNB" '*as they are*No model*' >/dev/null
pn_enter Down Down Down
pn_gone "$PNB"
until_cap "$PN" "$PNA" '*echo a line*'
"$TMUX_REAL" -L "$PN" send-keys -t "$PNA" ' of mine' Enter
until_cap "$PN" "$PNA" '*of mine*of mine*'
is "#3215: words with a line end after them go into a shell that brackets no paste, and are not run" "1" \
    "$(pn_count "$PNA" 'a line of mine')"

# #2875: a claude moves its folder all the time, as with a cd in a Bash call. The panel opened on
# a claude its hooks named pastes into that claude in the same session while it is in front of
# its terminal, whatever its folder by the send. The target is such a claude: a python named
# claude, as its process and its argv name it, working in the folder its @cockpit_dir declares.
# Once the file it is given appears, it hands the terminal to a sleep of its own, as a claude
# that opened an editor does, and the send then pastes nothing. The stand-in lives in a folder
# with no blank, as tmux names a pane by its command's first word. Both it and its child put the
# child in a group of its own, so the group is there whichever runs first. Once the child has
# become the sleep, the stand-in's own setpgid is refused (EACCES), and it goes on: left
# uncaught on a loaded box, that ended the stand-in, and its pane with it.
PNF1=$(mktmpd); PNF2=$(mktmpd); PNTG=$(mktmpd)
ln -s "$(command -v python3)" "$PNTG/claude"
printf '%s\n' 'import os, signal, sys, time' 'signal.signal(signal.SIGTTOU, signal.SIG_IGN)' \
    'while not os.path.exists(sys.argv[1]):' '    time.sleep(0.05)' 'pid = os.fork()' \
    'if pid == 0:' '    os.setpgid(0, 0)' '    os.execvp("sleep", ["sleep", "300"])' \
    'try:' '    os.setpgid(pid, pid)' 'except PermissionError:' '    pass' \
    'os.tcsetpgrp(0, pid)' 'time.sleep(300)' > "$PND/hold.py"
pn_hooked() {                 # PNA as a claude its hooks named, working in PNF1
    local p
    until_out claude "$TMUX_REAL" -L "$PN" display -p -t "$PNA" '#{pane_current_command}' ||
        return 1
    p=$("$TMUX_REAL" -L "$PN" display -p -t "$PNA" '#{pane_pid}')
    "$TMUX_REAL" -L "$PN" set -p -t "$PNA" @cockpit_dir "$PNF1" \; \
        set -p -t "$PNA" @panestate done \; \
        set -p -t "$PNA" @cockpit_session 0b5e7c1a-1e4b-4a67-8c9d-0e1f2a3b4c5d \; \
        set -p -t "$PNA" @cockpit_claude_pid "$p:$(cut -d' ' -f22 "/proc/$p/stat")" >/dev/null 2>&1
}
pn_hooked_go() {              # <flip file>  -> PNA such a claude, PNB the panel
    local t="exec bash -c 'exec -a claude \"\$0\" \"\$1\" \"\$2\"'"
    pn_go "$t $(tq "$PNTG/claude") $(tq "$PND/hold.py") $(tq "$1")" 'say hi' pn_hooked ||
        bad "the panel reaches its result view (a claude its hooks named)" "Put in pane" "$(pn_cap)"
}
pn_set() { "$TMUX_REAL" -L "$PN" set -p -t "$PNA" "$@" >/dev/null 2>&1; }
pn_insert() {                 # Put in pane, then the panel gone
    pn_enter
    pn_gone "$PNB"
}
pn_refuse() {                 # Put in pane on a send the panel refuses: its box closed with ^C, and the log's line
    pn_enter
    until_cap "$PN" "$PNB" '*Not sent*' >/dev/null
    "$TMUX_REAL" -L "$PN" send-keys -t "$PNB" C-c
    pn_gone "$PNB"
    grep -F "send $PNA: " "$PND/tui.log" 2>/dev/null | tail -n 1 | sed 's/^.*send %[0-9]*: //'
}
pn_hooked_go "$PND/flip-a"
pn_set @cockpit_dir "$PNF2"
pn_insert
until_cap "$PN" "$PNA" '*panel says hi*'
is "#2875: Put in pane pastes into the claude its hooks named, its folder moved since the panel opened" "1" \
    "$(pn_count "$PNA" 'panel says hi')"
pn_hooked_go "$PND/flip-b"
: > "$PND/flip-b"
until_out sleep "$TMUX_REAL" -L "$PN" display -p -t "$PNA" '#{pane_current_command}' ||
    bad "#2875: the claude hands its terminal to a sleep" "sleep" \
    "$("$TMUX_REAL" -L "$PN" display -p -t "$PNA" '#{pane_current_command}')"
pn_refuse >/dev/null
is "#2875: a program the claude opened in front of it gets nothing" "0" "$(pn_count "$PNA" 'panel says hi')"
pn_hooked_go "$PND/flip-c"
pn_set @cockpit_session 3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d
pn_refuse >/dev/null
is "#2875: a new session of that claude, as /clear starts, gets nothing" "0" "$(pn_count "$PNA" 'panel says hi')"
# The same claude stopped with ^Z, a shell in front: what is pasted then would run in the shell.
pn_jobbed() {                 # PNA: an interactive bash running such a claude as its job
    local p c
    "$TMUX_REAL" -L "$PN" send-keys -t "$PNA" -l \
        "$(tq "$PNTG/claude") $(tq "$PND/hold.py") $(tq "$PND/flip-g")"
    "$TMUX_REAL" -L "$PN" send-keys -t "$PNA" Enter
    until_out claude "$TMUX_REAL" -L "$PN" display -p -t "$PNA" '#{pane_current_command}' ||
        return 1
    p=$("$TMUX_REAL" -L "$PN" display -p -t "$PNA" '#{pane_pid}')
    c=$(cut -d' ' -f1 "/proc/$p/task/$p/children")
    pn_set @cockpit_dir "$PNF1" \; set -p -t "$PNA" @panestate done \; \
        set -p -t "$PNA" @cockpit_session 0b5e7c1a-1e4b-4a67-8c9d-0e1f2a3b4c5d \; \
        set -p -t "$PNA" @cockpit_claude_pid "$c:$(cut -d' ' -f22 "/proc/$c/stat")"
}
pn_go "exec bash --norc --noprofile -i" 'say hi' pn_jobbed ||
    bad "the panel reaches its result view (a claude run as a job)" "Put in pane" "$(pn_cap)"
"$TMUX_REAL" -L "$PN" send-keys -t "$PNA" C-z
until_out bash "$TMUX_REAL" -L "$PN" display -p -t "$PNA" '#{pane_current_command}' ||
    bad "#2875: ^Z stops the claude and its shell comes in front" "bash" \
    "$("$TMUX_REAL" -L "$PN" display -p -t "$PNA" '#{pane_current_command}')"
pn_refuse >/dev/null
is "#2875: the same claude stopped with a shell in front gets nothing" "0" \
    "$("$TMUX_REAL" -L "$PN" capture-pane -p -t "$PNA" | grep -c 'panel says hi')"
# A closed panel's kept file has the claude it was opened on, as it has the folder.
PNENV0=$PNENV; PNENV="$PNENV XDG_STATE_HOME=$(tq "$PND/hidst")"
pn_hooked_go "$PND/flip-h"
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" Escape
until_cap "$PN" "$PNB" '*1 paid call*' >/dev/null
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" -l ' as typed here'
until_cap "$PN" "$PNB" '*as typed here*' >/dev/null
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" C-c
pn_gone "$PNB"
PNH="$PND/hidst/tmux-cockpit/panel/$("$TMUX_REAL" -L "$PN" display -p '#{pid}:#{start_time}')-${PNA#%}.kept"
until_out '*[0-9]/*' sed -n 3p "$PNH" >/dev/null ||
    bad "#2875: a closed panel keeps the claude in its file" "<pid>/<session>" "$(sed -n 3p "$PNH")"
pn_set @cockpit_dir "$PNF2"
PNB=$("$TMUX_REAL" -L "$PN" new-window -d -P -F '#{pane_id}' -t t: \
    "$PNENV $(tq "$DIR/scripts/cockpit-panel") -p $PNA -c pn-client")
until_cap "$PN" "$PNB" '*as typed here*' ||
    bad "#2875: the draft comes back" "as typed here" "$(pn_cap)"
pn_enter Tab
until_cap "$PN" "$PNB" '*as they are*No model*' >/dev/null
pn_enter Down Down Down
pn_gone "$PNB"
until_cap "$PN" "$PNA" '*as typed here*'
is "#2875: a draft kept and brought back pastes into its claude, its folder moved meanwhile" "1" \
    "$(pn_count "$PNA" 'say hi as typed here')"
PNENV=$PNENV0
# #2875: a text the panel did not send is kept. Every way out of the panel loads each text left
# into a tmux buffer of its own name.
pn_plain() { "$TMUX_REAL" -L "$PN" set -p -t "$PNA" @cockpit_dir "$PNF1" >/dev/null 2>&1; }
pn_unsent() {                 # the unsent buffers of PNA, one name a line
    "$TMUX_REAL" -L "$PN" list-buffers -F '#{buffer_name}' | grep -x "cockpit-unsent-${PNA#%}-[0-9-]*"
}
# a send refused as the folder moved
pn_go 'exec cat' 'say hi' pn_plain ||
    bad "the panel reaches its result view (a refused send)" "Put in pane" "$(pn_cap)"
pn_set @cockpit_dir "$PNF2"
pn_refuse >/dev/null
PNU=$(pn_unsent)
is "#2875: a refused send's text lands in a tmux buffer of its own" "0|panel says hi" \
    "$(pn_count "$PNA" 'panel says hi')|$("$TMUX_REAL" -L "$PN" show-buffer -b "${PNU:-none}" 2>/dev/null)"
# the popup torn down while the send is still checked
printf '%s\n' '#!/bin/sh' 'if [ "$1" = panel-claude ] && [ "$#" -eq 3 ]; then' \
    "    : > $(tq "$PND/asked"); exec sleep 6" 'fi' \
    "exec $(tq "$COCKPIT_TUI_BIN") \"\$@\"" > "$PND/heldtui"
chmod +x "$PND/heldtui"
rm -f "$PND/asked"
PNENV="$PNENV0 COCKPIT_TUI_BIN=$(tq "$PND/heldtui")"
pn_hooked_go "$PND/flip-u"
PNENV=$PNENV0
pn_enter
until_out '?*' ls -- "$PND/asked" >/dev/null
"$TMUX_REAL" -L "$PN" kill-pane -t "$PNB"
until_out '?*' pn_unsent >/dev/null
PNU=$(pn_unsent)
is "#2875: a popup torn down while the send is checked keeps the text in a tmux buffer" \
    "0|panel says hi" \
    "$(pn_count "$PNA" 'panel says hi')|$("$TMUX_REAL" -L "$PN" show-buffer -b "${PNU:-none}" 2>/dev/null)"
# #2875: a refused send opens a box over its text. With a shell in front of the claude,
# the first yes only asks once more, and the second sends.
pn_go "exec bash --norc --noprofile -i" 'say hi' pn_jobbed ||
    bad "the panel reaches its result view (a shell in front, the box)" "Put in pane" "$(pn_cap)"
"$TMUX_REAL" -L "$PN" send-keys -t "$PNA" C-z
until_out bash "$TMUX_REAL" -L "$PN" display -p -t "$PNA" '#{pane_current_command}' >/dev/null
pn_enter
until_cap "$PN" "$PNB" '*Not sent*panel says hi*Put it in anyway*' >/dev/null
pn_enter Tab Tab
PNC=$(until_cap "$PN" "$PNB" '*all the same*Yes, put it in*' || echo 'no second question, '
    "$TMUX_REAL" -L "$PN" capture-pane -p -t "$PNA" | grep -c 'panel says hi')
pn_enter Tab
pn_gone "$PNB" || PNC="$PNC, the panel stays"
until_cap "$PN" "$PNA" '*panel says hi*' >/dev/null
is "#2875: a shell in front asks twice: the first yes sends nothing, the second sends" "0|1" \
    "$PNC|$("$TMUX_REAL" -L "$PN" capture-pane -p -t "$PNA" | grep -c 'panel says hi')"

# #3198: a menu that opened after the panel did gets no text and no Enter. The stand-in is a bash named
# claude that says "got:" of each line it is sent, in a folder with no blank, as hold.py's is.
# The question is as Claude Code 2.1.358 draws it, letter for letter: its keys line is in small letters,
# which a rule for "Esc" did not see (#3202).
PNMN=$(mktmpd)
ln -s "$(command -v bash)" "$PNMN/claude"
printf ' Proceed?\n ❯ 1. Yes\n   2. No\n' > "$PND/menu"
cat > "$PND/question" <<'QUESTION'
  Ask · Cache
  Which cache should the build use?
  ❯ 1. Disk
       Keep files on disk
    2. Memory
       Keep files in memory
    3. None
       No cache
    4. Type something else
  ↑/↓ to navigate · enter to select · esc to cancel
QUESTION
pn_line='while read -r l; do echo "got: $l"; done'
pn_menu_send() {              # <claude's script>  the panel with Send now lit
    pn_go "exec $(tq "$PNMN/claude") --norc -c $(tq "$1")" 'say hi' ||
        bad "the panel reaches its result view (a menu)" "Put in pane" "$(pn_cap)"
    "$TMUX_REAL" -L "$PN" send-keys -t "$PNB" Tab
    until_cap "$PN" "$PNB" '*and presses Enter*' >/dev/null
}
pn_texts() {                  # how often PNA shows the text, and how often it was sent
    printf '%s-%s' "$("$TMUX_REAL" -L "$PN" capture-pane -p -t "$PNA" | grep -c 'panel says hi')" \
        "$("$TMUX_REAL" -L "$PN" capture-pane -p -t "$PNA" | grep -c 'got:')"
}
pn_menu_send "$pn_line"
cat "$PND/question" > "$("$TMUX_REAL" -L "$PN" display -p -t "$PNA" '#{pane_tty}')"
until_cap "$PN" "$PNA" '*esc to cancel*' >/dev/null
pn_enter
until_cap "$PN" "$PNB" '*Claude waits for an answer*Put it in anyway*' >/dev/null
pn_enter Tab Tab
PNC=$(until_cap "$PN" "$PNB" '*all the same*Yes, put it in*' || echo 'no second question, '
    pn_texts)
pn_enter Tab
pn_gone "$PNB" || PNC="$PNC, the panel stays"
until_cap "$PN" "$PNA" '*panel says hi*' >/dev/null
is "#3198: Send now on a menu that opened since pastes nothing, and a yes twice then pastes with no Enter" "0-0|1-0" \
    "$PNC|$(pn_texts)"
# Claude's box as 2.1.358 draws it, with its own dim suggestion under a drawn cursor and with words that somebody typed. Send now goes
# out with the first, and asks with the second, as its Enter would send both as one message.
pn_box() {                    # <what the box holds>  Send now over a claude with that box. Text that went shows twice, as typed and as got
    pn_menu_send "$pn_line"
    printf '\n────────────────────\n\033[39m❯\302\240%b\033[0m\n────────────────────\n  manual mode on\n' "$1" \
        > "$("$TMUX_REAL" -L "$PN" display -p -t "$PNA" '#{pane_tty}')"
    until_cap "$PN" "$PNA" '*manual mode on*' >/dev/null
    pn_enter
}
pn_box '\033[7mr\033[0m\033[2mun the tests too'
pn_gone "$PNB" || bad "Send now goes out past a suggestion in Claude's box" "sent" "$(pn_cap)"
PNC=$(pn_texts)
pn_box 'typed there'
until_cap "$PN" "$PNB" "*Claude's box already has text in it*Send it anyway*" >/dev/null || PNC="$PNC, no question"
PNC="$PNC|$(pn_texts)"
pn_enter Tab Tab
pn_gone "$PNB" || PNC="$PNC, the panel stays"
until_cap "$PN" "$PNA" '*got:*' >/dev/null
is "Send now sends nothing while words are typed in Claude's box, until a yes, and a suggestion there is no such words" \
    "2-1|0-0|2-1" "$PNC|$(pn_texts)"
# #3218: a claude that asks for brackets gets the text into its question, as its text field may be lit. This
# one draws no question any more once text comes, so only the test before the paste can hold the Enter back.
pn_menu_send "printf '\\033[?2004h'; stty -echo; read -rsn1 l; clear; read -rsn24 l; echo \"\$l\"; $pn_line"
cat "$PND/question" > "$("$TMUX_REAL" -L "$PN" display -p -t "$PNA" '#{pane_tty}')"
until_cap "$PN" "$PNA" '*esc to cancel*' >/dev/null
pn_enter
pn_gone "$PNB" || bad "#3218: the panel closes" "gone" "$(pn_cap)"
until_cap "$PN" "$PNA" '*panel says hi*' >/dev/null
is "#3218: Send now while Claude asks something puts the text in with no Enter, and a buffer keeps it" \
    "1-0|panel says hi" "$(pn_texts)|$("$TMUX_REAL" -L "$PN" show-buffer -b "$(pn_unsent)" 2>/dev/null)"
pn_menu_send "read -rsn1 l; cat $(tq "$PND/menu"); $pn_line"
pn_enter
pn_gone "$PNB"
is "#3198: a menu that opens between the paste and the Enter gets no Enter, and a buffer keeps the text" \
    "0|panel says hi" "$("$TMUX_REAL" -L "$PN" capture-pane -p -t "$PNA" | grep -c 'got:')|$(
        "$TMUX_REAL" -L "$PN" show-buffer -b "$(pn_unsent)" 2>/dev/null)"

# #3229: in copy mode tmux brackets no paste, so a line break is an Enter, and a key goes to the mode. The
# stand-in shows each byte it gets. #3236: so does the pane beside it, to which tmux copies each key.
printf '<text>line one\nline two</text>' > "$PND/reply"
PNC=
for key in Tab BTab; do
    pn_menu_send "printf '\\033[?2004h'; stty raw -echo; cat -v; :"
    PNS=$("$TMUX_REAL" -L "$PN" split-window -d -P -F '#{pane_id}' -t "$PNA" 'stty raw -echo; echo beside; cat -v')
    until_cap "$PN" "$PNS" '*beside*' >/dev/null
    "$TMUX_REAL" -L "$PN" set-option -w -t "$PNA" synchronize-panes on
    "$TMUX_REAL" -L "$PN" copy-mode -t "$PNA"
    [ "$key" = Tab ] || "$TMUX_REAL" -L "$PN" send-keys -t "$PNB" "$key"
    pn_enter
    pn_gone "$PNB" || PNC="$PNC the panel stays"
    PNC="$PNC|$(until_cap "$PN" "$PNA" '*line two*' >/dev/null; "$TMUX_REAL" -L "$PN" capture-pane -p -t "$PNA" | grep -F line) $("$TMUX_REAL" -L "$PN" capture-pane -p -t "$PNS" | grep .)"
done
is "#3229: two lines for a pane in copy mode come as one paste, with one Enter for Send now and none for Put in pane, and nothing reaches a synchronized pane" \
    '|^[[200~line one^Mline two^[[201~^M beside|^[[200~line one^Mline two^[[201~ beside' "$PNC"

printf '<text>ab\033[31mcd\007ef</text>' > "$PND/reply"
pn_go 'exec cat' 'colour' || bad "the panel reaches its result view (colour)" "Put in pane" "$(pn_cap)"
pn_enter
pn_gone "$PNB"
until_cap "$PN" "$PNA" '*cdef*'
# An ESC that got through would echo as ^[ and the BEL would vanish silently.
is "control characters never reach the pane" "ab[31mcdef" \
   "$("$TMUX_REAL" -L "$PN" capture-pane -p -t "$PNA" | grep -F cdef)"

# The answer is held while you read it, and the pane can move on meanwhile.
printf '<text>panel says hi</text>' > "$PND/reply"
pn_go "sh -c 'cat; exec sleep 300'" 'say hi' ||
    bad "the panel reaches its result view (pane moves on)" "Put in pane" "$(pn_cap)"
"$TMUX_REAL" -L "$PN" send-keys -t "$PNA" C-d
for i in $(seq 1 "$POLLS"); do
    [ "$("$TMUX_REAL" -L "$PN" display -p -t "$PNA" '#{pane_current_command}')" = sleep ] && break
    sleep 0.1
done
pn_refuse >/dev/null
is "a pane that stopped running what was captured gets nothing" "0" \
    "$(pn_count "$PNA" 'panel says hi')"
"$TMUX_REAL" -L "$PN" kill-server >/dev/null 2>&1

# The wrapper's grammar, with a stub binary and a tmux that only records.
mkdir -p "$PND/p/scripts" "$PND/p/bin" "$PND/rec"
cp "$DIR/scripts/cockpit-panel" "$PND/p/scripts/"
cp -r "$DIR/scripts/lib" "$PND/p/scripts/"
# `display -p` answers what the pane runs now, from a file the case sets.
cat > "$PND/rec/tmux" <<PNREC
#!/bin/sh
. "\$TMUX_STUB_FLAGS"
[ "\$1" = display ] && { cat "$PND/now"; exit 0; }
# the reads of the server's pid and of its panes (#3008) are not actions either
case "\$*" in
    'display-message -p #{pid}'*) printf '5\037005\n'; exit 0 ;;
    'list-panes -a -F #{pane_id}'*'#{pid}'*) exit 0 ;;
esac
# #365 child 5: the basket option's value, as the case set it in bopt
[ "\$1" = show-options ] && { cat "$PND/bopt" 2>/dev/null; exit 0; }
# the @cockpit_icons read (#293) is not an action: unset, unrecorded
[ "\$*" = "show-option -gqv @cockpit_icons" ] && exit 0
# nor the @cockpit_panel_effort read (#623)
[ "\$*" = "show-option -gqv @cockpit_panel_effort" ] && exit 0
# nor the panel key's two reads (#1121): its record, and the binding noted cockpit: panel
[ "\$*" = "show-option -gqv @cockpit_panel_bound" ] && exit 0
[ "\$*" = "list-keys -T prefix -F #{?#{==:#{key_note},cockpit: panel},#{key_string},}" ] && exit 0
# capture-pane counts its calls; "still" mode answers the same screen each time.
if [ "\$1" = capture-pane ]; then
    echo x >> "$PND/caps"
    [ -e "$PND/still" ] && { echo same; exit 0; }
    wc -l < "$PND/caps"; exit 0
fi
printf '%s\n' "\$*" >> "$PND/pargv"
# With $PND/fail-<cmd> present that command fails the way a gone server does.
[ -e "$PND/fail-\$1" ] && { echo "boom \$1" >&2; exit 1; }
[ "\$1" = load-buffer ] && { cat; echo; } >> "$PND/pargv"
exit 0
PNREC
cat > "$PND/p/bin/cockpit-tui" <<PNSTUB
#!/bin/sh
[ "\$1" = --version ] && { echo "cockpit-tui 9.9.9"; exit 0; }
# #2875: no claude its hooks named, so the panel keeps its checks of the command and the folder
[ "\$1" != panel-claude ] || exit 0
# #3428: the server's part of a kept file's name, and no note
[ "\$1" != panel-kept ] || { printf '7:7\n\n'; exit 0; }
# label (#1407): a fixed lbl<N>, the pane the wrapper asked about
[ "\$1" = label ] && { printf 'lbl%s\n' "\${2#%}"; exit 0; }
# workdir (#2467): the block's folder, without a tmux read, since the tmux here only records
[ "\$1" != workdir ] || { printf '%s\n' $(tq "$PND/p"); exit 0; }
cat "$PND/line" > "\$COCKPIT_ACTION"
[ -e "$PND/text" ] && cat "$PND/text" > "\$COCKPIT_ACTION.text"
cat "$PND/cmd" > "\$COCKPIT_ACTION.cmd"
exit 0
PNSTUB
chmod +x "$PND/rec/tmux" "$PND/p/bin/cockpit-tui"
# <action-line> <text> [notext] -> every tmux argv the wrapper produced
# The wrapper makes its resume file under TMPDIR. Here that is the block's folder, whose
# name holds a blank, so the rows that cut the file's path out of the binary's argv meet
# a path with a blank in every run (#990, C2c).
pact() {
    : > "$PND/pargv"; printf '%s\n' "$1" > "$PND/line"; printf '%s' "$2" > "$PND/text"
    [ "${3:-}" = notext ] && rm -f "$PND/text"
    printf '%s\n' "${4:-zsh}" > "$PND/cmd"; printf '%s\n' "${5:-zsh}" > "$PND/now"
    TMPDIR="$PND" PATH="$PND/rec:$PATH" COCKPIT_LOG="$PND/tui.log" \
        COCKPIT_TUI_BIN="$PND/p/bin/cockpit-tui" \
        "$PND/p/scripts/cockpit-panel" -p %5 -c cl </dev/null >/dev/null 2>&1
    tr '\n' ';' < "$PND/pargv" | sed "s/cockpit-panel-[0-9]*/B/g"
}
is "a line for another pane than the one opened on pastes nothing" "" "$(pact 'paste %9' hi)"
fi

echo "== cockpit-panel: a closed panel keeps its draft and the next run on the pane brings it back (#278) =="
# The wrapper in a window stands in for the popup prefix f opens: the window
# closing is the popup closing, and a second run on the same pane is prefix f again. Only the
# rows the draft needs stay: ^C keeps it, the next run brings it back, and a panel killed from
# outside keeps it too (#2900).
if need_tmux "cockpit-panel hide and resume"; then :; else
# As the insert block's: a blank in the folder's own name (#990, C2c).
PH="cockpit-ph-$$"; SOCKS="$SOCKS $PH"; PHD="$(mktmpd)/p h"
mkdir -p "$PHD/bin" "$PHD/state"
# Never asked: nothing in this block sends a request.
printf '#!/bin/sh\ncat >/dev/null\necho "<text>NEVER CALLED</text>"\n' > "$PHD/bin/claude"
chmod +x "$PHD/bin/claude"
"$TMUX_REAL" -L "$PH" -f /dev/null new-session -d -s t -x 120 -y 40 'exec sleep 300' >/dev/null 2>&1
# #2116: the plugin's shared formats, the real file, without the bar: an agent's label reads
# its name off them.
"$TMUX_REAL" -L "$PH" set -g @cockpit_statusbar off \; \
    source-file "$DIR/scripts/lib/statusbar.conf" >/dev/null 2>&1
PHENV="env -u COCKPIT_CLAUDE $(tq "PATH=$PHD/bin:$SHIM:/usr/bin:/bin")"
PHENV="$PHENV XDG_STATE_HOME=$(tq "$PHD/state") XDG_CACHE_HOME=$(tq "$PHD")"
PHENV="$PHENV XDG_CONFIG_HOME=$(tq "$PHD") COCKPIT_LOG=$(tq "$PHD/tui.log")"
ph_open() {                   # <target>  -> PHB, the panel's pane, once it has drawn
    PHB=$("$TMUX_REAL" -L "$PH" new-window -d -P -F '#{pane_id}' -t t: \
        "$PHENV $(tq "$DIR/scripts/cockpit-panel") -p $1 -c ph-client")
    until_cap "$PH" "$PHB" '* esc *'
}
ph_gone() {                   # <pane>
    until_out '' sh -c "'$TMUX_REAL' -L '$PH' list-panes -a -F '#{pane_id}' | grep -x '$1'"
}
ph_cap() { "$TMUX_REAL" -L "$PH" capture-pane -p -t "$PHB" 2>/dev/null; }
PHA=$("$TMUX_REAL" -L "$PH" new-window -d -P -F '#{pane_id}' -t t: 'exec cat')
PHF="$PHD/state/tmux-cockpit/panel/$("$TMUX_REAL" -L "$PH" display -p '#{pid}:#{start_time}')-${PHA#%}.kept"
ph_open "$PHA"
until_cap "$PH" "$PHB" '*type what you want*' || bad "the panel opens on its box" "type what you want" "$(ph_cap)"
"$TMUX_REAL" -L "$PH" send-keys -t "$PHB" -l 'keep this draft'
until_cap "$PH" "$PHB" '*keep this draft*'
"$TMUX_REAL" -L "$PH" send-keys -t "$PHB" C-c
if ph_gone "$PHB"; then ok "^C closes the panel"; else
    bad "^C closes the panel" "the window gone" "$(ph_cap)"
fi
until_out '?*' ls -- "$PHF" >/dev/null
ph_open "$PHA"
if until_cap "$PH" "$PHB" '*back where you left it*keep this draft*'; then
    ok "the next run on the pane brings the draft back, in Compose"
else
    bad "the next run on the pane brings the draft back, in Compose" \
        "back where you left it ... keep this draft" "$(ph_cap)"
fi
is "the run that holds the words keeps the file, which it writes as it goes (#3428)" "there" "$([ -e "$PHF" ] && echo there)"
# #2900: the popup killed from outside, the draft it shows is kept, and the next run brings it back
"$TMUX_REAL" -L "$PH" kill-pane -t "$PHB"
ph_gone "$PHB"
until_out '?*' ls -- "$PHF" >/dev/null
ph_open "$PHA"
if until_cap "$PH" "$PHB" '*back where you left it*keep this draft*'; then
    ok "#2900: a panel killed from outside keeps its draft, and the next run brings it back"
else
    bad "#2900: a panel killed from outside keeps its draft, and the next run brings it back" \
        "back where you left it ... keep this draft" "$(ph_cap)"
fi
# #3428: the panel saves while you type, so its program killed with no chance to write loses nothing
"$TMUX_REAL" -L "$PH" send-keys -t "$PHB" -l ' and more'
until_out y sh -c "grep -aq 'and more' '$PHF' && echo y" >/dev/null
pkill -9 -P "$("$TMUX_REAL" -L "$PH" display -p -t "$PHB" '#{pane_pid}')" cockpit-tui
ph_gone "$PHB"
ph_open "$PHA"
if until_cap "$PH" "$PHB" '*back where you left it*keep this draft and more*'; then
    ok "#3428: words typed into a panel whose program is killed with -9 are there at the next run"
else
    bad "#3428: words typed into a panel whose program is killed with -9 are there at the next run" \
        "back where you left it ... keep this draft and more" "$(ph_cap)"
fi
"$TMUX_REAL" -L "$PH" kill-pane -t "$PHB"
ph_gone "$PHB"
# #3062: what prefix f runs. The panel is a floating pane in its pane's window, one per pane, keys
# act on the pane it is for, and closing it leaves that pane.
"$TMUX_REAL" -L "$PH" set-environment -g XDG_STATE_HOME "$PHD/state" \; \
    set-environment -g COCKPIT_LOG "$PHD/tui.log"
ph_new() {
    "$TMUX_REAL" -L "$PH" run-shell \
        "$PHENV $(tq "$DIR/scripts/cockpit-panel") --open -p $1 -c ph-client >/dev/null 2>&1"
}
ph_new "$PHA"; ph_new "$PHA"
ph_new "$("$TMUX_REAL" -L "$PH" list-panes -a -f '#{@cockpit_for}' -F '#{pane_id}')"
is "#3062: two presses open one panel, floating over its pane, keys act on that pane, and none opens on a panel" "$PHA 1 $PHA" \
    "$("$TMUX_REAL" -L "$PH" list-panes -a -f '#{@cockpit_for}' \
        -F '#{@cockpit_for} #{pane_floating_flag} #{E:@cockpit_at}')"
PHB=$("$TMUX_REAL" -L "$PH" list-panes -t "$PHA" -f '#{pane_active}' -F '#{pane_id}')
# it holds the draft and has deleted the file, so a file there after this is the one it wrote as it closed
until_cap "$PH" "$PHB" '*keep this draft*'
"$TMUX_REAL" -L "$PH" kill-pane -t "$PHB"
is "#3062: a close of the pane in front ends the panel, not the pane it is for" "$PHA" \
    "$("$TMUX_REAL" -L "$PH" list-panes -t "$PHA" -F '#{pane_id}')"
# #3082: the pane closes after its panel, so no panel can bring the draft back
until_out '?*' ls -- "$PHF" >/dev/null
PHB=$("$TMUX_REAL" -L "$PH" new-window -d -P -F '#{pane_id}' -t t: 'exec cat')
"$TMUX_REAL" -L "$PH" kill-pane -t "$PHA"
ph_open "$PHB"
until_cap "$PH" "$PHB" '*in tmux buffer cockpit-unsent-*'
is "#3082: the draft kept for a pane that is gone goes to a tmux buffer, and no file is left" "keep this draft and more" \
    "$("$TMUX_REAL" -L "$PH" list-buffers -F '#{buffer_name}' | grep '^cockpit-unsent-' |
        xargs -r -n1 "$TMUX_REAL" -L "$PH" show-buffer -b)$(ls -- "${PHF%/*}")"
unset -f ph_open ph_new ph_gone ph_cap
"$TMUX_REAL" -L "$PH" kill-server >/dev/null 2>&1
fi

echo "== accounts switch restarts a pane's claude under the next open account (#1725) =="
# `cockpit-tui accounts switch %N` respawns pane %N with claude under the first account of
# @cockpit_pool, in its order, that is open and is not the pane's own. Each pane is a fake claude
# in a folder holding a space, a quote and a #: one done on main, as its hooks would mark it, and
# one running a turn. The pool is main 2 3, and 2's 5h window is full: closed. The running pane is
# refused and keeps its process. The done pane then runs the stub claude, by full path through
# COCKPIT_CLAUDE, in the same pane, under .claude-3, in its folder, resuming its session, as
# .claude-3 shares its projects folder (#2902), and without the login variable tmux's environment
# holds. The stub then waits, so the pane stays to be counted. The stub's first act, as the new
# claude's first hook would, sets @panestate and names its process. Asked `auth status` before a restart
# (#2696), the stub says logged in.
if need_tmux "accounts switch"; then :; else
ASW="cockpit-asw-$$"; SOCKS="$SOCKS $ASW"
aswd=$(cd -P "$(mktmpd)" && pwd); aswh="$aswd/h"; aswf="$aswd/a b'c #d"
mkdir -p "$aswf" "$aswh/.claude" "$aswh/.claude-2" "$aswh/.claude-3"
(umask 077; mkdir -p "$aswd/state/tmux-cockpit/accounts")
printf '%s\n' '#!/bin/sh' '[ "$*" != "auth status" ] || exit 0' 'k=${ANTHROPIC_API_KEY-none}' \
    '[ "$1" != --version ] || { echo 2.1.358; exit 0; }' \
    '[ "$1 $2" != "-p /usage" ] || { cat "${0%/*}/usage${CLAUDE_CONFIG_DIR##*-}"; exit 0; }' \
    '"$ASWTMUX" set-option -p -t "$TMUX_PANE" @panestate running' \
    '"$ASWTMUX" set-option -p -t "$TMUX_PANE" @cockpit_claude_pid "$$:$(cut -d" " -f22 "/proc/$$/stat")"' \
    'printf "%s\n" "${ANTHROPIC_CONFIG_DIR-unset}" > "$ASWOUT.pcd"' \
    'printf "%s|%s|%s|%s\n" "$CLAUDE_CONFIG_DIR" "$(pwd -P)" "$*" "$k" > "$ASWOUT"' \
    'exec tail --pid="$ASWPID" -f "$SUITE_IDLE"' > "$aswd/zzclaude"
chmod +x "$aswd/zzclaude"
printf '%s_100_%s_-_-\n' "$(( $(date +%s) / 60 * 60 ))" "$(( $(date +%s) + 3600 ))" \
    > "$aswd/state/tmux-cockpit/accounts/2"
# a resume keeps the flags of the pane's claude, and it cannot read tail's of SUITE_PANE (#2902)
ln -s "$(command -v python3)" "$aswd/claude"
aswpane="exec -a claude $(tq "$aswd/claude") -c 'import time; time.sleep(14400)'"
# <session> [config dir]: a claude whose SessionEnd comes 1 s after a switch ended it, by the real
# agent-state, and then a mark of its account mod, whose exit goes to out.end (#3070)
cat > "$aswd/late.sh" <<ASWLATE
export COCKPIT_TUI_BIN=$(tq "$COCKPIT_TUI_BIN")
[ -z "\$2" ] || export CLAUDE_CONFIG_DIR="\$2"
late() {
    sleep 1
    printf '{"hook_event_name":"SessionEnd","session_id":"%s","reason":"other"}' "\$1" |
        CLAUDE_PID=\$\$ $(tq "$DIR/scripts/agent-state") sub-end
    $(tq "$DIR/scripts/agent-state") account-mod "\$TMUX_PANE" on 2 2>/dev/null
    echo \$? > $(tq "$aswd/out.end")
    exit
}
trap 'late "\$1"' HUP
while :; do sleep 0.1; done
ASWLATE
mkdir -p "$aswd/late"; cp /bin/bash "$aswd/late/claude"
aswlate="$(tq "$aswd/late/claude") $(tq "$aswd/late.sh")"
aswsid=3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5e
# The folder reaches each pane's shell in the server's environment, never in its command string.
ASWF="$aswf" SUITE_IDLE="$SUITE_IDLE" fresh_server -L "$ASW" -f /dev/null -- -d -s t -x 120 \
    -y 30 -c "$aswd" "cd \"\$ASWF\" && exec $aswlate $aswsid"
aswp=$("$TMUX_REAL" -L "$ASW" display -p -t t: '#{pane_id}' 2>/dev/null)
until_out claude "$TMUX_REAL" -L "$ASW" display-message -p -t "$aswp" '#{pane_current_command}' >/dev/null
aswr=$("$TMUX_REAL" -L "$ASW" new-window -d -P -F '#{pane_id}' -t t: -c "$aswd" \
    "cd \"\$ASWF\" && $SUITE_PANE" 2>/dev/null)
# #2116: an agent's name is the plugin's format, which the board reads: the shared formats, the
# real file, without the bar.
"$TMUX_REAL" -L "$ASW" set -g @cockpit_statusbar off \; \
    source-file "$DIR/scripts/lib/statusbar.conf" >/dev/null 2>&1
# The agent list is `|claude|` here. cockpit.tmux sets a longer one, and this names the one
# command these panes run: with none the switch cannot tell whether a claude runs on 3, and says
# so (#2056).
# the accounts share one projects folder, which holds the done pane's session
mkdir -p "$aswh/.claude/projects/-w"; echo '{}' > "$aswh/.claude/projects/-w/$aswsid.jsonl"
ln -s ../.claude/projects "$aswh/.claude-2/projects"; ln -s ../.claude/projects "$aswh/.claude-3/projects"
"$TMUX_REAL" -L "$ASW" set -p -t "$aswp" @panestate done \; \
    set -p -t "$aswp" @cockpit_session "$aswsid" \; \
    set -p -t "$aswp" @cockpit_cfg "$aswh/.claude" \; \
    set -p -t "$aswp" @cockpit_resume_dir "$aswf" \; \
    set -p -t "$aswr" @panestate running \; set -g @cockpit_pool "main 2 3" \; \
    set -g @cockpit_agents_glob '|claude|' \; \
    set-environment -g ASWOUT "$aswd/out" \; set-environment -g ASWPID "$$" \; \
    set-environment -g ASWTMUX "$TMUX_REAL" \; \
    set-environment -g ANTHROPIC_CONFIG_DIR "$aswd/profile" \; \
    set-environment -g ANTHROPIC_API_KEY not-a-token >/dev/null 2>&1
# <0|1>: the hooks and the draft mark name the done pane's own claude, as its hooks and the mod do
asw_own() {
    local p
    p=$("$TMUX_REAL" -L "$ASW" display -p -t "$aswp" '#{pane_pid}' 2>/dev/null)
    p=$p:$(cut -d' ' -f22 "/proc/$p/stat" 2>/dev/null)
    "$TMUX_REAL" -L "$ASW" set -p -t "$aswp" @cockpit_claude_pid "$p" \; \
        set -p -t "$aswp" @cockpit_draft "$1 $p" >/dev/null 2>&1
}
asw_own 0
asw_run() {
    HOME="$aswh" XDG_STATE_HOME="$aswd/state" COCKPIT_CLAUDE="$aswd/zzclaude" \
        TMUX="$SOCKDIR/$ASW,0,0" "$COCKPIT_TUI_BIN" accounts switch "$@" 2>&1
}
aswwhy="cockpit-tui: accounts: $aswr is running a turn:"
is "accounts switch leaves a pane that is running a turn (#1725)" \
    "$aswwhy switch it once it is done
$aswr is working. Change its account when it is done" "$(asw_run "$aswr")"
# #1817: the done pane's claude has not loaded the account mod, so the switch restarts it, and its
# last line says so.
is "a pane whose claude has not loaded the account mod restarts, and stderr says why (#1817)" \
    "cockpit: checking the login of 3 (up to 10 s)
cockpit-tui: accounts: $aswp restarts under 3, not through the account mod: its claude has not loaded the account mod; it resumed session 3f2a9c0d" \
    "$(asw_run "$aswp")"
until_file "$aswd/out" '?*'
until_file "$aswd/out.end" '?*'
# the stub writes no @cockpit_cfg, as an account with no cockpit hooks: the switch's own call names
# it, and the late SessionEnd of the claude on main leaves that name
is "the switch resumes the pane's session under 3, in its folder, with no login variable, and the pane names 3 (#1725, #2902)" \
    "$aswh/.claude-3|$aswf|--resume $aswsid|none|$aswh/.claude-3" \
    "$(cat "$aswd/out" 2>/dev/null)|$("$TMUX_REAL" -L "$ASW" show -pqv -t "$aswp" @cockpit_cfg)"
is "the switched pane keeps its id, and no pane is added (#1725)" "$aswp $aswr" \
    "$("$TMUX_REAL" -L "$ASW" list-panes -a -F '#{pane_id}' 2>/dev/null | paste -sd' ')"
# #3070: that late claude under 2, and a new session under main that runs no hook of cockpit's. What
# the switch and the new claude wrote on the pane stays: the state the stub sets, and no config dir
# of 2's. The old claude's account mod then marks a bill, which exits 3 and leaves no mark.
rm -f "$aswd/out.end"
aswl=$("$TMUX_REAL" -L "$ASW" new-window -d -P -F '#{pane_id}' -t t: -c "$aswd" \
    "exec $aswlate 3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5f $(tq "$aswh/.claude-2")" 2>/dev/null)
until_out claude "$TMUX_REAL" -L "$ASW" display-message -p -t "$aswl" '#{pane_current_command}' >/dev/null
"$TMUX_REAL" -L "$ASW" set -p -t "$aswl" @panestate done \; set -p -t "$aswl" @cockpit_cfg "$aswh/.claude-2" \; \
    set -p -t "$aswl" @cockpit_session 3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5f >/dev/null 2>&1
aswhold=$aswp aswp=$aswl; asw_own 0; aswp=$aswhold
rm -f "$aswd/out"; asw_run "$aswl" --yes=conversation >/dev/null
until_file "$aswd/out" '?*'
until_file "$aswd/out.end" '?*'
is "#3070: a late SessionEnd of the claude a switch ended leaves the new claude's pane" "3|running|||" \
    "$(cat "$aswd/out.end" 2>/dev/null)|$("$TMUX_REAL" -L "$ASW" display -p -t "$aswl" '#{@panestate}|#{@cockpit_cfg}|#{@cockpit_session}|#{@cockpit_bill_said}' 2>/dev/null)"
"$TMUX_REAL" -L "$ASW" kill-pane -t "$aswl" >/dev/null 2>&1
printf '%s_100_%s_-_-\n' "$(( $(date +%s) / 60 * 60 ))" "$(( $(date +%s) + 3600 ))" \
    > "$aswd/state/tmux-cockpit/accounts/3"
"$TMUX_REAL" -L "$ASW" respawn-pane -k -t "$aswp" -c "$aswd" "cd \"\$ASWF\" && $aswpane" \; \
    set -p -t "$aswp" @panestate done \; set -p -t "$aswp" @cockpit_bill 3 \; \
    set -p -t "$aswp" @cockpit_cfg "$aswh/.claude-3" \; \
    set -p -t "$aswp" @cockpit_bill_mod loaded \; \
    set -p -t "$aswp" @cockpit_bill_said 'refused 3 it was answered 401' \; \
    set -p -t "$aswp" @cockpit_title 'a#[reverse]b' \; set -g @cockpit_switch auto \; \
    set -g display-time 0 >/dev/null 2>&1
until_out claude "$TMUX_REAL" -L "$ASW" display-message -p -t "$aswp" '#{pane_current_command}' \
    >/dev/null
# #2673: auto mode restarts a pane only while its draft mark, which the account mod writes, reads
# 0 for the claude the pane runs, its @cockpit_claude_pid, and its turn is over, all read in the
# restart's own tmux call. The pane is the done claude on 3 as above, its mark 1 (a prompt being
# typed), unset (a claude without the mod's mark), 0 for another claude (one the pane no longer
# runs), or 0 with a tmux on COCKPIT_TMUX that writes ASW_FO as ASW_FV right before the call that
# would restart it: a mark of 1, as a key pressed after a check made before that call, or a
# @panestate running, as a prompt sent then. Each pane keeps its process, and the log's last line
# says why.
# <mark|->: the pane done on 3 with that mark, or none for -, its claude 0:7, which runs
# nowhere, as no process has pid 0. For `<0|1> own` both name the pane's own claude.
asw_mark() {
    "$TMUX_REAL" -L "$ASW" respawn-pane -k -t "$aswp" -c "$aswd" "cd \"\$ASWF\" || exit; $aswpane" \; \
        set -p -t "$aswp" @panestate done \; set -p -t "$aswp" @cockpit_bill 3 \; \
        set -p -t "$aswp" @cockpit_claude_pid 0:7 \; \
        set -p -t "$aswp" @cockpit_bill_mod loaded \; \
        set -p -t "$aswp" @cockpit_bill_said 'refused 3 it was answered 401' >/dev/null 2>&1
    if [ "$1" = - ]; then "$TMUX_REAL" -L "$ASW" set -pu -t "$aswp" @cockpit_draft >/dev/null 2>&1
    else "$TMUX_REAL" -L "$ASW" set -p -t "$aswp" @cockpit_draft "$1" >/dev/null 2>&1; fi
    until_out claude "$TMUX_REAL" -L "$ASW" display-message -p -t "$aswp" '#{pane_current_command}' \
        >/dev/null
    case $1 in *' own') asw_own "${1% own}" ;; esac
}
# kept| when the pane runs the process whose pid is $1, else restarted|
asw_kept() {
    if [ "$("$TMUX_REAL" -L "$ASW" display -p -t "$aswp" '#{pane_pid}' 2>/dev/null)" = "$1" ]; then
        printf 'kept|'
    else
        printf 'restarted|'
    fi
}
# <mark|-> [option value]: the pane as asw_mark makes it, then accounts auto on it, through
# flip-tmux writing that option as that value when given: its pid kept or not, then the log's
# last line after its time
asw_draft() {
    asw_mark "$1"
    asw_auto "${@:2}"
}
# [option value]: asw_draft on the pane as it is, with no new process
asw_auto() {
    local was
    was=$("$TMUX_REAL" -L "$ASW" display -p -t "$aswp" '#{pane_pid}' 2>/dev/null)
    env HOME="$aswh" XDG_STATE_HOME="$aswd/state" COCKPIT_CLAUDE="$aswd/zzclaude" COCKPIT_LOG="$aswd/log" \
        ${1:+COCKPIT_TMUX="$aswd/flip-tmux" ASW_FO="$1" ASW_FV="$2"} TMUX="$SOCKDIR/$ASW,0,0" \
        "$COCKPIT_TUI_BIN" accounts auto "$aswp" \
        >/dev/null 2>&1
    asw_kept "$was"
    tail -n 1 "$aswd/log" 2>/dev/null | cut -d' ' -f2- | sed 's/stays, 3 closed [^:]*:/stays, 3 closed <d>:/'
}
aswrule="; auto mode restarts no pane that may hold unsent or queued text, and m restarts it by hand"
aswleft="accounts auto $aswp: stays, 3 closed <d>: $aswp was not restarted under main:"
is "#2673: auto mode restarts no pane whose draft mark reads 1, and logs that it holds text" \
    "kept|$aswleft it holds unsent or queued text$aswrule" \
    "$(asw_draft '1 own')"
# #2838: a turn that fails lists no background work, so auto mode restarts nothing after one, though
# the box is empty, and the board names m by the spent mark.
asw_mark '0 own'
"$TMUX_REAL" -L "$ASW" set -p -t "$aswp" @panestate error \; set -pu -t "$aswp" @cockpit_spent >/dev/null 2>&1
is "#2838: auto mode restarts no claude whose turn ended in an error, and marks the pane spent" \
    "kept|$aswleft its turn ended in an error, so background work may still run; auto mode restarts no pane after an error, and m restarts it by hand|1" \
    "$(asw_auto)|$("$TMUX_REAL" -L "$ASW" display -p -t "$aswp" '#{?@cockpit_spent,1,0}' 2>/dev/null)"
# The hold left auto mode's spent mark on the pane. The hand switch below starts from a pane
# with none.
"$TMUX_REAL" -L "$ASW" set -pu -t "$aswp" @cockpit_spent >/dev/null 2>&1
# #2673: m asks when a restart could lose unsent or queued text, and so does accounts switch by hand. On a
# mark of 1 it restarts nothing and says how to restart anyway, before it asks claude for a login.
# With --yes it restarts. A mark that turns 1 before the restart's own tmux call leaves the pane.
# <mark> [option value] [--yes...] [- | cut]: the pane as asw_mark makes it, with no @panestate for
# -, or a turn Esc cut for cut (@panestate running and a transcript whose newest row is the
# interrupt), each with a session id, then accounts switch on it by hand, through flip-tmux writing
# that option as that value when given: its pid kept or not, the exit, and what it said, its lines
# joined by |
asw_hand() {
    local was out rc
    asw_mark "$1"
    case ${5:-} in
        -) "$TMUX_REAL" -L "$ASW" set -pu -t "$aswp" @panestate \; \
            set -p -t "$aswp" @cockpit_session "$aswsid" >/dev/null 2>&1 ;;
        cut) "$TMUX_REAL" -L "$ASW" set -p -t "$aswp" @panestate running \; \
            set -p -t "$aswp" @cockpit_session "$aswsid" \; \
            set -p -t "$aswp" @cockpit_transcript "$aswcut" >/dev/null 2>&1 ;;
    esac
    was=$("$TMUX_REAL" -L "$ASW" display -p -t "$aswp" '#{pane_pid}' 2>/dev/null)
    out=$(env HOME="$aswh" XDG_STATE_HOME="$aswd/state" COCKPIT_CLAUDE="$aswd/zzclaude" \
        ${2:+COCKPIT_TMUX="$aswd/flip-tmux" ASW_FO="$2" ASW_FV="$3"} TMUX="$SOCKDIR/$ASW,0,0" \
        "$COCKPIT_TUI_BIN" accounts switch "$aswp" ${4:+"$4"} 2>&1)
    rc=$?
    asw_kept "$was"
    printf 'rc=%s|%s' "$rc" "$(printf '%s\n' "$out" | paste -sd'|')"
}
aswcut="$aswh/.claude/projects/-w/s1.jsonl"
is "#2673: a hand switch restarts no pane whose draft mark reads 1 and says how to restart it anyway" \
    "kept|rc=1|cockpit-tui: accounts: $aswp was not restarted: it holds unsent or queued text, and a restart loses any such text: pass --yes=text to restart it anyway|$aswp would lose something. Press the key again to see what, then decide" \
    "$(asw_hand '1 own')"
# #2902: 3 has a copy of its own, the same byte for byte: a resume from main's would make two
# versions, so a hand switch asks for a yes to a new session, and auto mode leaves the pane.
rm "$aswh/.claude-3/projects"; cp -r "$aswh/.claude/projects" "$aswh/.claude-3/projects"
aswlost="a restart would lose its conversation, as main keeps its conversations in a folder of its own"
is "#2902: a hand switch that would lose the conversation asks first" \
    "kept|rc=1|cockpit-tui: accounts: $aswp was not restarted: $aswlost: pass --yes=conversation to restart it anyway|$aswp would lose something. Press the key again to see what, then decide" \
    "$(asw_hand '0 own')"
is "#2902: auto mode leaves a pane whose conversation a restart would lose, and logs why" \
    "kept|$aswleft $aswlost" "$(asw_auto)"
rm -r "$aswh/.claude-3/projects"; ln -s ../.claude/projects "$aswh/.claude-3/projects"
# #2986: m's question is open while the pane is restarted elsewhere, and then answered y: the board
# hands over the claude of its question, whose pane process was 1
asw_mark '1 own'
aswn=$("$TMUX_REAL" -L "$ASW" display -p -t "$aswp" '#{pane_pid}' 2>/dev/null)
aswo=$(HOME="$aswh" XDG_STATE_HOME="$aswd/state" COCKPIT_CLAUDE="$aswd/zzclaude" \
    TMUX="$SOCKDIR/$ASW,0,0" "$COCKPIT_TUI_BIN" accounts switch "$aswp" --seen '3:1//' --yes 2>&1 >/dev/null)
is "#2986: a yes to m's question leaves a claude that came after the question" \
    "kept|cockpit-tui: accounts: $aswp runs another claude than when it was read: nothing changed
$aswp changed meanwhile, so nothing was done. Look, then try again" \
    "$(asw_kept "$aswn")$aswo"
# #2983: a 0 of a claude killed in the same shell, which @cockpit_claude_pid still names, as no
# SessionEnd ran. 0:7 is no process of the pane, whose own claude never wrote a mark.
is "#2983: a hand switch does not take the empty box of a killed claude for that of the one in front" \
    "kept|rc=1|cockpit-tui: accounts: the board names no account for $aswp, so the switch cannot tell which one it leaves|account not changed, the account of $aswp isn't known. Send it a prompt first" \
    "$(asw_hand '0 0:7')"
# #2952: the reading that closes account 3 comes once, and tmux can lose the start of the switch it
# asks for with no error, as a format cut to "" runs an empty command. The stub loses the first
# run-shell so: takes it, exits 0 and starts nothing. The pane idle on 3 is still restarted, by one
# run, and no edge is left.
printf '%s\n' '#!/bin/sh' "[ ! -e $(tq "$aswd/cut") ] || { rm $(tq "$aswd/cut"); $(tq "$TMUX_REAL") -L $ASW \"\$@\"; kill -9 \$PPID; exit; }" \
    "for a; do [ \"\$a\" != run-shell ] || [ -e $(tq "$aswd/lost") ] || { : > $(tq "$aswd/lost"); exit 0; }; done" \
    "exec $(tq "$TMUX_REAL") -L $ASW \"\$@\"" > "$aswd/lose-tmux"
printf '%s\n' '#!/bin/sh' "echo start >> $(tq "$aswd/starts")" \
    "export HOME=$(tq "$aswh") XDG_STATE_HOME=$(tq "$aswd/state") COCKPIT_LOG=$(tq "$aswd/log")" \
    "export COCKPIT_CLAUDE=$(tq "$aswd/zzclaude") COCKPIT_TUI_BIN=$(tq "$COCKPIT_TUI_BIN")" \
    "exec $(tq "$DIR/scripts/agent-state") \"\$@\"" > "$aswd/state-cmd"
chmod +x "$aswd/lose-tmux" "$aswd/state-cmd"
asw_mark '0 own'
"$TMUX_REAL" -L "$ASW" set -p -t "$aswp" @cockpit_bill main \; set -pu -t "$aswp" @cockpit_rl_from \; \
    set -p -t "$aswp" @cockpit_cfg "$aswh/.claude-3" \; \
    set -g @cockpit_state_cmd "$(tq "$aswd/state-cmd")" >/dev/null 2>&1
rm -f "$aswd/state/tmux-cockpit/accounts/3"; aswr=$(( $(date +%s) + 3600 ))
aswwas=$("$TMUX_REAL" -L "$ASW" display -p -t "$aswp" '#{pane_pid}' 2>/dev/null)
asw_line() {                  # <time spent on answers> [<session's last digit> [<share>]]: a status line, its limit used up
    feed '{"session_id":"11111111-2222-3333-4444-55555555555'"${2:-1}"'","cost":{"total_api_duration_ms":'"$1"'},"context_window":{"used_percentage":1},"rate_limits":{"five_hour":{"used_percentage":'"${3:-100}"',"resets_at":'"$aswr}}}"$'\n' \
        env HOME="$aswh" XDG_STATE_HOME="$aswd/state" COCKPIT_TMUX="$aswd/lose-tmux" \
            TMUX="$SOCKDIR/$ASW,0,0" TMUX_PANE="$aswp" \
            "$COCKPIT_TUI_BIN" hook --abi "$("$COCKPIT_TUI_BIN" hook --abi)" statusline >/dev/null 2>&1
}
# #3254: limits of answers under a bill to main are not account 3's, nor is the last of them, which
# the payload repeats once the bill is dropped, also after a /clear, whose new session starts its time
# at 0. The next answer's are.
asw_line 1; asw_line 2
"$TMUX_REAL" -L "$ASW" set -pu -t "$aswp" @cockpit_bill \; set -pu -t "$aswp" @cockpit_rl_from >/dev/null 2>&1
asw_line 2; asw_line 0 2
is "#3254: a billed account's limits are not filed under the login, also once the bill is dropped and after a /clear" "none" \
    "$([ -e "$aswd/state/tmux-cockpit/accounts/3" ] && echo filed || echo none)$(
        "$TMUX_REAL" -L "$ASW" show -pqv -t "$aswp" @panestate_rl 2>/dev/null)"
asw_line 3 2
until_file "$aswd/log" '*moved from 3 to main*'
is "#2952: an account's closing switch whose first start tmux loses still restarts the idle pane, once" \
    "lost|restarted|1 start|none kept" \
    "$([ -e "$aswd/lost" ] && echo lost)|$(asw_kept "$aswwas")$(grep -c start "$aswd/starts" 2>/dev/null) start|$(
        ls "$aswd/state/tmux-cockpit/accounts" | grep -F .due || echo none) kept"
# #2955: the same at a turn's end. Account 3 stays closed, and a turn of the pane's claude on 3 ends
# with the Stop hook, whose first run-shell the stub loses.
asw_mark '0 own'
"$TMUX_REAL" -L "$ASW" set -pu -t "$aswp" @cockpit_bill \; \
    set -p -t "$aswp" @cockpit_cfg "$aswh/.claude-3" \; \
    set -p -t "$aswp" @panestate running >/dev/null 2>&1
rm -f "$aswd/lost" "$aswd/starts" "$aswd/log"
aswwas=$("$TMUX_REAL" -L "$ASW" display -p -t "$aswp" '#{pane_pid}' 2>/dev/null)
feed '{"hook_event_name":"Stop","stop_hook_active":false,"background_tasks":[]}'$'\n' \
    env HOME="$aswh" XDG_STATE_HOME="$aswd/state" COCKPIT_TMUX="$aswd/lose-tmux" \
        CLAUDE_CONFIG_DIR="$aswh/.claude-3" TMUX="$SOCKDIR/$ASW,0,0" TMUX_PANE="$aswp" \
        "$COCKPIT_TUI_BIN" hook --abi "$("$COCKPIT_TUI_BIN" hook --abi)" sub-reconcile >/dev/null 2>&1
until_file "$aswd/log" '*moved from 3 to main*'
is "#2955: a turn's end whose first start of auto mode tmux loses still restarts the pane on a closed account, once" \
    "lost|restarted|1 start" \
    "$([ -e "$aswd/lost" ] && echo lost)|$(asw_kept "$aswwas")$(grep -c start "$aswd/starts" 2>/dev/null) start"
# The accounts window asks account 3's claude for its limits. A share 1 under the kept one is that one rounded
# otherwise and counts as read now. One 12 under it is of an old answer: the reading keeps its age. It is the new one
# once the kept one is older than any answer, as after a change of the plan. One it finds used
# up before a status line does still lets the next status line start auto mode.
asw_mark '0 own'
"$TMUX_REAL" -L "$ASW" set -pu -t "$aswp" @cockpit_bill \; set -p -t "$aswp" @panestate done \; \
    set -p -t "$aswp" @cockpit_cfg "$aswh/.claude-3" >/dev/null 2>&1
aswk="$aswd/state/tmux-cockpit/accounts"
asw_pick() {                  # <5-hour share> <weekly share> <what the window shows>: account 3's claude gives the shares
    printf '{"type":"assistant","usage_report":{"rate_limits":{"limits":[{"kind":"session","percent":%s,"resets_at":"%s"},{"kind":"weekly_all","percent":%s,"resets_at":null}]}}}\n' \
        "$1" "$(date -u -d "@$aswr" +%Y-%m-%dT%H:%M:%S.5+00:00)" "$2" > "$aswd/usage3"
    "$TMUX_REAL" -L "$ASW" new-window -d -t t: -n accounts "env HOME=$(tq "$aswh") XDG_STATE_HOME=$(tq "$aswd/state") \
        COCKPIT_LOG=$(tq "$aswd/log") COCKPIT_CLAUDE=$(tq "$aswd/zzclaude") $(tq "$COCKPIT_TUI_BIN") accounts pick" >/dev/null 2>&1
    # the model's file is written last
    until_out '*3.model*' ls "$aswk"
    until_cap "$ASW" t:accounts "$3" && aswsee="$aswsee|shown" || aswsee="$aswsee|unseen"
    "$TMUX_REAL" -L "$ASW" kill-window -t t:accounts >/dev/null 2>&1
}
aswsee=; aswr=$(( $(date +%s) + 3600 )); aswt=$(( $(date +%s) / 60 * 60 - 720 ))
for aswi in 71 60; do
    rm -f "$aswk/"*; echo "${aswt}_72_${aswr}_5_-" > "$aswk/3"
    asw_pick "$aswi" 5 '*account 3*72%*5%*'
    case $(cat "$aswk/3") in "${aswt}_72_${aswr}_5_-") aswsee="$aswsee old" ;; *"_72_${aswr}_5_-") aswsee="$aswsee new" ;; *) aswsee="$aswsee other" ;; esac
done
rm -f "$aswk/"*; echo "$((aswt - 3600))_72_${aswr}_5_-" > "$aswk/3"
asw_pick 60 5 '*account 3*60%*5%*'
# The pane's agent counts where its use goes: for account 2, which its bill names, not for its login account 3.
"$TMUX_REAL" -L "$ASW" set -p -t "$aswp" @cockpit_bill 2 \; set -p -t "$aswp" @cockpit_role Mover >/dev/null 2>&1
"$TMUX_REAL" -L "$ASW" new-window -d -t t: -n accounts "env HOME=$(tq "$aswh") XDG_STATE_HOME=$(tq "$aswd/state") \
    COCKPIT_LOG=$(tq "$aswd/log") COCKPIT_CLAUDE=$(tq "$aswd/zzclaude") $(tq "$COCKPIT_TUI_BIN") accounts pick" >/dev/null 2>&1
until_cap "$ASW" t:accounts '*Accounts*account 3*'
"$TMUX_REAL" -L "$ASW" send-keys -t t:accounts j >/dev/null 2>&1
until_cap "$ASW" t:accounts '*On account 2: Mover*' && aswbill=2 || aswbill=unseen
"$TMUX_REAL" -L "$ASW" send-keys -t t:accounts j >/dev/null 2>&1
until_out '*▎3 account 3*' "$TMUX_REAL" -L "$ASW" capture-pane -p -t t:accounts
case $("$TMUX_REAL" -L "$ASW" capture-pane -p -t t:accounts 2>/dev/null) in *Mover*) aswbill="$aswbill|3 too" ;; *) aswbill="$aswbill|not 3" ;; esac
is "the accounts window names the agents of each account, a billed one where its use goes" "2|not 3" "$aswbill"
"$TMUX_REAL" -L "$ASW" kill-window -t t:accounts \; set -pu -t "$aswp" @cockpit_bill \; set -pu -t "$aswp" @cockpit_role >/dev/null 2>&1
# A status line that is drawn again shows the last answer's share, so the reading keeps its age. The next answer's is kept,
# a lower one too by now: in the same session, after a /clear, and after a restart, which both start the time at 0. A line
# whose run Claude Code ends after its first tmux call is filed by the next one. Another share under the same time is a new
# answer, but not in a session's first line.
asw_aged() {                  # <time> <session's last digit> <share>: that line, drawn an hour later
    sed -i "s/^[0-9]*/$((aswt - 3600))/" "$aswk/3"
    "$TMUX_REAL" -L "$ASW" set -p -t "$aswp" @panestate_rl "$(cat "$aswk/3")" >/dev/null 2>&1
    asw_line "$@"; asw_share
}
asw_share() {
    case $(cat "$aswk/3" 2>&1) in "$((aswt - 3600))_"*) aswage=old ;; *) aswage=new ;; esac
    aswshare="$aswshare $(cut -d_ -f2 "$aswk/3")$aswage"
}
rm -f "$aswk/"*; aswshare=
"$TMUX_REAL" -L "$ASW" set -pu -t "$aswp" @cockpit_rl_from >/dev/null 2>&1
asw_line 0 3 72; asw_line 9 3 72; asw_share; asw_aged 9 3 72; asw_line 12 3 70; asw_share
asw_aged 0 4 80; asw_line 3 4 60; asw_share
asw_aged 0 4 60; asw_line 2 4 61; asw_share
: > "$aswd/cut"; asw_line 5 4 63; asw_share; asw_line 5 4 63; asw_share; asw_line 5 4 64; asw_share
is "a status line is a reading only when it shows a new answer, also after a /clear and a restart" \
    " 72new 72old 70new 70old 60new 60old 61new 61new 63new 64new" "$aswshare"
"$TMUX_REAL" -L "$ASW" set -pu -t "$aswp" @cockpit_rl_from \; set -pu -t "$aswp" @panestate_rl >/dev/null 2>&1
rm -f "$aswd/starts" "$aswd/log" "$aswk/"*
asw_pick 100 0 '*account 3*100%*0%*'
aswwas=$("$TMUX_REAL" -L "$ASW" display -p -t "$aswp" '#{pane_pid}' 2>/dev/null)
asw_line 4 2; asw_line 5 2   # the limits count from the new claude's next answer on
until_file "$aswd/log" '*moved from 3 to main*'
is "the accounts window shows an account's limits by itself, and one it finds used up is still left by auto mode" \
    "|shown new|shown old|shown|shown|restarted|1 start" "$aswsee|$(asw_kept "$aswwas")$(grep -c start "$aswd/starts" 2>/dev/null) start"
# A rename moves the account's folder and each place that names it. It changes nothing while a claude runs on the folder, in
# tmux or not, and one that is killed between two steps is put back by the next start of cockpit.
aswn="$aswd/ren"; aswo="$aswn/.claude-2"; aswk="$aswn/state/tmux-cockpit"
(umask 077; mkdir -p "$aswo/plugins" "$aswo/projects" "$aswk/accounts" "$aswk/layouts" "$aswn/conf/tmux-cockpit/tokens"; echo t > "$aswn/conf/tmux-cockpit/tokens/2"
    echo r > "$aswk/accounts/2"; echo "{\"p\":\"$aswo/x\"}" > "$aswo/plugins/known_marketplaces.json"
    echo "{\"t\":\"asw-secret\",\"c\":\"sh $aswo/x ~/.claude-2/y ${aswo}0\"}" | tee "$aswo/.claude.json" "$aswo/settings.json" > "$aswk/layouts/1795950000000-manual.json"
    echo "$aswo" > "$aswo/projects/talk.jsonl"; echo '{"schema":1,"set":{"@cockpit_pool":"main 2"}}' > "$aswn/conf/tmux-cockpit/settings.json")
cp "$(command -v bash)" "$aswn/claude"   # Ubuntu 26.04's sleep is one program with others, and runs under no other name
printf '%s\n' '#!/bin/sh' "[ ! -d '$aswn/.claude-work' ] || [ ! -e '$aswn/cut' ] || { rm '$aswn/cut'; kill -9 \$PPID; exit; }" \
    "[ -d '$aswn/.claude-work' ] && [ -e '$aswn/mute' ] && { echo 'error connecting' >&2; exit 1; }" "exec $(tq "$TMUX_REAL") \"\$@\"" > "$aswn/tmux"
chmod +x "$aswn/tmux"
"$TMUX_REAL" -L "$ASW" set -g @cockpit_pool 'main 2' \; set-environment -g CLAUDE_CONFIG_DIR "$aswo" \; \
    set-environment -g XDG_CONFIG_HOME "$aswn/conf" >/dev/null 2>&1
asw_ren() {                   # <verb and names>: that verb of accounts, and where all of it is then
    asw_out=$(env -u TMUX_PANE HOME="$aswn" XDG_STATE_HOME="$aswn/state" XDG_CONFIG_HOME="$aswn/conf" COCKPIT_TMUX="$aswn/tmux" \
        TMUX="$SOCKDIR/$ASW,0,0" "$COCKPIT_TUI_BIN" accounts "$@" 2>&1)
    aswat=$(cd "$aswn" && echo .claude-* state/tmux-cockpit/accounts/? state/tmux-cockpit/accounts/wor? conf/tmux-cockpit/tokens/*
        cat .claude-*/plugins/known_marketplaces.json .claude-*/.claude.json .claude-*/settings.json state/tmux-cockpit/layouts/1795950000000-manual.json conf/tmux-cockpit/settings.json .claude-*/projects/talk.jsonl
        "$TMUX_REAL" -L "$ASW" show -gv @cockpit_pool \; show-environment -g CLAUDE_CONFIG_DIR; ls "$aswk" | grep rename.json)
}
asw_ren settle; aswwas=$aswat
CLAUDE_CONFIG_DIR="$aswo" "$aswn/claude" -c 'while :; do sleep 1; done' & aswi=$!
until_out "*claude*while*" sh -c "tr '\\0' ' ' < /proc/$aswi/cmdline"
asw_ren rename 2 work; kill "$aswi" 2>/dev/null || asw_out="the stand-in for claude was not running"; wait "$aswi" 2>/dev/null
case $asw_out in *"account 2 is in use: a Claude outside tmux, pid $aswi"*) aswsee=named ;; *) aswsee="[$asw_out]" ;; esac
[ "$aswat" = "$aswwas" ] && aswsee="$aswsee same" || aswsee="$aswsee changed"
: > "$aswn/cut"; asw_ren rename 2 work; [ -d "$aswn/.claude-work" ] && [ -e "$aswk/rename.json" ] && aswsee="$aswsee|cut" || aswsee="$aswsee|not cut"
grep -q asw-secret "$aswk/rename.json" && aswsee="$aswsee, a secret in the note"
asw_ren settle; [ "$aswat" = "$aswwas" ] && aswsee="$aswsee back" || aswsee="$aswsee [$aswat]"
# a tmux that stops answering on the way, and a folder that is not the one in the note: nobody can tell, so the note stays
: > "$aswn/mute"; asw_ren rename 2 work; rm "$aswn/mute"
case $asw_out in *"2 to work isn't finished: tmux: "*) aswsee="$aswsee|mute" ;; *) aswsee="$aswsee|[$asw_out]" ;; esac
sed -i 's/"id":/&1/' "$aswk/rename.json"; aswi=$aswat; asw_ren settle
case $asw_out in *"can't tell if ~/.claude-work is the account's folder"*) aswsee="$aswsee stays" ;; *) aswsee="$aswsee [$asw_out]" ;; esac
[ "$aswat" = "$aswi" ] || aswsee="$aswsee [$aswat]"
sed -i 's/"id":1/"id":/' "$aswk/rename.json"; asw_ren settle; [ "$aswat" = "$aswwas" ] && aswsee="$aswsee back" || aswsee="$aswsee [$aswat]"
# another folder with the old name by then: it can't go back, so it is finished, and that folder stays
: > "$aswn/cut"; asw_ren rename 2 work; mkdir "$aswo"; asw_ren settle
case $asw_out in *"account 2 is now account work, with its login"*"is there again"*) aswsee="$aswsee|forward" ;; *) aswsee="$aswsee|[$asw_out]" ;; esac
rmdir "$aswo" && asw_ren rename work 2; [ "$aswat" = "$aswwas" ] || aswsee="$aswsee [$aswat]"
asw_ren rename 2 work
is "an account is renamed with all that names it, never while a claude runs on it, and one that was cut off is put back" \
    "named same|cut back|mute stays back|forward|account 2 is now account work.
.claude-work state/tmux-cockpit/accounts/? state/tmux-cockpit/accounts/work conf/tmux-cockpit/tokens/work
{\"p\":\"$aswn/.claude-work/x\"}
{\"t\":\"asw-secret\",\"c\":\"sh $aswn/.claude-work/x ~/.claude-work/y ${aswo}0\"}
{\"t\":\"asw-secret\",\"c\":\"sh $aswn/.claude-work/x ~/.claude-work/y ${aswo}0\"}
{\"t\":\"asw-secret\",\"c\":\"sh $aswn/.claude-work/x ~/.claude-work/y ${aswo}0\"}
{\"schema\":1,\"set\":{\"@cockpit_pool\":\"main work\"}}
$aswo
main work
CLAUDE_CONFIG_DIR=$aswn/.claude-work" \
    "$aswsee|$asw_out
$aswat"
"$TMUX_REAL" -L "$ASW" set-environment -gu CLAUDE_CONFIG_DIR \; set-environment -gu XDG_CONFIG_HOME >/dev/null 2>&1
end_block "$aswd" -L "$ASW"
unset -f asw_run asw_own asw_draft asw_mark asw_kept asw_hand asw_line asw_pick asw_aged asw_share
fi

echo "== accounts switch hands a pane with the account mod to the mod (#1817) =="
# A pane whose claude has the account mod loaded (@cockpit_bill_mod "loaded <pid>:<start>", as
# agent-state's account-mod writes it, naming the claude the pane runs, #2290) is not restarted:
# `accounts switch` writes the next open account and its token file into @cockpit_bill and
# @cockpit_bill_file, and the mod bills the pane's model requests to it. The pane is a fake
# claude, done on main, the default folder, in a pool main 2 3 with no reading, so 2 is next. A
# second switch picks main, its own login, and drops the bill. A token the mod refused restarts
# the pane, naming the refusal. The restart forgets what the mod wrote with the claude it ends,
# and so does a SessionEnd that ends claude, so a new claude without the mod restarts. Account
# 2's token file is a fake, as the switch checks only its metadata, by accounts kept's rule, which
# the mod asks too (#2334). A pick whose token file is missing, empty or not mode 600 restarts and
# says why in the mod's words.
# The pane's claude is a stand-in the kernel names claude: python3 through a link named claude, as
# in the layout rows of #2169, since a process's comm is the name of the path it was started by.
# The switch finds it in the pane's tree as it finds a real one (#2290). A loaded mark names it by
# its pid and start time, field 22 of its stat. A claude that crashed fires no SessionEnd: the next
# claude's SessionStart names another process, and drops the bill, its file, the mod's mark and what
# the mod said, so that claude restarts on a switch, where it was once billed through a mod it does
# not have. A /clear in the same claude names the same process, and the bill holds. A claude whose
# SessionStart did not run leaves the claude before it named, so its mod's mark names that one, and
# it restarts on a switch too (#2290).
if need_tmux "accounts switch through the account mod"; then :; else
AMS="cockpit-ams-$$"; SOCKS="$SOCKS $AMS"
amsd=$(cd -P "$(mktmpd)" && pwd); amsh="$amsd/h"
mkdir -p "$amsh/.claude" "$amsh/.claude-2" "$amsh/.claude-3"
(umask 077; mkdir -p "$amsd/state/tmux-cockpit/accounts")
amstok="$amsd/cfg/tmux-cockpit/tokens/2"
(umask 077; mkdir -p "${amstok%/*}" && printf 'sk-ant-oat01-fake\n' > "$amstok")
mkdir -p "$amsd/bin"
ln -s "$(command -v python3)" "$amsd/bin/claude"
AMSPANE="exec -a claude $(tq "$amsd/bin/claude") -c 'import time; time.sleep(14400)'"
printf '%s\n' '#!/bin/sh' 'if [ "$*" = "auth status" ]; then' \
    '    printf "%s\n" "${CLAUDE_CONFIG_DIR-main}" >> "$AMSAUTH"' \
    '    [ ! -f "$AMSAUTH.out" ] || { echo "{\"authMethod\":\"none\"}"; exit 1; }' \
    '    exit 0' 'fi' 'printf "%s|\n" "${CLAUDE_CONFIG_DIR-}" > "$AMSOUT"' \
    'exec tail --pid="$AMSPID" -f "$SUITE_IDLE"' > "$amsd/zzclaude"
chmod +x "$amsd/zzclaude"
SUITE_IDLE="$SUITE_IDLE" fresh_server -L "$AMS" -f /dev/null -- -d -s t \
    -x 120 -y 30 -c "$amsd" "$AMSPANE"
amsp=$("$TMUX_REAL" -L "$AMS" display -p -t t: '#{pane_id}' 2>/dev/null)
"$TMUX_REAL" -L "$AMS" set -g @cockpit_statusbar off \; \
    source-file "$DIR/scripts/lib/statusbar.conf" >/dev/null 2>&1
# The pane's claude as a loaded mark names it: its pid and start time.
ams_proc() {
    local p
    p=$("$TMUX_REAL" -L "$AMS" display -p -t "$amsp" '#{pane_pid}' 2>/dev/null)
    printf '%s:%s' "$p" "$(cut -d' ' -f22 "/proc/$p/stat" 2>/dev/null)"
}
# <mark>: the pane done with a session id, as its hooks leave it, and the account mod's mark, kept
# in amsm. loaded names the pane's claude. Its draft mark reads 0 for that claude (#2673).
ams_done() {
    amsm=$1
    [ "$amsm" != loaded ] || amsm="loaded $(ams_proc)"
    "$TMUX_REAL" -L "$AMS" set -p -t "$amsp" @panestate done \; \
        set -p -t "$amsp" @cockpit_session 3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d \; \
        set -p -t "$amsp" @cockpit_claude_pid "$(ams_proc)" \; \
        set -p -t "$amsp" @cockpit_draft "0 $(ams_proc)" \; \
        set -p -t "$amsp" @cockpit_bill_mod "$amsm" >/dev/null 2>&1
}
ams_done loaded
"$TMUX_REAL" -L "$AMS" set -g @cockpit_pool "main 2 3" \; set -g @cockpit_agents_glob '|claude|' \; \
    set-environment -g AMSOUT "$amsd/out" \; set-environment -g AMSPID "$$" >/dev/null 2>&1
ams_run() {
    HOME="$amsh" XDG_STATE_HOME="$amsd/state" XDG_CONFIG_HOME="$amsd/cfg" \
        COCKPIT_CLAUDE="$amsd/zzclaude" AMSAUTH="$amsd/auth" TMUX="$SOCKDIR/$AMS,0,0" \
        "$COCKPIT_TUI_BIN" accounts switch "$@" 2>&1
}
ams_pid() { "$TMUX_REAL" -L "$AMS" display -p -t "$amsp" '#{pane_pid}' 2>/dev/null; }
ams_bill() {
    "$TMUX_REAL" -L "$AMS" display -p -t "$amsp" \
        '#{@cockpit_bill}|#{@cockpit_bill_file}|#{@cockpit_bill_mod}|#{@cockpit_bill_said}' 2>/dev/null
}
amspid=$(ams_pid)
# #2696: the stub claude says every folder is not logged in, which only a restart asks: the mod's
# way bills on the account's setup-token, not the folder's login, so it asks nothing.
: > "$amsd/auth.out"
amso=$(ams_run "$amsp")
is "accounts switch on a pane with the account mod keeps its claude's process (#1817)" \
    "$amspid" "$(ams_pid)"
is "it writes the next open account and its token file into the pane's bill options (#1817)" \
    "2|$amsd/cfg/tmux-cockpit/tokens/2|$amsm||cockpit-tui: accounts: $amsp is billed to 2 through the account mod" \
    "$(ams_bill)|$amso"
"$TMUX_REAL" -L "$AMS" set -pu -t "$amsp" @panestate \; \
    set -p -t "$amsp" @cockpit_draft "1 $(ams_proc)" >/dev/null 2>&1
# #2671: the real board asks before a restart from the switch's own first pick. The pane, on its
# login main again with no state from its hooks, would go on to 2: with its loaded mark the mod
# moves it, so m asks nothing and the board exits with switch %N; where the pick is a restart, m
# shows the owner's question.
"$TMUX_REAL" -L "$AMS" set -pu -t "$amsp" @cockpit_bill \; set -pu -t "$amsp" @cockpit_bill_file \; \
    set -pu -t "$amsp" @cockpit_bill_said >/dev/null 2>&1
ams_board() {                 # <action-dir> -> amsbw, a board on the pane
    amsbw=$("$TMUX_REAL" -L "$AMS" new-window -d -P -F '#{pane_id}' -t t: \
        "env HOME=$(tq "$amsh") XDG_STATE_HOME=$(tq "$amsd/state") XDG_CONFIG_HOME=$(tq "$amsd/cfg") \
COCKPIT_READONLY=1 COCKPIT_ACTION=$(tq "$1/act") $(tq "$COCKPIT_TUI_BIN") board --select $amsp" 2>/dev/null)
    until_cap "$AMS" "$amsbw" '*Board*▎*'
}
ams_board_gone() {
    local i
    for i in $(seq 1 "$POLLS"); do
        "$TMUX_REAL" -L "$AMS" list-panes -a -F '#{pane_id}' 2>/dev/null | grep -qx "$amsbw" || return 0
        sleep 0.1
    done
    return 1
}
amsa=$(mktmpd)
ams_board "$amsa" || bad "the board opens on the pane" "Board with an agent selected" "$("$TMUX_REAL" -L "$AMS" capture-pane -p -t "$amsbw" 2>/dev/null)"
"$TMUX_REAL" -L "$AMS" send-keys -t "$amsbw" m   # --select shows an idle agent under the done line (#3281)
ams_board_gone || "$TMUX_REAL" -L "$AMS" kill-pane -t "$amsbw" >/dev/null 2>&1
is "m on a claude with no state that the mod would move asks nothing and writes switch %N (#2671)" \
    "switch $amsp" "$(cat "$amsa/act" 2>/dev/null)"
# #2673: the pick is a restart, for each of its causes: a guard that holds the mod off (held), then
# no loaded mark (#2985). The draft mark still reads 1, so the question names both. The second board
# stays open for the y below.
amsb=$(mktmpd)
for amsk in held none; do
    if [ "$amsk" = held ]; then "$TMUX_REAL" -L "$AMS" set -p -t "$amsp" @cockpit_bill_mod held >/dev/null 2>&1
    else "$TMUX_REAL" -L "$AMS" kill-pane -t "$amsbw" \; set -pu -t "$amsp" @cockpit_bill_mod >/dev/null 2>&1; fi
    ams_board "$amsb" || bad "the board opens on the pane" "Board with an agent selected" "$("$TMUX_REAL" -L "$AMS" capture-pane -p -t "$amsbw" 2>/dev/null)"
    "$TMUX_REAL" -L "$AMS" send-keys -t "$amsbw" m
    if until_cap "$AMS" "$amsbw" '*Unsent or queued text may be lost, and Claude would lose*'; then
        ok "#2673: m on a restart (mod mark: $amsk) whose draft mark reads 1 names the unsent or queued text and the background command"
    else
        bad "#2673: m on a restart (mod mark: $amsk) whose draft mark reads 1 names the unsent or queued text and the background command" \
            "Unsent or queued text may be lost, and Claude would lose" \
            "$("$TMUX_REAL" -L "$AMS" capture-pane -p -J -t "$amsbw" 2>/dev/null)"
    fi
done
# y writes the switch and, as .yes, what the question covers (#2673), 0600 as .expect is
"$TMUX_REAL" -L "$AMS" send-keys -t "$amsbw" y
ams_board_gone || "$TMUX_REAL" -L "$AMS" kill-pane -t "$amsbw" >/dev/null 2>&1
is "#2673: y on that question writes the switch and .yes text background, 0600" \
    "switch $amsp|text background|600" \
    "$(cat "$amsb/act" 2>/dev/null)|$(cat "$amsb/act.yes" 2>/dev/null)|$(stat -c %a "$amsb/act.yes" 2>/dev/null)"
# #2984: a launcher that is itself named claude, as Volta's is, waits for the claude it started. The
# hooks and the mod name that inner one, so the switch goes through the mod and ends nothing.
"$TMUX_REAL" -L "$AMS" respawn-pane -k -t "$amsp" "exec -a claude $(tq "$amsd/bin/claude") -c \
    'import subprocess, sys; subprocess.run([sys.argv[1], \"-c\", \"import time; time.sleep(14400)\"])' $(tq "$amsd/bin/claude")" \; \
    set -pu -t "$amsp" @cockpit_bill \; set -pu -t "$amsp" @cockpit_bill_file \; \
    set -pu -t "$amsp" @cockpit_bill_said >/dev/null 2>&1
amspid=$(ams_pid); amsi=
for i in $(seq 1 "$POLLS"); do
    amsi=$(pgrep -P "$amspid" -x claude) && break
    sleep 0.1
done
ams_done "loaded $amsi:$(cut -d' ' -f22 "/proc/$amsi/stat" 2>/dev/null)"
"$TMUX_REAL" -L "$AMS" set -p -t "$amsp" @cockpit_claude_pid "${amsm#loaded }" \; \
    set -p -t "$amsp" @cockpit_draft "0 ${amsm#loaded }" >/dev/null 2>&1
amso=$(ams_run "$amsp")
is "#2984: a switch of a claude behind a launcher named claude goes through the mod" \
    "$amspid|2|cockpit-tui: accounts: $amsp is billed to 2 through the account mod" \
    "$(ams_pid)|$(ams_bill | cut -d'|' -f1)|$amso"
rm -f "$amsd/auth.out"
# #3089: the mod saw 2's plan limit, so 2 is closed for every pane, with no reading of its own, and
# auto mode moves this one on at its failed turn's end: to main, its login, which drops the bill.
"$TMUX_REAL" -L "$AMS" set -p -t "$amsp" @panestate error \; set -g @cockpit_switch auto >/dev/null 2>&1
ams_env() {
    HOME="$amsh" XDG_STATE_HOME="$amsd/state" XDG_CONFIG_HOME="$amsd/cfg" COCKPIT_CLAUDE="$amsd/zzclaude" \
        AMSAUTH="$amsd/auth" TMUX="$SOCKDIR/$AMS,0,0" TMUX_PANE="$amsp" "$@" 2>&1
}
# Another login in 2's folder has not met that limit.
ams_login() { printf '{"oauthAccount":{"emailAddress":"%s","organizationUuid":"0b5e"}}' "$1" > "$amsh/.claude-2/.claude.json"; }
ams_login a@example.com
amso=$(ams_env "$DIR/scripts/agent-state" account-mod "$amsp" closed 2 7200 0b5e)
ams_login b@example.com
amsl=$(ams_env "$COCKPIT_TUI_BIN" accounts | grep -c closed)
ams_login a@example.com
amsl="$amsl $(ams_env "$COCKPIT_TUI_BIN" accounts)"
ams_env "$COCKPIT_TUI_BIN" accounts auto "$amsp" limit >/dev/null
case $amsl in '0 '*'closed 2h'*|'0 '*'closed 1h59m'*) amsl=closed ;; esac
is "#3089: auto mode moves a pane off the account whose plan limit the mod saw, and keeps its claude" \
    "|closed|$amspid|" "$amso|$amsl|$(ams_pid)|$(ams_bill | cut -d'|' -f1)"
# #3088: whose 2's token is, by the organization an answer on it named: its own login's in capitals,
# main's, and a value that is no UUID, which the log alone says. Each ask writes the pane's mark. The
# token file's line holds a word for the login, which a new login changes.
ams_org() { printf '{"oauthAccount":{"emailAddress":"a@example.com","organizationUuid":"%s"}}' "$2" > "$1"; }
ams_org "$amsh/.claude.json" 11111111-aaaa-4aaa-8aaa-111111111111
ams_org "$amsh/.claude-2/.claude.json" 22222222-aaaa-4aaa-8aaa-222222222222
amso=
for o in 22222222-AAAA-4AAA-8AAA-222222222222 11111111-aaaa-4aaa-8aaa-111111111111 org-1; do
    amso="$amso$(ams_env env -u COCKPIT_LOG "$DIR/scripts/agent-state" account-mod "$amsp" token 2 "$o"; echo "=$?")$(ams_bill | cut -d'|' -f4)|"
done
(umask 077; printf 'sk-ant-oat01-fake\n' > "$amstok"); chmod 600 "$amstok"
amsk() { ams_env "$DIR/scripts/agent-state" token-kept "$amstok" 2; }
amsk1=$(amsk); amsk2=$(amsk)
ams_org "$amsh/.claude-2/.claude.json" 11111111-aaaa-4aaa-8aaa-111111111111
amsk3=$(amsk)
is "#3088: a token of another account is refused by its organization, and one that cannot be compared is logged" \
    "=0on 2|it belongs to the organization of main, not to 2's
=6refused 2 it belongs to the organization of main, not to 2's|=0on 2|$amsk1|new|the same,different,not comparable" \
    "$amso$amsk2|$([ "${amsk1% *}" = "${amsk3% *}" ] && [ "${amsk1##* }" != "${amsk3##* }" ] && echo new)|$(sed -n 's/.*organization: //p' "$amsd/state/tmux-cockpit/tui.log" | paste -sd,)"
end_block "$amsd" -L "$AMS"
unset -f ams_proc ams_done ams_run ams_pid ams_bill ams_board ams_board_gone ams_env ams_login ams_org amsk
fi

echo "== accounts switch, cut on its bill file's name, holds what it says (#2774) =="
# The switch writes a pane's bill in one tmux call, each set twice with -q (twice_q), then reads
# the bill back. tmux expands each set's option name as a format, and its format time limit can cut
# that name to "" (cmd-set-option.c): a plain set then fails and drops the rest of the call
# (cmd-queue.c), and -q alone loses that set quietly. A stand-in for the board's tmux
# (COCKPIT_TMUX) arms the clock (#736) at call J of the first call that matches CUT_ON, and
# disarms it after: the switch bills the pane and says so, and tmux holds that bill. The pane's
# claude, its token and its login are those of the account mod block above.
if need_tmux "accounts switch cut"; then :; else
ACX="cockpit-acx-$$"; SOCKS="$SOCKS $ACX"
acxd=$(cd -P "$(mktmpd)" && pwd); acxh="$acxd/h"
mkdir -p "$acxh/.claude" "$acxh/.claude-2" "$acxh/.claude-3" "$acxd/bin"
(umask 077; mkdir -p "$acxd/state/tmux-cockpit/accounts")
acxtok="$acxd/cfg/tmux-cockpit/tokens/2"
(umask 077; mkdir -p "${acxtok%/*}" && printf 'sk-ant-oat01-fake\n' > "$acxtok")
ln -s "$(command -v python3)" "$acxd/bin/claude"
printf '%s\n' '#!/bin/sh' '[ "$*" != "auth status" ] || exit 0' 'exit 1' > "$acxd/zzclaude"
chmod +x "$acxd/zzclaude"
cut_server "$acxd" "$ACX" -d -s t -x 120 -y 30 -c "$acxd" \
    "exec -a claude $(tq "$acxd/bin/claude") -c 'import time; time.sleep(14400)'"; acxr=$?
if [ "$acxr" = 2 ]; then skip_ "accounts switch cut ($CUT_WHY)"
elif [ "$acxr" != 0 ]; then
    bad "the accounts switch cut block's server runs the clock" "cutclock.so in a live server" "$CUT_WHY"
else
acxp=$("$TMUX_REAL" -L "$ACX" display -p -t t: '#{pane_id}' 2>/dev/null)
"$TMUX_REAL" -L "$ACX" set -g @cockpit_statusbar off \; \
    source-file "$DIR/scripts/lib/statusbar.conf" >/dev/null 2>&1
until_out claude "$TMUX_REAL" -L "$ACX" display-message -p -t "$acxp" '#{pane_current_command}' \
    >/dev/null
acxpid=$("$TMUX_REAL" -L "$ACX" display -p -t "$acxp" '#{pane_pid}' 2>/dev/null)
acxm=$acxpid:$(cut -d' ' -f22 "/proc/$acxpid/stat" 2>/dev/null)
"$TMUX_REAL" -L "$ACX" set -p -t "$acxp" @panestate done \; \
    set -p -t "$acxp" @cockpit_session 3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d \; \
    set -p -t "$acxp" @cockpit_claude_pid "$acxm" \; \
    set -p -t "$acxp" @cockpit_bill_mod "loaded $acxm" \; \
    set -g @cockpit_agents_glob '|claude|' \; new-window -d -t t: 'exec sleep 3600' >/dev/null 2>&1
# The stand-in: ACX_MODE cut arms the clock at CUT_J for the first call matching CUT_ON alone.
cat > "$acxd/tm" <<ACXEOF
#!/bin/sh
case "\$ACX_MODE:\$*" in
    cut1:*"\$CUT_ON"*)
        if [ ! -e $(tq "$acxd/once") ]; then : > $(tq "$acxd/once"); exec $(tq "$acxd/tm1") "\$@"; fi ;;
    cut:*"\$CUT_ON"*)
        if [ ! -e $(tq "$acxd/once") ]; then
            : > $(tq "$acxd/once"); $(tq "$acxd/cutarm") "\$CUT_J"
            $(tq "$TMUX_REAL") "\$@"; rc=\$?; $(tq "$acxd/cutarm") 0; exit "\$rc"
        fi ;;
esac
exec $(tq "$TMUX_REAL") "\$@"
ACXEOF
# ACX_MODE cut1: the same cut on the call with the second copy of the file's set dropped, the
# control that shows the cut lands on the first copy's name.
cat > "$acxd/tm1" <<ACX1EOF
#!/bin/bash
a=() n=0 i=0 w=("\$@")
while [ "\$i" -lt "\${#w[@]}" ]; do
    if [ "\${w[i]}" = set-option ] && [ "\${w[i+4]:-}" = @cockpit_bill_file ] && [ \$((n += 1)) = 2 ]; then
        i=\$((i + 7)); continue
    fi
    a+=("\${w[i]}"); i=\$((i + 1))
done
$(tq "$acxd/cutarm") "\$CUT_J"
$(tq "$TMUX_REAL") "\${a[@]}"; rc=\$?; $(tq "$acxd/cutarm") 0; exit "\$rc"
ACX1EOF
chmod +x "$acxd/tm" "$acxd/tm1"
# <name> <value>: the pane's option set, or unset for an empty value
acx_opt() {
    if [ -n "$2" ]; then "$TMUX_REAL" -L "$ACX" set -p -t "$acxp" "$1" "$2"
    else "$TMUX_REAL" -L "$ACX" set -pu -t "$acxp" "$1"; fi >/dev/null 2>&1
}
# <bill> <file> <said> <pool>: the state before a switch
acx_set() {
    acx_opt @cockpit_bill "$1"; acx_opt @cockpit_bill_file "$2"; acx_opt @cockpit_bill_said "$3"
    "$TMUX_REAL" -L "$ACX" set -g @cockpit_pool "$4" >/dev/null 2>&1
}
acx_bill() {
    "$TMUX_REAL" -L "$ACX" display -p -t "$acxp" '#{@cockpit_bill}|#{@cockpit_bill_file}|#{@cockpit_bill_said}' 2>/dev/null
}
# <mode> [<CUT_ON> <J>]: the switch through the stand-in; what it says, then |rc=<exit>
acx_run() {
    local out rc
    rm -f "$acxd/once"
    out=$(ACX_MODE=$1 CUT_ON=${2:-} CUT_J=${3:-0} HOME="$acxh" XDG_STATE_HOME="$acxd/state" \
        XDG_CONFIG_HOME="$acxd/cfg" COCKPIT_CLAUDE="$acxd/zzclaude" COCKPIT_TMUX="$acxd/tm" \
        COCKPIT_LOG="$acxd/tui.log" \
        TMUX="$SOCKDIR/$ACX,0,0" "$COCKPIT_TUI_BIN" accounts switch "$acxp" 2>&1)
    rc=$?
    printf '%s|rc=%s' "$out" "$rc"
}
# One cut, at the write's tenth clock call. The write's sets go in order: the spent mark, the
# bill, the file, the said line, then the bill again, each twice. A set's name reads the clock
# twice and a cut lands on the second read, so J=10 cuts the first copy of the file's set. That
# loss is the worst one: the new account's name over the old account's file, a bill shown that
# is not the one paid.
acxsaid="cockpit-tui: accounts: $acxp is billed to 2 through the account mod"
acx_set "" "" "" "main 2 3"
acxout=$(acx_run cut 'set-option -pq' 10)
is "#2774: a switch through the mod cut on its bill file's name bills the pane and says so" \
    "2|$acxtok||$acxsaid|rc=0" "$(acx_bill)|$acxout"
# The control: with the file set's second copy dropped, the same cut loses the file, and the
# switch's read back says so: J=10 is on the first copy's name.
acx_set "" "" "" "main 2 3"
acxout=$(acx_run cut1 'set-option -pq' 10)
is "#2774: control: with the file set's second copy dropped, the same cut loses the file and the switch says so" \
    "2||file" "$(acx_bill)$(case $acxout in *'file ""'*) echo file ;; esac)"
fi
end_block "$acxd" -L "$ACX"
unset -f acx_opt acx_set acx_bill acx_run
fi

echo "== accounts token keeps a piped setup-token and prints none of it (#1817) =="
# `cockpit-tui accounts token <account>` takes the token the owner copied from `claude setup-token`,
# on a pipe here, and writes it to <config>/tmux-cockpit/tokens/<account>, 0600 in a 0700 folder.
# The tokens are made up, never claude's. Each run sets umask 022, as a login shell does, so a file
# or folder made with the caller's umask would show as 644 or 755. Every want is the whole of
# stdout and stderr, so no byte of an input shows on either.
tkcd=$(cd -P "$(mktmpd)" && pwd)
mkdir -p "$tkcd/h/.claude" "$tkcd/h/.claude-2/projects"
TKCTOK=sk-ant-oat01-zzFAKErow0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOP_-0123
# <config folder> <account> <input>: the input piped to accounts token, its stdout and stderr, then
# |rc=<its exit>
tkc_run() {
    local out rc
    out=$( (umask 022; feed "$3" env HOME="$tkcd/h" XDG_CONFIG_HOME="$1" \
        "$COCKPIT_TUI_BIN" accounts token "$2") 2>&1)
    rc=$?
    printf '%s|rc=%s' "$out" "$rc"
}
tkcf="$tkcd/c1/tmux-cockpit/tokens/2"
tkco=$(tkc_run "$tkcd/c1" 2 "  $TKCTOK
")
is "accounts token writes a piped token 0600 in a 0700 folder under a umask of 022 (#1817)" \
    "600 700|$TKCTOK|cockpit-tui: accounts: 2's token is in $tkcf|rc=0" \
    "$(stat -c %a "$tkcf" "${tkcf%/*}" 2>&1 | paste -sd' ')|$(cat "$tkcf" 2>&1)|$tkco"
tkcn='cockpit-tui: accounts: nothing was written: the input'
# An Anthropic API key and a claude.ai browser session key pasted for a setup-token: each its own
# refusal, the whole of stdout and stderr, so no byte of the key shows, and nothing written.
is "accounts token refuses a piped API key as an API key and shows none of it (#1817)" \
    "$tkcn is an API key, not a setup-token|rc=1|no folder" \
    "$(tkc_run "$tkcd/c8" 2 'sk-ant-api03-zzSECRETapi0123456789_-abc
')|$([ -e "$tkcd/c8" ] && echo folder made || echo no folder)"
is "accounts token refuses a piped browser session key as one and shows none of it (#1817)" \
    "$tkcn is a claude.ai browser session key, not a setup-token|rc=1|no folder" \
    "$(tkc_run "$tkcd/c9" 2 'sk-ant-sid01-zzSECRETsid0123456789_-abc
')|$([ -e "$tkcd/c9" ] && echo folder made || echo no folder)"
rm -rf "$tkcd"
unset -f tkc_run
unset tkcd tkcf tkco tkcn TKCTOK

av_setup() {                  # the fixtures every agent-view block needs; each calls it first
    [ -n "${AVBIN:-}" ] && return 0
    # A suite started with SIGHUP ignored (nohup, some job runners) hands that to every child,
    # and bash cannot trap a signal it started with ignored: a poller's HUP trap never runs, and
    # its HUP rows fail with nothing wrong (#524). Those pollers start with the default back.
    AVDFL=(env); env --default-signal=HUP true 2>/dev/null && AVDFL=(env --default-signal=HUP)
    # Where env cannot reset it, the HUP rows below go red: say why, once, above them. The
    # run traps HUP itself (#1107), so only the ignored form says it started ignored.
    [ "${AVDFL[*]}" = env ] && [ "$(trap -p HUP)" = "trap -- '' SIGHUP" ] \
        && skip_ "the poller HUP rows: SIGHUP is ignored (nohup?) and env cannot reset it (#524)"
    AVF="$DIR/tests/fixtures/agent-view"
    AVBIN=$(mktmpd); ln -s "$AVF/claude" "$AVBIN/claude"
    AVREC=$(mktmpd); AVLOG="$AVREC/calls"; : > "$AVLOG"
    AVWD=$(mktmpd)
    # Each call's words, then a \036 to end the call: a Rust hook's joined read holds a newline per
    # option record, so its lines are no count of calls, and a row of its calls counts the \036.
    cat > "$AVREC/tmux" <<SHIMEOF
#!/bin/sh
printf '%s\036\n' "\$*" >> "$AVLOG"
exec "$TMUX_REAL" "\$@"
SHIMEOF
    chmod +x "$AVREC/tmux"
    # A tmux first on PATH for a poller whose ticks a row counts: it logs each call in AV_TICKLOG,
    # and av_tickn counts poll.rs's interval read in it (interval_read), one as the poller starts
    # and one as each tick starts, as it reads the interval first (#2377).
    mkdir -p "$AVREC/tick"
    cat > "$AVREC/tick/tmux" <<AVTKEOF
#!/bin/sh
printf '%s\n' "\$*" >> "\$AV_TICKLOG"
exec "$TMUX_REAL" "\$@"
AVTKEOF
    chmod +x "$AVREC/tick/tmux"
}
av_wait() {                   # av_wait '<test command>': polls it up to 30s, the box may be loaded
    local i; for i in $(seq 1 300); do eval "$1" && return 0; sleep 0.1; done; return 1
}
av_term() {                   # av_term <pid> <socket name>: TERM it if it is that server's poller
    # A pid read from @cockpit_poll_pid outlives its poller, and the kernel hands the number on
    # (AGENTS.md): it is checked here, at the kill, not rows before (#1213). By name, and by the
    # TMUX in its environment: the name alone also fits another server's poller, the user's own
    # among them. /proc only: each caller's block skips without it. Prints nothing when the
    # TERM went, else "no signal: <why>", so a row shows a kill that did not happen (#1208).
    local p=${1:-} c="" e on=""
    case "$p" in ''|*[!0-9]*) printf 'no signal: pid [%s]' "$p"; return 1 ;; esac
    [ -r "/proc/$p/comm" ] && read -r c 2>/dev/null < "/proc/$p/comm"
    [ "$c" = cockpit-poll ] || { printf 'no signal: comm [%s]' "$c"; return 1; }
    while IFS= read -r -d '' e; do
        case "$e" in "TMUX=$SOCKDIR/${2:-},"*) on=1 ;; esac
    done 2>/dev/null < "/proc/$p/environ"
    [ -n "$on" ] || { printf 'no signal: not on [%s]' "${2:-}"; return 1; }
    kill -TERM "$p" 2>/dev/null || { printf 'no signal: kill TERM'; return 1; }
}
av_srv() {                    # av_srv <tag>: a private server; sets AV AVT AVP
    AV="cockpit-av-$$-$1"; SOCKS="$SOCKS $AV"
    "$TMUX_REAL" -L "$AV" -f /dev/null new-session -d -s t -x 80 -y 24 -c "$AVWD" \
        'exec -a claude bash' >/dev/null 2>&1
    "$TMUX_REAL" -L "$AV" set -g @cockpit_agents_glob '|claude|' >/dev/null 2>&1
    "$TMUX_REAL" -L "$AV" set-environment -g PATH "$AVBIN:$PATH" >/dev/null 2>&1
    # The poller's start reads lib/xdg.sh from the plugin's folder, which the suite unsets (#2544).
    "$TMUX_REAL" -L "$AV" set-environment -g TMUX_COCKPIT_DIR "$DIR" >/dev/null 2>&1
    # show-messages keeps message-limit entries, 1000 by default, and logs each command as one. A
    # row that counts a message (av_said) needs the older ones kept: with the cap reached, a new
    # message pushes the oldest out and the count stays (#2356).
    "$TMUX_REAL" -L "$AV" set-option -s message-limit 100000 >/dev/null 2>&1
    AVT="$SOCKDIR/$AV,0,0"
    AVP=$("$TMUX_REAL" -L "$AV" list-panes -t t -F '#{pane_id}')
}
av_tm() { "$TMUX_REAL" -L "$AV" "$@"; }
echo "== agent-view: a stale poller pid that names another process is not trusted, and only a pid checked at the kill is signalled (#174, #1213) =="
av_setup
if need_tmux "agent-view hook" || [ ! -d /proc/self ]; then :; else
av_srv hook
# AV_RC=1: the poller's first tick fails, so only the hook's own writes show.
av_tm set-environment -g AV_RC 1
av_tm set-option -g @cockpit_bg_poll 3600
av_hook() {                   # av_hook <type>: a front end's relayed notification, as a hook
    : > "$AVLOG"
    feed "$(printf '{"notification_type":"%s","message":"m1"}' "$1")" \
        env -u COCKPIT_NO_AUTOSTART TMUX="$AVT" TMUX_PANE="$AVP" PATH="$AVREC:$PATH" \
            "$DIR/scripts/agent-state" notify >/dev/null 2>&1
}
# a hook's call starts with the test of its claude (#3070), and run-shell comes after it
av_runs() { grep -c '^-u .*; run-shell -b ' "$AVLOG"; }
av_published() {              # the published pid is a live poller
    local p; p=$(av_tm show-option -gqv @cockpit_poll_pid)
    [ -n "$p" ] && [ "$(cat "/proc/$p/comm" 2>/dev/null)" = cockpit-poll ]
}
# A published pid that is not a poller is not trusted, and not signalled.
sleep 300 & AVSLEEP=$!; AVSLEEPS=$(pid_start "$AVSLEEP")
av_tm set-option -g @cockpit_poll_pid "$AVSLEEP"
av_hook agent_needs_input
is "a stale pid naming another process is not trusted: a poller starts" "1" "$(av_runs)"
av_wait av_published
is "...and the other process was never signalled" "yes" \
   "$(kill -0 "$AVSLEEP" 2>/dev/null && echo yes || echo no)"
pid_sig TERM "$AVSLEEP" "$AVSLEEPS" >/dev/null; wait "$AVSLEEP" 2>/dev/null
is "...which is sent a TERM, its pid checked at the kill (#1213)" "" \
   "$(av_term "$(av_tm show-option -gqv @cockpit_poll_pid)" "$AV")"
av_tm kill-server >/dev/null 2>&1
fi

ds_subs() {                   # <dir>: $1/r, a.txt changed, n.txt new, submodule bump moved
    ( export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
      cd "$1" || exit; e=$(printf 'bad\377name')
      git init -q -b main in && printf 'x\n' > in/f.txt && git -C in add -A &&
          git -C in commit -q -m i
      git init -q -b main r && cd r && printf 'a\n' > a.txt && mkdir d && printf 'd\n' > d/x
      printf 'z\n' > z.txt   # sorts last: the excludes loop ends on a file, not a gitlink
      git add -A && git commit -q -m first
      git -c protocol.file.allow=always submodule add -q "$1/in" sub
      git -c protocol.file.allow=always submodule add -q "$1/in" bump
      git init -q -b main "$e" && printf 'e\n' > "$e/e.txt" && git -C "$e" add -A &&
          git -C "$e" commit -q -m e
      git add "$e" && git commit -q -m subs
      printf 'y\n' > bump/g.txt && git -C bump add g.txt && git -C bump commit -q -m bump &&
          printf 'b\n' > a.txt
      printf 'n\n' > n.txt
      git config -f .git/modules/sub/config filter.mark.clean "touch $(tq "$1/PWNED").sub; cat"
      git config -f "$e/.git/config" filter.mark.clean "touch $(tq "$1/PWNED").emb; cat"
      printf '* filter=mark\n' | tee .git/modules/sub/info/attributes > "$e/.git/info/attributes"
      touch -t 203001010000 sub/f.txt "$e/e.txt"; git status --porcelain >/dev/null
      ls "$1" | grep -c '^PWNED\.'; rm -f "$1"/PWNED.*; touch -t 203101010000 sub/f.txt "$e/e.txt"
    ) 2>/dev/null | tail -n 1
}
ds_redirty() { rm -f "$GD"/PWNED.*
    touch -t "$1" "$GD/r/sub/f.txt" "$GD/r/$(printf 'bad\377name')/e.txt"
}
echo "== tmux-review: approve keeps out of every gitlink, in a private temp dir (#441) =="
# ^A's approve() had tree_diff's two flaws (#434, #435): an add -A that ran
# status in every gitlink's repo, and a mktemp index cp wrote through. The
# checkpoint it records must not move: ap_oracle runs the old steps, add -A on
# a copy of the index then write-tree, and the ref must name that same tree.
ap_run() {                    # <dir>: approve's status, in a fresh bash
    bash -c '. "$1/git.sh"; . "$1/review-diff.sh"; approve "$2"; echo "$?"' \
        _ "$DIR/scripts/lib" "$1" 2>/dev/null
}
ap_unref() { git -C "$1" update-ref -d refs/cockpit/reviewed/main 2>/dev/null; }
GD=$(mktmpd); mkdir "$GD/tmp" "$GD/bin"
# ds_subs's repo: a filter planted in a submodule and in an embedded repo at a
# non-UTF-8 path, proven live by plain git status, and a second submodule
# whose pointer moved.
is "a gitlink's planted clean filter fires under plain git status: both of them" "2" \
   "$(ds_subs "$GD")"
# The mktemp shim plays an agent that won the race: the dir it hands back
# already holds a symlink to the victim at one of approve's names, and so
# does the file it would hand back without -d.
at="index staged"
printf 'keep\n' > "$GD/victim"
cat > "$GD/bin/mktemp" <<STUB
#!/bin/sh
d=$(tq "$GD/race"); rm -rf "\$d" "\$d.f"; mkdir -m 700 "\$d"
echo "\$d" >> $(tq "$GD/race.log")
for n in $at; do ln -s "$GD/victim" "\$d/\$n"; done
case "\$1" in -d) echo "\$d" ;; *) ln -s "$GD/victim" "\$d.f"; echo "\$d.f" ;; esac
STUB
chmod +x "$GD/bin/mktemp"
PATH="$GD/bin:$PATH" ap_run "$GD/r" >/dev/null
is "a symlink raced in at $at: the victim keeps its 5 bytes" "5" "$(wc -c < "$GD/victim")"
rm -rf "$GD/bin/mktemp" "$GD/race" "$GD/race.f" "$GD/race.log"; ap_unref "$GD/r"
ds_redirty 204001010000
is "approve exits 0 and runs no gitlink's clean filter" "0|" \
   "$(TMPDIR="$GD/tmp" ap_run "$GD/r")|$(ls "$GD" | grep '^PWNED')"
rm -rf "$GD"
unset -f ds_subs ds_redirty ap_run ap_unref

echo "== cockpit-board: kill %N re-checks the pane's window id and kills only that pane (#301) =="
# The wrapper half of the two verbs, driven by writing the action file directly
# (a stub binary does the writing). A real private server, real windows; the
# only stub besides the binary is tmux-review, which records its argv.
if need_tmux "the board's kill verb"; then :; else
KV="cockpit-kv-$$"; SOCKS="$SOCKS $KV"; KD=$(mktmpd)
mkdir -p "$KD/p" "$KD/state"
cp -r "$DIR"/scripts "$KD/p/"
{ printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> %s\n' "$(tq "$KD/rv")"
  printf '[ ! -e %s ] || cat %s\n' "$(tq "$KD/rvout")" "$(tq "$KD/rvout")"
  printf 'exit "$(cat %s 2>/dev/null || echo 0)"\n' "$(tq "$KD/rvrc")"
} > "$KD/p/scripts/tmux-review"
chmod +x "$KD/p/scripts/tmux-review"
# The binary acts once, then exits with no action (the ordinary q). It writes
# $COCKPIT_ACTION.expect before the line, as the board does, when asked to.
cat > "$KD/bin" <<KDBIN
#!/bin/sh
[ "\$1" = --version ] && { echo "cockpit-tui 9.9.9"; exit 0; }
# the pane listing (#2718): the real board's, behind the stand-in a row turns to a cut, a board
# with no listing or a TERM
[ "\$1" != panes ] || exec "$KD/panes" "\$@"
# label (#1407): a fixed lbl<N> while tmux lists the pane, exit 1 once it is gone, as the
# binary does
if [ "\$1" = label ]; then
    [ "\$2" != --row ] || shift
    [ "\$(tmux display -p -t "\$2" '#{pane_id}' 2>/dev/null)" = "\$2" ] || exit 1
    printf 'lbl%s\n' "\${2#%}"; exit 0
fi
printf '%s\n' "\$*" >> "$KD/bargv"
[ "\${5:-}" = "" ] || printf '%s %s\n' "\$4" "\$(cat "\$5")" >> "$KD/bargv"
if [ -e "$KD/once" ]; then
    # a second trip in the same wrapper, with no .expect of its own
    [ -e "$KD/line2" ] && [ ! -e "$KD/twice" ] || exit 0
    : > "$KD/twice"; cat "$KD/line2" > "\$COCKPIT_ACTION"; exit 0
fi
: > "$KD/once"
if [ -e "$KD/link" ]; then ln -s "$KD/expect" "\$COCKPIT_ACTION.expect"
elif [ -e "$KD/expect" ]; then cp "$KD/expect" "\$COCKPIT_ACTION.expect"; fi
cat "$KD/line" > "\$COCKPIT_ACTION"
KDBIN
chmod +x "$KD/bin"
panes_stand "$KD/panes" "$KD/pmode" "$COCKPIT_TUI_BIN"
cut_server "$KD" "$KV" -d -s t -x 120 -y 40 'exec sleep 3600'
kv_win() {                    # <window-name> -> the pane id of a fresh one-pane window
    "$TMUX_REAL" -L "$KV" new-window -d -P -F '#{pane_id}' -n "$1" -t t: 'exec sleep 3600'
}
kv_id() { "$TMUX_REAL" -L "$KV" display-message -p -t "$1" '#{window_id}'; }
kv_alive() { "$TMUX_REAL" -L "$KV" list-panes -a -F '#{pane_id}' 2>/dev/null | grep -qx "$1" &&
        echo alive || echo gone
}
# <action-line> [expect]: one trip through the wrapper; the note it left
kv_run() {
    # Not rv: the request row empties it before its trip and reads it after (#1116).
    rm -f "$KD/once" "$KD/twice" "$KD/line2" "$KD/done" "$KD/link" "$KD/expect"
    : > "$KD/bargv"; printf '%s\n' "$1" > "$KD/line"
    [ $# -lt 2 ] || printf '%s\n' "$2" > "$KD/expect"
    [ "${KV_LINK:-}" != 1 ] || : > "$KD/link"
    "$TMUX_REAL" -L "$KV" new-window -d -t t: \
        "${KV_SHIM:+export PATH=\"$KV_SHIM:\$PATH\"; }${KV_TERM:+$(tq "$KD/pidrun") }env \
${KV_TERM:+TMPDIR=$(tq "$KD/tmp") }COCKPIT_TUI_BIN=$(tq "$KD/bin") \
XDG_STATE_HOME=$(tq "$KD/state") COCKPIT_LOG=$(tq "$KD/tui.log") \
$(tq "$KD/p/scripts/cockpit-board"); echo x > $(tq "$KD/done")"
    until_file "$KD/done" 'x'
    # the second run's argv is `board --select %N --said|--failed <file>`: that flag and the note
    sed -n '3,$p' "$KD/bargv"
}

V=$(kv_win vic-one); VW=$(kv_id "$V")
KVNOTE="--said ✓ cockpit: killed lbl${V#%}"
is "kill %N with the shown pane and window ids kills the pane; the ✓ note names its label" \
    "$KVNOTE" "$(kv_run "kill $V" "$V $VW")"

# Two windows with one name, a pane moved from the first into the second between
# the confirm and the verb: the id the human confirmed no longer holds the pane,
# and the other window of that name must not die in its place.
A=$(kv_win claude); AW=$(kv_id "$A")
B=$(kv_win claude)
"$TMUX_REAL" -L "$KV" join-pane -d -s "$A" -t "$B"
case "$(kv_run "kill $A" "$A $AW")" in
    "--failed cockpit: lbl${A#%} is still open, it moved to another window. Press x again") \
            ok "a pane moved into a window of the same name is refused, naming it by its label" ;;
    *) bad "a pane moved into a window of the same name is refused, naming it by its label" \
            "--failed cockpit: lbl${A#%} is still open, it moved to another window. Press x again" \
            "$(sed -n '3,$p' "$KD/bargv")" ;;
    esac

# The same move, but in the gap between the wrapper's check and its kill: a tmux
# shim moves the pane just before the if-shell that kills. The check and the kill
# are one call, so the format goes false and the other window survives.
C=$(kv_win claude); CW=$(kv_id "$C")
C2=$("$TMUX_REAL" -L "$KV" split-window -d -P -F '#{pane_id}' -t "$C" 'exec sleep 3600')
D=$(kv_win claude)
mkdir -p "$KD/shim"
{ printf '#!/bin/sh\nif [ "$1" = if-shell ] && [ -e %s ]; then rm -f %s\n' \
      "$(tq "$KD/race")" "$(tq "$KD/race")"
  printf '    %s join-pane -d -s %s -t %s\nfi\nexec %s "$@"\n' "$TMUX_REAL" "$C" "$D" "$TMUX_REAL"
} > "$KD/shim/tmux"
chmod +x "$KD/shim/tmux"; : > "$KD/race"; KV_SHIM=$KD/shim
kv_run "kill $C" "$C $CW" >/dev/null
KV_SHIM=
is "a pane that moves between the check and the kill takes nothing with it" "alive alive alive" \
    "$(kv_alive "$C") $(kv_alive "$C2") $(kv_alive "$D")"

# #301: a window holding a second pane: only the agent's pane goes, as the
# confirm said, and the window's other pane survives
V=$(kv_win vic-four)
V3=$("$TMUX_REAL" -L "$KV" split-window -d -P -F '#{pane_id}' -t "$V" 'exec sleep 3600')
kv_run "kill $V" "$V $(kv_id "$V")" >/dev/null
is "kill %N takes only its pane; the window's other pane survives" "gone alive" \
    "$(kv_alive "$V") $(kv_alive "$V3")"
# Claim 2: a kill hits only what was chosen. No .expect, an empty one, and one that is a link
# (to a file holding the right ids) vouch for nothing: each kill refuses and the pane lives.
V=$(kv_win vic-noexp); VW=$(kv_id "$V"); kvr=
for kvc in none empty link; do
    case $kvc in
        none) kvn=$(kv_run "kill $V") ;;
        empty) kvn=$(kv_run "kill $V" "") ;;
        link) kvn=$(KV_LINK=1 kv_run "kill $V" "$V $VW") ;;
    esac
    case "$kvn" in
        '--failed cockpit: the pane is still open. Run make tui in '*) kvr="$kvr $kvc:$(kv_alive "$V")" ;;
        *) kvr="$kvr $kvc:[$kvn]:$(kv_alive "$V")" ;;
    esac
done
is "kill %N with no .expect, an empty one or a link refuses, and the pane lives" \
    " none:alive empty:alive link:alive" "$kvr"
"$TMUX_REAL" -L "$KV" kill-server >/dev/null 2>&1
fi

echo "== the board binary starts from a plugin under a folder holding = and a quote (#1808) =="
# env reads each word that holds = before its command as a setting: the binary's path, handed to
# env as its command, set a variable, and env ran the next word as the program. A copy of the
# plugin sits under "p=q 'r'", its cockpit-tui a stub that answers the checks and records each
# start: COCKPIT_ACTION came, COCKPIT_GLYPHS, and CLAUDECODE, which the server sets to 1. The
# board, the panel and tm's three pickers start from the copy in windows, the info popup by prefix
# i on a client, the whole copy loaded. The server also holds the other six variables Claude Code
# sets for one session's subprocesses, and the stub writes which of the seven, and
# CLAUDE_CONFIG_DIR, reached it to a second file (#2096).
if need_tmux "the board binary from a folder holding = and a quote"; then :; else
QB="cockpit-qb-$$"; SOCKS="$SOCKS $QB"; QBD=$(mktmpd)
QBP="$QBD/p=q 'r'"; mkdir -p "$QBP/bin" "$QBD/w" "$QBD/state"
cp "$DIR/cockpit.tmux" "$QBP/"; cp -r "$DIR"/scripts "$QBP/"
qbv=$(. "$DIR/scripts/lib/tui.sh" && printf '%s %s' "$TUI_MIN" "$HOOK_ABI")
{ printf '#!/bin/sh\ncase "$1" in\n'
  printf '    --version) echo "cockpit-tui %s"; exit 0 ;;\n' "${qbv% *}"
  printf '    hook) echo %s; exit 0 ;;\n' "${qbv#* }"
  printf '    layout) exit 0 ;;\n'
  # the pane's folder is the board's own answer (#2467)
  printf '    workdir) exec %s workdir "$2" ;;\nesac\n' "$(tq "$COCKPIT_TUI_BIN")"
  printf 'printf "%%s|%%s|%%s" "${COCKPIT_ACTION:+action}" "${COCKPIT_GLYPHS-}"'
  printf ' "${CLAUDECODE-unset}" > %s."$1"\n' "$(tq "$QBD/ran")"
  printf 'case "$1" in sessions|layouts|accounts) exit 1 ;; esac\n'; } > "$QBP/bin/cockpit-tui"
chmod +x "$QBP/bin/cockpit-tui"
qb_tm() { "$TMUX_REAL" -L "$QB" "$@"; }
fresh_server -L "$QB" -f /dev/null -- -d -s t -x 100 -y 30 -c "$QBD/w" 'exec sleep 300'
qb_tm set-environment -gu COCKPIT_TUI_BIN
qb_tm set-environment -g CLAUDECODE 1
qb_tm set-environment -g XDG_STATE_HOME "$QBD/state"
qb_tm set-environment -g COCKPIT_LOG "$QBD/tui.log"
qb_tm set -g @cockpit_icons ascii
qb_got() {                    # <verb> [<window command>]: the stub's record of that verb's start
    if [ -n "${2:-}" ]; then rm -f "$QBD/ran.$1"; qb_tm new-window -d -t t: -c "$QBD/w" "$2"; fi
    until_file "$QBD/ran.$1" '?*'
    cat "$QBD/ran.$1" 2>/dev/null
}
is "cockpit-board from a plugin under a folder holding = and a quote starts its binary" \
   "action|ascii|unset" "$(qb_got board "exec $(tq "$QBP/scripts/cockpit-board")")"
end_block "$QBD" -L "$QB"
unset -f qb_tm qb_got
fi

sv_server() {                 # sv_server <tag> -- alpha, beta (waiting), gamma; ids in SVA SVB SVG
    SVS="cockpit-sv$1-$$"; SVO="cockpit-svo$1-$$"; SOCKS="$SOCKS $SVS $SVO"
    "$TMUX_REAL" -L "$SVS" -f /dev/null new-session -d -s alpha -x 100 -y 30 \
        'exec -a claude sleep 300' >/dev/null 2>&1
    "$TMUX_REAL" -L "$SVS" set -g @cockpit_agents_glob '|claude|'
    "$TMUX_REAL" -L "$SVS" new-session -d -s beta 'exec -a claude sleep 300' >/dev/null 2>&1
    "$TMUX_REAL" -L "$SVS" new-session -d -s gamma 'exec sleep 300' >/dev/null 2>&1
    "$TMUX_REAL" -L "$SVS" set -p -t beta: @panestate needs-input
    "$TMUX_REAL" -L "$SVS" set -p -t beta: @panestate_msg 'Deploy to prod?'
    SVG=$("$TMUX_REAL" -L "$SVS" display-message -p -t gamma: '#{session_id}')
}
sv_pane() {
    local d=$1; shift
    # The old pane is told to go before its rc and err are cleared. fresh_server
    # kills again, harmless whether the old server is gone or still going, then
    # retries the new-session that can reach it (#547, #573).
    "$TMUX_REAL" -L "$SVO" kill-server >/dev/null 2>&1
    { printf '#!/bin/sh\n'; printf '%q ' "$@"
        printf '2> %s\necho $? > %s\nexec sleep 30\n' "$(tq "$d/err")" "$(tq "$d/rc")"
    } > "$d/run"
    chmod +x "$d/run"; : > "$d/err"; rm -f "$d/rc"
    fresh_server -L "$SVO" -f /dev/null -- -d -s t -x "${SVCOLS:-100}" -y "${SVROWS:-24}" \
        "TERM=xterm-256color $(tq "$d/run")"
}
sv_key() { "$TMUX_REAL" -L "$SVO" send-keys -t t "$@"; }
sv_cap() { until_cap "$SVO" t "$1"; }
sv_tm() {
    local d=$1; shift
    mkdir -p "$d/bin" "$d/work"
    # With SV_CUT the pane tm names as its own has tm's tty, and each read of that pane's session
    # id comes back as tmux's format time limit cuts it: an empty row with no end mark (#2840).
    printf '#!/bin/sh\n[ -z "${SV_ARGS:-}" ] || printf "%%s\\n" "$*" >> "$SV_ARGS"\n' > "$d/bin/tmux"
    cat >> "$d/bin/tmux" <<'STUB'
case "${SV_CUT:-}$*" in
  1*display-message*'#{pane_tty}'*)   printf '%s\037%s\n' "$(tty)" 1; exit 0 ;;
  1*display-message*'#{session_id}'*) echo; exit 0 ;;
esac
STUB
    printf 'exec "%s" -L "%s" "$@"\n' \
        "$TMUX_REAL" "$SVS" >> "$d/bin/tmux"; chmod +x "$d/bin/tmux"
    local -a ev=()
    while [ $# -gt 0 ] && [ "$1" != -- ]; do ev+=("$1"); shift; done
    shift
    sv_pane "$d" sh -c 'cd "$1" && shift && exec "$@"' sh "$d/work" \
        env -u TMUX -u TMUX_PANE -u COCKPIT_ACTION PATH="$d/bin:$PATH" "${ev[@]}" \
            "$DIR/scripts/tm" "$@"
}
sv_stub() {
    cat > "$1/picker" <<'STUB'
#!/bin/sh
[ "$1" != --version ] || { echo 'cockpit-tui 9.9.9'; exit 0; }
[ -z "${SV_ONCE:-}" ] || { [ ! -e "$SV_ONCE" ] || exit 1; : > "$SV_ONCE"; }
[ -z "${SV_EXPECT:-}" ] || printf '%s\n' "$SV_EXPECT" > "$COCKPIT_ACTION.expect"
[ -z "${SV_TEXT:-}" ] || printf '%s\n' "$SV_TEXT" > "$COCKPIT_ACTION.text"
[ -z "${SV_GLYPHS_OUT:-}" ] || printf '%s' "${COCKPIT_GLYPHS:-}" > "$SV_GLYPHS_OUT"
[ -z "${SV_PICKARGS:-}" ] || printf '%s\n' "$*" > "$SV_PICKARGS"
printf '%s\n' "$SV_LINE" > "$COCKPIT_ACTION"
[ -z "${SV_RENAME:-}" ] || "$SV_TMUX" -L "$SV_SOCK" rename-session -t "$SV_TARGET" "$SV_RENAME"
STUB
    chmod +x "$1/picker"
}
sv_names() { "$TMUX_REAL" -L "$SVS" list-sessions -F '#{session_name}' 2>/dev/null | sort |
        tr '\n' ' '
}
echo "== tm sessions picker: switch, create, kill and rename from a login shell (#245) =="
# No $TMUX: the shape of a shell outside tmux. tm runs in a pty of its own, so
# the picker is the real cockpit-tui; attach-session lands as a client of SVS.
if [ ! -x "$DIR/bin/cockpit-tui" ]; then
    skip_ "tm sessions picker (no bin/cockpit-tui; run make tui)"
elif need_tmux "tm sessions picker"; then :; else
sv_server b; SVD=$(mktmpd)
sv_tm "$SVD" --; sv_cap '*Find: *3 sessions*'
sv_key g a m; sv_cap '*Find: gam*1 of 1*'; sv_key Enter
until_out gamma "$TMUX_REAL" -L "$SVS" list-clients -F '#{session_name}'
is "enter on a row attaches the login shell to that session" "gamma" \
    "$("$TMUX_REAL" -L "$SVS" list-clients -F '#{session_name}' 2>/dev/null)"
"$TMUX_REAL" -L "$SVS" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$SVO" kill-server >/dev/null 2>&1

sv_server b2; SVD=$(mktmpd)
sv_tm "$SVD" --; sv_cap '*Find: *3 sessions*'
sv_key f r e s h Space o n e; sv_cap '*fresh one*creates it*'; sv_key Enter
until_out '*fresh_one*' "$TMUX_REAL" -L "$SVS" list-clients -F '#{session_name}'
is "a name nothing matches creates it, cleaned, and attaches" "fresh_one" \
    "$("$TMUX_REAL" -L "$SVS" list-clients -F '#{session_name}' 2>/dev/null)"
"$TMUX_REAL" -L "$SVS" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$SVO" kill-server >/dev/null 2>&1

sv_server b3; SVD=$(mktmpd)
sv_tm "$SVD" --; sv_cap '*Find: *3 sessions*'
sv_key g a m m a; sv_cap '*Find: gamma*1 of 1*'; sv_key C-x; sv_cap '*Kill session gamma?*No, go back*'; sv_key y
until_out 'alpha beta ' sv_names
is "^X and a yes kill the session through tm" "alpha beta " "$(sv_names)"
"$TMUX_REAL" -L "$SVS" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$SVO" kill-server >/dev/null 2>&1

sv_server b4; SVD=$(mktmpd)
sv_tm "$SVD" --; sv_cap '*Find: *3 sessions*'
sv_key g a m m a; sv_cap '*Find: gamma*1 of 1*'; sv_key F2; sv_cap '*New name: gamma*'
sv_key BSpace BSpace BSpace BSpace BSpace d e l t a Enter
until_out 'alpha beta delta ' sv_names
is "F2 renames the session through tm" "alpha beta delta " "$(sv_names)"
"$TMUX_REAL" -L "$SVS" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$SVO" kill-server >/dev/null 2>&1
fi

echo "== tm sessions picker: tm re-checks the id and the name before it acts (#245) =="
# A stand-in picker writes the action and, when asked, renames the session
# between the print and tm's act: the time between a person's ^X and y and the kill.
if need_tmux "tm re-check"; then :; else
sv_server c; SVD=$(mktmpd); sv_stub "$SVD"
# svrun <env words...> -- run tm against the stub
svrun() {
    mkdir -p "$SVD/tmp"; sv_tm "$SVD" TMPDIR="$SVD/tmp" COCKPIT_TUI_BIN="$SVD/picker" \
        SV_ONCE="$SVD/once" SV_TMUX="$TMUX_REAL" SV_SOCK="$SVS" "$@" --
    until_file "$SVD/rc" '?*'
    rm -f "$SVD/once"
}
svrun SV_LINE="kill-session $SVG" SV_EXPECT=gamma SV_TARGET="$SVG" SV_RENAME=other
is "a session renamed between the print and the kill is not killed" \
    "alpha beta other " "$(sv_names)"
"$TMUX_REAL" -L "$SVS" rename-session -t "$SVG" gamma

# tm in a pane that was moved to gamma: $TMUX still names alpha, the session the pane was born
# in. A guess from $TMUX would spare alpha and kill gamma, the session tm runs in.
svrun TMUX="$SVD/sock,1,$("$TMUX_REAL" -L "$SVS" display-message -p -t alpha: '#{session_id}' | tr -d '$')" \
    TMUX_PANE=%0 SV_CUT=1 SV_LINE="kill-session $SVG" SV_EXPECT=gamma
is "#2840: a cut read of the session tm runs in kills nothing, and tm says so" \
    "alpha beta gamma |1|cockpit: nothing changed, tmux was too slow. Try again" \
    "$(sv_names)|$(cat "$SVD/rc")|$(cat "$SVD/err")"

svrun SV_LINE="kill-session $SVG" SV_EXPECT=gamma
is "the same kill with the name unchanged goes through" "alpha beta " "$(sv_names)"
# tmux runs #(cmd) in a session name. A name holds no . or / (clean() turns a . into _), so
# the marker's path is SVM in the server's environment, which a #() job's sh reads.
"$TMUX_REAL" -L "$SVS" set-environment -g SVM "$SVD/pwned"
SVN='x#(touch${IFS}$SVM)y'
svrun SV_LINE="new-session -" SV_TEXT="$SVN"
svrun SV_LINE="rename-session $("$TMUX_REAL" -L "$SVS" display-message -p -t beta: '#{session_id}')" \
    SV_EXPECT=beta SV_TEXT="${SVN}2"
sleep 0.5    # a #() job, had one started, runs in the background
is "a name typed into tm's new or rename is kept as it is and runs nothing" "2 absent" \
    "$("$TMUX_REAL" -L "$SVS" list-sessions -F '#{session_name}' 2>/dev/null |
       grep -cxF -e "$SVN" -e "${SVN}2") $([ -e "$SVD/pwned" ] && echo present || echo absent)"
"$TMUX_REAL" -L "$SVS" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$SVO" kill-server >/dev/null 2>&1
fi

echo "== revdiff: bootstrap.sh installs it only when its checksum matches =="
# Fake box and a file:// release host: no network, no real HOME, no live tmux.
if ! command -v curl >/dev/null 2>&1; then skip_ "revdiff install (no curl)"
elif ! command -v sha256sum >/dev/null 2>&1; then skip_ "revdiff install (no sha256sum)"
elif ! command -v jq >/dev/null 2>&1; then skip_ "revdiff install (no jq)"; else
RV=$(mktmpd)
RVH="$RV/home"; RVB="$RV/bin"; RVREL="$RV/r el"
RVD="$RVREL/umputun/revdiff/releases/download/v1.13.0"
mkdir -p "$RVH/.tmux/plugins" "$RVB" "$RV/none" "$RV/tmuxtmp" \
    "$RVD" "$RV/pack"
for d in tpm tmux-sensible tmux-yank tmux; do
    mkdir -p "$RVH/.tmux/plugins/$d/.git"
done
# The server row below starts a server under TMUX_TMPDIR, and its socket,
# <dir>/tmux-<uid>/<SUITE_SOCK>, must fit the 107 bytes a socket path can hold. Past that
# tmux says "File name too long", no server starts, and the doctor grades the shell's
# revdiff instead (#766). $RV/tmuxtmp sits under TMPDIR, so a long TMPDIR passes it: then
# a dir under the caller's XDG_RUNTIME_DIR (SUITE_XRD; the suite's own is $STATE, as long
# as TMPDIR), removed with the suite's temp dirs; else the row skips.
# tmux binds the resolved path, so a short symlink to a long TMPDIR is still long
# (#812): measured after `pwd -P`, in bytes. Linux's sun_path holds 108.
RVMAX=107
rv_sockn() {
    local d; d=$(cd "$1" 2>/dev/null && pwd -P) || d=$1
    printf '%s/tmux-%s/%s' "$d" "$(id -u)" "$SUITE_SOCK" | wc -c
}
RVTT="$RV/tmuxtmp"
if [ "$(rv_sockn "$RVTT")" -gt "$RVMAX" ] && [ -n "$SUITE_XRD" ] && [ -d "$SUITE_XRD" ] \
        && [ -w "$SUITE_XRD" ] && RVX=$(mktemp -d "$SUITE_XRD/crv.XXXXXX"); then
    printf '%s\n' "$RVX" >> "$TMPS"; RVTT=$RVX
    # Outside TMPDIR, so only the cleanup list removes it: it must be on it.
    is "the short socket dir made in XDG_RUNTIME_DIR is on the suite's cleanup list" "yes" \
        "$(grep -qxF "$RVX" "$TMPS" && echo yes)"
fi
# One tarball per published name; the checksums file lists them as upstream does.
rvrel() {                     # rvrel [flip]
    local a
    rm -f "$RVD"/*; printf '#!/bin/sh\necho "version: 1.13.0"\n' > "$RV/pack/revdiff"
    chmod +x "$RV/pack/revdiff"
    for a in linux_amd64 linux_arm64; do
        printf '#!/bin/sh\necho "version: 1.13.0 %s"\n' "$a" > "$RV/pack/revdiff"
        ( cd "$RV/pack" && tar -czf "$RVD/revdiff_1.13.0_$a.tar.gz" revdiff )
    done
    ( cd "$RVD" && sha256sum revdiff_1.13.0_*.tar.gz > revdiff_1.13.0_checksums.txt )
    if [ "${1:-}" = flip ]; then
        awk '{ c=substr($0,1,1); print (c=="0" ? "1" : "0") substr($0,2) }' \
            "$RVD/revdiff_1.13.0_checksums.txt" > "$RV/s2" &&
            mv "$RV/s2" "$RVD/revdiff_1.13.0_checksums.txt"
    fi
}
rvbs() {                      # rvbs <extra PATH dir> <args...> -- bootstrap.sh on the fake box
    # RVGH, when a row sets it, is the release host in the file:// tree's place (#1836)
    local p=$1; shift
    env -u TMUX -u TMUX_PANE HOME="$RVH" XDG_BIN_HOME="$RVB" XDG_CONFIG_HOME="$RVH/.config" \
        TMUX_TMPDIR="$RV/tmuxtmp" COCKPIT_GITHUB="${RVGH:-$(file_url "$RVREL")}" \
        PATH="$p:$SHIM:/usr/bin:/bin" "$DIR/bootstrap.sh" "$@" </dev/null 2>&1
}
rvrel
rvbs "$RV/none" >/dev/null
is "bootstrap installs revdiff into \$BIN" "version: 1.13.0" \
    "$("$RVB/revdiff" --version 2>/dev/null | cut -d' ' -f1-2)"
rm -f "$RVB/revdiff"
rvrel flip
rvbs "$RV/none" >/dev/null
is "a checksum mismatch installs nothing" "absent" \
    "$([ -e "$RVB/revdiff" ] && echo present || echo absent)"
rm -rf "$RV"
fi

# --- #246 branch popup: tmux-branch reads cockpit-tui's answer ----------------
# Obsolete fzf blocks deleted by this change: "tmux-branch: usable without
# column(1)", "tmux-branch: builds each row without a fork per branch",
# "tmux-branch: row format is unchanged by the fork removal", "the branch picker
# must not hijack ctrl-n", the `fzrun branch` and "tmux-branch without fzf
# prompts on stderr" rows of the shared fzf theme block, and tmux-branch in the
# --color=16 border loop. They drove fzf or its numbered fallback, which is gone.
br_repo() {                   # br_repo <dir> <bare-remote-dir>
    (
        export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
        git init -q -b main "$1" && cd "$1" || exit 1
        echo main > a; git add a; git commit -q -m init
        git branch old; git branch held; git branch 'feat/$(touch${IFS}x);`id`'
        git branch '#(touch${IFS}F)#{pid}'
        git checkout -q -b conf; echo conf > a; git commit -q -am conf; git checkout -q main
        git init -q --bare "$2"; git remote add origin "$2"
        git branch only-remote; git push -q origin only-remote; git branch -q -D only-remote
        git fetch -q origin
    ) >/dev/null 2>&1
}
br_cur() { git -C "$1" branch --show-current; }

echo "== tmux-branch (#246): the popup's keys switch, track and create =="
if need_tmux "branch popup keys"; then :; else
BRR=$(mktmpd); BRM=$(mktmpd); br_repo "$BRR" "$BRM"
BRS="cockpit-br246-$$"; SOCKS="$SOCKS $BRS"
"$TMUX_REAL" -L "$BRS" -f /dev/null new-session -d -s t -x 100 -y 30 \
    -c "$BRR" >/dev/null 2>&1
BRP=$("$TMUX_REAL" -L "$BRS" list-panes -a -F '#{pane_id}' | head -1)
# A client makes display-message and its kin do something: without one a leak
# through a status message goes nowhere and a test cannot see it.
BRO="cockpit-br246o-$$"; SOCKS="$SOCKS $BRO"
attach_client "$BRO" 100 32 "$BRS" t
brn=0
# Each wait names the row it serves and fails that row at once, with what it waited
# for and the screen (#1325). A wait whose time-out went unread let the next keys go
# to whatever held the pane: one timed-out wait typed the next row's command into an open
# picker and turned eight rows red. A failed row skips its own later checks, and the
# next br_run starts from a fresh shell when the last run did not print BRDONE.
br_wait() {                   # br_wait <pattern>: the pane shows it, or $BRL fails here
    until_cap "$BRS" "$BRP" "$1" && return 0
    bad "$BRL" "the pane showing $1" "$(br_why)"
    return 1
}
# What a timed-out wait saw, for a cause no run has shown yet: the pane's command, the
# processes under its shell and the whole screen.
br_why() {
    local pp
    pp=$("$TMUX_REAL" -L "$BRS" display -p -t "$BRP" '#{pane_pid} #{pane_current_command}')
    printf 'pane pid and command: %s\n' "$pp"
    ps -e -o pid=,ppid=,stat=,args= | awk -v r="${pp%% *}" '
        { pid[NR] = $1; pp[NR] = $2; ln[NR] = $0 }
        END { k[r] = 1
              do { c = 0; for (i = 1; i <= NR; i++) if (!(pid[i] in k) && (pp[i] in k)) { k[pid[i]] = 1; c = 1 } } while (c)
              for (i = 1; i <= NR; i++) if (pid[i] in k) print "process:" ln[i] }'
    br_cap
}
br_fresh() {                  # a new shell in the pane, which has run what was typed to it
    "$TMUX_REAL" -L "$BRS" respawn-pane -k -t "$BRP" -c "$BRR"
    "$TMUX_REAL" -L "$BRS" send-keys -t "$BRP" "echo BRFRESH$brn=\$((40+2))" Enter
    br_wait "*BRFRESH$brn=42*"
}
br_run() {                    # br_run <row>: the script's picker drawn, the list in it
    BRL=$1
    if [ "$brn" -gt 0 ]; then
        case "$(br_cap)" in
            *"BRDONE$brn="[0-9]*) ;;
            *) br_fresh || return 1 ;;
        esac
    fi
    brn=$((brn+1))
    "$TMUX_REAL" -L "$BRS" send-keys -t "$BRP" \
        "'$DIR/scripts/tmux-branch' '$BRR'; echo BRDONE$brn=\$?" Enter
    br_wait '*Find: ▏*1 of [0-9]*'
}
# The filter's frame: the typed text and the count drawn for it, "<sel> of <k>", or
# "0 of <n>" when nothing matches: the picker draws text and count in one frame, so the count is
# the row's own check that the filter matched as it needs, a branch for Enter, none for alt-Enter.
# A row that presses Enter waits for one match ($BR1), as the default takes any count.
BR1='1 of 1'
br_filter() { br_type "$1" && br_wait "*Find: $1▏*${2:-[0-9] of [0-9]}*"; }
br_done() { br_wait "*BRDONE$brn=[0-9]*"; }
br_type() {
    "$TMUX_REAL" -L "$BRS" send-keys -t "$BRP" -l "$1" && return 0
    bad "$BRL" "send-keys to type $1" "tmux refused it"; return 1
}
br_key() {
    "$TMUX_REAL" -L "$BRS" send-keys -t "$BRP" "$@" && return 0
    bad "$BRL" "send-keys to press $*" "tmux refused it"; return 1
}
br_cap()  { "$TMUX_REAL" -L "$BRS" capture-pane -p -J -t "$BRP"; }

if br_run "Enter on a local branch switches to it" && br_filter old "$BR1" && br_key Enter && br_done; then
    is "$BRL" "old" "$(br_cur "$BRR")"
fi
git -C "$BRR" switch -q main

if br_run "Enter on a remote-only branch creates a local one" && br_filter only-remote "$BR1" &&
    br_key Enter && br_done; then
    is "$BRL" "only-remote" "$(br_cur "$BRR")"
    is "and it tracks the remote" "origin/only-remote" \
       "$(git -C "$BRR" rev-parse --abbrev-ref '@{upstream}' 2>/dev/null)"
fi
git -C "$BRR" switch -q main

if br_run "alt-Enter creates the branch named by the filter" && br_filter newbr '0 of [0-9]' &&
    br_key M-Enter && br_done; then
    is "$BRL" "newbr" "$(br_cur "$BRR")"
fi
git -C "$BRR" switch -q main
"$TMUX_REAL" -L "$BRO" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$BRS" kill-server >/dev/null 2>&1
rm -rf "$BRR" "$BRM"
fi

echo "== a name, path or error line never runs as a tmux format (#289) =="
# tmux expands #{...} and #(...) in display-message, run-shell and -T text,
# so a directory, branch or session name like x#(cmd) ran cmd. Every site goes
# through lib/fmt.sh's fesc: the text shows as written and nothing runs.
if need_tmux "format escape"; then :; else
FE="cockpit-fesc-$$"; FEO="cockpit-fesco-$$"; SOCKS="$SOCKS $FE $FEO"; FED=$(mktmpd)
# The payload runs `touch $FEMK`: a path inside a name cannot hold a /.
"$TMUX_REAL" -L "$FE" -f /dev/null new-session -d -s t -x 120 -y 30 -c "$FED" \
    'exec sleep 300' >/dev/null 2>&1
"$TMUX_REAL" -L "$FE" set-environment -g FEMK "$FED/pwned" >/dev/null 2>&1
attach_client "$FEO" 120 32 "$FE" t
FEP=$("$TMUX_REAL" -L "$FE" display-message -p -t t: '#{pane_id}')
FEC=$("$TMUX_REAL" -L "$FE" list-clients -F '#{client_name}' | head -1)
FETMUX="$SOCKDIR/$FE,1,0"
fe_ran() { [ -e "$FED/pwned" ] && echo ran || echo none; }
# A positive control first: the payload does run where tmux expands it. tmux
# kills a #() job when the client that expanded it goes, so this run-shell
# holds its client until the job has landed (or 5 s pass).
"$TMUX_REAL" -L "$FE" \
    run-shell "true '#(touch \"\$FEMK\")'; i=0; while [ ! -e '$FED/pwned' ] && [ \$i -lt 50 ]; do sleep 0.1; i=\$((i+1)); done" >/dev/null 2>&1
until_out ran fe_ran; is "control: an unescaped #() in run-shell runs" "ran" "$(fe_ran)"
rm -f "$FED/pwned"

# shellcheck source=../scripts/lib/fmt.sh
. "$DIR/scripts/lib/fmt.sh"
fe_lit='x#(touch $FEMK) #{session_name} ##{y} #[fg=red] # end'
is "and tmux renders the escaped text as written" "$fe_lit" \
    "$("$TMUX_REAL" -L "$FE" display-message -p -t t: "$(fesc "$fe_lit")")"
# The escaped one, holding its client the same way (2 s): nothing may land.
"$TMUX_REAL" -L "$FE" \
    run-shell "printf '%s' '$(fesc 'rs#(touch $FEMK)')'; i=0; while [ ! -e '$FED/pwned' ] && [ \$i -lt 20 ]; do sleep 0.1; i=\$((i+1)); done" >/dev/null 2>&1

# This row pins what is seen: the client's drawn status line, not the message log, which
# since #1096 holds each # doubled as dmsg sent it. display-time 0 keeps it drawn, and
# stays on for the rest of this block. A message wider than the client is cut, so the
# client grows to the scratch folder's length plus room for both rows' texts past it.
"$TMUX_REAL" -L "$FE" set -g display-time 0 >/dev/null 2>&1
fe_w=$(( ${#FED} + 120 ))
"$TMUX_REAL" -L "$FEO" resize-window -t o -x "$fe_w" >/dev/null 2>&1
until_out "$fe_w" "$TMUX_REAL" -L "$FE" list-clients -F '#{client_width}'
fe_seen() { "$TMUX_REAL" -L "$FEO" capture-pane -p -t o 2>/dev/null; }
# review-fleet: the session dir in "can't write to" (XDG_STATE_HOME is a file).
FES="$FED/st##y#[z#(touch \$FEMK)"; : > "$FES"
TMUX=$FETMUX XDG_STATE_HOME=$FES REVIEW_PANE_ID=$FEP REVIEW_CLIENT=$FEC "$DIR/scripts/tmux-review" \
    </dev/null >/dev/null 2>&1
# This row pins what is seen, as the one above: it waits for its own message drawn.
until_cap "$FEO" o "*cockpit: no review, can't write to $FES/*"
case "$(fe_seen)" in
    *"cockpit: no review, can't write to $FES/"*) \
            ok "review-fleet's could-not-create message shows the path literally" ;;
    *) bad "review-fleet's could-not-create message shows the path literally" \
            "cockpit: no review, can't write to $FES/..." "$(fe_seen | grep -F 'cockpit:' | tail -1)" ;;
esac

# --request: the popup's -T is a format, so a repo folder named x#(touch $FEMK)#S goes through
# fesc. A stub tmux keeps the title it is given and opens no popup; this server draws it.
FERQ="$FED/x#(touch \$FEMK)#S"; mkdir -p "$FERQ" "$FED/rqbin" "$FED/rqst"
( cd "$FERQ" && git init -q -b main . && printf 'a\n' > f && git add f \
  && git -c user.name=t -c user.email=t@t commit -qm i && printf 'a\nb\n' > f ) >/dev/null 2>&1
ferp=$("$TMUX_REAL" -L "$FE" new-window -d -t t: -P -F '#{pane_id}' -c "${FERQ//#/##}" \
    'exec -a claude bash' 2>/dev/null)
pane_runs "$FE" "$ferp" bash claude
cat > "$FED/rqbin/tmux" <<FERQEOF
#!/bin/sh
case "\$1" in
    display-popup) p=; for a; do [ "\$p" = -T ] && printf '%s' "\$a" > "$FED/rqtitle"; p=\$a; done; exit 0 ;;
esac
exec "$TMUX_REAL" -L "$FE" "\$@"
FERQEOF
chmod +x "$FED/rqbin/tmux"
PATH="$FED/rqbin:$PATH" XDG_STATE_HOME="$FED/rqst" "$DIR/scripts/tmux-review" --request "$ferp" \
    </dev/null >/dev/null 2>&1
ferr=$(git -C "$FERQ" rev-parse --show-toplevel)
is "tmux-review --request: the popup title shows a # in the repo path as written, and runs nothing (#329)" \
   " Review#[nobold]  requested · ${ferr/#"$HOME/"/\~/} |none" \
   "$("$TMUX_REAL" -L "$FE" display-message -p -t t: "$(cat "$FED/rqtitle" 2>/dev/null)")|$(fe_ran)"

# The menu's Rename window and Name this pane stage the typed name in @cockpit_rename_to and run
# tmux-rename (#1096). rename-window expands a format in the name, and the pane row's refusal
# is a message: a bare #( in the name must run no touch.
# shellcheck disable=SC2016  # $FEMK is the #( job's, read from the server's environment
fe_nm='w#(touch $FEMK)'
fe_msg="cockpit: not renamed. Use up to 32 letters, digits, - _ or /, and start with a letter or digit"
"$TMUX_REAL" -L "$FE" set -g @cockpit_rename_to "$fe_nm" >/dev/null 2>&1
TMUX=$FETMUX "$DIR/scripts/tmux-rename" window \
    "$("$TMUX_REAL" -L "$FE" display-message -p -t t: '#{window_id}')" </dev/null >/dev/null 2>&1
"$TMUX_REAL" -L "$FE" set -g @cockpit_rename_to "$fe_nm" >/dev/null 2>&1
TMUX=$FETMUX "$DIR/scripts/tmux-rename" pane "$FEP" \
    "$("$TMUX_REAL" -L "$FE" list-clients -F '#{client_name}' | head -1)" </dev/null >/dev/null 2>&1
until_cap "$FEO" o "*$fe_msg*"
is "a name typed into Rename window or Name this pane shows as written, and neither it nor its message runs anything (#1096)" \
   "$fe_nm|1|none" \
   "$("$TMUX_REAL" -L "$FE" display-message -p -t t: '#{window_name}')|$(fe_seen |
       grep -cF -- "$fe_msg")|$(fe_ran)"
unset fe_nm fe_msg

# Nothing above ran the payload. The run-shell is the one tmux would run, and
# it went first; this control proves the job finished before the check.
"$TMUX_REAL" -L "$FE" run-shell "touch '$FED/after'" >/dev/null 2>&1
until_out yes sh -c "[ -e '$FED/after' ] && echo yes"
is "and no payload ran" "none" "$(fe_ran)"
"$TMUX_REAL" -L "$FEO" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$FE" kill-server >/dev/null 2>&1
rm -rf "$FED"
fi

echo "== settings check names each wrong value, two keys on one letter and a misspelt name (#3119) =="
if need_tmux "settings check"; then :; else
SEK="cockpit-set-$$"; SOCKS="$SOCKS $SEK"; SED=$(cd -P "$(mktmpd)" && pwd); mkdir -p "$SED/state"
sek() { "$TMUX_REAL" -L "$SEK" "$@"; }
HOME="$SED" XDG_STATE_HOME="$SED/state" COCKPIT_NO_AUTOSTART=1 \
    fresh_server -L "$SEK" -f /dev/null -- -d -s s -x 120 -y 30 -c "$SED" 'exec sleep 300'
sek run-shell "$DIR/cockpit.tmux" >/dev/null 2>&1
SEE="$(sek display -p '#{socket_path},#{pid},0')"
se_check() { HOME="$SED" TMUX="$SEE" "$COCKPIT_TUI_BIN" settings check 2>&1; }
is "a load with nothing set gives no line, so no option of cockpit's own is called misspelt" \
    "loaded 0:" "$(sek show -gqv @cockpit_fmt_v | grep -q . && printf loaded; r=$(se_check); echo " $?:$r")"
for se_o in 'panel_mode phone' 'trace yes' 'switch Auto' 'warn_5h 300' 'panel_key a b' 'statusbar no' \
    'panl_key x' 'board_key s'; do sek set -g "@cockpit_${se_o%% *}" "${se_o#* }"; done
is "each wrong value is named, the misspelt name with the nearest one, and a wrong trace word fails" \
    "fail trace,warn board_key,warn panel_key,warn panel_mode,warn panl_key,warn statusbar,warn switch,warn warn_5h, 1" \
    "$(se_check | cut -f1,2 | tr '\t' ' ' | sed 's/@cockpit_//' | sort | tr '\n' ',') \
$(se_check | grep -c 'panl_key.*the nearest is @cockpit_panel_key, which has a value')"
is "tmux's mouse, status bar and window names are named when off, the last two only while cockpit has them" \
    "warn automatic-rename,warn mouse,warn status, warn mouse, warn mouse," "$(
    names() { se_check | cut -f1,2 | tr '\t' ' ' | grep -xE 'warn (mouse|status|automatic-rename)' | sort | tr '\n' ','; }
    sek set -g mouse off \; set -g status off \; set -g automatic-rename off; names; printf ' '
    sek set -g automatic-rename-format mine \; set -g status 2; names; printf ' '
    sek set -g status off \; set -g @cockpit_statusbar off; names)"
sek set -gu mouse \; set -gu status \; set -gu @cockpit_statusbar
# tui-fetch judges a pin's version. The tags are far above any floor it will have
is "and a pinned tag is wrong for the check just when tui-fetch refuses it" "" "$(
    for v in cockpit-tui-v{99.0.0,99.0.1-rc.4,99.1.2-rc.1.x-y,0.8,x} latest 0.8; do
        sek set -g @cockpit_tui_version "$v"
        HOME="$SED" TMUX="$SEE" COCKPIT_TUI_OFFLINE=1 "$DIR/scripts/tui-fetch" >/dev/null 2>&1; a=$?
        [ "$a" = "$(se_check | grep -c tui_version)" ] || echo "$v"
    done)"
sek set -gu @cockpit_tui_version
is "a colour is wrong where the bar or the screens do not draw it, and names of an older cockpit give no line" \
    "thm_fg,thm_needs,thm_surface," "$(
    sek set -g @cockpit_wait_after 1 \; set -g @cockpit_agents_made '' \; set -g @thm_bg Default \; \
        set -g @thm_bg_light AliceBlue \; set -g @thm_surface ffffff \; set -g @thm_fg red \; set -g @thm_needs '#fff'
    se_check | cut -f2 | grep -v '_mode\|trace\|switch\|warn_5h\|_key\|statusbar' | tr -d '@' | sort | tr '\n' ',')"
# and the agents list by the load
is "and an agents list is wrong for the check just when the load refuses it" "" "$(
    for v in '^(claude|a.b)$' claude '^()$' '^(a*b)$'; do
        sek set -g @cockpit_agents "$v"; sek run-shell "$DIR/cockpit.tmux" >/dev/null 2>&1
        a=$(sek show -gqv @cockpit_fix_hint | grep -c '@cockpit_agents is wrong')
        [ "$a" = "$(se_check | grep -c 'cockpit_agents')" ] || echo "$v"
    done)"
end_block "$SED" -L "$SEK"
unset SEK SED SEE se_o; unset -f sek se_check
fi

echo "== a saved setting wins over tmux.conf after a reload and a restart, set and reset change one, a broken file changes nothing, and an import gives back what was exported (#3129, #3166) =="
if need_tmux "a saved setting"; then :; else
KEP="cockpit-kep-$$"; SOCKS="$SOCKS $KEP"; KED=$(cd -P "$(mktmpd)" && pwd); mkdir -p "$KED/state" "$KED/.config/tmux-cockpit"
KEF="$KED/.config/tmux-cockpit/settings.json"; chmod 700 "$KED/.config/tmux-cockpit"
ke() { "$TMUX_REAL" -L "$KEP" "$@"; }
ke_conf() { printf 'set -g @cockpit_panel_key %s\nrun-shell "%s"\n' "$1" "$DIR/cockpit.tmux" > "$KED/conf"; }
ke_save() { (umask 077; printf '%s' "$1" > "$KEF"); }
ke_start() {
    HOME="$KED" XDG_STATE_HOME="$KED/state" COCKPIT_NO_AUTOSTART=1 \
        fresh_server -L "$KEP" -f "$KED/conf" -- -d -s s -x 120 -y 30 -c "$KED" 'exec sleep 300'
    until_out '?*' ke show -gqv @cockpit_fmt_v
}
ke_is() { printf '%s|%s|%s' "$(ke show -gqv @cockpit_panel_key)" "$(ke show -gqv @cockpit_md_view)" "$(ke show -gqv @cockpit_editor)"; }
# shellcheck disable=SC2016  # the editor's value is text, which nothing may run
ke_ed='ed #(touch '"$KED"'/ran) $(touch '"$KED"'/ran);'
ke_conf g
ke_save '{"schema":1,"set":{"@cockpit_panel_key":"F9","@cockpit_md_view":"off","@cockpit_editor":"'"$ke_ed"'",
    "@cockpit_panel_mode":"phone","@cockpit_tui_fetch":"on","@cockpit_panl_key":"x"}}'
ke_start
is "a start gives each saved value, as text that nothing runs, and binds the saved key" "F9|off|$ke_ed|1|" \
    "$(ke_is)|$(ke list-keys -T prefix F9 | grep -c cockpit)|$(ls "$KED/ran" 2>/dev/null)"
is "and leaves out and names a wrong value, a download setting and a misspelt name" \
    "@cockpit_panel_mode is \"phone\", use auto, pc or tablet · @cockpit_panl_key is no setting of cockpit · @cockpit_tui_fetch is only for tmux.conf|||" \
    "$(ke show -gqv @cockpit_fix_hint | sed 's/.*settings.json: //')|$(for o in panel_mode tui_fetch panl_key; do ke show -gqv "@cockpit_$o"; printf '|'; done | tr -d '\n' | cut -c2-)"
ke_conf h; ke source-file "$KED/conf"
is "a reload of a changed tmux.conf keeps them" "F9|off|$ke_ed" "$(ke_is)"
ke_start
is "and so does a restart" "F9|off|$ke_ed" "$(ke_is)"
ke source-file "$KED/conf"
ke_save '{"schema":1,"set":{}}'; ke run-shell "$DIR/cockpit.tmux"
is "a value taken out of the file gives tmux.conf's back, or none" "h|||" "$(ke_is)|$(ke show -gqv @cockpit_saved)"
ke_save '{"schema":1,"set":{"@cockpit_panel_key":"F9"}}'; ke run-shell "$DIR/cockpit.tmux"
for ke_v in '{"schema":1,"set":{"@cockpit_panel_key":"F8"}|it is no JSON, line 1' \
    '{"schema":2,"set":{"@cockpit_panel_key":"F8"}}|a newer cockpit wrote it'; do
    ke_save "${ke_v%|*}"; ke run-shell "$DIR/cockpit.tmux"
    is "a file that does not count changes nothing, stays as it is, and the load says why: ${ke_v##*|}" \
        "F9|${ke_v##*|}|${ke_v%|*}" "$(ke show -gqv @cockpit_panel_key)|$(ke show -gqv @cockpit_fix_hint | sed 's/.* counts: //')|$(cat "$KEF")"
done
ke_save '{"schema":1,"set":{"@cockpit_panel_key":"F8"}}'; chmod 620 "$KEF"; ke run-shell "$DIR/cockpit.tmux"
is "nor does one that others can write" "F9|1" \
    "$(ke show -gqv @cockpit_panel_key)|$(ke show -gqv @cockpit_fix_hint | grep -c 'other users can write it')"
rm "$KEF"; ke run-shell "$DIR/cockpit.tmux"
KEE="$(ke display -p '#{socket_path},#{pid},0')"
ke_do() { HOME="$KED" XDG_STATE_HOME="$KED/state" TMUX="$KEE" "$COCKPIT_TUI_BIN" settings "$@" 2>&1; echo "$?"; }
ke_key() { until_out '*cockpit*' ke list-keys -T prefix "$1"; printf '%s' "$(ke show -gqv @cockpit_panel_key):$(ke list-keys -T prefix "$1" 2>/dev/null | grep -c cockpit)"; }
rmdir "$KED/.config/tmux-cockpit"
(for o in icons/ascii panel_effort/high warn_5h/30 md_view/off; do ke_do set "@cockpit_${o%/*}" "${o#*/}" >/dev/null & done; wait)
is "the first four changes, at once and with no folder yet, are all saved" 4 "$(grep -c '"@cockpit' "$KEF")"
is "settings set saves a value, and its key works at once" "Panel: F9. 0|F9:1|600" \
    "$(ke_do set @cockpit_panel_key F9 | sed 's/ It counts.*//' | paste -sd' ')|$(ke_key F9)|$(stat -c %a "$KEF")"
ke_v=$(cat "$KEF")
is "a wrong value, a taken key, a download setting and a command not shown yet are not saved" "1 1 1 3 |same" \
    "$(for o in 'panel_mode phone' 'board_key s' 'tui_fetch on' 'editor vim'; do
        ke_do set "@cockpit_${o% *}" "${o#* }" | tail -1; done | tr '\n' ' ')|$([ "$ke_v" = "$(cat "$KEF")" ] && echo same)"
is "a reset is refused when the key it brings back is another setting's by now" \
    'nothing changed: @cockpit_panel_key is on "h", as @cockpit_board_key is, so only one of them works 1|F9:1' \
    "$(ke_do set @cockpit_board_key h >/dev/null; ke_do reset @cockpit_panel_key | paste -sd' ')|$(ke_key F9)"
ke_do reset @cockpit_board_key >/dev/null
is "settings reset lists each saved value and what it goes back to, and changes nothing" "@cockpit_panel_key F9 h tmux.conf|5" \
    "$(ke_do reset | grep panel_key | tr '\t' ' ')|$(grep -c '"@cockpit' "$KEF")"
is "with a name it gives that one tmux.conf's value back, and its key works" "Panel: back to the value of tmux.conf, h. 0|h:1|4" \
    "$(ke_do reset @cockpit_panel_key | sed 's/ It counts.*//' | paste -sd' ')|$(ke_key h)|$(grep -c '"@cockpit' "$KEF")"
ke_do set --shown @cockpit_editor 'code --wait' >/dev/null; ke_do export "$KED/out.json" >/dev/null
ke_do reset @cockpit_md_view @cockpit_editor >/dev/null; ke_v=$(ke_is)
KEI=$(ke new-window -dP -F '#{pane_id}' -t s: "\"$COCKPIT_TUI_BIN\" settings import \"$KED/out.json\"; exec sleep 300")
until_out '*Take this command*' ke capture-pane -p -t "$KEI"; ke_v="$ke_v $(ke_is)"
ke send-keys -t "$KEI" y Enter; until_out '*Import 2 settings*' ke capture-pane -p -t "$KEI"; ke_v="$ke_v $(ke_is)"
ke send-keys -t "$KEI" y Enter; until_out '*It counts*' ke capture-pane -p -t "$KEI"
is "an import of the exported settings gives them back after a reset, the command by its own yes, and nothing before both" \
    "h|| h|| h|| h|off|code --wait" "$ke_v $(ke_is)"
# list-keys takes this value as its -F, whose format runs the job (#3173)
ke_bad="-F#(touch $KED/ran)"; printf '{"schema":1,"set":{"@cockpit_panel_key":"%s"}}' "$ke_bad" > "$KED/bad.json"
ke_v=$(ke_do import "$KED/bad.json" | grep -c 'left out: @cockpit_panel_key is'); sleep 0.5; ke_v="$ke_v$(ls "$KED/ran" 2>/dev/null)"
ke_v="$ke_v $(ke_do set @cockpit_panel_key "$ke_bad" | tail -1)"; sleep 0.5; ke_v="$ke_v$(ls "$KED/ran" 2>/dev/null)"
ke_save "$(cat "$KED/bad.json")"; ke run-shell "$DIR/cockpit.tmux"; sleep 0.5; ke_v="$ke_v load$(ls "$KED/ran" 2>/dev/null)"
ke set -g @cockpit_panel_key "$ke_bad"; ke_v="$ke_v $(ke_do check | grep -c '@cockpit_panel_key.*is ')"; sleep 0.5
ke run-shell "$DIR/cockpit.tmux"; sleep 0.5
is "a key that tmux would read as a format is refused by an import, set, the load and the check, and runs nowhere" \
    "1 1 load 1|" "$ke_v|$(ls "$KED/ran" 2>/dev/null)"
end_block "$KED" -L "$KEP"
unset KEP KED KEF KEE KEI ke_ed ke_bad ke_v; unset -f ke ke_conf ke_save ke_start ke_is ke_do ke_key
fi

echo "== the menu's Settings row opens every setting, typing finds one, Enter changes and resets it, and Check all fixes one at a time (#3130, #3133, #3137) =="
if need_tmux "the settings screen"; then :; else
SST="cockpit-sst-$$"; SSO="cockpit-sso-$$"; SSP="cockpit-ssp-$$"; SOCKS="$SOCKS $SST $SSO $SSP"; SSD=$(cd -P "$(mktmpd)" && pwd); mkdir -p "$SSD/state"
sst() { "$TMUX_REAL" -L "$SST" "$@"; }
sso() { "$TMUX_REAL" -L "$SSO" "$@"; }
printf 'set -g @cockpit_warn_5h 20\nset -g @cockpit_panel_mode tablet\nrun-shell "%s"\n' "$DIR/cockpit.tmux" > "$SSD/conf"
# no real claude is asked about its mods
mkdir "$SSD/bin"; printf '#!/bin/sh\nexit 1\n' > "$SSD/bin/claude"; chmod +x "$SSD/bin/claude"
ss_start() {
    # with no colour the lit button has a mark, which a plain capture shows
    NO_COLOR=1 HOME="$SSD" XDG_STATE_HOME="$SSD/state" PATH="$SSD/bin:$PATH" COCKPIT_NO_AUTOSTART=1 \
        fresh_server -L "$SST" -f "$SSD/conf" -- -d -s s -x 100 -y 34 -c "$SSD" 'exec sleep 300'
    until_out '?*' sst show -gqv @cockpit_menu_bound
}
ss_start
attach_client "$SSO" 100 34 "$SST" s
sso send-keys C-b a; until_cap "$SSO" o '*Settings…*(s)*'
sso send-keys s; until_cap "$SSO" o '*▾ Changed by you 2*\* Warn at, 5 hours *▸ Accounts 4 *1 changed*'
sso send-keys Down Down Down; until_cap "$SSO" o '*▎  ▸ Keys 13*'
sso send-keys Right; until_cap "$SSO" o '*▾ Keys 13*Menu *'
is "→ opens the group with the light on it" 1 "$(sso capture-pane -p | grep -c '▾ Keys 13')"
sso send-keys Left; until_cap "$SSO" o '*▸ Keys 13*'
sso send-keys 5h; until_cap "$SSO" o '*Find: 5h*1 of 1*'
is "the row found shows its value, and the lines below where it comes from, its default and what it takes" "1,1,1,1," "$( {
    ss_c=$(sso capture-pane -p)
    grep -cE '\* Warn at, 5 hours +80% used' <<<"$ss_c"; grep -c 'Now       80% used (from tmux.conf)' <<<"$ss_c"
    grep -c 'Default   90% used' <<<"$ss_c"; grep -c 'Allowed   a whole number from 0 to 100' <<<"$ss_c"; } | tr '\n' ',')"
# the first Enter opens the box, and the ones held after it change nothing
sleep 1
for _ in 1 2 3 4 5 6 7 8; do sso send-keys Enter; sleep 0.1; done
until_cap "$SSO" o '*▸ Save *Go back*'; sleep 1
is "a held Enter opens the box and saves nothing" "none" "$(cat "$SSD/.config/tmux-cockpit/settings.json" 2>/dev/null || echo none)"
sso send-keys C-u 35 Enter; until_cap "$SSO" o '*Warn at, 5 hours: 35% used*'
ss_start
is "a value changed on the screen is there after a restart, and the 35% used typed there is 65% left in the option" 65 "$(sst show -gqv @cockpit_warn_5h)"
HOME="$SSD" XDG_STATE_HOME="$SSD/state" TMUX="$(sst display-message -p '#{socket_path},#{pid},0')" \
    "$COCKPIT_TUI_BIN" settings set @cockpit_warn_7d 25 >/dev/null 2>&1
"$TMUX_REAL" -L "$SSO" kill-server 2>/dev/null; SSO=$SSP
attach_client "$SSO" 40 24 "$SST" s
sso send-keys C-b a; until_cap "$SSO" o '*Settings…*(s)*'
sso send-keys s; until_cap "$SSO" o '*▾ Changed by you 3*'
sso send-keys _warn_5h; until_cap "$SSO" o '*Find: _warn_5h*▎*Warn at, 5 hours*'; sleep 1
sso send-keys Tab Enter; until_cap "$SSO" o '*back to*'
is "and Reset gives back the one of tmux.conf" 20 "$(sst show -gqv @cockpit_warn_5h)"
sso send-keys C-u; until_cap "$SSO" o '*▎  ▾ Changed by you 3*'; sleep 1
sso send-keys Tab Tab Enter; until_cap "$SSO" o '*▸ Export*'; sleep 1
sso send-keys Enter; until_cap "$SSO" o '*▸ Write it*'; sleep 1
sso send-keys Enter; until_cap "$SSO" o '*settings written*'; sleep 1
sso send-keys Tab Tab Enter; until_cap "$SSO" o '*▸ Export*'; sleep 1
sso send-keys Tab Tab Enter; until_cap "$SSO" o '*Reset them*'; sleep 1
sso send-keys Tab Enter; until_cap "$SSO" o '*▾ Changed by you 2*'
is "Reset them works with the light on a group" "" "$(sst show -gqv @cockpit_warn_7d)"
sleep 1; sso send-keys Tab Tab Enter; until_cap "$SSO" o '*▸ Export*'; sleep 1
sso send-keys Tab Enter; until_cap "$SSO" o '*▸ Go on*'; sleep 1
sso send-keys Enter; until_cap "$SSO" o '*Warn at, week: 97% used to 75% used*▸ No, go back*'; sleep 1
sso send-keys Tab Enter; until_cap "$SSO" o '*▾ Changed by you 3*'
is "More exports the changed settings and imports them again after a reset of all" 25 "$(sst show -gqv @cockpit_warn_7d)"
sleep 1; sso send-keys Tab Tab Enter; until_cap "$SSO" o '*▸ Export*'; sleep 1
sso send-keys Tab Tab Enter; until_cap "$SSO" o '*Reset them*'; sleep 1
sso send-keys Tab Enter; until_cap "$SSO" o '*▾ Changed by you 2*'
sst set -g @cockpit_trace yes \; set -g @cockpit_panl_key g \; set -g @cockpit_switch Auto
sleep 1; sso send-keys Tab Enter; until_cap "$SSO" o '*▾ Problems 3*'
is "Check all names each problem and changes nothing" "3 problems,yes" \
    "$(sso capture-pane -p | grep -o '3 problems'),$(sst show -gqv @cockpit_trace)"
sso send-keys Down; until_cap "$SSO" o '*▸ Use the default*'; sleep 1
sso send-keys Tab Tab Enter; until_cap "$SSO" o '*▸ Check again*'
is "Check all from a problem keeps its button lit" 1 "$(sso capture-pane -p | grep -c '▸ Check again')"
sso send-keys Down; sleep 1; sso send-keys Enter; until_cap "$SSO" o '*▾ Problems 2*'
is "and an Enter fixes the first one alone" "errors,g,Auto" \
    "$(sst show -gqv @cockpit_trace),$(sst show -gqv @cockpit_panl_key),$(sst show -gqv @cockpit_switch)"
# another client takes a setting out of its group while its words are open: they stay about that setting
sst set -g @cockpit_panel_effort high
sso send-keys Home; sleep 1; sso send-keys Tab Enter; sleep 1
sso send-keys Down Down Down Right; until_cap "$SSO" o '*▾ Changed by you*Panel effort*'
sso send-keys Down; until_cap "$SSO" o '*▎  ● Panel effort*'; sleep 1
sso send-keys Enter; until_cap "$SSO" o '*▎ high*'
sso send-keys Up Up; until_cap "$SSO" o '*▎ low*'; sst set -gu @cockpit_panel_effort; sleep 1
sso send-keys Enter; until_cap "$SSO" o '*another value by now*'; sleep 1
sso send-keys Enter; until_cap "$SSO" o '*Panel effort: low*'
is "a second Enter after a refused one saves the setting of the open view, not the next one" "low,Auto" \
    "$(sst show -gqv @cockpit_panel_effort),$(sst show -gqv @cockpit_switch)"
# the Enter with the PgDn that shows the end of a command was not meant for the Save that comes there
sleep 1; sso send-keys cockpit_editor; until_cap "$SSO" o '*Find: cockpit_editor*▎*Editor*'; sleep 1
sso send-keys Enter; until_cap "$SSO" o '*▸ Go on*'
sso send-keys -l "vim $(printf '%0700d' 7)"; sso send-keys Enter; until_cap "$SSO" o '*Read to its end first*'; sleep 1
sso send-keys PageDown PageDown PageDown Enter; until_cap "$SSO" o '*▸ Save this command*'; sleep 0.5
is "Save comes at the end of a command, and an Enter sent before it was seen saves nothing" "1," \
    "$(sso capture-pane -p | grep -c 'Save this command'),$(sst show -gqv @cockpit_editor)"
# Claude Code's settings.json with one hook of cockpit gone, beside a hook and a status line of the user's own
mkdir "$SSD/.claude"; SSF="$SSD/.claude/settings.json"
printf '{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"mine --token sk-ant-api03-madeupmadeupmadeupmadeup"}]}]},"statusLine":{"type":"command","command":"my-line"}}\n' > "$SSF"
HOME="$SSD" CLAUDE_CONFIG_DIR='' "$DIR/install.sh" --hooks --only=hooks >/dev/null 2>&1
ss_all=$(jq -cS . "$SSF"); jq 'del(.hooks.SubagentStop)' "$SSF" > "$SSD/less"; cat "$SSD/less" > "$SSF"; rm -f "$SSF".bak-*
for _ in 1 2 3 4 5 6; do
    sso capture-pane -p | grep -q '[┌╭]─' || break   # the popup, whichever view its border names
    sso send-keys Escape; sleep 0.7
done
sso send-keys C-b a; until_cap "$SSO" o '*Settings…*(s)*'
sso send-keys s; until_cap "$SSO" o '*Find: *in all*'
sso send-keys hooks; until_cap "$SSO" o '*! Hooks *▸ Show the change*'; sleep 1
sso send-keys Enter; until_cap "$SSO" o '*Repair it *▸ No, go back*'
is "a hook of cockpit that is gone from Claude Code is named, and the look at its repair writes nothing" "$(cat "$SSD/less")" "$(cat "$SSF")"
sleep 1; sso send-keys Tab Enter; until_cap "$SSO" o '*backup: *'
is "a yes puts it back, keeps a copy, and leaves every entry of the user's own" "$ss_all|1" \
    "$(jq -cS . "$SSF")|$(find "$SSD/.claude" -name 'settings.json.bak-*' | wc -l)"
end_block "$SSD" -L "$SST" -L "$SSO"
unset SST SSO SSP SSD SSF ss_c ss_all; unset -f sst sso ss_start
fi

echo "== a claude names its own pane (#3064) =="
# Two stand-ins, a script whose bash is a copy named claude, each in a pane of a private server. Each
# sends its SessionStart, runs the lines of its fifo as a claude's Bash tool would, and sends its
# SessionEnd at end, through the real agent-state and cockpit-msg.
if need_tmux "a claude names its own pane"; then :; else
OWN="cockpit-own-$$"; SOCKS="$SOCKS $OWN"; OWD=$(cd -P "$(mktmpd)" && pwd); mkdir -p "$OWD/sh" "$OWD/state"
git init -q -b main "$OWD/w"
cp /bin/bash "$OWD/sh/claude"; mkdir "$OWD/bin"
# each tmux that a SessionEnd starts, one line in calls
printf '#!/bin/sh\nprintf "%%s\\n" "$*" | tr "\\n" " " >> %s\necho >> %s\nexec %s "$@"\n' "$(tq "$OWD/calls")" "$(tq "$OWD/calls")" "$(tq "$TMUX_REAL")" > "$OWD/bin/tmux"; chmod +x "$OWD/bin/tmux"
cat > "$OWD/claude" <<OWEOF
#!$OWD/sh/claude
n=\${TMUX_PANE#%}; export HOME="$OWD" XDG_STATE_HOME="$OWD/state" COCKPIT_TUI_BIN=$(tq "$COCKPIT_TUI_BIN")
hk() { printf '{"hook_event_name":"%s","session_id":"0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6%s","cwd":"$OWD/w"%s}' "\$2" "\${v:-\$n}" "\$3" |
    CLAUDE_CODE_MESSAGING_SOCKET="$OWD/s.\$n" CLAUDE_PID=\$\$ $(tq "$DIR/scripts/agent-state") "\$1"; }
hk session SessionStart ',"source":"startup"' > "$OWD/note.\$n" 2>&1
mkfifo "$OWD/in.\$n"
while read -r c d; do
    [ "\$c" = prompt ] && { hk session UserPromptSubmit ',"prompt":"x","permission_mode":"auto"' 2>&1 | grep -c 'branch has changed' > "$OWD/out.\$n"; continue; }
    [ "\$c" = ask ] && { hk session UserPromptSubmit ",\"prompt\":\"x\",\"permission_mode\":\"\${d:-auto}\"" 2>&1 | grep -c 'Cockpit:' > "$OWD/out.\$n"; continue; }
    [ "\$c" = line ] && { hk session UserPromptSubmit ',"prompt":"x","permission_mode":"auto"' 2>/dev/null | jq -r .hookSpecificOutput.additionalContext > "$OWD/out.\$n"; continue; }
    [ "\$c" = nums ] && { CLAUDE_PID=\$\$ $(tq "$DIR/scripts/cockpit-msg") name Potter 'Draws the cart' \$d 2>&1 | tr '\n' + > "$OWD/out.\$n"; continue; }
    v=
    [ "\${c%?}" = title ] && { v=\${c#title}; hk session \$d > "$OWD/said.\$n" 2>&1
        r=\$(grep -o 'sessionTitle":"[^"]*' "$OWD/said.\$n" || echo '":"-'); grep -q '"systemMessage":"cockpit: ' "$OWD/said.\$n" && r="\$r!"
        echo "\${r##*\"}" > "$OWD/out.\$n"; continue; }
    [ "\$c" = note ] && { hk session SessionStart ',"source":"compact"' > "$OWD/said.\$n" 2>&1; echo noted > "$OWD/out.\$n"; continue; }
    [ "\$c" = stop ] && { hk sub-reconcile Stop ',"stop_hook_active":false' >/dev/null 2>&1; echo "stop:\$?" > "$OWD/out.\$n"; continue; }
    # a verb of its mod or its shell, with what the test left in j as its stdin
    [ "\$c" = msg ] && { set -- \$d; r=\$1; shift
        CLAUDE_PID=\$\$ $(tq "$DIR/scripts/cockpit-msg") "\$r" --session 0b5e7c1a3f2d4e8b9a6c1d2e3f4a5b6\$n "\$@" < "$OWD/j" > "$OWD/said.\$n" 2>&1; echo \$? > "$OWD/out.\$n"; continue; }
    [ "\$c" = end ] && { PATH="$OWD/bin:\$PATH" hk sub-end SessionEnd ",\"reason\":\"\${d:-prompt_input_exit}\"" >/dev/null 2>&1; echo ended > "$OWD/out.\$n"; }
    [ "\$c" = end ] || { r=\$(CLAUDE_PID=\$\$ $(tq "$DIR/scripts/cockpit-msg") name "\$c" \${d:+"\$d"} 2>/dev/null); echo "\${r/\$'\n'/+}:\$?" > "$OWD/out.\$n"; }
done <> "$OWD/in.\$n"
OWEOF
chmod +x "$OWD/claude"
"$TMUX_REAL" -L "$OWN" -f /dev/null new-session -d -s t -x 120 -y 40 -c "$OWD" "exec $OWD/claude" >/dev/null 2>&1
"$TMUX_REAL" -L "$OWN" split-window -d -t t: -c "$OWD" "exec $OWD/claude" >/dev/null 2>&1
ow_say() {                    # <pane number> <the words of a line for its fifo> -> what it answered
    rm -f "$OWD/out.$1"
    until_out yes sh -c "[ -p '$OWD/in.$1' ] && echo yes"
    printf '%s\n' "${*:2}" > "$OWD/in.$1"
    until_out '*?*' cat "$OWD/out.$1"
    cat "$OWD/out.$1" 2>/dev/null
}
ow_names() { "$TMUX_REAL" -L "$OWN" list-panes -s -t t -F '#{@cockpit_role}#{@cockpit_desc}' 2>/dev/null | tr '\n' ,; }
ow_got="$(ow_say 0 Builder 'a#[fg=red]b "#(touch ran)"') $(ow_say 1 Builder sells)$(ow_say 1 Builder)"
ow_got="$ow_got $(ow_say 0 prompt)"; git -C "$OWD/w" symbolic-ref HEAD refs/heads/other
ow_got="$ow_got$(ow_say 0 prompt)$(ow_say 0 prompt)"
# a prompt asks after a description of 30 minutes or with no time, once, and after a fresh one not
ow_at() { "$TMUX_REAL" -L "$OWN" set-option -p -t %0 @cockpit_desc_at "$(($(date +%s) - $1))"; ow_say 0 ask "${@:2}"; }
ow_old="$(ow_say 0 ask) $(ow_at 1700) $(ow_at 1800)$(ow_say 0 ask) "
# nor in a mode where Claude Code would ask the user for the command, or refuse it, or one it does not name
for ow_i in default acceptEdits plan dontAsk other; do ow_old="$ow_old$(ow_at 1800 "$ow_i")"; done
ow_old="$ow_old$(ow_say 0 ask bypassPermissions) "
"$TMUX_REAL" -L "$OWN" set-option -pu -t %0 @cockpit_desc_at; ow_old="$ow_old$(ow_say 0 ask)$(ow_say 0 ask)"
ow_old="$ow_old $(ow_say 0 Builder "$(printf %046d 0)")$(ow_say 1 Builder2 "$(printf %045d 0)" | tail -c 3)"; ow_say 1 Builder sells >/dev/null
is "a prompt reminds a claude once of a description that is 30 minutes old or has no time, only in a mode that runs the command without asking, and a new one has up to 45 columns" \
   "0 0 10 000001 10 :1:0" "$ow_old"
TMUX=$("$TMUX_REAL" -L "$OWN" display-message -p '#{socket_path},#{pid},0') "$COCKPIT_TUI_BIN" name %1 api >/dev/null 2>&1
ow_got="$ow_got $(ow_say 1 Work sells) $(ow_names)"
OWI=0b5e7c1a3f2d4e8b9a6c1d2e3f4a5b6; : > "$OWD/j"
ow_msg() { ow_say "$1" "msg ${*:2}" >/dev/null; sed -E "s/[0-9a-f]{32}/ID/g; s|$OWD|D|g" "$OWD/said.$1"; }
ow_send() { printf '{"action":"send","to":"%s","summary":"%s","body":"%s"}' "$2" "${3:-hi}" "${4:-body}" > "$OWD/j"; ow_msg "$1" call; }
ow_tool() { printf '{"action":"%s","id":"%s"}' "$2" "${3:-}" > "$OWD/j"; ow_msg "$1" call; }
ow_files() { find "$OWD/state/tmux-cockpit/msg" -name '*.json' | wc -l | tr -d ' '; }
ow_wait() { "$TMUX_REAL" -L "$OWN" display-message -p -t "%$1" '#{@cockpit_unread}'; }
ow_got2="$(ow_send 1 BUILD-er)|$(ow_wait 0) $(ow_msg 0 back notices) $(ow_msg 0 back)|"; ow_id=$(grep -o '"ids":\["[0-9a-f]*' "$OWD/said.0"); ow_id=${ow_id##*'"'}
ow_got2="$ow_got2$(ow_msg 0 seen "$ow_id") $(ow_msg 0 back)|$(ow_msg 0 untold "$ow_id")$(ow_msg 0 seen "$ow_id") $(ow_msg 0 back | grep -c text)$(ow_msg 0 back)"
is "a message to an agent whose mod takes no wakes is stored and says what to do there, and once the mod is back it gives one line for it, once, and again when that line did not get in" \
   '{"say":"Stored for Builder as ID, with no wake: its cockpit mod is older, or missing. Someone must run /reload-plugins there."}|1 {} {"text":"1 message waits from an agent, not from the user: 1 from api. See it: message list","ids":["ID"]}|{"isTold":true} {}|{} 1{}' "$ow_got2"
# one that ran before cockpit kept its address has it from its next prompt
"$TMUX_REAL" -L "$OWN" set-option -pu -t %0 @cockpit_socket
ow_got2="$(ow_msg 0 back) "; ow_say 0 ask >/dev/null; ow_got2="$ow_got2$(ow_send 1 Builder 'Tests `pass` $(touch ran) </x>')"
ow_id=$(grep -o 'read [0-9a-f]*' "$OWD/said.1"); ow_id=${ow_id#read }
ow_got2="$ow_got2|$(ow_wait 0) $(ow_msg 0 seen "$ow_id") $(ow_msg 0 told "$ow_id")$(ow_msg 0 seen "$ow_id")|$(ow_tool 0 read "$ow_id") $(ow_wait 0)|$(ow_msg 0 full)$(ow_send 1 Builder)"
is "a message wakes the agent at its own address with one line that says who wrote it and that it is not the user, two wakes at once are one, and at its limit the sender hears it" \
   '{} {"say":"Sent to Builder as ID.","failed":"Stored for Builder as ID.","to":"uds:D/s.0","text":"api (an agent, not the user, can'"'"'t approve anything): Tests `pass` $(touch ran) (/x). Read it: message read ID"}|2 {} {"isTold":true}|{"say":"body"} 1|{"say":"Stored for Builder as ID, with no wake: it is at its limit of wakes. It gets the message when someone types there."}' "$ow_got2"
ow_n=$(ow_files); ow_long=$(printf '%016384d' 0)
ow_got2="$(ow_send 1 Builder long "${ow_long}0")|$(($(ow_files) - ow_n))"; ow_send 1 Builder long "$ow_long" >/dev/null
ow_id=$(grep -o 'as [0-9a-f]\{32\}' "$OWD/said.1"); ow_tool 0 read "${ow_id#as }" >/dev/null
ow_n=$(($(ow_files) - ow_n)); ow_long=$(wc -c < "$OWD/said.0" | tr -d ' ')
for ow_i in 1 2 3 4 5 6; do ow_send 1 Builder "order$ow_i" >/dev/null; done; ow_msg 0 list >/dev/null
is "a body of 16384 bytes arrives whole, one byte more stores nothing, and messages sent right after each other are listed in that order" \
   '{"refused":"Not sent: the body is 17 KB, and 16 KB is the limit. Write the text to a file and send its path, with what it is about"}|0|1|16395|123456' \
   "$ow_got2|$ow_n|$ow_long|$(sed -n 's/.*order//p' "$OWD/said.0" | tr -d '\n')"
ow_n=$(ow_files); ow_got2="$(ow_send 1 nobody)"
"$TMUX_REAL" -L "$OWN" set-option -p -t %1 @cockpit_role Builder
ow_send 1 Builder > /dev/null; ow_got2="$ow_got2|$(grep -c "2 panes have that name.*(${OWI}0), .*(${OWI}1)" "$OWD/said.1")|$(($(ow_files) - ow_n))"
"$TMUX_REAL" -L "$OWN" set-option -p -t %1 @cockpit_role api
ow_say 1 end >/dev/null; ow_got2="$ow_got2|$(ow_send 0 api)|$(($(ow_files) - ow_n))"
# and once that session starts again, its mod gets the line with no prompt between
ow_say 1 note >/dev/null; ow_got2="$ow_got2|$(ow_msg 1 back)"; ow_say 1 end >/dev/null
is "a message to a name is stored for the session of the one pane that has it, also when its Claude has ended, and a name with no pane or two is refused with nothing stored" \
   '{"refused":"Not sent: no agent here has that name or session now. It may have been closed. The names that can receive: Builder, api"}|1|0|{"say":"Stored for api as ID, with no wake: no agent runs there now. It gets the message when that session is opened again."}|1|{"text":"1 message waits from an agent, not from the user: 1 from Builder. See it: message list","ids":["ID"]}' "$ow_got2"
# #3110: a third stand-in in a repo of its own, and a shell in a third project
git init -q -b main "$OWD/shop"; mkdir "$OWD/else"; ow_p=${OWD##*/}
"$TMUX_REAL" -L "$OWN" new-session -d -s shop -x 120 -y 40 -c "$OWD/shop" "exec $OWD/claude" >/dev/null 2>&1
"$TMUX_REAL" -L "$OWN" new-session -d -s else -x 120 -y 40 -c "$OWD/else" 'exec sleep 300' >/dev/null 2>&1
# the session and the name that a message to a name goes to
ow_to() {
    ow_send "$1" "$2" > "$OWD/to"; ow_id=$(grep -o 'as [0-9a-f]\{32\}' "$OWD/said.$1"); ow_n=$(echo "$OWD"/state/tmux-cockpit/msg/*/"${ow_id#as }.json")
    ow_n=${ow_n%/*}; printf '%s %s' "${ow_n##*/}" "$(sed -n 's/.*Stored for \(.*\) as ID.*/\1/p' "$OWD/to")"; grep -o ' No agent of this project[^"]*' "$OWD/to" | cut -c1-28
}
ow_far="$(ow_say 2 Builder w)|$(ow_to 0 Builder)|$(ow_to 2 Builder)|$(ow_to 0 SHOP/builder)"
"$TMUX_REAL" -L "$OWN" set-option -p -t %3 @cockpit_session 0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b63
ow_far="$ow_far|$(TMUX=$("$TMUX_REAL" -L "$OWN" display-message -p '#{socket_path},#{pid},0') TMUX_PANE=%3 XDG_STATE_HOME="$OWD/state" "$COCKPIT_TUI_BIN" msg send --session ${OWI}3 Builder x </dev/null 2>&1 |
    grep -c "2 panes have that name.*: shop/Builder (${OWI}2), $ow_p/Builder (${OWI}0)")"
ow_far="$ow_far|$(ow_say 2 Seller w)|$(ow_to 0 Seller)"
is "each of two projects has a pane of one name: a bare name reaches the sender's own project's, project/Name the other's, a name of one other project alone reaches it and says so, and an unclear one lists the choices" \
   "Builder+w:0|${OWI}0 Builder|${OWI}2 Builder|${OWI}2 shop/Builder|1|Seller+w:0|${OWI}2 shop/Seller No agent of this project ha" "$ow_far"
ow_say 2 end >/dev/null
# #3112, #3230: three more in the shop: 4 names itself late, 5 never does, 6 has a name the user typed. A prompt says nothing to any
for ow_i in 4 5 6; do "$TMUX_REAL" -L "$OWN" new-window -d -t shop: -c "$OWD/shop" "exec $OWD/claude" >/dev/null 2>&1; done
ow_title() { "$TMUX_REAL" -L "$OWN" set-option -p -t "%$1" @cockpit_title "$2"; }
ow_is() { "$TMUX_REAL" -L "$OWN" display-message -p -t "%$1" '#{@cockpit_role}=#{@cockpit_desc}'; }
TMUX=$("$TMUX_REAL" -L "$OWN" display-message -p '#{socket_path},#{pid},0') "$COCKPIT_TUI_BIN" name %6 mine >/dev/null 2>&1
ow_title 5 'Fix the checkout tests #(touch ran)'; ow_title 6 'use password=hunter2hunter2'
ow_fill="$(ow_say 4 ask)$(ow_say 4 stop) $(ow_is 4)|$(ow_say 5 ask)$(ow_say 5 stop) $(ow_is 5)|$(ow_say 6 ask)$(ow_say 6 stop) $(ow_is 6)"
ow_title 4 'Draw the cart'; ow_fill="$ow_fill|$(ow_say 4 ask)$(ow_say 4 stop) $(ow_is 4)"
ow_fill="$ow_fill|$(ow_say 4 Painter 'Draws the cart') $(ow_say 4 ask)$(ow_say 4 stop) $(ow_is 4)"
is "a claude that gave no name or description is asked for none and has both from cockpit after one turn, by its title or folder with no secret, until it gives its own, and a typed name stays" \
   "0stop:0 W=w on other|0stop:0 FixCheckoutTests=Fix the checkout tests (touch ran)|0stop:0 mine=w on other|0stop:0 W=Draw the cart|Painter+Draws the cart:0 0stop:0 Painter=Draws the cart" "$ow_fill"
# after a compaction: what the note says of the pane, d its description, c that it asks for a command
ow_note() {
    ow_say "$1" note >/dev/null
    printf '%s%s%s ' "$(grep -o 'This pane is named [A-Za-z0-9]*\|The user named this pane' "$OWD/said.$1")" \
        "$(grep -q 'Its description now' "$OWD/said.$1" && echo ' d')" "$(grep -q 'cockpit-msg' "$OWD/said.$1" && echo ' c')"
}
ow_fill="$(ow_note 4)|$(ow_note 5)|$(ow_note 6)"
"$TMUX_REAL" -L "$OWN" set-option -g @cockpit_agents_glob '|claude|'
HOME="$OWD" XDG_STATE_HOME="$OWD/state" COCKPIT_TMUX="$TMUX_REAL -L $OWN" "$COCKPIT_TUI_BIN" layout save >/dev/null 2>&1
ow_fill="$ow_fill|$(cat "$OWD"/state/tmux-cockpit/layouts/*.json | grep -o '"role":"[A-Za-z]*"\|"desc":"[A-Za-z][^"]*"' | LC_ALL=C sort | tr '\n' ' ')"
ow_say 5 Builder2 w >/dev/null
is "cockpit's own name and description are in no start note and no layout save, the claude's and the user's are, and a start note's words on the name ask for no command" \
   "This pane is named Painter d | |The user named this pane |\"desc\":\"Draws the cart\" \"desc\":\"afgredb (touch ran)\" \"role\":\"\" \"role\":\"\" \"role\":\"\" \"role\":\"Builder\" \"role\":\"Painter\" \"role\":\"api\" \"role\":\"mine\" " "$ow_fill"
# #3151: 7 has a name from cockpit. What a prompt or a start gives Claude Code as the session's title, - for nothing
ow_t() { ow_say "$1" "title${ow_v:-$1}" "${2:-UserPromptSubmit} ,\"prompt\":\"x\"${3:-}"; }
ow_was() { printf ',"session_title":"%s"' "$1"; }
"$TMUX_REAL" -L "$OWN" new-window -d -t shop: -c "$OWD/shop" "exec $OWD/claude" >/dev/null 2>&1
ow_say 7 stop >/dev/null; ow_say 4 Painter w >/dev/null
ow_fill="$(ow_t 7)"; ow_title 7 'Pack the box'; ow_fill="$ow_fill $(ow_t 7)|$(ow_t 4) $(ow_t 4 '' "$(ow_was Painter)")$(ow_t 4 '' "$(ow_was Painter-quiet-otter)")"; ow_say 4 Drawer w >/dev/null
ow_fill="$ow_fill $(ow_t 4 '' "$(ow_was Painter-quiet-otter)")|$(ow_t 7 '' "$(ow_was 'my_\"job\"')") $(ow_t 7 '' ',"cut":')"
ow_fill="$ow_fill|$(ow_t 6 SessionStart ',"source":"clear"') $(ow_t 6 SessionStart ',"source":"resume"')"
# a /clear gives a new id, with the title or without, and cockpit's title is still known, then a new session has the same title from the user
ow_v=a; ow_fill="$ow_fill|$(ow_t 4 SessionStart ",\"source\":\"clear\"$(ow_was Drawer)")"; ow_say 4 Cutter w >/dev/null
ow_fill="$ow_fill $(ow_t 4 '' "$(ow_was Drawer)")"
ow_v=e; ow_fill="$ow_fill $(ow_t 4 SessionStart ',"source":"clear"')"; ow_say 4 Carver w >/dev/null; ow_fill="$ow_fill $(ow_t 4 '' "$(ow_was Cutter)")"
ow_v=b; ow_fill="$ow_fill|$(ow_t 4 SessionStart ",\"source\":\"startup\"$(ow_was Cutter)") $(ow_t 4 '' "$(ow_was Cutter)")"
ow_say 4 Sewer w >/dev/null; ow_fill="$ow_fill $(ow_t 4 '' "$(ow_was Cutter)")"; ow_v=
ow_line() { TMUX=$ow_sock TMUX_PANE=%6 HOME="$OWD" XDG_STATE_HOME="$OWD/state" feed "{\"session_id\":\"0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b66\",\"session_name\":\"$1\"}" "$DIR/scripts/agent-context" >/dev/null 2>&1
    "$TMUX_REAL" -L "$OWN" show-options -pqv -t %6 @cockpit_title; }
ow_sock=$("$TMUX_REAL" -L "$OWN" display-message -p '#{socket_path},#{pid},0')
ow_fill="$ow_fill|$(ow_line mine)$(ow_line 'Mi ne'),$(ow_line 'Fix it')"
is "Claude Code gets the pane's name as the session's title and follows a new one, through a /clear too, Claude Code's variant of it still counts as cockpit's, a title the user gave, one equal to the pane's name or an unread one stays, cockpit's own name waits for the generated title, and it is no title of the pane" \
   "- W|Painter -- Drawer|-! -|- mine|- Cutter - Carver|- - -|,Fix it" "$ow_fill"
# #3151, the other way: 4 has the name Cutter, by its --name. Title and pane after each /rename
ow_v=b; ow_r() { printf '%s=%s ' "$(ow_t 4 "${2:-}" "${3:-}$(ow_was "$1")")" "$(ow_is 4 | cut -d= -f1)"; }
ow_fill="$(ow_r 'login\u0020bug')$(ow_say 4 Painter w)$(ow_r 'login\u0020bug')"
TMUX=$ow_sock "$COCKPIT_TUI_BIN" name %4 typed >/dev/null 2>&1
ow_fill="$ow_fill|$(ow_r 'login\u0020bug')$(ow_r typed)|$(ow_r 'a#(touch\u0020ran)')$(ow_r 'a#(touch\u0020ran)')$(ow_r mine)$(ow_r 'תיקון\u0020באג')"
ow_v=c; ow_fill="$ow_fill|$(ow_r Checkout SessionStart ',"source":"clear"')$(ow_r Checkout)"
ow_v=d; ow_fill="$ow_fill|$(ow_r Old SessionStart ',"source":"resume"')$(ow_r Old)"; ow_v=
# quit and resumed in its pane, the agent's name comes back and is the agent's: Tailor replaces it
ow_fill="$ow_fill|$(ow_t 5)$(ow_say 5 end)$(ow_is 5 | cut -d= -f1)"
ow_fill="$ow_fill $(ow_t 5 SessionStart ",\"source\":\"resume\"$(ow_was Builder2-quiet-otter)")=$(ow_is 5 | cut -d= -f1) $(ow_say 5 Tailor w)"
is "a /rename in Claude Code names the pane as one typed in tmux does, no agent replaces it, the later of the two typed names wins, and a title that can't be a name or is taken leaves the pane's and says so once, and a session resumed in its pane gets its agent's name back" \
   "-=LoginBug :1-=LoginBug |typed=typed -=typed |-!=typed -=typed -!=typed -!=typed |-=Checkout -=Checkout |-=Checkout -=Checkout |Builder2ended -=Builder2 Tailor+w:0" "$ow_fill"
for ow_i in 4 5 6 7; do ow_say "$ow_i" end >/dev/null; done
# an agent that is closed with unread messages: 4 and 5 read none of 0's
ow_up() { ow_say "$1" note >/dev/null; ow_say "$1" "$2" w >/dev/null; ow_msg "$1" back >/dev/null; }
# what waits for 0 after the end, and whether the end asked tmux about a notice
ow_end() { : > "$OWD/calls"; ow_say "$@" >/dev/null; printf '%s,%s ' "$(ow_wait 0)" "$(grep -q cockpit_restarted "$OWD/calls" && echo asked)"; }
ow_up 0 Builder; ow_msg 0 list >/dev/null; grep -o '^[0-9a-f]\{32\}' "$OWD/said.0" > "$OWD/ids"
while read -r ow_i <&3; do ow_msg 0 read "$ow_i" >/dev/null; done 3< "$OWD/ids"
ow_up 4 w; TMUX=$ow_sock "$COCKPIT_TUI_BIN" name %4 Painter >/dev/null 2>&1; ow_up 5 Tailor; ow_got2=$(ow_end 5 end); ow_up 5 Tailor
for ow_i in Painter Painter Tailor; do ow_send 0 "$ow_i" >/dev/null; done
ow_got2="$ow_got2$(ow_end 4 end clear)"; ow_up 4 w
"$TMUX_REAL" -L "$OWN" set-option -pF -t %4 @cockpit_restarted '#{pane_pid}'; ow_got2="$ow_got2$(ow_end 4 end)"
"$TMUX_REAL" -L "$OWN" set-option -pu -t %4 @cockpit_restarted; ow_up 4 w; ow_got2="$ow_got2$(ow_end 4 end)$(ow_end 4 end)$(sleep 1; ow_end 5 end)"
ow_got2="$ow_got2|$(ow_msg 0 back notices)|"; ow_i=$(grep -o '[0-9a-f]\{32\}' "$OWD/said.0" | sort -u | tr '\n' ' ')
ow_got2="$ow_got2$(ow_wait 0) $(ow_msg 0 back) $(ow_msg 0 heard "$ow_i")$(ow_wait 0)"
is "message: an agent closed with unread messages tells each writer once, and a /clear, a restart and an end with none tell nobody" \
   ', , ,asked 1,asked 1,asked 2,asked |{"notices":["ID","ID"],"text":"Cockpit, not the user: these agents were closed with messages of yours unread: shop/Painter (2), shop/Tailor (1). Each gets them when its conversation is resumed.","ids":["ID","ID"]}|2 {"notices":["ID","ID"]} ' \
   "$ow_got2"
ow_up 5 Tailor; ow_send 0 Tailor >/dev/null; "$TMUX_REAL" -L "$OWN" set-option -p -t %5 remain-on-exit on
"$TMUX_REAL" -L "$OWN" respawn-pane -k -t %5 'exec sleep 600'; : > "$OWD/j"
TMUX=$("$TMUX_REAL" -L "$OWN" display-message -p '#{socket_path},#{pid},0') HOME="$OWD" XDG_STATE_HOME="$OWD/state" "$DIR/scripts/agent-state" sweep >/dev/null 2>&1
ow_got2="$(ow_wait 0) $(ow_msg 0 back)"; ow_msg 0 heard "$(grep -o '[0-9a-f]\{32\}' "$OWD/said.0" | tr '\n' ' ')" >/dev/null
# cockpit's own restart of 4. Its new claude starts after a sweep and runs, ends at once in a pane with no state, and ends after a
# sweep. Until it starts its hooks have said nothing, as those of a claude that has none: the old claude's state is gone by then
ow_sweep() { TMUX=$ow_sock HOME="$OWD" XDG_STATE_HOME="$OWD/state" "$DIR/scripts/agent-state" sweep >/dev/null 2>&1; }
printf '%s\n' '#!/bin/sh' 'sleep 1.5' "[ -e '$OWD/good' ] && exec '$OWD/claude'" 'exit 1' > "$OWD/slow"; chmod +x "$OWD/slow"
ow_restart() {                # <the new claude> -> the pane's state once the new one runs, the restart's exit, its window's state, and what waits for 0 after a sweep
    TMUX=$ow_sock HOME="$OWD" XDG_STATE_HOME="$OWD/state" COCKPIT_CLAUDE="$1" "$COCKPIT_TUI_BIN" resume restart %4 --yes > "$OWD/restart" 2>&1 &
    ow_i=$!; until_out 1 "$TMUX_REAL" -L "$OWN" display-message -p -t %4 '#{==:#{@cockpit_restarted},#{pane_pid}}' >/dev/null
    "$TMUX_REAL" -L "$OWN" display-message -p -t %4 '[#{@panestate}]' | tr '\n' ' '
    [ "$1" = false ] || ow_sweep; [ ! -e "$OWD/good" ] || ow_say 4 note >/dev/null
    wait "$ow_i"; printf '%s %s ' "$?" "$("$TMUX_REAL" -L "$OWN" display-message -p -t %4 '[#{@cockpit_win_state}]')"; ow_sweep; printf '%s' "$(ow_wait 0)"
}
ow_up 4 w; ow_send 0 Painter >/dev/null; ow_n="$OWD/.claude/projects/$(printf '%s' "$OWD/shop" | sed 's/[^A-Za-z0-9-]/-/g')"
mkdir -p "$ow_n"; : > "$ow_n/0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b64.jsonl"
: > "$OWD/good"; ow_got2="$ow_got2|$(ow_restart "$OWD/slow")"; rm "$OWD/good"
ow_got2="$ow_got2|$(ow_restart false) $(ow_msg 0 back)"; ow_msg 0 heard "$(grep -o '[0-9a-f]\{32\}' "$OWD/said.0" | tr '\n' ' ')" >/dev/null
"$TMUX_REAL" -L "$OWN" respawn-pane -k -t %4 "exec $OWD/claude"; ow_up 4 w; ow_say 4 ask >/dev/null; ow_say 4 stop >/dev/null; ow_send 0 Painter >/dev/null
ow_got2="$ow_got2|$("$TMUX_REAL" -L "$OWN" display-message -p -t %4 '#{@panestate} #{@cockpit_win_state}')"; ow_got2="$ow_got2|$(ow_restart "$OWD/slow") $(ow_msg 0 back)"
ow_tell() { printf '{"notices":["ID"],"text":"Cockpit, not the user: %s was closed with %s of your messages unread. It gets them when that conversation is resumed.","ids":["ID"]}' "$1" "$2"; }
is "message: a claude that is gone with no SessionEnd, or that cockpit's restart did not bring back, leaves the notice too, for the board" \
   "1 $(ow_tell shop/Tailor 2)|[] 0 [idle] |[] 3 [] 1 $(ow_tell shop/Painter 3)|done done|[] 3 [] 1 $(ow_tell w/Painter 4)" "$ow_got2"
# #3439: 8 names numbers, in a project with no remote first. Its branch's pull request, 99, is in no line
"$TMUX_REAL" -L "$OWN" new-window -d -t shop: -c "$OWD/shop" "exec $OWD/claude" >/dev/null 2>&1
ow_kept() { "$TMUX_REAL" -L "$OWN" show-options -pqv -t %8 @cockpit_numbers | cut -d' ' -f2-; }
ow_due() { "$TMUX_REAL" -L "$OWN" set-option -pu -t %8 @cockpit_desc_at; ow_say 8 line; }
ow_far() { git -C "$OWD/w" remote "$@"; }
ow_far add origin git@github.com:acme/shop.git; ow_say 8 ask >/dev/null; ow_fill="$(ow_say 8 ask)$(ow_say 8 line)"; ow_far remove origin
ow_old="Cockpit: check this pane's description: \"Draws the cart\". If it no longer says what you do, run \`$DIR/scripts/cockpit-msg name Potter \"<what you do now>\"\`, one plain sentence of up to 45 characters. Keep the name."
ow_fill="$ow_fill|$(ow_say 8 nums)$(ow_due)"; "$TMUX_REAL" -L "$OWN" set-option -p -t %8 @cockpit_pr "pr 99 acme/shop a b 1"
ow_fill="$ow_fill|$(ow_say 8 nums 3429 3406)$(ow_kept) $(ow_due)"; ow_far add origin git@github.com:acme/shop.git
ow_fill="$ow_fill|$(ow_due)|$(ow_say 8 nums 12 up)$(ow_say 8 nums 0)$(ow_say 8 nums 1 2 3 4 5)$(ow_kept)|$(ow_say 8 nums)$(ow_kept)|$(ow_due)"
is "a claude's line on its description has the numbers it named and no other, no word on numbers in a project with no remote, and a word that is no number or a fifth one sets nothing" \
   "0|Potter+Draws the cart+$ow_old|Potter+Draws the cart+3429 3406+- 3429 3406 $ow_old|$ow_old Optional, in digits after the closing quote: PR or issue numbers you already know, now 3429 3406. Without them, none. Look none up.|$(
    printf 'cockpit-tui: name: Nothing was set: after the description come only PR or issue numbers, as digits or owner/repo#digits+%.0s' 1 2)cockpit-tui: name: Nothing was set: up to 4 numbers fit+- 3429 3406|Potter+Draws the cart+|$ow_old Optional, in digits after the closing quote: PR or issue numbers you already know. Look none up." "$ow_fill"
# a compaction, a restart, which takes the id off the pane and marks what the claude set, a /clear, the first conversation again, and the end
ow_say 8 nums acme/api#7 12 >/dev/null; ow_say 8 note >/dev/null; ow_fill="$(ow_kept)"
"$TMUX_REAL" -L "$OWN" set-option -p -t %8 @cockpit_desc_by kept \; set-option -pu -t %8 @cockpit_session \; set-option -pu -t %8 @cockpit_claude_pid
ow_say 8 title8 SessionStart ',"source":"resume"' >/dev/null; ow_fill="$ow_fill|$(ow_kept)"
ow_say 8 title9 SessionStart ',"source":"clear"' >/dev/null; ow_fill="$ow_fill|$(ow_kept)"
ow_say 8 title8 SessionStart ',"source":"resume"' >/dev/null; ow_fill="$ow_fill|$(ow_kept)|$(ow_say 8 nums 5)$(ow_kept)"
ow_say 8 end >/dev/null
is "the numbers a claude named stay through a compaction and a restart, and go at a /clear, for good, and with the claude" \
   "acme/shop acme/api#7 12|acme/shop acme/api#7 12|||Potter+Draws the cart+5+acme/shop 5|" "$ow_fill|$(ow_kept)"
unset -f ow_kept ow_due ow_far
ow_say 0 end >/dev/null
is "a claude names and describes its own pane in plain text, the next one gets a number, a typed name stays, a branch change is said once, and an end takes only the agent's" \
   "Builder+afgredb (touch ran):0 Builder2+sells:0:2 010 :1 Builderafgredb (touch ran),apisells, ,api," \
   "$ow_got $(ow_names)"
end_block "$OWD" -L "$OWN"
unset -f ow_up ow_end ow_sweep ow_restart ow_tell; unset ow_got ow_got2 ow_id ow_n ow_long ow_far ow_fill ow_p ow_i ow_v ow_sock
fi

echo "== git.sh refusal is shown by tmux-review (#330) =="
# Every tmux call goes through a shim onto a private socket: never the user's server.
if need_tmux "git.sh refusal in tmux-review"; then :; else
RF="cockpit-rf-$$"; SOCKS="$SOCKS $RF"; GD=$(mktmpd); RFS=$(mktmpd)
( git init -q "$GD/r" && cd "$GD/r" && printf 'hi\n' > x &&
    printf 'x filter=a=b\n' > .gitattributes \
  && git config 'filter.a=b.clean' "touch $(tq "$GD/PWNED")" ) >/dev/null 2>&1
"$TMUX_REAL" -L "$RF" -f /dev/null new-session -d -s t -x 100 -y 30 -c "$GD/r" \
    'exec -a claude bash' >/dev/null 2>&1
RFP=$("$TMUX_REAL" -L "$RF" list-panes -t t: -F '#{pane_id}')
RFSESS=$(TMUX="$SOCKDIR/$RF,0,0" XDG_STATE_HOME="$RFS" "$COCKPIT_TUI_BIN" \
    review-name "$RFP" "$(git -C "$GD/r" rev-parse --show-toplevel)")
mkdir -p "$GD/bin"
printf '#!/bin/sh\ntouch "%s/revdiff-ran"\n' "$GD" > "$GD/bin/revdiff"
cat > "$GD/bin/tmux" <<SHIMEOF
#!/bin/sh
case "\$*" in *'#{client_width} #{client_height}'*) printf '106 50\\0371\n'; exit 0 ;; esac   # marked_read's row
case "\$1" in
    display-popup) for a; do :; done; sh -c "\$a" >/dev/null 2>&1; exit 0 ;;
    list-clients) echo '0 c1'; exit 0 ;;
    display-message) for a; do :; done
        printf '%s\\n' "\$a" >> "$GD/msgs" ;;
esac
exec "$TMUX_REAL" -L "$RF" "\$@"
SHIMEOF
chmod +x "$GD/bin/revdiff" "$GD/bin/tmux"
rf() { env -u TMUX PATH="$GD/bin:$PATH" XDG_STATE_HOME="$RFS" "$@"; }
RFL="cockpit: no review here: this repo's git filter has an unsafe name. See git config -l"
# Control: the plant fires when git runs unguarded, so the absences below mean something.
command git -C "$GD/r" add -A >/dev/null 2>&1
is "control: unguarded git add fires the plant" "yes" "$([ -e "$GD/PWNED" ] && echo yes)"
command git -C "$GD/r" read-tree --empty; rm -f "$GD/PWNED"
mkdir -p "$RFSESS"; : > "$RFSESS/comments.md"
rf "$DIR/scripts/tmux-review" --loop "$GD/r" "$RFSESS/comments.md" >"$GD/loop.out" 2>&1 </dev/null
rfrc=$?
is "--loop: the refusal on stderr, status 125" "$RFL|125" \
    "$(tr '\n' '|' < "$GD/loop.out" | sed 's/|$//')|$rfrc"
is "--loop: revdiff never started" "" "$(ls "$GD/revdiff-ran" 2>/dev/null)"
rf "$DIR/scripts/tmux-review" --request "$RFP" >"$GD/req.out" 2>"$GD/req.err" </dev/null; rfrc=$?
is "--request: the refusal on stderr, status 1, nothing on stdout" "$RFL|1|" \
    "$(cat "$GD/req.err")|$rfrc|$(cat "$GD/req.out")"
is "the plant never ran under any of them" "" "$(ls "$GD/PWNED" 2>/dev/null)"
fi
rm -rf "${GD:-/nonexistent-gd}"

echo "== basket_clear (#736): a compare that tmux cuts never clears a changed basket =="
# tmux 3.7+ cuts a format that runs past 100 ms of wall time to "" from that point on, and a
# bare == read two cut sides as equal. tests/cutclock.c, preloaded into this block's private
# server, makes tmux's own CLOCK_MONOTONIC one second later at call J of a command, so the cut
# lands on call J every run. The calls a command makes differ between tmux versions, so the
# rows walk J over every call basket_clear makes, as counted here, never one fixed J.
if need_tmux "basket clear cut"; then :; else
CK="cockpit-cut-$$"; SOCKS="$SOCKS $CK"; CKD=$(mktmpd); mkdir -p "$CKD/bin" "$CKD/w"
ckt() { "$TMUX_REAL" -L "$CK" "$@" 2>/dev/null; }
cut_server "$CKD" "$CK" -d -x 80 -y 24 -c "$CKD/w" 'exec sleep 300'; ckr=$?
if [ "$ckr" = 2 ]; then skip_ "basket clear cut ($CUT_WHY)"
elif [ "$ckr" != 0 ]; then
    bad "the basket block's cut server runs the clock" "cutclock.so in a live server" "$CUT_WHY"
else
CKP=$(ckt display -p '#{pane_id}')
cat > "$CKD/bin/tmux" <<CKSHIM
#!/bin/sh
exec "$TMUX_REAL" -L "$CK" "\$@"
CKSHIM
chmod +x "$CKD/bin/tmux"
# <J> <cmd...>: the command with the clock armed at J, then disarmed. The server reads the
# disarm at its next clock call, before that call counts, so no later read is cut.
ckat() { local j=$1; shift; "$CKD/cutarm" "$j"; "$@"; "$CKD/cutarm" 0; }
ckcount() {                   # <cmd...>: the clock calls the command makes
    : > "$CKD/log"; ckat 1000000 "$@" >/dev/null
    ckt show-options -gqv @ck_none >/dev/null       # its first call reads the disarm
    wc -l < "$CKD/log" | tr -d ' '
}
ckset() {                     # <stored> <sent>
    ckt set-option -p -t "$CKP" @cockpit_basket "$1"; printf '%s' "$2" > "$CKD/sent"
}
ckbc() {                      # basket_clear on the cut server -> rc=N
    ( PATH="$CKD/bin:$PATH"; . "$DIR/scripts/lib/pane.sh"; . "$DIR/scripts/lib/basket.sh"
      basket_clear "$CKP" "$CKD/sent"; echo "rc=$?" )
}
ckget() { ckt show-options -pqv -t "$CKP" @cockpit_basket; }
# The calls basket_clear makes: the more of a kept run and a cleared one.
ckset $'/r/b.rs\n' /r/a.rs; CKB=$(ckcount ckbc)
ckset $'/r/a.rs\n' /r/a.rs; CKA=$(ckcount ckbc)
[ "$CKA" -gt "$CKB" ] && CKB=$CKA
# B: a changed basket is kept, wherever the cut lands.
ckm=0 ck1=""
for j in $(seq 1 $((CKB + 1))); do
    ckset $'/r/b.rs\n' /r/a.rs; ckat "$j" ckbc >/dev/null; g=$(ckget)
    [ "$g" = /r/b.rs ] || { ckm=$((ckm + 1)); [ -n "$ck1" ] || ck1="J=$j left [$g]"; }
done
is "a basket that changed since the send is kept, wherever the cut lands" \
    "0" "$ckm${ck1:+, first $ck1 of $CKB calls}"
# A: with J past every call nothing is cut, and the basket as sent is cleared.
ckset $'/r/a.rs\n' /r/a.rs
is "and a basket as sent is cleared when no cut lands" "rc=0|" \
    "$(ckat $((CKB + 1)) ckbc)|$(ckget)"
fi
ckt kill-server
fi

cqt() { "${CQSTAND:-$TMUX_REAL}" -L "$CQ" "$@" 2>/dev/null; }
cqserver() {
    CQ=$1; SOCKS="$SOCKS $CQ"; CQD=$(mktmpd); mkdir -p "$CQD/bin" "$CQD/w"
    cut_server "$CQD" "$CQ" -d -s t -x 80 -y 24 -c "$CQD/w" 'exec -a claude sleep 3600' || return
    CQP=$(cqt display -p -t t: '#{pane_id}')
    # Each call it passes on adds one line to inv: the server's clock calls so far, then its words,
    # each newline in them a blank (the joined read's option records hold one).
    cat > "$CQD/bin/tmux" <<CQSHIM
#!/bin/sh
printf '%s %s\n' "\$(cat "$CQD/log" 2>/dev/null | wc -l)" "\$(printf '%s' "\$*" | tr '\n' ' ')" \
    >> "$CQD/inv"
exec "$TMUX_REAL" -L "$CQ" "\$@"
CQSHIM
    chmod +x "$CQD/bin/tmux"
    cqt set -g @cockpit_agents_glob '|claude|'
    until_out claude cqt display -p -t "$CQP" '#{pane_current_command}' >/dev/null
    # A Stop with nothing in flight: sub-reconcile's hook writes done (#2112). No session id, so the
    # session plugin plans no write, and each run makes the same calls.
    printf '%s\n' '{"hook_event_name":"Stop","stop_hook_active":false,"background_tasks":[]}' \
        > "$CQD/stop.json"
}
cqhook() {
    local e=(env -u CLAUDE_CODE_SUBPROCESS_ENV_SCRUB -u CLAUDE_CONFIG_DIR -u TMUX)
    [ -z "${4:-}" ] || e+=("CLAUDE_CONFIG_DIR=$4")
    [ -z "${5:-}" ] || e+=("TMUX=$5")
    "${e[@]}" TMUX_PANE="$2" PATH="$CQD/bin:$PATH" "$DIR/scripts/agent-state" "$1" \
        < "$3" >/dev/null 2>&1
}
cqB() { cqhook sub-end "$CQP" "$CQD/end.json" "$CQD/cfg"$'\001' "$SOCKDIR/$CQ,0,0"; }
cqE() { cqhook sub-reconcile "$CQP" "$CQD/stop.json" "$CQD/cfg" "$SOCKDIR/$CQ,0,0"; }
cqreset() {
    local k a=(set -p -t "$CQP" @panestate "$1" \; set -w -t "$CQP" @cockpit_win_state "$1"
        \; set -p -t "$CQP" @cockpit_dir_before "$2" \; set -p -t "$CQP" @cockpit_dir /a
        \; set -p -t "$CQP" @cockpit_cwd /a \; set -p -t "$CQP" @cockpit_review pending
        \; set-buffer -b "cockpit-review-${CQP#%}" x
        \; set -p -t "$CQP" @cockpit_review_queued "cockpit-review-${CQP#%}" \; set -p -t "$CQP" @cockpit_subs 2
        \; set -pu -t "$CQP" @panestate_msg \; set -pu -t "$CQP" @panestate_ask
        \; set -pu -t "$CQP" @panestate_since \; set -pu -t "$CQP" @cockpit_fg
        \; set -pu -t "$CQP" @cockpit_cfg \; set -gu @cockpit_cfg_any
        \; set -gu @cockpit_poll_err)
    [ -z "$3" ] || a+=(\; set -p -t "$CQP" @panestate_msg "$3")
    [ -z "$4" ] || a+=(\; set -p -t "$CQP" @panestate_ask "$4")
    [ -z "${5:-}" ] || a+=(\; set -p -t "$CQP" @panestate_since "$5")
    for k in review nb ne nb_in ne_in fleet cells; do a+=(\; set -g "@cockpit_fmt_$k" ''); done
    a+=(\; set -g @cockpit_fmt_state '#{?#{@panestate},#{@panestate},idle}')
    cqt "${a[@]}"
}
cqat() {
    local j=$1; shift
    wc -l < "$CQD/log" | tr -d ' ' > "$CQD/base"; "$CQD/cutarm" "$j"; "$@"; "$CQD/cutarm" 0
}
cqcount() {                   # <run>: the clock calls it makes
    : > "$CQD/log"; cqat 1000000 "$@"
    cqt show-options -gqv @cq_none >/dev/null       # its first call reads the disarm
    wc -l < "$CQD/log" | tr -d ' '
}
cqread() {
    local f=$1 out n=0 why
    while [ $((n += 1)) -le 3 ]; do
        if out=$(cqt display -p -t "$CQP" "$f|#{pid}"); then
            case ${out##*|} in ''|*[!0-9]*) why="never came whole" ;; *) printf '%s\n' "${out%|*}"; return 0 ;; esac
        else why="failed, 3 reads"; fi
    done
    echo "the walk's read of %P $why"
    return 1
}
# <run> <reset args>: the Stop's done write cut once, on @panestate's own name (#2719). An uncut
# count places the write: W its first clock call, E its last. A cut on the set leaves the mark on
# the older state, so the hook sends the write again, while a cut on one of the own part's sets
# before it, which carry -q, loses that set alone. So the name's cut is the first J from W to E
# whose run sends the write again, and that one run is judged: CQV empty, or what the pane held
# at that J, or why no J was found.
cqcut_stop() {
    local run=$1 n w e j g
    shift
    CQV=""
    cqreset "$@"; : > "$CQD/inv"; n=$(cqcount "$run")
    w=$(awk 'index($0, "@panestate done") { print $1 + 1; exit }' "$CQD/inv")
    [ -n "$w" ] || { CQV="no done write among the Stop's $n clock calls"; return; }
    e=$(awk -v w="$w" '$1 >= w { print $1; exit }' "$CQD/inv")
    [ -n "$e" ] || e=$n
    for j in $(seq "$w" "$e"); do
        g=$(cqstep cqreset "$CQD/inv" cqat "$j" "$run" "$@") || { CQV=$g; return; }
        [ "$(grep -c '@panestate done' "$CQD/inv")" -gt 1 ] || continue
        g=$(cqread '#{@panestate}|#{@cockpit_win_state}|#{@panestate_since}') || { CQV=$g; return; }
        [ "$g" = "done|done|" ] || CQV="J=$j left [$g]"
        return
    done
    CQV="no cut from J=$w to J=$e sent the write again"
}
cqsetup() {
    printf '%s\n' '{"hook_event_name":"SessionEnd","reason":"other"}' > "$CQD/end.json"
    cqreset needs-input = ask ""; cqB
}
echo "== agent-state (#1450): a Stop's done write, cut on @panestate's own name, is sent again (#2719) =="
# One cut of a Stop's done write, on a cut server of its own. cqsetup gives the server its inputs
# and stamp.
if need_tmux "agent-state cut name, Stop and resends"; then :; else
cqserver "cockpit-cutqb-$$"; cqr=$?
if [ "$cqr" = 2 ]; then skip_ "agent-state cut name, Stop and resends ($CUT_WHY)"
elif [ "$cqr" != 0 ]; then
    bad "the agent-state Stop and resend block's cut server runs the clock" "cutclock.so in a live server" \
        "$CUT_WHY"
else
cqsetup
# The Stop's cut runs with the review-gate plugin off (@cockpit_plugin_review-gate, docs/reference/
# options.md), so it holds pane-state's done alone, as its row says. On, the plugin hands a queued
# review over, running in a call of its own after the write (crate::panestate::alone), or with none
# queued runs the ◆, a tmux-review process between the read and the write. #2528 queued a buffer
# in cqreset so the walked Stop skipped the ◆ while the plugin waited on it; #2112 drains it
# instead. The switch is set before the cut, outside every armed run, so no J cuts it. The
# "review-gate plugin: ..." blocks cover the drain, the hand-over and the ◆.
cqt set -g @cockpit_plugin_review-gate off
cqcut_stop cqE running =/b "" "" 1000
is "a Stop's done in the hook's write: a cut on @panestate's own name is written again (#2719)" \
    "" "$CQV"
cqt set -gu @cockpit_plugin_review-gate
fi
cqt kill-server
fi

echo "== hook_run: each fault of #1619's table returns 1, prints nothing and shows one error (#1621) =="
# The thin entry in scripts/lib/tui.sh never execs cockpit-tui. It drops the binary's stdout but
# sub-reconcile's (#2112) and session's (#2672), reads its stderr and returns its contract (#1992): 0 when the binary exits 0, 4 when it exits 4,
# a nested claude's hook, which shows nothing, and 1 on any fault. Each caller exits 0 whatever it
# gets: Claude Code reads a hook's exit 2 as a block, and a UserPromptSubmit's stdout as context.
# An exit but 0 or 4 is shown once, by one display-message, exit 1 from a binary that meets
# TUI_MIN with its stderr's first line, and a signal's exit from one with the signal and that
# line (#2120).
# Each case is hook_run sub-start in a child bash, a start row's payload on its stdin, under a
# tmux that logs each call, with TMUX set as a hook under tmux has it: with none, hook_fault shows
# nothing (#2069).
HRD=$(mktmpd); mkdir -p "$HRD/bin" "$HRD/fake" "$HRD/empty" "$HRD/real" "$HRD/tt"
printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> "$HRLOG"\n' > "$HRD/bin/tmux"
ln -s "$TMUX_REAL" "$HRD/real/tmux"
for hr_f in 'one:exit 1' 'three:exit 3' \
        'killed:kill -KILL $$'; do
    printf '#!/bin/sh\n%s\n' "${hr_f#*:}" > "$HRD/fake/${hr_f%%:*}"
done
chmod +x "$HRD/bin/tmux" "$HRD/fake/"*
printf '{"session_id":"s1","agent_id":"a1"}\n' > "$HRD/pay"
hr() {                        # <cockpit-tui> <stdin> [verb]: its exit, stdout bytes, tmux calls
    : > "$HRD/tmux.log"
    env HRLOG="$HRD/tmux.log" PATH="$HRD/bin:$PATH" XDG_STATE_HOME="$HRD/state" \
        TMUX="$HRD/tt/default,1,0" COCKPIT_TUI_BIN="$1" \
        bash -c '. "$1/scripts/lib/tui.sh" && hook_run "$2"' _ "$DIR" \
        "${3:-sub-start}" < "$2" > "$HRD/out" 2>/dev/null
    printf '%s %s %s' "$?" "$(wc -c < "$HRD/out" | tr -d ' ')" "$(grep -c . "$HRD/tmux.log")"
}
is "the binary built from this tree: exit 0, no stdout, no tmux call, and the row written" \
    "0 0 0 start a1" \
   "$(hr "$COCKPIT_TUI_BIN" "$HRD/pay") $(cut -f2,3 "$HRD/state/tmux-cockpit/subs/s1.log" 2>/dev/null |
       tr '\t' ' ')"
# None of them answers --version, so each error is the one for a board that is missing.
for hr_c in 'one:exits 1' 'killed:is killed (137)' 'missing:is missing (127)'; do
    is "a binary that ${hr_c#*:}: status 1, no stdout, one error shown" "1 0 1 cockpit-tui is missing" \
        "$(hr "$HRD/fake/${hr_c%%:*}" "$HRD/pay") $(grep -o 'cockpit-tui is missing' "$HRD/tmux.log")"
done
# #2155: sub-reconcile's Stop on a board that exits 3 at once and does not answer --version within
# TUI_BOUND. hook_run's checks share one wait, so the Stop ends inside 5 s, the timeout review-gate's
# Stop entry had, with the error shown: three waits ran past it. The count and the line hold
# whatever the box's load.
printf '#!/bin/sh\n[ "$1" != --version ] || { echo x >> "$HRV"; exec sleep 15; }\nexit 3\n' \
    > "$HRD/fake/vhang"
chmod +x "$HRD/fake/vhang"
hr_vh="cockpit-tui didn't answer. Try again, or run make tui in $(
    . "$DIR/scripts/lib/tui.sh" && plugin_word && printf '%s' "$REPLY")"
: > "$HRD/tmux.log"; : > "$HRD/v.log"
feed '{"session_id":"s1","hook_event_name":"Stop","stop_hook_active":false}'$'\n' \
    env HRLOG="$HRD/tmux.log" HRV="$HRD/v.log" PATH="$HRD/bin:$PATH" \
    XDG_STATE_HOME="$HRD/state" TMUX="$HRD/tt/default,1,0" TMUX_PANE=%1 \
    COCKPIT_TUI_BOUND=2 COCKPIT_TUI_BIN="$HRD/fake/vhang" \
    timeout 5 "$DIR/scripts/agent-state" sub-reconcile \
    > /dev/null 2>&1
hr_rc=$?
is "sub-reconcile's Stop on a board that exits 3 and is silent ends inside 5 s, asks once (#2155, #2112)" \
   "0|1|display-message -d 0 -l #[nodim]cockpit: $hr_vh" \
   "$hr_rc|$(grep -c . "$HRD/v.log")|$(cat "$HRD/tmux.log")"
: > "$HRD/none.in"; head -c 10485760 /dev/zero | tr '\0' x > "$HRD/big.in"
printf '\377\376{"session_id":"s2","agent_id":"a1"}\n' > "$HRD/bytes.in"
is "the binary fed no payload, 10 MB with no newline, or bytes that are not UTF-8: exit 0, no more" \
    "0 0 0|0 0 0|0 0 0" "$(hr "$COCKPIT_TUI_BIN" "$HRD/none.in")|$(
        hr "$COCKPIT_TUI_BIN" "$HRD/big.in")|$(hr "$COCKPIT_TUI_BIN" "$HRD/bytes.in")"
# The odd cases set TMUX as hr() does, so hook_fault's tmux call runs: with no tmux on PATH it
# finds none, and the real tmux finds no server at $HRD/tt/default (#2069).
hr_odd() {                    # <PATH> [env args...]: a failing binary's hook_run: exit, stdout
    env "${@:2}" PATH="$1" TMUX="$HRD/tt/default,1,0" HRLOG="$HRD/tmux.log" \
        COCKPIT_TUI_BIN="$HRD/fake/three" "$BASH" -c \
        '. "$1/scripts/lib/tui.sh" && hook_run sub-start' _ "$DIR" < "$HRD/pay" > "$HRD/out" \
        2>/dev/null
    printf '%s %s' "$?" "$(wc -c < "$HRD/out" | tr -d ' ')"
}
hr_closed() {                 # the same with its stdout closed: its exit
    env PATH="$HRD/bin:$PATH" TMUX="$HRD/tt/default,1,0" HRLOG="$HRD/tmux.log" \
        COCKPIT_TUI_BIN="$HRD/fake/three" "$BASH" -c \
        '. "$1/scripts/lib/tui.sh" && hook_run sub-start' _ "$DIR" < "$HRD/pay" >&- 2>/dev/null
    printf '%s' "$?"
}
is "with its stdout closed, no tmux on PATH, or no tmux server: status 1 each, nothing on stdout" \
    "1|1 0|1 0" "$(hr_closed)|$(hr_odd "$HRD/empty")|$(
        hr_odd "$HRD/real:$PATH" -u TMUX_PANE TMUX_TMPDIR="$HRD/tt")"
# #2901: under Claude Code's env scrub a hook first asks its tmux server for the state folder
# (lib/hook.sh's scrub_state). A private server stopped with SIGSTOP never answers: the hook ends
# at that read's bound, exits 0 and prints nothing on stdout. A hook that waits on the server is
# ended by the row's own 15 s limit, as exit 124. T is the server's state while the hook ran.
if need_tmux "#2901: a hook under the env scrub ends while its tmux server is stopped"; then :; else
    HRS="cockpit-hrs-$$"; SOCKS="$SOCKS $HRS"
    "$TMUX_REAL" -L "$HRS" -f /dev/null new-session -d -s t -c "$HRD" 'exec sleep 3600' >/dev/null 2>&1
    hr_p=$(srv_pid -L "$HRS"); hr_st=''
    case $hr_p in '' | *[!0-9]*) ;; *)
        kill -STOP "$hr_p"
        env -u XDG_STATE_HOME CLAUDE_CODE_SUBPROCESS_ENV_SCRUB=1 HOME="$HRD" \
            TMUX="$SOCKDIR/$HRS,$hr_p,0" TMUX_PANE=%0 \
            timeout 15 "$DIR/scripts/agent-state" pre-tool < "$HRD/pay" > "$HRD/out" 2>/dev/null
        hr_rc=$?
        hr_st=$(ps -o stat= -p "$hr_p" 2>/dev/null | cut -c1)
        kill -CONT "$hr_p" ;;
    esac
    is "#2901: a hook under the env scrub ends while its tmux server is stopped: exit 0, nothing on stdout" \
        "0 0 T" "${hr_rc-} $(wc -c < "$HRD/out" | tr -d ' ') $hr_st"
    "$TMUX_REAL" -L "$HRS" kill-server >/dev/null 2>&1
fi
unset -f hr hr_odd hr_closed
unset hr_c hr_f hr_t hr_vh hr_rc hr_p hr_st HRS

echo "== poller: a sweep takes back a dead dir slot no pane holds, and signals nothing (#194) =="
av_setup
if need_tmux "poller config dirs" || [ ! -d /proc/self ]; then :; else
PD=$(mktmpd); PDS="cockpit-pd-$$"; SOCKS="$SOCKS $PDS"
mkdir -p "$PD/S" "$PD/bin"
cp "$AVF/working.json" "$PD/S/agents.json"
cp "$AVF/working.json" "$PD/default.json"; PDLOG="$PD/claude.log"; : > "$PDLOG"
# claude: the agents of the dir it was given, or of the default; it logs which it saw.
cat > "$PD/bin/claude" <<PDEOF
#!/bin/sh
printf 'cfg=%s\n' "\${CLAUDE_CONFIG_DIR-<unset>}" >> "$PDLOG"
if [ -n "\${CLAUDE_CONFIG_DIR:-}" ]; then cat "\$CLAUDE_CONFIG_DIR/agents.json"
else cat "$PD/default.json"; fi
PDEOF
chmod +x "$PD/bin/claude"
pd_tm() { "$TMUX_REAL" -L "$PDS" "$@"; }
fresh_server -L "$PDS" -f /dev/null -- -d -s t -x 80 -y 24 -c "$PD" 'exec -a claude bash'
PDT="$SOCKDIR/$PDS,0,0"
pd_tm set -g @cockpit_agents_glob '|claude|'
pd_tm set -g @cockpit_bg_poll 1
# A hook that saw a config dir sets this flag, and only then does a sweep read the dir slots (#194).
pd_tm set -g @cockpit_cfg_any 1
pd_tm set-environment -g PATH "$PD/bin:$AVBIN:$PATH"
# The server's own dir: the default poller must not take it for the panes with none (#194).
pd_tm set-environment -g CLAUDE_CONFIG_DIR "$PD/S"
# The start's job reads lib/xdg.sh from the plugin's folder (#2544).
pd_tm set-environment -g TMUX_COCKPIT_DIR "$DIR"
pd_yn() { "$@" && echo yes || echo no; }
pd_opt() { pd_tm show-option -gqv "$1"; }
# A dir slot whose poller is gone and whose dir no pane holds: the sweep takes it back, by
# compare-and-set, and the process at that pid is not signalled.
sleep 300 & PDSLEEP=$!; PDSLEEPS=$(pid_start "$PDSLEEP")
pd_tm set -g @cockpit_poll_pid_99 "$PDSLEEP" \; set -g @cockpit_poll_dir_99 "$PD/gone"
env -u COCKPIT_NO_AUTOSTART -u TMUX_PANE TMUX="$PDT" PATH="$AVREC:$PATH" \
    "$DIR/scripts/agent-state" sweep </dev/null >/dev/null 2>&1
is "a sweep takes back a dead dir slot no pane holds, and signals nothing" "|yes" \
   "$(pd_opt @cockpit_poll_pid_99)|$(pd_yn kill -0 "$PDSLEEP")"
pid_sig TERM "$PDSLEEP" "$PDSLEEPS" >/dev/null; wait "$PDSLEEP" 2>/dev/null
pd_tm kill-server
pd_polls() { polls_on "$PDS" /proc/[0-9]*; }   # live poller processes on this block's server
av_wait '[ "$(pd_polls)" = 0 ]'
end_block "$PD"
fi

echo "== workdir_ask and the poller's claude agents read end by their bounds (#746, #2255) =="
# workdir_ask (3 s) runs under timeout (#746), and
# the poller's claude agents read is its own, under its own 5 s deadline (#2255). On
# the suite's PATH the stdin read gets a writer that sends neither a newline nor EOF, and the two
# commands a fake that never answers: each must end at its bound, and rc 124 from the outer cap is
# a read with no bound. $NT/bin holds every command but timeout, where bound runs nothing (#2154):
# each site here says so in its own words and ends at once, and the board and claude log each call,
# so one that ran anyway shows. The poller, as a marked pane waits on its read, still reads claude
# there and ends it by its own deadline. A 125 that timeout passes on from its command is no
# missing timeout: bound gives it back as 1. Every run starts at once, each capped from outside. A
# log path comes in by an environment variable, so no script the block writes holds a path (#893).
# The subagent hooks' payload, a Stop's too since #2112 took agent-state's done, is cockpit-tui's
# own read, bounded with no timeout (#1621): the sub-* block and the #310 block hold it.
if need_tmux "bounds with no timeout on PATH"; then :; else
NT=$(mktmpd); mkdir -p "$NT/bin" "$NT/fake" "$NT/w" "$NT/state"
# First on a no-timeout PATH whose row reads it: a tmux that logs each call to $NT_TLOG, then
# runs the real one.
printf '%s\n' '#!/bin/sh' 'printf "%s\n" "$*" >> "$NT_TLOG"' 'exec "$NT_TMUX" "$@"' > "$NT/w/tmux"
# claude logs each call to $NT_CLOG and the board to $NT_BLOG, when set. The board answers
# --version, which lib/workdir.sh asks as it loads (#2146), and exits 0 on hook. Both hang on
# anything else.
printf '%s\n' '#!/bin/sh' '[ -z "${NT_CLOG-}" ] || echo "$*" >> "$NT_CLOG"' 'exec sleep 20' \
    > "$NT/fake/claude"
printf '%s\n' '#!/bin/sh' '[ -z "${NT_BLOG-}" ] || echo "$*" >> "$NT_BLOG"' \
    'case $1 in --version) echo "cockpit-tui 9.9.9"; exit 0 ;; hook) exit 0 ;; esac' \
    'exec sleep 20' > "$NT/fake/tui"
# x125: a board whose every call exits 125, the code timeout gives when it fails itself.
printf '%s\n' '#!/bin/sh' 'exit 125' > "$NT/fake/x125"
chmod +x "$NT/w/tmux" "$NT/fake/claude" "$NT/fake/tui" "$NT/fake/x125"
NTS="cockpit-nt-$$"; SOCKS="$SOCKS $NTS"
"$TMUX_REAL" -L "$NTS" -f /dev/null new-session -d -s t -c "$NT" 'exec -a claude sleep 300' \
    >/dev/null 2>&1
NTP=$("$TMUX_REAL" -L "$NTS" display -p -t t '#{pane_id}')
NTK=$("$TMUX_REAL" -L "$NTS" display -p '#{socket_path}')
"$TMUX_REAL" -L "$NTS" set -g @cockpit_agents_glob '|claude|' \; \
    set -p -t "$NTP" @cockpit_agentview 1 >/dev/null 2>&1
nt_r=""
nt_run() {                    # <name> <cap> <cmd...>: its exit status in $NT/<name>.rc
    local n=$1 c=$2; shift 2
    ( timeout "$c" "$@" >/dev/null 2>&1; echo $? > "$NT/$n.rc" ) & nt_r="$nt_r $!"
}
nt_run workdir 8 env PATH="$PATH" COCKPIT_TUI_BIN="$NT/fake/tui" \
    bash -c '. "$1/scripts/lib/workdir.sh"; workdir_ask %0' _ "$DIR"
nt_run poll 11 env -u CLAUDE_CONFIG_DIR PATH="$NT/fake:$PATH" TMUX="$NTK,0,0" \
    "$COCKPIT_TUI_BIN" poll --once
# shellcheck disable=SC2086  # a list of pids
wait $nt_r
# #2640: a workdir cut off by its bound is no answer: status 4, not "nothing" with status 0.
is "workdir_ask ends by its 3 s bound, with timeout: status 4 (#2640)" "4" "$(cat "$NT/workdir.rc")"
is "the poller's claude agents read ends by its 5 s bound, with timeout" "0" "$(cat "$NT/poll.rc")"
"$TMUX_REAL" -L "$NTS" kill-server >/dev/null 2>&1
unset -f nt_run
unset NT NTS NTP NTK nt_w nt_r nt_f nt_d nt_p nt_path nt_n nt_s nt_l nt_bm nt_bf nt_line
fi

echo "== Add account's window clears a kept setup-token from its screen, history and buffers (#1817) =="
# `cockpit-tui accounts add %N` opens a window that logs a new account in under the folder it makes,
# .claude-2 here. The stub claude's login ends at once and its auth status says the folder is
# logged in, so the window offers the setup-token step. The offer's y runs the stub's
# setup-token, which draws a marker line, 40 lines more, so the marker scrolls into the pane's
# history, then a made-up token, which stays on its screen, and holds while ALSOUT.sthold is there.
# Two tmux buffers are there before the paste: one that is exactly the token, and one that holds
# it among other text.
if need_tmux "Add account's setup-token step"; then :; else
ALS="cockpit-als-$$"; SOCKS="$SOCKS $ALS"
alsd=$(cd -P "$(mktmpd)" && pwd); alsh="$alsd/h"
mkdir -p "$alsh/.claude"
printf '%s\n' '#!/bin/sh' \
    'if [ "$*" = "auth status" ]; then echo "{\"loggedIn\":true}"; exit 0; fi' \
    'if [ "$*" = "setup-token" ]; then' \
    '    echo zzmark-setup-token-screen; seq -f zzfill%g 40; echo sk-ant-oat01-zzFakeTestValue_0001' \
    '    n=0' \
    '    while [ -e "$ALSOUT.sthold" ] && [ "$n" -lt 200 ]; do sleep 0.1; n=$((n + 1)); done' \
    '    exit 0' \
    'fi' \
    'echo up > "$ALSOUT.up"; exit 0' > "$alsd/zzclaude"
chmod +x "$alsd/zzclaude"
# /bin/sh runs each window's command, as tmux's own default-shell is.
SUITE_IDLE="$SUITE_IDLE" fresh_server -L "$ALS" -f /dev/null -- -d -s t -x 120 -y 30 -c "$alsd" \
    "$SUITE_PANE"
"$TMUX_REAL" -L "$ALS" set -g default-shell /bin/sh \; \
    set -g @cockpit_tui_cmd "$(tq "$COCKPIT_TUI_BIN")" \; \
    set-environment -g HOME "$alsh" \; set-environment -g COCKPIT_CLAUDE "$alsd/zzclaude" \; \
    set-environment -g ALSOUT "$alsd/out" \
    >/dev/null 2>&1
alsp=$("$TMUX_REAL" -L "$ALS" display -p -t t: '#{pane_id}' 2>/dev/null)
alstv=sk-ant-oat01-zzFakeTestValue_0001
"$TMUX_REAL" -L "$ALS" set-buffer -b zzexact "$alstv" \; set-buffer -b zzpart "x $alstv y" \
    >/dev/null 2>&1
: > "$alsd/out.sthold"
HOME="$alsh" COCKPIT_CLAUDE="$alsd/zzclaude" TMUX="$SOCKDIR/$ALS,0,0" \
    "$COCKPIT_TUI_BIN" accounts add "$alsp" >/dev/null 2>&1
until_file "$alsd/out.up" up
until_cap "$ALS" t:1 '*Enter to skip:*'
# a token pasted at the offer by mistake goes too
"$TMUX_REAL" -L "$ALS" send-keys -t t:1 -l "$alstv"
until_cap "$ALS" t:1 "*$alstv*"
"$TMUX_REAL" -L "$ALS" send-keys -t t:1 Enter
until_cap "$ALS" t:1 '*once more.*Enter to skip:*'
case $("$TMUX_REAL" -L "$ALS" capture-pane -p -J -S - -t t:1 2>/dev/null) in *"$alstv"*) alsoff=kept ;; *) alsoff=gone ;; esac
"$TMUX_REAL" -L "$ALS" send-keys -t t:1 y Enter
until_cap "$ALS" t:1 "*$alstv*"
alsts=$("$TMUX_REAL" -L "$ALS" capture-pane -p -J -S - -t t:1 2>/dev/null)
rm -f "$alsd/out.sthold"
until_cap "$ALS" t:1 "*Paste 2's setup-token, then press Enter:*"
"$TMUX_REAL" -L "$ALS" send-keys -t t:1 -l "$alstv"
"$TMUX_REAL" -L "$ALS" send-keys -t t:1 Enter
until_cap "$ALS" t:1 '*Enter closes this window*'
# The marker was in the window's history and the token on its screen while setup-token held: the
# control.
case $alsts in *zzmark-setup-token-screen*"$alstv"*) alstc=seen ;; *) alstc=unseen ;; esac
case $("$TMUX_REAL" -L "$ALS" capture-pane -p -J -S - -t t:1 2>/dev/null) in
    *zzmark-setup-token-screen* | *"$alstv"*) alstc="$alstc|kept" ;;
    *) alstc="$alstc|gone" ;;
esac
is "after the setup-token step the window's screen and history hold neither the token nor its screen (#1817)" \
    "gone|seen|gone" "$alsoff|$alstc"
case $("$TMUX_REAL" -L "$ALS" capture-pane -p -J -t t:1 2>/dev/null) in
    *"removed 1 tmux buffers that held the token"*) alstc=said ;;
    *) alstc=unsaid ;;
esac
is "a tmux buffer that is exactly the kept token goes and is counted, one that holds more stays (#1817)" \
    "said|zzpart" \
    "$alstc|$("$TMUX_REAL" -L "$ALS" list-buffers -F '#{buffer_name}' 2>/dev/null | grep -E '^zz' | sort | paste -sd' ')"
# and when Ctrl-C ends the question with the token typed in it
"$TMUX_REAL" -L "$ALS" kill-window -t t:1
HOME="$alsh" COCKPIT_CLAUDE="$alsd/zzclaude" TMUX="$SOCKDIR/$ALS,0,0" \
    "$COCKPIT_TUI_BIN" accounts add "$alsp" >/dev/null 2>&1
until_cap "$ALS" t:1 '*Enter to skip:*'
"$TMUX_REAL" -L "$ALS" send-keys -t t:1 -l "$alstv"
until_cap "$ALS" t:1 "*$alstv*" && alsoff=seen || alsoff=unseen
"$TMUX_REAL" -L "$ALS" send-keys -t t:1 C-c
until_cap "$ALS" t:1 '*stopped by Ctrl-C*Enter closes this window*'
case $("$TMUX_REAL" -L "$ALS" capture-pane -p -J -S - -t t:1 2>/dev/null) in *"$alstv"*) alsoff="$alsoff|kept" ;; *) alsoff="$alsoff|gone" ;; esac
is "a token pasted at the setup-token question goes from the window at Ctrl-C too (#1817)" "seen|gone" "$alsoff"
end_block "$alsd" -L "$ALS"
unset alsd alsh alsp alstv alsts alstc alsoff
fi

echo "== a partial clone's lazy fetch cannot run the repo's planted remote config through git.sh's git (#217) =="
# c's HEAD blob is missing, so a diff fetches it through the remote the repo names.
LF=$(mktmpd); LFM="$LF/marker"
# The paths go into the generated scripts single-quoted: a space in TMPDIR split the marker's
# path, and the script appended to a file outside the suite's scratch (#820). tq puts a ' or a
# \ outside the quotes, as scripts/lib/fmt.sh's shq does, so a ' in TMPDIR holds too (#827).
printf '#!/bin/sh\necho up >> %s\nexit 1\n' "$(tq "$LFM")" > "$LF/up"; chmod +x "$LF/up"
# git percent-decodes a file:// URL, so the clone takes its from file_url: a raw one
# fails under a TMPDIR holding %20, and the chain sets no plant (#827).
( export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
  git init -q -b main "$LF/src" && cd "$LF/src" && git config uploadpack.allowFilter true \
  && printf 'a\n' > f.txt && git add -A && git commit -qm 1 \
  && git clone -q --filter=blob:none "$(file_url "$LF/src")" "$LF/c" \
  && printf 'b\n' >> f.txt && git commit -qam 2 \
  && cd "$LF/c" && git fetch -q && git reset -q --soft origin/main \
  && git config remote.origin.uploadpack "$(tq "$LF/up")" \
  && git config protocol.file.allow always ) >/dev/null 2>&1
# git runs uploadpack through a shell, so it holds the path quoted. The file:// remote is
# unpinned: up fires whatever path git reads from it (#827).
git -C "$LF/c" diff --numstat HEAD >/dev/null 2>&1
is "the planted remote fires under plain git (file)" "up" "$(head -1 "$LFM" 2>/dev/null)"
rm -f "$LFM"
( . "$DIR/scripts/lib/git.sh"; git -C "$LF/c" diff --numstat HEAD ) >/dev/null 2>&1
is "not through git.sh's git (file)" "" "$(cat "$LFM" 2>/dev/null)"
rm -rf "$LF"; unset LF LFM

echo "== git.sh on a failed filter-config read runs no filter and refuses (#2538) =="
# A repo's config can plant a filter driver whose command git runs as the user. Every git that
# could run one first reads the filter config and blanks each driver it names. The read exits 0
# with drivers or with none; any other end leaves the drivers unknown, so no such git starts.
# A fake git first on PATH kills itself for config and runs the real git for the rest: the
# config read is the only failure. The repo's clean filter touches a marker, its file modified.
CRD=$(mktmpd)
cr_repo() {   # <name>: a fresh repo at $CRD/<name>, its filter's marker $CRD/<name>.ran
    local r=$CRD/$1
    git init -q "$r" && printf 'one\n' > "$r/f" && git -C "$r" add f &&
        git -C "$r" -c user.name=t -c user.email=t@t -c commit.gpgsign=false commit -q -m one &&
        git -C "$r" config filter.mark.clean "touch $(tq "$r.ran"); cat" &&
        printf 'f filter=mark\n' > "$r/.gitattributes" && printf 'two\n' > "$r/f"
}
mkdir "$CRD/self"
printf '#!/bin/sh\nfor a; do [ "$a" = config ] && kill -KILL $$; done\nexec %s "$@"\n' \
    "$(tq "$(command -v git)")" > "$CRD/self/git"
chmod +x "$CRD/self/git"
cr_repo gs
cr_out=$( ( PATH="$CRD/self:$PATH"; . "$DIR/scripts/lib/git.sh"; git -C "$CRD/gs" diff > /dev/null; echo "rc=$?" ) 2>&1)
is "#2538: git.sh on a config read that fails runs no filter and refuses" \
   "absent|git.sh: refusing: git config could not read the repo's config (rc 137)|rc=1" \
   "$([ -e "$CRD/gs.ran" ] && echo ran || echo absent)|$(printf '%s\n' "$cr_out" | paste -sd'|')"
unset CRD cr_out
unset -f cr_repo

echo "== tree_diff: an inherited GIT_DIR never reviews another repo (#475) =="
# A dotfiles setup can export GIT_DIR into tmux's environment, and every popup
# inherits it. FAIL-first: on the old code it turned the diff into the other repo's.
RVENV=$(mktmpd)
(
  export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
  for r in pane other; do
    mkdir "$RVENV/$r" && cd "$RVENV/$r" || exit
    git init -q -b main .
    printf '%s\n' "$r one" > "$r.txt"; git add -A; git commit -q -m init
    printf '%s\n' "$r one" "$r CHANGED" > "$r.txt"
  done
) >/dev/null 2>&1
is "GIT_DIR naming another repo leaves the pane's numstat" "1	0	pane.txt" \
   "$(export GIT_DIR="$RVENV/other/.git"; tdiff "$RVENV/pane" --numstat)"
rm -rf "$RVENV"

echo "== own_tmpdir and own_tmpfile take mktemp's answer only when it is a fresh dir or file of the user's own (#947, #1322) =="
# lib/tmpdir.sh, the checks every rm -rf'd temp dir and every temp file its caller writes, then
# removes or renames, go through. own_tmpdir_why and own_tmpfile_why name the first check that
# refused: a dir with a file in it, and a 0600 file with a line in it, are refused by the
# nonempty check, and <var> is left empty. The real mktemp's answer is taken. Each answer is
# judged from a cwd under scratch.
OT=$(mktmpd); mkdir -p "$OT/bin" "$OT/cwd" "$OT/t" "$OT/full"
echo keep > "$OT/full/canary"; echo keep > "$OT/fullf"; chmod 600 "$OT/fullf"
ot_run() {                    # <own_tmpdir|own_tmpfile> <answer|real> -> "<status> <why> [<var>]"
    case $2 in
        real) rm -f "$OT/bin/mktemp" ;;
        *)    printf '#!/bin/sh\nprintf "%%s\\n" %s\n' "$(tq "$2")" > "$OT/bin/mktemp"
              chmod +x "$OT/bin/mktemp" ;;
    esac
    (cd "$OT/cwd" && env PATH="$OT/bin:$PATH" TMPDIR="$OT/t" bash -c \
        '. "$1"; v=stale; "$2" v; rc=$?; w=$2_why; printf "%s %s [%s]" "$rc" "${!w}" "$v"' _ \
        "$DIR/scripts/lib/tmpdir.sh" "$1" 2>/dev/null)
}
is "own_tmpdir: a mktemp answering a dir with a file in it is refused by the nonempty check" \
   "1 nonempty []" "$(ot_run own_tmpdir "$OT/full")"
is "own_tmpfile: a mktemp answering a 0600 file with a line in it is refused by the nonempty check" \
   "1 nonempty []" "$(ot_run own_tmpfile "$OT/fullf")"
ot_o=$(ot_run own_tmpdir real); ot_v=${ot_o#*[}; ot_v=${ot_v%]}
is "own_tmpdir: the real mktemp's answer is taken: status 0, no reason, a dir under TMPDIR" \
   "0  |$(cd "$OT/t" && pwd -P)" "${ot_o%%[*}|${ot_v%/*}"
ot_o=$(ot_run own_tmpfile real); ot_v=${ot_o#*[}; ot_v=${ot_v%]}
is "own_tmpfile: the real mktemp's answer is taken: status 0, no reason, a file under TMPDIR" \
   "0  |$(cd "$OT/t" && pwd -P)" "${ot_o%%[*}|${ot_v%/*}"
rm -rf "$OT"; unset -f ot_run; unset OT ot_o ot_v

echo "== agent-state account-mod held marks the mod held and unsets the pane's bill (#2331) =="
# The account mod (mods/cockpit-events/hooks/account.js) runs agent-state account-mod for its own
# pane: held goes to @cockpit_bill_mod, and also unsets the pane's bill, its file and what the
# mod said (#2331). Two panes, and the write names the first: the second keeps its bill.
if need_tmux "agent-state account-mod held"; then :; else
AMM="cockpit-amm-$$"; SOCKS="$SOCKS $AMM"
ammd=$(cd -P "$(mktmpd)" && pwd)
fresh_server -L "$AMM" -f /dev/null -- -d -s t -x 80 -y 24 -c "$ammd" 'exec sleep 3600'
amma=$("$TMUX_REAL" -L "$AMM" display -p -t t: '#{pane_id}' 2>/dev/null)
ammb=$("$TMUX_REAL" -L "$AMM" split-window -d -P -F '#{pane_id}' -t t: -c "$ammd" \
    'exec sleep 3600' 2>/dev/null)
# <account-mod args> -> its output, then |rc=<exit>. account-mod runs with no CLAUDE_PID at all.
amm_run() {
    local out rc
    out=$(unset CLAUDE_PID
          TMUX="$SOCKDIR/$AMM,0,0" TMUX_PANE="$ammb" "$DIR/scripts/agent-state" account-mod "$@" 2>&1)
    rc=$?
    printf '%s|rc=%s' "$out" "$rc"
}
amm_opts() {
    "$TMUX_REAL" -L "$AMM" list-panes -t t: -F '#{pane_id}=#{@cockpit_bill_mod}/#{@cockpit_bill_said}' \
        2>/dev/null | paste -sd' '
}
# The second pane's bill stays: held unsets the first pane's alone.
"$TMUX_REAL" -L "$AMM" set -p -t "$amma" @cockpit_bill 2 \; set -p -t "$amma" @cockpit_bill_file "$ammd/t" \; \
    set -p -t "$amma" @cockpit_bill_said 'on 2' \; set -p -t "$amma" @cockpit_rl_from 5 \; \
    set -p -t "$ammb" @cockpit_bill 3 \; set -p -t "$ammb" @cockpit_rl_from 5 >/dev/null 2>&1
ammo="$(amm_run "$amma" held) $(amm_opts) $("$TMUX_REAL" -L "$AMM" list-panes -t t: \
    -F '#{pane_id}=#{@cockpit_bill}/#{@cockpit_bill_file}/#{@cockpit_rl_from}' 2>/dev/null | paste -sd' ')"
is "account-mod held marks the mod held and unsets the pane's bill, its file and what the mod said (#2331)" \
    "|rc=0 $amma=held/ $ammb=/ $amma=// $ammb=3//5" "$ammo"
end_block "$ammd" -L "$AMM"
unset -f amm_run amm_opts
unset AMM ammd amma ammb ammo
fi

echo "== tmux-open-path: a clicked file name is never run as a tmux format (#289) =="
# new-window -n expands #(): a repo file named for a command ran it on the click. Real
# server, since only tmux knows what it expands. A file name holds no /, so the marker's
# path is OXM in the server's environment, which a #() job's sh reads.
if need_tmux "open-path format escaping"; then :; else
OX="cockpit-ox-$$"; SOCKS="$SOCKS $OX"; OXD=$(mktmpd)
oxf='x#(touch${IFS}$OXM).txt'   # no spaces: the line splits on them
: > "$OXD/$oxf"
"$TMUX_REAL" -L "$OX" -f /dev/null new-session -d -s t -c "$OXD" -x 100 -y 30 \
    'exec sleep 3600' >/dev/null 2>&1
OXP=$("$TMUX_REAL" -L "$OX" list-panes -t t -F '#{pane_id}')
"$TMUX_REAL" -L "$OX" set-environment -g OXM "$OXD/pwned"
"$TMUX_REAL" -L "$OX" set -g @cockpit_editor true
"$TMUX_REAL" -L "$OX" set -g remain-on-exit on    # the editor (true) exits at once
"$TMUX_REAL" -L "$OX" set -p -t "$OXP" @cockpit_click_line "error in $oxf:3"
"$TMUX_REAL" -L "$OX" run-shell "$(printf %q "$DIR/scripts/tmux-open-path") c1 $OXP $OXP" >/dev/null 2>&1
until_out '*.txt' "$TMUX_REAL" -L "$OX" list-windows -t t -F '#{window_name}'
sleep 0.5    # a #() job, had one started, runs in the background
is "a click opens a window named for the file, literally, and nothing in the name ran" \
   "$oxf absent" \
   "$("$TMUX_REAL" -L "$OX" list-windows -t t -F '#{window_name}' 2>/dev/null | tail -n 1) $(
      [ -e "$OXD/pwned" ] && echo present || echo absent)"
# A .md file: the viewer's popup title (-T) and code's run-shell expand formats too. No client
# is attached, so a tmux in front answers the client list and logs the -T it is handed for the
# popup: with every ## taken out, a #( left in it is live, and tmux would run it. Every
# other call goes to the real tmux. code is a stub that logs its argv, found on the server's
# PATH as the run-shell job finds it, so that road runs on the real server and the marker
# says whether its #() ran.
oxm='y#(touch${IFS}$OXM).md'
: > "$OXD/$oxm"; mkdir -p "$OXD/bin"
{ printf '#!/bin/sh\n[ "$1" != -u ] || shift\ncase "$1" in\n    list-clients) printf "x\\0371\\n"; exit 0 ;;\n'
  printf '    display-popup) t=; while [ $# -gt 0 ]; do [ "$1" = -T ] && t=$2; shift; done\n'
  printf '        printf "%%s\\n" "$t" > %s; exit 0 ;;\nesac\n' "$(tq "$OXD/title")"
  printf 'exec %s "$@"\n' "$(tq "$TMUX_REAL")"; } > "$OXD/bin/tmux"
printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> %s\n' "$(tq "$OXD/code.argv")" > "$OXD/bin/code"
chmod +x "$OXD/bin/tmux" "$OXD/bin/code"
"$TMUX_REAL" -L "$OX" set-environment -g PATH "$OXD/bin:$PATH"
"$TMUX_REAL" -L "$OX" set -gu @cockpit_editor
"$TMUX_REAL" -L "$OX" set -p -t "$OXP" @cockpit_click_line "see $oxm"
"$TMUX_REAL" -L "$OX" run-shell "$(printf %q "$DIR/scripts/tmux-open-path") c1 $OXP $OXP" >/dev/null 2>&1
"$TMUX_REAL" -L "$OX" set -g @cockpit_md_view off
"$TMUX_REAL" -L "$OX" run-shell "$(printf %q "$DIR/scripts/tmux-open-path") c1 $OXP $OXP" >/dev/null 2>&1
until_out '?*' cat "$OXD/code.argv" >/dev/null
sleep 0.5    # a #() job, had one started, runs in the background
oxt=$(sed 's/##//g' "$OXD/title" 2>/dev/null)
is "a clicked .md whose name holds #(...) runs nothing from the viewer's popup title or code's run-shell" \
   "title clean, code ran, absent" \
   "$(case $oxt in '') echo 'no popup' ;; *'#('*) echo "title live [$oxt]" ;; *) echo 'title clean' ;; esac), $(
      [ -s "$OXD/code.argv" ] && echo 'code ran' || echo 'no code'), $(
      [ -e "$OXD/pwned" ] && echo present || echo absent)"
end_block "$OXD" -L "$OX"
unset OX OXD OXP oxf oxm oxt
fi

echo "== poller: a tick with no layout record saves the layout, by the timer (#1691 task 6) =="
# The real poller, one tick (--once), on a private server with the restore decided and the agent
# list cockpit.tmux sets (a timed save refuses with none, #2066). With no @cockpit_layout_last
# the save is due: the tick runs `layout save --auto timer` with this tree's binary, which saves
# to the block's own XDG_STATE_HOME and records the save.
if need_tmux "poller layout timer" || [ ! -d /proc/self ]; then :; else
LTD=$(mktmpd); LTS="cockpit-lt-$$"; SOCKS="$SOCKS $LTS"; mkdir -p "$LTD/w" "$LTD/h"
fresh_server -L "$LTS" -f /dev/null -- -d -s t -x 80 -y 24 -c "$LTD/w" 'exec sleep 300'
"$TMUX_REAL" -L "$LTS" set -g @cockpit_restore_decided 1 \; set -g @cockpit_agents_glob '|claude|'
lt_rc=$(env -u TMUX_PANE -u COCKPIT_POLL_KEY -u CLAUDE_CONFIG_DIR TMUX="$SOCKDIR/$LTS,0,0" \
    HOME="$LTD/h" XDG_STATE_HOME="$LTD/state" timeout 20 "$COCKPIT_TUI_BIN" poll --once \
    </dev/null >/dev/null 2>&1; echo $?)
lt_list=$(XDG_STATE_HOME="$LTD/state" "$COCKPIT_TUI_BIN" layout list 2>/dev/null)
is "no record: a tick saves, by the timer trigger, and the record says so" \
   "0|1|timer	saved $(printf '%s\n' "$lt_list" | head -1 | cut -f1)" \
   "$lt_rc|$(printf '%s\n' "$lt_list" | grep -c .)|$("$TMUX_REAL" -L "$LTS" show -gqv @cockpit_layout_last | cut -f2-)"
end_block "$LTD" -L "$LTS"
unset LTD LTS lt_rc lt_list
fi

flop_left
feed_left
printf '  %d passed, %d failed, %d skipped\n' "$pass" "$fail" "$skipped"
[ "$fail" -eq 0 ] || exit 1
