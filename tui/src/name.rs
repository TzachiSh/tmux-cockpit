//! A pane's own name, its `@cockpit_role` (#1408, #3064): what a name may be, that no two panes
//! hold one, and the write. `cockpit-tui name` is the menu's Name this pane, which
//! `scripts/tmux-rename pane` runs on the text the user typed.
use crate::data::{self, ROLE};

/// The longest name a user can type.
const MAX: usize = 32;

/// Why `name` cannot be a pane's name. tmux reads `:` and `.` in a target as
/// session:window.pane, so they get words of their own. What is left holds nothing a format, a
/// style or a shell reads.
fn refused(name: &str) -> Option<&'static str> {
    let other = |c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '/');
    if name.contains([':', '.']) {
        Some("has no : or . in it")
    } else if !name.starts_with(|c: char| c.is_ascii_alphanumeric()) || name.contains(other) || name.len() > MAX {
        Some("is up to 32 letters, digits, - _ or /, from a letter or digit")
    } else {
        None
    }
}

/// `name` as two names are compared: small letters, with no space, `-` or `_`.
pub(crate) fn same(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_'))
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// How a message names `pane`, or "the pane" when tmux cannot say, as `label_ask` in
/// scripts/lib/label.sh.
fn label(pane: &str) -> String {
    data::label_of(pane).map_or_else(|_| "the pane".into(), |l| l.spelled("·"))
}

/// Gives `pane` the name the user typed, or takes its name away for an empty one. `Err` is the
/// line that says why not. A name another pane holds is refused, and the line names that pane.
fn typed(pane: &str, name: &str) -> Result<(), String> {
    if name.is_empty() {
        return data::tmux_write_said(&["set-option", "-pu", "-t", pane, ROLE])
            .map(drop)
            .map_err(|e| format!("could not clear the name of {}: {e}", label(pane)));
    }
    if let Some(why) = refused(name) {
        return Err(format!("a pane name {why}: {name}"));
    }
    let names = data::pane_names().map_err(|why| format!("could not name {} {name}: {why}", label(pane)))?;
    if let Some((id, held)) = names.iter().find(|(id, n)| id != pane && same(n) == same(name)) {
        return Err(format!("the name {held} is taken by {}", label(id)));
    }
    data::tmux_write_said(&["set-option", "-p", "-t", pane, ROLE, name])
        .map(drop)
        .map_err(|e| format!("could not name {} {name}: {e}", label(pane)))
}

/// `cockpit-tui name %N <name>`: 0 once it is set, or cleared for an empty name. 1 with the line
/// for the client on stdout when it is not, and 2 for a usage error.
pub fn main(args: &[String]) -> i32 {
    let [pane, name] = args else { return usage() };
    if !crate::board::is_pane_id(pane) {
        return usage();
    }
    match typed(pane, name) {
        Ok(()) => 0,
        Err(why) => {
            crate::out::line(why);
            1
        }
    }
}

fn usage() -> i32 {
    crate::out::err_line("cockpit-tui: name needs one pane id like %3, then the name");
    2
}
