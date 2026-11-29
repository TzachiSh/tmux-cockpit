//! The environment a verb reads, once: the state folder's two variables. The folder is the
//! board's, by [`crate::data::subagents::state_dir`] (lib/xdg.sh's `state_home`, #1588). Under
//! Claude Code's env scrub (`CLAUDE_CODE_SUBPROCESS_ENV_SCRUB`) a hook has no XDG_STATE_HOME,
//! and the folder is HOME's, as it was for the shell hooks; #1622 changes that.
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
    /// The subagent log's dir, `tmux-cockpit/subs` in the state folder. None with no state
    /// folder: neither variable is an absolute path.
    pub fn subs_dir(&self) -> Option<PathBuf> {
        crate::data::subagents::state_dir(self.state_home.as_deref(), self.home.as_deref())
    }
}
