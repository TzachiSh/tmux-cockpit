#!/usr/bin/env bash
# Sourced, never run. Claude Code's config dir, where it keeps settings.json, skills/, plugins/
# and projects/ (#1425), and how many of cockpit's hooks that settings.json holds (#1740).
# claude_cfg_dir is builtins only and bash 3.2 safe: install.sh's rows and the hooks use it.

# CLAUDE_CONFIG_DIR when set and not empty, else ~/.claude: Claude Code's own documented
# default (https://code.claude.com/docs/en/env-vars). Sets claude_cfg; 1 when neither names one.
claude_cfg_dir() {
    claude_cfg=${CLAUDE_CONFIG_DIR:-${HOME:+$HOME/.claude}}
    [ -n "$claude_cfg" ]
}

# The number of cockpit's hook commands in the settings.json at <file>, in REPLY: the commands
# that name tmux-cockpit or agent-state. Empty when jq reads no number, as for a missing file or
# one that is no JSON. jq's exit code is the function's: 3 when it cannot compile the filter
# (#481). The count install.sh --check's hooks row shows (#1740). Needs jq.
cockpit_hooks_count() {       # <settings.json> -> REPLY
    REPLY=$(jq '[.hooks[]?[]?.hooks[]?.command? // ""
                 | select(test("tmux-cockpit|agent-state"))] | length' \
               "$1" 2>/dev/null)
}
