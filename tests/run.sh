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
# Columns, not bytes and not characters-if-the-locale-happens-to-be-UTF-8. The
# pickers' lines carry …, ◆, ⑂ and ↵, and awk's length(), bash's ${#s} and
# `wc -m` all count BYTES under the C locale a CI box may well be in. Dropping
# UTF-8 continuation bytes and ANSI runs leaves one count per character.
ESC=$(printf '\033')
ncols() {                     # <string> -> the columns it draws in
    printf '%s' "$1" | LC_ALL=C sed "s/${ESC}\\[[0-9;]*m//g" \
        | LC_ALL=C tr -d '\200-\277' | LC_ALL=C wc -c | tr -d ' '
}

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
# `exit` and the exit trap's first line, where no line of the script runs and so no row of the
# #1107 block can hold. suite_clean, cleanup and every other exit trap of the run's own shell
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
flop_left() {                 # [dir] -> a bad row for each r.* whose call was never retried, and
                              # with no dir each socket refusal a subshell made (#195)
    local r a k
    for r in "${1:-$FLOP}"/r.*; do
        [ -e "$r" ] || continue
        a=$(cat "$r") k=${r##*/r.}
        k=${k//__/$'\1'}; k=${k//_./\/}; k=${k//$'\1'/_}   # the key back to its socket path
        bad "new-session after kill-server on $k goes through fresh_server (#573)" \
            "a retry with the same argv" "${a%.}, refused and never retried"
    done
    # the run's own tail (no dir): refusals a subshell made, whose count was lost (#195)
    [ $# -gt 0 ] || { sock_left; beside_left; tt_left; }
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
unset COCKPIT_READONLY COCKPIT_PANEL_NOTE COCKPIT_REVIEW_BASE COCKPIT_PROC_DIR COCKPIT_MANAGED_DIR COCKPIT_POLL_KEY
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
unset NO_COLOR COCKPIT_GLYPHS COCKPIT_PANEL_MODEL COCKPIT_PANEL_EFFORT COCKPIT_PANEL_TIMEOUT
unset COCKPIT_PANEL_MODE COCKPIT_PANEL_DROPPED COCKPIT_PANEL_HIDE_TAKEN COCKPIT_VIEW_ASK
unset COCKPIT_VIEW_BACK COCKPIT_BASKET_PANE COCKPIT_FILES_STATE COCKPIT_TEST_TMUX_GUARD
unset COCKPIT_GITHUB COCKPIT_TUI_RELEASES COCKPIT_TUI_REPO TM_SID TM_CLIENT TM_PANE TM_POPUP
unset TM_NEEDS MD_EDIT REVIEW_PANE_ID REVIEW_CLIENT
# The key cockpit-panel tells the binary (#1121): a caller's would name a key in the help.
unset COCKPIT_PANEL_KEY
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
# A folder of its own, not $SHIM: the #895 rows strip every folder that holds a claude and
# must keep the tmux shim. A block that puts its own stub first still wins.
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
# For a block that runs a suite nested under a TMUX_TMPDIR of its own (#1104): whether a
# suite's socket there can bind, and the end of what servers it left. In the prelude, so a
# block above the #1104 block has them too: bash defines a function where it reads it (#1145).
sock_long() {                 # <TMUX_TMPDIR> -> true when a suite's socket under it,
    # <it>/tmux-<uid>/cockpit-suite-<pid of up to 7 digits>, passes 107 bytes: none binds there
    [ $# -eq 1 ] || { bad "sock_long takes one folder" "1" "$#"; return 0; }
    [ $((${#1} + ${#UID} + 28)) -gt 107 ]
}
sock_sweep() {                # <TMUX_TMPDIR>... -> each server on a socket in its tmux-* folders
    local d s                 # is ended by that socket, silently
    for d; do
        for s in "$d"/tmux-*/*; do
            [ -S "$s" ] && "$TMUX_REAL" -S "$s" kill-server >/dev/null 2>&1
        done
    done
}
# How many servers listen on a socket under <dir>, from /proc/net/unix, which keeps a bound
# path after its file is gone. Read once none is left or the polls run out: kill-server
# returns before its server has closed the socket (#547, #573), so one read right after a
# nested run's cleanup could count a server on its way out (#1228). One that stays is
# counted. The caller checks that /proc/net/unix can be read.
listeners_in() {              # <dir> -> the count
    [ $# -eq 1 ] && [ -n "$1" ] || { bad "listeners_in takes one folder" "<dir>" "$*"; return 1; }
    until_out 0 grep -cF " $1/" /proc/net/unix
    grep -cF " $1/" /proc/net/unix
}
# For a block that ends a copy by signals. In the prelude, so the par.sh block above #900 has
# it too: bash defines a function where it reads it (#1145).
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
# A tmux whose display-popup is an overlay on the client (3.8 and older), sized against the
# client (cmd-display-menu.c:602, :612 in 3.8). tmux next-3.9, master, makes it a floating modal
# pane, sized against the window (cmd-display-menu.c:492, :502 at a73616d7, #1248).
popup_overlay() { case $("$TMUX_REAL" -V) in 'tmux '[12].*|'tmux 3.'[0-8]*) return 0 ;; esac; return 1; }
st()    { "$DIR/scripts/agent-state" "$@"; }
# A Notification on the suite's pane as its own hook: cockpit-tui's hook writes it, in a tmux pane
# alone (#2069, #2112).
stn()   { TMUX="$SOCKDIR/$SUITE_SOCK,0,0" TMUX_PANE="$PANE" st notify; }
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
# A glibc UTF-8 locale in which bash's regex [0-9] matches ² and ١: en_US.UTF-8, built once
# under $STATE with localedef (C.UTF-8, on every image, does not widen it). Prints the LOCPATH
# dir. 1 when none loads or it does not widen: the caller fails its row, never runs it in C
# (#830). docs/install.md names what it needs: localedef and the en_US source (#757).
utf8_loc() {
    local d="$STATE/utf8loc"
    if [ ! -d "$d/en_US.UTF-8" ]; then
        mkdir -p "$d" && localedef -i en_US -f UTF-8 "$d/en_US.UTF-8" >/dev/null 2>&1
    fi
    LOCPATH=$d LC_ALL=en_US.UTF-8 bash -c '[[ ² =~ ^[0-9]$ && ١ =~ ^[0-9]$ ]]' 2>/dev/null ||
        return 1
    printf '%s' "$d"
}
# A file:// URL for a fixture dir under TMPDIR: curl rejects a raw space, and reads %xx as an
# escape, so % is encoded first, then the space (#818). Only those two: mktemp's own names
# hold neither, and the other characters curl rejects (# ? [ ] { }, a tab, a newline) can
# reach a path only from the caller's TMPDIR prefix, which is not supported.
file_url() { local p=${1//%/%25}; printf 'file://%s' "${p// /%20}"; }
# standin_start <dir> <root> <once|always>: an HTTP stand-in on 127.0.0.1 for the download rows
# (#1803, #1836). It answers 618, the status github.com sent to release downloads on CI runs:
# once, to the first GET of each path, which then gets its file under <root> (404 when there is
# none), or always. Each GET's path is a line in <dir>/served. It serves until standin_stop, 120 s
# at most. Started in this shell, never in a $( ), so SI_PID is this shell's child. Sets SI_PID
# and SI_URL. A row that runs curl against it unsets the proxies.
standin_start() {
    SI_DIR=$1 SI_PID='' SI_URL=''
    mkdir -p "$1" && : > "$1/served" || return 1
    cat > "$1/standin.py" <<'SIPY'
import http.server, os, sys, time, urllib.parse
port_file, served, root, mode, stop = sys.argv[1:6]
seen = set()
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        path = urllib.parse.unquote(self.path)
        with open(served, 'a') as f:
            f.write(path + '\n')
        file = os.path.join(root, path.lstrip('/'))
        if mode == 'always' or path not in seen:
            seen.add(path)
            code, body = 618, b'refused\n'
        elif os.path.isfile(file):
            with open(file, 'rb') as f:
                code, body = 200, f.read()
        else:
            code, body = 404, b'none\n'
        self.send_response(code)
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *args):
        pass
srv = http.server.HTTPServer(('127.0.0.1', 0), H)
srv.timeout = 0.2
with open(port_file + '.tmp', 'w') as f:
    f.write(f'{srv.server_address[1]}\n')
os.replace(port_file + '.tmp', port_file)
end = time.time() + 120
while time.time() < end and not os.path.exists(stop):
    srv.handle_request()
SIPY
    python3 -I "$1/standin.py" "$1/port" "$1/served" "$2" "$3" "$1/stop" & SI_PID=$!
    until_file "$1/port" '[0-9]*' || return 1
    SI_URL="http://127.0.0.1:$(cat "$1/port")"
}
standin_stop() { : > "$SI_DIR/stop"; wait "$SI_PID"; }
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
# u_shim <file> <tmux> <sh lines>: a tmux at <file> that runs <sh lines> on its words with a
# leading -u set aside, as cockpit-tui starts each tmux call with one (tui/src/data.rs,
# split_tmux_argv), then runs <tmux> with the words as they came. Defined up here: par.sh writes
# a block's functions in source order, and the first user is the 40 windows block.
u_shim() {
    { printf '#!/bin/sh\nu=\n[ "$1" = -u ] && { u=-u; shift; }\n'
      printf '%s\n' "$3"
      printf 'exec %s $u "$@"\n' "$(tq "$2")"; } > "$1" && chmod +x "$1"
}
# A default-shell that reads a -c line only where fish and sh read it alike (#1441, #1456). tmux
# runs a popup's one-string command with the session's default-shell, and fish refuses a whole
# line that holds sh syntax it lacks: it runs none of it and exits 127 (fish 4.9.3
# src/bin/fish.rs:192-208). $?, ${...} and a bare a=b are such syntax (src/parse_util.rs:1373-1390,
# src/ast.rs:2429-2447), and its read takes no -r (src/builtins/read.rs:67). fish is not on the CI
# images, so it is modelled here. The line is walked as sh reads it. Outside '...' it may hold
# letters, digits, blanks and _=/.,:%@+- and the \' and \\ that shq writes. Inside '...' it may
# hold anything but a \ before a \ or a ': fish reads those two as escapes there, \\ as one \ and
# \' as a ' that does not end the quote (doc_src/language.rst:77), where sh reads each byte as it
# is (#1468). Any other line, or a quote left open, is refused as fish refuses one, and sh runs
# the rest. Without -c it hands its arguments to sh. POSIX awk only: mawk and gawk both run it.
words_shell() {               # <dir> -> <dir>/zzstub-words
    cat > "$1/zzstub-words" <<'WSEOF'
#!/bin/sh
[ "${1-}" = -c ] || exec sh "$@"
if ! printf '%s' "$2" | LC_ALL=C awk '
    { s = s (NR > 1 ? " " : "") $0 }
    END {
        ok = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_=/.,:%@+ -"
        n = length(s); q = 0
        for (i = 1; i <= n; i++) {
            c = substr(s, i, 1); d = substr(s, i + 1, 1)
            if (q) {
                if (c == "\047") q = 0
                else if (c == "\\" && (d == "\\" || d == "\047")) exit 1
            } else if (c == "\047") q = 1
            else if (c == "\\" && (d == "\\" || d == "\047")) i++
            else if (index(ok, c) == 0) exit 1
        }
        exit q
    }'; then
    printf 'zzstub-words: refused, not plain words: %s\n' "$2" >&2; exit 127
fi
exec sh -c "$2"
WSEOF
    chmod +x "$1/zzstub-words"
}
# cut_server <dir> <-L name> <new-session args...>: a private server on that socket, started
# with tests/cutclock.c (#736) built into <dir> and preloaded, so that tmux's 100 ms format
# time limit can be made to cut at a chosen call. The clock is inert until armed: `<dir>/cutarm
# J`, a script any shell runs, arms it at the J-th clock call from then on, and 0 disarms.
# Each counted call adds a line to <dir>/log. CUT_WHY says why when it returns non-zero.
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
# 1 to 3, so a run can tag what it makes as its own. A run whose hook says tmux did not answer in
# 2 s, with or without the call's word (data::no_answer's words for data::TMUX_WAIT, the bound the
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
        grep -qE -e 'tmux-cockpit: cockpit-tui hook .*tmux did not answer( [^ ]+)? in 2 s' \
            -e '^cockpit-tui: workdir --set: tmux did not answer( [^ ]+)? in 2 s' "$inv" || return 0
    done
    echo "the walk's run of $run at J=$j: tmux did not answer in 2 s, 3 runs"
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
# <socket> <ctl-pane>  tmux-review -p opens the pane's review loop at once
review_enter() {
    need_sock "$1" review_enter || return 1
    until_cap "$1" "$2" '*review · base*'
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
# popup_shut <socket> <outer target> <title>: prints shut once the popup with that border title is
# gone from the outer pane that shows the client. A key the closing popup takes is lost (#2776),
# and what the popup's command drew is no sign: a picker leaves its alternate screen as it exits,
# and the popup stays open until the command's last line ran. Lines that hold "cockpit: " are left
# out: a status-line message says that and can hold the title's word, as "the board exited" holds
# board, and no border line does. accounts_shut is tm's accounts popup, titled " accounts "
# (scripts/tm).
popup_shut() {
    case $("$TMUX_REAL" -L "$1" capture-pane -p -J -t "$2" 2>/dev/null | grep -vF 'cockpit: ') in
        *"$3"*) ;;
        *) echo shut ;;
    esac
}
accounts_shut() { popup_shut "$1" "$2" ' accounts '; }   # <socket> <outer target>
# Real tmux clients for a block's own server (#2627). rc_host <inner> <outer> <WxH> <session>...
# attaches one real client to each <session> of the caller's server <inner>: client N runs in
# window N of session rc on <outer>, a private server started here (-f /dev/null) and added to
# SOCKS, so send-keys -t rc:N and capture-pane -t rc:N on <outer> reach client N, and its tty is
# that window, <WxH> to start. Each runs with TMUX and TMUX_PANE unset and this run's TMUX_TMPDIR,
# every word through tq (a TMUX_REAL with a blank split, #992). Each attaches after the one before
# it, so they come in <session> order and the last is the most recent. Sets RC_CLIENTS, the client
# names in that order: an array, not stdout, as a $(...) would lose the SOCKS entry. 1 when a
# client never attaches, which the caller says as a bad row. It counts <inner>'s clients, so
# <inner> has no other client attached when it runs. The caller kills <outer> and <inner> at its
# end.
rc_host() {
    local in=$1 out=$2 sz=$3 n=0 s cmd new
    shift 3
    SOCKS="$SOCKS $out"
    RC_CLIENTS=()
    for s in "$@"; do
        cmd="exec env -u TMUX -u TMUX_PANE TMUX_TMPDIR=$(tq "${TMUX_TMPDIR:-}") TERM=xterm-256color"
        cmd+=" $(tq "$TMUX_REAL") -L $(tq "$in") attach -t $(tq "$s")"
        if [ "$n" -eq 0 ]; then
            "$TMUX_REAL" -L "$out" -f /dev/null new-session -d -s rc -x "${sz%x*}" -y "${sz#*x}" "$cmd" \; \
                set -g default-size "$sz" >/dev/null 2>&1
        else
            "$TMUX_REAL" -L "$out" new-window -d -t "rc:$n" "$cmd" >/dev/null 2>&1
        fi
        n=$((n + 1))
        until_out "$n" rc_count "$in" || return 1
        new=$("$TMUX_REAL" -L "$in" list-clients -F '#{client_name}' 2>/dev/null |
            grep -vxF -f <(printf '%s\n' "${RC_CLIENTS[@]}" ''))
        RC_CLIENTS+=("$new")
    done
}
rc_count() { "$TMUX_REAL" -L "$1" list-clients 2>/dev/null | grep -c .; }   # <server>
# rc_keys <outer> <N> <key>...: keys typed on rc_host's client N, a press on it, which also makes
# it the most recent client
rc_keys() { local out=$1 n=$2; shift 2; "$TMUX_REAL" -L "$out" send-keys -t "rc:$n" "$@" >/dev/null 2>&1; }
# rc_size <inner> <outer> <N> <WxH>: resizes rc_host's client N, then waits until <inner> reads
# that size for it. 1 when it never does.
rc_size() {
    "$TMUX_REAL" -L "$2" resize-window -t "rc:$3" -x "${4%x*}" -y "${4#*x}" >/dev/null 2>&1
    until_out "$4" "$TMUX_REAL" -L "$1" display-message -p -c "${RC_CLIENTS[$3]}" \
        '#{client_width}x#{client_height}'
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
# A pid that is no child of this shell's, read from a file or from pgrep, gets its start from
# the same stat line as its parent: while the parent is one this shell knows, the number is
# still that parent's child (#1227). No /proc: nothing, so pid_sig refuses.
pid_kid() {                   # <pid> <parent> -> its start time, only while <parent> is its parent
    local s="" a
    case "${1:-}" in ''|*[!0-9]*) return 1 ;; esac
    case "${2:-}" in ''|*[!0-9]*) return 1 ;; esac
    [ -r "/proc/$1/stat" ] && read -r s 2>/dev/null < "/proc/$1/stat"
    s=${s##*) }; read -ra a <<<"$s"
    [ "${a[1]:-}" = "$2" ] && printf '%s' "${a[19]:-}"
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
# A pane's start, waited for on the pane's own process, never on #{pane_current_command}
# (#1079). tmux names a pane from its foreground group's /proc cmdline. Where that read
# fails or is empty, before the pane's process takes its tty and inside each exec, tmux
# names it by the first word of the pane's start command: a pane started 'sleep 30' reads
# sleep before sleep runs. And a pane started 'exec bash' reads bash already in the
# `<default-shell> -c 'exec bash'` that starts it. So the wait reads #{pane_pid}'s comm (cut
# to 15 bytes, as the kernel cuts it) and its whole argv, which that -c shell does not share.
# The last reads stay in PR_COMM and PR_ARGV for a row to check. Where there is no /proc it
# waits on the field, as before; the #1079 block says so with its SKIP rows.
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
sock_path() {                 # <-L socket name> <var>: the server's socket path into <var>
    # Never empty: no name, or no server answering (it failed to start), is a bad row,
    # and <var> becomes $SOCKDIR/, which no server answers, so TMUX="$var,0,0" errors.
    local p=""
    need_sock "$1" sock_path \
        && p=$("$TMUX_REAL" -L "$1" display-message -p '#{socket_path}' 2>/dev/null)
    if [ -z "$p" ]; then
        [ -z "$1" ] \
            || sock_bad "sock_path $1: no server answered (#195)" "its socket path" "nothing"
        p="$SOCKDIR/"
    fi
    printf -v "$2" '%s' "$p"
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
# A row that wants a key unbound, or back at stock, passes on a server cockpit.tmux
# never ran on, and list-keys on a dead socket starts a stock server that answers
# for it (#643). So such a row runs as `loaded_on <socket> <row name> && <row>`.
# The marker is C-MouseDown3Pane: stock leaves it unbound, cockpit.tmux binds it
# whatever the options say, near its end, and bloaded polls the same key. -f /dev/null:
# on a dead socket the server list-keys starts must not read a config that loads cockpit.
# Not loaded is the row's own bad, with the row's name.
loaded_on() {                 # <-L socket name> <row name> -> 0, or a bad row and 1
    need_sock "$1" loaded_on || return 1
    case "$("$TMUX_REAL" -L "$1" -f /dev/null list-keys -T root C-MouseDown3Pane 2>/dev/null)" in
        *@cockpit_click_line*) return 0 ;;
    esac
    bad "$2" "cockpit.tmux loaded on $1 first (#643)" "no C-MouseDown3Pane binding there"
    return 1
}
# The marker shows some load ran, not the latest: a reload that exits early leaves
# the last load's marker and keys, and a row reading them passes on stale state
# (#662). So a reload unbinds the marker first. Only this run of cockpit.tmux binds
# it again, and loaded_on after it, here and in the rows, proves this reload ran.
reload_on() {                 # <-L socket name> [run-shell command] -> 0, or a bad row and 1
    need_sock "$1" reload_on || return 1
    "$TMUX_REAL" -L "$1" unbind-key -q -n C-MouseDown3Pane >/dev/null 2>&1
    "$TMUX_REAL" -L "$1" run-shell "${2:-$DIR/cockpit.tmux}" >/dev/null 2>&1
    loaded_on "$1" "a reload of cockpit.tmux on $1 ran (#662)"
}
# The review-gate plugin keys its state files on the pane id AND the server's socket path
# (issue #88, tui/src/hook/review.rs's key). Spelled out here rather than read back from the script: a test
# that asks the code under test for its own answer agrees with any answer.
gate_key() {                  # <socket> <pane-id>
    need_sock "$1" gate_key || return 1
    local s; s=$("$TMUX_REAL" -L "$1" display-message -p '#{socket_path}' 2>/dev/null)
    s=${s//_/__}; printf '%s-%s' "${s//\//_.}" "${2#%}"
}
# A perf budget is CPU time, never the wall clock. Measured on this box (#75):
# under twelve background spinners the wall tooth at the 4900-row site failed
# 10/10 while its CPU sat at 0.23-0.26s. A wall budget grades the box.
CPUOUT="$STATE/cpu.out"; CPUT="$STATE/cpu.time"
cpu_is() {                    # <label> <budget-seconds> <measured-user+sys>
    if awk -v t="$3" -v b="$2" 'BEGIN{exit !(t+0 < b+0)}'; then ok "$1"
    else bad "$1" "under ${2}s of CPU" "${3}s user+sys"; fi
}
# Each budget is 3x its site's CPU measured under twelve spinners, not idle:
# fork-heavy sites cost up to 2.8x more CPU on a busy box, so idle numbers left
# one of them 1.1x of headroom. `timeout` is only a hang guard.
cpu_under() {                 # <label> <budget-seconds> <cmd...>  stdout -> $CPUOUT
    # LC_ALL=C: a comma-decimal locale makes `time` print 0,152 and awk read it
    # as 0, which passes every budget silently.
    local label=$1 budget=$2 rc; local TIMEFORMAT='%U %S' LC_ALL=C; shift 2
    { time timeout 10 "$@" </dev/null >"$CPUOUT" 2>/dev/null; rc=$?; } 2>"$CPUT"
    [ "$rc" -eq 124 ] && { bad "$label" "under ${budget}s of CPU" "hung: killed at 10s"; return; }
    cpu_is "$label" "$budget" "$(awk '{printf "%.3f", $1+$2}' "$CPUT")"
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
# bs_fetches_revdiff: bootstrap.sh fetches a prebuilt revdiff here, so its fetch_tool runs. That
# is Linux on x86_64 or arm64.
bs_fetches_revdiff() {
    case "$(uname -s)/$(uname -m)" in
        Linux/x86_64|Linux/amd64|Linux/aarch64|Linux/arm64) return 0 ;;
    esac
    return 1
}

fs_run() {
    local fails=$1 polls=$2; shift 2
    rm -f "$FSD/tries" "$FSD/kills"
    (
        bads=0 got=
        bad() { bads=$((bads+1)); got=$3; }
        export FS_FAILS=$fails; POLLS=$polls TMUX_REAL="$FSD/tmux"
        fresh_server "$@"; rc=$?
        printf '%s %s %s %s|%s' "$rc" "$(cat "$FSD/tries" 2>/dev/null | wc -l)" \
            "$(cat "$FSD/kills" 2>/dev/null | wc -l)" "$bads" "$got"
    )
}
sk_try() {                    # <call...> -> "<exit> <bad rows naming #195>", with the stub as tmux
    (
        # the refusals here are the test's own: kept off the run's tail
        TMUX_REAL="$SKD/tmux" POLLS=2 nb=0 SOCKBAD="$SKD/sockbad-try"
        bad() { case $1 in *'(#195)'*) nb=$((nb + 1)) ;; esac; }
        "$@" >/dev/null 2>&1; rc=$?
        printf '%s %s' "$rc" "$nb"
    )
}
sk_path() {                   # <name> -> "<bad rows naming #195>|<the path>", the stub as tmux
    ( TMUX_REAL="$SKD/tmux" nb=0 SOCKBAD="$SKD/sockbad-path"
      bad() { case $1 in *'(#195)'*) nb=$((nb + 1)) ;; esac; }
      skp=x; sock_path "$1" skp 2>/dev/null; printf '%s|%s' "$nb" "$skp" )
}
gt()    { "$GD/w/tmux" "$@" >/dev/null 2>&1; printf '%s ' "$?"; }
gleft() { ( bads=0; bad() { bads=$((bads+1)); }; flop_left "$GD/w"; printf '%s' "$bads" ); }
gname() { ( bad() { printf '%s' "$1"; }; flop_left "$GD/w" ) }
lo_run() {
    ( bads=0 got=; bad() { bads=$((bads+1)); got=$1; }
      loaded_on "$1" "the row"; printf '%s %s|%s' "$?" "$bads" "$got" )
}
ro_run() {
    ( bads=0; bad() { bads=$((bads+1)); }
      reload_on "$@"; printf '%s %s' "$?" "$bads" )
}
fy_up() { local _; for _ in $(seq 1 100); do [ -e "$1" ] && return; sleep 0.05; done; }   # <file>
rl() {                        # <name> <line>: the line as <name>.sh, run-lint's rc|its stdout
    local o
    printf '%s\n' "$2" > "$RL/$1.sh"
    o=$("$DIR/tests/run-lint.sh" "$RL/$1.sh" 2>/dev/null)
    printf '%s|%s' "$?" "$o"
}
rbs() { tmux -L "$SOCK" display-message -p -t "$rp" '#{E:#{pane-border-style}}' 2>/dev/null; }
spkey() {
    "$TMUX_REAL" -L "$SP" select-window -t "t:$1" >/dev/null 2>&1
    rc_keys "$SPO" 0 C-b "$2"
    until_file "$SPD/log" "*$3"
    until_out 'closed' sh \
        -c "\"$TMUX_REAL\" -L $SPO capture-pane -p -t rc:0 | grep -q -e ' info ' -e ' panel ' -e ' board ' || echo closed"
}
sp_said() {
    "$TMUX_REAL" -L "$SP" show-messages 2>/dev/null | grep -v ' command: ' |
        grep -cF 'cockpit: tmux opens no popup under 3 cells'
}
sp_modes() {                  # the modes of every pane, and how many show "returned"
    local p
    printf '%s|%s' \
        "$("$TMUX_REAL" -L "$SP" list-panes -a -F '#{pane_in_mode}' | sort -u | paste -sd,)" \
        "$(for p in $("$TMUX_REAL" -L "$SP" list-panes -a -F '#{pane_id}'); do
               "$TMUX_REAL" -L "$SP" capture-pane -p -M -t "$p"
           done | grep -c returned)"
}
fw_closed() {                 # prints closed once no popup of this block is on the client
    "$TMUX_REAL" -L "$FWO" capture-pane -p -t o 2>/dev/null |
        grep -q -e ' info ' -e ' panel ' -e ' board ' -e ' switch branch' -e ' agents ' ||
        echo closed
}
fwkey() {                     # <key> <stub log line> <row>: prefix <key>'s popup reaches the stub
    : > "$FWD/log"
    "$TMUX_REAL" -L "$FWO" send-keys -t o C-b "$1" >/dev/null 2>&1
    if until_file "$FWD/log" "*$2*"; then ok "$3"
    else bad "$3" "$2" "$(cat "$FWD/log" 2>/dev/null)"; fi
    until_out closed fw_closed
}
fw_list() {                   # prints shown while the agents popup lists this block's pane
    "$TMUX_REAL" -L "$FWO" capture-pane -p -t o 2>/dev/null |
        grep -qE 't:0 +- +zzfw1456' && echo shown
}
ww_u() { "$WWD/zzstub-words" -c "$1" 2>/dev/null; printf '%s|' "$?"; }
ww_wins() { "$TMUX_REAL" -L "$WW" list-windows -t t -F '#{window_id}' 2>/dev/null | wc -l; }
wwkey() {                     # <key> <row>: prefix <key>'s window starts the copy's cockpit-board
    rm -f "$WWD/args"
    "$TMUX_REAL" -L "$WWO" send-keys -t o C-b "$1" >/dev/null 2>&1
    until_file "$WWD/args" '*-c*'
    is "$2" "-c $wwc" "$(cat "$WWD/args" 2>/dev/null)"
    until_out 1 ww_wins
}
mi_rename() {                 # <key> <prompt> <format> <name>
    "$TMUX_REAL" -L "$MO" send-keys -t o C-b a
    until_cap "$MO" o "*Rename window*"
    "$TMUX_REAL" -L "$MO" send-keys -t o "$1"
    until_cap "$MO" o "*($2)*"
    "$TMUX_REAL" -L "$MO" send-keys -t o C-u
    "$TMUX_REAL" -L "$MO" send-keys -t o -l -- "$4"
    "$TMUX_REAL" -L "$MO" send-keys -t o Enter
    until_out "$(printf '%q' "$4")" "$TMUX_REAL" -L "$MI" display-message -p \
        -t "$MISID:" "$3" >/dev/null
    is "$2 applies [$4] exactly" "$4" \
        "$("$TMUX_REAL" -L "$MI" display-message -p -t "$MISID:" "$3")"
}
nm_set() {                    # <pane> <name>: the menu's staging, then the setter on <pane>
    "$TMUX_REAL" -L "$NM" set -g @cockpit_rename_to "$2" >/dev/null 2>&1
    ( cd "$NMD" && TMUX="$NMTMUX" exec "$DIR/scripts/tmux-rename" pane "$1" ) >/dev/null 2>&1
}
nm_role() { "$TMUX_REAL" -L "$NM" show-option -pqv -t "$1" @cockpit_role; }
nm_said() {                   # <text> -> 1 once the client's status line shows <text>, else 0
    local i
    for ((i = 1; i <= POLLS; i++)); do
        "$TMUX_REAL" -L "$NMO" capture-pane -p -t o | grep -qF -- "$1" && { echo 1; return; }
        sleep 0.1
    done
    echo 0
}
nm_no() {                     # <name> <text the message shows>: one row, the name refused
    local before
    before=$(nm_role "$nm0")
    nm_set "$nm0" "$1"
    is "tmux-rename pane refuses [$1]: the pane keeps its name and the message says why" \
        "$before|1" "$(nm_role "$nm0")|$(nm_said "$2")"
}
nm_menu() {                   # <typed name>: prefix a, the n row, the name and Enter
    "$TMUX_REAL" -L "$NMO" send-keys -t o C-b a
    until_cap "$NMO" o '*Name this pane*' &&
        "$TMUX_REAL" -L "$NMO" send-keys -t o n &&
        until_cap "$NMO" o '*(pane name)*' ||
        { "$TMUX_REAL" -L "$NMO" send-keys -t o Escape; return 1; }
    "$TMUX_REAL" -L "$NMO" send-keys -t o C-u
    "$TMUX_REAL" -L "$NMO" send-keys -t o -l -- "$1"
    "$TMUX_REAL" -L "$NMO" send-keys -t o Enter
}
ms_pane() {                   # a new window's pane id, in the block's folder
    "$TMUX_REAL" -L "$MSS" new-window -d -P -F '#{pane_id}' -t t: -c "$MS" 'exec sleep 300'; }
ms() {                        # <pane> <args...> -> "<rc>|<stderr>", stdout in $MS/o; MS_TMUX: TMUX
    local e rc
    e=$(cd "$MS" && env XDG_STATE_HOME="$MS/state" TMUX="${MS_TMUX:-$MSSOCK,0,0}" TMUX_PANE="$1" \
        timeout 20 "$DIR/scripts/cockpit-msg" "${@:2}" </dev/null 2>&1 >"$MS/o"); rc=$?
    printf '%s|%s' "$rc" "$e"
}
msenvs() { find "$MS/state/tmux-cockpit/msg/$MSHB" -maxdepth 1 -name '*.json' | wc -l | tr -d ' '; }
mslabel() { env TMUX="$MSSOCK,0,0" timeout 20 "$COCKPIT_TUI_BIN" label "$1" </dev/null 2>&1; }
sm() {                        # own|scrub <pane> <command...> -> "<rc>|<stderr>", stdout in $MS/o
    local e rc x=(-u XDG_STATE_HOME CLAUDE_CODE_SUBPROCESS_ENV_SCRUB=1)
    [ "$1" = own ] && x=(XDG_STATE_HOME="$MS/srv")
    e=$(cd "$MS" && env "${x[@]}" HOME="$MS/home" PATH="$MS/bin:$PATH" TMUX="$MSSOCK,0,0" \
        TMUX_PANE="$2" timeout 20 "${@:3}" </dev/null 2>&1 >"$MS/o"); rc=$?
    printf '%s|%s' "$rc" "$e"
}
smkept() {                    # <msg_id> -> e: its envelope, r: its read mark, h: a store in HOME
    local m="$MS/srv/tmux-cockpit/msg/$MSHB"
    printf '%s%s%s' "$([ -f "$m/$1.json" ] && echo e)" "$([ -e "$m/read/$1" ] && echo r)" \
        "$([ -e "$MS/home/.local/state/tmux-cockpit" ] && echo h)"
}
smnote() {                    # the start note on $MS/note, its time as T
    sed 's/"Cockpit, [0-9]\{4\}-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z: /"Cockpit, T: /' \
        "$MS/note"
}
cm() {                        # <version> <rc> <args...> -> "<rc>|<stdout>|<stderr>|<argv log>"
    local o rc
    rm -f "$CM/argv" "$CM/xdg"
    o=$(env CM="$CM" CM_V="$1" CM_RC="$2" \
        COCKPIT_TUI_BIN="${CM_BIN:-$CM/tui}" "${CM_RUN:-$DIR/scripts/cockpit-msg}" "${@:3}" \
        2>"$CM/err" </dev/null); rc=$?
    printf '%s|%s|%s|%s' "$rc" "$o" "$(cat "$CM/err")" "$(cat "$CM/argv" 2>/dev/null)"
}
cms() {                       # <scrub> <tmux dir> <args...> -> cm's line, "|", the board's folder
    ( export CLAUDE_CODE_SUBPROCESS_ENV_SCRUB="$1" PATH="$2:$PATH" XDG_STATE_HOME=/own
      cm 99.0.0 0 "${@:3}"; printf '|%s' "$(cat "$CM/xdg" 2>/dev/null)" )
}
nt() { tmux set -p -t "$PANE" @panestate "$3" >/dev/null 2>&1
    feed "$(printf '{"message":"%s","notification_type":"%s"}' "$2" "$1")" stn; sv; }
ssm() { jq -r --arg s "$1" '[.hooks.SessionStart[]
        | select(.hooks[].command | test("agent-state off"))
        | select((.matcher // "") as $m | $m == "" or ($s | test("^(" + $m + ")$")))] | length' \
        "$DIR/examples/claude-hooks.json"; }
seq_() { tmux set -pu -t "$PANE" @panestate >/dev/null 2>&1
    for x in "$@"; do
        case $x in running|needs-input|error|done) st request "$x" "$PANE" ;; *) st "$x" "$PANE" ;; esac
    done
    sv
}
bgst() {                      # <verb> <payload>: one hook, its payload on stdin
    feed "$2"$'\n' env HOME="$HOME" CLAUDE_CONFIG_DIR="$BGCFG" TMUX="$SOCKDIR/$BG,0,0" \
        TMUX_PANE="$BGP" "$DIR/scripts/agent-state" "$1" >/dev/null 2>&1; }
bgo() { "$TMUX_REAL" -L "$BG" display-message -p -t "$BGP" "#{$1}"; }
bgis() {                      # <name> <pane> <window> <session needs-input count>
    is "$1: pane" "$2" "$(bgo @panestate)"
    is "$1: window" "$3" "$(bgo @cockpit_win_state)"
    is "$1: session ▲ count" "$4" "$(bgo @cockpit_sess_nb)"; }
bgstop() {                    # <tasks json> [assistant text]: a Stop payload
    printf '{"session_id":"s1","hook_event_name":"Stop","stop_hook_active":false,%s%s%s}' \
        "\"last_assistant_message\":\"${2:-ok}\"," "\"background_tasks\":[$1]," \
        '"session_crons":[]'; }
bgbig() {                     # <verb> <payload> [env...]: bgst, its payload from a file
    feed "$2"$'\n' env HOME="$HOME" CLAUDE_CONFIG_DIR="$BGCFG" TMUX="$SOCKDIR/$BG,0,0" TMUX_PANE="$BGP" "${@:3}" \
        "$DIR/scripts/agent-state" "$1" "$BGP" >/dev/null 2>&1; }
bgcase() {                    # <name> <want> <stop payload>: from running, one Stop
    bgst session "$BGU"; bgst sub-reconcile "$3"; is "$1" "$2" "$(bgo @panestate)"; }
bgread() { TMUX="$SOCKDIR/$BG,0,0" TMUX_PANE="$BGP" "$DIR/scripts/agent-state" sub-reconcile; }
bgheld() {                    # <payload> <end>: the Stop's hook (bgread) on a held pipe
    { printf '%s%s' "$1" "$2"; read -r -t 30 _ <&3 || echo 'no release' >&2; } 3<> "$BGF" \
        > "$BGIN" 2> "${BGF%/*}/held.err" &   # pipe kept: held stdin
    local w=$!
    bgread < "$BGIN" >/dev/null 2>&1
    printf 'x\n' 1<> "$BGF"; wait "$w"; }
bgfeed() {                    # <fifo>: 8 KB every 0.2 s, no newline, until a line on <fifo>
    printf '\173"last_assistant_message":"'
    { while ! read -r -t 0.2 -u 3 _; do printf '%08192d' 0 || break; done; } 3<> "$1"
}
bgmsg() { "$TMUX_REAL" -L "$BG" set -pu -t "$BGP" @panestate_msg >/dev/null 2>&1; }
bgpr() {                      # <tool> <command>: the ask a PermissionRequest leaves
    bgmsg; bgst session "$BGU"
    bgst needs-input "{\"session_id\":\"s1\",\"hook_event_name\":\"PermissionRequest\",\
\"tool_name\":\"$1\",\"tool_input\":{\"command\":\"$2\",\"description\":\"d\"}}"
    bgo @panestate_msg; }
bgfail() {                    # <is_interrupt field>: a Bash PostToolUseFailure
    bgst error "{\"hook_event_name\":\"PostToolUseFailure\",\"tool_name\":\"Bash\",\
\"tool_input\":{\"command\":\"cat /home/u/k\"},\"error\":\"no /home/u/k\",$1}"; }
bgbad() {                     # <copy> <payload> <args...>: bgst, run from a copy that lacks a lib
    local c=$1 p=$2; shift 2
    : > "$BGLLOG"
    feed "$p"$'\n' env PATH="$BGL:$PATH" HOME="$HOME" CLAUDE_CONFIG_DIR="$BGCFG" \
        TMUX="$SOCKDIR/$BG,0,0" "$BGL/$c/scripts/agent-state" "$@" >/dev/null 2>&1; }
bqask() {                     # <agent or empty>: a fresh Bash ask on a running pane
    local ag=''
    [ -n "$1" ] && ag="\"agent_id\":\"$1\","
    "$TMUX_REAL" -L "$BG" set -pu -t "$BGP" @panestate_msg >/dev/null 2>&1
    bgst session "$BGU"
    bgst needs-input "{\"session_id\":\"s1\",$ag\"hook_event_name\":\"PermissionRequest\",\
\"tool_name\":\"Bash\",\"tool_input\":{\"command\":\"git push\"}}"; }
bqev() {                      # <event> <agent or empty> <tool>: a tool hook from that agent
    local ag='' st=post-tool tail=''
    [ -n "$2" ] && ag="\"agent_id\":\"$2\","
    [ "$1" = PostToolUseFailure ] && st=error tail=',"error":"Exit code 1","is_interrupt":false'
    [ "$1" = PreToolUse ] && st='pre-tool'
    bgst "$st" "{\"session_id\":\"s1\",$ag\"hook_event_name\":\"$1\",\"tool_name\":\"$3\",\
\"tool_input\":{\"command\":\"ls\"}$tail}"; }
bqis() { is "$1" "$2" "$(bgo @panestate)"; }
bqold() {                     # <payload>: an old running line's hook: its tmux calls|exit|stderr
    local rc=0
    : > "$BQF/calls"
    feed "$1"$'\n' env PATH="$BQF:$PATH" HOME="$HOME" CLAUDE_CONFIG_DIR="$BGCFG" \
        TMUX="$SOCKDIR/$BG,0,0" TMUX_PANE="$BGP" "$DIR/scripts/agent-state" running "$BGP" \
        >/dev/null 2>"$BQF/err" || rc=$?
    printf '%s|%s|%s' "$(tr -cd '\036' < "$BQF/calls" | wc -c | tr -d ' ')" "$rc" "$(cat "$BQF/err")"; }
bqpre() { printf '{"session_id":"s1","agent_id":"%s","hook_event_name":"PreToolUse","tool_name":"Read"}' "$1"; }
bqown() {                     # <verb> <event> <tool> <tool_input>: the hook on a done pane, stale and marked
    "$TMUX_REAL" -L "$BG" set -p -t "$BGP" @panestate done \; set -p -t "$BGP" @cockpit_fg 1000000000 \; \
        set -p -t "$BGP" @cockpit_agentview 1 >/dev/null 2>&1
    bgst "$1" "$(printf '{"session_id":"s1","hook_event_name":"%s","tool_name":"%s","tool_input":%s}' "$2" "$3" "$4")"
    printf '%s|%s|%s' "$(bgo @panestate)" "$(bgo @cockpit_agentview)" \
        "$([ "$(bgo @cockpit_fg)" -gt 1000000000 ] && echo fresh)"; }
bqtask() {                    # <agent or empty> <tool>: a fresh ask of that tool on a running pane
    local ag=''
    [ -n "$1" ] && ag="\"agent_id\":\"$1\","
    "$TMUX_REAL" -L "$BG" set -pu -t "$BGP" @panestate_msg >/dev/null 2>&1
    bgst session "$BGU"
    bgst needs-input "{\"session_id\":\"s1\",$ag\"hook_event_name\":\"PermissionRequest\",\
\"tool_name\":\"$2\",\"tool_input\":{\"q\":\"x\"}}"; }
bgjobs() {                    # <n> <state> <payload>: n hooks at once, then wait for them
    local i pids=""
    for i in $(seq 1 "$1"); do bgst "$2" "$3" & pids="$pids $!"; done
    # shellcheck disable=SC2086  # one pid per word
    wait $pids; }
lqs() {                       # <copy> <payload> <TMUX_PANE> <args...>: one call, its exit status
    local c=$1 p=$2 tp=$3; shift 3
    : > "$LQLOG"
    feed "$p"$'\n' env PATH="$LQD:$PATH" LQNO="$lq_no" TMUX="$SOCKDIR/$LQ,0,0" \
        TMUX_PANE="$tp" COCKPIT_TUI_BIN="$LQD/board" XDG_STATE_HOME="$LQD/state" \
        "$LQD/$c/scripts/agent-state" "$@" > "$LQD/out" 2>/dev/null
}
lqo() { "$TMUX_REAL" -L "$LQ" display-message -p -t "$LQP" "#{$1}"; }
lqp() {                       # <TMUX_PANE>: sub-start on the checkout and its board, its exit status
    : > "$LQLOG"
    feed '{"session_id":"s1","agent_id":"a1","hook_event_name":"SubagentStart"}'$'\n' \
        env PATH="$LQD:$PATH" TMUX="$SOCKDIR/$LQ,0,0" TMUX_PANE="$1" XDG_STATE_HOME="$LQD/pw" \
        "$DIR/scripts/agent-state" sub-start > "$LQD/out" 2>/dev/null
}
lq_tl() { printf '%s|%s' "$(cd "$LQD/pw" 2>/dev/null && find . -type f)" \
    "$(tail -n 1 "$LQD/pw/tmux-cockpit/tui.log" 2>&1 | sed 's/^[0-9]* //')"; }
lgr() {                       # <dir> <script> <payload> [args...]: one call, its exit status
    local s=$1 c=$2 p=$3; shift 3
    : > "$LGLOG"
    feed "$p"$'\n' env PATH="$LGD:$PATH" TMUX="$SOCKDIR/$LG,0,0" TMUX_PANE="$LGP" \
        COCKPIT_TUI_BIN="$LGD/board" XDG_STATE_HOME="$LGD/state" \
        "$s/$c" "$@" > "$LGD/out" 2> "$LGD/err"
}
lgb() { wc -c < "$LGD/out" | tr -d ' '; }    # the bytes the call put on stdout
lgn() { grep -c "$1" "$LGLOG"; }              # <text>: the logged messages that hold it
lvr() {                       # <script> <payload> [args...]: one call outside tmux; its rc
    local s=$1 p=$2; shift 2      # and its output in LVD/out and LVD/err
    : > "$LVLOG"
    feed "$p"$'\n' env -u TMUX -u TMUX_PANE PATH="$LVD/bin:$PATH" \
        TMUX_TMPDIR="$LVD/tt" COCKPIT_TUI_BIN="$LVD/board" XDG_STATE_HOME="$LVD/state" \
        "$s" "$@" > "$LVD/out" 2> "$LVD/err"
}
lvm() { "$TMUX_REAL" -S "$LVS" show-messages 2>/dev/null | grep -cF "$LVC message: tmux-cockpit:"; }
echo "== agent-state: recorded hook payloads walk the state by event table (#1566) =="
# One payload per file in tests/fixtures/hook-payloads, recorded from Claude Code 2.1.332 on a
# private server (#1562), with the home and project paths replaced. Each is fed here as Claude
# Code pipes it. A table row is one hook: its payload, the agent-state verb that
# examples/claude-hooks.json runs for it, and the state it leaves from idle, running,
# needs-input, error and done. A Stop that lists a running shell or monitor holds the pane as one
# with a subagent does (#1561), and the idle prompt that follows it 60 s later leaves it as it
# is. stop-shell-of-subagent's shell is a subagent's, which no field tells apart: it holds too.
if need_tmux "recorded hook payloads"; then :; else
SX="cockpit-sx-$$"; SOCKS="$SOCKS $SX"
SXH=$(mktmpd); SXF="$DIR/tests/fixtures/hook-payloads"
"$TMUX_REAL" -L "$SX" -f /dev/null new-session -d -s t -x 80 -y 24 -c "$SXH" \
    'exec -a claude sleep 300' >/dev/null 2>&1
"$TMUX_REAL" -L "$SX" set -g @cockpit_agents_glob '|claude|' >/dev/null 2>&1
SXP=$("$TMUX_REAL" -L "$SX" list-panes -t t -F '#{pane_id}')
until_out claude "$TMUX_REAL" -L "$SX" display-message -p -t "$SXP" '#{pane_current_command}' \
    >/dev/null
sxh() {                       # <verb> <fixture>: one hook, its recorded payload on stdin, from its pane
    HOME="$SXH" CLAUDE_CONFIG_DIR="$SXH/claude" XDG_STATE_HOME="$SXH/state" \
        TMUX="$SOCKDIR/$SX,0,0" TMUX_PANE="$SXP" "$DIR/scripts/agent-state" "$1" \
        < "$SXF/$2.json" >/dev/null 2>&1; }
sxs() {                       # the pane's state, idle when it has none
    local s; s=$("$TMUX_REAL" -L "$SX" display-message -p -t "$SXP" '#{@panestate}')
    printf %s "${s:-idle}"; }
sxfrom() {                    # <state>: a new session brought there by its own hooks
    sxh session session-start
    case $1 in
        running) sxh session user-prompt ;;
        needs-input) sxh session user-prompt; sxh needs-input permission-request ;;
        error) sxh session user-prompt; sxh error stop-failure ;;
        done) sxh session user-prompt; sxh sub-reconcile stop-empty ;;
    esac; }
# payload, verb, then the state after it from: idle running needs-input error done
SXU=""
while read -r sxf sxv sx1 sx2 sx3 sx4 sx5 <&3; do
    SXU="$SXU $sxf"
    for sxw in "idle $sx1" "running $sx2" "needs-input $sx3" "error $sx4" "done $sx5"; do
        sxfrom "${sxw%% *}"; sxh "$sxv" "$sxf"
        is "$sxf from ${sxw%% *}" "${sxw#* }" "$(sxs)"
    done
done 3<<'EOT'
session-start                session     idle        idle        idle        idle        idle
user-prompt                  session     running     running     running     running     running
pre-tool-bash-background     pre-tool    running     running     running     running     running
post-tool-bash-background    post-tool   running     running     running     running     running
permission-request           needs-input needs-input needs-input needs-input needs-input needs-input
notify-permission            notify      needs-input needs-input needs-input needs-input needs-input
notify-idle                  notify      idle        idle        needs-input error       done
stop-empty                   sub-reconcile done        done        needs-input error       done
stop-shell-running           sub-reconcile idle        running     needs-input error       done
stop-shell-running-code-mode sub-reconcile idle        running     needs-input error       done
stop-monitor-running         sub-reconcile idle        running     needs-input error       done
stop-shell-of-subagent       sub-reconcile idle        running     needs-input error       done
stop-subagent-running        sub-reconcile idle        running     needs-input error       done
stop-failure                 error       error       error       needs-input error       error
wake-shell-finished          session     running     running     running     running     running
wake-monitor-event           session     running     running     running     running     running
session-end                  sub-end     idle        idle        idle        idle        idle
EOT
sxm=""
for sxf in "$SXF"/*.json; do
    sxf=${sxf##*/}; case " $SXU " in *" ${sxf%.json} "*) ;; *) sxm="$sxm $sxf" ;; esac
done
is "every recorded payload has a row in the table" "" "$sxm"
# The recorded run of one background shell, in the order its hooks fired: the turn ends with
# the shell running, the idle prompt comes 60 s later, and the shell's end wakes the session
# with a UserPromptSubmit. The pane reads running until the Stop after that wake (#1561).
sxh session session-start; sxn=0
while read -r sxv sxf sxw <&3; do
    sxn=$((sxn + 1)); sxh "$sxv" "$sxf"
    is "the background shell run, step $sxn $sxf" "$sxw" "$(sxs)"
done 3<<'EOT'
session user-prompt running
pre-tool pre-tool-bash-background running
post-tool post-tool-bash-background running
sub-reconcile stop-shell-running running
notify notify-idle running
session wake-shell-finished running
sub-reconcile stop-empty done
notify notify-idle done
EOT
# A wake's turn cut with Esc (#1561). Esc fires no hook, so the replay has no step for it: the
# idle prompt follows the wake's UserPromptSubmit with no Stop between. That prompt unset
# @cockpit_bg, so the idle prompt ends the turn.
sxh session session-start; sxn=0
while read -r sxv sxf sxw <&3; do
    sxn=$((sxn + 1)); sxh "$sxv" "$sxf"
    is "a wake's turn cut with Esc, step $sxn $sxf" "$sxw" "$(sxs)"
done 3<<'EOT'
session user-prompt running
sub-reconcile stop-shell-running running
session wake-shell-finished running
notify notify-idle idle
EOT
# Only a UserPromptSubmit unsets it: a background subagent's tool hooks fire on the lead's pane
# while the lead is held, and they leave the count.
sxh session session-start; sxn=0
while read -r sxv sxf sxw <&3; do
    sxn=$((sxn + 1)); sxh "$sxv" "$sxf"
    is "a pane held by a subagent, step $sxn $sxf" "$sxw" "$(sxs)"
done 3<<'EOT'
session user-prompt running
sub-reconcile stop-subagent-running running
pre-tool pre-tool-bash-background running
notify notify-idle running
EOT
"$TMUX_REAL" -L "$SX" kill-server >/dev/null 2>&1
unset -f sxh sxs sxfrom
fi

echo "== state ranking: needs-input > error > running > done =="
if need_tmux "state ranking"; then :; else
rk() { tmux set -p -t "$PANE" @panestate "$1" >/dev/null 2>&1
    case $2 in error|done|off) st request "$2" "$PANE" ;; *) st "$2" "$PANE" ;; esac 2>/dev/null; sv; }
is "error cannot demote a block"      "needs-input" "$(rk needs-input error)"
is "done cannot demote an error"      "error"       "$(rk error done)"
is "error does replace running"       "error"       "$(rk running error)"
is "running always wins (work resumed)" "running" \
    "$(tmux set -p -t "$PANE" @panestate needs-input >/dev/null 2>&1; st request running "$PANE"; sv)"
is "off always clears"                ""            "$(rk needs-input off)"
is "error is a valid state"           "error"       "$(rk done error)"

fi
rtcall() { : > "$RTLOG"
    PATH="$RTS:$PATH" TMUX="$SOCKDIR/$RT,0,0" "$DIR/scripts/agent-state" \
        "$@" "$RTP" >/dev/null 2>&1
    wc -l < "$RTLOG" | tr -d ' '; }
pstrans() {                   # <words...>: one real transition on this block's server
    PATH="$SHIM:$PATH" TMUX="$SOCKDIR/$PS,0,0" "$DIR/scripts/agent-state" \
        "$@" "$PSP" >/dev/null 2>&1
}
psgone() { local i; for i in $(seq 1 "$POLLS"); do kill -0 "$1" 2>/dev/null || return 0; sleep 0.1
    done; return 1
}
pscount() { : > "$PSCLOG"; : > "$PSERR"
    PATH="$PSC:$PATH" TMUX="$SOCKDIR/$PS,0,0" "$DIR/scripts/agent-state" \
        "$@" "$PSP" >/dev/null 2>"$PSERR"
    wc -l < "$PSCLOG" | tr -d ' '; }
bw_trans() {                  # <verb...>: one real transition on this block's server
    PATH="$SHIM:$PATH" TMUX="$SOCKDIR/$BW,0,0" "$DIR/scripts/agent-state" "$@" \
        "$BWP" >/dev/null 2>&1
}
bw_list() { "$TMUX_REAL" -L "$BW" show-option -gqv @cockpit_board_wake; }
bw_open() {                   # <n>  -> BWW, BWPID: board <n> in its own window, its channel listed
    local i
    BWW=$("$TMUX_REAL" -L "$BW" new-window -d -P -F '#{pane_id}' -t t: \
        "exec env XDG_STATE_HOME=$(tq "$BWD/$1") COCKPIT_LOG=$(tq "$BWD/tui$1.log") \
$(tq "$COCKPIT_TUI_BIN") board")
    BWPID=$("$TMUX_REAL" -L "$BW" display -p -t "$BWW" '#{pane_pid}')
    for i in $(seq 1 "$POLLS"); do
        case "$(bw_list)" in *"cockpit-board-$BWPID ; "*) return 0 ;; esac
        sleep 0.1
    done
    return 1
}
bw_wakes() { local n; n=$(grep -c 'push wake' "$BWD/tui$1.log" 2>/dev/null); printf '%s' "${n:-0}"
}
bw_woke() {                   # <n> <count>  the board's log reaches <count> push wakes
    local i
    for i in $(seq 1 "$POLLS"); do
        [ "$(bw_wakes "$1")" -ge "$2" ] && return 0
        sleep 0.05
    done
    return 1
}
ptall() {                     # <verb...>: every pane at once, then wait for all
    local p pids=""
    for p in $PTPANES; do
        TMUX="$SOCKDIR/$PT,0,0" "$DIR/scripts/agent-state" "$@" "$p" >/dev/null 2>&1 &
        pids="$pids $!"
    done
    wait $pids                # only ours: the suite may have other jobs running
}
sgt() { "$TMUX_REAL" -L "$SG" "$@" 2>/dev/null; }
sg_hook() {                   # <state>: its write as a request, as no hook sends needs-input,
    local sgw=("$1")          # error or off bare: each is cockpit-tui's hook with a payload (#2112)
    case $1 in needs-input|error|off) sgw=(request "$1") ;; esac
    TMUX="$SOCKDIR/$SG,0,0" "$DIR/scripts/agent-state" "${sgw[@]}" "$SGA" </dev/null >/dev/null 2>&1
}
sg_stall() {                  # <state>: the hook, with one stop at a random point of its CPU
    local x c0 c hp
    x=$(( SGPER * (RANDOM % 100) / 100 )); read -r c0 _ < "/proc/$SGP/schedstat"
    sg_hook "$1" & hp=$!
    while read -r c _ < "/proc/$SGP/schedstat"; [ $((c - c0)) -lt "$x" ] \
        && kill -0 "$hp" 2>/dev/null; do :; done
    if kill -0 "$hp" 2>/dev/null && pid_sig STOP "$SGP" "$SGS" >/dev/null; then
        sleep 0.15; pid_sig CONT "$SGP" "$SGS" >/dev/null
    fi
    wait "$hp"
}
sct() { "$TMUX_REAL" -L "$SC" "$@" 2>/dev/null; }
sc_ctx() {                    # <percent>: agent-context on C
    feed "$(printf '{"context_window":{"used_percentage":%s}}' "$1")" \
        env TMUX="$SOCKDIR/$SC,0,0" TMUX_PANE="$SCC" "$DIR/scripts/agent-context" >/dev/null 2>&1
}
sc_stall() {                  # <command...>: run it, with one stop at a random point of its CPU
    local x c0 c hp
    x=$(( SCPER * (RANDOM % 100) / 100 )); SC_X=$x SC_HIT=0   # SC_*: for a red row (#747)
    read -r c0 _ < "/proc/$SCP/schedstat"
    "$@" & hp=$!
    while read -r c _ < "/proc/$SCP/schedstat"; [ $((c - c0)) -lt "$x" ] \
        && kill -0 "$hp" 2>/dev/null; do :; done
    if kill -0 "$hp" 2>/dev/null && pid_sig STOP "$SCP" "$SCS" >/dev/null; then
        sleep 0.15; pid_sig CONT "$SCP" "$SCS" >/dev/null; SC_HIT=1
    fi
    wait "$hp"; SC_RC=$?
}
sc_per() {                    # SCPER <- the server CPU of one call, from 8 of <command...>
    local c0 c i
    read -r c0 _ < "/proc/$SCP/schedstat"
    for i in 1 2 3 4; do "$@" "$SCC" "$SCX" 7; "$@" "$SCX" "$SCC" 88; done
    read -r c _ < "/proc/$SCP/schedstat"; SCPER=$(( (c - c0) / 8 ))
}
sc_focus() { "$TMUX_REAL" -L "$SC" select-pane -t "$1" 2> "$SCD/sel-err"; }
sc_call() { sc_ctx "$3"; }                         # <to> <from> <pct>: agent-context
sc_read() {                   # <pane>: its gauge and the cells, from a read that ends whole
    local g n=0
    while g=$(sct display-message -p -t "$1" "$SCF"); [ "${g%|.}" = "$g" ] \
        && [ $((n += 1)) -lt 50 ]; do :; done
    printf '%s' "${g%|.}"
}
sc_ok() { [ "$1" = "$2" ] && echo right || echo "still wrong"; }    # <got> <want>
sc_line() { tr '\n' ' ' 2>/dev/null < "$1" | sed 's/ $//'; }       # <file>: on one line
sc_why() {
    local c=${3#*|} f0 f p q act w1 walk i l s=0 d v=other
    f0=$(sct show-options -gv @cockpit_fmt_cells); p=${f0#'#{n:#{W:'}; q=${p%'}}'}; f="#{n:$q}"
    [ "$p" != "$f0" ] && [ "$q" != "$p" ] || v="unclassified (the cells format changed shape)"
    read -r act w1 walk < <(sct display-message -p -t "$1" \
        '#{pane_active} #{window_index} #{E:@cockpit_fmt_cells}')
    if [ "$v" = other ]; then
        d=$(( ${2#*|} - (0$(sct list-windows -t "$1" -F "+$f" | tr -d '\n')) ))
        while read -r i l; do
            [ "$c" = "$s" ] && v=partial
            s=$(( s + l + (i == w1 ? d : 0) ))
        done < <(sct list-windows -t "$1" -F "#{window_index} $f")
        [ "$c" = "${4#*|}" ] && v=stale
    fi
    printf '%s: cells [%s], before the call [%s]; pane_active %s, the walk now [%s];' \
        "$v" "$c" "${4#*|}" "$act" "$walk"
    if [ "$5" = sel ]; then
        printf ' select-pane exit %s, stderr [%s];' "$SC_RC" "$(sc_line "$SCD/sel-err")"
    fi
    printf ' stop sent %s, planned at %s of %s ns of server CPU for a call (schedstat)' \
        "$SC_HIT" "$SC_X" "$SCPER"
}
sc_back() {
    sct select-pane -t "$3"
    if [ -n "${2%%|*}" ]; then sct set -p -t "$1" @panestate_ctx "${2%%|*}"
    else sct set -pu -t "$1" @panestate_ctx; fi
    if [ -n "${2#*|}" ]; then sct set -t "$1" @cockpit_ctx_all "${2#*|}"
    else sct set -u -t "$1" @cockpit_ctx_all; fi
}
sc_wrap() {                   # <percent>: agent-context on C, its tmux call's status kept
    [ -x "$SCD/bin/tmux" ] || { mkdir -p "$SCD/bin"
        printf '#!/bin/sh\n%s "$@" 2>> %s\nr=$?; echo "$r" >> %s; exit "$r"\n' \
            "$(tq "$TMUX_REAL")" "$(tq "$SCD/ctx-err")" "$(tq "$SCD/ctx-rc")" > "$SCD/bin/tmux"
        chmod +x "$SCD/bin/tmux"; }
    PATH="$SCD/bin:$PATH" sc_ctx "$1"
}
wqt() { "$TMUX_REAL" -L "$WQ" "$@" 2>/dev/null; }
wq_quiet() {
    local q=0
    until_out '[0-9]*' wqt show-options -gqv @cockpit_fmt_v ||
        bad "the $1 block's load writes the format stamp" "@cockpit_fmt_v set" \
            "[$(wqt show-options -gqv @cockpit_fmt_v)]"
    while [ $((q += 1)) -le 50 ]; do
        : > "$WQD/log"; "$WQD/cutarm" 1000000; sleep 0.2; "$WQD/cutarm" 0
        wqt show-options -gqv @wq_none >/dev/null       # its first call reads the disarm
        [ -s "$WQD/log" ] || break
    done
    [ "$q" -le 50 ] || bad "the $1 block's load goes quiet" "0.2 s with no clock call" \
        "a call in each of 50 rounds"
}
wq_focus() {
    wqt select-pane -t "$WQA"; wqt set -t c: @cockpit_ctx_all stale
    : > "$WQD/log"; "$WQD/cutarm" "${1:-0}"; wqt select-pane -t "$WQB"; "$WQD/cutarm" 0
    wqt show-options -gqv @wq_none >/dev/null       # its first call reads the disarm
}
wqx() {                       # [J]: agent-context on B over stale values, its call cut at J
    local g n=0
    wqt set -p -t "$WQB" @panestate_ctx 7; wqt set -t c: @cockpit_ctx_all stale
    wqt set -p -t "$WQB" @panestate_rl stale
    rm -f "$WQD/j" "$WQD/wqcl"; [ -z "${1:-}" ] || printf '%s\n' "$1" > "$WQD/j"
    feed '{"context_window":{"used_percentage":85}}' env TMUX="$SOCKDIR/$WQ,0,0" \
        TMUX_PANE="$WQB" PATH="$WQD/bin:$PATH" "$DIR/scripts/agent-context" >/dev/null 2>&1
    rm -f "$WQD/j"
    wqt show-options -gqv @wq_none >/dev/null       # its first call reads the disarm
    # The read ends in a literal mark and is made again until it does, as sc_read's does.
    while g=$(wqt display -p -t "$WQB" '#{@panestate_ctx}|#{@cockpit_ctx_all}|#{@panestate_rl}|#{l:.}')
        [ "${g%|.}" = "$g" ] && [ $((n += 1)) -lt 50 ]; do :; done
    printf '%s' "${g%|.}"
}
echo "== a review delivery cut at each clock call delivers once or says it cannot tell, never pasted with the review lost (#2774) =="
# deliver's paste arm unset a queued review's option with no -q, in the body of an if, then deleted
# its buffer: a cut on the option's name (3.8 cmd-set-option.c:252) dropped the delete, so the next
# Stop handed the older review over after the newer one was pasted. Its check read the buffers and
# the option in one call, each row cut on its own (cmd-list-buffers.c), so a cut row could hide a
# staged buffer and the delivery said pasted with nothing pasted, or hide the queued buffer and the
# option went with the buffer left. The clock (#736) is armed at each call J of one delivery into an
# idle agent pane holding an older queued review (the paste), and of one into a busy pane (the
# queue). J counts only the clock calls of the staging loads, the if-shell that runs either arm
# and the check reads, in the order they run, and a first uncut delivery counts them, so a change
# in any other call's count moves no J. The calls not walked are the is-agent read, whose cut
# refuses before anything is staged, and the label and jump key reads and the notice, which only
# word the notice. The next Stop's hand-over runs after each, so a J that delivers twice shows.
# The pane runs cat, so what is pasted lands in a file.
if need_tmux "review delivery cut"; then :; else
DQ="cockpit-delivcut-$$"; SOCKS="$SOCKS $DQ"; DQD=$(mktmpd); mkdir -p "$DQD/bin" "$DQD/w" "$DQD/state"
dqt() { "$TMUX_REAL" -L "$DQ" "$@" 2>/dev/null; }
: > "$DQD/got"
cut_server "$DQD" "$DQ" -d -s t -x 120 -y 40 -c "$DQD/w" "exec -a claude cat >> $(tq "$DQD/got")"
dqr=$?
if [ "$dqr" = 2 ]; then skip_ "review delivery cut ($CUT_WHY)"
elif [ "$dqr" != 0 ]; then
    bad "the review delivery block's cut server runs the clock" "cutclock.so in a live server" \
        "$CUT_WHY"
else
DQP=$(dqt display -p -t t: '#{pane_id}'); DQQ="cockpit-review-${DQP#%}"
dqt set -g @cockpit_agents_glob '|claude|'
until_out claude dqt display -p -t "$DQP" '#{pane_current_command}' >/dev/null
# Each message the delivery shows (dmsg: display-message, -l right before its text) is kept in
# said, as the #1322 block's stub keeps it. A check read is list-buffers, with -u before it or
# not, as master's lib sends it. While an every file names a J, each check read is cut at that J,
# and lbcl gets that read's clock calls. An ldonce file names a J for the next staging load
# (load-buffer) alone, and ldcl gets that load's clock calls.
# While an ldfail file is there, each staging load fails, as one tmux refuses.
cat > "$DQD/bin/tmux" <<DQSHIM
#!/bin/sh
lb=; case "\$1 \$2" in "-u list-buffers"|"list-buffers -F") lb=1 ;; esac
[ "\$1" = display-message ] && case " \$* " in *" -l "*)
    for a; do l=\$a; done; printf '%s\n' "\$l" >> "$DQD/said" ;; esac
if [ "\$1" = load-buffer ] && [ -e "$DQD/ldfail" ]; then cat > /dev/null; exit 1; fi
if [ "\$1" = load-buffer ] && [ -e "$DQD/ldonce" ]; then
    : > "$DQD/log"; "$DQD/cutarm" "\$(cat "$DQD/ldonce")"; rm -f "$DQD/ldonce"
    "$TMUX_REAL" -L "$DQ" "\$@"; rc=\$?
    "$DQD/cutarm" 0; wc -l < "$DQD/log" | tr -d ' ' > "$DQD/ldcl"; exit \$rc
fi
# While a stall file is there, the paste arm runs with no unset of the queued review's option,
# as when a cut ends each of its two copies.
if [ "\$1" = if-shell ] && [ -e "$DQD/stall" ]; then
    p=\$(printf '%s\n' "\$6" | sed 's/set-option -pqu -t [^ ]* @cockpit_review_queued ; //g')
    exec "$TMUX_REAL" -L "$DQ" "\$1" "\$2" "\$3" "\$4" "\$5" "\$p" "\$7"
fi
# While a blank file names b or o, each check read's b: rows or o: line keep their end and lose
# what they expand, the other answer a cut may give.
if [ -n "\$lb" ] && [ -e "$DQD/blank" ]; then
    k=\$(cat "$DQD/blank"); u=\$(printf '\037')
    "$TMUX_REAL" -L "$DQ" "\$@" | sed "s/^\$k:[^\$u]*\$u/\$k:\$u/"; exit
fi
if [ -n "\$lb" ] && [ -e "$DQD/every" ]; then
    : > "$DQD/log"; "$DQD/cutarm" "\$(cat "$DQD/every")"
    "$TMUX_REAL" -L "$DQ" "\$@"; rc=\$?
    wc -l < "$DQD/log" | tr -d ' ' > "$DQD/lbcl"; exit \$rc
fi
# While a walk file names a J, the clock is armed only inside each staging load, the if-shell that
# runs either arm and each check read, with J less the calls they made before it. Each adds its
# calls and its kind (load-buffer, if-shell or check) to wcl. The file goes once the cut fired: a
# call count of J means the J-th call was cut. Each answer goes through ans: while an lbonce file
# is there too, the next check read's o: line loses its end, as tmux's own format limit may cut
# it, and the file goes. A call deliver makes again is left out of wcl, though the walk counts its
# calls: a load that exits non-zero, or a check that exits 0 with a line deliver_whole refuses,
# written here as the test's own rule: each line is b:<name>, o:n or o:q<value>, then \037 and
# digits.
if [ -e "$DQD/walk" ] &&
    { [ "\$1" = load-buffer ] || [ "\$1" = if-shell ] || [ -n "\$lb" ]; }; then
    w=\$(cat "$DQD/walk"); : > "$DQD/log"; "$DQD/cutarm" "\$w"
    "$TMUX_REAL" -L "$DQ" "\$@" > "$DQD/ans"; rc=\$?
    "$DQD/cutarm" 0; c=\$(wc -l < "$DQD/log" | tr -d ' ')
    [ -z "\$lb" ] || [ ! -e "$DQD/lbonce" ] ||
        { rm -f "$DQD/lbonce"; sed -i 's/^o:.*/o:/' "$DQD/ans"; }
    cat "$DQD/ans"
    k=\$1; [ -z "\$lb" ] || k=check; u=\$(printf '\037')
    if [ "\$k" = load-buffer ] && [ "\$rc" != 0 ]; then :
    elif [ "\$k" = check ] && [ "\$rc" = 0 ] &&
        grep -qvxE "(b:.+|o:n|o:q.+)\$u[0-9]+" "$DQD/ans"; then :
    else echo "\$c \$k" >> "$DQD/wcl"; fi
    if [ "\$c" -lt "\$w" ]; then echo \$((w - c)) > "$DQD/walk"; else rm -f "$DQD/walk"; fi
    exit \$rc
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
dqgo() {                      # <J> <tag>: one delivery of a review holding DQ-<tag>-Z, cut at J
    local e=(-u TMUX_PANE TMUX="$SOCKDIR/$DQ,0,0")
    # DQC set: run outside tmux, in a locale that is not UTF-8; the stub names the server
    [ -z "${DQC:-}" ] || e=(-u TMUX_PANE -u TMUX LC_ALL=C)
    printf '## src.go:1 (+)\n> foo\nDQ-%s-Z\nend\n' "$2" > "$DQD/store"
    : > "$DQD/said"
    "$DQD/cutarm" "$1"
    env "${e[@]}" PATH="$DQD/bin:$PATH" timeout 30 \
        "$DIR/scripts/tmux-review" --deliver dq-client "$DQP" "$DQD/store" </dev/null >/dev/null 2>&1
    dqrc=$?
    "$DQD/cutarm" 0
    dqt show-options -gqv @dq_none >/dev/null       # its first call reads the disarm
}
dqwalk() {                    # <J> <tag>: dqgo, J counting only the walked calls; DQW their count
    : > "$DQD/wcl"; printf '%s\n' "$1" > "$DQD/walk"; dqgo 0 "$2"; rm -f "$DQD/walk"
    DQW=$(awk '{ n += $1 } END { print n + 0 }' "$DQD/wcl")
}
# The kinds in wcl in order, each with =<calls> when it made none
dqseq() { awk '{ printf "%s%s%s", (NR > 1 ? " " : ""), $2, ($1 > 0 ? "" : "=" $1) }' "$DQD/wcl"; }
# <tag>: what the delivery left and what the next Stop hands over. DQK: pasted, queued, cannot
# (a check that cannot tell) or refused. DQKEPT: the queued option and whether its buffer holds
# this review. DQV: empty, or the first thing wrong. Exit 0 delivers once, by the paste or the
# Stop; nothing delivers twice; the mark and the buffer go together; no staged buffer stays.
dqjudge() {
    local t=$1 said got=0 opt has staged out new old src i
    said=$(cat "$DQD/said")
    case $said in
        *'cannot be checked'*) DQK=cannot ;;
        *'refusing to deliver'*) DQK=refused ;;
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
    DQKEPT="$opt|$(dqt show-buffer -b "$DQQ" | grep -cxF "DQ-$t-Z")"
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
# <J> <run> <@panestate> <tag>: dqstep is one delivery and the next Stop through cqstep, from
# dqreset <@panestate> <tag>, so a run whose Stop says tmux did not answer in 2 s is made again
# from the reset (#2755): the hook gives up at 2 s and tmux may still run the call, so the queued
# review may go to no one. <run> (dqgo, dqwalk or dqgoev) gets <J> and the run's tag, and dqjudge
# reads that tag. A run made again has r and cqstep's CQRUN after its tag, so a paste of an earlier
# run is not counted as its own. dqsrun puts what the delivery and the Stop said in inv, where
# cqstep reads it: the Stop's fault is hook_fault's display-message, which the stub keeps in said.
# Exit 1 after three such runs, cqstep's words in DQV.
dqsreset() { DQT=$2; [ "$CQRUN" = 1 ] || DQT=$2r$CQRUN; dqreset "$1" "$DQT"; }
dqsrun() { "$2" "$1" "$DQT"; dqjudge "$DQT"; cat "$DQD/said" >> "$DQD/inv"; }   # <J> <run>
dqstep() {
    cqstep dqsreset "$DQD/inv" dqsrun "$@" > "$DQD/step" && return 0
    DQV=$(cat "$DQD/step"); return 1
}
dqgoev() {                    # <J> <tag>: dqgo uncut, with each check read cut at J
    printf '%s\n' "$1" > "$DQD/every"; dqgo 0 "$2"; rm -f "$DQD/every"
}
# What a delivery that cannot tell says, as where to look first
dqtell='may already be in the pane or queued for it: look there before sending it again'
dqreset done u; dqgo 0 u; dqjudge u
is "an uncut delivery into an idle agent pane pastes the review once and drops the older one" \
    "pasted|" "$DQK|$DQV"
dqstep 0 dqgo running v
is "an uncut delivery into a busy agent pane queues the review, and the Stop hands it over once" \
    "queued|" "$DQK|$DQV"
# A check read tmux cut is read again, and only the whole read is counted
: > "$DQD/lbonce"; dqstep 1000000 dqwalk done ca
is "#2822: an uncut walk whose first check read was cut counts its load, its if-shell and its check once each, in that order, and says pasted" \
    "load-buffer if-shell check|pasted||lbonce gone" \
    "$(dqseq)|$DQK|$DQV|lbonce $([ -e "$DQD/lbonce" ] && echo left || echo gone)"
rm -f "$DQD/lbonce"
dqcan=0
for dqs in done running; do
    dqstep 1000000 dqwalk "$dqs" "c$dqs"; dqn=$DQW
    [ "$dqn" -gt 0 ] ||
        bad "a delivery into a $dqs pane makes clock calls in its loads, arms and check" "above 0" "$dqn"
    dqw=pasted; [ "$dqs" = done ] || dqw=queued
    is "#2774: the uncut walk of a delivery into a $dqs agent pane counts clock calls in its load, its if-shell and its check, in that order, and says $dqw" \
        "load-buffer if-shell check|$dqw|" "$(dqseq)|$DQK|$DQV"
    dqm=0 dq1=""
    for j in $(seq 1 $((dqn + 1))); do
        dqstep "$j" dqwalk "$dqs" "$dqs$j"; dqst=$?
        [ "$DQK" != cannot ] || dqcan=$((dqcan + 1))
        [ -z "$DQV" ] || { dqm=$((dqm + 1)); [ -n "$dq1" ] || dq1="J=$j $DQV"; }
        [ "$dqst" = 0 ] || break
    done
    is "#2774: a delivery into a $dqs agent pane cut at any clock call of its loads, its arms and its check delivers once or refuses, never pasted with the review lost or handed over twice" \
        "0" "$dqm${dq1:+, first $dq1 of $dqn calls}"
done
is "#2774: a check read cut once is read again, so no J of either walk says it cannot tell" \
    "0" "$dqcan"
# Every check read cut at the same J: up to three reads, then the delivery says it cannot tell,
# exits 1, and leaves the review it queued, its mark and its buffer, for the Stop to hand over once.
printf '1000000\n' > "$DQD/every"; dqreset running e; dqgo 0 e; rm -f "$DQD/every"; dqjudge e
dqk=$(cat "$DQD/lbcl" 2>/dev/null)
case $dqk in ''|*[!0-9]*|0) bad "the check's read makes clock calls to cut" "above 0" "[$dqk]"
    dqk=0 ;; esac
dqm=0 dq1="" dqcan=0
for j in $(seq 1 "$dqk"); do
    dqstep "$j" dqgoev running "e$j"; dqst=$?
    case $DQK in
        cannot) dqcan=$((dqcan + 1))
            [ "$DQKEPT" = "$DQQ|1" ] || DQV="${DQV:-cannot tell, but kept [$DQKEPT]}" ;;
        queued) ;;
        *) DQV="${DQV:-$DQK said}" ;;
    esac
    [ -z "$DQV" ] || { dqm=$((dqm + 1)); [ -n "$dq1" ] || dq1="J=$j $DQV"; }
    [ "$dqst" = 0 ] || break
done
is "#2774: a check cut at each of its three reads says it cannot tell and keeps the queued review's mark and buffer" \
    "0, cut said" "$dqm${dq1:+, first $dq1 of $dqk calls}, $([ "$dqcan" -gt 0 ] && echo cut said ||
        echo "no J cut each read")"
# A cut may keep a row's end and drop what it expands: each b: row with no name, or the o: line
# with no mark, at every check read of a delivery into a busy pane. No buffer has an empty name and
# only an unset mark reads n, so each says it cannot tell and keeps the queued review.
for dqb in b o; do
    printf '%s\n' "$dqb" > "$DQD/blank"; dqreset running "x$dqb"; dqgo 0 "x$dqb"
    rm -f "$DQD/blank"; dqjudge "x$dqb"
    is "#2774: a check whose $dqb: answer keeps its end but loses what it expands at each read says it cannot tell and keeps the queued review" \
        "cannot|$DQQ|1|" "$DQK|$DQKEPT|$DQV"
done
# A paste that landed, then every check read cut at the same J: up to three reads, then the
# delivery says the review may already be in the pane, as it is, and nothing pastes it again, by the
# delivery or by the next Stop. Each J that says it cannot tell wants one paste in the pane's file.
printf '1000000\n' > "$DQD/every"; dqreset done p; dqgo 0 p; rm -f "$DQD/every"; dqjudge p
dqk=$(cat "$DQD/lbcl" 2>/dev/null)
case $dqk in ''|*[!0-9]*|0) bad "the check's read after a paste makes clock calls to cut" "above 0" \
    "[$dqk]"; dqk=0 ;; esac
dqm=0 dq1="" dqcan=0
for j in $(seq 1 "$dqk"); do
    printf '%s\n' "$j" > "$DQD/every"; dqreset done "p$j"; dqgo 0 "p$j"; rm -f "$DQD/every"
    dqjudge "p$j"
    case $DQK in
        cannot) dqcan=$((dqcan + 1))
            for i in $(seq 1 20); do
                dqn=$(grep -cxF "DQ-p$j-Z" "$DQD/got"); [ "$dqn" = 0 ] || break; sleep 0.1
            done
            [ "$dqn" = 1 ] || DQV="${DQV:-cannot tell, $dqn pastes landed}"
            grep -qF "$dqtell" "$DQD/said" ||
                DQV="${DQV:-cannot tell, said [$(cat "$DQD/said")]}" ;;
        pasted) ;;
        *) DQV="${DQV:-$DQK said}" ;;
    esac
    [ -z "$DQV" ] || { dqm=$((dqm + 1)); [ -n "$dq1" ] || dq1="J=$j $DQV"; }
done
is "#2774: a paste that landed, then a check cut at each of its three reads, says the review may already be in the pane, with one paste and nothing handed over at the next Stop" \
    "0, cut said" "$dqm${dq1:+, first $dq1 of $dqk calls}, $([ "$dqcan" -gt 0 ] && echo cut said ||
        echo "no J cut each read")"
# The staging's load expands its path "-" as a format (tmux 3.8 cmd-load-buffer.c:108), and a cut
# makes it "", so the load fails with no buffer set. The first load of a delivery into an idle pane
# is cut at each of its clock calls: the load goes again, and the review is pasted once.
printf '1000000\n' > "$DQD/ldonce"; dqreset done l; dqgo 0 l; rm -f "$DQD/ldonce"; dqjudge l
dql=$(cat "$DQD/ldcl" 2>/dev/null)
case $dql in ''|*[!0-9]*|0) bad "the staging's load makes clock calls to cut" "above 0" "[$dql]"
    dql=0 ;; esac
dqm=0 dq1=""
for j in $(seq 1 "$dql"); do
    printf '%s\n' "$j" > "$DQD/ldonce"; dqreset done "l$j"; dqgo 0 "l$j"; rm -f "$DQD/ldonce"
    dqjudge "l$j"
    [ "$DQK|$DQV" = "pasted|" ] || { dqm=$((dqm + 1)); [ -n "$dq1" ] || dq1="J=$j $DQK $DQV"; }
done
is "#2774: a staging load cut at each of its clock calls is loaded again, and the review is pasted once" \
    "0" "$dqm${dq1:+, first $dq1 of $dql calls}"
# Outside tmux, in a locale that is not UTF-8, tmux writes each control character of an answer as _
# (server-client.c, utf8_sanitize), the \037 that ends each check row too, unless the read has -u.
DQC=1; dqreset done c; dqgo 0 c; unset DQC; dqjudge c
is "#2774: a delivery with no TMUX under LC_ALL=C reads its check whole and says pasted, exit 0" \
    "pasted|0|" "$DQK|$dqrc|$DQV"
# Two cuts end both unsets of the queued review's option in a paste that lands, and the delete after
# them frees its buffer, so the mark stays with no buffer and no staged buffer is left. The stub
# drops both unsets from the paste arm. The delivery unsets the mark and says it cannot tell, as the
# paste may have landed, which it did, and the next Stop hands nothing over.
: > "$DQD/stall"; dqreset done s; dqgo 0 s; rm -f "$DQD/stall"; dqjudge s
for i in $(seq 1 20); do
    dqn=$(grep -cxF "DQ-s-Z" "$DQD/got"); [ "$dqn" = 0 ] || break; sleep 0.1
done
grep -qF "$dqtell" "$DQD/said" || DQV="${DQV:-said [$(cat "$DQD/said")]}"
is "#2774: a paste that lands with both unsets of the queued mark cut says it cannot tell, with one paste, the mark gone and nothing handed over" \
    "cannot|1|" "$DQK|$dqn|$DQV"
# A staging load tmux fails each of its three times: the delivery refuses in a message that names
# the store, as every refusal after the store check does, and pastes nothing.
: > "$DQD/ldfail"; dqreset done f; dqgo 0 f; rm -f "$DQD/ldfail"; dqjudge f
dqn=$(grep -cF "cockpit: could not stage the review, refusing to deliver; comments kept at $DQD/store" \
    "$DQD/said")
is "#2774: a staging load tmux fails each time refuses in a message that names the store" \
    "refused|1|" "$DQK|$dqn|$DQV"
fi
dqt kill-server
fi

hq_only() {                   # <hook[i]>: every global hook but that one unset
    local h
    for h in $({ wqt show-hooks -g; wqt show-hooks -gw; } | sed -n 's/^\([a-z-]*\[[0-9]*\]\) .*/\1/p'); do
        [ "$h" = "$1" ] || wqt set-hook -gu "$h"
    done
}
hq_runs() { wc -l < "$WQD/runs" | tr -d ' '; }
hq_more() { [ "$(hq_runs)" -gt "$1" ] && echo y; }   # <count>: y once a run came after it
hq_event() {
    local o=$1 p=$2 j=$3 n; shift 3
    HQ0=$(wqt show-options -gqv "$o"); n=$(hq_runs)
    : > "$WQD/log"; "$WQD/cutarm" "$j"; wqt "$@"; "$WQD/cutarm" 0
    wqt show-options -gqv @wq_none >/dev/null       # its first call reads the disarm
    HQ1=$(wqt show-options -gqv "$o"); HQL=""
    [ "$HQ1" != "$HQ0" ] && [ "$j" != 0 ] || p=$POLLS
    if POLLS=$p until_out y hq_more "$n"; then HQL=$(tail -n 1 "$WQD/runs"); fi
}
hq_moved() { [ "$HQ1" = "$HQ0" ] || echo moved; }
hq_walk() {
    local j w
    "$2" 1000000; HQN=$(wc -l < "$WQD/log" | tr -d ' ')
    [ "$HQN" -gt 0 ] || bad "the $2 event makes clock calls to cut" "above 0" "$HQN"
    HQU=0 HQM=0 HQF=""
    for j in $(seq 1 $((HQN + 1))); do
        "$2" "$j"
        [ "$HQ1" = "$HQ0" ] || continue
        HQU=$((HQU + 1)); w=$1
        [ "$w" != seq ] || w="sweep${HQ1:+ $HQ1}"
        [ "$HQL" = "$w" ] || { HQM=$((HQM + 1)); [ -n "$HQF" ] || HQF="J=$j kept [$HQ1] and ran [$HQL], the \
last message [$(wqt show-messages | grep 'option: ' | tail -n 1)]"; }
    done
    [ "$HQU" -gt 0 ] || bad "a $2 walk leaves the seq as it was at some J" "above 0" "0 of $((HQN + 1))"
}
hq_kill() {                   # [J]: a new pane killed with the clock armed at J
    local p
    p=$(wqt split-window -d -P -F '#{pane_id}' -t c: -c "$WQD/w" 'exec sleep 300')
    hq_event @cockpit_sweep_seq 5 "${1:-0}" kill-pane -t "$p"
}
hq_split() {                  # [J]: a split with the clock armed at J, its pane killed after
    hq_event @cockpit_layout_seq 30 "${1:-0}" split-window -d -t c: -c "$WQD/w" 'exec sleep 300'
    wqt kill-pane -a -t "$WQA"
}
hq_dec() { wqt show-options -gqv @cockpit_restore_decided; }
hq_armed() { wqt show-hooks -g client-session-changed | grep -c '^client-session-changed\[10\]'; }
hq_switch() {
    wqt set-option -gu @cockpit_restore_decided
    wqt set-hook -g 'client-session-changed[10]' "$HQH"
    if [ "$HQS" = c ]; then HQS=d; else HQS=c; fi
    : > "$WQD/log"; "$WQD/cutarm" "${1:-0}"; wqt switch-client -c "$HQC" -t "$HQS"; "$WQD/cutarm" 0
    wqt show-options -gqv @wq_none >/dev/null       # its first call reads the disarm
}
nfq_slots() { wqt show-options -s | grep -c -- '-theme-[a-z-]* default$'; }
nfq_at() {                    # <J> <words...>: those words as one call, with the clock armed at J
    local j=$1; shift
    : > "$WQD/log"; "$WQD/cutarm" "$j"; wqt "$@"; "$WQD/cutarm" 0
    wqt show-options -gqv @wq_none >/dev/null       # its first call reads the disarm
}
nfq_nc() {                    # <J>: every slot red, then the load's NO_COLOR call cut at J
    local s a=()
    for s in black white dark-grey light-grey blue red cyan yellow green magenta; do
        a+=(set-option -s "dark-theme-$s" red \; set-option -s "light-theme-$s" red \;)
    done
    wqt "${a[@]}"
    nfq_at "$1" "${NFQA[@]}"
}
nfq_own() {                   # -> each window of c's own pane-border-status, - for none
    local w v out=''
    for w in $(wqt list-windows -t c: -F '#{window_id}'); do
        v=$(wqt show-options -w -t "$w" -v pane-border-status); out+="${v:--} "
    done
    printf '%s' "${out% }"
}
nfq_fs() {                    # <in|out> <J>: the windows as the press finds them, then its list cut at J
    local w f=$NFQO a=()
    [ "$1" = out ] || f=$NFQI
    for w in $(wqt list-windows -t c: -F '#{window_id}'); do
        if [ "$1" = in ]; then a+=(set -uw -t "$w" pane-border-status \;)
        else a+=(set -w -t "$w" pane-border-status off \;); fi
    done
    wqt "${a[@]}"
    read -ra a <<< "$(wqt display -p -t c: "$f" | sed 's/;/ ; /g; s/[[:space:]]*;[[:space:]]*$//')"
    nfq_at "$2" "${a[@]}"
}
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
is "a new name gets a worktree under cockpit-wt and prints its path" "$WCCACHE/cockpit-wt/feat-x" \
   "$(wc_run '{"session_id":"s","cwd":"'"$WCREPO"'","hook_event_name":"WorktreeCreate","name":"feat-x"}' |
       tail -n1)"
is "and that worktree is on a branch of the same name" "feat-x" \
    "$(git -C "$WCCACHE/cockpit-wt/feat-x" branch --show-current 2>/dev/null)"
is "an existing branch is checked out, not recreated" "old" \
   "$(wc_run '{"name": "old", "cwd": "'"$WCREPO"'"}' >/dev/null; \
       git -C "$WCCACHE/cockpit-wt/old" branch --show-current 2>/dev/null)"
is "an existing worktree is reused (claude --worktree <name> reopens it)" \
    "$WCCACHE/cockpit-wt/old" "$(wc_run '{"name":"old"}' | tail -n1)"
is "only the path reaches stdout" "1" "$(wc_run '{"name":"feat-y"}' | grep -c .)"
wc_run '{"name":"../escape"}' >/dev/null; is "a name with .. is refused" "1" "$?"
[ -e "$WCCACHE/escape" ] &&
    bad "a name with .. is refused" "nothing created" "$WCCACHE/escape exists"
wc_run '{"cwd":"x"}' >/dev/null; is "no name is refused" "1" "$?"
wc_run '{"name":"."}' >/dev/null; is "a bare . is refused" "1" "$?"
# rev-parse resolves revision syntax: main@{0} "verified" as an existing
# branch and checked out a detached historical commit instead of a branch.
wc_run '{"name":"main@{0}"}' >/dev/null; is "revision syntax is refused, not resolved" "1" "$?"
[ -e "$WCCACHE/cockpit-wt/main@{0}" ] && bad "and nothing is checked out for it" "nothing" "a tree"
is "HOME unset is a refusal, not a bash error" "1" \
    "$(cd "$WCREPO" && feed '{"name":"h"}' \
    env -u HOME -u XDG_CACHE_HOME "$DIR/scripts/worktree-create" >/dev/null 2>&1; echo $?)"
# The cache is one namespace for every repo on the machine.
WCREPO2=$(mktmpd); ( cd "$WCREPO2" && git init -q -b main . ) >/dev/null 2>&1
( cd "$WCREPO2" && feed '{"name":"old"}' \
    env XDG_CACHE_HOME="$WCCACHE" "$DIR/scripts/worktree-create" >/dev/null 2>"$WCCACHE/err2" )
is "another repo asking for a taken name is refused" "1" "$?"
case "$(cat "$WCCACHE/err2")" in *"not a worktree of this repo"*) ok "and told why" ;;
    *) bad "and told why" "not a worktree of this repo" "$(cat "$WCCACHE/err2")" ;;
esac
mkdir -p "$WCCACHE/cockpit-wt/plain"
wc_run '{"name":"plain"}' >/dev/null
is "a plain directory of that name is refused, not handed over" "1" "$?"
rm -rf "$WCCACHE/cockpit-wt/feat-y"
is "a removed tree's stale entry does not block the name forever" "$WCCACHE/cockpit-wt/feat-y" \
    "$(wc_run '{"name":"feat-y"}' | tail -n1)"
is "a relative XDG_CACHE_HOME is ignored, not resolved into the repo" \
    "$WCCACHE/.cache/cockpit-wt/rel-x" \
   "$(cd "$WCREPO" && feed '{"name":"rel-x"}' \
       env XDG_CACHE_HOME=relcache HOME="$WCCACHE" "$DIR/scripts/worktree-create" 2>/dev/null |
       tail -n1)"
# WorktreeRemove fires when claude means to remove (a subagent finished, the
# human chose remove on exit). Mirror its own rule for git-made trees: a clean
# tree and a merged branch go, anything with work in it stays.
wr_run() { ( cd "$WCREPO" &&
        feed "$(printf '{"session_id":"s","hook_event_name":"WorktreeRemove","worktree_path":"%s"}' "$1")" \
        env XDG_CACHE_HOME="$WCCACHE" "$DIR/scripts/worktree-remove" 2>"$WCCACHE/rerr" )
}
wr_run "$WCCACHE/cockpit-wt/feat-y"; is "a clean tree on a merged branch is removed" "0" "$?"
[ -d "$WCCACHE/cockpit-wt/feat-y" ] && bad "and its directory is gone" "gone" "still there"
is "and its branch too" "" "$(git -C "$WCREPO" branch --list feat-y)"
printf 'edit\n' >> "$WCCACHE/cockpit-wt/old/f"
wr_run "$WCCACHE/cockpit-wt/old"
[ -d "$WCCACHE/cockpit-wt/old" ] && ok "a dirty tree is kept" ||
    bad "a dirty tree is kept" "kept" "removed"
git -C "$WCCACHE/cockpit-wt/old" -c user.name=t -c user.email=t@e commit -qam wip
wr_run "$WCCACHE/cockpit-wt/old"
is "a clean tree whose branch has unmerged commits keeps the branch" "old" \
    "$(git -C "$WCREPO" branch --list old | tr -d '*+ ')"
wr_run "/nonexistent/x"; is "a path that is not ours is a no-op, exit 0" "0" "$?"
# claude removes a git worktree ITSELF before the hook runs, and runs the hook
# with cwd inside the deleted directory (measured on 2.1.246 via ExitWorktree),
# so the branch has to be found without a cwd and without the tree.
wc_run '{"name":"feat-z"}' >/dev/null
git -C "$WCREPO" worktree remove "$WCCACHE/cockpit-wt/feat-z" >/dev/null 2>&1
( cd "$WCCACHE/cockpit-wt" && feed "$(printf '{"worktree_path":"%s"}' "$WCCACHE/cockpit-wt/feat-z")" \
    env XDG_CACHE_HOME="$WCCACHE" "$DIR/scripts/worktree-remove" 2>/dev/null )
is "a tree claude already removed still gets its merged branch deleted" "" \
    "$(git -C "$WCREPO" branch --list feat-z)"
[ -e "$WCCACHE/cockpit-wt/feat-z.repo" ] &&
    bad "and the sidecar goes with it" "gone" "still there" || ok "and the sidecar goes with it"
wr_run "$WCREPO"
[ -d "$WCREPO/.git" ] && ok "the main checkout is never removed" ||
    bad "the main checkout is never removed" "kept" "removed"
git -C "$WCREPO" worktree prune >/dev/null 2>&1
# Claude Code can hold the hook's stdin open past the payload; $(cat) waited for EOF forever.
held=$( { printf '{"name":"held"}\n'; sleep 3; } | ( cd "$WCREPO" &&
    XDG_CACHE_HOME="$WCCACHE" timeout 2 "$DIR/scripts/worktree-create" 2>/dev/null ); echo "rc=$?" )   # pipe kept: held stdin
is "worktree-create returns while claude holds stdin open" "$WCCACHE/cockpit-wt/held
rc=0" "$held"
held=$( { printf '{"worktree_path":"/nonexistent/x"}\n'; sleep 3; } |   # pipe kept: held stdin
    ( XDG_CACHE_HOME="$WCCACHE" timeout 2 "$DIR/scripts/worktree-remove" 2>/dev/null ); \
    echo "rc=$?" )
is "worktree-remove returns while claude holds stdin open" "rc=0" "$held"
is "worktree-remove with HOME unset is a quiet no-op, not a bash error" "0:" \
   "$(feed '{"worktree_path":"/x/cockpit-wt/a"}' \
       env -u HOME -u XDG_CACHE_HOME "$DIR/scripts/worktree-remove" 2>&1; echo "$?:")"
is "worktree-remove of a tree with no .repo sidecar is quiet, not a bash error" "0:" \
   "$(feed "$(printf '{"worktree_path":"%s"}' "$WCCACHE/cockpit-wt/nosidecar")" \
       env XDG_CACHE_HOME="$WCCACHE" "$DIR/scripts/worktree-remove" 2>&1; echo "$?:")"

gb_lib() {                    # <mode> <git args...> -> rc|stderr, from git() at a 1 s bound
    printf '%s\n' "$1" > "$GBD/mode"; shift
    rm -f "$GBD/pids"
    ( PATH="$GBD/bin:$PATH"; . "$DIR/scripts/lib/git.sh"; GIT_BOUND=1
      git -C "$GBD/r" "$@" > /dev/null 2> "$GBD/err"; printf '%s|%s' "$?" "$(cat "$GBD/err")" )
}
gb_wc() {                     # <mode> <name>: worktree-create's rc|its last stderr line
    printf '%s\n' "$1" > "$GBD/mode"
    ( cd "$GBD/r" && feed "$(printf '{"hook_event_name":"WorktreeCreate","name":"%s"}' "$2")" \
      env PATH="$GBD/bin:$PATH" XDG_CACHE_HOME="$GBD/cache" "$DIR/scripts/worktree-create" \
          > "$GBD/out" 2> "$GBD/err"; printf '%s|%s' "$?" "$(tail -n 1 "$GBD/err")" )
}
gb_sm() {                     # <git args...> -> rc|stderr|pids left, git() at a 1 s tree bound
    printf '%s\n' --porcelain=2 > "$GBD/mode"; rm -f "$GBD/pids"
    # shellcheck disable=SC2034  # GIT_BOUND and GIT_BOUND_TREE are read by git.sh's git_bound
    ( PATH="$GBD/bin:$PATH"; export GIT_EXEC_PATH="$GBD/bin"; . "$DIR/scripts/lib/git.sh"
      GIT_BOUND=1 GIT_BOUND_TREE=1
      git -C "$GBD/s" "$@" > /dev/null 2> "$GBD/err"; printf '%s|%s|' "$?" "$(cat "$GBD/err")" )
    pids_gone "$GBD/pids" 3 sleep
}
rg_n() { "$TMUX_REAL" -L "$RG" capture-pane -p -J -S - -t "$RGCTL" | grep -c 'GRC=[0-9]'; }
rg_wait() {
    local i; for i in $(seq 1 60); do [ "$(rg_n)" -gt "$1" ] && return 0; sleep 0.1; done; return 1
}
rg_run() {
    local n0 sr; n0=$(rg_n); sr=$(printf '%q' "${RG_SCRIPTS:-$DIR/scripts}/agent-state")
    "$TMUX_REAL" -L "$RG" send-keys -t "$RGCTL" \
        "${RG_PRE:-}TMUX_PANE=$RGAP XDG_STATE_HOME=$(printf '%q' "$RGSTATE") $sr sub-reconcile < $(printf '%q' "$1") > $(printf '%q' "$RGSTATE/out") 2> $(printf '%q' "$RGSTATE/err"); echo GRC=\$?" Enter
    rg_wait "$n0"
}
rg_rc() { "$TMUX_REAL" -L "$RG" capture-pane -p -J -S - -t "$RGCTL" | grep -o 'GRC=[0-9]*' | tail -1
}
rgi_pay() {                   # <session_id> [stop_hook_active] [message] -> $RGIF
    printf '{"session_id":"%s","transcript_path":"%s/tx.jsonl","cwd":"%s",' \
        "$1" "$RGSTATE" "$RGDIR" > "$RGIF"
    printf '"hook_event_name":"Stop","stop_hook_active":%s,"last_assistant_message":"%s"}\n' \
        "${2:-false}" "${3:-ok}" >> "$RGIF"
}
rgb_pay() {                   # <background_tasks body> [message] -> $RGB
    printf '{"session_id":"%s","transcript_path":"%s/tx.jsonl","cwd":"%s",' \
        11111111-2222-4333-8444-555555555555 "$RGSTATE" "$RGDIR" > "$RGB"
    printf '"hook_event_name":"Stop","stop_hook_active":false,"last_assistant_message":"%s",' \
        "${2:-ok}" >> "$RGB"
    printf '"background_tasks":[%s],"session_crons":[]}\n' "$1" >> "$RGB"
}
rgb_get() {                   # -> <mark>|<the reason it was left>
    printf '%s|%s' "$("$TMUX_REAL" -L "$RG" show-option -pqv -t "$RGAP" @cockpit_review)" \
        "$("$TMUX_REAL" -L "$RG" show-option -pqv -t "$RGAP" @cockpit_review_err)"
}
rgb_q() {                     # -> <queued option>|<buffers by the pane's name>
    printf '%s|%s' "$("$TMUX_REAL" -L "$RG" show-option -pqv -t "$RGAP" @cockpit_review_queued)" \
        "$("$TMUX_REAL" -L "$RG" list-buffers -F '#{buffer_name}' | grep -cxF "$RGQB" || :)"
}
rgb_lost() {                  # <option> -> <mark>|<reason>|<option>|<buffers>|<handed over>|<lost lines>
    "$TMUX_REAL" -L "$RG" set-option -pu -t "$RGAP" @cockpit_review
    "$TMUX_REAL" -L "$RG" set-option -p -t "$RGAP" @cockpit_review_queued "$1"
    : > "$RGQL/said"; rgb_pay ""; RG_PRE="PATH=$(printf '%q' "$RGQL"):\$PATH " rg_run "$RGB"
    printf '%s|%s|%s|%s' "$(rgb_get)" "$(rgb_q)" "$(grep -c additionalContext "$RGSTATE/out" || :)" \
        "$(grep -cF "the review queued for " "$RGQL/said" || :)"
}
rge_err() { "$TMUX_REAL" -L "$RG" show-option -pqv -t "$RGAP" @cockpit_review_err; }
rge_n() { grep -c "^$1" "$RGELOG"; }           # <S|M> -> how many so far
rge_set() { "$TMUX_REAL" -L "$RG" set-option -p -t "$RGAP" @cockpit_review_err "$1"; }
rgo() {                       # <dir> <env...> -> D=<--delta's exit>
    "$TMUX_REAL" -L "$RG" set-option -p -t "$RGAP" @cockpit_dir "$1" >/dev/null 2>&1
    "$TMUX_REAL" -L "$RG" run-shell "$rgo_env $2 XDG_STATE_HOME=$(printf '%q' "$RGSTATE") \
        $(tq "$DIR/scripts/tmux-review") --delta $RGAP; echo D=\$?" 2>/dev/null | tail -1
}
rgo_git() {                   # <env...>: rev-parse in $RGO/own
    bash -c "$rgo_env $1 git -C $(printf '%q' "$RGO/own") rev-parse --is-inside-work-tree" \
        >/dev/null 2>&1
}
rg_queue() {                  # <text>: a review queued for the pane, as --deliver's queue arm leaves it
    printf '%s' "$1" | "$TMUX_REAL" -L "$RG" load-buffer -b "$RGQB" - \; \
        set-option -p -t "$RGAP" @cockpit_review_queued "$RGQB" >/dev/null 2>&1
}
rg_buf() {                    # -> whether the pane's buffer is there
    "$TMUX_REAL" -L "$RG" list-buffers -F '#{buffer_name}' | grep -qxF "$RGQB" && echo present || echo absent
}
rg2_run() {                   # <stdin-file>  the same hook, in the OTHER server; run-shell waits
    "$TMUX_REAL" -L "$RG2" \
        run-shell "TMUX_PANE=$RG2AP XDG_STATE_HOME=$(printf '%q' "$RGSTATE") '$DIR/scripts/agent-state' sub-reconcile < $(printf '%q' "$1") > $(printf '%q' "$RGSTATE/out2") 2>&1" >/dev/null 2>&1
}
ow() {                        # <pane> <script> [arg]: run as that pane's hook, stdin $OWP
    TMUX="$OWSP,0,0" TMUX_PANE=$1 XDG_STATE_HOME="$OWST" COCKPIT_TUI_BIN="$OWBIN" \
        PATH="${OW_SHIM:+$OW_SHIM:}$PATH" "$2" ${3:+"$3"} < "$OWP" >/dev/null 2>&1
}
ow_cut() {
    printf '%s\n' "$1" > "$OWST/cutrow"; echo cut > "$OWST/pmode"; OW_SHIM=$OWST/shim
    printf '%s|%s' "$(ow_stop "$OWA" "$OWU1")" \
        "$("$TMUX_REAL" -L "$OW" show-option -pqv -t "$OWA" @cockpit_review_err)"
    OW_SHIM=; rm -f "$OWST/cutrow" "$OWST/pmode"
}
ow_tool() {                   # <event> <session> <tool> <key> <path> -> $OWP
    printf '{"session_id":"%s","transcript_path":"%s/tx.jsonl","cwd":"%s","hook_event_name":"%s",' \
        "$2" "$OWST" "$OWDIR" "$1" > "$OWP"
    printf '"tool_name":"%s","tool_input":{"%s":"%s","old_string":"a","new_string":"b"}}\n' \
        "$3" "$4" "$5" >> "$OWP"
}
ow_stop() {                   # <pane> <session>: its Stop, then the pane's mark
    printf '{"session_id":"%s","transcript_path":"%s/tx.jsonl","cwd":"%s",%s}\n' "$2" "$OWST" \
        "$OWDIR" '"hook_event_name":"Stop","stop_hook_active":false' > "$OWP"
    # the ◆ is the review-gate plugin's, under agent-state sub-reconcile (#2112)
    ow "$1" "$DIR/scripts/agent-state" sub-reconcile
    "$TMUX_REAL" -L "$OW" show-option -pqv -t "$1" @cockpit_review
}
ow_has() { [ -e "$1" ] && echo yes || echo no; }
ow_cmd() { "$TMUX_REAL" -L "$OW" display-message -p -t "$OWC" '#{pane_current_command}'; }
sshdest() { ARGV=("$@"); ssh_target; }
tw_home() { HOME=$1 "$DIR/scripts/tmux-where" path "$2" "$3" "$4" 2>&1 | plain; }
hb_path() { "$TMUX_REAL" -L "$HB" display -p -t "t:$1" '#{E:@cockpit_where_path}' 2>/dev/null; }
wset() { TMUX="$SOCKDIR/$WS,0,0" "$COCKPIT_TUI_BIN" bar-branch "$1" >/dev/null 2>&1; }
wsb() { "$TMUX_REAL" -L "$WS" show-option -pqv -t "$1" @cockpit_branch; }
wsbs() { printf '%s|%s' "$(wsb "$WSR")" "$(wsb "$WSP")"; }
wslb() { "$TMUX_REAL" -L "$WS" set-option -p -t "$WSR" @cockpit_branch was1 \; \
    set-option -p -t "$WSP" @cockpit_branch was2 >/dev/null 2>&1; wsn_o="$wsn_o$(wsbs)>"; }
op() { "$DIR/scripts/tmux-open-path" --dry-run "$OP" "$1"; }
gr() { env GIT_CEILING_DIRECTORIES="$GR" PATH="$GR/gs:$PATH" \
           "$DIR/scripts/tmux-open-path" --dry-run "$1" "$2" 2>&1; }
grn() { local n=0; [ -f "$GR/gs/calls" ] && n=$(wc -l < "$GR/gs/calls"); rm -f "$GR/gs/calls"
        printf '%s' "$((n))"; }
grd() {
    local log
    : > "$GR/et/log"
    ( cd "$GRS" && env GIT_CEILING_DIRECTORIES="$GR" PATH="$GR/et:$GR/gs:$PATH" \
          TMUX_LOG="$GR/et/log" CLICK_LINE="$1" COCKPIT_TUI_BIN="$GR/et/ct" \
          "$DIR/scripts/tmux-open-path" c1 %1 \
          </dev/null >/dev/null 2>&1 )
    log=$(cat "$GR/et/log")
    case $log in
        *"no file on that line"*) printf 'no file' ;;
        *NEWWIN*" $(tq "${2-}")") printf 'opened %s' "$2" ;;
        *NEWWIN*) printf 'opened elsewhere' ;;
        *) printf 'other: %s' "$log" ;;
    esac
}
tc_gone() {                   # <command...>, run from a folder that is removed first
    ( mkdir "$TCD/go"$'\a'ne && cd "$TCD/go"$'\a'ne && rmdir "$TCD/go"$'\a'ne && "$@" )
}
tc_has() { "$TMUX_REAL" -L "$TC" has-session -t "=$1" 2>/dev/null && echo made || echo none; }
tc_no() {                     # <name> <TM_PANE> [PATH] -> rc|its last line|made or none
    local out rc
    out=$(cd "$TCD/a" && env -u TMUX_PANE TM_PANE="$2" TMUX="$SOCKDIR/$TC,0,${tcsid#\$}" \
        PATH="${3:-$PATH}" "$DIR/scripts/tm" "$1" </dev/null 2>&1); rc=$?
    printf '%s|%s|%s' "$rc" "${out##*$'\n'}" "$(tc_has "$1")"
}
tc_root() {                   # <socket> <session> -> the server's folder|the window's folder
    local pid
    pid=$("$TMUX_REAL" -L "$1" display-message -p '#{pid}' 2>/dev/null)
    "$TMUX_REAL" -L "$1" new-window -d -t "$2:" -c "$TCD/good" \
        "exec $(tq "$TCD/stand-in") $(tq "$TCD/in-$1")" >/dev/null 2>&1
    until_out '?*' cat "$TCD/in-$1"
    printf '%s|%s' "$(readlink "/proc/$pid/cwd")" "$(cat "$TCD/in-$1" 2>/dev/null)"
    "$TMUX_REAL" -L "$1" kill-server >/dev/null 2>&1
    rm -f "$SOCKDIR/$1"
}
tc_left() { [ -S "$1/$2" ] && echo left || echo none; }   # <folder> <socket name>
tc_up() { "$TMUX_REAL" -S "$1" has-session 2>/dev/null && echo up || echo none; }
tcx_run() {
    local rc out sid left
    printf '%s\n' "$1" > "$TCXD/j"; rm -f "$TCXD/attach"
    out=$(cd "$TCXD/w" && env -u TMUX -u TMUX_PANE -u TM_PANE -u TM_CLIENT PATH="$TCXD/bin:$PATH" \
        "$DIR/scripts/tm" "cut$1" </dev/null 2>&1 >/dev/null); rc=$?
    "$TCXD/cutarm" 0; wc -l < "$TCXD/log" | tr -d ' ' > "$TCXD/tcxn"
    sid=$("$TMUX_REAL" -L "$TCX" list-sessions -F '#{session_id} #{session_name}' 2>/dev/null |
        awk -v n="cut$1" '$2 == n { print $1 }')
    left=$("$TMUX_REAL" -L "$TCX" list-sessions -F '#{session_id}' 2>/dev/null |
        grep -cvxF -e "$tcxbase" -e "${sid:-none}")
    out=${out##*$'\n'}
    [ "$rc" != 0 ] || out=""
    printf '%s|%s|%s|%s|%s' "$rc" "${sid:-none}" \
        "$([ -n "$sid" ] && [ "$(cat "$TCXD/attach" 2>/dev/null)" = "attach-session -d -t $sid" ] &&
            echo id || cat "$TCXD/attach" 2>/dev/null)" "$left" "$out"
    # every session but base goes, a cut one of another name too
    "$TMUX_REAL" -L "$TCX" list-sessions -F '#{session_id}' 2>/dev/null | grep -vxF -- "$tcxbase" |
        while read -r s; do "$TMUX_REAL" -L "$TCX" kill-session -t "$s"; done
}
brs() { git -C "$BR" for-each-ref --format='%(refname:short)' "$@"; }
abs() { tmux -L "$SOCK3" display-message -p -t "$ap" '#{E:#{pane-border-style}}' 2>/dev/null; }
gb() { ( cd "$GB" && "$DIR/scripts/tmux-open-path" --dry-run "$GB" "$1" ); }
mkrepo() {
    cd "$1" || exit
    export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
    git init -q -b main .; : > a; git add a
    c=$(git commit-tree "$(git write-tree)" -m init); git update-ref refs/heads/main "$c"
    git symbolic-ref HEAD refs/heads/main; git reset -q --hard
}
bp_clients() { "$TMUX_REAL" -L "$INNER" list-clients 2>/dev/null | grep -c .; }
bp_no() {                     # <PATH> <tmux-branch args...> -> rc|its first line
    local p=$1 out rc
    shift
    out=$(cd "$BPF" && env PATH="$p" COCKPIT_TUI_BIN="$NOCOLD/cockpit-tui" TMUX="$SOCKPATH,0,0" \
        "$DIR/scripts/tmux-branch" "$@" </dev/null 2>&1); rc=$?
    printf '%s|%s' "$rc" "${out%%$'\n'*}"
}
echo "== tm: layout saves, the restore, the saves picker and the empty-server offer (#1691 tasks 4, 5) =="
# A stub tmux logs what tm asks of it: no server until TM_SERVER is set, then alpha, and an
# attached client when TM_ATTACHED is set. A new session logs whether CLAUDECODE reached the
# server it starts. show-options -g answers TM_OPTS once a server is up: TM_SERVER, or a new
# session logged. So does go's list-sessions read, each row with its end mark: alpha as $1, and
# each new session as $9. A stub cockpit-tui answers --version with TUI_MIN,
# or with CT_VER, and counts those calls in <log>.v (#1899). It logs its other words and whether
# COCKPIT_ACTION came, plays the restore CT_MODE names, and the saves picker CT_PICK names. It
# cancels the accounts picker. Both pickers write the COCKPIT_GLYPHS they got to CT_GLYPHS_OUT. The
# stub tmux answers @cockpit_glyphs with TM_GLYPHS, and fails show-options with TM_OPTS_FAIL.
# TM_MENU is the menu's key: bound with its note, and recorded. A new session also writes to
# <log>.env which of one Claude session's variables, and CLAUDE_CONFIG_DIR, reached it (#1791).
TMR=$(mktmpd)
cat > "$TMR/tmux" <<'STUB'
#!/usr/bin/env bash
. "$TMUX_STUB_FLAGS"
case "$1" in
  list-sessions)  case $3 in
                    *'#{pid}') { [ -n "${TM_SERVER:-}" ] || grep -q '^NEW' "$TM_LOG"; } || exit 1
                               [ -z "${TM_SERVER:-}" ] || printf '$1 alpha\0371\n'
                               awk '$1 == "NEW" { for (i = 2; i < NF; i++)
                                   if ($i == "-s") printf "$9 %s\0371\n", $(i + 1) }' "$TM_LOG" ;;
                    *)         [ -n "${TM_SERVER:-}" ] || exit 1; printf 'alpha\n' ;;
                  esac ;;
  show-option)    case $* in
                    'show-option -gqv @cockpit_glyphs') printf '%s\n' "${TM_GLYPHS:-}" ;;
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
      ok)  printf 's:0.0  restored: shell in /a\nrestored 2 of 3 panes, 0 already there or running, 1 failed\n'
           printf 'the save'"'"'s first session "g" is not there: the session to attach to is "s#1"\n'
           printf 'switch $7\n' > "$COCKPIT_ACTION"; exit 3 ;;
      none) printf 'restored 0 of 1 panes, 0 already there or running, 1 failed\n'; exit 4 ;;
      unnamed) printf 'restored 1 of 1 panes, 0 already there or running, 0 failed\n'; exit 0 ;;
      refused) printf 'cockpit-tui: layout: no save named x\n' >&2; exit 1 ;;
      name) printf 'restored 1 of 1 panes, 0 already there or running, 0 failed\n'
            printf 'switch alpha\n' > "$COCKPIT_ACTION"; exit 0 ;;
      words) printf 'restored 1 of 1 panes, 0 already there or running, 0 failed\n'
             printf 'switch $7 alpha\n' > "$COCKPIT_ACTION"; exit 0 ;;
      hash) printf 'restored 1 of 1 panes, 0 already there or running, 0 failed #[x]\n'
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
tmlog() { sed 's/_restore[0-9][0-9]*/_restore#/' "$TMR/log"; }
# Bare tm -r is the saves picker, which needs a terminal; an empty save or two are still refused.
out=$(tmr -r); rc=$?
is "bare tm -r without a terminal says the saves picker needs one, and names the way without" \
   "1|cockpit: tm -r with no save opens the saves picker, which needs a terminal · tm -r latest, or a save from tm --saves|" \
   "$rc|$out|$(cat "$TMR/log")"
out=$(tmr -r ''); rc=$?
is "tm -r with an empty save is refused" \
   "1|cockpit: tm -r takes one save: latest, or a name from tm --saves|" "$rc|$out|$(cat "$TMR/log")"
out=$(tmr -r a b); rc=$?
is "and so is tm -r with two" \
   "1|cockpit: tm -r takes one save: latest, or a name from tm --saves|" "$rc|$out|$(cat "$TMR/log")"
# In a popup every refusal waits for a key: the popup closes as tm exits, and takes the line.
out=$(TM_POPUP=1 tmr -r a b); rc=$?
is "in a popup a refusal waits for a key before tm exits" \
   "1|cockpit: tm -r takes one save: latest, or a name from tm --saves

[any key]" "$rc|$out"
out=$(tmr --saves)
is "tm --saves is the binary's list" \
   "1795951160000-manual.json	manual	2h	2 sessions, 5 windows, 9 panes (3 claude, 1 ssh)|TUI layout list action=" \
   "$out|$(cat "$TMR/log")"
tmr --save >/dev/null
is "tm --save is the binary's save" "TUI layout save action=" "$(cat "$TMR/log")"
tmr -r --dry-run latest >/dev/null
is "tm -r --dry-run is the binary's plan" "TUI layout plan latest action=" "$(cat "$TMR/log")"
# A board older than TUI_MIN runs no verb, whatever verbs it has (#1899): tm checks it once,
# and refuses with lib/tui.sh's stale line.
tm_stale=$(. "$DIR/scripts/lib/tui.sh" && tui_refusal 2 && printf '%s' "$REPLY")
for tm_args in '-r latest' '-r --dry-run latest' --save --saves --accounts; do
    read -ra tm_a <<<"$tm_args"
    out=$(CT_VER=0.8.1 tmr "${tm_a[@]}"); rc=$?
    is "a cockpit-tui below TUI_MIN: tm $tm_args refuses with the stale line and runs no verb" \
       "1|✕ $tm_stale|" "$rc|$out|$(cat "$TMR/log")"
done
unset tm_args tm_a
# @cockpit_glyphs reaches the accounts picker as COCKPIT_GLYPHS, one word with its spaces, as it
# does the saves picker (#293). Run from $TMR, so a split word could write nowhere else.
rm -f "$TMR/glyphs"; TM_GLYPHS=ascii CT_GLYPHS_OUT="$TMR/glyphs" tmr --accounts >/dev/null
is "@cockpit_glyphs ascii reaches the accounts picker as COCKPIT_GLYPHS" "ascii" \
   "$(cat "$TMR/glyphs" 2>/dev/null)"
rm -f "$TMR/glyphs"; CT_GLYPHS_OUT="$TMR/glyphs" tmr --accounts >/dev/null
is "and with the option unset, the accounts picker gets no COCKPIT_GLYPHS" "unset" \
   "$(cat "$TMR/glyphs" 2>/dev/null)"
rm -f "$TMR/glyphs"
(cd "$TMR" && TM_GLYPHS="ascii touch $TMR/ran" CT_GLYPHS_OUT="$TMR/glyphs" \
    tmr --accounts >/dev/null)
is "a glyphs value with spaces reaches the accounts picker as one word" "ascii touch $TMR/ran" \
   "$(cat "$TMR/glyphs" 2>/dev/null)"
rm -f "$TMR/glyphs"

# With no server: a placeholder starts one, without CLAUDECODE, as every pane the restore makes
# takes the server's environment, and goes before the attach. The client shows the counts line,
# not the report's last line.
out=$(tmr -r latest); rc=$?
is "tm -r with no server: placeholder, restore, placeholder gone, attach with the counts line" \
   "NEW new-session -d -s _restore# claudecode=unset
TUI layout restore latest action=set
SET set-option -g @cockpit_restore_decided 1
KILL =_restore#
SET set-option -g @cockpit_attach_line restored 2 of 3 panes, 0 already there or running, 1 failed
ATTACH attach-session -d -t \$7 ; display-message -d 0 #{@cockpit_attach_line} ; set-option -gu @cockpit_attach_line" \
   "$(tmlog)"
case "$out" in
    *'s:0.0  restored: shell in /a'*'the session to attach to is "s#1"'*) ok "and the report is printed first" ;;
    *) bad "and the report is printed first" "the report" "$out" ;;
esac
# #1791: tm run from a Claude Code shell, with what Claude Code sets in that session's
# subprocesses. tmenv: how many new sessions, then which listed variables reached the last one.
tm_cc() {
    export CLAUDECODE=1 CLAUDE_CODE_CHILD_SESSION=1 CLAUDE_CODE_MESSAGING_SOCKET=/s \
        CLAUDE_CODE_MESSAGING_TOKEN=t CLAUDE_CODE_SESSION_ID=i CLAUDE_PID=1 CLAUDE_EFFORT=high
}
tmenv() {
    printf '%s|%s' "$(grep -c '^NEW' "$TMR/log")" "$(paste -sd' ' "$TMR/log.env" 2>/dev/null)"
}
rm -f "$TMR/log.env"; (tm_cc; tmr -r latest >/dev/null)
is "#1791: the restore's placeholder starts the server with none of a Claude session's variables" \
   "1|" "$(tmenv)"
out=$(TM_SERVER=1 tmr -r latest)
is "tm -r into a running server starts no placeholder" \
   "TUI layout restore latest action=set
SET set-option -g @cockpit_restore_decided 1
SET set-option -g @cockpit_attach_line restored 2 of 3 panes, 0 already there or running, 1 failed
ATTACH attach-session -d -t \$7 ; display-message -d 0 #{@cockpit_attach_line} ; set-option -gu @cockpit_attach_line" \
   "$(cat "$TMR/log")"
# The menu's l row is the saves picker. The key is the one bound as the menu, not a default:
# with none bound (off) the line ends at its counts, as the rows above do.
TM_SERVER=1 TM_MENU=n tmr -r latest >/dev/null
is "with a menu key bound, the line names it and the menu's l" \
   "SET set-option -g @cockpit_attach_line restored 2 of 3 panes, 0 already there or running, 1 failed · prefix n l" \
   "$(grep '^SET .*@cockpit_attach_line' "$TMR/log")"
: > "$TMR/log"
env -u TMUX_PANE TMUX="$TMR/sock,1,3" TM_SERVER=1 TM_ATTACHED=1 HOME="$TMR" PATH="$TMR:/usr/bin:/bin" \
    COCKPIT_TUI_BIN="$TMR/ct" TM_LOG="$TMR/log" "$DIR/scripts/tm" -r latest </dev/null >/dev/null 2>&1
is "inside tmux the client switches, with the same line" \
   "ATTACH switch-client -t \$7 ; display-message -d 0 #{@cockpit_attach_line} ; set-option -gu @cockpit_attach_line" \
   "$(grep '^ATTACH' "$TMR/log")"
out=$(CT_MODE=none tmr -r latest); rc=$?
is "a restore that named no session says so, exits its code and attaches nothing" \
   "4|✕ the restore named no session of the save to attach to|SET set-option -g @cockpit_restore_decided 1
KILL =_restore#" \
   "$rc|$(printf '%s\n' "$out" | grep -v '^restored')|$(grep -v '^NEW\|^TUI' "$TMR/log" | sed 's/_restore[0-9][0-9]*/_restore#/')"
out=$(CT_MODE=unnamed TM_SERVER=1 tmr -r latest); rc=$?
is "with every pane restored but no session named, tm still exits 1" \
   "1|✕ the restore named no session of the save to attach to" \
   "$rc|$(printf '%s\n' "$out" | grep -v '^restored')"
out=$(CT_MODE=refused tmr -r x); rc=$?
is "a refused restore exits 1 with the binary's line, the placeholder gone, no attach" \
   "1|cockpit-tui: layout: no save named x|KILL =_restore#" \
   "$rc|$out|$(grep -v '^NEW\|^TUI' "$TMR/log" | sed 's/_restore[0-9][0-9]*/_restore#/')"
out=$(CT_MODE=name TM_SERVER=1 tmr -r latest); rc=$?
is "a session named, not an id, is refused" \
   "1|cockpit: the restore named 'alpha', which is not a session id|" \
   "$rc|$(printf '%s\n' "$out" | grep -v '^restored')|$(grep '^ATTACH' "$TMR/log")"
out=$(CT_MODE=words TM_SERVER=1 tmr -r latest); rc=$?
is "an action line of more words is refused" \
   "1|cockpit: the restore wrote an action line tm cannot read|" \
   "$rc|$(printf '%s\n' "$out" | grep -v '^restored')|$(grep '^ATTACH' "$TMR/log")"
# The line waits in an option for a fixed format to show, each # doubled as dmsg sends it, so
# the draw shows it as written.
CT_MODE=hash TM_SERVER=1 tmr -r latest >/dev/null
is "a # in the line after attach is doubled, as dmsg sends it" \
   "SET set-option -g @cockpit_attach_line restored 1 of 1 panes, 0 already there or running, 0 failed ##[x]" \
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
       "SET set-option -g @cockpit_attach_line restored 0 of 2 panes, 1 already there or running, 1 failed" \
       "$(grep '^SET .*@cockpit_attach_line' "$TMR/log")"
    "$TMUX_REAL" -L "$TMN" kill-server >/dev/null 2>&1
fi
# tmux-resurrect and tmux-continuum on the server. With continuum's restore on, it restores
# resurrect's save as a server starts, and this restore then finds those windows already there.
# With resurrect alone, its own restore would make them again. tm says which before it restores,
# and reads the server it starts itself once that is up: that start is when continuum restores.
# Both end with the doctor's advice, to drop the two plugins (#1691).
rs_cont="cockpit: @continuum-restore is on: continuum restores tmux-resurrect's save as a server starts, and this restore then finds those windows already there · remove the tmux-resurrect and tmux-continuum @plugin lines and their options from tmux.conf: cockpit saves and restores the layout itself"
rs_res="cockpit: tmux-resurrect is loaded: its own restore would make these windows a second time · remove the tmux-resurrect and tmux-continuum @plugin lines and their options from tmux.conf: cockpit saves and restores the layout itself"
out=$(TM_OPTS='@continuum-restore on\n@resurrect-dir "~/r"\n@other x\n' TM_SERVER=1 tmr -r latest)
case "$out" in
    *"$rs_cont"*'s:0.0  restored'*) ok "continuum's restore on: tm -r says so first, and to drop both plugins" ;;
    *) bad "continuum's restore on: tm -r says so first, and to drop both plugins" "the warning" "$out" ;;
esac
out=$(TM_OPTS='@continuum-restore on\n@resurrect-dir "~/r"\n' tmr -r latest)
case "$out" in
    *"$rs_cont"*'s:0.0  restored'*) ok "and on the server tm starts itself, once it is up" ;;
    *) bad "and on the server tm starts itself, once it is up" "the warning" "$out" ;;
esac
out=$(TM_OPTS='@continuum-restore off\n@resurrect-save-script-path /r/save.sh\n@resurrect-dir /r\n' \
      TM_SERVER=1 tmr -r latest)
case "$out" in
    *continuum\ restores*) bad "tmux-resurrect alone: its own restore is named, not continuum's" "the resurrect line" "$out" ;;
    *"$rs_res"*'s:0.0  restored'*) ok "tmux-resurrect alone: its own restore is named, not continuum's" ;;
    *) bad "tmux-resurrect alone: its own restore is named, not continuum's" "the resurrect line" "$out" ;;
esac
out=$(TM_OPTS='@continuum-restore off\n@other x\n' TM_SERVER=1 tmr -r latest)
case "$out" in
    *tmux-resurrect*) bad "with neither, no warning" "none" "$out" ;;
    *) ok "with neither, no warning" ;;
esac
unset rs_cont rs_res
# In a popup a refused restore waits for a key: the popup closes as tm exits, and takes the
# binary's line with it. At a terminal it does not wait.
out=$(TM_POPUP=1 CT_MODE=refused TM_SERVER=1 tmr -r x); rc=$?
is "in a popup a refused restore keeps the binary's line until a key" \
   "1|cockpit-tui: layout: no save named x

[any key]" "$rc|$out"
out=$(CT_MODE=refused TM_SERVER=1 tmr -r x)
is "and at a terminal it waits for none" "cockpit-tui: layout: no save named x" "$out"
# tmux skips the rest of a chain whose attach fails, the option's unset with it.
TM_ATTACH_FAILS=1 TM_SERVER=1 tmr -r latest >/dev/null; rc=$?
is "an attach that fails leaves no line waiting in the option, and exits non-zero" \
   "1|SET set-option -g @cockpit_attach_line restored 2 of 3 panes, 0 already there or running, 1 failed
SET set-option -gu @cockpit_attach_line" "$rc|$(grep '^SET .*@cockpit_attach_line' "$TMR/log")"
out=$(CT_MODE=term tmr -r latest); rc=$?
# tm cleans up, then dies by the TERM, as by any of the three signals: 143 (#2208).
is "tm ended during the restore still removes the placeholder" \
   "143|NEW new-session -d -s _restore# claudecode=unset
TUI layout restore latest action=set
KILL =_restore#" "$rc|$(tmlog)"
# An INT to tm alone while the binary runs, which then exits 0 and so did not die by it: bash runs
# a trap set on SIGINT once the foreground command ends, however it ends (the manual's Signals
# section), so tm ends 130 with the placeholder gone. With INT out of its trap, bash drops the
# signal and tm goes on to exit 1. A binary that died by SIGINT would end tm either way.
tm_int="an INT to tm during the restore ends it by its trap, though the binary exits 0"
if sig_dfl INT; then
    out=$(CT_MODE=int tmr -r latest); rc=$?
    is "$tm_int" \
       "130|NEW new-session -d -s _restore# claudecode=unset
TUI layout restore latest action=set
KILL =_restore#" "$rc|$(tmlog)"
else skip_ "$tm_int (env cannot reset SIGINT)"; fi
unset tm_int

# The offer: only to a person at a terminal, by the save's name; ↵ restores it, n goes on to
# the name prompt. Without a terminal there is no offer, and a name piped in still names it.
: > "$TMR/log"
feed 'piped'$'\n' env -u TMUX -u TMUX_PANE HOME="$TMR" PATH="$TMR:/usr/bin:/bin" \
    COCKPIT_TUI_BIN="$TMR/ct" TM_LOG="$TMR/log" "$DIR/scripts/tm" >/dev/null 2>&1
is "without a terminal there is no offer, and the piped name makes the session" \
   "NEW new-session -d -s piped -c $PWD claudecode=unset" "$(sed -n 1p "$TMR/log")"
# No decision was made, so the first client is still told of a save from before the start.
is "and nothing marks the restore decided" "" "$(grep '@cockpit_restore_decided' "$TMR/log")"
# #1791: the server a new session starts takes none of one Claude session's variables, and a
# variable of the user's still reaches it.
tm_piped() {  # tm_piped [VAR=VALUE...] -- a name piped in, no terminal, a fresh log
    : > "$TMR/log"; rm -f "$TMR/log.env"
    feed 'piped'$'\n' env -u TMUX -u TMUX_PANE HOME="$TMR" PATH="$TMR:/usr/bin:/bin" \
        COCKPIT_TUI_BIN="$TMR/ct" TM_LOG="$TMR/log" "$@" "$DIR/scripts/tm" >/dev/null 2>&1
}
(tm_cc; tm_piped)
is "#1791: a new session starts the server with none of one Claude session's variables" "1|" \
   "$(tmenv)"
tm_piped CLAUDE_CONFIG_DIR=/cfg
is "#1791: and the user's CLAUDE_CONFIG_DIR still reaches it" "1|CLAUDE_CONFIG_DIR" "$(tmenv)"
# Two saves under the XDG state folder <state> (#1691 task 6): 1795950000000-manual.json, 3
# panes in 2 windows, and a newer exit save, 1795950900000-exit.json, with 1, as a session
# that closed pane by pane leaves. A top-level function: the pre-start block reads it too.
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
    tmo() {  # tmo ANSWERS -- plain tm at a terminal, the answers typed
        : > "$TMR/log"
        local a; printf -v a '%b' "$1"
        feed "$a" env -u TMUX -u TMUX_PANE HOME="$TMR" PATH="$TMR:/usr/bin:/bin" \
            COCKPIT_TUI_BIN="$TMR/ct" TM_LOG="$TMR/log" SHELL=/bin/sh \
            script -qec "$DIR/scripts/tm" /dev/null 2>&1
    }
    out=$(tmo '\n')
    case "$out" in
        *'Restore 1795951160000-manual.json (2h ago: 2 sessions, 5 windows, 9 panes (3 claude, 1 ssh)) [Y/n]'*)
            ok "with no session, tm offers the save layout pinned names, by name" ;;
        *) bad "with no session, tm offers the save layout pinned names, by name" "the offer" "$out" ;;
    esac
    is "and ↵ restores it" "TUI layout pinned action=
TUI layout restore 1795951160000-manual.json action=set" "$(grep '^TUI layout' "$TMR/log")"
    tmo 'n\nfresh\n' >/dev/null
    is "n goes on to the name prompt" "NEW new-session -d -s fresh -c $PWD claudecode=unset" \
       "$(grep '^NEW' "$TMR/log")"
    is "and restores nothing" "" "$(grep '^TUI layout restore' "$TMR/log")"
    # The answer was the decision: the client tm attaches is not told of the save again.
    is "and the server it starts has the restore decided, before the attach" \
       "SET set-option -g @cockpit_restore_decided 1
ATTACH" "$(grep -o '^SET set-option -g @cockpit_restore_decided 1$\|^ATTACH' "$TMR/log")"
    rm -f "$TMR/log.env"; (tm_cc; tmo 'n\nfresh\n' >/dev/null)
    is "#1791: a new session made at a terminal starts the server with none of them either" "1|" \
       "$(tmenv)"
    out=$(CT_NOSAVES=1 tmo '\n')
    case "$out" in
        *Restore*) bad "with no save there is no offer" "the name prompt" "$out" ;;
        *'No tmux sessions running.'*) ok "with no save there is no offer" ;;
        *) bad "with no save there is no offer" "the name prompt" "$out" ;;
    esac
    # An answer that is not a save line is refused as a refused pinned is: why on stderr, no
    # offer, and on to the name prompt (#1827).
    tm_row="a layout pinned answer that is not a save line: tm says so and offers nothing"
    out=$(CT_PIN='cockpit-tui 99.0.0' tmo 'fresh\n' | tr -d '\r')
    case "$out" in
        *Restore*) bad "$tm_row" "no offer" "$out" ;;
        *"cockpit: cockpit-tui layout pinned's answer is not a save line: cockpit-tui 99.0.0"*)
            ok "$tm_row" ;;
        *) bad "$tm_row" "why" "$out" ;;
    esac
    unset tm_row
    is "...and goes on to the name prompt" \
       "NEW new-session -d -s fresh -c $PWD claudecode=unset" \
       "$(grep '^NEW' "$TMR/log")"
    # A layout pinned that gives no answer, as on a slow or stuck drive under the state folder
    # (#2688): the offer asks it within TUI_LOCK_BOUND, says so, offers nothing and goes on to the
    # name prompt. The silence is no answer to the offer, so the server tm starts stays undecided.
    tm_pinl="cockpit: no answer from the saves folder in 4 s, so no restore is offered. Once it answers: tm -r"
    tm_pint=$(date +%s%N)
    out=$(CT_PIN_HANG=1 tmo 'fresh\n' | tr -d '\r')
    tm_pinms=$(( ($(date +%s%N) - tm_pint) / 1000000 ))
    tm_pinf=fast; [ "$tm_pinms" -lt 8000 ] || tm_pinf="$tm_pinms ms"
    case $out in
        *"$tm_pinl"*'No tmux sessions running.'*'New session name'*) tm_pins=said ;;
        *) tm_pins=$out ;;
    esac
    is "a layout pinned that does not answer within its bound: tm says so, offers nothing and asks for a name" \
       "said|0|fast|NEW new-session -d -s fresh -c $PWD claudecode=unset" \
       "$tm_pins|$(grep -c Restore <<< "$out")|$tm_pinf|$(grep '^NEW' "$TMR/log")"
    is "and the server tm then starts is not marked decided" "" \
       "$(grep '@cockpit_restore_decided' "$TMR/log")"
    unset tm_pinl tm_pint tm_pinms tm_pinf tm_pins
    # A board older than TUI_MIN gets no offer and no line (#1899). The offer is a passive path,
    # as the first-start line is: the owner ruled on #1785 that an old cockpit-tui shows no line
    # there, and tm -r refuses with the stale line when it is used. So tm says what it says with
    # no save at all, and runs no layout verb.
    tmo_none=$(CT_NOSAVES=1 tmo '\n' | tr -d '\r')
    out=$(CT_VER=0.8.1 tmo '\n' | tr -d '\r')
    is "a cockpit-tui below TUI_MIN: no offer, no line, no layout verb run" \
       "$tmo_none|" "$out|$(grep '^TUI layout' "$TMR/log")"
    unset tmo_none
    # The sessions picker is refused too, before it opens (#1899).
    out=$(TM_SERVER=1 CT_VER=0.8.1 tmo '' | tr -d '\r')
    is "a cockpit-tui below TUI_MIN: plain tm refuses the sessions picker with the stale line" \
       "✕ $tm_stale|" "$out|$(cat "$TMR/log")"
    # A board that does not run is refused too, with the line that names the fix: an executable
    # whose --version prints nothing, as a build for another machine (#1899).
    printf '#!/bin/sh\nexit 126\n' > "$TMR/norun"; chmod +x "$TMR/norun"
    : > "$TMR/log"
    out=$(env -u TMUX -u TMUX_PANE HOME="$TMR" PATH="$TMR:/usr/bin:/bin" TM_SERVER=1 \
        COCKPIT_TUI_BIN="$TMR/norun" TM_LOG="$TMR/log" SHELL=/bin/sh \
        script -qec "$DIR/scripts/tm" /dev/null </dev/null 2>&1 | tr -d '\r')
    # The line names lib/tui.sh's one fix (#1739).
    tm_fix='run make tui, or scripts/tui-fetch (prefix U does it only with @cockpit_tui_fetch on)'
    is "a cockpit-tui that does not run: plain tm refuses the sessions picker, naming the fix" \
       "cockpit: the sessions picker: no cockpit-tui runs at $TMR/norun: $tm_fix|" \
       "$out|$(cat "$TMR/log")"
    # #2152: one that does not answer --version within TUI_BOUND is refused with the line that
    # says so, once the bound ends the wait.
    printf '#!/bin/sh\nexec sleep 15\n' > "$TMR/hang"; chmod +x "$TMR/hang"
    : > "$TMR/log"
    out=$(env -u TMUX -u TMUX_PANE HOME="$TMR" PATH="$TMR:/usr/bin:/bin" TM_SERVER=1 \
        COCKPIT_TUI_BOUND=2 COCKPIT_TUI_BIN="$TMR/hang" TM_LOG="$TMR/log" SHELL=/bin/sh \
        script -qec "$DIR/scripts/tm" /dev/null </dev/null 2>&1 | tr -d '\r')
    tm_h="cockpit-tui at $TMR/hang did not answer --version within 2 s"
    is "a cockpit-tui silent on --version for 2 s: plain tm refuses the sessions picker (#2152)" \
       "cockpit: the sessions picker: $tm_h: $tm_fix|" "$out|$(cat "$TMR/log")"
    unset tm_h
    # A copy without lib/tui.sh: tm says it could not load it, as for its other libs, before a
    # line that reads TUI_FIX could run with it unset (#1739).
    mkdir -p "$TMR/cp"; cp -R "$DIR/scripts" "$TMR/cp/"; rm "$TMR/cp/scripts/lib/tui.sh"
    : > "$TMR/log"
    out=$(env -u TMUX -u TMUX_PANE HOME="$TMR" PATH="$TMR:/usr/bin:/bin" TM_SERVER=1 \
        COCKPIT_TUI_BIN="$TMR/norun" TM_LOG="$TMR/log" SHELL=/bin/sh \
        script -qec "$(tq "$TMR/cp/scripts/tm")" /dev/null </dev/null 2>&1 | tr -d '\r')
    is "tm in a copy without lib/tui.sh says it could not load it, and reads no unset variable" \
       "1|0" "$(grep -c 'cockpit: tm could not load lib/tui.sh' <<< "$out")|$(
           grep -c 'unbound variable' <<< "$out")"
    unset tm_fix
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
            *'Restore 1795950000000-manual.json ('*' ago: 1 sessions, 2 windows, 3 panes (0 claude, 0 ssh)) [Y/n]'*)
                ok "with no server, tm's offer passes over a newer exit save that lost panes to the full save" ;;
            *) bad "with no server, tm's offer passes over a newer exit save that lost panes to the full save" \
                   "Restore 1795950000000-manual.json" "$out" ;;
        esac
        # A server that `exit-empty off` keeps up once its last session closed has no session,
        # and its own saves hold the layout that closed: the offer counts every save, as with
        # no server, and names the save this server made.
        TMY="cockpit-tmy-$$"; SOCKS="$SOCKS $TMY"
        fresh_server -L "$TMY" -f /dev/null -- -d -s x -x 80 -y 24 -c "$TMR" 'exec sleep 300'
        "$TMUX_REAL" -L "$TMY" set-option -s exit-empty off ';' kill-session -t x
        tmy_save="$("$TMUX_REAL" -L "$TMY" display-message -p '#{start_time}')000-event.json"
        printf '%s\n' '{"schema_version":4,"sessions":[{"name":"s","windows":[
{"index":0,"name":"w","auto_name":true,"layout":"","panes":[{"index":0,"cwd":null,"role":"","run":null},
{"index":1,"cwd":null,"role":"","run":null}]}]}]}' > "$TMR/xstate/tmux-cockpit/layouts/$tmy_save"
        out=$(feed 'n'$'\n' env -u TMUX -u TMUX_PANE HOME="$TMR" PATH="$TMR:/usr/bin:/bin" \
            COCKPIT_TUI_BIN="$DIR/bin/cockpit-tui" COCKPIT_TMUX="$TMUX_REAL -L $TMY" \
            XDG_STATE_HOME="$TMR/xstate" TM_LOG="$TMR/log" SHELL=/bin/sh \
            script -qec "$DIR/scripts/tm" /dev/null 2>&1)
        case "$out" in
            *"Restore $tmy_save ("*' ago: 1 sessions, 1 windows, 2 panes (0 claude, 0 ssh)) [Y/n]'*)
                ok "on a server with no session, tm's offer counts every save and names the one that server made" ;;
            *) bad "on a server with no session, tm's offer counts every save and names the one that server made" \
                   "Restore $tmy_save" "$out" ;;
        esac
        # The plan there (#1893): with no session the server has no pane and runs nothing, so
        # layout plan, and tm -r --dry-run, which runs it, plan against none, though list-panes -a
        # refuses there ("no current target"). Every saved pane is one a restore makes.
        tmy_plan="${tmy_save%-event.json}-manual.json"
        printf '%s\n' '{"schema_version":4,"sessions":[{"name":"s","windows":[
{"index":0,"name":"w","auto_name":true,"layout":"",
"panes":[{"index":0,"cwd":"/","role":"","run":null}]}]}]}' \
            > "$TMR/xstate/tmux-cockpit/layouts/$tmy_plan"
        tmy_want='s:0.0  restore: shell in /
restore 1 of 1 panes, 0 already there or running, 0 fail'
        out=$(env -u TMUX -u TMUX_PANE HOME="$TMR" XDG_STATE_HOME="$TMR/xstate" \
            COCKPIT_TMUX="$TMUX_REAL -L $TMY" "$DIR/bin/cockpit-tui" layout plan "$tmy_plan" 2>&1)
        is "on a server with no session, layout plan plans against none" "0|$tmy_want" "$?|$out"
        out=$(env -u TMUX -u TMUX_PANE HOME="$TMR" PATH="$TMR:/usr/bin:/bin" \
            COCKPIT_TUI_BIN="$DIR/bin/cockpit-tui" COCKPIT_TMUX="$TMUX_REAL -L $TMY" \
            XDG_STATE_HOME="$TMR/xstate" TM_LOG="$TMR/log" \
            "$DIR/scripts/tm" -r --dry-run "$tmy_plan" 2>&1)
        is "and so does tm -r --dry-run" "0|$tmy_want" "$?|$out"
        # layout restore there takes the plan's rule (#1957): it makes every saved pane, where it
        # refused with "tmux is not reachable". The report's first line and its count line; the
        # save's empty layout adds notes of its own between them. The one session there
        # afterwards, s, is one only new-session makes: a server with no session has no window
        # to add one to.
        out=$(env -u TMUX -u TMUX_PANE -u COCKPIT_READONLY HOME="$TMR" \
            XDG_STATE_HOME="$TMR/xstate" COCKPIT_TMUX="$TMUX_REAL -L $TMY" \
            "$DIR/bin/cockpit-tui" layout restore "$tmy_plan" 2>/dev/null); tmy_rc=$?
        tmy_live=$("$TMUX_REAL" -L "$TMY" list-sessions -F '#{session_name}' 2>&1)
        tmy_done='restored 1 of 1 panes, 0 already there or running, 0 failed'
        is "on a server with no session, layout restore makes every saved pane, from new-session" \
            "0|s:0.0  restored: shell in /|$tmy_done|s" \
            "$tmy_rc|${out%%$'\n'*}|${out##*$'\n'}|$tmy_live"
        # #2406: a Claude pane saved with no start folder resumes in the first cwd its transcript
        # names, found by its id under its account, here Claude Code's default in HOME. The pane's
        # own folder is /, and so is the transcript's later cwd. The stub claude logs its folder
        # and words, then marks its pane with the id, as the SessionStart hook does, so the
        # restore sees it run. The server now has a session, whose live read needs the agent
        # list cockpit.tmux would set.
        tmy_sid=0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c
        tmy_resume="${tmy_save%000-event.json}001-manual.json"
        tmy_tx="$TMR/.claude/projects/${TMR//[!A-Za-z0-9-]/-}-started"
        mkdir -p "$TMR/started" "$tmy_tx"
        printf '%s\n' '{"type":"summary"}' "{\"type\":\"user\",\"cwd\":\"$TMR/started\"}" \
            '{"type":"user","cwd":"/"}' > "$tmy_tx/$tmy_sid.jsonl"
        printf '%s\n' '#!/bin/sh' 'printf "[%s][%s][%s]\n" "$PWD" "$1" "$2" > "$TMYOUT"' \
            '"$TMYTMUX" set-option -p -t "$TMUX_PANE" @cockpit_session "$2"' \
            'exec tail --pid="$TMYPID" -f "$SUITE_IDLE"' > "$TMR/zzclaude"
        chmod +x "$TMR/zzclaude"
        "$TMUX_REAL" -L "$TMY" set-environment -g TMYOUT "$TMR/resumed" \; \
            set-environment -g TMYTMUX "$TMUX_REAL" \; set-environment -g TMYPID "$$" \; \
            set-environment -g SUITE_IDLE "$SUITE_IDLE" \; \
            set -g @cockpit_agents_glob '|claude|' >/dev/null 2>&1
        printf '%s\n' '{"schema_version":4,"sessions":[{"name":"c","windows":[
{"index":0,"name":"w","auto_name":true,"layout":"","panes":[{"index":0,"cwd":"/","role":"",
"run":{"claude":{"session":"'"$tmy_sid"'","config":"","dir":null,"args":[],"args_fault":null,"left_out":[]}}}]}]}]}' \
            > "$TMR/xstate/tmux-cockpit/layouts/$tmy_resume"
        out=$(env -u TMUX -u TMUX_PANE -u COCKPIT_READONLY HOME="$TMR" \
            XDG_STATE_HOME="$TMR/xstate" COCKPIT_TMUX="$TMUX_REAL -L $TMY" \
            COCKPIT_CLAUDE="$TMR/zzclaude" "$DIR/bin/cockpit-tui" layout restore "$tmy_resume" 2>/dev/null)
        tmy_rc=$?
        is "a Claude pane saved with no start folder resumes in the folder its transcript names (#2406)" \
            "0|c:0.0  restored: claude 0b5e7c1a (main) in $TMR/started, folder from its transcript|[$TMR/started][--resume][$tmy_sid]" \
            "$tmy_rc|${out%%$'\n'*}|$(cat "$TMR/resumed" 2>/dev/null)"
        # #2406: a window of many panes is restored whole. Each split halves the pane made last,
        # so with no tiled layout after each split a window of 12 panes runs out of room (tmux's
        # "no space for new pane"). The save is written from a real window: session r, 209x50, whose
        # second window, 160x45, holds 12 panes. The restore runs on a server started again with
        # no client, whose one live window x:0 has window-size smallest of its own, under a global
        # largest. Then that window has its 12 panes and the saved layout's size, and no
        # window-size option of its own: select-layout of a saved layout sizes the window and pins
        # nothing. x:0's option and the global one are as they were.
        TMZ="cockpit-tmz-$$" TMW="cockpit-tmw-$$"; SOCKS="$SOCKS $TMZ $TMW"
        fresh_server -L "$TMZ" -f /dev/null -- -d -s r -x 209 -y 50 -c "$TMR" 'exec sleep 300'
        "$TMUX_REAL" -L "$TMZ" new-window -d -t r:1 -c "$TMR" 'exec sleep 300' \; \
            resize-window -t r:1 -x 160 -y 45 >/dev/null 2>&1
        for _ in 1 2 3 4 5 6 7 8 9 10 11; do
            "$TMUX_REAL" -L "$TMZ" split-window -d -t r:1 -c "$TMR" 'exec sleep 300' \; \
                select-layout -t r:1 tiled >/dev/null 2>&1
        done
        tmz_n=$("$TMUX_REAL" -L "$TMZ" list-panes -t r:1 -F '#{pane_id}' 2>&1 | grep -c '^%')
        tmz_size=$("$TMUX_REAL" -L "$TMZ" display-message -p -t r:1 '#{window_width}x#{window_height}')
        tmz_l0=$("$TMUX_REAL" -L "$TMZ" display-message -p -t r:0 '#{window_layout}' | sed 's/[\\"]/\\&/g')
        tmz_l1=$("$TMUX_REAL" -L "$TMZ" display-message -p -t r:1 '#{window_layout}' | sed 's/[\\"]/\\&/g')
        "$TMUX_REAL" -L "$TMZ" kill-server >/dev/null 2>&1
        tmz_pane() { printf '{"index":%s,"cwd":"%s","role":"","run":null}' "$1" "$TMR"; }
        tmz_ps=$(tmz_pane 0)
        for tmz_i in 1 2 3 4 5 6 7 8 9 10 11; do tmz_ps="$tmz_ps,$(tmz_pane "$tmz_i")"; done
        (umask 077; mkdir -p "$TMR/zstate/tmux-cockpit/layouts" &&
         printf '{"schema_version":4,"sessions":[{"name":"r","windows":[%s,%s]}]}\n' \
             "{\"index\":0,\"name\":\"w\",\"auto_name\":true,\"layout\":\"$tmz_l0\",\"panes\":[$(tmz_pane 0)]}" \
             "{\"index\":1,\"name\":\"w\",\"auto_name\":true,\"layout\":\"$tmz_l1\",\"panes\":[$tmz_ps]}" \
             > "$TMR/zstate/tmux-cockpit/layouts/1795951170000-manual.json")
        fresh_server -L "$TMW" -f /dev/null -- -d -s x -x 80 -y 24 -c "$TMR" 'exec sleep 300'
        "$TMUX_REAL" -L "$TMW" set-option -g default-shell /bin/sh \; set-option -g window-size largest \; \
            set-option -w -t x:0 window-size smallest \; set-option -g @cockpit_agents_glob '|claude|' \
            >/dev/null 2>&1
        out=$(env -u TMUX -u TMUX_PANE -u COCKPIT_READONLY HOME="$TMR" XDG_STATE_HOME="$TMR/zstate" \
            COCKPIT_TMUX="$TMUX_REAL -L $TMW" "$DIR/bin/cockpit-tui" layout restore \
            1795951170000-manual.json 2>/dev/null); tmz_rc=$?
        tmz_got=$("$TMUX_REAL" -L "$TMW" list-panes -t =r:1 -F '#{pane_id}' 2>&1 | grep -c '^%')
        tmz_ws=$("$TMUX_REAL" -L "$TMW" show-options -wv -t =r:1 window-size 2>&1)
        tmz_wh=$("$TMUX_REAL" -L "$TMW" display-message -p -t =r:1 '#{window_width}x#{window_height}' 2>&1)
        tmz_xs=$("$TMUX_REAL" -L "$TMW" show-options -wv -t =x:0 window-size 2>&1)
        tmz_gs=$("$TMUX_REAL" -L "$TMW" show-options -gv window-size 2>&1)
        is "a window of 12 panes is restored whole, at its saved size, with no window-size of its own (#2406)" \
            "12|160x45|0|restored 13 of 13 panes, 0 already there or running, 0 failed|12||160x45|smallest|largest" \
            "$tmz_n|$tmz_size|$tmz_rc|${out##*$'\n'}|$tmz_got|$tmz_ws|$tmz_wh|$tmz_xs|$tmz_gs"
        "$TMUX_REAL" -L "$TMW" kill-server >/dev/null 2>&1
        unset -f tmz_pane
        unset TMZ TMW tmz_n tmz_size tmz_l0 tmz_l1 tmz_i tmz_ps tmz_rc tmz_got tmz_ws tmz_wh tmz_xs tmz_gs
        "$TMUX_REAL" -L "$TMY" kill-server >/dev/null 2>&1
        unset TMY tmy_save tmy_plan tmy_want tmy_rc tmy_live tmy_done tmy_sid tmy_resume tmy_tx
    fi
    # Bare tm -r: the saves picker, told what of tmux-resurrect's the server has. ↵ on a save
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
SET set-option -g @cockpit_attach_line restored 2 of 3 panes, 0 already there or running, 1 failed
ATTACH attach-session -d -t \$7 ; display-message -d 0 #{@cockpit_attach_line} ; set-option -gu @cockpit_attach_line" \
       "$rc|$(cat "$TMR/log")"
    # One check of the board (#1899): the picker and the restore it hands the save to share it.
    is "and tm asked the board's version once, for the picker and the restore" "1" \
       "$(grep -c . "$TMR/log.v")"
    tmrt >/dev/null
    is "with no server the picker is told nothing, and the restore starts its placeholder" \
       "TUI layouts action=set
NEW new-session -d -s _restore# claudecode=unset
TUI layout restore 1795951160000-manual.json action=set" "$(tmlog | sed -n 1,3p)"
    TM_OPTS='@continuum-restore on\n@resurrect-dir /r\n' TM_SERVER=1 tmrt >/dev/null
    is "with continuum's restore on, the picker is told so" \
       "TUI layouts --resurrect continuum action=set" "$(sed -n 1p "$TMR/log")"
    TM_OPTS='@continuum-restore off\n@resurrect-dir /r\n' TM_SERVER=1 tmrt >/dev/null
    is "with tmux-resurrect alone, the picker is told that" \
       "TUI layouts --resurrect resurrect action=set" "$(sed -n 1p "$TMR/log")"
    out=$(CT_PICK=cancel TM_SERVER=1 tmrt); rc=$?
    # 1, as the picker's own: tm exits 0 only once a restore has attached, which the board reads.
    is "a cancelled picker restores nothing and exits 1" "1|TUI layouts action=set" "$rc|$(cat "$TMR/log")"
    out=$(CT_PICK=stale TM_SERVER=1 tmrt); rc=$?
    # A board at TUI_MIN, which tui-fetch keeps: the line names make tui alone (#1987).
    tr_build=$(. "$DIR/scripts/lib/tui.sh" && printf '%s' "$TUI_BUILD_MSG")
    tr_row="a cockpit-tui at TUI_MIN without the saves picker is named stale, after its own line"
    # tmrt runs tm under script(1), which ends each line with a carriage return.
    case "$rc|${out//$'\r'/}"$'\n' in
        1\|*"unknown screen layouts"*$'\n'"✕ $tr_build"$'\n'*) ok "$tr_row" ;;
        *) bad "$tr_row" "1|... ✕ $tr_build" "$rc|$out" ;;
    esac
    unset tr_build tr_row
    out=$(CT_PICK=broken TM_SERVER=1 tmrt); rc=$?
    case "$rc|$out" in
        *older\ than*) bad "any other exit 2 is the picker's own, not a stale binary" "exited 2" "$rc|$out" ;;
        1\|*"the saves cannot be listed"*"cockpit: the saves picker exited 2 · see the lines above"*)
            ok "any other exit 2 is the picker's own, not a stale binary" ;;
        *) bad "any other exit 2 is the picker's own, not a stale binary" "exited 2" "$rc|$out" ;;
    esac
    out=$(CT_PICK=switch TM_SERVER=1 tmrt); rc=$?
    is "an action that is not a restore is refused, and nothing restored" \
       "1|cockpit: the saves picker wrote an action tm does not know: switch|TUI layouts action=set" \
       "$rc|$(printf '%s' "$out" | tr -d '\r')|$(cat "$TMR/log")"
    out=$(CT_PICK=nothing TM_SERVER=1 tmrt); rc=$?
    is "and an exit 0 with no action says so" \
       "1|cockpit: the saves picker exited 0 and wrote no action|TUI layouts action=set" \
       "$rc|$(printf '%s' "$out" | tr -d '\r')|$(cat "$TMR/log")"
    # @cockpit_glyphs reaches the picker as COCKPIT_GLYPHS, as it does the sessions picker (#293).
    TM_GLYPHS=ascii CT_GLYPHS_OUT="$TMR/glyphs" TM_SERVER=1 tmrt >/dev/null
    is "@cockpit_glyphs ascii reaches the saves picker as COCKPIT_GLYPHS" "ascii" "$(cat "$TMR/glyphs" 2>/dev/null)"
    CT_GLYPHS_OUT="$TMR/glyphs" TM_SERVER=1 tmrt >/dev/null
    is "and with the option unset, COCKPIT_GLYPHS is not set" "unset" "$(cat "$TMR/glyphs" 2>/dev/null)"
    # A value with spaces stays one word: it reaches the picker whole and runs nothing, as the
    # board's does (#293). Run from $TMR, so a split word could write nowhere else.
    (cd "$TMR" && TM_GLYPHS="ascii touch $TMR/ran" CT_GLYPHS_OUT="$TMR/glyphs" TM_SERVER=1 tmrt >/dev/null)
    is "a glyphs value with spaces reaches the saves picker as one word" "ascii touch $TMR/ran" \
       "$(cat "$TMR/glyphs" 2>/dev/null)"
    [ -e "$TMR/ran" ] && bad "and the value runs nothing" "no $TMR/ran" "it exists" || ok "and the value runs nothing"
    # A board older than TUI_MIN is refused before the picker opens, with the line tm -r <save>
    # gives (#1899).
    out=$(CT_VER=0.8.1 TM_SERVER=1 tmrt); rc=$?
    is "a cockpit-tui below TUI_MIN is refused before the saves picker, with the stale line" \
       "1|✕ $tm_stale|" "$rc|$(printf '%s' "$out" | tr -d '\r')|$(cat "$TMR/log")"
    # With a server whose options cannot be read, tm says so and opens nothing: whether
    # tmux-resurrect is loaded is not known.
    out=$(TM_OPTS_FAIL=1 TM_SERVER=1 tmrt); rc=$?
    is "a server whose options cannot be read is said so, and nothing opens" \
       "1|cockpit: tm -r could not read the tmux server's options, which say whether tmux-resurrect is loaded|" \
       "$rc|$(printf '%s' "$out" | tr -d '\r')|$(cat "$TMR/log")"
else
    skip_ "tm's offer and the saves picker at a terminal (no util-linux script)"
fi
unset tm_stale
unset -f tm_cc tmenv tm_piped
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
tmux -L "$OUTER" -f /dev/null new-session -d -s o -x 100 -y 24 \
    "$TMUX_REAL -L $INNER attach -t s" >/dev/null 2>&1
until_out '?*' "$TMUX_REAL" -L "$INNER" list-clients -F '#{client_name}'
tmux -L "$INNER" refresh-client >/dev/null 2>&1
# The sleep stays: the assertion is that the #() job never ran, and an absence
# has no observable to poll. The sibling block below proves the job does fire
# inside this window when the cwd is a normal one.
sleep 1
if [ -e "$SP/OWNED" ]; then
    bad "a hostile cwd's \$(...) never runs" "no OWNED file" "OWNED file created"
else
    ok "a hostile cwd's \$(...) never runs"
fi
tmux -L "$OUTER" kill-server >/dev/null 2>&1
tmux -L "$INNER" kill-server >/dev/null 2>&1

# A normal cwd must still render, not just fail to execute. A repo, so the
# branch the hooks push renders too.
# Under the suite's private $HOME, printed ~/d552: a TMPDIR path is as long as TMPDIR, and a
# long one passed status-right-length and printed cut (#552).
D2="$HOME/d552"; D2S="~/d552"; git init -q -b main "$D2" >/dev/null 2>&1
OUTER2="cockpit-rce-outer2-$$"; INNER2="cockpit-rce-inner2-$$"
SOCKS="$SOCKS $OUTER2 $INNER2"
tmux -L "$INNER2" -f /dev/null new-session -d -s s -x 100 -y 24 -c "$D2" \
    'exec -a claude sleep 300' >/dev/null 2>&1
tmux -L "$INNER2" set -g status-interval 1 >/dev/null 2>&1
tmux -L "$INNER2" set -g @cockpit_statusbar off >/dev/null 2>&1
tmux -L "$INNER2" run-shell "$DIR/cockpit.tmux" >/dev/null 2>&1
tmux -L "$INNER2" set -g status-right \
    "#{E:@cockpit_where_path} #{E:@cockpit_where_branch}" >/dev/null 2>&1
tmux -L "$OUTER2" -f /dev/null new-session -d -s o -x 100 -y 24 \
    "$TMUX_REAL -L $INNER2 attach -t s" >/dev/null 2>&1
until_out '?*' "$TMUX_REAL" -L "$INNER2" list-clients -F '#{client_name}'
tmux -L "$INNER2" refresh-client >/dev/null 2>&1
until_cap "$OUTER2" o "*$D2S main*"
scr=$(tmux -L "$OUTER2" capture-pane -p -t o)
case "$scr" in
    *"$D2S main"*) ok "a normal cwd still renders its path and branch" ;;
    *) bad "a normal cwd still renders its path and branch" "$D2S main on the status line" "$scr" ;;
esac
tmux -L "$OUTER2" kill-server >/dev/null 2>&1
tmux -L "$INNER2" kill-server >/dev/null 2>&1
rm -rf "$D2"
fi

or_set() {                    # <dir> [NAME=value...]: bar-branch with @cockpit_dir <dir>: "stderr|label"
    local d=$1 e
    shift
    "$TMUX_REAL" -L "$OR" set-option -p -t "$ORP" @cockpit_dir "$d" >/dev/null 2>&1
    e=$(env "$@" TMUX="$SOCKDIR/$OR,0,0" "$COCKPIT_TUI_BIN" bar-branch "$ORP" 2>&1 >/dev/null)
    printf '%s|%s' "$e" "$("$TMUX_REAL" -L "$OR" show-option -pqv -t "$ORP" @cockpit_branch)"
}
rlk_op() { (cd "$RLK/u/v/w/x" && "$1" --dry-run "$RLK/o" 'see README.md ok' 2>/dev/null); }
rlk_sib() {                   # <command>... -> the sibling calls it made, one per line
    : > "$RLK/sib.log"
    (cd "$RLK/u/v/w/x" && PATH="$RLK/tb:$PATH" RLK_SIB="$RLK/sib.log" RLK_REPO="$RLK/g" \
        XDG_STATE_HOME="$RLK/st" TMUX_PANE=%1 "$@" >/dev/null 2>&1)
    cat "$RLK/sib.log"
}
rlk_count() {
    awk '{ t = $0; sub(/^[ \t]+/, "", t) }
        FNR == 1 { st = 0 }
        st == 3 { st = 0; if (t == l4) n++; next }
        st == 2 { st = (t == l3) ? 3 : 0; next }
        st == 1 { st = (t == l2) ? 2 : 0; next }
        { u = t; sub(/^local /, "", u) }
        u ~ /^[A-Za-z_][A-Za-z_0-9]*=\$\{BASH_SOURCE\[0\]\}; / {
            v = u; sub(/=.*/, "", v); s = "$" v; q = "\"" s "\""
            st = (u == v "=${BASH_SOURCE[0]}; case " s " in (*/*) ;; (*) " v "=./" s " ;; esac")
            l2 = "[ -L " q " ] && " v "=$(n=0"
            l3 = "while [ -L " q " ] && [ $((n += 1)) -le 40 ] && t=$(readlink " q "); do"
            l4 = "case $t in (/*) " v "=$t ;; (*) " v "=${" v "%/*}/$t ;; esac"
            l4 = l4 "; done; printf %s " q ")" }
        END { print n + 0 }' "$@"
}
rlk_root() {                  # <link> <args>... -> "<exit> <last line of stdout>"
    local o rc
    o=$(cd "$RLK/u/v/w/x" &&
        env -u XDG_CONFIG_HOME HOME="$RLK/h" XDG_BIN_HOME="$RLK/h/bin" "$@" 2>/dev/null)
    rc=$?
    printf '%s %s' "$rc" "${o##*$'\n'}"
}
echo "== install.sh only ever touches its own links =="
IB=$(mktmpd); IL="$IB/link"; ln -s "$DIR" "$IL"; IBIN="$IB/bin"; mkdir -p "$IBIN"
# HOME="$IB" on every call below, and a ~/.claude to find: install.sh also links
# the cockpit-review skill into ~/.claude/skills wherever Claude Code lives, and
# the suite must never write into the real one.
mkdir -p "$IB/.claude"
HOME="$IB" XDG_BIN_HOME="$IBIN" "$IL/install.sh" >/dev/null 2>&1
is "installs through a symlinked plugin dir" "3" "$(ls "$IBIN" | wc -l)"
is "the skill is linked into ~/.claude/skills" "$DIR/skills/cockpit-review" \
    "$(readlink "$IB/.claude/skills/cockpit-review")"
is "and so is every other skills/* dir" "$DIR/skills/unslop" \
    "$(readlink "$IB/.claude/skills/unslop")"
# DIR came from a LOGICAL pwd while the guard compared readlink -f of the link,
# so reaching the plugin through a symlink -- a dotfiles checkout linked into
# ~/.tmux/plugins is the usual way -- made --uninstall remove nothing, silently.
HOME="$IB" XDG_BIN_HOME="$IBIN" "$IL/install.sh" --uninstall >/dev/null 2>&1
is "and uninstalls through one too" "0" "$(ls "$IBIN" | wc -l)"
is "and unlinked on --uninstall" "absent" \
    "$([ -e "$IB/.claude/skills/cockpit-review" ] && echo present || echo absent)"
is "every skill link, not just the first" "absent" \
    "$([ -e "$IB/.claude/skills/unslop" ] && echo present || echo absent)"
# A same-named symlink owned by another tool must be left alone: "tm" is a name
# plenty of things want, and --uninstall would later have deleted it as well.
HOME="$IB" XDG_BIN_HOME="$IBIN" "$DIR/install.sh" >/dev/null 2>&1
rm -f "$IBIN/tm"; ln -s /bin/echo "$IBIN/tm"
HOME="$IB" XDG_BIN_HOME="$IBIN" "$DIR/install.sh" >/dev/null 2>&1
is "leaves another tool's link alone" "/bin/echo" "$(readlink "$IBIN/tm")"
rm -rf "$IB"

iw_note() {
    env -u XDG_CONFIG_HOME HOME="$IW/h" XDG_BIN_HOME="$IW/bin" "$DIR/install.sh" 2>&1 >/dev/null \
        | sed -n 's/^Add this to \(.*\), after the .*/\1/p'
}
xg_list() {                   # <XDG_CONFIG_HOME, or unset> -> the list for HOME=/h, on one line
    ( . "$DIR/scripts/lib/confline.sh" || exit 1
      HOME=/h; if [ "$1" = unset ]; then unset XDG_CONFIG_HOME; else XDG_CONFIG_HOME=$1; fi
      cockpit_conf_files; IFS=' '; printf '%s' "${cockpit_confs[*]}" ) 2>&1
}
xg_run() {                    # <install.sh args...> -> its output on the box
    env -u TMUX -u TMUX_PANE HOME="$XG/h" XDG_BIN_HOME="$XG/bin" XDG_CONFIG_HOME="$XG/x" \
        TMUX_TMPDIR="$XG/tt" "$DIR/install.sh" "$@" </dev/null 2>&1
}
xg_row() { printf '%s\n' "$1" | sed -n "s/^\[ *\([a-z]*\) *\] $2 .*/\1 $2/p"; }
echo "== install.sh --check: one row per thing that can be wrong, exit on the worst =="
# The box is faked whole -- HOME, $BIN, PATH shims, an empty TMUX_TMPDIR so no
# tmux server is reachable -- so every row is the code's answer, never this
# machine's, and the doctor cannot read the live server.
if ! command -v jq >/dev/null 2>&1; then skip_ "install.sh --check (no jq)"; else
DC=$(mktmpd)
DH="$DC/home"; DBIN="$DC/bin"; DSH="$DC/shim"; DNO="$DC/notmux"
mkdir -p "$DH/.claude" "$DBIN" "$DSH" "$DNO" "$DC/tmuxtmp"
# The config holds the line install.sh itself gives for this checkout. A bare
# run-shell $DIR/cockpit.tmux made the box "wired" only where $DIR is a path such a line
# carries: from a checkout with a blank in its path the doctor warns, rightly (#1064).
dcline() { ( . "$DIR/scripts/lib/confline.sh" && cockpit_conf_line "$1" ); }
printf '# mine\n%s\n' "$(dcline "$DIR")" > "$DH/.tmux.conf"
# This checkout's path is one a bare line carries wherever CI runs, so no row below
# would notice the config going back to the bare line. This one reads the config itself.
is "the block's own config holds no unquoted line for this checkout" "none" \
   "$(. "$DIR/scripts/lib/confline.sh"
      cockpit_conf_bare_line "$DH/.tmux.conf" "$DIR" || echo none)"
dshim() { printf '#!/bin/sh\necho "%s"\n' "$2" > "$3/$1"; chmod +x "$3/$1"; }
dshim revdiff "version: 1.13.0" "$DSH"
# The no-tmux PATH carries only what install.sh itself needs, timeout among them for the
# board's --version (#2154), so "no tmux on PATH" is the absence itself rather than a shim
# standing in for it.
for u in bash dirname jq timeout; do ln -s "$(command -v "$u")" "$DNO/$u" 2>/dev/null; done
HOME="$DH" "$DIR/install.sh" --hooks >/dev/null 2>&1
# The suite's claude fails every call, so that --hooks installed no mod (#1420). The box gets
# the two entries claude's own install writes, so its doctor reads the mod as ok (#1424).
jq --arg d "$(cd -P "$DIR" && pwd)" '. + {enabledPlugins: {"cockpit-events@tmux-cockpit": true},
    extraKnownMarketplaces: {"tmux-cockpit": {source: {source: "directory", path: $d}}}}' \
    "$DH/.claude/settings.json" > "$DC/mod.json" && mv "$DC/mod.json" "$DH/.claude/settings.json"
dc() {                        # dc <PATH> -- the doctor's output on the fake box
    env -u TMUX -u TMUX_PANE HOME="$DH" XDG_BIN_HOME="$DBIN" XDG_CONFIG_HOME="$DH/.config" \
        TMUX_TMPDIR="$DC/tmuxtmp" PATH="$1" "$DIR/install.sh" --check 2>&1
}
# Mark and row name only: the found and fix columns are prose and would make
# every rewording a red suite.
dcrows() { sed -n 's/^\[ *\([a-z]*\) *\] *\([^ ]*\).*/\1 \2/p'; }
dcrow() { printf '%s\n' "$1" | dcrows | grep -c -x "$2"; }
# The formats row's count, anchored to the column so rewording the rest is free.
# The run of spaces is a + rather than a literal: the row helper's width is not
# this assertion's business.
dcfound() { printf '%s\n' "$1" | grep -cE "\] formats +$2"; }

# The parser install.sh grades with, so these assert the numbers rather than a
# row's verdict.
. "$DIR/scripts/lib/vnum.sh"
dcge() { [ "$(vnum "$1" 2>/dev/null)" -ge "$(vnum "$2" 2>/dev/null)" ] 2>/dev/null \
         && echo yes || echo no; }
is "vnum: a letter suffix is not a component (3.7c)" "3007000" "$(vnum 3.7c 2>/dev/null)"
is "vnum: 0.73.0 is not below itself" "yes" "$(dcge 0.73.0 0.73.0)"
is "vnum: 1.12.9 is below the 1.13.0 floor, and only that way" "no yes" \
   "$(dcge 1.12.9 1.13.0) $(dcge 1.13.0 1.12.9)"
# vnum_ge grades the tmux floor at all three sites (#545). A master build says
# next-X.Y, X.Y being the release it leads to; a word with no number passes.
for r in 3.7:no 3.7a:no v3.7:no 3.8:yes next-3.7:no next-3.8:yes next-3.9:yes next-3.10:yes \
         master:yes openbsd-7.5:yes :yes; do
    tv=${r%:*}
    is "vnum_ge: tmux '$tv' against the 3.8 floor" "${r##*:}" \
       "$(vnum_ge "$tv" 3.8 2>&1 && echo yes || echo no)"
done
dcerr=$(vnum_ge 3.8 2>&1); dcrc=$?
is "vnum_ge: no floor is an error naming it" "2 vnum_ge: <floor> is not a version: ''" \
   "$dcrc $dcerr"
is "vnum_ge: a floor with no number is an error too" "2" \
   "$(vnum_ge 3.8 dev 2>/dev/null; echo "$?")"

DCP="$DBIN:$DSH:$SHIM:/usr/bin:/bin"
before=$(find "$DH" "$DBIN" | sort)
dcout=$(dc "$DCP"); dcrc=$?
is "the doctor writes nothing" "$before" "$(find "$DH" "$DBIN" | sort)"
is "revdiff at the pinned version is an ok row" "1" "$(dcrow "$dcout" "ok revdiff")"
is "no bat row at all (nothing uses it, #228)" "0" \
    "$(printf '%s\n' "$dcout" | dcrows | grep -c ' bat$')"
is "a wired config is an ok row"            "1" "$(dcrow "$dcout" "ok config")"
is "a config with no #{agent_*} token is an ok row" "1" "$(dcrow "$dcout" "ok tokens")"
is "merged hooks are an ok row"             "1" "$(dcrow "$dcout" "ok hooks")"
# Neither can be answered from a bare shell, and a skip is 0: a doctor that
# failed in CI over a missing client would be ignored everywhere else.
is "no client means truecolor skips"        "1" "$(dcrow "$dcout" "skip truecolor")"
is "no server means popup-border skips"     "1" "$(dcrow "$dcout" "skip popup-border")"
# Both popup-border skips share the mark, so these two read the found column (#1248).
dcpb() { printf '%s\n' "$1" | grep -cE "^\[ skip \] popup-border +$2"; }
is "and its found column says no server"    "1" "$(dcpb "$dcout" 'no tmux server')"
is "no server means resurrect skips"        "1" "$(dcrow "$dcout" "skip resurrect")"
is "no server means layout-save skips, by the popup-border row's words" "1|1" \
   "$(dcrow "$dcout" "skip layout-save")|$(printf '%s\n' "$dcout" | grep -cE '\] layout-save +no tmux server *$')"
is "no server means poller skips, by the popup-border row's words (#1738)" "1|1" \
   "$(dcrow "$dcout" "skip poller")|$(printf '%s\n' "$dcout" |
      grep -cE '\] poller +no tmux server *$')"
is "the suite's cockpit-tui is an ok row"   "1" "$(dcrow "$dcout" "ok cockpit-tui")"
dctv=$(tmux -V 2>/dev/null); dctv=${dctv#tmux }
if ! vnum_ge "$dctv" 3.8; then
    skip_ "install.sh --check exits 0 on a wired box (this tmux is below 3.8)"
else
    is "and the whole run exits 0"          "0" "$dcrc"
fi
# A server with continuum's restore on: the row warns by that name. With it off and a
# @resurrect-* option, tmux-resurrect is loaded; with neither the row is ok (#1691). Both
# warnings' fix drops the two plugins, as cockpit saves and restores the layout itself.
DCSP="$DC/tmuxtmp/tmux-$(id -u)/$SUITE_SOCK"; SOCKP="$SOCKP$DCSP"$'\n'
dcfix='remove the tmux-resurrect and tmux-continuum @plugin lines and their options from tmux.conf: cockpit saves and restores the layout itself'
if sock_long "$DC/tmuxtmp"; then
    skip_ "the resurrect rows on a server (TMPDIR too long for the socket path)"
elif TMUX_TMPDIR="$DC/tmuxtmp" "$TMUX_REAL" -L "$SUITE_SOCK" -f /dev/null new-session -d -s dc \
       -c "$DC" 'sleep 300' 2>/dev/null; then
    "$TMUX_REAL" -S "$DCSP" set -g @continuum-restore on
    "$TMUX_REAL" -S "$DCSP" set -g @resurrect-dir "$DC/r"
    dcout=$(dc "$DCP")
    is "continuum's restore on warns, by that name" "1|1" \
       "$(dcrow "$dcout" "warn resurrect")|$(printf '%s\n' "$dcout" |
          grep -cE '\] resurrect +@continuum-restore on ')"
    is "and its fix removes both plugins from tmux.conf" "$dcfix" \
       "$(printf '%s\n' "$dcout" | sed -n 's/^\[ warn \] resurrect  *@continuum-restore on  *//p')"
    "$TMUX_REAL" -S "$DCSP" set -g @continuum-restore off
    dcout=$(dc "$DCP")
    is "with it off, a @resurrect-* option warns that tmux-resurrect is loaded" "1|1" \
       "$(dcrow "$dcout" "warn resurrect")|$(printf '%s\n' "$dcout" |
          grep -cE '\] resurrect +tmux-resurrect loaded ')"
    is "and its fix removes both plugins from tmux.conf too" "$dcfix" \
       "$(printf '%s\n' "$dcout" | sed -n 's/^\[ warn \] resurrect  *tmux-resurrect loaded  *//p')"
    "$TMUX_REAL" -S "$DCSP" set -gu @resurrect-dir
    dcout=$(dc "$DCP")
    is "with neither the row is ok" "1" "$(dcrow "$dcout" "ok resurrect")"
    # Why the agent view cannot poll, in @cockpit_poll_err (#1738): with none the poller row is ok,
    # and while it is set the row warns with its words and the one place that explains them.
    is "a server with no poller error: an ok poller row (#1738)" "1" "$(dcrow "$dcout" "ok poller")"
    "$TMUX_REAL" -S "$DCSP" set -g @cockpit_poll_err 'no claude on PATH'
    dcout=$(dc "$DCP")
    is "a poller error warns, with its words in the found column (#1738)" "1|1" \
       "$(dcrow "$dcout" "warn poller")|$(printf '%s\n' "$dcout" |
          grep -cE '\] poller +no claude on PATH ')"
    dcpfix='docs/reference/states.md, "Agent view and background jobs", says what it means'
    is "and its fix names the docs that explain each one (#1738)" "$dcpfix and what clears it" \
       "$(printf '%s\n' "$dcout" | sed -n 's/^\[ warn \] poller  *no claude on PATH  *//p')"
    "$TMUX_REAL" -S "$DCSP" set -gu @cockpit_poll_err
    dcout=$(dc "$DCP")
    # The last layout save's record (#1691 task 6): none on the server skips, a save is an ok
    # row with `layout last`'s line, and a failed one warns with it. The time is long past, so
    # the age is in days whenever the row runs.
    is "a server with no save recorded: layout-save skips, and says so" "1|1" \
       "$(dcrow "$dcout" "skip layout-save")|$(printf '%s\n' "$dcout" |
          grep -cE '\] layout-save +no save on this server yet *$')"
    # Before any save, a bad interval still warns with its words, and a timer that is off says
    # so on the skip row.
    "$TMUX_REAL" -S "$DCSP" set -g @cockpit_layout_interval x
    dcout=$(dc "$DCP")
    is "no save yet and a @cockpit_layout_interval that is not minutes: a warn layout-save row, with its words" "1|1" \
       "$(dcrow "$dcout" "warn layout-save")|$(printf '%s\n' "$dcout" |
          grep -cE "\\] layout-save +no save on this server yet +@cockpit_layout_interval is 'x': minutes from 1 to 999999, or off$")"
    "$TMUX_REAL" -S "$DCSP" set -gu @cockpit_layout_interval
    "$TMUX_REAL" -S "$DCSP" set -g @cockpit_bg_poll off
    dcout=$(dc "$DCP")
    is "no save yet and @cockpit_bg_poll off: a skip layout-save row, saying only event and exit saves run" "1|1" \
       "$(dcrow "$dcout" "skip layout-save")|$(printf '%s\n' "$dcout" |
          grep -cE '\] layout-save +no save on this server yet +only event and exit saves run: @cockpit_bg_poll is off$')"
    "$TMUX_REAL" -S "$DCSP" set -gu @cockpit_bg_poll
    "$TMUX_REAL" -S "$DCSP" set -g @cockpit_layout_last $'1700000000\tmanual\tsaved 1700000000000-manual.json'
    dcout=$(dc "$DCP")
    is "a recorded save is an ok layout-save row, with layout last's line" "1|1" \
       "$(dcrow "$dcout" "ok layout-save")|$(printf '%s\n' "$dcout" |
          grep -cE '\] layout-save +[0-9]+d ago \(manual\): saved 1700000000000-manual\.json *$')"
    "$TMUX_REAL" -S "$DCSP" set -g @cockpit_layout_last $'1700000000\tmanual\tfailed: tmux has no pane to save'
    dcout=$(dc "$DCP")
    is "a recorded failure is a warn layout-save row, with the line and how to see why" "1|1" \
       "$(dcrow "$dcout" "warn layout-save")|$(printf '%s\n' "$dcout" |
          grep -cE '\] layout-save +[0-9]+d ago \(manual\): failed: tmux has no pane to save +tm --save shows why$')"
    # #2718: a save tmux's time limit cut at each pane listing warns, and says the timer tries
    # again: no "tm --save shows why", as the line says why.
    "$TMUX_REAL" -S "$DCSP" set -g @cockpit_layout_last \
        $'1700000000\ttimer\tcut: tmux cut the pane listing three times; no save written'
    dcout=$(dc "$DCP")
    is "a recorded cut is a warn layout-save row, saying the timer tries again within a minute" "1|1" \
       "$(dcrow "$dcout" "warn layout-save")|$(printf '%s\n' "$dcout" |
          grep -cE '\] layout-save +[0-9]+d ago \(timer\): cut: tmux cut the pane listing three times; no save written +tmux was too slow to list the panes; the timer tries again within a minute$')"
    # #2718: with the timed saves off no timer tries again, so the row says what does save: the
    # same words as the row of a save that did not fail.
    "$TMUX_REAL" -S "$DCSP" set -g @cockpit_layout_interval off
    dcout=$(dc "$DCP")
    is "a recorded cut with the timed saves off is a warn layout-save row, saying only event and exit saves run" "1|1" \
       "$(dcrow "$dcout" "warn layout-save")|$(printf '%s\n' "$dcout" |
          grep -cE '\] layout-save +[0-9]+d ago \(timer\): cut: tmux cut the pane listing three times; no save written +only event and exit saves run: @cockpit_layout_interval is off$')"
    "$TMUX_REAL" -S "$DCSP" set -gu @cockpit_layout_interval
    # A reason keeps a newline escaped, so it is one line (#1849). tmux and the row print its
    # backslash as it is.
    "$TMUX_REAL" -S "$DCSP" set -g @cockpit_layout_last \
        $'1700000000\tmanual\tfailed: @cockpit_layout_keep is \'x\\ny\': a whole number'
    dcout=$(dc "$DCP")
    is "a recorded failure with an escaped newline is one warn layout-save row" "1|1" \
       "$(dcrow "$dcout" "warn layout-save")|$(printf '%s\n' "$dcout" |
          grep -cF "(manual): failed: @cockpit_layout_keep is 'x\\ny': a whole number tm --save")"
    # A record set by hand can hold a newline itself, which `layout last` escapes (#1859).
    "$TMUX_REAL" -S "$DCSP" set -g @cockpit_layout_last $'1700000000\tmanual\tfailed: x\ny'
    dcout=$(dc "$DCP")
    is "a hand-set record with a newline is one warn layout-save row, the newline escaped" "1|1" \
       "$(dcrow "$dcout" "warn layout-save")|$(printf '%s\n' "$dcout" |
          grep -cE '\] layout-save +[0-9]+d ago \(manual\): failed: x\\ny +tm --save shows why$')"
    # An automatic save that skipped is ok, with its line, the owner's ruling: even on a server
    # whose refused layout pinned leaves the restore undecided past its first client.
    "$TMUX_REAL" -S "$DCSP" set -g @cockpit_layout_last $'1700000000\tevent\tskipped: the restore is not decided yet'
    dcout=$(dc "$DCP")
    is "a recorded skip is an ok layout-save row, with its line" "1|1" \
       "$(dcrow "$dcout" "ok layout-save")|$(printf '%s\n' "$dcout" |
          grep -cE '\] layout-save +[0-9]+d ago \(event\): skipped: the restore is not decided yet *$')"
    # The timed saves run in the default poller (#1691 task 6). With @cockpit_bg_poll off, or
    # @cockpit_layout_interval off, only the event saves run: the row is ok, and says so. A bad
    # interval runs no timed save, and the row warns with its words.
    "$TMUX_REAL" -S "$DCSP" set -g @cockpit_layout_last $'1700000000\tevent\tsaved 1700000000000-event.json'
    "$TMUX_REAL" -S "$DCSP" set -g @cockpit_bg_poll off
    dcout=$(dc "$DCP")
    is "@cockpit_bg_poll off: an ok layout-save row, saying only event and exit saves run" "1|1" \
       "$(dcrow "$dcout" "ok layout-save")|$(printf '%s\n' "$dcout" |
          grep -cE '\] layout-save +[0-9]+d ago \(event\): saved 1700000000000-event\.json +only event and exit saves run: @cockpit_bg_poll is off$')"
    "$TMUX_REAL" -S "$DCSP" set -gu @cockpit_bg_poll
    "$TMUX_REAL" -S "$DCSP" set -g @cockpit_layout_interval off
    dcout=$(dc "$DCP")
    is "@cockpit_layout_interval off: an ok layout-save row, saying only event and exit saves run" "1|1" \
       "$(dcrow "$dcout" "ok layout-save")|$(printf '%s\n' "$dcout" |
          grep -cE '\] layout-save +[0-9]+d ago \(event\): saved 1700000000000-event\.json +only event and exit saves run: @cockpit_layout_interval is off$')"
    "$TMUX_REAL" -S "$DCSP" set -g @cockpit_layout_interval x
    dcout=$(dc "$DCP")
    is "a @cockpit_layout_interval that is not minutes: a warn layout-save row, with its words" "1|1" \
       "$(dcrow "$dcout" "warn layout-save")|$(printf '%s\n' "$dcout" |
          grep -cE "\\] layout-save +[0-9]+d ago \\(event\\): saved 1700000000000-event\\.json +@cockpit_layout_interval is 'x': minutes from 1 to 999999, or off$")"
    "$TMUX_REAL" -S "$DCSP" set -gu @cockpit_layout_interval
    # A board older than the plugin has no layout every and answers with layout's usage, exit 2
    # (#2255): the row warns with stale_fix's line, not that usage. The stub runs the real board
    # for every other verb.
    dc_old='usage: cockpit-tui layout save [--auto event|--auto timer|--auto exit]'
    printf '#!/bin/sh\n[ "$1 $2" != "layout every" ] || { echo %s >&2; exit 2; }\nexec %s "$@"\n' \
        "$(tq "$dc_old")" "$(tq "$COCKPIT_TUI_BIN")" > "$DC/old-every"
    chmod +x "$DC/old-every"
    dcout=$(COCKPIT_TUI_BIN="$DC/old-every" dc "$DCP")
    is "#2255: a board with no layout every: a warn layout-save row that says to run make tui" \
       "1|1" "$(dcrow "$dcout" "warn layout-save")|$(printf '%s\n' "$dcout" |
          grep -E '\] layout-save +' |
          grep -cF -- 'cockpit-tui is older than the plugin: run make tui')"
    # One that gives no answer to layout every within TUI_BOUND: bound ends it with 124, and the row
    # names the board, the bound and TUI_FIX, not empty words.
    printf '#!/bin/sh\n[ "$1 $2" != "layout every" ] || exec sleep 30\nexec %s "$@"\n' \
        "$(tq "$COCKPIT_TUI_BIN")" > "$DC/slow-every"
    chmod +x "$DC/slow-every"
    dcout=$(COCKPIT_TUI_BOUND=10 COCKPIT_TUI_BIN="$DC/slow-every" dc "$DCP")
    is "#2255: no answer to layout every in time: a warn layout-save row that says so" \
       "1|1" "$(dcrow "$dcout" "warn layout-save")|$(printf '%s\n' "$dcout" |
          grep -E '\] layout-save +' |
          grep -cF -- "cockpit-tui at $DC/slow-every did not answer layout every within 10 s")"
    # A save the binary itself makes on this server records itself: the round trip through
    # tmux, tabs and all. The server has no cockpit loaded, and a kept count of 0 refuses any
    # save that gets that far, so this one fails.
    "$TMUX_REAL" -S "$DCSP" set -g @cockpit_layout_keep 0
    env -u TMUX -u TMUX_PANE HOME="$DH" XDG_STATE_HOME="$DC/state" TMUX_TMPDIR="$DC/tmuxtmp" \
        PATH="$DCP" "$COCKPIT_TUI_BIN" layout save >/dev/null 2>&1
    dcout=$(dc "$DCP")
    is "a save cockpit-tui made and failed is recorded, and warns" "1|1" \
       "$(dcrow "$dcout" "warn layout-save")|$(printf '%s\n' "$dcout" |
          grep -cE '\] layout-save +[0-9]+[smh] ago \(manual\): failed: .+ +tm --save shows why$')"
    # A record layout last cannot read warns, with the binary's words and a way to a new one.
    "$TMUX_REAL" -S "$DCSP" set -g @cockpit_layout_last x
    dcout=$(dc "$DCP")
    is "a record layout last cannot read warns, with its words and how to write a new one" "1|1" \
       "$(dcrow "$dcout" "warn layout-save")|$(printf '%s\n' "$dcout" |
          grep -cE '\] layout-save +@cockpit_layout_last is "x": not a time .+ +tm --save writes a new record or says why$')"
    kill_sock "$DCSP"
else
    bad "a server for the resurrect row starts" "a server" "none"
fi
# Required since #199: missing or below TUI_MIN fails the doctor, not warns. The fix column
# is lib/tui.sh's one line (#1739).
dc_fix='run make tui, or scripts/tui-fetch (prefix U does it only with @cockpit_tui_fetch on)'
dc_min=$(. "$DIR/scripts/lib/tui.sh" && printf '%s' "$TUI_MIN")
dcout=$(COCKPIT_TUI_BIN="$DC/no-such-tui" dc "$DCP"); dcrc=$?
is "a missing cockpit-tui is a fail row"    "1" "$(dcrow "$dcout" "fail cockpit-tui")"
is "and it says none runs at its path, with lib/tui.sh's fix (#2102)" "1" \
   "$(printf '%s\n' "$dcout" | grep -E '\] cockpit-tui +' |
      grep -cF -- "no cockpit-tui runs at $DC/no-such-tui $dc_fix")"
is "and it exits 2"                         "2" "$dcrc"
dshim cockpit-tui "cockpit-tui 0.0.1" "$DC"
dcout=$(COCKPIT_TUI_BIN="$DC/cockpit-tui" dc "$DCP")
is "one below TUI_MIN is a fail row too"    "1" "$(dcrow "$dcout" "fail cockpit-tui")"
is "and it names its version and TUI_MIN, then lib/tui.sh's fix (#2102)" "1" \
   "$(printf '%s\n' "$dcout" | grep -E '\] cockpit-tui +' | grep -cF -- \
      "cockpit-tui 0.0.1 is older than the plugin, which needs $dc_min $dc_fix")"
# A board that is there but will not run, as a build for another machine: its --version prints
# nothing. The row says none runs at its path, not that it is missing, and the rows that ask the
# board a verb skip with those words and no fix, which the row above them gives (#2102).
printf '#!/bin/sh\nexit 126\n' > "$DC/norun"; chmod +x "$DC/norun"
dcout=$(COCKPIT_TUI_BIN="$DC/norun" dc "$DCP")
is "a cockpit-tui that will not run is a fail row that says none runs at its path (#2102)" "1|1" \
   "$(dcrow "$dcout" "fail cockpit-tui")|$(printf '%s\n' "$dcout" | grep -E '\] cockpit-tui +' |
      grep -cF -- "no cockpit-tui runs at $DC/norun $dc_fix")"
is "and layout-save and reconcile skip with those words and no fix (#2102)" "1|1|0" \
   "$(printf '%s\n' "$dcout" | grep -E '\] layout-save +' |
      grep -cF -- "no cockpit-tui runs at $DC/norun")|$(printf '%s\n' "$dcout" |
      grep -E '\] reconcile +' | grep -cF -- "no cockpit-tui runs at $DC/norun")|$(
      printf '%s\n' "$dcout" | grep -E '\] (layout-save|reconcile) +' | grep -cF -- "$dc_fix")"
# #2152: one that does not answer --version within TUI_BOUND fails the row with the line that
# says so, and reconcile skips with it.
printf '#!/bin/sh\nexec sleep 15\n' > "$DC/hang"; chmod +x "$DC/hang"
dcout=$(COCKPIT_TUI_BOUND=2 COCKPIT_TUI_BIN="$DC/hang" dc "$DCP")
dc_h="cockpit-tui at $DC/hang did not answer --version within 2 s"
is "a cockpit-tui silent on --version for 2 s is a fail row that says so, reconcile skips (#2152)" \
   "1|1|1" "$(dcrow "$dcout" "fail cockpit-tui")|$(printf '%s\n' "$dcout" |
      grep -E '\] cockpit-tui +' | grep -cF -- "$dc_h $dc_fix")|$(printf '%s\n' "$dcout" |
      grep -E '\] reconcile +' | grep -cF -- "$dc_h")"
unset dc_h
# 0.4.0 has none of the basket, files, label, pane, view and workdir screens (#457).
dshim cockpit-tui "cockpit-tui 0.4.0" "$DC"
dcout=$(COCKPIT_TUI_BIN="$DC/cockpit-tui" dc "$DCP")
is "a 0.4.0 binary, without screens the scripts call, is a fail row" "1" \
   "$(dcrow "$dcout" "fail cockpit-tui")"
# 0.5.0 has no hook, whose --abi the load asks (#1620).
dshim cockpit-tui "cockpit-tui 0.5.0" "$DC"
dcout=$(COCKPIT_TUI_BIN="$DC/cockpit-tui" dc "$DCP")
is "a 0.5.0 binary, without hook, is a fail row" "1" "$(dcrow "$dcout" "fail cockpit-tui")"
# 0.6.0 answers hook --abi 1, and the scripts call ABI 10 (#2672).
dshim cockpit-tui "cockpit-tui 0.6.0" "$DC"
dcout=$(COCKPIT_TUI_BIN="$DC/cockpit-tui" dc "$DCP")
is "a 0.6.0 binary, on hook ABI 1, is a fail row" "1" "$(dcrow "$dcout" "fail cockpit-tui")"
# 0.7.0 answers hook --abi 2, and the scripts call ABI 10 (#2672).
dshim cockpit-tui "cockpit-tui 0.7.0" "$DC"
dcout=$(COCKPIT_TUI_BIN="$DC/cockpit-tui" dc "$DCP")
is "a 0.7.0 binary, on hook ABI 2, is a fail row" "1" "$(dcrow "$dcout" "fail cockpit-tui")"
# 0.8.1 lacks msg send --launcher, which cockpit-msg hands a send, and the layout verbs
# restore, layouts, pinned, save --auto and last, which tm, cockpit.tmux, the poller and the
# doctor call (#1897).
dshim cockpit-tui "cockpit-tui 0.8.1" "$DC"
dcout=$(COCKPIT_TUI_BIN="$DC/cockpit-tui" dc "$DCP")
is "a 0.8.1 binary, without msg send --launcher or the layout verbs, is a fail row" "1" \
   "$(dcrow "$dcout" "fail cockpit-tui")"
# 0.8.2 answers hook --abi 3, and the scripts call ABI 10 (#2672).
dshim cockpit-tui "cockpit-tui 0.8.2" "$DC"
dcout=$(COCKPIT_TUI_BIN="$DC/cockpit-tui" dc "$DCP")
is "a 0.8.2 binary, on hook ABI 3, is a fail row" "1" "$(dcrow "$dcout" "fail cockpit-tui")"
# 0.8.3 answers hook --abi 4, and the scripts call ABI 10 (#2672).
dshim cockpit-tui "cockpit-tui 0.8.3" "$DC"
dcout=$(COCKPIT_TUI_BIN="$DC/cockpit-tui" dc "$DCP")
is "a 0.8.3 binary, on hook ABI 4, is a fail row" "1" "$(dcrow "$dcout" "fail cockpit-tui")"
# A board at TUI_MIN on another hook ABI fails too, as the load warns on it (#1944). A stand-in
# at the floor answers hook --abi with HOOK_ABI, then with the next number. Any other verb it
# lacks, as a board does: unknown screen, exit 2.
dc_va=$(. "$DIR/scripts/lib/tui.sh" && printf '%s %s' "$TUI_MIN" "$HOOK_ABI")
dc_abi() {                    # <abi> -> $DC/cockpit-tui at TUI_MIN, answering hook --abi with it
    printf '#!/bin/sh\ncase "$1" in\n    --version) echo "cockpit-tui %s" ;;\n' "${dc_va% *}" \
        > "$DC/cockpit-tui"
    {
        printf '    hook) echo %s ;;\n' "$1"
        echo '    *) echo "cockpit-tui: unknown screen $1" >&2; exit 2 ;;'
        echo 'esac'
    } >> "$DC/cockpit-tui"
    chmod +x "$DC/cockpit-tui"
}
dc_abi "${dc_va#* }"
dcout=$(COCKPIT_TUI_BIN="$DC/cockpit-tui" dc "$DCP")
is "a cockpit-tui at TUI_MIN on the scripts' hook ABI is an ok row" "1" \
   "$(dcrow "$dcout" "ok cockpit-tui")"
dc_abi "$((${dc_va#* } + 1))"
dcout=$(COCKPIT_TUI_BIN="$DC/cockpit-tui" dc "$DCP")
is "one at TUI_MIN on another hook ABI is a fail row" "1" "$(dcrow "$dcout" "fail cockpit-tui")"
dc_am=$(. "$DIR/scripts/lib/tui.sh" && printf '%s' "$TUI_ABI_MSG")
is "and its fix is lib/tui.sh's TUI_ABI_MSG, as the load's hint is (#1949)" "1" \
   "$(printf '%s\n' "$dcout" | grep -cF -e "$dc_am")"
# One at TUI_MIN that gives no answer to hook --abi (#2666): the doctor asks it within
# TUI_BOUND, ends, and the row says it did not answer, with TUI_FIX, not TUI_ABI_MSG.
printf '#!/bin/sh\ncase "$1" in\n    --version) echo "cockpit-tui %s" ;;\n    hook) [ -n "$3" ] || exec sleep 30 ;;\n    *) echo "cockpit-tui: unknown screen $1" >&2; exit 2 ;;\nesac\n' \
    "${dc_va% *}" > "$DC/abihang"
chmod +x "$DC/abihang"
dc_t0=$(date +%s%N)
dcout=$(COCKPIT_TUI_BOUND=10 COCKPIT_TUI_BIN="$DC/abihang" dc "$DCP")
dc_ms=$(( ($(date +%s%N) - dc_t0) / 1000000 ))
dc_fast=fast; [ "$dc_ms" -lt 20000 ] || dc_fast="$dc_ms ms"
dc_ah="cockpit-tui at $DC/abihang did not answer hook --abi within 10 s"
is "install.sh --check: a hook --abi that does not answer: the row ends and names the silence, not the ABI" \
   "1|1|0|fast" "$(dcrow "$dcout" "fail cockpit-tui")|$(printf '%s\n' "$dcout" |
      grep -E '\] cockpit-tui +' | grep -cF -- "$dc_ah $dc_fix")|$(printf '%s\n' "$dcout" |
      grep -cF -e "$dc_am")|$dc_fast"
unset dc_ah dc_t0 dc_ms dc_fast
# A board at TUI_MIN on hook ABI 5, as 0.8.4 to 0.8.5-rc.2 are, is from before a sub verb's fault
# left a trace line (#2119).
dc_abi 5
dcout=$(COCKPIT_TUI_BIN="$DC/cockpit-tui" dc "$DCP")
is "a cockpit-tui at TUI_MIN on hook ABI 5, before the trace, is a fail row (#2119)" "1" \
   "$(dcrow "$dcout" "fail cockpit-tui")"
# A board at TUI_MIN on hook ABI 7, as 0.8.5-rc.4 is and each board built before #2112 moved
# TeammateIdle's wake into the hook, refuses every hook verb of the scripts' ABI: a fail row with
# the fix.
dc_abi 7
dcout=$(COCKPIT_TUI_BIN="$DC/cockpit-tui" dc "$DCP")
is "a cockpit-tui at TUI_MIN on hook ABI 7, as 0.8.5-rc.4 is, is a fail row (#2112)" "1|1" \
   "$(dcrow "$dcout" "fail cockpit-tui")|$(printf '%s\n' "$dcout" | grep -cF -e "$dc_am")"
# A board at TUI_MIN on hook ABI 8, as each board built before sub-reconcile's stdout reached
# Claude Code is, refuses every hook verb of the scripts' ABI: a fail row with the fix (#2112).
dc_abi 8
dcout=$(COCKPIT_TUI_BIN="$DC/cockpit-tui" dc "$DCP")
is "a cockpit-tui at TUI_MIN on hook ABI 8, as each board built before sub-reconcile's stdout is, is a fail row with the fix (#2112)" "1|1" \
   "$(dcrow "$dcout" "fail cockpit-tui")|$(printf '%s\n' "$dcout" | grep -cF -e "$dc_am")"
# A board at TUI_MIN on hook ABI 9, as each board built before session's stdout reached Claude
# Code is, refuses every hook verb of the scripts' ABI: a fail row with the fix (#2672).
dc_abi 9
dcout=$(COCKPIT_TUI_BIN="$DC/cockpit-tui" dc "$DCP")
is "a cockpit-tui at TUI_MIN on hook ABI 9, as each board built before session's stdout is, is a fail row with the fix (#2672)" "1|1" \
   "$(dcrow "$dcout" "fail cockpit-tui")|$(printf '%s\n' "$dcout" | grep -cF -e "$dc_am")"
unset dc_am
unset dc_va
unset -f dc_abi
# The layout-save row asks the binary (#1691 task 6) only when it is at TUI_MIN (#1899): a
# missing one skips it, and so does one older than TUI_MIN, even one whose
# `layout last` would answer.
dcout=$(COCKPIT_TUI_BIN="$DC/no-such-tui" dc "$DCP")
is "a missing cockpit-tui: layout-save skips, and says so" "1|1" \
   "$(dcrow "$dcout" "skip layout-save")|$(printf '%s\n' "$dcout" | grep -E '\] layout-save +' |
      grep -cF -- "no cockpit-tui runs at $DC/no-such-tui")"
dcrec=$(printf '%s\n' "$dcout" | grep -E '\] reconcile +' |
    grep -cF -- "no cockpit-tui runs at $DC/no-such-tui")
printf '%s\n' '#!/bin/sh' '[ "$1" = --version ] && { echo "cockpit-tui 0.8.1"; exit 0; }' \
    "[ \"\$*\" = 'layout last' ] && { echo '5m ago (manual): saved x.json'; exit 0; }" \
    "printf 'usage: cockpit-tui layout last\\n' >&2; exit 2" > "$DC/oldtui"
chmod +x "$DC/oldtui"
dcout=$(COCKPIT_TUI_BIN="$DC/oldtui" dc "$DCP")
# The row says why in tui_refusal's words, with no fix: the cockpit-tui row gives it (#2102).
is "a cockpit-tui below TUI_MIN, with layout last: layout-save skips with no fix, runs no verb" \
   "1|1" "$(dcrow "$dcout" "skip layout-save")|$(printf '%s\n' "$dcout" |
      grep -cE '\] layout-save +cockpit-tui is older than the plugin *$')"
# The reconcile row takes the same gate, tui_gate (#1946): it skips with the same words.
is "and reconcile skips the same way for both, and runs no verb (#1946)" "1|1" \
   "$dcrec|$(printf '%s\n' "$dcout" |
      grep -cE '\] reconcile +cockpit-tui is older than the plugin *$')"
# #2154: with no timeout on PATH tui_check asks the board nothing and gives 4. The cockpit-tui row
# fails with tui_refusal 4's words and that code's fix, coreutils, and layout-save and reconcile
# skip with the same words and run no verb. The words are read from the lib.
DNT="$DC/notimeout"; mkdir -p "$DNT"
for u in bash dirname jq; do ln -s "$(command -v "$u")" "$DNT/$u" 2>/dev/null; done
dc_why=$(. "$DIR/scripts/lib/bound.sh"
    printf '%s, so cockpit-tui at %s was not asked --version' "${BOUND_MISS-}" "$DC/oldtui")
dc_how=$(. "$DIR/scripts/lib/bound.sh"; printf '%s' "${BOUND_FIX-}")
dcout=$(COCKPIT_TUI_BIN="$DC/oldtui" dc "$DBIN:$DSH:$SHIM:$DNT")
is "no timeout on PATH: the cockpit-tui row fails, and its fix is coreutils (#2154)" "1|1" \
   "$(dcrow "$dcout" "fail cockpit-tui")|$(printf '%s\n' "$dcout" | grep -E '\] cockpit-tui +' |
      grep -cF -- "$dc_why $dc_how")"
is "and layout-save and reconcile skip with its words and run no verb (#2154)" "1|1|1|1" \
   "$(dcrow "$dcout" "skip layout-save")|$(printf '%s\n' "$dcout" | grep -E '\] layout-save +' |
      grep -cF -- "$dc_why")|$(dcrow "$dcout" "skip reconcile")|$(printf '%s\n' "$dcout" |
      grep -E '\] reconcile +' | grep -cF -- "$dc_why")"
unset dc_min dcrec dc_fix dc_why dc_how dc_old
# No optional tool is left (bat went with the previews, #228): a warn row is a
# revdiff older than the tested one.
mkdir -p "$DC/oldrd"; dshim revdiff "version: 1.12.0" "$DC/oldrd"
dcout=$(dc "$DBIN:$DC/oldrd:$SHIM:$DNO"); dcrc=$?
is "an older revdiff is a warn row" "1" "$(dcrow "$dcout" "warn revdiff")"
vnum_ge "$dctv" 3.8 && is "and warnings exit 1" "1" "$dcrc"
dcout=$(dc "$DBIN:$DSH:$DNO"); dcrc=$?
is "no tmux on PATH is a fail row"          "1" "$(dcrow "$dcout" "fail tmux")"
is "and a failure exits 2"                  "2" "$dcrc"
mkdir -p "$DC/nexttmux"; dshim tmux "tmux next-3.9" "$DC/nexttmux"
dcout=$(dc "$DC/nexttmux:$DBIN:$DSH:$DNO")
is "a tmux built from master (next-3.9) is an ok row" "1" "$(dcrow "$dcout" "ok tmux")"
# A master build before 3.7 shipped says next-3.7: older than 3.7, so a fail (#545).
for r in next-3.7:fail next-3.8:ok master:ok 3.7:fail v3.7:fail 3.8:ok; do
    tv=${r%:*}; dshim tmux "tmux $tv" "$DC/nexttmux"
    dcout=$(dc "$DC/nexttmux:$DBIN:$DSH:$DNO")
    is "tmux $tv: the doctor marks the tmux row ${r#*:}" "1" "$(dcrow "$dcout" "${r#*:} tmux")"
done
# tmux master has no popup-border-lines (34cd5da4, #1248): its server answers show -q with
# nothing and exits 0, where no server fails the call.
mkdir -p "$DC/nopopup"
printf '%s\n' '#!/bin/sh' 'case "$*" in' '    -V) echo "tmux next-3.9" ;;' \
    '    "show -gqv popup-border-lines") ;;' '    *) exit 1 ;;' 'esac' > "$DC/nopopup/tmux"
chmod +x "$DC/nopopup/tmux"
dcout=$(dc "$DC/nopopup:$DBIN:$DSH:$DNO")
is "a server without popup-border-lines skips the row" "1" "$(dcrow "$dcout" "skip popup-border")"
is "and its found column names the option, not no server" "1" \
   "$(dcpb "$dcout" 'no popup-border-lines')"
# tmux loads both files, so the run-shell line in either one wires the box.
mkdir -p "$DH/.config/tmux"; printf 'set -g @unrelated 1\n' > "$DH/.config/tmux/tmux.conf"
dcout=$(dc "$DCP")
is "an XDG config beside a wired ~/.tmux.conf is still ok" "1" "$(dcrow "$dcout" "ok config")"
# The same from a plugin folder whose own path holds a blank, which no CI checkout has:
# install.sh is copied there, the config is written as the block writes its own, and the
# config row must be ok. With a bare line in dcline it is a warn row (#1064).
DCO="$DC/od d"; mkdir -p "$DCO" "$DC/home2"
cp "$DIR/install.sh" "$DCO/"; for u in scripts bin; do ln -s "$DIR/$u" "$DCO/$u"; done
printf '# mine\n%s\n' "$(dcline "$DCO")" > "$DC/home2/.tmux.conf"
is "a plugin folder with a blank in its path, wired as this block wires: an ok config row" "1" \
   "$(env -u TMUX -u TMUX_PANE HOME="$DC/home2" XDG_BIN_HOME="$DBIN" \
        XDG_CONFIG_HOME="$DC/home2/.config" TMUX_TMPDIR="$DC/tmuxtmp" PATH="$DCP" \
        "$DCO/install.sh" --check 2>&1 | dcrows | grep -c -x 'ok config')"
rm -rf "$DH/.config"

# A config predating the precompute derives the dot and the banner at redraw time.
# tests/freeze-rig/gate.sh puts that at 336 pane visits against a 120 budget, so
# the doctor names it rather than leaving a freeze as the only symptom.
cp "$DH/.tmux.conf" "$DC/conf.bak"
dcout=$(dc "$DCP")
is "a config with no redraw formats is an ok formats row" "1" "$(dcrow "$dcout" "ok formats")"
# The plugin's own bar must pass the rule the doctor holds user configs to.
is "the plugin's bar walks no panes on redraw" "0" \
   "$(grep -c '#{P:' "$DIR/scripts/lib/statusbar.conf")"
# Five #{P:} walks per tab for the dot, and the banner as #{S:#{W:#{P:}}}, which
# is a whole-server walk per visible pane. Both shapes, one row.
printf '%s\n' \
  'set -g @catppuccin_window_text " #{?#{m:*needs-input*,#{P:#{@panestate} }},A,}"' \
  'set -g pane-border-format "#{?#{!=:#{S:#{W:#{?#{m:*needs-input*,#{P:#{@panestate} }},x,}}},},NEEDS YOU,}"' \
  >> "$DH/.tmux.conf"
dcout=$(dc "$DCP"); dcrc=$?
is "a pre-precompute config is a warn formats row" "1" "$(dcrow "$dcout" "warn formats")"
# The count, not the prose around it: dcrow exists a few lines up for that reason.
is "and it counts them" "1" "$(dcfound "$dcout" '2 formats ')"
cp "$DC/conf.bak" "$DH/.tmux.conf"
# The old tokens print as literal text now: the doctor points at the migration.
printf '%s\n' '# set -g status-right "#{agent_fleet}"' \
    '    # an indented comment: #{agent_where_path}' \
    'set -g status-right "#{agent_fleet}"' >> "$DH/.tmux.conf"
dcout=$(dc "$DCP")
is "a live #{agent_*} line is a warn tokens row, a commented one (indented too) is not" "1 1" \
   "$(dcrow "$dcout" "warn tokens") $(printf '%s\n' "$dcout" | grep -c 'tokens *1 lines')"
cp "$DC/conf.bak" "$DH/.tmux.conf"
# @cockpit_keep_swap_pane went with #223, and the doctor's row for it with #1372: a
# config that still sets it gets no options row and no line naming it. The formats
# row shows the doctor read that config.
printf '%s\n' 'set -g @cockpit_keep_swap_pane on' >> "$DH/.tmux.conf"
dcout=$(dc "$DCP")
is "a config still setting @cockpit_keep_swap_pane gets no options row (#1372)" "0" \
    "$(dcrow "$dcout" "warn options")"
is "and no doctor line names it" "0" "$(printf '%s\n' "$dcout" | grep -c keep_swap_pane)"
is "and the doctor still read that config: an ok formats row" "1" "$(dcrow "$dcout" "ok formats")"
cp "$DC/conf.bak" "$DH/.tmux.conf"
# The option name has to be a whole word. Without that the glob fires on any
# option whose name merely ends in one of these, and the row cries over a
# #{P:} walk the redraw path never sees.
printf '%s\n' 'set -g @my-window-status-format "#{P:#{@panestate} }"' >> "$DH/.tmux.conf"
dcout=$(dc "$DCP")
is "an unrelated option ending in a format name stays ok" "1" "$(dcrow "$dcout" "ok formats")"
cp "$DC/conf.bak" "$DH/.tmux.conf"
# tmux applies the XDG file second, so a walk there is the value that survives
# even when the wired file is the clean one. Reading only the wired file called
# this layout ok while the freeze was live.
mkdir -p "$DH/.config/tmux"
printf '%s\n' 'set -g pane-border-format "#{P:#{@panestate} }"' > "$DH/.config/tmux/tmux.conf"
dcout=$(dc "$DCP")
is "a walk in the unwired XDG config is still a warn row" "1" "$(dcrow "$dcout" "warn formats")"
is "and one walk reads as one format" "1" "$(dcfound "$dcout" '1 format ')"
# A dotfiles checkout symlinks the two paths together, and counting the file
# twice would report two walks for the one line it has.
rm -f "$DH/.config/tmux/tmux.conf"; ln -s "$DH/.tmux.conf" "$DH/.config/tmux/tmux.conf"
printf '%s\n' 'set -g pane-border-format "#{P:#{@panestate} }"' >> "$DH/.tmux.conf"
dcout=$(dc "$DCP")
is "a symlinked config pair counts its walk once" "1" "$(dcfound "$dcout" '1 format ')"
rm -rf "$DH/.config"; cp "$DC/conf.bak" "$DH/.tmux.conf"
# tmux joins a trailing backslash before expanding, so a wrapped format hides its
# walk from anything reading physical lines.
printf 'set -g pane-border-format "#{?pane_active,,\\\n#{P:#{@panestate} }}"\n' >> "$DH/.tmux.conf"
dcout=$(dc "$DCP")
is "a walk on a continuation line is still a warn row" "1" "$(dcrow "$dcout" "warn formats")"
# Wired is a line that runs this folder's cockpit.tmux, not one that names it (#1067).
dcwire() { printf '%s\n' "$1" > "$DH/.tmux.conf"; dcrow "$(dc "$DCP")" "$2 config"; }
is "a commented-out line is a fail config row" "1" "$(dcwire "# $(dcline "$DIR")" fail)"
is "another folder's line is a fail config row" "1" \
   "$(dcwire "run-shell '$DC/elsewhere/${DIR##*/}/cockpit.tmux'" fail)"
is "a bind that names the file is a fail config row" "1" \
   "$(dcwire "bind e new-window \"vi '$DIR/cockpit.tmux'\"" fail)"
is "the path in single quotes is an ok config row" "1" \
   "$(dcwire "run-shell '$DIR/cockpit.tmux'" ok)"
is "run -b with the path in double quotes is an ok config row" "1" \
   "$(dcwire "run -b \"$DIR/cockpit.tmux\"" ok)"
# An @plugin line for this folder with no tpm run line: a fail row whose fix names tpm.
printf "set -g @plugin 'o/%s'\n" "${DIR##*/}" > "$DH/.tmux.conf"; dcout=$(dc "$DCP")
is "a tpm @plugin line with no tpm run line is a fail config row, its fix naming tpm" "1|1" \
   "$(dcrow "$dcout" "fail config")|$(printf '%s\n' "$dcout" | grep -c 'a tpm @plugin line')"
# bootstrap.sh appends nothing beside another copy's line, so the fail row says which copy
# that line runs (#1067).
printf "run-shell '%s/elsewhere/%s/cockpit.tmux'\n" "$DC" "${DIR##*/}" > "$DH/.tmux.conf"
is "another folder's line: the fail config row names the folder that line runs" "1" \
   "$(dc "$DCP" | grep -cF "runs the copy in $DC/elsewhere/${DIR##*/}, not $DIR")"
unset -f dcwire
cp "$DC/conf.bak" "$DH/.tmux.conf"
dcout=$(env -u TMUX HOME="$DH" "$DIR/install.sh" --check --hooks 2>&1); dcrc=$?
is "--check runs alone: with --hooks it exits 2" "2" "$dcrc"
case "$dcout" in
    *"--check runs alone"*"usage: install.sh"*) ok "and says which flag it refused, with usage" ;;
    *) bad "and says which flag it refused, with usage" \
           "--check runs alone ... usage: install.sh" "$dcout" ;;
esac
rm -rf "$DC"
fi

bs() {                        # bs <args...> -- bootstrap.sh on the faked box
    env -u TMUX -u TMUX_PANE HOME="$BH" XDG_BIN_HOME="${BSBIN:-$BB}" \
        XDG_CONFIG_HOME="$BH/.config" TMUX_TMPDIR="$BS/tmuxtmp" \
        COCKPIT_GITHUB="$(file_url "$REL")" PATH="$BPATH" "$DIR/bootstrap.sh" "$@" </dev/null 2>&1
}
mkrel() {                     # mkrel [noasset]
    local a d
    rm -rf "$REL" "$BS/pack"; mkdir -p "$BS/pack"
    # revdiff is fetched on every run, so a release tree without it would fail them all.
    d="$REL/umputun/revdiff/releases/download/v1.13.0"; mkdir -p "$d"
    printf '#!/bin/sh\necho "version: 1.13.0"\n' > "$BS/pack/revdiff"; chmod +x "$BS/pack/revdiff"
    for a in linux_amd64 linux_arm64; do
        ( cd "$BS/pack" && tar -czf "$d/revdiff_1.13.0_$a.tar.gz" revdiff )
    done
    ( cd "$d" && sha256sum revdiff_1.13.0_*.tar.gz > revdiff_1.13.0_checksums.txt )
}
bssaid() {                    # bssaid <label> <literal line the freeze spells>
    case "$3" in
        *"$2"*) ok "$1" ;;
        *) bad "$1" "$2" "$3" ;;
    esac
}
bsnamed() {                   # bsnamed <config line>
    printf '# mine\n%s\n' "$1" > "$BH/.tmux.conf"; cp "$BH/.tmux.conf" "$BS/named.conf"
    bsout=$(bs)
    printf '%s|%s' "$(cmp -s "$BH/.tmux.conf" "$BS/named.conf" && echo same || echo changed)" \
        "$(printf '%s\n' "$bsout" |
           grep -cF "have   $BH/.tmux.conf line 2 names cockpit; run install.sh --check")"
}
eo_git() { git -c user.name=t -c user.email=t@e -c commit.gpgsign=false "$@"; }
eo_lf() { printf '%%if 1\nset -g @eo 1\n%%endif\n' > "$1/a.conf"; }
eo_cr() { printf '%%if 1\r\nset -g @eo 1\r\n%%endif\r\n' > "$1/a.conf"; }
eo_repo() {                   # <dir> [noattr] -- a.conf in LF, a PNG holding \r\n, a link
    mkdir -p "$1" && git init -q "$1" >/dev/null 2>&1 && eo_lf "$1" &&
    cp "$EO/png" "$1/i.png" && ln -s a.conf "$1/l" && git -C "$1" add a.conf i.png l || return 1
    [ "${2:-}" = noattr ] ||
        { printf '* text=auto\n' > "$1/.gitattributes" && git -C "$1" add .gitattributes; } ||
        return 1
    eo_git -C "$1" commit -q -m i
}
eo_chk() {                    # eo_chk [PATH] -- the doctor on the faked box
    env -u TMUX -u TMUX_PANE HOME="$EH" XDG_BIN_HOME="$EO/bin" XDG_CONFIG_HOME="$EH/.config" \
        TMUX_TMPDIR="$EO/tt" PATH="${1:-$EOPATH}" "$EOC/install.sh" --check 2>&1
}
eorow() { printf '%s\n' "$1" | sed -n 's/^\[ *\([a-z]*\) *\] *\([^ ]*\).*/\1 \2/p' |
    grep -c -x "$2"; }
eocrlf() { printf '%s|%s|%s' "$(eorow "$1" 'ok crlf')" "$(eorow "$1" 'warn crlf')" \
    "$(eorow "$1" 'fail crlf')"; }
eofix() { ( . "$DIR/scripts/lib/eol.sh" && eol_fix_cmd "$1" ); }
eocnt() { git -C "$1" ls-files --eol | grep -c 'w/crlf'; }
eo_bs() {                     # eo_bs <args...> -- bootstrap.sh on the faked box
    env -u TMUX -u TMUX_PANE HOME="$EH" XDG_BIN_HOME="$EO/bin" XDG_CONFIG_HOME="$EH/.config" \
        TMUX_TMPDIR="$EO/tt" COCKPIT_GITHUB="$(file_url "$EO/norel")" PATH="$EOPATH" \
        "$EOC/bootstrap.sh" "$@" </dev/null 2>&1
}
eo_sum() { ( cd "$1" && find . -path ./.git -prune -o -type f -print | LC_ALL=C sort |
    xargs sha256sum ); }
eosect() { printf '%s\n' "$1" | awk '/^== /{ f = ($0 == "== line endings =="); next } f && NF'; }
eonote() { eosect "$1" |
    grep -cxF "  CRLF   $2: 1 file git stores with LF; run $EOC/install.sh --check"; }
cl_box() {                    # <n> <folder name> -- a copy of the plugin and a home for it
    local p="$CL/p/$2" h="$CL/h$1" d
    mkdir -p "$p" "$h/bin" "$h/.tmux/plugins"
    for d in tpm tmux-sensible tmux-yank tmux; do
        mkdir -p "$h/.tmux/plugins/$d/.git"
    done
    cp "$DIR/bootstrap.sh" "$DIR/install.sh" "$DIR/cockpit.tmux" "$p/"
    for d in scripts examples bin; do ln -s "$DIR/$d" "$p/$d"; done
    printf '\ntmux set-option -g @cl_from %s\n' "$1" >> "$p/cockpit.tmux"
    printf '# mine\n' > "$h/.tmux.conf"
}
cl_env() {                    # <n> <command...> -- on the faked box, home h<n>
    local h="$CL/h$1"; shift
    env -u TMUX -u TMUX_PANE HOME="$h" XDG_BIN_HOME="$h/bin" XDG_CONFIG_HOME="$h/.config" \
        TMUX_TMPDIR="$CL/tmuxtmp" COCKPIT_GITHUB="$(file_url "$CLREL")" \
        PATH="$CL/shim:$SHIM:/usr/bin:/bin" "$@" </dev/null 2>&1
}
cl_load() {                   # <n> [socket n] -> <@cl_from>|<prefix w bindings>, h<n> sourced
    local h="$CL/h$1" s="cockpit-cl-$$-${2:-$1}"
    ( cd "$CL/wd" && HOME="$h" exec "$TMUX_REAL" -L "$s" -f /dev/null new-session -d -s t \
        -c "$CL/wd" 'exec sleep 300' ) >/dev/null 2>&1
    ( cd "$CL/wd" && exec "$TMUX_REAL" -L "$s" source-file "$h/.tmux.conf" ) >/dev/null 2>&1
    until_out '?*' "$TMUX_REAL" -L "$s" show-option -gqv @cl_from >/dev/null
    printf '%s|%s' "$("$TMUX_REAL" -L "$s" show-option -gqv @cl_from 2>/dev/null)" \
        "$("$TMUX_REAL" -L "$s" list-keys -T prefix w 2>/dev/null | grep -c cockpit-board)"
    "$TMUX_REAL" -L "$s" kill-server >/dev/null 2>&1
}
cl_ran() {                    # <home n> <socket n> -> <@cl_from>|<@cl_done>, h<n> sourced
    local h="$CL/h$1" s="cockpit-cl-$$-$2"
    ( cd "$CL/wd" && HOME="$h" exec "$TMUX_REAL" -L "$s" -f /dev/null new-session -d -s t \
        -c "$CL/wd" 'exec sleep 300' ) >/dev/null 2>&1
    ( cd "$CL/wd" && exec "$TMUX_REAL" -L "$s" source-file "$h/.tmux.conf" ) >/dev/null 2>&1
    until_out 1 "$TMUX_REAL" -L "$s" show-option -gqv @cl_done >/dev/null
    printf '%s|%s' "$("$TMUX_REAL" -L "$s" show-option -gqv @cl_from 2>/dev/null)" \
        "$("$TMUX_REAL" -L "$s" show-option -gqv @cl_done 2>/dev/null)"
    "$TMUX_REAL" -L "$s" kill-server >/dev/null 2>&1
}
cl_said() {                   # <label> <literal text> <output that must hold it>
    case "$3" in
        *"$2"*) ok "$1" ;;
        *) bad "$1" "$2" "$3" ;;
    esac
}
cl_said() {                   # <label> <literal text> <output that must hold it>
    case "$3" in
        *"$2"*) ok "$1" ;;
        *) bad "$1" "$2" "$3" ;;
    esac
}
tp_case() {
    local h="$TP/h$1" x="$TP/x$1" f='' e=(env -u TMUX -u TMUX_PANE -u XDG_CONFIG_HOME)
    mkdir -p "$h" "$x"
    case $3 in
        x) mkdir -p "$x/tmux"; f=$x/tmux/tmux.conf ;;
        config) mkdir -p "$h/.config/tmux"; f=$h/.config/tmux/tmux.conf ;;
    esac
    [ -z "$f" ] || { [ -z "${5:-}" ] || printf '%s\n' "$5"; } > "$f"
    [ "$4" = n ] || mkdir -p "$h/.tmux/plugins"
    [ "$2" = unset ] || e+=("XDG_CONFIG_HOME=$x")
    : > "$TP/git.log"; : > "$TP/git.log.cmd"
    ( cd "$TP" && "${e[@]}" HOME="$h" XDG_BIN_HOME="$h/bin" TMUX_TMPDIR="$TP" \
        COCKPIT_GITHUB="$(file_url "$TP/norel")" PATH="$TP/stub:/usr/bin:/bin" \
        "$DIR/bootstrap.sh" --yes </dev/null >/dev/null 2>&1 )
}
tp_got() { printf '%s|%s|%s' "$(grep -c '' "$TP/git.log")" \
    "$(sed 's|/[^/]*$||' "$TP/git.log" | sort -u | tr '\n' ' ')" \
    "$(grep -cE '^(fetch|pull|push|ls-remote|remote|submodule)$' "$TP/git.log.cmd")"; }
ps_opts() {                   # <socket> <folder> -> name=value per @cockpit option, folder as P
    local n v q; q=$(tq "$2"); q=${q#\'}; q=${q%\'}   # the folder as lib/fmt.sh's shq writes it
    "$TMUX_REAL" -L "$1" show-options -g 2>/dev/null | while read -r n _; do
        case $n in @cockpit_sweep_seq) continue ;; @cockpit*) ;; *) continue ;; esac
        v=$("$TMUX_REAL" -L "$1" show-options -gv "$n" 2>/dev/null)
        v=${v//"$q"/P}            # only that form: a value quoted another way stays unequal
        printf '%s=%s\n' "$n" "$v"
    done
}
ps_rename() {                 # <outer socket> <menu key> <prompt> <name>
    "$TMUX_REAL" -L "$1" send-keys -t o C-b a
    until_cap "$1" o '*Rename session*'
    "$TMUX_REAL" -L "$1" send-keys -t o "$2"
    until_cap "$1" o "*($3)*"
    "$TMUX_REAL" -L "$1" send-keys -t o C-u
    "$TMUX_REAL" -L "$1" send-keys -t o -l -- "$4"
    "$TMUX_REAL" -L "$1" send-keys -t o Enter
}
oh_box() {                    # <n> <folder name> -> a copy of the plugin, its conf line
    local p="$OH/p/$2" d
    [ -e "$p/cockpit.tmux" ] || {
        mkdir -p "$p"; cp "$DIR/cockpit.tmux" "$p/"
        for d in scripts examples bin; do ln -s "$DIR/$d" "$p/$d"; done
    }
    ( . "$DIR/scripts/lib/confline.sh"; cockpit_conf_line "$p" ) > "$OH/conf$1"
}
oh_server() {                 # <socket> <cockpit-tui path> -- a server with no client
    ( cd "$OH/wd" && exec env -u TMUX_COCKPIT_DIR -u TMUX -u TMUX_PANE COCKPIT_TUI_BIN="$2" \
        "$TMUX_REAL" -L "$1" -f /dev/null new-session -d -s t -x 120 -y 30 -c "$OH/wd" \
        'exec sleep 300' ) >/dev/null 2>&1
}
oh_attach() {                 # <socket> <client's socket>: a real client on <socket>
    ( cd "$OH/wd" && exec env -u TMUX_COCKPIT_DIR -u TMUX -u TMUX_PANE "$TMUX_REAL" -L "$2" \
        -f /dev/null new-session -d -s o -x 300 -y 32 -c "$OH/wd" \
        "TERM=xterm-256color exec $(tq "$TMUX_REAL") -L $1 attach -t t" ) >/dev/null 2>&1
    until_cap "$2" o '*[!\ ]*'
    until_out '?*' "$TMUX_REAL" -L "$1" list-clients -F '#{client_name}'
}
oh_load() {                   # <socket> <n>
    # From wd: a #( ) the load let run would run there, in this client's cwd.
    ( cd "$OH/wd" && exec "$TMUX_REAL" -L "$1" source-file "$OH/conf$2" ) >/dev/null 2>&1
    until_out '*@cockpit_click_line*' "$TMUX_REAL" -L "$1" list-keys -T root C-MouseDown3Pane
}
hk_load() {                   # <cockpit-tui>: the plugin loaded with it on a fresh server
    COCKPIT_TUI_BIN=$1 COCKPIT_NO_AUTOSTART=1 \
        fresh_server -L "$HK" -f /dev/null -- -d -s t -x 120 -y 30 -c "$HKD" 'exec sleep 300' &&
        "$TMUX_REAL" -L "$HK" run-shell "$(tq "$DIR/cockpit.tmux")" >/dev/null 2>&1
}
hk_hint() { "$TMUX_REAL" -L "$HK" show -gqv @cockpit_load_hint; }
fh_box() {                    # <name> -> a copy of the plugin in $FH/p/<name>, its full path
    local p="$FH/p/$1" d
    mkdir -p "$p"; cp "$DIR/cockpit.tmux" "$p/"
    for d in scripts examples bin; do ln -s "$DIR/$d" "$p/$d"; done
    (cd -P "$p" && pwd)
}
fh_conf() {                   # <n> <plugin folder> -> $FH/conf<n>, mouse on, the plugin's line
    { printf 'set -g mouse on\nset -g display-time 0\n'
      ( . "$DIR/scripts/lib/confline.sh"; cockpit_conf_line "$2" ); echo; } > "$FH/conf$1"
}
fh_outer() {                  # <outer socket> <command for its pane>: a real client's terminal
    ( cd "$FH/wd" && exec env -u TMUX_COCKPIT_DIR -u TMUX -u TMUX_PANE \
        COCKPIT_TUI_BIN="$FH/none/cockpit-tui" "$TMUX_REAL" -L "$1" -f /dev/null \
        new-session -d -s o -x 300 -y 30 -c "$FH/wd" "TERM=xterm-256color exec $2" ) \
        >/dev/null 2>&1
}
fh_in() {                     # <n> -> the inner tmux's argv start, quoted for a pane's sh
    printf '%s -L cockpit-fh-%s-%s' "$(tq "$TMUX_REAL")" "$$" "$1"
}
fh_cap() { "$TMUX_REAL" -L "$1" capture-pane -p -J -t o 2>/dev/null | grep -cF -- "$2"; }
fh_log() {                    # <n> <text> -> how many shown messages carry the text
    "$TMUX_REAL" -L "cockpit-fh-$$-$1" show-messages 2>/dev/null | grep -v ' command: ' |
        grep -cF -- " $2"
}
fh_reloaded() {               # <n> <hint count> -> 1 once the reload's binding has spoken
    # The load's own dmsg puts the hint in the log as well, so the binding's turn is the
    # count reaching <hint count>, or a "config reloaded" in the log.
    [ "$(fh_log "$1" "$fh_want")" -ge "$2" ] || [ "$(fh_log "$1" 'config reloaded')" -ge 1 ] &&
        echo 1
}
fh_hook() {                   # <n> -> 1 while the one-shot is armed, 0 once it is gone
    "$TMUX_REAL" -L "cockpit-fh-$$-$1" show-hooks -g 2>/dev/null |
        grep -c '^client-session-changed\[10\]'
}
pre_load() {                  # <mode> [<@cockpit_menu_key>]: the plugin loaded on a fresh server with no client
    printf '%s' "$1" > "$PRED/mode"
    COCKPIT_TUI_BIN="$PRED/ct" COCKPIT_NO_AUTOSTART=1 \
        fresh_server -L "$PREL" -f /dev/null -- -d -s t -x 120 -y 30 -c "$PRED" 'exec sleep 300' &&
        { [ $# -lt 2 ] || "$TMUX_REAL" -L "$PREL" set-option -g @cockpit_menu_key "$2"; } &&
        "$TMUX_REAL" -L "$PREL" run-shell "$(tq "$DIR/cockpit.tmux")" >/dev/null 2>&1
}
pre_hint() { "$TMUX_REAL" -L "$PREL" show -gqv @cockpit_load_hint; }
pre_hook() {                  # 1 while the one-shot is armed, 0 once it is gone
    "$TMUX_REAL" -L "$PREL" show-hooks -g 2>/dev/null | grep -c '^client-session-changed\[10\]'
}
pre_dec() { "$TMUX_REAL" -L "$PREL" show -gqv @cockpit_restore_decided; }
pre_log() {                   # how many shown messages carry the line
    "$TMUX_REAL" -L "$PREL" show-messages 2>/dev/null | grep -v ' command: ' | grep -cF -- " $pre_want"
}
pre_attach() {                # a real client: an outer server's pane attaches to the server
    fresh_server -L "$PREO" -f /dev/null -- -d -s o -x 300 -y 30 -c "$PRED" \
        "TERM=xterm-256color exec $(tq "$TMUX_REAL") -L $PREL attach -t t" &&
        until_out '?*' "$TMUX_REAL" -L "$PREL" list-clients -F '#{client_name}'
}
kl_listen() { grep -c -- "/$KL\$" /proc/net/unix; }
kl_load() {                   # <owned|noted>: reached|<socket file>|<listeners> after the load
    local i
    rm -rf -- "$KLD/at" "$KLD/go" "$KLD/done"
    printf '%s' "$1" > "$KLD/mode"
    PATH="$KLD/b:$PATH" COCKPIT_TUI_BIN="$KLD/ct" \
        fresh_server -L "$KL" -f /dev/null -- -d -s t -x 120 -y 30 -c "$KLD" 'exec sleep 300' ||
        return 1
    [ "$1" = noted ] || "$TMUX_REAL" -L "$KL" set-option -g @cockpit_jump_bound F12
    "$TMUX_REAL" -L "$KL" run-shell -b \
        "trap '' TERM; $(tq "$DIR/cockpit.tmux"); : > $(tq "$KLD/done")" >/dev/null 2>&1
    for ((i = 0; i < 300; i++)); do [ -d "$KLD/at" ] && break; sleep 0.1; done
    "$TMUX_REAL" -L "$KL" kill-server >/dev/null 2>&1
    rm -f "$SOCKDIR/$KL"
    : > "$KLD/go"
    for ((i = 0; i < 300; i++)); do [ -e "$KLD/done" ] && break; sleep 0.1; done
    until_out 0 kl_listen
    printf '%s|%s|%s' "$([ -d "$KLD/at" ] && echo reached || echo 'not reached')" \
        "$([ -e "$SOCKDIR/$KL" ] && echo 'socket file' || echo 'no socket file')" "$(kl_listen)"
}
lh_home() {                   # <name> [settings.json to copy]: $LHD/<name>, a HOME with a .claude
    mkdir -p "$LHD/$1/.claude"
    [ $# -lt 2 ] || cp "$2" "$LHD/$1/.claude/settings.json"
}
lh_set() { printf '%s/%s/.claude/settings.json' "$LHD" "$1"; }
lh_acct() {                   # <HOME name> <account> [settings.json to copy]: an account folder
    mkdir -p "$LHD/$1/.claude-$2"
    [ $# -lt 3 ] || cp "$3" "$LHD/$1/.claude-$2/settings.json"
    printf '%s\t%s\n' "$2" "$LHD/$1/.claude-$2" >> "$LHD/$1/dirs"
}
lh_load() {                   # <HOME> [<board>]: one load of the plugin on a fresh server
    HOME=$1 COCKPIT_TUI_BIN=${2:-$LHD/ct} COCKPIT_NO_AUTOSTART=1 PATH=${LH_PATH:-$PATH} \
        CLAUDE_CONFIG_DIR=${LH_CFG:-} \
        fresh_server -L "$LH" -f /dev/null -- -d -s t -x 120 -y 30 -c "$LHD" 'exec sleep 300' &&
        "$TMUX_REAL" -L "$LH" run-shell "$(tq "${LH_PLUGIN:-$DIR}/cockpit.tmux")" >/dev/null 2>&1
}
lh_hint() { "$TMUX_REAL" -L "$LH" show -gqv @cockpit_load_hint; }
lh_hook() {                   # 1 while the one-shot is armed
    "$TMUX_REAL" -L "$LH" show-hooks -g 2>/dev/null | grep -c '^client-session-changed\[10\]'
}
cr_repo() {   # <name>: a fresh repo at $CRD/<name>, its filter's marker $CRD/<name>.ran
    local r=$CRD/$1
    git init -q "$r" && printf 'one\n' > "$r/f" && git -C "$r" add f &&
        git -C "$r" -c user.name=t -c user.email=t@t -c commit.gpgsign=false commit -q -m one &&
        git -C "$r" config filter.mark.clean "touch $(tq "$r.ran"); cat" &&
        printf 'f filter=mark\n' > "$r/.gitattributes" && printf 'two\n' > "$r/f"
}
cr_gs() {   # <bin> <repo>: git.sh's git diff there, with <bin> first on PATH
    ( PATH="$CRD/$1:$PATH"; . "$DIR/scripts/lib/git.sh"; git -C "$CRD/$2" diff > /dev/null; echo "rc=$?" ) 2>&1
}
ur_plan() { env -u TMUX -u TMUX_PANE HOME="$URD" XDG_STATE_HOME="$URD/state" COCKPIT_TMUX="$1" \
    "$COCKPIT_TUI_BIN" layout plan latest 2>&1; }
ur_poll() {                   # <case pattern>: a poller whose tmux removes itself after a call the
    # pattern matches, once drop exists; sets UR_GONE, its stderr in $URD/poll.err
    printf '#!/bin/sh\n%s -L %s "$@"; rc=$?\ncase " $* " in %s) [ ! -e %s ] || rm -f "$0" ;; esac\nexit $rc\n' \
        "$(tq "$TMUX_REAL")" "$URS" "$1" "$(tq "$URD/drop")" > "$URD/gone-tmux"
    chmod +x "$URD/gone-tmux"; rm -f "$URD/drop"
    "$TMUX_REAL" -L "$URS" set-option -gu @cockpit_poll_pid \; set-option -gu @cockpit_poll_err >/dev/null 2>&1
    env -u TMUX -u TMUX_PANE HOME="$URD" XDG_STATE_HOME="$URD/state" COCKPIT_TMUX="$URD/gone-tmux" \
        "$COCKPIT_TUI_BIN" poll </dev/null >/dev/null 2>"$URD/poll.err" &
    local p=$! ps i; ps=$(pid_start "$p")
    for ((i = 0; i < 50; i++)); do
        [ "$("$TMUX_REAL" -L "$URS" show-option -gqv @cockpit_poll_pid 2>/dev/null)" = "$p" ] && break
        sleep 0.1
    done
    : > "$URD/drop"
    UR_GONE=live
    for ((i = 0; i < 60; i++)); do
        kill -0 "$p" 2>/dev/null || { UR_GONE=gone; break; }
        sleep 0.1
    done
    [ "$UR_GONE" = gone ] || pid_sig KILL "$p" "$ps" >/dev/null
    wait "$p" 2>/dev/null
}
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
    "$TMUX_REAL" -L "$WCS" set-option -p -t "$wc_p" @cockpit_session "21690000-0000-4000-8000-00000000000$wc_n"
    wc_n=$((wc_n + 1))
done
"$TMUX_REAL" -L "$WCS" set-option -p -t s:0.5 @cockpit_cfg "$WCD/h/.claude-alt"
"$TMUX_REAL" -L "$WCS" set-option -p -t s:0.7 @cockpit_cfg "$WCD/h/.claude-alt"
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
is "#2169: a claude that a sh wrapper started is saved with its session and flags, and a note naming the wrapper" \
   "${wc_id}0|--add-dir $WCD/w|its wrapper wrap-sh" "$(wc_run 0)"
is "#2169: a claude whose wrapper set variables is saved with a note naming them, and no value in the save" \
   "${wc_id}1|--add-dir $WCD/w|its wrapper wrap-env,the env ZZ_WRAP_KEY, ZZ_WRAP_MODEL|0" \
   "$(wc_run 1)|$(grep -c zz2169value "$wc_f")"
is "#2169: a codex that runs a claude is saved as a shell, as its first agent is not Claude Code" \
   "null|saved" "$(wc_run 2)|${wc_out%% *}"
is "#2169: a plain claude is saved with its session and flags, and no note" \
   "${wc_id}3|--add-dir $WCD/w|" "$(wc_run 3)"
is "#2169: a claude tmux names by another argv0 is its own foreground job, so no wrapper is noted" \
   "${wc_id}4|--add-dir $WCD/w|" "$(wc_run 4)"
is "#2169: a wrapper's CLAUDE_CONFIG_DIR is no loss when the save holds the config, so the note leaves it out" \
   "${wc_id}5|--add-dir $WCD/w|its wrapper wrap-cfg" "$(wc_run 5)"
is "#2512: a claude an alias started is saved with a note naming the variables its shell lacks, and no value in the save" \
   "${wc_id}6|--add-dir $WCD/w|the env ANTHROPIC_BASE_URL, ZZ2512_OTHER|0" \
   "$(wc_run 6)|$(grep -c zz2512 "$wc_f")"
is "#2512: a claude env VAR=x started is noted by name, without CLAUDE_CONFIG_DIR when the save holds the config" \
   "${wc_id}7|--add-dir $WCD/w|the env ANTHROPIC_MODEL" "$(wc_run 7)"
is "#2512: a claude typed plainly in its shell gets no note, as the names a shell sets are left out" \
   "${wc_id}8|--add-dir $WCD/w|" "$(wc_run 8)"
is "#2512: a claude typed with another TERM gets no note, as tmux sets TERM in each new pane" \
   "${wc_id}9|--add-dir $WCD/w|" "$(wc_run 9)"
"$TMUX_REAL" -L "$WCS" kill-server >/dev/null 2>&1
fi

nc_cwd() {
    python3 -I -c 'import json, sys
w = json.load(open(sys.argv[1]))["sessions"][0]["windows"][int(sys.argv[2])]
print(json.dumps(w["panes"][0]["cwd"]))' "$nc_f" "$1" 2>&1
}
as_tm() { "$TMUX_REAL" -L "$ASS" "$@"; }
as_saves() { XDG_STATE_HOME="$ASD/state" "$COCKPIT_TUI_BIN" layout list | grep -c .; }
as_runs() { grep -c "^layout save --auto ${1:-event}\$" "$ASD/log"; }   # [trigger]: its save runs
as_last() { as_tm show -gqv @cockpit_layout_last | cut -f2-; }   # the record's trigger and outcome
as_hooks() {                  # each of the five events whose [10] hook is a bump's run, =its bump
    { as_tm show-hooks -g; as_tm show-hooks -gw; } 2>/dev/null |
        sed -nE 's/^(window-linked|window-unlinked|after-split-window|pane-exited|after-kill-pane)\[10\] run-shell -C "#\{(@cockpit_layout_bump(_exit)?)\}"$/\1=\2/p' |
        sort | tr '\n' ' '
}
as_bump() { as_tm show -gqv @cockpit_layout_bump; }
as_bumpx() { as_tm show -gqv @cockpit_layout_bump_exit; }
as_newest() { XDG_STATE_HOME="$ASD/state" "$COCKPIT_TUI_BIN" layout list | head -1 | cut -f1; }
as_seq() { as_tm show -gqv @cockpit_layout_seq; }
as_sess() {                   # <session id> <event> [key:value]: one hook payload through agent-state session
    feed "$(printf '{"session_id":"%s","cwd":"%s","hook_event_name":"%s"%s}' \
        "$1" "$ASD/w" "$2" "${3:+,$3}")"$'\n' \
        env -u CLAUDE_CONFIG_DIR HOME="$ASD/h" TMUX="$SOCKDIR/$ASS,0,0" \
            "$DIR/scripts/agent-state" session "$as_pane" 2>&1
}
as_stop() {                   # <session id>: one Stop payload through agent-state sub-reconcile
    feed "$(printf '{"session_id":"%s","cwd":"%s","hook_event_name":"Stop","stop_hook_active":false}' \
        "$1" "$ASD/w")"$'\n' \
        env -u CLAUDE_CONFIG_DIR HOME="$ASD/h" TMUX="$SOCKDIR/$ASS,0,0" TMUX_PANE="$as_pane" \
            XDG_STATE_HOME="$ASD/rg" "$DIR/scripts/agent-state" sub-reconcile 2>&1
}
as_settle() {                 # <tmux command...>: the command, and the save run its change makes
    : > "$ASD/log"
    as_tm "$@"
    until_out 1 as_runs
}
as_event() {                  # <row> <trigger> <tmux command...>: the change makes one save run, by it
    : > "$ASD/log"
    as_tm "${@:3}" >/dev/null 2>&1
    until_out 1 as_runs "$2"
    is "$1" "1|1" "$(grep -c '^layout save ' "$ASD/log")|$(as_runs "$2")"
}
as_ms() { echo $(( $(date "$@" +%s%N) / 1000000 )); }    # [date's options]: the time in ms
as_gap() {
    local ms=$(( ${1%%-*} - as_t0 ))
    if [ "$ms" -ge 1000 ] && { [ -z "${2:-}" ] || [ "$ms" -lt "$2" ]; }; then echo 1
    else echo "as_save - as_t0 is $ms ms"; fi
}
lt_tm() { "$TMUX_REAL" -L "$LTS" "$@"; }
lt_once() {                   # [NAME=value...]: one tick of the poller; its exit code
    "${lt_env[@]}" "$@" timeout 20 "$COCKPIT_TUI_BIN" poll --once \
        </dev/null >/dev/null 2>&1
    echo $?
}
lt_list() { XDG_STATE_HOME="$LTD/state" "$COCKPIT_TUI_BIN" layout list 2>/dev/null; }
lt_saves() { lt_list | grep -c .; }
lt_last() { lt_tm show -gqv @cockpit_layout_last; }
lt_win() { lt_tm new-window -d -t t: -c "$LTD/w" 'exec sleep 300'; }
lt_ago() { lt_tm set -g @cockpit_layout_last "$(( $(date +%s) - $1 ))"$'\tevent\tsaved x'; }
lt_saved() {                  # <row>: the tick saved one more, by the timer, and recorded it
    local n rc; n=$(lt_saves); lt_win
    rc=$(lt_once)
    is "$1" "0|$((n + 1))|timer	saved $(lt_list | head -1 | cut -f1)" \
       "$rc|$(lt_saves)|$(lt_last | cut -f2-)"
}
lt_none() {                   # <row> [NAME=value...]: the tick saved nothing, and the record stays
    local n r; n=$(lt_saves); r=$(lt_last); lt_win
    is "$1" "0|$n|$r" "$(lt_once "${@:2}")|$(lt_saves)|$(lt_last)"
}
rp() { "$TMUX_REAL" -L "$RPS" "$@"; }
rp_put() { cp "$COCKPIT_TUI_BIN" "$1.new" && mv -f "$1.new" "$1"; }   # <file>: a new board there, a new inode
rp_sweep() {                  # <board to run> [<COCKPIT_TUI_BIN>]: a sweep, as agent-state runs it
    env -u COCKPIT_NO_AUTOSTART -u TMUX_PANE TMUX="$SOCKDIR/$RPS,0,0" HOME="$RPD/h" \
        XDG_STATE_HOME="$RPD/state" COCKPIT_TUI_BIN="${2:-$1}" "$1" state sweep </dev/null >/dev/null 2>&1
}
rp_slot() { rp show-option -gqv "${1:-@cockpit_poll_pid}"; }
rp_key() { rp show-options -g | sed -n 's/^@cockpit_poll_pid_\([0-9][0-9]*\) .*/\1/p' | head -n 1; }
rp_live() { [ "$(cat "/proc/$1/comm" 2>/dev/null)" = cockpit-poll ] && echo yes || echo no; }   # <pid>
rp_up() { rp_live "$(rp_slot "$@")"; }   # [<slot>]: yes while the slot names a live poller
rp_fifo() {                   # <pid> <0 or key>: yes when one of its fds is that wake FIFO
    local f w; w="$RPD/state/tmux-cockpit/wake/$(rp display -p '#{pid}').$2"
    [ -p "$w" ] || { echo no; return; }
    for f in /proc/"$1"/fd/*; do [ "$w" -ef "$f" ] && { echo yes; return; }; done
    echo no
}
rp_new() { [ -n "$1" ] && [ "$1" != "$2" ] && echo new || echo "same [$1]"; }   # <now> <before>
semi_load() {                 # <name> <the key as argv spells it>: a fresh server, one load
    fresh_server -L "$semi_s" -f /dev/null -- -d -s t -x 120 -y 30 -c "$SEMI" || return 1
    "$TMUX_REAL" -L "$semi_s" set -g @cockpit_bg_poll off >/dev/null 2>&1
    "$TMUX_REAL" -L "$semi_s" set -g "@cockpit_$1_key" "$2" >/dev/null 2>&1
    reload_on "$semi_s"
}
semi_get() { "$TMUX_REAL" -L "$semi_s" -f /dev/null "$@" 2>&1; }
soff_get() { "$TMUX_REAL" -L "$1" -f /dev/null list-keys -T prefix -F '#{key_command}' "$2" 2>&1; }
soff_move() {                 # <name> <the key as argv spells it> [the second load's command]
    fresh_server -L "$soff_s" -f /dev/null -- -d -s t -x 120 -y 30 -c "$SOFF" || return 1
    "$TMUX_REAL" -L "$soff_s" -f /dev/null set -g @cockpit_bg_poll off >/dev/null 2>&1
    "$TMUX_REAL" -L "$soff_s" -f /dev/null set -g "@cockpit_$1_key" "$2" >/dev/null 2>&1
    reload_on "$soff_s" || return 1
    "$TMUX_REAL" -L "$soff_s" -f /dev/null bind-key -T prefix F9 display-message x >/dev/null 2>&1
    "$TMUX_REAL" -L "$soff_s" -f /dev/null set -g "@cockpit_$1_key" j >/dev/null 2>&1
    reload_on "$soff_s" ${3:+"$3"}
}
rf_get() { "$TMUX_REAL" -L "$rf_s" -f /dev/null "$@" 2>&1; }
rf_menu() { rf_get list-keys -T prefix -F '#{key_command}' a; }
rf_conf() {                   # <socket> <name> <the value as tmux.conf spells it>
    printf 'set -g @cockpit_%s_key %s\n' "$2" "$3" > "$RF/keys.conf"
    "$TMUX_REAL" -L "$1" -f /dev/null source-file "$RF/keys.conf" >/dev/null 2>&1
}
rf_load() {                   # <name> <spelling> [a record planted first]: fresh server, one load
    fresh_server -L "$rf_s" -f /dev/null -- -d -s t -x 120 -y 30 -c "$RF" || return 1
    "$TMUX_REAL" -L "$rf_s" -f /dev/null set -g @cockpit_bg_poll off >/dev/null 2>&1
    rf_conf "$rf_s" "$1" "$2"
    [ -z "${3:-}" ] || rf_get set -g "@cockpit_$1_bound" "$3" >/dev/null
    reload_on "$rf_s"
}
rf_load_with() {              # <name> <spelling> <an option set on first, or ->: one load
    fresh_server -L "$rf_s" -f /dev/null -- -d -s t -x 120 -y 30 -c "$RF" || return 1
    "$TMUX_REAL" -L "$rf_s" -f /dev/null set -g @cockpit_bg_poll off >/dev/null 2>&1
    [ "$3" = - ] || rf_get set -g "$3" on >/dev/null
    rf_conf "$rf_s" "$1" "$2"
    reload_on "$rf_s"
}
rf_stock() {                  # <key> -> tmux's own command for it, or its error
    "$TMUX_REAL" -L "$rf_st" -f /dev/null list-keys -T prefix -F '#{key_command}' "$1" 2>&1
}
rf_up() {                     # a server with a client on it -> 0 once the client is there
    ( cd "$RF" && exec env -u TMUX_COCKPIT_DIR -u TMUX -u TMUX_PANE "$TMUX_REAL" -L "$rf_m" \
        -f /dev/null new-session -d -s t -x 120 -y 30 -c "$RF" 'exec sleep 300' ) >/dev/null 2>&1
    "$TMUX_REAL" -L "$rf_m" -f /dev/null set -g mouse on \; \
        set -g @cockpit_bg_poll off >/dev/null 2>&1
    ( cd "$RF" && exec env -u TMUX_COCKPIT_DIR -u TMUX -u TMUX_PANE "$TMUX_REAL" -L "$rf_o" \
        -f /dev/null new-session -d -s o -x 300 -y 32 -c "$RF" \
        "TERM=xterm-256color exec $(tq "$TMUX_REAL") -L $rf_m attach -t t" ) >/dev/null 2>&1
    until_cap "$rf_o" o '*[!\ ]*' &&
        until_out '?*' "$TMUX_REAL" -L "$rf_m" -f /dev/null list-clients -F '#{client_name}'
}
rf_said() {                   # <name> <text> -> how many logged messages are <text>
    until_out "*$1 stays unbound*" "$TMUX_REAL" -L "$rf_m" -f /dev/null show-messages
    "$TMUX_REAL" -L "$rf_m" -f /dev/null show-messages 2>/dev/null | grep -v ' command: ' |
        grep -cF -- " $2"
}
dm_up() {                     # <n> [new-session command] -> a server, a client on it
    # Wide enough by construction: a message wider than the client is cut. The longest
    # text here is the board's note for a missing binary: a sentence, a name past the
    # scratch folder's own path, and lib/tui.sh's fix (#1739).
    local s="cockpit-dm-$$-$1" o="cockpit-dmo-$$-$1" w=$(( ${#DM} + 200 ))
    ( cd "$DM/wd" && exec env -u TMUX_COCKPIT_DIR -u TMUX -u TMUX_PANE "$TMUX_REAL" -L "$s" \
        -f /dev/null new-session -d -s t -x "$w" -y 10 -c "$DM/wd" "${2:-exec sleep 300}" \
        ) >/dev/null 2>&1
    "$TMUX_REAL" -L "$s" set -g display-time 0 \; set -g status-left '' \; \
        set -g status-right '' >/dev/null 2>&1
    ( cd "$DM/wd" && exec env -u TMUX_COCKPIT_DIR -u TMUX -u TMUX_PANE "$TMUX_REAL" -L "$o" \
        -f /dev/null new-session -d -s o -x "$w" -y 12 -c "$DM/wd" \
        "TERM=xterm-256color exec $(tq "$TMUX_REAL") -L $s attach -t t" ) >/dev/null 2>&1
    until_cap "$o" o '*[!\ ]*'
    until_out '?*' "$TMUX_REAL" -L "$s" list-clients -F '#{client_name}'
}
dm_drawn() {                  # <n> <text> -> 1 once the client's status line draws <text>
    local o="cockpit-dmo-$$-$1" i
    for ((i = 1; i <= POLLS; i++)); do
        "$TMUX_REAL" -L "$o" capture-pane -p -t o | grep -qF -- "$2" && { echo 1; return; }
        sleep 0.1
    done
    echo 0
}
dm_line() {                   # <n> <text> -> 1 once the client's last line is <text>
    local o="cockpit-dmo-$$-$1" i l
    for ((i = 1; i <= POLLS; i++)); do
        l=$("$TMUX_REAL" -L "$o" capture-pane -p -t o | tail -1)
        l=${l%"${l##*[! ]}"}
        [ "$l" = "$2" ] && { echo 1; return; }
        sleep 0.1
    done
    echo 0
}
dm_down() {
    "$TMUX_REAL" -L "cockpit-dmo-$$-$1" kill-server >/dev/null 2>&1
    "$TMUX_REAL" -L "cockpit-dm-$$-$1" kill-server >/dev/null 2>&1
}
dm_tmux() {                   # <n> <command...> with TMUX on server <n>, from wd
    local n=$1; shift
    ( cd "$DM/wd" && TMUX="$SOCKDIR/cockpit-dm-$$-$n,0,0" exec "$@" ) >/dev/null 2>&1
}
dm_note() {                   # <n> <case> <want>: name the agent w<n>, deliver, read the line
    "$TMUX_REAL" -L "$dm_s" set-option -p -t "$dm_p" @cockpit_title "w$1" >/dev/null 2>&1
    printf '## src.go:%s (+)\n> foo\nDM fix\n\n' "$1" > "$DM/jstore$1"
    dm_tmux 6 "$DIR/scripts/tmux-review" --deliver "$dm_c" "$dm_p" "$DM/jstore$1"
    local want="cockpit: review pasted into t:0 · w$1 · ↵ sends it$3" got
    dm_line 6 "$want" >/dev/null
    got=$("$TMUX_REAL" -L "cockpit-dmo-$$-6" capture-pane -p -t o | tail -1)
    is "the notice names the bound jump key: $2" "$want" "${got%"${got##*[! ]}"}"
}
dm_scan() {                   # <file...> -> file:line of each display-message not via dmsg
    awk '
        BEGIN {
            ver = " \"tmux-cockpit needs tmux 3.8 or newer (found $tmux_version);"
            ver = ver " bootstrap.sh builds it\""
            dm = " \"$@\" \"${t//#/##}\""
        }
        FNR == 1 { buf = "" }
        { if (buf == "") start = FNR }
        /\\$/ { buf = buf substr($0, 1, length($0) - 1) " "; next }
        { l = buf $0; buf = "" }
        l ~ /^[ \t]*#/ || l !~ /display-message/ { next }
        {
            n = split(l, seg, /display-message/)
            for (i = 2; i <= n; i++) {
                c = seg[i]
                if (c ~ /^[^"'\''$]*[ \t]-p([ \t]|$)/) continue
                if (FILENAME == "cockpit.tmux" && c == ver) continue
                if (FILENAME == "scripts/lib/fmt.sh" && c == dm) continue
                # \173 is an open brace, written so: only.sh and par.sh hoist this function
                # by counting its braces, and the count must close with it (#1103).
                if (c ~ /(^|[^\\])\$[A-Za-z_\173(@*0-9#!?]/) { print FILENAME ":" start; break }
            }
        }
    ' "$@"
}
dm_plant() {                  # <case> <path> < text
    mkdir -p "$DM/pl/$1/$(dirname "$2")"; cat > "$DM/pl/$1/$2"
}
dm_vp() {                     # <case> <the call's text after display-message> [path]
    printf '    tmux display-message %s\n' "$2" | dm_plant "$1" "${3:-cockpit.tmux}"
}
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

drg_send() { "$TMUX_REAL" -L "$OUTER" send-keys -t "$OP" -H $1 >/dev/null 2>&1; }
drg_sgr() { printf '\033[<%s;%s;%s%s' "$@" | od -An -tx1 | tr -s ' \n' ' '; }
drg_act() { "$TMUX_REAL" -L "$INNER" display-message -p -t t:DRAGWIN '#{pane_id}'; }
drg_rx() { "$TMUX_REAL" -L "$INNER" capture-pane -p -J -t "$P2" | tr -d '\n'; }
drg_new() { local a; a=$(drg_rx); printf '%s' "${a#"$DRX"}"; }   # echoed since DRX
drg_sync() {
    "$TMUX_REAL" -L "$INNER" set -g @drg_sync 0 >/dev/null 2>&1
    "$TMUX_REAL" -L "$OUTER" send-keys -t "$OP" F12 >/dev/null 2>&1
    until_out 1 "$TMUX_REAL" -L "$INNER" show -gv @drg_sync
}
drg_arm() {
    local i
    drg_send "$(drg_sgr 0 2 "$SROW" M) $(drg_sgr 32 3 "$SROW" M)"
    until_cap "$OUTER" "$OP" '*RDY*' || return 1
    drg_send "$(drg_sgr 0 40 "$((SROW / 2))" m)"        # inside the popup, centred
    until_cap "$OUTER" "$OP" '*ATE*' || return 1
    "$TMUX_REAL" -L "$INNER" display-popup -C -c "$IC" >/dev/null 2>&1
    for i in $(seq 1 40); do
        case "$("$TMUX_REAL" -L "$OUTER" capture-pane -p -t "$OP")" in
            *ATE*) sleep 0.1 ;; *) return 0 ;;    # its text, drawn with or without a border
        esac
    done
    return 1
}
pnl() { "$TMUX_REAL" -L "$PNL" "$@"; }
pnl_tab() { pnl display-message -p -t "t:$1" '#{E:@cockpit_label}'; }
pnl_border() { pnl display-message -p -t "$1" '#{E:pane-border-format}' | plain; }
lr() { "$TMUX_REAL" -L "$LR" "$@"; }
lr_tui() { COCKPIT_TMUX="$TMUX_REAL -L $LR" "$COCKPIT_TUI_BIN" "$@" 2>/dev/null; }
lr_tab() { lr display-message -p -t "$1" '#{E:@cockpit_label}'; }
lr_border() { lr display-message -p -t "$1" '#{E:pane-border-format}' | plain; }
lr_json() {                   # <pane>: the board's title for it, off --json
    lr_tui --json | awk -v p="\"id\": \"$1\"" \
        'index($0, p) {f=1} f && /"title"/ {sub(/.*"title": "/, ""); sub(/",$/, ""); print; f=0}'
}
lr_wd() { local w; w=$(lr_tui workdir "$1"); printf '%s' "${w##*/}"; }
lr_on() { case "$2" in *"$1"*) printf on ;; *) printf off ;; esac; }
tap() {                       # <col> <row>: a press, then its release
    # shellcheck disable=SC2046  # the hex bytes are meant to split
    "$TMUX_REAL" -L "$TO" send-keys -t o \
        -H $(printf '\033[<0;%s;%sM\033[<0;%s;%sm' "$1" "$2" "$1" "$2" | od -An -tx1)
}
top() { "$TMUX_REAL" -L "$PO" capture-pane -p -e -t o | head -1; }
until_top() {                 # <glob>: the top line, with escapes, matches
    local i
    for i in $(seq 1 "$POLLS"); do
        # shellcheck disable=SC2254
        case "$(top)" in $1) return 0 ;; esac
        sleep 0.1
    done
    return 1
}
ed_run() { : > "$RT/log"
    env COCKPIT_TUI_BIN="$OPTUI" PATH="$RT" HOME="$RN" TMUX_LOG="$RT/log" CLICK_DIR="$RN" \
        CLICK_LINE="f.txt" VISUAL=zzstub-visual EDITOR= "$@" \
        "$DIR/scripts/tmux-open-path" --pick c1 %1 </dev/null >/dev/null 2>&1
    cat "$RT/log"; }
pk() { "$TMUX_REAL" -L "$PS" list-keys -T prefix 2>/dev/null | awk -v k="$1" '$4==k'; }
sc_open() {
    mkfifo "$SCD/$1" && "$TMUX_REAL" -L "$SC" -C attach -t a <> "$SCD/$1" >/dev/null 2>&1 &
}
sc_where() {                  # -> "A=<session> B=<session>"
    "$TMUX_REAL" -L "$SC" list-clients -F '#{client_name} #{client_session}' 2>/dev/null \
        | awk -v a="$SCA" '{ print ($1 == a ? "A" : "B") "=" $2 }' | sort | tr '\n' ' '
}
sc_run() { env TMUX="$SOCKDIR/$SC,0,0" COCKPIT_LOG="$SCD/log" "$@" </dev/null >/dev/null 2>&1; }
sc_home() { for c in "$SCA" "$SCB"; do "$TMUX_REAL" -L "$SC" switch-client -c "$c" -t a; done \
    >/dev/null 2>&1; }
sc_keys() { for k in u w r; do "$TMUX_REAL" -L "$SC" list-keys -T prefix "$k" 2>/dev/null \
    | grep -c "#{client_name}"; done | tr '\n' ' '; }
ak() { "$TMUX_REAL" -L "$PA" list-keys -T prefix 2>/dev/null | awk -v k="${1:-a}" '$4==k'; }
gb_load() { reload_on "$GB"; }
gb_set() {                    # <name> <key|unset>
    if [ "$2" = unset ]; then "$TMUX_REAL" -L "$GB" set -gu "@cockpit_$1_key"
    else "$TMUX_REAL" -L "$GB" set -g "@cockpit_$1_key" "$2"; fi >/dev/null 2>&1
}
gb_on() {                     # <tmux argv...> <key>  the binding, then its note
    local k=${*: -1}; set -- "${@:1:$#-1}"
    "$@" list-keys -T prefix "$k" \; list-keys -T prefix -F '#{key_note}' "$k" 2>/dev/null
}
gb_live()  { gb_on "$TMUX_REAL" -L "$GB" "$1"; }
gb_stock() {
    local d; d=$(mktemp -d "$GBT/s.XXXXXX") || return
    gb_on "$TMUX_REAL" -S "$d/s" -f /dev/null "$1"; rm -rf "$d"
}
gb_state() { [ "$(gb_live "$1")" = "$(gb_stock "$1")" ] && echo stock || echo cockpit; }
gb_note() { "$TMUX_REAL" -L "$GB" list-keys -T prefix -F '#{key_note}' "$1" 2>/dev/null; }
gb_left() { "$TMUX_REAL" -L "$GB" show-option -gqv @cockpit_giveback; }
gb_nostock() { "$TMUX_REAL" -L "$GB" run-shell \
        "PATH='$GBD/bin':\"\$PATH\" '$DIR/cockpit.tmux'" >/dev/null 2>&1
}
gb_msgs() { "$TMUX_REAL" -L "$GB" show-messages 2>/dev/null | grep -v ' command: '; }
gbl_run() {                   # <TMPDIR length in bytes>
    local base d tag rc nb
    base=$(mktmpd); d="$base/$(printf 'x%.0s' $(seq 1 $(($1 - ${#base} - 1))))"
    if [ "${#d}" -ne "$1" ]; then
        skip_ "key give-back under a $1-byte TMPDIR (the suite's own TMPDIR is too long)"
        return
    fi
    mkdir -p "$d" "$base/s"; tag="l$$-$1"
    # Its servers in a socket folder of its own, swept below: in this run's folder, a nested
    # run ended by KILL left servers this run's cleanup does not know (#1145).
    if sock_long "$base/s"; then
        skip_ "key give-back under a $1-byte TMPDIR (TMPDIR too long for the nested socket path)"
        return
    fi
    ( cd "$DIR" && TMPDIR="$d" TMUX_TMPDIR="$base/s" COCKPIT_TEST_GBTAG="$tag" \
        exec tests/only.sh '^a reload that turns a cockpit key off or moves it' ) \
        </dev/null >"$base/log" 2>&1
    # Exit 0 is not enough: a block that skips exits 0 having tested nothing. Its FAIL and
    # SKIP lines and its count line are the evidence, shown here as the log goes at cleanup.
    rc=$?; nb=$(grep -aE '^  .{0,12}(FAIL|SKIP)' "$base/log" | sed 's/\x1b\[[0-9;]*m//g')
    [ "$rc" = 0 ] && [ -z "$nb" ] || rc="$rc: $(printf '%s\n' "$nb" \
        "$(grep -a 'passed,' "$base/log" | tail -1)" | tr -s '\n' ' ')"
    is "under a $1-byte TMPDIR the key give-back block passes, none skipped (#858)" "0" "$rc"
    is "and leaves no cockpit-gbt dir of its own in /tmp" "" \
       "$(ls -d /tmp/cockpit-gbt-"$tag".* 2>/dev/null)"
    # tmux makes tmux-<uid> in TMUX_TMPDIR on its first call there; the nested run's server
    # is its first.
    is "and its servers' sockets were in a folder of its own" "own" \
       "$([ -d "$base/s/tmux-$(id -u)" ] && echo own || echo none)"
    sock_sweep "$base/s"
}
gu_load() { reload_on "$1" "$2/cockpit.tmux"; }
gu_key() { "$TMUX_REAL" -L "$1" list-keys -T prefix "$2" 2>/dev/null; }
gu_up() { rm -rf "$1/scripts"; cp -r "$DIR/cockpit.tmux" "$DIR/scripts" "$1/"; }
gu_said() { "$TMUX_REAL" -L "$GU" show-messages 2>/dev/null | grep -v ' command: ' \
    | grep -c 'key before the key notes'; }
mv_open() {                   # press prefix M and wait for the menu; a no-show is one clean failure
    local i
    for i in $(seq 1 "$POLLS"); do
        case "$("$TMUX_REAL" -L "$MVO" capture-pane -p -t "$1" 2>/dev/null)" in
            *'new session:'*|*'move '[0-9]*:*' to '*) ;;
            *) [ "$(mv_keys)" = 'root 0' ] && break ;;
        esac
        sleep 0.1
    done
    "$TMUX_REAL" -L "$MVO" send-keys -t "$1" C-b M
    until_cap "$MVO" "$1" '*move [0-9]*:* to *agents*' ||
        bad "the menu opens again" "a menu listing agents" "$(mv_dump "$1")"
}
mv_keys() {                   # the client's key table and prefix: 'root 0' when no key is pending
    "$TMUX_REAL" -L "$MV" display-message -p -c "$MVC" '#{client_key_table} #{client_prefix}' \
        2>/dev/null
}
mv_dump() {                   # <outer pane>
    "$TMUX_REAL" -L "$MV" list-clients -F 'table=#{client_key_table} prefix=#{client_prefix}'\
' flags=#{client_flags} window=#{window_id}:#{window_name} in_mode=#{pane_in_mode}' 2>/dev/null
    "$TMUX_REAL" -L "$MV" show-messages 2>/dev/null | tail -4 | cut -c1-120
    "$TMUX_REAL" -L "$MVO" capture-pane -p -t "$1" 2>/dev/null | tail -3
}
mv_client() { "$TMUX_REAL" -L "$MV" list-clients -F '#{session_name}:#{window_name}' 2>/dev/null; }
mv_until() {                  # <pattern> against the client's session:window
    local i
    for i in $(seq 1 "$POLLS"); do
        # shellcheck disable=SC2254
        case "$(mv_client)" in $1) return 0 ;; esac
        sleep 0.1
    done
    return 1
}
mv_sync() {
    local i
    mv_open "$OP"
    "$TMUX_REAL" -L "$MVO" send-keys -t "$OP" Escape
    for i in $(seq 1 "$POLLS"); do
        case "$("$TMUX_REAL" -L "$MVO" capture-pane -p -t "$OP" 2>/dev/null)" in
            *'move '[0-9]*:*' to '*) ;;
            *) [ "$(mv_keys)" = 'root 0' ] && return 0 ;;
        esac
        sleep 0.1
    done
    bad "the menu closes on Escape" "no menu, and the client at root 0" "$(mv_dump "$OP")"
}
mv_nosession() {              # <name> <the client's line> <row>
    local before said has
    before=$(mv_client)
    "$TMUX_REAL" -L "$MV" set-option -g @cockpit_move_cwd "$MVD" >/dev/null 2>&1
    mv_open "$OP"
    "$TMUX_REAL" -L "$MVO" send-keys -t "$OP" n
    until_cap "$MVO" "$OP" '*new session:*'
    "$TMUX_REAL" -L "$MVO" send-keys -t "$OP" "$1" Enter
    if until_cap "$MVO" "$OP" "*$2*"; then said=said
    else said=$("$TMUX_REAL" -L "$MVO" capture-pane -p -t "$OP" | tail -1); fi
    mv_sync
    if "$TMUX_REAL" -L "$MV" has-session -t "=$1" 2>/dev/null; then has=$1; else has=none; fi
    is "$3" "none|$before|said" "$has|$(mv_client)|$said"
}
pg_key() { "$TMUX_REAL" -L "$PG" list-keys -T prefix | awk -v k="$1" '$4==k'; }
asEW() { TMUX="$SOCKDIR/$EW,0,0" "$DIR/scripts/agent-state" "$@" >/dev/null 2>&1; }
away() { "$TMUX_REAL" -L "$EW" display-message -p -t "$1" '#{E:@cockpit_away}'; }
swaway() { "$TMUX_REAL" -L "$SW" display-message -p -t "$1" '#{E:@cockpit_away}'; }
echo "== a sweep ends the state of a pane whose claude is gone (#2711) =="
# A claude that crashed, or whose SessionEnd hook was killed, left @panestate behind in a pane
# that now runs no agent. Its @cockpit_claude_pid, pid:start as SessionStart wrote it, names a pid
# whose process has another start time under the proc root, so the sweep deletes the queued
# review's buffer and sends off's call with the sums and the mark unset. A live mark, a mark whose
# stat cannot be read for another reason than a gone pid, a pane with no mark, and a pane that
# runs an agent under a dead mark, keep their state: the mark outlives a claude that exits clean.
# The proc root is a fake one, where 4343's stat is a folder (EISDIR). Panes a to d run sleep, no
# agent, and e a stand-in claude, a bash named claude by its argv[0].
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
GNA=$(gn display -p -t a: '#{pane_id}'); GNE=$(gn display -p -t e: '#{pane_id}')
GNQ="cockpit-review-${GNA#%}"
# The proc root names each pane's own process, as the server's /proc does (#2711).
for s in a b c d e; do mkdir -p "$GND/proc/$(gn display -p -t "$s:" '#{pane_pid}')"; done
gn set -p -t a: @cockpit_claude_pid 4242:9 \; set -p -t b: @cockpit_claude_pid 4242:777 \
    \; set -p -t d: @cockpit_claude_pid 4343:9 \; set -p -t e: @cockpit_claude_pid 4242:9 \
    \; set -p -t a: @cockpit_review_queued "$GNQ" \; set-buffer -b "$GNQ" review >/dev/null 2>&1
is "#2711: a sweep ends the state of a pane that runs no agent and whose mark names another start" \
    "rc=0||||0|1" "$(gn_sweep)|$(gn display -p -t a: '#{@panestate}')|$(
        gn display -p -t a: '#{@cockpit_claude_pid}')|$(gn list-buffers -F '#{buffer_name}')|$(
        gn display -p -t a: '#{@cockpit_sess_nb}')|$(gn show -gqv @cockpit_fleet_nb)"
is "#2711: ...and a live mark, an unreadable stat, and a pane with no mark, keep theirs" \
    "needs-input|needs-input|needs-input" "$(gn display -p -t b: '#{@panestate}')|$(
        gn display -p -t d: '#{@panestate}')|$(gn display -p -t c: '#{@panestate}')"
is "#2711: ...and so does a pane that runs an agent under a dead mark" "needs-input|4242:9|1" \
    "$(gn display -p -t e: '#{@panestate}')|$(gn display -p -t e: '#{@cockpit_claude_pid}')|$(
        gn display -p -t e: '#{@cockpit_sess_nb}')"
# A pane whose own pid the proc root does not name keeps its state under a dead mark: that proc,
# as a hook's in a container, cannot see the pane's processes. f's pid is not under $GND/proc.
gn new-session -d -s f 'exec sleep 300' \; set -p -t f: @panestate needs-input \
    \; set -p -t f: @cockpit_claude_pid 4242:9 >/dev/null 2>&1
is "#2711: ...and a pane whose own pid the proc root does not name keeps its state under a dead mark" \
    "rc=0|needs-input|4242:9" "$(gn_sweep)|$(gn display -p -t f: '#{@panestate}')|$(
        gn display -p -t f: '#{@cockpit_claude_pid}')"
gn kill-session -t f >/dev/null 2>&1
# A new claude's SessionStart that writes its own mark between the sweep's pane list and its
# call keeps its state: the call tests the mark again in the server. This tmux writes the live
# mark right after the list.
gn set -p -t a: @panestate needs-input \; set -p -t a: @cockpit_claude_pid 4242:9 >/dev/null 2>&1
# shellcheck disable=SC2016 # the shim's own words, read when it runs
u_shim "$GND/s/tmux" "$SHIM/tmux" 'case "$*" in "list-panes -a -f "*) '"$(tq "$SHIM/tmux")"' $u "$@"; r=$?
    '"$(tq "$SHIM/tmux")"' set -p -t '"$GNA"' @cockpit_claude_pid 4242:777; exit "$r" ;; esac'
is "#2711: ...and a mark a new claude wrote after the pane list keeps its state" "rc=0|needs-input|4242:777" \
    "$(PATH="$GND/s:$PATH" gn_sweep)|$(gn display -p -t a: '#{@panestate}')|$(
        gn display -p -t a: '#{@cockpit_claude_pid}')"
# An agent the pane list did not see, as one that started after the list, keeps its state: the
# call tests the pane's command again in the server. This tmux lists e as sh, not in the glob.
# shellcheck disable=SC2016 # the shim's own words, read when it runs
u_shim "$GND/t/tmux" "$SHIM/tmux" 'case "$*" in "list-panes -a -f "*) '"$(tq "$SHIM/tmux")"' $u "$@" |
    sed "s/^'"$GNE"' 1 \(.*\) claude\$/'"$GNE"' 0 \1 sh/"; exit 0 ;; esac'
is "#2711: ...and an agent the pane list missed keeps its state" "rc=0|needs-input" \
    "$(PATH="$GND/t:$PATH" gn_sweep)|$(gn display -p -t e: '#{@panestate}')"
# A hook at a turn's edge in any pane heals the same panes once its own write and its poke are
# made, when the poke woke no poller: a woken poller's tick heals the panes of its dir. Each hook
# runs in e, the stand-in claude, whose heal leaves it as it is. A FIFO held open on fd 8 is a
# poller's (#2255). The stand-in tmux logs each pane list of the heal's.
GNU=bbbbbbbb-2711-4222-8333-444444444444; GNABI=$("$COCKPIT_TUI_BIN" hook --abi)
mkdir -m 700 "$GND/st" "$GND/st/tmux-cockpit" "$GND/st/tmux-cockpit/wake" "$GND/f" "$GND/l"
# shellcheck disable=SC2016 # the shim's own words, read when it runs
u_shim "$GND/l/tmux" "$SHIM/tmux" 'case "$*" in "list-panes -a -f "*) echo x >> '"$(tq "$GND/lp")"' ;; esac'
gn_hook() {                   # <verb> <event> <payload rest> [env...]: a hook in e, "rc=N", stderr in err
    feed "$(printf '{"session_id":"%s","hook_event_name":"%s"%s}' "$GNU" "$2" "$3")" \
        env -u CLAUDE_CODE_SUBPROCESS_ENV_SCRUB -u CLAUDE_PID TMUX="$SOCKDIR/$GN,0,0" TMUX_PANE="$GNE" \
            XDG_STATE_HOME="$GND/st" COCKPIT_PROC_DIR="$GND/proc" PATH="$GND/l:$PATH" "${@:4}" \
            "$COCKPIT_TUI_BIN" hook --abi "$GNABI" "$1" >/dev/null 2>"$GND/err"
    echo "rc=$?"
}
gn_dead() { : > "$GND/lp"; gn set -p -t a: @panestate needs-input \; set -p -t a: @cockpit_claude_pid 4242:9 \
    \; set -p -t e: @panestate needs-input >/dev/null 2>&1; }
gn_ae() { echo "$(gn display -p -t a: '#{@panestate}')|$(gn display -p -t a: '#{@cockpit_claude_pid}')|$(
    gn display -p -t e: '#{@panestate}')"; }
gn_lists() { wc -l < "$GND/lp" | tr -d ' '; }
gn_dead
is "#2711: a UserPromptSubmit whose wake reached no poller ends a gone claude's state in another pane" \
    "rc=0|||running|1" "$(gn_hook session UserPromptSubmit ',"prompt":"go"')|$(gn_ae)|$(gn_lists)"
gn_dead
# shellcheck disable=SC2016 # the shim's own words, read when it runs
u_shim "$GND/f/tmux" "$SHIM/tmux" 'case "$*" in "list-panes -a -f "*) exit 1 ;; esac'
is "#2711: ...and a pane list tmux refuses is the verb's error after the hook's own write" \
    "rc=1|needs-input|4242:9|running" "$(gn_hook session UserPromptSubmit ',"prompt":"go"' PATH="$GND/f:$PATH")|$(gn_ae)"
# A SessionStart of a fork wakes the board and writes no state: no turn's edge.
gn_dead
is "#2711: ...and a hook that pokes at no turn's edge ends none" "rc=0|needs-input|4242:9|needs-input|0" \
    "$(gn_hook session SessionStart ',"source":"fork","cwd":"/"')|$(gn_ae)|$(gn_lists)"
gn_dead
mkfifo -m 600 "$GND/st/tmux-cockpit/wake/1.0"
exec 8<>"$GND/st/tmux-cockpit/wake/1.0"
GNR=$(gn_hook session UserPromptSubmit ',"prompt":"go"')"|$(gn_ae)|$(gn_lists)"
exec 8<&-
is "#2711: ...and one whose wake a poller took ends none and lists no pane" "rc=0|needs-input|4242:9|running|0" "$GNR"
# With the wake plugin off the hook makes no poke, so it heals nothing: no pane list.
gn_dead
gn set -g @cockpit_plugin_wake off >/dev/null 2>&1
GNR=$(gn_hook session UserPromptSubmit ',"prompt":"go"')"|$(gn_ae)|$(gn_lists)"
gn set -gu @cockpit_plugin_wake >/dev/null 2>&1
is "#2711: ...and a hook with the wake plugin off makes no poke and ends none" "rc=0|needs-input|4242:9|running|0" "$GNR"
# A poke that fails, here as wake/ is a file, is the verb's error, and woke no poller: the hook
# still heals. wake/ is a folder again after.
gn_dead
GNW="$GND/st/tmux-cockpit/wake"; rm -rf "$GNW"; : > "$GNW"
GNR=$(gn_hook session UserPromptSubmit ',"prompt":"go"')"|$(gn_ae)|$(gn_lists)|$(
    grep -Fxc "cockpit-tui: hook: cannot read $GNW: Not a directory (os error 20)" "$GND/err")"
rm -f "$GNW"; mkdir -m 700 "$GNW"
is "#2711: ...and a poke that failed is the verb's error and still ends a gone claude's state" \
    "rc=1|||running|1|1" "$GNR"
unset GNW
unset -f gn_hook gn_dead gn_ae gn_lists
# #2695: a gone claude's call tmux does not answer in 2 s may still land: the sweep says so, not
# that tmux refused it, and exits 1. This tmux holds that call 3 s, then makes it.
mkdir -p "$GND/l"
gn set -p -t a: @panestate needs-input \; set -p -t a: @cockpit_claude_pid 4242:9 >/dev/null 2>&1
# shellcheck disable=SC2016 # the shim's own words, read when it runs
u_shim "$GND/l/tmux" "$SHIM/tmux" 'case "$1 $5" in "if-shell "*@cockpit_claude_pid*) sleep 3 ;; esac'
gnl=$(PATH="$GND/l:$PATH" gn_sweep)
case $gnl in
    *refused*) bad "#2695: a gone claude's call tmux does not answer is said as one that may still land" \
           "no refused" "$gnl" ;;
    *"cockpit-tui state sweep: tmux did not answer if-shell in 2 s; it may still do it"*rc=1)
        ok "#2695: a gone claude's call tmux does not answer is said as one that may still land" ;;
    *) bad "#2695: a gone claude's call tmux does not answer is said as one that may still land" \
           "cockpit-tui state sweep: tmux did not answer if-shell in 2 s; it may still do it ... rc=1" "$gnl" ;;
esac
unset gnl
gn kill-server >/dev/null 2>&1
fi

asWD() { TMUX="$SOCKDIR/$WD,0,0" "$DIR/scripts/agent-state" "$@" >/dev/null 2>&1; }
p1() { "$TMUX_REAL" -L "$WD" list-panes -t "s:$1" -F '#{pane_id}' | sed -n "${2:-1}p"; }
wdren() { "$TMUX_REAL" -L "$WD" display-message -p -t "s:$1" '#{E:@cockpit_marks}'; }
wdst()  { "$TMUX_REAL" -L "$WD" show-option -wqv -t "s:$1" @cockpit_win_state; }
os_run() { : > "$OST/log"
    env -i COCKPIT_TUI_BOUND="$COCKPIT_TUI_BOUND" \
        PATH="$OST" HOME="$HOME" TMUX_LOG="$OST/log" CLICK_DIR="$OS" \
        CLICK_LINE="$1" OPEN_EDITOR=nvim COCKPIT_TUI_BIN="$OPTUI" \
        bash "$DIR/scripts/tmux-open-path" c1 %1 >/dev/null 2>&1
    cat "$OST/log"; }
tfrun() { : > "$TF/log"; env -u TMUX_PANE TF_LOG="$TF/log" PATH="$TF:$PATH" "$@" >/dev/null 2>&1; }
tfout() {
    local out rc
    : > "$TF/log"
    out=$(env -u TMUX_PANE TF_LOG="$TF/log" PATH="$TF:$PATH" "$@" </dev/null 2>&1); rc=$?
    printf '%s|%s' "$rc" "${out##*$'\n'}"
}
echo "== install.sh --hooks merges additively =="
# --hooks also installs the mod through claude's plugin CLI (#1420), and the suite's own claude
# fails every call. A row that reads the exit of a run about the hooks puts this claude first on
# PATH: it knows no marketplace and takes every call. Prints its folder.
hk_claude() {
    local d
    d=$(mktmpd) || return 1
    printf '#!/bin/sh\n[ "$*" = "plugin marketplace list --json" ] && echo "[]"\nexit 0\n' \
        > "$d/claude" && chmod +x "$d/claude" && printf '%s' "$d"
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
is "the unslop skill is injected on SessionStart" "1" \
   "$(jq '[.hooks.SessionStart[].hooks[].command | select(test("unslop/SKILL.md"))] | length' \
       "$HK/.claude/settings.json")"
is "beside session, not instead of it" "2" \
    "$(jq '.hooks.SessionStart | length' "$HK/.claude/settings.json")"
# Run the shipped command itself: the string landing in settings.json says
# nothing about the JSON it emits, and a jq typo would otherwise ship green.
is "and the shipped command emits a SessionStart context" "SessionStart 1" \
   "$(TMUX_COCKPIT_DIR="$DIR" bash \
       -c "$(jq -r '.hooks.SessionStart[].hooks[].command | select(test("unslop/SKILL.md"))' \
       "$HK/.claude/settings.json")" \
      | jq \
          -r '[.hookSpecificOutput.hookEventName, (.hookSpecificOutput.additionalContext | test("Unslop") | if . then 1 else 0 end)] | join(" ")')"
is "the user's other settings are untouched" "opus" \
   "$(jq -r .model "$HK/.claude/settings.json")"
[ -f "$HK/.claude/settings.json.bak" ] && ok "a backup was written" \
    || bad "a backup was written" "settings.json.bak" "missing"
before=$(cat "$HK/.claude/settings.json")
HOME="$HK" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "a second run changes nothing (idempotent)" "$before" "$(cat "$HK/.claude/settings.json")"
is "the shipped Stop hook is one group (sub-reconcile) beside the foreign one, no agent-state done, no review-gate" "2 0 0" \
   "$(jq -r '[(.hooks.Stop | length),
             ([.hooks.Stop[].hooks[].command | select(test("agent-state done"))] | length),
             ([.hooks.Stop[].hooks[].command | select(test("review-gate"))] | length)] | join(" ")' \
       "$HK/.claude/settings.json")"
# The same hook with and without an explicit matcher:"" is the SAME hook:
# a live Stop entry carrying the key while the shipped one lacked it made
# every --hooks run append one more duplicate, forever. Seed the matcher-less
# shape and assert the merge recognizes it rather than stacking a twin.
HKN=$(mktmpd); mkdir -p "$HKN/.claude"
jq '.hooks.Stop[0] |= del(.matcher)' "$DIR/examples/claude-hooks.json" \
    | jq '{hooks: {Stop: .hooks.Stop}}' > "$HKN/.claude/settings.json"
HOME="$HKN" "$DIR/install.sh" --hooks >/dev/null 2>&1
# One: the example's Stop group is sub-reconcile's since done's line and review-gate's entry were
# retired (#2112). A stacked twin would make two.
is "a matcher-less twin does not duplicate" "1" \
   "$(jq '.hooks.Stop | length' "$HKN/.claude/settings.json")"
rm -rf "$HKN"
# #2112: review-gate's own Stop entry is retired, so --hooks strips it, whatever its timeout, and
# --check names it before that. A FOREIGN entry that merely contains "/scripts/review-gate" as a
# substring (not at the end of its command) survives untouched: the retired rule is anchored, not
# a bare substring test.
HKG=$(mktmpd); mkdir -p "$HKG/.claude"
cat > "$HKG/.claude/settings.json" <<'EOF'
{ "hooks": { "Stop": [
    { "matcher": "", "hooks": [ { "type": "command", "command": "\"${TMUX_COCKPIT_DIR:-$HOME/.tmux/plugins/tmux-cockpit}\"/scripts/review-gate", "timeout": 330 } ] },
    { "matcher": "", "hooks": [ { "type": "command", "command": "/usr/local/bin/mywrap --log /scripts/review-gate-audit.log" } ] }
  ] } }
EOF
is "#2112: install.sh --check names review-gate's Stop entry retired" "1" \
   "$(HOME="$HKG" "$DIR/install.sh" --check 2>&1 | grep -c 'retired: Stop review-gate')"
HOME="$HKG" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "#2112: install.sh --hooks strips review-gate's Stop entry and adds sub-reconcile" "0 1" \
   "$(jq -r '[ ([.hooks.Stop[].hooks[] | select(.command | test("/scripts/review-gate$"))] | length),
             ([.hooks.Stop[].hooks[] | select(.command | test("/scripts/agent-state sub-reconcile$"))] | length) ] | join(" ")' \
       "$HKG/.claude/settings.json")"
case "$(cat "$HKG/.claude/settings.json")" in
    *'/usr/local/bin/mywrap --log /scripts/review-gate-audit.log'*)
        ok "a foreign command merely containing the review-gate path survives (anchored, not substring)" ;;
    *) bad "a foreign command merely containing the review-gate path survives (anchored, not substring)" \
         "mywrap --log /scripts/review-gate-audit.log still present" \
             "$(cat "$HKG/.claude/settings.json")" ;;
esac
rm -rf "$HKG"
# #2711: SessionEnd's sub-end with no timeout keeps Claude Code's 1.5 s budget, which a slow tmux
# outlasts. --check names it, and --hooks puts the example's line, with its timeout, in its place:
# one sub-end, not two, and so for a timeout under 15 s. A longer timeout of the user's stays, and
# --hooks adds no second line.
HKE=$(mktmpd); mkdir -p "$HKE/.claude"
jq '.hooks.SessionEnd[0].hooks[0] |= del(.timeout)' "$DIR/examples/claude-hooks.json" > "$HKE/.claude/settings.json"
is "#2711: install.sh --check names a SessionEnd sub-end with no timeout" "1" \
   "$(HOME="$HKE" "$DIR/install.sh" --check 2>&1 | grep -c 'retired: SessionEnd agent-state sub-end with no timeout')"
HOME="$HKE" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "#2711: install.sh --hooks gives a sub-end with no timeout the example's, as one line" "1 15" \
   "$(jq -r '[.hooks.SessionEnd[].hooks[] | select(.command | test("/scripts/agent-state sub-end$"))]
             | "\(length) \(map(.timeout) | join(","))"' "$HKE/.claude/settings.json")"
# A timeout under the example's is named as one, and --hooks gives the line the example's, as one.
jq '.hooks.SessionEnd[0].hooks[0].timeout = 14' "$DIR/examples/claude-hooks.json" > "$HKE/.claude/settings.json"
is "#2711: install.sh --check names a SessionEnd sub-end whose timeout is under 15 s" "1" \
   "$(HOME="$HKE" "$DIR/install.sh" --check 2>&1 | grep -c 'retired: SessionEnd agent-state sub-end with a timeout under 15 s')"
HOME="$HKE" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "#2711: install.sh --hooks gives a sub-end whose timeout is under 15 s the example's, as one line" "1 15" \
   "$(jq -r '[.hooks.SessionEnd[].hooks[] | select(.command | test("/scripts/agent-state sub-end$"))]
             | "\(length) \(map(.timeout) | join(","))"' "$HKE/.claude/settings.json")"
jq '.hooks.SessionEnd[0].hooks[0].timeout = 30' "$DIR/examples/claude-hooks.json" > "$HKE/.claude/settings.json"
before=$(cat "$HKE/.claude/settings.json")
hk_e=$(HOME="$HKE" "$DIR/install.sh" --check 2>&1 | grep -c 'sub-end')
HOME="$HKE" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "#2711: a sub-end whose timeout is longer than the example's is not named, and --hooks keeps it as it is" \
   "0|$before" "$hk_e|$(cat "$HKE/.claude/settings.json")"
rm -rf "$HKE"
unset hk_e
# review-gate's PreToolUse entry went with --pretool (#1369): an older install's entry
# is no longer cockpit's, so an upgrade leaves it, and --hooks --remove leaves it too.
HKP=$(mktmpd); mkdir -p "$HKP/.claude"
cat > "$HKP/.claude/settings.json" <<'EOF'
{ "hooks": { "PreToolUse": [
    { "matcher": "", "hooks": [ { "type": "command", "command": "\"${TMUX_COCKPIT_DIR:-$HOME/.tmux/plugins/tmux-cockpit}\"/scripts/agent-state running" } ] },
    { "matcher": "Bash", "hooks": [ { "type": "command", "command": "\"${TMUX_COCKPIT_DIR:-$HOME/.tmux/plugins/tmux-cockpit}\"/scripts/review-gate --pretool", "timeout": 5 } ] },
    { "matcher": "Bash", "hooks": [ { "type": "command", "command": "my-bash-guard" } ] }
  ] } }
EOF
HOME="$HKP" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "an upgrade leaves a review-gate --pretool entry in place (#1369)" "1" \
   "$(jq '[.hooks[][].hooks[].command | select(test("review-gate --pretool"))] | length' \
       "$HKP/.claude/settings.json")"
is "and strips the retired agent-state running, adds pre-tool once, keeps the user's Bash hook and that entry's group (#2112)" \
   "0 1 1 3" \
   "$(jq -r '[ ([.hooks.PreToolUse[].hooks[].command | select(test("/scripts/agent-state running"))] | length),
             ([.hooks.PreToolUse[].hooks[].command | select(test("/scripts/agent-state pre-tool$"))] | length),
             ([.hooks.PreToolUse[] | select(. == {matcher: "Bash", hooks: [{type: "command", command: "my-bash-guard"}]})] | length),
             (.hooks.PreToolUse | length) ] | join(" ")' "$HKP/.claude/settings.json")"
before=$(cat "$HKP/.claude/settings.json")
HOME="$HKP" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "and a second run changes nothing" "$before" "$(cat "$HKP/.claude/settings.json")"
HOME="$HKP" "$DIR/install.sh" --hooks --remove >/dev/null 2>&1
is "and --hooks --remove leaves the review-gate --pretool entry too (#1369)" "1" \
   "$(jq '[.hooks[][].hooks[].command | select(test("review-gate --pretool"))] | length' \
       "$HKP/.claude/settings.json")"
rm -rf "$HKP"
# #2112: PostToolUse's retired running and TaskStop lines go under PostToolUse, and post-tool comes
# in once. The user's own PostToolUse hook stays, and so does a sub-taskstop line under another
# event, as retired names that line under PostToolUse alone.
HKQ=$(mktmpd); mkdir -p "$HKQ/.claude"
cat > "$HKQ/.claude/settings.json" <<'EOF'
{ "hooks": { "PostToolUse": [
    { "matcher": "", "hooks": [ { "type": "command", "command": "\"${TMUX_COCKPIT_DIR:-$HOME/.tmux/plugins/tmux-cockpit}\"/scripts/agent-state running" } ] },
    { "matcher": "TaskStop", "hooks": [ { "type": "command", "command": "\"${TMUX_COCKPIT_DIR:-$HOME/.tmux/plugins/tmux-cockpit}\"/scripts/agent-state sub-taskstop" } ] },
    { "matcher": "Write", "hooks": [ { "type": "command", "command": "my-post-hook" } ] }
  ],
  "Notification": [
    { "matcher": "x", "hooks": [ { "type": "command", "command": "\"${TMUX_COCKPIT_DIR:-$HOME/.tmux/plugins/tmux-cockpit}\"/scripts/agent-state sub-taskstop" } ] }
  ] } }
EOF
HOME="$HKQ" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "--hooks strips PostToolUse's running and sub-taskstop, adds post-tool once, keeps the user's hook and another event's line (#2112)" \
   "0 0 1 1 1" \
   "$(jq -r '[ ([.hooks.PostToolUse[].hooks[].command | select(test("/scripts/agent-state running$"))] | length),
             ([.hooks.PostToolUse[].hooks[].command | select(test("/scripts/agent-state sub-taskstop$"))] | length),
             ([.hooks.PostToolUse[].hooks[].command | select(test("/scripts/agent-state post-tool$"))] | length),
             ([.hooks.PostToolUse[] | select(. == {matcher: "Write", hooks: [{type: "command", command: "my-post-hook"}]})] | length),
             ([.hooks.Notification[].hooks[].command | select(test("/scripts/agent-state sub-taskstop$"))] | length) ] | join(" ")' \
       "$HKQ/.claude/settings.json")"
rm -rf "$HKQ"
# The pre-#166 SessionStart `agent-state off` had an empty matcher, so it also ran on compact.
# agent-state off is retired under every event since the pane-state plugin writes off at
# SessionStart and SessionEnd (#2112): an upgrade strips it, whatever its matcher.
HKS=$(mktmpd); mkdir -p "$HKS/.claude"
cat > "$HKS/.claude/settings.json" <<'EOF'
{ "hooks": {
    "SessionStart": [
      { "matcher": "", "hooks": [ { "type": "command", "command": "\"${TMUX_COCKPIT_DIR:-$HOME/.tmux/plugins/tmux-cockpit}\"/scripts/agent-state off" } ] },
      { "matcher": "", "hooks": [ { "type": "command", "command": "my-session-start" } ] }
    ],
    "SessionEnd": [ { "matcher": "", "hooks": [ { "type": "command", "command": "my-session-end" } ] } ] } }
EOF
HOME="$HKS" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "#2112: an upgrade strips the retired SessionStart agent-state off, empty matcher and all" "0" \
   "$(jq -r '[.hooks.SessionStart[] | select(any(.hooks[]; .command | test("/scripts/agent-state off$")))]
             | length' "$HKS/.claude/settings.json")"
is "and the user's own SessionStart and SessionEnd hooks are untouched" "1 1" \
   "$(jq -r '[ ([.hooks.SessionStart[] | select(. == {matcher: "", hooks: [{type: "command", command: "my-session-start"}]})] | length),
             ([.hooks.SessionEnd[] | select(. == {matcher: "", hooks: [{type: "command", command: "my-session-end"}]})] | length) ] | join(" ")' \
       "$HKS/.claude/settings.json")"
rm -rf "$HKS"
# dry-run: shows the diff, writes nothing
HK2=$(mktmpd); mkdir -p "$HK2/.claude"; printf '{}' > "$HK2/.claude/settings.json"
out=$(HOME="$HK2" "$DIR/install.sh" --hooks --dry-run 2>&1)
case "$out" in *agent-state*) ok "dry-run previews the change" ;;
    *) bad "dry-run previews the change" "a diff naming agent-state" "$out" ;; esac
is "dry-run wrote nothing" "{}" "$(cat "$HK2/.claude/settings.json")"
# the diff header must name the real settings.json path, not the process
# substitution's /dev/fd/NN plumbing.
case "$out" in *"$HK2/.claude/settings.json"*) ok "and the diff header names the real file" ;;
    *) bad "and the diff header names the real file" \
            "$HK2/.claude/settings.json in the header" "$out" ;;
    esac
rm -rf "$HK2"

# and dry-run predicts "already merged" exactly like the real run would --
# not an empty diff plus "nothing written" for a file that has nothing left
# to preview.
HK16=$(mktmpd); mkdir -p "$HK16/.claude"
printf '{"model":"opus"}' > "$HK16/.claude/settings.json"
HOME="$HK16" "$DIR/install.sh" --hooks >/dev/null 2>&1
out=$(HOME="$HK16" "$DIR/install.sh" --hooks --dry-run 2>&1)
case "$out" in
    *"already merged, nothing to do"*) \
            ok "dry-run on an already-merged file predicts the real outcome" ;;
    *) bad "dry-run on an already-merged file predicts the real outcome" \
            "already merged, nothing to do" "$out" ;;
    esac
rm -rf "$HK16"

# I1: --dry-run used to run the symlink loop, mkdir ~/.claude, and seed
# settings.json before ever reaching the dry gate -- a preview on a totally
# fresh HOME created three links and a config dir, then printed "dry-run:
# nothing written" underneath them.
HK4=$(mktmpd); BIN4=$(mktmpd)
out=$(XDG_BIN_HOME="$BIN4" HOME="$HK4" "$DIR/install.sh" --hooks --dry-run 2>&1)
case "$out" in *agent-state*) ok "dry-run on a fresh home still previews the change" ;;
    *) bad "dry-run on a fresh home still previews the change" "a diff naming agent-state" "$out" ;;
    esac
is "and it creates no symlinks" "" "$(ls -A "$BIN4" 2>/dev/null)"
if [ -e "$HK4/.claude" ]; then
    bad "and it creates no ~/.claude" "no .claude directory" "one was created"
else
    ok "and it creates no ~/.claude"
fi
rm -rf "$HK4" "$BIN4"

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

# and a VALID settings.json symlink (dotfiles tracked via chezmoi,
# home-manager, or by hand) keeps being a symlink after the merge, at its
# original mode -- the write lands at the resolved target, not at the link.
HK14=$(mktmpd); mkdir -p "$HK14/.claude" "$HK14/dotfiles"
printf '{"model":"opus"}' > "$HK14/dotfiles/settings.json"
chmod 644 "$HK14/dotfiles/settings.json"
ln -s "$HK14/dotfiles/settings.json" "$HK14/.claude/settings.json"
HOME="$HK14" "$DIR/install.sh" --hooks >/dev/null 2>&1
if [ -L "$HK14/.claude/settings.json" ]; then
    ok "a valid settings.json symlink survives the merge"
else
    bad "a valid settings.json symlink survives the merge" "still a symlink" \
        "replaced by a regular file"
fi
case "$(cat "$HK14/dotfiles/settings.json")" in
    *tmux-cockpit*agent-state*) ok "and the merge landed at the resolved (dotfiles) target" ;;
    *) bad "and the merge landed at the resolved (dotfiles) target" "an agent-state command" \
            "$(head -c200 "$HK14/dotfiles/settings.json")" ;;
esac
mode=$(stat -c '%a' "$HK14/dotfiles/settings.json" 2>/dev/null)
is "and the resolved target keeps its original mode" "644" "$mode"
rm -rf "$HK14"

# #1819: with one config folder's settings.json a link to another's, --hooks writes the other's
# file, and the merged line names that file after the link; so does --remove's removed line. A
# settings.json that is no link is named alone.
HKL=$(mktmpd); mkdir -p "$HKL/.claude" "$HKL/.claude-2"
printf '{"model":"opus"}' > "$HKL/.claude/settings.json"
ln -s "$HKL/.claude/settings.json" "$HKL/.claude-2/settings.json"
hkl_real=$(cd -P "$HKL/.claude" && pwd)/settings.json
out=$(CLAUDE_CONFIG_DIR="$HKL/.claude-2" HOME="$HKL" "$DIR/install.sh" --hooks 2>&1)
want="merged    cockpit hooks and statusLine into $HKL/.claude-2/settings.json"
want="$want (a link to $hkl_real) (backup: $HKL/.claude-2/settings.json.bak)"
is "a settings.json linked to another folder's: the merged line names the file it changed" \
    "$want" "$(printf '%s\n' "$out" | grep '^merged    ')"
out=$(CLAUDE_CONFIG_DIR="$HKL/.claude-2" HOME="$HKL" "$DIR/install.sh" --hooks --remove 2>&1)
line=$(printf '%s\n' "$out" | grep '^removed   ')
want="removed   cockpit hooks and statusLine from $HKL/.claude-2/settings.json"
is "and so does the removed line" "$want (a link to $hkl_real)" "${line% (backup: *}"
out=$(CLAUDE_CONFIG_DIR="$HKL/.claude" HOME="$HKL" "$DIR/install.sh" --hooks 2>&1)
want="merged    cockpit hooks and statusLine into $HKL/.claude/settings.json"
is "and with settings.json no link, the merged line names it alone" \
    "$want (backup: $HKL/.claude/settings.json.bak)" "$(printf '%s\n' "$out" | grep '^merged    ')"
rm -rf "$HKL"

# I2: a pre-existing settings.json.bak is the user's, not ours to overwrite.
HK5=$(mktmpd); mkdir -p "$HK5/.claude"
printf '{"sentinel":"user-backup"}' > "$HK5/.claude/settings.json.bak"
printf '{"model":"opus"}' > "$HK5/.claude/settings.json"
out=$(HOME="$HK5" "$DIR/install.sh" --hooks 2>&1)
case "$(cat "$HK5/.claude/settings.json.bak")" in
    *user-backup*) ok "a pre-existing .bak is never overwritten" ;;
    *) bad "a pre-existing .bak is never overwritten" "user-backup still present" \
            "$(cat "$HK5/.claude/settings.json.bak")" ;;
esac
# and the success message must not claim a fresh backup it never wrote --
# pointing at a rollback that is actually the user's unrelated .bak content.
case "$out" in
    *"(backup:"*) bad "and it does not claim a fresh backup" "no (backup: ...) claim" "$out" ;;
    *"existing backup kept"*) ok "and it says the existing backup was kept, not overwritten" ;;
    *) bad "and it says the existing backup was kept, not overwritten" \
            "existing backup kept" "$out" ;;
esac
rm -rf "$HK5"

# I2 (cont.): and once WE'VE written a .bak, a later genuinely-modifying run
# must not replace the pristine original in it with already-merged content.
HK6=$(mktmpd); mkdir -p "$HK6/.claude"
printf '{"model":"opus"}' > "$HK6/.claude/settings.json"
HOME="$HK6" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "the first .bak holds the pristine original" '{"model":"opus"}' \
    "$(cat "$HK6/.claude/settings.json.bak")"
# Drop one cockpit hook so the second run is genuinely modifying, not a
# no-op: a reformat alone (jq -S) would still compare string-identical here
# and never reach the write branch this test is aimed at.
jq 'del(.hooks.Stop)' "$HK6/.claude/settings.json" > "$HK6/.claude/trimmed.json" &&
    mv "$HK6/.claude/trimmed.json" "$HK6/.claude/settings.json"
HOME="$HK6" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "and a second MODIFYING run still leaves the original in .bak" '{"model":"opus"}' \
    "$(cat "$HK6/.claude/settings.json.bak")"
rm -rf "$HK6"

# C1: the write must be atomic (mktemp + rename), never a truncate-in-place --
# a SIGXFSZ mid-write (reproduced with ulimit -f 1) used to leave a truncated,
# invalid settings.json with rollback never running, because by then the
# original was already gone.
HK9=$(mktmpd); mkdir -p "$HK9/.claude"
printf '{"model":"opus"}' > "$HK9/.claude/settings.json"
HOME="$HK9" "$DIR/install.sh" --hooks >/dev/null 2>&1
leftover=$(find "$HK9/.claude" -maxdepth 1 -name 'settings.json.*' ! \
    -name 'settings.json.bak' 2>/dev/null)
is "no temp file is left behind after a successful merge" "" "$leftover"
rm -rf "$HK9"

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

# I3: index() must be jq's deep, order-insensitive equality -- a plain
# reformat (jq -S, or Claude Code rewriting its own settings) must not make
# every cockpit hook look new and get appended a second time.
HK7=$(mktmpd); mkdir -p "$HK7/.claude"
printf '{"model":"opus"}' > "$HK7/.claude/settings.json"
HOME="$HK7" "$DIR/install.sh" --hooks >/dev/null 2>&1
jq -S . "$HK7/.claude/settings.json" > "$HK7/.claude/reformatted.json" &&
    mv "$HK7/.claude/reformatted.json" "$HK7/.claude/settings.json"
HOME="$HK7" "$DIR/install.sh" --hooks >/dev/null 2>&1
# Counted as duplicates WITHIN an event, not as "more than one group": an event may ship
# distinct groups, and a length test would call such a pair a duplication.
dupes=$(jq '[.hooks[] | length - (unique | length)] | add' "$HK7/.claude/settings.json")
is "a reformat-then-merge leaves exactly one cockpit entry per event" "0" "$dupes"
rm -rf "$HK7"

# C1 (fail-closed pin): a malformed settings.json must abort byte-identical,
# never partially merged or silently reseeded.
HK10=$(mktmpd); mkdir -p "$HK10/.claude"
printf '{not valid json' > "$HK10/.claude/settings.json"
before=$(cat "$HK10/.claude/settings.json")
HOME="$HK10" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "a malformed settings.json aborts with exit 1" "1" "$?"
is "and it is left byte-identical" "$before" "$(cat "$HK10/.claude/settings.json")"
if [ -e "$HK10/.claude/settings.json.bak" ]; then
    bad "and no .bak is created on a failed merge" "no .bak" "one was created"
else
    ok "and no .bak is created on a failed merge"
fi
rm -rf "$HK10"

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
# A second, non-racing run must then merge cleanly on top of the concurrent
# writer's content -- the abort is a "re-run", not a dead end.
HOME="$HKR" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "and a follow-up run merges the concurrent write and cockpit's hooks together" "added-by-race" \
   "$(jq -r '.concurrent_marker // empty' "$HKR/.claude/settings.json" 2>/dev/null)"
case "$(cat "$HKR/.claude/settings.json")" in
    *agent-state*) ok "and cockpit's hooks are present too" ;;
    *) bad "and cockpit's hooks are present too" "an agent-state command" \
            "$(cat "$HKR/.claude/settings.json")" ;;
esac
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
cp "$UH/.claude/settings.json" "$UH/merged.json"
out=$(uhrun --uninstall --hooks --dry-run 2>&1)
case "$out" in *agent-state*"dry-run: nothing written"*) ok "--dry-run previews the removal" ;;
    *) bad "--dry-run previews the removal" "a diff naming agent-state" "$out" ;; esac
is "and --dry-run writes nothing" "$(cat "$UH/merged.json")" "$(cat "$UH/.claude/settings.json")"
uhrun >/dev/null 2>&1
out=$(uhrun --hooks --remove 2>&1); is "removal exits clean" "0" "$?"
[ -L "$UH/bin/tm" ] && ok "--hooks --remove leaves the symlinks in place" ||
    bad "--hooks --remove leaves the symlinks in place" "$UH/bin/tm a link" "gone"
uhrun --remove >/dev/null 2>&1; is "--remove without --hooks is a usage error" "2" "$?"
uhrun --uninstall --hooks --remove >/dev/null 2>&1
is "--remove with --uninstall is a usage error" "2" "$?"
case "$out" in *"removed   cockpit hooks"*) ok "and says what it did" ;;
    *) bad "and says what it did" "removed cockpit hooks" "$out" ;;
esac
is "only the cockpit entries are gone" "$(jq -S . "$UH/orig.json")" \
    "$(jq -S . "$UH/.claude/settings.json")"
is "key order is kept" "$(jq -c 'keys_unsorted' "$UH/orig.json")" \
    "$(jq -c 'keys_unsorted' "$UH/.claude/settings.json")"
is "a timestamped backup holds the pre-removal file" "$(cat "$UH/merged.json")" \
   "$(cat "$UH"/.claude/settings.json.bak-* 2>/dev/null)"
uhrun --hooks >/dev/null 2>&1
is "--hooks adds them back identically (round trip)" "$(cat "$UH/merged.json")" \
    "$(cat "$UH/.claude/settings.json")"
uhrun --uninstall --hooks >/dev/null 2>&1
out=$(uhrun --uninstall --hooks 2>&1)
case "$out" in
    *"no cockpit hooks"*"nothing to remove"*) ok "no cockpit hooks is a no-op that says so" ;;
    *) bad "no cockpit hooks is a no-op that says so" "nothing to remove" "$out" ;; esac

# --hooks strips a retired line, review-gate's Stop entry too, only when it is cockpit's own, never
# a foreign one.
UF=$(mktmpd); mkdir -p "$UF/.claude"
cat > "$UF/.claude/settings.json" <<'EOF'
{ "hooks": {
  "Stop": [ { "hooks": [ { "type": "command", "command": "\"/home/u/my dir/foo/scripts/review-gate\"" } ] } ],
  "SessionStart": [ { "matcher": "startup|resume|clear", "hooks": [ { "type": "command", "command": "/opt/x/scripts/agent-state off" } ] } ] } }
EOF
HOME="$UF" XDG_BIN_HOME="$UF/bin" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "a foreign review-gate survives --hooks" "1" \
   "$(jq '[.hooks.Stop[].hooks[].command | select(test("my dir/foo/scripts/review-gate"))] | length' "$UF/.claude/settings.json")"
is "a foreign agent-state off survives --hooks" "1" \
   "$(jq '[.hooks.SessionStart[].hooks[].command | select(. == "/opt/x/scripts/agent-state off")] | length' "$UF/.claude/settings.json")"
is "and cockpit's own sub-reconcile was added beside it" "1" \
   "$(jq '[.hooks.Stop[].hooks[].command | select(test("^\"\\$\\{TMUX_COCKPIT_DIR.*/scripts/agent-state sub-reconcile$"))] | length' "$UF/.claude/settings.json")"

# #2112: review-gate's Stop entry is retired and still cockpit's, so --uninstall --hooks takes it
# out with no --hooks run first, and a user's own Stop hook beside it stays.
UR=$(mktmpd); mkdir -p "$UR/.claude"
cat > "$UR/.claude/settings.json" <<'EOF'
{ "hooks": {
  "Stop": [ { "hooks": [ { "type": "command", "command": "my-own-tool" },
                         { "type": "command", "command": "\"${TMUX_COCKPIT_DIR:-$HOME/.tmux/plugins/tmux-cockpit}\"/scripts/review-gate" } ] } ] } }
EOF
HOME="$UR" XDG_BIN_HOME="$UR/bin" PATH="$UHC:$PATH" "$DIR/install.sh" --uninstall --hooks >/dev/null 2>&1
is "#2112: --uninstall --hooks removes review-gate's retired Stop entry and keeps the user's own Stop hook" \
   '["my-own-tool"]' "$(jq -c '[.hooks.Stop[].hooks[].command]' "$UR/.claude/settings.json")"

UB=$(mktmpd); mkdir -p "$UB/.claude"; printf '{ "hooks": [ broken' > "$UB/.claude/settings.json"
out=$(HOME="$UB" XDG_BIN_HOME="$UB/bin" "$DIR/install.sh" --uninstall --hooks 2>&1); urc=$?
is "invalid JSON is refused" "1" "$urc"
case "$out" in *"not valid JSON"*) ok "with a clear message" ;;
    *) bad "with a clear message" "not valid JSON" "$out" ;;
esac
is "and the file is unchanged" '{ "hooks": [ broken' "$(cat "$UB/.claude/settings.json")"
case "$(ls "$UB/.claude")" in *bak*) bad "and no backup is made" "none" "$(ls "$UB/.claude")" ;;
    *) ok "and no backup is made" ;;
esac

UM=$(mktmpd)
out=$(HOME="$UM" XDG_BIN_HOME="$UM/bin" PATH="$UHC:$PATH" "$DIR/install.sh" --uninstall --hooks 2>&1)
is "a missing settings.json exits 0" "0" "$?"
case "$out" in *"nothing to remove"*) ok "and says so" ;;
    *) bad "and says so" "nothing to remove" "$out" ;;
esac
[ -e "$UM/.claude/settings.json" ] && bad "and creates nothing" "no settings.json" "created" ||
    ok "and creates nothing"
else
    skip_ "hooks removal (jq not installed)"
fi

# I4: --uninstall on a read-only $BIN used to exit 0 and print nothing when
# rm failed -- the mirror image of the install-side FAILED handling above.
HK8=$(mktmpd); BIN8=$(mktmpd)
XDG_BIN_HOME="$BIN8" HOME="$HK8" "$DIR/install.sh" >/dev/null 2>&1
chmod 555 "$BIN8"
out=$(XDG_BIN_HOME="$BIN8" HOME="$HK8" "$DIR/install.sh" --uninstall 2>&1)
rc_uninstall=$?
chmod 755 "$BIN8"
is "a read-only BIN makes --uninstall exit 1" "1" "$rc_uninstall"
case "$out" in *FAILED*) ok "and it reports FAILED, not silent success" ;;
    *) bad "and it reports FAILED, not silent success" "FAILED in the output" "$out" ;; esac
if [ -L "$BIN8/tm" ]; then
    ok "and the links are still present"
else
    bad "and the links are still present" "tm symlink present" "missing"
fi
rm -rf "$HK8" "$BIN8"

# M7: --help/-h must succeed, not be treated as an unknown option.
out=$("$DIR/install.sh" --help 2>&1)
is "--help exits 0" "0" "$?"
case "$out" in *usage:*) ok "and it prints usage" ;;
    *) bad "and it prints usage" "a usage: line" "$out" ;; esac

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
slrow() { slx "$1" --check | sed -n 's/^\[ *\([a-z]*\) *\] *statusline .*/\1/p'; }
SLN="$SLX/.claude-2"
mkdir -p "$SLN"
printf '{"model":"opus"}\n' > "$SLN/settings.json"
out=$(slx "$SLN" --hooks --dry-run)
is "--dry-run shows cockpit's statusLine in its diff and writes nothing" '1|{"model":"opus"}' \
   "$(printf '%s\n' "$out" | grep -c '^+ *"statusLine"')|$(jq -c . "$SLN/settings.json")"
out=$(slx "$SLN" --hooks)
is "a folder with no statusLine gets cockpit's" "command|$SLCMD" \
   "$(jq -r '"\(.statusLine.type)|\(.statusLine.command)"' "$SLN/settings.json")"
is "and the run says it set one" "1" "$(printf '%s\n' "$out" | grep -c '^merged .*statusLine')"
before=$(cat "$SLN/settings.json")
slx "$SLN" --hooks >/dev/null
is "and a second run changes nothing" "$before" "$(cat "$SLN/settings.json")"
jq 'del(.statusLine)' "$SLN/settings.json" > "$SLX/no-line.json" &&
    mv "$SLX/no-line.json" "$SLN/settings.json"
out=$(slx "$SLN" --hooks)
is "a folder whose hooks are merged but has no statusLine gets it too" "command|$SLCMD" \
   "$(jq -r '"\(.statusLine.type)|\(.statusLine.command)"' "$SLN/settings.json")"
is "and the run names the statusLine alone" "1" \
   "$(printf '%s\n' "$out" | grep -c "^merged    cockpit's statusLine into ")"
# One of the user's own, and a lookalike that ends in the same path outside cockpit's root: both
# are theirs, as a hook's command is.
SLO="$SLX/.claude-3"
slseed "$SLO" my-line
SLF="$SLX/.claude-4"
slseed "$SLF" /opt/x/scripts/agent-context
out=$(slx "$SLO" --hooks)
is "a folder with its own statusLine keeps it, and the run says so" '"my-line"|1' \
   "$(jq -c .statusLine.command "$SLO/settings.json")|$(printf '%s\n' "$out" | grep -c 'your own statusLine')"
slx "$SLF" --hooks >/dev/null
is "and a lookalike outside cockpit's root is kept as the user's" '"/opt/x/scripts/agent-context"' \
   "$(jq -c .statusLine.command "$SLF/settings.json")"
SLE="$SLX/.claude-5"
mkdir -p "$SLE"
printf '{}\n' > "$SLE/settings.json"
is "--check: no statusLine warns, cockpit's is ok, and the user's own and a lookalike warn" \
   "warn ok warn warn" "$(slrow "$SLE") $(slrow "$SLN") $(slrow "$SLO") $(slrow "$SLF")"
# A file jq cannot read is no "not set": --hooks would stop on it. A missing one has none.
SLB="$SLX/.claude-7"
mkdir -p "$SLB" "$SLX/.claude-8"
printf '{\n' > "$SLB/settings.json"
is "--check: a settings.json jq cannot read fails, and a missing one is not set" "fail warn" \
   "$(slrow "$SLB") $(slrow "$SLX/.claude-8")"
SLR="$SLX/.claude-6"
slseed "$SLR" "$SLCMD"
out=$(slx "$SLR" --hooks --remove)
slx "$SLO" --hooks --remove >/dev/null
slx "$SLF" --hooks --remove >/dev/null
is "--hooks --remove takes cockpit's statusLine out and keeps the user's own and a lookalike" \
   'false|"my-line"|"/opt/x/scripts/agent-context"' \
   "$(jq 'has("statusLine")' "$SLR/settings.json")|$(jq -c .statusLine.command "$SLO/settings.json")|$(jq -c .statusLine.command "$SLF/settings.json")"
is "and the removal names the statusLine alone" "1" \
   "$(printf '%s\n' "$out" | grep -c "^removed   cockpit's statusLine from ")"
rm -rf "$SLX"
unset -f slseed slrow   # slx stays: the #2115 block below runs it too, and unsets it
else
    skip_ "install.sh --hooks and the statusLine (jq not installed)"
fi

wxseed() {                    # <config dir> <statusLine as JSON>: it, then a model key
    mkdir -p "$1" && jq -n --argjson s "$2" '{statusLine: $s, model: "opus"}' > "$1/settings.json"
}
wxrow() { slx "$1" --check | sed -n 's/^\[ *\([a-z]*\) *\] *statusline *\(.*\)/\1 \2/p'; }
wxcmd() { jq -j .statusLine.command "$1/settings.json"; }
wxno() {                      # <statusLine as JSON>: exit|file untouched|the refusal said once
    local c="$WX/.claude-n" rc
    rm -rf "$c"; wxseed "$c" "$1"; cp "$c/settings.json" "$WX/before"
    slx "$c" --hooks --wrap-statusline > "$WX/no.out"; rc=$?
    printf '%s|%s|%s' "$rc" "$(cmp -s "$c/settings.json" "$WX/before"; echo $?)" \
        "$(grep -c "^cannot wrap the statusLine in $c/settings.json: it $2, and the file is" \
            "$WX/no.out")"
}
wxr() {                       # <shell> <cockpit dir> [VAR=value...]: one run, its exit status
    local s=$1 c=$2
    shift 2
    rm -f "$WXD/in"
    env TMUX="$SOCKDIR/$WXS,0,0" TMUX_PANE="$WXP" COCKPIT_TUI_BIN="$WXD/board" \
        XDG_STATE_HOME="$WXD/state" TMUX_COCKPIT_DIR="$c" WXIN="$WXD/in" "$@" \
        "$s" -c "$(wxcmd "$WXR")" < "$WXD/pay" > "$WXD/out" 2> "$WXD/err"
}
wxpane() { "$TMUX_REAL" -L "$WXS" show -pqv -t "$WXP" "$1"; }
wxgot() {                     # <exit>: exit|stdin as sent|stdout
    printf '%s|%s|%s' "$1" "$(cmp -s "$WXD/in" "$WXD/pay"; echo $?)" "$(cat "$WXD/out")"
}
mod_run() {                   # <list> <install.sh args>... -> MDRC MDOUT MDARGV, home MDH
    MDH=$(mktmpd); mkdir -p "$MDH/.claude"; printf '{}\n' > "$MDH/.claude/settings.json"
    printf '%s\n' "$1" > "$MDS/list"; : > "$MDS/argv"; : > "$MDS/env"; shift
    MDOUT=$(HOME="$MDH" XDG_BIN_HOME="$MDH/bin" TMUX_PANE=%9 PATH="${MDP:-$MDS:$PATH}" \
        "$DIR/install.sh" "$@" 2>&1)
    MDRC=$?
    MDARGV=$(paste -sd'|' "$MDS/argv")
}
mod_said() { printf '%s\n' "$MDOUT" | grep -cF -- "$1"; }
mod_nocl() {                  # PATH with every folder that holds a claude dropped
    local - IFS=: out='' e
    set -f
    for e in $PATH; do
        [ -n "$e" ] && [ ! -x "$e/claude" ] && out=${out:+$out:}$e
    done
    printf '%s' "$out"
}
jk_said() {
    "$TMUX_REAL" -L "$JK" show-messages 2>/dev/null | grep -v ' command: ' | grep -c 'tmux-jump moved nothing'
}
jk_modes() {                  # the modes of every pane, and how many show "returned" (#493)
    local p
    printf '%s|%s' "$("$TMUX_REAL" -L "$JK" list-panes -a -F '#{pane_in_mode}' | sort -u | paste -sd,)" "$(
        for p in $("$TMUX_REAL" -L "$JK" list-panes -a -F '#{pane_id}'); do
            "$TMUX_REAL" -L "$JK" capture-pane -p -M -t "$p"
        done | grep -c returned)"
}
jq_run() {                    # jq_run <board> [<shim folder>, m by default]
    "$TMUX_REAL" -L "$JJ" select-window -t t:0 >/dev/null 2>&1
    : > "$JQD/said"; : > "$JQD/argv"
    env PATH="$JQD/${2:-m}:$PATH" TMUX="$SOCKDIR/$JJ,0,0" COCKPIT_TUI_BIN="$1" "$DIR/scripts/tmux-jump" "$JP1" jj-client \
        </dev/null >/dev/null 2>&1
    echo "rc=$?|$("$TMUX_REAL" -L "$JJ" display-message -p -t t: '#{window_index}')|$(cat "$JQD/said")"
}
jq_lib() {                    # jq_lib <board>: tui_panes id,state on it, as rows[...] or rc=1[...]
    ( unset TUI_RC TUI_VER TUI_SHELL
      COCKPIT_TUI_BIN=$1
      # shellcheck source=../scripts/lib/tmpdir.sh
      . "$DIR/scripts/lib/tmpdir.sh" || exit 9
      # shellcheck source=../scripts/lib/tui.sh
      . "$DIR/scripts/lib/tui.sh" || exit 9
      if tui_panes id,state; then printf 'rows[%s]' "$PANE_ROWS"; else printf 'rc=1[%s]' "$REPLY"; fi )
}
jq_tmp() {                    # jq_tmp <board>: rc=<tui_panes' return> files=<left in TMPDIR>
    rm -rf "$JQD/t"; mkdir "$JQD/t"
    ( unset TUI_RC TUI_VER TUI_SHELL
      COCKPIT_TUI_BIN=$1; export TMPDIR="$JQD/t"
      # shellcheck source=../scripts/lib/tmpdir.sh
      . "$DIR/scripts/lib/tmpdir.sh" || exit 9
      # shellcheck source=../scripts/lib/tui.sh
      . "$DIR/scripts/lib/tui.sh" || exit 9
      tui_panes id,state; printf 'rc=%s files=%s' "$?" "$(ls -A "$TMPDIR" | wc -l)" )
}
asFC() { TMUX="$SOCKDIR/$FC,0,0" "$DIR/scripts/agent-state" "$@" >/dev/null 2>&1; }
fleet() { "$TMUX_REAL" -L "$FC" display-message -p -t "$FCP1" \
            "$("$TMUX_REAL" -L "$FC" show-option -gv status-right)" | plain; }
fccount() { "$TMUX_REAL" -L "$FC" display-message -p -t "$1" \
              '#{@cockpit_fleet_nb} #{@cockpit_fleet_ne} #{@cockpit_sess_nb} #{@cockpit_sess_ne}'; }
cxrl() { "$TMUX_REAL" -L "$CX" show-option -pqv -t "$CXP" @panestate_rl; }
cx_fix() {
    TMUX="$CXTMUX" TMUX_PANE="$CXP" "$DIR/scripts/agent-context" \
        < "$DIR/tests/fixtures/statusline.json" >/dev/null
}
cxt() { "$TMUX_REAL" -L "$CX" show-option -pqv -t "$CXP" @cockpit_title; }
cx_shim() {
    PATH="$CXS:$PATH" TMUX="$CXTMUX2" TMUX_PANE="$CXP2" "$DIR/scripts/agent-context" \
        < "$DIR/tests/fixtures/statusline.json" >/dev/null
}
cx_pair() {
    "$TMUX_REAL" -L "$CX2" set-option -pu -t "$CXP2" @panestate_ctx \; \
        set-option -pu -t "$CXP2" @panestate_rl >/dev/null 2>&1
    : > "$CXCALLS"; cxn0=$(wc -l < "$CXLOG"); cxm0=$(( $(date +%s) / 60 ))
    cx_shim; cxn1=$(wc -l < "$CXLOG")
    cx_shim; cxn2=$(wc -l < "$CXLOG"); cxm1=$(( $(date +%s) / 60 ))
}
cx_name() {                   # <payload>: one run on CX2: its tmux calls|title writes|the title
    : > "$CXCALLS"
    feed "$1" env PATH="$CXS:$PATH" TMUX="$CXTMUX2" TMUX_PANE="$CXP2" \
        "$DIR/scripts/agent-context" >/dev/null
    printf '%s|%s|%s' "$(wc -l < "$CXCALLS")" \
        "$(grep -c '^set-option .*@cockpit_title' "$CXCALLS")" \
        "$("$TMUX_REAL" -L "$CX2" show-option -pqv -t "$CXP2" @cockpit_title)"
}
tdn_repo() {                  # <with-commit|no-commit>: a repo with one commit, f.txt edited, and nest
    local r; r=$(mktmpd)
    (export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
     cd "$r" && git init -q -b main && printf 'a\n' > f.txt && git add f.txt &&
         git commit -q -m one && printf 'b\n' >> f.txt && git init -q nest &&
         printf 'z\n' > nest/z || exit 1
     [ "$1" = no-commit ] || { git -C nest add z && git -C nest commit -q -m z; }) >/dev/null 2>&1
    printf '%s' "$r"
}
rqe_cmd() {                   # [VAR=value] -> the --loop root the popup was given
    rm -f "$RQES/cmd"
    ( [ $# -eq 0 ] || export "${1%%=*}=${1#*=}"
      PATH="$RQESHIM:$PATH" XDG_STATE_HOME=$RQES "$DIR/scripts/tmux-review" --request "$RQEP" \
          >/dev/null 2>&1 )
    # The popup's command is the mark, then each word shq-quoted (#1441, #1467): /bin/sh, -c,
    # its fixed script, sh, then the pane, tmux-review's path, the root, the store, rc and the
    # client the loop's lines go to (#2630). A word is '...' with each ' and \ outside them as
    # \' and \\, so a blank inside the quotes is not a word's end.
    local w="(\\\\.|'[^']*')+" pre="^COCKPIT_POPUP=1 '\\/bin\\/sh' '-c' '[^']*' 'sh'"
    sed -nE "s/$pre $w $w ($w) $w $w $w\$/\\3/p" "$RQES/cmd" 2>/dev/null
}
pc_names() { "$TMUX_REAL" -L "$PCS" list-windows -a -F '#{window_name}' 2>/dev/null | sort -u; }
pc_best() { "$TMUX_REAL" -L "$PCS" display-message -p '#{client_name}' 2>/dev/null; }
pc_key() { rc_keys "$PCO" "$1" z; until_out "$2" pc_best; }   # <N> <its client name>
pc_req() {
    local rc
    : > "$PCD/popups"
    env -u TMUX -u TMUX_PANE PATH="$PCD/bin:$PATH" XDG_STATE_HOME="$PCD/st" \
        "$DIR/scripts/tmux-review" --request "$1" </dev/null >/dev/null 2>"$PCD/err"; rc=$?
    printf '%s|%s|%s' "$rc" "$(tail -n 1 "$PCD/err")" \
        "$(sed -n 's/^display-popup .*-c \([^ ]*\) -t .*/\1/p' "$PCD/popups" | paste -sd' ')"
}
trx_listed() { case " $trx_codes" in *" $1 "*) echo listed ;; *) echo unlisted ;; esac; }
rv_src() { cat "$DIR/scripts/tmux-review" "$DIR/scripts/lib/review-diff.sh" \
        "$DIR/scripts/lib/review-revdiff.sh" "$DIR/scripts/lib/review-deliver.sh" \
        "$DIR/scripts/lib/review-fleet.sh"
}
store_set() { local i=$1; shift; STORE_N=$((i+1)); while [ $# -ge 2 ]; do STORE[$i.$1]=$2; shift 2
    done
}
store_dump() { local k; for k in "${!STORE[@]}"; do printf '%s=%q\n' "$k" "${STORE[$k]}"
    done | sort
}
rs_loc() {                    # <LOCPATH dir> <header>: STORE_N after parsing it in en_US.UTF-8
    printf '%s\nbody\n' "$2" > "$RSF.loc"
    env LOCPATH="$1" LC_ALL=en_US.UTF-8 bash -c '. "$1"; declare -A STORE
        parse_store "$2" 2>/dev/null; printf %s "$STORE_N"' _ "$RS_LIB" "$RSF.loc"
}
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
is "no intent-to-add entry leaked into the real index" "" \
   "$(git -C "$RI" ls-files -s -- new.txt)"
unset -f ri_stamp
rm -rf "$RI"

tsi_repo() {                  # [split]: one commit, then core.splitIndex=true, f.txt edited, u new
    local r; r=$(mktmpd)
    (export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
     cd "$r" && git init -q -b main && printf 'a\n' > f.txt && git add f.txt &&
         git commit -q -m one && git config core.splitIndex true || exit 1
     [ "${1-}" != split ] || git update-index --split-index || exit 1
     printf 'b\n' >> f.txt && printf 'u\n' > u) > /dev/null 2>&1
    printf '%s' "$r"
}
tsi_shared() { (cd "$1/.git" && ls -d sharedindex.* 2> /dev/null | paste -sd' '); }
tsi_approve() {               # <dir>: approve's status, then the reviewed tree's files
    printf '%s|' "$(bash -c '. "$1/git.sh"; . "$1/review-diff.sh"; approve "$2"; echo "$?"' \
        _ "$DIR/scripts/lib" "$1" 2> /dev/null)"
    git -C "$1" ls-tree -r --name-only refs/cockpit/reviewed/main 2> /dev/null | paste -sd' '
}
tsp_repo() {                  # [sparse-index]: in/a and out/b committed, cone in, in/a edited, out/u new
    local r; r=$(mktmpd)
    (export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
     cd "$r" && git init -q -b main && mkdir in out && printf 'a\n' > in/a && printf 'b\n' > out/b &&
         git add in out && git commit -q -m one || exit 1
     if [ "${1-}" = sparse-index ]; then git sparse-checkout set --cone --sparse-index in
     else git sparse-checkout set --cone in; fi || exit 1
     printf 'a2\n' > in/a && mkdir -p out && printf 'u\n' > out/u) > /dev/null 2>&1
    printf '%s' "$r"
}
tsp_approve() {               # <dir>: approve's status, the reviewed tree's files, and its in/a
    printf '%s|' "$(bash -c '. "$1/git.sh"; . "$1/review-diff.sh"; approve "$2"; echo "$?"' \
        _ "$DIR/scripts/lib" "$1" 2> /dev/null)"
    printf '%s|' "$(git -C "$1" ls-tree -r --name-only refs/cockpit/reviewed/main 2> /dev/null | paste -sd' ')"
    git -C "$1" cat-file -p refs/cockpit/reviewed/main:in/a 2> /dev/null
}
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
rd_loop() {                   # <keys> <repo> <store> [PATH]
    local rc
    feed "$1" env PATH="${4:-$RDB:$PATH}" FAKE_RD_DIR="$RDW" REVIEW_CLIENT="${RD_CLIENT-rdc}" \
        "$DIR/scripts/tmux-review" --loop "$2" "$3" >/dev/null 2>"$RDW/stderr"
    rc=$?; printf '%s' "$rc"
}
rd_reset() { rm -rf "$RDW"; mkdir -p "$RDW"; }
rd_last() { awk '{print $NF}' "$RDW/argv.$1"; }
rbf_args() {                  # [VAR=value]: one revdiff launch, its args one a line
    RDW=$(mktmpd)
    ( [ $# -eq 0 ] || export "${1%%=*}=${1#*=}"
      rd_loop l "$RBF" "$RDW/comments.md" "$RBFB:$PATH" >/dev/null )
    cat "$RDW/args.1"
}
rbf_blob() { git -C "$RBF" hash-object -- "$RBF/$1"; }
rbf_has() { git -C "$RBF" cat-file -e "$1" 2>/dev/null && echo written || echo absent; }
rbf_ap() { bash -c '. "$1/git.sh"; . "$1/review-diff.sh"; approve "$2"; echo "$?"' \
             _ "$DIR/scripts/lib" "$1" 2>/dev/null; }
rbr_repo() {                  # <dir> <big name>: main holds old.bin; branch feat adds NAME
    ( cd "$1" || exit
      export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
      git init -q -b main . && printf 'a\n' > f.c && printf 'old\n' > old.bin
      truncate -s 33M old.bin && git add -A && git commit -q -m init
      git checkout -q -b feat && printf 'b\n' >> f.c && git rm -q old.bin
      printf '%s\n' "$2" > "$2" && truncate -s 33M -- "$2" && git add -A && git commit -q -m feat
    ) >/dev/null 2>&1
}
rbr_args() {                  # <repo> <base or ""> [VAR=value]...: one launch, its args
    local repo=$1 base=$2; shift 2
    RDW=$(mktmpd); [ -z "$base" ] || printf '%s\n' "$base" > "$RDW/comments.md.base"
    ( for kv in "$@"; do export "${kv%%=*}=${kv#*=}"; done
      rd_loop l "$repo" "$RDW/comments.md" "$RBRB:$PATH" >/dev/null )
    cat "$RDW/args.1" 2>/dev/null
}
rbc_len() {                   # <entry length>: lengths of the --exclude=a... args revdiff got
    { printf 'exclude = '; head -c "$1" /dev/zero | tr '\0' a; printf '\n'; } > "$RBCH/other"
    rbr_args "$RBC" "" REVDIFF_CONFIG="$RBCH/other" REVDIFF_EXCLUDE=envb \
        | awk '/^--exclude=a/ { print length($0) } /^--exclude=envb$/ { print "envb" }
               /^--untracked$/ { print "started" }' | paste -sd " " -
}
rbn_args() {                  # <repo>: one revdiff launch, its args one a line
    RDW=$(mktmpd); rd_loop l "$1" "$RDW/comments.md" "$RBNB:$PATH" >/dev/null
    cat "$RDW/args.1" 2>/dev/null
}
rbn_ap() { bash -c '. "$1/git.sh"; . "$1/review-diff.sh"; approve "$2"; echo "$?"' \
             _ "$DIR/scripts/lib" "$1" 2>/dev/null; }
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
RASESS="$RASTATE/tmux-cockpit/review/${RAAP#%}-$(printf '%s' "$RADIR" | cksum | cut -d' ' -f1)"
"$TMUX_REAL" -L "$RA" send-keys -t "$RACTL" \
    "$RAENV XDG_STATE_HOME=$(printf '%q' "$RASTATE") '$DIR/scripts/tmux-review' -p $RAAP -c rac" Enter
review_enter "$RA" "$RACTL"
# One pinned comment (revdiff's first launch wrote it): a must refuse --
# approve means "nothing more to say".
until_cap "$RA" "$RACTL" '*1 comment(s) pinned*' &&
    ok "the comment revdiff wrote is pinned in the session store" ||
    bad "the comment revdiff wrote is pinned in the session store" \
    "1 comment(s) pinned" "$("$TMUX_REAL" -L "$RA" capture-pane -p -t "$RACTL")"
# #1407: the prompt names the agent's pane by its label, never its id
until_cap "$RA" "$RACTL" '*d deliver to t:0 · ra agent*' &&
    ok "#1407: the prompt names the agent's pane by its label" ||
    bad "#1407: the prompt names the agent's pane by its label" \
    "d deliver to t:0 · ra agent" "$("$TMUX_REAL" -L "$RA" capture-pane -p -t "$RACTL")"
"$TMUX_REAL" -L "$RA" send-keys -t "$RACTL" a
# Deliver it (the pane is idle: a paste), then re-open and approve.
"$TMUX_REAL" -L "$RA" send-keys -t "$RACTL" d
until_cap "$RA" "$RAAP" '*not yet*' && ok "the batch lands in the agent pane" ||
    bad "the batch lands in the agent pane" "not yet" \
    "$("$TMUX_REAL" -L "$RA" capture-pane -p -t "$RAAP")"
until_file "$RASESS/delivered.md" '*not yet*' &&
    ok "a delivered batch is archived as delivered.md" ||
    bad "a delivered batch is archived as delivered.md" \
    "not yet in delivered.md" "$(ls "$RASESS" 2>/dev/null)"
# a with a pinned comment must have refused: had it approved, the loop would have
# exited (the d above would be typed into a shell) and the ref would exist.
is "a with a pinned comment refused: nothing was approved" "" \
    "$(git -C "$RADIR" rev-parse -q --verify refs/cockpit/reviewed/main 2>/dev/null)"
# done_store() appends to delivered.md and unlinks the store as two statements,
# so the poll above can land between them. Poll the store path itself.
for i in $(seq 1 40); do [ -e "$RASESS/comments.md" ] || break; sleep 0.1; done
is "the store itself is gone" "absent" \
    "$([ -e "$RASESS/comments.md" ] && echo present || echo absent)"
RACTL2=$(ra_shell)
"$TMUX_REAL" -L "$RA" send-keys -t "$RACTL2" \
    "$RAENV XDG_STATE_HOME=$(printf '%q' "$RASTATE") '$DIR/scripts/tmux-review' -p $RAAP -c rac" Enter
review_enter "$RA" "$RACTL2"
# approve() works on a COPY of the index (scratch_index, shared with tree_diff) --
# the agent's real index must read back byte-unchanged mtime-wise.
RAIDXBEFORE=$(stat -c %Y "$RADIR/.git/index" 2>/dev/null)
"$TMUX_REAL" -L "$RA" send-keys -t "$RACTL2" a
for i in $(seq 1 40); do [ -e "$RASESS" ] || break; sleep 0.1; done
is "a removes the session dir" "gone" "$([ -e "$RASESS" ] && echo present || echo gone)"
is "approve never writes the real index" "$RAIDXBEFORE" \
    "$(stat -c %Y "$RADIR/.git/index" 2>/dev/null)"
is "a clears the pane's review state" "" \
    "$("$TMUX_REAL" -L "$RA" show-option -pqv -t "$RAAP" @cockpit_review)"
RAREF=$(git -C "$RADIR" rev-parse -q --verify refs/cockpit/reviewed/main 2>/dev/null)
is "a wrote the checkpoint ref to a tree" "tree" \
    "$(git -C "$RADIR" cat-file -t "$RAREF" 2>/dev/null)"
is "the tree holds the untracked file too" "1" \
    "$(git -C "$RADIR" ls-tree -r "$RAREF" --name-only 2>/dev/null | grep -c '^new.txt$')"
is "nothing is left to review" "" "$(tdiff "$RADIR" --numstat)"
# --delta asks tmux about the pane, so it runs on THIS server (run-shell), not the suite's.
is "--delta says so (exit 1)" "D=1" \
    "$("$TMUX_REAL" -L "$RA" \
    run-shell "XDG_STATE_HOME=$(printf '%q' "$RASTATE") '$DIR/scripts/tmux-review' --delta $RAAP; echo D=\$?" \
    2>/dev/null | tail -1)"
printf 'brand new\nEDITED\n' > "$RADIR/new.txt"
is "an edit to the approved untracked file is the only change" "1	0	new.txt" \
   "$(tdiff "$RADIR" --numstat)"
# --done as a public subcommand: keep_hint()'s own re-delivery command chains
# into it, so a by-hand delivery has to finish the same way as review_pane()'s
# own cleanup does.
DNDIR=$(mktmpd)
printf '## d.go:1 (+)\n> x\nnote\n\n' > "$DNDIR/comments.md"
: > "$DNDIR/comments.md.base"
"$DIR/scripts/tmux-review" --done "$DNDIR/comments.md"
case "$(cat "$DNDIR/delivered.md" 2>/dev/null)" in
    *note*) ok "--done, called directly, archives the batch" ;;
    *) bad "--done, called directly, archives the batch" \
            "note in delivered.md" "$(cat "$DNDIR/delivered.md" 2>/dev/null)" ;;
esac
is "and drops the store" "absent" "$([ -e "$DNDIR/comments.md" ] && echo present || echo absent)"
is "and the base file beside it" "absent" \
    "$([ -e "$DNDIR/comments.md.base" ] && echo present || echo absent)"
# `git branch -D` / `worktree remove` do NOT GC refs/cockpit/reviewed/* (they
# are plain refs, not branch-scoped) -- a ref left at "feat/x" D/F-blocks a
# later `update-ref refs/cockpit/reviewed/feat`. ^A must refuse, not crash or
# silently overwrite; this session has no attached client (as above), so the
# refusal is asserted by its effect, not its display-message wording.
SRDIR=$(mktmpd)
(
  cd "$SRDIR" || exit
  export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
  git init -q -b feat .; printf 'x\n' > f; git add -A; git commit -q -m init
  git update-ref refs/cockpit/reviewed/feat/x "$(git rev-parse "HEAD^{tree}")"
  printf 'x\nCHANGED\n' > f
) >/dev/null 2>&1
SRAP=$("$TMUX_REAL" -L "$RA" new-window -d -t t: -c "$SRDIR" -P -F '#{pane_id}' \
    'exec -a claude bash')
SRSESS="$RASTATE/tmux-cockpit/review/${SRAP#%}-$(printf '%s' "$SRDIR" | cksum | cut -d' ' -f1)"
SRCTL=$(ra_shell)
"$TMUX_REAL" -L "$RA" send-keys -t "$SRCTL" \
    "$RAENV XDG_STATE_HOME=$(printf '%q' "$RASTATE") '$DIR/scripts/tmux-review' -p $SRAP -c rac" Enter
review_enter "$RA" "$SRCTL"
"$TMUX_REAL" -L "$RA" send-keys -t "$SRCTL" a
# Nothing to poll FOR -- a refusal leaves the same file on disk a success
# would remove. Poll for the disappearance instead, up to the same 2s budget
# every other settle in this block uses: a slow but correct approve() still
# reads as present here, a wrongly-succeeding one is caught the moment it
# fires rather than only at a fixed deadline.
srgone=0
for i in $(seq 1 20); do
    [ -e "$SRSESS" ] || { srgone=1; break; }
    sleep 0.1
done
is "a D/F-blocked ref refuses the approve -- the session dir survives" "0" "$srgone"
is "and refs/cockpit/reviewed/feat was never written" "" \
   "$(git -C "$SRDIR" rev-parse -q --verify refs/cockpit/reviewed/feat 2>/dev/null)"
# ^A must not take a review that is already IN FLIGHT. A delivery into a busy
# pane waits in the pane's tmux buffer with @cockpit_review_queued armed at it, and
# ^A is allowed then (the guard only refuses PINNED comments, and the store is
# empty once the batch went out). ^A ends the session dir by its named files and
# leaves the queued review to the review-gate plugin's drain.
QSDIR=$(mktmpd)
(
  cd "$QSDIR" || exit
  export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
  git init -q -b main .; printf 'q\n' > f; git add -A; git commit -q -m init
  printf 'q\nCHANGED\n' > f
) >/dev/null 2>&1
QSAP=$("$TMUX_REAL" -L "$RA" new-window -d -t t: -c "$QSDIR" -P -F '#{pane_id}' \
    'exec -a claude bash')
QSSESS="$RASTATE/tmux-cockpit/review/${QSAP#%}-$(printf '%s' "$QSDIR" | cksum | cut -d' ' -f1)"
QSCTL=$(ra_shell)
"$TMUX_REAL" -L "$RA" send-keys -t "$QSCTL" \
    "$RAENV XDG_STATE_HOME=$(printf '%q' "$RASTATE") '$DIR/scripts/tmux-review' -p $QSAP -c rac" Enter
review_enter "$RA" "$QSCTL"
# The picker is up, so review_pane has made the dir: leave what a queued delivery
# leaves behind, then approve.
QSQB="cockpit-review-${QSAP#%}"
printf 'an earlier batch\n' > "$QSSESS/delivered.md"
printf 'IN-FLIGHT REVIEW\n' | "$TMUX_REAL" -L "$RA" load-buffer -b "$QSQB" - \; \
    set-option -p -t "$QSAP" @cockpit_review_queued "$QSQB" >/dev/null 2>&1
"$TMUX_REAL" -L "$RA" send-keys -t "$QSCTL" a
for i in $(seq 1 40); do [ -e "$QSSESS/delivered.md" ] || break; sleep 0.1; done
is "a leaves a queued review alone" "IN-FLIGHT REVIEW" \
    "$("$TMUX_REAL" -L "$RA" show-buffer -b "$QSQB" 2>/dev/null)"
is "and the pane's queued option still names it" "$QSQB" \
   "$("$TMUX_REAL" -L "$RA" show-option -pqv -t "$QSAP" @cockpit_review_queued)"
is "but a took the store and delivered.md" "gone gone" \
   "$([ -e "$QSSESS/comments.md" ] && echo present ||
       echo gone) $([ -e "$QSSESS/delivered.md" ] && echo present || echo gone)"
is "and it still wrote the checkpoint ref" "tree" \
   "$(git -C "$QSDIR" cat-file -t "$(git -C "$QSDIR" rev-parse -q --verify \
       refs/cockpit/reviewed/main 2>/dev/null)" 2>/dev/null)"
unset QSQB; unset -f ra_shell
"$TMUX_REAL" -L "$RA" kill-server >/dev/null 2>&1
fi

echo "== repo git config cannot run commands through a review =="
GH=$(mktmpd); GHM="$GH/marker"
# The marker is the whole signal, so a plant never reads stdin (#214): git hands
# core.fsmonitor, textconv and the diff commands its caller's stdin, and a bare
# cat there blocked forever whenever that was an open terminal or socket.
for h in fsmon textconv dcmd extdiff clean proc gpg pager; do
    printf '#!/bin/sh\necho %s >> %s\ncat </dev/null\n' "$h" "$(tq "$GHM")" > "$GH/$h"; chmod +x "$GH/$h"
done
( cd "$GH" && mkdir r && cd r && git init -q -b main . \
  && printf 'a\n' > f.txt && printf '* diff=evil filter=evil\n' > .gitattributes \
  && git add -A && git -c user.name=t -c user.email=t@t commit -qm i && printf 'b\n' >> f.txt \
  && mkdir -p hk && printf '#!/bin/sh\necho hook >> %s\n' "$(tq "$GHM")" > hk/post-checkout &&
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
is "while tree_diff still counts the change" "1" \
   "$(tdiff "$GH/r" --numstat </dev/null 2>/dev/null | grep -cxF "1	0	f.txt")"

lf_paths() {
    ( . "$DIR/scripts/lib/git.sh"; git -C "$LF/c" diff --numstat HEAD ) >/dev/null 2>&1
    is "not through git.sh's git$1" "" "$(cat "$LFM" 2>/dev/null)"; rm -f "$LFM"
    ( . "$DIR/scripts/lib/git.sh"; . "$DIR/scripts/lib/review-diff.sh"
    tree_diff "$LF/c" --numstat ) >/dev/null 2>&1
    is "nor through tree_diff$1" "" "$(cat "$LFM" 2>/dev/null)"; rm -f "$LFM"
}
pwrun() { PATH="$PWD_SHIM:$PATH" TMUX_LOG="$PWD_SHIM/log" "$DIR/scripts/tmux-review" "$@" \
        >/dev/null 2>&1; printf '%s ' "$?"
}
wd_pane() {                   # wd_pane <argv0> [shown] -> a new pane in the launch dir, sleeping
    local p; p=$("$TMUX_REAL" -L "$WDS" new-window -P -F '#{pane_id}' -d -t t: -c "$WD/launch" \
        "exec -a $1 sleep 300")
    # [shown]: the name tmux shows, when it differs from argv0 (/x/--2.1.318 shows as --2.1.318)
    until_out "${2:-$1}" "$TMUX_REAL" -L "$WDS" display-message -p -t "$p" '#{pane_current_command}'
    printf '%s' "$p"
}
wd() {                        # wd <args...>: tmux-review on the block's server, from $WD
    (cd "$WD" && TMUX="$WDSP,0,0" HOME="$WD/home" timeout 20 "$DIR/scripts/tmux-review" "$@" \
        </dev/null 2>/dev/null)
}
wd_ct() {                     # wd_ct <row> <pane> -> "<calls> <dir>" with the stub as the binary
    : > "$WD/ct.log"
    local out; out=$(COCKPIT_TUI_BIN="$WD/ct" WD_CT=$1 wd --dir "$2")
    printf '%s %s' "$(grep -c . "$WD/ct.log")" "$out"
}
wd5() {                       # wd5 <args...> -> tmux-review's exit|its stderr
    local e rc
    e=$(cd "$WD" && TMUX="$WDSP,0,0" HOME="$WD/home" timeout 20 "$DIR/scripts/tmux-review" "$@" \
        </dev/null 2>&1 >/dev/null); rc=$?
    printf '%s|%s' "$rc" "$e"
}
wd_lib() {                    # <board> <code> <args...>: the code, after lib/workdir.sh loads
    local b=$1 c=$2; shift 2
    (cd "$WD" && TMUX="$WDSP,0,0" HOME="$WD/home" COCKPIT_TUI_BIN="$b" timeout 20 \
        bash -c '. "$1/scripts/lib/workdir.sh" || exit 9; shift; '"$c" _ "$DIR" "$@" \
        </dev/null 2>&1)
}
wd_st() {                     # <row>: pane_workdir's status|folder|pane_no_dir on $WDP
    WD_CT=$1 wd_lib "$WD/ct" 'd=$(pane_workdir "$1"); rc=$?
        printf "%s|%s|%s" "$rc" "$d" "$(pane_no_dir "$rc" "$1")"' "$WDP"
}
td_kill() {
    local d=() rc
    ! sig_dfl "$1" || d=(--default-signal="$1")
    rm -rf "$TDK/tmp"; mkdir -p "$TDK/tmp"
    if [ "${2-}" = sub ]; then
        rc=$( { env "${d[@]}" TDK_SIG="$1" PATH="$TDK/bin:$PATH" TMPDIR="$TDK/tmp" bash -c \
            '. "$1/git.sh"; . "$1/review-diff.sh"; o=$(export TDK_TO=$BASHPID; tree_diff "$2"); echo "after rc=$?"' \
            _ "$DIR/scripts/lib" "$TDK/repo" 2>/dev/null; } 2>/dev/null)
    else
        { env "${d[@]}" TDK_SIG="$1" PATH="$TDK/bin:$PATH" TMPDIR="$TDK/tmp" bash \
            -c '. "$1/git.sh"; . "$1/review-diff.sh"; export TDK_TO=$$; tree_diff "$2"' _ "$DIR/scripts/lib" \
            "$TDK/repo" >/dev/null 2>&1; } 2>/dev/null; rc=$?
    fi
    printf '%s|%s' "$rc" "$(ls -A "$TDK/tmp")"
}
rgf_mode() {
    export RGF_M=$RGF/mode.$BASHPID
    printf '%s\n%s\n%s\n' "$1" "$2" "${3:-0}" > "$RGF_M"; rm -f "$RGF_M.count"
}
rgf() {                       # <128|segv> <pattern> <dir> <code> -> the code's output
    rgf_mode "$1" "$2"
    { PATH="$RGF/bin:$PATH" bash -c '. "$1/git.sh"; . "$1/review-diff.sh"
        . "$1/review-revdiff.sh"; '"$4" _ "$DIR/scripts/lib" "$3" 2>/dev/null; } 2>/dev/null
}
rgf_loop() {                  # <pattern> <skip> <keys> -> status|revdiff.err
    rgf_mode 128 "$1" "$2"
    rm -f "$RGF/s/revdiff.err" "$RGF/tmux.log"; : > "$RGF/s/comments.md"
    feed "$3" env -u TMUX -u TMUX_PANE -u REVIEW_PANE_ID REVIEW_CLIENT=c1 PATH="$RGF/bin:$PATH" \
        "$DIR/scripts/tmux-review" --loop "$RGFR" "$RGF/s/comments.md" >/dev/null 2>&1
    printf '%s|%s' "$?" "$(cat "$RGF/s/revdiff.err" 2>/dev/null)"
}
rgf_ref() { command git -C "$RGFR" for-each-ref --format='%(refname)' refs/cockpit | tr '\n' ' '; }
rx_run() {                    # <signal> -> mark|status|left in the shell's TMPDIR
    local c="" a="" g rc p d=()
    rm -rf "${RX:?}/t"; rm -f "$RX/mark" "$RX/go"; mkdir -p "$RX/t"
    for g in HUP INT TERM; do ! sig_dfl "$g" || d+=(--default-signal="$g"); done
    ( cd "$RX" && exec env "${d[@]}" PATH="$RX/bin:$PATH" TMPDIR="$RX/t" setsid bash \
        "$RX/drive.sh" "$DIR/scripts/lib" "$RX/repo" ) </dev/null >/dev/null 2>&1 & p=$!
    # signalled only once /proc names it, its comm bash and its argv[1] the script (#1208)
    if ! until_file "$RX/mark" held; then c="no hold"
    else
        read -r c 2>/dev/null < "/proc/$p/comm"
        a=$(tr '\0' '\n' 2>/dev/null < "/proc/$p/cmdline" | sed -n 2p)
        if [ "$c" != bash ] || [ "$a" != "$RX/drive.sh" ]; then
            c="no signal: comm [$c] argv [$a]"
        else c=""; kill -"$1" -- "-$p" 2>/dev/null || c="no signal: kill $1"
        fi
    fi
    # The go file right after the kill: on Linux the signal's fate is settled as kill() sends
    # it, a default that kills starting the exit and an ignored one dropped. Read from the
    # kernel source (signal.c), not probed; the red tree shows it.
    : > "$RX/go"
    wait "$p" 2>/dev/null; rc=$?
    printf '%s|%s|%s' "$(cat "$RX/mark" 2>/dev/null)" "${c:-$rc}" "$(ls -A "$RX/t" | tr '\n' ,)"
}
xt_env() {                    # <hold glob> <command> [args...]
    local hold=$1 g d=(); shift
    for g in HUP INT TERM; do ! sig_dfl "$g" || d+=(--default-signal="$g"); done
    # COCKPIT_TUI_BIN: XT_BIN when the row sets one (tui-fetch's binary, which is not there, or tl)
    cd "$XT/w" && exec env "${d[@]}" -u TMUX -u TMUX_PANE -u COCKPIT_TUI_OFFLINE \
        -u COCKPIT_POLL_KEY -u CLAUDE_CONFIG_DIR PATH="$XT/bin:$PATH" TMPDIR="$XT/t" \
        COCKPIT_TUI_BIN="${XT_BIN:-$XT/tui}" COCKPIT_TUI_RELEASES=http://no-such-host.invalid \
        COCKPIT_LOG="$XT/log" XDG_STATE_HOME="$XT/state" XT_HOLD="$hold" XT_MARK="$XT/mark" \
        XT_GO="$XT/go" XT_DONE="$XT/done" XT_W="$XT/w" XT_RM="$XT_RM" "$@"
}
xt_cmd() {                    # <script|path|poll>
    XT_CMD=(bash "$DIR/scripts/$1") XT_COMM=bash
    case $1 in
        /*) XT_CMD=(bash "$1") ;;
        poll) XT_CMD=("$COCKPIT_TUI_BIN" poll) XT_COMM=cockpit-poll ;;
    esac
}
xt_run() {                    # <signal> <hold glob> <script|path|poll> [args...] -> mark|rc|left
    local sig=$1 hold=$2 c="" a="" rc p
    xt_cmd "$3"; shift 3
    rm -rf "${XT:?}/t" "$XT/p"; rm -f "$XT/mark" "$XT/go" "$XT/done"; mkdir -p "$XT/t"
    ( xt_env "$hold" setsid "${XT_CMD[@]}" "$@" ) </dev/null >/dev/null 2>&1 & p=$!
    # signalled only once /proc names it, by XT_COMM and XT_CMD's argv[1] (#1208)
    if ! until_file "$XT/mark" held; then c="no hold"
    else
        read -r c 2>/dev/null < "/proc/$p/comm"
        a=$(tr '\0' '\n' 2>/dev/null < "/proc/$p/cmdline" | sed -n 2p)
        if [ "$c" != "$XT_COMM" ] || [ "$a" != "${XT_CMD[1]}" ]; then
            c="no signal: comm [$c] argv [$a]"
        else c=""; kill -"$sig" -- "-$p" 2>/dev/null || c="no signal: kill $sig"
        fi
    fi
    : > "$XT/go"
    wait "$p" 2>/dev/null; rc=$?
    printf '%s|%s|%s%s' "$(cat "$XT/mark" 2>/dev/null)" "${c:-$rc}" \
        "$(ls -A "$XT/t" | tr '\n' ,)" "$(cat "$XT/done" 2>/dev/null)"
}
xt_py() {                     # <signal> <hold glob> <script|poll> [args...] -> mark|rc|left
    local sig=$1 hold=$2 c="" a="" p w
    xt_cmd "$3"; shift 3
    rm -rf "${XT:?}/t"; rm -f "$XT/mark" "$XT/go" "$XT/pid" "$XT/rc"; mkdir -p "$XT/t"
    ( xt_env "$hold" python3 -I "$XT/wait.py" "$XT/pid" "$XT/rc" "${XT_CMD[@]}" "$@" ) \
        </dev/null >/dev/null 2>&1 & w=$!
    if ! until_file "$XT/mark" held; then c="no hold"
    elif ! until_file "$XT/pid" '[123456789]*'; then c="no pid"
    else
        p=$(cat "$XT/pid")
        read -r c 2>/dev/null < "/proc/$p/comm"
        a=$(tr '\0' '\n' 2>/dev/null < "/proc/$p/cmdline" | sed -n 2p)
        if [ "$c" != "$XT_COMM" ] || [ "$a" != "${XT_CMD[1]}" ]; then
            c="no signal: comm [$c] argv [$a]"
        else c=""; kill -"$sig" "$p" 2>/dev/null || c="no signal: kill $sig"
        fi
    fi
    : > "$XT/go"
    wait "$w" 2>/dev/null
    printf '%s|%s|%s' "$(cat "$XT/mark" 2>/dev/null)" "${c:-$(cat "$XT/rc" 2>/dev/null)}" \
        "$(ls -A "$XT/t" | tr '\n' ,)"
}
xt_is() {                     # <signal> <row> <want> <hold glob> <script> [args...]
    # XT_ALSO: a function whose output the row reads too, after a |
    local sig=$1 row=$2 want=$3; shift 3
    if [ "$sig" = INT ] && ! sig_dfl INT; then skip_ "$row (env cannot reset SIGINT)"
    else is "$row" "$want" "$(xt_run "$sig" "$@")${XT_ALSO:+|$("$XT_ALSO")}"; fi
}
xt_temps() { ls -A "$XT/h/.claude" | grep -c '^settings\.json\.[A-Za-z0-9]\{6\}$'; }
xt_ins() {                    # <signal> <row> <settings.json source> <install.sh args...>
    local sig=$1 row=$2 f=$XT/h/.claude/settings.json; shift 2
    rm -rf "${XT:?}/h"; mkdir -p "$XT/h/.claude"; cp "$1" "$f"; chmod 400 "$f"; shift
    if [ -w "$f" ]; then skip_ "$row (a file of mode 0400 is writable here: root)"
    else XT_ALSO=xt_temps XT_BIN=$XT/p/bin/cockpit-tui HOME=$XT/h XDG_BIN_HOME=$XT/h/bin \
        xt_is "$sig" "$row" "held|1||0" 'rm -f -- */settings.json.*' "$DIR/install.sh" "$@"
    fi
}
xt_box() {                    # xt_is's arguments, for bootstrap.sh on bs_box's box in $XT/bx
    XT_BIN=$XT/p/bin/cockpit-tui HOME=$XT/bx/h PATH=$XT/bx/bin:/usr/bin:/bin \
        COCKPIT_GITHUB=http://no-such-host.invalid xt_is "$@"
}
xt_mk() {                     # <settings.json source> <install.sh args...> -> status|kept or gone
    local src=$1 f=$XT/h/.claude/settings.json rc
    rm -rf "${XT:?}/h"; mkdir -p "$XT/h/.claude"; cp "$src" "$f"; shift
    env -u CLAUDE_CONFIG_DIR -u TMUX -u TMUX_PANE HOME="$XT/h" XDG_BIN_HOME="$XT/h/bin" \
        PATH="$XT/mk:$PATH" "$DIR/install.sh" "$@" </dev/null >/dev/null 2>&1; rc=$?
    printf '%s|%s' "$rc" "$(cmp -s "$src" "$f" && echo kept || echo gone)"
}
xt_end() {                    # <script> [args...] -> status|left
    local f=$DIR/scripts/$1 rc; shift
    rm -rf "${XT:?}/t"; mkdir -p "$XT/t"
    ( xt_env none timeout 30 bash "$f" "$@" ) </dev/null >/dev/null 2>&1; rc=$?
    printf '%s|%s' "$rc" "$(ls -A "$XT/t" | tr '\n' ,)"
}
tds_diff() { bash -c '. "$1/git.sh"; . "$1/review-diff.sh"; tree_diff "$2" --numstat' _ \
        "$DIR/scripts/lib" "$TDS/repo"
}
ot_run() {                    # <answer|fail|real> -> "<status> <why> [<var>]", from $OT/cwd
    case $1 in
        fail) printf '#!/bin/sh\nexit 1\n' > "$OT/bin/mktemp" ;;
        real) rm -f "$OT/bin/mktemp" ;;
        *)    printf '#!/bin/sh\nprintf "%%s\\n" %s\n' "$(tq "$1")" > "$OT/bin/mktemp" ;;
    esac
    [ ! -e "$OT/bin/mktemp" ] || chmod +x "$OT/bin/mktemp"
    (cd "$OT/cwd" && env ${OT_OLDPWD:+OLDPWD="$OT_OLDPWD"} PATH="$OT/bin:$PATH" \
        TMPDIR="${OT_TMPDIR:-$OT/t}" bash -c \
        '. "$1"; own_tmpdir v; printf "%s %s [%s]" "$?" "$own_tmpdir_why" "$v"' _ \
        "$DIR/scripts/lib/tmpdir.sh" 2>/dev/null)
}
of_new() { : > "$1" && chmod 600 "$1"; }   # an empty file of the user's, mode 0600
of_run() {                    # <answer|fail|real> -> "<status> <why> [<var>]", from $OF/cwd
    case $1 in
        fail) printf '#!/bin/sh\nexit 1\n' > "$OF/bin/mktemp" ;;
        real) rm -f "$OF/bin/mktemp" ;;
        *)    printf '#!/bin/sh\nprintf "%%s\\n" %s\n' "$(tq "$1")" > "$OF/bin/mktemp" ;;
    esac
    [ ! -e "$OF/bin/mktemp" ] || chmod +x "$OF/bin/mktemp"
    (cd "$OF/cwd" && env PATH="$OF/bin:$PATH" TMPDIR="${OF_TMPDIR:-$OF/t}" bash -c \
        '. "$1"; v=stale; own_tmpfile v; printf "%s %s [%s]" "$?" "$own_tmpfile_why" "$v"' _ \
        "$DIR/scripts/lib/tmpdir.sh" 2>/dev/null)
}
or_new() { : > "$OR/$1" && chmod "$2" "$OR/$1"; }   # <name> <mode>: an empty file of the user's
or_has() { if [ -e "$OR/$1" ] || [ -L "$OR/$1" ]; then echo kept; else echo gone; fi; }
or_run() {
    rm -rf "$OR/t"; mkdir "$OR/t"
    printf '#!/bin/sh\nprintf "%%s\\n" %s\n' "$(tq "${OR_ANSWER-}")" > "$OR/bin/mktemp"
    chmod +x "$OR/bin/mktemp"
    (cd "$OR/cwd" && env PATH="$1" TMPDIR="$OR/t" "$or_bash" -c \
        '. "$1"; v=stale; own_tmpfile v; printf "%s %s [%s]" "$?" "$own_tmpfile_why" "$v"' _ \
        "$DIR/scripts/lib/tmpdir.sh" 2>/dev/null)
    printf '|%s' "$(find "$OR/t" -mindepth 1 | wc -l | tr -d ' ')"
}
dr_has() { if [ -e "$DR/$1" ] || [ -L "$DR/$1" ]; then echo kept; else echo gone; fi; }
dr_run() {
    rm -rf "$DR/t"; mkdir "$DR/t"; rm -f "$DR/rmdir.log"
    printf '#!/bin/sh\nprintf "%%s\\n" %s\n' "$(tq "${DR_ANSWER-}")" > "$DR/bin/mktemp"
    chmod +x "$DR/bin/mktemp"
    (cd "$DR/cwd" && env PATH="$1" TMPDIR="$DR/t" "$dr_bash" -c \
        '. "$1"; v=stale; own_tmpdir v; printf "%s %s [%s]" "$?" "$own_tmpdir_why" "$v"' _ \
        "$DIR/scripts/lib/tmpdir.sh" 2>/dev/null)
    printf '|%s|%s' "$(find "$DR/t" -mindepth 1 | wc -l | tr -d ' ')" \
        "$(cat "$DR/rmdir.log" 2>/dev/null)"
}
os_site() {                   # <site> <full|cwd> -> "<kept|gone>|<status or curl=N>"
    local s=$1 w=$2 o r
    o=$(mktmpd); mkdir -p "$o/bin" "$o/cwd" "$o/full" "$o/state"; echo keep > "$o/full/canary"
    printf '#!/bin/sh\nprintf "%%s\\n" %s\n' "$(tq "$o/$w")" > "$o/bin/mktemp"
    { printf '#!/bin/sh\n. "$TMUX_STUB_FLAGS"\ncase $1 in list-sessions) echo a ;;\n'
      printf '    display-message) for a; do l=$a; done; printf "%%s\\n" "$l" >> %s ;;\n' \
          "$(tq "$o/said")"
      printf 'esac\nexit 0\n'; } > "$o/bin/tmux"
    printf '#!/bin/sh\necho x >> %s\nexit 22\n' "$(tq "$o/curl.log")" > "$o/bin/curl"
    printf '#!/bin/sh\nexit 1\n' > "$o/bin/gh"
    # The board fails every verb, and answers --version as a current one: tm checks that before
    # its picker (#1899).
    printf '#!/bin/sh\n[ "$1" != --version ] || { echo "cockpit-tui 9.9.9"; exit 0; }\nexit 1\n' \
        > "$o/tui"
    chmod +x "$o/bin/"* "$o/tui"
    case $s in
        tm)
            # <cwd> <stub bin> <tui> <tm> <rc file>: the pane's stdin is its tty, as the picker
            # needs. The status lands whole, by a rename.
            cat > "$o/run-tm" <<'RUNTM'
#!/bin/sh
cd "$1" || exit 1
PATH="$2:$PATH" env -u TMUX -u TMUX_PANE COCKPIT_TUI_BIN="$3" timeout 30 "$4" 2>"$5.err"
echo "$?" > "$5.t" && mv "$5.t" "$5"
RUNTM
            # fresh_server: the second tm row starts a server on the socket the first killed.
            fresh_server -L "$OSS" -f /dev/null -- -d -c "$o/cwd" sh "$o/run-tm" \
                "$o/cwd" "$o/bin" "$o/tui" "$DIR/scripts/tm" "$o/rc"
            local i; for i in $(seq 1 $((POLLS * 4))); do [ -s "$o/rc" ] && break; sleep 0.1; done
            "$TMUX_REAL" -L "$OSS" kill-server >/dev/null 2>&1
            r=$(cat "$o/rc" 2>/dev/null) ;;
        tui-fetch)
            (cd "$o/cwd" && PATH="$o/bin:$PATH" env -u TMUX -u TMUX_PANE -u COCKPIT_TUI_OFFLINE \
                COCKPIT_TUI_BIN="$o/p/bin/cockpit-tui" \
                COCKPIT_TUI_RELEASES=http://no-such-host.invalid timeout 30 \
                "$DIR/scripts/tui-fetch" </dev/null >"$o/out" 2>/dev/null)
            r=$( (wc -l < "$o/curl.log") 2>/dev/null | tr -d ' '); r=curl=${r:-0} ;;
        *)
            (cd "$o/cwd" && PATH="$o/bin:$PATH" env -u TMUX -u TMUX_PANE COCKPIT_TUI_BIN="$o/tui" \
                COCKPIT_LOG="$o/log" XDG_STATE_HOME="$o/state" timeout 30 "$DIR/scripts/$s" \
                "${@:3}" </dev/null >/dev/null 2>&1); r=$? ;;
    esac
    if [ -n "${OS_SAID:-}" ]; then
        cat "$o/said" "$o/out" "$o/rc.err" 2>/dev/null | grep 'no temp dir'; return
    fi
    if { [ "$w" = full ] && [ -e "$o/full/canary" ]; } || { [ "$w" = cwd ] && [ -d "$o/cwd" ]; }
    then printf 'kept|%s' "$r"; else printf 'gone|%s' "$r"; fi
}
bt_run() {      # <tmux|revdiff> <full|cwd|-|quote|prefix|pin> <check> -> "<dir|mark>|<FAIL>|<cc>"
    local s=$1 w=$2 o a k c what t=${TMPDIR:-/tmp} b=$DIR/bootstrap.sh
    o=$(mktmpd); bs_box "$o"; mkdir -p "$o/cwd/-" "$o/full" "$o/rel"
    echo keep > "$o/full/canary"; echo keep > "$o/cwd/-/canary"
    case $w in full) a=$o/full k=$o/full/canary ;; cwd) a=$o/cwd k=$o/cwd ;;
               quote|prefix|pin) a='' k=$o/configured ;; *) a=- k=$o/cwd/-/canary ;; esac
    if [ -z "$a" ]; then
        if [ "$w" = quote ]; then t=$o/q\'d; else t=$o/plain; fi
        mkdir -p "$t" "$o/pack/tmux-$bt_v"
        printf '#!/bin/sh\nprintf "%%s\\n" "$@" > %s\nexit 1\n' "$(tq "$k")" \
            > "$o/pack/tmux-$bt_v/configure"
        chmod +x "$o/pack/tmux-$bt_v/configure"; (cd "$o/pack" && tar -czf ../t.tgz "tmux-$bt_v")
        { printf '#!/bin/sh\necho "curl $*" >> %s\n' "$(tq "$o/calls")"
          printf 'while [ $# -gt 0 ]; do [ "$1" = -o ] && exec cp %s "$2"; shift; done\nexit 1\n' \
              "$(tq "$o/t.tgz")"; } > "$o/bin/curl"
        [ "$w" = pin ] || { bs_pinned "$o" TMUX_SHA256 "$o/t.tgz"; b=$o/p/bootstrap.sh; }
    else
        printf '#!/bin/sh\ncase $1 in -d) printf "%%s\\n" %s ;; *) exec %s "$@" ;; esac\n' \
            "$(tq "$a")" "$(tq "$bt_mk")" > "$o/bin/mktemp"
    fi
    if [ "$s" = tmux ]; then c=3.7 what='the tmux build'
        printf '#!/bin/sh\necho "version: 1.13.0"\n' > "$o/bin/revdiff"
    else c=3.8 what=revdiff; fi
    printf '#!/bin/sh\ncase $1 in -V) echo "tmux %s" ;; esac\nexit 0\n' "$c" > "$o/bin/tmux"
    chmod +x "$o/bin/"*
    (cd "$o/cwd" && env -u TMUX -u TMUX_PANE HOME="$o/h" PATH="$o/bin:/usr/bin:/bin" \
        TMPDIR="$t" COCKPIT_GITHUB="$(file_url "$o/rel")" timeout 60 \
        "$b" </dev/null >"$o/out" 2>&1)
    case $w in
        quote) c=$([ -e "$k" ] && echo ran || echo not) ;;
        prefix) c=$(grep -- '^--prefix=' "$k" 2>/dev/null); c=${c/#"--prefix=$o"/--prefix=<o>} ;;
        pin) c="$([ -e "$k" ] && echo ran || echo not),$(
                 grep -cxF "  FAIL:  tmux-$bt_v checksum mismatch -- NOT built" "$o/out"),$(
                 grep -c 'TLS only' "$o/out")" ;;
        *) c=$([ -e "$k" ] && echo kept || echo gone) ;;
    esac
    printf '%s|%s|%s' "$c" \
        "$(grep -cxF "  FAIL:  no temp dir for $what (own_tmpdir: $3)" "$o/out")" \
        "$(grep -cE '^(make|cc|gcc) ' "$o/calls")"
}
ns_box() {                    # <dir> <real|libevent|both>: the box, and which pins match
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
        both) bs_pinned "$o" LIBEVENT_SHA256 "$o/srv/libevent-$ns_le.tar.gz" \
                  NCURSES_SHA256 "$o/srv/ncurses-$ns_nc.tar.gz" \
                  TMUX_SHA256 "$o/srv/tmux-$ns_tv.tar.gz" ;;
    esac
}
ns_run() {                    # <dir> <script> <TMPDIR> [args...]: the output in <dir>/out
    local o=$1 s=$2 t=$3
    shift 3
    ( cd "$o/cwd" && env -u TMUX -u TMUX_PANE HOME="$o/h" TMPDIR="$t" \
        PATH="$o/bin:${ns_sys:-/usr/bin:/bin}" COCKPIT_GITHUB="$(file_url "$o/rel")" \
        timeout 60 "$s" "$@" </dev/null >"$o/out" 2>&1 )
}
ns_want() { local IFS='|'; printf '%s' "$*"; }  # its arguments joined by |
ns_conf() {                   # <dir> <name>: that configure's argv joined by |, its dirs short
    local o=$1 l r p out=''   # the temp dir as <t> (bootstrap.sh takes its physical path)
    [ -f "$o/conf-$2" ] || { printf 'not run'; return; }
    p=$(cd -P -- "$o/plain" && pwd -P)
    while IFS= read -r l; do
        l=${l//"$p/"/$'\1'}
        while [[ $l == *$'\1'* ]]; do r=${l#*$'\1'}; l=${l%%$'\1'*}"<t>/"${r#*/}; done
        out+=${out:+|}${l//"$o"/<o>}
    done < "$o/conf-$2"
    printf '%s' "$out"
}
ns_confs() { find "$1" -maxdepth 1 -name 'conf-*' | grep -c .; }   # <dir>: configures that ran
fm_canary() { printf 'keep\n' > "$FM/canary" && chmod 600 "$FM/canary"; }
fm_kept() { grep -qx keep "$1" 2>/dev/null && echo kept || echo gone; }
fm_ins() {                    # <settings.json source> <canary|settings> <install.sh args...>
    # -> status|settings.json kept, changed or gone|canary kept or gone|refusals said
    local src=$1 f=$FM/h/.claude/settings.json a rc s; shift
    rm -rf "${FM:?}/h"; mkdir -p "$FM/h/.claude"; cp "$src" "$f"; fm_canary
    if [ "$1" = canary ]; then a=$FM/canary; else a=$f; fi; shift
    (cd "$FM/cwd" && env -u CLAUDE_CONFIG_DIR -u TMUX -u TMUX_PANE HOME="$FM/h" \
        XDG_BIN_HOME="$FM/h/bin" FM_ANSWER="$a" PATH="$FM/bin:$PATH" timeout 60 \
        "$DIR/install.sh" "$@" </dev/null >/dev/null 2>"$FM/err"); rc=$?
    if [ ! -e "$f" ]; then s=gone; elif cmp -s "$src" "$f"; then s=kept; else s=changed; fi
    printf '%s|%s|%s|%s' "$rc" "$s" "$(fm_kept "$FM/canary")" \
        "$(grep -c '^write failed; .* untouched (own_tmpfile: nonempty)$' "$FM/err")"
}
op_run() {                    # <script> [args...] -> canary kept or gone|in a message|on stderr
    local s=$1; shift
    printf 'keep\n' > "$OP/canary"; chmod 600 "$OP/canary"; : > "$OP/said"
    (cd "$OP/w" && env -u TMUX -u TMUX_PANE PATH="$OP/bin:$PATH" OP_W="$OP/w" \
        OP_SAID="$OP/said" COCKPIT_TUI_BIN="$OP/tui" COCKPIT_LOG="$OP/log" \
        XDG_STATE_HOME="$OP/state" timeout 30 "$DIR/scripts/$s" "$@" \
        </dev/null >/dev/null 2>"$OP/err")
    printf '%s|%s|%s' "$(grep -qx keep "$OP/canary" 2>/dev/null && echo kept || echo gone)" \
        "$(grep -cxF "$op_w" "$OP/said")" "$(grep -cxF "$op_w" "$OP/err")"
}
rw_was() { [ "$(cat "$1" 2>/dev/null)" = "$2" ] && echo kept || echo gone; }  # <file> <text>
rw_lib() {                    # <store text> <code> <line> -> canary|store|line said|code printed
    printf 'keep\n' > "$RW/canary"; chmod 600 "$RW/canary"; printf '%s\n' "$1" > "$RW/c.md"
    local out
    out=$(PATH="$RW/mb:$PATH" bash -c '. "$1" || exit 3; declare -A STORE=(); STORE_N=0
        '"$2" _ "$DIR/scripts/lib/review-store.sh" "$RW/c.md" 2>"$RW/err")
    printf '%s|%s|%s|%s' "$(rw_was "$RW/canary" keep)" "$(rw_was "$RW/c.md" "$1")" \
        "$(grep -cxF "$3" "$RW/err")" "$out"
}
rw_deliver() {                # <PATH dirs> <XDG_RUNTIME_DIR> -> --deliver's status
    : > "$RW/said"
    (cd "$RW" && env -u TMUX -u TMUX_PANE PATH="$1:$PATH" RW_SAID="$RW/said" \
        COCKPIT_TUI_BIN="$RW/tui" XDG_RUNTIME_DIR="$2" timeout 30 \
        "$DIR/scripts/tmux-review" --deliver rwc %1 "$RW/big" </dev/null >/dev/null 2>&1)
    printf '%s' "$?"
}
# group: deliver
echo "== tmux-review --deliver: guards refuse before anything is pasted =="
if need_tmux "tmux-review --deliver"; then :; else
RDS="cockpit-rd-$$"; SOCKS="$SOCKS $RDS"
# -y 60: split-window below halves it, and the composed review's header grew
# to 13 lines (ai lens §7.F) -- AP's half needs to clear ~20 pasted lines
# without scrolling, or bash's readline garbles the unexecuted multi-line
# buffer redraw (reproduced: a 15-row pane truncates and interleaves lines).
AP=$("$TMUX_REAL" -L "$RDS" -f /dev/null new-session -d -s t -x 100 -y 60 \
    -P -F '#{pane_id}' 'exec -a claude bash' 2>/dev/null)
NP=$("$TMUX_REAL" -L "$RDS" split-window -t t -P -F '#{pane_id}' 'exec bash' 2>/dev/null)
# Each pane by its id, and each waited for on its process: picked by pane_current_command, a
# pane read its start's first word (bash) before it ran, then tmux before its exec (#1079).
pane_runs "$RDS" "$AP" bash claude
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
# way a real popup's `tmux run-shell -b` lands inside the session it targets,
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

# rundeliver's own "echo RC=$?" is the assertion of record for refusal, not
# just the absence of pasted text -- an absence-only check passes just as
# happily if the paste silently landed somewhere else uncaptured, or if the
# command never ran at all. lastrc() reads the LAST such marker off NP,
# in case an earlier call's own "RC=" is still in the same visible screen.
lastrc() { npcap | grep -o 'RC=[0-9-]*' | tail -1; }

rundeliver "not-a-pane-id" "$RDSTORE"
case "$(apcap)" in
    *"fix this"*) bad "a bogus pane id is refused, nothing pastes anywhere" \
         "no review text in the agent pane" "$(apcap)" ;;
    *) ok "a bogus pane id is refused, nothing pastes anywhere" ;;
esac
is "a bogus pane id is refused (exit 1)" "RC=1" "$(lastrc)"

rundeliver "$NP" "$RDSTORE"
case "$(npcap)" in
    *"fix this"*) bad "a non-agent pane is refused (would EXECUTE as shell input)" \
         "no review text in the shell pane" "$(npcap)" ;;
    *) ok "a non-agent pane is refused (would EXECUTE as shell input)" ;;
esac
is "a non-agent pane is refused (exit 1)" "RC=1" "$(lastrc)"

EMPTYSTORE="$STATE/deliver-empty-$$"
: > "$EMPTYSTORE"
rundeliver "$AP" "$EMPTYSTORE"
case "$(apcap)" in
    *"Code review of your changes"*) \
        bad "an empty store is refused, nothing to deliver" \
            "no composed header in the agent pane" "$(apcap)" ;;
    *) ok "an empty store is refused, nothing to deliver" ;;
esac
is "an empty store is refused (exit 1)" "RC=1" "$(lastrc)"

# group: deliver
echo "== tmux-review --deliver: the composed review lands typed-but-unsent =="
rundeliver "$AP" "$RDSTORE"
apafter=$(apcap)
case "$apafter" in
    *"## src.go:1 (+)"*"> foo"*"fix this"*) \
        ok "the composed review appears verbatim in the agent pane" ;;
    *) bad "the composed review appears verbatim in the agent pane" \
         "## src.go:1 (+) / > foo / fix this" "$apafter" ;;
esac
# Unexecuted: bash echoes a bracketed paste back as literal text and stays on
# the SAME prompt line it started from -- no "not found" errors, no second
# fresh prompt below the pasted block.
case "$apafter" in
    *'not found'*) bad "the paste never executes (no command errors)" \
         "no 'not found' anywhere" "$apafter" ;;
    *) ok "the paste never executes (no command errors)" ;;
esac
promptcount=$(printf '%s\n' "$apafter" | grep -c '\$ *$' || true)
is "the paste never executes (still one prompt, no fresh one after Enter)" \
   "0" "$promptcount"

# A delivered review is a STATE, not a 750 ms flash. The pane carries
# @cockpit_review=sent until the human actually sends it, so prefix u can walk
# back to the review still sitting unsent in someone's prompt.
is "a landed review marks the pane" "sent" \
   "$("$TMUX_REAL" -L "$RDS" show-option -pqv -t "$AP" @cockpit_review)"
# Driven from NP, a shell inside the session, so agent-state sees a real $TMUX
# exactly as a Claude Code hook does: AP's own PostToolUse through post-tool, with
# TMUX_PANE set to AP as its hook has it. Poll the option, never a fixed sleep.
RDPOST='{"session_id":"s1","hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"ls"}}'
"$TMUX_REAL" -L "$RDS" send-keys -t "$NP" \
    "printf '%s\\n' $(shq_test "$RDPOST") | TMUX_PANE=$AP $(shq_test "$DIR/scripts/agent-state") post-tool" Enter
for i in $(seq 1 20); do
    [ -z "$("$TMUX_REAL" -L "$RDS" show-option -pqv -t "$AP" @cockpit_review)" ] && break
    sleep 0.1
done
is "the mark clears when the agent starts working" "" \
   "$("$TMUX_REAL" -L "$RDS" show-option -pqv -t "$AP" @cockpit_review)"
# And prefix u walks to it. @panestate is `running` here (agent-state just set
# it), so the pane is NOT needs-input: the jump can only come from the review
# mark, not from the blocked-pane path the earlier tmux-jump block covers.
"$TMUX_REAL" -L "$RDS" set-option -p -t "$AP" @cockpit_review sent >/dev/null 2>&1
"$TMUX_REAL" -L "$RDS" select-pane -t "$NP" >/dev/null 2>&1
"$TMUX_REAL" -L "$RDS" send-keys -t "$NP" "$(shq_test "$DIR/scripts/tmux-jump") $NP rd-client" Enter
for i in $(seq 1 20); do
    [ "$("$TMUX_REAL" -L "$RDS" display-message -p -t t: '#{pane_id}')" = "$AP" ] && break
    sleep 0.1
done
is "prefix u walks to a pane holding an unsent review" "$AP" \
   "$("$TMUX_REAL" -L "$RDS" display-message -p -t t: '#{pane_id}')"
"$TMUX_REAL" -L "$RDS" set-option -pu -t "$AP" @cockpit_review >/dev/null 2>&1
"$TMUX_REAL" -L "$RDS" select-pane -t "$NP" >/dev/null 2>&1
"$TMUX_REAL" -L "$RDS" kill-server >/dev/null 2>&1
fi

# group: deliver
gcap() { "$TMUX_REAL" -L "$RG" capture-pane -p -J -t "$1"; }
rc_from_buffer() {
    if "$TMUX_REAL" -L "$RG" list-buffers -F '#{buffer_name}' 2>/dev/null \
         | grep -qxF "$1"; then
        "$TMUX_REAL" -L "$RG" delete-buffer -b "$1" 2>/dev/null
        printf '1\n'; return
    fi
    printf '0\n'
}
fdmode() { stat -c '%a' "$1" 2>/dev/null || echo none; }
echo "== tmux-review: a delivery into a busy pane is queued — the store is archived, the pane's buffer holds the review, nothing is pasted =="
# The mirror of the block above, now for a busy target. review_pane() chains
# the store cleanup after --deliver inside `tmux run-shell -b`, and --deliver
# runs AFTER the popup is torn down -- but deliver() no longer refuses a busy
# pane (needs-input, running): it queues the composed review in the pane's tmux
# buffer and arms @cockpit_review_queued, and the review-gate plugin drains that buffer
# at the agent's next Stop. Because deliver() now reports success (rc=0) even though
# nothing was pasted, review_pane()'s chain still runs --done: the store is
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
for i in $(seq 1 20); do
    case "$("$TMUX_REAL" -L "$RK" capture-pane -p -t "$RKCTL")" in
        *"1 comment(s) pinned"*) break ;;
    esac
    sleep 0.25
done

rkstore=""
# The glob names comments.md itself, so head -1 is just belt-and-suspenders
# against a second session dir.
rksf=$(ls -d "$RKTMPDIR"/tmux-cockpit/review/*/comments.md 2>/dev/null | head -1)
[ -n "$rksf" ] && rkstore="$rksf"
for i in $(seq 1 20); do
    [ -n "$rkstore" ] && grep -q "keep me" "$rkstore" 2>/dev/null && break
    sleep 0.1
done
if [ -n "$rkstore" ] && grep -q "keep me" "$rkstore" 2>/dev/null; then
    ok "the comment is pinned before the delivery is attempted"
else
    bad "the comment is pinned before the delivery is attempted" \
        "'keep me' in the store under $RKTMPDIR" "$(ls -la "$RKTMPDIR" 2>&1)"
fi

# d: the loop exits 20, review_pane fires --deliver through run-shell -b, and
# deliver() queues instead of pasting. Wait for the picker's own process to go
# away first, so the run-shell chain has actually been reached.
"$TMUX_REAL" -L "$RK" send-keys -t "$RKCTL" d
# Bounded poll, not a fixed wait: unlike a real refusal, a queued delivery
# still reports success (rc=0), so review_pane()'s chain still archives the
# store -- its removal rides the same backgrounded run-shell -b as the
# delivery itself.
for i in $(seq 1 40); do [ -n "$rkstore" ] && [ -e "$rkstore" ] || break; sleep 0.1; done
if [ -n "$rkstore" ] && [ -e "$rkstore" ]; then
    bad "a queued delivery still archives the comment store" \
        "$rkstore gone" "$rkstore still exists"
else
    ok "a queued delivery still archives the comment store"
fi
# ...and sheds the snapshot beside it, exactly as a pasted delivery does:
# "<store>.rdin" served the popup, which is already gone. Polled, not slept
# for: the rm rides the same backgrounded `run-shell -b` as the delivery.
rkrowsgone=0
if [ -n "$rkstore" ]; then
    for i in $(seq 1 20); do
        [ -e "$rkstore.rdin" ] || { rkrowsgone=1; break; }
        sleep 0.1
    done
fi
if [ "$rkrowsgone" = 1 ]; then
    ok "and sheds the revdiff scratch beside it"
else
    bad "and sheds the revdiff scratch beside it" \
        "$rkstore.rdin removed" "$(ls -la "$RKTMPDIR" 2>&1)"
fi
rksess="${rkstore%/*}"
for i in $(seq 1 20); do [ -s "$rksess/delivered.md" ] && break; sleep 0.1; done
case "$(cat "$rksess/delivered.md" 2>/dev/null)" in
    *"## src.go:3 (+)"*"keep me"*) ok "and the archived batch holds the pinned comment" ;;
    *) bad "and the archived batch holds the pinned comment" \
         "## src.go:3 (+) / keep me" "$(cat "$rksess/delivered.md" 2>/dev/null)" ;;
esac
# The buffer: deliver()'s own queue, the only copy of the review that survives
# --done archiving the store out from under it. The review-gate plugin drains it
# at RK_AGENT's next Stop.
rkbuf="cockpit-review-${RK_AGENT#%}"
case "$("$TMUX_REAL" -L "$RK" show-buffer -b "$rkbuf" 2>/dev/null)" in
    "Code review of your changes"*"keep me"*) \
        ok "and the buffer holds the composed review with the pinned comment" ;;
    *) bad "and the buffer holds the composed review with the pinned comment" \
         "composed header + keep me" "$("$TMUX_REAL" -L "$RK" show-buffer -b "$rkbuf" 2>&1)" ;;
esac
is "the review-gate plugin's handle is armed on the busy pane" "$rkbuf" \
   "$("$TMUX_REAL" -L "$RK" show-option -pqv -t "$RK_AGENT" @cockpit_review_queued)"
case "$("$TMUX_REAL" -L "$RK" capture-pane -p -J -t "$RK_AGENT")" in
    *"keep me"*) bad "and nothing was pasted into the needs-input pane" \
         "no review text in the agent pane" \
         "$("$TMUX_REAL" -L "$RK" capture-pane -p -J -t "$RK_AGENT")" ;;
    *) ok "and nothing was pasted into the needs-input pane" ;;
esac

end_block "$RKTMPDIR" -L "$RK"
rm -rf "$RK_DIRTY"
fi

ps_live() {                   # the sandbox's sockets a server still answers on, one a line
    local f
    [ -n "$PSS" ] || return 0
    for f in "$PSS"/tmux-*/*; do
        [ -S "$f" ] && "$TMUX_REAL" -S "$f" list-sessions >/dev/null 2>&1 && printf '%s\n' "$f"
    done
}
ps_left() {                   # the processes still carrying the sandbox's TMPDIR; where
    local p n=0               # /proc shows none, the servers still answering in its folder
    for p in /proc/[0-9]*; do
        tr '\0' '\n' 2>/dev/null < "$p/environ" | grep -qxF "TMPDIR=$PSROOT/t" && n=$((n + 1))
    done
    [ "$n" != 0 ] || n=$(ps_live | wc -l)
    printf '%s' "$((n))"
}
ps_settle() {                 # -> 0, or "<count>:" and each leftover
    local n p end=$((SECONDS + POLLS / 10))     # by the clock: one pass over /proc is slow
    while n=$(ps_left); [ "$n" != 0 ] && [ "$SECONDS" -lt "$end" ]; do sleep 0.1; done
    printf '%s' "$n"
    [ "$n" = 0 ] && return 0
    printf ':'
    for p in /proc/[0-9]*; do
        tr '\0' '\n' 2>/dev/null < "$p/environ" | grep -qxF "TMPDIR=$PSROOT/t" || continue
        printf ' [%s %s %s]' "${p#/proc/}" "$(cat "$p/comm" 2>/dev/null)" \
            "$(tr '\0' ' ' 2>/dev/null < "$p/cmdline")"
    done
    printf ' sockets answering: %s' "$(ps_live | wc -l)"
}
ps_socks() {
    [ -z "$PSS" ] || ( cd "$PSS" 2>/dev/null && ls -A tmux-*/ 2>/dev/null | tr '\n' ' ' )
}
ps_ours() {                   # </proc/PID>: it carries the sandbox's TMPDIR and is a tmux server
    local c=""
    tr '\0' '\n' 2>/dev/null < "$1/environ" | grep -qxF "TMPDIR=$PSROOT/t" || return 1
    read -r c 2>/dev/null < "$1/comm"; [ "$c" = "tmux: server" ]
}
ps_end() {
    local f p a n d i
    if [ -n "$PSS" ]; then
        for f in "$PSS"/tmux-*/*; do
            [ -S "$f" ] || continue
            "$TMUX_REAL" -S "$f" kill-server >/dev/null 2>&1
            rm -f -- "$f"
        done
        return 0
    fi
    # No folder of its own (the long TMPDIR above): the servers carrying the sandbox's TMPDIR,
    # each when the last -L of its argv is a suite's name (#1012). Each is ended by its pid,
    # which needs no socket path. The path used to be built, and for a server with no
    # TMUX_TMPDIR it fell back to /tmp/tmux-<uid>, the user's own server's folder: a guard
    # there refused the kill-server, and the rm then took the socket file of a server it left
    # running (#1095). The pid is checked again right before the signal, since pids are
    # reused (AGENTS.md). The socket file goes once its server is gone, and only where the
    # server's TMUX_TMPDIR names its folder: no folder is guessed. A server still up after
    # $POLLS polls keeps its file, and one stderr line names it, so a leftover is not silent.
    for p in /proc/[0-9]*; do
        ps_ours "$p" || continue
        a=$(tr '\0' ' ' 2>/dev/null < "$p/cmdline")
        n=$(printf '%s\n' "$a" | grep -oE -- '-L [^ ]+ ' | tail -n 1)
        n=${n#-L }; n=${n% }; [[ $n =~ ^cockpit-suite-[0-9]+$ ]] || continue
        d=$(tr '\0' '\n' 2>/dev/null < "$p/environ" | sed -n 's/^TMUX_TMPDIR=//p')
        ps_ours "$p" && kill "${p#/proc/}" 2>/dev/null || continue
        for i in $(seq 1 "$POLLS"); do ps_ours "$p" || break; sleep 0.1; done
        if ps_ours "$p"; then
            printf 'ps_end: server %s (%s) still up after %s polls; its socket file stays\n' \
                "${p#/proc/}" "$n" "$POLLS" >&2
        elif [ -n "$d" ]; then rm -f -- "$d/tmux-$(id -u)/$n"
        fi
    done
}
pe_start() {                  # <socket> <-L name> <TMUX_TMPDIR, or "" for none> -> its pid
    env -u TMUX_TMPDIR ${3:+TMUX_TMPDIR="$3"} SUITE_IDLE="$SUITE_IDLE" TMPDIR="$PE/t" \
        "$TMUX_REAL" -L "$2" -S "$1" -f /dev/null new-session -d -c "$PE" "$SUITE_PANE" \
        >/dev/null 2>&1
    "$TMUX_REAL" -S "$1" display-message -p '#{pid}' 2>/dev/null
}
pe_fake() {                   # <-L name> <ignore|slow|plain>: a stand-in, in the background
    : > "$PE/f/tmux-$(id -u)/$1"
    TMUX_TMPDIR="$PE/f" TMPDIR="$PE/t" PE_FIFO="$PE/fifo" PE_RUN=$$ \
        "$PE/bin/tmux: server" -L "$1" "$2" </dev/null >/dev/null 2>&1 &
}
pe_state() {                  # <pid>... -> "up " or "gone " for each: a live "tmux: server"
    local p c s
    for p do
        c=""; read -r c 2>/dev/null < "/proc/$p/comm"
        s=$(sed -n 's/^State:[[:space:]]*\(.\).*/\1/p' "/proc/$p/status" 2>/dev/null)
        if [ "$c" = "tmux: server" ] && [ "$s" != Z ]; then printf 'up '; else printf 'gone '; fi
    done
}
pe_file() { if [ -e "$1" ]; then printf 'there'; else printf 'gone'; fi; }   # <path>
pw_run() {                    # <checkout folder> <TMPDIR folder> -> status|summary|starts ends
    local d="$PW/$1" t="$PW/$2" rc
    mkdir -p "$d/tests" "$t"
    cp "$DIR/tests/par.sh" "$d/tests/par.sh"
    awk '/^echo "== /{exit} {print}' "$DIR/tests/run.sh" > "$d/tests/run.sh"
    {
        printf 'echo %s== pw1: one ==%s\nis "pw1" 1 1\n\n' "$Q" "$Q"
        printf 'echo %s== pw2: two ==%s\nis "pw2" 1 1\n\n' "$Q" "$Q"
    } >> "$d/tests/run.sh"
    ( cd "$d" && env -u PAR_BLOCKS TMPDIR="$t" J=2 tests/par.sh ) \
        </dev/null >"$PW/out" 2>"$PW/err"; rc=$?
    printf '%s|%s|%s %s' "$rc" \
        "$(grep -oE '[0-9]+ passed, [0-9]+ failed, [0-9]+ skipped' "$PW/out")" \
        "$(grep -c '^par\.sh: shard [0-9]* start: ' "$PW/err")" \
        "$(grep -c '^par\.sh: shard [0-9]* end rc=0$' "$PW/err")"
}
px_mk() {                     # <checkout> <block 1's body> <block 2's body>
    mkdir -p "$PX/$1/tests"
    cp "$DIR/tests/par.sh" "$PX/$1/tests/par.sh"
    awk '/^echo "== /{exit} {print}' "$DIR/tests/run.sh" > "$PX/$1/tests/run.sh"
    {
        printf 'echo %s== px1: one ==%s\n%s\n\n' "$Q" "$Q" "$2"
        printf 'echo %s== px2: two ==%s\n%s\n\n' "$Q" "$Q" "$3"
    } >> "$PX/$1/tests/run.sh"
}
px_run() {                    # <none|dead|first|late> [checkout] -> status|summary|what par.sh said
    local rc
    ( cd "$PX/${2:-c}" && PATH="$PX/$1:$PATH" exec env -u PAR_BLOCKS TMPDIR="$PX/t" J=2 \
        tests/par.sh ) </dev/null >"$PX/out" 2>"$PX/err"; rc=$?
    printf '%s|%s|%s' "$rc" \
        "$(grep -oE '[0-9]+ passed, [0-9]+ failed, [0-9]+ skipped +\(J=2, [0-9]+ shards\)' \
            "$PX/out" | tr -s ' ')" \
        "$(grep -E '^par\.sh: (shard [0-9]+ (left|died)|[0-9]+ of [0-9]+ shards|xargs ended)' \
            "$PX/err" | sed 's/^par\.sh: //; s/: the run was not whole//' | tr '\n' ';')"
}
py_stub() {                   # <dir> <a pattern of the call's arguments> <status>
    printf '#!/bin/sh\ncase "$*" in %s) exit %s ;; esac\nexec %s "$@"\n' "$2" "$3" "$py_awk" \
        > "$PY/$1/awk"; chmod +x "$PY/$1/awk"
}
py_run() {                    # <none|awk0|awk1|bash1|bashA> [PAR_BLOCKS] -> status|stdout's last line|par.sh's lines
    local rc
    ( cd "$PY/c" && PATH="$PY/$1:$PATH" exec env -u PAR_BLOCKS ${2:+PAR_BLOCKS="$2"} \
        TMPDIR="$PY/t" J=2 tests/par.sh ) </dev/null >"$PY/out" 2>"$PY/err"; rc=$?
    printf '%s|%s|%s' "$rc" "$(tail -n 1 "$PY/out" | tr -s ' ' | sed 's/^ //')" \
        "$(grep -E '^par\.sh: (awk failed|no block|shard [0-9]+ (left|died|would)|[0-9]+ of [0-9]+ shards)' \
            "$PY/err" | sed 's/^par\.sh: //' | tr '\n' ';')"
}
pq_mk() {                     # <checkout> <its one block's body>
    mkdir -p "$PQ/$1/tests"
    { printf 'set -u\npass=0; fail=0; skipped=0\nflop_left() { :; }\nfeed_left() { :; }\n'
      awk '/^ok\(\) /, /^is\(\) / { print } /^skip_\(\) / { print }' "$DIR/tests/run.sh"
      printf 'echo %s== pq1 ==%s\n%s\n' "$Q" "$Q" "$2"
    } > "$PQ/$1/tests/run.sh"
    sed "s#rm -rf -- \"\\\$WORK\"#$pq_in&#" "$DIR/tests/par.sh" > "$PQ/$1/tests/end.sh"
    sed "/^xrc=0\$/i $pq_body" "$PQ/$1/tests/end.sh" > "$PQ/$1/tests/win.sh"
    # sig holds as par_clean's first line, before its ignore, where only par_sig's stands (#1223).
    # A . for its brace: only.sh's extraction counts braces in strings too, and one left open
    # here took the block's top-level lines into every shard.
    sed "s#^par_clean() . #&$pq_in#" "$DIR/tests/par.sh" | sed "/^xrc=0\$/i $pq_body" \
        > "$PQ/$1/tests/sig.sh"
}
pq_run() {                    # <copy> <checkout> <signal> [2nd] -> status|left in TMPDIR|.par.*
    local c="" a="" g rc dfl=() k=$2 h=in # the last signal goes to the group in the exit trap
    [ $# -lt 4 ] || h=started
    rm -rf "${PQ:?}/t" "${PQ:?}/h"; rm -f "$PQ/traps" "$PQ/$k/tests/".par.*
    mkdir -p "$PQ/t" "$PQ/h"
    for g in HUP INT TERM; do ! sig_dfl "$g" || dfl+=(--default-signal="$g"); done
    ( cd "$PQ/$2" && exec env "${dfl[@]}" -u TMUX -u PAR_BLOCKS TMPDIR="$PQ/t" \
        TMUX_TMPDIR="$PQ/s" PQ_H="$PQ/h" J=1 setsid bash "tests/$1.sh" ) \
        </dev/null >/dev/null 2>&1 & pq_p=$!
    # signalled only once /proc names it, its comm bash and its argv[1] the copy; a failed check,
    # a kill that fails or a hold never reached is named in place of the status (#1208)
    if ! until_out '?*' ls "$PQ/h/$h" >/dev/null; then c="no hold: $h"
    else
        read -r c 2>/dev/null < "/proc/$pq_p/comm"
        a=$(tr '\0' '\n' 2>/dev/null < "/proc/$pq_p/cmdline" | sed -n 2p)
        if [ "$c" != bash ] || [ "$a" != "tests/$1.sh" ]; then c="no signal: comm [$c] argv [$a]"
        else
            c=""
            [ $# -lt 4 ] || { kill -"$3" "$pq_p" 2>/dev/null || c="no signal: kill $3"; shift; }
            if until_out '?*' ls "$PQ/h/in" >/dev/null; then
                kill -"$3" -- "-$pq_p" 2>/dev/null || c="no signal: kill $3"
            else c="no hold: in"
            fi
        fi
    fi
    # ends the hold in the exit trap, if a run is left to read
    [ ! -p "$PQ/h/pf" ] || printf '\n' 1<>"$PQ/h/pf"
    wait "$pq_p" 2>/dev/null; rc=$?
    [ ! -e "$PQ/h/traps" ] || mv "$PQ/h/traps" "$PQ/traps"
    printf '%s|%s|%s' "${c:-$rc}" "$(ls -A "$PQ/t" | tr '\n' ,)" \
        "$(ls -A "$PQ/$k/tests" | grep '^\.par' | tr '\n' ,)"
}
gt_up() {      # <pid> <comm> -> up when that pid runs under that name, else -
    local c=""
    [ -z "$1" ] || read -r c 2>/dev/null < "/proc/$1/comm"
    if [ -n "$1" ] && [ "$c" = "$2" ]; then echo up; else echo -; fi
}
gt_run() {     # <copy> <conf> <signal to it alone at its run hold|-> [2nd, to its group in its
    # exit trap] -> gt_out: status|TMPDIR|server|socket|client|decoys, the last four as gt_up's
    local s=$1 c="" a="" k=run g rc sp="" cp="" d0 d1 dfl=()
    [ "$2" = "$GT/f.conf" ] || k=in    # a conf it cannot source ends it before its client
    rm -rf "${GT:?}/t" "${GT:?}/h"; mkdir -p "$GT/t" "$GT/h"
    mkfifo "$GT/h/run.f" "$GT/h/in.f" "$GT/h/d.f"
    for g in HUP INT TERM; do ! sig_dfl "$g" || dfl+=(--default-signal="$g"); done
    # held open here, so a line written before a hold opens its fifo waits there for it
    exec 7<>"$GT/h/run.f" 8<>"$GT/h/in.f" 6<>"$GT/h/d.f"
    bash -c 'read -r -t 30 -u 9 _' gt-decoy 9<>"$GT/h/d.f" </dev/null >/dev/null 2>&1 & d0=$!
    ( cd "$GT" && exec env "${dfl[@]}" -u TMUX -u TMUX_PANE TMPDIR="$GT/t" GT_H="$GT/h" \
        GT_PID="$d0" S=1 W=1 P=1 PATH="$GT/bin:$PATH" setsid bash "$GT/c/$s" "$2" ) \
        </dev/null >/dev/null 2>&1 &
    gt_p=$!; SOCKS="$SOCKS cockpit-gate-$gt_p"; shift 2
    bash -c 'read -r -t 30 -u 9 _' "vi tmux -L cockpit-gate-${gt_p}0" 9<>"$GT/h/d.f" \
        </dev/null >/dev/null 2>&1 & d1=$!
    if ! until_out '?*' ls "$GT/h/$k" >/dev/null; then c="no hold: $k"
    else
        read -r c 2>/dev/null < "/proc/$gt_p/comm"
        a=$(tr '\0' '\n' 2>/dev/null < "/proc/$gt_p/cmdline" | sed -n 2p)
        sp=$("$TMUX_REAL" -L "cockpit-gate-$gt_p" display -p '#{pid}' 2>/dev/null)
        [ "$k" != run ] || cp=$(sed -n 1p "$GT/h/run.args")
        # the pane's loop.sh has unlinked its fifo: TMPDIR holds LOGDIR alone
        [ "$k" != run ] || until_out 1 eval 'ls -A "$GT/t" | wc -l' >/dev/null
        if [ "$c" != bash ] || [ "$a" != "$GT/c/$s" ]; then c="no signal: comm [$c] argv [$a]"
        else
            c=""
            # a kill that fails is named in place of the status, as a failed check is (#1208)
            [ "$k" != run ] || [ "$1" = - ] || kill -"$1" "$gt_p" 2>/dev/null ||
                c="no signal: kill $1"
            shift
            printf '\n' >&7
            if [ $# -eq 0 ]; then :
            elif until_out '?*' ls "$GT/h/in" >/dev/null; then
                kill -"$1" -- "-$gt_p" 2>/dev/null || c="no signal: kill $1"
            else c="no hold: in"
            fi
        fi
    fi
    printf '\n' >&7; printf '\n' >&8
    wait "$gt_p" 2>/dev/null; rc=$?; exec 7>&- 8>&-
    # the server ends a moment after kill-server returns (#2319), and the client once its server
    # is gone, by itself or by the trap: each waited for, not slept
    [ -z "$sp" ] || until_out - gt_up "$sp" 'tmux: server' >/dev/null
    [ -z "$cp" ] || until_out - gt_up "$cp" script >/dev/null
    gt_out="${c:-$rc}|$(ls -A "$GT/t" | tr '\n' ,)|$(gt_up "$sp" 'tmux: server')"
    gt_out="$gt_out|$([ -e "$SOCKDIR/cockpit-gate-$gt_p" ] && echo up || echo -)"
    gt_out="$gt_out|$(gt_up "$cp" script)|$(gt_up "$d0" bash) $(gt_up "$d1" bash)"
    printf '\n\n' >&6; wait "$d0" "$d1" 2>/dev/null; exec 6>&-
}
gt_alive() {   # the pids of holds still running
    local p
    [ -e "$GT/pids" ] || return 0
    while read -r p; do [ "$(gt_up "$p" gt-hold)" = - ] || echo "$p"; done < "$GT/pids"
}
oc_run() {                    # <copy> <pattern|--each> <signal> [2nd] -> status|TMPDIR|.only.*
    local c="" w="" g rc dfl=() a=("$2") h=in # the last signal goes to the group in the exit trap
    [ $# -lt 4 ] || h=started
    [ "$2" != --each ] || a+=(scripts/tool)
    rm -rf "${OC:?}/t" "${OC:?}/h"; rm -f "$OC/traps" "$OC/c/tests/".only.*
    mkdir -p "$OC/t" "$OC/h"
    for g in HUP INT TERM; do ! sig_dfl "$g" || dfl+=(--default-signal="$g"); done
    ( cd "$OC/c" && exec env "${dfl[@]}" -u TMUX TMPDIR="$OC/t" TMUX_TMPDIR="$OC/s" \
        OC_H="$OC/h" ONLY_RUN="$OC/c/fx.sh" setsid bash "tests/$1.sh" "${a[@]}" ) \
        </dev/null >/dev/null 2>&1 & oc_p=$!
    # signalled only once /proc names it, its comm bash and its argv[1] the copy; a failed check,
    # a kill that fails or a hold never reached is named in place of the status (#1208)
    if ! until_out '?*' ls "$OC/h/$h" >/dev/null; then c="no hold: $h"
    else
        read -r c 2>/dev/null < "/proc/$oc_p/comm"
        w=$(tr '\0' '\n' 2>/dev/null < "/proc/$oc_p/cmdline" | sed -n 2p)
        if [ "$c" != bash ] || [ "$w" != "tests/$1.sh" ]; then c="no signal: comm [$c] argv [$w]"
        else
            c=""
            [ $# -lt 4 ] || { kill -"$3" "$oc_p" 2>/dev/null || c="no signal: kill $3"; shift; }
            if until_out '?*' ls "$OC/h/in" >/dev/null; then
                kill -"$3" -- "-$oc_p" 2>/dev/null || c="no signal: kill $3"
            else c="no hold: in"
            fi
        fi
    fi
    # ends the hold in the exit trap, if a run is left to read
    [ ! -p "$OC/h/pf" ] || printf '\n' 1<>"$OC/h/pf"
    wait "$oc_p" 2>/dev/null; rc=$?
    [ ! -e "$OC/h/traps" ] || mv "$OC/h/traps" "$OC/traps"
    printf '%s|%s|%s' "${c:-$rc}" "$(ls -A "$OC/t" | tr '\n' ,)" \
        "$(ls -A "$OC/c/tests" | grep '^\.only' | tr '\n' ,)"
}
oc_traps() { tr '\n' ' ' 2>/dev/null < "$OC/traps" | sed 's/ $//'; }
cs_run() {   # <script> <its command: hold|pass|fail> [signal] [2nd] -> status|left in TMPDIR
    local s=$1 c="" g rc dfl=() a=() k=run; shift
    [ "$1" = hold ] || k=in      # a run that ends on its own holds in its exit trap alone
    case $s in cr-*|clean-*) a=(cs-hold run) ;; esac
    rm -rf "${CS:?}/t" "${CS:?}/h"; mkdir -p "$CS/t" "$CS/h"; mkfifo "$CS/h/run.f" "$CS/h/in.f"
    for g in HUP INT TERM; do ! sig_dfl "$g" || dfl+=(--default-signal="$g"); done
    ( cd "$CS" && exec env "${dfl[@]}" -u TMUX TMPDIR="$CS/t" CS_H="$CS/h" CS_RUN="$1" \
        PATH="$CS/bin:$PATH" setsid "$CS/c/tests/$s" "${a[@]}" ) </dev/null >/dev/null 2>&1 &
    cs_p=$!; shift
    # held open here, so a line written before a hold opens its fifo waits there for it
    exec 7<>"$CS/h/run.f" 8<>"$CS/h/in.f"
    if ! until_out '?*' ls "$CS/h/$k" >/dev/null; then c="no hold: $k"
    elif ! read -r c 2>/dev/null < "/proc/$cs_p/comm" || [ "$c" != "${s:0:15}" ]; then
        c="no signal: comm [$c]"
    else
        c=""     # the first signal, where the command holds, goes to the script alone
        if [ "$k" = run ] && [ $# -gt 0 ]; then
            kill -"$1" "$cs_p" 2>/dev/null || c="no signal: kill $1"; shift
        fi
        printf '\n' >&7
        if [ $# -eq 0 ]; then :
        elif until_out '?*' ls "$CS/h/in" >/dev/null; then
            kill -"$1" -- "-$cs_p" 2>/dev/null || c="no signal: kill $1"
        else c="no hold: in"
        fi
    fi
    printf '\n' >&7; printf '\n' >&8
    wait "$cs_p" 2>/dev/null; rc=$?; exec 7>&- 8>&-
    printf '%s|%s' "${c:-$rc}" "$(ls -A "$CS/t" | tr '\n' ,)"
}
cs_alive() {   # the pids of holds still running
    local p c
    [ -e "$CS/pids" ] || return 0
    while read -r p; do
        c=""; read -r c 2>/dev/null < "/proc/$p/comm"; [ "$c" != cs-hold ] || echo "$p"
    done < "$CS/pids"
}
gs_run() { (cd "$GROOT" && PATH="$GROOT/bin:$PATH" bash tests/green.sh "$1"); }
chg_ord() {                                      # the ordinal of the block titled $1
    awk -v t="$1" '/^echo "== /{ n++ } index($0, t) == 10 { print n }' "$DIR/tests/run.sh"; }
chg_pick() { awk -F'\t' -v f="$1" '$1 == f { print $2 }' <<< "$CHG_EACH"; }
chg_has() { case ",$(chg_pick "$1")," in *",$2,"*|*",ALL,"*) echo yes ;; *) echo no ;; esac; }
chg_lost() {                         # blocks that run $1 which a $2 edit does not pick
    case ",$(chg_pick "$2")," in *",ALL,"*) return ;; esac
    comm -23 <(chg_pick "$1" | tr , '\n' | sort) <(chg_pick "$2" | tr , '\n' | sort) |
        sort -n | paste -sd,; }
chg_set() { chg_pick "$1" | tr , '\n' | sort -u; }
echo "== review-gate plugin: a queued review is the Stop's whole additionalContext, once, and drains on a rewake too =="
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
RHPAY2=$(mktmpf); sed 's/"stop_hook_active":false/"stop_hook_active":true/' "$RHPAY" > "$RHPAY2"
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
rh_run "$RHPAY"; is "no queued review: the Stop says nothing" "" "$(cat "$RHSTATE/out")"
rh_queue; rh_run "$RHPAY"
is "a queued review is the additionalContext, verbatim and alone" \
   '{"hookSpecificOutput":{"hookEventName":"Stop","additionalContext":"Code review from the human\n\n## f:1 (+)\n> a\nREVIEW-MARKER"}}' \
   "$(cat "$RHSTATE/out")"
is "the queued option is drained" "" \
    "$("$TMUX_REAL" -L "$RH" show-option -pqv -t "$RHAP" @cockpit_review_queued)"
is "and the buffer consumed" "" \
    "$("$TMUX_REAL" -L "$RH" list-buffers -F '#{buffer_name}' 2>/dev/null | grep 'cockpit-review')"
rh_run "$RHPAY"; is "the next Stop hands over nothing (no replay)" "" "$(cat "$RHSTATE/out")"
# #2112: a review of 256 KiB is handed over whole: load-buffer streams its stdin, and show-buffer
# reads the buffer back, with no cap of tmux's own. No Z stands in the JSON around it.
head -c 262144 /dev/zero | tr '\0' Z |
    "$TMUX_REAL" -L "$RH" load-buffer -b "cockpit-review-${RHAP#%}" - \; \
    set-option -p -t "$RHAP" @cockpit_review_queued "cockpit-review-${RHAP#%}" >/dev/null 2>&1
rh_run "$RHPAY"
is "#2112: a queued review of 256 KiB is handed over whole" "262144|1" \
    "$(tr -cd Z < "$RHSTATE/out" | wc -c | tr -d ' ')|$(grep -c additionalContext "$RHSTATE/out")"
# #2112: a buffer gone before the review-gate plugin's drain runs is said lost, as
# sub-reconcile's error, which hook_run shows through hook_fault and a tmux on PATH logs, and the
# option goes. So is an option that names another pane's buffer, as a hand-set value does: the
# drain neither hands that buffer over nor deletes it.
RHL=$(mktmpd)
cat > "$RHL/tmux" <<RHLEOF
#!/bin/sh
case "\$*" in *'display-message '*'-l '*) printf '%s\n' "\$*" >> $(printf '%q' "$RHL/said") ;; esac
exec $(printf '%q' "$SHIM/tmux") "\$@"
RHLEOF
chmod +x "$RHL/tmux"
rh_lost() {                   # <option> -> <stdout>|<option after>|<lines saying it lost, naming it>
    : > "$RHL/said"
    "$TMUX_REAL" -L "$RH" set-option -p -t "$RHAP" @cockpit_review_queued "$1" >/dev/null 2>&1
    TMUX="$SOCKDIR/$RH,0,0" TMUX_PANE=$RHAP XDG_STATE_HOME=$RHSTATE PATH="$RHL:$PATH" \
        "$DIR/scripts/agent-state" sub-reconcile < "$RHPAY" > "$RHSTATE/out" 2>/dev/null
    printf '%s|%s|%s' "$(cat "$RHSTATE/out")" \
        "$("$TMUX_REAL" -L "$RH" show-option -pqv -t "$RHAP" @cockpit_review_queued)" \
        "$(grep -cF "tmux-cockpit: cockpit-tui hook sub-reconcile exited 1: cockpit-tui: hook: the review queued for " "$RHL/said" | tr -d ' ')$(
            grep -cF "is lost: tmux holds no buffer $1 for this pane" "$RHL/said" | tr -d ' ')"
}
is "#2112: a buffer gone before the drain runs is said lost, and its option goes" \
    "||11" "$(rh_lost "cockpit-review-${RHAP#%}")"
printf 'OTHER PANE\n' | "$TMUX_REAL" -L "$RH" load-buffer -b cockpit-review-999999 - >/dev/null 2>&1
is "#2112: an option naming another pane's buffer is said lost, and that buffer is neither handed over nor deleted" \
    "||11|OTHER PANE" "$(rh_lost cockpit-review-999999)|$("$TMUX_REAL" -L "$RH" show-buffer -b cockpit-review-999999 2>&1)"
"$TMUX_REAL" -L "$RH" delete-buffer -b cockpit-review-999999 >/dev/null 2>&1
# #2112, #2817: the drain's take, its compare of the option, its set, its rename and its show, is
# one tmux call, so a delivery's queue arm cannot land between them. A tmux on PATH queues a newer
# review, its buffer and its option, just before the take, the call that holds show-buffer. Split
# into calls, the drain handed the newer review over, deleted it, and left its option set, which
# the next Stop read as lost. As one call, the newer review lands before the take's compare: it is
# handed over, and the release leaves neither its option nor its buffer.
cat > "$RHL/tmux" <<RHLEOF
#!/bin/sh
case "\$*" in
    *show-buffer*) printf 'INTERLEAVED' | $(printf '%q' "$SHIM/tmux") load-buffer -b $(printf '%q' "cockpit-review-${RHAP#%}") - \; \
        set-option -p -t $(printf '%q' "$RHAP") @cockpit_review_queued $(printf '%q' "cockpit-review-${RHAP#%}") ;;
esac
exec $(printf '%q' "$SHIM/tmux") "\$@"
RHLEOF
chmod +x "$RHL/tmux"
rh_queue
TMUX="$SOCKDIR/$RH,0,0" TMUX_PANE=$RHAP XDG_STATE_HOME=$RHSTATE PATH="$RHL:$PATH" \
    "$DIR/scripts/agent-state" sub-reconcile < "$RHPAY" > "$RHSTATE/out" 2>/dev/null
is "#2112: a review queued while the drain runs is handed over, with no option or buffer left behind" \
    "1||" "$(grep -c INTERLEAVED "$RHSTATE/out")|$("$TMUX_REAL" -L "$RH" show-option -pqv -t "$RHAP" @cockpit_review_queued)|$(
        "$TMUX_REAL" -L "$RH" list-buffers -F '#{buffer_name}' 2>/dev/null | grep 'cockpit-review')"
"$TMUX_REAL" -L "$RH" set-option -pu -t "$RHAP" @cockpit_review_queued >/dev/null 2>&1
# #2112: a paste that lands between the dispatcher's one read and the drain's call takes the
# review, its option and its buffer. A tmux on PATH does what the paste arm does right after that
# read, the one that asks the switches and the plugins' pane reads (one show-options -g -F since
# #2608), and logs that it took it. The drain decides again inside its one call, finds no option,
# and says nothing lost: the review was delivered. Split into a read and a call, the drain said it
# lost. The row wants the take's line, so a read of another shape fails it, not passes it untested.
cat > "$RHL/tmux" <<RHLEOF
#!/bin/sh
case "\$*" in *'display-message '*'-l '*) printf '%s\n' "\$*" >> $(printf '%q' "$RHL/said") ;; esac
case "\$*" in
    *'show-options -g -F '*'@cockpit_review_queued'*)
        echo took >> $(printf '%q' "$RHL/took")
        $(printf '%q' "$SHIM/tmux") "\$@"; rc=\$?
        $(printf '%q' "$SHIM/tmux") set-option -pu -t $(printf '%q' "$RHAP") @cockpit_review_queued \; \
            delete-buffer -b $(printf '%q' "cockpit-review-${RHAP#%}") 2>/dev/null
        exit \$rc ;;
esac
exec $(printf '%q' "$SHIM/tmux") "\$@"
RHLEOF
chmod +x "$RHL/tmux"
: > "$RHL/said"
rh_queue
TMUX="$SOCKDIR/$RH,0,0" TMUX_PANE=$RHAP XDG_STATE_HOME=$RHSTATE PATH="$RHL:$PATH" \
    "$DIR/scripts/agent-state" sub-reconcile < "$RHPAY" > "$RHSTATE/out" 2>/dev/null
is "#2112: a review a paste took between the drain's read and its call is not said lost" \
    "||0|took" "$(cat "$RHSTATE/out")|$("$TMUX_REAL" -L "$RH" show-option -pqv -t "$RHAP" @cockpit_review_queued)|$(
        grep -cF "is lost" "$RHL/said" | tr -d ' ')|$(cat "$RHL/took" 2>/dev/null)"
"$TMUX_REAL" -L "$RH" set-option -pu -t "$RHAP" @cockpit_review_queued >/dev/null 2>&1
rm -rf -- "$RHL"; unset RHL; unset -f rh_lost

# A rewake Stop (stop_hook_active) still drains: the cap only ends a chain.
rh_queue; rh_run "$RHPAY2"
case "$(cat "$RHSTATE/out")" in
    *'"additionalContext":"Code review from the human'*'REVIEW-MARKER"'*) \
            ok "a stop_hook_active Stop delivers a queued review too" ;;
    *) bad "a stop_hook_active Stop delivers a queued review too" \
            "the review as additionalContext" "$(cat "$RHSTATE/out")" ;;
    esac
is "and drains it" "" "$("$TMUX_REAL" -L "$RH" show-option -pqv -t "$RHAP" @cockpit_review_queued)"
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
TFB="$TF/plugin/bin/cockpit-tui"; TFR=$(file_url "$TF/r el"); TFGONE=$(file_url "$TF/no-such-host")
# Counting curl, not timing it: "a 404 is retried" is a fork count, never a clock.
printf '#!/bin/sh\necho x >> "%s"\nexec %s "$@"\n' "$TF/curlcount" "$(command -v curl)" \
    > "$TF/curlshim/curl"
# An old rustc and a cargo that shouts if the floor check ever lets it run.
printf '#!/bin/sh\necho "rustc 1.85.0 (0000000 2026-01-01)"\n' > "$TF/shim/rustc"
printf '#!/bin/sh\necho CARGO_RAN >&2; exit 1\n' > "$TF/shim/cargo"
chmod +x "$TF/curlshim/curl" "$TF/shim/rustc" "$TF/shim/cargo"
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
tf_mark() { cat "$TF/plugin/bin/.tried" 2>/dev/null; }

tf_release cockpit-tui-v0.1.0 0.1.0
tfout=$(tf "$TFR" --version cockpit-tui-v0.1.0); tfrc=$?
is "tui-fetch installs a tarball that matches its published checksum" "0" "$tfrc"
is "and the installed binary is the one the tag named" "cockpit-tui 0.1.0" "$(tf_ver)"
# Deleting the release proves the second run never went looking for it: the
# probe is the binary in bin/, not a name on PATH -- fzf's installer
# re-downloaded everything when a distro copy shadowed its own.
rm -rf "$TF/r el/cockpit-tui-v0.1.0"
tfout=$(tf "$TFR" --version cockpit-tui-v0.1.0); tfrc=$?
case "$tfout" in
    *"already current"*) ok "a second run with a current binary says already current" ;;
    *) bad "a second run with a current binary says already current" "already current" "$tfout" ;;
esac
is "and exits 0 without reaching the release host" "0" "$tfrc"
# `tui-v0.1.0` died in cargo-dist's plan step (#79) and was never released, so
# it is no longer read as 0.1.0 (#223): it is a tag like any other, and absent.
tfout=$(tf "$TFR" --version tui-v0.1.0)
case "$tfout" in
    *"no release tui-v0.1.0"*) ok "the pre-#79 tui-v tag form is just a missing tag" ;;
    *) bad "the pre-#79 tui-v tag form is just a missing tag" \
            "skip: no release tui-v0.1.0 ..." "$tfout" ;;
esac
tfout=$(tf "$TFR" --version); tfrc=$?
is "--version with no tag is a usage error, not a silent install of the pin" "2" "$tfrc"

# A refusal must shout on EVERY press. Marking it tried would turn the one
# signal that says "these bytes are not ours" into a single line nobody re-reads.
tf_release cockpit-tui-v0.2.0 0.2.0 flip
tfout=$(tf "$TFR" --version cockpit-tui-v0.2.0); tfrc=$?
is "a flipped checksum exits non-zero" "1" "$tfrc"
case "$tfout" in
    *REFUSED*"does not match its published checksum"*) ok "and says so instead of installing" ;;
    *) bad "and says so instead of installing" \
            "REFUSED ... does not match its published checksum" "$tfout" ;;
esac
is "and the working binary is untouched" "cockpit-tui 0.1.0" "$(tf_ver)"
tfout=$(tf "$TFR" --version cockpit-tui-v0.2.0); tfrc=$?
is "the refusal repeats on the next press" "1" "$tfrc"
case "$tfout" in
    *REFUSED*) ok "and is never silenced by a tried marker" ;;
    *) bad "and is never silenced by a tried marker" "REFUSED" "$tfout" ;;
esac
is "a refusal leaves no marker behind" "" "$(tf_mark)"

# A checksum says the bytes arrived intact, not that they are the version the
# tag claims -- fzf's installer runs the same behavioural check.
tf_release cockpit-tui-v0.3.0 9.9.9
tfout=$(tf "$TFR" --version cockpit-tui-v0.3.0); tfrc=$?
is "a tarball whose binary reports another version installs nothing" "1" "$tfrc"
is "and the working binary is still the old one" "cockpit-tui 0.1.0" "$(tf_ver)"

# An uncut tag is the ordinary state before the first release, and it is
# transient: the marker must not lock the next press out of trying again.
: > "$TF/curlcount"
tfout=$(PATH="$TF/curlshim:$PATH"; tf "$TFGONE" --version cockpit-tui-v0.4.0); tfrc=$?
is "a release host it cannot reach exits 0" "0" "$tfrc"
case "$tfout" in
    *"no release cockpit-tui-v0.4.0 (private repository, or offline)"*) \
            ok "and names the tag rather than blaming the network" ;;
    *) bad "and names the tag rather than blaming the network" \
            "skip: no release cockpit-tui-v0.4.0 (private repository, or offline)" "$tfout" ;;
esac
is "and leaves no marker" "" "$(tf_mark)"
tfout=$(PATH="$TF/curlshim:$PATH"; tf "$TFGONE" --version cockpit-tui-v0.4.0)
is "so the next press fetches again, 3 curl tries at most, instead of saying already tried" "6" \
    "$(wc -l < "$TF/curlcount" | tr -d ' ')"
# A box that could not ask must not fall through to a full cargo build.
tfout=$(PATH="$TF/shim:$TF/curlshim:$PATH"; tf "$TFGONE" --version cockpit-tui-v0.4.0)
case "$tfout" in
    *"needs Rust"*|*CARGO_RAN*) \
            bad "without --required, an unreachable host never starts a source build" \
            "no rustc gate, no cargo" "$tfout" ;;
    *) ok "without --required, an unreachable host never starts a source build" ;;
esac

# Deleting the binary after a good install must reinstall it, not report a
# marker left over from the install that worked.
tf_release cockpit-tui-v0.8.4 0.8.4
tfout=$(tf "$TFR" --version cockpit-tui-v0.8.4)
is "a new version installs over the old one" "cockpit-tui 0.8.4" "$(tf_ver)"
rm -f "$TFB"
tfout=$(tf "$TFR" --version cockpit-tui-v0.8.4)
is "and deleting the binary refetches it" "cockpit-tui 0.8.4" "$(tf_ver)"

# The source fallback. The floor is READ from tui/Cargo.toml, never pinned
# twice: Debian 13 ships rustc 1.85 against ratatui's 1.88, so this refusal is
# the common case and it must not turn into a page of compiler errors.
mkdir -p "$TF/plugin/tui"
printf 'rust-version = "1.88"\n' > "$TF/plugin/tui/Cargo.toml"
tf_release cockpit-tui-v0.8.5 - noasset
tfout=$(PATH="$TF/shim:$PATH"; tf "$TFR" --version cockpit-tui-v0.8.5); tfrc=$?
case "$tfout" in
    *"no binary for this platform"*) ok "a manifest without this platform is a settled answer" ;;
    *) bad "a manifest without this platform is a settled answer" \
            "no binary for this platform" "$tfout" ;;
esac
is "and it is remembered, so the next press does not re-ask" "cockpit-tui-v0.8.5" "$(tf_mark)"
is "a rustc below the floor still exits 0" "0" "$tfrc"
case "$tfout" in
    *"needs Rust >= 1.88"*"found 1.85.0"*) ok "and names the floor and the rustc it found" ;;
    *) bad "and names the floor and the rustc it found" \
            "needs Rust >= 1.88 ... (found 1.85.0)" "$tfout" ;;
esac
case "$tfout" in
    *CARGO_RAN*) bad "and never reaches the compiler" "no cargo invocation" "$tfout" ;;
    *) ok "and never reaches the compiler" ;;
esac
is "and leaves the working binary in place" "cockpit-tui 0.8.4" "$(tf_ver)"
tfout=$(PATH="$TF/shim:$PATH"; tf "$TFR" --version cockpit-tui-v0.8.5)
# #2184: the skip line and the closing lines, as regexes for tf_n, which counts the lines of
# tfout that match one.
tf_n() { printf '%s\n' "$tfout" | grep -cE "$1"; }
tf_set="has no release build that runs on [^ ]+"
tf_rq="^tui-fetch: cockpit-tui is required:"
tf_nr="and no Rust >= 1\.99 to build it —"
tf_gl="$tf_rq no release reachable with your gh login, $tf_nr"
tf_bf="and the source build failed \(above\) — fix the build and run install\.sh again"
is "the marker skips the download on the next press" "1" \
   "$(tf_n "^tui-fetch: cockpit-tui-v0\.8\.5 $tf_set, as an earlier run found\$")"
case "$tfout" in
    *"needs Rust >= 1.88"*) \
            ok "and still offers the source build, which the marker must never block" ;;
    *) bad "and still offers the source build, which the marker must never block" \
            "needs Rust >= 1.88" "$tfout" ;;
esac
printf 'rust-version = "1.99"\n' > "$TF/plugin/tui/Cargo.toml"
tf_release cockpit-tui-v0.8.6 - noasset
tfout=$(PATH="$TF/shim:$PATH"; tf "$TFR" --version cockpit-tui-v0.8.6)
case "$tfout" in
    *"needs Rust >= 1.99"*) ok "the floor comes from Cargo.toml, not a second pin in the script" ;;
    *) bad "the floor comes from Cargo.toml, not a second pin in the script" \
            "needs Rust >= 1.99" "$tfout" ;;
esac
# --required is the install path (#199): a binary that runs is success, and none at all is
# exit 1. A settled release is named, with rustup as the way out. Only a run that reached no
# release names gh auth login too (#2184).
tfout=$(PATH="$TF/shim:$PATH"; tf "$TFR" --required --version cockpit-tui-v0.8.6); tfrc=$?
is "--required with a working binary left exits 0" "0" "$tfrc"
mv "$TFB" "$TF/keep"
tfout=$(PATH="$TF/shim:$PATH"; tf "$TFR" --required --version cockpit-tui-v0.8.6); tfrc=$?
is "--required with no binary and no way to build one exits 1" "1" "$tfrc"
is "and names the release, the floor and rustup, not gh auth login" "1|1|0" \
   "$(tf_n "$tf_rq cockpit-tui-v0\.8\.6 $tf_set, $tf_nr install rustup\$")|$(
      tf_n "$tf_rq cockpit-tui-v0\.8\.6 $tf_set,")|$(tf_n 'gh auth login')"
tfout=$(PATH="$TF/shim:$PATH"; tf "$TFGONE" --required --version cockpit-tui-v0.4.0); tfrc=$?
is "--required offline with no binary exits 1 too" "1" "$tfrc"
is "and closes with no release reachable, gh auth login and rustup (#2184)" "1" \
   "$(tf_n "$tf_gl run \`gh auth login\`, or install rustup\$")"
# A gh 404 or no login is transient, yet a required binary must still try
# cargo: a box with Rust and no gh login is the common source install.
mkdir -p "$TF/shim99"
printf '#!/bin/sh\necho "rustc 1.99.0 (0000000 2026-01-01)"\n' > "$TF/shim99/rustc"
printf '#!/bin/sh\necho "$*" >> "%s"\nexit 1\n' "$TF/cargo99" > "$TF/shim99/cargo"
chmod +x "$TF/shim99/rustc" "$TF/shim99/cargo"
tfout=$(PATH="$TF/shim99:$PATH"; tf "$TFGONE" --required --version cockpit-tui-v0.4.0)
case "$(cat "$TF/cargo99" 2>/dev/null)" in
    *"build --release --locked"*) \
            ok "--required with an unreachable release and Rust >= the floor runs cargo" ;;
    *) bad "--required with an unreachable release and Rust >= the floor runs cargo" \
            "cargo build --release --locked" "$tfout" ;;
esac
is "and marks nothing tried, the miss being transient" "no" \
    "$([ "$(tf_mark)" = cockpit-tui-v0.4.0 ] && echo yes || echo no)"
# A binary that runs but is below TUI_MIN is no binary (#269): with the release
# unreachable, --required must still build, not exit 0 on the stale one.
mkdir -p "${TFB%/*}"; printf '#!/bin/sh\necho "cockpit-tui 0.2.0"\n' > "$TFB"; chmod +x "$TFB"
rm -f "$TF/cargo99"
tfout=$(PATH="$TF/shim99:$PATH"; tf "$TFGONE" --required); tfrc=$?
is "and the failed build leaves nothing at TUI_MIN, so it exits 1" "1" "$tfrc"
case "$(cat "$TF/cargo99" 2>/dev/null)" in
    *"build --release --locked"*) \
            ok "--required with a binary below TUI_MIN and no release runs cargo" ;;
    *) bad "--required with a binary below TUI_MIN and no release runs cargo" \
            "cargo build --release --locked" "$tfout" ;;
esac
case "$tfout" in
    *"--required builds from source next"*) ok "and the skip line says the source build follows" ;;
    *) bad "and the skip line says the source build follows" \
            "... --required builds from source next" "$tfout" ;;
esac
# Rust 1.99 is new enough, so the closing line blames the build, not the toolchain (#243). The line
# is pinned whole: no release was reached, so it names gh auth login too (#2191).
tf_gf="$tf_rq no release reachable with your gh login, and the source build failed \(above\) —"
is "a build that ran and failed is named as such" "1" \
   "$(tf_n "$tf_gf run \`gh auth login\`, or fix the build and run install\.sh again\$")"
case "$tfout" in
    *"no Rust >= "*) bad "and it does not claim there is no Rust" "no 'no Rust >=' line" "$tfout" ;;
    *) ok "and it does not claim there is no Rust" ;;
esac
# #2184: a release that answered names itself in the closing line, and gh auth login, which
# cannot help there, goes. The binary is the 0.2.0 stand-in below TUI_MIN, so finish speaks, and
# cockpit-tui-v0.8.6 is marked. shim99's rustc meets the floor and its cargo fails.
tfout=$(PATH="$TF/shim99:$PATH"; tf "$TFR" --required --version cockpit-tui-v0.8.6); tfrc=$?
is "#2184: --required, a settled release and a failed build: the release named, no gh login" \
   "1|1|1|0" "$tfrc|$(tf_n "$tf_rq cockpit-tui-v0\.8\.6 $tf_set, $tf_bf\$")|$(
      tf_n "$tf_rq cockpit-tui-v0\.8\.6 $tf_set,")|$(tf_n 'gh auth login')"
tf_release cockpit-tui-v0.8.2 0.8.2 broken
tfout=$(PATH="$TF/shim:$PATH"; tf "$TFR" --required --version cockpit-tui-v0.8.2); tfrc=$?
is "#2184: --required, a release build that does not run here and no Rust: the release named" \
   "1|1|1|1|0" "$tfrc|$(
      tf_n '^tui-fetch: the cockpit-tui-v0\.8\.2 build for [^ ]+ does not run here$')|$(
      tf_n "$tf_rq cockpit-tui-v0\.8\.2 $tf_set, $tf_nr install rustup\$")|$(
      tf_n "$tf_rq cockpit-tui-v0\.8\.2 $tf_set,")|$(tf_n 'gh auth login')"
tfout=$(PATH="$TF/shim:$PATH"; tf "$TFR" --required --version cockpit-tui-v0.8.2); tfrc=$?
is "#2184: and the next run says it from the mark, and closes with the same line" "1|1|1|1" \
   "$tfrc|$(tf_n "^tui-fetch: cockpit-tui-v0\.8\.2 $tf_set, as an earlier run found\$")|$(
      tf_n "$tf_rq cockpit-tui-v0\.8\.2 $tf_set, $tf_nr install rustup\$")|$(
      tf_n "$tf_rq cockpit-tui-v0\.8\.2 $tf_set,")"
# #2191: a system or CPU with no release target asks nothing: download answers 2 at once, so the
# run takes the settled path, marks the tag and builds from source, with or without --required,
# and SETTLED names the platform. unk's uname answers Linux riscv64, which has no target. The
# binary is still the 0.2.0 stand-in the #269 rows write, below TUI_MIN, so --required closes with
# finish settled. cockpit-tui-v0.8.3 is unmarked and has no release in the tree, so a run that
# asked would say so, and curlshim counts curl's forks.
mkdir -p "$TF/unk"
printf '#!/bin/sh\ncase "$1" in -s) echo Linux ;; -m) echo riscv64 ;; *) exec %s "$@" ;; esac\n' \
    /usr/bin/uname > "$TF/unk/uname"
chmod +x "$TF/unk/uname"
tf_un="cockpit-tui-v0\.8\.3 has no release build that runs on Linux/riscv64"
rm -f "$TF/cargo99"; : > "$TF/curlcount"
tfout=$(PATH="$TF/unk:$TF/shim99:$TF/curlshim:$PATH"
        tf "$TFR" --required --version cockpit-tui-v0.8.3); tfrc=$?
is "#2191: --required on a platform with no release target asks nothing and builds from source" \
   "1|1|1|1|0|0" "$tfrc|$(tf_n "^tui-fetch: $tf_un\$")|$(
      cat "$TF/cargo99" 2>/dev/null | grep -c 'build --release --locked')|$(
      tf_n "$tf_rq $tf_un, $tf_bf\$")|$(wc -l < "$TF/curlcount" | tr -d ' ')|$(
      tf_n 'gh auth login')"
rm -f "$TF/cargo99"
tfout=$(PATH="$TF/unk:$TF/shim99:$PATH"; tf "$TFR" --version cockpit-tui-v0.8.3); tfrc=$?
is "#2191: and without --required, from the mark, it builds from source too" "0|1|1" \
   "$tfrc|$(tf_n "^tui-fetch: $tf_un, as an earlier run found\$")|$(
      cat "$TF/cargo99" 2>/dev/null | grep -c 'build --release --locked')"
# No release build ever comes for such a platform, so with no cargo the line names rustup alone.
# nocargo holds what a PATH search would run, cargo aside: for each name, the first file in PATH
# order that is a regular file through any links and that this user may run. A PATH search skips
# a file with no execute bit, a dangling link and a directory, and so does this, so a sourced env
# script first on PATH with no execute bit does not shadow env. -H enters a PATH entry that is a
# link to a folder. A relative entry is left out, since a link to it would name another folder.
mkdir -p "$TF/nocargo"
IFS=: read -ra tf_p <<< "$PATH"
for tf_d in "${tf_p[@]}"; do
    case $tf_d in /*) [ -d "$tf_d" ] || continue ;; *) continue ;; esac
    find -H "$tf_d" -mindepth 1 -maxdepth 1 -xtype f -executable ! -name cargo -print0 2>/dev/null
done | xargs -0 ln -s -t "$TF/nocargo" 2>/dev/null
tfout=$(PATH="$TF/unk:$TF/nocargo"; tf "$TFR" --required --version cockpit-tui-v0.8.3); tfrc=$?
tf_nc='^tui-fetch: no cargo either -- install rustup \(https://rustup\.rs\)$'
is "#2191: and with no cargo there, the line names rustup alone, and the close names the platform" \
   "1|1|1|none" "$tfrc|$(tf_n "$tf_nc")|$(tf_n "$tf_rq $tf_un, $tf_nr install rustup\$")|$(
      PATH="$TF/unk:$TF/nocargo" command -v cargo || echo none)"
# With no tui/Cargo.toml the build stops at its first step, so the close names the source tree
# and not Rust (#2191). The platform and the mark are the #2191 rows' above, the binary is the
# 0.2.0 stand-in the #269 rows write, and shim99's Rust is never asked. tui-fetch's DIR is the
# plugin copy's physical path.
mv "$TF/plugin/tui/Cargo.toml" "$TF/Cargo.toml.aside"
tfout=$(PATH="$TF/unk:$TF/shim99:$PATH"
        tf "$TFR" --required --version cockpit-tui-v0.8.3); tfrc=$?
mv "$TF/Cargo.toml.aside" "$TF/plugin/tui/Cargo.toml"
tf_tr="tui-fetch: cockpit-tui is required: cockpit-tui-v0.8.3 has no release build that runs on"
tf_tr="$tf_tr Linux/riscv64, and no source tree at $(cd -P "$TF/plugin" && pwd)/tui to build from"
is "#2191: --required and no source tree: the closing line names the tree, not Rust" "1|1|0" \
   "$tfrc|$(printf '%s\n' "$tfout" | grep -cxF "$tf_tr — restore it and run install.sh again")|$(
      tf_n 'no Rust')"
# A build that installs and is still refused: cargo-old's cargo names a binary the row writes, which
# answers 0.2.0, below TUI_MIN, so works fails after the install and the close names the installed
# build, not a failed build or Rust (#2191), and in tui_refusal's words its version and TUI_MIN
# (#2205). The release host is unreachable, so the run marks nothing, and shim99 gives a rustc that
# meets the floor. The binary it installs is byte for byte the stand-in the #269 rows write, so
# later rows find the same binary until the next row installs another. tf_cargo <dir> <exe> writes
# <dir>/cargo, a cargo whose one JSON line names <exe> as the cockpit-tui it built.
tf_js='{"reason":"compiler-artifact","target":{"kind":["bin"],"name":"cockpit-tui"},"executable":"'
tf_je='"}'
tf_cargo() {                  # <dir> <exe>
    mkdir -p "$1"
    printf '#!/bin/sh\necho %s\n' "$(tq "$tf_js$2$tf_je")" > "$1/cargo"
    chmod +x "$1/cargo"
}
mkdir -p "$TF/old"
printf '#!/bin/sh\necho "cockpit-tui 0.2.0"\n' > "$TF/old/cockpit-tui"
chmod +x "$TF/old/cockpit-tui"
tf_cargo "$TF/cargo-old" "$TF/old/cockpit-tui"
tfout=$(PATH="$TF/cargo-old:$TF/shim99:$PATH"; tf "$TFGONE" --required); tfrc=$?
tf_mn=$(. "$DIR/scripts/lib/tui.sh" && printf '%s' "$TUI_MIN")
tf_iw="the build from $(cd -P "$TF/plugin" && pwd)/tui was installed, but"
tf_ck="check what $TFB --version says, then run install.sh again"
tf_rf="tui-fetch: cockpit-tui is required: no release reachable with your gh login, and $tf_iw"
tf_rf="$tf_rf cockpit-tui 0.2.0 is older than the plugin, which needs $tf_mn — run"
tf_rf="$tf_rf \`gh auth login\`, or $tf_ck"
is "#2205: --required, a build installed below TUI_MIN: the close names its version and TUI_MIN" \
   "1|1|1|0" "$tfrc|$(tf_n '^tui-fetch: cockpit-tui built from source -> ')|$(
      printf '%s\n' "$tfout" | grep -cxF "$tf_rf")|$(tf_n 'no Rust')"
# #2205: the refused close names which of tui_check's refusals it was, in tui_refusal's words, for
# the answer of finish's own ask. B1 and B2 build on the settled path with unk's uname, Linux
# riscv64, so the line is the same on every box: the run finds the mark cockpit-tui-v0.8.3 the
# riscv64 rows above wrote, asks for no release, marks the tag again and builds, and no curl runs.
# shim99's rustc meets the floor, and tf_cargo's cargo names the binary the row writes, which the
# build installs at $TFB. Each run's first ask goes to the binary the row before left, B1's to the
# 0.2.0 stand-in and B2's to B1's, and both answer at once, so neither is current. B1's binary
# prints nothing and exits 0, tui_check's 1: the close says no cockpit-tui runs at $TFB. B2's sleeps
# past TUI_BOUND, tui_check's 3: the close names the bound. Each wants exit 1, the built line and
# its close, whole. B2's binary stays at $TFB until tf_ask writes A1's stand-in below.
mkdir -p "$TF/mute" "$TF/slow"
printf '#!/bin/sh\nexit 0\n' > "$TF/mute/cockpit-tui"
printf '#!/bin/sh\nexec sleep 20\n' > "$TF/slow/cockpit-tui"
chmod +x "$TF/mute/cockpit-tui" "$TF/slow/cockpit-tui"
tf_cargo "$TF/cargo-mute" "$TF/mute/cockpit-tui"
tf_cargo "$TF/cargo-slow" "$TF/slow/cockpit-tui"
tf_sp="tui-fetch: cockpit-tui is required: cockpit-tui-v0.8.3 has no release build that runs on"
tf_sp="$tf_sp Linux/riscv64, and $tf_iw"
tfout=$(PATH="$TF/unk:$TF/cargo-mute:$TF/shim99:$PATH"
        tf "$TFR" --required --version cockpit-tui-v0.8.3); tfrc=$?
is "#2205: --required, a build installed that prints no version: the close says none runs there" \
   "1|1|1" "$tfrc|$(tf_n '^tui-fetch: cockpit-tui built from source -> ')|$(
      printf '%s\n' "$tfout" | grep -cxF "$tf_sp no cockpit-tui runs at $TFB — $tf_ck")"
tf_bd=$(export COCKPIT_TUI_BOUND=2; . "$DIR/scripts/lib/tui.sh" && printf '%s' "$TUI_BOUND")
tfout=$(COCKPIT_TUI_BOUND=2 PATH="$TF/unk:$TF/cargo-slow:$TF/shim99:$PATH"
        tf "$TFR" --required --version cockpit-tui-v0.8.3); tfrc=$?
is "#2205: --required, a build installed that gives no answer in time: the close names the bound" \
   "1|1|1" "$tfrc|$(tf_n '^tui-fetch: cockpit-tui built from source -> ')|$(
      printf '%s\n' "$tfout" |
          grep -cxF "$tf_sp cockpit-tui at $TFB did not answer --version within $tf_bd s — $tf_ck")"
# #2205: on the transient path one answer of the binary decides, the run's first ask: download's
# skip line and the transient arm both read it. tf_ask <n> [<s>] writes $TFB as a stand-in that
# gives nothing to its first s asks (none when s is not given), answers 9.9.9 to the asks after
# them up to the nth, and gives nothing after that. It counts every ask in $TF/asks, which A1 to A3
# and #2212's R4 below read, each after its own tf_ask, and no other row reads or resets. The pin
# cockpit-tui-v0.4.0 makes 9.9.9 not current, and the release host is unreachable, so the
# sha256.sum fetch fails and the run is transient: it marks nothing, and the mark stays the riscv64
# rows' cockpit-tui-v0.8.3. shim's rustc is below the copy's floor, so a run
# that builds stops at the Rust check before any cargo and installs nothing. A1's binary answers
# one ask: a later ask that decided would make the skip line say the build is next, and the close
# would name Rust. A2's answers three asks and not the fourth: a finish reached with no build would
# have NOBUILD empty, and set -u would stop it before any closing line. Both want exit 0, one ask,
# the skip line that keeps 9.9.9, no closing line and no unbound variable. A3's gives nothing to
# its first ask and answers the next three, so the first answer refused it and every later ask
# passes. A later ask that decided the skip line would make it keep the binary, and one that
# decided the arm would end the run there, with no build. A3 wants exit 0, two asks, the skip line
# that says the build is next, the build's Rust line, and no closing line, as finish's ask passes.
# The stand-in stays at $TFB until #2212's R1 below writes its own.
tf_ask() {                    # <n> [<s>]
    printf '#!/bin/sh\nn=$(cat %s 2>/dev/null)\nn=$((${n:-0} + 1))\necho "$n" > %s\n' \
        "$(tq "$TF/asks")" "$(tq "$TF/asks")" > "$TFB"
    printf '[ "$n" -le %s ] || [ "$n" -gt %s ] || echo "cockpit-tui 9.9.9"\n' "${2:-0}" "$1" \
        >> "$TFB"
    chmod +x "$TFB"; rm -f "$TF/asks"
}
tf_sk='^tui-fetch: skip: no release cockpit-tui-v0\.4\.0 \(private repository, or offline\);'
tf_kp="$tf_sk keeping cockpit-tui 9\.9\.9\$"
tf_ask 1
tfout=$(PATH="$TF/shim:$PATH"; tf "$TFGONE" --required --version cockpit-tui-v0.4.0); tfrc=$?
is "#2205: --required, a binary that answers its first ask only: that answer decides, one ask" \
   "0|1|1|0|0" "$tfrc|$(cat "$TF/asks" 2>/dev/null)|$(tf_n "$tf_kp")|$(tf_n "$tf_rq")|$(
      tf_n 'unbound variable')"
tf_ask 3
tfout=$(PATH="$TF/shim:$PATH"; tf "$TFGONE" --required --version cockpit-tui-v0.4.0); tfrc=$?
is "#2205: --required, a binary that answers three asks and not the fourth: exit 0, no stop" \
   "0|1|1|0|0" "$tfrc|$(cat "$TF/asks" 2>/dev/null)|$(tf_n "$tf_kp")|$(tf_n "$tf_rq")|$(
      tf_n 'unbound variable')"
tf_ask 4 1
tfout=$(PATH="$TF/shim:$PATH"; tf "$TFGONE" --required --version cockpit-tui-v0.4.0); tfrc=$?
is "#2205: --required, a binary that answers every ask but the first: it builds, then exit 0" \
   "0|2|1|1|0" "$tfrc|$(cat "$TF/asks" 2>/dev/null)|$(
      tf_n "$tf_sk --required builds from source next\$")|$(
      tf_n '^tui-fetch: cockpit-tui needs Rust >= 1\.99 to build from source \(found 1\.85\.0\)')|$(
      tf_n "$tf_rq")"
# #2212: a pin the tree is not, on the settled path. A source build installs the tree's version,
# which never equals such a pin, so each later run found no current binary, read the mark and built
# again. R1 to R4 run on unk's uname, Linux riscv64, so download answers 2 at once and no curl
# runs. pincount's cargo counts each build in $TF/builds, which only R1 to R4 read, then runs
# cargo-tree's, which names $TF/tree/cockpit-tui: a stand-in that answers 9.9.9, the version the
# copy's Cargo.toml names for these rows. shim99's rustc meets the copy's floor. R1 starts from a
# 9.8.7 stand-in, which works and is not the tree's version, so it builds and installs 9.9.9. R2
# runs again from R1's mark and keeps that build: one build over the two runs. R3 pins a tag with no
# mark, so download's settled answer reaches the same keep. R4 is --required on R3's mark, with
# tf_ask's stand-in, which answers 9.9.9 to its first ask only: that answer decides, so no second
# ask comes, and finish, whose NOBUILD would be empty, never runs. The mv below puts 0.8.4 back at
# $TFB, and the copy's Cargo.toml gets back the line the floor rows above wrote, so the rows after
# these read no version there.
mkdir -p "$TF/tree" "$TF/pincount"
printf '#!/bin/sh\necho "cockpit-tui 9.9.9"\n' > "$TF/tree/cockpit-tui"
chmod +x "$TF/tree/cockpit-tui"
tf_cargo "$TF/cargo-tree" "$TF/tree/cockpit-tui"
printf '#!/bin/sh\necho x >> %s\nexec %s "$@"\n' "$(tq "$TF/builds")" \
    "$(tq "$TF/cargo-tree/cargo")" > "$TF/pincount/cargo"
chmod +x "$TF/pincount/cargo"
printf 'version = "9.9.9"\nrust-version = "1.99"\n' > "$TF/plugin/tui/Cargo.toml"
printf '#!/bin/sh\necho "cockpit-tui 9.8.7"\n' > "$TFB"; chmod +x "$TFB"
: > "$TF/builds"
tf_pp="$TF/unk:$TF/pincount:$TF/shim99:$PATH"
tf_bt='^tui-fetch: cockpit-tui built from source -> '
tf_kt="tui-fetch: cockpit-tui 9.9.9 is the version $(cd -P "$TF/plugin" && pwd)/tui builds: no"
tf_kt="$tf_kt source build"
tfout=$(PATH="$tf_pp"; tf "$TFR" --version cockpit-tui-v0.8.10); tfrc=$?
is "#2212: a pin the tree is not, a working binary of another version: the tree is built" \
   "0|1|1|cockpit-tui 9.9.9" "$tfrc|$(wc -l < "$TF/builds" | tr -d ' ')|$(tf_n "$tf_bt")|$(
      tf_ver)"
tfout=$(PATH="$tf_pp"; tf "$TFR" --version cockpit-tui-v0.8.10); tfrc=$?
is "#2212: and the next run, from the mark, keeps that build: one build over the two runs" \
   "0|1|1|0|1" "$tfrc|$(wc -l < "$TF/builds" | tr -d ' ')|$(
      tf_n "^tui-fetch: cockpit-tui-v0\.8\.10 $tf_set, as an earlier run found\$")|$(
      tf_n "$tf_bt")|$(printf '%s\n' "$tfout" | grep -cxF "$tf_kt")"
: > "$TF/builds"
tfout=$(PATH="$tf_pp"; tf "$TFR" --version cockpit-tui-v0.8.11); tfrc=$?
is "#2212: a new pin with the tree's build in place: download's settled answer keeps it" \
   "0|0|1|0|1|cockpit-tui-v0.8.11" "$tfrc|$(wc -l < "$TF/builds" | tr -d ' ')|$(
      tf_n "^tui-fetch: cockpit-tui-v0\.8\.11 $tf_set\$")|$(tf_n "$tf_bt")|$(
      printf '%s\n' "$tfout" | grep -cxF "$tf_kt")|$(tf_mark)"
: > "$TF/builds"
tf_ask 1
tfout=$(PATH="$tf_pp"; tf "$TFR" --required --version cockpit-tui-v0.8.11); tfrc=$?
is "#2212: --required, the tree's version on the first ask only: that answer decides, one ask" \
   "0|1|0|1|0" "$tfrc|$(cat "$TF/asks" 2>/dev/null)|$(wc -l < "$TF/builds" | tr -d ' ')|$(
      printf '%s\n' "$tfout" | grep -cxF "$tf_kt")|$(tf_n ': how: unbound variable$')"
printf 'rust-version = "1.99"\n' > "$TF/plugin/tui/Cargo.toml"
unset tf_set tf_rq tf_nr tf_gl tf_bf tf_un tf_p tf_d tf_nc tf_gf tf_tr tf_js tf_mn tf_rf tf_kp \
    tf_sk tf_iw tf_ck tf_sp tf_bd tf_je tf_pp tf_bt tf_kt
mv "$TF/keep" "$TFB"

# A verified binary that will not execute here is this box's problem, not a
# broken release: source is the way out, so it must not exit 1 like a refusal.
tf_release cockpit-tui-v0.8.7 0.8.7 broken
tfout=$(PATH="$TF/shim:$PATH"; tf "$TFR" --version cockpit-tui-v0.8.7); tfrc=$?
is "a verified binary that cannot run here exits 0" "0" "$tfrc"
case "$tfout" in
    *"does not run here"*"needs Rust >= 1.99"*) ok "and falls through to the source build" ;;
    *) bad "and falls through to the source build" \
            "does not run here ... needs Rust >= 1.99" "$tfout" ;;
esac
is "and leaves the working binary in place" "cockpit-tui 0.8.4" "$(tf_ver)"

# #2166: a verified binary that answers --version, then hangs. tui-fetch asks it within
# TUI_BOUND, and one that gives no answer in time does not run here: nothing is installed,
# the tag is marked and the source build is next. tf is a function, which timeout cannot run,
# so the capped run writes out its env. The 10 s cap is under the stand-in's 20 s sleep.
tf_release cockpit-tui-v0.8.9 0.8.9 hang
tf_b=$(export COCKPIT_TUI_BOUND=2; . "$TF/plugin/scripts/lib/tui.sh" && printf '%s' "$TUI_BOUND")
tf_hl="^tui-fetch: the cockpit-tui-v0\.8\.9 build for [^ ]+ did not answer --version"
tfout=$(PATH="$TF/shim:$PATH" COCKPIT_TUI_RELEASES="$TFR" timeout 10 \
    env -u COCKPIT_TUI_OFFLINE COCKPIT_TUI_BOUND=2 COCKPIT_TUI_BIN="$TFB" \
    "$TF/plugin/scripts/tui-fetch" \
    --version cockpit-tui-v0.8.9 2>&1); tfrc=$?
is "a binary that hangs on --version: tui-fetch ends in the cap, says why, installs nothing" \
   "0|1|cockpit-tui 0.8.4" "$tfrc|$(printf '%s\n' "$tfout" |
       grep -cE "$tf_hl within $tf_b s\$")|$(tf_ver)"
is "and it marks the tag tried and goes on to the source build" "cockpit-tui-v0.8.9|1" \
   "$(tf_mark)|$(printf '%s\n' "$tfout" | grep -cF 'needs Rust >= 1.99')"
unset tf_b tf_hl

tf_release cockpit-tui-v0.9.0 0.9.0 flat
tfout=$(tf "$TFR" --version cockpit-tui-v0.9.0)
is "an archive with no wrapping directory installs too" "cockpit-tui 0.9.0" "$(tf_ver)"
# COCKPIT_TUI_BIN is where it reads and writes, as for the doctor and wrappers.
tfout=$(env -u COCKPIT_TUI_OFFLINE COCKPIT_TUI_BIN="$TF/else/ct" COCKPIT_TUI_RELEASES="$TFR" \
        "$TF/plugin/scripts/tui-fetch" --version cockpit-tui-v0.9.0 2>&1)
is "COCKPIT_TUI_BIN names the file it installs" "cockpit-tui 0.9.0" \
    "$("$TF/else/ct" --version 2>/dev/null)"
tfout=$(env -u COCKPIT_TUI_OFFLINE COCKPIT_TUI_BIN="$TF/else/ct" "$TF/plugin/scripts/tui-fetch" \
    --version cockpit-tui-v0.9.0 2>&1)
case "$tfout" in
    *"already current"*) ok "and the binary it reads" ;;
    *) bad "and the binary it reads" "already current" "$tfout" ;;
esac
# A bare name is not a path: it falls back to the plugin's own bin/ (#243),
# never a file named ct in whatever directory the fetch ran from.
mkdir -p "$TF/cwd"
tfout=$(cd "$TF/cwd" && env -u COCKPIT_TUI_OFFLINE COCKPIT_TUI_BIN=ct COCKPIT_TUI_RELEASES="$TFR" \
        "$TF/plugin/scripts/tui-fetch" --version cockpit-tui-v0.9.0 2>&1)
is "a relative COCKPIT_TUI_BIN falls back to the plugin's bin/" "absent cockpit-tui 0.9.0" \
   "$([ -e "$TF/cwd/ct" ] && echo present || echo absent) $(tf_ver)"
# The check lives in tui.sh, so every reader gets it, not tui-fetch alone.
is "and every script that sources tui.sh resolves it the same way" "$DIR/bin/cockpit-tui" \
   "$(cd "$TF/cwd" &&
       COCKPIT_TUI_BIN=ct bash \
       -c '. "$1/scripts/lib/tui.sh" && printf %s "$COCKPIT_TUI_BIN"' _ "$DIR")"
# Unpinned (no --version, no option), a newer binary is current: a make
# tui-bin build ahead of the release must not be downgraded to it.
mkdir -p "$TF/tmuxnone" "$TF/tmuxold"
printf '#!/bin/sh\nexit 0\n' > "$TF/tmuxnone/tmux"
printf '#!/bin/sh\necho cockpit-tui-v0.1.0\n' > "$TF/tmuxold/tmux"
chmod +x "$TF/tmuxnone/tmux" "$TF/tmuxold/tmux"
tfout=$(PATH="$TF/tmuxnone:$PATH"; tf "$TFGONE"); tfrc=$?
case "$tfout" in
    *"cockpit-tui 0.9.0 already current"*) \
            ok "unpinned, a binary newer than the floor is already current" ;;
    *) bad "unpinned, a binary newer than the floor is already current" \
            "cockpit-tui 0.9.0 already current" "$tfout" ;;
esac
is "and exits 0 with it in place" "0 cockpit-tui 0.9.0" "$tfrc $(tf_ver)"
# Unpinned with no binary, the fetch asks for the floor's release. v0.8.4 answers hook ABI 5, and
# the scripts call ABI 10 (#2672). The floor stays v0.8.4 until the release that carries 10.
mv "$TFB" "$TF/keep9"
tfout=$(PATH="$TF/tmuxnone:$PATH"; tf "$TFGONE")
tfl="unpinned with no binary, it asks for v0.8.4, the floor"
case "$tfout" in
    *"no release cockpit-tui-v0.8.4 ("*) ok "$tfl" ;;
    *) bad "$tfl" "skip: no release cockpit-tui-v0.8.4 (...)" "$tfout" ;;
esac
mv "$TF/keep9" "$TFB"
# @cockpit_tui_version below TUI_MIN would reinstall a binary the scripts refuse.
tfout=$(PATH="$TF/tmuxold:$PATH"; tf "$TFR"); tfrc=$?
is "an @cockpit_tui_version below TUI_MIN is refused" "1" "$tfrc"
case "$tfout" in
    *"@cockpit_tui_version pins cockpit-tui-v0.1.0, below the required"*) \
            ok "and says which pin and why" ;;
    *) bad "and says which pin and why" \
            "@cockpit_tui_version pins cockpit-tui-v0.1.0, below the required ..." "$tfout" ;;
esac
is "and the working binary is untouched" "cockpit-tui 0.9.0" "$(tf_ver)"

# The repo is private (#84): the plain URL 404s without credentials, so the
# fetch rides the user's own gh login when there is one. The shims serve the
# same fixture tree; fork counts prove which path carried the bytes.
mkdir -p "$TF/ghshim" "$TF/ghbad" "$TF/curlfake"
cat > "$TF/ghshim/gh" <<'GHSHIM'
#!/bin/sh
# auth always passes; download copies the fixture asset. Every argv is logged,
# auth included: which auth subcommand runs is asserted below.
TF="$(cd "$(dirname "$0")/.." && pwd)"
printf '%s\n' "$*" >> "$TF/ghlog"
[ "$1" = auth ] && exit 0
shift 2
tag= pat= out=
while [ $# -gt 0 ]; do
    case "$1" in
        -R) shift 2 ;;
        -p) pat=$2; shift 2 ;;
        -O) out=$2; shift 2 ;;
        *)  tag=$1; shift ;;
    esac
done
exec cp "$TF/r el/$tag/$pat" "$out"
GHSHIM
cat > "$TF/ghbad/gh" <<'GHBAD'
#!/bin/sh
# a gh that is installed but not logged in; a download through it shouts.
TF="$(cd "$(dirname "$0")/.." && pwd)"
[ "$1" = auth ] && exit 1
echo GH_RAN >> "$TF/ghlog"; exit 1
GHBAD
cat > "$TF/curlfake/curl" <<'CURLFAKE'
#!/bin/sh
# the real default URL served from the fixture: no network, one line per fork.
TF="$(cd "$(dirname "$0")/.." && pwd)"
echo x >> "$TF/curlcount"
out=
while [ $# -gt 1 ]; do [ "$1" = -o ] && out=$2; shift; done
exec cp "$TF/r el/${1##*releases/download/}" "$out"
CURLFAKE
chmod +x "$TF/ghshim/gh" "$TF/ghbad/gh" "$TF/curlfake/curl"

tf_release cockpit-tui-v1.0.0 1.0.0
: > "$TF/curlcount"; : > "$TF/ghlog"
tfout=$(PATH="$TF/ghshim:$TF/curlfake:$PATH" env -u COCKPIT_TUI_OFFLINE COCKPIT_TUI_BIN="$TFB" \
    "$TF/plugin/scripts/tui-fetch" --version cockpit-tui-v1.0.0 2>&1); tfrc=$?
is "an authenticated gh is preferred over the plain URL" "0" "$tfrc"
is "and installs the release it serves" "cockpit-tui 1.0.0" "$(tf_ver)"
case "$tfout" in
    *"via gh"*) ok "and the install line says via gh" ;;
    *) bad "and the install line says via gh" "cockpit-tui 1.0.0 -> ... via gh" "$tfout" ;;
esac
is "and curl is never forked" "0" "$(wc -l < "$TF/curlcount" | tr -d ' ')"
case "$(cat "$TF/ghlog")" in
    *"-R TzachiSh/tmux-cockpit"*) ok "and -R defaults to the plugin's own repo" ;;
    *) bad "and -R defaults to the plugin's own repo" "-R TzachiSh/tmux-cockpit" \
            "$(cat "$TF/ghlog")" ;;
esac
tf_release cockpit-tui-v1.1.0 1.1.0
: > "$TF/ghlog"
tfout=$(PATH="$TF/ghshim:$TF/curlfake:$PATH" COCKPIT_TUI_REPO=alice/example \
    env -u COCKPIT_TUI_OFFLINE COCKPIT_TUI_BIN="$TFB" "$TF/plugin/scripts/tui-fetch" --version \
        cockpit-tui-v1.1.0 2>&1)
case "$(cat "$TF/ghlog")" in
    *"-R alice/example"*) ok "COCKPIT_TUI_REPO overrides the repo gh asks" ;;
    *) bad "COCKPIT_TUI_REPO overrides the repo gh asks" "-R alice/example" "$(cat "$TF/ghlog")" ;;
esac

tf_release cockpit-tui-v1.2.0 1.2.0
: > "$TF/curlcount"; : > "$TF/ghlog"
tfout=$(PATH="$TF/ghbad:$TF/curlfake:$PATH" env -u COCKPIT_TUI_OFFLINE COCKPIT_TUI_BIN="$TFB" \
    "$TF/plugin/scripts/tui-fetch" --version cockpit-tui-v1.2.0 2>&1); tfrc=$?
is "a gh that is not logged in falls back to curl" "0" "$tfrc"
is "and still installs" "cockpit-tui 1.2.0" "$(tf_ver)"
is "and paid exactly the two curl forks" "2" "$(wc -l < "$TF/curlcount" | tr -d ' ')"
case "$(cat "$TF/ghlog")" in
    *GH_RAN*) bad "and gh is never asked to download" "no gh release download" \
            "$(cat "$TF/ghlog")" ;;
    *) ok "and gh is never asked to download" ;;
esac
case "$tfout" in
    *unauthenticated*) ok "and the install line says unauthenticated" ;;
    *) bad "and the install line says unauthenticated" \
            "cockpit-tui 1.2.0 -> ... unauthenticated" "$tfout" ;;
esac

# A tag gh has no release for: fall to the plain URL, then skip -- never a
# source build, and no marker, so the next press may ask again.
: > "$TF/curlcount"; : > "$TF/ghlog"
tfout=$(PATH="$TF/ghshim:$TF/curlfake:$TF/shim:$PATH" env -u COCKPIT_TUI_OFFLINE \
    COCKPIT_TUI_BIN="$TFB" "$TF/plugin/scripts/tui-fetch" --version cockpit-tui-v9.9.0 2>&1)
tfrc=$?
is "a tag gh has no release for still exits 0" "0" "$tfrc"
case "$tfout" in
    *"no release cockpit-tui-v9.9.0 via gh (or offline)"*) ok "and the skip names the gh path" ;;
    *) bad "and the skip names the gh path" \
            "skip: no release cockpit-tui-v9.9.0 via gh (or offline)" "$tfout" ;;
esac
is "and fell through to curl, 3 tries at most" "3" "$(wc -l < "$TF/curlcount" | tr -d ' ')"
case "$tfout" in
    *CARGO_RAN*|*"needs Rust"*) bad "a gh 404 never starts a source build" \
            "no rustc gate, no cargo" "$tfout" ;;
    *) ok "a gh 404 never starts a source build" ;;
esac
is "and leaves no marker" "" "$(tf_mark)"
# github.com has answered release downloads with HTTP 618 (#1803). The stand-in answers each
# file's first request with it, then serves the release: curl alone gave up at the first 618,
# and fetch_url tries each file again (#1836). No network: the proxies are unset.
if ! command -v python3 >/dev/null 2>&1; then skip_ "#1836: tui-fetch and an HTTP 618 (no python3)"
else
tf_release cockpit-tui-v1.3.0 1.3.0
standin_start "$TF/si" "$TF/r el" once
tfout=$(unset http_proxy HTTP_PROXY https_proxy HTTPS_PROXY all_proxy ALL_PROXY
        tf "$SI_URL" --version cockpit-tui-v1.3.0); tfrc=$?
standin_stop
is "#1836: a 618 to each file's first request: tui-fetch installs the release" \
    "0|cockpit-tui 1.3.0|4" "$tfrc|$(tf_ver)|$(grep -c . "$TF/si/served")"
fi
unset -f tf tf_release tf_ver tf_mark tf_n tf_ask tf_cargo
fi

rn() { (cd "$RN/repo" && PATH="$RN/bin:$PATH" "$DIR/.github/release-notes.sh" "$1" 2>&1); }
tv_ver() {                    # <copy> -> "<the [package] version>|<the lock's cockpit-tui>"
    printf '%s|%s' \
        "$(sed -n 's/^version = "\([^"]*\)"$/\1/p' "$TV/$1/tui/Cargo.toml" | head -n 1)" \
        "$(awk 'p && /^version = / { gsub(/"/, "", $3); print $3; exit }
                { p = ($0 == "name = \"cockpit-tui\"") }' "$TV/$1/tui/Cargo.lock")"
}
tv_in() {
    local c="$TV/$1"
    shift
    ( export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
      cd "$c" && CARGO_NET_OFFLINE=true "$@" )
}
tv_copy() {                   # <copy>: a fresh copy at 0.8.0 in $TV/<copy>, in one commit
    local c="$TV/$1"
    mkdir -p "$c/tui" && cp "$DIR/Makefile" "$DIR/.gitignore" "$c/" || return 1
    tar -C "$DIR/tui" --exclude=./target --exclude=./evals -cf - . | tar -C "$c/tui" -xf - ||
        return 1
    sed -i '0,/^version = /s/^version = .*/version = "0.8.0"/' "$c/tui/Cargo.toml" || return 1
    awk 'p && /^version = / { $0 = "version = \"0.8.0\"" }
         { p = ($0 == "name = \"cockpit-tui\""); print }' "$c/tui/Cargo.lock" > "$c/lock" &&
        mv "$c/lock" "$c/tui/Cargo.lock" || return 1
    tv_in "$1" sh -c 'git init -q -b main . && git add -A && git commit -q -m base' \
        >/dev/null 2>&1
}
tv_run() {                    # <copy> <command>... -> "<exit>|<toml>|<lock>", in a new copy
    local n=$1 rc
    shift
    tv_copy "$n" || { printf 'no copy'; return; }
    tv_in "$n" "$@" </dev/null >/dev/null 2>"$TV/$n.err"; rc=$?
    printf '%s|%s' "$rc" "$(tv_ver "$n")"
}
tv_next() {
    local n=$1 rc
    shift
    tv_in "$n" git commit -qam bump >/dev/null 2>&1 || { printf 'no commit'; return; }
    tv_in "$n" "$@" </dev/null >/dev/null 2>"$TV/$n.err"; rc=$?
    printf '%s|%s' "$rc" "$(tv_ver "$n")"
}
cra_run() {                   # <CARGO_HOME> <RUSTUP_HOME> -> "<exit>|<what it said>"
    local out rc
    out=$(CARGO_HOME=$1 RUSTUP_HOME=$2 bash "$DIR/.github/actions/cargo-release/check-homes.sh" \
        2>&1); rc=$?
    printf '%s|%s' "$rc" "$out"
}
fu_n() { grep -cE '^[^#]*fetch_url [0-9]+ ' "$1"; }
echo "== cockpit-tui versions: an rc sorts below its release (semver_ge, #1747) =="
# vnum drops a pre-release, so 0.8.2-rc.1 graded as 0.8.2: an rc board met the floor of the
# release it precedes, and stayed "already current" when that release was due. semver_ge
# orders cockpit-tui versions by SemVer (https://semver.org/#spec-item-11). tmux keeps vnum_ge.
sv_ge() { ( . "$DIR/scripts/lib/vnum.sh" && semver_ge "$1" "$2" ) && echo yes || echo no; }
for sv_r in "0.8.2-rc.1 0.8.2 no:an rc is below its release" \
            "0.8.2 0.8.2-rc.1 yes:a release meets its own rc" \
            "0.8.3-rc.1 0.8.2 yes:the core decides first" \
            "0.8.2-rc.1 0.8.2-rc.1 yes:a version meets itself" \
            "0.8.2-rc.2 0.8.2-rc.10 no:numbers go by value" \
            "0.8.2-alpha.1 0.8.2-rc.1 no:words go in ASCII order" \
            "0.8.2-1 0.8.2-rc no:a number is below a word" \
            "0.8.2-rc 0.8.2-rc.1 no:a run that starts the other is below it"; do
    read -r sv_h sv_w sv_want <<< "${sv_r%%:*}"
    is "semver_ge $sv_h $sv_w: ${sv_r#*:}" "$sv_want" "$(sv_ge "$sv_h" "$sv_w")"
done
# Words go in ASCII order in any locale, as semver_ge's local LC_ALL=C makes them: en_US.UTF-8
# puts RC after beta, ASCII before it. The row also shows that locale's own order.
if SVLOC=$(utf8_loc); then
    is "semver_ge 0.8.2-RC.1 0.8.2-beta.1 in en_US.UTF-8: words still go in ASCII order" \
       "the locale puts RC after beta, semver_ge rc=1" \
       "$(env LOCPATH="$SVLOC" LC_ALL=en_US.UTF-8 bash -c '. "$1/scripts/lib/vnum.sh" || exit 9
           [[ RC > beta ]] && printf "the locale puts RC after beta, "
           semver_ge 0.8.2-RC.1 0.8.2-beta.1; printf "semver_ge rc=%s" "$?"' _ "$DIR")"
else
    bad "a UTF-8 locale whose regex [0-9] matches ² and ١ loads (localedef en_US.UTF-8)" \
        "loaded" "none"
fi
# The floor's own rc, against the real TUI_MIN, so a later floor keeps these rows. The board is
# a stand-in that prints its version; tmux a stub answering @cockpit_tui_version.
SV=$(mktmpd); mkdir -p "$SV/bin" "$SV/none" "$SV/pin"
SV_MIN=$(. "$DIR/scripts/lib/tui.sh" && printf '%s' "$TUI_MIN")
sv_board() { printf '#!/bin/sh\necho "cockpit-tui %s"\n' "$1" > "$SV/bin/cockpit-tui"
             chmod +x "$SV/bin/cockpit-tui"; }
printf '#!/bin/sh\nexit 0\n' > "$SV/none/tmux"
printf '#!/bin/sh\necho cockpit-tui-v%s-rc.1\n' "$SV_MIN" > "$SV/pin/tmux"
chmod +x "$SV/none/tmux" "$SV/pin/tmux"
sv_fetch() {                  # <tmux stub folder> -> "<exit>|<what tui-fetch said>"
    local out rc
    out=$(PATH="$SV/$1:$PATH" COCKPIT_TUI_BIN="$SV/bin/cockpit-tui" COCKPIT_TUI_OFFLINE=1 \
        "$DIR/scripts/tui-fetch" 2>&1); rc=$?
    printf '%s|%s' "$rc" "$out"
}
sv_board "$SV_MIN-rc.1"
is "tui_check: a board at the floor's rc is older than TUI_MIN (exit 2)" "$SV_MIN-rc.1 rc=2" \
    "$(COCKPIT_TUI_BIN="$SV/bin/cockpit-tui" bash -c \
        '. "$1/scripts/lib/tui.sh" && tui_check; echo "rc=$?"' _ "$DIR" | paste -sd' ')"
is "tui-fetch, unpinned: a board at the floor's rc is not current, so the release is due" \
    "0|tui-fetch: skip: COCKPIT_TUI_OFFLINE is set, nothing fetched or built" "$(sv_fetch none)"
sv_want="1|tui-fetch: @cockpit_tui_version pins cockpit-tui-v$SV_MIN-rc.1, below the required"
is "tui-fetch: a pin on the floor's rc is below TUI_MIN, and refused" \
    "$sv_want $SV_MIN: unset it, or pin cockpit-tui-v$SV_MIN or newer" "$(sv_fetch pin)"
sv_board "$SV_MIN"
is "and a board at the floor itself is already current, in the same rig" \
    "0|tui-fetch: cockpit-tui $SV_MIN already current" "$(sv_fetch none)"
unset -f sv_ge sv_board sv_fetch
unset SV SV_MIN SVLOC sv_r sv_h sv_w sv_want

nw() { PATH="$NW/stub:$PATH" HOME="$NW/home" XDG_BIN_HOME="$NW/bin" "$@" -u COCKPIT_TUI_BIN \
        "$NW/p/install.sh" </dev/null 2>&1
}
nest_run() {                  # <pattern> [env words...]
    [ -n "${1:-}" ] || { bad "nest_run takes a pattern" "a pattern" "${1-none}"; return 2; }
    local pat=$1
    shift
    NEST_OUT=$(cd "$DIR" && env -u TMUX "$@" tests/only.sh "$pat" 2>&1 </dev/null)
    NEST_RC=$?
    NEST_PASS=$(printf '%s\n' "$NEST_OUT" | grep -c 'PASS')
    NEST_FAIL=$(printf '%s\n' "$NEST_OUT" | grep -c 'FAIL')
}
nest_fails() {                # -> ": <line>; <line>" of the last nest_run's FAIL and FATAL
    local l                   # lines, colours cut; nothing when it printed none
    l=$(printf '%s\n' "$NEST_OUT" | sed 's/\x1b\[[0-9;]*m//g; s/^ *//' | grep -E '^(FAIL|FATAL) ')
    [ -z "$l" ] || printf ': %s' "${l//$'\n'/; }"
}
nh_red() {                    # <cmd...> -> the red rows it printed, by title, colours cut
    "$@" | sed 's/\x1b\[[0-9;]*m//g' | sed -n 's/^ *FAIL //p' | tr '\n' ' '
}
nh_up() {                     # <folder> -> up when a server binds at its suite socket path
    local p="$1/tmux-$UID/cockpit-suite-1234567"
    mkdir -p "${p%/*}"
    "$TMUX_REAL" -S "$p" -f /dev/null new-session -d -c "$NH" 'exec sleep 300' >/dev/null 2>&1
    "$TMUX_REAL" -S "$p" has-session 2>/dev/null && echo up || echo none
}
nh_st() {                     # <socket>... -> up or gone for each
    local s
    for s; do
        "$TMUX_REAL" -S "$s" has-session 2>/dev/null && printf 'up ' || printf 'gone '
    done
}
nh_calls() {                  # -> the noted calls, the block's folder cut, comma after each
    local l
    while IFS= read -r l; do printf '%s,' "${l//"$NH/w/"/}"; done 2>/dev/null < "$NH/calls"
}
cw_ls() { ( cd "$CW/c/$1" && find . | sort | tr '\n' ' '; cat seed ); }
cw_unseen() {                 # <variable> -> 1 when the nested run's own row for it passed
    printf '%s\n' "$NEST_OUT" | grep -c "PASS[^ ]* $1 is not in the suite's environment"
}
xs_new() { rm -rf "${XD:?}/cwd" "${XD:?}/home" "$XD/ran" "$XD/done" "$XD/note" "$XD/err"
    mkdir -p "$XD/cwd" "$XD/home"; }
xs_cwd() { (cd "$XD/cwd" && find . -mindepth 1 | sort | tr '\n' ' '); }
xs_ran() { [ -e "$XD/ran" ] && echo ran || echo no; }
xs_win() {
    "$TMUX_REAL" -L "$XS" new-window -d -c "$XD/cwd" -t t: \
        "env $1 $2 2>$(tq "$XD/err"); echo \$? > $(tq "$XD/done")"
    until_file "$XD/done" '?*'
}
xs_tl() { env -u COCKPIT_LOG XDG_STATE_HOME="$1" bash -c '. "$0/scripts/lib/xdg.sh" || exit 9
    tui_log; printf "%s|%s" "$?" "$REPLY"' "$DIR"; }
xs_hl() { env -u COCKPIT_LOG -u SCRUB_TOOK XDG_STATE_HOME="$XD/tl" CLAUDE_CODE_SUBPROCESS_ENV_SCRUB="$1" \
    bash -c '. "$0/scripts/lib/hook.sh" || exit 9; hook_log; printf "%s|%s" "$?" "$REPLY"' "$DIR"; }
ss_new() { rm -rf "${SSD:?}/srv" "${SSD:?}/home" "${SSD:?}/own" "${SSD:?}/calls"
    mkdir -p "$SSD/home"; }
ss_all() {                    # every state file the hooks left, a concession's key cut
    (cd "$SSD" && find srv home own -type f -path '*/tmux-cockpit/*' 2>/dev/null |
        sed 's,/concede-.*,/concede-K,' | sort | tr '\n' ' ')
}
ss_hook() {                   # <srv|none|log> <scrub> <command...>: a hook, its stdin passed on
    local b=$1 v=$2; shift 2
    (cd "$SSD/cwd" && env -u XDG_STATE_HOME PATH="$SSD/$b-bin:$PATH" HOME="$SSD/home" \
        TMUX="$SSS,1,0" TMUX_PANE="$SSP" COCKPIT_NO_AUTOSTART=1 \
        CLAUDE_CODE_SUBPROCESS_ENV_SCRUB="$v" "$@")
}
gv_names() {
    echo "GIT_DIR GIT_WORK_TREE GIT_COMMON_DIR GIT_INDEX_FILE GIT_OBJECT_DIRECTORY
          GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_CONFIG GIT_CONFIG_GLOBAL GIT_CONFIG_SYSTEM
          GIT_CONFIG_COUNT GIT_CONFIG_KEY_0 GIT_CONFIG_VALUE_0 GIT_CEILING_DIRECTORIES
          GIT_TEMPLATE_DIR GIT_TRACE GIT_EDITOR BASH_ENV ENV NO_COLOR COCKPIT_GLYPHS
          COCKPIT_PANEL_MODEL COCKPIT_PANEL_EFFORT COCKPIT_PANEL_TIMEOUT
          COCKPIT_PANEL_MODE COCKPIT_PANEL_DROPPED COCKPIT_PANEL_HIDE_TAKEN
          COCKPIT_VIEW_ASK COCKPIT_VIEW_BACK COCKPIT_BASKET_PANE COCKPIT_FILES_STATE
          COCKPIT_TEST_TMUX_GUARD COCKPIT_GITHUB COCKPIT_TUI_RELEASES COCKPIT_TUI_REPO
          TM_SID TM_CLIENT TM_PANE TM_POPUP TM_NEEDS MD_EDIT REVIEW_PANE_ID REVIEW_CLIENT
          COCKPIT_PANEL_KEY
          TERMUX_VERSION PREFIX"
}
gc_ls() { ( cd "$GC/c" && find . | sort | tr '\n' ' ' ); }
gc_unseen() {
    printf '%s\n' "$NEST_OUT" | grep -c "PASS[^ ]* $1 is not in the suite's environment"
}
sf_run() {                    # <pattern> <ONLY_RUN file or ''> <env words...>
    # -> exit, PASS and FAIL rows | the folder the run reported | its names in /tmp/tmux-<uid>
    local pat=$1 run=$2 sf_e=() f="" p=""
    shift 2
    [ -z "$run" ] || sf_e=(ONLY_RUN="$run")
    rm -f "$SF/out"
    nest_run "$pat" "$@" ${sf_e[@]+"${sf_e[@]}"} COCKPIT_ST_OUT="$SF/out"
    printf '%s\n' "$NEST_OUT" > "$SF/log"
    # 2>/dev/null before the input redirect: after it, bash reports a missing file first.
    { IFS= read -r f; IFS= read -r p; } 2>/dev/null < "$SF/out"
    # A run of the block above shows its FAIL lines; a fixture's are its row's to read.
    printf '%s %s %s%s|' "$NEST_RC" "$NEST_PASS" "$NEST_FAIL" "$([ -n "$run" ] || nest_fails)"
    case $f in
        /tmp/cs.[A-Za-z0-9][A-Za-z0-9][A-Za-z0-9][A-Za-z0-9][A-Za-z0-9][A-Za-z0-9])
            [ -e "$f" ] && printf 'made, still there|' || printf 'made, gone|' ;;
        *) printf '%s|' "${f:-no folder reported}" ;;
    esac
    # That run's own names, by its pid: another run's sockets there are not this row's.
    case $p in
        ''|*[!0-9]*) printf 'no pid reported' ;;
        *) ls -A "/tmp/tmux-$sf_u" 2>/dev/null | grep -- "-$p\$" | tr '\n' ' ' ;;
    esac
}
sf_made() {                   # the folder the last sf_run reported, when it is one mktemp made
    local f=""
    IFS= read -r f 2>/dev/null < "$SF/out"
    case $f in
        /tmp/cs.[A-Za-z0-9][A-Za-z0-9][A-Za-z0-9][A-Za-z0-9][A-Za-z0-9][A-Za-z0-9])
            printf '%s' "$f" ;;
    esac
}
sf_fix() {                    # <file> <a line put after the folder's export, or ''> < the block
    { SF_INJ=$2 awk '{ print }
          ENVIRON["SF_INJ"] != "" && $0 == "    export TMUX_TMPDIR=\"$SUITE_TT\"" {
              print ENVIRON["SF_INJ"] }' <(sed '/^echo "== /,$d' "$DIR/tests/run.sh")
      printf 'echo "%s fixture %s"\n' == ==
      cat
    } > "$1"
}
art() {                       # <name> <kind> <executable as JSON>: one compiler-artifact line
    printf '{"reason":"compiler-artifact","package_id":"path+file:///p/tui#cockpit-tui@9.9.9",'
    printf '"target":{"kind":["%s"],"crate_types":["%s"],"name":"%s","src_path":"/p/m.rs"},' \
        "$2" "$2" "$1"
    printf '"filenames":[],"executable":%s,"fresh":false}\n' "$3"
}
td_stale() {                  # the stale native build, where a guess would look
    local s
    for s in "$TD/out/release/cockpit-tui" "$TD/p/tui/target/release/cockpit-tui"; do
        mkdir -p "${s%/*}" && printf '#!/bin/sh\necho "cockpit-tui 0.0.1-STALE"\n' > "$s" &&
            chmod +x "$s"
    done
}
td_json() { printf '%s' "$1" | sed 's/[\\"]/\\&/g'; }   # a path as serde_json spells it
td_make() {                   # <exe> <its JSON spelling> [env...]: rc and the installed version
    local e=$1 j=$2; shift 2; td_stale; rm -f "$TD/p/bin/cockpit-tui"
    PATH="$TD/shim:$PATH" TD_DIR="$TD/out" TD_EXE="$e" TD_EXE_JSON="$j" \
        env -u CARGO_TARGET_DIR "$@" make -C "$TD/p" tui-bin >/dev/null 2>&1
    printf '%s %s' "$?" "$("$TD/p/bin/cockpit-tui" --version 2>/dev/null)"
}
td_fetch() {                  # <exe> <its JSON spelling> [env...]: tui-fetch's source build
    local e=$1 j=$2; shift 2; td_stale; rm -f "$TD/p/bin/cockpit-tui"
    PATH="$TD/shim:$PATH" TD_DIR="$TD/out" TD_EXE="$e" TD_EXE_JSON="$j" \
        env -u CARGO_TARGET_DIR -u COCKPIT_TUI_OFFLINE -u COCKPIT_TUI_BIN \
        COCKPIT_TUI_RELEASES="$(file_url "$TD/no-such-host")" "$@" \
        "$TD/p/scripts/tui-fetch" --required --version cockpit-tui-v9.9.9 > "$TD/fetch.out" 2>&1
    printf '%s %s' "$?" "$("$TD/p/bin/cockpit-tui" --version 2>/dev/null)"
}
gw_read() {
    printf '%s\n' "$1" > "$GWD/mode"
    rm -f "$GWD/slow.pids"
    gw_t0=$(date +%s%N)
    GWOUT=$(PATH="$GWD/bin:$PATH" COCKPIT_TMUX="tmux -L $GW" timeout 20 "$COCKPIT_TUI_BIN" --json \
        2>/dev/null)
    gw_ms=$(( ($(date +%s%N) - gw_t0) / 1000000 ))
    gw_rows=$(printf '%s\n' "$GWOUT" | awk -F'"' '/^    "id":/ { id = $4 } /^    "loc":/ { loc = $4 }
        /^    "diff":/ { print id "|" $4 "|" loc }')
    gw_left=
    if [ -s "$GWD/slow.pids" ]; then
        gw_left=$(pids_gone "$GWD/slow.pids" 3 sleep)
    fi
    gw_ran="$([ -s "$GWD/slow.pids" ] && echo ran || echo none)|$gw_left"
}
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
XWOUT=$(COCKPIT_TMUX="$XWD/tmux -L $XW" COCKPIT_LOG="$XWD/tui.log" timeout 20 \
    "$COCKPIT_TUI_BIN" --json 2>"$XWD/err")
xw_rc=$?
xw_ms=$(( ($(date +%s%N) - xw_t0) / 1000000 ))
is "#2364: a read whose tmux sleeps 10 s on list-panes ends in under 3 s" "under 3 s" \
   "$([ "$xw_ms" -lt 3000 ] && echo "under 3 s" || echo "$xw_ms ms")"
is "#2364: it fails as for an unreachable server: exit 1, no output, the one line" \
   "1||cockpit-tui: tmux is not reachable" "$xw_rc|$XWOUT|$(cat "$XWD/err")"
is "#2364: tui.log names the command that timed out, and no more of its argv" "1|1" \
   "$(grep -c '^[0-9]* tmux did not answer list-panes in 2 s, killed$' "$XWD/tui.log" \
       2>/dev/null)|$(grep -c 'list-panes' "$XWD/tui.log" 2>/dev/null)"
# Up to 2 s for the two to go: the read's group kill takes the stand-in and its sleep, and the
# sleep is reaped by whoever adopted it. A pid counts as left only while its /proc comm is the
# stand-in's or sleep's and it is no zombie. Nothing here signals them (#2456).
xw_left=$(pids_gone "$XWD/pids" 2 tmux sleep)
is "#2364: the stand-in ran, and neither it nor its sleep is left" "2|" \
   "$(grep -c . "$XWD/pids" 2>/dev/null)|$xw_left"
"$TMUX_REAL" -L "$XW" kill-server >/dev/null 2>&1
fi

gx_fresh() { rm -rf "$GXD/tmp" "$GXD/in-add"; mkdir "$GXD/tmp"; }
gx_left() {                   # the scratch folders the last run left, or "none"
    if [ ! -e "$GXD/in-add" ]; then printf 'no scan reached the add'; return; fi
    (cd "$GXD/tmp" && ls -d cockpit-tui-idx.* 2>/dev/null) | tr '\n' ' ' | grep . || printf none
}
gx_json() {                   # <stdout redirection>: --json until a run whose scan reached the add
    local i
    for i in 1 2 3; do
        gx_fresh
        TMPDIR="$GXD/tmp" PATH="$GXD/bin:$PATH" COCKPIT_TMUX="$TMUX_REAL -L $GX" \
            bash -c "\"\$0\" --json $1" "$COCKPIT_TUI_BIN" 2>/dev/null
        [ -e "$GXD/in-add" ] && return
    done
}
gx_board() {                  # <q|TERM|HUP>: a board ended that way mid-scan; what it left
    local id pid comm i
    gx_fresh
    read -r id pid < <("$TMUX_REAL" -L "$GX" new-window -d -P -F '#{pane_id} #{pane_pid}' -t t: \
        -c "$GXD/tmp" "exec env TMPDIR=$(tq "$GXD/tmp") PATH=$(tq "$GXD/bin:$PATH") \
XDG_STATE_HOME=$(tq "$GXD") COCKPIT_TMUX=$(tq "$TMUX_REAL -L $GX") $(tq "$COCKPIT_TUI_BIN") board")
    for i in $(seq 1 "$POLLS"); do [ -e "$GXD/in-add" ] && break; sleep 0.2; done
    comm=''; read -r comm 2>/dev/null < "/proc/$pid/comm"
    if [ "$comm" != cockpit-tui ]; then printf 'no board: %s' "$comm"; return; fi
    if [ "$1" = q ]; then "$TMUX_REAL" -L "$GX" send-keys -t "$id" q; else kill -s "$1" "$pid"; fi
    if psgone "$pid"; then gx_left; else printf 'the board still runs'; kill -KILL "$pid"; fi
}
lc_board() {                  # <COCKPIT_TMUX>: a board window reading that tmux; its pane id
    "$TMUX_REAL" -L "$LC" new-window -d -P -F '#{pane_id}' -t t: -c "$LCD" \
        "env XDG_STATE_HOME=$(tq "$LCD") COCKPIT_LOG=$(tq "$LCD/tui.log") COCKPIT_TMUX=$(tq "$1") \
$(tq "$COCKPIT_TUI_BIN") board"
}
lc_cap() { "$TMUX_REAL" -L "$LC" capture-pane -p -t "$1"; }
fp_cap() { "$TMUX_REAL" -L "$FP" capture-pane -p -J -t "$FPW" 2>/dev/null; }
fp_row() { fp_cap | sed -e 's/┃.*//' -e 's/┏.*//' -e 's/┗.*//' | grep -F "$1"; }
fp_until_row() {             # <title> <text>
    local i
    for i in $(seq 1 "$POLLS"); do
        fp_line=$(fp_row "$1")
        case $fp_line in *"$2"*) return 0 ;; esac
        sleep 0.1
    done
    return 1
}
ft_ms() { printf '%s\n' "$ft_line" | tr ' ' '\n' | sed -n "s/^$1=\([0-9][0-9]*\)ms\$/\1/p"; }
rb_cap() { "$TMUX_REAL" -L "$RB" capture-pane -p -J -t "$RBW" 2>/dev/null; }
rb_until_row() {             # <text>
    local i
    for i in $(seq 1 "$POLLS"); do
        rb_line=$(rb_cap | sed -e 's/┃.*//' -e 's/┏.*//' -e 's/┗.*//' | grep -F alpha)
        case $rb_line in *"$1"*) return 0 ;; esac
        sleep 0.1
    done
    return 1
}
bshim() {                     # <dir> <socket> <version-to-report|""> [nopop]
    mkdir -p "$1"
    { printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> %s\n' "$(tq "$BD/argv")"
      [ -z "$3" ] || printf '[ "$1" = -V ] && { echo "tmux %s"; exit 0; }\n' "$3"
      # nopop: display-popup is only logged, so a real client's popup runs no board (#2627)
      [ -z "${4:-}" ] || printf '[ "$1" = display-popup ] && exit 0\n'
      printf 'exec %s -L %s "$@"\n' "$TMUX_REAL" "$2"
    } > "$1/tmux"
    chmod +x "$1/tmux"
}
bkey()  { "$TMUX_REAL" -L "$1" list-keys -T prefix 2>/dev/null | awk -v k="$2" '$4==k'; }
bloaded() {
    local i
    for i in $(seq 1 40); do
        "$TMUX_REAL" -L "$1" list-keys -T root 2>/dev/null | grep -q C-MouseDown3Pane && return 0
        sleep 0.1
    done
    return 1
}
pw_unk() {                    # <verb> -> the wrapper's note for a verb it does not know
    printf 'display-message -c cl -l cockpit: the board sent "%s", %s; run make tui in %s;' \
        "$1" 'which this plugin does not know' "$(cd -P "$BD/p" && pwd)"
}
bver() {                      # <version> -> the load's cockpit-tui message, if any
    local b="cockpit-bw7-$1-$$"
    bshim "$BD/s7" "$b" ""; rm -f "$BD/argv"
    # `layout pinned` names no save, as on a server with none from before its start: the line
    # naming one is the first-start block's (#1691).
    printf '#!/bin/sh\n[ "$1" = hook ] && { echo %s; exit 0; }\n[ "$1" = layout ] && exit 0\necho "cockpit-tui %s"\n' \
        "$bw_abi" "$1" > "$BD/vtui"; chmod +x "$BD/vtui"
    COCKPIT_TUI_BIN="$BD/vtui" PATH="$BD/s7:$PATH" "$TMUX_REAL" -L "$b" -f /dev/null new-session \
        -d -s t 'sleep 300' >/dev/null 2>&1
    "$TMUX_REAL" -L "$b" run-shell "$(tq "$BD/p/cockpit.tmux")" >/dev/null 2>&1; bloaded "$b"
    grep 'display-message -l tmux-cockpit: cockpit-tui' "$BD/argv" 2>/dev/null
    "$TMUX_REAL" -L "$b" kill-server >/dev/null 2>&1
}
wact() {                      # <action-line> [-] [<expect>] -> every argv the wrapper produced; - gives no -c
    local -a bwc=(-c cl)
    [ "${2:-}" != - ] || bwc=()
    : > "$BD/wargv"; : > "$BD/bargv"; rm -f "$BD/once" "$BD/expect"; printf '%s\n' "$1" > "$BD/line"
    [ -z "${3:-}" ] || printf '%s\n' "$3" > "$BD/expect"
    cat > "$BD/p/bin/cockpit-tui" <<BDBIN
#!/bin/sh
[ "\$1" = --version ] && { echo "cockpit-tui 9.9.9"; exit 0; }
printf '%s\\n' "\$*" >> "$BD/bargv"
[ "\${5:-}" = "" ] || cat "\$5" >> "$BD/bargv"
# #2671: resume restart as $BD/rsay, a snippet a test writes, says and exits
[ "\$1 \${2:-}" != "resume restart" ] || [ ! -e "$BD/rsay" ] || . "$BD/rsay"
[ -e "$BD/once" ] && exit 0
: > "$BD/once"
cat "$BD/line" > "\$COCKPIT_ACTION"
[ ! -e "$BD/expect" ] || cat "$BD/expect" > "\$COCKPIT_ACTION.expect"
[ ! -e "$BD/yes" ] || cat "$BD/yes" > "\$COCKPIT_ACTION.yes"
[ ! -e "$BD/yeslink" ] || ln -s "$BD/yeslink" "\$COCKPIT_ACTION.yes"
BDBIN
    chmod +x "$BD/p/bin/cockpit-tui"
    # The copy's stub, named: the suite exports its own real binary.
    # #2671: BD_PTY runs the wrapper on a pty of $BD/ptyrun.py's, its pid in $BD/ptypid. HUP, INT
    # and TERM go back to their defaults where they can (sig_dfl), as a suite in the background
    # starts the wrapper with INT ignored, which bash cannot trap. A wrapper a signal ends, or the
    # pty runner a row kills, makes this shell print a line of its own: the outer 2>/dev/null takes
    # it, as td_kill's does, and the wrapper's own output still goes to $BD/wout.
    { env ${bd_dfl[@]+"${bd_dfl[@]}"} PATH="$BD/rec:$PATH" COCKPIT_LOG="$BD/tui.log" \
        COCKPIT_TUI_BIN="$BD/p/bin/cockpit-tui" ${BD_PTY:+python3 -I "$BD/ptyrun.py" "$BD/ptypid"} \
        "$BD/p/scripts/cockpit-board" ${bwc[@]+"${bwc[@]}"} </dev/null >"$BD/wout" 2>&1; } 2>/dev/null
    tr '\n' ';' < "$BD/wargv"
}
bruns() { tr '\n' ';' < "$BD/bargv"; }
inject() { wact "${1//@/$BD/pwn}"; [ -e "$BD/pwn" ] && printf pwned; }
echo "== cockpit-board: the return trip lands on the same pane, and a ✕ note stays =="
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
    until_cap "$RB" "$RBW" '*board · 3 agents*'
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
    bad "the board opens in a window" "board · 3 agents" \
    "$("$TMUX_REAL" -L "$RB" capture-pane -p -t "$RBW")"
"$TMUX_REAL" -L "$RB" send-keys -t "$RBW" 2 r
until_file "$RBD/rv" '*-p*'
is "r on tile 2 reviews its pane, its lines said to the board's client" "-p $RBX -c rb-client;" \
   "$(rb_rv)"
# the stub returns at once: the board must come back, on that same pane
until_cap "$RB" "$RBW" '*board · 3 agents*' ||
    bad "r returns to the board" "board · 3 agents" \
    "$("$TMUX_REAL" -L "$RB" capture-pane -p -t "$RBW")"
"$TMUX_REAL" -L "$RB" send-keys -t "$RBW" r
until_file "$RBD/rv" '*-p*-p*'
is "r, then the return, lands on the same pane" "-p $RBX -c rb-client;-p $RBX -c rb-client;" \
   "$(rb_rv)"

until_cap "$RB" "$RBW" '*board · 3 agents*'
"$TMUX_REAL" -L "$RB" send-keys -t "$RBW" f
until_cap "$RB" "$RBW" '*will send*' ||
    bad "f opens the panel in the same window" "will send" \
    "$("$TMUX_REAL" -L "$RB" capture-pane -p -t "$RBW")"
"$TMUX_REAL" -L "$RB" send-keys -t "$RBW" Escape
until_cap "$RB" "$RBW" '*board · 3 agents*' ||
    bad "esc on the panel's Home returns to the board" "board · 3 agents" \
    "$("$TMUX_REAL" -L "$RB" capture-pane -p -t "$RBW")"
"$TMUX_REAL" -L "$RB" send-keys -t "$RBW" r
until_file "$RBD/rv" '*-p*-p*-p*'
is "f, then esc on Home, returns on the same pane" \
   "-p $RBX -c rb-client;-p $RBX -c rb-client;-p $RBX -c rb-client;" "$(rb_rv)"

until_cap "$RB" "$RBW" '*board · 3 agents*'
"$TMUX_REAL" -L "$RB" send-keys -t "$RBW" Enter
rb_gone "$RBW" ||
    bad "jump ends the loop" "the window closes" \
    "$("$TMUX_REAL" -L "$RB" capture-pane -p -t "$RBW")"
# =t: and not t: a bare t is tried as a window name prefix before a session, and
# automatic-rename can name an agent window "tmux" (the fork before its exec).
is "jump ends the loop, on the pane it jumped to" "$RBX" \
    "$("$TMUX_REAL" -L "$RB" display -p -t =t: '#{pane_id}')"
is "board.state keeps the selection" "cockpit-board-state 1;sel $RBX;" \
   "$(tr '\n' ';' < "$RBD/state/tmux-cockpit/board.state" 2>/dev/null)"
is "created 0600" "600" "$(stat -c %a "$RBD/state/tmux-cockpit/board.state" 2>/dev/null)"

# The next plain prefix w opens on it too; @cockpit_board_return off makes r one-way.
"$TMUX_REAL" -L "$RB" set -g @cockpit_board_return off >/dev/null 2>&1
rb_open
"$TMUX_REAL" -L "$RB" send-keys -t "$RBW" r
until_file "$RBD/rv" '*-p*-p*-p*-p*'
is "a fresh board opens on the saved pane" "-p $RBX -c rb-client" "$(tail -1 "$RBD/rv")"
rb_gone "$RBW" ||
    bad "@cockpit_board_return off keeps r one-way" "the window closes" \
    "$("$TMUX_REAL" -L "$RB" capture-pane -p -t "$RBW")"
ok "@cockpit_board_return off keeps r one-way"
"$TMUX_REAL" -L "$RB" set -gu @cockpit_board_return >/dev/null 2>&1

# D20: two boards opened together, one with a success note, one with a ✕ note.
# Once the success note has faded (5 s), the ✕ one must still be there.
printf 'cockpit: sent to %s\n' "$RBX" > "$RBD/ok"
printf '✕ cockpit: the pane now runs bash, not claude; nothing sent\n' > "$RBD/no"
# A pane that is no agent: whatever a board would write over it is a real one.
printf 'cockpit-board-state 1\nsel %%0\n' > "$RBD/state/tmux-cockpit/board.state"
rb_bin() { "$TMUX_REAL" -L "$RB" new-window -d -P -F '#{pane_id}' -t t: \
        "$RBENV COCKPIT_READONLY=1 $(tq "$COCKPIT_TUI_BIN") board --note $(tq "$1")"
}
RBOK=$(rb_bin "$RBD/ok"); RBNO=$(rb_bin "$RBD/no")
until_cap "$RB" "$RBOK" '*cockpit: sent to*' ||
    bad "a success note shows" "cockpit: sent to" \
    "$("$TMUX_REAL" -L "$RB" capture-pane -p -t "$RBOK")"
until_cap "$RB" "$RBNO" '*nothing sent · esc dismiss*' ||
    bad "a ✕ note shows with its way out" "· esc dismiss" \
    "$("$TMUX_REAL" -L "$RB" capture-pane -p -t "$RBNO")"
rbfaded=
for i in $(seq 1 $((POLLS * 2))); do
    case "$("$TMUX_REAL" -L "$RB" capture-pane -p -t "$RBOK" 2>/dev/null)" in
        *'cockpit: sent to'*) sleep 0.1 ;;
        *'↵ jump'*) rbfaded=1; break ;;
        *) sleep 0.1 ;;
    esac
done
is "the success note fades" "1" "$rbfaded"
case "$("$TMUX_REAL" -L "$RB" capture-pane -p -t "$RBNO")" in
    *'nothing sent · esc dismiss'*) ok "a ✕ note survives the ticks that fade a success note" ;;
    *) bad "a ✕ note survives the ticks that fade a success note" "the ✕ note" \
            "$("$TMUX_REAL" -L "$RB" capture-pane -p -t "$RBNO")" ;;
esac
"$TMUX_REAL" -L "$RB" send-keys -t "$RBNO" Escape
until_cap "$RB" "$RBNO" '*↵ jump*' ||
    bad "esc only dismisses the ✕ note" "the key bar" \
    "$("$TMUX_REAL" -L "$RB" capture-pane -p -t "$RBNO")"
is "and leaves the board open" "$RBNO" \
    "$("$TMUX_REAL" -L "$RB" list-panes -a -F '#{pane_id}' | grep -x "$RBNO")"
"$TMUX_REAL" -L "$RB" send-keys -t "$RBOK" q
rb_gone "$RBOK"
is "COCKPIT_READONLY writes no board.state" "sel %0" \
    "$(tail -1 "$RBD/state/tmux-cockpit/board.state")"
"$TMUX_REAL" -L "$RB" send-keys -t "$RBNO" q
"$TMUX_REAL" -L "$RB" kill-server >/dev/null 2>&1
fi

bly_open() {                   # -> BLYW, the wrapper's pane, with the board drawn
    BLYW=$("$TMUX_REAL" -L "$BLY" new-window -d -P -F '#{pane_id}' -t t: -c "$BLYD" \
        "$BLYENV $(tq "$BLYD/p/scripts/cockpit-board") -c bly-client")
    until_cap "$BLY" "$BLYW" '*board · 3 agents*'
}
bly_gone() {                   # <pane>
    local i
    for i in $(seq 1 "$POLLS"); do
        "$TMUX_REAL" -L "$BLY" list-panes -a -F '#{pane_id}' 2>/dev/null | grep -qx "$1" || return 0
        sleep 0.1
    done
    return 1
}
bly_cap() { "$TMUX_REAL" -L "$BLY" capture-pane -p -t "$BLYW" 2>/dev/null; }
kb_open() {                   # <pane> <action-dir> -> KBW, a board on that pane
    KBW=$("$TMUX_REAL" -L "$KB" new-window -d -P -F '#{pane_id}' -t t: \
        "env COCKPIT_READONLY=1 XDG_STATE_HOME=$(tq "$KBD/state") COCKPIT_ACTION=$(tq "$2/act") \
$(tq "$COCKPIT_TUI_BIN") board --select $1")
    until_cap "$KB" "$KBW" '*board · 2 agents*'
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
au_ask() {                    # <tool_use id> <question>: an assistant row that asks it
    local u='{"type":"assistant","message":{"content":[{"type":"tool_use","id":"%s",'
    u+='"name":"AskUserQuestion","input":{"questions":[{"question":"%s","header":"Merge",'
    u+='"multiSelect":false,"options":[{"label":"Yes","description":"squash"},'
    u+='{"label":"No","description":"wait"}]}]}}]}}\n'
    # shellcheck disable=SC2059  # the row is the format
    printf "$u" "$1" "$2"
}
au_result() {                 # <tool_use id>: the user row that answers it in the pane
    local u='{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"%s",'
    u+='"content":"Yes"}]}}\n'
    # shellcheck disable=SC2059  # the row is the format
    printf "$u" "$1"
}
au_open() {                   # <pane> <action-dir> -> AUW, a board on that pane
    AUW=$("$TMUX_REAL" -L "$AU" new-window -d -P -F '#{pane_id}' -t t: -c "$AUD" \
        "env COCKPIT_READONLY=1 XDG_STATE_HOME=$(tq "$AUD/state") CLAUDE_CONFIG_DIR=$(tq "$AUD/cfg") \
COCKPIT_ACTION=$(tq "$2/act") $(tq "$COCKPIT_TUI_BIN") board --select $1")
    until_cap "$AU" "$AUW" '*board · 2 agents*'
}
au_cap() { "$TMUX_REAL" -L "$AU" capture-pane -p -J -t "$AUW" 2>/dev/null; }
bf_open() {                   # -> BFW, a board in its own window, its list drawn
    BFW=$("$TMUX_REAL" -L "$BF" new-window -d -P -F '#{pane_id}' -t alpha: \
        "env XDG_STATE_HOME=$(tq "$BFD") COCKPIT_LOG=$(tq "$BFD/tui.log") \
$(tq "$COCKPIT_TUI_BIN") board")
    until_cap "$BF" "$BFW" '*2 sessions*'
}
bf_quit() {                   # q, then wait for the window to go
    local i
    "$TMUX_REAL" -L "$BF" send-keys -t "$BFW" q
    for i in $(seq 1 "$POLLS"); do
        "$TMUX_REAL" -L "$BF" list-panes -a -F '#{pane_id}' 2>/dev/null | grep -qx "$BFW" ||
            return 0
        sleep 0.1
    done
    return 1
}
bf_state() { tr '\n' ';' < "$BFD/tmux-cockpit/board.state" 2>/dev/null | sed 's/sel %[0-9]*;//'; }
bn_open() {                   # -> BNW, a board in its own window, its list drawn
    BNW=$("$TMUX_REAL" -L "$BN" new-window -d -P -F '#{pane_id}' -t alpha: \
        "env XDG_STATE_HOME=$(tq "$BND") COCKPIT_LOG=$(tq "$BND/tui.log") \
$(tq "$COCKPIT_TUI_BIN") board")
    until_cap "$BN" "$BNW" '*2 sessions*'
}
bn_cap() { "$TMUX_REAL" -L "$BN" capture-pane -p -t "$BNW"; }
bn_quit() {                   # q, then wait for the window to go
    local i
    "$TMUX_REAL" -L "$BN" send-keys -t "$BNW" q
    for i in $(seq 1 "$POLLS"); do
        "$TMUX_REAL" -L "$BN" list-panes -a -F '#{pane_id}' 2>/dev/null | grep -qx "$BNW" ||
            return 0
        sleep 0.1
    done
    return 1
}
bn_state() { tr '\n' ';' < "$BND/tmux-cockpit/board.state" 2>/dev/null | sed 's/sel %[0-9]*;//'; }
pv_cap() { "$TMUX_REAL" -L "$PV" capture-pane -p -t "$PVW"; }
tui_tmux_log() {              # <path> <calls> cmd|argv
    local words='"$1"' calls
    [ "$3" = argv ] && words='"$*"'
    calls=$(tq "$2")
    printf '#!/bin/sh\n[ "$1" = -u ] || { printf "no -u: %%s\\n" "$*" >> %s; exit 2; }\nshift\nprintf "%%s\\n" %s >> %s\nexec %s -u "$@"\n' \
        "$calls" "$words" "$calls" "$(tq "$TMUX_REAL")" > "$1"
    chmod +x "$1"
}
tg_open() {                   # <switch> -> TGW, a board in its own window
    TGW=$("$TMUX_REAL" -L "$TG" new-window -d -P -F '#{pane_id}' -t t: -c "$TGD" \
        "env -u COCKPIT_TMUX PATH=$(tq "$TGD/bin:$PATH") COCKPIT_TEST_TMUX_GUARD=$1 \
XDG_STATE_HOME=$(tq "$TGD") COCKPIT_LOG=$(tq "$TGD/tui.log") $(tq "$COCKPIT_TUI_BIN") board")
}
tg_cap() { "$TMUX_REAL" -L "$TG" capture-pane -p -t "$TGW"; }
tg_calls() { cat "$TGD/calls" 2>/dev/null | wc -l | tr -d ' '; }
hf_open() {                   # <state folder> -> HFW, a board in its own window
    HFW=$("$TMUX_REAL" -L "$HF" new-window -d -P -F '#{pane_id}' -t t: -c "$HFD" \
        "env -u COCKPIT_GLYPHS XDG_STATE_HOME=$(tq "$1") CLAUDE_CONFIG_DIR=$(tq "$HFD/cfg") \
COCKPIT_LOG=$(tq "$HFD/tui.log") $(tq "$COCKPIT_TUI_BIN") board")
}
hf_cap() { "$TMUX_REAL" -L "$HF" capture-pane -p -J -t "$HFW"; }
ve_open() {                   # <COCKPIT_TMUX> <row> -> VEW, a board in its own window and folders
    VEW=$("$TMUX_REAL" -L "$VE" new-window -d -P -F '#{pane_id}' -t t: -c "$VED" \
        "env -u COCKPIT_GLYPHS COCKPIT_TMUX=$(tq "$1") XDG_STATE_HOME=$(tq "$VED/state-$2") \
CLAUDE_CONFIG_DIR=$(tq "$VED/cfg") COCKPIT_LOG=$(tq "$VED/tui-$2.log") $(tq "$COCKPIT_TUI_BIN") board")
}
ve_cap() { "$TMUX_REAL" -L "$VE" capture-pane -p -J -t "$VEW" 2>/dev/null | head -n 1; }
ve_set() { "$TMUX_REAL" -L "$VE" set -g @cockpit_poll_err "$1" >/dev/null 2>&1; }
ve_unset() { "$TMUX_REAL" -L "$VE" set -gu @cockpit_poll_err >/dev/null 2>&1; }
ve_shut() {                   # the row's board, flag and option gone
    "$TMUX_REAL" -L "$VE" kill-pane -t "$VEW" >/dev/null 2>&1
    rm -f "$VED/fail"
    ve_unset
}
ve_gone() {                   # until the header has its agent and no poll error part
    local i
    for i in $(seq 1 "$POLLS"); do
        case "$(ve_cap)" in
            *"cannot poll"*) ;;
            *"board · 1 agent"*) return 0 ;;
        esac
        sleep 0.1
    done
    return 1
}
pj_n() { local n; n=$(grep -cx "$1" "$PJD/calls" 2>/dev/null); printf '%s' "${n:-0}"; }
pj_key() {                    # <key>  one press, then poll for one more capture-pane
    local n i
    n=$(pj_n capture-pane)
    "$TMUX_REAL" -L "$PJ" send-keys -t "$PJW" "$1"
    for i in $(seq 1 "$POLLS"); do
        [ "$(pj_n capture-pane)" -gt "$n" ] && return 0
        sleep 0.02
    done
    return 1
}
bt_caps() {                   # each capturing call: fetch|look, then how many it captured
    awk '/^list-panes/ { f = 1 }
         /capture-pane/ { print (f ? "fetch" : "look"), gsub(/capture-pane/, "&"); f = 0 }' \
        "$BTD/calls" 2>/dev/null
}
echo "== cockpit-panel: insert pastes without Enter, send adds it, and the text arrives clean =="
# The panel is the one wrapper that writes into a pane, so it is driven for real:
# a fake claude, a target running cat, the panel in a second window, send-keys.
if need_tmux "cockpit-panel end to end"; then :; else
# The folder's own name holds a blank, so that the paths this block pastes into a pane's
# command string are odd whatever TMPDIR is: bare, sh split them (#990, C2c).
PN="cockpit-pn-$$"; SOCKS="$SOCKS $PN"; PND="$(mktmpd)/p n"
mkdir -p "$PND/bin" "$PND/cache" "$PND/cfg"
# Without the blank the rows below would pass with a path pasted bare (#1069): it is the
# blank in this name that makes them red then, whatever TMPDIR is (#1076).
is "the block's own folder has a blank in its name" "blank" \
   "$(case "${PND##*/}" in *' '*) echo blank ;; *) echo "none in ${PND##*/}" ;; esac)"
# With $PND/hang present the fake records its pid and parent, then never answers. It first
# writes which of one Claude session's variables, and CLAUDE_CONFIG_DIR, reached it (#2096).
PNV='CLAUDECODE|CLAUDE_CODE_CHILD_SESSION|CLAUDE_CODE_MESSAGING_SOCKET|CLAUDE_PID'
PNV="$PNV|CLAUDE_CODE_MESSAGING_TOKEN|CLAUDE_CODE_SESSION_ID|CLAUDE_EFFORT|CLAUDE_CONFIG_DIR"
cat > "$PND/bin/claude" <<PNFAKE
#!/bin/sh
env | cut -d= -f1 | grep -xE '$PNV' | LC_ALL=C sort | paste -sd' ' - > "$PND/claude.env"
cat >/dev/null
[ -e "$PND/hang" ] && { echo \$\$ > "$PND/cpid"; echo \$PPID > "$PND/ppid"; exec sleep 300; }
cat "$PND/reply"
PNFAKE
chmod +x "$PND/bin/claude"
"$TMUX_REAL" -L "$PN" -f /dev/null new-session -d -s t -x 120 -y 40 'exec sleep 300' >/dev/null 2>&1
# The fake is found on PATH, as the real one would be; COCKPIT_CLAUDE would beat it.
PNENV="env -u COCKPIT_CLAUDE $(tq "PATH=$PND/bin:$SHIM:/usr/bin:/bin")"
PNENV="$PNENV XDG_CACHE_HOME=$(tq "$PND/cache") XDG_CONFIG_HOME=$(tq "$PND/cfg")"
PNENV="$PNENV COCKPIT_LOG=$(tq "$PND/tui.log")"
# #2096: and the seven variables Claude Code sets for one session's subprocesses.
PNENV="$PNENV CLAUDECODE=1 CLAUDE_CODE_CHILD_SESSION=1 CLAUDE_CODE_MESSAGING_SOCKET=1"
PNENV="$PNENV CLAUDE_CODE_MESSAGING_TOKEN=1 CLAUDE_CODE_SESSION_ID=1 CLAUDE_PID=1 CLAUDE_EFFORT=1"
pn_gone() {                   # <pane>  the wrapper has exited and its window with it
    local i
    for i in $(seq 1 "$POLLS"); do
        "$TMUX_REAL" -L "$PN" list-panes -a -F '#{pane_id}' 2>/dev/null | grep -qx "$1" || return 0
        sleep 0.1
    done
    return 1
}
pn_go() {                     # <target-cmd> <draft>  -> PNA target, PNB panel, at the result view
    PNA=$("$TMUX_REAL" -L "$PN" new-window -d -P -F '#{pane_id}' -t t: "$1")
    PNB=$("$TMUX_REAL" -L "$PN" new-window -d -P -F '#{pane_id}' -t t: \
        "$PNENV $(tq "$DIR/scripts/cockpit-panel") -p $PNA -c pn-client")
    until_cap "$PN" "$PNB" '*will send*' || return 1
    "$TMUX_REAL" -L "$PN" send-keys -t "$PNB" 1
    "$TMUX_REAL" -L "$PN" send-keys -t "$PNB" -l "$2"
    "$TMUX_REAL" -L "$PN" send-keys -t "$PNB" C-s
    until_cap "$PN" "$PNB" '*i insert*'
}
pn_count() { "$TMUX_REAL" -L "$PN" capture-pane -p -t "$1" | grep -cxF "$2"; }
pn_cap() { "$TMUX_REAL" -L "$PN" capture-pane -p -t "$PNB" 2>/dev/null; }

printf '<text>panel says hi</text>' > "$PND/reply"
pn_go 'exec cat' 'say hi' ||
    bad "the panel reaches its result view" "i insert" \
    "$("$TMUX_REAL" -L "$PN" capture-pane -p -t "$PNB")"
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" i
pn_gone "$PNB"
until_cap "$PN" "$PNA" '*panel says hi*'
# cat echoes a pasted line once and prints it again only after Enter.
is "i inserts the answer into the target pane without Enter" "1" \
    "$(pn_count "$PNA" 'panel says hi')"
# #2096: cockpit-panel starts the binary with none of the seven, so its claude -p has none.
is "#2096: the panel's claude -p starts with none of one Claude session's variables" "ran|" \
   "$([ -f "$PND/claude.env" ] && printf 'ran|%s' "$(cat "$PND/claude.env")")"

pn_go 'exec cat' 'say hi' || bad "the panel reaches its result view (send)" "i insert" "$(pn_cap)"
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" s
until_cap "$PN" "$PNB" '*confirm*'
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" Enter
pn_gone "$PNB"
until_cap "$PN" "$PNA" '*panel says hi*panel says hi*'
is "s, after its confirm, sends the answer and presses Enter" "2" \
    "$(pn_count "$PNA" 'panel says hi')"

# A target that turns bracketed paste on shows the markers through the tty's
# echo, so one paste carrying both lines is visible as one 200~ ... 201~ pair.
printf '<text>line one\nline two</text>' > "$PND/reply"
pn_go "printf '\\033[?2004h'; exec cat" 'two lines' ||
    bad "the panel reaches its result view (two lines)" "i insert" "$(pn_cap)"
# cat is not a program known to take a paste whole, so Insert confirms first.
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" i
until_cap "$PN" "$PNB" '*may run each line*confirm*' ||
    bad "a multi-line insert into cat asks first" "may run each line" "$(pn_cap)"
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" Enter
pn_gone "$PNB"
if until_cap "$PN" "$PNA" '*200~line one*line two*201~*'; then
    ok "a multi-line answer arrives as one bracketed paste, its lines in order"
else
    bad "a multi-line answer arrives as one bracketed paste, its lines in order" \
        "^[[200~line one ... line two^[[201~" "$("$TMUX_REAL" -L "$PN" capture-pane -p -t "$PNA")"
fi

printf '<text>ab\033[31mcd\007ef</text>' > "$PND/reply"
pn_go 'exec cat' 'colour' || bad "the panel reaches its result view (colour)" "i insert" "$(pn_cap)"
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" i
pn_gone "$PNB"
until_cap "$PN" "$PNA" '*cdef*'
# An ESC that got through would echo as ^[ and the BEL would vanish silently.
is "control characters never reach the pane" "ab[31mcdef" \
   "$("$TMUX_REAL" -L "$PN" capture-pane -p -t "$PNA" | grep -F cdef)"
is "and the paste buffer is gone afterwards" "" \
   "$("$TMUX_REAL" -L "$PN" list-buffers -F '#{buffer_name}' 2>/dev/null | grep cockpit-panel)"
is "the panel never lists a board wake channel" "" \
    "$("$TMUX_REAL" -L "$PN" show-option -gqv @cockpit_board_wake)"

# A popup torn down mid-call (SIGTERM, SIGHUP as its pty goes) or a binary killed
# outright (SIGKILL) must not leave its claude running. Pids are checked first: the claude's
# start is read while cockpit-tui, checked by name, is its parent, and a kill left to do later
# checks it (#1227).
pn_hang() {                   # <signal>  -> "<claude pid> <start>", or empty; kills the panel
    rm -f "$PND/cpid" "$PND/ppid"; touch "$PND/hang"
    PNA=$("$TMUX_REAL" -L "$PN" new-window -d -P -F '#{pane_id}' -t t: 'exec cat')
    PNB=$("$TMUX_REAL" -L "$PN" new-window -d -P -F '#{pane_id}' -t t: \
        "$PNENV $(tq "$DIR/scripts/cockpit-panel") -p $PNA -c pn-client")
    until_cap "$PN" "$PNB" '*will send*' || return 1
    "$TMUX_REAL" -L "$PN" send-keys -t "$PNB" 1
    "$TMUX_REAL" -L "$PN" send-keys -t "$PNB" -l 'hang'
    "$TMUX_REAL" -L "$PN" send-keys -t "$PNB" C-s
    until_file "$PND/ppid" '[0-9]*' || return 1
    local tui comm='' pc cst
    tui=$(cat "$PND/ppid") pc=$(cat "$PND/cpid")
    [ -r "/proc/$tui/comm" ] && read -r comm 2>/dev/null < "/proc/$tui/comm"
    [ "$comm" = cockpit-tui ] || return 1
    cst=$(pid_kid "$pc" "$tui") || return 1
    kill "-$1" "$tui"
    printf '%s %s' "$pc" "$cst"
}
pn_dead() {                   # <pid>  gone, or a zombie nobody waits for
    local i st
    for i in $(seq 1 "$POLLS"); do
        st=$(sed 's/^.*) //' "/proc/$1/stat" 2>/dev/null | cut -c1)
        case "$st" in ''|Z) return 0 ;; esac
        sleep 0.1
    done
    return 1
}
if [ ! -d /proc/self ]; then
    skip_ "a killed panel takes its claude with it (no /proc to check pids by name)"
else
    for sig in TERM KILL HUP; do
        read -r pc pcs <<<"$(pn_hang "$sig")"
        if [ -z "$pc" ]; then
            bad "SIG$sig on the panel kills its claude" \
                "a running fake claude under cockpit-tui" "none"
        elif pn_dead "$pc"; then
            ok "SIG$sig on the panel kills its claude"
        else
            bad "SIG$sig on the panel kills its claude" "pid $pc gone" "still running"
            pid_sig TERM "$pc" "$pcs" >/dev/null
        fi
        pn_gone "$PNB"
    done
    is "and a killed panel pastes nothing" "0" "$(pn_count "$PNA" 'hang')"
fi
rm -f "$PND/hang"

# The answer is held while you read it, and the pane can move on meanwhile.
printf '<text>panel says hi</text>' > "$PND/reply"
pn_go "sh -c 'cat; exec sleep 300'" 'say hi' ||
    bad "the panel reaches its result view (pane moves on)" "i insert" "$(pn_cap)"
"$TMUX_REAL" -L "$PN" send-keys -t "$PNA" C-d
for i in $(seq 1 "$POLLS"); do
    [ "$("$TMUX_REAL" -L "$PN" display -p -t "$PNA" '#{pane_current_command}')" = sleep ] && break
    sleep 0.1
done
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" i
pn_gone "$PNB"
is "a pane that stopped running what was captured gets nothing" "0" \
    "$(pn_count "$PNA" 'panel says hi')"
case "$(cat "$PND/tui.log" 2>/dev/null)" in
    *"now runs [sleep], not [sh]; nothing sent"*) ok "and the log says why" ;;
    *) bad "and the log says why" "now runs [sleep], not [sh]" \
            "$(tail -3 "$PND/tui.log" 2>/dev/null)" ;;
esac

# Steps stay open: the wrapper runs each action and reopens the panel on them.
printf '<steps><step><note>one</note><cmd>echo first</cmd></step><step><note>two</note><cmd>echo second</cmd></step></steps>' > "$PND/reply"
pn_go 'exec cat' 'two steps' || bad "the panel reaches its steps" "i insert" "$(pn_cap)"
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" i
until_cap "$PN" "$PNA" '*echo first*'
if until_cap "$PN" "$PNB" '*step 1 inserted*1 one*inserted*'; then
    ok "after an insert the panel comes back on the steps, the step marked inserted"
else
    bad "after an insert the panel comes back on the steps, the step marked inserted" \
        "step 1 inserted ... inserted" "$(pn_cap)"
fi
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" s
until_cap "$PN" "$PNB" '*confirm*'
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" Enter
# cat holds the inserted line, so the sent step lands after it and Enter echoes both
until_cap "$PN" "$PNA" '*echo firstecho second*echo firstecho second*'
is "the next step, sent from the reopened panel, lands once with its Enter" "2" \
    "$(pn_count "$PNA" 'echo firstecho second')"
until_cap "$PN" "$PNB" '*step 2 sent*' && ok "and it comes back again, saying so" ||
    bad "and it comes back again, saying so" "step 2 sent" "$(pn_cap)"
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" Escape
until_cap "$PN" "$PNB" '*will send*'
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" q
if pn_gone "$PNB"; then ok "leaving without an action ends the loop"; else
    bad "leaving without an action ends the loop" "the popup gone" "$(pn_cap)"
fi

# Keys typed while the wrapper pastes were aimed at a panel not yet on screen:
# a reflex `s` Enter must not run the next step unseen.
printf '<steps><step><note>one</note><cmd>echo uno</cmd></step><step><note>two</note><cmd>echo dos</cmd></step></steps>' > "$PND/reply"
pn_go 'exec cat' 'two more' || bad "the panel reaches its steps (type-ahead)" "i insert" "$(pn_cap)"
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" s
until_cap "$PN" "$PNB" '*confirm*'
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" Enter
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" s
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" Enter
until_cap "$PN" "$PNB" '*step 1 sent*' ||
    bad "the panel comes back after the send (type-ahead)" "step 1 sent" "$(pn_cap)"
# a sent line shows twice in cat: the echo, then its output
is "keys typed during the handover are dropped, so step 2 never runs" "0:2" \
   "$(pn_count "$PNA" 'echo dos'):$(pn_count "$PNA" 'echo uno')"
case "$(pn_cap)" in *confirm*) bad "and no confirm opened from them" "the steps" "$(pn_cap)" ;;
    *) ok "and no confirm opened from them" ;;
esac
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" q
pn_gone "$PNB"

# The binding: f by default, and the wrapper with the pressed pane.
reload_on "$PN"
case "$("$TMUX_REAL" -L "$PN" list-keys -T prefix f 2>/dev/null)" in
    *"run-shell -b"*key-popup*client_name*pane_id*cockpit-panel*) \
            ok "@cockpit_panel_key unset binds the panel to f" ;;
    *) bad "@cockpit_panel_key unset binds the panel to f" \
            "run-shell -b key-popup ... #{pane_id} ... cockpit-panel" \
         "$("$TMUX_REAL" -L "$PN" list-keys -T prefix f 2>/dev/null)" ;;
esac
"$TMUX_REAL" -L "$PN" set -g @cockpit_panel_key F9 >/dev/null 2>&1
reload_on "$PN"
case "$("$TMUX_REAL" -L "$PN" list-keys -T prefix F9 2>/dev/null)" in
    *key-popup*client_name*pane_id*" 94% 90% "*cockpit-panel*) \
            ok "@cockpit_panel_key F9 opens the panel in a popup on the pressed pane" ;;
    *) bad "@cockpit_panel_key F9 opens the panel in a popup on the pressed pane" \
            "key-popup ... #{pane_id} 94% 90% ... cockpit-panel" \
         "$("$TMUX_REAL" -L "$PN" list-keys -T prefix F9 2>/dev/null)" ;;
esac
loaded_on "$PN" "moving the key takes f back" && is "moving the key takes f back" "0" \
   "$("$TMUX_REAL" -L "$PN" list-keys -T prefix f 2>/dev/null | grep -c cockpit-panel)"
"$TMUX_REAL" -L "$PN" set -g @cockpit_panel_key off >/dev/null 2>&1
reload_on "$PN"
loaded_on "$PN" "turning the key off on a reload takes the old binding back" &&
    is "turning the key off on a reload takes the old binding back" "0:" \
   "$("$TMUX_REAL" -L "$PN" list-keys -T prefix F9 2>/dev/null |
       grep -c cockpit-panel):$("$TMUX_REAL" -L "$PN" show-option -gqv @cockpit_panel_bound)"
pn_keys() { "$TMUX_REAL" -L "$PN" list-keys -T prefix "$1" 2>/dev/null; }
pn_load() { reload_on "$PN"; }
pn_stock_f() {                # <label>  f is tmux's own find-window prompt again
    loaded_on "$PN" "$1" || return
    case "$(pn_keys f)" in *cockpit*) bad "$1" "command-prompt find-window" "$(pn_keys f)" ;;
        *'command-prompt'*'find-window -Z'*) ok "$1" ;;
        *) bad "$1" "command-prompt find-window" "$(pn_keys f)" ;;
        esac
}
"$TMUX_REAL" -L "$PN" set -g @cockpit_panel_key f >/dev/null 2>&1; pn_load
"$TMUX_REAL" -L "$PN" set -g @cockpit_panel_key off >/dev/null 2>&1; pn_load
pn_stock_f "turning the panel off on f gives f back to stock find-window"
# The retired side fix is gone with its sweep (#1370): a reload leaves a key bound
# to its script as the user's, and f, with the panel off, stays stock.
"$TMUX_REAL" -L "$PN" bind-key -T prefix g display-popup \
    -E "/old/scripts/tmux-fixer -p %1" >/dev/null 2>&1
pn_load
pnr="a reload leaves a binding on g that runs tmux-fixer as it is (#1370)"
loaded_on "$PN" "$pnr" &&
    case "$(pn_keys g)" in *scripts/tmux-fixer*) ok "$pnr" ;;
        *) bad "$pnr" "display-popup of /old/scripts/tmux-fixer" "$(pn_keys g)" ;; esac
pn_stock_f "and f, with the panel off, stays stock find-window"
"$TMUX_REAL" -L "$PN" unbind-key -T prefix g >/dev/null 2>&1
# @cockpit_fixer_key is retired with it (#1370): set to off, it no longer keeps stock
# f, and with no panel key the panel takes its default f.
"$TMUX_REAL" -L "$PN" set -gu @cockpit_panel_key >/dev/null 2>&1
"$TMUX_REAL" -L "$PN" set -g @cockpit_fixer_key off >/dev/null 2>&1; pn_load
pnr="@cockpit_fixer_key off with no panel key leaves the panel on f (#1370)"
loaded_on "$PN" "$pnr" && is "$pnr" "1" "$(pn_keys f | grep -c cockpit-panel)"
"$TMUX_REAL" -L "$PN" set -gu @cockpit_fixer_key >/dev/null 2>&1
"$TMUX_REAL" -L "$PN" set -g @cockpit_panel_key f >/dev/null 2>&1; pn_load
is "an explicit @cockpit_panel_key f binds the panel on f" "1" "$(pn_keys f | grep -c cockpit-panel)"
pn_mode() { pn_keys f | grep -o 'COCKPIT_PANEL_MODE=[a-z]*'; }
is "@cockpit_panel_mode unset hands the panel auto" "COCKPIT_PANEL_MODE=auto" "$(pn_mode)"
"$TMUX_REAL" -L "$PN" set -g @cockpit_panel_mode tablet >/dev/null 2>&1; pn_load
is "@cockpit_panel_mode tablet reaches the popup's environment" \
    "COCKPIT_PANEL_MODE=tablet" "$(pn_mode)"
"$TMUX_REAL" -L "$PN" set -g @cockpit_panel_mode Tablet >/dev/null 2>&1; pn_load
is "a word that is not auto, pc or tablet binds auto" "COCKPIT_PANEL_MODE=auto" "$(pn_mode)"
"$TMUX_REAL" -L "$PN" set -gu @cockpit_panel_mode >/dev/null 2>&1
unset -f pn_keys pn_load pn_stock_f pn_mode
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
# #365 child 5: the basket option's value, as the case set it in bopt
[ "\$1" = show-options ] && { cat "$PND/bopt" 2>/dev/null; exit 0; }
# the @cockpit_glyphs read (#293) is not an action: unset, unrecorded
[ "\$*" = "show-option -gqv @cockpit_glyphs" ] && exit 0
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
# The stub plays an attacker too: a .clean planted beside the action file must
# never be what gets pasted.
cat > "$PND/p/bin/cockpit-tui" <<PNSTUB
#!/bin/sh
[ "\$1" = --version ] && { echo "cockpit-tui 9.9.9"; exit 0; }
# label (#1407): a fixed lbl<N>, the pane the wrapper asked about
[ "\$1" = label ] && { printf 'lbl%s\n' "\${2#%}"; exit 0; }
# workdir (#2467): the block's folder, without a tmux read, since the tmux here only records
[ "\$1" != workdir ] || { printf '%s\n' $(tq "$PND/p"); exit 0; }
dir=\${COCKPIT_ACTION%/*}
stat -c %a "\$dir" > "$PND/dmode"
printf evil > "\$COCKPIT_ACTION.clean"
[ -e "$PND/basket" ] && cp "$PND/basket" "\$COCKPIT_ACTION.basket"
cat "$PND/line" > "\$COCKPIT_ACTION"
[ -e "$PND/text" ] && cat "$PND/text" > "\$COCKPIT_ACTION.text"
cat "$PND/cmd" > "\$COCKPIT_ACTION.cmd"
printf '%s\n' "\$*" >> "$PND/bargv"
printf '%s\n' "\${COCKPIT_PANEL_HIDE_TAKEN:-}" > "$PND/taken"
[ -e "$PND/crash" ] && exit 3
# A state file only on the first run: the resumed one leaves without a way back.
[ -e "$PND/state" ] && [ "\${3:-}" != --resume ] && printf 'S\n' > "\$COCKPIT_ACTION.state"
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
# --ask (#365): the first run opens on the viewer's question; a run after an
# action goes back with --resume alone; anything but two line numbers a <= b is refused
# <args after -p %5> -> the binary's argv, one run a line, and the exit code
pask() {
    : > "$PND/bargv"; printf 'paste %%5\n' > "$PND/line"; printf 'hi' > "$PND/text"
    printf 'zsh\n' > "$PND/cmd"; printf 'zsh\n' > "$PND/now"
    TMPDIR="$PND" PATH="$PND/rec:$PATH" COCKPIT_LOG="$PND/tui.log" \
        COCKPIT_TUI_BIN="$PND/p/bin/cockpit-tui" \
        "$PND/p/scripts/cockpit-panel" -p %5 -c cl "$@" </dev/null >/dev/null 2>&1
    echo "rc=$?"; cat "$PND/bargv"
}
is "--ask reaches the binary on the first run" "rc=0"$'\n'"panel %5 --ask /r/x.rs 3 7" \
    "$(pask --ask /r/x.rs 3 7)"
touch "$PND/state"
is "and a run after an action resumes without it" \
    "rc=0"$'\n'"panel %5 --ask /r/x.rs 3 7"$'\n'"panel %5 --resume */resume --last ok" \
   "$(pask --ask /r/x.rs 3 7 | sed 's| --resume .*/resume| --resume */resume|')"
rm -f "$PND/state"
for pa in "--ask /r/x.rs 7 3" "--ask /r/x.rs 0 1" "--ask /r/x.rs 01 2" "--ask /r/x.rs 3" \
    "--ask /r/x.rs 3 7 8" "--ask  3 7" "--x /r 1 2"; do
    # shellcheck disable=SC2086
    is "cockpit-panel -p %5 -c cl $pa is refused before the binary runs" "rc=2" "$(pask $pa)"
done
is "--ask with an empty file is refused" "rc=2" "$(pask --ask '' 3 7)"
# #2619: the panel's outcome goes to the pressing client, so outside the board, whose note takes
# it instead, a run with no -c is refused before anything runs or is said.
: > "$PND/bargv"; : > "$PND/pargv"
prc=$(TMPDIR="$PND" PATH="$PND/rec:$PATH" COCKPIT_LOG="$PND/tui.log" \
    COCKPIT_TUI_BIN="$PND/p/bin/cockpit-tui" "$PND/p/scripts/cockpit-panel" -p %5 2>&1 \
    </dev/null >/dev/null; echo "rc=$?")
is "the panel with no -c and no board note prints its usage, exits 2 and says nothing (#2619)" \
   "usage: cockpit-panel -p <pane> [-c <client>] [--ask <file> <a> <b>]
rc=2||" "$prc|$(cat "$PND/bargv")|$(cat "$PND/pargv")"
# In a UTF-8 locale [1-9] and [0-9] also match ² and ١: a line ² passed the usage check and
# reached [ -gt ], which failed, so the run went on to the binary (#842).
if PALOC=$(utf8_loc); then
    for pa in "--ask /r/x.rs ² 3" "--ask /r/x.rs 1 1²" "--ask /r/x.rs ١ 3" "--ask /r/x.rs 1 1١"; do
        # shellcheck disable=SC2086
        is "en_US.UTF-8: cockpit-panel -p %5 -c cl $pa is refused before the binary runs" "rc=2" \
           "$( { export LOCPATH=$PALOC LC_ALL=en_US.UTF-8; pask $pa; } 2>/dev/null)"
    done
else
    bad "a UTF-8 locale whose regex [0-9] matches ² and ١ loads (localedef en_US.UTF-8)" \
        "loaded" "none"
fi
# a panel hidden on the pane stays hidden: the ask opens on its question, not on it.
# `display` answers $PND/now, so 4242 is the server's pid that keys the hidden file.
mkdir -p "$PND/xdg/tmux-cockpit/panel"; printf 'H\n' > "$PND/xdg/tmux-cockpit/panel/4242-5.state"
: > "$PND/bargv"; printf '4242\n' > "$PND/now"; printf 'paste %%5\n' > "$PND/line"
PATH="$PND/rec:$PATH" XDG_STATE_HOME="$PND/xdg" COCKPIT_LOG="$PND/tui.log" \
    COCKPIT_TUI_BIN="$PND/p/bin/cockpit-tui" \
    "$PND/p/scripts/cockpit-panel" -p %5 -c cl --ask /r/x.rs 3 7 </dev/null >/dev/null 2>&1
is "--ask leaves a panel hidden on the pane where it is" "panel %5 --ask /r/x.rs 3 7|H" \
   "$(head -1 "$PND/bargv")|$(cat "$PND/xdg/tmux-cockpit/panel/4242-5.state" 2>/dev/null)"
is "and the binary is told the pane's hidden slot is taken" "1" "$(cat "$PND/taken")"
# review-464: a stub that does hide (no action line, a state) must not overwrite it
printf 'H\n' > "$PND/xdg/tmux-cockpit/panel/4242-5.state"; : > "$PND/line"; touch "$PND/state"
: > "$PND/pargv"
PATH="$PND/rec:$PATH" XDG_STATE_HOME="$PND/xdg" COCKPIT_LOG="$PND/tui.log" \
    COCKPIT_TUI_BIN="$PND/p/bin/cockpit-tui" \
    "$PND/p/scripts/cockpit-panel" -p %5 -c cl --ask /r/x.rs 3 7 </dev/null >/dev/null 2>&1
is "a hide on an ask leaves the panel hidden before it" "H" \
    "$(cat "$PND/xdg/tmux-cockpit/panel/4242-5.state")"
is "and says this one is closed" "1" \
    "$(grep -c 'already hidden on lbl5; this one is closed' "$PND/pargv")"
rm -f "$PND/state"; rm -rf "$PND/xdg"
: > "$PND/bargv"; pask >/dev/null
is "a plain run is not told the slot is taken" "" "$(cat "$PND/taken")"
unset -f pask
is "send %5 loads the text, pastes it bracketed, deletes the buffer, presses Enter, says so" \
   "load-buffer -b B -;hi;paste-buffer -p -d -b B -t %5;send-keys -t %5 Enter;display-message -c cl -l cockpit: sent to lbl5;" \
   "$(pact 'send %5' hi)"
is "paste %5 is the same without Enter, and says how much went in" \
   "load-buffer -b B -;hi;paste-buffer -p -d -b B -t %5;display-message -c cl -l cockpit: inserted 2 chars into lbl5;" \
   "$(pact 'paste %5' hi)"
: > "$PND/tui.log"; touch "$PND/fail-load-buffer"
is "a failed load-buffer pastes nothing and says so" \
   "load-buffer -b B -;display-message -c cl -l cockpit: could not load the paste buffer; nothing sent to lbl5;" \
   "$(pact 'paste %5' hi)"
rm -f "$PND/fail-load-buffer"
is "and logs tmux's error" "1" \
    "$(grep -c 'load-buffer failed for %5: boom load-buffer' "$PND/tui.log")"
: > "$PND/tui.log"; touch "$PND/fail-paste-buffer"
is "a failed paste-buffer drops the buffer, sends no Enter and says so" \
   "load-buffer -b B -;hi;paste-buffer -p -d -b B -t %5;delete-buffer -b B;display-message -c cl -l cockpit: could not paste into lbl5; nothing sent;" \
   "$(pact 'send %5' hi)"
rm -f "$PND/fail-paste-buffer"
is "and logs tmux's error" "1" \
    "$(grep -c 'paste-buffer failed for %5: boom paste-buffer' "$PND/tui.log")"
is "an empty text pastes nothing" "" "$(pact 'paste %5' '')"
# #365 child 5: a send that carried the basket's refs clears @cockpit_basket,
# only after the paste landed and only if the basket is still what was sent
printf '/r/a.rs:1-2\n/r/b.rs' > "$PND/basket"
printf '/r/a.rs:1-2\n/r/b.rs\n' > "$PND/bopt"
is "a send with the basket's refs clears it" "1" \
    "$(pact 'send %5' hi | grep -c 'set-option -pu -t %5 @cockpit_basket')"
# the owner's call: an insert (i, y or Enter) spends the basket too
is "an insert with the basket's refs clears it too" "1" \
    "$(pact 'paste %5' hi | grep -c 'set-option -pu -t %5 @cockpit_basket')"
# #582: the compare and the unset are one if-shell -F the server runs; whether it
# keeps a changed basket is the "(#582)" block's, on a real server
is "the clear is one tmux call holding an if-shell, never a separate unset" "1|0" \
   "$(pact 'send %5' hi >/dev/null; \
       grep -c ' if-shell -F -t %5 ' "$PND/pargv")|$(grep -c '^set-option -pu' "$PND/pargv")"
printf '/r/a.rs:1-2\n/r/b.rs\n' > "$PND/bopt"; touch "$PND/fail-paste-buffer"
is "a paste that failed keeps the basket" "0" "$(pact 'send %5' hi | grep -c '@cockpit_basket')"
rm -f "$PND/fail-paste-buffer"
is "COCKPIT_READONLY keeps the basket" "0" \
    "$(COCKPIT_READONLY=1 pact 'send %5' hi | grep -c '@cockpit_basket')"
rm -f "$PND/basket"
is "a send with no basket touches none" "0" "$(pact 'send %5' hi | grep -c '@cockpit_basket')"
rm -f "$PND/bopt"
is "a line for another pane than the one opened on pastes nothing" "" "$(pact 'paste %9' hi)"
is "a board verb pastes nothing" "" "$(pact 'jump %5' hi)"
is "a third field pastes nothing" "" "$(pact 'paste %5 x' hi)"
is "a file planted beside the action file is never pasted" "" "$(pact 'paste %5' '')"
is "and the files live in a private directory" "700" \
    "$(pact 'paste %5' hi >/dev/null; cat "$PND/dmode")"
is "a missing text file pastes nothing" "" "$(pact 'send %5' hi notext)"
is "a pane that runs something else by now gets nothing, and is told why" \
   "display-message -c cl -l cockpit: the pane now runs zsh, not claude; nothing sent;" \
       "$(pact 'send %5' hi '' claude zsh)"
# From the board the refusal is its note, which must stay one line: the board
# refuses a two-line note, and a pane's command can carry a newline.
: > "$PND/note"; COCKPIT_PANEL_NOTE="$PND/note" pact 'send %5' hi '' claude $'zsh\nevil' >/dev/null
is "a refusal from the board is one ✕ line in the note, never a status message" \
   "1 ✕ cockpit: the pane now runs zsh evil, not claude; nothing sent" \
       "$(wc -l < "$PND/note" | tr -d ' ') $(cat "$PND/note")"
rm -f "$PND/caps"; pact 'send %5' hi >/dev/null
is "send waits for the paste to show before Enter: one capture before, one after" "2" \
    "$(wc -l < "$PND/caps" | tr -d ' ')"
rm -f "$PND/caps"; touch "$PND/still"; pact 'send %5' hi >/dev/null; rm -f "$PND/still"
is "and gives up after 20 polls, then still presses Enter" "21 Enter" \
   "$(wc -l < "$PND/caps" |
       tr -d ' ') $(grep -c 'send-keys -t %5 Enter' "$PND/pargv" | sed 's/^1$/Enter/')"
: > "$PND/tui.log"
is "COCKPIT_READONLY runs the panel and sends tmux nothing, not even a message" "" \
    "$(COCKPIT_READONLY=1 pact 'send %5' hi)"
is "and logs what it would have done" "1" "$(grep -c 'readonly, not sent: send %5' "$PND/tui.log")"
is "a text that starts with - is pasted as text, not read as a flag" \
   "load-buffer -b B -;-n hi;paste-buffer -p -d -b B -t %5;display-message -c cl -l cockpit: inserted 5 chars into lbl5;" \
   "$(pact 'paste %5' '-n hi')"
rm -f "$PND/bargv"; pact 'paste %5' hi >/dev/null
is "with no state file the binary runs once" "panel %5" "$(cat "$PND/bargv")"
touch "$PND/state"; rm -f "$PND/bargv"
is "a state file beside the action reruns the binary on it, after the paste" \
   "load-buffer -b B -;hi;paste-buffer -p -d -b B -t %5;display-message -c cl -l cockpit: inserted 2 chars into lbl5;load-buffer -b B -;hi;paste-buffer -p -d -b B -t %5;display-message -c cl -l cockpit: inserted 2 chars into lbl5;" \
   "$(pact 'paste %5' hi)"
# The path is cut out of each run's line before the lines are joined: cut after, the greedy
# pattern would take every run between the first --resume and the last /resume (#1076).
pn_runs() { sed 's| --resume .*/resume| --resume */resume|' "$1" | tr '\n' ';'; }
printf '%s\n' 'panel %5' 'panel %5 --resume /a b/resume --last WRONG' \
    'panel %5 --resume /c/resume --last ok' > "$PND/three"
is "three runs read back as three, a wrong one in the middle still there" \
   "panel %5;panel %5 --resume */resume --last WRONG;panel %5 --resume */resume --last ok;" \
   "$(pn_runs "$PND/three")"
is "and tells it the paste went in" "panel %5;panel %5 --resume */resume --last ok;" \
   "$(pn_runs "$PND/bargv")"
unset -f pn_runs
rm -f "$PND/bargv"; pact 'send %5' hi '' claude zsh >/dev/null
is "or why nothing was sent" \
    "panel %5 --resume */resume --last failed:the pane now runs zsh, not claude" \
   "$(sed -n 2p "$PND/bargv" | sed 's| --resume .*/resume| --resume */resume|')"
rm -f "$PND/bargv"; COCKPIT_READONLY=1 pact 'send %5' hi >/dev/null
is "COCKPIT_READONLY reruns it too, saying nothing was sent" \
    "panel %5 --resume */resume --last failed:COCKPIT_READONLY is set; nothing sent" \
   "$(sed -n 2p "$PND/bargv" | sed 's| --resume .*/resume| --resume */resume|')"
rm -f "$PND/state"
touch "$PND/crash"; : > "$PND/tui.log"
is "a panel that exits non-zero is reported on the client" \
    "display-message -c cl -l cockpit: the panel exited 3 — see $PND/tui.log;" \
   "$(pact 'paste %5' hi)"
is "and under COCKPIT_READONLY only logged" "" "$(COCKPIT_READONLY=1 pact 'paste %5' hi)"
is "the log says what it would have said" "1" \
    "$(grep -c 'readonly, not said: cockpit: the panel exited 3' "$PND/tui.log")"
rm -f "$PND/crash"
fi

ph_open() {                   # <target>  -> PHB, the panel's pane, once it has drawn
    PHB=$("$TMUX_REAL" -L "$PH" new-window -d -P -F '#{pane_id}' -t t: \
        "$PHENV $(tq "$DIR/scripts/cockpit-panel") -p $1 -c ph-client")
    until_cap "$PH" "$PHB" '*panel*'
}
ph_gone() {                   # <pane>
    until_out '' sh -c "'$TMUX_REAL' -L '$PH' list-panes -a -F '#{pane_id}' | grep -x '$1'"
}
ph_cap() { "$TMUX_REAL" -L "$PH" capture-pane -p -t "$PHB" 2>/dev/null; }
ph_hidden() {                 # -> the note the wrapper writes on ^Z, as the board reads it
    rm -f "$PHD/note" "$PHFC"
    PHB=$("$TMUX_REAL" -L "$PH" new-window -d -P -F '#{pane_id}' -t t: \
        "$PHENV COCKPIT_PANEL_NOTE=$(tq "$PHD/note") $(tq "$DIR/scripts/cockpit-panel") -p $PHC")
    until_cap "$PH" "$PHB" '*will send*'
    "$TMUX_REAL" -L "$PH" send-keys -t "$PHB" C-z
    ph_gone "$PHB"
    cat "$PHD/note" 2>/dev/null
}
ph_pkey() {                   # [env words] -> [the COCKPIT_PANEL_KEY the binary got]
    rm -f "$PHD/pkey"
    "$TMUX_REAL" -L "$PH" new-window -d -t t: -c "$PHD" "$PHENV ${1:-} \
COCKPIT_TUI_BIN=$(tq "$PHD/keytui") $(tq "$DIR/scripts/cockpit-panel") -p $PHC -c ph-client"
    until_file "$PHD/pkey" '\[*\]'
    cat "$PHD/pkey" 2>/dev/null
}
ph_help() {                   # -> the ? list of a panel opened on $PHC, then closed
    ph_open "$PHC"
    "$TMUX_REAL" -L "$PH" send-keys -t "$PHB" '?'
    until_cap "$PH" "$PHB" '*on this pane brings it back*'
    ph_cap
    "$TMUX_REAL" -L "$PH" send-keys -t "$PHB" q
    until_cap "$PH" "$PHB" '*will send*'
    "$TMUX_REAL" -L "$PH" send-keys -t "$PHB" q
    ph_gone "$PHB"
}
mx() { rm -f "$MXD"/act*
    python3 -I "$MXPY" "$TMUX_REAL" "$MX" "$MXD/act" "$COCKPIT_TUI_BIN" "$mxa" "$@" 2>&1
}
tp_at() {
    local y x line
    line=$("$TMUX_REAL" -L "$TO" capture-pane -p -t o | grep -n -F -m1 -- "$1") || return 1
    y=${line%%:*}; line=${line#*:}; line=${line%%"$1"*}
    x=$(( $(printf '%s' "$line" | wc -m) + 1 ))
    "$TMUX_REAL" -L "$TO" send-keys -t o -l "$(printf '\033[<%s;%s;%s%s' "${3:-0}" "$x" "$y" "$2")"
}
tp_tap() { tp_at "$1" M && tp_at "$1" m; }
tp_tap_until() {              # <label> <socket> <pane> <pattern>
    local i POLLS=5
    for i in $(seq 1 20); do
        tp_tap "$1"
        until_cap "$2" "$3" "$4" && return 0
    done
    return 1
}
tp_cap() { "$TMUX_REAL" -L "$TO" capture-pane -p -t o; }
fs_sess() { "$TMUX_REAL" -L "$FI" show-options -t t -v status 2>/dev/null; }
fs_win()  { "$TMUX_REAL" -L "$FI" show-options -w -t t:0 -v pane-border-status 2>/dev/null; }
fv_up() {                     # [key]: a server with sessions t (4 windows) and u (2), a client on t
    fresh_server -L "$FV" -f /dev/null -- -d -s t -x 100 -y 30 -c "$FVD"
    "$TMUX_REAL" -L "$FV" new-window -d -t t: -c "$FVD" \; new-window -d -t t: -c "$FVD" \; \
        new-window -d -t t: -c "$FVD" \; new-session -d -s u -c "$FVD" \; \
        new-window -d -t u: -c "$FVD" \; set -g pane-border-status bottom \; \
        set -g @cockpit_statusbar off \; set -g display-time 0 \; \
        set -g 'status-format[0]' 'the status line' >/dev/null 2>&1
    [ -z "${1:-}" ] || "$TMUX_REAL" -L "$FV" set -g @cockpit_fullscreen_key "$1" >/dev/null 2>&1
    "$TMUX_REAL" -L "$FV" run-shell "$DIR/cockpit.tmux" >/dev/null 2>&1
    FVS=$("$TMUX_REAL" -L "$FV" display-message -p -t t: '#{session_id}')
    fresh_server -L "$FVO" -f /dev/null -- -d -s o -x 100 -y 32 -c "$FVD" \
        "TERM=xterm-256color exec $(tq "$TMUX_REAL") -L $FV attach -t t"
    until_out '?*' "$TMUX_REAL" -L "$FV" list-clients -F '#{client_name}'
}
fv_own() {                    # <session> -> each window's own pane-border-status, - for none
    local w v out=''
    for w in $("$TMUX_REAL" -L "$FV" list-windows -t "$1" -F '#{window_id}' 2>/dev/null); do
        v=$("$TMUX_REAL" -L "$FV" show-options -w -t "$w" -v pane-border-status 2>/dev/null)
        out+="${v:--} "
    done
    printf '%s' "${out% }"
}
fv_press() {                  # <window index> <key> <the session's status after>
    "$TMUX_REAL" -L "$FV" select-window -t "$FVS:$1" >/dev/null 2>&1
    "$TMUX_REAL" -L "$FVO" send-keys -t o C-b "$2"
    until_out "$3" "$TMUX_REAL" -L "$FV" show-options -t "$FVS" -v status
}
fv_last() {                   # -> the client's bottom line as drawn
    local l; l=$("$TMUX_REAL" -L "$FVO" capture-pane -p -t o 2>/dev/null | tail -1)
    printf '%s' "${l%"${l##*[! ]}"}"
}
fv_drawn() { until_out "$1" fv_last; fv_last; }   # <text> -> the bottom line, once it is <text>
akg() { "$TMUX_REAL" -L "$AK" list-keys -T prefix -F '#{key_note}' y 2>/dev/null; }
als_add() {
    rm -f "$alsd/out.up" "$alsd/out.int"
    HOME="$alsh" COCKPIT_CLAUDE="$alsd/zzclaude" TMUX="$SOCKDIR/$ALS,0,0" \
        "$COCKPIT_TUI_BIN" accounts add "$alsp" >/dev/null 2>&1
    until_file "$alsd/out.up" up
}
als_gone() { [ -e "$alsh/.claude-2" ] || echo gone; }
als_win() {
    local w
    w=$("$TMUX_REAL" -L "$ALS" list-windows -t t -F '#{window_index}' 2>/dev/null)
    [ -n "$w" ] && ! printf '%s\n' "$w" | grep -qx 1 && echo gone
}
als_late() {
    local said
    said=$(HOME="$alsh" COCKPIT_CLAUDE="$alsd/zzclaude" TMUX="$SOCKDIR/$ALS,0,0" ALSFAIL=$1 \
        COCKPIT_TMUX="$alsd/zztmux" "$COCKPIT_TUI_BIN" accounts add "$alsp" 2>&1 >/dev/null)
    printf '%s|%s' "$said" "$?"
}
als_ended() { [ "$(pid_start "$alsb")" = "$alss" ] || echo ended; }
als_cfg() {
    printf '{"oauthAccount":{"emailAddress":"alex@example.com","organizationUuid":"%s"}}\n' "$2" \
        > "$1"
}
als_both() { [ -d "$alsh/.claude-2" ] && [ -d "$alsh/.claude-3" ] && echo both; }
als_text() { "$TMUX_REAL" -L "$ALS" capture-pane -p -J -t t:1 2>/dev/null; }
als_skip() {
    local i c
    for i in $(seq 1 "$POLLS"); do
        c=$(als_text)
        case $c in
            *"Enter closes this window"*) return 0 ;;
            *"Enter to skip:"*)
                "$TMUX_REAL" -L "$ALS" send-keys -t t:1 Enter
                until_cap "$ALS" t:1 '*Enter closes this window*'
                return ;;
        esac
        sleep 0.1
    done
    return 1
}
als_offer() { until_cap "$ALS" t:1 '*Enter to skip:*'; }
als_paste() { until_cap "$ALS" t:1 "*Paste 2's setup-token, then press Enter:*"; }
als_said() {
    case $(als_text) in
        *"no setup-token kept; run cockpit-tui accounts token 2 later to keep one"*) echo said ;;
    esac
}
als_nofile() { [ -e "$alstf" ] || echo "no file"; }
als_bended() { [ -n "$alstt" ] && [ "$(pid_start "$alstb")" != "$alstt" ] && echo ended; }
echo "== accounts switch restarts a pane's claude under the next open account (#1725) =="
# `cockpit-tui accounts switch %N` respawns pane %N with claude under the first account of
# @cockpit_pool, in its order, that is open and is not the pane's own. Each pane is a fake claude
# in a folder holding a space, a quote and a #: one done on main, as its hooks would mark it, and
# one running a turn. The pool is main 2 3, and 2's 5h window is full: closed. The running pane is
# refused and keeps its process. The done pane then runs the stub claude, by full path through
# COCKPIT_CLAUDE, in the same pane, under .claude-3, in its folder, with no --resume, so a new
# session, and without the login variable tmux's environment holds. The stub then waits, so the
# pane stays to be counted. The done pane holds a session id, which the switch unsets in the call
# that restarts the pane (#1604). The stub's first act, as the new claude's first hook would, sets
# @panestate, and that write lands after the unsets and stays. Asked `auth status` before a restart
# (#2696), the stub says logged in.
if need_tmux "accounts switch"; then :; else
ASW="cockpit-asw-$$"; SOCKS="$SOCKS $ASW"
aswd=$(cd -P "$(mktmpd)" && pwd); aswh="$aswd/h"; aswf="$aswd/a b'c #d"
mkdir -p "$aswf" "$aswh/.claude" "$aswh/.claude-2" "$aswh/.claude-3"
(umask 077; mkdir -p "$aswd/state/tmux-cockpit/accounts")
printf '%s\n' '#!/bin/sh' '[ "$*" != "auth status" ] || exit 0' 'k=${ANTHROPIC_API_KEY-none}' \
    '"$ASWTMUX" set-option -p -t "$TMUX_PANE" @panestate running' \
    'printf "%s\n" "${ANTHROPIC_CONFIG_DIR-unset}" > "$ASWOUT.pcd"' \
    'printf "%s|%s|%s|%s\n" "$CLAUDE_CONFIG_DIR" "$(pwd -P)" "$*" "$k" > "$ASWOUT"' \
    'exec tail --pid="$ASWPID" -f "$SUITE_IDLE"' > "$aswd/zzclaude"
chmod +x "$aswd/zzclaude"
# #2838: auto mode's restart reads the pane's claude by its process name in /proc, which exec -a
# leaves as the command's own, so a pane auto mode restarts runs python3 through a link named
# claude, as the account mod blocks' panes do: its process is then named claude too. python3 runs
# as itself under any name, where a multicall coreutils (uutils, as Ubuntu 26.04 ships) refuses a
# link named claude to sleep or tail, and it reaps no child it did not start, so a sleep the pane's
# shell started before the exec stays a zombie once stopped. The pane no longer ends with the
# suite: end_block kills its server, as for the account mod block.
ln -s "$(command -v python3)" "$aswd/claude"
aswpane="exec -a claude $(tq "$aswd/claude") -c 'import time; time.sleep(14400)'"
printf '%s_100_%s_-_-\n' "$(( $(date +%s) / 60 * 60 ))" "$(( $(date +%s) + 3600 ))" \
    > "$aswd/state/tmux-cockpit/accounts/2"
# The folder reaches each pane's shell in the server's environment, never in its command string.
ASWF="$aswf" SUITE_IDLE="$SUITE_IDLE" fresh_server -L "$ASW" -f /dev/null -- -d -s t -x 120 \
    -y 30 -c "$aswd" "cd \"\$ASWF\" && $SUITE_PANE"
aswp=$("$TMUX_REAL" -L "$ASW" display -p -t t: '#{pane_id}' 2>/dev/null)
aswr=$("$TMUX_REAL" -L "$ASW" new-window -d -P -F '#{pane_id}' -t t: -c "$aswd" \
    "cd \"\$ASWF\" && $SUITE_PANE" 2>/dev/null)
# #2116: an agent's name is the plugin's format, which the board reads: the shared formats, the
# real file, without the bar.
"$TMUX_REAL" -L "$ASW" set -g @cockpit_statusbar off \; \
    source-file "$DIR/scripts/lib/statusbar.conf" >/dev/null 2>&1
# The agent list is `|claude|` here. cockpit.tmux sets a longer one, and this names the one
# command these panes run: with none the switch cannot tell whether a claude runs on 3, and says
# so (#2056).
"$TMUX_REAL" -L "$ASW" set -p -t "$aswp" @panestate done \; \
    set -p -t "$aswp" @cockpit_session 3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d \; \
    set -p -t "$aswp" @cockpit_claude_pid 7:7 \; set -p -t "$aswp" @cockpit_draft '0 7:7' \; \
    set -p -t "$aswr" @panestate running \; set -g @cockpit_pool "main 2 3" \; \
    set -g @cockpit_agents_glob '|claude|' \; \
    set-environment -g ASWOUT "$aswd/out" \; set-environment -g ASWPID "$$" \; \
    set-environment -g ASWTMUX "$TMUX_REAL" \; \
    set-environment -g ANTHROPIC_CONFIG_DIR "$aswd/profile" \; \
    set-environment -g ANTHROPIC_API_KEY not-a-token >/dev/null 2>&1
asw_run() {
    HOME="$aswh" XDG_STATE_HOME="$aswd/state" COCKPIT_CLAUDE="$aswd/zzclaude" \
        TMUX="$SOCKDIR/$ASW,0,0" "$COCKPIT_TUI_BIN" accounts switch "$1" 2>&1
}
aswpid=$("$TMUX_REAL" -L "$ASW" display -p -t "$aswr" '#{pane_pid}' 2>/dev/null)
aswwhy="cockpit-tui: accounts: $aswr is running a turn:"
is "accounts switch leaves a pane that is running a turn (#1725)" \
    "$aswwhy switch it once it is done" "$(asw_run "$aswr")"
is "the pane it left keeps its process (#1725)" \
    "$aswpid" "$("$TMUX_REAL" -L "$ASW" display -p -t "$aswr" '#{pane_pid}' 2>/dev/null)"
# #2606: an account whose settings.json sets apiKeyHelper takes no pane, as the helper's key would
# outrank its sign-in: a switch onto 3 refuses and the pane keeps its process, and accounts start 3
# opens no window. A settings.json that is no JSON, which could set it, refuses the switch too. The
# rows use a done pane of their own, and any pane a tree without the refusal restarts or opens here
# is taken back after them, so the rows below find the block as it was.
aswk=$("$TMUX_REAL" -L "$ASW" new-window -d -P -F '#{pane_id}' -t t: -c "$aswd" \
    "cd \"\$ASWF\" && $SUITE_PANE" 2>/dev/null)
"$TMUX_REAL" -L "$ASW" set -p -t "$aswk" @panestate done \; set -p -t "$aswk" @cockpit_claude_pid 7:7 \; \
    set -p -t "$aswk" @cockpit_draft '0 7:7' >/dev/null 2>&1
until_out claude "$TMUX_REAL" -L "$ASW" display-message -p -t "$aswk" '#{pane_current_command}' \
    >/dev/null
aswkpid=$("$TMUX_REAL" -L "$ASW" display -p -t "$aswk" '#{pane_pid}' 2>/dev/null)
aswset="$aswh/.claude-3/settings.json"
printf '%s\n' '{"apiKeyHelper":"/bin/false"}' > "$aswset"
aswhelp="$aswset sets apiKeyHelper, whose key outranks the account's sign-in"
is "a switch onto an account whose settings set apiKeyHelper refuses, and the pane stays (#2606)" \
    "cockpit-tui: accounts: $aswk was not restarted under 3: $aswhelp|$aswkpid" \
    "$(asw_run "$aswk")|$("$TMUX_REAL" -L "$ASW" display -p -t "$aswk" '#{pane_pid}' 2>/dev/null)"
asw_wins() { "$TMUX_REAL" -L "$ASW" list-windows -a -F x 2>/dev/null | wc -l; }
aswwin=$(asw_wins)
aswgot=$(HOME="$aswh" XDG_STATE_HOME="$aswd/state" COCKPIT_CLAUDE="$aswd/zzclaude" \
    TMUX="$SOCKDIR/$ASW,0,0" "$COCKPIT_TUI_BIN" accounts start 3 "$aswk" 2>&1)
is "accounts start onto an account whose settings set apiKeyHelper opens no window (#2606)" \
    "cockpit-tui: accounts: no window opened for 3: $aswhelp|$aswwin" "$aswgot|$(asw_wins)"
printf '%s\n' 'not json' > "$aswset"
aswrow="a switch onto an account whose settings.json is no JSON refuses, as it could set apiKeyHelper (#2606)"
aswgot=$(asw_run "$aswk")
case $aswgot in
    "cockpit-tui: accounts: $aswk was not restarted under 3: cannot tell whether $aswset sets apiKeyHelper: not JSON: "*)
        ok "$aswrow" ;;
    *) bad "$aswrow" "... cannot tell whether $aswset sets apiKeyHelper: not JSON: <why>" "$aswgot" ;;
esac
rm -f "$aswset"
# A drop-in of the managed settings that sets it refuses the switch too, read under
# COCKPIT_MANAGED_DIR, the test seam that stands for /etc/claude-code.
mkdir -p "$aswd/managed/managed-settings.d"
aswpart="$aswd/managed/managed-settings.d/50-auth.json"
printf '%s
' '{"apiKeyHelper":"/bin/false"}' > "$aswpart"
aswgot=$(HOME="$aswh" XDG_STATE_HOME="$aswd/state" COCKPIT_CLAUDE="$aswd/zzclaude" \
    COCKPIT_MANAGED_DIR="$aswd/managed" TMUX="$SOCKDIR/$ASW,0,0" "$COCKPIT_TUI_BIN" accounts switch "$aswk" 2>&1)
is "a switch under a managed drop-in that sets apiKeyHelper refuses, and the pane stays (#2606)" \
    "cockpit-tui: accounts: $aswk was not restarted under 3: $aswpart sets apiKeyHelper, whose key outranks the account's sign-in|$aswkpid" \
    "$aswgot|$("$TMUX_REAL" -L "$ASW" display -p -t "$aswk" '#{pane_pid}' 2>/dev/null)"
rm -rf "$aswd/managed"
# #2612: an anthropic-none that holds a file could hand claude an Anthropic profile, so a switch
# and a start refuse, with its reason, and the pane keeps its process.
aswnone="$aswd/state/tmux-cockpit/anthropic-none"
(umask 077; mkdir -p "$aswnone") && : > "$aswnone/planted"
aswfull="$aswnone is not empty, so an Anthropic profile could be read from it"
is "a switch whose anthropic-none holds a file refuses, and the pane stays (#2612)" \
    "cockpit-tui: accounts: $aswk was not restarted under 3: $aswfull|$aswkpid" \
    "$(asw_run "$aswk")|$("$TMUX_REAL" -L "$ASW" display -p -t "$aswk" '#{pane_pid}' 2>/dev/null)"
aswgot=$(HOME="$aswh" XDG_STATE_HOME="$aswd/state" COCKPIT_CLAUDE="$aswd/zzclaude" \
    TMUX="$SOCKDIR/$ASW,0,0" "$COCKPIT_TUI_BIN" accounts start 3 "$aswk" 2>&1)
is "accounts start whose anthropic-none holds a file opens no window (#2612)" \
    "cockpit-tui: accounts: no window opened for 3: $aswfull|$aswwin" "$aswgot|$(asw_wins)"
rm -f "$aswnone/planted"
# #2467: while tmux does not answer the read of the agent list, a pane the board's test takes for
# no agent's may run one the list would name, so its folder is not known: accounts start opens no
# window and says why. A COCKPIT_TMUX stand-in fails that one read. Before, the window opened in
# the pane's plain folder.
aswu=$("$TMUX_REAL" -L "$ASW" new-window -d -P -F '#{pane_id}' -t t: -c "$aswd" 'exec sleep 300' 2>/dev/null)
printf '#!/bin/sh\ncase "$*" in *@cockpit_agents_glob*) exit 1 ;; esac\nexec %s "$@"\n' \
    "$(tq "$TMUX_REAL")" > "$aswd/unread-tmux"
chmod +x "$aswd/unread-tmux"
aswwin=$(asw_wins)
aswgot=$(HOME="$aswh" XDG_STATE_HOME="$aswd/state" COCKPIT_CLAUDE="$aswd/zzclaude" \
    COCKPIT_TMUX="$aswd/unread-tmux" TMUX="$SOCKDIR/$ASW,0,0" "$COCKPIT_TUI_BIN" accounts start 3 "$aswu" 2>&1)
is "#2467: accounts start on a pane whose folder needs the unread agent list opens no window" \
    "cockpit-tui: accounts: no window opened for 3: tmux did not answer the read of the agent list, @cockpit_agents_glob|$aswwin" \
    "$aswgot|$(asw_wins)"
# The same when only the first read of the list goes unanswered: the pane's read and the check of
# the list are one pass, so the check takes that no answer and asks no more. A stand-in that
# answers from the second read on would give the folder to a check of its own.
printf '#!/bin/sh\ncase "$*" in *@cockpit_agents_glob*) [ -e %s ] || { : > %s; exit 1; } ;; esac\nexec %s "$@"\n' \
    "$(tq "$aswd/once")" "$(tq "$aswd/once")" "$(tq "$TMUX_REAL")" > "$aswd/once-tmux"
chmod +x "$aswd/once-tmux"
aswwin=$(asw_wins)
aswgot=$(HOME="$aswh" XDG_STATE_HOME="$aswd/state" COCKPIT_CLAUDE="$aswd/zzclaude" \
    COCKPIT_TMUX="$aswd/once-tmux" TMUX="$SOCKDIR/$ASW,0,0" "$COCKPIT_TUI_BIN" accounts start 3 "$aswu" 2>&1)
is "#2467: accounts start whose first read of the agent list goes unanswered opens no window" \
    "cockpit-tui: accounts: no window opened for 3: tmux did not answer the read of the agent list, @cockpit_agents_glob|$aswwin" \
    "$aswgot|$(asw_wins)"
# A read of the pane itself that tmux does not answer leaves its folder unknown too, as workdir
# says (exit 3), so accounts start opens no window. The stand-in fails the board's FIELDS read,
# the one that names #{pane_pid}.
printf '#!/bin/sh\ncase "$*" in *display-message*pane_pid*) exit 1 ;; esac\nexec %s "$@"\n' \
    "$(tq "$TMUX_REAL")" > "$aswd/norow-tmux"
chmod +x "$aswd/norow-tmux"
aswwin=$(asw_wins)
aswgot=$(HOME="$aswh" XDG_STATE_HOME="$aswd/state" COCKPIT_CLAUDE="$aswd/zzclaude" \
    COCKPIT_TMUX="$aswd/norow-tmux" TMUX="$SOCKDIR/$ASW,0,0" "$COCKPIT_TUI_BIN" accounts start 3 "$aswu" 2>&1)
is "#2467: accounts start whose read of the pane tmux did not answer opens no window" \
    "cockpit-tui: accounts: no window opened for 3: tmux did not answer the read of the pane|$aswwin" \
    "$aswgot|$(asw_wins)"
for aswx in $("$TMUX_REAL" -L "$ASW" list-panes -a -F '#{pane_id}' 2>/dev/null); do
    [ "$aswx" = "$aswp" ] || [ "$aswx" = "$aswr" ] ||
        "$TMUX_REAL" -L "$ASW" kill-pane -t "$aswx" >/dev/null 2>&1
done
rm -f "$aswd/out" "$aswd/out.pcd"
unset -f asw_wins
# #1817: the done pane's claude has not loaded the account mod, so the switch restarts it, and its
# last line says so.
is "a pane whose claude has not loaded the account mod restarts, and stderr says why (#1817)" \
    "cockpit: checking the login of 3 (up to 10 s)
cockpit-tui: accounts: $aswp restarts under 3, not through the account mod: its claude has not loaded the account mod" \
    "$(asw_run "$aswp")"
until_file "$aswd/out" '?*'
is "the switch runs a new claude under 3, in the pane's folder, with no login variable (#1725)" \
    "$aswh/.claude-3|$aswf||none" "$(cat "$aswd/out" 2>/dev/null)"
is "the switch's new claude reads Anthropic profiles from the empty anthropic-none, not tmux's folder (#2612)" \
    "$aswnone" "$(cat "$aswd/out.pcd" 2>&1)"
is "the switch forgot the ended claude's session id (#1604)" "" \
    "$("$TMUX_REAL" -L "$ASW" show -pqv -t "$aswp" @cockpit_session 2>/dev/null)"
is "the new claude's first hook write lands after the forget, and stays (#1604)" running \
    "$("$TMUX_REAL" -L "$ASW" show -pqv -t "$aswp" @panestate 2>/dev/null)"
is "the switched pane keeps its id, and no pane is added (#1725)" "$aswp $aswr" \
    "$("$TMUX_REAL" -L "$ASW" list-panes -a -F '#{pane_id}' 2>/dev/null | paste -sd' ')"
# #1604: auto mode shows its move on tmux's client as written. The pane runs a fake claude again,
# done and billed to 3 by its account mod over its login main (#1817), and 3's kept reading closes
# it. Its title holds a #[ that a message drawn without its # doubled reads as a style. The mod
# refused 3's token, so the move is a restart, and the line says why. A client attached through an
# outer server draws the status line, and display-time 0 holds the message there.
ASWO="cockpit-aswo-$$"; SOCKS="$SOCKS $ASWO"
printf '%s_100_%s_-_-\n' "$(( $(date +%s) / 60 * 60 ))" "$(( $(date +%s) + 3600 ))" \
    > "$aswd/state/tmux-cockpit/accounts/3"
"$TMUX_REAL" -L "$ASW" respawn-pane -k -t "$aswp" -c "$aswd" "cd \"\$ASWF\" && $aswpane" \; \
    set -p -t "$aswp" @panestate done \; set -p -t "$aswp" @cockpit_bill 3 \; \
    set -p -t "$aswp" @cockpit_bill_mod loaded \; \
    set -p -t "$aswp" @cockpit_bill_said 'refused 3 it was answered 401' \; \
    set -p -t "$aswp" @cockpit_title 'a#[reverse]b' \; set -g @cockpit_switch auto \; \
    set -p -t "$aswp" @cockpit_claude_pid 7:7 \; set -p -t "$aswp" @cockpit_draft '0 7:7' \; \
    set -g display-time 0 >/dev/null 2>&1
until_out claude "$TMUX_REAL" -L "$ASW" display-message -p -t "$aswp" '#{pane_current_command}' \
    >/dev/null
( cd "$aswd" && exec env -u TMUX -u TMUX_PANE -u TMUX_COCKPIT_DIR "$TMUX_REAL" -L "$ASWO" \
    -f /dev/null new-session -d -s o -x 160 -y 12 -c "$aswd" \
    "TERM=xterm-256color exec $(tq "$TMUX_REAL") -L $ASW attach -t t" ) >/dev/null 2>&1
until_out '?*' "$TMUX_REAL" -L "$ASW" list-clients -F '#{client_name}'
HOME="$aswh" XDG_STATE_HOME="$aswd/state" COCKPIT_CLAUDE="$aswd/zzclaude" COCKPIT_LOG="$aswd/log" \
    TMUX="$SOCKDIR/$ASW,0,0" "$COCKPIT_TUI_BIN" accounts auto "$aswp" >/dev/null 2>&1
aswm="a#[reverse]b moved from 3 to main: 3 closed"
until_cap "$ASWO" o "*moved from 3 to main: 3 closed*"
aswcap=$("$TMUX_REAL" -L "$ASWO" capture-pane -p -t o 2>/dev/null)
aswrow="auto mode shows its move on the client as written, a #[ in the label too (#1604)"
case "$aswcap" in
    *"$aswm"*) ok "$aswrow" ;;
    *) bad "$aswrow" \
            "$aswm" "$(printf '%s\n' "$aswcap" | grep -F 'moved from' | tail -n 1)|$(tail -n 1 \
            "$aswd/log" 2>/dev/null)" ;;
esac
aswrow="auto mode's restart after a refused token says why on the client (#1817)"
aswm=", restarted: the account mod refused 3's token: it was answered 401"
case "$aswcap" in
    *"moved from 3 to main: 3 closed "*"$aswm"*) ok "$aswrow" ;;
    *) bad "$aswrow" "... 3 closed <d>$aswm" \
            "$(printf '%s\n' "$aswcap" | grep -F 'moved from' | tail -n 1)" ;;
esac
# #2673: auto mode restarts a pane only while its draft mark, which the account mod writes, reads
# 0 for the claude the pane runs, its @cockpit_claude_pid 7:7, and its turn is over, all read in the
# restart's own tmux call. The pane is the done claude on 3 as above, its mark 1 (a prompt being
# typed), unset (a claude without the mod's mark), 0 for another claude (one the pane no longer
# runs), or 0 with a tmux on COCKPIT_TMUX that writes ASW_FO as ASW_FV right before the call that
# would restart it: a mark of 1, as a key pressed after a check made before that call, or a
# @panestate running, as a prompt sent then. Each pane keeps its process, and the log's last line
# says why.
cat > "$aswd/flip-tmux" <<ASWEOF
#!/bin/sh
[ "\$1 \$2" != "-u if-shell" ] || $(tq "$TMUX_REAL") -L $(tq "$ASW") set -p -t $(tq "$aswp") "\$ASW_FO" "\$ASW_FV"
exec $(tq "$TMUX_REAL") "\$@"
ASWEOF
chmod +x "$aswd/flip-tmux"
# <mark|->: the pane done on 3 with that mark, or none for -, its claude 7:7,
# running ASW_CMD when set, else aswpane
asw_mark() {
    "$TMUX_REAL" -L "$ASW" respawn-pane -k -t "$aswp" -c "$aswd" "cd \"\$ASWF\" || exit; ${ASW_CMD:-$aswpane}" \; \
        set -p -t "$aswp" @panestate done \; set -p -t "$aswp" @cockpit_bill 3 \; \
        set -p -t "$aswp" @cockpit_claude_pid 7:7 \; \
        set -p -t "$aswp" @cockpit_bill_mod loaded \; \
        set -p -t "$aswp" @cockpit_bill_said 'refused 3 it was answered 401' >/dev/null 2>&1
    if [ "$1" = - ]; then "$TMUX_REAL" -L "$ASW" set -pu -t "$aswp" @cockpit_draft >/dev/null 2>&1
    else "$TMUX_REAL" -L "$ASW" set -p -t "$aswp" @cockpit_draft "$1" >/dev/null 2>&1; fi
    until_out claude "$TMUX_REAL" -L "$ASW" display-message -p -t "$aswp" '#{pane_current_command}' \
        >/dev/null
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
    "$(asw_draft '1 7:7')"
is "#2673: auto mode restarts no pane with no draft mark, and logs that nobody can tell" \
    "kept|$aswleft its claude has no draft mark from the account mod, so nobody can tell whether it holds unsent or queued text$aswrule" \
    "$(asw_draft -)"
is "#2673: a draft mark that turns 1 before the restart's own tmux call leaves the pane" \
    "kept|$aswleft it holds unsent or queued text$aswrule" \
    "$(asw_draft '0 7:7' @cockpit_draft '1 7:7')"
is "#2673: auto mode restarts no pane whose 0 names another claude, one the pane no longer runs" \
    "kept|$aswleft its draft mark is from another claude than the one it runs, so nobody can tell whether it holds unsent or queued text$aswrule" \
    "$(asw_draft '0 7:8')"
is "#2673: a turn that starts before the restart's own tmux call leaves the pane" \
    "kept|$aswleft its turn started when tmux was to restart it$aswrule" \
    "$(asw_draft '0 7:7' @panestate running)"
# #2838: after a turn that ended in an error, auto mode restarts no pane whose claude still runs a
# background command, read in the real /proc: the pane's shell starts one sleep in the pane's
# session, as an MCP server or a helper is, and one in a session of its own, as Claude Code's
# backgrounded shell is, writes that one's pid to bgpid and becomes the claude, whose children both
# stay. The pane is then set to error, and its @cockpit_claude_pid and its draft mark's 0 name that
# claude by its pid and start time, as the hooks and the mod write them. Then the second child is
# stopped, which this test started and checks first (a sleep, its own session's leader, the
# claude's child), and auto mode restarts the pane. Each sleep ends after 300 s on its own whatever
# happens here. The claude reaps no child, so the stopped one stays a zombie under it, which runs
# nothing.
aswbgrule="; auto mode restarts no pane whose claude may still run a background command, and m restarts it by hand"
rm -f "$aswd/bgpid"
ASW_CMD="sleep 300 & setsid sleep 300 & printf '%s\n' \$! > $(tq "$aswd/bgpid"); $aswpane" asw_mark '0 7:7'
until_out '[0-9]*' cat "$aswd/bgpid" >/dev/null
aswbg=$(cat "$aswd/bgpid" 2>/dev/null)
aswbgp=$("$TMUX_REAL" -L "$ASW" display -p -t "$aswp" '#{pane_pid}' 2>/dev/null)
# the claude as @cockpit_claude_pid names it: its pid and its stat's start time, field 22
aswbgm=$aswbgp:$(sed 's/.*) //' "/proc/$aswbgp/stat" 2>/dev/null | cut -d' ' -f20)
"$TMUX_REAL" -L "$ASW" set -p -t "$aswp" @panestate error \; set -p -t "$aswp" @cockpit_claude_pid "$aswbgm" \; \
    set -p -t "$aswp" @cockpit_draft "0 $aswbgm" >/dev/null 2>&1
# the state of aswbg while it is still that sleep, the claude's child leading its own session, else gone
asw_bgstate() {
    local s
    s=$(cat "/proc/$aswbg/stat" 2>/dev/null) && [ "$(cat "/proc/$aswbg/comm" 2>/dev/null)" = sleep ] ||
        { echo gone; return; }
    # shellcheck disable=SC2086  # the stat's fields after the comm, one word each
    set -- ${s##*) }
    if [ "$2" = "$aswbgp" ] && [ "$4" = "$aswbg" ]; then echo "$1"; else echo gone; fi
}
# the pane's shell has become the claude, and the sleep has run setsid and is its child in a
# session of its own, before auto mode reads them
until_out claude cat "/proc/$aswbgp/comm" >/dev/null
until_out '[SD]' asw_bgstate >/dev/null
is "#2838: auto mode restarts no pane whose claude still runs a background command, and logs why" \
    "kept|$aswleft a background command it started is still running (1), and a restart would lose track of it$aswbgrule" \
    "$(asw_auto)"
case $aswbg in
    '' | *[!0-9]*) ;;
    *) case $(asw_bgstate) in [RSD]) kill "$aswbg" 2>/dev/null ;; esac ;;
esac
until_out '[Zg]*' asw_bgstate >/dev/null
aswgot=$(asw_auto)
aswrow="#2838: once that background command has ended, auto mode restarts the pane"
case $aswgot in
    "restarted|accounts auto $aswp: "*" moved from 3 to main: 3 closed "*", restarted: "*) ok "$aswrow" ;;
    *) bad "$aswrow" "restarted|accounts auto $aswp: ... moved from 3 to main: 3 closed ..., restarted: ..." \
            "$aswgot" ;;
esac
unset -f asw_bgstate
unset aswbg aswbgp aswbgm aswgot aswbgrule
# #2673: the pane's spent mark: <end> for an end past now in digits, then its claude
asw_spent() {
    local v e
    v=$("$TMUX_REAL" -L "$ASW" show-options -pqv -t "$aswp" @cockpit_spent 2>/dev/null)
    e=${v%% *}
    case $e in
        '' | *[!0-9]*) printf '%s' "$v" ;;
        *) if [ "$e" -gt "$(date +%s)" ]; then printf '<end> %s' "${v#* }"; else printf 'past: %s' "$v"; fi ;;
    esac
}
is "#2673: auto mode leaves its spent mark on the pane its draft gate left" \
    "<end> 7:7" "$(asw_draft '1 7:7' >/dev/null; asw_spent)"
# the pane's bill, 3, changes after auto mode read it, as a move through the account mod, or a
# hand-set value that would end the test's compare if tmux read it as format: the mark auto mode
# wrote just before goes, and none is written
is "#2673: auto mode writes no spent mark once the pane's bill changed after it decided, and drops the old one" \
    "" "$(asw_draft '1 7:7' @cockpit_bill 2 >/dev/null; asw_spent)"
is "#2673: a bill set by hand to 3,3 is compared as text, so auto mode writes no spent mark" \
    "7:7|" "$(asw_draft '1 7:7' >/dev/null; asw_spent | cut -d' ' -f2)|$(asw_draft '1 7:7' @cockpit_bill 3,3 >/dev/null; asw_spent)"
is "#2673: once the text is sent, auto mode restarts the pane on another account and drops the mark" \
    "restarted||" "$(asw_draft '1 7:7' >/dev/null; asw_draft '0 7:7' | cut -d'|' -f1)||$(asw_spent)"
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
aswlogin="cockpit: checking the login of main (up to 10 s)|cockpit-tui: accounts: $aswp"
aswsid=3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5e
aswcut="$aswh/.claude/projects/-w/s1.jsonl"
mkdir -p "${aswcut%/*}"
printf '%s\n' '{"type":"user","message":{"role":"user","content":"go"}}' \
    '{"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}' \
    > "$aswcut"
is "#2673: a hand switch restarts no pane whose draft mark reads 1 and says how to restart it anyway" \
    "kept|rc=1|cockpit-tui: accounts: $aswp was not restarted: it holds unsent or queued text, and a restart loses any such text: pass --yes=text to restart it anyway" \
    "$(asw_hand '1 7:7')"
is "#2673: a hand switch with --yes restarts a pane whose draft mark reads 1" \
    "restarted|rc=0|$aswlogin restarts under main, not through the account mod: the account mod refused 3's token: it was answered 401" \
    "$(asw_hand '1 7:7' '' '' --yes)"
is "#2673: and the restart forgets the pane's spent mark with its claude" \
    "restarted|" "$("$TMUX_REAL" -L "$ASW" set -p -t "$aswp" @cockpit_spent "4102444800 7:7" >/dev/null 2>&1
        asw_hand '1 7:7' '' '' --yes | cut -d'|' -f1)|$(asw_spent)"
is "#2673: a draft mark that turns 1 before a hand restart's own tmux call leaves the pane" \
    "kept|rc=1|$aswlogin was not restarted under main: it holds unsent or queued text: pass --yes=text to restart it anyway" \
    "$(asw_hand '0 7:7' @cockpit_draft '1 7:7')"
# #2673: a yes to the background command holds the restart to the @panestate the switch read, not
# to done or error: a claude with no state from its hooks and one whose turn Esc cut each restart
aswbg="restarted|rc=0|$aswlogin restarts under main, not through the account mod: the account mod refused 3's token: it was answered 401"
is "#2673: a hand switch with --yes=background restarts a claude with no state from its hooks" \
    "$aswbg" "$(asw_hand '0 7:7' '' '' --yes=background -)"
is "#2673: a hand switch with --yes=background restarts a claude whose turn Esc cut" \
    "$aswbg" "$(asw_hand '0 7:7' '' '' --yes=background cut)"
# a state that changes right before the respawn's own call, as a prompt sent then, leaves the pane
is "#2673: a hand switch with --yes=background leaves a claude whose state changed before the restart's call" \
    "kept|rc=1|$aswlogin was not restarted under main: its turn started when tmux was to restart it: switch it once it is done" \
    "$(asw_hand '0 7:7' @panestate running --yes=background -)"
end_block "$aswd" -L "$ASWO" -L "$ASW"
unset -f asw_run asw_draft asw_mark asw_kept asw_hand asw_spent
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
"$TMUX_REAL" -L "$AMS" set -p -t "$amsp" @cockpit_spent "4102444800 $(ams_proc)" >/dev/null 2>&1
amso=$(ams_run "$amsp")
is "accounts switch on a pane with the account mod keeps its claude's process (#1817)" \
    "$amspid" "$(ams_pid)"
is "it writes the next open account and its token file into the pane's bill options (#1817)" \
    "2|$amsd/cfg/tmux-cockpit/tokens/2|$amsm||cockpit-tui: accounts: $amsp is billed to 2 through the account mod" \
    "$(ams_bill)|$amso"
is "#2673: and it drops the pane's spent mark, as m switches it" \
    "" "$("$TMUX_REAL" -L "$AMS" show-options -pqv -t "$amsp" @cockpit_spent 2>/dev/null)"
"$TMUX_REAL" -L "$AMS" set -p -t "$amsp" @cockpit_bill_said 'on 2' \; \
    set -p -t "$amsp" @cockpit_spent "4102444800 $(ams_proc)" >/dev/null 2>&1
amso=$(ams_run "$amsp")
is "a switch onto the pane's own login account clears the bill and restarts nothing (#1817)" \
    "$amspid|||$amsm||cockpit-tui: accounts: $amsp is billed to its login account main again" \
    "$(ams_pid)|$(ams_bill)|$amso"
is "#2673: and so does the spent mark" \
    "" "$("$TMUX_REAL" -L "$AMS" show-options -pqv -t "$amsp" @cockpit_spent 2>/dev/null)"
is "a switch through the account mod asks no folder's login, though claude would say it is out (#2696)" \
    "" "$(cat "$amsd/auth" 2>/dev/null)"
# #2671: a claude with no state from its hooks, as after Esc, moves through the account mod with
# no --yes, as the mod ends nothing. #2673: so does one whose draft mark reads 1.
"$TMUX_REAL" -L "$AMS" set -pu -t "$amsp" @panestate \; \
    set -p -t "$amsp" @cockpit_draft "1 $(ams_proc)" >/dev/null 2>&1
amso=$(ams_run "$amsp")
is "a claude with no state from its hooks moves through the account mod with no --yes (#2671)" \
    "$amspid|2|cockpit-tui: accounts: $amsp is billed to 2 through the account mod" \
    "$(ams_pid)|$(ams_bill | cut -d'|' -f1)|$amso"
# #2671: the real board asks before a restart from the switch's own first pick. The pane, on its
# login main again with no state from its hooks, would go on to 2: with 2's setup-token file in
# place the mod moves it, so m asks nothing and the board exits with switch %N; with the file moved
# away the pick is a restart, so m shows the owner's question. The file comes back after.
"$TMUX_REAL" -L "$AMS" set -pu -t "$amsp" @cockpit_bill \; set -pu -t "$amsp" @cockpit_bill_file \; \
    set -pu -t "$amsp" @cockpit_bill_said >/dev/null 2>&1
ams_board() {                 # <action-dir> -> amsbw, a board on the pane
    amsbw=$("$TMUX_REAL" -L "$AMS" new-window -d -P -F '#{pane_id}' -t t: \
        "env HOME=$(tq "$amsh") XDG_STATE_HOME=$(tq "$amsd/state") XDG_CONFIG_HOME=$(tq "$amsd/cfg") \
COCKPIT_READONLY=1 COCKPIT_ACTION=$(tq "$1/act") $(tq "$COCKPIT_TUI_BIN") board --select $amsp" 2>/dev/null)
    until_cap "$AMS" "$amsbw" '*board · 1 agent*'
}
ams_board_gone() {
    local i
    for i in $(seq 1 "$POLLS"); do
        "$TMUX_REAL" -L "$AMS" list-panes -a -F '#{pane_id}' 2>/dev/null | grep -qx "$amsbw" || return 0
        sleep 0.1
    done
    return 1
}
# #2673: the board shows the spent notice for a mark that names the pane's claude, which tmux
# tests in the board's own read, and nothing for another claude's mark
ams_spent() {                 # <mark> -> the board's screen on the pane, or no board
    local d
    "$TMUX_REAL" -L "$AMS" set -p -t "$amsp" @cockpit_spent "$1" >/dev/null 2>&1
    d=$(mktmpd)
    if ams_board "$d"; then
        "$TMUX_REAL" -L "$AMS" capture-pane -p -J -t "$amsbw" 2>/dev/null
    else
        echo "no board"
    fi
    "$TMUX_REAL" -L "$AMS" kill-pane -t "$amsbw" >/dev/null 2>&1
}
amssn=$(ams_spent "4102444800 $(ams_proc)")
case "$amssn" in
    *spent*) ok "#2673: the board says spent on a pane whose spent mark names its claude" ;;
    *) bad "#2673: the board says spent on a pane whose spent mark names its claude" "spent" "$amssn" ;;
esac
amssn=$(ams_spent "4102444800 1:1")
"$TMUX_REAL" -L "$AMS" set -pu -t "$amsp" @cockpit_spent >/dev/null 2>&1
case "$amssn" in
    *"no board"* | *spent*) bad "#2673: and nothing for another claude's mark" "a board with no spent" "$amssn" ;;
    *) ok "#2673: and nothing for another claude's mark" ;;
esac
amsa=$(mktmpd)
ams_board "$amsa" || bad "the board opens on the pane" "board · 1 agent" "$("$TMUX_REAL" -L "$AMS" capture-pane -p -t "$amsbw" 2>/dev/null)"
"$TMUX_REAL" -L "$AMS" send-keys -t "$amsbw" m
ams_board_gone || "$TMUX_REAL" -L "$AMS" kill-pane -t "$amsbw" >/dev/null 2>&1
is "m on a claude with no state that the mod would move asks nothing and writes switch %N (#2671)" \
    "switch $amsp" "$(cat "$amsa/act" 2>/dev/null)"
mv "$amstok" "$amstok.away"
# #2673: the pick is a restart, and its draft mark still reads 1, so the question names both
amsb=$(mktmpd)
ams_board "$amsb" || bad "the board opens on the pane" "board · 1 agent" "$("$TMUX_REAL" -L "$AMS" capture-pane -p -t "$amsbw" 2>/dev/null)"
"$TMUX_REAL" -L "$AMS" send-keys -t "$amsbw" m
if until_cap "$AMS" "$amsbw" '*Unsent or queued text may be lost, and Claude would lose*'; then
    ok "#2673: m on a restart whose draft mark reads 1 names the unsent or queued text and the background command"
else
    bad "#2673: m on a restart whose draft mark reads 1 names the unsent or queued text and the background command" \
        "Unsent or queued text may be lost, and Claude would lose" \
        "$("$TMUX_REAL" -L "$AMS" capture-pane -p -J -t "$amsbw" 2>/dev/null)"
fi
# y writes the switch and, as .yes, what the question covers (#2673), 0600 as .expect is
"$TMUX_REAL" -L "$AMS" send-keys -t "$amsbw" y
ams_board_gone || "$TMUX_REAL" -L "$AMS" kill-pane -t "$amsbw" >/dev/null 2>&1
is "#2673: y on that question writes the switch and .yes text background, 0600" \
    "switch $amsp|text background|600" \
    "$(cat "$amsb/act" 2>/dev/null)|$(cat "$amsb/act.yes" 2>/dev/null)|$(stat -c %a "$amsb/act.yes" 2>/dev/null)"
"$TMUX_REAL" -L "$AMS" set -p -t "$amsp" @cockpit_draft "0 $(ams_proc)" >/dev/null 2>&1
amsb=$(mktmpd)
ams_board "$amsb" || bad "the board opens on the pane" "board · 1 agent" "$("$TMUX_REAL" -L "$AMS" capture-pane -p -t "$amsbw" 2>/dev/null)"
"$TMUX_REAL" -L "$AMS" send-keys -t "$amsbw" m
if until_cap "$AMS" "$amsbw" '*A background command may still be running*'; then
    ok "m on the same claude, 2's token file moved away, shows the owner's question (#2671)"
else
    bad "m on the same claude, 2's token file moved away, shows the owner's question (#2671)" \
        "A background command may still be running" \
        "$("$TMUX_REAL" -L "$AMS" capture-pane -p -J -t "$amsbw" 2>/dev/null)"
fi
"$TMUX_REAL" -L "$AMS" send-keys -t "$amsbw" y
ams_board_gone || "$TMUX_REAL" -L "$AMS" kill-pane -t "$amsbw" >/dev/null 2>&1
is "#2673: y on the owner's question writes .yes background alone" "switch $amsp|background" \
    "$(cat "$amsb/act" 2>/dev/null)|$(cat "$amsb/act.yes" 2>/dev/null)"
# #2671: a yes whose .yes cannot be written, as one is there already, sends nothing: the board
# says so on its stderr and exits 1 before the action line
amsb=$(mktmpd)
: > "$amsb/act.yes"
ams_board "$amsb" || bad "the board opens on the pane" "board · 1 agent" "$("$TMUX_REAL" -L "$AMS" capture-pane -p -t "$amsbw" 2>/dev/null)"
"$TMUX_REAL" -L "$AMS" send-keys -t "$amsbw" m
until_cap "$AMS" "$amsbw" '*A background command may still be running*' ||
    bad "m asks again" "A background command may still be running" "$("$TMUX_REAL" -L "$AMS" capture-pane -p -J -t "$amsbw" 2>/dev/null)"
"$TMUX_REAL" -L "$AMS" send-keys -t "$amsbw" y
ams_board_gone || "$TMUX_REAL" -L "$AMS" kill-pane -t "$amsbw" >/dev/null 2>&1
is "a yes whose .yes cannot be written sends nothing (#2671)" "" "$(cat "$amsb/act" 2>/dev/null)"
mv "$amstok.away" "$amstok"
rm -f "$amsd/auth.out"
"$TMUX_REAL" -L "$AMS" respawn-pane -k -t "$amsp" -c "$amsd" "$AMSPANE" \; \
    set -p -t "$amsp" @cockpit_bill 2 \; set -p -t "$amsp" @cockpit_bill_file "$amsd/cfg/t" \; \
    set -p -t "$amsp" @cockpit_bill_said 'refused 2 it was answered 401' >/dev/null 2>&1
ams_done loaded
until_out claude "$TMUX_REAL" -L "$AMS" display-message -p -t "$amsp" '#{pane_current_command}' \
    >/dev/null
is "a pane whose mod refused the token restarts under the next open account, and stderr names the refusal (#1817)" \
    "cockpit: checking the login of main (up to 10 s)
cockpit-tui: accounts: $amsp restarts under main, not through the account mod: the account mod refused 2's token: it was answered 401" \
    "$(ams_run "$amsp")"
is "the restart forgets the bill, its file, the mod's mark and what the mod said (#1817)" \
    "|||" "$(ams_bill)"
"$TMUX_REAL" -L "$AMS" respawn-pane -k -t "$amsp" -c "$amsd" "$AMSPANE" >/dev/null 2>&1
until_out claude "$TMUX_REAL" -L "$AMS" display-message -p -t "$amsp" '#{pane_current_command}' \
    >/dev/null
# With no token file for 2 the mod would refuse the bill at the next prompt, and lose it: the
# switch restarts and names the file.
mv "$amstok" "$amstok.off"
ams_done loaded
is "a pane whose next account has no token file restarts, and stderr names the file (#1817)" \
    "cockpit: checking the login of 2 (up to 10 s)
cockpit-tui: accounts: $amsp restarts under 2, not through the account mod: 2's setup-token file at $amstok is refused: the file is missing or not reachable;|||" \
    "$(ams_run "$amsp");$(ams_bill)"
mv "$amstok.off" "$amstok"
# A token file accounts kept refuses restarts the same way, in the mod's words (#2334).
"$TMUX_REAL" -L "$AMS" respawn-pane -k -t "$amsp" -c "$amsd" "$AMSPANE" >/dev/null 2>&1
until_out claude "$TMUX_REAL" -L "$AMS" display-message -p -t "$amsp" '#{pane_current_command}' \
    >/dev/null
chmod 644 "$amstok"
ams_done loaded
is "a pane whose next account's token file is not mode 600 restarts, and stderr says why in the mod's words (#2334)" \
    "cockpit: checking the login of 2 (up to 10 s)
cockpit-tui: accounts: $amsp restarts under 2, not through the account mod: 2's setup-token file at $amstok is refused: file mode 644, not 600;|||" \
    "$(ams_run "$amsp");$(ams_bill)"
chmod 600 "$amstok"
"$TMUX_REAL" -L "$AMS" respawn-pane -k -t "$amsp" -c "$amsd" "$AMSPANE" >/dev/null 2>&1
until_out claude "$TMUX_REAL" -L "$AMS" display-message -p -t "$amsp" '#{pane_current_command}' \
    >/dev/null
: > "$amstok"
ams_done loaded
is "a pane whose next account's token file is empty restarts, and stderr says so (#2334)" \
    "cockpit: checking the login of 2 (up to 10 s)
cockpit-tui: accounts: $amsp restarts under 2, not through the account mod: 2's setup-token file at $amstok is refused: the file is empty;|||" \
    "$(ams_run "$amsp");$(ams_bill)"
printf 'sk-ant-oat01-fake\n' > "$amstok"
# The rows after it start with no bill, whatever this switch wrote.
"$TMUX_REAL" -L "$AMS" respawn-pane -k -t "$amsp" -c "$amsd" "$AMSPANE" \; \
    set -pqu -t "$amsp" @cockpit_bill \; set -pqu -t "$amsp" @cockpit_bill_file \; \
    set -pqu -t "$amsp" @cockpit_bill_said >/dev/null 2>&1
until_out claude "$TMUX_REAL" -L "$AMS" display-message -p -t "$amsp" '#{pane_current_command}' \
    >/dev/null
amspid=$(ams_pid)
# A switch moves nothing, and says why, when tmux does not answer the read of the mod's marks or
# answers it with no separator, and when tmux does not take the bill or its drop. A shim in front
# of tmux, as COCKPIT_TMUX, refuses those calls alone, or under late runs the bill's call and then
# holds its answer 3 s, past the 2 s the board waits (#2695).
printf '%s\n' '#!/bin/sh' 'case "${AMSFAIL-}:$*" in' \
    '    marks:*@cockpit_bill_mod*) exit 1 ;;' '    nous:*@cockpit_bill_mod*) echo loaded; exit 0 ;;' \
    '    bill:*set-option*@cockpit_bill*) exit 1 ;;' \
    "    late:*set-option*@cockpit_bill*) '$TMUX_REAL' \"\$@\"; sleep 3; exit 0 ;;" 'esac' "exec '$TMUX_REAL' \"\$@\"" \
    > "$amsd/zztmux"
chmod +x "$amsd/zztmux"
ams_fail() { AMSFAIL=$1 COCKPIT_TMUX="$amsd/zztmux" ams_run "$amsp"; }
ams_done loaded
amsno="cockpit-tui: accounts: tmux did not say whether $amsp's claude has the account mod"
is "a switch that tmux does not tell whether the mod is loaded moves nothing, and says so (#1817)" \
    "$amspid|$amsno;$amsno|||$amsm|" "$(ams_pid)|$(ams_fail marks);$(ams_fail nous)|$(ams_bill)"
amso="$(ams_fail bill);$(ams_bill)"
"$TMUX_REAL" -L "$AMS" set -p -t "$amsp" @cockpit_bill 2 \; \
    set -p -t "$amsp" @cockpit_bill_file "$amsd/cfg/t" \; \
    set -p -t "$amsp" @cockpit_bill_said 'on 2' >/dev/null 2>&1
amso="$amso;$(ams_fail bill);$(ams_bill)"
is "a switch whose bill or its drop tmux does not take moves nothing, and says so (#1817)" \
    "cockpit-tui: accounts: tmux did not bill $amsp to 2;||$amsm|;cockpit-tui: accounts: tmux did not bill $amsp to main;2|$amsd/cfg/t|$amsm|on 2" \
    "$amso"
# #2695: a bill or a drop that tmux makes but does not answer in 2 s says that it may still land,
# not that tmux did not bill the pane, and the bill, then its drop, is there.
"$TMUX_REAL" -L "$AMS" set -pqu -t "$amsp" @cockpit_bill \; set -pqu -t "$amsp" @cockpit_bill_file \; \
    set -pqu -t "$amsp" @cockpit_bill_said >/dev/null 2>&1
ams_done loaded
amslate="cockpit-tui: accounts: tmux did not answer set-option in 2 s; it may still do it"
amso="$(ams_fail late);$(ams_bill)"
"$TMUX_REAL" -L "$AMS" set -p -t "$amsp" @cockpit_bill_said 'on 2' >/dev/null 2>&1
amso="$amso;$(ams_fail late);$(ams_bill)"
is "a switch whose bill or its drop tmux does not answer says it may still land, and it lands (#2695)" \
    "$amslate;2|$amsd/cfg/tmux-cockpit/tokens/2|$amsm|;$amslate;||$amsm|" "$amso"
# #2695: m pressed again after a switch tmux answered late moves the pane once. The board sends
# the account its tile showed as --seen. The first switch billed the pane to 2 though tmux answered
# late, so the second, sent with main as the person saw it, is left alone. A pool of two: a second
# move would take the pane back to main.
"$TMUX_REAL" -L "$AMS" set -g @cockpit_pool "main 2" \; set -pqu -t "$amsp" @cockpit_bill \; \
    set -pqu -t "$amsp" @cockpit_bill_file \; set -pqu -t "$amsp" @cockpit_bill_said >/dev/null 2>&1
ams_done loaded
amso="$(AMSFAIL=late COCKPIT_TMUX="$amsd/zztmux" ams_run "$amsp" --seen main);$(ams_bill)"
amso="$amso;$(ams_run "$amsp" --seen main);$(ams_bill)"
is "m pressed again after a switch tmux answered late moves the pane once (#2695)" \
    "$amslate;2|$amsd/cfg/tmux-cockpit/tokens/2|$amsm|;cockpit-tui: accounts: $amsp is on 2, not main as when you pressed it: nothing changed;2|$amsd/cfg/tmux-cockpit/tokens/2|$amsm|" \
    "$amso"
# The same through cockpit-board, as a person presses m: a stand-in board that exits with switch
# on the pane and main, the account its tile showed, as .expect, and the real accounts switch.
# Two presses from that one screen, the first answered late, move the pane once. ams_m prints the
# notes the board came back with.
cat > "$amsd/brd" <<AMSB
#!/bin/sh
case "\$1" in
    --version | accounts) exec "$COCKPIT_TUI_BIN" "\$@" ;;
    label) printf 'lbl\n'; exit 0 ;;
esac
[ "\${5:-}" = "" ] || cat "\$5" >> "$amsd/notes"
[ ! -e "$amsd/once" ] || exit 0
: > "$amsd/once"
printf 'switch %s\n' "$amsp" > "\$COCKPIT_ACTION"
printf 'main\n' > "\$COCKPIT_ACTION.expect"
AMSB
chmod +x "$amsd/brd"
ams_m() {                     # [VAR=value...]: one m press on the pane, through cockpit-board
    rm -f "$amsd/once"; : > "$amsd/notes"
    env HOME="$amsh" XDG_STATE_HOME="$amsd/state" XDG_CONFIG_HOME="$amsd/cfg" \
        COCKPIT_CLAUDE="$amsd/zzclaude" TMUX="$SOCKDIR/$AMS,0,0" COCKPIT_TUI_BIN="$amsd/brd" "$@" \
        "$DIR/scripts/cockpit-board" < /dev/null > /dev/null 2>&1
    paste -sd'|' "$amsd/notes"
}
"$TMUX_REAL" -L "$AMS" set -pqu -t "$amsp" @cockpit_bill \; set -pqu -t "$amsp" @cockpit_bill_file \; \
    set -pqu -t "$amsp" @cockpit_bill_said >/dev/null 2>&1
ams_done loaded
amso="$(ams_m AMSFAIL=late COCKPIT_TMUX="$amsd/zztmux");$(ams_bill)"
amso="$amso;$(ams_m);$(ams_bill)"
is "two m presses from one screen, the first answered late, move the pane once (#2695)" \
    "✕ cockpit: tmux did not answer set-option in 2 s; it may still do it;2|$amsd/cfg/tmux-cockpit/tokens/2|$amsm|;✕ cockpit: not switched: lbl is on 2, not main as when you pressed it: nothing changed;2|$amsd/cfg/tmux-cockpit/tokens/2|$amsm|" \
    "$amso"
unset -f ams_m
"$TMUX_REAL" -L "$AMS" set -g @cockpit_pool "main 2 3" >/dev/null 2>&1
# <reason>: agent-state sub-end at the pane's SessionEnd for that reason, as its claude's hook runs it
ams_end() {
    feed "$(printf '{"session_id":"%s","hook_event_name":"SessionEnd","reason":"%s"}' \
        3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d "$1")"$'\n' \
        env -u CLAUDE_CONFIG_DIR HOME="$amsh" TMUX_PANE="$amsp" TMUX="$SOCKDIR/$AMS,0,0" \
            "$DIR/scripts/agent-state" sub-end >/dev/null 2>&1
}
ams_done loaded
"$TMUX_REAL" -L "$AMS" set -p -t "$amsp" @cockpit_bill 2 \; \
    set -p -t "$amsp" @cockpit_bill_file "$amsd/cfg/t" \; \
    set -p -t "$amsp" @cockpit_bill_said 'on 2' >/dev/null 2>&1
ams_end clear
amso=$(ams_bill)
ams_end prompt_input_exit
is "a session's end forgets the bill, its file, the mod's mark and what the mod said, and a /clear keeps them (#1817)" \
    "2|$amsd/cfg/t|$amsm|on 2;|||" "$amso;$(ams_bill)"
"$TMUX_REAL" -L "$AMS" set -p -t "$amsp" @panestate done >/dev/null 2>&1
# #2673: that end forgot the draft mark too, so the restart takes --yes
is "a new claude in the pane after that end restarts on a switch, as it has not loaded the account mod (#1817)" \
    "cockpit: checking the login of 2 (up to 10 s)
cockpit-tui: accounts: $amsp restarts under 2, not through the account mod: its claude has not loaded the account mod" \
    "$(ams_run "$amsp" --yes)"
# #2290: agent-state session at the claude's SessionStart, with the claude's CLAUDE_PID, as Claude
# Code runs its hook, names it in @cockpit_claude_pid. account-mod loaded names the claude by the
# CLAUDE_PID the mod hands it from hookEnv, the same process (#2646).
ams_start() {                 # [source] -> the pane's claude's SessionStart, startup by default
    feed "$(printf '{"session_id":"%s","cwd":"%s","hook_event_name":"SessionStart","source":"%s"}' \
        3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d "$amsd" "${1:-startup}")"$'\n' \
        env -u CLAUDE_CONFIG_DIR HOME="$amsh" TMUX_PANE="$amsp" TMUX="$SOCKDIR/$AMS,0,0" \
            CLAUDE_PID="$(ams_pid)" "$DIR/scripts/agent-state" session >/dev/null 2>&1
    "$TMUX_REAL" -L "$AMS" set -p -t "$amsp" @panestate done >/dev/null 2>&1
}
ams_loaded() {
    env TMUX_PANE="$amsp" TMUX="$SOCKDIR/$AMS,0,0" CLAUDE_PID="$(ams_pid)" \
        "$DIR/scripts/agent-state" account-mod "$amsp" loaded >/dev/null 2>&1
}
"$TMUX_REAL" -L "$AMS" respawn-pane -k -t "$amsp" -c "$amsd" "$AMSPANE" >/dev/null 2>&1
until_out claude "$TMUX_REAL" -L "$AMS" display-message -p -t "$amsp" '#{pane_current_command}' \
    >/dev/null
ams_start
ams_loaded
is "a claude whose SessionStart named it and whose account mod marked it loaded is billed through the mod (#2290)" \
    "cockpit-tui: accounts: $amsp is billed to 2 through the account mod" "$(ams_run "$amsp")"
"$TMUX_REAL" -L "$AMS" set -p -t "$amsp" @cockpit_bill_said 'on 2' >/dev/null 2>&1
ams_start clear
is "a /clear in the same claude keeps its bill, its file, the mod's mark and what the mod said (#2290)" \
    "2|$amsd/cfg/tmux-cockpit/tokens/2|loaded $(ams_proc)|on 2" "$(ams_bill)"
# The claude crashes: a new one in the pane, with no SessionEnd between, and its own SessionStart.
"$TMUX_REAL" -L "$AMS" respawn-pane -k -t "$amsp" -c "$amsd" "$AMSPANE" >/dev/null 2>&1
until_out claude "$TMUX_REAL" -L "$AMS" display-message -p -t "$amsp" '#{pane_current_command}' \
    >/dev/null
ams_start
is "a new claude after a crash drops the bill, its file, the mod's mark and what the mod said at its SessionStart (#2290)" \
    "|||" "$(ams_bill)"
is "a new claude after a crash restarts on a switch, as its SessionStart dropped the mark of the claude before it (#2290)" \
    "cockpit: checking the login of 2 (up to 10 s)
cockpit-tui: accounts: $amsp restarts under 2, not through the account mod: its claude has not loaded the account mod" \
    "$(ams_run "$amsp" --yes)"
# #2646: a claude whose mod wrote its loaded mark before its SessionStart hook ran. The mark
# names the claude the mod runs in, by its CLAUDE_PID, and that claude's SessionStart, which drops
# what the mod said for the claude before, keeps it: the switch takes the mod's way.
"$TMUX_REAL" -L "$AMS" respawn-pane -k -t "$amsp" -c "$amsd" "$AMSPANE" >/dev/null 2>&1
until_out claude "$TMUX_REAL" -L "$AMS" display-message -p -t "$amsp" '#{pane_current_command}' \
    >/dev/null
ams_start
"$TMUX_REAL" -L "$AMS" respawn-pane -k -t "$amsp" -c "$amsd" "$AMSPANE" \; \
    set -p -t "$amsp" @cockpit_bill_said 'on 2' >/dev/null 2>&1
until_out claude "$TMUX_REAL" -L "$AMS" display-message -p -t "$amsp" '#{pane_current_command}' \
    >/dev/null
ams_loaded
ams_start
is "a claude whose mod marked it loaded before its SessionStart ran keeps that mark and is billed through the mod (#2646)" \
    "||loaded $(ams_proc)|;cockpit-tui: accounts: $amsp is billed to 2 through the account mod" \
    "$(ams_bill);$(ams_run "$amsp")"
# That switch billed the pane to 2: a new claude's SessionStart drops the bill, as after a crash,
# so the rows below find the pane as they did before it.
"$TMUX_REAL" -L "$AMS" respawn-pane -k -t "$amsp" -c "$amsd" "$AMSPANE" >/dev/null 2>&1
until_out claude "$TMUX_REAL" -L "$AMS" display-message -p -t "$amsp" '#{pane_current_command}' \
    >/dev/null
ams_start
# #2331: a mod marked held, as Claude Code's built-in guard keeps the engine's requests from it,
# would bill nothing: the switch restarts and names the guard, and forgets the mark.
"$TMUX_REAL" -L "$AMS" respawn-pane -k -t "$amsp" -c "$amsd" "$AMSPANE" >/dev/null 2>&1
until_out claude "$TMUX_REAL" -L "$AMS" display-message -p -t "$amsp" '#{pane_current_command}' \
    >/dev/null
ams_done held
is "a pane whose account mod the built-in guard holds off restarts, and stderr names the guard (#2331)" \
    "cockpit: checking the login of 2 (up to 10 s)
cockpit-tui: accounts: $amsp restarts under 2, not through the account mod: Claude Code's built-in guard keeps the account mod off this pane's model requests;|||" \
    "$(ams_run "$amsp");$(ams_bill)"
# #2290: the session hook's one read takes @cockpit_claude_pid with each \x1f in it a space, so a
# value set by hand that holds one leaves the read's other fields where they are: a prompt of the
# session the pane holds is no new session, and its start folder stays.
"$TMUX_REAL" -L "$AMS" set -p -t "$amsp" @cockpit_claude_pid "1$(printf '\037')2" \; \
    set -p -t "$amsp" @cockpit_session 3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d \; \
    set -p -t "$amsp" @cockpit_resume_dir "$amsd/keep" >/dev/null 2>&1
feed "$(printf '{"session_id":"%s","cwd":"%s","hook_event_name":"UserPromptSubmit","prompt":"x"}' \
    3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d "$amsd")"$'\n' \
    env -u CLAUDE_CONFIG_DIR HOME="$amsh" TMUX_PANE="$amsp" TMUX="$SOCKDIR/$AMS,0,0" \
        "$DIR/scripts/agent-state" session >/dev/null 2>&1
is "a claude pid holding a unit separator leaves the session hook's read whole, so a prompt of the pane's session keeps its start folder (#2290)" \
    "3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d|$amsd/keep" \
    "$("$TMUX_REAL" -L "$AMS" display -p -t "$amsp" '#{@cockpit_session}|#{@cockpit_resume_dir}' 2>/dev/null)"
# #2696: the passed-over words on the two ways that restart nothing. A fresh claude in the pane,
# done, its mod loaded: 2 has no token file, so it would take the restart, and claude says its
# folder is not logged in, so it is passed over, and 3, whose token file is kept, is billed
# through the mod. Then, billed to 2, with the pool 3 main 2 and no token file for 3, the switch
# passes over 3 and goes back to the pane's login account, main.
"$TMUX_REAL" -L "$AMS" respawn-pane -k -t "$amsp" -c "$amsd" "$AMSPANE" \; \
    set -pqu -t "$amsp" @cockpit_bill \; set -pqu -t "$amsp" @cockpit_bill_file \; \
    set -pqu -t "$amsp" @cockpit_bill_said \; set -pqu -t "$amsp" @cockpit_claude_pid >/dev/null 2>&1
until_out claude "$TMUX_REAL" -L "$AMS" display-message -p -t "$amsp" '#{pane_current_command}' \
    >/dev/null
ams_done loaded
amstok3="$amsd/cfg/tmux-cockpit/tokens/3"
(umask 077; printf 'sk-ant-oat01-fake\n' > "$amstok3")
mv "$amstok" "$amstok.off"
: > "$amsd/auth.out"
amspass="not logged in: start a claude under it from the accounts picker and run /login"
is "a bill through the account mod names the account it passed over as not logged in (#2696)" \
    "cockpit: checking the login of 2 (up to 10 s)
cockpit-tui: accounts: $amsp is billed to 3 through the account mod; passed over 2, $amspass" \
    "$(ams_run "$amsp")"
"$TMUX_REAL" -L "$AMS" set -p -t "$amsp" @cockpit_bill 2 \; \
    set -p -t "$amsp" @cockpit_bill_said 'on 2' \; set -g @cockpit_pool "3 main 2" >/dev/null 2>&1
mv "$amstok3" "$amstok3.off"
is "a return to the login account names the account it passed over as not logged in (#2696)" \
    "cockpit: checking the login of 3 (up to 10 s)
cockpit-tui: accounts: $amsp is billed to its login account main again; passed over 3, $amspass" \
    "$(ams_run "$amsp")"
rm -f "$amsd/auth.out"
end_block "$amsd" -L "$AMS"
unset -f ams_proc ams_done ams_run ams_pid ams_bill ams_end ams_fail ams_start ams_loaded ams_board ams_board_gone ams_spent
fi

echo "== accounts switch, cut at each clock call of its bill write and read back, holds what it says (#2774) =="
# The switch writes a pane's bill in one tmux call, each set twice with -q (twice_q), then reads
# the bill back. tmux expands each set's option name as a format, and its format time limit can cut
# that name to "" (cmd-set-option.c): a plain set then fails and drops the rest of the call
# (cmd-queue.c), and -q alone loses that set quietly. A stand-in for the board's tmux
# (COCKPIT_TMUX) arms the clock (#736) at call J of the first call that matches CUT_ON, the write
# or the read back, and disarms it after: at every J of either, the switch bills the pane and says
# so, and tmux holds that bill. The stand-in can also swallow the write (exit 0, nothing set), put
# an old file back after it, or answer every read back cut: the switch then says what tmux holds,
# or that it could not read it, exit 1, or 4 for a read back it could not read, which may still
# have moved the pane: the board's note and auto mode's log say so as they say a late write. The
# mod writing on 2 between the write and the read counts as billed, an empty bill counts as the
# login account whatever else is left, and a pane killed before the write is said as gone. Each
# cut answer of the read back writes its line in the log, labelled bill read (#2699). The pane's
# claude, its token and its login are those of the account mod block above. The claude also starts
# a sleep in a session of its own, as Claude Code's backgrounded shell is, for the #2838 row.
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
    "exec -a claude $(tq "$acxd/bin/claude") -c 'import subprocess, time; subprocess.Popen([\"setsid\", \"sleep\", \"3600\"]); time.sleep(14400)'"; acxr=$?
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
"$TMUX_REAL" -L "$ACX" set -p -t "$acxp" @panestate done \; \
    set -p -t "$acxp" @cockpit_session 3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d \; \
    set -p -t "$acxp" @cockpit_bill_mod "loaded $acxpid:$(cut -d' ' -f22 "/proc/$acxpid/stat" 2>/dev/null)" \; \
    set -g @cockpit_agents_glob '|claude|' \; new-window -d -t t: 'exec sleep 3600' >/dev/null 2>&1
# The stand-in: ACX_MODE cut arms the clock at CUT_J for the first call matching CUT_ON alone.
cat > "$acxd/tm" <<ACXEOF
#!/bin/sh
case "\$ACX_MODE:\$*" in
    cut:*"\$CUT_ON"*)
        if [ ! -e $(tq "$acxd/once") ]; then
            : > $(tq "$acxd/once"); $(tq "$acxd/cutarm") "\$CUT_J"
            $(tq "$TMUX_REAL") "\$@"; rc=\$?; $(tq "$acxd/cutarm") 0; exit "\$rc"
        fi ;;
    swallow:*'set-option -pq'*) exit 0 ;;
    keepfile:*'set-option -pq'*)
        $(tq "$TMUX_REAL") "\$@"; rc=\$?
        $(tq "$TMUX_REAL") set -p -t $(tq "$acxp") @cockpit_bill_file /zz/old; exit "\$rc" ;;
    cutread:*'#{@cockpit_bill_file}'*) echo $(tq "$acxp"); exit 0 ;;
    saidon:*'set-option -pq'*)
        $(tq "$TMUX_REAL") "\$@"; rc=\$?
        $(tq "$TMUX_REAL") set -p -t $(tq "$acxp") @cockpit_bill_said 'on 2'; exit "\$rc" ;;
    killpane:*'set-option -pq'*)
        $(tq "$TMUX_REAL") kill-pane -t $(tq "$acxp"); exec $(tq "$TMUX_REAL") "\$@" ;;
esac
exec $(tq "$TMUX_REAL") "\$@"
ACXEOF
chmod +x "$acxd/tm"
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
# <mode> [<CUT_ON> <J>]: the switch through the stand-in; its last line, then |rc=<exit>
acx_run() {
    local out rc
    rm -f "$acxd/once"
    out=$(ACX_MODE=$1 CUT_ON=${2:-} CUT_J=${3:-0} HOME="$acxh" XDG_STATE_HOME="$acxd/state" \
        XDG_CONFIG_HOME="$acxd/cfg" COCKPIT_CLAUDE="$acxd/zzclaude" COCKPIT_TMUX="$acxd/tm" \
        COCKPIT_LOG="$acxd/tui.log" \
        TMUX="$SOCKDIR/$ACX,0,0" "$COCKPIT_TUI_BIN" accounts switch "$acxp" 2>&1)
    rc=$?
    printf '%s|rc=%s' "${out##*$'\n'}" "$rc"
}
# <bill> <file> <said> <pool> <want bill|file|said> <want line> <CUT_ON>: the walk over every
# clock call of the call CUT_ON matches. ACXN its length, ACXBAD the J that did not bill as said,
# ACX1 the first of them.
acx_walk() {
    local j got out
    acx_set "$1" "$2" "$3" "$4"; : > "$acxd/log"
    acx_run cut "$7" 1000000 >/dev/null
    ACXN=$(wc -l < "$acxd/log" | tr -d ' ') ACXBAD=0 ACX1=""
    for j in $(seq 1 $((ACXN + 1))); do
        acx_set "$1" "$2" "$3" "$4"
        out=$(acx_run cut "$7" "$j"); got=$(acx_bill)
        [ "$got|$out" = "$5|$6|rc=0" ] || { ACXBAD=$((ACXBAD + 1))
            [ -n "$ACX1" ] || ACX1="J=$j gave [$got|$out]"; }
    done
}
acxsaid="cockpit-tui: accounts: $acxp is billed to 2 through the account mod"
acxback="cockpit-tui: accounts: $acxp is billed to its login account main again"
acx_walk "" "" "" "main 2 3" "2|$acxtok|" "$acxsaid" 'set-option -pq'; acxw="$ACXBAD $ACXN $ACX1"
: > "$acxd/tui.log"
acx_walk "" "" "" "main 2 3" "2|$acxtok|" "$acxsaid" '#{@cockpit_bill_file}'; acxb="$ACXBAD $ACXN $ACX1"
acxl=$(grep -c " tmux cut bill read $acxp, try 1 of 3$" "$acxd/tui.log")
acx_got() { g="${acxw%% *} ${acxb%% *}"; [ "$g" = "0 0" ] || g="$g: write [$acxw], read back [$acxb]"; printf '%s' "$g"; }
is "#2774: a switch through the mod cut at any clock call of its bill write or read back bills the pane and says so" \
    "0 0" "$(acx_got)"
acx_calls() { [ "$(echo "$1" | cut -d' ' -f2)" -gt 0 ] && [ "$(echo "$2" | cut -d' ' -f2)" -gt 0 ]; }
acx_calls "$acxw" "$acxb" ||
    bad "the mod switch's write and read back make clock calls to cut" "above 0, above 0" "[$acxw] [$acxb]"
is "#2774: a bill read back tmux cuts writes its line in the log, labelled bill read and the pane" \
    "yes" "$([ "$acxl" -gt 0 ] && echo yes || echo "no line in [$(tr '\n' '|' < "$acxd/tui.log")]")"
acx_walk 2 "$acxtok" "on 2" "main 2 3" "||" "$acxback" 'set-option -pq'; acxw="$ACXBAD $ACXN $ACX1"
acx_walk 2 "$acxtok" "on 2" "main 2 3" "||" "$acxback" '#{@cockpit_bill_file}'; acxb="$ACXBAD $ACXN $ACX1"
is "#2774: a switch back to the login account cut at any clock call of its write or read back drops the bill and says so" \
    "0 0" "$(acx_got)"
acx_calls "$acxw" "$acxb" ||
    bad "the return switch's write and read back make clock calls to cut" "above 0, above 0" "[$acxw] [$acxb]"
acx_set "" "" "" "main 2 3"
acxo="$(acx_run swallow) $(acx_bill)"
acx_set 2 "$acxtok" "on 2" "main 2 3"
acxo="$acxo;$(acx_run swallow) $(acx_bill)"
is "#2774: a bill write tmux swallows says what tmux holds and exits 1" \
    "cockpit-tui: accounts: $acxp is not billed to 2: tmux holds bill \"\", file \"\", said \"\"; switch again|rc=1 ||;cockpit-tui: accounts: $acxp is not billed to its login account main: tmux holds bill \"2\", file \"$acxtok\", said \"on 2\"; switch again|rc=1 2|$acxtok|on 2" \
    "$acxo"
acx_set "" "" "" "main 2 3"
is "#2774: a read back that finds the old file under the new bill says how to write it whole again and exits 1" \
    "cockpit-tui: accounts: $acxp is not billed to 2: tmux holds bill \"2\", file \"/zz/old\", said \"\"; its bill already names 2, so a switch now would move on from it: switch on to another account and back to 2, which writes the whole bill again|rc=1 2|/zz/old|" \
    "$(acx_run keepfile) $(acx_bill)"
acx_set "" "" "" "main 2 3"
is "#2774: a read back tmux cuts each time says the pane may have moved and exits 4" \
    "cockpit-tui: accounts: $acxp may be billed to 2 or not: its bill could not be read back: tmux cut the read of pane $acxp three times|rc=4 2|$acxtok|" \
    "$(acx_run cutread) $(acx_bill)"
acx_set "" "" "" "main 2 3"
is "#2774: a read back that finds what the mod said for the new account counts as billed" \
    "$acxsaid|rc=0 2|$acxtok|on 2" "$(acx_run saidon) $(acx_bill)"
acx_set 2 "$acxtok" "on 2" "main 2 3"
is "#2774: a switch back to the login account whose bill is gone counts as moved, though what the mod said is back" \
    "$acxback|rc=0 ||on 2" "$(acx_run saidon) $(acx_bill)"
# The board's switch key through cockpit-board, the real switch in it under the stand-in's cutread:
# a stand-in board ($acxd/bw) hands accounts switch, label and --version to the real one, writes
# the switch action at its first run and keeps each later run's argv and note file (#1725's rig).
cat > "$acxd/bw" <<ACXBW
#!/bin/sh
case "\$1" in --version|label|accounts) exec $(tq "$COCKPIT_TUI_BIN") "\$@" ;; esac
printf '%s\n' "\$*" >> $(tq "$acxd/bargv")
[ "\${5:-}" = "" ] || cat "\$5" >> $(tq "$acxd/bargv")
[ ! -e $(tq "$acxd/bonce") ] || exit 0
: > $(tq "$acxd/bonce")
printf 'switch %s\n' $(tq "$acxp") > "\$COCKPIT_ACTION"
printf 'main\n' > "\$COCKPIT_ACTION.expect"
ACXBW
chmod +x "$acxd/bw"
acx_set "" "" "" "main 2 3"
rm -f "$acxd/bonce" "$acxd/bdone"; : > "$acxd/bargv"
acxc="env ACX_MODE=cutread HOME=$(tq "$acxh") XDG_STATE_HOME=$(tq "$acxd/state")"
acxc+=" XDG_CONFIG_HOME=$(tq "$acxd/cfg") COCKPIT_CLAUDE=$(tq "$acxd/zzclaude")"
acxc+=" COCKPIT_TMUX=$(tq "$acxd/tm") COCKPIT_TUI_BIN=$(tq "$acxd/bw") COCKPIT_LOG=$(tq "$acxd/tui.log")"
acxc+=" $(tq "$DIR/scripts/cockpit-board") > $(tq "$acxd/bout"); echo x > $(tq "$acxd/bdone")"
"$TMUX_REAL" -L "$ACX" new-window -d -c "$acxd" -t t: "$acxc" >/dev/null 2>&1
until_file "$acxd/bdone" 'x'
acxn=$(sed -n '3,$p' "$acxd/bargv")
is "#2774: the board's note for a read back tmux cuts each time gives the line and no \"not switched\"" \
    "yes" "$(case $acxn in *'not switched'*) echo "[$acxn]" ;;
    '✕ cockpit: '*'may be billed to 2 or not: its bill could not be read back'*) echo yes ;;
    *) echo "[$acxn]" ;; esac)"
# auto mode at a turn's end with main's kept reading closed, the same cutread
acx_set "" "" "" "main 2 3"
printf '%s_100_%s_-_-\n' "$(( $(date +%s) / 60 * 60 ))" "$(( $(date +%s) + 3600 ))" \
    > "$acxd/state/tmux-cockpit/accounts/main"
"$TMUX_REAL" -L "$ACX" set -g @cockpit_switch auto >/dev/null 2>&1
ACX_MODE=cutread HOME="$acxh" XDG_STATE_HOME="$acxd/state" XDG_CONFIG_HOME="$acxd/cfg" \
    COCKPIT_CLAUDE="$acxd/zzclaude" COCKPIT_TMUX="$acxd/tm" COCKPIT_LOG="$acxd/tui.log" \
    TMUX="$SOCKDIR/$ACX,0,0" "$COCKPIT_TUI_BIN" accounts auto "$acxp" >/dev/null 2>&1
is "#2774: auto mode's log for a read back tmux cuts each time gives the line and no \"stays\"" \
    "accounts auto $acxp: $acxp may be billed to 2 or not: its bill could not be read back: tmux cut the read of pane $acxp three times" \
    "$(grep -F "accounts auto $acxp: " "$acxd/tui.log" | tail -n 1 | cut -d' ' -f2-)"
# #2838: a move through the account mod restarts nothing, so auto mode reads no processes for it,
# even after a turn that ended in an error while the claude's background command runs. The pane is
# set to error, and its @cockpit_claude_pid and its draft mark's 0 name the claude by its pid and
# start time, as the hooks and the mod write them. The pane is billed to 2 and keeps its claude.
# Then the sleep is stopped, which this test checks first (a sleep, its own session's leader, the
# claude's child), and the pane is put back as the rows after it read it.
# the state and pid of the claude's one child while it is that sleep, leading its own session, else
# gone
acx_bgstate() {
    local k s
    k=$(cat "/proc/$acxpid/task/"*/children 2>/dev/null | tr -d ' ')
    case $k in '' | *[!0-9]*) echo gone; return ;; esac
    s=$(cat "/proc/$k/stat" 2>/dev/null) && [ "$(cat "/proc/$k/comm" 2>/dev/null)" = sleep ] ||
        { echo gone; return; }
    # shellcheck disable=SC2086  # the stat's fields after the comm, one word each
    set -- ${s##*) }
    if [ "$2" = "$acxpid" ] && [ "$4" = "$k" ]; then echo "$1 $k"; else echo gone; fi
}
acx_set "" "" "" "main 2 3"
acxm="$acxpid:$(cut -d' ' -f22 "/proc/$acxpid/stat" 2>/dev/null)"
"$TMUX_REAL" -L "$ACX" set -p -t "$acxp" @panestate error \; set -p -t "$acxp" @cockpit_claude_pid "$acxm" \; \
    set -p -t "$acxp" @cockpit_draft "0 $acxm" >/dev/null 2>&1
until_out '[SD] *' acx_bgstate >/dev/null
HOME="$acxh" XDG_STATE_HOME="$acxd/state" XDG_CONFIG_HOME="$acxd/cfg" \
    COCKPIT_CLAUDE="$acxd/zzclaude" COCKPIT_TMUX="$acxd/tm" COCKPIT_LOG="$acxd/tui.log" \
    TMUX="$SOCKDIR/$ACX,0,0" "$COCKPIT_TUI_BIN" accounts auto "$acxp" >/dev/null 2>&1
is "#2838: after an error turn, auto mode moves a claude with a background command through the account mod" \
    "2|$acxtok| $acxpid running" \
    "$(acx_bill) $("$TMUX_REAL" -L "$ACX" display -p -t "$acxp" '#{pane_pid}' 2>/dev/null) $(case $(acx_bgstate) in [RSD]' '*) echo running ;; *) echo gone ;; esac)"
read -r acxs acxk <<< "$(acx_bgstate)"
case $acxs in [RSD]) kill "$acxk" 2>/dev/null ;; esac
"$TMUX_REAL" -L "$ACX" set -p -t "$acxp" @panestate done \; set -pu -t "$acxp" @cockpit_claude_pid \; \
    set -pu -t "$acxp" @cockpit_draft >/dev/null 2>&1
acx_set "" "" "" "main 2 3"
unset -f acx_bgstate
unset acxm acxs acxk
"$TMUX_REAL" -L "$ACX" set -gu @cockpit_switch >/dev/null 2>&1
rm -f "$acxd/state/tmux-cockpit/accounts/main"
# last, as it ends the pane: a pane gone before the write, which -q hides, is said by the read back
acx_set "" "" "" "main 2 3"
is "#2774: a pane gone before the bill write is said as gone and exits 1" \
    "cockpit-tui: accounts: $acxp is gone, so whether it is billed to 2 could not be read|rc=1" \
    "$(acx_run killpane)"
fi
end_block "$acxd" -L "$ACX"
unset -f acx_opt acx_set acx_bill acx_run acx_walk acx_calls acx_got
fi

ssx_set() {
    local o
    for o in session dir cwd folder transcript resume_dir dir_before; do
        "$TMUX_REAL" -L "$SSX" set -pu -t "$ssxp" "@cockpit_$o" >/dev/null 2>&1
    done
    "$TMUX_REAL" -L "$SSX" set -p -t "$ssxp" @cockpit_bill 2 \; \
        set -p -t "$ssxp" @cockpit_bill_file /t/2 \; set -p -t "$ssxp" @cockpit_bill_mod 'loaded 1:1' \; \
        set -p -t "$ssxp" @cockpit_bill_said 'on 2' \; set -p -t "$ssxp" @cockpit_claude_pid 1:1 \; \
        set -pu -t "$ssxp" @panestate \; set -gu @ssx_bumps >/dev/null 2>&1
    rm -f "$ssxd/once"; : > "$ssxd/said"
}
ssx_got() {
    "$TMUX_REAL" -L "$SSX" display -p -t "$ssxp" \
        '#{@cockpit_bill}|#{@cockpit_bill_file}|#{@cockpit_bill_mod}|#{@cockpit_bill_said}|#{@cockpit_claude_pid}|#{@cockpit_session}|#{@cockpit_dir}|#{@cockpit_cwd}' 2>/dev/null
}
ssx_run() {
    feed "$(printf '{"session_id":"%s","cwd":"%s","hook_event_name":"%s","source":"startup"}' \
        "$ssxu" "$3" "${4:-SessionStart}")"$'\n' env -u CLAUDE_CONFIG_DIR -u CLAUDE_CODE_SUBPROCESS_ENV_SCRUB -u COCKPIT_LOG \
        SSX_MODE="$1" SSX_J="$2" CLAUDE_PID="$ssxpid" PATH="$ssxd/bin:$PATH" HOME="$ssxd/h" \
        XDG_STATE_HOME="$ssxd/state" TMUX="$SOCKDIR/$SSX,0,0" "$DIR/scripts/agent-state" session "$ssxp" \
        >/dev/null 2>&1
}
amm_run() {
    local out rc
    out=$(if [ -n "${AMM_PID+set}" ]; then export CLAUDE_PID="$AMM_PID"; else unset CLAUDE_PID; fi
          [ -z "${AMM_BIN:-}" ] || export COCKPIT_TUI_BIN="$AMM_BIN"
          TMUX="$SOCKDIR/$AMM,0,0" TMUX_PANE="$ammb" "${AMM_DIR:-$DIR/scripts}/agent-state" account-mod "$@" 2>&1)
    rc=$?
    printf '%s|rc=%s' "$out" "$rc"
}
amm_opts() {
    "$TMUX_REAL" -L "$AMM" list-panes -t t: -F '#{pane_id}=#{@cockpit_bill_mod}/#{@cockpit_bill_said}' \
        2>/dev/null | paste -sd' '
}
ammg() { printf 'agent-state account-mod: CLAUDE_PID "%s" names no process whose start time can be read, so loaded was not written|rc=1' "$1"; }
amx_set() {
    "$TMUX_REAL" -L "$AMX" set -p -t "$amxp" @cockpit_bill_mod 'loaded 42:7' \; \
        set -p -t "$amxp" @cockpit_bill 2 \; set -p -t "$amxp" @cockpit_bill_file /t/2 \; \
        set -p -t "$amxp" @cockpit_bill_said 'on 2' >/dev/null 2>&1
}
amx_bill() {
    "$TMUX_REAL" -L "$AMX" display -p -t "$amxp" \
        '#{@cockpit_bill_mod}|#{@cockpit_bill}|#{@cockpit_bill_file}|#{@cockpit_bill_said}' 2>/dev/null
}
amx_run() {
    local out rc
    rm -f "$amxd/once"
    out=$([ -z "${AMX_BIN:-}" ] || export COCKPIT_TUI_BIN="$AMX_BIN"
          AMX_MODE=$1 CUT_ON=${2:-} CUT_J=${3:-0} PATH="$amxd/bin:$PATH" TMUX="$SOCKDIR/$AMX,0,0" \
          TMUX_PANE="$amxp" "${AMX_DIR:-$DIR/scripts}/agent-state" account-mod "${AMX_PANE:-$amxp}" held 2>&1)
    rc=$?
    printf '%s|rc=%s' "$out" "$rc"
}
amx_walk() {
    local j got out
    amx_set; : > "$amxd/log"
    amx_run cut "$1" 1000000 >/dev/null
    AMXN=$(wc -l < "$amxd/log" | tr -d ' ') AMXBAD=0 AMX1=""
    for j in $(seq 1 $((AMXN + 1))); do
        amx_set
        out=$(amx_run cut "$1" "$j"); got=$(amx_bill)
        [ "$got|$out" = "held|||||rc=0" ] || { AMXBAD=$((AMXBAD + 1))
            [ -n "$AMX1" ] || AMX1="J=$j gave [$got|$out]"; }
    done
}
tkp_run() {
    local out rc n=$#
    out=$(env -u TMUX -u TMUX_PANE "${@:1:n-1}" "$DIR/scripts/agent-state" token-kept "${!n}" \
        2> "$tkpd/err")
    rc=$?
    printf '%s|%s|rc=%s' "$out" "$(cat "$tkpd/err")" "$rc"
}
echo "== accounts token keeps a piped setup-token and prints none of it (#1817) =="
# `cockpit-tui accounts token <account>` takes the token the owner copied from `claude setup-token`,
# on a pipe here, and writes it to <config>/tmux-cockpit/tokens/<account>, 0600 in a 0700 folder.
# The tokens are made up, never claude's. Each run sets umask 022, as a login shell does, so a file
# or folder made with the caller's umask would show as 644 or 755. Every want is the whole of
# stdout and stderr, so no byte of an input shows on either.
tkcd=$(cd -P "$(mktmpd)" && pwd)
mkdir -p "$tkcd/h/.claude" "$tkcd/h/.claude-2"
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
is "accounts token refuses two tokens, text around a token and an empty input (#1817)" \
    "$tkcn is not one setup-token|rc=1
$tkcn is not one setup-token|rc=1
$tkcn is empty|rc=1
no folder" "$(tkc_run "$tkcd/c3" 2 "$TKCTOK
${TKCTOK}x")
$(tkc_run "$tkcd/c3" 2 "export CLAUDE_CODE_OAUTH_TOKEN=$TKCTOK")
$(tkc_run "$tkcd/c3" 2 '
')
$([ -e "$tkcd/c3" ] && echo folder made || echo no folder)"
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
is "accounts token refuses a name that is not an account (#1817)" \
    'cockpit-tui: accounts: "9" is not an account|rc=1|no folder' \
    "$(tkc_run "$tkcd/c4" 9 "$TKCTOK")|$([ -e "$tkcd/c4" ] && echo folder made || echo no folder)"
# No config folder is refused before stdin is read and a stdin that is a folder cannot be read,
# each with nothing written. A stdout on /dev/full takes no write of where the token went, after
# the token is in its file.
tkcr=$( (feed "$TKCTOK" \
    env -u XDG_CONFIG_HOME HOME=h "$COCKPIT_TUI_BIN" accounts token 2) 2>&1)
tkcr="$tkcr|rc=$?"
tkcx=$(HOME="$tkcd/h" XDG_CONFIG_HOME="$tkcd/c6" "$COCKPIT_TUI_BIN" accounts token 2 \
    < "$tkcd" 2>&1)
tkcx="$tkcx|rc=$?|$([ -e "$tkcd/c6" ] && echo folder made || echo no folder)"
tkcw=$(feed "$TKCTOK" \
    env HOME="$tkcd/h" XDG_CONFIG_HOME="$tkcd/c7" "$COCKPIT_TUI_BIN" accounts token 2 2>&1 > /dev/full)
tkcw="$tkcw|rc=$?|$(cat "$tkcd/c7/tmux-cockpit/tokens/2" 2>&1)"
is "accounts token says why when it has no config folder or cannot read or print (#1817)" \
    "cockpit-tui: accounts: no config folder: neither XDG_CONFIG_HOME nor HOME is an absolute path|rc=1
cockpit-tui: accounts: nothing was written: cannot read the input: Is a directory (os error 21)|rc=1|no folder
cockpit-tui: cannot print: No space left on device (os error 28)|rc=1|$TKCTOK" "$tkcr
$tkcx
$tkcw"
rm -rf "$tkcd"
unset -f tkc_run
unset tkcd tkcf tkco tkcn tkcr tkcx tkcw TKCTOK

atr() {                       # <state> <payload>: one hook of the pane's own claude
    feed "$2"$'\n' env -u CLAUDE_CONFIG_DIR HOME="$atd" XDG_STATE_HOME="$atd/st" \
        TMUX="$SOCKDIR/$ATR,0,0" TMUX_PANE="$atp" COCKPIT_TUI_BIN="$atd/tui" \
        "$DIR/scripts/agent-state" "$1" >/dev/null 2>&1; }
atc() { cat "$atd/calls" 2>/dev/null; }
atv() { env -u COCKPIT_LOG HOME="$atd" XDG_STATE_HOME="$atd/st" COCKPIT_TUI_BIN="$atd/tui" \
    ATRD="$atd" "$DIR/scripts/agent-state" account-auto "$@" 2>&1; printf '|%s' "$?"; }
atw() { env -u COCKPIT_LOG HOME="$atd" XDG_STATE_HOME="$atd/st" COCKPIT_TUI_BIN="$atd/tui" \
    ATRD="$atd" "$DIR/scripts/agent-state" account-auto-all "$@" 2>&1; printf '|%s' "$?"; }
atk() {                       # <version> <exit> <stderr> [board]: both arms; output|shown|verbs run
    : > "$atd/shown"; : > "$atd/calls"; atko=''
    for atka in "account-auto $atp" "account-auto-all main"; do
        # shellcheck disable=SC2086  # the arm and its word
        atko=$atko$(env -u COCKPIT_LOG PATH="$atd/bin:$PATH" HOME="$atd" XDG_STATE_HOME="$atd/st" \
            COCKPIT_TUI_BIN="${4:-$atd/tui}" TMUX="$SOCKDIR/$ATR,0,0" ATRD="$atd" ATRV="$1" \
            ATRX="$2" ATRE="$3" "$DIR/scripts/agent-state" $atka 2>&1)
    done
    printf '%s|%s|%s' "$atko" "$(cat "$atd/shown" 2>/dev/null)" \
        "$(atc | cut -d'|' -f1 | paste -sd' ')"
}
atn() {                       # <used %>: the pane's status line, with that 5h share
    feed "$(printf '{"context_window":{"used_percentage":5},"rate_limits":{"five_hour":%s}}' \
        "{\"used_percentage\":$1,\"resets_at\":$(( $(date +%s) + 3600 ))}")" \
        env HOME="$ath" XDG_STATE_HOME="$atks" TMUX="$SOCKDIR/$ATR,0,0" TMUX_PANE="$atp" \
        "$DIR/scripts/agent-context" >/dev/null 2>&1; }
ykc() { "$TMUX_REAL" -L "$YKO" capture-pane -p -J -t "$1" 2>/dev/null; }   # <outer session>
zeb_tree() { tree_of "$("$TMUX_REAL" -L "$ZEBS" display -p '#{pid}' 2>/dev/null)" | wc -l; }
zeb_late() {                  # <folder> <name> home|kid: a server and its writer for the folder
    local d=$1 n=$2 body cmd
    printf '%s\n' "$d" > "$ZEBD/where-$n"
    body="d=\$(cat $(tq "$ZEBD/where-$n")); echo up > $(tq "$ZEBD/up-$n"); i=0; \
while { $(tq "$TMUX_REAL") -L $ZEBS has-session 2>/dev/null || [ ! -e $(tq "$ZEBD/go-$n") ]; } \
&& [ \$i -lt 300 ]; do sleep 0.1; i=\$((i + 1)); done; [ \$i -lt 300 ] || exit 0; sleep 2; mkdir -p \"\$d/h\" && \
: > \"\$d/h/late\"; echo done > $(tq "$ZEBD/done-$n")"
    case $3 in
        home) cmd="( $body ) >/dev/null 2>&1 &"
              HOME="$d/h" fresh_server -L "$ZEBS" -f /dev/null -- -d -s t 'exec sleep 300' ;;
        kid) cmd="trap '' TERM HUP; $body"
             fresh_server -L "$ZEBS" -f /dev/null -- -d -s t 'exec sleep 300' ;;
    esac
    "$TMUX_REAL" -L "$ZEBS" run-shell -b "$cmd"
    until_file "$ZEBD/up-$n" up
    # home's writer once it has left the server's tree, which then holds the server and its
    # pane alone, so only the environment finds it
    [ "$3" = kid ] || until_out 2 zeb_tree
}
fs_client() {                 # <inner> <outer>: a real client on the inner server
    "$TMUX_REAL" -L "$2" -f /dev/null new-session -d -s o -x 100 -y 32 \
        "TERM=xterm-256color exec $TMUX_REAL -L $1 attach -t t" >/dev/null 2>&1
    until_out '?*' "$TMUX_REAL" -L "$1" list-clients -F '#{client_name}'
}
cw_open() {                   # <socket> <session> ; prints "<client> <fifo> <pid> <start>"
    local s=$1 t=$2 f c i
    f=$(mktemp -u) || return 1
    mkfifo "$f" || return 1
    "$TMUX_REAL" -L "$s" -C attach -t "$t" <> "$f" >/dev/null 2>&1 &
    local pid=$! pst; pst=$(pid_start "$pid")
    for i in $(seq 1 40); do
        c=$("$TMUX_REAL" -L "$s" list-clients -F '#{client_name}' 2>/dev/null | head -1)
        [ -n "$c" ] && { printf '%s %s %s %s' "$c" "$f" "$pid" "$pst"; return 0; }
        sleep 0.1
    done
    # Nothing is printed on failure, so the caller gets no pid and no path:
    # the half-built client and its fifo have to be reaped right here.
    pid_sig TERM "$pid" "$pst" >/dev/null; rm -f "$f"
    return 1
}
cw_close() {                  # <pid> <fifo> <start> ; any may be empty
    [ -n "${1:-}" ] && pid_sig TERM "$1" "${3:-}" >/dev/null
    [ -n "${2:-}" ] && rm -f "$2"
    return 0
}
cw_size() {                   # <socket> <client> <cols>
    "$TMUX_REAL" -L "$1" refresh-client -C "${3}x30" -t "$2" >/dev/null 2>&1
    until_out "$3" "$TMUX_REAL" -L "$1" display-message -p -c "$2" '#{client_width}'
}
bqfit() { "$TMUX_REAL" -L "$BQ" display-message -p -c "$bqc" -t "$BQP" \
            '#{E:@cockpit_path_shown} #{E:@cockpit_branch_shown} #{E:@cockpit_ask_w}'; }
bqrows() { "$TMUX_REAL" -L "$BQ" display-message -p -c "$bqc" -t "$BQP" \
            '[#{?#{E:@cockpit_path_shown},,Browse folder}][#{?#{E:@cockpit_branch_shown},,#{?#{E:@cockpit_where_branch},Switch branch,}}]'
            }
twtab() { "$TMUX_REAL" -L "$TW" display-message -p -c "$twc" -t s:t \
        '#{E:window-status-current-format}' 2>/dev/null | plain
}
twfit() { "$TMUX_REAL" -L "$TW" display-message -p -c "$twc" -t s:t \
        '#{E:@cockpit_cur_w} #{E:@cockpit_tab_w} #{E:@cockpit_narrow}'
}
ggctx() {                     # <window> <percent> <name>: the statusLine payload
    feed "$(printf '{"context_window":{"used_percentage":%s},"session_name":"%s",%s}' "$2" "$3" \
        '"model":{"display_name":"m"}')" \
        env TMUX="$SOCKDIR/$GG,0,0" TMUX_PANE="$("$TMUX_REAL" -L "$GG" display-message -p -t "s:$1" \
            '#{pane_id}')" \
          "$DIR/scripts/agent-context" >/dev/null 2>&1
}
ggcur() { "$TMUX_REAL" -L "$GG" display-message -p -c "$ggc" -t s:t \
        '#{E:window-status-current-format}' | plain
}
ggoth() { "$TMUX_REAL" -L "$GG" display-message -p -c "$ggc" -t s:u '#{E:window-status-format}' |
        plain
}
icm() { "$TMUX_REAL" -L "$IC" set -g @cockpit_icons "$1" >/dev/null 2>&1
        "$TMUX_REAL" -L "$IC" display-message -p '#{E:@cockpit_i_menu}'; }
lyrec() { "$TMUX_REAL" -L "$LYI" show -gqv @cockpit_layout_last; }
lynew() { [ "$(lyrec)" = "$lyr0" ] || echo new; }
fzfake() {                    # fzfake <dir> <version string>
    mkdir -p "$1"
    printf '#!/bin/sh\necho "%s"\n' "$2" > "$1/fzf"; chmod +x "$1/fzf"
}
fznofzf() {                   # fznofzf <tag> <cmd...> -- which stream got the prompt
    local tag=$1 o e; shift
    env -u TMUX -u TMUX_PANE PATH="$FZNB" "$@" </dev/null \
        >"$FZTD/o-$tag" 2>"$FZTD/e-$tag"
    grep -qF "$FZWANT" "$FZTD/o-$tag" && o=out || o=""
    grep -qF "$FZWANT" "$FZTD/e-$tag" && e=err || e=""
    # Neither stream carried the prompt: say what stderr did carry (#128).
    [ -n "$o$e" ] || printf 'stderr=[%s]\n' "$(tail -c 200 "$FZTD/e-$tag" | tr '\n' ' ')"
    printf '%s%s\n' "$o" "$e"
}
rr_has() {                    # rr_has <argv-file> <flag> <what>
    if grep -qxF -- "$2" "$1" 2>/dev/null; then ok "$3 is given $2"
    else bad "$3 is given $2" "$2 in its argv" "$(tr '\n' ' ' < "$1" 2>/dev/null)"; fi
}
rr_fakebin() {                # -> $RRB, a bin dir whose tput and fzf are fakes
    RRB="$STATE/rr-bin-$$"
    [ -x "$RRB/fzf" ] && return 0
    mkdir -p "$RRB"
cat > "$RRB/tput" <<'RRTPUT'
#!/bin/sh
case "$1" in
    cols)  printf '%s\n' "${RR_COLS:-80}" ;;
    lines) printf '%s\n' "${RR_LINES:-30}" ;;
    *)     exit 1 ;;
esac
RRTPUT
# A fake fzf: it records the rows it was handed and its own argv, then exits
# 130 (esc) so a picker loop returns instead of waiting for a human.
cat > "$RRB/fzf" <<'RRFZF'
#!/bin/sh
# The theme lib probes the version before it builds an argv, and that probe
# must not read the picker's stdin -- it swallowed the next typed line.
case "$1" in --version)
    [ -n "${RR_VLOG:-}" ] && printf 'v\n' >> "$RR_VLOG"
    printf '%s\n' "${RR_FZF_VERSION:-0.74.3 (devel)}"; exit 0 ;;
esac
n=$(cat "$RR_CAP.n" 2>/dev/null || echo 0); n=$((n + 1)); printf '%s\n' "$n" > "$RR_CAP.n"
for a in "$@"; do printf '%s\n' "$a"; done > "$RR_CAP.argv.$n"
cat > "$RR_CAP.stdin.$n"
[ -f "$RR_CAP.out.$n" ] && cat "$RR_CAP.out.$n"
exit "$(cat "$RR_CAP.rc.$n" 2>/dev/null || echo 130)"
RRFZF
    chmod +x "$RRB/tput" "$RRB/fzf"
}
rr_repo() {                   # -> $RRDIR, a repo whose one changed file has a long path
    RRDIR="$STATE/rr-repo-$$"
    [ -d "$RRDIR/.git" ] && return 0
    mkdir -p "$RRDIR"
    (
      cd "$RRDIR" || exit
      export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
      git init -q -b main .
      mkdir -p scripts/lib
      printf 'a\n' > scripts/lib/very_long_module_name_here.sh
      git add -A; git commit -q -m init
      printf 'a\nb changed to something quite long indeed\n' \
          > scripts/lib/very_long_module_name_here.sh
    ) >/dev/null 2>&1
}
rr_nofzf() {                  # rr_nofzf <args...> -> the tmux calls the script made
    local d="$STATE/rr-nofzf-$$"
    rm -rf "$d"; mkdir -p "$d/bin"
    cat > "$d/bin/tmux" <<RRNOFZF
#!/bin/sh
printf '%s\n' "\$*" >> "$d/log"
exit 0
RRNOFZF
    chmod +x "$d/bin/tmux"
    # Everything the script reaches before the refusal, and nothing else:
    # `command -v fzf` and `command -v revdiff` have to come up empty, and only PATH decides that.
    local t bp
    for t in bash sh basename dirname cat sed awk grep git mktemp readlink id tput; do
        bp=$(command -v "$t") && ln -sf "$bp" "$d/bin/$t"
    done
    ( PATH="$d/bin"; export PATH; "$DIR/scripts/tmux-review" "$@" >/dev/null 2>&1 )
    cat "$d/log" 2>/dev/null
    rm -rf "$d"
}
httab() { "$TMUX_REAL" -L "$HT" display-message -p -c "$htc" -t s: \
        '#{E:window-status-current-format}' 2>/dev/null | plain
}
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
    # av_mk's pane: the screen cleared, the job marker of session $1 drawn as a worker's status
    # line draws it (none for ""), then text $5, wait-for channel $2 signalled through tmux $4,
    # then $3 runs.
    cat > "$AVREC/np" <<'AVNPEOF'
printf '\033[H\033[2J'
[ -z "$1" ] || printf '\033]8;;cockpit-job:%s\033\\\302\267\033]8;;\033\\' "$1"
[ -z "$5" ] || printf '%s' "$5"
"$4" wait-for -S "$2"
exec -a "$3" sleep 300
AVNPEOF
}
av_tickn() { grep -cE '(^| )display-message -p %s.#\{@cockpit_bg_poll\}' "$1"; }
av_said() { av_tm show-messages 2>/dev/null | grep -v ' command: ' | grep -c "cannot poll: $1"; }
av_sent() { grep -cF -- "display-message -l tmux-cockpit: the agent view cannot poll: $2" "$1"; }
av_wait() {                   # av_wait '<test command>': polls it up to 30s, the box may be loaded
    local i; for i in $(seq 1 300); do eval "$1" && return 0; sleep 0.1; done; return 1
}
av_gone() {                   # av_gone <pid>: dead; no pid, or no /proc entry to read, is not gone
    # A killed process whose reaper is slow stays a zombie, and kill -0 succeeds on it. Counted
    # as gone here on the hypothesis that one reaper stall made four runs miss at once (#386).
    [ -n "${1:-}" ] || return 1
    kill -0 "$1" 2>/dev/null || return 0
    local st; st=$(cat "/proc/$1/stat" 2>/dev/null) || return 1
    st=${st##*) }; [ "${st:0:1}" = Z ]
}
av_kill() {                   # av_kill <pid>: SIGKILL a poller of ours, and the sleep it waits in
    # A red row's poller was SIGKILLed alone, and its `sleep 3600` lived on (#613). Bash reaps a
    # job that exits on its own during any later command, and its pid can then be handed on: the
    # poller is signalled only while it is still this shell's child (AGENTS.md: never signal an
    # unverified pid). Not here (no /proc): left alone. It is stopped first, and read
    # once it shows stopped, so it starts no child while they are read. Each child is killed only
    # if it is still the process that was read: the same pid with the same start time.
    local k kids="" me=$BASHPID pp i
    pp=$(awk '{sub(/.*\) /, ""); print $2}' "/proc/$1/stat" 2>/dev/null)
    [ "${pp// /}" = "$me" ] || return 0
    kill -STOP "$1" 2>/dev/null
    for i in $(seq 1 100); do
        pp=$(awk '{sub(/.*\) /, ""); print $1}' "/proc/$1/stat" 2>/dev/null)
        case "$pp" in T|t|"") break ;; esac
        sleep 0.01
    done
    for k in $(pgrep -P "$1" 2>/dev/null); do
        kids="$kids $k:$(awk '{sub(/.*\) /, ""); print $20}' "/proc/$k/stat" 2>/dev/null)"
    done
    kill -9 "$1" 2>/dev/null
    for k in $kids; do
        [ "${k#*:}" != "" ] || continue
        [ "$(awk '{sub(/.*\) /, ""); print $20}' "/proc/${k%%:*}/stat" 2>/dev/null)" = "${k#*:}" ] \
            && kill -9 "${k%%:*}" 2>/dev/null
    done
    return 0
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
av_bg() {                     # av_bg <script> [args] -> "<rc> <tmux calls>", payload on stdin
    : > "$AVLOG"
    env -u TMUX -u TMUX_PANE CLAUDE_CODE_SESSION_KIND=bg CLAUDE_JOB_DIR="$AVREC/job" \
        PATH="$AVREC:$PATH" \
        XDG_STATE_HOME="$AVREC/state" "$@" >/dev/null 2>&1
    printf '%s %s' "$?" "$(wc -l < "$AVLOG" | tr -d ' ')"
}
avctx() {                     # avctx [args]: agent-context in a worker, the payload on stdin
    : > "$AVLOG"
    env -u TMUX -u TMUX_PANE CLAUDE_JOB_DIR="$AVREC/job" PATH="$AVREC:$PATH" \
        XDG_STATE_HOME="$AVREC/state" "$DIR/scripts/agent-context" "$@" 2>/dev/null
}
avgate() {                    # avgate [NAME=value...]: agent-context, "<its line>|<tmux calls>"
    : > "$AVLOG"
    avout=$(feed "$AVCTX" env -u TMUX -u TMUX_PANE -u CLAUDE_JOB_DIR \
        PATH="$AVREC:$PATH" XDG_STATE_HOME="$AVREC/state" "$@" "$DIR/scripts/agent-context" \
        2>/dev/null)
    printf '%s|%s' "$avout" "$(wc -l < "$AVLOG" | tr -d ' ')"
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
avo()   { av_tm show-option -pqv -t "${2:-$AVP}" "$1"; }
av_once() {                   # av_once <fixture.json> [env NAME=value...]: one poll, its exit code
    local j=$1; shift
    env -u TMUX_PANE -u CLAUDE_CODE_SESSION_KIND TMUX="$AVT" PATH="$AVBIN:$PATH" \
        AV_JSON="$AVF/$j" "$@" timeout 20 "$COCKPIT_TUI_BIN" poll --once \
            </dev/null >/dev/null 2>&1
    echo $?
}
av_row() {                    # av_row <name> <fixture> <state before> <want state> <want msg>
    if [ "$3" = needs-input ]; then av_tm set-option -p -t "$AVP" @panestate_msg "stale ask"
    else av_tm set-option -pu -t "$AVP" @panestate_msg; fi
    if [ -n "$3" ]; then av_tm set-option -p -t "$AVP" @panestate "$3"
    else av_tm set-option -pu -t "$AVP" @panestate; fi
    av_once "$2" >/dev/null
    is "$1" "$4|$5" "$(avo @panestate)|$(avo @panestate_msg)"
}
av_min() {                    # av_min <PATH dir>: a poll with only that PATH -> "<rc> <state>"
    env -u TMUX_PANE TMUX="$AVT" PATH="$1" AV_JSON="$AVF/blocked.json" \
        "$COCKPIT_TUI_BIN" poll --once </dev/null >/dev/null 2>&1
    printf '%s %s' "$?" "$(avo @panestate)"
}
avk_note() {                  # <operation> <task id> <status>: one queue line in the transcript
    printf '{"type":"queue-operation","operation":"%s","timestamp":"t","sessionId":"s1","content":"<task-notification>\\n<task-id>%s</task-id>\\n<status>%s</status>\\n</task-notification>"}\n' \
        "$1" "$2" "$3" >> "$AVKT"; }
avk_held() {                  # <state>: as a held Stop of shell b1 and monitor m1 left the pane
    : > "$AVKT"
    av_tm set-option -p -t "$AVP" @panestate "$1" \; set-option -p -t "$AVP" @cockpit_bg 2 \
        \; set-option -p -t "$AVP" @cockpit_bg_ids b1.m1; }
avk_is() {                    # <name> <want state|count|ids> [fresh]: one poll, then the pane
    # the poller waits for a transcript unwritten 5 s, so the lines are dated 10 s back, and a
    # fresh one a minute ahead, which no slow run ages past the wait
    local at=-10; [ "${3:-}" = fresh ] && at=60
    touch -d "@$(( $(date +%s) + at ))" "$AVKT"
    av_once none.json CLAUDE_CONFIG_DIR="$AVKC" COCKPIT_LOG="$AVKL" >/dev/null
    is "$1" "$2" "$(avo @panestate)|$(avo @cockpit_bg)|$(avo @cockpit_bg_ids)"; }
avk_hook() {                  # <verb> <payload>: one hook on the pane, through agent-state
    feed "$2"$'\n' env HOME="$HOME" CLAUDE_CONFIG_DIR="$AVKC" TMUX="$AVT" TMUX_PANE="$AVP" \
        "$DIR/scripts/agent-state" "$1" >/dev/null 2>&1; }
avk_stop() {                  # <task json|""> [buffer]: a prompt, then a Stop that lists shell b1
    # and the task, with a review queued in the buffer between the two. The ids an earlier row set
    # by hand go first, so a tree whose hooks never touch them starts each row the same.
    av_tm set-option -pu -t "$AVP" @cockpit_bg_ids
    avk_hook session '{"session_id":"s1","hook_event_name":"UserPromptSubmit","prompt":"go"}'
    if [ -n "${2:-}" ]; then
        printf 'Code review from the human\n\nAVKQ\n' | av_tm load-buffer -b "$2" -
        av_tm set-option -p -t "$AVP" @cockpit_review_queued "$2"
    fi
    avk_hook sub-reconcile '{"session_id":"s1","hook_event_name":"Stop","stop_hook_active":false,'\
'"background_tasks":[{"id":"b1","type":"shell","status":"running"}'"${1:+,$1}"']}'
    : > "$AVKT"; av_tm set-option -p -t "$AVP" @cockpit_transcript "$AVKT"; }
av_mk() {                     # av_mk <sid|""> [command] [pane] [text]
    local p=${3:-} c
    AVMKN=$((${AVMKN:-0} + 1))
    c="exec bash $(tq "$AVREC/np") $(tq "$1") avmk$BASHPID-$AVMKN $(tq "${2:-claude}")"
    c="$c $(tq "$TMUX_REAL") $(tq "${4:-}")"
    if [ -n "$p" ]; then av_tm respawn-pane -k -t "$p" "$c"
    else p=$(av_tm new-window -d -c "$AVWD" -P -F '#{pane_id}' "$c"); fi
    timeout 10 "$TMUX_REAL" -L "$AV" wait-for "avmk$BASHPID-$AVMKN"
    printf '%s' "$p"
}
av_bindrow() {                # av_bindrow <label> <command> <want>
    local p
    p=$(av_mk s-aa "$2")
    av_once bind.json >/dev/null
    is "$1" "$3" "$(printf '%s|%s|%s' "$(avo @cockpit_job "$p")" \
        "$(avo @cockpit_job_name "$p")" "$(avo @panestate "$p")")"
    av_tm kill-pane -t "$p"
}
avj() {                       # avj <pane>: "<job>|<job name>|<state>|<ask>"
    printf '%s|%s|%s|%s' "$(avo @cockpit_job "$1")" "$(avo @cockpit_job_name "$1")" \
        "$(avo @panestate "$1")" "$(avo @panestate_msg "$1")"
}
av_bind() { av_once bind.json >/dev/null; }
av_case() {                   # av_case <label> <sid|""> <want> [command] [title]
    local p; p=$(av_mk "$2" "${4:-claude}")
    [ -z "${5:-}" ] || av_tm select-pane -t "$p" -T "$5"
    av_once bind.json AV_JSON="$AVREC/named.json" >/dev/null
    is "$1" "$3" "$(avj "$p")"
    av_tm kill-pane -t "$p"
}
av_fg() {                     # av_fg <pane> <notification type> [message]: a hook of that session
    feed "$(printf '{"notification_type":"%s","message":"%s"}' "$2" "${3:-}")" \
        env TMUX="$AVT" TMUX_PANE="$1" PATH="$AVBIN:$PATH" \
            "$DIR/scripts/agent-state" notify >/dev/null 2>&1
}
av_fgoff() {                  # av_fgoff <pane> <event>: that session's off, session's hook at
    # SessionStart and sub-end's at SessionEnd (#2112)
    local v=sub-end; [ "$2" != SessionStart ] || v=session
    feed "$(printf '{"session_id":"s","cwd":"/x","hook_event_name":"%s","source":"startup"}' "$2")" \
        env TMUX="$AVT" TMUX_PANE="$1" PATH="$AVBIN:$PATH" \
            "$DIR/scripts/agent-state" "$v" >/dev/null 2>&1
}
av_fgst() {                   # av_fgst <pane> <verb>: that session's state hook
    env TMUX="$AVT" TMUX_PANE="$1" PATH="$AVBIN:$PATH" "$DIR/scripts/agent-state" "$2" \
        </dev/null >/dev/null 2>&1
}
avjs() {                      # avjs <pane>: "<job>|<job name>|<job session>"
    printf '%s|%s|%s' "$(avo @cockpit_job "$1")" "$(avo @cockpit_job_name "$1")" \
        "$(avo @cockpit_job_session "$1")"
}
av_nth() {                    # av_nth <N>: one poll whose screens show their markers from scan N on
    echo 0 > "$AVNTH/caps"; echo "$1" > "$AVNTH/from"
    av_once bind.json PATH="$AVNTH:$AVBIN:$PATH" >/dev/null
}
av_scans() { printf '%s|' "$(cat "$AVNTH/caps")"; }
jc_tm() { "$TMUX_REAL" -L "$JCS" "$@"; }
jc_bound() {                  # the pane as a bind left it
    jc_tm set -p -t "$JCP" @cockpit_job aa \; set -p -t "$JCP" @cockpit_job_name alpha \
        \; set -p -t "$JCP" @cockpit_job_state running \
        \; set -p -t "$JCP" @cockpit_job_session s-aa
}
jc_jobs() {                   # "<job>|<name>|<state>|<session>"
    jc_tm display -p -t "$JCP" \
        '#{@cockpit_job}|#{@cockpit_job_name}|#{@cockpit_job_state}|#{@cockpit_job_session}'
}
jc_poll() {                   # [J]: one poll, the unbind's call armed at J
    [ -z "${1:-}" ] || printf '%s\n' "$1" > "$JCD/cutj"
    env -u TMUX_PANE -u CLAUDE_CODE_SESSION_KIND -u CLAUDE_CONFIG_DIR \
        TMUX="$SOCKDIR/$JCS,0,0" PATH="$JCD/bin:$AVBIN:$PATH" AV_JSON="$AVF/bind.json" \
        "$COCKPIT_TUI_BIN" poll --once </dev/null >/dev/null 2>&1
    rm -f "$JCD/cutj"
    jc_tm list-panes -a -F '#{pane_id}' >/dev/null        # reads the disarm
}
av_st() {
    env -u TMUX_PANE TMUX="$AVT" "$DIR/scripts/agent-state" "$@" </dev/null >/dev/null 2>&1
}
echo "== agent-view: agent_needs_input / agent_completed mark the pane, start one poller (#174) =="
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
av_runs() { grep -c '^-u run-shell -b ' "$AVLOG"; }
av_polls() { polls_on "$AV" /proc/[0-9]*; }   # live poller processes on this server
av_published() {              # the published pid is a live poller
    local p; p=$(av_tm show-option -gqv @cockpit_poll_pid)
    [ -n "$p" ] && [ "$(cat "/proc/$p/comm" 2>/dev/null)" = cockpit-poll ]
}
av_hook permission_prompt
is "an ordinary permission prompt is not an agent view: no mark, no poller" "|0" \
   "$(avo @cockpit_agentview)|$(av_runs)"
is "a foreground hook marks the pane as its session's (#448)" "yes" \
   "$([ -n "$(avo @cockpit_fg)" ] && echo yes || echo no)"
av_tm set-option -pu -t "$AVP" @panestate
av_hook agent_completed
is "agent_completed marks the pane" "1" "$(avo @cockpit_agentview)"
is "...and it is no foreground session's pane any more: the agent view relays for it" "" \
   "$(avo @cockpit_fg)"
is "...writes no state of its own" "" "$(avo @panestate)"
is "...and starts the poller, once" "1" "$(av_runs)"
av_wait av_published
is "the poller publishes its own pid, verified by name" "yes" \
   "$(av_published && echo yes || echo no)"
av_hook agent_needs_input
is "agent_needs_input keeps today's write: needs-input and its text" "needs-input m1" \
   "$(avo @panestate) $(avo @panestate_msg)"
is "a second notification with a live poller starts none" "0" "$(av_runs)"
# #2112: the hook's one read, its one call of the text, the mark and needs-input, then the start's
# read of the slot, counted by the \036 as the hook's read holds a newline.
is "...the hook costs three tmux calls (its read + its call + the slot's read)" "3" \
   "$(tr -cd '\036' < "$AVLOG" | wc -c | tr -d ' ')"
is "...and exactly one poller is running" "1" "$(av_polls)"
AVPOLLPID=$(av_tm show-option -gqv @cockpit_poll_pid)
is "the poller is sent a TERM, its pid checked at the kill (#1213)" "" \
   "$(av_term "$AVPOLLPID" "$AV")"
av_wait '[ -z "$(av_tm show-option -gqv @cockpit_poll_pid)" ]'
is "SIGTERM unpublishes the poller's pid" "" "$(av_tm show-option -gqv @cockpit_poll_pid)"
# A published pid that is not a poller is not trusted, and not signalled.
sleep 300 & AVSLEEP=$!; AVSLEEPS=$(pid_start "$AVSLEEP")
av_tm set-option -g @cockpit_poll_pid "$AVSLEEP"
av_hook agent_needs_input
is "a stale pid naming another process is not trusted: a poller starts" "1" "$(av_runs)"
av_wait av_published
is "...and takes the publication over" "yes" \
   "$([ "$(av_tm show-option -gqv @cockpit_poll_pid)" != "$AVSLEEP" ] \
        && av_published && echo yes || echo no)"
is "...and the other process was never signalled" "yes" \
   "$(kill -0 "$AVSLEEP" 2>/dev/null && echo yes || echo no)"
pid_sig TERM "$AVSLEEP" "$AVSLEEPS" >/dev/null; wait "$AVSLEEP" 2>/dev/null
is "...which is sent a TERM, its pid checked at the kill (#1213)" "" \
   "$(av_term "$(av_tm show-option -gqv @cockpit_poll_pid)" "$AV")"
av_wait '[ -z "$(av_tm show-option -gqv @cockpit_poll_pid)" ]'
is "...and unpublishes" "" "$(av_tm show-option -gqv @cockpit_poll_pid)"
# off means never: no mark, no poller; the needs-input write is today's.
av_tm set-option -g @cockpit_bg_poll off
av_tm set-option -pu -t "$AVP" @cockpit_agentview
av_hook agent_needs_input
is "@cockpit_bg_poll off: no mark and no poller" "|0|needs-input" \
   "$(avo @cockpit_agentview)|$(av_runs)|$(avo @panestate)"
av_tm kill-server >/dev/null 2>&1
fi

av_tc() {                     # <pid> -> its comm, or nothing
    local c=""; [ -r "/proc/$1/comm" ] && read -r c 2>/dev/null < "/proc/$1/comm"; echo "$c"
}
av_tst() { awk '{sub(/.*\) /, ""); print $1}' "/proc/$1/stat" 2>/dev/null; }
av_tpend() {                  # <pid> -> 1 if a TERM (bit 14, 0x4000) is pending for it, else 0
    awk '/^(ShdPnd|SigPnd):/ { c = substr($2, 13, 1); if (c != "" && index("4567cdef", c)) t = 1 }
         END { print t + 0 }' "/proc/$1/status" 2>/dev/null
}
sq_tbit() {
    awk -v f="^($2):" '$0 ~ f { c = substr($2, 13, 1); if (c != "" && index("4567cdef", c)) t = 1 }
         END { print t + 0 }' "/proc/$1/status" 2>/dev/null
}
sq_pend() { sq_tbit "$1" 'ShdPnd|SigPnd'; }   # <pid> -> 1 if a TERM is pending for it, else 0
sq_at() {
    local x="not exec'd"
    case $(tr '\0' ' ' 2>/dev/null < "/proc/$1/cmdline") in *"read -r _ <"*) x="exec'd" ;; esac
    printf 'TERM blocked %s, caught %s, ignored %s, %s' "$(sq_tbit "$1" SigBlk)" \
        "$(sq_tbit "$1" SigCgt)" "$(sq_tbit "$1" SigIgn)" "$x"
}
sq_st() { awk '{sub(/.*\) /, ""); print $1}' "/proc/$1/stat" 2>/dev/null; }
sq_c() {                      # <pid> -> its comm, or nothing
    local c=""; [ -r "/proc/$1/comm" ] && read -r c 2>/dev/null < "/proc/$1/comm"; echo "$c"
}
sq_gone() { [ -e "/proc/$SQR" ] || echo gone; }
sq_f22() { awk '{ sub(/.*\) /, ""); print $20 }' "/proc/$1/stat" 2>/dev/null; }
av_start() {                  # a poller outside the hook path; its pid in AVPID
    "${AVDFL[@]}" -u TMUX_PANE TMUX="$AVT" PATH="$AVBIN:$PATH" AV_JSON="$AVF/done.json" \
        "$COCKPIT_TUI_BIN" poll </dev/null >/dev/null 2>&1 &
    AVPID=$!; AVPS=$(pid_start "$AVPID")
}
av_pub() { av_tm show-option -gqv @cockpit_poll_pid; }
av_nst() { awk '{sub(/.*\) /, ""); print $1, $20}' "/proc/$1/stat" 2>/dev/null; }
av_plain() {                  # av_plain <verb> [args]: a hook of the pane's own session, fed
    # AVPAY_PLAIN, else a permission prompt
    local p='{"notification_type":"permission_prompt","message":"Claude needs your permission"}'
    [ -z "${AVPAY_PLAIN:-}" ] || p=$AVPAY_PLAIN
    : > "$AVLOG"
    feed "$p" env TMUX="$AVT" TMUX_PANE="$AVP" PATH="$AVREC:$PATH" \
        "$DIR/scripts/agent-state" "$@" >/dev/null 2>&1
}
av_startx() {                 # av_startx [NAME=value...]: a poller of our own; pid in AVPID
    env -u TMUX_PANE TMUX="$AVT" PATH="$AVBIN:$PATH" AV_JSON="$AVF/done.json" "$@" \
        "$COCKPIT_TUI_BIN" poll </dev/null >/dev/null 2>&1 &
    AVPID=$!; AVPS=$(pid_start "$AVPID")
}
av_pub() { av_tm show-option -gqv @cockpit_poll_pid; }
av_reap() {                   # av_reap <pid>: 0 if it left by itself; else kills it and returns 1
    local rc=0
    av_wait "av_gone $1" || { rc=1; av_kill "$1" 2>/dev/null; }
    wait "$1" 2>/dev/null
    return $rc
}
av_alive_count() {
    local n=0; av_gone "$AVA" || n=$((n + 1)); av_gone "$AVB" || n=$((n + 1)); echo "$n"
}
av_pub() { av_tm show-option -gqv @cockpit_poll_pid; }
av_runs() { grep -c '^-u run-shell -b ' "$AVLOG"; }
av_reads() { wc -l < "$AVCLOG" | tr -d ' '; }
av_ticks() { av_tickn "$AVTRACE"; }
av_sweep() {                  # av_sweep [env...]: the sweep a window event or the load runs
    : > "$AVLOG"
    env -u COCKPIT_NO_AUTOSTART -u TMUX_PANE "$@" TMUX="$AVT" PATH="$AVREC:$AVBIN:$PATH" \
        "$DIR/scripts/agent-state" sweep </dev/null >/dev/null 2>&1
}
av_after() {                  # av_after <n>: n more ticks of the counted poller have run
    local t0; t0=$(av_ticks); av_wait "[ \$(av_ticks) -ge $((t0 + $1)) ]"
}
av_published() {
    local p; p=$(av_pub)
    [ -n "$p" ] && [ "$(cat "/proc/$p/comm" 2>/dev/null)" = cockpit-poll ]
}
wk_poke() {                   # <state folder>: one poke, its exit status
    XDG_STATE_HOME="$1" timeout 5 "$COCKPIT_TUI_BIN" poke </dev/null >/dev/null 2>&1
}
wk_ticks() { av_tickn "$WKTR"; }
wk_holds() {                  # <pid>: one of its fds is the poller's FIFO
    local f; for f in /proc/"$1"/fd/*; do [ "$WK/$WKSP.0" -ef "$f" ] && return 0; done; return 1
}
wk_mkfifo() { mkdir -p "${1%/*}" && mkfifo -m 600 "$1"; }
wk_start() {                  # wk_start [NAME=value...]: a poller on WKS, no trace; pid in WKQ,
    # start in WKQS
    env -u TMUX_PANE TMUX="$AVT" XDG_STATE_HOME="$WKS" PATH="$AVBIN:$PATH" \
        AV_JSON="$AVF/bind.json" "${AVDFL[@]}" "$@" "$COCKPIT_TUI_BIN" poll \
        </dev/null >/dev/null 2>&1 &
    WKQ=$!; WKQS=$(pid_start "$WKQ")
}
wk_stop() { pid_sig TERM "$WKQ" "$WKQS" >/dev/null; av_wait "av_gone $WKQ" || av_kill "$WKQ"
    wait "$WKQ" 2>/dev/null; }
wk_said() { av_tm show-messages 2>/dev/null | grep -v ' command: ' | grep -cF -- "$1"; }
wk_panes() {
    local p
    printf '%s|%s' "$(av_tm list-panes -a -F '#{pane_in_mode}' | sort -u | paste -sd,)" "$(
        for p in $(av_tm list-panes -a -F '#{pane_id}'); do av_tm capture-pane -p -M -t "$p"
        done | grep -c returned)"
}
wk_unmode() {
    local p
    for p in $(av_tm list-panes -a -F '#{pane_id}'); do
        av_tm send-keys -X -t "$p" cancel >/dev/null 2>&1
        av_tm clear-history -t "$p" >/dev/null 2>&1
    done
}
hw_hook() {                   # <verb> <state folder> [event] [pane]: a worker's hook, "<rc> <tmux calls>"
    : > "$AVLOG"
    feed "$(printf '{"session_id":"s1"%s}' "${3:+,\"hook_event_name\":\"$3\"}")"$'\n' \
        env -u TMUX -u TMUX_PANE -u CLAUDE_CODE_SUBPROCESS_ENV_SCRUB \
            CLAUDE_JOB_DIR="$AVREC/job" PATH="$AVREC:$PATH" XDG_STATE_HOME="$2" \
            "$DIR/scripts/agent-state" "$1" "${@:4}" >/dev/null 2>"$HWE"
    printf '%s %s' "$?" "$(wc -l < "$AVLOG" | tr -d ' ')"
}
hw_bytes() { timeout 1 cat <&8 | wc -c | tr -d ' '; }   # what waits in the FIFO, in 1 s
av_path() {                   # av_path <dir> <claude|no>: a PATH of just what it needs
    local c
    for c in env bash timeout sleep cat; do ln -s "$(command -v $c)" "$1/$c"; done
    ln -s "$TMUX_REAL" "$1/tmux"
    [ "$2" = claude ] && ln -s "$AVF/claude" "$1/claude"
    return 0
}
av_err() {                    # av_err <PATH dir> <fixture> [env...] -> @cockpit_poll_err
    local pdir=$1 j=$2; shift 2
    env -u TMUX_PANE TMUX="$AVT" PATH="$pdir" AV_JSON="$AVF/$j" "$@" \
        "$COCKPIT_TUI_BIN" poll --once </dev/null >/dev/null 2>&1
    av_tm show-option -gqv @cockpit_poll_err
}
av_unseen_sweep() {
    av_tm set-option -g @cockpit_bg_poll off
    env -u COCKPIT_NO_AUTOSTART -u TMUX_PANE TMUX="$AVT" PATH="$AVREC:$AVBIN:$PATH" \
        "$DIR/scripts/agent-state" sweep </dev/null >/dev/null 2>&1
    av_tm set-option -gu @cockpit_bg_poll
}
av_cause_gone() {             # av_cause_gone <mark> <other mark> <message>
    local q o r
    q=$(av_tm new-window -d -P -F '#{pane_id}' -c "$AVWD" 'sleep 300')
    o=$(av_tm new-window -d -P -F '#{pane_id}' -c "$AVWD" 'sleep 300')
    av_tm set-option -p -t "$q" @cockpit_cfg_unseen "$1" \; \
        set-option -p -t "$o" @cockpit_cfg_unseen "$2" \; set-option -g @cockpit_poll_err "$3"
    av_unseen_sweep; r=$(av_tm show-option -gqv @cockpit_poll_err)
    av_tm kill-pane -t "$q"; av_unseen_sweep
    printf '%s|%s\n' "$r" "$(av_tm show-option -gqv @cockpit_poll_err)"
    av_tm kill-pane -t "$o" \; set-option -gu @cockpit_poll_err
}
av_nopoll() {                 # <tmux> <text>: a poller on it, "<rc>|<slot>|<option>|<said>|<stderr>"
    local n0 o rc
    av_tm set-option -gu @cockpit_poll_err \; set-option -gu @cockpit_poll_pid
    n0=$(av_said "$2")
    o=$(env -u TMUX_PANE TMUX="$AVT" PATH="$AVE3" AV_JSON="$AVF/done.json" COCKPIT_TMUX="$1" \
        timeout 5 "$COCKPIT_TUI_BIN" poll </dev/null 2>&1); rc=$?
    printf '%s|%s|%s|%s|%s' "$rc" "$(av_tm show-option -gqv @cockpit_poll_pid)" \
        "$(av_tm show-option -gqv @cockpit_poll_err)" "$(($(av_said "$2") - n0))" "$o"
}
av_late() {                   # av_late [plan line...]: a poller on that tmux; sets AVCP AVCPS
    : > "$AVSL/lp"; : > "$AVSL/slow"; : > "$AVSL/plan"; : > "$AVHF/claude.log"
    [ $# = 0 ] || printf '%s\n' "$@" > "$AVSL/plan"
    av_tm set-option -gu @cockpit_poll_err \; set-option -gu @cockpit_poll_pid \; \
        set-option -g @cockpit_bg_poll 1
    env -u TMUX_PANE TMUX="$AVT" PATH="$AVE3" AV_JSON="$AVF/done.json" COCKPIT_TMUX="$AVSL/tmux" \
        AV_CLAUDELOG="$AVHF/claude.log" "$COCKPIT_TUI_BIN" poll </dev/null >/dev/null 2>&1 &
    AVCP=$!; AVCPS=$(pid_start "$AVCP")
}
av_lives() {                  # "own" while the slot holds the poller, then "live" while it runs
    [ "$(av_tm show-option -gqv @cockpit_poll_pid)" = "$AVCP" ] && printf own || printf other
    av_gone "$AVCP" && printf '|gone' || printf '|live'
}
av_lend() {                   # TERMs the poller and waits for it to go
    pid_sig TERM "$AVCP" "$AVCPS" >/dev/null
    av_wait "av_gone $AVCP" || av_kill "$AVCP"; wait "$AVCP" 2>/dev/null
}
av_marks() { [ "$(wc -l < "$AVSL/slow")" -ge "$1" ] && [ "$(wc -l < "$AVSL/lp")" -ge "$2" ]; }
av_ival() {                   # a poller on the interval tmux; sets AVCP AVCPS
    av_tm set-option -gu @cockpit_poll_err \; set-option -gu @cockpit_poll_pid \; \
        set-option -g @cockpit_bg_poll 1
    env -u TMUX_PANE TMUX="$AVT" PATH="$AVE3" AV_JSON="$AVF/done.json" COCKPIT_TMUX="$AVIV/tmux" \
        AV_CLAUDELOG="$AVHF/claude.log" "$COCKPIT_TUI_BIN" poll </dev/null >/dev/null 2>&1 &
    AVCP=$!; AVCPS=$(pid_start "$AVCP")
}
av_twin() {                   # <why> <held> <cmd...>: "<option after> <messages said>"
    local why=$1 held=$2 n0 v; shift 2
    if [ -n "$held" ]; then av_tm set-option -g @cockpit_poll_err "$held"
    else av_tm set-option -gu @cockpit_poll_err; fi
    n0=$(av_said "$why")
    "$@" </dev/null >/dev/null 2>&1
    v=$(av_tm show-option -gqv @cockpit_poll_err)
    case $v in "$why") v=own ;; "$held") v=held ;; esac
    printf '%s %s' "$v" "$(($(av_said "$why") - n0))"
}
av_twins() {                  # <why> <cmd...>: av_twin with its own text, another's, and none
    local why=$1; shift
    printf '%s,%s,%s' "$(av_twin "$why" "$why" "$@")" \
        "$(av_twin "$why" "a message another writer left" "$@")" "$(av_twin "$why" "" "$@")"
}
ds_shell() {
    ( . "$DIR/scripts/lib/git.sh"
      local d=$1 n
      local -a q=(-c core.quotePath=false) o=(--no-color --no-ext-diff --no-textconv \
          --ignore-submodules=dirty -M --numstat)
      n=$(git -C "$d" "${q[@]}" ls-files -o --exclude-standard -z | tr -cd '\0' | wc -c)
      if git -C "$d" rev-parse --verify -q HEAD >/dev/null; then
          git -C "$d" "${q[@]}" diff "${o[@]}" HEAD
      else
          git -C "$d" "${q[@]}" diff "${o[@]}" --cached; git -C "$d" "${q[@]}" diff "${o[@]}"
      fi |
          awk -F'\t' -v n="$n" \
          '$1 != "" {rows++; a += ($1 ~ /^[0-9]+$/) ? $1 : 0; d += ($2 ~ /^[0-9]+$/) ? $2 : 0}
              END {pm = (rows || n) ? sprintf("+%d -%d", a, d) : "clean"; if (n) pm = pm "  ?" n " new"
                   printf "%d\t%d\t%d\t%s\n", a, d, n, pm}' ) 2>/dev/null
}
gs_argv() { ( PATH="$GD/bin:$PATH"; . "$DIR/scripts/lib/git.sh"; git -C "$GD/r" "$@" ); }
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
sp_run() {      # the subcommand of each git call one diffstat of the repo made, space-joined
    rm -f "$SPD/calls"
    PATH="$SPD/bin:$PATH" "$COCKPIT_TUI_BIN" diffstat "$SPD/repo" >/dev/null 2>&1
    awk '{ for (i = 1; i <= NF; i++)
             if ($i ~ /^(config|status|rev-parse|ls-files|add|diff|hash-object)$/) { print $i; next } }' \
        "$SPD/calls" | paste -sd' '
}
sp_diff() { grep -o -- ' -- .*' "$SPD/calls" | sed 's/^ //'; }   # the diff's pathspec
sp_out() { PATH="$SPD/bin:$PATH" "$COCKPIT_TUI_BIN" diffstat "$SPD/repo" 2>/dev/null; }   # its line
echo "== tmux-review: approve keeps out of every gitlink, in a private temp dir (#441) =="
# ^A's approve() had tree_diff's two flaws (#434, #435): an add -A that ran
# status in every gitlink's repo, and a mktemp index cp wrote through. The
# checkpoint it records must not move: ap_oracle runs the old steps, add -A on
# a copy of the index then write-tree, and the ref must name that same tree.
ap_run() {                    # <dir>: approve's status, in a fresh bash
    bash -c '. "$1/git.sh"; . "$1/review-diff.sh"; approve "$2"; echo "$?"' \
        _ "$DIR/scripts/lib" "$1" 2>/dev/null
}
ap_oracle() {                 # <repo root>: the tree the old approve recorded
    local i; i=$(mktmpf); cp -p -- "$1/.git/index" "$i"
    GIT_INDEX_FILE=$i git -C "$1" add -A >/dev/null 2>&1 \
        && GIT_INDEX_FILE=$i git -C "$1" write-tree
    rm -f -- "$i"
}
ap_ref() { git -C "$1" rev-parse -q --verify refs/cockpit/reviewed/main 2>/dev/null; }
ap_unref() { git -C "$1" update-ref -d refs/cockpit/reviewed/main 2>/dev/null; }
GD=$(mktmpd); mkdir "$GD/tmp" "$GD/bin"
( cd "$GD" || exit
  export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e
  git init -q -b main p && cd p && printf 'a\n' > a && printf 'g\n' > gone
  mkdir d && printf 'x\n' > d/x && git add -A && git commit -q -m one
  printf 'b\n' >> a && rm gone && printf 'n\n' > d/n ) >/dev/null 2>&1
is "no gitlinks: approve exits 0" "0" "$(TMPDIR="$GD/tmp" ap_run "$GD/p")"
is "and records the old approve's tree, byte for byte" "$(ap_oracle "$GD/p")" "$(ap_ref "$GD/p")"
is "and leaves nothing in TMPDIR" "" "$(ls -A "$GD/tmp")"
ap_unref "$GD/p"
is "a relative TMPDIR: the same tree" "0|$(ap_oracle "$GD/p")" \
   "$(cd "$GD" && TMPDIR=tmp ap_run "$GD/p")|$(ap_ref "$GD/p")"
is "and nothing left in it" "" "$(ls -A "$GD/tmp")"
ap_unref "$GD/p"
is "an empty dir argument fails, even from inside a repo, and writes no ref" "1|" \
   "$(cd "$GD/p" && ap_run "")|$(ap_ref "$GD/p")"
is "a dir that is not a repo fails and leaves nothing" "1|" \
   "$(TMPDIR="$GD/tmp" ap_run "$GD/tmp")|$(ls -A "$GD/tmp")"
cat > "$GD/bin/git" <<STUB
#!/usr/bin/env bash
case " \$* " in
    *" add "*) ls -ld "\$(dirname "\$GIT_INDEX_FILE")" | cut -c1-10 > "$GD/mode" ;;
esac
exec $(command -v git) "\$@"
STUB
chmod +x "$GD/bin/git"; chmod 755 "$GD/tmp"
PATH="$GD/bin:$PATH" TMPDIR="$GD/tmp" ap_run "$GD/p" >/dev/null
is "the index copy sits in a dir only the user can open" "drwx------" \
   "$(cat "$GD/mode" 2>/dev/null)"
# ds_subs's repo: a filter planted in a submodule and in an embedded repo at a
# non-UTF-8 path, proven live by plain git status, and a second submodule
# whose pointer moved.
is "a gitlink's planted clean filter fires under plain git status: both of them" "2" \
   "$(ds_subs "$GD")"
# The mktemp shim plays an agent that won the race: the dir it hands back
# already holds a symlink to the victim at one of approve's names, and so
# does the file it would hand back without -d.
for at in "index staged" pathspec gitlinks; do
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
done
is "the shim handed back its raced dir each time, and no other" "$GD/race" \
   "$(sort -u "$GD/race.log" 2>/dev/null)"
rm -rf "$GD/bin/mktemp" "$GD/race" "$GD/race.f" "$GD/race.log"; ap_unref "$GD/r"
ds_redirty 204001010000
is "approve exits 0 and runs no gitlink's clean filter" "0|" \
   "$(TMPDIR="$GD/tmp" ap_run "$GD/r")|$(ls "$GD" | grep '^PWNED')"
apsub=$(ap_ref "$GD/r")
is "the checkpoint holds the moved pointer" "$(git -C "$GD/r/bump" rev-parse HEAD)" \
   "$(git -C "$GD/r" rev-parse "$apsub:bump" 2>/dev/null)"
is "and is the old approve's tree, byte for byte" "$(ap_oracle "$GD/r")" "$apsub"
ap_unref "$GD/r"; ds_redirty 204101010000
is "approve from a subdir: the same tree, no filter run" "0|$apsub|" \
   "$(TMPDIR="$GD/tmp" ap_run "$GD/r/d")|$(ap_ref "$GD/r")|$(ls "$GD" | grep '^PWNED')"
ap_unref "$GD/r"; mv "$GD/r/bump" "$GD/bump.away"
is "a submodule dir gone: dropped from the checkpoint, as the old approve did" \
   "0|$(ap_oracle "$GD/r")" "$(ap_run "$GD/r")|$(ap_ref "$GD/r")"
ap_unref "$GD/r"; mv "$GD/bump.away" "$GD/r/bump"
# A skip-worktree gitlink, as a sparse checkout leaves one: add -A never
# touches it, dir there with its pointer moved or dir gone, and neither may
# approve.
git -C "$GD/r" update-index --skip-worktree bump
for at in there gone; do
    [ "$at" = there ] || mv "$GD/r/bump" "$GD/bump.away"
    is "a skip-worktree submodule, dir $at: the old approve's tree" \
       "0|$(ap_oracle "$GD/r")" "$(ap_run "$GD/r")|$(ap_ref "$GD/r")"
    ap_unref "$GD/r"
done
mv "$GD/bump.away" "$GD/r/bump"; git -C "$GD/r" update-index --no-skip-worktree bump
is "and nothing left in TMPDIR" "" "$(ls -A "$GD/tmp")"
# A list that never reaches its file: while ls-files writes $tmp/staged, the
# shim points AP_NAME beside it at AP_SINK. Each way approve fails, adds
# nothing and writes no ref; the shim logs every add it sees.
cat > "$GD/bin/git" <<STUB
#!/usr/bin/env bash
case " \$* " in
    *" ls-files "*) o=\$(readlink "/proc/\$\$/fd/1"); ln -s "\$AP_SINK" "\${o%/*}/\$AP_NAME" ;;
    *" add "*) echo add >> "$GD/adds" ;;
esac
exec $(command -v git) "\$@"
STUB
n=2042; printf 'keep\n' > "$GD/victim"
for row in pathspec:/dev/full pathspec:/dev/null pathspec:file \
           gitlinks:/dev/full gitlinks:/dev/null gitlinks:file; do
    ds_redirty "${n}01010000"; n=$((n + 1)); rm -f "$GD/adds"
    sink=${row#*:}; [ "$sink" != file ] || sink=$GD/victim
    is "the ${row%%:*} list sent to ${row#*:}: approve fails, adds nothing, writes no ref" "1|||" \
       "$(AP_NAME=${row%%:*} AP_SINK=$sink PATH="$GD/bin:$PATH" TMPDIR="$GD/tmp" ap_run "$GD/r"
          )|$(cat "$GD/adds" 2>/dev/null)|$(ap_ref "$GD/r")|$(ls "$GD" | grep '^PWNED')"
    ap_unref "$GD/r"
done
is "and the victim keeps its 5 bytes" "5" "$(wc -c < "$GD/victim")"
is "and a failed approve leaves nothing in TMPDIR" "" "$(ls -A "$GD/tmp")"
# The agent's index moves between the copy and the listing. The add runs on
# the copy, so the gitlink list must come from it too: the shim drops sub
# from the real index while the list is read, and sub is still in the copy.
cat > "$GD/bin/git" <<STUB
#!/usr/bin/env bash
case " \$* " in
    *" ls-files -s "*)
        env -u GIT_INDEX_FILE $(command -v git) -C "$GD/r" \$AP_RACE >/dev/null 2>&1 ;;
esac
exec $(command -v git) "\$@"
STUB
ds_redirty 205001010000
is "sub dropped from the real index mid-listing: approve runs no filter" "0|" \
   "$(AP_RACE="update-index --force-remove sub" PATH="$GD/bin:$PATH" ap_run "$GD/r"
      )|$(ls "$GD" | grep '^PWNED')"
git -C "$GD/r" reset -q -- sub; ap_unref "$GD/r"; ds_redirty 205101010000
is "and tree_diff runs none either" "" \
   "$(AP_RACE="update-index --force-remove sub" PATH="$GD/bin:$PATH" bash -c '. "$1/git.sh"
      . "$1/review-diff.sh"; tree_diff "$2" --numstat' _ "$DIR/scripts/lib" "$GD/r" >/dev/null 2>&1
      git -C "$GD/r" reset -q -- sub; ls "$GD" | grep '^PWNED')"
# The other way: an embedded repo staged while the list is read is untracked
# in the copy, and add -A records it at its HEAD, as the old approve did.
( cd "$GD/r" && git init -q -b main late && printf 'l\n' > late/l && git -C late add l \
  && git -C late -c user.name=t -c user.email=t@e commit -q -m l ) >/dev/null 2>&1
is "an embedded repo staged mid-listing: approve records it at its HEAD" \
   "0|$(git -C "$GD/r/late" rev-parse HEAD)" \
   "$(AP_RACE="add late" PATH="$GD/bin:$PATH" ap_run "$GD/r"
      )|$(r=$(ap_ref "$GD/r") && git -C "$GD/r" rev-parse "$r:late" 2>/dev/null)"
git -C "$GD/r" rm -q --cached late >/dev/null 2>&1; rm -rf "$GD/r/late"; ap_unref "$GD/r"
# Killed mid-add: the trap takes the whole temp dir. The add runs in a
# command substitution, so the shim TERMs approve's own shell by its pid.
cat > "$GD/bin/git" <<STUB
#!/usr/bin/env bash
case " \$* " in *" add "*) kill -TERM "\$AP_PID"; exit 0 ;; esac
exec $(command -v git) "\$@"
STUB
is "approve killed mid-add by a TERM: 143, its temp dir gone" "143|" \
   "$(PATH="$GD/bin:$PATH" TMPDIR="$GD/tmp" bash -c 'export AP_PID=$$; . "$1/git.sh"
      . "$1/review-diff.sh"; approve "$2"' _ "$DIR/scripts/lib" "$GD/p" >/dev/null 2>&1
      echo "$?")|$(ls -A "$GD/tmp")"
rm -rf "$GD"
unset -f ds_subs ds_redirty ap_run ap_oracle ap_ref ap_unref

pick_pane() {                 # [--fresh] <socket> <dir> <cols> <rows> <rows-text> [pick args...]
    local fresh='' sock d cols height text args
    [ "$1" = --fresh ] && { fresh=1; shift; }
    sock=$1 d=$2 cols=$3 height=$4 text=$5; shift 5
    args=; [ $# -eq 0 ] || args=$(printf '%q ' "$@")
    printf '%s' "$text" > "$d/rows"
    {
        printf '#!/bin/sh\nbin=$1; d=$2; shift 2\n'
        printf '"$bin" pick "$@" < "$d/rows" > "$d/out" 2> "$d/err"\n'
        printf 'echo $? > "$d/rc"\nexec sleep 30\n'
    } > "$d/run"
    chmod +x "$d/run"
    set -- -d -s t -x "$cols" -y "$height" "$d/run '$DIR/bin/cockpit-tui' '$d' $args"
    if [ -n "$fresh" ]; then fresh_server -L "$sock" -f /dev/null -- "$@"
    else "$TMUX_REAL" -L "$sock" -f /dev/null new-session "$@" >/dev/null 2>&1; fi
}
rsa_load() { # source the lib, copy the revdiff fixture to a fresh dir, set RSAD/RSAF
    # shellcheck disable=SC1090
    . "$DIR/scripts/lib/review-store.sh"; declare -gA STORE=()
    RSAD=$(mktmpd); RSAF="$RSAD/comments.md"
    cp "$DIR/tests/fixtures/store-adapter/${1:-revdiff.md}" "$RSAF"
}
pi_rs()  { XDG_STATE_HOME="$PISTATE" COCKPIT_TMUX="tmux -L $PI" "$COCKPIT_TUI_BIN" info --text \
        "${1:-$PIAP}" 2>&1
}
pk_i() { "$TMUX_REAL" -L "$PK" list-keys -T prefix 2>/dev/null | awk '$4=="i"'; }
po_has() {                    # <fixed string> -- polled, 5 s at most
    local n=0
    while [ "$n" -lt 50 ]; do
        "$TMUX_REAL" -L "$PO" capture-pane -p -t t:b | grep -qF -- "$1" && return 0
        sleep 0.1; n=$((n+1))
    done
    return 1
}
lb() { PATH="$LBD/bin:$PATH" env -u TMUX -u TMUX_PANE "$@"; }
lb_ask() {                    # <pane> -> what label_ask prints for it
    lb bash -c '. "$1/scripts/lib/label.sh" && label_ask "$2"' _ "$DIR" "$1" 2>/dev/null
}
echo "== cockpit-board: kill %N re-checks the pane's window id, kills the pane only (#301); request %N is unknown (#288) =="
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
    [ "\$(tmux display -p -t "\$2" '#{pane_id}' 2>/dev/null)" = "\$2" ] || exit 1
    printf 'lbl%s\n' "\${2#%}"; exit 0
fi
printf '%s\n' "\$*" >> "$KD/bargv"
[ "\${5:-}" = "" ] || cat "\$5" >> "$KD/bargv"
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
# The clock (#736) is inert until the rows at the end arm it.
cut_server "$KD" "$KV" -d -s t -x 120 -y 40 'exec sleep 3600'; KVCUT=$? KVWHY=$CUT_WHY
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
    # the second run's argv is `board --select %N --note <file>` and then the note
    sed -n '3,$p' "$KD/bargv"
}

V=$(kv_win vic-one); VW=$(kv_id "$V")
KVNOTE="✓ cockpit: killed lbl${V#%}"
is "kill %N with the shown pane and window ids kills the pane; the ✓ note names its label" \
    "$KVNOTE" "$(kv_run "kill $V" "$V $VW")"
is "and the pane is gone" "gone" "$(kv_alive "$V")"

# Two windows with one name, a pane moved from the first into the second between
# the confirm and the verb: the id the human confirmed no longer holds the pane,
# and the other window of that name must not die in its place.
A=$(kv_win claude); AW=$(kv_id "$A")
A2=$("$TMUX_REAL" -L "$KV" split-window -d -P -F '#{pane_id}' -t "$A" 'exec sleep 3600')
B=$(kv_win claude); BW=$(kv_id "$B")
"$TMUX_REAL" -L "$KV" join-pane -d -s "$A" -t "$B"
case "$(kv_run "kill $A" "$A $AW")" in
    "✕ cockpit: not killed: lbl${A#%} is not in the window you confirmed") \
            ok "a pane moved into a window of the same name is refused, naming it by its label" ;;
    *) bad "a pane moved into a window of the same name is refused, naming it by its label" \
            "✕ cockpit: not killed: lbl${A#%} is not in the window you confirmed" \
            "$(sed -n '3,$p' "$KD/bargv")" ;;
    esac
is "and nothing died: the first window's other pane, the moved pane, the other window" \
    "alive alive alive" \
   "$(kv_alive "$A2") $(kv_alive "$A") $(kv_alive "$B")"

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
# The whole note, not cut -c1-1: GNU cut counts bytes, and ✕ is three (#482).
is "and the board is told it was not killed, the pane by its label" \
    "✕ cockpit: not killed: lbl${C#%} left the window you confirmed or would not close" \
    "$(sed -n '3,$p' "$KD/bargv")"

# #2718: the listing after the kill comes back with the pane's row cut. A shim on PATH lets the
# kill through to nothing once and drops the pane's row from tmux's list, and the listing verb
# fails as it does for a cut it cannot read whole. The note says it cannot tell, by the label,
# and the log names no kill of it but the listing's words.
P=$(kv_win vic-cut); PW=$(kv_id "$P")
mkdir -p "$KD/cutshim"
{ printf '#!/bin/sh\nif [ "$1" = if-shell ] && [ -e %s ]; then rm -f %s; exit 0; fi\n' \
      "$(tq "$KD/nokill")" "$(tq "$KD/nokill")"
  printf 'if [ "$1" = list-panes ]; then %s "$@" | grep -vx -- %s; exit 0; fi\nexec %s "$@"\n' \
      "$(tq "$TMUX_REAL")" "$(tq "$P")" "$(tq "$TMUX_REAL")"
} > "$KD/cutshim/tmux"
chmod +x "$KD/cutshim/tmux"; : > "$KD/nokill"; echo cut > "$KD/pmode"; KV_SHIM=$KD/cutshim
is "#2718: a pane listing cut after the kill says it cannot tell, the pane by its label" \
    "✕ cockpit: could not tell if lbl${P#%} closed: look for it on the board" \
    "$(kv_run "kill $P" "$P $PW")"
KV_SHIM=; rm -f "$KD/pmode" "$KD/nokill"
is "#2718: and the pane is still there" "alive" "$(kv_alive "$P")"
is "#2718: and the log names no kill of it, and has the listing's words" "0 1" \
    "$(grep -c -F "killed pane $P " "$KD/tui.log") $(grep -c -F "could not tell if pane $P in window $PW (lbl${P#%}) closed: cockpit-tui panes id exited 1: cockpit-tui: panes: tmux cut the pane listing three times" "$KD/tui.log")"
# #2718: a board older than the plugin has no pane listing: the kill lands, but the note cannot
# tell, and the log line has stale_fix's fix.
P2=$(kv_win vic-old); P2W=$(kv_id "$P2"); echo stale > "$KD/pmode"
is "#2718: after a kill, a board with no pane listing says it cannot tell, the pane by its label" \
    "✕ cockpit: could not tell if lbl${P2#%} closed: look for it on the board" \
    "$(kv_run "kill $P2" "$P2 $P2W")"
rm -f "$KD/pmode"
is "#2718: and the log line has the fix for a board older than the plugin" "1" \
    "$(grep -c -F "could not tell if pane $P2 in window $P2W (lbl${P2#%}) closed: cockpit-tui is older than the plugin: run make tui" "$KD/tui.log")"
# #2718: a TERM to the board while its kill's pane listing runs: it ends by that signal, and its
# folder and the listing's temp file go with it. The stand-in sends it from inside the call.
printf '#!/usr/bin/env bash\n( echo "$BASHPID" > %s; exec "$@" ); echo "$?" > %s\n' \
    "$(tq "$KD/pmode.pid")" "$(tq "$KD/rc")" > "$KD/pidrun"
chmod +x "$KD/pidrun"; mkdir -p "$KD/tmp"; rm -f "$KD/rc"
P3=$(kv_win vic-term); P3W=$(kv_id "$P3"); echo term > "$KD/pmode"; KV_TERM=1
kv_run "kill $P3" "$P3 $P3W" >/dev/null
KV_TERM=; rm -f "$KD/pmode" "$KD/pmode.pid"
is "#2718: a TERM during the kill's pane listing ends the board by it and leaves no temp file" \
    "rc=143 files=0" "rc=$(cat "$KD/rc" 2>/dev/null) files=$(ls -A "$KD/tmp" | wc -l | tr -d ' ')"

V=$(kv_win vic-two)
case "$(kv_run "kill $V" "$V $BW")" in
    "✕ cockpit: not killed: lbl${V#%} is not in the window you confirmed") \
            ok ".expect naming another window's id refuses" ;;
    *) bad ".expect naming another window's id refuses" "✕ ... you confirmed $BW" \
            "$(sed -n '3,$p' "$KD/bargv")" ;;
    esac
is "and that window survives" "alive" "$(kv_alive "$V")"

case "$(kv_run "kill $V")" in
    '✕ cockpit: not killed: the board named no window'*) ok "kill %N with no .expect refuses" ;;
    *) bad "kill %N with no .expect refuses" "✕ ... named no window" \
            "$(sed -n '3,$p' "$KD/bargv")" ;;
    esac
is "and the window survives" "alive" "$(kv_alive "$V")"

case "$(kv_run "kill $V" "")" in
    '✕ cockpit: not killed: the board named no window'*) ok "an empty .expect refuses" ;;
    *) bad "an empty .expect refuses" "✕ ... named no window" "$(sed -n '3,$p' "$KD/bargv")" ;; esac
case "$(kv_run "kill $V" "vic-two")" in
    '✕ cockpit: not killed: the board named no window'*) \
            ok "a .expect that is a window name, not an id, refuses" ;;
    *) bad "a .expect that is a window name, not an id, refuses" "✕ ... named no window" \
            "$(sed -n '3,$p' "$KD/bargv")" ;;
    esac
is "and the window survives both" "alive" "$(kv_alive "$V")"

KV_LINK=1; case "$(kv_run "kill $V" "$V $(kv_id "$V")")" in
    '✕ cockpit: not killed: the board named no window'*) \
            ok "a .expect that is a symlink is not read" ;;
    *) bad "a .expect that is a symlink is not read" "✕ ... named no window" \
            "$(sed -n '3,$p' "$KD/bargv")" ;;
    esac
KV_LINK=
is "and that window survives too" "alive" "$(kv_alive "$V")"

# The wrapper clears .expect before every board run: trip 1 leaves V2's id behind
# (a refused kill of V), trip 2 asks to kill V2 with no .expect of its own.
V2=$(kv_win vic-three); V2W=$(kv_id "$V2")
rm -f "$KD/once" "$KD/twice" "$KD/done" "$KD/link" "$KD/rv"; : > "$KD/bargv"
printf 'kill %s\n' "$V" > "$KD/line"; printf '%s %s\n' "$V2" "$V2W" > "$KD/expect"
printf 'kill %s\n' "$V2" > "$KD/line2"
"$TMUX_REAL" -L "$KV" new-window -d -t t: \
    "env COCKPIT_TUI_BIN=$(tq "$KD/bin") XDG_STATE_HOME=$(tq "$KD/state") \
COCKPIT_LOG=$(tq "$KD/tui.log") $(tq "$KD/p/scripts/cockpit-board") \
2>$(tq "$KD/err"); echo x > $(tq "$KD/done")"
until_file "$KD/done" 'x'
case "$(tail -n 1 "$KD/bargv")" in
    '✕ cockpit: not killed: the board named no window'*) \
            ok "a .expect left by the last trip does not stand in for the next action's" ;;
    *) bad "a .expect left by the last trip does not stand in for the next action's" \
            "✕ ... named no window" "$(cat "$KD/bargv")" ;;
    esac
is "and the window it named survives" "alive" "$(kv_alive "$V2")"

case "$(kv_run "kill %99999" "%99999 @1")" in
    '✕ cockpit: the pane is gone, nothing killed') \
            ok "kill of a pane that is gone says so and kills nothing" ;;
    *) bad "kill of a pane that is gone says so and kills nothing" \
            "✕ cockpit: the pane is gone, nothing killed" "$(sed -n '3,$p' "$KD/bargv")" ;;
    esac

# #301: a window holding a second pane: only the agent's pane goes, as the
# confirm said, and the window's other pane survives
V=$(kv_win vic-four)
V3=$("$TMUX_REAL" -L "$KV" split-window -d -P -F '#{pane_id}' -t "$V" 'exec sleep 3600')
kv_run "kill $V" "$V $(kv_id "$V")" >/dev/null
is "kill %N takes only its pane; the window's other pane survives" "gone alive" \
    "$(kv_alive "$V") $(kv_alive "$V3")"

# #301: an older binary's .expect is a bare @W, and its confirm promised the
# whole window: the pane-only wrapper refuses rather than do less than asked
V=$(kv_win vic-five)
case "$(kv_run "kill $V" "$(kv_id "$V")")" in
    '✕ cockpit: not killed: the board named no window'*) \
            ok "a bare window id (an older binary's .expect) refuses" ;;
    *) bad "a bare window id (an older binary's .expect) refuses" "✕ ... named no window" \
            "$(sed -n '3,$p' "$KD/bargv")" ;;
    esac
is "and that pane survives" "alive" "$(kv_alive "$V")"
# and .expect naming another pane in the same window refuses: the ids pair up
V4=$("$TMUX_REAL" -L "$KV" split-window -d -P -F '#{pane_id}' -t "$V" 'exec sleep 3600')
case "$(kv_run "kill $V" "$V4 $(kv_id "$V")")" in
    '✕ cockpit: not killed: the board named no window'*) \
            ok ".expect naming another pane of the window refuses" ;;
    *) bad ".expect naming another pane of the window refuses" "✕ ... named no window" \
            "$(sed -n '3,$p' "$KD/bargv")" ;;
    esac
is "and both panes survive" "alive alive" "$(kv_alive "$V") $(kv_alive "$V4")"
case "$(sed -n 2p "$KD/bargv")" in
    "board --select $V --note "*) \
            ok "the board returns after a kill, selecting the pane that was" ;;
    *) bad "the board returns after a kill, selecting the pane that was" \
            "board --select $V --note <file>" "$(sed -n 2p "$KD/bargv")" ;;
    esac

# #288: request is no verb of the wrapper's any more. An older binary's
# request %N hits the unknown-verb arm: tmux-review is not run, the board ends.
: > "$KD/rv"
kv_run "request $V" >/dev/null
is "request %N from an older binary runs nothing" "" "$(cat "$KD/rv")"
is "and the board does not come back after it" "board;" "$(cut -d' ' -f1 "$KD/bargv" | tr '\n' ';')"
grep -q 'unknown verb \[request ' "$KD/tui.log" && ok "and the log names the verb it did not know" \
    || bad "and the log names the verb it did not know" "unknown verb [request ...]" \
        "$(tail -n 3 "$KD/tui.log")"

# A cut by tmux's format time limit (#736) at each call J of the kill's if-shell. The shim
# moves pane KVE into window KVF just before the if-shell, arms the clock at J, runs it, then
# disarms, so J counts the if-shell's calls only. A bare == read two cut sides as equal and
# killed the moved pane. A pane that did not move, cut the same way, shows the clock cuts.
if [ "$KVCUT" = 2 ]; then skip_ "the kill under a format cut ($KVWHY)"
elif [ "$KVCUT" != 0 ]; then
    bad "the kill block's cut server runs the clock" "cutclock.so in a live server" "$KVWHY"
else
KVE=$(kv_win claude); KVEW=$(kv_id "$KVE")
KVE2=$("$TMUX_REAL" -L "$KV" split-window -d -P -F '#{pane_id}' -t "$KVE" 'exec sleep 3600')
KVF=$(kv_win claude)
mkdir -p "$KD/cshim"
{ printf '#!/bin/sh\n[ "$1" = if-shell ] && [ -e %s ] || exec %s "$@"\n' \
      "$(tq "$KD/cutj")" "$(tq "$TMUX_REAL")"
  printf 'j=$(cat %s); rm -f %s\n' "$(tq "$KD/cutj")" "$(tq "$KD/cutj")"
  printf '[ ! -e %s ] || %s join-pane -d -s %s -t %s\n' \
      "$(tq "$KD/cutmove")" "$(tq "$TMUX_REAL")" "$KVE" "$KVF"
  printf ': > %s; %s "$j"\n' "$(tq "$KD/log")" "$(tq "$KD/cutarm")"
  printf '%s "$@"; rc=$?\n%s 0\nexit $rc\n' "$(tq "$TMUX_REAL")" "$(tq "$KD/cutarm")"
} > "$KD/cshim/tmux"
chmod +x "$KD/cshim/tmux"
kv_cut() {                    # <J> <pane> <ids>: one kill trip, its if-shell armed at J
    printf '%s\n' "$1" > "$KD/cutj"
    KV_SHIM=$KD/cshim kv_run "kill $2" "$2 $3" >/dev/null
    "$TMUX_REAL" -L "$KV" list-panes -a -F '#{pane_id}' >/dev/null    # reads the disarm
}
: > "$KD/cutmove"; kv_cut 1000000 "$KVE" "$KVEW"; KVN=$(wc -l < "$KD/log" | tr -d ' ')
"$TMUX_REAL" -L "$KV" join-pane -d -s "$KVE" -t "$KVE2"     # back beside KVE2, in window KVEW
kvm=0 kv1=""
for j in $(seq 1 $((KVN + 1))); do
    : > "$KD/cutmove"; kv_cut "$j" "$KVE" "$KVEW"
    [ "$(kv_alive "$KVE")" = alive ] || { kvm=$((kvm + 1)); kv1="J=$j"; break; }
    "$TMUX_REAL" -L "$KV" join-pane -d -s "$KVE" -t "$KVE2"
done
is "a pane moved before the kill is never killed, a cut at any call of its test included" \
    "0" "$kvm${kv1:+, at $kv1 of $KVN calls}"
rm -f "$KD/cutmove"; kvk="" kvx=""
for j in $(seq 1 "$KVN"); do
    KVG=$(kv_win claude); kv_cut "$j" "$KVG" "$(kv_id "$KVG")"
    if [ "$(kv_alive "$KVG")" = gone ]; then kvx="$kvx J=$j"; else kvk="$kvk J=$j"; fi
done
# Kept at one J or more; which ones differs by tmux version and by the test's shape.
case $kvk in
    " J="*) ok "the clock cuts the kill's test: some cut keeps a pane that did not move" ;;
    *) bad "the clock cuts the kill's test: some cut keeps a pane that did not move" \
           "kept at one J or more" "kept at none of $KVN calls, killed at$kvx" ;;
esac
fi
"$TMUX_REAL" -L "$KV" kill-server >/dev/null 2>&1
fi

rs_agent() {
    local p
    p=$("$TMUX_REAL" -L "$RS" new-window -d -P -F '#{pane_id}' -c "$RSD/work" -t t: \
        'exec sleep 3600')
    "$TMUX_REAL" -L "$RS" set -p -t "$p" @panestate needs-input
    "$TMUX_REAL" -L "$RS" set -p -t "$p" @cockpit_session "$1"
    "$TMUX_REAL" -L "$RS" set -p -t "$p" @cockpit_resume_dir "$RSD/work"
    printf '%s' "$p"
}
rs_panes() { "$TMUX_REAL" -L "$RS" display -p -t "$1" '#{window_panes}'; }
rs_run() {                    # <action-line> <expect>: one trip; the note it left
    rm -f "$RSD/once" "$RSD/done" "$RSD/ran" "$RSD/rancfg" "$RSD/ranacd" "$RSD/rcargs" "$RSD/rcline" \
        "$RSD/split"
    : > "$RSD/bargv"
    printf '%s\n' "$1" > "$RSD/line"; printf '%s\n' "$2" > "$RSD/expect"
    # RS_ENV: NAME=value words for the board's environment, a locale for one (#830);
    # RS_STUB and RS_PATH: another stub dir and the PATH after it (#895); RS_ARGS: the board's
    # words after -p, "-c rs-client" when unset, so a row can give the board no client (#2567)
    local cmd="env ${RS_ENV:-} PATH=\"${RS_STUB:-$RSD/stub}:${RS_PATH:-\$PATH}\""
    cmd+=" COCKPIT_TUI_BIN=$(tq "$RSD/bin")"
    cmd+=" XDG_STATE_HOME=$(tq "$RSD/state") COCKPIT_LOG=$(tq "$RSD/tui.log")"
    # a home whose .claude is Claude Code's default account, which o resumes a session under when
    # its hooks recorded no config dir (#1746)
    cmd+=" HOME=$(tq "$RSD/home")"
    cmd+=" $(tq "$DIR/scripts/cockpit-board") ${RS_ARGS--c rs-client}; echo x > $(tq "$RSD/done")"
    "$TMUX_REAL" -L "$RS" new-window -d -t t: "$cmd"
    until_file "$RSD/done" 'x'
    sed -n '3,$p' "$RSD/bargv"
}
rs_cut() {                    # <J>: one resume, its split cut at J: "<boards>|<panes>|<remain>"
    local r; r=$(rs_agent "$SID"); printf '%s\n' "$1" > "$RSD/j"
    RS_STUB="$RSD/stubc" rs_run "resume $r" "$SID" >/dev/null; rm -f "$RSD/j"
    local n v=''; n=$("$TMUX_REAL" -L "$RS" list-panes -t "$r" -F '#{pane_id}' | grep -vx -- "$r")
    [ -z "$n" ] || v=$("$TMUX_REAL" -L "$RS" show-options -pv -t "$n" remain-on-exit 2>/dev/null)
    printf '%s|%s|%s' "$(grep -c '^board' "$RSD/bargv")" "$(rs_panes "$r")" "$v"
    "$TMUX_REAL" -L "$RS" kill-window -t "$r" 2>/dev/null
}
rs_marks() { "$TMUX_REAL" -L "$RS" list-panes -t "$1" -F '#{@cockpit_made}' | grep -c .; }
rs_new() {                    # <pane>: the other pane of its window
    "$TMUX_REAL" -L "$RS" list-panes -t "$1" -F '#{pane_id}' 2>/dev/null | grep -vx -- "$1"
}
sw_run() {                    # one trip with switch $SWP: the board's second argv, then its note
    rm -f "$SWD/once" "$SWD/done" "$SWD/sargv"; : > "$SWD/bargv"
    local cmd
    cmd="env SW_PANE=$SWP ${SW_ENV:-} COCKPIT_TUI_BIN=$(tq "$SWD/bin")"
    cmd+=" XDG_STATE_HOME=$(tq "$SWD/state") COCKPIT_LOG=$(tq "$SWD/tui.log")"
    cmd+=" $(tq "$DIR/scripts/cockpit-board") > $(tq "$SWD/out"); echo x > $(tq "$SWD/done")"
    "$TMUX_REAL" -L "$SWB" new-window -d -c "$SWD" -t t: "$cmd"
    until_file "$SWD/done" 'x'
    sed -n '2,$p' "$SWD/bargv"
}
eb_open() {                   # <pane> <action-dir> -> EBW, a board on that pane
    EBW=$("$TMUX_REAL" -L "$EB" new-window -d -P -F '#{pane_id}' -t t: \
        "env COCKPIT_READONLY=1 XDG_STATE_HOME=$(tq "$EBD/state") COCKPIT_ACTION=$(tq "$2/act") \
$(tq "$COCKPIT_TUI_BIN") board --select $1")
    until_cap "$EB" "$EBW" '*board · 4 agents*'
}
eb_cap() { "$TMUX_REAL" -L "$EB" capture-pane -p -J -t "$EBW" 2>/dev/null; }
eb_row() { eb_cap | grep -- " $1 "; }  # <window-name> -> its list row
gl_run() {
    rm -f "$GD/g"
    "$TMUX_REAL" -L "$GL" new-window -d -t t: \
        "env -u COCKPIT_GLYPHS COCKPIT_TUI_BIN=$(tq "$GD/bin") XDG_STATE_HOME=$(tq "$GD") \
COCKPIT_LOG=$(tq "$GD/tui.log") $(tq "$DIR/scripts/cockpit-board")"
    until_file "$GD/g" '\[*\]'
    cat "$GD/g" 2>/dev/null
}
gp_run() {
    rm -f "$GPD/g"; mkdir -p "$GPD/tmux-cockpit/panel"
    : > "$GPD/tmux-cockpit/panel/$GPS-9999.state"     # a hide left by a pane that is gone
    "$TMUX_REAL" -L "$GP" new-window -d -t t: \
        "env -u COCKPIT_GLYPHS COCKPIT_TUI_BIN=$(tq "$GPD/bin") XDG_STATE_HOME=$(tq "$GPD") \
COCKPIT_LOG=$(tq "$GPD/tui.log") $(tq "$DIR/scripts/cockpit-panel") -p $GPP -c gp-client"
    until_file "$GPD/g" '\[*\]'
    cat "$GPD/g" 2>/dev/null
}
gi_run() {
    rm -f "$GID/g"
    "$TMUX_REAL" -L "$GI" new-window -d -t t: -c "$GID" \
        "env -u COCKPIT_GLYPHS COCKPIT_TUI_BIN=$(tq "$GID/bin") \
$(tq "$DIR/scripts/cockpit-info") -p $GIP"
    until_file "$GID/g" 'info *\[*\]'
    cat "$GID/g" 2>/dev/null
}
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
QB="cockpit-qb-$$"; QBO="cockpit-qbo-$$"; SOCKS="$SOCKS $QB $QBO"; QBD=$(mktmpd)
QBP="$QBD/p=q 'r'"; mkdir -p "$QBP/bin" "$QBD/w" "$QBD/state" "$QBD/plain"
cp "$DIR/cockpit.tmux" "$QBP/"; cp -r "$DIR"/scripts "$QBP/"
qbv=$(. "$DIR/scripts/lib/tui.sh" && printf '%s %s' "$TUI_MIN" "$HOOK_ABI")
QB6=(CLAUDE_CODE_CHILD_SESSION CLAUDE_CODE_MESSAGING_SOCKET CLAUDE_CODE_MESSAGING_TOKEN
    CLAUDE_CODE_SESSION_ID CLAUDE_PID CLAUDE_EFFORT)
QBV="CLAUDECODE|$(IFS='|'; printf '%s' "${QB6[*]}")|CLAUDE_CONFIG_DIR"
{ printf '#!/bin/sh\ncase "$1" in\n'
  printf '    --version) echo "cockpit-tui %s"; exit 0 ;;\n' "${qbv% *}"
  printf '    hook) echo %s; exit 0 ;;\n' "${qbv#* }"
  printf '    layout) exit 0 ;;\n'
  # the pane's folder is the board's own answer (#2467)
  printf '    workdir) exec %s workdir "$2" ;;\nesac\n' "$(tq "$COCKPIT_TUI_BIN")"
  printf 'env | cut -d= -f1 | grep -xE %s | LC_ALL=C sort | paste -sd" " - > %s."$1".env\n' \
      "'$QBV'" "$(tq "$QBD/ran")"
  printf 'printf "%%s|%%s|%%s" "${COCKPIT_ACTION:+action}" "${COCKPIT_GLYPHS-}"'
  printf ' "${CLAUDECODE-unset}" > %s."$1"\n' "$(tq "$QBD/ran")"
  printf 'case "$1" in sessions|layouts|accounts) exit 1 ;; esac\n'; } > "$QBP/bin/cockpit-tui"
chmod +x "$QBP/bin/cockpit-tui"; cp "$QBP/bin/cockpit-tui" "$QBD/plain/"
qb_tm() { "$TMUX_REAL" -L "$QB" "$@"; }
fresh_server -L "$QB" -f /dev/null -- -d -s t -x 100 -y 30 -c "$QBD/w" 'exec sleep 300'
qb_tm set-environment -gu COCKPIT_TUI_BIN
qb_tm set-environment -g CLAUDECODE 1
for qbe in "${QB6[@]}"; do qb_tm set-environment -g "$qbe" 1; done
qb_tm set-environment -g XDG_STATE_HOME "$QBD/state"
qb_tm set-environment -g COCKPIT_LOG "$QBD/tui.log"
qb_tm set -g @cockpit_glyphs ascii
QBN=$(qb_tm list-panes -t t -F '#{pane_id}')
qb_got() {                    # <verb> [<window command>]: the stub's record of that verb's start
    if [ -n "${2:-}" ]; then rm -f "$QBD/ran.$1"; qb_tm new-window -d -t t: -c "$QBD/w" "$2"; fi
    until_file "$QBD/ran.$1" '?*'
    cat "$QBD/ran.$1" 2>/dev/null
}
qb_env() {                    # <verb>: ran|, then the listed names that reached it
    [ -f "$QBD/ran.$1.env" ] && printf 'ran|%s' "$(cat "$QBD/ran.$1.env")"
}
is "cockpit-board from a plugin under a folder holding = and a quote starts its binary" \
   "action|ascii|unset" "$(qb_got board "exec $(tq "$QBP/scripts/cockpit-board")")"
is "...cockpit-panel too" \
   "action|ascii|unset" \
   "$(qb_got panel "exec $(tq "$QBP/scripts/cockpit-panel") -p $QBN -c qb-client")"
is "...tm's sessions picker too, CLAUDECODE left as it was" \
   "action|ascii|1" "$(qb_got sessions "exec $(tq "$QBP/scripts/tm")")"
is "...tm -r's saves picker too, CLAUDECODE left as it was" \
   "action|ascii|1" "$(qb_got layouts "exec $(tq "$QBP/scripts/tm") -r")"
# #2096: the board and the panel start their binary with none of the seven. tm's sessions picker
# reads tmux only and starts no Claude Code process, so it leaves all seven as it finds them
# (#2108).
is "#2096: cockpit-board starts its binary with none of one Claude session's variables" "ran|" \
   "$(qb_env board)"
is "#2096: ...cockpit-panel's binary has none either" "ran|" "$(qb_env panel)"
qbs=$(printf '%s\n' CLAUDECODE "${QB6[@]}" | LC_ALL=C sort | paste -sd' ' -)
is "#2108: tm's sessions picker leaves all seven as it finds them" "ran|$qbs" "$(qb_env sessions)"
# #2108: tm's accounts picker runs claude auth status, so it starts the binary with none of the
# seven too.
qb_got accounts "exec $(tq "$QBP/scripts/tm") --accounts" >/dev/null
is "#2108: tm's accounts picker starts its binary with none of the seven" "ran|" \
   "$(qb_env accounts)"
# With the six out of the server, a variable of the user's still reaches the board's binary.
for qbe in "${QB6[@]}"; do qb_tm set-environment -gu "$qbe"; done
qb_got board "export CLAUDE_CONFIG_DIR=$(tq "$QBD/cfg"); \
exec $(tq "$QBP/scripts/cockpit-board")" >/dev/null
is "#2096: and the user's CLAUDE_CONFIG_DIR still reaches the board's binary" \
   "ran|CLAUDE_CONFIG_DIR" "$(qb_env board)"
# The sessions picker's glyphs went to env unquoted: a value with a space split there, and env
# ran its second word. The checkout's own tm, a stub binary at a plain path.
qb_tm set -g @cockpit_glyphs "ascii x"
is "tm's sessions picker passes a @cockpit_glyphs with a space as one word" "action|ascii x|1" \
   "$(qb_got sessions "export COCKPIT_TUI_BIN=$(tq "$QBD/plain/cockpit-tui"); \
exec $(tq "$DIR/scripts/tm")")"
qb_tm set -g @cockpit_glyphs ascii
qb_tm run-shell "$(tq "$QBP/cockpit.tmux")" >/dev/null 2>&1
if loaded_on "$QB" "the copy under a folder holding = and a quote loads"; then
    "$TMUX_REAL" -L "$QBO" -f /dev/null new-session -d -s o -x 100 -y 32 -c "$QBD/w" \
        "TERM=xterm-256color exec $(tq "$TMUX_REAL") -L $QB attach -t t" >/dev/null 2>&1
    until_out '?*' qb_tm list-clients -F '#{client_name}'
    "$TMUX_REAL" -L "$QBO" send-keys -t o C-b i
    is "#2108: ...and prefix i's info popup, CLAUDECODE unset" "|ascii|unset" "$(qb_got info)"
fi
end_block "$QBD" -L "$QBO" -L "$QB"
unset -f qb_tm qb_got qb_env
unset QB6 QBV qbe qbs
fi

ge_run() {
    rm -f "$GED/e"
    "$TMUX_REAL" -L "$GE" new-window -d -t t: -c "$GED" \
        "env -u COCKPIT_PANEL_EFFORT COCKPIT_TUI_BIN=$(tq "$GED/bin") XDG_STATE_HOME=$(tq "$GED") \
COCKPIT_LOG=$(tq "$GED/tui.log") $(tq "$DIR/scripts/cockpit-panel") -p $GEP -c ge-client"
    until_file "$GED/e" '\[*\]'
    cat "$GED/e" 2>/dev/null
}
sv_server() {                 # sv_server <tag> -- alpha, beta (waiting), gamma; ids in SVA SVB SVG
    SVS="cockpit-sv$1-$$"; SVO="cockpit-svo$1-$$"; SOCKS="$SOCKS $SVS $SVO"
    "$TMUX_REAL" -L "$SVS" -f /dev/null new-session -d -s alpha -x 100 -y 30 \
        'exec -a claude sleep 300' >/dev/null 2>&1
    "$TMUX_REAL" -L "$SVS" set -g @cockpit_agents_glob '|claude|'
    "$TMUX_REAL" -L "$SVS" new-session -d -s beta 'exec -a claude sleep 300' >/dev/null 2>&1
    "$TMUX_REAL" -L "$SVS" new-session -d -s gamma 'exec sleep 300' >/dev/null 2>&1
    "$TMUX_REAL" -L "$SVS" set -p -t beta: @panestate needs-input
    "$TMUX_REAL" -L "$SVS" set -p -t beta: @panestate_msg 'Deploy to prod?'
    SVA=$("$TMUX_REAL" -L "$SVS" display-message -p -t alpha: '#{session_id}')
    SVB=$("$TMUX_REAL" -L "$SVS" display-message -p -t beta: '#{session_id}')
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
sv_ui() {
    local d=$1; shift
    rm -f "$d"/act "$d"/act.*
    sv_pane "$d" env COCKPIT_TMUX="$TMUX_REAL -L $SVS" COCKPIT_ACTION="$d/act" \
        "$DIR/bin/cockpit-tui" sessions "$@"
}
sv_key() { "$TMUX_REAL" -L "$SVO" send-keys -t t "$@"; }
sv_cap() { until_cap "$SVO" t "$1"; }
sv_tm() {
    local d=$1; shift
    mkdir -p "$d/bin" "$d/work"
    printf '#!/bin/sh\n[ -z "${SV_ARGS:-}" ] || printf "%%s\\n" "$*" >> "$SV_ARGS"\nexec "%s" -L "%s" "$@"\n' \
        "$TMUX_REAL" "$SVS" > "$d/bin/tmux"; chmod +x "$d/bin/tmux"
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
echo "== tm sessions picker: switch, create, kill, rename and --needs from a login shell (#245) =="
# No $TMUX: the shape of a shell outside tmux. tm runs in a pty of its own, so
# the picker is the real cockpit-tui; attach-session lands as a client of SVS.
if [ ! -x "$DIR/bin/cockpit-tui" ]; then
    skip_ "tm sessions picker (no bin/cockpit-tui; run make tui)"
elif need_tmux "tm sessions picker"; then :; else
sv_server b; SVD=$(mktmpd)
sv_tm "$SVD" --; sv_cap '*session>*3 sessions*'
sv_key g a m; sv_cap '*1/1 of 3*'; sv_key Enter
until_out gamma "$TMUX_REAL" -L "$SVS" list-clients -F '#{session_name}'
is "enter on a row attaches the login shell to that session" "gamma" \
    "$("$TMUX_REAL" -L "$SVS" list-clients -F '#{session_name}' 2>/dev/null)"
"$TMUX_REAL" -L "$SVS" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$SVO" kill-server >/dev/null 2>&1

sv_server b2; SVD=$(mktmpd)
sv_tm "$SVD" --; sv_cap '*session>*3 sessions*'
sv_key f r e s h Space o n e; sv_cap '*fresh one*creates it*'; sv_key Enter
until_out '*fresh_one*' "$TMUX_REAL" -L "$SVS" list-clients -F '#{session_name}'
is "a name nothing matches creates it, cleaned, and attaches" "fresh_one" \
    "$("$TMUX_REAL" -L "$SVS" list-clients -F '#{session_name}' 2>/dev/null)"
is "in the directory tm was run from" "$SVD/work" \
    "$("$TMUX_REAL" -L "$SVS" display-message -p -t fresh_one: '#{session_path}' 2>/dev/null)"
"$TMUX_REAL" -L "$SVS" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$SVO" kill-server >/dev/null 2>&1

sv_server b3; SVD=$(mktmpd)
sv_tm "$SVD" --; sv_cap '*session>*3 sessions*'
sv_key g a m m a; sv_cap '*1/1 of 3*'; sv_key C-x; sv_cap '*kill gamma?*'; sv_key C-x
until_out 'alpha beta ' sv_names
is "^X twice kills the session through tm" "alpha beta " "$(sv_names)"
sv_cap '*session>*2 sessions*' && ok "and the picker comes back for the next one" ||
    bad "and the picker comes back for the next one" "2 sessions" \
    "$("$TMUX_REAL" -L "$SVO" capture-pane -p -t t | head -3)"
sv_key Escape; until_file "$SVD/rc" '?*'
is "esc then ends tm with exit 0" "0" "$(cat "$SVD/rc")"
case "$(cat "$SVD/err")" in *"killed: gamma"*) ok "and tm says what it killed" ;;
    *) bad "and tm says what it killed" "killed: gamma" "$(cat "$SVD/err")" ;;
esac
"$TMUX_REAL" -L "$SVS" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$SVO" kill-server >/dev/null 2>&1

sv_server b4; SVD=$(mktmpd)
sv_tm "$SVD" --; sv_cap '*session>*3 sessions*'
sv_key g a m m a; sv_cap '*1/1 of 3*'; sv_key F2; sv_cap '*rename> gamma*'
sv_key BSpace BSpace BSpace BSpace BSpace d e l t a Enter
until_out 'alpha beta delta ' sv_names
is "F2 renames the session through tm" "alpha beta delta " "$(sv_names)"
sv_cap '*session>*3 sessions*'; sv_key Escape; until_file "$SVD/rc" '?*'
case "$(cat "$SVD/err")" in *"renamed: gamma -> delta"*) ok "and tm says what it renamed" ;;
    *) bad "and tm says what it renamed" "renamed: gamma -> delta" "$(cat "$SVD/err")" ;;
esac
"$TMUX_REAL" -L "$SVS" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$SVO" kill-server >/dev/null 2>&1

sv_server b5; SVD=$(mktmpd); mkdir "$SVD/tmp"
sv_tm "$SVD" TMPDIR="$SVD/tmp" -- --needs; sv_cap '*needs you*beta*'
case "$("$TMUX_REAL" -L "$SVO" capture-pane -p -t t)" in
    *gamma*|*alpha*) bad "tm --needs shows only the sessions waiting or failed" "beta alone" \
            "$("$TMUX_REAL" -L "$SVO" capture-pane -p -t t | head -6)" ;;
    *) ok "tm --needs shows only the sessions waiting or failed" ;;
esac
sv_key Escape; until_file "$SVD/rc" '?*'
is "esc ends tm with exit 0, nothing on stderr and no temp dir left" "0||" \
    "$(cat "$SVD/rc")|$(cat "$SVD/err")|$(ls -A "$SVD/tmp")"
"$TMUX_REAL" -L "$SVS" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$SVO" kill-server >/dev/null 2>&1
fi

echo "== tm sessions picker: tm re-checks the id and the name before it acts (#245) =="
# A stand-in picker writes the action and, when asked, renames the session
# between the print and tm's act: the window a person's ^X ^X can lose.
if need_tmux "tm re-check"; then :; else
sv_server c; SVD=$(mktmpd); sv_stub "$SVD"
# svrun <env words...> -- run tm against the stub; rc in SVRC, stderr in SVERR
svrun() {
    mkdir -p "$SVD/tmp"; sv_tm "$SVD" TMPDIR="$SVD/tmp" COCKPIT_TUI_BIN="$SVD/picker" \
        SV_ONCE="$SVD/once" SV_TMUX="$TMUX_REAL" SV_SOCK="$SVS" "$@" --
    until_file "$SVD/rc" '?*'; SVRC=$(cat "$SVD/rc" 2>/dev/null); SVERR=$(cat "$SVD/err")
    rm -f "$SVD/once"
}
svrun SV_LINE="kill-session $SVG" SV_EXPECT=gamma SV_TARGET="$SVG" SV_RENAME=other
is "a session renamed between the print and the kill is not killed" \
    "alpha beta other " "$(sv_names)"
case "$SVERR" in
    *"✕"*"now called 'other', not 'gamma'"*"nothing changed"*) \
            ok "and tm refuses with a ✕ note naming both names" ;;
    *) bad "and tm refuses with a ✕ note naming both names" \
            "✕ ... now called 'other', not 'gamma'" "$SVERR" ;;
    esac
is "and exits 1" "1" "$SVRC"
"$TMUX_REAL" -L "$SVS" rename-session -t "$SVG" gamma

svrun SV_LINE="kill-session $SVG" SV_EXPECT=gamma
is "the same kill with the name unchanged goes through" "alpha beta " "$(sv_names)"
case "$SVERR" in *"killed: gamma"*) ok "and says what it killed" ;;
    *) bad "and says what it killed" "killed: gamma" "$SVERR" ;;
esac
"$TMUX_REAL" -L "$SVS" new-session -d -s gamma 'exec sleep 300'
SVG=$("$TMUX_REAL" -L "$SVS" display-message -p -t gamma: '#{session_id}')

svrun SV_LINE="kill-session $SVG"
is "a kill with no .expect kills nothing" "alpha beta gamma " "$(sv_names)"
# #2547: tm tests the picker's id and TM_SID with is_sid, whose digits are spelled out: in
# en_US.UTF-8 a regex [0-9] also takes ², so tm asked tmux for a session $² and handed the picker
# --current $². utf8_loc proves the regex range widens there.
if SVLOC=$(utf8_loc); then
    svrun LOCPATH="$SVLOC" LC_ALL=en_US.UTF-8 SV_LINE='kill-session $²' SV_EXPECT=gamma
    case "$SVERR" in
        *"✕ the picker named '\$²', which is not a session id; nothing changed"*) \
                ok "#2547: in en_US.UTF-8, tm refuses the picker's id \$² as no session id" ;;
        *) bad "#2547: in en_US.UTF-8, tm refuses the picker's id \$² as no session id" \
                "✕ the picker named '\$²', which is not a session id" "$SVERR" ;;
    esac
    is "#2547: and nothing is killed" "alpha beta gamma " "$(sv_names)"
    svrun LOCPATH="$SVLOC" LC_ALL=en_US.UTF-8 TM_SID='$²' SV_PICKARGS="$SVD/pickargs" \
        SV_LINE="kill-session $SVG"
    is "#2547: in en_US.UTF-8, a TM_SID of \$² gives the picker no --current" "sessions" \
        "$(cat "$SVD/pickargs" 2>/dev/null)"
else
    bad "#2547: a UTF-8 locale whose regex [0-9] matches ² loads (localedef en_US.UTF-8)" "loaded" "none"
fi
svrun SV_LINE="rename-session $SVG" SV_EXPECT=gamma SV_TARGET="$SVG" SV_RENAME=other SV_TEXT=zed
is "a rename races the same way and is refused" "alpha beta other " "$(sv_names)"
"$TMUX_REAL" -L "$SVS" rename-session -t "$SVG" gamma
svrun SV_LINE="rename-session $SVG" SV_EXPECT=gamma SV_TEXT='a.b c'
is "a rename with the name unchanged goes through, cleaned like a new name" \
    "a_b_c alpha beta " "$(sv_names)"
"$TMUX_REAL" -L "$SVS" rename-session -t "$SVG" gamma
svrun SV_LINE="new-session -" SV_TEXT='--x y'
is "new-session - creates the .text name, cleaned of a leading dash and a space" \
    "alpha beta gamma x_y " "$(sv_names)"
"$TMUX_REAL" -L "$SVS" kill-session -t x_y
# A relative HOME makes ~/NAME a relative folder. tm runs tmux from / (#1796), where tmux would
# read a relative -c, so tm makes the folder absolute from its own first.
mkdir -p "$SVD/h/rel/.git"; svh=$(cd "$SVD/h/rel" && pwd -P)
svrun SV_LINE="new-session -" SV_TEXT=rel HOME=../h
is "a relative ~/NAME starts the session in that folder, read from where tm ran (#1796)" "$svh" \
   "$("$TMUX_REAL" -L "$SVS" display-message -p -t rel: '#{pane_current_path}' 2>/dev/null)"
"$TMUX_REAL" -L "$SVS" kill-session -t rel
unset svh
for bad_line in "switch beta" 'kill-session $1x' 'kill-session beta' 'kill-session $1;x' \
    'switch $' 'new-session beta' 'frob $1'; do
    svrun SV_LINE="$bad_line" SV_EXPECT=beta
    is "an action line '$bad_line' is refused: exit 1, nothing killed or attached" \
        "1 alpha beta gamma  " \
       "$SVRC $(sv_names) $("$TMUX_REAL" -L "$SVS" list-clients 2>/dev/null)"
done
"$TMUX_REAL" -L "$SVS" set -g @cockpit_glyphs ascii
svrun SV_LINE="switch $SVB" SV_GLYPHS_OUT="$SVD/glyphs"
is "@cockpit_glyphs ascii reaches the picker as COCKPIT_GLYPHS" "ascii" \
    "$(cat "$SVD/glyphs" 2>/dev/null)"
"$TMUX_REAL" -L "$SVS" set -u -g @cockpit_glyphs
svrun TM_SID="$SVA" SV_LINE="kill-session $SVA" SV_EXPECT=alpha
is "tm will not kill the session it was run from, whatever the picker says" \
    "alpha beta gamma " "$(sv_names)"
case "$SVERR" in *"the session you are in"*) ok "and says why" ;;
    *) bad "and says why" "the session you are in" "$SVERR" ;;
esac
"$TMUX_REAL" -L "$SVS" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$SVO" kill-server >/dev/null 2>&1
fi

svu_add() {                  # a session named $SVU, its id in SVE
    SVE=$("$TMUX_REAL" -L "$SVS" new-session -d -P -F '#{session_id}' -s "$SVU" 'exec sleep 300')
}
svu_has() { "$TMUX_REAL" -L "$SVS" has-session -t "$1" 2>/dev/null && echo there || echo gone; }
svu_gone() { "$TMUX_REAL" -L "$SVS" kill-session -t "$SVE" >/dev/null 2>&1; }
svu_pick() {
    mkdir -p "$SVD/tmp"; sv_tm "$SVD" LC_ALL=C TMPDIR="$SVD/tmp" COCKPIT_TUI_BIN="$SVD/picker" \
        SV_ONCE="$SVD/once" "$@" --
    until_file "$SVD/rc" '?*'; SVERR=$(cat "$SVD/err"); rm -f "$SVD/once"
}
svu_tm() {
    (cd "$SVD/work" && env -u TMUX -u TMUX_PANE -u COCKPIT_ACTION LC_ALL=C PATH="$SVD/bin:$PATH" \
        "$DIR/scripts/tm" "$@" </dev/null 2>/dev/null)
}
svu_end() {
    "$TMUX_REAL" -L "$SVS" list-clients -F '#{session_id}' 2>/dev/null; cat "$SVD/rc" 2>/dev/null
}
svrun() {
    mkdir -p "$SVD/tmp"; sv_tm "$SVD" TMPDIR="$SVD/tmp" COCKPIT_TUI_BIN="$SVD/picker" \
        SV_ONCE="$SVD/once" SV_TMUX="$TMUX_REAL" SV_SOCK="$SVS" SV_ARGS="$SVD/args" "$@" --
    until_file "$SVD/rc" '?*'; SVRC=$(cat "$SVD/rc" 2>/dev/null); SVERR=$(cat "$SVD/err")
    rm -f "$SVD/once"
}
sv_lit() { "$TMUX_REAL" -L "$SVS" list-sessions -F '#{session_name}' 2>/dev/null | grep -cxF -- "$1"
}
tl_up() {                     # <pid> -> its ps state while it runs; nothing once gone or a zombie
    [ -n "$1" ] || { echo nopid; return; }
    ps -o stat= -p "$1" 2>/dev/null | grep -v Z
}
tl_hold() {                   # <tag> [tm args...] -> mark|tm gone, or why no signal|left
    local d=$TLH/$1 g='' l='' a c='' p; shift
    mkdir -p "$d/bin" "$d/t"
    { printf '#!/bin/sh\na=$(%s "$@") || exit\nprintf "%%s\\n" "$a"\nexec >&-\n' \
          "$(tq "$(command -v mktemp)")"
      printf 'read -r _ _ _ _ g _ < /proc/$$/stat; echo "$g" > %s\n' "$(tq "$d/pg")"
      printf 'echo held > %s\n' "$(tq "$d/mark")"
      printf 'i=0; while [ ! -e %s ] && [ $i -lt 100 ]; do sleep 0.1; i=$((i + 1)); done\n' \
          "$(tq "$d/go")"; } > "$d/bin/mktemp"
    chmod +x "$d/bin/mktemp"
    sv_tm "$d" TMPDIR="$d/t" COCKPIT_TUI_BIN="$TLH/picker" -- "$@"
    p=$("$TMUX_REAL" -L "$SVO" display-message -p -t t '#{pane_pid}' 2>/dev/null)
    if ! until_file "$d/mark" held; then c="no hold"
    else
        g=$(cat "$d/pg" 2>/dev/null)
        # The group's leader, read only while /proc has it (AGENTS.md, a pid is signalled only
        # once it is verified): its cmdline must hold this row's run script.
        if [ -n "$g" ] && [ -r "/proc/$g/cmdline" ]; then
            while IFS= read -r -d '' a; do l="$l $a"; done 2>/dev/null < "/proc/$g/cmdline"
        fi
        case $l in
            *"$d/run"*) kill -HUP -- "-$g" 2>/dev/null || c="no signal: kill" ;;
            *) c="no signal: group" ;;
        esac
    fi
    until_out '' tl_up "$p"
    : > "$d/go"
    until_out '' ls -A "$d/t"
    printf '%s|%s|%s' "$(cat "$d/mark" 2>/dev/null)" "${c:-$(tl_up "$p")}" "$(ls -A "$d/t")"
}
tpsize() {  # tpsize <answer> <cols> <rows> [--needs|--layouts|--accounts] -- "-w W -h H"
    local x=$1; shift
    : > "$TP/log"
    env -u TMUX PATH="$TP:$PATH" TP_LOG="$TP/log" TP_ANSWER="$(printf '%s' "$x" | tr '|' '\037')" \
        "$DIR/scripts/tm" --popup /dev/pts/9 '$3' "$1" "$2" %7 "${@:3}" >/dev/null 2>&1
    sed 's/.*\(-w [0-9]* -h [0-9]*\).*/\1/' "$TP/log"
}
tpsaid() {
    local x=$1 err
    local -a ev=()
    shift
    while [ "$1" != -- ]; do ev+=("$1"); shift; done
    shift
    : > "$TP/log"; rm -f "$TP/log.msg"
    err=$(env -u TMUX PATH="$TP:$PATH" TP_LOG="$TP/log" TP_ANSWER="$(printf '%s' "$x" | tr '|' '\037')" \
        "${ev[@]}" "$DIR/scripts/tm" --popup "$@" 2>&1 >/dev/null)
    printf '%s|%s' "$err" "$(cat "$TP/log.msg" 2>/dev/null)"
}
tpshape() {
    local s
    s=$(tpsaid "$1" -- /dev/pts/9 '$3' 200 50 %7)
    printf '%s|%s' "$(sed 's/.*\(-w [0-9]* -h [0-9]*\).*/\1/' "$TP/log")" "$s"
}
tprc() {                      # <client> -> tm --popup's exit with that client and a bad mode
    env -u TMUX PATH="$TP:$PATH" TP_LOG="$TP/log" TP_ANSWER=x \
        "$DIR/scripts/tm" --popup "$1" '$3' 200 50 %7 --bad >/dev/null 2>&1
    echo "$?"
}
tqpop() { "$TMUX_REAL" -L "$TQI" run-shell -b "$DIR/scripts/tm --popup '$tqc' '$tqs' 120 30"; }
echo "== revdiff: the doctor grades it and bootstrap.sh fetches it, verified =="
# Fake box and a file:// release host: no network, no real HOME, no live tmux.
if ! command -v curl >/dev/null 2>&1; then skip_ "revdiff install (no curl)"
elif ! command -v sha256sum >/dev/null 2>&1; then skip_ "revdiff install (no sha256sum)"
elif ! command -v jq >/dev/null 2>&1; then skip_ "revdiff install (no jq)"; else
RV=$(mktmpd)
RVH="$RV/home"; RVB="$RV/bin"; RVREL="$RV/r el"
RVD="$RVREL/umputun/revdiff/releases/download/v1.13.0"
mkdir -p "$RVH/.tmux/plugins" "$RVB" "$RV/new" "$RV/old" "$RV/unk" "$RV/none" "$RV/tmuxtmp" \
    "$RVD" "$RV/pack"
for d in tpm tmux-sensible tmux-yank tmux; do
    mkdir -p "$RVH/.tmux/plugins/$d/.git"
done
rvshim() { printf '#!/bin/sh\necho "%s"\n' "$2" > "$3/$1"; chmod +x "$3/$1"; }
rvshim revdiff "version: 1.13.0" "$RV/new"; rvshim revdiff "version: 1.12.9" "$RV/old"
rvshim revdiff "unknown" "$RV/unk"
mkdir -p "$RV/rel" "$RV/relold" "$RV/dev" "$RV/un"
rvshim revdiff "dev" "$RV/dev"; mkdir -p "$RV/empty"
printf '#!/bin/sh\nexit 1\n' > "$RV/empty/revdiff"; chmod +x "$RV/empty/revdiff"
printf '#!/bin/sh\ncase "$1" in -s) echo "$FAKE_S" ;; -m) echo "$FAKE_M" ;; *) exec /usr/bin/uname "$@" ;; esac\n' > "$RV/un/uname"
chmod +x "$RV/un/uname"
rvshim revdiff "version: v1.13.0-abc1234-20260905T044327" "$RV/rel"
rvshim revdiff "version: v1.12.0-abc1234-20260905T044327" "$RV/relold"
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
RVTN=$(rv_sockn "$RVTT")
rvdc() {                      # rvdc <dir holding the fake revdiff> -- the doctor's rows
    env -u TMUX -u TMUX_PANE HOME="$RVH" XDG_BIN_HOME="$RVB" TMUX_TMPDIR="$RVTT" \
        PATH="$1:$SHIM:/usr/bin:/bin" "$DIR/install.sh" --check 2>&1
}
rvrow() { printf '%s\n' "$1" | sed -n 's/^\[ *\([a-z]*\) *\] *revdiff .*/\1/p'; }
out=$(rvdc "$RV/new"); is "revdiff at the pin is an ok row" "ok" "$(rvrow "$out")"
out=$(rvdc "$RV/rel"); is "a release build's v1.13.0-sha-date is an ok row" "ok" "$(rvrow "$out")"
out=$(rvdc "$RV/relold"); is "and v1.12.0-sha-date is a warn row" "warn" "$(rvrow "$out")"
out=$(rvdc "$RV/dev"); is "an unparseable version (dev) is a warn row" "warn" "$(rvrow "$out")"
is "and is called a go install build" "1" \
    "$(printf '%s\n' "$out" | grep -c 'dev @.*a go install build')"
out=$(rvdc "$RV/empty")
is "a revdiff that prints no version is a warn row" "warn" "$(rvrow "$out")"
is "and is not called a go install build" "1 0" \
    "$(printf '%s\n' "$out" |
    grep -c 'no version @') $(printf '%s\n' "$out" | grep -c 'go install build')"
# A server holds the PATH it started with: its revdiff is the one prefix r runs, even when
# this shell finds a newer one first.
if [ "$RVTN" -gt "$RVMAX" ]; then
    rvsk="socket path $RVTN bytes, over $RVMAX, and no short XDG_RUNTIME_DIR (#766)"
    skip_ "the revdiff on the server's PATH: $rvsk"
else
# A function, not a string: a path with a space in TMUX_TMPDIR stays one argument (#818).
rvs() { env -u TMUX TMUX_TMPDIR="$RVTT" "$TMUX_REAL" -L "$SUITE_SOCK" -f /dev/null "$@"; }
# Under its own TMUX_TMPDIR, so the cleanup finds it only by its path (#814), kept whole in
# SOCKP even with a space in it (#818).
RVSP="$RVTT/tmux-$(id -u)/$SUITE_SOCK"; SOCKP="$SOCKP$RVSP"$'\n'
rvs new-session -d 'sleep 300' >/dev/null 2>&1
rvs set-environment -g PATH "$RV/old:/usr/bin:/bin" >/dev/null 2>&1
# A seam for the interrupt block (#814), set only by it: the run stops here with this server
# up, and names the socket the server bound (resolved, as /proc/net/unix lists it).
if [ -n "${COCKPIT_TEST_RV_HOLD:-}" ]; then
    rvs display-message -p '#{socket_path}' > "$COCKPIT_TEST_RV_HOLD" 2>/dev/null; sleep 60
fi
is "the revdiff on the server's PATH is the one graded" "warn" "$(rvrow "$(rvdc "$RV/new")")"
rvs kill-server >/dev/null 2>&1
fi
out=$(rvdc "$RV/old")
is "revdiff below the tested version is a warn row" "warn" "$(rvrow "$out")"
out=$(rvdc "$RV/unk"); is "an unknown version is a warn row" "warn" "$(rvrow "$out")"
out=$(rvdc "$RV/none")
is "a missing revdiff is a fail row" "fail" "$(rvrow "$out")"
is "and its fix names the brew route" "1" \
    "$(printf '%s\n' "$out" | grep -c 'brew install umputun/apps/revdiff')"
is "and the go route" "1" \
    "$(printf '%s\n' "$out" |
    grep -c 'go install github.com/umputun/revdiff/app@v1.13.0 (rename app to revdiff)')"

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
out=$(rvbs "$RV/none" --dry-run); rc=$?
is "--dry-run says it would fetch revdiff" "1" \
    "$(printf '%s\n' "$out" | grep -c 'would: fetch revdiff 1.13.0')"
is "and writes nothing into \$BIN" "" "$(ls -A "$RVB")"
out=$(rvbs "$RV/none"); rc=$?
is "bootstrap installs revdiff into \$BIN" "version: 1.13.0" \
    "$("$RVB/revdiff" --version 2>/dev/null | cut -d' ' -f1-2)"
is "and exits 0" "0" "$rc"
rm -f "$RVB/revdiff"
# The same fetch from a stand-in that answers each file's first request with HTTP 618 (#1836):
# the checksums file had no retry, and the tarball's curl --retry did not retry a 618. No
# network: the proxies are unset.
if ! command -v python3 >/dev/null 2>&1; then
    skip_ "#1836: bootstrap.sh and an HTTP 618 (no python3)"
else
standin_start "$RV/si" "$RVREL" once
out=$(unset http_proxy HTTP_PROXY https_proxy HTTPS_PROXY all_proxy ALL_PROXY
      RVGH=$SI_URL rvbs "$RV/none"); rc=$?
standin_stop
is "#1836: a 618 to each file's first request: bootstrap.sh installs revdiff" \
    "0|version: 1.13.0|4" \
    "$rc|$("$RVB/revdiff" --version 2>/dev/null | cut -d' ' -f1-2)|$(grep -c . "$RV/si/served")"
rm -f "$RVB/revdiff"
fi
out=$(rvbs "$RV/new"); rc=$?
is "a revdiff at the pin on PATH is skipped" "absent" \
    "$([ -e "$RVB/revdiff" ] && echo present || echo absent)"
out=$(rvbs "$RV/unk")
is "an unknown-version revdiff is present, not replaced" "absent" \
    "$([ -e "$RVB/revdiff" ] && echo present || echo absent)"
out=$(rvbs "$RV/dev")
is "an unparseable version (dev) is present, not replaced" "absent" \
    "$([ -e "$RVB/revdiff" ] && echo present || echo absent)"
out=$(rvbs "$RV/rel")
is "a v-prefixed release build at the pin is skipped" "absent" \
    "$([ -e "$RVB/revdiff" ] && echo present || echo absent)"
out=$(rvbs "$RV/relold")
is "a v-prefixed one below the pin is fetched" "present" \
    "$([ -e "$RVB/revdiff" ] && echo present || echo absent)"
rm -f "$RVB/revdiff"
out=$(rvbs "$RV/old")
is "one below the pin is fetched" "present" \
    "$([ -e "$RVB/revdiff" ] && echo present || echo absent)"
rm -f "$RVB/revdiff"
rvrel flip
out=$(rvbs "$RV/none"); rc=$?
is "a checksum mismatch installs nothing" "absent" \
    "$([ -e "$RVB/revdiff" ] && echo present || echo absent)"
is "and says so on one line" "1" \
    "$(printf '%s\n' "$out" | grep -c 'FAIL:  revdiff checksum mismatch -- NOT installed')"
is "and the run exits 1" "1" "$rc"
# The uname-to-asset mapping: each fake asset says which one it is.
rvrel
for m in "Linux x86_64 linux_amd64" "Linux aarch64 linux_arm64" "Linux arm64 linux_arm64"; do
    set -- $m; rm -f "$RVB/revdiff"
    out=$(FAKE_S=$1 FAKE_M=$2 rvbs "$RV/un:$RV/none")
    is "uname $1 $2 fetches the $3 asset" "version: 1.13.0 $3" \
        "$("$RVB/revdiff" --version 2>/dev/null)"
done
rm -f "$RVB/revdiff"
rm -rf "$RVD"; mkdir -p "$RVD"
out=$(rvbs "$RV/none"); rc=$?
is "offline (no release host) installs nothing" "absent" \
    "$([ -e "$RVB/revdiff" ] && echo present || echo absent)"
is "and says so on one line" "1" \
    "$(printf '%s\n' "$out" | grep -c 'FAIL:  revdiff checksums unreachable')"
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

echo "== tmux-branch (#246): the popup's keys switch, track, create and refuse =="
if need_tmux "branch popup keys"; then :; else
BRR=$(mktmpd); BRM=$(mktmpd); br_repo "$BRR" "$BRM"
# The held branch's row ends with its worktree folder's name, and the filter reads the whole row,
# ignoring case: a random name that held "olD" matched the filter "old", and ↵ went to the held
# worktree. So the worktree gets a fixed name, inside a temp folder of its own.
BRWD=$(mktmpd); BRW=$BRWD/wt; git -C "$BRR" worktree add -q "$BRW" held >/dev/null 2>&1
BRS="cockpit-br246-$$"; SOCKS="$SOCKS $BRS"
# A tmux that logs its argv, first on the panes' PATH: a name in any argument the
# script gives tmux shows up here, which a #(...) racing the check cannot hide.
BRSHIM=$(mktmpd); BRTL="$BRSHIM/argv.log"
printf '#!/bin/sh\nfor a in "$@"; do printf "%%s\\n" "$a"; done >> "%s"\nexec %s "$@"\n' "$BRTL" \
    "$TMUX_REAL" > "$BRSHIM/tmux"
chmod +x "$BRSHIM/tmux"
env PATH="$BRSHIM:$PATH" "$TMUX_REAL" -L "$BRS" -f /dev/null new-session -d -s t -x 100 -y 30 \
    -c "$BRR" >/dev/null 2>&1
BRP=$("$TMUX_REAL" -L "$BRS" list-panes -a -F '#{pane_id}' | head -1)
# A client makes display-message and its kin do something: without one a leak
# through a status message goes nowhere and a test cannot see it.
BRO="cockpit-br246o-$$"; SOCKS="$SOCKS $BRO"
"$TMUX_REAL" -L "$BRO" -f /dev/null new-session -d -s o -x 100 -y 32 \
    "TERM=xterm-256color exec $TMUX_REAL -L $BRS attach -t t" >/dev/null 2>&1
until_out '?*' "$TMUX_REAL" -L "$BRS" list-clients -F '#{client_name}' ||
    bad "a client attaches to the branch popup's server" "a client" "none"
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
    br_wait '*branch> ▏*1/[0-9]*'
}
# The filter's frame: the typed text and the count drawn for it, "<sel>/<k> of <n>", or
# "0/0" when nothing matches: the picker draws text and count in one frame, so the count is
# the row's own check that the filter matched as it needs, a branch for ↵, none for alt-↵.
# A row that presses ↵ waits for one match ($BR1), as the default takes any count.
BR1='1/1 of [0-9]'
br_filter() { br_type "$1" && br_wait "*branch> $1▏*${2:-[0-9] of [0-9]}*"; }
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

if br_run "↵ on a local branch switches to it" && br_filter old "$BR1" && br_key Enter && br_done; then
    is "$BRL" "old" "$(br_cur "$BRR")"
fi
git -C "$BRR" switch -q main

if br_run "↵ on a remote-only branch creates a local one" && br_filter only-remote "$BR1" &&
    br_key Enter && br_done; then
    is "$BRL" "only-remote" "$(br_cur "$BRR")"
    is "and it tracks the remote" "origin/only-remote" \
       "$(git -C "$BRR" rev-parse --abbrev-ref '@{upstream}' 2>/dev/null)"
fi
git -C "$BRR" switch -q main

if br_run "alt-↵ creates the branch named by the filter" && br_filter newbr 0/0 &&
    br_key M-Enter && br_done; then
    is "$BRL" "newbr" "$(br_cur "$BRR")"
fi
git -C "$BRR" switch -q main

if br_run "a branch held by another worktree wears ⑂" && br_filter held "$BR1"; then
    case "$(br_cap)" in
        *⑂*) ok "$BRL" ;;
        *) bad "$BRL" "a ⑂ mark" "$(br_cap | sed -n 1,6p)" ;;
    esac
    BRL="↵ on it opens a window in that worktree (#303)"
    if br_key Enter && br_done; then
        # #303: not a note any more; with no pane in that worktree, a window opens there.
        # #566: its path reads empty until tmux finds its shell, so wait for it.
        br_win1_path() {
            "$TMUX_REAL" -L "$BRS" list-panes -a -F '#{window_index} #{pane_current_path}' |
                sed -n 's/^1 //p'
        }
        until_out "$(printf '%q' "$BRW")" br_win1_path
        is "$BRL" "$BRW" "$(br_win1_path)"
        "$TMUX_REAL" -L "$BRS" kill-window -t t:1; "$TMUX_REAL" -L "$BRS" select-window -t "$BRP"
        is "and nothing was switched" "main" "$(br_cur "$BRR")"
    fi
fi

# A name made of shell syntax: printed as itself, handled as itself.
BRH='feat/$(touch${IFS}x);`id`'
if br_run "a branch named with shell syntax is drawn exactly" && br_filter 'feat/' "$BR1"; then
    case "$(br_cap)" in
        *'feat/$(touch${IFS}x);`id`'*) ok "$BRL" ;;
        *) bad "$BRL" "$BRH" "$(br_cap | sed -n 1,5p)" ;;
    esac
    BRL="↵ switches to that exact ref"
    if br_key Enter && br_done; then
        is "$BRL" "$BRH" "$(br_cur "$BRR")"
        is "and no command in the name ran" "none" \
            "$([ -e "$BRR/x" ] || [ -e "$HOME/x" ] && echo ran || echo none)"
    fi
fi
git -C "$BRR" switch -q main

# tmux formats: a name with #( ) or #{ } must stay text wherever it is shown. The
# popup and git's "Switched to" line are drawn by the pane itself, so the proof is
# that the literal survives to the screen and no #(...) ran.
BRF='#(touch${IFS}F)#{pid}'
if br_run "a #( ) #{ } branch name is drawn exactly" && br_filter '#{pid}' "$BR1"; then
    case "$(br_cap)" in
        *'#(touch${IFS}F)#{pid}'*) ok "$BRL" ;;
        *) bad "$BRL" "$BRF" "$(br_cap | sed -n 1,5p)" ;;
    esac
    BRL="↵ switches to that exact ref"
    if br_key Enter && br_done; then
        is "$BRL" "$BRF" "$(br_cur "$BRR")"
        case "$(br_cap)" in
            *"Switched to branch '$BRF'"*) ok "git's message shows the name unexpanded" ;;
            *) bad "git's message shows the name unexpanded" "Switched to branch '$BRF'" \
                    "$(br_cap | tail -5)" ;;
        esac
    fi
fi
# The argv log is deterministic where the file check is not (#() runs async). It looks for what only
# the name holds, the whole name or its touch: a pane listing's format ends with #{pid} too (#2718).
is "and tmux was never handed the name" "0" "$(grep -c -F -e "$BRF" -e 'touch' "$BRTL" 2>/dev/null)"
is "(the shim saw the script's own tmux calls)" "yes" "$([ -s "$BRTL" ] && echo yes || echo no)"
# #(...) from a client-side format runs in the SERVER's start dir, not the pane's.
is "and no #( ) in it ran, in the repo, the home dir or the server's start dir" "none" \
   "$([ -e "$BRR/F" ] || [ -e "$HOME/F" ] || [ -e "$PWD/F" ] || [ -e "$DIR/F" ] && echo ran ||
       echo none)"
git -C "$BRR" switch -q main

# git's own refusal is the popup's ✕ note, verbatim, and the picker stays (#228):
# no [any key] screen in between.
echo dirty > "$BRR/a"
if br_run "a refused switch is git's wording on the ✕ note" && br_filter conf "$BR1" && br_key Enter &&
    br_wait '*✕*overwritten*'; then
    ok "$BRL"
    case "$(br_cap)" in
        *'any key'*) bad "the picker stays, with no [any key] screen" "branch> conf" "$(br_cap | head -8)" ;;
        *'branch> conf'*) ok "the picker stays, with no [any key] screen" ;;
        *) bad "the picker stays, with no [any key] screen" "branch> conf" "$(br_cap | head -8)" ;;
    esac
    is "and the refused switch switched nothing" "main" "$(br_cur "$BRR")"
    BRL="esc leaves the refused picker"
    br_key Escape && br_done
fi
git -C "$BRR" checkout -q -- a

# ctrl-n moves down: it never creates a branch from the filter text.
before=$(git -C "$BRR" for-each-ref --format='%(refname)' refs/heads | sort | tr '\n' ' ')
if br_run "ctrl-n after typing creates no branch" && br_filter zzz 0/0 && br_key C-n Escape &&
    br_done; then
    is "$BRL" "$before" \
       "$(git -C "$BRR" for-each-ref --format='%(refname)' refs/heads | sort | tr '\n' ' ')"
fi
"$TMUX_REAL" -L "$BRO" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$BRS" kill-server >/dev/null 2>&1
git -C "$BRR" worktree remove --force "$BRW" >/dev/null 2>&1
rm -rf "$BRR" "$BRM" "$BRWD"
fi

br_stub() {                   # br_stub <answer> -> the script's output; the repo is left on main
    rm -f "$BRX/out.used"; printf '%s\n' "$1" > "$BRX/out"
    env -u TMUX COCKPIT_TUI_BIN="$BRX/cockpit-tui" BR_STUB_OUT="$BRX/out" BR_VER="${BR_VER:-}" \
        "$DIR/scripts/tmux-branch" "$BRR" </dev/null 2>&1
}
br_want() {                   # br_want <label> <answer> <expected text>
    local got; got=$(br_stub "$2")
    case "$got" in
        *"$3"*) ok "$1" ;;
        *) bad "$1" "$3" "$got" ;;
    esac
    is "$1: nothing was checked out" "main" "$(br_cur "$BRR")"
}
bc_open() {
    mkfifo "$BCD/$1" && "$TMUX_REAL" -L "$BCS" -C attach -t a <> "$BCD/$1" >/dev/null 2>&1 &
}
bc_where() {                  # -> "A=<session> B=<session> "
    "$TMUX_REAL" -L "$BCS" list-clients -F '#{client_name} #{client_session}' 2>/dev/null \
        | awk -v a="$BCA" '{ print ($1 == a ? "A" : "B") "=" $2 }' | sort | tr '\n' ' '
}
kp_press() {                  # <client> <key>: prefix then the key, typed on that client
    if [ "$1" = "$KPA" ]; then rc_keys "$KPO" 0 C-b "$2"; else rc_keys "$KPO" 1 C-b "$2"; fi
}
kp_popups() {                 # ... [<more argv the line must hold>]
    local w="/$3' '-p' '$2'"
    [ "$3" != cockpit-board ] || w="/$3'"
    [ -z "$4" ] || w="$w '$4' '$1'"
    grep -F -- "display-popup -c $1 -t $2 " "$KPD/calls" 2>/dev/null | grep -F -- "${5-}" |
        awk -v w="$w" -v c="$4" \
            'index($0, w) && (c != "" || substr($0, length($0) - length(w) + 1) == w)' | grep -c .
}
kp_src() {                    # -> @cockpit_src_pane on sessions a and b, where the old keys left it
    printf '[%s|%s]' "$("$TMUX_REAL" -L "$KPS" show-option -qv -t a @cockpit_src_pane 2>/dev/null)" \
        "$("$TMUX_REAL" -L "$KPS" show-option -qv -t b @cockpit_src_pane 2>/dev/null)"
}
kp_pins() {                   # <option> -> the option on A's and B's panes
    printf '[%s|%s]' "$("$TMUX_REAL" -L "$KPS" show-option -pqv -t "$KPPA" "$1" 2>/dev/null)" \
        "$("$TMUX_REAL" -L "$KPS" show-option -pqv -t "$KPPB" "$1" 2>/dev/null)"
}
kp_modes() {
    local p
    printf '%s|%s' \
        "$("$TMUX_REAL" -L "$KPS" list-panes -a -F '#{pane_in_mode}' | sort -u | paste -sd,)" "$(
        for p in $("$TMUX_REAL" -L "$KPS" list-panes -a -F '#{pane_id}'); do
            "$TMUX_REAL" -L "$KPS" capture-pane -p -M -t "$p"
        done | grep -c returned)"
}
kp_calm() {
    for _ in $(seq 1 30); do [ "$(kp_modes)" = "0|0" ] || break; sleep 0.1; done; kp_modes
}
kp_plain() {                  # leaves view mode on any pane an earlier press put in it
    local p
    for p in $("$TMUX_REAL" -L "$KPS" list-panes -a -F '#{pane_in_mode} #{pane_id}' | sed -n 's/^1 //p')
    do "$TMUX_REAL" -L "$KPS" send-keys -t "$p" -X cancel >/dev/null 2>&1; done
}
kp_msgs() {                   # <text> -> how many messages hold it
    "$TMUX_REAL" -L "$KPS" show-messages 2>/dev/null | grep -v ' command: ' | grep -cF -- "$1"
}
kp_cockpit() {                # <client>: the cockpit table's t, typed on that client
    "$TMUX_REAL" -L "$KPS" switch-client -c "$1" -T cockpit >/dev/null 2>&1
    until_out cockpit "$TMUX_REAL" -L "$KPS" display-message -p -c "$1" '#{client_key_table}'
    if [ "$1" = "$KPA" ]; then rc_keys "$KPO" 0 t; else rc_keys "$KPO" 1 t; fi
}
kp_said() {                   # <n> <client> <stderr file>
    if [ -n "$2" ]; then
        tail -n +"$(($1 + 1))" "$KPD/calls" | awk -v p="display-message -c $2 -l " \
            'index($0, p) == 1 { print substr($0, length(p) + 1) }'
    else cat "$3"; fi
}
kp_small() {                  # <client width> <client height> <from> [<width> <height>] -> what key-popup says, rc
    local n rc; n=$(wc -l < "$KPD/calls")
    env TMUX="$SOCKDIR/$KPS,0,0" PATH="$KPD/bin:$PATH" "$DIR/scripts/key-popup" "$KPA" "$KPPA" \
        "$1" "$2" "${4:-70%}" "${5:-70%}" "$3" ' board ' "$DIR/scripts/cockpit-board" \
        2>"$KPD/err" </dev/null >/dev/null
    rc=$?; kp_said "$n" "$KPA" "$KPD/err"; echo "rc=$rc"
}
kp_refuse() {
    local n rc; n=$(wc -l < "$KPD/calls")
    env TMUX="$SOCKDIR/$KPS,0,0" PATH="$KPD/bin:$PATH" "$DIR/scripts/key-popup" "$@" \
        2>"$KPD/err" </dev/null >/dev/null
    rc=$?; kp_said "$n" "$1" "$KPD/err"; echo "rc=$rc"
}
bj_run() {                    # bj_run <filter> [client]  the script in the pane, its picker filtered
    BJN=$((BJN+1)); : > "$BJD/out"
    "$TMUX_REAL" -L "$BJS" send-keys -t "$BJP" "COCKPIT_TUI_BIN=$(tq "$BJD/ct")\
 $(tq "$DIR/scripts/tmux-branch") -p $BJP${2:+ --client $(tq "${2-}")} $(tq "$BJR"); echo BJDONE$BJN=\$?" Enter
    until_cap "$BJS" "$BJP" '*branch>*'
    "$TMUX_REAL" -L "$BJS" send-keys -t "$BJP" -l "$1"
    until_cap "$BJS" "$BJP" "*branch> $1*"
}
bj_done() { until_cap "$BJS" "$BJP" "*BJDONE$BJN=[0-9]*"; }
bj_cap() { "$TMUX_REAL" -L "$BJS" capture-pane -p -J -t "$BJP"; }
bj_wins() { "$TMUX_REAL" -L "$BJS" list-windows -t t: 2>/dev/null | grep -c .; }
bj_active() { "$TMUX_REAL" -L "$BJS" display-message -p -t t: '#{pane_id}'; }
bj_win1() {
    "$TMUX_REAL" -L "$BJS" list-panes -a -F '#{window_index} #{pane_current_path}' |
        sed -n 's/^1 //p'
}
bx() { "$TMUX_REAL" -L "$BXS" "$@"; }
bx_run() {                    # bx_run <branch> [client]  the script in d0's pane, ↵ on that branch
    BXN=$((BXN+1))
    bx send-keys -t "$BXP" "COCKPIT_TUI_BIN=$(tq "$COCKPIT_TUI_BIN")\
 $(tq "$DIR/scripts/tmux-branch") -p $BXO${2:+ --client $(tq "${2-}")} $(tq "$BXR"); echo BXDONE$BXN=\$?" Enter
    until_cap "$BXS" "$BXP" '*branch>*'
    bx send-keys -t "$BXP" -l "$1"; until_cap "$BXS" "$BXP" "*branch> $1*"
    bx send-keys -t "$BXP" Enter; until_cap "$BXS" "$BXP" "*BXDONE$BXN=[0-9]*"
}
hr_new() {    # hr_new <typed name> -> the new-session argv tm logged
    : > "$HR/log"
    (cd "$HR/cwd" &&
        env -u TMUX_PANE "${HR_TENV[@]}" PATH="$HR:$PATH" HOME="$HR/home" HR_LOG="$HR/log" \
        HR_NAME="$1" HR_PANE="$HR/pane" \
        COCKPIT_TUI_BIN="$HR/ct" script -qec "$DIR/scripts/tm" /dev/null </dev/null >/dev/null 2>&1)
    cat "$HR/log"
}
hr_c() {       # hr_c <typed name> -> the -c field of new-session, whole
    local l; l=$(hr_new "$1"); printf '%s' "${l##* -c }"
}
hr_is() { is "$1" "$2" "$(hr_c "$3")"; }
sd_has() { case $3 in *"$2"*) ok "$1" ;; *) bad "$1" "contains [$2]" "$3" ;; esac; }
sd_stub() {
    { printf '#!/bin/sh\n[ "$1" != --version ] || { echo "cockpit-tui %s"; exit 0; }\n' \
          "${3:-9.9.9}"
      printf 'printf "%%s\\n" "$SD_ERR" >&2\nexit %s\n' "$1"; } > "$SD/ct"; chmod +x "$SD/ct"
    SD_ERR=$2
}
sd_tm() {     # a pty on stdin so tm takes the picker path
    env -u TMUX PATH="$SD:$PATH" HOME="$SD" SD_ERR="$SD_ERR" SD_LOG="$SD/log" \
        ${SD_POPUP:+TM_POPUP=1} ${SD_POPUP:+TM_CLIENT=/dev/pts/9} COCKPIT_TUI_BIN="$SD/ct" \
        script -qec "$DIR/scripts/tm -k" /dev/null </dev/null 2>&1
}
sd_br() { (cd "$SD" &&
        env PATH="$SD:$PATH" SD_ERR="$SD_ERR" COCKPIT_TUI_BIN="$SD/ct" "$DIR/scripts/tmux-branch" \
        </dev/null 2>&1)
}
ss_opt() { tmux show-option -pqv -t "$SSP" "@cockpit_$1"; }
ss_clear() { tmux set-option -pu -t "$SSP" @cockpit_session
    tmux set-option -pu -t "$SSP" @cockpit_transcript
}
ss() {
    feed "$(printf '{"hook_event_name":"UserPromptSubmit","session_id":"%s","transcript_path":"%s"%s}' \
        "$1" "$2" "${3:-}")"$'\n' \
        env -u CLAUDE_CONFIG_DIR HOME="$SSH" TMUX="$SSTM" \
            "$DIR/scripts/agent-state" session "$SSP"; }
ss_at() {                     # <table path>: {root}, {out}, \xHH and (empty) filled in
    local p=${1//"{root}"/"$SSROOT"}
    p=${p//"{out}"/"$SSD"}
    [ "$p" = "(empty)" ] || printf '%b' "$p"
}
ss_cfg() {                    # <CLAUDE_CONFIG_DIR> <HOME>, each unset, empty or a value
    ( case $1 in unset) unset CLAUDE_CONFIG_DIR ;; empty) CLAUDE_CONFIG_DIR= ;;
          *) CLAUDE_CONFIG_DIR=$1 ;; esac
      case $2 in unset) unset HOME ;; empty) HOME= ;; *) HOME=$2 ;; esac
      . "$DIR/scripts/lib/claudedir.sh"
      if claude_cfg_dir; then printf '%s' "$claude_cfg"; else printf none; fi )
}
ss_unread() { { env HOME="$SSH" TMUX="$SSTM" "$DIR/scripts/agent-state" session "$SSP"; wc -c
    } < "$1" | tail -n 1 | tr -d ' '
}
ss_edge() {                   # <closing-quote byte> <pad char bytes: 1|2|3|4>
    local pre="{\"hook_event_name\":\"UserPromptSubmit\",\"pad\":\"" mid sfx pad n
    sfx="\",\"session_id\":\"$SSU1\",\"transcript_path\":\"$SSROOT/-p/$SSU1.jsonl"
    n=$(( $1 - ${#pre} - ${#sfx} - 1 ))
    case $2 in 1) mid=x ;; 2) mid=$'\303\251' ;; 3) mid=$'\342\202\254' ;;
        4) mid=$'\360\237\230\200' ;;
    esac
    pad=$(head -c $(( n / $2 )) /dev/zero | tr '\0' x | LC_ALL=C sed "s/x/$mid/g"
        head -c $(( n % $2 )) /dev/zero | tr '\0' x)
    feed "$(printf '%s%s%s"}' "$pre" "$pad" "$sfx")"$'\n' \
        env HOME="$SSH" TMUX="$SSTM" "$DIR/scripts/agent-state" session "$SSP"
}
ss_one() {                    # <session_id> <pane> <script> [verb]: one Stop payload through it
    feed "$(printf '{"session_id":"%s","hook_event_name":"Stop","stop_hook_active":false}' "$1")"$'\n' \
        env HOME="$SSH" TMUX="$SSTM" TMUX_PANE="$2" XDG_STATE_HOME="$SSD/rg" \
        "$DIR/scripts/$3" ${4:+"$4"} >/dev/null 2>&1
}
ss_stop() {                   # <session_id> [pane]: the Stop hook, sub-reconcile
    ss_one "$1" "${2:-$SSP}" agent-state sub-reconcile
}
ss_hooks() {                  # the repo's commits and tree, the ◆ on $SSQ, each hook call logged
    printf 'commits[%s] tree[%s] ◆[%s]\n' "$(git -C "$SSR" rev-list --count HEAD 2>/dev/null)" \
        "$(git -C "$SSR" status --porcelain | paste -sd' ')" \
        "$(tmux show-option -pqv -t "$SSQ" @cockpit_review)"
    grep '^hook ' "$SSD/tui.log"
}
sss() { jq -r --arg s "$1" '[.hooks.SessionStart[]
        | select(.hooks[].command | test("agent-state session$"))
        | select((.matcher // "") as $m | $m == "" or ($s | test("^(" + $m + ")$")))] | length' \
        "$DIR/examples/claude-hooks.json"; }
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
"$TMUX_REAL" -L "$FEO" -f /dev/null new-session -d -s o -x 120 -y 32 \
    "TERM=xterm-256color exec $TMUX_REAL -L $FE attach -t t" >/dev/null 2>&1
until_out '?*' "$TMUX_REAL" -L "$FE" list-clients -F '#{client_name}'
FEP=$("$TMUX_REAL" -L "$FE" display-message -p -t t: '#{pane_id}')
FEC=$("$TMUX_REAL" -L "$FE" list-clients -F '#{client_name}' | head -1)
FETMUX="$SOCKDIR/$FE,1,0"
fe_msgs() { "$TMUX_REAL" -L "$FE" show-messages 2>/dev/null | grep -v ' command: '; }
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
is "fesc doubles # before { and (, keeps #[ and a lone # as tmux reads them" \
    'a##{b}##(c)#[d]##[e]x##' "$(fesc 'a#{b}#(c)#[d]##[e]x#')"
fe_lit='x#(touch $FEMK) #{session_name} ##{y} #[fg=red] # end'
is "and tmux renders the escaped text as written" "$fe_lit" \
    "$("$TMUX_REAL" -L "$FE" display-message -p -t t: "$(fesc "$fe_lit")")"
# #1795: then a trailing ; goes as \;, which tmux reads back as ;. <text>|<what fesc prints>.
while IFS='|' read -r fe_in fe_want; do
    is "#1795: fesc [$fe_in] prints [$fe_want]" "$fe_want" "$(fesc "$fe_in")"
done <<'FESEMI'
#;|##\;
x;|x\;
;|\;
x\;|x\\;
a;b|a;b
|
FESEMI
is "#1795: and tmux renders a fesc'd text that ends in ; as written" 'x#{y};' \
    "$("$TMUX_REAL" -L "$FE" display-message -p -t t: "$(fesc 'x#{y};')")"
# The escaped one, holding its client the same way (2 s): nothing may land.
"$TMUX_REAL" -L "$FE" \
    run-shell "printf '%s' '$(fesc 'rs#(touch $FEMK)')'; i=0; while [ ! -e '$FED/pwned' ] && [ \$i -lt 20 ]; do sleep 0.1; i=\$((i+1)); done" >/dev/null 2>&1

# tm: the session name goes through fesc (now from lib/fmt.sh). No space in
# the payload: tm turns one into _.
TMUX=$FETMUX "$DIR/scripts/tm" 'tm#(>$FEMK)' </dev/null >/dev/null 2>&1
until_out '*tm#(>$FEMK)*' "$TMUX_REAL" -L "$FE" list-sessions -F '#{session_name}'
case "$("$TMUX_REAL" -L "$FE" list-sessions -F '#{session_name}')" in
    *'tm#(>$FEMK)'*) ok "tm names a session literally" ;;
    *) bad "tm names a session literally" 'tm#(>$FEMK)' \
            "$("$TMUX_REAL" -L "$FE" list-sessions -F '#{session_name}')" ;;
esac

# review-revdiff: the no-diff message names the repo dir (a worktree is named
# after its branch). A stub revdiff: the message comes before it would run.
FEBIN=$(mktmpd); printf '#!/bin/sh\nexit 0\n' > "$FEBIN/revdiff"; chmod +x "$FEBIN/revdiff"
FER="$FED/x##y#[z#(touch \$FEMK)"; mkdir -p "$FER"
( cd "$FER" && git init -q -b main . &&
    git -c user.name=t -c user.email=t@e commit -q --allow-empty -m init ) >/dev/null 2>&1
mkdir -p "$FED/rs"
TMUX=$FETMUX REVIEW_CLIENT=$FEC PATH="$FEBIN:$PATH" "$DIR/scripts/tmux-review" --loop "$FER" \
    "$FED/rs/comments.md" </dev/null >/dev/null 2>&1
fe_want="cockpit: no uncommitted changes in $FER"
# This row pins what is seen: the client's drawn status line, not the message log, which
# since #1096 holds each # doubled as dmsg sent it. display-time 0 keeps it drawn, and
# stays on for the rest of this block. A message wider than the client is cut, so the
# client grows to the scratch folder's length plus room for both rows' texts past it.
"$TMUX_REAL" -L "$FE" set -g display-time 0 >/dev/null 2>&1
fe_w=$(( ${#FED} + 120 ))
"$TMUX_REAL" -L "$FEO" resize-window -t o -x "$fe_w" >/dev/null 2>&1
until_out "$fe_w" "$TMUX_REAL" -L "$FE" list-clients -F '#{client_width}'
fe_seen() { "$TMUX_REAL" -L "$FEO" capture-pane -p -t o 2>/dev/null; }
until_cap "$FEO" o "*$fe_want*"
case "$(fe_seen)" in
    *"$fe_want"*) ok "review-revdiff's no-diff message shows the dir literally" ;;
    *) bad "review-revdiff's no-diff message shows the dir literally" "$fe_want" \
            "$(fe_seen | grep -F 'cockpit:' | tail -1)" ;;
esac

# review-fleet: the session dir in "could not create" (XDG_STATE_HOME is a file).
FES="$FED/st##y#[z#(touch \$FEMK)"; : > "$FES"
TMUX=$FETMUX XDG_STATE_HOME=$FES REVIEW_PANE_ID=$FEP REVIEW_CLIENT=$FEC "$DIR/scripts/tmux-review" \
    </dev/null >/dev/null 2>&1
# This row pins what is seen, as the one above: it waits for its own message drawn.
until_cap "$FEO" o "*cockpit: could not create $FES/*"
case "$(fe_seen)" in
    *"cockpit: could not create $FES/"*) \
            ok "review-fleet's could-not-create message shows the path literally" ;;
    *) bad "review-fleet's could-not-create message shows the path literally" \
            "cockpit: could not create $FES/..." "$(fe_seen | grep -F 'cockpit:' | tail -1)" ;;
esac

# Nothing above ran the payload. The run-shell is the one tmux would run, and
# it went first; this control proves the job finished before the check.
"$TMUX_REAL" -L "$FE" run-shell "touch '$FED/after'" >/dev/null 2>&1
until_out yes sh -c "[ -e '$FED/after' ] && echo yes"
is "and no payload ran" "none" "$(fe_ran)"
"$TMUX_REAL" -L "$FEO" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$FE" kill-server >/dev/null 2>&1
rm -rf "$FED" "$FEBIN"
fi

fire() {                      # <SessionStart|Stop> <session_id>: the hook Claude Code runs for it
    local p
    p=$(printf '{"session_id":"%s","hook_event_name":"%s","stop_hook_active":false}' "$2" "$1")
    if [ "$1" = Stop ]; then
        CLAUDECODE=1 CLAUDE_CODE_CHILD_SESSION=1 "$NS_DIR/scripts/agent-state" sub-reconcile \
            <<< "$p"
    else
        CLAUDECODE=1 CLAUDE_CODE_CHILD_SESSION=1 "$NS_DIR/scripts/agent-state" session <<< "$p"
    fi
}
ev_line() {                   # <kind> [,"key":value]: the mod's agent-event line for this pane
    printf '{"schema_version":2,"agent":"claude","kind":"%s","pane":"%s","session":"%s","at":"%s"%s}\n' \
        "$1" "$TMUX_PANE" 0f1e2d3c4b5a69788796a5b4c3d2e1f0 2026-12-23T09:31:05Z "${2:-}"
}
ns_pane() {                   # <mark> <NAME=value for the pane, or -> <ns.sh args...> -> its id
    local m=$1 x=$2; shift 2
    [ "$x" != - ] || x=NS_NONE=
    tmux new-window -d -P -F '#{pane_id}' -c "$NSD" -e "NS_DIR=$DIR" -e "NS_CL=$NSD/bin/claude" \
        -e "NS_SH=$NSD/ns.sh" -e "NS_MARK=$m" -e "HOME=$NSD/h" -e "$x" \
        "exec \"\$NS_CL\" \"\$NS_SH\" $*"
}
ns_sess() { tmux show-option -pqv -t "$1" @cockpit_session; }
hook() {                      # <event> <session_id> <command...>: one hook, its payload on stdin
    local e=$1 s=$2 p; shift 2
    p=$(printf '{"session_id":"%s","transcript_path":"%s","hook_event_name":"%s",%s}' "$s" "$NH_TX" \
        "$e" '"tool_name":"Bash","agent_id":"a1","agent_type":"x","stop_hook_active":false')
    CLAUDECODE=1 CLAUDE_CODE_CHILD_SESSION=1 "$@" <<< "$p"
}
line() {                      # <name>: the pane's options set by hand, then a status line
    tmux set-option -p -t "$TMUX_PANE" @cockpit_title kept \; \
        set-option -p -t "$TMUX_PANE" @panestate_ctx 7 \; \
        set-option -p -t "$TMUX_PANE" @panestate_rl kept
    : > "$NH_MARK.calls"
    CLAUDECODE=1 CLAUDE_CODE_CHILD_SESSION=1 PATH="$NH_TB:$PATH" \
        "$NH_DIR/scripts/agent-context" > "$NH_MARK.out" \
        <<< "$(printf '{"session_name":"%s","context_window":{"used_percentage":42}}' "$1")"
}
fire() {                      # <event> <session_id>: the event's hooks
    local a=$NH_DIR/scripts/agent-state
    case $1 in
        StatusLine) line "child $2" ;;
        UserPromptSubmit) hook "$@" "$a" session ;;
        PermissionRequest) hook "$@" "$a" needs-input ;;
        SubagentStart) hook "$@" "$a" sub-start ;;
        Stop) hook "$@" "$a" sub-reconcile ;;
    esac
}
nh_pane() {                   # <mark> <nh.sh args...> -> its id
    local m=$1; shift
    tmux new-window -d -P -F '#{pane_id}' -c "$NHD" -e "NH_DIR=$DIR" -e "NH_CL=$NHD/bin/claude" \
        -e "NH_SH=$NHD/nh.sh" -e "NH_MARK=$m" -e "NH_TX=$NHD/tx.jsonl" -e "NH_TB=$NHD/tb" \
        -e "HOME=$NHD/h" \
        -e "XDG_STATE_HOME=$NHD/st" "exec \"\$NH_CL\" \"\$NH_SH\" $*"
}
nh_pane_is() {                # <pane>: its state, and whether the log has a row
    printf '%s|%s' "$(tmux show-option -pqv -t "$1" @panestate)" \
        "$(cut -f2 "$NHD/st/tmux-cockpit/subs/$2.log" 2>/dev/null | head -n1)"
}
nh_line() {                   # <pane> <mark>: its title|ctx|rl, then the status line's calls|bytes
    printf '%s|%s|%s|%s|%s' "$(tmux show-option -pqv -t "$1" @cockpit_title)" \
        "$(tmux show-option -pqv -t "$1" @panestate_ctx)" \
        "$(tmux show-option -pqv -t "$1" @panestate_rl)" \
        "$(wc -l < "$2.calls" | tr -d ' ')" "$(wc -c < "$2.out" | tr -d ' ')"
}
sc_dir() { tmux show-option -pqv -t "$SCP" @cockpit_dir; }
sc_clear() { local o; for o in dir cwd session transcript dir_before; do
        tmux set-option -pu -t "$SCP" "@cockpit_$o"; done
}
sc_raw() { ( cd "$SCD" &&
        env -u CLAUDE_CONFIG_DIR HOME="$SCH" TMUX="$SCTM" \
            "$DIR/scripts/agent-state" session "$SCP" )
}
sc() {                        # <cwd> [session id]  one UserPromptSubmit through the hook
    feed "$(printf '{"session_id":"%s","cwd":"%s","hook_event_name":"UserPromptSubmit"}' \
        "${2:-$SCU1}" "$1")"$'\n' sc_raw; }
scc() {                       # <cwd> <new_cwd> [session id]  one CwdChanged
    feed "$(printf '{"session_id":"%s","cwd":"%s","hook_event_name":"CwdChanged","old_cwd":"/","new_cwd":"%s"}' \
        "${3:-$SCU1}" "$1" "$2")"$'\n' sc_raw; }
sc_cut() {                    # <bytes before the cut> <tail>
    local pre='{"hook_event_name":"UserPromptSubmit","pad":"' sfx="\",\"cwd\":\"$SCD/cut" pad
    pad=$(head -c $(( $1 - ${#pre} - ${#sfx} )) /dev/zero | tr '\0' x)
    feed "$(printf '%s%s%s%s"}' "$pre" "$pad" "$sfx" "$2")"$'\n' sc_raw; }
sc_cwd() { tmux show-option -pqv -t "$SCP" @cockpit_cwd; }
sc_rec() { tmux show-option -pqv -t "$SCP" @cockpit_dir_before; }
sc_all() { echo "$(sc_dir):$(sc_cwd):$(sc_rec)"; }
sc_hand() { tmux set-option -p -t "$SCP" @cockpit_dir "$1"; }
sc_end() {                    # [reason]  SessionEnd, as wired: sub-end, its pane its own
    # TMUX too: the hook writes only in a tmux pane (#2069)
    feed "$(printf '{"session_id":"%s","hook_event_name":"SessionEnd","reason":"%s"}' "$SCU1" \
        "${1:-other}")"$'\n' env -u CLAUDE_CONFIG_DIR HOME="$SCH" TMUX_PANE="$SCP" TMUX="$SCTM" \
        "$DIR/scripts/agent-state" sub-end; }
scq() {                       # <queued option>|<buffers by the pane's name>
    printf '%s|%s' "$(tmux show-option -pqv -t "$SCP" @cockpit_review_queued)" \
        "$(tmux list-buffers -F '#{buffer_name}' 2>/dev/null | grep -cxF "cockpit-review-${SCP#%}" || :)"
}
sc_queue() { tmux set-buffer -b "cockpit-review-${SCP#%}" q \; \
    set-option -p -t "$SCP" @cockpit_review_queued "cockpit-review-${SCP#%}"; }
sc_fold() { tmux show-option -pqv -t "$SCP" @cockpit_folder; }
sc_endf() {                   # [board]: sc_end through $SCF's tmux, with TMUX set
    : > "$SCF/shown"; : > "$SCF/calls"
    feed "$(printf '{"session_id":"%s","hook_event_name":"SessionEnd","reason":"other"}' "$SCU1")"$'\n' \
        env -u CLAUDE_CONFIG_DIR HOME="$SCH" TMUX_PANE="$SCP" TMUX="$SOCKDIR/$SUITE_SOCK,0,0" \
            PATH="$SCF:$PATH" COCKPIT_TUI_BIN="${1:-$COCKPIT_TUI_BIN}" "$DIR/scripts/agent-state" sub-end
}
sc_board() {                  # the board's calls: how many --version, then how many workdir
    printf '%s,%s' "$(grep -cx -e --version "$SCF/calls")" "$(grep -c '^workdir ' "$SCF/calls")"
}
sc_endp() {                   # <payload> [word]: agent-state with that word through $SCF's tmux
    : > "$SCF/shown"
    feed "$1"$'\n' env -u CLAUDE_CONFIG_DIR HOME="$SCH" TMUX_PANE="$SCP" \
        TMUX="$SOCKDIR/$SUITE_SOCK,0,0" PATH="$SCF:$PATH" "$DIR/scripts/agent-state" "${@:2}"
}
sc_calls() {                  # <cwd>: how many tmux calls one prompt there makes
    : > "$SCN/calls"
    ( cd "$SCD" && feed "$(printf '{"session_id":"%s","cwd":"%s","hook_event_name":"UserPromptSubmit"}' \
        "$SCU1" "$1")"$'\n' env -u CLAUDE_CONFIG_DIR COCKPIT_TMUX="$SCN/tmux" \
            HOME="$SCH" TMUX="$SCTM" "$DIR/scripts/agent-state" session "$SCP" )
    wc -l < "$SCN/calls" | tr -d ' '
}
sc_sd() { tmux show-option -pqv -t "$SCP" @cockpit_resume_dir; }
sbst() {                      # <verb> <payload> [pane]: one hook, its payload on stdin
    # Each hook reads its pane from TMUX_PANE (#2112), and a second argument names nothing.
    printf '%s\n' "$2" 2> "${SBCFG%/*}/writer.err" |   # pipe kept: a row reads the writer's stderr
        env HOME="$HOME" CLAUDE_CONFIG_DIR="$SBCFG" TMUX="$SOCKDIR/$SB,0,0" TMUX_PANE="${3:-$SBP}" \
        "$DIR/scripts/agent-state" "$1" >/dev/null 2>&1; }
sbn() { "$TMUX_REAL" -L "$SB" show-option -pqv -t "${1:-$SBP}" @cockpit_subs; }
sbo() { "$TMUX_REAL" -L "$SB" display-message -p -t "$SBP" "#{$1}"; }
sbstop() {                    # <tasks json> [assistant text]: a Stop payload
    printf '{"session_id":"s1","hook_event_name":"Stop","last_assistant_message":"%s","background_tasks":[%s],"session_crons":[]}' \
        "${2:-ok}" "$1"; }
sbf() { "$TMUX_REAL" -L "$SB" display-message -p -t "$SBP" '#{E:@cockpit_fleet}' | plain; }
echo "== git.sh refusal is shown by tmux-review (#330) =="
# Every tmux call goes through a shim onto a private socket: never the user's server.
if need_tmux "git.sh refusal in tmux-review"; then :; else
RF="cockpit-rf-$$"; SOCKS="$SOCKS $RF"; GD=$(mktmpd); RFS=$(mktmpd)
( git init -q "$GD/r" && cd "$GD/r" && printf 'hi\n' > x &&
    printf 'x filter=a=b\n' > .gitattributes \
  && git config 'filter.a=b.clean' "touch $(tq "$GD/PWNED")" ) >/dev/null 2>&1
( git init -q -b main "$GD/ok" && cd "$GD/ok" && printf 'a\n' > y && git add y \
  && git -c user.name=t -c user.email=t@t commit -qm i && printf 'a\nb\n' > y ) >/dev/null 2>&1
"$TMUX_REAL" -L "$RF" -f /dev/null new-session -d -s t -x 100 -y 30 -c "$GD/r" \
    'exec -a claude bash' >/dev/null 2>&1
RFP=$("$TMUX_REAL" -L "$RF" list-panes -t t: -F '#{pane_id}')
RFSESS="$RFS/tmux-cockpit/review/${RFP#%}-$(git -C "$GD/r" rev-parse --show-toplevel | cksum | cut -d' ' -f1)"
mkdir -p "$GD/bin"
printf '#!/bin/sh\ntouch "%s/revdiff-ran"\n' "$GD" > "$GD/bin/revdiff"
cat > "$GD/bin/tmux" <<SHIMEOF
#!/bin/sh
case "\$1" in
    display-popup) for a; do :; done; sh -c "\$a" >/dev/null 2>&1; exit 0 ;;
    list-clients) echo '0 c1'; exit 0 ;;
    display-message) for a; do :; done; printf '%s\\n' "\$a" >> "$GD/msgs" ;;
esac
exec "$TMUX_REAL" -L "$RF" "\$@"
SHIMEOF
chmod +x "$GD/bin/revdiff" "$GD/bin/tmux"
rf() { env -u TMUX PATH="$GD/bin:$PATH" XDG_STATE_HOME="$RFS" "$@"; }
RFL="cockpit: refusing this repo: a git filter driver name contains '=' (see #331)"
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
# Negatives: a clean-config repo, a non-repo and a missing dir are not refused.
mkdir "$GD/plain"
is "git_refused: false for a repo, a non-repo and a missing dir" "no no no" \
   "$(bash -c '. "$1/git.sh"; for d in "$2" "$3" "$4"; do git_refused "$d" && printf "yes " || printf "no "; done' _ \
      "$DIR/scripts/lib" "$GD/ok" "$GD/plain" "$GD/missing" | sed 's/ $//')"
git -C "$GD/ok" checkout -q y; : > "$GD/msgs"
rf env REVIEW_CLIENT=c1 "$DIR/scripts/tmux-review" --loop "$GD/ok" "$RFS/ok-store" >"$GD/ok.out" 2>&1 \
    </dev/null; rfrc=$?
is "--loop on a clean repo: still 'no uncommitted changes', status 0" \
    "cockpit: no uncommitted changes in $GD/ok|0" "$(head -1 "$GD/msgs")|$rfrc"
fi
rm -rf "${GD:-/nonexistent-gd}"

ud() {                        # <fail -d from this call> <stdin> -> the loop's status
    rm -f "$UDD/n"; echo "$1" > "$UDD/from"; : > "$UDD/msgs"
    feed "$2" env -u TMUX PATH="$UDD/bin:$PATH" XDG_STATE_HOME="$UDD/st" REVIEW_CLIENT=c1 \
        "$DIR/scripts/tmux-review" --loop "$UDD/r" "$UDD/store" >/dev/null 2>&1
}
sig_left() {                  # <a copy's TMPDIR> -> the processes carrying it: "0", or count and
    local p n o end=$((SECONDS + 10))    # names. Read again, up to 10 s: one on its way
    # out is none, and a pane that watches its run's pid takes about a second to see it gone
    while :; do
        n=0 o=""
        for p in /proc/[0-9]*; do
            tr '\0' '\n' 2>/dev/null < "$p/environ" | grep -qxF "TMPDIR=$1" || continue
            n=$((n + 1)); o="$o [$(tr '\0' ' ' 2>/dev/null < "$p/cmdline")]"
        done
        [ "$n" != 0 ] && [ "$SECONDS" -lt "$end" ] || break
        sleep 0.1
    done
    printf '%s%s' "$n" "$o"
}
pane_argv() {                 # <a copy's TMUX_TMPDIR> -> its suite server's pane's argv, a line
    local s p=""
    for s in "$1"/tmux-*/cockpit-suite-*; do
        [ -S "$s" ] && p=$("$TMUX_REAL" -S "$s" display-message -p -t suite '#{pane_pid}')
    done 2>/dev/null
    tr '\0' ' ' 2>/dev/null < "/proc/${p:-0}/cmdline"; echo
}
srv_term() {                  # <a copy's TMUX_TMPDIR> -> each such server is sent a TERM
    local p c
    for p in /proc/[0-9]*; do
        c=""; read -r c 2>/dev/null < "$p/comm"
        [ "$c" = "tmux: server" ] || continue
        case $(tr '\0' ' ' 2>/dev/null < "$p/cmdline") in
            *" -L cockpit-suite-"*) ;;
            *) continue ;;
        esac
        tr '\0' '\n' 2>/dev/null < "$p/environ" | grep -qxF "TMUX_TMPDIR=$1" \
            && kill -TERM "${p#/proc/}"
    done
    return 0
}
sg_run() {
    local c="" rc
    rm -rf "${SG:?}/t" "${SG:?}/s"; mkdir -p "$SG/t" "$SG/s"
    local d=(); ! sig_dfl "$1" || d=(--default-signal="$1")
    ( cd "$SG" && PATH="${3:+$3:}$PATH" exec env "${d[@]}" -u TMUX TMPDIR="$SG/t" \
        TMUX_TMPDIR="$SG/s" bash "tests/$2.sh" ) </dev/null >/dev/null 2>&1 & sg_p=$!
    until_out '?*' ls "$SG/t/started" >/dev/null
    [ -z "${3:-}" ] || pane_argv "$SG/s" >> "$SG/panes"
    read -r c 2>/dev/null < "/proc/$sg_p/comm"
    [ "$c" != bash ] || kill -"$1" "$sg_p" 2>/dev/null
    wait "$sg_p" 2>/dev/null; rc=$?
    printf '%s|%s|%s|%s' "$rc" "$(sig_left "$SG/t")" "$(ls -A "$SG/t" | tr '\n' ,)" \
        "$(listeners_in "$SG/s")"
    # Whatever a red run left: ended by its own socket, or by srv_term when that is gone.
    sock_sweep "$SG/s"; srv_term "$SG/s"
}
sg_pane() {                   # [a folder to put first on PATH] -> the pane's argv, its pid as
    local a                   # PID and the copy's state folder as STATE
    rm -rf "${SG:?}/t" "${SG:?}/s"; mkdir -p "$SG/t" "$SG/s"
    ( cd "$SG" && PATH="${1:+$1:}$PATH" exec env -u TMUX TMPDIR="$SG/t" TMUX_TMPDIR="$SG/s" \
        bash tests/pan.sh ) </dev/null >/dev/null 2>&1
    a=$(sed "s/--pid=$(cat "$SG/t/pid" 2>/dev/null) /--pid=PID /" "$SG/t/argv" 2>/dev/null; echo .)
    a=${a%.}; printf '%s' "${a/"$SG/t/"tmp.*"/pane/idle"/STATE/pane/idle}"
}
s2_run() {                    # <copy> <signal> [2nd] -> status|carriers|left|listeners|sockets
    local c="" a="" rc g d=() k=$1 h=in  # the last signal goes to the group in the cleanup
    [ $# -lt 3 ] || h=started
    rm -rf "${S2:?}/t" "${S2:?}/s"; mkdir -p "$S2/t" "$S2/s"
    for g in HUP INT TERM; do ! sig_dfl "$g" || d+=(--default-signal="$g"); done
    ( cd "$S2" && PATH="$S2/notail:$PATH" exec env "${d[@]}" -u TMUX TMPDIR="$S2/t" \
        TMUX_TMPDIR="$S2/s" setsid bash "tests/$k.sh" ) </dev/null >/dev/null 2>&1 & s2_p=$!
    # signalled only once /proc names it, its comm bash and its argv[1] the copy; a failed check,
    # a kill that fails or a hold never reached is named in place of the status (#1208)
    if ! until_out '?*' ls "$S2/t/$h" >/dev/null; then c="no hold: $h"
    else
        pane_argv "$S2/s" >> "$S2/panes"
        read -r c 2>/dev/null < "/proc/$s2_p/comm"
        a=$(tr '\0' '\n' 2>/dev/null < "/proc/$s2_p/cmdline" | sed -n 2p)
        if [ "$c" != bash ] || [ "$a" != "tests/$k.sh" ]; then c="no signal: comm [$c] argv [$a]"
        else
            c=""
            [ $# -lt 3 ] || { kill -"$2" "$s2_p" 2>/dev/null || c="no signal: kill $2"; shift; }
            if until_out '?*' ls "$S2/t/in" >/dev/null; then
                kill -"$2" -- "-$s2_p" 2>/dev/null || c="no signal: kill $2"
            else c="no hold: in"
            fi
        fi
    fi
    # ends the hold in the cleanup, if a run is left to read
    [ ! -p "$S2/t/pf" ] || printf '\n' 1<>"$S2/t/pf"
    wait "$s2_p" 2>/dev/null; rc=$?
    [ ! -e "$S2/t/traps" ] || mv "$S2/t/traps" "$S2/traps.$k"
    printf '%s|%s|%s|%s|%s' "${c:-$rc}" "$(sig_left "$S2/t")" "$(ls -A "$S2/t" | tr '\n' ,)" \
        "$(listeners_in "$S2/s")" "$(ls -A "$S2"/s/tmux-* 2>/dev/null | tr '\n' ,)"
    # Whatever a red run left: ended by its own socket, or by srv_term when that is gone.
    sock_sweep "$S2/s"; srv_term "$S2/s"
}
nb_run() {
    local rc w k h t="$NB/$1"
    rm -f "$t/real" "$t/sock" "$t/handed"
    ( cd "$NB" && exec env -u TMUX -u COCKPIT_SUITE_NB -u XDG_RUNTIME_DIR "${@:2}" \
        TMPDIR="$t" TMUX_TMPDIR="$NB/s" bash tests/pre.sh ) </dev/null >/dev/null 2>"$NB/err"
    rc=$?
    w=$(cat "$t/real" 2>/dev/null); k=$(cat "$t/sock" 2>/dev/null); h=$(cat "$t/handed" 2>/dev/null)
    rm -f "$t/real" "$t/sock" "$t/handed"
    [ -z "$w" ] || [ "$h" != "${w%/flop/tmux}" ] || h=own
    case $w in
    "$nb_rt"/cnb.??????/flop/tmux) w=RT/flop/tmux ;;
    "$nb_rt2"/cnb.??????/flop/tmux) w=RT2/flop/tmux ;;
    "$t"/tmp.*/flop/tmux) w=STATE/flop/tmux ;;
    esac
    case $k in "$nb_ss"/tmux-*/cockpit-suite-*) k=S ;; esac
    printf '%s|%s|%s|%s' "$rc" "$w" "$k" "$h"
}
nb_no() { grep -c 'set XDG_RUNTIME_DIR to a folder that exists' "$NB/err"; }
il_load() {                   # <n> <HOME's folder name> <example config> -> binding|agents set
    local h="$ILD/$2" s="cockpit-il-$$-$1" a
    mkdir -p "$h/.tmux/plugins"; [ -e "$h/.tmux/plugins/tmux-cockpit" ] ||
        ln -s "$DIR" "$h/.tmux/plugins/tmux-cockpit"
    ( cd "$ILD/wd" && HOME="$h" exec "$TMUX_REAL" -L "$s" -f /dev/null new-session -d -s t \
        -c "$ILD/wd" 'exec sleep 300' ) >/dev/null 2>&1
    # From the block's own folder: what a bare line runs out of the path, it runs in the
    # cwd of the client that sourced the config, and the last row looks for it here.
    ( cd "$ILD/wd" && exec "$TMUX_REAL" -L "$s" source-file "$DIR/examples/$3" ) >/dev/null 2>&1
    until_out '?*' "$TMUX_REAL" -L "$s" show-option -gqv @cockpit_agents >/dev/null
    a=$("$TMUX_REAL" -L "$s" show-option -gqv @cockpit_agents 2>/dev/null)
    printf '%s|%s' "$("$TMUX_REAL" -L "$s" list-keys -T prefix w 2>/dev/null |
        grep -c cockpit-board)" "${a:+set}"
    "$TMUX_REAL" -L "$s" kill-server >/dev/null 2>&1
}
olrun() {                     # olrun <n> -- start the picker; wait for its rows
    : > "$OLD/hold"
    "$TMUX_REAL" -L "$OL" send-keys -t "$OLP" \
        "clear; '$DIR/scripts/tmux-open-path' --pick c1 '$OLP'; echo OLDONE$1=\$?" Enter
    until_cap "$OL" "$OLP" '*three.txt*'
}
oldone() { until_cap "$OL" "$OLP" "*OLDONE$1=[0-9]*"; }
olnwin() { "$TMUX_REAL" -L "$OL" list-windows -t t | grep -c .; }
olgo() {                      # let the editor write; wait for its line and its window to close
    rm -f "$OLD/hold"; until_file "$OLLOG" '*OPEN*'; until_out 1 olnwin
}
olcap() { "$TMUX_REAL" -L "$OL" capture-pane -p -J -t "$OLP"; }
olkey() { "$TMUX_REAL" -L "$OL" send-keys -t "$OLP" "$@"; }
okrun() {                     # okrun <key> [bin] -- the log after a pick answering <key>
    # OKLC: a LOCPATH dir to run in its en_US.UTF-8 (#842); OKHOME: the HOME, else $OKT;
    # OKLINE: the clicked line, else "a.txt b.txt"
    : > "$OKL"
    env -i COCKPIT_TUI_BOUND="$COCKPIT_TUI_BOUND" \
        ${OKLC:+"LOCPATH=$OKLC"} ${OKLC:+LC_ALL=en_US.UTF-8} \
        PATH="$OKT" HOME="${OKHOME:-$OKT}" TMUX_LOG="$OKL" CLICK_DIR="$OKT/w" \
        CLICK_LINE="${OKLINE:-a.txt b.txt}" \
        OPEN_EDITOR=ed PICK_KEY="$1" PICK_RC="${PICK_RC:-0}" COCKPIT_TUI_BIN="${2:-$OPTUI}" \
        bash "$DIR/scripts/tmux-open-path" ${OKARG---pick} c1 %1 </dev/null >/dev/null 2>"$OKT/err"
    echo "rc=$?"; cat "$OKL"
}
ok_old() {                    # ok_old <version>: a cockpit-tui at <version> that predates --copy
    {   # each --version logged to ovcalls (#2155)
        printf '#!/bin/sh\n[ "$1" != --version ] || { echo x >> %s\n' "$(tq "$OKT/ovcalls")"
        printf '    echo "cockpit-tui %s"; exit 0; }\n' "$1"
        # `workdir` answers CLICK_DIR, which the stub tmux names, as optui's (#2640, #2467)
        printf '%s\n' '[ "$1" != workdir ] || [ -z "${CLICK_DIR:-}" ] || { printf "%s\\n" "$CLICK_DIR"; exit 0; }'
        printf '[ "$1" != workdir ] || exec %s workdir "$2"\n' "$(tq "$COCKPIT_TUI_BIN")"
        printf 'while read -r _; do :; done\n'
        printf 'echo "cockpit-tui: pick: unknown argument --copy" >&2\nexit 2\n'
    } > "$OKT/old-tui-v"; chmod +x "$OKT/old-tui-v"
}
hxgo() {                      # hxgo <n> -- run the pick re-entry; wait for it. HXHOME: its HOME
    : > "$HXL"; : > "$HXA"
    "$TMUX_REAL" -L "$HX" send-keys \
        -t "$HXP" "clear; ${HXHOME:+HOME=$(tq "$HXHOME") }PATH=$(tq "$HXB"):\$PATH $(
        )COCKPIT_TUI_BIN=$(tq "$HXD/tui") $(
        )'$DIR/scripts/tmux-open-path' --pick c1 '$HXP'; echo HXDONE$1=\$?" Enter
    until_cap "$HX" "$HXP" "*HXDONE$1=[0-9]*"
}
hxlive() { grep -F 'touch' "$HXL" | grep -vF -- "$(tq "$HXED") " | sed 's/##//g' | grep -c '#'; }
hxseen() { grep -c -F 'touch' "$HXL"; }
bq() { env PATH="$GD/bin:$PATH" COCKPIT_TUI_BIN="$GD/bin/cockpit-tui" TMUX="$BQSOCK,0,0" \
        "$DIR/scripts/tmux-branch" "$@" </dev/null 2>&1
}
ct_set() {                    # <light|dark> (the client) <theme option>: the set the popup drew
    local bg='#101010'; [ "$1" = light ] && bg='#f0f0f0'
    "$TMUX_REAL" -L "$CTO" set -g window-style "bg=$bg"
    until_out "$1" "$TMUX_REAL" -L "$CT" list-clients -F '#{client_theme}'
    "$TMUX_REAL" -L "$CT" set -s theme "$2"
    "$TMUX_REAL" -L "$CTO" send-keys -t o F5
    until_cap "$CTO" o '*pick>*'
    local got=none i
    for i in $(seq 1 "$POLLS"); do   # 'pick>' can be up a frame before the rows' colours
        case "$("$TMUX_REAL" -L "$CTO" capture-pane -ep -t o)" in
            *'38;2;27;30;36'*) got=light; break ;;
            *'38;2;230;228;223'*) got=dark; break ;;
        esac
        sleep 0.1
    done
    "$TMUX_REAL" -L "$CTO" send-keys -t o Escape
    # A popup still up would hand its colours to the next case: fail this one. Its border title
    # tells, not the picker's prompt, which goes as the picker leaves its screen (#2776).
    if until_out shut popup_shut "$CTO" o ' theme '; then printf %s "$got"
    else printf 'stuck: the popup did not close'; fi
}
dbt() { "$TMUX_REAL" -L "$DB" "$@"; }
dbsess() { dbt display-message -p -t "$1" '#{@cockpit_sess_nb}'; }
dbpolled() {                  # <seq>: how many poller checks one sweep with that seq made
    : > "$DBD/polled"
    env -u COCKPIT_NO_AUTOSTART PATH="$DBD/pt:$PATH" TMUX="$SOCKDIR/$DB,0,0" \
        "$DIR/scripts/agent-state" sweep "$1" >/dev/null 2>&1
    grep -c . "$DBD/polled"
}
gbt() { "$TMUX_REAL" -L "$GB" "$@"; }
gbstock() { "$TMUX_REAL" -S "$GBD/ref" -f /dev/null start-server \; list-keys -N -T prefix -- "$1" \
        2>/dev/null; rm -f "$GBD/ref"
}
gbline() { "$TMUX_REAL" -S "$GBD/ref" -f /dev/null start-server \; list-keys -T prefix -- "$1" \
        2>/dev/null; rm -f "$GBD/ref"
}
gbload() { gbt set -g "$1" "$2" >/dev/null 2>&1; reload_on "$GB"; }
mvrun() {                     # mvrun <click line> <args...> -- the log after one run
    # MVLC: a LOCPATH dir to run in its en_US.UTF-8 (#842)
    : > "$MVL"; rm -f "$MVL".once*
    env -i COCKPIT_TUI_BOUND="$COCKPIT_TUI_BOUND" \
        ${MVLC:+"LOCPATH=$MVLC"} ${MVLC:+LC_ALL=en_US.UTF-8} \
        PATH="$MV/bin" HOME="$MV" TMUX_LOG="$MVL" CLICK_DIR="$MV/w" CLICK_LINE="$1" \
        OPEN_EDITOR="${MV_ED-ed}" TOUCH="${TOUCH:-}" MV_VER="${MV_VER:-}" \
        COCKPIT_TUI_BIN="${MV_BIN:-$MV/bin/cockpit-tui}" MD_VIEW="${MD_VIEW:-}" \
            VIEW_OUT="${VIEW_OUT-}" \
        VIEW_ERR="${VIEW_ERR:-}" VIEW_RC="${VIEW_RC:-}" PICK_KEY="${PICK_KEY:-0}" \
            POPUP_RC="${POPUP_RC:-}" NO_CLIENT="${NO_CLIENT:-}" NEWWIN_RC="${NEWWIN_RC:-}" \
        VIEW_ONCE="${VIEW_ONCE:-}" VIEW_ENV="${VIEW_ENV:-}" ${FUNCNEST:+FUNCNEST="$FUNCNEST"} \
            NEWWIN_SH="${NEWWIN_SH:-}" RUNSH_SH="${RUNSH_SH:-}" POPUP_SH="${POPUP_SH:-}" \
        bash "${MV_SCRIPT:-$DIR/scripts/tmux-open-path}" "${@:2}" </dev/null >/dev/null 2>"$MV/err"
    printf '%s' "$?" > "$MV/rc"   # for a row that must tell "opens nothing" from a crash (#842)
    cat "$MVL"
}
mvat() {                      # mvat <editor> <file> <line>; TOUCH and VIEW_OUT from the caller
    local l
    l=$(MV_ED=$1 mvrun '' --view c1 %1 "$2" "$3" | sed -n 's/^NEWWIN //p')
    [ -n "$l" ] || { printf 'no window'; return; }
    l=${l#"$1"}; l=${l# }; case $l in +*' '*) l=${l%% *} ;; *) l= ;; esac; printf %s "$l"
}
askrun() { MV_SCRIPT="$MV/s/tmux-open-path" VIEW_ONCE=1 VIEW_OUT="$1" mvrun '' "${@:2}"; }
bkrun() {                     # <stored> <sent> [inject] -> basket_clear's rc, then the option
    "$TMUX_REAL" -L "$BK" set-option -p -t "$BKP" @cockpit_basket "$1"
    printf '%s' "$2" > "$BKD/sent"; rm -f "$BKD/inject"; [ -z "${3:-}" ] || : > "$BKD/inject"
    ( PATH="$BKD/bin:$PATH"; . "$DIR/scripts/lib/pane.sh"; . "$DIR/scripts/lib/basket.sh"
      basket_clear "$BKP" "$BKD/sent"; echo "rc=$?" )
    "$TMUX_REAL" -L "$BK" show-options -pqv -t "$BKP" @cockpit_basket
}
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
# H: a probe format cut at each of its calls is a prefix of the whole, and some J cuts it.
# The guard on B: a clock that never jumps would pass B with nothing cut.
ckt set -g @ck_a 1
CKN=$(ckcount ckt display -p 'A#{@ck_a}B')
ckh="" ckhx="" ckw=A1B
for j in $(seq 1 "$CKN"); do
    g=$(ckat "$j" ckt display -p 'A#{@ck_a}B')
    case $ckw in "$g") ;; "$g"*) ckh="cut" ;; *) ckhx="$ckhx J=$j [$g]" ;; esac
done
is "the stepped clock cuts tmux's formats, each cut a prefix of the whole" \
    "cut" "${ckh:-none of $CKN calls}$ckhx"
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
# cut_server's own failure: a preloaded server that never starts (-c with no folder, which the
# client refuses before it starts one) is a failure, never the skip a live server without the
# .so gets.
CKX="cockpit-cutx-$$"; SOCKS="$SOCKS $CKX"; mkdir -p "$CKD/x"
cut_server "$CKD/x" "$CKX" -d -c; ckr=$?
is "a cut server that does not start is a failure, not a skip" \
    "1|the preloaded server did not start or died (pid [])" "$ckr|$CUT_WHY"
fi
ckt kill-server
fi

cqt() { "${CQSTAND:-$TMUX_REAL}" -L "$CQ" "$@" 2>/dev/null; }
cqserver() {
    CQ=$1; SOCKS="$SOCKS $CQ"; CQD=$(mktmpd); mkdir -p "$CQD/bin" "$CQD/w"
    cut_server "$CQD" "$CQ" -d -s t -x 80 -y 24 -c "$CQD/w" 'exec -a claude sleep 3600' || return
    CQP=$(cqt display -p -t t: '#{pane_id}')
    # Each call it passes on adds one line to inv: the server's clock calls so far, then its words,
    # each newline in them a blank (the joined read's option records hold one). While an every file
    # names a J (cqevery), it arms the clock at that J again before each of the hook's reads, so a
    # read the hook takes again after a cut (#2704) is cut at the same J. An every file of more lines
    # gives each read the next one, and its last line to each read after that.
    cat > "$CQD/bin/tmux" <<CQSHIM
#!/bin/sh
printf '%s %s\n' "\$(cat "$CQD/log" 2>/dev/null | wc -l)" "\$(printf '%s' "\$*" | tr '\n' ' ')" \
    >> "$CQD/inv"
case "\$1 \$2" in
    "-u show-options") [ ! -e "$CQD/every" ] || { "$CQD/cutarm" "\$(head -n 1 "$CQD/every")"
        [ "\$(wc -l < "$CQD/every")" -lt 2 ] || sed -i 1d "$CQD/every"; } ;;
esac
# #2719: while a between file holds a count, each call that writes running adds one, and the
# second, a state write sent again, finds needs-input written just before it, as a newer hook's.
if [ -e "$CQD/between" ]; then
    case "\$*" in *"@panestate running"*)
        n=\$((\$(cat "$CQD/between") + 1)); echo "\$n" > "$CQD/between"
        if [ "\$n" = 2 ]; then
            # with an ask file, a newer hook's ask: its key and text, then its needs-input
            [ ! -e "$CQD/ask" ] || "$TMUX_REAL" -L "$CQ" set -p -t "$CQP" @panestate_ask a1/Bash \; \
                set -p -t "$CQP" @panestate_msg 'second ask'
            # with a quiet file, no newer write at all
            [ -e "$CQD/quiet" ] || "$TMUX_REAL" -L "$CQ" set -p -t "$CQP" @panestate needs-input
            # and with a second file, the clock is armed again for the call sent again
            [ ! -e "$CQD/second" ] || "$CQD/cutarm" "\$(cat "$CQD/second")"
        fi ;;
    esac
fi
# #2755: while a late file names n, the run's n-th call, inv's n-th line, sleeps past the hook's
# 2 s bound before the server sees it, as on a busy machine: in every run, or in the first alone
# with once on the file's second line.
if [ -e "$CQD/late" ] && [ "\$(wc -l < "$CQD/inv")" = "\$(head -n 1 "$CQD/late")" ]; then
    [ "\$(sed -n 2p "$CQD/late")" != once ] || rm -f "$CQD/late"
    sleep 4
fi
# #2817: while a halt file names n, the run's n-th call says so in the file halted, then waits up
# to 1 s for a go file before the server sees it, so a row can stop the server in that gap, and
# makes the file nogo when none came. While a nest file names n, the n-th call runs the script
# nestrun first. Each file goes once it fired.
if [ -e "$CQD/halt" ] && [ "\$(wc -l < "$CQD/inv")" = "\$(cat "$CQD/halt")" ]; then
    rm -f "$CQD/halt"; : > "$CQD/halted"; i=0
    while [ ! -e "$CQD/go" ] && [ \$((i += 1)) -le 100 ]; do sleep 0.01; done
    [ -e "$CQD/go" ] || : > "$CQD/nogo"
fi
if [ -e "$CQD/nest" ] && [ "\$(wc -l < "$CQD/inv")" = "\$(cat "$CQD/nest")" ]; then
    rm -f "$CQD/nest"; "$CQD/nestrun"
fi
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
cqA() { cqhook error "$CQP" "$CQD/fail.json" "$CQD/cfg" "$SOCKDIR/$CQ,0,0"; }
cqB() { cqhook sub-end "$CQP" "$CQD/end.json" "$CQD/cfg"$'\001' "$SOCKDIR/$CQ,0,0"; }
cqC() { cqhook sub-end "$CQP" "$CQD/end.json" "" "$SOCKDIR/$CQ,0,0"; }
cqD() { cqhook needs-input "$CQP" "$CQD/ask.json" "" "$SOCKDIR/$CQ,0,0"; }
cqE() { cqhook sub-reconcile "$CQP" "$CQD/stop.json" "$CQD/cfg" "$SOCKDIR/$CQ,0,0"; }
cqF() { cqhook notify "$CQP" "$CQD/idle.json" "$CQD/cfg" "$SOCKDIR/$CQ,0,0"; }
cqG() { cqhook notify "$CQP" "$CQD/notice.json" "" "$SOCKDIR/$CQ,0,0"; }
cqH() { cqhook post-tool "$CQP" "$CQD/post.json" "" "$SOCKDIR/$CQ,0,0"; }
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
    for k in review snb sne nb ne fleet cells; do a+=(\; set -g "@cockpit_fmt_$k" ''); done
    a+=(\; set -g @cockpit_fmt_state '#{?#{@panestate},#{@panestate},idle}')
    cqt "${a[@]}"
}
cqat() {
    local j=$1; shift
    wc -l < "$CQD/log" | tr -d ' ' > "$CQD/base"; "$CQD/cutarm" "$j"; "$@"; "$CQD/cutarm" 0
}
cqevery() { printf '%s\n' "$1" > "$CQD/every"; cqat "$@"; rm -f "$CQD/every"; }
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
cqland() {
    local name=$1 f=$2 want=$3 got n=0
    shift 3
    while [ $((n += 1)) -le 3 ]; do
        cqt "$@"
        got=$(cqread "$f") && [ "$got" = "$want" ] && return 0
    done
    echo "setup $name did not land in 3 tries: got [$got]"
    return 1
}
cqjs() {
    local n=$1 w=${2:-$(($1 + 1))}
    { seq 1 "$((n + 1))" | awk -v w="$w" '$1 % 10 == 0 || $1 >= w - 5'
      awk -v n="$n" '{ s[NR] = $1 } END { s[NR + 1] = n + 1
          for (i = 1; i <= NR; i++) {
              for (j = s[i] + 1; j <= s[i] + 40 && j <= n + 1; j++) print j
              for (j = s[i + 1] - 39; j <= s[i + 1]; j++) if (j > s[i]) print j
          } }' "$CQD/inv"
    } | sort -nu
}
cqwalk_hook() {               # <run> <verb> <state> <message> <new state> <tail: msg|since|unstamp> [new window] [dir record] [ask key]
    local run=$1 verb=$2 s0=$3 m0=$4 s1=$5 tail=$6 w1=${7:-$5} rec=${8:-=/b} k0=${9:-} j g st win msg since ask tl t0="" w arm hit
    local b c n nw counted="" k=0 js=""
    CQHIT=0 CQHITJ="" CQHITLOST=0 CQHITLOSTJ="" CQMISS=0 CQMISSJ="" CQOWNJ=""
    CQBAD=0 CQOWN=0 CQ1="" CQRB=0 CQR1="" CQRJ="" CQKEPT=0 CQNOREAD=""
    # unstamp: the run starts stamped, and the tail ran when the stamp is gone, as done leaves the
    # message as it is.
    [ "$tail" != unstamp ] || t0=1000
    : > "$CQD/reasons"
    w="@panestate $s1"; [ -n "$s1" ] || w="set-option -pu -t $CQP @panestate"
    # #1703: one extra clock call in the count's run moves its CQN and CQW, and so every J the walk
    # places by them. The count is taken again until two runs agree on both, up to five runs: the
    # first run after new formats or sums also rewrites the sums once, so it never agrees with the
    # next. With none agreeing the walk ends in its own words.
    CQN="" CQW=""
    while [ $((k += 1)) -le 5 ]; do
        cqreset "$s0" "$rec" "$m0" "$k0" "$t0"; : > "$CQD/inv"; n=$(cqcount "$run")
        nw=$(awk -v w="$w" 'index($0, w) { print $1 + 1; exit }' "$CQD/inv")
        case " $counted " in *" $n/$nw "*) CQN=$n CQW=$nw; break ;; esac
        counted="${counted:+$counted }$n/$nw"
    done
    if [ -n "$CQN" ]; then
        js=$(cqjs "$CQN" "${CQW:-$((CQN + 1))}")
    else
        CQNOREAD="no two of 5 counts of $run agree on its calls and its write's call [$counted]"
        echo "$CQNOREAD" >> "$CQD/reasons"
    fi
    CQCALLS=$(awk '{ printf "%s%s %s at %s", (NR > 1 ? ", " : ""), $2, $3, $1 }' "$CQD/inv")
    for j in $js; do
        # a J before the write cuts each read the hook takes (#2704), one in the write cuts once
        arm=cqat; [ "$j" -ge "${CQW:-$((CQN + 1))}" ] || arm=cqevery
        # a run that meets tmux's own bound three times, or a check read that never comes whole,
        # ends the walk, its words in the rows
        g=$(cqstep cqreset "$CQD/inv" "$arm" "$j" "$run" "$s0" "$rec" "$m0" "$k0" "$t0") ||
            { CQNOREAD=$g; echo "$g" >> "$CQD/reasons"; break; }
        g=$(cqread "$CQF") || { CQNOREAD=$g; echo "$g at J=$j" >> "$CQD/reasons"; break; }
        IFS='|' read -r st win msg since ask <<<"$g"
        tl=1
        case $tail in
            msg) [ -z "$msg" ] || tl="" ;;
            unstamp) [ -z "$since" ] || tl="" ;;
            *) [ -n "$since" ] || tl="" ;;
        esac
        if [ "$j" -lt "${CQW:-1}" ]; then
            if [ "$st|$win" = "$s1|$w1" ] && [ -n "$tl" ] &&
                { [ "$verb" != needs-input ] || [ "$ask" = a1/Bash ]; }; then :
            elif [ "$st|$win|$msg|$since|$ask" = "$s0|$s0|$m0|$t0|$k0" ] &&
                grep -q "tmux-cockpit: cockpit-tui hook $verb " "$CQD/inv"; then
                sed -n "s/.*tmux-cockpit: cockpit-tui hook $verb //p" \
                    "$CQD/inv" | sed "s/$CQP/%P/g" >> "$CQD/reasons"
            elif [ "$st|$win|$msg|$since|$ask" = "$s0|$s0|$m0|$t0|$k0" ] &&
                ! grep -q 'tmux-cockpit: ' "$CQD/inv"; then
                echo "gone pane, nothing said" >> "$CQD/reasons"
            else
                CQRB=$((CQRB + 1)); [ -n "$CQR1" ] || CQR1="J=$j [$g]"; CQRJ="${CQRJ:+$CQRJ }$j"
            fi
            continue
        fi
        if [ "$st" = "$s1" ] && [ "$win" = "$w1" ]; then :
        elif [ "$st" = "$s0" ] && [ "$win" = "$s0" ] && [ -n "$tl" ]; then
            CQOWN=$((CQOWN + 1)) CQOWNJ="${CQOWNJ:+$CQOWNJ,}$j"
        else
            CQBAD=$((CQBAD + 1)); [ -n "$CQ1" ] || CQ1="J=$j [$g]"
        fi
        [ -z "$m0" ] || [ "$msg" != "$m0" ] || CQKEPT=$((CQKEPT + 1))
        [ "$verb" = needs-input ] || continue
        # #1703: whether this run's cut hit the ask key's own name. tests/cutclock.c counts the
        # server's clock calls from the arm and cuts the J-th, so an extra call earlier in one run
        # moves that run's cut (CI's key=2). Each run is placed by its own inv: cqat wrote the
        # log's count to base just before the arm, and the cut call is the last whose count less
        # base is below J. set-option expands its name with format_expand, which reads the clock
        # once at its start (tmux 3.8 format.c:6912) and again in format_expand1's
        # format_check_time (format.c:6717). A cut on the start moves both reads and cuts nothing,
        # so a name is cut at its second clock call, as the #2785 block's list-buffers row and the
        # #2704 rows' "at J=2" find. ask_writes (tui/src/panestate.rs) puts the key's set first in
        # the write, so a hit is J two past the write's own count, c. An extra clock call inside
        # the write itself is not seen.
        b=$(cat "$CQD/base")
        hit=$(awk -v w="$w" -v j="$j" -v b="$b" '
            { m = !f && index($0, w) > 0; if (m) { f = 1; c = $1 - b } }
            $1 - b < j { h = m && j - ($1 - b) == 2 }
            END { print h + 0, c }' "$CQD/inv")
        c=${hit#* } hit=${hit%% *}
        if [ "$hit" = 1 ]; then
            CQHIT=$((CQHIT + 1)) CQHITJ="${CQHITJ:+$CQHITJ,}$j/$c"
            [ "$ask" = a1/Bash ] ||
                CQHITLOST=$((CQHITLOST + 1)) CQHITLOSTJ="${CQHITLOSTJ:+$CQHITLOSTJ,}$j/$c"
        elif [ "$ask" != a1/Bash ]; then
            CQMISS=$((CQMISS + 1)) CQMISSJ="${CQMISSJ:+$CQMISSJ,}$j/$c"
        fi
    done
    CQREASONS=$(sort -u "$CQD/reasons" | paste -sd'|')
}
cqsum() {
    local oj=""
    [ -z "${2:-}" ] || [ "$CQOWN" = "$2" ] || oj=" at J=$CQOWNJ"
    printf '%sbad=%s own=%s%s%s%s' "${CQNOREAD:+$CQNOREAD, }" "$CQBAD" "$CQOWN" "$oj" "$1" \
        "${CQ1:+, first $CQ1 of $CQN calls}"
}
cqsetup() {
    printf '%s\n' '{"hook_event_name":"SessionEnd","reason":"other"}' > "$CQD/end.json"
    # A failed tool: error's hook writes running with the pane's own part (#2112).
    printf '%s\n' '{"hook_event_name":"PostToolUseFailure","tool_name":"Bash","error":"x","is_interrupt":false}' \
        > "$CQD/fail.json"
    cqask='{"hook_event_name":"PermissionRequest","agent_id":"a1","tool_name":"Bash",'
    printf '%s"tool_input":{"command":"ls -l"}}\n' "$cqask" > "$CQD/ask.json"
    # A Notification's idle and its permission prompt: notify's hook writes idle or needs-input with
    # the pane's own part, needs-input after the text, by the read of whether the pane waits (#2112).
    printf '%s\n' '{"hook_event_name":"Notification","notification_type":"idle_prompt"}' > "$CQD/idle.json"
    printf '%s\n' '{"hook_event_name":"Notification","notification_type":"permission_prompt","message":"m"}' \
        > "$CQD/notice.json"
    # #2719: the asking agent's PostToolUse of the tool it asked for: post-tool's hook writes running
    # over its needs-input, its key a1/Bash passing the test.
    printf '%s\n' '{"hook_event_name":"PostToolUse","agent_id":"a1","tool_name":"Bash","tool_input":{"command":"ls -l"},"tool_response":{}}' \
        > "$CQD/post.json"
    CQF='#{@panestate}|#{@cockpit_win_state}|#{@panestate_msg}|#{@panestate_since}|#{@panestate_ask}'
    cqrw="exited 1: cockpit-tui: hook: tmux gave no answer to the pane read of %P"
    cqcut="exited 1: cockpit-tui: hook: tmux cut the pane read of %P"
    # The hook reads every global option in one show-options -g with no name, each record ended like
    # a pane read, and a cut line, which may have lost its name, names every option asked (#2608).
    cqopt="exited 1: cockpit-tui: hook: tmux cut the option read of @cockpit_trace,"
    cqopt+=" @cockpit_plugin_subagent-log, @cockpit_plugin_session, @cockpit_plugin_wake,"
    cqopt+=" @cockpit_plugin_pane-state, @cockpit_plugin_review-gate, @cockpit_plugin_writes,"
    cqopt+=" @cockpit_rewake_cap"
    cqreset needs-input = ask ""; cqB
}
cq810() {                     # the run's start: cqreset with a stamp, cheap formats, values at 9
    cqreset needs-input = ask "" 5
    cqt set -g @cockpit_fmt_snb 1 \; set -g @cockpit_fmt_sne 2 \; set -g @cockpit_fmt_cells 7 \
        \; set -g @cockpit_fmt_nb 3 \; set -g @cockpit_fmt_ne 4 \; set -g @cockpit_fmt_fleet f \
        \; set -g @cockpit_fmt_review r \; set -t t: @cockpit_sess_nb 9 \; set -t t: @cockpit_sess_ne 9 \
        \; set -t t: @cockpit_ctx_all 9 \; set -g @cockpit_fleet_nb 9 \; set -g @cockpit_fleet_ne 9 \
        \; set -g @cockpit_fleet 9 \; set -w -t "$CQP" @cockpit_win_state 9 \
        \; set -w -t "$CQP" @cockpit_win_review 9
    : > "$CQD/inv"
}
echo "== agent-state (#1450): a Stop's done, counts and folder, a Notification's writes, the resends and account-auto =="
# The #1450 block's walks of a Stop's done, counts and folder, a Notification's writes, the
# resends and account-auto, on a cut server of their own, so that par.sh runs them on a shard
# of their own. The helpers are that block's, and cqsetup gives the server its inputs and stamp.
if need_tmux "agent-state cut name, Stop and resends"; then :; else
cqserver "cockpit-cutqb-$$"; cqr=$?
if [ "$cqr" = 2 ]; then skip_ "agent-state cut name, Stop and resends ($CUT_WHY)"
elif [ "$cqr" != 0 ]; then
    bad "the agent-state Stop and resend block's cut server runs the clock" "cutclock.so in a live server" \
        "$CUT_WHY"
else
cqsetup
# The Stop's walk runs with the review-gate plugin off (@cockpit_plugin_review-gate, docs/reference/
# options.md), so it holds pane-state's done alone, as its row says. On, the plugin hands a queued
# review over, running in a call of its own after the write (crate::panestate::alone), or with none
# queued runs the ◆, a tmux-review process between the read and the write. #2528 queued a buffer
# in cqreset so the walked Stop skipped the ◆ while the plugin waited on it; #2112 drains it
# instead. The switch is set before the walk, outside every armed run, so no J cuts it. The
# "review-gate plugin: ..." blocks cover the drain, the hand-over and the ◆.
cqt set -g @cockpit_plugin_review-gate off
cqwalk_hook cqE sub-reconcile running "" done unstamp
is "a Stop's done in the hook's write: a cut on @panestate's own name is written again (#2719)" \
    "bad=0 own=0" "$(cqsum "" 0)${CQ1:+, calls [$CQCALLS]}"
is "and a cut in its read writes nothing, the same way" \
    "$cqopt|$cqcut|$cqrw, bad=0" \
    "$CQREASONS, bad=$CQRB${CQR1:+, first $CQR1, Js [$CQRJ], calls [$CQCALLS]}"
# #2774: count() in tui/src/panestate.rs, a Stop count's set or unset. A cut name failed master's
# bare set, which dropped the formats' write and the fleet's sums after it, and a cut test skipped
# the count, so both waited for the pane's next Stop. With -q, a test that writes when it is cut,
# and a retest after the set, a cut name ends only that set and the retest writes. A held Stop, a
# subagent and a shell in flight, writes @cockpit_subs 1 and @cockpit_bg 2 over 2 and none in a call
# of the two counts alone, and the fleet's sums from 9 to the empty formats cqreset puts in. A Stop
# with nothing in flight unsets @cockpit_subs ahead of done's guard, whose tail writes the fleet's
# sums again. Each J of the call that sets or unsets @cockpit_subs is cut in turn.
printf '%s\n' '{"hook_event_name":"Stop","stop_hook_active":false,"background_tasks":[{"id":"a1","type":"subagent"},{"id":"b1","type":"shell"}]}' \
    > "$CQD/held.json"
cqI() { cqhook sub-reconcile "$CQP" "$CQD/held.json" "$CQD/cfg" "$SOCKDIR/$CQ,0,0"; }
# <ERE> <n>: each J of every call in inv whose words match <ERE>, from its first clock call to the
# next call's start, of a run of n clock calls
cqcalljs() {
    awk -v re="$1" -v n="$2" '{ c[NR] = $1; p[NR] = ($0 ~ re) }
        END { c[NR + 1] = n
            for (i = 1; i <= NR; i++) if (p[i]) for (j = c[i] + 1; j <= c[i + 1]; j++) print j }' \
        "$CQD/inv"
}
cq2774() {                    # <state>: cqreset, the fleet's sums at 9 and no @cockpit_bg
    cqreset "$1" =/b "" ""
    cqt set -g @cockpit_fleet_nb 9 \; set -g @cockpit_fleet_ne 9 \; set -g @cockpit_fleet 9 \
        \; set -pu -t "$CQP" @cockpit_bg
}
CQ27F='#{@cockpit_subs}|#{@cockpit_bg}|#{@cockpit_fleet_nb}|#{@cockpit_fleet_ne}|#{@cockpit_fleet}'
# <run> <state> <subs|bg> <fleet: 1 to check the sums>: the walk. CQ27M counts the Js that leave
# a count wrong, or whose check read never came whole, CQ27D those that leave any fleet sum at 9,
# CQ27N the Js walked, and CQ27C is 1 when the walk checks the sums. Each J goes through cqstep
# from cq2774 (#2755), and a J that meets tmux's own bound three times ends the walk in its words.
cqwalk_count() {
    local run=$1 s0=$2 want=$3 fleet=$4 j g subs bg nb ne fl
    CQ27M=0 CQ27D=0 CQ271="" CQ27N=0 CQ27C=$fleet
    cq2774 "$s0"; : > "$CQD/inv"; CQN=$(cqcount "$run")
    for j in $(cqcalljs 'set-option -p[qu]* -t [^ ]* @cockpit_subs' "$CQN"); do
        CQ27N=$((CQ27N + 1))
        g=$(cqstep cq2774 "$CQD/inv" cqat "$j" "$run" "$s0") ||
            { CQ27M=$((CQ27M + 1)); [ -n "$CQ271" ] || CQ271=$g; break; }
        g=$(cqread "$CQ27F") || { CQ27M=$((CQ27M + 1)); CQ271="J=$j: $g"; break; }
        IFS='|' read -r subs bg nb ne fl <<<"$g"
        [ "$subs|$bg" = "$want" ] || { CQ27M=$((CQ27M + 1)); [ -n "$CQ271" ] || CQ271="J=$j left [$g]"; }
        [ "$fleet" != 1 ] || case "|$nb|$ne|$fl|" in *"|9|"*) CQ27D=$((CQ27D + 1)) ;; esac
    done
}
cqsum27() {
    printf '%s bad=%s%s%s' "$([ "$CQ27N" -gt 0 ] && echo Js || echo "no Js in $CQN calls")" \
        "$CQ27M" "$([ "$CQ27C" != 1 ] || echo " dropped=$CQ27D")" "${CQ271:+, first $CQ271 of the $CQ27N Js of $CQN}"
}
is "#2774: an uncut held Stop writes both counts and the fleet's sums" "1|2|||" \
    "$(cq2774 running; cqI; cqread "$CQ27F")"
cqwalk_count cqI running "1|2" 1
is "#2774: a held Stop cut at any clock call of its counts' call leaves both counts right and drops no fleet sums" \
    "Js bad=0 dropped=0" "$(cqsum27)"
cqwalk_count cqE running "|" 0
is "#2774: a Stop's done cut at any clock call of its write leaves @cockpit_subs unset" \
    "Js bad=0" "$(cqsum27)"
# #2774: set_workdir in tui/src/data.rs, the write of workdir --set, which agent-state dir runs. A
# cut name failed master's bare set of @cockpit_dir or @cockpit_folder and dropped the folder's set
# after it, so the pane kept the old folder's name. Through twice_q each set goes twice with -q, so
# one copy lands. Each J of the call that sets @cockpit_folder is cut in turn, through cqstep from
# cqdirreset (#2755), as in the walks above. cqJ's stderr goes to the end of inv, after its tmux
# calls, so cqstep reads its words.
mkdir -p "$CQD/wd"
cqJ() {
    env -u TMUX TMUX="$SOCKDIR/$CQ,0,0" PATH="$CQD/bin:$PATH" "$DIR/scripts/agent-state" dir "$CQD/wd" "$CQP" \
        >/dev/null 2>>"$CQD/inv"
}
cqdirreset() { cqt set -p -t "$CQP" @cockpit_dir /a \; set -p -t "$CQP" @cockpit_folder a; }
is "#2774: an uncut workdir --set writes the folder and its name" "$CQD/wd|wd" \
    "$(cqdirreset; cqJ; cqread '#{@cockpit_dir}|#{@cockpit_folder}')"
cqdirreset; : > "$CQD/inv"; CQN=$(cqcount cqJ)
cqdm=0 cqd1="" cqdn=0
for j in $(cqcalljs 'set-option -pq* -t [^ ]* @cockpit_folder' "$CQN"); do
    cqdn=$((cqdn + 1))
    g=$(cqstep cqdirreset "$CQD/inv" cqat "$j" cqJ) ||
        { cqdm=$((cqdm + 1)); [ -n "$cqd1" ] || cqd1=$g; break; }
    g=$(cqread '#{@cockpit_dir}|#{@cockpit_folder}') || { cqdm=$((cqdm + 1)); cqd1="J=$j: $g"; break; }
    [ "$g" = "$CQD/wd|wd" ] || { cqdm=$((cqdm + 1)); [ -n "$cqd1" ] || cqd1="J=$j left [$g]"; }
done
is "#2774: workdir --set cut at any clock call of its write leaves the folder and its name right" "Js bad=0" \
    "$([ "$cqdn" -gt 0 ] && echo Js || echo "no Js in $CQN calls") bad=$cqdm${cqd1:+, first $cqd1 of the $cqdn Js of $CQN}"
unset -f cqI cqJ cq2774 cqdirreset cqwalk_count cqsum27
cqt set -gu @cockpit_plugin_review-gate
cqwalk_hook cqF notify running ask "" msg idle
is "#2112: a Notification's idle in the hook's write: the same" \
    "bad=0 own=1" "$(cqsum "" 1)${CQ1:+, calls [$CQCALLS]}"
is "#2112: and a cut in the idle's read writes nothing, the same way" \
    "$cqopt|$cqcut|$cqrw, bad=0" \
    "$CQREASONS, bad=$CQRB${CQR1:+, first $CQR1, calls [$CQCALLS]}"
cqwalk_hook cqG notify running "" needs-input since
is "#2112: a Notification's needs-input in the hook's write: a cut on @panestate's own name is written again (#2719)" \
    "bad=0 own=0" "$(cqsum "" 0)${CQ1:+, calls [$CQCALLS]}"
is "#2112: and a cut in its read writes nothing, the same way, a cut wait test too (#2414)" \
    "$cqopt|$cqcut|$cqrw, bad=0" \
    "$CQREASONS, bad=$CQRB${CQR1:+, first $CQR1, calls [$CQCALLS]}"
# #2719: a PostToolUse over needs-input with its key, a1/Bash, writes running. A cut on
# @panestate's own name used to leave the ▲ (own=1); the write's mark shows the old state, and
# the guarded call is sent again.
cqwalk_hook cqH post-tool needs-input ask running msg running =/b a1/Bash
is "#2719: a PostToolUse's running over a keyed ▲: a cut on @panestate's own name is written again" \
    "bad=0 own=0" "$(cqsum "" 0)${CQ1:+, calls [$CQCALLS]}"
# #2719: the resend writes only while @panestate still holds the state its mark showed. Over done,
# each J of the write that sends the state again finds needs-input written just before the
# resend, as a newer hook's (the shim's between file), and the ▲ stays. Each step goes through
# cqstep (#2755): a resend tmux did not answer in 2 s may end before the shim's needs-input, which
# leaves done, so that run is made again. cqrun2 is the run, which writes the between count afresh,
# so a run made again starts as the first did. The newer-ask walk below runs it too.
cqreset done =/b "" ""; : > "$CQD/inv"; CQN=$(cqcount cqH)
CQW=$(awk 'index($0, "@panestate running") { print $1 + 1; exit }' "$CQD/inv")
cqfired=0 cqlost=0 cqlost1="" cqfj=()
cqrun2() { echo 0 > "$CQD/between"; cqH; }
for j in $(cqjs "$CQN" "${CQW:-$((CQN + 1))}"); do
    [ "$j" -ge "${CQW:-$((CQN + 1))}" ] || continue
    cqg=$(cqstep cqreset "$CQD/inv" cqat "$j" cqrun2 done =/b "" "") ||
        { cqlost=$((cqlost + 1)); [ -n "$cqlost1" ] || cqlost1=$cqg; break; }
    [ "$(cat "$CQD/between")" -ge 2 ] || continue
    cqfired=$((cqfired + 1))
    cqfj+=("$j")
    st=$(cqt display -p -t "$CQP" '#{@panestate}')
    [ "$st" = needs-input ] || { cqlost=$((cqlost + 1)); [ -n "$cqlost1" ] || cqlost1="J=$j [$st]"; }
done
rm -f "$CQD/between"
is "#2719: a needs-input written between a cut state write and its resend stays" "sent again lost=0" \
    "$([ "$cqfired" -gt 0 ] && echo 'sent again' || echo "never sent again in $CQN calls") lost=$cqlost${cqlost1:+, first $cqlost1}"
# #2719: the call sent again writes only on a test read whole, and its else body only shows a mark,
# so a test the clock cuts writes nothing. Each J that sent again above is run again with the
# resend's own first clock calls cut in turn, K: the needs-input written before it stays, where a
# guard, which runs its body on a cut test, would write running over it. Each step goes through
# cqstep, as above. cqrun3 is the run, which writes the between count and K afresh; the walk after
# this one runs it too. A step that meets the bound three times ends the walk, both loops.
cqlost=0 cqlost1="" cqk=0
cqrun3() { echo 0 > "$CQD/between"; echo "$k" > "$CQD/second"; cqH; }
for j in "${cqfj[@]}"; do
    for k in 1 2 3 4 5 6; do
        cqg=$(cqstep cqreset "$CQD/inv" cqat "$j" cqrun3 done =/b "" "") ||
            { cqlost=$((cqlost + 1)); [ -n "$cqlost1" ] || cqlost1="K=$k [$cqg]"; break 2; }
        [ "$(cat "$CQD/between")" -ge 2 ] || continue
        cqk=$((cqk + 1))
        st=$(cqt display -p -t "$CQP" '#{@panestate}')
        [ "$st" = needs-input ] || { cqlost=$((cqlost + 1)); [ -n "$cqlost1" ] || cqlost1="J=$j K=$k [$st]"; }
    done
done
rm -f "$CQD/between" "$CQD/second"
is "#2719: a resend whose test the clock cuts writes nothing" "cut lost=0" \
    "$([ "$cqk" -gt 0 ] && echo cut || echo 'never sent again') lost=$cqlost${cqlost1:+, first $cqlost1}"
# #2719: with no newer write, a resend whose test the clock cuts shows a mark with no pid from its
# else body, which writes nothing, so the state write is sent a third time and lands. Each J that
# sent again above, with the resend's first clock calls cut in turn, K, and nothing written between
# (the shim's quiet file), ends running, and some K makes the third call. Each step goes through
# cqstep and cqrun3, as above: a resend tmux did not answer in 2 s leaves the between count at 2
# and sends no third call, so that run is made again.
cqlost=0 cqlost1="" cqk=0 cqthird=0
: > "$CQD/quiet"
for j in "${cqfj[@]}"; do
    for k in 1 2 3 4 5 6; do
        cqg=$(cqstep cqreset "$CQD/inv" cqat "$j" cqrun3 done =/b "" "") ||
            { cqlost=$((cqlost + 1)); [ -n "$cqlost1" ] || cqlost1="K=$k [$cqg]"; break 2; }
        [ "$(cat "$CQD/between")" -ge 2 ] || continue
        cqk=$((cqk + 1))
        [ "$(cat "$CQD/between")" -lt 3 ] || cqthird=$((cqthird + 1))
        st=$(cqt display -p -t "$CQP" '#{@panestate}')
        [ "$st" = running ] || { cqlost=$((cqlost + 1)); [ -n "$cqlost1" ] || cqlost1="J=$j K=$k [$st]"; }
    done
done
rm -f "$CQD/between" "$CQD/second" "$CQD/quiet"; unset -f cqrun3
is "#2719: a resend whose test the clock cuts, with no newer write, is sent a third time and lands" \
    "third lost=0" \
    "$([ "$cqthird" -gt 0 ] && echo third || echo "no third call in $cqk resends") lost=$cqlost${cqlost1:+, first $cqlost1}"
# #2719: over a keyed ▲, the first call's body unsets the ask's key and text, so the resend also
# needs them unset. Each J of the write that sends the state again finds a newer ask written just
# before the resend, the same key a1/Bash with its text, its needs-input refused as already there
# (the shim's ask file), and that ▲, its key and its text stay. Each step goes through cqstep
# and cqrun2, as in the needs-input walk above: a resend tmux did not answer in 2 s may end before
# the shim's newer ask.
cqreset needs-input =/b ask a1/Bash; : > "$CQD/inv"; CQN=$(cqcount cqH)
CQW=$(awk 'index($0, "@panestate running") { print $1 + 1; exit }' "$CQD/inv")
cqfired=0 cqlost=0 cqlost1=""
: > "$CQD/ask"
for j in $(cqjs "$CQN" "${CQW:-$((CQN + 1))}"); do
    [ "$j" -ge "${CQW:-$((CQN + 1))}" ] || continue
    cqg=$(cqstep cqreset "$CQD/inv" cqat "$j" cqrun2 needs-input =/b ask a1/Bash) ||
        { cqlost=$((cqlost + 1)); [ -n "$cqlost1" ] || cqlost1=$cqg; break; }
    [ "$(cat "$CQD/between")" -ge 2 ] || continue
    cqfired=$((cqfired + 1))
    st=$(cqt display -p -t "$CQP" '#{@panestate}|#{@panestate_ask}|#{@panestate_msg}')
    [ "$st" = "needs-input|a1/Bash|second ask" ] ||
        { cqlost=$((cqlost + 1)); [ -n "$cqlost1" ] || cqlost1="J=$j [$st]"; }
done
rm -f "$CQD/between" "$CQD/ask"; unset -f cqrun2; unset cqg
is "#2719: a newer ask written between a cut state write and its resend stays, its key and text too" \
    "sent again lost=0" \
    "$([ "$cqfired" -gt 0 ] && echo 'sent again' || echo "never sent again in $CQN calls") lost=$cqlost${cqlost1:+, first $cqlost1}"
# #2719: a Stop's list runs account-auto after its guarded call (auto_part). A resend is that
# call alone, so each J of the write runs account-auto once at most. @cockpit_state_cmd names a
# stand-in that logs its first word, the J, for each run.
printf '#!/bin/sh\nprintf "%%s\\n" "$1" >> %s\n' "$(tq "$CQD/auto")" > "$CQD/autocmd"
chmod +x "$CQD/autocmd"
if cqg=$(cqland "of the account-auto stand-in" \
    '#{@cockpit_plugin_review-gate}|#{@cockpit_switch}|#{@cockpit_state_cmd}' \
    "off|auto|$(tq "$CQD/autocmd") 0" set -g @cockpit_plugin_review-gate off \; \
    set -g @cockpit_switch auto \; set -g @cockpit_state_cmd "$(tq "$CQD/autocmd") 0"); then
cqreset running =/b "" ""; : > "$CQD/inv"; CQN=$(cqcount cqE)
CQW=$(awk 'index($0, "@panestate done") { print $1 + 1; exit }' "$CQD/inv")
: > "$CQD/auto"; cqsl=""
for j in $(cqjs "$CQN" "${CQW:-$((CQN + 1))}"); do
    [ "$j" -ge "${CQW:-$((CQN + 1))}" ] || continue
    cqreset running =/b "" ""
    # the J's stand-in through cqland: lost once, the last J's would log that J twice
    cqg=$(cqland "of the account-auto stand-in at J=$j" '#{@cockpit_state_cmd}' "$(tq "$CQD/autocmd") $j" \
        set -g @cockpit_state_cmd "$(tq "$CQD/autocmd") $j") || { cqsl=$cqg; break; }
    # bare, not through cqstep: a run made again would log this J twice and red the dup check
    cqat "$j" cqE
done
# the runs are run-shell -b jobs: the log is read once it holds still for half a second
cqa=-1
for _ in $(seq 1 20); do
    n=$(wc -l < "$CQD/auto"); [ "$n" = "$cqa" ] && break; cqa=$n; sleep 0.5
done
cqdup=$(sort "$CQD/auto" | uniq -d | paste -sd' ')
is "#2719: a Stop whose state write is sent again runs account-auto once" "ran dup=" \
    "$([ "$cqa" -gt 0 ] && echo ran || echo 'never ran') dup=$cqdup${cqsl:+, $cqsl}"
unset cqsl
else bad "#2719: a Stop whose state write is sent again runs account-auto once" "ran dup=" "$cqg"; fi
cqt set -gu @cockpit_plugin_review-gate \; set -gu @cockpit_switch \; set -gu @cockpit_state_cmd
fi
cqt kill-server
fi

cqtool() { cqhook "$1" "$CQP" "$CQD/$2.json" "" "$SOCKDIR/$CQ,0,0"; }
cqbg() { cqt display -p -t "$CQP" "$CQF|#{@cockpit_bg}"; }
cqlate() { echo run >> "$CQD/runs"; cqF; }
cqgone() {
    local g
    g=$(cqland cqgone '#{@cockpit_fmt_v}|#{@panestate}|#{@cockpit_fleet_nb}|#{@cockpit_cfg_any}' \
        '|needs-input|7|' set -gu @cockpit_fmt_v \; set -p -t "$CQP" @panestate needs-input \
        \; set -g @cockpit_fleet_nb 7 \; set -gu @cockpit_cfg_any) || { printf '%s\n' "$g"; return 1; }
    cqhook "$1" %999999 "$2" "$CQD/cfg" "$SOCKDIR/$CQ,0,0"
    cqread '#{@cockpit_fleet_nb}|#{@panestate}|#{@cockpit_cfg_any}'
}
cqrvreset() {                 # <folder> <◆>: running, no review queued, the pane's folder, the ◆
    local a=(set -pu -t "$CQP" @cockpit_review_queued \; delete-buffer -b "cockpit-review-${CQP#%}"
        \; set -p -t "$CQP" @cockpit_dir "$1" \; set -p -t "$CQP" @cockpit_cwd "$1")
    if [ -n "$2" ]; then a+=(\; set -p -t "$CQP" @cockpit_review "$2")
    else a+=(\; set -pu -t "$CQP" @cockpit_review); fi
    cqreset running =/b "" ""; cqt "${a[@]}"
}
cqrvwalk() {
    local j g
    CQRVM=0 CQRV1="" CQRVN=0
    cqrvreset "$1" "$2"; : > "$CQD/inv"; CQN=$(cqcount cqE)
    for j in $(cqcalljs 'set-option -pq?u? -t [^ ]* @cockpit_review( |$)' "$CQN" | grep -Fxf <(cqjs "$CQN")); do
        CQRVN=$((CQRVN + 1))
        g=$(cqstep cqrvreset "$CQD/inv" cqat "$j" cqE "$1" "$2") ||
            { CQRVM=$((CQRVM + 1)); [ -n "$CQRV1" ] || CQRV1=$g; break; }
        g=$(cqread '#{@panestate}|#{@cockpit_review}') || { CQRVM=$((CQRVM + 1)); CQRV1="J=$j: $g"; break; }
        [ "$g" = "done|$3" ] || { CQRVM=$((CQRVM + 1)); [ -n "$CQRV1" ] || CQRV1="J=$j left [$g]"; }
    done
}
cqsumrv() {
    printf '%s bad=%s%s' "$([ "$CQRVN" -gt 0 ] && echo Js || echo "no Js in $CQN calls")" \
        "$CQRVM" "${CQRV1:+, first $CQRV1 of the $CQRVN Js of $CQN}"
}
cqK() {
    env -u CLAUDE_CODE_SUBPROCESS_ENV_SCRUB -u CLAUDE_CONFIG_DIR -u TMUX CLAUDE_CONFIG_DIR="$CQD/cfg" \
        TMUX="$SOCKDIR/$CQ,0,0" TMUX_PANE="$CQP" PATH="$CQD/bin:$PATH" "$DIR/scripts/agent-state" \
        sub-reconcile < "$CQD/stop.json" > "$CQD/dout" 2>/dev/null
}
cqdrreset() {                 # and no drain's copy of the pane's buffer from a run before (#2817)
    local b
    for b in $(cqt list-buffers -F '#{buffer_name}' | grep -E "^$CQDRB-drain-[0-9]+\$"); do
        cqt delete-buffer -b "$b"
    done
    cqreset running =/b "" ""
    cqt set -p -t "$CQP" @cockpit_dir "$CQD/w" \; set -p -t "$CQP" @cockpit_cwd "$CQD/w"
}
cqdr() {
    local g b o said
    if [ -n "${1:-}" ]; then
        g=$(cqstep cqdrreset "$CQD/inv" cqat "$1" cqK) || { printf '%s' "$g"; return 0; }
    else cqdrreset; : > "$CQD/inv"; cqK; fi
    said=$(grep -F 'the review queued for ' "$CQD/inv" | sed 's/^[0-9]* //' | head -c 300 | tr '\n' '|')
    if grep -qF '"additionalContext":"x"' "$CQD/dout"; then
        # a hand-over leaves no option, and no buffer of the pane's or a drain's copy (#2817)
        g=handed b=$(cq2817b)
        o=$(cqread '#{@cockpit_review_queued}') || o="[$o]"
        [ -z "$o$b" ] || g="handed, left [$o|$b]"
    elif g=$(cqread '#{@cockpit_review_queued}'); then
        # kept: the option names the pane's buffer, or a drain's copy of it (#2817), and that holds x
        case $g in "$CQDRB" | "$CQDRB"-drain-*) b=$(cqt show-buffer -b "$g") ;; *) b="" ;; esac
        if [ -n "$g" ] && [ "$b" = x ]; then g=kept; else g="left [$g|$b]"; fi
    fi
    printf '%s lost=%s said=[%s]' "$g" "$(case $said in *'is lost'*) echo 1 ;; *) echo 0 ;; esac)" "$said"
}
cq2817b() {                   # the pane's buffer and each drain's copy of it, by name
    cqt list-buffers -F '#{buffer_name}' | grep -E "^$CQDRB(-drain-[0-9]+)?\$" | tr '\n' ' '
}
cqdrwalk() {
    local j s m=0 f="" n=0
    for j in $1; do
        n=$((n + 1)) s="J=$j $(cqdr "$j")"
        case $s in "J=$j handed lost=0 "* | "J=$j kept lost=0 "*) ;;
            *) m=$((m + 1)); [ -n "$f" ] || f=$s ;; esac
    done
    printf '%s bad=%s%s' "$([ "$n" -gt 0 ] && echo Js || echo "no Js in $CQN calls")" "$m" "${f:+, first $f of the $n Js of $CQN}"
}
cq2817n() {                   # <ERE>: the place of the first call that matches, in an uncut Stop
    cqdrreset; : > "$CQD/inv"; cqK
    awk -v re="$1" '$0 ~ re { print NR; exit }' "$CQD/inv"
}
cq2817o() {                   # <stdout> <calls>: one Stop's hand-over, x, y or -, and its line's word
    local o=- w=none
    if grep -qsF '"additionalContext":"x"' "$1"; then o=x
    elif grep -qsF '"additionalContext":"y"' "$1"; then o=y; fi
    if ! grep -qsF 'the review queued for ' "$2"; then :
    elif grep -qF 'waits for the next Stop: tmux did not answer in 2 s' "$2"; then w=waits
    elif grep -qF 'was not handed over, as tmux did not answer in 2 s: the next Stop hands it over if tmux still holds it, and its comments are in delivered.md (prefix + i prints the folder)' "$2"
    then w=unsure
    elif grep -qF "was not handed over by this Stop: another Stop or a session's end took it" "$2"; then w=took
    elif grep -qF 'is lost: tmux holds no buffer' "$2"; then w=lost
    else w=other; fi
    printf '%s %s' "$o" "$w"
}
cq2817no() { [ -n "$CQ17W" ] || CQ17W=$1; }   # <why>: the first reason a run's stage was not met
cqhalt() {                    # <n>: one Stop, the server stopped for 3 s from its n-th call on
    local hp i=0
    rm -f "$CQD/halted" "$CQD/go" "$CQD/nogo"; printf '%s\n' "$1" > "$CQD/halt"
    cqK & hp=$!
    while [ ! -e "$CQD/halted" ] && kill -0 "$hp" 2>/dev/null && [ $((i += 1)) -le 500 ]; do sleep 0.01; done
    if [ ! -e "$CQD/halted" ]; then cq2817no "the held call never fired"
    elif pid_sig STOP "$CQSP" "$CQSS" >/dev/null; then
        : > "$CQD/go"; sleep 3; pid_sig CONT "$CQSP" "$CQSS" >/dev/null
    else cq2817no "the server was not stopped"; fi
    : > "$CQD/go"; wait "$hp"
    [ ! -e "$CQD/nogo" ] || cq2817no "the shim passed the held call on with no go"
    # a call the server read late runs, if at all, before this read is answered
    sleep 0.5; cqt show-options -gqv @cq_none >/dev/null
    rm -f "$CQD/halt" "$CQD/halted" "$CQD/go" "$CQD/nogo"
}
cq2817ran() {                 # <n>: ran when tmux ran the halted n-th call after the kill, else dropped
    local c=0                 # 1 when a drain's copy is left: a take ran, or a release did not
    case $(cq2817b) in *-drain-*) c=1 ;; esac
    [ "$1" != "$cq2817r" ] || c=$((1 - c))
    case $c in 1) echo ran ;; *) echo dropped ;; esac
}
cq2817w() {                   # <got> <want if ran> <want if dropped>: the want the got's word picks
    case $1 in *" ran|"* | *" ran") printf '%s' "$2" ;; *) printf '%s' "$3" ;; esac
}
cq2817s() {
    local k=0
    while [ $((k += 1)) -le 3 ]; do
        cq2817go "$@"
        # a second hand-over, or one by a late call's Stop 1, is wrong: no run again
        case "$1:|$CQ17R" in
            *[\|\ ][xy]" "*[\|\ ][xy]" "* | "late:|"[xy]" "*) printf '%s' "$CQ17R"; return 0 ;;
        esac
        [ -n "$CQ17W" ] || { printf '%s' "$CQ17R"; return 0; }
    done
    printf 'no run of 3 met the stage: %s' "$CQ17W"
}
cq2817go() {
    local i=0 s
    CQ17R="" CQ17W=""
    cqdrreset; rm -f "$CQD/dout2" "$CQD/inv2"
    while [ $((i += 1)) -le "$3" ]; do
        : > "$CQD/inv"
        if [ "$i" = 1 ] && [ -n "$2" ]; then
            case $1 in
                late) printf '%s\nonce\n' "$2" > "$CQD/late"; cqK
                    [ ! -e "$CQD/late" ] || cq2817no "the held call never fired" ;;
                halt) cqhalt "$2" ;;
                *) printf '%s\n' "$2" > "$CQD/nest"; cqK
                    [ ! -e "$CQD/nest" ] || cq2817no "the held call never fired" ;;
            esac
            rm -f "$CQD/late" "$CQD/nest"
            s=$(cq2817o "$CQD/dout" "$CQD/inv")
            case $1 in
                late | halt)
                    case $s in "- "*) grep -qF 'did not answer in 2 s' "$CQD/inv" || cq2817no "Stop 1 met no 2 s bound" ;; esac
                    [ "$2" != "$cq2817r" ] || [ "$s" != "- waits" ] || cq2817no "Stop 1's take met the bound, not its release" ;;
                *) ! grep -qE "$CQ17B" "$CQD/inv" || cq2817no "Stop 1 met the 2 s bound" ;;
            esac
            [ "$1" != halt ] || s="$s $(cq2817ran "$2")"
            if [ -e "$CQD/dout2" ]; then
                s="$s, $(cq2817o "$CQD/dout2" "$CQD/inv2")"
                ! grep -qsE "$CQ17B" "$CQD/inv2" || cq2817no "the nested Stop met the 2 s bound"
            fi
        else
            cqK; s=$(cq2817o "$CQD/dout" "$CQD/inv")
            ! grep -qE "$CQ17B" "$CQD/inv" || cq2817no "Stop $i met the 2 s bound"
        fi
        CQ17R="$CQ17R${CQ17R:+|}$s"
    done
    if [ -n "${4:-}" ]; then
        : > "$CQD/inv"; CQ17R="$CQ17R|$("$4")"
        ! grep -qE "$CQ17B" "$CQD/inv" || cq2817no "the session's end met the 2 s bound"
    fi
}
cq2817nest() {                # <line>: nestrun, the script that runs that line
    printf '#!/bin/sh\n%s\n' "$1" > "$CQD/nestrun"; chmod +x "$CQD/nestrun"
}
pct() { "$TMUX_REAL" -L "$PC" "$@" 2>/dev/null; }
pc_once() {                   # [J] [once]: one tick, "<listings>|<@cockpit_poll_err>|<lines said>"
    rm -f "$PCD/j" "$PCD/once" "$PCD/lp"; pct set -gu @cockpit_poll_err
    [ -z "${1:-}" ] || printf '%s\n' "$1" > "$PCD/j"
    [ -z "${2:-}" ] || : > "$PCD/once"
    env -u TMUX_PANE -u COCKPIT_POLL_KEY -u CLAUDE_CONFIG_DIR TMUX="$SOCKDIR/$PC,0,0" \
        HOME="$PCD/h" XDG_STATE_HOME="$PCD/state" PATH="$PCD/bin:$PATH" \
        timeout 20 "$COCKPIT_TUI_BIN" poll --once </dev/null >/dev/null 2>"$PCD/err"
    rm -f "$PCD/j" "$PCD/once"
    printf '%s|%s|%s' "$(cat "$PCD/lp" 2>/dev/null | grep -c .)" "$(pct show -gqv @cockpit_poll_err)" \
        "$(grep -c 'cannot list the panes' "$PCD/err")"
}
pot() { "$TMUX_REAL" -L "$PO" "$@" 2>/dev/null; }
po_once() {                   # <option>: "<listings>|<@cockpit_poll_err>|<good pane's view mark>"
    rm -f "$POD/lp"; pot set -gu @cockpit_poll_err
    pot set -p -t "$POG" @cockpit_agentview 1
    pot set -p -t "$POO" "$1" "$(printf 'a\nb')"
    env -u TMUX_PANE -u COCKPIT_POLL_KEY -u CLAUDE_CONFIG_DIR TMUX="$SOCKDIR/$PO,0,0" \
        HOME="$POD/h" XDG_STATE_HOME="$POD/state" PATH="$POD/bin:$PATH" \
        timeout 20 "$COCKPIT_TUI_BIN" poll --once </dev/null >/dev/null 2>"$POD/err"
    pot set -pu -t "$POO" "$1"
    printf '%s|%s|%s' "$(grep -c . "$POD/lp" 2>/dev/null)" "$(pot show -gqv @cockpit_poll_err)" \
        "$(pot show -pqv -t "$POG" @cockpit_agentview)"
}
mvclick() { "$TMUX_REAL" -L "$MDI" run-shell \
        -b "$(printf %q "$DIR/scripts/tmux-open-path") $(printf %q "$MVC") $MVP" >/dev/null 2>&1
}
mvcap() { "$TMUX_REAL" -L "$MDO" capture-pane -p -t o; }
mv_state() {
    mvcap
    printf 'windows: %s\n' "$("$TMUX_REAL" -L "$MDI" list-windows -t t \
        -F '#{window_index}:#{window_active}:#{window_panes}' 2>&1 | tr '\n' ' ')"
}
mv_footer() {                 # <row name>
    if until_cap "$MDO" o '*q close*'; then ok "$1"
    else bad "$1" "q close" "$(mv_state)"; fi
}
mv_tmps() { ls -A "$MVD" | grep -c '^tmp\.'; }
ow_c2() { "$TMUX_REAL" -L "$OWO" capture-pane -p -t rc:1 2>/dev/null; }
ow_same() { if [ "$(ow_c2)" = "$OWS" ]; then echo same; else echo changed; fi; }
ow_now() {                    # -> said once the note is logged, view once c1 shows the viewer
    if "$TMUX_REAL" -L "$OWI" show-messages 2>/dev/null | grep -v ' command: ' |
        grep -qF -- "cockpit: the pane $OWP is gone"; then echo said
    elif "$TMUX_REAL" -L "$OWO" capture-pane -p -t rc:0 2>/dev/null | grep -qF VIEWER; then
        echo view
    else echo none; fi
}
ow_note() {
    "$TMUX_REAL" -L "$OWO" capture-pane -p -t "rc:$1" 2>/dev/null |
        grep -cF -- "cockpit: the pane $OWP is gone"
}
oc_popups() {
    grep -F -- "display-popup [display-popup] [-c] [$OC0] [-t] [$2] " "$OCD/calls" |
        grep -cF -- "'$1' '$OC0' '$2']"
}
oc_said() {
    "$TMUX_REAL" -L "$OCS" show-messages 2>/dev/null | grep -v ' command: ' |
        grep -cF 'cockpit: the pane has no folder'
}
oc_ret() {                    # the "returned" lines that name tmux-open-path, on every pane
    local p
    for p in $("$TMUX_REAL" -L "$OCS" list-panes -a -F '#{pane_id}'); do
        "$TMUX_REAL" -L "$OCS" capture-pane -p -J -M -t "$p"
    done | grep -c 'tmux-open-path.*returned'
}
ol_log() { "$TMUX_REAL" -L "$OLS" show-messages 2>/dev/null; }
ol_new() { local l n; l=$(ol_log); n=$(grep -c '' <<< "$l"); head -n "$((n - ol_n0))" <<< "$l"; }
ol_said() { grep -qE -- " message: cockpit: " <<< "$(ol_new)" && echo 1; }
ol_row() {
    local c0 c1 l
    rm -f "$OLD/ran" "$OLD/go"
    ol_n0=$(ol_log | grep -c '')
    rc_keys "$OLO" 0 C-b "$1"
    until_file "$OLD/ran" x
    rc_keys "$OLO" 1 z
    until_out "$OL1" "$TMUX_REAL" -L "$OLS" display-message -p '#{client_name}'
    : > "$OLD/go"
    # Once a cockpit message is logged for any client, the new lines are read once, and each
    # client's count comes from that read, which the got prints.
    until_out 1 ol_said
    l=$(ol_new)
    c0=$(printf '%s\n' "$l" | grep -cF -- "$OL0 message: $2")
    c1=$(printf '%s\n' "$l" | grep -cF -- "$OL1 message: $2")
    if [ "$c0$c1" = 10 ]; then echo "C0:1 C1:0"; return; fi
    printf 'C0:%s C1:%s|recent: %s|log: %s' "$c0" "$c1" \
        "$("$TMUX_REAL" -L "$OLS" display-message -p '#{client_name}' 2>/dev/null)" \
        "$(printf '%s' "$l" | tr '\n' ';')"
}
ol_gone() {                   # <TMUX> -> the board's stderr and exit, with no board and -c gone
    env TMUX="$1" COCKPIT_TUI_BIN="$OLD/none" COCKPIT_LOG="$OLD/log" XDG_STATE_HOME="$OLD/state" \
        "$DIR/scripts/cockpit-board" -c /dev/pts/gone 2>&1 </dev/null >/dev/null
    echo "rc=$?"
}
cr_log() { "$TMUX_REAL" -L "$CRS" show-messages 2>/dev/null; }
cr_new() { local l n; l=$(cr_log); n=$(grep -c '' <<< "$l"); head -n "$((n - cr_n0))" <<< "$l"; }
cr_said() { grep -qE -- " message: cockpit: " <<< "$(cr_new)" && echo 1; }
dc() { env -u TMUX -u TMUX_PANE PATH="$DCSHIM:$PATH" XDG_STATE_HOME="$DCD/state" "$@"; }
dc_log() { "$TMUX_REAL" -L "$DCS" show-messages 2>/dev/null; }
dc_new() {                    # <n0> -> the log lines after the first <n0>, newest first
    local l n; l=$(dc_log); n=$(grep -c '' <<< "$l")
    head -n "$((n - $1))" <<< "$l"
}
dc_said() {                   # <n0> <text> -> 1 once a new cockpit line holds <text>
    local l
    l=$(dc_new "$1"); l=$(grep -F -- " message: cockpit: " <<< "$l")
    grep -qF -- "$2" <<< "$l" && echo 1
}
dc_row() {
    local n0 l c0 c1
    n0=$(dc_log | grep -c '')
    rc_keys "$DCO" 1 z
    until_out "$DC1" "$TMUX_REAL" -L "$DCS" display-message -p '#{client_name}' >/dev/null
    "${@:2}" </dev/null >/dev/null 2>"$DCD/err"
    until_out 1 dc_said "$n0" "$1" >/dev/null
    l=$(dc_new "$n0")
    c0=$(printf '%s\n' "$l" | grep -F -- "$DC0 message: cockpit: " | grep -cF -- "$1")
    c1=$(printf '%s\n' "$l" | grep -F -- "$DC1 message: cockpit: " | grep -cF -- "$1")
    if [ "$c0$c1" = 10 ]; then echo "C0:1 C1:0"; return; fi
    printf 'C0:%s C1:%s|recent: %s|log: %s' "$c0" "$c1" \
        "$("$TMUX_REAL" -L "$DCS" display-message -p '#{client_name}' 2>/dev/null)" \
        "$(printf '%s' "$l" | tr '\n' ';')"
}
pr_log() { "$TMUX_REAL" -L "$PRS" show-messages 2>/dev/null; }
pr_run() {
    local s=$1 n0 rc l n
    shift
    l=$(pr_log); n0=$(grep -c '' <<< "$l")
    env -u TMUX -u TMUX_PANE PATH="$PRD/bin:$PATH" COCKPIT_TUI_BIN="$PRD/bin/cockpit-tui" \
        XDG_STATE_HOME="$PRD/st" timeout 20 "$DIR/scripts/$s" "$@" </dev/null >/dev/null 2>"$PRD/err"
    rc=$?
    l=$(pr_log); n=$(grep -c '' <<< "$l")
    l=$(head -n "$((n - n0))" <<< "$l")
    printf '%s|%s' "$rc" \
        "$(grep -cF -- "$PRC message: cockpit: tmux opened no popup: width too large" <<< "$l")"
}
bz_log() { "$TMUX_REAL" -L "$BZS" show-messages 2>/dev/null; }
bz_run() {                    # one --request on the pane, under timeout 20, its stderr in err
    env TMUX="$SOCKDIR/$BZS,0,0" XDG_STATE_HOME="$BZD/st" PATH="$BZD/bin:$PATH" \
        timeout 20 "$DIR/scripts/tmux-review" --request "$BZP" </dev/null >/dev/null 2>"$BZD/err"
}
bz_req() {
    local rc l n0 n
    l=$(bz_log); n0=$(grep -c '' <<< "$l")
    bz_run; rc=$?
    l=$(bz_log); n=$(grep -c '' <<< "$l"); l=$(head -n "$((n - n0))" <<< "$l")
    printf '%s|%s|%s' "$rc" "$(tail -n 1 "$BZD/err")" \
        "$(grep -cF -- "$BZC message: cockpit: no uncommitted changes in" <<< "$l")"
}
fb() {
    local touch=$1 ans=$2 rc=${3:-0}; shift 3
    "$TMUX_REAL" -L "$FBS" set -g @cockpit_touch "$touch"
    "$TMUX_REAL" -L "$FBS" set -g remain-on-exit on    # the shim editors exit at once
    printf %b "$ans" > "$FB/answer"; echo "$rc" > "$FB/rc"; : > "$FB/errtext"
    : > "$FB/calls"; : > "$FB/code.log"; : > "$FB/ed.log"; printf %b "${FBV:-}" > "$FB/vout"
    : > "$FB/tui.calls"; : > "$FB/vback"; echo "${FBR:-1}" > "$FB/reps"; echo 0 > "$FB/nfiles"
    : > "$FB/argv"; : > "$FB/fstate"; printf '%s' "${FBVER:-9.9.9}" > "$FB/ver"
    rm -f "$FB/answer.2" "$FB/vonce"; [ -z "${FBA2:-}" ] || printf %b "$FBA2" > "$FB/answer.2"
    [ -z "${FBVONCE:-}" ] || : > "$FB/vonce"; printf '%s' "${FBRM:-}" > "$FB/rmdir"
    printf %b "${FBREFUSE:-}" > "$FB/refuse"
    ( cd "$FB" &&
        env PATH="$FB/bin:$PATH" COCKPIT_TUI_BIN="$FB/bin/cockpit-tui" TMUX="$FBSOCK,0,0" "$@" \
        "${FBSCRIPT:-$DIR/scripts/tmux-open-path}" --browse c1 "$FBP" </dev/null >"$FB/out" 2>&1 )
}
fbn() { grep -c "^$1 " "$FB/calls"; }          # calls of one tmux subcommand
fbwait() { local n=0; until [ -s "$1" ] || [ "$n" -ge 50 ]; do sleep 0.1; n=$((n + 1)); done; }
fbnotes() { grep '^display-message' "$FB/calls" | grep -vc '\[-p\]'; }   # notes shown, not queries
fbwin() { "$TMUX_REAL" -L "$FBS" list-windows -t t | grep -c .; }
fbheld() {                    # fbheld <shim> <args...> -- "<log mid-line>|<log after>"
    local mid; : > "$FB/ed.log"; rm -f "$FB/edat"; : > "$FB/edhold"
    "$FB/bin/$1" "${@:2}" & local p=$!
    until_out yes sh -c '[ -e "$1" ] && echo yes' sh "$FB/edat"
    mid=$(cat "$FB/ed.log"); rm -f "$FB/edhold"; wait "$p"
    printf '%s|%s' "$mid" "$(cat "$FB/ed.log")"
}
fbtui() { paste -sd'|' "$FB/tui.calls"; }                # every cockpit-tui call, in order
fbtn() { grep -c "^$1" "$FB/tui.calls"; }               # cockpit-tui calls of one screen
fbargv() { sed -n "${1}p" "$FB/argv"; }                  # the Nth browser's argv
frstart() {
    "$TMUX_REAL" -L "$FRS" respawn-pane -k -t "$FRP" -c "$FRD" \
        "exec '$DIR/scripts/tmux-open-path' --browse c1 '$FRP'" >/dev/null 2>&1
    until_cap "$FRS" "$FRP" '*0first.txt*'
}
sl() {                        # <cmd> <json>  one payload through the hook, exit status last
    feed "$2"$'\n' env XDG_STATE_HOME="$SLD/state" "$DIR/scripts/agent-state" "$1" 2>&1
    echo "rc=$?"
}
slp() { printf '{"session_id":"%s","hook_event_name":"%s","agent_id":"%s","agent_type":"x"}' "$1" \
        "$2" "$3"
}
sl_modes() { stat -c '%a' "$1"; }
slgone() { kill -0 "$SLPID" 2>/dev/null || echo gone; }
twi() {                       # [env...]: one TeammateIdle through sub-idle on $PANE, rc=N last
    feed '{"session_id":"aaaaaaaa-1111-4222-8333-444444444444","hook_event_name":"TeammateIdle","agent_id":"t1"}'$'\n' \
        env TMUX="$SOCKDIR/$SUITE_SOCK,0,0" TMUX_PANE="$PANE" XDG_STATE_HOME="$TWD/state" "$@" \
        "$DIR/scripts/agent-state" sub-idle 2>&1
    echo "rc=$?"
}
twi_seq() {                   # <states...>: the pane cleared, each state set, then the idle
    tmux set -pu -t "$PANE" @panestate >/dev/null 2>&1
    for x in "$@"; do
        case $x in running|needs-input|error|done) st request "$x" "$PANE" ;; *) st "$x" "$PANE" ;; esac
    done
    twi >/dev/null; sv
}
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
for hr_f in 'out:echo leak' 'one:exit 1' 'two:echo leak; exit 2' 'three:exit 3' 'four:exit 4' \
        'abort:ulimit -c 0; kill -ABRT $$' 'killed:kill -KILL $$' \
        'old:[ "$1" != --version ] || { echo "cockpit-tui 0.5.0"; exit 0; }
        echo "cockpit-tui: unknown screen hook" >&2; exit 2' 'noexec:exit 0'; do
    printf '#!/bin/sh\n%s\n' "${hr_f#*:}" > "$HRD/fake/${hr_f%%:*}"
done
chmod +x "$HRD/bin/tmux" "$HRD/fake/"*; chmod -x "$HRD/fake/noexec"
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
is "a binary that prints to stdout and exits 0: dropped, no error" "0 0 0" \
    "$(hr "$HRD/fake/out" "$HRD/pay")"
is "#2112: sub-reconcile's stdout reaches hook_run's caller, byte for byte, with no error" \
    "0 5 0 leak" "$(hr "$HRD/fake/out" "$HRD/pay" sub-reconcile) $(cat "$HRD/out")"
is "#2672: and so does session's, which carries SessionStart's note" \
    "0 5 0 leak" "$(hr "$HRD/fake/out" "$HRD/pay" session) $(cat "$HRD/out")"
# Each case's error names the exit hook_run got from it.
for hr_c in 'one:1:exits 1' 'two:2:prints and exits 2' 'three:3:refuses with 3' \
        'abort:134:aborts (134)' 'killed:137:is killed (137)' 'noexec:126:is not executable (126)' \
        'missing:127:is missing (127)' 'old:2:is the 0.5.0 board, with no hook (2)'; do
    hr_r=${hr_c#*:}
    is "a binary that ${hr_r#*:}: status 1, no stdout, one error shown" "1 0 1 exited ${hr_r%%:*}" \
        "$(hr "$HRD/fake/${hr_c%%:*}" "$HRD/pay") $(grep -o 'exited [0-9]*' "$HRD/tmux.log")"
done
is "a binary that exits 4, a nested claude's hook: status 4, no stdout, nothing shown (#1992)" \
    "4 0 0" "$(hr "$HRD/fake/four" "$HRD/pay")"
# Exit 3 from a board that meets TUI_MIN is another hook ABI or verb, which tui-fetch keeps when
# unpinned: make tui alone fixes it. One below TUI_MIN that exits 3, as 0.6.0 to 0.8.3 do on
# ABI 10, keeps the stale fix, since tui-fetch replaces it (#1949).
hr_min=$(. "$DIR/scripts/lib/tui.sh" && printf '%s' "$TUI_MIN")
printf '#!/bin/sh\n[ "$1" = --version ] && { echo "cockpit-tui %s"; exit 0; }\nexit 3\n' \
    "$hr_min" > "$HRD/fake/threemin"
printf '#!/bin/sh\n[ "$1" = --version ] && { echo "cockpit-tui 0.0.1"; exit 0; }\nexit 3\n' \
    > "$HRD/fake/threeold"
chmod +x "$HRD/fake/threemin" "$HRD/fake/threeold"
hr "$HRD/fake/threemin" "$HRD/pay" >/dev/null
is "a board at TUI_MIN that exits 3: the error names the verb, its exit and the hook ABI fix" \
    "display-message -d 0 -l tmux-cockpit: cockpit-tui hook sub-start exited 3; $(
        . "$DIR/scripts/lib/tui.sh" && printf '%s' "$TUI_ABI_MSG")" "$(cat "$HRD/tmux.log")"
hr "$HRD/fake/threeold" "$HRD/pay" >/dev/null
is "one below TUI_MIN that exits 3 keeps the stale fix, which names tui-fetch" \
    "display-message -d 0 -l tmux-cockpit: cockpit-tui hook sub-start exited 3; $(
        . "$DIR/scripts/lib/tui.sh" && tui_refusal 2 && printf '%s' "$REPLY")" \
    "$(cat "$HRD/tmux.log")"
# Exit 1 is the verb's own failure (tui/src/hook.rs, Exit::Failed), not a stale board. From one
# that meets TUI_MIN the error names the first line of its stderr, control characters made
# spaces, and its stdout stays dropped. One below TUI_MIN that exits 1 keeps the stale fix (#1986).
for hr_f in "onemin:$hr_min" onelow:0.0.1; do
    { printf '#!/bin/sh\n[ "$1" = --version ] && { echo "cockpit-tui %s"; exit 0; }\n' "${hr_f#*:}"
      printf '%s\n' 'echo leak' \
          "printf 'cockpit-tui: hook: cannot read the environment of claude\\t4242\\nmore\\n' >&2" \
          'exit 1'
    } > "$HRD/fake/${hr_f%%:*}"
    chmod +x "$HRD/fake/${hr_f%%:*}"
done
hr_why='cockpit-tui: hook: cannot read the environment of claude 4242'
is "a board at TUI_MIN whose verb fails, exit 1: status 1, no stdout, its stderr's first line shown" \
    "1 0 1|display-message -d 0 -l tmux-cockpit: cockpit-tui hook sub-start exited 1: $hr_why" \
    "$(hr "$HRD/fake/onemin" "$HRD/pay")|$(cat "$HRD/tmux.log")"
hr "$HRD/fake/onelow" "$HRD/pay" >/dev/null
is "one below TUI_MIN whose verb exits 1 keeps the stale fix, which tui-fetch makes" \
    "display-message -d 0 -l tmux-cockpit: cockpit-tui hook sub-start exited 1; $(
        . "$DIR/scripts/lib/tui.sh" && tui_refusal 2 && printf '%s' "$REPLY")" \
    "$(cat "$HRD/tmux.log")"
# #2112: a board at TUI_MIN whose sub-reconcile prints its line and fails. hook_run hands the line
# on and shows the fault, and agent-state still exits 0, so Claude Code reads the line.
printf '#!/bin/sh\n[ "$1" = --version ] && { echo "cockpit-tui %s"; exit 0; }\n%s\n' "$hr_min" \
    "echo '{\"x\":1}'; echo boom >&2; exit 1" > "$HRD/fake/outfail"
chmod +x "$HRD/fake/outfail"
is "#2112: a sub-reconcile that prints and exits 1: its line still reaches the caller, and its stderr's first line is the fault shown" \
    "1 8 1 exited 1: boom" \
    "$(hr "$HRD/fake/outfail" "$HRD/pay" sub-reconcile) $(grep -o 'exited [0-9]*: .*' "$HRD/tmux.log")"
is "#2112: agent-state sub-reconcile hands the board's line to Claude Code on stdout and exits 0, though the verb failed" \
    '0:{"x":1}' "$(env HRLOG="$HRD/tmux.log" PATH="$HRD/bin:$PATH" XDG_STATE_HOME="$HRD/state" \
        TMUX="$HRD/tt/default,1,0" COCKPIT_TUI_BIN="$HRD/fake/outfail" \
        "$DIR/scripts/agent-state" sub-reconcile < "$HRD/pay" > "$HRD/out" 2>/dev/null
    printf '%s:%s' "$?" "$(cat "$HRD/out")")"
# #2124: from a board at TUI_MIN, an exit 2 gets make tui alone only when tui_stale reads its
# stderr as an older board's (#1987). One with no such line is shown as exit 1 is, with no
# advice, and with no stderr the words end at the exit. One that has gone missing is named
# missing, not older (#2099).
printf '#!/bin/sh\n[ "$1" = --version ] && { echo "cockpit-tui %s"; exit 0; }\nexit 2\n' \
    "$hr_min" > "$HRD/fake/twomin"
chmod +x "$HRD/fake/twomin"
hr "$HRD/fake/twomin" "$HRD/pay" >/dev/null
is "a board at TUI_MIN that exits 2 with no stderr: exited 2, no advice (#2124)" \
    "display-message -d 0 -l tmux-cockpit: cockpit-tui hook sub-start exited 2" \
    "$(cat "$HRD/tmux.log")"
hr_gone="no cockpit-tui runs at $HRD/fake/missing: $(. "$DIR/scripts/lib/tui.sh" &&
    printf '%s' "$TUI_FIX")"
hr "$HRD/fake/missing" "$HRD/pay" >/dev/null
is "a board that has gone missing: the error says none runs at its path, not older (#2099)" \
    "display-message -d 0 -l tmux-cockpit: cockpit-tui hook sub-start exited 127; $hr_gone" \
    "$(cat "$HRD/tmux.log")"
# #2152: a board whose verb exits 1 and that does not answer --version within TUI_BOUND: the
# error says so, once the bound ends each check.
printf '#!/bin/sh\n[ "$1" != --version ] || exec sleep 15\nexit 1\n' > "$HRD/fake/hang"
chmod +x "$HRD/fake/hang"
hr_h="cockpit-tui at $HRD/fake/hang did not answer --version within 2 s: $(
    . "$DIR/scripts/lib/tui.sh" && printf '%s' "$TUI_FIX")"
COCKPIT_TUI_BOUND=2 hr "$HRD/fake/hang" "$HRD/pay" >/dev/null
is "a board that exits 1 and is silent on --version for 2 s: the error says so (#2152)" \
    "display-message -d 0 -l tmux-cockpit: cockpit-tui hook sub-start exited 1; $hr_h" \
    "$(cat "$HRD/tmux.log")"
# #2155: one refusal asks the board's version once, whichever of hook_run's checks it reaches: an
# exit 3, a death by a signal kill -l names, or any other exit. Each stand-in logs its --version,
# to which it prints nothing, as a board that will not run does, and fails its hook at once.
for hr_f in 'vthree:exit 3' 'vabort:ulimit -c 0; kill -ABRT $$' 'vone:exit 1'; do
    printf '#!/bin/sh\n[ "$1" != --version ] || { echo x >> "$HRV"; exit 0; }\n%s\n' \
        "${hr_f#*:}" > "$HRD/fake/${hr_f%%:*}"
done
chmod +x "$HRD/fake/vthree" "$HRD/fake/vabort" "$HRD/fake/vone"
hr_v() {                      # <stand-in>: how many --version one hook_run refusal asked
    : > "$HRD/v.log"; HRV="$HRD/v.log" hr "$HRD/fake/$1" "$HRD/pay" > /dev/null
    grep -c . "$HRD/v.log"
}
is "one hook_run refusal asks --version once: exit 3, a signal, exit 1 (#2155)" "1|1|1" \
    "$(hr_v vthree)|$(hr_v vabort)|$(hr_v vone)"
# #2155: sub-reconcile's Stop on a board that exits 3 at once and does not answer --version within
# TUI_BOUND. hook_run's checks share one wait, so the Stop ends inside 5 s, the timeout review-gate's
# Stop entry had, with the error shown: three waits ran past it. The count and the line hold
# whatever the box's load.
printf '#!/bin/sh\n[ "$1" != --version ] || { echo x >> "$HRV"; exec sleep 15; }\nexit 3\n' \
    > "$HRD/fake/vhang"
chmod +x "$HRD/fake/vhang"
hr_vh="cockpit-tui at $HRD/fake/vhang did not answer --version within 2 s: $(
    . "$DIR/scripts/lib/tui.sh" && printf '%s' "$TUI_FIX")"
: > "$HRD/tmux.log"; : > "$HRD/v.log"
feed '{"session_id":"s1","hook_event_name":"Stop","stop_hook_active":false}'$'\n' \
    env HRLOG="$HRD/tmux.log" HRV="$HRD/v.log" PATH="$HRD/bin:$PATH" \
    XDG_STATE_HOME="$HRD/state" TMUX="$HRD/tt/default,1,0" TMUX_PANE=%1 \
    COCKPIT_TUI_BOUND=2 COCKPIT_TUI_BIN="$HRD/fake/vhang" \
    timeout 5 "$DIR/scripts/agent-state" sub-reconcile \
    > /dev/null 2>&1
hr_rc=$?
is "sub-reconcile's Stop on a board that exits 3 and is silent ends inside 5 s, asks once (#2155, #2112)" \
   "0|1|display-message -d 0 -l tmux-cockpit: cockpit-tui hook sub-reconcile exited 3; $hr_vh" \
   "$hr_rc|$(grep -c . "$HRD/v.log")|$(cat "$HRD/tmux.log")"
# #2120: an exit above 128 that kill -l names, from a board at TUI_MIN, is a death by that
# signal. The error names the exit, the signal and its stderr's first line, control characters
# made spaces as exit 1's are, and no stale fix. A binary that tui_check refuses, as the abort
# stand-in that dies on --version too, keeps stale_fix's line. An exit above 128 that names no
# signal is shown as any other odd exit (#2124): 200, which kill -l refuses, and 160, signal 32,
# for which it prints nothing and returns 0 (#2132).
{ printf '#!/bin/sh\n[ "$1" = --version ] && { echo "cockpit-tui %s"; exit 0; }\n' "$hr_min"
  printf '%s\n' 'echo leak' \
      "printf 'cockpit-tui: hook: panicked at src/hook.rs:9:5:\\tboom\\nmore\\n' >&2" \
      'ulimit -c 0; kill -ABRT $$'
} > "$HRD/fake/sigmin"
printf '#!/bin/sh\n[ "$1" = --version ] && { echo "cockpit-tui %s"; exit 0; }\nkill -KILL $$\n' \
    "$hr_min" > "$HRD/fake/killmin"
printf '#!/bin/sh\n[ "$1" = --version ] && { echo "cockpit-tui %s"; exit 0; }\nexit 200\n' \
    "$hr_min" > "$HRD/fake/twohundred"
printf '#!/bin/sh\n[ "$1" = --version ] && { echo "cockpit-tui %s"; exit 0; }\nexit 160\n' \
    "$hr_min" > "$HRD/fake/onesixty"
chmod +x "$HRD/fake/sigmin" "$HRD/fake/killmin" "$HRD/fake/twohundred" "$HRD/fake/onesixty"
hr_sig='cockpit-tui: hook: panicked at src/hook.rs:9:5: boom'
hr_dm='display-message -d 0 -l tmux-cockpit: cockpit-tui hook sub-start'
is "a board at TUI_MIN that dies of SIGABRT: status 1, no stdout, the signal and its line (#2120)" \
    "1 0 1|$hr_dm exited 134, signal 6 (SIGABRT): $hr_sig" \
    "$(hr "$HRD/fake/sigmin" "$HRD/pay")|$(cat "$HRD/tmux.log")"
is "a board at TUI_MIN killed by SIGKILL, with no stderr: status 1, no stdout, the signal (#2120)" \
    "1 0 1|$hr_dm exited 137, signal 9 (SIGKILL)" \
    "$(hr "$HRD/fake/killmin" "$HRD/pay")|$(cat "$HRD/tmux.log")"
hr "$HRD/fake/abort" "$HRD/pay" >/dev/null
is "a binary that aborts on --version too keeps stale_fix's line, with no signal named (#2120)" \
    "$hr_dm exited 134; $(
        COCKPIT_TUI_BIN=$HRD/fake/abort
        . "$DIR/scripts/lib/tui.sh" && tui_refusal 1 && printf '%s' "$REPLY")" \
    "$(cat "$HRD/tmux.log")"
hr "$HRD/fake/twohundred" "$HRD/pay" >/dev/null
is "a board at TUI_MIN that exits 200 names no signal: exited 200, no advice (#2124)" \
    "$hr_dm exited 200" "$(cat "$HRD/tmux.log")"
hr "$HRD/fake/onesixty" "$HRD/pay" >/dev/null
is "a board at TUI_MIN that exits 160 names no signal: exited 160, no advice (#2124)" \
    "$hr_dm exited 160" "$(cat "$HRD/tmux.log")"
# #2124: any other odd exit from a board at TUI_MIN is shown as exit 1 is, its stderr's first
# line with control characters made spaces, and no advice. An exit 2 whose stderr tui_stale
# reads as an older board's keeps make tui alone. Each stand-in answers --version at TUI_MIN.
for hr_f in 'twostale:2:echo "cockpit-tui: unknown screen hook" >&2' \
        "twoother:2:printf 'cockpit-tui: hook: payload is not JSON\\t1\\nmore\\n' >&2" \
        'panic101:101:printf "thread '\''main'\'' panicked at src/hook.rs:9:5:\nboom\n" >&2' \
        "seven:7:printf 'cockpit-tui: hook: an exit the verb never gives\\n' >&2" 'onebare:1:'; do
    hr_r=${hr_f#*:}
    printf '#!/bin/sh\n[ "$1" = --version ] && { echo "cockpit-tui %s"; exit 0; }\n%s\nexit %s\n' \
        "$hr_min" "${hr_r#*:}" "${hr_r%%:*}" > "$HRD/fake/${hr_f%%:*}"
    chmod +x "$HRD/fake/${hr_f%%:*}"
done
hr "$HRD/fake/twostale" "$HRD/pay" >/dev/null
is "a board at TUI_MIN that exits 2 as an older board does keeps make tui alone (#2124)" \
    "$hr_dm exited 2; $(. "$DIR/scripts/lib/tui.sh" && printf '%s' "$TUI_BUILD_MSG")" \
    "$(cat "$HRD/tmux.log")"
hr "$HRD/fake/twoother" "$HRD/pay" >/dev/null
is "a board at TUI_MIN that exits 2 with another line: exited 2 and the line, no advice (#2124)" \
    "$hr_dm exited 2: cockpit-tui: hook: payload is not JSON 1" "$(cat "$HRD/tmux.log")"
hr "$HRD/fake/panic101" "$HRD/pay" >/dev/null
is "a board at TUI_MIN that panics with exit 101: exited 101 and the panic's line (#2124)" \
    "$hr_dm exited 101: thread 'main' panicked at src/hook.rs:9:5:" "$(cat "$HRD/tmux.log")"
hr "$HRD/fake/seven" "$HRD/pay" >/dev/null
is "a board at TUI_MIN that exits 7: exited 7 and its line, no advice (#2124)" \
    "$hr_dm exited 7: cockpit-tui: hook: an exit the verb never gives" "$(cat "$HRD/tmux.log")"
hr "$HRD/fake/onebare" "$HRD/pay" >/dev/null
is "a board at TUI_MIN whose verb exits 1 with no stderr: exited 1, no dangling colon (#2124)" \
    "$hr_dm exited 1" "$(cat "$HRD/tmux.log")"
unset hr_min hr_why hr_gone hr_sig hr_dm hr_f hr_r hr_h
# Any other exit keeps the stale fix: a board below TUI_MIN, as the 0.5.0 one is, tui-fetch
# replaces (#1949).
hr "$HRD/fake/old" "$HRD/pay" >/dev/null
is "the 0.5.0 board's exit 2 gets the stale fix" \
    "display-message -d 0 -l tmux-cockpit: cockpit-tui hook sub-start exited 2; $(
        . "$DIR/scripts/lib/tui.sh" && tui_refusal 2 && printf '%s' "$REPLY")" \
    "$(cat "$HRD/tmux.log")"
: > "$HRD/none.in"; head -c 10485760 /dev/zero | tr '\0' x > "$HRD/big.in"
printf '\377\376{"session_id":"s2","agent_id":"a1"}\n' > "$HRD/bytes.in"
is "the binary fed no payload, 10 MB with no newline, or bytes that are not UTF-8: exit 0, no more" \
    "0 0 0|0 0 0|0 0 0" "$(hr "$COCKPIT_TUI_BIN" "$HRD/none.in")|$(
        hr "$COCKPIT_TUI_BIN" "$HRD/big.in")|$(hr "$COCKPIT_TUI_BIN" "$HRD/bytes.in")"
is "a verb the binary does not have: refused, status 1, one error shown" "1 0 1" \
    "$(hr "$COCKPIT_TUI_BIN" "$HRD/pay" sub-nope)"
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
unset -f hr hr_odd hr_closed hr_v
unset hr_r hr_f hr_t hr_vh hr_rc

slcmds() { jq -r '.hooks | to_entries[] | .key as $k | .value[].hooks[].command
    | select(test("agent-state ")) | "\($k):" + sub(".*agent-state "; "")' "$1" | sort |
        tr '\n' ' ' | sed 's/ $//'
    }
slucount() { jq -r --arg c \
        "$1" '[.. | strings | select(test("TMUX_COCKPIT_DIR.*/scripts/agent-state " + $c + "$"))] | length' "$SLU/.claude/settings.json"
}
sluall() { for c in running wake off sub-start sub-stop sub-idle sub-end pre-tool post-tool; do slucount $c
    done | tr '\n' ' ' | sed 's/ $//'
}
slrun() { env -u TMUX -u TMUX_PANE HOME="$SLH" XDG_BIN_HOME="$SLH/bin" XDG_CONFIG_HOME="$SLH/cfg" \
        TMUX_TMPDIR="$SLH" "$DIR/install.sh" "$@" 2>&1
}
slown() { jq -r --arg c \
        "$1" '[.. | strings | select(test("TMUX_COCKPIT_DIR.*/scripts/agent-state " + $c + "$"))] | length' "$SLH/.claude/settings.json"
}
slrow() { slrun --check | sed -n "s/^\[ *\([a-z]*\) *\] *$1 *\(.*\)/\1 \2/p" | sed 's/  */ /g; s/ $//'; }
slnx() {                      # the copy's hooks and mod rows, as "<mark> <row> <found>;"
    env -u TMUX -u TMUX_PANE HOME="$SLH" XDG_BIN_HOME="$SLH/bin" XDG_CONFIG_HOME="$SLH/cfg" \
        TMUX_TMPDIR="$SLH" "$SLNX/install.sh" --check 2>&1 |
        sed -n 's/^\[ *\([a-z]*\) *\] *\(hooks\|mod\)  *\(.*\)/\1 \2 \3/p' |
        sed 's/  */ /g; s/ $//' | tr '\n' ';'
}
slexb() {                     # <jq filter>: the copy's example, the checkout's run through it
    jq "$1" "$DIR/examples/claude-hooks.json" > "$SLNX/examples/claude-hooks.json"
}
slref() {                     # <file> <args>: "<exit>|<lines equal to $slwant>|<file>|<folder>"
    local out rc ls0 src=$1
    shift
    cp "$src" "$SLSET"; cp "$src" "$SLH/before.json"; ls0=$(ls -A "$SLH/.claude")
    out=$(slrun "$@"); rc=$?
    printf '%s|%s|%s|%s' "$rc" "$(printf '%s\n' "$out" | grep -cxF -- "$slwant")" \
        "$(cmp -s "$SLSET" "$SLH/before.json" && echo same || echo changed)" \
        "$([ "$(ls -A "$SLH/.claude")" = "$ls0" ] && echo same || echo changed)"
}
slarun() {                    # [env words...]: install.sh --check in SLA's home
    env -u TMUX -u TMUX_PANE -u CLAUDE_CONFIG_DIR HOME="$SLA" XDG_BIN_HOME="$SLA/bin" \
        XDG_CONFIG_HOME="$SLA/cfg" TMUX_TMPDIR="$SLA" "$@" "$DIR/install.sh" --check 2>&1
}
slarow() {                    # <row> [env words...]: "<level> <row's text and fix>", spaces squeezed
    local r=$1
    shift
    slarun "$@" | awk -v r="$r" '$4 == r { s = $2; for (i = 5; i <= NF; i++) s = s " " $i; print s }'
}
rrf_job() {
    pgrep -P "$("$TMUX_REAL" -L "$RRF" display-message -p '#{pid}')" -f 'tmux-review --deliver' \
        >/dev/null && echo running || echo gone
}
wscall() { : > "$WSLOG"
    PATH="$WSD:$PATH" TMUX="$SOCKDIR/$WS,0,0" "$DIR/scripts/agent-state" "$@" \
        < "${WSIN:-/dev/null}" >/dev/null 2>&1
    wc -l < "$WSLOG" | tr -d ' '; }
wssince() { "$TMUX_REAL" -L "$WS" show-option -pqv -t "$WSP" @panestate_since; }
wsstop() { printf '{"session_id":"s1","hook_event_name":"Stop","background_tasks":[%s]}\n' "$1"; }
wsg() { "$TMUX_REAL" -L "$WS" display -p -t "$WSP" "$1"; }
wsrun() {                     # <stop|held>: its calls, then the pane's state, count and auto runs
    local n
    "$TMUX_REAL" -L "$WS" set -p -t "$WSP" @panestate running \; set -pu -t "$WSP" @cockpit_bg \
        >/dev/null 2>&1
    : > "$WSLOG"
    TMUX="$SOCKDIR/$WS,0,0" TMUX_PANE="$WSP" COCKPIT_TMUX="$WSD/hook/tmux" \
        "$DIR/scripts/agent-state" sub-reconcile < "$WSD/$1.json" >/dev/null 2>&1
    n=$(wc -l < "$WSLOG" | tr -d ' ')
    printf '%s|%s|%s|%s' "$n" "$(wsg '#{@panestate}')" "$(wsg '#{@cockpit_bg}')" \
        "$(command grep "account-auto $WSP" "$WSLOG" | command grep -vc limit)"
}
ts() {                        # <cmd> <json>  one payload through the hook, exit status last
    feed "$2"$'\n' env XDG_STATE_HOME="$TSD/state" "$DIR/scripts/agent-state" "$1" 2>&1
    echo "rc=$?"
}
tslive() { [ -f "$TSLIVE" ] && printf 'set=[%s]' "$(cut -f2- "$TSLIVE" | tr '\t' ' ')"; }
tsrows() { awk -F'\t' '{ $1 = ""; sub(/^ /, ""); printf "%s%s", (NR > 1 ? "|" : ""), $0 }' \
        "$TSLOG" 2>/dev/null
}
tsstop() {                    # <tool_input.task_id> <tool_response.task_id> <task_type> <command>
    printf '{"session_id":"%s","hook_event_name":"PostToolUse","tool_name":"TaskStop","tool_input":{"task_id":"%s"},"tool_response":{"message":"Successfully stopped task: %s (%s)","task_id":"%s","task_type":"%s","command":"%s"},"tool_use_id":"toolu_01W2","duration_ms":2}' \
        "$TSS" "$1" "$2" "$4" "$2" "$3" "$4"
}
tsfin() {                     # <background_tasks array body> [last message]
    printf '{"session_id":"%s","hook_event_name":"Stop","stop_hook_active":false,"last_assistant_message":"%s","background_tasks":[%s],"session_crons":[]}' \
        "$TSS" "${2:-end}" "$1"
}
tsbail() {                    # "set" or "none" for the .live, then the log's rows (#407)
    printf '%s %s' "$([ -e "$TSLIVE" ] && echo set || echo none)" "$(tsrows)"
}
tsrep() {                     # <text> <n>: the text n times
    local s='' i
    for ((i = 0; i < $2; i++)); do s+=$1; done
    printf '%s' "$s"
}
tstm() {                      # <description body>: one Stop with a teammate that has it
    ts sub-reconcile "$(tsfin "{\"id\":\"t1\",\"type\":\"teammate\",\"description\":\"$1\"}")" \
        >/dev/null
}
tsdesc() {                    # <description body>: whole, changed or none in the set, then the log
    local d=none
    [ -f "$TSLIVE" ] && d=changed && [ "$(cut -f3 "$TSLIVE")" = "$1" ] && d=whole
    printf '%s [%s]' "$d" "$(tsrows)"
}
tsmates() {                   # <n>: one Stop, n teammates of TSCJK: the set whole or not, the log
    local i a='' e='' d=none
    for ((i = 1; i <= $1; i++)); do
        a+=",{\"id\":\"t$i\",\"type\":\"teammate\",\"description\":\"$TSCJK\"}" e+=$'\t'$TSCJK
    done
    rm -rf "$TSD/state"; ts sub-reconcile "$(tsfin "${a#,}")" >/dev/null
    [ -f "$TSLIVE" ] && d=changed && [ "$(cut -f2- "$TSLIVE")" = "$e" ] && d=whole
    printf '%s [%s]' "$d" "$(tsrows)"
}
tsdoc() {                     # [VAR=value...]: the doctor, on the block's state dir
    env -u TMUX -u TMUX_PANE HOME="$TSD/h" XDG_STATE_HOME="$TSD/state" \
        XDG_BIN_HOME="$TSD/h/bin" XDG_CONFIG_HOME="$TSD/h/cfg" TMUX_TMPDIR="$TSD/tt" "$@" \
        "$DIR/install.sh" --check 2>&1
}
tsmark() { sed -n 's/^\[ *\([a-z]*\) *\] *reconcile .*/\1/p'; }
tsline() { grep -F '] reconcile'; }
tsstub() {                    # <name> <its subs arm>: a cockpit-tui stand-in at TUI_MIN
    printf '%s\n' '#!/bin/sh' 'case $1 in' "--version) echo 'cockpit-tui $TSMIN' ;;" \
        "subs) $2 ;;" '*) echo "cockpit-tui: unknown screen $1" >&2; echo "usage-of-$1" >&2; exit 2 ;;' \
        'esac' > "$TSD/stub/$1"
    chmod +x "$TSD/stub/$1"
}
tirun() { env -u TMUX -u TMUX_PANE HOME="$TIH" XDG_BIN_HOME="$TIH/bin" XDG_CONFIG_HOME="$TIH/cfg" \
        TMUX_TMPDIR="$TIH" "$DIR/install.sh" "$@" 2>&1
}
tihk() { tirun --check | sed -n 's/^\[ *\([a-z]*\) *\] *hooks *\(.*\)/\1 \2/p' |
        sed 's/  */ /g; s/ $//'
}
tin() { jq -r --arg ev "$1" --arg m "$2" --arg c \
        "$3" '[.hooks[$ev][]? | select((.matcher // "") == $m) | .hooks[].command | select(test("agent-state " + $c + "$"))] | length' "$TIH/.claude/settings.json"
}
ac_unfolded() {               # -> each shipped file holding a glob match that is not m/i
    local f n m
    while IFS= read -r f; do
        n=$(grep -oF '#{@cockpit_agents_glob}' "$f" | wc -l)
        m=$(grep -oE "$AC_RE" "$f" | wc -l)
        [ "$n" = "$m" ] || printf '%s ' "${f#"$DIR"/}"
    done < <(grep -rlF '#{@cockpit_agents_glob}' "$DIR/cockpit.tmux" "$DIR/examples" \
        "$DIR/scripts" "$DIR/tui/src")
}
ac() { "$TMUX_REAL" -L "$AC" "$@"; }
ac_pane() {                   # ac_pane <argv0> -> a new window's pane running sleep as <argv0>
    local p
    p=$(ac new-window -d -P -F '#{pane_id}' -t t: -c "$ACD" "exec -a $1 sleep 300")
    until_out "$1" ac display -p -t "$p" '#{pane_current_command}'
    printf '%s' "$p"
}
ac_each() {                   # ac_each <format> -> its value on cursor, OPENCODE, CLAUDE, snooze
    local p
    for p in "$ACU" "$ACO" "$ACL" "$ACS"; do printf '%s ' "$(ac display -p -t "$p" "$1")"; done
}
ac_wd() {                     # ac_wd <pane> -> the board's agent field for it
    TMUX="$ACSP,0,0" "$COCKPIT_TUI_BIN" panes id,agent </dev/null 2>/dev/null |
        awk -F "$(printf '\037')" -v p="$1" '$1 == p { print $2 }'
}
ac_jump() {                   # ac_jump <from> -> the pane prefix u lands on
    TMUX="$ACSP,0,0" "$DIR/scripts/tmux-jump" "$1" ac-client </dev/null >/dev/null 2>&1
    ac display -p -t t: '#{pane_id}'
}
ac_deliver() {                # ac_deliver <pane>: one delivery; the store is copied each time
    cp "$ACD/store" "$ACD/store.$1"
    TMUX="$ACSP,0,0" "$DIR/scripts/tmux-review" --deliver ac-client "$1" "$ACD/store.$1" \
        </dev/null >/dev/null 2>&1
}
ac_o() {                      # ac_o <folder>: one o on snooze; note, which, done and stub/ran there
    mkdir -p "$1/stub" "$1/home/.claude"
    printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> "${0%%/*}/ran"\nexec sleep 300\n' > "$1/stub/claude"
    chmod +x "$1/stub/claude"
    ac new-window -d -t t: -c "$1" "PATH=$(tq "$1/stub"):\$PATH; export PATH; \
command -v claude > $(tq "$1/which"); env AC_ROW=$(tq "$1") COCKPIT_TUI_BIN=$(tq "$ACD/bin") \
HOME=$(tq "$1/home") XDG_STATE_HOME=$(tq "$1/state") COCKPIT_LOG=$(tq "$1/tui.log") \
$(tq "$DIR/scripts/cockpit-board") -c ac-client; \
echo x > $(tq "$1/done")"
    until_file "$1/done" 'x'
}
j3rows() {                    # the hooks and statusline rows, as "<mark> <row> <found>;"
    env -u TMUX -u TMUX_PANE PATH="$J3/shim:$PATH" HOME="$J3/home" \
        XDG_BIN_HOME="$J3/home/bin" XDG_CONFIG_HOME="$J3/home/cfg" TMUX_TMPDIR="$J3" \
        "$DIR/install.sh" --check 2>&1 \
    | sed -n 's/^\[ *\([a-z]*\) *\] *\(hooks\|statusline\) *\(.*\)/\1 \2 \3/p' \
    | sed 's/  */ /g; s/ $//' | tr '\n' ';'
}
nf_run() {                    # <what the stubs do> [mktemp's answer], under umask 022
    # -> exit|settings.json: none, theirs, ours or other|its .bak|temp files left beside it
    local rc s
    umask 022; rm -rf "${NF:?}/h"; mkdir -p "$NF/h"; printf 'keep\n' > "$NF/canary"
    env -u CLAUDE_CONFIG_DIR -u TMUX -u TMUX_PANE HOME="$NF/h" XDG_BIN_HOME="$NF/h/bin" \
        XDG_CONFIG_HOME="$NF/h/cfg" TMUX_TMPDIR="$J3" NF_DO="$1" NF_SET="$nf_set" \
        NF_ANSWER="${2-}" NF_JQ="$nf_jq" NF_MK="$nf_mk" NF_MV="$nf_mv" PATH="$NF/bin:$PATH" \
        timeout 60 "$DIR/install.sh" --hooks </dev/null >"$NF/out" 2>&1
    rc=$?
    if [ ! -e "$nf_set" ]; then s=none
    elif grep -q theirs "$nf_set"; then s=theirs
    elif grep -q 'scripts/agent-state' "$nf_set"; then s=ours
    else s=other; fi
    printf '%s|%s|%s|%s' "$rc" "$s" "$([ -e "$nf_set.bak" ] && echo bak || echo none)" \
        "$(find "$NF/h/.claude" -maxdepth 1 -name 'settings.json.*' ! -name '*.bak' 2>/dev/null \
            | wc -l | tr -d ' ')"
}
nf_said() { grep -cxF -- "$1" "$NF/out"; }
mcset() {                     # <base file> <jq object> -> the faked HOME's settings.json
    jq --arg d "$MCD" ". + $2" "$1" > "$MC/h/.claude/settings.json"
}
mcrow() {                     # [PATH] [HOME] [install.sh] -> "<mark> <found> <fix>" of the mod row
    env -u TMUX -u TMUX_PANE PATH="${1:-$PATH}" HOME="${2:-$MC/h}" XDG_BIN_HOME="$MC/bin" \
        XDG_CONFIG_HOME="$MC/cfg" TMUX_TMPDIR="$MC/tt" "${3:-$DIR/install.sh}" --check 2>&1 |
        sed -n 's/^\[ *\([a-z]*\) *\] mod  *\(.*\)/\1 \2/p' | sed 's/  */ /g; s/ $//'
}
mcjq() {                      # <folder> <shell lines>: a jq there that says jq-9.9, then runs them
    printf '#!/bin/sh\n[ "$1" = --version ] && { echo jq-9.9; exit 0; }\n%s\n' "$2" > "$1/jq"
    chmod +x "$1/jq"
}
mcbad() {                     # <jq over the good settings> -> the mod row
    mcset "$MC/hooks.json" "($MCOURS + $MCON) | $1"; mcrow
}
mcrest() {                    # [PATH] -> the hooks and statusline rows, as printed
    env -u TMUX -u TMUX_PANE PATH="${1:-$PATH}" HOME="$MC/h" XDG_BIN_HOME="$MC/bin" \
        XDG_CONFIG_HOME="$MC/cfg" TMUX_TMPDIR="$MC/tt" "$DIR/install.sh" --check 2>&1 |
        sed -n '/^\[ *[a-z]* *\] \(hooks\|statusline\) /p'
}
cc_box() {                    # <box> <file>: the settings.json of HOME's ~/.claude and the dir
    mkdir -p "$CC/$1/h/.claude" "$CC/$1/cfg"
    cp "$2" "$CC/$1/h/.claude/settings.json"; cp "$2" "$CC/$1/cfg/settings.json"
}
cc_run() {                    # <box> <command...>: on that box, CLAUDE_CONFIG_DIR its config dir
    local b="$CC/$1"; shift
    env -u TMUX -u TMUX_PANE HOME="$b/h" XDG_BIN_HOME="$b/bin" XDG_CONFIG_HOME="$b/xdg" \
        TMUX_TMPDIR="$CC/tt" CLAUDE_CONFIG_DIR="$b/cfg" "$@" </dev/null 2>&1
}
cc_has() {                    # <settings.json>: yes when a hook runs from cockpit's shipped root,
    local n                   # the path --hooks writes, read as slown reads it (#1740)
    n=$(jq '[.hooks[]?[]?.hooks[]?.command? // "" | select(test("TMUX_COCKPIT_DIR.*/scripts/"))]
            | length' "$1" 2>/dev/null)
    [ "${n:-0}" -gt 0 ] && echo yes || echo no
}
cc_row() {                    # <row>: its mark and found column in cc_out, one space apart
    printf '%s\n' "$cc_out" | sed -n "s/^\[ *\([a-z]*\) *\] $1  *\(.*\)/\1 \2/p" |
        sed 's/  */ /g; s/ $//'
}
echo "== poller: a pane on another CLAUDE_CONFIG_DIR is polled against that dir (#194) =="
av_setup
if need_tmux "poller config dirs" || [ ! -d /proc/self ]; then :; else
PD=$(mktmpd); PDS="cockpit-pd-$$"; SOCKS="$SOCKS $PDS"
PDA="$PD/cfg a #1 'q'"; mkdir -p "$PDA" "$PD/S" "$PD/bin"
cp "$AVF/blocked.json" "$PDA/agents.json"; cp "$AVF/working.json" "$PD/S/agents.json"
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
pd_tm set-environment -g PATH "$PD/bin:$AVBIN:$PATH"
# The server's own dir: the default poller must not take it for the panes with none (#194).
pd_tm set-environment -g CLAUDE_CONFIG_DIR "$PD/S"
# The start's job reads lib/xdg.sh from the plugin's folder (#2544).
pd_tm set-environment -g TMUX_COCKPIT_DIR "$DIR"
PD1=$(pd_tm list-panes -t t -F '#{pane_id}')
PD2=$(pd_tm new-window -d -P -F '#{pane_id}' -c "$PD" 'exec -a claude bash')
pd_hook() {                   # pd_hook <pane> [env...]: a relayed agent_needs_input from <pane>
    feed '{"notification_type":"agent_needs_input","message":"m"}' \
        env -u CLAUDE_CONFIG_DIR -u COCKPIT_NO_AUTOSTART "${@:2}" TMUX="$PDT" TMUX_PANE="$1" \
            PATH="$AVREC:$PATH" "$DIR/scripts/agent-state" notify >/dev/null 2>&1
}
pd_key() { printf '%s' "$1" | cksum | cut -d' ' -f1; }
pd_live() {                   # pd_live <slot option>: a live poller holds it
    local p; p=$(pd_tm show-option -gqv "$1")
    [ -n "$p" ] && [ "$(cat "/proc/$p/comm" 2>/dev/null)" = cockpit-poll ]
}
pd_yn() { "$@" && echo yes || echo no; }
pd_opt() { pd_tm show-option -gqv "$1"; }
pd_st() { pd_tm show-option -pqv -t "$1" @panestate; }
PDK=$(pd_key "$PDA")
pd_hook "$PD1" CLAUDE_CONFIG_DIR="$PDA"
pd_hook "$PD2"
av_wait 'pd_live @cockpit_poll_pid_$PDK && pd_live @cockpit_poll_pid'
is "a pane on another config dir gets a poller of its own, beside the default one" "yes yes" \
   "$(pd_yn pd_live "@cockpit_poll_pid_$PDK") $(pd_yn pd_live @cockpit_poll_pid)"
is "...the dir is recorded on its pane, as claude got it" "$PDA" \
   "$(pd_tm show-option -pqv -t "$PD1" @cockpit_cfg)"
av_wait '[ "$(pd_st "$PD1") $(pd_st "$PD2")" = "needs-input running" ]'
is "each pane shows its own dir's agents" "needs-input running" "$(pd_st "$PD1") $(pd_st "$PD2")"
is "the dir reaches claude intact: a space, a # and a quote" "yes" \
   "$(pd_yn grep -qxF "cfg=$PDA" "$PDLOG")"
is "a pane whose hook saw no dir is polled on the default, not the server's" "yes no" \
   "$(pd_yn grep -qx 'cfg=<unset>' "$PDLOG") $(pd_yn grep -qxF "cfg=$PD/S" "$PDLOG")"
# claude restarts in the pane on another dir: the pane is recorded anew, that dir's poller
# serves it, and the old dir's, with no pane left, leaves.
PDB="$PD/cfg b"; mkdir -p "$PDB"; cp "$AVF/working.json" "$PDB/agents.json"; PDKB=$(pd_key "$PDB")
pd_hook "$PD1" CLAUDE_CONFIG_DIR="$PDB"
pd_moved() {                  # the new dir's poller serves the pane, and the old dir's left
    pd_live "@cockpit_poll_pid_$PDKB" && [ -z "$(pd_opt "@cockpit_poll_pid_$PDK")" ] \
        && [ "$(pd_st "$PD1")" = running ]
}
av_wait pd_moved
PDNOW="$(pd_tm show-option -pqv -t "$PD1" @cockpit_cfg)|$(pd_st "$PD1")"
is "a pane whose dir changes mid-run is served by the new dir, and the old dir's poller leaves" \
   "$PDB|running|yes|" \
   "$PDNOW|$(pd_yn pd_live "@cockpit_poll_pid_$PDKB")|$(pd_opt "@cockpit_poll_pid_$PDK")"
# The pane goes: the dir's poller counts three ticks with none of its panes, then leaves.
pd_tm kill-pane -t "$PD1"
av_wait '[ -z "$(pd_tm show-option -gqv @cockpit_poll_pid_$PDKB)" ]'
PDNOW="$(pd_opt "@cockpit_poll_pid_$PDKB")|$(pd_opt "@cockpit_poll_dir_$PDKB")"
is "a dir poller whose last pane went leaves and unpublishes, its dir too" "||" \
   "$PDNOW|$(pd_opt "@cockpit_poll_dir_$PDK")"
is "...and the default poller stays" "yes" "$(pd_yn pd_live @cockpit_poll_pid)"
# A dir slot whose poller is gone and whose dir no pane holds: the sweep takes it back, by
# compare-and-set, and the process at that pid is not signalled.
sleep 300 & PDSLEEP=$!; PDSLEEPS=$(pid_start "$PDSLEEP")
pd_tm set -g @cockpit_poll_pid_99 "$PDSLEEP" \; set -g @cockpit_poll_dir_99 "$PD/gone"
env -u COCKPIT_NO_AUTOSTART -u TMUX_PANE TMUX="$PDT" PATH="$AVREC:$PATH" \
    "$DIR/scripts/agent-state" sweep </dev/null >/dev/null 2>&1
is "a sweep takes back a dead dir slot no pane holds, and signals nothing" "|yes" \
   "$(pd_opt @cockpit_poll_pid_99)|$(pd_yn kill -0 "$PDSLEEP")"
pid_sig TERM "$PDSLEEP" "$PDSLEEPS" >/dev/null; wait "$PDSLEEP" 2>/dev/null
# Two dirs on one cksum never share a slot. The start takes the key as cockpit-tui's own cksum, so
# the second dir's key is the first's here by its dir option, which names the first dir.
PDK2=$(pd_key "$PD/second")
pd_tm set -g @cockpit_poll_dir_7 "$PD/first" \; set -g "@cockpit_poll_dir_$PDK2" "$PD/first" \; \
    set -gu @cockpit_poll_err
: > "$AVLOG"
pd_hook "$PD2" CLAUDE_CONFIG_DIR="$PD/second"
is "a second dir on a key another dir holds starts nothing and says why" \
   "0|$PD/first|config dirs share a poller key: $PDK2" \
   "$(grep -c '^-u run-shell -b ' "$AVLOG")|$(pd_opt "@cockpit_poll_dir_$PDK2")|$(
       pd_opt @cockpit_poll_err)"
pd_tm set -gu @cockpit_poll_err \; set -gu "@cockpit_poll_dir_$PDK2"
env -u TMUX_PANE TMUX="$PDT" PATH="$PD/bin:$AVBIN:$PATH" COCKPIT_POLL_KEY=7 \
    CLAUDE_CONFIG_DIR="$PD/second" timeout 20 "$COCKPIT_TUI_BIN" poll \
        </dev/null >/dev/null 2>&1
is "...and a poller for it refuses the slot at its claim" "|config dirs share a poller key: 7" \
   "$(pd_opt @cockpit_poll_pid_7)|$(pd_opt @cockpit_poll_err)"
# #1908: a dir whose name ends in ;. tmux reads an argument that ends in ; as the end of its
# command, so @cockpit_poll_dir_<key> lost the ;, and the dir's own poller found another dir in
# its slot and refused it: "config dirs share a poller key".
PDC="$PD/cfg c;"; mkdir -p "$PDC"; cp "$AVF/working.json" "$PDC/agents.json"
PDKC=$(pd_key "$PDC")
PD3=$(pd_tm new-window -d -P -F '#{pane_id}' -c "$PD" 'exec -a claude bash')
pd_tm set -gu @cockpit_poll_err
pd_hook "$PD3" CLAUDE_CONFIG_DIR="$PDC"
av_wait 'pd_live "@cockpit_poll_pid_$PDKC"'
PDNOW="$(pd_opt "@cockpit_poll_dir_$PDKC")|$(pd_yn pd_live "@cockpit_poll_pid_$PDKC")"
is "#1908: a dir that ends in ; is recorded whole beside its slot, and its poller holds the slot" \
   "$PDC|yes|" "$PDNOW|$(pd_opt @cockpit_poll_err)"
# #1978: the dir poller that holds a key takes back that key's message as it leaves, since the dir
# it refused may take the slot now, and leaves any other message: here another key's. With no pane
# of its dir it leaves after three ticks.
pd_leave() {                  # pd_leave <message>: a key 7 poller on $PD/first runs and leaves
    pd_tm set -g @cockpit_poll_dir_7 "$PD/first" \; set -g @cockpit_poll_err "$1"
    env -u TMUX_PANE TMUX="$PDT" PATH="$PD/bin:$AVBIN:$PATH" COCKPIT_POLL_KEY=7 \
        CLAUDE_CONFIG_DIR="$PD/first" timeout 20 "$COCKPIT_TUI_BIN" poll \
        </dev/null >/dev/null 2>&1
}
pd_leave "config dirs share a poller key: 7"
PDNOW="$(pd_opt @cockpit_poll_pid_7)|$(pd_opt @cockpit_poll_err)"
pd_leave "config dirs share a poller key: 8"
is "#1978: a dir poller that leaves takes back its own key's message, and no other" \
   "||config dirs share a poller key: 8" "$PDNOW|$(pd_opt @cockpit_poll_err)"
pd_tm set -gu @cockpit_poll_err
unset -f pd_leave
pd_tm kill-server
pd_polls() { polls_on "$PDS" /proc/[0-9]*; }   # live poller processes on this block's server
av_wait '[ "$(pd_polls)" = 0 ]'
is "the pollers leave with their server" "0" "$(pd_polls)"
end_block "$PD"
# A cut option name in the agent view's relay (#1450, #2112): the hook's one call carries -q on
# each set of the view part, so a cut name drops that set alone, and the next relay writes the dir
# and the flag again, as the view part writes them every time. The clock (#736) is armed at each
# call J of that one tmux call, from a shim that knows its argv. The relay is agent_needs_input,
# whose one call holds the view part, needs-input's guard, the formats and the sums, so the walk
# cuts the whole relayed needs-input call, about 1200 points, each run twice. No poller starts
# (COCKPIT_NO_AUTOSTART).
KCS="cockpit-pdcut-$$"; SOCKS="$SOCKS $KCS"; KCD=$(mktmpd); mkdir -p "$KCD/bin" "$KCD/w"
kc_tm() { "$TMUX_REAL" -L "$KCS" "$@"; }
cut_server "$KCD" "$KCS" -d -s t -x 80 -y 24 -c "$KCD/w" 'exec -a claude sleep 300'; kcr=$?
if [ "$kcr" = 2 ]; then skip_ "the agent view's relay under a format cut ($CUT_WHY)"
elif [ "$kcr" != 0 ]; then
    bad "the relay's cut server runs the clock" "cutclock.so in a live server" "$CUT_WHY"
else
KCP=$(kc_tm display -p -t t: '#{pane_id}')
kc_tm set -g @cockpit_agents_glob '|claude|'
{ printf '#!/bin/sh\ncase "$*" in *%s*) ;; *) exec %s "$@" ;; esac\n' \
      "$(tq '@cockpit_cfg_any 1')" "$(tq "$TMUX_REAL")"
  printf '[ -e %s ] || exec %s "$@"\n' "$(tq "$KCD/cutj")" "$(tq "$TMUX_REAL")"
  printf 'j=$(cat %s); rm -f %s\n' "$(tq "$KCD/cutj")" "$(tq "$KCD/cutj")"
  printf ': > %s; %s "$j"\n' "$(tq "$KCD/log")" "$(tq "$KCD/cutarm")"
  printf '%s "$@"; rc=$?\n%s 0\nexit $rc\n' "$(tq "$TMUX_REAL")" "$(tq "$KCD/cutarm")"
} > "$KCD/bin/tmux"
chmod +x "$KCD/bin/tmux"
kc_hook() {                   # [J]: a relayed agent_needs_input, the hook's call armed at J
    [ -z "${1:-}" ] || printf '%s\n' "$1" > "$KCD/cutj"
    feed '{"notification_type":"agent_needs_input","message":"m"}' \
        env -u CLAUDE_CODE_SUBPROCESS_ENV_SCRUB COCKPIT_NO_AUTOSTART=1 \
            CLAUDE_CONFIG_DIR="$KCD/cfg" TMUX="$SOCKDIR/$KCS,0,0" TMUX_PANE="$KCP" \
            PATH="$KCD/bin:$PATH" "$DIR/scripts/agent-state" notify >/dev/null 2>&1
    rm -f "$KCD/cutj"
    kc_tm list-panes -a -F '#{pane_id}' >/dev/null        # reads the disarm
}
kc_reset() { kc_tm set -pu -t "$KCP" @cockpit_cfg \; set -gu @cockpit_cfg_any; }
kc_cfg() { kc_tm display -p -t "$KCP" '#{@cockpit_cfg}|#{@cockpit_cfg_any}'; }
kc_reset; kc_hook 1000000; KCN=$(wc -l < "$KCD/log" | tr -d ' ')
kcm=0 kc1="" kck=""
for j in $(seq 1 $((KCN + 1))); do
    kc_reset; kc_hook "$j"
    [ "$(kc_cfg)" = "$KCD/cfg|1" ] || kck="$kck J=$j"
    kc_hook
    g=$(kc_cfg); [ "$g" = "$KCD/cfg|1" ] || { kcm=$((kcm + 1)); [ -n "$kc1" ] || kc1="J=$j [$g]"; }
done
is "a relay cut at any call of its list leaves the dir and the flag after the next hook" \
    "0" "$kcm${kc1:+, first $kc1 of $KCN calls}"
case $kck in
    " J="*) ok "the clock cuts the relay's list: some J leaves one unset till the next hook" ;;
    *) bad "the clock cuts the relay's list: some J leaves one unset till the next hook" \
           "kept at one J or more" "kept at none of $KCN calls" ;;
esac
fi
kc_tm kill-server >/dev/null 2>&1
fi

pe_hook() {                   # pe_hook [env...]: a failed tool, so its own session goes to running
    feed '{"session_id":"s1","hook_event_name":"PostToolUseFailure","tool_name":"Read","error":"x","is_interrupt":false}'$'\n' \
        env -u CLAUDE_CONFIG_DIR "$@" TMUX="$SOCKDIR/$PES,0,0" TMUX_PANE="$PEP" \
        COCKPIT_NO_AUTOSTART=1 "$DIR/scripts/agent-state" error >/dev/null 2>&1
}
pe_cfg() { "$TMUX_REAL" -L "$PES" show-option -pqv -t "$PEP" @cockpit_cfg; }
pe_view() {                   # pe_view [env...]: the agent view's relayed agent_completed, which
    # writes the view part and starts no poller (#174, #2112)
    feed '{"session_id":"s1","notification_type":"agent_completed"}'$'\n' \
        env -u CLAUDE_CONFIG_DIR "$@" TMUX="$SOCKDIR/$PES,0,0" TMUX_PANE="$PEP" \
        COCKPIT_NO_AUTOSTART=1 "$DIR/scripts/agent-state" notify >/dev/null 2>&1
}
pe_err() { "$TMUX_REAL" -L "$PES" show-option -gqv @cockpit_poll_err; }
pe_unseen() { "$TMUX_REAL" -L "$PES" show-option -pqv -t "$PEP" @cockpit_cfg_unseen; }
pe_slot() {                   # pe_slot <cfg> <poll_err>: each empty is unset
    if [ -n "$1" ]; then "$TMUX_REAL" -L "$PES" set-option -p -t "$PEP" @cockpit_cfg "$1"
    else "$TMUX_REAL" -L "$PES" set-option -pu -t "$PEP" @cockpit_cfg; fi
    if [ -n "$2" ]; then "$TMUX_REAL" -L "$PES" set-option -g @cockpit_poll_err "$2"
    else "$TMUX_REAL" -L "$PES" set-option -gu @cockpit_poll_err; fi
}
pf_sweep() {
    : > "$PFLOG"
    env -u COCKPIT_NO_AUTOSTART -u TMUX_PANE TMUX="$SOCKDIR/$PFS,0,0" PATH="$PF/rec:$PATH" \
        "$DIR/scripts/agent-state" sweep </dev/null >/dev/null 2>&1
}
pf_relay() {                  # <board> [env...]: a relayed agent_completed through that board's hook
    local b=$1; shift
    feed "$PFREL"$'\n' env -u COCKPIT_NO_AUTOSTART -u CLAUDE_CONFIG_DIR TMUX="$SOCKDIR/$PFS,0,0" \
        TMUX_PANE="$PFP" "$@" "$b" hook --abi "$PFABI" notify >/dev/null
}
pf_fail() {                   # <glob> <cockpit-tui args...>: <run-shells>|<what stderr says>
    local g=$1; shift
    : > "$PFLOG"
    env -u COCKPIT_NO_AUTOSTART TMUX="$SOCKDIR/$PFS,0,0" TMUX_PANE="$PFP" PF_FAIL="$g" \
        PATH="$PF/fail:$PATH" "$COCKPIT_TUI_BIN" "$@" </dev/null >/dev/null 2>"$PF/fail.err"
    printf '%s|%s' "$(grep -c 'run-shell' "$PFLOG")" "$(sed -n \
        's/^\(cockpit-tui poll: [^:]*\):.*/\1/p' "$PF/fail.err" | paste -sd'/')"
}
pf99() { "$TMUX_REAL" -L "$PFS" show-option -gqv @cockpit_poll_pid_99; }
pf_cut() {                    # <cuts>: <run-shells>|<what stderr says>|<run-shells naming PFCD>
    : > "$PFLOG"; rm -f "$PF/cutn"
    env -u COCKPIT_NO_AUTOSTART TMUX="$SOCKDIR/$PFS,0,0" TMUX_PANE="$PFP" PF_CUTS="$1" \
        PATH="$PF/cut:$PATH" "$COCKPIT_TUI_BIN" state sweep </dev/null >/dev/null 2>"$PF/cut.err"
    printf '%s|%s|%s' "$(grep -c 'run-shell' "$PFLOG")" "$(sed -n \
        's/^\(cockpit-tui poll: [^:]*\):.*/\1/p' "$PF/cut.err" | paste -sd'/')" \
        "$(grep 'run-shell' "$PFLOG" | grep -cF "$PFCD")"
}
pf_said() {                   # <glob> <option> [env...]: <poller starts>|<client lines>|<state>|<exit>
    local rc g=$1 o=$2
    shift 2
    "$TMUX_REAL" -L "$PFS" set-option -pu -t "$PFP" @panestate
    : > "$PFLOG"; rm -f "$PF/pass"
    feed '{"session_id":"s1","notification_type":"agent_needs_input","message":"m"}'$'\n' \
        env -u COCKPIT_NO_AUTOSTART -u CLAUDE_CONFIG_DIR "$@" TMUX="$SOCKDIR/$PFS,0,0" TMUX_PANE="$PFP" \
        PF_FAIL="$g" PATH="$PF/fail:$PATH" "$DIR/scripts/agent-state" notify >/dev/null 2>&1
    rc=$?
    printf '%s|%s|%s|%s' "$(grep -c '^-u run-shell -b ' "$PFLOG")" "$(grep -cF \
        "tmux-cockpit: cockpit-tui hook notify exited 1: cockpit-tui: hook: the agent view's poller: cannot read $o" \
        "$PFLOG")" "$("$TMUX_REAL" -L "$PFS" show-option -pqv -t "$PFP" @panestate)" "$rc"
}
pf_rs() {                     # <tmux dir> <config dir> [env...]: <said>|<state>|<dir option>|<slot>
    local t=$1 d=$2 k
    shift 2
    k=$(printf '%s' "$d" | cksum | cut -d' ' -f1)
    "$TMUX_REAL" -L "$PFS" set-option -pu -t "$PFP" @panestate
    : > "$PFLOG"
    feed '{"session_id":"s1","notification_type":"agent_needs_input","message":"m"}'$'\n' \
        env -u COCKPIT_NO_AUTOSTART "$@" CLAUDE_CONFIG_DIR="$d" TMUX="$SOCKDIR/$PFS,0,0" TMUX_PANE="$PFP" \
        PF_FAIL='*run-shell -b *' PATH="$t:$PATH" "$DIR/scripts/agent-state" notify >/dev/null 2>&1
    printf '%s|%s|%s|%s' "$(grep -cF "$PFRS" "$PFLOG")" \
        "$("$TMUX_REAL" -L "$PFS" show-option -pqv -t "$PFP" @panestate)" \
        "$("$TMUX_REAL" -L "$PFS" show-option -gqv "@cockpit_poll_dir_$k")" \
        "$("$TMUX_REAL" -L "$PFS" show-option -gqv "@cockpit_poll_pid_$k")"
}
ep_tm() { "$TMUX_REAL" -L "$EPS" "$@"; }
ep_hook() {
    (
        unset CLAUDE_CONFIG_DIR COCKPIT_NO_AUTOSTART
        export TMUX="$SOCKDIR/$EPS,0,0" TMUX_PANE="$EPN"
        [ -z "${1:-}" ] || export CLAUDE_CONFIG_DIR="$1"
        feed '{"notification_type":"agent_needs_input","message":"m"}' exec "$EPP/scripts/agent-state" notify
    ) >/dev/null 2>&1
}
ep_poller() {
    local p l s ep_f cfg='<unset>' key='<unset>'
    p=$(ep_tm show-option -gqv "$1")
    [ -n "$p" ] && [ "$(cat "/proc/$p/comm" 2>/dev/null)" = cockpit-poll ] || return 1
    while IFS= read -r -d '' l; do
        case $l in
            CLAUDE_CONFIG_DIR=*) cfg=${l#*=} ;;
            COCKPIT_POLL_KEY=*) key=${l#*=} ;;
        esac
    done < "/proc/$p/environ"
    read -r s < "/proc/$p/stat"; s=${s##*) }; read -ra ep_f <<<"$s"
    [ "${ep_f[1]}" = "$EPSP" ] && ep_f[1]=server
    printf '%s|%s|%s' "$cfg" "$key" "${ep_f[1]}"
}
rd_tm() { "$TMUX_REAL" -L "$RDS" "$@"; }
rd_live() {                   # a live poller holds the default dir's slot
    local p; p=$(rd_tm show-option -gqv @cockpit_poll_pid)
    [ -n "$p" ] && [ "$(cat "/proc/$p/comm" 2>/dev/null)" = cockpit-poll ]
}
rd_polls() { polls_on "$RDS" /proc/[0-9]*; }   # live poller processes on this block's server
cr() {
    local o r
    o=$(CR_T="${TMPDIR:-/tmp}" CR_X="${TMUX_TMPDIR:-/tmp}" \
        "$DIR/tests/clean-run.sh" sh -c "$CRG$1" 2>&1)
    r=$?; printf '%s rc=%s' "$o" "$r"
}
trf() {   # <PATH> <args...>: what the script printed, its status, and the calls recorded
    local p=$1 o r; shift
    o=$(PATH=$p "$DIR/tests/tui-refusers.sh" "$@" 2>&1); r=$?
    printf '%s rc=%s calls=%s' "$o" "$r" "$(cat "$TRF"/*/*.calls "$TRF"/*.calls 2>/dev/null | wc -l)"
}
ir_gone() { kill -0 -- "-$1" 2>/dev/null || echo gone; }   # <group>: gone when it is empty
ir_state() {                  # <pid> -> its state letter, read without reaping it, or nothing
    local s=""                # the field after the LAST ')': the name before it may hold one
    read -r s 2>/dev/null < "/proc/$1/stat"
    s=${s##*') '}; printf '%s' "${s%% *}"
}
ir_over() {                   # <pid> -> "over" once it has exited: Z, or reaped and gone
    local s; s=$(ir_state "$1"); [ -n "$s" ] && [ "$s" != Z ] || echo over
}
ir_run() {                    # <TMPDIR for the nested run> <label for the rows> [spaced]
    local irt=$1 l=$2 irp irs irl irc
    # The caller's runtime dir, as the suite itself had it: the block's short-socket fallback.
    ( cd "$DIR" && TMPDIR="$irt" XDG_RUNTIME_DIR="$SUITE_XRD" COCKPIT_TEST_RV_HOLD="$irt/held" \
        exec setsid tests/only.sh '^revdiff: the doctor grades it' ) </dev/null >"$irt/log" 2>&1 &
    irp=$!
    # Held, or the run is over (it never reached the hold): whichever comes first.
    POLLS=600 until_out '?*' \
        sh -c "[ -s '$irt/held' ] && echo held || kill -0 $irp || echo gone"
    irs=$(cat "$irt/held" 2>/dev/null)
    irl=0; [ -z "$irs" ] || irl=$(grep -cF " $irs" /proc/net/unix)
    if [ -z "$irs" ]; then
        wait "$irp" 2>/dev/null
        # skip_ prints a colour code between SKIP and the reason.
        if grep -q "SKIP.* the revdiff on the server's PATH" "$irt/log"; then
            skip_ "revdiff interrupt, $l (its server row skipped: it never held)"
        else
            bad "$l: the revdiff block, run on its own, held with its server up" "held" \
                "$(tail -3 "$irt/log" | tr '\n' ' ')"
        fi
        return
    fi
    is "$l: the held run's server listens on the socket it named" "1" "$irl"
    # [spaced]: the pin is the space in the socket path. A TMPDIR longer than about 26 bytes
    # on Linux with a 7-digit pid (the fallback starts later with a 5-digit pid) makes the
    # nested socket too long, and the block falls back to the runtime dir, which has no
    # space: the run still passes, but tests no quoting. Say so (#827).
    if [ "${3:-}" = spaced ]; then
        case $irs in
            *" "*) ok "$l: the held socket path keeps the TMPDIR's spaces" ;;
            *) skip_ "$l: the socket fell back to the runtime dir, so no space is tested" ;;
        esac
    fi
    # Only the group this block started, only while it is held, and only when its leader is
    # still that run.
    irc=""; read -r irc 2>/dev/null < "/proc/$irp/comm"
    case "$irc" in only.sh|bash) kill -TERM -- "-$irp" 2>/dev/null ;; esac
    # only.sh traps TERM and runs its trap once the script it runs is done (#1171), so it exits
    # only after that script's EXIT trap's cleanup. Its state is polled, not waited on: a bare
    # wait has no bound. bash reaps its own child when it exits, keeping the status for `wait`,
    # so the stat file is gone (a probe of `setsid sleep 0 &` read R, then no stat file, before
    # its wait returned 0); a parent that is not bash leaves a zombie, Z. Either is over. Once
    # reaped the pid can be reused: another process's state there gives a bounded red, never a
    # signal. With neither inside the polls the row is red and nothing waits; a group still
    # alive here is left running: nothing in this run or par.sh ends it (#814, #1171, #1201).
    if ! until_out over ir_over "$irp"; then
        bad "$l: the interrupted run's only.sh was over inside the wait" "Z or gone" \
            "$(ir_state "$irp")"
        return
    fi
    wait "$irp" 2>/dev/null
    until_out 0 grep -cF " $irs" /proc/net/unix
    # And for the run itself to be over: that socket closes early in its cleanup, and its own
    # server and socket go last. They are in the socket folder this run shares with it, where
    # this run's tail looks for what was left (#1098): the group is empty once the trap is done.
    until_out gone ir_gone "$irp" ||
        bad "$l: the interrupted run was over inside the wait" "its process group empty" \
            "still running"
    is "$l: after TERM no server listens on the revdiff block's socket" "0" \
       "$(grep -cF " $irs" /proc/net/unix)"
}
gs() { "$TMUX_REAL" -L "$GS" "$@"; }
gs_typed() {                  # <server fn> <typed> <shown>: a repo window running it in GS_P
    local p r s=""; GS_P=""
    case $1 in gs) s=$GS ;; gg) s=$GG ;; esac
    p=$("$1" new-window -d -P -F '#{pane_id}' -t t: -c "$GSD/r" "$GS_SH")
    # the prompt's own bash: the -c shell that runs GS_SH reads bash before it (#1079)
    pane_runs "$s" "$p" bash bash --norc --noprofile
    rm -f "$GSD/cv"
    "$1" send-keys -t "$p" \
        "{ command -v $(printf %q "$2"); echo .; } > $(printf %q "$GSD/cv")" Enter
    until_file "$GSD/cv" '*.'
    r=$(head -1 "$GSD/cv"); case $r in /*) ;; ?*) r="$GSD/r/${r#./}" ;; esac
    case $r in
        "$GSD"/*) ;;
        *) bad "$2 resolves to the fixture's copy before it is typed" "$GSD/..." "${r:-nothing}"
           return ;;
    esac
    "$1" send-keys -t "$p" "$(printf %q "$2") --norc --noprofile -c 'read x'" Enter
    until_out "$3" "$1" display -p -t "$p" '#{pane_current_command}'
    GS_P=$p
}
gs_each() {                   # <format> -> its value on ./claude ./codex <abs> <plain>
    local p
    for p in "$GS_RC" "$GS_RX" "$GS_AB" "$GS_PL"; do
        printf '%s ' "$(gs display -p -t "$p" "$1")"
    done
}
gs_clauses() {                # <file> -> each agent-glob clause's value on the four panes
    local c
    [ -f "$DIR/$1" ] || { printf 'no file %s' "$1"; return; }
    while IFS= read -r c; do gs_each "#{?$c,1,0}"; done < <(grep -oE "$GS_RE" "$DIR/$1")
}
gs_agree() {                  # <pane> -> agree | board=<agent> shell=<is_agent>
    local b a
    b=$(TMUX="$GSK,0,0" "$COCKPIT_TUI_BIN" panes id,agent </dev/null 2>/dev/null |
        awk -F "$(printf '\037')" -v p="$1" '$1 == p { print $2 }')
    a=$(gs display -p -t "$1" '#{E:@cockpit_is_agent}')
    if [ -n "$b" ] && [ "$b" = "$a" ]; then printf agree; else printf 'board=%s shell=%s' "$b" "$a"; fi
}
gs_empty() {
    local f c
    for f in tui/src/data.rs scripts/lib/statusbar.conf \
             scripts/lib/review-deliver.sh \
             scripts/cockpit-agents examples/full.tmux.conf \
             tui/src/data/sessions.rs; do
        while IFS= read -r c; do
            gs display -p -t "$GS_RC" "#{?${c//pane_current_command/@gs_empty},1,0}"
        done < <(grep -oE "$GS_RE" "$DIR/$f" 2>/dev/null)
    done | sort | uniq -c | awk '{printf "%s:%s ", $2, $1}'
}
echo "== the bounded reads end by their bounds, and with no timeout on PATH run nothing and say so (#746, #2154) =="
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
IFS=: read -ra nt_path <<< "$PATH"
for nt_d in "${nt_path[@]}"; do
    [ -d "$nt_d" ] && find "$nt_d" -maxdepth 1 \( -type f -o -type l \) ! -name timeout -print0
done | xargs -0 ln -s -t "$NT/bin" 2>/dev/null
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
# The words each site builds its line from, read from the lib.
nt_bm=$(. "$DIR/scripts/lib/bound.sh"; printf '%s' "${BOUND_MISS-}")
nt_bf=$(. "$DIR/scripts/lib/bound.sh"; printf '%s' "${BOUND_FIX-}")
nt_line="$nt_bm, so cockpit-tui at $NT/fake/tui was not asked --version: $nt_bf"
for nt_l in n1.blog n3.blog npoll.tlog npoll.clog; do : > "$NT/$nt_l"; done
nt_w="" nt_r=""
# never: a fifo no site opens, as a site that fails before reading its stdin leaves (#930).
mkfifo "$NT/never"; (printf '{"x":1'; exec sleep 20) > "$NT/never" & nt_w="$nt_w $!"
nt_run() {                    # <name> <cap> <cmd...>: its exit status in $NT/<name>.rc
    local n=$1 c=$2; shift 2
    ( timeout "$c" "$@" >/dev/null 2>&1; echo $? > "$NT/$n.rc" ) & nt_r="$nt_r $!"
}
nt_run workdir 8 env PATH="$PATH" COCKPIT_TUI_BIN="$NT/fake/tui" \
    bash -c '. "$1/scripts/lib/workdir.sh"; workdir_ask %0' _ "$DIR"
nt_run poll 11 env -u CLAUDE_CONFIG_DIR PATH="$NT/fake:$PATH" TMUX="$NTK,0,0" \
    "$COCKPIT_TUI_BIN" poll --once
nt_run nworkdir 8 env PATH="$NT/bin" NT_BLOG="$NT/n3.blog" COCKPIT_TUI_BIN="$NT/fake/tui" \
    bash -c '. "$1/scripts/lib/workdir.sh"; workdir_ask %0 > "$2"; echo "rc=$?" >> "$2"
        tui_refusal "$TUI_RC"; echo "$REPLY" >> "$2"' _ "$DIR" "$NT/n3.out"
nt_run npoll 11 env -u CLAUDE_CONFIG_DIR PATH="$NT/w:$NT/fake:$NT/bin" NT_TMUX="$TMUX_REAL" \
    NT_TLOG="$NT/npoll.tlog" NT_CLOG="$NT/npoll.clog" TMUX="$NTK,0,0" \
    "$COCKPIT_TUI_BIN" poll --once
# shellcheck disable=SC2086  # a list of pids
wait $nt_r
is "a PATH with no timeout (the rows on it test nothing otherwise)" "" \
   "$(PATH="$NT/bin" command -v timeout)"
# #2640: a workdir cut off by its bound is no answer: status 4, not "nothing" with status 0.
is "workdir_ask ends by its 3 s bound, with timeout: status 4 (#2640)" "4" "$(cat "$NT/workdir.rc")"
is "the poller's claude agents read ends by its 5 s bound, with timeout" "0" "$(cat "$NT/poll.rc")"
is "tui_check with no timeout on PATH gives 4, prints nothing and asks the board nothing" \
   "rc=4|0" "$(timeout 8 env PATH="$NT/bin" NT_BLOG="$NT/n1.blog" COCKPIT_TUI_BIN="$NT/fake/tui" \
       bash -c '. "$1/scripts/lib/tui.sh" && tui_check; echo "rc=$?"' _ "$DIR" | paste -sd' ')|$(
       wc -l < "$NT/n1.blog")"
is "tui_refusal 4 says there is no timeout and the board was not asked, and its fix is coreutils" \
   "$nt_line|$nt_bf" "$(COCKPIT_TUI_BIN="$NT/fake/tui" bash -c \
       '. "$1/scripts/lib/tui.sh" && tui_refusal 4 && printf "%s|%s" "$REPLY" "${TUI_HOW-}"' \
       _ "$DIR")"
is "workdir_ask with no timeout on PATH gives 3 and nothing, and tui_refusal 4's line" \
   "rc=3|$nt_line|0" "$(paste -sd'|' "$NT/n3.out")|$(wc -l < "$NT/n3.blog")"
is "#2255: the poller with no timeout on PATH still reads claude, ends it at 5 s and says so" \
   "0|1|1" "$(cat "$NT/npoll.rc")|$(
       grep -cxF -- '-u set-option -g @cockpit_poll_err claude agents failed' "$NT/npoll.tlog")|$(
       wc -l < "$NT/npoll.clog")"
is "tui-fetch with no timeout on PATH says tui_refusal 4's line, exits 1 and fetches nothing" \
   "1|tui-fetch: $nt_line" \
   "$(nt_o=$(timeout 8 env PATH="$NT/bin" TMUX="$NTK,0,0" COCKPIT_TUI_BIN="$NT/fake/tui" \
        COCKPIT_TUI_OFFLINE=1 "$DIR/scripts/tui-fetch" 2>&1); printf '%s|%s' "$?" "$nt_o")"
# On the suite's PATH timeout passes on the board's own 125, and bound gives it back as 1: the
# board is one that will not run, and the box is not taken for one with no timeout.
is "a board whose --version exits 125 under timeout will not run, and is no missing timeout" \
   "rc=1|no cockpit-tui runs at $NT/fake/x125" \
   "$(COCKPIT_TUI_BIN="$NT/fake/x125" timeout 8 bash -c '. "$1/scripts/lib/tui.sh" && tui_check
       r=$?; tui_refusal "$r"; printf "rc=%s|%s" "$r" "$TUI_WHY"' _ "$DIR")"
# The writers. One whose fifo no site opened is still blocked in open(), named bash, on this
# shell's stdout (#930), so not by name: each that is still this shell's own child, its parent
# read back, is ended. The ppid is read from /proc, after the last ")" as a comm may hold
# spaces. A parent it cannot read back signals nothing.
nt_ppid() {                   # <pid> -> its parent's pid, or nothing
    local s=""
    if [ -r "/proc/$1/stat" ]; then
        read -r s 2>/dev/null < "/proc/$1/stat"; s=${s##*) }; s=${s#* }; s=${s%% *}
    fi
    printf '%s' "$s"
}
nt_reap() {                   # <pid>...: end those that are this shell's children; no wait
    local p
    for p; do [ "$(nt_ppid "$p")" != "$BASHPID" ] || kill "$p" 2>/dev/null; done
}
# shellcheck disable=SC2086  # a list of pids
nt_reap $nt_w
# Polled, never waited on: a writer the reap missed reds the row instead of holding the run.
# shellcheck disable=SC2086  # a list of pids
until_out '' sh -c 'for p; do kill -0 "$p" 2>/dev/null && echo "$p"; done' _ $nt_w
is "no fifo writer outlives the block, the one no site opened included" "" \
   "$(for nt_p in $nt_w; do kill -0 "$nt_p" 2>/dev/null && echo "$nt_p"; done)"
# Whatever the reap did: let a writer still blocked in open() through, so it ends; then reap.
: 2>/dev/null <> "$NT/never"
# shellcheck disable=SC2086  # a list of pids
wait $nt_w 2>/dev/null
# A pid in the list that is not this shell's child, as a recycled one would be, is left alone:
# a sleep whose parent is a subshell, which records how it ended (143 if it was signalled).
( sleep 2 & echo "$!" > "$NT/foreign"; wait "$!"; echo "$?" > "$NT/foreign.rc" ) \
    >/dev/null 2>&1 &
nt_s=$!
until_file "$NT/foreign" '?*'
nt_reap "$(cat "$NT/foreign")"
wait "$nt_s"
is "a listed pid whose parent is not this shell is not signalled" "0" \
   "$(cat "$NT/foreign.rc" 2>/dev/null)"
"$TMUX_REAL" -L "$NTS" kill-server >/dev/null 2>&1
unset -f nt_run nt_ppid nt_reap
unset NT NTS NTP NTK nt_w nt_r nt_f nt_d nt_p nt_path nt_n nt_s nt_l nt_bm nt_bf nt_line
fi

rn_run() {                    # <server> <kind> <id> <name>: stages <name> on <server>, then runs
    local sp=""               # tmux-rename there as bash 4 does. Sets RN_RC and RN_ERR, its stderr.
    "$TMUX_REAL" -L "$1" set -g @cockpit_rename_to "$4" >/dev/null 2>&1
    sock_path "$1" sp
    RN_ERR=$(cd "$RND" && env TMUX="$sp,0,0" LOCPATH="$RNLOC" LC_ALL=en_US.UTF-8 \
        bash +O globasciiranges "$DIR/scripts/tmux-rename" "$2" "$3" 2>&1 >/dev/null)
    RN_RC=$?
}
pk_mk() {                     # <checkout>
    mkdir -p "$PK/$1/tests"
    cp "$DIR/tests/par.sh" "$PK/$1/tests/par.sh"
    { printf 'set -u\npass=0; fail=0; skipped=0\nflop_left() { :; }\nfeed_left() { :; }\n'
      awk '/^ok\(\) /, /^is\(\) / { print } /^skip_\(\) / { print }' "$DIR/tests/run.sh"
      awk -v q="$Q" 'NR == 1 || /^--$/ { n++; printf "\necho %s== pk%d ==%s\n", q, n, q }
                     !/^--$/'
    } > "$PK/$1/tests/run.sh"
}
pk_run() {                    # <checkout> [TMPDIR] -> par.sh's status; its streams in out, err
    ( cd "$PK/$1" && exec env -u PAR_BLOCKS TMPDIR="${2:-$PK/t}" J=2 tests/par.sh ) \
        </dev/null >"$PK/out" 2>"$PK/err"
    echo "$?"
}
pk_rec() {                    # <shard id>
    awk -F'\t' -v s="shard=$1" '$1 == "par.sh: stray line" && $2 == s {
        l = $3; b = $4; t = $5; sub(/^line=/, "", l); sub(/^block=/, "", b)
        sub(/^text=/, "", t); sub(/^.*: line [0-9]+: /, "", t); printf "%s|%s|%s;", l, b, t }' \
        < "$PK/err"
}
pr_cmd() { "$TMUX_REAL" -L "$PZS" display-message -p -t "$1" '#{pane_current_command}'; }
pr_try() {                    # <polls> <pane> <comm> <argv...> -> <status>|<comm>|<argv> read
    ( sock_bad() { :; }; POLLS=$1 pane_runs "$PZS" "${@:2}"; printf '%s|%s|%s' "$?" \
        "$PR_COMM" "$PR_ARGV" )
}
sp_try() {                    # <polls> <pane> <pattern> -> the status shell_prompt returned
    ( sock_bad() { :; }; POLLS=$1 shell_prompt "$SPS" "${@:2}"; printf '%s' "$?" )
}
na_srv() {                    # na_srv <tag>: a fresh server of av_srv's, with no poller yet
    av_srv "$1"
    av_tm set-environment -g AV_RC 1 \; set-option -g @cockpit_bg_poll 1
}
na_hook() {                   # na_hook <type> [env args...]: a relayed notification, as a hook
    : > "$AVLOG"
    feed "$(printf '{"notification_type":"%s","message":"m1"}' "$1")" \
        env -u CLAUDE_CONFIG_DIR "${@:2}" TMUX="$AVT" TMUX_PANE="$AVP" PATH="$AVREC:$PATH" \
            "$DIR/scripts/agent-state" notify >/dev/null 2>&1
}
na_runs() { grep -c '^-u run-shell -b ' "$AVLOG"; }
na_end() {                    # the server goes, and any poller it ran with it; counts those left
    av_tm kill-server >/dev/null 2>&1
    av_wait '[ "$(polls_on "$AV" /proc/[0-9]*)" = 0 ]'
    NA_LEFT=$((NA_LEFT + $(polls_on "$AV" /proc/[0-9]*)))
}
mp_modal() {                  # mp_modal <socket> <dir> <pane dir> <cmd>
    local w
    w=$("$TMUX_REAL" -L "$1" new-window -d -t t: -c "$2" -P -F '#{pane_id}' 'exec sleep 300')
    "$TMUX_REAL" -L "$1" new-pane -O -t "$w" -c "$3" -P -F '#{pane_id}' "$4"
}
mp_tm() { "$TMUX_REAL" -L "$MPS" "$@"; }
mpf() { mp_tm display -p -t "$1" '#{pane_modal_flag}'; }
mpw() { mp_tm show-option -wqv -t "$1" @cockpit_win_state; }
mpx_rc() { timeout 20 "$TMUX_REAL" -L "$MPX" display-popup -c "$MPXC" -E "exit $1"; echo $?; }
mpx_n() { "$TMUX_REAL" -L "$MPX" list-panes -a -F '#{pane_id}' | grep -c .; }
mpx_listed() { TMUX="$SOCKDIR/$MPX,0,0" "$COCKPIT_TUI_BIN" panes id | grep -c .; }
mpx_open() {                  # mpx_open <command>: a popup on the client, nothing waits on it
    "$TMUX_REAL" -L "$MPX" run-shell -b \
        "$(printf %q "$TMUX_REAL") -L $MPX display-popup -c $MPXC -E $(printf %q "$1")" \
        >/dev/null 2>&1
}
mpx_close() { "$TMUX_REAL" -L "$MPX" display-popup -C -c "$MPXC" >/dev/null 2>&1; }
mpo_run() {                   # mpo_run <click line> [args...]: the commands of the popups it opened
    : > "$MPO/log"
    env -u TMUX -u TMUX_PANE PATH="$MPO/bin:$PATH" TMUX_LOG="$MPO/log" CLICK_DIR="$MPO/w" \
        CLICK_LINE="$1" COCKPIT_TUI_BIN="$OPTUI" \
        bash "$DIR/scripts/tmux-open-path" "${@:2}" c1 %1 </dev/null >/dev/null 2>&1
    cat "$MPO/log"
}
mpf_is() {                    # mpf_is <row> <want> <pane>: a pane with no id is no answer
    is "$1" "$2" "$([ -n "$3" ] || { echo "no pane id"; exit; }
        TMUX="$SOCKDIR/$MPF,0,0" "$COCKPIT_TUI_BIN" panes id | grep -cxF -- "$3")"
}
ce() {                        # <line>...: one cockpit-event run on these lines; prints its rc
    feed "$(printf '%s\n' "$@")"$'\n' env TMUX="$SOCKDIR/$CE,0,0" "$DIR/scripts/cockpit-event" >/dev/null 2>&1
    printf '%s' "$?"
}
cel() {                       # <kind> [,"key":value...]: a valid line for the pane
    printf '{"schema_version":2,"agent":"agentx","kind":"%s","pane":"%s","session":"3f2a9c0d1e4b5a678c9d0e1f2a3b4c5d","at":"2026-11-19T09:31:05Z"%s}' \
        "$1" "$CEP" "${2:-}"
}
ceo() { "$TMUX_REAL" -L "$CE" show-option -pqv -t "$CEP" "$1"; }
cev() { ceo @panestate; }
ceset() {                     # <state>: the pane's state, every mark cleared
    local o
    for o in @panestate @panestate_msg @panestate_since @cockpit_review @cockpit_review_queued \
             @cockpit_subs; do
        "$TMUX_REAL" -L "$CE" set-option -pu -t "$CEP" "$o" >/dev/null 2>&1
    done
    [ -z "$1" ] || "$TMUX_REAL" -L "$CE" set-option -p -t "$CEP" @panestate "$1" >/dev/null 2>&1
}
cemark() { "$TMUX_REAL" -L "$CE" set-option -p -t "$CEP" "$1" "$2" >/dev/null 2>&1; }
cefg() {                      # <request> <state before> <state after> <line>: one request's row
    ceset "$2"; "$TMUX_REAL" -L "$CE" set-option -pu -t "$CEP" @cockpit_fg >/dev/null 2>&1
    [ "$1" != input-ended ] || cemark @panestate_ask /Bash
    ce "$4" >/dev/null
    is "#2112: the $1 request writes ${3:-no state} and no fg mark" "$3|" "$(cev)|$(ceo @cockpit_fg)"
}
ieo() { "$TMUX_REAL" -L "$IE" show-option -pqv -t "$IEP" "$1"; }
ieset() { "$TMUX_REAL" -L "$IE" set-option -p -t "$IEP" "$1" "$2" >/dev/null 2>&1; }
ieend() {                     # the mod's line at a main turn's answer
    feed "$(printf '{"schema_version":2,"agent":"agentx","kind":"input.ended","pane":"%s",%s}' \
        "$IEP" "$IESA")"$'\n' env TMUX="$SOCKDIR/$IE,0,0" "$DIR/scripts/cockpit-event" >/dev/null 2>&1
}
iehook() {                    # <request> <payload>: one settings hook of the pane, its payload on stdin
    feed "$2"$'\n' env TMUX="$SOCKDIR/$IE,0,0" TMUX_PANE="$IEP" "$DIR/scripts/agent-state" "$1" \
        >/dev/null 2>&1
}
ieclear() {                   # a running pane with no ask and no mark
    local o
    for o in @panestate @panestate_msg @panestate_ask @panestate_since @cockpit_review \
             @cockpit_review_queued @cockpit_subs; do
        "$TMUX_REAL" -L "$IE" set-option -pu -t "$IEP" "$o" >/dev/null 2>&1
    done
    iehook session '{"session_id":"s1","hook_event_name":"UserPromptSubmit","prompt":"go"}'
}
ieask() {                     # <agent or empty>: a Bash ask from that agent, as Claude sends it
    local ag=''
    [ -n "$1" ] && ag="\"agent_id\":\"$1\","
    ieclear
    iehook needs-input "{\"session_id\":\"s1\",$ag\"hook_event_name\":\"PermissionRequest\",\
\"tool_name\":\"Bash\",\"tool_input\":{\"command\":\"git push\"}}"
}
iemain() { ieask ""; ieend; ieo @panestate; }    # the control: a main ask the line ends
fa() {                        # <word>...: one adapter run on these words, for the pane
    feed "$(printf '%s\n' "$@")"$'\n' env TMUX="$SOCKDIR/$FA,0,0" TMUX_PANE="$FAP" \
        "$DIR/tests/adapters/fake/adapter.sh" >/dev/null 2>&1
}
fao() { "$TMUX_REAL" -L "$FA" show-option -pqv -t "$FAP" "$1"; }
faset() {                     # <state>: the pane's state, every mark cleared
    local o
    for o in @panestate @panestate_msg @panestate_since @cockpit_review @cockpit_review_queued \
             @cockpit_subs; do
        "$TMUX_REAL" -L "$FA" set-option -pu -t "$FAP" "$o" >/dev/null 2>&1
    done
    [ -z "$1" ] || "$TMUX_REAL" -L "$FA" set-option -p -t "$FAP" @panestate "$1" >/dev/null 2>&1
}
facap() {                     # <pane> <word>...: the adapter's lines into $FAC/lines
    local p=$1; shift
    : > "$FAC/lines"
    feed "$(printf '%s\n' "$@")"$'\n' env TMUX_PANE="$p" "$DIR/tests/adapters/fake/adapter.sh" \
        "$FAC/cap" >/dev/null 2>&1
}
wr_run() {                    # <script> <args...>: one run from $WR, tui.args and title reset
    rm -f "$WR/tui.args" "$WR/title"
    ( cd "$WR" && env PATH="$WR/bin:$PATH" COCKPIT_TUI_BIN="$WR/bin/cockpit-tui" \
        TMUX="$WRSOCK,0,0" timeout 20 "$DIR/scripts/$1" "${@:2}" </dev/null >/dev/null 2>&1 )
}
wr_rec() { cat "$WR/$1" 2>/dev/null; }
wr_shown() {                  # <pane> <format>: tmux's expansion of it there, from $WR
    ( cd "$WR" && "$TMUX_REAL" -L "$WRS" display-message -p -t "$1" "$2" )
}
wr_ran() { [ -e "$WR/wr-canary" ] || [ -e "$WRA/wr-canary" ] && echo ran || echo none; }
wr_bt() { "$TMUX_REAL" -L "$WRS" show-option -pqv -t "$1" @cockpit_branch_title; }
ai_ts() {                     # <age s> -> that many seconds ago, as Claude Code stamps a row
    local n=$(( $(date +%s) - $1 ))
    local f=+%Y-%m-%dT%H:%M:%S.000Z
    date -u -d "@$n" "$f" 2>/dev/null || date -u -r "$n" "$f"
}
ai_tx() {                     # <age s> <tool> <input json>: the transcript, its call that old
    local t; t=$(ai_ts "$1")
    printf '{"type":"user","timestamp":"%s","cwd":"%s","message":{"content":"go"}}\n' \
        "$t" "$AIL" > "$AIT"
    printf '{"type":"assistant","timestamp":"%s","cwd":"%s","message":{"content":[%s]}}\n' \
        "$t" "$AIL" "{\"type\":\"tool_use\",\"id\":\"u1\",\"name\":\"$2\",\"input\":$3}" >> "$AIT"
}
ai_env() {                    # <cmd...> on the block's server, from $AI, its config dir scratch
    ( cd "$AI" && env PATH="$AI/bin:$PATH" HOME="$AI/home" CLAUDE_CONFIG_DIR="$AI/cfg" \
        TMUX="$AISOCK,0,0" timeout 20 "$@" </dev/null 2>/dev/null )
}
ai_src() { ai_env "$COCKPIT_TUI_BIN" workdir --source "$AIP"; }
rg_bin() {                    # <name> <body>: a stand-in test binary, its path printed
    printf '#!/bin/sh\n%s\n' "$2" > "$RG/debug/deps/$1-0123456789abcdef"
    chmod +x "$RG/debug/deps/$1-0123456789abcdef"; printf '%s' "$RG/debug/deps/$1-0123456789abcdef"
}
rg_run() {                    # <switch> <binary> [args...]: the runner's status, its output kept
    local sw=$1; shift
    rm -f "$RG"/own/*.started "$RG"/rig/*.started
    env -i PATH="$RG/own:/bin:/usr/bin" TMPDIR="$RG/tmp" COCKPIT_TEST_CLAUDE_GUARD="$sw" \
        "$DIR/tui/tests/claude-guard/runner" "$@" > "$RG/out" 2> "$RG/err"
    printf '%s' "$?"
}
rg_rec() { sed -n 's/^claude-guard: error: //p' "$RG/err" | sed -n "$1p"; }   # <n>: record n
rg_n() { sed -n 's/^claude-guard: error: //p' "$RG/err" | awk 'END { print NR }'; }
rg_started() {                # <own/gh>: how often that counter was started
    if [ -f "$RG/$1.started" ]; then awk 'END { print NR }' "$RG/$1.started"; else echo 0; fi; }
rg_msg() { local r; r=$(rg_rec "$1"); printf '%s' "${r%% binary=*}"; }   # <n>: its message
rg_field() { local r; r=$(rg_rec "$1"); printf '%s' "${r##* "$2"=}"; }   # <n> <key>, last
pg_run() {                    # <target>  -> the note the wrapper left once it exited
    local p i
    : > "$PGD/note"
    p=$("$TMUX_REAL" -L "$PG" new-window -d -P -F '#{pane_id}' -t t: -c "$PGD" \
        "$PGENV $(tq "$DIR/scripts/cockpit-panel") -p $1")
    for i in $(seq 1 "$POLLS"); do
        "$TMUX_REAL" -L "$PG" list-panes -a -F '#{pane_id}' | grep -qx "$p" || break
        sleep 0.1
    done
    cat "$PGD/note"
}
pg_pane() {                   # <cmd> <dir> -> a new pane's id and what it runs, once it does
    local p
    p=$("$TMUX_REAL" -L "$PG" new-window -d -P -F '#{pane_id}' -t t: -c "$2" "$1")
    until_out "?*" "$TMUX_REAL" -L "$PG" display -p -t "$p" '#{pane_current_command}' >/dev/null
    "$TMUX_REAL" -L "$PG" display -p -t "$p" '#{pane_current_command}' > "$PGD/cmd"
    printf '%s' "$p"
}