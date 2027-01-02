//! The commands that `/` opens in an empty text box (#3310): what there is, and which of them a typed line names.
use super::app::Do;

pub struct Command {
    /// As it is typed, with its `/`.
    pub name: &'static str,
    /// What it is, beside the name.
    pub what: &'static str,
    /// What it does and costs, under the buttons.
    pub line: &'static str,
    pub runs: Runs,
}

#[derive(Clone, Copy)]
pub enum Runs {
    /// The button of that name.
    Press(Do),
    /// Opens the newest prompt of this project.
    Last,
    /// The words after it look in the earlier prompts.
    History,
    /// What the agent of the pane does.
    Doing,
    /// The agents that need the person.
    Waiting,
}

/// A row of the list.
#[derive(Clone, Copy)]
pub enum Row {
    Command(&'static Command),
    /// The line goes to the agent as it is: it may be a command of its own.
    AsIs,
}

const HISTORY: &str = "/history";

const ALL: [Command; 6] = [
    Command {
        name: "/explain",
        what: "Ask about this screen",
        line: "Free to open, a question is 1 paid call.",
        runs: Runs::Press(Do::Ask),
    },
    Command {
        name: "/templates",
        what: "Your saved texts",
        line: "Opens your templates and earlier prompts. No paid call.",
        runs: Runs::Press(Do::Saved),
    },
    Command {
        name: "/last",
        what: "The last prompt here",
        line: "Opens the newest prompt of this project. No paid call.",
        runs: Runs::Last,
    },
    Command {
        name: "/doing",
        what: "What the agent does now",
        line: "Shows what it does now and what you asked last. No paid call.",
        runs: Runs::Doing,
    },
    Command {
        name: "/waiting",
        what: "Who needs you",
        line: "Lists the agents that need you. No paid call.",
        runs: Runs::Waiting,
    },
    Command {
        name: HISTORY,
        what: "Find an earlier prompt",
        line: "Lists them, and your next words search in them. No paid call.",
        runs: Runs::History,
    },
];

/// The first word of `line`, and all after it.
fn split(line: &str) -> (&str, &str) {
    line.split_at(line.find(char::is_whitespace).unwrap_or(line.len()))
}

/// Who is in the pane.
#[derive(Clone, Copy)]
pub struct There {
    /// An agent, as the board has it.
    pub agent: bool,
    /// A claude, which has commands of its own.
    pub claude: bool,
}

/// The commands for `line`: those its first word is the start of, or is, when words stand after it. A blank before it
/// makes it text. A pane with no agent has none that is about one.
pub fn fits(line: &str, there: There) -> Vec<&'static Command> {
    let first = split(line).0;
    let fit = |c: &&Command| {
        let named = first == c.name || !words(line) && !first.is_empty() && c.name.starts_with(first);
        named && (there.agent || !matches!(c.runs, Runs::Doing))
    };
    ALL.iter().filter(fit).collect()
}

/// The rows for `line`, which a claude takes as it is: alone when its first word is no command of ours, and
/// second after a whole one. A word with one more `/` in it is a path.
pub fn rows(line: &str, there: There) -> Vec<Row> {
    let (mine, first) = (fits(line, there), split(line).0);
    let word = first.strip_prefix('/').is_some_and(|w| !w.is_empty() && !w.contains('/'));
    let whole = mine.iter().all(|c| c.name == first);
    let as_is = (there.claude && word && whole).then_some(Row::AsIs);
    mine.into_iter().map(Row::Command).chain(as_is).collect()
}

/// What `line` looks for in the earlier prompts.
pub fn search(line: &str) -> Option<&str> {
    let (first, rest) = split(line);
    (first == HISTORY && !rest.is_empty()).then(|| rest.trim())
}

/// The line that looks for nothing yet.
pub fn to_search() -> String {
    format!("{HISTORY} ")
}

/// Whether `line` only looks for a command: it holds no words of a prompt.
pub fn looks(line: &str, there: There) -> bool {
    !words(line) && !fits(line, there).is_empty()
}

/// Whether `line` has words after its first one, which no command takes.
pub fn words(line: &str) -> bool {
    !split(line).1.trim().is_empty()
}
