#!/usr/bin/env bash
# The canary of #2119: a release build of cockpit-tui must catch a hook plugin's panic. The
# hook-canary feature puts a plugin first whose on() panics on every SubagentStart. With TMUX
# unset and a scratch state folder, the binary's hook sub-start and scripts/agent-state sub-start
# on that binary must each exit 0 and print nothing: the fault is the trace's alone. Both
# must still write the subagent log's start row, and leave one trace line with the canary's panic
# and the subagent log's write (#2119). One more call of the binary, in
# pane %5 with a payload cut at its bound, must leave a line that names the pane and the cut: no
# cargo test row feeds the binary a payload cut at its bound, so none reads a cut line. Only a
# profile that unwinds can catch the panic, and the test profile always unwinds, so no cargo test
# row sees it. The build goes to hook-canary under CARGO_TARGET_DIR, or under tui/target when
# that is unset, and installs nothing. Run from make tui-test, last, in the same environment as its
# other lines.
# Usage: tests/tui-hook-canary.sh
set -u
top=$(cd "$(dirname "$0")/.." && pwd) || exit 1
st=''
# The scratch folder goes on every exit path, a failed build included. HUP, INT and TERM are
# trapped too, as tests/clean-run.sh traps them (#1127).
thc_clean() { trap '' HUP INT TERM; [ -z "$st" ] || rm -rf -- "$st"; }
thc_sig() { trap '' HUP INT TERM; exit $((128 + $1)); }
trap thc_clean EXIT
trap 'thc_sig 1' HUP; trap 'thc_sig 2' INT; trap 'thc_sig 15' TERM
st=$(mktemp -d) || exit 1
fail() { echo "tui-hook-canary: $*" >&2; exit 1; }
# shellcheck source=../scripts/lib/cargo-build.sh
. "$top/scripts/lib/cargo-build.sh" || fail "scripts/lib/cargo-build.sh did not load"
exe=$(export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$top/tui/target}/hook-canary"
    cargo_build_exe "$top/tui/Cargo.toml" --features hook-canary 2> "$st/build.log") || {
    tail -n 20 "$st/build.log" >&2
    fail "the release build with --features hook-canary failed"
}
# HOOK_ABI, the number the scripts call the hook with. With COCKPIT_TUI_BIN absolute, lib/tui.sh
# runs nothing as it loads.
COCKPIT_TUI_BIN=$exe
# shellcheck source=../scripts/lib/tui.sh
. "$top/scripts/lib/tui.sh" || fail "scripts/lib/tui.sh did not load"
sid=3fd5f063-a82e-4ed9-9645-b1d2864fe1a3
pay='{"session_id":"'"$sid"'","agent_id":"a1"}'
# start_row <state folder>: the subagent log's row for the session, its kind and agent
start_row() { cut -f2,3 "$1/tmux-cockpit/subs/$sid.log" 2> /dev/null | tr '\t' ' '; }
# trace <state folder>: the session's trace file, which must hold one line, matched whole by tre:
# the canary's panic with its place in src/, then the subagent log's subs/ write, then pane-state's
# entry, which holds SubagentStart's grant and plans nothing with no pane to write on (#2112). The
# line names no pane, prompt or tool, and no tmux call (#2119).
trace() { cat "$1/tmux-cockpit/trace/$sid.jsonl" 2> /dev/null; }
# The trace schema holds the one version number; the line must carry it.
tv=$(sed -n 's/^ *"schema_version": { "const": \([0-9][0-9]*\) },$/\1/p' "$top/contracts/trace-line.schema.json")
[ -n "$tv" ] || fail "contracts/trace-line.schema.json gave no schema_version const"
tre='^\{"schema_version":'"$tv"',"at":"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z",'
tre+='"session":"'"${sid//-/}"'","event":"SubagentStart","cut":false,"us":[0-9]+,'
tre+='"tmux_calls":0,"plugins":\[\{"name":"canary","us":[0-9]+,"effects":\[\],"dropped":\[\],'
tre+='"fault":\{"kind":"panic","at":"src/hook/plugins/canary\.rs:[0-9]+:[0-9]+"\}\},'
tre+='\{"name":"subagent-log","us":[0-9]+,"effects":\["subs"\],"dropped":\[\]\},'
tre+='\{"name":"pane-state","us":[0-9]+,"effects":\[\],"dropped":\[\]\}\]\}$'
# Under the env scrub, agent-state reads the state folder from a tmux server: none here.
run() { env -u TMUX -u TMUX_PANE -u CLAUDE_CODE_SUBPROCESS_ENV_SCRUB "$@"; }

err=$(printf '%s\n' "$pay" | run XDG_STATE_HOME="$st/a" "$exe" hook --abi "$HOOK_ABI" sub-start \
    2>&1 > "$st/a.out")
rc=$?
[ "$rc" = 0 ] ||
    fail "the binary exited $rc, want 0 (134 is SIGABRT: the release profile aborts): $err"
[ ! -s "$st/a.out" ] || fail "the binary printed on stdout: $(cat "$st/a.out")"
[ -z "$err" ] || fail "the binary's stderr is [$err], want none: the canary's fault is the trace's"
row=$(start_row "$st/a")
[ "$row" = "start a1" ] || fail "the binary wrote [$row] to subs/$sid.log, want start a1"
line=$(trace "$st/a")
[[ $line =~ $tre ]] || fail "the binary left [$line] in trace/$sid.jsonl, want the canary's"

# The binary again in pane %5, TMUX still unset, so it reads no @cockpit_trace, on a payload of
# input::MAX bytes, 262144 (tui/src/hook/input.rs), with nothing left in the pipe. Its one value
# runs past the bound: the ids first, then a string member padded to the bound with no closing
# quote or brace. So the read stops at the bound with the value cut, and the walk still finds the
# ids. A whole value with blanks after it is no cut: the read drops the blanks (#2340). Its line
# must name the pane and the cut, and match tre with those two keys.
cut_pre='{"session_id":"'"$sid"'","agent_id":"a1","pad":"'
err=$({ printf '%s' "$cut_pre"; head -c $((262144 - ${#cut_pre})) /dev/zero | tr '\0' x; } |
    run TMUX_PANE=%5 XDG_STATE_HOME="$st/c" "$exe" hook --abi "$HOOK_ABI" sub-start \
    2>&1 > /dev/null)
rc=$?
[ "$rc" = 0 ] || fail "the binary in pane %5 on a cut payload exited $rc, want 0: $err"
line=$(trace "$st/c")
[[ $line == *'"pane":"%5",'* ]] ||
    fail "the binary in pane %5 left [$line] in trace/$sid.jsonl, want the pane %5"
[[ $line == *'"cut":true,'* ]] ||
    fail "the binary on a payload cut at its bound left [$line] in trace/$sid.jsonl, want cut true"
tpc=${tre/'","event":'/'","pane":"%5","event":'}
tpc=${tpc/'"cut":false'/'"cut":true'}
[[ $line =~ $tpc ]] ||
    fail "the binary's cut call in pane %5 left [$line] in trace/$sid.jsonl, want the canary's"

out=$(printf '%s\n' "$pay" | run XDG_STATE_HOME="$st/b" COCKPIT_TUI_BIN="$exe" \
    "$top/scripts/agent-state" sub-start 2>&1)
rc=$?
[ "$rc" = 0 ] && [ -z "$out" ] ||
    fail "scripts/agent-state sub-start exited $rc and printed [$out], want 0 and nothing"
row=$(start_row "$st/b")
[ "$row" = "start a1" ] || fail "scripts/agent-state wrote [$row] to subs/$sid.log, want start a1"
line=$(trace "$st/b")
[[ $line =~ $tre ]] ||
    fail "scripts/agent-state left [$line] in trace/$sid.jsonl, want the canary's"
echo "tui-hook-canary: a release build caught the canary plugin's panic"
