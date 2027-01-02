//! The commands that `/` opens in an empty text box (#3310): what there is, and which of them a typed line names.
use super::app::Do;

pub struct Command {
    /// As it is typed, with its `/`.
    pub name: &'static str,
    /// What it is, beside the name.
    pub what: &'static str,
    /// What it does and costs, under the buttons.
    pub line: &'static str,
    pub act: Do,
}

const ALL: [Command; 2] = [
    Command {
        name: "/explain",
        what: "Ask about this screen",
        line: "Free to open, a question is 1 paid call.",
        act: Do::Ask,
    },
    Command {
        name: "/templates",
        what: "Your saved texts",
        line: "Opens your templates and earlier prompts. No paid call.",
        act: Do::Saved,
    },
];

/// The first word of `line`, and all after it.
fn split(line: &str) -> (&str, &str) {
    line.split_at(line.find(char::is_whitespace).unwrap_or(line.len()))
}

/// The commands for `line`: those its first word is the start of, or is, when words stand after it. A blank before it
/// makes it text.
pub fn fits(line: &str) -> Vec<&'static Command> {
    let first = split(line).0;
    let fit = |c: &&Command| first == c.name || !words(line) && !first.is_empty() && c.name.starts_with(first);
    ALL.iter().filter(fit).collect()
}

/// Whether `line` only looks for a command: it holds no words of a prompt.
pub fn looks(line: &str) -> bool {
    !words(line) && !fits(line).is_empty()
}

/// Whether `line` has words after its first one, which no command takes.
pub fn words(line: &str) -> bool {
    !split(line).1.trim().is_empty()
}
