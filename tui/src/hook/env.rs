//! The environment a verb reads, once: the state folder's two variables, by the rule of
//! lib/xdg.sh's `state_home` (#1588). Under Claude Code's env scrub
//! (`CLAUDE_CODE_SUBPROCESS_ENV_SCRUB`) a hook has no XDG_STATE_HOME, and the folder is HOME's,
//! as it was for the shell hooks; #1622 changes that.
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
    /// The hook's own folder, `tmux-cockpit` in the state folder, by [`crate::store::xdg_dir`],
    /// the rule the board reads `subs/` by too ([`crate::data::subagents::state_dir`]). None
    /// with no state folder: neither variable is an absolute path.
    pub fn root(&self) -> Option<PathBuf> {
        Some(crate::store::xdg_dir(self.state_home.as_deref(), self.home.as_deref(), ".local/state")?.join("tmux-cockpit"))
    }
}
