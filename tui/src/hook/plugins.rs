//! The plugins built into the binary, in the order the dispatcher runs them (#2112): compiled in
//! and in process, with no file or option that changes the list. The `hook-canary` feature puts
//! the release canary first (#2119), so a plugin still runs after one that panicked.
#[cfg(feature = "hook-canary")]
mod canary;
mod subagent_log;

/// Every plugin, in the order each event runs them.
pub static ALL: &[&dyn super::plugin::Plugin] = &[
    #[cfg(feature = "hook-canary")]
    &canary::Canary,
    &subagent_log::SubagentLog,
];
