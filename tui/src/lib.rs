//! cockpit-tui, tmux-cockpit's optional board. The module list is frozen (#61):
//! see "Modules" in docs/contributing/tui-code.md.
// The lib serves only the cockpit-tui binary and its docs are built with
// --document-private-items (make tui-test), so a pub item's doc may link the
// private helper it leans on (#739).
#![allow(rustdoc::private_intra_doc_links)]
// Every stdout line that a print macro used to print goes through out::line or out::print,
// where a reader that has gone is exit 0 and no panic (#2156). The verbs that write stdout
// themselves keep their own writes and exits (#2164). Here and not in tui/Cargo.toml, whose
// [lints] clippy --all-targets also applies to tui/examples.
#![deny(clippy::print_stdout)]
// Every stderr line this crate writes goes through out::err_line, which drops a failed write where
// std's eprintln macro panics and the panic hook aborts (#2165). Test modules too:
// allow-print-in-tests stays unset in tui/clippy.toml. A dependency's own print is not covered:
// tui/clippy.toml refuses the ratatui functions that reach a failed restore's print with that
// macro (#2170), and the backend's cursor show writes its own failure, so ratatui-core's Terminal
// drop never prints one (#2176).
#![deny(clippy::print_stderr)]
pub mod backend;
pub mod basket;
pub mod behind;
pub mod board;
pub mod buttons;
pub mod choose;
pub mod chrome;
pub mod data;
pub mod fit;
pub mod fleet;
pub mod highlight;
pub mod hook;
pub mod info;
pub mod kept;
pub mod kill;
pub mod killmenu;
pub mod mdview;
pub mod name;
pub mod panel;
pub mod pick;
pub mod push;
pub mod refs;
mod refused;
pub mod theme;
// every setting in one table (#3119), epic #3113
pub mod settings;

// branch popup (#246)
pub mod branch;
// sessions view (#245)
pub mod sessions;
// file browser (#363)
pub mod files;
// the storage contract (#1020)
pub mod store;
// the open AskUserQuestion read whole (#1504), epic #1500
pub mod ask;
// one agent session's message to another (#1575), epic #1573
pub mod msg;
// the tmux layout's saves (#1691)
pub mod layout;
pub mod layouts;
// the skills and MCP servers a session used (#3238)
pub mod used_list;
// the rules of resuming a session in a new pane: running, and the command (#1691)
pub mod resume;
// the one pane listing for the scripts, by named fields (#2718)
pub mod panes;
// the process's one panic hook: a panic outside a hook plugin ends it by SIGABRT, its cleanups first (#2119)
pub mod panics;
// the agent-view poller's read of the background jobs (#2255)
pub mod poll;
// a pane's agent state and the bar's sums, written in one guarded tmux call (#2112)
pub mod panestate;
// what print macros used to print: on stdout a gone reader is exit 0, the hand writers aside (#2156, #2164),
// and on stderr a failed write is dropped (#2165)
pub mod out;
