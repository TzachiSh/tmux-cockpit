#!/usr/bin/env bash
# Sourced, never run. Builtins only: tm runs it on a PATH that may hold nothing but tmux.

# claude_unset_session unsets the variables Claude Code sets for one session's subprocesses
# (https://code.claude.com/docs/en/env-vars): CLAUDECODE and CLAUDE_CODE_CHILD_SESSION, its inbox
# socket and token, its session id, its pid and its effort level. They are that one session's.
# A tmux server, the board, the panel and tm's sessions picker get them only by leaking: from a
# server a Claude Code subprocess started, or from a terminal that has them. So tm's server start,
# those three launches and through the panel its claude -p go without them (#1791, #2096). The
# rest stays: CLAUDE_CONFIG_DIR is the user's. Each caller runs it in a subshell, so the unset
# ends with that one launch.
claude_unset_session() {
    unset CLAUDECODE CLAUDE_CODE_CHILD_SESSION CLAUDE_CODE_MESSAGING_SOCKET \
        CLAUDE_CODE_MESSAGING_TOKEN CLAUDE_CODE_SESSION_ID CLAUDE_PID CLAUDE_EFFORT
}
