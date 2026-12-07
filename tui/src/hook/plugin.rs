//! What a plugin may do on each event, and what it hands the dispatcher ([`super::dispatch`]),
//! by #2112's contract. A plugin observes by default: a grant whose caps name no scope lets it run
//! and keeps none of its writes. S1 holds only what subagent-log uses (AGENTS.md check 5).
//! `Cap::Observe` comes back with the `@cockpit_plugin_<name>` observe option, and a typed error
//! with the first plugin that needs one (rulings 3 and 4 on #2119).
use super::event::{Event, HookEvent};
use super::plan::{Dir, Op};
use std::panic::RefUnwindSafe;

/// Where a plugin may write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// One of the hook's folders in the state folder's `tmux-cockpit/`.
    Files(Dir),
}

/// One thing a plugin may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cap {
    /// Write in the scope.
    State(Scope),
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
}

/// What a plugin hands back for one event: the writes it plans in the hook's folders.
pub struct Effects {
    pub files: Vec<Op>,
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
