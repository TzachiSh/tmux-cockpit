//! What an agent does, in plain words (#3281): one tool call as "Edits panel.rs", or "Edited panel.rs" once
//! it is over. The one place that names a call, for the board, `info` and Explain. The words hold text an
//! agent wrote, so each goes through [`safe`].

use serde_json::Value;

/// Who gets a message whose address names no agent the board knows.
const ANOTHER: &str = "another agent";

/// The tools whose call is itself a question to the user.
const ASK: &str = "AskUserQuestion";
const PLAN: &str = "ExitPlanMode";

/// The most characters of a call's words.
const MOST: usize = 300;

/// A line of text as cockpit may show it: secrets hidden (claim 5), then made safe to draw on one line.
pub(crate) fn safe(line: &str) -> String {
    crate::pick::clean(&crate::panel::redact::redact_clean(line).0).trim().to_string()
}

/// How a call stands: [`End::of`] reads it from the row of its result.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum End {
    /// no result yet
    #[default]
    Open,
    Done,
    Failed,
    /// the user or a permission rule said no, so it never ran
    Refused,
    /// its result came at once, while the command runs on
    Background,
}

impl End {
    /// From `row`, a transcript's user row, and `result`, the tool_result in it.
    pub(super) fn of(row: &Value, result: &Value) -> End {
        match result["is_error"].as_bool() {
            Some(true) if row["toolDenialKind"].is_string() => End::Refused,
            Some(true) => End::Failed,
            _ if row["toolUseResult"]["backgroundTaskId"].is_string() => End::Background,
            _ => End::Done,
        }
    }
}

/// One tool call: its verb as it runs, once it is over, and after "Asks to", then what it works on.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Call {
    name: String,
    verb: [&'static str; 3],
    what: String,
    /// The process of the claude a message goes to, when its address says only that
    to: String,
}

impl Call {
    pub(super) fn read(name: &str, input: &Value) -> Call {
        let field = |k: &str| input[k].as_str().map(first).unwrap_or_default();
        let file = |k: &str| field(k).rsplit('/').next().unwrap_or("").to_string();
        let after = |sep: &str, s: String| if s.is_empty() { s } else { format!("{sep}{s}") };
        let mut to = String::new();
        let (verb, what) = match name {
            "Bash" => match (field("description"), input["command"].as_str().map(command).unwrap_or_default()) {
                (d, _) if !d.is_empty() => (["", "", "run:"], d),
                (_, c) if !c.is_empty() => (["Runs", "Ran", "run:"], c),
                _ => (["Runs", "Ran", "run"], "a command".into()),
            },
            "Read" => (["Reads", "Read", "read"], file("file_path")),
            "Edit" => (["Edits", "Edited", "edit"], file("file_path")),
            "NotebookEdit" => (["Edits", "Edited", "edit"], file("notebook_path")),
            "Write" => (["Writes", "Wrote", "write"], file("file_path")),
            "Grep" => (["Searches for", "Searched for", "search for"], field("pattern")),
            "Glob" => (
                ["Looks for files like", "Looked for files like", "look for files like"],
                field("pattern"),
            ),
            "WebSearch" => (
                ["Searches the web for", "Searched the web for", "search the web for"],
                field("query"),
            ),
            "WebFetch" => (["Reads a page on", "Read a page on", "read a page on"], host(&field("url"))),
            "SendMessage" => {
                let who = addressee(&field("to"), &mut to);
                (["Sends a message to", "Sent a message to", "send a message to"], who)
            }
            "Agent" | "Task" => {
                let what = format!("a helper{}", after(": ", field("description")));
                (["Starts", "Started", "start"], what)
            }
            ASK => match input["questions"][0]["question"].as_str().map(first).unwrap_or_default() {
                q if q.is_empty() => (["Asks", "Asked", "ask"], "you something".into()),
                q => (["Asks:", "Asked:", "ask:"], q),
            },
            "Skill" => (["Uses the skill", "Used the skill", "use the skill"], field("skill")),
            "ToolSearch" => (["Looks for", "Looked for", "look for"], "a tool".into()),
            "TaskStop" => (["Stops", "Stopped", "stop"], "a background task".into()),
            "TaskOutput" => (["Reads", "Read", "read"], "what a background task printed".into()),
            "TodoWrite" | "TaskCreate" | "TaskUpdate" => (["Updates", "Updated", "update"], "its task list".into()),
            PLAN => (["Shows you", "Showed you", ""], "its plan".into()),
            _ => (["Uses", "Used", "use"], tool(name)),
        };
        // a call whose field is missing is named by its tool
        let (verb, what) = if what.is_empty() {
            (["Uses", "Used", "use"], tool(name))
        } else {
            (verb, what)
        };
        Call {
            name: name.into(),
            verb,
            what: what.chars().take(MOST).collect(),
            to,
        }
    }

    /// The words. What did not end well never reads as done, and says so first, as a narrow row cuts the end.
    pub(super) fn words(&self, end: End) -> String {
        let [now, past, base] = self.verb;
        let lead = match end {
            End::Open => now.to_string(),
            End::Background => "Started in the background:".into(),
            // a question that got no answer was asked all the same
            End::Failed | End::Refused if !self.asks() => {
                let no = if end == End::Failed { "Failed:" } else { "Refused:" };
                let base = if now.is_empty() { "" } else { base.trim_end_matches(':') };
                format!("{no} {base}").trim_end().to_string()
            }
            _ => past.to_string(),
        };
        format!("{lead} {}", self.what).trim_start().to_string()
    }

    /// Whether it is a question to the user.
    pub(super) fn asks(&self) -> bool {
        self.name == ASK
    }

    /// The process a message goes to, `""` for any other call.
    pub(super) fn to(&self) -> &str {
        &self.to
    }
}

/// What the user is asked for, when `ask`, `@panestate_ask`, says the main thread waits for one of the `open`
/// calls. The hook names the tool and no id, so with two open calls of it nothing tells which one waits, and
/// the words name none. A subagent's ask has the subagent before the `/`, and none of these calls is its.
pub(super) fn asked(open: &[Call], ask: &str) -> Option<String> {
    let tool = ask.strip_prefix('/')?;
    let mut of = open.iter().filter(|c| c.name == tool);
    let c = of.next()?;
    Some(match of.next() {
        Some(_) => "Asks for a permission".into(),
        None if tool == PLAN => "Asks you to approve its plan".into(),
        None => format!("Asks to {} {}", c.verb[2], c.what),
    })
}

/// `words` of a message with the name of the agent that gets it.
pub(super) fn named(words: &str, name: &str) -> Option<String> {
    Some(format!("{}{name}", words.strip_suffix(ANOTHER)?))
}

/// The first line that is not blank, [`safe`].
fn first(s: &str) -> String {
    s.lines().find(|l| !l.trim().is_empty()).map(safe).unwrap_or_default()
}

/// Who gets a message: a name as it is, less the reference behind it, `a helper` for a subagent's id, and for
/// an address [`ANOTHER`], its process put in `pid` when it ends in one.
fn addressee(to: &str, pid: &mut String) -> String {
    if to.contains(['/', ':']) {
        let last = to.rsplit('/').next().and_then(|f| f.strip_suffix(".sock")).unwrap_or("");
        if !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()) {
            *pid = last.into();
        }
        return ANOTHER.into();
    }
    let id = |s: &str| s.len() > 12 && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    match to.split(" [").next().unwrap_or("") {
        "" => ANOTHER.into(),
        s if id(s) => "a helper".into(),
        s => s.into(),
    }
}

/// The host of `url`, with no name or password before it.
fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let at = rest.split(['/', '?', '#']).next().unwrap_or("");
    at.rsplit('@').next().unwrap_or("").to_string()
}

/// A tool with no words of its own: `query of calendar` for `mcp__calendar__query`.
fn tool(name: &str) -> String {
    let own = |s: &str| safe(s).replace('_', " ");
    match name.strip_prefix("mcp__").and_then(|n| n.split_once("__")) {
        Some((server, t)) => format!("{} of {}", own(t), own(server.strip_prefix("claude_ai_").unwrap_or(server))),
        None if name.is_empty() => "a tool".into(),
        None => safe(name),
    }
}

/// The line of a shell command that says what it is for: from the first one that is no `cd`, `set`, `unset`,
/// `export`, `exit`, comment or variable. A command of nothing else is its first line.
fn command(c: &str) -> String {
    let mut at = 0;
    while at < c.len() {
        let rest = &c[at..];
        let lead = rest.len() - rest.trim_start_matches(|ch: char| ch.is_whitespace() || ch == ';').len();
        let rest = &rest[lead..];
        let word = &rest[..end(rest, |ch, _| ch.is_whitespace() || ch == ';')];
        let var = word.split_once('=').is_some_and(|(k, _)| {
            k.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_') && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        });
        let skip = if var {
            word.len()
        } else if word.starts_with('#') {
            rest.find('\n').unwrap_or(rest.len())
        } else if matches!(word, "cd" | "set" | "unset" | "export" | "exit" | "true") {
            end(rest, |ch, next| {
                matches!(ch, ';' | '\n') || ch == '&' && next == Some('&') || ch == '|'
            })
        } else if matches!(word, "&&" | "||" | "|") {
            word.len()
        } else {
            return match first(rest) {
                l if l.is_empty() => first(c),
                l => l,
            };
        };
        at += lead + skip.max(1);
    }
    first(c)
}

/// Where the first character of `s` outside quotes and brackets stands that `stop` takes, given it and the one behind it.
fn end(s: &str, stop: impl Fn(char, Option<char>) -> bool) -> usize {
    let (mut quote, mut open, mut it) = (None, 0u32, s.char_indices().peekable());
    while let Some((i, ch)) = it.next() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some('"') | None if ch == '\\' => {
                it.next();
            }
            Some(_) => {}
            None if matches!(ch, '"' | '\'') => quote = Some(ch),
            None if ch == '(' => open += 1,
            None if ch == ')' => open = open.saturating_sub(1),
            None if open == 0 && stop(ch, it.peek().map(|(_, n)| *n)) => return i,
            None => {}
        }
    }
    s.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Claim 5: what the board and the info screen say of an agent holds no secret of its transcript, neither in
    /// its call nor in what was said and asked.
    #[test]
    fn an_agents_words_hold_no_secret() {
        let key = format!("sk-ant-{}", "a1B2".repeat(8));
        let f = std::env::temp_dir().join(format!("words-{}.jsonl", std::process::id()));
        for (name, input) in [
            (
                "Bash",
                json!({"command": format!("cd /x && curl -H 'x-api-key: {key}' https://x.dev")}),
            ),
            ("Bash", json!({"command": "x", "description": format!("Log in with {key}")})),
            ("Grep", json!({"pattern": key})),
            (
                "AskUserQuestion",
                json!({"questions": [{"question": format!("Is {key} right?"), "options": []}]}),
            ),
        ] {
            let said = json!({"type": "text", "text": format!("I use {key}")});
            let call = json!({"type": "tool_use", "id": "t1", "name": name, "input": input});
            let rows = [
                json!({"type": "user", "version": "2.1.300", "message": {"content": format!("take {key}")}}),
                json!({"type": "assistant", "message": {"content": [said, call]}}),
            ];
            std::fs::write(&f, rows.map(|r| format!("{r}\n")).concat()).unwrap();
            let fa = super::super::read_facts(f.to_str().unwrap());
            let info = super::super::transcript::doing(&f).unwrap();
            let board = format!("{} | {} | {}", fa.call.unwrap().words(End::Open), fa.text, fa.user);
            for shown in [&board, &info] {
                assert!(!shown.contains("a1B2") && shown.matches("[hidden]").count() >= 3, "{name}: {shown}");
            }
        }
        std::fs::remove_file(&f).unwrap();
        let page = Call::read("WebFetch", &json!({"url": "https://me:pw@x.dev/a"})).words(End::Done);
        assert!(!page.contains("pw"), "{page}");
    }
}
