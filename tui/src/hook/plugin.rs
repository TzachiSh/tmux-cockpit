//! What a plugin may do on each event, and what it hands the dispatcher ([`super::dispatch`]), by
//! #2112's contract. A plugin observes by default: a grant whose caps name no scope lets it run and
//! keeps none of its writes and no wake. The scopes are what subagent-log, session, wake,
//! pane-state, review-gate, writes and ask use (AGENTS.md check 5). `@cockpit_plugin_<name>` switches a plugin
//! ([`Switch`]): `off` does not run it, and `observe` runs it under [`Cap::Observe`], so none of
//! its writes is kept and its wake is dropped (#2119, #2255). The trace line names either switch
//! ([`super::trace`]).
use super::event::{Event, HookEvent};
use super::plan::{Dir, Op};
use std::panic::RefUnwindSafe;
use std::path::Path;

/// Where a plugin may write, and what a record keeps or drops ([`super::dispatch::Ran`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// One of the hook's folders in the state folder's `tmux-cockpit/`.
    Files(Dir),
    /// The options of the hook's own pane, set with `set-option -p` on it (#2112).
    PaneOpts,
    /// The sums a pane's state feeds: its window's and its session's options and the global
    /// fleet sums, which a state call writes after the pane's own (#2112).
    FleetOpts,
    /// The board's wake (#2112 goal 3): a byte to each poller's FIFO, through
    /// [`crate::push::poke`] (#2255), or the state call's run-shell of `@cockpit_board_wake`
    /// ([`crate::panestate::tail`]).
    Board,
}

impl Scope {
    /// Its name in the trace line: the folder's, `pane`, `fleet` or `board`.
    pub fn name(self) -> &'static str {
        match self {
            Scope::Files(d) => d.name(),
            Scope::PaneOpts => "pane",
            Scope::FleetOpts => "fleet",
            Scope::Board => "board",
        }
    }
}

/// One thing a plugin may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cap {
    /// Write in the scope.
    State(Scope),
    /// Wait for a person's answer and print the decision it makes (#1507).
    Decide,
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

    /// Whether the grant's caps hold writes on the pane's options.
    pub fn sets(&self) -> bool {
        self.caps.contains(&Cap::State(Scope::PaneOpts))
    }

    /// Whether the grant's caps hold the board's wake.
    pub fn wakes(&self) -> bool {
        self.caps.contains(&Cap::State(Scope::Board))
    }

    /// Whether the grant's caps hold a wait and its decision.
    pub fn decides(&self) -> bool {
        self.caps.contains(&Cap::Decide)
    }

    /// Whether the grant's caps hold a state write (#2112): the pane, its sums and the boards'
    /// wake, all three, as the one guarded call writes them all. A state is kept whole or
    /// dropped whole: one without its sums would leave the bar stale.
    pub fn states(&self) -> bool {
        [Scope::PaneOpts, Scope::FleetOpts, Scope::Board]
            .iter()
            .all(|s| self.caps.contains(&Cap::State(*s)))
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

impl Switch {
    /// Every switch, in the order a value that names none lists them.
    pub const ALL: [Switch; 3] = [Switch::On, Switch::Off, Switch::Observe];

    /// The switch's word, the one place it is written: `@cockpit_plugin_<name>` takes it
    /// ([`switch`]), and the trace line writes it. `on` too, though the line leaves an `on`
    /// plugin's switch out.
    pub fn name(self) -> &'static str {
        match self {
            Switch::On => "on",
            Switch::Off => "off",
            Switch::Observe => "observe",
        }
    }
}

/// The tmux option that switches the plugin `name`: the name as the trace writes it.
pub fn option(name: &str) -> String {
    format!("@cockpit_plugin_{name}")
}

/// The switch tmux's answer `said` names for the plugin `name`. Unset is `on`, the option's
/// documented default (#2119). A value that names no switch is an error that says so.
pub fn switch(name: &str, said: &str) -> Result<Switch, String> {
    if said.is_empty() {
        return Ok(Switch::On);
    }
    Switch::ALL.into_iter().find(|s| s.name() == said).ok_or_else(|| {
        let [a, b, c] = Switch::ALL.map(Switch::name);
        format!("{} is {said:?}: {a}, {b} or {c}", option(name))
    })
}

/// What a plugin hands back for one event: the writes it plans in the hook's folders, the tmux
/// calls it plans on the pane's options, each an argv, whether it asks the board's wake, the
/// state it writes on the hook's pane, which the dispatcher sends as one guarded call after the
/// pane writes, in their one tmux call, or in a call of its own after that one for a state sent
/// alone ([`crate::panestate::send_with`], [`crate::panestate::alone`], #2112), and what it says,
/// which the verb fails with once the writes are made (#2112). What it says is kept
/// under a grant of the pane's options, with pane writes planned or none, and is not said under a
/// grant that holds none or when observed. It also hands back `out`, the one line of Claude Code's
/// hook JSON for the hook's caller on stdout. That line is kept by the rule of what it says: under
/// a grant of the pane's options, with pane writes planned or none, and dropped under any other
/// grant or when observed. The dispatcher prints it once the writes are made, whatever they
/// returned ([`super::dispatch::sub`]). `note` is the start note the dispatcher makes for it then, once
/// the writes are in, and prints as its line, kept by the same rule (#2672). `remind` is a prompt's
/// reminder, made, printed and kept the same way, whose own write follows the print (#3064). `fill` is what cockpit names the pane at a Stop, written
/// after the other writes under the same grant (#3112). `calls` counts the tmux calls the plugin made itself that
/// the trace line counts: review-gate's drain, the one write a plugin makes ([`Plugin`], #2112), its
/// take and its release (#2817). `wait` is the ask the hook waits on, kept under [`Cap::Decide`], which
/// the dispatcher runs after everything else and only when none of it failed (#1507).
#[derive(Default)]
pub struct Effects {
    pub files: Vec<Op>,
    pub tmux: Vec<Vec<String>>,
    pub wake: bool,
    pub state: Option<crate::panestate::Req>,
    pub say: Option<String>,
    pub out: Option<serde_json::Value>,
    pub note: Option<crate::msg::Note>,
    pub remind: Option<crate::msg::Reminder>,
    pub fill: Option<crate::name::Fill>,
    pub retitle: Option<crate::name::Retitle>,
    pub calls: u32,
    /// `tmux` takes an agent's name off the pane, so its window's name is looked at after (#3064)
    pub unnamed: bool,
    pub wait: Option<crate::ask::answer::Wait>,
}

/// What a plugin reads beside the payload: the unix second of the call and its microsecond, from
/// the one clock read, the pane the hook runs in when it runs in a tmux pane
/// ([`super::env::Env::tmux_pane`]), Claude Code's config dir, tmux's answer to the plugin's
/// pane read ([`Plugin::reads`]), and the tmux-review a Stop's ◆ runs
/// ([`super::env::Env::tmux_review`]), and the `CLAUDE_PID` the hook runs under
/// ([`super::env::Env::claude_pid`], #2290), and its messages' socket ([`super::env::Env::socket`], #3406). That answer is none when the plugin names no read,
/// there is no pane, or tmux did not answer. For review-gate's concession and rewake cap (#52,
/// #2112) it also reads the hook's root ([`super::env::Env::root`]), none with no state folder,
/// TMUX's value, which keys the pane's files ([`super::review::key`]), and `@cockpit_rewake_cap`'s
/// global value from the dispatcher's one read, empty when unset or out of a pane. `sets` is
/// whether the plugin's grant keeps pane writes ([`Grant::sets`]): false when it is observed, so
/// its own write is not made either. `faulted` is whether the walk to the claude above the hook
/// faulted, when a Stop runs review-gate's concession and cap alone ([`super::plugins::FAULTED`]).
#[derive(Clone, Copy)]
pub struct Ctx<'a> {
    pub now: u64,
    pub us: u64,
    pub pane: Option<&'a str>,
    pub config: Option<&'a Path>,
    pub said: Option<&'a str>,
    pub tmux_review: Option<&'a Path>,
    pub root: Option<&'a Path>,
    pub tmux: Option<&'a str>,
    pub rewake_cap: &'a str,
    pub sets: bool,
    pub faulted: bool,
    pub claude_pid: Option<&'a str>,
    pub socket: Option<&'a str>,
    pub code_mode: bool,
}

/// A plugin built into the binary (#2112). `on` runs only for an event it holds a grant for, plans
/// its writes and makes none, but for one: review-gate's drain, which takes a queued review out of
/// tmux and then claims it, as the text it hands over on stdout comes from its calls (#2112,
/// #2817). Its error is its fault, and the verb is still done (#2119). The error carries no text, as the trace line
/// names a fault by its kind alone (#2233). A panic in it is caught ([`crate::panics::in_plugin`]),
/// so a plugin is `RefUnwindSafe`: it holds no `Cell` that panic could leave half written.
pub trait Plugin: Sync + RefUnwindSafe {
    fn name(&self) -> &'static str;
    fn grants(&self) -> &'static [Grant];
    fn on(&self, ev: &HookEvent, cx: &Ctx) -> Result<Effects, ()>;

    /// The format of the plugin's read of the pane for `event`, one `display-message -p` that rides
    /// in the dispatcher's one read when the hook runs in a tmux pane and the plugin holds a grant
    /// for the event, answered before its `on` (#2112). None, the default, reads nothing.
    fn reads(&self, _event: Event) -> Option<&'static str> {
        None
    }
}
