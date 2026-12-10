//! What a plugin may do on each event, and what it hands the dispatcher ([`super::dispatch`]),
//! by #2112's contract. A plugin observes by default: a grant whose caps name no scope lets it run
//! and keeps none of its writes. The scopes are what subagent-log and wake use (AGENTS.md check 5).
//! `@cockpit_plugin_<name>` switches a plugin ([`Switch`]): `off` runs it not, and `observe` runs
//! it under [`Cap::Observe`], so none of its writes is kept (#2119).
use super::event::{Event, HookEvent};
use super::plan::{Dir, Op};
use std::panic::RefUnwindSafe;

/// Where a plugin may write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// One of the hook's folders in the state folder's `tmux-cockpit/`.
    Files(Dir),
    /// The board's wake (#2112 goal 3): a byte to each poller's FIFO, through
    /// [`crate::push::poke`] (#2255).
    Board,
}

/// What a plugin's effect touches, as its record and the trace line name it: one of the hook's
/// folders, or the board's wake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Dir(Dir),
    Board,
}

impl Effect {
    /// Its name in the trace line: the folder's, or `board`.
    pub fn name(self) -> &'static str {
        match self {
            Effect::Dir(d) => d.name(),
            Effect::Board => "board",
        }
    }
}

/// One thing a plugin may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cap {
    /// Write in the scope.
    State(Scope),
    /// Write nothing: an observed plugin's grant ([`Switch::Observe`]).
    Observe,
}

/// What a plugin may do on one event. A tool event's matcher is the tool's exact name. With none,
/// the grant holds for every call of the event.
pub struct Grant {
    pub event: Event,
    pub matcher: Option<&'static str>,
    pub caps: &'static [Cap],
}

impl Grant {
    /// Whether the grant's caps hold `op`: its folder is one they name.
    pub fn holds(&self, op: &Op) -> bool {
        self.caps.contains(&Cap::State(Scope::Files(op.dir())))
    }

    /// Whether the grant's caps hold the board's wake.
    pub fn wakes(&self) -> bool {
        self.caps.contains(&Cap::State(Scope::Board))
    }
}

/// What `@cockpit_plugin_<name>` sets for a plugin (#2119).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    /// `on`, the default: the plugin runs as built.
    On,
    /// `off`: the plugin does not run.
    Off,
    /// `observe`: the plugin runs, and each write it plans is dropped and named.
    Observe,
}

/// The tmux option that switches the plugin `name`: the name as the trace writes it.
pub fn option(name: &str) -> String {
    format!("@cockpit_plugin_{name}")
}

/// The switch tmux's answer `said` names for the plugin `name`. Unset is `on`, the option's
/// documented default (#2119). A value that names no switch is an error that says so.
pub fn switch(name: &str, said: &str) -> Result<Switch, String> {
    match said {
        "" | "on" => Ok(Switch::On),
        "off" => Ok(Switch::Off),
        "observe" => Ok(Switch::Observe),
        v => Err(format!("{} is {v:?}: on, off or observe", option(name))),
    }
}

/// What a plugin hands back for one event: the writes it plans in the hook's folders, and whether
/// it asks the board's wake.
#[derive(Default)]
pub struct Effects {
    pub files: Vec<Op>,
    pub wake: bool,
}

/// What a plugin reads beside the payload: the unix second of the call.
pub struct Ctx {
    pub now: u64,
}

/// A plugin built into the binary (#2112). `on` runs only for an event it holds a grant for, plans
/// its writes and makes none. Its error is its fault, and the verb is still done (#2119). The
/// error carries no text, as the trace line names a fault by its kind alone (#2233). A panic in it
/// is caught ([`crate::panics::in_plugin`]), so a plugin is `RefUnwindSafe`: it holds no `Cell`
/// that panic could leave half written.
pub trait Plugin: Sync + RefUnwindSafe {
    fn name(&self) -> &'static str;
    fn grants(&self) -> &'static [Grant];
    fn on(&self, ev: &HookEvent, cx: &Ctx) -> Result<Effects, ()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #2119: unset and `on` run the plugin, `off` and `observe` are theirs, and any other value,
    /// one tmux made of a newline too, is an error that names the plugin's option.
    #[test]
    fn a_switch_is_on_off_or_observe_and_unset_reads_as_on() {
        let name = "subagent-log";
        assert_eq!(option(name), "@cockpit_plugin_subagent-log");
        for (said, want) in [
            ("", Switch::On),
            ("on", Switch::On),
            ("off", Switch::Off),
            ("observe", Switch::Observe),
        ] {
            assert_eq!(switch(name, said), Ok(want), "{said:?}");
        }
        for (said, shown) in [("loud", r#""loud""#), ("off\u{1f}on", r#""off\u{1f}on""#)] {
            let why = format!("@cockpit_plugin_subagent-log is {shown}: on, off or observe");
            assert_eq!(switch(name, said), Err(why), "{said:?}");
        }
    }
}
