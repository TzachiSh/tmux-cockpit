#!/usr/bin/env bash
# Sourced, never run. Claude Code's config dir, where it keeps settings.json, skills/, plugins/
# and projects/ (#1425), the jq defs that say what in that settings.json is cockpit's (#1813,
# #1740), and cset_jq and claude_hooks_read, which run them over it. install.sh and bootstrap.sh
# source it. claude_cfg_dir is builtins only and bash 3.2 safe.

# CLAUDE_CONFIG_DIR when set and not empty, else ~/.claude: Claude Code's own documented
# default (https://code.claude.com/docs/en/env-vars). Sets claude_cfg; 1 when neither names one.
claude_cfg_dir() {
    claude_cfg=${CLAUDE_CONFIG_DIR:-${HOME:+$HOME/.claude}}
    [ -n "$claude_cfg" ]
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
# matched whole, as a hook's command is) or theirs. hooks_at(f) gives the hooks of a settings.json
# under the events f picks, through the shapes Claude Code runs only: hooks an object, an event a
# list of entries, an entry's hooks a list of objects. unroot puts root, wherever a command spells
# it, as a NUL, which no command a shell runs holds, so a command reads the same at the shipped
# root and the checkout's. cmds($e) is the file's commands under $e, unrooted. example_ok is an
# example sound enough to compare with, in the shapes hooks_at reads: hooks an object, each event a
# list, each entry's hooks a list, each hook a command string, and one hook at least. Any other
# shape is false, but an entry or a hook that is no object and not null is a jq error, which every
# caller reads as not sound. lacks errors on such an example. lacks($ex) gives, sorted, each event
# of the example $ex with a command the file does not hold under that event. Matchers are not
# compared, and lacks prints event names only, so the NUL never leaves jq.
# --check's hooks row counts the hooks of hooks_at that mine names, and names the events lacks
# gives (#1740).
# shellcheck disable=SC2034  # install.sh's jq programs start with it
ours_jq='def esc: gsub("(?<c>[.\\[\\]()*+?{}|^$\\\\])"; "\\\(.c)");
def root: "\"?(" + $pre + "|" + ($dir | esc) + ")\"?";
def runs($re): (.command // "") | test($re);
def ours($tail): runs("^" + root + $tail);
def mine: ours("/scripts/(agent-state( [a-z-]+)?|review-gate|worktree-(create|remove))$")
    or runs("^jq -Rs .* " + root + "/skills/unslop/SKILL\\.md 2>/dev/null$");
def hooks_at(f): objects | .hooks | objects | f | arrays | .[] | objects | .hooks | arrays | .[]
    | objects;
def unroot: gsub(root; "\u0000");
def cmds($e): [hooks_at(.[$e]) | .command | strings | unroot];
def example_ok: .hooks | type == "object"
    and all(.[]; type == "array" and all(.[]; (.hooks | type == "array")
        and all(.hooks[]; .command | type == "string")))
    and ([.[][].hooks[]] | length > 0);
def lacks($ex): if $ex | example_ok | not then error("the example is not a sound hooks file")
    else . as $s | [$ex.hooks | to_entries[] | .key as $e | ($s | cmds($e)) as $have
    | .value[].hooks[].command | unroot | select(. as $c | $have | any(. == $c) | not) | $e]
    | unique end;
def sl_state: if (.statusLine? // null) == null then "none"
    elif ((.statusLine | objects | .command) // "") | test("^" + root + "/scripts/agent-context$")
    then "ours" else "theirs" end;'

# cset_jq <jq args>: jq over cset, Claude Code's settings.json. A settings.json that is not there
# holds nothing, so jq reads null in its place and still compiles the filter (#481). Not there is
# no file and no link at that name, in a Claude dir this user can search: a link that leads
# nowhere, or a dir that hides the file, is jq's exit 2. Each row that reads the file names any
# exit but 0 and 3: no JSON, or a file this user cannot read, is never a count of 0 (#2031).
cset_jq() {
    if [ ! -e "$cset" ] && [ ! -L "$cset" ] && [ -x "$claude_cfg" ]; then
        jq -n "$@" 2>/dev/null
    else
        jq "$@" "$cset" 2>/dev/null
    fi
}
# claude_hooks_read <dir>: the settings.json in claude_cfg, as claude_cfg_dir sets it, read
# against <dir>'s examples/claude-hooks.json in one jq run, for --check's hooks row (#1740). A hook
# is cockpit's by mine, the rule --uninstall --hooks takes hooks out by. hooks_at walks only the
# shapes Claude Code runs: anything else holds no hook, and jq reads it as JSON. mine fails on a
# command that is no string, and its ? skips that hook (#2031). The same run names, sorted, each
# event of the example with a command that settings.json does not hold under that event, matchers
# not compared: lacks, which took the subhooks row's place (#1740). It sets, as globals that
# install.sh's rows read: cset and hex, those two files; n, the count of the hooks of hooks_at that
# mine names; lack, the events lacks gives, joined by ", "; and nrc, jq's exit. jq prints one line
# per JSON value in the file, and read takes the first (#2035).
# shellcheck disable=SC2034  # install.sh reads cset, hex, n, lack and nrc
claude_hooks_read() {
    local hk
    cset="$claude_cfg/settings.json" hex="$1/examples/claude-hooks.json"
    hk=$(cset_jq -r --arg dir "$1" --arg pre "$pre" --slurpfile ex "$hex" "$ours_jq"'
            ([hooks_at(.[]) | select(mine)?] | length | tostring) + " "
            + (lacks($ex[0]) | join(", "))')
    nrc=$?
    read -r n lack <<<"$hk"
}
