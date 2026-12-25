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
# How many servers listen on a socket under <dir>, from /proc/net/unix, which keeps a bound
# path after its file is gone. Read once none is left or the polls run out: kill-server
# returns before its server has closed the socket (#547, #573), so one read right after a
# nested run's cleanup could count a server on its way out (#1228). One that stays is
# counted. The caller checks that /proc/net/unix can be read.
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
# rc_keys <outer> <N> <key>...: keys typed on rc_host's client N, a press on it, which also makes
# it the most recent client
# rc_size <inner> <outer> <N> <WxH>: resizes rc_host's client N, then waits until <inner> reads
# that size for it. 1 when it never does.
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
# <file> <seconds> <comm...>: wait, at most <seconds>, until no pid listed in <file> (the first
# word of each line) is a live process whose comm is one of <comm...>: gone, a zombie, or a number
# another program now holds. Sends no signal. A stand-in started under a board or a --json read
# ends by that reader's own teardown (its group kill past a wait, PR_SET_PDEATHSIG at its death)
# or by its own end, and a kill after a comm check raced that teardown: kill found no such
# process and printed so into the block's output (#2456). Prints the pids still there,
# space-joined, and returns 1 then.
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
# The marker shows some load ran, not the latest: a reload that exits early leaves
# the last load's marker and keys, and a row reading them passes on stale state
# (#662). So a reload unbinds the marker first. Only this run of cockpit.tmux binds
# it again, and loaded_on after it, here and in the rows, proves this reload ran.
# The review-gate plugin keys its state files on the pane id AND the server's socket path
# (issue #88, tui/src/hook/review.rs's key). Spelled out here rather than read back from the script: a test
# that asks the code under test for its own answer agrees with any answer.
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
# bs_fetches_revdiff: bootstrap.sh fetches a prebuilt revdiff here, so its fetch_tool runs. That
# is Linux on x86_64 or arm64.

gt()    { "$GD/w/tmux" "$@" >/dev/null 2>&1; printf '%s ' "$?"; }
ms() {                        # <pane> <args...> -> "<rc>|<stderr>", stdout in $MS/o; MS_TMUX: TMUX
    local e rc
    e=$(cd "$MS" && env XDG_STATE_HOME="$MS/state" TMUX="${MS_TMUX:-$MSSOCK,0,0}" TMUX_PANE="$1" \
        timeout 20 "$DIR/scripts/cockpit-msg" "${@:2}" </dev/null 2>&1 >"$MS/o"); rc=$?
    printf '%s|%s' "$rc" "$e"
}
nt() { tmux set -p -t "$PANE" @panestate "$3" >/dev/null 2>&1
    feed "$(printf '{"message":"%s","notification_type":"%s"}' "$2" "$1")" stn; sv; }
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
"$TMUX_REAL" -L "$MO" -f /dev/null new-session -d -s o -x 120 -y 32 \
    "TERM=xterm-256color exec $TMUX_REAL -L $MI attach -t t" >/dev/null 2>&1
until_out '?*' "$TMUX_REAL" -L "$MI" list-clients -F '#{client_name}'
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
# A typed name that starts with - is a name, not a flag (rename-window --).
"$TMUX_REAL" -L "$MO" send-keys -t o C-b a
until_cap "$MO" o '*Rename window*'
"$TMUX_REAL" -L "$MO" send-keys -t o ,
until_cap "$MO" o '*(rename-window)*'
"$TMUX_REAL" -L "$MO" send-keys -t o C-u
"$TMUX_REAL" -L "$MO" send-keys -t o -l -- '-x name'
"$TMUX_REAL" -L "$MO" send-keys -t o Enter
until_out '-x name' "$TMUX_REAL" -L "$MI" display-message -p -t t: '#{window_name}' >/dev/null
is "Rename window takes a name that starts with -" "-x name" \
   "$("$TMUX_REAL" -L "$MI" display-message -p -t t: '#{window_name}')"
# #289: rename-window and rename-session expand formats in the new name, and a
# bare %% let a " close the string. Through the menu, each name lands exactly
# as typed and nothing in it runs.
"$TMUX_REAL" -L "$MI" set-environment -g MIMK "$MIDIR/pwned" >/dev/null 2>&1
MISID=$("$TMUX_REAL" -L "$MI" display-message -p -t t: '#{session_id}')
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
for mi_name in 'w"x; set -g @pwned Q;"' 'w#(touch $MIMK)' 'w#{session_name}' 'w#1 #[x]'; do
    mi_rename , rename-window '#{window_name}' "$mi_name"
done
for mi_name in 's"x; set -g @pwned Q;"' 's#(touch $MIMK)' 's#{session_name}' 's#1'; do
    mi_rename '$' rename-session '#{session_name}' "$mi_name"
done
# The renames' own run-shell finished before each name landed, so a payload
# job had its chance; this run-shell holds its client until that is sure.
"$TMUX_REAL" -L "$MI" run-shell "touch '$MIDIR/after'" >/dev/null 2>&1
until_out yes sh -c "[ -e '$MIDIR/after' ] && echo yes"
is "and no renamed name ran anything" "none " \
   "$([ -e "$MIDIR/pwned" ] && echo ran ||
       echo none) $("$TMUX_REAL" -L "$MI" show-option -gqv @pwned)"
is "and the staging option is cleared" "" \
    "$("$TMUX_REAL" -L "$MI" show-option -gqv @cockpit_rename_to)"
# A rejected id still consumes the staged name: nothing is left for a later call.
"$TMUX_REAL" -L "$MI" set -g @cockpit_rename_to stale >/dev/null 2>&1
"$TMUX_REAL" -L "$MI" run-shell \
    "$(printf %q "$DIR/scripts/tmux-rename") session 'x;y'" >/dev/null 2>&1
is "tmux-rename with a bad id clears the staged name too" "" \
    "$("$TMUX_REAL" -L "$MI" show-option -gqv @cockpit_rename_to)"
"$TMUX_REAL" -L "$MI" rename-session -t "$MISID" t >/dev/null 2>&1
# The runtime case above proves the mechanism on one row. The others that
# re-expand a format are guarded structurally: the menu must carry the doubled
# form, never the single one that a quote in a cwd or a name turned into a command.
menu=$(sed -n '/^rows=()/,/display-menu/p' "$DIR/cockpit.tmux")
for bad_sub in "-c '#{pane_current_path}'" "-I '#W'" "-I '#S'" "session #S?" "pane #P?" "window #I?"
do
    case "$menu" in
        *"$bad_sub"*) bad "menu re-expands a format singly: $bad_sub" "no single #{ here" \
                "present" ;; *) ok "menu does not re-expand singly: $bad_sub" ;;
    esac
done
for good_sub in "-c '##{pane_current_path}'" "-I '##W'" "-I '##S'" "session ##S?" "pane ##P?" \
    "window ##I?"; do
    case "$menu" in *"$good_sub"*) ok "menu doubles the format: $good_sub" ;;
        *) bad "menu doubles the format: $good_sub" "$good_sub present" "missing" ;;
    esac
done
"$TMUX_REAL" -L "$MO" kill-server >/dev/null 2>&1; "$TMUX_REAL" -L "$MI" kill-server >/dev/null 2>&1
fi

echo "== agent-state: a Stop with background subagents in flight is not done (#310) =="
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
is "the block runs away from the owner's home and ~/.claude" ok "$bg_iso"
if [ "$bg_iso" != ok ]; then skip_ "background subagents: the rest, not isolated"; else
# The pane works in a folder with no repo, so a Stop's tmux-review --delta says 1 and the
# review-gate plugin sets no ◆ (#2112).
"$TMUX_REAL" -L "$BG" -f /dev/null new-session -d -s t -x 80 -y 24 -c "$(mktmpd)" \
    'exec -a claude sleep 300' >/dev/null 2>&1
"$TMUX_REAL" -L "$BG" set -g @cockpit_agents_glob '|claude|' >/dev/null 2>&1
BGP=$("$TMUX_REAL" -L "$BG" list-panes -t t -F '#{pane_id}')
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
BGT='{"id":"a1","type":"subagent","status":"running","description":"lane",'
BGT=$BGT'"agent_type":"general-purpose"}'
BGSH='{"id":"b1","type":"shell","status":"running"'
# A teammate does not hold the pane (#403): the rows below that need an entry which does not hold
# take one.
BGTM='{"id":"t1","type":"teammate","status":"running"'
BGU='{"session_id":"s1","hook_event_name":"UserPromptSubmit","prompt":"go"}'
# A 1 MB payload is read from a file, not a pipe: through a 64 KiB pipe it takes 16
# hand-offs between writer and reader, each waiting for a CPU, and a loaded box pushed that
# past the read's deadline, which fails open to done (#721).
bgbig() {                     # <verb> <payload> [env...]: bgst, its payload from a file
    feed "$2"$'\n' env HOME="$HOME" CLAUDE_CONFIG_DIR="$BGCFG" TMUX="$SOCKDIR/$BG,0,0" TMUX_PANE="$BGP" "${@:3}" \
        "$DIR/scripts/agent-state" "$1" "$BGP" >/dev/null 2>&1; }

# The pane is an agent only once it reads claude: a hook before that sets no window sum (#721).
until_out claude "$TMUX_REAL" -L "$BG" display-message -p -t "$BGP" '#{pane_current_command}' \
    >/dev/null
bgst session "$BGU"
for a in a1 a2 a3; do
    bgst sub-start "{\"session_id\":\"s1\",\"hook_event_name\":\"SubagentStart\",\"agent_id\":\"$a\"}"
done
bgst sub-reconcile "$(bgstop "$BGT,$BGT,$BGT")"
bgis "Stop with 3 background subagents" running running 0
bgst session "$BGU"; bgst sub-reconcile "$(bgstop "$BGT,$BGT")"
bgis "a report-back turn ending with 2 left" running running 0
bgst session "$BGU"; bgst sub-reconcile "$(bgstop "")"
bgis "the turn after the last reports back" done done 0

bgcase() {                    # <name> <want> <stop payload>: from running, one Stop
    bgst session "$BGU"; bgst sub-reconcile "$3"; is "$1" "$2" "$(bgo @panestate)"; }
bgcase "a Stop with no background_tasks field is done" done \
    '{"hook_event_name":"Stop","stop_hook_active":false}'
bgcase "a Stop with an empty payload is done" done ""
bgcase "a Stop with an unparseable payload is done" done 'not json {'
bgcase "a shell task alone holds the pane (#1561)" running \
    "$(bgstop "$BGSH"',"description":"tail","command":"tail -f x"}')"
# The window and session counters stay as they were too: no state is written, so no sum runs.
bgst session "$BGU"; bgst sub-reconcile "$(bgstop "$BGSH"',"description":"tail","command":"tail -f x"}')"
bgis "#1561: a Stop with a running shell, on a running pane" running running 0
# #1565: a held Stop records the ids of its shells and monitors, which the poller reads for a stop
# in /tasks, and none when anything else holds beside them. The next prompt drops them.
BGMON='{"id":"m1","type":"monitor","status":"running"}'
bgst session "$BGU"; bgst sub-reconcile "$(bgstop "$BGSH},$BGMON")"
is "#1565: a Stop held by a shell and a monitor records both ids" "running|2|b1.m1" \
    "$(bgo @panestate)|$(bgo @cockpit_bg)|$(bgo @cockpit_bg_ids)"
bgst session "$BGU"
is "#1565: the next prompt drops the ids with the count" "|" "$(bgo @cockpit_bg)|$(bgo @cockpit_bg_ids)"
bgst sub-reconcile "$(bgstop "$BGSH},$BGMON")"
bgst sub-reconcile "$(bgstop "$BGSH},"'{"id":"w1","type":"workflow","status":"running"}')"
is "#1565: a later Stop with a workflow beside the shell drops the ids" "running|2|" \
    "$(bgo @panestate)|$(bgo @cockpit_bg)|$(bgo @cockpit_bg_ids)"
unset BGMON
# Hand-made: no workflow payload is recorded (#1566), so the entry takes the recorded shell's
# shape.
bgcase "a workflow task alone holds the pane (#1561)" running \
    "$(bgstop '{"id":"w1","type":"workflow","status":"running","description":"lane run"}')"
bgcase "an idle teammate alone does not hold the pane" done \
    "$(bgstop '{"id":"t1","type":"teammate","status":"running","description":"researcher"}')"
bgcase "a subagent entry with a space after the colon holds it" running \
    "$(bgstop '{"id":"a1", "type": "subagent", "status": "running"}')"
# Only a structural key counts: inside a JSON string the quotes arrive escaped.
BGQ='said \"type\":\"subagent\" here'
bgcase "subagent text in the message beside a teammate is done" done \
    "$(bgstop "$BGTM}" "$BGQ")"
bgcase "the same text beside a real subagent still holds it" running "$(bgstop "$BGT" "$BGQ")"
bgcase "subagent text in a task's description alone is done" done \
    "$(bgstop "$BGTM"',"description":"\"type\":\"subagent\""}')"
# Only background_tasks counts: a subagent-typed object in any other field is not in flight.
bgcase "a subagent object outside background_tasks, with no such field, is done" done \
    '{"hook_event_name":"Stop","other":{"type":"subagent"}}'
BGOT='{"hook_event_name":"Stop","other":{"type":"subagent"},'
bgcase "the same object before a background_tasks of one teammate is done" done \
    "$BGOT"'"background_tasks":[{"type":"teammate"}]}'
# The match ends with the background_tasks array: a later key never holds the pane, and a
# `]` inside one of the array's strings does not end it early.
bgcase "a subagent object in a key after the array is done" done \
    '{"background_tasks":[],"session_crons":[],"later":[{"type":"subagent","status":"done"}]}'
bgcase "a subagent after a string holding ], in the array still holds it" running \
    "$(bgstop '{"type":"teammate","description":"a ], \"b\" ]"},{"type":"subagent"}')"
# A string ending in an escaped backslash ends there: the next entry is still read.
bgcase "a subagent after a command ending in an escaped backslash still holds it" running \
    "$(bgstop "$BGTM"',"command":"dir C:\\tmp\\"},{"type":"subagent"}')"
# Q3 of #2112's S3f: the count reads every entry, past the set's 64 KB and 256 entries, so a
# busy lead still holds: 300 shells of about 250 bytes each, then a subagent.
BGMANY=$(printf '{"id":"b1","type":"shell","status":"running","command":"%0200d"},' $(seq 300))
bgst session "$BGU"; bgbig sub-reconcile "$(bgstop "$BGMANY$BGT")"
is "a Stop of 300 shells and a subagent, past 64 KB, holds with each counted" \
    "running|301|1|$((${#BGMANY} > 65536))" \
    "$(bgo @panestate)|$(bgo @cockpit_bg)|$(bgo @cockpit_subs)|1"
unset BGMANY
# A long final message comes before the key: a Stop's read has no byte bound, unlike every other
# verb's 256 KB, so the array after a 1 MB message is read whole and holds (#310).
BGBIG=$(printf '%01048576d' 0)
is "the long message is 1 MB" 1048576 "${#BGBIG}"
bgst session "$BGU"; bgbig sub-reconcile "$(bgstop "$BGT" "$BGBIG")"
is "#310: a subagent after a 1 MB message still holds it" "running|1" \
    "$(bgo @panestate)|$(bgo @cockpit_bg)"
bgst session "$BGU"; bgbig sub-reconcile "$(bgstop "" "$BGBIG")"
is "an empty array after a 1 MB message is done" done "$(bgo @panestate)"
# stdin held open past the payload: the writer's read -t is a hang guard, released once
# agent-state exits (opened read-write, so a writer gone at its guard cannot block the
# release). The hook's read ends at the close of the payload's JSON value.
BGF="$(mktmpd)/hold"; mkfifo "$BGF"; BGIN="${BGF%/*}/in"; mkfifo "$BGIN"
# The writer's stderr goes to held.err: a hook that closes the fifo before it reads all of the
# payload leaves the writer's EPIPE there, not a stray line on par.sh's shard (#2562). The
# writer opens the release fifo before its stdin, so a release sent before it reaches its read,
# as after a write that failed at once, waits in the fifo and is not lost. A release lost says
# "no release" there, 30 s later.
bgread() { TMUX="$SOCKDIR/$BG,0,0" TMUX_PANE="$BGP" "$DIR/scripts/agent-state" sub-reconcile; }
bgheld() {                    # <payload> <end>: the Stop's hook (bgread) on a held pipe
    { printf '%s%s' "$1" "$2"; read -r -t 30 _ <&3 || echo 'no release' >&2; } 3<> "$BGF" \
        > "$BGIN" 2> "${BGF%/*}/held.err" &   # pipe kept: held stdin
    local w=$!
    bgread < "$BGIN" >/dev/null 2>&1
    printf 'x\n' 1<> "$BGF"; wait "$w"; }
bgst session "$BGU"; bgheld "$(bgstop "$BGT")" $'\n'
is "a Stop with stdin held open past its newline still holds" "running|1" \
    "$(bgo @panestate)|$(bgo @cockpit_bg)"
# No newline and stdin held for 20 s: the read ends at the value's close, so the Stop is read
# whole and holds, where a read up to a newline waited out its bound (#320).
bgst session "$BGU"; bgheld "$(bgstop "$BGT")" ""
is "a Stop with no newline and stdin held open is read to its close and holds" "running|1" \
    "$(bgo @panestate)|$(bgo @cockpit_bg)"
# A hook that closes the fifo unread, with SIGPIPE ignored as on GitHub's runners: the 1 MB
# writer, past the pipe's buffer, gets its EPIPE, and the error goes to held.err, not to the row.
# The release, sent once the hook is done and before the failed writer reads it, still reaches it.
rm -f "${BGF%/*}/held.err"
is "#2562: a held writer the hook cuts off prints nothing, its broken pipe in held.err" "|1|0" \
   "$( trap '' PIPE; bgread() { :; }; bgheld "$BGBIG" "" 2>&1 )|$(grep -c 'write error: Broken pipe' \
       "${BGF%/*}/held.err" 2>/dev/null)|$(grep -c 'no release' "${BGF%/*}/held.err" 2>/dev/null)"
# A slow pipe is not a stuck one (#743): a writer that pauses 3 s mid-payload, past the other
# verbs' 2 s, is read whole within a Stop's 10 s and still holds.
BGPL=$(bgstop "$BGT")
bgst session "$BGU"
# The writer's stderr goes to a file the row reads: a read that ended early leaves the writer's
# EPIPE there, so the row also proves the hook read the whole payload.
{ printf '%s' "${BGPL:0:40}"; sleep 3; printf '%s\n' "${BGPL:40}"; } 2> "${BGF%/*}/pause.err" \
    | TMUX="$SOCKDIR/$BG,0,0" TMUX_PANE="$BGP" "$DIR/scripts/agent-state" sub-reconcile \
    >/dev/null 2>&1   # pipe kept: a writer that pauses
is "a writer that pauses 3 s mid-payload still holds" "running|1|" \
    "$(bgo @panestate)|$(bgo @cockpit_bg)|$(cat "${BGF%/*}/pause.err")"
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
# The feeder itself ends (#805). GitHub's runners ignore SIGPIPE, so a write to a reader
# that is gone fails instead of killing it; and a line sent while the feeder is blocked
# on a full pipe must not be lost. Each in its own bash under timeout, so a feeder that
# never ends fails its row instead of holding the suite.
if command -v timeout >/dev/null 2>&1; then
    BGFF="$(mktmpd)/feed"; mkfifo "$BGFF"
    bgfd=$(declare -f bgfeed)
    timeout 10 bash -c "$bgfd"'
        trap "" PIPE; bgfeed "$1" 2>/dev/null | true' _ "$BGFF" >/dev/null 2>&1
    is "the feeder ends when its reader is gone, with SIGPIPE ignored" 0 "$?"
    # The reader takes nothing for 4 s, so the pipe fills (64 KiB, about 1.6 s) and the
    # feeder blocks in a write; the line goes in at 3 s, then the reader drains for good.
    timeout 15 bash -c "$bgfd"'
        trap "" PIPE
        { bgfeed "$1" 2>/dev/null | { sleep 4; cat > /dev/null; }; } & h=$!
        sleep 3; printf "x\n" 1<> "$1"; wait "$h"' _ "$BGFF" >/dev/null 2>&1
    is "a line sent while the feeder is blocked on a full pipe still ends it" 0 "$?"
    unset BGFF bgfd
else
    skip_ "the feeder ends when its reader is gone, with SIGPIPE ignored (no timeout)"
    skip_ "a line sent while the feeder is blocked on a full pipe still ends it (no timeout)"
fi
unset -f bgfeed bgread

# Sticky states stay sticky: a subagent's PermissionRequest lands on the main pane.
bgst session "$BGU"
bgst needs-input '{"hook_event_name":"PermissionRequest","agent_id":"a1","tool_name":"Bash"}'
bgst sub-reconcile "$(bgstop "$BGT")"
bgis "a subagent's needs-input through the main Stop" needs-input needs-input 1
bgst sub-reconcile "$(bgstop "")"
bgis "and through the last Stop" needs-input needs-input 1
# A subagent's failed tool is not the turn's failure (#1331): running, as its PostToolUse.
bgst session "$BGU"; bgst error '{"hook_event_name":"PostToolUseFailure","agent_id":"a1"}'
bgst sub-reconcile "$(bgstop "$BGT")"
bgis "a subagent's failed tool through the main Stop" running running 0
bgst sub-reconcile "$(bgstop "")"
bgis "and the last Stop after it" done done 0

# #1330: PermissionRequest's ask names the tool, and for Bash only the program, never an
# argument or a path. A PostToolUseFailure writes no text (#1331), and an interrupt nothing.
bgmsg() { "$TMUX_REAL" -L "$BG" set -pu -t "$BGP" @panestate_msg >/dev/null 2>&1; }
bgpr() {                      # <tool> <command>: the ask a PermissionRequest leaves
    bgmsg; bgst session "$BGU"
    bgst needs-input "{\"session_id\":\"s1\",\"hook_event_name\":\"PermissionRequest\",\
\"tool_name\":\"$1\",\"tool_input\":{\"command\":\"$2\",\"description\":\"d\"}}"
    bgo @panestate_msg; }
is "a Bash ask names the program, no argument or path" "Bash: git" \
    "$(bgpr Bash 'git -C /home/u/secret push origin main')"
is "a NAME=value first word names no program, even before a path" "Bash" \
    "$(bgpr Bash 'LANG=C /usr/local/bin/make -j4 /home/u/x')"
is "a first word holding a ; names no program" "Bash" "$(bgpr Bash 'ls;cat /home/u/.ssh/id')"
is "a first word of disallowed bytes names no program" "Bash" "$(bgpr Bash '$(cat /home/u/k)')"
is "an empty command names no program" "Bash" "$(bgpr Bash '')"
is "a program name is cut at 32" "Bash: $(printf 'p%.0s' {1..32})" \
    "$(bgpr Bash "$(printf 'p%.0s' {1..40}) x")"
is "another tool's ask is its name" "Edit" "$(bgpr Edit '')"
# #1334: a value that quotes, escapes or expands may hold a blank, so no word after it is named.
is "a quoted NAME=value names no program" "Bash" \
    "$(bgpr Bash "GIT_AUTHOR_NAME='Jane Roe' git commit")"
is "a NAME=value that expands names no program" "Bash" \
    "$(bgpr Bash 'X=$(cat /home/u/secret.key) ls')"
is "a NAME=value with an escaped blank names no program" "Bash" \
    "$(bgpr Bash 'TOKEN=a\\ b9f3 curl')"
is "a quoted program names no program" "Bash" "$(bgpr Bash '\"git\" status')"
# #1334: only a first word that is all [A-Za-z0-9._/+-] names a program, so no NAME=value is
# skipped: a skip leaked a value or an argument three times.
is "FOO=1 git names no program now, a deliberate change" "Bash" "$(bgpr Bash 'FOO=1 git')"
is "an array assignment names no program" "Bash" "$(bgpr Bash 'KEYS=(a b) ls')"
is "a NAME=value joined by ; names no program" "Bash" "$(bgpr Bash 'A=x;cat f')"
is "a loop over an array names no program" "Bash" \
    "$(bgpr Bash 'files=(a b); for f in a; do :; done')"
is "a NAME=value before && names no program" "Bash" "$(bgpr Bash 'x=1 && ls')"
is "a plain command still names its program" "Bash: git" "$(bgpr Bash 'git status')"
is "a program's path is dropped" "Bash: git" "$(bgpr Bash '/usr/bin/git x')"
is "a relative script names its file" "Bash: run-me.sh" "$(bgpr Bash './run-me.sh')"
is "an escaped newline ends the program's word" "Bash: git" "$(bgpr Bash 'git\nstatus')"
bgfail() {                    # <is_interrupt field>: a Bash PostToolUseFailure
    bgst error "{\"hook_event_name\":\"PostToolUseFailure\",\"tool_name\":\"Bash\",\
\"tool_input\":{\"command\":\"cat /home/u/k\"},\"error\":\"no /home/u/k\",$1}"; }
bgst session "$BGU"; bgfail '"is_interrupt":true'
is "an interrupted tool is no error" running "$(bgo @panestate)"
bgst session "$BGU"; bgfail '"is_interrupt": true'
is "nor with a space after the colon" running "$(bgo @panestate)"
bgst session "$BGU"
"$TMUX_REAL" -L "$BG" set -pu -t "$BGP" @cockpit_fg \; set -p -t "$BGP" @cockpit_agentview 1 \
    >/dev/null 2>&1
bgfail '"is_interrupt":false'
is "a failed tool writes no text" "" "$(bgo @panestate_msg)"
is "#2112: a failed tool through error's hook writes the pane's own part: @cockpit_fg, no agent view mark" \
    "yes|" "$([ -n "$(bgo @cockpit_fg)" ] && echo yes || echo no)|$(bgo @cockpit_agentview)"
# #1341: the hooks of the T6 turn. An approved command that fails answers its ask, as one that
# succeeds does, and the turn's Stop is done.
BGPT='{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"grep x f"}}'
BGPR='{"hook_event_name":"PermissionRequest","tool_name":"Bash",'
BGPR=$BGPR'"tool_input":{"command":"git push"}}'
bgmsg; bgst session "$BGU"; bgst pre-tool "$BGPT"; bgst needs-input "$BGPR"
bgfail '"is_interrupt":false'
bgis "an approved command that failed" running running 0
is "and the ask it answered is gone" "" "$(bgo @panestate_msg)"
bgst sub-reconcile "$(bgstop "")"
bgis "and that turn's Stop" done done 0
BGPP='{"hook_event_name":"Notification","message":"Claude needs your permission to use Bash",'
BGPP=$BGPP'"notification_type":"permission_prompt"}'
bgpr Bash 'git push' >/dev/null; bgst notify "$BGPP"
is "a later permission_prompt keeps the PermissionRequest text" "Bash: git" "$(bgo @panestate_msg)"
bgst session "$BGU"; bgfail '"is_interrupt":false'; bgst notify "$BGPP"
is "and a failed tool's pane takes the permission_prompt's text" \
    "Claude needs your permission to use Bash" "$(bgo @panestate_msg)"
# #1330: a PermissionRequest that names no tool sets no key, and the text a notification
# wrote stays.
bgst session "$BGU"; bgst notify "$BGPP"
bgst needs-input '{"session_id":"s1","hook_event_name":"PermissionRequest"}'
is "a PermissionRequest that names no tool keeps the notification's text and sets no key" \
    "needs-input||Claude needs your permission to use Bash" \
    "$(bgo @panestate)|$(bgo @panestate_ask)|$(bgo @panestate_msg)"
# #1334, #2112: a failed Write's tool_input can be a whole file. cockpit-tui's hook reads 256 KB
# at most and takes nothing past it: fed as a regular file, whose offset stays where its read
# stopped, the rest of 1 MB is left. Cut inside tool_input, the payload's is_interrupt is not seen,
# and the tool's end is running.
BGPF1="${BGCFG%/claude}/payload1m"
{ printf '{"hook_event_name":"PostToolUseFailure","tool_name":"Write","tool_input":'
  printf '{"file_path":"/home/u/f","content":"'; head -c 1048576 /dev/zero | tr '\0' x
  printf '"},"error":"boom","is_interrupt":false}\n'; } > "$BGPF1"
bgst session "$BGU"
"$TMUX_REAL" -L "$BG" set -p -t "$BGP" @panestate needs-input \; \
    set -pu -t "$BGP" @panestate_ask >/dev/null 2>&1
bgleft=$({ HOME="$HOME" CLAUDE_CONFIG_DIR="$BGCFG" TMUX="$SOCKDIR/$BG,0,0" TMUX_PANE="$BGP" \
    "$DIR/scripts/agent-state" error >/dev/null 2>&1; wc -c; } < "$BGPF1")
bgleft=${bgleft//[!0-9]/}
is "#2112: a 1 MB failure payload is read 256 KB at most: over 1048576 - 262144 bytes stay unread" \
    yes "$([ "${bgleft:-0}" -gt 786432 ] && echo yes || echo "${bgleft:-none} left")"
is "#2112: and its cut payload ends the tool as running" running "$(bgo @panestate)"
rm -f "$BGPF1"; unset BGPF1 bgleft
# #1331, #1341: a tool's failure is not the turn's. A PostToolUseFailure ends the tool as a
# PostToolUse does, and only StopFailure, a failed turn, leaves a sticky error.
# #1331: a routine failed command as the turn's last tool call, then its Stop.
BGTF='{"hook_event_name":"PostToolUseFailure","tool_name":"Bash","tool_input":'
BGTF=$BGTF'{"command":"grep x f"},"error":"Exit code 1","is_interrupt":false}'
bgst session "$BGU"; bgst pre-tool "$BGPT"; bgst error "$BGTF"
bgst sub-reconcile "$(bgstop "")"
bgis "a failed command as the turn's last tool call, then Stop" done done 0
is "and no ✕ is counted" 0 "$(bgo @cockpit_fleet_ne)"
# Only a failed turn is error: StopFailure, which fires instead of Stop. It stays through the
# idle notification and a later Stop.
BGSF='{"session_id":"s1","hook_event_name":"StopFailure","error":"rate_limit",'
BGSF=$BGSF'"error_details":"429 Too Many Requests","last_assistant_message":"API Error"}'
bgst session "$BGU"; bgst error "$BGSF"
bgis "a failed turn (StopFailure)" error error 0
BGIP='{"hook_event_name":"Notification","message":"Claude is waiting for your input",'
BGIP=$BGIP'"notification_type":"idle_prompt"}'
bgst notify "$BGIP"; bgst sub-reconcile "$(bgstop "")"
is "stays error through the idle notification and a later Stop" error "$(bgo @panestate)"
# #1704: a subagent's failed API call fires StopFailure on the parent session, and its input
# names that subagent's agent_id (read from Claude Code 2.1.335's code, not from a run). It is
# not the pane's turn: nothing is written, so the turn's own Stop ends it done, and an idle pane
# stays done. An agent_id that the plain rule refuses still names an agent. A main StopFailure names
# none, and an agent_id quoted inside its text is no key.
BGSS='{"session_id":"s1","agent_id":"a1","agent_type":"Explore","hook_event_name":"StopFailure",'
BGSS=$BGSS'"error":"rate_limit","error_details":"429 Too Many Requests","last_assistant_message":"x"}'
BGSR='{"session_id":"s1","agent_id":"../a1","hook_event_name":"StopFailure","error":"rate_limit"}'
BGSQ='{"session_id":"s1","hook_event_name":"StopFailure","error":"rate_limit",'
BGSQ=$BGSQ'"last_assistant_message":"see {\"agent_id\":\"a1\"}"}'
bgst session "$BGU"; bgst error "$BGSS"
is "#1704: a subagent's StopFailure leaves the turn running" running "$(bgo @panestate)"
bgst sub-reconcile "$(bgstop "")"
is "#1704: and the turn's own Stop ends it done" done "$(bgo @panestate)"
is "#1704: with no ✕ counted" 0 "$(bgo @cockpit_fleet_ne)"
bgst session "$BGU"; bgst sub-reconcile "$(bgstop "")"; bgst error "$BGSS"
is "#1704: a subagent's StopFailure at an idle prompt leaves it done" done "$(bgo @panestate)"
bgst session "$BGU"; bgst error "$BGSR"
is "#1704: one whose agent_id the plain rule refuses leaves the turn running" running "$(bgo @panestate)"
bgst session "$BGU"; bgst error "$BGSQ"
is "#1704: a main StopFailure whose text quotes an agent_id is the turn's" error "$(bgo @panestate)"
# #2046: a needs-input or error hook that cannot load lib/hook.sh writes no state, and says
# which file on the hook's client, as hook_run shows a cockpit-tui hook that fails. A copy of
# scripts/ lacks it, and the checkout's stays whole. A tmux on PATH logs each display-message,
# then runs the shim. The poller, which reads no payload, does not load it.
BGL=$(mktmpd); BGLLOG="$BGL/calls"
mkdir "$BGL/nohook"; cp -R "$DIR/scripts" "$BGL/nohook/"
rm "$BGL/nohook/scripts/lib/hook.sh"
cat > "$BGL/tmux" <<BGLEOF
#!/bin/sh
[ "\$1" = display-message ] && printf '%s\n' "\$*" >> $(printf '%q' "$BGLLOG")
exec "$SHIM/tmux" "\$@"
BGLEOF
chmod +x "$BGL/tmux"
bgbad() {                     # <copy> <payload> <args...>: bgst, run from a copy that lacks a lib
    local c=$1 p=$2; shift 2
    : > "$BGLLOG"
    feed "$p"$'\n' env PATH="$BGL:$PATH" HOME="$HOME" CLAUDE_CONFIG_DIR="$BGCFG" \
        TMUX="$SOCKDIR/$BG,0,0" "$BGL/$c/scripts/agent-state" "$@" >/dev/null 2>&1; }
BGLM='display-message -d 0 -l tmux-cockpit: agent-state'
bgst session "$BGU"; bgbad nohook "$BGSF" error "$BGP"
is "#2046: without lib/hook.sh a main StopFailure writes nothing" running "$(bgo @panestate)"
is "#2046: and its message names lib/hook.sh and the state" \
    "$BGLM error could not load scripts/lib/hook.sh, so the pane's state is unchanged" \
    "$(cat "$BGLLOG")"
bgst session "$BGU"; bgbad nohook "$BGPR" needs-input "$BGP"
is "#2046: a PermissionRequest without lib/hook.sh writes nothing" "running|" \
    "$(bgo @panestate)|$(bgo @panestate_msg)"
is "#2046: and its message names lib/hook.sh, the state and the ask" \
    "$BGLM needs-input could not load scripts/lib/hook.sh, so the pane's state and its ask are unchanged" \
    "$(cat "$BGLLOG")"
# #2112: needs-input types a PermissionRequest alone: another event's payload writes nothing, and
# the hook's client is told why.
bgst session "$BGU"; : > "$BGLLOG"
feed '{"session_id":"s1","hook_event_name":"PostToolUse","tool_name":"Bash"}'$'\n' \
    env PATH="$BGL:$PATH" HOME="$HOME" CLAUDE_CONFIG_DIR="$BGCFG" TMUX="$SOCKDIR/$BG,0,0" \
    TMUX_PANE="$BGP" "$DIR/scripts/agent-state" needs-input "$BGP" >/dev/null 2>&1
is "#2112: needs-input fed another event's payload writes nothing and says why" "running|1" \
    "$(bgo @panestate)|$(command grep -c 'is PostToolUse, not PermissionRequest' "$BGLLOG")"
# #2112: error types PostToolUseFailure or StopFailure: a Stop's payload writes nothing, and the
# hook's client is told why.
bgst session "$BGU"; : > "$BGLLOG"
feed '{"session_id":"s1","hook_event_name":"Stop"}'$'\n' \
    env PATH="$BGL:$PATH" HOME="$HOME" CLAUDE_CONFIG_DIR="$BGCFG" TMUX="$SOCKDIR/$BG,0,0" \
    TMUX_PANE="$BGP" "$DIR/scripts/agent-state" error >/dev/null 2>&1
is "#2112: error fed another event's payload writes nothing and says why" "running|1" \
    "$(bgo @panestate)|$(command grep -c 'is Stop, not PostToolUseFailure or StopFailure' "$BGLLOG")"
# #2112, #2119: an empty stdin names no event: error writes nothing, and says so, no event guessed.
bgst session "$BGU"; : > "$BGLLOG"
PATH="$BGL:$PATH" HOME="$HOME" CLAUDE_CONFIG_DIR="$BGCFG" TMUX="$SOCKDIR/$BG,0,0" TMUX_PANE="$BGP" \
    "$DIR/scripts/agent-state" error < /dev/null > /dev/null 2>&1
is "#2112: error with an empty stdin writes nothing and says the payload names no event" "running|1" \
    "$(bgo @panestate)|$(command grep -c 'error exited 1: cockpit-tui: hook: the payload names no hook_event_name' "$BGLLOG")"
unset -f bgbad; unset BGL BGLLOG BGLM
bgmsg; unset -f bgmsg bgpr bgfail; unset BGPP BGPT BGPR BGTF BGSF BGIP BGSS BGSR BGSQ

# #1403: an ask ends only on a call of the agent that asked it. Other agents and parallel calls
# fire tool hooks while it waits: this box's transcripts hold subagents' PreToolUse and
# PostToolUse, and a sibling Agent call's SubagentStart, inside an ask. PermissionRequest
# carries no tool_use_id, so the ask's key is its agent and its tool.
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
BQSA='{"session_id":"s1","hook_event_name":"SubagentStart","agent_id":"a2",'
BQSA=$BQSA'"agent_type":"general-purpose"}'
BQIN='{"session_id":"s1","hook_event_name":"PostToolUse","tool_name":"Bash",'
BQIN=$BQIN'"tool_input":{"agent_id":"a1"}}'
BQNK='{"session_id":"s1","agent_id":"a1","hook_event_name":"PermissionRequest"}'
BQPP='{"hook_event_name":"Notification","message":"Claude needs your permission to use Bash",'
BQPP=$BQPP'"notification_type":"permission_prompt"}'
bqask ""; bqev PreToolUse a1 Read
bqis "#1403: a subagent's PreToolUse leaves the main ask waiting" needs-input
bqask ""; bqev PostToolUse a1 Bash
bqis "#1403: a subagent's PostToolUse of the same tool leaves it waiting" needs-input
bqask ""; bqev PostToolUseFailure a1 Read
bqis "#1403: a subagent's failed tool leaves it waiting" needs-input
bqask ""; bgst sub-start "$BQSA"
bqis "#1403: a SubagentStart leaves it waiting" needs-input
# #2112: agent-state running is retired as a hook line under every event, as pre-tool and post-tool
# took PreToolUse's and PostToolUse's running, and session and sub-start before them UserPromptSubmit's
# and SubagentStart's. Until install.sh --hooks strips it, an old line is silent at hook time: it
# makes no tmux call and writes nothing, and --check and the load hint name it. A tmux on PATH
# writes a \036 for each call, then runs the shim.
BQF=$(mktmpd)
printf '#!/bin/sh\nprintf "\\036" >> %s\nexec %s "$@"\n' \
    "$(printf '%q' "$BQF/calls")" "$(printf '%q' "$SHIM/tmux")" > "$BQF/tmux"
chmod +x "$BQF/tmux"
bqold() {                     # <payload>: an old running line's hook: its tmux calls|exit|stderr
    local rc=0
    : > "$BQF/calls"
    feed "$1"$'\n' env PATH="$BQF:$PATH" HOME="$HOME" CLAUDE_CONFIG_DIR="$BGCFG" \
        TMUX="$SOCKDIR/$BG,0,0" TMUX_PANE="$BGP" "$DIR/scripts/agent-state" running "$BGP" \
        >/dev/null 2>"$BQF/err" || rc=$?
    printf '%s|%s|%s' "$(tr -cd '\036' < "$BQF/calls" | wc -c | tr -d ' ')" "$rc" "$(cat "$BQF/err")"; }
bqpre() { printf '{"session_id":"s1","agent_id":"%s","hook_event_name":"PreToolUse","tool_name":"Read"}' "$1"; }
bqask ""; bqn=$(bqold "$BQSA")
is "#2112: an old SubagentStart line through agent-state running is silent: no tmux call, a keyed ask waits" \
    "needs-input|0|0|" "$(bgo @panestate)|$bqn"
bqask a1; bqn=$(bqold "$(bqpre a1)")
is "#2112: an old PreToolUse line is silent too, for the asking agent's own call" \
    "needs-input|0|0|" "$(bgo @panestate)|$bqn"
bqask ""; bqn=$(bqold '{"session_id":"s1","hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"ls"}}')
is "#2112: and so is an old PostToolUse line, for the asking tool's own end" \
    "needs-input|0|0|" "$(bgo @panestate)|$bqn"
# #2112: a tool call's running writes the pane's own part: from a stale @cockpit_fg and an agent
# view's mark, a fresh @cockpit_fg and no mark, in cockpit-tui's hook. An old running line writes
# none of it.
bqown() {                     # <verb> <event> <tool> <tool_input>: the hook on a done pane, stale and marked
    "$TMUX_REAL" -L "$BG" set -p -t "$BGP" @panestate done \; set -p -t "$BGP" @cockpit_fg 1000000000 \; \
        set -p -t "$BGP" @cockpit_agentview 1 >/dev/null 2>&1
    bgst "$1" "$(printf '{"session_id":"s1","hook_event_name":"%s","tool_name":"%s","tool_input":%s}' "$2" "$3" "$4")"
    printf '%s|%s|%s' "$(bgo @panestate)" "$(bgo @cockpit_agentview)" \
        "$([ "$(bgo @cockpit_fg)" -gt 1000000000 ] && echo fresh)"; }
is "#2112: a PreToolUse through pre-tool writes the own part: a fresh @cockpit_fg, no agent view mark" \
    "running||fresh" "$(bqown pre-tool PreToolUse Read '{}')"
is "#2112: a PostToolUse Edit through post-tool writes it too" \
    "running||fresh" "$(bqown post-tool PostToolUse Edit '{"file_path":"/x/f"}')"
is "#2112: an old PostToolUse running line writes none of it: done, the mark and a stale @cockpit_fg stay" \
    "done|1|" "$(bqown running PostToolUse Edit '{"file_path":"/x/f"}')"
is "#2112: a PermissionRequest through needs-input writes the own part: a fresh @cockpit_fg, no agent view mark" \
    "needs-input||fresh" "$(bqown needs-input PermissionRequest Bash '{"command":"git push"}')"
# #2112: a PermissionRequest's ask and state ride one tmux call after the hook's one read, where
# agent-state wrote the ask in a call of its own.
bgst session "$BGU"; : > "$BQF/calls"
feed "$(printf '{"session_id":"s1","hook_event_name":"PermissionRequest",%s}' \
    '"tool_name":"Bash","tool_input":{"command":"git push"}')"$'\n' \
    env PATH="$BQF:$PATH" HOME="$HOME" CLAUDE_CONFIG_DIR="$BGCFG" TMUX="$SOCKDIR/$BG,0,0" \
    TMUX_PANE="$BGP" "$DIR/scripts/agent-state" needs-input "$BGP" >/dev/null 2>&1
bqn=$(tr -cd '\036' < "$BQF/calls" | wc -c | tr -d ' ')
is "#2112: a PermissionRequest costs two tmux calls, the read and the write of its ask and state" \
    "2|needs-input|/Bash|Bash: git" "$bqn|$(bgo @panestate)|$(bgo @panestate_ask)|$(bgo @panestate_msg)"
"$TMUX_REAL" -L "$BG" set -pu -t "$BGP" @cockpit_agentview >/dev/null 2>&1
bqask ""; bqev PostToolUse "" Agent
bqis "#1403: another tool's PostToolUse in the asking agent leaves it waiting" needs-input
bqask a1; bqev PostToolUse "" Bash
bqis "#1403: the main thread's PostToolUse leaves a subagent's ask waiting" needs-input
# Only the payload's own agent_id counts: a main-thread call's input may hold one.
bqask a1; bgst post-tool "$BQIN"
bqis "#1403: a main-thread tool_input holding agent_id is no subagent" needs-input
bqask ""; bqev PreToolUse a1 Read; bqev PostToolUseFailure a1 Read
bgst sub-start "$BQSA"; bqev PostToolUse "" Agent
is "#1403: the ask's text stays through them" "Bash: git" "$(bgo @panestate_msg)"
# What still ends an ask: its own tool's end, the asking agent's next call (an ask the person
# refused fires no hook of its own), a typed prompt, and any call when the ask has no key.
bqask ""; bqev PostToolUse "" Bash
bqis "#1403: the asking tool's own PostToolUse answers it" running
bqask a1; bqev PostToolUse a1 Bash
bqis "#1403: a subagent's own PostToolUse answers its ask" running
bqask a1; bqev PreToolUse a1 Read
bqis "#1403: the asking agent's next PreToolUse ends a denied ask" running
bqask ""; bgst session "$BGU"
bqis "#1403: a typed prompt ends any ask" running
bqask ""; bgst needs-input "$BQNK"; bqev PostToolUse a1 Read
bqis "#1403: an ask with no tool named keeps the old rule" running
bqask ""; bqev PostToolUse "" Bash; bgst notify "$BQPP"; bqev PostToolUse a1 Bash
bqis "#1403: an answered ask's key does not outlive it" running
# #1487: Claude Code 2.1.331 builds an agent id of up to 81 bytes: `a`, a label cut to 63 of
# [\w-], `-` and 16 hex digits. Two agents of one label differ only in those digits, so the
# key takes the whole id, and an id past 81 bytes gives no key and ends no ask that has one.
printf -v BQLB '%063d' 0; BQLB=${BQLB//0/l}
BQA1=a$BQLB-0123456789abcdef BQA2=a$BQLB-fedcba9876543210 BQAX=a${BQLB}l-0123456789abcdef
bqask "$BQA1"
is "#1487: the ask's key holds the whole 81-byte agent id" "$BQA1/Bash" "$(bgo @panestate_ask)"
bqask "$BQA1"; bqev PreToolUse "$BQA2" Read
bqis "#1487: another agent of the same label leaves an 81-byte agent's ask waiting" needs-input
bqask "$BQA1"; bqev PostToolUse "$BQA2" Bash
bqis "#1487: and so does its PostToolUse of the same tool" needs-input
bqask "$BQAX"
is "#1487: an agent id past 81 bytes gives the ask no key, and it still names its tool" \
    "needs-input||Bash: git" "$(bgo @panestate)|$(bgo @panestate_ask)|$(bgo @panestate_msg)"
bqask ""; bqev PreToolUse "$BQAX" Read
bqis "#1487: a call of an agent id past 81 bytes leaves the main thread's ask waiting" needs-input
# #1489: Claude Code 2.1.332 builds an MCP tool name as mcp__<server>__<tool> with no length
# cut, and its own checks take a tool name of [a-zA-Z0-9_-] up to 128 bytes. The key and the
# ask's text take the whole name, and a longer one names no tool.
bqtask() {                    # <agent or empty> <tool>: a fresh ask of that tool on a running pane
    local ag=''
    [ -n "$1" ] && ag="\"agent_id\":\"$1\","
    "$TMUX_REAL" -L "$BG" set -pu -t "$BGP" @panestate_msg >/dev/null 2>&1
    bgst session "$BGU"
    bgst needs-input "{\"session_id\":\"s1\",$ag\"hook_event_name\":\"PermissionRequest\",\
\"tool_name\":\"$2\",\"tool_input\":{\"q\":\"x\"}}"; }
printf -v BQTO '%0118d' 0; BQTO=${BQTO//0/o}
BQT128=mcp__srv__$BQTO BQT129=mcp__srv__${BQTO}o
BQTA=mcp__srv__${BQTO:0:89}a BQTB=mcp__srv__${BQTO:0:89}b
bqtask "" "$BQTA"; bqev PostToolUse "" "$BQTB"
bqis "#1489: a tool sharing an ask's first 64 bytes leaves the ask waiting" needs-input
bqtask "" "$BQT128"; bqev PostToolUse "" "$BQT128"
bqis "#1489: a 128-byte tool's own PostToolUse answers its ask" running
bqtask "$BQA1" "$BQT128"
is "#1489: the key and the text take a whole 128-byte tool name, after an 81-byte id" \
    "needs-input|$BQA1/$BQT128|$BQT128" \
    "$(bgo @panestate)|$(bgo @panestate_ask)|$(bgo @panestate_msg)"
bqtask "" "$BQT129"
is "#1489: a tool name past 128 bytes gives the ask no key and no text" "needs-input||" \
    "$(bgo @panestate)|$(bgo @panestate_ask)|$(bgo @panestate_msg)"
unset -f bqask bqev bqis bqtask bqown bqpre bqold; unset BQSA BQIN BQNK BQPP BQLB BQA1 BQA2 BQAX BQF bqn
unset BQTO BQT128 BQT129 BQTA BQTB

# Concurrent hooks: several report-back Stops and subagent tool calls at once.
bgjobs() {                    # <n> <state> <payload>: n hooks at once, then wait for them
    local i pids=""
    for i in $(seq 1 "$1"); do bgst "$2" "$3" & pids="$pids $!"; done
    # shellcheck disable=SC2086  # one pid per word
    wait $pids; }
bgst session "$BGU"
bgjobs 8 sub-reconcile "$(bgstop "$BGT")"
bgis "8 concurrent Stops with subagents alone" running running 0
bgst needs-input '{"hook_event_name":"PermissionRequest","agent_id":"a1"}'
bgjobs 8 sub-reconcile "$(bgstop "$BGT")" & bgjobs 8 sub-reconcile "$(bgstop "")"
wait $!
bgis "16 concurrent Stops on a blocked pane" needs-input needs-input 1
bgst session "$BGU"; bgjobs 8 sub-reconcile "$(bgstop "")"
bgis "8 concurrent Stops with nothing in flight" done done 0

# A subagent that never stops is listed by every Stop until claude ends; SessionEnd clears.
bgst session "$BGU"; bgst sub-reconcile "$(bgstop "$BGT")"
bgst sub-end '{"hook_event_name":"SessionEnd","reason":"exit"}'
bgis "SessionEnd with a subagent still listed" "" idle 0
"$TMUX_REAL" -L "$BG" kill-server >/dev/null 2>&1
fi
fi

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
"$TMUX_REAL" -L "$SX" kill-server >/dev/null 2>&1
unset -f sxh sxs
fi


echo "== needs-input outranks done =="
if need_tmux "needs-input outranks done"; then :; else
# A blocked turn still ends, so Stop fires with the permission prompt still up.
# Letting that write "done" turned a red "answer me" into a green "finished".
tmux set -p -t "$PANE" @panestate needs-input >/dev/null 2>&1
st request done "$PANE";     is "Stop cannot demote a blocked pane"  "needs-input" "$(sv)"
st request running "$PANE";  is "approving it does clear the block"  "running"     "$(sv)"
tmux set -p -t "$PANE" @panestate needs-input >/dev/null 2>&1
st request off "$PANE";      is "session end still clears it"        ""            "$(sv)"

fi
echo "== a review delivery cut on the older review's queue mark delivers once, never handed over twice (#2774) =="
# deliver's paste arm unset a queued review's option with no -q, in the body of an if, then deleted
# its buffer: a cut on the option's name (3.8 cmd-set-option.c:252) dropped the delete, so the next
# Stop handed the older review over after the newer one was pasted. Its check read the buffers and
# the option in one call, each row cut on its own (cmd-list-buffers.c), so a cut row could hide a
# staged buffer and the delivery said pasted with nothing pasted, or hide the queued buffer and the
# option went with the buffer left. The clock (#736) is armed once, inside one delivery into an
# idle agent pane holding an older queued review (the paste). J counts only the clock calls of the
# staging loads, the if-shell that runs either arm and the check reads, in the order they run, so
# a change in any other call's count moves no J. The next Stop's hand-over runs after it, so a
# delivery handed over twice shows.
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
# not, as master's lib sends it.
cat > "$DQD/bin/tmux" <<DQSHIM
#!/bin/sh
lb=; case "\$1 \$2" in "-u list-buffers"|"list-buffers -F") lb=1 ;; esac
[ "\$1" = display-message ] && case " \$* " in *" -l "*)
    for a; do l=\$a; done; printf '%s\n' "\$l" >> "$DQD/said" ;; esac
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
dqwalk() {                    # <J> <tag>: dqgo, J counting only the walked calls, their counts in wcl
    : > "$DQD/wcl"; printf '%s\n' "$1" > "$DQD/walk"; dqgo 0 "$2"; rm -f "$DQD/walk"
}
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
dqreset done u; dqgo 0 u; dqjudge u
is "an uncut delivery into an idle agent pane pastes the review once and drops the older one" \
    "pasted|" "$DQK|$DQV"
dqstep 0 dqgo running v
is "an uncut delivery into a busy agent pane queues the review, and the Stop hands it over once" \
    "queued|" "$DQK|$DQV"
# One cut, on the paste arm's first unset of the older review's queue mark, where a cut handed
# the review over twice (#2774). The arm ends with that unset, its second copy and the older
# buffer's delete. Each unset's name reads the clock twice and a cut lands on the second read,
# while paste-buffer and delete-buffer read none, so the cut is the if-shell's third clock call
# from its end. An uncut run's counts place it.
dqstep 1000000 dqwalk done cdone
dqj=$(awk '$2 == "if-shell" { print n + $1 - 2; exit } { n += $1 }' "$DQD/wcl")
if [ -z "$dqj" ] || [ "$dqj" -le 0 ]; then
    bad "an idle pane's delivery runs its arms in an if-shell that reads the clock" "a J above 0" \
        "[$(tr '\n' ' ' < "$DQD/wcl")]"
else
    dqstep "$dqj" dqwalk done "cut$dqj"
    is "#2774: a delivery into an idle agent pane cut on the older review's queue mark delivers once, never handed over twice" \
        "" "${DQV:+J=$dqj $DQV}"
fi
fi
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
case "$1" in
  show-options)
      case " $* " in
          *@cockpit_click_line*)  printf '%s\n' "${CLICK_LINE:-}" ;;
          *@cockpit_editor*)      printf '%s\n' "${OPEN_EDITOR:-}" ;;
      esac ;;
  display-message)
      case " $* " in
          *pane_current_path*) printf '%s\n' "${CLICK_DIR:-}" ;;
          *window_id*)         printf '%s @0\n' "$4" ;;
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
    OPEN_EDITOR=nvim "$DIR/scripts/tmux-open-path" --pick c1 %1 </dev/null >/dev/null 2>&1
cmd=$(sed -n 's/^NEWWIN //p' "$LOG")
if eval "set -- $cmd" 2>/dev/null; then
    is "a quote in the name reaches the editor intact" "$EQ/it's.txt" "${*: -1}"
    is "and the line number becomes +12"               "+12"          "${2:-}"
else
    bad "a quote in the name reaches the editor intact" "parseable command" "$cmd"
    bad "and the line number becomes +12" "+12" "$cmd"
fi

# With no @cockpit_editor and no code(1) on PATH, fall back to $VISUAL/$EDITOR
# rather than reporting "opened" for a command that was never found.
# HOME is the fixture dir, not the real one. The VS Code shim now sits between
# code(1) and $EDITOR and is looked up under $HOME, so a real home makes what
# these two measure depend on whether the developer happens to have Remote-SSH
# installed. (Today $ETMUX carries no ls/grep/head, so the probe cannot run at
# all and the answer is the same either way -- that is an accident of the stub
# PATH, not something to rest an assertion on.)
: > "$LOG"
env -i COCKPIT_TUI_BOUND="$COCKPIT_TUI_BOUND" \
    COCKPIT_TUI_BIN="$OPTUI" PATH="$ETMUX" HOME="$EQ" TMUX_LOG="$LOG" CLICK_DIR="$EQ" \
    CLICK_LINE="it's.txt" \
    EDITOR=vi bash "$DIR/scripts/tmux-open-path" --pick c1 %1 </dev/null >/dev/null 2>&1
case "$(cat "$LOG")" in
    *NEWWIN*vi*) ok "no code(1): falls back to \$EDITOR" ;;
    *) bad "no code(1): falls back to \$EDITOR" "a new window running vi" "$(cat "$LOG")" ;;
esac

# ...and with no editor at all it must say so, not claim success.
: > "$LOG"
env -i COCKPIT_TUI_BOUND="$COCKPIT_TUI_BOUND" \
    COCKPIT_TUI_BIN="$OPTUI" PATH="$ETMUX" HOME="$EQ" TMUX_LOG="$LOG" CLICK_DIR="$EQ" \
    CLICK_LINE="it's.txt" \
    bash "$DIR/scripts/tmux-open-path" --pick c1 %1 </dev/null >/dev/null 2>&1
case "$(cat "$LOG")" in
    *"no editor"*) ok "no editor at all: says so instead of claiming success" ;;
    *) bad "no editor at all: says so instead of claiming success" "a 'no editor' message" \
            "$(cat "$LOG")" ;;
esac

# VS Code is launched BY THE SERVER, never by this script. The picker runs
# inside a popup, and a popup kills its process group the instant it closes --
# which is immediately, the script exits right after fzf returns. A plain
# `code ... &` died before it could hand the file to the running window, and
# nothing opened. Proven both ways against a real popup with a real client:
# the & child never survives, the run-shell -b one always does.
printf '#!/bin/sh\nexit 0\n' > "$ETMUX/code"; chmod +x "$ETMUX/code"
: > "$LOG"
env -i COCKPIT_TUI_BOUND="$COCKPIT_TUI_BOUND" \
    COCKPIT_TUI_BIN="$OPTUI" PATH="$ETMUX" HOME="$HOME" TMUX_LOG="$LOG" CLICK_DIR="$EQ" \
    CLICK_LINE="it's.txt:12" \
    bash "$DIR/scripts/tmux-open-path" --pick c1 %1 </dev/null >/dev/null 2>&1
case "$(cat "$LOG")" in
    *"RUNSHELL run-shell -b"*"--goto"*) ok "code is launched by the server, not the dying popup" ;;
    *) bad "code is launched by the server, not the dying popup" \
         "a run-shell -b carrying code --goto" "$(cat "$LOG")" ;;
esac
# A folder must open as a workspace, not a file spec: --goto on a directory
# parses it as file:line and opens nothing.
: > "$LOG"
env -i COCKPIT_TUI_BOUND="$COCKPIT_TUI_BOUND" \
    COCKPIT_TUI_BIN="$OPTUI" PATH="$ETMUX" HOME="$HOME" TMUX_LOG="$LOG" CLICK_DIR="$DIR" \
    CLICK_LINE="scripts" \
    bash "$DIR/scripts/tmux-open-path" --pick c1 %1 </dev/null >/dev/null 2>&1
case "$(cat "$LOG")" in
    *"--goto"*) bad "a folder opens whole, not as a --goto spec" "code <dir>" "$(cat "$LOG")" ;;
    *"RUNSHELL run-shell -b"*scripts*) ok "a folder opens whole, not as a --goto spec" ;;
    *) bad "a folder opens whole, not as a --goto spec" "a run-shell carrying the dir" \
            "$(cat "$LOG")" ;;
esac
rm -f "$ETMUX/code"
# One candidate is not a question (#228): it opens at once, with no popup.
: > "$LOG"
env PATH="$ETMUX:$PATH" TMUX_LOG="$LOG" CLICK_DIR="$EQ" CLICK_LINE="it's.txt:12" OPEN_EDITOR=nvim \
    COCKPIT_TUI_BIN="$OPTUI" "$DIR/scripts/tmux-open-path" c1 %1 >/dev/null 2>&1
case "$(cat "$LOG")" in
    *NEWWIN*) ok "a single candidate opens straight away" ;;
    *) bad "a single candidate opens straight away" "a new-window" "$(cat "$LOG")" ;;
esac
case "$(cat "$LOG")" in
    *POPUP*) bad "and no picker opens for it" "no display-popup" "$(cat "$LOG")" ;;
    *) ok "and no picker opens for it" ;;
esac
# later blocks reuse this stub
ETMUX_TEMPLATE=$(mktmpf); cp "$ETMUX/tmux" "$ETMUX_TEMPLATE"; chmod +x "$ETMUX_TEMPLATE"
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
out=$(tmr --saves)
is "tm --saves is the binary's list" \
   "1795951160000-manual.json	manual	2h	2 sessions, 5 windows, 9 panes (3 claude, 1 ssh)|TUI layout list action=" \
   "$out|$(cat "$TMR/log")"
tmr --save >/dev/null
is "tm --save is the binary's save" "TUI layout save action=" "$(cat "$TMR/log")"
tmr -r --dry-run latest >/dev/null
is "tm -r --dry-run is the binary's plan" "TUI layout plan latest action=" "$(cat "$TMR/log")"

# #1791: tm run from a Claude Code shell, with what Claude Code sets in that session's
# subprocesses. tmenv: how many new sessions, then which listed variables reached the last one.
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
        tmy_done='restored 1 of 1 panes, 0 already there or running, 0 failed'
        is "on a server with no session, layout restore makes every saved pane, from new-session" \
            "0|s:0.0  restored: shell in /|$tmy_done|s" \
            "$tmy_rc|${out%%$'\n'*}|${out##*$'\n'}|$tmy_live"
        "$TMUX_REAL" -L "$TMY" kill-server >/dev/null 2>&1
        unset TMY tmy_save tmy_plan tmy_rc tmy_live tmy_done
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

echo "== install.sh --check: one row per thing that can be wrong, exit on the worst =="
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
    "$TMUX_REAL" -L "$WCS" set-option -p -t "$wc_p" @cockpit_session "21690000-0000-4000-8000-00000000000$wc_n"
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

top() { "$TMUX_REAL" -L "$PO" capture-pane -p -e -t o | head -1; }
away() { "$TMUX_REAL" -L "$EW" display-message -p -t "$1" '#{E:@cockpit_away}'; }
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
GNA=$(gn display -p -t a: '#{pane_id}')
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
gn kill-server >/dev/null 2>&1
fi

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
is "the user's other settings are untouched" "opus" \
   "$(jq -r .model "$HK/.claude/settings.json")"
before=$(cat "$HK/.claude/settings.json")
HOME="$HK" "$DIR/install.sh" --hooks >/dev/null 2>&1
is "a second run changes nothing (idempotent)" "$before" "$(cat "$HK/.claude/settings.json")"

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
rm -rf "$SLX"
unset -f slseed # slx stays: the #2115 block below runs it too, and unsets it
else
    skip_ "install.sh --hooks and the statusLine (jq not installed)"
fi

fleet() { "$TMUX_REAL" -L "$FC" display-message -p -t "$FCP1" \
            "$("$TMUX_REAL" -L "$FC" show-option -gv status-right)" | plain; }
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
# Deliver it (the pane is idle: a paste), then re-open and approve.
"$TMUX_REAL" -L "$RA" send-keys -t "$RACTL" d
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
"$TMUX_REAL" -L "$RA" send-keys -t "$RACTL2" a
for i in $(seq 1 40); do [ -e "$RASESS" ] || break; sleep 0.1; done
RAREF=$(git -C "$RADIR" rev-parse -q --verify refs/cockpit/reviewed/main 2>/dev/null)
is "a wrote the checkpoint ref to a tree" "tree" \
    "$(git -C "$RADIR" cat-file -t "$RAREF" 2>/dev/null)"
# --delta asks tmux about the pane, so it runs on THIS server (run-shell), not the suite's.
is "--delta says so (exit 1)" "D=1" \
    "$("$TMUX_REAL" -L "$RA" \
    run-shell "XDG_STATE_HOME=$(printf '%q' "$RASTATE") '$DIR/scripts/tmux-review' --delta $RAAP; echo D=\$?" \
    2>/dev/null | tail -1)"
unset -f ra_shell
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

# bs_fetches_revdiff: bootstrap.sh fetches a prebuilt revdiff here, so its fetch_tool runs. That
# is Linux on x86_64 or arm64.
bs_fetches_revdiff() {
    case "$(uname -s)/$(uname -m)" in
        Linux/x86_64|Linux/amd64|Linux/aarch64|Linux/arm64) return 0 ;;
    esac
    return 1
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

echo "== bootstrap.sh's tmux build and revdiff fetch rm -rf no dir mktemp did not make (#947) =="
# build_tmux and fetch_tool each armed rm -rf, at RETURN, on whatever mktemp -d answered. Here a
# mktemp earlier on PATH answers -d with a dir that exists: one with a canary, the run's own
# cwd, or - with a dir named - in the cwd (rm -rf - takes ./-). The step fails as a failed
# mktemp does, prints which check refused, and the dir stays. Each row runs on bs_box's faked
# box, and nothing leaves it. COCKPIT_GITHUB is an empty file:// dir. The tmux stub prints a
# version: 3.7 is built, 3.8 is kept; a revdiff stub at the pin keeps the build rows off
# fetch_tool. The third field counts make, cc and gcc calls: the build never compiles, as the
# download before it fails.
# quote: the build's dir is the real mktemp's, under a TMPDIR whose name holds a ', and the curl
# stub serves a local tarball whose configure only leaves a mark and fails, so make is never
# reached. The build ran its command in a "cd '<dir>' ..." string, which such a dir broke.
# prefix: the same tarball under a plain TMPDIR. Its configure logs its argv, and the row reads
# the --prefix it got, the row's own folder shown as <o>: the build installs into HOME/.local.
# quote and prefix run bs_pinned's copy, whose tmux pin is the stub tarball's own.
# pin: the same tarball and the real script. The tarball is off the pin, so the build says so
# and configures nothing, and no "TLS only" note is left (#1465).
bt_mk=$(PATH=/usr/bin:/bin command -v mktemp)
bt_v=$(sed -n 's/.*TMUX_BUILD=\([0-9.]*\).*/\1/p' "$DIR/bootstrap.sh")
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
for bt_c in full:nonempty cwd:cwd -:dash; do
    bt_w=${bt_c%:*}
    is "the tmux build: a mktemp answering [$bt_w] is refused, says why, and the dir stays" \
       "kept|1|0" "$(bt_run tmux "$bt_w" "${bt_c#*:}")"
    if bs_fetches_revdiff; then
        is "fetch_tool: a mktemp answering [$bt_w] is refused, says why, and the dir stays" \
           "kept|1|0" "$(bt_run revdiff "$bt_w" "${bt_c#*:}")"
    else skip_ "fetch_tool and a mktemp answering [$bt_w] (no prebuilt revdiff here)"; fi
done
is "the tmux build runs its steps in a temp dir whose path holds a ', and compiles nothing" \
   "ran|0|0" "$(bt_run tmux quote none)"
is "the tmux build configures with --prefix in the user's HOME, and compiles nothing" \
   "--prefix=<o>/h/.local|0|0" "$(bt_run tmux prefix none)"
is "the tmux build: a tarball off its pin is refused, says so, and configures nothing" \
   "not,1,0|0|0" "$(bt_run tmux pin none)"
unset -f bt_run; unset bt_mk bt_v bt_c bt_w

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
ns_tv=$(sed -n 's/.*TMUX_BUILD=\([0-9.]*\).*/\1/p' "$DIR/bootstrap.sh")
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

NSA=$(mktmpd); ns_box "$NSA" both; ns_run "$NSA" "$NSA/p/bootstrap.sh" "$NSA/plain" --no-sudo
is "--no-sudo: libevent, ncurses and tmux are each built and installed, and no sudo ran" "0|3" \
   "$(grep -cE '^(sudo|apt-get) ' "$NSA/calls")|$(grep -c '^make install' "$NSA/calls")"
is "--no-sudo: libevent is configured static, with no OpenSSL, into the temp dir" \
   "$(ns_want '--prefix=<t>/deps' --disable-shared --enable-static --disable-openssl \
       --disable-samples --disable-libevent-regress)" "$(ns_conf "$NSA" libevent)"
is "--no-sudo: ncurses is configured static, wide, reading the system's terminfo dirs" \
   "$(ns_want '--prefix=<t>/deps' --without-shared --without-cxx --without-cxx-binding \
       --without-ada --without-progs --without-tests --without-manpages --enable-widec \
       --disable-pc-files --with-default-terminfo-dir=/usr/share/terminfo \
       --with-terminfo-dirs=/etc/terminfo:/lib/terminfo:/usr/share/terminfo)" \
   "$(ns_conf "$NSA" ncurses)"
# YACC=true: the 3.8 tarball ships cmd-parse.c newer than cmd-parse.y, so make runs no yacc,
# but configure stops without one. The two library names are the first configure tries, so
# a system libevent or ncurses never wins over the ones just built.
is "--no-sudo: tmux links the two from the temp dir, by the names its configure tries first" \
   "$(ns_want '--prefix=<o>/h/.local' YACC=true 'LIBEVENT_CORE_CFLAGS=-I<t>/deps/include' \
       'LIBEVENT_CORE_LIBS=<t>/deps/lib/libevent_core.a' \
       'LIBTINFOW_CFLAGS=-I<t>/deps/include/ncursesw -I<t>/deps/include' \
       'LIBTINFOW_LIBS=<t>/deps/lib/libncursesw.a')" "$(ns_conf "$NSA" tmux)"

# The real pins: the stub libevent is refused before anything is built or ncurses fetched.
NSB=$(mktmpd); ns_box "$NSB" real; ns_run "$NSB" "$DIR/bootstrap.sh" "$NSB/plain" --no-sudo
is "--no-sudo: a libevent tarball off its pin is refused, says so, and nothing is configured" \
   "1|0|0" "$(grep -cxF "  FAIL:  libevent-$ns_le checksum mismatch -- NOT built" "$NSB/out")|$(
   ns_confs "$NSB")|$(grep -c "ncurses-$ns_nc\.tar\.gz" "$NSB/calls")"
NSC=$(mktmpd); ns_box "$NSC" libevent; ns_run "$NSC" "$NSC/p/bootstrap.sh" "$NSC/plain" --no-sudo
is "--no-sudo: an ncurses tarball off its pin is refused, says so, and nothing is configured" \
   "1|0" "$(grep -cxF "  FAIL:  ncurses-$ns_nc checksum mismatch -- NOT built" "$NSC/out")|$(
   ns_confs "$NSC")"

ns_run "$NSB" "$DIR/bootstrap.sh" "$NSB/plain" --no-sudo --dry-run
is "--no-sudo --dry-run: the build names the two libraries, and no package install" "1|0" \
   "$(grep -c "would: build libevent $ns_le and ncurses $ns_nc" "$NSB/out")|$(
   grep -c 'would: install the tmux build deps' "$NSB/out")"

# The packages step on a PATH with every tool of /usr/bin and /bin but jq (and claude, which no
# row here may reach): jq is missing, and the step names it for the user instead of sudo.
ns_sys=$(mktmpd)
cp -s /usr/bin/* "$ns_sys/" 2>/dev/null
[ /bin -ef /usr/bin ] || cp -sn /bin/* "$ns_sys/" 2>/dev/null
rm -f "$ns_sys/jq" "$ns_sys/claude"
NSD=$(mktmpd); ns_box "$NSD" real; ns_run "$NSD" "$DIR/bootstrap.sh" "$NSD/plain" --no-sudo
unset ns_sys
is "--no-sudo: the packages step names a missing jq for the user, and runs no sudo" "1|0" \
   "$(grep -cxF '  --no-sudo: install by hand: jq' "$NSD/out")|$(grep -c '^sudo ' "$NSD/calls")"

ns_run "$NSB" "$DIR/bootstrap.sh" "$NSB/plain" --help
is "--help names --no-sudo" "1" "$(grep -c -- '--no-sudo' "$NSB/out")"
ns_run "$NSB" "$DIR/bootstrap.sh" "$NSB/plain" --check --no-sudo; ns_rc=$?
is "--check --no-sudo: --check runs alone (exit 2)" "2|1" \
   "$ns_rc|$(grep -cxF -- '--check runs alone' "$NSB/out")"

# Without the flag, a sudo that fails the build's packages gets one note naming --no-sudo.
NSE=$(mktmpd); ns_box "$NSE" real
printf '#!/bin/sh\necho "sudo $*" >> %s\nexit 1\n' "$(tq "$NSE/calls")" > "$NSE/bin/sudo"
ns_run "$NSE" "$DIR/bootstrap.sh" "$NSE/plain"
is "a failed sudo for the build's packages: FAIL, and one note naming --no-sudo" "1|1" \
   "$(grep -cxF '  FAIL:  install the tmux build deps' "$NSE/out")|$(
   grep -c -- '--no-sudo' "$NSE/out")"

# configure splits its flags at a blank, so a temp dir holding one would lose the libraries:
# refused before anything is fetched, naming TMPDIR. The pins match, so only that refuses.
NSF=$(mktmpd); ns_box "$NSF" both; mkdir -p "$NSF/t s"
ns_run "$NSF" "$NSF/p/bootstrap.sh" "$NSF/t s" --no-sudo
is "--no-sudo: a TMPDIR holding a blank is refused, named, and nothing is fetched" "1|0|0" \
   "$(grep -c '^  FAIL:  --no-sudo .*TMPDIR' "$NSF/out")|$(ns_confs "$NSF")|$(
   grep -c "libevent-$ns_le\.tar\.gz" "$NSF/calls")"
unset -f ns_box ns_run ns_want ns_conf ns_confs
unset ns_le ns_nc ns_tv ns_rc NSA NSB NSC NSD NSE NSF
fi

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
promptcount=$(printf '%s\n' "$apafter" | grep -c '\$ *$' || true)
is "the paste never executes (still one prompt, no fresh one after Enter)" \
   "0" "$promptcount"


# group: deliver
echo "== tmux-review --deliver: concurrent deliveries do not cross-wire panes =="
# A second agent pane and a second control pane -- driving both deliveries
# from their OWN panes, fired back-to-back with no sleep between, is the
# shape that raced under the old fixed `-b cockpit-review` buffer name (tmux
# buffers are server-global): B's load-buffer could overwrite A's payload
# before A's paste-buffer -d ran.
AP2=$("$TMUX_REAL" -L "$RDS" split-window -t t -P -F '#{pane_id}' 'exec -a claude bash')
NP2=$("$TMUX_REAL" -L "$RDS" split-window -t t -P -F '#{pane_id}' 'exec bash')
until_out claude "$TMUX_REAL" -L "$RDS" display-message -p -t "$AP2" '#{pane_current_command}'
pane_runs "$RDS" "$NP2" bash bash  # its name reads bash before bash runs (#1079)
# pane_current_command reads claude the moment exec -a runs, before bash has read
# its rc files. A paste that lands before readline is up is echoed by the tty,
# unbracketed, and bash then runs its lines: pane B showed only the prompt and
# the review's first line (#215). The prompt is drawn by readline, so wait for it.
until_cap "$RDS" "$AP2" '*[$#]*'
until_cap "$RDS" "$NP2" '*[$#]*'

ASTORE="$STATE/deliver-race-a-$$"
BSTORE="$STATE/deliver-race-b-$$"
printf '## a.go:1 (+)\n> a\nALPHA-MARKER-CONTENT\n\n' > "$ASTORE"
printf '## b.go:2 (+)\n> b\nBETA-MARKER-CONTENT\n\n' > "$BSTORE"

"$TMUX_REAL" -L "$RDS" send-keys -t "$NP" \
    "$(shq_test "$DIR/scripts/tmux-review") --deliver rd-client $(shq_test "$AP") $(shq_test "$ASTORE")" Enter
"$TMUX_REAL" -L "$RDS" send-keys -t "$NP2" \
    "$(shq_test "$DIR/scripts/tmux-review") --deliver rd-client $(shq_test "$AP2") $(shq_test "$BSTORE")" \
        Enter
# Polled: NP2 is a fresh shell still sourcing its rc files, and a fixed 0.8 s
# read pane B before its delivery had run under a J=12 run (issue #44).
until_cap "$RDS" "$AP" '*ALPHA-MARKER-CONTENT*'
until_cap "$RDS" "$AP2" '*BETA-MARKER-CONTENT*'

raceA=$("$TMUX_REAL" -L "$RDS" capture-pane -p -J -t "$AP")
raceB=$("$TMUX_REAL" -L "$RDS" capture-pane -p -J -t "$AP2")

case "$raceA" in
    *"ALPHA-MARKER-CONTENT"*) ok "pane A gets its own review" ;;
    *) bad "pane A gets its own review" "ALPHA-MARKER-CONTENT" "$raceA" ;;
esac
case "$raceA" in
    *"BETA-MARKER-CONTENT"*) bad "pane A's review is not pane B's" \
         "no BETA-MARKER-CONTENT in pane A" "$raceA" ;;
    *) ok "pane A's review is not pane B's" ;;
esac
case "$raceB" in
    *"BETA-MARKER-CONTENT"*) ok "pane B gets its own review" ;;
    *) bad "pane B gets its own review" "BETA-MARKER-CONTENT" "$raceB" ;;
esac
case "$raceB" in
    *"ALPHA-MARKER-CONTENT"*) bad "pane B's review is not pane A's" \
         "no ALPHA-MARKER-CONTENT in pane B" "$raceB" ;;
    *) ok "pane B's review is not pane A's" ;;
esac

"$TMUX_REAL" -L "$RDS" kill-server >/dev/null 2>&1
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
# deliver()'s shell-side is-agent check is a ~50ms-stale snapshot -- a compose
# re-exec, a wc, an mktemp and a load-buffer sit between it and the paste. Kill
# the agent in that window (a `claude` foreground child exits, the pane's own
# shell is back) and the old unconditional `paste-buffer` landed the review in
# that shell (the hunt reproduced it 6/6): a live, one-Enter-from-running
# command line the reviewer never targeted. The end-to-end transient is
# timing-bound, so this checks the mechanism deterministically: the exact
# load-buffer + atomic if-shell that deliver() now runs, once against the shell
# that outlived the agent and once against a live agent.
if need_tmux "tmux-review --deliver atomic gate"; then :; else
RG="cockpit-rgz-$$"; SOCKS="$SOCKS $RG"
# Both shells start on RGRC (#1183). It records each line bash runs as an unknown command in
# RGD/ran, then holds before readline until a line is pending on the tty: `read -t 0` reads
# nothing. A paste made before the prompt is therefore always made before readline, and runs.
# The hold is bounded at 400 x 0.05 s, 20 s, and decides no row: running out records
# "expired", which a row below reads as red. The last line draws a prompt no paste can echo.
RGD=$(mktmpd); RGRC="$RGD/rc"; : > "$RGD/ran"
{ printf 'RG_D=%s\n' "$(tq "$RGD")"
  printf '%s\n' \
    'command_not_found_handle() { printf "%s\n" "$1" >> "$RG_D/ran"; return 127; }' \
    'rg_end() { printf "end\n" > "$RG_D/end$TMUX_PANE"; }' \
    'i=0; until read -t 0 || [ "$i" -ge 400 ]; do sleep 0.05; i=$((i+1)); done' \
    '[ "$i" -lt 400 ] || echo expired >> "$RG_D/ran"' \
    "PS1='rg-ready\\$ '"
} > "$RGRC"
APG=$("$TMUX_REAL" -L "$RG" -f /dev/null new-session -d -s t -x 100 -y 30 \
    -P -F '#{pane_id}' "exec -a claude bash --rcfile $(tq "$RGRC")" 2>/dev/null)
NPG=$("$TMUX_REAL" -L "$RG" split-window -t t -P -F '#{pane_id}' \
    "exec bash --rcfile $(tq "$RGRC")" 2>/dev/null)
# Each pane by its id, waited for on its process, as in the --deliver block above (#1079).
pane_runs "$RG" "$APG" bash claude --rcfile "$RGRC"
pane_runs "$RG" "$NPG" bash bash --rcfile "$RGRC"
"$TMUX_REAL" -L "$RG" set -g @cockpit_agents_glob \
    '|claude|codex|aider|cursor|opencode|gemini|crush|' >/dev/null 2>&1
# Each shell's own prompt before anything is pasted into it, as the --deliver block waits
# (#215): a paste before readline is up is echoed unbracketed, and bash runs it (#1183).
shell_prompt "$RG" "$APG" '*rg-ready$*'
shell_prompt "$RG" "$NPG" '*rg-ready$*'
gcap() { "$TMUX_REAL" -L "$RG" capture-pane -p -J -t "$1"; }

# The hazard the old code carried: once its stale check had passed, deliver()
# ran a plain `paste-buffer` -- and into a shell that lands.
printf 'HAZARD-MARKER\n' | "$TMUX_REAL" -L "$RG" load-buffer -b rg-hz -
"$TMUX_REAL" -L "$RG" paste-buffer -p -r -d -b rg-hz -t "$NPG"
until_cap "$RG" "$NPG" '*HAZARD-MARKER*'
case "$(gcap "$NPG")" in
    *HAZARD-MARKER*) ok "an unconditional paste into the shell DOES land (the hazard is real)" ;;
    *) bad "an unconditional paste into the shell DOES land (the hazard is real)" \
         "HAZARD-MARKER in the shell" "$(gcap "$NPG")" ;;
esac
# Clear the shell's readline of the pasted-but-unsent hazard line before the
# real assertion, so a later match cannot see it. The sleep stays: a discarded
# readline buffer leaves nothing on screen to poll for.
"$TMUX_REAL" -L "$RG" send-keys -t "$NPG" C-c >/dev/null 2>&1
sleep 0.2

# The gate deliver() actually ships, in one string so this block cannot drift
# from it again: the #{m/i:...} command test AND #{!=:#{@panestate},needs-input},
# joined with #{&&:...} so tmux evaluates BOTH inside the same command-queue
# item as the paste. This block used to hand-build the single-condition form
# under the "byte-for-byte" comment below, which stopped being true the moment
# guard 3 was folded into the format -- and a typo inside the compound would
# evaluate false and silently never deliver, with nothing here to catch it.
RGGATE='#{&&:#{m/i:*|#{pane_current_command}|*,#{@cockpit_agents_glob}},'
RGGATE+='#{!=:#{@panestate},needs-input}}'

# The fix, byte-for-byte as deliver() runs it: stage the buffer, then let tmux
# re-check #{pane_current_command} in the SAME command-queue item as the paste.
# The pane is a shell at paste time -> refused, and the staged buffer dropped.
printf 'RACE-MARKER-CONTENT\n' | "$TMUX_REAL" -L "$RG" load-buffer -b rg-gate -
"$TMUX_REAL" -L "$RG" if-shell -F -t "$NPG" \
    "$RGGATE" \
    "paste-buffer -p -r -d -b rg-gate -t $NPG ; display-message pasted" \
    "delete-buffer -b rg-gate ; display-message 'not delivered'"
# The sleep stays: the assertion is that the marker never reaches the pane, and
# a paste that WOULD have landed needs time on the wire to prove it did not.
sleep 0.3
case "$(gcap "$NPG")" in
    *RACE-MARKER-CONTENT*) bad "the atomic gate refuses the paste into a shell at paste time" \
         "no RACE-MARKER-CONTENT in the shell" "$(gcap "$NPG")" ;;
    *) ok "the atomic gate refuses the paste into a shell at paste time" ;;
esac
if "$TMUX_REAL" -L "$RG" list-buffers 2>/dev/null | grep -q 'rg-gate'; then
    bad "the refused delivery drops its staged buffer" "no rg-gate buffer" "rg-gate still present"
else
    ok "the refused delivery drops its staged buffer"
fi

# The same gated sequence, targeting a live agent, still delivers.
printf 'DELIVERED-MARKER\n' | "$TMUX_REAL" -L "$RG" load-buffer -b rg-ok -
"$TMUX_REAL" -L "$RG" if-shell -F -t "$APG" \
    "$RGGATE" \
    "paste-buffer -p -r -d -b rg-ok -t $APG ; display-message pasted" \
    "delete-buffer -b rg-ok ; display-message 'not delivered'"
until_cap "$RG" "$APG" '*DELIVERED-MARKER*'
case "$(gcap "$APG")" in
    *DELIVERED-MARKER*) ok "the gate still delivers into a pane that is a live agent" ;;
    *) bad "the gate still delivers into a pane that is a live agent" \
         "DELIVERED-MARKER in the agent pane" "$(gcap "$APG")" ;;
esac

# The compound's OTHER arm, which had no coverage anywhere: the pane is still a
# live agent, but it reached needs-input in the same ~50ms window -- guard 3
# passed against a snapshot that is already stale. The paste must not land: a
# permission prompt takes the text into the dialog, where the Enter this script
# tells the human to press becomes a blind approval of whatever the agent asked
# for. @panestate is set on the pane BETWEEN the guard and the gate here, which
# is exactly the race, made deterministic.
"$TMUX_REAL" -L "$RG" set-option -p -t "$APG" @panestate needs-input
printf 'NEEDS-INPUT-MARKER\n' | "$TMUX_REAL" -L "$RG" load-buffer -b rg-ni -
"$TMUX_REAL" -L "$RG" if-shell -F -t "$APG" \
    "$RGGATE" \
    "paste-buffer -p -r -d -b rg-ni -t $APG ; display-message pasted" \
    "delete-buffer -b rg-ni ; display-message 'not delivered'"
# Both arms consume the buffer (paste-buffer -d, or delete-buffer), so its
# disappearance says the queue item RAN without saying which way it went --
# a bounded poll, not a blind wait, and the two assertions below then read a
# settled pane.
for i in $(seq 1 30); do
    "$TMUX_REAL" -L "$RG" list-buffers -F '#{buffer_name}' 2>/dev/null \
        | grep -qxF rg-ni || break
    sleep 0.1
done
case "$(gcap "$APG")" in
    *NEEDS-INPUT-MARKER*) bad "the gate refuses a live agent that reached needs-input" \
         "no NEEDS-INPUT-MARKER in the agent pane" "$(gcap "$APG")" ;;
    *) ok "the gate refuses a live agent that reached needs-input" ;;
esac
if "$TMUX_REAL" -L "$RG" list-buffers -F '#{buffer_name}' 2>/dev/null | grep -qxF rg-ni; then
    bad "the needs-input refusal drops its staged buffer too" "no rg-ni buffer" \
        "rg-ni still present"
else
    ok "the needs-input refusal drops its staged buffer too"
fi
"$TMUX_REAL" -L "$RG" set-option -p -u -t "$APG" @panestate

# B2: the `tmux if-shell` call above returns 0 (the queue accepted it)
# whichever nested branch fired -- so a shell that only inspected THAT exit
# code could not tell a race-refusal from a delivery, and deliver() used to
# fall through with RC=0 either way, silently breaking the exit-1 refusal
# contract every early guard in this same function already honors.
# deliver() now checks the staged buffer's own survival afterward instead:
# the buffer is loaded before the gate runs, and only the DELIVERED branch's
# `paste-buffer -d` consumes it -- so a buffer still present after the call
# returned IS the refusal, readable without re-testing the (already stale)
# pane. rc_from_buffer() below is that check, copied verbatim from deliver().
rc_from_buffer() {
    if "$TMUX_REAL" -L "$RG" list-buffers -F '#{buffer_name}' 2>/dev/null \
         | grep -qxF "$1"; then
        "$TMUX_REAL" -L "$RG" delete-buffer -b "$1" 2>/dev/null
        printf '1\n'; return
    fi
    printf '0\n'
}

# The OLD refused branch deleted the buffer INLINE (the shape deliver() sent
# before this fix) -- by the time the CLI call returns there is nothing left
# to distinguish "refused" from "delivered and consumed", so the RC check
# above reads 0. The hazard is real: this is exactly why deliver() used to
# report a race-refusal as success.
printf 'OLD-RACE\n' | "$TMUX_REAL" -L "$RG" load-buffer -b rg-old -
"$TMUX_REAL" -L "$RG" if-shell -F -t "$NPG" \
    '#{m/i:*|#{pane_current_command}|*,#{@cockpit_agents_glob}}' \
    "paste-buffer -p -r -d -b rg-old -t $NPG ; display-message pasted" \
    "delete-buffer -b rg-old ; display-message 'not delivered'"
is "the old inline delete on refusal hides the refusal from an RC check (the hazard is real)" \
   "0" "$(rc_from_buffer rg-old)"

# The fixed refused branch leaves the buffer for deliver()'s own post-check to
# find and clean up -- the same RC=1 contract the early guards already use.
printf 'NEW-RACE\n' | "$TMUX_REAL" -L "$RG" load-buffer -b rg-new -
"$TMUX_REAL" -L "$RG" if-shell -F -t "$NPG" \
    '#{m/i:*|#{pane_current_command}|*,#{@cockpit_agents_glob}}' \
    "paste-buffer -p -r -d -b rg-new -t $NPG ; display-message pasted" \
    "display-message 'tmux-review: $NPG is no longer an agent — not delivered'"
is "the fixed refused branch's surviving buffer reports the same RC=1 the early guards use" \
   "1" "$(rc_from_buffer rg-new)"
if "$TMUX_REAL" -L "$RG" list-buffers 2>/dev/null | grep -q 'rg-new'; then
    bad "the RC check also cleans up the buffer it found" "no rg-new buffer" "rg-new still present"
else
    ok "the RC check also cleans up the buffer it found"
fi

# A real delivery -- the buffer is consumed, so the same check reports RC=0.
# Seen red once at load 8 (#127) and never reproduced: "1" only says the buffer
# survived. The refusal arm records the command the gate saw, in the same queue
# item, since a read after the client returns can already say claude again.
printf 'NEW-OK\n' | "$TMUX_REAL" -L "$RG" load-buffer -b rg-newok -
"$TMUX_REAL" -L "$RG" if-shell -F -t "$APG" \
    '#{m/i:*|#{pane_current_command}|*,#{@cockpit_agents_glob}}' \
    "paste-buffer -p -r -d -b rg-newok -t $APG ; display-message pasted" \
    "set -p -t $APG -F @rg_seen '#{pane_current_command}' ; \
display-message 'tmux-review: $APG is no longer an agent — not delivered'"
rg_bufs=$("$TMUX_REAL" -L "$RG" list-buffers -F '#{buffer_name}' 2>/dev/null | tr '\n' ' ')
rg_seen=$("$TMUX_REAL" -L "$RG" show -pqv -t "$APG" @rg_seen 2>/dev/null)
rg_cmd=$("$TMUX_REAL" -L "$RG" display -p -t "$APG" '#{pane_current_command}' 2>/dev/null)
rg_scr=$(gcap "$APG" | grep -v "^$" | tail -3)
case "$(rc_from_buffer rg-newok)" in
    0) ok "a real delivery still reports RC=0" ;;
    *) bad "a real delivery still reports RC=0" "0" \
         "1 (buffers [$rg_bufs] pane $APG saw [$rg_seen] now [$rg_cmd] screen [$rg_scr])" ;;
esac

# Every line pasted above stayed in readline: none ran (#1183). C-u drops what readline holds
# and, unlike C-c, sends no signal that could kill the recording child before it writes. Keys
# are read in order, so rg_end runs only after every line queued before it has run.
for rg_p in "$APG" "$NPG"; do
    "$TMUX_REAL" -L "$RG" send-keys -t "$rg_p" C-u rg_end Enter >/dev/null 2>&1
    until_file "$RGD/end$rg_p" end
done
is "no line pasted into either pane ran as a command (#1183)" "" \
   "$(grep -vx expired "$RGD/ran" | tr '\n' ' ')"
is "and each shell's hold ended on input, not on its 20 s bound" 0 \
   "$(grep -cx expired "$RGD/ran")"

"$TMUX_REAL" -L "$RG" kill-server >/dev/null 2>&1
unset rg_p RGD RGRC
fi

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
case "$("$TMUX_REAL" -L "$RK" capture-pane -p -J -t "$RK_AGENT")" in
    *"keep me"*) bad "and nothing was pasted into the needs-input pane" \
         "no review text in the agent pane" \
         "$("$TMUX_REAL" -L "$RK" capture-pane -p -J -t "$RK_AGENT")" ;;
    *) ok "and nothing was pasted into the needs-input pane" ;;
esac

end_block "$RKTMPDIR" -L "$RK"
rm -rf "$RK_DIRTY"
fi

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
rh_queue; rh_run "$RHPAY"
is "a queued review is the additionalContext, verbatim and alone" \
   '{"hookSpecificOutput":{"hookEventName":"Stop","additionalContext":"Code review from the human\n\n## f:1 (+)\n> a\nREVIEW-MARKER"}}' \
   "$(cat "$RHSTATE/out")"
rh_run "$RHPAY"; is "the next Stop hands over nothing (no replay)" "" "$(cat "$RHSTATE/out")"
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

nw() { PATH="$NW/stub:$PATH" HOME="$NW/home" XDG_BIN_HOME="$NW/bin" "$@" -u COCKPIT_TUI_BIN \
        "$NW/p/install.sh" </dev/null 2>&1
}
ss_hook() {                   # <srv|none|log> <scrub> <command...>: a hook, its stdin passed on
    local b=$1 v=$2; shift 2
    (cd "$SSD/cwd" && env -u XDG_STATE_HOME PATH="$SSD/$b-bin:$PATH" HOME="$SSD/home" \
        TMUX="$SSS,1,0" TMUX_PANE="$SSP" COCKPIT_NO_AUTOSTART=1 \
        CLAUDE_CODE_SUBPROCESS_ENV_SCRUB="$v" "$@")
}
echo "== cockpit-tui --json: a tmux call that does not answer in 2 s ends the read (#2364) =="
if need_tmux "cockpit-tui --json tmux wait"; then :; else
# A server with one agent pane, and a COCKPIT_TMUX stand-in that sleeps 10 s for list-panes and
# runs the real tmux for any other call. The read waits 2 s for tmux (TMUX_WAIT), kills the
# stand-in with its group, and fails as for a server that is gone.
XW="cockpit-xw-$$"; SOCKS="$SOCKS $XW"; XWD=$(mktmpd)
cat > "$XWD/tmux" <<XWEOF
#!/bin/sh
case " \$* " in *" list-panes "*)
    sleep 10 & wait; exit 0 ;;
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
"$TMUX_REAL" -L "$XW" kill-server >/dev/null 2>&1
fi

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

echo "== cockpit-board: x asks first, y writes kill %N and its pane and window ids as .expect =="
# The real binary in a real window, with COCKPIT_ACTION as the wrapper sets it:
# the confirm owns the keys (D18), ↵ never sends (D8), and a pane that goes
# while it is open closes it with a note.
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
KA=$(mktmpd)
kb_open "${KBP[0]}" "$KA" || bad "the board opens on the first" "board · 2 agents" "$(kb_cap)"
"$TMUX_REAL" -L "$KB" send-keys -t "$KBW" x
until_cap "$KB" "$KBW" "*kill pane t:1 · claude?*" ||
    bad "x asks, naming the pane" "kill pane t:1 · claude?" "$(kb_cap)"
case "$(kb_cap)" in
    *'y kill   n back   esc back   ? keys   q close'*) \
            ok "x asks, naming the pane, and the bar lists only its keys" ;;
    *) bad "x asks, naming the pane, and the bar lists only its keys" \
            "y kill   n back ..." "$(kb_cap)" ;;
    esac
# ↵ and j do nothing; n goes back with nothing written
"$TMUX_REAL" -L "$KB" send-keys -t "$KBW" Enter j
"$TMUX_REAL" -L "$KB" send-keys -t "$KBW" n
until_cap "$KB" "$KBW" '*x kill*' || bad "n goes back to the board" "the board's bar" "$(kb_cap)"
is "↵ sends nothing and n backs out: no action, no .expect" "open  " \
   "$("$TMUX_REAL" -L "$KB" list-panes -a -F '#{pane_id}' | grep -qx "$KBW" &&
       printf open) $(cat "$KA/act" 2>/dev/null) $(cat "$KA/act.expect" 2>/dev/null)"
"$TMUX_REAL" -L "$KB" send-keys -t "$KBW" x
until_cap "$KB" "$KBW" "*kill pane t:1 · claude?*"
"$TMUX_REAL" -L "$KB" send-keys -t "$KBW" y
kb_gone "$KBW" || bad "y closes the board" "the window closes" "$(kb_cap)"
is "y writes kill %N" "kill ${KBP[0]}" "$(cat "$KA/act" 2>/dev/null)"
KBW0=$("$TMUX_REAL" -L "$KB" display -p -t "${KBP[0]}" '#{window_id}')
KBW1=$("$TMUX_REAL" -L "$KB" display -p -t "${KBP[1]}" '#{window_id}')
is "and the pane and its window id, not the shared name, as .expect, 0600" "${KBP[0]} $KBW0 600" \
    "$(cat "$KA/act.expect" 2>/dev/null) $(stat -c %a "$KA/act.expect" 2>/dev/null)"
is "and no .yes, as a kill's yes covers nothing past its action line (#2673)" "no" \
    "$([ -e "$KA/act.yes" ] && echo yes || echo no)"
is "which tells it from the other window named claude" "yes" \
    "$([ -n "$KBW0" ] && [ "$KBW0" != "$KBW1" ] && echo yes)"
is "and the board killed nothing itself" "${KBP[0]}" \
    "$("$TMUX_REAL" -L "$KB" list-panes -a -F '#{pane_id}' | grep -x "${KBP[0]}")"

# #288: R is no longer a board key: it writes nothing, and q then closes
KR=$(mktmpd)
kb_open "${KBP[1]}" "$KR"
"$TMUX_REAL" -L "$KB" send-keys -t "$KBW" R q
kb_gone "$KBW" || bad "q closes the board after R" "the window closes" "$(kb_cap)"
is "R writes no action and no .expect" " no" \
   "$(cat "$KR/act" 2>/dev/null) $([ -e "$KR/act.expect" ] && echo yes || echo no)"

# the target goes while it is asked about: the confirm closes with a ✕ note
KG=$(mktmpd)
kb_open "${KBP[1]}" "$KG"
"$TMUX_REAL" -L "$KB" send-keys -t "$KBW" x
until_cap "$KB" "$KBW" "*kill pane t:2 · claude?*" ||
    bad "x asks about the second" "kill pane t:2 · claude?" "$(kb_cap)"
"$TMUX_REAL" -L "$KB" kill-pane -t "${KBP[1]}" >/dev/null 2>&1
until_cap "$KB" "$KBW" '*nothing done: t:2 is gone, kill not sent*' ||
    bad "a gone target closes the confirm with a note" "the ✕ note" "$(kb_cap)"
case "$(kb_cap)" in
    *'kill pane'*) bad "a gone target closes the confirm with a note" "no confirm" "$(kb_cap)" ;;
    *) ok "a gone target closes the confirm with a note" ;; esac
"$TMUX_REAL" -L "$KB" send-keys -t "$KBW" q
kb_gone "$KBW"
is "and nothing was written" "" "$(cat "$KG/act" 2>/dev/null)$(cat "$KG/act.expect" 2>/dev/null)"
"$TMUX_REAL" -L "$KB" kill-server >/dev/null 2>&1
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

pn_go 'exec cat' 'say hi' || bad "the panel reaches its result view (send)" "i insert" "$(pn_cap)"
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" s
until_cap "$PN" "$PNB" '*confirm*'
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" Enter
pn_gone "$PNB"
until_cap "$PN" "$PNA" '*panel says hi*panel says hi*'
is "s, after its confirm, sends the answer and presses Enter" "2" \
    "$(pn_count "$PNA" 'panel says hi')"

printf '<text>ab\033[31mcd\007ef</text>' > "$PND/reply"
pn_go 'exec cat' 'colour' || bad "the panel reaches its result view (colour)" "i insert" "$(pn_cap)"
"$TMUX_REAL" -L "$PN" send-keys -t "$PNB" i
pn_gone "$PNB"
until_cap "$PN" "$PNA" '*cdef*'
# An ESC that got through would echo as ^[ and the BEL would vanish silently.
is "control characters never reach the pane" "ab[31mcdef" \
   "$("$TMUX_REAL" -L "$PN" capture-pane -p -t "$PNA" | grep -F cdef)"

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
cat > "$PND/p/bin/cockpit-tui" <<PNSTUB
#!/bin/sh
[ "\$1" = --version ] && { echo "cockpit-tui 9.9.9"; exit 0; }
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
# --ask (#365): the first run opens on the viewer's question; a run after an
# action goes back with --resume alone; anything but two line numbers a <= b is refused
# <args after -p %5> -> the binary's argv, one run a line, and the exit code
is "a line for another pane than the one opened on pastes nothing" "" "$(pact 'paste %9' hi)"
# The path is cut out of each run's line before the lines are joined: cut after, the greedy
# pattern would take every run between the first --resume and the last /resume (#1076).
fi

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
aswwhy="cockpit-tui: accounts: $aswr is running a turn:"
is "accounts switch leaves a pane that is running a turn (#1725)" \
    "$aswwhy switch it once it is done" "$(asw_run "$aswr")"
# #1817: the done pane's claude has not loaded the account mod, so the switch restarts it, and its
# last line says so.
is "a pane whose claude has not loaded the account mod restarts, and stderr says why (#1817)" \
    "cockpit: checking the login of 3 (up to 10 s)
cockpit-tui: accounts: $aswp restarts under 3, not through the account mod: its claude has not loaded the account mod" \
    "$(asw_run "$aswp")"
until_file "$aswd/out" '?*'
is "the switch runs a new claude under 3, in the pane's folder, with no login variable (#1725)" \
    "$aswh/.claude-3|$aswf||none" "$(cat "$aswd/out" 2>/dev/null)"
is "the switched pane keeps its id, and no pane is added (#1725)" "$aswp $aswr" \
    "$("$TMUX_REAL" -L "$ASW" list-panes -a -F '#{pane_id}' 2>/dev/null | paste -sd' ')"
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
# #2673: auto mode restarts a pane only while its draft mark, which the account mod writes, reads
# 0 for the claude the pane runs, its @cockpit_claude_pid 7:7, and its turn is over, all read in the
# restart's own tmux call. The pane is the done claude on 3 as above, its mark 1 (a prompt being
# typed), unset (a claude without the mod's mark), 0 for another claude (one the pane no longer
# runs), or 0 with a tmux on COCKPIT_TMUX that writes ASW_FO as ASW_FV right before the call that
# would restart it: a mark of 1, as a key pressed after a check made before that call, or a
# @panestate running, as a prompt sent then. Each pane keeps its process, and the log's last line
# says why.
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
# The draft gate left auto mode's spent mark on the pane. The hand switch below starts from a pane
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
aswsid=3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5e
aswcut="$aswh/.claude/projects/-w/s1.jsonl"
is "#2673: a hand switch restarts no pane whose draft mark reads 1 and says how to restart it anyway" \
    "kept|rc=1|cockpit-tui: accounts: $aswp was not restarted: it holds unsent or queued text, and a restart loses any such text: pass --yes=text to restart it anyway" \
    "$(asw_hand '1 7:7')"
end_block "$aswd" -L "$ASW"
unset -f asw_run asw_draft asw_mark asw_kept asw_hand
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
mv "$amstok.away" "$amstok"
# <reason>: agent-state sub-end at the pane's SessionEnd for that reason, as its claude's hook runs it
# #2290: agent-state session at the claude's SessionStart, with the claude's CLAUDE_PID, as Claude
# Code runs its hook, names it in @cockpit_claude_pid. account-mod loaded names the claude by the
# CLAUDE_PID the mod hands it from hookEnv, the same process (#2646).
rm -f "$amsd/auth.out"
end_block "$amsd" -L "$AMS"
unset -f ams_proc ams_done ams_run ams_pid ams_bill ams_board ams_board_gone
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
mkdir -p "$tkcd/h/.claude" "$tkcd/h/.claude-2"
# <config folder> <account> <input>: the input piped to accounts token, its stdout and stderr, then
# |rc=<its exit>
tkc_run() {
    local out rc
    out=$( (umask 022; feed "$3" env HOME="$tkcd/h" XDG_CONFIG_HOME="$1" \
        "$COCKPIT_TUI_BIN" accounts token "$2") 2>&1)
    rc=$?
    printf '%s|rc=%s' "$out" "$rc"
}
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
unset tkcd tkcn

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

av_pub() { av_tm show-option -gqv @cockpit_poll_pid; }
av_pub() { av_tm show-option -gqv @cockpit_poll_pid; }
av_pub() { av_tm show-option -gqv @cockpit_poll_pid; }
av_runs() { grep -c '^-u run-shell -b ' "$AVLOG"; }
av_published() {
    local p; p=$(av_pub)
    [ -n "$p" ] && [ "$(cat "/proc/$p/comm" 2>/dev/null)" = cockpit-poll ]
}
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

lb() { PATH="$LBD/bin:$PATH" env -u TMUX -u TMUX_PANE "$@"; }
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
    # the second run's argv is `board --select %N --note <file>` and then the note
    sed -n '3,$p' "$KD/bargv"
}

V=$(kv_win vic-one); VW=$(kv_id "$V")
KVNOTE="✓ cockpit: killed lbl${V#%}"
is "kill %N with the shown pane and window ids kills the pane; the ✓ note names its label" \
    "$KVNOTE" "$(kv_run "kill $V" "$V $VW")"

# Two windows with one name, a pane moved from the first into the second between
# the confirm and the verb: the id the human confirmed no longer holds the pane,
# and the other window of that name must not die in its place.
A=$(kv_win claude); AW=$(kv_id "$A")
B=$(kv_win claude)
"$TMUX_REAL" -L "$KV" join-pane -d -s "$A" -t "$B"
case "$(kv_run "kill $A" "$A $AW")" in
    "✕ cockpit: not killed: lbl${A#%} is not in the window you confirmed") \
            ok "a pane moved into a window of the same name is refused, naming it by its label" ;;
    *) bad "a pane moved into a window of the same name is refused, naming it by its label" \
            "✕ cockpit: not killed: lbl${A#%} is not in the window you confirmed" \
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
qb_tm set -g @cockpit_glyphs ascii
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
"$TMUX_REAL" -L "$SVS" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$SVO" kill-server >/dev/null 2>&1

sv_server b3; SVD=$(mktmpd)
sv_tm "$SVD" --; sv_cap '*session>*3 sessions*'
sv_key g a m m a; sv_cap '*1/1 of 3*'; sv_key C-x; sv_cap '*kill gamma?*'; sv_key C-x
until_out 'alpha beta ' sv_names
is "^X twice kills the session through tm" "alpha beta " "$(sv_names)"
"$TMUX_REAL" -L "$SVS" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$SVO" kill-server >/dev/null 2>&1

sv_server b4; SVD=$(mktmpd)
sv_tm "$SVD" --; sv_cap '*session>*3 sessions*'
sv_key g a m m a; sv_cap '*1/1 of 3*'; sv_key F2; sv_cap '*rename> gamma*'
sv_key BSpace BSpace BSpace BSpace BSpace d e l t a Enter
until_out 'alpha beta delta ' sv_names
is "F2 renames the session through tm" "alpha beta delta " "$(sv_names)"
"$TMUX_REAL" -L "$SVS" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$SVO" kill-server >/dev/null 2>&1
fi

echo "== tm sessions picker: tm re-checks the id and the name before it acts (#245) =="
# A stand-in picker writes the action and, when asked, renames the session
# between the print and tm's act: the window a person's ^X ^X can lose.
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

svrun SV_LINE="kill-session $SVG" SV_EXPECT=gamma
is "the same kill with the name unchanged goes through" "alpha beta " "$(sv_names)"
"$TMUX_REAL" -L "$SVS" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$SVO" kill-server >/dev/null 2>&1
fi

svrun() {
    mkdir -p "$SVD/tmp"; sv_tm "$SVD" TMPDIR="$SVD/tmp" COCKPIT_TUI_BIN="$SVD/picker" \
        SV_ONCE="$SVD/once" SV_TMUX="$TMUX_REAL" SV_SOCK="$SVS" SV_ARGS="$SVD/args" "$@" --
    until_file "$SVD/rc" '?*'
    rm -f "$SVD/once"
}
echo "== revdiff: the doctor grades it and bootstrap.sh fetches it, verified =="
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
# A function, not a string: a path with a space in TMUX_TMPDIR stays one argument (#818).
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

echo "== tmux-branch (#246): the popup's keys switch, track, create and refuse =="
if need_tmux "branch popup keys"; then :; else
BRR=$(mktmpd); BRM=$(mktmpd); br_repo "$BRR" "$BRM"
BRS="cockpit-br246-$$"; SOCKS="$SOCKS $BRS"
"$TMUX_REAL" -L "$BRS" -f /dev/null new-session -d -s t -x 100 -y 30 \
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
"$TMUX_REAL" -L "$BRO" kill-server >/dev/null 2>&1
"$TMUX_REAL" -L "$BRS" kill-server >/dev/null 2>&1
rm -rf "$BRR" "$BRM"
fi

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
rm -rf "$FED"
fi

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
sc_raw() { ( cd "$SCD" &&
        env -u CLAUDE_CONFIG_DIR HOME="$SCH" TMUX="$SCTM" \
            "$DIR/scripts/agent-state" session "$SCP" )
}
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
# Control: the plant fires when git runs unguarded, so the absences below mean something.
command git -C "$GD/r" add -A >/dev/null 2>&1
is "control: unguarded git add fires the plant" "yes" "$([ -e "$GD/PWNED" ] && echo yes)"
command git -C "$GD/r" read-tree --empty; rm -f "$GD/PWNED"
mkdir -p "$RFSESS"; : > "$RFSESS/comments.md"
rf "$DIR/scripts/tmux-review" --loop "$GD/r" "$RFSESS/comments.md" >"$GD/loop.out" 2>&1 </dev/null
rf "$DIR/scripts/tmux-review" --request "$RFP" >"$GD/req.out" 2>"$GD/req.err" </dev/null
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
    for k in review snb sne nb ne fleet cells; do a+=(\; set -g "@cockpit_fmt_$k" ''); done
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
# Each case's error names the exit hook_run got from it.
for hr_c in 'one:1:exits 1' \
        'killed:137:is killed (137)' \
        'missing:127:is missing (127)'; do
    hr_r=${hr_c#*:}
    is "a binary that ${hr_r#*:}: status 1, no stdout, one error shown" "1 0 1 exited ${hr_r%%:*}" \
        "$(hr "$HRD/fake/${hr_c%%:*}" "$HRD/pay") $(grep -o 'exited [0-9]*' "$HRD/tmux.log")"
done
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
unset -f hr hr_odd hr_closed
unset hr_r hr_f hr_t hr_vh hr_rc

echo "== poller: a pane on another CLAUDE_CONFIG_DIR is polled against that dir (#194) =="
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

wr_run() {                    # <script> <args...>: one run from $WR, tui.args and title reset
    rm -f "$WR/tui.args" "$WR/title"
    ( cd "$WR" && env PATH="$WR/bin:$PATH" COCKPIT_TUI_BIN="$WR/bin/cockpit-tui" \
        TMUX="$WRSOCK,0,0" timeout 20 "$DIR/scripts/$1" "${@:2}" </dev/null >/dev/null 2>&1 )
}