#!/usr/bin/env bash
# Sourced, never run. Claude Code's config dir, where it keeps settings.json, skills/, plugins/
# and projects/ (#1425), the jq defs that say what in that settings.json is cockpit's (#1813,
# #1740), and ch_jq and claude_hooks_read, which run them over it. install.sh, bootstrap.sh
# and cockpit.tmux source it. claude_cfg_dir and claude_here are builtins only and bash 3.2 safe.

# CLAUDE_CONFIG_DIR when set and not empty, else ~/.claude: Claude Code's own documented
# default (https://code.claude.com/docs/en/env-vars). Sets claude_cfg; 1 when neither names one.
claude_cfg_dir() {
    claude_cfg=${CLAUDE_CONFIG_DIR:-${HOME:+$HOME/.claude}}
    [ -n "$claude_cfg" ]
}

# resolve_link <path>: the path with each link of its chain followed and its parent resolved by
# cd -P, for install.sh's settings.json writes and claude_accounts. readlink -f is GNU-only, so the
# chain is resolved by hand. At most 40 links, as the kernel follows: 1 and no output for a cycle
# or a longer chain (#1288).
resolve_link() {
    local p="$1" d b n=0
    while [ -L "$p" ]; do
        [ "$((n += 1))" -le 40 ] || return 1
        d=$(dirname "$p"); b=$(readlink "$p")
        case "$b" in /*) p="$b" ;; *) p="$d/$b" ;; esac
    done
    printf '%s/%s\n' "$(cd -P "$(dirname "$p")" && pwd)" "$(basename "$p")"
}

# claude_accounts <tui>: the account folders other than claude_cfg, as claude_cfg_dir sets it, for
# install.sh --check's hooks/<name> rows and the load's hooks hint (cockpit.tmux's lh_accounts,
# #2062). Which ~/.claude-<name> folders are accounts is the board's rule (data::accounts::find), so
# this asks <tui>, cockpit-tui, for its `accounts dirs` list, "<name><tab><folder>" a line, and
# never lists HOME itself. The call has TUI_BOUND seconds, through bound (lib/tui.sh and
# lib/bound.sh, which install.sh and cockpit.tmux load first), as tui_check's --version,
# hook_abi_ok's hook --abi and the doctor's layout every have (#2666): a list with no answer by
# then ends with timeout's 124, which accounts_unread words. It sets ca_names and ca_dirs, arrays
# in the list's order, each folder as the board printed it, resolved. The account whose
# folder is claude_cfg, both resolved by resolve_link, is left out: that folder is read once. A
# missing claude_cfg still resolves, by its parent, and matches no folder the board lists.
# resolve_link gives a folder that is there the path the board's realpath(3), Rust's
# fs::canonicalize, gives it: every link followed, a link as the last part too. It enters only
# the parent, so a folder this user cannot search still matches. An empty list is one empty line
# to the loop, and a line with no name is skipped. ca_rc is the board's exit, and on one that is
# not 0 ca_out is all it printed, its stdout and stderr together, as a failed list prints nothing
# on stdout, and ca_said its last line. Returns ca_rc.
# shellcheck disable=SC2034  # install.sh reads the ca_ globals
claude_accounts() {
    local out name dir me
    ca_names=() ca_dirs=() ca_said='' ca_out=''
    me=$(resolve_link "$claude_cfg" 2>/dev/null)
    out=$(bound "$TUI_BOUND" "$1" accounts dirs 2>&1)
    ca_rc=$?
    if [ "$ca_rc" -ne 0 ]; then
        ca_out=$out
        ca_said=${out##*$'\n'}
        return "$ca_rc"
    fi
    while IFS=$'\t' read -r name dir; do
        [ -n "$name" ] || continue
        [ "$(resolve_link "$dir" 2>/dev/null)" = "$me" ] && continue
        ca_names+=("$name")
        ca_dirs+=("$dir")
    done <<< "$out"
    return 0
}

# accounts_unread: after a claude_accounts that failed, 0 with REPLY the words when the list was
# not given for a reason the board's own line would mislead about, the same for install.sh
# --check's hooks/accounts row and the load's hint (#2062). A board that meets TUI_MIN but has no
# accounts dirs answers with accounts' usage, which tui_stale reads as an older board's: REPLY is
# stale_fix's line. Only --check meets that board, as a load holds any board off the hook ABI. A
# list with no answer within TUI_BOUND (bound's 124) is no sign of an old board: the list reads
# HOME and each account folder, so a slow or stuck drive under them holds it, and REPLY says so
# in folder_silent's words with no rebuild, as the load's layout pinned line names the saves
# folder (#2666). 1 for any other failure, which the caller gives in the board's words.
accounts_unread() {
    if tui_stale "$ca_rc" /dev/stdin <<< "$ca_out"; then
        stale_fix
    elif [ "$ca_rc" = 124 ]; then
        folder_silent them "$TUI_BOUND"
        REPLY="$REPLY: once their drive answers, install.sh --check reads them"
    else
        return 1
    fi
}

# Claude Code is in use: claude_cfg_dir names a dir that is there. install.sh's --check rows and
# skills links, bootstrap.sh's hooks step and cockpit.tmux's hooks hint ask it.
claude_here() {
    claude_cfg_dir && [ -d "$claude_cfg" ]
}

# cockpit's own root in a command: the shipped ${TMUX_COCKPIT_DIR:-...} form (as a regex)
# or this checkout's path, so a foreign .../scripts/review-gate is never ours.
# shellcheck disable=SC2034  # install.sh hands it to jq
pre='\$\{TMUX_COCKPIT_DIR:-\$HOME/\.tmux/plugins/tmux-cockpit\}'
# The jq defs that say what in a settings.json is cockpit's, one copy (#1813, #1740): install.sh's
# --hooks, its removal and --check's statusLine row start a jq program with them and pass $pre and
# $dir. esc escapes a path for a regex. root is cockpit's root as a command spells it, maybe in
# quotes: $pre or this checkout. runs tests a hook's command, and ours its tail after root. mine is
# a hook command of cockpit's: one of this plugin's scripts at root, or the unslop skill's jq line,
# anchored at both ends. sl_state is the statusLine: none, ours (scripts/agent-context at root,
# matched whole, as a hook's command is), wrapped or theirs. A wrapped one is the user's own that
# install.sh --hooks --wrap-statusline runs after agent-context --pass (#2115): wrap_head, the
# user's command byte for byte, then a last line wrap_tail. The outer group's fd 4 is the real
# stdout, and agent-context gets it as fd 3 for the job marker (#2255); the pipe's exit status is
# the user's command's. wrap($head) makes it, with the example's command as $head, and wrap_inner
# gives the user's command back. hooks_at(f) gives the hooks of a
# settings.json under the events f picks, through the shapes Claude Code runs only: hooks an object,
# an event a list of entries, an entry's hooks a list of objects. unroot puts root, wherever a
# command spells it, as a NUL, which no command a shell runs holds, so a command reads the same at
# the shipped root and the checkout's. cmds($e) is the file's commands under $e, unrooted.
# example_ok is an example sound enough to compare with, in the shapes hooks_at reads: hooks an
# object, each event a list, each entry's hooks a list, each hook a command string, and one hook at
# least. Any other shape is false, but an entry or a hook that is no object and not null is a jq
# error, which every caller reads as not sound. lacks errors on such an example. lacks($ex) gives,
# sorted, each event of the example $ex with a command the file does not hold under that event.
# Matchers are not compared, and lacks prints event names only, so the NUL never leaves jq.
# --check's hooks row counts the hooks of hooks_at that mine names and retired does not, and names
# the events lacks gives (#1740). retired($e) is a hook of cockpit's under event $e whose line a
# release took out of the example (#2112): install.sh --hooks strips it, and --check's hooks row and
# the load's hooks hint name each one still installed (olds), as the event and the command's tail
# after scripts/. Each PR that takes a line out adds it here, under its own event. The list starts
# with TeammateIdle's agent-state wake, which the pane-state plugin under sub-idle took over, then
# UserPromptSubmit's, SubagentStart's and PreToolUse's agent-state running, which it took over under
# session, sub-start and pre-tool. agent-state running is retired under every event since post-tool
# took PostToolUse's, and so is PostToolUse's sub-taskstop, whose TaskStop row post-tool writes.
# agent-state done is retired under every event since the pane-state plugin under sub-reconcile took
# Stop's turn end, and agent-state off since the pane-state plugin took SessionStart's under session
# and SessionEnd's under sub-end. review-gate is retired under Stop since the review-gate plugin
# under sub-reconcile took its concession, rewake cap and queued review, and its script is
# --concede alone, no hook (#2112); mine still names it, so --uninstall --hooks takes it out. The
# wake, sub-taskstop and review-gate entries keep their event, so the walk keeps each hook's event.
# short($e) holds for SessionEnd's sub-end with no timeout or one under the example's 15 s, which
# Claude Code's 1.5 s SessionEnd budget can cancel before its write (#2711): retired too, so
# --hooks puts the example's line in its place, and olds says which of the two it is. So is
# PermissionRequest's needs-input under the example's 3600 s, or with none, which is 600 s: it waits
# that long for the board's answer (#1507). short($e) gives the seconds such a line lacks.
# each_hook is each hook of hooks_at with its event, {e, h}: olds and ch_n's count walk with it.
# one_value is the file's one JSON value. jq runs a filter once for each value its inputs hold, so
# a settings.json of two would be read as its first. Under -n jq reads nothing itself, and inputs
# gives every value left (https://jqlang.org/manual/, "--null-input" and "input, inputs"). A count
# other than one stops the run with halt_error(6), which sets jq's exit status to 6
# (https://jqlang.org/manual/, "halt_error"): an exit jq gives for nothing of its own. On jq 1.8.1
# a filter it rejects exits 3, a file it cannot open 2 and a file with no JSON 5, which inputs
# raises as an error, so a caller tells 6 from each. Both builtins are in jq 1.6 and later.
# ch_jq's two reads start with it, and no other filter here reads settings.json (#2035).
# shellcheck disable=SC2034  # install.sh's jq programs start with it
ours_jq='def esc: gsub("(?<c>[.\\[\\]()*+?{}|^$\\\\])"; "\\\(.c)");
def root: "\"?(" + $pre + "|" + ($dir | esc) + ")\"?";
def runs($re): (.command // "") | test($re);
def ours($tail): runs("^" + root + $tail);
def mine: ours("/scripts/(agent-state( [a-z-]+)?|review-gate|worktree-(create|remove))$")
    or runs("^jq -Rs .* " + root + "/skills/unslop/SKILL\\.md 2>/dev/null$");
def short($e): (if $e == "SessionEnd" and ours("/scripts/agent-state sub-end$") then 15
    elif $e == "PermissionRequest" and ours("/scripts/agent-state needs-input$") then 3600
    else 0 end) as $s | select((.timeout // 0) < $s) | $s;
def retired($e): ($e == "TeammateIdle" and ours("/scripts/agent-state wake$"))
    or ours("/scripts/agent-state running$")
    or ours("/scripts/agent-state done$")
    or ours("/scripts/agent-state off$")
    or ($e == "PostToolUse" and ours("/scripts/agent-state sub-taskstop$"))
    or ($e == "Stop" and ours("/scripts/review-gate$"))
    or ([short($e)] != []);
def hooks_at(f): objects | .hooks | objects | f | arrays | .[] | objects | .hooks | arrays | .[]
    | objects;
def each_hook: . as $s | objects | .hooks | objects | keys[] as $e | $s | hooks_at(.[$e]) | {e: $e, h: .};
def unroot: gsub(root; "\u0000");
def cmds($e): [hooks_at(.[$e]) | .command | strings | unroot];
def olds: [each_hook as {e: $e, h: $h} | $h | select([retired($e)?] == [true])
    | $e + " " + (.command | sub(".*/scripts/"; ""))
      + (([short($e)] | first) as $s | if $s == null then "" elif .timeout == null then " with no timeout"
         else " with a timeout under \($s) s" end)] | unique;
def example_ok: .hooks | type == "object"
    and all(.[]; type == "array" and all(.[]; (.hooks | type == "array")
        and all(.hooks[]; .command | type == "string")))
    and ([.[][].hooks[]] | length > 0);
def lacks($ex): if $ex | example_ok | not then error("the example is not a sound hooks file")
    else . as $s | [$ex.hooks | to_entries[] | .key as $e | ($s | cmds($e)) as $have
    | .value[].hooks[].command | unroot | select(. as $c | $have | any(. == $c) | not) | $e]
    | unique end;
def wrap_head: "^\\{ " + root + "/scripts/agent-context --pass 3>&4 \\| \\{\n";
def wrap_tail: "\n}; } 4>&1";
def wrap($head): "{ " + $head + " --pass 3>&4 | {\n" + . + wrap_tail;
def wrap_inner: sub(wrap_head; "") | rtrimstr(wrap_tail);
def sl_state: if (.statusLine? // null) == null then "none"
    else ((.statusLine | objects | .command) // "") as $c
    | if $c | test("^" + root + "/scripts/agent-context$") then "ours"
      elif ($c | test(wrap_head)) and ($c | sub(wrap_head; "") | endswith(wrap_tail))
      then "wrapped"
      else "theirs" end end;
def one_value: [inputs] | if length == 1 then .[0] else "not one JSON value\n" | halt_error(6) end;'

# ch_jq <jq args>: jq -n over ch_set, Claude Code's settings.json, for a filter that starts with
# ours_jq's one_value, which reads the file's values and passes on the one (#2035). A settings.json
# that is not there holds nothing, so jq is given one null in its place and still compiles the
# filter (#481). Not there is no file and no link at that name, in a Claude dir this user can
# search: a link that leads nowhere, or a dir that hides the file, is jq's exit 2. Each row that
# reads the file names any exit but 0 and 3: no JSON, or a file this user cannot read, is never a
# count of 0 (#2031), and exit 6 is a file that does not hold one JSON value. With ch_bound set,
# as the load's account hint sets it (#2062), jq runs under bound for that many seconds, and a
# read with no answer by then is timeout's 124.
ch_jq() {
    local jqcmd=(jq -n)
    [ -z "${ch_bound:-}" ] || jqcmd=(bound "$ch_bound" jq -n)
    if [ ! -e "$ch_set" ] && [ ! -L "$ch_set" ] && [ -x "$claude_cfg" ]; then
        "${jqcmd[@]}" "$@" 2>/dev/null <<< null
    else
        "${jqcmd[@]}" "$@" "$ch_set" 2>/dev/null
    fi
}
# claude_hooks_read <dir>: the settings.json in claude_cfg, as claude_cfg_dir sets it, read
# against <dir>'s examples/claude-hooks.json in one jq run, for --check's hooks row and the load's
# hooks hint (#1740). A hook is cockpit's by mine, the rule --uninstall --hooks takes hooks out by.
# hooks_at walks only the shapes Claude Code runs: anything else holds no hook, and jq reads it as
# JSON. mine fails on a command that is no string, and its ? skips that hook (#2031). The same run
# names, sorted, each event of the example with a command that settings.json does not hold under
# that event, matchers not compared: lacks, which took the subhooks row's place (#1740), and each
# retired line still installed: olds (#2112). It sets globals, each named ch_ so that a caller's own
# names stay apart: ch_set and ch_ex, those two files; ch_n, the count of the hooks of hooks_at that
# mine names and retired does not, so a retired line is named and never counted; ch_lack, the events
# lacks gives, and ch_old, the lines olds gives, each joined by ", "; and ch_rc, jq's exit.
# install.sh's rows and cockpit.tmux's hooks hint read them.
# A file that does not hold one JSON value is ch_rc 6, by one_value (#2035).
# shellcheck disable=SC2034  # install.sh and cockpit.tmux read the ch_ globals
claude_hooks_read() {
    local hk
    ch_set="$claude_cfg/settings.json" ch_ex="$1/examples/claude-hooks.json"
    hk=$(ch_jq -r --arg dir "$1" --arg pre "$pre" --slurpfile ex "$ch_ex" "$ours_jq"'
            one_value | ([each_hook as {e: $e, h: $h} | $h | select(mine and ([retired($e)?] != [true]))?]
                | length | tostring) + "\n"
            + (lacks($ex[0]) | join(", ")) + "\n" + (olds | join(", "))')
    ch_rc=$?
    { read -r ch_n; read -r ch_lack; read -r ch_old; } <<<"$hk"
}
