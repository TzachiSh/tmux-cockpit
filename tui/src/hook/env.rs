//! The environment a verb reads, once: the state folder's two variables, by the rule of
//! lib/xdg.sh's `state_home` (#1588), and for `session` and `session-id` the pane and Claude
//! Code's config dir (#1624). Under Claude Code's env scrub
//! (`CLAUDE_CODE_SUBPROCESS_ENV_SCRUB`) a hook has no XDG_STATE_HOME of its own. The sub-*
//! verbs' entry, scripts/agent-state, sets it from the tmux server's global environment first
//! (lib/hook.sh's `scrub_state`, #1622), so they read the folder the board reads. acct-note's
//! entry, scripts/agent-context, does not: under the scrub that verb keeps nothing (plan.rs).
use std::path::{Path, PathBuf};

pub struct Env {
    state_home: Option<String>,
    home: Option<String>,
    pane: Option<String>,
    config: Option<PathBuf>,
}

pub fn read() -> Env {
    let var = std::env::var_os;
    Env {
        state_home: std::env::var("XDG_STATE_HOME").ok(),
        home: std::env::var("HOME").ok(),
        pane: std::env::var("TMUX_PANE").ok().filter(|p| crate::board::is_pane_id(p)),
        config: crate::data::config_dir_for(var("CLAUDE_CONFIG_DIR").as_deref(), var("HOME").as_deref()),
    }
}

#[cfg(test)]
impl Env {
    /// The environment of a verb whose state folder is `state_home`, and nothing else, for a test.
    pub fn state_home(state_home: &str) -> Env {
        Env {
            state_home: Some(state_home.into()),
            home: None,
            pane: None,
            config: None,
        }
    }
}

impl Env {
    /// The hook's root, [`crate::store::state_root`], which the board reads `subs/` under too
    /// ([`crate::data::subagents::state_dir`]). None with no state folder: neither variable is
    /// an absolute path.
    pub fn root(&self) -> Option<PathBuf> {
        crate::store::state_root(self.state_home.as_deref(), self.home.as_deref())
    }

    /// The pane the hook runs for: TMUX_PANE, which each thin entry sets to its pane, when it is a
    /// pane id ([`crate::board::is_pane_id`]). `-t` takes a session name too, and would write on
    /// that session's active pane.
    pub fn pane(&self) -> Option<&str> {
        self.pane.as_deref()
    }

    /// Claude Code's config dir by the one rule ([`crate::data::config_dir_for`]): none with no
    /// CLAUDE_CONFIG_DIR and no HOME.
    pub fn config(&self) -> Option<&Path> {
        self.config.as_deref()
    }
}
