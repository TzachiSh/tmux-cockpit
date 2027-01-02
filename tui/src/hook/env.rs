//! The environment a verb reads, once: the state folder's two variables, by the rule of
//! lib/xdg.sh's `state_home` (#1588), the pane, and for the session plugin Claude Code's config dir
//! (#1624), and for the pane's own part the raw config dir and the env scrub (#2112), and for the
//! review-gate plugin the tmux-review its Stop runs (#2112), and for the session plugin the
//! `CLAUDE_PID` Claude Code gives its hook commands (#2290) and the socket it takes messages at (#3406), and for a
//! reminder the cockpit-msg it names (#2672). TMUX with the
//! pane says a dispatched verb runs in a tmux pane (#2119). Under Claude Code's env scrub
//! (`CLAUDE_CODE_SUBPROCESS_ENV_SCRUB`) a hook has no XDG_STATE_HOME of its own. The sub-* verbs'
//! entry, scripts/agent-state, sets it from the tmux server's global environment first
//! (lib/hook.sh's `scrub_state`, #1622), so they read the folder the board reads. The status
//! line's entry, scripts/agent-context, does not: under the scrub it keeps no reading (plan.rs).
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

pub struct Env {
    state_home: Option<String>,
    home: Option<String>,
    tmux: Option<String>,
    pane: Option<String>,
    config: Option<PathBuf>,
    own: crate::panestate::Own,
    tmux_review: Option<PathBuf>,
    claude_pid: Option<String>,
    socket: Option<String>,
    msg: Option<String>,
    code_mode: bool,
}

/// The environment, or why a verb may not run in it: a TMUX_PANE that is set, not empty, and
/// no pane id ([`pane`]), said in the one shape lib/pane.sh's `pane_refusal` says it in too
/// (docs/reference/states.md, Hooks).
pub fn read() -> Result<Env, String> {
    let var = std::env::var_os;
    let claude_pid = crate::data::agents::claude_pid();
    Ok(Env {
        state_home: std::env::var("XDG_STATE_HOME").ok(),
        home: std::env::var("HOME").ok(),
        tmux: std::env::var("TMUX").ok(),
        pane: pane(var("TMUX_PANE").as_deref())?,
        config: crate::data::config_dir_for(var("CLAUDE_CONFIG_DIR").as_deref(), var("HOME").as_deref()),
        own: crate::panestate::Own {
            login: crate::data::accounts::own_login(claude_pid.as_deref()),
            ..crate::panestate::Own::from_env(
                var("CLAUDE_CONFIG_DIR").as_deref(),
                var("CLAUDE_CODE_SUBPROCESS_ENV_SCRUB").as_deref(),
            )
        },
        tmux_review: var("COCKPIT_TMUX_REVIEW").filter(|v| !v.is_empty()).map(PathBuf::from),
        claude_pid,
        socket: std::env::var("CLAUDE_CODE_MESSAGING_SOCKET").ok().filter(|s| socket(s)),
        msg: std::env::var("COCKPIT_MSG").ok().filter(|v| !v.is_empty()),
        code_mode: var("CLAUDE_CODE_EXPERIMENTAL_CODE_MODE").is_some_and(|v| !v.is_empty() && v != "0"),
    })
}

/// Whether `s` can be kept as the socket's path: absolute, one line and short enough for a socket's address, which
/// the kernel holds to 108 bytes.
fn socket(s: &str) -> bool {
    s.starts_with('/') && s.len() < 108 && crate::pick::clean(s) == s
}

/// TMUX_PANE as the pane the hook runs for (#2358). Unset or empty is no pane: agent-state passes
/// it empty for a hook that has none. A pane id ([`crate::board::is_pane_id`]) is that pane. Any
/// other value is the verb's error, so nothing runs for it: `-t` takes a session name too, and
/// would write on that session's active pane. The error is [`crate::board::pane_refusal`]'s
/// `<value> is no pane id, so it wrote nothing`.
/// [`super::ends`] says it after `cockpit-tui: hook: `: the shape of lib/pane.sh's
/// `pane_refusal`, which docs/reference/states.md (Hooks) writes once.
pub(super) fn pane(v: Option<&OsStr>) -> Result<Option<String>, String> {
    match v.map(OsStr::to_string_lossy) {
        None => Ok(None),
        Some(p) if p.is_empty() => Ok(None),
        Some(p) if crate::board::is_pane_id(&p) => Ok(Some(p.into_owned())),
        Some(p) => Err(crate::board::pane_refusal(&p, "it wrote nothing")),
    }
}

#[cfg(test)]
impl Env {
    /// The environment of a verb whose state folder is `state_home`, and nothing else, for a test.
    pub fn state_home(state_home: &str) -> Env {
        Env {
            state_home: Some(state_home.into()),
            home: None,
            tmux: None,
            pane: None,
            config: None,
            own: crate::panestate::Own::default(),
            tmux_review: None,
            claude_pid: None,
            socket: None,
            msg: None,
            code_mode: false,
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

    /// The pane the hook runs for: TMUX_PANE, which each thin entry sets to its pane, a pane id
    /// ([`crate::board::is_pane_id`]). None when it is unset or empty: [`read`] refuses any other
    /// value.
    pub fn pane(&self) -> Option<&str> {
        self.pane.as_deref()
    }

    /// Whether the hook runs in a tmux pane, by cockpit-msg's rule ([`crate::msg::in_pane`]): TMUX
    /// set and the pane an id. Only then does a dispatched verb, a sub verb or `session`, read
    /// `@cockpit_trace` and the plugins' switches (#2119, #2112), so a hook outside tmux reaches no
    /// server (#2069).
    pub fn in_pane(&self) -> bool {
        crate::msg::in_pane(self.tmux.as_deref(), self.pane()).is_ok()
    }

    /// The pane the session plugin writes on, when the hook runs in a tmux pane by
    /// [`Env::in_pane`]'s rule. With TMUX_PANE alone it writes nothing, as a hook outside tmux
    /// reaches no server (#2069).
    pub fn tmux_pane(&self) -> Option<&str> {
        self.pane().filter(|_| self.in_pane())
    }

    /// TMUX's value, whose socket path keys review-gate's files for the pane (#88, #2112): none
    /// when it is unset.
    pub fn tmux(&self) -> Option<&str> {
        self.tmux.as_deref()
    }

    /// Claude Code's config dir by the one rule ([`crate::data::config_dir_for`]): none with no
    /// CLAUDE_CONFIG_DIR and no HOME.
    pub fn config(&self) -> Option<&Path> {
        self.config.as_deref()
    }

    /// What the pane's own part reads (#2112): the raw config dir, the env scrub and a login of the claude's own, which the
    /// state call for the hook's own pane writes from ([`crate::panestate::own_call`]).
    pub fn own(&self) -> &crate::panestate::Own {
        &self.own
    }

    /// The tmux-review the review-gate plugin runs for a Stop's ◆ (#2112): COCKPIT_TMUX_REVIEW,
    /// which agent-state exports as the one beside its own real file (#1283). None when it is unset
    /// or empty, which the plugin says as the ◆'s reason.
    pub fn tmux_review(&self) -> Option<&Path> {
        self.tmux_review.as_deref()
    }

    /// #2290: the Claude Code process the hook runs under ([`crate::data::agents::claude_pid`]), which the session plugin
    /// names at a SessionStart. Unset is `None`.
    pub fn claude_pid(&self) -> Option<&str> {
        self.claude_pid.as_deref()
    }

    /// #3406: where this Claude Code takes messages from other sessions, CLAUDE_CODE_MESSAGING_SOCKET, which it gives
    /// its hooks (<https://code.claude.com/docs/en/env-vars>). The token beside it is never read.
    pub fn socket(&self) -> Option<&str> {
        self.socket.as_deref()
    }

    /// #3467: whether the environment turns Code Mode on.
    pub fn code_mode(&self) -> bool {
        self.code_mode
    }

    /// #2672: the cockpit-msg a reminder names, COCKPIT_MSG, which agent-state exports as the one
    /// beside its own file. None when it is unset or empty, which the reminder refuses
    /// ([`crate::msg::Reminder`]).
    pub fn msg(&self) -> Option<&str> {
        self.msg.as_deref()
    }
}
