#!/usr/bin/env bash
# The subagent log's dir and its id rule (#361). Sourced, never run. cockpit-tui's hook writes the
# log and holds its format (tui/src/hook/subs.rs, #1621). install.sh --check reads the log in
# subs_dir, and agent-state's agent_key keys a call by subs_id's rule, which the hook's
# Members::id holds too until agent_key moves there (#1626).

subs_dir() {                  # -> REPLY; 1 with no state folder (lib/xdg.sh, #1588)
    state_home || return 1
    REPLY=$REPLY/tmux-cockpit/subs
}

# One id of the payload: "key": "value", the value only [A-Za-z0-9_-], 1 to 81 bytes. A
# quote inside a JSON string arrives as \", so no message text can match the key. REPLY empty
# on any miss. The first match wins, and the ids come before the final message.
# 81 is the longest agent id Claude Code 2.1.331 builds: its Ab() makes `a`, the label cut to
# 63 of [\w-], `-` and 16 hex digits, and it checks ^a(?:[\w-]{1,63}-)?[0-9a-f]{16}$ (#1473).
# With no flag \w is [A-Za-z0-9_], so this class takes every such id. Not that grammar itself:
# this one reader also takes session ids, a teammate's name and the hook-agent-<uuid> form.
# shellcheck disable=SC2154  # payload: the caller's, read by lib/hook.sh
subs_id() {                   # <key> -> REPLY
    local LC_ALL=C re="\"$1\": ?\"([A-Za-z0-9_-]{1,81})\""
    REPLY=""; [[ $payload =~ $re ]] && REPLY=${BASH_REMATCH[1]}
    return 0
}

# shellcheck source=xdg.sh
. "${BASH_SOURCE[0]%/*}/xdg.sh" || return 1
