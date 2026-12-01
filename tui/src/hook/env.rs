//! The environment a verb reads, once: the state folder's two variables, by the rule of
//! lib/xdg.sh's `state_home` (#1588). Under Claude Code's env scrub
//! (`CLAUDE_CODE_SUBPROCESS_ENV_SCRUB`) a hook has no XDG_STATE_HOME of its own. The sub-*
//! verbs' entry, scripts/agent-state, sets it from the tmux server's global environment first
//! (lib/hook.sh's `scrub_state`, #1622), so they read the folder the board reads. acct-note's
//! entry, scripts/agent-context, does not: under the scrub that verb keeps nothing (plan.rs).
use std::path::PathBuf;

pub struct Env {
    state_home: Option<String>,
    home: Option<String>,
}

pub fn read() -> Env {
    Env {
        state_home: std::env::var("XDG_STATE_HOME").ok(),
        home: std::env::var("HOME").ok(),
    }
}

impl Env {
    /// The hook's root, [`crate::store::state_root`], which the board reads `subs/` under too
    /// ([`crate::data::subagents::state_dir`]). None with no state folder: neither variable is
    /// an absolute path.
    pub fn root(&self) -> Option<PathBuf> {
        crate::store::state_root(self.state_home.as_deref(), self.home.as_deref())
    }
}
