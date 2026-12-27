//! Whether a pane runs Claude Code (#1359): one rule over facts its caller already
//! holds, so the basket, the panel and the board cannot answer differently for the
//! same pane. It makes no tmux call of its own. One exception: the layout save also
//! calls a pane Claude Code's when tmux names it by a wrapper and the pane's agent in
//! its process tree is Claude Code (data::tree_claude, #2169).

use super::{cmd_base, version_shaped};

/// A command that is Claude Code's: `claude` in any case, from any path, or its
/// version-shaped process title (`2.1.318`), as data's agentish reads them.
pub fn claude_cmd(comm: &str) -> bool {
    let b = cmd_base(comm);
    b == "claude" || version_shaped(&b)
}

/// The pane runs Claude Code: the board calls it an agent's (`agent`, #519's
/// `data::is_agent`) and its command, tmux's `pane_current_command`, is
/// [`claude_cmd`]. @panestate alone is not enough, as it outlives the claude that
/// set it, and an agent list that leaves claude out makes it no agent's. The
/// window name is no evidence (#1359): a user names a window anything.
pub fn is_claude(cmd: &str, agent: bool) -> bool {
    agent && claude_cmd(cmd)
}
