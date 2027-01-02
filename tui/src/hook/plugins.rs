//! The plugins built into the binary, in the order the dispatcher runs them (#2112): compiled in
//! and in process, with no file or option that changes the list. A plugin's own option,
//! `@cockpit_plugin_<name>`, turns it off or has it observe ([`super::plugin::Switch`]). The
//! `hook-canary` feature puts the release canary first (#2119), so a plugin still runs after one
//! that panicked.
mod ask;
#[cfg(feature = "hook-canary")]
mod canary;
mod pane_state;
pub(crate) mod review_gate;
mod session;
mod subagent_log;
pub(crate) mod unseen;
pub(crate) mod used;
mod wake;
mod writes;

/// Every plugin, in the order each event runs them.
pub static ALL: &[&dyn super::plugin::Plugin] = &[
    #[cfg(feature = "hook-canary")]
    &canary::Canary,
    &subagent_log::SubagentLog,
    &session::Session,
    &wake::Wake,
    &pane_state::PaneState,
    &unseen::Unseen,
    &review_gate::ReviewGate,
    &writes::Writes,
    &used::Used,
    &ask::Ask,
];

/// The plugins a Stop runs when the walk to the claude above the hook faults: review-gate alone,
/// which then plans its concession and rewake cap and nothing else, as those need no board and an
/// uncapped /goal chain is the costly failure (#1992, #2112).
pub static FAULTED: &[&dyn super::plugin::Plugin] = &[&review_gate::ReviewGate];
