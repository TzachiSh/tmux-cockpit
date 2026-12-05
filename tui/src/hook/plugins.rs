//! The plugins built into the binary, in the order the dispatcher runs them (#2112): compiled in
//! and in process, with no file or option that changes the list.
mod subagent_log;

/// Every plugin, in the order each event runs them.
pub static ALL: &[&dyn super::plugin::Plugin] = &[&subagent_log::SubagentLog];
