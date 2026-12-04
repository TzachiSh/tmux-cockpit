#!/usr/bin/env bash
# Sourced, never run. Builtins only: tm runs it on a PATH that may hold nothing but tmux.

# claude_unset_session unsets the variables Claude Code sets for one session's subprocesses
# (https://code.claude.com/docs/en/env-vars): CLAUDECODE and CLAUDE_CODE_CHILD_SESSION, its inbox
# socket and token, its session id, its pid and its effort level. They are that one session's.
# tm's server start goes without them, as a server hands its environment to every pane (#1791).
# So does each launch of cockpit-tui whose verb can start a Claude Code process, so that process
# gets no one session's values (#2096, #2108): the board, the panel and its claude -p, tm's
# accounts picker and accounts add, and prefix i's info popup. Every other launch leaves them as
# it finds them. The rest stays: CLAUDE_CONFIG_DIR is the user's. Each caller runs it in a
# subshell or a shell of its own, so the unset ends with that one launch.
claude_unset_session() {
    unset CLAUDECODE CLAUDE_CODE_CHILD_SESSION CLAUDE_CODE_MESSAGING_SOCKET \
        CLAUDE_CODE_MESSAGING_TOKEN CLAUDE_CODE_SESSION_ID CLAUDE_PID CLAUDE_EFFORT
}
